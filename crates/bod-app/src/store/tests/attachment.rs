//! 附件登记：幂等、冲突、目标绑定、与内部接受/覆盖分离。
use super::*;
use crate::delivery_api::TargetRef;
use crate::delivery_attachment::AttachmentCommand;

fn target(unit: &str) -> TargetRef {
    TargetRef {
        customer_id: "acme".to_string(),
        environment: "prod".to_string(),
        deployment_unit: Some(unit.to_string()),
    }
}

fn command(key: &str, unit: &str, name: &str) -> AttachmentCommand {
    AttachmentCommand {
        idempotency_key: key.to_string(),
        company_id: "company-default".to_string(),
        tracking_id: "dt-1".to_string(),
        target: target(unit),
        file_name: name.to_string(),
        content_type: "text/plain".to_string(),
        size_bytes: 11,
        content_digest: "a".repeat(64),
        storage_ref: format!("cas:sha256:{}", "a".repeat(64)),
        actor_id: "alice".to_string(),
        correlation_id: "req-attach".to_string(),
        decided_at: "2026-12-07T10:01:00Z".to_string(),
    }
}

fn seed(store: &mut SqliteStore) {
    with_uow(store, |uow| {
        uow.insert_delivery_tracking(&delivery_tracking("company-default", "dt-1"))
            .expect("跟踪项");
        uow.insert_delivery_target(&delivery_target("dt-1", "t-web", "acme", "web"))
            .expect("目标 web");
        uow.insert_delivery_target(&delivery_target("dt-1", "t-api", "acme", "api"))
            .expect("目标 api");
    });
}

fn count(store: &SqliteStore, table: &str) -> i64 {
    store
        .read_connection()
        .query_row(&format!("SELECT COUNT(*) FROM {table}"), [], |row| {
            row.get(0)
        })
        .expect("计数")
}

#[test]
fn attachment_is_idempotent_and_conflicts_do_not_write() {
    let mut store = SqliteStore::in_memory(&config()).expect("内存库");
    seed(&mut store);

    let first = store
        .register_delivery_attachment(&command("k-att-1", "web", "run.log"), 2_000)
        .expect("首次登记");
    assert!(!first.replayed);
    assert_eq!(first.attachment.size_bytes, 11);
    assert_eq!(count(&store, "material_attachments"), 1);
    assert_eq!(count(&store, "materials"), 1);
    assert_eq!(count(&store, "material_references"), 1);

    let replay = store
        .register_delivery_attachment(&command("k-att-1", "web", "run.log"), 2_001)
        .expect("重放");
    assert!(replay.replayed);
    assert_eq!(
        replay.attachment.attachment_id,
        first.attachment.attachment_id
    );
    assert_eq!(count(&store, "material_attachments"), 1);
    assert_eq!(count(&store, "material_references"), 1);

    let mut changed = command("k-att-1", "web", "other.log");
    changed.content_digest = "b".repeat(64);
    assert!(
        matches!(
            store.register_delivery_attachment(&changed, 2_002),
            Err(StoreError::Idempotency(_))
        ),
        "同键异载荷必须冲突"
    );
    assert_eq!(count(&store, "material_attachments"), 1);

    assert!(
        matches!(
            store.register_delivery_attachment(&command("k-att-2", "web", "run.log"), 2_003),
            Err(StoreError::Delivery(
                crate::delivery_tracking::DeliveryError::AttachmentAlreadyRegistered(_)
            ))
        ),
        "同材料换键登记必须指回原键，不得静默新增"
    );
    assert_eq!(count(&store, "material_attachments"), 1);
}

#[test]
fn attachment_binds_per_target_and_does_not_touch_acceptance() {
    let mut store = SqliteStore::in_memory(&config()).expect("内存库");
    seed(&mut store);

    store
        .register_delivery_attachment(&command("k-att-web", "web", "run.log"), 2_000)
        .expect("web 附件");
    store
        .register_delivery_attachment(&command("k-att-api", "api", "run.log"), 2_001)
        .expect("api 附件");
    assert_eq!(count(&store, "material_attachments"), 2);
    assert_eq!(count(&store, "material_references"), 2);
    assert_eq!(count(&store, "delivery_acceptance_receipts"), 0);
    assert_eq!(count(&store, "acceptances"), 0);

    let rows = store
        .delivery_detail_rows("company-default", "dt-1")
        .expect("详情可读")
        .expect("跟踪项存在");
    assert_eq!(rows.attachments.len(), 2);
    assert_eq!(
        rows.attachments[0].target.deployment_unit.as_deref(),
        Some("web")
    );
    assert_eq!(
        rows.attachments[1].target.deployment_unit.as_deref(),
        Some("api")
    );
}
