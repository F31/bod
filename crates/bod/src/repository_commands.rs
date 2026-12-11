//! 本机 CLI 的仓库命令：参数解析后交给宿主，不再打开业务库（ADR-0011）。
//!
//! 17 个操作全部经 `POST /api/v1/repository-commands`；检查命令也写不可变检查行，
//! 所以没有本地只读例外。仓库观察、CAS、幂等和授权都在宿主。
use crate::tracking_writes::{post_to_host, refuse_write_flag};
use bod_app::repository_host::{CheckRequest, ClaimRequest, PlanRequest, RepositoryCommandRequest};
use std::collections::BTreeMap;
use std::path::PathBuf;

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

pub(super) fn run(args: &[String]) -> Result<String, String> {
    let (operation, flags) = args.split_first().ok_or_else(|| {
        "需要 repository register/revoke/enqueue/claim/inspect/tree-check/host-check/\
         record-verification/record-acceptance/redeem/update-ref/accept/consume/rebuild/\
         retire-unbound/record-plan/enqueue-plan"
            .to_string()
    })?;
    if !OPERATIONS.contains(&operation.as_str()) {
        return Err(
            "BOD_REPOSITORY_UNKNOWN_OPERATION：仅支持 register/revoke/enqueue/claim/\
                    inspect/tree-check/host-check/record-verification/record-acceptance/redeem/\
                    update-ref/accept/consume/rebuild/retire-unbound/record-plan/enqueue-plan"
                .to_string(),
        );
    }
    let mut values: BTreeMap<&str, String> = BTreeMap::new();
    let mut descriptor: Option<PathBuf> = None;
    let mut json = false;
    let mut index = 0;
    while index < flags.len() {
        let flag = flags[index].as_str();
        if flag == "--json" {
            if json {
                return Err("参数重复：--json".to_string());
            }
            json = true;
            index += 1;
            continue;
        }
        if flag == "--descriptor" {
            if descriptor.is_some() {
                return Err("参数重复：--descriptor".to_string());
            }
            descriptor = Some(PathBuf::from(value(flags, index, flag)?));
            index += 2;
            continue;
        }
        if matches!(flag, "--db" | "--company" | "--as") {
            return Err(refuse_write_flag(&format!("repository {operation}"), flag));
        }
        if !known_flag(operation, flag) {
            return Err(format!("不支持或重复的参数 {flag}"));
        }
        let found = value(flags, index, flag)?;
        if values.insert(flag, found).is_some() {
            return Err(format!("参数重复：{flag}"));
        }
        index += 2;
    }

    let required = |name| {
        values
            .get(name)
            .cloned()
            .ok_or_else(|| format!("需要 {name}"))
    };
    let mut request = RepositoryCommandRequest {
        operation: operation.clone(),
        project_id: required("--project")?,
        repository_id: required("--repository-id")?,
        json,
        ..Default::default()
    };
    request.path = values.get("--path").cloned();
    request.correlation_id = values.get("--correlation").cloned();
    request.request_id = values.get("--request").cloned();
    request.target_ref = values.get("--target-ref").cloned();
    request.candidate_head = values.get("--candidate").cloned();
    request.base_target = values.get("--base-target").cloned();
    request.target_head = values.get("--target-head").cloned();
    request.merge_commit = values.get("--merge").cloned();
    request.new_request = values.get("--new-request").cloned();
    request.reason = values.get("--reason").cloned();
    request.package_id = values.get("--package").cloned();
    request.candidate_revision = values.get("--candidate-revision").cloned();
    request.plan_revision_id = values.get("--plan").cloned();
    request.claims = values
        .get("--claims")
        .map(|path| {
            read_json(path, "共享声明", |bytes| {
                serde_json::from_slice::<Vec<ClaimRequest>>(bytes)
                    .map_err(|err| format!("共享声明 JSON 错误：{err}"))
            })
        })
        .transpose()?;
    request.checks = values
        .get("--checks")
        .map(|path| {
            read_json(path, "宿主命令", |bytes| {
                serde_json::from_slice::<Vec<CheckRequest>>(bytes)
                    .map_err(|err| format!("宿主命令 JSON 错误：{err}"))
            })
        })
        .transpose()?;
    request.plan = values
        .get("--file")
        .map(|path| {
            read_json(path, "计划修订", |bytes| {
                serde_json::from_slice::<PlanRequest>(bytes)
                    .map_err(|err| format!("计划修订 JSON 错误：{err}"))
            })
        })
        .transpose()?;
    request.expected_version = values
        .get("--version")
        .map(|raw| {
            raw.parse::<i64>()
                .ok()
                .filter(|n| *n > 0)
                .ok_or_else(|| "--version 必须为正整数".to_string())
        })
        .transpose()?;
    request.timeout_ms = values
        .get("--timeout-ms")
        .map(|raw| {
            raw.parse::<u64>()
                .ok()
                .filter(|n| (1..=60_000).contains(n))
                .ok_or_else(|| "--timeout-ms 必须为 1 到 60000 的整数".to_string())
        })
        .transpose()?;

    let payload = serde_json::to_value(&request).map_err(|err| format!("序列化失败：{err}"))?;
    let (_, status, text) = post_to_host(descriptor, "/api/v1/repository-commands", &payload)?;
    if status != 200 {
        let parsed: serde_json::Value =
            serde_json::from_str(&text).unwrap_or(serde_json::Value::Null);
        let code = parsed["error"]
            .as_str()
            .unwrap_or("BOD_REPOSITORY_REJECTED");
        let message = parsed["message"].as_str().unwrap_or("");
        return Err(if message.is_empty() {
            code.to_string()
        } else {
            format!("{code}：{message}")
        });
    }
    let parsed: serde_json::Value =
        serde_json::from_str(&text).map_err(|err| format!("宿主回包不是 JSON：{err}"))?;
    parsed["output"]
        .as_str()
        .map(str::to_string)
        .ok_or_else(|| "宿主回包缺少 output".to_string())
}

fn known_flag(operation: &str, flag: &str) -> bool {
    if matches!(flag, "--project" | "--repository-id" | "--correlation") {
        return true;
    }
    if flag == "--path" {
        return !matches!(operation, "revoke" | "retire-unbound" | "record-plan");
    }
    match operation {
        "enqueue" => matches!(
            flag,
            "--request" | "--target-ref" | "--candidate" | "--base-target" | "--claims"
        ),
        "claim" => matches!(flag, "--request" | "--version" | "--target-head"),
        "inspect" | "tree-check" | "update-ref" | "accept" | "consume" | "record-acceptance"
        | "redeem" => matches!(flag, "--request" | "--version" | "--merge"),
        "host-check" | "record-verification" => matches!(
            flag,
            "--request" | "--version" | "--merge" | "--checks" | "--timeout-ms"
        ),
        "retire-unbound" => matches!(flag, "--request" | "--version" | "--reason"),
        "rebuild" => matches!(flag, "--request" | "--version" | "--new-request"),
        "record-plan" => flag == "--file",
        "enqueue-plan" => matches!(
            flag,
            "--request"
                | "--target-ref"
                | "--base-target"
                | "--plan"
                | "--package"
                | "--candidate-revision"
        ),
        _ => false,
    }
}

fn value(flags: &[String], index: usize, flag: &str) -> Result<String, String> {
    flags
        .get(index + 1)
        .cloned()
        .filter(|value| !value.starts_with("--") && !value.trim().is_empty())
        .ok_or_else(|| format!("{flag} 缺少非空值"))
}

fn read_json<T>(
    path: &str,
    label: &str,
    parse: impl FnOnce(&[u8]) -> Result<T, String>,
) -> Result<T, String> {
    let bytes = std::fs::read(path).map_err(|err| format!("无法读取{label}：{err}"))?;
    if bytes.len() > 1_048_576 {
        return Err(format!("{label}超过 1 MiB"));
    }
    parse(&bytes)
}
