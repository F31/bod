//! 材料处置三分开：从目标移除引用 / 撤销共享访问 / 删除源材料（V1.6.1 切片 1 / PRIV-T2）。
//!
//! 权威：规范 v1.6.1 §二之六「材料、审计与组织经验」、架构规格 v1.6.1 §4.9、
//! 客户端设计 v0.6 §3.9。本模块只有判定与预览的**纯逻辑**：不含 SQL、不碰时钟、
//! 不写审计。库层在 `store::material_disposal`。
//!
//! 三条刻意的取舍，都对应「不做会怎样」：
//!
//! 1. **三个动作不是三个函数名，而是三条不同的读权路径。** 移除引用关掉的是
//!    「这个目标看不到这份材料」，共享访问关掉的是「这个人看不到这份材料」。
//!    两者的交集不是全集：移除引用之后，若该主体另有共享访问，他仍然读得到。
//!    所以 [`read_verdict`] 先判共享访问、再判引用——反过来的话，「移除引用」
//!    会顺手达到「撤销访问」的效果，三分开就只剩话术。
//! 2. **「不明」是一个独立的结论，不是「已清理」的弱化说法。** 已导出副本没有
//!    登记表，备份又不按材料粒度控制，这两类只能如实标成 [`ImpactClearance::Unknown`]
//!    与 [`ImpactClearance::Uncontrolled`]。预览的 `summary()` 分开计数，回执
//!    才能逐项列出「已清理 / 待到期 / 无法控制 / 不明」而不把部分清理写成全量完成。
//! 3. **拒绝也留痕。** [`DeleteRefusal`] 不是「静默不做」：调用方要把拒绝原因写进
//!    处置台账，否则「试着删过但没删掉」事后无法与「从来没试过」区分。

/// 三种处置动作。`as_str` 是落库与台账里的稳定标识，不用中文串。
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum DisposalAction {
    /// 从目标移除引用：只撤销该目标对该材料的引用与读权。
    RemoveReference,
    /// 撤销共享访问：独立于引用的主体级读权。
    RevokeAccess,
    /// 删除源材料：仅在无有效引用且保留期已过时执行。
    DeleteMaterial,
}

impl DisposalAction {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::RemoveReference => "remove-reference",
            Self::RevokeAccess => "revoke-access",
            Self::DeleteMaterial => "delete-material",
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::RemoveReference => "从目标移除引用",
            Self::RevokeAccess => "撤销共享访问",
            Self::DeleteMaterial => "删除源材料",
        }
    }

    /// 从库里读回。回执与台账都存 `as_str()` 的稳定标识，改文案不会读不回来。
    pub fn parse(raw: &str) -> Option<Self> {
        Some(match raw {
            "remove-reference" => Self::RemoveReference,
            "revoke-access" => Self::RevokeAccess,
            "delete-material" => Self::DeleteMaterial,
            _ => return None,
        })
    }
}

/// 三种读面。三者由同一组事实决定，不各判一套：任何一处放行而另一处关门，
/// 都等于「以为撤掉了、其实还能搜到」。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ReadSurface {
    Preview,
    Search,
    Download,
}

impl ReadSurface {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Preview => "预览",
            Self::Search => "搜索",
            Self::Download => "下载",
        }
    }

    pub const ALL: [Self; 3] = [Self::Preview, Self::Search, Self::Download];
}

/// 读权事实。由库层装配，本模块只判。
///
/// `shared_access` 与 `reference_active` 是两条独立路径，故意不合成一个
/// `can_read` 布尔：合成之后调用方再也无法回答「移除引用之后他为什么还读得到」。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ReadFacts {
    pub material_present: bool,
    /// 该主体对该材料有生效的共享访问。
    pub shared_access: bool,
    /// 该目标对该材料的引用仍生效。
    pub reference_active: bool,
    /// 该主体能看到该目标（项目成员，或绑定该目标客户的客户协作者）。
    pub target_visible: bool,
    /// 恢复后的对外读取是否已开放。水位不可确认时为 `false`，此时三面一律关。
    ///
    /// 它与上面三条不是同一类事实：上面回答「这个人能不能读这份材料」，
    /// 这一条回答「系统现在允不允许对外读」。合成进 `material_present` 会
    /// 让「已删除」与「暂时受限」长得一模一样。
    pub reads_open: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DenyCause {
    /// 材料本体已删除：任何路径都读不到，共享访问也不例外。
    MaterialDeleted,
    /// 该目标的引用已移除，且没有别的路径（共享访问）留着。
    ReferenceRemoved,
    /// 引用还在，但这个主体看不到这个目标。
    NoTargetAccess,
    /// 恢复尚未确认水位：对外读取整体受限，与具体材料无关。
    RecoveryUnverified,
}

impl DenyCause {
    pub fn explain(self) -> &'static str {
        match self {
            Self::MaterialDeleted => "源材料已删除",
            Self::ReferenceRemoved => "该目标的引用已移除，且无共享访问",
            Self::NoTargetAccess => "无该目标的访问权",
            Self::RecoveryUnverified => "恢复水位未确认，对外读取受限",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ReadVerdict {
    Allowed,
    Denied(DenyCause),
}

impl ReadVerdict {
    pub fn is_allowed(self) -> bool {
        matches!(self, Self::Allowed)
    }
}

/// 读权判定。顺序本身就是约定：
///
/// 1. 恢复水位没确认就先关全局闸门——此时「已删除 / 引用已移除」这些个体结论
///    即使算得出来也不该对外呈现，否则读者会以为恢复已经完成、只是这份没了；
/// 2. 材料删了就是删了，后面几条都不必看；
/// 3. 共享访问先于引用——它是独立路径，移除引用不该顺手把它关掉；
/// 4. 引用没了且没有共享访问，才轮到「看不到这个目标」。
pub fn read_verdict(facts: &ReadFacts) -> ReadVerdict {
    if !facts.reads_open {
        return ReadVerdict::Denied(DenyCause::RecoveryUnverified);
    }
    if !facts.material_present {
        return ReadVerdict::Denied(DenyCause::MaterialDeleted);
    }
    if facts.shared_access {
        return ReadVerdict::Allowed;
    }
    if !facts.reference_active {
        return ReadVerdict::Denied(DenyCause::ReferenceRemoved);
    }
    if !facts.target_visible {
        return ReadVerdict::Denied(DenyCause::NoTargetAccess);
    }
    ReadVerdict::Allowed
}

/// 影响项类别。预览与回执共用这张表，避免两处各写一套名字。
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum ImpactArea {
    /// 其他目标对同一材料的引用。
    OtherTargets,
    /// 其他主体的共享访问。
    SharedAccess,
    /// 本机缓存。
    Cache,
    /// 本机索引。
    Index,
    /// 备份中的副本。
    Backups,
    /// 已导出的副本（离开本系统之后）。
    ExportedCopies,
    /// 材料本体的保留期。
    Retention,
}

impl ImpactArea {
    /// 落库用的稳定标识。与 `label()` 分开：标签会随文案调整，
    /// 而库里存的值一旦变了，历史回执就读不回来。
    pub fn as_str(self) -> &'static str {
        match self {
            Self::OtherTargets => "other-targets",
            Self::SharedAccess => "shared-access",
            Self::Cache => "cache",
            Self::Index => "index",
            Self::Backups => "backups",
            Self::ExportedCopies => "exported-copies",
            Self::Retention => "retention",
        }
    }

    pub fn parse(raw: &str) -> Option<Self> {
        Some(match raw {
            "other-targets" => Self::OtherTargets,
            "shared-access" => Self::SharedAccess,
            "cache" => Self::Cache,
            "index" => Self::Index,
            "backups" => Self::Backups,
            "exported-copies" => Self::ExportedCopies,
            "retention" => Self::Retention,
            _ => return None,
        })
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::OtherTargets => "其他目标的引用",
            Self::SharedAccess => "共享访问",
            Self::Cache => "缓存",
            Self::Index => "索引",
            Self::Backups => "备份中的副本",
            Self::ExportedCopies => "已导出的副本",
            Self::Retention => "保留期",
        }
    }
}

/// 影响项的结论。四态而不是三态：`Unknown` 与 `Uncontrolled` 的区别是
/// 「不知道有没有」与「知道有、但管不到」，处置口径完全不同。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ImpactClearance {
    /// 已确认可清 / 已清，且本系统内没有残留。
    Cleared,
    /// 待到期：有明确的到期时刻，到期后才会消失。
    PendingWindow { until_ms: i64 },
    /// 无法控制：不在本系统控制范围内（备份、第三方留存）。
    Uncontrolled,
    /// 不明：没有登记，无法确认存在与否、范围多大。
    Unknown,
}

impl ImpactClearance {
    /// 是否给出了「确定清除」的结论。只有 `Cleared` 可以这么写。
    pub fn is_definitive_clearance(self) -> bool {
        matches!(self, Self::Cleared)
    }
}

/// 影响项。`detail` 是给人看的说明；`redacted` 表示这一条因权限裁剪
/// 隐去了具体名称，只保留「有这件事」。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ImpactItem {
    pub area: ImpactArea,
    pub detail: String,
    pub clearance: ImpactClearance,
    pub redacted: bool,
}

impl ImpactItem {
    fn new(area: ImpactArea, detail: impl Into<String>, clearance: ImpactClearance) -> Self {
        Self {
            area,
            detail: detail.into(),
            clearance,
            redacted: false,
        }
    }

    fn redacted(area: ImpactArea, detail: impl Into<String>, clearance: ImpactClearance) -> Self {
        Self {
            area,
            detail: detail.into(),
            clearance,
            redacted: true,
        }
    }
}

/// 查看者能看到的客户范围。内部成员看全部；客户协作者只看到自己绑定的客户。
///
/// 裁剪发生在生成预览时，而不是在渲染时：一旦把无权客户的名字生成出来，
/// 后面任何一层漏过滤都会泄露。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ViewerScope {
    /// 内部成员：可见全部客户。
    pub sees_all_customers: bool,
    /// 客户协作者可见的客户标识。
    pub visible_customers: Vec<String>,
}

impl ViewerScope {
    pub fn internal() -> Self {
        Self {
            sees_all_customers: true,
            visible_customers: Vec::new(),
        }
    }

    pub fn customer(customer_id: impl Into<String>) -> Self {
        Self {
            sees_all_customers: false,
            visible_customers: vec![customer_id.into()],
        }
    }

    pub fn can_see(&self, customer_id: &str) -> bool {
        if self.sees_all_customers {
            return true;
        }
        // 空串是内部材料，不参与跨客户裁剪：客户协作者看不到内部材料的存在，
        // 但也不能因此被误导成「没有别的引用」——调用方会把这种情况计成 redacted。
        !customer_id.is_empty() && self.visible_customers.iter().any(|c| c == customer_id)
    }
}

/// 另一个目标对同一材料的引用。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OtherTargetRef {
    pub target_id: String,
    pub customer_id: String,
}

/// 备份保留期登记命令。公司管理者声明；备份本身不改写。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BackupRetentionCommand {
    pub company_id: String,
    pub backup_id: String,
    pub retain_until_ms: i64,
    pub actor_id: String,
    pub correlation_id: String,
    pub decided_at: String,
}

/// 已导出副本登记命令。副本没有本系统内的删除路径，只登记范围与保留窗口。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ExportedCopyCommand {
    pub company_id: String,
    pub material_id: String,
    pub destination: String,
    pub customer_id: String,
    pub exported_at_ms: i64,
    pub retain_until_ms: Option<i64>,
    pub actor_id: String,
    pub correlation_id: String,
    pub decided_at: String,
}

/// 备份登记。`retain_until_ms = None` 表示保留期未定——这正是「待到期还是不明」
/// 的分界，不能默认成某个具体时刻。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct BackupWindow {
    pub retain_until_ms: Option<i64>,
}

/// 预览所需的全部事实。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DisposalFacts {
    pub material_present: bool,
    pub material_retain_until_ms: i64,
    /// 除当前目标外的其他引用。
    pub other_targets: Vec<OtherTargetRef>,
    /// 生效的共享访问条数（不含被撤销的）。
    pub active_shared_access: u32,
    /// 已核验的备份。
    pub backups: Vec<BackupWindow>,
    /// 已导出副本的登记窗口。空数组表示没有登记，**不等于**没有副本。
    pub exported_copies: Vec<BackupWindow>,
    /// 当前生效引用总数（删除门禁用）。
    pub active_references: u32,
    /// 查看者能看到的客户范围。
    pub viewer: ViewerScope,
    pub now_ms: i64,
}

impl DisposalFacts {
    /// 删除门禁：无有效引用，且保留期已过（或未设保留期）。
    ///
    /// 单独成函数是因为库层要在事务内、写之前再判一次：预览与执行之间可能
    /// 有人新挂了一条引用，只信预览会让这次删除越权。
    pub fn delete_decision(&self) -> Result<(), DeleteRefusal> {
        if self.active_references > 0 {
            return Err(DeleteRefusal::ActiveReferences(self.active_references));
        }
        if self.material_retain_until_ms > self.now_ms {
            return Err(DeleteRefusal::RetentionNotDue {
                until_ms: self.material_retain_until_ms,
            });
        }
        Ok(())
    }
}

/// 删除被拒绝的原因。调用方要把原因写进处置台账（`outcome = refused`），
/// 不能静默返回。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DeleteRefusal {
    /// 仍有生效引用：先逐个目标移除引用。
    ActiveReferences(u32),
    /// 保留期未到：到点之前不删。
    RetentionNotDue { until_ms: i64 },
}

impl DeleteRefusal {
    pub fn explain(self) -> String {
        match self {
            Self::ActiveReferences(n) => {
                format!("仍有 {n} 条生效引用：先移除这些目标的引用，再删除源材料")
            }
            Self::RetentionNotDue { until_ms } => {
                format!("保留期未到（{until_ms} 之前不删）")
            }
        }
    }
}

/// 处置预览：逐项影响 + 执行前的阻断项。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DisposalPreview {
    pub action: DisposalAction,
    pub items: Vec<ImpactItem>,
    /// 只有删除动作会有阻断项；引用与访问的处置不设门禁（它们本就只减不增）。
    pub blockers: Vec<String>,
}

impl DisposalPreview {
    /// 按四态分列计数。回执与预览共用它，避免「预览说会清、回执说没清」。
    pub fn summary(&self) -> ClearanceSummary {
        let mut s = ClearanceSummary::default();
        for item in &self.items {
            match item.clearance {
                ImpactClearance::Cleared => s.cleared += 1,
                ImpactClearance::PendingWindow { .. } => s.pending += 1,
                ImpactClearance::Uncontrolled => s.uncontrolled += 1,
                ImpactClearance::Unknown => s.unknown += 1,
            }
        }
        s
    }

    /// 是否只有「已清理」一类结论。用来断言「部分清理没有被写成全量完成」。
    pub fn is_only_cleared(&self) -> bool {
        let s = self.summary();
        s.pending + s.uncontrolled + s.unknown == 0
    }

    pub fn item(&self, area: ImpactArea) -> Option<&ImpactItem> {
        self.items.iter().find(|item| item.area == area)
    }
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct ClearanceSummary {
    pub cleared: usize,
    pub pending: usize,
    pub uncontrolled: usize,
    pub unknown: usize,
}

/// 生成处置预览。
///
/// 三个动作给出三份不同的影响清单，因为它们的**影响面本来就不同**：
/// 移除引用不该说「备份会怎样」，删除材料不该说「该目标仍可通过共享访问读到」。
/// 把所有项都列给每个动作，等于逼用户自己从噪音里挑相关的那几条。
pub fn preview(action: DisposalAction, facts: &DisposalFacts) -> DisposalPreview {
    let mut items = Vec::new();
    let mut blockers = Vec::new();

    match action {
        DisposalAction::RemoveReference => {
            // 其他目标：可见的给名字与客户，不可见的只给条数。
            let mut visible: Vec<&OtherTargetRef> = Vec::new();
            let mut hidden = 0usize;
            for other in &facts.other_targets {
                if facts.viewer.can_see(&other.customer_id) {
                    visible.push(other);
                } else {
                    hidden += 1;
                }
            }
            if visible.is_empty() && hidden == 0 {
                items.push(ImpactItem::new(
                    ImpactArea::OtherTargets,
                    "没有其他目标引用这份材料",
                    ImpactClearance::Cleared,
                ));
            } else {
                let mut detail = String::new();
                if !visible.is_empty() {
                    let names: Vec<&str> = visible.iter().map(|o| o.target_id.as_str()).collect();
                    detail.push_str(&format!("仍被 {} 引用，不受本次移除影响", names.join("、")));
                }
                if hidden > 0 {
                    if !detail.is_empty() {
                        detail.push('；');
                    }
                    detail.push_str(&format!(
                        "另有 {hidden} 处引用属于无权查看的客户，此处不列名称"
                    ));
                }
                let item = if hidden > 0 {
                    ImpactItem::redacted(ImpactArea::OtherTargets, detail, ImpactClearance::Cleared)
                } else {
                    ImpactItem::new(ImpactArea::OtherTargets, detail, ImpactClearance::Cleared)
                };
                items.push(item);
            }

            // 共享访问：这条决定「移除引用之后他是不是真的读不到了」。
            let access_detail = if facts.active_shared_access > 0 {
                format!(
                    "仍有 {} 条共享访问生效：本次移除后，该目标若在其中，仍可通过共享访问读到",
                    facts.active_shared_access
                )
            } else {
                "没有生效的共享访问：本次移除后，该目标不再读得到这份材料".to_string()
            };
            items.push(ImpactItem::new(
                ImpactArea::SharedAccess,
                access_detail,
                ImpactClearance::Cleared,
            ));

            items.push(ImpactItem::new(
                ImpactArea::Retention,
                "不移除源材料：引用清零前不进入删除流程",
                ImpactClearance::Cleared,
            ));
        }
        DisposalAction::RevokeAccess => {
            items.push(ImpactItem::new(
                ImpactArea::SharedAccess,
                "撤销后该主体不再通过共享访问读到这份材料；其他主体不受影响",
                ImpactClearance::Cleared,
            ));
            items.push(ImpactItem::new(
                ImpactArea::OtherTargets,
                "目标引用不受影响：该主体若仍是某目标的可读成员，那条路径不因本次撤销而关闭",
                ImpactClearance::Cleared,
            ));
            items.push(ImpactItem::new(
                ImpactArea::Retention,
                "仍有一条或多条生效引用时，源材料保留",
                ImpactClearance::Cleared,
            ));
        }
        DisposalAction::DeleteMaterial => {
            // 门禁先算，后面所有项的措辞都依赖「这次能不能删」。
            if let Err(refusal) = facts.delete_decision() {
                blockers.push(refusal.explain());
            }

            items.push(ImpactItem::new(
                ImpactArea::OtherTargets,
                if facts.active_references == 0 {
                    "没有生效引用：删除不会让任何目标失去已核验的制品".to_string()
                } else {
                    format!(
                        "{} 条生效引用会让相应用户失去预览、搜索与下载",
                        facts.active_references
                    )
                },
                ImpactClearance::Cleared,
            ));

            items.push(ImpactItem::new(
                ImpactArea::SharedAccess,
                if facts.active_shared_access == 0 {
                    "没有生效的共享访问".to_string()
                } else {
                    format!(
                        "{} 条共享访问会随材料删除一并失效",
                        facts.active_shared_access
                    )
                },
                ImpactClearance::Cleared,
            ));

            // 缓存与索引：本系统没有材料级缓存与索引，但「代码里没有」不是观测，
            // 所以如实标不明，而不是写「已清理」。
            items.push(ImpactItem::new(
                ImpactArea::Cache,
                "未登记材料级缓存；无法确认第三方组件是否留有副本，按不明处理",
                ImpactClearance::Unknown,
            ));
            items.push(ImpactItem::new(
                ImpactArea::Index,
                "未登记材料级索引；检索副本是否存在无法从本系统确认",
                ImpactClearance::Unknown,
            ));

            // 备份：只按备份保留期说话，不声称按材料粒度清掉了。
            if facts.backups.is_empty() {
                items.push(ImpactItem::new(
                    ImpactArea::Backups,
                    "没有已核验的备份登记；若存在未登记的备份，其中的副本无法确认",
                    ImpactClearance::Unknown,
                ));
            } else {
                let known: Vec<i64> = facts
                    .backups
                    .iter()
                    .filter_map(|b| b.retain_until_ms)
                    .collect();
                if known.len() == facts.backups.len() {
                    let earliest = known.iter().copied().min().unwrap_or(facts.now_ms);
                    items.push(ImpactItem::new(
                        ImpactArea::Backups,
                        format!(
                            "{} 份备份中的副本不在本系统控制内，最早到期时刻 {} 之后才随轮换消失",
                            facts.backups.len(),
                            earliest
                        ),
                        ImpactClearance::PendingWindow { until_ms: earliest },
                    ));
                } else {
                    items.push(ImpactItem::new(
                        ImpactArea::Backups,
                        format!(
                            "{} 份备份中的副本无法按材料粒度控制，且有备份未登记保留期",
                            facts.backups.len()
                        ),
                        ImpactClearance::Uncontrolled,
                    ));
                }
            }

            // 已导出副本：登记只说范围与保留窗口，不声称已删除。
            if facts.exported_copies.is_empty() {
                items.push(ImpactItem::new(
                    ImpactArea::ExportedCopies,
                    "没有已导出副本的登记；若存在未登记副本，本系统无法确认其范围：按不明处理",
                    ImpactClearance::Unknown,
                ));
            } else {
                let known: Vec<i64> = facts
                    .exported_copies
                    .iter()
                    .filter_map(|item| item.retain_until_ms)
                    .collect();
                if known.len() == facts.exported_copies.len() {
                    let earliest = known.iter().copied().min().unwrap_or(facts.now_ms);
                    items.push(ImpactItem::new(
                        ImpactArea::ExportedCopies,
                        format!(
                            "{} 份已导出副本不在本系统控制内，最早保留至 {}",
                            facts.exported_copies.len(),
                            earliest
                        ),
                        ImpactClearance::PendingWindow { until_ms: earliest },
                    ));
                } else {
                    items.push(ImpactItem::new(
                        ImpactArea::ExportedCopies,
                        format!(
                            "{} 份已导出副本不在本系统控制内，且有副本未登记保留期",
                            facts.exported_copies.len()
                        ),
                        ImpactClearance::Uncontrolled,
                    ));
                }
            }

            // 材料本体保留期：有明确到期时刻就写出来，没有就写「无保留期约束」。
            // 这一项决定门禁里的 `RetentionNotDue`，与阻断项同源，不会一处说过了一处说没过。
            items.push(ImpactItem::new(
                ImpactArea::Retention,
                if facts.material_retain_until_ms > facts.now_ms {
                    format!(
                        "保留期至 {}：到点之前源材料不删",
                        facts.material_retain_until_ms
                    )
                } else if facts.material_retain_until_ms > 0 {
                    "保留期已过：不再阻断删除".to_string()
                } else {
                    "未设保留期：不因保留条件阻断删除".to_string()
                },
                if facts.material_retain_until_ms > facts.now_ms {
                    ImpactClearance::PendingWindow {
                        until_ms: facts.material_retain_until_ms,
                    }
                } else {
                    ImpactClearance::Cleared
                },
            ));
        }
    }

    DisposalPreview {
        action,
        items,
        blockers,
    }
}

/// 处置是否真的执行了。回执要能分开「做完了、部分做完」与「根本没做」——
/// 被门禁拒绝的处置同样有回执，只是逐项结论都是「待清理」，不是「已清理」。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ReceiptOutcome {
    Applied,
    Refused,
}

impl ReceiptOutcome {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Applied => "applied",
            Self::Refused => "refused",
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::Applied => "已执行",
            Self::Refused => "被拒绝，未执行",
        }
    }

    pub fn parse(raw: &str) -> Option<Self> {
        Some(match raw {
            "applied" => Self::Applied,
            "refused" => Self::Refused,
            _ => return None,
        })
    }
}

/// 回执条目状态：规格的四态（已清理 / 待清理 / 到期处理 / 无法撤回）加一个
/// 「待核对」。`Unknown` 只能落到 `Unconfirmed`——把它塞进四态里任何一种都是
/// 替观测做决定。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ReceiptState {
    /// 已清理：确认过，本系统内没有残留。
    Cleared,
    /// 待清理：还没做。做法明确，只是尚未执行（被拒绝的处置整份都停在这一态）。
    Pending,
    /// 到期处理：有确定的到期时刻，到期后才消失。
    Scheduled { due_at_ms: i64 },
    /// 无法撤回：已经离开本系统控制范围（导出副本、第三方留存）。
    Irreversible,
    /// 待核对：没有登记、无法确认，进度未明时保持在这一态。
    Unconfirmed,
}

impl ReceiptState {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Cleared => "cleared",
            Self::Pending => "pending",
            Self::Scheduled { .. } => "scheduled",
            Self::Irreversible => "irreversible",
            Self::Unconfirmed => "unconfirmed",
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::Cleared => "已清理",
            Self::Pending => "待清理",
            Self::Scheduled { .. } => "到期处理",
            Self::Irreversible => "无法撤回",
            Self::Unconfirmed => "待核对",
        }
    }

    /// 预览结论 → 回执状态。两条边界：`Uncontrolled` 是「知道有、管不到」，
    /// 记成无法撤回而不是待清理；`Unknown` 记成待核对而不是已清理。
    pub fn from_clearance(clearance: ImpactClearance, outcome: ReceiptOutcome) -> Self {
        match clearance {
            // 被拒绝的处置什么都没做：预览里的「会清掉」不能写进回执。
            ImpactClearance::Cleared if outcome == ReceiptOutcome::Refused => Self::Pending,
            ImpactClearance::Cleared => Self::Cleared,
            ImpactClearance::PendingWindow { until_ms } => Self::Scheduled {
                due_at_ms: until_ms,
            },
            ImpactClearance::Uncontrolled => Self::Irreversible,
            ImpactClearance::Unknown => Self::Unconfirmed,
        }
    }

    pub fn is_cleared(self) -> bool {
        matches!(self, Self::Cleared)
    }

    /// 从库里读回。`due_at_ms` 只在 `scheduled` 时有意义。
    pub fn parse(raw: &str, due_at_ms: i64) -> Option<Self> {
        Some(match raw {
            "cleared" => Self::Cleared,
            "pending" => Self::Pending,
            "scheduled" => Self::Scheduled { due_at_ms },
            "irreversible" => Self::Irreversible,
            "unconfirmed" => Self::Unconfirmed,
            _ => return None,
        })
    }

    pub fn due_at_ms(self) -> Option<i64> {
        match self {
            Self::Scheduled { due_at_ms } => Some(due_at_ms),
            _ => None,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ReceiptItem {
    pub area: ImpactArea,
    pub state: ReceiptState,
    pub detail: String,
    pub redacted: bool,
}

/// 执行后的观测。有观测就以观测为准，预览只是推导——预览说「会清掉」、
/// 实际清不掉时，回执必须记后者，否则回执就成了预览的复读机。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ObservedItem {
    pub area: ImpactArea,
    pub state: ReceiptState,
    /// 不给就沿用预览里的说明。
    pub detail: Option<String>,
}

/// 处置回执。追加式记录，一旦写下不再改动（§3.9「重连后读回与首次一致」）。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Receipt {
    pub action: DisposalAction,
    pub outcome: ReceiptOutcome,
    pub items: Vec<ReceiptItem>,
    /// 观测时刻。与决定时刻分开，异步清理晚到时要能说出差多久。
    pub observed_at_ms: i64,
}

impl Receipt {
    /// 全量完成：真的执行了，且每一项都拿到「已清理」。
    ///
    /// 空清单不算完成——没有结论不等于结论是干净。
    pub fn is_complete(&self) -> bool {
        self.outcome == ReceiptOutcome::Applied
            && !self.items.is_empty()
            && self.items.iter().all(|item| item.state.is_cleared())
    }

    pub fn summary(&self) -> ReceiptSummary {
        let mut s = ReceiptSummary::default();
        for item in &self.items {
            match item.state {
                ReceiptState::Cleared => s.cleared += 1,
                ReceiptState::Pending => s.pending += 1,
                ReceiptState::Scheduled { .. } => s.scheduled += 1,
                ReceiptState::Irreversible => s.irreversible += 1,
                ReceiptState::Unconfirmed => s.unconfirmed += 1,
            }
        }
        s
    }

    pub fn item(&self, area: ImpactArea) -> Option<&ReceiptItem> {
        self.items.iter().find(|item| item.area == area)
    }

    /// 进度未明的条目：照规格留在「待核对」，不并进任何确定结论。
    pub fn unconfirmed(&self) -> Vec<&ReceiptItem> {
        self.items
            .iter()
            .filter(|item| item.state == ReceiptState::Unconfirmed)
            .collect()
    }
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct ReceiptSummary {
    pub cleared: usize,
    pub pending: usize,
    pub scheduled: usize,
    pub irreversible: usize,
    pub unconfirmed: usize,
}

/// 由预览与观测生成回执。
///
/// 预览的每一项按 [`ReceiptState::from_clearance`] 推导，再用同一 area 的观测覆盖。
/// 「按 area 覆盖」而不是「按顺序合并」：影响项本来就是一个 area 一条，
/// 顺序合并会在漏传一项时把后面所有项错位。
pub fn receipt(
    preview: &DisposalPreview,
    outcome: ReceiptOutcome,
    observed: &[ObservedItem],
    observed_at_ms: i64,
) -> Receipt {
    let items = preview
        .items
        .iter()
        .map(|item| {
            let derived = ReceiptState::from_clearance(item.clearance, outcome);
            match observed.iter().find(|o| o.area == item.area) {
                Some(obs) => ReceiptItem {
                    area: item.area,
                    state: obs.state,
                    detail: obs.detail.clone().unwrap_or_else(|| item.detail.clone()),
                    redacted: item.redacted,
                },
                None => ReceiptItem {
                    area: item.area,
                    state: derived,
                    detail: item.detail.clone(),
                    redacted: item.redacted,
                },
            }
        })
        .collect();

    Receipt {
        action: preview.action,
        outcome,
        items,
        observed_at_ms,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn facts() -> DisposalFacts {
        DisposalFacts {
            material_present: true,
            material_retain_until_ms: 0,
            other_targets: vec![OtherTargetRef {
                target_id: "target-b".to_string(),
                customer_id: "customer-b".to_string(),
            }],
            active_shared_access: 0,
            backups: Vec::new(),
            exported_copies: Vec::new(),
            active_references: 2,
            viewer: ViewerScope::internal(),
            now_ms: 1_000,
        }
    }

    /// 甲（customer-a）移除引用后失去三种读面；乙（customer-b）仍可核验。
    #[test]
    fn removing_a_reference_closes_every_surface_for_that_target_only() {
        let before = ReadFacts {
            material_present: true,
            shared_access: false,
            reference_active: true,
            target_visible: true,
            reads_open: true,
        };
        assert!(read_verdict(&before).is_allowed());

        let after = ReadFacts {
            reference_active: false,
            ..before
        };
        for surface in ReadSurface::ALL {
            assert_eq!(
                read_verdict(&after),
                ReadVerdict::Denied(DenyCause::ReferenceRemoved),
                "{} 必须一起关门",
                surface.as_str()
            );
        }

        // 乙那条路径完全不受影响：同一份材料、另一个目标、另一个客户。
        let other = ReadFacts {
            material_present: true,
            shared_access: false,
            reference_active: true,
            target_visible: true,
            reads_open: true,
        };
        assert!(read_verdict(&other).is_allowed());
    }

    /// 共享访问先于引用：移除引用不会顺手把共享访问关掉，
    /// 这正是「三分开」与「一个删除按钮」的差别所在。
    #[test]
    fn shared_access_survives_reference_removal() {
        let facts = ReadFacts {
            material_present: true,
            shared_access: true,
            reference_active: false,
            target_visible: true,
            reads_open: true,
        };
        assert!(
            read_verdict(&facts).is_allowed(),
            "引用移除不覆盖共享访问：要断干净必须再撤一次访问"
        );

        let revoked = ReadFacts {
            shared_access: false,
            ..facts
        };
        assert_eq!(
            read_verdict(&revoked),
            ReadVerdict::Denied(DenyCause::ReferenceRemoved)
        );
    }

    /// 材料一旦删除，共享访问也读不到——删的是本体，不是某条路径。
    #[test]
    fn a_deleted_material_denies_every_path() {
        let facts = ReadFacts {
            material_present: false,
            shared_access: true,
            reference_active: true,
            target_visible: true,
            reads_open: true,
        };
        assert_eq!(
            read_verdict(&facts),
            ReadVerdict::Denied(DenyCause::MaterialDeleted)
        );
    }

    #[test]
    fn delete_requires_no_active_reference_and_no_retention_window() {
        let mut f = facts();
        f.active_references = 1;
        assert_eq!(f.delete_decision(), Err(DeleteRefusal::ActiveReferences(1)));

        f.active_references = 0;
        f.material_retain_until_ms = 5_000;
        f.now_ms = 1_000;
        assert_eq!(
            f.delete_decision(),
            Err(DeleteRefusal::RetentionNotDue { until_ms: 5_000 })
        );

        f.now_ms = 5_000;
        assert_eq!(f.delete_decision(), Ok(()), "到点即视为满足保留条件");
    }

    /// 删除预览必须保留「不明」，并且不能被算进「已清理」。
    #[test]
    fn delete_preview_keeps_unknown_as_unknown() {
        let mut f = facts();
        f.active_references = 0;
        f.backups = vec![BackupWindow {
            retain_until_ms: Some(9_000),
        }];
        let p = preview(DisposalAction::DeleteMaterial, &f);

        let exports = p
            .item(ImpactArea::ExportedCopies)
            .expect("必须有已导出副本项");
        assert_eq!(exports.clearance, ImpactClearance::Unknown);
        assert!(
            !exports.clearance.is_definitive_clearance(),
            "不明不得被当成确定清除"
        );
        for area in [ImpactArea::Cache, ImpactArea::Index] {
            assert_eq!(
                p.item(area).expect("必须有该项").clearance,
                ImpactClearance::Unknown,
                "{} 没有观测支撑，只能标不明",
                area.label()
            );
        }

        assert_eq!(
            p.item(ImpactArea::Backups).expect("必须有备份项").clearance,
            ImpactClearance::PendingWindow { until_ms: 9_000 }
        );

        let s = p.summary();
        assert_eq!(s.unknown, 3, "缓存 / 索引 / 已导出副本各一条不明");
        assert_eq!(s.pending, 1);
        assert!(!p.is_only_cleared(), "部分清理不得写成全量完成");
    }

    /// 备份保留期未定时是「无法控制」，不是某个确定时刻。
    #[test]
    fn backups_without_a_known_window_are_uncontrolled() {
        let mut f = facts();
        f.active_references = 0;
        f.backups = vec![
            BackupWindow {
                retain_until_ms: Some(9_000),
            },
            BackupWindow {
                retain_until_ms: None,
            },
        ];
        let p = preview(DisposalAction::DeleteMaterial, &f);
        assert_eq!(
            p.item(ImpactArea::Backups).expect("备份项").clearance,
            ImpactClearance::Uncontrolled
        );

        // 「知道有备份、管不到哪些」在回执里是「无法撤回」，不是「待清理」：
        // 待清理意味着还有一步可做，而这里已经没有可做的动作了。
        let r = receipt(&p, ReceiptOutcome::Applied, &[], 1_200);
        assert_eq!(
            r.item(ImpactArea::Backups).unwrap().state,
            ReceiptState::Irreversible
        );
        assert_eq!(r.summary().irreversible, 1);
        assert!(!r.is_complete());
    }

    /// 预览对无权客户只给条数，不给名称地址。
    #[test]
    fn preview_redacts_other_customers() {
        let mut f = facts();
        f.other_targets = vec![
            OtherTargetRef {
                target_id: "target-b".to_string(),
                customer_id: "customer-b".to_string(),
            },
            OtherTargetRef {
                target_id: "target-c".to_string(),
                customer_id: "customer-c".to_string(),
            },
        ];
        f.viewer = ViewerScope::customer("customer-b");
        let p = preview(DisposalAction::RemoveReference, &f);
        let item = p.item(ImpactArea::OtherTargets).expect("其他目标项");
        assert!(item.redacted);
        assert!(item.detail.contains("target-b"));
        assert!(!item.detail.contains("target-c"), "无权客户的名字不得出现");
        assert!(item.detail.contains("1 处引用"));
    }

    /// 移除引用时若仍有共享访问，预览必须点明「这次移除不等于读不到了」。
    #[test]
    fn remove_preview_warns_that_shared_access_still_reads() {
        let mut f = facts();
        f.active_shared_access = 2;
        let p = preview(DisposalAction::RemoveReference, &f);
        let item = p.item(ImpactArea::SharedAccess).expect("共享访问项");
        assert!(
            item.detail.contains("仍可通过共享访问读到"),
            "{}",
            item.detail
        );

        f.active_shared_access = 0;
        let p = preview(DisposalAction::RemoveReference, &f);
        assert!(
            p.item(ImpactArea::SharedAccess)
                .expect("共享访问项")
                .detail
                .contains("不再读得到")
        );
    }

    /// 删除被拒时预览要带阻断说明，而不是照常给出影响清单。
    #[test]
    fn delete_preview_reports_blockers() {
        let f = facts();
        let p = preview(DisposalAction::DeleteMaterial, &f);
        assert!(!p.blockers.is_empty());
        assert!(p.blockers[0].contains("2 条生效引用"), "{:?}", p.blockers);
    }

    /// 恢复水位没确认时，三种读面整体关门——包括本该「允许」的那条路径。
    #[test]
    fn unverified_recovery_restriction_closes_every_surface_even_when_allowed() {
        let facts = ReadFacts {
            material_present: true,
            shared_access: true,
            reference_active: true,
            target_visible: true,
            reads_open: false,
        };
        for surface in ReadSurface::ALL {
            assert_eq!(
                read_verdict(&facts),
                ReadVerdict::Denied(DenyCause::RecoveryUnverified),
                "{} 在受限期间必须关门，不能因为个体判据成立就放行",
                surface.as_str()
            );
        }

        let opened = ReadFacts {
            reads_open: true,
            ..facts
        };
        assert!(read_verdict(&opened).is_allowed(), "水位确认后恢复正常判定");
    }

    /// 部分清理的回执：三类结果分列，且不得被算成全量完成。
    #[test]
    fn receipt_lists_partial_cleanup_without_claiming_completion() {
        let mut f = facts();
        f.active_references = 0;
        f.backups = vec![BackupWindow {
            retain_until_ms: Some(9_000),
        }];
        let p = preview(DisposalAction::DeleteMaterial, &f);
        // 缓存与索引由执行侧观测为已清；备份与已导出副本仍维持推导结论。
        let observed = vec![
            ObservedItem {
                area: ImpactArea::Cache,
                state: ReceiptState::Cleared,
                detail: None,
            },
            ObservedItem {
                area: ImpactArea::Index,
                state: ReceiptState::Cleared,
                detail: None,
            },
        ];
        let r = receipt(&p, ReceiptOutcome::Applied, &observed, 1_200);

        assert_eq!(
            r.item(ImpactArea::Cache).unwrap().state,
            ReceiptState::Cleared
        );
        assert_eq!(
            r.item(ImpactArea::Index).unwrap().state,
            ReceiptState::Cleared
        );
        assert_eq!(
            r.item(ImpactArea::Backups).unwrap().state,
            ReceiptState::Scheduled { due_at_ms: 9_000 }
        );
        assert_eq!(
            r.item(ImpactArea::ExportedCopies).unwrap().state,
            ReceiptState::Unconfirmed,
            "已导出副本在预览里是「不明」，回执只能记待核对"
        );

        let s = r.summary();
        assert_eq!(
            s.cleared, 5,
            "其他目标 / 共享访问 / 缓存 / 索引 / 保留期各一条已清理"
        );
        assert_eq!(s.scheduled, 1, "备份走到期处理");
        assert_eq!(s.unconfirmed, 1, "已导出副本待核对");
        assert_eq!(s.irreversible, 0, "本次没有「知道有、管不到」的项");
        assert!(!r.is_complete(), "有到期处理与待核对项时不得算完成");
        assert_eq!(r.observed_at_ms, 1_200);
    }

    /// 「不明」在回执里只能是待核对，不能被观测悄悄升级成已清理。
    #[test]
    fn receipt_keeps_unknown_as_unconfirmed() {
        let mut f = facts();
        f.active_references = 0;
        let p = preview(DisposalAction::DeleteMaterial, &f);
        let r = receipt(&p, ReceiptOutcome::Applied, &[], 1_100);

        // 没有备份登记 ⇒ 备份项本来就不明。
        for area in [
            ImpactArea::Cache,
            ImpactArea::Index,
            ImpactArea::ExportedCopies,
        ] {
            assert_eq!(
                r.item(area).unwrap().state,
                ReceiptState::Unconfirmed,
                "{} 没有观测支撑，只能是待核对",
                area.label()
            );
        }
        assert_eq!(r.unconfirmed().len(), 4, "含备份项");
        assert!(!r.is_complete());
        let cleared_areas: Vec<ImpactArea> = r
            .items
            .iter()
            .filter(|i| i.state.is_cleared())
            .map(|i| i.area)
            .collect();
        assert_eq!(
            cleared_areas,
            vec![
                ImpactArea::OtherTargets,
                ImpactArea::SharedAccess,
                ImpactArea::Retention
            ],
            "只有本系统内确有动作的项可以写已清理"
        );
    }

    /// 观测优先于预览推导：预览说会清、实际只排了队，回执必须记排队。
    #[test]
    fn observation_overrides_the_preview_derivation() {
        let mut f = facts();
        f.active_shared_access = 0;
        let p = preview(DisposalAction::RemoveReference, &f);
        assert_eq!(
            p.item(ImpactArea::SharedAccess).unwrap().clearance,
            ImpactClearance::Cleared
        );

        let observed = vec![ObservedItem {
            area: ImpactArea::SharedAccess,
            state: ReceiptState::Pending,
            detail: Some("撤销命令已入队，尚未提交".to_string()),
        }];
        let r = receipt(&p, ReceiptOutcome::Applied, &observed, 2_000);
        let item = r.item(ImpactArea::SharedAccess).unwrap();
        assert_eq!(item.state, ReceiptState::Pending);
        assert!(
            item.detail.contains("已入队"),
            "观测自带的说明要压过预览措辞：{}",
            item.detail
        );
        assert!(!r.is_complete(), "还有待清理项时不算完成");
    }

    /// 被拒绝的处置整份停在「待清理」：什么都没做，不能记成已清理。
    #[test]
    fn refused_receipt_never_claims_cleanup() {
        let f = facts(); // active_references = 2 ⇒ 删除必被拒
        let p = preview(DisposalAction::DeleteMaterial, &f);
        assert!(!p.blockers.is_empty());
        let r = receipt(&p, ReceiptOutcome::Refused, &[], 1_500);

        assert_eq!(r.outcome, ReceiptOutcome::Refused);
        assert_eq!(
            r.item(ImpactArea::OtherTargets).unwrap().state,
            ReceiptState::Pending
        );
        // 原本标「不明」的项在拒绝情形下仍然是待核对：没有执行不等于查清楚了。
        assert_eq!(
            r.item(ImpactArea::ExportedCopies).unwrap().state,
            ReceiptState::Unconfirmed
        );
        assert!(
            r.items.iter().all(|item| !item.state.is_cleared()),
            "被拒绝的处置不得有任何一项写成已清理"
        );
        assert!(!r.is_complete());
    }
}
