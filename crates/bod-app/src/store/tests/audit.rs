//! 审计写入与读回：不可改写、按决策计数、表外动作报错。

use super::*;

/// 审计事件的最小合法样本：范围取 project 级（issue 可空）。
fn audit_event(decision: AuditDecision, reason: Option<&str>) -> AuditEvent {
    AuditEvent {
        company_id: "company-default".to_string(),
        correlation_id: "req-1".to_string(),
        actor: DomainId::new("user-owner"),
        action: AuditAction::Submit,
        scope: Scope {
            company_id: DomainId::new("company-default"),
            project_id: Some(DomainId::new("project-1")),
            issue_id: None,
        },
        basis: if decision == AuditDecision::Allowed {
            "submit:project_membership"
        } else {
            "submit:not_a_member"
        }
        .to_string(),
        decision,
        reason: reason.map(str::to_string),
        decided_at: "2026-11-21T10:00:00Z".to_string(),
    }
}

#[test]
fn audit_event_round_trips_and_keeps_write_order() {
    let mut store = SqliteStore::in_memory(&config()).expect("内存库应可打开");
    let allowed = audit_event(AuditDecision::Allowed, None);
    let denied = audit_event(AuditDecision::Denied, Some("不是该项目成员"));
    // 两条用同一个业务时刻：读回顺序只能靠自增序号，不能靠时间戳。
    let (first, second) = with_uow(&mut store, |uow| {
        let first = uow
            .append_audit_event(&allowed, 1_763_500_000_000)
            .expect("放行事件应可写入");
        let second = uow
            .append_audit_event(&denied, 1_763_500_000_001)
            .expect("拒绝事件应可写入");
        (first, second)
    });
    assert!(second > first, "序号必须单调递增");

    let rows = store
        .list_audit_events("company-default", "req-1")
        .expect("应可读回");
    assert_eq!(rows.len(), 2);
    assert_eq!(rows[0].event.decision, AuditDecision::Allowed);
    assert_eq!(rows[1].event.decision, AuditDecision::Denied);
    assert_eq!(rows[1].event.action, AuditAction::Submit);
    assert_eq!(rows[1].event.basis, "submit:not_a_member");
    assert_eq!(rows[1].event.reason.as_deref(), Some("不是该项目成员"));
    assert_eq!(
        rows[0]
            .event
            .scope
            .project_id
            .as_ref()
            .map(DomainId::as_str),
        Some("project-1")
    );
    assert_eq!(rows[0].recorded_at_ms, 1_763_500_000_000);
}

#[test]
fn audit_rejects_invalid_event_before_touching_sql() {
    let mut store = SqliteStore::in_memory(&config()).expect("内存库应可打开");
    let invalid = audit_event(AuditDecision::Denied, None);
    let err = with_uow(&mut store, |uow| {
        uow.append_audit_event(&invalid, 1_763_500_000_000)
            .expect_err("拒绝不带原因应被拦下")
    });
    assert!(
        matches!(err, StoreError::Audit(_)),
        "应为审计校验错误而不是 SQL 错误，实际 {err}"
    );
    assert_eq!(
        store
            .count_audit_events("company-default", AuditDecision::Denied)
            .expect("计数应可读"),
        0,
        "被拒绝的事件不得落库"
    );
}

#[test]
fn audit_rows_are_immutable() {
    let mut store = SqliteStore::in_memory(&config()).expect("内存库应可打开");
    with_uow(&mut store, |uow| {
        uow.append_audit_event(&audit_event(AuditDecision::Allowed, None), 1)
            .expect("写入应成功");
    });
    let update = store
        .conn
        .execute("UPDATE audit_events SET basis = '改过'", [])
        .expect_err("审计不得改写");
    assert!(update.to_string().contains("immutable"), "{update}");
    let delete = store
        .conn
        .execute("DELETE FROM audit_events", [])
        .expect_err("审计不得删除");
    assert!(delete.to_string().contains("immutable"), "{delete}");
    assert_eq!(
        store
            .count_audit_events("company-default", AuditDecision::Allowed)
            .expect("计数应可读"),
        1,
        "被 trigger 拒绝后行数不变"
    );
}

#[test]
fn audit_counts_by_decision_and_reads_newest_first() {
    let mut store = SqliteStore::in_memory(&config()).expect("内存库应可打开");
    with_uow(&mut store, |uow| {
        for (index, decision) in [
            AuditDecision::Allowed,
            AuditDecision::Denied,
            AuditDecision::Denied,
        ]
        .into_iter()
        .enumerate()
        {
            let reason = (decision == AuditDecision::Denied).then_some("缺 Grant");
            uow.append_audit_event(&audit_event(decision, reason), index as i64)
                .expect("写入应成功");
        }
    });
    assert_eq!(
        store
            .count_audit_events("company-default", AuditDecision::Allowed)
            .expect("计数应可读"),
        1
    );
    assert_eq!(
        store
            .count_audit_events("company-default", AuditDecision::Denied)
            .expect("计数应可读"),
        2
    );
    let latest = store
        .latest_audit_events("company-default", 2)
        .expect("应可读回");
    assert_eq!(latest.len(), 2);
    assert_eq!(latest[0].sequence, 3);
    assert_eq!(latest[1].sequence, 2);
    assert_eq!(
        store
            .count_audit_events("other-company", AuditDecision::Allowed)
            .expect("计数应可读"),
        0,
        "跨公司不得串读"
    );
}

/// 读侧严格性：`action` 没有库层 CHECK（动作集合会随 §6/§11 扩展，
/// 用 CHECK 锁死会让每次加动作都要写迁移），所以靠读侧拒绝。
/// 这条测试证明「绕过应用写库」不会静默变成某个已知动作。
#[test]
fn audit_reader_rejects_unknown_action() {
    let store = SqliteStore::in_memory(&config()).expect("内存库应可打开");
    store
        .conn
        .execute(
            "INSERT INTO audit_events (company_id, correlation_id, actor_id, action,
                    scope_company, scope_project, scope_issue, basis, decision, reason,
                    decided_at, recorded_at_ms)
                 VALUES ('company-default', 'req-1', 'u-1', 'approve',
                    'company-default', 'project-1', NULL, 'approve:grant', 'allowed', NULL,
                    '2026-11-21T10:00:00Z', 1)",
            [],
        )
        .expect("库层不拦表外动作，正是读侧要拦的原因");
    let err = store
        .list_audit_events("company-default", "req-1")
        .expect_err("表外动作必须报错而不是回退");
    assert!(err.to_string().contains("表外值"), "{err}");
}

/// 拒绝留痕必须活在业务事务之外：业务写入回滚后，`denied` 行仍在（P8 3.5）。
///
/// 这条用例盯的是一个**顺序**问题。原先审计与业务行同事务，写不成整条回滚——
/// 于是「谁在什么时候被拒绝」永远查不到。现在拒绝审计在事务结束之后自己开一段，
/// 业务行归零而审计行留下，两者不再同生共死。
#[test]
fn denial_audit_survives_the_rollback_of_the_write_it_refused() {
    let mut store = SqliteStore::in_memory(&config()).expect("内存库应可打开");
    // 先备好跟踪项与目标：后面的「后续写入」要证明连接上没有悬空事务。
    with_uow(&mut store, |uow| {
        uow.insert_delivery_tracking(&delivery_tracking("company-default", "dt-1"))
            .expect("跟踪项应可写入");
        uow.insert_delivery_target(&delivery_target("dt-1", "t-1", "acme", "web"))
            .expect("目标应可写入");
    });

    // 一次会失败的业务写入：先记观察，再故意重复写同一跟踪项。
    // 失败点在后半段，前半段的观察与它自己的审计必须一起回滚。
    let failed = (|| -> Result<(), StoreError> {
        let uow = UnitOfWork::begin(&mut store.conn).expect("开启事务");
        uow.append_delivery_observation(&delivery_observation(
            "o-1",
            "t-1",
            ObservationKind::Deployment,
            1_000,
            "rev-1",
            "sha256:abc",
            "已部署",
        ))?;
        uow.insert_delivery_tracking(&delivery_tracking("company-default", "dt-1"))?;
        uow.commit()
    })();
    assert!(failed.is_err(), "重复写主键必须让整段失败");
    let observations: i64 = store
        .read_connection()
        .query_row("SELECT COUNT(*) FROM delivery_observations", [], |row| {
            row.get(0)
        })
        .expect("应能计数");
    assert_eq!(observations, 0, "观察应随事务回滚");
    assert_eq!(
        store
            .count_audit_events("company-default", AuditDecision::Allowed)
            .expect("计数应可读"),
        0,
        "同一事务里的放行审计也跟着回滚——这正是「拒绝无痕」的成因"
    );

    // 事务之外补写拒绝审计：它不参与那次回滚。
    let event = AuditEvent::for_rejection(
        "company-default",
        "req-1",
        DomainId::new("user-owner"),
        AuditAction::RecordObservation,
        Scope {
            company_id: DomainId::new("company-default"),
            project_id: None,
            issue_id: None,
        },
        "OBSERVATION_DUPLICATE",
        "同一目标已有该修订的观察",
        "2026-11-23T10:00:00Z",
    )
    .expect("拒绝事件应可构造");
    let sequence = store
        .record_write_rejection(&event, 1_763_500_000_000)
        .expect("拒绝留痕应可写入");
    assert!(sequence > 0);

    assert_eq!(
        store
            .count_audit_events("company-default", AuditDecision::Allowed)
            .expect("计数应可读"),
        0,
        "拒绝留痕不该把业务行写回来"
    );
    let rows = store
        .list_audit_events("company-default", "req-1")
        .expect("应可读回");
    assert_eq!(rows.len(), 1, "一次拒绝只留一行");
    assert_eq!(rows[0].event.decision, AuditDecision::Denied);
    assert_eq!(rows[0].event.action, AuditAction::RecordObservation);
    assert_eq!(
        rows[0].event.basis,
        "record-observation:OBSERVATION_DUPLICATE"
    );
    assert_eq!(
        rows[0].event.reason.as_deref(),
        Some("同一目标已有该修订的观察")
    );
    assert!(
        rows[0].event.scope.project_id.is_none(),
        "只知道跟踪项时项目范围应如实留空，不拿猜测填"
    );

    // 连接上没有悬空事务：后续正常写入仍能成功（否则 CLI 的下一条命令会报
    // "cannot start a transaction within a transaction"）。
    with_uow(&mut store, |uow| {
        uow.insert_delivery_tracking(&delivery_tracking("company-default", "dt-2"))
            .expect("拒绝留痕之后仍应能开新事务写入");
    });
}

/// 事务之外只能补 `denied`：放行审计必须与业务行同事务。
#[test]
fn record_write_rejection_refuses_allowed_events() {
    let store = SqliteStore::in_memory(&config()).expect("内存库应可打开");
    let allowed = AuditEvent::for_write(
        "company-default",
        "req-1",
        DomainId::new("user-owner"),
        AuditAction::AppendLink,
        Scope {
            company_id: DomainId::new("company-default"),
            project_id: Some(DomainId::new("project-1")),
            issue_id: None,
        },
        "work_package",
        "2026-11-23T10:00:00Z",
    )
    .expect("写入事件应可构造");
    let err = store
        .record_write_rejection(&allowed, 1)
        .expect_err("放行事件不得在事务之外补写");
    assert!(
        matches!(
            err,
            StoreError::Audit(crate::audit_log::AuditRejection::ExpectsDenial)
        ),
        "应为「只接受拒绝」而不是 SQL 错误，实际 {err}"
    );
    assert_eq!(
        store
            .count_audit_events("company-default", AuditDecision::Allowed)
            .expect("计数应可读"),
        0
    );
}
