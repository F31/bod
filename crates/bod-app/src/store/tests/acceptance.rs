//! 客户签收回执：幂等、冲突、目标/制品绑定、与内部接受/覆盖分离。
use super::*;
use crate::delivery_acceptance::AcceptanceReceiptCommand;
use crate::delivery_api::TargetRef;
use crate::delivery_tracking::ObservationKind;

fn target() -> TargetRef {
    TargetRef {
        customer_id: "acme".to_string(),
        environment: "prod".to_string(),
        deployment_unit: Some("web".to_string()),
    }
}

fn command(key: &str) -> AcceptanceReceiptCommand {
    AcceptanceReceiptCommand {
        idempotency_key: key.to_string(),
        company_id: "company-default".to_string(),
        tracking_id: "dt-1".to_string(),
        target: target(),
        artifact_revision: "rev-1".to_string(),
        digest: "sha256:abc".to_string(),
        accepted_at: "2026-11-21T10:00:00Z".to_string(),
        accepted_at_ms: 1_763_715_600_000,
        signer: "customer-a".to_string(),
        signer_role: "owner".to_string(),
        note: "客户确认可用".to_string(),
        actor_id: "alice".to_string(),
        correlation_id: "req-accept".to_string(),
        decided_at: "2026-11-21T10:01:00Z".to_string(),
    }
}

fn seed(store: &mut SqliteStore) {
    with_uow(store, |uow| {
        uow.insert_delivery_tracking(&delivery_tracking("company-default", "dt-1"))
            .expect("跟踪项");
        uow.insert_delivery_target(&delivery_target("dt-1", "t-1", "acme", "web"))
            .expect("目标");
        uow.append_delivery_observation(&ObservationRow {
            observation_id: "o-1".to_string(),
            company_id: "company-default".to_string(),
            tracking_id: "dt-1".to_string(),
            target_id: "t-1".to_string(),
            kind: ObservationKind::Deployment,
            content_kind: None,
            source_kind: "manual",
            source_ref: "acme/web#318".to_string(),
            source_revision_id: None,
            artifact_revision: Some("rev-1".to_string()),
            digest: "sha256:abc".to_string(),
            revision: "deploy-1".to_string(),
            note: "已部署".to_string(),
            actor_id: "alice".to_string(),
            authorized: false,
            observed_at: "2026-11-21T09:00:00Z".to_string(),
            observed_at_ms: 1_763_715_000_000,
            recorded_at_ms: 1_763_715_000_500,
        })
        .expect("观察");
    });
}

fn receipt_count(store: &SqliteStore) -> i64 {
    store
        .read_connection()
        .query_row(
            "SELECT COUNT(*) FROM delivery_acceptance_receipts",
            [],
            |row| row.get(0),
        )
        .expect("计数")
}

#[test]
fn acceptance_is_idempotent_and_conflicts_do_not_write() {
    let mut store = SqliteStore::in_memory(&config()).expect("内存库");
    seed(&mut store);

    let first = store
        .record_delivery_acceptance_receipt(&command("k-acc-1"), 2_000)
        .expect("首次签收");
    assert!(!first.replayed);
    assert_eq!(receipt_count(&store), 1);

    let replay = store
        .record_delivery_acceptance_receipt(&command("k-acc-1"), 2_001)
        .expect("重放");
    assert!(replay.replayed);
    assert_eq!(receipt_count(&store), 1);

    let mut changed = command("k-acc-1");
    changed.signer = "someone-else".to_string();
    assert!(
        matches!(
            store.record_delivery_acceptance_receipt(&changed, 2_002),
            Err(StoreError::Idempotency(_))
        ),
        "同键异载荷必须冲突"
    );
    assert_eq!(receipt_count(&store), 1, "冲突不得写第二行");
}

#[test]
fn acceptance_requires_a_matching_artifact_and_target() {
    let mut store = SqliteStore::in_memory(&config()).expect("内存库");
    seed(&mut store);

    let mut wrong_digest = command("k-acc-digest");
    wrong_digest.digest = "sha256:def".to_string();
    assert!(matches!(
        store.record_delivery_acceptance_receipt(&wrong_digest, 2_000),
        Err(StoreError::Delivery(
            crate::delivery_tracking::DeliveryError::AcceptanceArtifactMismatch { .. }
        ))
    ));

    let mut wrong_target = command("k-acc-target");
    wrong_target.target.customer_id = "other".to_string();
    assert!(matches!(
        store.record_delivery_acceptance_receipt(&wrong_target, 2_000),
        Err(StoreError::Delivery(
            crate::delivery_tracking::DeliveryError::TargetNotFound { .. }
        ))
    ));
    assert_eq!(receipt_count(&store), 0);
}

#[test]
fn acceptance_does_not_touch_internal_acceptance_or_coverage() {
    let mut store = SqliteStore::in_memory(&config()).expect("内存库");
    seed(&mut store);
    let before_version: i64 = store
        .read_connection()
        .query_row(
            "SELECT resource_version FROM delivery_tracking WHERE tracking_id = 'dt-1'",
            [],
            |row| row.get(0),
        )
        .expect("版本");

    store
        .record_delivery_acceptance_receipt(&command("k-acc-separate"), 2_000)
        .expect("签收");

    let after_version: i64 = store
        .read_connection()
        .query_row(
            "SELECT resource_version FROM delivery_tracking WHERE tracking_id = 'dt-1'",
            [],
            |row| row.get(0),
        )
        .expect("版本");
    assert_eq!(before_version, after_version, "签收不推进跟踪项版本");
    let accepted: i64 = store
        .read_connection()
        .query_row("SELECT COUNT(*) FROM acceptances", [], |row| row.get(0))
        .expect("内部接受计数");
    assert_eq!(accepted, 0, "客户签收不是内部成果接受");

    let rows = store
        .delivery_detail_rows("company-default", "dt-1")
        .expect("详情读取")
        .expect("跟踪项存在");
    assert_eq!(rows.acceptance_receipts.len(), 1);
    assert_eq!(rows.acceptance_receipts[0].target.customer_id, "acme");
    assert_eq!(rows.acceptance_receipts[0].signer, "customer-a");
}
