//! 已外发答复的更正对象（P8 7.2.1，T05）。
//!
//! 三条边界：
//!
//! 1. 更正是**独立追加对象**，不改写原答复、原证据引用、原时点确认，也不改写覆盖结论。
//!    结论由读路径按事实重算；更正只记录「这一版答复现在要撤回 / 由哪一版替代」。
//! 2. 覆盖范围由系统判定，调用方**没有** `--coverage` 之类字段。当前仓里没有渠道登记表，
//!    一份已知下游列表不能证明「列全了」，所以生产入口恒为 `partial`；
//!    `complete` 只是 schema 为将来登记表接线保留的值，不靠调用方一句话取得。
//! 3. 没有渠道适配器，因此这里不尝试投递、不写「已送达」。下游行只表示
//!    「仍需通知」及其可重试状态；确认只能由将来的渠道回执写入。

use crate::canonical_json::length_prefixed_digest;
use crate::delivery_api::TargetRef;

/// 幂等回执里的命令名。与草稿/发送各有自己的作业域。
pub const COMMAND_CREATE_CORRECTION: &str = "create-delivery-correction";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CorrectionOperation {
    Withdraw,
    Supersede,
    /// 人工拒绝：有权办理者明确拒绝这份答复，独立终止结局（规格 v1.6.1 §2）。
    /// 落库走独立追加表 `delivery_rejections`，不改 024 的 CHECK。
    Reject,
}

impl CorrectionOperation {
    pub fn parse(text: &str) -> Option<Self> {
        match text {
            "withdraw" => Some(Self::Withdraw),
            "supersede" => Some(Self::Supersede),
            "reject" => Some(Self::Reject),
            _ => None,
        }
    }

    pub fn as_str(self) -> &'static str {
        match self {
            Self::Withdraw => "withdraw",
            Self::Supersede => "supersede",
            Self::Reject => "reject",
        }
    }
}

/// 全部是「改请求 / 补事实」类拒绝，重试同一个请求不会改变答案。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CorrectionError {
    ReasonRequired,
    NoAffectedTarget,
    EmptyEntry { field: &'static str },
    SupersedeNeedsReplacement,
    WithdrawRejectsReplacement,
    PreviousNotFound(String),
    ReplacementNotFound(String),
    TargetNotFound(TargetRef),
}

impl CorrectionError {
    pub fn code(&self) -> &'static str {
        match self {
            Self::ReasonRequired => "CORRECTION_REASON_REQUIRED",
            Self::NoAffectedTarget => "CORRECTION_NO_AFFECTED_TARGET",
            Self::EmptyEntry { .. } => "CORRECTION_EMPTY_ENTRY",
            Self::SupersedeNeedsReplacement => "CORRECTION_REPLACEMENT_REQUIRED",
            Self::WithdrawRejectsReplacement => "CORRECTION_REPLACEMENT_NOT_ALLOWED",
            Self::PreviousNotFound(_) => "CORRECTION_PREVIOUS_NOT_FOUND",
            Self::ReplacementNotFound(_) => "CORRECTION_REPLACEMENT_NOT_FOUND",
            Self::TargetNotFound(_) => "CORRECTION_TARGET_NOT_FOUND",
        }
    }

    pub fn explain(&self) -> String {
        match self {
            Self::ReasonRequired => "更正必须写明原因：没有原因的撤回无法复核".to_string(),
            Self::NoAffectedTarget => {
                "至少给一个受影响目标：没有目标的更正无法判断影响范围".to_string()
            }
            Self::EmptyEntry { field } => format!("{field} 不能是空串"),
            Self::SupersedeNeedsReplacement => {
                "supersede 必须给 --replacement：替代答复是这次更正的一部分".to_string()
            }
            Self::WithdrawRejectsReplacement => {
                "withdraw 不接受 --replacement：要替换请用 supersede".to_string()
            }
            Self::PreviousNotFound(id) => {
                format!("被更正的发送意图 {id} 不存在，或不属于这条跟踪项")
            }
            Self::ReplacementNotFound(id) => {
                format!("替代草稿 {id} 不存在，或不属于这条跟踪项")
            }
            Self::TargetNotFound(target) => format!(
                "目标 {}/{}（{}）不属于这条跟踪项；先用 bod tracking link 挂上",
                target.customer_id,
                target.environment,
                target.deployment_unit.as_deref().unwrap_or("整个环境")
            ),
        }
    }
}

impl std::fmt::Display for CorrectionError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.explain())
    }
}

impl std::error::Error for CorrectionError {}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CreateCorrectionCommand {
    pub idempotency_key: String,
    pub company_id: String,
    pub tracking_id: String,
    /// 被更正的是**已受理的发送意图**。仓里没有渠道回执，不声称它已确认送达。
    pub previous_send_intent_id: String,
    pub operation: CorrectionOperation,
    pub reason: String,
    /// 受影响目标；存储层按身份查成 target_id，不复制第二份目标事实。
    pub affected: Vec<TargetRef>,
    /// supersede 必填、withdraw 必须为空。
    pub replacement_draft_id: String,
    /// 已知下游坐标。它只生成待通知行，**不参与覆盖范围判定**。
    pub known_downstreams: Vec<String>,
    /// 「还有列不出来的下游」这一事实。同样不参与覆盖范围判定：
    /// 没有登记表时，即使为 false 也不能证明列表穷举。
    pub downstreams_open: bool,
    pub actor_id: String,
    pub correlation_id: String,
    pub decided_at: String,
}

impl CreateCorrectionCommand {
    pub fn validate(&self) -> Result<(), CorrectionError> {
        if self.reason.trim().is_empty() {
            return Err(CorrectionError::ReasonRequired);
        }
        if self.affected.is_empty() {
            return Err(CorrectionError::NoAffectedTarget);
        }
        for entry in &self.known_downstreams {
            if entry.trim().is_empty() {
                return Err(CorrectionError::EmptyEntry {
                    field: "--downstream",
                });
            }
        }
        for target in &self.affected {
            if target.customer_id.trim().is_empty() || target.environment.trim().is_empty() {
                return Err(CorrectionError::EmptyEntry { field: "--target" });
            }
        }
        match self.operation {
            CorrectionOperation::Supersede if self.replacement_draft_id.trim().is_empty() => {
                Err(CorrectionError::SupersedeNeedsReplacement)
            }
            // 拒绝与撤回一样是终局，不是替代：不许挂新草稿。同用一个错误码，
            // 因为对调用方都是「这类操作不接受 replacement_draft_id」。
            CorrectionOperation::Withdraw | CorrectionOperation::Reject
                if !self.replacement_draft_id.is_empty() =>
            {
                Err(CorrectionError::WithdrawRejectsReplacement)
            }
            _ => Ok(()),
        }
    }

    /// 载荷指纹的字段集合。`idempotency_key` 自己不进指纹，否则同键重放永远不符。
    pub fn payload_fields(&self) -> Vec<(&'static str, String)> {
        vec![
            ("company", self.company_id.clone()),
            ("tracking", self.tracking_id.clone()),
            ("previous", self.previous_send_intent_id.clone()),
            ("operation", self.operation.as_str().to_string()),
            ("reason", self.reason.clone()),
            (
                "affected",
                self.affected
                    .iter()
                    .map(target_key)
                    .collect::<Vec<_>>()
                    .join(";"),
            ),
            ("replacement", self.replacement_draft_id.clone()),
            ("downstreams", self.known_downstreams.join(";")),
            ("open", self.downstreams_open.to_string()),
            ("actor", self.actor_id.clone()),
        ]
    }
}

fn target_key(target: &TargetRef) -> String {
    format!(
        "{}:{}:{}",
        target.customer_id,
        target.environment,
        target.deployment_unit.as_deref().unwrap_or("")
    )
}

/// 更正 ID 只看「更正了什么」，不看谁记的、用哪把键、列了哪些下游。
/// 同一件事换操作者重报落回同一行；同一发送意图换原因则是另一条更正。
pub fn correction_id(command: &CreateCorrectionCommand) -> String {
    let mut affected: Vec<String> = command.affected.iter().map(target_key).collect();
    affected.sort();
    format!(
        "cor-{}",
        length_prefixed_digest(&[
            &command.company_id,
            &command.tracking_id,
            &command.previous_send_intent_id,
            command.operation.as_str(),
            command.reason.trim(),
            &affected.join(";"),
            &command.replacement_draft_id,
        ])
    )
}

/// 覆盖范围只由系统判定。当前无渠道登记表，任何列表都不能证明穷举。
pub fn derive_coverage(known_downstreams: &[String], downstreams_open: bool) -> &'static str {
    let _ = (known_downstreams, downstreams_open);
    "partial"
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct CreateCorrectionOutcome {
    pub correction_id: String,
    pub tracking_id: String,
    pub previous_send_intent_id: String,
    pub operation: String,
    pub coverage: String,
    pub affected_count: usize,
    pub downstream_count: usize,
    /// 更正没有「完成」态：下游确认只能由渠道回执推进，这里恒为 open。
    pub status: String,
    pub recorded: bool,
    pub replayed: bool,
    pub created_at: String,
}

impl CreateCorrectionOutcome {
    pub fn replayed_from(detail: &str) -> Result<Self, String> {
        serde_json::from_str(detail).map_err(|err| err.to_string())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn command(operation: CorrectionOperation) -> CreateCorrectionCommand {
        CreateCorrectionCommand {
            idempotency_key: "k1".to_string(),
            company_id: "c1".to_string(),
            tracking_id: "dt-1".to_string(),
            previous_send_intent_id: "si-1".to_string(),
            operation,
            reason: "唯一依据来源被撤回".to_string(),
            affected: vec![TargetRef {
                customer_id: "acme".to_string(),
                environment: "prod".to_string(),
                deployment_unit: Some("web".to_string()),
            }],
            replacement_draft_id: String::new(),
            known_downstreams: vec!["ops@acme".to_string()],
            downstreams_open: false,
            actor_id: "alice".to_string(),
            correlation_id: "req-1".to_string(),
            decided_at: "2026-11-23T12:00:00Z".to_string(),
        }
    }

    #[test]
    fn supersede_requires_a_replacement_and_withdraw_rejects_one() {
        let mut supersede = command(CorrectionOperation::Supersede);
        assert_eq!(
            supersede.validate(),
            Err(CorrectionError::SupersedeNeedsReplacement)
        );
        supersede.replacement_draft_id = "d-2".to_string();
        assert!(supersede.validate().is_ok());

        let mut withdraw = command(CorrectionOperation::Withdraw);
        withdraw.replacement_draft_id = "d-2".to_string();
        assert_eq!(
            withdraw.validate(),
            Err(CorrectionError::WithdrawRejectsReplacement)
        );
    }

    /// 覆盖范围是系统结论：即使调用方坚称下游已列全，也拿不到 complete。
    #[test]
    fn coverage_is_never_declared_by_the_caller() {
        assert_eq!(derive_coverage(&["a".to_string()], false), "partial");
        assert_eq!(derive_coverage(&[], true), "partial");
    }

    /// 操作者、幂等键与下游列表不进 ID：同一更正换人重报仍是一条。
    #[test]
    fn id_is_anchored_to_what_is_corrected() {
        let first = command(CorrectionOperation::Withdraw);
        let mut second = first.clone();
        second.idempotency_key = "k2".to_string();
        second.actor_id = "bob".to_string();
        second.known_downstreams = vec!["other@acme".to_string()];
        second.downstreams_open = true;
        assert_eq!(correction_id(&first), correction_id(&second));

        let mut different_reason = first.clone();
        different_reason.reason = "换了理由".to_string();
        assert_ne!(correction_id(&first), correction_id(&different_reason));
    }
}
