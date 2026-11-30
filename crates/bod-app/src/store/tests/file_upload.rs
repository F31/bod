//! 本地文件上传渠道（resume-scope 2.2）：登记、外调前复核、回执、失败、unknown 不重发。
use super::*;

use crate::delivery_api::TargetRef;
use crate::delivery_correction::{CorrectionOperation, CreateCorrectionCommand};
use crate::delivery_draft::CreateDraftCommand;
use crate::delivery_send::SendDraftCommand;
use crate::file_upload_channel::{
    FileChannelCommand, FileChannelMutation, FileUploadError, FileUploadRequest,
    RegisteredUploadRequest, dispatch_registered_upload, upload_file,
};
use crate::repository_identity::DirectoryObservation;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

const COMPANY: &str = "company-default";
const PROJECT: &str = "project-1";
const ACTOR: &str = "alice";
const CHANNEL: &str = "channel-acme";

struct Dest(PathBuf);
impl Dest {
    fn new() -> Self {
        static NEXT: AtomicU64 = AtomicU64::new(0);
        let path = std::env::temp_dir().join(format!(
            "bod-upload-dest-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        std::fs::create_dir(&path).unwrap();
        Self(path)
    }
}
impl Drop for Dest {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn seed(store: &mut SqliteStore) {
    with_uow(store, |uow| {
        uow.insert_delivery_tracking(&delivery_tracking(COMPANY, "dt-1"))
            .expect("跟踪项应可写入");
        uow.insert_delivery_target(&delivery_target("dt-1", "t-1", "acme", "web"))
            .expect("目标应可写入");
        uow.append_delivery_observation(&delivery_observation(
            "o-1",
            "t-1",
            ObservationKind::Deployment,
            1_000,
            "rev-1",
            "sha256:abc",
            "已部署",
        ))
        .expect("观察应可写入");
    });
    insert_verification(store, "vr-1", "rev-1", "verified", 1_001);
    store
        .execute_batch_for_test(
            "INSERT INTO release_operators \
                (company_id, principal_id, revision, active, updated_at_ms) \
             VALUES ('company-default', 'alice', 1, 1, 1);
             INSERT INTO project_members \
                (company_id, project_id, principal_id, kind, revision, active, updated_at_ms) \
             VALUES ('company-default', 'project-1', 'alice', 'user', 1, 1, 1);
             INSERT INTO grants \
                (principal_id, company_id, project_id, permission, revision, active) \
             VALUES ('alice', 'company-default', 'project-1', 'ManageScope', 1, 1);",
        )
        .expect("发布操作人与管理授权应可登记");
}

fn facts(store: &SqliteStore) -> crate::authorization::StageFacts {
    store
        .stage_facts(COMPANY, &DomainId::new(ACTOR))
        .expect("授权事实应可装配")
}

fn actor() -> crate::authorization::Principal {
    crate::authorization::Principal {
        id: DomainId::new(ACTOR),
        kind: crate::authorization::PrincipalKind::User,
        claimed_roles: Vec::new(),
    }
}

fn scope() -> Scope {
    Scope {
        company_id: DomainId::new(COMPANY),
        project_id: Some(DomainId::new(PROJECT)),
        issue_id: None,
    }
}

fn channel_command<'a>(
    scope: &'a Scope,
    actor: &'a crate::authorization::Principal,
) -> FileChannelCommand<'a> {
    channel_command_for(scope, actor, CHANNEL)
}

fn channel_command_for<'a>(
    scope: &'a Scope,
    actor: &'a crate::authorization::Principal,
    channel: &'a str,
) -> FileChannelCommand<'a> {
    FileChannelCommand {
        scope,
        channel_id: channel,
        actor,
        correlation_id: "corr-channel",
        at: "2026-11-28T00:00:00Z",
        at_ms: 1,
    }
}

fn register(store: &mut SqliteStore, dest: &Path) {
    register_channel(store, dest, CHANNEL);
}

fn register_channel(store: &mut SqliteStore, dest: &Path, channel: &str) {
    let actor = actor();
    let scope = scope();
    let command = channel_command_for(&scope, &actor, channel);
    let observation = DirectoryObservation::capture(dest).unwrap();
    let result = store
        .register_file_upload_channel(&command, &observation)
        .unwrap();
    assert!(matches!(
        result,
        FileChannelMutation::Registered | FileChannelMutation::Replay
    ));
}

fn draft_command(key: &str) -> CreateDraftCommand {
    draft_for(key, "acme", "web", "已修复")
}

fn draft_for(key: &str, customer: &str, unit: &str, text: &str) -> CreateDraftCommand {
    CreateDraftCommand {
        idempotency_key: key.to_string(),
        company_id: COMPANY.to_string(),
        tracking_id: "dt-1".to_string(),
        target: TargetRef {
            customer_id: customer.to_string(),
            environment: "prod".to_string(),
            deployment_unit: Some(unit.to_string()),
        },
        purpose: "fixed-notice".to_string(),
        recipients: vec![format!("ops@{customer}")],
        references: vec!["source-1".to_string()],
        gaps: Vec::new(),
        text: text.to_string(),
        actor_id: ACTOR.to_string(),
        correlation_id: "req-draft".to_string(),
        decided_at: "2026-11-28T10:00:00Z".to_string(),
        evidence_revision: String::new(),
    }
}

fn create_draft(store: &mut SqliteStore, key: &str) -> (String, u64, String) {
    create_draft_from(store, draft_command(key))
}

fn create_draft_from(
    store: &mut SqliteStore,
    command: CreateDraftCommand,
) -> (String, u64, String) {
    let outcome =
        with_uow(store, |uow| uow.create_delivery_draft(&command, 2_000)).expect("草稿应可装配");
    (
        outcome.draft_id,
        outcome.revision,
        outcome.evidence_revision,
    )
}

fn send_command(key: &str, draft: &str, revision: u64, evidence: &str) -> SendDraftCommand {
    send_command_on(key, draft, revision, evidence, CHANNEL)
}

fn send_command_on(
    key: &str,
    draft: &str,
    revision: u64,
    evidence: &str,
    channel: &str,
) -> SendDraftCommand {
    SendDraftCommand {
        idempotency_key: key.to_string(),
        company_id: COMPANY.to_string(),
        tracking_id: "dt-1".to_string(),
        draft_id: draft.to_string(),
        text_revision: revision,
        evidence_revision: evidence.to_string(),
        target_channel: channel.to_string(),
        actor_id: ACTOR.to_string(),
        correlation_id: "req-send".to_string(),
        decided_at: "2026-11-28T11:00:00Z".to_string(),
    }
}

fn prepared_intent(store: &mut SqliteStore) -> String {
    prepared_intent_on(store, "draft-key", "send-key", CHANNEL)
}

fn prepared_intent_on(
    store: &mut SqliteStore,
    draft_key: &str,
    send_key: &str,
    channel: &str,
) -> String {
    let (draft, revision, evidence) = create_draft(store, draft_key);
    let command = send_command_on(send_key, &draft, revision, &evidence, channel);
    let facts = facts(store);
    with_uow(store, |uow| {
        uow.send_delivery_draft(&command, &facts, 3_000)
    })
    .expect("受理应成功")
    .send_intent_id
}

fn request(dest: &Path, intent: &str) -> FileUploadRequest {
    request_on(dest, intent, CHANNEL)
}

fn request_on(dest: &Path, intent: &str, channel: &str) -> FileUploadRequest {
    FileUploadRequest {
        company_id: COMPANY.to_string(),
        project_id: PROJECT.to_string(),
        channel_id: channel.to_string(),
        path: dest.to_path_buf(),
        intent_id: intent.to_string(),
        actor: actor(),
        correlation_id: "corr-upload".to_string(),
        decided_at: "2026-11-28T12:00:00Z".to_string(),
    }
}

fn registered_request(intent: &str) -> RegisteredUploadRequest {
    RegisteredUploadRequest {
        company_id: COMPANY.to_string(),
        project_id: PROJECT.to_string(),
        channel_id: CHANNEL.to_string(),
        intent_id: intent.to_string(),
        actor: actor(),
        correlation_id: "corr-dispatch".to_string(),
        decided_at: "2026-11-28T12:00:00Z".to_string(),
    }
}

fn count(store: &SqliteStore, table: &str) -> i64 {
    store
        .read_connection()
        .query_row(&format!("SELECT COUNT(*) FROM {table}"), [], |row| {
            row.get(0)
        })
        .expect("应能计数")
}

fn status(store: &SqliteStore, sql: &str) -> String {
    store
        .read_connection()
        .query_row(sql, [], |row| row.get(0))
        .expect("应能读到状态")
}

fn attempts(store: &SqliteStore, intent: &str) -> i64 {
    store
        .read_connection()
        .query_row(
            "SELECT attempts FROM outbox_deliveries WHERE event_or_command_id = ?1",
            [intent],
            |row| row.get(0),
        )
        .expect("应能读到外调次数")
}

#[test]
fn upload_writes_file_and_persists_receipt() {
    let dest = Dest::new();
    let mut store = SqliteStore::in_memory(&config()).unwrap();
    seed(&mut store);
    register(&mut store, &dest.0);
    let intent = prepared_intent(&mut store);
    let receipt = upload_file(&mut store, &request(&dest.0, &intent), 4_000).unwrap();
    assert!(!receipt.replayed);
    assert_eq!(receipt.outbound_calls, 1);
    assert_eq!(receipt.delivery_status, "confirmed");
    assert_eq!(receipt.dest_file, format!("{intent}.txt"));
    let body = std::fs::read_to_string(dest.0.join(&receipt.dest_file)).unwrap();
    assert_eq!(body, "已修复");
    assert_eq!(
        receipt.content_sha256,
        crate::domain::artifact::sha256_hex(body.as_bytes())
    );
    assert_eq!(count(&store, "file_upload_receipts"), 1);
    assert_eq!(
        status(&store, "SELECT status FROM outbox_deliveries"),
        "confirmed"
    );
}

#[test]
fn replay_returns_the_same_receipt_without_a_second_write() {
    let dest = Dest::new();
    let mut store = SqliteStore::in_memory(&config()).unwrap();
    seed(&mut store);
    register(&mut store, &dest.0);
    let intent = prepared_intent(&mut store);
    let first = upload_file(&mut store, &request(&dest.0, &intent), 4_000).unwrap();
    let path = dest.0.join(&first.dest_file);
    let before = std::fs::read(&path).unwrap();
    let second = upload_file(&mut store, &request(&dest.0, &intent), 5_000).unwrap();
    assert!(second.replayed);
    assert_eq!(second.send_intent_id, first.send_intent_id);
    assert_eq!(second.content_sha256, first.content_sha256);
    assert_eq!(second.outbound_calls, 1);
    assert_eq!(std::fs::read(&path).unwrap(), before);
    assert_eq!(count(&store, "file_upload_receipts"), 1);
}

#[test]
fn unknown_status_refuses_resend() {
    let dest = Dest::new();
    let mut store = SqliteStore::in_memory(&config()).unwrap();
    seed(&mut store);
    register(&mut store, &dest.0);
    let intent = prepared_intent(&mut store);
    with_uow(&mut store, |uow| {
        uow.reconcile_send_intent(
            COMPANY,
            &intent,
            crate::delivery_send::ReconcileResult::Unknown,
            ACTOR,
            "corr-unknown",
            "2026-11-28T12:30:00Z",
            3_500,
        )
    })
    .expect("对账应可把结果标为未知");
    let err = upload_file(&mut store, &request(&dest.0, &intent), 4_000).unwrap_err();
    assert_eq!(err.as_code(), Some(FileUploadError::UnknownNoResend.code()));
    assert!(!dest.0.join(format!("{intent}.txt")).exists());
    assert_eq!(count(&store, "file_upload_receipts"), 0);
}

#[test]
fn revoked_channel_refuses_before_outbound() {
    let dest = Dest::new();
    let mut store = SqliteStore::in_memory(&config()).unwrap();
    seed(&mut store);
    register(&mut store, &dest.0);
    let intent = prepared_intent(&mut store);
    let actor = actor();
    let scope = scope();
    store
        .revoke_file_upload_channel(&channel_command(&scope, &actor))
        .unwrap();
    let err = upload_file(&mut store, &request(&dest.0, &intent), 4_000).unwrap_err();
    assert_eq!(err.as_code(), Some(FileUploadError::Revoked.code()));
    assert!(!dest.0.join(format!("{intent}.txt")).exists());
    assert_eq!(
        status(&store, "SELECT status FROM outbox_deliveries"),
        "prepared"
    );
}

#[test]
fn unauthorized_actor_does_not_write() {
    let dest = Dest::new();
    let mut store = SqliteStore::in_memory(&config()).unwrap();
    seed(&mut store);
    register(&mut store, &dest.0);
    let intent = prepared_intent(&mut store);
    store
        .execute_batch_for_test("UPDATE release_operators SET active = 0")
        .unwrap();
    let err = upload_file(&mut store, &request(&dest.0, &intent), 4_000).unwrap_err();
    assert_eq!(err.as_code(), Some(FileUploadError::Unauthorized.code()));
    assert!(!dest.0.join(format!("{intent}.txt")).exists());
}

#[test]
fn dest_conflict_persists_failed_and_keeps_existing_file() {
    let dest = Dest::new();
    let mut store = SqliteStore::in_memory(&config()).unwrap();
    seed(&mut store);
    register(&mut store, &dest.0);
    let intent = prepared_intent(&mut store);
    let path = dest.0.join(format!("{intent}.txt"));
    std::fs::write(&path, b"other-content").unwrap();
    let err = upload_file(&mut store, &request(&dest.0, &intent), 4_000).unwrap_err();
    assert_eq!(err.as_code(), Some(FileUploadError::DestConflict.code()));
    assert_eq!(std::fs::read(&path).unwrap(), b"other-content");
    assert_eq!(
        status(&store, "SELECT status FROM outbox_deliveries"),
        "failed"
    );
    assert_eq!(count(&store, "file_upload_receipts"), 0);
}

#[test]
fn dispatch_uses_the_registered_dest_not_a_caller_path() {
    let dest = Dest::new();
    let mut store = SqliteStore::in_memory(&config()).unwrap();
    seed(&mut store);
    register(&mut store, &dest.0);
    let intent = prepared_intent(&mut store);
    let receipt =
        dispatch_registered_upload(&mut store, &registered_request(&intent), 4_000).unwrap();
    assert!(!receipt.replayed);
    assert_eq!(receipt.dest_file, format!("{intent}.txt"));
    let body = std::fs::read_to_string(dest.0.join(&receipt.dest_file)).unwrap();
    assert_eq!(body, "已修复");
}

#[test]
fn dispatch_without_registration_does_not_write() {
    let dest = Dest::new();
    let mut store = SqliteStore::in_memory(&config()).unwrap();
    seed(&mut store);
    let intent = prepared_intent(&mut store);
    let err =
        dispatch_registered_upload(&mut store, &registered_request(&intent), 4_000).unwrap_err();
    assert_eq!(err.as_code(), Some(FileUploadError::NotRegistered.code()));
    assert!(!dest.0.join(format!("{intent}.txt")).exists());
}

#[test]
fn evidence_change_blocks_before_outbound() {
    let dest = Dest::new();
    let mut store = SqliteStore::in_memory(&config()).unwrap();
    seed(&mut store);
    register(&mut store, &dest.0);
    let intent = prepared_intent(&mut store);
    with_uow(&mut store, |uow| {
        uow.append_delivery_observation(&delivery_observation(
            "o-2",
            "t-1",
            ObservationKind::Rollback,
            2_260,
            "",
            "",
            "回滚到上一版",
        ))
        .expect("回滚观察应可追加");
    });
    let err = upload_file(&mut store, &request(&dest.0, &intent), 4_000).unwrap_err();
    assert_eq!(err.as_code(), Some(crate::delivery_send::BLOCKED_CODE));
    assert!(!dest.0.join(format!("{intent}.txt")).exists());
    assert_eq!(
        status(&store, "SELECT status FROM delivery_send_intents"),
        "pending-review"
    );
}

fn seed_second_target(store: &mut SqliteStore) {
    with_uow(store, |uow| {
        uow.insert_delivery_target(&delivery_target("dt-1", "t-2", "globex", "web"))
            .expect("第二目标应可写入");
        uow.append_delivery_observation(&delivery_observation(
            "o-g1",
            "t-2",
            ObservationKind::Deployment,
            1_100,
            "rev-g",
            "sha256:def",
            "已部署 globex",
        ))
        .expect("第二目标观察应可写入");
    });
    insert_verification(store, "vr-g", "rev-g", "verified", 1_101);
}

#[test]
fn two_targets_stay_independent_after_one_side_evidence_change() {
    let dest_acme = Dest::new();
    let dest_globex = Dest::new();
    let mut store = SqliteStore::in_memory(&config()).unwrap();
    seed(&mut store);
    seed_second_target(&mut store);
    register_channel(&mut store, &dest_acme.0, "channel-acme");
    register_channel(&mut store, &dest_globex.0, "channel-globex");
    let intent_acme = prepared_intent_on(&mut store, "draft-acme", "send-acme", "channel-acme");
    let (draft_g, revision_g, evidence_g) = create_draft_from(
        &mut store,
        draft_for("draft-globex", "globex", "web", "globex 已修复"),
    );
    let facts = facts(&store);
    let intent_globex = with_uow(&mut store, |uow| {
        uow.send_delivery_draft(
            &send_command_on(
                "send-globex",
                &draft_g,
                revision_g,
                &evidence_g,
                "channel-globex",
            ),
            &facts,
            3_100,
        )
    })
    .expect("第二目标受理应成功")
    .send_intent_id;
    with_uow(&mut store, |uow| {
        uow.append_delivery_observation(&delivery_observation(
            "o-acme-rollback",
            "t-1",
            ObservationKind::Rollback,
            2_260,
            "",
            "",
            "只撤回 acme",
        ))
        .expect("单侧回滚应可追加");
    });
    let blocked = upload_file(
        &mut store,
        &request_on(&dest_acme.0, &intent_acme, "channel-acme"),
        4_000,
    )
    .unwrap_err();
    assert_eq!(blocked.as_code(), Some(crate::delivery_send::BLOCKED_CODE));
    assert!(!dest_acme.0.join(format!("{intent_acme}.txt")).exists());
    let receipt = upload_file(
        &mut store,
        &request_on(&dest_globex.0, &intent_globex, "channel-globex"),
        4_100,
    )
    .expect("未受影响的目标仍应外发");
    assert_eq!(receipt.outbound_calls, 1);
    assert_eq!(
        std::fs::read_to_string(dest_globex.0.join(&receipt.dest_file)).unwrap(),
        "globex 已修复"
    );
    assert!(!dest_acme.0.join(format!("{intent_globex}.txt")).exists());
    assert_eq!(count(&store, "file_upload_receipts"), 1);
}

#[test]
fn failed_upload_retries_and_records_outbound_attempts() {
    let dest = Dest::new();
    let mut store = SqliteStore::in_memory(&config()).unwrap();
    seed(&mut store);
    register(&mut store, &dest.0);
    let intent = prepared_intent(&mut store);
    let path = dest.0.join(format!("{intent}.txt"));
    std::fs::write(&path, b"other-content").unwrap();
    let err = upload_file(&mut store, &request(&dest.0, &intent), 4_000).unwrap_err();
    assert_eq!(err.as_code(), Some(FileUploadError::DestConflict.code()));
    assert_eq!(attempts(&store, &intent), 1);
    std::fs::remove_file(&path).unwrap();
    let receipt = upload_file(&mut store, &request(&dest.0, &intent), 5_000).unwrap();
    assert!(!receipt.replayed);
    assert_eq!(receipt.outbound_calls, 2);
    assert_eq!(attempts(&store, &intent), 2);
    assert_eq!(std::fs::read_to_string(&path).unwrap(), "已修复");
    assert_eq!(count(&store, "file_upload_receipts"), 1);
}

#[test]
fn supersede_uploads_replacement_and_keeps_the_original_receipt() {
    let dest = Dest::new();
    let mut store = SqliteStore::in_memory(&config()).unwrap();
    seed(&mut store);
    register(&mut store, &dest.0);
    let original = prepared_intent(&mut store);
    let first = upload_file(&mut store, &request(&dest.0, &original), 4_000).unwrap();
    let original_body = std::fs::read(dest.0.join(&first.dest_file)).unwrap();
    let (replacement, revision, evidence) = create_draft_from(
        &mut store,
        draft_for("draft-fix", "acme", "web", "更正后的修复说明"),
    );
    let correction = with_uow(&mut store, |uow| {
        uow.create_delivery_correction(
            &CreateCorrectionCommand {
                idempotency_key: "correct-key".to_string(),
                company_id: COMPANY.to_string(),
                tracking_id: "dt-1".to_string(),
                previous_send_intent_id: original.clone(),
                operation: CorrectionOperation::Supersede,
                reason: "原文需要更正".to_string(),
                affected: vec![TargetRef {
                    customer_id: "acme".to_string(),
                    environment: "prod".to_string(),
                    deployment_unit: Some("web".to_string()),
                }],
                replacement_draft_id: replacement.clone(),
                known_downstreams: vec!["ops@acme".to_string()],
                downstreams_open: false,
                actor_id: ACTOR.to_string(),
                correlation_id: "req-correct".to_string(),
                decided_at: "2026-11-28T13:00:00Z".to_string(),
            },
            4_500,
        )
    })
    .expect("更正应可追加");
    assert_eq!(correction.previous_send_intent_id, original);
    assert_ne!(correction.correction_id, original);
    let facts = facts(&store);
    let next = with_uow(&mut store, |uow| {
        uow.send_delivery_draft(
            &send_command("send-fix", &replacement, revision, &evidence),
            &facts,
            4_600,
        )
    })
    .expect("替代草稿应可受理")
    .send_intent_id;
    assert_ne!(next, original);
    let second = upload_file(&mut store, &request(&dest.0, &next), 5_000).unwrap();
    assert_eq!(second.outbound_calls, 1);
    assert_eq!(
        std::fs::read(dest.0.join(&first.dest_file)).unwrap(),
        original_body
    );
    assert_eq!(
        std::fs::read_to_string(dest.0.join(&second.dest_file)).unwrap(),
        "更正后的修复说明"
    );
    assert_eq!(count(&store, "file_upload_receipts"), 2);
    let original_status: String = store
        .read_connection()
        .query_row(
            "SELECT status FROM outbox_deliveries WHERE event_or_command_id = ?1",
            [&original],
            |row| row.get(0),
        )
        .unwrap();
    assert_eq!(original_status, "confirmed");
}

#[test]
fn host_reopen_after_write_without_receipt_recovers_without_rewrite() {
    use std::sync::atomic::{AtomicUsize, Ordering};
    static SEQ: AtomicUsize = AtomicUsize::new(0);
    let db = std::env::temp_dir().join(format!(
        "bod-upload-reopen-{}-{}.db",
        std::process::id(),
        SEQ.fetch_add(1, Ordering::Relaxed)
    ));
    let dest = Dest::new();
    let intent;
    let before;
    {
        let mut store = SqliteStore::open(&db, &config()).unwrap();
        seed(&mut store);
        register(&mut store, &dest.0);
        intent = prepared_intent(&mut store);
        let payload = store
            .draft_text_for_send_intent(COMPANY, &intent)
            .expect("草稿正文应可读");
        let path = dest.0.join(format!("{intent}.txt"));
        std::fs::write(&path, payload.as_bytes()).unwrap();
        before = std::fs::read(&path).unwrap();
        assert_eq!(count(&store, "file_upload_receipts"), 0);
    }
    let mut store = SqliteStore::open(&db, &config()).unwrap();
    let receipt = upload_file(&mut store, &request(&dest.0, &intent), 4_000).unwrap();
    assert!(!receipt.replayed);
    assert_eq!(receipt.outbound_calls, 1);
    assert_eq!(attempts(&store, &intent), 1);
    assert_eq!(
        std::fs::read(dest.0.join(&receipt.dest_file)).unwrap(),
        before
    );
    assert_eq!(count(&store, "file_upload_receipts"), 1);
    assert_eq!(
        status(&store, "SELECT status FROM outbox_deliveries"),
        "confirmed"
    );
    let _ = std::fs::remove_file(&db);
    let _ = std::fs::remove_file(format!("{}-wal", db.display()));
    let _ = std::fs::remove_file(format!("{}-shm", db.display()));
}
