//! 目标当前事实的核对入口（`record_target_facts`）。
//!
//! 这一组用例的重点不是「两列被写进去了」——那是 UPDATE 语句自己的事。
//! 重点是**写进去的正是判定读的那两列**：核对之后，缺口里对应的两条消失，
//! 而同一跟踪项下另一个目标的缺口一个字都不变。前者证明入口有用，
//! 后者证明它没有顺手改到别的目标。

use super::*;
use crate::coverage_receipt::SwitchState;
use crate::delivery_api::TargetRef;
use crate::delivery_target_facts::{RecordTargetFactsCommand, RecordTargetFactsOutcome};
use crate::delivery_tracking::{GAP_POPULATION_UNKNOWN, GAP_SWITCH_NOT_SYNCED};

fn facts_command(
    key: &str,
    customer: &str,
    unit: &str,
    switch: SwitchState,
    population: bool,
) -> RecordTargetFactsCommand {
    RecordTargetFactsCommand {
        company_id: "company-default".to_string(),
        tracking_id: "dt-1".to_string(),
        target: TargetRef {
            customer_id: customer.to_string(),
            environment: "prod".to_string(),
            deployment_unit: if unit.is_empty() {
                None
            } else {
                Some(unit.to_string())
            },
        },
        switch_state: switch,
        population_known: population,
        recorded_by: "alice".to_string(),
        note: Some("现场核对：开关已灰度、受影响名单已出".to_string()),
        idempotency_key: key.to_string(),
        correlation_id: "req-target-facts".to_string(),
        decided_at: "2026-12-02T10:00:00Z".to_string(),
    }
}

fn record(
    store: &mut SqliteStore,
    command: &RecordTargetFactsCommand,
    now_ms: i64,
) -> Result<RecordTargetFactsOutcome, StoreError> {
    with_uow(store, |uow| uow.record_target_facts(command, now_ms))
}

/// 走生产读路径取缺口：`tracking_view` 里每个目标已经带了 `gaps`。
/// 直接用 `project_target` 自算会绕过项目/委任那一跳，看似更纯，实则少了一层。
fn projected_gaps(store: &SqliteStore, target_id: &str) -> Vec<&'static str> {
    let view =
        crate::store::delivery::tracking_view(store.read_connection(), "company-default", "dt-1")
            .expect("读视图应成功")
            .expect("跟踪项应存在");
    view.targets
        .into_iter()
        .find(|item| item.target.target_id == target_id)
        .expect("目标应在视图里")
        .gaps
}

/// 两条目标：`t-1` 两项都缺（判定停在人群与开关），`t-2` 两项齐全（对照组）。
fn seed(store: &mut SqliteStore) {
    with_uow(store, |uow| {
        uow.insert_delivery_tracking(&delivery_tracking("company-default", "dt-1"))
            .expect("跟踪项应可写入");
        let mut blocked = delivery_target("dt-1", "t-1", "acme", "web");
        blocked.switch_state = SwitchState::Unknown;
        blocked.population_known = false;
        uow.insert_delivery_target(&blocked).expect("目标应可写入");
        uow.insert_delivery_target(&delivery_target("dt-1", "t-2", "beta", ""))
            .expect("目标应可写入");
        uow.append_delivery_observation(&delivery_observation(
            "o-1",
            "t-1",
            ObservationKind::Deployment,
            100,
            "rev-1",
            "sha256:abc",
            "部署到 acme 生产环境",
        ))
        .expect("部署观察应可写入");
        uow.append_delivery_observation(&delivery_observation(
            "o-2",
            "t-2",
            ObservationKind::Deployment,
            110,
            "rev-2",
            "sha256:def",
            "部署到 beta 生产环境",
        ))
        .expect("部署观察应可写入");
    });
    insert_verification(store, "vr-1", "rev-1", "verified", 100);
    insert_verification(store, "vr-2", "rev-2", "verified", 110);
}

#[test]
fn recording_target_facts_clears_exactly_the_two_gaps_it_owns() {
    let mut store = SqliteStore::in_memory(&config()).expect("内存库应可打开");
    seed(&mut store);

    let before = projected_gaps(&store, "t-1");
    assert!(
        before.contains(&GAP_POPULATION_UNKNOWN),
        "核对前应停在人群未知：{before:?}"
    );
    assert!(
        before.contains(&GAP_SWITCH_NOT_SYNCED),
        "核对前应停在开关未同步：{before:?}"
    );
    let neighbour_before = projected_gaps(&store, "t-2");

    let outcome = record(
        &mut store,
        &facts_command("k-facts-1", "acme", "web", SwitchState::Synced, true),
        500,
    )
    .expect("目标存在，核对应成功");

    assert!(outcome.changed, "值真的变了");
    assert_eq!(outcome.switch_state, "synced");
    assert!(outcome.population_known);
    assert_eq!(outcome.target_id, "t-1");
    assert_eq!(outcome.updated_at_ms, 500);
    assert!(!outcome.replayed);

    let after = projected_gaps(&store, "t-1");
    assert!(
        !after.contains(&GAP_POPULATION_UNKNOWN),
        "核对之后不应再报人群未知：{after:?}"
    );
    assert!(
        !after.contains(&GAP_SWITCH_NOT_SYNCED),
        "核对之后不应再报开关未同步：{after:?}"
    );
    assert_eq!(
        projected_gaps(&store, "t-2"),
        neighbour_before,
        "同跟踪项下另一个目标的缺口不该被这次核对动到"
    );
}

#[test]
fn a_missing_target_is_not_found_and_leaves_no_trace() {
    let mut store = SqliteStore::in_memory(&config()).expect("内存库应可打开");
    with_uow(&mut store, |uow| {
        uow.insert_delivery_tracking(&delivery_tracking("company-default", "dt-1"))
            .expect("跟踪项应可写入");
    });

    let err = record(
        &mut store,
        &facts_command("k-facts-missing", "acme", "web", SwitchState::Synced, true),
        500,
    )
    .expect_err("目标不存在应拒绝，而不是顺手建一个");

    assert_eq!(err.as_code(), Some("DELIVERY_TARGET_NOT_FOUND"));
    assert_eq!(count_rows(&store, "delivery_targets"), 0, "不得建目标");
    assert_eq!(
        count_rows(&store, "delivery_command_receipts"),
        0,
        "失败的命令不留回执，否则同键重试会读到一份没发生过的成功"
    );
}

#[test]
fn the_same_values_report_no_change_and_do_not_fake_an_audit_entry() {
    let mut store = SqliteStore::in_memory(&config()).expect("内存库应可打开");
    seed(&mut store);
    // t-2 本来就是 synced / population-known：同值核对。
    let audit_before = count_rows(&store, "audit_events");

    let same = record(
        &mut store,
        &facts_command("k-facts-same", "beta", "", SwitchState::Synced, true),
        700,
    )
    .expect("同值核对不是错误");

    assert!(!same.changed, "值没变");
    assert_eq!(
        same.updated_at_ms, 700,
        "核对时刻仍要前进：这一列记的是「最近一次核对」"
    );
    assert_eq!(
        count_rows(&store, "audit_events"),
        audit_before,
        "同值核对不记审计，否则审计里会凭空多出一次改动"
    );

    let changed = record(
        &mut store,
        &facts_command("k-facts-real", "beta", "", SwitchState::NotSynced, true),
        800,
    )
    .expect("改值应成功");
    assert!(changed.changed);
    assert_eq!(
        count_rows(&store, "audit_events"),
        audit_before + 1,
        "真的改了才记一条"
    );
}

#[test]
fn replaying_the_same_key_returns_the_first_check() {
    let mut store = SqliteStore::in_memory(&config()).expect("内存库应可打开");
    seed(&mut store);

    let first = record(
        &mut store,
        &facts_command("k-facts-replay", "acme", "web", SwitchState::Synced, true),
        500,
    )
    .expect("首次核对应成功");
    assert!(!first.replayed);

    let second = record(
        &mut store,
        &facts_command("k-facts-replay", "acme", "web", SwitchState::Synced, true),
        900,
    )
    .expect("同键同载荷应判重放");

    assert!(second.replayed, "同键同载荷是重放");
    assert_eq!(
        second.updated_at_ms, first.updated_at_ms,
        "重放给的是第一次那一刻，不是现在"
    );
    assert_eq!(
        count_rows(&store, "delivery_command_receipts"),
        1,
        "重放不新增回执"
    );

    // 同键换载荷必须冲突，不能静默改写一次现场核对。
    let mut other = facts_command(
        "k-facts-replay",
        "acme",
        "web",
        SwitchState::NotSynced,
        true,
    );
    other.population_known = false;
    let err = record(&mut store, &other, 950).expect_err("同键换载荷应冲突");
    assert_eq!(
        err.as_code(),
        Some("IDEMPOTENCY_KEY_REUSED_WITH_OTHER_PAYLOAD")
    );
}
