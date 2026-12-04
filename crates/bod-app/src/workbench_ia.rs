//! 工作台三条列表的只读投影（切片 1 / 4.1，design D6）。
//!
//! 交办 / 待我决定 / 交付物是新前缀，不挂在跟踪项参数路由下。过滤在返回内容前
//! 完成：`total` 等于可见条数；越权项目的条目、名称与计数都不出现。列表空仍是
//! 200 + 空数组（列表不是存在性枚举）。待决由已持久事实装配：覆盖待核实、
//! 发送被拦、回执未知、澄清 Question、对账案件。重复事件更新同一事项；
//! 未知外发显示待对账，文案与动作都不写成已停止。可采取动作只含已 served 入口。
//!
//! 交办只列容器整体可见的跟踪项（项目成员 / 负责人）。客户协作者对跟踪项是
//! `ByTarget`，交办为空、交付物按目标放行。

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

use crate::authorization::{
    ContainerRead, Principal, ScopedRecord, StageFacts, read_container, target_visible,
};
use crate::coverage_receipt::CoverageVerdict;
use crate::delivery_delegation::DisplayFreshness;
use crate::delivery_send::SendIntentSnapshot;
use crate::delivery_tracking::{TargetCoverageView, TrackingRow, TrackingView};
use crate::domain::{DomainId, Scope};
use crate::recovery_models::{CaseState, ReconciliationCase};
use crate::workbench_projection::QuestionFact;

/// 列表有界上限。截断后 `total` 仍等于**返回的**可见条数，不报库里还有多少别人的。
pub const LIST_BOUND: usize = 200;

fn list_total(len: usize) -> u64 {
    u64::try_from(len).unwrap_or(u64::MAX)
}

/// 交办条目。4.1 只投影跟踪项；草稿与待确认导入仍按同一信封追加。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct AssignmentItem {
    pub id: String,
    pub kind: AssignmentKind,
    pub project_id: String,
    pub tracking_id: String,
    pub title: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "kebab-case")]
pub enum AssignmentKind {
    Tracking,
}

/// 交办表单类型。本切片只开放已有成果导入。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "kebab-case")]
pub enum AssignmentFormKind {
    ImportArtifact,
    ImportGit,
    Requirement,
    Issue,
    Design,
    Test,
    ScenePack,
}

/// 未开放交办类型的稳定拒绝码。
pub const ASSIGNMENT_TYPE_NOT_OPEN: &str = "ASSIGNMENT_TYPE_NOT_OPEN";

/// 本切片允许写入的交办类型：已有成果导入及其 Git 封装。
pub fn assignment_write_open(kind: AssignmentFormKind) -> bool {
    matches!(
        kind,
        AssignmentFormKind::ImportArtifact | AssignmentFormKind::ImportGit
    )
}

/// 待决条目。身份由 `id` 去重：同一目标/意图/问题/案件只出现一次。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct DecisionItem {
    pub id: String,
    pub kind: DecisionKind,
    pub project_id: String,
    pub subject: String,
    /// 阻塞摘要。未知外发固定为「待对账」。
    pub summary: String,
    pub blocking_actor: String,
    pub required_decision: String,
    pub available_actions: Vec<String>,
    /// 提交时带回的预期修订（跟踪项 `resource_version`）。
    pub expected_revision: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tracking_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub customer_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub environment: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub revision: Option<String>,
    /// 宿主对这条待决的处置类别。缺省即「宿主没给」，界面显示未知，不据类别反推。
    ///
    /// 它是**处置**，不是类型：同一种 `kind` 在不同事实下处置不同（发送被拦可以靠补证、
    /// 也可以靠重装草稿），而客户关心的是「这件事是自动办完了、还是得我动手、还是结果
    /// 还没着落」。所以这一格由产生条目的那处按事实填，不从 `kind` 推导。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub disposition: Option<DecisionDisposition>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "kebab-case")]
pub enum DecisionKind {
    Coverage,
    SendBlocked,
    SendUnknown,
    Question,
    Case,
}

/// 宿主对一条待决的处置类别（规格 §二之五·1、§3.2）。
///
/// 四类里前两类是「不需要人在本屏裁定」：`auto-decided` 是宿主按策略已经定完，界面只
/// 展示策略与结果；`auto-evidence` 是宿主自己核对了来源，人只需确认来源可用。后两类
/// 要人：`manual` 分补资料 / 批准动作 / 签署目标，`reconcile` 是发出去就失联、结果未明。
///
/// **本切片的产出点只有后两类**：待决队列收的是「缺证据 / 发送被拦 / 回执未知 / 待澄清
/// / 对账案件」，自动决定与自动补证在没有委任自动裁决与自动核对通道时不会产生条目，
/// 所以这两种值前端能渲染、宿主产不出，如实记在报告里，不用构造值凑满四格。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "kebab-case")]
pub enum DecisionDisposition {
    /// 宿主已按策略裁定，不需要人再决定。
    AutoDecided,
    /// 宿主已自动核对来源，人只需确认来源（按权限裁剪）。
    AutoEvidence,
    /// 必须由人裁定：补资料 / 批准动作 / 签署目标。
    Manual,
    /// 发送后失联，结果未明：只查证，不重发。
    Reconcile,
}

/// 交付物条目：一个可见目标一行。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct DeliverableItem {
    pub tracking_id: String,
    pub project_id: String,
    pub customer_id: String,
    pub environment: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub deployment_unit: Option<String>,
    pub verdict: DeliverableVerdict,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reason: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "kebab-case")]
pub enum DeliverableVerdict {
    Covered,
    PendingVerification,
    PendingInstall,
    Stale,
    Unknown,
}

/// 交办列表。组件名必须独立：泛型信封会在 OpenAPI 里撞名。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct AssignmentList {
    pub items: Vec<AssignmentItem>,
    pub total: u64,
}

impl AssignmentList {
    fn from_items(items: Vec<AssignmentItem>) -> Self {
        let total = list_total(items.len());
        Self { items, total }
    }
}

/// 待决列表。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct DecisionList {
    pub items: Vec<DecisionItem>,
    pub total: u64,
}

impl DecisionList {
    fn from_items(items: Vec<DecisionItem>) -> Self {
        let total = list_total(items.len());
        Self { items, total }
    }
}

/// 交付物列表。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct DeliverableList {
    pub items: Vec<DeliverableItem>,
    pub total: u64,
}

impl DeliverableList {
    fn from_items(items: Vec<DeliverableItem>) -> Self {
        let total = list_total(items.len());
        Self { items, total }
    }
}

/// 查询串里的项目过滤。空白与缺省同义：不限定项目。
pub fn project_query(raw: Option<&str>) -> Option<&str> {
    raw.map(str::trim).filter(|value| !value.is_empty())
}

/// 交办：容器整体可见的跟踪项。越权项目的行直接丢掉。
pub fn project_assignments(
    facts: &StageFacts,
    actor: &Principal,
    rows: &[TrackingRow],
    project_id: Option<&str>,
) -> AssignmentList {
    let items = visible_rows(facts, actor, rows, project_id)
        .filter(|row| read_container(facts, actor, &scoped_tracking(row)) == ContainerRead::Whole)
        .map(|row| AssignmentItem {
            id: row.tracking_id.clone(),
            kind: AssignmentKind::Tracking,
            project_id: row.project_id.clone(),
            tracking_id: row.tracking_id.clone(),
            title: row.title.clone(),
        })
        .collect();
    AssignmentList::from_items(items)
}

/// 待决装配的只读输入。投影不写库、不另建决定引擎。
pub struct DecisionSources<'a> {
    pub views: &'a [TrackingView],
    pub intents: &'a [SendIntentSnapshot],
    pub cases: &'a [ReconciliationCase],
    pub questions: &'a [QuestionFact],
}

impl DecisionSources<'static> {
    pub fn empty() -> DecisionSources<'static> {
        DecisionSources {
            views: &[],
            intents: &[],
            cases: &[],
            questions: &[],
        }
    }
}

/// 待决：覆盖待核实、发送被拦、回执未知、Question、对账案件。
///
/// `action_open` 是「这个动作码有没有已 served 的入口」。未开放的码一律不列。
pub fn project_decisions(
    facts: &StageFacts,
    actor: &Principal,
    sources: DecisionSources<'_>,
    project_id: Option<&str>,
    action_open: impl Fn(&str) -> bool,
) -> DecisionList {
    let mut by_id: std::collections::BTreeMap<String, DecisionItem> =
        std::collections::BTreeMap::new();
    for view in sources.views {
        if !project_matches(&view.tracking, project_id) {
            continue;
        }
        let container = read_container(facts, actor, &scoped_tracking(&view.tracking));
        if container == ContainerRead::Halted {
            continue;
        }
        for target in &view.targets {
            if container == ContainerRead::ByTarget
                && !target_visible(facts, actor, Some(target.target.customer_id.as_str()))
            {
                continue;
            }
            if !coverage_needs_decision(target) {
                continue;
            }
            let item = coverage_decision(&view.tracking, target, &action_open);
            by_id.insert(item.id.clone(), item);
        }
    }
    for intent in sources.intents {
        if intent.project_id.trim().is_empty() {
            continue;
        }
        if project_id.is_some_and(|project| intent.project_id != project) {
            continue;
        }
        let Some(tracking) = sources
            .views
            .iter()
            .find(|view| view.tracking.tracking_id == intent.tracking_id)
            .map(|view| &view.tracking)
        else {
            continue;
        };
        if read_container(facts, actor, &scoped_tracking(tracking)) == ContainerRead::Halted {
            continue;
        }
        if let Some(item) = send_decision(intent, tracking, &action_open) {
            by_id.insert(item.id.clone(), item);
        }
    }
    if read_as_member(facts, actor) {
        for case in sources.cases {
            if case.state != CaseState::Open {
                continue;
            }
            if project_id.is_some_and(|project| case.impact_scope != project) {
                continue;
            }
            if project_id.is_none() && !member_of(facts, actor, case.impact_scope.as_str()) {
                continue;
            }
            let item = case_decision(case, &action_open);
            by_id.insert(item.id.clone(), item);
        }
        for question in sources.questions {
            let project = question_project(question);
            if project_id.is_some_and(|want| project != want) {
                continue;
            }
            let item = question_decision(question, project, &action_open);
            by_id.insert(item.id.clone(), item);
        }
    }
    let mut items: Vec<DecisionItem> = by_id.into_values().collect();
    items.truncate(LIST_BOUND);
    DecisionList::from_items(items)
}

/// 提交时用来比对的当前修订。观察不推进跟踪项版本，所以成功补证后同一把
/// 幂等键仍能重放。
pub fn decision_revision(item: &DecisionItem, views: &[TrackingView]) -> String {
    item.tracking_id
        .as_ref()
        .and_then(|tracking_id| {
            views
                .iter()
                .find(|view| view.tracking.tracking_id == *tracking_id)
        })
        .map(|view| view.tracking.resource_version.to_string())
        .filter(|value| !value.is_empty())
        .unwrap_or_else(|| item.expected_revision.clone())
}

/// 交付物：可见目标一行一条。客户协作者只见本客户。
pub fn project_deliverables(
    facts: &StageFacts,
    actor: &Principal,
    views: &[TrackingView],
    project_id: Option<&str>,
) -> DeliverableList {
    let mut items = Vec::new();
    for view in views {
        if !project_matches(&view.tracking, project_id) {
            continue;
        }
        let container = read_container(facts, actor, &scoped_tracking(&view.tracking));
        if container == ContainerRead::Halted {
            continue;
        }
        for target in &view.targets {
            if container == ContainerRead::ByTarget
                && !target_visible(facts, actor, Some(target.target.customer_id.as_str()))
            {
                continue;
            }
            items.push(deliverable_item(&view.tracking, target));
            if items.len() == LIST_BOUND {
                return DeliverableList::from_items(items);
            }
        }
    }
    DeliverableList::from_items(items)
}

fn visible_rows<'a>(
    facts: &'a StageFacts,
    actor: &'a Principal,
    rows: &'a [TrackingRow],
    project_id: Option<&str>,
) -> impl Iterator<Item = &'a TrackingRow> {
    rows.iter().filter(move |row| {
        project_matches(row, project_id)
            && read_container(facts, actor, &scoped_tracking(row)) != ContainerRead::Halted
    })
}

fn project_matches(row: &TrackingRow, project_id: Option<&str>) -> bool {
    project_id.is_none_or(|project| row.project_id == project)
}

fn read_as_member(facts: &StageFacts, actor: &Principal) -> bool {
    facts
        .customer_bindings
        .iter()
        .all(|(id, _)| id != &actor.id)
}

fn member_of(facts: &StageFacts, actor: &Principal, project: &str) -> bool {
    facts
        .members
        .iter()
        .any(|(project_id, member)| member == &actor.id && project_id == project)
}

fn coverage_needs_decision(target: &TargetCoverageView) -> bool {
    if target.freshness != DisplayFreshness::Fresh {
        return true;
    }
    !matches!(target.verdict, CoverageVerdict::Covered { .. })
}

fn coverage_decision(
    tracking: &TrackingRow,
    target: &TargetCoverageView,
    action_open: impl Fn(&str) -> bool,
) -> DecisionItem {
    let summary = target
        .reason
        .clone()
        .unwrap_or_else(|| "覆盖结论待核实".to_string());
    DecisionItem {
        id: format!(
            "coverage:{}:{}",
            tracking.tracking_id, target.target.target_id
        ),
        kind: DecisionKind::Coverage,
        project_id: tracking.project_id.clone(),
        subject: format!(
            "{}/{}",
            target.target.customer_id, target.target.environment
        ),
        summary,
        blocking_actor: actor_or_unassigned(&tracking.owner_id),
        required_decision: "补齐观察或验收证据后重新判定覆盖".to_string(),
        available_actions: open_actions(&["observe"], action_open),
        expected_revision: tracking.resource_version.to_string(),
        tracking_id: Some(tracking.tracking_id.clone()),
        customer_id: Some(target.target.customer_id.clone()),
        environment: Some(target.target.environment.clone()),
        revision: target.evidence_revision.clone(),
        // 覆盖缺口要人补一条观察才算数：宿主不会替人「看见」客户环境。
        disposition: Some(DecisionDisposition::Manual),
    }
}

fn send_decision(
    intent: &SendIntentSnapshot,
    tracking: &TrackingRow,
    action_open: impl Fn(&str) -> bool,
) -> Option<DecisionItem> {
    if intent.status == "pending-review" {
        return Some(DecisionItem {
            id: format!("send-blocked:{}", intent.send_intent_id),
            kind: DecisionKind::SendBlocked,
            project_id: intent.project_id.clone(),
            subject: intent.send_intent_id.clone(),
            summary: if intent.block_reason.trim().is_empty() {
                "发送被拦，待重审".to_string()
            } else {
                intent.block_reason.clone()
            },
            blocking_actor: actor_or_unassigned(&intent.accepted_by),
            required_decision: "按阻断原因补证或重装草稿后再发".to_string(),
            available_actions: open_actions(&["observe", "draft"], action_open),
            expected_revision: tracking.resource_version.to_string(),
            tracking_id: Some(tracking.tracking_id.clone()),
            customer_id: None,
            environment: None,
            revision: nonempty(&intent.evidence_revision),
            // 被拦的发送要人按阻断原因补证或重装草稿：这一条等的就是人的动作。
            disposition: Some(DecisionDisposition::Manual),
        });
    }
    let unknown =
        intent.status == "reconciling" || intent.outbox_status.as_deref() == Some("unknown");
    if !unknown {
        return None;
    }
    let (summary, required) = unknown_copy(&intent.reconcile_note);
    Some(DecisionItem {
        id: format!("send-unknown:{}", intent.send_intent_id),
        kind: DecisionKind::SendUnknown,
        project_id: intent.project_id.clone(),
        subject: intent.send_intent_id.clone(),
        summary,
        blocking_actor: actor_or_unassigned(&intent.accepted_by),
        required_decision: required,
        available_actions: open_actions(&[], action_open),
        expected_revision: tracking.resource_version.to_string(),
        tracking_id: Some(tracking.tracking_id.clone()),
        customer_id: None,
        environment: None,
        revision: nonempty(&intent.evidence_revision),
        // 发出去就失联：结果是「待核对」，不是「等人批」。界面据此隐藏直接重发。
        disposition: Some(DecisionDisposition::Reconcile),
    })
}

fn case_decision(case: &ReconciliationCase, action_open: impl Fn(&str) -> bool) -> DecisionItem {
    let (summary, required) = unknown_copy(&case.next_step);
    DecisionItem {
        id: format!("case:{}", case.case_id),
        kind: DecisionKind::Case,
        project_id: case.impact_scope.clone(),
        subject: case.case_id.clone(),
        summary,
        blocking_actor: actor_or_unassigned(&case.assignee),
        required_decision: required,
        available_actions: open_actions(&[], action_open),
        expected_revision: case.updated_at_ms.to_string(),
        tracking_id: None,
        customer_id: None,
        environment: None,
        revision: None,
        // 对账案件的下一步是「查证」，不是「再发一次」。
        disposition: Some(DecisionDisposition::Reconcile),
    }
}

fn question_project(question: &QuestionFact) -> &str {
    if question.blocked_scope.trim().is_empty() {
        ""
    } else {
        question.blocked_scope.as_str()
    }
}

fn question_decision(
    question: &QuestionFact,
    project: &str,
    action_open: impl Fn(&str) -> bool,
) -> DecisionItem {
    let required = if question.required_decision.trim().is_empty() {
        "答复澄清问题后继续".to_string()
    } else {
        question.required_decision.clone()
    };
    DecisionItem {
        id: format!("question:{}", question.question_id),
        kind: DecisionKind::Question,
        project_id: project.to_string(),
        subject: question.question_id.clone(),
        summary: "待澄清".to_string(),
        blocking_actor: question
            .answerers
            .first()
            .cloned()
            .unwrap_or_else(|| "unassigned".to_string()),
        required_decision: required,
        available_actions: open_actions(&[], action_open),
        expected_revision: String::new(),
        tracking_id: None,
        customer_id: None,
        environment: None,
        revision: None,
        // 澄清问题只能由人答复：没有任何自动通道能替答「这个发布窗口是哪天」。
        disposition: Some(DecisionDisposition::Manual),
    }
}

fn open_actions(candidates: &[&str], action_open: impl Fn(&str) -> bool) -> Vec<String> {
    candidates
        .iter()
        .copied()
        .filter(|code| action_open(code))
        .map(str::to_string)
        .collect()
}

fn actor_or_unassigned(value: &str) -> String {
    let trimmed = value.trim();
    if trimmed.is_empty() {
        "unassigned".to_string()
    } else {
        trimmed.to_string()
    }
}

fn nonempty(value: &str) -> Option<String> {
    let trimmed = value.trim();
    if trimmed.is_empty() {
        None
    } else {
        Some(trimmed.to_string())
    }
}

fn looks_stopped(text: &str) -> bool {
    let lower = text.to_ascii_lowercase();
    text.contains("已停止") || text.contains("已停") || lower.contains("stopped")
}

fn unknown_copy(next: &str) -> (String, String) {
    let summary = "待对账".to_string();
    let required = if looks_stopped(next) || next.trim().is_empty() {
        "核实外部结果；未确认前保留风险占用".to_string()
    } else {
        next.to_string()
    };
    (summary, required)
}

fn scoped_tracking(row: &TrackingRow) -> ScopedRecord {
    let scope = Scope {
        company_id: DomainId::new(row.company_id.as_str()),
        project_id: Some(DomainId::new(row.project_id.as_str())),
        issue_id: None,
    };
    let mut record = ScopedRecord::new(row.tracking_id.as_str(), scope);
    if !row.owner_id.trim().is_empty() {
        record = record.assigned_to(DomainId::new(row.owner_id.as_str()));
    }
    record
}

fn deliverable_item(tracking: &TrackingRow, target: &TargetCoverageView) -> DeliverableItem {
    let (verdict, reason) = match target.freshness {
        DisplayFreshness::Fresh => (
            match &target.verdict {
                CoverageVerdict::Covered { .. } => DeliverableVerdict::Covered,
                CoverageVerdict::PendingVerification { .. } => {
                    DeliverableVerdict::PendingVerification
                }
                CoverageVerdict::PendingInstall { .. } => DeliverableVerdict::PendingInstall,
            },
            target.reason.clone(),
        ),
        DisplayFreshness::Stale => (DeliverableVerdict::Stale, target.reason.clone()),
        DisplayFreshness::Unknown => (DeliverableVerdict::Unknown, target.reason.clone()),
    };
    DeliverableItem {
        tracking_id: tracking.tracking_id.clone(),
        project_id: tracking.project_id.clone(),
        customer_id: target.target.customer_id.clone(),
        environment: target.target.environment.clone(),
        deployment_unit: if target.target.deployment_unit.is_empty() {
            None
        } else {
            Some(target.target.deployment_unit.clone())
        },
        verdict,
        reason,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::authorization::{PrincipalKind, StageFacts};
    use crate::coverage_receipt::SwitchState;
    use crate::delivery_tracking::{TargetRow, TrackingState};

    fn member() -> Principal {
        Principal {
            id: DomainId::new("user-dev"),
            kind: PrincipalKind::User,
            claimed_roles: Vec::new(),
        }
    }

    fn facts_member_of(project: &str) -> StageFacts {
        let mut facts = StageFacts::default();
        facts
            .members
            .push((project.to_string(), DomainId::new("user-dev")));
        facts
    }

    fn tracking(id: &str, project: &str) -> TrackingRow {
        TrackingRow {
            tracking_id: id.to_string(),
            company_id: "company-1".to_string(),
            project_id: project.to_string(),
            title: format!("交付 {id}"),
            requirement: String::new(),
            owner_id: String::new(),
            state: TrackingState::Open,
            issue_uid: None,
            run_uid: None,
            attempt_id: None,
            resource_version: 1,
            created_at_ms: 1,
            updated_at_ms: 1,
        }
    }

    #[test]
    fn assignments_omit_projects_the_actor_cannot_see() {
        let facts = facts_member_of("project-1");
        let rows = [
            tracking("trk-a", "project-1"),
            tracking("trk-b", "project-2"),
        ];
        let list = project_assignments(&facts, &member(), &rows, None);
        assert_eq!(list.total, 1);
        assert_eq!(list.total as usize, list.items.len());
        assert_eq!(list.items[0].tracking_id, "trk-a");
        assert!(
            list.items.iter().all(|item| item.project_id != "project-2"),
            "越权项目不得出现：{:?}",
            list.items
        );
    }

    #[test]
    fn project_filter_does_not_leak_an_unauthorized_project() {
        let facts = facts_member_of("project-1");
        let rows = [
            tracking("trk-a", "project-1"),
            tracking("trk-b", "project-2"),
        ];
        let list = project_assignments(&facts, &member(), &rows, Some("project-2"));
        assert_eq!(list.total, 0);
        assert!(list.items.is_empty());
    }

    #[test]
    fn empty_visible_set_is_an_empty_list() {
        let facts = StageFacts::default();
        let list = project_assignments(&facts, &member(), &[tracking("trk-a", "project-1")], None);
        assert_eq!(list.total, 0);
        assert!(list.items.is_empty());
        let decisions =
            project_decisions(&facts, &member(), DecisionSources::empty(), None, |_| true);
        assert_eq!(decisions.total, 0);
    }

    fn all_open(_code: &str) -> bool {
        true
    }

    fn view_with_pending(id: &str, project: &str, customer: &str) -> TrackingView {
        let mut pending = target_view(customer);
        pending.target.tracking_id = id.to_string();
        TrackingView {
            tracking: tracking(id, project),
            targets: vec![pending],
            evidence: Vec::new(),
            work_packages: Vec::new(),
            has_sendable_draft: false,
        }
    }

    /// 同一目标两次待核实只保留一条。
    #[test]
    fn duplicate_pending_coverage_updates_the_same_decision() {
        let facts = facts_member_of("project-1");
        let first = view_with_pending("trk-a", "project-1", "customer-a");
        let mut second = first.clone();
        second.targets[0].reason = Some("第二次观察仍缺摘要".to_string());
        second.targets[0].evidence_revision = Some("rev-2".to_string());
        let once = project_decisions(
            &facts,
            &member(),
            DecisionSources {
                views: std::slice::from_ref(&first),
                intents: &[],
                cases: &[],
                questions: &[],
            },
            None,
            all_open,
        );
        let twice = project_decisions(
            &facts,
            &member(),
            DecisionSources {
                views: &[second],
                intents: &[],
                cases: &[],
                questions: &[],
            },
            None,
            all_open,
        );
        assert_eq!(once.total, 1);
        assert_eq!(twice.total, 1);
        assert_eq!(once.items[0].id, twice.items[0].id);
        assert_eq!(twice.items[0].summary, "第二次观察仍缺摘要");
        assert_eq!(twice.items[0].revision.as_deref(), Some("rev-2"));
        assert_eq!(twice.items[0].available_actions, vec!["observe"]);
    }

    /// 1.10 判据：关闭页面后新增待决，再打开只出现一次。
    ///
    /// 队列不是内存里累加出来的：每次「打开」都是对**当次授权下事实**的一次投影。
    /// 于是关页面期间宿主新增的待决会在下次打开出现一次，而原来那条的标识逐字不变。
    /// 反过来，如果投影有内部状态（例如把上次列表留下来再合并），这里就会读到三条。
    #[test]
    fn reopening_the_queue_shows_each_decision_exactly_once() {
        let facts = facts_member_of("project-1");
        let a = view_with_pending("trk-a", "project-1", "customer-a");

        // 第一次打开：一条。
        let first = project_decisions(
            &facts,
            &member(),
            DecisionSources {
                views: std::slice::from_ref(&a),
                intents: &[],
                cases: &[],
                questions: &[],
            },
            None,
            all_open,
        );
        assert_eq!(first.total, 1);
        let first_id = first.items[0].id.clone();

        // 页面关着的时候，宿主那边多了一个待决（另一条跟踪项）。
        let b = view_with_pending("trk-b", "project-1", "customer-a");
        let views = [a.clone(), b];
        let reopened = project_decisions(
            &facts,
            &member(),
            DecisionSources {
                views: &views,
                intents: &[],
                cases: &[],
                questions: &[],
            },
            None,
            all_open,
        );
        assert_eq!(reopened.total, 2, "关页面期间新增的那条要在下次打开时出现");
        let ids: Vec<&str> = reopened.items.iter().map(|item| item.id.as_str()).collect();
        assert_eq!(ids.len(), 2, "两条各出现一次：{ids:?}");
        assert!(
            ids.contains(&first_id.as_str()),
            "原来那条的标识不该被重建：{ids:?}"
        );
        assert!(
            ids.iter().any(|id| id.starts_with("coverage:trk-b:")),
            "新增那条要带自己的跟踪项前缀：{ids:?}"
        );

        // 再打开一次（事实没变）：不累加，读数逐字相同。
        let again = project_decisions(
            &facts,
            &member(),
            DecisionSources {
                views: &views,
                intents: &[],
                cases: &[],
                questions: &[],
            },
            None,
            all_open,
        );
        assert_eq!(
            again, reopened,
            "投影没有内部状态：同样的事实读两次必须一样"
        );
    }

    /// 未知外发显示待对账，不写已停止，也不列未开放动作。
    #[test]
    fn unknown_send_is_pending_reconciliation_not_stopped() {
        let facts = facts_member_of("project-1");
        let view = view_with_pending("trk-a", "project-1", "customer-a");
        let intent = SendIntentSnapshot {
            send_intent_id: "si-1".to_string(),
            tracking_id: "trk-a".to_string(),
            project_id: "project-1".to_string(),
            target_id: "t-customer-a".to_string(),
            status: "reconciling".to_string(),
            block_reason: String::new(),
            reconcile_note: "渠道已停止".to_string(),
            evidence_revision: "rev-a".to_string(),
            accepted_by: "user-dev".to_string(),
            outbox_status: Some("unknown".to_string()),
        };
        let list = project_decisions(
            &facts,
            &member(),
            DecisionSources {
                views: &[view],
                intents: &[intent],
                cases: &[],
                questions: &[],
            },
            None,
            |code| code == "observe" || code == "confirm_stop",
        );
        let unknown = list
            .items
            .iter()
            .find(|item| item.kind == DecisionKind::SendUnknown)
            .expect("未知外发必须进待决");
        assert_eq!(unknown.summary, "待对账");
        assert!(!unknown.summary.contains("已停止"));
        assert!(!unknown.required_decision.contains("已停止"));
        assert!(
            !unknown
                .available_actions
                .iter()
                .any(|action| action == "confirm_stop"),
            "未知不得给出停止类动作：{:?}",
            unknown.available_actions
        );
        assert!(unknown.available_actions.is_empty());

        // 1.10 判据：超时回包可查——队列里按意图标识能定位到它，并带着可继续查的跟踪项。
        // 只有「待对账」这句话而没有把手，用户仍然不知道该拿什么去问。
        assert_eq!(
            unknown.id, "send-unknown:si-1",
            "回执未知要按意图标识可定位"
        );
        assert_eq!(unknown.tracking_id.as_deref(), Some("trk-a"));
    }

    /// 2.2 判据：四类处置在待决项上可区分，且「自动」两类不由投影自己编。
    ///
    /// 待决队列收的全是「要人做」或「要人对账」的条目：覆盖缺口要人补一条观察、被拦的
    /// 发送要人按阻断原因处理、澄清问题只能人答——这三类都是 `manual`。回执未知与对账
    /// 案件的结果还没着落，是 `reconcile`。
    ///
    /// `auto-decided` / `auto-evidence` 需要委任自动裁决与自动核对通道，本切片没有这两条
    /// 通道，所以它们**不得出现**。这一条断言是防「为了四格都有，让投影自报一个没有事实
    /// 支撑的处置」——那种值前端会照画，用户会读成「宿主已经自动办完了」。
    #[test]
    fn dispositions_separate_manual_from_reconcile_and_never_claim_auto() {
        let facts = facts_member_of("project-1");
        let view = view_with_pending("trk-a", "project-1", "customer-a");

        let blocked = SendIntentSnapshot {
            send_intent_id: "si-blocked".to_string(),
            tracking_id: "trk-a".to_string(),
            project_id: "project-1".to_string(),
            target_id: "t-customer-a".to_string(),
            status: "pending-review".to_string(),
            block_reason: "缺客户侧部署证据".to_string(),
            reconcile_note: String::new(),
            evidence_revision: "rev-a".to_string(),
            accepted_by: "user-dev".to_string(),
            outbox_status: None,
        };
        let unknown = SendIntentSnapshot {
            send_intent_id: "si-unknown".to_string(),
            tracking_id: "trk-a".to_string(),
            project_id: "project-1".to_string(),
            target_id: "t-customer-a".to_string(),
            status: "reconciling".to_string(),
            block_reason: String::new(),
            reconcile_note: "渠道已停止".to_string(),
            evidence_revision: "rev-a".to_string(),
            accepted_by: "user-dev".to_string(),
            outbox_status: Some("unknown".to_string()),
        };
        let case = ReconciliationCase {
            case_id: "case-1".to_string(),
            company_id: DomainId::new("company-1"),
            invocation_id: None,
            logical_action_key: "upload".to_string(),
            impact_scope: "project-1".to_string(),
            risk_reservation_refs: Vec::new(),
            known_evidence: "待核对".to_string(),
            assignee: "user-dev".to_string(),
            next_step: "核对上传结果".to_string(),
            state: crate::recovery_models::CaseState::Open,
            created_at_ms: 1,
            updated_at_ms: 2,
        };
        let question = QuestionFact {
            question_id: "q-1".to_string(),
            attempt_id: "a-1".to_string(),
            answerers: vec!["user-dev".to_string()],
            blocked_scope: "project-1".to_string(),
            required_decision: "答复发布窗口".to_string(),
            since: "2026-12-04T00:00:00Z".to_string(),
        };

        let list = project_decisions(
            &facts,
            &member(),
            DecisionSources {
                views: &[view],
                intents: &[blocked, unknown],
                cases: &[case],
                questions: &[question],
            },
            None,
            all_open,
        );
        assert_eq!(list.total, 5, "五类各一条：{:?}", list.items);

        let of = |kind: DecisionKind| -> Option<DecisionDisposition> {
            list.items
                .iter()
                .find(|item| item.kind == kind)
                .unwrap_or_else(|| panic!("缺 {kind:?} 这一类：{:?}", list.items))
                .disposition
        };
        assert_eq!(
            of(DecisionKind::Coverage),
            Some(DecisionDisposition::Manual)
        );
        assert_eq!(
            of(DecisionKind::SendBlocked),
            Some(DecisionDisposition::Manual)
        );
        assert_eq!(
            of(DecisionKind::Question),
            Some(DecisionDisposition::Manual)
        );
        assert_eq!(
            of(DecisionKind::SendUnknown),
            Some(DecisionDisposition::Reconcile)
        );
        assert_eq!(of(DecisionKind::Case), Some(DecisionDisposition::Reconcile));

        assert!(
            list.items.iter().all(|item| item.disposition.is_some()),
            "每条都要有处置类别；缺省是「宿主没给」，不该在本切片出现：{:?}",
            list.items
        );
        assert!(
            list.items.iter().all(|item| !matches!(
                item.disposition,
                Some(DecisionDisposition::AutoDecided | DecisionDisposition::AutoEvidence)
            )),
            "没有自动裁决/自动核对通道时不得自报自动处置：{:?}",
            list.items
        );
    }

    /// 未开放入口不出现在可采取动作里。
    #[test]
    fn unserved_actions_are_not_listed() {
        let facts = facts_member_of("project-1");
        let view = view_with_pending("trk-a", "project-1", "customer-a");
        let list = project_decisions(
            &facts,
            &member(),
            DecisionSources {
                views: &[view],
                intents: &[],
                cases: &[],
                questions: &[],
            },
            None,
            |_| false,
        );
        assert_eq!(list.total, 1);
        assert!(
            list.items[0].available_actions.is_empty(),
            "observe 未 served 时不得列出：{:?}",
            list.items[0].available_actions
        );
    }

    fn target_view(customer: &str) -> TargetCoverageView {
        TargetCoverageView {
            target: TargetRow {
                target_id: format!("t-{customer}"),
                company_id: "company-1".to_string(),
                tracking_id: "trk-a".to_string(),
                customer_id: customer.to_string(),
                environment: "prod".to_string(),
                deployment_unit: String::new(),
                acceptance: "验收".to_string(),
                switch_state: SwitchState::Synced,
                population_known: true,
                created_at_ms: 1,
                updated_at_ms: 1,
            },
            verdict: CoverageVerdict::PendingVerification {
                reason: "缺摘要".to_string(),
            },
            reason: Some("缺摘要".to_string()),
            gaps: Vec::new(),
            evidence_revision: None,
            observed_at: None,
            freshness: DisplayFreshness::Fresh,
        }
    }

    #[test]
    fn deliverables_hide_sibling_customer_and_foreign_projects() {
        let mut facts = facts_member_of("project-1");
        facts
            .customer_bindings
            .push((DomainId::new("user-cust"), "customer-a".to_string()));
        let customer = Principal {
            id: DomainId::new("user-cust"),
            kind: PrincipalKind::User,
            claimed_roles: Vec::new(),
        };
        let view_a = TrackingView {
            tracking: tracking("trk-a", "project-1"),
            targets: vec![target_view("customer-a"), target_view("customer-b")],
            evidence: Vec::new(),
            work_packages: Vec::new(),
            has_sendable_draft: false,
        };
        let view_b = TrackingView {
            tracking: tracking("trk-b", "project-2"),
            targets: vec![target_view("customer-z")],
            evidence: Vec::new(),
            work_packages: Vec::new(),
            has_sendable_draft: false,
        };
        let list = project_deliverables(&facts, &customer, &[view_a, view_b], None);
        assert_eq!(list.total, 1);
        assert_eq!(list.items[0].customer_id, "customer-a");
        assert_eq!(list.items[0].tracking_id, "trk-a");
        assert!(
            list.items.iter().all(|item| item.project_id != "project-2"),
            "越权项目的交付物不得出现：{:?}",
            list.items
        );
    }

    #[test]
    fn only_import_kinds_are_writable() {
        assert!(assignment_write_open(AssignmentFormKind::ImportArtifact));
        assert!(assignment_write_open(AssignmentFormKind::ImportGit));
        for kind in [
            AssignmentFormKind::Requirement,
            AssignmentFormKind::Issue,
            AssignmentFormKind::Design,
            AssignmentFormKind::Test,
            AssignmentFormKind::ScenePack,
        ] {
            assert!(!assignment_write_open(kind), "{kind:?} 本切片不得写入");
        }
    }
}
