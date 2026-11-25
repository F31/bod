//! 组织代次的唯一写入入口（tasks 1.8；design D5/D6/D7/D16）。
//!
//! 三条边界，写在这里而不是散在方法注释里：
//!
//! 1. **只有本模块能改代次**。`organization_generations` 追加一行、包侧
//!    `work_package_tiers.generation` 推进一号，这两件事只发生在 [`UnitOfWork::commit_regroup`]
//!    里，同一个事务。签名上不提供「只改包侧行」的方法——那会让「组说第 2 代、包说第 1 代」
//!    成为可写状态（D7 的代价就是这条冗余，所以只能靠「没有第二个写入口」来守）。
//!
//! 2. **初始代次是 1，且不落组级行**。代次行是「发生过一次有效改组」的证据；给新库补一行
//!    generation = 1 等于伪造一次不存在的改组。于是组级行一律 `generation >= 2`，且
//!    `previous_generation = generation - 1`（库层具名 CHECK），每次有效改组只进一号。
//!
//! 3. **复核（授权与预算）在写入之后、提交之前跑**。这不是「先写后查」的疏忽：把复核放在
//!    写之前，失败时事务里本来就没有东西可回滚，1.9 那条「整条回滚」的用例就只能证明
//!    「什么都没写」，证明力弱。放在提交前，失败时组级行、包侧行、缺口关闭都已写进事务，
//!    回滚才真的被验证过。对调用方而言两者不可区分：失败即未提交。
//!
//! 幂等（D09）：同一缺口重复提交不前进代次，返回已存在的那一代（`Replayed`）。判据是
//! 「同缺口 + 同差量摘要」，不是「同一个请求对象」——后者一改字段就失效，前者是对事实的比较。
//!
//! 4.2—4.4 补的三件事，也写在头部，因为它们改的是「什么能写进权威状态」：
//!
//! 4. **四道围栏都在库层判**：代次（`expected_generation`）、证据修订（不得早于触发缺口的
//!    `last_seen_revision`）、业务修订（`PackageAssignment::expected_revision` 与包侧指针比对）、
//!    授权（提交这一刻重读派工权）。授权之所以不交给调用方的复核闭包，是因为闭包可以写成
//!    `|_| Ok(())`——那样「重验」只是一句话，A02 的「撤权即时生效」就没有落点。
//!
//! 5. **围栏只管「要写」的路径**。重放（`Replayed`）与无差量（`Continuing`/`Blocked`）
//!    不写任何行，对它们要求「证据要新、授权要有效」会把「这件事已经办过」答成「你不能办」。
//!
//! 6. **[`UnitOfWork::commit_regroup_with_run`] 是命令层的唯一入口**：业务写入与运行记录
//!    共用一个保存点，被拒时回滚业务写入、保留运行记录。只用 [`UnitOfWork::commit_regroup`]
//!    的调用方拿不到这条保证——那不是留了个后门，而是把「要不要留痕」变成了调用方的选择，
//!    所以生产路径应当只走前者。

use super::coordination_facts::CoordinationFactsPort;
use super::gaps::{GapError, GapKey, SubjectKind};
use super::*;
use crate::collaboration_plan::{DeltaKind, PlanChange, ReorgDelta, ReorgOutcome};
use crate::coordination_run::{Branch, CommitOutcome, CoordinationRun, RunDraft, TriggerKind};
use crate::domain::artifact::sha256_hex;
use crate::domain::coordination::{AuthorizationStanding, Fact};
use rusqlite::{OptionalExtension, Row, params};

/// 一次改组要盖号的一个工作包。
///
/// `revision_id` 为 `None` 表示本次不改写该包的业务修订指针（释放就是这种：撤下职责不等于
/// 改了约定）。移交与增援必须给新修订（D10 纪律 3），由调用方负责。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PackageAssignment {
    pub issue_uid: String,
    pub revision_id: Option<String>,
    /// 规划时该包的业务修订指针（4.2 的修订围栏）。
    ///
    /// 与 `revision_id` 是**两个时点**：`revision_id` 是「要改成什么」，这里是「规划时看到
    /// 是什么」。两者的区别就是这道围栏的全部意义——只有新值、没有旧值时，无论库里被别人
    /// 改成了什么，提交都会照写。
    ///
    /// `None` = 本次不做修订围栏。允许它存在是因为**首次改组时库侧还没有指针**：
    /// `work_package_tiers.revision_id` 由上一次改组写入，从未改组过的包读出来是 NULL。
    /// 那时把它当「不等于声明值」而拒绝，会让第一次改组永远提交不了。
    pub expected_revision: Option<String>,
}

/// 提交一次改组的输入。
#[derive(Debug, Clone)]
pub struct RegroupRequest {
    pub company_id: String,
    pub project_id: String,
    /// 执行这次改组的主体。提交时按**当前**事实重验它对项目是否还有派工权（4.2）。
    ///
    /// 为什么是「执行者」而不是「被安装者」：`Permission::Dispatch` 的含义是「可以派工」，
    /// 而被指派执行者凭的是被指派这个事实（`StageRequirement::Work`），不需要授权书。
    /// 拿被安装者的授权来判，等于要求每个执行者先拿到派工权才能干活。
    pub actor: String,
    /// 触发本次改组的缺口。必须在 `coordination_gaps` 里真实存在（组级行的复合外键）。
    pub gap: GapKey,
    /// 触发证据修订：改组以哪一版证据为依据。
    ///
    /// 它同时是一道围栏：早于触发缺口的 `last_seen_revision` 就说明「按旧证据规划」，
    /// 提交即拒（4.2）。
    pub evidence_revision: i64,
    /// 调用方规划时看到的代次。与当前值不等即 `StaleGeneration`——这是唯一一道代次围栏。
    pub expected_generation: u64,
    /// 本次盖号的包。空列表是「没有包被改组」，不构成一次改组。
    pub packages: Vec<PackageAssignment>,
    /// 候选与排除理由（D4 要求提交的差量）。
    pub candidates: Vec<String>,
    pub exclusions: Vec<String>,
    pub created_at_ms: i64,
}

/// 读回的一代。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RegroupRecord {
    pub company_id: String,
    pub project_id: String,
    pub generation: u64,
    pub previous_generation: u64,
    pub gap: GapKey,
    pub evidence_revision: i64,
    pub delta_kind: DeltaKind,
    pub delta_digest: String,
    pub delta_note: String,
    pub candidates: Vec<String>,
    pub exclusions: Vec<String>,
    pub authorization_recheck: String,
    pub budget_recheck: String,
    pub created_at_ms: i64,
}

/// 提交结果。
///
/// 1.8 原文写「无有效差量时返回 `None`」。这里没有照做：`None` 会把「不需要改」与「改不了」
/// 合并成同一个值，而 D10 明令这两件事不得合并（后者要求给出阻塞原因）。四个值都写清楚，
/// 其中前两个**不写任何行**。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CommitResult {
    /// 无实质差量：不产生行，不前进代次。
    Continuing { note: String },
    /// 改不了：不产生行，必须给原因。
    Blocked { reason: String },
    /// 新一代已写入（组级行 + 包侧行 + 缺口关闭）。
    Advanced(RegroupRecord),
    /// 同一缺口重复提交：复用原代次，未写新行（D09）。
    Replayed(RegroupRecord),
}

impl CommitResult {
    /// 这次提交是否改变了组织代次。调用方据此决定要不要写运行记录或通知。
    pub fn advanced_generation(&self) -> Option<u64> {
        match self {
            Self::Advanced(record) => Some(record.generation),
            Self::Continuing { .. } | Self::Blocked { .. } | Self::Replayed(_) => None,
        }
    }
}

/// 代次与包侧指针的拒绝原因。单独一档而不是塞进 `Sql`：这些都是调用方或数据的问题，
/// 重试同一个请求只会得到同一个答案。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum GenerationError {
    /// 调用方看到的代次已过期：有人在它规划之后改了组。
    StaleGeneration { expected: u64, current: u64 },
    /// 写的是该包已不是当前修订的业务修订（旧代次的推进型写入）。
    StaleRevision { attempted: String, current: String },
    /// 触发缺口不存在：代次不能由参数里自称的缺口触发。
    GapNotFound,
    /// 同一缺口已产生过一代，但差量与本次不同：不是重放，是覆盖历史，必须拒绝。
    GapAlreadyCommitted { generation: u64 },
    /// 包不在本次改组所属项目下（或没有项目）：没有组的改组无处归属。
    PackageNotInProject {
        issue_uid: String,
        project_id: String,
    },
    /// 没有任何包被盖号。
    EmptyPackages,
    /// 项目标识为空。
    BlankProject,
    /// 按旧证据规划：提交时带的证据修订早于触发缺口最后一次被看到时的修订（4.2）。
    StaleEvidence { planned: i64, required: i64 },
    /// 规划之后该包的业务修订指针被别人改过（4.2）。
    RevisionDrifted {
        issue_uid: String,
        planned: String,
        current: String,
    },
    /// 提交者已经不再持有覆盖本项目的派工权（4.2）。
    ///
    /// `standing` 是**提交那一刻**读到的结论，不是规划时的：撤权即时生效（A02），
    /// 拿着旧结论提交等于让撤权失效。
    ActorNotAuthorized { actor: String, standing: String },
}

impl GenerationError {
    pub fn code(&self) -> &'static str {
        match self {
            Self::StaleGeneration { .. } => "STALE_GENERATION",
            Self::StaleRevision { .. } => "STALE_REVISION",
            Self::GapNotFound => "GENERATION_GAP_NOT_FOUND",
            Self::GapAlreadyCommitted { .. } => "GENERATION_GAP_COMMITTED",
            Self::PackageNotInProject { .. } => "GENERATION_PACKAGE_NOT_IN_PROJECT",
            Self::EmptyPackages => "GENERATION_NO_PACKAGES",
            Self::BlankProject => "GENERATION_BLANK_PROJECT",
            Self::StaleEvidence { .. } => "GENERATION_STALE_EVIDENCE",
            Self::RevisionDrifted { .. } => "GENERATION_REVISION_DRIFTED",
            Self::ActorNotAuthorized { .. } => "GENERATION_ACTOR_NOT_AUTHORIZED",
        }
    }

    pub fn explain(&self) -> String {
        match self {
            Self::StaleGeneration { expected, current } => {
                format!("组织代次已变：规划时是第 {expected} 代，当前是第 {current} 代")
            }
            Self::StaleRevision { attempted, current } => format!(
                "该包当前修订是 {current}，不接受对 {attempted} 的推进型写入（旧代次的回报只作历史）"
            ),
            Self::GapNotFound => "触发改组的缺口不存在：代次必须由一条真实缺口触发".to_string(),
            Self::GapAlreadyCommitted { generation } => {
                format!("该缺口已产生第 {generation} 代，且差量不同：不是重放，而是覆盖历史")
            }
            Self::PackageNotInProject {
                issue_uid,
                project_id,
            } => format!("工作包 {issue_uid} 不属于项目 {project_id}，无法盖代次"),
            Self::EmptyPackages => "没有任何工作包被改组：这不构成一代".to_string(),
            Self::BlankProject => "改组必须指定项目（工作组）：没有组的代次无处归属".to_string(),
            Self::StaleEvidence { planned, required } => format!(
                "按旧证据规划：提交带的是证据修订 {planned}，而触发缺口最后一次被看到时已是 {required}；\
                 两者之间发生了新的观察，这次差量已不成立"
            ),
            Self::RevisionDrifted {
                issue_uid,
                planned,
                current,
            } => format!(
                "工作包 {issue_uid} 的业务修订在规划后被改为 {current}（规划时是 {planned}）：\
                 这次差量按旧修订算，写入会把别人的改动盖掉"
            ),
            Self::ActorNotAuthorized { actor, standing } => format!(
                "提交者 {actor} 在提交这一刻没有覆盖本项目的派工权（当前结论：{standing}）：\
                 撤权即时生效，规划时的授权结论不能用"
            ),
        }
    }
}

impl From<GenerationError> for StoreError {
    fn from(value: GenerationError) -> Self {
        Self::Generation(value)
    }
}

const RECORD_SELECT: &str = "SELECT company_id, project_id, generation, previous_generation,
        gap_subject_kind, gap_subject_id, gap_rule_revision, gap_trigger_source, gap_window_key,
        evidence_revision, delta_kind, delta_digest, delta_note, candidates, exclusions,
        authorization_recheck, budget_recheck, created_at_ms
     FROM organization_generations";

fn parse_delta_kind(value: &str) -> DeltaKind {
    match value {
        "reinforcement" => DeltaKind::Reinforcement,
        "release" => DeltaKind::Release,
        _ => DeltaKind::Transfer,
    }
}

/// 差量的规范化文本：摘要只对这段文本取哈希。
///
/// 不用 `Debug` 输出：它的字段顺序与格式由 derive 决定，改一次结构体就会让所有历史摘要失去
/// 可比性，而「同一缺口是不是同一次改组」正是靠摘要比较。
fn canonical_delta(delta: &ReorgDelta) -> String {
    let mut out = String::new();
    out.push_str(delta.kind.as_str());
    out.push('|');
    out.push_str(delta.assignee.as_deref().unwrap_or(""));
    out.push('|');
    out.push_str(delta.previous_assignee.as_deref().unwrap_or(""));
    out.push('|');
    out.push_str(&delta.note);
    for change in &delta.changes {
        out.push('\n');
        match change {
            PlanChange::InPlace { new_edges } => {
                out.push_str("in-place:");
                push_edges(&mut out, new_edges);
            }
            PlanChange::PauseThenChange { new_edges } => {
                out.push_str("pause-then-change:");
                push_edges(&mut out, new_edges);
            }
            PlanChange::NewRun { revision } => {
                out.push_str("new-run:");
                out.push_str(revision);
            }
            PlanChange::NewWorkPackageRevision {
                package_id,
                revision,
            } => {
                out.push_str("new-revision:");
                out.push_str(package_id);
                out.push('@');
                out.push_str(revision);
            }
            PlanChange::Release {
                package_id,
                revoked_grants,
            } => {
                out.push_str("release:");
                out.push_str(package_id);
                out.push(':');
                out.push_str(&revoked_grants.join(","));
            }
        }
    }
    out
}

fn push_edges(out: &mut String, edges: &[(String, String)]) {
    for (index, (from, to)) in edges.iter().enumerate() {
        if index > 0 {
            out.push(',');
        }
        out.push_str(from);
        out.push_str("->");
        out.push_str(to);
    }
}

impl UnitOfWork<'_> {
    /// 项目（工作组）当前代次。没有组级行就是初始代次 1——**不读**任何「隐含行」。
    pub fn latest_generation(&self, company_id: &str, project_id: &str) -> Result<u64, StoreError> {
        let latest: Option<i64> = self.conn.query_row(
            "SELECT MAX(generation) FROM organization_generations
             WHERE company_id = ?1 AND project_id = ?2",
            params![company_id, project_id],
            |row| row.get(0),
        )?;
        Ok(latest.map_or(1, |value| value.max(1) as u64))
    }

    /// 单个工作包所在的代次。没有包侧行时按初始代次 1 解释。
    ///
    /// 为什么允许缺行：`030` 的触发器只对**新插入**的 issue 播种，回填只覆盖迁移时已存在的包；
    /// 两者之间仍可能有缝隙（例如记录被外部工具删掉）。缺行时按 1 解释与「代次从 1 开始」一致，
    /// **不是**放行：一旦该包被改组，包侧行必然存在，旧代次的写入就会被拦下。
    pub fn package_generation(&self, issue_uid: &str) -> Result<u64, StoreError> {
        let generation: Option<i64> = self
            .conn
            .query_row(
                "SELECT generation FROM work_package_tiers WHERE issue_uid = ?1",
                params![issue_uid],
                |row| row.get(0),
            )
            .optional()?;
        Ok(generation.map_or(1, |value| value.max(1) as u64))
    }

    /// 包侧修订指针的围栏：写推进型状态前先比对「该包当前的业务修订」。
    ///
    /// 为什么用修订而不是代次：`work_package_states` 的写入方（验收结果、验证失败）不携带
    /// 代次，硬塞一个参数只会让每个调用方去读当前代次再传回来——那是个恒真的比对。
    /// 而改组必然产生新修订（D10 纪律 3），所以「写旧修订的推进状态」等价于「旧代次的写入」。
    /// 没有包侧行、或指针为空（本包从未改组）时放行：那时代次没变过，谈不上过期。
    pub fn ensure_current_revision(
        &self,
        issue_uid: &str,
        revision: &str,
    ) -> Result<(), StoreError> {
        let current: Option<Option<String>> = self
            .conn
            .query_row(
                "SELECT revision_id FROM work_package_tiers WHERE issue_uid = ?1",
                params![issue_uid],
                |row| row.get(0),
            )
            .optional()?;
        match current {
            None | Some(None) => Ok(()),
            Some(Some(current)) if current == revision => Ok(()),
            Some(Some(current)) => Err(GenerationError::StaleRevision {
                attempted: revision.to_string(),
                current,
            }
            .into()),
        }
    }

    pub fn load_generation(
        &self,
        company_id: &str,
        project_id: &str,
        generation: u64,
    ) -> Result<Option<RegroupRecord>, StoreError> {
        Ok(self
            .conn
            .query_row(
                &format!(
                    "{RECORD_SELECT} WHERE company_id = ?1 AND project_id = ?2 AND generation = ?3"
                ),
                params![company_id, project_id, generation as i64],
                RegroupRecord::from_row,
            )
            .optional()?)
    }

    /// 按代次升序读回一个项目的全部改组记录。
    pub fn list_generations(
        &self,
        company_id: &str,
        project_id: &str,
    ) -> Result<Vec<RegroupRecord>, StoreError> {
        let mut stmt = self.conn.prepare(&format!(
            "{RECORD_SELECT} WHERE company_id = ?1 AND project_id = ?2 ORDER BY generation"
        ))?;
        let rows = stmt.query_map(params![company_id, project_id], RegroupRecord::from_row)?;
        Ok(rows.collect::<Result<Vec<_>, _>>()?)
    }

    fn find_generation_by_gap(&self, key: &GapKey) -> Result<Option<RegroupRecord>, StoreError> {
        Ok(self
            .conn
            .query_row(
                &format!(
                    "{RECORD_SELECT} WHERE company_id = ?1 AND gap_subject_kind = ?2
                       AND gap_subject_id = ?3 AND gap_rule_revision = ?4
                       AND gap_trigger_source = ?5 AND gap_window_key = ?6"
                ),
                params![
                    key.company_id.as_str(),
                    key.subject_kind.as_str(),
                    key.subject_id.as_str(),
                    key.rule_revision.as_str(),
                    key.trigger_source.as_str(),
                    key.window_key.as_str(),
                ],
                RegroupRecord::from_row,
            )
            .optional()?)
    }

    /// 提交一次改组：**唯一**能前进组织代次的入口。
    ///
    /// 事务内顺序：校验（项目 / 包 / 代次 / 重放）→ 关闭触发缺口 → 写组级行 → 写包侧行 →
    /// 复核 → 返回。任一步失败由调用方的事务整体回滚，不会留下半代。
    pub fn commit_regroup(
        &self,
        request: &RegroupRequest,
        outcome: &ReorgOutcome,
        recheck: impl FnOnce(&Self) -> Result<(), StoreError>,
    ) -> Result<CommitResult, StoreError> {
        let delta = match outcome {
            ReorgOutcome::Continue { note } => {
                return Ok(CommitResult::Continuing { note: note.clone() });
            }
            ReorgOutcome::Blocked { reason } => {
                return Ok(CommitResult::Blocked {
                    reason: reason.clone(),
                });
            }
            ReorgOutcome::Changes(delta) => delta,
        };
        // 「要改」但差量内容为空：不能因为枚举是 Changes 就当作有差量，代次会白走一号。
        if delta.changes.is_empty() {
            return Ok(CommitResult::Continuing {
                note: format!("{}：差量内容为空，不前进代次", delta.note),
            });
        }
        if request.project_id.trim().is_empty() {
            return Err(GenerationError::BlankProject.into());
        }
        if request.packages.is_empty() {
            return Err(GenerationError::EmptyPackages.into());
        }
        // 缺口既是被盖号的对象（复合外键），也是证据围栏的基准：它记着
        // 「最后一次看到这条缺口时是哪一版证据」。一次读出来，两处用同一行。
        let gap = self
            .get_gap(&request.gap)?
            .ok_or(GenerationError::GapNotFound)?;

        let current = self.latest_generation(&request.company_id, &request.project_id)?;
        if current != request.expected_generation {
            return Err(GenerationError::StaleGeneration {
                expected: request.expected_generation,
                current,
            }
            .into());
        }

        let digest = sha256_hex(canonical_delta(delta).as_bytes());
        if let Some(existing) = self.find_generation_by_gap(&request.gap)? {
            if existing.delta_digest == digest {
                return Ok(CommitResult::Replayed(existing));
            }
            return Err(GenerationError::GapAlreadyCommitted {
                generation: existing.generation,
            }
            .into());
        }

        // ---- 4.2 的三道围栏 ----
        //
        // 位置说明：它们排在重放判定**之后**。重放不写任何行，围栏是为「要写」
        // 的路径设的——对一次不写的提交要求「证据要新、授权要有效」，会把
        // 「这件事已经办过」答成「你不能办」，而调用方无从分辨。
        //
        // 顺序也有理由：证据先于授权。证据过期说明**这次计划本身**不成立，
        // 而授权过期说明**执行者**不行；前者若成立，后者判不判都一样。
        if request.evidence_revision < gap.last_seen_revision {
            return Err(GenerationError::StaleEvidence {
                planned: request.evidence_revision,
                required: gap.last_seen_revision,
            }
            .into());
        }

        // 包必须真的在这个项目下，且自身代次与调用方声明的一致：两个条件缺一，
        // 「同一次改组的多个包读到同一个号」就会变成部分盖号。
        for package in &request.packages {
            let project: Option<Option<String>> = self
                .conn
                .query_row(
                    "SELECT project_id FROM issues WHERE uid = ?1",
                    params![package.issue_uid],
                    |row| row.get(0),
                )
                .optional()?;
            let belongs = matches!(
                &project,
                Some(Some(value)) if value == &request.project_id
            );
            if !belongs {
                return Err(GenerationError::PackageNotInProject {
                    issue_uid: package.issue_uid.clone(),
                    project_id: request.project_id.clone(),
                }
                .into());
            }
            let package_current = self.package_generation(&package.issue_uid)?;
            if package_current != current {
                return Err(GenerationError::StaleGeneration {
                    expected: current,
                    current: package_current,
                }
                .into());
            }
            // 修订围栏：只在库侧已有指针、且调用方声明了期望值时生效。
            // 库侧为空（该包从未改组）时放行——那时没有可被「改旧」的指针，
            // 拒绝它会让第一次改组永远提交不了（见 `PackageAssignment::expected_revision`）。
            if let Some(planned) = &package.expected_revision
                && let Some(current_revision) = self.package_revision_pointer(&package.issue_uid)?
                && &current_revision != planned
            {
                return Err(GenerationError::RevisionDrifted {
                    issue_uid: package.issue_uid.clone(),
                    planned: planned.clone(),
                    current: current_revision,
                }
                .into());
            }
        }

        // 授权围栏：读的是提交这一刻的真实授权，不是规划时记下的结论。
        //
        // 为什么这必须是库层做的、不能交给调用方的复核闭包：闭包可以写成 `|_| Ok(())`，
        // 那样「重验」只是一句话。A02 要求撤权即时生效，靠的就是这一处真的重读。
        let standing = CoordinationFactsPort::new(self.conn).dispatch_standing(
            &request.company_id,
            &request.actor,
            &request.project_id,
        )?;
        let granted = matches!(standing, Fact::Known(AuthorizationStanding::Granted { .. }));
        if !granted {
            return Err(GenerationError::ActorNotAuthorized {
                actor: request.actor.clone(),
                standing: describe_standing(&standing),
            }
            .into());
        }

        // 缺口必须在事务里真的被关掉：留着「改组了但缺口还开着」会让下一轮研判继续请求调整。
        match self.resolve_gap(
            &request.gap,
            Some(request.evidence_revision),
            request.created_at_ms,
        ) {
            Ok(_) => {}
            Err(StoreError::Gap(GapError::NotFound)) => {
                return Err(GenerationError::GapNotFound.into());
            }
            Err(err) => return Err(err),
        }

        let generation = current + 1;
        self.conn.execute(
            "INSERT INTO organization_generations (
                company_id, project_id, generation, previous_generation,
                gap_subject_kind, gap_subject_id, gap_rule_revision, gap_trigger_source,
                gap_window_key, evidence_revision, delta_kind, delta_digest, delta_note,
                candidates, exclusions, authorization_recheck, budget_recheck, created_at_ms
             ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, ?15,
                       'ok', 'ok', ?16)",
            params![
                request.company_id,
                request.project_id,
                generation as i64,
                current as i64,
                request.gap.subject_kind.as_str(),
                request.gap.subject_id,
                request.gap.rule_revision,
                request.gap.trigger_source,
                request.gap.window_key,
                request.evidence_revision,
                delta.kind.as_str(),
                digest,
                delta.note,
                request.candidates.join(ARRAY_SEP),
                request.exclusions.join(ARRAY_SEP),
                request.created_at_ms,
            ],
        )?;

        for package in &request.packages {
            // 包侧行是 fence 用的冗余引用：`revision_id` 只在本次给了新修订时才改写，
            // 释放不改写历史约定（D10 纪律 3 的反面）。
            self.conn.execute(
                "INSERT INTO work_package_tiers (
                    company_id, issue_uid, revision_id, generation, updated_at_ms
                 ) VALUES (?1, ?2, ?3, ?4, ?5)
                 ON CONFLICT(issue_uid) DO UPDATE SET
                    generation = excluded.generation,
                    revision_id = COALESCE(excluded.revision_id, work_package_tiers.revision_id),
                    updated_at_ms = excluded.updated_at_ms",
                params![
                    request.company_id,
                    package.issue_uid,
                    package.revision_id,
                    generation as i64,
                    request.created_at_ms,
                ],
            )?;
        }

        // 提交前复核：失败即由调用方回滚，组级行与包侧行都不会留下。
        recheck(self)?;

        let record = self
            .load_generation(&request.company_id, &request.project_id, generation)?
            .ok_or(StoreError::Generation(GenerationError::GapNotFound))?;
        Ok(CommitResult::Advanced(record))
    }

    /// 包侧的业务修订指针（`work_package_tiers.revision_id`）。没有行或指针为空 → `None`。
    ///
    /// 与 [`Self::ensure_current_revision`] 读的是同一列、同一语义：那是"写之前的围栏"，
    /// 这里是"提交改组之前的围栏"。两处若分别解释这一列，就会出现「验收写入说没漂移、
    /// 改组提交说漂移了」这种自相矛盾的组合。
    fn package_revision_pointer(&self, issue_uid: &str) -> Result<Option<String>, StoreError> {
        let value: Option<Option<String>> = self
            .conn
            .query_row(
                "SELECT revision_id FROM work_package_tiers WHERE issue_uid = ?1",
                params![issue_uid],
                |row| row.get(0),
            )
            .optional()?;
        Ok(value.flatten().filter(|item| !item.trim().is_empty()))
    }

    /// 提交一次改组，并**在同一个事务里**登记一条运行记录（4.4）。
    ///
    /// 为什么需要这一层，而不是让调用方「先 commit_regroup 再 record」：
    /// - 被拒时权威状态必须**不写**，但运行记录必须**写**——两者方向相反，
    ///   只有保存点能同时做到（回滚到保存点丢掉业务写入，事务本身继续活着）。
    /// - 拒绝原因必须来自同一次尝试。若调用方自己判失败再补记，记录的就不是
    ///   「这次提交为什么被拒」，而是「调用方认为它为什么被拒」。
    ///
    /// 拒绝的判据是 [`is_rejection`]：只有 `Generation` 这一档算「建议被拒」。
    /// 库读不出来（IO/SQL/事实装配）不算——那是故障，把它记成 `rejected`
    /// 会让之后读证据的人把「库坏了」当成「建议过期」，而这种误判没有任何行能纠正。
    pub fn commit_regroup_with_run(
        &self,
        request: &RegroupRequest,
        outcome: &ReorgOutcome,
        run: &RunContext,
        recheck: impl FnOnce(&Self) -> Result<(), StoreError>,
    ) -> Result<RunOutcome, StoreError> {
        let before = self.latest_generation(&request.company_id, &request.project_id)?;
        self.conn.execute_batch("SAVEPOINT coordination_regroup")?;
        let attempt = self.commit_regroup(request, outcome, recheck);
        let draft = |commit_outcome, commit_note: String, generation_after: u64| RunDraft {
            company_id: request.company_id.clone(),
            project_id: request.project_id.clone(),
            trigger_kind: run.trigger_kind,
            // 触发修订与提交带的证据修订是**同一个值**：由装配一处取值，
            // 免得「运行记录说 rev-9 触发、代次行写 12」这种对不上的组合出现。
            trigger_revision: request.evidence_revision.to_string(),
            branch: run.branch,
            planning_calls: run.planning_calls,
            commit_outcome,
            commit_note,
            claim_id: run.claim_id.clone(),
            generation_before: before,
            generation_after,
        };

        match attempt {
            Ok(result) => {
                let after = result.advanced_generation().unwrap_or(before);
                let (commit_outcome, note) = match &result {
                    CommitResult::Advanced(_) => (CommitOutcome::Committed, String::new()),
                    CommitResult::Continuing { note } => {
                        (CommitOutcome::NotCommitted, note.clone())
                    }
                    CommitResult::Blocked { reason } => {
                        (CommitOutcome::NotCommitted, reason.clone())
                    }
                    CommitResult::Replayed(record) => (
                        CommitOutcome::NotCommitted,
                        format!("重放：复用第 {} 代，未写新行", record.generation),
                    ),
                };
                // 记录写在**保存点内**：这样「业务写了、记录没写成」不可能留下来。
                // 若写在 RELEASE 之后，记录失败时业务写入已经出保存点，只能靠调用方
                // 记得「出错就别 commit」——而那正是 4.4 要堵的那类靠自觉的约束。
                let recorded = CoordinationRun::record_in(
                    self,
                    &run.run_id,
                    draft(commit_outcome, note, after),
                    run.recorded_at_ms,
                );
                match recorded {
                    Ok(record) => {
                        self.conn.execute_batch("RELEASE coordination_regroup")?;
                        Ok(RunOutcome::Settled {
                            result,
                            run: record,
                        })
                    }
                    Err(error) => {
                        self.conn.execute_batch(
                            "ROLLBACK TO coordination_regroup; RELEASE coordination_regroup",
                        )?;
                        Err(error.into())
                    }
                }
            }
            Err(error) if is_rejection(&error) => {
                // 权威状态回滚到保存点之前，运行记录写在保存点之外：
                // 一次被拒的运行同样是「发生过的事」，抹掉它就等于让 §16 的六项
                // 只在成功路径上成立。
                self.conn.execute_batch(
                    "ROLLBACK TO coordination_regroup; RELEASE coordination_regroup",
                )?;
                let note = error
                    .rejection_reason()
                    .unwrap_or_else(|| error.to_string());
                let record = CoordinationRun::record_in(
                    self,
                    &run.run_id,
                    draft(CommitOutcome::Rejected, note, before),
                    run.recorded_at_ms,
                )?;
                Ok(RunOutcome::Rejected { error, run: record })
            }
            Err(error) => {
                let _ = self.conn.execute_batch(
                    "ROLLBACK TO coordination_regroup; RELEASE coordination_regroup",
                );
                Err(error)
            }
        }
    }
}

/// 这次失败算不算「建议被拒」。
///
/// 只有 `Generation` 这一档算：它的每个变体都在说「这份差量现在不能写」，
/// 处置是「重读事实后重规划」。其余（IO、SQL、事实装配）是故障，处置是「修环境」——
/// 两者混成一档，运行记录就会把故障写成意见分歧。
pub fn is_rejection(error: &StoreError) -> bool {
    matches!(error, StoreError::Generation(_))
}

/// 把授权结论写成一句人能读的话。`Missing` / `Unknown` 与三种具体结论分开列，
/// 因为它们的处置不同：前者是「去补授权记录」，后者是「去看是谁撤的」。
fn describe_standing(standing: &Fact<AuthorizationStanding>) -> String {
    match standing {
        Fact::Known(AuthorizationStanding::Granted { revision }) => {
            format!("granted@{revision}")
        }
        Fact::Known(AuthorizationStanding::Revoked { revision }) => format!("revoked@{revision}"),
        Fact::Known(AuthorizationStanding::OutOfScope { required }) => {
            format!("out-of-scope:{required}")
        }
        Fact::Missing => "missing（一条授权都没有）".to_string(),
        Fact::Unknown => "unknown（认不出主体，判不了）".to_string(),
    }
}

/// 一次协商运行的上下文。只决定运行记录怎么写，**不参与任何判定**（D9 纪律 2）。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RunContext {
    pub run_id: String,
    pub trigger_kind: TriggerKind,
    pub branch: Branch,
    /// 规划调用次数。`branch` 是否该调规划由 [`Branch::requires_planning`] 判，
    /// 两者矛盾时 `RunDraft` 的校验会拒绝（库层还有同名 CHECK 兜底）。
    pub planning_calls: u32,
    pub claim_id: Option<String>,
    pub recorded_at_ms: i64,
}

/// [`UnitOfWork::commit_regroup_with_run`] 的结果。
///
/// 被拒也返回 `Ok`：记录已经写成了，这就是这次运行的结论。调用方据此决定退出码，
/// 但它**不能**决定「要不要留下记录」——那由库层保证。
// 两个分支的体量差得很远（`Advanced` 带着完整的 `RegroupRecord`），装箱只会把
// 「同一次运行的结果与记录」拆成两次分配，而调用方总是同时用到两者。
#[allow(clippy::large_enum_variant)]
#[derive(Debug)]
pub enum RunOutcome {
    /// 提交按预期走完：可能写入了新一代，也可能本来就不需要写。
    Settled {
        result: CommitResult,
        run: CoordinationRun,
    },
    /// 建议被拒：权威状态**没有**被写入，运行记录如实记为 `Rejected` + 原因。
    Rejected {
        error: StoreError,
        run: CoordinationRun,
    },
}

impl RegroupRecord {
    fn from_row(row: &Row<'_>) -> rusqlite::Result<Self> {
        let kind: String = row.get(10)?;
        let subject_kind: String = row.get(4)?;
        let candidates: String = row.get(13)?;
        let exclusions: String = row.get(14)?;
        Ok(Self {
            company_id: row.get(0)?,
            project_id: row.get(1)?,
            generation: row.get::<_, i64>(2)?.max(1) as u64,
            previous_generation: row.get::<_, i64>(3)?.max(1) as u64,
            gap: GapKey {
                company_id: row.get(0)?,
                subject_kind: SubjectKind::parse(&subject_kind).unwrap_or(SubjectKind::WorkPackage),
                subject_id: row.get(5)?,
                rule_revision: row.get(6)?,
                trigger_source: row.get(7)?,
                window_key: row.get(8)?,
            },
            evidence_revision: row.get(9)?,
            delta_kind: parse_delta_kind(&kind),
            delta_digest: row.get(11)?,
            delta_note: row.get(12)?,
            candidates: split_list(&candidates),
            exclusions: split_list(&exclusions),
            authorization_recheck: row.get(15)?,
            budget_recheck: row.get(16)?,
            created_at_ms: row.get(17)?,
        })
    }
}
