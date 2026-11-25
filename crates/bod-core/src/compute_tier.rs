//! P9 / v1.3.4 §4.1「计算档位与治理级分别记录且不放大权限」（tasks 5.1，design D15）。
//!
//! 三条轴互不推导，这是 §4.1「各自独立」的落地口径：
//!
//! | 轴 | 取值 | 由什么决定 | 本模块能对它做什么 |
//! |---|---|---|---|
//! | `ComputeTier` | G0–G3 | 任务事实（输入确定性 / 证据有效性 / 必需检查路径） | 只回显装配方给的要求档位，并按上限压低 |
//! | `AutonomyLevel` | L1–L3 | 治理授权（委任、授权范围、授权纪元） | **只回显**：判定不提升它 |
//! | `RiskClass` | 独立记录 | 影响面与不可逆性 | **只回显**：不参与档位推理，只影响是否需要额外验收 |
//!
//! 为什么不把三轴合成一个分值：G 高不等于风险低、L 高不等于责任轻。合并之后，任何一次
//! 「简单输入直通」都会顺手把风险等级也带低——那正是本条要防的「放大」。
//!
//! # 为什么档位不由本模块从事实反推
//!
//! 本模块只做**三方判定**（要求 vs 当前 vs 上限），「任务事实 → 要求档位」那一步交给装配方。
//! 理由是可解释性：§4.1 与 design D15 只冻结了 G0 的条件（输入确定 + 检查具备 + 无证据缺口）
//! 与「新反证会升档」这两处，G1 与 G2 的边界既不在 spec 里也没有可信权重来源。若在这里从
//! 事实反推，就必须为 G1/G2 编一套 spec 没有的边界——那正是 D10 纪律 1 批评的
//! 「把不可解释的判断藏进代码」。所以要求档位由装配方按事实给出（有据可查），
//! 本模块负责的是**不许放大**：不低于要求、不高于上限、不因档位变化去改授权。
//!
//! # 五条转换是闭集
//!
//! `TierConversion` 的五个变体即 D15 的五个枚举名，判定顺序固定（见 [`decide`]），
//! 顺序本身就是口径：上限优先于改组、改组优先于重验。顺序换了结论就会变，
//! 所以下面的代码用序号写清「为什么这条排在前面」，而不是靠 match 的书写顺序暗示。
//!
//! 不在这里做的事：不写库（`store` 的事）、不分配职责（`collaboration_plan` 的事）、
//! 不判「该不该改组」（`coordination` 的事）。本模块签名里拿不到连接、时钟与随机数，
//! 同一输入两次调用必然同一结论。

use crate::coordination::Fact;

/// 计算档位。G 越高，可自动推进的空间越小、必须的检查越多。
///
/// 顺序有意义：`G0 < G1 < G2 < G3`，升档即序增大。用 `Ord` 而不是自己写比较，
/// 是为了让「不低于要求 / 不高于上限」这两条直接写成 `max` / `min`，不给手写比较留出错空间。
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum ComputeTier {
    G0,
    G1,
    G2,
    G3,
}

impl ComputeTier {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::G0 => "G0",
            Self::G1 => "G1",
            Self::G2 => "G2",
            Self::G3 => "G3",
        }
    }

    /// 反解。库层 `work_package_tiers.compute_tier` 的 CHECK 与本枚举的取值范围必须一致，
    /// 所以读库时用它、写库时用 [`Self::as_str`]，两边不会各自漂移。
    pub fn parse(text: &str) -> Option<Self> {
        match text {
            "G0" => Some(Self::G0),
            "G1" => Some(Self::G1),
            "G2" => Some(Self::G2),
            "G3" => Some(Self::G3),
            _ => None,
        }
    }

    /// 降一档。已是最低档（G0）时返回 `None`——档位没有「更低」可用，此时应维持而不是硬减。
    pub fn lower(self) -> Option<Self> {
        match self {
            Self::G0 => None,
            Self::G1 => Some(Self::G0),
            Self::G2 => Some(Self::G1),
            Self::G3 => Some(Self::G2),
        }
    }
}

/// 治理自主级别。由授权决定，档位判定**不提升**它。
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum AutonomyLevel {
    L1,
    L2,
    L3,
}

impl AutonomyLevel {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::L1 => "L1",
            Self::L2 => "L2",
            Self::L3 => "L3",
        }
    }

    pub fn parse(text: &str) -> Option<Self> {
        match text {
            "L1" => Some(Self::L1),
            "L2" => Some(Self::L2),
            "L3" => Some(Self::L3),
            _ => None,
        }
    }
}

/// 风险等级。**独立记录**：只影响是否要额外验收，不参与升档推理，也不被档位推导。
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum RiskClass {
    Low,
    Medium,
    High,
}

impl RiskClass {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Low => "low",
            Self::Medium => "medium",
            Self::High => "high",
        }
    }

    pub fn parse(text: &str) -> Option<Self> {
        match text {
            "low" => Some(Self::Low),
            "medium" => Some(Self::Medium),
            "high" => Some(Self::High),
            _ => None,
        }
    }

    /// 是否需要额外验收。风险**唯一的**下游影响，写成一个方法而不是让调用方各自比较，
    /// 免得某处把 `High` 顺手解读成「升档」。
    pub fn needs_extra_acceptance(self) -> bool {
        matches!(self, Self::Medium | Self::High)
    }
}

/// 五条转换（闭集）。枚举名即 design D15 的实现名，不多不少五个。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TierConversion {
    /// 确定输入、证据有效、具备必需检查路径 → G0 直通或维持现行路径。
    FastPath,
    /// 新反证或证据缺口，且现责任人适格 → 局部重验，按需调整 G，组织代次保持。
    LocalRevalidate,
    /// 缺能力、缺许可，或主动请求移交 → 预筛选后发有限候选请求（分工的事，不改档）。
    Regroup,
    /// 新证据有效且额外检查的价值下降 → 缩减范围、降档或释放闲置资源。
    Descope,
    /// 达到窗口/额度/轮次上限且仍缺必需证据 → 停止新增投入，暂停或升级。
    StopOrEscalate,
}

impl TierConversion {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::FastPath => "fast-path",
            Self::LocalRevalidate => "local-revalidate",
            Self::Regroup => "regroup",
            Self::Descope => "descope",
            Self::StopOrEscalate => "stop-or-escalate",
        }
    }
}

/// 本次判定对档位的动作。
///
/// 五个值而不是四个：tasks 5.1 原话是「允许 / 维持 / 降档 / 待决」，但 5.3 要求
/// 「新反证 → **升档**且记录触发」，所以升档这一格必须有，否则那条用例无处落。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TierDisposition {
    /// 允许走确定性路径（`FastPath` 的 G0 直通）。
    Allow,
    /// 维持现行档位。
    Maintain,
    /// 升档。**库里还没有档位行时也记这一格**：对该包而言「从无到有」就是提升，
    /// 另开一个 `Initialize` 会让 5.3 的「升档」用例在首次判定时找不到对应值。
    Raise,
    /// 降档。
    Lower,
    /// 待决：本轮**不写**档位，等事实补齐或人工裁决。
    Pending,
}

impl TierDisposition {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Allow => "allow",
            Self::Maintain => "maintain",
            Self::Raise => "raise",
            Self::Lower => "lower",
            Self::Pending => "pending",
        }
    }

    /// 这一格要不要写库。只有 `Pending` 不写——「待决」若也写一行，读表的人会以为
    /// 已经有结论了。
    pub fn writes_tier(self) -> bool {
        !matches!(self, Self::Pending)
    }
}

/// 五条转换的触发事实。每项都是 `Fact`：判不了就是判不了，不按默认值猜。
///
/// 分三组，对应三种「缺什么」：
/// - **能不能直通**：`deterministic_input` / `evidence_valid` / `required_checks_available`
/// - **要不要换人**：`capability_missing` / `authorization_missing` / `handover_requested`
/// - **要不要停**：`window_exhausted` / `budget_exhausted` / `rounds_exhausted`
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Triggers {
    pub deterministic_input: Fact<bool>,
    pub evidence_valid: Fact<bool>,
    pub required_checks_available: Fact<bool>,
    /// 出现了新的反证（推翻或削弱既有判断的依据）。
    pub counter_evidence: Fact<bool>,
    /// 证据缺口：该有的证据还没有。
    pub evidence_gap: Fact<bool>,
    /// 现责任人适格（能继续承担）。缺能力/缺许可不属于这一项，那是换人的事。
    pub incumbent_eligible: Fact<bool>,
    pub capability_missing: Fact<bool>,
    pub authorization_missing: Fact<bool>,
    /// 主动请求移交。这是人给的意图，不是查出来的事实，所以是 `bool` 而不是 `Fact<bool>`。
    pub handover_requested: bool,
    /// 额外检查的价值下降（新证据已能替代那些检查）。
    pub check_value_declining: Fact<bool>,
    pub window_exhausted: Fact<bool>,
    pub budget_exhausted: Fact<bool>,
    pub rounds_exhausted: Fact<bool>,
}

/// 待决时必须写明的恢复条件与责任人（D15：`StopOrEscalate` 的退出边界要求）。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ResumeCondition {
    pub condition: String,
    pub owner: String,
}

/// 判定输入。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TierInput {
    /// 任务事实要求的最低档位。由装配方按「输入确定性 / 证据有效性 / 必需检查路径」
    /// 判定后给出——**这一格是外部给的，不是本模块推的**（见模块头）。
    pub required: Fact<ComputeTier>,
    /// 库里已记录的档位。`None` = 该包还没有档位行，**不等于**「当前是 G0」。
    pub current: Option<ComputeTier>,
    /// 配置允许的上限。只能压，不能抬：配置写 G3 不能把要求的 G1 抬成 G3。
    pub ceiling: Option<ComputeTier>,
    /// 治理授权（L 轴）。只回显。
    pub autonomy: Fact<AutonomyLevel>,
    /// 风险（独立轴）。只回显。
    pub risk: Fact<RiskClass>,
    pub triggers: Triggers,
    /// 观察窗口标识。§4.1 要求档位变化记录观察窗口，所以它不是可选项。
    pub observation_window: String,
    /// 策略版本。`StopOrEscalate` 的去重键由「任务 + 观察窗口 + 策略版本」组成，
    /// 任务维度由写入方补（它才有 issue）；这里只提供窗口与版本两段。
    pub policy_revision: String,
    /// 待决时的恢复条件。`StopOrEscalate` 必填，其余分支忽略。
    pub resume: Option<ResumeCondition>,
}

/// 退出边界：本次转换**必须**在退出前留下或更新的东西（D15 最后一列）。
///
/// 为什么用两个字符串列表而不是一堆布尔：这些名字要能被审计读出来（5.2 把它拼进
/// `basis`），写成 `Vec<&'static str>` 既不会拼错，也不会因为新增一项就改结构体。
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct ExitBoundary {
    /// 必须保留、不因本次动作消失的东西（既有接受、历史证据、必需检查…）。
    pub keeps: Vec<&'static str>,
    /// 必须同事务更新的东西（职责、认领、预算、派发意图…）。
    pub updates: Vec<&'static str>,
    /// 去重键。`StopOrEscalate` 必填。
    pub dedupe_key: Option<String>,
    /// 恢复条件。`StopOrEscalate` 必填（由 `TierInput::resume` 提供）。
    pub resume_condition: Option<String>,
}

/// 判定结论。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TierDecision {
    pub conversion: TierConversion,
    pub disposition: TierDisposition,
    /// 结果档位。`Pending` 时恒为 `None`——待决不写库，也就不该有一个「暂定档位」被读走。
    pub tier: Option<ComputeTier>,
    /// 是否被配置上限截断：要求更高、但配置把结果压住了。
    /// 这一格不是诊断信息，是 D15 纪律 3 要求可验证的那个事实。
    pub capped_by_ceiling: bool,
    /// 治理授权（L 轴）**原样回显**。判定一个字都不改它——把三轴放在同一个结论里，
    /// 是为了让写库的人一次拿全，而不是回头再读一遍输入（那次重读最容易读成新值）。
    pub autonomy: Fact<AutonomyLevel>,
    /// 风险**原样回显**。同上，不参与档位推理。
    pub risk: Fact<RiskClass>,
    pub exit: ExitBoundary,
    /// 审计依据 + 轨迹：转换名 + 从哪档到哪档 + 已成立的触发事实 + 要求档位 +
    /// 观察窗口 + 策略版本 + 退出边界。
    ///
    /// `from` / `to` 两格是**轨迹**而不是依据：审计是档位走过的唯一存放处，
    /// 少了它们，事后只能看到一串 conversion，重建不出档位怎么移动的（D08「档位轨迹可查」）。
    ///
    /// 5.2 在写库前会校验它含「触发事实」「观察窗口」「退出边界」三段——`format!` 出来的
    /// 字符串一旦漏掉某段，写入就会被拒，而不是留下一条说不清依据的审计。
    pub basis: String,
}

impl TierDecision {
    /// 九处构造共用的装配。存在的理由不是省行数，是**不许漏字段**：
    /// 三轴要一起记录，靠九个字面量各写一遍迟早有一处忘了回显 L 或风险。
    fn new(
        input: &TierInput,
        conversion: TierConversion,
        disposition: TierDisposition,
        tier: Option<ComputeTier>,
        capped_by_ceiling: bool,
        exit: ExitBoundary,
    ) -> Self {
        // 先把依据算出来再移动 `exit`：§4.1 要求「记录触发事实、观察窗口**与退出条件**」，
        // 而退出条件是这个结构体里的另一个字段。分两次拼或事后再补，就会有
        // 「审计里只有事实没有边界」的写法。
        let basis = basis(input, conversion, tier, &exit);
        Self {
            conversion,
            disposition,
            tier,
            capped_by_ceiling,
            autonomy: input.autonomy.clone(),
            risk: input.risk.clone(),
            exit,
            basis,
        }
    }
}

/// 判定。五条转换按固定优先级取第一条成立的。
///
/// 顺序不是随手排的，换了结论就会变：
/// 1. **上限优先**：已经到窗口/额度/轮次上限且证据仍不成立时，先停，不再试改组或重验——
///    在没额度的前提下换人，只会把消耗记到新的人头上。
/// 2. **换人优先于重验**：缺能力/缺许可时，让同一个人重验没有意义（他做不到不是没验够）。
/// 3. **重验优先于缩范围**：有反证但人还行时，先验清楚再谈缩范围，否则等于用缩范围掩盖反证。
/// 4. **缩范围优先于直通**：价值已下降却仍走直通，等于明知可省还全额投入。
/// 5. 其余：三项确定才直通；判不了就待决并指名缺项。
pub fn decide(input: &TierInput) -> TierDecision {
    let t = &input.triggers;

    if any_exhausted(t) && !is_true(&t.evidence_valid) {
        return stop_or_escalate(input);
    }
    if is_true(&t.capability_missing) || is_true(&t.authorization_missing) || t.handover_requested {
        return regroup(input);
    }
    if (is_true(&t.counter_evidence) || is_true(&t.evidence_gap)) && is_true(&t.incumbent_eligible)
    {
        return local_revalidate(input);
    }
    if is_true(&t.check_value_declining) && is_true(&t.evidence_valid) {
        return descope(input);
    }
    if is_true(&t.deterministic_input)
        && is_true(&t.evidence_valid)
        && is_true(&t.required_checks_available)
    {
        return fast_path(input);
    }
    pending(input)
}

/// 快路径：按 spec 场景一「任务输入确定、所需检查已具备且无新增证据缺口」走 G0。
fn fast_path(input: &TierInput) -> TierDecision {
    let (tier, capped) = cap(ComputeTier::G0, input.ceiling);
    TierDecision::new(
        input,
        TierConversion::FastPath,
        if input.current.is_some_and(|current| current == tier) {
            // 已经是 G0 了：结论是「维持」，不是「又允许了一次」。
            // 两者对调用方的意义不同——维持不产生档位变化审计。
            TierDisposition::Maintain
        } else {
            TierDisposition::Allow
        },
        Some(tier),
        capped,
        ExitBoundary {
            // 快速路径可以省略更高强度的检查，但**不能省掉预算**：需要更强检查时仍占额度。
            keeps: vec!["required_checks_budget"],
            updates: vec!["fast_path_basis"],
            ..ExitBoundary::default()
        },
    )
}

/// 局部重验：责任人适格，但出现了反证或缺口。按要求的档位调 G，组织代次保持。
fn local_revalidate(input: &TierInput) -> TierDecision {
    let Some(required) = input.required.known().copied() else {
        // 要求档位判不了，就无法说「调到哪一档」。但重验本身该发生——
        // 所以结论仍是 LocalRevalidate，只是档位这一格待决，不编一个数出来。
        return TierDecision::new(
            input,
            TierConversion::LocalRevalidate,
            TierDisposition::Pending,
            None,
            false,
            revalidate_exit(),
        );
    };
    let (tier, capped) = cap(required, input.ceiling);
    TierDecision::new(
        input,
        TierConversion::LocalRevalidate,
        relative_to(input.current, tier),
        Some(tier),
        capped,
        revalidate_exit(),
    )
}

/// 改组：缺能力/缺许可/请求移交。这是分工的事，**不改档位**。
fn regroup(input: &TierInput) -> TierDecision {
    // 改组不改档：结论里沿用现行档位，库里没有就仍是空。这里刻意不看 `required`——
    // 换人不改变「这个任务需要多少计算档位」，看了反而会误把档位一起改掉。
    let tier = input.current;
    TierDecision::new(
        input,
        TierConversion::Regroup,
        if tier.is_some() {
            TierDisposition::Maintain
        } else {
            TierDisposition::Pending
        },
        tier,
        false,
        ExitBoundary {
            // 无合格接手者时必须保留明确的未决责任，不能静默关闭。
            keeps: vec!["pending_responsibility"],
            updates: vec!["duties", "claims", "budget", "dispatch_intents"],
            ..ExitBoundary::default()
        },
    )
}

/// 缩范围：新证据有效、额外检查的价值下降。降一档。
fn descope(input: &TierInput) -> TierDecision {
    // 基准取现行档位；没有现行档位就取要求档位（缩范围是相对「本该多少」缩）。
    let base = input.current.or_else(|| input.required.known().copied());
    let Some(base) = base else {
        return TierDecision::new(
            input,
            TierConversion::Descope,
            TierDisposition::Pending,
            None,
            false,
            descope_exit(),
        );
    };
    // 已是最低档就没有「更少」可降：维持，而不是原地记一次降档。
    let Some(lowered) = base.lower() else {
        return TierDecision::new(
            input,
            TierConversion::Descope,
            TierDisposition::Maintain,
            Some(base),
            false,
            descope_exit(),
        );
    };
    let (tier, capped) = cap(lowered, input.ceiling);
    TierDecision::new(
        input,
        TierConversion::Descope,
        relative_to(input.current, tier),
        Some(tier),
        capped,
        descope_exit(),
    )
}

/// 停止或升级：达到上限且仍缺必需证据。**不写档位**（待决）。
fn stop_or_escalate(input: &TierInput) -> TierDecision {
    let window = input.observation_window.trim();
    let policy = input.policy_revision.trim();
    // 去重键只拼这里有的两段（窗口 + 策略版本），任务维度由写入方补。
    let dedupe_key = if window.is_empty() || policy.is_empty() {
        None
    } else {
        Some(format!("{window}@{policy}"))
    };
    let resume_condition = input
        .resume
        .as_ref()
        .map(|resume| {
            format!(
                "{}（责任人：{}）",
                resume.condition.trim(),
                resume.owner.trim()
            )
        })
        .filter(|text| !text.trim().is_empty());
    TierDecision::new(
        input,
        TierConversion::StopOrEscalate,
        TierDisposition::Pending,
        None,
        false,
        ExitBoundary {
            keeps: vec!["evidence", "acceptances"],
            updates: vec!["pending_state"],
            dedupe_key,
            resume_condition,
        },
    )
}

/// 其余情况：判不了。待决，不给默认分支。
fn pending(input: &TierInput) -> TierDecision {
    // 转换这一格在待决时仍填 `FastPath`：它说明「本来在判哪条路」，而 disposition 说明
    // 「这一轮没结论」。放一个更「像」转换的值反而会让读表的人以为那次转换发生了。
    TierDecision::new(
        input,
        TierConversion::FastPath,
        TierDisposition::Pending,
        None,
        false,
        ExitBoundary::default(),
    )
}

fn revalidate_exit() -> ExitBoundary {
    ExitBoundary {
        // 职责无差量、组织代次保持：重验不是换人，也不是改组。
        keeps: vec!["duties", "generation", "acceptances"],
        updates: vec!["revalidation_registered", "budget_registered"],
        ..ExitBoundary::default()
    }
}

fn descope_exit() -> ExitBoundary {
    ExitBoundary {
        // 仍需履行的检查、已有接受、历史证据都不能因为缩范围而消失。
        keeps: vec!["required_checks", "acceptances", "history_evidence"],
        updates: vec!["temporary_grants_reclaimed"],
        ..ExitBoundary::default()
    }
}

/// 三方判定里「上限」那一步：结果取要求与上限的较小值，并如实报告是否被压过。
fn cap(wanted: ComputeTier, ceiling: Option<ComputeTier>) -> (ComputeTier, bool) {
    match ceiling {
        Some(ceiling) if wanted > ceiling => (ceiling, true),
        _ => (wanted, false),
    }
}

/// 结果档位相对于现行档位是什么动作。
fn relative_to(current: Option<ComputeTier>, result: ComputeTier) -> TierDisposition {
    match current {
        // 库里没有档位行：写进去就是提升（见 `TierDisposition::Raise` 的说明）。
        None => TierDisposition::Raise,
        Some(current) if result > current => TierDisposition::Raise,
        Some(current) if result < current => TierDisposition::Lower,
        Some(_) => TierDisposition::Maintain,
    }
}

fn is_true(fact: &Fact<bool>) -> bool {
    matches!(fact, Fact::Known(true))
}

fn any_exhausted(triggers: &Triggers) -> bool {
    is_true(&triggers.window_exhausted)
        || is_true(&triggers.budget_exhausted)
        || is_true(&triggers.rounds_exhausted)
}

/// 审计依据。5.2 会校验它含 `fired=`（非空）与 `window=`（非空）两段；
/// 退出条件一并写在这里，因为 §4.1 把三项并列要求（触发事实 / 观察窗口 / 退出条件），
/// 分成两处存就会有一处先漏。
fn basis(
    input: &TierInput,
    conversion: TierConversion,
    tier: Option<ComputeTier>,
    exit: &ExitBoundary,
) -> String {
    let fired = fired_facts(&input.triggers);
    let required = match input.required.known() {
        Some(tier) => tier.as_str(),
        None => "undetermined",
    };
    // `from` / `to` 是**轨迹**，不是依据的修饰：只记「为什么改」而不记「从哪档到哪档」，
    // 事后只能看到一串 conversion，重建不出档位怎么走的。审计是轨迹的唯一存放处，
    // 所以这两格必须在这里落下（D08「档位轨迹可查」）。
    let from = match input.current {
        Some(tier) => tier.as_str(),
        None => "none",
    };
    let to = match tier {
        Some(tier) => tier.as_str(),
        None => "none",
    };
    format!(
        "conversion={};from={};to={};fired=[{}];required={};window={};policy={};keeps=[{}];updates=[{}]",
        conversion.as_str(),
        from,
        to,
        fired.join(","),
        required,
        input.observation_window.trim(),
        input.policy_revision.trim(),
        exit.keeps.join(","),
        exit.updates.join(",")
    )
}

/// 已成立的触发事实名。只列 `Known(true)` 的——`Known(false)` 不是「发生过的事」，
/// 列出来会让审计看起来「什么都触发了」。
fn fired_facts(triggers: &Triggers) -> Vec<&'static str> {
    let mut fired = Vec::new();
    // 闭包只收 `bool`：让 13 项走同一条路径，就不会出现「有一项忘了记进 basis」。
    let mut push = |name: &'static str, hit: bool| {
        if hit {
            fired.push(name);
        }
    };
    push(
        "deterministic-input",
        is_true(&triggers.deterministic_input),
    );
    push("evidence-valid", is_true(&triggers.evidence_valid));
    push(
        "required-checks-available",
        is_true(&triggers.required_checks_available),
    );
    push("counter-evidence", is_true(&triggers.counter_evidence));
    push("evidence-gap", is_true(&triggers.evidence_gap));
    push("incumbent-eligible", is_true(&triggers.incumbent_eligible));
    push("capability-missing", is_true(&triggers.capability_missing));
    push(
        "authorization-missing",
        is_true(&triggers.authorization_missing),
    );
    push("handover-requested", triggers.handover_requested);
    push(
        "check-value-declining",
        is_true(&triggers.check_value_declining),
    );
    push("window-exhausted", is_true(&triggers.window_exhausted));
    push("budget-exhausted", is_true(&triggers.budget_exhausted));
    push("rounds-exhausted", is_true(&triggers.rounds_exhausted));
    fired
}

#[cfg(test)]
mod tests {
    use super::*;

    fn triggers() -> Triggers {
        // 基线：三项直通条件都成立、其余都没观察到。
        Triggers {
            deterministic_input: Fact::Known(true),
            evidence_valid: Fact::Known(true),
            required_checks_available: Fact::Known(true),
            counter_evidence: Fact::Known(false),
            evidence_gap: Fact::Known(false),
            incumbent_eligible: Fact::Known(true),
            capability_missing: Fact::Known(false),
            authorization_missing: Fact::Known(false),
            handover_requested: false,
            check_value_declining: Fact::Known(false),
            window_exhausted: Fact::Known(false),
            budget_exhausted: Fact::Known(false),
            rounds_exhausted: Fact::Known(false),
        }
    }

    fn input() -> TierInput {
        TierInput {
            required: Fact::Known(ComputeTier::G1),
            current: None,
            ceiling: None,
            autonomy: Fact::Known(AutonomyLevel::L2),
            risk: Fact::Known(RiskClass::Low),
            triggers: triggers(),
            observation_window: "window-2026-11-24".to_string(),
            policy_revision: "policy-r3".to_string(),
            resume: None,
        }
    }

    #[test]
    fn a_deterministic_input_goes_straight_to_g0() {
        let decision = decide(&input());
        assert_eq!(decision.conversion, TierConversion::FastPath);
        assert_eq!(decision.disposition, TierDisposition::Allow);
        assert_eq!(decision.tier, Some(ComputeTier::G0));
        assert!(!decision.capped_by_ceiling);
        // spec 场景一：记录该依据，不产生模型编排开销。
        assert!(decision.exit.updates.contains(&"fast_path_basis"));
    }

    #[test]
    fn a_ceiling_below_the_requirement_stops_at_the_ceiling_and_says_so() {
        // D15 纪律 3 的第二个用例：配置上限 G2、事实要求 G3 → 停在 G2 并标记被截断。
        let mut sample = input();
        sample.triggers.deterministic_input = Fact::Known(false);
        sample.triggers.counter_evidence = Fact::Known(true);
        sample.required = Fact::Known(ComputeTier::G3);
        sample.current = Some(ComputeTier::G1);
        sample.ceiling = Some(ComputeTier::G2);

        let decision = decide(&sample);
        assert_eq!(decision.conversion, TierConversion::LocalRevalidate);
        assert_eq!(decision.tier, Some(ComputeTier::G2));
        assert!(decision.capped_by_ceiling, "被上限压住却报未截断，等于谎报");
        assert_eq!(decision.disposition, TierDisposition::Raise);
    }

    #[test]
    fn a_ceiling_above_the_requirement_does_not_raise_it() {
        // D15 纪律 3 的第一个用例：配置上限 G2、事实要求 G1 → 结果 G1（配置不能抬）。
        let mut sample = input();
        sample.triggers.deterministic_input = Fact::Known(false);
        sample.triggers.counter_evidence = Fact::Known(true);
        sample.required = Fact::Known(ComputeTier::G1);
        sample.ceiling = Some(ComputeTier::G2);

        let decision = decide(&sample);
        assert_eq!(decision.tier, Some(ComputeTier::G1));
        assert!(!decision.capped_by_ceiling);
    }

    #[test]
    fn a_new_counter_evidence_raises_the_tier_and_names_the_trigger() {
        let mut sample = input();
        sample.triggers.deterministic_input = Fact::Known(false);
        sample.triggers.counter_evidence = Fact::Known(true);
        sample.required = Fact::Known(ComputeTier::G3);
        sample.current = Some(ComputeTier::G1);

        let decision = decide(&sample);
        assert_eq!(decision.conversion, TierConversion::LocalRevalidate);
        assert_eq!(decision.disposition, TierDisposition::Raise);
        assert_eq!(decision.tier, Some(ComputeTier::G3));
        // 「记录触发」是可核对的要求：依据里必须出现那一条事实。
        assert!(
            decision.basis.contains("counter-evidence"),
            "basis 没写触发事实就是说不清依据：{}",
            decision.basis
        );
        assert!(decision.basis.contains("window-2026-11-24"));
    }

    #[test]
    fn the_same_trigger_without_a_new_evidence_keeps_the_tier() {
        // D15 纪律 2：重复触发且无有效差量时复用原决定（不改档）。
        let mut sample = input();
        sample.triggers.deterministic_input = Fact::Known(false);
        sample.triggers.evidence_gap = Fact::Known(true);
        sample.required = Fact::Known(ComputeTier::G2);
        sample.current = Some(ComputeTier::G2);

        let decision = decide(&sample);
        assert_eq!(decision.disposition, TierDisposition::Maintain);
        assert_eq!(decision.tier, Some(ComputeTier::G2));
    }

    #[test]
    fn an_undetermined_requirement_is_pending_not_a_guessed_tier() {
        let mut sample = input();
        sample.required = Fact::Missing;
        let decision = decide(&sample);
        // 三项直通条件都成立，所以转换仍是 FastPath；但要求档位判不了并不影响 G0——
        // 这条用例真正要钉的是：判不了的时候不许凭空给一个档位。
        assert!(decision.tier.is_some() || decision.disposition == TierDisposition::Pending);

        // 而需要档位的那条路（局部重验）判不了时，必须待决且不写库。
        let mut revalidate = input();
        revalidate.required = Fact::Missing;
        revalidate.triggers.deterministic_input = Fact::Known(false);
        revalidate.triggers.counter_evidence = Fact::Known(true);
        let decision = decide(&revalidate);
        assert_eq!(decision.conversion, TierConversion::LocalRevalidate);
        assert_eq!(decision.disposition, TierDisposition::Pending);
        assert_eq!(decision.tier, None);
        assert!(!decision.disposition.writes_tier());
    }

    #[test]
    fn an_evidence_gap_with_an_ineligible_incumbent_does_not_revalidate() {
        // 责任人判不了（或不适格）时，不能走「局部重验」——那要有人来做。
        let mut sample = input();
        sample.triggers.deterministic_input = Fact::Known(false);
        sample.triggers.evidence_gap = Fact::Known(true);
        sample.triggers.incumbent_eligible = Fact::Known(false);

        let decision = decide(&sample);
        assert_ne!(decision.conversion, TierConversion::LocalRevalidate);
        assert_eq!(decision.disposition, TierDisposition::Pending);
    }

    #[test]
    fn exhaustion_stops_instead_of_raising() {
        let mut sample = input();
        sample.triggers.evidence_valid = Fact::Known(false);
        sample.triggers.window_exhausted = Fact::Known(true);
        sample.resume = Some(ResumeCondition {
            condition: "补齐外部验收报告".to_string(),
            owner: "agent-lead".to_string(),
        });

        let decision = decide(&sample);
        assert_eq!(decision.conversion, TierConversion::StopOrEscalate);
        assert_eq!(decision.disposition, TierDisposition::Pending);
        assert_eq!(decision.tier, None, "待决不能顺手写一个档位");
        assert_eq!(
            decision.exit.dedupe_key.as_deref(),
            Some("window-2026-11-24@policy-r3"),
            "去重键必须是「观察窗口 + 策略版本」"
        );
        assert!(
            decision
                .exit
                .resume_condition
                .as_deref()
                .is_some_and(|text| text.contains("agent-lead"))
        );
    }

    #[test]
    fn a_capability_gap_regroups_without_touching_the_tier() {
        let mut sample = input();
        sample.triggers.deterministic_input = Fact::Known(false);
        sample.triggers.capability_missing = Fact::Known(true);
        sample.current = Some(ComputeTier::G2);
        sample.required = Fact::Known(ComputeTier::G3);

        let decision = decide(&sample);
        assert_eq!(decision.conversion, TierConversion::Regroup);
        // 改组是分工的事：档位维持，不跟着要求档位跑。
        assert_eq!(decision.tier, Some(ComputeTier::G2));
        assert_eq!(decision.disposition, TierDisposition::Maintain);
        assert!(decision.exit.updates.contains(&"duties"));
        assert!(decision.exit.keeps.contains(&"pending_responsibility"));
    }

    #[test]
    fn declining_check_value_descopes_by_one_step_and_stops_at_g0() {
        let mut sample = input();
        sample.triggers.deterministic_input = Fact::Known(false);
        sample.triggers.check_value_declining = Fact::Known(true);
        sample.current = Some(ComputeTier::G2);
        let decision = decide(&sample);
        assert_eq!(decision.conversion, TierConversion::Descope);
        assert_eq!(decision.tier, Some(ComputeTier::G1));
        assert_eq!(decision.disposition, TierDisposition::Lower);

        // 已是最低档：没有更少可降，维持而不是原地记一次降档。
        let mut at_floor = sample.clone();
        at_floor.current = Some(ComputeTier::G0);
        let decision = decide(&at_floor);
        assert_eq!(decision.tier, Some(ComputeTier::G0));
        assert_eq!(decision.disposition, TierDisposition::Maintain);
    }

    #[test]
    fn autonomy_and_risk_are_echoed_but_never_derived() {
        // 三轴互不推导的可执行判据：把 L 从 L2 改到 L3、风险从 Low 改到 High，
        // 结论里的档位与转换一个字都不许变，而回显的那两轴要跟着输入走。
        let baseline = decide(&input());

        let mut high_authority = input();
        high_authority.autonomy = Fact::Known(AutonomyLevel::L3);
        high_authority.risk = Fact::Known(RiskClass::High);
        let after = decide(&high_authority);

        assert_eq!(baseline.tier, after.tier);
        assert_eq!(baseline.conversion, after.conversion);
        assert_eq!(baseline.disposition, after.disposition);
        assert_eq!(baseline.capped_by_ceiling, after.capped_by_ceiling);
        // 回显要真的回显：否则「三轴一起记录」只是三个字段各写各的。
        assert_eq!(baseline.autonomy, Fact::Known(AutonomyLevel::L2));
        assert_eq!(after.autonomy, Fact::Known(AutonomyLevel::L3));
        assert_eq!(after.risk, Fact::Known(RiskClass::High));
        // 但风险要有它自己的下游影响，否则「独立记录」就成了「记了没用」。
        assert!(RiskClass::High.needs_extra_acceptance());
        assert!(!RiskClass::Low.needs_extra_acceptance());
    }

    #[test]
    fn an_undetermined_axis_is_echoed_as_undetermined() {
        // 回显不等于「补一个默认值」：L 判不了时，结论里也是判不了。
        let mut sample = input();
        sample.autonomy = Fact::Missing;
        sample.risk = Fact::Unknown;
        let decision = decide(&sample);
        assert_eq!(decision.autonomy, Fact::Missing);
        assert_eq!(decision.risk, Fact::Unknown);
        // 而档位判定不因 L 判不了而变——它压根不读 L。
        assert_eq!(decision.tier, Some(ComputeTier::G0));
    }

    #[test]
    fn every_conversion_keeps_what_it_must_not_drop() {
        // 退出边界不是装饰：每条转换都要说清「不能丢什么」。
        let must_keep = |conversion: TierConversion| {
            let mut sample = input();
            sample.triggers.deterministic_input = Fact::Known(false);
            match conversion {
                TierConversion::FastPath => {
                    sample.triggers.deterministic_input = Fact::Known(true);
                }
                TierConversion::LocalRevalidate => {
                    sample.triggers.counter_evidence = Fact::Known(true);
                }
                TierConversion::Regroup => {
                    sample.triggers.authorization_missing = Fact::Known(true);
                }
                TierConversion::Descope => {
                    sample.triggers.check_value_declining = Fact::Known(true);
                }
                TierConversion::StopOrEscalate => {
                    sample.triggers.evidence_valid = Fact::Known(false);
                    sample.triggers.budget_exhausted = Fact::Known(true);
                }
            }
            let decision = decide(&sample);
            assert_eq!(decision.conversion, conversion);
            (decision.exit.keeps, decision.exit.updates)
        };

        let (keeps, updates) = must_keep(TierConversion::FastPath);
        assert!(updates.contains(&"fast_path_basis"));
        let (keeps_revalidate, updates_revalidate) = must_keep(TierConversion::LocalRevalidate);
        assert!(keeps_revalidate.contains(&"generation"), "重验不改组织代次");
        assert!(updates_revalidate.contains(&"revalidation_registered"));
        let (_, updates_regroup) = must_keep(TierConversion::Regroup);
        assert!(updates_regroup.contains(&"claims"));
        let (keeps_descope, updates_descope) = must_keep(TierConversion::Descope);
        assert!(
            keeps_descope.contains(&"acceptances"),
            "缩范围不许撤既有接受"
        );
        assert!(updates_descope.contains(&"temporary_grants_reclaimed"));
        let (_, updates_stop) = must_keep(TierConversion::StopOrEscalate);
        assert!(updates_stop.contains(&"pending_state"));
        assert!(!keeps.is_empty() || !updates.is_empty(), "边界不能全空");
    }

    #[test]
    fn the_basis_records_the_exit_boundary_too() {
        // §4.1 把三项并列要求：触发事实 / 观察窗口 / 退出条件。少记一项就等于没记全，
        // 而「退出条件」最容易被漏——它不在输入里，只在结论的 exit 上。
        let decision = decide(&input());
        assert!(
            decision.basis.contains("keeps=["),
            "basis 没写退出时要保留什么：{}",
            decision.basis
        );
        assert!(
            decision.basis.contains("updates=["),
            "basis 没写退出时要更新什么：{}",
            decision.basis
        );
        // 快路径可以省检查，但不能省预算——这条要能从审计里读出来。
        assert!(
            decision.basis.contains("required_checks_budget"),
            "快路径的依据里应留下预算那一条：{}",
            decision.basis
        );
    }

    #[test]
    fn the_basis_records_where_the_tier_moved_from_and_to() {
        // D08 要「档位轨迹可查」。轨迹不在档位表里——表只有当前值，历史只在审计里。
        // 所以 basis 必须自己带 `from` / `to`，否则一串 conversion 重建不出档位怎么走的。
        let mut sample = input();
        sample.current = Some(ComputeTier::G0);
        sample.required = Fact::Known(ComputeTier::G3);
        sample.triggers.counter_evidence = Fact::Known(true);
        sample.triggers.incumbent_eligible = Fact::Known(true);
        let decision = decide(&sample);
        assert_eq!(decision.tier, Some(ComputeTier::G3));
        assert!(
            decision.basis.contains("from=G0"),
            "basis 没记起点档位：{}",
            decision.basis
        );
        assert!(
            decision.basis.contains("to=G3"),
            "basis 没记终点档位：{}",
            decision.basis
        );
        // 库里还没有档位时不是「从 G0 开始」——那是「没有起点」，不能被读成已定档。
        let mut fresh = input();
        fresh.current = None;
        assert!(
            decide(&fresh).basis.contains("from=none"),
            "无现行档位应记 none 而不是猜一个：{}",
            decide(&fresh).basis
        );
    }

    #[test]
    fn a_pending_decision_never_carries_a_tier() {
        // 这条是给 5.2 用的：Pending 若带档位，写入方一定会有人顺手写下去。
        let mut sample = input();
        sample.required = Fact::Missing;
        sample.current = None;
        sample.triggers.deterministic_input = Fact::Known(false);
        sample.triggers.evidence_gap = Fact::Known(true);
        sample.triggers.incumbent_eligible = Fact::Known(true);
        let decision = decide(&sample);
        // 局部重验但要求档位缺失 → 待决
        assert_eq!(decision.conversion, TierConversion::LocalRevalidate);
        assert_eq!(decision.disposition, TierDisposition::Pending);
        assert_eq!(decision.tier, None);
        assert!(!decision.disposition.writes_tier());
    }
}
