//! 影响预览：按工作包关联列候选目标，没有依赖边时明确未知。
use super::*;
use crate::delivery_api::TrackingRead;
use crate::impact_preview::ImpactPreviewQuery;

fn seed(store: &mut SqliteStore) {
    with_uow(store, |uow| {
        uow.insert_delivery_tracking(&delivery_tracking("company-default", "dt-1"))
            .expect("跟踪项");
        uow.insert_delivery_target(&delivery_target("dt-1", "t-1", "acme", "web"))
            .expect("目标");
        uow.conn
            .execute(
                "INSERT INTO work_package_revisions
                 (revision_id, company_id, issue_uid, spec_revision, acceptance_revision, created_at)
                 VALUES ('wp-rev-1', 'company-default', 'issue-1', 'spec-1', 'acc-1', '2026-12-07T00:00:00Z')",
                [],
            )
            .expect("工作包修订");
        uow.conn
            .execute(
                "INSERT INTO delivery_tracking_work_packages
                 (company_id, tracking_id, work_package_revision, linked_by, linked_at_ms)
                 VALUES ('company-default', 'dt-1', 'wp-rev-1', 'alice', 1)",
                [],
            )
            .expect("工作包关联");
    });
}

#[test]
fn preview_lists_targets_from_work_package_links_and_flags_missing_edges() {
    let mut store = SqliteStore::in_memory(&config()).expect("内存库");
    seed(&mut store);
    let view = store
        .preview_impact(&ImpactPreviewQuery {
            company_id: "company-default".to_string(),
            project_id: "project-1".to_string(),
            work_package_revision: "wp-rev-1".to_string(),
            compare_to: None,
        })
        .expect("预览可读");
    assert_eq!(view.issue_uid.as_deref(), Some("issue-1"));
    assert_eq!(view.affected_targets.len(), 1);
    assert_eq!(view.affected_targets[0].target.customer_id, "acme");
    assert!(view.unknowns.iter().any(|item| item.contains("依赖边")));
    assert_eq!(view.cost_basis, "unknown：没有按改动的成本估算事实源");
}

#[test]
fn unknown_revision_is_unknown_not_unaffected() {
    let mut store = SqliteStore::in_memory(&config()).expect("内存库");
    seed(&mut store);
    let view = store
        .preview_impact(&ImpactPreviewQuery {
            company_id: "company-default".to_string(),
            project_id: "project-1".to_string(),
            work_package_revision: "missing".to_string(),
            compare_to: None,
        })
        .expect("预览可读");
    assert!(view.affected_targets.is_empty());
    assert_eq!(view.unknowns.len(), 1);
    assert!(view.unknowns[0].contains("不存在"));
}

#[test]
fn preview_is_hidden_from_a_non_member() {
    let mut store = SqliteStore::in_memory(&config()).expect("内存库");
    seed(&mut store);
    let reader = crate::store::read_port::StoreTrackingRead::new(store);
    let principal = crate::authorization::Principal {
        id: DomainId::new("outsider"),
        kind: crate::authorization::PrincipalKind::User,
        claimed_roles: Vec::new(),
    };
    let view = reader
        .impact_preview("company-default", "project-1", "wp-rev-1", None, &principal)
        .expect("读取不应报错");
    assert!(view.is_none(), "非成员必须同答 404，不返回项目内容");
}

#[test]
fn explicit_edge_drives_certain_targets_and_replays() {
    let mut store = SqliteStore::in_memory(&config()).expect("内存库");
    seed(&mut store);
    with_uow(&mut store, |uow| {
        uow.conn
            .execute(
                "INSERT INTO work_package_revisions
                 (revision_id, company_id, issue_uid, spec_revision, acceptance_revision, created_at)
                 VALUES ('wp-rev-2', 'company-default', 'issue-1', 'spec-2', 'acc-2', '2026-12-07T00:00:00Z')",
                [],
            )
            .expect("第二个工作包修订");
    });
    let command = crate::impact_edges::ImpactEdgeCommand {
        company_id: "company-default".to_string(),
        project_id: "project-1".to_string(),
        from_revision: "wp-rev-1".to_string(),
        to_revision: "wp-rev-2".to_string(),
        kind: crate::impact_edges::ImpactEdgeKind::Implements,
        scope: "web".to_string(),
        basis: "工作包依赖".to_string(),
        actor_id: "alice".to_string(),
        correlation_id: "req-edge".to_string(),
        decided_at: "2026-12-07T00:00:00Z".to_string(),
    };
    let first = store.register_impact_edge(&command, 1).expect("登记边");
    assert!(!first.replayed);
    let replay = store.register_impact_edge(&command, 2).expect("重放");
    assert!(replay.replayed);
    assert_eq!(replay.edge.edge_id, first.edge.edge_id);

    let view = store
        .preview_impact(&ImpactPreviewQuery {
            company_id: "company-default".to_string(),
            project_id: "project-1".to_string(),
            work_package_revision: "wp-rev-2".to_string(),
            compare_to: None,
        })
        .expect("预览可读");
    assert_eq!(view.affected_targets.len(), 1);
    assert_eq!(view.affected_targets[0].status, "certain");
    assert!(!view.affected_targets[0].via.is_empty());
    assert!(
        !view
            .unknowns
            .iter()
            .any(|item| item.contains("没有登记依赖边")),
        "{:?}",
        view.unknowns
    );
}

#[test]
fn non_member_cannot_register_an_edge() {
    let mut store = SqliteStore::in_memory(&config()).expect("内存库");
    seed(&mut store);
    let principal = crate::authorization::Principal {
        id: DomainId::new("outsider"),
        kind: crate::authorization::PrincipalKind::User,
        claimed_roles: Vec::new(),
    };
    let command = crate::impact_edges::ImpactEdgeCommand {
        company_id: "company-default".to_string(),
        project_id: "project-1".to_string(),
        from_revision: "wp-rev-1".to_string(),
        to_revision: "wp-rev-2".to_string(),
        kind: crate::impact_edges::ImpactEdgeKind::Implements,
        scope: String::new(),
        basis: "工作包依赖".to_string(),
        actor_id: "outsider".to_string(),
        correlation_id: "req-edge-out".to_string(),
        decided_at: "2026-12-07T00:00:00Z".to_string(),
    };
    let err = crate::delivery_write::register_impact_edge(&mut store, &principal, &command, 1)
        .expect_err("非成员不得登记");
    assert_eq!(err.as_code(), Some("BOD_SCOPE_DENIED"));
    let count: i64 = store
        .read_connection()
        .query_row("SELECT COUNT(*) FROM impact_dependency_edges", [], |row| {
            row.get(0)
        })
        .unwrap();
    assert_eq!(count, 0);
}

#[test]
fn revision_diff_compares_identifiers_not_content() {
    let mut store = SqliteStore::in_memory(&config()).expect("内存库");
    seed(&mut store);
    with_uow(&mut store, |uow| {
        uow.conn
            .execute(
                "INSERT INTO work_package_revisions
                 (revision_id, company_id, issue_uid, spec_revision, acceptance_revision, created_at)
                 VALUES ('wp-rev-2', 'company-default', 'issue-1', 'spec-2', 'acc-1', '2026-12-07T00:00:00Z')",
                [],
            )
            .expect("第二个工作包修订");
    });
    let view = store
        .preview_impact(&ImpactPreviewQuery {
            company_id: "company-default".to_string(),
            project_id: "project-1".to_string(),
            work_package_revision: "wp-rev-2".to_string(),
            compare_to: Some("wp-rev-1".to_string()),
        })
        .expect("预览可读");
    let diff = view.revision_diff.expect("应给差异");
    assert!(diff.spec_changed);
    assert!(!diff.acceptance_changed);
    assert!(diff.note.contains("不比较内容"));
}
