//! 制品分发意图（P10 1.2 / MP04）。
//!
//! 与 [`crate::delivery_send`] 分开：发送是「已审文本经通道出去」；
//! 分发是「已接受制品落到一个目的地」。共用一张表会让 57 条发送用例
//! 和 MP-T4 的错投注入互相污染。
//!
//! 本模块负责命令形状、通道词表、授权行形状、ID 派生，以及旧行回填判据。
//! 写入在 `store::dispatch`。CLI 受理（tasks 2.1）另接；
//! `insert_delivery_dispatch` 本切片还不核验授权。

/// 已声明的分发通道。首发只有部署（design D4）；词表扩容要换表，不能改 031 的 CHECK。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DispatchChannel {
    Deploy,
}

impl DispatchChannel {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Deploy => "deploy",
        }
    }

    /// 未知文本返回 `None`：未声明通道由库层 CHECK 拒绝，应用层同样不得猜成部署。
    pub fn parse(text: &str) -> Option<Self> {
        match text {
            "deploy" => Some(Self::Deploy),
            _ => None,
        }
    }
}

/// 一次分发受理要持久绑定的对象。ID 由这些字段派生，操作者不进 ID。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NewDispatch {
    pub company_id: String,
    pub project_id: String,
    pub tracking_id: String,
    pub target_id: String,
    pub artifact_revision: String,
    pub verdict: String,
    pub verdict_evidence_revision: String,
    pub channel: String,
    pub dest_environment: String,
    pub dest_identity: String,
    pub actor_id: String,
}

/// 入口拒绝。全部是「改请求」，重试同一份不会变成另一条通道。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum DispatchError {
    UndeclaredChannel(String),
    BlankField(&'static str),
    TargetNotFound {
        tracking_id: String,
        target_id: String,
    },
    NotProjectMember {
        principal_id: String,
    },
    NotProjectOwner {
        principal_id: String,
    },
    PolicyMissing {
        project_id: String,
        channel: String,
    },
    PolicyDisabled {
        project_id: String,
        channel: String,
    },
    TargetUnauthorized {
        target_id: String,
    },
    ApprovalRequired {
        grant_id: String,
    },
    TrackingNotFound {
        tracking_id: String,
    },
    TrackingClosed {
        tracking_id: String,
    },
    ProjectMismatch {
        tracking_project: String,
        presented: String,
    },
    ArtifactNotAccepted {
        artifact_revision: String,
    },
    VerdictMissing {
        target_id: String,
        current: String,
    },
    VerdictMismatch {
        current: String,
        presented: String,
    },
    EvidenceRevisionMismatch {
        current: String,
        presented: String,
    },
    IntentNotFound {
        dispatch_id: String,
    },
    IntentState {
        dispatch_id: String,
        status: String,
    },
    /// 出站前重验不通过：本次已把意图转待复核并写了 `block-dispatch` 审计。
    Blocked {
        dispatch_id: String,
        reason: String,
    },
}

/// 「出站前被阻断」的稳定码。CLI 据此决定要不要再补一条 denied 审计。
pub const BLOCKED_CODE: &str = "DISPATCH_BLOCKED";

impl DispatchError {
    pub fn code(&self) -> &'static str {
        match self {
            Self::UndeclaredChannel(_) => "DISPATCH_CHANNEL_UNDECLARED",
            Self::BlankField(_) => "DISPATCH_BLANK_FIELD",
            Self::TargetNotFound { .. } => "DISPATCH_TARGET_NOT_FOUND",
            Self::NotProjectMember { .. } => "DISPATCH_NOT_PROJECT_MEMBER",
            Self::NotProjectOwner { .. } => "DISPATCH_NOT_PROJECT_OWNER",
            Self::PolicyMissing { .. } => "DISPATCH_POLICY_MISSING",
            Self::PolicyDisabled { .. } => "DISPATCH_POLICY_DISABLED",
            Self::TargetUnauthorized { .. } => "DISPATCH_TARGET_UNAUTHORIZED",
            Self::ApprovalRequired { .. } => "DISPATCH_APPROVAL_REQUIRED",
            Self::TrackingNotFound { .. } => "DISPATCH_TRACKING_NOT_FOUND",
            Self::TrackingClosed { .. } => "DISPATCH_TRACKING_CLOSED",
            Self::ProjectMismatch { .. } => "DISPATCH_PROJECT_MISMATCH",
            Self::ArtifactNotAccepted { .. } => "DISPATCH_ARTIFACT_NOT_ACCEPTED",
            Self::VerdictMissing { .. } => "DISPATCH_VERDICT_MISSING",
            Self::VerdictMismatch { .. } => "DISPATCH_VERDICT_MISMATCH",
            Self::EvidenceRevisionMismatch { .. } => "DISPATCH_EVIDENCE_REVISION_MISMATCH",
            Self::IntentNotFound { .. } => "DISPATCH_INTENT_NOT_FOUND",
            Self::IntentState { .. } => "DISPATCH_INTENT_STATE",
            Self::Blocked { .. } => BLOCKED_CODE,
        }
    }

    pub fn explain(&self) -> String {
        match self {
            Self::UndeclaredChannel(channel) => {
                format!("通道 {channel} 未声明：本 Change 只声明部署（deploy）")
            }
            Self::BlankField(field) => format!("{field} 不能是空串：分发意图必须能事后恢复绑定"),
            Self::TargetNotFound {
                tracking_id,
                target_id,
            } => format!("跟踪项 {tracking_id} 下没有目标 {target_id}"),
            Self::NotProjectMember { principal_id } => {
                format!("{principal_id} 不是该项目成员：负责人必须先是成员")
            }
            Self::NotProjectOwner { principal_id } => {
                format!("{principal_id} 不是该项目负责人：维护策略、授予目标和批准都要负责人")
            }
            Self::PolicyMissing {
                project_id,
                channel,
            } => format!("项目 {project_id} 没有通道 {channel} 的策略：未允许的通道不得分发"),
            Self::PolicyDisabled {
                project_id,
                channel,
            } => format!("项目 {project_id} 已关闭通道 {channel}"),
            Self::TargetUnauthorized { target_id } => {
                format!("目标 {target_id} 的该目的地尚未由负责人授予")
            }
            Self::ApprovalRequired { grant_id } => {
                format!("授予 {grant_id} 需要逐次批准，库里还没有批准记录")
            }
            Self::TrackingNotFound { tracking_id } => {
                format!("没有跟踪项 {tracking_id}：分发必须绑到已有跟踪项下的目标")
            }
            Self::TrackingClosed { tracking_id } => {
                format!("跟踪项 {tracking_id} 已关闭，不再接受新的分发意图")
            }
            Self::ProjectMismatch {
                tracking_project,
                presented,
            } => format!("跟踪项属于项目 {tracking_project}，请求给的是 {presented}：不得改绑项目"),
            Self::ArtifactNotAccepted { artifact_revision } => {
                format!("制品版本 {artifact_revision} 没有生效的接受记录：未接受的版本不得分发")
            }
            Self::VerdictMissing { target_id, current } => {
                format!("目标 {target_id} 当前判定是 {current}，不是有效覆盖：缺少当前有效判定")
            }
            Self::VerdictMismatch { current, presented } => {
                format!("当前判定是 {current}，请求给的是 {presented}：分发必须回传当时的有效判定")
            }
            Self::EvidenceRevisionMismatch { current, presented } => {
                format!("当前判定依据证据修订 {current}，请求给的是 {presented}：两者必须一致")
            }
            Self::IntentNotFound { dispatch_id } => {
                format!("分发意图 {dispatch_id} 不存在，或不属于这家公司")
            }
            Self::IntentState {
                dispatch_id,
                status,
            } => format!("分发意图 {dispatch_id} 当前是 {status}，这一步不适用于该状态"),
            Self::Blocked {
                dispatch_id,
                reason,
            } => format!(
                "出站前重验不通过，分发意图 {dispatch_id} 已转待复核：{reason}。\
                 本次已留 block-dispatch 审计，不要重发旧意图"
            ),
        }
    }
}

impl NewDispatch {
    pub fn validate(&self) -> Result<DispatchChannel, DispatchError> {
        let channel = DispatchChannel::parse(&self.channel)
            .ok_or_else(|| DispatchError::UndeclaredChannel(self.channel.clone()))?;
        for (name, value) in [
            ("company_id", self.company_id.as_str()),
            ("project_id", self.project_id.as_str()),
            ("tracking_id", self.tracking_id.as_str()),
            ("target_id", self.target_id.as_str()),
            ("artifact_revision", self.artifact_revision.as_str()),
            ("verdict", self.verdict.as_str()),
            (
                "verdict_evidence_revision",
                self.verdict_evidence_revision.as_str(),
            ),
            ("actor_id", self.actor_id.as_str()),
        ] {
            if value.trim().is_empty() {
                return Err(DispatchError::BlankField(name));
            }
        }
        match channel {
            DispatchChannel::Deploy => {
                if self.dest_environment.trim().is_empty() {
                    return Err(DispatchError::BlankField("dest_environment"));
                }
                if self.dest_identity.trim().is_empty() {
                    return Err(DispatchError::BlankField("dest_identity"));
                }
            }
        }
        Ok(channel)
    }
}

/// 分发 ID 只覆盖绑定对象，不含操作者与时间。
///
/// 同一组绑定重试必须落同一行，否则「换一个执行端重放同一意图」会变成另一条分发。
pub fn dispatch_id(command: &NewDispatch) -> String {
    let parts = [
        "delivery-dispatch-v1",
        &command.company_id,
        &command.project_id,
        &command.tracking_id,
        &command.target_id,
        &command.artifact_revision,
        &command.verdict,
        &command.verdict_evidence_revision,
        &command.channel,
        &command.dest_environment,
        &command.dest_identity,
    ];
    format!(
        "disp-{}",
        crate::canonical_json::length_prefixed_digest(&parts)
    )
}

/// 已落库的分发意图。字段与表列同名，便于事后按规格六项逐个读回。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DispatchRow {
    pub dispatch_id: String,
    pub company_id: String,
    pub project_id: String,
    pub tracking_id: String,
    pub target_id: String,
    pub artifact_revision: String,
    pub verdict: String,
    pub verdict_evidence_revision: String,
    pub channel: String,
    pub dest_environment: String,
    pub dest_identity: String,
    pub accepted_by: String,
    pub created_at_ms: i64,
}

/// 写入项目通道策略。维护人走参数，不进这一行。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NewChannelPolicy {
    pub company_id: String,
    pub project_id: String,
    pub channel: String,
    pub enabled: bool,
    pub requires_approval: bool,
}

/// 已落库的项目通道策略。维护人是 `project_owners`，不写在本行里。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ChannelPolicy {
    pub company_id: String,
    pub project_id: String,
    pub channel: String,
    pub enabled: bool,
    pub requires_approval: bool,
    pub revision: u64,
    pub updated_at_ms: i64,
}

/// 分发前核验要查的六项绑定里与授权有关的那些。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DispatchAuthQuery {
    pub company_id: String,
    pub project_id: String,
    pub tracking_id: String,
    pub target_id: String,
    pub channel: String,
    pub dest_environment: String,
    pub dest_identity: String,
}

/// 目标 + 目的地的授予。ID 不含授予人：同一目的地重授不另开一行。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NewTargetGrant {
    pub company_id: String,
    pub project_id: String,
    pub tracking_id: String,
    pub target_id: String,
    pub channel: String,
    pub dest_environment: String,
    pub dest_identity: String,
    pub granted_by: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TargetGrantRow {
    pub grant_id: String,
    pub company_id: String,
    pub project_id: String,
    pub tracking_id: String,
    pub target_id: String,
    pub channel: String,
    pub dest_environment: String,
    pub dest_identity: String,
    pub granted_by: String,
    pub revision: u64,
    pub active: bool,
    pub updated_at_ms: i64,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DispatchApprovalRow {
    pub approval_id: String,
    pub company_id: String,
    pub project_id: String,
    pub grant_id: String,
    pub approver_id: String,
    pub decided_at_ms: i64,
    pub note: String,
}

/// 分发前的授权核验。缺策略、缺授予、缺批准是三个不同答案。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DispatchClearance {
    pub grant_id: String,
    pub approval_id: Option<String>,
}

/// 受理点命令：六项绑定在 [`NewDispatch`]，审计字段单独放。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AcceptDispatchCommand {
    pub dispatch: NewDispatch,
    pub correlation_id: String,
    pub decided_at: String,
}

/// 受理结果。`replayed` 表示同一组绑定再次提交，没有第二行、没有出站。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DispatchAcceptOutcome {
    pub dispatch_id: String,
    pub project_id: String,
    pub tracking_id: String,
    pub target_id: String,
    pub artifact_revision: String,
    pub verdict: String,
    pub verdict_evidence_revision: String,
    pub channel: String,
    pub dest_environment: String,
    pub dest_identity: String,
    pub replayed: bool,
}

/// 出站工作者的重验结论。`ready=true` **不等于已经发出**。
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct DispatchCheckOutcome {
    pub dispatch_id: String,
    pub status: String,
    pub ready: bool,
    pub note: String,
}

/// 出站前重验命令。按意图上的原绑定重装当前事实，不接受新的目的地。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RecheckDispatchCommand {
    pub company_id: String,
    pub dispatch_id: String,
    pub actor_id: String,
    pub correlation_id: String,
    pub decided_at: String,
}

/// 目标级「哪一版」的三组证据（P10 2.3）。与 P8 发送三证分开：这里的分发是制品分发意图。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum VersionLeg {
    Accepted,
    Dispatched,
    Effective,
}

impl VersionLeg {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Accepted => "accepted",
            Self::Dispatched => "dispatched",
            Self::Effective => "effective",
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::Accepted => "验收过哪版",
            Self::Dispatched => "分发过哪版",
            Self::Effective => "生效哪版",
        }
    }

    pub fn source_table(self) -> &'static str {
        match self {
            Self::Accepted => "acceptances",
            Self::Dispatched => "delivery_dispatches",
            Self::Effective => "delivery_observations",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct VersionRecord {
    pub revision: String,
    pub id: String,
    pub detail: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct VersionEvidence {
    pub leg: VersionLeg,
    pub availability: crate::delivery_evidence::EvidenceAvailability,
    pub versions: Vec<VersionRecord>,
    pub reason: Option<String>,
}

impl VersionEvidence {
    pub fn found(leg: VersionLeg, versions: Vec<VersionRecord>, note: Option<String>) -> Self {
        Self {
            leg,
            availability: crate::delivery_evidence::EvidenceAvailability::Found,
            versions,
            reason: note,
        }
    }

    pub fn absent(leg: VersionLeg, reason: impl Into<String>) -> Self {
        Self {
            leg,
            availability: crate::delivery_evidence::EvidenceAvailability::Absent,
            versions: Vec::new(),
            reason: Some(reason.into()),
        }
    }

    pub fn absent_with_refs(
        leg: VersionLeg,
        reason: impl Into<String>,
        versions: Vec<VersionRecord>,
    ) -> Self {
        Self {
            leg,
            availability: crate::delivery_evidence::EvidenceAvailability::Absent,
            versions,
            reason: Some(reason.into()),
        }
    }

    pub fn ambiguous(
        leg: VersionLeg,
        reason: impl Into<String>,
        versions: Vec<VersionRecord>,
    ) -> Self {
        Self {
            leg,
            availability: crate::delivery_evidence::EvidenceAvailability::Ambiguous,
            versions,
            reason: Some(reason.into()),
        }
    }
}

/// 一个客户目标上的三组版本证据。不判覆盖、不说可以分发。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TargetVersionView {
    pub company_id: String,
    pub project_id: String,
    pub tracking_id: String,
    pub target_id: String,
    pub customer_id: String,
    pub environment: String,
    pub accepted: VersionEvidence,
    pub dispatched: VersionEvidence,
    pub effective: VersionEvidence,
}

impl TargetVersionView {
    pub fn legs(&self) -> [&VersionEvidence; 3] {
        [&self.accepted, &self.dispatched, &self.effective]
    }

    pub fn render(&self) -> String {
        use std::fmt::Write as _;
        let mut out = String::new();
        let _ = writeln!(
            out,
            "版本证据（验收 / 分发 / 生效，不可互推）：{}/{} → {}/{}",
            self.company_id, self.tracking_id, self.customer_id, self.environment
        );
        let _ = writeln!(out, "目标 {}\n", self.target_id);
        for leg in self.legs() {
            let avail = match leg.availability {
                crate::delivery_evidence::EvidenceAvailability::Found => {
                    format!("found {} 个版本", leg.versions.len())
                }
                crate::delivery_evidence::EvidenceAvailability::Absent => "absent".to_string(),
                crate::delivery_evidence::EvidenceAvailability::Ambiguous => {
                    format!("ambiguous {} 条候选", leg.versions.len())
                }
            };
            let _ = writeln!(
                out,
                "{}（{}）{}",
                leg.leg.label(),
                leg.leg.source_table(),
                avail
            );
            for record in &leg.versions {
                let revision = if record.revision.is_empty() {
                    "(无版本)"
                } else {
                    record.revision.as_str()
                };
                let _ = writeln!(out, "  {revision}  {}  {}", record.id, record.detail);
            }
            if let Some(reason) = &leg.reason {
                let _ = writeln!(out, "  依据：{reason}");
            }
            out.push('\n');
        }
        let missing: Vec<&str> = self
            .legs()
            .iter()
            .filter(|leg| !leg.availability.is_found())
            .map(|leg| leg.leg.label())
            .collect();
        if missing.is_empty() {
            let _ = writeln!(out, "三组版本都有记录。这不等于已覆盖，也不等于已经送达。");
        } else {
            let _ = writeln!(
                out,
                "缺口：{}。某一组在，不能替另一组补上。",
                missing.join("、")
            );
        }
        out
    }

    pub fn to_json(&self) -> serde_json::Value {
        let leg = |leg: &VersionEvidence| {
            serde_json::json!({
                "leg": leg.leg.as_str(),
                "source_table": leg.leg.source_table(),
                "availability": leg.availability.as_str(),
                "reason": leg.reason,
                "versions": leg
                    .versions
                    .iter()
                    .map(|record| serde_json::json!({
                        "revision": record.revision,
                        "id": record.id,
                        "detail": record.detail,
                    }))
                    .collect::<Vec<_>>(),
            })
        };
        serde_json::json!({
            "company_id": self.company_id,
            "project_id": self.project_id,
            "tracking_id": self.tracking_id,
            "target_id": self.target_id,
            "customer_id": self.customer_id,
            "environment": self.environment,
            "accepted": leg(&self.accepted),
            "dispatched": leg(&self.dispatched),
            "effective": leg(&self.effective),
        })
    }
}

pub fn target_grant_id(grant: &NewTargetGrant) -> String {
    let parts = [
        "dispatch-target-grant-v1",
        &grant.company_id,
        &grant.project_id,
        &grant.tracking_id,
        &grant.target_id,
        &grant.channel,
        &grant.dest_environment,
        &grant.dest_identity,
    ];
    format!(
        "dgr-{}",
        crate::canonical_json::length_prefixed_digest(&parts)
    )
}

/// 旧行在 MP04 分发里是哪一类对象。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LegacyKind {
    SendIntent,
    Target,
    Dispatch,
}

/// 旧待发发送意图：T04 的行，不是分发意图。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LegacySendFacts {
    pub send_intent_id: String,
    pub tracking_id: String,
    pub status: String,
    /// 绑定表上的目标。`None` 表示没有绑定行。
    pub bound_target_id: Option<String>,
    pub bound_target_exists: bool,
    /// 跟踪项下现有目标数。只进说明，不参与挑选。
    pub tracking_target_count: u64,
    pub outbound_recorded: bool,
}

/// 旧客户目标。没有目的地授予就不能分发。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LegacyTargetFacts {
    pub target_id: String,
    pub tracking_id: String,
    pub environment: String,
    pub has_active_grant: bool,
}

/// 已落库的分发意图。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LegacyDispatchFacts {
    pub dispatch_id: String,
    pub target_id: String,
    pub target_exists: bool,
    pub outbound_recorded: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ResumeVerdict {
    /// 目标可唯一恢复，允许进入出站前重验（2.2）。不表示授权已过。
    EligibleForRecheck,
    /// 无法恢复目标：阻断并进入待复核。不得猜、不得换。
    BlockPendingReview,
    /// 已发或结果未知：保留历史，先对账。
    ReconcileFirst,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ResumeReason {
    TrackingOnly,
    BoundTargetGone,
    SendIsNotDispatch,
    TargetHasNoGrant,
    DispatchTargetGone,
    AlreadyOutbound,
    UniquelyRecoverable,
}

impl ResumeReason {
    pub fn as_code(self) -> &'static str {
        match self {
            Self::TrackingOnly => "DISPATCH_RESUME_TRACKING_ONLY",
            Self::BoundTargetGone => "DISPATCH_RESUME_TARGET_GONE",
            Self::SendIsNotDispatch => "DISPATCH_RESUME_SEND_IS_NOT_DISPATCH",
            Self::TargetHasNoGrant => "DISPATCH_RESUME_TARGET_UNAUTHORIZED",
            Self::DispatchTargetGone => "DISPATCH_RESUME_DISPATCH_TARGET_GONE",
            Self::AlreadyOutbound => "DISPATCH_RESUME_RECONCILE_FIRST",
            Self::UniquelyRecoverable => "DISPATCH_RESUME_ELIGIBLE",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LiftAction {
    /// 作废旧意图，受理时显式给出 target_id。
    ReacceptWithExplicitTarget,
    /// 负责人授予目的地，再显式受理分发。
    GrantThenAcceptDispatch,
    /// 先对账；对账完成后再决定是否新开分发，不改原行目标。
    ReconcileThenNewDispatch,
    /// 进入出站前重验。
    RecheckAtOutbound,
}

impl LiftAction {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::ReacceptWithExplicitTarget => "reaccept-with-explicit-target",
            Self::GrantThenAcceptDispatch => "grant-then-accept-dispatch",
            Self::ReconcileThenNewDispatch => "reconcile-then-new-dispatch",
            Self::RecheckAtOutbound => "recheck-at-outbound",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ResumeDecision {
    pub kind: LegacyKind,
    pub id: String,
    pub verdict: ResumeVerdict,
    pub reason: ResumeReason,
    pub lift: LiftAction,
    /// 行上原来记的目标。阻断时仍可回看，不是「继续用这个」。
    pub recorded_target_id: Option<String>,
    pub explain: String,
}

impl ResumeDecision {
    /// 允许继续时才能给出目标。阻断路径恒为 `None`，避免把猜测包装成恢复。
    pub fn recovered_target_id(&self) -> Option<&str> {
        match self.verdict {
            ResumeVerdict::EligibleForRecheck => self.recorded_target_id.as_deref(),
            ResumeVerdict::BlockPendingReview | ResumeVerdict::ReconcileFirst => None,
        }
    }
}

pub fn resume_send_intent(facts: &LegacySendFacts) -> ResumeDecision {
    let recorded = facts
        .bound_target_id
        .as_ref()
        .map(|id| id.trim())
        .filter(|id| !id.is_empty())
        .map(str::to_string);
    if facts.outbound_recorded || facts.status == "reconciling" {
        return ResumeDecision {
            kind: LegacyKind::SendIntent,
            id: facts.send_intent_id.clone(),
            verdict: ResumeVerdict::ReconcileFirst,
            reason: ResumeReason::AlreadyOutbound,
            lift: LiftAction::ReconcileThenNewDispatch,
            recorded_target_id: recorded,
            explain: format!(
                "发送意图 {} 已外发或结果未知：保留历史并先对账，不得改写目标后继续分发",
                facts.send_intent_id
            ),
        };
    }
    match recorded {
        None => ResumeDecision {
            kind: LegacyKind::SendIntent,
            id: facts.send_intent_id.clone(),
            verdict: ResumeVerdict::BlockPendingReview,
            reason: ResumeReason::TrackingOnly,
            lift: LiftAction::ReacceptWithExplicitTarget,
            recorded_target_id: None,
            explain: format!(
                "发送意图 {} 只能恢复到跟踪项 {}（其下现有 {} 个目标也不得选用）。\
                 阻断并待复核：作废后重新受理，显式给出目标",
                facts.send_intent_id, facts.tracking_id, facts.tracking_target_count
            ),
        },
        Some(target_id) if !facts.bound_target_exists => ResumeDecision {
            kind: LegacyKind::SendIntent,
            id: facts.send_intent_id.clone(),
            verdict: ResumeVerdict::BlockPendingReview,
            reason: ResumeReason::BoundTargetGone,
            lift: LiftAction::ReacceptWithExplicitTarget,
            recorded_target_id: Some(target_id.clone()),
            explain: format!(
                "发送意图 {} 绑定的目标 {target_id} 已不在。不得改绑到跟踪项 {} 下的兄弟目标",
                facts.send_intent_id, facts.tracking_id
            ),
        },
        Some(target_id) => ResumeDecision {
            kind: LegacyKind::SendIntent,
            id: facts.send_intent_id.clone(),
            verdict: ResumeVerdict::BlockPendingReview,
            reason: ResumeReason::SendIsNotDispatch,
            lift: LiftAction::GrantThenAcceptDispatch,
            recorded_target_id: Some(target_id),
            explain: format!(
                "发送意图 {} 是 T04 文本外发，不是 MP04 分发：不得回填成分发意图或目的地授予",
                facts.send_intent_id
            ),
        },
    }
}

/// 已有授予的目标不是「被阻断的旧行」，不进回填清单。
pub fn resume_target(facts: &LegacyTargetFacts) -> Option<ResumeDecision> {
    if facts.has_active_grant {
        return None;
    }
    Some(ResumeDecision {
        kind: LegacyKind::Target,
        id: facts.target_id.clone(),
        verdict: ResumeVerdict::BlockPendingReview,
        reason: ResumeReason::TargetHasNoGrant,
        lift: LiftAction::GrantThenAcceptDispatch,
        recorded_target_id: Some(facts.target_id.clone()),
        explain: format!(
            "目标 {} 没有目的地授予：不得把环境 {} 当成 dest_identity。\
             负责人授予后再显式受理分发",
            facts.target_id, facts.environment
        ),
    })
}

pub fn resume_dispatch(facts: &LegacyDispatchFacts) -> ResumeDecision {
    if facts.outbound_recorded {
        return ResumeDecision {
            kind: LegacyKind::Dispatch,
            id: facts.dispatch_id.clone(),
            verdict: ResumeVerdict::ReconcileFirst,
            reason: ResumeReason::AlreadyOutbound,
            lift: LiftAction::ReconcileThenNewDispatch,
            recorded_target_id: Some(facts.target_id.clone()),
            explain: format!(
                "分发 {} 已有出站记录：保留历史并先对账，不得改写目标",
                facts.dispatch_id
            ),
        };
    }
    if !facts.target_exists {
        return ResumeDecision {
            kind: LegacyKind::Dispatch,
            id: facts.dispatch_id.clone(),
            verdict: ResumeVerdict::BlockPendingReview,
            reason: ResumeReason::DispatchTargetGone,
            lift: LiftAction::ReacceptWithExplicitTarget,
            recorded_target_id: Some(facts.target_id.clone()),
            explain: format!(
                "分发 {} 绑定的目标 {} 已不在。不得改成另一个目标后继续",
                facts.dispatch_id, facts.target_id
            ),
        };
    }
    ResumeDecision {
        kind: LegacyKind::Dispatch,
        id: facts.dispatch_id.clone(),
        verdict: ResumeVerdict::EligibleForRecheck,
        reason: ResumeReason::UniquelyRecoverable,
        lift: LiftAction::RecheckAtOutbound,
        recorded_target_id: Some(facts.target_id.clone()),
        explain: format!(
            "分发 {} 能唯一恢复目标 {}，允许进入出站前重验",
            facts.dispatch_id, facts.target_id
        ),
    }
}

pub fn approval_id(
    company_id: &str,
    grant_id: &str,
    approver_id: &str,
    decided_at_ms: i64,
) -> String {
    let ts = decided_at_ms.to_string();
    let parts = [
        "dispatch-approval-v1",
        company_id,
        grant_id,
        approver_id,
        &ts,
    ];
    format!(
        "dap-{}",
        crate::canonical_json::length_prefixed_digest(&parts)
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    fn command(channel: &str) -> NewDispatch {
        NewDispatch {
            company_id: "company-default".into(),
            project_id: "project-1".into(),
            tracking_id: "dt-1".into(),
            target_id: "t-1".into(),
            artifact_revision: "art-rev-1".into(),
            verdict: "covered".into(),
            verdict_evidence_revision: "o-1".into(),
            channel: channel.into(),
            dest_environment: "prod".into(),
            dest_identity: "cluster-a".into(),
            actor_id: "alice".into(),
        }
    }

    #[test]
    fn only_deploy_is_a_declared_channel() {
        assert_eq!(
            DispatchChannel::parse("deploy"),
            Some(DispatchChannel::Deploy)
        );
        assert_eq!(DispatchChannel::parse("upload"), None);
        assert_eq!(DispatchChannel::parse("file"), None);
        assert_eq!(DispatchChannel::parse(""), None);
        assert_eq!(
            command("upload").validate(),
            Err(DispatchError::UndeclaredChannel("upload".into()))
        );
        assert!(command("deploy").validate().is_ok());
    }

    #[test]
    fn dispatch_id_ignores_the_actor_and_stays_stable() {
        let mut first = command("deploy");
        let id = dispatch_id(&first);
        first.actor_id = "bob".into();
        assert_eq!(dispatch_id(&first), id, "操作者不是绑定对象");
        first.dest_identity = "cluster-b".into();
        assert_ne!(dispatch_id(&first), id, "目的地变了就是另一条分发");
    }

    #[test]
    fn target_grant_id_ignores_who_granted() {
        let grant = NewTargetGrant {
            company_id: "company-default".into(),
            project_id: "project-1".into(),
            tracking_id: "dt-1".into(),
            target_id: "t-1".into(),
            channel: "deploy".into(),
            dest_environment: "prod".into(),
            dest_identity: "cluster-a".into(),
            granted_by: "alice".into(),
        };
        let id = target_grant_id(&grant);
        let mut other = grant.clone();
        other.granted_by = "bob".into();
        assert_eq!(target_grant_id(&other), id, "授予人不是授予对象");
    }

    fn send_facts(bound: Option<&str>, exists: bool, count: u64) -> LegacySendFacts {
        LegacySendFacts {
            send_intent_id: "si-legacy".into(),
            tracking_id: "dt-1".into(),
            status: "prepared".into(),
            bound_target_id: bound.map(str::to_string),
            bound_target_exists: exists,
            tracking_target_count: count,
            outbound_recorded: false,
        }
    }

    #[test]
    fn a_tracking_only_intent_is_blocked_even_when_the_item_has_one_target() {
        let decision = resume_send_intent(&send_facts(None, false, 1));
        assert_eq!(decision.verdict, ResumeVerdict::BlockPendingReview);
        assert_eq!(decision.reason, ResumeReason::TrackingOnly);
        assert_eq!(decision.lift, LiftAction::ReacceptWithExplicitTarget);
        assert_eq!(decision.recovered_target_id(), None, "一个目标也不得选用");
        assert!(decision.explain.contains("1 个目标也不得选用"));
    }

    #[test]
    fn two_targets_on_the_tracking_item_are_not_a_choice_list() {
        let decision = resume_send_intent(&send_facts(None, false, 2));
        assert_eq!(decision.reason, ResumeReason::TrackingOnly);
        assert_eq!(decision.recovered_target_id(), None);
    }

    #[test]
    fn a_gone_bound_target_is_not_replaced_with_a_sibling() {
        let decision = resume_send_intent(&send_facts(Some("t-gone"), false, 2));
        assert_eq!(decision.reason, ResumeReason::BoundTargetGone);
        assert_eq!(decision.recorded_target_id.as_deref(), Some("t-gone"));
        assert_eq!(decision.recovered_target_id(), None, "不得改绑");
        assert_eq!(decision.lift, LiftAction::ReacceptWithExplicitTarget);
    }

    #[test]
    fn a_uniquely_bound_send_intent_is_not_a_dispatch() {
        let decision = resume_send_intent(&send_facts(Some("t-1"), true, 1));
        assert_eq!(decision.reason, ResumeReason::SendIsNotDispatch);
        assert_eq!(decision.verdict, ResumeVerdict::BlockPendingReview);
        assert_eq!(decision.lift, LiftAction::GrantThenAcceptDispatch);
        assert_eq!(decision.recovered_target_id(), None);
    }

    #[test]
    fn an_outbound_or_unknown_send_intent_is_reconciled_first() {
        let mut facts = send_facts(Some("t-1"), true, 1);
        facts.outbound_recorded = true;
        let outbound = resume_send_intent(&facts);
        assert_eq!(outbound.verdict, ResumeVerdict::ReconcileFirst);
        assert_eq!(outbound.lift, LiftAction::ReconcileThenNewDispatch);
        assert_eq!(outbound.recovered_target_id(), None);

        facts.outbound_recorded = false;
        facts.status = "reconciling".into();
        let unknown = resume_send_intent(&facts);
        assert_eq!(unknown.reason, ResumeReason::AlreadyOutbound);
    }

    #[test]
    fn an_old_target_without_a_grant_does_not_borrow_its_environment() {
        let blocked = resume_target(&LegacyTargetFacts {
            target_id: "t-1".into(),
            tracking_id: "dt-1".into(),
            environment: "prod".into(),
            has_active_grant: false,
        })
        .expect("没有授予就必须进清单");
        assert_eq!(blocked.reason, ResumeReason::TargetHasNoGrant);
        assert_eq!(blocked.lift, LiftAction::GrantThenAcceptDispatch);
        assert_eq!(blocked.recovered_target_id(), None);
        assert!(blocked.explain.contains("prod"));

        assert_eq!(
            resume_target(&LegacyTargetFacts {
                target_id: "t-1".into(),
                tracking_id: "dt-1".into(),
                environment: "prod".into(),
                has_active_grant: true,
            }),
            None,
            "已授予的目标不是被阻断的旧行"
        );
    }

    #[test]
    fn a_dispatch_with_a_live_target_is_eligible_and_a_missing_one_is_not_replaced() {
        let ok = resume_dispatch(&LegacyDispatchFacts {
            dispatch_id: "disp-1".into(),
            target_id: "t-1".into(),
            target_exists: true,
            outbound_recorded: false,
        });
        assert_eq!(ok.verdict, ResumeVerdict::EligibleForRecheck);
        assert_eq!(ok.recovered_target_id(), Some("t-1"));
        assert_eq!(ok.lift, LiftAction::RecheckAtOutbound);

        let gone = resume_dispatch(&LegacyDispatchFacts {
            dispatch_id: "disp-1".into(),
            target_id: "t-1".into(),
            target_exists: false,
            outbound_recorded: false,
        });
        assert_eq!(gone.reason, ResumeReason::DispatchTargetGone);
        assert_eq!(gone.recovered_target_id(), None);
    }

    #[test]
    fn version_view_render_lists_gaps_without_claiming_coverage() {
        let view = TargetVersionView {
            company_id: "company-default".into(),
            project_id: "project-1".into(),
            tracking_id: "dt-1".into(),
            target_id: "t-1".into(),
            customer_id: "acme".into(),
            environment: "prod".into(),
            accepted: VersionEvidence::found(
                VersionLeg::Accepted,
                vec![VersionRecord {
                    revision: "art-rev-1".into(),
                    id: "acc-1".into(),
                    detail: "decision=accepted".into(),
                }],
                None,
            ),
            dispatched: VersionEvidence::absent(VersionLeg::Dispatched, "没有分发意图"),
            effective: VersionEvidence::found(
                VersionLeg::Effective,
                vec![VersionRecord {
                    revision: "rev-1".into(),
                    id: "o-1".into(),
                    detail: "kind=deployment".into(),
                }],
                None,
            ),
        };
        let text = view.render();
        assert!(text.contains("验收过哪版"));
        assert!(text.contains("缺口：分发过哪版"));
        assert!(!text.contains("已覆盖"));
        let json = view.to_json();
        assert_eq!(json["accepted"]["availability"], "found");
        assert_eq!(json["dispatched"]["availability"], "absent");
        assert_eq!(json["effective"]["versions"][0]["revision"], "rev-1");
    }
}
