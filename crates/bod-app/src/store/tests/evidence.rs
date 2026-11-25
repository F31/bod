//! 三证并列（v1.3.3 §一之一；阶段 3）：验收、送达、部署各自留证、互不推证。
//!
//! 这些用例盯的是**归属与不可互推**，不是覆盖结论——覆盖结论只有一个判定入口，
//! 由 `tests::delivery` 覆盖。此处构造的真实约束是：
//!
//! 1. 验收记录只到「项目 + 环境」，同一环境有多个目标时**不能**挑一个当真；
//! 2. 只有回滚观察时，部署证是「没有」，不是「有」；
//! 3. 送达证由 `026` 的绑定表恢复，真实受理链路见 `tests::send`。

use super::*;

use crate::delivery_evidence::EvidenceAvailability;

const COMPANY: &str = "company-default";

/// 一个跟踪项 + 一个目标 + 一条部署观察。项目是 `project-1`（`delivery_tracking` 的默认值）。
fn seed_one_target(store: &mut SqliteStore) {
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
}

fn insert_artifact(store: &SqliteStore, artifact_id: &str, project_id: &str) {
    store
        .execute_batch_for_test(&format!(
            "INSERT INTO artifacts (uid, company_id, project_id, kind, title, owner_id, created_at_ms)
             VALUES ('{artifact_id}', '{COMPANY}', '{project_id}', 'report', '交付说明', 'alice', 1)"
        ))
        .expect("成果应可写入");
}

fn insert_acceptance(
    store: &SqliteStore,
    acceptance_id: &str,
    artifact_id: &str,
    environment: &str,
    revision: &str,
) {
    store
        .execute_batch_for_test(&format!(
            "INSERT INTO acceptances (acceptance_id, company_id, artifact_id, work_package_revision,
                input_baseline, artifact_revision, verification_rules, target_environment,
                decision, actor_id, accepted_at_ms)
             VALUES ('{acceptance_id}', '{COMPANY}', '{artifact_id}', 'wp-1', 'base-1',
                '{revision}', 'smoke', '{environment}', 'accepted', 'alice', 1_200)"
        ))
        .expect("验收应可写入");
}

/// 同一项目内同一环境只有一个目标时，验收记录可唯一归到它；其余两组各查各的。
#[test]
fn an_acceptance_is_attributed_when_the_environment_has_a_single_target() {
    let mut store = SqliteStore::in_memory(&config()).expect("内存库应可打开");
    seed_one_target(&mut store);
    insert_artifact(&store, "repo-x", "project-1");
    insert_acceptance(&store, "acc-1", "repo-x", "prod", "rev-1");

    let view = store
        .delivery_evidence_view(COMPANY, "dt-1", "t-1")
        .expect("读取应成功")
        .expect("目标应存在");

    assert_eq!(view.acceptance.availability, EvidenceAvailability::Found);
    assert_eq!(view.acceptance.refs.len(), 1);
    assert_eq!(view.acceptance.refs[0].id, "acc-1");
    assert!(
        view.acceptance.refs[0].detail.contains("revision=rev-1"),
        "{}",
        view.acceptance.refs[0].detail
    );
    assert_eq!(view.deployment.availability, EvidenceAvailability::Found);

    // 送达证这一格必须诚实地空着：没有任何发送意图，不能因为「验收有了」就算有。
    assert_eq!(view.dispatch.availability, EvidenceAvailability::Absent);
    assert!(view.dispatch.refs.is_empty());
    assert!(!view.all_found(), "三证缺一组就不是齐全");
}

/// 同一项目同一环境有两个目标：验收记录只能给候选，不得挑一个。
#[test]
fn an_acceptance_becomes_ambiguous_when_two_targets_share_the_environment() {
    let mut store = SqliteStore::in_memory(&config()).expect("内存库应可打开");
    seed_one_target(&mut store);
    with_uow(&mut store, |uow| {
        // 同环境、不同客户：验收记录（只到环境）分不清是哪一家。
        uow.insert_delivery_target(&delivery_target("dt-1", "t-2", "beta", "web"))
            .expect("第二个目标应可写入");
    });
    insert_artifact(&store, "repo-x", "project-1");
    insert_acceptance(&store, "acc-1", "repo-x", "prod", "rev-1");

    let view = store
        .delivery_evidence_view(COMPANY, "dt-1", "t-1")
        .expect("读取应成功")
        .expect("目标应存在");

    assert_eq!(
        view.acceptance.availability,
        EvidenceAvailability::Ambiguous
    );
    assert!(
        !view.acceptance.availability.is_found(),
        "不可唯一确定时不能算 found"
    );
    let reason = view.acceptance.reason.as_deref().unwrap_or_default();
    assert!(reason.contains("2 个目标"), "{reason}");
    assert!(reason.contains("无法唯一归到 t-1"), "{reason}");
    // 候选仍要列出来：不给候选，人就没法自己去核。
    assert_eq!(view.acceptance.refs.len(), 1);
}

/// 只到别的环境的验收不算本目标的验收。
#[test]
fn an_acceptance_for_another_environment_is_not_borrowed() {
    let mut store = SqliteStore::in_memory(&config()).expect("内存库应可打开");
    seed_one_target(&mut store);
    insert_artifact(&store, "repo-x", "project-1");
    insert_acceptance(&store, "acc-1", "repo-x", "staging", "rev-1");

    let view = store
        .delivery_evidence_view(COMPANY, "dt-1", "t-1")
        .expect("读取应成功")
        .expect("目标应存在");
    assert_eq!(view.acceptance.availability, EvidenceAvailability::Absent);
    assert!(view.acceptance.refs.is_empty());
}

/// 只剩回滚时，部署证是「没有」——回滚证明撤下过，不证明当前生效。
#[test]
fn a_lone_rollback_does_not_count_as_deployment_evidence() {
    let mut store = SqliteStore::in_memory(&config()).expect("内存库应可打开");
    with_uow(&mut store, |uow| {
        uow.insert_delivery_tracking(&delivery_tracking(COMPANY, "dt-1"))
            .expect("跟踪项应可写入");
        uow.insert_delivery_target(&delivery_target("dt-1", "t-1", "acme", "web"))
            .expect("目标应可写入");
        uow.append_delivery_observation(&delivery_observation(
            "o-1",
            "t-1",
            ObservationKind::Rollback,
            1_000,
            "",
            "",
            "回滚到上一版",
        ))
        .expect("回滚观察应可写入");
    });

    let view = store
        .delivery_evidence_view(COMPANY, "dt-1", "t-1")
        .expect("读取应成功")
        .expect("目标应存在");
    assert_eq!(view.deployment.availability, EvidenceAvailability::Absent);
    // 记录仍然列出来：人要看得到「有一条回滚」，只是它不点亮这一组。
    assert_eq!(view.deployment.refs.len(), 1);
    let reason = view.deployment.reason.as_deref().unwrap_or_default();
    assert!(reason.contains("回滚"), "{reason}");
}

/// 目标不属于该跟踪项、或不属于该公司时返回 `None`，不返回三证全缺的空壳。
#[test]
fn an_unknown_or_foreign_target_yields_none() {
    let mut store = SqliteStore::in_memory(&config()).expect("内存库应可打开");
    seed_one_target(&mut store);

    assert!(
        store
            .delivery_evidence_view(COMPANY, "dt-1", "t-unknown")
            .expect("读取应成功")
            .is_none(),
        "库里没有这个目标就不能造一份空视图"
    );
    assert!(
        store
            .delivery_evidence_view("company-other", "dt-1", "t-1")
            .expect("读取应成功")
            .is_none(),
        "别家公司读不到本公司的目标"
    );
    assert!(
        store
            .delivery_evidence_view(COMPANY, "dt-unknown", "t-1")
            .expect("读取应成功")
            .is_none(),
        "跟踪项不存在时同理"
    );
}
