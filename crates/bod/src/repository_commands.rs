//! P3 本机 CLI 登记/撤销与 expected-old 更新；沿用 ADR-0009-B 的写者归属。
use bod_app::cas::CasStore;
use bod_app::collaboration_plan::{PlanItem, PlanRevision};
use bod_app::config::BodConfig;
use bod_app::delivery_verification::VerificationCheckSpec;
use bod_app::domain::{DomainId, Scope};
use bod_app::repository_identity::RepositoryObservation;
use bod_app::store::SqliteStore;
use bod_app::store::merge_binding::{
    BoundMergeOutcome, PlannedMergeInput, RebuildMergeInput, RecordMergeVerificationInput,
};
use bod_app::store::merge_queue::{MergeEnqueueOutcome, MergeQueueInput};
use bod_app::store::repository::{RepositoryCommand, RepositoryMutation};
use bod_app::workspace_safety::{SharedClaim, SharedKind};
use std::collections::BTreeMap;
use std::path::Path;

pub(super) fn run(args: &[String]) -> Result<String, String> {
    let (operation, flags) = args.split_first().ok_or(
        "需要 repository register/revoke/enqueue/claim/inspect/tree-check/host-check/record-verification/record-acceptance/redeem/update-ref/accept/consume/rebuild/retire-unbound/record-plan/enqueue-plan",
    )?;
    if !matches!(
        operation.as_str(),
        "register"
            | "revoke"
            | "enqueue"
            | "claim"
            | "inspect"
            | "tree-check"
            | "host-check"
            | "record-verification"
            | "record-acceptance"
            | "redeem"
            | "update-ref"
            | "accept"
            | "consume"
            | "rebuild"
            | "retire-unbound"
            | "record-plan"
            | "enqueue-plan"
    ) {
        return Err(
            "仅支持 repository register/revoke/enqueue/claim/inspect/tree-check/host-check/record-verification/record-acceptance/redeem/update-ref/accept/consume/rebuild/retire-unbound/record-plan/enqueue-plan；rebuild 只重建目标已前进的绑定项".into(),
        );
    }
    let mut values = BTreeMap::new();
    let mut json = false;
    let mut index = 0;
    while index < flags.len() {
        let flag = flags[index].as_str();
        if flag == "--json" && !json {
            json = true;
            index += 1;
            continue;
        }
        let known = matches!(
            flag,
            "--db" | "--company" | "--project" | "--repository-id" | "--correlation"
        ) || (flag == "--path"
            && operation != "revoke"
            && operation != "retire-unbound"
            && operation != "record-plan")
            || (operation == "enqueue"
                && matches!(
                    flag,
                    "--request" | "--target-ref" | "--candidate" | "--base-target" | "--claims"
                ))
            || (operation == "record-plan" && flag == "--file")
            || (operation == "enqueue-plan"
                && matches!(
                    flag,
                    "--request"
                        | "--target-ref"
                        | "--base-target"
                        | "--plan"
                        | "--package"
                        | "--candidate-revision"
                ))
            || (operation == "claim"
                && matches!(flag, "--request" | "--version" | "--target-head"))
            || (matches!(
                operation.as_str(),
                "inspect"
                    | "tree-check"
                    | "update-ref"
                    | "accept"
                    | "consume"
                    | "record-acceptance"
                    | "redeem"
            ) && matches!(flag, "--request" | "--version" | "--merge"))
            || ((operation == "host-check" || operation == "record-verification")
                && matches!(
                    flag,
                    "--request" | "--version" | "--merge" | "--checks" | "--timeout-ms"
                ))
            || (operation == "retire-unbound"
                && matches!(flag, "--request" | "--version" | "--reason"))
            || (operation == "rebuild"
                && matches!(flag, "--request" | "--version" | "--new-request"));
        if !known {
            return Err(format!("不支持或重复的参数 {flag}"));
        }
        let value = flags
            .get(index + 1)
            .filter(|s| !s.starts_with("--") && !s.trim().is_empty())
            .ok_or_else(|| format!("{flag} 缺少非空值"))?;
        if values.insert(flag, value.as_str()).is_some() {
            return Err(format!("参数重复：{flag}"));
        }
        index += 2;
    }
    let required = |name| {
        values
            .get(name)
            .copied()
            .ok_or_else(|| format!("需要 {name}"))
    };
    let db = required("--db")?;
    let scope = Scope {
        company_id: DomainId::new(required("--company")?),
        project_id: Some(DomainId::new(required("--project")?)),
        issue_id: None,
    };
    let repository = required("--repository-id")?;
    let queue_input = if operation == "enqueue" {
        Some((
            MergeQueueInput {
                company_id: scope.company_id.as_str().into(),
                repository_id: repository.into(),
                request_id: required("--request")?.into(),
                target_ref: required("--target-ref")?.into(),
                candidate_head: required("--candidate")?.into(),
                base_target: required("--base-target")?.into(),
            },
            read_claims(required("--claims")?)?,
        ))
    } else {
        None
    };
    let claim = if operation == "claim" {
        let version = required("--version")?
            .parse::<i64>()
            .ok()
            .filter(|n| *n > 0)
            .ok_or("--version 必须为正整数")?;
        Some((required("--request")?, version, required("--target-head")?))
    } else {
        None
    };
    let inspect = if operation == "inspect"
        || operation == "tree-check"
        || operation == "update-ref"
        || operation == "accept"
        || operation == "consume"
        || operation == "record-acceptance"
        || operation == "redeem"
    {
        let version = required("--version")?
            .parse::<i64>()
            .ok()
            .filter(|n| *n > 0)
            .ok_or("--version 必须为正整数")?;
        Some((required("--request")?, version, required("--merge")?))
    } else {
        None
    };
    let retire = if operation == "retire-unbound" {
        let version = required("--version")?
            .parse::<i64>()
            .ok()
            .filter(|n| *n > 0)
            .ok_or("--version 必须为正整数")?;
        Some((required("--request")?, version, required("--reason")?))
    } else {
        None
    };
    let record_plan = if operation == "record-plan" {
        Some(read_plan(required("--file")?)?)
    } else {
        None
    };
    let enqueue_plan = if operation == "enqueue-plan" {
        Some((
            required("--request")?,
            required("--target-ref")?,
            required("--base-target")?,
            required("--plan")?,
            required("--package")?,
            required("--candidate-revision")?,
        ))
    } else {
        None
    };
    let rebuild = if operation == "rebuild" {
        let version = required("--version")?
            .parse::<i64>()
            .ok()
            .filter(|n| *n > 0)
            .ok_or("--version 必须为正整数")?;
        Some((required("--request")?, version, required("--new-request")?))
    } else {
        None
    };
    let host_check = if operation == "host-check" || operation == "record-verification" {
        let version = required("--version")?
            .parse::<i64>()
            .ok()
            .filter(|n| *n > 0)
            .ok_or("--version 必须为正整数")?;
        let timeout = values
            .get("--timeout-ms")
            .map(|s| {
                s.parse::<u64>()
                    .ok()
                    .filter(|n| (1..=60_000).contains(n))
                    .ok_or("--timeout-ms 必须为 1 到 60000 的整数")
            })
            .transpose()?
            .unwrap_or(10_000);
        Some((
            required("--request")?,
            version,
            required("--merge")?,
            read_checks(required("--checks")?)?,
            timeout,
        ))
    } else {
        None
    };
    // 解析完全部参数后再触碰现场；主体沿用本机账户，不接受 --as 自报。
    let path =
        if operation != "revoke" && operation != "retire-unbound" && operation != "record-plan" {
            Some(required("--path")?)
        } else {
            None
        };
    let actor = super::cli_principal()?;
    if !Path::new(db).is_file() {
        return Err("BOD_DB_NOT_FOUND：需要已存在的宿主库；不自动建库或授予权限".into());
    }
    let observation = path
        .map(|p| RepositoryObservation::capture(Path::new(p)))
        .transpose()
        .map_err(|e| format!("BOD_REPOSITORY_UNAVAILABLE：{e}"))?;
    let mut store =
        SqliteStore::open(Path::new(db), &BodConfig::default()).map_err(|e| e.to_string())?;
    let now = super::now_ms();
    let at = bod_app::conformance_report::utc_stamp(now);
    let correlation = values
        .get("--correlation")
        .map(|s| s.to_string())
        .unwrap_or_else(|| format!("repository-{operation}-{}-{now}", std::process::id()));
    let command = RepositoryCommand {
        scope: &scope,
        repository_id: repository,
        actor: &actor,
        correlation_id: &correlation,
        at: &at,
        at_ms: now,
    };
    if let Some((item, claims)) = queue_input {
        let result = store
            .enqueue_registered_merge(
                &command,
                &item,
                &claims,
                observation.as_ref().ok_or("缺少目录观察")?,
            )
            .map_err(|e| e.to_string())?;
        return queue_result(result, &item.request_id, None, &correlation, json);
    }
    if let Some((request, version, target)) = claim {
        let result = store
            .claim_registered_merge(
                &command,
                request,
                version,
                target,
                observation.as_ref().ok_or("缺少目录观察")?,
            )
            .map_err(|e| e.to_string())?;
        return queue_result(result, request, Some(version), &correlation, json);
    }
    if let Some((request, version, merge)) = inspect {
        let observed = observation.as_ref().ok_or("缺少目录观察")?;
        let result = if operation == "tree-check" {
            store.check_claimed_merge_tree(&command, request, version, merge, observed)
        } else if operation == "update-ref" {
            store.update_claimed_merge_ref(&command, request, version, merge, observed)
        } else if operation == "accept" {
            store.accept_claimed_merge(&command, request, version, merge, observed)
        } else if operation == "consume" {
            store.consume_claimed_merge(&command, request, version, merge, observed)
        } else if operation == "record-acceptance" {
            store.record_claimed_merge_acceptance(&command, request, version, merge, observed)
        } else if operation == "redeem" {
            store.redeem_claimed_merge_ticket(&command, request, version, merge, observed)
        } else {
            store.inspect_claimed_merge(&command, request, version, merge, observed)
        }
        .map_err(|e| e.to_string())?;
        return if operation == "tree-check" {
            tree_check_result(result, request, version, merge, &correlation, json)
        } else if operation == "update-ref" {
            update_ref_result(result, request, version, merge, &correlation, json)
        } else if operation == "accept" {
            accept_result(result, request, version, merge, &correlation, json)
        } else if operation == "consume" {
            consume_result(result, request, version, merge, &correlation, json)
        } else if operation == "record-acceptance" {
            record_acceptance_result(result, request, version, merge, &correlation, json)
        } else if operation == "redeem" {
            redeem_result(result, request, version, merge, &correlation, json)
        } else {
            inspect_result(result, request, version, merge, &correlation, json)
        };
    }
    if let Some((request, version, new_request)) = rebuild {
        let result = store
            .rebuild_stale_merge(
                &command,
                RebuildMergeInput {
                    request,
                    expected_version: version,
                    new_request,
                },
                observation.as_ref().ok_or("缺少目录观察")?,
            )
            .map_err(|e| e.to_string())?;
        return rebuild_result(result, request, version, new_request, &correlation, json);
    }
    if let Some((request, version, merge, checks, timeout)) = host_check {
        let observed = observation.as_ref().ok_or("缺少目录观察")?;
        if operation == "record-verification" {
            let cas_root = Path::new(db).parent().unwrap_or(Path::new(".")).join("cas");
            let cas = CasStore::open(&cas_root).map_err(|e| format!("CAS 初始化失败：{e}"))?;
            let result = store
                .record_claimed_merge_verification(
                    &command,
                    RecordMergeVerificationInput {
                        request,
                        expected_version: version,
                        merge_commit: merge,
                        checks: &checks,
                        timeout_ms: timeout,
                    },
                    &cas,
                    observed,
                )
                .map_err(|e| e.to_string())?;
            return record_verification_result(result, request, version, merge, &correlation, json);
        }
        let result = store
            .verify_claimed_merge_host(
                &command, request, version, merge, &checks, timeout, observed,
            )
            .map_err(|e| e.to_string())?;
        return host_check_result(result, request, version, merge, &correlation, json);
    }
    if let Some((request, version, reason)) = retire {
        let result = store
            .retire_unbound_merge(&command, request, version, reason)
            .map_err(|e| e.to_string())?;
        return retire_result(result, request, version, &correlation, json);
    }
    if let Some(plan) = record_plan {
        let revision = PlanRevision {
            accepted_by: actor.id.as_str().into(),
            accepted_at_ms: now,
            ..plan
        };
        let result = store
            .record_plan_revision(&command, &revision)
            .map_err(|e| e.to_string())?;
        return plan_recorded_result(result, &revision.revision_id, &correlation, json);
    }
    if let Some((request, target_ref, base_target, plan, package, candidate_revision)) =
        enqueue_plan
    {
        let input = PlannedMergeInput {
            request,
            target_ref,
            base_target,
            plan_revision_id: plan,
            package_id: package,
            candidate_revision,
        };
        let result = store
            .enqueue_planned_merge(&command, input, observation.as_ref().ok_or("缺少目录观察")?)
            .map_err(|e| e.to_string())?;
        let candidate_head = store
            .merge_queue_item(scope.company_id.as_str(), request)
            .map_err(|e| e.to_string())?
            .map(|item| item.input.candidate_head);
        return planned_queue_result(result, input, candidate_head.as_deref(), &correlation, json);
    }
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
            return Err("BOD_REPOSITORY_DENIED：需要当前项目成员资格与 ManageScope 授权".into());
        }
        RepositoryMutation::InvalidScope => return Err("BOD_REPOSITORY_INVALID_SCOPE".into()),
        RepositoryMutation::IdentityConflict => {
            return Err("BOD_REPOSITORY_IDENTITY_CONFLICT".into());
        }
        RepositoryMutation::NotRegistered => return Err("BOD_REPOSITORY_NOT_REGISTERED".into()),
        RepositoryMutation::AlreadyRevoked => return Err("BOD_REPOSITORY_REVOKED".into()),
    };
    if json {
        Ok(serde_json::json!({"status":status,"repository_id":repository,"correlation_id":correlation,"git_updated":false}).to_string())
    } else {
        Ok(format!(
            "仓库 {repository}：{status}；仅登记/撤销，未更新 Git ref"
        ))
    }
}

fn read_json_file(path: &str, label: &str) -> Result<serde_json::Value, String> {
    use std::io::Read;
    let file = std::fs::File::open(path).map_err(|e| format!("无法读取{label}：{e}"))?;
    let mut bytes = Vec::new();
    file.take(1_048_577)
        .read_to_end(&mut bytes)
        .map_err(|e| e.to_string())?;
    if bytes.len() > 1_048_576 {
        return Err(format!("{label}超过 1 MiB"));
    }
    serde_json::from_slice(&bytes).map_err(|e| format!("{label} JSON 错误：{e}"))
}

fn read_claim_object(value: &serde_json::Value) -> Result<SharedClaim, String> {
    let obj = value.as_object().ok_or("每条声明必须为对象")?;
    if obj
        .keys()
        .any(|k| !matches!(k.as_str(), "kind" | "value" | "attempt" | "note"))
    {
        return Err("共享声明包含未知字段".into());
    }
    let text = |key| {
        obj.get(key)
            .and_then(|v| v.as_str())
            .filter(|s| !s.trim().is_empty())
            .ok_or_else(|| format!("声明缺少非空 {key}"))
    };
    let kind = match text("kind")? {
        "migration" => SharedKind::Migration,
        "api-schema" => SharedKind::ApiSchema,
        "public-type" => SharedKind::PublicType,
        "event-schema" => SharedKind::EventSchema,
        "root-dependency" => SharedKind::RootDependency,
        "openspec" => SharedKind::OpenSpec,
        _ => return Err("未知共享声明 kind".into()),
    };
    let mut claim = SharedClaim::new(kind, text("value")?, text("attempt")?);
    if let Some(note) = obj.get("note") {
        claim.note = note.as_str().ok_or("note 必须为字符串")?.into();
    }
    Ok(claim)
}

fn read_claims(path: &str) -> Result<Vec<SharedClaim>, String> {
    let value = read_json_file(path, "共享声明")?;
    value
        .as_array()
        .ok_or("共享声明必须为数组；无声明须显式提供 []")?
        .iter()
        .map(read_claim_object)
        .collect()
}

fn read_plan(path: &str) -> Result<PlanRevision, String> {
    let value = read_json_file(path, "计划修订")?;
    let obj = value.as_object().ok_or("计划修订必须为对象")?;
    if obj
        .keys()
        .any(|k| !matches!(k.as_str(), "revision_id" | "inputs_digest" | "items"))
    {
        return Err("计划修订包含未知字段".into());
    }
    let text = |key| {
        obj.get(key)
            .and_then(|v| v.as_str())
            .filter(|s| !s.trim().is_empty())
            .ok_or_else(|| format!("计划修订缺少非空 {key}"))
    };
    let items = obj
        .get("items")
        .and_then(|v| v.as_array())
        .ok_or("计划修订 items 必须为数组")?;
    if items.is_empty() {
        return Err("计划修订 items 不能为空".into());
    }
    let items = items
        .iter()
        .map(|item| -> Result<PlanItem, String> {
            let item = item.as_object().ok_or("计划项必须为对象".to_string())?;
            if item
                .keys()
                .any(|k| !matches!(k.as_str(), "package_id" | "assignee" | "claims"))
            {
                return Err("计划项包含未知字段".into());
            }
            let text = |key| {
                item.get(key)
                    .and_then(|v| v.as_str())
                    .filter(|s| !s.trim().is_empty())
                    .ok_or_else(|| format!("计划项缺少非空 {key}"))
            };
            let claims = item
                .get("claims")
                .and_then(|v| v.as_array())
                .ok_or("计划项 claims 必须为数组；无声明须显式提供 []".to_string())?
                .iter()
                .map(read_claim_object)
                .collect::<Result<Vec<_>, _>>()?;
            Ok(PlanItem {
                package_id: text("package_id")?.into(),
                requirements: Vec::new(),
                assignee: text("assignee")?.into(),
                claims,
            })
        })
        .collect::<Result<Vec<_>, _>>()?;
    Ok(PlanRevision {
        revision_id: text("revision_id")?.into(),
        inputs_digest: text("inputs_digest")?.into(),
        items,
        accepted_by: String::new(),
        accepted_at_ms: 0,
    })
}

fn read_checks(path: &str) -> Result<Vec<VerificationCheckSpec>, String> {
    use std::io::Read;
    let file = std::fs::File::open(path).map_err(|e| format!("无法读取宿主命令：{e}"))?;
    let mut bytes = Vec::new();
    file.take(1_048_577)
        .read_to_end(&mut bytes)
        .map_err(|e| e.to_string())?;
    if bytes.len() > 1_048_576 {
        return Err("宿主命令超过 1 MiB".into());
    }
    let value: serde_json::Value =
        serde_json::from_slice(&bytes).map_err(|e| format!("宿主命令 JSON 错误：{e}"))?;
    let items = value.as_array().ok_or("宿主命令必须为数组")?;
    if !(1..=8).contains(&items.len()) {
        return Err("宿主命令须为 1 到 8 条".into());
    }
    items
        .iter()
        .map(|v| {
            let obj = v.as_object().ok_or("每条宿主命令必须为对象")?;
            if obj.keys().any(|k| !matches!(k.as_str(), "label" | "argv")) {
                return Err("宿主命令包含未知字段".into());
            }
            let label = obj
                .get("label")
                .and_then(|v| v.as_str())
                .filter(|s| !s.trim().is_empty())
                .ok_or("宿主命令缺少非空 label")?;
            let argv = obj
                .get("argv")
                .and_then(|v| v.as_array())
                .ok_or("宿主命令 argv 必须为数组")?;
            if !(1..=16).contains(&argv.len()) {
                return Err("宿主命令 argv 须为 1 到 16 项".into());
            }
            let argv = argv
                .iter()
                .map(|item| {
                    item.as_str()
                        .filter(|s| !s.is_empty() && s.len() <= 256)
                        .map(str::to_string)
                        .ok_or("宿主命令 argv 项必须为非空字符串")
                })
                .collect::<Result<Vec<_>, _>>()?;
            Ok(VerificationCheckSpec {
                label: label.into(),
                argv,
            })
        })
        .collect()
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
