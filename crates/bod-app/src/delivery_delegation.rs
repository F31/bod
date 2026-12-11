//! P8 §11 / 7.3：主动持续观察的独立委任（T07）。
//!
//! 本模块只做纯函数：委任命令的校验、ID 派生、当前状态与对外新鲜度判定。
//! SQL 在 `store::delivery`，CLI 在 `bod tracking delegate`。
//!
//! 三条不能合并的判断：
//!
//! 1. **委任 ≠ 执行指派**。委任回答「谁允许持续看哪个目标、看到什么时候」，
//!    指派回答「谁负责跑」。撤掉指派不自动撤委任；这里只存前者。
//! 2. **状态是算出来的，不是存出来的**。到期、预算耗尽、观测中断、撤权都会让观察
//!    停下来，但都不是「改写原委任」——原记录要能回答「当时允许了什么」。
//!    所以表是追加式的，撤权另起事件表，当前状态由读路径按事实算。
//! 3. **陈旧/未知不是第三次判定**。它只决定「已有的覆盖结论能不能当当前结论展示」，
//!    覆盖结论本身仍由 `coverage_receipt::judge_coverage` 一处产生。这里的判定不碰
//!    `CoverageVerdict` 的内容，只给它加一层对外新鲜度。

use std::time::{SystemTime, UNIX_EPOCH};

use crate::canonical_json::length_prefixed_digest;
use crate::delivery_api::TargetRef;
use crate::delivery_observation::parse_observed_at;

/// 幂等回执的命令域：创建与撤委任各占一个，换命令用同一把键应报冲突。
pub const COMMAND_CREATE_DELEGATION: &str = "create-observation-delegation";
pub const COMMAND_REVOKE_DELEGATION: &str = "revoke-observation-delegation";

/// 委任的当前状态。优先级固定：撤权 > 到期 > 预算耗尽 > 观测中断 > 生效。
///
/// 顺序不是风格：撤权必须压过一切（即时生效），而「到期」压过「中断」是因为
/// 前者是授权事实、后者只是观测稀疏；把后者报成前者会让人以为续期就能解决。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DelegationState {
    Active,
    Expired,
    Exhausted,
    Revoked,
    Interrupted,
}

impl DelegationState {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Active => "active",
            Self::Expired => "expired",
            Self::Exhausted => "exhausted",
            Self::Revoked => "revoked",
            Self::Interrupted => "interrupted",
        }
    }

    /// 对外展示的新鲜度。撤权后主体身份本身不再可信，给 `unknown`；
    /// 其余「不能当当前结论」的情形都是有据可查的陈旧，给 `stale`。
    pub fn display(self) -> DisplayFreshness {
        match self {
            Self::Active => DisplayFreshness::Fresh,
            Self::Revoked => DisplayFreshness::Unknown,
            Self::Expired | Self::Exhausted | Self::Interrupted => DisplayFreshness::Stale,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DisplayFreshness {
    Fresh,
    Stale,
    Unknown,
}

impl DisplayFreshness {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Fresh => "fresh",
            Self::Stale => "stale",
            Self::Unknown => "unknown",
        }
    }
}

/// 读路径用来算当前状态的事实快照。不含 allowed_actions / stop_conditions：
/// 那两项在登记时校验一次就够了，状态判定不重新解释自由文本。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DelegationSnapshot {
    pub delegation_id: String,
    pub company_id: String,
    pub tracking_id: String,
    pub target_id: String,
    pub principal_id: String,
    pub expires_at_ms: i64,
    pub frequency_secs: i64,
    pub budget: i64,
    pub observation_count: i64,
    pub last_observation_at_ms: Option<i64>,
    pub created_at_ms: i64,
    pub revoked_at_ms: Option<i64>,
}

impl DelegationSnapshot {
    /// 当前状态。没有观察时用委任登记时刻当基线：刚委任完还没开始看，不算中断。
    pub fn state(&self, now_ms: i64) -> DelegationState {
        if self.revoked_at_ms.is_some() {
            return DelegationState::Revoked;
        }
        if now_ms >= self.expires_at_ms {
            return DelegationState::Expired;
        }
        if self.observation_count >= self.budget {
            return DelegationState::Exhausted;
        }
        let baseline = self.last_observation_at_ms.unwrap_or(self.created_at_ms);
        let allowed = self.frequency_secs.saturating_mul(1_000);
        if now_ms.saturating_sub(baseline) > allowed {
            return DelegationState::Interrupted;
        }
        DelegationState::Active
    }
}

/// 全部是「改请求」类拒绝：重试同一个请求不会改变答案。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum DelegationError {
    EmptyCompanyId,
    EmptyTrackingId,
    EmptyPrincipal,
    EmptyTargetField {
        field: &'static str,
    },
    EmptyExpiry,
    MalformedExpiry(String),
    NonPositiveFrequency,
    NonPositiveBudget,
    NoAllowedActions,
    NoStopConditions,
    EmptyEntry {
        field: &'static str,
    },
    EmptyReason,
    NotFound(String),
    TargetNotFound(TargetRef),
    /// 观察的目标与委任的目标不是同一条：不能拿 A 客户的委任去记 B 客户的观察。
    TargetMismatch {
        delegation_id: String,
    },
    AlreadyRevoked(String),
    /// 观察闸门：委任不在生效态，不得继续新增观察。
    NotActive {
        delegation_id: String,
        state: DelegationState,
    },
    /// 观察闸门：委任主体已被撤权。单列一档是为了让错误码与「到期」区分开。
    PrincipalRevoked {
        delegation_id: String,
        principal_id: String,
    },
    /// 管理作用域的 authority_epoch 在委任登记后推进：旧委任不得继续新增观察。
    AuthorityEpochChanged {
        delegation_id: String,
        recorded: u64,
        current: u64,
    },
}

impl DelegationError {
    pub fn code(&self) -> &'static str {
        match self {
            Self::EmptyCompanyId => "DELEGATION_EMPTY_COMPANY",
            Self::EmptyTrackingId => "DELEGATION_EMPTY_TRACKING",
            Self::EmptyPrincipal => "DELEGATION_EMPTY_PRINCIPAL",
            Self::EmptyTargetField { .. } => "DELEGATION_EMPTY_TARGET_FIELD",
            Self::EmptyExpiry => "DELEGATION_EMPTY_EXPIRY",
            Self::MalformedExpiry(_) => "DELEGATION_MALFORMED_EXPIRY",
            Self::NonPositiveFrequency => "DELEGATION_BAD_FREQUENCY",
            Self::NonPositiveBudget => "DELEGATION_BAD_BUDGET",
            Self::NoAllowedActions => "DELEGATION_NO_ALLOWED_ACTIONS",
            Self::NoStopConditions => "DELEGATION_NO_STOP_CONDITIONS",
            Self::EmptyEntry { .. } => "DELEGATION_EMPTY_ENTRY",
            Self::EmptyReason => "DELEGATION_REASON_REQUIRED",
            Self::NotFound(_) => "DELEGATION_NOT_FOUND",
            Self::TargetNotFound(_) => "DELEGATION_TARGET_NOT_FOUND",
            Self::TargetMismatch { .. } => "DELEGATION_TARGET_MISMATCH",
            Self::AlreadyRevoked(_) => "DELEGATION_ALREADY_REVOKED",
            Self::NotActive { .. } => "DELEGATION_NOT_ACTIVE",
            Self::PrincipalRevoked { .. } => "DELEGATION_PRINCIPAL_REVOKED",
            Self::AuthorityEpochChanged { .. } => "DELEGATION_AUTHORITY_EPOCH_CHANGED",
        }
    }

    pub fn explain(&self) -> String {
        match self {
            Self::EmptyCompanyId => "委任缺少公司：写进去也查不出来".to_string(),
            Self::EmptyTrackingId => "委任缺少跟踪项 ID".to_string(),
            Self::EmptyPrincipal => "委任必须写明被委任的主体：空白主体等于人人可用".to_string(),
            Self::EmptyTargetField { field } => {
                format!("委任目标缺少 {field}：目标身份不成立")
            }
            Self::EmptyExpiry => "委任缺少期限：没有期限的持续观察不会自己停".to_string(),
            Self::MalformedExpiry(value) => {
                format!("委任期限 {value} 不是 RFC 3339（形如 2026-11-23T18:00:00Z）")
            }
            Self::NonPositiveFrequency => {
                "频率必须大于 0 秒：否则「观测中断」永远不成立".to_string()
            }
            Self::NonPositiveBudget => "预算必须大于 0 条：否则委任一登记就已耗尽".to_string(),
            Self::NoAllowedActions => "至少写一条允许动作：全许可不能靠空列表表达".to_string(),
            Self::NoStopConditions => {
                "至少写一条停止条件：没有停止条件的持续观察不能启动".to_string()
            }
            Self::EmptyEntry { field } => format!("{field} 里有空白条目"),
            Self::EmptyReason => "撤委任必须写明原因：无原因的撤权无法复核".to_string(),
            Self::NotFound(id) => format!("委任 {id} 不存在，或不属于这家公司"),
            Self::TargetNotFound(target) => format!(
                "目标 {}/{}（{}）不属于这条跟踪项；先用 bod tracking link 挂上",
                target.customer_id,
                target.environment,
                target.deployment_unit.as_deref().unwrap_or("整个环境")
            ),
            Self::TargetMismatch { delegation_id } => {
                format!("委任 {delegation_id} 不覆盖这次观察的目标；请为这个目标单独登记委任")
            }
            Self::AlreadyRevoked(id) => format!("委任 {id} 已经撤销"),
            Self::NotActive {
                delegation_id,
                state,
            } => format!(
                "委任 {delegation_id} 当前为 {}，不得继续新增观察；历史观察仍可查",
                state.as_str()
            ),
            Self::PrincipalRevoked {
                delegation_id,
                principal_id,
            } => format!("委任 {delegation_id} 的主体 {principal_id} 已被撤权；读取与外发同步阻断"),
            Self::AuthorityEpochChanged {
                delegation_id,
                recorded,
                current,
            } => format!(
                "委任 {delegation_id} 登记于 authority_epoch {recorded}，当前为 {current}；\
                 管理换代后旧委任不得继续写观察，请重新登记"
            ),
        }
    }
}

impl std::fmt::Display for DelegationError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.explain())
    }
}

impl std::error::Error for DelegationError {}

/// 一次委任登记。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CreateDelegationCommand {
    pub idempotency_key: String,
    pub company_id: String,
    pub tracking_id: String,
    /// 目标必须已存在：委任同样不能凭一次笔误建出客户记录。
    pub target: TargetRef,
    pub principal_id: String,
    /// RFC 3339 期限。解析后规范化再入库，避免同一时刻两种写法分叉。
    pub expires_at: String,
    /// 相邻两次观察之间允许的最大间隔（秒）。
    pub frequency_secs: i64,
    /// 这条委任最多允许的观察条数。
    pub budget: i64,
    pub allowed_actions: Vec<String>,
    pub stop_conditions: Vec<String>,
    pub actor_id: String,
    pub correlation_id: String,
    pub decided_at: String,
}

impl CreateDelegationCommand {
    pub fn expires_at_ms(&self) -> Result<i64, DelegationError> {
        if self.expires_at.trim().is_empty() {
            return Err(DelegationError::EmptyExpiry);
        }
        parse_observed_at(&self.expires_at)
            .map(|(_, ms)| ms)
            .map_err(|_| DelegationError::MalformedExpiry(self.expires_at.clone()))
    }

    pub fn validate(&self) -> Result<(), DelegationError> {
        if self.company_id.trim().is_empty() {
            return Err(DelegationError::EmptyCompanyId);
        }
        if self.tracking_id.trim().is_empty() {
            return Err(DelegationError::EmptyTrackingId);
        }
        if self.principal_id.trim().is_empty() {
            return Err(DelegationError::EmptyPrincipal);
        }
        if self.target.customer_id.trim().is_empty() {
            return Err(DelegationError::EmptyTargetField {
                field: "customer_id",
            });
        }
        if self.target.environment.trim().is_empty() {
            return Err(DelegationError::EmptyTargetField {
                field: "environment",
            });
        }
        if matches!(self.target.deployment_unit.as_deref(), Some(unit) if unit.trim().is_empty()) {
            return Err(DelegationError::EmptyTargetField {
                field: "deployment_unit",
            });
        }
        self.expires_at_ms()?;
        if self.frequency_secs <= 0 {
            return Err(DelegationError::NonPositiveFrequency);
        }
        if self.budget <= 0 {
            return Err(DelegationError::NonPositiveBudget);
        }
        if self.allowed_actions.is_empty() {
            return Err(DelegationError::NoAllowedActions);
        }
        if self.stop_conditions.is_empty() {
            return Err(DelegationError::NoStopConditions);
        }
        for entry in &self.allowed_actions {
            if entry.trim().is_empty() {
                return Err(DelegationError::EmptyEntry {
                    field: "--allowed-action",
                });
            }
        }
        for entry in &self.stop_conditions {
            if entry.trim().is_empty() {
                return Err(DelegationError::EmptyEntry {
                    field: "--stop-condition",
                });
            }
        }
        if self.actor_id.trim().is_empty() {
            return Err(DelegationError::EmptyEntry { field: "--as" });
        }
        Ok(())
    }

    /// 载荷指纹。幂等键、关联 ID 与决策时刻不进——它们不是委任的内容。
    pub fn payload_fields(&self) -> Vec<(&'static str, String)> {
        vec![
            ("company", self.company_id.clone()),
            ("tracking", self.tracking_id.clone()),
            ("target", target_key(&self.target)),
            ("principal", self.principal_id.clone()),
            (
                "expires_at_ms",
                self.expires_at_ms()
                    .map(|ms| ms.to_string())
                    .unwrap_or_default(),
            ),
            ("frequency_secs", self.frequency_secs.to_string()),
            ("budget", self.budget.to_string()),
            ("allowed_actions", self.allowed_actions.join("\u{1f}")),
            ("stop_conditions", self.stop_conditions.join("\u{1f}")),
        ]
    }

    /// 委任 ID 只看「委任了什么」。换记录人、换幂等键仍是同一条委任。
    pub fn delegation_id(&self) -> String {
        format!(
            "del-{}",
            length_prefixed_digest(&[
                &self.company_id,
                &self.tracking_id,
                &target_key(&self.target),
                &self.principal_id,
                &self.expires_at_ms().unwrap_or(0).to_string(),
                &self.frequency_secs.to_string(),
                &self.budget.to_string(),
                &self.allowed_actions.join("\u{1f}"),
                &self.stop_conditions.join("\u{1f}"),
            ])
        )
    }
}

fn target_key(target: &TargetRef) -> String {
    crate::canonical_json::length_prefixed_parts(&[
        &target.customer_id,
        &target.environment,
        target.deployment_unit.as_deref().unwrap_or(""),
    ])
}

/// 一次撤委任。撤权事件与原委任分开存；同一委任重复撤销是幂等空操作。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RevokeDelegationCommand {
    pub idempotency_key: String,
    pub company_id: String,
    pub delegation_id: String,
    pub reason: String,
    pub actor_id: String,
    pub correlation_id: String,
    pub decided_at: String,
}

impl RevokeDelegationCommand {
    pub fn validate(&self) -> Result<(), DelegationError> {
        if self.company_id.trim().is_empty() {
            return Err(DelegationError::EmptyCompanyId);
        }
        if self.delegation_id.trim().is_empty() {
            return Err(DelegationError::NotFound(self.delegation_id.clone()));
        }
        if self.reason.trim().is_empty() {
            return Err(DelegationError::EmptyReason);
        }
        if self.actor_id.trim().is_empty() {
            return Err(DelegationError::EmptyEntry { field: "--as" });
        }
        Ok(())
    }

    pub fn payload_fields(&self) -> Vec<(&'static str, String)> {
        vec![
            ("company", self.company_id.clone()),
            ("delegation", self.delegation_id.clone()),
            ("reason", self.reason.clone()),
            ("actor", self.actor_id.clone()),
        ]
    }
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct CreateDelegationOutcome {
    pub delegation_id: String,
    pub tracking_id: String,
    pub target_id: String,
    pub principal_id: String,
    pub expires_at: String,
    pub state: String,
    pub recorded: bool,
    pub replayed: bool,
    pub created_at: String,
}

impl CreateDelegationOutcome {
    pub fn replayed_from(detail: &str) -> Result<Self, String> {
        let mut value: Self =
            serde_json::from_str(detail).map_err(|err| format!("结果体不是合法 JSON：{err}"))?;
        value.replayed = true;
        Ok(value)
    }
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct RevokeDelegationOutcome {
    pub delegation_id: String,
    pub revoked: bool,
    pub replayed: bool,
    pub revoked_at: String,
}

impl RevokeDelegationOutcome {
    pub fn replayed_from(detail: &str) -> Result<Self, String> {
        let mut value: Self =
            serde_json::from_str(detail).map_err(|err| format!("结果体不是合法 JSON：{err}"))?;
        value.replayed = true;
        Ok(value)
    }
}

pub fn now_ms() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|duration| duration.as_millis() as i64)
        .unwrap_or(0)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn target() -> TargetRef {
        TargetRef {
            customer_id: "acme".to_string(),
            environment: "prod".to_string(),
            deployment_unit: Some("web".to_string()),
        }
    }

    fn command() -> CreateDelegationCommand {
        CreateDelegationCommand {
            idempotency_key: "k-1".to_string(),
            company_id: "company-default".to_string(),
            tracking_id: "dt-1".to_string(),
            target: target(),
            principal_id: "alice".to_string(),
            expires_at: "2026-11-24T00:00:00Z".to_string(),
            frequency_secs: 3_600,
            budget: 10,
            allowed_actions: vec!["observe".to_string()],
            stop_conditions: vec!["客户要求停止".to_string()],
            actor_id: "bob".to_string(),
            correlation_id: "req-1".to_string(),
            decided_at: "2026-11-23T18:00:00Z".to_string(),
        }
    }

    fn snapshot() -> DelegationSnapshot {
        DelegationSnapshot {
            delegation_id: "del-1".to_string(),
            company_id: "company-default".to_string(),
            tracking_id: "dt-1".to_string(),
            target_id: "dtg-1".to_string(),
            principal_id: "alice".to_string(),
            expires_at_ms: 1_000_000,
            frequency_secs: 10,
            budget: 3,
            observation_count: 1,
            last_observation_at_ms: Some(900_000),
            created_at_ms: 800_000,
            revoked_at_ms: None,
        }
    }

    #[test]
    fn six_fields_are_all_required() {
        let mut cmd = command();
        assert!(cmd.validate().is_ok());
        cmd.frequency_secs = 0;
        assert_eq!(cmd.validate(), Err(DelegationError::NonPositiveFrequency));
        cmd = command();
        cmd.budget = 0;
        assert_eq!(cmd.validate(), Err(DelegationError::NonPositiveBudget));
        cmd = command();
        cmd.allowed_actions.clear();
        assert_eq!(cmd.validate(), Err(DelegationError::NoAllowedActions));
        cmd = command();
        cmd.stop_conditions.clear();
        assert_eq!(cmd.validate(), Err(DelegationError::NoStopConditions));
        cmd = command();
        cmd.expires_at = "not-a-time".to_string();
        assert!(matches!(
            cmd.validate(),
            Err(DelegationError::MalformedExpiry(_))
        ));
    }

    #[test]
    fn expiry_time_is_canonicalized_before_it_drives_state() {
        let utc = command();
        let mut offset = command();
        offset.expires_at = "2026-11-24T08:00:00+08:00".to_string();
        assert_eq!(utc.expires_at_ms(), offset.expires_at_ms());
        assert_eq!(utc.delegation_id(), offset.delegation_id());
    }

    #[test]
    fn id_ignores_who_recorded_it() {
        let base = command();
        let mut other = base.clone();
        other.idempotency_key = "k-2".to_string();
        other.actor_id = "carol".to_string();
        other.correlation_id = "req-2".to_string();
        assert_eq!(base.delegation_id(), other.delegation_id());
        let mut changed = base.clone();
        changed.budget = 11;
        assert_ne!(base.delegation_id(), changed.delegation_id());
    }

    #[test]
    fn state_priority_puts_revocation_above_everything() {
        let mut base = snapshot();
        assert_eq!(base.state(905_000), DelegationState::Active);
        base.revoked_at_ms = Some(1_100_000);
        assert_eq!(base.state(1_200_000), DelegationState::Revoked);
        assert_eq!(base.state(1_200_000).display(), DisplayFreshness::Unknown);
    }

    #[test]
    fn expiry_budget_and_interruption_are_stale_not_unknown() {
        let mut expired = snapshot();
        expired.expires_at_ms = 1_000_000;
        assert_eq!(expired.state(1_000_001), DelegationState::Expired);
        assert_eq!(expired.state(1_000_001).display(), DisplayFreshness::Stale);

        let mut exhausted = snapshot();
        exhausted.observation_count = exhausted.budget;
        assert_eq!(exhausted.state(905_000), DelegationState::Exhausted);

        let mut interrupted = snapshot();
        interrupted.last_observation_at_ms = Some(800_000);
        assert_eq!(interrupted.state(900_001), DelegationState::Interrupted);

        let mut fresh = snapshot();
        fresh.last_observation_at_ms = None;
        assert_eq!(fresh.state(805_000), DelegationState::Active);
    }
}
