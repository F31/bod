//! 负责人任命/撤任/查询的宿主入口（P2 4.4）。
//!
//! 只做三件宿主必须做的事：按当前事实判 `ManageScope`、把请求转成
//! `manager_transfer` 的命令、把委任行投影成界面可读视图。epoch 仍由
//! `manager_transfer` 按头指针 +1 分配，调用方没有写入它的字段。
//!
//! 边界：这里不签管理票证、不执行管理命令、不改员工执行或历史成果。
//! 旧票是否失效由 `ManagementGate` 读同一份头指针判定，不在这层另算一遍。

use crate::authorization::{Principal, RecordRejection, StageAction, StageTarget, authorize_stage};
use crate::domain::{DomainId, Scope};
use crate::manager_transfer::{
    AppointRequest, ManagementAppointment, ManagementCommand, ManagementCommandSet,
    ManagementScope, TransferError,
};
use crate::store::SqliteStore;
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

pub const DEFAULT_AUDIENCE: &str = "host:local";

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct AppointManagerRequest {
    pub project_id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub scope: Option<String>,
    pub manager_agent_id: String,
    pub grant_ref: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub appointed_at: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub expires_at: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub audience: Option<String>,
    #[serde(default)]
    pub commands: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct RevokeManagerRequest {
    pub expected_version: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub decided_at: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct ManagementAppointmentView {
    pub appointment_id: String,
    pub scope: String,
    pub manager_agent_id: String,
    pub grant_ref: String,
    pub authority_epoch: u64,
    pub status: String,
    pub appointed_by: String,
    pub appointed_at: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub expires_at: Option<String>,
    pub audience: String,
    pub commands: Vec<String>,
    pub version: u64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct ManagementScopeView {
    pub scope: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub current_appointment_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub authority_epoch: Option<u64>,
    pub appointments: Vec<ManagementAppointmentView>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ManagementError {
    pub status: u16,
    pub code: &'static str,
    pub message: String,
}

impl ManagementError {
    fn new(status: u16, code: &'static str, message: impl Into<String>) -> Self {
        Self {
            status,
            code,
            message: message.into(),
        }
    }
}

impl std::fmt::Display for ManagementError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}（{}）", self.message, self.code)
    }
}

impl std::error::Error for ManagementError {}

impl From<TransferError> for ManagementError {
    fn from(err: TransferError) -> Self {
        match err {
            TransferError::ScopeAlreadyManaged {
                current_appointment_id,
                authority_epoch,
            } => Self::new(
                409,
                "BOD_MANAGEMENT_SCOPE_ALREADY_MANAGED",
                format!("作用域已有在任负责人 {current_appointment_id}（epoch {authority_epoch}）"),
            ),
            TransferError::VersionConflict { expected, actual } => Self::new(
                409,
                "BOD_MANAGEMENT_VERSION_CONFLICT",
                format!("期望版本 {expected}，实际 {actual}"),
            ),
            TransferError::ScopeHeadConflict { scope_key } => Self::new(
                409,
                "BOD_MANAGEMENT_CONFLICT",
                format!("作用域头已变化：{scope_key}"),
            ),
            TransferError::AppointmentConflict { appointment_id } => Self::new(
                409,
                "BOD_MANAGEMENT_CONFLICT",
                format!("委任 {appointment_id} 已存在且内容不同"),
            ),
            TransferError::RevokedIsTerminal => Self::new(
                409,
                "BOD_MANAGEMENT_REVOKED",
                "已撤销的委任不能恢复；重新任命会生成新 epoch",
            ),
            TransferError::AppointmentNotActive { status } => Self::new(
                409,
                "BOD_MANAGEMENT_INACTIVE",
                format!("委任{}，不能执行该操作", status.describe()),
            ),
            TransferError::UnknownScopeKey(value) => Self::new(
                422,
                "BOD_MANAGEMENT_INVALID_SCOPE",
                format!("无法解析作用域键 {value}；应为 project:<id> 或 issue:<project>/<root>"),
            ),
            TransferError::UnknownCommand { command } => Self::new(
                422,
                "BOD_MANAGEMENT_INVALID_COMMAND",
                format!("未知管理命令 {command}"),
            ),
            TransferError::EmptyCommandSet => {
                Self::new(422, "BOD_MANAGEMENT_INVALID_COMMAND", "命令集不能为空")
            }
            TransferError::GovernanceCommandNotGrantable(command) => Self::new(
                422,
                "BOD_MANAGEMENT_INVALID_COMMAND",
                format!("治理命令 {} 不能授予负责人", command.as_str()),
            ),
            TransferError::DuplicateCommand(command) => Self::new(
                422,
                "BOD_MANAGEMENT_INVALID_COMMAND",
                format!("命令 {} 重复", command.as_str()),
            ),
            TransferError::EmptyField(field) => {
                Self::new(422, "BOD_MANAGEMENT_INVALID", format!("{field} 不能为空"))
            }
            TransferError::NonCanonicalTimestamp(value) => Self::new(
                422,
                "BOD_MANAGEMENT_INVALID_TIME",
                format!("时间 {value} 不是 YYYY-MM-DDTHH:MM:SSZ"),
            ),
            TransferError::AppointmentValidityNotPositive {
                appointed_at,
                expires_at,
            } => Self::new(
                422,
                "BOD_MANAGEMENT_INVALID_TIME",
                format!("委任有效期非正：{appointed_at} → {expires_at}"),
            ),
            other => Self::new(500, "BOD_MANAGEMENT_FAILED", other.to_string()),
        }
    }
}

fn store_error(err: crate::store::StoreError) -> ManagementError {
    ManagementError::new(500, "BOD_WRITE_FAILED", err.to_string())
}

fn facts_error(err: crate::store::facts::StageFactsError) -> ManagementError {
    ManagementError::new(err.http_status(), err.as_code(), err.explain())
}

fn scope_of_request(request: &AppointManagerRequest) -> Result<ManagementScope, ManagementError> {
    if request.project_id.trim().is_empty() {
        return Err(ManagementError::new(
            422,
            "BOD_MANAGEMENT_INVALID",
            "project_id 不能为空",
        ));
    }
    let scope = match request.scope.as_deref() {
        Some(value) if !value.trim().is_empty() => ManagementScope::parse_key(value)?,
        _ => ManagementScope::project(&request.project_id),
    };
    let project = match &scope {
        ManagementScope::Project { project_id } => project_id,
        ManagementScope::IssueSubtree { project_id, .. } => project_id,
    };
    if project != &request.project_id {
        return Err(ManagementError::new(
            422,
            "BOD_MANAGEMENT_INVALID_SCOPE",
            format!(
                "scope 的项目 {project} 与 project_id {} 不一致",
                request.project_id
            ),
        ));
    }
    Ok(scope)
}

fn authorization_scope(scope: &ManagementScope, company_id: &str) -> Scope {
    let (project_id, issue_id) = match scope {
        ManagementScope::Project { project_id } => (project_id, None),
        ManagementScope::IssueSubtree {
            project_id,
            root_issue_id,
        } => (project_id, Some(root_issue_id)),
    };
    Scope {
        company_id: DomainId::new(company_id),
        project_id: Some(DomainId::new(project_id)),
        issue_id: issue_id.map(DomainId::new),
    }
}

fn require_manage_scope(
    store: &SqliteStore,
    company_id: &str,
    actor: &Principal,
    scope: &ManagementScope,
    at: &str,
) -> Result<(), ManagementError> {
    let facts = store
        .stage_facts(company_id, &actor.id)
        .map_err(facts_error)?;
    let target = StageTarget::new(authorization_scope(scope, company_id), 1);
    let decision = authorize_stage(&facts, actor, StageAction::ManageScope, &target, at);
    if !decision.is_allowed() {
        return Err(ManagementError::new(
            403,
            RecordRejection::ScopeDenied.as_code(),
            RecordRejection::ScopeDenied.message(),
        ));
    }
    Ok(())
}

fn command_set(commands: &[String]) -> Result<ManagementCommandSet, ManagementError> {
    let parsed = commands
        .iter()
        .map(|text| {
            ManagementCommand::parse(text.trim()).ok_or_else(|| {
                ManagementError::new(
                    422,
                    "BOD_MANAGEMENT_INVALID_COMMAND",
                    format!("未知管理命令 {text}"),
                )
            })
        })
        .collect::<Result<Vec<_>, _>>()?;
    ManagementCommandSet::new(parsed).map_err(ManagementError::from)
}

fn view(appointment: &ManagementAppointment) -> ManagementAppointmentView {
    ManagementAppointmentView {
        appointment_id: appointment.appointment_id.clone(),
        scope: appointment.scope.scope_key(),
        manager_agent_id: appointment.manager_agent_id.clone(),
        grant_ref: appointment.grant_ref.clone(),
        authority_epoch: appointment.authority_epoch,
        status: appointment.status.as_str().to_string(),
        appointed_by: appointment.appointed_by.clone(),
        appointed_at: appointment.appointed_at.clone(),
        expires_at: appointment.expires_at.clone(),
        audience: appointment.audience.clone(),
        commands: appointment
            .commands
            .commands()
            .iter()
            .map(|command| command.as_str().to_string())
            .collect(),
        version: appointment.version,
    }
}

/// 任命负责人。`appointed_by` 只取自会话主体。
pub fn appoint(
    store: &SqliteStore,
    company_id: &str,
    actor: &Principal,
    request: &AppointManagerRequest,
    now_ms: i64,
) -> Result<ManagementAppointmentView, ManagementError> {
    let scope = scope_of_request(request)?;
    let at = request
        .appointed_at
        .clone()
        .filter(|value| !value.trim().is_empty())
        .unwrap_or_else(|| crate::conformance_report::utc_stamp(now_ms));
    require_manage_scope(store, company_id, actor, &scope, &at)?;
    let audience = request
        .audience
        .clone()
        .filter(|value| !value.trim().is_empty())
        .unwrap_or_else(|| DEFAULT_AUDIENCE.to_string());
    let command = AppointRequest::new(
        company_id,
        scope,
        request.manager_agent_id.trim(),
        request.grant_ref.trim(),
        actor.id.as_str(),
        at,
        request.expires_at.clone(),
        audience,
        command_set(&request.commands)?,
    );
    let appointment =
        ManagementAppointment::appoint(store, command, now_ms).map_err(ManagementError::from)?;
    Ok(view(&appointment))
}

/// 撤任负责人。必须带调用方读到的版本；撤任递增 epoch，旧票当场失效。
pub fn revoke(
    store: &SqliteStore,
    company_id: &str,
    actor: &Principal,
    appointment_id: &str,
    request: &RevokeManagerRequest,
    now_ms: i64,
) -> Result<ManagementAppointmentView, ManagementError> {
    let at = request
        .decided_at
        .clone()
        .filter(|value| !value.trim().is_empty())
        .unwrap_or_else(|| crate::conformance_report::utc_stamp(now_ms));
    let mut appointment = ManagementAppointment::load(store, company_id, appointment_id)
        .map_err(ManagementError::from)?
        .ok_or_else(|| {
            ManagementError::new(
                404,
                "BOD_MANAGEMENT_NOT_FOUND",
                format!("委任 {appointment_id} 不存在"),
            )
        })?;
    require_manage_scope(store, company_id, actor, &appointment.scope, &at)?;
    appointment
        .revoke(store, &at, request.expected_version, now_ms)
        .map_err(ManagementError::from)?;
    Ok(view(&appointment))
}

/// 解析并校验「路径项目 + 可选 scope」。
pub fn parse_scope(
    project_id: &str,
    scope_key: Option<&str>,
) -> Result<ManagementScope, ManagementError> {
    if project_id.trim().is_empty() {
        return Err(ManagementError::new(
            422,
            "BOD_MANAGEMENT_INVALID",
            "project_id 不能为空",
        ));
    }
    let scope = match scope_key.map(str::trim).filter(|value| !value.is_empty()) {
        Some(value) => ManagementScope::parse_key(value)?,
        None => ManagementScope::project(project_id),
    };
    let project = match &scope {
        ManagementScope::Project { project_id } => project_id,
        ManagementScope::IssueSubtree { project_id, .. } => project_id,
    };
    if project != project_id {
        return Err(ManagementError::new(
            422,
            "BOD_MANAGEMENT_INVALID_SCOPE",
            "scope 的项目与路径项目不一致",
        ));
    }
    Ok(scope)
}

/// 读一个作用域的全部委任与当前头指针。没有管理权时返回 `None`（按不存在同答）。
pub fn scope_view(
    store: &SqliteStore,
    company_id: &str,
    actor: &Principal,
    scope: &ManagementScope,
    at: &str,
) -> Result<Option<ManagementScopeView>, ManagementError> {
    require_manage_scope(store, company_id, actor, scope, at)?;
    let key = scope.scope_key();
    let head = store
        .get_scope_head(company_id, &key)
        .map_err(store_error)?;
    let appointments = ManagementAppointment::list_for_scope(store, company_id, &key)
        .map_err(ManagementError::from)?
        .iter()
        .map(view)
        .collect();
    Ok(Some(ManagementScopeView {
        scope: key,
        current_appointment_id: head.as_ref().map(|row| row.current_appointment_id.clone()),
        authority_epoch: head.as_ref().map(|row| row.authority_epoch),
        appointments,
    }))
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct ManagementErrorResponse {
    pub error: String,
    pub message: String,
}
