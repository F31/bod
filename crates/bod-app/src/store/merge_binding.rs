//! P3 受控队列的登记绑定入口。事务外取得的目录观察只证明观察时身份；
//! 入队/认领在写事务外对登记公共目录 `cat-file -t` 核对提交对象。
//! 认领时 `target_head` 必须等于该请求登记的 `base_target`，否则 `NeedsRebuild`：
//! 绑定行不能改写基线，进入 verifying 会把旧组合当成可验证。
//! 已认领项可做只读双亲检查并落不可变行；双亲匹配不是验证通过或接受。
//! 已检查双亲的项可再核对 `merge-tree --write-tree` 与提交树；树匹配仍不是验证或接受。
//! 已核对树的项可在独立 worktree 上执行宿主命令；命令通过仍不是接受。
//! 已核对宿主命令的项可用 expected-old 更新目标 ref；更新不是接受。
//! 已更新目标 ref 的项可独立接受；接受不消费队列、不写 D5 acceptances。
//! 已接受项可显式消费：落不可变消费行并将队列标 rejected/'consumed' 以释放 FIFO，
//! 共享声明转为已接受占用。036 不能新增状态。
//! 目标前进后须显式重建：构造新双亲提交并作为新请求入队，旧项标 rejected/'rebuilt'
//! 以释放 FIFO 与共享声明（与 consumed 不同）。不更新 ref、不写 D5。
//! 历史无绑定项仍占 FIFO 与共享声明，须 ManageScope 显式撤回；不补绑、不自动跳过。
//! 权威入队从已登记 PlanRevision 与候选绑定派生 candidate_head/claims；调用方 SHA 入队仍保留。
//! 已核对宿主命令且有计划来源的项可写入 D5 `verification_records` + CAS；SHA 入队不得发明规则。
//! 已 D5 验证通过的项可写入 D5 `acceptances`；不消费队列、不写 merge_queue_acceptances。
//! 已 D5 接受的项可核销内存队列 Git 票据：重建过程内 MergeQueue，树匹配后
//! `finish_git_verification`；不消费队列、不更新 ref。
//! G-7 双 Attempt 闭环用上述入口串起来：共享契约冲突、FIFO、D5 组合证据、
//! 核销后再 expected-old 更新、消费后占用、主干前进重建。不把两个 Agent
//! 执行进程、HTTP 写入口或跨宿主身份标成已接通。
//! 本模块不认证主体。
use super::candidate_binding::CandidateBindingRow;
use super::merge_queue::{MergeEnqueueOutcome, MergeQueueInput};
use super::repository::{
    RepositoryCheck, RepositoryCommand, authorized_repository_action, check_observation,
    valid_scope,
};
use super::{SqliteStore, StoreError, UnitOfWork, is_unique_violation};
use crate::artifact_acceptance::{advance_verification_in, register_external_revision_in};
use crate::audit_log::{AuditAction, AuditDecision, AuditEvent};
use crate::authorization::{Principal, PrincipalKind, StageAction};
use crate::cas::CasStore;
use crate::coding_integration::DeliveryCandidate;
use crate::collaboration_plan::{PlanItem, PlanRevision};
use crate::delivery_verification::{ExecutedVerification, VerificationCheckSpec};
use crate::domain::DomainId;
use crate::domain::artifact::{
    AcceptanceBinding, AcceptanceDecision, AcceptanceError, AcceptanceEvidence, AcceptancePolicy,
    AcceptanceRecord, Digest, VerificationDraft, VerificationRecord, VerificationState,
    decide_acceptance,
};
use crate::repository_identity::RepositoryObservation;
use crate::workspace_safety::{SharedClaim, SharedKind};
use rusqlite::{OptionalExtension, params};
use std::collections::BTreeSet;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MergeBindingBlock {
    InvalidInput,
    Denied,
    SubmitterDenied,
    NotRegistered,
    RepositoryRevoked,
    ScopeMismatch,
    IdentityMismatch,
    LegacyUnbound,
    NotFound,
    BindingConflict,
    StateConflict,
    ObjectMissing,
    NotCommit,
    NeedsRebuild,
    NotVerifying,
    ParentMismatch,
    InspectionConflict,
    NeedInspection,
    TreeMismatch,
    TreeConflict,
    TreeCheckConflict,
    NeedTreeCheck,
    HostCheckFailed,
    HostCheckConflict,
    NeedHostCheck,
    TargetMoved,
    SymbolicTargetRef,
    RefUnavailable,
    RefUpdateConflict,
    NeedRefUpdate,
    AcceptConflict,
    HasBinding,
    AlreadyRejected,
    WithdrawalConflict,
    NeedPlan,
    NeedCandidate,
    CandidateMismatch,
    PackageMismatch,
    PlanConflict,
    UnplannedRequest,
    PlanSourceConflict,
    NeedAcceptance,
    ConsumeConflict,
    NotStale,
    RebuildConflict,
    AlreadyAccepted,
    VerificationFailed,
    VerificationConflict,
    NeedVerification,
    NeedVerified,
    ArtifactAcceptConflict,
    RequiresHuman,
    SelfApproval,
    NeedArtifactAcceptance,
    TicketRedeemConflict,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PlannedMergeInput<'a> {
    pub request: &'a str,
    pub target_ref: &'a str,
    pub base_target: &'a str,
    pub plan_revision_id: &'a str,
    pub package_id: &'a str,
    pub candidate_revision: &'a str,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct RebuildMergeInput<'a> {
    pub request: &'a str,
    pub expected_version: i64,
    pub new_request: &'a str,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct RecordMergeVerificationInput<'a> {
    pub request: &'a str,
    pub expected_version: i64,
    pub merge_commit: &'a str,
    pub checks: &'a [VerificationCheckSpec],
    pub timeout_ms: u64,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum BoundMergeOutcome {
    Queue(MergeEnqueueOutcome),
    Claimed,
    Inspected,
    TreeChecked,
    HostChecked,
    RefUpdated,
    Accepted,
    Retired,
    PlanRecorded,
    Consumed,
    Rebuilt {
        merge_commit: String,
        new_request: String,
    },
    RecordedVerification {
        verified: bool,
    },
    RecordedAcceptance,
    Redeemed,
    Blocked(MergeBindingBlock),
}

impl BoundMergeOutcome {
    fn allowed(&self) -> bool {
        matches!(
            self,
            Self::Claimed
                | Self::Inspected
                | Self::TreeChecked
                | Self::HostChecked
                | Self::RefUpdated
                | Self::Accepted
                | Self::Retired
                | Self::PlanRecorded
                | Self::Consumed
                | Self::Rebuilt { .. }
                | Self::RecordedVerification { .. }
                | Self::RecordedAcceptance
                | Self::Redeemed
                | Self::Queue(MergeEnqueueOutcome::Queued | MergeEnqueueOutcome::Replay { .. })
        )
    }
    fn code(&self) -> &'static str {
        match self {
            Self::Claimed => "claimed",
            Self::Inspected => "inspected",
            Self::TreeChecked => "tree_checked",
            Self::HostChecked => "host_checked",
            Self::RefUpdated => "ref_updated",
            Self::Accepted => "accepted",
            Self::Retired => "retired",
            Self::PlanRecorded => "plan_recorded",
            Self::Consumed => "consumed",
            Self::Rebuilt { .. } => "rebuilt",
            Self::RecordedVerification { .. } => "verification_recorded",
            Self::RecordedAcceptance => "acceptance_recorded",
            Self::Redeemed => "ticket_redeemed",
            Self::Queue(MergeEnqueueOutcome::Queued) => "queued",
            Self::Queue(MergeEnqueueOutcome::Replay { .. }) => "replay",
            Self::Queue(_) => "queue_rejected",
            Self::Blocked(reason) => match reason {
                MergeBindingBlock::InvalidInput => "invalid_input",
                MergeBindingBlock::Denied => "denied",
                MergeBindingBlock::SubmitterDenied => "submitter_denied",
                MergeBindingBlock::NotRegistered => "not_registered",
                MergeBindingBlock::RepositoryRevoked => "repository_revoked",
                MergeBindingBlock::ScopeMismatch => "scope_mismatch",
                MergeBindingBlock::IdentityMismatch => "identity_mismatch",
                MergeBindingBlock::LegacyUnbound => "legacy_unbound",
                MergeBindingBlock::NotFound => "not_found",
                MergeBindingBlock::BindingConflict => "binding_conflict",
                MergeBindingBlock::StateConflict => "state_conflict",
                MergeBindingBlock::ObjectMissing => "object_missing",
                MergeBindingBlock::NotCommit => "not_commit",
                MergeBindingBlock::NeedsRebuild => "needs_rebuild",
                MergeBindingBlock::NotVerifying => "not_verifying",
                MergeBindingBlock::ParentMismatch => "parent_mismatch",
                MergeBindingBlock::InspectionConflict => "inspection_conflict",
                MergeBindingBlock::NeedInspection => "need_inspection",
                MergeBindingBlock::TreeMismatch => "tree_mismatch",
                MergeBindingBlock::TreeConflict => "tree_conflict",
                MergeBindingBlock::TreeCheckConflict => "tree_check_conflict",
                MergeBindingBlock::NeedTreeCheck => "need_tree_check",
                MergeBindingBlock::HostCheckFailed => "host_check_failed",
                MergeBindingBlock::HostCheckConflict => "host_check_conflict",
                MergeBindingBlock::NeedHostCheck => "need_host_check",
                MergeBindingBlock::TargetMoved => "target_moved",
                MergeBindingBlock::SymbolicTargetRef => "symbolic_target_ref",
                MergeBindingBlock::RefUnavailable => "ref_unavailable",
                MergeBindingBlock::RefUpdateConflict => "ref_update_conflict",
                MergeBindingBlock::NeedRefUpdate => "need_ref_update",
                MergeBindingBlock::AcceptConflict => "accept_conflict",
                MergeBindingBlock::HasBinding => "has_binding",
                MergeBindingBlock::AlreadyRejected => "already_rejected",
                MergeBindingBlock::WithdrawalConflict => "withdrawal_conflict",
                MergeBindingBlock::NeedPlan => "need_plan",
                MergeBindingBlock::NeedCandidate => "need_candidate",
                MergeBindingBlock::CandidateMismatch => "candidate_mismatch",
                MergeBindingBlock::PackageMismatch => "package_mismatch",
                MergeBindingBlock::PlanConflict => "plan_conflict",
                MergeBindingBlock::UnplannedRequest => "unplanned_request",
                MergeBindingBlock::PlanSourceConflict => "plan_source_conflict",
                MergeBindingBlock::NeedAcceptance => "need_acceptance",
                MergeBindingBlock::ConsumeConflict => "consume_conflict",
                MergeBindingBlock::NotStale => "not_stale",
                MergeBindingBlock::RebuildConflict => "rebuild_conflict",
                MergeBindingBlock::AlreadyAccepted => "already_accepted",
                MergeBindingBlock::VerificationFailed => "verification_failed",
                MergeBindingBlock::VerificationConflict => "verification_conflict",
                MergeBindingBlock::NeedVerification => "need_verification",
                MergeBindingBlock::NeedVerified => "need_verified",
                MergeBindingBlock::ArtifactAcceptConflict => "artifact_accept_conflict",
                MergeBindingBlock::RequiresHuman => "requires_human",
                MergeBindingBlock::SelfApproval => "self_approval",
                MergeBindingBlock::NeedArtifactAcceptance => "need_artifact_acceptance",
                MergeBindingBlock::TicketRedeemConflict => "ticket_redeem_conflict",
            },
        }
    }
}

struct Binding {
    repository: String,
    project: String,
    submitter: Principal,
}
fn binding(
    conn: &rusqlite::Connection,
    company: &str,
    request: &str,
) -> Result<Option<Binding>, StoreError> {
    Ok(conn.query_row("SELECT repository_id,project_id,requested_by,requested_by_kind FROM merge_repository_bindings WHERE company_id=?1 AND request_id=?2", params![company,request], |r| {
        let kind: String = r.get(3)?;
        let kind = match kind.as_str() {
            "user" => PrincipalKind::User, "agent" => PrincipalKind::Agent,
            _ => return Err(rusqlite::Error::InvalidQuery),
        };
        Ok(Binding { repository:r.get(0)?, project:r.get(1)?, submitter:Principal { id:DomainId::new(r.get::<_,String>(2)?), kind, claimed_roles:Vec::new() } })
    }).optional()?)
}
fn kind(actor: &Principal) -> &'static str {
    match actor.kind {
        PrincipalKind::User => "user",
        PrincipalKind::Agent => "agent",
    }
}
fn observation_block(
    conn: &rusqlite::Connection,
    command: &RepositoryCommand<'_>,
    observation: &RepositoryObservation,
) -> Result<Option<MergeBindingBlock>, StoreError> {
    Ok(
        match check_observation(conn, command.scope, command.repository_id, observation)? {
            RepositoryCheck::Matched => None,
            RepositoryCheck::NotRegistered => Some(MergeBindingBlock::NotRegistered),
            RepositoryCheck::Revoked => Some(MergeBindingBlock::RepositoryRevoked),
            RepositoryCheck::ScopeMismatch => Some(MergeBindingBlock::ScopeMismatch),
            RepositoryCheck::IdentityMismatch => Some(MergeBindingBlock::IdentityMismatch),
        },
    )
}
fn audit(
    conn: &rusqlite::Connection,
    command: &RepositoryCommand<'_>,
    request: &str,
    action: AuditAction,
    outcome: &BoundMergeOutcome,
) -> Result<(), StoreError> {
    super::audit::insert_audit_event(
        conn,
        &AuditEvent {
            company_id: command.scope.company_id.as_str().into(),
            correlation_id: command.correlation_id.into(),
            actor: command.actor.id.clone(),
            action,
            scope: command.scope.clone(),
            basis: format!(
                "{}:{}:{}:repository_sha256={}:request_sha256={}",
                action.as_str(),
                outcome.code(),
                if matches!(
                    action,
                    AuditAction::AcceptClaimedMerge
                        | AuditAction::ConsumeClaimedMerge
                        | AuditAction::RecordClaimedMergeArtifactAcceptance
                        | AuditAction::RedeemClaimedMergeTicket
                ) {
                    "required_accept"
                } else if matches!(
                    action,
                    AuditAction::RetireUnboundMerge | AuditAction::RecordPlanRevision
                ) {
                    "required_manage_scope"
                } else {
                    "required_dispatch"
                },
                crate::domain::artifact::sha256_hex(command.repository_id.as_bytes()),
                crate::domain::artifact::sha256_hex(request.as_bytes())
            ),
            decision: if outcome.allowed() {
                AuditDecision::Allowed
            } else {
                AuditDecision::Denied
            },
            reason: (!outcome.allowed()).then(|| outcome.code().to_string()),
            decided_at: command.at.into(),
        },
        command.at_ms,
    )?;
    Ok(())
}

fn oid(value: &str) -> bool {
    matches!(value.len(), 40 | 64)
        && value
            .bytes()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
}

/// Git 读取在写事务外进行；调用方须先通过形状检查。返回的拒绝只在授权与身份通过后采用。
fn require_commit_objects(
    observation: &RepositoryObservation,
    ids: &[&str],
) -> Result<Option<MergeBindingBlock>, StoreError> {
    let repo = observation.common_directory();
    for id in ids {
        match crate::merge_queue::lookup_commit_object(repo, id)? {
            crate::merge_queue::CommitObjectLookup::Commit => {}
            crate::merge_queue::CommitObjectLookup::Missing => {
                return Ok(Some(MergeBindingBlock::ObjectMissing));
            }
            crate::merge_queue::CommitObjectLookup::NotCommit => {
                return Ok(Some(MergeBindingBlock::NotCommit));
            }
        }
    }
    Ok(None)
}

fn inspect_claimed_parents(
    observation: &RepositoryObservation,
    merge_commit: &str,
) -> Result<Result<(String, String), MergeBindingBlock>, StoreError> {
    match crate::merge_queue::inspect_merge_parents(observation.common_directory(), merge_commit)? {
        crate::merge_queue::MergeParentInspection::Parents { first, second } => {
            if let Some(block) = require_commit_objects(observation, &[&first, &second])? {
                return Ok(Err(block));
            }
            Ok(Ok((first, second)))
        }
        crate::merge_queue::MergeParentInspection::Missing => {
            Ok(Err(MergeBindingBlock::ObjectMissing))
        }
        crate::merge_queue::MergeParentInspection::NotCommit => {
            Ok(Err(MergeBindingBlock::NotCommit))
        }
        crate::merge_queue::MergeParentInspection::TooLarge => {
            Ok(Err(MergeBindingBlock::InvalidInput))
        }
        crate::merge_queue::MergeParentInspection::NotTwoParents => {
            Ok(Err(MergeBindingBlock::ParentMismatch))
        }
    }
}

fn check_claimed_tree(
    observation: &RepositoryObservation,
    merge_commit: &str,
) -> Result<Result<(String, String), MergeBindingBlock>, StoreError> {
    match crate::merge_queue::check_merge_tree(observation.common_directory(), merge_commit)? {
        crate::merge_queue::MergeTreeCheck::Matched {
            merge_tree,
            computed_tree,
        } => Ok(Ok((merge_tree, computed_tree))),
        crate::merge_queue::MergeTreeCheck::Mismatch { .. } => {
            Ok(Err(MergeBindingBlock::TreeMismatch))
        }
        crate::merge_queue::MergeTreeCheck::Conflict => Ok(Err(MergeBindingBlock::TreeConflict)),
        crate::merge_queue::MergeTreeCheck::Missing => Ok(Err(MergeBindingBlock::ObjectMissing)),
        crate::merge_queue::MergeTreeCheck::NotCommit => Ok(Err(MergeBindingBlock::NotCommit)),
        crate::merge_queue::MergeTreeCheck::TooLarge
        | crate::merge_queue::MergeTreeCheck::Invalid => Ok(Err(MergeBindingBlock::InvalidInput)),
        crate::merge_queue::MergeTreeCheck::NotTwoParents => {
            Ok(Err(MergeBindingBlock::ParentMismatch))
        }
    }
}

const HOST_CHECK_TIMEOUT_MIN_MS: u64 = 1;
const HOST_CHECK_TIMEOUT_MAX_MS: u64 = 60_000;

fn host_checks_ok(checks: &[VerificationCheckSpec]) -> bool {
    (1..=8).contains(&checks.len())
        && checks.iter().all(|check| {
            !check.label.trim().is_empty()
                && check.label.len() <= 128
                && !check.label.bytes().any(|b| b.is_ascii_control())
                && (1..=16).contains(&check.argv.len())
                && check
                    .argv
                    .iter()
                    .all(|arg| !arg.is_empty() && arg.len() <= 256 && !arg.bytes().any(|b| b == 0))
        })
}

fn host_command_digest(checks: &[VerificationCheckSpec]) -> String {
    let text = checks
        .iter()
        .map(|check| format!("{}|{}", check.label, check.argv.join("\u{1f}")))
        .collect::<Vec<_>>()
        .join("\n");
    crate::domain::artifact::sha256_hex(text.as_bytes())
}

enum HostCheckState {
    Blocked(MergeBindingBlock),
    Replay,
    Ready,
}

fn host_check_state(
    conn: &rusqlite::Connection,
    command: &RepositoryCommand<'_>,
    request: &str,
    expected_version: i64,
    merge_commit: &str,
    command_digest: &str,
    observation: &RepositoryObservation,
) -> Result<HostCheckState, StoreError> {
    let bound = match binding(conn, command.scope.company_id.as_str(), request)? {
        Some(bound) => bound,
        None => {
            let existing: bool = conn.query_row(
                "SELECT EXISTS(SELECT 1 FROM merge_queue_items WHERE company_id=?1 AND request_id=?2)",
                params![command.scope.company_id.as_str(), request],
                |r| r.get(0),
            )?;
            return Ok(HostCheckState::Blocked(if existing {
                MergeBindingBlock::LegacyUnbound
            } else {
                MergeBindingBlock::NotFound
            }));
        }
    };
    if bound.repository != command.repository_id
        || Some(bound.project.as_str()) != command.scope.project_id.as_ref().map(DomainId::as_str)
    {
        return Ok(HostCheckState::Blocked(MergeBindingBlock::ScopeMismatch));
    }
    if let Some(block) = observation_block(conn, command, observation)? {
        return Ok(HostCheckState::Blocked(block));
    }
    let submitter = RepositoryCommand {
        actor: &bound.submitter,
        ..*command
    };
    if !authorized_repository_action(conn, &submitter, StageAction::Dispatch)? {
        return Ok(HostCheckState::Blocked(MergeBindingBlock::SubmitterDenied));
    }
    let row: Option<(String, i64)> = conn.query_row(
        "SELECT q.state,q.version FROM merge_queue_items q WHERE q.company_id=?1 AND q.request_id=?2",
        params![command.scope.company_id.as_str(), request],
        |r| Ok((r.get(0)?, r.get(1)?)),
    ).optional()?;
    match row {
        None => Ok(HostCheckState::Blocked(MergeBindingBlock::NotFound)),
        Some((state, _)) if state != "verifying" => {
            Ok(HostCheckState::Blocked(MergeBindingBlock::NotVerifying))
        }
        Some((_, version)) if version != expected_version => {
            Ok(HostCheckState::Blocked(MergeBindingBlock::StateConflict))
        }
        Some(_) => {
            let tree: Option<String> = conn.query_row(
                "SELECT merge_commit FROM merge_queue_tree_checks WHERE company_id=?1 AND request_id=?2 AND queue_version=?3",
                params![command.scope.company_id.as_str(), request, expected_version],
                |r| r.get(0),
            ).optional()?;
            match tree {
                None => Ok(HostCheckState::Blocked(MergeBindingBlock::NeedTreeCheck)),
                Some(stored) if stored != merge_commit => Ok(HostCheckState::Blocked(
                    MergeBindingBlock::HostCheckConflict,
                )),
                Some(_) => {
                    let existing: Option<(String, String)> = conn.query_row(
                        "SELECT merge_commit,command_digest FROM merge_queue_host_checks WHERE company_id=?1 AND request_id=?2 AND queue_version=?3",
                        params![command.scope.company_id.as_str(), request, expected_version],
                        |r| Ok((r.get(0)?, r.get(1)?)),
                    ).optional()?;
                    match existing {
                        None => Ok(HostCheckState::Ready),
                        Some((stored_merge, stored_cmd))
                            if stored_merge == merge_commit && stored_cmd == command_digest =>
                        {
                            Ok(HostCheckState::Replay)
                        }
                        Some(_) => Ok(HostCheckState::Blocked(
                            MergeBindingBlock::HostCheckConflict,
                        )),
                    }
                }
            }
        }
    }
}

fn run_claimed_host_checks(
    observation: &RepositoryObservation,
    merge_commit: &str,
    checks: &[VerificationCheckSpec],
    timeout_ms: u64,
) -> Result<Result<String, MergeBindingBlock>, StoreError> {
    match crate::merge_queue::lookup_commit_object(observation.common_directory(), merge_commit)? {
        crate::merge_queue::CommitObjectLookup::Commit => {}
        crate::merge_queue::CommitObjectLookup::Missing => {
            return Ok(Err(MergeBindingBlock::ObjectMissing));
        }
        crate::merge_queue::CommitObjectLookup::NotCommit => {
            return Ok(Err(MergeBindingBlock::NotCommit));
        }
    }
    let worktree = DetachedMergeWorktree::add(observation.common_directory(), merge_commit)?;
    let mut executed = Vec::with_capacity(checks.len());
    for spec in checks {
        match crate::delivery_verification::run_check(spec, &worktree.path, timeout_ms) {
            Ok(check) if check.exit_code == 0 && !check.timed_out => executed.push(check),
            Ok(_) | Err(_) => return Ok(Err(MergeBindingBlock::HostCheckFailed)),
        }
    }
    let text = executed
        .iter()
        .map(crate::delivery_verification::ExecutedCheck::canonical)
        .collect::<Vec<_>>()
        .join("\n");
    Ok(Ok(crate::domain::artifact::sha256_hex(text.as_bytes())))
}

struct DetachedMergeWorktree {
    repo: std::path::PathBuf,
    path: std::path::PathBuf,
}

impl DetachedMergeWorktree {
    fn add(repo: &std::path::Path, merge_commit: &str) -> Result<Self, StoreError> {
        static NEXT: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
        let path = std::env::temp_dir().join(format!(
            "bod-merge-host-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed)
        ));
        let Some(path_text) = path.to_str() else {
            return Err(std::io::Error::other("worktree path is not utf-8").into());
        };
        let output = crate::merge_queue::scoped_git(repo)
            .args(["worktree", "add", "--detach", "--", path_text, merge_commit])
            .output()?;
        if !output.status.success() {
            let _ = std::fs::remove_dir_all(&path);
            return Err(std::io::Error::other(
                String::from_utf8_lossy(&output.stderr).trim().to_string(),
            )
            .into());
        }
        Ok(Self {
            repo: repo.to_path_buf(),
            path,
        })
    }
}

impl Drop for DetachedMergeWorktree {
    fn drop(&mut self) {
        if let Some(path_text) = self.path.to_str() {
            let _ = crate::merge_queue::scoped_git(&self.repo)
                .args(["worktree", "remove", "--force", "--", path_text])
                .output();
        }
        let _ = std::fs::remove_dir_all(&self.path);
    }
}

impl SqliteStore {
    /// 已认证宿主调用。新队列、声明、仓库绑定和审计在同一写事务登记。
    /// 不接收已有无绑定队列作为重放；登记匹配不替代目标/候选 Git 对象验证。
    pub fn enqueue_registered_merge(
        &mut self,
        command: &RepositoryCommand<'_>,
        item: &MergeQueueInput,
        claims: &[SharedClaim],
        observation: &RepositoryObservation,
    ) -> Result<BoundMergeOutcome, StoreError> {
        let shape_ok = valid_scope(command)
            && item.company_id == command.scope.company_id.as_str()
            && item.repository_id == command.repository_id
            && !item.request_id.trim().is_empty()
            && oid(&item.candidate_head)
            && oid(&item.base_target)
            && item.target_ref.starts_with("refs/heads/")
            && item.target_ref.len() > "refs/heads/".len()
            && !item.target_ref.bytes().any(|b| b.is_ascii_control());
        let git_block = if shape_ok {
            require_commit_objects(observation, &[&item.candidate_head, &item.base_target])?
        } else {
            None
        };
        let mut tx = self.transaction()?;
        let outcome = if !shape_ok {
            BoundMergeOutcome::Blocked(MergeBindingBlock::InvalidInput)
        } else if !authorized_repository_action(tx.conn, command, StageAction::Dispatch)? {
            BoundMergeOutcome::Blocked(MergeBindingBlock::Denied)
        } else if let Some(block) = observation_block(tx.conn, command, observation)? {
            BoundMergeOutcome::Blocked(block)
        } else {
            let existing: bool = tx.conn.query_row("SELECT EXISTS(SELECT 1 FROM merge_queue_items WHERE company_id=?1 AND request_id=?2)",params![item.company_id,item.request_id],|r| r.get(0))?;
            let bound = binding(tx.conn, &item.company_id, &item.request_id)?;
            if existing && bound.is_none() {
                BoundMergeOutcome::Blocked(MergeBindingBlock::LegacyUnbound)
            } else if bound.is_some_and(|b| {
                b.repository != item.repository_id
                    || Some(b.project.as_str())
                        != command.scope.project_id.as_ref().map(DomainId::as_str)
                    || b.submitter.id != command.actor.id
                    || b.submitter.kind != command.actor.kind
            }) {
                BoundMergeOutcome::Blocked(MergeBindingBlock::BindingConflict)
            } else if let Some(block) = git_block {
                BoundMergeOutcome::Blocked(block)
            } else {
                let result = tx.enqueue_merge_item(item, claims)?;
                if result == MergeEnqueueOutcome::Queued {
                    tx.conn.execute("INSERT INTO merge_repository_bindings(company_id,request_id,repository_id,project_id,requested_by,requested_by_kind,bound_at_ms) VALUES(?1,?2,?3,?4,?5,?6,?7)",params![item.company_id,item.request_id,item.repository_id,command.scope.project_id.as_ref().unwrap().as_str(),command.actor.id.as_str(),kind(command.actor),command.at_ms])?;
                }
                BoundMergeOutcome::Queue(result)
            }
        };
        audit(
            tx.conn,
            command,
            &item.request_id,
            AuditAction::EnqueueRegisteredMerge,
            &outcome,
        )?;
        tx.commit()?;
        Ok(outcome)
    }

    /// 认领只推进队列，不授权实际 Git 操作。目录观察与 target_head 均在事务外取得，
    /// 不证明认领后仍对应同一现场；实际 Git 生效点须另作保护。
    /// `target_head` 必须等于该请求的 `base_target`：不等则拒绝，保持 queued，
    /// 不写目标观察。重建组合须作为新请求入队，不能改写不可变绑定行。
    pub fn claim_registered_merge(
        &mut self,
        command: &RepositoryCommand<'_>,
        request: &str,
        expected_version: i64,
        target_head: &str,
        observation: &RepositoryObservation,
    ) -> Result<BoundMergeOutcome, StoreError> {
        let shape_ok = valid_scope(command)
            && !request.trim().is_empty()
            && expected_version >= 1
            && oid(target_head);
        let git_block = if shape_ok {
            require_commit_objects(observation, &[target_head])?
        } else {
            None
        };
        let mut tx = self.transaction()?;
        let outcome = if !shape_ok {
            BoundMergeOutcome::Blocked(MergeBindingBlock::InvalidInput)
        } else if !authorized_repository_action(tx.conn, command, StageAction::Dispatch)? {
            BoundMergeOutcome::Blocked(MergeBindingBlock::Denied)
        } else if let Some(bound) = binding(tx.conn, command.scope.company_id.as_str(), request)? {
            if bound.repository != command.repository_id
                || Some(bound.project.as_str())
                    != command.scope.project_id.as_ref().map(DomainId::as_str)
            {
                BoundMergeOutcome::Blocked(MergeBindingBlock::ScopeMismatch)
            } else if let Some(block) = observation_block(tx.conn, command, observation)? {
                BoundMergeOutcome::Blocked(block)
            } else {
                let submitter = RepositoryCommand {
                    actor: &bound.submitter,
                    ..*command
                };
                if !authorized_repository_action(tx.conn, &submitter, StageAction::Dispatch)? {
                    BoundMergeOutcome::Blocked(MergeBindingBlock::SubmitterDenied)
                } else if let Some(block) = git_block {
                    BoundMergeOutcome::Blocked(block)
                } else {
                    let base: String = tx.conn.query_row(
                        "SELECT base_target FROM merge_queue_items WHERE company_id=?1 AND request_id=?2",
                        params![command.scope.company_id.as_str(), request],
                        |r| r.get(0),
                    )?;
                    if base != target_head {
                        BoundMergeOutcome::Blocked(MergeBindingBlock::NeedsRebuild)
                    } else if tx.claim_merge_item_with_binding(
                        command.scope.company_id.as_str(),
                        request,
                        expected_version,
                        target_head,
                        true,
                    )? {
                        BoundMergeOutcome::Claimed
                    } else {
                        BoundMergeOutcome::Blocked(MergeBindingBlock::StateConflict)
                    }
                }
            }
        } else {
            let existing: bool = tx.conn.query_row("SELECT EXISTS(SELECT 1 FROM merge_queue_items WHERE company_id=?1 AND request_id=?2)",params![command.scope.company_id.as_str(),request],|r| r.get(0))?;
            BoundMergeOutcome::Blocked(if existing {
                MergeBindingBlock::LegacyUnbound
            } else {
                MergeBindingBlock::NotFound
            })
        };
        audit(
            tx.conn,
            command,
            request,
            AuditAction::ClaimRegisteredMerge,
            &outcome,
        )?;
        tx.commit()?;
        Ok(outcome)
    }

    /// 对已认领项做只读双亲检查。目录观察在事务外取得，不证明检查后现场仍相同。
    /// 双亲匹配只落不可变检查行，不改队列状态、不写验证记录、不接受、不更新 ref。
    pub fn inspect_claimed_merge(
        &mut self,
        command: &RepositoryCommand<'_>,
        request: &str,
        expected_version: i64,
        merge_commit: &str,
        observation: &RepositoryObservation,
    ) -> Result<BoundMergeOutcome, StoreError> {
        let shape_ok = valid_scope(command)
            && !request.trim().is_empty()
            && expected_version >= 1
            && oid(merge_commit);
        let git = if shape_ok {
            Some(inspect_claimed_parents(observation, merge_commit)?)
        } else {
            None
        };
        let tx = self.transaction()?;
        let outcome = if !shape_ok {
            BoundMergeOutcome::Blocked(MergeBindingBlock::InvalidInput)
        } else if !authorized_repository_action(tx.conn, command, StageAction::Dispatch)? {
            BoundMergeOutcome::Blocked(MergeBindingBlock::Denied)
        } else if let Some(bound) = binding(tx.conn, command.scope.company_id.as_str(), request)? {
            if bound.repository != command.repository_id
                || Some(bound.project.as_str())
                    != command.scope.project_id.as_ref().map(DomainId::as_str)
            {
                BoundMergeOutcome::Blocked(MergeBindingBlock::ScopeMismatch)
            } else if let Some(block) = observation_block(tx.conn, command, observation)? {
                BoundMergeOutcome::Blocked(block)
            } else {
                let submitter = RepositoryCommand {
                    actor: &bound.submitter,
                    ..*command
                };
                if !authorized_repository_action(tx.conn, &submitter, StageAction::Dispatch)? {
                    BoundMergeOutcome::Blocked(MergeBindingBlock::SubmitterDenied)
                } else {
                    let row: Option<(String, i64, String, String, Option<String>)> = tx.conn.query_row(
                        "SELECT q.state,q.version,q.candidate_head,q.base_target,(SELECT o.target_head FROM merge_queue_target_observations o WHERE o.company_id=q.company_id AND o.request_id=q.request_id AND o.queue_version=q.version) FROM merge_queue_items q WHERE q.company_id=?1 AND q.request_id=?2",
                        params![command.scope.company_id.as_str(), request],
                        |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?)),
                    ).optional()?;
                    match row {
                        None => BoundMergeOutcome::Blocked(MergeBindingBlock::NotFound),
                        Some((state, _, _, _, _)) if state != "verifying" => {
                            BoundMergeOutcome::Blocked(MergeBindingBlock::NotVerifying)
                        }
                        Some((_, version, _, _, _)) if version != expected_version => {
                            BoundMergeOutcome::Blocked(MergeBindingBlock::StateConflict)
                        }
                        Some((_, _, candidate, base, claimed)) => match git {
                            Some(Err(block)) => BoundMergeOutcome::Blocked(block),
                            Some(Ok((first, second))) => {
                                if claimed.as_deref() != Some(first.as_str())
                                    || base != first
                                    || candidate != second
                                {
                                    BoundMergeOutcome::Blocked(MergeBindingBlock::ParentMismatch)
                                } else {
                                    persist_inspection(
                                        tx.conn,
                                        command.scope.company_id.as_str(),
                                        request,
                                        expected_version,
                                        merge_commit,
                                        &first,
                                        &second,
                                    )?
                                }
                            }
                            None => BoundMergeOutcome::Blocked(MergeBindingBlock::InvalidInput),
                        },
                    }
                }
            }
        } else {
            let existing: bool = tx.conn.query_row("SELECT EXISTS(SELECT 1 FROM merge_queue_items WHERE company_id=?1 AND request_id=?2)",params![command.scope.company_id.as_str(),request],|r| r.get(0))?;
            BoundMergeOutcome::Blocked(if existing {
                MergeBindingBlock::LegacyUnbound
            } else {
                MergeBindingBlock::NotFound
            })
        };
        audit(
            tx.conn,
            command,
            request,
            AuditAction::InspectClaimedMerge,
            &outcome,
        )?;
        tx.commit()?;
        Ok(outcome)
    }

    /// 对已认领且已双亲检查的项核对合并树。目录观察在事务外取得。
    /// 树匹配只落不可变核对行，不改队列状态、不写验证记录、不接受、不更新 ref。
    pub fn check_claimed_merge_tree(
        &mut self,
        command: &RepositoryCommand<'_>,
        request: &str,
        expected_version: i64,
        merge_commit: &str,
        observation: &RepositoryObservation,
    ) -> Result<BoundMergeOutcome, StoreError> {
        let shape_ok = valid_scope(command)
            && !request.trim().is_empty()
            && expected_version >= 1
            && oid(merge_commit);
        let git = if shape_ok {
            Some(check_claimed_tree(observation, merge_commit)?)
        } else {
            None
        };
        let tx = self.transaction()?;
        let outcome = if !shape_ok {
            BoundMergeOutcome::Blocked(MergeBindingBlock::InvalidInput)
        } else if !authorized_repository_action(tx.conn, command, StageAction::Dispatch)? {
            BoundMergeOutcome::Blocked(MergeBindingBlock::Denied)
        } else if let Some(bound) = binding(tx.conn, command.scope.company_id.as_str(), request)? {
            if bound.repository != command.repository_id
                || Some(bound.project.as_str())
                    != command.scope.project_id.as_ref().map(DomainId::as_str)
            {
                BoundMergeOutcome::Blocked(MergeBindingBlock::ScopeMismatch)
            } else if let Some(block) = observation_block(tx.conn, command, observation)? {
                BoundMergeOutcome::Blocked(block)
            } else {
                let submitter = RepositoryCommand {
                    actor: &bound.submitter,
                    ..*command
                };
                if !authorized_repository_action(tx.conn, &submitter, StageAction::Dispatch)? {
                    BoundMergeOutcome::Blocked(MergeBindingBlock::SubmitterDenied)
                } else {
                    let row: Option<(String, i64)> = tx.conn.query_row(
                        "SELECT q.state,q.version FROM merge_queue_items q WHERE q.company_id=?1 AND q.request_id=?2",
                        params![command.scope.company_id.as_str(), request],
                        |r| Ok((r.get(0)?, r.get(1)?)),
                    ).optional()?;
                    match row {
                        None => BoundMergeOutcome::Blocked(MergeBindingBlock::NotFound),
                        Some((state, _)) if state != "verifying" => {
                            BoundMergeOutcome::Blocked(MergeBindingBlock::NotVerifying)
                        }
                        Some((_, version)) if version != expected_version => {
                            BoundMergeOutcome::Blocked(MergeBindingBlock::StateConflict)
                        }
                        Some(_) => {
                            let inspected: Option<String> = tx.conn.query_row(
                                "SELECT merge_commit FROM merge_queue_git_inspections WHERE company_id=?1 AND request_id=?2 AND queue_version=?3",
                                params![command.scope.company_id.as_str(), request, expected_version],
                                |r| r.get(0),
                            ).optional()?;
                            match inspected {
                                None => {
                                    BoundMergeOutcome::Blocked(MergeBindingBlock::NeedInspection)
                                }
                                Some(stored) if stored != merge_commit => {
                                    BoundMergeOutcome::Blocked(MergeBindingBlock::TreeCheckConflict)
                                }
                                Some(_) => match git {
                                    Some(Err(block)) => BoundMergeOutcome::Blocked(block),
                                    Some(Ok((merge_tree, computed_tree))) => persist_tree_check(
                                        tx.conn,
                                        command.scope.company_id.as_str(),
                                        request,
                                        expected_version,
                                        merge_commit,
                                        &merge_tree,
                                        &computed_tree,
                                    )?,
                                    None => {
                                        BoundMergeOutcome::Blocked(MergeBindingBlock::InvalidInput)
                                    }
                                },
                            }
                        }
                    }
                }
            }
        } else {
            let existing: bool = tx.conn.query_row("SELECT EXISTS(SELECT 1 FROM merge_queue_items WHERE company_id=?1 AND request_id=?2)",params![command.scope.company_id.as_str(),request],|r| r.get(0))?;
            BoundMergeOutcome::Blocked(if existing {
                MergeBindingBlock::LegacyUnbound
            } else {
                MergeBindingBlock::NotFound
            })
        };
        audit(
            tx.conn,
            command,
            request,
            AuditAction::CheckClaimedMergeTree,
            &outcome,
        )?;
        tx.commit()?;
        Ok(outcome)
    }

    /// 对已核对树的认领项在独立 worktree 上执行宿主命令。
    /// 命令通过只落不可变证据行，不改队列状态、不写 verification_records、不接受、不更新 ref。
    /// 重放不重新执行命令。
    #[allow(clippy::too_many_arguments)] // 命令清单与超时必须与认领身份分开传入
    pub fn verify_claimed_merge_host(
        &mut self,
        command: &RepositoryCommand<'_>,
        request: &str,
        expected_version: i64,
        merge_commit: &str,
        checks: &[VerificationCheckSpec],
        timeout_ms: u64,
        observation: &RepositoryObservation,
    ) -> Result<BoundMergeOutcome, StoreError> {
        let shape_ok = valid_scope(command)
            && !request.trim().is_empty()
            && expected_version >= 1
            && oid(merge_commit)
            && host_checks_ok(checks)
            && (HOST_CHECK_TIMEOUT_MIN_MS..=HOST_CHECK_TIMEOUT_MAX_MS).contains(&timeout_ms);
        let command_digest = shape_ok.then(|| host_command_digest(checks));
        {
            let tx = self.transaction()?;
            let outcome = if !shape_ok {
                Some(BoundMergeOutcome::Blocked(MergeBindingBlock::InvalidInput))
            } else if !authorized_repository_action(tx.conn, command, StageAction::Dispatch)? {
                Some(BoundMergeOutcome::Blocked(MergeBindingBlock::Denied))
            } else {
                match host_check_state(
                    tx.conn,
                    command,
                    request,
                    expected_version,
                    merge_commit,
                    command_digest.as_deref().unwrap(),
                    observation,
                )? {
                    HostCheckState::Blocked(reason) => Some(BoundMergeOutcome::Blocked(reason)),
                    HostCheckState::Replay => Some(BoundMergeOutcome::HostChecked),
                    HostCheckState::Ready => None,
                }
            };
            if let Some(outcome) = outcome {
                audit(
                    tx.conn,
                    command,
                    request,
                    AuditAction::VerifyClaimedMergeHost,
                    &outcome,
                )?;
                tx.commit()?;
                return Ok(outcome);
            }
        }
        let executed = run_claimed_host_checks(observation, merge_commit, checks, timeout_ms)?;
        let tx = self.transaction()?;
        let outcome = if !authorized_repository_action(tx.conn, command, StageAction::Dispatch)? {
            BoundMergeOutcome::Blocked(MergeBindingBlock::Denied)
        } else {
            match host_check_state(
                tx.conn,
                command,
                request,
                expected_version,
                merge_commit,
                command_digest.as_deref().unwrap(),
                observation,
            )? {
                HostCheckState::Blocked(reason) => BoundMergeOutcome::Blocked(reason),
                HostCheckState::Replay => BoundMergeOutcome::HostChecked,
                HostCheckState::Ready => match executed {
                    Err(block) => BoundMergeOutcome::Blocked(block),
                    Ok(result_digest) => persist_host_check(
                        tx.conn,
                        command.scope.company_id.as_str(),
                        request,
                        expected_version,
                        merge_commit,
                        command_digest.as_deref().unwrap(),
                        &result_digest,
                    )?,
                },
            }
        };
        audit(
            tx.conn,
            command,
            request,
            AuditAction::VerifyClaimedMergeHost,
            &outcome,
        )?;
        tx.commit()?;
        Ok(outcome)
    }

    /// 对已核对宿主命令且有计划来源的认领项执行 D5 验证并落 CAS / verification_records。
    /// JSON `verified` 只在最新记录为 Verified 时为真。不改队列、不写 D5 接受、不更新 ref。
    /// SHA 入队 `UnplannedRequest`。重放不重新执行命令。
    pub fn record_claimed_merge_verification(
        &mut self,
        command: &RepositoryCommand<'_>,
        input: RecordMergeVerificationInput<'_>,
        cas: &CasStore,
        observation: &RepositoryObservation,
    ) -> Result<BoundMergeOutcome, StoreError> {
        let RecordMergeVerificationInput {
            request,
            expected_version,
            merge_commit,
            checks,
            timeout_ms,
        } = input;
        let shape_ok = valid_scope(command)
            && !request.trim().is_empty()
            && expected_version >= 1
            && oid(merge_commit)
            && host_checks_ok(checks)
            && (HOST_CHECK_TIMEOUT_MIN_MS..=HOST_CHECK_TIMEOUT_MAX_MS).contains(&timeout_ms);
        let command_digest = shape_ok.then(|| host_command_digest(checks));
        let mut prepared = None;
        {
            let tx = self.transaction()?;
            let outcome = if !shape_ok {
                Some(BoundMergeOutcome::Blocked(MergeBindingBlock::InvalidInput))
            } else if !authorized_repository_action(tx.conn, command, StageAction::Dispatch)? {
                Some(BoundMergeOutcome::Blocked(MergeBindingBlock::Denied))
            } else {
                match merge_verification_state(
                    tx.conn,
                    command,
                    request,
                    expected_version,
                    merge_commit,
                    command_digest.as_deref().unwrap(),
                    observation,
                )? {
                    MergeVerificationState::Blocked(reason) => {
                        Some(BoundMergeOutcome::Blocked(reason))
                    }
                    MergeVerificationState::Replay { verified } => {
                        Some(BoundMergeOutcome::RecordedVerification { verified })
                    }
                    MergeVerificationState::Ready { rules, environment } => {
                        prepared = Some((rules, environment));
                        None
                    }
                }
            };
            if let Some(outcome) = outcome {
                audit(
                    tx.conn,
                    command,
                    request,
                    AuditAction::RecordClaimedMergeVerification,
                    &outcome,
                )?;
                tx.commit()?;
                return Ok(outcome);
            }
        }
        let Some((rules, environment)) = prepared else {
            return Ok(BoundMergeOutcome::Blocked(MergeBindingBlock::InvalidInput));
        };
        let executed = run_claimed_merge_verification(
            observation,
            command,
            merge_commit,
            checks,
            &rules,
            &environment,
            timeout_ms,
            cas,
        )?;
        let tx = self.transaction()?;
        let outcome = if !authorized_repository_action(tx.conn, command, StageAction::Dispatch)? {
            BoundMergeOutcome::Blocked(MergeBindingBlock::Denied)
        } else {
            match merge_verification_state(
                tx.conn,
                command,
                request,
                expected_version,
                merge_commit,
                command_digest.as_deref().unwrap(),
                observation,
            )? {
                MergeVerificationState::Blocked(reason) => BoundMergeOutcome::Blocked(reason),
                MergeVerificationState::Replay { verified } => {
                    BoundMergeOutcome::RecordedVerification { verified }
                }
                MergeVerificationState::Ready { .. } => match executed {
                    Err(block) => BoundMergeOutcome::Blocked(block),
                    Ok(executed) => persist_merge_verification(
                        &tx,
                        command,
                        request,
                        expected_version,
                        merge_commit,
                        command_digest.as_deref().unwrap(),
                        &executed,
                        observation,
                        cas,
                    )?,
                },
            }
        };
        audit(
            tx.conn,
            command,
            request,
            AuditAction::RecordClaimedMergeVerification,
            &outcome,
        )?;
        tx.commit()?;
        Ok(outcome)
    }

    /// 对已 D5 验证通过的认领项写入 D5 `acceptances`。
    /// 单事务、不执行 Git、不打开 CAS。不消费队列、不写 merge_queue_acceptances、不更新 ref。
    /// 调用方须有 Accept；Dispatch 不能接受。重放同 merge+revision。
    pub fn record_claimed_merge_acceptance(
        &mut self,
        command: &RepositoryCommand<'_>,
        request: &str,
        expected_version: i64,
        merge_commit: &str,
        observation: &RepositoryObservation,
    ) -> Result<BoundMergeOutcome, StoreError> {
        let shape_ok = valid_scope(command)
            && !request.trim().is_empty()
            && expected_version >= 1
            && oid(merge_commit);
        let tx = self.transaction()?;
        let outcome = if !shape_ok {
            BoundMergeOutcome::Blocked(MergeBindingBlock::InvalidInput)
        } else if !authorized_repository_action(tx.conn, command, StageAction::Accept)? {
            BoundMergeOutcome::Blocked(MergeBindingBlock::Denied)
        } else {
            match artifact_acceptance_state(
                tx.conn,
                command,
                request,
                expected_version,
                merge_commit,
                observation,
            )? {
                ArtifactAcceptanceState::Blocked(reason) => BoundMergeOutcome::Blocked(reason),
                ArtifactAcceptanceState::Replay => BoundMergeOutcome::RecordedAcceptance,
                ArtifactAcceptanceState::Ready { revision_id } => {
                    persist_merge_artifact_acceptance(
                        &tx,
                        command,
                        request,
                        expected_version,
                        merge_commit,
                        &revision_id,
                    )?
                }
            }
        };
        audit(
            tx.conn,
            command,
            request,
            AuditAction::RecordClaimedMergeArtifactAcceptance,
            &outcome,
        )?;
        tx.commit()?;
        Ok(outcome)
    }

    /// 对已 D5 接受的认领项核销内存队列 Git 票据。
    /// 重建过程内 MergeQueue，树匹配后 `finish_git_verification`。
    /// 不改队列状态、不写 merge_queue_acceptances、不更新 ref、不消费。
    /// 调用方须有 Accept；Dispatch 不能核销。重放同 merge。
    pub fn redeem_claimed_merge_ticket(
        &mut self,
        command: &RepositoryCommand<'_>,
        request: &str,
        expected_version: i64,
        merge_commit: &str,
        observation: &RepositoryObservation,
    ) -> Result<BoundMergeOutcome, StoreError> {
        let shape_ok = valid_scope(command)
            && !request.trim().is_empty()
            && expected_version >= 1
            && oid(merge_commit);
        let mut prepared = None;
        {
            let tx = self.transaction()?;
            let outcome = if !shape_ok {
                Some(BoundMergeOutcome::Blocked(MergeBindingBlock::InvalidInput))
            } else if !authorized_repository_action(tx.conn, command, StageAction::Accept)? {
                Some(BoundMergeOutcome::Blocked(MergeBindingBlock::Denied))
            } else {
                match redeem_state(
                    tx.conn,
                    command,
                    request,
                    expected_version,
                    merge_commit,
                    observation,
                )? {
                    RedeemState::Blocked(reason) => Some(BoundMergeOutcome::Blocked(reason)),
                    RedeemState::Replay => Some(BoundMergeOutcome::Redeemed),
                    RedeemState::Ready {
                        target_ref,
                        claimed_target,
                        candidate_head,
                        claims,
                        command_digest,
                    } => {
                        prepared = Some((
                            target_ref,
                            claimed_target,
                            candidate_head,
                            claims,
                            command_digest,
                        ));
                        None
                    }
                }
            };
            if let Some(outcome) = outcome {
                audit(
                    tx.conn,
                    command,
                    request,
                    AuditAction::RedeemClaimedMergeTicket,
                    &outcome,
                )?;
                tx.commit()?;
                return Ok(outcome);
            }
        }
        let Some((target_ref, claimed_target, candidate_head, claims, command_digest)) = prepared
        else {
            return Ok(BoundMergeOutcome::Blocked(MergeBindingBlock::InvalidInput));
        };
        let git_block = redeem_git_block(
            observation,
            request,
            &target_ref,
            &claimed_target,
            &candidate_head,
            merge_commit,
            &claims,
            &command_digest,
            command.at_ms,
        )?;
        let tx = self.transaction()?;
        let outcome = if !authorized_repository_action(tx.conn, command, StageAction::Accept)? {
            BoundMergeOutcome::Blocked(MergeBindingBlock::Denied)
        } else {
            match redeem_state(
                tx.conn,
                command,
                request,
                expected_version,
                merge_commit,
                observation,
            )? {
                RedeemState::Blocked(reason) => BoundMergeOutcome::Blocked(reason),
                RedeemState::Replay => BoundMergeOutcome::Redeemed,
                RedeemState::Ready { .. } => match git_block {
                    Some(reason) => BoundMergeOutcome::Blocked(reason),
                    None => persist_ticket_redemption(
                        tx.conn,
                        command.scope.company_id.as_str(),
                        request,
                        expected_version,
                        merge_commit,
                        &command_digest,
                    )?,
                },
            }
        };
        audit(
            tx.conn,
            command,
            request,
            AuditAction::RedeemClaimedMergeTicket,
            &outcome,
        )?;
        tx.commit()?;
        Ok(outcome)
    }

    /// 对已核对宿主命令的认领项用 expected-old 更新目标 ref。
    /// 更新只落不可变证据行，不改队列状态、不写 verification_records、不接受。
    /// 重放不再次执行 update-ref。
    pub fn update_claimed_merge_ref(
        &mut self,
        command: &RepositoryCommand<'_>,
        request: &str,
        expected_version: i64,
        merge_commit: &str,
        observation: &RepositoryObservation,
    ) -> Result<BoundMergeOutcome, StoreError> {
        let shape_ok = valid_scope(command)
            && !request.trim().is_empty()
            && expected_version >= 1
            && oid(merge_commit);
        let mut prepared = None;
        {
            let tx = self.transaction()?;
            let outcome = if !shape_ok {
                Some(BoundMergeOutcome::Blocked(MergeBindingBlock::InvalidInput))
            } else if !authorized_repository_action(tx.conn, command, StageAction::Dispatch)? {
                Some(BoundMergeOutcome::Blocked(MergeBindingBlock::Denied))
            } else {
                match ref_update_state(
                    tx.conn,
                    command,
                    request,
                    expected_version,
                    merge_commit,
                    observation,
                )? {
                    RefUpdateState::Blocked(reason) => Some(BoundMergeOutcome::Blocked(reason)),
                    RefUpdateState::Replay => Some(BoundMergeOutcome::RefUpdated),
                    RefUpdateState::Ready {
                        target_ref,
                        expected_old,
                    } => {
                        prepared = Some((target_ref, expected_old));
                        None
                    }
                }
            };
            if let Some(outcome) = outcome {
                audit(
                    tx.conn,
                    command,
                    request,
                    AuditAction::UpdateClaimedMergeRef,
                    &outcome,
                )?;
                tx.commit()?;
                return Ok(outcome);
            }
        }
        let Some((target_ref, expected_old)) = prepared else {
            return Ok(BoundMergeOutcome::Blocked(MergeBindingBlock::InvalidInput));
        };
        let git = crate::merge_queue::update_ref_expected_old(
            observation.common_directory(),
            &target_ref,
            merge_commit,
            &expected_old,
        )?;
        let tx = self.transaction()?;
        let outcome = if !authorized_repository_action(tx.conn, command, StageAction::Dispatch)? {
            BoundMergeOutcome::Blocked(MergeBindingBlock::Denied)
        } else {
            match ref_update_state(
                tx.conn,
                command,
                request,
                expected_version,
                merge_commit,
                observation,
            )? {
                RefUpdateState::Blocked(reason) => BoundMergeOutcome::Blocked(reason),
                RefUpdateState::Replay => BoundMergeOutcome::RefUpdated,
                RefUpdateState::Ready {
                    target_ref,
                    expected_old,
                } => match git {
                    crate::merge_queue::ExpectedOldUpdate::Updated
                    | crate::merge_queue::ExpectedOldUpdate::AlreadyAtNew => persist_ref_update(
                        tx.conn,
                        command.scope.company_id.as_str(),
                        request,
                        expected_version,
                        &target_ref,
                        &expected_old,
                        merge_commit,
                    )?,
                    crate::merge_queue::ExpectedOldUpdate::TargetMoved { .. } => {
                        BoundMergeOutcome::Blocked(MergeBindingBlock::TargetMoved)
                    }
                    crate::merge_queue::ExpectedOldUpdate::Symbolic => {
                        BoundMergeOutcome::Blocked(MergeBindingBlock::SymbolicTargetRef)
                    }
                    crate::merge_queue::ExpectedOldUpdate::Unavailable => {
                        BoundMergeOutcome::Blocked(MergeBindingBlock::RefUnavailable)
                    }
                },
            }
        };
        audit(
            tx.conn,
            command,
            request,
            AuditAction::UpdateClaimedMergeRef,
            &outcome,
        )?;
        tx.commit()?;
        Ok(outcome)
    }

    /// 对已按 expected-old 更新目标 ref 的认领项做独立接受。
    /// 接受只落不可变证据行，不改队列状态、不写 verification_records / D5 acceptances。
    /// 重放不再次读取 Git。调用方须有 Accept；Dispatch 不能接受。
    pub fn accept_claimed_merge(
        &mut self,
        command: &RepositoryCommand<'_>,
        request: &str,
        expected_version: i64,
        merge_commit: &str,
        observation: &RepositoryObservation,
    ) -> Result<BoundMergeOutcome, StoreError> {
        let shape_ok = valid_scope(command)
            && !request.trim().is_empty()
            && expected_version >= 1
            && oid(merge_commit);
        let mut prepared = None;
        {
            let tx = self.transaction()?;
            let outcome = if !shape_ok {
                Some(BoundMergeOutcome::Blocked(MergeBindingBlock::InvalidInput))
            } else if !authorized_repository_action(tx.conn, command, StageAction::Accept)? {
                Some(BoundMergeOutcome::Blocked(MergeBindingBlock::Denied))
            } else {
                match accept_state(
                    tx.conn,
                    command,
                    request,
                    expected_version,
                    merge_commit,
                    observation,
                )? {
                    AcceptState::Blocked(reason) => Some(BoundMergeOutcome::Blocked(reason)),
                    AcceptState::Replay => Some(BoundMergeOutcome::Accepted),
                    AcceptState::Ready {
                        target_ref,
                        expected_old,
                        new_commit,
                    } => {
                        prepared = Some((target_ref, expected_old, new_commit));
                        None
                    }
                }
            };
            if let Some(outcome) = outcome {
                audit(
                    tx.conn,
                    command,
                    request,
                    AuditAction::AcceptClaimedMerge,
                    &outcome,
                )?;
                tx.commit()?;
                return Ok(outcome);
            }
        }
        let Some((target_ref, expected_old, new_commit)) = prepared else {
            return Ok(BoundMergeOutcome::Blocked(MergeBindingBlock::InvalidInput));
        };
        let observed =
            crate::merge_queue::observe_direct_ref(observation.common_directory(), &target_ref);
        let git_block = match observed {
            crate::merge_queue::DirectRefObservation::Value(value) if value == new_commit => None,
            crate::merge_queue::DirectRefObservation::Value(_) => {
                Some(MergeBindingBlock::TargetMoved)
            }
            crate::merge_queue::DirectRefObservation::Symbolic => {
                Some(MergeBindingBlock::SymbolicTargetRef)
            }
            crate::merge_queue::DirectRefObservation::Unavailable => {
                Some(MergeBindingBlock::RefUnavailable)
            }
        };
        let tx = self.transaction()?;
        let outcome = if !authorized_repository_action(tx.conn, command, StageAction::Accept)? {
            BoundMergeOutcome::Blocked(MergeBindingBlock::Denied)
        } else {
            match accept_state(
                tx.conn,
                command,
                request,
                expected_version,
                merge_commit,
                observation,
            )? {
                AcceptState::Blocked(reason) => BoundMergeOutcome::Blocked(reason),
                AcceptState::Replay => BoundMergeOutcome::Accepted,
                AcceptState::Ready { .. } => match git_block {
                    Some(reason) => BoundMergeOutcome::Blocked(reason),
                    None => persist_acceptance(
                        tx.conn,
                        command.scope.company_id.as_str(),
                        request,
                        expected_version,
                        merge_commit,
                        &expected_old,
                        &new_commit,
                    )?,
                },
            }
        };
        audit(
            tx.conn,
            command,
            request,
            AuditAction::AcceptClaimedMerge,
            &outcome,
        )?;
        tx.commit()?;
        Ok(outcome)
    }

    /// 对已独立接受的认领项做生产队列消费。
    /// 落不可变消费行，并将队列标 rejected/'consumed' 以释放 FIFO；声明转为已接受占用。
    /// 不写 verification_records / D5 acceptances。重放不再次读取 Git。
    /// 调用方须有 Accept；Dispatch 不能消费。
    pub fn consume_claimed_merge(
        &mut self,
        command: &RepositoryCommand<'_>,
        request: &str,
        expected_version: i64,
        merge_commit: &str,
        observation: &RepositoryObservation,
    ) -> Result<BoundMergeOutcome, StoreError> {
        let shape_ok = valid_scope(command)
            && !request.trim().is_empty()
            && expected_version >= 1
            && oid(merge_commit);
        let mut prepared = None;
        {
            let tx = self.transaction()?;
            let outcome = if !shape_ok {
                Some(BoundMergeOutcome::Blocked(MergeBindingBlock::InvalidInput))
            } else if !authorized_repository_action(tx.conn, command, StageAction::Accept)? {
                Some(BoundMergeOutcome::Blocked(MergeBindingBlock::Denied))
            } else {
                match consume_state(
                    tx.conn,
                    command,
                    request,
                    expected_version,
                    merge_commit,
                    observation,
                )? {
                    ConsumeState::Blocked(reason) => Some(BoundMergeOutcome::Blocked(reason)),
                    ConsumeState::Replay => Some(BoundMergeOutcome::Consumed),
                    ConsumeState::Ready {
                        target_ref,
                        expected_old,
                        new_commit,
                    } => {
                        prepared = Some((target_ref, expected_old, new_commit));
                        None
                    }
                }
            };
            if let Some(outcome) = outcome {
                audit(
                    tx.conn,
                    command,
                    request,
                    AuditAction::ConsumeClaimedMerge,
                    &outcome,
                )?;
                tx.commit()?;
                return Ok(outcome);
            }
        }
        let Some((target_ref, expected_old, new_commit)) = prepared else {
            return Ok(BoundMergeOutcome::Blocked(MergeBindingBlock::InvalidInput));
        };
        let observed =
            crate::merge_queue::observe_direct_ref(observation.common_directory(), &target_ref);
        let git_block = match observed {
            crate::merge_queue::DirectRefObservation::Value(value) if value == new_commit => None,
            crate::merge_queue::DirectRefObservation::Value(_) => {
                Some(MergeBindingBlock::TargetMoved)
            }
            crate::merge_queue::DirectRefObservation::Symbolic => {
                Some(MergeBindingBlock::SymbolicTargetRef)
            }
            crate::merge_queue::DirectRefObservation::Unavailable => {
                Some(MergeBindingBlock::RefUnavailable)
            }
        };
        let tx = self.transaction()?;
        let outcome = if !authorized_repository_action(tx.conn, command, StageAction::Accept)? {
            BoundMergeOutcome::Blocked(MergeBindingBlock::Denied)
        } else {
            match consume_state(
                tx.conn,
                command,
                request,
                expected_version,
                merge_commit,
                observation,
            )? {
                ConsumeState::Blocked(reason) => BoundMergeOutcome::Blocked(reason),
                ConsumeState::Replay => BoundMergeOutcome::Consumed,
                ConsumeState::Ready { .. } => match git_block {
                    Some(reason) => BoundMergeOutcome::Blocked(reason),
                    None => persist_consumption(
                        tx.conn,
                        command.scope.company_id.as_str(),
                        request,
                        expected_version,
                        merge_commit,
                        &expected_old,
                        &new_commit,
                    )?,
                },
            }
        };
        audit(
            tx.conn,
            command,
            request,
            AuditAction::ConsumeClaimedMerge,
            &outcome,
        )?;
        tx.commit()?;
        Ok(outcome)
    }

    /// 目标前进后显式重建：写事务外构造新双亲提交，同事务拒绝旧项并入队新请求。
    /// 授权走 Dispatch；已接受或已消费拒绝。不更新 ref、不写 verification_records / D5。
    /// 重放不再次构造 Git。
    pub fn rebuild_stale_merge(
        &mut self,
        command: &RepositoryCommand<'_>,
        input: RebuildMergeInput<'_>,
        observation: &RepositoryObservation,
    ) -> Result<BoundMergeOutcome, StoreError> {
        let RebuildMergeInput {
            request,
            expected_version,
            new_request,
        } = input;
        let shape_ok = valid_scope(command)
            && !request.trim().is_empty()
            && !new_request.trim().is_empty()
            && new_request != request
            && expected_version >= 1;
        let mut prepared = None;
        {
            let tx = self.transaction()?;
            let outcome = if !shape_ok {
                Some(BoundMergeOutcome::Blocked(MergeBindingBlock::InvalidInput))
            } else if !authorized_repository_action(tx.conn, command, StageAction::Dispatch)? {
                Some(BoundMergeOutcome::Blocked(MergeBindingBlock::Denied))
            } else {
                match rebuild_state(tx.conn, command, input, observation)? {
                    RebuildState::Blocked(reason) => Some(BoundMergeOutcome::Blocked(reason)),
                    RebuildState::Replay {
                        merge_commit,
                        new_request,
                    } => Some(BoundMergeOutcome::Rebuilt {
                        merge_commit,
                        new_request,
                    }),
                    RebuildState::Ready {
                        target_ref,
                        prior_state,
                        prior_base,
                        candidate_head,
                        claims,
                        plan,
                    } => {
                        prepared = Some((
                            target_ref,
                            prior_state,
                            prior_base,
                            candidate_head,
                            claims,
                            plan,
                        ));
                        None
                    }
                }
            };
            if let Some(outcome) = outcome {
                audit(
                    tx.conn,
                    command,
                    request,
                    AuditAction::RebuildStaleMerge,
                    &outcome,
                )?;
                tx.commit()?;
                return Ok(outcome);
            }
        }
        let Some((target_ref, prior_state, prior_base, candidate_head, claims, plan)) = prepared
        else {
            return Ok(BoundMergeOutcome::Blocked(MergeBindingBlock::InvalidInput));
        };
        let observed =
            crate::merge_queue::observe_direct_ref(observation.common_directory(), &target_ref);
        let git = match observed {
            crate::merge_queue::DirectRefObservation::Value(value) if value == prior_base => {
                Err(MergeBindingBlock::NotStale)
            }
            crate::merge_queue::DirectRefObservation::Value(new_base) => {
                match crate::merge_queue::construct_rebuild_merge(
                    observation.common_directory(),
                    &new_base,
                    &candidate_head,
                )? {
                    crate::merge_queue::RebuildMergeConstruction::Commit { merge_commit } => {
                        Ok((new_base, merge_commit))
                    }
                    crate::merge_queue::RebuildMergeConstruction::Conflict => {
                        Err(MergeBindingBlock::TreeConflict)
                    }
                    crate::merge_queue::RebuildMergeConstruction::ObjectMissing => {
                        Err(MergeBindingBlock::ObjectMissing)
                    }
                    crate::merge_queue::RebuildMergeConstruction::NotCommit => {
                        Err(MergeBindingBlock::NotCommit)
                    }
                    crate::merge_queue::RebuildMergeConstruction::Invalid => {
                        Err(MergeBindingBlock::InvalidInput)
                    }
                }
            }
            crate::merge_queue::DirectRefObservation::Symbolic => {
                Err(MergeBindingBlock::SymbolicTargetRef)
            }
            crate::merge_queue::DirectRefObservation::Unavailable => {
                Err(MergeBindingBlock::RefUnavailable)
            }
        };
        let mut tx = self.transaction()?;
        let outcome = if !authorized_repository_action(tx.conn, command, StageAction::Dispatch)? {
            BoundMergeOutcome::Blocked(MergeBindingBlock::Denied)
        } else {
            match rebuild_state(tx.conn, command, input, observation)? {
                RebuildState::Blocked(reason) => BoundMergeOutcome::Blocked(reason),
                RebuildState::Replay {
                    merge_commit,
                    new_request,
                } => BoundMergeOutcome::Rebuilt {
                    merge_commit,
                    new_request,
                },
                RebuildState::Ready { .. } => match git {
                    Err(reason) => BoundMergeOutcome::Blocked(reason),
                    Ok((new_base, merge_commit)) => persist_rebuild(
                        &mut tx,
                        command,
                        RebuildPersist {
                            source: request,
                            version: expected_version,
                            new_request,
                            prior_state: &prior_state,
                            prior_base: &prior_base,
                            new_base: &new_base,
                            candidate_head: &candidate_head,
                            merge_commit: &merge_commit,
                            claims: &claims,
                            plan: plan.as_ref(),
                        },
                    )?,
                },
            }
        };
        audit(
            tx.conn,
            command,
            request,
            AuditAction::RebuildStaleMerge,
            &outcome,
        )?;
        tx.commit()?;
        Ok(outcome)
    }

    /// 显式撤回仍占 FIFO 或共享声明的历史无绑定项。
    /// 授权走 `access_record(ManageScope)`；Dispatch 不能撤回。已绑定项拒绝。
    /// 撤回将队列标 rejected 并落不可变治理行，不补绑、不写 Git、不写验证或接受。
    pub fn retire_unbound_merge(
        &mut self,
        command: &RepositoryCommand<'_>,
        request: &str,
        expected_version: i64,
        reason: &str,
    ) -> Result<BoundMergeOutcome, StoreError> {
        let reason = reason.trim();
        let shape_ok = valid_scope(command) && !request.trim().is_empty() && expected_version >= 1;
        let tx = self.transaction()?;
        let outcome = if !shape_ok || reason.is_empty() {
            BoundMergeOutcome::Blocked(MergeBindingBlock::InvalidInput)
        } else if !authorized_repository_action(tx.conn, command, StageAction::ManageScope)? {
            BoundMergeOutcome::Blocked(MergeBindingBlock::Denied)
        } else {
            match retire_state(tx.conn, command, request, expected_version, reason)? {
                RetireState::Blocked(reason) => BoundMergeOutcome::Blocked(reason),
                RetireState::Replay => BoundMergeOutcome::Retired,
                RetireState::Ready { prior_state } => persist_withdrawal(
                    tx.conn,
                    command.scope.company_id.as_str(),
                    request,
                    expected_version,
                    command.repository_id,
                    &prior_state,
                    reason,
                )?,
            }
        };
        audit(
            tx.conn,
            command,
            request,
            AuditAction::RetireUnboundMerge,
            &outcome,
        )?;
        tx.commit()?;
        Ok(outcome)
    }

    /// 持久登记已形成的 PlanRevision 事实。授权走 `access_record(ManageScope)`。
    /// 不调用 `revise()`，不重跑图准入，不持久化需求边。
    pub fn record_plan_revision(
        &mut self,
        command: &RepositoryCommand<'_>,
        revision: &PlanRevision,
    ) -> Result<BoundMergeOutcome, StoreError> {
        let revision_id = revision.revision_id.trim();
        let digest = revision.inputs_digest.trim();
        let mut packages = BTreeSet::new();
        let items_ok = !revision.items.is_empty()
            && revision.items.iter().all(|item| {
                !item.package_id.trim().is_empty()
                    && !item.assignee.trim().is_empty()
                    && packages.insert(item.package_id.trim())
                    && {
                        let mut seen = BTreeSet::new();
                        item.claims.iter().all(|claim| {
                            !claim.value.trim().is_empty()
                                && !claim.attempt.trim().is_empty()
                                && seen.insert((claim.kind, claim.value.as_str()))
                        })
                    }
            });
        let shape_ok =
            valid_scope(command) && !revision_id.is_empty() && !digest.is_empty() && items_ok;
        let tx = self.transaction()?;
        let outcome = if !shape_ok {
            BoundMergeOutcome::Blocked(MergeBindingBlock::InvalidInput)
        } else if !authorized_repository_action(tx.conn, command, StageAction::ManageScope)? {
            BoundMergeOutcome::Blocked(MergeBindingBlock::Denied)
        } else {
            persist_plan_revision(tx.conn, command, revision)?
        };
        audit(
            tx.conn,
            command,
            revision_id,
            AuditAction::RecordPlanRevision,
            &outcome,
        )?;
        tx.commit()?;
        Ok(outcome)
    }

    /// 从已登记计划项与候选绑定派生 candidate_head 与 claims 后入队。
    /// 授权走 Dispatch。调用方 SHA 入队不得升级为本路径。
    pub fn enqueue_planned_merge(
        &mut self,
        command: &RepositoryCommand<'_>,
        input: PlannedMergeInput<'_>,
        observation: &RepositoryObservation,
    ) -> Result<BoundMergeOutcome, StoreError> {
        let input = PlannedMergeInput {
            request: input.request.trim(),
            target_ref: input.target_ref,
            base_target: input.base_target,
            plan_revision_id: input.plan_revision_id.trim(),
            package_id: input.package_id.trim(),
            candidate_revision: input.candidate_revision.trim(),
        };
        let shape_ok = valid_scope(command)
            && !input.request.is_empty()
            && !input.plan_revision_id.is_empty()
            && !input.package_id.is_empty()
            && !input.candidate_revision.is_empty()
            && oid(input.base_target)
            && input.target_ref.starts_with("refs/heads/")
            && input.target_ref.len() > "refs/heads/".len()
            && !input.target_ref.bytes().any(|b| b.is_ascii_control());
        let peeked = if shape_ok {
            peek_candidate_commit(&self.conn, input.candidate_revision)?
        } else {
            None
        };
        let git_block = if shape_ok {
            match peeked.as_ref() {
                Some(Ok(commit)) => {
                    require_commit_objects(observation, &[commit, input.base_target])?
                }
                _ => require_commit_objects(observation, &[input.base_target])?,
            }
        } else {
            None
        };
        let mut tx = self.transaction()?;
        let outcome = if !shape_ok {
            BoundMergeOutcome::Blocked(MergeBindingBlock::InvalidInput)
        } else if !authorized_repository_action(tx.conn, command, StageAction::Dispatch)? {
            BoundMergeOutcome::Blocked(MergeBindingBlock::Denied)
        } else if let Some(block) = observation_block(tx.conn, command, observation)? {
            BoundMergeOutcome::Blocked(block)
        } else {
            planned_enqueue_state(
                &mut tx,
                command,
                input,
                peeked.as_ref().and_then(|row| row.as_deref().ok()),
                git_block,
            )?
        };
        audit(
            tx.conn,
            command,
            input.request,
            AuditAction::EnqueuePlannedMerge,
            &outcome,
        )?;
        tx.commit()?;
        Ok(outcome)
    }
}

fn git_commit_from_storage(kind: &str, storage_ref: &str) -> Option<String> {
    if kind != "external" {
        return None;
    }
    let (left, right) = storage_ref.rsplit_once('#')?;
    if left.starts_with("git:") && oid(right) {
        Some(right.to_string())
    } else {
        None
    }
}

fn peek_candidate_commit(
    conn: &rusqlite::Connection,
    revision: &str,
) -> Result<Option<Result<String, MergeBindingBlock>>, StoreError> {
    let row: Option<(String, String)> = conn
        .query_row(
            "SELECT r.storage_kind,r.storage_ref FROM delivery_candidate_bindings d JOIN artifact_revisions r ON r.revision_id=d.revision_id WHERE d.revision_id=?1",
            params![revision],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .optional()?;
    Ok(row.map(|(kind, storage_ref)| {
        git_commit_from_storage(&kind, &storage_ref).ok_or(MergeBindingBlock::CandidateMismatch)
    }))
}

fn shared_kind(text: &str) -> Option<SharedKind> {
    match text {
        "migration" => Some(SharedKind::Migration),
        "api-schema" => Some(SharedKind::ApiSchema),
        "public-type" => Some(SharedKind::PublicType),
        "event-schema" => Some(SharedKind::EventSchema),
        "root-dependency" => Some(SharedKind::RootDependency),
        "openspec" => Some(SharedKind::OpenSpec),
        _ => None,
    }
}

fn plan_content_matches(
    conn: &rusqlite::Connection,
    company: &str,
    revision_id: &str,
    items: &[PlanItem],
) -> Result<bool, StoreError> {
    let mut item_query = conn.prepare(
        "SELECT package_id,assignee FROM plan_revision_items WHERE company_id=?1 AND revision_id=?2 ORDER BY package_id",
    )?;
    let stored_items: Vec<(String, String)> = item_query
        .query_map(params![company, revision_id], |r| {
            Ok((r.get(0)?, r.get(1)?))
        })?
        .collect::<Result<_, _>>()?;
    drop(item_query);
    let mut incoming_items: Vec<(String, String)> = items
        .iter()
        .map(|item| {
            (
                item.package_id.trim().to_string(),
                item.assignee.trim().to_string(),
            )
        })
        .collect();
    incoming_items.sort();
    if stored_items != incoming_items {
        return Ok(false);
    }
    let mut claim_query = conn.prepare(
        "SELECT package_id,kind,value,attempt,note FROM plan_revision_claims WHERE company_id=?1 AND revision_id=?2 ORDER BY package_id,kind,value",
    )?;
    let stored_claims: Vec<(String, String, String, String, String)> = claim_query
        .query_map(params![company, revision_id], |r| {
            Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?))
        })?
        .collect::<Result<_, _>>()?;
    drop(claim_query);
    let mut incoming_claims: Vec<(String, String, String, String, String)> = items
        .iter()
        .flat_map(|item| {
            item.claims.iter().map(|claim| {
                (
                    item.package_id.trim().to_string(),
                    claim.kind.as_str().to_string(),
                    claim.value.clone(),
                    claim.attempt.clone(),
                    claim.note.clone(),
                )
            })
        })
        .collect();
    incoming_claims.sort();
    Ok(stored_claims == incoming_claims)
}

fn persist_plan_revision(
    conn: &rusqlite::Connection,
    command: &RepositoryCommand<'_>,
    revision: &PlanRevision,
) -> Result<BoundMergeOutcome, StoreError> {
    let company = command.scope.company_id.as_str();
    let project = command.scope.project_id.as_ref().unwrap().as_str();
    let revision_id = revision.revision_id.trim();
    let digest = revision.inputs_digest.trim();
    let existing: Option<(String, String)> = conn
        .query_row(
            "SELECT inputs_digest,project_id FROM plan_revisions WHERE company_id=?1 AND revision_id=?2",
            params![company, revision_id],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .optional()?;
    if let Some((stored_digest, stored_project)) = existing {
        if stored_project != project {
            return Ok(BoundMergeOutcome::Blocked(MergeBindingBlock::ScopeMismatch));
        }
        return Ok(
            if stored_digest == digest
                && plan_content_matches(conn, company, revision_id, &revision.items)?
            {
                BoundMergeOutcome::PlanRecorded
            } else {
                BoundMergeOutcome::Blocked(MergeBindingBlock::PlanConflict)
            },
        );
    }
    conn.execute(
        "INSERT INTO plan_revisions(company_id,revision_id,project_id,inputs_digest,accepted_by,accepted_at_ms) VALUES(?1,?2,?3,?4,?5,?6)",
        params![
            company,
            revision_id,
            project,
            digest,
            command.actor.id.as_str(),
            command.at_ms
        ],
    )?;
    for item in &revision.items {
        conn.execute(
            "INSERT INTO plan_revision_items(company_id,revision_id,package_id,assignee) VALUES(?1,?2,?3,?4)",
            params![
                company,
                revision_id,
                item.package_id.trim(),
                item.assignee.trim()
            ],
        )?;
        for claim in &item.claims {
            conn.execute(
                "INSERT INTO plan_revision_claims(company_id,revision_id,package_id,kind,value,attempt,note) VALUES(?1,?2,?3,?4,?5,?6,?7)",
                params![
                    company,
                    revision_id,
                    item.package_id.trim(),
                    claim.kind.as_str(),
                    claim.value,
                    claim.attempt,
                    claim.note
                ],
            )?;
        }
    }
    Ok(BoundMergeOutcome::PlanRecorded)
}

fn load_plan_claims(
    conn: &rusqlite::Connection,
    company: &str,
    revision_id: &str,
    package_id: &str,
) -> Result<Option<Vec<SharedClaim>>, StoreError> {
    let exists: bool = conn.query_row(
        "SELECT EXISTS(SELECT 1 FROM plan_revision_items WHERE company_id=?1 AND revision_id=?2 AND package_id=?3)",
        params![company, revision_id, package_id],
        |r| r.get(0),
    )?;
    if !exists {
        return Ok(None);
    }
    let mut query = conn.prepare(
        "SELECT kind,value,attempt,note FROM plan_revision_claims WHERE company_id=?1 AND revision_id=?2 AND package_id=?3 ORDER BY kind,value",
    )?;
    let claims = query
        .query_map(params![company, revision_id, package_id], |r| {
            Ok((
                r.get::<_, String>(0)?,
                r.get::<_, String>(1)?,
                r.get::<_, String>(2)?,
                r.get::<_, String>(3)?,
            ))
        })?
        .collect::<Result<Vec<_>, _>>()?;
    let mut parsed = Vec::with_capacity(claims.len());
    for (kind, value, attempt, note) in claims {
        let Some(kind) = shared_kind(&kind) else {
            return Ok(None);
        };
        parsed.push(SharedClaim {
            kind,
            value,
            attempt,
            note,
        });
    }
    Ok(Some(parsed))
}

fn plan_source(
    conn: &rusqlite::Connection,
    company: &str,
    request: &str,
) -> Result<Option<(String, String, String, String)>, StoreError> {
    conn.query_row(
        "SELECT plan_revision_id,package_id,candidate_revision,candidate_commit FROM merge_queue_plan_sources WHERE company_id=?1 AND request_id=?2",
        params![company, request],
        |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)),
    )
    .optional()
    .map_err(StoreError::from)
}

fn planned_enqueue_state(
    tx: &mut UnitOfWork<'_>,
    command: &RepositoryCommand<'_>,
    input: PlannedMergeInput<'_>,
    peeked: Option<&str>,
    git_block: Option<MergeBindingBlock>,
) -> Result<BoundMergeOutcome, StoreError> {
    let PlannedMergeInput {
        request,
        target_ref,
        base_target,
        plan_revision_id,
        package_id,
        candidate_revision,
    } = input;
    let company = command.scope.company_id.as_str();
    let project = command.scope.project_id.as_ref().unwrap().as_str();
    let plan_project: Option<String> = tx
        .conn
        .query_row(
            "SELECT project_id FROM plan_revisions WHERE company_id=?1 AND revision_id=?2",
            params![company, plan_revision_id],
            |r| r.get(0),
        )
        .optional()?;
    let Some(plan_project) = plan_project else {
        return Ok(BoundMergeOutcome::Blocked(MergeBindingBlock::NeedPlan));
    };
    if plan_project != project {
        return Ok(BoundMergeOutcome::Blocked(MergeBindingBlock::ScopeMismatch));
    }
    let Some(claims) = load_plan_claims(tx.conn, company, plan_revision_id, package_id)? else {
        return Ok(BoundMergeOutcome::Blocked(
            MergeBindingBlock::PackageMismatch,
        ));
    };
    let candidate: Option<(String, String, String)> = tx
        .conn
        .query_row(
            "SELECT company_id,project_id,work_package_revision FROM delivery_candidate_bindings WHERE revision_id=?1",
            params![candidate_revision],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
        )
        .optional()?;
    let Some((candidate_company, candidate_project, work_package)) = candidate else {
        return Ok(BoundMergeOutcome::Blocked(MergeBindingBlock::NeedCandidate));
    };
    if candidate_company != company || candidate_project != project {
        return Ok(BoundMergeOutcome::Blocked(MergeBindingBlock::ScopeMismatch));
    }
    if work_package != package_id {
        return Ok(BoundMergeOutcome::Blocked(
            MergeBindingBlock::PackageMismatch,
        ));
    }
    let stored: Option<(String, String)> = tx
        .conn
        .query_row(
            "SELECT storage_kind,storage_ref FROM artifact_revisions WHERE revision_id=?1",
            params![candidate_revision],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .optional()?;
    let Some((storage_kind, storage_ref)) = stored else {
        return Ok(BoundMergeOutcome::Blocked(
            MergeBindingBlock::CandidateMismatch,
        ));
    };
    let Some(candidate_head) = git_commit_from_storage(&storage_kind, &storage_ref) else {
        return Ok(BoundMergeOutcome::Blocked(
            MergeBindingBlock::CandidateMismatch,
        ));
    };
    if peeked != Some(candidate_head.as_str()) {
        return Ok(BoundMergeOutcome::Blocked(
            MergeBindingBlock::CandidateMismatch,
        ));
    }
    if let Some(block) = git_block {
        return Ok(BoundMergeOutcome::Blocked(block));
    }
    let existing: bool = tx.conn.query_row(
        "SELECT EXISTS(SELECT 1 FROM merge_queue_items WHERE company_id=?1 AND request_id=?2)",
        params![company, request],
        |r| r.get(0),
    )?;
    let bound = binding(tx.conn, company, request)?;
    let source = plan_source(tx.conn, company, request)?;
    if existing && bound.is_none() {
        return Ok(BoundMergeOutcome::Blocked(MergeBindingBlock::LegacyUnbound));
    }
    if existing && source.is_none() {
        return Ok(BoundMergeOutcome::Blocked(
            MergeBindingBlock::UnplannedRequest,
        ));
    }
    if let Some((stored_plan, stored_package, stored_revision, stored_commit)) = source.as_ref()
        && (stored_plan != plan_revision_id
            || stored_package != package_id
            || stored_revision != candidate_revision
            || stored_commit != &candidate_head)
    {
        return Ok(BoundMergeOutcome::Blocked(
            MergeBindingBlock::PlanSourceConflict,
        ));
    }
    if bound.is_some_and(|b| {
        b.repository != command.repository_id
            || Some(b.project.as_str()) != Some(project)
            || b.submitter.id != command.actor.id
            || b.submitter.kind != command.actor.kind
    }) {
        return Ok(BoundMergeOutcome::Blocked(
            MergeBindingBlock::BindingConflict,
        ));
    }
    let item = MergeQueueInput {
        company_id: company.into(),
        repository_id: command.repository_id.into(),
        target_ref: target_ref.into(),
        request_id: request.into(),
        candidate_head: candidate_head.clone(),
        base_target: base_target.into(),
    };
    let result = tx.enqueue_merge_item(&item, &claims)?;
    if result == MergeEnqueueOutcome::Queued {
        tx.conn.execute(
            "INSERT INTO merge_repository_bindings(company_id,request_id,repository_id,project_id,requested_by,requested_by_kind,bound_at_ms) VALUES(?1,?2,?3,?4,?5,?6,?7)",
            params![
                company,
                request,
                command.repository_id,
                project,
                command.actor.id.as_str(),
                kind(command.actor),
                command.at_ms
            ],
        )?;
        tx.conn.execute(
            "INSERT INTO merge_queue_plan_sources(company_id,request_id,plan_revision_id,package_id,candidate_revision,candidate_commit) VALUES(?1,?2,?3,?4,?5,?6)",
            params![
                company,
                request,
                plan_revision_id,
                package_id,
                candidate_revision,
                candidate_head
            ],
        )?;
    }
    Ok(BoundMergeOutcome::Queue(result))
}

fn persist_inspection(
    conn: &rusqlite::Connection,
    company: &str,
    request: &str,
    version: i64,
    merge_commit: &str,
    target_parent: &str,
    candidate_parent: &str,
) -> Result<BoundMergeOutcome, StoreError> {
    let existing: Option<String> = conn.query_row(
        "SELECT merge_commit FROM merge_queue_git_inspections WHERE company_id=?1 AND request_id=?2 AND queue_version=?3",
        params![company, request, version],
        |r| r.get(0),
    ).optional()?;
    if let Some(stored) = existing {
        return Ok(if stored == merge_commit {
            BoundMergeOutcome::Inspected
        } else {
            BoundMergeOutcome::Blocked(MergeBindingBlock::InspectionConflict)
        });
    }
    match conn.execute(
        "INSERT INTO merge_queue_git_inspections(company_id,request_id,queue_version,merge_commit,target_parent,candidate_parent) VALUES(?1,?2,?3,?4,?5,?6)",
        params![company, request, version, merge_commit, target_parent, candidate_parent],
    ) {
        Ok(_) => Ok(BoundMergeOutcome::Inspected),
        Err(err) if is_unique_violation(&err) => {
            let stored: Option<String> = conn.query_row(
                "SELECT merge_commit FROM merge_queue_git_inspections WHERE company_id=?1 AND request_id=?2 AND queue_version=?3",
                params![company, request, version],
                |r| r.get(0),
            ).optional()?;
            match stored {
                Some(stored) if stored == merge_commit => Ok(BoundMergeOutcome::Inspected),
                Some(_) => Ok(BoundMergeOutcome::Blocked(MergeBindingBlock::InspectionConflict)),
                None => Err(err.into()),
            }
        }
        Err(err) => Err(err.into()),
    }
}

fn persist_tree_check(
    conn: &rusqlite::Connection,
    company: &str,
    request: &str,
    version: i64,
    merge_commit: &str,
    merge_tree: &str,
    computed_tree: &str,
) -> Result<BoundMergeOutcome, StoreError> {
    let existing: Option<String> = conn.query_row(
        "SELECT merge_commit FROM merge_queue_tree_checks WHERE company_id=?1 AND request_id=?2 AND queue_version=?3",
        params![company, request, version],
        |r| r.get(0),
    ).optional()?;
    if let Some(stored) = existing {
        return Ok(if stored == merge_commit {
            BoundMergeOutcome::TreeChecked
        } else {
            BoundMergeOutcome::Blocked(MergeBindingBlock::TreeCheckConflict)
        });
    }
    match conn.execute(
        "INSERT INTO merge_queue_tree_checks(company_id,request_id,queue_version,merge_commit,merge_tree,computed_tree) VALUES(?1,?2,?3,?4,?5,?6)",
        params![company, request, version, merge_commit, merge_tree, computed_tree],
    ) {
        Ok(_) => Ok(BoundMergeOutcome::TreeChecked),
        Err(err) if is_unique_violation(&err) => {
            let stored: Option<String> = conn.query_row(
                "SELECT merge_commit FROM merge_queue_tree_checks WHERE company_id=?1 AND request_id=?2 AND queue_version=?3",
                params![company, request, version],
                |r| r.get(0),
            ).optional()?;
            match stored {
                Some(stored) if stored == merge_commit => Ok(BoundMergeOutcome::TreeChecked),
                Some(_) => Ok(BoundMergeOutcome::Blocked(MergeBindingBlock::TreeCheckConflict)),
                None => Err(err.into()),
            }
        }
        Err(err) => Err(err.into()),
    }
}

fn persist_host_check(
    conn: &rusqlite::Connection,
    company: &str,
    request: &str,
    version: i64,
    merge_commit: &str,
    command_digest: &str,
    result_digest: &str,
) -> Result<BoundMergeOutcome, StoreError> {
    let existing: Option<(String, String)> = conn.query_row(
        "SELECT merge_commit,command_digest FROM merge_queue_host_checks WHERE company_id=?1 AND request_id=?2 AND queue_version=?3",
        params![company, request, version],
        |r| Ok((r.get(0)?, r.get(1)?)),
    ).optional()?;
    if let Some((stored_merge, stored_cmd)) = existing {
        return Ok(
            if stored_merge == merge_commit && stored_cmd == command_digest {
                BoundMergeOutcome::HostChecked
            } else {
                BoundMergeOutcome::Blocked(MergeBindingBlock::HostCheckConflict)
            },
        );
    }
    match conn.execute(
        "INSERT INTO merge_queue_host_checks(company_id,request_id,queue_version,merge_commit,command_digest,result_digest) VALUES(?1,?2,?3,?4,?5,?6)",
        params![company, request, version, merge_commit, command_digest, result_digest],
    ) {
        Ok(_) => Ok(BoundMergeOutcome::HostChecked),
        Err(err) if is_unique_violation(&err) => {
            let stored: Option<(String, String)> = conn.query_row(
                "SELECT merge_commit,command_digest FROM merge_queue_host_checks WHERE company_id=?1 AND request_id=?2 AND queue_version=?3",
                params![company, request, version],
                |r| Ok((r.get(0)?, r.get(1)?)),
            ).optional()?;
            match stored {
                Some((stored_merge, stored_cmd))
                    if stored_merge == merge_commit && stored_cmd == command_digest =>
                {
                    Ok(BoundMergeOutcome::HostChecked)
                }
                Some(_) => Ok(BoundMergeOutcome::Blocked(MergeBindingBlock::HostCheckConflict)),
                None => Err(err.into()),
            }
        }
        Err(err) => Err(err.into()),
    }
}

enum MergeVerificationState {
    Blocked(MergeBindingBlock),
    Replay {
        verified: bool,
    },
    Ready {
        rules: DomainId,
        environment: DomainId,
    },
}

fn merge_verification_state(
    conn: &rusqlite::Connection,
    command: &RepositoryCommand<'_>,
    request: &str,
    expected_version: i64,
    merge_commit: &str,
    command_digest: &str,
    observation: &RepositoryObservation,
) -> Result<MergeVerificationState, StoreError> {
    let bound = match binding(conn, command.scope.company_id.as_str(), request)? {
        Some(bound) => bound,
        None => {
            let existing: bool = conn.query_row(
                "SELECT EXISTS(SELECT 1 FROM merge_queue_items WHERE company_id=?1 AND request_id=?2)",
                params![command.scope.company_id.as_str(), request],
                |r| r.get(0),
            )?;
            return Ok(MergeVerificationState::Blocked(if existing {
                MergeBindingBlock::LegacyUnbound
            } else {
                MergeBindingBlock::NotFound
            }));
        }
    };
    if bound.repository != command.repository_id
        || Some(bound.project.as_str()) != command.scope.project_id.as_ref().map(DomainId::as_str)
    {
        return Ok(MergeVerificationState::Blocked(
            MergeBindingBlock::ScopeMismatch,
        ));
    }
    if let Some(block) = observation_block(conn, command, observation)? {
        return Ok(MergeVerificationState::Blocked(block));
    }
    let submitter = RepositoryCommand {
        actor: &bound.submitter,
        ..*command
    };
    if !authorized_repository_action(conn, &submitter, StageAction::Dispatch)? {
        return Ok(MergeVerificationState::Blocked(
            MergeBindingBlock::SubmitterDenied,
        ));
    }
    let row: Option<(String, i64)> = conn.query_row(
        "SELECT q.state,q.version FROM merge_queue_items q WHERE q.company_id=?1 AND q.request_id=?2",
        params![command.scope.company_id.as_str(), request],
        |r| Ok((r.get(0)?, r.get(1)?)),
    ).optional()?;
    match row {
        None => Ok(MergeVerificationState::Blocked(MergeBindingBlock::NotFound)),
        Some((state, _)) if state != "verifying" => Ok(MergeVerificationState::Blocked(
            MergeBindingBlock::NotVerifying,
        )),
        Some((_, version)) if version != expected_version => Ok(MergeVerificationState::Blocked(
            MergeBindingBlock::StateConflict,
        )),
        Some(_) => {
            if plan_source(conn, command.scope.company_id.as_str(), request)?.is_none() {
                return Ok(MergeVerificationState::Blocked(
                    MergeBindingBlock::UnplannedRequest,
                ));
            }
            let host: Option<(String, String)> = conn.query_row(
                "SELECT merge_commit,command_digest FROM merge_queue_host_checks WHERE company_id=?1 AND request_id=?2 AND queue_version=?3",
                params![command.scope.company_id.as_str(), request, expected_version],
                |r| Ok((r.get(0)?, r.get(1)?)),
            ).optional()?;
            match host {
                None => Ok(MergeVerificationState::Blocked(
                    MergeBindingBlock::NeedHostCheck,
                )),
                Some((stored_merge, stored_cmd))
                    if stored_merge != merge_commit || stored_cmd != command_digest =>
                {
                    Ok(MergeVerificationState::Blocked(
                        MergeBindingBlock::HostCheckConflict,
                    ))
                }
                Some(_) => {
                    let existing: Option<(String, String, String)> = conn.query_row(
                        "SELECT merge_commit,command_digest,record_id FROM merge_queue_verifications WHERE company_id=?1 AND request_id=?2 AND queue_version=?3",
                        params![command.scope.company_id.as_str(), request, expected_version],
                        |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
                    ).optional()?;
                    match existing {
                        None => match merge_verification_rules(conn, command, request)? {
                            Err(block) => Ok(MergeVerificationState::Blocked(block)),
                            Ok((rules, environment)) => {
                                Ok(MergeVerificationState::Ready { rules, environment })
                            }
                        },
                        Some((stored_merge, stored_cmd, record_id))
                            if stored_merge == merge_commit && stored_cmd == command_digest =>
                        {
                            let state: String = conn.query_row(
                                "SELECT state FROM verification_records WHERE record_id=?1 AND company_id=?2",
                                params![record_id, command.scope.company_id.as_str()],
                                |r| r.get(0),
                            )?;
                            Ok(MergeVerificationState::Replay {
                                verified: state == "verified",
                            })
                        }
                        Some(_) => Ok(MergeVerificationState::Blocked(
                            MergeBindingBlock::VerificationConflict,
                        )),
                    }
                }
            }
        }
    }
}

fn merge_verification_rules(
    conn: &rusqlite::Connection,
    command: &RepositoryCommand<'_>,
    request: &str,
) -> Result<Result<(DomainId, DomainId), MergeBindingBlock>, StoreError> {
    let Some((_, _, candidate_revision, _)) =
        plan_source(conn, command.scope.company_id.as_str(), request)?
    else {
        return Ok(Err(MergeBindingBlock::UnplannedRequest));
    };
    let row: Option<(String, String, String)> = conn.query_row(
        "SELECT d.verification_rules,d.target_environment,d.company_id FROM delivery_candidate_bindings d WHERE d.revision_id=?1",
        params![candidate_revision],
        |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
    ).optional()?;
    match row {
        None => Ok(Err(MergeBindingBlock::NeedCandidate)),
        Some((_, _, company)) if company != command.scope.company_id.as_str() => {
            Ok(Err(MergeBindingBlock::ScopeMismatch))
        }
        Some((rules, environment, _)) => Ok(Ok((DomainId::new(rules), DomainId::new(environment)))),
    }
}

#[allow(clippy::too_many_arguments)]
fn run_claimed_merge_verification(
    observation: &RepositoryObservation,
    command: &RepositoryCommand<'_>,
    merge_commit: &str,
    checks: &[VerificationCheckSpec],
    rules: &DomainId,
    environment: &DomainId,
    timeout_ms: u64,
    cas: &CasStore,
) -> Result<Result<ExecutedVerification, MergeBindingBlock>, StoreError> {
    match crate::merge_queue::lookup_commit_object(observation.common_directory(), merge_commit)? {
        crate::merge_queue::CommitObjectLookup::Commit => {}
        crate::merge_queue::CommitObjectLookup::Missing => {
            return Ok(Err(MergeBindingBlock::ObjectMissing));
        }
        crate::merge_queue::CommitObjectLookup::NotCommit => {
            return Ok(Err(MergeBindingBlock::NotCommit));
        }
    }
    let worktree = DetachedMergeWorktree::add(observation.common_directory(), merge_commit)?;
    let project = command.scope.project_id.as_ref().unwrap().as_str();
    match crate::delivery_verification::execute_verification(
        &worktree.path,
        command.scope.company_id.as_str(),
        project,
        checks,
        rules,
        environment,
        &command.actor.id,
        timeout_ms,
        command.at_ms,
        cas,
    ) {
        Ok(executed)
            if executed.report.passed
                && executed.commit == merge_commit
                && executed
                    .receipt()
                    .matches_company(command.scope.company_id.as_str())
                && executed.receipt().matches_project(project)
                && executed
                    .receipt()
                    .matches_repository(observation.common_directory()) =>
        {
            Ok(Ok(executed))
        }
        Ok(_) => Ok(Err(MergeBindingBlock::VerificationFailed)),
        Err(crate::delivery_verification::VerificationExecutionError::Store(err)) => Err(err),
        Err(crate::delivery_verification::VerificationExecutionError::EmptyChecks)
        | Err(crate::delivery_verification::VerificationExecutionError::EmptyCompany)
        | Err(crate::delivery_verification::VerificationExecutionError::EmptyProject) => {
            Ok(Err(MergeBindingBlock::InvalidInput))
        }
        Err(_) => Ok(Err(MergeBindingBlock::VerificationFailed)),
    }
}

fn merge_combination_id(
    request: &str,
    merge: &str,
    candidate: &str,
    base: &str,
    package: &str,
    rules: &str,
    environment: &str,
) -> DomainId {
    let canonical = format!(
        "bod.merge-queue-combination/1\nrequest:{request}\nmerge:{merge}\ncandidate:{candidate}\nbase:{base}\npackage:{package}\nrules:{rules}\nenvironment:{environment}"
    );
    DomainId::new(format!(
        "merge-{}",
        &crate::domain::artifact::sha256_hex(canonical.as_bytes())[..16]
    ))
}

#[allow(clippy::too_many_arguments)]
fn persist_merge_verification(
    tx: &UnitOfWork<'_>,
    command: &RepositoryCommand<'_>,
    request: &str,
    version: i64,
    merge_commit: &str,
    command_digest: &str,
    executed: &ExecutedVerification,
    observation: &RepositoryObservation,
    cas: &CasStore,
) -> Result<BoundMergeOutcome, StoreError> {
    let company = command.scope.company_id.as_str();
    let project = command.scope.project_id.as_ref().unwrap().as_str();
    let existing: Option<(String, String, String)> = tx.conn.query_row(
        "SELECT merge_commit,command_digest,record_id FROM merge_queue_verifications WHERE company_id=?1 AND request_id=?2 AND queue_version=?3",
        params![company, request, version],
        |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
    ).optional()?;
    if let Some((stored_merge, stored_cmd, record_id)) = existing {
        return Ok(
            if stored_merge == merge_commit && stored_cmd == command_digest {
                let state: String = tx.conn.query_row(
                    "SELECT state FROM verification_records WHERE record_id=?1 AND company_id=?2",
                    params![record_id, company],
                    |r| r.get(0),
                )?;
                BoundMergeOutcome::RecordedVerification {
                    verified: state == "verified",
                }
            } else {
                BoundMergeOutcome::Blocked(MergeBindingBlock::VerificationConflict)
            },
        );
    }
    let Some((_, package_id, candidate_revision, candidate_commit)) =
        plan_source(tx.conn, company, request)?
    else {
        return Ok(BoundMergeOutcome::Blocked(
            MergeBindingBlock::UnplannedRequest,
        ));
    };
    let Some(feature) = tx.candidate_binding(&candidate_revision)? else {
        return Ok(BoundMergeOutcome::Blocked(MergeBindingBlock::NeedCandidate));
    };
    if feature.company_id != company || feature.project_id != project {
        return Ok(BoundMergeOutcome::Blocked(MergeBindingBlock::ScopeMismatch));
    }
    let Some(feature_revision) = tx.get_artifact_revision(&candidate_revision)? else {
        return Ok(BoundMergeOutcome::Blocked(MergeBindingBlock::NeedCandidate));
    };
    let queue: (String, String) = tx.conn.query_row(
        "SELECT candidate_head,base_target FROM merge_queue_items WHERE company_id=?1 AND request_id=?2",
        params![company, request],
        |r| Ok((r.get(0)?, r.get(1)?)),
    )?;
    if queue.0 != candidate_commit {
        return Ok(BoundMergeOutcome::Blocked(
            MergeBindingBlock::CandidateMismatch,
        ));
    }
    let revision_id = DomainId::new(format!("git-{merge_commit}"));
    let digest = Digest::of_bytes(format!("git-commit:{merge_commit}").as_bytes());
    let locator = format!(
        "git:{}#{merge_commit}",
        observation.common_directory().display()
    );
    let combination = merge_combination_id(
        request,
        merge_commit,
        &queue.0,
        &queue.1,
        package_id.trim(),
        feature.binding.verification_rules.as_str(),
        feature.binding.target_environment.as_str(),
    );
    let binding = AcceptanceBinding {
        work_package_revision: feature.binding.work_package_revision.clone(),
        input_baseline: feature.binding.input_baseline.clone(),
        artifact_revision: revision_id.clone(),
        verification_rules: feature.binding.verification_rules.clone(),
        target_environment: feature.binding.target_environment.clone(),
        merge_combination: Some(combination),
    };
    let produced_by = feature_revision.produced_by.clone();
    match tx.get_artifact_revision(revision_id.as_str())? {
        Some(existing)
            if existing.digest != digest
                || existing.produced_by != produced_by
                || existing.artifact_id != feature.artifact_id
                || !existing.storage.is_external()
                || !existing
                    .storage
                    .as_str()
                    .ends_with(&format!("#{merge_commit}")) =>
        {
            return Ok(BoundMergeOutcome::Blocked(
                MergeBindingBlock::VerificationConflict,
            ));
        }
        Some(_) => {
            if let Some(persisted) = tx.candidate_binding(revision_id.as_str())? {
                if persisted.binding != binding
                    || persisted.company_id != company
                    || persisted.project_id != project
                    || persisted.artifact_id != feature.artifact_id
                {
                    return Ok(BoundMergeOutcome::Blocked(
                        MergeBindingBlock::VerificationConflict,
                    ));
                }
            } else {
                tx.insert_candidate_binding(&CandidateBindingRow {
                    company_id: company.to_string(),
                    project_id: project.to_string(),
                    artifact_id: feature.artifact_id.clone(),
                    binding: binding.clone(),
                })?;
            }
        }
        None => {
            register_external_revision_in(
                tx,
                company,
                &feature.artifact_id,
                &revision_id,
                Some(DomainId::new(candidate_revision.clone())),
                &locator,
                digest.clone(),
                merge_commit.len() as i64,
                "application/vnd.bod.git-commit",
                &produced_by,
                &format!("sha256(git-commit:{merge_commit})"),
                command.at_ms,
            )
            .map_err(acceptance_store_err)?;
            tx.insert_candidate_binding(&CandidateBindingRow {
                company_id: company.to_string(),
                project_id: project.to_string(),
                artifact_id: feature.artifact_id.clone(),
                binding: binding.clone(),
            })?;
        }
    }
    let candidate = DeliveryCandidate {
        company_id: DomainId::new(company),
        project_id: DomainId::new(project),
        repository_common_dir: observation.common_directory().to_path_buf(),
        artifact_id: feature.artifact_id.clone(),
        revision_id: revision_id.clone(),
        commit: merge_commit.to_string(),
        binding: binding.clone(),
        original_binding: binding.clone(),
        produced_by: produced_by.clone(),
        digest,
    };
    let mut report = executed.report.clone();
    report.evidence_refs = executed.evidence_refs();
    report.execution_receipt = Some(executed.receipt().clone());
    let independent = report.actor == command.actor.id
        && report.actor != produced_by
        && report.matches(
            &candidate,
            &binding.verification_rules,
            &binding.target_environment,
        )
        && report.passed
        && executed.receipt().matches_report(&report)
        && crate::delivery_verification::validate_report_content(cas, &candidate, &report).is_ok();
    let next = if independent {
        VerificationState::Verified
    } else {
        VerificationState::NeedsRevision
    };
    let current = tx
        .latest_verification_for_company(company, revision_id.as_str())?
        .map(|record| record.state);
    let started_at = command
        .at_ms
        .checked_add(1)
        .ok_or_else(|| std::io::Error::other("verification time overflow"))?;
    let finished_at = command
        .at_ms
        .checked_add(2)
        .ok_or_else(|| std::io::Error::other("verification time overflow"))?;
    let record = match current {
        None => {
            let pending = VerificationRecord {
                revision_id: revision_id.clone(),
                state: VerificationState::Pending,
                actor: produced_by.clone(),
                reason: "合并组合待独立验证".to_string(),
                evidence_refs: Vec::new(),
                verification_rules: binding.verification_rules.clone(),
                environment: binding.target_environment.clone(),
                observed_at_ms: command.at_ms,
            };
            tx.insert_verification_record(
                &format!("vr-{}-pending", revision_id.as_str()),
                company,
                &pending,
            )?;
            advance_merge_verification(
                tx,
                company,
                &revision_id,
                &binding,
                &command.actor.id,
                next,
                &report,
                started_at,
                finished_at,
            )?
        }
        Some(VerificationState::Pending) => advance_merge_verification(
            tx,
            company,
            &revision_id,
            &binding,
            &command.actor.id,
            next,
            &report,
            started_at,
            finished_at,
        )?,
        Some(VerificationState::Verifying) => advance_verification_in(
            tx,
            company,
            &VerificationDraft {
                next,
                actor: &command.actor.id,
                reason: if next == VerificationState::Verified {
                    "合并组合独立验证通过"
                } else {
                    "报告不匹配或非独立验证"
                },
                revision: &revision_id,
                rules: &binding.verification_rules,
                environment: &binding.target_environment,
                evidence_refs: report.evidence_refs.clone(),
                observed_at_ms: finished_at,
            },
        )
        .map_err(acceptance_store_err)?,
        Some(state) if state == next => tx
            .latest_verification_for_company(company, revision_id.as_str())?
            .ok_or_else(|| rusqlite::Error::QueryReturnedNoRows)?,
        Some(_) => {
            return Ok(BoundMergeOutcome::Blocked(
                MergeBindingBlock::VerificationConflict,
            ));
        }
    };
    let record_id = format!(
        "vr-{}-{}-{}",
        revision_id.as_str(),
        record.state.as_str(),
        record.observed_at_ms
    );
    persist_merge_verification_row(
        tx.conn,
        company,
        request,
        version,
        merge_commit,
        command_digest,
        revision_id.as_str(),
        &record_id,
        &executed.report.digest.value,
        &executed.cas_digest().value,
        record.state == VerificationState::Verified,
    )
}

fn acceptance_store_err(err: crate::artifact_acceptance::AcceptanceStoreError) -> StoreError {
    match err {
        crate::artifact_acceptance::AcceptanceStoreError::Store(err) => err,
        crate::artifact_acceptance::AcceptanceStoreError::Domain(_)
        | crate::artifact_acceptance::AcceptanceStoreError::NotFound(_)
        | crate::artifact_acceptance::AcceptanceStoreError::ScopeMismatch
        | crate::artifact_acceptance::AcceptanceStoreError::PointerConflict { .. } => {
            std::io::Error::other("merge verification acceptance store rejected").into()
        }
    }
}

#[allow(clippy::too_many_arguments)]
fn advance_merge_verification(
    tx: &UnitOfWork<'_>,
    company: &str,
    revision_id: &DomainId,
    binding: &AcceptanceBinding,
    actor: &DomainId,
    next: VerificationState,
    report: &crate::coding_integration::LocalVerificationReport,
    started_at: i64,
    finished_at: i64,
) -> Result<VerificationRecord, StoreError> {
    advance_verification_in(
        tx,
        company,
        &VerificationDraft {
            next: VerificationState::Verifying,
            actor,
            reason: "开始验证合并组合",
            revision: revision_id,
            rules: &binding.verification_rules,
            environment: &binding.target_environment,
            evidence_refs: Vec::new(),
            observed_at_ms: started_at,
        },
    )
    .map_err(acceptance_store_err)?;
    advance_verification_in(
        tx,
        company,
        &VerificationDraft {
            next,
            actor,
            reason: if next == VerificationState::Verified {
                "合并组合独立验证通过"
            } else {
                "报告不匹配或非独立验证"
            },
            revision: revision_id,
            rules: &binding.verification_rules,
            environment: &binding.target_environment,
            evidence_refs: report.evidence_refs.clone(),
            observed_at_ms: finished_at,
        },
    )
    .map_err(acceptance_store_err)
}

#[allow(clippy::too_many_arguments)]
fn persist_merge_verification_row(
    conn: &rusqlite::Connection,
    company: &str,
    request: &str,
    version: i64,
    merge_commit: &str,
    command_digest: &str,
    revision_id: &str,
    record_id: &str,
    report_digest: &str,
    cas_digest: &str,
    verified: bool,
) -> Result<BoundMergeOutcome, StoreError> {
    match conn.execute(
        "INSERT INTO merge_queue_verifications(company_id,request_id,queue_version,merge_commit,command_digest,revision_id,record_id,report_digest,cas_digest) VALUES(?1,?2,?3,?4,?5,?6,?7,?8,?9)",
        params![
            company,
            request,
            version,
            merge_commit,
            command_digest,
            revision_id,
            record_id,
            report_digest,
            cas_digest
        ],
    ) {
        Ok(_) => Ok(BoundMergeOutcome::RecordedVerification { verified }),
        Err(err) if is_unique_violation(&err) => {
            let stored: Option<(String, String, String)> = conn.query_row(
                "SELECT merge_commit,command_digest,record_id FROM merge_queue_verifications WHERE company_id=?1 AND request_id=?2 AND queue_version=?3",
                params![company, request, version],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
            ).optional()?;
            match stored {
                Some((stored_merge, stored_cmd, stored_record))
                    if stored_merge == merge_commit && stored_cmd == command_digest =>
                {
                    let state: String = conn.query_row(
                        "SELECT state FROM verification_records WHERE record_id=?1 AND company_id=?2",
                        params![stored_record, company],
                        |r| r.get(0),
                    )?;
                    Ok(BoundMergeOutcome::RecordedVerification {
                        verified: state == "verified",
                    })
                }
                Some(_) => Ok(BoundMergeOutcome::Blocked(
                    MergeBindingBlock::VerificationConflict,
                )),
                None => Err(err.into()),
            }
        }
        Err(err) => Err(err.into()),
    }
}

enum ArtifactAcceptanceState {
    Blocked(MergeBindingBlock),
    Replay,
    Ready { revision_id: String },
}

fn artifact_acceptance_state(
    conn: &rusqlite::Connection,
    command: &RepositoryCommand<'_>,
    request: &str,
    expected_version: i64,
    merge_commit: &str,
    observation: &RepositoryObservation,
) -> Result<ArtifactAcceptanceState, StoreError> {
    let bound = match binding(conn, command.scope.company_id.as_str(), request)? {
        Some(bound) => bound,
        None => {
            let existing: bool = conn.query_row(
                "SELECT EXISTS(SELECT 1 FROM merge_queue_items WHERE company_id=?1 AND request_id=?2)",
                params![command.scope.company_id.as_str(), request],
                |r| r.get(0),
            )?;
            return Ok(ArtifactAcceptanceState::Blocked(if existing {
                MergeBindingBlock::LegacyUnbound
            } else {
                MergeBindingBlock::NotFound
            }));
        }
    };
    if bound.repository != command.repository_id
        || Some(bound.project.as_str()) != command.scope.project_id.as_ref().map(DomainId::as_str)
    {
        return Ok(ArtifactAcceptanceState::Blocked(
            MergeBindingBlock::ScopeMismatch,
        ));
    }
    if let Some(block) = observation_block(conn, command, observation)? {
        return Ok(ArtifactAcceptanceState::Blocked(block));
    }
    let submitter = RepositoryCommand {
        actor: &bound.submitter,
        ..*command
    };
    if !authorized_repository_action(conn, &submitter, StageAction::Dispatch)? {
        return Ok(ArtifactAcceptanceState::Blocked(
            MergeBindingBlock::SubmitterDenied,
        ));
    }
    let row: Option<(String, i64)> = conn.query_row(
        "SELECT q.state,q.version FROM merge_queue_items q WHERE q.company_id=?1 AND q.request_id=?2",
        params![command.scope.company_id.as_str(), request],
        |r| Ok((r.get(0)?, r.get(1)?)),
    ).optional()?;
    match row {
        None => Ok(ArtifactAcceptanceState::Blocked(
            MergeBindingBlock::NotFound,
        )),
        Some((state, _)) if state != "verifying" => Ok(ArtifactAcceptanceState::Blocked(
            MergeBindingBlock::NotVerifying,
        )),
        Some((_, version)) if version != expected_version => Ok(ArtifactAcceptanceState::Blocked(
            MergeBindingBlock::StateConflict,
        )),
        Some(_) => {
            let verified: Option<(String, String, String)> = conn.query_row(
                "SELECT vq.merge_commit,vq.revision_id,vr.state FROM merge_queue_verifications vq JOIN verification_records vr ON vr.record_id=vq.record_id AND vr.company_id=vq.company_id AND vr.revision_id=vq.revision_id WHERE vq.company_id=?1 AND vq.request_id=?2 AND vq.queue_version=?3",
                params![command.scope.company_id.as_str(), request, expected_version],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
            ).optional()?;
            match verified {
                None => Ok(ArtifactAcceptanceState::Blocked(
                    MergeBindingBlock::NeedVerification,
                )),
                Some((stored_merge, revision_id, _))
                    if stored_merge != merge_commit
                        || revision_id != format!("git-{merge_commit}") =>
                {
                    Ok(ArtifactAcceptanceState::Blocked(
                        MergeBindingBlock::ArtifactAcceptConflict,
                    ))
                }
                Some((_, _, state)) if state != "verified" => Ok(ArtifactAcceptanceState::Blocked(
                    MergeBindingBlock::NeedVerified,
                )),
                Some((_, revision_id, _)) => {
                    let existing: Option<(String, String)> = conn.query_row(
                        "SELECT merge_commit,revision_id FROM merge_queue_artifact_acceptances WHERE company_id=?1 AND request_id=?2 AND queue_version=?3",
                        params![command.scope.company_id.as_str(), request, expected_version],
                        |r| Ok((r.get(0)?, r.get(1)?)),
                    ).optional()?;
                    match existing {
                        None => Ok(ArtifactAcceptanceState::Ready { revision_id }),
                        Some((stored_merge, stored_revision))
                            if stored_merge == merge_commit && stored_revision == revision_id =>
                        {
                            Ok(ArtifactAcceptanceState::Replay)
                        }
                        Some(_) => Ok(ArtifactAcceptanceState::Blocked(
                            MergeBindingBlock::ArtifactAcceptConflict,
                        )),
                    }
                }
            }
        }
    }
}

fn merge_acceptance_id(revision_id: &str) -> DomainId {
    DomainId::new(format!("acc-{revision_id}"))
}

fn persist_merge_artifact_acceptance(
    tx: &UnitOfWork<'_>,
    command: &RepositoryCommand<'_>,
    request: &str,
    version: i64,
    merge_commit: &str,
    revision_id: &str,
) -> Result<BoundMergeOutcome, StoreError> {
    let company = command.scope.company_id.as_str();
    let project = command.scope.project_id.as_ref().unwrap().as_str();
    let existing: Option<(String, String)> = tx.conn.query_row(
        "SELECT merge_commit,revision_id FROM merge_queue_artifact_acceptances WHERE company_id=?1 AND request_id=?2 AND queue_version=?3",
        params![company, request, version],
        |r| Ok((r.get(0)?, r.get(1)?)),
    ).optional()?;
    if let Some((stored_merge, stored_revision)) = existing {
        return Ok(
            if stored_merge == merge_commit && stored_revision == revision_id {
                BoundMergeOutcome::RecordedAcceptance
            } else {
                BoundMergeOutcome::Blocked(MergeBindingBlock::ArtifactAcceptConflict)
            },
        );
    }
    let Some(feature) = tx.candidate_binding(revision_id)? else {
        return Ok(BoundMergeOutcome::Blocked(
            MergeBindingBlock::ArtifactAcceptConflict,
        ));
    };
    if feature.company_id != company || feature.project_id != project {
        return Ok(BoundMergeOutcome::Blocked(MergeBindingBlock::ScopeMismatch));
    }
    if feature.binding.artifact_revision.as_str() != revision_id {
        return Ok(BoundMergeOutcome::Blocked(
            MergeBindingBlock::ArtifactAcceptConflict,
        ));
    }
    let Some(artifact) = tx.get_artifact(feature.artifact_id.as_str())? else {
        return Ok(BoundMergeOutcome::Blocked(
            MergeBindingBlock::ArtifactAcceptConflict,
        ));
    };
    if artifact.company_id.as_str() != company {
        return Ok(BoundMergeOutcome::Blocked(MergeBindingBlock::ScopeMismatch));
    }
    let Some(revision) = tx.get_artifact_revision(revision_id)? else {
        return Ok(BoundMergeOutcome::Blocked(
            MergeBindingBlock::NeedVerification,
        ));
    };
    if revision.artifact_id != feature.artifact_id {
        return Ok(BoundMergeOutcome::Blocked(
            MergeBindingBlock::ArtifactAcceptConflict,
        ));
    }
    let Some(verification) = tx.latest_verification_for_company(company, revision_id)? else {
        return Ok(BoundMergeOutcome::Blocked(
            MergeBindingBlock::NeedVerification,
        ));
    };
    if verification.state != VerificationState::Verified {
        return Ok(BoundMergeOutcome::Blocked(MergeBindingBlock::NeedVerified));
    }
    let evidence = AcceptanceEvidence::from_record(&verification, true);
    let decision = match decide_acceptance(
        command.actor,
        &revision.produced_by,
        &feature.binding,
        &evidence,
        &AcceptancePolicy::default(),
    ) {
        Ok(AcceptanceDecision::RequiresHuman) => {
            return Ok(BoundMergeOutcome::Blocked(MergeBindingBlock::RequiresHuman));
        }
        Ok(decision) => decision,
        Err(AcceptanceError::SelfApprovalDenied { .. }) => {
            return Ok(BoundMergeOutcome::Blocked(MergeBindingBlock::SelfApproval));
        }
        Err(AcceptanceError::NotVerified { .. })
        | Err(AcceptanceError::WaiverIsNotVerification)
        | Err(AcceptanceError::ChecksNotPassed) => {
            return Ok(BoundMergeOutcome::Blocked(MergeBindingBlock::NeedVerified));
        }
        Err(_) => {
            return Ok(BoundMergeOutcome::Blocked(
                MergeBindingBlock::ArtifactAcceptConflict,
            ));
        }
    };
    let acceptance_id = merge_acceptance_id(revision_id);
    let stored: Option<(String, String, String, String)> = tx
        .conn
        .query_row(
            "SELECT company_id,artifact_id,artifact_revision,decision FROM acceptances WHERE acceptance_id=?1",
            params![acceptance_id.as_str()],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)),
        )
        .optional()?;
    match stored {
        Some((stored_company, stored_artifact, stored_revision, stored_decision))
            if stored_company == company
                && stored_artifact == feature.artifact_id.as_str()
                && stored_revision == revision_id
                && (stored_decision == "accepted" || stored_decision == "auto_accepted") => {}
        Some(_) => {
            return Ok(BoundMergeOutcome::Blocked(
                MergeBindingBlock::ArtifactAcceptConflict,
            ));
        }
        None => {
            let record = AcceptanceRecord {
                acceptance_id: acceptance_id.clone(),
                artifact_id: feature.artifact_id.clone(),
                binding: feature.binding.clone(),
                decision,
                actor: command.actor.id.clone(),
                reason: "合并组合验证通过后接受".into(),
                evidence_refs: verification.evidence_refs.clone(),
                accepted_at_ms: command.at_ms,
                superseded_by: None,
            };
            match tx.insert_acceptance(company, &record) {
                Ok(()) => {
                    tx.supersede_acceptances(feature.artifact_id.as_str(), acceptance_id.as_str())?;
                }
                Err(StoreError::Sql(err)) if is_unique_violation(&err) => {
                    let again: Option<(String, String, String)> = tx
                        .conn
                        .query_row(
                            "SELECT company_id,artifact_revision,decision FROM acceptances WHERE acceptance_id=?1",
                            params![acceptance_id.as_str()],
                            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
                        )
                        .optional()?;
                    match again {
                        Some((stored_company, stored_revision, stored_decision))
                            if stored_company == company
                                && stored_revision == revision_id
                                && (stored_decision == "accepted"
                                    || stored_decision == "auto_accepted") => {}
                        _ => {
                            return Ok(BoundMergeOutcome::Blocked(
                                MergeBindingBlock::ArtifactAcceptConflict,
                            ));
                        }
                    }
                }
                Err(err) => return Err(err),
            }
        }
    }
    match artifact.accepted_revision.as_ref().map(DomainId::as_str) {
        None => {
            if !tx.cas_accepted_revision(feature.artifact_id.as_str(), None, revision_id)? {
                let current = tx
                    .get_artifact(feature.artifact_id.as_str())?
                    .and_then(|found| found.accepted_revision);
                if current.as_ref().map(DomainId::as_str) != Some(revision_id) {
                    return Ok(BoundMergeOutcome::Blocked(
                        MergeBindingBlock::ArtifactAcceptConflict,
                    ));
                }
            }
        }
        Some(current) if current == revision_id => {}
        Some(_) => {
            return Ok(BoundMergeOutcome::Blocked(
                MergeBindingBlock::ArtifactAcceptConflict,
            ));
        }
    }
    persist_merge_artifact_acceptance_row(
        tx.conn,
        company,
        request,
        version,
        merge_commit,
        revision_id,
        acceptance_id.as_str(),
    )
}

fn persist_merge_artifact_acceptance_row(
    conn: &rusqlite::Connection,
    company: &str,
    request: &str,
    version: i64,
    merge_commit: &str,
    revision_id: &str,
    acceptance_id: &str,
) -> Result<BoundMergeOutcome, StoreError> {
    match conn.execute(
        "INSERT INTO merge_queue_artifact_acceptances(company_id,request_id,queue_version,merge_commit,revision_id,acceptance_id) VALUES(?1,?2,?3,?4,?5,?6)",
        params![
            company,
            request,
            version,
            merge_commit,
            revision_id,
            acceptance_id
        ],
    ) {
        Ok(_) => Ok(BoundMergeOutcome::RecordedAcceptance),
        Err(err) if is_unique_violation(&err) => {
            let stored: Option<(String, String)> = conn.query_row(
                "SELECT merge_commit,revision_id FROM merge_queue_artifact_acceptances WHERE company_id=?1 AND request_id=?2 AND queue_version=?3",
                params![company, request, version],
                |r| Ok((r.get(0)?, r.get(1)?)),
            ).optional()?;
            match stored {
                Some((stored_merge, stored_revision))
                    if stored_merge == merge_commit && stored_revision == revision_id =>
                {
                    Ok(BoundMergeOutcome::RecordedAcceptance)
                }
                Some(_) => Ok(BoundMergeOutcome::Blocked(
                    MergeBindingBlock::ArtifactAcceptConflict,
                )),
                None => Err(err.into()),
            }
        }
        Err(err) => Err(err.into()),
    }
}

enum RedeemState {
    Blocked(MergeBindingBlock),
    Replay,
    Ready {
        target_ref: String,
        claimed_target: String,
        candidate_head: String,
        claims: Vec<SharedClaim>,
        command_digest: String,
    },
}

fn redeem_state(
    conn: &rusqlite::Connection,
    command: &RepositoryCommand<'_>,
    request: &str,
    expected_version: i64,
    merge_commit: &str,
    observation: &RepositoryObservation,
) -> Result<RedeemState, StoreError> {
    let bound = match binding(conn, command.scope.company_id.as_str(), request)? {
        Some(bound) => bound,
        None => {
            let existing: bool = conn.query_row(
                "SELECT EXISTS(SELECT 1 FROM merge_queue_items WHERE company_id=?1 AND request_id=?2)",
                params![command.scope.company_id.as_str(), request],
                |r| r.get(0),
            )?;
            return Ok(RedeemState::Blocked(if existing {
                MergeBindingBlock::LegacyUnbound
            } else {
                MergeBindingBlock::NotFound
            }));
        }
    };
    if bound.repository != command.repository_id
        || Some(bound.project.as_str()) != command.scope.project_id.as_ref().map(DomainId::as_str)
    {
        return Ok(RedeemState::Blocked(MergeBindingBlock::ScopeMismatch));
    }
    if let Some(block) = observation_block(conn, command, observation)? {
        return Ok(RedeemState::Blocked(block));
    }
    let submitter = RepositoryCommand {
        actor: &bound.submitter,
        ..*command
    };
    if !authorized_repository_action(conn, &submitter, StageAction::Dispatch)? {
        return Ok(RedeemState::Blocked(MergeBindingBlock::SubmitterDenied));
    }
    let existing: Option<String> = conn.query_row(
        "SELECT merge_commit FROM merge_queue_ticket_redemptions WHERE company_id=?1 AND request_id=?2 AND queue_version=?3",
        params![command.scope.company_id.as_str(), request, expected_version],
        |r| r.get(0),
    ).optional()?;
    match existing {
        Some(stored) if stored == merge_commit => return Ok(RedeemState::Replay),
        Some(_) => {
            return Ok(RedeemState::Blocked(
                MergeBindingBlock::TicketRedeemConflict,
            ));
        }
        None => {}
    }
    let row: Option<(String, i64, String, String, String, Option<String>)> = conn.query_row(
        "SELECT q.state,q.version,q.target_ref,q.candidate_head,q.base_target,(SELECT o.target_head FROM merge_queue_target_observations o WHERE o.company_id=q.company_id AND o.request_id=q.request_id AND o.queue_version=q.version) FROM merge_queue_items q WHERE q.company_id=?1 AND q.request_id=?2",
        params![command.scope.company_id.as_str(), request],
        |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?, r.get(5)?)),
    ).optional()?;
    match row {
        None => Ok(RedeemState::Blocked(MergeBindingBlock::NotFound)),
        Some((state, _, _, _, _, _)) if state != "verifying" => {
            Ok(RedeemState::Blocked(MergeBindingBlock::NotVerifying))
        }
        Some((_, version, _, _, _, _)) if version != expected_version => {
            Ok(RedeemState::Blocked(MergeBindingBlock::StateConflict))
        }
        Some((_, _, target_ref, candidate_head, base, claimed)) => {
            let Some(claimed_target) = claimed.filter(|value| value == &base) else {
                return Ok(RedeemState::Blocked(MergeBindingBlock::InvalidInput));
            };
            let accepted: Option<String> = conn.query_row(
                "SELECT merge_commit FROM merge_queue_artifact_acceptances WHERE company_id=?1 AND request_id=?2 AND queue_version=?3",
                params![command.scope.company_id.as_str(), request, expected_version],
                |r| r.get(0),
            ).optional()?;
            match accepted {
                None => Ok(RedeemState::Blocked(
                    MergeBindingBlock::NeedArtifactAcceptance,
                )),
                Some(stored) if stored != merge_commit => Ok(RedeemState::Blocked(
                    MergeBindingBlock::TicketRedeemConflict,
                )),
                Some(_) => {
                    let host: Option<(String, String)> = conn.query_row(
                        "SELECT merge_commit,command_digest FROM merge_queue_host_checks WHERE company_id=?1 AND request_id=?2 AND queue_version=?3",
                        params![command.scope.company_id.as_str(), request, expected_version],
                        |r| Ok((r.get(0)?, r.get(1)?)),
                    ).optional()?;
                    match host {
                        None => Ok(RedeemState::Blocked(MergeBindingBlock::NeedHostCheck)),
                        Some((stored, _)) if stored != merge_commit => Ok(RedeemState::Blocked(
                            MergeBindingBlock::TicketRedeemConflict,
                        )),
                        Some((_, command_digest)) => Ok(RedeemState::Ready {
                            target_ref,
                            claimed_target,
                            candidate_head,
                            claims: load_queue_claims(
                                conn,
                                command.scope.company_id.as_str(),
                                request,
                            )?,
                            command_digest,
                        }),
                    }
                }
            }
        }
    }
}

#[allow(clippy::too_many_arguments)]
fn redeem_git_block(
    observation: &RepositoryObservation,
    request: &str,
    target_ref: &str,
    claimed_target: &str,
    candidate_head: &str,
    merge_commit: &str,
    claims: &[SharedClaim],
    command_digest: &str,
    at_ms: i64,
) -> Result<Option<MergeBindingBlock>, StoreError> {
    match inspect_claimed_parents(observation, merge_commit)? {
        Err(block) => return Ok(Some(block)),
        Ok((first, second)) if first != claimed_target || second != *candidate_head => {
            return Ok(Some(MergeBindingBlock::ParentMismatch));
        }
        Ok(_) => {}
    }
    if let Err(block) = check_claimed_tree(observation, merge_commit)? {
        return Ok(Some(block));
    }
    match crate::merge_queue::observe_direct_ref(observation.common_directory(), target_ref) {
        crate::merge_queue::DirectRefObservation::Value(value) if value == claimed_target => {}
        crate::merge_queue::DirectRefObservation::Value(_) => {
            return Ok(Some(MergeBindingBlock::TargetMoved));
        }
        crate::merge_queue::DirectRefObservation::Symbolic => {
            return Ok(Some(MergeBindingBlock::SymbolicTargetRef));
        }
        crate::merge_queue::DirectRefObservation::Unavailable => {
            return Ok(Some(MergeBindingBlock::RefUnavailable));
        }
    }
    Ok(redeem_memory_ticket(
        observation,
        request,
        target_ref,
        claimed_target,
        candidate_head,
        merge_commit,
        claims,
        command_digest,
        at_ms,
    )
    .err())
}

#[allow(clippy::too_many_arguments)]
fn redeem_memory_ticket(
    observation: &RepositoryObservation,
    request: &str,
    target_ref: &str,
    claimed_target: &str,
    candidate_head: &str,
    merge_commit: &str,
    claims: &[SharedClaim],
    command_digest: &str,
    at_ms: i64,
) -> Result<(), MergeBindingBlock> {
    let mut queue = crate::merge_queue::MergeQueue::new(target_ref);
    match queue.enqueue(crate::merge_queue::MergeRequest {
        request_id: request.to_string(),
        candidate: crate::merge_queue::MergeCandidate {
            candidate_id: request.to_string(),
            branch: "claimed".into(),
            head_commit: candidate_head.to_string(),
            base_target: claimed_target.to_string(),
            claims: claims.to_vec(),
        },
        target_ref: target_ref.to_string(),
    }) {
        crate::merge_queue::EnqueueOutcome::Queued { .. } => {}
        crate::merge_queue::EnqueueOutcome::Blocked { .. } => {
            return Err(MergeBindingBlock::InvalidInput);
        }
    }
    let ticket = match queue.begin_git_verification(
        observation.common_directory(),
        claimed_target,
        merge_commit,
    ) {
        Ok(ticket) => ticket,
        Err(crate::merge_queue::MergeError::EmptyQueue)
        | Err(crate::merge_queue::MergeError::NotAtHead { .. }) => {
            return Err(MergeBindingBlock::InvalidInput);
        }
        Err(_) => return Err(MergeBindingBlock::ParentMismatch),
    };
    let passed = crate::merge_queue::VerifyOutcome::Passed {
        commands: vec![crate::merge_queue::VerifyCommand {
            command: format!("host-check:{command_digest}"),
            passed: true,
        }],
    };
    match queue.finish_git_verification(
        &ticket,
        observation.common_directory(),
        passed,
        merge_commit,
        claimed_target,
        at_ms,
    ) {
        Ok(record) if record.is_bound() && record.combination == merge_commit => Ok(()),
        Ok(_) => Err(MergeBindingBlock::TicketRedeemConflict),
        Err(crate::merge_queue::MergeError::GitTreeVerificationUnavailable) => {
            Err(MergeBindingBlock::TreeMismatch)
        }
        Err(crate::merge_queue::MergeError::TargetMoved { .. }) => {
            Err(MergeBindingBlock::TargetMoved)
        }
        Err(crate::merge_queue::MergeError::EvidenceMismatch { .. }) => {
            Err(MergeBindingBlock::TicketRedeemConflict)
        }
        Err(crate::merge_queue::MergeError::InvalidGitCombination { .. }) => {
            Err(MergeBindingBlock::ParentMismatch)
        }
        Err(_) => Err(MergeBindingBlock::InvalidInput),
    }
}

fn persist_ticket_redemption(
    conn: &rusqlite::Connection,
    company: &str,
    request: &str,
    version: i64,
    merge_commit: &str,
    command_digest: &str,
) -> Result<BoundMergeOutcome, StoreError> {
    let existing: Option<String> = conn.query_row(
        "SELECT merge_commit FROM merge_queue_ticket_redemptions WHERE company_id=?1 AND request_id=?2 AND queue_version=?3",
        params![company, request, version],
        |r| r.get(0),
    ).optional()?;
    if let Some(stored) = existing {
        return Ok(if stored == merge_commit {
            BoundMergeOutcome::Redeemed
        } else {
            BoundMergeOutcome::Blocked(MergeBindingBlock::TicketRedeemConflict)
        });
    }
    match conn.execute(
        "INSERT INTO merge_queue_ticket_redemptions(company_id,request_id,queue_version,merge_commit,command_digest,combination) VALUES(?1,?2,?3,?4,?5,?6)",
        params![company, request, version, merge_commit, command_digest, merge_commit],
    ) {
        Ok(_) => Ok(BoundMergeOutcome::Redeemed),
        Err(err) if is_unique_violation(&err) => {
            let stored: Option<String> = conn.query_row(
                "SELECT merge_commit FROM merge_queue_ticket_redemptions WHERE company_id=?1 AND request_id=?2 AND queue_version=?3",
                params![company, request, version],
                |r| r.get(0),
            ).optional()?;
            match stored {
                Some(stored) if stored == merge_commit => Ok(BoundMergeOutcome::Redeemed),
                Some(_) => Ok(BoundMergeOutcome::Blocked(
                    MergeBindingBlock::TicketRedeemConflict,
                )),
                None => Err(err.into()),
            }
        }
        Err(err) => Err(err.into()),
    }
}

enum RefUpdateState {
    Blocked(MergeBindingBlock),
    Replay,
    Ready {
        target_ref: String,
        expected_old: String,
    },
}

fn ref_update_state(
    conn: &rusqlite::Connection,
    command: &RepositoryCommand<'_>,
    request: &str,
    expected_version: i64,
    merge_commit: &str,
    observation: &RepositoryObservation,
) -> Result<RefUpdateState, StoreError> {
    let bound = match binding(conn, command.scope.company_id.as_str(), request)? {
        Some(bound) => bound,
        None => {
            let existing: bool = conn.query_row(
                "SELECT EXISTS(SELECT 1 FROM merge_queue_items WHERE company_id=?1 AND request_id=?2)",
                params![command.scope.company_id.as_str(), request],
                |r| r.get(0),
            )?;
            return Ok(RefUpdateState::Blocked(if existing {
                MergeBindingBlock::LegacyUnbound
            } else {
                MergeBindingBlock::NotFound
            }));
        }
    };
    if bound.repository != command.repository_id
        || Some(bound.project.as_str()) != command.scope.project_id.as_ref().map(DomainId::as_str)
    {
        return Ok(RefUpdateState::Blocked(MergeBindingBlock::ScopeMismatch));
    }
    if let Some(block) = observation_block(conn, command, observation)? {
        return Ok(RefUpdateState::Blocked(block));
    }
    let submitter = RepositoryCommand {
        actor: &bound.submitter,
        ..*command
    };
    if !authorized_repository_action(conn, &submitter, StageAction::Dispatch)? {
        return Ok(RefUpdateState::Blocked(MergeBindingBlock::SubmitterDenied));
    }
    let row: Option<(String, i64, String, String, Option<String>)> = conn.query_row(
        "SELECT q.state,q.version,q.target_ref,q.base_target,(SELECT o.target_head FROM merge_queue_target_observations o WHERE o.company_id=q.company_id AND o.request_id=q.request_id AND o.queue_version=q.version) FROM merge_queue_items q WHERE q.company_id=?1 AND q.request_id=?2",
        params![command.scope.company_id.as_str(), request],
        |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?)),
    ).optional()?;
    match row {
        None => Ok(RefUpdateState::Blocked(MergeBindingBlock::NotFound)),
        Some((state, _, _, _, _)) if state != "verifying" => {
            Ok(RefUpdateState::Blocked(MergeBindingBlock::NotVerifying))
        }
        Some((_, version, _, _, _)) if version != expected_version => {
            Ok(RefUpdateState::Blocked(MergeBindingBlock::StateConflict))
        }
        Some((_, _, target_ref, base, claimed)) => {
            let Some(expected_old) = claimed.filter(|value| value == &base) else {
                return Ok(RefUpdateState::Blocked(MergeBindingBlock::InvalidInput));
            };
            let host: Option<String> = conn.query_row(
                "SELECT merge_commit FROM merge_queue_host_checks WHERE company_id=?1 AND request_id=?2 AND queue_version=?3",
                params![command.scope.company_id.as_str(), request, expected_version],
                |r| r.get(0),
            ).optional()?;
            match host {
                None => Ok(RefUpdateState::Blocked(MergeBindingBlock::NeedHostCheck)),
                Some(stored) if stored != merge_commit => Ok(RefUpdateState::Blocked(
                    MergeBindingBlock::HostCheckConflict,
                )),
                Some(_) => {
                    let existing: Option<(String, String)> = conn.query_row(
                        "SELECT new_commit,expected_old FROM merge_queue_ref_updates WHERE company_id=?1 AND request_id=?2 AND queue_version=?3",
                        params![command.scope.company_id.as_str(), request, expected_version],
                        |r| Ok((r.get(0)?, r.get(1)?)),
                    ).optional()?;
                    match existing {
                        None => Ok(RefUpdateState::Ready {
                            target_ref,
                            expected_old,
                        }),
                        Some((stored_new, stored_old))
                            if stored_new == merge_commit && stored_old == expected_old =>
                        {
                            Ok(RefUpdateState::Replay)
                        }
                        Some(_) => Ok(RefUpdateState::Blocked(
                            MergeBindingBlock::RefUpdateConflict,
                        )),
                    }
                }
            }
        }
    }
}

fn persist_ref_update(
    conn: &rusqlite::Connection,
    company: &str,
    request: &str,
    version: i64,
    target_ref: &str,
    expected_old: &str,
    new_commit: &str,
) -> Result<BoundMergeOutcome, StoreError> {
    let existing: Option<(String, String)> = conn.query_row(
        "SELECT new_commit,expected_old FROM merge_queue_ref_updates WHERE company_id=?1 AND request_id=?2 AND queue_version=?3",
        params![company, request, version],
        |r| Ok((r.get(0)?, r.get(1)?)),
    ).optional()?;
    if let Some((stored_new, stored_old)) = existing {
        return Ok(if stored_new == new_commit && stored_old == expected_old {
            BoundMergeOutcome::RefUpdated
        } else {
            BoundMergeOutcome::Blocked(MergeBindingBlock::RefUpdateConflict)
        });
    }
    match conn.execute(
        "INSERT INTO merge_queue_ref_updates(company_id,request_id,queue_version,target_ref,expected_old,new_commit) VALUES(?1,?2,?3,?4,?5,?6)",
        params![company, request, version, target_ref, expected_old, new_commit],
    ) {
        Ok(_) => Ok(BoundMergeOutcome::RefUpdated),
        Err(err) if is_unique_violation(&err) => {
            let stored: Option<(String, String)> = conn.query_row(
                "SELECT new_commit,expected_old FROM merge_queue_ref_updates WHERE company_id=?1 AND request_id=?2 AND queue_version=?3",
                params![company, request, version],
                |r| Ok((r.get(0)?, r.get(1)?)),
            ).optional()?;
            match stored {
                Some((stored_new, stored_old))
                    if stored_new == new_commit && stored_old == expected_old =>
                {
                    Ok(BoundMergeOutcome::RefUpdated)
                }
                Some(_) => Ok(BoundMergeOutcome::Blocked(MergeBindingBlock::RefUpdateConflict)),
                None => Err(err.into()),
            }
        }
        Err(err) => Err(err.into()),
    }
}

enum AcceptState {
    Blocked(MergeBindingBlock),
    Replay,
    Ready {
        target_ref: String,
        expected_old: String,
        new_commit: String,
    },
}

fn accept_state(
    conn: &rusqlite::Connection,
    command: &RepositoryCommand<'_>,
    request: &str,
    expected_version: i64,
    merge_commit: &str,
    observation: &RepositoryObservation,
) -> Result<AcceptState, StoreError> {
    let bound = match binding(conn, command.scope.company_id.as_str(), request)? {
        Some(bound) => bound,
        None => {
            let existing: bool = conn.query_row(
                "SELECT EXISTS(SELECT 1 FROM merge_queue_items WHERE company_id=?1 AND request_id=?2)",
                params![command.scope.company_id.as_str(), request],
                |r| r.get(0),
            )?;
            return Ok(AcceptState::Blocked(if existing {
                MergeBindingBlock::LegacyUnbound
            } else {
                MergeBindingBlock::NotFound
            }));
        }
    };
    if bound.repository != command.repository_id
        || Some(bound.project.as_str()) != command.scope.project_id.as_ref().map(DomainId::as_str)
    {
        return Ok(AcceptState::Blocked(MergeBindingBlock::ScopeMismatch));
    }
    if let Some(block) = observation_block(conn, command, observation)? {
        return Ok(AcceptState::Blocked(block));
    }
    let row: Option<(String, i64, String, String, Option<String>)> = conn.query_row(
        "SELECT q.state,q.version,q.target_ref,q.base_target,(SELECT o.target_head FROM merge_queue_target_observations o WHERE o.company_id=q.company_id AND o.request_id=q.request_id AND o.queue_version=q.version) FROM merge_queue_items q WHERE q.company_id=?1 AND q.request_id=?2",
        params![command.scope.company_id.as_str(), request],
        |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?)),
    ).optional()?;
    match row {
        None => Ok(AcceptState::Blocked(MergeBindingBlock::NotFound)),
        Some((state, _, _, _, _)) if state != "verifying" => {
            Ok(AcceptState::Blocked(MergeBindingBlock::NotVerifying))
        }
        Some((_, version, _, _, _)) if version != expected_version => {
            Ok(AcceptState::Blocked(MergeBindingBlock::StateConflict))
        }
        Some((_, _, target_ref, base, claimed)) => {
            let Some(expected_old) = claimed.filter(|value| value == &base) else {
                return Ok(AcceptState::Blocked(MergeBindingBlock::InvalidInput));
            };
            let updated: Option<(String, String)> = conn.query_row(
                "SELECT new_commit,expected_old FROM merge_queue_ref_updates WHERE company_id=?1 AND request_id=?2 AND queue_version=?3",
                params![command.scope.company_id.as_str(), request, expected_version],
                |r| Ok((r.get(0)?, r.get(1)?)),
            ).optional()?;
            match updated {
                None => Ok(AcceptState::Blocked(MergeBindingBlock::NeedRefUpdate)),
                Some((stored_new, stored_old))
                    if stored_new != merge_commit || stored_old != expected_old =>
                {
                    Ok(AcceptState::Blocked(MergeBindingBlock::AcceptConflict))
                }
                Some((new_commit, _)) => {
                    let existing: Option<String> = conn.query_row(
                        "SELECT merge_commit FROM merge_queue_acceptances WHERE company_id=?1 AND request_id=?2 AND queue_version=?3",
                        params![command.scope.company_id.as_str(), request, expected_version],
                        |r| r.get(0),
                    ).optional()?;
                    match existing {
                        None => Ok(AcceptState::Ready {
                            target_ref,
                            expected_old,
                            new_commit,
                        }),
                        Some(stored) if stored == merge_commit => Ok(AcceptState::Replay),
                        Some(_) => Ok(AcceptState::Blocked(MergeBindingBlock::AcceptConflict)),
                    }
                }
            }
        }
    }
}

fn persist_acceptance(
    conn: &rusqlite::Connection,
    company: &str,
    request: &str,
    version: i64,
    merge_commit: &str,
    expected_old: &str,
    new_commit: &str,
) -> Result<BoundMergeOutcome, StoreError> {
    let existing: Option<String> = conn.query_row(
        "SELECT merge_commit FROM merge_queue_acceptances WHERE company_id=?1 AND request_id=?2 AND queue_version=?3",
        params![company, request, version],
        |r| r.get(0),
    ).optional()?;
    if let Some(stored) = existing {
        return Ok(if stored == merge_commit {
            BoundMergeOutcome::Accepted
        } else {
            BoundMergeOutcome::Blocked(MergeBindingBlock::AcceptConflict)
        });
    }
    match conn.execute(
        "INSERT INTO merge_queue_acceptances(company_id,request_id,queue_version,merge_commit,expected_old,new_commit) VALUES(?1,?2,?3,?4,?5,?6)",
        params![company, request, version, merge_commit, expected_old, new_commit],
    ) {
        Ok(_) => Ok(BoundMergeOutcome::Accepted),
        Err(err) if is_unique_violation(&err) => {
            let stored: Option<String> = conn.query_row(
                "SELECT merge_commit FROM merge_queue_acceptances WHERE company_id=?1 AND request_id=?2 AND queue_version=?3",
                params![company, request, version],
                |r| r.get(0),
            ).optional()?;
            match stored {
                Some(stored) if stored == merge_commit => Ok(BoundMergeOutcome::Accepted),
                Some(_) => Ok(BoundMergeOutcome::Blocked(MergeBindingBlock::AcceptConflict)),
                None => Err(err.into()),
            }
        }
        Err(err) => Err(err.into()),
    }
}

const CONSUMED_OCCUPANCY_REASON: &str = "consumed";

enum ConsumeState {
    Blocked(MergeBindingBlock),
    Replay,
    Ready {
        target_ref: String,
        expected_old: String,
        new_commit: String,
    },
}

fn consume_state(
    conn: &rusqlite::Connection,
    command: &RepositoryCommand<'_>,
    request: &str,
    expected_version: i64,
    merge_commit: &str,
    observation: &RepositoryObservation,
) -> Result<ConsumeState, StoreError> {
    let bound = match binding(conn, command.scope.company_id.as_str(), request)? {
        Some(bound) => bound,
        None => {
            let existing: bool = conn.query_row(
                "SELECT EXISTS(SELECT 1 FROM merge_queue_items WHERE company_id=?1 AND request_id=?2)",
                params![command.scope.company_id.as_str(), request],
                |r| r.get(0),
            )?;
            return Ok(ConsumeState::Blocked(if existing {
                MergeBindingBlock::LegacyUnbound
            } else {
                MergeBindingBlock::NotFound
            }));
        }
    };
    if bound.repository != command.repository_id
        || Some(bound.project.as_str()) != command.scope.project_id.as_ref().map(DomainId::as_str)
    {
        return Ok(ConsumeState::Blocked(MergeBindingBlock::ScopeMismatch));
    }
    if let Some(block) = observation_block(conn, command, observation)? {
        return Ok(ConsumeState::Blocked(block));
    }
    let existing: Option<String> = conn.query_row(
        "SELECT merge_commit FROM merge_queue_consumptions WHERE company_id=?1 AND request_id=?2 AND queue_version=?3",
        params![command.scope.company_id.as_str(), request, expected_version],
        |r| r.get(0),
    ).optional()?;
    match existing {
        Some(stored) if stored == merge_commit => return Ok(ConsumeState::Replay),
        Some(_) => return Ok(ConsumeState::Blocked(MergeBindingBlock::ConsumeConflict)),
        None => {}
    }
    let row: Option<(String, i64, String, String, Option<String>)> = conn.query_row(
        "SELECT q.state,q.version,q.target_ref,q.base_target,(SELECT o.target_head FROM merge_queue_target_observations o WHERE o.company_id=q.company_id AND o.request_id=q.request_id AND o.queue_version=q.version) FROM merge_queue_items q WHERE q.company_id=?1 AND q.request_id=?2",
        params![command.scope.company_id.as_str(), request],
        |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?)),
    ).optional()?;
    match row {
        None => Ok(ConsumeState::Blocked(MergeBindingBlock::NotFound)),
        Some((state, _, _, _, _)) if state != "verifying" => {
            Ok(ConsumeState::Blocked(MergeBindingBlock::NotVerifying))
        }
        Some((_, version, _, _, _)) if version != expected_version => {
            Ok(ConsumeState::Blocked(MergeBindingBlock::StateConflict))
        }
        Some((_, _, target_ref, base, claimed)) => {
            let Some(expected_old) = claimed.filter(|value| value == &base) else {
                return Ok(ConsumeState::Blocked(MergeBindingBlock::InvalidInput));
            };
            let accepted: Option<(String, String)> = conn.query_row(
                "SELECT new_commit,expected_old FROM merge_queue_acceptances WHERE company_id=?1 AND request_id=?2 AND queue_version=?3",
                params![command.scope.company_id.as_str(), request, expected_version],
                |r| Ok((r.get(0)?, r.get(1)?)),
            ).optional()?;
            match accepted {
                None => Ok(ConsumeState::Blocked(MergeBindingBlock::NeedAcceptance)),
                Some((stored_new, stored_old))
                    if stored_new != merge_commit || stored_old != expected_old =>
                {
                    Ok(ConsumeState::Blocked(MergeBindingBlock::ConsumeConflict))
                }
                Some((new_commit, _)) => Ok(ConsumeState::Ready {
                    target_ref,
                    expected_old,
                    new_commit,
                }),
            }
        }
    }
}

fn persist_consumption(
    conn: &rusqlite::Connection,
    company: &str,
    request: &str,
    version: i64,
    merge_commit: &str,
    expected_old: &str,
    new_commit: &str,
) -> Result<BoundMergeOutcome, StoreError> {
    let existing: Option<String> = conn.query_row(
        "SELECT merge_commit FROM merge_queue_consumptions WHERE company_id=?1 AND request_id=?2 AND queue_version=?3",
        params![company, request, version],
        |r| r.get(0),
    ).optional()?;
    if let Some(stored) = existing {
        return Ok(if stored == merge_commit {
            BoundMergeOutcome::Consumed
        } else {
            BoundMergeOutcome::Blocked(MergeBindingBlock::ConsumeConflict)
        });
    }
    match conn.execute(
        "INSERT INTO merge_queue_consumptions(company_id,request_id,queue_version,merge_commit,expected_old,new_commit) VALUES(?1,?2,?3,?4,?5,?6)",
        params![company, request, version, merge_commit, expected_old, new_commit],
    ) {
        Ok(_) => {
            let changed = conn.execute(
                "UPDATE merge_queue_items SET state='rejected',version=version+1,rejection_reason=?4 WHERE company_id=?1 AND request_id=?2 AND version=?3 AND state='verifying'",
                params![company, request, version, CONSUMED_OCCUPANCY_REASON],
            )?;
            if changed == 1 {
                Ok(BoundMergeOutcome::Consumed)
            } else {
                Err(rusqlite::Error::QueryReturnedNoRows.into())
            }
        }
        Err(err) if is_unique_violation(&err) => {
            let stored: Option<String> = conn.query_row(
                "SELECT merge_commit FROM merge_queue_consumptions WHERE company_id=?1 AND request_id=?2 AND queue_version=?3",
                params![company, request, version],
                |r| r.get(0),
            ).optional()?;
            match stored {
                Some(stored) if stored == merge_commit => Ok(BoundMergeOutcome::Consumed),
                Some(_) => Ok(BoundMergeOutcome::Blocked(MergeBindingBlock::ConsumeConflict)),
                None => Err(err.into()),
            }
        }
        Err(err) => Err(err.into()),
    }
}

const REBUILT_OCCUPANCY_REASON: &str = "rebuilt";

struct RebuildPersist<'a> {
    source: &'a str,
    version: i64,
    new_request: &'a str,
    prior_state: &'a str,
    prior_base: &'a str,
    new_base: &'a str,
    candidate_head: &'a str,
    merge_commit: &'a str,
    claims: &'a [SharedClaim],
    plan: Option<&'a (String, String, String, String)>,
}

enum RebuildState {
    Blocked(MergeBindingBlock),
    Replay {
        merge_commit: String,
        new_request: String,
    },
    Ready {
        target_ref: String,
        prior_state: String,
        prior_base: String,
        candidate_head: String,
        claims: Vec<SharedClaim>,
        plan: Option<(String, String, String, String)>,
    },
}

fn rebuild_state(
    conn: &rusqlite::Connection,
    command: &RepositoryCommand<'_>,
    input: RebuildMergeInput<'_>,
    observation: &RepositoryObservation,
) -> Result<RebuildState, StoreError> {
    let RebuildMergeInput {
        request,
        expected_version,
        new_request,
    } = input;
    let bound = match binding(conn, command.scope.company_id.as_str(), request)? {
        Some(bound) => bound,
        None => {
            let existing: bool = conn.query_row(
                "SELECT EXISTS(SELECT 1 FROM merge_queue_items WHERE company_id=?1 AND request_id=?2)",
                params![command.scope.company_id.as_str(), request],
                |r| r.get(0),
            )?;
            return Ok(RebuildState::Blocked(if existing {
                MergeBindingBlock::LegacyUnbound
            } else {
                MergeBindingBlock::NotFound
            }));
        }
    };
    if bound.repository != command.repository_id
        || Some(bound.project.as_str()) != command.scope.project_id.as_ref().map(DomainId::as_str)
    {
        return Ok(RebuildState::Blocked(MergeBindingBlock::ScopeMismatch));
    }
    if let Some(block) = observation_block(conn, command, observation)? {
        return Ok(RebuildState::Blocked(block));
    }
    let submitter = RepositoryCommand {
        actor: &bound.submitter,
        ..*command
    };
    if !authorized_repository_action(conn, &submitter, StageAction::Dispatch)? {
        return Ok(RebuildState::Blocked(MergeBindingBlock::SubmitterDenied));
    }
    let existing: Option<(String, String)> = conn.query_row(
        "SELECT new_request,merge_commit FROM merge_queue_rebuilds WHERE company_id=?1 AND source_request=?2 AND source_version=?3",
        params![command.scope.company_id.as_str(), request, expected_version],
        |r| Ok((r.get(0)?, r.get(1)?)),
    ).optional()?;
    match existing {
        Some((stored_new, merge_commit)) if stored_new == new_request => {
            return Ok(RebuildState::Replay {
                merge_commit,
                new_request: stored_new,
            });
        }
        Some(_) => return Ok(RebuildState::Blocked(MergeBindingBlock::RebuildConflict)),
        None => {}
    }
    let accepted: bool = conn.query_row(
        "SELECT EXISTS(SELECT 1 FROM merge_queue_acceptances WHERE company_id=?1 AND request_id=?2)",
        params![command.scope.company_id.as_str(), request],
        |r| r.get(0),
    )?;
    if accepted {
        return Ok(RebuildState::Blocked(MergeBindingBlock::AlreadyAccepted));
    }
    let consumed: bool = conn.query_row(
        "SELECT EXISTS(SELECT 1 FROM merge_queue_consumptions WHERE company_id=?1 AND request_id=?2)",
        params![command.scope.company_id.as_str(), request],
        |r| r.get(0),
    )?;
    if consumed {
        return Ok(RebuildState::Blocked(MergeBindingBlock::NotVerifying));
    }
    let taken: bool = conn.query_row(
        "SELECT EXISTS(SELECT 1 FROM merge_queue_items WHERE company_id=?1 AND request_id=?2)",
        params![command.scope.company_id.as_str(), new_request],
        |r| r.get(0),
    )?;
    if taken {
        return Ok(RebuildState::Blocked(MergeBindingBlock::RebuildConflict));
    }
    let row: Option<(String, i64, String, String, String)> = conn.query_row(
        "SELECT state,version,target_ref,base_target,candidate_head FROM merge_queue_items WHERE company_id=?1 AND request_id=?2",
        params![command.scope.company_id.as_str(), request],
        |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?)),
    ).optional()?;
    match row {
        None => Ok(RebuildState::Blocked(MergeBindingBlock::NotFound)),
        Some((state, _, _, _, _)) if state != "queued" && state != "verifying" => {
            Ok(RebuildState::Blocked(MergeBindingBlock::NotVerifying))
        }
        Some((_, version, _, _, _)) if version != expected_version => {
            Ok(RebuildState::Blocked(MergeBindingBlock::StateConflict))
        }
        Some((prior_state, _, target_ref, prior_base, candidate_head)) => {
            let claims = load_queue_claims(conn, command.scope.company_id.as_str(), request)?;
            let plan = plan_source(conn, command.scope.company_id.as_str(), request)?;
            Ok(RebuildState::Ready {
                target_ref,
                prior_state,
                prior_base,
                candidate_head,
                claims,
                plan,
            })
        }
    }
}

fn persist_rebuild(
    tx: &mut UnitOfWork<'_>,
    command: &RepositoryCommand<'_>,
    persist: RebuildPersist<'_>,
) -> Result<BoundMergeOutcome, StoreError> {
    let company = command.scope.company_id.as_str();
    let project = command.scope.project_id.as_ref().unwrap().as_str();
    let existing: Option<(String, String)> = tx.conn.query_row(
        "SELECT new_request,merge_commit FROM merge_queue_rebuilds WHERE company_id=?1 AND source_request=?2 AND source_version=?3",
        params![company, persist.source, persist.version],
        |r| Ok((r.get(0)?, r.get(1)?)),
    ).optional()?;
    if let Some((stored_new, stored_merge)) = existing {
        return Ok(
            if stored_new == persist.new_request && stored_merge == persist.merge_commit {
                BoundMergeOutcome::Rebuilt {
                    merge_commit: stored_merge,
                    new_request: stored_new,
                }
            } else {
                BoundMergeOutcome::Blocked(MergeBindingBlock::RebuildConflict)
            },
        );
    }
    tx.conn.execute_batch("SAVEPOINT p3_rebuild_merge")?;
    let persisted = (|| -> Result<BoundMergeOutcome, StoreError> {
        match tx.conn.execute(
            "INSERT INTO merge_queue_rebuilds(company_id,source_request,source_version,new_request,prior_state,prior_base,new_base,candidate_head,merge_commit) VALUES(?1,?2,?3,?4,?5,?6,?7,?8,?9)",
            params![
                company,
                persist.source,
                persist.version,
                persist.new_request,
                persist.prior_state,
                persist.prior_base,
                persist.new_base,
                persist.candidate_head,
                persist.merge_commit
            ],
        ) {
            Ok(_) => {}
            Err(err) if is_unique_violation(&err) => {
                return Ok(BoundMergeOutcome::Blocked(
                    MergeBindingBlock::RebuildConflict,
                ));
            }
            Err(err) => return Err(err.into()),
        }
        let changed = tx.conn.execute(
            "UPDATE merge_queue_items SET state='rejected',version=version+1,rejection_reason=?4 WHERE company_id=?1 AND request_id=?2 AND version=?3 AND state IN ('queued','verifying')",
            params![company, persist.source, persist.version, REBUILT_OCCUPANCY_REASON],
        )?;
        if changed != 1 {
            return Err(rusqlite::Error::QueryReturnedNoRows.into());
        }
        let item = MergeQueueInput {
            company_id: company.into(),
            repository_id: command.repository_id.into(),
            target_ref: {
                let target: String = tx.conn.query_row(
                    "SELECT target_ref FROM merge_queue_items WHERE company_id=?1 AND request_id=?2",
                    params![company, persist.source],
                    |r| r.get(0),
                )?;
                target
            },
            request_id: persist.new_request.into(),
            candidate_head: persist.candidate_head.into(),
            base_target: persist.new_base.into(),
        };
        match tx.enqueue_merge_item(&item, persist.claims)? {
            MergeEnqueueOutcome::Queued => {}
            _ => {
                return Ok(BoundMergeOutcome::Blocked(
                    MergeBindingBlock::RebuildConflict,
                ));
            }
        }
        tx.conn.execute(
            "INSERT INTO merge_repository_bindings(company_id,request_id,repository_id,project_id,requested_by,requested_by_kind,bound_at_ms) VALUES(?1,?2,?3,?4,?5,?6,?7)",
            params![
                company,
                persist.new_request,
                command.repository_id,
                project,
                command.actor.id.as_str(),
                kind(command.actor),
                command.at_ms
            ],
        )?;
        if let Some((plan, package, revision, commit)) = persist.plan {
            tx.conn.execute(
                "INSERT INTO merge_queue_plan_sources(company_id,request_id,plan_revision_id,package_id,candidate_revision,candidate_commit) VALUES(?1,?2,?3,?4,?5,?6)",
                params![
                    company,
                    persist.new_request,
                    plan,
                    package,
                    revision,
                    commit
                ],
            )?;
        }
        Ok(BoundMergeOutcome::Rebuilt {
            merge_commit: persist.merge_commit.into(),
            new_request: persist.new_request.into(),
        })
    })();
    match persisted {
        Ok(BoundMergeOutcome::Rebuilt {
            merge_commit,
            new_request,
        }) => {
            tx.conn.execute_batch("RELEASE p3_rebuild_merge")?;
            Ok(BoundMergeOutcome::Rebuilt {
                merge_commit,
                new_request,
            })
        }
        Ok(other) => {
            tx.conn
                .execute_batch("ROLLBACK TO p3_rebuild_merge; RELEASE p3_rebuild_merge")?;
            Ok(other)
        }
        Err(error) => {
            tx.conn
                .execute_batch("ROLLBACK TO p3_rebuild_merge; RELEASE p3_rebuild_merge")?;
            Err(error)
        }
    }
}

fn load_queue_claims(
    conn: &rusqlite::Connection,
    company: &str,
    request: &str,
) -> Result<Vec<SharedClaim>, StoreError> {
    let mut query = conn.prepare(
        "SELECT kind,value,attempt,note FROM merge_queue_claims WHERE company_id=?1 AND request_id=?2 ORDER BY kind,value",
    )?;
    let rows = query
        .query_map(params![company, request], |r| {
            Ok((
                r.get::<_, String>(0)?,
                r.get::<_, String>(1)?,
                r.get::<_, String>(2)?,
                r.get::<_, String>(3)?,
            ))
        })?
        .collect::<Result<Vec<_>, _>>()?;
    let mut claims = Vec::with_capacity(rows.len());
    for (kind, value, attempt, note) in rows {
        let Some(kind) = shared_kind(&kind) else {
            return Err(rusqlite::Error::InvalidQuery.into());
        };
        claims.push(SharedClaim {
            kind,
            value,
            attempt,
            note,
        });
    }
    Ok(claims)
}

enum RetireState {
    Blocked(MergeBindingBlock),
    Replay,
    Ready { prior_state: String },
}

fn retire_state(
    conn: &rusqlite::Connection,
    command: &RepositoryCommand<'_>,
    request: &str,
    expected_version: i64,
    reason: &str,
) -> Result<RetireState, StoreError> {
    let registered: Option<String> = conn
        .query_row(
            "SELECT project_id FROM repository_registrations WHERE company_id=?1 AND repository_id=?2",
            params![command.scope.company_id.as_str(), command.repository_id],
            |r| r.get(0),
        )
        .optional()?;
    if let Some(project) = registered
        && Some(project.as_str()) != command.scope.project_id.as_ref().map(DomainId::as_str)
    {
        return Ok(RetireState::Blocked(MergeBindingBlock::ScopeMismatch));
    }
    if binding(conn, command.scope.company_id.as_str(), request)?.is_some() {
        return Ok(RetireState::Blocked(MergeBindingBlock::HasBinding));
    }
    let row: Option<(String, i64, String)> = conn
        .query_row(
            "SELECT repository_id,version,state FROM merge_queue_items WHERE company_id=?1 AND request_id=?2",
            params![command.scope.company_id.as_str(), request],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
        )
        .optional()?;
    match row {
        None => Ok(RetireState::Blocked(MergeBindingBlock::NotFound)),
        Some((repository, _, _)) if repository != command.repository_id => {
            Ok(RetireState::Blocked(MergeBindingBlock::ScopeMismatch))
        }
        Some((_, _, state)) if state == "rejected" => {
            let existing: Option<String> = conn.query_row(
                "SELECT reason FROM merge_queue_legacy_withdrawals WHERE company_id=?1 AND request_id=?2 AND queue_version=?3",
                params![command.scope.company_id.as_str(), request, expected_version],
                |r| r.get(0),
            ).optional()?;
            match existing {
                Some(stored) if stored == reason => Ok(RetireState::Replay),
                Some(_) => Ok(RetireState::Blocked(MergeBindingBlock::WithdrawalConflict)),
                None => Ok(RetireState::Blocked(MergeBindingBlock::AlreadyRejected)),
            }
        }
        Some((_, version, _)) if version != expected_version => {
            Ok(RetireState::Blocked(MergeBindingBlock::StateConflict))
        }
        Some((_, _, state)) if state != "queued" && state != "verifying" => {
            Ok(RetireState::Blocked(MergeBindingBlock::InvalidInput))
        }
        Some((_, _, prior_state)) => {
            let existing: Option<String> = conn.query_row(
                "SELECT reason FROM merge_queue_legacy_withdrawals WHERE company_id=?1 AND request_id=?2 AND queue_version=?3",
                params![command.scope.company_id.as_str(), request, expected_version],
                |r| r.get(0),
            ).optional()?;
            match existing {
                Some(stored) if stored == reason => Ok(RetireState::Replay),
                Some(_) => Ok(RetireState::Blocked(MergeBindingBlock::WithdrawalConflict)),
                None => Ok(RetireState::Ready { prior_state }),
            }
        }
    }
}

fn persist_withdrawal(
    conn: &rusqlite::Connection,
    company: &str,
    request: &str,
    version: i64,
    repository: &str,
    prior_state: &str,
    reason: &str,
) -> Result<BoundMergeOutcome, StoreError> {
    let existing: Option<String> = conn.query_row(
        "SELECT reason FROM merge_queue_legacy_withdrawals WHERE company_id=?1 AND request_id=?2 AND queue_version=?3",
        params![company, request, version],
        |r| r.get(0),
    ).optional()?;
    if let Some(stored) = existing {
        return Ok(if stored == reason {
            BoundMergeOutcome::Retired
        } else {
            BoundMergeOutcome::Blocked(MergeBindingBlock::WithdrawalConflict)
        });
    }
    match conn.execute(
        "INSERT INTO merge_queue_legacy_withdrawals(company_id,request_id,queue_version,repository_id,prior_state,reason) VALUES(?1,?2,?3,?4,?5,?6)",
        params![company, request, version, repository, prior_state, reason],
    ) {
        Ok(_) => {
            let changed = conn.execute(
                "UPDATE merge_queue_items SET state='rejected',version=version+1,rejection_reason=?4 WHERE company_id=?1 AND request_id=?2 AND version=?3 AND state IN ('queued','verifying')",
                params![company, request, version, reason],
            )?;
            if changed == 1 {
                Ok(BoundMergeOutcome::Retired)
            } else {
                Err(rusqlite::Error::QueryReturnedNoRows.into())
            }
        }
        Err(err) if is_unique_violation(&err) => {
            let stored: Option<String> = conn.query_row(
                "SELECT reason FROM merge_queue_legacy_withdrawals WHERE company_id=?1 AND request_id=?2 AND queue_version=?3",
                params![company, request, version],
                |r| r.get(0),
            ).optional()?;
            match stored {
                Some(stored) if stored == reason => Ok(BoundMergeOutcome::Retired),
                Some(_) => Ok(BoundMergeOutcome::Blocked(MergeBindingBlock::WithdrawalConflict)),
                None => Err(err.into()),
            }
        }
        Err(err) => Err(err.into()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::BodConfig;
    use crate::domain::Scope;
    use crate::store::repository::RepositoryMutation;
    use crate::workspace_safety::SharedKind;
    use rusqlite::params;
    use std::path::{Path, PathBuf};
    use std::sync::atomic::{AtomicU64, Ordering};

    struct Fixture {
        root: PathBuf,
        repo: PathBuf,
        db: PathBuf,
        scope: Scope,
        actor: Principal,
        head: String,
    }
    impl Fixture {
        fn new() -> Self {
            static NEXT: AtomicU64 = AtomicU64::new(0);
            let root = std::env::temp_dir().join(format!(
                "bod-merge-bind-{}-{}",
                std::process::id(),
                NEXT.fetch_add(1, Ordering::Relaxed)
            ));
            std::fs::create_dir(&root).unwrap();
            let repo = root.join("repo");
            std::fs::create_dir(&repo).unwrap();
            git(&repo, &["init", "-q", "-b", "main"]);
            git(&repo, &["config", "user.email", "fixture@example.test"]);
            git(&repo, &["config", "user.name", "fixture"]);
            git(&repo, &["commit", "--allow-empty", "-qm", "fixture"]);
            let head = git_stdout(&repo, &["rev-parse", "HEAD"]);
            let fixture = Self {
                db: root.join("host.sqlite"),
                root,
                repo,
                scope: Scope {
                    company_id: DomainId::new("c"),
                    project_id: Some(DomainId::new("p")),
                    issue_id: None,
                },
                actor: actor("owner"),
                head,
            };
            let mut store = fixture.store();
            store.conn.execute_batch("INSERT INTO project_members(company_id,project_id,principal_id,kind,revision,active,updated_at_ms) VALUES('c','p','owner','user',1,1,0),('c','p','worker','user',1,1,0),('c','other','owner','user',1,1,0); INSERT INTO grants(principal_id,company_id,project_id,permission,revision,active) VALUES('owner','c','p','ManageScope',1,1),('owner','c','p','Dispatch',1,1),('worker','c','p','Dispatch',1,1);").unwrap();
            assert_eq!(
                store
                    .register_repository(&fixture.command(), &fixture.observe())
                    .unwrap(),
                RepositoryMutation::Registered
            );
            fixture
        }
        fn store(&self) -> SqliteStore {
            SqliteStore::open(&self.db, &BodConfig::default()).unwrap()
        }
        fn observe(&self) -> RepositoryObservation {
            RepositoryObservation::capture(&self.repo).unwrap()
        }
        fn command(&self) -> RepositoryCommand<'_> {
            RepositoryCommand {
                scope: &self.scope,
                repository_id: "repo",
                actor: &self.actor,
                correlation_id: "bound-merge",
                at: "2026-11-28T00:00:00Z",
                at_ms: 0,
            }
        }
        fn item(&self, request: &str) -> MergeQueueInput {
            self.item_combo(request, &self.head, &self.head)
        }
        fn planned<'a>(
            &'a self,
            request: &'a str,
            plan: &'a str,
            package: &'a str,
            revision: &'a str,
        ) -> PlannedMergeInput<'a> {
            PlannedMergeInput {
                request,
                target_ref: "refs/heads/main",
                base_target: &self.head,
                plan_revision_id: plan,
                package_id: package,
                candidate_revision: revision,
            }
        }
        fn item_combo(&self, request: &str, candidate: &str, base: &str) -> MergeQueueInput {
            MergeQueueInput {
                company_id: "c".into(),
                repository_id: "repo".into(),
                target_ref: "refs/heads/main".into(),
                request_id: request.into(),
                candidate_head: candidate.into(),
                base_target: base.into(),
            }
        }
        fn commit(&self, message: &str) -> String {
            git(&self.repo, &["commit", "--allow-empty", "-qm", message]);
            git_stdout(&self.repo, &["rev-parse", "HEAD"])
        }
        fn two_parent_merge(&self) -> (String, String, String) {
            git(&self.repo, &["checkout", "-q", "-b", "feature"]);
            let candidate = self.commit("candidate");
            git(&self.repo, &["checkout", "-q", "main"]);
            let target = self.commit("target");
            git(
                &self.repo,
                &["merge", "-q", "--no-ff", "-m", "merge", "feature"],
            );
            let merged = git_stdout(&self.repo, &["rev-parse", "HEAD"]);
            (target, candidate, merged)
        }
        fn two_parent_content_merge(&self) -> (String, String, String) {
            git(&self.repo, &["checkout", "-q", "-b", "feature"]);
            std::fs::write(self.repo.join("candidate.txt"), "candidate\n").unwrap();
            git(&self.repo, &["add", "candidate.txt"]);
            let candidate = self.commit("candidate");
            git(&self.repo, &["checkout", "-q", "main"]);
            std::fs::write(self.repo.join("target.txt"), "target\n").unwrap();
            git(&self.repo, &["add", "target.txt"]);
            let target = self.commit("target");
            git(
                &self.repo,
                &["merge", "-q", "--no-ff", "-m", "merge", "feature"],
            );
            let merged = git_stdout(&self.repo, &["rev-parse", "HEAD"]);
            (target, candidate, merged)
        }
        fn two_parent_content_merge_kept_target(&self) -> (String, String, String) {
            git(&self.repo, &["checkout", "-q", "-b", "feature"]);
            std::fs::write(self.repo.join("candidate.txt"), "candidate\n").unwrap();
            git(&self.repo, &["add", "candidate.txt"]);
            let candidate = self.commit("candidate");
            git(&self.repo, &["checkout", "-q", "main"]);
            std::fs::write(self.repo.join("target.txt"), "target\n").unwrap();
            git(&self.repo, &["add", "target.txt"]);
            let target = self.commit("target");
            git(&self.repo, &["checkout", "-q", "-b", "merge-work"]);
            git(
                &self.repo,
                &["merge", "-q", "--no-ff", "-m", "merge", "feature"],
            );
            let merged = git_stdout(&self.repo, &["rev-parse", "HEAD"]);
            git(&self.repo, &["checkout", "-q", "main"]);
            assert_eq!(git_stdout(&self.repo, &["rev-parse", "HEAD"]), target);
            (target, candidate, merged)
        }
        fn two_attempts_kept_target(&self) -> (String, String, String, String) {
            let base = git_stdout(&self.repo, &["rev-parse", "HEAD"]);
            git(&self.repo, &["checkout", "-q", "-b", "attempt-a"]);
            std::fs::write(self.repo.join("a.txt"), "a\n").unwrap();
            git(&self.repo, &["add", "a.txt"]);
            let candidate_a = self.commit("attempt-a");
            git(&self.repo, &["checkout", "-q", "main"]);
            git(&self.repo, &["checkout", "-q", "-b", "attempt-b"]);
            std::fs::write(self.repo.join("b.txt"), "b\n").unwrap();
            git(&self.repo, &["add", "b.txt"]);
            let candidate_b = self.commit("attempt-b");
            git(&self.repo, &["checkout", "-q", "main"]);
            git(&self.repo, &["checkout", "-q", "-b", "merge-a"]);
            git(
                &self.repo,
                &["merge", "-q", "--no-ff", "-m", "merge-a", "attempt-a"],
            );
            let merged_a = git_stdout(&self.repo, &["rev-parse", "HEAD"]);
            git(&self.repo, &["checkout", "-q", "main"]);
            assert_eq!(git_stdout(&self.repo, &["rev-parse", "HEAD"]), base);
            (base, candidate_a, merged_a, candidate_b)
        }
        fn forged_target_tree_merge(&self, target: &str, candidate: &str) -> String {
            let tree = git_stdout(&self.repo, &["rev-parse", &format!("{target}^{{tree}}")]);
            git_stdout(
                &self.repo,
                &[
                    "commit-tree",
                    &tree,
                    "-p",
                    target,
                    "-p",
                    candidate,
                    "-m",
                    "forged",
                ],
            )
        }
        fn conflicting_parent_merge(&self) -> (String, String, String) {
            git(&self.repo, &["checkout", "-q", "-b", "conflict"]);
            std::fs::write(self.repo.join("conflict.txt"), "candidate\n").unwrap();
            git(&self.repo, &["add", "conflict.txt"]);
            let candidate = self.commit("conflict-candidate");
            git(&self.repo, &["checkout", "-q", "main"]);
            std::fs::write(self.repo.join("conflict.txt"), "target\n").unwrap();
            git(&self.repo, &["add", "conflict.txt"]);
            let target = self.commit("conflict-target");
            let forged = self.forged_target_tree_merge(&target, &candidate);
            (target, candidate, forged)
        }
    }
    impl Drop for Fixture {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.root);
        }
    }
    fn actor(id: &str) -> Principal {
        Principal {
            id: DomainId::new(id),
            kind: PrincipalKind::User,
            claimed_roles: Vec::new(),
        }
    }
    fn git(path: &Path, args: &[&str]) {
        let out = crate::merge_queue::scoped_git(path)
            .args(args)
            .output()
            .unwrap();
        assert!(
            out.status.success(),
            "{}",
            String::from_utf8_lossy(&out.stderr)
        );
    }
    fn git_stdout(path: &Path, args: &[&str]) -> String {
        let out = crate::merge_queue::scoped_git(path)
            .args(args)
            .output()
            .unwrap();
        assert!(
            out.status.success(),
            "{}",
            String::from_utf8_lossy(&out.stderr)
        );
        String::from_utf8(out.stdout).unwrap().trim().into()
    }
    fn blocked(reason: MergeBindingBlock) -> BoundMergeOutcome {
        BoundMergeOutcome::Blocked(reason)
    }
    fn queued() -> BoundMergeOutcome {
        BoundMergeOutcome::Queue(MergeEnqueueOutcome::Queued)
    }
    fn assert_queued(store: &SqliteStore, request: &str) {
        let row = store.merge_queue_item("c", request).unwrap().unwrap();
        assert_eq!(row.state, "queued");
        assert_eq!(row.version, 1);
        assert_eq!(row.claimed_target, None);
    }
    fn host_content_checks() -> Vec<VerificationCheckSpec> {
        vec![
            VerificationCheckSpec {
                label: "candidate".into(),
                argv: vec![
                    "git".into(),
                    "cat-file".into(),
                    "-e".into(),
                    "HEAD:candidate.txt".into(),
                ],
            },
            VerificationCheckSpec {
                label: "target".into(),
                argv: vec![
                    "git".into(),
                    "cat-file".into(),
                    "-e".into(),
                    "HEAD:target.txt".into(),
                ],
            },
        ]
    }
    fn host_file_check(path: &str) -> Vec<VerificationCheckSpec> {
        vec![VerificationCheckSpec {
            label: path.into(),
            argv: vec![
                "git".into(),
                "cat-file".into(),
                "-e".into(),
                format!("HEAD:{path}"),
            ],
        }]
    }
    fn host_missing_check() -> Vec<VerificationCheckSpec> {
        vec![VerificationCheckSpec {
            label: "missing".into(),
            argv: vec![
                "git".into(),
                "cat-file".into(),
                "-e".into(),
                "HEAD:missing.txt".into(),
            ],
        }]
    }
    fn host_checked_kept_target(f: &Fixture, store: &mut SqliteStore) -> (String, String, String) {
        let (target, candidate, merged) = f.two_parent_content_merge_kept_target();
        let observed = f.observe();
        assert_eq!(
            store
                .enqueue_registered_merge(
                    &f.command(),
                    &f.item_combo("request", &candidate, &target),
                    &[],
                    &observed
                )
                .unwrap(),
            queued()
        );
        assert_eq!(
            store
                .claim_registered_merge(&f.command(), "request", 1, &target, &observed)
                .unwrap(),
            BoundMergeOutcome::Claimed
        );
        assert_eq!(
            store
                .inspect_claimed_merge(&f.command(), "request", 2, &merged, &observed)
                .unwrap(),
            BoundMergeOutcome::Inspected
        );
        assert_eq!(
            store
                .check_claimed_merge_tree(&f.command(), "request", 2, &merged, &observed)
                .unwrap(),
            BoundMergeOutcome::TreeChecked
        );
        assert_eq!(
            store
                .verify_claimed_merge_host(
                    &f.command(),
                    "request",
                    2,
                    &merged,
                    &host_content_checks(),
                    10_000,
                    &observed
                )
                .unwrap(),
            BoundMergeOutcome::HostChecked
        );
        (target, candidate, merged)
    }
    fn grant_accept(store: &SqliteStore) {
        store
            .conn
            .execute_batch("INSERT INTO grants(principal_id,company_id,project_id,permission,revision,active) VALUES('owner','c','p','Accept',1,1);")
            .unwrap();
    }
    fn ref_updated_kept_target(f: &Fixture, store: &mut SqliteStore) -> (String, String, String) {
        let (target, candidate, merged) = host_checked_kept_target(f, store);
        let observed = f.observe();
        assert_eq!(
            store
                .update_claimed_merge_ref(&f.command(), "request", 2, &merged, &observed)
                .unwrap(),
            BoundMergeOutcome::RefUpdated
        );
        (target, candidate, merged)
    }

    #[test]
    fn bound_request_survives_restart_replays_and_cannot_use_raw_claim() {
        let f = Fixture::new();
        let item = f.item("request");
        let observed = f.observe();
        let mut store = f.store();
        assert_eq!(
            store
                .enqueue_registered_merge(&f.command(), &item, &[], &observed)
                .unwrap(),
            queued()
        );
        let mut tx = store.transaction().unwrap();
        assert!(!tx.claim_merge_item("c", "request", 1, &f.head).unwrap());
        tx.commit().unwrap();
        drop(store);
        let mut store = f.store();
        assert_eq!(
            store
                .enqueue_registered_merge(&f.command(), &item, &[], &f.observe())
                .unwrap(),
            BoundMergeOutcome::Queue(MergeEnqueueOutcome::Replay {
                state: "queued".into(),
                version: 1
            })
        );
        let mut changed = item.clone();
        changed.candidate_head = f.commit("other");
        assert_eq!(
            store
                .enqueue_registered_merge(&f.command(), &changed, &[], &observed)
                .unwrap(),
            BoundMergeOutcome::Queue(MergeEnqueueOutcome::IdempotencyConflict)
        );
        let worker = actor("worker");
        let command = RepositoryCommand {
            actor: &worker,
            ..f.command()
        };
        assert_eq!(
            store
                .enqueue_registered_merge(&command, &item, &[], &observed)
                .unwrap(),
            blocked(MergeBindingBlock::BindingConflict)
        );
        assert_eq!(
            store
                .claim_registered_merge(&command, "request", 1, &f.head, &observed)
                .unwrap(),
            BoundMergeOutcome::Claimed
        );
        assert_eq!(
            store
                .claim_registered_merge(&command, "request", 1, &f.head, &observed)
                .unwrap(),
            blocked(MergeBindingBlock::StateConflict)
        );
        let row = store.merge_queue_item("c", "request").unwrap().unwrap();
        assert_eq!(row.version, 2);
        assert_eq!(row.claimed_target.as_deref(), Some(f.head.as_str()));
    }

    #[test]
    fn legacy_queue_is_never_promoted_by_replay_or_claim() {
        let f = Fixture::new();
        let mut store = f.store();
        let item = f.item("legacy");
        let mut tx = store.transaction().unwrap();
        assert_eq!(
            tx.enqueue_merge_item(&item, &[]).unwrap(),
            MergeEnqueueOutcome::Queued
        );
        tx.commit().unwrap();
        assert_eq!(
            store
                .enqueue_registered_merge(&f.command(), &item, &[], &f.observe())
                .unwrap(),
            blocked(MergeBindingBlock::LegacyUnbound)
        );
        assert_eq!(
            store
                .claim_registered_merge(&f.command(), "legacy", 1, &f.head, &f.observe())
                .unwrap(),
            blocked(MergeBindingBlock::LegacyUnbound)
        );
        assert!(binding(&store.conn, "c", "legacy").unwrap().is_none());
        assert_queued(&store, "legacy");
    }

    #[test]
    fn claim_rechecks_both_principals_and_repository_revocation_without_advancing() {
        let f = Fixture::new();
        let mut store = f.store();
        let observed = f.observe();
        let worker = actor("worker");
        let cmd = RepositoryCommand {
            actor: &worker,
            ..f.command()
        };
        assert_eq!(
            store
                .enqueue_registered_merge(&f.command(), &f.item("request"), &[], &observed)
                .unwrap(),
            queued()
        );
        store
            .conn
            .execute_batch(
                "UPDATE grants SET active=0 WHERE principal_id='owner' AND permission='Dispatch';",
            )
            .unwrap();
        assert_eq!(
            store
                .claim_registered_merge(&cmd, "request", 1, &f.head, &observed)
                .unwrap(),
            blocked(MergeBindingBlock::SubmitterDenied)
        );
        assert_queued(&store, "request");
        store.conn.execute_batch("UPDATE grants SET active=1 WHERE principal_id='owner'; UPDATE grants SET active=0 WHERE principal_id='worker';").unwrap();
        assert_eq!(
            store
                .claim_registered_merge(&cmd, "request", 1, &f.head, &observed)
                .unwrap(),
            blocked(MergeBindingBlock::Denied)
        );
        assert_queued(&store, "request");
        store
            .conn
            .execute_batch("UPDATE grants SET active=1;")
            .unwrap();
        assert_eq!(
            store.revoke_repository(&f.command()).unwrap(),
            RepositoryMutation::Revoked
        );
        assert!(store.conn.execute_batch("INSERT OR REPLACE INTO repository_revocations SELECT * FROM repository_revocations;").is_err());
        assert_eq!(
            store
                .claim_registered_merge(&cmd, "request", 1, &f.head, &observed)
                .unwrap(),
            blocked(MergeBindingBlock::RepositoryRevoked)
        );
        assert_eq!(
            store
                .enqueue_registered_merge(&f.command(), &f.item("request"), &[], &observed)
                .unwrap(),
            blocked(MergeBindingBlock::RepositoryRevoked)
        );
        assert_queued(&store, "request");
    }

    #[test]
    fn wrong_scope_unknown_repository_and_replaced_directory_fail_closed() {
        let f = Fixture::new();
        let mut store = f.store();
        let observed = f.observe();
        assert_eq!(
            store
                .enqueue_registered_merge(&f.command(), &f.item("request"), &[], &observed)
                .unwrap(),
            queued()
        );
        let mut other = f.scope.clone();
        other.project_id = Some(DomainId::new("other"));
        let wrong = RepositoryCommand {
            scope: &other,
            ..f.command()
        };
        assert_eq!(
            store
                .claim_registered_merge(&wrong, "request", 1, &f.head, &observed)
                .unwrap(),
            blocked(MergeBindingBlock::Denied)
        );
        store.conn.execute_batch("INSERT INTO grants(principal_id,company_id,project_id,permission,revision,active) VALUES('owner','c','other','Dispatch',2,1);").unwrap();
        assert_eq!(
            store
                .claim_registered_merge(&wrong, "request", 1, &f.head, &observed)
                .unwrap(),
            blocked(MergeBindingBlock::ScopeMismatch)
        );
        let unknown = RepositoryCommand {
            repository_id: "unknown",
            ..f.command()
        };
        let mut unknown_item = f.item("unknown");
        unknown_item.repository_id = "unknown".into();
        assert_eq!(
            store
                .enqueue_registered_merge(&unknown, &unknown_item, &[], &observed)
                .unwrap(),
            blocked(MergeBindingBlock::NotRegistered)
        );
        let mut foreign = f.item("foreign");
        foreign.company_id = "elsewhere".into();
        assert_eq!(
            store
                .enqueue_registered_merge(&f.command(), &foreign, &[], &observed)
                .unwrap(),
            blocked(MergeBindingBlock::InvalidInput)
        );
        std::fs::rename(f.repo.join(".git"), f.repo.join("old-git")).unwrap();
        git(&f.repo, &["init", "-q"]);
        assert_eq!(
            store
                .claim_registered_merge(&f.command(), "request", 1, &f.head, &f.observe())
                .unwrap(),
            blocked(MergeBindingBlock::IdentityMismatch)
        );
        assert_eq!(
            store
                .enqueue_registered_merge(&f.command(), &f.item("replacement"), &[], &f.observe())
                .unwrap(),
            blocked(MergeBindingBlock::IdentityMismatch)
        );
        assert_queued(&store, "request");
        assert!(
            store
                .merge_queue_item("c", "replacement")
                .unwrap()
                .is_none()
        );
    }

    #[test]
    fn binding_and_audit_failures_roll_back_the_entire_queue_operation() {
        let f = Fixture::new();
        let mut store = f.store();
        let item = f.item("request");
        let observed = f.observe();
        let bad = RepositoryCommand {
            correlation_id: "token=bad-audit",
            ..f.command()
        };
        assert!(
            store
                .enqueue_registered_merge(&bad, &item, &[], &observed)
                .is_err()
        );
        assert!(store.merge_queue_item("c", "request").unwrap().is_none());
        assert!(binding(&store.conn, "c", "request").unwrap().is_none());
        store.conn.execute_batch("CREATE TRIGGER inject_binding_failure BEFORE INSERT ON merge_repository_bindings BEGIN SELECT RAISE(ABORT,'injected binding failure'); END;").unwrap();
        assert!(
            store
                .enqueue_registered_merge(&f.command(), &item, &[], &observed)
                .is_err()
        );
        assert!(store.merge_queue_item("c", "request").unwrap().is_none());
        store
            .conn
            .execute_batch("DROP TRIGGER inject_binding_failure;")
            .unwrap();
        assert_eq!(
            store
                .enqueue_registered_merge(&f.command(), &item, &[], &observed)
                .unwrap(),
            queued()
        );
        assert!(
            store
                .claim_registered_merge(&bad, "request", 1, &f.head, &observed)
                .is_err()
        );
        assert_queued(&store, "request");
        let count: i64 = store
            .conn
            .query_row(
                "SELECT COUNT(*) FROM merge_queue_target_observations",
                [],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(count, 0);
    }

    #[test]
    fn binding_and_bound_request_identity_cannot_be_rewritten_and_conflicts_still_block() {
        let f = Fixture::new();
        let mut store = f.store();
        let observed = f.observe();
        let claim = SharedClaim::new(SharedKind::ApiSchema, "api/v1", "attempt");
        assert_eq!(
            store
                .enqueue_registered_merge(
                    &f.command(),
                    &f.item("request"),
                    std::slice::from_ref(&claim),
                    &observed
                )
                .unwrap(),
            queued()
        );
        for sql in [
            "UPDATE merge_repository_bindings SET requested_by='worker'",
            "DELETE FROM merge_repository_bindings",
            "UPDATE merge_queue_items SET candidate_head='changed'",
            "UPDATE merge_queue_items SET repository_id='different'",
            "DELETE FROM merge_queue_items",
            "INSERT OR REPLACE INTO repository_registrations SELECT * FROM repository_registrations",
            "INSERT OR REPLACE INTO merge_repository_bindings SELECT * FROM merge_repository_bindings",
            "INSERT OR REPLACE INTO merge_queue_items SELECT * FROM merge_queue_items",
            "INSERT OR REPLACE INTO merge_queue_claims SELECT * FROM merge_queue_claims",
            "UPDATE merge_queue_claims SET value='changed'",
            "DELETE FROM merge_queue_claims",
        ] {
            assert!(store.conn.execute_batch(sql).is_err(), "{sql}");
        }
        assert!(matches!(
            store
                .enqueue_registered_merge(&f.command(), &f.item("conflict"), &[claim], &observed)
                .unwrap(),
            BoundMergeOutcome::Queue(MergeEnqueueOutcome::Conflict { .. })
        ));
        assert!(binding(&store.conn, "c", "conflict").unwrap().is_none());
        assert!(store.merge_queue_item("c", "conflict").unwrap().is_none());
    }

    #[test]
    fn two_connections_claim_one_bound_version_only_once() {
        let f = Fixture::new();
        let mut store = f.store();
        assert_eq!(
            store
                .enqueue_registered_merge(&f.command(), &f.item("request"), &[], &f.observe())
                .unwrap(),
            queued()
        );
        drop(store);
        let barrier = std::sync::Arc::new(std::sync::Barrier::new(2));
        let handles: Vec<_> = (0..2)
            .map(|_| {
                let db = f.db.clone();
                let repo = f.repo.clone();
                let scope = f.scope.clone();
                let head = f.head.clone();
                let barrier = barrier.clone();
                std::thread::spawn(move || {
                    let mut store = SqliteStore::open(&db, &BodConfig::default()).unwrap();
                    let observed = RepositoryObservation::capture(&repo).unwrap();
                    let worker = actor("worker");
                    let cmd = RepositoryCommand {
                        scope: &scope,
                        repository_id: "repo",
                        actor: &worker,
                        correlation_id: "claim-race",
                        at: "t",
                        at_ms: 0,
                    };
                    barrier.wait();
                    store
                        .claim_registered_merge(&cmd, "request", 1, &head, &observed)
                        .unwrap()
                })
            })
            .collect();
        let results: Vec<_> = handles.into_iter().map(|h| h.join().unwrap()).collect();
        assert_eq!(
            results
                .iter()
                .filter(|r| **r == BoundMergeOutcome::Claimed)
                .count(),
            1
        );
        assert_eq!(
            results
                .iter()
                .filter(|r| **r == blocked(MergeBindingBlock::StateConflict))
                .count(),
            1
        );
        let store = f.store();
        assert_eq!(store.list_audit_events("c", "claim-race").unwrap().len(), 2);
    }

    #[test]
    fn enqueue_and_claim_require_existing_commit_objects() {
        let f = Fixture::new();
        let mut store = f.store();
        let observed = f.observe();
        let missing = "a".repeat(40);
        let mut missing_item = f.item("missing");
        missing_item.candidate_head = missing.clone();
        assert_eq!(
            store
                .enqueue_registered_merge(&f.command(), &missing_item, &[], &observed)
                .unwrap(),
            blocked(MergeBindingBlock::ObjectMissing)
        );
        assert!(store.merge_queue_item("c", "missing").unwrap().is_none());
        let tree = git_stdout(&f.repo, &["rev-parse", "HEAD^{tree}"]);
        let mut tree_item = f.item("tree");
        tree_item.candidate_head = tree.clone();
        assert_eq!(
            store
                .enqueue_registered_merge(&f.command(), &tree_item, &[], &observed)
                .unwrap(),
            blocked(MergeBindingBlock::NotCommit)
        );
        assert!(store.merge_queue_item("c", "tree").unwrap().is_none());
        assert_eq!(
            store
                .enqueue_registered_merge(&f.command(), &f.item("request"), &[], &observed)
                .unwrap(),
            queued()
        );
        assert_eq!(
            store
                .claim_registered_merge(&f.command(), "request", 1, &missing, &observed)
                .unwrap(),
            blocked(MergeBindingBlock::ObjectMissing)
        );
        assert_eq!(
            store
                .claim_registered_merge(&f.command(), "request", 1, &tree, &observed)
                .unwrap(),
            blocked(MergeBindingBlock::NotCommit)
        );
        assert_queued(&store, "request");
        let object = f
            .repo
            .join(".git/objects")
            .join(&f.head[..2])
            .join(&f.head[2..]);
        std::fs::remove_file(&object).expect("fixture commit is a loose object");
        assert_eq!(
            store
                .enqueue_registered_merge(&f.command(), &f.item("request"), &[], &f.observe())
                .unwrap(),
            blocked(MergeBindingBlock::ObjectMissing)
        );
        assert_queued(&store, "request");
    }

    #[test]
    fn claim_refuses_when_target_head_differs_from_base_target() {
        let f = Fixture::new();
        let mut store = f.store();
        let observed = f.observe();
        assert_eq!(
            store
                .enqueue_registered_merge(&f.command(), &f.item("request"), &[], &observed)
                .unwrap(),
            queued()
        );
        let moved = f.commit("moved");
        assert_ne!(moved, f.head);
        assert_eq!(
            store
                .claim_registered_merge(&f.command(), "request", 1, &moved, &observed)
                .unwrap(),
            blocked(MergeBindingBlock::NeedsRebuild)
        );
        assert_queued(&store, "request");
        let observations: i64 = store
            .conn
            .query_row(
                "SELECT COUNT(*) FROM merge_queue_target_observations",
                [],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(observations, 0);
        assert_eq!(
            store
                .claim_registered_merge(&f.command(), "request", 1, &f.head, &observed)
                .unwrap(),
            BoundMergeOutcome::Claimed
        );
        let row = store.merge_queue_item("c", "request").unwrap().unwrap();
        assert_eq!(row.state, "verifying");
        assert_eq!(row.claimed_target.as_deref(), Some(f.head.as_str()));
    }

    #[test]
    fn inspect_refuses_unclaimed_mismatch_and_replaced_directory() {
        let f = Fixture::new();
        let mut store = f.store();
        let (target, candidate, merged) = f.two_parent_merge();
        let observed = f.observe();
        let item = f.item_combo("request", &candidate, &target);
        assert_eq!(
            store
                .enqueue_registered_merge(&f.command(), &item, &[], &observed)
                .unwrap(),
            queued()
        );
        assert_eq!(
            store
                .inspect_claimed_merge(&f.command(), "request", 1, &merged, &observed)
                .unwrap(),
            blocked(MergeBindingBlock::NotVerifying)
        );
        assert_eq!(
            store
                .claim_registered_merge(&f.command(), "request", 1, &target, &observed)
                .unwrap(),
            BoundMergeOutcome::Claimed
        );
        assert_eq!(
            store
                .inspect_claimed_merge(&f.command(), "request", 1, &merged, &observed)
                .unwrap(),
            blocked(MergeBindingBlock::StateConflict)
        );
        assert_eq!(
            store
                .inspect_claimed_merge(&f.command(), "request", 2, &candidate, &observed)
                .unwrap(),
            blocked(MergeBindingBlock::ParentMismatch)
        );
        std::fs::rename(f.repo.join(".git"), f.repo.join("old-git")).unwrap();
        git(&f.repo, &["init", "-q"]);
        assert_eq!(
            store
                .inspect_claimed_merge(&f.command(), "request", 2, &merged, &f.observe())
                .unwrap(),
            blocked(MergeBindingBlock::IdentityMismatch)
        );
        let inspections: i64 = store
            .conn
            .query_row(
                "SELECT COUNT(*) FROM merge_queue_git_inspections",
                [],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(inspections, 0);
        let row = store.merge_queue_item("c", "request").unwrap().unwrap();
        assert_eq!(row.state, "verifying");
        assert_eq!(row.version, 2);
    }

    #[test]
    fn inspect_persists_ordered_parents_once_without_accepting() {
        let f = Fixture::new();
        let mut store = f.store();
        let (target, candidate, merged) = f.two_parent_merge();
        let observed = f.observe();
        let before = git_stdout(&f.repo, &["rev-parse", "HEAD"]);
        assert_eq!(
            store
                .enqueue_registered_merge(
                    &f.command(),
                    &f.item_combo("request", &candidate, &target),
                    &[],
                    &observed
                )
                .unwrap(),
            queued()
        );
        assert_eq!(
            store
                .claim_registered_merge(&f.command(), "request", 1, &target, &observed)
                .unwrap(),
            BoundMergeOutcome::Claimed
        );
        assert_eq!(
            store
                .inspect_claimed_merge(&f.command(), "request", 2, &merged, &observed)
                .unwrap(),
            BoundMergeOutcome::Inspected
        );
        assert_eq!(
            store
                .inspect_claimed_merge(&f.command(), "request", 2, &merged, &observed)
                .unwrap(),
            BoundMergeOutcome::Inspected
        );
        let tree = git_stdout(&f.repo, &["rev-parse", &format!("{merged}^{{tree}}")]);
        let other = git_stdout(
            &f.repo,
            &[
                "commit-tree",
                &tree,
                "-p",
                &target,
                "-p",
                &candidate,
                "-m",
                "other",
            ],
        );
        assert_ne!(other, merged);
        assert_eq!(
            store
                .inspect_claimed_merge(&f.command(), "request", 2, &other, &observed)
                .unwrap(),
            blocked(MergeBindingBlock::InspectionConflict)
        );
        let stored: String = store
            .conn
            .query_row(
                "SELECT merge_commit FROM merge_queue_git_inspections WHERE request_id='request'",
                [],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(stored, merged);
        for sql in [
            "UPDATE merge_queue_git_inspections SET merge_commit='changed'",
            "DELETE FROM merge_queue_git_inspections",
            "INSERT OR REPLACE INTO merge_queue_git_inspections SELECT * FROM merge_queue_git_inspections",
        ] {
            assert!(store.conn.execute_batch(sql).is_err(), "{sql}");
        }
        let inspections: i64 = store
            .conn
            .query_row(
                "SELECT COUNT(*) FROM merge_queue_git_inspections",
                [],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(inspections, 1);
        let row = store.merge_queue_item("c", "request").unwrap().unwrap();
        assert_eq!(row.state, "verifying");
        assert_eq!(row.version, 2);
        assert_eq!(git_stdout(&f.repo, &["rev-parse", "HEAD"]), before);
        let records: i64 = store
            .conn
            .query_row("SELECT COUNT(*) FROM verification_records", [], |r| {
                r.get(0)
            })
            .unwrap();
        let accepted: i64 = store
            .conn
            .query_row("SELECT COUNT(*) FROM acceptances", [], |r| r.get(0))
            .unwrap();
        assert_eq!(records, 0);
        assert_eq!(accepted, 0);
        let bad = RepositoryCommand {
            correlation_id: "token=bad-audit",
            ..f.command()
        };
        assert!(
            store
                .inspect_claimed_merge(&bad, "request", 2, &merged, &observed)
                .is_err()
        );
        let inspections: i64 = store
            .conn
            .query_row(
                "SELECT COUNT(*) FROM merge_queue_git_inspections",
                [],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(inspections, 1);
    }

    #[test]
    fn tree_check_refuses_before_inspect_forged_tree_and_conflict() {
        let f = Fixture::new();
        let mut store = f.store();
        let (target, candidate, merged) = f.two_parent_content_merge();
        let observed = f.observe();
        assert_eq!(
            store
                .enqueue_registered_merge(
                    &f.command(),
                    &f.item_combo("request", &candidate, &target),
                    &[],
                    &observed
                )
                .unwrap(),
            queued()
        );
        assert_eq!(
            store
                .check_claimed_merge_tree(&f.command(), "request", 1, &merged, &observed)
                .unwrap(),
            blocked(MergeBindingBlock::NotVerifying)
        );
        assert_eq!(
            store
                .claim_registered_merge(&f.command(), "request", 1, &target, &observed)
                .unwrap(),
            BoundMergeOutcome::Claimed
        );
        assert_eq!(
            store
                .check_claimed_merge_tree(&f.command(), "request", 2, &merged, &observed)
                .unwrap(),
            blocked(MergeBindingBlock::NeedInspection)
        );
        let forged = f.forged_target_tree_merge(&target, &candidate);
        assert_ne!(forged, merged);
        assert_eq!(
            store
                .inspect_claimed_merge(&f.command(), "request", 2, &forged, &observed)
                .unwrap(),
            BoundMergeOutcome::Inspected
        );
        assert_eq!(
            store
                .check_claimed_merge_tree(&f.command(), "request", 2, &forged, &observed)
                .unwrap(),
            blocked(MergeBindingBlock::TreeMismatch)
        );
        assert_eq!(
            store
                .check_claimed_merge_tree(&f.command(), "request", 2, &merged, &observed)
                .unwrap(),
            blocked(MergeBindingBlock::TreeCheckConflict)
        );
        let checks: i64 = store
            .conn
            .query_row("SELECT COUNT(*) FROM merge_queue_tree_checks", [], |r| {
                r.get(0)
            })
            .unwrap();
        assert_eq!(checks, 0);
        std::fs::rename(f.repo.join(".git"), f.repo.join("old-git")).unwrap();
        git(&f.repo, &["init", "-q"]);
        assert_eq!(
            store
                .check_claimed_merge_tree(&f.command(), "request", 2, &forged, &f.observe())
                .unwrap(),
            blocked(MergeBindingBlock::IdentityMismatch)
        );
    }

    #[test]
    fn tree_check_refuses_conflicted_parents() {
        let f = Fixture::new();
        let mut store = f.store();
        let (target, candidate, conflicted) = f.conflicting_parent_merge();
        let observed = f.observe();
        assert_eq!(
            store
                .enqueue_registered_merge(
                    &f.command(),
                    &f.item_combo("request", &candidate, &target),
                    &[],
                    &observed
                )
                .unwrap(),
            queued()
        );
        assert_eq!(
            store
                .claim_registered_merge(&f.command(), "request", 1, &target, &observed)
                .unwrap(),
            BoundMergeOutcome::Claimed
        );
        assert_eq!(
            store
                .inspect_claimed_merge(&f.command(), "request", 2, &conflicted, &observed)
                .unwrap(),
            BoundMergeOutcome::Inspected
        );
        assert_eq!(
            store
                .check_claimed_merge_tree(&f.command(), "request", 2, &conflicted, &observed)
                .unwrap(),
            blocked(MergeBindingBlock::TreeConflict)
        );
        let checks: i64 = store
            .conn
            .query_row("SELECT COUNT(*) FROM merge_queue_tree_checks", [], |r| {
                r.get(0)
            })
            .unwrap();
        assert_eq!(checks, 0);
        assert_eq!(
            store
                .merge_queue_item("c", "request")
                .unwrap()
                .unwrap()
                .state,
            "verifying"
        );
    }

    #[test]
    fn tree_check_persists_clean_merge_once_without_accepting() {
        let f = Fixture::new();
        let mut store = f.store();
        let (target, candidate, merged) = f.two_parent_content_merge();
        let observed = f.observe();
        let before = git_stdout(&f.repo, &["rev-parse", "HEAD"]);
        assert_eq!(
            store
                .enqueue_registered_merge(
                    &f.command(),
                    &f.item_combo("request", &candidate, &target),
                    &[],
                    &observed
                )
                .unwrap(),
            queued()
        );
        assert_eq!(
            store
                .claim_registered_merge(&f.command(), "request", 1, &target, &observed)
                .unwrap(),
            BoundMergeOutcome::Claimed
        );
        assert_eq!(
            store
                .inspect_claimed_merge(&f.command(), "request", 2, &merged, &observed)
                .unwrap(),
            BoundMergeOutcome::Inspected
        );
        assert_eq!(
            store
                .check_claimed_merge_tree(&f.command(), "request", 2, &merged, &observed)
                .unwrap(),
            BoundMergeOutcome::TreeChecked
        );
        assert_eq!(
            store
                .check_claimed_merge_tree(&f.command(), "request", 2, &merged, &observed)
                .unwrap(),
            BoundMergeOutcome::TreeChecked
        );
        let tree = git_stdout(&f.repo, &["rev-parse", &format!("{merged}^{{tree}}")]);
        let other = git_stdout(
            &f.repo,
            &[
                "commit-tree",
                &tree,
                "-p",
                &target,
                "-p",
                &candidate,
                "-m",
                "other",
            ],
        );
        assert_ne!(other, merged);
        assert_eq!(
            store
                .check_claimed_merge_tree(&f.command(), "request", 2, &other, &observed)
                .unwrap(),
            blocked(MergeBindingBlock::TreeCheckConflict)
        );
        let stored: String = store
            .conn
            .query_row(
                "SELECT merge_commit FROM merge_queue_tree_checks WHERE request_id='request'",
                [],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(stored, merged);
        for sql in [
            "UPDATE merge_queue_tree_checks SET merge_commit='changed'",
            "DELETE FROM merge_queue_tree_checks",
            "INSERT OR REPLACE INTO merge_queue_tree_checks SELECT * FROM merge_queue_tree_checks",
        ] {
            assert!(store.conn.execute_batch(sql).is_err(), "{sql}");
        }
        let checks: i64 = store
            .conn
            .query_row("SELECT COUNT(*) FROM merge_queue_tree_checks", [], |r| {
                r.get(0)
            })
            .unwrap();
        assert_eq!(checks, 1);
        let row = store.merge_queue_item("c", "request").unwrap().unwrap();
        assert_eq!(row.state, "verifying");
        assert_eq!(row.version, 2);
        assert_eq!(git_stdout(&f.repo, &["rev-parse", "HEAD"]), before);
        let records: i64 = store
            .conn
            .query_row("SELECT COUNT(*) FROM verification_records", [], |r| {
                r.get(0)
            })
            .unwrap();
        let accepted: i64 = store
            .conn
            .query_row("SELECT COUNT(*) FROM acceptances", [], |r| r.get(0))
            .unwrap();
        assert_eq!(records, 0);
        assert_eq!(accepted, 0);
        let bad = RepositoryCommand {
            correlation_id: "token=bad-audit",
            ..f.command()
        };
        assert!(
            store
                .check_claimed_merge_tree(&bad, "request", 2, &merged, &observed)
                .is_err()
        );
        let checks: i64 = store
            .conn
            .query_row("SELECT COUNT(*) FROM merge_queue_tree_checks", [], |r| {
                r.get(0)
            })
            .unwrap();
        assert_eq!(checks, 1);
    }

    #[test]
    fn host_check_refuses_before_tree_check_and_failed_commands() {
        let f = Fixture::new();
        let mut store = f.store();
        let (target, candidate, merged) = f.two_parent_content_merge();
        let observed = f.observe();
        let checks = host_content_checks();
        assert_eq!(
            store
                .enqueue_registered_merge(
                    &f.command(),
                    &f.item_combo("request", &candidate, &target),
                    &[],
                    &observed
                )
                .unwrap(),
            queued()
        );
        assert_eq!(
            store
                .verify_claimed_merge_host(
                    &f.command(),
                    "request",
                    1,
                    &merged,
                    &checks,
                    10_000,
                    &observed
                )
                .unwrap(),
            blocked(MergeBindingBlock::NotVerifying)
        );
        assert_eq!(
            store
                .claim_registered_merge(&f.command(), "request", 1, &target, &observed)
                .unwrap(),
            BoundMergeOutcome::Claimed
        );
        assert_eq!(
            store
                .inspect_claimed_merge(&f.command(), "request", 2, &merged, &observed)
                .unwrap(),
            BoundMergeOutcome::Inspected
        );
        assert_eq!(
            store
                .verify_claimed_merge_host(
                    &f.command(),
                    "request",
                    2,
                    &merged,
                    &checks,
                    10_000,
                    &observed
                )
                .unwrap(),
            blocked(MergeBindingBlock::NeedTreeCheck)
        );
        assert_eq!(
            store
                .check_claimed_merge_tree(&f.command(), "request", 2, &merged, &observed)
                .unwrap(),
            BoundMergeOutcome::TreeChecked
        );
        assert_eq!(
            store
                .verify_claimed_merge_host(
                    &f.command(),
                    "request",
                    2,
                    &merged,
                    &host_missing_check(),
                    10_000,
                    &observed
                )
                .unwrap(),
            blocked(MergeBindingBlock::HostCheckFailed)
        );
        let hosts: i64 = store
            .conn
            .query_row("SELECT COUNT(*) FROM merge_queue_host_checks", [], |r| {
                r.get(0)
            })
            .unwrap();
        assert_eq!(hosts, 0);
        std::fs::rename(f.repo.join(".git"), f.repo.join("old-git")).unwrap();
        git(&f.repo, &["init", "-q"]);
        assert_eq!(
            store
                .verify_claimed_merge_host(
                    &f.command(),
                    "request",
                    2,
                    &merged,
                    &checks,
                    10_000,
                    &f.observe()
                )
                .unwrap(),
            blocked(MergeBindingBlock::IdentityMismatch)
        );
    }

    #[test]
    fn host_check_persists_passing_commands_once_without_accepting() {
        let f = Fixture::new();
        let mut store = f.store();
        let (target, candidate, merged) = f.two_parent_content_merge();
        let observed = f.observe();
        let before = git_stdout(&f.repo, &["rev-parse", "HEAD"]);
        let checks = host_content_checks();
        assert_eq!(
            store
                .enqueue_registered_merge(
                    &f.command(),
                    &f.item_combo("request", &candidate, &target),
                    &[],
                    &observed
                )
                .unwrap(),
            queued()
        );
        assert_eq!(
            store
                .claim_registered_merge(&f.command(), "request", 1, &target, &observed)
                .unwrap(),
            BoundMergeOutcome::Claimed
        );
        assert_eq!(
            store
                .inspect_claimed_merge(&f.command(), "request", 2, &merged, &observed)
                .unwrap(),
            BoundMergeOutcome::Inspected
        );
        assert_eq!(
            store
                .check_claimed_merge_tree(&f.command(), "request", 2, &merged, &observed)
                .unwrap(),
            BoundMergeOutcome::TreeChecked
        );
        assert_eq!(
            store
                .verify_claimed_merge_host(
                    &f.command(),
                    "request",
                    2,
                    &merged,
                    &checks,
                    10_000,
                    &observed
                )
                .unwrap(),
            BoundMergeOutcome::HostChecked
        );
        assert_eq!(
            store
                .verify_claimed_merge_host(
                    &f.command(),
                    "request",
                    2,
                    &merged,
                    &checks,
                    10_000,
                    &observed
                )
                .unwrap(),
            BoundMergeOutcome::HostChecked
        );
        assert_eq!(
            store
                .verify_claimed_merge_host(
                    &f.command(),
                    "request",
                    2,
                    &merged,
                    &host_missing_check(),
                    10_000,
                    &observed
                )
                .unwrap(),
            blocked(MergeBindingBlock::HostCheckConflict)
        );
        let stored: String = store
            .conn
            .query_row(
                "SELECT merge_commit FROM merge_queue_host_checks WHERE request_id='request'",
                [],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(stored, merged);
        for sql in [
            "UPDATE merge_queue_host_checks SET merge_commit='changed'",
            "DELETE FROM merge_queue_host_checks",
            "INSERT OR REPLACE INTO merge_queue_host_checks SELECT * FROM merge_queue_host_checks",
        ] {
            assert!(store.conn.execute_batch(sql).is_err(), "{sql}");
        }
        let hosts: i64 = store
            .conn
            .query_row("SELECT COUNT(*) FROM merge_queue_host_checks", [], |r| {
                r.get(0)
            })
            .unwrap();
        assert_eq!(hosts, 1);
        let row = store.merge_queue_item("c", "request").unwrap().unwrap();
        assert_eq!(row.state, "verifying");
        assert_eq!(row.version, 2);
        assert_eq!(git_stdout(&f.repo, &["rev-parse", "HEAD"]), before);
        let records: i64 = store
            .conn
            .query_row("SELECT COUNT(*) FROM verification_records", [], |r| {
                r.get(0)
            })
            .unwrap();
        let accepted: i64 = store
            .conn
            .query_row("SELECT COUNT(*) FROM acceptances", [], |r| r.get(0))
            .unwrap();
        assert_eq!(records, 0);
        assert_eq!(accepted, 0);
        let bad = RepositoryCommand {
            correlation_id: "token=bad-audit",
            ..f.command()
        };
        assert!(
            store
                .verify_claimed_merge_host(&bad, "request", 2, &merged, &checks, 10_000, &observed)
                .is_err()
        );
        let hosts: i64 = store
            .conn
            .query_row("SELECT COUNT(*) FROM merge_queue_host_checks", [], |r| {
                r.get(0)
            })
            .unwrap();
        assert_eq!(hosts, 1);
    }

    #[test]
    fn ref_update_refuses_before_host_check_and_when_target_moved() {
        let f = Fixture::new();
        let mut store = f.store();
        let (target, candidate, merged) = f.two_parent_content_merge_kept_target();
        let observed = f.observe();
        assert_eq!(
            store
                .enqueue_registered_merge(
                    &f.command(),
                    &f.item_combo("request", &candidate, &target),
                    &[],
                    &observed
                )
                .unwrap(),
            queued()
        );
        assert_eq!(
            store
                .update_claimed_merge_ref(&f.command(), "request", 1, &merged, &observed)
                .unwrap(),
            blocked(MergeBindingBlock::NotVerifying)
        );
        assert_eq!(
            store
                .claim_registered_merge(&f.command(), "request", 1, &target, &observed)
                .unwrap(),
            BoundMergeOutcome::Claimed
        );
        assert_eq!(
            store
                .inspect_claimed_merge(&f.command(), "request", 2, &merged, &observed)
                .unwrap(),
            BoundMergeOutcome::Inspected
        );
        assert_eq!(
            store
                .check_claimed_merge_tree(&f.command(), "request", 2, &merged, &observed)
                .unwrap(),
            BoundMergeOutcome::TreeChecked
        );
        assert_eq!(
            store
                .update_claimed_merge_ref(&f.command(), "request", 2, &merged, &observed)
                .unwrap(),
            blocked(MergeBindingBlock::NeedHostCheck)
        );
        assert_eq!(
            git_stdout(&f.repo, &["rev-parse", "refs/heads/main"]),
            target
        );
        assert_eq!(
            store
                .verify_claimed_merge_host(
                    &f.command(),
                    "request",
                    2,
                    &merged,
                    &host_content_checks(),
                    10_000,
                    &observed
                )
                .unwrap(),
            BoundMergeOutcome::HostChecked
        );
        let moved = f.commit("moved");
        assert_eq!(
            store
                .update_claimed_merge_ref(&f.command(), "request", 2, &merged, &observed)
                .unwrap(),
            blocked(MergeBindingBlock::TargetMoved)
        );
        assert_eq!(
            git_stdout(&f.repo, &["rev-parse", "refs/heads/main"]),
            moved
        );
        let updates: i64 = store
            .conn
            .query_row("SELECT COUNT(*) FROM merge_queue_ref_updates", [], |r| {
                r.get(0)
            })
            .unwrap();
        assert_eq!(updates, 0);
        let records: i64 = store
            .conn
            .query_row("SELECT COUNT(*) FROM verification_records", [], |r| {
                r.get(0)
            })
            .unwrap();
        let accepted: i64 = store
            .conn
            .query_row("SELECT COUNT(*) FROM acceptances", [], |r| r.get(0))
            .unwrap();
        assert_eq!(records, 0);
        assert_eq!(accepted, 0);
    }

    #[test]
    fn ref_update_persists_expected_old_once_without_accepting() {
        let f = Fixture::new();
        let mut store = f.store();
        let (target, _candidate, merged) = host_checked_kept_target(&f, &mut store);
        let observed = f.observe();
        assert_eq!(
            git_stdout(&f.repo, &["rev-parse", "refs/heads/main"]),
            target
        );
        assert_eq!(
            store
                .update_claimed_merge_ref(&f.command(), "request", 2, &merged, &observed)
                .unwrap(),
            BoundMergeOutcome::RefUpdated
        );
        assert_eq!(
            git_stdout(&f.repo, &["rev-parse", "refs/heads/main"]),
            merged
        );
        assert_eq!(
            store
                .update_claimed_merge_ref(&f.command(), "request", 2, &merged, &observed)
                .unwrap(),
            BoundMergeOutcome::RefUpdated
        );
        assert_eq!(
            git_stdout(&f.repo, &["rev-parse", "refs/heads/main"]),
            merged
        );
        assert_eq!(
            store
                .update_claimed_merge_ref(&f.command(), "request", 2, &target, &observed)
                .unwrap(),
            blocked(MergeBindingBlock::HostCheckConflict)
        );
        let stored: (String, String) = store
            .conn
            .query_row(
                "SELECT expected_old,new_commit FROM merge_queue_ref_updates WHERE request_id='request'",
                [],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .unwrap();
        assert_eq!(stored, (target.clone(), merged.clone()));
        for sql in [
            "UPDATE merge_queue_ref_updates SET new_commit='changed'",
            "DELETE FROM merge_queue_ref_updates",
            "INSERT OR REPLACE INTO merge_queue_ref_updates SELECT * FROM merge_queue_ref_updates",
        ] {
            assert!(store.conn.execute_batch(sql).is_err(), "{sql}");
        }
        let updates: i64 = store
            .conn
            .query_row("SELECT COUNT(*) FROM merge_queue_ref_updates", [], |r| {
                r.get(0)
            })
            .unwrap();
        assert_eq!(updates, 1);
        let row = store.merge_queue_item("c", "request").unwrap().unwrap();
        assert_eq!(row.state, "verifying");
        assert_eq!(row.version, 2);
        let records: i64 = store
            .conn
            .query_row("SELECT COUNT(*) FROM verification_records", [], |r| {
                r.get(0)
            })
            .unwrap();
        let accepted: i64 = store
            .conn
            .query_row("SELECT COUNT(*) FROM acceptances", [], |r| r.get(0))
            .unwrap();
        assert_eq!(records, 0);
        assert_eq!(accepted, 0);
        let bad = RepositoryCommand {
            correlation_id: "token=bad-audit",
            ..f.command()
        };
        assert!(
            store
                .update_claimed_merge_ref(&bad, "request", 2, &merged, &observed)
                .is_err()
        );
        let updates: i64 = store
            .conn
            .query_row("SELECT COUNT(*) FROM merge_queue_ref_updates", [], |r| {
                r.get(0)
            })
            .unwrap();
        assert_eq!(updates, 1);
        std::fs::rename(f.repo.join(".git"), f.repo.join("old-git")).unwrap();
        git(&f.repo, &["init", "-q"]);
        assert_eq!(
            store
                .update_claimed_merge_ref(&f.command(), "request", 2, &merged, &f.observe())
                .unwrap(),
            blocked(MergeBindingBlock::IdentityMismatch)
        );
        assert_eq!(updates, 1);
    }

    #[test]
    fn ref_update_records_already_at_new_without_rewriting() {
        let f = Fixture::new();
        let mut store = f.store();
        let (target, _candidate, merged) = host_checked_kept_target(&f, &mut store);
        let observed = f.observe();
        git(
            &f.repo,
            &["update-ref", "refs/heads/main", &merged, &target],
        );
        assert_eq!(
            git_stdout(&f.repo, &["rev-parse", "refs/heads/main"]),
            merged
        );
        assert_eq!(
            store
                .update_claimed_merge_ref(&f.command(), "request", 2, &merged, &observed)
                .unwrap(),
            BoundMergeOutcome::RefUpdated
        );
        assert_eq!(
            git_stdout(&f.repo, &["rev-parse", "refs/heads/main"]),
            merged
        );
        let updates: i64 = store
            .conn
            .query_row("SELECT COUNT(*) FROM merge_queue_ref_updates", [], |r| {
                r.get(0)
            })
            .unwrap();
        assert_eq!(updates, 1);
        let accepted: i64 = store
            .conn
            .query_row("SELECT COUNT(*) FROM acceptances", [], |r| r.get(0))
            .unwrap();
        assert_eq!(accepted, 0);
    }

    #[test]
    fn ref_update_refuses_symbolic_target_ref() {
        let f = Fixture::new();
        let mut store = f.store();
        let (_target, _candidate, merged) = host_checked_kept_target(&f, &mut store);
        let observed = f.observe();
        git(&f.repo, &["checkout", "-q", "--detach"]);
        git(
            &f.repo,
            &["symbolic-ref", "refs/heads/main", "refs/heads/merge-work"],
        );
        assert_eq!(
            store
                .update_claimed_merge_ref(&f.command(), "request", 2, &merged, &observed)
                .unwrap(),
            blocked(MergeBindingBlock::SymbolicTargetRef)
        );
        let updates: i64 = store
            .conn
            .query_row("SELECT COUNT(*) FROM merge_queue_ref_updates", [], |r| {
                r.get(0)
            })
            .unwrap();
        assert_eq!(updates, 0);
        assert_eq!(
            git_stdout(&f.repo, &["rev-parse", "refs/heads/merge-work"]),
            merged
        );
    }

    #[test]
    fn accept_refuses_before_ref_update_and_when_target_moved() {
        let f = Fixture::new();
        let mut store = f.store();
        grant_accept(&store);
        let (target, candidate, merged) = f.two_parent_content_merge_kept_target();
        let observed = f.observe();
        assert_eq!(
            store
                .enqueue_registered_merge(
                    &f.command(),
                    &f.item_combo("request", &candidate, &target),
                    &[],
                    &observed
                )
                .unwrap(),
            queued()
        );
        assert_eq!(
            store
                .accept_claimed_merge(&f.command(), "request", 1, &merged, &observed)
                .unwrap(),
            blocked(MergeBindingBlock::NotVerifying)
        );
        assert_eq!(
            store
                .claim_registered_merge(&f.command(), "request", 1, &target, &observed)
                .unwrap(),
            BoundMergeOutcome::Claimed
        );
        assert_eq!(
            store
                .inspect_claimed_merge(&f.command(), "request", 2, &merged, &observed)
                .unwrap(),
            BoundMergeOutcome::Inspected
        );
        assert_eq!(
            store
                .check_claimed_merge_tree(&f.command(), "request", 2, &merged, &observed)
                .unwrap(),
            BoundMergeOutcome::TreeChecked
        );
        assert_eq!(
            store
                .verify_claimed_merge_host(
                    &f.command(),
                    "request",
                    2,
                    &merged,
                    &host_content_checks(),
                    10_000,
                    &observed
                )
                .unwrap(),
            BoundMergeOutcome::HostChecked
        );
        assert_eq!(
            store
                .accept_claimed_merge(&f.command(), "request", 2, &merged, &observed)
                .unwrap(),
            blocked(MergeBindingBlock::NeedRefUpdate)
        );
        assert_eq!(
            store
                .update_claimed_merge_ref(&f.command(), "request", 2, &merged, &observed)
                .unwrap(),
            BoundMergeOutcome::RefUpdated
        );
        let moved = f.commit("moved");
        assert_eq!(
            store
                .accept_claimed_merge(&f.command(), "request", 2, &merged, &observed)
                .unwrap(),
            blocked(MergeBindingBlock::TargetMoved)
        );
        assert_eq!(
            git_stdout(&f.repo, &["rev-parse", "refs/heads/main"]),
            moved
        );
        let accepted: i64 = store
            .conn
            .query_row("SELECT COUNT(*) FROM merge_queue_acceptances", [], |r| {
                r.get(0)
            })
            .unwrap();
        assert_eq!(accepted, 0);
        let records: i64 = store
            .conn
            .query_row("SELECT COUNT(*) FROM verification_records", [], |r| {
                r.get(0)
            })
            .unwrap();
        let artifacts: i64 = store
            .conn
            .query_row("SELECT COUNT(*) FROM acceptances", [], |r| r.get(0))
            .unwrap();
        assert_eq!(records, 0);
        assert_eq!(artifacts, 0);
    }

    #[test]
    fn accept_persists_once_without_consuming_queue_or_artifact_accept() {
        let f = Fixture::new();
        let mut store = f.store();
        let (target, _candidate, merged) = ref_updated_kept_target(&f, &mut store);
        let observed = f.observe();
        assert_eq!(
            store
                .accept_claimed_merge(&f.command(), "request", 2, &merged, &observed)
                .unwrap(),
            blocked(MergeBindingBlock::Denied)
        );
        grant_accept(&store);
        assert_eq!(
            git_stdout(&f.repo, &["rev-parse", "refs/heads/main"]),
            merged
        );
        assert_eq!(
            store
                .accept_claimed_merge(&f.command(), "request", 2, &merged, &observed)
                .unwrap(),
            BoundMergeOutcome::Accepted
        );
        assert_eq!(
            store
                .accept_claimed_merge(&f.command(), "request", 2, &merged, &observed)
                .unwrap(),
            BoundMergeOutcome::Accepted
        );
        assert_eq!(
            store
                .accept_claimed_merge(&f.command(), "request", 2, &target, &observed)
                .unwrap(),
            blocked(MergeBindingBlock::AcceptConflict)
        );
        let stored: (String, String) = store
            .conn
            .query_row(
                "SELECT expected_old,new_commit FROM merge_queue_acceptances WHERE request_id='request'",
                [],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .unwrap();
        assert_eq!(stored, (target.clone(), merged.clone()));
        for sql in [
            "UPDATE merge_queue_acceptances SET new_commit='changed'",
            "DELETE FROM merge_queue_acceptances",
            "INSERT OR REPLACE INTO merge_queue_acceptances SELECT * FROM merge_queue_acceptances",
        ] {
            assert!(store.conn.execute_batch(sql).is_err(), "{sql}");
        }
        let accepted: i64 = store
            .conn
            .query_row("SELECT COUNT(*) FROM merge_queue_acceptances", [], |r| {
                r.get(0)
            })
            .unwrap();
        assert_eq!(accepted, 1);
        let row = store.merge_queue_item("c", "request").unwrap().unwrap();
        assert_eq!(row.state, "verifying");
        assert_eq!(row.version, 2);
        let records: i64 = store
            .conn
            .query_row("SELECT COUNT(*) FROM verification_records", [], |r| {
                r.get(0)
            })
            .unwrap();
        let artifacts: i64 = store
            .conn
            .query_row("SELECT COUNT(*) FROM acceptances", [], |r| r.get(0))
            .unwrap();
        assert_eq!(records, 0);
        assert_eq!(artifacts, 0);
        let bad = RepositoryCommand {
            correlation_id: "token=bad-audit",
            ..f.command()
        };
        assert!(
            store
                .accept_claimed_merge(&bad, "request", 2, &merged, &observed)
                .is_err()
        );
        let accepted: i64 = store
            .conn
            .query_row("SELECT COUNT(*) FROM merge_queue_acceptances", [], |r| {
                r.get(0)
            })
            .unwrap();
        assert_eq!(accepted, 1);
        std::fs::rename(f.repo.join(".git"), f.repo.join("old-git")).unwrap();
        git(&f.repo, &["init", "-q"]);
        assert_eq!(
            store
                .accept_claimed_merge(&f.command(), "request", 2, &merged, &f.observe())
                .unwrap(),
            blocked(MergeBindingBlock::IdentityMismatch)
        );
    }

    #[test]
    fn consume_refuses_before_acceptance_and_when_target_moved() {
        let f = Fixture::new();
        let mut store = f.store();
        let (target, candidate, merged) = f.two_parent_content_merge_kept_target();
        let observed = f.observe();
        let claim = SharedClaim::new(SharedKind::ApiSchema, "api/v1", "attempt");
        assert_eq!(
            store
                .enqueue_registered_merge(
                    &f.command(),
                    &f.item_combo("request", &candidate, &target),
                    std::slice::from_ref(&claim),
                    &observed
                )
                .unwrap(),
            queued()
        );
        assert_eq!(
            store
                .consume_claimed_merge(&f.command(), "request", 1, &merged, &observed)
                .unwrap(),
            blocked(MergeBindingBlock::Denied)
        );
        grant_accept(&store);
        assert_eq!(
            store
                .consume_claimed_merge(&f.command(), "request", 1, &merged, &observed)
                .unwrap(),
            blocked(MergeBindingBlock::NotVerifying)
        );
        assert_eq!(
            store
                .claim_registered_merge(&f.command(), "request", 1, &target, &observed)
                .unwrap(),
            BoundMergeOutcome::Claimed
        );
        assert_eq!(
            store
                .inspect_claimed_merge(&f.command(), "request", 2, &merged, &observed)
                .unwrap(),
            BoundMergeOutcome::Inspected
        );
        assert_eq!(
            store
                .check_claimed_merge_tree(&f.command(), "request", 2, &merged, &observed)
                .unwrap(),
            BoundMergeOutcome::TreeChecked
        );
        assert_eq!(
            store
                .verify_claimed_merge_host(
                    &f.command(),
                    "request",
                    2,
                    &merged,
                    &host_content_checks(),
                    10_000,
                    &observed
                )
                .unwrap(),
            BoundMergeOutcome::HostChecked
        );
        assert_eq!(
            store
                .update_claimed_merge_ref(&f.command(), "request", 2, &merged, &observed)
                .unwrap(),
            BoundMergeOutcome::RefUpdated
        );
        assert_eq!(
            store
                .consume_claimed_merge(&f.command(), "request", 2, &merged, &observed)
                .unwrap(),
            blocked(MergeBindingBlock::NeedAcceptance)
        );
        assert_eq!(
            store
                .accept_claimed_merge(&f.command(), "request", 2, &merged, &observed)
                .unwrap(),
            BoundMergeOutcome::Accepted
        );
        let moved = f.commit("moved");
        assert_eq!(
            store
                .consume_claimed_merge(&f.command(), "request", 2, &merged, &observed)
                .unwrap(),
            blocked(MergeBindingBlock::TargetMoved)
        );
        assert_eq!(
            git_stdout(&f.repo, &["rev-parse", "refs/heads/main"]),
            moved
        );
        let consumed: i64 = store
            .conn
            .query_row("SELECT COUNT(*) FROM merge_queue_consumptions", [], |r| {
                r.get(0)
            })
            .unwrap();
        assert_eq!(consumed, 0);
        let row = store.merge_queue_item("c", "request").unwrap().unwrap();
        assert_eq!(row.state, "verifying");
        assert_eq!(row.version, 2);
        let records: i64 = store
            .conn
            .query_row("SELECT COUNT(*) FROM verification_records", [], |r| {
                r.get(0)
            })
            .unwrap();
        let artifacts: i64 = store
            .conn
            .query_row("SELECT COUNT(*) FROM acceptances", [], |r| r.get(0))
            .unwrap();
        assert_eq!(records, 0);
        assert_eq!(artifacts, 0);
    }

    #[test]
    fn consume_persists_once_releases_fifo_and_keeps_accepted_claims() {
        let f = Fixture::new();
        let mut store = f.store();
        let claim = SharedClaim::new(SharedKind::ApiSchema, "api/v1", "attempt");
        let (target, _candidate, merged) = {
            let (target, candidate, merged) = f.two_parent_content_merge_kept_target();
            let observed = f.observe();
            assert_eq!(
                store
                    .enqueue_registered_merge(
                        &f.command(),
                        &f.item_combo("request", &candidate, &target),
                        std::slice::from_ref(&claim),
                        &observed
                    )
                    .unwrap(),
                queued()
            );
            assert_eq!(
                store
                    .claim_registered_merge(&f.command(), "request", 1, &target, &observed)
                    .unwrap(),
                BoundMergeOutcome::Claimed
            );
            assert_eq!(
                store
                    .inspect_claimed_merge(&f.command(), "request", 2, &merged, &observed)
                    .unwrap(),
                BoundMergeOutcome::Inspected
            );
            assert_eq!(
                store
                    .check_claimed_merge_tree(&f.command(), "request", 2, &merged, &observed)
                    .unwrap(),
                BoundMergeOutcome::TreeChecked
            );
            assert_eq!(
                store
                    .verify_claimed_merge_host(
                        &f.command(),
                        "request",
                        2,
                        &merged,
                        &host_content_checks(),
                        10_000,
                        &observed
                    )
                    .unwrap(),
                BoundMergeOutcome::HostChecked
            );
            assert_eq!(
                store
                    .update_claimed_merge_ref(&f.command(), "request", 2, &merged, &observed)
                    .unwrap(),
                BoundMergeOutcome::RefUpdated
            );
            grant_accept(&store);
            assert_eq!(
                store
                    .accept_claimed_merge(&f.command(), "request", 2, &merged, &observed)
                    .unwrap(),
                BoundMergeOutcome::Accepted
            );
            (target, candidate, merged)
        };
        let observed = f.observe();
        assert_eq!(
            git_stdout(&f.repo, &["rev-parse", "refs/heads/main"]),
            merged
        );
        assert_eq!(
            store
                .consume_claimed_merge(&f.command(), "request", 2, &merged, &observed)
                .unwrap(),
            BoundMergeOutcome::Consumed
        );
        assert_eq!(
            store
                .consume_claimed_merge(&f.command(), "request", 2, &merged, &observed)
                .unwrap(),
            BoundMergeOutcome::Consumed
        );
        assert_eq!(
            store
                .consume_claimed_merge(&f.command(), "request", 2, &target, &observed)
                .unwrap(),
            blocked(MergeBindingBlock::ConsumeConflict)
        );
        let stored: (String, String) = store
            .conn
            .query_row(
                "SELECT expected_old,new_commit FROM merge_queue_consumptions WHERE request_id='request'",
                [],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .unwrap();
        assert_eq!(stored, (target.clone(), merged.clone()));
        for sql in [
            "UPDATE merge_queue_consumptions SET new_commit='changed'",
            "DELETE FROM merge_queue_consumptions",
            "INSERT OR REPLACE INTO merge_queue_consumptions SELECT * FROM merge_queue_consumptions",
            "UPDATE merge_queue_items SET state='queued',rejection_reason=NULL WHERE request_id='request'",
        ] {
            assert!(store.conn.execute_batch(sql).is_err(), "{sql}");
        }
        let consumed: i64 = store
            .conn
            .query_row("SELECT COUNT(*) FROM merge_queue_consumptions", [], |r| {
                r.get(0)
            })
            .unwrap();
        assert_eq!(consumed, 1);
        let row = store.merge_queue_item("c", "request").unwrap().unwrap();
        assert_eq!(row.state, "rejected");
        assert_eq!(row.rejection_reason.as_deref(), Some("consumed"));
        assert_eq!(row.version, 3);
        assert!(store.pending_merge_recovery("c").unwrap().is_empty());
        assert!(matches!(
            store
                .enqueue_registered_merge(
                    &f.command(),
                    &f.item_combo("held", &merged, &merged),
                    std::slice::from_ref(&claim),
                    &observed
                )
                .unwrap(),
            BoundMergeOutcome::Queue(MergeEnqueueOutcome::Conflict { .. })
        ));
        assert_eq!(
            store
                .enqueue_registered_merge(
                    &f.command(),
                    &f.item_combo("next", &merged, &merged),
                    &[],
                    &observed
                )
                .unwrap(),
            queued()
        );
        assert_eq!(
            store
                .claim_registered_merge(&f.command(), "next", 1, &merged, &observed)
                .unwrap(),
            BoundMergeOutcome::Claimed
        );
        let next = store.merge_queue_item("c", "next").unwrap().unwrap();
        assert_eq!(next.state, "verifying");
        let records: i64 = store
            .conn
            .query_row("SELECT COUNT(*) FROM verification_records", [], |r| {
                r.get(0)
            })
            .unwrap();
        let artifacts: i64 = store
            .conn
            .query_row("SELECT COUNT(*) FROM acceptances", [], |r| r.get(0))
            .unwrap();
        assert_eq!(records, 0);
        assert_eq!(artifacts, 0);
        let bad = RepositoryCommand {
            correlation_id: "token=bad-audit",
            ..f.command()
        };
        assert!(
            store
                .consume_claimed_merge(&bad, "request", 2, &merged, &observed)
                .is_err()
        );
        let consumed: i64 = store
            .conn
            .query_row("SELECT COUNT(*) FROM merge_queue_consumptions", [], |r| {
                r.get(0)
            })
            .unwrap();
        assert_eq!(consumed, 1);
        std::fs::rename(f.repo.join(".git"), f.repo.join("old-git")).unwrap();
        git(&f.repo, &["init", "-q"]);
        assert_eq!(
            store
                .consume_claimed_merge(&f.command(), "request", 2, &merged, &f.observe())
                .unwrap(),
            blocked(MergeBindingBlock::IdentityMismatch)
        );
    }

    #[test]
    fn rebuild_refuses_when_unmoved_conflicting_or_same_request() {
        let f = Fixture::new();
        let mut store = f.store();
        let observed = f.observe();
        let claim = SharedClaim::new(SharedKind::ApiSchema, "api/v1", "attempt");
        assert_eq!(
            store
                .enqueue_registered_merge(
                    &f.command(),
                    &f.item("stale"),
                    std::slice::from_ref(&claim),
                    &observed
                )
                .unwrap(),
            queued()
        );
        assert_eq!(
            store
                .rebuild_stale_merge(
                    &f.command(),
                    RebuildMergeInput {
                        request: "stale",
                        expected_version: 1,
                        new_request: "stale",
                    },
                    &observed
                )
                .unwrap(),
            blocked(MergeBindingBlock::InvalidInput)
        );
        assert_eq!(
            store
                .rebuild_stale_merge(
                    &f.command(),
                    RebuildMergeInput {
                        request: "stale",
                        expected_version: 1,
                        new_request: "next",
                    },
                    &observed
                )
                .unwrap(),
            blocked(MergeBindingBlock::NotStale)
        );
        let row = store.merge_queue_item("c", "stale").unwrap().unwrap();
        assert_eq!(row.state, "queued");
        assert_eq!(row.version, 1);
        assert_eq!(
            store
                .claim_registered_merge(&f.command(), "stale", 1, &f.head, &observed)
                .unwrap(),
            BoundMergeOutcome::Claimed
        );
        assert_eq!(
            store
                .rebuild_stale_merge(
                    &f.command(),
                    RebuildMergeInput {
                        request: "stale",
                        expected_version: 2,
                        new_request: "from-verifying",
                    },
                    &observed
                )
                .unwrap(),
            blocked(MergeBindingBlock::NotStale)
        );
        let row = store.merge_queue_item("c", "stale").unwrap().unwrap();
        assert_eq!(row.state, "verifying");
        assert_eq!(row.version, 2);
        git(&f.repo, &["checkout", "-q", "-b", "conflict"]);
        std::fs::write(f.repo.join("conflict.txt"), "candidate\n").unwrap();
        git(&f.repo, &["add", "conflict.txt"]);
        let candidate = f.commit("conflict-candidate");
        git(&f.repo, &["checkout", "-q", "main"]);
        assert_eq!(
            store
                .enqueue_registered_merge(
                    &f.command(),
                    &f.item_combo("conflicted", &candidate, &f.head),
                    &[],
                    &observed
                )
                .unwrap(),
            queued()
        );
        std::fs::write(f.repo.join("conflict.txt"), "target\n").unwrap();
        git(&f.repo, &["add", "conflict.txt"]);
        let _moved = f.commit("conflict-target");
        assert_eq!(
            store
                .rebuild_stale_merge(
                    &f.command(),
                    RebuildMergeInput {
                        request: "conflicted",
                        expected_version: 1,
                        new_request: "conflict-next",
                    },
                    &f.observe()
                )
                .unwrap(),
            blocked(MergeBindingBlock::TreeConflict)
        );
        let row = store.merge_queue_item("c", "conflicted").unwrap().unwrap();
        assert_eq!(row.state, "queued");
        assert_eq!(row.version, 1);
        let rebuilt: i64 = store
            .conn
            .query_row("SELECT COUNT(*) FROM merge_queue_rebuilds", [], |r| {
                r.get(0)
            })
            .unwrap();
        assert_eq!(rebuilt, 0);
        assert!(
            store
                .merge_queue_item("c", "conflict-next")
                .unwrap()
                .is_none()
        );
        let records: i64 = store
            .conn
            .query_row("SELECT COUNT(*) FROM verification_records", [], |r| {
                r.get(0)
            })
            .unwrap();
        let artifacts: i64 = store
            .conn
            .query_row("SELECT COUNT(*) FROM acceptances", [], |r| r.get(0))
            .unwrap();
        assert_eq!(records, 0);
        assert_eq!(artifacts, 0);
    }

    #[test]
    fn rebuild_persists_once_releases_occupancy_and_enqueues_successor() {
        let f = Fixture::new();
        let mut store = f.store();
        let claim = SharedClaim::new(SharedKind::ApiSchema, "api/v1", "attempt");
        let (target, candidate) = {
            let (target, candidate, _) = f.two_parent_content_merge_kept_target();
            let observed = f.observe();
            assert_eq!(
                store
                    .enqueue_registered_merge(
                        &f.command(),
                        &f.item_combo("stale", &candidate, &target),
                        std::slice::from_ref(&claim),
                        &observed
                    )
                    .unwrap(),
                queued()
            );
            (target, candidate)
        };
        std::fs::write(f.repo.join("moved.txt"), "moved\n").unwrap();
        git(&f.repo, &["add", "moved.txt"]);
        let new_base = f.commit("moved-target");
        let observed = f.observe();
        let input = RebuildMergeInput {
            request: "stale",
            expected_version: 1,
            new_request: "rebuilt",
        };
        let first = store
            .rebuild_stale_merge(&f.command(), input, &observed)
            .unwrap();
        let BoundMergeOutcome::Rebuilt {
            merge_commit,
            new_request,
        } = first
        else {
            panic!("{first:?}");
        };
        assert_eq!(new_request, "rebuilt");
        assert_eq!(
            store
                .rebuild_stale_merge(&f.command(), input, &observed)
                .unwrap(),
            BoundMergeOutcome::Rebuilt {
                merge_commit: merge_commit.clone(),
                new_request: "rebuilt".into(),
            }
        );
        assert_eq!(
            store
                .rebuild_stale_merge(
                    &f.command(),
                    RebuildMergeInput {
                        request: "stale",
                        expected_version: 1,
                        new_request: "other",
                    },
                    &observed
                )
                .unwrap(),
            blocked(MergeBindingBlock::RebuildConflict)
        );
        let stored: (String, String, String, String) = store
            .conn
            .query_row(
                "SELECT prior_base,new_base,candidate_head,merge_commit FROM merge_queue_rebuilds WHERE source_request='stale'",
                [],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)),
            )
            .unwrap();
        assert_eq!(
            stored,
            (
                target.clone(),
                new_base.clone(),
                candidate.clone(),
                merge_commit.clone()
            )
        );
        for sql in [
            "UPDATE merge_queue_rebuilds SET new_request='changed'",
            "DELETE FROM merge_queue_rebuilds",
            "INSERT OR REPLACE INTO merge_queue_rebuilds SELECT * FROM merge_queue_rebuilds",
            "UPDATE merge_queue_items SET state='queued',rejection_reason=NULL WHERE request_id='stale'",
        ] {
            assert!(store.conn.execute_batch(sql).is_err(), "{sql}");
        }
        let rebuilt: i64 = store
            .conn
            .query_row("SELECT COUNT(*) FROM merge_queue_rebuilds", [], |r| {
                r.get(0)
            })
            .unwrap();
        assert_eq!(rebuilt, 1);
        let old = store.merge_queue_item("c", "stale").unwrap().unwrap();
        assert_eq!(old.state, "rejected");
        assert_eq!(old.rejection_reason.as_deref(), Some("rebuilt"));
        assert_eq!(old.version, 2);
        let successor = store.merge_queue_item("c", "rebuilt").unwrap().unwrap();
        assert_eq!(successor.state, "queued");
        assert_eq!(successor.version, 1);
        assert_eq!(successor.input.candidate_head, candidate);
        assert_eq!(successor.input.base_target, new_base);
        assert_eq!(
            git_stdout(&f.repo, &["rev-parse", "refs/heads/main"]),
            new_base
        );
        let parents = git_stdout(
            &f.repo,
            &["rev-list", "--parents", "-n", "1", &merge_commit],
        );
        assert_eq!(parents, format!("{merge_commit} {new_base} {candidate}"));
        assert!(store.pending_merge_recovery("c").unwrap().is_empty());
        assert!(matches!(
            store
                .enqueue_registered_merge(
                    &f.command(),
                    &f.item_combo("held", &candidate, &new_base),
                    std::slice::from_ref(&claim),
                    &observed
                )
                .unwrap(),
            BoundMergeOutcome::Queue(MergeEnqueueOutcome::Conflict { .. })
        ));
        assert_eq!(
            store
                .enqueue_registered_merge(
                    &f.command(),
                    &f.item_combo("next", &candidate, &new_base),
                    &[],
                    &observed
                )
                .unwrap(),
            queued()
        );
        assert_eq!(
            store
                .claim_registered_merge(&f.command(), "rebuilt", 1, &new_base, &observed)
                .unwrap(),
            BoundMergeOutcome::Claimed
        );
        let claimed = store.merge_queue_item("c", "rebuilt").unwrap().unwrap();
        assert_eq!(claimed.state, "verifying");
        let records: i64 = store
            .conn
            .query_row("SELECT COUNT(*) FROM verification_records", [], |r| {
                r.get(0)
            })
            .unwrap();
        let artifacts: i64 = store
            .conn
            .query_row("SELECT COUNT(*) FROM acceptances", [], |r| r.get(0))
            .unwrap();
        assert_eq!(records, 0);
        assert_eq!(artifacts, 0);
        let bad = RepositoryCommand {
            correlation_id: "token=bad-audit",
            ..f.command()
        };
        assert!(store.rebuild_stale_merge(&bad, input, &observed).is_err());
        let rebuilt: i64 = store
            .conn
            .query_row("SELECT COUNT(*) FROM merge_queue_rebuilds", [], |r| {
                r.get(0)
            })
            .unwrap();
        assert_eq!(rebuilt, 1);
        std::fs::rename(f.repo.join(".git"), f.repo.join("old-git")).unwrap();
        git(&f.repo, &["init", "-q"]);
        assert_eq!(
            store
                .rebuild_stale_merge(&f.command(), input, &f.observe())
                .unwrap(),
            blocked(MergeBindingBlock::IdentityMismatch)
        );
    }

    fn enqueue_unbound(
        store: &mut SqliteStore,
        item: &MergeQueueInput,
        claims: &[crate::workspace_safety::SharedClaim],
    ) {
        let mut tx = store.transaction().unwrap();
        assert_eq!(
            tx.enqueue_merge_item(item, claims).unwrap(),
            MergeEnqueueOutcome::Queued
        );
        tx.commit().unwrap();
    }

    #[test]
    fn retire_unbound_refuses_bound_dispatch_and_already_rejected() {
        let f = Fixture::new();
        let mut store = f.store();
        let observed = f.observe();
        let bound = f.item("bound");
        assert_eq!(
            store
                .enqueue_registered_merge(&f.command(), &bound, &[], &observed)
                .unwrap(),
            queued()
        );
        assert_eq!(
            store
                .retire_unbound_merge(&f.command(), "bound", 1, "legacy occupancy")
                .unwrap(),
            blocked(MergeBindingBlock::HasBinding)
        );
        let worker = actor("worker");
        let worker_cmd = RepositoryCommand {
            actor: &worker,
            ..f.command()
        };
        enqueue_unbound(&mut store, &f.item("legacy"), &[]);
        assert_eq!(
            store
                .retire_unbound_merge(&worker_cmd, "legacy", 1, "legacy occupancy")
                .unwrap(),
            blocked(MergeBindingBlock::Denied)
        );
        assert_queued(&store, "legacy");
        assert_eq!(
            store
                .retire_unbound_merge(&f.command(), "legacy", 1, " ")
                .unwrap(),
            blocked(MergeBindingBlock::InvalidInput)
        );
        let mut tx = store.transaction().unwrap();
        assert!(
            tx.reject_queued_merge_item("c", "legacy", 1, "storage reject")
                .unwrap()
        );
        tx.commit().unwrap();
        assert_eq!(
            store
                .retire_unbound_merge(&f.command(), "legacy", 1, "legacy occupancy")
                .unwrap(),
            blocked(MergeBindingBlock::AlreadyRejected)
        );
        let withdrawals: i64 = store
            .conn
            .query_row(
                "SELECT COUNT(*) FROM merge_queue_legacy_withdrawals",
                [],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(withdrawals, 0);
        let bound_row = store.merge_queue_item("c", "bound").unwrap().unwrap();
        assert_eq!(bound_row.state, "queued");
        assert_eq!(bound_row.version, 1);
    }

    #[test]
    fn retire_unbound_releases_fifo_and_claims_once() {
        let f = Fixture::new();
        let mut store = f.store();
        let observed = f.observe();
        let claim = crate::workspace_safety::SharedClaim::new(
            SharedKind::ApiSchema,
            "api/v1",
            "attempt-legacy",
        );
        enqueue_unbound(&mut store, &f.item("legacy"), std::slice::from_ref(&claim));
        assert_eq!(
            store
                .enqueue_registered_merge(
                    &f.command(),
                    &f.item("bound"),
                    std::slice::from_ref(&claim),
                    &observed
                )
                .unwrap(),
            BoundMergeOutcome::Queue(MergeEnqueueOutcome::Conflict {
                kind: "api-schema".into(),
                value: "api/v1".into(),
                holder_request: "legacy".into()
            })
        );
        let later = f.item("later");
        assert_eq!(
            store
                .enqueue_registered_merge(&f.command(), &later, &[], &observed)
                .unwrap(),
            queued()
        );
        assert_eq!(
            store
                .claim_registered_merge(&f.command(), "later", 1, &f.head, &observed)
                .unwrap(),
            blocked(MergeBindingBlock::StateConflict)
        );
        assert_eq!(
            store
                .retire_unbound_merge(&f.command(), "legacy", 1, "legacy occupancy")
                .unwrap(),
            BoundMergeOutcome::Retired
        );
        assert_eq!(
            store
                .retire_unbound_merge(&f.command(), "legacy", 1, "legacy occupancy")
                .unwrap(),
            BoundMergeOutcome::Retired
        );
        assert_eq!(
            store
                .retire_unbound_merge(&f.command(), "legacy", 1, "other reason")
                .unwrap(),
            blocked(MergeBindingBlock::WithdrawalConflict)
        );
        let stored: (String, String, String) = store
            .conn
            .query_row(
                "SELECT prior_state,reason,repository_id FROM merge_queue_legacy_withdrawals WHERE request_id='legacy'",
                [],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
            )
            .unwrap();
        assert_eq!(
            stored,
            ("queued".into(), "legacy occupancy".into(), "repo".into())
        );
        for sql in [
            "UPDATE merge_queue_legacy_withdrawals SET reason='changed'",
            "DELETE FROM merge_queue_legacy_withdrawals",
            "INSERT OR REPLACE INTO merge_queue_legacy_withdrawals SELECT * FROM merge_queue_legacy_withdrawals",
        ] {
            assert!(store.conn.execute_batch(sql).is_err(), "{sql}");
        }
        let withdrawals: i64 = store
            .conn
            .query_row(
                "SELECT COUNT(*) FROM merge_queue_legacy_withdrawals",
                [],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(withdrawals, 1);
        let retired = store.merge_queue_item("c", "legacy").unwrap().unwrap();
        assert_eq!(retired.state, "rejected");
        assert_eq!(retired.version, 2);
        assert_eq!(
            retired.rejection_reason.as_deref(),
            Some("legacy occupancy")
        );
        assert_eq!(
            store
                .enqueue_registered_merge(
                    &f.command(),
                    &f.item("bound"),
                    std::slice::from_ref(&claim),
                    &observed
                )
                .unwrap(),
            queued()
        );
        assert_eq!(
            store
                .claim_registered_merge(&f.command(), "later", 1, &f.head, &observed)
                .unwrap(),
            BoundMergeOutcome::Claimed
        );
        let mut held = f.item("held");
        held.target_ref = "refs/heads/other".into();
        enqueue_unbound(&mut store, &held, &[]);
        let mut tx = store.transaction().unwrap();
        assert!(tx.claim_merge_item("c", "held", 1, &f.head).unwrap());
        tx.commit().unwrap();
        assert_eq!(
            store
                .retire_unbound_merge(&f.command(), "held", 2, "stale verifying")
                .unwrap(),
            BoundMergeOutcome::Retired
        );
        let held = store.merge_queue_item("c", "held").unwrap().unwrap();
        assert_eq!(held.state, "rejected");
        assert_eq!(held.version, 3);
        let records: i64 = store
            .conn
            .query_row("SELECT COUNT(*) FROM verification_records", [], |r| {
                r.get(0)
            })
            .unwrap();
        let artifacts: i64 = store
            .conn
            .query_row("SELECT COUNT(*) FROM acceptances", [], |r| r.get(0))
            .unwrap();
        assert_eq!(records, 0);
        assert_eq!(artifacts, 0);
        let bad = RepositoryCommand {
            correlation_id: "token=bad-audit",
            ..f.command()
        };
        enqueue_unbound(&mut store, &f.item("audit"), &[]);
        assert!(
            store
                .retire_unbound_merge(&bad, "audit", 1, "legacy occupancy")
                .is_err()
        );
        assert_queued(&store, "audit");
        store
            .conn
            .execute_batch("INSERT INTO grants(principal_id,company_id,project_id,permission,revision,active) VALUES('owner','c','other','ManageScope',2,1);")
            .unwrap();
        let other = Scope {
            company_id: DomainId::new("c"),
            project_id: Some(DomainId::new("other")),
            issue_id: None,
        };
        let other_cmd = RepositoryCommand {
            scope: &other,
            ..f.command()
        };
        assert_eq!(
            store
                .retire_unbound_merge(&other_cmd, "audit", 1, "legacy occupancy")
                .unwrap(),
            blocked(MergeBindingBlock::ScopeMismatch)
        );
        assert_queued(&store, "audit");
    }

    fn plan_item(package: &str, claims: Vec<SharedClaim>) -> PlanItem {
        PlanItem {
            package_id: package.into(),
            requirements: vec!["req".into()],
            assignee: "worker".into(),
            claims,
        }
    }

    fn plan_revision(id: &str, digest: &str, items: Vec<PlanItem>) -> PlanRevision {
        PlanRevision {
            revision_id: id.into(),
            inputs_digest: digest.into(),
            items,
            accepted_by: "ignored".into(),
            accepted_at_ms: 99,
        }
    }

    fn seed_candidate(
        store: &SqliteStore,
        revision: &str,
        package: &str,
        commit: &str,
        locator: &str,
    ) {
        seed_candidate_as(store, revision, package, commit, locator, "owner");
    }
    fn seed_candidate_as(
        store: &SqliteStore,
        revision: &str,
        package: &str,
        commit: &str,
        locator: &str,
        produced_by: &str,
    ) {
        let digest = crate::domain::artifact::sha256_hex(commit.as_bytes());
        let artifact = format!("art-{revision}");
        store
            .conn
            .execute(
                "INSERT INTO artifacts(uid,company_id,project_id,kind,title,owner_id,created_at_ms) VALUES(?1,'c','p','source_code','t',?2,0)",
                params![artifact, produced_by],
            )
            .unwrap();
        store
            .conn
            .execute(
                "INSERT INTO artifact_revisions(revision_id,company_id,artifact_id,storage_kind,storage_ref,digest,size_bytes,mime,produced_by,created_at_ms) VALUES(?1,'c',?2,'external',?3,?4,1,'x',?5,0)",
                params![revision, artifact, locator, digest, produced_by],
            )
            .unwrap();
        store
            .conn
            .execute(
                "INSERT INTO delivery_candidate_bindings(revision_id,company_id,project_id,artifact_id,work_package_revision,input_baseline,verification_rules,target_environment) VALUES(?1,'c','p',?2,?3,'input','rules','env')",
                params![revision, artifact, package],
            )
            .unwrap();
    }

    #[test]
    fn planned_enqueue_refuses_without_plan_candidate_or_matching_commit() {
        let f = Fixture::new();
        let mut store = f.store();
        let observed = f.observe();
        let worker = actor("worker");
        let worker_cmd = RepositoryCommand {
            actor: &worker,
            ..f.command()
        };
        store
            .conn
            .execute_batch("INSERT INTO project_members(company_id,project_id,principal_id,kind,revision,active,updated_at_ms) VALUES('c','p','manager','user',1,1,0); INSERT INTO grants(principal_id,company_id,project_id,permission,revision,active) VALUES('manager','c','p','ManageScope',1,1);")
            .unwrap();
        let manager = actor("manager");
        let manager_cmd = RepositoryCommand {
            actor: &manager,
            ..f.command()
        };
        let plan = plan_revision("plan-1", "sha256:plan", vec![plan_item("wp-1", vec![])]);
        assert_eq!(
            store.record_plan_revision(&worker_cmd, &plan).unwrap(),
            blocked(MergeBindingBlock::Denied)
        );
        assert_eq!(
            store
                .enqueue_planned_merge(
                    &manager_cmd,
                    f.planned("planned", "plan-1", "wp-1", "rev-1"),
                    &observed
                )
                .unwrap(),
            blocked(MergeBindingBlock::Denied)
        );
        assert_eq!(
            store
                .enqueue_planned_merge(
                    &f.command(),
                    f.planned("planned", "plan-1", "wp-1", "rev-1"),
                    &observed
                )
                .unwrap(),
            blocked(MergeBindingBlock::NeedPlan)
        );
        assert_eq!(
            store.record_plan_revision(&f.command(), &plan).unwrap(),
            BoundMergeOutcome::PlanRecorded
        );
        assert_eq!(
            store
                .enqueue_planned_merge(
                    &f.command(),
                    f.planned("planned", "plan-1", "wp-missing", "rev-1"),
                    &observed
                )
                .unwrap(),
            blocked(MergeBindingBlock::PackageMismatch)
        );
        assert_eq!(
            store
                .enqueue_planned_merge(
                    &f.command(),
                    f.planned("planned", "plan-1", "wp-1", "rev-missing"),
                    &observed
                )
                .unwrap(),
            blocked(MergeBindingBlock::NeedCandidate)
        );
        seed_candidate(
            &store,
            "rev-bad",
            "wp-1",
            &f.head,
            "git:whatever#not-a-commit-object",
        );
        assert_eq!(
            store
                .enqueue_planned_merge(
                    &f.command(),
                    f.planned("planned", "plan-1", "wp-1", "rev-bad"),
                    &observed
                )
                .unwrap(),
            blocked(MergeBindingBlock::CandidateMismatch)
        );
        seed_candidate(
            &store,
            "rev-other",
            "wp-other",
            &f.head,
            &format!("git:whatever#{}", f.head),
        );
        assert_eq!(
            store
                .enqueue_planned_merge(
                    &f.command(),
                    f.planned("planned", "plan-1", "wp-1", "rev-other"),
                    &observed
                )
                .unwrap(),
            blocked(MergeBindingBlock::PackageMismatch)
        );
        let missing = "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";
        seed_candidate(
            &store,
            "rev-missing-obj",
            "wp-1",
            missing,
            &format!("git:whatever#{missing}"),
        );
        assert_eq!(
            store
                .enqueue_planned_merge(
                    &f.command(),
                    f.planned("planned", "plan-1", "wp-1", "rev-missing-obj"),
                    &observed
                )
                .unwrap(),
            blocked(MergeBindingBlock::ObjectMissing)
        );
        assert_eq!(
            store
                .enqueue_registered_merge(&f.command(), &f.item("legacy"), &[], &observed)
                .unwrap(),
            queued()
        );
        seed_candidate(
            &store,
            "rev-1",
            "wp-1",
            &f.head,
            &format!("git:whatever#{}", f.head),
        );
        assert_eq!(
            store
                .enqueue_planned_merge(
                    &f.command(),
                    f.planned("legacy", "plan-1", "wp-1", "rev-1"),
                    &observed
                )
                .unwrap(),
            blocked(MergeBindingBlock::UnplannedRequest)
        );
        let sources: i64 = store
            .conn
            .query_row("SELECT COUNT(*) FROM merge_queue_plan_sources", [], |r| {
                r.get(0)
            })
            .unwrap();
        assert_eq!(sources, 0);
        assert_eq!(store.merge_queue_item("c", "planned").unwrap(), None);
    }

    #[test]
    fn planned_enqueue_uses_plan_claims_and_candidate_commit_once() {
        let f = Fixture::new();
        let mut store = f.store();
        let observed = f.observe();
        let claim = SharedClaim::new(SharedKind::ApiSchema, "api/v1", "attempt-plan");
        let plan = plan_revision(
            "plan-1",
            "sha256:plan",
            vec![
                plan_item("wp-1", std::slice::from_ref(&claim).to_vec()),
                plan_item("wp-2", vec![]),
            ],
        );
        assert_eq!(
            store.record_plan_revision(&f.command(), &plan).unwrap(),
            BoundMergeOutcome::PlanRecorded
        );
        assert_eq!(
            store.record_plan_revision(&f.command(), &plan).unwrap(),
            BoundMergeOutcome::PlanRecorded
        );
        let conflict = plan_revision(
            "plan-1",
            "sha256:other",
            vec![plan_item("wp-1", std::slice::from_ref(&claim).to_vec())],
        );
        assert_eq!(
            store.record_plan_revision(&f.command(), &conflict).unwrap(),
            blocked(MergeBindingBlock::PlanConflict)
        );
        let accepted_by: String = store
            .conn
            .query_row(
                "SELECT accepted_by FROM plan_revisions WHERE revision_id='plan-1'",
                [],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(accepted_by, "owner");
        seed_candidate(
            &store,
            "rev-1",
            "wp-1",
            &f.head,
            &format!("git:whatever#{}", f.head),
        );
        seed_candidate(
            &store,
            "rev-2",
            "wp-2",
            &f.head,
            &format!("git:other#{}", f.head),
        );
        assert_eq!(
            store
                .enqueue_planned_merge(
                    &f.command(),
                    f.planned("planned", "plan-1", "wp-1", "rev-1"),
                    &observed
                )
                .unwrap(),
            queued()
        );
        assert_eq!(
            store
                .enqueue_planned_merge(
                    &f.command(),
                    f.planned("planned", "plan-1", "wp-1", "rev-1"),
                    &observed
                )
                .unwrap(),
            BoundMergeOutcome::Queue(MergeEnqueueOutcome::Replay {
                state: "queued".into(),
                version: 1
            })
        );
        assert_eq!(
            store
                .enqueue_planned_merge(
                    &f.command(),
                    f.planned("planned", "plan-1", "wp-2", "rev-2"),
                    &observed
                )
                .unwrap(),
            blocked(MergeBindingBlock::PlanSourceConflict)
        );
        let row = store.merge_queue_item("c", "planned").unwrap().unwrap();
        assert_eq!(row.input.candidate_head, f.head);
        assert_eq!(row.state, "queued");
        assert_eq!(row.version, 1);
        let stored_claim: (String, String, String) = store
            .conn
            .query_row(
                "SELECT kind,value,attempt FROM merge_queue_claims WHERE request_id='planned'",
                [],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
            )
            .unwrap();
        assert_eq!(
            stored_claim,
            ("api-schema".into(), "api/v1".into(), "attempt-plan".into())
        );
        let source: (String, String, String, String) = store
            .conn
            .query_row(
                "SELECT plan_revision_id,package_id,candidate_revision,candidate_commit FROM merge_queue_plan_sources WHERE request_id='planned'",
                [],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)),
            )
            .unwrap();
        assert_eq!(
            source,
            (
                "plan-1".into(),
                "wp-1".into(),
                "rev-1".into(),
                f.head.clone()
            )
        );
        for sql in [
            "UPDATE plan_revisions SET inputs_digest='changed'",
            "DELETE FROM plan_revisions",
            "INSERT OR REPLACE INTO plan_revisions SELECT * FROM plan_revisions",
            "UPDATE plan_revision_items SET assignee='other'",
            "DELETE FROM plan_revision_items",
            "UPDATE plan_revision_claims SET note='changed'",
            "DELETE FROM plan_revision_claims",
            "UPDATE merge_queue_plan_sources SET package_id='wp-2'",
            "DELETE FROM merge_queue_plan_sources",
            "INSERT OR REPLACE INTO merge_queue_plan_sources SELECT * FROM merge_queue_plan_sources",
        ] {
            assert!(store.conn.execute_batch(sql).is_err(), "{sql}");
        }
        assert_eq!(
            store
                .enqueue_registered_merge(
                    &f.command(),
                    &f.item("caller"),
                    std::slice::from_ref(&claim),
                    &observed
                )
                .unwrap(),
            BoundMergeOutcome::Queue(MergeEnqueueOutcome::Conflict {
                kind: "api-schema".into(),
                value: "api/v1".into(),
                holder_request: "planned".into()
            })
        );
        assert_eq!(
            store
                .enqueue_registered_merge(&f.command(), &f.item("caller"), &[], &observed)
                .unwrap(),
            queued()
        );
        let sources: i64 = store
            .conn
            .query_row("SELECT COUNT(*) FROM merge_queue_plan_sources", [], |r| {
                r.get(0)
            })
            .unwrap();
        assert_eq!(sources, 1);
        let records: i64 = store
            .conn
            .query_row("SELECT COUNT(*) FROM verification_records", [], |r| {
                r.get(0)
            })
            .unwrap();
        let artifacts: i64 = store
            .conn
            .query_row("SELECT COUNT(*) FROM acceptances", [], |r| r.get(0))
            .unwrap();
        assert_eq!(records, 0);
        assert_eq!(artifacts, 0);
        let bad = RepositoryCommand {
            correlation_id: "token=bad-audit",
            ..f.command()
        };
        assert!(store.record_plan_revision(&bad, &plan).is_err());
        let plans: i64 = store
            .conn
            .query_row("SELECT COUNT(*) FROM plan_revisions", [], |r| r.get(0))
            .unwrap();
        assert_eq!(plans, 1);
    }

    fn cas(f: &Fixture) -> crate::cas::CasStore {
        crate::cas::CasStore::open(f.root.join("cas")).unwrap()
    }
    fn record_input<'a>(
        merge: &'a str,
        checks: &'a [VerificationCheckSpec],
    ) -> RecordMergeVerificationInput<'a> {
        RecordMergeVerificationInput {
            request: "request",
            expected_version: 2,
            merge_commit: merge,
            checks,
            timeout_ms: 10_000,
        }
    }

    #[test]
    fn record_verification_refuses_unplanned_or_before_host_check() {
        let f = Fixture::new();
        let mut store = f.store();
        let cas = cas(&f);
        let (target, candidate, merged) = f.two_parent_content_merge();
        let observed = f.observe();
        let checks = host_content_checks();
        assert_eq!(
            store
                .record_claimed_merge_verification(
                    &f.command(),
                    record_input(&merged, &checks),
                    &cas,
                    &observed
                )
                .unwrap(),
            blocked(MergeBindingBlock::NotFound)
        );
        assert_eq!(
            store
                .enqueue_registered_merge(
                    &f.command(),
                    &f.item_combo("request", &candidate, &target),
                    &[],
                    &observed
                )
                .unwrap(),
            queued()
        );
        assert_eq!(
            store
                .record_claimed_merge_verification(
                    &f.command(),
                    record_input(&merged, &checks),
                    &cas,
                    &observed
                )
                .unwrap(),
            blocked(MergeBindingBlock::NotVerifying)
        );
        assert_eq!(
            store
                .claim_registered_merge(&f.command(), "request", 1, &target, &observed)
                .unwrap(),
            BoundMergeOutcome::Claimed
        );
        assert_eq!(
            store
                .inspect_claimed_merge(&f.command(), "request", 2, &merged, &observed)
                .unwrap(),
            BoundMergeOutcome::Inspected
        );
        assert_eq!(
            store
                .check_claimed_merge_tree(&f.command(), "request", 2, &merged, &observed)
                .unwrap(),
            BoundMergeOutcome::TreeChecked
        );
        assert_eq!(
            store
                .record_claimed_merge_verification(
                    &f.command(),
                    record_input(&merged, &checks),
                    &cas,
                    &observed
                )
                .unwrap(),
            blocked(MergeBindingBlock::UnplannedRequest)
        );
        assert_eq!(
            store
                .verify_claimed_merge_host(
                    &f.command(),
                    "request",
                    2,
                    &merged,
                    &checks,
                    10_000,
                    &observed
                )
                .unwrap(),
            BoundMergeOutcome::HostChecked
        );
        assert_eq!(
            store
                .record_claimed_merge_verification(
                    &f.command(),
                    record_input(&merged, &checks),
                    &cas,
                    &observed
                )
                .unwrap(),
            blocked(MergeBindingBlock::UnplannedRequest)
        );
        let records: i64 = store
            .conn
            .query_row("SELECT COUNT(*) FROM verification_records", [], |r| {
                r.get(0)
            })
            .unwrap();
        let pointers: i64 = store
            .conn
            .query_row("SELECT COUNT(*) FROM merge_queue_verifications", [], |r| {
                r.get(0)
            })
            .unwrap();
        assert_eq!(records, 0);
        assert_eq!(pointers, 0);
    }

    #[test]
    fn record_verification_persists_merge_combination_once_without_accepting() {
        let f = Fixture::new();
        let mut store = f.store();
        let cas = cas(&f);
        let (target, candidate, merged) = f.two_parent_content_merge();
        let observed = f.observe();
        let checks = host_content_checks();
        let plan = plan_revision("plan-1", "sha256:plan", vec![plan_item("wp-1", vec![])]);
        assert_eq!(
            store.record_plan_revision(&f.command(), &plan).unwrap(),
            BoundMergeOutcome::PlanRecorded
        );
        seed_candidate_as(
            &store,
            "rev-1",
            "wp-1",
            &candidate,
            &format!("git:whatever#{candidate}"),
            "implementer",
        );
        let planned = PlannedMergeInput {
            request: "request",
            target_ref: "refs/heads/main",
            base_target: &target,
            plan_revision_id: "plan-1",
            package_id: "wp-1",
            candidate_revision: "rev-1",
        };
        assert_eq!(
            store
                .enqueue_planned_merge(&f.command(), planned, &observed)
                .unwrap(),
            queued()
        );
        assert_eq!(
            store
                .claim_registered_merge(&f.command(), "request", 1, &target, &observed)
                .unwrap(),
            BoundMergeOutcome::Claimed
        );
        assert_eq!(
            store
                .inspect_claimed_merge(&f.command(), "request", 2, &merged, &observed)
                .unwrap(),
            BoundMergeOutcome::Inspected
        );
        assert_eq!(
            store
                .check_claimed_merge_tree(&f.command(), "request", 2, &merged, &observed)
                .unwrap(),
            BoundMergeOutcome::TreeChecked
        );
        assert_eq!(
            store
                .record_claimed_merge_verification(
                    &f.command(),
                    record_input(&merged, &checks),
                    &cas,
                    &observed
                )
                .unwrap(),
            blocked(MergeBindingBlock::NeedHostCheck)
        );
        assert_eq!(
            store
                .verify_claimed_merge_host(
                    &f.command(),
                    "request",
                    2,
                    &merged,
                    &checks,
                    10_000,
                    &observed
                )
                .unwrap(),
            BoundMergeOutcome::HostChecked
        );
        assert_eq!(
            store
                .record_claimed_merge_verification(
                    &f.command(),
                    record_input(&merged, &checks),
                    &cas,
                    &observed
                )
                .unwrap(),
            BoundMergeOutcome::RecordedVerification { verified: true }
        );
        assert_eq!(
            store
                .record_claimed_merge_verification(
                    &f.command(),
                    record_input(&merged, &checks),
                    &cas,
                    &observed
                )
                .unwrap(),
            BoundMergeOutcome::RecordedVerification { verified: true }
        );
        assert_eq!(
            store
                .record_claimed_merge_verification(
                    &f.command(),
                    record_input(&merged, &host_missing_check()),
                    &cas,
                    &observed
                )
                .unwrap(),
            blocked(MergeBindingBlock::HostCheckConflict)
        );
        let pointers: i64 = store
            .conn
            .query_row("SELECT COUNT(*) FROM merge_queue_verifications", [], |r| {
                r.get(0)
            })
            .unwrap();
        assert_eq!(pointers, 1);
        let state: String = store
            .conn
            .query_row(
                "SELECT v.state FROM verification_records v JOIN merge_queue_verifications m ON m.record_id=v.record_id",
                [],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(state, "verified");
        let combination: Option<String> = store
            .conn
            .query_row(
                "SELECT merge_combination FROM delivery_candidate_bindings WHERE revision_id=?",
                params![format!("git-{merged}")],
                |r| r.get(0),
            )
            .unwrap();
        assert!(
            combination
                .as_ref()
                .is_some_and(|value| value.starts_with("merge-"))
        );
        for sql in [
            "UPDATE merge_queue_verifications SET merge_commit='changed'",
            "DELETE FROM merge_queue_verifications",
            "INSERT OR REPLACE INTO merge_queue_verifications SELECT * FROM merge_queue_verifications",
        ] {
            assert!(store.conn.execute_batch(sql).is_err(), "{sql}");
        }
        let row = store.merge_queue_item("c", "request").unwrap().unwrap();
        assert_eq!(row.state, "verifying");
        assert_eq!(row.version, 2);
        let accepted: i64 = store
            .conn
            .query_row("SELECT COUNT(*) FROM acceptances", [], |r| r.get(0))
            .unwrap();
        assert_eq!(accepted, 0);
        let bad = RepositoryCommand {
            correlation_id: "token=bad-audit",
            ..f.command()
        };
        assert!(
            store
                .record_claimed_merge_verification(
                    &bad,
                    record_input(&merged, &checks),
                    &cas,
                    &observed
                )
                .is_err()
        );
        let pointers: i64 = store
            .conn
            .query_row("SELECT COUNT(*) FROM merge_queue_verifications", [], |r| {
                r.get(0)
            })
            .unwrap();
        assert_eq!(pointers, 1);
    }

    fn verified_planned(f: &Fixture, store: &mut SqliteStore, produced_by: &str) -> String {
        let cas = cas(f);
        let (target, candidate, merged) = f.two_parent_content_merge();
        let observed = f.observe();
        let checks = host_content_checks();
        let plan = plan_revision("plan-1", "sha256:plan", vec![plan_item("wp-1", vec![])]);
        assert_eq!(
            store.record_plan_revision(&f.command(), &plan).unwrap(),
            BoundMergeOutcome::PlanRecorded
        );
        seed_candidate_as(
            store,
            "rev-1",
            "wp-1",
            &candidate,
            &format!("git:whatever#{candidate}"),
            produced_by,
        );
        assert_eq!(
            store
                .enqueue_planned_merge(
                    &f.command(),
                    PlannedMergeInput {
                        request: "request",
                        target_ref: "refs/heads/main",
                        base_target: &target,
                        plan_revision_id: "plan-1",
                        package_id: "wp-1",
                        candidate_revision: "rev-1",
                    },
                    &observed
                )
                .unwrap(),
            queued()
        );
        assert_eq!(
            store
                .claim_registered_merge(&f.command(), "request", 1, &target, &observed)
                .unwrap(),
            BoundMergeOutcome::Claimed
        );
        assert_eq!(
            store
                .inspect_claimed_merge(&f.command(), "request", 2, &merged, &observed)
                .unwrap(),
            BoundMergeOutcome::Inspected
        );
        assert_eq!(
            store
                .check_claimed_merge_tree(&f.command(), "request", 2, &merged, &observed)
                .unwrap(),
            BoundMergeOutcome::TreeChecked
        );
        assert_eq!(
            store
                .verify_claimed_merge_host(
                    &f.command(),
                    "request",
                    2,
                    &merged,
                    &checks,
                    10_000,
                    &observed
                )
                .unwrap(),
            BoundMergeOutcome::HostChecked
        );
        let verified = produced_by != f.actor.id.as_str();
        assert_eq!(
            store
                .record_claimed_merge_verification(
                    &f.command(),
                    record_input(&merged, &checks),
                    &cas,
                    &observed
                )
                .unwrap(),
            BoundMergeOutcome::RecordedVerification { verified }
        );
        merged
    }

    fn verified_planned_kept_target(
        f: &Fixture,
        store: &mut SqliteStore,
        produced_by: &str,
    ) -> String {
        let cas = cas(f);
        let (target, candidate, merged) = f.two_parent_content_merge_kept_target();
        let observed = f.observe();
        let checks = host_content_checks();
        let plan = plan_revision("plan-1", "sha256:plan", vec![plan_item("wp-1", vec![])]);
        assert_eq!(
            store.record_plan_revision(&f.command(), &plan).unwrap(),
            BoundMergeOutcome::PlanRecorded
        );
        seed_candidate_as(
            store,
            "rev-1",
            "wp-1",
            &candidate,
            &format!("git:whatever#{candidate}"),
            produced_by,
        );
        assert_eq!(
            store
                .enqueue_planned_merge(
                    &f.command(),
                    PlannedMergeInput {
                        request: "request",
                        target_ref: "refs/heads/main",
                        base_target: &target,
                        plan_revision_id: "plan-1",
                        package_id: "wp-1",
                        candidate_revision: "rev-1",
                    },
                    &observed
                )
                .unwrap(),
            queued()
        );
        assert_eq!(
            store
                .claim_registered_merge(&f.command(), "request", 1, &target, &observed)
                .unwrap(),
            BoundMergeOutcome::Claimed
        );
        assert_eq!(
            store
                .inspect_claimed_merge(&f.command(), "request", 2, &merged, &observed)
                .unwrap(),
            BoundMergeOutcome::Inspected
        );
        assert_eq!(
            store
                .check_claimed_merge_tree(&f.command(), "request", 2, &merged, &observed)
                .unwrap(),
            BoundMergeOutcome::TreeChecked
        );
        assert_eq!(
            store
                .verify_claimed_merge_host(
                    &f.command(),
                    "request",
                    2,
                    &merged,
                    &checks,
                    10_000,
                    &observed
                )
                .unwrap(),
            BoundMergeOutcome::HostChecked
        );
        let verified = produced_by != f.actor.id.as_str();
        assert_eq!(
            store
                .record_claimed_merge_verification(
                    &f.command(),
                    record_input(&merged, &checks),
                    &cas,
                    &observed
                )
                .unwrap(),
            BoundMergeOutcome::RecordedVerification { verified }
        );
        merged
    }

    fn assert_no_artifact_acceptance(store: &SqliteStore) {
        let accepted: i64 = store
            .conn
            .query_row("SELECT COUNT(*) FROM acceptances", [], |r| r.get(0))
            .unwrap();
        let pointers: i64 = store
            .conn
            .query_row(
                "SELECT COUNT(*) FROM merge_queue_artifact_acceptances",
                [],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(accepted, 0);
        assert_eq!(pointers, 0);
    }

    fn grant_agent_accept(store: &SqliteStore) {
        store
            .conn
            .execute_batch("INSERT INTO project_members(company_id,project_id,principal_id,kind,revision,active,updated_at_ms) VALUES('c','p','bot','agent',1,1,0); INSERT INTO grants(principal_id,company_id,project_id,permission,revision,active) VALUES('bot','c','p','Accept',1,1),('bot','c','p','Dispatch',1,1);")
            .unwrap();
    }

    #[test]
    fn record_acceptance_refuses_without_verified_d5_or_accept_grant() {
        let f = Fixture::new();
        let mut store = f.store();
        let (target, candidate, merged) = f.two_parent_content_merge();
        let observed = f.observe();
        let checks = host_content_checks();
        assert_eq!(
            store
                .enqueue_registered_merge(
                    &f.command(),
                    &f.item_combo("request", &candidate, &target),
                    &[],
                    &observed
                )
                .unwrap(),
            queued()
        );
        assert_eq!(
            store
                .record_claimed_merge_acceptance(&f.command(), "request", 1, &merged, &observed)
                .unwrap(),
            blocked(MergeBindingBlock::Denied)
        );
        grant_accept(&store);
        assert_eq!(
            store
                .record_claimed_merge_acceptance(&f.command(), "request", 1, &merged, &observed)
                .unwrap(),
            blocked(MergeBindingBlock::NotVerifying)
        );
        assert_eq!(
            store
                .claim_registered_merge(&f.command(), "request", 1, &target, &observed)
                .unwrap(),
            BoundMergeOutcome::Claimed
        );
        assert_eq!(
            store
                .inspect_claimed_merge(&f.command(), "request", 2, &merged, &observed)
                .unwrap(),
            BoundMergeOutcome::Inspected
        );
        assert_eq!(
            store
                .check_claimed_merge_tree(&f.command(), "request", 2, &merged, &observed)
                .unwrap(),
            BoundMergeOutcome::TreeChecked
        );
        assert_eq!(
            store
                .verify_claimed_merge_host(
                    &f.command(),
                    "request",
                    2,
                    &merged,
                    &checks,
                    10_000,
                    &observed
                )
                .unwrap(),
            BoundMergeOutcome::HostChecked
        );
        assert_eq!(
            store
                .record_claimed_merge_acceptance(&f.command(), "request", 2, &merged, &observed)
                .unwrap(),
            blocked(MergeBindingBlock::NeedVerification)
        );
        assert_no_artifact_acceptance(&store);

        let f2 = Fixture::new();
        let mut store2 = f2.store();
        grant_accept(&store2);
        let self_verified = verified_planned(&f2, &mut store2, "owner");
        assert_eq!(
            store2
                .record_claimed_merge_acceptance(
                    &f2.command(),
                    "request",
                    2,
                    &self_verified,
                    &f2.observe()
                )
                .unwrap(),
            blocked(MergeBindingBlock::NeedVerified)
        );
        assert_no_artifact_acceptance(&store2);

        let f3 = Fixture::new();
        let mut store3 = f3.store();
        let verified = verified_planned(&f3, &mut store3, "implementer");
        assert_eq!(
            store3
                .record_claimed_merge_acceptance(
                    &f3.command(),
                    "request",
                    2,
                    &verified,
                    &f3.observe()
                )
                .unwrap(),
            blocked(MergeBindingBlock::Denied)
        );
        assert_no_artifact_acceptance(&store3);
    }

    #[test]
    fn record_acceptance_persists_once_without_queue_accept_or_ref_update() {
        let f = Fixture::new();
        let mut store = f.store();
        grant_accept(&store);
        let merged = verified_planned(&f, &mut store, "implementer");
        let observed = f.observe();
        let target = git_stdout(&f.repo, &["rev-parse", "HEAD^1"]);
        assert_eq!(
            store
                .record_claimed_merge_acceptance(&f.command(), "request", 2, &merged, &observed)
                .unwrap(),
            BoundMergeOutcome::RecordedAcceptance
        );
        assert_eq!(
            store
                .record_claimed_merge_acceptance(&f.command(), "request", 2, &merged, &observed)
                .unwrap(),
            BoundMergeOutcome::RecordedAcceptance
        );
        assert_eq!(
            store
                .record_claimed_merge_acceptance(&f.command(), "request", 2, &target, &observed)
                .unwrap(),
            blocked(MergeBindingBlock::ArtifactAcceptConflict)
        );
        assert_eq!(
            store
                .accept_claimed_merge(&f.command(), "request", 2, &merged, &observed)
                .unwrap(),
            blocked(MergeBindingBlock::NeedRefUpdate)
        );
        let accepted: i64 = store
            .conn
            .query_row("SELECT COUNT(*) FROM acceptances", [], |r| r.get(0))
            .unwrap();
        let pointers: i64 = store
            .conn
            .query_row(
                "SELECT COUNT(*) FROM merge_queue_artifact_acceptances",
                [],
                |r| r.get(0),
            )
            .unwrap();
        let queue_accept: i64 = store
            .conn
            .query_row("SELECT COUNT(*) FROM merge_queue_acceptances", [], |r| {
                r.get(0)
            })
            .unwrap();
        assert_eq!(accepted, 1);
        assert_eq!(pointers, 1);
        assert_eq!(queue_accept, 0);
        let pointer: String = store
            .conn
            .query_row(
                "SELECT accepted_revision FROM artifacts WHERE uid='art-rev-1'",
                [],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(pointer, format!("git-{merged}"));
        let decision: String = store
            .conn
            .query_row("SELECT decision FROM acceptances", [], |r| r.get(0))
            .unwrap();
        assert_eq!(decision, "accepted");
        for sql in [
            "UPDATE merge_queue_artifact_acceptances SET merge_commit='changed'",
            "DELETE FROM merge_queue_artifact_acceptances",
            "INSERT OR REPLACE INTO merge_queue_artifact_acceptances SELECT * FROM merge_queue_artifact_acceptances",
        ] {
            assert!(store.conn.execute_batch(sql).is_err(), "{sql}");
        }
        let row = store.merge_queue_item("c", "request").unwrap().unwrap();
        assert_eq!(row.state, "verifying");
        assert_eq!(row.version, 2);
        let bot = Principal {
            id: DomainId::new("bot"),
            kind: PrincipalKind::Agent,
            claimed_roles: Vec::new(),
        };
        let f2 = Fixture::new();
        let mut store2 = f2.store();
        grant_agent_accept(&store2);
        let merged2 = verified_planned(&f2, &mut store2, "implementer");
        let bot_cmd = RepositoryCommand {
            actor: &bot,
            ..f2.command()
        };
        assert_eq!(
            store2
                .record_claimed_merge_acceptance(&bot_cmd, "request", 2, &merged2, &f2.observe())
                .unwrap(),
            blocked(MergeBindingBlock::RequiresHuman)
        );
        assert_no_artifact_acceptance(&store2);
        let f3 = Fixture::new();
        let mut store3 = f3.store();
        grant_agent_accept(&store3);
        let merged3 = verified_planned(&f3, &mut store3, "bot");
        let bot_cmd = RepositoryCommand {
            actor: &bot,
            ..f3.command()
        };
        assert_eq!(
            store3
                .record_claimed_merge_acceptance(&bot_cmd, "request", 2, &merged3, &f3.observe())
                .unwrap(),
            blocked(MergeBindingBlock::SelfApproval)
        );
        assert_no_artifact_acceptance(&store3);
        let bad = RepositoryCommand {
            correlation_id: "token=bad-audit",
            ..f.command()
        };
        assert!(
            store
                .record_claimed_merge_acceptance(&bad, "request", 2, &merged, &observed)
                .is_err()
        );
        let pointers: i64 = store
            .conn
            .query_row(
                "SELECT COUNT(*) FROM merge_queue_artifact_acceptances",
                [],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(pointers, 1);
    }

    #[test]
    fn redeem_refuses_without_d5_accept_or_accept_grant() {
        let f = Fixture::new();
        let mut store = f.store();
        let (target, candidate, merged) = f.two_parent_content_merge_kept_target();
        let observed = f.observe();
        assert_eq!(
            store
                .enqueue_registered_merge(
                    &f.command(),
                    &f.item_combo("request", &candidate, &target),
                    &[],
                    &observed
                )
                .unwrap(),
            queued()
        );
        assert_eq!(
            store
                .redeem_claimed_merge_ticket(&f.command(), "request", 1, &merged, &observed)
                .unwrap(),
            blocked(MergeBindingBlock::Denied)
        );
        grant_accept(&store);
        assert_eq!(
            store
                .redeem_claimed_merge_ticket(&f.command(), "request", 1, &merged, &observed)
                .unwrap(),
            blocked(MergeBindingBlock::NotVerifying)
        );
        assert_eq!(
            store
                .claim_registered_merge(&f.command(), "request", 1, &target, &observed)
                .unwrap(),
            BoundMergeOutcome::Claimed
        );
        assert_eq!(
            store
                .redeem_claimed_merge_ticket(&f.command(), "request", 2, &merged, &observed)
                .unwrap(),
            blocked(MergeBindingBlock::NeedArtifactAcceptance)
        );
        let f2 = Fixture::new();
        let mut store2 = f2.store();
        grant_accept(&store2);
        let verified = verified_planned_kept_target(&f2, &mut store2, "implementer");
        assert_eq!(
            store2
                .redeem_claimed_merge_ticket(&f2.command(), "request", 2, &verified, &f2.observe())
                .unwrap(),
            blocked(MergeBindingBlock::NeedArtifactAcceptance)
        );
        let redemptions: i64 = store2
            .conn
            .query_row(
                "SELECT COUNT(*) FROM merge_queue_ticket_redemptions",
                [],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(redemptions, 0);
    }

    #[test]
    fn redeem_persists_once_without_queue_accept_or_ref_update() {
        let f = Fixture::new();
        let mut store = f.store();
        grant_accept(&store);
        let merged = verified_planned_kept_target(&f, &mut store, "implementer");
        let observed = f.observe();
        assert_eq!(
            store
                .record_claimed_merge_acceptance(&f.command(), "request", 2, &merged, &observed)
                .unwrap(),
            BoundMergeOutcome::RecordedAcceptance
        );
        assert_eq!(
            store
                .redeem_claimed_merge_ticket(&f.command(), "request", 2, &merged, &observed)
                .unwrap(),
            BoundMergeOutcome::Redeemed
        );
        assert_eq!(
            store
                .redeem_claimed_merge_ticket(&f.command(), "request", 2, &merged, &observed)
                .unwrap(),
            BoundMergeOutcome::Redeemed
        );
        let target = git_stdout(&f.repo, &["rev-parse", "HEAD"]);
        assert_eq!(
            store
                .redeem_claimed_merge_ticket(&f.command(), "request", 2, &target, &observed)
                .unwrap(),
            blocked(MergeBindingBlock::TicketRedeemConflict)
        );
        assert_eq!(
            store
                .accept_claimed_merge(&f.command(), "request", 2, &merged, &observed)
                .unwrap(),
            blocked(MergeBindingBlock::NeedRefUpdate)
        );
        let redemptions: i64 = store
            .conn
            .query_row(
                "SELECT COUNT(*) FROM merge_queue_ticket_redemptions",
                [],
                |r| r.get(0),
            )
            .unwrap();
        let queue_accept: i64 = store
            .conn
            .query_row("SELECT COUNT(*) FROM merge_queue_acceptances", [], |r| {
                r.get(0)
            })
            .unwrap();
        let refs: i64 = store
            .conn
            .query_row("SELECT COUNT(*) FROM merge_queue_ref_updates", [], |r| {
                r.get(0)
            })
            .unwrap();
        assert_eq!(redemptions, 1);
        assert_eq!(queue_accept, 0);
        assert_eq!(refs, 0);
        for sql in [
            "UPDATE merge_queue_ticket_redemptions SET merge_commit='changed'",
            "DELETE FROM merge_queue_ticket_redemptions",
            "INSERT OR REPLACE INTO merge_queue_ticket_redemptions SELECT * FROM merge_queue_ticket_redemptions",
        ] {
            assert!(store.conn.execute_batch(sql).is_err(), "{sql}");
        }
        let row = store.merge_queue_item("c", "request").unwrap().unwrap();
        assert_eq!(row.state, "verifying");
        assert_eq!(row.version, 2);
        let f2 = Fixture::new();
        let mut store2 = f2.store();
        grant_accept(&store2);
        let moved = verified_planned(&f2, &mut store2, "implementer");
        assert_eq!(
            store2
                .record_claimed_merge_acceptance(&f2.command(), "request", 2, &moved, &f2.observe())
                .unwrap(),
            BoundMergeOutcome::RecordedAcceptance
        );
        assert_eq!(
            store2
                .redeem_claimed_merge_ticket(&f2.command(), "request", 2, &moved, &f2.observe())
                .unwrap(),
            blocked(MergeBindingBlock::TargetMoved)
        );
        let bad = RepositoryCommand {
            correlation_id: "token=bad-audit",
            ..f.command()
        };
        assert!(
            store
                .redeem_claimed_merge_ticket(&bad, "request", 2, &merged, &observed)
                .is_err()
        );
        let redemptions: i64 = store
            .conn
            .query_row(
                "SELECT COUNT(*) FROM merge_queue_ticket_redemptions",
                [],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(redemptions, 1);
    }

    #[test]
    fn two_attempts_close_the_repository_loop_with_conflict_rebuild_and_combination() {
        let f = Fixture::new();
        let mut store = f.store();
        let cas = cas(&f);
        let (base, candidate_a, merged_a, candidate_b) = f.two_attempts_kept_target();
        let observed = f.observe();
        let claim_a = SharedClaim::new(SharedKind::ApiSchema, "api/v1", "attempt-a");
        let claim_b = SharedClaim::new(SharedKind::Migration, "036", "attempt-b");
        let claim_rival = SharedClaim::new(SharedKind::ApiSchema, "api/v1", "attempt-rival");
        let checks = host_file_check("a.txt");
        let plan = plan_revision(
            "plan-g7",
            "sha256:plan-g7",
            vec![plan_item("wp-a", vec![claim_a.clone()])],
        );
        assert_eq!(
            store.record_plan_revision(&f.command(), &plan).unwrap(),
            BoundMergeOutcome::PlanRecorded
        );
        seed_candidate_as(
            &store,
            "rev-a",
            "wp-a",
            &candidate_a,
            &format!("git:whatever#{candidate_a}"),
            "implementer",
        );
        assert_eq!(
            store
                .enqueue_planned_merge(
                    &f.command(),
                    PlannedMergeInput {
                        request: "attempt-a",
                        target_ref: "refs/heads/main",
                        base_target: &base,
                        plan_revision_id: "plan-g7",
                        package_id: "wp-a",
                        candidate_revision: "rev-a",
                    },
                    &observed
                )
                .unwrap(),
            queued()
        );
        assert!(
            matches!(
                store
                    .enqueue_registered_merge(
                        &f.command(),
                        &f.item_combo("attempt-rival", &candidate_b, &base),
                        std::slice::from_ref(&claim_rival),
                        &observed
                    )
                    .unwrap(),
                BoundMergeOutcome::Queue(MergeEnqueueOutcome::Conflict { holder_request, .. })
                    if holder_request == "attempt-a"
            ),
            "同一公共 schema 的第二 Attempt 必须被契约冲突门拦住"
        );
        assert_eq!(
            store
                .enqueue_registered_merge(
                    &f.command(),
                    &f.item_combo("attempt-b", &candidate_b, &base),
                    std::slice::from_ref(&claim_b),
                    &observed
                )
                .unwrap(),
            queued()
        );
        assert_eq!(
            store
                .claim_registered_merge(&f.command(), "attempt-b", 1, &base, &observed)
                .unwrap(),
            blocked(MergeBindingBlock::StateConflict)
        );
        assert_eq!(
            store
                .claim_registered_merge(&f.command(), "attempt-a", 1, &base, &observed)
                .unwrap(),
            BoundMergeOutcome::Claimed
        );
        assert_eq!(
            store
                .inspect_claimed_merge(&f.command(), "attempt-a", 2, &merged_a, &observed)
                .unwrap(),
            BoundMergeOutcome::Inspected
        );
        assert_eq!(
            store
                .check_claimed_merge_tree(&f.command(), "attempt-a", 2, &merged_a, &observed)
                .unwrap(),
            BoundMergeOutcome::TreeChecked
        );
        assert_eq!(
            store
                .verify_claimed_merge_host(
                    &f.command(),
                    "attempt-a",
                    2,
                    &merged_a,
                    &checks,
                    10_000,
                    &observed
                )
                .unwrap(),
            BoundMergeOutcome::HostChecked
        );
        assert_eq!(
            store
                .record_claimed_merge_verification(
                    &f.command(),
                    RecordMergeVerificationInput {
                        request: "attempt-a",
                        expected_version: 2,
                        merge_commit: &merged_a,
                        checks: &checks,
                        timeout_ms: 10_000,
                    },
                    &cas,
                    &observed
                )
                .unwrap(),
            BoundMergeOutcome::RecordedVerification { verified: true }
        );
        let combination: Option<String> = store
            .conn
            .query_row(
                "SELECT merge_combination FROM delivery_candidate_bindings WHERE revision_id=?",
                params![format!("git-{merged_a}")],
                |r| r.get(0),
            )
            .unwrap();
        assert!(
            combination
                .as_ref()
                .is_some_and(|value| value.starts_with("merge-"))
        );
        let parents = git_stdout(&f.repo, &["rev-list", "--parents", "-n", "1", &merged_a]);
        assert_eq!(parents, format!("{merged_a} {base} {candidate_a}"));
        grant_accept(&store);
        assert_eq!(
            store
                .record_claimed_merge_acceptance(&f.command(), "attempt-a", 2, &merged_a, &observed)
                .unwrap(),
            BoundMergeOutcome::RecordedAcceptance
        );
        assert_eq!(
            store
                .redeem_claimed_merge_ticket(&f.command(), "attempt-a", 2, &merged_a, &observed)
                .unwrap(),
            BoundMergeOutcome::Redeemed
        );
        assert_eq!(git_stdout(&f.repo, &["rev-parse", "refs/heads/main"]), base);
        assert_eq!(
            store
                .update_claimed_merge_ref(&f.command(), "attempt-a", 2, &merged_a, &observed)
                .unwrap(),
            BoundMergeOutcome::RefUpdated
        );
        assert_eq!(
            git_stdout(&f.repo, &["rev-parse", "refs/heads/main"]),
            merged_a
        );
        let observed = f.observe();
        assert_eq!(
            store
                .accept_claimed_merge(&f.command(), "attempt-a", 2, &merged_a, &observed)
                .unwrap(),
            BoundMergeOutcome::Accepted
        );
        assert_eq!(
            store
                .consume_claimed_merge(&f.command(), "attempt-a", 2, &merged_a, &observed)
                .unwrap(),
            BoundMergeOutcome::Consumed
        );
        let consumed = store.merge_queue_item("c", "attempt-a").unwrap().unwrap();
        assert_eq!(consumed.state, "rejected");
        assert_eq!(consumed.rejection_reason.as_deref(), Some("consumed"));
        assert_eq!(
            store
                .claim_registered_merge(&f.command(), "attempt-b", 1, &merged_a, &observed)
                .unwrap(),
            blocked(MergeBindingBlock::NeedsRebuild)
        );
        let rebuilt = store
            .rebuild_stale_merge(
                &f.command(),
                RebuildMergeInput {
                    request: "attempt-b",
                    expected_version: 1,
                    new_request: "attempt-b-next",
                },
                &observed,
            )
            .unwrap();
        let BoundMergeOutcome::Rebuilt {
            merge_commit: rebuilt_merge,
            new_request,
        } = rebuilt
        else {
            panic!("{rebuilt:?}");
        };
        assert_eq!(new_request, "attempt-b-next");
        assert!(
            matches!(
                store
                    .enqueue_registered_merge(
                        &f.command(),
                        &f.item_combo("held", &candidate_b, &merged_a),
                        std::slice::from_ref(&claim_rival),
                        &observed
                    )
                    .unwrap(),
                BoundMergeOutcome::Queue(MergeEnqueueOutcome::Conflict { holder_request, .. })
                    if holder_request == "attempt-a"
            ),
            "已消费 Attempt 的共享声明继续占用"
        );
        assert_eq!(
            store
                .claim_registered_merge(&f.command(), "attempt-b-next", 1, &merged_a, &observed)
                .unwrap(),
            BoundMergeOutcome::Claimed
        );
        assert_eq!(
            store
                .inspect_claimed_merge(&f.command(), "attempt-b-next", 2, &rebuilt_merge, &observed)
                .unwrap(),
            BoundMergeOutcome::Inspected
        );
        assert_eq!(
            store
                .check_claimed_merge_tree(
                    &f.command(),
                    "attempt-b-next",
                    2,
                    &rebuilt_merge,
                    &observed
                )
                .unwrap(),
            BoundMergeOutcome::TreeChecked
        );
        let rebuilt_parents = git_stdout(
            &f.repo,
            &["rev-list", "--parents", "-n", "1", &rebuilt_merge],
        );
        assert_eq!(
            rebuilt_parents,
            format!("{rebuilt_merge} {merged_a} {candidate_b}")
        );
        assert_eq!(
            git_stdout(&f.repo, &["rev-parse", "refs/heads/main"]),
            merged_a
        );
        let stale = store.merge_queue_item("c", "attempt-b").unwrap().unwrap();
        assert_eq!(stale.state, "rejected");
        assert_eq!(stale.rejection_reason.as_deref(), Some("rebuilt"));
    }
}
