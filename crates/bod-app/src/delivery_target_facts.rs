//! 目标当前事实的登记入口（P8 4.1 的缺口补口）。
//!
//! `delivery_targets.switch_state` 与 `population_known` 是**当前事实**（见 `016` 迁移的
//! 列注释），不是观察：观察只记录部署 / 回滚 / 人工补证。而覆盖判定直接读目标行的这两列
//! （`delivery_tracking::coverage_input`），于是它们没有写入来源时，判定必然停在
//! 「受影响人群未知」与「功能开关状态为 unknown」两道闸门——切片 1 因此造不出
//! `covered` 目标，P10 的分发受理不可达。
//!
//! 这一层只做一件事：把「谁在什么时候核对过这两项、值是什么」写进那两列。
//! 它不产生观察行，也不参与部署语义——**观察回答「发生过什么」，这里回答「现在是什么」**。
//! 两者不能互相顶替：把「已同步」写成一次观察，会让回滚时间线里凭空多出一条看着像
//! 部署事件的行；把部署观察折算成「已同步」，则等于拿过去的动作推断现在的开关。
//!
//! 两项都必填，没有 `Option`：只给一项时另一项会被静默清成默认值（`unknown` / `0`），
//! 那等于替现场编一个值——本模块存在的理由正是「不编」。

use serde::{Deserialize, Serialize};

use crate::coverage_receipt::SwitchState;
use crate::delivery_api::{DeliveryTargetFactsResponse, TargetRef};

/// 幂等收据里的命令名。换命令不换键要能判出来，所以它进 `delivery_command_receipts.command`。
pub const COMMAND_RECORD_TARGET_FACTS: &str = "record-target-facts";

/// 一次现场核对。**设置**当前值，不追加历史：同值重复提交是幂等空操作。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RecordTargetFactsCommand {
    pub company_id: String,
    pub tracking_id: String,
    /// 目标定位。公司由主体解析、跟踪项由路径给出，这里只承载客户侧三段。
    pub target: TargetRef,
    pub switch_state: SwitchState,
    pub population_known: bool,
    /// 谁核对的。审计要回答「谁说的」，不是「系统按什么推的」。
    pub recorded_by: String,
    /// 核对依据（可空）。为空不拒绝——与人工补证不同，这两项本身就是可观察的现场状态，
    /// 不依赖一段叙述才成立；但给了就留档。
    pub note: Option<String>,
    pub idempotency_key: String,
    pub correlation_id: String,
    pub decided_at: String,
}

impl RecordTargetFactsCommand {
    /// 载荷指纹的输入。同键不同载荷必须 409，而不是静默改写一次现场核对。
    ///
    /// `note` 与 `decided_at` 不进指纹：前者是说明文字、后者是时钟，换一个不该判成
    /// 「另一个请求」（与导入里的 `observed_at`、关联里的 `decided_at` 同一条规矩）。
    pub fn payload_fields(&self) -> Vec<(&'static str, String)> {
        vec![
            ("tracking_id", self.tracking_id.clone()),
            ("customer_id", self.target.customer_id.trim().to_string()),
            ("environment", self.target.environment.trim().to_string()),
            (
                "deployment_unit",
                self.target
                    .deployment_unit
                    .as_deref()
                    .unwrap_or("")
                    .trim()
                    .to_string(),
            ),
            ("switch_state", self.switch_state.as_str().to_string()),
            (
                "population_known",
                if self.population_known { "1" } else { "0" }.to_string(),
            ),
        ]
    }
}

/// 核对结果。回执要能回答「写成了什么」与「这次到底改没改」。
///
/// 不持有整行 `TargetRow`：这个结构要能存进幂等收据并原样还原，
/// 而 `TargetRow` 是库行的完整投影（含 `acceptance` 等与本次核对无关的列）。
/// 只留回执回答得到的那几项，重放时也不会带出一份过期的快照。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RecordTargetFactsOutcome {
    pub target_id: String,
    /// 已序列化的开关状态（`synced` / `not-synced` / `unknown`）。
    pub switch_state: String,
    pub population_known: bool,
    /// 本次核对时刻（毫秒）。它记「最近一次核对」，不是「最近一次变更」。
    pub updated_at_ms: i64,
    /// 值是否真的变了。同值核对也是核对，但审计不该记成一次改动。
    pub changed: bool,
    pub replayed: bool,
}

impl RecordTargetFactsOutcome {
    /// 从回执结果体还原一次重放。`replayed` 由调用方此刻的事实决定，不信存档里的值。
    pub fn replayed_from(detail: &str) -> Result<Self, String> {
        let mut outcome: Self =
            serde_json::from_str(detail).map_err(|err| format!("结果体不是合法 JSON：{err}"))?;
        outcome.replayed = true;
        Ok(outcome)
    }

    /// 投影成冻结契约里的响应体（`POST /api/v1/delivery-tracking/{id}/target-facts`）。
    pub fn to_dto(&self) -> DeliveryTargetFactsResponse {
        DeliveryTargetFactsResponse {
            target_id: self.target_id.clone(),
            switch_state: self.switch_state.clone(),
            population_known: self.population_known,
            updated_at_ms: self.updated_at_ms,
            changed: self.changed,
            replayed: self.replayed,
        }
    }
}
