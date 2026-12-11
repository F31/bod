//! 持续观察委任（P8 7.3）：真库用例。
//!
//! 这里要证明的是「委任是写入闸门、不是装饰字段」：
//! 到期、目标不符、委任撤销、主体撤权都必须真的挡住新观察；历史观察仍可查；
//! 对外 DTO 的 verdict 必须换成 stale/unknown，不能回显上一次结论。

use super::*;

use crate::delivery_api::{CoverageVerdictCode, TargetRef};
use crate::delivery_delegation::{
    CreateDelegationCommand, DelegationError, DelegationState, RevokeDelegationCommand,
};
use crate::delivery_observation::RecordObservationCommand;

const COMPANY: &str = "company-default";
const ACTOR: &str = "alice";
const NOW: i64 = 1_700_000_000_000;
const FUTURE_EXPIRY: &str = "2030-01-01T00:00:00Z";
const PAST_EXPIRY: &str = "2020-01-01T00:00:00Z";

fn seed(store: &mut SqliteStore) {
    with_uow(store, |uow| {
        uow.insert_delivery_tracking(&delivery_tracking(COMPANY, "dt-1"))
            .expect("跟踪项应可写入");
        uow.insert_delivery_target(&delivery_target("dt-1", "t-1", "acme", "web"))
            .expect("目标应可写入");
        uow.insert_delivery_target(&delivery_target("dt-1", "t-2", "other", "web"))
            .expect("第二个目标应可写入");
    });
}

fn target(customer: &str) -> TargetRef {
    TargetRef {
        customer_id: customer.to_string(),
        environment: "prod".to_string(),
        deployment_unit: Some("web".to_string()),
    }
}

fn delegate(key: &str, principal: &str, expiry: &str) -> CreateDelegationCommand {
    CreateDelegationCommand {
        idempotency_key: key.to_string(),
        company_id: COMPANY.to_string(),
        tracking_id: "dt-1".to_string(),
        target: target("acme"),
        principal_id: principal.to_string(),
        expires_at: expiry.to_string(),
        frequency_secs: 86_400,
        budget: 3,
        allowed_actions: vec!["observe".to_string()],
        stop_conditions: vec!["客户要求停止".to_string()],
        actor_id: ACTOR.to_string(),
        correlation_id: "req-delegate".to_string(),
        decided_at: "2026-11-23T10:00:00Z".to_string(),
    }
}

fn observe(key: &str, delegation: Option<&str>) -> RecordObservationCommand {
    RecordObservationCommand {
        idempotency_key: key.to_string(),
        company_id: COMPANY.to_string(),
        tracking_id: "dt-1".to_string(),
        target: target("acme"),
        delegation_id: delegation.map(str::to_string),
        kind: ObservationKind::Deployment,
        content_kind: None,
        source_kind: "manual",
        source_ref: String::new(),
        source_revision_id: None,
        artifact_revision: None,
        digest: String::new(),
        revision: "deploy-1".to_string(),
        note: String::new(),
        actor_id: ACTOR.to_string(),
        observed_at: "2026-11-23T10:00:00Z".to_string(),
        observed_at_ms: NOW,
        correlation_id: "req-observe".to_string(),
        decided_at: "2026-11-23T10:01:00Z".to_string(),
    }
}

fn revoke(key: &str, delegation_id: &str) -> RevokeDelegationCommand {
    RevokeDelegationCommand {
        idempotency_key: key.to_string(),
        company_id: COMPANY.to_string(),
        delegation_id: delegation_id.to_string(),
        reason: "客户撤权".to_string(),
        actor_id: ACTOR.to_string(),
        correlation_id: "req-revoke-delegation".to_string(),
        decided_at: "2026-11-23T11:00:00Z".to_string(),
    }
}

fn create(store: &mut SqliteStore, command: &CreateDelegationCommand) -> String {
    with_uow(store, |uow| uow.create_observation_delegation(command, NOW))
        .expect("委任应可登记")
        .delegation_id
}

fn record(store: &mut SqliteStore, command: &RecordObservationCommand, at: i64) {
    with_uow(store, |uow| uow.record_delivery_observation(command, at)).expect("观察应可写入");
}

fn count(store: &SqliteStore, table: &str) -> i64 {
    store
        .conn
        .query_row(
            &format!("SELECT COUNT(*) FROM {table} WHERE company_id = ?1"),
            params![COMPANY],
            |row| row.get(0),
        )
        .expect("表应可查")
}

#[test]
fn delegation_requires_an_existing_target_and_is_idempotent() {
    let mut store = SqliteStore::in_memory(&config()).expect("内存库应可打开");
    seed(&mut store);

    let wrong = CreateDelegationCommand {
        target: target("ghost"),
        ..delegate("k-unknown", "alice", FUTURE_EXPIRY)
    };
    let err = with_uow(&mut store, |uow| {
        uow.create_observation_delegation(&wrong, NOW)
    })
    .expect_err("没有挂上来的目标不能被委任");
    assert!(matches!(
        err,
        StoreError::Delegation(DelegationError::TargetNotFound(_))
    ));

    let command = delegate("k-1", "alice", FUTURE_EXPIRY);
    let first = create(&mut store, &command);
    assert_eq!(count(&store, "observation_delegations"), 1);
    let replay = with_uow(&mut store, |uow| {
        uow.create_observation_delegation(&command, NOW)
    })
    .expect("同键重放应返回首次结果");
    assert!(replay.replayed, "重放标记应由本次给出");
    assert!(!replay.recorded, "重放没有再写一行");
    assert_eq!(replay.delegation_id, first);
    assert_eq!(count(&store, "observation_delegations"), 1);
}

#[test]
fn authority_epoch_change_blocks_new_observations_and_keeps_history() {
    let mut store = SqliteStore::in_memory(&config()).expect("内存库应可打开");
    seed(&mut store);
    store
        .insert_scope_head(&crate::manager_transfer::ScopeHeadRow {
            company_id: COMPANY.to_string(),
            scope_key: "project:project-1".to_string(),
            current_appointment_id: "appt-1".to_string(),
            authority_epoch: 1,
            version: 1,
            updated_at: "2026-11-23T09:00:00Z".to_string(),
            recorded_at_ms: NOW,
        })
        .expect("作用域头");
    let id = create(&mut store, &delegate("k-d-epoch", "alice", FUTURE_EXPIRY));

    let mut first = observe("k-obs-epoch-1", Some(&id));
    first.observed_at_ms = NOW;
    record(&mut store, &first, NOW);
    assert_eq!(count(&store, "delivery_observations"), 1);

    let head = store
        .get_scope_head(COMPANY, "project:project-1")
        .expect("读头")
        .expect("头存在");
    store
        .update_scope_head_cas(
            &crate::manager_transfer::ScopeHeadRow {
                company_id: COMPANY.to_string(),
                scope_key: "project:project-1".to_string(),
                current_appointment_id: "appt-2".to_string(),
                authority_epoch: 2,
                version: 2,
                updated_at: "2026-11-23T09:30:00Z".to_string(),
                recorded_at_ms: NOW + 1,
            },
            head.version,
        )
        .expect("推进 epoch");

    let mut second = observe("k-obs-epoch-2", Some(&id));
    second.observed_at_ms = NOW + 2;
    let err = with_uow(&mut store, |uow| {
        uow.record_delivery_observation(&second, NOW + 2)
    })
    .expect_err("换代后旧委任不得写观察");
    assert!(
        matches!(
            err,
            StoreError::Delegation(DelegationError::AuthorityEpochChanged {
                recorded: 1,
                current: 2,
                ..
            })
        ),
        "{err:?}"
    );
    assert_eq!(count(&store, "delivery_observations"), 1, "历史观察保留");
    assert_eq!(count(&store, "observation_delegation_links"), 1);
}

#[test]
fn observation_under_delegation_is_linked_and_counts_toward_budget() {
    let mut store = SqliteStore::in_memory(&config()).expect("内存库应可打开");
    seed(&mut store);
    let id = create(&mut store, &delegate("k-d", "alice", FUTURE_EXPIRY));

    // 一次性补证不挂委任，仍可写入（规格管的是主动持续观察）。
    record(&mut store, &observe("k-one-off", None), NOW);
    assert_eq!(count(&store, "observation_delegation_links"), 0);

    let mut continuous = observe("k-obs", Some(&id));
    continuous.observed_at_ms = NOW + 1;
    record(&mut store, &continuous, NOW + 1);
    assert_eq!(count(&store, "observation_delegation_links"), 1);
    let snapshot = store
        .conn
        .query_row(
            "SELECT COUNT(*) FROM observation_delegation_links
             WHERE company_id = ?1 AND delegation_id = ?2",
            params![COMPANY, id],
            |row| row.get::<_, i64>(0),
        )
        .expect("关联应可查");
    assert_eq!(snapshot, 1);
}

#[test]
fn expired_delegation_blocks_new_observation_but_keeps_history() {
    let mut store = SqliteStore::in_memory(&config()).expect("内存库应可打开");
    seed(&mut store);
    let past_now = crate::delivery_observation::parse_observed_at(PAST_EXPIRY)
        .expect("时间应可解析")
        .1;
    let id = with_uow(&mut store, |uow| {
        uow.create_observation_delegation(&delegate("k-exp", "alice", PAST_EXPIRY), past_now - 10)
    })
    .expect("委任应可登记")
    .delegation_id;

    record(&mut store, &observe("k-old", Some(&id)), past_now - 5);
    let err = with_uow(&mut store, |uow| {
        uow.record_delivery_observation(&observe("k-new", Some(&id)), past_now + 5)
    })
    .expect_err("到期后不得继续新增观察");
    assert!(matches!(
        err,
        StoreError::Delegation(DelegationError::NotActive {
            state: DelegationState::Expired,
            ..
        })
    ));
    assert_eq!(count(&store, "delivery_observations"), 1, "历史观察不删");
}

#[test]
fn wrong_target_cannot_borrow_another_customers_delegation() {
    let mut store = SqliteStore::in_memory(&config()).expect("内存库应可打开");
    seed(&mut store);
    let id = create(&mut store, &delegate("k-target", "alice", FUTURE_EXPIRY));
    let mut command = observe("k-other", Some(&id));
    command.target = target("other");
    command.observed_at_ms = NOW + 1;
    let err = with_uow(&mut store, |uow| {
        uow.record_delivery_observation(&command, NOW + 1)
    })
    .expect_err("不能拿 A 客户的委任记 B 客户的观察");
    assert!(matches!(
        err,
        StoreError::Delegation(DelegationError::TargetMismatch { .. })
    ));
}

#[test]
fn revoking_the_delegation_makes_the_view_unknown_and_blocks_observation() {
    let mut store = SqliteStore::in_memory(&config()).expect("内存库应可打开");
    seed(&mut store);
    let id = create(&mut store, &delegate("k-revoke", "alice", FUTURE_EXPIRY));
    record(&mut store, &observe("k-seen", Some(&id)), NOW + 1);

    let first = with_uow(&mut store, |uow| {
        uow.revoke_observation_delegation(&revoke("k-r1", &id), NOW + 2)
    })
    .expect("撤委任应成功");
    assert!(first.revoked);
    let replay = with_uow(&mut store, |uow| {
        uow.revoke_observation_delegation(&revoke("k-r1", &id), NOW + 3)
    })
    .expect("同键重放应返回首次结果");
    assert!(replay.replayed);
    assert!(!replay.revoked);
    let err = with_uow(&mut store, |uow| {
        uow.revoke_observation_delegation(&revoke("k-r2", &id), NOW + 4)
    })
    .expect_err("换键重撤应报已撤销，不写第二行");
    assert!(matches!(
        err,
        StoreError::Delegation(DelegationError::AlreadyRevoked(_))
    ));
    assert_eq!(count(&store, "observation_delegation_revocations"), 1);

    let err = with_uow(&mut store, |uow| {
        uow.record_delivery_observation(&observe("k-after-revoke", Some(&id)), NOW + 5)
    })
    .expect_err("撤委任后不得继续新增观察");
    assert!(matches!(
        err,
        StoreError::Delegation(DelegationError::NotActive {
            state: DelegationState::Revoked,
            ..
        })
    ));

    // 对外展示：verdict 换成 unknown，旧证据引用不出现；历史时间线还在。
    let view = store
        .delivery_tracking_view(COMPANY, "dt-1")
        .expect("视图应可读")
        .expect("跟踪项应存在");
    let dto = view.to_dto(Vec::new()).expect("DTO 应可投影");
    assert_eq!(dto.targets[0].verdict, CoverageVerdictCode::Unknown);
    assert_eq!(dto.targets[0].evidence_revision, None);
    assert_eq!(dto.targets[0].observed_at, None);
    assert!(!dto.evidence.is_empty(), "历史证据不因撤权而消失");
    assert!(!dto.allowed_actions.iter().any(|action| action == "draft"));
}

#[test]
fn expiry_makes_the_view_stale_not_a_stale_copy_of_the_old_verdict() {
    let mut store = SqliteStore::in_memory(&config()).expect("内存库应可打开");
    seed(&mut store);
    // 用真实时钟之前的期限：视图按当前时刻算新鲜度，不靠注入时钟伪造。
    let past_now = crate::delivery_observation::parse_observed_at(PAST_EXPIRY)
        .expect("时间应可解析")
        .1;
    let id = with_uow(&mut store, |uow| {
        uow.create_observation_delegation(&delegate("k-stale", "alice", PAST_EXPIRY), past_now - 10)
    })
    .expect("委任应可登记")
    .delegation_id;
    record(&mut store, &observe("k-stale-obs", Some(&id)), past_now - 5);

    let view = store
        .delivery_tracking_view(COMPANY, "dt-1")
        .expect("视图应可读")
        .expect("跟踪项应存在");
    let dto = view.to_dto(Vec::new()).expect("DTO 应可投影");
    assert_eq!(dto.targets[0].verdict, CoverageVerdictCode::Stale);
    assert_eq!(dto.targets[0].evidence_revision, None);
    assert!(
        dto.targets[0]
            .reason
            .as_deref()
            .expect("陈旧应有原因")
            .contains("委任")
    );
}

#[test]
fn principal_revocation_blocks_observation_under_a_live_delegation() {
    let mut store = SqliteStore::in_memory(&config()).expect("内存库应可打开");
    seed(&mut store);
    store
        .execute_batch_for_test(
            "INSERT INTO project_members \
                (company_id, project_id, principal_id, kind, revision, active, updated_at_ms) \
             VALUES ('company-default', 'project-1', 'alice', 'user', 1, 1, 1)",
        )
        .expect("成员事实应可登记");
    let id = create(&mut store, &delegate("k-principal", "alice", FUTURE_EXPIRY));

    let facts = store
        .stage_facts(COMPANY, &DomainId::new("alice"))
        .expect("撤权前应有成员事实");
    assert!(
        facts
            .members
            .iter()
            .any(|(project, member)| project == "project-1" && member == &DomainId::new("alice"))
    );

    {
        let mut uow = UnitOfWork::begin(&mut store.conn).expect("开启事务");
        uow.revoke_authorization(
            &crate::store::revoke::RevokeCommand {
                company_id: COMPANY,
                principal_id: "alice",
                actor_id: "bob",
                reason: "离开项目",
                correlation_id: "req-revoke",
                decided_at: "2026-11-23T11:00:00Z",
            },
            NOW + 2,
        )
        .expect("主体撤权应成功");
        uow.commit().expect("提交撤权");
    }

    let err = with_uow(&mut store, |uow| {
        uow.record_delivery_observation(&observe("k-after-principal-revoke", Some(&id)), NOW + 3)
    })
    .expect_err("主体被撤权后不得继续写入新证据");
    assert!(matches!(
        err,
        StoreError::Delegation(DelegationError::PrincipalRevoked { .. })
    ));
}

#[test]
fn interrupted_observation_shows_stale_without_deleting_history() {
    let mut store = SqliteStore::in_memory(&config()).expect("内存库应可打开");
    seed(&mut store);
    let (observed_at, observed_at_ms) =
        crate::delivery_observation::parse_observed_at("2026-11-23T10:00:00Z")
            .expect("时间应可解析");
    let mut command = delegate("k-interval", "alice", "2030-01-01T00:00:00Z");
    command.frequency_secs = 1;
    // 委任登记时刻与首条观察同一天：否则「频率 1 秒」会让委任在首条观察之前就中断。
    let id = with_uow(&mut store, |uow| {
        uow.create_observation_delegation(&command, observed_at_ms)
    })
    .expect("委任应可登记")
    .delegation_id;

    let mut observation = observe("k-interval-obs", Some(&id));
    observation.observed_at = observed_at;
    observation.observed_at_ms = observed_at_ms;
    record(&mut store, &observation, observed_at_ms);

    let view = store
        .delivery_tracking_view(COMPANY, "dt-1")
        .expect("视图应可读")
        .expect("跟踪项应存在");
    let dto = view.to_dto(Vec::new()).expect("DTO 应可投影");
    assert_eq!(dto.targets[0].verdict, CoverageVerdictCode::Stale);
    assert!(dto.evidence.is_empty() || dto.evidence[0].observed_at == observation.observed_at);
    assert_eq!(table_count_rows(&store, "delivery_observations"), 1);
}

fn table_count_rows(store: &SqliteStore, table: &str) -> i64 {
    store
        .conn
        .query_row(&format!("SELECT COUNT(*) FROM {table}"), [], |row| {
            row.get(0)
        })
        .expect("表应可查")
}

#[test]
fn principal_revocation_blocks_outbound_of_an_already_prepared_draft() {
    use crate::delivery_draft::CreateDraftCommand;
    use crate::delivery_send::SendDraftCommand;

    let mut store = SqliteStore::in_memory(&config()).expect("内存库应可打开");
    seed(&mut store);
    with_uow(&mut store, |uow| {
        uow.append_delivery_observation(&delivery_observation(
            "o-out",
            "t-1",
            ObservationKind::Deployment,
            1_000,
            "rev-1",
            "sha256:abc",
            "已部署",
        ))
    })
    .expect("观察应可写入");
    insert_verification(&store, "vr-1", "rev-1", "verified", 1_001);
    store
        .execute_batch_for_test(
            "INSERT INTO release_operators \
                (company_id, principal_id, revision, active, updated_at_ms) \
             VALUES ('company-default', 'alice', 1, 1, 1)",
        )
        .expect("发布操作人应可登记");

    let draft = CreateDraftCommand {
        idempotency_key: "k-out-draft".to_string(),
        company_id: COMPANY.to_string(),
        tracking_id: "dt-1".to_string(),
        target: target("acme"),
        purpose: "fixed-notice".to_string(),
        recipients: vec!["ops@acme".to_string()],
        references: Vec::new(),
        gaps: Vec::new(),
        text: "已修复".to_string(),
        actor_id: ACTOR.to_string(),
        correlation_id: "req-out-draft".to_string(),
        decided_at: "2026-11-23T10:00:00Z".to_string(),
        evidence_revision: String::new(),
    };
    let prepared =
        with_uow(&mut store, |uow| uow.create_delivery_draft(&draft, NOW)).expect("草稿应可装配");

    let mut uow = UnitOfWork::begin(&mut store.conn).expect("开启事务");
    uow.revoke_authorization(
        &crate::store::revoke::RevokeCommand {
            company_id: COMPANY,
            principal_id: ACTOR,
            actor_id: "bob",
            reason: "离开项目",
            correlation_id: "req-out-revoke",
            decided_at: "2026-11-23T11:00:00Z",
        },
        NOW + 2,
    )
    .expect("主体撤权应成功");
    uow.commit().expect("提交撤权");

    let facts = store
        .stage_facts(COMPANY, &DomainId::new(ACTOR))
        .expect("事实应可装配");
    let send = SendDraftCommand {
        idempotency_key: "k-out-send".to_string(),
        company_id: COMPANY.to_string(),
        tracking_id: "dt-1".to_string(),
        draft_id: prepared.draft_id,
        text_revision: prepared.revision,
        evidence_revision: prepared.evidence_revision,
        target_channel: "channel-acme".to_string(),
        actor_id: ACTOR.to_string(),
        correlation_id: "req-out-send".to_string(),
        decided_at: "2026-11-23T11:30:00Z".to_string(),
    };
    let err = with_uow(&mut store, |uow| {
        uow.send_delivery_draft(&send, &facts, NOW + 3)
    })
    .expect_err("撤权后不得受理外发");
    assert!(matches!(
        err,
        StoreError::Send(crate::delivery_send::SendError::NotReleaseOperator)
    ));
    assert_eq!(
        store
            .conn
            .query_row(
                "SELECT COUNT(*) FROM delivery_send_intents WHERE company_id = ?1",
                params![COMPANY],
                |row| row.get::<_, i64>(0),
            )
            .expect("应能计数"),
        0,
        "撤权后连受理都不发生，更没有 outbox 行"
    );
}
