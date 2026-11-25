//! 部署纠正的入口规则（P11 2.2 / T05 / MP-T6）。
//!
//! 与 024 `delivery_corrections`（P8 答复更正）**分开**：那条绑发送意图与替代草稿，
//! 值域 withdraw / supersede，且 P8 6.2 的自动更正没有独立授权。这里是新动作——
//! 关联原分发行、带独立授权、走双点核验（design D3）。
//!
//! # 「原动作结果未知」的事实源是 outbox，不是 033
//!
//! 032 只建了表；「未知则先对账」这条判定放在本模块，判据是 `outbox_deliveries`
//! 里 `status IN ('dispatched', 'unknown')` 的那一行（design D8）。三条理由：
//!
//! - 033 `delivery_dispatch_reviews` 记的是**出站前重验结论**（prepared / pending-review），
//!   不是出站结果；把结果塞进去是两个时间点共用一列。
//! - 接续视图早就按 outbox 判：`ResumeSnapshot.unknown_actions` 查的是
//!   `outbox_deliveries WHERE status = 'unknown'`，`resume_dispatch` 的
//!   `ReconcileFirst` 也按「该分发有没有 outbox 行」判。
//! - 往 033 的 CHECK 加一个 `unknown` 取值**不会有人写**，而消费侧
//!   `if status != "prepared"` 会把它当成阻断——加的是取值，不是事实。
//!
//! # 本切片该状态不可达，但守卫必须真会响
//!
//! P10 的分发路径不写 outbox（`dispatch_accepts_without_an_outbound_effect` 钉住），
//! 所以生产上造不出「原动作结果未知」。用例用**直插的 outbox 种子行**证明这条分支
//! 真会拒（outbox 到 `delivery_dispatches` 没有外键，可以插）。
//! 这不是假守卫：它按真实事实源判定，只是本切片还没有产生该事实的路径。
//! 接上第一个真实渠道适配器时，它自动从「不可达但可用」变成「可达」。

use std::fmt;

/// 一条待受理的部署纠正。
///
/// **刻意不接收** `project_id` / `tracking_id` / `target_id` / 目的地：这四项由原动作决定，
/// 由 store 从 `delivery_dispatches` 读出来再写进行里。让调用方重复一次只会多出一类
/// 「抄错目标」的失败——而 032 的 `matches_original` 触发器说明这类错必须能分开识别，
/// 最好的做法是根本不给抄错的机会（design D8）。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NewDeployCorrection {
    pub company_id: String,
    /// 要纠正的那条分发意图。原行只被引用，不被改写（D3）。
    pub original_dispatch_id: String,
    /// 本次要落到环境的修订。可与原版本相同（重部署），但空串不算「沿用」。
    pub approved_revision: String,
    /// 独立授权：调用的那条部署授予。
    pub grant_id: String,
    /// 策略要求逐次批准时必填；填了就必须属于 `grant_id`。
    pub approval_id: Option<String>,
    /// 由调用方给出的幂等键，同公司内唯一。
    pub idempotency_key: String,
    pub requested_by: String,
}

impl NewDeployCorrection {
    pub fn validate(&self) -> Result<(), DeployCorrectionError> {
        let required = [
            ("company_id", self.company_id.as_str()),
            ("original_dispatch_id", self.original_dispatch_id.as_str()),
            ("approved_revision", self.approved_revision.as_str()),
            ("grant_id", self.grant_id.as_str()),
            ("idempotency_key", self.idempotency_key.as_str()),
            ("requested_by", self.requested_by.as_str()),
        ];
        for (field, value) in required {
            if value.trim().is_empty() {
                return Err(DeployCorrectionError::BlankField(field));
            }
        }
        if self
            .approval_id
            .as_ref()
            .is_some_and(|id| id.trim().is_empty())
        {
            return Err(DeployCorrectionError::BlankField("approval_id"));
        }
        Ok(())
    }
}

/// 纠正的稳定标识。
///
/// 由「谁在哪条链上纠什么」决定，**不含**项目/目标/目的地：那三项从原动作继承，
/// 同一原动作 + 同一版本 + 同一授权 + 同一幂等键就应该是同一条纠正。
/// 幂等键进摘要，于是「同键不同内容」会算出不同的 id，与库里那行对不上——冲突可判。
pub fn correction_id(correction: &NewDeployCorrection) -> String {
    let parts = [
        "delivery-deploy-correction-v1",
        correction.company_id.as_str(),
        correction.original_dispatch_id.as_str(),
        correction.approved_revision.as_str(),
        correction.grant_id.as_str(),
        correction.approval_id.as_deref().unwrap_or(""),
        correction.idempotency_key.as_str(),
        correction.requested_by.as_str(),
    ];
    format!(
        "dcr-{}",
        crate::canonical_json::length_prefixed_digest(&parts)
    )
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AcceptDeployCorrectionCommand {
    pub correction: NewDeployCorrection,
    pub correlation_id: String,
    pub decided_at: String,
}

/// 受理结果。字段与写进行里的值一致，便于调用方逐个核对。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DeployCorrectionOutcome {
    pub correction_id: String,
    pub company_id: String,
    pub project_id: String,
    pub tracking_id: String,
    pub target_id: String,
    pub original_dispatch_id: String,
    pub approved_revision: String,
    pub grant_id: String,
    pub approval_id: Option<String>,
    pub dest_environment: String,
    pub dest_identity: String,
    /// 同一幂等键的第二次提交：返回已有那条，不新增行。
    pub replayed: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum DeployCorrectionError {
    BlankField(&'static str),
    /// 原动作不存在（同公司）。
    OriginalNotFound {
        dispatch_id: String,
    },
    /// 原动作结果未知：必须先对账，不得另起一次盲重发（MP-T6 第一条分支）。
    OriginalOutcomeUnknown {
        dispatch_id: String,
        status: String,
    },
    /// 获准修订没有通过验收（含被取代的验收）。与 P10 分发同一口径：
    /// 「获准」不是调用方说了算，得有验收记录。
    RevisionNotAccepted {
        revision: String,
    },
    /// 项目上「部署」通道没有策略，或策略被停用。
    PolicyMissing {
        project_id: String,
    },
    PolicyDisabled {
        project_id: String,
    },
    /// 引用的授予不存在、已停用，或与原动作的目标/目的地对不上。
    GrantNotLive {
        grant_id: String,
    },
    /// 策略要求逐次批准，但没给。
    ApprovalRequired {
        grant_id: String,
    },
    /// 给了批准，但它不属于所引用的授予。
    ApprovalNotOfGrant {
        approval_id: String,
        grant_id: String,
    },
    /// 同一幂等键已用于不同内容：不是重放，是复用键。
    IdempotencyConflict {
        idempotency_key: String,
        existing_correction_id: String,
    },
}

impl DeployCorrectionError {
    /// 稳定码。与 `DispatchError` 分开：处置不同——那边是「先补授权再分发」，
    /// 这边是「先对账 / 换授权 / 换幂等键」。
    pub fn code(&self) -> &'static str {
        match self {
            Self::BlankField(_) => "DEPLOY_CORRECTION_BLANK_FIELD",
            Self::OriginalNotFound { .. } => "DEPLOY_CORRECTION_ORIGINAL_NOT_FOUND",
            Self::OriginalOutcomeUnknown { .. } => "DEPLOY_CORRECTION_ORIGINAL_UNKNOWN",
            Self::RevisionNotAccepted { .. } => "DEPLOY_CORRECTION_REVISION_NOT_ACCEPTED",
            Self::PolicyMissing { .. } => "DEPLOY_CORRECTION_POLICY_MISSING",
            Self::PolicyDisabled { .. } => "DEPLOY_CORRECTION_POLICY_DISABLED",
            Self::GrantNotLive { .. } => "DEPLOY_CORRECTION_GRANT_NOT_LIVE",
            Self::ApprovalRequired { .. } => "DEPLOY_CORRECTION_APPROVAL_REQUIRED",
            Self::ApprovalNotOfGrant { .. } => "DEPLOY_CORRECTION_APPROVAL_MISMATCH",
            Self::IdempotencyConflict { .. } => "DEPLOY_CORRECTION_IDEMPOTENCY_CONFLICT",
        }
    }

    pub fn explain(&self) -> String {
        match self {
            Self::BlankField(field) => format!("{field} 不能为空"),
            Self::OriginalNotFound { dispatch_id } => {
                format!("原分发意图 {dispatch_id} 在本公司不存在：纠正必须关联一条真实发生过的分发")
            }
            Self::OriginalOutcomeUnknown {
                dispatch_id,
                status,
            } => format!(
                "原分发意图 {dispatch_id} 的结果未知（出站记录状态 {status}）：\
                 先对账确认它是否已经落到环境，不得另起一次盲重发"
            ),
            Self::RevisionNotAccepted { revision } => format!(
                "获准修订 {revision} 没有通过验收（或已被取代）：纠正只能落到已验收的版本上"
            ),
            Self::PolicyMissing { project_id } => {
                format!("项目 {project_id} 没有部署通道策略：先由负责人声明通道并授予目的地")
            }
            Self::PolicyDisabled { project_id } => {
                format!("项目 {project_id} 的部署通道已被停用：纠正与分发同样不得出站")
            }
            Self::GrantNotLive { grant_id } => format!(
                "部署授予 {grant_id} 不是当前有效的那一条，或与原动作的目标/目的地不一致：\
                 纠正只能引用与原动作匹配、且仍生效的授予"
            ),
            Self::ApprovalRequired { grant_id } => {
                format!("授予 {grant_id} 的策略要求逐次批准：请补一次批准后再提交")
            }
            Self::ApprovalNotOfGrant {
                approval_id,
                grant_id,
            } => format!("批准 {approval_id} 不属于授予 {grant_id}：不得跨授予借用批准"),
            Self::IdempotencyConflict {
                idempotency_key,
                existing_correction_id,
            } => format!(
                "幂等键 {idempotency_key} 已用于另一条纠正（{existing_correction_id}）：\
                 重放要原样重提，改内容请换键"
            ),
        }
    }
}

impl fmt::Display for DeployCorrectionError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.explain())
    }
}
