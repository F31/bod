//! 草稿发送（P8 7.5.3.5 / §11）：受理点登记意图，出站点重验，结果未知先对账。
//!
//! 三个动作分开，不能合成一个「发送」：
//! 1. `send` 在**受理点**重验授权/证据/目标/账号，只写一条 outbox 意图，
//!    绝不调用渠道。`DraftSendResponse.delivery_status` 恒为 `unknown`——
//!    提交成功不是送达，更不是客户确认。
//! 2. `send-check` 是**出站工作者调用的重验点**。它只给放行/阻断结论，不调用渠道。
//!    真实文件上传走 `bod tracking upload`。阻断时把草稿与意图转待重审，
//!    意图仍留在 outbox 里可查，绝不静默丢弃。
//! 3. `send-reconcile` 登记回包丢失后的对账结果。只接受 `unknown`（查不到）
//!    与 `not-dispatched`（确认没进渠道）；不提供 `delivered`——那需要真实渠道查证，
//!    凭调用方一句话写进去就是造数据。
//!
//! 授权需求是 `StageRequirement::Release`：发送有对外后果，不能沿用 `draft` 的
//! `Membership`。名单由 `release_operator::apply` 经写宿主登记；空名单或该主体
//! 已被停用时 fail-closed（零 outbox）。这不是漏装门，是把门的现状说清楚。

use crate::delivery_api::DeliveryStatus;

/// 发送相关拒绝原因。全是「改请求/补事实」类，重试同一个请求没有意义。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SendError {
    /// 草稿不存在，或不属于这条跟踪项。
    DraftNotFound(String),
    /// 回传的文本修订与库里已审修订不一致。
    RevisionMismatch { expected: u64, actual: u64 },
    /// 草稿已因先前阻断进入待重审，不能用旧审签再发。
    DraftPendingReview(String),
    /// 回传的证据修订与草稿上记的不一致。
    EvidenceMismatch { draft: String, presented: String },
    /// 当前事实的证据修订已经变了：受理点或出站点都得挡。
    EvidenceChanged { reviewed: String, current: String },
    /// 不是发布操作人；这条需求跨段不派生。
    NotReleaseOperator,
    /// 目标通道为空：连发到哪里都不知道。
    ChannelRequired,
    /// 跟踪项已关闭，不再接受新的发送意图。
    TrackingClosed(String),
    /// 意图不存在，或不属于该公司。
    IntentNotFound(String),
    /// 意图绑定的通道在出站台账里没有对应条目：绑定不成立。
    ///
    /// 出站工作者读的是 `outbox_deliveries.destination_id`，意图记的是
    /// `delivery_send_intents.target_channel`。两处必须指向同一个通道，否则
    /// 「意图绑定了发往何处」只是一句话，实际派发按另一行取值。这种状态下
    /// 不能判断「将发到哪里」，只能阻断。
    ChannelUnbound { intent_id: String, channel: String },
    /// 意图没有任何目标绑定（`026` 之前的旧意图，或从备份恢复后被改过的库）。
    ///
    /// 与 [`SendError::TargetMismatch`] 分开：这一档连「当初发给谁」都没有记录，
    /// 唯一正确处置是**作废并重新受理**；而目标不一致时两侧都有值，要保留下来供对账。
    /// 合成一档会让两块信息只剩一块。
    TargetUnbound { intent_id: String },
    /// 意图记的目标与草稿指向的目标不是同一个。
    ///
    /// 这条不是「再查一遍草稿」：绑定行存 `target_id`，就是为了在草稿被换掉、
    /// 目标被改成别家的、或意图早于本表出现时，仍能判断「这条答复当初是给哪个客户目标的」。
    /// 两者不一致时既不能发也不能猜，只能阻断。
    TargetMismatch { intent: String, draft: String },
    /// 意图当前状态不允许这一步。
    IntentState { intent_id: String, status: String },
    /// 出站前重验不通过，本次已把意图与草稿转待重审并写了 `block-send` 审计。
    ///
    /// 与 `IntentState` 分开，是因为两者的**可追溯性不同**：`Blocked` 说明状态刚刚
    /// 被本次调用改过、审计里已经有这一笔；`IntentState` 说明意图早就处于某个状态、
    /// 本次一行都没写。合成一档时，调用方无法判断「要不要补一条拒绝审计」——
    /// 一律补会把一次阻断记成两条，一律不补会让真正的拒绝无痕。
    Blocked { intent_id: String, reason: String },
    /// 对账结果不在允许值域。
    ReconcileResultInvalid(String),
}

impl SendError {
    pub fn code(&self) -> &'static str {
        match self {
            Self::DraftNotFound(_) => "SEND_DRAFT_NOT_FOUND",
            Self::RevisionMismatch { .. } => "SEND_REVISION_MISMATCH",
            Self::DraftPendingReview(_) => "SEND_DRAFT_PENDING_REVIEW",
            Self::EvidenceMismatch { .. } => "SEND_EVIDENCE_MISMATCH",
            Self::EvidenceChanged { .. } => "SEND_EVIDENCE_CHANGED",
            Self::NotReleaseOperator => "SEND_NOT_RELEASE_OPERATOR",
            Self::ChannelRequired => "SEND_CHANNEL_REQUIRED",
            Self::TrackingClosed(_) => "SEND_TRACKING_CLOSED",
            Self::IntentNotFound(_) => "SEND_INTENT_NOT_FOUND",
            Self::ChannelUnbound { .. } => "SEND_CHANNEL_UNBOUND",
            Self::TargetUnbound { .. } => "SEND_TARGET_UNBOUND",
            Self::TargetMismatch { .. } => "SEND_TARGET_MISMATCH",
            Self::IntentState { .. } => "SEND_INTENT_STATE",
            Self::Blocked { .. } => BLOCKED_CODE,
            Self::ReconcileResultInvalid(_) => "SEND_RECONCILE_RESULT_INVALID",
        }
    }

    pub fn explain(&self) -> String {
        match self {
            Self::DraftNotFound(id) => format!("草稿 {id} 不存在，或不属于这条跟踪项"),
            Self::RevisionMismatch { expected, actual } => {
                format!("已审文本修订是 {expected}，提交的是 {actual}。重读草稿并带回实际修订")
            }
            Self::DraftPendingReview(id) => {
                format!("草稿 {id} 已进待重审：旧审签不能再发。先核对差异、重新审签再发送")
            }
            Self::EvidenceMismatch { draft, presented } => format!(
                "草稿依据的证据修订是 {draft}，提交的是 {presented}。两个都不能由发送命令改写"
            ),
            Self::EvidenceChanged { reviewed, current } => {
                format!("证据已变化：已审 {reviewed}，当前 {current}。旧答复不得发出")
            }
            Self::NotReleaseOperator => {
                "发送有对外后果，需要发布操作人授权（StageRequirement::Release）；项目成员身份不够"
                    .to_string()
            }
            Self::ChannelRequired => {
                "--target-channel 不能为空：发往哪里是发送的一部分".to_string()
            }
            Self::TrackingClosed(id) => format!("跟踪项 {id} 已关闭，不再接受发送意图"),
            Self::IntentNotFound(id) => format!("发送意图 {id} 不存在，或不属于这家公司"),
            Self::ChannelUnbound { intent_id, channel } => format!(
                "发送意图 {intent_id} 绑定通道 {channel}，但出站台账里没有这条意图在该通道上的条目：\
                 绑定不成立，无法判断将发往何处。不要按另一行派发，先核对 outbox 与意图"
            ),
            Self::TargetUnbound { intent_id } => format!(
                "发送意图 {intent_id} 没有目标绑定：不能说清这条答复是发给哪个客户目标的。\
                 不要把草稿今天指向的目标当成当时的答案——先作废这条意图，按当前草稿重新受理"
            ),
            Self::TargetMismatch { intent, draft } => format!(
                "发送意图记录的目标是 {intent}，草稿指向的是 {draft}：\
                 发送意图不能换目标，改目标等于换一件事。先作废这条意图，按当前草稿重新受理"
            ),
            Self::IntentState { intent_id, status } => {
                format!("发送意图 {intent_id} 当前是 {status}，这一步不适用于该状态")
            }
            Self::Blocked { intent_id, reason } => format!(
                "出站前重验不通过，发送意图 {intent_id} 与对应草稿已转待重审：{reason}。\
                 本次已留 block-send 审计，不要重发旧意图"
            ),
            Self::ReconcileResultInvalid(value) => format!(
                "对账结果 {value} 不允许：只接受 unknown 或 not-dispatched；\
                 渠道送达必须另有查证记录，不能口头写 confirmed"
            ),
        }
    }
}

/// 幂等回执里的命令名。与草稿/关联各有自己的作业域。
pub const COMMAND_SEND_DRAFT: &str = "send-delivery-draft";

/// 「出站前被阻断」的稳定码。
///
/// 单独成常量而不是让调用方比对字面量：CLI 要据此决定**是否补写拒绝审计**，
/// 写错一个字就会变成「阻断记两条」或「拒绝无痕」，两种都不该靠人工对齐。
pub const BLOCKED_CODE: &str = "SEND_BLOCKED";

/// 受理点的发送命令。`text_revision` 与 `evidence_revision` 是调用方**回传已审内容**，
/// 不是让调用方重新声明事实——两者任一不符就拒绝。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SendDraftCommand {
    pub idempotency_key: String,
    pub company_id: String,
    pub tracking_id: String,
    pub draft_id: String,
    pub text_revision: u64,
    pub evidence_revision: String,
    /// 渠道实例/账号引用，不是令牌。
    pub target_channel: String,
    /// 由本机主体装配，不接受自报。
    pub actor_id: String,
    pub correlation_id: String,
    pub decided_at: String,
}

impl SendDraftCommand {
    pub fn validate(&self) -> Result<(), SendError> {
        if self.text_revision == 0 {
            return Err(SendError::RevisionMismatch {
                expected: 1,
                actual: 0,
            });
        }
        if self.evidence_revision.trim().is_empty() {
            return Err(SendError::EvidenceMismatch {
                draft: "（非空）".to_string(),
                presented: String::new(),
            });
        }
        if self.target_channel.trim().is_empty() {
            return Err(SendError::ChannelRequired);
        }
        Ok(())
    }

    /// 幂等指纹：已审内容 + 发往哪里 + 谁提交。键本身不进指纹。
    pub fn payload_fields(&self) -> Vec<(&'static str, String)> {
        vec![
            ("company", self.company_id.clone()),
            ("tracking", self.tracking_id.clone()),
            ("draft", self.draft_id.clone()),
            ("text-revision", self.text_revision.to_string()),
            ("evidence-revision", self.evidence_revision.clone()),
            ("channel", self.target_channel.clone()),
            ("actor", self.actor_id.clone()),
        ]
    }
}

/// 意图 ID 由「发的是哪一版、发往哪里」派生；操作者与幂等键不进 ID。
pub fn send_intent_id(command: &SendDraftCommand) -> String {
    let parts = [
        "delivery-send-v1",
        &command.company_id,
        &command.tracking_id,
        &command.draft_id,
        &command.text_revision.to_string(),
        &command.evidence_revision,
        &command.target_channel,
    ];
    format!(
        "send-{}",
        crate::canonical_json::length_prefixed_digest(&parts)
    )
}

/// 发送意图的只读快照（工作台待决装配）。不带渠道回执正文。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SendIntentSnapshot {
    pub send_intent_id: String,
    pub tracking_id: String,
    pub project_id: String,
    pub target_id: String,
    pub status: String,
    pub block_reason: String,
    pub reconcile_note: String,
    pub evidence_revision: String,
    pub accepted_by: String,
    /// `outbox_deliveries.status`；没有出站行时为 `None`。
    pub outbox_status: Option<String>,
}

/// 受理结果。与冻结的 `DraftSendResponse` 同形。
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct SendDraftOutcome {
    pub send_intent_id: String,
    pub draft_id: String,
    pub text_revision: u64,
    pub evidence_revision: String,
    pub target_channel: String,
    /// 恒 true：走到这里说明意图已登记。
    pub registered: bool,
    /// 恒 `unknown`：提交成功不等于渠道送达。
    pub delivery_status: DeliveryStatus,
    /// 同键重放返回首次结果。
    pub replayed: bool,
    pub status: String,
    pub created_at: String,
}

impl SendDraftOutcome {
    /// 幂等回执解码。重放返回当时的结果，不用今天的事实重算——
    /// 否则重放会把「当时受理成功」改写成「今天还能发」，正是双点重验要挡的事。
    pub fn replayed_from(detail: &str) -> Result<Self, String> {
        let mut outcome: Self =
            serde_json::from_str(detail).map_err(|err| format!("结果体不是合法 JSON：{err}"))?;
        outcome.replayed = true;
        Ok(outcome)
    }
}

/// 出站前重验的输入。只有意图 ID：其余事实（草稿、修订、证据、通道）
/// 都由宿主从库里读，调用方无从声称。
///
/// `actor_id` 不在命令里：主体由写层从会话主体取，不接受自报。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CheckSendIntentCommand {
    pub company_id: String,
    pub intent_id: String,
    pub correlation_id: String,
    pub decided_at: String,
}

/// 对账登记的输入。`result` 的取值域由 `ReconcileResult` 守住，
/// 不在本结构里放宽成任意字符串。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ReconcileSendIntentCommand {
    pub company_id: String,
    pub intent_id: String,
    pub result: ReconcileResult,
    pub correlation_id: String,
    pub decided_at: String,
}

/// 出站工作者的重验结论。`ready=true` **不等于已经发出**。
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct SendCheckOutcome {
    pub send_intent_id: String,
    pub status: String,
    pub ready: bool,
    pub draft_id: String,
    pub text_revision: u64,
    pub evidence_revision: String,
    /// 重验通过时的诚实说明：本命令不外发。
    pub note: String,
}

/// 对账结果。只有两种，且都不推断渠道已送达。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ReconcileResult {
    /// 回包丢失或查不到：保持未知，进入对账，不重发、不记失败。
    Unknown,
    /// 查证确认没进渠道：转待重审，人工重走发送；不自动补发。
    NotDispatched,
}

impl ReconcileResult {
    pub fn parse(text: &str) -> Result<Self, SendError> {
        match text {
            "unknown" => Ok(Self::Unknown),
            "not-dispatched" => Ok(Self::NotDispatched),
            other => Err(SendError::ReconcileResultInvalid(other.to_string())),
        }
    }

    pub fn as_str(self) -> &'static str {
        match self {
            Self::Unknown => "unknown",
            Self::NotDispatched => "not-dispatched",
        }
    }
}

/// 对账登记结果。
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct ReconcileOutcome {
    pub send_intent_id: String,
    pub result: String,
    pub intent_status: String,
    /// 恒 `unknown`；本命令不写送达结论。
    pub delivery_status: DeliveryStatus,
    pub note: String,
}

#[cfg(test)]
mod tests {
    use super::*;

    fn command() -> SendDraftCommand {
        SendDraftCommand {
            idempotency_key: "key-1".to_string(),
            company_id: "company-default".to_string(),
            tracking_id: "dt-1".to_string(),
            draft_id: "draft-1".to_string(),
            text_revision: 2,
            evidence_revision: "o-1".to_string(),
            target_channel: "channel-acme".to_string(),
            actor_id: "alice".to_string(),
            correlation_id: "req-1".to_string(),
            decided_at: "2026-11-23T10:00:00Z".to_string(),
        }
    }

    #[test]
    fn empty_channel_is_refused() {
        let mut command = command();
        command.target_channel = "  ".to_string();
        assert_eq!(command.validate(), Err(SendError::ChannelRequired));
        assert_eq!(SendError::ChannelRequired.code(), "SEND_CHANNEL_REQUIRED");
    }

    /// 绑定不成立必须是独立码：它不是「意图不存在」，也不是「状态不对」。
    ///
    /// 两种情况都容易被读成同一个「查不到」，但处置完全不同：意图不存在要核对
    /// `--intent` 抄错没有；绑定不成立要核对 outbox 与意图是否指向同一通道。
    #[test]
    fn an_unbound_channel_is_not_reported_as_a_missing_intent() {
        let err = SendError::ChannelUnbound {
            intent_id: "si-1".to_string(),
            channel: "channel-acme".to_string(),
        };
        assert_eq!(err.code(), "SEND_CHANNEL_UNBOUND");
        assert_ne!(
            err.code(),
            SendError::IntentNotFound("si-1".to_string()).code()
        );
        let text = err.explain();
        assert!(text.contains("channel-acme"), "要说清是哪个通道：{text}");
        assert!(text.contains("outbox"), "要指出核对对象：{text}");
    }

    /// 目标不一致不是通道问题：处置是「作废这条意图、按当前草稿重新受理」，
    /// 而不是「核对 outbox 与意图是否指向同一通道」。两个码必须分开。
    #[test]
    fn a_target_mismatch_is_not_reported_as_a_channel_problem() {
        let err = SendError::TargetMismatch {
            intent: "t-2".to_string(),
            draft: "t-1".to_string(),
        };
        assert_eq!(err.code(), "SEND_TARGET_MISMATCH");
        assert_ne!(
            err.code(),
            SendError::ChannelUnbound {
                intent_id: "si-1".to_string(),
                channel: "channel-acme".to_string(),
            }
            .code()
        );
        let text = err.explain();
        assert!(
            text.contains("t-2") && text.contains("t-1"),
            "两个目标都要给出：{text}"
        );
        assert!(text.contains("作废"), "要给出处置动作：{text}");
    }

    /// 「没有绑定」与「绑到了别的目标」是两件事：前者两块信息只剩一块（无从对账），
    /// 后者两侧都有值。合成一档会让处置动作被误读成「核对两个目标」。
    #[test]
    fn a_missing_target_binding_is_not_the_same_as_a_mismatched_target() {
        let unbound = SendError::TargetUnbound {
            intent_id: "si-1".to_string(),
        };
        assert_eq!(unbound.code(), "SEND_TARGET_UNBOUND");
        assert_ne!(
            unbound.code(),
            SendError::TargetMismatch {
                intent: "t-2".to_string(),
                draft: "t-1".to_string(),
            }
            .code()
        );
        let text = unbound.explain();
        assert!(text.contains("没有目标绑定"), "{text}");
        assert!(
            text.contains("不要把草稿今天指向的目标当成当时的答案"),
            "要说清为什么不能按草稿现查：{text}"
        );
    }

    /// 阻断与「意图本来就是待重审」必须是两个码。
    ///
    /// 合成一档时，CLI 无法判断本次调用有没有写过状态：一律补拒绝审计会把一次阻断
    /// 记成两条（`block-send` + `denied`），一律不补会让真正的拒绝无痕。
    #[test]
    fn a_blocked_check_is_not_the_same_code_as_a_stale_intent() {
        let blocked = SendError::Blocked {
            intent_id: "si-1".to_string(),
            reason: "证据已变化".to_string(),
        };
        let stale = SendError::IntentState {
            intent_id: "si-1".to_string(),
            status: "pending-review".to_string(),
        };
        assert_eq!(blocked.code(), BLOCKED_CODE);
        assert_ne!(blocked.code(), stale.code());
        assert!(
            blocked.explain().contains("待重审"),
            "阻断要说明状态已经改过：{}",
            blocked.explain()
        );
        assert!(
            stale.explain().contains("不适用于该状态"),
            "零写入的拒绝要说明这一步不适用：{}",
            stale.explain()
        );
    }

    #[test]
    fn intent_id_ignores_actor_and_key_but_not_revision_or_channel() {
        let first = command();
        let mut same = first.clone();
        same.actor_id = "bob".to_string();
        same.idempotency_key = "key-2".to_string();
        assert_eq!(send_intent_id(&first), send_intent_id(&same));

        let mut new_text_revision = first.clone();
        new_text_revision.text_revision = 3;
        assert_ne!(send_intent_id(&first), send_intent_id(&new_text_revision));

        let mut new_channel = first.clone();
        new_channel.target_channel = "channel-other".to_string();
        assert_ne!(send_intent_id(&first), send_intent_id(&new_channel));
    }

    #[test]
    fn reconcile_result_has_no_delivered_value() {
        assert_eq!(
            ReconcileResult::parse("unknown"),
            Ok(ReconcileResult::Unknown)
        );
        assert_eq!(
            ReconcileResult::parse("not-dispatched"),
            Ok(ReconcileResult::NotDispatched)
        );
        assert_eq!(
            ReconcileResult::parse("delivered"),
            Err(SendError::ReconcileResultInvalid("delivered".to_string()))
        );
    }
}
