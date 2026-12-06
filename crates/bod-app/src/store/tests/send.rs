//! 发送（P8 7.5.3.5）：受理登记、出站前阻断、回包未知先对账。
//!
//! 这些用例直接打真实 SQLite：outbox 行、意图状态、草稿状态与审计必须在同一事务边界里
//! 一起改变，替身证明不了「受理前不留待发意图」。

use super::*;

use crate::delivery_api::TargetRef;
use crate::delivery_draft::CreateDraftCommand;
use crate::delivery_send::{ReconcileResult, SendDraftCommand, SendError, send_intent_id};

const COMPANY: &str = "company-default";
const ACTOR: &str = "alice";

fn seed(store: &mut SqliteStore, release_operator: bool) {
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
    if release_operator {
        store
            .execute_batch_for_test(
                "INSERT INTO release_operators \
                    (company_id, principal_id, revision, active, updated_at_ms) \
                 VALUES ('company-default', 'alice', 1, 1, 1)",
            )
            .expect("发布操作人应可登记");
    }
}

fn facts(store: &SqliteStore) -> crate::authorization::StageFacts {
    store
        .stage_facts(COMPANY, &DomainId::new(ACTOR))
        .expect("授权事实应可装配")
}

fn draft_command(key: &str) -> CreateDraftCommand {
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
        text: "已修复".to_string(),
        actor_id: ACTOR.to_string(),
        correlation_id: "req-draft".to_string(),
        decided_at: "2026-11-23T10:00:00Z".to_string(),
        evidence_revision: String::new(),
    }
}

fn create_draft(store: &mut SqliteStore, key: &str) -> (String, u64, String) {
    let outcome = with_uow(store, |uow| {
        uow.create_delivery_draft(&draft_command(key), 2_000)
    })
    .expect("草稿应可装配");
    (
        outcome.draft_id,
        outcome.revision,
        outcome.evidence_revision,
    )
}

fn send_command(key: &str, draft: &str, revision: u64, evidence: &str) -> SendDraftCommand {
    SendDraftCommand {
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
    }
}

fn rollback(store: &mut SqliteStore) {
    with_uow(store, |uow| {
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
}

fn count(store: &SqliteStore, table: &str) -> i64 {
    store
        .read_connection()
        .query_row(&format!("SELECT COUNT(*) FROM {table}"), [], |row| {
            row.get(0)
        })
        .expect("应能计数")
}

fn column(store: &SqliteStore, sql: &str) -> String {
    store
        .read_connection()
        .query_row(sql, [], |row| row.get(0))
        .expect("应能读到状态")
}

/// 受理只登记意图：outbox 是 prepared，送达状态是 unknown，草稿仍在 draft。
#[test]
fn acceptance_registers_an_intent_without_any_channel_call() {
    let mut store = SqliteStore::in_memory(&config()).expect("内存库应可打开");
    seed(&mut store, true);
    let (draft, revision, evidence) = create_draft(&mut store, "draft-key");
    let command = send_command("send-key", &draft, revision, &evidence);
    let facts = facts(&store);

    let outcome = with_uow(&mut store, |uow| {
        uow.send_delivery_draft(&command, &facts, 3_000)
    })
    .expect("发布操作人应能受理发送");

    assert_eq!(outcome.send_intent_id, send_intent_id(&command));
    assert!(outcome.registered);
    assert_eq!(
        outcome.delivery_status,
        crate::delivery_api::DeliveryStatus::Unknown
    );
    assert!(!outcome.replayed);
    assert_eq!(count(&store, "delivery_send_intents"), 1);
    assert_eq!(count(&store, "outbox_deliveries"), 1, "只登记一条出站意图");
    assert_eq!(
        column(&store, "SELECT status FROM delivery_send_intents"),
        "prepared"
    );
    assert_eq!(
        column(&store, "SELECT status FROM delivery_drafts"),
        "draft"
    );
    assert_eq!(count(&store, "audit_events"), 2, "起草与受理各一条审计");
    // 绑定行自己记「发给哪个客户目标的哪一版」：不靠事后顺草稿现查（`026`）。
    assert_eq!(
        column(
            &store,
            "SELECT target_id FROM delivery_send_intent_bindings"
        ),
        "t-1"
    );
    assert_eq!(
        column(
            &store,
            "SELECT project_id FROM delivery_send_intent_bindings"
        ),
        "project-1"
    );
}

#[test]
fn resume_identifies_only_consistently_bound_unknown_send_actions() {
    let mut store = SqliteStore::in_memory(&config()).expect("内存库应可打开");
    seed(&mut store, true);
    let (draft, revision, evidence) = create_draft(&mut store, "draft-key");
    let command = send_command("send-key", &draft, revision, &evidence);
    let facts = facts(&store);
    let outcome = with_uow(&mut store, |uow| {
        uow.send_delivery_draft(&command, &facts, 3_000)
    })
    .expect("受理应成功");
    store
        .execute_batch_for_test(
            "UPDATE outbox_deliveries SET status = 'unknown';
         INSERT INTO outbox_deliveries (event_or_command_id, destination_id, company_id,
             queue_key, request_digest, status, attempts, next_due_at_ms, created_at_ms)
         SELECT event_or_command_id, 'other-channel', company_id, queue_key, request_digest,
             'unknown', 1, 0, 3001 FROM outbox_deliveries LIMIT 1;",
        )
        .expect("注入未知结果与目的地不匹配的行");
    let snapshot = store.inspect_resume(COMPANY, "project-1").expect("接续");
    assert_eq!(snapshot.unknown_actions.len(), 2);
    let known = snapshot
        .unknown_actions
        .iter()
        .find(|a| a.destination_id == "channel-acme")
        .unwrap();
    assert_eq!(known.event_or_command_id, outcome.send_intent_id);
    assert_eq!(known.project_id.as_deref(), Some("project-1"));
    assert_eq!(known.target_id.as_deref(), Some("t-1"));
    let unbound = snapshot
        .unknown_actions
        .iter()
        .find(|a| a.destination_id == "other-channel")
        .unwrap();
    assert_eq!(unbound.project_id, None);
    assert_eq!(unbound.target_id, None);
    assert_eq!(
        store
            .inspect_resume(COMPANY, "project-other")
            .unwrap()
            .unknown_actions
            .len(),
        2,
        "公司级视图不应静默丢弃其他项目或未归属的未知动作"
    );

    // P2 任务 3.1 前置：未知动作也要带上下文引用，且未登记时是「查过、没有」。
    for action in &snapshot.unknown_actions {
        assert_eq!(
            action.context_refs.state,
            crate::context_refs::ContextRefState::Absent,
            "没登记时必须是 absent，不是一个空结构：{action:?}"
        );
        assert!(action.context_refs.decision_ref.is_none());
    }

    // 只给已绑定的那条登记引用：另一条不得被顺带点亮（读面按「事件 + 目的地」精确取）。
    let subject_id =
        crate::context_refs::resume_action_subject_id(&outcome.send_intent_id, "channel-acme");
    store
        .record_context_refs(&crate::store::context_refs::NewContextRefs {
            ref_id: "ctx-resume-1",
            company_id: COMPANY,
            project_id: "project-1",
            subject_kind: crate::context_refs::SUBJECT_RESUME_ACTION,
            subject_id: &subject_id,
            schema_version: 1,
            columns: crate::context_refs::ContextRefColumns {
                decision_ref: "",
                mandate_ref: "mandate-9",
                session_ref: "",
                source_event_id: &outcome.send_intent_id,
                milestone: "ms-3",
            },
            written_at_ms: 3_500,
        })
        .expect("接续动作的引用应可登记");
    let after = store.inspect_resume(COMPANY, "project-1").expect("接续");
    let lit = after
        .unknown_actions
        .iter()
        .find(|a| a.destination_id == "channel-acme")
        .expect("已绑定的未知动作仍在");
    assert_eq!(
        lit.context_refs.state,
        crate::context_refs::ContextRefState::Present
    );
    assert_eq!(
        lit.context_refs.source_event_id.as_deref(),
        Some(outcome.send_intent_id.as_str())
    );
    assert_eq!(lit.context_refs.mandate_ref.as_deref(), Some("mandate-9"));
    let untouched = after
        .unknown_actions
        .iter()
        .find(|a| a.destination_id == "other-channel")
        .expect("未绑定的未知动作仍在");
    assert_eq!(
        untouched.context_refs.state,
        crate::context_refs::ContextRefState::Absent,
        "同一公司的另一条未知动作不该被顺带点亮"
    );
}

#[test]
fn project_resume_filters_unknown_actions_and_denies_other_scopes() {
    use crate::authorization::{Principal, PrincipalKind};
    use crate::delivery_api::{ProjectResumeRead, TrackingRead};
    use crate::store::read_port::StoreTrackingRead;

    let mut store = SqliteStore::in_memory(&config()).unwrap();
    seed(&mut store, true);
    let (draft, revision, evidence) = create_draft(&mut store, "draft-key");
    let command = send_command("send-key", &draft, revision, &evidence);
    let facts = facts(&store);
    with_uow(&mut store, |uow| {
        uow.send_delivery_draft(&command, &facts, 3_000)
    })
    .unwrap();
    store.execute_batch_for_test(
        "UPDATE outbox_deliveries SET status = 'unknown';
         INSERT INTO outbox_deliveries (event_or_command_id, destination_id, company_id, queue_key, request_digest, status, attempts, next_due_at_ms, created_at_ms)
         VALUES ('unbound-secret', 'private-destination', 'company-default', 'q', 'd', 'unknown', 1, 0, 1);
         INSERT INTO project_members (company_id, project_id, principal_id, kind, revision, active, updated_at_ms)
         VALUES ('company-default', 'project-1', 'member', 'user', 1, 1, 1),
                ('company-default', 'project-1', 'customer', 'user', 1, 1, 1);
         INSERT INTO customer_bindings (company_id, principal_id, customer_id, revision, active, updated_at_ms)
         VALUES ('company-default', 'customer', 'acme', 1, 1, 1);"
    ).unwrap();
    let reader = StoreTrackingRead::new(store);
    let principal = |id: &str| Principal {
        id: DomainId::new(id),
        kind: PrincipalKind::User,
        claimed_roles: vec![],
    };
    let ProjectResumeRead::Visible(snapshot) = reader
        .project_resume(COMPANY, "project-1", &principal("member"))
        .unwrap()
    else {
        panic!("成员应可读")
    };
    assert_eq!(snapshot.unknown_actions.len(), 1);
    assert_eq!(
        snapshot.unknown_actions[0].project_id.as_deref(),
        Some("project-1")
    );
    assert!(matches!(
        reader
            .project_resume(COMPANY, "project-2", &principal("member"))
            .unwrap(),
        ProjectResumeRead::NotFound
    ));
    assert!(matches!(
        reader
            .project_resume(COMPANY, "project-1", &principal("stranger"))
            .unwrap(),
        ProjectResumeRead::NotFound
    ));
    assert!(matches!(
        reader
            .project_resume(COMPANY, "project-1", &principal("customer"))
            .unwrap(),
        ProjectResumeRead::NotFound
    ));
    assert!(matches!(
        reader
            .project_resume("company-other", "project-1", &principal("member"))
            .unwrap(),
        ProjectResumeRead::NotFound
    ));
}

#[test]
fn project_resume_rejects_revoked_subject_even_with_membership() {
    use crate::authorization::{Principal, PrincipalKind};
    use crate::delivery_api::{ProjectResumeRead, TrackingRead};
    use crate::store::read_port::StoreTrackingRead;
    let store = SqliteStore::in_memory(&config()).unwrap();
    store.execute_batch_for_test(
        "INSERT INTO project_members (company_id, project_id, principal_id, kind, revision, active, updated_at_ms)
         VALUES ('company-default', 'project-1', 'member', 'user', 1, 1, 1);
         INSERT INTO authorization_revocations (company_id, revision, principal_id, revoked_at_ms)
         VALUES ('company-default', 2, 'member', 2);"
    ).unwrap();
    let reader = StoreTrackingRead::new(store);
    let actor = Principal {
        id: DomainId::new("member"),
        kind: PrincipalKind::User,
        claimed_roles: vec![],
    };
    assert!(matches!(
        reader.project_resume(COMPANY, "project-1", &actor).unwrap(),
        ProjectResumeRead::Revoked
    ));
}

/// 项目成员不够：发送要求 Release，名单空时 fail-closed。
#[test]
fn membership_alone_cannot_send() {
    let mut store = SqliteStore::in_memory(&config()).expect("内存库应可打开");
    seed(&mut store, false);
    let (draft, revision, evidence) = create_draft(&mut store, "draft-key");
    let command = send_command("send-key", &draft, revision, &evidence);
    let facts = facts(&store);

    let err = with_uow(&mut store, |uow| {
        uow.send_delivery_draft(&command, &facts, 3_000)
    })
    .expect_err("没有发布授权必须拒绝");

    assert!(
        matches!(err, StoreError::Send(SendError::NotReleaseOperator)),
        "{err:?}"
    );
    assert_eq!(err.as_code(), Some("SEND_NOT_RELEASE_OPERATOR"));
    assert_eq!(
        count(&store, "outbox_deliveries"),
        0,
        "被拒时不能留下待发意图"
    );
    assert_eq!(count(&store, "delivery_send_intents"), 0);
}

/// 受理前证据变了：转待重审、拒绝，且 outbox 里没有这条意图。
#[test]
fn evidence_change_before_acceptance_leaves_no_outbox() {
    let mut store = SqliteStore::in_memory(&config()).expect("内存库应可打开");
    seed(&mut store, true);
    let (draft, revision, evidence) = create_draft(&mut store, "draft-key");
    rollback(&mut store);
    let command = send_command("send-key", &draft, revision, &evidence);
    let facts = facts(&store);

    let err = with_uow(&mut store, |uow| {
        uow.send_delivery_draft(&command, &facts, 3_000)
    })
    .expect_err("证据变化后旧草稿不能发");

    assert!(
        matches!(err, StoreError::Send(SendError::EvidenceChanged { .. })),
        "{err:?}"
    );
    assert_eq!(err.as_code(), Some("SEND_EVIDENCE_CHANGED"));
    assert_eq!(
        column(&store, "SELECT status FROM delivery_drafts"),
        "pending-review"
    );
    assert_eq!(count(&store, "outbox_deliveries"), 0);
    assert_eq!(count(&store, "delivery_send_intents"), 0);
}

/// 入队后证据变了：出站前阻断，意图转待重审但仍可查，outbox 行不丢弃。
#[test]
fn evidence_change_after_enqueue_blocks_and_keeps_the_intent_queryable() {
    let mut store = SqliteStore::in_memory(&config()).expect("内存库应可打开");
    seed(&mut store, true);
    let (draft, revision, evidence) = create_draft(&mut store, "draft-key");
    let command = send_command("send-key", &draft, revision, &evidence);
    let facts = facts(&store);
    let sent = with_uow(&mut store, |uow| {
        uow.send_delivery_draft(&command, &facts, 3_000)
    })
    .expect("首次受理应成功");
    rollback(&mut store);

    let err = with_uow(&mut store, |uow| {
        uow.recheck_send_intent(
            COMPANY,
            &sent.send_intent_id,
            &facts,
            ACTOR,
            "req-check",
            "2026-11-23T12:00:00Z",
            4_000,
        )
    })
    .expect_err("出站前必须阻断");

    // 阻断走独立码：本次调用已经改过状态并写了 `block-send` 审计，
    // 与「意图早就是待重审、一行都没写」不是同一件事。
    assert_eq!(err.as_code(), Some("SEND_BLOCKED"), "{err:?}");
    assert_eq!(
        column(&store, "SELECT status FROM delivery_send_intents"),
        "pending-review"
    );
    assert_eq!(
        column(&store, "SELECT status FROM delivery_drafts"),
        "pending-review"
    );
    assert_eq!(
        count(&store, "outbox_deliveries"),
        1,
        "不能静默丢弃已入队意图"
    );
    let reason: String = store
        .read_connection()
        .query_row(
            "SELECT block_reason FROM delivery_send_intents",
            [],
            |row| row.get(0),
        )
        .expect("应能读到阻断原因");
    assert!(reason.contains("证据已变化"), "{reason}");
}

/// 重验通过只给放行结论：本仓没有渠道调用点，所以不写「已送达」。
#[test]
fn passing_recheck_does_not_claim_delivery() {
    let mut store = SqliteStore::in_memory(&config()).expect("内存库应可打开");
    seed(&mut store, true);
    let (draft, revision, evidence) = create_draft(&mut store, "draft-key");
    let command = send_command("send-key", &draft, revision, &evidence);
    let facts = facts(&store);
    let sent = with_uow(&mut store, |uow| {
        uow.send_delivery_draft(&command, &facts, 3_000)
    })
    .expect("受理应成功");

    let checked = with_uow(&mut store, |uow| {
        uow.recheck_send_intent(
            COMPANY,
            &sent.send_intent_id,
            &facts,
            ACTOR,
            "req-check",
            "2026-11-23T12:00:00Z",
            4_000,
        )
    })
    .expect("证据未变应放行");

    assert!(checked.ready);
    assert!(checked.note.contains("未外发"), "{}", checked.note);
    assert_eq!(count(&store, "outbox_deliveries"), 1);
    assert_eq!(count(&store, "audit_events"), 2, "只读重验不该多出业务事实");
}

/// 回包丢失：状态 unknown → 对账，不重发、不记失败。
#[test]
fn unknown_reply_enters_reconciliation_without_resending() {
    let mut store = SqliteStore::in_memory(&config()).expect("内存库应可打开");
    seed(&mut store, true);
    let (draft, revision, evidence) = create_draft(&mut store, "draft-key");
    let command = send_command("send-key", &draft, revision, &evidence);
    let facts = facts(&store);
    let sent = with_uow(&mut store, |uow| {
        uow.send_delivery_draft(&command, &facts, 3_000)
    })
    .expect("受理应成功");

    let reconciled = with_uow(&mut store, |uow| {
        uow.reconcile_send_intent(
            COMPANY,
            &sent.send_intent_id,
            ReconcileResult::Unknown,
            ACTOR,
            "req-reconcile",
            "2026-11-23T12:00:00Z",
            4_000,
        )
    })
    .expect("对账应可登记");

    assert_eq!(reconciled.result, "unknown");
    assert_eq!(reconciled.intent_status, "reconciling");
    assert_eq!(
        reconciled.delivery_status,
        crate::delivery_api::DeliveryStatus::Unknown
    );
    assert_eq!(count(&store, "outbox_deliveries"), 1, "对账不得重发");
    assert_eq!(count(&store, "audit_events"), 3, "对账留一条审计");
}

/// 查证确实未发出：转待重审，人工重走发送，不自动补发。
#[test]
fn confirmed_not_dispatched_returns_to_review() {
    let mut store = SqliteStore::in_memory(&config()).expect("内存库应可打开");
    seed(&mut store, true);
    let (draft, revision, evidence) = create_draft(&mut store, "draft-key");
    let command = send_command("send-key", &draft, revision, &evidence);
    let facts = facts(&store);
    let sent = with_uow(&mut store, |uow| {
        uow.send_delivery_draft(&command, &facts, 3_000)
    })
    .expect("受理应成功");

    let outcome = with_uow(&mut store, |uow| {
        uow.reconcile_send_intent(
            COMPANY,
            &sent.send_intent_id,
            ReconcileResult::NotDispatched,
            ACTOR,
            "req-reconcile",
            "2026-11-23T12:00:00Z",
            4_000,
        )
    })
    .expect("对账应可登记");

    assert_eq!(outcome.intent_status, "pending-review");
    assert_eq!(
        column(&store, "SELECT status FROM delivery_drafts"),
        "pending-review"
    );
    assert_eq!(
        count(&store, "outbox_deliveries"),
        1,
        "不自动补发第二份意图"
    );
}

// ---------------------------------------------------------------------------
// T04 通道绑定（v1.3.3 §15）：意图记的通道必须真有对应的出站条目
// ---------------------------------------------------------------------------

/// 把出站台账的通道改掉，模拟「意图与 outbox 指向不同通道」。
///
/// 这是唯一能造成「绑定不成立」的现实路径：`send` 在同一事务里写两行，
/// 只有事后被别的写者改过（或迁移回填错位）才会分叉。测试就按这条路构造。
fn diverge_outbox_channel(store: &SqliteStore, channel: &str) {
    store
        .conn
        .execute(
            "UPDATE outbox_deliveries SET destination_id = ?1",
            params![channel],
        )
        .expect("改 outbox 通道应成功");
}

/// 出站前发现通道绑定不成立：阻断、转待重审、留 `block-send`，且不丢 outbox 行。
///
/// 关键断言是**阻断码里说清是哪个通道**：只说「意图不存在」会把人引去核对
/// `--intent` 有没有抄错，而真正要核对的是两处通道是否指向同一个。
#[test]
fn recheck_blocks_when_the_intent_channel_has_no_outbox_row() {
    let mut store = SqliteStore::in_memory(&config()).expect("内存库应可打开");
    seed(&mut store, true);
    let (draft, revision, evidence) = create_draft(&mut store, "draft-key");
    let command = send_command("send-key", &draft, revision, &evidence);
    let facts = facts(&store);
    let sent = with_uow(&mut store, |uow| {
        uow.send_delivery_draft(&command, &facts, 3_000)
    })
    .expect("首次受理应成功");

    // 出站台账被改成另一个通道：意图上记的 channel-acme 在这一行上已经不存在。
    // 不追加回滚观察——让证据保持与受理时一致，这样通道绑定是**唯一**失效项，
    // 断言「reason 里是通道」就证明这一项确实被查到了，而不是被证据检查先挡住。
    diverge_outbox_channel(&store, "channel-moved");

    let err = with_uow(&mut store, |uow| {
        uow.recheck_send_intent(
            COMPANY,
            &sent.send_intent_id,
            &facts,
            ACTOR,
            "req-check",
            "2026-11-23T12:00:00Z",
            4_000,
        )
    })
    .expect_err("绑定的通道没有出站条目时必须阻断");

    // 阻断仍走 `SEND_BLOCKED`（本次已改状态 + 已写审计），原因里点明通道与 outbox。
    assert_eq!(err.as_code(), Some("SEND_BLOCKED"), "{err:?}");
    let reason: String = store
        .read_connection()
        .query_row(
            "SELECT block_reason FROM delivery_send_intents",
            [],
            |row| row.get(0),
        )
        .expect("应能读到阻断原因");
    assert!(
        reason.contains("channel-acme"),
        "要点明绑定的通道：{reason}"
    );
    assert!(reason.contains("outbox"), "要指出核对对象：{reason}");

    assert_eq!(
        column(&store, "SELECT status FROM delivery_send_intents"),
        "pending-review"
    );
    assert_eq!(
        column(&store, "SELECT status FROM delivery_drafts"),
        "pending-review"
    );
    assert_eq!(
        count(&store, "outbox_deliveries"),
        1,
        "绑定不成立也不能扔 outbox 行：那是唯一能查到原派发目标的地方"
    );
    assert_eq!(
        count(&store, "audit_events WHERE action = 'block-send'"),
        1,
        "一次阻断只写一条审计：理由留在 basis 里，不另起一条 denied"
    );
    let basis: String = store
        .read_connection()
        .query_row(
            "SELECT basis FROM audit_events WHERE action = 'block-send'",
            [],
            |row| row.get(0),
        )
        .expect("应能读到阻断审计");
    assert!(basis.starts_with("block-send:"), "{basis}");
}

/// 对账指向一处不存在的绑定：报 `SEND_CHANNEL_UNBOUND`，不是「意图不存在」。
///
/// 这两种「查不到」的处置相反：意图不存在要核对入参；绑定不一致要核对两处通道。
/// 合成一档会让运维在两个完全不同的动作之间猜。
#[test]
fn reconcile_reports_an_unbound_channel_instead_of_a_missing_intent() {
    let mut store = SqliteStore::in_memory(&config()).expect("内存库应可打开");
    seed(&mut store, true);
    let (draft, revision, evidence) = create_draft(&mut store, "draft-key");
    let command = send_command("send-key", &draft, revision, &evidence);
    let facts = facts(&store);
    let sent = with_uow(&mut store, |uow| {
        uow.send_delivery_draft(&command, &facts, 3_000)
    })
    .expect("首次受理应成功");

    diverge_outbox_channel(&store, "channel-moved");

    let err = with_uow(&mut store, |uow| {
        uow.reconcile_send_intent(
            COMPANY,
            &sent.send_intent_id,
            ReconcileResult::Unknown,
            ACTOR,
            "req-reconcile",
            "2026-11-23T12:30:00Z",
            4_000,
        )
    })
    .expect_err("绑定不一致时不能对账");

    assert_eq!(err.as_code(), Some("SEND_CHANNEL_UNBOUND"), "{err:?}");
    // 对账没写成：状态、草稿、outbox 逐字未改。
    assert_eq!(
        column(&store, "SELECT status FROM delivery_send_intents"),
        "prepared"
    );
    assert_eq!(
        column(&store, "SELECT status FROM delivery_drafts"),
        "draft"
    );
    assert_eq!(
        column(&store, "SELECT destination_id FROM outbox_deliveries"),
        "channel-moved",
        "拒绝路径不改出站台账"
    );
    assert_eq!(
        count(&store, "audit_events WHERE action = 'reconcile-send'"),
        0,
        "一行没写就不留 allowed 审计"
    );
}

// ---------------------------------------------------------------------------
// T04 目标绑定（v1.3.3 §15）：意图自己记目标，绑不上或对不上都不得外发
// ---------------------------------------------------------------------------

/// 给同一跟踪项加第二个目标，用来模拟「绑定被改成另一个目标」。
fn add_second_target(store: &mut SqliteStore) {
    with_uow(store, |uow| {
        uow.insert_delivery_target(&delivery_target("dt-1", "t-2", "acme", "api"))
            .expect("第二个目标应可写入");
    });
}

/// 出站前发现绑定记的目标与草稿指向的不是同一个：阻断、转待重审、不留一份能发的意图。
///
/// 这条状态只有两个来源：事后被别的写者改过，或绑定行被别的库版本写错。
/// 两种都不该靠「再查一遍草稿」蒙过去——绑定自己记目标，就是为了此刻能对比。
#[test]
fn recheck_blocks_when_the_bound_target_is_not_the_drafts_target() {
    let mut store = SqliteStore::in_memory(&config()).expect("内存库应可打开");
    seed(&mut store, true);
    let (draft, revision, evidence) = create_draft(&mut store, "draft-key");
    let command = send_command("send-key", &draft, revision, &evidence);
    let facts = facts(&store);
    let sent = with_uow(&mut store, |uow| {
        uow.send_delivery_draft(&command, &facts, 3_000)
    })
    .expect("首次受理应成功");

    add_second_target(&mut store);
    store
        .conn
        .execute(
            "UPDATE delivery_send_intent_bindings SET target_id = 't-2'",
            [],
        )
        .expect("t-2 属于同一跟踪项，外键放行（模拟外部改写）");

    let err = with_uow(&mut store, |uow| {
        uow.recheck_send_intent(
            COMPANY,
            &sent.send_intent_id,
            &facts,
            ACTOR,
            "req-check",
            "2026-11-23T12:00:00Z",
            4_000,
        )
    })
    .expect_err("目标对不上时必须阻断");

    // 阻断仍走 `SEND_BLOCKED`（本次已改状态 + 已写审计），原因里点明两个目标。
    assert_eq!(err.as_code(), Some("SEND_BLOCKED"), "{err:?}");
    let reason: String = store
        .read_connection()
        .query_row(
            "SELECT block_reason FROM delivery_send_intents",
            [],
            |row| row.get(0),
        )
        .expect("应能读到阻断原因");
    assert!(reason.contains("t-2") && reason.contains("t-1"), "{reason}");
    assert_eq!(
        column(&store, "SELECT status FROM delivery_send_intents"),
        "pending-review"
    );
    assert_eq!(
        column(&store, "SELECT status FROM delivery_drafts"),
        "pending-review"
    );
    assert_eq!(
        count(&store, "outbox_deliveries"),
        1,
        "阻断不能顺手扔掉 outbox 行：那是唯一能查到原派发目标的地方"
    );
}

/// 恢复出来的旧意图没有绑定行：必须是独立码，且处置是「作废重受理」。
///
/// 这不是编出来的场景——`026` 之前登记的意图、从旧备份恢复的库、被手工改过的行
/// 都会落到这里。按草稿今天指向的目标替它补一个答案，等于用今天的草稿解释当初发的是什么。
#[test]
fn recheck_refuses_an_intent_without_any_target_binding() {
    let mut store = SqliteStore::in_memory(&config()).expect("内存库应可打开");
    seed(&mut store, true);
    let (draft, revision, evidence) = create_draft(&mut store, "draft-key");
    let facts = facts(&store);

    // 直接写一条没有绑定的意图：模拟 `026` 之前的旧行（当时没有绑定表）。
    store
        .execute_batch_for_test(&format!(
            "INSERT INTO delivery_send_intents (
                send_intent_id, company_id, tracking_id, draft_id, target_channel,
                text_revision, evidence_revision, status, accepted_by,
                created_at_ms, updated_at_ms)
             VALUES ('si-legacy', '{COMPANY}', 'dt-1', '{draft}', 'channel-acme',
                {revision}, '{evidence}', 'prepared', 'alice', 1, 1)"
        ))
        .expect("旧意图应可写入（绑定表出现之前的形状）");

    let err = with_uow(&mut store, |uow| {
        uow.recheck_send_intent(
            COMPANY,
            "si-legacy",
            &facts,
            ACTOR,
            "req-check",
            "2026-11-23T12:00:00Z",
            4_000,
        )
    })
    .expect_err("没有目标绑定不得放行");

    assert_eq!(err.as_code(), Some("SEND_BLOCKED"), "{err:?}");
    let reason: String = store
        .read_connection()
        .query_row(
            "SELECT block_reason FROM delivery_send_intents WHERE send_intent_id = 'si-legacy'",
            [],
            |row| row.get(0),
        )
        .expect("应能读到阻断原因");
    assert!(
        reason.contains("没有目标绑定"),
        "要说清缺的是绑定，不是「目标不一致」：{reason}"
    );
    assert!(reason.contains("作废"), "要给出唯一正确处置：{reason}");
    assert_eq!(
        column(
            &store,
            "SELECT status FROM delivery_send_intents WHERE send_intent_id = 'si-legacy'"
        ),
        "pending-review",
        "旧意图也要转待重审，不能被静默留在 prepared"
    );
    assert_eq!(
        column(&store, "SELECT status FROM delivery_drafts"),
        "pending-review"
    );
}

/// 库层拒绝「空目标」与「别家跟踪项的目标」：这两件事不能只靠应用层记得校验。
///
/// 绑定表用 CHECK + 复合外键表达，强度与 `delivery_observations` 同级——不是触发器那种
/// 可被 `PRAGMA recursive_triggers` 或批量导入绕过的软约束。
#[test]
fn the_database_refuses_a_binding_that_is_empty_or_from_another_tracking() {
    let mut store = SqliteStore::in_memory(&config()).expect("内存库应可打开");
    seed(&mut store, true);
    with_uow(&mut store, |uow| {
        uow.insert_delivery_tracking(&delivery_tracking(COMPANY, "dt-2"))
            .expect("第二个跟踪项应可写入");
        uow.insert_delivery_target(&delivery_target("dt-2", "t-9", "other", "web"))
            .expect("别家目标应可写入");
    });
    let (draft, revision, evidence) = create_draft(&mut store, "draft-key");
    let command = send_command("send-key", &draft, revision, &evidence);
    let facts = facts(&store);
    let sent = with_uow(&mut store, |uow| {
        uow.send_delivery_draft(&command, &facts, 3_000)
    })
    .expect("首次受理应成功");

    let empty = store.execute_batch_for_test(&format!(
        "INSERT INTO delivery_send_intent_bindings (
            send_intent_id, company_id, tracking_id, target_id, project_id, bound_at_ms)
         VALUES ('si-empty', '{COMPANY}', 'dt-1', '', 'project-1', 1)"
    ));
    assert!(
        matches!(&empty, Err(err) if err.to_string().contains("CHECK constraint failed")),
        "空目标必须由 CHECK 拒绝：{empty:?}"
    );

    let cross_tracking = store.execute_batch_for_test(&format!(
        "INSERT INTO delivery_send_intent_bindings (
            send_intent_id, company_id, tracking_id, target_id, project_id, bound_at_ms)
         VALUES ('si-cross', '{COMPANY}', 'dt-1', 't-9', 'project-1', 1)"
    ));
    assert!(
        matches!(&cross_tracking, Err(err) if err.to_string().contains("FOREIGN KEY constraint failed")),
        "别家跟踪项的目标必须由复合外键拒绝：{cross_tracking:?}"
    );

    assert_eq!(
        count(&store, "delivery_send_intent_bindings"),
        1,
        "两次拒绝都不该造出新的绑定行"
    );
    assert_eq!(
        column(
            &store,
            "SELECT target_id FROM delivery_send_intent_bindings"
        ),
        "t-1",
        "原来那条绑定不受影响"
    );
    assert_eq!(
        column(
            &store,
            "SELECT send_intent_id FROM delivery_send_intent_bindings"
        ),
        sent.send_intent_id,
        "一条意图只有一条绑定"
    );
}

/// 重开库时把旧意图的目标补上：回填既是**必须发生**的，也必须是**幂等**的。
///
/// 这条用例存在的理由很具体：`ADD COLUMN` 版本就是因为重开库报 duplicate column 被
/// 冒烟用例挡下来的。绑定表换成 `CREATE TABLE IF NOT EXISTS` + `INSERT ... WHERE NOT EXISTS`
/// 之后，「重开一次」与「重开两次」都必须只留一条绑定，否则等于用另一种方式重复同一个错。
#[test]
fn reopening_the_database_backfills_a_binding_only_once() {
    use std::path::PathBuf;
    use std::sync::atomic::{AtomicUsize, Ordering};

    static SEQ: AtomicUsize = AtomicUsize::new(0);
    fn temp_db() -> PathBuf {
        let n = SEQ.fetch_add(1, Ordering::Relaxed);
        std::env::temp_dir().join(format!("bod-send-backfill-{}-{n}.db", std::process::id()))
    }

    let path = temp_db();
    let mut store = SqliteStore::open(&path, &config()).expect("文件库应可打开");
    seed(&mut store, true);
    let (draft, revision, evidence) = create_draft(&mut store, "draft-key");
    // `026` 之前的形状：只有意图，没有绑定。
    store
        .execute_batch_for_test(&format!(
            "INSERT INTO delivery_send_intents (
                send_intent_id, company_id, tracking_id, draft_id, target_channel,
                text_revision, evidence_revision, status, accepted_by,
                created_at_ms, updated_at_ms)
             VALUES ('si-legacy', '{COMPANY}', 'dt-1', '{draft}', 'channel-acme',
                {revision}, '{evidence}', 'prepared', 'alice', 1, 1)"
        ))
        .expect("旧意图应可写入");
    assert_eq!(count(&store, "delivery_send_intent_bindings"), 0);
    drop(store);

    let store = SqliteStore::open(&path, &config()).expect("重开应成功：迁移必须幂等");
    assert_eq!(
        count(&store, "delivery_send_intent_bindings"),
        1,
        "回填应发生"
    );
    assert_eq!(
        column(
            &store,
            "SELECT target_id FROM delivery_send_intent_bindings"
        ),
        "t-1",
        "目标取自草稿"
    );
    assert_eq!(
        column(
            &store,
            "SELECT project_id FROM delivery_send_intent_bindings"
        ),
        "project-1",
        "项目取自跟踪项"
    );
    drop(store);

    let store = SqliteStore::open(&path, &config()).expect("第二次重开也应成功");
    assert_eq!(
        count(&store, "delivery_send_intent_bindings"),
        1,
        "回填必须幂等：重开两次仍只有一条绑定（主键也会挡，但不该靠主键报错来实现幂等）"
    );
}

/// 真实受理并发出后，送达证出现，但验收证**不会**因此出现（三证不可互推）。
///
/// 这是 `026` 绑定表顺带打开的读侧能力：`outbox_deliveries.event_or_command_id` 就是
/// `send_intent_id`，经绑定表可唯一恢复到目标。用真实受理链路而不是手工插行，
/// 是因为要证的正是「真实受理写下的那些行，读侧能不能认出来」。
#[test]
fn a_real_dispatch_shows_up_in_the_evidence_view_without_creating_acceptance_evidence() {
    use crate::delivery_evidence::EvidenceAvailability;

    let mut store = SqliteStore::in_memory(&config()).expect("内存库应可打开");
    seed(&mut store, true);
    let (draft, revision, evidence) = create_draft(&mut store, "draft-key");
    let command = send_command("send-key", &draft, revision, &evidence);
    let facts = facts(&store);
    let sent = with_uow(&mut store, |uow| {
        uow.send_delivery_draft(&command, &facts, 3_000)
    })
    .expect("首次受理应成功");

    let view = store
        .delivery_evidence_view(COMPANY, "dt-1", "t-1")
        .expect("读取应成功")
        .expect("目标应存在");

    assert_eq!(view.dispatch.availability, EvidenceAvailability::Found);
    assert_eq!(view.dispatch.refs.len(), 1);
    assert_eq!(view.dispatch.refs[0].id, sent.send_intent_id);
    let detail = &view.dispatch.refs[0].detail;
    assert!(detail.contains("destination=channel-acme"), "{detail}");
    assert!(detail.contains("outbox_status=prepared"), "{detail}");

    // 这条库里有部署观察（`seed` 的 o-1），但没有任何验收记录。
    assert_eq!(view.deployment.availability, EvidenceAvailability::Found);
    assert_eq!(
        view.acceptance.availability,
        EvidenceAvailability::Absent,
        "发出去了不等于验收过：外发结果不能反向证明验收"
    );
    assert!(!view.all_found());
}
