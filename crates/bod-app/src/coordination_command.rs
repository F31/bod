//! `bod coordination regroup` 的宿主侧实现：装配 → 研判 → 规划 → 提交。
//!
//! 四步里只有最后一步写库；前两步（装配、研判、规划）读的是宿主当前权威事实。
//! 命令的字符串字段由调用方给，宿主解析并拒绝；公司与主体由宿主装配时定，
//! 请求体里没有这两项（ADR-0011）。结论一律从同一事务里写下的**运行记录**回读，
//! 命令这边不再解释一遍。
use crate::collaboration_plan::{ReorgInput, ReorgOutcome, ReorgPlan};
use crate::coordination_run::{Branch, TriggerKind};
use crate::domain::coordination::{
    ActionWiring, Fact, NextAction, TaskAssessment, TriggerReason, WorkPackageRef,
};
use crate::store::coordination_facts::{BudgetProbe, CoordinationFactsRequest};
use crate::store::generations::{RegroupRequest as StoreRegroupRequest, RunContext, RunOutcome};
use crate::store::{SqliteStore, StoreError};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

/// 一次改组命令。字符串字段由调用方给，宿主负责解析与拒绝。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct RegroupCommand {
    pub package: String,
    pub revision: String,
    pub next_revision: String,
    pub evidence_revision: i64,
    /// `范围类:范围:维度[:币种]`。
    pub budget: String,
    /// 研判侧来源（十种之一）。
    pub trigger: String,
    /// 运行记录来源（五种之一）；与 `trigger` 是两个值域，不互相映射。
    pub run_trigger: String,
    /// `主体类:主体:规则修订:触发来源:窗口`。
    pub gap: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reinforcement_package: Option<String>,
    #[serde(default)]
    pub revoke_grants: Vec<String>,
    #[serde(default)]
    pub allow_release: bool,
    /// 在途 Run 数。缺省不是 0：库里没有这件事的单一权威口径，由调用方明确给。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub in_flight_runs: Option<usize>,
    /// 调用方声明规划时看到的组织代次；缺省用本次装配的快照。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub expected_generation: Option<u64>,
}

/// 解析后的命令。只在宿主侧存在，不进 HTTP 契约。
struct ParsedRegroup {
    company_id: String,
    package: String,
    revision: String,
    next_revision: String,
    evidence_revision: i64,
    budget: (
        crate::domain::budget::BudgetScopeKind,
        String,
        crate::domain::budget::Dimension,
        String,
    ),
    trigger: TriggerReason,
    run_trigger: TriggerKind,
    gap: crate::store::gaps::GapKey,
    reinforcement: Option<String>,
    temporary_grants: Vec<String>,
    allow_release: bool,
    in_flight_runs: usize,
    declared_generation: Option<u64>,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema, PartialEq, Eq)]
pub struct BasisObservation {
    pub field: String,
    pub observed: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema, PartialEq, Eq)]
pub struct CandidateView {
    pub principal_id: String,
    pub capability: String,
    pub granted_scopes: String,
    pub capacity: String,
    pub independence: String,
}

/// 一次改组的可回读结论。字段与旧的 `--json` 输出逐项一致。
#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema, PartialEq, Eq)]
pub struct RegroupReport {
    pub run_id: String,
    pub company_id: String,
    pub project_id: String,
    pub package: String,
    pub revision: String,
    pub next_revision: String,
    pub trigger: String,
    pub run_trigger: String,
    pub branch: String,
    pub wiring: String,
    pub unmet: Option<String>,
    pub revalidation_scope: Option<String>,
    pub decision: String,
    pub basis: Vec<BasisObservation>,
    pub candidates: Vec<CandidateView>,
    pub commit_outcome: String,
    pub commit_note: String,
    pub generation_before: u64,
    pub generation_after: u64,
    pub generation_declared: Option<u64>,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
pub struct RegroupErrorResponse {
    pub error: String,
    pub message: String,
}

#[derive(Debug, Clone)]
pub struct RegroupCommandError {
    pub status: u16,
    pub code: &'static str,
    pub message: String,
}

impl RegroupCommandError {
    fn invalid(message: String) -> Self {
        Self {
            status: 422,
            code: "COORD_INVALID_INPUT",
            message,
        }
    }

    fn facts(code: &'static str, message: String) -> Self {
        Self {
            status: 503,
            code,
            message,
        }
    }

    fn internal(message: String) -> Self {
        Self {
            status: 500,
            code: "COORD_INTERNAL",
            message,
        }
    }

    fn write(err: &StoreError) -> Self {
        let message = match err.as_code() {
            Some(code) => format!("{err}（{code}）"),
            None => err.to_string(),
        };
        Self {
            status: 409,
            code: "COORD_WRITE_REJECTED",
            message,
        }
    }
}

/// 把命令字符串解析成域类型。公司由宿主给（请求体里没有），只用于缺口键。
fn parse_command(
    command: &RegroupCommand,
    company_id: &str,
) -> Result<ParsedRegroup, RegroupCommandError> {
    let trigger = TriggerReason::parse(&command.trigger).ok_or_else(|| {
        let values: Vec<&str> = TriggerReason::ALL
            .iter()
            .map(|item| item.as_str())
            .collect();
        RegroupCommandError::invalid(format!(
            "--trigger 只接受研判侧的十种来源（{}），收到 {}",
            values.join(" / "),
            command.trigger
        ))
    })?;
    let run_trigger = TriggerKind::parse(&command.run_trigger).ok_or_else(|| {
        let values: Vec<&str> = TriggerKind::ALL.iter().map(|item| item.as_str()).collect();
        RegroupCommandError::invalid(format!(
            "--run-trigger 只接受运行记录的五种来源（{}），收到 {}",
            values.join(" / "),
            command.run_trigger
        ))
    })?;
    let in_flight_runs = command.in_flight_runs.ok_or_else(|| {
        RegroupCommandError::invalid(
            "--in-flight-runs 必须给（可给 0）：\
             在途 Run 决定释放与拆包能不能做，而库里没有这件事的单一权威口径\
             （`runs` 与 `invocations` 的终态集合不同），所以由调用方明确给出，不默认成 0"
                .to_string(),
        )
    })?;
    if let Some(declared) = command.expected_generation {
        // 代次从第 1 代起（`latest_generation` 无行时按 1 解释）。声明 0 必然判 stale，
        // 而报错会说「规划时是第 0 代，当前是第 1 代」——把参数错误说成「代次变了」。
        if declared == 0 {
            return Err(RegroupCommandError::invalid(
                "--expected-generation 不接受 0：组织代次从第 1 代起，\
                 声明 0 只会被读成「代次已变」而不是「参数写错」"
                    .to_string(),
            ));
        }
    }
    let budget = parse_budget(&command.budget)?;
    let gap = parse_gap(company_id, &command.gap)?;
    Ok(ParsedRegroup {
        company_id: company_id.to_string(),
        package: command.package.clone(),
        revision: command.revision.clone(),
        next_revision: command.next_revision.clone(),
        evidence_revision: command.evidence_revision,
        budget,
        trigger,
        run_trigger,
        gap,
        reinforcement: command.reinforcement_package.clone(),
        temporary_grants: command.revoke_grants.clone(),
        allow_release: command.allow_release,
        in_flight_runs,
        declared_generation: command.expected_generation,
    })
}

/// 本地校验（CLI 用）：只解析不执行，拼错事实名/缺口/预算时不连宿主就能报错。
pub fn validate_command(command: &RegroupCommand) -> Result<(), RegroupCommandError> {
    parse_command(command, "").map(|_| ())
}

/// 在已有写锁的宿主连接上跑完整条链。公司由宿主给，`actor` 由宿主装配时定。
pub fn regroup(
    store: &mut SqliteStore,
    command: &RegroupCommand,
    company_id: &str,
    actor: &str,
    now_ms: i64,
) -> Result<RegroupReport, RegroupCommandError> {
    let parsed = parse_command(command, company_id)?;
    run_parsed(store, &parsed, actor, now_ms)
}

fn run_parsed(
    store: &mut SqliteStore,
    command: &ParsedRegroup,
    actor: &str,
    now_ms: i64,
) -> Result<RegroupReport, RegroupCommandError> {
    let company = &command.company_id;
    let package = &command.package;
    let revision = &command.revision;
    let next_revision = &command.next_revision;
    let trigger = command.trigger;
    let run_trigger = command.run_trigger;
    let evidence_revision = command.evidence_revision;
    let (scope_kind, scope_id, dimension, currency) = &command.budget;

    // ---- 事务外：装配 → 研判 → 规划（三步都只读） ----
    let (snapshot, assessment, planning) = {
        let port = store.coordination_facts();
        let request = CoordinationFactsRequest {
            company_id: company,
            package: WorkPackageRef::new(package.clone(), revision.clone()),
            trigger,
            evidence_revision: Fact::Known(evidence_revision.max(0) as u64),
            // 本次命令**不读历史研判基线**：`coordination_runs` 里有上次运行的触发修订，
            // 但「上次运行」是否等于「上次研判」需要一条明确口径，本项不替它定。
            // 缺基线时研判给局部重验，这个方向是安全的（多验一次，不是少验一次）。
            last_assessed_revision: Fact::Missing,
            impact: vec![WorkPackageRef::new(package.clone(), revision.clone())],
            budget: BudgetProbe {
                scope_kind: *scope_kind,
                scope_id: scope_id.as_str(),
                dimension: *dimension,
                currency: currency.as_str(),
            },
            now_ms,
        };
        let snapshot = port.assemble(&request).map_err(|err| {
            RegroupCommandError::facts(err.as_code(), format!("装配失败：{}", err.explain()))
        })?;
        let assessment = TaskAssessment::assess(&snapshot);
        let planning = port.planning_candidates(company, package).map_err(|err| {
            RegroupCommandError::facts(err.as_code(), format!("候选装配失败：{}", err.explain()))
        })?;
        (snapshot, assessment, planning)
    };

    // ---- 规划：不调规划就能定的分支先定下来，`planning_calls` 才是真话 ----
    let (outcome, planning_calls) = match ReorgPlan::settle_without_planning(&assessment) {
        Some(outcome) => (outcome, 0),
        None => {
            let required = required_capabilities(&snapshot, &assessment)?;
            let input = ReorgInput {
                package_id: package.clone(),
                // 现任只认认领记录：研判的回落（认领 → 被指派者）在库层做过一次，
                // 但那一层已经决定这条分支走不走得下去——请求调整必然有认领。
                current_assignee: match &snapshot.incumbent.claim {
                    Fact::Known(claim) => Fact::Known(claim.claimant.as_str().to_string()),
                    Fact::Missing => Fact::Missing,
                    Fact::Unknown => Fact::Unknown,
                },
                current_revision: revision.clone(),
                next_revision: next_revision.clone(),
                required_capabilities: required,
                // 范围键取项目 id：候选的 `granted_scopes` 就是按项目键投影的。
                scope: planning.project_id.clone(),
                candidates: planning.candidates.clone(),
                reinforcement_package: command.reinforcement.clone(),
                temporary_grants: command.temporary_grants.clone(),
                allow_release: command.allow_release,
                in_flight_runs: command.in_flight_runs,
            };
            (ReorgPlan::plan(&assessment, &input), 1)
        }
    };

    let branch = Branch::parse(assessment.next.branch_str()).ok_or_else(|| {
        RegroupCommandError::internal(format!(
            "内部分支 {} 不在 Branch 枚举里：运行记录写不下去，不猜一个",
            assessment.next.branch_str()
        ))
    })?;
    // 代次 CAS 值：调用方声明优先，没声明才取本次装配的快照。
    //
    // 两者可以不同：研判看的是**现状**，而 CAS 比的是**规划者做判断时看到的那一版**。
    // 这个参数只**增加**拒绝（库层围栏不变），不构成新的放行路径。
    let expected_generation = match command.declared_generation {
        Some(declared) => declared,
        None => match snapshot.generation {
            Fact::Known(generation) => generation,
            Fact::Missing | Fact::Unknown => {
                return Err(RegroupCommandError::facts(
                    "BOD_FACTS_UNAVAILABLE",
                    "组织代次读不出来：没有代次就没有可递交的 CAS 值".to_string(),
                ));
            }
        },
    };
    let considered: Vec<String> = planning
        .candidates
        .iter()
        .map(|candidate| candidate.principal_id.clone())
        .collect();
    let request = StoreRegroupRequest {
        company_id: company.clone(),
        project_id: planning.project_id.clone(),
        actor: actor.to_string(),
        gap: command.gap.clone(),
        evidence_revision,
        expected_generation,
        packages: packages_for(
            &outcome,
            package,
            next_revision,
            revision,
            command.reinforcement.as_deref(),
        ),
        candidates: considered,
        // 排除理由只有一句：`choose` 的结论就是一句话（谁缺哪一项 / 几个明确不合格）。
        exclusions: match &outcome {
            ReorgOutcome::Blocked { reason } => vec![reason.clone()],
            _ => Vec::new(),
        },
        created_at_ms: now_ms,
    };
    let run = RunContext {
        run_id: format!("coord-{}-{}", std::process::id(), now_ms),
        trigger_kind: run_trigger,
        branch,
        planning_calls,
        claim_id: match &snapshot.incumbent.claim {
            Fact::Known(claim) => Some(claim.claim_id.as_str().to_string()),
            _ => None,
        },
        recorded_at_ms: now_ms,
    };

    // ---- 事务内：提交 + 同事务留痕（唯一入口） ----
    let settled = commit_or_rollback(store, |uow| {
        // `recheck` 留空是有意的：授权复核、证据围栏、修订围栏与代次 CAS 全在库层，
        // 这里再传一个闭包只会变成「看起来复核过」。
        uow.commit_regroup_with_run(&request, &outcome, &run, |_| Ok(()))
    })
    .map_err(|err| RegroupCommandError::write(&err))?;

    // 结论一律从**运行记录**读：它是库层根据同一次尝试写下的。
    let record = match &settled {
        RunOutcome::Settled { run, .. } | RunOutcome::Rejected { run, .. } => run,
    };
    let commit_outcome = record.draft.commit_outcome;
    let note = record.draft.commit_note.clone();
    let decision = match &outcome {
        ReorgOutcome::Continue { note } => format!("不调整：{note}"),
        ReorgOutcome::Blocked { reason } => format!("改不了：{reason}"),
        ReorgOutcome::Changes(delta) => format!("{}：{}", delta.kind.as_str(), delta.note),
    };
    let unmet = match &assessment.next {
        NextAction::RequestAdjustment { unmet } => Some(unmet.as_str().to_string()),
        _ => None,
    };
    let revalidation_scope = match &assessment.next {
        NextAction::LocalRevalidate { scope } => Some(scope.as_str().to_string()),
        _ => None,
    };
    let wiring = match assessment.wiring {
        ActionWiring::Wired => "wired",
        ActionWiring::DownstreamUnwired { .. } => "downstream-unwired",
        ActionWiring::JudgmentUnwired { .. } => "judgment-unwired",
    };
    let candidates: Vec<CandidateView> = planning
        .candidates
        .iter()
        .map(|candidate| CandidateView {
            principal_id: candidate.principal_id.clone(),
            capability: list_fact(&candidate.capabilities),
            granted_scopes: list_fact(&candidate.granted_scopes),
            capacity: bool_fact(&candidate.capacity_available, "available", "saturated"),
            independence: bool_fact(&candidate.independent, "independent", "conflict"),
        })
        .collect();
    Ok(RegroupReport {
        run_id: record.run_id.clone(),
        company_id: company.clone(),
        project_id: request.project_id.clone(),
        package: package.clone(),
        revision: revision.clone(),
        next_revision: next_revision.clone(),
        trigger: trigger.as_str().to_string(),
        run_trigger: run_trigger.as_str().to_string(),
        branch: assessment.next.branch_str().to_string(),
        wiring: wiring.to_string(),
        unmet,
        revalidation_scope,
        decision,
        basis: assessment
            .basis
            .iter()
            .map(|item| BasisObservation {
                field: item.field.to_string(),
                observed: item.observed.to_string(),
            })
            .collect(),
        candidates,
        commit_outcome: commit_outcome.as_str().to_string(),
        commit_note: note,
        generation_before: record.draft.generation_before,
        generation_after: record.draft.generation_after,
        generation_declared: command.declared_generation,
    })
}

/// 三态列表事实的显示：`missing` / `unknown` / 命中的键（空列表显示 `none`）。
fn list_fact(fact: &Fact<Vec<String>>) -> String {
    match fact {
        Fact::Missing => "missing".to_string(),
        Fact::Unknown => "unknown".to_string(),
        Fact::Known(items) if items.is_empty() => "none".to_string(),
        Fact::Known(items) => items.join(","),
    }
}

fn bool_fact(fact: &Fact<bool>, yes: &str, no: &str) -> String {
    match fact {
        Fact::Known(true) => yes.to_string(),
        Fact::Known(false) => no.to_string(),
        Fact::Missing => "missing".to_string(),
        Fact::Unknown => "unknown".to_string(),
    }
}

fn parse_gap(company: &str, raw: &str) -> Result<crate::store::gaps::GapKey, RegroupCommandError> {
    use crate::store::gaps::SubjectKind;

    let parts: Vec<&str> = raw.split(':').collect();
    let [kind, subject_id, rule_revision, trigger_source, window_key] = parts.as_slice() else {
        return Err(RegroupCommandError::invalid(format!(
            "--gap 需要五段（主体类:主体:规则修订:触发来源:窗口），收到 {} 段：{raw}\n\
             用 `bod coordination gaps --db <库> --package <工作包>` 可以拿到可直接粘贴的写法",
            parts.len()
        )));
    };
    let subject_kind = SubjectKind::parse(kind).ok_or_else(|| {
        RegroupCommandError::invalid(format!(
            "--gap 的第一段只接受 work_package / issue / project，收到 {kind}"
        ))
    })?;
    if subject_id.is_empty()
        || rule_revision.is_empty()
        || trigger_source.is_empty()
        || window_key.is_empty()
    {
        return Err(RegroupCommandError::invalid(format!(
            "--gap 的五段都不能为空：{raw}"
        )));
    }
    Ok(crate::store::gaps::GapKey {
        company_id: company.to_string(),
        subject_kind,
        subject_id: (*subject_id).to_string(),
        rule_revision: (*rule_revision).to_string(),
        trigger_source: (*trigger_source).to_string(),
        window_key: (*window_key).to_string(),
    })
}

/// 解析 `--budget`：`范围类:范围:维度[:币种]`。
///
/// 为什么不给默认值：六种库存维度单位不可比（§11.1），替调用方挑一维等于替它决定
/// 「这个包受哪一维预算约束」。挑错了不报错，只给一个**看起来合理**的结论。
fn parse_budget(
    raw: &str,
) -> Result<
    (
        crate::domain::budget::BudgetScopeKind,
        String,
        crate::domain::budget::Dimension,
        String,
    ),
    RegroupCommandError,
> {
    use crate::domain::budget::{BudgetScopeKind, Dimension};

    let parts: Vec<&str> = raw.split(':').collect();
    let (kind, scope, dimension, currency) = match parts.as_slice() {
        [kind, scope, dimension] => (*kind, *scope, *dimension, ""),
        [kind, scope, dimension, currency] => (*kind, *scope, *dimension, *currency),
        _ => {
            return Err(RegroupCommandError::invalid(format!(
                "--budget 需要三段或四段（范围类:范围:维度[:币种]），收到 {} 段：{raw}",
                parts.len()
            )));
        }
    };
    let scope_kind = BudgetScopeKind::parse(kind).ok_or_else(|| {
        RegroupCommandError::invalid(format!(
            "--budget 的范围类只接受 company / project / agent / run / work_package，收到 {kind}"
        ))
    })?;
    let dimension = Dimension::parse(dimension).ok_or_else(|| {
        RegroupCommandError::invalid(format!(
            "--budget 的维度只接受 money_micros / tokens / calls / duration_ms / disk_bytes / \
             concurrency，收到 {dimension}"
        ))
    })?;
    if dimension.requires_currency() && currency.trim().is_empty() {
        return Err(RegroupCommandError::invalid(format!(
            "--budget 的维度 {} 需要币种（第四段）：金额类不与其它维度混算",
            dimension.as_str()
        )));
    }
    if !dimension.requires_currency() && !currency.trim().is_empty() {
        return Err(RegroupCommandError::invalid(format!(
            "--budget 的维度 {} 不带币种，第四段必须为空",
            dimension.as_str()
        )));
    }
    if scope.trim().is_empty() {
        return Err(RegroupCommandError::invalid(format!(
            "--budget 的第二段（范围 id）不能为空：{raw}"
        )));
    }
    Ok((
        scope_kind,
        scope.to_string(),
        dimension,
        currency.to_string(),
    ))
}

/// 规划要核的能力项：研判说「能力不满足」时，失败的那个槽名就是这一项。
fn required_capabilities(
    snapshot: &crate::domain::coordination::CoordinationSnapshot,
    assessment: &crate::domain::Assessment,
) -> Result<Vec<String>, RegroupCommandError> {
    use crate::domain::coordination::{Capability, UnmetCondition};

    let NextAction::RequestAdjustment { unmet } = &assessment.next else {
        return Ok(Vec::new());
    };
    if *unmet != UnmetCondition::Capability {
        return Ok(Vec::new());
    }
    match &snapshot.incumbent.capability {
        Fact::Known(Capability::Insufficient {
            missing_capability, ..
        }) => Ok(vec![missing_capability.clone()]),
        Fact::Known(Capability::Expired { slot, .. }) => Ok(vec![slot.clone()]),
        other => Err(RegroupCommandError::internal(format!(
            "研判说「能力不满足」，但快照里没有失败的那个槽名（{other:?}）：\
             规划要核的正是这一项，编不出来就不提交"
        ))),
    }
}

/// 本次改组要盖号的包。`Release` 不改写修订（差量里没有新修订可落）。
fn packages_for(
    outcome: &ReorgOutcome,
    package_id: &str,
    next_revision: &str,
    current_revision: &str,
    reinforcement: Option<&str>,
) -> Vec<crate::store::generations::PackageAssignment> {
    use crate::collaboration_plan::DeltaKind;
    use crate::store::generations::PackageAssignment;

    let ReorgOutcome::Changes(delta) = outcome else {
        return Vec::new();
    };
    match delta.kind {
        DeltaKind::Transfer => vec![PackageAssignment {
            issue_uid: package_id.to_string(),
            revision_id: Some(next_revision.to_string()),
            expected_revision: Some(current_revision.to_string()),
        }],
        DeltaKind::Reinforcement => vec![PackageAssignment {
            issue_uid: reinforcement.unwrap_or(package_id).to_string(),
            revision_id: Some(next_revision.to_string()),
            expected_revision: None,
        }],
        DeltaKind::Release => vec![PackageAssignment {
            issue_uid: package_id.to_string(),
            revision_id: None,
            expected_revision: Some(current_revision.to_string()),
        }],
    }
}

/// 写命令的事务壳：成功就提交，失败就让 `UnitOfWork` 析构回滚，把错误原样交回。
fn commit_or_rollback<T>(
    store: &mut SqliteStore,
    body: impl FnOnce(&crate::store::UnitOfWork<'_>) -> Result<T, StoreError>,
) -> Result<T, StoreError> {
    let uow = store.transaction()?;
    match body(&uow) {
        Ok(value) => {
            uow.commit()?;
            Ok(value)
        }
        Err(err) => {
            // 显式丢弃：`Drop` 里发的 ROLLBACK 才是这段事务真正的结局。
            drop(uow);
            Err(err)
        }
    }
}
