//! 仓库命令的宿主执行入口（`repository-host-writes`）。
//!
//! 17 个操作都落库（检查命令也写不可变检查行），所以全部经宿主执行；
//! CLI 只解析参数并调用 `POST /api/v1/repository-commands`。
//! 业务判定、观察采集、CAS 与幂等仍复用既有 store 方法，本模块不复制第二套。
use crate::authorization::Principal;
use crate::cas::CasStore;
use crate::collaboration_plan::{PlanItem, PlanRevision};
use crate::domain::{DomainId, Scope};
use crate::repository_identity::RepositoryObservation;
use crate::store::SqliteStore;
use crate::store::merge_binding::{
    BoundMergeOutcome, PlannedMergeInput, RebuildMergeInput, RecordMergeVerificationInput,
};
use crate::store::merge_queue::{MergeEnqueueOutcome, MergeQueueInput};
use crate::store::repository::{RepositoryCommand, RepositoryMutation};
use crate::workspace_safety::{SharedClaim, SharedKind};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use std::path::Path;

/// 一次仓库命令的请求体。单对象 + `operation` 分派，避免多类型联合。
#[derive(Debug, Clone, Default, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct RepositoryCommandRequest {
    pub operation: String,
    pub project_id: String,
    pub repository_id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub path: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub correlation_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub request_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub target_ref: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub candidate_head: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub base_target: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub claims: Option<Vec<ClaimRequest>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub expected_version: Option<i64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub target_head: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub merge_commit: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub checks: Option<Vec<CheckRequest>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub timeout_ms: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub new_request: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reason: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub plan: Option<PlanRequest>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub plan_revision_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub package_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub candidate_revision: Option<String>,
    #[serde(default)]
    pub json: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct ClaimRequest {
    pub kind: String,
    pub value: String,
    pub attempt: String,
    #[serde(default)]
    pub note: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct PlanRequest {
    pub revision_id: String,
    pub inputs_digest: String,
    pub items: Vec<PlanItemRequest>,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
pub struct PlanItemRequest {
    pub package_id: String,
    pub assignee: String,
    #[serde(default)]
    pub claims: Vec<ClaimRequest>,
    #[serde(default)]
    pub requirements: Vec<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct CheckRequest {
    pub label: String,
    pub argv: Vec<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
pub struct RepositoryCommandResponse {
    pub output: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
pub struct RepositoryCommandErrorResponse {
    pub error: String,
    pub message: String,
}

const OPERATIONS: &[&str] = &[
    "register",
    "revoke",
    "enqueue",
    "claim",
    "inspect",
    "tree-check",
    "host-check",
    "record-verification",
    "record-acceptance",
    "redeem",
    "update-ref",
    "accept",
    "consume",
    "rebuild",
    "retire-unbound",
    "record-plan",
    "enqueue-plan",
];

fn required<'a>(value: Option<&'a String>, name: &str) -> Result<&'a str, String> {
    value
        .map(String::as_str)
        .filter(|s| !s.trim().is_empty())
        .ok_or_else(|| format!("BOD_REPOSITORY_INVALID_INPUT：需要 {name}"))
}

fn required_version(value: Option<i64>) -> Result<i64, String> {
    value
        .filter(|n| *n > 0)
        .ok_or_else(|| "BOD_REPOSITORY_INVALID_INPUT：expected_version 必须为正整数".to_string())
}

fn required_timeout(value: Option<u64>) -> Result<u64, String> {
    value
        .map(|n| {
            if (1..=60_000).contains(&n) {
                Ok(n)
            } else {
                Err("BOD_REPOSITORY_INVALID_INPUT：timeout_ms 必须为 1 到 60000".to_string())
            }
        })
        .transpose()
        .map(|v| v.unwrap_or(10_000))
}

fn claims_from(request: &RepositoryCommandRequest) -> Result<Vec<SharedClaim>, String> {
    let claims = request
        .claims
        .as_ref()
        .ok_or_else(|| "BOD_REPOSITORY_INVALID_INPUT：需要 claims".to_string())?;
    claims.iter().map(claim_from).collect()
}

fn claim_from(claim: &ClaimRequest) -> Result<SharedClaim, String> {
    let kind = match claim.kind.as_str() {
        "migration" => SharedKind::Migration,
        "api-schema" => SharedKind::ApiSchema,
        "public-type" => SharedKind::PublicType,
        "event-schema" => SharedKind::EventSchema,
        "root-dependency" => SharedKind::RootDependency,
        "openspec" => SharedKind::OpenSpec,
        _ => return Err("BOD_REPOSITORY_INVALID_INPUT：未知共享声明 kind".to_string()),
    };
    if claim.value.trim().is_empty() || claim.attempt.trim().is_empty() {
        return Err("BOD_REPOSITORY_INVALID_INPUT：共享声明缺少 value/attempt".to_string());
    }
    let mut out = SharedClaim::new(kind, claim.value.clone(), claim.attempt.clone());
    out.note = claim.note.clone();
    Ok(out)
}

fn plan_from(plan: &PlanRequest) -> Result<PlanRevision, String> {
    if plan.revision_id.trim().is_empty()
        || plan.inputs_digest.trim().is_empty()
        || plan.items.is_empty()
    {
        return Err("BOD_REPOSITORY_INVALID_INPUT：计划修订缺少 id/digest/items".to_string());
    }
    let mut items = Vec::with_capacity(plan.items.len());
    for item in &plan.items {
        if item.package_id.trim().is_empty() || item.assignee.trim().is_empty() {
            return Err("BOD_REPOSITORY_INVALID_INPUT：计划项缺少 package/assignee".to_string());
        }
        let claims = item
            .claims
            .iter()
            .map(claim_from)
            .collect::<Result<Vec<_>, _>>()?;
        items.push(PlanItem {
            package_id: item.package_id.clone(),
            requirements: Vec::new(),
            assignee: item.assignee.clone(),
            claims,
        });
    }
    Ok(PlanRevision {
        revision_id: plan.revision_id.clone(),
        inputs_digest: plan.inputs_digest.clone(),
        items,
        accepted_by: String::new(),
        accepted_at_ms: 0,
    })
}

fn checks_from(
    checks: &[CheckRequest],
) -> Result<Vec<crate::delivery_verification::VerificationCheckSpec>, String> {
    if !(1..=8).contains(&checks.len()) {
        return Err("BOD_REPOSITORY_INVALID_INPUT：宿主命令须为 1 到 8 条".to_string());
    }
    checks
        .iter()
        .map(|check| {
            if check.label.trim().is_empty() || !(1..=16).contains(&check.argv.len()) {
                return Err("BOD_REPOSITORY_INVALID_INPUT：检查 label/argv 不合法".to_string());
            }
            if check
                .argv
                .iter()
                .any(|arg| arg.is_empty() || arg.len() > 256)
            {
                return Err("BOD_REPOSITORY_INVALID_INPUT：argv 项必须非空且不超过 256".to_string());
            }
            Ok(crate::delivery_verification::VerificationCheckSpec {
                label: check.label.clone(),
                argv: check.argv.clone(),
            })
        })
        .collect()
}

/// 执行一次仓库命令。`cas_root` 只在 `record-verification` 使用。
#[allow(clippy::needless_return)]
pub fn execute(
    store: &mut SqliteStore,
    request: &RepositoryCommandRequest,
    actor: &Principal,
    company_id: &str,
    cas_root: &Path,
    now_ms: i64,
) -> Result<String, String> {
    let operation = request.operation.as_str();
    if !OPERATIONS.contains(&operation) {
        return Err("BOD_REPOSITORY_UNKNOWN_OPERATION".to_string());
    }
    if operation == "register" && request.path.is_none() {
        return Err("BOD_REPOSITORY_INVALID_INPUT：register 需要 path".to_string());
    }
    if operation == "revoke" && request.path.is_some() {
        return Err("BOD_REPOSITORY_INVALID_INPUT：revoke 不接受 path".to_string());
    }
    if matches!(operation, "retire-unbound" | "record-plan") && request.path.is_some() {
        return Err("BOD_REPOSITORY_INVALID_INPUT：该操作不接受 path".to_string());
    }
    let scope = Scope {
        company_id: DomainId::new(company_id),
        project_id: Some(DomainId::new(request.project_id.clone())),
        issue_id: None,
    };
    let repository = request.repository_id.as_str();
    let path = request.path.as_deref();
    let observation = path
        .map(|p| RepositoryObservation::capture(Path::new(p)))
        .transpose()
        .map_err(|e| format!("BOD_REPOSITORY_UNAVAILABLE：{e}"))?;
    let at = crate::conformance_report::utc_stamp(now_ms);
    let correlation = request
        .correlation_id
        .clone()
        .unwrap_or_else(|| format!("repository-{operation}-{now_ms}"));
    let command = RepositoryCommand {
        scope: &scope,
        repository_id: repository,
        actor,
        correlation_id: &correlation,
        at: &at,
        at_ms: now_ms,
    };
    let observed = || {
        observation
            .as_ref()
            .ok_or_else(|| "BOD_REPOSITORY_INVALID_INPUT：需要 path".to_string())
    };

    match operation {
        "enqueue" => {
            let item = MergeQueueInput {
                company_id: company_id.to_string(),
                repository_id: repository.to_string(),
                request_id: required(request.request_id.as_ref(), "request_id")?.to_string(),
                target_ref: required(request.target_ref.as_ref(), "target_ref")?.to_string(),
                candidate_head: required(request.candidate_head.as_ref(), "candidate_head")?
                    .to_string(),
                base_target: required(request.base_target.as_ref(), "base_target")?.to_string(),
            };
            let claims = claims_from(request)?;
            let result = store
                .enqueue_registered_merge(&command, &item, &claims, observed()?)
                .map_err(|e| e.to_string())?;
            return queue_result(result, &item.request_id, None, &correlation, request.json);
        }
        "claim" => {
            let request_id = required(request.request_id.as_ref(), "request_id")?;
            let version = required_version(request.expected_version)?;
            let target = required(request.target_head.as_ref(), "target_head")?;
            let result = store
                .claim_registered_merge(&command, request_id, version, target, observed()?)
                .map_err(|e| e.to_string())?;
            return queue_result(
                result,
                request_id,
                Some(version),
                &correlation,
                request.json,
            );
        }
        "inspect" | "tree-check" | "update-ref" | "accept" | "consume" | "record-acceptance"
        | "redeem" => {
            let request_id = required(request.request_id.as_ref(), "request_id")?;
            let version = required_version(request.expected_version)?;
            let merge = required(request.merge_commit.as_ref(), "merge_commit")?;
            let observed = observed()?;
            let result = match operation {
                "tree-check" => {
                    store.check_claimed_merge_tree(&command, request_id, version, merge, observed)
                }
                "update-ref" => {
                    store.update_claimed_merge_ref(&command, request_id, version, merge, observed)
                }
                "accept" => {
                    store.accept_claimed_merge(&command, request_id, version, merge, observed)
                }
                "consume" => {
                    store.consume_claimed_merge(&command, request_id, version, merge, observed)
                }
                "record-acceptance" => store.record_claimed_merge_acceptance(
                    &command, request_id, version, merge, observed,
                ),
                "redeem" => store
                    .redeem_claimed_merge_ticket(&command, request_id, version, merge, observed),
                _ => store.inspect_claimed_merge(&command, request_id, version, merge, observed),
            }
            .map_err(|e| e.to_string())?;
            return match operation {
                "tree-check" => tree_check_result(
                    result,
                    request_id,
                    version,
                    merge,
                    &correlation,
                    request.json,
                ),
                "update-ref" => update_ref_result(
                    result,
                    request_id,
                    version,
                    merge,
                    &correlation,
                    request.json,
                ),
                "accept" => accept_result(
                    result,
                    request_id,
                    version,
                    merge,
                    &correlation,
                    request.json,
                ),
                "consume" => consume_result(
                    result,
                    request_id,
                    version,
                    merge,
                    &correlation,
                    request.json,
                ),
                "record-acceptance" => record_acceptance_result(
                    result,
                    request_id,
                    version,
                    merge,
                    &correlation,
                    request.json,
                ),
                "redeem" => redeem_result(
                    result,
                    request_id,
                    version,
                    merge,
                    &correlation,
                    request.json,
                ),
                _ => inspect_result(
                    result,
                    request_id,
                    version,
                    merge,
                    &correlation,
                    request.json,
                ),
            };
        }
        "rebuild" => {
            let request_id = required(request.request_id.as_ref(), "request_id")?;
            let version = required_version(request.expected_version)?;
            let new_request = required(request.new_request.as_ref(), "new_request")?;
            let result = store
                .rebuild_stale_merge(
                    &command,
                    RebuildMergeInput {
                        request: request_id,
                        expected_version: version,
                        new_request,
                    },
                    observed()?,
                )
                .map_err(|e| e.to_string())?;
            return rebuild_result(
                result,
                request_id,
                version,
                new_request,
                &correlation,
                request.json,
            );
        }
        "host-check" | "record-verification" => {
            let request_id = required(request.request_id.as_ref(), "request_id")?;
            let version = required_version(request.expected_version)?;
            let merge = required(request.merge_commit.as_ref(), "merge_commit")?;
            let checks = checks_from(
                request
                    .checks
                    .as_deref()
                    .ok_or_else(|| "BOD_REPOSITORY_INVALID_INPUT：需要 checks".to_string())?,
            )?;
            let timeout = required_timeout(request.timeout_ms)?;
            let observed = observed()?;
            if operation == "record-verification" {
                let cas =
                    CasStore::open(cas_root).map_err(|e| format!("BOD_CAS_UNAVAILABLE：{e}"))?;
                let result = store
                    .record_claimed_merge_verification(
                        &command,
                        RecordMergeVerificationInput {
                            request: request_id,
                            expected_version: version,
                            merge_commit: merge,
                            checks: &checks,
                            timeout_ms: timeout,
                        },
                        &cas,
                        observed,
                    )
                    .map_err(|e| e.to_string())?;
                return record_verification_result(
                    result,
                    request_id,
                    version,
                    merge,
                    &correlation,
                    request.json,
                );
            }
            let result = store
                .verify_claimed_merge_host(
                    &command, request_id, version, merge, &checks, timeout, observed,
                )
                .map_err(|e| e.to_string())?;
            return host_check_result(
                result,
                request_id,
                version,
                merge,
                &correlation,
                request.json,
            );
        }
        "retire-unbound" => {
            let request_id = required(request.request_id.as_ref(), "request_id")?;
            let version = required_version(request.expected_version)?;
            let reason = required(request.reason.as_ref(), "reason")?;
            let result = store
                .retire_unbound_merge(&command, request_id, version, reason)
                .map_err(|e| e.to_string())?;
            return retire_result(result, request_id, version, &correlation, request.json);
        }
        "record-plan" => {
            let plan = request
                .plan
                .as_ref()
                .ok_or_else(|| "BOD_REPOSITORY_INVALID_INPUT：需要 plan".to_string())?;
            let mut revision = plan_from(plan)?;
            revision.accepted_by = actor.id.as_str().to_string();
            revision.accepted_at_ms = now_ms;
            let result = store
                .record_plan_revision(&command, &revision)
                .map_err(|e| e.to_string())?;
            return plan_recorded_result(result, &revision.revision_id, &correlation, request.json);
        }
        "enqueue-plan" => {
            let request_id = required(request.request_id.as_ref(), "request_id")?;
            let target_ref = required(request.target_ref.as_ref(), "target_ref")?;
            let base_target = required(request.base_target.as_ref(), "base_target")?;
            let plan_id = required(request.plan_revision_id.as_ref(), "plan_revision_id")?;
            let package_id = required(request.package_id.as_ref(), "package_id")?;
            let candidate_revision =
                required(request.candidate_revision.as_ref(), "candidate_revision")?;
            let input = PlannedMergeInput {
                request: request_id,
                target_ref,
                base_target,
                plan_revision_id: plan_id,
                package_id,
                candidate_revision,
            };
            let result = store
                .enqueue_planned_merge(&command, input, observed()?)
                .map_err(|e| e.to_string())?;
            let candidate_head = store
                .merge_queue_item(company_id, request_id)
                .map_err(|e| e.to_string())?
                .map(|item| item.input.candidate_head);
            return planned_queue_result(
                result,
                input,
                candidate_head.as_deref(),
                &correlation,
                request.json,
            );
        }
        _ => {
            let result = match observation.as_ref() {
                Some(observed) => store.register_repository(&command, observed),
                None => store.revoke_repository(&command),
            }
            .map_err(|e| e.to_string())?;
            let status = match result {
                RepositoryMutation::Registered => "registered",
                RepositoryMutation::Revoked => "revoked",
                RepositoryMutation::Replay => "replay",
                RepositoryMutation::Denied => {
                    return Err(
                        "BOD_REPOSITORY_DENIED：需要当前项目成员资格与 ManageScope 授权"
                            .to_string(),
                    );
                }
                RepositoryMutation::InvalidScope => {
                    return Err("BOD_REPOSITORY_INVALID_SCOPE".to_string());
                }
                RepositoryMutation::IdentityConflict => {
                    return Err("BOD_REPOSITORY_IDENTITY_CONFLICT".to_string());
                }
                RepositoryMutation::NotRegistered => {
                    return Err("BOD_REPOSITORY_NOT_REGISTERED".to_string());
                }
                RepositoryMutation::AlreadyRevoked => {
                    return Err("BOD_REPOSITORY_REVOKED".to_string());
                }
            };
            if request.json {
                Ok(serde_json::json!({"status":status,"repository_id":repository,"correlation_id":correlation,"git_updated":false}).to_string())
            } else {
                Ok(format!(
                    "仓库 {repository}：{status}；仅登记/撤销，未更新 Git ref"
                ))
            }
        }
    }
}

fn queue_result(
    result: BoundMergeOutcome,
    request: &str,
    version: Option<i64>,
    correlation: &str,
    json: bool,
) -> Result<String, String> {
    let (status, state, version) = match result {
        BoundMergeOutcome::Queue(MergeEnqueueOutcome::Queued) => {
            ("queued", "queued".to_string(), 1)
        }
        BoundMergeOutcome::Queue(MergeEnqueueOutcome::Replay { state, version }) => {
            ("replay", state, version)
        }
        BoundMergeOutcome::Claimed => (
            "claimed",
            "verifying".to_string(),
            version.ok_or("缺少版本")? + 1,
        ),
        BoundMergeOutcome::Inspected
        | BoundMergeOutcome::TreeChecked
        | BoundMergeOutcome::HostChecked
        | BoundMergeOutcome::RefUpdated
        | BoundMergeOutcome::Accepted
        | BoundMergeOutcome::Consumed
        | BoundMergeOutcome::Rebuilt { .. }
        | BoundMergeOutcome::Retired
        | BoundMergeOutcome::RecordedVerification { .. }
        | BoundMergeOutcome::RecordedAcceptance
        | BoundMergeOutcome::PlanRecorded
        | BoundMergeOutcome::Redeemed => {
            return Err(
                "inspect/tree-check/host-check/update-ref/accept/consume/retire-unbound/record-plan 结果不得走入队/认领出口".into(),
            );
        }
        BoundMergeOutcome::Queue(MergeEnqueueOutcome::IdempotencyConflict) => {
            return Err("BOD_MERGE_IDEMPOTENCY_CONFLICT".into());
        }
        BoundMergeOutcome::Queue(MergeEnqueueOutcome::InvalidClaim) => {
            return Err("BOD_MERGE_INVALID_CLAIM".into());
        }
        BoundMergeOutcome::Queue(MergeEnqueueOutcome::Conflict { .. }) => {
            return Err("BOD_MERGE_SHARED_CONFLICT".into());
        }
        BoundMergeOutcome::Blocked(reason) => return Err(format!("BOD_MERGE_BLOCKED:{reason:?}")),
    };
    if json {
        Ok(serde_json::json!({"status":status,"state":state,"version":version,"request_id":request,"correlation_id":correlation,"git_updated":false,"verified":false,"accepted":false}).to_string())
    } else {
        Ok(format!(
            "请求 {request}：{status} / {state}，版本 {version}；仅队列操作，未验证、未接受、未更新 Git ref"
        ))
    }
}

fn inspect_result(
    result: BoundMergeOutcome,
    request: &str,
    version: i64,
    merge: &str,
    correlation: &str,
    json: bool,
) -> Result<String, String> {
    match result {
        BoundMergeOutcome::Inspected => {
            if json {
                Ok(serde_json::json!({
                    "status":"inspected",
                    "state":"verifying",
                    "version":version,
                    "request_id":request,
                    "merge_commit":merge,
                    "parents_matched":true,
                    "correlation_id":correlation,
                    "git_updated":false,
                    "verified":false,
                    "accepted":false
                })
                .to_string())
            } else {
                Ok(format!(
                    "请求 {request}：inspected / verifying，版本 {version}；仅双亲检查，未验证树、未接受、未更新 Git ref"
                ))
            }
        }
        BoundMergeOutcome::Blocked(reason) => Err(format!("BOD_MERGE_BLOCKED:{reason:?}")),
        BoundMergeOutcome::Claimed
        | BoundMergeOutcome::Queue(_)
        | BoundMergeOutcome::TreeChecked
        | BoundMergeOutcome::HostChecked
        | BoundMergeOutcome::RefUpdated
        | BoundMergeOutcome::Accepted
        | BoundMergeOutcome::Consumed
        | BoundMergeOutcome::Rebuilt { .. }
        | BoundMergeOutcome::Retired
        | BoundMergeOutcome::RecordedVerification { .. }
        | BoundMergeOutcome::RecordedAcceptance
        | BoundMergeOutcome::PlanRecorded
        | BoundMergeOutcome::Redeemed => Err(
            "入队/认领/树核对/宿主命令/ref 更新/接受/消费/历史撤回/计划登记结果不得走双亲检查出口"
                .into(),
        ),
    }
}

fn tree_check_result(
    result: BoundMergeOutcome,
    request: &str,
    version: i64,
    merge: &str,
    correlation: &str,
    json: bool,
) -> Result<String, String> {
    match result {
        BoundMergeOutcome::TreeChecked => {
            if json {
                Ok(serde_json::json!({
                    "status":"tree_checked",
                    "state":"verifying",
                    "version":version,
                    "request_id":request,
                    "merge_commit":merge,
                    "tree_matched":true,
                    "correlation_id":correlation,
                    "git_updated":false,
                    "verified":false,
                    "accepted":false
                })
                .to_string())
            } else {
                Ok(format!(
                    "请求 {request}：tree_checked / verifying，版本 {version}；仅合并树核对，未验证、未接受、未更新 Git ref"
                ))
            }
        }
        BoundMergeOutcome::Blocked(reason) => Err(format!("BOD_MERGE_BLOCKED:{reason:?}")),
        BoundMergeOutcome::Claimed
        | BoundMergeOutcome::Queue(_)
        | BoundMergeOutcome::Inspected
        | BoundMergeOutcome::HostChecked
        | BoundMergeOutcome::RefUpdated
        | BoundMergeOutcome::Accepted
        | BoundMergeOutcome::Consumed
        | BoundMergeOutcome::Rebuilt { .. }
        | BoundMergeOutcome::Retired
        | BoundMergeOutcome::RecordedVerification { .. }
        | BoundMergeOutcome::RecordedAcceptance
        | BoundMergeOutcome::PlanRecorded
        | BoundMergeOutcome::Redeemed => Err(
            "入队/认领/双亲检查/宿主命令/ref 更新/接受/消费/历史撤回/计划登记结果不得走树核对出口"
                .into(),
        ),
    }
}

fn host_check_result(
    result: BoundMergeOutcome,
    request: &str,
    version: i64,
    merge: &str,
    correlation: &str,
    json: bool,
) -> Result<String, String> {
    match result {
        BoundMergeOutcome::HostChecked => {
            if json {
                Ok(serde_json::json!({
                    "status":"host_checked",
                    "state":"verifying",
                    "version":version,
                    "request_id":request,
                    "merge_commit":merge,
                    "commands_passed":true,
                    "correlation_id":correlation,
                    "git_updated":false,
                    "verified":false,
                    "accepted":false
                })
                .to_string())
            } else {
                Ok(format!(
                    "请求 {request}：host_checked / verifying，版本 {version}；仅宿主命令证据，未验证通过、未接受、未更新 Git ref"
                ))
            }
        }
        BoundMergeOutcome::Blocked(reason) => Err(format!("BOD_MERGE_BLOCKED:{reason:?}")),
        BoundMergeOutcome::Claimed
        | BoundMergeOutcome::Queue(_)
        | BoundMergeOutcome::Inspected
        | BoundMergeOutcome::TreeChecked
        | BoundMergeOutcome::RefUpdated
        | BoundMergeOutcome::Accepted
        | BoundMergeOutcome::Consumed
        | BoundMergeOutcome::Rebuilt { .. }
        | BoundMergeOutcome::Retired
        | BoundMergeOutcome::RecordedVerification { .. }
        | BoundMergeOutcome::RecordedAcceptance
        | BoundMergeOutcome::PlanRecorded
        | BoundMergeOutcome::Redeemed => Err(
            "入队/认领/双亲检查/树核对/ref 更新/接受/消费/历史撤回/计划登记结果不得走宿主命令出口"
                .into(),
        ),
    }
}

fn record_verification_result(
    result: BoundMergeOutcome,
    request: &str,
    version: i64,
    merge: &str,
    correlation: &str,
    json: bool,
) -> Result<String, String> {
    match result {
        BoundMergeOutcome::RecordedVerification { verified } => {
            if json {
                Ok(serde_json::json!({
                    "status":"verification_recorded",
                    "state":"verifying",
                    "version":version,
                    "request_id":request,
                    "merge_commit":merge,
                    "correlation_id":correlation,
                    "git_updated":false,
                    "verified":verified,
                    "accepted":false
                })
                .to_string())
            } else {
                Ok(format!(
                    "请求 {request}：verification_recorded / verifying，版本 {version}；已写 D5 验证记录，verified={verified}，未接受、未更新 Git ref"
                ))
            }
        }
        BoundMergeOutcome::Blocked(reason) => Err(format!("BOD_MERGE_BLOCKED:{reason:?}")),
        BoundMergeOutcome::Claimed
        | BoundMergeOutcome::Queue(_)
        | BoundMergeOutcome::Inspected
        | BoundMergeOutcome::TreeChecked
        | BoundMergeOutcome::HostChecked
        | BoundMergeOutcome::RefUpdated
        | BoundMergeOutcome::Accepted
        | BoundMergeOutcome::Consumed
        | BoundMergeOutcome::Rebuilt { .. }
        | BoundMergeOutcome::Retired
        | BoundMergeOutcome::RecordedAcceptance
        | BoundMergeOutcome::PlanRecorded
        | BoundMergeOutcome::Redeemed => Err(
            "入队/认领/双亲检查/树核对/宿主命令/ref 更新/接受/消费/重建/历史撤回/计划登记结果不得走验证记录出口"
                .into(),
        ),
    }
}

fn record_acceptance_result(
    result: BoundMergeOutcome,
    request: &str,
    version: i64,
    merge: &str,
    correlation: &str,
    json: bool,
) -> Result<String, String> {
    match result {
        BoundMergeOutcome::RecordedAcceptance => {
            if json {
                Ok(serde_json::json!({
                    "status":"acceptance_recorded",
                    "state":"verifying",
                    "version":version,
                    "request_id":request,
                    "merge_commit":merge,
                    "correlation_id":correlation,
                    "git_updated":false,
                    "verified":true,
                    "accepted":true
                })
                .to_string())
            } else {
                Ok(format!(
                    "请求 {request}：acceptance_recorded / verifying，版本 {version}；已写 D5 接受记录，未更新 Git ref、未消费队列"
                ))
            }
        }
        BoundMergeOutcome::Blocked(reason) => Err(format!("BOD_MERGE_BLOCKED:{reason:?}")),
        BoundMergeOutcome::Claimed
        | BoundMergeOutcome::Queue(_)
        | BoundMergeOutcome::Inspected
        | BoundMergeOutcome::TreeChecked
        | BoundMergeOutcome::HostChecked
        | BoundMergeOutcome::RefUpdated
        | BoundMergeOutcome::Accepted
        | BoundMergeOutcome::Consumed
        | BoundMergeOutcome::Rebuilt { .. }
        | BoundMergeOutcome::Retired
        | BoundMergeOutcome::RecordedVerification { .. }
        | BoundMergeOutcome::PlanRecorded
        | BoundMergeOutcome::Redeemed => Err(
            "入队/认领/双亲检查/树核对/宿主命令/ref 更新/队列接受/消费/重建/历史撤回/计划登记结果不得走 D5 接受记录出口"
                .into(),
        ),
    }
}

fn redeem_result(
    result: BoundMergeOutcome,
    request: &str,
    version: i64,
    merge: &str,
    correlation: &str,
    json: bool,
) -> Result<String, String> {
    match result {
        BoundMergeOutcome::Redeemed => {
            if json {
                Ok(serde_json::json!({
                    "status":"ticket_redeemed",
                    "state":"verifying",
                    "version":version,
                    "request_id":request,
                    "merge_commit":merge,
                    "correlation_id":correlation,
                    "git_updated":false,
                    "verified":true,
                    "accepted":true,
                    "redeemed":true
                })
                .to_string())
            } else {
                Ok(format!(
                    "请求 {request}：ticket_redeemed / verifying，版本 {version}；已核销内存队列 Git 票据，未更新 Git ref、未消费队列"
                ))
            }
        }
        BoundMergeOutcome::Blocked(reason) => Err(format!("BOD_MERGE_BLOCKED:{reason:?}")),
        BoundMergeOutcome::Claimed
        | BoundMergeOutcome::Queue(_)
        | BoundMergeOutcome::Inspected
        | BoundMergeOutcome::TreeChecked
        | BoundMergeOutcome::HostChecked
        | BoundMergeOutcome::RefUpdated
        | BoundMergeOutcome::Accepted
        | BoundMergeOutcome::Consumed
        | BoundMergeOutcome::Rebuilt { .. }
        | BoundMergeOutcome::Retired
        | BoundMergeOutcome::RecordedVerification { .. }
        | BoundMergeOutcome::RecordedAcceptance
        | BoundMergeOutcome::PlanRecorded => Err(
            "入队/认领/双亲检查/树核对/宿主命令/ref 更新/队列接受/消费/重建/历史撤回/计划登记结果不得走票据核销出口"
                .into(),
        ),
    }
}

fn update_ref_result(
    result: BoundMergeOutcome,
    request: &str,
    version: i64,
    merge: &str,
    correlation: &str,
    json: bool,
) -> Result<String, String> {
    match result {
        BoundMergeOutcome::RefUpdated => {
            if json {
                Ok(serde_json::json!({
                    "status":"ref_updated",
                    "state":"verifying",
                    "version":version,
                    "request_id":request,
                    "merge_commit":merge,
                    "expected_old_matched":true,
                    "correlation_id":correlation,
                    "git_updated":true,
                    "verified":false,
                    "accepted":false
                })
                .to_string())
            } else {
                Ok(format!(
                    "请求 {request}：ref_updated / verifying，版本 {version}；已按 expected-old 更新目标 ref，未验证通过、未接受"
                ))
            }
        }
        BoundMergeOutcome::Blocked(reason) => Err(format!("BOD_MERGE_BLOCKED:{reason:?}")),
        BoundMergeOutcome::Claimed
        | BoundMergeOutcome::Queue(_)
        | BoundMergeOutcome::Inspected
        | BoundMergeOutcome::TreeChecked
        | BoundMergeOutcome::HostChecked
        | BoundMergeOutcome::Accepted
        | BoundMergeOutcome::Consumed
        | BoundMergeOutcome::Rebuilt { .. }
        | BoundMergeOutcome::Retired
        | BoundMergeOutcome::RecordedVerification { .. }
        | BoundMergeOutcome::RecordedAcceptance
        | BoundMergeOutcome::PlanRecorded
        | BoundMergeOutcome::Redeemed => Err(
            "入队/认领/双亲检查/树核对/宿主命令/接受/消费/历史撤回/计划登记结果不得走 ref 更新出口"
                .into(),
        ),
    }
}

fn accept_result(
    result: BoundMergeOutcome,
    request: &str,
    version: i64,
    merge: &str,
    correlation: &str,
    json: bool,
) -> Result<String, String> {
    match result {
        BoundMergeOutcome::Accepted => {
            if json {
                Ok(serde_json::json!({
                    "status":"accepted",
                    "state":"verifying",
                    "version":version,
                    "request_id":request,
                    "merge_commit":merge,
                    "accepted":true,
                    "correlation_id":correlation,
                    "git_updated":false,
                    "verified":false
                })
                .to_string())
            } else {
                Ok(format!(
                    "请求 {request}：accepted / verifying，版本 {version}；独立接受已落证，未写验证记录、未消费队列"
                ))
            }
        }
        BoundMergeOutcome::Blocked(reason) => Err(format!("BOD_MERGE_BLOCKED:{reason:?}")),
        BoundMergeOutcome::Claimed
        | BoundMergeOutcome::Queue(_)
        | BoundMergeOutcome::Inspected
        | BoundMergeOutcome::TreeChecked
        | BoundMergeOutcome::HostChecked
        | BoundMergeOutcome::RefUpdated
        | BoundMergeOutcome::Consumed
        | BoundMergeOutcome::Rebuilt { .. }
        | BoundMergeOutcome::Retired
        | BoundMergeOutcome::RecordedVerification { .. }
        | BoundMergeOutcome::RecordedAcceptance
        | BoundMergeOutcome::PlanRecorded
        | BoundMergeOutcome::Redeemed => Err(
            "入队/认领/双亲检查/树核对/宿主命令/ref 更新/消费/历史撤回/计划登记结果不得走接受出口"
                .into(),
        ),
    }
}

fn consume_result(
    result: BoundMergeOutcome,
    request: &str,
    version: i64,
    merge: &str,
    correlation: &str,
    json: bool,
) -> Result<String, String> {
    match result {
        BoundMergeOutcome::Consumed => {
            if json {
                Ok(serde_json::json!({
                    "status":"consumed",
                    "state":"consumed",
                    "version":version + 1,
                    "request_id":request,
                    "merge_commit":merge,
                    "consumed":true,
                    "accepted":true,
                    "correlation_id":correlation,
                    "git_updated":false,
                    "verified":false
                })
                .to_string())
            } else {
                Ok(format!(
                    "请求 {request}：consumed / consumed，版本 {}；已释放 FIFO，未写验证记录或 D5 接受",
                    version + 1
                ))
            }
        }
        BoundMergeOutcome::Blocked(reason) => Err(format!("BOD_MERGE_BLOCKED:{reason:?}")),
        BoundMergeOutcome::Claimed
        | BoundMergeOutcome::Queue(_)
        | BoundMergeOutcome::Inspected
        | BoundMergeOutcome::TreeChecked
        | BoundMergeOutcome::HostChecked
        | BoundMergeOutcome::RefUpdated
        | BoundMergeOutcome::Accepted
        | BoundMergeOutcome::Rebuilt { .. }
        | BoundMergeOutcome::Retired
        | BoundMergeOutcome::RecordedVerification { .. }
        | BoundMergeOutcome::RecordedAcceptance
        | BoundMergeOutcome::PlanRecorded
        | BoundMergeOutcome::Redeemed => Err(
            "入队/认领/双亲检查/树核对/宿主命令/ref 更新/接受/重建/历史撤回/计划登记结果不得走消费出口"
                .into(),
        ),
    }
}

fn rebuild_result(
    result: BoundMergeOutcome,
    request: &str,
    version: i64,
    new_request: &str,
    correlation: &str,
    json: bool,
) -> Result<String, String> {
    match result {
        BoundMergeOutcome::Rebuilt {
            merge_commit,
            new_request: stored,
        } => {
            if stored != new_request {
                return Err("重建结果的新请求与参数不一致".into());
            }
            if json {
                Ok(serde_json::json!({
                    "status":"rebuilt",
                    "state":"queued",
                    "version":1,
                    "request_id":new_request,
                    "source_request":request,
                    "source_version":version,
                    "merge_commit":merge_commit,
                    "rebuilt":true,
                    "correlation_id":correlation,
                    "git_updated":false,
                    "verified":false,
                    "accepted":false
                })
                .to_string())
            } else {
                Ok(format!(
                    "请求 {request}：rebuilt → {new_request} / queued，版本 1；已释放旧占用并构造合并提交，未更新 Git ref、未验证、未接受"
                ))
            }
        }
        BoundMergeOutcome::Blocked(reason) => Err(format!("BOD_MERGE_BLOCKED:{reason:?}")),
        BoundMergeOutcome::Claimed
        | BoundMergeOutcome::Queue(_)
        | BoundMergeOutcome::Inspected
        | BoundMergeOutcome::TreeChecked
        | BoundMergeOutcome::HostChecked
        | BoundMergeOutcome::RefUpdated
        | BoundMergeOutcome::Accepted
        | BoundMergeOutcome::Consumed
        | BoundMergeOutcome::Retired
        | BoundMergeOutcome::RecordedVerification { .. }
        | BoundMergeOutcome::RecordedAcceptance
        | BoundMergeOutcome::PlanRecorded
        | BoundMergeOutcome::Redeemed => Err(
            "入队/认领/双亲检查/树核对/宿主命令/ref 更新/接受/消费/历史撤回/计划登记结果不得走重建出口"
                .into(),
        ),
    }
}

fn retire_result(
    result: BoundMergeOutcome,
    request: &str,
    version: i64,
    correlation: &str,
    json: bool,
) -> Result<String, String> {
    match result {
        BoundMergeOutcome::Retired => {
            if json {
                Ok(serde_json::json!({
                    "status":"retired",
                    "state":"rejected",
                    "version":version + 1,
                    "request_id":request,
                    "retired":true,
                    "correlation_id":correlation,
                    "git_updated":false,
                    "verified":false,
                    "accepted":false
                })
                .to_string())
            } else {
                Ok(format!(
                    "请求 {request}：retired / rejected，版本 {}；已撤回无绑定占用，未验证、未接受、未更新 Git ref",
                    version + 1
                ))
            }
        }
        BoundMergeOutcome::Blocked(reason) => Err(format!("BOD_MERGE_BLOCKED:{reason:?}")),
        BoundMergeOutcome::Claimed
        | BoundMergeOutcome::Queue(_)
        | BoundMergeOutcome::Inspected
        | BoundMergeOutcome::TreeChecked
        | BoundMergeOutcome::HostChecked
        | BoundMergeOutcome::RefUpdated
        | BoundMergeOutcome::Accepted
        | BoundMergeOutcome::Consumed
        | BoundMergeOutcome::Rebuilt { .. }
        | BoundMergeOutcome::RecordedVerification { .. }
        | BoundMergeOutcome::RecordedAcceptance
        | BoundMergeOutcome::PlanRecorded
        | BoundMergeOutcome::Redeemed => Err(
            "入队/认领/双亲检查/树核对/宿主命令/ref 更新/接受/消费/重建/计划登记结果不得走历史撤回出口"
                .into(),
        ),
    }
}

fn plan_recorded_result(
    result: BoundMergeOutcome,
    revision_id: &str,
    correlation: &str,
    json: bool,
) -> Result<String, String> {
    match result {
        BoundMergeOutcome::PlanRecorded => {
            if json {
                Ok(serde_json::json!({
                    "status":"plan_recorded",
                    "revision_id":revision_id,
                    "correlation_id":correlation,
                    "git_updated":false,
                    "verified":false,
                    "accepted":false
                })
                .to_string())
            } else {
                Ok(format!(
                    "计划 {revision_id}：plan_recorded；仅登记已形成修订，未入队、未验证、未接受、未更新 Git ref"
                ))
            }
        }
        BoundMergeOutcome::Blocked(reason) => Err(format!("BOD_MERGE_BLOCKED:{reason:?}")),
        BoundMergeOutcome::Claimed
        | BoundMergeOutcome::Queue(_)
        | BoundMergeOutcome::Inspected
        | BoundMergeOutcome::TreeChecked
        | BoundMergeOutcome::HostChecked
        | BoundMergeOutcome::RefUpdated
        | BoundMergeOutcome::Accepted
        | BoundMergeOutcome::Consumed
        | BoundMergeOutcome::Rebuilt { .. }
        | BoundMergeOutcome::RecordedVerification { .. }
        | BoundMergeOutcome::RecordedAcceptance
        | BoundMergeOutcome::Retired
        | BoundMergeOutcome::Redeemed => Err(
            "入队/认领/双亲检查/树核对/宿主命令/ref 更新/接受/消费/重建/历史撤回/验证记录结果不得走计划登记出口"
                .into(),
        ),
    }
}

fn planned_queue_result(
    result: BoundMergeOutcome,
    input: PlannedMergeInput<'_>,
    candidate_head: Option<&str>,
    correlation: &str,
    json: bool,
) -> Result<String, String> {
    let PlannedMergeInput {
        request,
        plan_revision_id: plan,
        package_id: package,
        candidate_revision,
        ..
    } = input;
    let (status, state, version) = match result {
        BoundMergeOutcome::Queue(MergeEnqueueOutcome::Queued) => {
            ("queued", "queued".to_string(), 1)
        }
        BoundMergeOutcome::Queue(MergeEnqueueOutcome::Replay { state, version }) => {
            ("replay", state, version)
        }
        BoundMergeOutcome::Queue(MergeEnqueueOutcome::IdempotencyConflict) => {
            return Err("BOD_MERGE_IDEMPOTENCY_CONFLICT".into());
        }
        BoundMergeOutcome::Queue(MergeEnqueueOutcome::InvalidClaim) => {
            return Err("BOD_MERGE_INVALID_CLAIM".into());
        }
        BoundMergeOutcome::Queue(MergeEnqueueOutcome::Conflict { .. }) => {
            return Err("BOD_MERGE_SHARED_CONFLICT".into());
        }
        BoundMergeOutcome::Blocked(reason) => return Err(format!("BOD_MERGE_BLOCKED:{reason:?}")),
        BoundMergeOutcome::Claimed
        | BoundMergeOutcome::Inspected
        | BoundMergeOutcome::TreeChecked
        | BoundMergeOutcome::HostChecked
        | BoundMergeOutcome::RefUpdated
        | BoundMergeOutcome::Accepted
        | BoundMergeOutcome::Consumed
        | BoundMergeOutcome::Rebuilt { .. }
        | BoundMergeOutcome::Retired
        | BoundMergeOutcome::RecordedVerification { .. }
        | BoundMergeOutcome::RecordedAcceptance
        | BoundMergeOutcome::PlanRecorded
        | BoundMergeOutcome::Redeemed => {
            return Err("认领/检查/更新/接受/消费/撤回/计划登记结果不得走计划入队出口".into());
        }
    };
    let candidate_head = candidate_head.ok_or("缺少派生候选提交")?;
    if json {
        Ok(serde_json::json!({
            "status":status,
            "state":state,
            "version":version,
            "request_id":request,
            "plan_revision":plan,
            "package_id":package,
            "candidate_revision":candidate_revision,
            "candidate_head":candidate_head,
            "correlation_id":correlation,
            "git_updated":false,
            "verified":false,
            "accepted":false
        })
        .to_string())
    } else {
        Ok(format!(
            "请求 {request}：{status} / {state}，版本 {version}；候选 {candidate_head} 来自计划 {plan} / {package}，未验证、未接受、未更新 Git ref"
        ))
    }
}
