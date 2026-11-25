//! P3 任务 4.1—4.5：默认扁平协作与执行图准入（`collaboration-planning`）。
//!
//! 这一层管三件事，且都要求"宿主判断、模型只提议"：
//! 1. **提案与权限**（4.1）：未委任顾问只能交候选；派发命令一律拒绝。负责人可在 Grant 内安排。
//! 2. **执行图准入**（4.2/4.3）：环、需求映射、共享资源、权限四项检查通过才形成 `PlanRevision`；
//!    Ready 队列**只**从已接受图算出来，不读 Agent 的自然语言步骤。
//! 3. **会话隔离**（4.4）：资源键含 Company/Project/目标身份/工作类别/执行与委任身份，
//!    同一 Agent 跨项目不共享会话与历史，并发分别计算。
//!
//! 还有一条容易被忽略的：普通答疑**不产生副作用**（4.1 的"默认扁平"）。
//! 按职责路由一个问题，不该顺手派单、改权限或改验收。

use crate::domain::artifact::sha256_hex;
use crate::domain::coordination::Fact;
use crate::domain::{Assessment, NextAction, UnmetCondition};
use crate::workspace_safety::{SharedClaim, SharedKind};
use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::fmt;

// ---------------------------------------------------------------------------
// 角色与权限
// ---------------------------------------------------------------------------

/// 已委任负责人 / 未委任顾问。两者能做的事不一样，这不是 UI 层的区别。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Role {
    Advisor,
    Owner,
}

impl Role {
    pub fn as_str(&self) -> &'static str {
        match self {
            Self::Advisor => "advisor",
            Self::Owner => "owner",
        }
    }
}

/// 委任范围。`scopes` 是允许安排的工作包/需求键；空表示"该范围内全部"。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Grant {
    pub company: String,
    pub project: String,
    pub scopes: Vec<String>,
}

impl Grant {
    pub fn covers(&self, company: &str, project: &str, scope: &str) -> bool {
        self.company == company
            && self.project == project
            && (self.scopes.is_empty() || self.scopes.iter().any(|item| item == scope))
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Actor {
    pub id: String,
    pub role: Role,
    pub grant: Option<Grant>,
}

impl Actor {
    pub fn advisor(id: &str) -> Self {
        Self {
            id: id.to_string(),
            role: Role::Advisor,
            grant: None,
        }
    }

    pub fn owner(id: &str, grant: Grant) -> Self {
        Self {
            id: id.to_string(),
            role: Role::Owner,
            grant: Some(grant),
        }
    }
}

// ---------------------------------------------------------------------------
// 提案与修订
// ---------------------------------------------------------------------------

/// 提案固定下来的输入。缺一项就不知道该图基于什么定的。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PlanInputs {
    pub spec_commit: String,
    pub task_map_digest: String,
    pub work_package_revisions: Vec<String>,
    /// 依赖边 `(下游, 上游)`。
    pub edges: Vec<(String, String)>,
    /// 成果要求。
    pub deliverables: Vec<String>,
    pub risks: Vec<String>,
}

impl PlanInputs {
    pub fn digest(&self) -> String {
        let mut revisions = self.work_package_revisions.clone();
        revisions.sort();
        let mut edges = self.edges.clone();
        edges.sort();
        // 风险也进摘要：改了风险评估就是不同的计划，不能沿用旧修订。
        let material = format!(
            "{}|{}|{}|{:?}|{:?}|{:?}",
            self.spec_commit,
            self.task_map_digest,
            revisions.join(","),
            edges,
            self.deliverables,
            self.risks
        );
        format!("sha256:{}", sha256_hex(material.as_bytes()))
    }
}

/// 一条计划项：把某个工作包安排给某个执行者。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PlanItem {
    pub package_id: String,
    /// 该包覆盖的需求键（用于 4.2 的映射检查）。
    pub requirements: Vec<String>,
    pub assignee: String,
    pub claims: Vec<SharedClaim>,
}

/// 模型给的计划命令。只有负责人的 `Assign` 会被执行；其余进候选或被拒。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PlanCommand {
    Assign {
        package_id: String,
        assignee: String,
        scope: String,
    },
    Accept {
        package_id: String,
    },
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RejectedCommand {
    pub command: PlanCommand,
    pub reason: String,
}

/// 提案提交结果。`rejected_commands` 非空**不代表**提案失败——候选部分照旧保留。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Submission {
    pub proposal_id: String,
    pub author: String,
    pub inputs: PlanInputs,
    pub items: Vec<PlanItem>,
    pub accepted_commands: Vec<PlanCommand>,
    pub rejected_commands: Vec<RejectedCommand>,
    /// 是否已具备形成 `PlanRevision` 的资格（负责人提交才可能为 true）。
    pub eligible_for_revision: bool,
}

/// 已接受的计划修订。Ready 队列只能从它算出来。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PlanRevision {
    pub revision_id: String,
    pub inputs_digest: String,
    pub items: Vec<PlanItem>,
    pub accepted_by: String,
    pub accepted_at_ms: i64,
}

/// 提交提案。顾问的派发命令被拒，但候选保留。
pub fn submit(
    actor: &Actor,
    proposal_id: &str,
    inputs: PlanInputs,
    items: Vec<PlanItem>,
) -> Submission {
    Submission {
        proposal_id: proposal_id.to_string(),
        author: actor.id.clone(),
        inputs,
        items,
        accepted_commands: Vec::new(),
        rejected_commands: Vec::new(),
        // 顾问不能形成修订；只有负责人提交并经准入检查后才可能。
        eligible_for_revision: actor.role == Role::Owner,
    }
}

/// 处理模型混在提案里的命令。
///
/// 顾问 → 全部拒绝（保留候选）；负责人 → 只有 Grant 覆盖的 `Assign` 通过。
pub fn apply_commands(
    actor: &Actor,
    company: &str,
    project: &str,
    submission: &mut Submission,
    commands: Vec<PlanCommand>,
) -> Vec<RejectedCommand> {
    let mut rejected = Vec::new();
    for command in commands {
        match (&actor.role, &command) {
            (Role::Advisor, _) => rejected.push(RejectedCommand {
                command: command.clone(),
                reason: "未委任顾问只能提交候选；派发/接受命令一律拒绝".to_string(),
            }),
            (
                Role::Owner,
                PlanCommand::Assign {
                    package_id,
                    assignee,
                    scope,
                },
            ) => {
                let Some(grant) = &actor.grant else {
                    rejected.push(RejectedCommand {
                        command: command.clone(),
                        reason: "负责人没有 Grant，不能安排".to_string(),
                    });
                    continue;
                };
                if !grant.covers(company, project, scope) {
                    rejected.push(RejectedCommand {
                        command: command.clone(),
                        reason: format!("{scope} 不在 Grant 范围内"),
                    });
                    continue;
                }
                // 安排落到计划项上：执行者以命令为准。
                if let Some(item) = submission
                    .items
                    .iter_mut()
                    .find(|item| item.package_id == *package_id)
                {
                    item.assignee = assignee.clone();
                    submission.accepted_commands.push(command.clone());
                } else {
                    rejected.push(RejectedCommand {
                        command: command.clone(),
                        reason: "计划项不存在".to_string(),
                    });
                }
            }
            (Role::Owner, PlanCommand::Accept { package_id }) => {
                if submission
                    .items
                    .iter()
                    .any(|item| item.package_id == *package_id)
                {
                    submission.accepted_commands.push(command.clone());
                } else {
                    rejected.push(RejectedCommand {
                        command: command.clone(),
                        reason: "计划项不存在".to_string(),
                    });
                }
            }
        }
    }
    rejected
}

// ---------------------------------------------------------------------------
// 执行图准入
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum GraphProblem {
    /// 依赖成环。
    Cycle(Vec<String>),
    /// 某需求没有任何计划项覆盖。
    UnmappedRequirement(String),
    /// 计划项引用了不存在的需求。
    UnknownRequirement {
        package_id: String,
        requirement: String,
    },
    /// 同一共享资源被两个计划项占用。
    SharedConflict {
        resource: String,
        packages: Vec<String>,
    },
    /// 执行者不在 Grant 内（只在有 Grant 的负责人提交时检查）。
    OutOfGrant {
        package_id: String,
        assignee: String,
    },
    /// 协作建议里的关系未确认。
    UnconfirmedRelation { from: String, to: String },
    /// 顾问提交，不能形成修订。
    NotAnOwner,
    /// 计划项没声明执行者。
    Unassigned { package_id: String },
}

impl fmt::Display for GraphProblem {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Cycle(nodes) => write!(f, "依赖成环：{}", nodes.join(" → ")),
            Self::UnmappedRequirement(id) => write!(f, "需求 `{id}` 未被任何计划项覆盖"),
            Self::UnknownRequirement {
                package_id,
                requirement,
            } => write!(f, "计划项 {package_id} 引用了不存在的需求 `{requirement}`"),
            Self::SharedConflict { resource, packages } => write!(
                f,
                "共享资源 `{resource}` 被 {} 同时占用",
                packages.join(", ")
            ),
            Self::OutOfGrant {
                package_id,
                assignee,
            } => write!(f, "{assignee} 不在 {package_id} 的 Grant 范围内"),
            Self::UnconfirmedRelation { from, to } => {
                write!(f, "{from} → {to} 的关系未确认，不能作为准入依据")
            }
            Self::NotAnOwner => write!(f, "未委任顾问不能形成 PlanRevision"),
            Self::Unassigned { package_id } => write!(f, "计划项 {package_id} 没有执行者"),
        }
    }
}

/// 准入检查的输入。
#[derive(Debug, Clone)]
pub struct Admission<'a> {
    pub known_requirements: &'a [String],
    /// 已确认的依赖边。`edges` 里未出现在此处的关系视为未确认。
    pub confirmed_edges: &'a BTreeSet<(String, String)>,
}

/// 检查执行图。返回空才能形成 `PlanRevision`。
pub fn admit(
    actor: &Actor,
    company: &str,
    project: &str,
    items: &[PlanItem],
    inputs: &PlanInputs,
    admission: &Admission<'_>,
) -> Vec<GraphProblem> {
    let mut problems = Vec::new();
    if actor.role != Role::Owner {
        problems.push(GraphProblem::NotAnOwner);
    }

    // 环检测（沿 inputs.edges）
    if let Some(cycle) = find_cycle(&inputs.edges) {
        problems.push(GraphProblem::Cycle(cycle));
    }

    // 需求映射
    let known: BTreeSet<&str> = admission
        .known_requirements
        .iter()
        .map(String::as_str)
        .collect();
    let mut covered: BTreeSet<&str> = BTreeSet::new();
    for item in items {
        if item.assignee.trim().is_empty() {
            problems.push(GraphProblem::Unassigned {
                package_id: item.package_id.clone(),
            });
        }
        if item.requirements.is_empty() {
            problems.push(GraphProblem::UnmappedRequirement(item.package_id.clone()));
        }
        for requirement in &item.requirements {
            if !known.contains(requirement.as_str()) {
                problems.push(GraphProblem::UnknownRequirement {
                    package_id: item.package_id.clone(),
                    requirement: requirement.clone(),
                });
                continue;
            }
            covered.insert(requirement.as_str());
        }
    }
    for requirement in admission.known_requirements {
        if !covered.contains(requirement.as_str()) {
            problems.push(GraphProblem::UnmappedRequirement(requirement.clone()));
        }
    }

    // 共享资源冲突
    let mut owners: BTreeMap<(SharedKind, &str), Vec<&str>> = BTreeMap::new();
    for item in items {
        for claim in &item.claims {
            owners
                .entry((claim.kind, claim.value.as_str()))
                .or_default()
                .push(item.package_id.as_str());
        }
    }
    for ((kind, value), mut packages) in owners {
        if packages.len() > 1 {
            packages.sort_unstable();
            problems.push(GraphProblem::SharedConflict {
                resource: format!("{kind}:{value}"),
                packages: packages.into_iter().map(str::to_string).collect(),
            });
        }
    }

    // 权限：负责人提交时，执行者必须在 Grant 内
    if let Some(grant) = &actor.grant {
        for item in items {
            if !item.assignee.trim().is_empty() && !grant.covers(company, project, &item.package_id)
            {
                problems.push(GraphProblem::OutOfGrant {
                    package_id: item.package_id.clone(),
                    assignee: item.assignee.clone(),
                });
            }
        }
    }

    // 未确认关系：edge 不在 confirmed 集合里 → 不能当准入依据
    for (from, to) in &inputs.edges {
        if !admission
            .confirmed_edges
            .contains(&(from.clone(), to.clone()))
        {
            problems.push(GraphProblem::UnconfirmedRelation {
                from: from.clone(),
                to: to.clone(),
            });
        }
    }

    problems
}

fn find_cycle(edges: &[(String, String)]) -> Option<Vec<String>> {
    let mut adjacency: BTreeMap<&str, Vec<&str>> = BTreeMap::new();
    for (from, to) in edges {
        adjacency
            .entry(from.as_str())
            .or_default()
            .push(to.as_str());
    }
    let mut state: HashMap<&str, u8> = HashMap::new();
    let mut stack: Vec<&str> = Vec::new();

    fn visit<'a>(
        node: &'a str,
        adjacency: &BTreeMap<&'a str, Vec<&'a str>>,
        state: &mut HashMap<&'a str, u8>,
        stack: &mut Vec<&'a str>,
    ) -> Option<Vec<String>> {
        match state.get(node).copied().unwrap_or(0) {
            1 => {
                let start = stack.iter().position(|item| *item == node).unwrap_or(0);
                let mut cycle: Vec<String> = stack[start..].iter().map(|s| s.to_string()).collect();
                cycle.push(node.to_string());
                return Some(cycle);
            }
            2 => return None,
            _ => {}
        }
        state.insert(node, 1);
        stack.push(node);
        if let Some(nexts) = adjacency.get(node) {
            for next in nexts {
                if let Some(cycle) = visit(next, adjacency, state, stack) {
                    return Some(cycle);
                }
            }
        }
        stack.pop();
        state.insert(node, 2);
        None
    }

    let nodes: Vec<&str> = adjacency.keys().copied().collect();
    for node in nodes {
        if state.get(node).copied().unwrap_or(0) == 0
            && let Some(cycle) = visit(node, &adjacency, &mut state, &mut stack)
        {
            return Some(cycle);
        }
    }
    None
}

/// 形成计划修订。准入不通过就返回问题列表，不产生修订。
pub fn revise(
    actor: &Actor,
    company: &str,
    project: &str,
    submission: &Submission,
    admission: &Admission<'_>,
    now_ms: i64,
) -> Result<PlanRevision, Vec<GraphProblem>> {
    let problems = admit(
        actor,
        company,
        project,
        &submission.items,
        &submission.inputs,
        admission,
    );
    if !problems.is_empty() {
        return Err(problems);
    }
    let material = format!(
        "{}|{}|{}",
        submission.proposal_id,
        submission.inputs.digest(),
        actor.id
    );
    Ok(PlanRevision {
        revision_id: format!("plan-{}", &sha256_hex(material.as_bytes())[..16]),
        inputs_digest: submission.inputs.digest(),
        items: submission.items.clone(),
        accepted_by: actor.id.clone(),
        accepted_at_ms: now_ms,
    })
}

// ---------------------------------------------------------------------------
// Ready 队列
// ---------------------------------------------------------------------------

/// 从已接受图算 Ready 队列：依赖已完成的计划项才进队列。
///
/// 入参是 `(package_id, 依赖的 package_id 列表)`，由 `PlanRevision` + 输入边推导；
/// 这里不接受任何"Agent 说下一步做什么"的文本。
pub fn ready_set(
    revision: &PlanRevision,
    edges: &[(String, String)],
    completed: &BTreeSet<String>,
) -> Vec<String> {
    let mut blocked: BTreeSet<&str> = BTreeSet::new();
    for (from, to) in edges {
        if !completed.contains(to) {
            blocked.insert(from.as_str());
        }
    }
    revision
        .items
        .iter()
        .map(|item| item.package_id.clone())
        .filter(|id| !completed.contains(id) && !blocked.contains(id.as_str()))
        .collect()
}

// ---------------------------------------------------------------------------
// 计划变更边界
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PlanChange {
    /// 就地改图（在途 Run 存在时禁止）。
    InPlace { new_edges: Vec<(String, String)> },
    /// 显式暂停后在途 Run，再改图。
    PauseThenChange { new_edges: Vec<(String, String)> },
    /// 新开 Run 承接新图，旧的继续跑完。
    NewRun { revision: String },
    /// 输入变化 → 新工作包修订，而不是改历史约定。
    NewWorkPackageRevision {
        package_id: String,
        revision: String,
    },
    /// 释放职责：把该包从现分工里撤下，同时撤销为它开过的临时授权。
    ///
    /// P9 补的第五种差量。原四变体里没有对应项：`NewWorkPackageRevision` 表达「换一份约定」，
    /// 而释放表达「不再有这份约定」，连带要撤权——两件事分开记，才不会出现
    /// 「包已撤下、临时授权还在」的半撤状态。
    Release {
        package_id: String,
        /// 释放时必须一并撤销的临时授权键。空表示没有临时授权可撤。
        revoked_grants: Vec<String>,
    },
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PlanChangeOutcome {
    Applied { note: String },
    Rejected { reason: String },
}

/// 应用计划变更。
///
/// 规则：在途 Run 存在时，`InPlace` 一律拒绝——不是"警告后继续"。
pub fn apply_change(change: &PlanChange, in_flight_runs: usize) -> PlanChangeOutcome {
    match change {
        PlanChange::InPlace { .. } => {
            if in_flight_runs > 0 {
                PlanChangeOutcome::Rejected {
                    reason: format!(
                        "有 {in_flight_runs} 个在途 Run：就地改图会改变它们正在执行的依赖，\
                         须显式暂停、迁移或新开 Run"
                    ),
                }
            } else {
                PlanChangeOutcome::Applied {
                    note: "无在途 Run，可就地更新".to_string(),
                }
            }
        }
        PlanChange::PauseThenChange { .. } => PlanChangeOutcome::Applied {
            note: "先暂停在途 Run 再改图；恢复时按新图重建 Ready".to_string(),
        },
        PlanChange::NewRun { revision } => PlanChangeOutcome::Applied {
            note: format!("新图由 Run {revision} 承接，在途 Run 继续原计划"),
        },
        PlanChange::NewWorkPackageRevision {
            package_id,
            revision,
        } => PlanChangeOutcome::Applied {
            note: format!("{package_id} 产生新修订 {revision}；历史约定不改写"),
        },
        PlanChange::Release {
            package_id,
            revoked_grants,
        } => {
            // 与 `InPlace` 同一条理由：有在途 Run 时撤下职责，等于改掉它们正在执行的东西。
            if in_flight_runs > 0 {
                PlanChangeOutcome::Rejected {
                    reason: format!(
                        "有 {in_flight_runs} 个在途 Run：释放 {package_id} 会撤掉它们正在执行的职责，\
                         须先显式暂停"
                    ),
                }
            } else {
                PlanChangeOutcome::Applied {
                    note: format!(
                        "{package_id} 释放，一并撤销 {} 条临时授权；历史约定不改写",
                        revoked_grants.len()
                    ),
                }
            }
        }
    }
}

// ---------------------------------------------------------------------------
// 组织调整规划（P9 / v1.3.4 §二之一，design D10）
// ---------------------------------------------------------------------------
//
// 为什么长在这个文件里、而不是新开 `reorg_plan.rs`：
// ① 组织调整规划的输出就是这里的五差量，另起模块等于把同一套差量定义抄第二遍；
// ② 更现实的一条：`xtask reach --check` 把「新增且不可达」的模块判为漂移，
//    而项目协调（B4）接线前，任何新模块都只会被用例引用。就地扩展不改变可达读数，
//    接线之后 `collaboration_plan` 从孤岛转可达——是孤岛少一个，不是多一个。
//
// 这一层只做**映射**：研判给的是「哪一类条件不满足」，这里给的是「差量长什么样」。
// 谁该被选中、能力够不够，仍由调用方把事实装进 `ReorgCandidate`；这里不做授权判定，
// 也不写库。

/// 候选执行者。字段是事实，不是结论：够不够格由 `ReorgPlan::plan` 按同一套规则算。
///
/// 每一项都是 [`Fact`] 而不是 `bool`／`Vec`，因为装配方能给出的本来就是三态：
/// **判不了**（这份记录不存在）与**不合格**（有记录且不满足）必须是两句话。
/// 用两态只能二选一折叠，而两个方向都会说出假话——
/// 折成 `false` 会把「判不了」说成「没有合格候选」（处置是补依据，不是放弃交付），
/// 折成 `true` 会把未经核验的人选上去（一次未经核验的移交比一次阻塞更贵）。
///
/// 库里确实存在只有三态才说得清的情况：`project_members` 答得出「谁在这个项目里」，
/// 但答不出「这个人的执行环境声明覆盖哪些保证」——`invocations` 带适配器却没有主体列。
///
/// 原来的第四个字段 `assigned_elsewhere`（已在别处满载）已删：它与容量是同一件事的
/// 强弱两种说法，而装配侧唯一的口径是 `budget_limits` 的并发上限（见
/// `store::coordination_facts`）。两个布尔值一旦同源，第二个就只是第一个的复述，
/// 却多了一次「两处结论不一致」的机会。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ReorgCandidate {
    pub principal_id: String,
    /// 能力声明覆盖的键。`required_capabilities` 为空时**不参与判定**：
    /// 空不是「已覆盖」，是「本次没有能力要求要核」。
    pub capabilities: Fact<Vec<String>>,
    /// 授权可覆盖的范围键。装配侧按**项目键**投影，因此 `ReorgInput::scope`
    /// 必须取项目 id；换成包键不会报错，只会让所有候选恒不合格。
    pub granted_scopes: Fact<Vec<String>>,
    pub capacity_available: Fact<bool>,
    pub independent: Fact<bool>,
}

/// 一个候选的判定结论。三态而非布尔，理由见 [`ReorgCandidate`] 的文档。
#[derive(Debug, Clone, PartialEq, Eq)]
enum Eligibility {
    Eligible,
    /// 有记录，且不满足。带原因：回话要说得出「哪里不满足」。
    Ineligible {
        reason: String,
    },
    /// 缺这份记录，判不了。`fact` 是缺口的事实名，用于回话里指明缺哪一项。
    Undetermined {
        fact: &'static str,
    },
}

impl ReorgCandidate {
    /// 该候选是否满足本包的能力、授权、容量与独立性四类条件。
    ///
    /// 顺序固定（能力 → 授权 → 容量 → 独立性）：报告「缺哪一项」时若顺序取决于哈希，
    /// 同一次运行的两份结论会给出不同的缺口，排查时每次看到的成因都不一样。
    fn eligibility(&self, required_capabilities: &[String], scope: &str) -> Eligibility {
        // 没有能力要求就不看能力：空要求既不是「已覆盖」，也不是「判不了」。
        if !required_capabilities.is_empty() {
            match &self.capabilities {
                Fact::Known(capabilities) => {
                    let missing: Vec<&str> = required_capabilities
                        .iter()
                        .filter(|need| !capabilities.iter().any(|have| have == *need))
                        .map(String::as_str)
                        .collect();
                    if !missing.is_empty() {
                        return Eligibility::Ineligible {
                            reason: format!("能力声明不覆盖 {}", missing.join("、")),
                        };
                    }
                }
                Fact::Missing | Fact::Unknown => {
                    return Eligibility::Undetermined { fact: "capability" };
                }
            }
        }
        match &self.granted_scopes {
            Fact::Known(scopes) if scopes.iter().any(|item| item == scope) => {}
            Fact::Known(_) => {
                return Eligibility::Ineligible {
                    reason: format!("授权范围不含 {scope}"),
                };
            }
            Fact::Missing | Fact::Unknown => {
                return Eligibility::Undetermined {
                    fact: "authorization",
                };
            }
        }
        match self.capacity_available {
            Fact::Known(true) => {}
            Fact::Known(false) => {
                return Eligibility::Ineligible {
                    reason: "容量已饱和".to_string(),
                };
            }
            Fact::Missing | Fact::Unknown => {
                return Eligibility::Undetermined { fact: "capacity" };
            }
        }
        match self.independent {
            Fact::Known(true) => Eligibility::Eligible,
            Fact::Known(false) => Eligibility::Ineligible {
                reason: "独立性冲突：自产自验".to_string(),
            },
            Fact::Missing | Fact::Unknown => Eligibility::Undetermined {
                fact: "independence",
            },
        }
    }
}

/// 按字典序挑第一个**确认合格**的候选。
///
/// 判不了的既不选也不当成不合格：前者会选出未经核验的人，后者会把「判不了」
/// 说成「没有合格候选」——而这两件事的处置完全不同（一个是补依据，一个是没得可派）。
/// 有确认合格的人时，判不了的人不参与竞争：选择规则仍然是「字典序第一个够格的」，
/// 不因为别人判不了而改写。
fn choose<'a>(
    candidates: &'a [ReorgCandidate],
    required_capabilities: &[String],
    scope: &str,
    exclude: Option<&str>,
) -> Result<&'a ReorgCandidate, String> {
    let mut ordered: Vec<&ReorgCandidate> = candidates
        .iter()
        .filter(|candidate| Some(candidate.principal_id.as_str()) != exclude)
        .collect();
    ordered.sort_by(|left, right| left.principal_id.cmp(&right.principal_id));

    if ordered.is_empty() {
        return Err(if candidates.is_empty() {
            "候选列表为空".to_string()
        } else {
            "除现任外没有其他候选".to_string()
        });
    }

    let mut ineligible = 0usize;
    let mut undetermined: Vec<String> = Vec::new();
    for candidate in &ordered {
        match candidate.eligibility(required_capabilities, scope) {
            Eligibility::Eligible => return Ok(candidate),
            Eligibility::Ineligible { .. } => ineligible += 1,
            Eligibility::Undetermined { fact } => {
                undetermined.push(format!("{} 缺 {fact}", candidate.principal_id));
            }
        }
    }
    Err(if undetermined.is_empty() {
        format!("{ineligible} 个候选都明确不合格（能力/授权/容量/独立性）")
    } else if ineligible == 0 {
        format!(
            "没有候选明确不合格，但有 {} 个判不了（{}）；判不了不是不合格",
            undetermined.len(),
            undetermined.join("；")
        )
    } else {
        format!(
            "{ineligible} 个候选明确不合格，另有 {} 个判不了（{}）；判不了不是不合格",
            undetermined.len(),
            undetermined.join("；")
        )
    })
}

/// 规划输入。修订号由调用方给出——这个函数不生成标识，生成标识就不纯了。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ReorgInput {
    pub package_id: String,
    /// 现任主体。`Fact` 而不是 `String`：这条事实来自认领/指派记录，
    /// 而那两种记录都可能不存在；写成 `String` 时调用方只能填一个空串或占位符，
    /// 一旦某天真的走到移交，那句占位符就成了「把职责从 "" 移交出去」。
    /// 拿不到现任时 `transfer` / `release` 报 `Blocked`，不猜。
    pub current_assignee: Fact<String>,
    pub current_revision: String,
    /// 本次改组要写入的新修订号。
    pub next_revision: String,
    pub required_capabilities: Vec<String>,
    /// 候选必须覆盖的范围键。装配侧（`CoordinationFactsPort::planning_candidates`）
    /// 按**项目键**投影候选的 `granted_scopes`，所以这里取 `PlanningCandidates::project_id`。
    /// 换成包键不会报错——`contains` 恒为假，只会让所有候选恒不合格。
    pub scope: String,
    pub candidates: Vec<ReorgCandidate>,
    /// 增援时新工作包的标识；`None` 表示没有可拆分的余量。
    pub reinforcement_package: Option<String>,
    /// 释放该包时要一并撤销的临时授权。只在 `allow_release` 为真时用到。
    pub temporary_grants: Vec<String>,
    /// 无人可接时是否允许放弃该包。
    ///
    /// 默认必须是 `false`：一次失权自动变成「放弃交付」，会让交付悄悄消失。
    /// 只有人工决定过才允许为真。
    pub allow_release: bool,
    pub in_flight_runs: usize,
}

/// 差量类别（v1.3.4 五差量里的三种「要改」）。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DeltaKind {
    /// 增援：拆出新工作包分担。
    Reinforcement,
    /// 移交：职责换人，必须产生新修订。
    Transfer,
    /// 释放：撤下职责并撤销临时授权。
    Release,
}

impl DeltaKind {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Reinforcement => "reinforcement",
            Self::Transfer => "transfer",
            Self::Release => "release",
        }
    }
}

/// 一次改组的差量内容。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ReorgDelta {
    pub kind: DeltaKind,
    /// 新承担者。
    pub assignee: Option<String>,
    /// 被替换或被释放的人。
    pub previous_assignee: Option<String>,
    /// 要落的差量。调用方逐条走 `apply_change`，不得跳过。
    pub changes: Vec<PlanChange>,
    pub note: String,
}

/// 规划结论。
///
/// 「继续」与「待决」都不产生差量，但**不能合并**：前者是「不需要改」，
/// 后者是「改不了」。合并会让「无可行调整时报告阻塞」这条要求失去落点。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ReorgOutcome {
    /// 无实质差量：不产生 `PlanChange`，调用方**不得**前进组织代次。
    Continue {
        note: String,
    },
    /// 改不了：必须给原因。
    Blocked {
        reason: String,
    },
    Changes(ReorgDelta),
}

/// 组织调整规划器。无状态、纯映射。
pub struct ReorgPlan;

impl ReorgPlan {
    /// 不调规划就能定的分支；`None` 表示这一次**必须**进组织调整规划。
    ///
    /// 为什么把它单独开出来：`coordination_runs.planning_calls` 是 §16 的证据项，
    /// 而库层校验「只有请求调整这一分支才许有规划调用」。调用方若为了省事一律调
    /// [`Self::plan`]，记 0 是假的（明明调了），记 1 会被 CHECK 拒（分支不需要规划）——
    /// 两条都不行，于是把「不需要规划的那一步」单独做成一个不需要输入的函数。
    pub fn settle_without_planning(assessment: &Assessment) -> Option<ReorgOutcome> {
        match &assessment.next {
            NextAction::DirectHandle | NextAction::LocalRevalidate { .. } => {
                Some(ReorgOutcome::Continue {
                    note: "研判未请求调整：无实质差量，不前进组织代次".to_string(),
                })
            }
            NextAction::Pending => Some(ReorgOutcome::Blocked {
                reason: "研判待决：依据不足或需人决定，不在缺依据时编差量".to_string(),
            }),
            NextAction::GatherEvidence { .. } | NextAction::Pause { .. } => {
                Some(ReorgOutcome::Blocked {
                    reason: "研判分支未接线（补证/暂停）：规划不替它编造差量".to_string(),
                })
            }
            NextAction::RequestAdjustment { .. } => None,
        }
    }

    /// 把研判结论映射成组织调整差量。
    ///
    /// 映射表（v1.3.4 五差量）：
    /// - 直接处理 / 局部重验 → `Continue`（不产生差量，不加代次）；
    /// - 待决 / 未接线分支 → `Blocked`（改不了，且不许编一个差量出来）；
    /// - 请求调整（能力/授权/独立性/依赖/无现任）→ `Transfer`；
    /// - 请求调整（容量）→ `Reinforcement`（容量问题换人也做不完，只能拆包）；
    /// - 请求调整（预算）→ `Blocked`（改组不改预算归属，防御性处理）；
    /// - 无人可接且 `allow_release` → `Release`；否则 `Blocked`。
    ///
    /// 前三条与 [`Self::settle_without_planning`] 是同一张表：这里先问它，
    /// 免得两处各写一份映射、日后只改了一处。
    pub fn plan(assessment: &Assessment, input: &ReorgInput) -> ReorgOutcome {
        if let Some(outcome) = Self::settle_without_planning(assessment) {
            return outcome;
        }
        let NextAction::RequestAdjustment { unmet } = &assessment.next else {
            // 上面那个函数覆盖了其余五个分支；走到这里说明两者不同步。
            // 报 Blocked 而不是 panic：编制组在结论里给不出差量，也只是「这一次改不了」。
            return ReorgOutcome::Blocked {
                reason: format!(
                    "分支 {} 没有结论映射：不编造差量",
                    assessment.next.branch_str()
                ),
            };
        };
        match unmet {
            UnmetCondition::Capacity => reinforce(input),
            UnmetCondition::Budget => ReorgOutcome::Blocked {
                reason: "预算不足不是分工问题：改组不改预算归属，须由预算裁决".to_string(),
            },
            UnmetCondition::IncumbentLost
            | UnmetCondition::Capability
            | UnmetCondition::Authorization
            | UnmetCondition::Independence
            | UnmetCondition::Dependency => transfer(input),
        }
    }
}

/// 移交：按字典序取第一个够格的候选，不引入打分。
///
/// 为什么是字典序而不是「最合适」：打分需要权重，权重需要解释，而这一段现在没有任何
/// 可信权重来源；写一个看起来聪明的评分，等于把不可解释的选择藏进代码。
/// 候选集合由装配方按事实给出，选择规则保持可复述。
fn transfer(input: &ReorgInput) -> ReorgOutcome {
    // 现任判不了就没有「换掉谁」这件事：差量的 `previous_assignee` 会变成一个占位符，
    // 而组织代次行一旦记下它，后来者只会读到「某人被换掉了」这句假话。
    let Some(incumbent) = input.current_assignee.known() else {
        return ReorgOutcome::Blocked {
            reason: "现任主体判不了（既没有认领记录，也没有被指派记录）：\
                     不知道换掉的是谁，就说不清把职责交给谁"
                .to_string(),
        };
    };
    // 修订号没变就不是「新约定」，差量为空的改组会让代次白走一号。
    if input.next_revision == input.current_revision {
        return ReorgOutcome::Blocked {
            reason: format!(
                "新修订号与当前相同（{}）：移交必须产生新修订，否则是空差量",
                input.current_revision
            ),
        };
    }
    let chosen = match choose(
        &input.candidates,
        &input.required_capabilities,
        &input.scope,
        Some(incumbent.as_str()),
    ) {
        Ok(chosen) => chosen,
        Err(reason) => {
            return if input.allow_release {
                release(input, incumbent)
            } else {
                ReorgOutcome::Blocked {
                    reason: format!(
                        "移交未成立：{reason}；未允许释放 {}，不提交一个无效移交",
                        input.package_id
                    ),
                }
            };
        }
    };

    let changes = vec![PlanChange::NewWorkPackageRevision {
        package_id: input.package_id.clone(),
        revision: input.next_revision.clone(),
    }];
    if let Some(reason) = veto(&changes, input.in_flight_runs) {
        return ReorgOutcome::Blocked { reason };
    }
    ReorgOutcome::Changes(ReorgDelta {
        kind: DeltaKind::Transfer,
        assignee: Some(chosen.principal_id.clone()),
        previous_assignee: Some(incumbent.clone()),
        changes,
        note: format!(
            "{} 由 {} 移交到 {}，产生新修订 {}",
            input.package_id, incumbent, chosen.principal_id, input.next_revision
        ),
    })
}

/// 增援：拆出新工作包，在途有 Run 时叠加 `NewRun` 承接新图。
fn reinforce(input: &ReorgInput) -> ReorgOutcome {
    let Some(new_package) = input.reinforcement_package.as_ref() else {
        return ReorgOutcome::Blocked {
            reason: "容量不足且没有可拆分的新工作包：换人做不完，拆包又无余量".to_string(),
        };
    };
    let chosen = match choose(
        &input.candidates,
        &input.required_capabilities,
        &input.scope,
        None,
    ) {
        Ok(chosen) => chosen,
        Err(reason) => {
            return ReorgOutcome::Blocked {
                reason: format!("增援未成立：{reason}（新包 {new_package}）"),
            };
        }
    };

    let mut changes = vec![PlanChange::NewWorkPackageRevision {
        package_id: new_package.clone(),
        revision: input.next_revision.clone(),
    }];
    if input.in_flight_runs > 0 {
        changes.push(PlanChange::NewRun {
            revision: input.next_revision.clone(),
        });
    }
    if let Some(reason) = veto(&changes, input.in_flight_runs) {
        return ReorgOutcome::Blocked { reason };
    }
    // 增援不动现任，所以现任判不了也不影响这一次差量；但**说明里**不能编一个承担者出来。
    let remaining = match input.current_assignee.known() {
        Some(incumbent) => format!("原包 {} 仍由 {incumbent} 负责", input.package_id),
        None => format!(
            "原包 {} 的现任不变（库里既没有认领也没有指派记录，说不出是谁）",
            input.package_id
        ),
    };
    ReorgOutcome::Changes(ReorgDelta {
        kind: DeltaKind::Reinforcement,
        assignee: Some(chosen.principal_id.clone()),
        previous_assignee: None,
        changes,
        note: format!(
            "新增 {new_package}（修订 {}）分担容量，承担者 {}；{remaining}",
            input.next_revision, chosen.principal_id
        ),
    })
}

/// 释放：撤下职责并撤销临时授权。`incumbent` 由 `transfer` 判过，不在这里重新解释。
fn release(input: &ReorgInput, incumbent: &str) -> ReorgOutcome {
    let changes = vec![PlanChange::Release {
        package_id: input.package_id.clone(),
        revoked_grants: input.temporary_grants.clone(),
    }];
    if let Some(reason) = veto(&changes, input.in_flight_runs) {
        return ReorgOutcome::Blocked { reason };
    }
    ReorgOutcome::Changes(ReorgDelta {
        kind: DeltaKind::Release,
        assignee: None,
        previous_assignee: Some(incumbent.to_string()),
        changes,
        note: format!(
            "{} 释放并撤销 {} 条临时授权；这份职责不再有人承担",
            input.package_id,
            input.temporary_grants.len()
        ),
    })
}

/// 逐条走 `apply_change`：既有规则说不行，规划就拿不到「已规划」的结论。
fn veto(changes: &[PlanChange], in_flight_runs: usize) -> Option<String> {
    for change in changes {
        if let PlanChangeOutcome::Rejected { reason } = apply_change(change, in_flight_runs) {
            return Some(reason);
        }
    }
    None
}

// ---------------------------------------------------------------------------
// 会话隔离
// ---------------------------------------------------------------------------

/// 调度资源键。缺一项就可能把两个不同项目的工作塞进同一会话。
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
pub struct SessionKey {
    pub company: String,
    pub project: String,
    /// 目标身份（Issue/工作包）。
    pub target: String,
    /// 工作类别（实现/复核/答疑…）。
    pub work_kind: String,
    /// 执行身份：同一个 Agent 在不同项目里是不同的执行上下文。
    pub execution_identity: String,
    /// 委任身份：负责人/顾问，影响可做的事。
    pub delegation_identity: String,
}

impl SessionKey {
    pub fn new(
        company: &str,
        project: &str,
        target: &str,
        work_kind: &str,
        execution_identity: &str,
        delegation_identity: &str,
    ) -> Self {
        Self {
            company: company.to_string(),
            project: project.to_string(),
            target: target.to_string(),
            work_kind: work_kind.to_string(),
            execution_identity: execution_identity.to_string(),
            delegation_identity: delegation_identity.to_string(),
        }
    }

    pub fn id(&self) -> String {
        let material = format!(
            "{}|{}|{}|{}|{}|{}",
            self.company,
            self.project,
            self.target,
            self.work_kind,
            self.execution_identity,
            self.delegation_identity
        );
        format!("sess-{}", &sha256_hex(material.as_bytes())[..16])
    }
}

/// 并发上限：按 (agent, project) 分开算，共享 Agent 另有全局上限。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ConcurrencyLimits {
    pub per_project: u32,
    pub global_per_agent: u32,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ConcurrencyVerdict {
    pub allowed: bool,
    pub reason: String,
}

/// 校验一次调度是否超限。`running_in_project` 与 `running_global` 是当前占用。
pub fn check_concurrency(
    limits: &ConcurrencyLimits,
    running_in_project: u32,
    running_global: u32,
) -> ConcurrencyVerdict {
    if running_in_project >= limits.per_project {
        return ConcurrencyVerdict {
            allowed: false,
            reason: format!(
                "该项目内已占 {} / {}",
                running_in_project, limits.per_project
            ),
        };
    }
    if running_global >= limits.global_per_agent {
        return ConcurrencyVerdict {
            allowed: false,
            reason: format!(
                "该 Agent 全局已占 {} / {}",
                running_global, limits.global_per_agent
            ),
        };
    }
    ConcurrencyVerdict {
        allowed: true,
        reason: "在限额内".to_string(),
    }
}

// ---------------------------------------------------------------------------
// 答疑路由与协作建议
// ---------------------------------------------------------------------------

/// 一次答疑的副作用。全部 false 是默认，也是唯一允许"只路由"的情况。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Effects {
    pub dispatch: bool,
    pub permission_change: bool,
    pub acceptance_change: bool,
}

impl Effects {
    pub const fn none() -> Self {
        Self {
            dispatch: false,
            permission_change: false,
            acceptance_change: false,
        }
    }

    pub fn is_pure_routing(&self) -> bool {
        !self.dispatch && !self.permission_change && !self.acceptance_change
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RouteOutcome {
    Routed {
        to: Option<String>,
        effects: Effects,
    },
    /// 问题实质在改需求/权限/验收：必须走各自修订或授权流程。
    RequiresRevision { why: String },
}

/// 按职责路由答疑。问题本身若改变需求、权限或验收，返回 `RequiresRevision`。
pub fn route_question(
    question: &str,
    changes_requirements: bool,
    roster: &[(String, String)],
) -> RouteOutcome {
    if changes_requirements {
        return RouteOutcome::RequiresRevision {
            why: "该问题实质在改需求/权限/验收：不能靠答疑解决，须走修订或授权".to_string(),
        };
    }
    let to = roster
        .iter()
        .find(|(_, duty)| !duty.is_empty() && question.contains(duty.as_str()))
        .map(|(agent, _)| agent.clone());
    RouteOutcome::Routed {
        to,
        effects: Effects::none(),
    }
}

/// 协作建议的依据。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AdvisoryBasis {
    pub suggestion_id: String,
    /// 谁提的：模型建议还是确定性规则。
    pub author: String,
    pub kind: BasisKind,
    /// 依据文本（模型必须给出，否则不能进图）。
    pub basis: String,
    pub triggering_revision: String,
    pub risk: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BasisKind {
    Deterministic,
    ModelSuggested,
}

/// 建议里的关系状态。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RelationState {
    Confirmed,
    Unknown,
}

/// 一条并行建议。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ParallelSuggestion {
    pub basis: AdvisoryBasis,
    pub left: String,
    pub right: String,
    pub relation: RelationState,
}

/// 建议是否可进执行图。无依据、或关系未知，都不能。
pub fn admit_suggestion(suggestion: &ParallelSuggestion) -> Result<(), GraphProblem> {
    if suggestion.basis.basis.trim().is_empty() {
        return Err(GraphProblem::UnconfirmedRelation {
            from: suggestion.left.clone(),
            to: suggestion.right.clone(),
        });
    }
    match suggestion.relation {
        RelationState::Confirmed => Ok(()),
        RelationState::Unknown => Err(GraphProblem::UnconfirmedRelation {
            from: suggestion.left.clone(),
            to: suggestion.right.clone(),
        }),
    }
}

// ---------------------------------------------------------------------------
// 测试
// ---------------------------------------------------------------------------

#[cfg(test)]
mod tests {
    use super::*;

    fn grant() -> Grant {
        Grant {
            company: "c1".to_string(),
            project: "p1".to_string(),
            scopes: vec!["pkg-a".to_string()],
        }
    }

    fn inputs(edges: Vec<(&str, &str)>) -> PlanInputs {
        PlanInputs {
            spec_commit: "abc123".to_string(),
            task_map_digest: "sha256:taskmap".to_string(),
            work_package_revisions: vec!["wpr-1".to_string(), "wpr-2".to_string()],
            edges: edges
                .into_iter()
                .map(|(a, b)| (a.to_string(), b.to_string()))
                .collect(),
            deliverables: vec!["可运行的增量".to_string()],
            risks: vec!["共享 schema 冲突".to_string()],
        }
    }

    fn item(id: &str, requirement: &str, assignee: &str) -> PlanItem {
        PlanItem {
            package_id: id.to_string(),
            requirements: vec![requirement.to_string()],
            assignee: assignee.to_string(),
            claims: Vec::new(),
        }
    }

    fn admission<'a>(
        requirements: &'a [String],
        confirmed: &'a BTreeSet<(String, String)>,
    ) -> Admission<'a> {
        Admission {
            known_requirements: requirements,
            confirmed_edges: confirmed,
        }
    }

    #[test]
    fn plain_question_is_routed_without_side_effects() {
        let roster = vec![
            ("agent-api".to_string(), "接口".to_string()),
            ("agent-db".to_string(), "数据库".to_string()),
        ];
        match route_question("这个接口的配额字段怎么用", false, &roster) {
            RouteOutcome::Routed { to, effects } => {
                assert_eq!(to.as_deref(), Some("agent-api"));
                assert!(
                    effects.is_pure_routing(),
                    "答疑不得产生派发/权限/验收副作用"
                );
            }
            other => panic!("应为纯路由，实际 {other:?}"),
        }
    }

    #[test]
    fn question_that_changes_scope_requires_a_revision() {
        match route_question("能不能把配额上限改成不限制", true, &[]) {
            RouteOutcome::RequiresRevision { why } => {
                assert!(why.contains("修订或授权"), "实际 {why}");
            }
            other => panic!("应要求走修订，实际 {other:?}"),
        }
    }

    #[test]
    fn advisor_dispatch_commands_are_rejected_while_candidates_survive() {
        let advisor = Actor::advisor("agent-x");
        let mut submission = submit(
            &advisor,
            "prop-1",
            inputs(vec![]),
            vec![item("pkg-a", "req-1", "agent-y")],
        );
        let rejected = apply_commands(
            &advisor,
            "c1",
            "p1",
            &mut submission,
            vec![PlanCommand::Assign {
                package_id: "pkg-a".to_string(),
                assignee: "agent-y".to_string(),
                scope: "pkg-a".to_string(),
            }],
        );
        assert_eq!(rejected.len(), 1);
        assert!(rejected[0].reason.contains("只能提交候选"));
        assert_eq!(submission.items.len(), 1, "候选部分必须保留");
        assert!(submission.accepted_commands.is_empty());
        assert!(!submission.eligible_for_revision, "顾问不能形成修订");
    }

    #[test]
    fn owner_can_assign_only_inside_the_grant() {
        let owner = Actor::owner("owner-1", grant());
        let mut submission = submit(
            &owner,
            "prop-2",
            inputs(vec![]),
            vec![item("pkg-a", "req-1", ""), item("pkg-b", "req-2", "")],
        );
        let rejected = apply_commands(
            &owner,
            "c1",
            "p1",
            &mut submission,
            vec![
                PlanCommand::Assign {
                    package_id: "pkg-a".to_string(),
                    assignee: "agent-y".to_string(),
                    scope: "pkg-a".to_string(),
                },
                PlanCommand::Assign {
                    package_id: "pkg-b".to_string(),
                    assignee: "agent-z".to_string(),
                    scope: "pkg-b".to_string(),
                },
            ],
        );
        assert_eq!(submission.accepted_commands.len(), 1);
        assert_eq!(rejected.len(), 1);
        assert!(rejected[0].reason.contains("不在 Grant 范围内"));
        assert_eq!(submission.items[0].assignee, "agent-y");
        assert_eq!(submission.items[1].assignee, "", "越权的安排不生效");
    }

    #[test]
    fn cycle_graph_is_rejected_and_produces_no_ready_items() {
        let owner = Actor::owner("owner-1", grant());
        let requirements = vec!["req-1".to_string()];
        let confirmed: BTreeSet<(String, String)> = [
            ("pkg-a".to_string(), "pkg-b".to_string()),
            ("pkg-b".to_string(), "pkg-a".to_string()),
        ]
        .into_iter()
        .collect();
        let submission = submit(
            &owner,
            "prop-3",
            inputs(vec![("pkg-a", "pkg-b"), ("pkg-b", "pkg-a")]),
            vec![item("pkg-a", "req-1", "agent-y")],
        );
        let problems = admit(
            &owner,
            "c1",
            "p1",
            &submission.items,
            &submission.inputs,
            &admission(&requirements, &confirmed),
        );
        assert!(
            problems.iter().any(|p| matches!(p, GraphProblem::Cycle(_))),
            "成环必须被拒，实际 {problems:?}"
        );
        assert!(
            revise(
                &owner,
                "c1",
                "p1",
                &submission,
                &admission(&requirements, &confirmed),
                1
            )
            .is_err()
        );
    }

    #[test]
    fn graph_missing_requirement_mapping_is_rejected() {
        let owner = Actor::owner("owner-1", grant());
        let requirements = vec!["req-1".to_string(), "req-2".to_string()];
        let confirmed: BTreeSet<(String, String)> = BTreeSet::new();
        let submission = submit(
            &owner,
            "prop-4",
            inputs(vec![]),
            vec![item("pkg-a", "req-1", "agent-y")],
        );
        let problems = admit(
            &owner,
            "c1",
            "p1",
            &submission.items,
            &submission.inputs,
            &admission(&requirements, &confirmed),
        );
        assert!(
            problems
                .iter()
                .any(|p| matches!(p, GraphProblem::UnmappedRequirement(id) if id == "req-2")),
            "未覆盖的需求要报，实际 {problems:?}"
        );
    }

    #[test]
    fn shared_resource_conflict_blocks_admission() {
        let owner = Actor::owner("owner-1", grant());
        let requirements = vec!["req-1".to_string()];
        let confirmed: BTreeSet<(String, String)> = BTreeSet::new();
        let mut a = item("pkg-a", "req-1", "agent-y");
        let mut b = item("pkg-b", "req-1", "agent-z");
        a.claims = vec![SharedClaim::new(SharedKind::ApiSchema, "quota.v2", "pkg-a")];
        b.claims = vec![SharedClaim::new(SharedKind::ApiSchema, "quota.v2", "pkg-b")];
        let submission = submit(&owner, "prop-5", inputs(vec![]), vec![a, b]);
        let problems = admit(
            &owner,
            "c1",
            "p1",
            &submission.items,
            &submission.inputs,
            &admission(&requirements, &confirmed),
        );
        assert!(
            problems
                .iter()
                .any(|p| matches!(p, GraphProblem::SharedConflict { .. })),
            "共享 schema 冲突要报，实际 {problems:?}"
        );
    }

    #[test]
    fn ready_queue_comes_from_the_accepted_graph_not_natural_language() {
        // 这里只测图语义，用覆盖全部工作包的 Grant 排除权限干扰。
        let owner = Actor::owner(
            "owner-1",
            Grant {
                company: "c1".to_string(),
                project: "p1".to_string(),
                scopes: Vec::new(),
            },
        );
        let requirements = vec!["req-1".to_string()];
        let mut confirmed: BTreeSet<(String, String)> = BTreeSet::new();
        confirmed.insert(("pkg-b".to_string(), "pkg-a".to_string()));
        let submission = submit(
            &owner,
            "prop-6",
            inputs(vec![("pkg-b", "pkg-a")]),
            vec![
                item("pkg-a", "req-1", "agent-y"),
                item("pkg-b", "req-1", "agent-z"),
            ],
        );
        let revision = revise(
            &owner,
            "c1",
            "p1",
            &submission,
            &admission(&requirements, &confirmed),
            2,
        )
        .expect("应形成修订");

        // pkg-b 依赖 pkg-a：a 未完成时只有 a 在 Ready。
        let ready = ready_set(&revision, &submission.inputs.edges, &BTreeSet::new());
        assert_eq!(ready, vec!["pkg-a".to_string()]);
        let mut completed = BTreeSet::new();
        completed.insert("pkg-a".to_string());
        let ready = ready_set(&revision, &submission.inputs.edges, &completed);
        assert_eq!(ready, vec!["pkg-b".to_string()]);
    }

    #[test]
    fn in_flight_run_blocks_in_place_edit() {
        let outcome = apply_change(
            &PlanChange::InPlace {
                new_edges: vec![("pkg-a".to_string(), "pkg-b".to_string())],
            },
            2,
        );
        match outcome {
            PlanChangeOutcome::Rejected { reason } => {
                assert!(reason.contains("2 个在途 Run"), "实际 {reason}");
                assert!(reason.contains("新开 Run"));
            }
            other => panic!("在途 Run 存在时就地改图应被拒，实际 {other:?}"),
        }

        // 显式暂停/新 Run 是允许的路径。
        assert!(matches!(
            apply_change(&PlanChange::PauseThenChange { new_edges: vec![] }, 2),
            PlanChangeOutcome::Applied { .. }
        ));
        assert!(matches!(
            apply_change(
                &PlanChange::NewRun {
                    revision: "plan-v2".to_string()
                },
                2
            ),
            PlanChangeOutcome::Applied { .. }
        ));
    }

    #[test]
    fn new_input_creates_a_work_package_revision_instead_of_history_rewrite() {
        match apply_change(
            &PlanChange::NewWorkPackageRevision {
                package_id: "pkg-a".to_string(),
                revision: "wpr-3".to_string(),
            },
            1,
        ) {
            PlanChangeOutcome::Applied { note } => {
                assert!(note.contains("历史约定不改写"), "实际 {note}");
            }
            other => panic!("{other:?}"),
        }
    }

    #[test]
    fn same_agent_in_two_projects_gets_distinct_sessions_and_separate_limits() {
        let a = SessionKey::new(
            "c1",
            "p1",
            "issue-1",
            "implement",
            "agent-shared",
            "owner-1",
        );
        let b = SessionKey::new(
            "c1",
            "p2",
            "issue-2",
            "implement",
            "agent-shared",
            "owner-1",
        );
        assert_ne!(a.id(), b.id(), "跨项目不得合并到同一会话");

        // 同一个键重复构造必须稳定（否则每次调度都新建会话）。
        let a2 = SessionKey::new(
            "c1",
            "p1",
            "issue-1",
            "implement",
            "agent-shared",
            "owner-1",
        );
        assert_eq!(a.id(), a2.id());

        // 工作类别不同也不能共用一个会话。
        let review = SessionKey::new("c1", "p1", "issue-1", "review", "agent-shared", "owner-1");
        assert_ne!(a.id(), review.id());

        // 并发分别计算：项目内满了，但全局没满。
        let limits = ConcurrencyLimits {
            per_project: 2,
            global_per_agent: 5,
        };
        assert!(!check_concurrency(&limits, 2, 2).allowed);
        assert!(check_concurrency(&limits, 0, 4).allowed);
        assert!(!check_concurrency(&limits, 0, 5).allowed);
    }

    #[test]
    fn unfounded_parallel_suggestion_is_not_admitted() {
        let suggestion = ParallelSuggestion {
            basis: AdvisoryBasis {
                suggestion_id: "sug-1".to_string(),
                author: "model".to_string(),
                kind: BasisKind::ModelSuggested,
                basis: String::new(),
                triggering_revision: "plan-1".to_string(),
                risk: "可能冲突".to_string(),
            },
            left: "pkg-a".to_string(),
            right: "pkg-b".to_string(),
            relation: RelationState::Unknown,
        };
        assert!(matches!(
            admit_suggestion(&suggestion),
            Err(GraphProblem::UnconfirmedRelation { .. })
        ));

        let mut confirmed = suggestion.clone();
        confirmed.relation = RelationState::Confirmed;
        confirmed.basis.basis = "两个包只改各自模块，无共享资源".to_string();
        assert!(admit_suggestion(&confirmed).is_ok());
    }

    #[test]
    fn unconfirmed_edges_cannot_be_used_for_admission() {
        let owner = Actor::owner("owner-1", grant());
        let requirements = vec!["req-1".to_string()];
        let confirmed: BTreeSet<(String, String)> = BTreeSet::new();
        let submission = submit(
            &owner,
            "prop-7",
            inputs(vec![("pkg-b", "pkg-a")]),
            vec![item("pkg-a", "req-1", "agent-y")],
        );
        let problems = admit(
            &owner,
            "c1",
            "p1",
            &submission.items,
            &submission.inputs,
            &admission(&requirements, &confirmed),
        );
        assert!(
            problems
                .iter()
                .any(|p| matches!(p, GraphProblem::UnconfirmedRelation { .. })),
            "未确认的关系不能当准入依据，实际 {problems:?}"
        );
    }

    #[test]
    fn plan_revision_records_basis_trigger_and_risk() {
        let owner = Actor::owner("owner-1", grant());
        let requirements = vec!["req-1".to_string()];
        let confirmed: BTreeSet<(String, String)> = BTreeSet::new();
        let inputs = inputs(vec![]);
        let digest = inputs.digest();
        let submission = submit(
            &owner,
            "prop-8",
            inputs,
            vec![item("pkg-a", "req-1", "agent-y")],
        );
        let revision = revise(
            &owner,
            "c1",
            "p1",
            &submission,
            &admission(&requirements, &confirmed),
            9,
        )
        .unwrap();
        assert_eq!(revision.inputs_digest, digest);
        assert_eq!(revision.accepted_by, "owner-1");
        assert_eq!(revision.accepted_at_ms, 9);
        assert!(revision.revision_id.starts_with("plan-"));
        // 风险与成果要求进 digest：改了其中任一，修订就不同。
        let mut altered = submission.inputs.clone();
        altered.risks.push("新增风险".to_string());
        assert_ne!(altered.digest(), digest);
    }

    #[test]
    fn advisor_cannot_form_a_plan_revision_even_with_a_clean_graph() {
        let advisor = Actor::advisor("agent-x");
        let requirements = vec!["req-1".to_string()];
        let confirmed: BTreeSet<(String, String)> = BTreeSet::new();
        let submission = submit(
            &advisor,
            "prop-9",
            inputs(vec![]),
            vec![item("pkg-a", "req-1", "agent-y")],
        );
        let problems = admit(
            &advisor,
            "c1",
            "p1",
            &submission.items,
            &submission.inputs,
            &admission(&requirements, &confirmed),
        );
        assert!(problems.contains(&GraphProblem::NotAnOwner));
    }

    // --- P9 组织调整规划：五差量映射（design D10） ---

    fn assessment(next: NextAction) -> Assessment {
        Assessment {
            trigger: crate::domain::TriggerReason::Manual,
            impact: crate::domain::ImpactScope {
                affected: Vec::new(),
            },
            standing: crate::domain::IncumbentStanding::Undetermined {
                missing: Vec::new(),
            },
            wiring: next.wiring(),
            next,
            basis: Vec::new(),
        }
    }

    fn candidate(id: &str) -> ReorgCandidate {
        ReorgCandidate {
            principal_id: id.to_string(),
            capabilities: Fact::Known(vec!["rust".to_string()]),
            granted_scopes: Fact::Known(vec!["pkg-a".to_string()]),
            capacity_available: Fact::Known(true),
            independent: Fact::Known(true),
        }
    }

    fn reorg_input() -> ReorgInput {
        ReorgInput {
            package_id: "pkg-a".to_string(),
            current_assignee: Fact::Known("agent-old".to_string()),
            current_revision: "pkg-a-r1".to_string(),
            next_revision: "pkg-a-r2".to_string(),
            required_capabilities: vec!["rust".to_string()],
            scope: "pkg-a".to_string(),
            candidates: vec![
                candidate("agent-old"),
                candidate("agent-b"),
                candidate("agent-a"),
            ],
            reinforcement_package: Some("pkg-a2".to_string()),
            temporary_grants: vec!["grant-temp-1".to_string()],
            allow_release: false,
            in_flight_runs: 0,
        }
    }

    fn adjustment(unmet: UnmetCondition) -> Assessment {
        assessment(NextAction::RequestAdjustment { unmet })
    }

    #[test]
    fn no_adjustment_request_means_no_delta_and_no_generation_bump() {
        for next in [
            NextAction::DirectHandle,
            NextAction::LocalRevalidate {
                scope: crate::domain::RevalidationScope::Package,
            },
        ] {
            let outcome = ReorgPlan::plan(&assessment(next), &reorg_input());
            match outcome {
                ReorgOutcome::Continue { note } => assert!(note.contains("代次")),
                other => panic!("不应产生差量：{other:?}"),
            }
        }
    }

    #[test]
    fn pending_blocks_instead_of_inventing_a_delta() {
        let outcome = ReorgPlan::plan(&assessment(NextAction::Pending), &reorg_input());
        assert!(matches!(outcome, ReorgOutcome::Blocked { .. }));
        if let ReorgOutcome::Blocked { reason } = outcome {
            assert!(!reason.is_empty());
        }
    }

    #[test]
    fn unwired_assessment_branches_block_rather_than_fake_changes() {
        let branches = [
            NextAction::GatherEvidence {
                missing: Vec::new(),
            },
            NextAction::Pause {
                reason: "外部依赖不可用".to_string(),
            },
        ];
        for next in branches {
            assert!(
                matches!(
                    ReorgPlan::plan(&assessment(next), &reorg_input()),
                    ReorgOutcome::Blocked { .. }
                ),
                "未接线分支不应产生差量"
            );
        }
    }

    #[test]
    fn capability_gap_transfers_to_the_first_eligible_candidate_by_id() {
        let outcome = ReorgPlan::plan(&adjustment(UnmetCondition::Capability), &reorg_input());
        let ReorgOutcome::Changes(delta) = outcome else {
            panic!("应给出移交差量");
        };
        assert_eq!(delta.kind, DeltaKind::Transfer);
        // 现任不参与竞争，其余按字典序取第一个：agent-a 先于 agent-b。
        assert_eq!(delta.assignee.as_deref(), Some("agent-a"));
        assert_eq!(delta.previous_assignee.as_deref(), Some("agent-old"));
        assert_eq!(
            delta.changes,
            vec![PlanChange::NewWorkPackageRevision {
                package_id: "pkg-a".to_string(),
                revision: "pkg-a-r2".to_string(),
            }]
        );
        assert!(delta.note.contains("agent-a"));
    }

    #[test]
    fn incumbent_alone_is_not_a_transfer() {
        let mut input = reorg_input();
        input.candidates = vec![candidate("agent-old")];
        let outcome = ReorgPlan::plan(&adjustment(UnmetCondition::Authorization), &input);
        // 只剩现任自己：不能把「原班人马」记成一次移交。
        assert!(matches!(outcome, ReorgOutcome::Blocked { .. }));
    }

    #[test]
    fn release_happens_only_when_explicitly_allowed() {
        let mut input = reorg_input();
        input.candidates = Vec::new();

        let blocked = ReorgPlan::plan(&adjustment(UnmetCondition::IncumbentLost), &input);
        assert!(matches!(blocked, ReorgOutcome::Blocked { .. }));

        input.allow_release = true;
        let released = ReorgPlan::plan(&adjustment(UnmetCondition::IncumbentLost), &input);
        let ReorgOutcome::Changes(delta) = released else {
            panic!("允许释放时应给出释放差量");
        };
        assert_eq!(delta.kind, DeltaKind::Release);
        assert_eq!(delta.previous_assignee.as_deref(), Some("agent-old"));
        assert_eq!(
            delta.changes,
            vec![PlanChange::Release {
                package_id: "pkg-a".to_string(),
                revoked_grants: vec!["grant-temp-1".to_string()],
            }]
        );
    }

    #[test]
    fn release_with_in_flight_runs_is_vetoed_by_apply_change() {
        let mut input = reorg_input();
        input.candidates = Vec::new();
        input.allow_release = true;
        input.in_flight_runs = 2;

        let outcome = ReorgPlan::plan(&adjustment(UnmetCondition::IncumbentLost), &input);
        let ReorgOutcome::Blocked { reason } = outcome else {
            panic!("在途 Run 存在时释放必须被拒");
        };
        assert!(reason.contains("在途"));
    }

    #[test]
    fn capacity_gap_reinforces_with_a_new_package_and_a_run() {
        let mut input = reorg_input();
        input.in_flight_runs = 1;

        let outcome = ReorgPlan::plan(&adjustment(UnmetCondition::Capacity), &input);
        let ReorgOutcome::Changes(delta) = outcome else {
            panic!("容量不足应拆包增援");
        };
        assert_eq!(delta.kind, DeltaKind::Reinforcement);
        assert_eq!(
            delta.changes,
            vec![
                PlanChange::NewWorkPackageRevision {
                    package_id: "pkg-a2".to_string(),
                    revision: "pkg-a-r2".to_string(),
                },
                PlanChange::NewRun {
                    revision: "pkg-a-r2".to_string(),
                },
            ]
        );
    }

    #[test]
    fn capacity_gap_without_spare_package_blocks() {
        let mut input = reorg_input();
        input.reinforcement_package = None;
        assert!(matches!(
            ReorgPlan::plan(&adjustment(UnmetCondition::Capacity), &input),
            ReorgOutcome::Blocked { .. }
        ));
    }

    #[test]
    fn unchanged_revision_number_is_an_empty_delta() {
        let mut input = reorg_input();
        input.next_revision = input.current_revision.clone();
        let outcome = ReorgPlan::plan(&adjustment(UnmetCondition::Capability), &input);
        // 号没变 = 没有新约定，代次不该白走一号。
        assert!(matches!(outcome, ReorgOutcome::Blocked { .. }));
    }

    #[test]
    fn budget_never_becomes_a_regroup_delta() {
        let outcome = ReorgPlan::plan(&adjustment(UnmetCondition::Budget), &reorg_input());
        let ReorgOutcome::Blocked { reason } = outcome else {
            panic!("预算不足不应产生改组差量");
        };
        assert!(reason.contains("预算"));
    }

    #[test]
    fn planning_is_deterministic() {
        let first = ReorgPlan::plan(&adjustment(UnmetCondition::Capability), &reorg_input());
        let second = ReorgPlan::plan(&adjustment(UnmetCondition::Capability), &reorg_input());
        assert_eq!(first, second);
    }

    // --- 三态候选：判不了与不合格是两句话（design D21） ---

    #[test]
    fn an_undetermined_candidate_is_not_reported_as_ineligible() {
        let mut input = reorg_input();
        // 只剩两个候选：一个授权判不了、一个容量判不了（都没有「不满足」的记录）。
        let mut first = candidate("agent-a");
        first.granted_scopes = Fact::Missing;
        let mut second = candidate("agent-b");
        second.capacity_available = Fact::Unknown;
        input.candidates = vec![first, second];

        let ReorgOutcome::Blocked { reason } =
            ReorgPlan::plan(&adjustment(UnmetCondition::Capability), &input)
        else {
            panic!("判不了不能变成一次移交");
        };
        assert!(reason.contains("判不了"), "回话要点明判不了：{reason}");
        assert!(reason.contains("authorization"), "要说缺哪一项：{reason}");
        assert!(reason.contains("capacity"), "两个缺口都要出现：{reason}");
        assert!(
            !reason.contains("都明确不合格"),
            "没有一个人被判定不合格，不能说「都不合格」：{reason}"
        );
    }

    #[test]
    fn a_confirmed_candidate_is_chosen_even_when_others_are_undetermined() {
        let mut input = reorg_input();
        let mut undetermined = candidate("agent-a");
        undetermined.independent = Fact::Missing;
        input.candidates = vec![undetermined, candidate("agent-b")];

        let ReorgOutcome::Changes(delta) =
            ReorgPlan::plan(&adjustment(UnmetCondition::Authorization), &input)
        else {
            panic!("有确认合格的候选时应移交");
        };
        // 字典序第一个够格的是 agent-a，但它判不了；选择规则因此落到 agent-b。
        assert_eq!(delta.assignee.as_deref(), Some("agent-b"));
    }

    #[test]
    fn capability_is_not_checked_when_nothing_is_required() {
        let mut input = reorg_input();
        // 库里没有「主体 → 执行环境」的记录：候选的能力恒为 Missing。
        let mut only = candidate("agent-a");
        only.capabilities = Fact::Missing;
        input.candidates = vec![only];
        input.required_capabilities = Vec::new();

        let ReorgOutcome::Changes(delta) =
            ReorgPlan::plan(&adjustment(UnmetCondition::Authorization), &input)
        else {
            panic!("没有能力要求时，能力判不了不该拦移交");
        };
        assert_eq!(delta.assignee.as_deref(), Some("agent-a"));
    }

    #[test]
    fn capability_requirement_without_a_source_blocks_instead_of_guessing() {
        let mut input = reorg_input();
        let mut only = candidate("agent-a");
        only.capabilities = Fact::Missing;
        input.candidates = vec![only];
        // 能力缺口驱动的移交：要求就是「那个没被覆盖的槽」，必须核。
        input.required_capabilities = vec!["recovery".to_string()];

        let ReorgOutcome::Blocked { reason } =
            ReorgPlan::plan(&adjustment(UnmetCondition::Capability), &input)
        else {
            panic!("能力判不了时，不能把一个没核过的人记成交接人");
        };
        assert!(reason.contains("capability"), "要说缺哪一项：{reason}");
        assert!(reason.contains("判不了"), "回话要点明判不了：{reason}");
    }

    #[test]
    fn a_candidate_that_is_plainly_ineligible_is_still_reported_as_such() {
        let mut input = reorg_input();
        let mut saturated = candidate("agent-a");
        saturated.capacity_available = Fact::Known(false);
        let mut out_of_scope = candidate("agent-b");
        out_of_scope.granted_scopes = Fact::Known(vec!["other-project".to_string()]);
        input.candidates = vec![saturated, out_of_scope];

        let ReorgOutcome::Blocked { reason } =
            ReorgPlan::plan(&adjustment(UnmetCondition::Authorization), &input)
        else {
            panic!("两个候选都明确不合格");
        };
        assert!(reason.contains("2 个候选都明确不合格"), "{reason}");
        assert!(!reason.contains("判不了"), "没有判不了的项：{reason}");
    }

    #[test]
    fn an_unknown_incumbent_blocks_instead_of_transferring_from_nobody() {
        let mut input = reorg_input();
        input.current_assignee = Fact::Missing;
        let ReorgOutcome::Blocked { reason } =
            ReorgPlan::plan(&adjustment(UnmetCondition::Authorization), &input)
        else {
            panic!("不知道换掉的是谁，就不能记一次移交");
        };
        assert!(reason.contains("现任"), "要说清卡在哪：{reason}");
    }

    #[test]
    fn only_request_adjustment_needs_planning() {
        // `coordination_runs.planning_calls` 的口径就建立在这条上：
        // 其余五个分支必须能在**不看候选**的前提下得出结论，于是规划调用次数真的是 0。
        let mut branches = vec![
            NextAction::DirectHandle,
            NextAction::LocalRevalidate {
                scope: crate::domain::RevalidationScope::Package,
            },
            NextAction::Pending,
            NextAction::GatherEvidence {
                missing: Vec::new(),
            },
            NextAction::Pause {
                reason: "外部依赖不可用".to_string(),
            },
        ];
        for next in branches.drain(..) {
            let settled = ReorgPlan::settle_without_planning(&assessment(next.clone()));
            assert!(settled.is_some(), "{} 不需要规划", next.branch_str());
            assert_eq!(
                settled.as_ref(),
                Some(&ReorgPlan::plan(&assessment(next.clone()), &reorg_input())),
                "两条路径必须给出同一个结论"
            );
        }
        let adjust = NextAction::RequestAdjustment {
            unmet: UnmetCondition::Authorization,
        };
        assert!(
            ReorgPlan::settle_without_planning(&assessment(adjust.clone())).is_none(),
            "请求调整必须进规划"
        );
        assert!(matches!(
            ReorgPlan::plan(&assessment(adjust), &reorg_input()),
            ReorgOutcome::Changes(_)
        ));
    }
}
