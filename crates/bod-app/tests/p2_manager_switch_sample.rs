//! P2 4.4 真实项目样本：负责人 A → B 切换，员工执行继续、已接受成果保留、旧票失效。
//!
//! 与 5.1 的库内状态机不同，这里用真实 SQLite 文件保存一个项目、两个员工 Issue、
//! 一条运行中的 invocation 与一条已接受成果，再从这些持久事实装配切换计划。
//! 仍未覆盖：两个真实运行配置上的切换；本样本只证明产品/持久事实层的切换接缝。

use bod_app::config::BodConfig;
use bod_app::domain::artifact::{
    AcceptanceBinding, AcceptanceDecision, AcceptanceRecord, Artifact, ArtifactKind,
    ArtifactRevision, ArtifactVisibility, Digest, DigestAlgorithm, StorageRef,
};
use bod_app::domain::budget::{LedgerEntry, LedgerEntryKind, Measure};
use bod_app::domain::execution::{ExecutionState, InvocationRecord};
use bod_app::domain::execution::{ObservationEnvelope, ObservationType};
use bod_app::domain::model::{
    AcceptanceCriteria, Assignment, Issue, IssueKind, IssueSpec, Owner, OwnerKind, Phase,
    ResourceMeta, ResourceStatus, Scope,
};
use bod_app::domain::{DomainId, Version};
use bod_app::manager_transfer::{
    AppointRequest, ManagementAppointment, ManagementCommand, ManagementCommandSet, ManagementGate,
    ManagementScope, ManagementTicket, TransferError,
};
use bod_app::staff_continuation::{ContinuityState, Directive, PlanParty, plan};
use bod_app::store::SqliteStore;

const COMPANY: &str = "company-sample";
const PROJECT: &str = "project-real";
const AUDIENCE: &str = "host:local";
const NOW_MS: i64 = 1_766_000_000_000;
const AT: &str = "2026-12-08T12:00:00Z";

fn scope() -> ManagementScope {
    ManagementScope::project(PROJECT)
}

fn commands() -> ManagementCommandSet {
    ManagementCommandSet::new(vec![
        ManagementCommand::ReadStatus,
        ManagementCommand::PlanRevise,
    ])
    .unwrap()
}

fn appoint_request(manager: &str, at: &str) -> AppointRequest {
    AppointRequest::new(
        COMPANY,
        scope(),
        manager,
        "grant:manager-r2",
        "user-owner",
        at,
        Some("2027-01-01T00:00:00Z".to_string()),
        AUDIENCE,
        commands(),
    )
}

fn add_issue(store: &mut SqliteStore, uid: &str, owner: &str, phase: Phase) {
    let issue = Issue {
        meta: ResourceMeta {
            uid: DomainId::new(uid),
            company_id: DomainId::new(COMPANY),
            project_id: Some(DomainId::new(PROJECT)),
            resource_version: Version::INITIAL,
            generation: 1,
            deletion_requested_at: None,
        },
        kind: IssueKind::Coding,
        repository: None,
        spec: IssueSpec {
            title: format!("{uid} 的真实工作"),
            assignment: Some(Assignment {
                owner: Owner {
                    kind: OwnerKind::Agent,
                    id: DomainId::new(owner),
                },
                scope: Scope {
                    company_id: DomainId::new(COMPANY),
                    project_id: Some(DomainId::new(PROJECT)),
                    issue_id: Some(DomainId::new(uid)),
                },
                grant_revision: 1,
            }),
            acceptance: AcceptanceCriteria {
                criteria: vec!["测试通过".to_string()],
            },
        },
        status: ResourceStatus {
            phase,
            observed_generation: 1,
            conditions: Vec::new(),
        },
    };
    let uow = store.transaction().unwrap();
    uow.insert_issue(&issue).unwrap();
    uow.commit().unwrap();
}

fn add_run(store: &mut SqliteStore, run_id: &str, issue_uid: &str) {
    let uow = store.transaction().unwrap();
    uow.insert_run(run_id, COMPANY, issue_uid, "wp-running", "Running")
        .unwrap();
    uow.commit().unwrap();
}

fn add_invocation(store: &mut SqliteStore, invocation_id: &str, run_id: &str) {
    let record = InvocationRecord {
        invocation_id: invocation_id.to_string(),
        company_id: COMPANY.to_string(),
        run_id: run_id.to_string(),
        work_package_revision: "wp-running".to_string(),
        attempt_id: format!("attempt-{run_id}"),
        binding_id: "binding-1".to_string(),
        fencing_token: 7,
        adapter_id: "adapter.durable-process".to_string(),
        adapter_version: "1.0.0".to_string(),
        params_canonical: "{}".to_string(),
        params_digest: "sha256:00".to_string(),
        execution_id: Some(format!("exec-{run_id}")),
        state: ExecutionState::Running,
        created_at_ms: NOW_MS,
        accepted_at_ms: Some(NOW_MS),
        last_observed_at_ms: Some(NOW_MS),
        retention_until_ms: None,
    };
    let uow = store.transaction().unwrap();
    uow.insert_invocation(&record).unwrap();
    uow.commit().unwrap();
}

fn add_committed_fee(store: &mut SqliteStore) {
    let entry = LedgerEntry {
        entry_id: "fee-1".to_string(),
        company_id: DomainId::new(COMPANY),
        project_id: Some(DomainId::new(PROJECT)),
        agent_id: Some(DomainId::new("agent-employee-a")),
        work_package_id: None,
        reservation_id: None,
        usage_key: Some("usage:employee-a:before-switch".to_string()),
        kind: LedgerEntryKind::Commit,
        measure: Measure::money_micros(1200, "CNY"),
        amount: 1200,
        source: "test:real-sample".to_string(),
        reason: Some("切换前已结算费用".to_string()),
        created_at_ms: NOW_MS,
    };
    let uow = store.transaction().unwrap();
    uow.insert_ledger_entry(&entry).unwrap();
    uow.commit().unwrap();
}

fn add_accepted_artifact(store: &mut SqliteStore) {
    let artifact = Artifact {
        id: DomainId::new("art-done"),
        company_id: DomainId::new(COMPANY),
        project_id: DomainId::new(PROJECT),
        kind: ArtifactKind::Report,
        title: "已接受的交付".to_string(),
        owner: DomainId::new("agent-employee-b"),
        visibility: ArtifactVisibility::Internal,
        accepted_revision: None,
    };
    let uow = store.transaction().unwrap();
    uow.insert_artifact(&artifact, NOW_MS).unwrap();
    uow.commit().unwrap();

    let digest = "a".repeat(64);
    let revision = ArtifactRevision {
        revision_id: DomainId::new("rev-accepted"),
        artifact_id: DomainId::new("art-done"),
        base_revision: None,
        storage: StorageRef::Cas(digest.clone()),
        digest: Digest {
            algorithm: DigestAlgorithm::Sha256,
            value: digest,
        },
        size_bytes: 128,
        mime: "text/markdown".to_string(),
        produced_by: DomainId::new("agent-employee-b"),
        source_note: "真实项目样本".to_string(),
        depends_on: Vec::new(),
        created_at_ms: NOW_MS,
    };
    let uow = store.transaction().unwrap();
    uow.insert_artifact_revision(COMPANY, &revision).unwrap();
    uow.commit().unwrap();

    let record = AcceptanceRecord {
        acceptance_id: DomainId::new("acc-done"),
        artifact_id: DomainId::new("art-done"),
        binding: AcceptanceBinding {
            work_package_revision: DomainId::new("wp-done"),
            input_baseline: DomainId::new("input-done"),
            artifact_revision: DomainId::new("rev-accepted"),
            verification_rules: DomainId::new("rules-done"),
            target_environment: DomainId::new("env-local"),
            merge_combination: None,
        },
        decision: AcceptanceDecision::Accepted,
        actor: DomainId::new("user-owner"),
        reason: "真实项目样本接受".to_string(),
        evidence_refs: vec!["test:real-sample".to_string()],
        accepted_at_ms: NOW_MS,
        superseded_by: None,
    };
    let uow = store.transaction().unwrap();
    uow.insert_acceptance(COMPANY, &record).unwrap();
    assert!(
        uow.cas_accepted_revision("art-done", None, "rev-accepted")
            .unwrap()
    );
    uow.commit().unwrap();
}

#[test]
fn manager_switch_keeps_employee_run_and_accepted_artifact() {
    let root = std::env::temp_dir().join(format!(
        "bod-manager-sample-{}-{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ));
    std::fs::create_dir_all(&root).unwrap();
    let mut store = SqliteStore::open(&root.join("bod.db"), &BodConfig::default()).unwrap();

    // 真实项目：两个员工任务，一个仍在运行，一个已接受成果。
    add_issue(
        &mut store,
        "issue-running",
        "agent-employee-a",
        Phase::Running,
    );
    add_issue(
        &mut store,
        "issue-running-2",
        "agent-employee-b",
        Phase::Running,
    );
    add_run(&mut store, "run-1", "issue-running");
    add_invocation(&mut store, "inv-1", "run-1");
    add_run(&mut store, "run-2", "issue-running-2");
    add_invocation(&mut store, "inv-2", "run-2");
    add_committed_fee(&mut store);
    add_issue(
        &mut store,
        "issue-done",
        "agent-employee-b",
        Phase::Succeeded,
    );
    add_accepted_artifact(&mut store);

    let mut a = ManagementAppointment::appoint(&store, appoint_request("manager-a", AT), NOW_MS)
        .expect("A 任命应成功");
    let old_ticket = ManagementTicket::issue(
        &a,
        ManagementCommand::ReadStatus,
        AT,
        "2026-12-08T12:15:00Z",
    )
    .unwrap();

    // 切换前先受理一条旧命令；同键重放在切换后仍是重放，不变成第二次应用。
    let mut gate = ManagementGate::new(&store, COMPANY, AUDIENCE);
    let before_switch = gate
        .submit(
            &old_ticket,
            "cmd-before-switch",
            "2026-12-08T12:02:00Z",
            NOW_MS,
        )
        .expect("切换前旧票应受理");
    assert!(!before_switch.replayed);

    a.revoke(&store, "2026-12-08T12:20:00Z", a.version, NOW_MS + 1)
        .expect("A 撤任应成功");
    let b = ManagementAppointment::appoint(
        &store,
        appoint_request("manager-b", "2026-12-08T12:30:00Z"),
        NOW_MS + 2,
    )
    .expect("B 任命应成功");
    assert_eq!(a.authority_epoch, 1);
    assert_eq!(b.authority_epoch, 3, "撤任占一个 epoch，新任命再 +1");

    let replay = gate
        .submit(
            &old_ticket,
            "cmd-before-switch",
            "2026-12-08T12:35:00Z",
            NOW_MS + 3,
        )
        .expect("同键重放应返回原结果，不重新应用");
    assert!(replay.replayed, "切换后旧命令只重放，不产生第二次应用");
    let err = gate
        .submit(
            &old_ticket,
            "cmd-old-manager",
            "2026-12-08T12:36:00Z",
            NOW_MS + 4,
        )
        .expect_err("旧经理票必须失效");
    assert!(matches!(
        err,
        TransferError::Rejected {
            code: bod_app::manager_transfer::CommandRejectionCode::StaleAppointment,
            ..
        }
    ));
    assert_eq!(
        store
            .list_management_commands(COMPANY, &scope().scope_key())
            .unwrap()
            .len(),
        2,
        "旧命令重放不写第二条；切换后新命令只留一条拒绝审计"
    );

    let state = ContinuityState::load(&store, COMPANY, &scope()).unwrap();
    let switch = plan(&state, "manager-a").unwrap();
    assert_eq!(
        switch.directive_for_run("run-1"),
        Some(Directive::Continue),
        "员工 1 运行中的 Run 不因换经理停止或重派"
    );
    assert_eq!(
        switch.directive_for_run("run-2"),
        Some(Directive::Continue),
        "员工 2 运行中的 Run 不因换经理停止或重派"
    );
    assert_eq!(
        switch.directive_for_artifact("art-done"),
        Some(Directive::Preserve),
        "已接受成果不重做"
    );
    assert_eq!(switch.counts().continue_runs, 2, "两项在途工作都继续");
    assert_eq!(switch.counts().preserved, 1);
    assert_eq!(
        switch.employee_items().len(),
        2,
        "两项员工工作都在，旧经理没有被当成员工"
    );
    assert!(
        switch.may_redo("art-done").is_err(),
        "重做已接受成果必须被拒"
    );
    assert_eq!(
        switch.employee_items()[0].party,
        PlanParty::Employee,
        "员工项归属不随负责人切换改变"
    );

    let ledger = store.list_ledger_entries(COMPANY).unwrap();
    assert_eq!(ledger.len(), 1, "切换不删除已结算费用");
    assert_eq!(ledger[0].entry_id, "fee-1");
    assert_eq!(ledger[0].amount, 1200);

    // 迟到员工反馈在切换后仍按同一 invocation 入账，不因旧经理离开被拒。
    let late = ObservationEnvelope {
        invocation_id: "inv-1".to_string(),
        source_epoch: 1,
        stream_id: "log".to_string(),
        source_sequence: 1,
        observed_at_ms: NOW_MS + 300,
        kind: ObservationType::Usage,
        payload: "late employee usage".to_string(),
        origin: "agent-employee-a".to_string(),
    };
    let receipt =
        bod_app::protocol_reliability::receive_observation(&mut store, &late, None, NOW_MS + 301)
            .unwrap();
    assert!(receipt.persisted, "迟到员工反馈必须落库");
    assert_eq!(store.count_observations("inv-1").unwrap(), 1);
    assert_eq!(store.list_ledger_entries(COMPANY).unwrap(), ledger);

    let _ = std::fs::remove_dir_all(&root);
}

/// 两个真实运行时的进程在负责人切换前后都保持 Running，切换不杀员工会话。
///
/// 这里的 Python/node 是真实子进程（`adapter.durable-process`），不是内存状态；
/// 负责人数据仍来自同一个真实 SQLite 项目。运行时缺失时测试跳过（不伪造通过）。
#[test]
fn manager_switch_keeps_two_real_runtime_processes_running() {
    use bod_app::domain::execution::ExecutionState;
    use bod_app::durable_process::{DurableProcessAdapter, DurableProcessConfig};
    use bod_app::invocation::{StartOutcome, StartTransport};
    use std::time::Duration;

    let root = std::env::temp_dir().join(format!(
        "bod-manager-runtimes-{}-{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ));
    std::fs::create_dir_all(&root).unwrap();

    let mut python = match which("python3") {
        Some(exe) => DurableProcessAdapter::new(
            DurableProcessConfig::new(
                exe,
                vec![
                    "-c".to_string(),
                    "import time; print('ready-python', flush=True); time.sleep(20)".to_string(),
                ],
                root.join("python"),
            ),
            NOW_MS,
        ),
        None => {
            eprintln!("跳过：本机没有 python3");
            let _ = std::fs::remove_dir_all(&root);
            return;
        }
    };
    let mut node = match which("node") {
        Some(exe) => DurableProcessAdapter::new(
            DurableProcessConfig::new(
                exe,
                vec![
                    "-e".to_string(),
                    "console.log('ready-node'); setTimeout(() => {}, 20000)".to_string(),
                ],
                root.join("node"),
            ),
            NOW_MS,
        ),
        None => {
            eprintln!("跳过：本机没有 node");
            let _ = python.cancel("inv-python");
            let _ = std::fs::remove_dir_all(&root);
            return;
        }
    };

    let request = |id: &str| bod_app::domain::execution::StartRequest {
        invocation_id: id.to_string(),
        run_id: format!("run-{id}"),
        work_package_revision: "wp-runtime".to_string(),
        attempt_id: format!("attempt-{id}"),
        binding_id: "binding-runtime".to_string(),
        fencing_token: 1,
        agent_ref: "agent-employee".to_string(),
        runtime_config_revision: "runtime-config-1".to_string(),
        context_bundle_ref: "ctx".to_string(),
        workspace_ref: "ws".to_string(),
        grant_ref: "grant".to_string(),
        reservation_refs: Vec::new(),
        deadline_at_ms: None,
    };
    assert!(matches!(
        python.start(&request("inv-python")),
        StartOutcome::Accepted { .. }
    ));
    assert!(matches!(
        node.start(&request("inv-node")),
        StartOutcome::Accepted { .. }
    ));
    std::thread::sleep(Duration::from_millis(400));
    assert_eq!(python.inspect("inv-python"), Some(ExecutionState::Running));
    assert_eq!(node.inspect("inv-node"), Some(ExecutionState::Running));

    // 同一真实项目做 A→B 切换；两个运行时进程不参与席位，切换也不碰它们。
    let store = SqliteStore::open(&root.join("bod.db"), &BodConfig::default()).unwrap();
    let mut a =
        ManagementAppointment::appoint(&store, appoint_request("manager-a", AT), NOW_MS).unwrap();
    a.revoke(&store, "2026-12-08T12:20:00Z", a.version, NOW_MS + 1)
        .unwrap();
    ManagementAppointment::appoint(
        &store,
        appoint_request("manager-b", "2026-12-08T12:30:00Z"),
        NOW_MS + 2,
    )
    .unwrap();

    std::thread::sleep(Duration::from_millis(200));
    assert_eq!(
        python.inspect("inv-python"),
        Some(ExecutionState::Running),
        "切换后 Python 员工进程仍在运行"
    );
    assert_eq!(
        node.inspect("inv-node"),
        Some(ExecutionState::Running),
        "切换后 Node 员工进程仍在运行"
    );
    assert!(
        !python.observations("inv-python").is_empty(),
        "Python 真实运行时已产出事件"
    );
    assert!(
        !node.observations("inv-node").is_empty(),
        "Node 真实运行时已产出事件"
    );

    assert_eq!(
        python.cancel("inv-python"),
        bod_app::domain::execution::CancelStage::Confirmed
    );
    assert_eq!(
        node.cancel("inv-node"),
        bod_app::domain::execution::CancelStage::Confirmed
    );
    let _ = std::fs::remove_dir_all(&root);
}

fn which(name: &str) -> Option<String> {
    std::process::Command::new(name)
        .arg("--version")
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .status()
        .ok()
        .filter(|status| status.success())
        .map(|_| name.to_string())
}
