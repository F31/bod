//! 一次协调运行的记录（P9 / v1.3.4 §16）。
//!
//! 为什么有这个模块：§16 要求协调组件的放行证据必须记录六项——触发证据修订、研判分支、
//! **规划调用次数**、提交结果、认领、前后组织代次。前三项里只有「规划调用次数」无法从
//! 既有事实推出：它是**调用方**的行为，纯函数自己数不了。没有「一次运行」这个对象，
//! 六项只能散在日志里，于是「调了 0 次」与「根本没接上」不可区分——那正是这类门槛
//! 最容易出假绿的地方。
//!
//! 本模块只做两件事：把六个分支与三种提交结果写成闭合枚举，并在写库前拦住四种
//! 自相矛盾的组合。**库层还有同名的 CHECK 兜底**（`028`），两层都要在：
//! 应用层给得出具体错误码，库层保证绕过应用层也写不进去。
//!
//! 不在这里做的事：
//! - 不判「该走哪个分支」——那是任务研判（`bod-core`）的职责；
//! - 不提交任何业务状态——那是项目协调的职责；
//! - 不做授权过滤——读取只按公司限定，可见性由调用方判定。

use crate::store::{SqliteStore, StoreError};

/// 触发一次协调运行的来源。新增来源要同步 `028` 的 CHECK。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TriggerKind {
    /// 证据修订变化（新观察、新验收、新覆盖结论）。
    EvidenceChange,
    /// 授权变化（授予、撤权、换人）。
    AuthorizationChange,
    /// 观察到达（定时或外部推送）。
    Observation,
    /// 人工发起。
    Manual,
    /// 对账结束后的推进。
    Reconcile,
}

impl TriggerKind {
    pub const ALL: [Self; 5] = [
        Self::EvidenceChange,
        Self::AuthorizationChange,
        Self::Observation,
        Self::Manual,
        Self::Reconcile,
    ];

    pub fn as_str(&self) -> &'static str {
        match self {
            Self::EvidenceChange => "evidence-change",
            Self::AuthorizationChange => "authorization-change",
            Self::Observation => "observation",
            Self::Manual => "manual",
            Self::Reconcile => "reconcile",
        }
    }

    pub fn parse(value: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|kind| kind.as_str() == value)
    }
}

/// 研判给出的下一个可行动作（v1.3.4 §二之一 的六个分支）。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Branch {
    /// 直接处理：现任适格，沿当前工作包继续。
    DirectHandle,
    /// 局部重验：只重验受影响范围，不改分工。
    LocalRevalidate,
    /// 补证：缺证据，先取证据再谈结论。
    GatherEvidence,
    /// 暂停：明确停下来，等外部条件。
    Pause,
    /// 待决：依据不足，需要人或有权限的主体决定。
    Pending,
    /// 请求调整：现分工不满足执行条件，进入组织调整规划。
    RequestAdjustment,
}

impl Branch {
    pub const ALL: [Self; 6] = [
        Self::DirectHandle,
        Self::LocalRevalidate,
        Self::GatherEvidence,
        Self::Pause,
        Self::Pending,
        Self::RequestAdjustment,
    ];

    pub fn as_str(&self) -> &'static str {
        match self {
            Self::DirectHandle => "direct-handle",
            Self::LocalRevalidate => "local-revalidate",
            Self::GatherEvidence => "gather-evidence",
            Self::Pause => "pause",
            Self::Pending => "pending",
            Self::RequestAdjustment => "request-adjustment",
        }
    }

    pub fn parse(value: &str) -> Option<Self> {
        Self::ALL
            .into_iter()
            .find(|branch| branch.as_str() == value)
    }

    /// 这个分支是否必须调用过规划。**只有请求调整需要**：
    /// 其余五个分支要么是「不需要改」，要么是「还没到改的时候」，
    /// 调了规划就说明分支判断本身有问题。
    pub fn requires_planning(&self) -> bool {
        matches!(self, Self::RequestAdjustment)
    }
}

/// 这次运行最后有没有把结果写进权威状态。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CommitOutcome {
    /// 已提交。
    Committed,
    /// 提交被拒（授权/修订/代次不符）。
    Rejected,
    /// 本来就不该提交（直接处理、待决等分支）。
    NotCommitted,
}

impl CommitOutcome {
    pub const ALL: [Self; 3] = [Self::Committed, Self::Rejected, Self::NotCommitted];

    pub fn as_str(&self) -> &'static str {
        match self {
            Self::Committed => "committed",
            Self::Rejected => "rejected",
            Self::NotCommitted => "not-committed",
        }
    }

    pub fn parse(value: &str) -> Option<Self> {
        Self::ALL
            .into_iter()
            .find(|outcome| outcome.as_str() == value)
    }
}

/// 写一条运行记录所需的全部事实。字段与 §16 六项一一对应，不多不少。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RunDraft {
    pub company_id: String,
    pub project_id: String,
    pub trigger_kind: TriggerKind,
    /// 触发这次运行的证据修订。空串等于「不知道是哪一版触发的」，不是记录。
    pub trigger_revision: String,
    pub branch: Branch,
    /// 规划调用次数。整数，不接受「未知」。
    pub planning_calls: u32,
    pub commit_outcome: CommitOutcome,
    /// 未提交/被拒的原因；被拒时必填。
    pub commit_note: String,
    /// 认领。直接处理可能没有认领，`None` 与 `Some` 必须是两种可区分的事实。
    pub claim_id: Option<String>,
    /// 组织代次用 `u64`，与 `store::generations` 全线的读法一致。
    /// 这里原本是 `u32`，与 `latest_generation() -> u64` 每处都要转换一次——
    /// 转换失败时无处报错，只能伪造一个值，那正是本仓一直在拒绝的做法。
    pub generation_before: u64,
    pub generation_after: u64,
}

/// 落库后的运行记录。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CoordinationRun {
    pub run_id: String,
    pub draft: RunDraft,
    pub created_at_ms: i64,
}

/// 库层行。只在本模块与 `store::coordination` 之间传递，不对外暴露。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CoordinationRunRow {
    pub run_id: String,
    pub company_id: String,
    pub project_id: String,
    pub trigger_kind: String,
    pub trigger_revision: String,
    pub branch: String,
    pub planning_calls: u32,
    pub commit_outcome: String,
    pub commit_note: String,
    pub claim_id: Option<String>,
    pub generation_before: u64,
    pub generation_after: u64,
    pub created_at_ms: i64,
}

#[derive(Debug)]
pub enum RunError {
    /// 触发修订为空。
    TriggerRevisionRequired,
    /// 分支与规划调用次数矛盾。
    PlanningCallsMismatch {
        branch: Branch,
        planning_calls: u32,
    },
    /// 被拒却没写原因。
    RejectNeedsNote,
    /// 被拒却前移了代次。
    RejectAdvancesGeneration {
        before: u64,
        after: u64,
    },
    /// 提交成功却让代次倒退。
    GenerationWentBackwards {
        before: u64,
        after: u64,
    },
    /// 同一个 `run_id` 已经登记过。
    Duplicate(String),
    /// 库里出现了枚举之外的值（`028` 的 CHECK 挡不住历史数据或外部写入）。
    UnknownEnum {
        field: &'static str,
        value: String,
    },
    Store(StoreError),
}

impl RunError {
    /// 稳定码。CLI 与对账都按它分支，不按文案。
    pub fn code(&self) -> &'static str {
        match self {
            Self::TriggerRevisionRequired => "RUN_TRIGGER_REVISION_REQUIRED",
            Self::PlanningCallsMismatch { .. } => "RUN_PLANNING_CALLS_MISMATCH",
            Self::RejectNeedsNote => "RUN_REJECT_NEEDS_NOTE",
            Self::RejectAdvancesGeneration { .. } => "RUN_REJECT_ADVANCES_GENERATION",
            Self::GenerationWentBackwards { .. } => "RUN_GENERATION_WENT_BACKWARDS",
            Self::Duplicate(_) => "RUN_DUPLICATE",
            Self::UnknownEnum { .. } => "RUN_UNKNOWN_ENUM",
            Self::Store(_) => "RUN_STORE",
        }
    }

    pub fn explain(&self) -> String {
        match self {
            Self::TriggerRevisionRequired => {
                "运行记录必须写明触发它的证据修订：空值等于「不知道是哪一版触发」，那就不是记录"
                    .to_string()
            }
            Self::PlanningCallsMismatch {
                branch,
                planning_calls,
            } => format!(
                "分支 {} 与规划调用次数 {planning_calls} 矛盾：只有「请求调整」才该调用规划，\
                 其余分支调用次数必须是 0——次数不为 0 说明分支判断本身有问题",
                branch.as_str()
            ),
            Self::RejectNeedsNote => {
                "提交被拒必须写明原因：一句「拒绝了」事后无法核对，也不能据此重算".to_string()
            }
            Self::RejectAdvancesGeneration { before, after } => {
                format!("提交被拒（代次 {before} → {after}）：权威状态没有写入，代次就不可能前移")
            }
            Self::GenerationWentBackwards { before, after } => format!(
                "提交成功但代次倒退（{before} → {after}）：组织代次单调，倒退等于让旧代次复活"
            ),
            Self::Duplicate(run_id) => format!(
                "运行记录 {run_id} 已存在：一次运行只登记一次，重放要复用同一条而不是再写一条"
            ),
            Self::Store(err) => format!("存储失败：{err}"),
            Self::UnknownEnum { field, value } => format!(
                "库里的 {field} 取值为 {value:?}，不在枚举内：不认识的取值不能当成某个已知分支"
            ),
        }
    }
}

impl From<StoreError> for RunError {
    fn from(err: StoreError) -> Self {
        Self::Store(err)
    }
}

impl CoordinationRun {
    /// 校验并追加一条运行记录。
    ///
    /// `run_id` 由调用方给出：它是「这次运行」的身份，不由内容哈希决定——
    /// 两次内容相同的运行是两次运行，不是同一次的重复。
    pub fn record(
        store: &SqliteStore,
        run_id: &str,
        draft: RunDraft,
        created_at_ms: i64,
    ) -> Result<Self, RunError> {
        draft.validate()?;
        if !store.insert_coordination_run(&draft.to_row(run_id, created_at_ms))? {
            return Err(RunError::Duplicate(run_id.to_string()));
        }
        Ok(Self {
            run_id: run_id.to_string(),
            draft,
            created_at_ms,
        })
    }

    /// 在**调用方的事务里**登记（4.4）。与 [`Self::record`] 同一套校验与同一份 SQL，
    /// 区别只有事务归属：业务写入与这条记录必须同生共死，否则「提交成功但没有运行
    /// 记录」与「运行记录说提交了但业务没写」都会出现，而这两种都没法从库里分辨。
    pub fn record_in(
        store: &crate::store::UnitOfWork<'_>,
        run_id: &str,
        draft: RunDraft,
        created_at_ms: i64,
    ) -> Result<Self, RunError> {
        draft.validate()?;
        if !store.insert_coordination_run(&draft.to_row(run_id, created_at_ms))? {
            return Err(RunError::Duplicate(run_id.to_string()));
        }
        Ok(Self {
            run_id: run_id.to_string(),
            draft,
            created_at_ms,
        })
    }

    pub fn load(
        store: &SqliteStore,
        company_id: &str,
        run_id: &str,
    ) -> Result<Option<Self>, RunError> {
        match store.get_coordination_run(company_id, run_id)? {
            Some(row) => Ok(Some(row.into_run()?)),
            None => Ok(None),
        }
    }

    /// 按项目列出运行记录（时间升序，同毫秒按 `run_id` 定序）。
    pub fn list(
        store: &SqliteStore,
        company_id: &str,
        project_id: &str,
    ) -> Result<Vec<Self>, RunError> {
        store
            .list_coordination_runs(company_id, project_id)?
            .into_iter()
            .map(CoordinationRunRow::into_run)
            .collect()
    }
}

impl RunDraft {
    /// 落库用的行。两处入口共用，保证「独立写」与「同事务写」写的是同一组列。
    fn to_row(&self, run_id: &str, created_at_ms: i64) -> CoordinationRunRow {
        CoordinationRunRow {
            run_id: run_id.to_string(),
            company_id: self.company_id.clone(),
            project_id: self.project_id.clone(),
            trigger_kind: self.trigger_kind.as_str().to_string(),
            trigger_revision: self.trigger_revision.clone(),
            branch: self.branch.as_str().to_string(),
            planning_calls: self.planning_calls,
            commit_outcome: self.commit_outcome.as_str().to_string(),
            commit_note: self.commit_note.clone(),
            claim_id: self.claim_id.clone(),
            generation_before: self.generation_before,
            generation_after: self.generation_after,
            created_at_ms,
        }
    }

    /// 四条自相矛盾的组合。库层有同名 CHECK 兜底，这里先拦是为了给得出**具体**错误码。
    fn validate(&self) -> Result<(), RunError> {
        if self.trigger_revision.trim().is_empty() {
            return Err(RunError::TriggerRevisionRequired);
        }
        let needs = self.branch.requires_planning();
        let called = self.planning_calls >= 1;
        if needs != called {
            return Err(RunError::PlanningCallsMismatch {
                branch: self.branch,
                planning_calls: self.planning_calls,
            });
        }
        match self.commit_outcome {
            CommitOutcome::Rejected => {
                if self.commit_note.trim().is_empty() {
                    return Err(RunError::RejectNeedsNote);
                }
                if self.generation_after != self.generation_before {
                    return Err(RunError::RejectAdvancesGeneration {
                        before: self.generation_before,
                        after: self.generation_after,
                    });
                }
            }
            CommitOutcome::Committed => {
                if self.generation_after < self.generation_before {
                    return Err(RunError::GenerationWentBackwards {
                        before: self.generation_before,
                        after: self.generation_after,
                    });
                }
            }
            CommitOutcome::NotCommitted => {}
        }
        Ok(())
    }
}

impl CoordinationRunRow {
    fn into_run(self) -> Result<CoordinationRun, RunError> {
        let trigger_kind =
            TriggerKind::parse(&self.trigger_kind).ok_or_else(|| RunError::UnknownEnum {
                field: "trigger_kind",
                value: self.trigger_kind.clone(),
            })?;
        let branch = Branch::parse(&self.branch).ok_or_else(|| RunError::UnknownEnum {
            field: "branch",
            value: self.branch.clone(),
        })?;
        let commit_outcome =
            CommitOutcome::parse(&self.commit_outcome).ok_or_else(|| RunError::UnknownEnum {
                field: "commit_outcome",
                value: self.commit_outcome.clone(),
            })?;
        Ok(CoordinationRun {
            run_id: self.run_id,
            draft: RunDraft {
                company_id: self.company_id,
                project_id: self.project_id,
                trigger_kind,
                trigger_revision: self.trigger_revision,
                branch,
                planning_calls: self.planning_calls,
                commit_outcome,
                commit_note: self.commit_note,
                claim_id: self.claim_id,
                generation_before: self.generation_before,
                generation_after: self.generation_after,
            },
            created_at_ms: self.created_at_ms,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::BodConfig;

    const COMPANY: &str = "company-default";
    const PROJECT: &str = "project-1";

    fn store() -> SqliteStore {
        SqliteStore::in_memory(&BodConfig::default()).expect("内存库应可打开")
    }

    /// 直接处理：现任适格，一次规划都不该调。这是 A-T1 的形状。
    fn direct_draft() -> RunDraft {
        RunDraft {
            company_id: COMPANY.to_string(),
            project_id: PROJECT.to_string(),
            trigger_kind: TriggerKind::EvidenceChange,
            trigger_revision: "rev-7".to_string(),
            branch: Branch::DirectHandle,
            planning_calls: 0,
            commit_outcome: CommitOutcome::NotCommitted,
            commit_note: String::new(),
            claim_id: Some("claim-1".to_string()),
            generation_before: 2,
            generation_after: 2,
        }
    }

    fn adjustment_draft() -> RunDraft {
        RunDraft {
            branch: Branch::RequestAdjustment,
            planning_calls: 1,
            commit_outcome: CommitOutcome::Committed,
            commit_note: String::new(),
            generation_before: 2,
            generation_after: 3,
            ..direct_draft()
        }
    }

    #[test]
    fn a_direct_handle_records_zero_planning_calls_and_reads_back() {
        let store = store();
        let run = CoordinationRun::record(&store, "run-1", direct_draft(), 1_000)
            .expect("直接处理应可记录");

        let loaded = CoordinationRun::load(&store, COMPANY, "run-1")
            .expect("读取应成功")
            .expect("应存在");
        assert_eq!(loaded, run);
        assert_eq!(loaded.draft.planning_calls, 0);
        assert_eq!(loaded.draft.branch, Branch::DirectHandle);
        assert_eq!(loaded.draft.claim_id.as_deref(), Some("claim-1"));
        // 六项里最容易造假的那一项，读回来必须还是 0，而不是被默认值填成 0 又无法区分。
        assert_eq!(
            loaded.draft.generation_before,
            loaded.draft.generation_after
        );
    }

    #[test]
    fn requesting_an_adjustment_without_calling_the_planner_is_refused() {
        let store = store();
        let draft = RunDraft {
            planning_calls: 0,
            ..adjustment_draft()
        };
        let err = CoordinationRun::record(&store, "run-2", draft, 1_000)
            .expect_err("请求调整却没有调用规划，必须拒绝");
        assert_eq!(err.code(), "RUN_PLANNING_CALLS_MISMATCH");
        assert!(err.explain().contains("request-adjustment"), "{err:?}");
        assert_eq!(
            CoordinationRun::list(&store, COMPANY, PROJECT)
                .expect("列表应成功")
                .len(),
            0,
            "被拒的写入不能留下半条记录"
        );
    }

    #[test]
    fn a_branch_that_should_not_plan_cannot_record_a_planning_call() {
        let store = store();
        // 分支说「不需要改」，计数却说调用过规划：两者只能有一个是真的。
        for branch in [
            Branch::LocalRevalidate,
            Branch::GatherEvidence,
            Branch::Pause,
            Branch::Pending,
            Branch::DirectHandle,
        ] {
            let draft = RunDraft {
                branch,
                planning_calls: 2,
                ..direct_draft()
            };
            let err = CoordinationRun::record(&store, "run-x", draft, 1_000)
                .expect_err("不该调规划的分支不能记调用次数");
            assert_eq!(err.code(), "RUN_PLANNING_CALLS_MISMATCH", "{branch:?}");
        }
    }

    #[test]
    fn a_rejection_must_carry_a_reason() {
        let store = store();
        let draft = RunDraft {
            commit_outcome: CommitOutcome::Rejected,
            commit_note: "   ".to_string(),
            ..direct_draft()
        };
        let err =
            CoordinationRun::record(&store, "run-3", draft, 1_000).expect_err("被拒必须写原因");
        assert_eq!(err.code(), "RUN_REJECT_NEEDS_NOTE");
    }

    #[test]
    fn a_rejection_cannot_advance_the_generation() {
        let store = store();
        let draft = RunDraft {
            commit_outcome: CommitOutcome::Rejected,
            commit_note: "授权已撤".to_string(),
            generation_after: 3,
            ..direct_draft()
        };
        let err = CoordinationRun::record(&store, "run-4", draft, 1_000)
            .expect_err("被拒却前移代次，必须拒绝");
        assert_eq!(err.code(), "RUN_REJECT_ADVANCES_GENERATION");
        assert!(
            err.explain().contains('2') && err.explain().contains('3'),
            "{err:?}"
        );
    }

    #[test]
    fn a_committed_run_cannot_move_the_generation_backwards() {
        let store = store();
        let draft = RunDraft {
            generation_before: 3,
            generation_after: 2,
            ..adjustment_draft()
        };
        let err = CoordinationRun::record(&store, "run-5", draft, 1_000)
            .expect_err("代次单调，倒退必须拒绝");
        assert_eq!(err.code(), "RUN_GENERATION_WENT_BACKWARDS");
    }

    #[test]
    fn the_same_run_id_cannot_be_recorded_twice() {
        let store = store();
        CoordinationRun::record(&store, "run-6", direct_draft(), 1_000).expect("首次应成功");
        let err = CoordinationRun::record(&store, "run-6", direct_draft(), 1_001)
            .expect_err("同一 run_id 不能登记两次");
        assert_eq!(err.code(), "RUN_DUPLICATE");
        assert_eq!(
            CoordinationRun::list(&store, COMPANY, PROJECT)
                .expect("列表应成功")
                .len(),
            1,
            "重复登记不能变成两条"
        );
    }

    #[test]
    fn run_records_are_append_only() {
        let store = store();
        CoordinationRun::record(&store, "run-7", direct_draft(), 1_000).expect("记录应成功");
        let update = store.execute_batch_for_test(
            "UPDATE coordination_runs SET branch = 'pause' WHERE run_id = 'run-7'",
        );
        assert!(
            matches!(&update, Err(err) if err.to_string().contains("禁止 UPDATE")),
            "运行记录是当时发生的事，改它等于篡改证据：{update:?}"
        );
        let delete = store.execute_batch_for_test("DELETE FROM coordination_runs");
        assert!(
            matches!(&delete, Err(err) if err.to_string().contains("禁止 DELETE")),
            "{delete:?}"
        );
    }

    /// 绕过应用层校验直接打 SQL：库层的同名 CHECK 必须仍然拦得住。
    ///
    /// 这条用例存在的理由很具体——应用层校验可以在某次重构里被绕过或漏调，
    /// 而「分支与次数矛盾」正是 §16 用来防假绿的那条互证，不能只有一层。
    #[test]
    fn the_database_refuses_an_adjustment_without_planning_even_if_the_app_check_is_bypassed() {
        let store = store();
        let raw = store.execute_batch_for_test(
            "INSERT INTO coordination_runs (
                run_id, company_id, project_id, trigger_kind, trigger_revision,
                branch, planning_calls, commit_outcome, commit_note, claim_id,
                generation_before, generation_after, created_at_ms)
             VALUES ('run-raw', 'company-default', 'project-1', 'manual', 'rev-9',
                'request-adjustment', 0, 'committed', '', NULL, 1, 2, 1)",
        );
        assert!(
            matches!(&raw, Err(err) if err.to_string().contains("planning_calls_match_branch")),
            "必须由具名 CHECK 拦下，而不是靠别的约束碰巧生效：{raw:?}"
        );
    }
}
