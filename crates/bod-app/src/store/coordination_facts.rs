//! P9 / v1.3.4 §4.1：任务研判的**事实装配端口**（B4 4.1a）。
//!
//! 边界与 `store::facts`（§8.1 的授权事实装配）逐条一致，理由也一样：
//! - **只读**：持 `&Connection`，类型上就写不进去；不写库、不产生审计、不派发外部效果。
//! - **不判定**：这里只回答「库里现在是什么」，分支由 `bod_core::coordination::TaskAssessment`
//!   判。判定一旦挪到这里，「事务外运行」就只剩一句注释。
//! - **缺行不降级**：缺就报 `Missing` / `Unknown`，不用默认值把缺口填平。
//!   把「没配并发上限」当成「随便跑」、把「没有 blocker 行」当成「无依赖」，
//!   都会让研判给出一个看起来没问题、实际没有依据的结论。
//!
//! 4.1a 装配七项事实里的四项（认领 / 授权 / 预算 / 容量）+ 依赖 + 组织代次 + 项目归属；
//! 4.1b 补独立性（`acceptances` 与承担者比对）；4.1c 补能力
//! （执行环境取自 `invocations`、所需保证取自交接等级、声明逐槽核对）。
//! 七项至此**都有库内口径**，但「装得出来」不等于「真实库上一定有行」——
//! 每一条缺少依据时都报 `Missing` / `Unknown`，不补默认值。
//!
//! 一条口径要说清：`work_queue.claimed_generation` 是**队列代次**（认领次数），
//! 与 `issues.generation`（规格代数）、`organization_generations.generation`（组织代次）
//! 是三件不同的事。三处同名不同义，跨表按文本比对会恒不相等（`write-points-inventory.md` §2）。

use rusqlite::params;
use rusqlite::{Connection, OptionalExtension};

use super::{BudgetScopeKind, Dimension, SqliteStore, permission_str, split_list};

use crate::capability_dispatch::RequiredGuarantees;
use crate::collaboration_plan::ReorgCandidate;
use crate::domain::DomainId;
use crate::domain::coordination::{
    AuthorizationStanding, BudgetStanding, Capability, CapacityStanding, Claim,
    CoordinationSnapshot, DependencyStanding, Fact, ImpactScope, IncumbentFacts,
    IndependenceStanding, TriggerReason, WorkPackageRef,
};
use crate::domain::model::Permission;
use crate::handoff_package::HandoffLevel;

/// 装配失败的四种成因。分开是因为处置不同：读不出来是环境故障，找不到对象是调用方的问题，
/// 表外取值是数据被绕过应用改写（要人看）。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CoordinationFactsError {
    /// 某组事实读不出来：缺表、锁等待超时、库损坏。
    Unreadable { group: &'static str, detail: String },
    /// 工作包不存在（或不属于该公司）。不降级成「空快照」：
    /// 空快照会让研判给出「缺事实 → 待决」，把「看错了对象」写成「依据不足」。
    PackageNotFound { issue_uid: String },
    /// 工作包没有项目归属。没有组的改组无处归属（`030` 同一理由），
    /// 研判也不该替它猜一个组——`work_group_id` 是代次的归属方。
    PackageWithoutProject { issue_uid: String },
    /// 库里出现表外取值。典型成因：有人直接写库，或写入侧改了拼写而读侧没跟着改。
    UnknownValue { field: &'static str, value: String },
}

impl CoordinationFactsError {
    /// 读失败类的对外稳定码。与「找不到对象」分开：前者是 503，后者是 404。
    pub const CODE: &'static str = "BOD_COORDINATION_FACTS_UNAVAILABLE";

    fn unreadable(group: &'static str, err: impl std::fmt::Display) -> Self {
        Self::Unreadable {
            group,
            detail: err.to_string(),
        }
    }

    pub fn as_code(&self) -> &'static str {
        match self {
            Self::Unreadable { .. } => Self::CODE,
            Self::PackageNotFound { .. } => "BOD_PACKAGE_NOT_FOUND",
            Self::PackageWithoutProject { .. } => "BOD_PACKAGE_WITHOUT_PROJECT",
            Self::UnknownValue { .. } => "BOD_FACTS_UNKNOWN_VALUE",
        }
    }

    pub fn explain(&self) -> String {
        match self {
            Self::Unreadable { group, detail } => {
                format!("研判事实 {group} 读取失败：{detail}（不降级为「没有事实」）")
            }
            Self::PackageNotFound { issue_uid } => {
                format!("工作包 {issue_uid} 在本公司不存在：装配不返回空快照")
            }
            Self::PackageWithoutProject { issue_uid } => {
                format!("工作包 {issue_uid} 没有项目归属：组织代次无处归属，装配不替它猜")
            }
            Self::UnknownValue { field, value } => {
                format!("研判事实 {field} 出现表外取值 {value:?}；读侧不猜默认值")
            }
        }
    }

    /// 对外状态码。取不到事实是服务方的问题（503），不是调用方的权限问题；
    /// 对象不存在是 404——回 503 会把「你找错了对象」写成「我们坏了」。
    pub fn http_status(&self) -> u16 {
        match self {
            Self::PackageNotFound { .. } | Self::PackageWithoutProject { .. } => 404,
            Self::Unreadable { .. } | Self::UnknownValue { .. } => 503,
        }
    }
}

/// 预算探查口径：本级、本维度、本币种。
///
/// 为什么维度必须由调用方给：`budget_limits` 的六种维度单位不可比（§11.1），
/// 装配方自己挑一个（比如金额）等于替调用方决定「这个包受哪一维预算约束」。
/// 挑错了不是报错，而是给出一个**看起来合理**的结论——这类错误最难发现。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct BudgetProbe<'a> {
    pub scope_kind: BudgetScopeKind,
    pub scope_id: &'a str,
    pub dimension: Dimension,
    pub currency: &'a str,
}

/// 一次装配的请求。除事实来源之外的输入都在这里，装配不生成标识、不读系统时间。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CoordinationFactsRequest<'a> {
    pub company_id: &'a str,
    /// 被判定的工作包（含修订：研判从不针对「某个包的现在」）。
    pub package: WorkPackageRef,
    /// 为什么现在要研判。**只进结论的回声，不参与判定**（D9 纪律 2）。
    pub trigger: TriggerReason,
    /// 触发本次研判的证据修订。跨域「事实修订」口径未统一（报告第 49 行），
    /// 故在口径定下来之前由调用方给出，装配不猜（4.1d）。
    pub evidence_revision: Fact<u64>,
    /// 上次研判所依据的证据修订。`Missing` = 没有历史基线，不是「等于当前修订」。
    pub last_assessed_revision: Fact<u64>,
    /// 本次研判覆盖的工作包。空列表按「覆盖范围未知」处理（`assess` 会判待决）。
    pub impact: Vec<WorkPackageRef>,
    /// 预算探查口径。
    pub budget: BudgetProbe<'a>,
    /// 判定时刻。**由调用方给，装配不读系统时钟**：过期判定（
    /// `expires_at_ms <= now_ms`）必须与调用方看到的时刻一致，
    /// 否则同一次运行里的两份结论会互相矛盾，而差异没有任何记录能解释。
    pub now_ms: i64,
}

/// 装配端口。持有一个**不可变**连接引用——类型上就写不进去。
pub struct CoordinationFactsPort<'a> {
    conn: &'a Connection,
}

impl SqliteStore {
    /// 只读的事实装配端口。
    ///
    /// CLI / 控制面要装配事实时走这里，而不是拿 `&Connection`：端口在类型上只有
    /// 不可变连接，拿不到写入口，也就不会有人「顺手」在装配里写一笔。
    /// 这也是 4.5b 能接线的**前提**——在此之前装配端口只有 crate 内可见，
    /// 命令层只能绕过端口自己写 SQL，那样研判与提交就会看两套口径。
    pub fn coordination_facts(&self) -> CoordinationFactsPort<'_> {
        CoordinationFactsPort::new(self.read_connection())
    }
}

/// 规划候选的装配结果。
///
/// 带出 `project_id` 不是为了顺手：`ReorgCandidate::granted_scopes` 是按**项目键**投影的，
/// 而 `ReorgInput::scope` 由调用方给。调用方若拿包键去比，`contains` 恒为假，
/// 表现出来是「所有候选都不合格」——一句看起来合理的假话。键从这里取，不要另猜。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PlanningCandidates {
    pub project_id: String,
    pub candidates: Vec<ReorgCandidate>,
}
/// `issues` 里与研判有关的三列。单独读一次，避免后续每组事实各查一遍工作包。
struct PackageRow {
    project_id: String,
    owner_id: Option<String>,
}

impl<'a> CoordinationFactsPort<'a> {
    pub fn new(conn: &'a Connection) -> Self {
        Self { conn }
    }

    /// 提交前复核用：某主体对某项目的**派工权**现状，只读。
    ///
    /// 存在的理由只有一条：README 里那句「两处对同一件事给出不同结论才是真缺陷」。
    /// 4.2 要在提交那一刻重验授权，如果那里另写一条查 `grants` 的 SQL，
    /// 研判说「已撤」而提交说「还在」就会成为可能——而两者看的是同一批行。
    /// 因此这条只是把 [`Self::authorization`] 的口径对外开一个窄口，
    /// **不是**新的一套判定。
    pub fn dispatch_standing(
        &self,
        company_id: &str,
        principal: &str,
        project_id: &str,
    ) -> Result<Fact<AuthorizationStanding>, CoordinationFactsError> {
        self.authorization(company_id, Some(principal), project_id)
    }

    /// 装配一个快照。顺序固定，失败时先报靠前的组（与 `StageFactsPort` 同一做法：
    /// 「先报哪一组」若取决于哈希顺序，排查时每次看到的成因都不一样）。
    pub fn assemble(
        &self,
        request: &CoordinationFactsRequest<'_>,
    ) -> Result<CoordinationSnapshot, CoordinationFactsError> {
        let issue_uid = request.package.issue_uid.as_str();
        let package = self.package(request.company_id, issue_uid)?;

        let claim = self.claim(request.company_id, issue_uid, package.owner_id.as_deref())?;
        // 现任主体：认领者优先，没有认领时退到**被指派者**（`issues.owner_id`）。
        // 后者不是后备默认值，而是另一条真实事实——「指派了但还没人认领」是常见状态，
        // 它的授权与容量仍可按被指派者投影；两类记录都没有时才是判不了。
        let claimant = match &claim {
            Fact::Known(fact) => Some(fact.claimant.as_str().to_string()),
            Fact::Missing | Fact::Unknown => package.owner_id.clone(),
        };

        let incumbent = IncumbentFacts {
            claim,
            capability: self.capability(
                request.company_id,
                &request.package,
                claimant.as_deref(),
                request.now_ms,
            )?,
            authorization: self.authorization(
                request.company_id,
                claimant.as_deref(),
                &package.project_id,
            )?,
            budget: self.budget(request.company_id, request.budget)?,
            capacity: self.capacity(request.company_id, issue_uid, claimant.as_deref())?,
            dependency: self.dependency(
                request.company_id,
                issue_uid,
                request.package.revision_id.as_str(),
            )?,
            independence: self.independence(request.company_id, issue_uid, claimant.as_deref())?,
        };

        let generation = self.generation(request.company_id, &package.project_id)?;
        let project_id = DomainId::new(package.project_id);

        Ok(CoordinationSnapshot {
            company_id: DomainId::new(request.company_id),
            // §16 的「工作组」在本库里就是 `issues.project_id`（D7）。
            work_group_id: project_id.clone(),
            project_id,
            work_package: request.package.clone(),
            trigger: request.trigger,
            evidence_revision: request.evidence_revision.clone(),
            last_assessed_revision: request.last_assessed_revision.clone(),
            generation,
            incumbent,
            impact: ImpactScope {
                affected: request.impact.clone(),
            },
        })
    }

    /// 规划候选：本项目里可能承接本包的主体，连同四类事实（P9 4.5a，design D21）。
    ///
    /// 三条口径，每条都说清「为什么不是另一种」：
    ///
    /// 1. **枚举源是 `project_members`（`active = 1`）**。不是 `members`：那是公司级身份，
    ///    「在公司里」不等于「能接这个项目的工作」。也不是 `grants`：许可是**过滤项**，
    ///    从许可见枚举会把「许可还在、成员资格已撤」的主体算成候选。`project_members`
    ///    是库里唯一「某主体在某项目里」的表达，撤销有 `active` 与修订号可查。
    /// 2. **授权、容量、独立性复用研判的同三个方法**，不另写 SQL。两处对同一件事给出不同结论
    ///    才是真缺陷，而这两处读的是同一批行。
    /// 3. **能力如实报 `Missing`**：`invocations` 有适配器却没有主体列，
    ///    `agent_org_metadata` 只有汇报线，`adapter_capabilities` 没有主体维度。
    ///    能凑出来的只有「这个人在别的包上用过哪个适配器」——那是推断不是事实，
    ///    与「不拿 `adapter_capabilities` 反推适配器」是同一条纪律。
    ///    后果照实说：需要核能力的移交（能力缺口驱动的那一类）在装配侧恒为「判不了」。
    pub fn planning_candidates(
        &self,
        company_id: &str,
        issue_uid: &str,
    ) -> Result<PlanningCandidates, CoordinationFactsError> {
        let package = self.package(company_id, issue_uid)?;
        let project_id = package.project_id;
        let mut stmt = self
            .conn
            .prepare(
                "SELECT principal_id FROM project_members
                 WHERE company_id = ?1 AND project_id = ?2 AND active = 1
                 ORDER BY principal_id",
            )
            .map_err(|err| CoordinationFactsError::unreadable("project_members", err))?;
        let principals = stmt
            .query_map(params![company_id, &project_id], |row| {
                row.get::<_, String>(0)
            })
            .map_err(|err| CoordinationFactsError::unreadable("project_members", err))?;

        let mut candidates = Vec::new();
        for principal in principals {
            let principal = principal
                .map_err(|err| CoordinationFactsError::unreadable("project_members", err))?;
            let authorization = self.authorization(company_id, Some(&principal), &project_id)?;
            let capacity = self.capacity(company_id, issue_uid, Some(&principal))?;
            let independence = self.independence(company_id, issue_uid, Some(&principal))?;
            candidates.push(ReorgCandidate {
                // 授权结论投影成范围键：`Granted` 才有本项目这个键，撤权与越界都是空列表。
                // 「一条授权记录都没有」在研判口径里是 `Missing`，这里照抄——
                // 那表示「许可这份依据不存在」，不是「此人明确没权限」。
                granted_scopes: match authorization {
                    Fact::Known(AuthorizationStanding::Granted { .. }) => {
                        Fact::Known(vec![project_id.clone()])
                    }
                    Fact::Known(_) => Fact::Known(Vec::new()),
                    Fact::Missing => Fact::Missing,
                    Fact::Unknown => Fact::Unknown,
                },
                capacity_available: match capacity {
                    Fact::Known(CapacityStanding::Available) => Fact::Known(true),
                    Fact::Known(CapacityStanding::Saturated) => Fact::Known(false),
                    Fact::Missing => Fact::Missing,
                    Fact::Unknown => Fact::Unknown,
                },
                independent: match independence {
                    Fact::Known(IndependenceStanding::Independent) => Fact::Known(true),
                    Fact::Known(IndependenceStanding::Conflict { .. }) => Fact::Known(false),
                    Fact::Missing => Fact::Missing,
                    Fact::Unknown => Fact::Unknown,
                },
                capabilities: Fact::Missing,
                principal_id: principal,
            });
        }
        Ok(PlanningCandidates {
            project_id,
            candidates,
        })
    }

    /// 工作包归属。`project_id` 为空是**错误**而不是「用公司当组」：
    /// 代次按组计（D7），替空值补一个组等于凭空造一个代次序列。
    fn package(
        &self,
        company_id: &str,
        issue_uid: &str,
    ) -> Result<PackageRow, CoordinationFactsError> {
        let row: Option<(Option<String>, Option<String>)> = self
            .conn
            .query_row(
                "SELECT project_id, owner_id FROM issues WHERE company_id = ?1 AND uid = ?2",
                params![company_id, issue_uid],
                |row| {
                    Ok((
                        row.get::<_, Option<String>>(0)?,
                        row.get::<_, Option<String>>(1)?,
                    ))
                },
            )
            .optional()
            .map_err(|err| CoordinationFactsError::unreadable("issues", err))?;

        let (project_id, owner_id) =
            row.ok_or_else(|| CoordinationFactsError::PackageNotFound {
                issue_uid: issue_uid.to_string(),
            })?;
        let project_id = project_id
            .filter(|value| !value.trim().is_empty())
            .ok_or_else(|| CoordinationFactsError::PackageWithoutProject {
                issue_uid: issue_uid.to_string(),
            })?;
        Ok(PackageRow {
            project_id,
            // 空串与 NULL 一样处理：`owner_id = ''` 是一个没人能承担的主体。
            owner_id: owner_id.filter(|value| !value.trim().is_empty()),
        })
    }

    /// 认领事实。
    ///
    /// 队列键的约定是 `issue:{工作包}`（`control_api` 的派发路径就是这么写的）。
    /// 认领的**身份**是「队列键 + 租约令牌」：令牌由 `claim_in` 在 CAS 成功时递增，
    /// 同一队列的两次认领因此不共用一个 `claim_id`。
    ///
    /// 三种情形分开表达，不合并：
    /// - 没有队列行 → `Missing`（从没被派发过）→ 研判判待决；
    /// - 有行但不在 running → 记录在、已释放 → 研判请求移交（`IncumbentLost`）；
    /// - 有行在 running 却既无 `lease_owner` 也无 owner → `Unknown`（判不了是谁）。
    fn claim(
        &self,
        company_id: &str,
        issue_uid: &str,
        owner_id: Option<&str>,
    ) -> Result<Fact<Claim>, CoordinationFactsError> {
        let queue_key = format!("issue:{issue_uid}");
        let row: Option<(String, Option<String>, i64)> = self
            .conn
            .query_row(
                "SELECT state, lease_owner, lease_token FROM work_queue
                 WHERE company_id = ?1 AND queue_key = ?2",
                params![company_id, queue_key],
                |row| {
                    Ok((
                        row.get::<_, String>(0)?,
                        row.get::<_, Option<String>>(1)?,
                        row.get::<_, i64>(2)?,
                    ))
                },
            )
            .optional()
            .map_err(|err| CoordinationFactsError::unreadable("work_queue", err))?;

        let Some((state, lease_owner, token)) = row else {
            return Ok(Fact::Missing);
        };
        let lease_owner = lease_owner.filter(|value| !value.trim().is_empty());
        let active = state == "running" && lease_owner.is_some();
        let claimant = lease_owner.or_else(|| owner_id.map(str::to_string));
        let Some(claimant) = claimant else {
            return Ok(Fact::Unknown);
        };
        Ok(Fact::Known(Claim {
            claim_id: DomainId::new(format!("{queue_key}#{token}")),
            claimant: DomainId::new(claimant),
            // 认领瞬间的包侧代次没有被留存（1.11 登记的那条数据缺口），这里取**组装时刻**
            // 的包侧代次。研判不读这个字段；读它的人必须知道这个时点，
            // 而不是把它当成「认领那一刻的值」。
            claimed_generation: self.package_generation(company_id, issue_uid)?,
            active,
        }))
    }

    /// 包侧代次（`work_package_tiers`，一包一行）。没有行 → 1：`030` 定义的初始代次，
    /// 是**定义过的初始状态**，不是替缺失行编一个默认值。
    fn package_generation(
        &self,
        company_id: &str,
        issue_uid: &str,
    ) -> Result<u64, CoordinationFactsError> {
        let value: Option<i64> = self
            .conn
            .query_row(
                "SELECT generation FROM work_package_tiers WHERE company_id = ?1 AND issue_uid = ?2",
                params![company_id, issue_uid],
                |row| row.get(0),
            )
            .optional()
            .map_err(|err| CoordinationFactsError::unreadable("work_package_tiers", err))?;
        Ok(match value {
            Some(generation) if generation >= 1 => generation as u64,
            Some(generation) => {
                return Err(CoordinationFactsError::UnknownValue {
                    field: "work_package_tiers.generation",
                    value: generation.to_string(),
                });
            }
            None => 1,
        })
    }

    /// 组织代次（组级，D7）。没有组级行 → 1：代次行是「发生过一次有效改组」的证据，
    /// 初始代次 1 本来就不落行（`030`）。这是定义好的初始状态，不是补一个默认值。
    fn generation(
        &self,
        company_id: &str,
        project_id: &str,
    ) -> Result<Fact<u64>, CoordinationFactsError> {
        let max: i64 = self
            .conn
            .query_row(
                "SELECT COALESCE(MAX(generation), 0) FROM organization_generations
                 WHERE company_id = ?1 AND project_id = ?2",
                params![company_id, project_id],
                |row| row.get(0),
            )
            .map_err(|err| CoordinationFactsError::unreadable("organization_generations", err))?;
        Ok(Fact::Known(if max >= 1 { max as u64 } else { 1 }))
    }

    /// 授权事实：现任的**派工**授权是否允许继续做这个包。
    ///
    /// 为什么认 `Dispatch` 这一个权限：研判问的是「能不能继续把活交给它」，
    /// 库里与这件事对应的权限只有派工（`Accept` 是验收、`ManageScope` 是改范围）。
    /// 这条选择写在这里而不是散在查询里：换成别的权限，等于换了判定的含义。
    ///
    /// 撤权是**水位**语义（`authorization_revocations` 的主键是修订号）：
    /// 撤权修订不早于授权修订即视为已撤——「按哪一版授权判的」不能被追溯改掉。
    fn authorization(
        &self,
        company_id: &str,
        claimant: Option<&str>,
        project_id: &str,
    ) -> Result<Fact<AuthorizationStanding>, CoordinationFactsError> {
        let Some(principal) = claimant else {
            return Ok(Fact::Unknown);
        };
        let mut stmt = self
            .conn
            .prepare(
                "SELECT revision, project_id FROM grants
                 WHERE company_id = ?1 AND principal_id = ?2 AND permission = ?3 AND active = 1
                 ORDER BY revision DESC, project_id",
            )
            .map_err(|err| CoordinationFactsError::unreadable("grants", err))?;
        let rows = stmt
            .query_map(
                params![company_id, principal, permission_str(Permission::Dispatch)],
                |row| Ok((row.get::<_, i64>(0)?, row.get::<_, Option<String>>(1)?)),
            )
            .map_err(|err| CoordinationFactsError::unreadable("grants", err))?;

        let mut covering: Option<u64> = None;
        let mut newest: Option<u64> = None;
        for row in rows {
            let (revision, grant_project) =
                row.map_err(|err| CoordinationFactsError::unreadable("grants", err))?;
            if revision < 1 {
                return Err(CoordinationFactsError::UnknownValue {
                    field: "grants.revision",
                    value: revision.to_string(),
                });
            }
            let revision = revision as u64;
            newest = Some(newest.map_or(revision, |seen: u64| seen.max(revision)));
            let covers = grant_project
                .as_deref()
                .is_none_or(|scope| scope == project_id);
            if covers {
                covering = Some(covering.map_or(revision, |seen: u64| seen.max(revision)));
            }
        }

        let Some(revision) = covering else {
            // 有授权但都不覆盖本项目 → 范围不覆盖；一条授权都没有 → 记录缺失。
            return Ok(match newest {
                Some(_) => Fact::Known(AuthorizationStanding::OutOfScope {
                    required: project_id.to_string(),
                }),
                None => Fact::Missing,
            });
        };

        let watermark: Option<i64> = self
            .conn
            .query_row(
                "SELECT MAX(revision) FROM authorization_revocations
                 WHERE company_id = ?1 AND (principal_id IS NULL OR principal_id = ?2)",
                params![company_id, principal],
                |row| row.get(0),
            )
            .map_err(|err| CoordinationFactsError::unreadable("authorization_revocations", err))?;

        Ok(match watermark {
            Some(revoked) if revoked >= 1 && (revoked as u64) >= revision => {
                Fact::Known(AuthorizationStanding::Revoked {
                    revision: revoked as u64,
                })
            }
            _ => Fact::Known(AuthorizationStanding::Granted { revision }),
        })
    }

    /// 预算事实：只看请求给出的那一维度。
    ///
    /// 上限缺行 → `Missing`。按 `u32::MAX` 或「不限」处理等于把「没配」当成「随便花」，
    /// 而这条正是 `budget_admission` 拒付时最常见的争议点。
    fn budget(
        &self,
        company_id: &str,
        probe: BudgetProbe<'_>,
    ) -> Result<Fact<BudgetStanding>, CoordinationFactsError> {
        let limit: Option<i64> = self
            .conn
            .query_row(
                "SELECT limit_value FROM budget_limits
                 WHERE company_id = ?1 AND scope_kind = ?2 AND scope_id = ?3
                   AND dimension = ?4 AND currency = ?5",
                params![
                    company_id,
                    probe.scope_kind.as_str(),
                    probe.scope_id,
                    probe.dimension.as_str(),
                    probe.currency
                ],
                |row| row.get(0),
            )
            .optional()
            .map_err(|err| CoordinationFactsError::unreadable("budget_limits", err))?;
        let Some(limit) = limit else {
            return Ok(Fact::Missing);
        };

        let (confirmed, reserved, risk) = self.usage(company_id, probe)?;
        let available = limit - confirmed - reserved - risk;
        Ok(Fact::Known(if available <= 0 {
            BudgetStanding::Exhausted
        } else {
            BudgetStanding::Sufficient
        }))
    }

    /// 某层级某维度的 C/R/U。与 `UnitOfWork::usage_for_scope` 同一口径（不按 state 过滤：
    /// 已取消的预留写的是 0，过滤与不过滤结果相同；而 `risk` 行正是「结果未知」的占用，
    /// 过滤掉它会把待对账的额度当成可用）。
    fn usage(
        &self,
        company_id: &str,
        probe: BudgetProbe<'_>,
    ) -> Result<(i64, i64, i64), CoordinationFactsError> {
        const SELECT: &str = "SELECT COALESCE(SUM(confirmed_value), 0),
                                     COALESCE(SUM(reserved_value), 0),
                                     COALESCE(SUM(risk_value), 0)
                              FROM reservations WHERE company_id = ?1";
        let dimension = probe.dimension.as_str();
        let currency = probe.currency;
        let scope_id = probe.scope_id;
        // 与 `usage_for_scope` 逐分支对应：换个 scope 就换一列过滤，不做字符串拼接拼列名。
        let sql = match probe.scope_kind {
            BudgetScopeKind::Company => format!("{SELECT} AND dimension = ?2 AND currency = ?3"),
            BudgetScopeKind::Project => {
                format!("{SELECT} AND project_id = ?2 AND dimension = ?3 AND currency = ?4")
            }
            BudgetScopeKind::Agent => {
                format!("{SELECT} AND agent_id = ?2 AND dimension = ?3 AND currency = ?4")
            }
            BudgetScopeKind::Run => {
                format!("{SELECT} AND run_id = ?2 AND dimension = ?3 AND currency = ?4")
            }
            BudgetScopeKind::WorkPackage => {
                format!("{SELECT} AND work_package_id = ?2 AND dimension = ?3 AND currency = ?4")
            }
        };
        let read = |row: &rusqlite::Row<'_>| -> rusqlite::Result<(i64, i64, i64)> {
            Ok((row.get(0)?, row.get(1)?, row.get(2)?))
        };
        let result = match probe.scope_kind {
            BudgetScopeKind::Company => {
                self.conn
                    .query_row(&sql, params![company_id, dimension, currency], read)
            }
            _ => self.conn.query_row(
                &sql,
                params![company_id, scope_id, dimension, currency],
                read,
            ),
        };
        result.map_err(|err| CoordinationFactsError::unreadable("reservations", err))
    }

    /// 容量事实：**上限**读 `budget_limits` 的 `concurrency` 维，**占用**数在跑的队列行。
    ///
    /// 两级上限（先主体、后工作包）：派工是按主体限并发的，按包限并发表达的是
    /// 「同一个包不许并行跑两份」。两级的占用口径不同，所以分别数：
    /// 主体级数「该主体在跑几个队列」，包级数「该包在跑几个队列」。
    /// 两级都没有上限行 → `Missing`（没配 ≠ 不限）。
    fn capacity(
        &self,
        company_id: &str,
        issue_uid: &str,
        claimant: Option<&str>,
    ) -> Result<Fact<CapacityStanding>, CoordinationFactsError> {
        let Some(agent_id) = claimant else {
            return Ok(Fact::Unknown);
        };
        if let Some(limit) = self.concurrency_limit(company_id, BudgetScopeKind::Agent, agent_id)? {
            let occupied: i64 = self
                .conn
                .query_row(
                    "SELECT COUNT(*) FROM work_queue
                     WHERE company_id = ?1 AND lease_owner = ?2 AND state = 'running'",
                    params![company_id, agent_id],
                    |row| row.get(0),
                )
                .map_err(|err| CoordinationFactsError::unreadable("work_queue", err))?;
            return Ok(Fact::Known(saturate(limit, occupied)));
        }
        if let Some(limit) =
            self.concurrency_limit(company_id, BudgetScopeKind::WorkPackage, issue_uid)?
        {
            let occupied: i64 = self
                .conn
                .query_row(
                    "SELECT COUNT(*) FROM work_queue
                     WHERE company_id = ?1 AND queue_key = ?2 AND state = 'running'",
                    params![company_id, format!("issue:{issue_uid}")],
                    |row| row.get(0),
                )
                .map_err(|err| CoordinationFactsError::unreadable("work_queue", err))?;
            return Ok(Fact::Known(saturate(limit, occupied)));
        }
        Ok(Fact::Missing)
    }

    /// `concurrency` 维的上限。币种恒为空串：非金额维度不带币种（§11.1）。
    fn concurrency_limit(
        &self,
        company_id: &str,
        scope_kind: BudgetScopeKind,
        scope_id: &str,
    ) -> Result<Option<i64>, CoordinationFactsError> {
        self.conn
            .query_row(
                "SELECT limit_value FROM budget_limits
                 WHERE company_id = ?1 AND scope_kind = ?2 AND scope_id = ?3
                   AND dimension = 'concurrency' AND currency = ''",
                params![company_id, scope_kind.as_str(), scope_id],
                |row| row.get(0),
            )
            .optional()
            .map_err(|err| CoordinationFactsError::unreadable("budget_limits", err))
    }

    /// 依赖事实：`work_package_states.blockers` **原样**带出。
    ///
    /// 这一列装的是「这个包当前被什么挡着」，不只上游依赖（含「验证失败：…」）。
    /// 改写成「依赖未完成」会把未知改写成已知——与 `UnmetCondition::justifies_regroup`
    /// 不把预算说成改组理由是同一件事的两面。
    fn dependency(
        &self,
        company_id: &str,
        issue_uid: &str,
        revision_id: &str,
    ) -> Result<Fact<DependencyStanding>, CoordinationFactsError> {
        let blockers: Option<String> = self
            .conn
            .query_row(
                "SELECT blockers FROM work_package_states
                 WHERE company_id = ?1 AND issue_uid = ?2 AND revision_id = ?3",
                params![company_id, issue_uid, revision_id],
                |row| row.get(0),
            )
            .optional()
            .map_err(|err| CoordinationFactsError::unreadable("work_package_states", err))?;
        let Some(blockers) = blockers else {
            // 没有这一修订的推进状态行 = 没有记录，不是「无依赖」。
            return Ok(Fact::Missing);
        };
        let items = split_list(&blockers);
        if items.is_empty() {
            return Ok(Fact::Known(DependencyStanding::Clear));
        }
        Ok(Fact::Known(DependencyStanding::Blocked {
            blocker: items.join("；"),
        }))
    }

    /// 独立性事实：现任是否**既是本包成果的产出者、又是它的验收批准者**。
    ///
    /// 口径（本轮冻结，design D18 逐条写明）：
    ///
    /// 1. **一跳就够**。`acceptances.work_package_revision` 本身就是
    ///    `work_package_revisions.revision_id`，而那张表直接带 `issue_uid`。
    ///    原计划的「包 → 成果 → 接受」两跳是多余的：成果表（`artifacts`）**没有**指向
    ///    工作包的列，经成果找包只能拿标题或项目去猜，那不是关联。
    /// 2. **冲突只认自产自验**（`actor_id = produced_by = 现任`）。「现任评审过同伴的成果」
    ///    不算冲突：评审本来就是委派给别人的复核角色，把它算成冲突会让所有做过评审的人
    ///    都不能继续执行本包（一次误判就是一次不该发生的移交）。
    ///    这条口径另有事实依据：`decide_acceptance` 的 I-51 守卫已经拦掉 agent 自批，
    ///    所以库里能留下的「自己批自己」只有人类主体写的那一种——本查询正是去发现它
    ///    （以及绕过应用直接写库留下的那一类）。
    /// 3. **范围取本包全部修订**，不只当前修订：只看当前修订等于「换个修订号就洗白」。
    /// 4. **一条当前验收都没有 → `Missing`**。判据是「比对验收主体与承担者」，
    ///    没有验收主体就没有可比对的对象。这与依赖事实「没有状态行 → Missing」同一条纪律，
    ///    后果也照实说：**首次验收之前，本事实判不了**，研判只能给出待决。
    /// 5. **批准者点得到、产出者点不到 → `Unknown`**。`artifact_revisions` 缺行是数据损坏
    ///    （该表没有删除路径），此时「是不是自己批自己」无法回答；报 `Independent` 会把
    ///    「查不到」写成「查过了没有」，正是本模块拒绝的那种默认值。
    fn independence(
        &self,
        company_id: &str,
        issue_uid: &str,
        claimant: Option<&str>,
    ) -> Result<Fact<IndependenceStanding>, CoordinationFactsError> {
        let Some(claimant) = claimant else {
            return Ok(Fact::Unknown);
        };
        let mut stmt = self
            .conn
            .prepare(
                "SELECT a.actor_id, r.produced_by, a.work_package_revision
                 FROM acceptances a
                 JOIN work_package_revisions w
                   ON w.company_id = a.company_id AND w.revision_id = a.work_package_revision
                 LEFT JOIN artifact_revisions r
                   ON r.company_id = a.company_id AND r.revision_id = a.artifact_revision
                 WHERE a.company_id = ?1 AND w.issue_uid = ?2 AND a.superseded_by IS NULL
                 ORDER BY a.accepted_at_ms, a.acceptance_id",
            )
            .map_err(|err| CoordinationFactsError::unreadable("acceptances", err))?;
        let rows = stmt
            .query_map(params![company_id, issue_uid], |row| {
                Ok((
                    row.get::<_, String>(0)?,
                    row.get::<_, Option<String>>(1)?,
                    row.get::<_, String>(2)?,
                ))
            })
            .map_err(|err| CoordinationFactsError::unreadable("acceptances", err))?;

        let mut reviewed = false;
        for row in rows {
            let (actor, produced_by, package_revision) =
                row.map_err(|err| CoordinationFactsError::unreadable("acceptances", err))?;
            reviewed = true;
            if actor != claimant {
                continue;
            }
            match produced_by {
                Some(producer) if producer == claimant => {
                    return Ok(Fact::Known(IndependenceStanding::Conflict {
                        reason: format!(
                            "自产自验：{claimant} 既是工作包修订 {package_revision} 所出成果的产出者，\
                             又是其验收批准者"
                        ),
                    }));
                }
                // 产出者点不到：判不了，不降级成「独立」。
                None => return Ok(Fact::Unknown),
                Some(_) => {}
            }
        }
        if !reviewed {
            return Ok(Fact::Missing);
        }
        Ok(Fact::Known(IndependenceStanding::Independent))
    }

    /// 能力事实：现任所在的**执行环境**是否声明覆盖本包所需的执行保证。
    ///
    /// 三步，每步都有库内来源，缺一步就报缺，不补默认值：
    ///
    /// 1. **现任在哪个执行环境里跑**：`invocations` 里该包修订最近一条的
    ///    `(adapter_id, adapter_version)`。没有调用记录 → `Missing`（从没执行过，
    ///    「它的执行环境」无从谈起）。**不拿 `adapter_capabilities` 反推适配器**：
    ///    那张表没有主体维度，反推出来的「现任适配器」是编的。
    /// 2. **本包要求几级**：`handoff_snapshots` 里该包修订最近一条快照的 `level`，
    ///    经 `RequiredGuarantees::for_handoff` 转成所需保证。没有交接快照 → `Missing`：
    ///    现任不是任何一次交接的接续者，它的准入要求由派工方决定、库里没有记录。
    ///    **不能把「没有交接」当成 L1**——那是把「从未交接」写成「不需要保证」。
    /// 3. **声明是否覆盖**：逐槽查 `adapter_capabilities`。判定顺序照抄
    ///    `capability_dispatch::filter_reasons`：缺槽 → 判不了；过期先于等级；
    ///    再看 supported / unsupported / unknown。两处对同一个包给出不同结论才是真缺陷，
    ///    所以这里不另立一套口径。
    ///
    ///    **按 `slot().as_str()` 查，不是 `guarantee.as_str()`**：这两套名字不一样
    ///    （`Guarantee::SessionRecovery` 的槽名是 `recovery`，而它自己的名字是
    ///    `session_recovery`）。查错名字不会报错，只会每次都「查不到声明」进而判成
    ///    `Unknown`——每个 L3 包都装不出能力，而且看上去像是数据没配。
    fn capability(
        &self,
        company_id: &str,
        package: &WorkPackageRef,
        claimant: Option<&str>,
        now_ms: i64,
    ) -> Result<Fact<Capability>, CoordinationFactsError> {
        if claimant.is_none() {
            return Ok(Fact::Unknown);
        }
        let adapter: Option<(String, String)> = self
            .conn
            .query_row(
                "SELECT adapter_id, adapter_version FROM invocations
                 WHERE company_id = ?1 AND work_package_revision = ?2
                 ORDER BY created_at_ms DESC, invocation_id DESC
                 LIMIT 1",
                params![company_id, package.revision_id.as_str()],
                |row| Ok((row.get(0)?, row.get(1)?)),
            )
            .optional()
            .map_err(|err| CoordinationFactsError::unreadable("invocations", err))?;
        let Some((adapter_id, adapter_version)) = adapter else {
            return Ok(Fact::Missing);
        };

        let snapshot: Option<(String, i64)> = self
            .conn
            .query_row(
                "SELECT level, registered_at_ms FROM handoff_snapshots
                 WHERE company_id = ?1 AND issue_id = ?2 AND work_package_revision = ?3
                 ORDER BY snapshot_seq DESC
                 LIMIT 1",
                params![
                    company_id,
                    package.issue_uid.as_str(),
                    package.revision_id.as_str()
                ],
                |row| Ok((row.get(0)?, row.get(1)?)),
            )
            .optional()
            .map_err(|err| CoordinationFactsError::unreadable("handoff_snapshots", err))?;
        let Some((level_text, registered_at_ms)) = snapshot else {
            return Ok(Fact::Missing);
        };
        let Some(level) = HandoffLevel::parse(&level_text) else {
            return Err(CoordinationFactsError::UnknownValue {
                field: "handoff_snapshots.level",
                value: level_text,
            });
        };

        let adapter = DomainId::new(adapter_id);
        let required = RequiredGuarantees::for_handoff(level);
        // 判定所用依据里**最旧**的一份：一组声明都成立时，结论的可信度受最旧那条限制。
        // 起点是交接快照的登记时刻——它就是「本包要求几级」这份依据的观测时点。
        let mut oldest_observed = registered_at_ms;
        for guarantee in required.iter() {
            let slot = guarantee.slot().as_str().to_string();
            let row: Option<(String, i64, Option<i64>)> = self
                .conn
                .query_row(
                    "SELECT level, observed_at_ms, expires_at_ms FROM adapter_capabilities
                     WHERE adapter_id = ?1 AND adapter_version = ?2 AND capability = ?3",
                    params![adapter.as_str(), adapter_version, slot],
                    |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
                )
                .optional()
                .map_err(|err| CoordinationFactsError::unreadable("adapter_capabilities", err))?;
            // 缺槽与「声明为 unknown」同处置：说不了「支持」也说不了「不支持」，
            // 与 `filter_reasons` 一致（那里也把缺槽归到 Unknown）。
            let Some((declared, observed_at_ms, expires_at_ms)) = row else {
                return Ok(Fact::Unknown);
            };
            if expires_at_ms.is_some_and(|expires| expires <= now_ms) {
                return Ok(Fact::Known(Capability::Expired { adapter, slot }));
            }
            match declared.as_str() {
                "supported" => oldest_observed = oldest_observed.min(observed_at_ms),
                "unsupported" => {
                    return Ok(Fact::Known(Capability::Insufficient {
                        adapter,
                        missing_capability: slot,
                    }));
                }
                "unknown" => return Ok(Fact::Unknown),
                other => {
                    return Err(CoordinationFactsError::UnknownValue {
                        field: "adapter_capabilities.level",
                        value: other.to_string(),
                    });
                }
            }
        }
        Ok(Fact::Known(Capability::Sufficient {
            adapter,
            observed_at_ms: oldest_observed,
        }))
    }
}

// ---------------------------------------------------------------------------
// 4.1c 回应 D18 二的三条阻塞：两条的答案是「换一个提问对象」，不是「补一张表」
// ---------------------------------------------------------------------------
//
// ① 「这份声明是关于现任的吗」→ 改成按**执行环境**问。现任（`lease_owner`）确实没有适配器维度，
//    但「它在哪儿跑」有记录：`invocations` 里该包修订最近一条。这不是猜，是把问题从
//    「谁」换成「在哪个环境里」，而这个环境的记录是派工时写下的。
// ② 「本包需要哪些保证」→ 来源是 `handoff_snapshots.level`：现任若是一次交接的接续者，
//    那次交接的等级就是它必须撑住的等级（L3 要会话恢复 + 可靠观察，L2 只要可靠观察）。
//    **只对「接续者」成立**，所以没有交接快照时报 `Missing` 而不是按 L1 处理：
//    后者会把「从未交接」写成「不需要保证」，而 L1 是「资料交接」这个**发生过**的形态。
// ③ 「判的是哪一版声明」→ 库里从来没有修订号，于是不再假装有：`Capability` 改带
//    `adapter` 与 `observed_at_ms`（design D19），审计引用「按哪一次观测判的」。
//    原 `declaration_revision` 字段已删——它没有任何库内来源，留着只能被填成假值。

/// 占用达到上限即饱和。上限为 0 时零占用也算饱和：那是「不许跑」，不是「随便跑」。
fn saturate(limit: i64, occupied: i64) -> CapacityStanding {
    if occupied >= limit {
        CapacityStanding::Saturated
    } else {
        CapacityStanding::Available
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn saturation_is_reached_at_the_limit_not_after_it() {
        assert_eq!(saturate(3, 2), CapacityStanding::Available);
        assert_eq!(saturate(3, 3), CapacityStanding::Saturated);
        assert_eq!(saturate(3, 4), CapacityStanding::Saturated);
        // 上限 0 = 不许跑：零占用也饱和。
        assert_eq!(saturate(0, 0), CapacityStanding::Saturated);
    }
}
