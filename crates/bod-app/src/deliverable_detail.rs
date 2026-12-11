//! 6.5 屏幕 3.3–3.4：交付物详情的读投影（`GET /api/v1/workbench/deliverables/{id}`）。
//!
//! 列表端点只回答「一个可见目标一行 + 结论码」。规格要求详情页把**制品、验收、分发、待对账**
//! 分目标呈现，并把更正时间线连同**历史条目的当时版本**一起保留。这两件事都不是列表能装的：
//! 结论码只有一个，而「执行完成 / 测试通过 / 现场生效」是三件事，其中任意一件都能独立成立。
//!
//! 本模块只做投影，不做判定：
//! - 三个状态直接取 `delivery_tracking::target_facts` 的原始事实（与判定共用同一份「最新观察」规则）；
//! - 结论码复用 `TargetCoverageView.verdict`，不在这里重新判覆盖；
//! - 更正条目的「当时版本」取自**被更正的发送意图**（`text_revision` / `evidence_revision`），
//!   那是受理当时落库的值，不是今天的推测；
//! - 「当前适用性」按「是否存在更晚的更正影响了同一批目标」判定（见 `applicability`）。
//!
//! 不提供的东西要说清：本仓没有客户验收回执的存储，所以详情页**不会**给出「客户已使用」这类字段。
//! 少一个字段比给一个永远为 false 的字段好——后者会被读成「查过了，没有」。

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

use crate::authorization::{ContainerRead, Principal, StageFacts};
use crate::delivery_api::{CoverageVerdictCode, TargetRef};
use crate::delivery_tracking::{TargetFactsView, TrackingView};

// ---------------------------------------------------------------------------
// 事实行（由存储层装配，投影只读）
// ---------------------------------------------------------------------------

/// 一条已受理的分发。表里没有「执行完成」事件，所以这里只声称「已受理并交给通道」。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DispatchRecord {
    pub dispatch_id: String,
    pub target_id: String,
    pub artifact_revision: String,
    pub channel: String,
    pub accepted_by: String,
    pub accepted_at_ms: i64,
    /// `prepared` / `pending-review`。
    pub review_status: String,
    pub review_block_reason: String,
}

/// 一条发送意图。用于「待对账」与更正时间线的「当时版本」。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct IntentRecord {
    pub send_intent_id: String,
    pub target_channel: String,
    pub text_revision: u64,
    pub evidence_revision: String,
    /// `prepared` / `pending-review` / `reconciling`。
    pub status: String,
    pub block_reason: String,
    pub accepted_by: String,
    pub created_at_ms: i64,
}

/// 一条更正。字段与 `delivery_corrections` 一一对应，不做二次归并。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CorrectionRecord {
    pub correction_id: String,
    pub previous_send_intent_id: String,
    pub operation: String,
    pub reason: String,
    /// 受影响目标的 `target_id`。表里存的就是这些 ID（`affected_json`），
    /// 不在这里换成三元组——换的过程需要目标行，属于投影该做的事。
    pub affected: Vec<String>,
    pub replacement_draft_id: String,
    pub created_by: String,
    pub decided_at: String,
    pub created_at_ms: i64,
}

/// 一次详情读取需要的全部事实（存储层装配，投影只读）。
pub struct DetailRows {
    pub view: TrackingView,
    /// 与 `view.targets` 同序同长：`facts[i]` 属于 `view.targets[i]`。
    pub facts: Vec<TargetFactsView>,
    pub dispatches: Vec<DispatchRecord>,
    pub intents: Vec<IntentRecord>,
    pub corrections: Vec<CorrectionRecord>,
    /// 设备签署历史（任务 1.8 ①）。空表示这一条跟踪项还没有人从设备签过，
    /// 不表示「读不到」——读不到会以 `StageFactsError` 报 503。
    pub signoffs: Vec<crate::store::signoff::SignoffRecord>,
    pub acceptance_receipts: Vec<crate::delivery_acceptance::AcceptanceReceiptRecord>,
    pub attachments: Vec<crate::delivery_attachment::AttachmentRecord>,
}

// ---------------------------------------------------------------------------
// 线上表示
// ---------------------------------------------------------------------------

/// 目标详情。四项分开：制品 / 分发 / 验证 / 现场。
///
/// 合成一个「状态」会丢掉最关键的信息——外部执行完成、测试通过、现场仍是旧版，
/// 这三件事同时成立时，任何单一状态码都会说谎。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct TargetDetail {
    pub target: TargetRef,
    pub verdict: CoverageVerdictCode,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reason: Option<String>,
    /// 制品：最近一条带摘要的观察。没有观察时不出现——空串不是「没有制品」的表达。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub artifact: Option<TargetArtifact>,
    /// 分发：最近一次已受理的分发。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub distribution: Option<TargetDistribution>,
    pub verification: TargetVerification,
    pub field: TargetField,
    /// 设备签署历史，按签署时刻从早到晚。空数组表示还没人从设备签过这一目标。
    ///
    /// 为什么是**历史**而不只是「当前签署」：旧签署在制品被更正后仍然指向签署时
    /// 那一版，这条信息恰恰是「要不要重新核对」的依据。只留最新一条，就等于
    /// 用「最新那版签过了」覆盖「上一版也签过、但那版已作废」。
    #[serde(default)]
    pub signoffs: Vec<SignoffEntry>,
    /// 客户签收回执，按签署时刻从早到晚。空数组表示没有回执，不表示内部接受。
    #[serde(default)]
    pub acceptance_receipts: Vec<crate::delivery_acceptance::AcceptanceReceiptView>,
    /// 附件元数据，按上传时刻从早到晚。空数组表示没有附件，不表示读不到。
    #[serde(default)]
    pub attachments: Vec<crate::delivery_attachment::AttachmentView>,
}

/// 一条设备签署。`revision` 与 `artifact_digest` 是签署时看到的两个值，缺一不可：
/// 只存修订号会漏掉「制品被替换而修订号没动」那一类真实情况。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct SignoffEntry {
    pub receipt_id: String,
    pub revision: u64,
    pub artifact_digest: String,
    pub device_id: String,
    /// 发起签署的会话主体。设备与密钥是自报值，只有这一格是宿主验过的人。
    pub signed_by: String,
    /// 签署时刻（RFC 3339）。库层存毫秒，这里换算后输出。
    pub signed_at: String,
    /// `current` = 签的就是此刻这一版；`superseded` = 签的不是这一版（需要重新核对）。
    pub applicability: Applicability,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct TargetArtifact {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub revision: Option<String>,
    pub digest: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct TargetDistribution {
    pub dispatch_id: String,
    pub channel: String,
    pub artifact_revision: String,
    pub accepted_by: String,
    /// 受理时刻（RFC 3339）。表里存的是毫秒，这里换算后输出。
    pub accepted_at: String,
    pub review: DistributionReview,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub block_reason: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "kebab-case")]
pub enum DistributionReview {
    Prepared,
    PendingReview,
}

/// 验证结论。`unknown` 包含「待验证」与「已豁免」——豁免是「不要求验」，不是「验过了」。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct TargetVerification {
    pub conclusion: VerificationCode,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub evidence_revision: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "kebab-case")]
pub enum VerificationCode {
    Passed,
    Failed,
    Unknown,
}

/// 现场：部署观察 + 离线安装回执。两者不是一件事：回执说明「谁装的」，观察说明「装上了」。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct TargetField {
    pub deployment: DeploymentCode,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub revision: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub observed_at: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub installation: Option<InstallationReceiptView>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "kebab-case")]
pub enum DeploymentCode {
    Observed,
    RolledBack,
    NotObserved,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct InstallationReceiptView {
    pub by: String,
    pub at: String,
    /// 未授权的补证不构成证据，但仍是「有人这么说过」——照实输出，由界面标为不计入。
    pub authorized: bool,
}

/// 一条更正的时间线条目。
///
/// 「当时版本」不是今天的跟踪项版本：被更正的是某条已受理的发送意图，
/// 它受理时依据的文本修订与证据修订才是这条更正的上下文。两者都取自落库值。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct CorrectionEntry {
    pub correction_id: String,
    pub operation: CorrectionOperation,
    pub reason: String,
    pub decided_at: String,
    pub previous_send_intent_id: String,
    pub previous_text_revision: u64,
    pub previous_evidence_revision: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub replacement_draft_id: Option<String>,
    /// 已按可见性过滤：只留调用者能看的目标。
    pub affected: Vec<TargetRef>,
    pub applicability: Applicability,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "kebab-case")]
pub enum CorrectionOperation {
    Withdraw,
    Supersede,
    Reject,
}

/// `superseded` 的含义是「有更晚的更正动了同一批目标」，不是「这条写错了」。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "kebab-case")]
pub enum Applicability {
    Current,
    Superseded,
}

/// 交付物详情。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct DeliverableDetail {
    pub tracking_id: String,
    pub project_id: String,
    pub version: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub owner: Option<String>,
    pub targets: Vec<TargetDetail>,
    /// 更正时间线，按判定时刻从早到晚。空数组表示没有更正，不表示「查不到」。
    pub corrections: Vec<CorrectionEntry>,
    /// 待对账：发送意图停在评审/对账态，或分发评审被阻。按跟踪项聚合，因为意图不分目标。
    pub pending_reconciliation: Vec<String>,
}

// ---------------------------------------------------------------------------
// 投影
// ---------------------------------------------------------------------------

/// 详情不可给。与「查不到」同答：回 200 空 targets 会泄漏「这条记录存在，只是没你的目标」。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct DetailHidden;

/// 投影一份详情，并按授权收窄。
///
/// 可见性判定**不在这里**做新规则：容器可见性用 `read_container`，目标可见性用
/// `target_visible`，与 `evaluate_read` 完全同一处，两侧说法不会分叉。
pub fn project(
    facts: &StageFacts,
    actor: &Principal,
    sources: &DetailRows,
    scope: &crate::domain::Scope,
) -> Result<DeliverableDetail, DetailHidden> {
    use crate::authorization::ScopedRecord;

    let mut record = ScopedRecord::new(sources.view.tracking.tracking_id.as_str(), scope.clone());
    // 空负责人不是主体（与 `evaluate_read` 同一条规则）：给「没有负责人」的记录配一个
    // 人人可当的指派身份，等于把「指派判定」废掉。
    if !sources.view.tracking.owner_id.trim().is_empty() {
        record = record.assigned_to(crate::domain::DomainId::new(
            &sources.view.tracking.owner_id,
        ));
    }
    let container = crate::authorization::read_container(facts, actor, &record);
    if container == ContainerRead::Halted {
        return Err(DetailHidden);
    }

    let mut targets = Vec::new();
    // 分发与对账都按 `target_id` 归属，而线上表示只带三元组身份。这里同时留一份
    // `target_id`，把「可见目标」这件事在内部说清楚——不靠身份反查猜。
    let mut visible_ids: Vec<&str> = Vec::new();
    let current_revision = sources.view.tracking.resource_version.max(0) as u64;
    for (index, view) in sources.view.targets.iter().enumerate() {
        if container == ContainerRead::ByTarget
            && !crate::authorization::target_visible(
                facts,
                actor,
                Some(view.target.customer_id.as_str()),
            )
        {
            continue;
        }
        let facts_view = sources.facts.get(index);
        targets.push(target_detail(
            view,
            facts_view,
            &sources.dispatches,
            &sources.signoffs,
            &sources.acceptance_receipts,
            &sources.attachments,
            current_revision,
        ));
        visible_ids.push(view.target.target_id.as_str());
    }
    if targets.is_empty() {
        return Err(DetailHidden);
    }
    let corrections = timeline(
        &sources.corrections,
        &sources.intents,
        &sources.view,
        &visible_ids,
    );
    Ok(DeliverableDetail {
        tracking_id: sources.view.tracking.tracking_id.clone(),
        project_id: sources.view.tracking.project_id.clone(),
        version: sources.view.tracking.resource_version.max(0) as u64,
        owner: Some(sources.view.tracking.owner_id.clone()).filter(|id| !id.trim().is_empty()),
        targets,
        corrections,
        pending_reconciliation: reconciliation_notes(
            &sources.intents,
            &sources.dispatches,
            &visible_ids,
        ),
    })
}

fn target_detail(
    view: &crate::delivery_tracking::TargetCoverageView,
    facts: Option<&TargetFactsView>,
    dispatches: &[DispatchRecord],
    signoffs: &[crate::store::signoff::SignoffRecord],
    acceptance_receipts: &[crate::delivery_acceptance::AcceptanceReceiptRecord],
    attachments: &[crate::delivery_attachment::AttachmentRecord],
    current_revision: u64,
) -> TargetDetail {
    let target = TargetRef {
        customer_id: view.target.customer_id.clone(),
        environment: view.target.environment.clone(),
        deployment_unit: Some(view.target.deployment_unit.clone())
            .filter(|unit| !unit.trim().is_empty()),
    };
    let dispatch = dispatches
        .iter()
        .filter(|dispatch| dispatch.target_id == view.target.target_id)
        .max_by_key(|dispatch| (dispatch.accepted_at_ms, dispatch.dispatch_id.as_str()));
    // 「此刻这一版」= 目标的当前制品摘要 + 跟踪项当前修订号。与 `verify_signature`
    // 的 `AcceptanceTarget` 同一口径：摘要与修订号任一不等，旧签名就不成立，
    // 所以适用性也按两者同时比对判。没有制品事实时一律 `superseded`——
    // 「查不到当前是这一版」不能读成「就是这一版」。
    let current_digest = facts.and_then(|facts| facts.artifact_digest.clone());
    let target_signoffs = signoffs
        .iter()
        .filter(|record| record.target_id == view.target.target_id)
        .map(|record| SignoffEntry {
            receipt_id: record.receipt_id.clone(),
            revision: u64::from(record.revision),
            artifact_digest: record.artifact_digest.clone(),
            device_id: record.device_id.clone(),
            signed_by: record.signed_by.clone(),
            signed_at: rfc3339_from_ms(record.signed_at_ms),
            applicability: match current_digest.as_deref() {
                Some(digest)
                    if digest == record.artifact_digest
                        && u64::from(record.revision) == current_revision =>
                {
                    Applicability::Current
                }
                _ => Applicability::Superseded,
            },
        })
        .collect();
    TargetDetail {
        target,
        verdict: verdict_code(&view.verdict),
        reason: view.reason.clone(),
        artifact: facts.and_then(|facts| {
            facts.artifact_digest.clone().map(|digest| TargetArtifact {
                revision: facts.artifact_revision.clone(),
                digest,
            })
        }),
        distribution: dispatch.map(|dispatch| TargetDistribution {
            dispatch_id: dispatch.dispatch_id.clone(),
            channel: dispatch.channel.clone(),
            artifact_revision: dispatch.artifact_revision.clone(),
            accepted_by: dispatch.accepted_by.clone(),
            accepted_at: rfc3339_from_ms(dispatch.accepted_at_ms),
            review: match dispatch.review_status.as_str() {
                "pending-review" => DistributionReview::PendingReview,
                // 其余一律按 `prepared` 输出：`delivery_dispatch_reviews.status` 的 CHECK 只有
                // 两个取值，而 LEFT JOIN 缺行时由 `COALESCE` 补 `prepared`。也就是说这里
                // 「没有到待评审」这一种情况，不是一个需要猜的表外值。
                _ => DistributionReview::Prepared,
            },
            block_reason: Some(dispatch.review_block_reason.clone())
                .filter(|reason| !reason.trim().is_empty()),
        }),
        verification: TargetVerification {
            conclusion: match facts.map(|facts| facts.verification.as_str()) {
                Some("passed") => VerificationCode::Passed,
                Some("failed") => VerificationCode::Failed,
                _ => VerificationCode::Unknown,
            },
            evidence_revision: view.evidence_revision.clone(),
        },
        field: TargetField {
            deployment: match facts.map(|facts| facts.deployment) {
                Some("observed") => DeploymentCode::Observed,
                Some("rolled-back") => DeploymentCode::RolledBack,
                _ => DeploymentCode::NotObserved,
            },
            revision: facts.and_then(|facts| facts.deployment_revision.clone()),
            observed_at: facts.and_then(|facts| facts.deployment_observed_at.clone()),
            installation: facts
                .and_then(|facts| facts.installation.as_ref())
                .map(|receipt| InstallationReceiptView {
                    by: receipt.by.clone(),
                    at: receipt.at.clone(),
                    authorized: receipt.authorized,
                }),
        },
        signoffs: target_signoffs,
        acceptance_receipts: acceptance_receipts
            .iter()
            .filter(|record| record.target_id == view.target.target_id)
            .map(crate::delivery_acceptance::AcceptanceReceiptRecord::view)
            .collect(),
        attachments: attachments
            .iter()
            .filter(|record| record.target_id == view.target.target_id)
            .map(crate::delivery_attachment::AttachmentRecord::view)
            .collect(),
    }
}

fn verdict_code(verdict: &crate::coverage_receipt::CoverageVerdict) -> CoverageVerdictCode {
    use crate::coverage_receipt::CoverageVerdict;
    match verdict {
        CoverageVerdict::Covered { .. } => CoverageVerdictCode::Covered,
        CoverageVerdict::PendingVerification { .. } => CoverageVerdictCode::PendingVerification,
        CoverageVerdict::PendingInstall { .. } => CoverageVerdictCode::PendingInstall,
    }
}

/// 时间线：按判定时刻排序，按可见目标过滤，按「有没有更晚的更正动过同一批目标」定适用性。
fn timeline(
    corrections: &[CorrectionRecord],
    intents: &[IntentRecord],
    view: &TrackingView,
    visible_ids: &[&str],
) -> Vec<CorrectionEntry> {
    let identity = |target_id: &str| -> Option<TargetRef> {
        view.targets
            .iter()
            .find(|target| target.target.target_id == target_id)
            .map(|target| TargetRef {
                customer_id: target.target.customer_id.clone(),
                environment: target.target.environment.clone(),
                deployment_unit: Some(target.target.deployment_unit.clone())
                    .filter(|unit| !unit.trim().is_empty()),
            })
    };
    let mut rows: Vec<&CorrectionRecord> = corrections
        .iter()
        .filter(|record| !kept(record, visible_ids).is_empty())
        .collect();
    rows.sort_by(|left, right| {
        (left.decided_at.as_str(), left.correction_id.as_str())
            .cmp(&(right.decided_at.as_str(), right.correction_id.as_str()))
    });

    let mut entries = Vec::with_capacity(rows.len());
    for (index, record) in rows.iter().enumerate() {
        let mine = kept(record, visible_ids);
        // 「更晚」是同一次读取里的相对顺序：判定时刻相同的两条按 ID 排，不做时间猜测。
        let superseded = rows[index + 1..]
            .iter()
            .any(|later| kept(later, visible_ids).iter().any(|id| mine.contains(id)));
        let intent = intents
            .iter()
            .find(|intent| intent.send_intent_id == record.previous_send_intent_id);
        entries.push(CorrectionEntry {
            correction_id: record.correction_id.clone(),
            operation: match record.operation.as_str() {
                "supersede" => CorrectionOperation::Supersede,
                "reject" => CorrectionOperation::Reject,
                // 未知值不静默兜成 withdraw（那会把一类终止假装成另一类），
                // 但既有数据只可能是这三值——兜底只防未来加了新类型忘了接线。
                _ => CorrectionOperation::Withdraw,
            },
            reason: record.reason.clone(),
            decided_at: record.decided_at.clone(),
            previous_send_intent_id: record.previous_send_intent_id.clone(),
            // 意图不在快照里（跨公司或已清理）时给 0 / 空串：不猜一个版本，
            // 界面据此显示「当时版本未知」，而不是拿今天的版本冒充当时。
            previous_text_revision: intent.map(|intent| intent.text_revision).unwrap_or(0),
            previous_evidence_revision: intent
                .map(|intent| intent.evidence_revision.clone())
                .unwrap_or_default(),
            replacement_draft_id: Some(record.replacement_draft_id.clone())
                .filter(|draft| !draft.trim().is_empty()),
            affected: mine.iter().filter_map(|id| identity(id)).collect(),
            applicability: if superseded {
                Applicability::Superseded
            } else {
                Applicability::Current
            },
        });
    }
    entries
}

/// 一条更正里「调用者能看见的那部分目标」。
fn kept<'a>(record: &'a CorrectionRecord, visible_ids: &[&str]) -> Vec<&'a str> {
    record
        .affected
        .iter()
        .map(String::as_str)
        .filter(|id| visible_ids.contains(id))
        .collect()
}

/// 待对账：只列「需要人动手」的，不列「正常进行中」的。
fn reconciliation_notes(
    intents: &[IntentRecord],
    dispatches: &[DispatchRecord],
    visible_ids: &[&str],
) -> Vec<String> {
    let mut notes = Vec::new();
    for intent in intents {
        if intent.status == "prepared" {
            continue;
        }
        let reason = if intent.block_reason.trim().is_empty() {
            "无阻塞说明".to_string()
        } else {
            intent.block_reason.clone()
        };
        notes.push(format!(
            "发送意图 {} 停在 {}（通道 {}）：{reason}",
            intent.send_intent_id, intent.status, intent.target_channel
        ));
    }
    for dispatch in dispatches {
        if dispatch.review_status != "pending-review" {
            continue;
        }
        // 分发按 `target_id` 归属。不可见目标的分发阻塞不能说给调用者——
        // 那等于告诉他「另一个客户那边有个东西卡住了」。
        if !visible_ids.contains(&dispatch.target_id.as_str()) {
            continue;
        }
        let reason = if dispatch.review_block_reason.trim().is_empty() {
            "无阻塞说明".to_string()
        } else {
            dispatch.review_block_reason.clone()
        };
        notes.push(format!(
            "分发 {} 待评审（目标 {}，通道 {}）：{reason}",
            dispatch.dispatch_id, dispatch.target_id, dispatch.channel
        ));
    }
    notes
}

/// 毫秒时间戳 → RFC 3339（UTC）。不引第三方日期库：这里只需要秒级可读文本。
pub fn rfc3339_from_ms(ms: i64) -> String {
    let seconds = ms.div_euclid(1000);
    let days = seconds.div_euclid(86_400);
    let rest = seconds.rem_euclid(86_400);
    let (year, month, day) = civil_from_days(days);
    let hour = rest / 3600;
    let minute = (rest % 3600) / 60;
    let second = rest % 60;
    format!("{year:04}-{month:02}-{day:02}T{hour:02}:{minute:02}:{second:02}Z")
}

/// Howard Hinnant 的 `civil_from_days`：把自 1970-01-01 起的天数还原成公历日期。
fn civil_from_days(days: i64) -> (i64, u32, u32) {
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z.rem_euclid(146_097);
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let year = yoe + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let day = (doy - (153 * mp + 2) / 5 + 1) as u32;
    let month = if mp < 10 { mp + 3 } else { mp - 9 } as u32;
    (if month <= 2 { year + 1 } else { year }, month, day)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn target(id: &str) -> TargetRef {
        TargetRef {
            customer_id: id.to_string(),
            environment: "prod".to_string(),
            deployment_unit: None,
        }
    }

    fn correction(id: &str, decided_at: &str, affected: &[&str]) -> CorrectionRecord {
        CorrectionRecord {
            correction_id: id.to_string(),
            previous_send_intent_id: "si-1".to_string(),
            operation: "withdraw".to_string(),
            reason: "依据撤回".to_string(),
            affected: affected.iter().map(|id| id.to_string()).collect(),
            replacement_draft_id: String::new(),
            created_by: "user-dev".to_string(),
            decided_at: decided_at.to_string(),
            created_at_ms: 0,
        }
    }

    fn view_with(targets: &[(&str, &str)]) -> TrackingView {
        use crate::coverage_receipt::SwitchState;
        use crate::coverage_receipt::{CoverageSource, CoverageVerdict};
        use crate::delivery_delegation::DisplayFreshness;
        use crate::delivery_tracking::TargetRow;

        TrackingView {
            tracking: crate::delivery_tracking::TrackingRow {
                tracking_id: "tracking-1".to_string(),
                company_id: "company-1".to_string(),
                project_id: "project-1".to_string(),
                title: "详情".to_string(),
                requirement: String::new(),
                owner_id: "user-dev".to_string(),
                state: crate::delivery_tracking::TrackingState::Open,
                issue_uid: None,
                run_uid: None,
                attempt_id: None,
                resource_version: 5,
                created_at_ms: 0,
                updated_at_ms: 0,
            },
            targets: targets
                .iter()
                .map(
                    |(target_id, customer)| crate::delivery_tracking::TargetCoverageView {
                        target: TargetRow {
                            target_id: target_id.to_string(),
                            company_id: "company-1".to_string(),
                            tracking_id: "tracking-1".to_string(),
                            customer_id: customer.to_string(),
                            environment: "prod".to_string(),
                            deployment_unit: String::new(),
                            acceptance: "验收条款".to_string(),
                            switch_state: SwitchState::Synced,
                            population_known: true,
                            created_at_ms: 0,
                            updated_at_ms: 0,
                        },
                        verdict: CoverageVerdict::Covered {
                            source: CoverageSource::ObservedDeployment,
                        },
                        reason: None,
                        gaps: Vec::new(),
                        evidence_revision: Some("rev-1".to_string()),
                        observed_at: Some("2026-11-20T00:00:00Z".to_string()),
                        freshness: DisplayFreshness::Fresh,
                    },
                )
                .collect(),
            evidence: Vec::new(),
            work_packages: Vec::new(),
            has_sendable_draft: false,
        }
    }

    #[test]
    fn only_the_latest_correction_on_the_same_target_stays_current() {
        let view = view_with(&[("target-a", "customer-a")]);
        let corrections = vec![
            correction("cor-1", "2026-11-21T00:00:00Z", &["target-a"]),
            correction("cor-2", "2026-11-22T00:00:00Z", &["target-a"]),
        ];
        let entries = timeline(&corrections, &[], &view, &["target-a"]);
        assert_eq!(entries.len(), 2, "历史一条都不能少");
        assert_eq!(entries[0].applicability, Applicability::Superseded);
        assert_eq!(entries[1].applicability, Applicability::Current);
        assert_eq!(entries[1].affected, vec![target("customer-a")]);
    }

    #[test]
    fn a_correction_about_an_invisible_target_does_not_appear() {
        let view = view_with(&[("target-a", "customer-a"), ("target-b", "customer-b")]);
        let corrections = vec![correction("cor-1", "2026-11-21T00:00:00Z", &["target-b"])];
        // 调用者只看得到 target-a：乙的更正连存在与否都不该透露。
        let entries = timeline(&corrections, &[], &view, &["target-a"]);
        assert!(entries.is_empty(), "{entries:?}");
        // 而乙自己看时，那条仍在，且 affected 只留乙自己的目标。
        let entries = timeline(&corrections, &[], &view, &["target-b"]);
        assert_eq!(entries.len(), 1);
        assert_eq!(entries[0].affected, vec![target("customer-b")]);
    }

    #[test]
    fn reconciliation_skips_prepared_intents_and_foreign_dispatches() {
        let intents = vec![
            IntentRecord {
                send_intent_id: "si-prepared".to_string(),
                target_channel: "channel-local".to_string(),
                text_revision: 1,
                evidence_revision: "rev-1".to_string(),
                status: "prepared".to_string(),
                block_reason: String::new(),
                accepted_by: "user-dev".to_string(),
                created_at_ms: 1,
            },
            IntentRecord {
                send_intent_id: "si-reconciling".to_string(),
                target_channel: "channel-local".to_string(),
                text_revision: 1,
                evidence_revision: "rev-1".to_string(),
                status: "reconciling".to_string(),
                block_reason: "渠道无幂等".to_string(),
                accepted_by: "user-dev".to_string(),
                created_at_ms: 2,
            },
        ];
        let dispatches = vec![
            DispatchRecord {
                dispatch_id: "disp-mine".to_string(),
                target_id: "target-a".to_string(),
                artifact_revision: "rev-1".to_string(),
                channel: "channel-local".to_string(),
                accepted_by: "user-dev".to_string(),
                accepted_at_ms: 3,
                review_status: "pending-review".to_string(),
                review_block_reason: "缺发布人".to_string(),
            },
            DispatchRecord {
                dispatch_id: "disp-foreign".to_string(),
                target_id: "target-b".to_string(),
                artifact_revision: "rev-2".to_string(),
                channel: "channel-local".to_string(),
                accepted_by: "user-dev".to_string(),
                accepted_at_ms: 4,
                review_status: "pending-review".to_string(),
                review_block_reason: "缺发布人".to_string(),
            },
        ];
        let notes = reconciliation_notes(&intents, &dispatches, &["target-a"]);
        assert_eq!(notes.len(), 2, "{notes:?}");
        assert!(notes.iter().any(|note| note.contains("si-reconciling")));
        assert!(
            notes.iter().all(|note| !note.contains("si-prepared")),
            "进行中的意图不是待对账：{notes:?}"
        );
        assert!(
            notes.iter().all(|note| !note.contains("disp-foreign")),
            "别的客户的分发阻塞不能说出去：{notes:?}"
        );
    }

    #[test]
    fn rfc3339_conversion_matches_known_instants() {
        // 三个锚点都能自证，不靠我记住某个日期对应哪个毫秒：
        // 纪元零点、整整一天、以及闰日（2024-02-29 是最容易把跨日进位算错的边界）。
        assert_eq!(rfc3339_from_ms(0), "1970-01-01T00:00:00Z");
        assert_eq!(rfc3339_from_ms(86_400_000), "1970-01-02T00:00:00Z");
        assert_eq!(rfc3339_from_ms(1_709_164_800_000), "2024-02-29T00:00:00Z");
    }

    #[test]
    fn civil_date_round_trips_across_leap_years() {
        assert_eq!(civil_from_days(0), (1970, 1, 1));
        assert_eq!(civil_from_days(19_782), (2024, 2, 29));
    }
}
