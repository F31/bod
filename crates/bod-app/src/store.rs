//! SQLite 持久化与 UnitOfWork（P0 D1 任务 2.6）。
//!
//! 本文件只保留**跨领域**的东西：迁移表、连接与事务的生命周期、错误类型、
//! 以及被多个领域共用的编码辅助。具体领域的读写分散在同名子模块里，
//! 每个子模块都通过 `impl SqliteStore` / `impl UnitOfWork` 扩展同一对类型
//! （Rust 允许 inherent impl 跨模块分布，私有字段对后代模块可见）。
//!
//! 边界：`Connection` 由结构体独占，不跨线程共享可变引用；异步层用有界写请求
//! 队列把命令送进单一写线程（§37.5）。不在事务内执行网络、Agent 或人工等待。

pub mod acceptance;
/// 产品统计开关与独立待发队列（PRIV-T1），与业务 Outbox 物理分离。
pub mod analytics;
mod artifact;
pub mod attachment;
pub mod audit;
pub mod bootstrap;
pub mod budget;
pub mod candidate_binding;
/// 待决/接续的上下文引用（P2 任务 3.1 前置）：追加式，本版不参与判定。
pub mod context_refs;
/// 协调运行记录的读写（追加式，无 update/delete）。
pub mod coordination;
/// 任务研判的事实装配端口（只读：持 `&Connection`，不写库、不产生审计）。
pub mod coordination_facts;
pub mod delivery;
/// 部署纠正意图的受理与读回（P11 2.2）：库层拦不了的三件事在这里判。
pub mod deploy_correction;
/// 制品分发意图、授权、旧行回填、受理/重验与版本投影（P10 1.2—2.3）。
pub mod dispatch;
pub mod execution;
pub mod facts;
pub mod file_upload;
/// 缺口（`coordination_gaps`）的读写：同键只前进、关闭必须带依据、终态不回头。
pub mod gaps;
pub mod generations;
pub mod git_source;
pub mod governance;
/// 写宿主世代（切片 1 / ADR-0011）：`host_runtime` 一行一个 Company。
pub mod host;
pub mod impact;
pub mod impact_edge;
pub mod maintenance;
/// 材料处置三分开的装配与写入（切片 1 / 1.4 / PRIV-T2）。
pub mod material_disposal;
pub mod membership;
pub mod merge_binding;
pub mod merge_queue;
pub mod node_gateway;
pub mod project;
pub mod queue;
pub mod read_port;
pub mod release_operator;
pub mod repository;
pub mod retention;
pub mod revoke;
pub mod rows;
pub mod signoff;
pub mod subject;
pub mod tiers;

#[cfg(test)]
mod tests;

use crate::audit_log::{AuditAction, AuditDecision, AuditEvent, AuditRecord};
use crate::config::BodConfig;
use crate::coverage_receipt::VerificationConclusion;
use crate::delivery_idempotency::{IdempotencyError, Receipt, Replay, ResultKind, classify};
use crate::delivery_link::{AppendLinkCommand, LinkOutcome, NormalizedTarget, WorkPackageLink};
use crate::delivery_source::{
    COMMAND_IMPORT_SOURCE, ImportOutcome, ImportSourceCommand, LinkedSource, SourceError,
    SourceIdentity, SourceResolution,
};
use crate::delivery_tracking::{
    DeliveryError, ObservationKind, ObservationRow, TargetRow, TrackingRow, TrackingState,
    TrackingView, evidence_stamps, project_target, verification_conclusion,
};
use crate::domain::artifact::{
    AcceptanceBinding, AcceptanceDecision, AcceptanceRecord, Artifact, ArtifactKind,
    ArtifactRevision, ArtifactVisibility, DependencyKind, Digest, DigestAlgorithm,
    RevisionDependency, StorageRef, VerificationRecord, VerificationState, Waiver,
    WorkPackageState,
};
use crate::domain::budget::{
    BudgetLimit, BudgetScopeKind, BudgetUsage, Dimension, LedgerEntry, LedgerEntryKind, Measure,
    Reservation, ReservationState,
};
use crate::domain::execution::{
    AdapterDescriptor, EvidenceLevel, EvidenceSource, ExecutionState, InvocationRecord, MatrixRow,
    ObservationCursor, ObservationEnvelope, ObservationType, ProbeReport, SupportLevel,
};
use crate::domain::model::{
    AcceptanceCriteria, Assignment, Grant, Issue, IssueKind, IssueSpec, Owner, OwnerKind,
    Permission, Phase, RepositoryContext, ResourceMeta, ResourceStatus, Scope,
};
use crate::domain::queue::{EffectStatus, OutboxDelivery, QueueState, WakeReceipt, WorkQueueEntry};
use crate::domain::{DenialReason, DomainId, Version};
use crate::handoff_event::{HandoffAcceptanceRow, HandoffEventRow};
use crate::handoff_snapshot::HandoffSnapshotRow;
use crate::manager_transfer::{AppointmentRow, ManagementCommandRow, ScopeHeadRow};
use crate::recovery_models::{
    BackupRecord, BackupStatus, CaseState, CleanupAbandon, CleanupRequest, CleanupState,
    CleanupTargetKind, MigrationRecord, MigrationRisk, ReconciliationCase, RevisionPin,
};
use crate::takeover_intent::TakeoverIntentRow;
use crate::takeover_review::{CheckpointRow, ConfirmationRow, InvocationFactRow};
use rusqlite::{Connection, OpenFlags, OptionalExtension, params};
use std::fmt;
use std::fs;
use std::path::{Path, PathBuf};

// 外部只认识 `crate::store::X` 这几条路径。行结构搬进 `rows` 之后在这里重新导出，
// 调用方不必知道它们被放到了哪个文件——重构不改变对外形状。
pub use rows::{
    AppendedRevision, ConfirmedCandidate, CoreRowCounts, DecisionBodyRow, DisputeRow, GrantFactRow,
    HierarchyRow, LeaseFactRow, ManifestBodyRow, OrgMetadataRow, ProposedCandidate,
    RegisteredSource, RevisionBodyRow,
};

/// 有序迁移列表。001 为 D1 领域表，002 为 D2 队列/outbox，003 为 D3 预算，
/// 004 为 D4 执行协议，005 为 D5 成果/修订/接受，006 为 D6 恢复与清理，
/// 007 为 P2 交接快照，008 为 P2 交接事件与接受，009 为 P2 接管意图，
/// 010 为 P2 管理委任/作用域头/命令审计，011 为 P2 检查点与接管确认，
/// 012 为 P2 历史争议与接受五元组冻结，013 为 P2 专项边界层级与组织元数据，
/// 014 为 decisions 不可变 trigger（P2 3.4 加固），015 为业务审计事件（CR-002），
/// 016 为 §11 交付跟踪（P8 3.1：跟踪项/目标/追加式观察）；
/// 017 为来源身份（P8 3.2：五元组/候选/追加式修订）；
/// 018 为去重语义（P8 3.3：命令回执/来源关系）；
/// 019 为关联追加（P8 3.4：内部工作包关联；目标关联与版本推进复用 016 的表与列）；
/// 020 为授权事实（P8 3.6 B1：项目成员/客户绑定/发布操作人/撤权修订）。
/// 057 为切片 1 写宿主世代（`host_runtime`，ADR-0011）。
/// 新增迁移只能追加，不可原地改写（§33.7）。
/// P7 基准统一页缓存：负数按 KiB 解释，64 MiB；避免依赖 SQLite 默认 2 MiB。
const BENCH_CACHE_SIZE_KIB: i64 = 65_536;

const MIGRATIONS: &[&str] = &[
    include_str!("../migrations/001_initial.sql"),
    include_str!("../migrations/002_queue.sql"),
    include_str!("../migrations/003_budget.sql"),
    include_str!("../migrations/004_execution.sql"),
    include_str!("../migrations/005_artifacts.sql"),
    include_str!("../migrations/006_recovery.sql"),
    include_str!("../migrations/007_handoff.sql"),
    include_str!("../migrations/008_handoff_events.sql"),
    include_str!("../migrations/009_takeover.sql"),
    include_str!("../migrations/010_management.sql"),
    include_str!("../migrations/011_handover_review.sql"),
    include_str!("../migrations/012_history_disputes.sql"),
    include_str!("../migrations/013_scope_org.sql"),
    include_str!("../migrations/014_history_triggers.sql"),
    include_str!("../migrations/015_audit.sql"),
    include_str!("../migrations/016_delivery_tracking.sql"),
    include_str!("../migrations/017_delivery_sources.sql"),
    include_str!("../migrations/018_delivery_idempotency.sql"),
    include_str!("../migrations/019_delivery_links.sql"),
    include_str!("../migrations/020_stage_facts.sql"),
    include_str!("../migrations/022_delivery_drafts.sql"),
    include_str!("../migrations/023_delivery_send_intents.sql"),
    include_str!("../migrations/024_delivery_corrections.sql"),
    include_str!("../migrations/025_observation_delegations.sql"),
    include_str!("../migrations/026_send_intent_binding.sql"),
    include_str!("../migrations/027_dispatch_authorization.sql"),
    include_str!("../migrations/028_coordination_runs.sql"),
    include_str!("../migrations/029_coordination_gaps.sql"),
    include_str!("../migrations/030_organization_generations.sql"),
    include_str!("../migrations/031_delivery_dispatches.sql"),
    include_str!("../migrations/032_delivery_deploy_corrections.sql"),
    include_str!("../migrations/033_delivery_dispatch_reviews.sql"),
    include_str!("../migrations/034_budget_outbox_scope.sql"),
    include_str!("../migrations/035_cleanup_outbox_scope.sql"),
    include_str!("../migrations/036_merge_queue.sql"),
    include_str!("../migrations/037_merge_queue_claims.sql"),
    include_str!("../migrations/038_merge_queue_observations.sql"),
    include_str!("../migrations/039_delivery_candidate_bindings.sql"),
    include_str!("../migrations/040_verification_record_order.sql"),
    include_str!("../migrations/041_verification_scope_guard.sql"),
    include_str!("../migrations/042_repository_registry.sql"),
    include_str!("../migrations/043_merge_repository_bindings.sql"),
    include_str!("../migrations/044_file_upload_channel.sql"),
    include_str!("../migrations/045_merge_queue_git_inspections.sql"),
    include_str!("../migrations/046_merge_queue_tree_checks.sql"),
    include_str!("../migrations/047_merge_queue_host_checks.sql"),
    include_str!("../migrations/048_merge_queue_ref_updates.sql"),
    include_str!("../migrations/049_merge_queue_acceptances.sql"),
    include_str!("../migrations/050_merge_queue_legacy_withdrawals.sql"),
    include_str!("../migrations/051_plan_revisions.sql"),
    include_str!("../migrations/052_merge_queue_consumptions.sql"),
    include_str!("../migrations/053_merge_queue_rebuilds.sql"),
    include_str!("../migrations/054_merge_queue_verifications.sql"),
    include_str!("../migrations/055_merge_queue_artifact_acceptances.sql"),
    include_str!("../migrations/056_merge_queue_ticket_redemptions.sql"),
    include_str!("../migrations/057_host_runtime.sql"),
    include_str!("../migrations/058_analytics_privacy.sql"),
    include_str!("../migrations/059_material_disposal.sql"),
    include_str!("../migrations/060_material_disposal_receipt.sql"),
    include_str!("../migrations/061_delivery_signoffs.sql"),
    include_str!("../migrations/062_delivery_rejections.sql"),
    include_str!("../migrations/063_delivery_context_refs.sql"),
    include_str!("../migrations/064_subject_credentials.sql"),
    include_str!("../migrations/065_delivery_observation_semantics.sql"),
    include_str!("../migrations/066_delivery_acceptance_receipts.sql"),
    include_str!("../migrations/067_material_attachments.sql"),
    include_str!("../migrations/068_observation_delegation_authority.sql"),
    include_str!("../migrations/069_impact_dependency_edges.sql"),
    include_str!("../migrations/070_material_exported_copies.sql"),
    include_str!("../migrations/071_backup_retention.sql"),
    include_str!("../migrations/072_node_gateway.sql"),
];

/// 与 `MIGRATIONS` 一一对应的文件名，供迁移登记与 checksum 校验使用。
pub const MIGRATION_NAMES: &[&str] = &[
    "001_initial.sql",
    "002_queue.sql",
    "003_budget.sql",
    "004_execution.sql",
    "005_artifacts.sql",
    "006_recovery.sql",
    "007_handoff.sql",
    "008_handoff_events.sql",
    "009_takeover.sql",
    "010_management.sql",
    "011_handover_review.sql",
    "012_history_disputes.sql",
    "013_scope_org.sql",
    "014_history_triggers.sql",
    "015_audit.sql",
    "016_delivery_tracking.sql",
    "017_delivery_sources.sql",
    "018_delivery_idempotency.sql",
    "019_delivery_links.sql",
    "020_stage_facts.sql",
    // 021 曾计划给 p9 的缺口与代次，已作废：它低于已应用的 022—026，
    // 新写会在既有库上乱序应用（`MIGRATIONS` 是硬编码升序数组，`migration-check` 不查顺序）。
    // 缺口与代次改用 029/030，见 028 的注释与 p9 design D11。
    "022_delivery_drafts.sql",
    "023_delivery_send_intents.sql",
    "024_delivery_corrections.sql",
    "025_observation_delegations.sql",
    // 026 是「意图 → 目标」的一对一绑定表：加列不幂等，只能另建表（判据见 017）。
    "026_send_intent_binding.sql",
    // 027 是 P10 1.3：负责人 + 通道策略 + 目标授予 + 逐次批准。
    "027_dispatch_authorization.sql",
    // 028 是一次协调运行的记录（v1.3.4 §16）。
    "028_coordination_runs.sql",
    // 029 是缺口（待办对象）的身份与五态。030 留给组织代次 + 档位（同事务成对写入）。
    "029_coordination_gaps.sql",
    // 030 是组织代次与包侧档位（D7/D16）。组级行与包侧行必须同事务成对写入，故同一脚本。
    "030_organization_generations.sql",
    // 031 是 P10 1.2 分发意图。授权三表在 027。
    "031_delivery_dispatches.sql",
    // 032 是 P11 2.1 部署纠正意图（T05 / MP-T6）。
    "032_delivery_deploy_corrections.sql",
    // 033 是 P10 2.2 出站前重验状态（加列不幂等，只能另建表）。
    "033_delivery_dispatch_reviews.sql",
    "034_budget_outbox_scope.sql",
    "035_cleanup_outbox_scope.sql",
    "036_merge_queue.sql",
    "037_merge_queue_claims.sql",
    "038_merge_queue_observations.sql",
    "039_delivery_candidate_bindings.sql",
    "040_verification_record_order.sql",
    "041_verification_scope_guard.sql",
    "042_repository_registry.sql",
    "043_merge_repository_bindings.sql",
    "044_file_upload_channel.sql",
    "045_merge_queue_git_inspections.sql",
    "046_merge_queue_tree_checks.sql",
    "047_merge_queue_host_checks.sql",
    "048_merge_queue_ref_updates.sql",
    "049_merge_queue_acceptances.sql",
    "050_merge_queue_legacy_withdrawals.sql",
    "051_plan_revisions.sql",
    "052_merge_queue_consumptions.sql",
    "053_merge_queue_rebuilds.sql",
    "054_merge_queue_verifications.sql",
    "055_merge_queue_artifact_acceptances.sql",
    "056_merge_queue_ticket_redemptions.sql",
    // 057 是切片 1 写宿主世代：锁文件在库外，本表一行一个 Company 的 epoch。
    "057_host_runtime.sql",
    "058_analytics_privacy.sql",
    // 059 是切片 1 / PRIV-T2：材料处置三分开的台账与追加式约束。
    "059_material_disposal.sql",
    // 060 是任务 1.5：处置回执（逐项四态 + 待核对）与恢复批水位。
    "060_material_disposal_receipt.sql",
    // 061 是任务 1.8 ①：设备签署落库（绑定修订与摘要，追加式，不写 manifests）。
    "061_delivery_signoffs.sql",
    "062_delivery_rejections.sql",
    // 063 是 P2 任务 3.1：待决/接续的上下文引用前置（追加式，本版不参与判定）。
    "063_delivery_context_refs.sql",
    "064_subject_credentials.sql",
    "065_delivery_observation_semantics.sql",
    "066_delivery_acceptance_receipts.sql",
    "067_material_attachments.sql",
    "068_observation_delegation_authority.sql",
    "069_impact_dependency_edges.sql",
    "070_material_exported_copies.sql",
    "071_backup_retention.sql",
    "072_node_gateway.sql",
];

/// 已编译进二进制的迁移脚本（文件名 → SQL 正文）。
pub fn migration_sources() -> impl Iterator<Item = (&'static str, &'static str)> {
    MIGRATION_NAMES
        .iter()
        .copied()
        .zip(MIGRATIONS.iter().copied())
}

/// 唯一约束冲突：并发下「先查后插」输的那一方，靠它改成返回已有行。
fn is_unique_violation(err: &rusqlite::Error) -> bool {
    matches!(
        err,
        rusqlite::Error::SqliteFailure(failure, _)
            if failure.code == rusqlite::ErrorCode::ConstraintViolation
    )
}

#[derive(Debug)]
pub enum StoreError {
    Io(std::io::Error),
    Sql(rusqlite::Error),
    Pragma(&'static str),
    VersionConflict {
        current: Version,
    },
    /// 外部 usage_key 已入账：同一实际用量只记一次（I-35）。
    DuplicateUsageKey {
        usage_key: String,
    },
    /// 审计事件未通过落库前校验（字段为空、决策与原因不一致、含凭据形态）。
    /// 单独一档而不是塞进 `Sql`：这是调用方的编程或安全问题，不是数据库故障。
    Audit(crate::audit_log::AuditRejection),
    /// 交付跟踪的读写出错：表外取值、跨跟踪项引用目标、人工补证缺备注。
    /// 同样单独一档——这些是数据或调用方错误，重试没有意义。
    Delivery(crate::delivery_tracking::DeliveryError),
    /// 来源身份/候选/修订的校验错误：五元组不成立、候选已裁决、跨项目引用。
    /// 与 `Delivery` 分开：它的错误信息要指向「身份」而不是「覆盖结论」。
    Source(crate::delivery_source::SourceError),
    /// 幂等键冲突或回执不可读（3.3）。单独一档：它的处置方式是「换键」或「查回执」，
    /// 不是重试——重试同一个键只会得到同一个答案。
    Idempotency(IdempotencyError),
    /// 关联追加的拒绝原因（3.4）：引用没给/给了两个、期望版本不一致、跟踪项已关闭。
    /// 与 `Delivery` 分开：这些错误的处置是「改请求」或「按当前版本重提」，
    /// 而不是去补证据。
    Link(crate::delivery_link::LinkError),
    /// 观察登记的拒绝原因（7.5.3.3）：缺业务时间、时间不是 RFC 3339、
    /// 声称连接器却不给来源修订。
    /// 与 `Delivery` 分开：这几条都是**入口层**的规则，处置是「改请求」，
    /// 而 `Delivery` 那一档多半指向库里的数据或判定。
    Observation(crate::delivery_observation::ObservationError),
    /// 草稿装配的拒绝原因（7.5.3.4）：缺用途/收件人、没有可重验的证据修订。
    /// 与 `Delivery` 分开：这些是入口层的规则，处置是「改请求」或「先补观察」。
    Draft(crate::delivery_draft::DraftError),
    /// 发送受理/出站重验/对账的拒绝原因（7.5.3.5）。这些错误都会改变状态或提示改请求，
    /// 不是故障：重试同一个请求既不会让证据变新，也不会让主体变成发布操作人。
    Send(crate::delivery_send::SendError),
    /// 更正对象的入口校验（7.2.1）：缺原因、操作与替代答复不匹配、被更正记录不存在。
    /// 这些拒绝不改变状态，重试同一个请求只会得到同一个答案。
    Correction(crate::delivery_correction::CorrectionError),
    /// 持续观察委任的拒绝原因（7.3）：六要素缺失、主体被撤权、委任不在生效态。
    Delegation(crate::delivery_delegation::DelegationError),
    /// 授权事实取不到（3.6 B1/B2）。**单独一档**：它的处置是「报故障」，
    /// 不是「当成没有事实」——降级为全可见或全不可见都是把故障伪装成权限。
    Facts(facts::StageFactsError),
    /// 撤权命令不成立（缺公司、缺主体、缺操作者）。与 `Sql` 分开：这些是调用方
    /// 的错误，重试同一个请求只会得到同一个答案。
    Revocation(revoke::RevocationError),
    /// 缺口的转换不成立（P9 / 1.5）：键不存在、关闭没给证据修订、终态倒退、自指取代。
    /// 与 `Sql` 分开的理由同上——这些都要「改请求」而不是「重试」。
    Gap(gaps::GapError),
    /// 组织代次的提交被拒（P9 / 1.8）：代次过期、缺口不存在、同缺口差量不同、包不属于该项目。
    ///
    /// 与 `Gap` 分开：代次拒绝的处置是「重读当前代次后重规划」，而不是去补证据。
    Generation(generations::GenerationError),
    /// 研判事实装配失败（P9 4.2 提交前重验授权时读 `grants` / `authorization_revocations`）。
    ///
    /// 与 `Facts`（§8.1 的授权事实）分开：两者读的表不同、可用性也不同——
    /// 把两者合成一档，排障时「哪一组读不出来」就被抹掉了。
    /// 与 `Facts` 一样属于**读不到**而非**被拒**：`as_code` 有码是为了对外报 503 并指出
    /// 是哪一组；"这次提交算不算被拒"由 `generations::is_rejection` 单独判，不看有没有码。
    CoordinationFacts(coordination_facts::CoordinationFactsError),
    /// 协调运行记录写不成（P9 4.4）：分支与规划调用次数矛盾、被拒却没写原因、
    /// 同一 `run_id` 重复登记。
    ///
    /// 与 `Generation` 分开：`Generation` 是**差量**不成立（重读事实后重规划即可），
    /// 这里是**记录**不成立（改 `run_id` 或改调用方自己声明的分支）。
    /// 混成一档会让「运行记录写错了」看起来像「这次改组被拒」。
    ///
    /// 用 `Box`：`RunError::Store(StoreError)` 与 `StoreError::CoordinationRun(RunError)`
    /// 互指，不装箱就是无穷大的类型。
    CoordinationRun(Box<crate::coordination_run::RunError>),
    /// 分发意图的入口拒绝（P10 1.2）：未声明通道、绑定字段为空、目标不存在。
    ///
    /// 与 `Send` 分开：发送是答复草稿，分发是制品落到目的地。合成一档会让
    /// MP-T4 的错投注入看起来像「发信失败」。
    Dispatch(crate::delivery_dispatch::DispatchError),
    /// 部署纠正的入口拒绝（P11 2.2 / T05）：原动作不存在或结果未知、通道策略缺失/停用、
    /// 授予不生效或对不上、批准跨授予借用、同幂等键复用于不同内容。
    ///
    /// 与 `Dispatch` 分开：拒完之后要做的动作不同——分发被拒是「补授权再受理」，
    /// 纠正被拒常常是「先去对账，什么都别发」。合成一档，排障时会把「未知」读成「没授权」。
    DeployCorrection(crate::delivery_deploy_correction::DeployCorrectionError),
    /// 计算档位的写入被拒（P9 5.2 / §4.1）：结论待决、非待决却没有档位、
    /// 依据缺触发事实或观察窗口、该工作包没有档位行。
    ///
    /// 与 `Generation` 分开：代次拒绝的处置是「重读当前代次后重规划」，档位拒绝的处置是
    /// 「补齐依据」或「先确认该包有档位行」——合成一档，排障时就看不出该补哪一样。
    Tier(tiers::TierError),
    /// 本地 Git 提交来源被拒（resume-scope 2.1）：连接未登记/已撤销、非项目成员、
    /// 对象缺失或不是提交。与 `Source` 分开：那一档是五元组形态，这里是连接器读取与授权。
    GitSource(crate::git_commit_source::GitCommitSourceError),
    /// 本地文件上传被拒（resume-scope 2.2）：渠道未登记/已撤销、非发布操作人、
    /// 结果未知不得重发。与 `Send` 分开：发送是受理意图，这里是真实外调。
    FileUpload(crate::file_upload_channel::FileUploadError),
    /// 只读挂载的目标文件不存在。
    ///
    /// **单独一档且必须报错**：`Connection::open` 会顺手建出一个空库并跑完迁移，
    /// 于是「路径写错」看起来像「库里没数据」——控制面读到的将是空事实，
    /// 每个请求都变成 404，而运维会去查权限。代价是把这类配置错误变成启动失败。
    MissingDatabase(PathBuf),
    /// 项目成员登记/停用被拒（切片 1 / 2.1）：缺管理资格或命令字段不成立。
    ///
    /// 与 `Revocation` 分开：那一档是公司级四清的入口校验，这里是单个项目的成员行。
    Membership(crate::membership::MembershipError),
    /// 发布操作人登记/停用被拒（切片 1 / 2.2）：缺公司范围管理资格或命令字段不成立。
    ///
    /// 与 `Membership` 分开：成员行按项目，发布操作人按公司；合成一档会把
    /// 「这个项目没资格」读成「这家公司发不了」。
    ReleaseOperator(crate::release_operator::ReleaseOperatorError),
    /// 交付写路径的成员资格拒绝（切片 1 / 2.3）：`access_record` 的三档码。
    ///
    /// 与 `Membership` 分开：那一档是登记/停用成员命令本身，这里是已经用成员
    /// 资格去挡导入/关联/观察/草稿。合成一档会把「谁能改名单」读成「谁能写交付」。
    Access(crate::authorization::RecordRejection),
    /// 冷启动授权被拒（切片 1 / 5.3 前置）：公司已有生效管理者、主体为空。
    ///
    /// 与 `Membership` 分开：那一档改的是成员名单，这一档改的是**管理权本身**。
    /// 合成一档会让「第一个管理者怎么来」再次失去自己的错误码。
    Bootstrap(crate::bootstrap::BootstrapError),
    /// 材料处置命令不成立（切片 1 / 1.4 / PRIV-T2）：缺字段、材料/引用/授予不存在。
    ///
    /// **不是「删除被门禁拒绝」**：那是正常结果（`outcome = refused`），走返回值
    /// 而不是错误。混在一起会让「删不掉」看起来像「这次请求写错了」。
    Disposal(material_disposal::DisposalError),
    /// 设备签署写不成（切片 1 / 任务 1.8 ①）：缺字段、签署标识或回执重复、修订号不合法。
    ///
    /// 与 `Sql` 分开：重复回执是**调用方**的重放/双写，处置是「查回执」或「换键」，
    /// 不是去查磁盘。混进 `Sql` 会让一次重放看起来像数据库坏了。
    Signoff(signoff::SignoffError),
    /// 上下文引用写不成（P2 任务 3.1 前置）：缺字段、主体类型不认识、版本不合法、
    /// 五项全空、同一标识重复登记。
    ///
    /// 与 `Sql` 分开：这些都是**调用方**的形态错误，处置是「改请求」或「换标识」，
    /// 不是去查磁盘。混进 `Sql` 会让一次重放看起来像数据库坏了。
    ContextRefs(context_refs::ContextRefError),
}

impl StoreError {
    /// 稳定错误码。**只对「请求被拒」这类变体有码**，故障类（IO/SQL/pragma）返回 `None`。
    ///
    /// 不给故障编一个看起来可分支的码：一旦 `SQLITE_BUSY` 也有稳定码，调用方就会
    /// 按码分支，把「重试可能有用」和「改请求才有用」混成一件事。
    pub fn as_code(&self) -> Option<&'static str> {
        match self {
            Self::Delivery(err) => Some(err.code()),
            Self::Source(err) => Some(err.code()),
            Self::Idempotency(err) => Some(err.code()),
            Self::Link(err) => Some(err.code()),
            Self::Observation(err) => Some(err.code()),
            Self::Draft(err) => Some(err.code()),
            Self::Send(err) => Some(err.code()),
            Self::Correction(err) => Some(err.code()),
            Self::Delegation(err) => Some(err.code()),
            Self::Gap(err) => Some(err.code()),
            Self::Generation(err) => Some(err.code()),
            Self::Dispatch(err) => Some(err.code()),
            Self::DeployCorrection(err) => Some(err.code()),
            Self::Tier(err) => Some(err.code()),
            Self::GitSource(err) => Some(err.code()),
            Self::FileUpload(err) => Some(err.code()),
            Self::Facts(err) => Some(err.as_code()),
            Self::CoordinationFacts(err) => Some(err.as_code()),
            Self::CoordinationRun(err) => Some(err.code()),
            Self::Membership(err) => Some(err.as_code()),
            Self::ReleaseOperator(err) => Some(err.as_code()),
            Self::Access(err) => Some(err.as_code()),
            Self::Bootstrap(err) => Some(err.as_code()),
            Self::Disposal(err) => Some(err.code()),
            Self::Signoff(err) => Some(err.code()),
            Self::ContextRefs(err) => Some(err.code()),
            Self::Io(_)
            | Self::Sql(_)
            | Self::Pragma(_)
            | Self::VersionConflict { .. }
            | Self::DuplicateUsageKey { .. }
            | Self::Audit(_)
            | Self::Revocation(_)
            | Self::MissingDatabase(_) => None,
        }
    }

    /// 拒绝原因（人可读），与 [`as_code`](Self::as_code) 同集：有码才有原因。
    ///
    /// 为什么不直接用 `Display`：后者带「关联追加失败:」这类面向人的前缀，
    /// 审计的 `reason` 要回答的是「为什么被拒」，前缀会把同一件事说两遍
    /// （动作已经写在 `action` 列上）。两者同集不是巧合——「有稳定码」就是
    /// 「这是一次业务拒绝」的判据，故障类错误不该被记成 `denied`。
    pub fn rejection_reason(&self) -> Option<String> {
        match self {
            Self::Delivery(err) => Some(err.explain()),
            Self::Source(err) => Some(err.explain()),
            Self::Idempotency(err) => Some(err.explain()),
            Self::Link(err) => Some(err.explain()),
            Self::Observation(err) => Some(err.explain()),
            Self::Draft(err) => Some(err.explain()),
            Self::Send(err) => Some(err.explain()),
            Self::Correction(err) => Some(err.explain()),
            Self::Delegation(err) => Some(err.explain()),
            Self::Gap(err) => Some(err.explain()),
            Self::Generation(err) => Some(err.explain()),
            Self::Dispatch(err) => Some(err.explain()),
            Self::DeployCorrection(err) => Some(err.explain()),
            Self::Tier(err) => Some(err.explain()),
            Self::GitSource(err) => Some(err.explain()),
            Self::FileUpload(err) => Some(err.explain()),
            Self::Facts(err) => Some(err.explain()),
            Self::CoordinationFacts(err) => Some(err.explain()),
            Self::CoordinationRun(err) => Some(err.explain()),
            Self::Membership(err) => Some(err.explain().to_string()),
            Self::ReleaseOperator(err) => Some(err.explain().to_string()),
            Self::Access(err) => Some(err.message().to_string()),
            Self::Bootstrap(err) => Some(err.explain()),
            Self::Disposal(err) => Some(err.explain()),
            Self::Signoff(err) => Some(err.explain()),
            Self::ContextRefs(err) => Some(err.explain()),
            Self::Io(_)
            | Self::Sql(_)
            | Self::Pragma(_)
            | Self::VersionConflict { .. }
            | Self::DuplicateUsageKey { .. }
            | Self::Audit(_)
            | Self::Revocation(_)
            | Self::MissingDatabase(_) => None,
        }
    }
}

impl fmt::Display for StoreError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Io(err) => write!(f, "存储 IO 失败: {err}"),
            Self::Sql(err) => write!(f, "SQLite 失败: {err}"),
            Self::Pragma(name) => write!(f, "SQLite pragma 校验失败: {name}"),
            Self::VersionConflict { current } => {
                write!(f, "资源版本冲突，当前版本 {}", current.0)
            }
            Self::DuplicateUsageKey { usage_key } => {
                write!(f, "usage_key 已入账，重复上报被去重: {usage_key}")
            }
            Self::Audit(rejection) => write!(f, "审计事件被拒绝: {}", rejection.explain()),
            Self::Delivery(err) => write!(f, "交付跟踪失败: {}", err.explain()),
            Self::Source(err) => write!(f, "来源身份失败: {}", err.explain()),
            Self::Idempotency(err) => write!(f, "幂等键冲突: {}", err.explain()),
            Self::Link(err) => write!(f, "关联追加失败: {}", err.explain()),
            Self::Observation(err) => write!(f, "观察登记失败: {}", err.explain()),
            Self::Draft(err) => write!(f, "草稿装配失败: {}", err.explain()),
            Self::Send(err) => write!(f, "发送失败: {}", err.explain()),
            Self::Correction(err) => write!(f, "更正登记失败: {}", err.explain()),
            Self::Delegation(err) => write!(f, "持续观察委任失败: {}", err.explain()),
            Self::Facts(err) => write!(f, "授权事实装配失败: {}", err.explain()),
            Self::Revocation(err) => write!(f, "撤权命令不成立: {}", err.explain()),
            Self::Gap(err) => write!(f, "缺口转换被拒: {}", err.explain()),
            Self::Generation(err) => write!(f, "组织代次提交被拒: {}", err.explain()),
            Self::Dispatch(err) => write!(f, "分发意图被拒: {}", err.explain()),
            Self::DeployCorrection(err) => write!(f, "部署纠正被拒: {}", err.explain()),
            Self::Tier(err) => write!(f, "计算档位写入被拒: {}", err.explain()),
            Self::GitSource(err) => write!(f, "Git 提交来源被拒: {}", err.explain()),
            Self::FileUpload(err) => write!(f, "文件上传被拒: {}", err.explain()),
            Self::Membership(err) => write!(f, "项目成员写入被拒: {}", err.explain()),
            Self::ReleaseOperator(err) => write!(f, "发布操作人写入被拒: {}", err.explain()),
            Self::Access(err) => write!(f, "交付写入被拒: {}", err.message()),
            Self::Bootstrap(err) => write!(f, "冷启动授权被拒: {}", err.explain()),
            Self::Disposal(err) => write!(f, "材料处置被拒: {}", err.explain()),
            Self::Signoff(err) => write!(f, "设备签署写入被拒: {}", err.explain()),
            Self::ContextRefs(err) => write!(f, "上下文引用写入被拒: {}", err.explain()),
            Self::CoordinationFacts(err) => write!(f, "研判事实装配失败: {}", err.explain()),
            Self::CoordinationRun(err) => write!(f, "协调运行记录被拒: {}", err.explain()),
            Self::MissingDatabase(path) => write!(
                f,
                "数据库文件不存在: {}（只读挂载不创建库，也不跑迁移）",
                path.display()
            ),
        }
    }
}

impl std::error::Error for StoreError {}

impl From<std::io::Error> for StoreError {
    fn from(value: std::io::Error) -> Self {
        Self::Io(value)
    }
}

impl From<rusqlite::Error> for StoreError {
    fn from(value: rusqlite::Error) -> Self {
        Self::Sql(value)
    }
}

impl From<crate::delivery_tracking::DeliveryError> for StoreError {
    fn from(value: crate::delivery_tracking::DeliveryError) -> Self {
        Self::Delivery(value)
    }
}

impl From<crate::delivery_source::SourceError> for StoreError {
    fn from(value: crate::delivery_source::SourceError) -> Self {
        Self::Source(value)
    }
}

impl From<IdempotencyError> for StoreError {
    fn from(value: IdempotencyError) -> Self {
        Self::Idempotency(value)
    }
}

impl From<crate::delivery_link::LinkError> for StoreError {
    fn from(value: crate::delivery_link::LinkError) -> Self {
        Self::Link(value)
    }
}

impl From<crate::delivery_observation::ObservationError> for StoreError {
    fn from(value: crate::delivery_observation::ObservationError) -> Self {
        Self::Observation(value)
    }
}

impl From<crate::delivery_draft::DraftError> for StoreError {
    fn from(value: crate::delivery_draft::DraftError) -> Self {
        Self::Draft(value)
    }
}

impl From<crate::delivery_send::SendError> for StoreError {
    fn from(value: crate::delivery_send::SendError) -> Self {
        Self::Send(value)
    }
}

impl From<crate::delivery_correction::CorrectionError> for StoreError {
    fn from(value: crate::delivery_correction::CorrectionError) -> Self {
        Self::Correction(value)
    }
}

impl From<crate::delivery_delegation::DelegationError> for StoreError {
    fn from(value: crate::delivery_delegation::DelegationError) -> Self {
        Self::Delegation(value)
    }
}

impl From<facts::StageFactsError> for StoreError {
    fn from(value: facts::StageFactsError) -> Self {
        Self::Facts(value)
    }
}

impl From<coordination_facts::CoordinationFactsError> for StoreError {
    fn from(value: coordination_facts::CoordinationFactsError) -> Self {
        Self::CoordinationFacts(value)
    }
}

impl From<crate::coordination_run::RunError> for StoreError {
    fn from(value: crate::coordination_run::RunError) -> Self {
        Self::CoordinationRun(Box::new(value))
    }
}

impl From<revoke::RevocationError> for StoreError {
    fn from(value: revoke::RevocationError) -> Self {
        Self::Revocation(value)
    }
}

impl From<crate::git_commit_source::GitCommitSourceError> for StoreError {
    fn from(value: crate::git_commit_source::GitCommitSourceError) -> Self {
        Self::GitSource(value)
    }
}

impl From<crate::file_upload_channel::FileUploadError> for StoreError {
    fn from(value: crate::file_upload_channel::FileUploadError) -> Self {
        Self::FileUpload(value)
    }
}

impl From<crate::membership::MembershipError> for StoreError {
    fn from(value: crate::membership::MembershipError) -> Self {
        Self::Membership(value)
    }
}

impl From<crate::release_operator::ReleaseOperatorError> for StoreError {
    fn from(value: crate::release_operator::ReleaseOperatorError) -> Self {
        Self::ReleaseOperator(value)
    }
}

impl From<crate::bootstrap::BootstrapError> for StoreError {
    fn from(value: crate::bootstrap::BootstrapError) -> Self {
        Self::Bootstrap(value)
    }
}
impl From<material_disposal::DisposalError> for StoreError {
    fn from(value: material_disposal::DisposalError) -> Self {
        Self::Disposal(value)
    }
}
impl From<signoff::SignoffError> for StoreError {
    fn from(value: signoff::SignoffError) -> Self {
        Self::Signoff(value)
    }
}

impl From<crate::authorization::RecordRejection> for StoreError {
    fn from(value: crate::authorization::RecordRejection) -> Self {
        Self::Access(value)
    }
}

/// 单写连接持有者。写事务通过 `UnitOfWork` 显式开始。
pub struct SqliteStore {
    conn: Connection,
}

/// 一个业务命令只开一个 Company UnitOfWork；BEGIN IMMEDIATE 串行化写入。
///
/// `Drop` 保证任何错误路径（决策失败、提前 `?` 返回）都会回滚，避免连接上留下悬空事务——
/// 否则后续命令将全部报 "cannot start a transaction within a transaction"。
pub struct UnitOfWork<'a> {
    conn: &'a mut Connection,
    finished: bool,
}

impl Drop for UnitOfWork<'_> {
    fn drop(&mut self) {
        if !self.finished {
            let _ = self.conn.execute_batch("ROLLBACK");
        }
    }
}

/// 结束一个 SAVEPOINT：成功就释放，失败就回到保存点再释放。
///
/// 为什么要有它：同一事务里可能还有别的写入（审计、撤权修订），
/// 一处失败只该退掉**这一段**，而不是把整个 `UnitOfWork` 拉倒——
/// 但退得不干净会让后续 `execute` 落在半截状态下。两种收尾都必须
/// 连 `RELEASE` 一起做，否则保存点会留在连接上。
///
/// `ROLLBACK TO` 失败被忽略是有意的：它跟在这个错误之后，报出来只会盖掉
/// 真正的第一个错误。
pub(crate) fn finish_savepoint<T>(
    uow: &mut UnitOfWork<'_>,
    name: &str,
    outcome: Result<T, StoreError>,
) -> Result<T, StoreError> {
    match outcome {
        Ok(value) => {
            uow.conn.execute_batch(&format!("RELEASE {name}"))?;
            Ok(value)
        }
        Err(err) => {
            let _ = uow
                .conn
                .execute_batch(&format!("ROLLBACK TO {name}; RELEASE {name}"));
            Err(err)
        }
    }
}

impl SqliteStore {
    /// 打开数据库并验证 WAL/synchronous/busy_timeout/foreign_keys，随后应用初始迁移。
    pub fn open(path: &Path, config: &BodConfig) -> Result<Self, StoreError> {
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent)?;
        }
        let conn = Connection::open(path)?;
        // 内存库只用于单测，SQLite 不支持 MEMORY 日志切到 WAL；真实文件库必须校验 WAL。
        let is_memory = path == Path::new(":memory:");
        let journal: String = conn.query_row(
            if is_memory {
                "PRAGMA journal_mode=MEMORY"
            } else {
                "PRAGMA journal_mode=WAL"
            },
            [],
            |row| row.get(0),
        )?;
        if !is_memory && !journal.eq_ignore_ascii_case("wal") {
            return Err(StoreError::Pragma("journal_mode"));
        }
        conn.pragma_update(None, "synchronous", config.sqlite.synchronous.as_str())?;
        conn.pragma_update(None, "busy_timeout", config.sqlite.busy_timeout_ms as i64)?;
        conn.pragma_update(None, "foreign_keys", "ON")?;
        for migration in MIGRATIONS {
            conn.execute_batch(migration)?;
        }
        Ok(Self { conn })
    }

    pub fn in_memory(config: &BodConfig) -> Result<Self, StoreError> {
        Self::open(Path::new(":memory:"), config)
    }

    /// 只读挂载一个**已存在**的库（CLI 读命令与显式只读副本用）。
    ///
    /// 与 [`open`](Self::open) 的四处不同，每一处都是为了「不成为第二个写者」：
    /// - **文件不存在就报错**，不建空库（见 `StoreError::MissingDatabase`）；
    /// - **不跑迁移**：只读连接改不了 schema，而且控制面没有资格替业务库决定版本。
    ///   库比代码旧时装配端口会报 `Unreadable`（503），这是如实报故障，不是静默升级；
    /// - **`SQLITE_OPEN_READ_ONLY`**：写语句在 SQLite 层就失败，不靠调用方自觉；
    /// - **`query_only`** 作为第二道：即便将来有人把 flags 改错，SQL 层仍然拒绝写入。
    ///
    /// 不校验 `journal_mode`：只读连接设不了 pragma，查出来也不能改；本仓自己的
    /// `open` 一定把库设成 WAL，非 WAL 的副本只可能来自外部拷贝，此时读仍然是对的。
    ///
    /// 并发语义：WAL 下读者与写者互不阻塞。库被另一个写者以 WAL 打开时，本连接
    /// 读的是已提交快照；`-shm` 缺失且 WAL 里有未提交帧的极端情况会打开失败，
    /// 这时报错，不退化成读主文件——那会把未提交的数据读成已提交。
    pub fn open_existing_readonly(path: &Path, config: &BodConfig) -> Result<Self, StoreError> {
        if !path.is_file() {
            return Err(StoreError::MissingDatabase(path.to_path_buf()));
        }
        let conn = Connection::open_with_flags(path, OpenFlags::SQLITE_OPEN_READ_ONLY)?;
        conn.pragma_update(None, "busy_timeout", config.sqlite.busy_timeout_ms as i64)?;
        conn.pragma_update(None, "query_only", true)?;
        Ok(Self { conn })
    }

    /// P7 基准口径专用：固定页缓存与临时表位置，避免不同机器的 SQLite 默认值混入两阶段对比。
    ///
    /// 不写入正常启动路径：产品默认值仍由 §37.14 的配置决定，测量报告必须显式声明这里设的值。
    #[doc(hidden)]
    pub fn apply_bench_pragmas(&self) -> Result<(), StoreError> {
        self.conn
            .pragma_update(None, "cache_size", BENCH_CACHE_SIZE_KIB)?;
        self.conn.pragma_update(None, "temp_store", "MEMORY")?;
        Ok(())
    }

    pub fn transaction(&mut self) -> Result<UnitOfWork<'_>, StoreError> {
        UnitOfWork::begin(&mut self.conn)
    }

    /// 只读连接视图：仅供本 crate 的观测读模型（`observability`）使用。
    ///
    /// 写路径仍必须走 `UnitOfWork`——绕开事务的写入无法参与回滚与条件更新，
    /// 那正是 §5 要求的边界。这里开放的是 `&Connection`（不可变），写不进去。
    pub(crate) fn read_connection(&self) -> &Connection {
        &self.conn
    }

    /// 仅测试用：直接执行 SQL，用于证明账本 trigger 真的阻断改写/删除。
    #[cfg(test)]
    pub(crate) fn execute_batch_for_test(&self, sql: &str) -> Result<(), StoreError> {
        self.conn.execute_batch(sql).map_err(StoreError::Sql)
    }
}

impl<'a> UnitOfWork<'a> {
    pub fn begin(conn: &'a mut Connection) -> Result<Self, StoreError> {
        conn.execute_batch("BEGIN IMMEDIATE")?;
        Ok(Self {
            conn,
            finished: false,
        })
    }

    pub fn commit(mut self) -> Result<(), StoreError> {
        self.conn.execute_batch("COMMIT")?;
        self.finished = true;
        Ok(())
    }

    pub fn rollback(mut self) -> Result<(), StoreError> {
        self.conn.execute_batch("ROLLBACK")?;
        self.finished = true;
        Ok(())
    }
}

/// 列表字段的稳定分隔符（与既有 acceptance 文本一致）。
const ARRAY_SEP: &str = "\u{1f}";

fn split_list(value: &str) -> Vec<String> {
    if value.is_empty() {
        Vec::new()
    } else {
        value.split(ARRAY_SEP).map(str::to_string).collect()
    }
}

fn denial_reason_str(reason: DenialReason) -> &'static str {
    match reason {
        DenialReason::InsufficientPermission => "InsufficientPermission",
        DenialReason::MissingProjectContext => "MissingProjectContext",
        DenialReason::MissingAssignment => "MissingAssignment",
        DenialReason::VersionConflict => "VersionConflict",
        DenialReason::ImmutableDuringRun => "ImmutableDuringRun",
        DenialReason::WrongWriter => "WrongWriter",
        DenialReason::ScopeMismatch => "ScopeMismatch",
        DenialReason::InsufficientBudget => "InsufficientBudget",
        DenialReason::ExternalOutcomeUnknown => "ExternalOutcomeUnknown",
    }
}

fn parse_denial_reason(value: String) -> Option<DenialReason> {
    match value.as_str() {
        "InsufficientPermission" => Some(DenialReason::InsufficientPermission),
        "MissingProjectContext" => Some(DenialReason::MissingProjectContext),
        "MissingAssignment" => Some(DenialReason::MissingAssignment),
        "VersionConflict" => Some(DenialReason::VersionConflict),
        "ImmutableDuringRun" => Some(DenialReason::ImmutableDuringRun),
        "WrongWriter" => Some(DenialReason::WrongWriter),
        "ScopeMismatch" => Some(DenialReason::ScopeMismatch),
        "InsufficientBudget" => Some(DenialReason::InsufficientBudget),
        "ExternalOutcomeUnknown" => Some(DenialReason::ExternalOutcomeUnknown),
        _ => None,
    }
}

fn issue_kind_str(kind: IssueKind) -> &'static str {
    match kind {
        IssueKind::Coding => "Coding",
        IssueKind::General => "General",
    }
}

fn owner_kind_str(kind: OwnerKind) -> &'static str {
    match kind {
        OwnerKind::Agent => "Agent",
        OwnerKind::User => "User",
    }
}

/// `issues.owner_kind` 的读侧。只认写入时用的那套大写拼写；
/// 表外取值返回 `None`，由调用方报错而不是猜一个默认值。
fn parse_owner_kind(text: &str) -> Option<OwnerKind> {
    match text {
        "Agent" => Some(OwnerKind::Agent),
        "User" => Some(OwnerKind::User),
        _ => None,
    }
}

fn permission_str(permission: Permission) -> &'static str {
    permission.as_str()
}

/// `grants.permission` 的读侧。读不成已知权限说明有人绕过应用写库——
/// 静默当成某个已知权限，等于把越权写成缺陷。
fn parse_permission(text: &str) -> Option<Permission> {
    Permission::parse(text)
}

fn phase_str(phase: crate::domain::Phase) -> &'static str {
    use crate::domain::Phase;
    match phase {
        Phase::Pending => "Pending",
        Phase::Running => "Running",
        Phase::Blocked => "Blocked",
        Phase::Succeeded => "Succeeded",
        Phase::Cancelled => "Cancelled",
    }
}

fn acceptance_text(acceptance: &AcceptanceCriteria) -> String {
    acceptance.criteria.join("\u{1f}")
}

fn split_acceptance(text: &str) -> Vec<String> {
    if text.is_empty() {
        Vec::new()
    } else {
        text.split('\u{1f}').map(str::to_string).collect()
    }
}
