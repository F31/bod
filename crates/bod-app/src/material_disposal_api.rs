//! 材料处置的 HTTP 面（V1.6.1 切片 1 / 1.4 + 1.5）。
//!
//! 领域判定在 [`crate::material_disposal`]，装配与写入在
//! [`crate::store::material_disposal`]，本模块只做四件事：把 JSON 解析成命令、
//! 判主体与范围、把领域结果映射成 DTO、把稳定错误码带出去。不在这里重判
//! 删除门禁——那在事务内重算（库层约定 1），预览与执行之间可能有人新挂引用。
//!
//! 三个动作共用一个执行端点而不是三个：`action` 是请求体里的稳定标识，
//! 三件事都写同一张台账，拆成三条路径只会在路由层造出第三套校验。
//!
//! 读端点对客户协作者按绑定客户裁剪（预览装配阶段已完成）；写端点只认
//! 内部项目成员，恢复额外要求发布操作人——恢复决定全局读权能不能开，
//! 与「移除这一条引用」不是一个量级。

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

use crate::authorization::{RecordRejection, StageFacts, StageRequirement, requirement_met};
use crate::delivery_api::{DeliveryActor, TrackingRead, TrackingWrite, write_failed};
use crate::domain::DomainId;
use crate::host_handshake::HostServer;
use crate::http_router::{EndpointRequest, Reply, RouteError};
use crate::material_disposal::{
    DisposalAction, DisposalPreview, ImpactArea, ImpactClearance, Receipt, ReceiptItem,
    ReceiptState,
};
use crate::store::material_disposal::{
    DisposalCommand, DisposalOutcome, RecoveryCommand, RecoveryOutcome, RecoveryRunRow,
};

/// 材料所在的公司内范围。授权判定只认这两列，不认调用方自报的目标。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MaterialScope {
    pub project_id: String,
    /// 生效引用涉及的客户，加上材料自身的归属客户。
    ///
    /// 共用材料（甲、乙各挂一个目标）的归属列为空，只按那一列判客户协作者
    /// 会把两个客户都挡在门外。可见范围必须按引用算，不是按材料的单列归属算。
    pub customer_ids: Vec<String>,
}

fn now_ms() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|duration| duration.as_millis() as i64)
        .unwrap_or(0)
}

fn reject(rejection: RecordRejection) -> RouteError {
    RouteError::new(rejection.http_status(), rejection.as_code())
}

fn read_ports<'a>(
    server: &'a HostServer,
    endpoint: &EndpointRequest,
) -> Result<(DeliveryActor, &'a dyn TrackingRead), RouteError> {
    let actor = match &endpoint.subject {
        Some(subject) => DeliveryActor {
            company_id: subject.company_id.clone(),
            principal: subject.principal.clone(),
        },
        None => server
            .delivery_actor()
            .cloned()
            .ok_or_else(|| reject(RecordRejection::ApiDenied))?,
    };
    let reader = server
        .tracking_read()
        .ok_or_else(|| reject(RecordRejection::ApiDenied))?;
    Ok((actor, reader))
}

fn write_ports<'a>(
    server: &'a HostServer,
    endpoint: &EndpointRequest,
) -> Result<(DeliveryActor, &'a dyn TrackingWrite, &'a dyn TrackingRead), RouteError> {
    let (actor, reader) = read_ports(server, endpoint)?;
    let writer = server
        .tracking_write()
        .ok_or_else(|| reject(RecordRejection::ApiDenied))?;
    Ok((actor, writer, reader))
}

fn parse_json<T: serde::de::DeserializeOwned>(endpoint: &EndpointRequest) -> Result<T, RouteError> {
    serde_json::from_str(&endpoint.request.body)
        .map_err(|_| RouteError::new(422, "BOD_INVALID_ARGUMENT"))
}

fn json_ok<T: Serialize>(value: &T) -> Result<Reply, RouteError> {
    let value = serde_json::to_value(value)
        .map_err(|_| RouteError::new(500, "BOD_MATERIAL_DISPOSAL_UNREADABLE"))?;
    Ok(Reply::ok(value))
}

/// 一次请求一份事实。撤权即拒：带着撤权修订的主体不能继续看处置面。
///
/// `customer_allowed` 只给读面用，写面另判 `internal`。看不见与不存在同答
/// （404），回 403 会泄漏「这份材料确实存在，只是没有你的份」。
fn authorize(
    actor: &DeliveryActor,
    reader: &dyn TrackingRead,
    material_id: &str,
) -> Result<(StageFacts, MaterialScope, bool), RouteError> {
    let facts = reader
        .stage_facts(&actor.company_id, &actor.principal)
        .map_err(|err| RouteError::new(err.http_status(), err.as_code()))?;
    if facts.revoked_at_revision.is_some() {
        return Err(reject(RecordRejection::ApiDenied));
    }
    let scope = reader
        .material_scope(&actor.company_id, material_id)
        .map_err(|err| RouteError::new(err.http_status(), err.as_code()))?
        .ok_or_else(|| reject(RecordRejection::NotFound))?;
    let project = DomainId::new(scope.project_id.as_str());
    let internal = requirement_met(
        &facts,
        &actor.principal,
        StageRequirement::Membership,
        Some(&project),
    );
    let customer_allowed = facts.customer_bindings.iter().any(|(principal, customer)| {
        *principal == actor.principal.id && scope.customer_ids.contains(customer)
    });
    if !internal && !customer_allowed {
        return Err(reject(RecordRejection::NotFound));
    }
    Ok((facts, scope, internal))
}

fn require_internal(internal: bool) -> Result<(), RouteError> {
    if internal {
        Ok(())
    } else {
        Err(reject(RecordRejection::ScopeDenied))
    }
}

// ---------------------------------------------------------------- DTO

/// 影响项结论。四态与领域同口径；`Uncontrolled` 不会被写成 `Cleared`。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct ImpactItemView {
    /// `other-targets` / `shared-access` / `cache` / `index` / `backups` /
    /// `exported-copies` / `retention`。
    pub area: String,
    pub label: String,
    /// `cleared` / `pending` / `uncontrolled` / `unknown`。
    pub clearance: String,
    pub clearance_label: String,
    /// 只有 `pending` 有到期时刻；其余为 `null`，不填 0 冒充「到期」。
    pub due_at_ms: Option<i64>,
    pub detail: String,
    /// 因权限裁剪隐去了具体名称，只保留「有这件事」。
    pub redacted: bool,
}

/// 处置预览。四项计数直接来自领域 `summary`，不在前端再算一遍。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct MaterialDisposalPreviewView {
    pub material_id: String,
    pub action: String,
    pub action_label: String,
    pub items: Vec<ImpactItemView>,
    pub blockers: Vec<String>,
    pub cleared: usize,
    pub pending: usize,
    pub uncontrolled: usize,
    pub unknown: usize,
    /// 最近一次恢复是否开放了对外读取。水位不可信时为 `false`。
    pub reads_open: bool,
    pub last_recovery: Option<RecoveryRunView>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct ReceiptItemView {
    pub area: String,
    pub label: String,
    /// `cleared` / `pending` / `scheduled` / `irreversible` / `unconfirmed`。
    pub state: String,
    pub state_label: String,
    pub due_at_ms: Option<i64>,
    pub detail: String,
    pub redacted: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct ReceiptView {
    pub action: String,
    /// `applied` / `refused`。
    pub outcome: String,
    pub outcome_label: String,
    pub items: Vec<ReceiptItemView>,
    pub observed_at_ms: i64,
    pub cleared: usize,
    pub pending: usize,
    pub scheduled: usize,
    pub irreversible: usize,
    pub unconfirmed: usize,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct RecoveryRunView {
    pub run_id: String,
    pub opened_at_ms: i64,
    pub backup_through_ms: i64,
    pub replayed_through_ms: i64,
    pub replayed_count: i64,
    pub watermark_known: bool,
    /// `open` / `restricted`。
    pub reads_state: String,
    pub actor_id: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct ExportedCopyRequest {
    pub destination: String,
    #[serde(default)]
    pub customer_id: String,
    /// RFC 3339；离开系统的时间。
    pub exported_at: String,
    /// 可选 RFC 3339；缺省表示没有登记保留期。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub retain_until: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct BackupRetentionRequest {
    /// RFC 3339；必须晚于现在。
    pub retain_until: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct BackupRetentionView {
    pub backup_id: String,
    pub retain_until_ms: i64,
    pub replayed: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct ExportedCopyView {
    pub copy_id: String,
    pub material_id: String,
    pub destination: String,
    pub customer_id: String,
    pub exported_at_ms: i64,
    pub retain_until_ms: Option<i64>,
    pub replayed: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct MaterialDisposalRequest {
    /// `remove-reference` / `revoke-access` / `delete-material`。
    pub action: String,
    /// 只有移除引用用；其余动作可给空串。
    pub target_id: String,
    /// 只有撤销访问用；其余动作可给空串。
    pub principal_id: String,
    /// 台账主键，由调用方生成。重放同一条不会写第二条台账。
    pub disposal_id: String,
    /// 人可读说明，进台账不进审计。
    pub reason: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct MaterialDisposalResponse {
    pub disposal_id: String,
    pub action: String,
    pub applied: bool,
    pub record_id: Option<String>,
    pub note: String,
    /// `true` 表示这一条此前已执行，本次只回读回执。
    pub replayed: bool,
    pub receipt: ReceiptView,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct MaterialRecoveryRequest {
    pub run_id: String,
    /// 备份水位（Unix ms）。为空或负数即「水位不可确认」，恢复后限制对外读取。
    pub backup_through_ms: Option<i64>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct MaterialRecoveryResponse {
    pub run_id: String,
    pub watermark_known: bool,
    pub replayed_count: usize,
    pub replayed_through_ms: i64,
    /// `false` 时三种读面对所有人关门，直到下一次水位可信的恢复。
    pub reads_open: bool,
    pub note: String,
}

// ---------------------------------------------------------------- 映射

fn impact_area_view(area: ImpactArea) -> (String, String) {
    (area.as_str().to_string(), area.label().to_string())
}

fn clearance_view(clearance: ImpactClearance) -> (String, String, Option<i64>) {
    let (state, label, due) = match clearance {
        ImpactClearance::Cleared => ("cleared", "已清理", None),
        ImpactClearance::PendingWindow { until_ms } => ("pending", "待到期", Some(until_ms)),
        ImpactClearance::Uncontrolled => ("uncontrolled", "无法控制", None),
        ImpactClearance::Unknown => ("unknown", "不明", None),
    };
    (state.to_string(), label.to_string(), due)
}

fn receipt_state_view(state: ReceiptState) -> (String, String, Option<i64>) {
    let due = state.due_at_ms();
    let label = state.label();
    (state.as_str().to_string(), label.to_string(), due)
}

fn preview_view(
    material_id: &str,
    preview: &DisposalPreview,
    reads_open: bool,
    last_recovery: Option<&RecoveryRunRow>,
) -> MaterialDisposalPreviewView {
    let summary = preview.summary();
    MaterialDisposalPreviewView {
        material_id: material_id.to_string(),
        action: preview.action.as_str().to_string(),
        action_label: preview.action.label().to_string(),
        items: preview
            .items
            .iter()
            .map(|item| {
                let (area, label) = impact_area_view(item.area);
                let (clearance, clearance_label, due_at_ms) = clearance_view(item.clearance);
                ImpactItemView {
                    area,
                    label,
                    clearance,
                    clearance_label,
                    due_at_ms,
                    detail: item.detail.clone(),
                    redacted: item.redacted,
                }
            })
            .collect(),
        blockers: preview.blockers.clone(),
        cleared: summary.cleared,
        pending: summary.pending,
        uncontrolled: summary.uncontrolled,
        unknown: summary.unknown,
        reads_open,
        last_recovery: last_recovery.map(recovery_run_view),
    }
}

fn receipt_item_view(item: &ReceiptItem) -> ReceiptItemView {
    let (area, label) = impact_area_view(item.area);
    let (state, state_label, due_at_ms) = receipt_state_view(item.state);
    ReceiptItemView {
        area,
        label,
        state,
        state_label,
        due_at_ms,
        detail: item.detail.clone(),
        redacted: item.redacted,
    }
}

fn receipt_view(receipt: &Receipt) -> ReceiptView {
    let summary = receipt.summary();
    ReceiptView {
        action: receipt.action.as_str().to_string(),
        outcome: receipt.outcome.as_str().to_string(),
        outcome_label: receipt.outcome.label().to_string(),
        items: receipt.items.iter().map(receipt_item_view).collect(),
        observed_at_ms: receipt.observed_at_ms,
        cleared: summary.cleared,
        pending: summary.pending,
        scheduled: summary.scheduled,
        irreversible: summary.irreversible,
        unconfirmed: summary.unconfirmed,
    }
}

fn recovery_run_view(run: &RecoveryRunRow) -> RecoveryRunView {
    RecoveryRunView {
        run_id: run.run_id.clone(),
        opened_at_ms: run.opened_at_ms,
        backup_through_ms: run.backup_through_ms,
        replayed_through_ms: run.replayed_through_ms,
        replayed_count: run.replayed_count,
        watermark_known: run.watermark_known,
        reads_state: run.reads_state.clone(),
        actor_id: run.actor_id.clone(),
    }
}

fn recovery_outcome_view(outcome: &RecoveryOutcome) -> MaterialRecoveryResponse {
    MaterialRecoveryResponse {
        run_id: outcome.run_id.clone(),
        watermark_known: outcome.watermark_known,
        replayed_count: outcome.replayed_count,
        replayed_through_ms: outcome.replayed_through_ms,
        reads_open: outcome.reads_open,
        note: outcome.note.clone(),
    }
}

fn validate_text(value: &str, field: &'static str) -> Result<String, RouteError> {
    let trimmed = value.trim();
    if trimmed.is_empty() {
        return Err(RouteError::new(422, "BOD_MATERIAL_DISPOSAL_MISSING_FIELD").with_reason(field));
    }
    Ok(trimmed.to_string())
}

// ---------------------------------------------------------------- handlers

/// `POST /api/v1/privacy/backups/{id}/retention`。
pub fn set_backup_retention(
    server: &HostServer,
    endpoint: EndpointRequest,
) -> Result<Reply, RouteError> {
    use crate::authorization::{Permission, RecordRejection, Scope as AuthScope};

    let (actor, writer, reader) = write_ports(server, &endpoint)?;
    let backup_id = endpoint
        .param("id")
        .ok_or_else(|| reject(RecordRejection::NotFound))?;
    let facts = reader
        .stage_facts(&actor.company_id, &actor.principal)
        .map_err(|_| RouteError::new(503, "BOD_FACTS_UNAVAILABLE"))?;
    let company_scope = AuthScope {
        company_id: crate::domain::DomainId::new(actor.company_id.as_str()),
        project_id: None,
        issue_id: None,
    };
    if !facts.has_active_grant_in_scope(
        &actor.principal.id,
        Permission::ManageScope,
        &company_scope,
    ) {
        return Err(reject(RecordRejection::ScopeDenied));
    }
    let body: BackupRetentionRequest = parse_json(&endpoint)?;
    let (_, retain_until_ms) = crate::delivery_observation::parse_observed_at(&body.retain_until)
        .map_err(|_| RouteError::new(422, "BOD_INVALID_ARGUMENT"))?;
    let now = now_ms();
    let command = crate::material_disposal::BackupRetentionCommand {
        company_id: actor.company_id.clone(),
        backup_id: backup_id.to_string(),
        retain_until_ms,
        actor_id: actor.principal.id.as_str().to_string(),
        correlation_id: format!("http-{now}"),
        decided_at: crate::conformance_report::utc_stamp(now),
    };
    match writer.set_backup_retention(&command, now) {
        Ok(view) => json_ok(&view),
        Err(crate::store::StoreError::Disposal(
            crate::store::material_disposal::DisposalError::RetentionAlreadyRegistered,
        )) => Err(RouteError::new(409, "BACKUP_RETENTION_ALREADY_REGISTERED")),
        Err(_) => Err(reject(RecordRejection::NotFound)),
    }
}

/// `POST /api/v1/privacy/materials/{id}/exported-copies`。
pub fn record_exported_copy(
    server: &HostServer,
    endpoint: EndpointRequest,
) -> Result<Reply, RouteError> {
    use crate::authorization::RecordRejection;

    let (actor, writer, reader) = write_ports(server, &endpoint)?;
    let material_id = endpoint
        .param("id")
        .ok_or_else(|| reject(RecordRejection::NotFound))?;
    let scope = reader
        .material_scope(&actor.company_id, material_id)
        .map_err(|err| RouteError::new(err.http_status(), "BOD_FACTS_UNAVAILABLE"))?
        .ok_or_else(|| reject(RecordRejection::NotFound))?;
    let facts = reader
        .stage_facts(&actor.company_id, &actor.principal)
        .map_err(|_| RouteError::new(503, "BOD_FACTS_UNAVAILABLE"))?;
    if !facts
        .members
        .iter()
        .any(|(project, member)| project == &scope.project_id && member == &actor.principal.id)
    {
        return Err(reject(RecordRejection::ScopeDenied));
    }
    let body: ExportedCopyRequest = parse_json(&endpoint)?;
    let (_, exported_at_ms) = crate::delivery_observation::parse_observed_at(&body.exported_at)
        .map_err(|_| RouteError::new(422, "BOD_INVALID_ARGUMENT"))?;
    let retain_until_ms = match body.retain_until.as_deref() {
        Some(raw) if !raw.trim().is_empty() => Some(
            crate::delivery_observation::parse_observed_at(raw)
                .map_err(|_| RouteError::new(422, "BOD_INVALID_ARGUMENT"))?
                .1,
        ),
        _ => None,
    };
    let now = now_ms();
    let command = crate::material_disposal::ExportedCopyCommand {
        company_id: actor.company_id.clone(),
        material_id: material_id.to_string(),
        destination: body.destination,
        customer_id: body.customer_id,
        exported_at_ms,
        retain_until_ms,
        actor_id: actor.principal.id.as_str().to_string(),
        correlation_id: format!("http-{now}"),
        decided_at: crate::conformance_report::utc_stamp(now),
    };
    match writer.record_exported_copy(&command, now) {
        Ok(view) => json_ok(&view),
        Err(crate::store::StoreError::Disposal(
            crate::store::material_disposal::DisposalError::MaterialNotFound,
        )) => Err(reject(RecordRejection::NotFound)),
        Err(_) => Err(RouteError::new(500, "BOD_MATERIAL_COPY_UNWRITABLE")),
    }
}

/// `GET /api/v1/privacy/materials/{id}/disposal-preview`。
///
/// 只读：装配预览、查最近恢复批，不写台账、不开读闸门。查看预览不等于确认处置。
pub fn preview_disposal(
    server: &HostServer,
    endpoint: EndpointRequest,
) -> Result<Reply, RouteError> {
    let (actor_owned, reader) = read_ports(server, &endpoint)?;
    let actor = &actor_owned;
    let material_id = endpoint
        .param("id")
        .ok_or_else(|| reject(RecordRejection::NotFound))?;
    let (_facts, _scope, _internal) = authorize(actor, reader, material_id)?;

    let action_raw = endpoint
        .request
        .query_param("action")
        .ok_or_else(|| RouteError::new(422, "BOD_INVALID_ARGUMENT"))?;
    let action = DisposalAction::parse(action_raw)
        .ok_or_else(|| RouteError::new(422, "BOD_INVALID_ARGUMENT"))?;
    let target_id = endpoint
        .request
        .query_param("target_id")
        .ok_or_else(|| RouteError::new(422, "BOD_INVALID_ARGUMENT"))?;
    if target_id.is_empty() {
        return Err(RouteError::new(422, "BOD_INVALID_ARGUMENT"));
    }

    let preview = reader
        .material_disposal_preview(
            &actor.company_id,
            material_id,
            action,
            actor.principal.id.as_str(),
            target_id,
            now_ms(),
        )
        .map_err(|err| RouteError::new(err.http_status(), err.as_code()))?
        .ok_or_else(|| reject(RecordRejection::NotFound))?;
    let (reads_open, last_recovery) = reader
        .material_recovery_state(&actor.company_id)
        .map_err(|err| RouteError::new(err.http_status(), err.as_code()))?;
    json_ok(&preview_view(
        material_id,
        &preview,
        reads_open,
        last_recovery.as_ref(),
    ))
}

/// `POST /api/v1/privacy/materials/{id}/disposals`。
///
/// 同一 `disposal_id` 重放只回读回执；action 与既有台账不符时 409，不覆盖历史。
pub fn execute_disposal(
    server: &HostServer,
    endpoint: EndpointRequest,
) -> Result<Reply, RouteError> {
    let (actor_owned, writer, reader) = write_ports(server, &endpoint)?;
    let actor = &actor_owned;
    let material_id = endpoint
        .param("id")
        .ok_or_else(|| reject(RecordRejection::NotFound))?
        .to_string();
    let (_facts, _scope, internal) = authorize(actor, reader, &material_id)?;
    require_internal(internal)?;

    let body: MaterialDisposalRequest = parse_json(&endpoint)?;
    let action = DisposalAction::parse(&body.action)
        .ok_or_else(|| RouteError::new(422, "BOD_INVALID_ARGUMENT"))?;
    let disposal_id = validate_text(&body.disposal_id, "disposal_id")?;
    let reason = validate_text(&body.reason, "reason")?;

    // 重放先判：没有哪一次处置该被第二次执行。先查再写，而不是写完再查。
    let existing = reader
        .material_disposal_receipt(&actor.company_id, &disposal_id)
        .map_err(|err| RouteError::new(err.http_status(), err.as_code()))?;
    if let Some(receipt) = existing {
        if receipt.action != action {
            return Err(RouteError::new(409, "MATERIAL_DISPOSAL_ID_CONFLICT"));
        }
        return json_ok(&MaterialDisposalResponse {
            disposal_id,
            action: action.as_str().to_string(),
            applied: false,
            record_id: None,
            note: "同一处置已登记，本次只回读回执".to_string(),
            replayed: true,
            receipt: receipt_view(&receipt),
        });
    }

    let decided_at = format!("{}", now_ms());
    let command = DisposalCommand {
        disposal_id: &disposal_id,
        company_id: &actor.company_id,
        material_id: &material_id,
        target_id: &body.target_id,
        principal_id: &body.principal_id,
        actor_id: actor.principal.id.as_str(),
        correlation_id: &disposal_id,
        decided_at: &decided_at,
        reason: &reason,
    };
    let outcome: DisposalOutcome = writer
        .dispose_material(action, &command, now_ms())
        .map_err(write_failed)?;
    let receipt = reader
        .material_disposal_receipt(&actor.company_id, &disposal_id)
        .map_err(|err| RouteError::new(err.http_status(), err.as_code()))?
        .ok_or(RouteError::new(500, "BOD_MATERIAL_DISPOSAL_UNREADABLE"))?;
    json_ok(&MaterialDisposalResponse {
        disposal_id,
        action: action.as_str().to_string(),
        applied: outcome.applied,
        record_id: outcome.record_id,
        note: outcome.note,
        replayed: false,
        receipt: receipt_view(&receipt),
    })
}

/// `GET /api/v1/privacy/materials/{id}/disposals/{disposal_id}/receipt`。
pub fn read_receipt(server: &HostServer, endpoint: EndpointRequest) -> Result<Reply, RouteError> {
    let (actor_owned, reader) = read_ports(server, &endpoint)?;
    let actor = &actor_owned;
    let material_id = endpoint
        .param("id")
        .ok_or_else(|| reject(RecordRejection::NotFound))?;
    let disposal_id = endpoint
        .param("disposal_id")
        .ok_or_else(|| reject(RecordRejection::NotFound))?;
    authorize(actor, reader, material_id)?;

    let receipt = reader
        .material_disposal_receipt(&actor.company_id, disposal_id)
        .map_err(|err| RouteError::new(err.http_status(), err.as_code()))?
        .ok_or_else(|| reject(RecordRejection::NotFound))?;
    // 回执属于这次处置，不属于当前材料。跨材料拿 disposal_id 会让客户协作者
    // 借自己有权的材料读到另一份材料的回执。
    let recorded_material = reader
        .material_of_disposal(&actor.company_id, disposal_id)
        .map_err(|err| RouteError::new(err.http_status(), err.as_code()))?;
    if recorded_material.as_deref() != Some(material_id) {
        return Err(reject(RecordRejection::NotFound));
    }
    json_ok(&receipt_view(&receipt))
}

/// `POST /api/v1/privacy/materials/{id}/recovery`。
///
/// 水位不可确认时重放仍全量执行，但 `reads_open=false`——重放漏一条就是
/// 让撤销的读权悄悄复活，水位只决定能不能开读。
pub fn recover_disposals(
    server: &HostServer,
    endpoint: EndpointRequest,
) -> Result<Reply, RouteError> {
    let (actor_owned, writer, reader) = write_ports(server, &endpoint)?;
    let actor = &actor_owned;
    let material_id = endpoint
        .param("id")
        .ok_or_else(|| reject(RecordRejection::NotFound))?
        .to_string();
    let (facts, _scope, internal) = authorize(actor, reader, &material_id)?;
    require_internal(internal)?;
    if !requirement_met(&facts, &actor.principal, StageRequirement::Release, None) {
        return Err(reject(RecordRejection::ScopeDenied));
    }

    let body: MaterialRecoveryRequest = parse_json(&endpoint)?;
    let run_id = validate_text(&body.run_id, "run_id")?;
    let decided_at = format!("{}", now_ms());
    let command = RecoveryCommand {
        run_id: &run_id,
        company_id: &actor.company_id,
        backup_through_ms: body.backup_through_ms,
        actor_id: actor.principal.id.as_str(),
        correlation_id: &run_id,
        decided_at: &decided_at,
    };
    let outcome: RecoveryOutcome = writer
        .replay_material_disposals(&command, now_ms())
        .map_err(write_failed)?;
    json_ok(&recovery_outcome_view(&outcome))
}
