//! 更正对象（P8 7.2.1）：追加而不改写原答复，覆盖范围由系统判定。
//!
//! 直接打真实 SQLite：追加式 trigger、下游可重试行、审计与幂等回执必须同事务成立，
//! 替身证明不了「原答复一字未改」。

use super::*;

use crate::delivery_api::TargetRef;
use crate::delivery_correction::{CorrectionError, CorrectionOperation, CreateCorrectionCommand};
use crate::delivery_draft::CreateDraftCommand;
use crate::delivery_send::SendDraftCommand;

const COMPANY: &str = "company-default";
const ACTOR: &str = "alice";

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
             VALUES ('company-default', 'alice', 1, 1, 1)",
        )
        .expect("发布操作人应可登记");
}

fn facts(store: &SqliteStore) -> crate::authorization::StageFacts {
    store
        .stage_facts(COMPANY, &DomainId::new(ACTOR))
        .expect("授权事实应可装配")
}

fn draft_command(key: &str, text: &str) -> CreateDraftCommand {
    CreateDraftCommand {
        idempotency_key: key.to_string(),
        company_id: COMPANY.to_string(),
        tracking_id: "dt-1".to_string(),
        target: TargetRef {
            customer_id: "acme".to_string(),
            environment: "prod".to_string(),
            deployment_unit: Some("web".to_string()),
        },
        purpose: "fixed-notice".to_string(),
        recipients: vec!["ops@acme".to_string()],
        references: vec!["source-1".to_string()],
        gaps: Vec::new(),
        text: text.to_string(),
        actor_id: ACTOR.to_string(),
        correlation_id: "req-draft".to_string(),
        decided_at: "2026-11-23T10:00:00Z".to_string(),
        evidence_revision: String::new(),
    }
}

fn make_draft(store: &mut SqliteStore, key: &str, text: &str) -> String {
    with_uow(store, |uow| {
        uow.create_delivery_draft(&draft_command(key, text), 2_000)
    })
    .expect("草稿应可装配")
    .draft_id
}

fn make_intent(
    store: &mut SqliteStore,
    key: &str,
    draft: &str,
    revision: u64,
    evidence: &str,
) -> String {
    let command = SendDraftCommand {
        idempotency_key: key.to_string(),
        company_id: COMPANY.to_string(),
        tracking_id: "dt-1".to_string(),
        draft_id: draft.to_string(),
        text_revision: revision,
        evidence_revision: evidence.to_string(),
        target_channel: "channel-acme".to_string(),
        actor_id: ACTOR.to_string(),
        correlation_id: "req-send".to_string(),
        decided_at: "2026-11-23T11:00:00Z".to_string(),
    };
    let facts = facts(store);
    with_uow(store, |uow| {
        uow.send_delivery_draft(&command, &facts, 3_000)
    })
    .expect("发送意图应可受理")
    .send_intent_id
}

fn rollback(store: &mut SqliteStore) {
    with_uow(store, |uow| {
        uow.append_delivery_observation(&delivery_observation(
            "o-2",
            "t-1",
            ObservationKind::Rollback,
            2_000,
            "",
            "",
            "唯一依据来源被撤回",
        ))
        .expect("回滚观察应可追加");
    });
}

fn correction_command(
    key: &str,
    previous: &str,
    operation: CorrectionOperation,
    replacement: &str,
) -> CreateCorrectionCommand {
    CreateCorrectionCommand {
        idempotency_key: key.to_string(),
        company_id: COMPANY.to_string(),
        tracking_id: "dt-1".to_string(),
        previous_send_intent_id: previous.to_string(),
        operation,
        reason: "唯一依据来源被撤回".to_string(),
        affected: vec![TargetRef {
            customer_id: "acme".to_string(),
            environment: "prod".to_string(),
            deployment_unit: Some("web".to_string()),
        }],
        replacement_draft_id: replacement.to_string(),
        known_downstreams: vec!["ops@acme".to_string()],
        downstreams_open: false,
        actor_id: ACTOR.to_string(),
        correlation_id: "req-correct".to_string(),
        decided_at: "2026-11-23T12:00:00Z".to_string(),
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

fn text(store: &SqliteStore, sql: &str) -> String {
    store
        .read_connection()
        .query_row(sql, [], |row| row.get(0))
        .expect("应能取值")
}

/// 撤回：原答复、原证据修订、原验收一字不改；更正与下游待通知行各自追加。
#[test]
fn withdrawal_appends_a_correction_and_preserves_the_original_answer() {
    let mut store = SqliteStore::in_memory(&config()).expect("内存库应可打开");
    seed(&mut store);
    let draft = make_draft(&mut store, "draft-key", "原答复正文");
    let intent = make_intent(&mut store, "send-key", &draft, 1, "o-1");
    rollback(&mut store);

    let outcome = with_uow(&mut store, |uow| {
        uow.create_delivery_correction(
            &correction_command("correct-key", &intent, CorrectionOperation::Withdraw, ""),
            4_000,
        )
    })
    .expect("更正应可追加");

    assert!(outcome.recorded);
    assert_eq!(outcome.operation, "withdraw");
    assert_eq!(outcome.coverage, "partial", "无渠道登记表时不能声称穷举");
    assert_eq!(outcome.status, "open", "没有渠道回执，更正不得标完成");
    assert_eq!(outcome.affected_count, 1);
    assert_eq!(outcome.downstream_count, 1);
    assert_eq!(count(&store, "delivery_corrections"), 1);
    assert_eq!(count(&store, "delivery_correction_downstreams"), 1);

    // 原答复、原发送意图、原验收都没被改写。
    assert_eq!(
        text(&store, "SELECT text FROM delivery_drafts"),
        "原答复正文"
    );
    assert_eq!(
        text(&store, "SELECT evidence_revision FROM delivery_drafts"),
        "o-1"
    );
    assert_eq!(
        text(&store, "SELECT status FROM delivery_send_intents"),
        "prepared"
    );
    assert_eq!(
        text(&store, "SELECT state FROM verification_records"),
        "verified"
    );
    assert_eq!(count(&store, "outbox_deliveries"), 1, "更正不是重发");

    let note = text(&store, "SELECT note FROM delivery_correction_downstreams");
    assert!(note.contains("未尝试投递"), "不得伪造投递记录：{note}");
    assert_eq!(
        text(&store, "SELECT status FROM delivery_correction_downstreams"),
        "pending"
    );
    assert_eq!(
        text(
            &store,
            "SELECT action FROM audit_events WHERE action = 'create-correction'"
        ),
        "create-correction"
    );
}

/// supersede 必须带同一跟踪项下的替代草稿；同键重放不新增第二行。
#[test]
fn supersede_requires_a_replacement_and_replay_is_idempotent() {
    let mut store = SqliteStore::in_memory(&config()).expect("内存库应可打开");
    seed(&mut store);
    let draft = make_draft(&mut store, "draft-key", "原答复正文");
    let intent = make_intent(&mut store, "send-key", &draft, 1, "o-1");
    let replacement = make_draft(&mut store, "draft-key-2", "替代答复正文");

    let missing = with_uow(&mut store, |uow| {
        uow.create_delivery_correction(
            &correction_command("k-missing", &intent, CorrectionOperation::Supersede, ""),
            4_000,
        )
    })
    .expect_err("supersede 缺替代答复必须拒绝");
    assert_eq!(missing.as_code(), Some("CORRECTION_REPLACEMENT_REQUIRED"));

    let unknown = with_uow(&mut store, |uow| {
        uow.create_delivery_correction(
            &correction_command(
                "k-unknown",
                &intent,
                CorrectionOperation::Supersede,
                "d-none",
            ),
            4_000,
        )
    })
    .expect_err("不存在的替代草稿必须拒绝");
    assert_eq!(unknown.as_code(), Some("CORRECTION_REPLACEMENT_NOT_FOUND"));

    let command = correction_command(
        "k-ok",
        &intent,
        CorrectionOperation::Supersede,
        &replacement,
    );
    let first = with_uow(&mut store, |uow| {
        uow.create_delivery_correction(&command, 4_000)
    })
    .expect("替代更正应可追加");
    assert_eq!(
        text(
            &store,
            "SELECT replacement_draft_id FROM delivery_corrections"
        ),
        replacement
    );

    let replayed = with_uow(&mut store, |uow| {
        uow.create_delivery_correction(&command, 5_000)
    })
    .expect("同键同载荷应重放");
    assert_eq!(replayed.correction_id, first.correction_id);
    assert!(replayed.replayed);
    assert!(!replayed.recorded, "重放不得再说自己写了新行");
    assert_eq!(count(&store, "delivery_corrections"), 1);
    // 两份草稿（原答复 + 替代答复）、一次发送受理、一次更正：各留一条审计。
    assert_eq!(count(&store, "audit_events"), 4);
}

/// 更正对象追加式：写错了就再追加一条，不允许原地改或删。
#[test]
fn correction_object_refuses_update_and_delete() {
    let mut store = SqliteStore::in_memory(&config()).expect("内存库应可打开");
    seed(&mut store);
    let draft = make_draft(&mut store, "draft-key", "原答复正文");
    let intent = make_intent(&mut store, "send-key", &draft, 1, "o-1");
    with_uow(&mut store, |uow| {
        uow.create_delivery_correction(
            &correction_command("k-append", &intent, CorrectionOperation::Withdraw, ""),
            4_000,
        )
    })
    .expect("更正应可追加");

    assert!(
        store
            .execute_batch_for_test("UPDATE delivery_corrections SET reason = '改过的理由'")
            .is_err()
    );
    assert!(
        store
            .execute_batch_for_test("DELETE FROM delivery_corrections")
            .is_err()
    );
    assert_eq!(count(&store, "delivery_corrections"), 1);
}

/// 目标必须已挂到跟踪项：更正不会凭一个打错的客户名建出对外承诺。
#[test]
fn unknown_target_is_refused_without_creating_anything() {
    let mut store = SqliteStore::in_memory(&config()).expect("内存库应可打开");
    seed(&mut store);
    let draft = make_draft(&mut store, "draft-key", "原答复正文");
    let intent = make_intent(&mut store, "send-key", &draft, 1, "o-1");
    let mut command = correction_command("k-target", &intent, CorrectionOperation::Withdraw, "");
    command.affected[0].customer_id = "typo-customer".to_string();

    let err = with_uow(&mut store, |uow| {
        uow.create_delivery_correction(&command, 4_000)
    })
    .expect_err("未挂目标必须拒绝");
    assert!(matches!(
        err,
        StoreError::Correction(CorrectionError::TargetNotFound(_))
    ));
    assert_eq!(count(&store, "delivery_corrections"), 0);
    assert_eq!(count(&store, "delivery_correction_downstreams"), 0);
}

/// 7.2.3：唯一依据来源撤回后，旧答复、历史签署与当前结论必须分开看。
///
/// 「已外发」在本仓的可证形态是**已受理的发送意图 + outbox 行**：没有渠道适配器，
/// 不能把 prepared 说成渠道已送达。这一条只证明本地记录没有被更正改写，
/// 以及当前结论回到待重评；不证明任何渠道侧动作。
#[test]
fn withdrawal_reopens_the_verdict_without_rewriting_the_original_decision_page() {
    use crate::delivery_api::CoverageVerdictCode;

    let mut store = SqliteStore::in_memory(&config()).expect("内存库应可打开");
    seed(&mut store);
    let draft = make_draft(&mut store, "draft-key", "原答复正文");
    let intent = make_intent(&mut store, "send-key", &draft, 1, "o-1");
    rollback(&mut store);
    let outcome = with_uow(&mut store, |uow| {
        uow.create_delivery_correction(
            &correction_command("correct-key", &intent, CorrectionOperation::Withdraw, ""),
            4_000,
        )
    })
    .expect("更正应可追加");
    assert!(outcome.recorded);

    // 当前结论回到待重评，且不再指向旧证据引用。
    let view = store
        .delivery_tracking_view(COMPANY, "dt-1")
        .expect("视图应可读")
        .expect("跟踪项应存在");
    let dto = view.to_dto(Vec::new()).expect("DTO 应可投影");
    let target = dto
        .targets
        .iter()
        .find(|item| item.target.deployment_unit.as_deref() == Some("web"))
        .expect("目标应仍在视图里");
    assert_eq!(
        target.verdict,
        CoverageVerdictCode::PendingVerification,
        "依据撤回后不得继续显示已覆盖"
    );
    assert!(
        target.reason.as_deref().unwrap_or("").contains("回滚"),
        "待重评要说明是哪一版被撤回：{:?}",
        target.reason
    );
    assert_ne!(
        target.evidence_revision.as_deref(),
        Some("rev-1"),
        "待重评可以引用撤回那一笔，但不得再拿旧部署证据当当前依据"
    );
    assert!(
        dto.evidence.iter().any(|item| item.revision == "o-1"),
        "历史证据仍应留在时间线上，供回看当时依据"
    );

    // 原答复、原始引用、当时的验证记录逐字未改。
    assert_eq!(
        text(&store, "SELECT text FROM delivery_drafts"),
        "原答复正文"
    );
    assert_eq!(
        text(&store, "SELECT evidence_revision FROM delivery_drafts"),
        "o-1"
    );
    assert_eq!(
        text(&store, "SELECT status FROM delivery_send_intents"),
        "prepared"
    );
    assert_eq!(count(&store, "outbox_deliveries"), 1, "更正不是重发");
    assert_eq!(
        text(&store, "SELECT state FROM verification_records"),
        "verified"
    );

    // 已知下游各自有更正状态，且只到「未尝试投递」，不伪造送达。
    assert_eq!(count(&store, "delivery_correction_downstreams"), 1);
    assert_eq!(
        text(&store, "SELECT status FROM delivery_correction_downstreams"),
        "pending"
    );
    assert!(
        text(&store, "SELECT note FROM delivery_correction_downstreams").contains("未尝试投递")
    );

    // 历史决定页保留原时点签署：每个动作的业务时刻各自原样留存。
    let draft_at = text(
        &store,
        "SELECT decided_at FROM audit_events WHERE action = 'create-draft'",
    );
    let send_at = text(
        &store,
        "SELECT decided_at FROM audit_events WHERE action = 'send-draft'",
    );
    let correct_at = text(
        &store,
        "SELECT decided_at FROM audit_events WHERE action = 'create-correction'",
    );
    assert_eq!(draft_at, "2026-11-23T10:00:00Z");
    assert_eq!(send_at, "2026-11-23T11:00:00Z");
    assert_eq!(correct_at, "2026-11-23T12:00:00Z");
    assert_eq!(
        count(&store, "audit_events"),
        3,
        "起草、发送、更正三条签署各留一条；更正不得覆盖旧行"
    );
}

// ---------------------------------------------------------------------------
// 6.2 回滚自动追加更正：只对「可能已出站」的答复，且一条答复只撤回一次
// ---------------------------------------------------------------------------

fn record_rollback(
    store: &mut SqliteStore,
    key: &str,
) -> crate::delivery_observation::RecordObservationOutcome {
    use crate::delivery_observation::{RecordObservationCommand, parse_observed_at};

    let (observed_at, observed_at_ms) =
        parse_observed_at("2026-11-21T12:00:00Z").expect("时间应可解析");
    let command = RecordObservationCommand {
        idempotency_key: key.to_string(),
        company_id: COMPANY.to_string(),
        tracking_id: "dt-1".to_string(),
        target: TargetRef {
            customer_id: "acme".to_string(),
            environment: "prod".to_string(),
            deployment_unit: Some("web".to_string()),
        },
        delegation_id: None,
        kind: ObservationKind::Rollback,
        content_kind: None,
        source_kind: "manual",
        source_ref: "acme/web#318".to_string(),
        source_revision_id: None,
        artifact_revision: None,
        digest: String::new(),
        revision: String::new(),
        note: "唯一依据来源被撤回".to_string(),
        actor_id: ACTOR.to_string(),
        observed_at,
        observed_at_ms,
        correlation_id: "req-rollback".to_string(),
        decided_at: "2026-11-21T12:01:00Z".to_string(),
    };
    with_uow(store, |uow| {
        uow.record_delivery_observation(&command, 4_000)
    })
    .expect("回滚观察应可登记")
}

/// 回包丢失（outbox `unknown`）之后回滚：追加 withdraw 更正、指向原答复、不动原答复。
#[test]
fn a_rollback_after_an_unknown_dispatch_appends_a_withdraw_correction() {
    use crate::delivery_send::ReconcileResult;

    let mut store = SqliteStore::in_memory(&config()).expect("内存库应可打开");
    seed(&mut store);
    let draft = make_draft(&mut store, "draft-key", "原答复正文");
    let intent = make_intent(&mut store, "send-key", &draft, 1, "o-1");
    // 渠道可能已受理的唯一证据：回包丢失后的对账把 outbox 置为 unknown。
    with_uow(&mut store, |uow| {
        uow.reconcile_send_intent(
            COMPANY,
            &intent,
            ReconcileResult::Unknown,
            ACTOR,
            "req-reconcile",
            "2026-11-23T11:30:00Z",
            3_500,
        )
    })
    .expect("对账应可登记");

    let outcome = record_rollback(&mut store, "k-rollback-1");
    let correction = outcome
        .correction_id
        .clone()
        .expect("回滚让已出站的答复失效，应追加更正");
    assert!(
        correction.starts_with("cor-"),
        "更正 ID 应带前缀：{correction}"
    );

    assert_eq!(count(&store, "delivery_corrections"), 1);
    assert_eq!(
        text(&store, "SELECT operation FROM delivery_corrections"),
        "withdraw"
    );
    assert_eq!(
        text(
            &store,
            "SELECT previous_send_intent_id FROM delivery_corrections"
        ),
        intent,
        "更正必须指向原答复（发送意图），不是指向观察"
    );
    assert_eq!(
        text(&store, "SELECT coverage FROM delivery_corrections"),
        "partial",
        "没有渠道登记表时，任何下游列表都不能证明穷举"
    );
    assert_eq!(
        text(&store, "SELECT affected_json FROM delivery_corrections"),
        "[\"t-1\"]",
        "受影响目标按身份解析成库里的 target_id"
    );

    // 原答复、原证据引用、原意图状态逐字未改：回滚不是「改答复」。
    assert_eq!(
        text(&store, "SELECT text FROM delivery_drafts"),
        "原答复正文"
    );
    assert_eq!(
        text(&store, "SELECT evidence_revision FROM delivery_drafts"),
        "o-1"
    );
    assert_eq!(
        text(&store, "SELECT status FROM delivery_send_intents"),
        "reconciling"
    );
    assert_eq!(count(&store, "outbox_deliveries"), 1, "更正不是重发");

    // 审计：更正与观察共用同一条 correlation，从拒绝/事实链上能串起来。
    assert_eq!(
        text(
            &store,
            "SELECT basis FROM audit_events WHERE action = 'create-correction'"
        ),
        format!("create-correction:withdraw:{intent}"),
        "与手工路径同一形状：动作前缀 + 操作 + 原答复"
    );
    assert_eq!(
        text(
            &store,
            "SELECT correlation_id FROM audit_events WHERE action = 'create-correction'"
        ),
        "req-rollback"
    );

    // 重放同一把键：不再写行，更正也还是一条。
    let replayed = record_rollback(&mut store, "k-rollback-1");
    assert!(replayed.replayed, "同一幂等键应走重放");
    assert_eq!(replayed.correction_id.as_deref(), Some(correction.as_str()));
    assert_eq!(count(&store, "delivery_corrections"), 1);

    // 换一把键重报同一条回滚：`cor-` ID 派生去重，仍是一条更正。
    let again = record_rollback(&mut store, "k-rollback-2");
    assert_eq!(again.correction_id.as_deref(), Some(correction.as_str()));
    assert_eq!(
        count(&store, "delivery_corrections"),
        1,
        "同一条答复被撤回两次不能写成两条更正"
    );
}

/// 还没出站（outbox `prepared`）就回滚：不追加更正。
///
/// 这时出站前的重验会把它挡在待重审（5.3）。替一次没发生的送达写更正，
/// 等于把「可能已发出」写成事实。
#[test]
fn a_rollback_before_dispatch_appends_no_correction() {
    let mut store = SqliteStore::in_memory(&config()).expect("内存库应可打开");
    seed(&mut store);
    let draft = make_draft(&mut store, "draft-key", "原答复正文");
    let _intent = make_intent(&mut store, "send-key", &draft, 1, "o-1");
    assert_eq!(
        text(&store, "SELECT status FROM outbox_deliveries"),
        "prepared"
    );

    let outcome = record_rollback(&mut store, "k-rollback-3");
    assert_eq!(
        outcome.correction_id, None,
        "未出站就不该有更正：出站前重验会先把它挡住"
    );
    assert_eq!(count(&store, "delivery_corrections"), 0);
    assert_eq!(
        count(&store, "audit_events WHERE action = 'create-correction'"),
        0
    );
    // 观察本身照样写入：不追加更正不等于丢弃事实。
    assert_eq!(
        count(&store, "delivery_observations WHERE kind = 'rollback'"),
        1
    );
}
