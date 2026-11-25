//! 研判事实装配（P9 B4 4.1a）：六项事实装得出来，缺行报缺，且装配**只读**。
//!
//! 这些用例全部打真实 SQLite：装配的每一条口径都是一句 SQL，替身只会验证替身。
//! 两组断言必须同时存在：
//! - **有行**的一侧（装出来的值对不对），
//! - **缺行**的一侧（是不是把缺的填成了默认值）——后者才是这类「装配端口」最容易假绿的地方。

use super::*;

use crate::collaboration_plan::ReorgCandidate;
use crate::domain::DomainId;
use crate::domain::budget::{BudgetScopeKind, Dimension};
use crate::domain::coordination::{
    BudgetStanding, Capability, CapacityStanding, CoordinationSnapshot, Fact, NextAction,
    TaskAssessment, TriggerReason, WorkPackageRef,
};
use crate::store::coordination_facts::{
    BudgetProbe, CoordinationFactsError, CoordinationFactsPort, CoordinationFactsRequest,
    PlanningCandidates,
};
use rusqlite::params;

const COMPANY: &str = "company-default";
const PROJECT: &str = "project-alpha";
const ISSUE: &str = "issue-1";
const REVISION: &str = "issue-1-r1";
const AGENT: &str = "agent-alpha";
const ADAPTER: &str = "adapter-runtime-1";
const ADAPTER_VERSION: &str = "1.0";
/// 判定时刻。过期判据是 `expires_at_ms <= now_ms`，所以两边都必须写死，不能读系统时钟。
const NOW_MS: i64 = 1_000_000;

// -----------------------------------------------------------------------
// 夹具：每张表只写本用例关心的列，其余走 schema 默认值
// -----------------------------------------------------------------------

/// 插一行工作包。`project` 为 `None` 时插空项目号（用于「没有归属」那条用例）。
fn seed_package(store: &mut SqliteStore, project: Option<&str>, owner: Option<&str>) {
    with_uow(store, |uow| {
        uow.conn
            .execute(
                "INSERT INTO issues (uid, company_id, project_id, kind, title, owner_id, owner_kind)
                 VALUES (?1, ?2, ?3, 'Coding', '标题', ?4, ?5)",
                params![ISSUE, COMPANY, project, owner, owner.map(|_| "Agent")],
            )
            .expect("插入工作包");
    });
}

fn seed_queue(store: &mut SqliteStore, state: &str, lease_owner: Option<&str>, token: i64) {
    with_uow(store, |uow| {
        uow.conn
            .execute(
                "INSERT INTO work_queue
                     (company_id, queue_key, state, wanted_generation, claimed_generation,
                      lease_owner, lease_token)
                 VALUES (?1, ?2, ?3, 1, 1, ?4, ?5)",
                params![COMPANY, format!("issue:{ISSUE}"), state, lease_owner, token],
            )
            .expect("插入队列行");
    });
}

/// 额外插一条别人的队列行（用于数占用：装配只数**该主体**在跑的）。
fn seed_other_queue(store: &mut SqliteStore, key: &str, state: &str, lease_owner: &str) {
    with_uow(store, |uow| {
        uow.conn
            .execute(
                "INSERT INTO work_queue
                     (company_id, queue_key, state, wanted_generation, claimed_generation,
                      lease_owner, lease_token)
                 VALUES (?1, ?2, ?3, 1, 1, ?4, 1)",
                params![COMPANY, key, state, lease_owner],
            )
            .expect("插入另一条队列行");
    });
}

fn seed_grant(store: &mut SqliteStore, project: Option<&str>, revision: i64) {
    seed_grant_for(store, AGENT, project, revision);
}

fn seed_grant_for(store: &mut SqliteStore, principal: &str, project: Option<&str>, revision: i64) {
    with_uow(store, |uow| {
        uow.conn
            .execute(
                "INSERT INTO grants (principal_id, company_id, project_id, permission, revision, active)
                 VALUES (?1, ?2, ?3, 'Dispatch', ?4, 1)",
                params![principal, COMPANY, project, revision],
            )
            .expect("插入授权");
    });
}

/// 一条项目成员资格。`active` 是成员资格的现状（撤销后仍留行，靠它区分）。
fn seed_member(store: &mut SqliteStore, project: &str, principal: &str, active: i64) {
    with_uow(store, |uow| {
        uow.conn
            .execute(
                "INSERT INTO project_members
                     (company_id, project_id, principal_id, kind, revision, active, updated_at_ms)
                 VALUES (?1, ?2, ?3, 'agent', 1, ?4, 1_000)",
                params![COMPANY, project, principal, active],
            )
            .expect("插入项目成员");
    });
}

fn seed_revocation(store: &mut SqliteStore, revision: i64, principal: Option<&str>) {
    with_uow(store, |uow| {
        uow.conn
            .execute(
                "INSERT INTO authorization_revocations
                     (company_id, revision, principal_id, revoked_at_ms, reason)
                 VALUES (?1, ?2, ?3, 1_000, '撤权')",
                params![COMPANY, revision, principal],
            )
            .expect("插入撤权");
    });
}

fn seed_limit(
    store: &mut SqliteStore,
    scope_kind: &str,
    scope_id: &str,
    dimension: &str,
    limit: i64,
) {
    with_uow(store, |uow| {
        uow.conn
            .execute(
                "INSERT INTO budget_limits
                     (company_id, scope_kind, scope_id, dimension, currency, limit_value, version)
                 VALUES (?1, ?2, ?3, ?4, '', ?5, 1)",
                params![COMPANY, scope_kind, scope_id, dimension, limit],
            )
            .expect("插入预算上限");
    });
}

fn seed_reservation(store: &mut SqliteStore, id: &str, confirmed: i64, reserved: i64) {
    with_uow(store, |uow| {
        uow.conn
            .execute(
                "INSERT INTO reservations
                     (reservation_id, company_id, project_id, dimension, currency,
                      reserved_value, confirmed_value, risk_value, state, created_at_ms, updated_at_ms)
                 VALUES (?1, ?2, ?3, 'calls', '', ?4, ?5, 0, ?6, 1, 1)",
                params![
                    id,
                    COMPANY,
                    PROJECT,
                    reserved,
                    confirmed,
                    if reserved > 0 { "active" } else { "consumed" }
                ],
            )
            .expect("插入预留");
    });
}

fn seed_package_state(store: &mut SqliteStore, blockers: &[&str]) {
    with_uow(store, |uow| {
        let text = blockers.join("\u{1f}");
        uow.conn
            .execute(
                "INSERT INTO work_package_states
                     (company_id, issue_uid, revision_id, required, accepted_revision, running, blockers)
                 VALUES (?1, ?2, ?3, 1, NULL, 0, ?4)",
                params![COMPANY, ISSUE, REVISION, text],
            )
            .expect("插入工作包推进状态");
    });
}

/// 写一代组织代次（需要一条真实缺口：`030` 的复合外键就是为此）。
fn seed_generation(store: &mut SqliteStore, generation: i64) {
    use crate::store::gaps::{GapKey, GapState, NewGap, SubjectKind};
    with_uow(store, |uow| {
        let key = GapKey {
            company_id: COMPANY.to_string(),
            subject_kind: SubjectKind::WorkPackage,
            subject_id: ISSUE.to_string(),
            rule_revision: format!("rules-r{generation}"),
            trigger_source: "evidence-change".to_string(),
            window_key: format!("win-{generation}"),
        };
        uow.open_or_touch_gap(
            &NewGap {
                key: key.clone(),
                state: GapState::NeedsEvidence,
                first_seen_revision: 1,
                last_seen_revision: 1,
            },
            1_000,
        )
        .expect("开缺口");
        uow.conn
            .execute(
                "INSERT INTO organization_generations
                     (company_id, project_id, generation, previous_generation,
                      gap_subject_kind, gap_subject_id, gap_rule_revision,
                      gap_trigger_source, gap_window_key, evidence_revision,
                      delta_kind, delta_digest, delta_note, candidates, exclusions,
                      authorization_recheck, budget_recheck, created_at_ms)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, 'evidence-change', ?8,
                         1, 'transfer', ?9, '移交', '[]', '[]', 'ok', 'ok', 1)",
                params![
                    COMPANY,
                    PROJECT,
                    generation,
                    generation - 1,
                    SubjectKind::WorkPackage.as_str(),
                    ISSUE,
                    format!("rules-r{generation}"),
                    format!("win-{generation}"),
                    "0".repeat(64)
                ],
            )
            .expect("插入代次行");
    });
}

/// 一条工作包修订行。`acceptances.work_package_revision` 存的就是它的主键，
/// 也是「包 → 验收」唯一可靠的关联（成果表没有指向工作包的列）。
/// `spec_revision` 由修订号派生：同一工作包的不同修订必须有不同规格修订（表上的唯一键）。
fn seed_package_revision(store: &mut SqliteStore, revision_id: &str) {
    with_uow(store, |uow| {
        uow.conn
            .execute(
                "INSERT INTO work_package_revisions
                     (revision_id, company_id, issue_uid, spec_revision, acceptance_revision, created_at)
                 VALUES (?1, ?2, ?3, ?4, ?5, '2026-01-01')",
                params![
                    revision_id,
                    COMPANY,
                    ISSUE,
                    format!("spec-of-{revision_id}"),
                    format!("acceptance-of-{revision_id}")
                ],
            )
            .expect("插入工作包修订");
    });
}

/// 成果修订行：独立性判据要读它的 `produced_by`（谁产出的）。
fn seed_artifact_revision(store: &mut SqliteStore, revision_id: &str, produced_by: &str) {
    with_uow(store, |uow| {
        uow.conn
            .execute(
                "INSERT INTO artifact_revisions
                     (revision_id, company_id, artifact_id, storage_kind, storage_ref,
                      digest, size_bytes, mime, produced_by, created_at_ms)
                 VALUES (?1, ?2, 'artifact-1', 'cas', ?3, ?4, 1, 'text/plain', ?5, 1)",
                params![
                    revision_id,
                    COMPANY,
                    format!("cas/{revision_id}"),
                    "0".repeat(64),
                    produced_by
                ],
            )
            .expect("插入成果修订");
    });
}

/// 一条验收记录。`superseded_by` 有值即「已被后来的接受取代」，不再是当前验收。
fn seed_acceptance(
    store: &mut SqliteStore,
    acceptance_id: &str,
    package_revision: &str,
    artifact_revision: &str,
    actor: &str,
    accepted_at_ms: i64,
    superseded_by: Option<&str>,
) {
    with_uow(store, |uow| {
        uow.conn
            .execute(
                "INSERT INTO acceptances
                     (acceptance_id, company_id, artifact_id, work_package_revision, input_baseline,
                      artifact_revision, verification_rules, target_environment, decision, actor_id,
                      reason, evidence_refs, accepted_at_ms, superseded_by)
                 VALUES (?1, ?2, 'artifact-1', ?3, 'base-1', ?4, 'rules-1', 'env-1',
                         'accepted', ?5, '', '[]', ?6, ?7)",
                params![
                    acceptance_id,
                    COMPANY,
                    package_revision,
                    artifact_revision,
                    actor,
                    accepted_at_ms,
                    superseded_by
                ],
            )
            .expect("插入验收记录");
    });
}

/// 一条调用记录：能力事实据此认定「现任在哪个执行环境里跑」。
fn seed_invocation(store: &mut SqliteStore, invocation_id: &str, created_at_ms: i64) {
    with_uow(store, |uow| {
        uow.conn
            .execute(
                "INSERT INTO invocations
                     (invocation_id, company_id, run_id, work_package_revision, attempt_id,
                      binding_id, fencing_token, adapter_id, adapter_version,
                      params_canonical, params_digest, state, created_at_ms)
                 VALUES (?1, ?2, 'run-1', ?3, 'attempt-1', 'binding-1', 1, ?4, ?5,
                         '{}', 'digest-1', 'Completed', ?6)",
                params![
                    invocation_id,
                    COMPANY,
                    REVISION,
                    ADAPTER,
                    ADAPTER_VERSION,
                    created_at_ms
                ],
            )
            .expect("插入调用记录");
    });
}

/// 一条交接快照：`level` 就是「本包要求几级」的唯一库内依据。
fn seed_handoff_snapshot(store: &mut SqliteStore, level: &str, seq: i64, registered_at_ms: i64) {
    with_uow(store, |uow| {
        uow.conn
            .execute(
                "INSERT INTO handoff_snapshots
                     (company_id, snapshot_key, project_id, issue_id, work_package_revision,
                      source_attempt_id, level, source, completeness, missing_json,
                      integrity_json, input_revision, scene_revision, snapshot_seq,
                      payload_digest, captured_at, registered_at_ms)
                 VALUES (?1, ?2, ?3, ?4, ?5, 'attempt-1', ?6, 'agent_submitted', 'complete',
                         '[]', '[]', 'input-1', 'scene-1', ?7, NULL, '2026-01-01', ?8)",
                params![
                    COMPANY,
                    format!("snap-{seq}"),
                    PROJECT,
                    ISSUE,
                    REVISION,
                    level,
                    seq,
                    registered_at_ms
                ],
            )
            .expect("插入交接快照");
    });
}

/// 一条能力声明。`expires_at_ms` 为 `None` 表示不设过期。
fn seed_declaration(
    store: &mut SqliteStore,
    slot: &str,
    level: &str,
    observed_at_ms: i64,
    expires_at_ms: Option<i64>,
) {
    with_uow(store, |uow| {
        uow.conn
            .execute(
                "INSERT INTO adapter_capabilities
                     (adapter_id, adapter_version, capability, level, evidence_level, source,
                      reason, observed_at_ms, expires_at_ms)
                 VALUES (?1, ?2, ?3, ?4, 'probe_verified', 'platform_probe', NULL, ?5, ?6)",
                params![
                    ADAPTER,
                    ADAPTER_VERSION,
                    slot,
                    level,
                    observed_at_ms,
                    expires_at_ms
                ],
            )
            .expect("插入能力声明");
    });
}

fn request<'a>(budget: BudgetProbe<'a>) -> CoordinationFactsRequest<'a> {
    CoordinationFactsRequest {
        company_id: COMPANY,
        package: WorkPackageRef::new(ISSUE, REVISION),
        trigger: TriggerReason::EvidenceChange,
        evidence_revision: Fact::Known(7),
        last_assessed_revision: Fact::Known(5),
        impact: vec![WorkPackageRef::new(ISSUE, REVISION)],
        budget,
        now_ms: NOW_MS,
    }
}

fn calls_budget(scope_id: &str) -> BudgetProbe<'_> {
    BudgetProbe {
        scope_kind: BudgetScopeKind::Project,
        scope_id,
        dimension: Dimension::Calls,
        currency: "",
    }
}

fn assemble(
    store: &mut SqliteStore,
    request: &CoordinationFactsRequest<'_>,
) -> Result<CoordinationSnapshot, CoordinationFactsError> {
    CoordinationFactsPort::new(store.read_connection()).assemble(request)
}

/// 一条「什么都有」的包：项目、现任、在跑认领、派工授权、预算与并发上限、无 blocker，
/// 一条**由别人**验收的成果（独立性可判），以及一条 L3 交接快照 + 两项 supported 声明
/// （能力可判）。
fn seed_complete(store: &mut SqliteStore) {
    seed_package(store, Some(PROJECT), Some(AGENT));
    seed_queue(store, "running", Some(AGENT), 3);
    seed_grant(store, Some(PROJECT), 2);
    seed_limit(store, "project", PROJECT, "calls", 10);
    seed_limit(store, "agent", AGENT, "concurrency", 4);
    seed_package_state(store, &[]);
    seed_package_revision(store, REVISION);
    seed_artifact_revision(store, "art-rev-1", AGENT);
    // 成果由 AGENT 产出、由 agent-beta 验收：不是自产自验。
    seed_acceptance(
        store,
        "acc-1",
        REVISION,
        "art-rev-1",
        "agent-beta",
        1_000,
        None,
    );
    // 能力：执行环境 + 交接等级 + 两个 L3 要求的槽都声明 supported 且未过期。
    seed_invocation(store, "inv-1", 800);
    seed_handoff_snapshot(store, "L3", 1, 900);
    seed_declaration(store, "recovery", "supported", 950, None);
    seed_declaration(store, "reliable_observation", "supported", 980, None);
}

// -----------------------------------------------------------------------
// 有行的一侧
// -----------------------------------------------------------------------

#[test]
fn known_rows_produce_known_facts() {
    let mut store = SqliteStore::in_memory(&config()).expect("内存库");
    seed_complete(&mut store);

    let snapshot = assemble(&mut store, &request(calls_budget(PROJECT))).expect("装配应成功");

    assert_eq!(snapshot.project_id.as_str(), PROJECT);
    assert_eq!(
        snapshot.work_group_id.as_str(),
        PROJECT,
        "工作组在本库里就是 project_id（D7）"
    );
    let claim = snapshot
        .incumbent
        .claim
        .known()
        .expect("有在跑队列行，认领应为已知");
    assert_eq!(claim.claimant.as_str(), AGENT);
    assert!(claim.active, "running + lease_owner 才算活跃认领");
    assert_eq!(
        claim.claim_id.as_str(),
        format!("issue:{ISSUE}#3"),
        "认领身份 = 队列键 + 租约令牌"
    );
    assert_eq!(
        claim.claimed_generation, 1,
        "包侧代次来自 work_package_tiers"
    );
    assert_eq!(
        snapshot.incumbent.authorization.known(),
        Some(&crate::domain::coordination::AuthorizationStanding::Granted { revision: 2 })
    );
    assert_eq!(
        snapshot.incumbent.budget.known(),
        Some(&BudgetStanding::Sufficient)
    );
    assert_eq!(
        snapshot.incumbent.capacity.known(),
        Some(&CapacityStanding::Available)
    );
    assert_eq!(
        snapshot.incumbent.independence.known(),
        Some(&crate::domain::coordination::IndependenceStanding::Independent),
        "别人验收的成果：不是自产自验"
    );
    // 能力：L3 要求两个槽，两个都 supported 且未过期；观测时刻取最旧一份依据
    // （交接快照登记于 900，早于两条声明）。
    assert_eq!(
        snapshot.incumbent.capability.known(),
        Some(&Capability::Sufficient {
            adapter: DomainId::new(ADAPTER),
            observed_at_ms: 900,
        }),
        "判定依据里最旧的一份是交接快照（900）"
    );
    assert_eq!(
        snapshot.generation,
        Fact::Known(1),
        "没有组级行 → 初始代次 1"
    );

    // 端到端：七项事实都有行，缺项必须为空 —— 这条断言多一项少一项都会红，
    // 它钉的是「装配还差什么」，不是装饰。
    let assessment = TaskAssessment::assess(&snapshot);
    assert!(
        assessment.missing_facts().is_empty(),
        "七项都有依据，不该再有缺项：{:?}",
        assessment.missing_facts()
    );
    assert_eq!(
        assessment.branch_str(),
        "local-revalidate",
        "证据修订 7 与上次基线 5 不同 → 局部重验"
    );
}

#[test]
fn blockers_are_carried_verbatim_not_rewritten() {
    let mut store = SqliteStore::in_memory(&config()).expect("内存库");
    seed_complete(&mut store);
    // 覆盖成一条真实 blocker（`apply_verification_failure` 写的就是这种文本）。
    with_uow(&mut store, |uow| {
        uow.conn
            .execute(
                "UPDATE work_package_states SET blockers = ?1 WHERE issue_uid = ?2",
                params!["验证失败：冒烟未过", ISSUE],
            )
            .expect("写入 blocker");
    });

    let snapshot = assemble(&mut store, &request(calls_budget(PROJECT))).expect("装配应成功");
    match snapshot.incumbent.dependency.known() {
        Some(crate::domain::coordination::DependencyStanding::Blocked { blocker }) => {
            assert_eq!(blocker, "验证失败：冒烟未过", "blocker 文本必须原样带出");
            assert!(
                !blocker.contains("依赖未完成"),
                "不得把「被什么挡着」改写成「依赖未完成」"
            );
        }
        other => panic!("应为阻塞，实际 {other:?}"),
    }
}

#[test]
fn capacity_saturates_at_the_limit_including_own_running_row() {
    let mut store = SqliteStore::in_memory(&config()).expect("内存库");
    seed_complete(&mut store);
    // 上限 4、自己那条在跑占 1 → 未饱和。
    let snapshot = assemble(&mut store, &request(calls_budget(PROJECT))).expect("装配应成功");
    assert_eq!(
        snapshot.incumbent.capacity.known(),
        Some(&CapacityStanding::Available)
    );

    // 再补 3 条同主体的在跑队列行 → 4 >= 4 → 饱和。
    seed_other_queue(&mut store, "issue:other-1", "running", AGENT);
    seed_other_queue(&mut store, "issue:other-2", "running", AGENT);
    seed_other_queue(&mut store, "issue:other-3", "running", AGENT);
    // 别人的在跑行不计入本主体占用。
    seed_other_queue(&mut store, "issue:other-4", "running", "agent-beta");

    let snapshot = assemble(&mut store, &request(calls_budget(PROJECT))).expect("装配应成功");
    assert_eq!(
        snapshot.incumbent.capacity.known(),
        Some(&CapacityStanding::Saturated)
    );
}

#[test]
fn budget_exhausts_when_usage_reaches_the_limit() {
    let mut store = SqliteStore::in_memory(&config()).expect("内存库");
    seed_complete(&mut store);
    seed_reservation(&mut store, "res-1", 4, 0);
    let snapshot = assemble(&mut store, &request(calls_budget(PROJECT))).expect("装配应成功");
    assert_eq!(
        snapshot.incumbent.budget.known(),
        Some(&BudgetStanding::Sufficient),
        "10 - 4 = 6 还剩"
    );

    // 已确认 4 + 有效预留 6 = 10 → 用尽。预留也占额度：只看 C 会把待跑的量当成余量。
    seed_reservation(&mut store, "res-2", 0, 6);
    let snapshot = assemble(&mut store, &request(calls_budget(PROJECT))).expect("装配应成功");
    assert_eq!(
        snapshot.incumbent.budget.known(),
        Some(&BudgetStanding::Exhausted)
    );
}

#[test]
fn generation_reads_the_latest_row() {
    let mut store = SqliteStore::in_memory(&config()).expect("内存库");
    seed_complete(&mut store);
    seed_generation(&mut store, 2);
    seed_generation(&mut store, 3);

    let snapshot = assemble(&mut store, &request(calls_budget(PROJECT))).expect("装配应成功");
    assert_eq!(snapshot.generation, Fact::Known(3));
}

// -----------------------------------------------------------------------
// 缺行的一侧
// -----------------------------------------------------------------------

#[test]
fn missing_rows_are_reported_and_never_filled_with_defaults() {
    let mut store = SqliteStore::in_memory(&config()).expect("内存库");
    // 只有工作包本身：没有队列行、授权、上限、推进状态。
    seed_package(&mut store, Some(PROJECT), Some(AGENT));

    let snapshot = assemble(&mut store, &request(calls_budget(PROJECT))).expect("装配应成功");
    assert_eq!(
        snapshot.incumbent.claim,
        Fact::Missing,
        "没派发过 = 没有认领记录"
    );
    assert_eq!(
        snapshot.incumbent.authorization,
        Fact::Missing,
        "一条派工授权都没有 = 记录缺失，不是「无权限」"
    );
    assert_eq!(snapshot.incumbent.budget, Fact::Missing, "没配上限 ≠ 不限");
    assert_eq!(
        snapshot.incumbent.capacity,
        Fact::Missing,
        "没配并发上限 ≠ 随便跑"
    );
    assert_eq!(
        snapshot.incumbent.dependency,
        Fact::Missing,
        "没有推进状态行 ≠ 无依赖"
    );
    assert_eq!(
        snapshot.incumbent.independence,
        Fact::Missing,
        "一条验收都没有 = 没有可比对的验收主体，不是「独立」"
    );
    assert_eq!(
        snapshot.incumbent.capability,
        Fact::Missing,
        "一次调用都没有 = 不知道现任在哪个执行环境里跑"
    );

    // 端到端：缺的七项都要出现在待决结论里，一项都不许被默认值吃掉。
    let assessment = TaskAssessment::assess(&snapshot);
    assert_eq!(assessment.next, NextAction::Pending);
    let fields: Vec<&str> = assessment
        .missing_facts()
        .iter()
        .map(|item| item.field)
        .collect();
    for expected in [
        "claim",
        "capability",
        "authorization",
        "budget",
        "capacity",
        "dependency",
        "independence",
    ] {
        assert!(
            fields.contains(&expected),
            "待决必须指名缺 {expected}，实际 {fields:?}"
        );
    }
}

#[test]
fn released_claim_is_not_a_missing_claim() {
    let mut store = SqliteStore::in_memory(&config()).expect("内存库");
    seed_complete(&mut store);
    with_uow(&mut store, |uow| {
        uow.conn
            .execute(
                "UPDATE work_queue SET state = 'idle' WHERE queue_key = ?1",
                params![format!("issue:{ISSUE}")],
            )
            .expect("释放认领");
    });

    let snapshot = assemble(&mut store, &request(calls_budget(PROJECT))).expect("装配应成功");
    let claim = snapshot.incumbent.claim.known().expect("记录在，仍应可读");
    assert!(!claim.active, "已释放：active 为假但记录仍在");
    assert_eq!(claim.claimant.as_str(), AGENT, "释放不抹掉承担者");
    // 与 `missing_rows_are_reported_and_never_filled_with_defaults` 对照读：
    // 那边没有队列行 → `Missing`（待决）；这边有行且已释放 → `Known{active:false}`（请求移交）。
    // 分支断言要等 4.1b：能力的所需项没有库内登记处、独立性还缺关联口径，
    // 这两项现在固定 `Unknown`，任何快照都只会得到 `Pending`。
}

#[test]
fn queue_row_without_any_owner_is_unknown_not_missing() {
    let mut store = SqliteStore::in_memory(&config()).expect("内存库");
    seed_package(&mut store, Some(PROJECT), None);
    seed_queue(&mut store, "running", None, 1);

    let snapshot = assemble(&mut store, &request(calls_budget(PROJECT))).expect("装配应成功");
    assert_eq!(
        snapshot.incumbent.claim,
        Fact::Unknown,
        "队列行在但认不出承担者 = 判不了，不是「没有认领」"
    );
    assert_eq!(
        snapshot.incumbent.authorization,
        Fact::Unknown,
        "没有主体就无法投影授权事实"
    );
}

#[test]
fn project_without_owner_still_assembles_the_package() {
    let mut store = SqliteStore::in_memory(&config()).expect("内存库");
    seed_package(&mut store, Some(PROJECT), None);

    let snapshot = assemble(&mut store, &request(calls_budget(PROJECT))).expect("装配应成功");
    assert_eq!(snapshot.project_id.as_str(), PROJECT);
    assert_eq!(snapshot.incumbent.claim, Fact::Missing);
}

// -----------------------------------------------------------------------
// 授权口径
// -----------------------------------------------------------------------

#[test]
fn revocation_watermark_at_or_after_the_grant_revokes_it() {
    let mut store = SqliteStore::in_memory(&config()).expect("内存库");
    seed_complete(&mut store);
    // 撤权修订早于授权修订 → 不影响（不能把后来的授权也算成被撤）。
    seed_revocation(&mut store, 1, None);
    let snapshot = assemble(&mut store, &request(calls_budget(PROJECT))).expect("装配应成功");
    assert_eq!(
        snapshot.incumbent.authorization.known(),
        Some(&crate::domain::coordination::AuthorizationStanding::Granted { revision: 2 })
    );

    // 撤权修订等于授权修订 → 已撤。`authorization_revocations` 是水位，不是逐条撤销记录。
    seed_revocation(&mut store, 2, Some(AGENT));
    let snapshot = assemble(&mut store, &request(calls_budget(PROJECT))).expect("装配应成功");
    assert_eq!(
        snapshot.incumbent.authorization.known(),
        Some(&crate::domain::coordination::AuthorizationStanding::Revoked { revision: 2 })
    );
    // 分支断言（「请求调整：授权」）同样要等 4.1b，理由见上一条用例。
}

#[test]
fn grant_scoped_to_another_project_is_out_of_scope() {
    let mut store = SqliteStore::in_memory(&config()).expect("内存库");
    seed_package(&mut store, Some(PROJECT), Some(AGENT));
    seed_queue(&mut store, "running", Some(AGENT), 1);
    seed_grant(&mut store, Some("project-beta"), 3);

    let snapshot = assemble(&mut store, &request(calls_budget(PROJECT))).expect("装配应成功");
    assert_eq!(
        snapshot.incumbent.authorization.known(),
        Some(
            &crate::domain::coordination::AuthorizationStanding::OutOfScope {
                required: PROJECT.to_string()
            }
        ),
        "有授权但都不覆盖本项目：范围不覆盖，不是「没有授权」"
    );
}

// -----------------------------------------------------------------------
// 独立性口径（4.1b）
// -----------------------------------------------------------------------

/// 现任既是产出者又是验收批准者 —— 唯一被认作冲突的形态。
#[test]
fn self_approval_on_this_package_is_a_conflict() {
    let mut store = SqliteStore::in_memory(&config()).expect("内存库");
    seed_package(&mut store, Some(PROJECT), Some(AGENT));
    seed_package_revision(&mut store, REVISION);
    seed_artifact_revision(&mut store, "art-rev-1", AGENT);
    seed_acceptance(
        &mut store,
        "acc-1",
        REVISION,
        "art-rev-1",
        AGENT,
        1_000,
        None,
    );

    let snapshot = assemble(&mut store, &request(calls_budget(PROJECT))).expect("装配应成功");
    let conflict = match snapshot.incumbent.independence.known() {
        Some(crate::domain::coordination::IndependenceStanding::Conflict { reason }) => {
            reason.clone()
        }
        other => panic!("自产自验应为冲突，实际 {other:?}"),
    };
    assert!(
        conflict.contains("自产自验") && conflict.contains(AGENT),
        "冲突理由要说清是谁、在哪一版上自产自验：{conflict}"
    );
    // 分支断言（「请求调整：独立性」）仍要等能力落地：能力固定 `Unknown`，
    // `resolve` 会把任何快照先判成待决——理由见 design D18。
}

/// 现任评审**同伴**的成果不是冲突：评审是可以委派给执行者的复核角色。
#[test]
fn review_by_the_incumbent_of_a_peers_work_is_not_a_conflict() {
    let mut store = SqliteStore::in_memory(&config()).expect("内存库");
    seed_package(&mut store, Some(PROJECT), Some(AGENT));
    seed_package_revision(&mut store, REVISION);
    seed_artifact_revision(&mut store, "art-rev-1", "agent-beta");
    seed_acceptance(
        &mut store,
        "acc-1",
        REVISION,
        "art-rev-1",
        AGENT,
        1_000,
        None,
    );

    let snapshot = assemble(&mut store, &request(calls_budget(PROJECT))).expect("装配应成功");
    assert_eq!(
        snapshot.incumbent.independence.known(),
        Some(&crate::domain::coordination::IndependenceStanding::Independent),
        "产出者不是现任：这是复核，不是自批"
    );
}

/// 只看当前验收：被取代的旧记录不再作数。
#[test]
fn superseded_self_approval_does_not_count() {
    let mut store = SqliteStore::in_memory(&config()).expect("内存库");
    seed_package(&mut store, Some(PROJECT), Some(AGENT));
    seed_package_revision(&mut store, REVISION);
    seed_artifact_revision(&mut store, "art-rev-1", AGENT);
    seed_acceptance(
        &mut store,
        "acc-1",
        REVISION,
        "art-rev-1",
        AGENT,
        1_000,
        Some("acc-2"),
    );
    seed_acceptance(
        &mut store,
        "acc-2",
        REVISION,
        "art-rev-1",
        "agent-beta",
        2_000,
        None,
    );

    let snapshot = assemble(&mut store, &request(calls_budget(PROJECT))).expect("装配应成功");
    assert_eq!(
        snapshot.incumbent.independence.known(),
        Some(&crate::domain::coordination::IndependenceStanding::Independent),
        "旧的自己批自己已被取代：当前验收是别人做的"
    );
}

/// 范围取本包**全部修订**：只看当前修订等于「换个修订号就洗白」。
#[test]
fn self_approval_on_an_older_revision_of_the_same_package_still_counts() {
    let mut store = SqliteStore::in_memory(&config()).expect("内存库");
    seed_package(&mut store, Some(PROJECT), Some(AGENT));
    seed_package_revision(&mut store, "issue-1-r0");
    seed_package_revision(&mut store, REVISION);
    seed_artifact_revision(&mut store, "art-rev-0", AGENT);
    seed_artifact_revision(&mut store, "art-rev-1", AGENT);
    seed_acceptance(
        &mut store,
        "acc-old",
        "issue-1-r0",
        "art-rev-0",
        AGENT,
        1_000,
        None,
    );
    seed_acceptance(
        &mut store,
        "acc-new",
        REVISION,
        "art-rev-1",
        "agent-beta",
        2_000,
        None,
    );

    let snapshot = assemble(&mut store, &request(calls_budget(PROJECT))).expect("装配应成功");
    assert!(
        matches!(
            snapshot.incumbent.independence.known(),
            Some(crate::domain::coordination::IndependenceStanding::Conflict { .. })
        ),
        "上一版的自产自验仍算冲突，实际 {:?}",
        snapshot.incumbent.independence
    );
}

/// 有工作包修订但一条验收都没有：判不了（不是「独立」）。
#[test]
fn package_without_any_acceptance_leaves_independence_unjudged() {
    let mut store = SqliteStore::in_memory(&config()).expect("内存库");
    seed_package(&mut store, Some(PROJECT), Some(AGENT));
    seed_package_revision(&mut store, REVISION);

    let snapshot = assemble(&mut store, &request(calls_budget(PROJECT))).expect("装配应成功");
    assert_eq!(
        snapshot.incumbent.independence,
        Fact::Missing,
        "首次验收之前，验收集合是空的 —— 缺行不许降级成「独立」"
    );
}

/// 批准者点得到、产出者点不到：判不了（不是「独立」）。
#[test]
fn dangling_artifact_revision_is_unknown_not_independent() {
    let mut store = SqliteStore::in_memory(&config()).expect("内存库");
    seed_package(&mut store, Some(PROJECT), Some(AGENT));
    seed_package_revision(&mut store, REVISION);
    // 不插 `artifact_revisions` 行：验收指向一个不存在的成果修订。
    seed_acceptance(
        &mut store,
        "acc-1",
        REVISION,
        "art-missing",
        AGENT,
        1_000,
        None,
    );

    let snapshot = assemble(&mut store, &request(calls_budget(PROJECT))).expect("装配应成功");
    assert_eq!(
        snapshot.incumbent.independence,
        Fact::Unknown,
        "产出者读不到时无法回答「是不是自己批自己」"
    );
}

// -----------------------------------------------------------------------
// 能力口径（4.1c）
// -----------------------------------------------------------------------

/// 三项都齐：执行环境、交接等级、逐槽声明 → 结论 + 最旧依据的观测时刻。
#[test]
fn capability_sufficient_anchors_on_the_oldest_basis() {
    let mut store = SqliteStore::in_memory(&config()).expect("内存库");
    seed_package(&mut store, Some(PROJECT), Some(AGENT));
    seed_invocation(&mut store, "inv-1", 800);
    seed_handoff_snapshot(&mut store, "L3", 1, 900);
    seed_declaration(&mut store, "recovery", "supported", 950, None);
    seed_declaration(&mut store, "reliable_observation", "supported", 980, None);

    let snapshot = assemble(&mut store, &request(calls_budget(PROJECT))).expect("装配应成功");
    assert_eq!(
        snapshot.incumbent.capability.known(),
        Some(&Capability::Sufficient {
            adapter: DomainId::new(ADAPTER),
            observed_at_ms: 900,
        }),
        "最旧一份依据是交接快照（900），不是最后一条声明（980）"
    );
}

/// 过期先于等级：声明写 supported 但已过期，结论必须是「过期」。
/// 与 `capability_dispatch::filter_reasons` 同序——两处结论不一致才是真缺陷。
#[test]
fn capability_expired_beats_a_supported_level() {
    let mut store = SqliteStore::in_memory(&config()).expect("内存库");
    seed_package(&mut store, Some(PROJECT), Some(AGENT));
    seed_invocation(&mut store, "inv-1", 800);
    seed_handoff_snapshot(&mut store, "L3", 1, 900);
    // `expires_at_ms == now_ms` 即过期（判据是 `<=`，不是 `<`）。
    seed_declaration(&mut store, "recovery", "supported", 900, Some(NOW_MS));
    seed_declaration(&mut store, "reliable_observation", "supported", 900, None);

    let snapshot = assemble(&mut store, &request(calls_budget(PROJECT))).expect("装配应成功");
    assert_eq!(
        snapshot.incumbent.capability.known(),
        Some(&Capability::Expired {
            adapter: DomainId::new(ADAPTER),
            slot: "recovery".to_string(),
        }),
        "过期的那一槽要被指名"
    );
}

/// 明确声明不支持 → `Insufficient`，并指名是哪个槽。
#[test]
fn capability_insufficient_names_the_slot() {
    let mut store = SqliteStore::in_memory(&config()).expect("内存库");
    seed_package(&mut store, Some(PROJECT), Some(AGENT));
    seed_invocation(&mut store, "inv-1", 800);
    seed_handoff_snapshot(&mut store, "L3", 1, 900);
    seed_declaration(&mut store, "recovery", "unsupported", 900, None);
    seed_declaration(&mut store, "reliable_observation", "supported", 900, None);

    let snapshot = assemble(&mut store, &request(calls_budget(PROJECT))).expect("装配应成功");
    assert_eq!(
        snapshot.incumbent.capability.known(),
        Some(&Capability::Insufficient {
            adapter: DomainId::new(ADAPTER),
            missing_capability: "recovery".to_string(),
        })
    );
}

/// 该槽根本没有声明 → 判不了（`Unknown`）。与 `filter_reasons` 一致：
/// 缺槽既不能算「支持」，也不能算「不支持」。
#[test]
fn capability_without_a_declared_slot_is_unknown() {
    let mut store = SqliteStore::in_memory(&config()).expect("内存库");
    seed_package(&mut store, Some(PROJECT), Some(AGENT));
    seed_invocation(&mut store, "inv-1", 800);
    seed_handoff_snapshot(&mut store, "L3", 1, 900);
    // 只声明了 L3 要求的两槽之一。
    seed_declaration(&mut store, "reliable_observation", "supported", 900, None);

    let snapshot = assemble(&mut store, &request(calls_budget(PROJECT))).expect("装配应成功");
    assert_eq!(snapshot.incumbent.capability, Fact::Unknown);
}

/// 有调用记录、有声明，但没有交接快照 → `Missing`。
/// 现任不是任何一次交接的接续者，它的准入要求由派工方决定、库里没有记录；
/// **不许按 L1 处理**（那会把「从未交接」写成「不需要保证」）。
#[test]
fn capability_requires_a_handoff_snapshot() {
    let mut store = SqliteStore::in_memory(&config()).expect("内存库");
    seed_package(&mut store, Some(PROJECT), Some(AGENT));
    seed_invocation(&mut store, "inv-1", 800);
    seed_declaration(&mut store, "recovery", "supported", 900, None);
    seed_declaration(&mut store, "reliable_observation", "supported", 900, None);

    let snapshot = assemble(&mut store, &request(calls_budget(PROJECT))).expect("装配应成功");
    assert_eq!(snapshot.incumbent.capability, Fact::Missing);
}

/// 有交接快照、有声明，但一次调用都没有 → `Missing`（不知道跑在哪个执行环境里）。
#[test]
fn capability_requires_an_execution_record() {
    let mut store = SqliteStore::in_memory(&config()).expect("内存库");
    seed_package(&mut store, Some(PROJECT), Some(AGENT));
    seed_handoff_snapshot(&mut store, "L3", 1, 900);
    seed_declaration(&mut store, "recovery", "supported", 900, None);
    seed_declaration(&mut store, "reliable_observation", "supported", 900, None);

    let snapshot = assemble(&mut store, &request(calls_budget(PROJECT))).expect("装配应成功");
    assert_eq!(snapshot.incumbent.capability, Fact::Missing);
}

/// 交接等级的值域由 schema 的 CHECK 守住，所以「解析失败」这条路从库里走不到：
/// 装配里的 `UnknownValue` 分支是给「将来表结构变了」留的防线，不是现在会发生的路径。
/// 这条用例把那个前提钉住——如果哪天 CHECK 被放宽，这里会先红。
#[test]
fn handoff_level_vocabulary_is_enforced_by_the_schema() {
    let mut store = SqliteStore::in_memory(&config()).expect("内存库");
    seed_package(&mut store, Some(PROJECT), Some(AGENT));

    let result = with_uow(&mut store, |uow| {
        uow.conn.execute(
            "INSERT INTO handoff_snapshots
                 (company_id, snapshot_key, project_id, issue_id, work_package_revision,
                  source_attempt_id, level, source, completeness, missing_json,
                  integrity_json, input_revision, scene_revision, snapshot_seq,
                  payload_digest, captured_at, registered_at_ms)
             VALUES (?1, 'snap-9', ?2, ?3, ?4, 'attempt-1', 'L9', 'agent_submitted',
                     'complete', '[]', '[]', 'input-1', 'scene-1', 9, NULL, '2026-01-01', 900)",
            params![COMPANY, PROJECT, ISSUE, REVISION],
        )
    });
    assert!(
        result.is_err(),
        "level 只能是 L1/L2/L3：表外取值必须被库拒绝，而不是留给读侧去猜"
    );
}

/// 要求的槽来自等级，不是写死的：L2 只要「可靠观察」，
/// 所以没声明 `session_recovery` 也不影响结论。
#[test]
fn required_slots_come_from_the_handoff_level() {
    let mut store = SqliteStore::in_memory(&config()).expect("内存库");
    seed_package(&mut store, Some(PROJECT), Some(AGENT));
    seed_invocation(&mut store, "inv-1", 800);
    seed_handoff_snapshot(&mut store, "L2", 1, 900);
    seed_declaration(&mut store, "reliable_observation", "supported", 900, None);

    let snapshot = assemble(&mut store, &request(calls_budget(PROJECT))).expect("装配应成功");
    assert_eq!(
        snapshot.incumbent.capability.known(),
        Some(&Capability::Sufficient {
            adapter: DomainId::new(ADAPTER),
            observed_at_ms: 900,
        }),
        "L2 不要求会话恢复：没声明它也不该判成不足"
    );
}

// -----------------------------------------------------------------------
// 错误一侧
// -----------------------------------------------------------------------

#[test]
fn unknown_package_is_an_error_not_an_empty_snapshot() {
    let mut store = SqliteStore::in_memory(&config()).expect("内存库");
    let err =
        assemble(&mut store, &request(calls_budget(PROJECT))).expect_err("工作包不存在应报错");
    assert_eq!(
        err,
        CoordinationFactsError::PackageNotFound {
            issue_uid: ISSUE.to_string()
        }
    );
    assert_eq!(err.as_code(), "BOD_PACKAGE_NOT_FOUND");
    assert_eq!(err.http_status(), 404, "找不到对象不是服务故障");
}

#[test]
fn package_without_project_is_an_error_not_a_guessed_group() {
    let mut store = SqliteStore::in_memory(&config()).expect("内存库");
    seed_package(&mut store, None, Some(AGENT));
    let err =
        assemble(&mut store, &request(calls_budget(PROJECT))).expect_err("没有项目归属应报错");
    assert_eq!(
        err,
        CoordinationFactsError::PackageWithoutProject {
            issue_uid: ISSUE.to_string()
        }
    );
    assert_eq!(err.as_code(), "BOD_PACKAGE_WITHOUT_PROJECT");
}

// -----------------------------------------------------------------------
// 规划候选（P9 4.5a）：枚举源与四类事实
// -----------------------------------------------------------------------

fn planning(
    store: &SqliteStore,
    issue: &str,
) -> Result<PlanningCandidates, CoordinationFactsError> {
    CoordinationFactsPort::new(store.read_connection()).planning_candidates(COMPANY, issue)
}

fn candidate_of<'a>(planning: &'a PlanningCandidates, principal: &str) -> &'a ReorgCandidate {
    planning
        .candidates
        .iter()
        .find(|candidate| candidate.principal_id == principal)
        .unwrap_or_else(|| panic!("候选 {principal} 应在列表里"))
}

#[test]
fn planning_candidates_are_active_project_members_in_id_order() {
    let mut store = SqliteStore::in_memory(&config()).expect("内存库");
    seed_package(&mut store, Some(PROJECT), None);
    seed_member(&mut store, PROJECT, "agent-beta", 1);
    seed_member(&mut store, PROJECT, "agent-alpha", 1);
    seed_member(&mut store, PROJECT, "agent-revoked", 0);
    seed_member(&mut store, "other-project", "agent-elsewhere", 1);

    let planning = planning(&store, ISSUE).expect("装配应成功");

    assert_eq!(planning.project_id, PROJECT);
    let ids: Vec<&str> = planning
        .candidates
        .iter()
        .map(|candidate| candidate.principal_id.as_str())
        .collect();
    assert_eq!(
        ids,
        vec!["agent-alpha", "agent-beta"],
        "只收本项目的活跃成员：撤销的与别的项目的不算，顺序按主体 id 固定"
    );
}

#[test]
fn candidate_capability_is_missing_even_when_the_package_has_invocations() {
    let mut store = SqliteStore::in_memory(&config()).expect("内存库");
    // 这个夹具里研判判得出能力：有调用记录（认出执行环境）、有 L3 快照、两项 supported 声明。
    seed_complete(&mut store);
    seed_member(&mut store, PROJECT, AGENT, 1);

    let planning = planning(&store, ISSUE).expect("装配应成功");

    assert_eq!(planning.candidates.len(), 1);
    assert_eq!(
        candidate_of(&planning, AGENT).capabilities,
        Fact::Missing,
        "研判能从 invocations 认出「本包的执行环境」，但那张表没有主体列：\
         候选的能力没有库内来源，不许拿「这个人在别的包上用过哪个适配器」顶上"
    );
}

#[test]
fn candidate_scopes_reuse_the_assessment_authorization_projection() {
    let mut store = SqliteStore::in_memory(&config()).expect("内存库");
    seed_package(&mut store, Some(PROJECT), None);
    for principal in [
        "agent-granted",
        "agent-scoped-elsewhere",
        "agent-revoked",
        "agent-nogrant",
    ] {
        seed_member(&mut store, PROJECT, principal, 1);
    }
    seed_grant_for(&mut store, "agent-granted", Some(PROJECT), 2);
    seed_grant_for(
        &mut store,
        "agent-scoped-elsewhere",
        Some("other-project"),
        1,
    );
    seed_grant_for(&mut store, "agent-revoked", Some(PROJECT), 4);
    seed_revocation(&mut store, 5, Some("agent-revoked"));

    let planning = planning(&store, ISSUE).expect("装配应成功");

    assert_eq!(
        candidate_of(&planning, "agent-granted").granted_scopes,
        Fact::Known(vec![PROJECT.to_string()]),
        "有覆盖本项目的派工授权：范围键就是项目键"
    );
    assert_eq!(
        candidate_of(&planning, "agent-scoped-elsewhere").granted_scopes,
        Fact::Known(Vec::new()),
        "授权越界是**明确不合格**，不是判不了"
    );
    assert_eq!(
        candidate_of(&planning, "agent-revoked").granted_scopes,
        Fact::Known(Vec::new()),
        "撤权同理：有记录，且结论是「不覆盖」"
    );
    assert_eq!(
        candidate_of(&planning, "agent-nogrant").granted_scopes,
        Fact::Missing,
        "一条授权记录都没有：研判口径里这是「依据缺失」，不能改写成「明确没权限」"
    );
}

#[test]
fn candidate_capacity_counts_that_principal_own_running_leases() {
    let mut store = SqliteStore::in_memory(&config()).expect("内存库");
    seed_package(&mut store, Some(PROJECT), None);
    seed_member(&mut store, PROJECT, "agent-busy", 1);
    seed_member(&mut store, PROJECT, "agent-free", 1);
    seed_limit(&mut store, "agent", "agent-busy", "concurrency", 1);
    seed_limit(&mut store, "agent", "agent-free", "concurrency", 1);
    seed_queue(&mut store, "running", Some("agent-busy"), 1);
    seed_other_queue(&mut store, "issue:other-1", "running", "agent-busy");

    let planning = planning(&store, ISSUE).expect("装配应成功");

    assert_eq!(
        candidate_of(&planning, "agent-busy").capacity_available,
        Fact::Known(false),
        "该主体在跑的队列行 2 条 ≥ 上限 1：饱和"
    );
    assert_eq!(
        candidate_of(&planning, "agent-free").capacity_available,
        Fact::Known(true)
    );
}

#[test]
fn candidate_independence_is_missing_before_any_acceptance() {
    let mut store = SqliteStore::in_memory(&config()).expect("内存库");
    seed_package(&mut store, Some(PROJECT), None);
    seed_member(&mut store, PROJECT, "agent-alpha", 1);

    let planning = planning(&store, ISSUE).expect("装配应成功");

    assert_eq!(
        candidate_of(&planning, "agent-alpha").independent,
        Fact::Missing,
        "一条当前验收都没有：没有可比对的对象，独立性判不了（与研判同一条纪律）"
    );
}

#[test]
fn candidate_independence_flags_self_verification_and_only_for_the_same_principal() {
    let mut store = SqliteStore::in_memory(&config()).expect("内存库");
    seed_package(&mut store, Some(PROJECT), None);
    seed_member(&mut store, PROJECT, "agent-alpha", 1);
    seed_member(&mut store, PROJECT, "agent-beta", 1);
    seed_package_revision(&mut store, REVISION);
    // 成果由 agent-alpha 产出，也由 agent-alpha 批准：自产自验。
    seed_artifact_revision(&mut store, "art-rev-1", "agent-alpha");
    seed_acceptance(
        &mut store,
        "acc-1",
        REVISION,
        "art-rev-1",
        "agent-alpha",
        1_000,
        None,
    );

    let planning = planning(&store, ISSUE).expect("装配应成功");

    assert_eq!(
        candidate_of(&planning, "agent-alpha").independent,
        Fact::Known(false),
        "自产自验是明确冲突"
    );
    assert_eq!(
        candidate_of(&planning, "agent-beta").independent,
        Fact::Known(true),
        "别人批的成果：对这个候选人不构成冲突"
    );
}

#[test]
fn planning_candidates_refuse_an_unknown_package() {
    let store = SqliteStore::in_memory(&config()).expect("内存库");
    let err = planning(&store, ISSUE).expect_err("没有这个包");
    assert_eq!(
        err,
        CoordinationFactsError::PackageNotFound {
            issue_uid: ISSUE.to_string()
        }
    );
}

// -----------------------------------------------------------------------
// 只读边界
// -----------------------------------------------------------------------

#[test]
fn assembly_writes_nothing() {
    let mut store = SqliteStore::in_memory(&config()).expect("内存库");
    seed_complete(&mut store);
    seed_member(&mut store, PROJECT, AGENT, 1);

    let count = |store: &SqliteStore, sql: &str| -> i64 {
        store
            .read_connection()
            .query_row(sql, [], |row| row.get(0))
            .expect("计数")
    };
    const TABLES: [&str; 8] = [
        "issues",
        "work_queue",
        "grants",
        "budget_limits",
        "work_package_states",
        "project_members",
        "audit_events",
        "coordination_runs",
    ];
    let before: Vec<i64> = TABLES
        .iter()
        .map(|table| count(&store, &format!("SELECT COUNT(*) FROM {table}")))
        .collect();

    for _ in 0..3 {
        assemble(&mut store, &request(calls_budget(PROJECT))).expect("装配应成功");
        planning(&store, ISSUE).expect("候选装配应成功");
    }

    let after: Vec<i64> = TABLES
        .iter()
        .map(|table| count(&store, &format!("SELECT COUNT(*) FROM {table}")))
        .collect();
    assert_eq!(
        before, after,
        "装配只读：任何一张表的行数都不许变（含审计）"
    );
}
