//! P9 / v1.3.4 §二之一「任务研判」：以**显式事实快照**为输入，输出**一个**下一个可行动作。
//!
//! 为什么是纯函数：§4.1 把研判定为「事务外」的判定，若它与事务提交同处一模块，
//! 「事务外运行」就只剩一句注释。本模块的签名里拿不到 `SqliteStore`、拿不到连接句柄，
//! 也就拿不到时钟与随机数——同一快照两次调用必然得到同一结论（D9 / R4）。
//!
//! 三条判定纪律：
//! 1. **缺失不等于默认值。** 每项事实都能表达「记录不存在」与「记录存在但不足以判定」，
//!    两者都进 `Pending` 并指名缺哪一项，不按默认值猜一个分支。
//! 2. **触发来源不参与判定。** `trigger` 只说明这次研判由什么引发；结论只读事实。
//!    于是「来源说是能力过期、事实说能力满足」时，结论按事实走（局部重验），
//!    而不是按来源直接请求改组。
//! 3. **判定与下游分开记。** `ActionWiring` 说明这个动作的**下游有没有可执行入口**，
//!    与「这一次能不能成功」是两件事。请求调整的下游自 4.5b 起已接线
//!    （`bod coordination regroup`），但它常常给出阻塞结论（候选判不了、候选为空），
//!    那属于数据缺口。所以「知道该改组」仍然不等于「已经改组」——
//!    判断依据是运行记录里的 `commit_outcome`，不是这一格。
//!
//! 不在这里做的事：不写库（`store` 的事）、不数规划调用次数（`coordination_runs` 的事）、
//! 不分配职责（`collaboration_plan` 的事）。

use crate::DomainId;

/// 一条事实的取值。
///
/// 三态而不是 `Option<T>`：`None` 会把「查过、没有这条记录」与「压根没查」混成一件事，
/// 而这两件事对研判的意义完全不同——前者可以落到「待决并指名缺项」，后者只能说明装配有缺陷。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Fact<T> {
    /// 查到了，值可用。
    Known(T),
    /// 记录不存在（例如：该工作包没有任何认领记录）。
    Missing,
    /// 记录存在但不足以判定（未采集完、口径冲突、上游标为不可信）。
    Unknown,
}

impl<T> Fact<T> {
    pub fn known(&self) -> Option<&T> {
        match self {
            Self::Known(value) => Some(value),
            Self::Missing | Self::Unknown => None,
        }
    }

    pub fn is_known(&self) -> bool {
        matches!(self, Self::Known(_))
    }
}

/// 工作包的稳定引用。修订是标识的一部分：研判从不针对「某个包的现在」，只针对一个确定修订。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WorkPackageRef {
    pub issue_uid: DomainId,
    pub revision_id: DomainId,
}

impl WorkPackageRef {
    pub fn new(issue_uid: impl Into<String>, revision_id: impl Into<String>) -> Self {
        Self {
            issue_uid: DomainId::new(issue_uid),
            revision_id: DomainId::new(revision_id),
        }
    }
}

/// 这次研判的**触发原因**。
///
/// 注意：它与 `coordination_runs.trigger_kind`（运行来源）不是同一个字段，只是值域有重叠。
/// 前者回答「为什么现在要研判」，后者回答「这次运行是谁发起的」；一次由定时观察发起的运行，
/// 触发原因可以是「能力声明过期」。**装配方不得为了让两个字段看起来一致而改写事实**：
/// 来源不足以定位原因时用 `Observation` 或 `Manual`，不猜。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum TriggerReason {
    /// 证据修订变化（新观察、新验收、新覆盖结论、回滚）。
    EvidenceChange,
    /// 授权变化（授予、撤权、换人）。
    AuthorizationChange,
    /// 能力声明过期或不再覆盖该工作包。
    CapabilityExpired,
    /// 认领被释放或失效。
    ClaimLost,
    /// 容量压力（并发或配额不足）。
    CapacityPressure,
    /// 依赖被阻塞。
    DependencyBlocked,
    /// 独立性受损（例如要求自我验收）。
    IndependenceConflict,
    /// 人工发起。
    Manual,
    /// 对账结束后的推进。
    Reconcile,
    /// 观察到达，但没有任何证据修订变化。
    Observation,
}

impl TriggerReason {
    pub const ALL: [Self; 10] = [
        Self::EvidenceChange,
        Self::AuthorizationChange,
        Self::CapabilityExpired,
        Self::ClaimLost,
        Self::CapacityPressure,
        Self::DependencyBlocked,
        Self::IndependenceConflict,
        Self::Manual,
        Self::Reconcile,
        Self::Observation,
    ];

    pub fn as_str(self) -> &'static str {
        match self {
            Self::EvidenceChange => "evidence-change",
            Self::AuthorizationChange => "authorization-change",
            Self::CapabilityExpired => "capability-expired",
            Self::ClaimLost => "claim-lost",
            Self::CapacityPressure => "capacity-pressure",
            Self::DependencyBlocked => "dependency-blocked",
            Self::IndependenceConflict => "independence-conflict",
            Self::Manual => "manual",
            Self::Reconcile => "reconcile",
            Self::Observation => "observation",
        }
    }

    pub fn parse(value: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|kind| kind.as_str() == value)
    }
}

/// 认领事实。`Fact::Missing` = 没有认领记录；`Claim { active: false }` = 记录在、但已释放。
/// 两者的处置不同（待决 vs 请求移交），所以不能合成一个「没有认领」。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Claim {
    pub claim_id: DomainId,
    pub claimant: DomainId,
    /// 认领时代的工作包代次。
    pub claimed_generation: u64,
    pub active: bool,
}

impl Claim {
    pub fn label(&self) -> &'static str {
        if self.active { "active" } else { "released" }
    }
}

/// 能力事实：**现任所在的执行环境**是否声明覆盖本工作包所需的执行保证。
///
/// 两个字段选择是刻意的（design D19，取代 D17 时期的 `declaration_revision`）：
/// - **带 `adapter`**：能力不是主体的属性，是执行环境的属性。同一主体换执行环境重跑，
///   旧结论不该继续成立；没有 `adapter` 这句话说不清是「关于谁」的。
/// - **不带 `declaration_revision`**：本库的 `adapter_capabilities` 是 upsert 覆盖，
///   **从来没有留过「第几版声明」**。审计要的是「按哪一次观测判的」，
///   `Sufficient` 带 `observed_at_ms` 就是这个时点；写一个没人能核对的修订号，
///   是把审计做成装饰（与把认领次数当组织代次是同一类错误）。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Capability {
    /// 所需保证全部声明为 supported 且未过期。
    /// `observed_at_ms` 是**判定所用最旧一份依据**的观测时刻：一组声明都成立时，
    /// 结论的可信度受最旧那条限制（含交接等级那条记录）。
    Sufficient {
        adapter: DomainId,
        observed_at_ms: i64,
    },
    /// 所需保证里有一条的声明已过期（`expires_at_ms <= 判定时刻`）。
    Expired { adapter: DomainId, slot: String },
    /// 声明在且未过期，但明确声明不支持某项所需保证。
    Insufficient {
        adapter: DomainId,
        missing_capability: String,
    },
}

impl Capability {
    pub fn label(&self) -> &'static str {
        match self {
            Self::Sufficient { .. } => "sufficient",
            Self::Expired { .. } => "expired",
            Self::Insufficient { .. } => "insufficient",
        }
    }
}

/// 授权事实：现任手上的授权是否允许继续做这个工作包。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum AuthorizationStanding {
    Granted {
        revision: u64,
    },
    Revoked {
        revision: u64,
    },
    /// 授权在，但范围不覆盖该工作包（不是撤权，也不是过期）。
    OutOfScope {
        required: String,
    },
}

impl AuthorizationStanding {
    pub fn label(&self) -> &'static str {
        match self {
            Self::Granted { .. } => "granted",
            Self::Revoked { .. } => "revoked",
            Self::OutOfScope { .. } => "out-of-scope",
        }
    }
}

/// 预算事实：只回答「还够不够继续」，不在这里做预留（`budget_admission` 的职责）。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BudgetStanding {
    Sufficient,
    Exhausted,
}

impl BudgetStanding {
    pub fn label(self) -> &'static str {
        match self {
            Self::Sufficient => "sufficient",
            Self::Exhausted => "exhausted",
        }
    }
}

/// 容量事实。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CapacityStanding {
    Available,
    Saturated,
}

impl CapacityStanding {
    pub fn label(self) -> &'static str {
        match self {
            Self::Available => "available",
            Self::Saturated => "saturated",
        }
    }
}

/// 依赖事实。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum DependencyStanding {
    Clear,
    Blocked { blocker: String },
}

impl DependencyStanding {
    pub fn label(&self) -> &'static str {
        match self {
            Self::Clear => "clear",
            Self::Blocked { .. } => "blocked",
        }
    }
}

/// 独立性事实。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum IndependenceStanding {
    Independent,
    Conflict { reason: String },
}

impl IndependenceStanding {
    pub fn label(&self) -> &'static str {
        match self {
            Self::Independent => "independent",
            Self::Conflict { .. } => "conflict",
        }
    }
}

/// 现任的全部资格事实。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct IncumbentFacts {
    pub claim: Fact<Claim>,
    pub capability: Fact<Capability>,
    pub authorization: Fact<AuthorizationStanding>,
    pub budget: Fact<BudgetStanding>,
    pub capacity: Fact<CapacityStanding>,
    pub dependency: Fact<DependencyStanding>,
    pub independence: Fact<IndependenceStanding>,
}

/// 影响覆盖面：本次研判涉及哪些工作包。
///
/// 空列表不是「只影响当前包」，而是「覆盖范围未知」——那是一条缺失事实，进 `Pending`。
/// 把空当成单包，等于用默认值替装配方补了一个它没做过的判断。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ImpactScope {
    pub affected: Vec<WorkPackageRef>,
}

impl ImpactScope {
    /// 重验范围：只碰一个包时是局部，多包时按组算。
    pub fn revalidation_scope(&self) -> RevalidationScope {
        if self.affected.len() <= 1 {
            RevalidationScope::Package
        } else {
            RevalidationScope::Group
        }
    }
}

/// 重验范围。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RevalidationScope {
    Package,
    Group,
}

impl RevalidationScope {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Package => "package",
            Self::Group => "group",
        }
    }
}

/// 事实快照——研判的**唯一**输入。
///
/// 只有标识、修订、状态枚举与现任资格，没有表、没有连接、没有 `SqliteStore`（D9）。
/// 装配由 `bod-app` 负责：它把散在权限、预算、容量、能力声明、认领、影响评估、
/// 交付跟踪与三证里的事实收成一个值，再交给这里判定。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CoordinationSnapshot {
    pub company_id: DomainId,
    pub project_id: DomainId,
    pub work_group_id: DomainId,
    pub work_package: WorkPackageRef,
    pub trigger: TriggerReason,
    /// 触发这次研判的证据修订（§16 的定位依据）。
    pub evidence_revision: Fact<u64>,
    /// 上一次研判所依据的证据修订。缺失 = 没有历史基线，不是「等于当前修订」。
    pub last_assessed_revision: Fact<u64>,
    /// 当前组织代次（组级，D7）。
    pub generation: Fact<u64>,
    pub incumbent: IncumbentFacts,
    pub impact: ImpactScope,
}

/// 缺的是哪一项事实。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MissingReason {
    /// 查过，没有这条记录。
    RecordMissing,
    /// 记录在，但不足以判定。
    Unjudgeable,
}

impl MissingReason {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::RecordMissing => "record-missing",
            Self::Unjudgeable => "unjudgeable",
        }
    }
}

fn missing(field: &'static str, reason: MissingReason) -> MissingFact {
    MissingFact { field, reason }
}

/// 一条缺失事实。`field` 用快照字段名，读日志的人能直接回到装配处补数据。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct MissingFact {
    pub field: &'static str,
    pub reason: MissingReason,
}

impl MissingFact {
    pub fn render(self) -> String {
        format!("{}（{}）", self.field, self.reason.as_str())
    }
}

/// 哪一类执行条件不满足。规格要求「MUST 给出是哪一类」，所以这里逐类列，不用笼统的「需要改组」。
///
/// 前五项（能力 / 授权 / 独立性 / 容量 / 依赖）是规格点名的**可请求调整**的类别；
/// `IncumbentLost` 是「没有现任」，移交是它的处理方式；`Budget` 只用来解释待决，
/// **不构成请求调整的理由**——改组只改分工、不改预算归属，把预算不足说成「该改组」
/// 会让人去改一件改不好的事。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum UnmetCondition {
    /// 没有现任（认领已释放）。
    IncumbentLost,
    /// 能力不满足：过期或声明不覆盖。
    Capability,
    /// 授权不满足：已撤或范围不覆盖。
    Authorization,
    /// 独立性受损。
    Independence,
    /// 容量不足。
    Capacity,
    /// 依赖阻塞。
    Dependency,
    /// 预算不足：归 `budget_admission` 裁决，研判只如实报待决。
    Budget,
}

impl UnmetCondition {
    pub fn as_str(&self) -> &'static str {
        match self {
            Self::IncumbentLost => "incumbent-lost",
            Self::Capability => "capability",
            Self::Authorization => "authorization",
            Self::Independence => "independence",
            Self::Capacity => "capacity",
            Self::Dependency => "dependency",
            Self::Budget => "budget",
        }
    }

    /// 这一类别是否属于「现分工不满足执行条件」——即是否可请求调整。
    ///
    /// 排除 `Budget` 是刻意的：改组不改变预算归属（规格「移交只改分工，不改预算归属」），
    /// 所以预算不足不是改组的理由。用一张表而不是散在分支里的 `matches!`，
    /// 是为了让「哪几类可以请求调整」只有一处可读。
    pub fn justifies_regroup(&self) -> bool {
        !matches!(self, Self::Budget)
    }
}

/// 现任资格。三态：够格 / 不够格（附类别）/ 判不了（附缺项）。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum IncumbentStanding {
    Eligible {
        claimant: DomainId,
        claim_id: DomainId,
    },
    NotEligible {
        claimant: Option<DomainId>,
        unmet: UnmetCondition,
    },
    Undetermined {
        missing: Vec<MissingFact>,
    },
}

/// 下一个可行动作——**只有一个**。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum NextAction {
    /// 直接处理：现任适格，且没有新证据需要重验。
    DirectHandle,
    /// 局部重验：现任适格，但证据修订相对于上次研判变了（或无基线）。
    LocalRevalidate { scope: RevalidationScope },
    /// 待决：依据不足，需要人或有权限的主体决定。
    Pending,
    /// 补证：判定条件未落——`assess` 永远不会返回它。
    GatherEvidence { missing: Vec<MissingFact> },
    /// 暂停：判定条件未落——`assess` 永远不会返回它。
    Pause { reason: String },
    /// 请求调整：现分工不满足执行条件，进入组织调整规划。
    RequestAdjustment { unmet: UnmetCondition },
}

impl NextAction {
    /// 与 `coordination_runs.branch` 的 CHECK 值域逐字对齐（`028`）。
    /// 两处各写一份是有意的：库层是兜底，这层是可读的枚举；漂了会有用例报。
    pub fn branch_str(&self) -> &'static str {
        match self {
            Self::DirectHandle => "direct-handle",
            Self::LocalRevalidate { .. } => "local-revalidate",
            Self::Pending => "pending",
            Self::GatherEvidence { .. } => "gather-evidence",
            Self::Pause { .. } => "pause",
            Self::RequestAdjustment { .. } => "request-adjustment",
        }
    }

    /// 这个动作现在到底能不能执行。
    ///
    /// `RequestAdjustment` 自 4.5b 起是 `Wired`：`bod coordination regroup` 把
    /// 「装配 → 研判 → 规划 → 提交」接成了一个可执行入口，`crates/bod/tests/coordination_cli.rs`
    /// 里有一次真的落成新一代的端到端用例。**「可执行」不等于「一定成功」**：
    /// 候选判不了、候选为空、能力缺口这些数据条件会让它给出阻塞结论，
    /// 那是数据缺口，不是接线缺口——两者混在一起说，会让人以为命令根本没接上。
    pub fn wiring(&self) -> ActionWiring {
        match self {
            Self::DirectHandle
            | Self::LocalRevalidate { .. }
            | Self::Pending
            | Self::RequestAdjustment { .. } => ActionWiring::Wired,
            Self::GatherEvidence { .. } => ActionWiring::JudgmentUnwired {
                prerequisites: &[
                    "缺口表与五态（029，p9 1.5）",
                    "补证的受控取数路径：谁去取、取到什么算够（未立项）",
                ],
            },
            Self::Pause { .. } => ActionWiring::JudgmentUnwired {
                prerequisites: &[
                    "暂停决定的一次性记录（缺口 supersede，p9 1.5）",
                    "恢复条件判定：什么事实出现才允许继续（未立项）",
                ],
            },
        }
    }
}

/// 判定与下游的接线状态。
///
/// 三种而不是两种：`RequestAdjustment` 的**判定**已经成立（规格要求研判必须说得出来），
/// 只是下游没接线；`GatherEvidence` / `Pause` 连判定条件都还没定。把这两种混成
/// 一个「未实现」，会让「该改组的说不出口」和「不该改组的乱说」看起来一样。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ActionWiring {
    /// 判定与下游都可用。
    Wired,
    /// 判定可用，下游未接线：结论可以给，但不得据此声称已改组。
    DownstreamUnwired {
        prerequisites: &'static [&'static str],
    },
    /// 连判定条件都没落：`assess` 不会返回该分支，只能由调用方显式构造。
    JudgmentUnwired {
        prerequisites: &'static [&'static str],
    },
}

impl ActionWiring {
    pub fn is_executable(self) -> bool {
        matches!(self, Self::Wired)
    }

    pub fn prerequisites(self) -> &'static [&'static str] {
        match self {
            Self::Wired => &[],
            Self::DownstreamUnwired { prerequisites } | Self::JudgmentUnwired { prerequisites } => {
                prerequisites
            }
        }
    }
}

/// 结论的一条依据。`observed` 是事实的实取值标签，不是解释。
///
/// 有它才能回答「为什么这次是请求调整而不是重验」——只看分支名回答不了。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Basis {
    pub field: &'static str,
    pub observed: &'static str,
}

impl Basis {
    fn new(field: &'static str, observed: &'static str) -> Self {
        Self { field, observed }
    }
}

/// 研判结论。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Assessment {
    /// 触发原因（回声，不参与判定）。
    pub trigger: TriggerReason,
    /// 影响覆盖面（回声）。
    pub impact: ImpactScope,
    pub standing: IncumbentStanding,
    pub next: NextAction,
    /// 下一个动作的接线状态。取 `next.wiring()`，单独存一份是为了读结论时不必再算。
    pub wiring: ActionWiring,
    pub basis: Vec<Basis>,
}

impl Assessment {
    /// 判不了时缺的那几项事实；判得了时为空。
    pub fn missing_facts(&self) -> &[MissingFact] {
        match &self.standing {
            IncumbentStanding::Undetermined { missing } => missing,
            IncumbentStanding::Eligible { .. } | IncumbentStanding::NotEligible { .. } => &[],
        }
    }

    /// 结论分支名（与 `coordination_runs.branch` 同值域）。
    pub fn branch_str(&self) -> &'static str {
        self.next.branch_str()
    }
}

/// 已解析的事实集合：只有全部必填项都 `Known` 才会构造出来。
///
/// 这个类型存在的意义是把「缺失检查」与「判定」分成两步：判定函数拿到它时，
/// 不必再写一遍 `if let Some`，也就不可能在某个分支里悄悄用默认值。
struct Resolved<'a> {
    claim: &'a Claim,
    capability: &'a Capability,
    authorization: &'a AuthorizationStanding,
    budget: &'a BudgetStanding,
    capacity: &'a CapacityStanding,
    dependency: &'a DependencyStanding,
    independence: &'a IndependenceStanding,
    evidence_revision: u64,
}

/// 把快照解析成「全都有」或「缺哪几项」。
///
/// 必填项的顺序即报告顺序，与资格判定优先级一致：能力 → 授权 → 独立性 → 容量 → 依赖。
/// 两项**刻意不列为必填**：
/// - `last_assessed_revision`：没有历史基线时重验即可，不是什么都没法判；
/// - `generation`：只进运行记录（§16 的前后代次）与读取侧定位，不改变分支。
///   把它列成必填会让「代次没读到」变成待决，而代次缺失根本不影响「该不该改组」这个判断——
///   那是拿一条不参与判定的字段去拦判定，属于把严谨做成僵化。
fn resolve(snapshot: &CoordinationSnapshot) -> Result<Resolved<'_>, Vec<MissingFact>> {
    let mut gaps: Vec<MissingFact> = Vec::new();

    macro_rules! take {
        ($fact:expr, $name:literal) => {
            match $fact {
                Fact::Known(value) => Some(value),
                Fact::Missing => {
                    gaps.push(missing($name, MissingReason::RecordMissing));
                    None
                }
                Fact::Unknown => {
                    gaps.push(missing($name, MissingReason::Unjudgeable));
                    None
                }
            }
        };
    }

    let evidence_revision = take!(&snapshot.evidence_revision, "evidence_revision");
    let claim = take!(&snapshot.incumbent.claim, "claim");
    let capability = take!(&snapshot.incumbent.capability, "capability");
    let authorization = take!(&snapshot.incumbent.authorization, "authorization");
    let budget = take!(&snapshot.incumbent.budget, "budget");
    let independence = take!(&snapshot.incumbent.independence, "independence");
    let capacity = take!(&snapshot.incumbent.capacity, "capacity");
    let dependency = take!(&snapshot.incumbent.dependency, "dependency");

    if snapshot.impact.affected.is_empty() {
        gaps.push(missing("impact_scope", MissingReason::RecordMissing));
    }

    let resolved = (|| {
        Some(Resolved {
            claim: claim?,
            capability: capability?,
            authorization: authorization?,
            budget: budget?,
            capacity: capacity?,
            dependency: dependency?,
            independence: independence?,
            evidence_revision: *evidence_revision?,
        })
    })()
    .filter(|_| !snapshot.impact.affected.is_empty());

    match resolved {
        Some(facts) => Ok(facts),
        None => Err(gaps),
    }
}

/// 任务研判器。无状态：所有输入来自快照值。
pub struct TaskAssessment;

impl TaskAssessment {
    /// 规格化入口：`TaskAssessment::assess(&snapshot) -> Assessment`。
    ///
    /// 判定顺序是写死的，不随字段书写顺序变化：
    /// ① 缺事实 → 待决；② 无现任 → 请求移交；③ 能力 → 授权 → 独立性 → 容量 → 依赖
    /// 逐项检查，命中第一项即停（只给一个动作，不同时给两条建议）；④ 全部适格时，
    /// 按证据修订是否变化在「直接处理」与「局部重验」之间选一个。
    pub fn assess(snapshot: &CoordinationSnapshot) -> Assessment {
        let facts = match resolve(snapshot) {
            Ok(facts) => facts,
            Err(gaps) => {
                return conclude(
                    snapshot,
                    IncumbentStanding::Undetermined { missing: gaps },
                    NextAction::Pending,
                    Vec::new(),
                );
            }
        };

        let claimant = facts.claim.claimant.clone();
        let claim_id = facts.claim.claim_id.clone();

        // ② 认领已释放：这是「没有现任」这个事实，不是缺失事实。
        if !facts.claim.active {
            return not_eligible(
                snapshot,
                Some(claimant),
                UnmetCondition::IncumbentLost,
                vec![Basis::new("claim", facts.claim.label())],
            );
        }

        // ③ 资格判定：固定优先级，命中第一项即停。
        // 用一张梯子而不是六个 if：优先级是数据，改顺序就改这张表，
        // 而「依据」也只记到命中那一格——没检查过的项不写进依据。
        let ladder = [
            (
                UnmetCondition::Capability,
                "capability",
                facts.capability.label(),
                matches!(facts.capability, Capability::Sufficient { .. }),
            ),
            (
                UnmetCondition::Authorization,
                "authorization",
                facts.authorization.label(),
                matches!(facts.authorization, AuthorizationStanding::Granted { .. }),
            ),
            (
                UnmetCondition::Independence,
                "independence",
                facts.independence.label(),
                !matches!(facts.independence, IndependenceStanding::Conflict { .. }),
            ),
            (
                UnmetCondition::Capacity,
                "capacity",
                facts.capacity.label(),
                !matches!(facts.capacity, CapacityStanding::Saturated),
            ),
            (
                UnmetCondition::Dependency,
                "dependency",
                facts.dependency.label(),
                !matches!(facts.dependency, DependencyStanding::Blocked { .. }),
            ),
            (
                UnmetCondition::Budget,
                "budget",
                facts.budget.label(),
                !matches!(facts.budget, BudgetStanding::Exhausted),
            ),
        ];

        let mut basis = vec![Basis::new("claim", facts.claim.label())];
        for (unmet, field, label, satisfied) in ladder {
            basis.push(Basis::new(field, label));
            if !satisfied {
                return not_eligible(snapshot, Some(claimant), unmet, basis);
            }
        }

        // ④ 适格：梯子已跑完，`basis` 就是「检查过的七项全满足」。再补一条证据差量。
        // 证据修订没变 → 直接处理；变了或没有历史基线 → 局部重验。
        let unchanged = matches!(
            &snapshot.last_assessed_revision,
            Fact::Known(previous) if *previous == facts.evidence_revision
        );

        let next = if unchanged {
            basis.push(Basis::new("evidence_delta", "none"));
            NextAction::DirectHandle
        } else {
            basis.push(Basis::new("evidence_delta", "changed"));
            NextAction::LocalRevalidate {
                scope: snapshot.impact.revalidation_scope(),
            }
        };

        conclude(
            snapshot,
            IncumbentStanding::Eligible { claimant, claim_id },
            next,
            basis,
        )
    }
}

fn conclude(
    snapshot: &CoordinationSnapshot,
    standing: IncumbentStanding,
    next: NextAction,
    basis: Vec<Basis>,
) -> Assessment {
    Assessment {
        trigger: snapshot.trigger,
        impact: snapshot.impact.clone(),
        standing,
        wiring: next.wiring(),
        next,
        basis,
    }
}

/// 现任不够格时的结论。
///
/// 只有「现分工不满足执行条件」的类别才请求调整；预算不足走待决（`justifies_regroup`）。
fn not_eligible(
    snapshot: &CoordinationSnapshot,
    claimant: Option<DomainId>,
    unmet: UnmetCondition,
    basis: Vec<Basis>,
) -> Assessment {
    let next = if unmet.justifies_regroup() {
        NextAction::RequestAdjustment {
            unmet: unmet.clone(),
        }
    } else {
        NextAction::Pending
    };
    conclude(
        snapshot,
        IncumbentStanding::NotEligible { claimant, unmet },
        next,
        basis,
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    fn pkg(issue: &str) -> WorkPackageRef {
        WorkPackageRef::new(issue, format!("{issue}-r1"))
    }

    fn company() -> DomainId {
        DomainId::new("company-default")
    }

    /// 现任完全适格、证据修订相对上次已变的快照。各用例只改自己关心的那一项，
    /// 其余保持适格——这样「结论变了」只能由被改的那一项解释。
    fn eligible_snapshot() -> CoordinationSnapshot {
        CoordinationSnapshot {
            company_id: company(),
            project_id: DomainId::new("project-alpha"),
            work_group_id: DomainId::new("group-alpha"),
            work_package: pkg("issue-alpha"),
            trigger: TriggerReason::EvidenceChange,
            evidence_revision: Fact::Known(7),
            last_assessed_revision: Fact::Known(5),
            generation: Fact::Known(3),
            incumbent: IncumbentFacts {
                claim: Fact::Known(Claim {
                    claim_id: DomainId::new("claim-1"),
                    claimant: DomainId::new("agent-alpha"),
                    claimed_generation: 3,
                    active: true,
                }),
                capability: Fact::Known(Capability::Sufficient {
                    adapter: DomainId::new("adapter-runtime-1"),
                    observed_at_ms: 1_000,
                }),
                authorization: Fact::Known(AuthorizationStanding::Granted { revision: 9 }),
                budget: Fact::Known(BudgetStanding::Sufficient),
                capacity: Fact::Known(CapacityStanding::Available),
                dependency: Fact::Known(DependencyStanding::Clear),
                independence: Fact::Known(IndependenceStanding::Independent),
            },
            impact: ImpactScope {
                affected: vec![pkg("issue-alpha")],
            },
        }
    }

    #[test]
    fn eligible_incumbent_only_revalidates_locally() {
        let snapshot = eligible_snapshot();
        let assessment = TaskAssessment::assess(&snapshot);

        assert_eq!(assessment.branch_str(), "local-revalidate");
        assert!(matches!(
            assessment.next,
            NextAction::LocalRevalidate {
                scope: RevalidationScope::Package
            }
        ));
        assert!(matches!(
            assessment.standing,
            IncumbentStanding::Eligible { .. }
        ));
        // 适格时不得请求调整，也不得凭空给出差量。
        assert!(!matches!(
            assessment.next,
            NextAction::RequestAdjustment { .. }
        ));
        assert!(
            assessment
                .basis
                .iter()
                .any(|b| b.field == "evidence_delta" && b.observed == "changed")
        );
    }

    #[test]
    fn unchanged_evidence_is_direct_handle_not_revalidation() {
        let mut snapshot = eligible_snapshot();
        snapshot.last_assessed_revision = Fact::Known(7);

        let assessment = TaskAssessment::assess(&snapshot);

        assert_eq!(assessment.branch_str(), "direct-handle");
        assert!(
            assessment
                .basis
                .iter()
                .any(|b| b.field == "evidence_delta" && b.observed == "none")
        );
    }

    #[test]
    fn absent_baseline_revalidates_instead_of_assuming_nothing_changed() {
        let mut snapshot = eligible_snapshot();
        snapshot.last_assessed_revision = Fact::Missing;

        let assessment = TaskAssessment::assess(&snapshot);

        // 「没有基线」不等于「没有变化」：不能当成直接处理。
        assert_eq!(assessment.branch_str(), "local-revalidate");
        assert!(assessment.missing_facts().is_empty());
    }

    #[test]
    fn capability_expired_requests_adjustment_naming_the_condition() {
        let mut snapshot = eligible_snapshot();
        snapshot.trigger = TriggerReason::CapabilityExpired;
        snapshot.incumbent.capability = Fact::Known(Capability::Expired {
            adapter: DomainId::new("adapter-runtime-1"),
            slot: "recovery".to_string(),
        });

        let assessment = TaskAssessment::assess(&snapshot);

        assert_eq!(assessment.branch_str(), "request-adjustment");
        assert_eq!(
            assessment.next,
            NextAction::RequestAdjustment {
                unmet: UnmetCondition::Capability
            }
        );
        // 规格要求「指明是哪一类」，不是笼统的「需要改组」。
        assert!(
            assessment
                .basis
                .iter()
                .any(|b| b.field == "capability" && b.observed == "expired")
        );
        // 下游自 4.5b 起已接线：`bod coordination regroup` 就是那个入口。
        // 「可执行」不等于「这一次一定能成功」——候选判不了 / 候选为空会让它给出阻塞结论，
        // 那属于数据缺口，判断依据是运行记录里的 `commit_outcome`，不是这一格。
        assert_eq!(assessment.wiring, ActionWiring::Wired);
        assert!(assessment.wiring.is_executable());
        assert!(assessment.wiring.prerequisites().is_empty());
    }

    #[test]
    fn priority_order_names_the_first_unmet_condition_only() {
        let mut snapshot = eligible_snapshot();
        snapshot.incumbent.capability = Fact::Known(Capability::Insufficient {
            adapter: DomainId::new("adapter-runtime-1"),
            missing_capability: "rust-review".to_string(),
        });
        snapshot.incumbent.authorization =
            Fact::Known(AuthorizationStanding::Revoked { revision: 10 });

        let assessment = TaskAssessment::assess(&snapshot);

        // 能力优先于授权：只给一个类别，且依据停在命中那一格。
        assert_eq!(
            assessment.next,
            NextAction::RequestAdjustment {
                unmet: UnmetCondition::Capability
            }
        );
        let fields: Vec<&str> = assessment.basis.iter().map(|b| b.field).collect();
        assert_eq!(fields, vec!["claim", "capability"]);
    }

    #[test]
    fn released_claim_is_incumbent_lost_not_a_missing_fact() {
        let mut snapshot = eligible_snapshot();
        snapshot.trigger = TriggerReason::ClaimLost;
        if let Fact::Known(claim) = &mut snapshot.incumbent.claim {
            claim.active = false;
        }

        let assessment = TaskAssessment::assess(&snapshot);

        assert_eq!(
            assessment.next,
            NextAction::RequestAdjustment {
                unmet: UnmetCondition::IncumbentLost
            }
        );
        // 「记录在、已释放」是事实，不是缺失；不能落到待决。
        assert!(assessment.missing_facts().is_empty());
        assert_eq!(
            assessment.standing,
            IncumbentStanding::NotEligible {
                claimant: Some(DomainId::new("agent-alpha")),
                unmet: UnmetCondition::IncumbentLost
            }
        );
    }

    #[test]
    fn missing_claim_record_is_pending_and_names_the_field() {
        let mut snapshot = eligible_snapshot();
        snapshot.incumbent.claim = Fact::Missing;

        let assessment = TaskAssessment::assess(&snapshot);

        assert_eq!(assessment.branch_str(), "pending");
        assert_eq!(
            assessment.missing_facts(),
            &[MissingFact {
                field: "claim",
                reason: MissingReason::RecordMissing
            }]
        );
        // 待决不能冒充「没有现任」，前者是信息不够，后者是已知没人。
        assert!(matches!(
            assessment.standing,
            IncumbentStanding::Undetermined { .. }
        ));
    }

    #[test]
    fn every_unknown_fact_is_reported_in_ladder_order() {
        let mut snapshot = eligible_snapshot();
        snapshot.evidence_revision = Fact::Unknown;
        snapshot.incumbent.claim = Fact::Unknown;
        snapshot.incumbent.capability = Fact::Unknown;
        snapshot.incumbent.authorization = Fact::Unknown;
        snapshot.incumbent.budget = Fact::Unknown;
        snapshot.incumbent.capacity = Fact::Unknown;
        snapshot.incumbent.dependency = Fact::Unknown;
        snapshot.incumbent.independence = Fact::Unknown;

        let assessment = TaskAssessment::assess(&snapshot);

        assert_eq!(assessment.branch_str(), "pending");
        let fields: Vec<&str> = assessment
            .missing_facts()
            .iter()
            .map(|fact| fact.field)
            .collect();
        assert_eq!(
            fields,
            vec![
                "evidence_revision",
                "claim",
                "capability",
                "authorization",
                "budget",
                "independence",
                "capacity",
                "dependency",
            ]
        );
        assert!(
            assessment
                .missing_facts()
                .iter()
                .all(|fact| fact.reason == MissingReason::Unjudgeable)
        );
    }

    #[test]
    fn empty_impact_scope_is_a_missing_fact_not_a_single_package_default() {
        let mut snapshot = eligible_snapshot();
        snapshot.impact = ImpactScope {
            affected: Vec::new(),
        };

        let assessment = TaskAssessment::assess(&snapshot);

        assert_eq!(assessment.branch_str(), "pending");
        assert_eq!(
            assessment.missing_facts(),
            &[MissingFact {
                field: "impact_scope",
                reason: MissingReason::RecordMissing
            }]
        );
    }

    #[test]
    fn group_scope_when_several_packages_are_affected() {
        let mut snapshot = eligible_snapshot();
        snapshot.impact = ImpactScope {
            affected: vec![pkg("issue-alpha"), pkg("issue-beta")],
        };

        let assessment = TaskAssessment::assess(&snapshot);

        assert!(matches!(
            assessment.next,
            NextAction::LocalRevalidate {
                scope: RevalidationScope::Group
            }
        ));
    }

    #[test]
    fn exhausted_budget_is_pending_not_a_regroup_request() {
        let mut snapshot = eligible_snapshot();
        snapshot.incumbent.budget = Fact::Known(BudgetStanding::Exhausted);

        let assessment = TaskAssessment::assess(&snapshot);

        // 改组只改分工、不改预算归属，所以预算不足不能变成「该改组」。
        assert_eq!(assessment.branch_str(), "pending");
        assert_eq!(
            assessment.standing,
            IncumbentStanding::NotEligible {
                claimant: Some(DomainId::new("agent-alpha")),
                unmet: UnmetCondition::Budget
            }
        );
        assert!(!UnmetCondition::Budget.justifies_regroup());
        for condition in [
            UnmetCondition::Capability,
            UnmetCondition::Authorization,
            UnmetCondition::Independence,
            UnmetCondition::Capacity,
            UnmetCondition::Dependency,
            UnmetCondition::IncumbentLost,
        ] {
            assert!(condition.justifies_regroup(), "{condition:?} 应可请求调整");
        }
    }

    #[test]
    fn trigger_is_provenance_and_never_overrides_facts() {
        let mut snapshot = eligible_snapshot();
        // 来源声称能力过期，事实说能力满足：结论按事实走。
        snapshot.trigger = TriggerReason::CapabilityExpired;

        let assessment = TaskAssessment::assess(&snapshot);

        assert_eq!(assessment.trigger, TriggerReason::CapabilityExpired);
        assert_eq!(assessment.branch_str(), "local-revalidate");
    }

    #[test]
    fn same_snapshot_always_yields_the_same_assessment() {
        let snapshot = eligible_snapshot();

        let first = TaskAssessment::assess(&snapshot);
        let second = TaskAssessment::assess(&snapshot);
        let third = TaskAssessment::assess(&snapshot.clone());

        assert_eq!(first, second);
        assert_eq!(first, third);
    }

    #[test]
    fn assess_never_returns_branches_whose_judgment_is_unwired() {
        // 逐个把某一项改成不利于适格的值，穷举 assess 能走到的输入面。
        type Mutation = Box<dyn Fn(&mut CoordinationSnapshot)>;
        let mutations: Vec<Mutation> = vec![
            Box::new(|s: &mut CoordinationSnapshot| s.incumbent.claim = Fact::Missing),
            Box::new(|s: &mut CoordinationSnapshot| s.incumbent.claim = Fact::Unknown),
            Box::new(|s: &mut CoordinationSnapshot| {
                s.incumbent.capability = Fact::Known(Capability::Expired {
                    adapter: DomainId::new("adapter-runtime-1"),
                    slot: "recovery".to_string(),
                })
            }),
            Box::new(|s: &mut CoordinationSnapshot| {
                s.incumbent.authorization =
                    Fact::Known(AuthorizationStanding::Revoked { revision: 4 })
            }),
            Box::new(|s: &mut CoordinationSnapshot| {
                s.incumbent.capacity = Fact::Known(CapacityStanding::Saturated)
            }),
            Box::new(|s: &mut CoordinationSnapshot| {
                s.incumbent.dependency = Fact::Known(DependencyStanding::Blocked {
                    blocker: "upstream".to_string(),
                })
            }),
            Box::new(|s: &mut CoordinationSnapshot| {
                s.incumbent.independence = Fact::Known(IndependenceStanding::Conflict {
                    reason: "self-review".to_string(),
                })
            }),
            Box::new(|s: &mut CoordinationSnapshot| {
                s.incumbent.budget = Fact::Known(BudgetStanding::Exhausted)
            }),
            Box::new(|s: &mut CoordinationSnapshot| s.last_assessed_revision = Fact::Known(7)),
            Box::new(|s: &mut CoordinationSnapshot| {
                s.impact = ImpactScope {
                    affected: Vec::new(),
                }
            }),
        ];

        // 未改动的基准快照也要在里面：否则「能给出哪些分支」只统计了坏输入。
        let mut samples = vec![eligible_snapshot()];
        for mutate in mutations.iter() {
            let mut snapshot = eligible_snapshot();
            mutate(&mut snapshot);
            samples.push(snapshot);
        }

        let mut seen: Vec<&'static str> = Vec::new();
        for snapshot in &samples {
            let branch = TaskAssessment::assess(snapshot).branch_str();
            if !seen.contains(&branch) {
                seen.push(branch);
            }
        }

        // 补证与暂停连判定条件都没落，assess 一条都不许给；否则就是「假装已实现」。
        assert!(!seen.contains(&"gather-evidence"), "assess 不应给出补证");
        assert!(!seen.contains(&"pause"), "assess 不应给出暂停");
        for branch in [
            "direct-handle",
            "local-revalidate",
            "pending",
            "request-adjustment",
        ] {
            assert!(seen.contains(&branch), "应该能给出 {branch}");
        }
    }

    #[test]
    fn unwired_branches_must_say_what_they_are_waiting_for() {
        let unwired = [
            NextAction::GatherEvidence {
                missing: vec![MissingFact {
                    field: "capability",
                    reason: MissingReason::RecordMissing,
                }],
            },
            NextAction::Pause {
                reason: "外部依赖长期不可用".to_string(),
            },
        ];
        for action in unwired {
            let wiring = action.wiring();
            assert!(matches!(wiring, ActionWiring::JudgmentUnwired { .. }));
            assert!(!wiring.prerequisites().is_empty(), "未接线必须说明前置");
            assert!(!wiring.is_executable());
        }

        for action in [
            NextAction::DirectHandle,
            NextAction::LocalRevalidate {
                scope: RevalidationScope::Package,
            },
            NextAction::Pending,
            // 4.5b 接线之后它也在这一组里：下游有了可执行入口，不再是「说得出来做不到」。
            NextAction::RequestAdjustment {
                unmet: UnmetCondition::Capability,
            },
        ] {
            assert_eq!(action.wiring(), ActionWiring::Wired);
            assert!(action.wiring().is_executable());
        }
    }

    #[test]
    fn branch_names_match_the_coordination_runs_check_domain() {
        // 与 `028_coordination_runs.sql` 的 branch CHECK 逐字对齐；漂了这里会报。
        let names = [
            NextAction::DirectHandle.branch_str(),
            NextAction::LocalRevalidate {
                scope: RevalidationScope::Package,
            }
            .branch_str(),
            NextAction::GatherEvidence {
                missing: Vec::new(),
            }
            .branch_str(),
            NextAction::Pause {
                reason: String::new(),
            }
            .branch_str(),
            NextAction::Pending.branch_str(),
            NextAction::RequestAdjustment {
                unmet: UnmetCondition::Capability,
            }
            .branch_str(),
        ];
        assert_eq!(
            names,
            [
                "direct-handle",
                "local-revalidate",
                "gather-evidence",
                "pause",
                "pending",
                "request-adjustment",
            ]
        );
    }

    #[test]
    fn trigger_reasons_round_trip_through_their_names() {
        for reason in TriggerReason::ALL {
            assert_eq!(TriggerReason::parse(reason.as_str()), Some(reason));
        }
        assert_eq!(TriggerReason::parse("no-such-reason"), None);
    }
}
