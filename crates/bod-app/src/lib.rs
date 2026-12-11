//! bod-app：可信应用层。
//!
//! 边界（G-1）：依赖 bod-core，承载事务与 IO 端口；不得反向依赖 CLI（bod）或桌面壳（bod-desktop）。
//! P0 阶段只建立边界占位；命令入口、UnitOfWork 等在 D1 起按 spec delta 落地。

pub use bod_core as domain;

pub mod adapter_conformance;
pub mod archive_coordination;
pub mod artifact_acceptance;
pub mod audit_log;
pub mod authorization;
pub mod backoff;
pub mod bootstrap;
pub mod bottleneck;
pub mod budget_admission;
pub mod budget_dispatch_gate;
pub mod cancel_reconciliation;
pub mod canonical_json;
pub mod capability_dispatch;
pub mod capacity_evaluation;
pub mod cas;
pub mod catalog_upgrade;
pub mod claim_concurrency;
pub mod clarity_dialogue;
pub mod cleanup_recovery;
pub mod coding_integration;
pub mod collaboration_plan;
pub mod config;
pub mod conformance_report;
pub mod context_handoff;
/// 待决/接续的上下文引用（P2 任务 3.1 前置）：本版只登记与透传，不参与判定。
pub mod context_refs;
pub mod continuation_card;
pub mod control_api;
/// `bod coordination regroup` 的宿主侧实现：装配 → 研判 → 规划 → 提交。
pub mod coordination_command;
/// 一次协调运行的记录（P9 / v1.3.4 §16）。§16 的六项放行证据挂在这里。
pub mod coordination_run;
pub mod coverage_receipt;
pub mod decision_timeline;
pub mod deliverable_detail;
pub mod delivery_acceptance;
pub mod delivery_api;
pub mod delivery_attachment;
pub mod delivery_correction;
pub mod delivery_coverage;
pub mod delivery_delegation;
pub mod delivery_deploy_correction;
pub mod delivery_dispatch;
pub mod delivery_draft;
pub mod delivery_evidence;
pub mod delivery_idempotency;
pub mod delivery_link;
pub mod delivery_observation;
pub mod delivery_send;
pub mod delivery_source;
pub mod delivery_target_facts;
pub mod delivery_tracking;
pub mod delivery_verification;
pub mod delivery_write;
pub mod descriptor_schema;
pub mod desktop_lifecycle;
/// 诊断上传前的载荷预览与请求准备（切片 1 / 1.3）。只准备、不外发。
pub mod diagnostic_preview;
pub mod drill;
pub mod durable_process;
pub mod effect_reconciliation;
pub mod effect_recovery;
pub mod event_stream;
pub mod evidence_publication;
pub mod extension_sdk;
pub mod fake_executor;
pub mod fault_matrix;
pub mod feedback_knowledge;
pub mod file_upload_channel;
pub mod first_use;
pub mod git_commit_source;
pub mod handoff_drill;
pub mod handoff_event;
pub mod handoff_facts;
pub mod handoff_manifest;
pub mod handoff_package;
pub mod handoff_sample;
pub mod handoff_snapshot;
pub mod history_continuity;
pub mod host_api;
pub mod host_client;
pub mod host_guard;
pub mod host_handshake;
pub mod host_lease;
pub mod http_router;
pub mod impact_edges;
pub mod impact_preview;
pub mod impact_revalidation;
pub mod invocation;
pub mod isolation_check;
pub mod json_text;
pub mod lifecycle_recovery;
pub mod local_process;
pub mod maintenance;
pub mod management_api;
pub mod manager_transfer;
/// 材料处置三分开与影响预览（切片 1 / 1.4 / PRIV-T2）。只判定，不落库。
pub mod material_disposal;
/// 材料处置的 HTTP 面（1.4 / 1.5）：DTO、映射与鉴权后的 handler。
pub mod material_disposal_api;
pub mod membership;
pub mod merge_queue;
pub mod migration_safety;
pub mod mobile_control;
pub mod node_api;
pub mod node_gateway;
pub mod notification_channel;
pub mod observability;
pub mod observation_redaction;
pub mod openapi;
pub mod openspec_integration;
pub mod perf_probe;
pub mod protocol_reliability;
pub mod purpose_manifest;
pub mod readonly_api;
pub mod rebuild_precheck;
pub mod recovery_models;
pub mod release_acceptance;
pub mod release_governance;
pub mod release_operator;
pub mod remote_delegation;
pub mod remote_partition;
pub mod repository_host;
pub mod repository_identity;
pub mod resource_state;
pub mod resume_inspect;
pub mod retention_review;
pub mod runtime_verification;
pub mod scope_boundary;
pub mod staff_continuation;
pub mod stage_manifest;
pub mod store;
/// 宿主签发的主体凭据与短期会话令牌（ADR-0014）。
pub mod subject_credential;
pub mod takeover_intent;
pub mod takeover_review;
pub mod telemetry;
/// 测试夹具的临时目录：独占创建，避免 PID 复用时打开上一次运行留下的库。
#[cfg(test)]
pub(crate) mod test_support;
pub mod tier_command;
pub mod verification_registry;
pub mod wakeup;
pub mod workbench_ia;
pub mod workbench_projection;
pub mod workspace_safety;

pub use config::{
    BodConfig, ConfigError, LoadedConfig, explain, load_from_str, schema_text, validate_shape,
};

/// 应用层的稳定错误码前缀，供控制 API 与 CLI 统一映射。
pub const ERROR_PREFIX: &str = "BOD";

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reexports_domain() {
        let id = domain::DomainId::new("project-1");
        assert_eq!(id.as_str(), "project-1");
    }
}
