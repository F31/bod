//! 草稿装配（P8 7.5.3.4）：证据修订取自事实、不外发、同一内容只存一行。
//!
//! 这些用例直接打真实 SQLite：约束与事务边界就是契约，替身证明不了「没有出站写入」。

use super::*;

use crate::delivery_api::TargetRef;
use crate::delivery_draft::{CreateDraftCommand, DraftError};
use crate::delivery_tracking::DeliveryError;

fn draft_command(key: &str, text: &str) -> CreateDraftCommand {
    CreateDraftCommand {
        idempotency_key: key.to_string(),
        company_id: "company-default".to_string(),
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
        actor_id: "alice".to_string(),
        correlation_id: "req-draft".to_string(),
        decided_at: "2026-11-23T10:00:00Z".to_string(),
        evidence_revision: String::new(),
    }
}

/// 同一锚点、不同起草人与不同正文：用于 C13 的「换执行者同结论」。
fn draft_command_as(key: &str, text: &str, actor: &str) -> CreateDraftCommand {
    let mut command = draft_command(key, text);
    command.actor_id = actor.to_string();
    command.correlation_id = format!("req-c13-{actor}");
    command
}

fn seed_with_evidence(store: &mut SqliteStore) {
    with_uow(store, |uow| {
        uow.insert_delivery_tracking(&delivery_tracking("company-default", "dt-1"))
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
}

fn seed_without_evidence(store: &mut SqliteStore) {
    with_uow(store, |uow| {
        uow.insert_delivery_tracking(&delivery_tracking("company-default", "dt-1"))
            .expect("跟踪项应可写入");
        uow.insert_delivery_target(&delivery_target("dt-1", "t-1", "acme", "web"))
            .expect("目标应可写入");
    });
}

fn count(store: &SqliteStore, table: &str) -> i64 {
    store
        .read_connection()
        .query_row(&format!("SELECT COUNT(*) FROM {table}"), [], |row| {
            row.get(0)
        })
        .expect("应能计数")
}

/// 保存草稿只写出一行草稿与一条审计：没有 outbox 行，也没有版本推进。
#[test]
fn saving_a_draft_creates_no_outbound_action_and_does_not_bump_version() {
    let mut store = SqliteStore::in_memory(&config()).expect("内存库应可打开");
    seed_with_evidence(&mut store);

    let outcome = with_uow(&mut store, |uow| {
        uow.create_delivery_draft(&draft_command("key-draft-1", "人工正文"), 2_000)
    })
    .expect("草稿应可装配");

    assert!(outcome.recorded, "首次装配必须真写入");
    assert!(!outcome.replayed);
    assert_eq!(outcome.version, 1, "草稿不推进跟踪项版本");
    let version: i64 = store
        .read_connection()
        .query_row(
            "SELECT resource_version FROM delivery_tracking WHERE tracking_id = 'dt-1'",
            [],
            |row| row.get(0),
        )
        .expect("应能读版本");
    assert_eq!(version, 1, "库里版本也不动");
    assert_eq!(outcome.evidence_revision, "o-1", "无来源修订时退回观察 ID");
    assert_eq!(outcome.status, "draft");
    assert_eq!(count(&store, "delivery_drafts"), 1);
    assert_eq!(
        count(&store, "outbox_deliveries"),
        0,
        "保存草稿绝不能产生出站意图"
    );
    let audit: String = store
        .read_connection()
        .query_row(
            "SELECT action FROM audit_events WHERE action = 'create-draft'",
            [],
            |row| row.get(0),
        )
        .expect("应记一条起草审计");
    assert_eq!(audit, "create-draft");
}

/// 无模型路径：空 `--text` 用规则摘要，摘要带结论与证据修订，且判定没被草稿改动。
#[test]
fn empty_text_falls_back_to_the_rule_summary_without_changing_the_verdict() {
    let mut store = SqliteStore::in_memory(&config()).expect("内存库应可打开");
    seed_with_evidence(&mut store);
    let before = store
        .delivery_tracking_view("company-default", "dt-1")
        .expect("应能读视图")
        .expect("跟踪项应存在");
    let verdict_before = before.targets[0].verdict.clone();

    let outcome = with_uow(&mut store, |uow| {
        uow.create_delivery_draft(&draft_command("key-draft-2", ""), 2_000)
    })
    .expect("空正文应能装配");

    assert!(
        outcome.summary.contains("结论"),
        "摘要要能看到判定: {}",
        outcome.summary
    );
    assert!(
        outcome.summary.contains("o-1"),
        "摘要要列出所依据的证据修订: {}",
        outcome.summary
    );
    assert!(outcome.summary.contains("已知缺口"), "缺口必须显式列出");
    let after = store
        .delivery_tracking_view("company-default", "dt-1")
        .expect("应能读视图")
        .expect("跟踪项应存在");
    assert_eq!(
        after.targets[0].verdict, verdict_before,
        "起草不得改变覆盖结论"
    );
}

/// 同一内容、不同幂等键：同 ID 只读回，不写第二份草稿，也不再记审计。
#[test]
fn identical_content_lands_on_one_row_even_with_a_different_key() {
    let mut store = SqliteStore::in_memory(&config()).expect("内存库应可打开");
    seed_with_evidence(&mut store);

    let first = with_uow(&mut store, |uow| {
        uow.create_delivery_draft(&draft_command("key-a", "同一正文"), 2_000)
    })
    .expect("首次装配应成功");
    let second = with_uow(&mut store, |uow| {
        uow.create_delivery_draft(&draft_command("key-b", "同一正文"), 3_000)
    })
    .expect("重复装配应返回已有草稿");

    assert_eq!(second.draft_id, first.draft_id);
    assert!(!second.recorded, "第二次不应写新行");
    assert_eq!(count(&store, "delivery_drafts"), 1);
    assert_eq!(
        count(&store, "audit_events"),
        1,
        "重复装配不该在审计里多出一次事实"
    );
}

/// 同键重放返回首次结果，标 replayed。
#[test]
fn replayed_key_returns_the_first_result() {
    let mut store = SqliteStore::in_memory(&config()).expect("内存库应可打开");
    seed_with_evidence(&mut store);

    let first = with_uow(&mut store, |uow| {
        uow.create_delivery_draft(&draft_command("key-replay", "正文"), 2_000)
    })
    .expect("首次装配应成功");
    let replay = with_uow(&mut store, |uow| {
        uow.create_delivery_draft(&draft_command("key-replay", "正文"), 9_000)
    })
    .expect("重放应成功");

    assert!(replay.replayed);
    assert_eq!(
        replay.created_at, first.created_at,
        "重放返回当时的时间，不用今天重算"
    );
    assert_eq!(count(&store, "delivery_drafts"), 1);
}

/// 没有决定性观察就没有可重验的锚：拒绝，且不留草稿行。
#[test]
fn target_without_evidence_is_refused() {
    let mut store = SqliteStore::in_memory(&config()).expect("内存库应可打开");
    seed_without_evidence(&mut store);

    let err = with_uow(&mut store, |uow| {
        uow.create_delivery_draft(&draft_command("key-no-evidence", ""), 2_000)
    })
    .expect_err("没有证据时必须拒绝");

    assert!(
        matches!(err, StoreError::Draft(DraftError::NoEvidence)),
        "{err:?}"
    );
    assert_eq!(err.as_code(), Some("DRAFT_NO_EVIDENCE"));
    assert_eq!(count(&store, "delivery_drafts"), 0);
}

/// 目标不存在与收件人为空两条拒绝路径，分别指向「先挂目标」与「补收件人」。
#[test]
fn unlinked_target_and_empty_recipients_are_refused() {
    let mut store = SqliteStore::in_memory(&config()).expect("内存库应可打开");
    seed_with_evidence(&mut store);

    let mut unlinked = draft_command("key-unlinked", "");
    unlinked.target.customer_id = "other-customer".to_string();
    let err = with_uow(&mut store, |uow| {
        uow.create_delivery_draft(&unlinked, 2_000)
    })
    .expect_err("别家的目标不能挂到本跟踪项");
    assert!(
        matches!(
            err,
            StoreError::Delivery(DeliveryError::TargetNotInTracking { .. })
        ),
        "{err:?}"
    );

    let mut no_recipient = draft_command("key-no-recipient", "");
    no_recipient.recipients.clear();
    let err = with_uow(&mut store, |uow| {
        uow.create_delivery_draft(&no_recipient, 2_000)
    })
    .expect_err("没有收件人不能起草");
    assert_eq!(err.as_code(), Some("DRAFT_RECIPIENT_REQUIRED"));
}

/// 人工补充的缺口进摘要，且摘要不说「已修复」。
#[test]
fn human_gaps_are_merged_into_the_summary() {
    let mut store = SqliteStore::in_memory(&config()).expect("内存库应可打开");
    seed_with_evidence(&mut store);
    let mut command = draft_command("key-gaps", "");
    command.gaps.push("客户尚未确认窗口".to_string());

    let outcome = with_uow(&mut store, |uow| uow.create_delivery_draft(&command, 2_000))
        .expect("带缺口的草稿应可装配");

    assert!(outcome.summary.contains("客户尚未确认窗口"));
    assert!(
        !outcome.summary.contains("已修复"),
        "有缺口时不得声称已修复"
    );
    let gaps_json: String = store
        .read_connection()
        .query_row(
            "SELECT gaps_json FROM delivery_drafts WHERE draft_id = ?1",
            params![outcome.draft_id],
            |row| row.get(0),
        )
        .expect("应能读回缺口");
    assert!(gaps_json.contains("客户尚未确认窗口"));
}

/// C13：换起草人、换正文（含无模型规则摘要）都不改变覆盖结论与证据修订。
/// 起草与验收分别记录：两版审计各记一人，验证记录不动，outbox 仍为空。
#[test]
fn changing_the_drafter_leaves_the_verdict_and_evidence_untouched() {
    let mut store = SqliteStore::in_memory(&config()).expect("内存库应可打开");
    seed_with_evidence(&mut store);
    let before = store
        .delivery_tracking_view("company-default", "dt-1")
        .expect("应能读视图")
        .expect("跟踪项应存在");

    let alice = with_uow(&mut store, |uow| {
        uow.create_delivery_draft(
            &draft_command_as("key-c13-alice", "人工正文 A", "alice"),
            2_000,
        )
    })
    .expect("第一版应可保存");
    // 空正文走规则摘要：不引入模型，也不把「谁起草的」当判定输入。
    let bob = with_uow(&mut store, |uow| {
        uow.create_delivery_draft(&draft_command_as("key-c13-bob", "", "bob"), 3_000)
    })
    .expect("第二版应可保存");

    let after = store
        .delivery_tracking_view("company-default", "dt-1")
        .expect("应能读视图")
        .expect("跟踪项应存在");
    assert_eq!(
        before.targets[0].verdict, after.targets[0].verdict,
        "换执行者不得改变结论"
    );
    assert_eq!(
        before.targets[0].evidence_revision, after.targets[0].evidence_revision,
        "换执行者不得改变证据修订"
    );
    assert_eq!(bob.draft_id, alice.draft_id, "同一锚点仍是同一份草稿");
    assert_eq!(bob.revision, 2);
    assert_eq!(count(&store, "delivery_drafts"), 1);
    assert_eq!(count(&store, "outbox_deliveries"), 0, "草稿不外发");

    let actors: Vec<String> = store
        .read_connection()
        .prepare(
            "SELECT actor_id FROM audit_events WHERE action = 'create-draft' ORDER BY sequence",
        )
        .expect("应能查审计")
        .query_map([], |row| row.get(0))
        .expect("应能取审计行")
        .collect::<Result<_, _>>()
        .expect("应能读审计人");
    assert_eq!(actors, vec!["alice", "bob"], "两版各自记录起草人");

    let verification: String = store
        .read_connection()
        .query_row("SELECT state FROM verification_records", [], |row| {
            row.get(0)
        })
        .expect("验收记录应仍在");
    assert_eq!(verification, "verified", "起草不得改写验收结论");
}

/// 改正文是同一份草稿的下一版，不是第二份草稿：revision +1 且只有一行。
#[test]
fn editing_the_text_bumps_revision_instead_of_creating_another_draft() {
    let mut store = SqliteStore::in_memory(&config()).expect("内存库应可打开");
    seed_with_evidence(&mut store);

    let first = with_uow(&mut store, |uow| {
        uow.create_delivery_draft(&draft_command("key-r1", "第一版正文"), 2_000)
    })
    .expect("第一版应可保存");
    let edited = with_uow(&mut store, |uow| {
        uow.create_delivery_draft(&draft_command("key-r2", "第二版正文"), 3_000)
    })
    .expect("修改应可保存");

    assert_eq!(edited.draft_id, first.draft_id, "同一锚点仍是同一份草稿");
    assert!(edited.recorded, "有实际改动就算保存了一版");
    assert_eq!(edited.revision, 2);
    assert_eq!(count(&store, "delivery_drafts"), 1);
    assert_eq!(count(&store, "audit_events"), 2, "两版各留一次审计");
    let text: String = store
        .read_connection()
        .query_row(
            "SELECT text FROM delivery_drafts WHERE draft_id = ?1",
            params![edited.draft_id],
            |row| row.get(0),
        )
        .expect("应能读回正文");
    assert_eq!(text, "第二版正文");
}
