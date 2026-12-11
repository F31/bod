//! PM02 显式依赖边登记。
//!
//! 方向固定：`from` 依赖 `to`。预览变化 `to` 时沿反向找 `from`。
//! 只登记显式边；推测边仍由 `impact_revalidation` 的纯逻辑处理，不落库。
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ImpactEdgeKind {
    Requires,
    Implements,
    Verifies,
    BuiltFrom,
    DeployedTo,
}

impl ImpactEdgeKind {
    pub fn parse(value: &str) -> Option<Self> {
        match value {
            "requires" => Some(Self::Requires),
            "implements" => Some(Self::Implements),
            "verifies" => Some(Self::Verifies),
            "built_from" | "built-from" => Some(Self::BuiltFrom),
            "deployed_to" | "deployed-to" => Some(Self::DeployedTo),
            _ => None,
        }
    }

    pub fn as_str(self) -> &'static str {
        match self {
            Self::Requires => "requires",
            Self::Implements => "implements",
            Self::Verifies => "verifies",
            Self::BuiltFrom => "built_from",
            Self::DeployedTo => "deployed_to",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ImpactEdgeCommand {
    pub company_id: String,
    pub project_id: String,
    pub from_revision: String,
    pub to_revision: String,
    pub kind: ImpactEdgeKind,
    pub scope: String,
    pub basis: String,
    pub actor_id: String,
    pub correlation_id: String,
    pub decided_at: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct ImpactEdgeRequest {
    pub project_id: String,
    pub from_revision: String,
    pub to_revision: String,
    /// requires / implements / verifies / built_from / deployed_to
    pub kind: String,
    #[serde(default)]
    pub scope: String,
    pub basis: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub correlation_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub decided_at: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct ImpactEdgeResponse {
    pub edge: ImpactEdgeView,
    pub replayed: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct ImpactEdgeView {
    pub edge_id: String,
    pub project_id: String,
    pub from_revision: String,
    pub to_revision: String,
    pub kind: String,
    pub scope: String,
    pub basis: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ImpactEdgeRecord {
    pub edge_id: String,
    pub project_id: String,
    pub from_revision: String,
    pub to_revision: String,
    pub kind: ImpactEdgeKind,
    pub scope: String,
    pub basis: String,
}

impl ImpactEdgeRecord {
    pub fn view(&self) -> ImpactEdgeView {
        ImpactEdgeView {
            edge_id: self.edge_id.clone(),
            project_id: self.project_id.clone(),
            from_revision: self.from_revision.clone(),
            to_revision: self.to_revision.clone(),
            kind: self.kind.as_str().to_string(),
            scope: self.scope.clone(),
            basis: self.basis.clone(),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ImpactEdgeOutcome {
    pub edge: ImpactEdgeView,
    pub replayed: bool,
}
