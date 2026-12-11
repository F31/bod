//! PM02 变更影响预览（只读投影）。
//!
//! 本切片不登记依赖边：预览只按「工作包修订 → 交付跟踪项 → 目标」这条已有事实
//! 给出**候选影响面**，并明确写出「没有依赖边，范围可能不完整」。没有工作包修订、
//! 没有关联或没有可见目标时，结论只能是未知，不能写成「不受影响」。
use crate::delivery_api::TargetRef;
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ImpactPreviewQuery {
    pub company_id: String,
    pub project_id: String,
    pub work_package_revision: String,
    /// 可选：拿来比较的旧修订。只比较修订标识，不比较内容。
    pub compare_to: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct ImpactTargetView {
    pub tracking_id: String,
    pub target: TargetRef,
    /// 这条目标为什么出现在影响面里（工作包修订 + 关联依据）。
    pub basis: String,
    /// `changed` / `certain` / `possible` / `candidate`。
    pub status: String,
    /// 到达这条目标的边（人可读）；没有边时为空。
    #[serde(default)]
    pub via: Vec<String>,
    /// 需要复核的原因；当前没有逐修订验证事实时固定为「需要按新修订复核」。
    pub revalidation: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct ImpactPreviewView {
    pub project_id: String,
    pub work_package_revision: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub issue_uid: Option<String>,
    pub affected_targets: Vec<ImpactTargetView>,
    pub revalidation_targets: Vec<ImpactTargetView>,
    /// 成本估算依据。本仓没有按改动的成本事实源，固定为 unknown，不编一个数字。
    pub cost_basis: String,
    /// 范围不完整的明确原因；空数组才表示这次预览没有发现缺口。
    pub unknowns: Vec<String>,
    /// 新旧修订标识差异；请求没有给 `compare_to` 时为 None。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub revision_diff: Option<ImpactRevisionDiffView>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct ImpactRevisionDiffView {
    pub compare_to: String,
    pub spec_revision: Option<String>,
    pub acceptance_revision: Option<String>,
    pub spec_changed: bool,
    pub acceptance_changed: bool,
    pub note: String,
}
