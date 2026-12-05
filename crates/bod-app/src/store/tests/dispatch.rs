//! 分发意图（P10 1.2）、分发授权（P10 1.3）与旧行回填判据（P10 1.4）。
//!
//! 未声明通道的断言必须打到 SQLite 的具名 CHECK 上，不能只靠 Rust 的 `parse`。
//! 应用层被绕过（迁移脚本、手工 SQL）时，这条约束仍然要响。
//! 三处授予分表：缺策略、缺授予、缺批准给出三个稳定码。
//! 旧行只分类、不猜目标：跟踪项下哪怕只有一个目标也不得写进意图。

use super::*;

use crate::delivery_deploy_correction::{
    AcceptDeployCorrectionCommand, DeployCorrectionError, NewDeployCorrection,
};
use crate::delivery_dispatch::{
    AcceptDispatchCommand, DispatchAuthQuery, DispatchError, LegacyKind, LiftAction,
    NewChannelPolicy, NewDispatch, NewTargetGrant, RecheckDispatchCommand, ResumeReason,
    ResumeVerdict, VersionLeg, dispatch_id,
};
use crate::delivery_evidence::EvidenceAvailability;

const COMPANY: &str = "company-default";

fn seed_target(store: &mut SqliteStore) {
    with_uow(store, |uow| {
        uow.insert_delivery_tracking(&delivery_tracking(COMPANY, "dt-1"))
            .expect("跟踪项应可写入");
        uow.insert_delivery_target(&delivery_target("dt-1", "t-1", "acme", "web"))
            .expect("目标应可写入");
    });
}

fn deploy_command() -> NewDispatch {
    NewDispatch {
        company_id: COMPANY.to_string(),
        project_id: "project-1".to_string(),
        tracking_id: "dt-1".to_string(),
        target_id: "t-1".to_string(),
        artifact_revision: "art-rev-1".to_string(),
        verdict: "covered".to_string(),
        verdict_evidence_revision: "o-1".to_string(),
        channel: "deploy".to_string(),
        dest_environment: "prod".to_string(),
        dest_identity: "cluster-a".to_string(),
        actor_id: "alice".to_string(),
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

fn columns(store: &SqliteStore) -> Vec<String> {
    let mut stmt = store
        .read_connection()
        .prepare("PRAGMA table_info(delivery_dispatches)")
        .expect("应能读表结构");
    stmt.query_map([], |row| row.get::<_, String>(1))
        .expect("应能列出列")
        .map(|name| name.expect("列名"))
        .collect()
}

#[test]
fn a_declared_deploy_dispatch_persists_the_six_bindings() {
    let mut store = SqliteStore::in_memory(&config()).expect("内存库应可打开");
    seed_target(&mut store);
    let command = deploy_command();
    let expected_id = dispatch_id(&command);
    let row = with_uow(&mut store, |uow| {
        uow.insert_delivery_dispatch(&command, 4_000)
            .expect("声明的部署通道应可写入")
    });
    assert_eq!(row.dispatch_id, expected_id);
    let loaded = store
        .get_delivery_dispatch(COMPANY, &row.dispatch_id)
        .expect("应能读回")
        .expect("行应在");
    assert_eq!(loaded.company_id, COMPANY);
    assert_eq!(loaded.project_id, "project-1");
    assert_eq!(loaded.target_id, "t-1");
    assert_eq!(loaded.artifact_revision, "art-rev-1");
    assert_eq!(loaded.verdict, "covered");
    assert_eq!(loaded.verdict_evidence_revision, "o-1");
    assert_eq!(loaded.channel, "deploy");
    assert_eq!(loaded.dest_environment, "prod");
    assert_eq!(loaded.dest_identity, "cluster-a");
    assert_eq!(count(&store, "outbox_deliveries"), 0, "1.2 不派发");
}

#[test]
fn an_undeclared_channel_is_rejected_by_the_named_check() {
    let mut store = SqliteStore::in_memory(&config()).expect("内存库应可打开");
    seed_target(&mut store);

    let upload = store.execute_batch_for_test(
        "INSERT INTO delivery_dispatches (
            dispatch_id, company_id, project_id, tracking_id, target_id,
            artifact_revision, verdict, verdict_evidence_revision, channel,
            dest_environment, dest_identity, accepted_by, created_at_ms)
         VALUES ('disp-upload', 'company-default', 'project-1', 'dt-1', 't-1',
                 'art-rev-1', 'covered', 'o-1', 'upload',
                 'prod', 'cluster-a', 'alice', 1)",
    );
    let message = upload.expect_err("upload 必须被库拒绝").to_string();
    assert!(
        message.contains("delivery_dispatches_channel_is_declared"),
        "必须是通道 CHECK，不是别的约束：{message}"
    );

    let file = store.execute_batch_for_test(
        "INSERT INTO delivery_dispatches (
            dispatch_id, company_id, project_id, tracking_id, target_id,
            artifact_revision, verdict, verdict_evidence_revision, channel,
            dest_environment, dest_identity, accepted_by, created_at_ms)
         VALUES ('disp-file', 'company-default', 'project-1', 'dt-1', 't-1',
                 'art-rev-1', 'covered', 'o-1', 'file',
                 'prod', 'cluster-a', 'alice', 1)",
    );
    assert!(
        file.expect_err("file 必须被库拒绝")
            .to_string()
            .contains("delivery_dispatches_channel_is_declared"),
        "文件发送同样未声明"
    );

    assert_eq!(
        count(&store, "delivery_dispatches"),
        0,
        "拒绝不得留下可外调意图"
    );
    assert_eq!(count(&store, "outbox_deliveries"), 0);
}

#[test]
fn deploy_without_destination_columns_is_rejected_by_the_channel_check() {
    let mut store = SqliteStore::in_memory(&config()).expect("内存库应可打开");
    seed_target(&mut store);
    let empty = store.execute_batch_for_test(
        "INSERT INTO delivery_dispatches (
            dispatch_id, company_id, project_id, tracking_id, target_id,
            artifact_revision, verdict, verdict_evidence_revision, channel,
            dest_environment, dest_identity, accepted_by, created_at_ms)
         VALUES ('disp-empty-dest', 'company-default', 'project-1', 'dt-1', 't-1',
                 'art-rev-1', 'covered', 'o-1', 'deploy',
                 '', 'cluster-a', 'alice', 1)",
    );
    let message = empty.expect_err("空环境必须被拒").to_string();
    assert!(
        message.contains("delivery_dispatches_deploy_destination"),
        "必须是部署目的地 CHECK：{message}"
    );
    assert_eq!(count(&store, "delivery_dispatches"), 0);
}

#[test]
fn the_table_has_no_json_payload_column() {
    let store = SqliteStore::in_memory(&config()).expect("内存库应可打开");
    let names = columns(&store);
    assert!(
        names
            .iter()
            .all(|name| !name.contains("json") && !name.contains("payload")),
        "目的地必须按列存放：{names:?}"
    );
    assert!(names.contains(&"dest_environment".to_string()));
    assert!(names.contains(&"dest_identity".to_string()));
    assert!(names.contains(&"channel".to_string()));
}

#[test]
fn insert_rejects_an_undeclared_channel_before_touching_the_table() {
    let mut store = SqliteStore::in_memory(&config()).expect("内存库应可打开");
    seed_target(&mut store);
    let mut command = deploy_command();
    command.channel = "upload".to_string();
    let err = with_uow(&mut store, |uow| {
        uow.insert_delivery_dispatch(&command, 4_000)
            .expect_err("应用层也必须拒")
    });
    match err {
        StoreError::Dispatch(DispatchError::UndeclaredChannel(channel)) => {
            assert_eq!(channel, "upload");
        }
        other => panic!("应映射稳定码，得到 {other}"),
    }
    assert_eq!(count(&store, "delivery_dispatches"), 0);
}

#[test]
fn reopening_the_database_replays_031_without_error() {
    let path = std::env::temp_dir().join(format!(
        "bod-dispatch-replay-{}-{}.db",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .expect("时钟")
            .as_nanos()
    ));
    let first = SqliteStore::open(&path, &config()).expect("首次打开");
    drop(first);
    let second = SqliteStore::open(&path, &config()).expect("重开必须成功");
    let n: i64 = second
        .read_connection()
        .query_row("SELECT COUNT(*) FROM delivery_dispatches", [], |row| {
            row.get(0)
        })
        .expect("031 的表应存在");
    assert_eq!(n, 0);
    let _ = std::fs::remove_file(&path);
}

fn seed_member(store: &SqliteStore, principal: &str) {
    store
        .execute_batch_for_test(&format!(
            "INSERT INTO project_members \
                (company_id, project_id, principal_id, kind, revision, active, updated_at_ms) \
             VALUES ('{COMPANY}', 'project-1', '{principal}', 'user', 1, 1, 1)"
        ))
        .expect("成员应可写入");
}

fn seed_owner(store: &mut SqliteStore, principal: &str) {
    seed_member(store, principal);
    with_uow(store, |uow| {
        uow.insert_project_owner(COMPANY, "project-1", principal, 5_000)
            .expect("负责人应可写入");
    });
}

fn target_grant() -> NewTargetGrant {
    NewTargetGrant {
        company_id: COMPANY.to_string(),
        project_id: "project-1".to_string(),
        tracking_id: "dt-1".to_string(),
        target_id: "t-1".to_string(),
        channel: "deploy".to_string(),
        dest_environment: "prod".to_string(),
        dest_identity: "cluster-a".to_string(),
        granted_by: "alice".to_string(),
    }
}

fn deploy_policy(project: &str, enabled: bool, requires_approval: bool) -> NewChannelPolicy {
    NewChannelPolicy {
        company_id: COMPANY.to_string(),
        project_id: project.to_string(),
        channel: "deploy".to_string(),
        enabled,
        requires_approval,
    }
}

fn seed_draft_and_send(store: &SqliteStore, intent_id: &str, bind: bool) {
    store
        .execute_batch_for_test(
            "INSERT INTO delivery_drafts (
                draft_id, company_id, tracking_id, target_id, purpose, status, revision,
                evidence_revision, recipients_json, references_json, gaps_json, text, summary,
                authored_by, created_at_ms, updated_at_ms)
             VALUES ('dr-legacy', 'company-default', 'dt-1', 't-1', 'notice', 'draft', 1,
                     'o-1', '[]', '[]', '[]', '已修复', 'sum', 'alice', 1, 1)",
        )
        .expect("草稿");
    store
        .execute_batch_for_test(&format!(
            "INSERT INTO delivery_send_intents (
                send_intent_id, company_id, tracking_id, draft_id, target_channel,
                text_revision, evidence_revision, status, accepted_by,
                created_at_ms, updated_at_ms)
             VALUES ('{intent_id}', '{COMPANY}', 'dt-1', 'dr-legacy', 'channel-acme',
                     1, 'o-1', 'prepared', 'alice', 1, 1)"
        ))
        .expect("旧发送意图");
    if bind {
        store
            .execute_batch_for_test(&format!(
                "INSERT INTO delivery_send_intent_bindings (
                    send_intent_id, company_id, tracking_id, target_id, project_id, bound_at_ms)
                 VALUES ('{intent_id}', '{COMPANY}', 'dt-1', 't-1', 'project-1', 1)"
            ))
            .expect("绑定");
    }
}

fn auth_query(project: &str) -> DispatchAuthQuery {
    DispatchAuthQuery {
        company_id: COMPANY.to_string(),
        project_id: project.to_string(),
        tracking_id: "dt-1".to_string(),
        target_id: "t-1".to_string(),
        channel: "deploy".to_string(),
        dest_environment: "prod".to_string(),
        dest_identity: "cluster-a".to_string(),
    }
}

#[test]
fn a_non_member_cannot_become_project_owner() {
    let mut store = SqliteStore::in_memory(&config()).expect("内存库");
    let err = with_uow(&mut store, |uow| {
        uow.insert_project_owner(COMPANY, "project-1", "alice", 1)
            .expect_err("非成员必须被拒")
    });
    match err {
        StoreError::Dispatch(DispatchError::NotProjectMember { principal_id }) => {
            assert_eq!(principal_id, "alice");
        }
        other => panic!("应得 NotProjectMember，得到 {other}"),
    }
    let fk = store.execute_batch_for_test(
        "INSERT INTO project_owners \
            (company_id, project_id, principal_id, revision, active, updated_at_ms) \
         VALUES ('company-default', 'project-1', 'alice', 1, 1, 1)",
    );
    assert!(
        fk.expect_err("库层外键也必须挡")
            .to_string()
            .contains("FOREIGN KEY"),
        "负责人必须先是成员"
    );
}

#[test]
fn the_three_grant_points_are_separate_tables() {
    let store = SqliteStore::in_memory(&config()).expect("内存库");
    for table in [
        "project_owners",
        "project_channel_policies",
        "dispatch_target_grants",
        "dispatch_approvals",
    ] {
        let n: i64 = store
            .read_connection()
            .query_row(
                "SELECT COUNT(*) FROM sqlite_master WHERE type = 'table' AND name = ?1",
                rusqlite::params![table],
                |row| row.get(0),
            )
            .expect("应能查表");
        assert_eq!(n, 1, "{table} 必须是独立表");
    }
    let policy_cols: Vec<String> = {
        let mut stmt = store
            .read_connection()
            .prepare("PRAGMA table_info(project_channel_policies)")
            .expect("结构");
        stmt.query_map([], |row| row.get::<_, String>(1))
            .expect("列")
            .map(|n| n.expect("名"))
            .collect()
    };
    assert!(
        !policy_cols
            .iter()
            .any(|c| c.contains("owner") || c.contains("maintainer") || c.contains("approver")),
        "策略行不存维护人：{policy_cols:?}"
    );
}

#[test]
fn an_undeclared_channel_is_rejected_on_the_policy_table() {
    let store = SqliteStore::in_memory(&config()).expect("内存库");
    let err = store.execute_batch_for_test(
        "INSERT INTO project_channel_policies \
            (company_id, project_id, channel, enabled, requires_approval, revision, updated_at_ms) \
         VALUES ('company-default', 'project-1', 'upload', 1, 1, 1, 1)",
    );
    assert!(
        err.expect_err("upload 策略必须被拒")
            .to_string()
            .contains("project_channel_policies_channel_is_declared"),
        "策略表与意图表用同一条通道单向门"
    );
}

#[test]
fn an_undeclared_channel_is_rejected_on_the_grant_table() {
    let mut store = SqliteStore::in_memory(&config()).expect("内存库");
    seed_target(&mut store);
    seed_owner(&mut store, "alice");
    let err = store.execute_batch_for_test(
        "INSERT INTO dispatch_target_grants \
            (grant_id, company_id, project_id, tracking_id, target_id, channel, \
             dest_environment, dest_identity, granted_by, revision, active, updated_at_ms) \
         VALUES ('dgr-upload', 'company-default', 'project-1', 'dt-1', 't-1', 'upload', \
                 'prod', 'cluster-a', 'alice', 1, 1, 1)",
    );
    assert!(
        err.expect_err("upload 授予必须被拒")
            .to_string()
            .contains("dispatch_target_grants_channel_is_declared"),
        "授予表与意图表用同一条通道单向门"
    );
}

#[test]
fn clearance_fails_for_missing_policy_grant_and_approval_separately() {
    let mut store = SqliteStore::in_memory(&config()).expect("内存库");
    seed_target(&mut store);
    seed_owner(&mut store, "alice");

    let missing_policy = store
        .inspect_dispatch_authorization(&auth_query("project-1"))
        .expect_err("没策略");
    assert!(matches!(
        missing_policy,
        StoreError::Dispatch(DispatchError::PolicyMissing { .. })
    ));

    with_uow(&mut store, |uow| {
        uow.put_channel_policy(&deploy_policy("project-1", true, true), "alice", 6_000)
            .expect("策略");
    });
    let missing_grant = store
        .inspect_dispatch_authorization(&auth_query("project-1"))
        .expect_err("没授予");
    assert!(matches!(
        missing_grant,
        StoreError::Dispatch(DispatchError::TargetUnauthorized { .. })
    ));

    let grant = with_uow(&mut store, |uow| {
        uow.insert_dispatch_target_grant(&target_grant(), 7_000)
            .expect("授予")
    });
    let missing_approval = store
        .inspect_dispatch_authorization(&auth_query("project-1"))
        .expect_err("没批准");
    match missing_approval {
        StoreError::Dispatch(DispatchError::ApprovalRequired { grant_id }) => {
            assert_eq!(grant_id, grant.grant_id);
        }
        other => panic!("应得 ApprovalRequired，得到 {other}"),
    }

    with_uow(&mut store, |uow| {
        uow.insert_dispatch_approval(
            COMPANY,
            "project-1",
            &grant.grant_id,
            "alice",
            "允许部署到 cluster-a",
            8_000,
        )
        .expect("批准");
    });
    let ok = store
        .inspect_dispatch_authorization(&auth_query("project-1"))
        .expect("三项齐全应放行");
    assert_eq!(ok.grant_id, grant.grant_id);
    assert!(ok.approval_id.is_some());
    assert_eq!(count(&store, "outbox_deliveries"), 0);

    with_uow(&mut store, |uow| {
        uow.put_channel_policy(&deploy_policy("project-1", false, true), "alice", 9_000)
            .expect("关闭通道");
    });
    let disabled = store
        .inspect_dispatch_authorization(&auth_query("project-1"))
        .expect_err("关闭后即使授予和批准都在也必须挡");
    assert!(matches!(
        disabled,
        StoreError::Dispatch(DispatchError::PolicyDisabled { .. })
    ));
    assert_eq!(count(&store, "outbox_deliveries"), 0);
}

#[test]
fn a_policy_that_does_not_require_approval_clears_without_an_approval_row() {
    let mut store = SqliteStore::in_memory(&config()).expect("内存库");
    seed_target(&mut store);
    seed_owner(&mut store, "alice");
    with_uow(&mut store, |uow| {
        uow.put_channel_policy(&deploy_policy("project-1", true, false), "alice", 6_000)
            .expect("策略");
        uow.insert_dispatch_target_grant(&target_grant(), 7_000)
            .expect("授予");
    });
    let ok = store
        .inspect_dispatch_authorization(&auth_query("project-1"))
        .expect("不要求批准时授予即够");
    assert!(ok.approval_id.is_none());
    assert_eq!(count(&store, "dispatch_approvals"), 0);
}

#[test]
fn a_grant_does_not_authorize_a_different_project() {
    let mut store = SqliteStore::in_memory(&config()).expect("内存库");
    seed_target(&mut store);
    seed_owner(&mut store, "alice");
    store
        .execute_batch_for_test(
            "INSERT INTO project_members \
                (company_id, project_id, principal_id, kind, revision, active, updated_at_ms) \
             VALUES ('company-default', 'project-2', 'alice', 'user', 1, 1, 1)",
        )
        .expect("另一项目的成员");
    with_uow(&mut store, |uow| {
        uow.insert_project_owner(COMPANY, "project-2", "alice", 5_100)
            .expect("另一项目的负责人");
        uow.put_channel_policy(&deploy_policy("project-1", true, false), "alice", 6_000)
            .expect("项目一策略");
        uow.put_channel_policy(&deploy_policy("project-2", true, false), "alice", 6_100)
            .expect("项目二策略");
        uow.insert_dispatch_target_grant(&target_grant(), 7_000)
            .expect("只授予项目一");
    });
    let err = store
        .inspect_dispatch_authorization(&auth_query("project-2"))
        .expect_err("项目二不得借用项目一的授予");
    assert!(matches!(
        err,
        StoreError::Dispatch(DispatchError::TargetUnauthorized { .. })
    ));
}

#[test]
fn only_an_owner_can_maintain_policy_or_grant_a_target() {
    let mut store = SqliteStore::in_memory(&config()).expect("内存库");
    seed_target(&mut store);
    seed_member(&store, "bob");
    seed_owner(&mut store, "alice");
    let err = with_uow(&mut store, |uow| {
        uow.put_channel_policy(&deploy_policy("project-1", true, true), "bob", 6_000)
            .expect_err("非负责人不能写策略")
    });
    assert!(matches!(
        err,
        StoreError::Dispatch(DispatchError::NotProjectOwner { .. })
    ));
    let err = with_uow(&mut store, |uow| {
        let mut grant = target_grant();
        grant.granted_by = "bob".to_string();
        uow.insert_dispatch_target_grant(&grant, 7_000)
            .expect_err("非负责人不能授予")
    });
    assert!(matches!(
        err,
        StoreError::Dispatch(DispatchError::NotProjectOwner { .. })
    ));
}

#[test]
fn approvals_are_append_only() {
    let mut store = SqliteStore::in_memory(&config()).expect("内存库");
    seed_target(&mut store);
    seed_owner(&mut store, "alice");
    let grant = with_uow(&mut store, |uow| {
        uow.put_channel_policy(&deploy_policy("project-1", true, true), "alice", 6_000)
            .expect("策略");
        uow.insert_dispatch_target_grant(&target_grant(), 7_000)
            .expect("授予")
    });
    with_uow(&mut store, |uow| {
        uow.insert_dispatch_approval(
            COMPANY,
            "project-1",
            &grant.grant_id,
            "alice",
            "初批",
            8_000,
        )
        .expect("批准");
    });
    let update = store.execute_batch_for_test("UPDATE dispatch_approvals SET note = '改过'");
    assert!(
        update
            .expect_err("批准不可改写")
            .to_string()
            .contains("追加式"),
        "逐次批准必须留痕，不能改原行"
    );
}

#[test]
fn reopening_the_database_replays_027_without_error() {
    let path = std::env::temp_dir().join(format!(
        "bod-dispatch-auth-replay-{}-{}.db",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .expect("时钟")
            .as_nanos()
    ));
    let first = SqliteStore::open(&path, &config()).expect("首次打开");
    drop(first);
    let second = SqliteStore::open(&path, &config()).expect("重开必须成功");
    for table in [
        "project_owners",
        "project_channel_policies",
        "dispatch_target_grants",
        "dispatch_approvals",
    ] {
        let n: i64 = second
            .read_connection()
            .query_row(&format!("SELECT COUNT(*) FROM {table}"), [], |row| {
                row.get(0)
            })
            .unwrap_or_else(|_| panic!("{table} 应存在"));
        assert_eq!(n, 0, "{table}");
    }
    let _ = std::fs::remove_file(&path);
}

#[test]
fn inspect_legacy_does_not_guess_a_target_or_write_grants() {
    let mut store = SqliteStore::in_memory(&config()).expect("内存库");
    seed_target(&mut store);
    seed_draft_and_send(&store, "si-legacy", false);

    let first = store.inspect_legacy_dispatch(COMPANY).expect("应能分类");
    let send = first
        .iter()
        .find(|d| d.kind == LegacyKind::SendIntent && d.id == "si-legacy")
        .expect("旧意图应在清单里");
    assert_eq!(send.reason, ResumeReason::TrackingOnly);
    assert_eq!(send.verdict, ResumeVerdict::BlockPendingReview);
    assert_eq!(send.lift, LiftAction::ReacceptWithExplicitTarget);
    assert_eq!(send.recovered_target_id(), None);
    let target = first
        .iter()
        .find(|d| d.kind == LegacyKind::Target && d.id == "t-1")
        .expect("旧目标应在清单里");
    assert_eq!(target.reason, ResumeReason::TargetHasNoGrant);
    assert_eq!(target.lift, LiftAction::GrantThenAcceptDispatch);
    assert_eq!(target.recovered_target_id(), None);

    let second = store.inspect_legacy_dispatch(COMPANY).expect("再读一次");
    assert_eq!(first, second, "分类幂等");
    assert_eq!(count(&store, "delivery_send_intent_bindings"), 0);
    assert_eq!(count(&store, "dispatch_target_grants"), 0);
    assert_eq!(count(&store, "delivery_dispatches"), 0);
    assert_eq!(
        store
            .read_connection()
            .query_row(
                "SELECT status FROM delivery_send_intents WHERE send_intent_id = 'si-legacy'",
                [],
                |row| row.get::<_, String>(0),
            )
            .expect("状态"),
        "prepared",
        "只读分类不得改意图状态；待复核由出站重验写入"
    );
}

#[test]
fn a_bound_send_intent_is_not_backfilled_into_a_dispatch() {
    let mut store = SqliteStore::in_memory(&config()).expect("内存库");
    seed_target(&mut store);
    seed_draft_and_send(&store, "si-bound", true);
    let decisions = store.inspect_legacy_dispatch(COMPANY).expect("应能分类");
    let send = decisions
        .iter()
        .find(|d| d.id == "si-bound")
        .expect("绑定过的发送意图仍要露面");
    assert_eq!(send.reason, ResumeReason::SendIsNotDispatch);
    assert_eq!(send.recovered_target_id(), None);
    assert_eq!(count(&store, "delivery_dispatches"), 0);
    assert_eq!(count(&store, "dispatch_target_grants"), 0);
}

#[test]
fn two_targets_on_one_tracking_item_do_not_become_a_guess() {
    let mut store = SqliteStore::in_memory(&config()).expect("内存库");
    seed_target(&mut store);
    with_uow(&mut store, |uow| {
        uow.insert_delivery_target(&delivery_target("dt-1", "t-2", "beta", "api"))
            .expect("第二个目标");
    });
    seed_draft_and_send(&store, "si-legacy", false);
    let decisions = store.inspect_legacy_dispatch(COMPANY).expect("应能分类");
    let send = decisions
        .iter()
        .find(|d| d.id == "si-legacy")
        .expect("旧意图");
    assert_eq!(send.reason, ResumeReason::TrackingOnly);
    assert_eq!(send.recovered_target_id(), None);
    assert!(send.explain.contains("2 个目标也不得选用"));
    assert_eq!(count(&store, "delivery_send_intent_bindings"), 0);
}

#[test]
fn a_live_dispatch_is_eligible_and_inspect_still_writes_nothing() {
    let mut store = SqliteStore::in_memory(&config()).expect("内存库");
    seed_target(&mut store);
    let command = deploy_command();
    with_uow(&mut store, |uow| {
        uow.insert_delivery_dispatch(&command, 4_000).expect("分发");
    });
    let decisions = store.inspect_legacy_dispatch(COMPANY).expect("应能分类");
    let dispatch = decisions
        .iter()
        .find(|d| d.kind == LegacyKind::Dispatch)
        .expect("分发行");
    assert_eq!(dispatch.verdict, ResumeVerdict::EligibleForRecheck);
    assert_eq!(dispatch.lift, LiftAction::RecheckAtOutbound);
    assert_eq!(dispatch.recovered_target_id(), Some("t-1"));
    assert!(
        decisions
            .iter()
            .any(|d| d.reason == ResumeReason::TargetHasNoGrant),
        "分发已落库也不等于目标已被授予目的地"
    );
    assert_eq!(count(&store, "dispatch_target_grants"), 0);
}

#[test]
fn granting_a_destination_lifts_the_old_target_block() {
    let mut store = SqliteStore::in_memory(&config()).expect("内存库");
    seed_target(&mut store);
    seed_owner(&mut store, "alice");
    with_uow(&mut store, |uow| {
        uow.insert_dispatch_target_grant(&target_grant(), 7_000)
            .expect("授予");
    });
    let decisions = store.inspect_legacy_dispatch(COMPANY).expect("应能分类");
    assert!(
        decisions
            .iter()
            .all(|d| d.reason != ResumeReason::TargetHasNoGrant),
        "授予之后旧目标不再出现在阻断清单：{decisions:?}"
    );
    assert_eq!(count(&store, "delivery_dispatches"), 0, "授予不是分发受理");
}

fn seed_covered_for_accept(store: &mut SqliteStore) {
    seed_target(store);
    // 观察、验证、接受、分发必须用同一个制品修订标识。真实数据里
    // `acceptances.artifact_revision` 就是被验证的那个修订的 id；这里原来写成了
    // `rev-1`（观察/验证）与 `art-rev-1`（接受/分发）两套标识，等于构造了
    // 「分发了一版没人验证过的制品」——1.7 的「已分发版本与现场不一致」缺口
    // 一上线，这几条用例就会因为这个假前提被判成待核实，红得与用例意图无关。
    with_uow(store, |uow| {
        uow.append_delivery_observation(&delivery_observation(
            "o-1",
            "t-1",
            ObservationKind::Deployment,
            100,
            "art-rev-1",
            "sha256:abc",
            "部署到客户生产环境",
        ))
        .expect("观察");
    });
    insert_verification(store, "vr-1", "art-rev-1", "verified", 101);
    seed_owner(store, "alice");
    with_uow(store, |uow| {
        uow.put_channel_policy(&deploy_policy("project-1", true, true), "alice", 6_000)
            .expect("策略");
        uow.insert_dispatch_target_grant(&target_grant(), 7_000)
            .expect("授予");
        let grant = target_grant();
        let id = crate::delivery_dispatch::target_grant_id(&grant);
        uow.insert_dispatch_approval(COMPANY, "project-1", &id, "alice", "允许", 8_000)
            .expect("批准");
    });
    store
        .execute_batch_for_test(
            "INSERT INTO artifacts (uid, company_id, project_id, kind, title, owner_id, created_at_ms)
             VALUES ('art-1', 'company-default', 'project-1', 'report', '修复包', 'alice', 1)",
        )
        .expect("制品");
    store
        .execute_batch_for_test(
            "INSERT INTO acceptances (acceptance_id, company_id, artifact_id, work_package_revision,
                input_baseline, artifact_revision, verification_rules, target_environment,
                decision, actor_id, accepted_at_ms)
             VALUES ('acc-1', 'company-default', 'art-1', 'wp-1', 'base-1',
                'art-rev-1', 'smoke', 'prod', 'accepted', 'alice', 1_200)",
        )
        .expect("接受");
}

fn accept_command() -> AcceptDispatchCommand {
    AcceptDispatchCommand {
        dispatch: deploy_command(),
        correlation_id: "req-dispatch".to_string(),
        decided_at: "2026-11-25T12:00:00Z".to_string(),
    }
}

#[test]
fn accept_persists_the_six_bindings_without_an_outbound_row() {
    let mut store = SqliteStore::in_memory(&config()).expect("内存库");
    seed_covered_for_accept(&mut store);
    let outcome = with_uow(&mut store, |uow| {
        uow.accept_delivery_dispatch(&accept_command(), 9_000)
            .expect("六项齐全应受理")
    });
    assert!(!outcome.replayed);
    assert_eq!(outcome.target_id, "t-1");
    assert_eq!(outcome.artifact_revision, "art-rev-1");
    assert_eq!(outcome.verdict, "covered");
    assert_eq!(outcome.channel, "deploy");
    assert_eq!(outcome.dest_identity, "cluster-a");
    assert_eq!(count(&store, "delivery_dispatches"), 1);
    assert_eq!(count(&store, "outbox_deliveries"), 0);
}

#[test]
fn accept_replays_the_same_bindings_without_a_second_row() {
    let mut store = SqliteStore::in_memory(&config()).expect("内存库");
    seed_covered_for_accept(&mut store);
    let first = with_uow(&mut store, |uow| {
        uow.accept_delivery_dispatch(&accept_command(), 9_000)
            .expect("首次")
    });
    let second = with_uow(&mut store, |uow| {
        uow.accept_delivery_dispatch(&accept_command(), 9_100)
            .expect("重放")
    });
    assert!(second.replayed);
    assert_eq!(second.dispatch_id, first.dispatch_id);
    assert_eq!(count(&store, "delivery_dispatches"), 1);
    assert_eq!(count(&store, "outbox_deliveries"), 0);
}

#[test]
fn accept_rejects_a_missing_acceptance_without_leaving_an_intent() {
    let mut store = SqliteStore::in_memory(&config()).expect("内存库");
    seed_covered_for_accept(&mut store);
    store
        .execute_batch_for_test("DELETE FROM acceptances")
        .expect("去掉接受");
    let err = with_uow(&mut store, |uow| {
        uow.accept_delivery_dispatch(&accept_command(), 9_000)
            .expect_err("未接受不得分发")
    });
    assert!(matches!(
        err,
        StoreError::Dispatch(DispatchError::ArtifactNotAccepted { .. })
    ));
    assert_eq!(count(&store, "delivery_dispatches"), 0);
    assert_eq!(count(&store, "outbox_deliveries"), 0);
}

#[test]
fn accept_rejects_when_the_current_verdict_is_not_covered() {
    let mut store = SqliteStore::in_memory(&config()).expect("内存库");
    seed_target(&mut store);
    seed_owner(&mut store, "alice");
    with_uow(&mut store, |uow| {
        uow.put_channel_policy(&deploy_policy("project-1", true, true), "alice", 6_000)
            .expect("策略");
        uow.insert_dispatch_target_grant(&target_grant(), 7_000)
            .expect("授予");
        let id = crate::delivery_dispatch::target_grant_id(&target_grant());
        uow.insert_dispatch_approval(COMPANY, "project-1", &id, "alice", "允许", 8_000)
            .expect("批准");
    });
    store
        .execute_batch_for_test(
            "INSERT INTO artifacts (uid, company_id, project_id, kind, title, owner_id, created_at_ms)
             VALUES ('art-1', 'company-default', 'project-1', 'report', '修复包', 'alice', 1);
             INSERT INTO acceptances (acceptance_id, company_id, artifact_id, work_package_revision,
                input_baseline, artifact_revision, verification_rules, target_environment,
                decision, actor_id, accepted_at_ms)
             VALUES ('acc-1', 'company-default', 'art-1', 'wp-1', 'base-1',
                'art-rev-1', 'smoke', 'prod', 'accepted', 'alice', 1_200)",
        )
        .expect("制品与接受");
    let err = with_uow(&mut store, |uow| {
        uow.accept_delivery_dispatch(&accept_command(), 9_000)
            .expect_err("没有有效判定")
    });
    assert!(matches!(
        err,
        StoreError::Dispatch(DispatchError::VerdictMissing { .. })
    ));
    assert_eq!(count(&store, "delivery_dispatches"), 0);
    assert_eq!(count(&store, "outbox_deliveries"), 0);
}

/// P10 主路径反证：**不直写目标事实**，受理必须先被挡住，
/// 经现场核对入口补上两项事实后，才用读路径给出的判定与证据版本去受理。
/// 这里不硬编码 "covered" / "o-1"——那会让夹具替产品回答「判定到底是什么」。
#[test]
fn accept_succeeds_after_the_site_check_without_direct_writes_to_target_facts() {
    use crate::coverage_receipt::{CoverageVerdict, SwitchState};
    use crate::delivery_api::TargetRef;
    use crate::delivery_target_facts::RecordTargetFactsCommand;

    let mut store = SqliteStore::in_memory(&config()).expect("内存库");
    with_uow(&mut store, |uow| {
        uow.insert_delivery_tracking(&delivery_tracking(COMPANY, "dt-1"))
            .expect("跟踪项应可写入");
        let mut blocked = delivery_target("dt-1", "t-1", "acme", "web");
        blocked.switch_state = SwitchState::Unknown;
        blocked.population_known = false;
        uow.insert_delivery_target(&blocked).expect("目标应可写入");
        uow.append_delivery_observation(&delivery_observation(
            "o-1",
            "t-1",
            ObservationKind::Deployment,
            100,
            "rev-1",
            "sha256:abc",
            "部署到客户生产环境",
        ))
        .expect("部署观察");
    });
    insert_verification(&store, "vr-1", "rev-1", "verified", 101);
    seed_owner(&mut store, "alice");
    with_uow(&mut store, |uow| {
        uow.put_channel_policy(&deploy_policy("project-1", true, true), "alice", 6_000)
            .expect("策略");
        uow.insert_dispatch_target_grant(&target_grant(), 7_000)
            .expect("授予");
        let grant_id = crate::delivery_dispatch::target_grant_id(&target_grant());
        uow.insert_dispatch_approval(COMPANY, "project-1", &grant_id, "alice", "允许", 8_000)
            .expect("批准");
    });
    store
        .execute_batch_for_test(
            "INSERT INTO artifacts (uid, company_id, project_id, kind, title, owner_id, created_at_ms)
             VALUES ('art-1', 'company-default', 'project-1', 'report', '修复包', 'alice', 1);
             INSERT INTO acceptances (acceptance_id, company_id, artifact_id, work_package_revision,
                input_baseline, artifact_revision, verification_rules, target_environment,
                decision, actor_id, accepted_at_ms)
             VALUES ('acc-1', 'company-default', 'art-1', 'wp-1', 'base-1',
                'art-rev-1', 'smoke', 'prod', 'accepted', 'alice', 1_200)",
        )
        .expect("制品与接受");

    // 六项绑定都齐了，唯独两项现场事实没核对：不得留下任何外调意图。
    let blocked = with_uow(&mut store, |uow| {
        uow.accept_delivery_dispatch(&accept_command(), 9_000)
            .expect_err("现场事实未核对，不得受理")
    });
    assert!(
        matches!(
            blocked,
            StoreError::Dispatch(DispatchError::VerdictMissing { .. })
        ),
        "应停在判定闸门而不是别的绑定：{blocked:?}"
    );
    assert_eq!(count(&store, "delivery_dispatches"), 0);
    assert_eq!(count(&store, "outbox_deliveries"), 0);

    // 唯一的写入路径：现场核对入口。
    with_uow(&mut store, |uow| {
        uow.record_target_facts(
            &RecordTargetFactsCommand {
                company_id: COMPANY.to_string(),
                tracking_id: "dt-1".to_string(),
                target: TargetRef {
                    customer_id: "acme".to_string(),
                    environment: "prod".to_string(),
                    deployment_unit: Some("web".to_string()),
                },
                switch_state: SwitchState::Synced,
                population_known: true,
                recorded_by: "alice".to_string(),
                note: None,
                idempotency_key: "k-p10-main-path".to_string(),
                correlation_id: "req-p10-main-path".to_string(),
                decided_at: "2026-12-03T05:00:00Z".to_string(),
            },
            8_500,
        )
        .expect("现场核对应成功");
    });

    // 判定与证据版本都从生产读路径取，不靠夹具猜。
    let (verdict, evidence) = {
        let view = crate::store::delivery::tracking_view(store.read_connection(), COMPANY, "dt-1")
            .expect("读视图应成功")
            .expect("跟踪项应存在");
        let target = view
            .targets
            .iter()
            .find(|item| item.target.target_id == "t-1")
            .expect("目标应在视图里");
        assert!(
            matches!(target.verdict, CoverageVerdict::Covered { .. }),
            "核对后应判为 covered：{:?}",
            target.verdict
        );
        (
            target.verdict.as_str().to_string(),
            target.evidence_revision.clone().unwrap_or_default(),
        )
    };
    assert_eq!(
        evidence, "o-1",
        "证据版本必须仍来自部署观察，现场核对不改写它"
    );

    let mut command = accept_command();
    command.dispatch.verdict = verdict;
    command.dispatch.verdict_evidence_revision = evidence;
    let outcome = with_uow(&mut store, |uow| {
        uow.accept_delivery_dispatch(&command, 9_100)
            .expect("六项齐全应受理")
    });
    assert!(!outcome.replayed);
    assert_eq!(outcome.verdict, "covered");
    assert_eq!(outcome.artifact_revision, "art-rev-1");
    assert_eq!(count(&store, "delivery_dispatches"), 1);
    assert_eq!(count(&store, "outbox_deliveries"), 0);
}

#[test]
fn accept_rejects_a_project_mismatch_and_an_unauthorized_destination() {
    let mut store = SqliteStore::in_memory(&config()).expect("内存库");
    seed_covered_for_accept(&mut store);
    let mut wrong_project = accept_command();
    wrong_project.dispatch.project_id = "project-other".to_string();
    let err = with_uow(&mut store, |uow| {
        uow.accept_delivery_dispatch(&wrong_project, 9_000)
            .expect_err("项目必须与跟踪项一致")
    });
    assert!(matches!(
        err,
        StoreError::Dispatch(DispatchError::ProjectMismatch { .. })
    ));

    store
        .execute_batch_for_test("UPDATE dispatch_target_grants SET active = 0")
        .expect("停用授予");
    let err = with_uow(&mut store, |uow| {
        uow.accept_delivery_dispatch(&accept_command(), 9_000)
            .expect_err("未授予目的地")
    });
    assert!(matches!(
        err,
        StoreError::Dispatch(DispatchError::TargetUnauthorized { .. })
    ));
    assert_eq!(count(&store, "delivery_dispatches"), 0);
    assert_eq!(count(&store, "outbox_deliveries"), 0);
}

fn recheck_cmd(dispatch_id: &str) -> RecheckDispatchCommand {
    RecheckDispatchCommand {
        company_id: COMPANY.to_string(),
        dispatch_id: dispatch_id.to_string(),
        actor_id: "alice".to_string(),
        correlation_id: "req-dispatch-check".to_string(),
        decided_at: "2026-11-25T13:00:00Z".to_string(),
    }
}

fn review_status(store: &SqliteStore, dispatch_id: &str) -> String {
    store
        .read_connection()
        .query_row(
            "SELECT status FROM delivery_dispatch_reviews WHERE dispatch_id = ?1",
            rusqlite::params![dispatch_id],
            |row| row.get(0),
        )
        .expect("应有重验行")
}

#[test]
fn recheck_ready_does_not_write_outbox() {
    let mut store = SqliteStore::in_memory(&config()).expect("内存库");
    seed_covered_for_accept(&mut store);
    let accepted = with_uow(&mut store, |uow| {
        uow.accept_delivery_dispatch(&accept_command(), 9_000)
            .expect("受理")
    });
    let outcome = with_uow(&mut store, |uow| {
        uow.recheck_delivery_dispatch(&recheck_cmd(&accepted.dispatch_id), 9_500)
            .expect("重验应通过")
    });
    assert!(outcome.ready);
    assert_eq!(outcome.status, "prepared");
    assert_eq!(review_status(&store, &accepted.dispatch_id), "prepared");
    assert_eq!(count(&store, "outbox_deliveries"), 0);
}

#[test]
fn recheck_blocks_when_the_channel_policy_is_disabled() {
    let mut store = SqliteStore::in_memory(&config()).expect("内存库");
    seed_covered_for_accept(&mut store);
    let accepted = with_uow(&mut store, |uow| {
        uow.accept_delivery_dispatch(&accept_command(), 9_000)
            .expect("受理")
    });
    with_uow(&mut store, |uow| {
        uow.put_channel_policy(&deploy_policy("project-1", false, true), "alice", 9_400)
            .expect("关闭通道");
    });
    let err = with_uow(&mut store, |uow| {
        uow.recheck_delivery_dispatch(&recheck_cmd(&accepted.dispatch_id), 9_500)
            .expect_err("策略失效必须阻断")
    });
    match err {
        StoreError::Dispatch(DispatchError::Blocked {
            dispatch_id,
            reason,
        }) => {
            assert_eq!(dispatch_id, accepted.dispatch_id);
            assert!(reason.contains("已关闭通道"), "{reason}");
        }
        other => panic!("应得 Blocked，得到 {other}"),
    }
    assert_eq!(
        review_status(&store, &accepted.dispatch_id),
        "pending-review"
    );
    assert_eq!(count(&store, "outbox_deliveries"), 0);
    let audits: i64 = store
        .read_connection()
        .query_row(
            "SELECT COUNT(*) FROM audit_events WHERE action = 'block-dispatch'",
            [],
            |row| row.get(0),
        )
        .expect("审计");
    assert_eq!(audits, 1);
}

#[test]
fn recheck_blocks_when_the_verdict_is_no_longer_covered() {
    let mut store = SqliteStore::in_memory(&config()).expect("内存库");
    seed_covered_for_accept(&mut store);
    let accepted = with_uow(&mut store, |uow| {
        uow.accept_delivery_dispatch(&accept_command(), 9_000)
            .expect("受理")
    });
    with_uow(&mut store, |uow| {
        uow.append_delivery_observation(&delivery_observation(
            "o-2",
            "t-1",
            ObservationKind::Rollback,
            200,
            "",
            "",
            "回滚",
        ))
        .expect("回滚观察");
    });
    let err = with_uow(&mut store, |uow| {
        uow.recheck_delivery_dispatch(&recheck_cmd(&accepted.dispatch_id), 9_500)
            .expect_err("判定失效必须阻断")
    });
    assert!(matches!(
        err,
        StoreError::Dispatch(DispatchError::Blocked { .. })
    ));
    assert_eq!(
        review_status(&store, &accepted.dispatch_id),
        "pending-review"
    );
    let again = with_uow(&mut store, |uow| {
        uow.recheck_delivery_dispatch(&recheck_cmd(&accepted.dispatch_id), 9_600)
            .expect_err("已待复核不得再改")
    });
    assert!(matches!(
        again,
        StoreError::Dispatch(DispatchError::IntentState { .. })
    ));
    let audits: i64 = store
        .read_connection()
        .query_row(
            "SELECT COUNT(*) FROM audit_events WHERE action = 'block-dispatch'",
            [],
            |row| row.get(0),
        )
        .expect("审计");
    assert_eq!(audits, 1, "第二次不得再写阻断审计");
    assert_eq!(count(&store, "outbox_deliveries"), 0);
}

#[test]
fn recheck_missing_dispatch_does_not_invent_a_row() {
    let mut store = SqliteStore::in_memory(&config()).expect("内存库");
    let err = with_uow(&mut store, |uow| {
        uow.recheck_delivery_dispatch(&recheck_cmd("disp-missing"), 1)
            .expect_err("不存在")
    });
    assert!(matches!(
        err,
        StoreError::Dispatch(DispatchError::IntentNotFound { .. })
    ));
    assert_eq!(count(&store, "delivery_dispatch_reviews"), 0);
    assert_eq!(count(&store, "outbox_deliveries"), 0);
}

#[test]
fn reopening_the_database_replays_033_without_error() {
    let path = std::env::temp_dir().join(format!(
        "bod-dispatch-review-replay-{}-{}.db",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .expect("时钟")
            .as_nanos()
    ));
    let first = SqliteStore::open(&path, &config()).expect("首次打开");
    drop(first);
    let second = SqliteStore::open(&path, &config()).expect("重开必须成功");
    let n: i64 = second
        .read_connection()
        .query_row(
            "SELECT COUNT(*) FROM delivery_dispatch_reviews",
            [],
            |row| row.get(0),
        )
        .expect("033 的表应存在");
    assert_eq!(n, 0);
    let _ = std::fs::remove_file(&path);
}

#[test]
fn reopening_backfills_a_prepared_review_for_an_existing_dispatch() {
    let path = std::env::temp_dir().join(format!(
        "bod-dispatch-review-backfill-{}-{}.db",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .expect("时钟")
            .as_nanos()
    ));
    let mut first = SqliteStore::open(&path, &config()).expect("首次打开");
    seed_target(&mut first);
    with_uow(&mut first, |uow| {
        uow.insert_delivery_dispatch(&deploy_command(), 4_000)
            .expect("1.2 路径只落意图");
    });
    drop(first);
    let second = SqliteStore::open(&path, &config()).expect("重开回填");
    assert_eq!(count(&second, "delivery_dispatch_reviews"), 1);
    let status: String = second
        .read_connection()
        .query_row("SELECT status FROM delivery_dispatch_reviews", [], |row| {
            row.get(0)
        })
        .expect("状态");
    assert_eq!(status, "prepared");
    let _ = std::fs::remove_file(&path);
}

#[test]
fn version_view_lists_the_three_groups_independently() {
    let mut store = SqliteStore::in_memory(&config()).expect("内存库");
    seed_covered_for_accept(&mut store);
    with_uow(&mut store, |uow| {
        uow.accept_delivery_dispatch(&accept_command(), 9_000)
            .expect("受理");
    });
    // 三组要真的各说各的，就得让它们分别指向不同的修订：只受理一条意图时，
    // 三组都读到 `art-rev-1`，断言相等根本证明不了「独立」。
    //
    // 追加的是两件本来就允许发生的事：再受理一条已被接受、尚未验证的版本
    // （`rev-2`），以及现场又换了一版（`rev-9`，带制品身份但还没有验证记录）。
    let mut second = deploy_command();
    second.artifact_revision = "rev-2".to_string();
    with_uow(&mut store, |uow| {
        uow.insert_delivery_dispatch(&second, 9_100)
            .expect("第二版分发意图");
        uow.append_delivery_observation(&delivery_observation(
            "o-2",
            "t-1",
            ObservationKind::Deployment,
            200,
            "rev-9",
            "sha256:def",
            "现场又换了一版",
        ))
        .expect("第二次观察");
    });
    let view = store
        .dispatch_version_view(COMPANY, "dt-1", "t-1")
        .expect("读取")
        .expect("目标存在");
    assert_eq!(view.accepted.availability, EvidenceAvailability::Found);
    assert_eq!(view.accepted.versions[0].revision, "art-rev-1");
    assert_eq!(view.dispatched.availability, EvidenceAvailability::Found);
    assert_eq!(
        view.dispatched.versions[0].revision, "rev-2",
        "已分发读的是分发意图表，不是接受记录"
    );
    assert_eq!(view.effective.availability, EvidenceAvailability::Found);
    assert_eq!(
        view.effective.versions[0].revision, "rev-9",
        "有效覆盖读的是现场观察，不是分发"
    );
}

#[test]
fn a_send_intent_does_not_count_as_a_dispatched_version() {
    let mut store = SqliteStore::in_memory(&config()).expect("内存库");
    seed_target(&mut store);
    seed_draft_and_send(&store, "si-bound", true);
    let view = store
        .dispatch_version_view(COMPANY, "dt-1", "t-1")
        .expect("读取")
        .expect("目标存在");
    assert_eq!(view.dispatched.availability, EvidenceAvailability::Absent);
    assert!(
        view.dispatched
            .reason
            .as_deref()
            .unwrap_or_default()
            .contains("发送意图不算分发")
    );
}

#[test]
fn acceptance_is_ambiguous_when_two_targets_share_the_environment() {
    let mut store = SqliteStore::in_memory(&config()).expect("内存库");
    seed_covered_for_accept(&mut store);
    with_uow(&mut store, |uow| {
        uow.insert_delivery_target(&delivery_target("dt-1", "t-2", "beta", "web"))
            .expect("同环境另一目标");
    });
    let view = store
        .dispatch_version_view(COMPANY, "dt-1", "t-1")
        .expect("读取")
        .expect("目标存在");
    assert_eq!(view.accepted.availability, EvidenceAvailability::Ambiguous);
    assert!(!view.accepted.versions.is_empty());
    assert_eq!(
        view.dispatched.availability,
        EvidenceAvailability::Absent,
        "验收候选不得冒充分发版本"
    );
}

#[test]
fn a_lone_rollback_is_not_an_effective_version() {
    let mut store = SqliteStore::in_memory(&config()).expect("内存库");
    with_uow(&mut store, |uow| {
        uow.insert_delivery_tracking(&delivery_tracking(COMPANY, "dt-1"))
            .expect("跟踪项");
        uow.insert_delivery_target(&delivery_target("dt-1", "t-1", "acme", "web"))
            .expect("目标");
        uow.append_delivery_observation(&delivery_observation(
            "o-1",
            "t-1",
            ObservationKind::Rollback,
            1_000,
            "",
            "",
            "回滚",
        ))
        .expect("回滚");
    });
    let view = store
        .dispatch_version_view(COMPANY, "dt-1", "t-1")
        .expect("读取")
        .expect("目标存在");
    assert_eq!(view.effective.availability, EvidenceAvailability::Absent);
    assert_eq!(view.effective.leg, VersionLeg::Effective);
    assert!(
        view.effective
            .reason
            .as_deref()
            .unwrap_or_default()
            .contains("回滚")
    );
}

#[test]
fn version_view_returns_none_for_an_unknown_target() {
    let mut store = SqliteStore::in_memory(&config()).expect("内存库");
    seed_target(&mut store);
    assert!(
        store
            .dispatch_version_view(COMPANY, "dt-1", "t-missing")
            .expect("读取")
            .is_none()
    );
}

// ---- MP-T4：三类阻断，各自断言「外部效果为零」（P10 3.1） ----
//
// **为什么先塞一行再断言**：夹具里 `outbox_deliveries` 本来就是 0 时，`count == 0`
// 同时成立于「正确拒绝」与「根本没接线」两种实现——那种断言不区分对错。
// 所以三类阻断都在**基线 1 行**的库上跑，断言的是「还是 1 行」，即「这次失败没有产生
// 任何新的外发意图」。基线行是用直接 INSERT 造的夹具（`outbox_deliveries` 无外键），
// 它只证明这张表在这个库里是可写的，不冒充业务事实。
fn seed_outbox_baseline(store: &SqliteStore) {
    store
        .execute_batch_for_test(
            "INSERT INTO outbox_deliveries (
                event_or_command_id, destination_id, company_id, queue_key,
                request_digest, status, created_at_ms)
             VALUES ('evt-baseline', 'dest-baseline', 'company-default', 'q-baseline',
                'sha256:baseline', 'prepared', 1)",
        )
        .expect("基线外发行");
}

/// **MP-T4 第一组**：通道可用但目标未获授权 → 阻断，外部效果为零。
///
/// 「连接器可用」在本仓没有可判定的形态：代码里没有渠道调用点（`recheck` 的输出原话是
/// 「本仓没有渠道调用点，本次未外发」），拿「连接器在线」当断言对象就是编。
/// 能判定的是授权链的另一半——**通道已声明且项目策略 enabled，而目的地授予被停用**，
/// 这正是 MP-T4 要的「可用但未授权」。
#[test]
fn mp_t4_a_usable_channel_without_a_target_grant_blocks_with_no_new_outbound() {
    let mut store = SqliteStore::in_memory(&config()).expect("内存库");
    seed_covered_for_accept(&mut store);
    seed_outbox_baseline(&store);
    store
        .execute_batch_for_test("UPDATE dispatch_target_grants SET active = 0")
        .expect("停用目的地授予");

    let err = with_uow(&mut store, |uow| {
        uow.accept_delivery_dispatch(&accept_command(), 9_000)
            .expect_err("未授权目的地不得受理")
    });
    assert!(
        matches!(
            err,
            StoreError::Dispatch(DispatchError::TargetUnauthorized { .. })
        ),
        "应报目标未授权：{err}"
    );
    assert_eq!(
        count(&store, "delivery_dispatches"),
        0,
        "拒绝不得留可外调意图"
    );
    assert_eq!(count(&store, "delivery_dispatch_reviews"), 0);
    assert_eq!(
        count(&store, "outbox_deliveries"),
        1,
        "外部效果必须为零：基线 1 行不能变成 2 行"
    );
}

/// **MP-T4 第二组**：制品已接受，但支持该目标的判定失效 → 阻断，外部效果为零。
#[test]
fn mp_t4_an_accepted_artifact_with_a_lapsed_verdict_blocks_with_no_new_outbound() {
    let mut store = SqliteStore::in_memory(&config()).expect("内存库");
    seed_covered_for_accept(&mut store);
    seed_outbox_baseline(&store);
    let accepted = with_uow(&mut store, |uow| {
        uow.accept_delivery_dispatch(&accept_command(), 9_000)
            .expect("六项齐全应受理")
    });
    assert_eq!(
        count(&store, "outbox_deliveries"),
        1,
        "受理本身也不外发（这是「受理成功 ≠ 已送达」的库层形态）"
    );

    with_uow(&mut store, |uow| {
        uow.append_delivery_observation(&delivery_observation(
            "o-2",
            "t-1",
            ObservationKind::Rollback,
            200,
            "",
            "",
            "回滚",
        ))
        .expect("回滚观察");
    });
    let err = with_uow(&mut store, |uow| {
        uow.recheck_delivery_dispatch(&recheck_cmd(&accepted.dispatch_id), 9_500)
            .expect_err("判定失效必须阻断")
    });
    assert!(
        matches!(err, StoreError::Dispatch(DispatchError::Blocked { .. })),
        "应报阻断：{err}"
    );
    assert_eq!(
        review_status(&store, &accepted.dispatch_id),
        "pending-review",
        "阻断要转待复核"
    );
    assert_eq!(
        count(&store, "outbox_deliveries"),
        1,
        "外部效果必须为零：判定失效没有换来一次外发"
    );
}

/// **MP-T4 第三组**：通道或目的地变化 → 阻断，外部效果为零。
///
/// 通道那一半在本仓只有一种形态——策略被关，已由
/// `recheck_blocks_when_the_channel_policy_is_disabled` 钉住。这里补的是另一半：
/// 受理之后目的地被挪到别处（`cluster-a` 停授、`cluster-b` 另授）。
/// **断言里有一条是重点**：意图行上的 `dest_identity` 仍是受理时的 `cluster-a`，
/// 阻断不会把意图改写成新目的地——否则「按原绑定重装事实」就成了「跟着新目的地走」。
#[test]
fn mp_t4_a_moved_destination_blocks_and_never_rewrites_the_intent() {
    let mut store = SqliteStore::in_memory(&config()).expect("内存库");
    seed_covered_for_accept(&mut store);
    seed_outbox_baseline(&store);
    let accepted = with_uow(&mut store, |uow| {
        uow.accept_delivery_dispatch(&accept_command(), 9_000)
            .expect("受理")
    });

    store
        .execute_batch_for_test(
            "UPDATE dispatch_target_grants SET active = 0 WHERE dest_identity = 'cluster-a'",
        )
        .expect("停授原目的地");
    let mut moved = target_grant();
    moved.dest_identity = "cluster-b".to_string();
    with_uow(&mut store, |uow| {
        uow.insert_dispatch_target_grant(&moved, 9_400)
            .expect("新目的地授予");
        let grant_id = crate::delivery_dispatch::target_grant_id(&moved);
        uow.insert_dispatch_approval(COMPANY, "project-1", &grant_id, "alice", "换目的地", 9_450)
            .expect("新目的地批准");
    });

    let err = with_uow(&mut store, |uow| {
        uow.recheck_delivery_dispatch(&recheck_cmd(&accepted.dispatch_id), 9_500)
            .expect_err("原目的地已停授，必须阻断")
    });
    match err {
        StoreError::Dispatch(DispatchError::Blocked { ref reason, .. }) => {
            assert!(reason.contains("尚未由负责人授予"), "{reason}");
        }
        other => panic!("应得 Blocked，得到 {other}"),
    }
    assert_eq!(
        review_status(&store, &accepted.dispatch_id),
        "pending-review"
    );
    let row = store
        .get_delivery_dispatch(COMPANY, &accepted.dispatch_id)
        .expect("读取意图")
        .expect("意图仍在");
    assert_eq!(
        row.dest_identity, "cluster-a",
        "阻断不得把意图改写成新目的地"
    );
    assert_eq!(
        count(&store, "outbox_deliveries"),
        1,
        "外部效果必须为零：换目的地没有换来一次外发"
    );
}

// ---- C12 第一组：同一跟踪项两个目标，只撤一个（P10 3.2） ----

fn dispatch_command_for(target: &str, evidence: &str, dest: &str) -> AcceptDispatchCommand {
    let mut command = accept_command();
    command.dispatch.target_id = target.to_string();
    command.dispatch.verdict_evidence_revision = evidence.to_string();
    command.dispatch.dest_identity = dest.to_string();
    command
}

/// 两个目标各有自己的部署观察与验证记录，各自一份目的地授予。
///
/// 不共用一份证据：C12 要证的正是「按自己的授权与证据继续」，
/// 共用证据时「另一个继续」可能只是被前一个的结论带过去的。
fn seed_two_independent_targets(store: &mut SqliteStore) {
    with_uow(store, |uow| {
        uow.insert_delivery_tracking(&delivery_tracking(COMPANY, "dt-1"))
            .expect("跟踪项");
        uow.insert_delivery_target(&delivery_target("dt-1", "t-1", "acme", "web"))
            .expect("目标一");
        uow.insert_delivery_target(&delivery_target("dt-1", "t-2", "acme", "api"))
            .expect("目标二");
        uow.append_delivery_observation(&delivery_observation(
            "o-1",
            "t-1",
            ObservationKind::Deployment,
            100,
            "rev-1",
            "sha256:aaa",
            "部署到 web 单元",
        ))
        .expect("目标一观察");
        uow.append_delivery_observation(&delivery_observation(
            "o-2",
            "t-2",
            ObservationKind::Deployment,
            110,
            "rev-2",
            "sha256:bbb",
            "部署到 api 单元",
        ))
        .expect("目标二观察");
    });
    insert_verification(store, "vr-1", "rev-1", "verified", 101);
    insert_verification(store, "vr-2", "rev-2", "verified", 111);
    seed_owner(store, "alice");
    with_uow(store, |uow| {
        uow.put_channel_policy(&deploy_policy("project-1", true, true), "alice", 6_000)
            .expect("策略");
        let first = target_grant();
        uow.insert_dispatch_target_grant(&first, 7_000)
            .expect("授予一");
        uow.insert_dispatch_approval(
            COMPANY,
            "project-1",
            &crate::delivery_dispatch::target_grant_id(&first),
            "alice",
            "允许一",
            8_000,
        )
        .expect("批准一");
        let mut second = target_grant();
        second.target_id = "t-2".to_string();
        second.dest_identity = "cluster-b".to_string();
        uow.insert_dispatch_target_grant(&second, 7_100)
            .expect("授予二");
        uow.insert_dispatch_approval(
            COMPANY,
            "project-1",
            &crate::delivery_dispatch::target_grant_id(&second),
            "alice",
            "允许二",
            8_100,
        )
        .expect("批准二");
    });
    store
        .execute_batch_for_test(
            "INSERT INTO artifacts (uid, company_id, project_id, kind, title, owner_id, created_at_ms)
             VALUES ('art-1', 'company-default', 'project-1', 'report', '修复包', 'alice', 1);
             INSERT INTO acceptances (acceptance_id, company_id, artifact_id, work_package_revision,
                input_baseline, artifact_revision, verification_rules, target_environment,
                decision, actor_id, accepted_at_ms)
             VALUES ('acc-1', 'company-default', 'art-1', 'wp-1', 'base-1',
                'art-rev-1', 'smoke', 'prod', 'accepted', 'alice', 1_200)",
        )
        .expect("制品与接受");
}

/// **C12 第一组**：同一跟踪项两个目标，只撤掉其中一个的授予 → 另一个按自己的授权继续。
///
/// 三句都要成立才算过：① 被撤的目标被拒；② 另一个照常受理，且落的是它自己的目的地；
/// ③ 外部效果零——失败方没有换来一次外发，成功方也没有（受理本身不外发）。
#[test]
fn c12_revoking_one_target_leaves_the_other_running_on_its_own_grant() {
    let mut store = SqliteStore::in_memory(&config()).expect("内存库");
    seed_two_independent_targets(&mut store);
    seed_outbox_baseline(&store);
    store
        .execute_batch_for_test(
            "UPDATE dispatch_target_grants SET active = 0 WHERE target_id = 't-1'",
        )
        .expect("只撤目标一");

    let refused = with_uow(&mut store, |uow| {
        uow.accept_delivery_dispatch(&dispatch_command_for("t-1", "o-1", "cluster-a"), 9_000)
            .expect_err("目标一已撤授，必须被拒")
    });
    assert!(
        matches!(
            refused,
            StoreError::Dispatch(DispatchError::TargetUnauthorized { .. })
        ),
        "应报目标未授权：{refused}"
    );
    assert_eq!(count(&store, "delivery_dispatches"), 0, "被拒不得留意图");

    let accepted = with_uow(&mut store, |uow| {
        uow.accept_delivery_dispatch(&dispatch_command_for("t-2", "o-2", "cluster-b"), 9_100)
            .expect("目标二有自己的授权与证据，应受理")
    });
    assert_eq!(accepted.target_id, "t-2");
    assert_eq!(
        accepted.dest_identity, "cluster-b",
        "落的是目标二自己的目的地"
    );
    assert_eq!(accepted.verdict, "covered");
    assert_eq!(count(&store, "delivery_dispatches"), 1);
    assert_eq!(
        count(&store, "outbox_deliveries"),
        1,
        "外部效果必须为零：一拒一受，基线行数都不变"
    );
}

// ---------------------------------------------------------------------------
// 032 部署纠正意图（P11 2.1）：原动作 + 五项绑定 + 库层能真拦的边界
// ---------------------------------------------------------------------------

/// 一条可纠正的原动作：已受理的分发意图 + 当前有效授予 + 逐次批准。
/// 返回 `(dispatch_id, grant_id, approval_id)`。原动作必须真落库——
/// FK 与「目标一致」的触发器都对着这一行比对。
fn seed_a_live_dispatch(store: &mut SqliteStore) -> (String, String, String) {
    seed_covered_for_accept(store);
    let grant = target_grant();
    let grant_id = crate::delivery_dispatch::target_grant_id(&grant);
    let approval_id = with_uow(store, |uow| {
        uow.insert_dispatch_approval(COMPANY, "project-1", &grant_id, "alice", "允许纠正", 9_000)
            .expect("批准应可写入")
            .approval_id
    });
    let dispatch_id = with_uow(store, |uow| {
        uow.accept_delivery_dispatch(&accept_command(), 9_500)
            .expect("原动作应可受理")
            .dispatch_id
    });
    (dispatch_id, grant_id, approval_id)
}

/// 纠正行的构造器：默认值与「合法那条」一致，用例只改要证伪的那一列。
/// 直接写 SQL 而不经 store 入口——2.1 只交付表与约束，入口在 2.2。
struct NewCorrectionRow {
    correction_id: String,
    target_id: String,
    original_dispatch_id: String,
    grant_id: String,
    approval_id: Option<String>,
    idempotency_key: String,
    dest_identity: String,
}

impl NewCorrectionRow {
    fn for_dispatch(original: &str, grant: &str, approval: &str) -> Self {
        Self {
            correction_id: "dc-1".to_string(),
            target_id: "t-1".to_string(),
            original_dispatch_id: original.to_string(),
            grant_id: grant.to_string(),
            approval_id: Some(approval.to_string()),
            idempotency_key: "idem-1".to_string(),
            dest_identity: "cluster-a".to_string(),
        }
    }

    fn to_sql(&self) -> String {
        let approval = match &self.approval_id {
            Some(id) => format!("'{id}'"),
            None => "NULL".to_string(),
        };
        format!(
            "INSERT INTO delivery_deploy_corrections (
                correction_id, company_id, project_id, tracking_id, target_id,
                original_dispatch_id, approved_revision, grant_id, approval_id,
                idempotency_key, dest_environment, dest_identity, requested_by,
                correlation_id, created_at_ms)
             VALUES ('{}', 'company-default', 'project-1', 'dt-1', '{}',
                     '{}', 'art-rev-2', '{}', {},
                     '{}', 'prod', '{}', 'alice', 'req-correct', 10000)",
            self.correction_id,
            self.target_id,
            self.original_dispatch_id,
            self.grant_id,
            approval,
            self.idempotency_key,
            self.dest_identity
        )
    }
}

#[test]
fn a_deploy_correction_binds_the_original_action_and_the_five_facts() {
    let mut store = SqliteStore::in_memory(&config()).expect("内存库");
    let (dispatch_id, grant_id, approval_id) = seed_a_live_dispatch(&mut store);

    let row = NewCorrectionRow::for_dispatch(&dispatch_id, &grant_id, &approval_id);
    store
        .execute_batch_for_test(&row.to_sql())
        .expect("纠正应可登记");

    let (original, target, revision, grant, approval, idem, dest): (
        String,
        String,
        String,
        String,
        Option<String>,
        String,
        String,
    ) = store
        .read_connection()
        .query_row(
            "SELECT original_dispatch_id, target_id, approved_revision, grant_id,
                    approval_id, idempotency_key, dest_identity
               FROM delivery_deploy_corrections WHERE correction_id = 'dc-1'",
            [],
            |row| {
                Ok((
                    row.get(0)?,
                    row.get(1)?,
                    row.get(2)?,
                    row.get(3)?,
                    row.get(4)?,
                    row.get(5)?,
                    row.get(6)?,
                ))
            },
        )
        .expect("纠正行应存在");

    assert_eq!(original, dispatch_id, "必须指回原动作");
    assert_eq!(target, "t-1");
    assert_eq!(revision, "art-rev-2", "获准版本是本次要落的修订");
    assert_eq!(grant, grant_id);
    assert_eq!(approval.as_deref(), Some(approval_id.as_str()));
    assert_eq!(idem, "idem-1");
    assert_eq!(dest, "cluster-a");

    // 原动作只被引用，不被改写。
    let original_revision: String = store
        .read_connection()
        .query_row(
            "SELECT artifact_revision FROM delivery_dispatches WHERE dispatch_id = ?1",
            [&dispatch_id],
            |row| row.get(0),
        )
        .expect("原动作应还在");
    assert_eq!(original_revision, "art-rev-1", "纠正不得回头改原动作的版本");
}

/// 目标二 + 它自己的授予与批准。用于「只违反一条规则」的场景：
/// 目标二若没有自己的有效授予，换目标会先撞上授予规则，测不到「目标与原动作一致」。
fn seed_second_target_with_its_own_grant(store: &mut SqliteStore) -> (String, String) {
    with_uow(store, |uow| {
        uow.insert_delivery_target(&delivery_target("dt-1", "t-2", "beta", "web"))
            .expect("目标二");
    });
    let grant = NewTargetGrant {
        target_id: "t-2".to_string(),
        dest_environment: "prod".to_string(),
        dest_identity: "cluster-a".to_string(),
        ..target_grant()
    };
    let grant_id = crate::delivery_dispatch::target_grant_id(&grant);
    with_uow(store, |uow| {
        uow.insert_dispatch_target_grant(&grant, 9_100)
            .expect("目标二授予");
    });
    let approval_id = with_uow(store, |uow| {
        uow.insert_dispatch_approval(COMPANY, "project-1", &grant_id, "alice", "目标二", 9_200)
            .expect("目标二批准")
            .approval_id
    });
    (grant_id, approval_id)
}

#[test]
fn a_correction_cannot_claim_another_target_for_the_same_original() {
    let mut store = SqliteStore::in_memory(&config()).expect("内存库");
    let (dispatch_id, _, _) = seed_a_live_dispatch(&mut store);
    // 目标二把「目标/授予/批准」三样都配齐：这样唯一还违反的就是「目标须与原动作一致」。
    let (second_grant, second_approval) = seed_second_target_with_its_own_grant(&mut store);

    let mut row = NewCorrectionRow::for_dispatch(&dispatch_id, &second_grant, &second_approval);
    row.target_id = "t-2".to_string();
    let err = store
        .execute_batch_for_test(&row.to_sql())
        .expect_err("纠正不得换到另一个目标");
    assert!(
        err.to_string().contains("项目、跟踪项与目标与原动作一致"),
        "报错应指认是哪条规则破了，实际: {err}"
    );
    assert_eq!(count(&store, "delivery_deploy_corrections"), 0);
}

#[test]
fn a_correction_cannot_use_a_grant_that_was_turned_off() {
    let mut store = SqliteStore::in_memory(&config()).expect("内存库");
    let (dispatch_id, grant_id, approval_id) = seed_a_live_dispatch(&mut store);
    store
        .execute_batch_for_test(&format!(
            "UPDATE dispatch_target_grants SET active = 0 WHERE grant_id = '{grant_id}'"
        ))
        .expect("停用授予");

    let row = NewCorrectionRow::for_dispatch(&dispatch_id, &grant_id, &approval_id);
    let err = store
        .execute_batch_for_test(&row.to_sql())
        .expect_err("停用的授予不得用于纠正");
    assert!(
        err.to_string().contains("当前有效的部署授予"),
        "报错应指认是哪条规则破了，实际: {err}"
    );
    assert_eq!(count(&store, "delivery_deploy_corrections"), 0);
}

#[test]
fn a_correction_cannot_swap_the_destination_the_grant_was_issued_for() {
    let mut store = SqliteStore::in_memory(&config()).expect("内存库");
    let (dispatch_id, grant_id, approval_id) = seed_a_live_dispatch(&mut store);

    let mut row = NewCorrectionRow::for_dispatch(&dispatch_id, &grant_id, &approval_id);
    row.dest_identity = "cluster-b".to_string();
    let err = store
        .execute_batch_for_test(&row.to_sql())
        .expect_err("授予只对 cluster-a 有效，换成 cluster-b 必须被拒");
    assert!(
        err.to_string().contains("当前有效的部署授予"),
        "实际: {err}"
    );
    assert_eq!(count(&store, "delivery_deploy_corrections"), 0);
}

#[test]
fn a_correction_cannot_borrow_an_approval_from_another_grant() {
    let mut store = SqliteStore::in_memory(&config()).expect("内存库");
    let (dispatch_id, grant_id, approval_id) = seed_a_live_dispatch(&mut store);
    // 另一个目标的授予与它自己的批准：拿这条批准去配 t-1 的授予就是借来的授权。
    let (_, borrowed) = seed_second_target_with_its_own_grant(&mut store);

    let row = NewCorrectionRow::for_dispatch(&dispatch_id, &grant_id, &borrowed);
    let err = store
        .execute_batch_for_test(&row.to_sql())
        .expect_err("批准必须属于所引用的授予");
    assert!(
        err.to_string().contains("逐次批准必须属于所引用的授予"),
        "实际: {err}"
    );
    assert_eq!(count(&store, "delivery_deploy_corrections"), 0);
    // 合法的那个批准仍然可用：拒绝的是「借」，不是「有批准」。
    let ok = NewCorrectionRow::for_dispatch(&dispatch_id, &grant_id, &approval_id);
    store
        .execute_batch_for_test(&ok.to_sql())
        .expect("合法纠正");
}

#[test]
fn the_same_idempotency_key_cannot_land_twice() {
    let mut store = SqliteStore::in_memory(&config()).expect("内存库");
    let (dispatch_id, grant_id, approval_id) = seed_a_live_dispatch(&mut store);

    let first = NewCorrectionRow::for_dispatch(&dispatch_id, &grant_id, &approval_id);
    store.execute_batch_for_test(&first.to_sql()).expect("首次");

    let mut replay = NewCorrectionRow::for_dispatch(&dispatch_id, &grant_id, &approval_id);
    replay.correction_id = "dc-2".to_string();
    let err = store
        .execute_batch_for_test(&replay.to_sql())
        .expect_err("同一幂等键不得落第二行");
    assert!(
        err.to_string().to_lowercase().contains("unique"),
        "应是唯一约束冲突，实际: {err}"
    );
    assert_eq!(count(&store, "delivery_deploy_corrections"), 1);
}

#[test]
fn a_correction_cannot_be_rewritten_or_deleted() {
    let mut store = SqliteStore::in_memory(&config()).expect("内存库");
    let (dispatch_id, grant_id, approval_id) = seed_a_live_dispatch(&mut store);
    let row = NewCorrectionRow::for_dispatch(&dispatch_id, &grant_id, &approval_id);
    store.execute_batch_for_test(&row.to_sql()).expect("登记");

    let update = store
        .execute_batch_for_test(
            "UPDATE delivery_deploy_corrections SET approved_revision = 'art-rev-9'",
        )
        .expect_err("纠正登记后不得改写");
    assert!(update.to_string().contains("追加式对象"), "实际: {update}");

    let delete = store
        .execute_batch_for_test("DELETE FROM delivery_deploy_corrections")
        .expect_err("纠正不得删除");
    assert!(delete.to_string().contains("追加式对象"), "实际: {delete}");

    let revision: String = store
        .read_connection()
        .query_row(
            "SELECT approved_revision FROM delivery_deploy_corrections WHERE correction_id = 'dc-1'",
            [],
            |row| row.get(0),
        )
        .expect("行应还在");
    assert_eq!(revision, "art-rev-2");
}

#[test]
fn recording_a_correction_produces_no_outbound_effect() {
    let mut store = SqliteStore::in_memory(&config()).expect("内存库");
    let (dispatch_id, grant_id, approval_id) = seed_a_live_dispatch(&mut store);
    assert_eq!(count(&store, "outbox_deliveries"), 0, "起点无外发");
    assert_eq!(count(&store, "delivery_dispatches"), 1);

    let row = NewCorrectionRow::for_dispatch(&dispatch_id, &grant_id, &approval_id);
    store.execute_batch_for_test(&row.to_sql()).expect("登记");

    assert_eq!(
        count(&store, "outbox_deliveries"),
        0,
        "登记纠正意图不产生外发：纠正要走到外发是 2.2 之后的事"
    );
    assert_eq!(
        count(&store, "delivery_dispatches"),
        1,
        "纠正不新增也不是分发意图"
    );
}

#[test]
fn reopening_the_database_replays_032_without_error() {
    let path = std::env::temp_dir().join(format!(
        "bod-deploy-correction-replay-{}-{}.db",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .expect("时钟")
            .as_nanos()
    ));
    let first = SqliteStore::open(&path, &config()).expect("首次打开");
    drop(first);
    let second = SqliteStore::open(&path, &config()).expect("重开必须成功");
    let n: i64 = second
        .read_connection()
        .query_row(
            "SELECT COUNT(*) FROM delivery_deploy_corrections",
            [],
            |row| row.get(0),
        )
        .expect("032 的表应存在");
    assert_eq!(n, 0);
    let _ = std::fs::remove_file(&path);
}

// ---------------------------------------------------------------------------
// 部署纠正的受理（P11 2.2 / MP-T6）：原动作未知先对账、获准修订、独立授权、幂等
//
// 「原动作结果未知」在本切片**生产上造不出来**（P10 的分发路径不写 outbox）。
// 用例用一行直插的出站记录来造：outbox 对 `delivery_dispatches` 没有外键，
// 而这条判定的判据本来就是 outbox（design D8）。它不是假守卫——它按真实事实源判定，
// 只是还没有产生该事实的路径；接上第一个渠道适配器后自动从「不可达」变「可达」。
// ---------------------------------------------------------------------------

/// 同一项目下另外两个已验收的修订：`art-rev-2` 用于正常纠正（与原版本不同，
/// 这样「原行未被改写」才看得出差别），`art-rev-3` 用于「同键不同内容」。
fn seed_more_acceptances(store: &SqliteStore) {
    store
        .execute_batch_for_test(
            "INSERT INTO artifacts (uid, company_id, project_id, kind, title, owner_id, created_at_ms)
             VALUES ('art-2', 'company-default', 'project-1', 'report', '修复包 v2', 'alice', 1),
                    ('art-3', 'company-default', 'project-1', 'report', '修复包 v3', 'alice', 1)",
        )
        .expect("制品");
    store
        .execute_batch_for_test(
            "INSERT INTO acceptances (acceptance_id, company_id, artifact_id, work_package_revision,
                input_baseline, artifact_revision, verification_rules, target_environment,
                decision, actor_id, accepted_at_ms)
             VALUES ('acc-2', 'company-default', 'art-2', 'wp-1', 'base-1',
                     'art-rev-2', 'smoke', 'prod', 'accepted', 'alice', 1_300),
                    ('acc-3', 'company-default', 'art-3', 'wp-1', 'base-1',
                     'art-rev-3', 'smoke', 'prod', 'accepted', 'alice', 1_400)",
        )
        .expect("第二、第三个验收");
}

fn deploy_correction_cmd(
    original: &str,
    revision: &str,
    grant: &str,
    approval: Option<&str>,
    key: &str,
) -> AcceptDeployCorrectionCommand {
    AcceptDeployCorrectionCommand {
        correction: NewDeployCorrection {
            company_id: COMPANY.to_string(),
            original_dispatch_id: original.to_string(),
            approved_revision: revision.to_string(),
            grant_id: grant.to_string(),
            approval_id: approval.map(str::to_string),
            idempotency_key: key.to_string(),
            requested_by: "alice".to_string(),
        },
        correlation_id: format!("req-correct-{key}"),
        decided_at: "2026-11-25T13:00:00Z".to_string(),
    }
}

/// 当前用例里那条「原动作自己的」授予：与 `seed_covered_for_accept` 写进去的一致。
fn live_grant_id() -> String {
    crate::delivery_dispatch::target_grant_id(&target_grant())
}

fn seed_unknown_outbound(store: &SqliteStore, dispatch_id: &str, status: &str) {
    store
        .execute_batch_for_test(&format!(
            "INSERT INTO outbox_deliveries (event_or_command_id, destination_id, company_id,
                 queue_key, request_digest, status, attempts, next_due_at_ms, created_at_ms)
             VALUES ('{dispatch_id}', 'cluster-a', 'company-default', 'q', 'd', '{status}', 1, 0, 10)"
        ))
        .expect("出站记录");
}

#[test]
fn a_correction_is_refused_while_the_original_outcome_is_unknown() {
    for status in ["unknown", "dispatched"] {
        let mut store = SqliteStore::in_memory(&config()).expect("内存库");
        let (dispatch_id, grant_id, approval_id) = seed_a_live_dispatch(&mut store);
        seed_more_acceptances(&store);
        // `dispatched` 也是未知：已经发出但没有回执，同样不知道落没落地。
        seed_unknown_outbound(&store, &dispatch_id, status);

        let err = with_uow(&mut store, |uow| {
            uow.accept_deploy_correction(
                &deploy_correction_cmd(
                    &dispatch_id,
                    "art-rev-2",
                    &grant_id,
                    Some(&approval_id),
                    "k-unknown",
                ),
                20_000,
            )
            .expect_err("原动作结果未知时必须先对账")
        });
        match &err {
            StoreError::DeployCorrection(DeployCorrectionError::OriginalOutcomeUnknown {
                status: reported,
                ..
            }) => assert_eq!(reported, status, "报错要说清是哪一种未知"),
            other => panic!("应报结果未知，实际: {other}"),
        }
        assert_eq!(
            count(&store, "delivery_deploy_corrections"),
            0,
            "拒绝不得留下纠正行"
        );
        assert_eq!(
            count(
                &store,
                "audit_events WHERE action = 'create-deploy-correction'"
            ),
            0,
            "受理被拒不该写出「已登记」的审计"
        );
    }
}

#[test]
fn a_correction_inherits_the_target_and_destination_from_the_original() {
    let mut store = SqliteStore::in_memory(&config()).expect("内存库");
    let (dispatch_id, grant_id, approval_id) = seed_a_live_dispatch(&mut store);
    seed_more_acceptances(&store);

    let outcome = with_uow(&mut store, |uow| {
        uow.accept_deploy_correction(
            &deploy_correction_cmd(
                &dispatch_id,
                "art-rev-2",
                &grant_id,
                Some(&approval_id),
                "k-1",
            ),
            20_000,
        )
        .expect("独立授权齐备应受理")
    });
    assert!(!outcome.replayed);
    assert_eq!(outcome.original_dispatch_id, dispatch_id);
    assert_eq!(outcome.project_id, "project-1");
    assert_eq!(outcome.tracking_id, "dt-1");
    assert_eq!(outcome.target_id, "t-1", "目标只能来自原动作");
    assert_eq!(outcome.dest_environment, "prod");
    assert_eq!(outcome.dest_identity, "cluster-a", "目的地只能来自原动作");
    assert_eq!(outcome.approved_revision, "art-rev-2");

    let row = store
        .load_deploy_correction(COMPANY, &outcome.correction_id)
        .expect("读回")
        .expect("纠正应存在");
    assert_eq!(row.idempotency_key, "k-1");
    assert_eq!(row.requested_by, "alice");
    assert_eq!(row.grant_id, grant_id);
    assert_eq!(row.approval_id.as_deref(), Some(approval_id.as_str()));

    // 原动作只被引用：版本仍是原来那一版。
    let original_revision: String = store
        .read_connection()
        .query_row(
            "SELECT artifact_revision FROM delivery_dispatches WHERE dispatch_id = ?1",
            [&dispatch_id],
            |row| row.get(0),
        )
        .expect("原动作应还在");
    assert_eq!(original_revision, "art-rev-1", "纠正不得回头改原动作");

    assert_eq!(
        count(&store, "outbox_deliveries"),
        0,
        "登记纠正不外发，也不写台账（要等真实渠道适配器）"
    );
    assert_eq!(
        count(
            &store,
            "audit_events WHERE action = 'create-deploy-correction'"
        ),
        1
    );
}

#[test]
fn the_same_correction_key_replays_without_a_second_row_or_a_second_audit() {
    let mut store = SqliteStore::in_memory(&config()).expect("内存库");
    let (dispatch_id, grant_id, approval_id) = seed_a_live_dispatch(&mut store);
    seed_more_acceptances(&store);
    let command = deploy_correction_cmd(
        &dispatch_id,
        "art-rev-2",
        &grant_id,
        Some(&approval_id),
        "k-1",
    );

    let first = with_uow(&mut store, |uow| {
        uow.accept_deploy_correction(&command, 20_000)
            .expect("首次受理")
    });
    let second = with_uow(&mut store, |uow| {
        uow.accept_deploy_correction(&command, 20_100)
            .expect("重放应返回同一条")
    });

    assert!(!first.replayed);
    assert!(second.replayed);
    assert_eq!(second.correction_id, first.correction_id);
    assert_eq!(count(&store, "delivery_deploy_corrections"), 1);
    assert_eq!(
        count(
            &store,
            "audit_events WHERE action = 'create-deploy-correction'"
        ),
        1,
        "重放不是一次新的登记，不该再写一条审计"
    );
}

#[test]
fn the_same_key_with_different_content_is_a_conflict_not_a_replay() {
    let mut store = SqliteStore::in_memory(&config()).expect("内存库");
    let (dispatch_id, grant_id, approval_id) = seed_a_live_dispatch(&mut store);
    seed_more_acceptances(&store);
    with_uow(&mut store, |uow| {
        uow.accept_deploy_correction(
            &deploy_correction_cmd(
                &dispatch_id,
                "art-rev-2",
                &grant_id,
                Some(&approval_id),
                "k-1",
            ),
            20_000,
        )
        .expect("首次受理")
    });

    let err = with_uow(&mut store, |uow| {
        uow.accept_deploy_correction(
            &deploy_correction_cmd(
                &dispatch_id,
                "art-rev-3",
                &grant_id,
                Some(&approval_id),
                "k-1",
            ),
            20_100,
        )
        .expect_err("同键不同内容不是重放")
    });
    match &err {
        StoreError::DeployCorrection(DeployCorrectionError::IdempotencyConflict {
            idempotency_key,
            ..
        }) => assert_eq!(idempotency_key, "k-1"),
        other => panic!("应报幂等键冲突，实际: {other}"),
    }
    assert_eq!(count(&store, "delivery_deploy_corrections"), 1);
}

#[test]
fn a_correction_against_an_unaccepted_revision_is_refused() {
    let mut store = SqliteStore::in_memory(&config()).expect("内存库");
    let (dispatch_id, grant_id, approval_id) = seed_a_live_dispatch(&mut store);
    seed_more_acceptances(&store);

    let err = with_uow(&mut store, |uow| {
        uow.accept_deploy_correction(
            &deploy_correction_cmd(
                &dispatch_id,
                "art-rev-9",
                &grant_id,
                Some(&approval_id),
                "k-9",
            ),
            20_000,
        )
        .expect_err("没验收的版本不得作为获准修订")
    });
    match &err {
        StoreError::DeployCorrection(DeployCorrectionError::RevisionNotAccepted { revision }) => {
            assert_eq!(revision, "art-rev-9")
        }
        other => panic!("应报获准修订未验收，实际: {other}"),
    }
    assert_eq!(count(&store, "delivery_deploy_corrections"), 0);
}

#[test]
fn a_correction_needs_a_live_grant_a_live_policy_and_its_own_approval() {
    // 三种拒绝各自独立，不能用一个「反正是拒了」含糊过去。
    // 一、授予不匹配（把 t-2 的授予拿来纠正 t-1 的原动作）。
    let mut store = SqliteStore::in_memory(&config()).expect("内存库");
    let (dispatch_id, _, approval_id) = seed_a_live_dispatch(&mut store);
    seed_more_acceptances(&store);
    let (other_grant, other_approval) = seed_second_target_with_its_own_grant(&mut store);
    let err = with_uow(&mut store, |uow| {
        uow.accept_deploy_correction(
            &deploy_correction_cmd(
                &dispatch_id,
                "art-rev-2",
                &other_grant,
                Some(&other_approval),
                "k-1",
            ),
            20_000,
        )
        .expect_err("授予必须与原动作的目标一致")
    });
    assert!(
        matches!(
            err,
            StoreError::DeployCorrection(DeployCorrectionError::GrantNotLive { .. })
        ),
        "实际: {err}"
    );

    // 二、批准不属于所引用的授予（借用 t-2 的批准配 t-1 的授予）。
    let err = with_uow(&mut store, |uow| {
        uow.accept_deploy_correction(
            &deploy_correction_cmd(
                &dispatch_id,
                "art-rev-2",
                &live_grant_id(),
                Some(&other_approval),
                "k-2",
            ),
            20_000,
        )
        .expect_err("批准必须属于该授予")
    });
    assert!(
        matches!(
            err,
            StoreError::DeployCorrection(DeployCorrectionError::ApprovalNotOfGrant { .. })
        ),
        "实际: {err}"
    );

    // 三、策略要求逐次批准，但没给。
    let err = with_uow(&mut store, |uow| {
        uow.accept_deploy_correction(
            &deploy_correction_cmd(&dispatch_id, "art-rev-2", &live_grant_id(), None, "k-3"),
            20_000,
        )
        .expect_err("策略要求批准时不能省")
    });
    assert!(
        matches!(
            err,
            StoreError::DeployCorrection(DeployCorrectionError::ApprovalRequired { .. })
        ),
        "实际: {err}"
    );

    // 四、通道策略被停用。
    store
        .execute_batch_for_test(
            "UPDATE project_channel_policies SET enabled = 0 WHERE project_id = 'project-1'",
        )
        .expect("停用策略");
    let err = with_uow(&mut store, |uow| {
        uow.accept_deploy_correction(
            &deploy_correction_cmd(
                &dispatch_id,
                "art-rev-2",
                &live_grant_id(),
                Some(&approval_id),
                "k-4",
            ),
            20_000,
        )
        .expect_err("通道停用后纠正同样不得出站")
    });
    assert!(
        matches!(
            err,
            StoreError::DeployCorrection(DeployCorrectionError::PolicyDisabled { .. })
        ),
        "实际: {err}"
    );

    assert_eq!(count(&store, "delivery_deploy_corrections"), 0);
}

#[test]
fn a_correction_for_an_unknown_original_is_refused() {
    let mut store = SqliteStore::in_memory(&config()).expect("内存库");
    let (_, grant_id, approval_id) = seed_a_live_dispatch(&mut store);
    seed_more_acceptances(&store);

    let err = with_uow(&mut store, |uow| {
        uow.accept_deploy_correction(
            &deploy_correction_cmd(
                "disp-does-not-exist",
                "art-rev-2",
                &grant_id,
                Some(&approval_id),
                "k-x",
            ),
            20_000,
        )
        .expect_err("原动作不存在时不得凭一条纠正凭空造出一次部署")
    });
    assert!(
        matches!(
            err,
            StoreError::DeployCorrection(DeployCorrectionError::OriginalNotFound { .. })
        ),
        "实际: {err}"
    );
    assert_eq!(count(&store, "delivery_deploy_corrections"), 0);
}

/// **MP-T6 第三条分支：入队后撤权。**
///
/// 撤权改的是 027 的 `dispatch_target_grants.active`——032 的 `no_update` / `no_delete`
/// 只护纠正行自己，管不到授予表（也不该管：撤权不是改历史，是改当前授权）。
/// 因此「受理之后再撤权」这个时序造得出来，不需要绕任何约束。
///
/// **这条钉的是什么，也要说清**：本切片纠正没有外发路径，所以「阻断」不可能表现为
/// 「派发时说没授权」（那个消费点要等渠道适配器，见 design D9）。这里钉的是更靠前的一层——
/// 授权检查排在幂等检查之前，撤权之后同一句话再提交**不会再以「已受理」的身份通过**，
/// 而是撞 `GrantNotLive`。它是「撤权即时生效优先于幂等放行」的库层形态：
/// 若哪天有人把幂等提到授权前面，这条用例会红。
#[test]
fn a_recorded_correction_stops_passing_once_its_grant_is_revoked() {
    let mut store = SqliteStore::in_memory(&config()).expect("内存库");
    let (dispatch_id, grant_id, approval_id) = seed_a_live_dispatch(&mut store);
    seed_more_acceptances(&store);
    // 基线外发行：不与任何分发或纠正关联。断言它「还是 1 条」才有意义，
    // 对着 `== 0` 断言是恒真的（本切片本来就没有外发路径）。
    seed_outbox_baseline(&store);
    let command = deploy_correction_cmd(
        &dispatch_id,
        "art-rev-2",
        &grant_id,
        Some(&approval_id),
        "k-revoked",
    );

    let accepted = with_uow(&mut store, |uow| {
        uow.accept_deploy_correction(&command, 20_000)
            .expect("授权仍有效时应受理")
    });
    assert_eq!(count(&store, "delivery_deploy_corrections"), 1);

    // 入队之后撤权。这一步不碰纠正行，也不碰原分发行。
    store
        .execute_batch_for_test(&format!(
            "UPDATE dispatch_target_grants
                SET active = 0, revision = revision + 1, updated_at_ms = 20_050
              WHERE grant_id = '{grant_id}'"
        ))
        .expect("撤权应可写");

    let err = with_uow(&mut store, |uow| {
        uow.accept_deploy_correction(&command, 20_100)
            .expect_err("撤权后不得再以已受理身份通过")
    });
    assert!(
        matches!(
            err,
            StoreError::DeployCorrection(DeployCorrectionError::GrantNotLive { .. })
        ),
        "应是授权失效而不是重放成功，实际: {err}"
    );

    // 历史证据仍可追溯：已登记那条既不被改写也不被撤掉。
    let row = store
        .load_deploy_correction(COMPANY, &accepted.correction_id)
        .expect("读回")
        .expect("纠正应仍在");
    assert_eq!(row.approved_revision, "art-rev-2");
    assert_eq!(row.grant_id, grant_id);

    // 外部效果为零 + 拒绝不产生第二条登记。
    assert_eq!(
        count(&store, "outbox_deliveries"),
        1,
        "撤权没有换来一次外发：基线外发行仍是 1"
    );
    assert_eq!(
        count(&store, "delivery_deploy_corrections"),
        1,
        "撤权后的重试不得落第二行"
    );
    assert_eq!(
        count(
            &store,
            "audit_events WHERE action = 'create-deploy-correction'"
        ),
        1,
        "被拒的这次不是一次新登记，不该再写审计"
    );
}

/// **MP-T6 第四条分支：获准纠正使用新的动作标识并关联原动作。**
///
/// 与上一条分开命名的理由：这一条钉的是「新动作 ≠ 改写原动作」这个身份问题，
/// 不是「授权还在不在」。两者都能红，红的原因不一样。
#[test]
fn an_approved_correction_is_a_new_action_that_points_back_at_the_original() {
    let mut store = SqliteStore::in_memory(&config()).expect("内存库");
    let (dispatch_id, grant_id, approval_id) = seed_a_live_dispatch(&mut store);
    seed_more_acceptances(&store);

    let outcome = with_uow(&mut store, |uow| {
        uow.accept_deploy_correction(
            &deploy_correction_cmd(
                &dispatch_id,
                "art-rev-2",
                &grant_id,
                Some(&approval_id),
                "k-new-action",
            ),
            20_000,
        )
        .expect("独立授权齐备应受理")
    });

    // 新标识：确定性前缀 + 与原动作不是同一个标识。
    assert!(
        outcome.correction_id.starts_with("dcr-"),
        "纠正标识应带 dcr- 前缀，实际: {}",
        outcome.correction_id
    );
    assert_ne!(
        outcome.correction_id, dispatch_id,
        "纠正不得复用原动作的标识——复用就等于改写"
    );

    // 关联：纠正行指回原动作。
    let row = store
        .load_deploy_correction(COMPANY, &outcome.correction_id)
        .expect("读回")
        .expect("纠正应存在");
    assert_eq!(row.original_dispatch_id, dispatch_id);

    // 原动作一行未动：版本、目标、目的地的值都还是受理时那一份。
    let original = store
        .get_delivery_dispatch(COMPANY, &dispatch_id)
        .expect("读取原动作")
        .expect("原动作仍在");
    assert_eq!(original.artifact_revision, "art-rev-1");
    assert_eq!(original.target_id, "t-1");
    assert_eq!(original.dest_identity, "cluster-a");

    // 两条动作并存：纠正没有顶掉原动作。
    assert_eq!(count(&store, "delivery_dispatches"), 1);
    assert_eq!(count(&store, "delivery_deploy_corrections"), 1);
}
