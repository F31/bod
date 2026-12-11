//! `bod tracking` 写子命令的宿主客户端（切片 1 / 5.1）。
//!
//! 这里的每条命令都是**写**命令：它们各自推进一次交付记录（导入来源、追加关联、
//! 装配草稿、登记发送/分发意图、重验、对账、更正、委任……）。切片 1 之后，写库的
//! 只有本机宿主（ADR-0011），所以这里没有一行 `SqliteStore::open`——第二把写连接
//! 不是被约定禁止，而是不存在。
//!
//! 这一层只做四件事：解析命令行、把请求交给宿主、把回执说成人话、把拒绝码翻成下一步。
//! **业务判定一律留在宿主**：客户端不预判「我是不是成员」「证据是否还新鲜」，
//! 那会产出第二套答案，而两套答案迟早不一致。
//!
//! 与 `member_commands` 的分工：那边管「谁有资格写」，这边管「写了什么」。
//! 两条路径都不接收 `--db`——库由宿主决定，公司由宿主的本机主体解析。

use crate::{USAGE, flag_arg, parse_target};
use bod_app::host_client::HostClient;
use std::fmt::Write as _;
use std::path::PathBuf;

fn usage() -> &'static str {
    crate::USAGE
}

fn arg(flags: &[String], index: usize, name: &str) -> Result<String, String> {
    flags
        .get(index + 1)
        .cloned()
        .filter(|value| !value.trim().is_empty())
        .ok_or_else(|| format!("{name} 需要一个值\n\n{}", usage()))
}

/// 写命令的旧开关拒绝文案。`label` 是完整命令名（如 `tracking import` / `channel register`）：
/// 只说「不支持」会让人以为换个写法还能用，所以每条都给替代动作。
pub(super) fn refuse_write_flag(label: &str, flag: &str) -> String {
    match flag {
        "--db" => format!(
            "{label} 不再直接打开数据库：写库的只有本机宿主。\n\
             先运行 `bod serve --db <库>`，再重跑本命令。宿主描述文件默认 \
             $BOD_HOME/host.endpoint.json，也可以用 --descriptor 指定。"
        ),
        "--company" => format!(
            "{label} 不接受 --company：公司归属由宿主的本机主体解析，\
             命令行上不得自报（请求体里也没有这个字段）"
        ),
        _ => format!(
            "{label} 不接受 --as：主体由宿主所在机器的账户确定，\
             命令行上不得自报"
        ),
    }
}

fn refuse_legacy_flag(command: &str, flag: &str) -> String {
    refuse_write_flag(&format!("tracking {command}"), flag)
}

/// 连宿主 → 发一个 JSON 请求。各写命令共用，免得「没有宿主」的措辞漂成十几份。
pub(super) fn post_to_host(
    descriptor: Option<PathBuf>,
    path: &str,
    payload: &serde_json::Value,
) -> Result<(HostClient, u16, String), String> {
    let descriptor = descriptor.unwrap_or_else(bod_app::host_handshake::default_descriptor_path);
    // 连不上宿主就是「没有可写的一方」，不是「库里有问题」：一个码、一句下一步。
    let client = HostClient::attach(&descriptor, HostClient::DEFAULT_TIMEOUT)
        .map_err(|err| format!("{}（{}）", err.explain(), err.code()))?;
    let body = serde_json::to_string(payload).map_err(|err| format!("序列化失败：{err}"))?;
    let (status, text) = client
        .post_json(path, &body)
        .map_err(|err| format!("{}（{}）", err.explain(), err.code()))?;
    Ok((client, status, text))
}

/// 宿主拒绝体里的稳定码与理由。业务判定在宿主，客户端只负责把码翻成下一步。
fn rejection_fields(body: &str) -> (String, String) {
    let parsed: serde_json::Value = serde_json::from_str(body).unwrap_or(serde_json::Value::Null);
    (
        parsed["error"]
            .as_str()
            .unwrap_or("BOD_HOST_UNEXPECTED")
            .to_string(),
        parsed["reason"].as_str().unwrap_or("").to_string(),
    )
}

fn rejection_message(code: &str, reason: &str, hint: &str) -> String {
    let suffix = if reason.is_empty() {
        String::new()
    } else {
        format!("；{reason}")
    };
    format!("宿主拒绝写入（{code}{suffix}）{hint}")
}

/// 回执解析失败要说清是「回执坏了」而不是「命令失败了」：
/// 前者是宿主与客户端的契约问题，后者是业务拒绝，处置完全不同。
fn unreadable_receipt(body: &str) -> String {
    format!("宿主回执不是合法 JSON（{body}）")
}

/// 拒绝之后再读一次当前版本，只为了把提示写准。
///
/// 不把版本放进 409 的响应体：那要改错误形状，而错误形状是全仓共用的。
/// 也不假装知道——读不到就不写具体数字，让人自己去读。
fn read_tracking_version(client: &HostClient, tracking_id: &str) -> Option<u64> {
    let (status, body) = client
        .get(&format!("/api/v1/delivery-tracking/{tracking_id}"))
        .ok()?;
    if status != 200 {
        return None;
    }
    let parsed: serde_json::Value = serde_json::from_str(&body).ok()?;
    parsed["version"].as_u64()
}

fn host_line(client: &HostClient) -> String {
    format!("宿主 {}（{}）", client.instance_id(), client.address())
}

// ---------------------------------------------------------------------------
// bod tracking import
// ---------------------------------------------------------------------------

/// `bod tracking import`：登记一个外部来源并挂到跟踪项上（P8 7.5.3 第一条）。
///
/// **谁在什么时候跑它**：本机操作者在收到一个外部交付信号之后跑——客户报了一个缺陷、
/// 某个 PR 合进了客户分支——把「这件事发生在哪」变成可跟踪的来源。
///
/// 与读命令相反，它会**写**；但在切片 1 之后写的是宿主，本命令只递请求。
/// 因此 `--db` 被明确拒绝，缺库也不会被「建一个」掩盖：库是宿主那侧的事实。
pub fn import(flags: &[String]) -> Result<String, String> {
    use bod_app::delivery_api::{
        DeliveryImportRequest, DeliveryImportResponse, SourceRef, TargetRef,
    };

    let mut descriptor: Option<PathBuf> = None;
    let mut key: Option<String> = None;
    let mut project: Option<String> = None;
    let mut locator: Option<String> = None;
    let mut connection_id = String::new();
    let mut object_type = String::new();
    let mut provider_object_id: Option<String> = None;
    let mut digest: Option<String> = None;
    let mut targets: Vec<TargetRef> = Vec::new();
    let mut title: Option<String> = None;
    let mut requirement = String::new();
    let mut owner: Option<String> = None;
    let mut correlation: Option<String> = None;
    let mut decided_at: Option<String> = None;
    let mut json = false;
    let mut index = 0;
    while index < flags.len() {
        match flags[index].as_str() {
            "--descriptor" => {
                descriptor = Some(PathBuf::from(arg(flags, index, "--descriptor")?));
                index += 2;
            }
            "--key" => {
                key = Some(arg(flags, index, "--key")?);
                index += 2;
            }
            "--project" => {
                project = Some(arg(flags, index, "--project")?);
                index += 2;
            }
            "--locator" => {
                locator = Some(arg(flags, index, "--locator")?);
                index += 2;
            }
            "--connection" => {
                connection_id = arg(flags, index, "--connection")?;
                index += 2;
            }
            "--object-type" => {
                object_type = arg(flags, index, "--object-type")?;
                index += 2;
            }
            "--provider-object-id" => {
                provider_object_id = Some(arg(flags, index, "--provider-object-id")?);
                index += 2;
            }
            "--digest" => {
                digest = Some(arg(flags, index, "--digest")?);
                index += 2;
            }
            "--target" => {
                targets.push(crate::parse_target(&arg(flags, index, "--target")?)?);
                index += 2;
            }
            "--title" => {
                title = Some(arg(flags, index, "--title")?);
                index += 2;
            }
            "--requirement" => {
                requirement = arg(flags, index, "--requirement")?;
                index += 2;
            }
            "--owner" => {
                owner = Some(arg(flags, index, "--owner")?);
                index += 2;
            }
            "--correlation" => {
                correlation = Some(arg(flags, index, "--correlation")?);
                index += 2;
            }
            "--decided-at" => {
                decided_at = Some(arg(flags, index, "--decided-at")?);
                index += 2;
            }
            "--json" => {
                json = true;
                index += 1;
            }
            flag @ ("--db" | "--company" | "--as") => {
                return Err(refuse_legacy_flag("import", flag));
            }
            other => return Err(format!("tracking import 不支持参数 {other}\n\n{}", usage())),
        }
    }

    let key = key.ok_or_else(|| {
        format!(
            "tracking import 需要 --key <幂等键>（重试要落回同一次导入）\n\n{}",
            usage()
        )
    })?;
    let project =
        project.ok_or_else(|| format!("tracking import 需要 --project <项目>\n\n{}", usage()))?;
    let locator =
        locator.ok_or_else(|| format!("tracking import 需要 --locator <定位>\n\n{}", usage()))?;

    let request = DeliveryImportRequest {
        project_id: project.clone(),
        source: SourceRef {
            connection_id,
            object_type,
            // 只有定位时这里为空：宿主会把它登记成「候选」，等负责人确认成身份。
            object_id: provider_object_id.clone(),
            url: None,
            digest,
            // 命令行没有「来源观察时刻」这个概念，这里留空：给了摘要时，修订的观察时刻
            // 由导入那一刻代填（`import_delivery_source`）。填一个凭空的业务时间才是造假。
            observed_at: String::new(),
        },
        // 导入是「这个来源交付给谁」的一次登记：命令行给了 `--target` 就一并建出目标。
        // 不给也不报错——候选路径不需要目标，而「先导入、之后再 link」仍是合法序列；
        // 但给了就必须落地，否则下一步（草稿）会回 DELIVERY_TARGET_NOT_IN_TRACKING。
        targets,
        acceptance: requirement,
        idempotency_key: key,
        locator: Some(locator.clone()),
        title: title.clone(),
        owner_id: owner.clone(),
        correlation_id: correlation.clone(),
        decided_at: decided_at.clone(),
    };
    let payload = serde_json::to_value(&request).map_err(|err| format!("序列化失败：{err}"))?;
    let (client, status, body) =
        post_to_host(descriptor, "/api/v1/delivery-tracking/imports", &payload)?;
    if status != 200 {
        let (code, reason) = rejection_fields(&body);
        let hint = match code.as_str() {
            "IDEMPOTENCY_KEY_REUSED_WITH_OTHER_PAYLOAD"
            | "IDEMPOTENCY_KEY_REUSED_FOR_OTHER_COMMAND" => {
                "\n同一个幂等键已经用于内容不同的一次导入：被拒的是这条命令，第一条仍在库里。\
                 下一步：要重试原来那次导入就沿用原参数；如果这是一次新导入，换一个 --key。"
                    .to_string()
            }
            "BOD_SCOPE_DENIED" => format!(
                "\n下一步：当前本机账户不是项目 {project} 的成员——导入写的是调用方点名的项目，\
                 没有一条可以藏起来的跟踪项。\
                 由该项目的管理者执行 `bod member add --project {project} --principal <本机账户>` \
                 登记后再导入。"
            ),
            "BOD_NOT_FOUND" | "DELIVERY_TRACKING_NOT_FOUND" => format!(
                "\n下一步：项目 {project} 在该宿主的库里不存在（或当前主体看不到）。\
                 先确认项目 ID，或由管理者先登记项目。"
            ),
            "BOD_API_DENIED" => "\n下一步：宿主没有可用的主体或写端口。用本机账户重新启动 \
                 `bod serve --db <库>`（主体在装配时读取，不接受请求自报）。"
                .to_string(),
            _ => String::new(),
        };
        return Err(rejection_message(&code, &reason, &hint));
    }
    let outcome: DeliveryImportResponse =
        serde_json::from_str(&body).map_err(|_| unreadable_receipt(&body))?;

    if json {
        let mut value =
            serde_json::to_value(&outcome).map_err(|err| format!("序列化失败：{err}"))?;
        if let Some(object) = value.as_object_mut() {
            object.insert("project_id".to_string(), serde_json::json!(project));
            object.insert(
                "host".to_string(),
                serde_json::json!({
                    "instance_id": client.instance_id(),
                    "address": client.address(),
                }),
            );
        }
        let rendered = serde_json::to_string(&value).map_err(|err| format!("序列化失败：{err}"))?;
        return Ok(format!("{rendered}\n"));
    }

    let mut out = String::new();
    let _ = writeln!(out, "{}", host_line(&client));
    let _ = writeln!(out, "项目 {project}  定位 {locator}");
    match (&outcome.tracking_id.is_empty(), &outcome.candidate_id) {
        (false, _) => {
            let _ = writeln!(
                out,
                "跟踪项 {}（{}）",
                outcome.tracking_id,
                if outcome.created_tracking {
                    "新建"
                } else {
                    "已有，未新建"
                }
            );
            let _ = writeln!(
                out,
                "来源 {}（{}）",
                outcome.source_id.as_deref().unwrap_or("—"),
                if outcome.created_source {
                    "新建"
                } else {
                    "已有，未新建"
                }
            );
            // 目标是要人盯的一条：建了几行决定下一步（草稿）能不能装配。
            // 只在真的建了时说，避免「0 个」被当成「没给 --target」的另一种说法。
            if !outcome.created_targets.is_empty() {
                let _ = writeln!(
                    out,
                    "目标 {} 个（新建）：{}",
                    outcome.created_targets.len(),
                    outcome.created_targets.join(", ")
                );
            }
        }
        (true, Some(candidate_id)) => {
            // 只有定位时进候选：它不是身份，也就撑不起结论。这一支必须说清楚，
            // 否则调用方会以为「命令成功 = 已经能跟踪了」。
            let _ = writeln!(
                out,
                "候选 {candidate_id}（{}）：只有定位，还不是来源身份，需负责人确认",
                if outcome.created_candidate {
                    "新建"
                } else {
                    "已有"
                }
            );
        }
        (true, None) => {
            let _ = writeln!(out, "导入完成，但既没有跟踪项也没有候选——这不该发生");
        }
    }
    if outcome.replayed {
        let _ = writeln!(
            out,
            "本次是重放：同一幂等键的载荷已经执行过，没有再次写入。"
        );
    }
    Ok(out)
}

// ---------------------------------------------------------------------------
// bod tracking import-git
// ---------------------------------------------------------------------------

/// `bod tracking import-git`：从已登记仓库读一次真实提交并登记来源身份。
///
/// **它和 `import` 的差别不是输出格式，而是「谁读 Git」**：这条命令从不接受
/// `--commit` / `--digest` —— 对象 ID 与内容摘要必须由宿主从仓库里读出，命令行只是
/// 一个「按这个引用去读」的指示。宿主是本机回环进程，所以 `--path` 指的仍是本机路径。
///
/// 走 `POST /api/v1/workbench/assignments`（`kind=import-git`），与桌面工作台的
/// 「导入已有成果 → Git」是同一条写路由、同一份判定，不是第二套。
pub fn import_git(flags: &[String]) -> Result<String, String> {
    use bod_app::delivery_api::WorkbenchAssignmentResponse;

    let mut descriptor: Option<PathBuf> = None;
    let mut key: Option<String> = None;
    let mut project: Option<String> = None;
    let mut connection: Option<String> = None;
    let mut path: Option<String> = None;
    let mut git_ref: Option<String> = None;
    let mut title: Option<String> = None;
    let mut requirement = String::new();
    let mut owner: Option<String> = None;
    let mut correlation: Option<String> = None;
    let mut decided_at: Option<String> = None;
    let mut json = false;
    let mut index = 0;
    while index < flags.len() {
        match flags[index].as_str() {
            "--descriptor" => {
                descriptor = Some(PathBuf::from(arg(flags, index, "--descriptor")?));
                index += 2;
            }
            "--key" => {
                key = Some(arg(flags, index, "--key")?);
                index += 2;
            }
            "--project" => {
                project = Some(arg(flags, index, "--project")?);
                index += 2;
            }
            "--connection" => {
                connection = Some(arg(flags, index, "--connection")?);
                index += 2;
            }
            "--path" => {
                path = Some(arg(flags, index, "--path")?);
                index += 2;
            }
            "--ref" => {
                git_ref = Some(arg(flags, index, "--ref")?);
                index += 2;
            }
            "--title" => {
                title = Some(arg(flags, index, "--title")?);
                index += 2;
            }
            "--requirement" => {
                requirement = arg(flags, index, "--requirement")?;
                index += 2;
            }
            "--owner" => {
                owner = Some(arg(flags, index, "--owner")?);
                index += 2;
            }
            "--correlation" => {
                correlation = Some(arg(flags, index, "--correlation")?);
                index += 2;
            }
            "--decided-at" => {
                decided_at = Some(arg(flags, index, "--decided-at")?);
                index += 2;
            }
            "--json" => {
                json = true;
                index += 1;
            }
            flag @ ("--db" | "--company" | "--as") => {
                return Err(refuse_legacy_flag("import-git", flag));
            }
            // 这四个不是「不支持」，是「不许由命令行声称」：它们必须来自仓库。
            flag @ ("--commit" | "--digest" | "--object-type" | "--provider-object-id") => {
                return Err(format!(
                    "tracking import-git 不接受 {flag}：提交对象与摘要由宿主从仓库读出，\
                     不能由调用方声称——能声称就能伪造一次「已交付」。"
                ));
            }
            other => {
                return Err(format!(
                    "tracking import-git 不支持参数 {other}\n\n{}",
                    usage()
                ));
            }
        }
    }

    let key = key.ok_or_else(|| {
        format!(
            "tracking import-git 需要 --key <幂等键>（重试要落回同一次导入）\n\n{}",
            usage()
        )
    })?;
    let project = project
        .ok_or_else(|| format!("tracking import-git 需要 --project <项目>\n\n{}", usage()))?;
    let connection = connection.ok_or_else(|| {
        format!(
            "tracking import-git 需要 --connection <已登记仓库>\n\n{}",
            usage()
        )
    })?;
    let path =
        path.ok_or_else(|| format!("tracking import-git 需要 --path <仓库路径>\n\n{}", usage()))?;
    let git_ref =
        git_ref.ok_or_else(|| format!("tracking import-git 需要 --ref <引用>\n\n{}", usage()))?;

    let mut payload = serde_json::json!({
        "kind": "import-git",
        "project_id": project,
        "idempotency_key": key,
        "connection_id": connection,
        "path": path,
        "git_ref": git_ref,
        "acceptance": requirement,
    });
    // 只有真给了才写进请求体：`null` 与「字段缺失」在宿主侧是两件事，
    // 而 `deny_unknown_fields` 之后 `null` 会被当成「明确要空值」。
    if let Some(object) = payload.as_object_mut() {
        for (name, value) in [
            ("title", title),
            ("owner_id", owner),
            ("correlation_id", correlation),
            ("decided_at", decided_at),
        ] {
            if let Some(value) = value {
                object.insert(name.to_string(), serde_json::json!(value));
            }
        }
    }
    let (client, status, body) =
        post_to_host(descriptor, "/api/v1/workbench/assignments", &payload)?;
    if status != 200 {
        let (code, reason) = rejection_fields(&body);
        let hint = match code.as_str() {
            "BOD_SCOPE_DENIED" => format!(
                "\n下一步：当前本机账户不是项目 {project} 的成员——导入写的是调用方点名的项目。\
                 由该项目的管理者执行 `bod member add --project {project} --principal <本机账户>` \
                 登记后再导入。"
            ),
            "BOD_NOT_FOUND" => format!(
                "\n下一步：仓库 {connection} 没有登记在宿主里，或项目 {project} 不存在。\
                 先确认连接 ID 与项目 ID；登记仓库用 `bod repository register`。"
            ),
            "BOD_INVALID_ARGUMENT" => "\n下一步：宿主读不出这个仓库或这个引用——确认 --path \
                 指向一个 Git 工作树/仓库，且 --ref 能在其中解析。"
                .to_string(),
            "BOD_API_DENIED" => "\n下一步：宿主没有可用的主体或写端口。用本机账户重新启动 \
                 `bod serve --db <库>`（主体在装配时读取，不接受请求自报）。"
                .to_string(),
            _ => String::new(),
        };
        return Err(rejection_message(&code, &reason, &hint));
    }
    let outcome: WorkbenchAssignmentResponse =
        serde_json::from_str(&body).map_err(|_| unreadable_receipt(&body))?;
    // 没有 `git` 就是契约破了：`import-git` 的回执必须带提交事实。
    let git = outcome.git.clone().ok_or_else(|| {
        format!(
            "宿主回执缺 git 段：`import-git` 必须返回读到的提交事实，\
             收到的是 {body}"
        )
    })?;

    if json {
        let mut value =
            serde_json::to_value(&outcome).map_err(|err| format!("序列化失败：{err}"))?;
        // 把提交事实摊到顶层：`--json` 的既有消费者按 `object_id` / `content_sha256`
        // 取名，套一层 `git` 会让它们全部读空值，而这种破坏是静默的。
        if let Some(object) = value.as_object_mut() {
            object.remove("git");
            if let Ok(serde_json::Value::Object(fields)) = serde_json::to_value(&git) {
                for (name, field) in fields {
                    object.insert(name, field);
                }
            }
            object.insert("project_id".to_string(), serde_json::json!(project));
            object.insert(
                "host".to_string(),
                serde_json::json!({
                    "instance_id": client.instance_id(),
                    "address": client.address(),
                }),
            );
        }
        let rendered = serde_json::to_string(&value).map_err(|err| format!("序列化失败：{err}"))?;
        return Ok(format!("{rendered}\n"));
    }

    let mut out = String::new();
    let _ = writeln!(out, "{}", host_line(&client));
    let _ = writeln!(out, "项目 {project}  仓库 {connection}  引用 {git_ref}");
    let _ = writeln!(
        out,
        "跟踪项 {}（{}）",
        outcome.tracking_id,
        if git.created_tracking {
            "新建"
        } else {
            "已有，未新建"
        }
    );
    let _ = writeln!(
        out,
        "来源 {}（{}）",
        git.source_id.as_deref().unwrap_or("—"),
        if git.created_source {
            "新建"
        } else {
            "已有，未新建"
        }
    );
    let _ = writeln!(
        out,
        "提交 {}（{}） 内容 sha256 {}",
        git.object_id, git.object_format, git.content_sha256
    );
    let _ = writeln!(out, "外发 {}", git.outbound);
    let _ = writeln!(out, "当前版本 {}", outcome.version);
    if git.replayed {
        let _ = writeln!(
            out,
            "本次是重放：同一幂等键的载荷已经执行过，没有再次写入。"
        );
    }
    Ok(out)
}

// ---------------------------------------------------------------------------
// bod tracking link
// ---------------------------------------------------------------------------

/// `bod tracking link`：给跟踪项补挂一个来源身份或内部工作包（P8 7.5.3 第二条）。
///
/// **`--expected-version` 必填，不从库里自动读**：命令行的「读一次再写」没有原子性，
/// 若让本命令自己读当前版本，读和写之间那段窗口里别人的写入会被静默吞进本次决定——
/// 闸门 100% 不会触发，等于把期望版本删了。版本过期是**正常结果**，不是 bug。
pub fn link(flags: &[String]) -> Result<String, String> {
    use bod_app::delivery_api::{DeliveryLinkRequest, DeliveryLinkResponse, TargetRef};

    let mut descriptor: Option<PathBuf> = None;
    let mut tracking_id: Option<String> = None;
    let mut key: Option<String> = None;
    let mut source: Option<String> = None;
    let mut work_package: Option<String> = None;
    let mut expected_version: Option<u64> = None;
    let mut targets: Vec<TargetRef> = Vec::new();
    let mut correlation: Option<String> = None;
    let mut decided_at: Option<String> = None;
    let mut json = false;
    let mut index = 0;
    while index < flags.len() {
        match flags[index].as_str() {
            "--descriptor" => {
                descriptor = Some(PathBuf::from(arg(flags, index, "--descriptor")?));
                index += 2;
            }
            "--id" => {
                tracking_id = Some(arg(flags, index, "--id")?);
                index += 2;
            }
            "--key" => {
                key = Some(arg(flags, index, "--key")?);
                index += 2;
            }
            "--source" => {
                source = Some(arg(flags, index, "--source")?);
                index += 2;
            }
            "--work-package" => {
                work_package = Some(arg(flags, index, "--work-package")?);
                index += 2;
            }
            "--expected-version" => {
                let raw = arg(flags, index, "--expected-version")?;
                // 自增版本号从 1 开始：收到 0 说明调用方在拿「没读过」当默认值。
                let parsed = raw.parse::<u64>().map_err(|_| {
                    format!("--expected-version 需要正整数（当前跟踪项版本），收到 {raw}")
                })?;
                expected_version = Some(parsed);
                index += 2;
            }
            "--target" => {
                targets.push(crate::parse_target(&arg(flags, index, "--target")?)?);
                index += 2;
            }
            "--correlation" => {
                correlation = Some(arg(flags, index, "--correlation")?);
                index += 2;
            }
            "--decided-at" => {
                decided_at = Some(arg(flags, index, "--decided-at")?);
                index += 2;
            }
            "--json" => {
                json = true;
                index += 1;
            }
            flag @ ("--db" | "--company" | "--as") => {
                return Err(refuse_legacy_flag("link", flag));
            }
            other => return Err(format!("tracking link 不支持参数 {other}\n\n{}", usage())),
        }
    }

    let tracking_id =
        tracking_id.ok_or_else(|| format!("tracking link 需要 --id <跟踪项>\n\n{}", usage()))?;
    let key = key.ok_or_else(|| {
        format!(
            "tracking link 需要 --key <幂等键>（重试要落回同一次追加）\n\n{}",
            usage()
        )
    })?;
    let expected_version = expected_version.ok_or_else(|| {
        format!(
            "tracking link 需要 --expected-version <当前版本>：\
             先跑 `bod tracking --id <跟踪项> --json` 读 version。\
             本命令不会替你读——那样读与写之间的写入会被静默吞掉\n\n{}",
            usage()
        )
    })?;
    // 二选一先在本地判掉：宿主也会判（它会回 422），但那条拒绝要过一次网络才看得到，
    // 而「两个都没给」不需要任何库里的知识就能说明白。
    bod_app::delivery_link::LinkRef::from_options(source.clone(), work_package.clone())
        .map_err(|err| format!("{}（{}）", err.explain(), err.code()))?;

    let request = DeliveryLinkRequest {
        // 命令行手上是来源 ID（`bod sources` 打出来的那一个），不是身份四元组。
        source: None,
        source_id: source.clone(),
        work_package_revision: work_package.clone(),
        targets: targets.clone(),
        expected_version,
        idempotency_key: key,
        correlation_id: correlation.clone(),
        decided_at: decided_at.clone(),
    };
    let payload = serde_json::to_value(&request).map_err(|err| format!("序列化失败：{err}"))?;
    let path = format!("/api/v1/delivery-tracking/{tracking_id}/links");
    let (client, status, body) = post_to_host(descriptor, &path, &payload)?;
    if status != 200 {
        let (code, reason) = rejection_fields(&body);
        let hint = match code.as_str() {
            "LINK_VERSION_CONFLICT" => match read_tracking_version(&client, &tracking_id) {
                Some(current) => format!(
                    "\n当前版本是 {current}（这是拒绝之后读到的）。\
                     下一步：重跑 `bod tracking --id {tracking_id} --json` \
                     确认状态仍是你以为的那样，再带 --expected-version {current} 重试。"
                ),
                None => format!(
                    "\n下一步：先 `bod tracking --id {tracking_id} --json` 读当前 version，\
                     带上它重试。"
                ),
            },
            "LINK_REFERENCE_MISSING" | "LINK_REFERENCE_AMBIGUOUS" => {
                "\n下一步：--source 与 --work-package 恰好给一个：一条关联只能指向一个对象。"
                    .to_string()
            }
            "BOD_NOT_FOUND" | "DELIVERY_TRACKING_NOT_FOUND" => format!(
                "\n下一步：跟踪项 {tracking_id} 在该宿主的库里不存在（或当前主体看不到）。\
                 先确认 ID。"
            ),
            "BOD_API_DENIED" => "\n下一步：宿主没有可用的主体或写端口。用本机账户重新启动 \
                 `bod serve --db <库>`。"
                .to_string(),
            _ => String::new(),
        };
        return Err(rejection_message(&code, &reason, &hint));
    }
    let outcome: DeliveryLinkResponse =
        serde_json::from_str(&body).map_err(|_| unreadable_receipt(&body))?;

    if json {
        let mut value =
            serde_json::to_value(&outcome).map_err(|err| format!("序列化失败：{err}"))?;
        if let Some(object) = value.as_object_mut() {
            object.insert(
                "host".to_string(),
                serde_json::json!({
                    "instance_id": client.instance_id(),
                    "address": client.address(),
                }),
            );
        }
        let rendered = serde_json::to_string(&value).map_err(|err| format!("序列化失败：{err}"))?;
        return Ok(format!("{rendered}\n"));
    }

    let mut out = String::new();
    let _ = writeln!(out, "{}", host_line(&client));
    let _ = writeln!(
        out,
        "跟踪项 {tracking_id}  关联 {}（{}）",
        outcome.link_id,
        if outcome.appended {
            "已追加"
        } else {
            "已存在，未重复写"
        }
    );
    if !outcome.created_targets.is_empty() {
        let _ = writeln!(
            out,
            "新建目标 {} 个：{}",
            outcome.created_targets.len(),
            outcome.created_targets.join(", ")
        );
    }
    let _ = writeln!(out, "版本：{}", outcome.version);
    if outcome.replayed {
        let _ = writeln!(
            out,
            "本次是重放：同一幂等键的命令已经执行过，没有再次写入。\
             版本是当时的版本（{0}），不是现在读到的版本。",
            outcome.version
        );
    } else if !outcome.appended {
        // 纯重复不推进版本（3.4 第 1 条）：说清楚，否则「版本没变」看起来像没生效。
        let _ = writeln!(
            out,
            "关系与目标本来就在，版本没有推进——这不是失败，重复上报不该让别人的期望版本过期。"
        );
    }
    Ok(out)
}

// ---------------------------------------------------------------------------
// bod impact edge
// ---------------------------------------------------------------------------

/// `bod impact edge`：登记一条显式依赖边（from 依赖 to）。
pub fn impact_edge(flags: &[String]) -> Result<String, String> {
    use bod_app::impact_edges::{ImpactEdgeRequest, ImpactEdgeResponse};

    let mut descriptor: Option<PathBuf> = None;
    let mut project = String::new();
    let mut from = String::new();
    let mut to = String::new();
    let mut kind = String::new();
    let mut scope = String::new();
    let mut basis = String::new();
    let mut correlation: Option<String> = None;
    let mut decided_at: Option<String> = None;
    let mut json = false;
    let mut index = 0;
    while index < flags.len() {
        match flags[index].as_str() {
            "--descriptor" => {
                descriptor = Some(PathBuf::from(flag_arg(flags, index, "--descriptor")?));
                index += 2;
            }
            "--project" => {
                project = flag_arg(flags, index, "--project")?;
                index += 2;
            }
            "--from" => {
                from = flag_arg(flags, index, "--from")?;
                index += 2;
            }
            "--to" => {
                to = flag_arg(flags, index, "--to")?;
                index += 2;
            }
            "--kind" => {
                kind = flag_arg(flags, index, "--kind")?;
                index += 2;
            }
            "--scope" => {
                scope = flag_arg(flags, index, "--scope")?;
                index += 2;
            }
            "--basis" => {
                basis = flag_arg(flags, index, "--basis")?;
                index += 2;
            }
            "--correlation" => {
                correlation = Some(flag_arg(flags, index, "--correlation")?);
                index += 2;
            }
            "--decided-at" => {
                decided_at = Some(flag_arg(flags, index, "--decided-at")?);
                index += 2;
            }
            "--json" => {
                json = true;
                index += 1;
            }
            "--db" | "--company" | "--as" => {
                return Err(refuse_write_flag("impact edge", flags[index].as_str()));
            }
            other => return Err(format!("impact edge 不支持参数 {other}")),
        }
    }
    if project.trim().is_empty()
        || from.trim().is_empty()
        || to.trim().is_empty()
        || basis.trim().is_empty()
    {
        return Err("impact edge 需要 --project、--from、--to 与 --basis".to_string());
    }
    if bod_app::impact_edges::ImpactEdgeKind::parse(kind.trim()).is_none() {
        return Err(
            "--kind 只接受 requires、implements、verifies、built_from、deployed_to".to_string(),
        );
    }
    let request = ImpactEdgeRequest {
        project_id: project,
        from_revision: from,
        to_revision: to,
        kind,
        scope,
        basis,
        correlation_id: correlation,
        decided_at,
    };
    let payload = serde_json::to_value(&request).map_err(|err| format!("序列化失败：{err}"))?;
    let (client, status, body) = post_to_host(descriptor, "/api/v1/impact-edges", &payload)?;
    if status != 200 {
        let parsed: serde_json::Value =
            serde_json::from_str(&body).unwrap_or(serde_json::Value::Null);
        let code = parsed["error"].as_str().unwrap_or("IMPACT_EDGE_REJECTED");
        let reason = parsed["message"].as_str().unwrap_or("");
        return Err(if reason.is_empty() {
            code.to_string()
        } else {
            format!("{code}：{reason}")
        });
    }
    let response: ImpactEdgeResponse =
        serde_json::from_str(&body).map_err(|err| format!("宿主回执不是合法 JSON：{err}"))?;
    if json {
        return Ok(format!(
            "{}\n",
            serde_json::to_string(&response).map_err(|err| format!("序列化失败：{err}"))?
        ));
    }
    Ok(format!(
        "宿主 {}（{}）\n依赖边 {}  {} -> {}  {}\n{}",
        client.instance_id(),
        client.address(),
        response.edge.kind,
        response.edge.from_revision,
        response.edge.to_revision,
        response.edge.basis,
        if response.replayed {
            "同一条边已登记：没有新增。"
        } else {
            "已登记显式依赖边。"
        }
    ))
}

// ---------------------------------------------------------------------------
// bod retention review
// ---------------------------------------------------------------------------

/// `bod retention review`：只读到期复核；可按 cron 反复跑，无副作用。
pub fn retention_review(flags: &[String]) -> Result<String, String> {
    let mut descriptor: Option<PathBuf> = None;
    let mut json = false;
    let mut index = 0;
    while index < flags.len() {
        match flags[index].as_str() {
            "--descriptor" => {
                descriptor = Some(PathBuf::from(flag_arg(flags, index, "--descriptor")?));
                index += 2;
            }
            "--json" => {
                json = true;
                index += 1;
            }
            "--db" | "--company" | "--as" => {
                return Err(refuse_write_flag("retention review", flags[index].as_str()));
            }
            other => return Err(format!("retention review 不支持参数 {other}")),
        }
    }
    let descriptor = descriptor.unwrap_or_else(bod_app::host_handshake::default_descriptor_path);
    let client = HostClient::attach(&descriptor, HostClient::DEFAULT_TIMEOUT)
        .map_err(|err| format!("{}（{}）", err.explain(), err.code()))?;
    let (status, body) = client
        .get("/api/v1/privacy/retention-review")
        .map_err(|err| format!("{}（{}）", err.explain(), err.code()))?;
    if status != 200 {
        let parsed: serde_json::Value =
            serde_json::from_str(&body).unwrap_or(serde_json::Value::Null);
        let code = parsed["error"]
            .as_str()
            .unwrap_or("RETENTION_REVIEW_REJECTED");
        return Err(code.to_string());
    }
    let view: bod_app::retention_review::RetentionReviewView =
        serde_json::from_str(&body).map_err(|err| format!("宿主回执不是合法 JSON：{err}"))?;
    if json {
        return Ok(format!(
            "{}\n",
            serde_json::to_string(&view).map_err(|err| format!("序列化失败：{err}"))?
        ));
    }
    let mut out = String::new();
    let _ = writeln!(out, "复核时刻 {}", view.reviewed_at_ms);
    let _ = writeln!(out, "到期材料（{}）", view.due_materials.len());
    for item in &view.due_materials {
        let _ = writeln!(
            out,
            "  {}  项目 {}  保留至 {}",
            item.material_id, item.project_id, item.retain_until_ms
        );
    }
    let _ = writeln!(out, "到期副本（{}）", view.due_copies.len());
    for item in &view.due_copies {
        let _ = writeln!(
            out,
            "  {}  材料 {}  去向 {}  保留至 {}",
            item.copy_id, item.material_id, item.destination, item.retain_until_ms
        );
    }
    for unknown in &view.unknowns {
        let _ = writeln!(out, "未知：{unknown}");
    }
    Ok(out)
}

// ---------------------------------------------------------------------------
// bod retention runs
// ---------------------------------------------------------------------------

/// `bod retention runs`：读取本地 JSONL 运行记录，列出最近运行并提示异常。
///
/// 不连宿主、不写库。`--fail-on-anomaly` 让 cron 在“上次有跳过/坏行”时非零退出。
pub fn retention_runs(flags: &[String]) -> Result<String, String> {
    let mut record: Option<PathBuf> = None;
    let mut limit = 10usize;
    let mut json = false;
    let mut fail_on_anomaly = false;
    let mut index = 0;
    while index < flags.len() {
        match flags[index].as_str() {
            "--record" => {
                record = Some(PathBuf::from(flag_arg(flags, index, "--record")?));
                index += 2;
            }
            "--limit" => {
                let raw = flag_arg(flags, index, "--limit")?;
                limit = raw
                    .parse::<usize>()
                    .map_err(|_| "--limit 必须是正整数".to_string())?
                    .max(1);
                index += 2;
            }
            "--json" => {
                json = true;
                index += 1;
            }
            "--fail-on-anomaly" => {
                fail_on_anomaly = true;
                index += 1;
            }
            "--db" | "--company" | "--as" | "--descriptor" => {
                return Err(format!(
                    "retention runs 只读本地记录，不接受 {}",
                    flags[index]
                ));
            }
            other => return Err(format!("retention runs 不支持参数 {other}")),
        }
    }
    let path = record.ok_or("retention runs 需要 --record <JSONL 路径>")?;
    let text = std::fs::read_to_string(&path)
        .map_err(|err| format!("读取 {} 失败：{err}", path.display()))?;
    let mut runs = Vec::new();
    let mut anomalies = Vec::new();
    for (line_no, line) in text.lines().enumerate() {
        if line.trim().is_empty() {
            continue;
        }
        match serde_json::from_str::<serde_json::Value>(line) {
            Ok(value) => {
                let applied = value["applied"].as_bool().unwrap_or(false);
                let skipped = value["skipped"].as_u64().unwrap_or(0);
                let digest = value["plan_digest"].as_str().unwrap_or("");
                if digest.len() != 64 {
                    anomalies.push(format!("第 {} 行缺少 64 位 plan_digest", line_no + 1));
                }
                if applied && skipped > 0 {
                    anomalies.push(format!(
                        "第 {} 行执行时跳过 {skipped} 项，需人工确认",
                        line_no + 1
                    ));
                }
                runs.push(value);
            }
            Err(err) => anomalies.push(format!("第 {} 行不是合法 JSON：{err}", line_no + 1)),
        }
    }
    let start = runs.len().saturating_sub(limit);
    let recent = &runs[start..];
    if json {
        return Ok(format!(
            "{}\n",
            serde_json::to_string(&serde_json::json!({
                "runs": recent,
                "anomalies": anomalies,
            }))
            .map_err(|err| format!("序列化失败：{err}"))?
        ) + if fail_on_anomaly && !anomalies.is_empty() {
            return Err(format!("运行记录有 {} 条异常", anomalies.len()));
        } else {
            ""
        });
    }
    let mut out = String::new();
    let _ = writeln!(out, "最近 {} 次运行（共 {} 行）", recent.len(), runs.len());
    for run in recent {
        let _ = writeln!(
            out,
            "  {}  摘要 {}  执行 {}  删除 {}  跳过 {}",
            run["at_ms"].as_i64().unwrap_or(0),
            run["plan_digest"].as_str().unwrap_or("?"),
            run["applied"].as_bool().unwrap_or(false),
            run["deleted"].as_u64().unwrap_or(0),
            run["skipped"].as_u64().unwrap_or(0)
        );
    }
    if anomalies.is_empty() {
        let _ = writeln!(out, "异常：无");
    } else {
        let _ = writeln!(out, "异常（{}）", anomalies.len());
        for item in &anomalies {
            let _ = writeln!(out, "  {item}");
        }
    }
    if fail_on_anomaly && !anomalies.is_empty() {
        return Err(out + "\n运行记录有异常，按 --fail-on-anomaly 非零退出");
    }
    Ok(out)
}

// ---------------------------------------------------------------------------
// bod retention rotate
// ---------------------------------------------------------------------------

/// `bod retention rotate`：保留最近 N 行，其余写入 `<path>.1`。
/// 不覆盖已有 `.1`；写新文件用临时文件再改名，避免半截记录。
pub fn retention_rotate(flags: &[String]) -> Result<String, String> {
    let mut record: Option<PathBuf> = None;
    let mut keep = 1000usize;
    let mut index = 0;
    while index < flags.len() {
        match flags[index].as_str() {
            "--record" => {
                record = Some(PathBuf::from(flag_arg(flags, index, "--record")?));
                index += 2;
            }
            "--keep" => {
                keep = flag_arg(flags, index, "--keep")?
                    .parse::<usize>()
                    .map_err(|_| "--keep 必须是正整数".to_string())?
                    .max(1);
                index += 2;
            }
            "--db" | "--company" | "--as" | "--descriptor" => {
                return Err(format!("retention rotate 不接受 {}", flags[index]));
            }
            other => return Err(format!("retention rotate 不支持参数 {other}")),
        }
    }
    let path = record.ok_or("retention rotate 需要 --record <JSONL 路径>")?;
    let text = std::fs::read_to_string(&path)
        .map_err(|err| format!("读取 {} 失败：{err}", path.display()))?;
    let lines: Vec<&str> = text
        .lines()
        .filter(|line| !line.trim().is_empty())
        .collect();
    if lines.len() <= keep {
        return Ok(format!(
            "{} 共 {} 行，未超过 {keep}，未轮转\n",
            path.display(),
            lines.len()
        ));
    }
    let split = lines.len() - keep;
    let archive = path.with_file_name(format!(
        "{}.1",
        path.file_name()
            .and_then(|name| name.to_str())
            .ok_or("记录路径文件名不是 UTF-8")?
    ));
    if archive.exists() {
        return Err(format!(
            "轮转目标 {} 已存在；先人工处理旧归档，不覆盖",
            archive.display()
        ));
    }
    let old = lines[..split].join("\n") + "\n";
    let fresh = lines[split..].join("\n") + "\n";
    std::fs::write(&archive, old).map_err(|err| format!("写归档失败：{err}"))?;
    let tmp = path.with_file_name(format!(
        "{}.tmp",
        path.file_name()
            .and_then(|name| name.to_str())
            .unwrap_or("runs")
    ));
    std::fs::write(&tmp, fresh).map_err(|err| format!("写临时文件失败：{err}"))?;
    std::fs::rename(&tmp, &path).map_err(|err| format!("替换记录失败：{err}"))?;
    Ok(format!(
        "保留最近 {keep} 行；{} 行移入 {}\n",
        split,
        archive.display()
    ))
}

// ---------------------------------------------------------------------------
// bod retention sweep
// ---------------------------------------------------------------------------

/// 追加一行本地运行记录；调度器据此查上次结果。写失败不掩盖已发生的删除。
fn append_sweep_record(
    path: &std::path::Path,
    plan_digest: &str,
    applied: bool,
    deleted: usize,
    skipped: usize,
    lines: &mut Vec<String>,
) {
    let at_ms = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|duration| duration.as_millis())
        .unwrap_or(0);
    let entry = serde_json::json!({
        "at_ms": at_ms,
        "applied": applied,
        "plan_digest": plan_digest,
        "deleted": deleted,
        "skipped": skipped,
        "lines": lines.clone(),
    });
    let write = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(path)
        .and_then(|mut file| {
            use std::io::Write as _;
            writeln!(
                file,
                "{}",
                serde_json::to_string(&entry).unwrap_or_default()
            )
        });
    if let Err(err) = write {
        lines.push(format!("运行记录写入 {} 失败：{err}", path.display()));
    }
}

/// `bod retention sweep`：到期材料的**人工确认**删除入口，可交给 cron 调用。
///
/// 没有 `--apply` 只打印计划；有 `--apply` 时逐项读处置预览，仍被门禁挡住就跳过。
/// 这不是后台定时器：调度由操作系统负责，删除仍走既有 `delete-material` 门禁。
pub fn retention_sweep(flags: &[String]) -> Result<String, String> {
    use bod_app::material_disposal_api::{MaterialDisposalRequest, MaterialDisposalResponse};
    use bod_app::retention_review::RetentionReviewView;

    let mut descriptor: Option<PathBuf> = None;
    let mut apply = false;
    let mut confirm = String::new();
    let mut record: Option<PathBuf> = None;
    let mut json = false;
    let mut index = 0;
    while index < flags.len() {
        match flags[index].as_str() {
            "--descriptor" => {
                descriptor = Some(PathBuf::from(flag_arg(flags, index, "--descriptor")?));
                index += 2;
            }
            "--apply" => {
                apply = true;
                index += 1;
            }
            "--confirm" => {
                confirm = flag_arg(flags, index, "--confirm")?;
                index += 2;
            }
            "--record" => {
                record = Some(PathBuf::from(flag_arg(flags, index, "--record")?));
                index += 2;
            }
            "--json" => {
                json = true;
                index += 1;
            }
            "--db" | "--company" | "--as" => {
                return Err(refuse_write_flag("retention sweep", flags[index].as_str()));
            }
            other => return Err(format!("retention sweep 不支持参数 {other}")),
        }
    }
    let descriptor = descriptor.unwrap_or_else(bod_app::host_handshake::default_descriptor_path);
    let client = HostClient::attach(&descriptor, HostClient::DEFAULT_TIMEOUT)
        .map_err(|err| format!("{}（{}）", err.explain(), err.code()))?;
    let (status, body) = client
        .get("/api/v1/privacy/retention-review")
        .map_err(|err| format!("{}（{}）", err.explain(), err.code()))?;
    if status != 200 {
        return Err(format!("读取到期复核失败（HTTP {status}）"));
    }
    let review: RetentionReviewView =
        serde_json::from_str(&body).map_err(|err| format!("复核回执不是合法 JSON：{err}"))?;
    let mut due_materials = review.due_materials.clone();
    due_materials.sort_by(|a, b| a.material_id.cmp(&b.material_id));
    let mut plan = String::from("retention-sweep/v1\n");
    for item in &due_materials {
        plan.push_str(&format!(
            "{}|{}|{}\n",
            item.material_id, item.project_id, item.retain_until_ms
        ));
    }
    let plan_digest = bod_core::artifact::sha256_hex(plan.as_bytes());
    if apply && confirm.trim().is_empty() {
        return Err(format!(
            "retention sweep --apply 需要 --confirm <plan_digest>；先不加 --apply 跑一次取得 {plan_digest}"
        ));
    }
    if !apply && !confirm.trim().is_empty() {
        return Err("--confirm 只能与 --apply 一起使用".to_string());
    }
    if apply && confirm.trim() != plan_digest {
        return Err(format!(
            "确认摘要不匹配：当前计划是 {plan_digest}；确认值 {} 对应的计划已变化，拒绝删除",
            confirm.trim()
        ));
    }

    let mut lines = vec![format!(
        "到期材料 {} 项；到期副本 {} 项；到期备份 {} 项",
        due_materials.len(),
        review.due_copies.len(),
        review.due_backups.len()
    )];
    if !apply {
        for item in &due_materials {
            lines.push(format!(
                "计划删除 {}（项目 {}，保留至 {}）",
                item.material_id, item.project_id, item.retain_until_ms
            ));
        }
        lines.push(format!(
            "计划摘要 {plan_digest}；未加 --apply，没有删除任何东西"
        ));
        if let Some(path) = &record {
            append_sweep_record(path, &plan_digest, false, 0, 0, &mut lines);
        }
        if json {
            return Ok(format!(
                "{}\n",
                serde_json::to_string(&serde_json::json!({
                    "applied": false,
                    "plan_digest": plan_digest,
                    "lines": lines
                }))
                .map_err(|err| format!("序列化失败：{err}"))?
            ));
        }
        return Ok(lines.join("\n") + "\n");
    }

    let mut deleted = 0usize;
    let mut skipped = 0usize;
    for item in &due_materials {
        let preview_path = format!(
            "/api/v1/privacy/materials/{}/disposal-preview?action=delete-material&target_id=__retention__",
            item.material_id
        );
        let (status, preview_body) = client
            .get(&preview_path)
            .map_err(|err| format!("{}（{}）", err.explain(), err.code()))?;
        if status != 200 {
            skipped += 1;
            lines.push(format!("跳过 {}：处置预览 HTTP {status}", item.material_id));
            continue;
        }
        let preview: serde_json::Value = serde_json::from_str(&preview_body)
            .map_err(|err| format!("处置预览不是合法 JSON：{err}"))?;
        let blockers = preview["blockers"].as_array().cloned().unwrap_or_default();
        if !blockers.is_empty() {
            skipped += 1;
            lines.push(format!(
                "跳过 {}：{}",
                item.material_id,
                blockers
                    .iter()
                    .filter_map(|v| v.as_str())
                    .collect::<Vec<_>>()
                    .join("；")
            ));
            continue;
        }
        let request = MaterialDisposalRequest {
            action: "delete-material".to_string(),
            target_id: "__retention__".to_string(),
            principal_id: String::new(),
            disposal_id: format!("auto-{}-{}", item.material_id, item.retain_until_ms),
            reason: "到期复核：保留期已过且门禁无阻断，按确认计划删除".to_string(),
        };
        let payload = serde_json::to_value(&request).map_err(|err| format!("序列化失败：{err}"))?;
        let path = format!("/api/v1/privacy/materials/{}/disposals", item.material_id);
        let (status, response_body) = post_to_host(Some(descriptor.clone()), &path, &payload)
            .map(|(_, status, body)| (status, body))?;
        if status != 200 {
            skipped += 1;
            lines.push(format!("删除 {} 被拒（HTTP {status}）", item.material_id));
            continue;
        }
        let response: MaterialDisposalResponse = serde_json::from_str(&response_body)
            .map_err(|err| format!("删除回执不是合法 JSON：{err}"))?;
        if response.applied {
            deleted += 1;
            lines.push(format!("已删除 {}", item.material_id));
        } else {
            skipped += 1;
            lines.push(format!("未改变 {}：{}", item.material_id, response.note));
        }
    }
    lines.push(format!(
        "完成：删除 {deleted}，跳过 {skipped}；到期副本/备份不能按材料删除，未处理"
    ));
    if let Some(path) = &record {
        append_sweep_record(path, &plan_digest, true, deleted, skipped, &mut lines);
    }
    if json {
        return Ok(format!(
            "{}\n",
            serde_json::to_string(&serde_json::json!({
                "applied": true,
                "plan_digest": plan_digest,
                "deleted": deleted,
                "skipped": skipped,
                "lines": lines
            }))
            .map_err(|err| format!("序列化失败：{err}"))?
        ));
    }
    Ok(lines.join("\n") + "\n")
}

// ---------------------------------------------------------------------------
// bod impact preview
// ---------------------------------------------------------------------------

/// `bod impact preview`：只读影响预览。不是写命令；它连宿主读现有事实。
pub fn impact_preview(flags: &[String]) -> Result<String, String> {
    let mut descriptor: Option<PathBuf> = None;
    let mut project = String::new();
    let mut revision = String::new();
    let mut compare_to = String::new();
    let mut json = false;
    let mut index = 0;
    while index < flags.len() {
        match flags[index].as_str() {
            "--descriptor" => {
                descriptor = Some(PathBuf::from(flag_arg(flags, index, "--descriptor")?));
                index += 2;
            }
            "--project" => {
                project = flag_arg(flags, index, "--project")?;
                index += 2;
            }
            "--revision" => {
                revision = flag_arg(flags, index, "--revision")?;
                index += 2;
            }
            "--compare-to" => {
                compare_to = flag_arg(flags, index, "--compare-to")?;
                index += 2;
            }
            "--json" => {
                json = true;
                index += 1;
            }
            "--db" | "--company" | "--as" => {
                return Err(refuse_write_flag("impact preview", flags[index].as_str()));
            }
            other => return Err(format!("impact preview 不支持参数 {other}")),
        }
    }
    if project.trim().is_empty() || revision.trim().is_empty() {
        return Err("impact preview 需要 --project 与 --revision".to_string());
    }
    let descriptor = descriptor.unwrap_or_else(bod_app::host_handshake::default_descriptor_path);
    let client = HostClient::attach(&descriptor, HostClient::DEFAULT_TIMEOUT)
        .map_err(|err| format!("{}（{}）", err.explain(), err.code()))?;
    let mut path = format!(
        "/api/v1/workbench/impact-previews?project_id={project}&work_package_revision={revision}"
    );
    if !compare_to.trim().is_empty() {
        path.push_str(&format!("&compare_to={compare_to}"));
    }
    let (status, body) = client
        .get(&path)
        .map_err(|err| format!("{}（{}）", err.explain(), err.code()))?;
    if status != 200 {
        let parsed: serde_json::Value =
            serde_json::from_str(&body).unwrap_or(serde_json::Value::Null);
        let code = parsed["error"]
            .as_str()
            .unwrap_or("IMPACT_PREVIEW_REJECTED");
        let reason = parsed["message"].as_str().unwrap_or("");
        return Err(if reason.is_empty() {
            code.to_string()
        } else {
            format!("{code}：{reason}")
        });
    }
    let view: bod_app::impact_preview::ImpactPreviewView =
        serde_json::from_str(&body).map_err(|err| format!("宿主回执不是合法 JSON：{err}"))?;
    if json {
        return Ok(format!(
            "{}\n",
            serde_json::to_string(&view).map_err(|err| format!("序列化失败：{err}"))?
        ));
    }
    let mut out = String::new();
    let _ = writeln!(out, "宿主 {}（{}）", client.instance_id(), client.address());
    let _ = writeln!(
        out,
        "项目 {}  工作包修订 {}",
        view.project_id, view.work_package_revision
    );
    if view.affected_targets.is_empty() {
        let _ = writeln!(out, "候选影响目标：没有");
    } else {
        let _ = writeln!(out, "候选影响目标（{}）", view.affected_targets.len());
        for target in &view.affected_targets {
            let unit = target
                .target
                .deployment_unit
                .as_deref()
                .filter(|value| !value.is_empty())
                .unwrap_or("整个环境");
            let _ = writeln!(
                out,
                "  {}  {} / {} / {}  [{}] {}",
                target.tracking_id,
                target.target.customer_id,
                target.target.environment,
                unit,
                target.status,
                target.revalidation
            );
        }
    }
    if let Some(diff) = &view.revision_diff {
        let _ = writeln!(
            out,
            "新旧修订：{}（spec {}，acceptance {}；{}）",
            diff.compare_to,
            diff.spec_revision.as_deref().unwrap_or("未知"),
            diff.acceptance_revision.as_deref().unwrap_or("未知"),
            diff.note
        );
    }
    let _ = writeln!(out, "成本依据：{}", view.cost_basis);
    for unknown in &view.unknowns {
        let _ = writeln!(out, "未知：{unknown}");
    }
    Ok(out)
}

// ---------------------------------------------------------------------------
// bod tracking attach
// ---------------------------------------------------------------------------

/// `bod tracking attach`：把本地文件交给宿主写入 CAS，再登记目标引用。
///
/// 客户端不判断成员/目标授权；它只把字节与展示元数据交给宿主。宿主的 CAS 摘要
/// 才是内容证明，命令行上的 `--digest` 之类自报值不存在。
pub fn attach(flags: &[String]) -> Result<String, String> {
    use bod_app::delivery_api::{DeliveryAttachmentRequest, DeliveryAttachmentResponse};

    let mut descriptor: Option<PathBuf> = None;
    let mut tracking_id: Option<String> = None;
    let mut target = None;
    let mut file: Option<PathBuf> = None;
    let mut file_name = String::new();
    let mut content_type = "application/octet-stream".to_string();
    let mut key: Option<String> = None;
    let mut correlation: Option<String> = None;
    let mut json = false;
    let mut index = 0;
    while index < flags.len() {
        match flags[index].as_str() {
            "--descriptor" => {
                descriptor = Some(PathBuf::from(flag_arg(flags, index, "--descriptor")?));
                index += 2;
            }
            "--id" => {
                tracking_id = Some(flag_arg(flags, index, "--id")?);
                index += 2;
            }
            "--target" => {
                target = Some(parse_target(&flag_arg(flags, index, "--target")?)?);
                index += 2;
            }
            "--file" => {
                file = Some(PathBuf::from(flag_arg(flags, index, "--file")?));
                index += 2;
            }
            "--file-name" => {
                file_name = flag_arg(flags, index, "--file-name")?;
                index += 2;
            }
            "--content-type" => {
                content_type = flag_arg(flags, index, "--content-type")?;
                index += 2;
            }
            "--key" => {
                key = Some(flag_arg(flags, index, "--key")?);
                index += 2;
            }
            "--correlation" => {
                correlation = Some(flag_arg(flags, index, "--correlation")?);
                index += 2;
            }
            "--json" => {
                json = true;
                index += 1;
            }
            "--db" | "--company" | "--as" => {
                return Err(refuse_write_flag("tracking attach", flags[index].as_str()));
            }
            other => return Err(format!("tracking attach 不支持参数 {other}")),
        }
    }
    let path = file.ok_or("tracking attach 需要 --file <本地文件>")?;
    let bytes =
        std::fs::read(&path).map_err(|err| format!("读取 {} 失败：{err}", path.display()))?;
    if bytes.len() > bod_app::delivery_attachment::MAX_ATTACHMENT_BYTES {
        return Err(format!(
            "附件上限 {} 字节，{} 是 {} 字节",
            bod_app::delivery_attachment::MAX_ATTACHMENT_BYTES,
            path.display(),
            bytes.len()
        ));
    }
    let name = if file_name.trim().is_empty() {
        path.file_name()
            .and_then(|value| value.to_str())
            .ok_or_else(|| "无法从路径取得文件名，请用 --file-name".to_string())?
            .to_string()
    } else {
        file_name
    };
    let request = DeliveryAttachmentRequest {
        tracking_id: tracking_id.ok_or("tracking attach 需要 --id <跟踪项>")?,
        target: target.ok_or("tracking attach 需要 --target <客户>:<环境>[:<部署单元>]")?,
        file_name: name,
        content_type,
        content_hex: bod_app::delivery_attachment::encode_hex(&bytes),
        idempotency_key: key.ok_or("tracking attach 需要 --key <幂等键>")?,
        correlation_id: correlation,
    };
    let payload = serde_json::to_value(&request).map_err(|err| format!("序列化失败：{err}"))?;
    let (client, status, body) =
        post_to_host(descriptor, "/api/v1/delivery-attachments", &payload)?;
    if status != 200 {
        let parsed: serde_json::Value =
            serde_json::from_str(&body).unwrap_or(serde_json::Value::Null);
        let code = parsed["error"]
            .as_str()
            .unwrap_or("DELIVERY_ATTACHMENT_REJECTED");
        let reason = parsed["message"].as_str().unwrap_or("");
        return Err(if reason.is_empty() {
            code.to_string()
        } else {
            format!("{code}：{reason}")
        });
    }
    let response: DeliveryAttachmentResponse =
        serde_json::from_str(&body).map_err(|err| format!("宿主回执不是合法 JSON：{err}"))?;
    if json {
        return Ok(format!(
            "{}\n",
            serde_json::to_string(&response).map_err(|err| format!("序列化失败：{err}"))?
        ));
    }
    let unit = response
        .attachment
        .target
        .deployment_unit
        .as_deref()
        .filter(|unit| !unit.is_empty())
        .unwrap_or("整个环境");
    Ok(format!(
        "宿主 {}（{}）\n跟踪项 {}  目标（{} / {} / {}）\n附件 {}  {}  {} 字节  {}\n{}",
        client.instance_id(),
        client.address(),
        request.tracking_id,
        response.attachment.target.customer_id,
        response.attachment.target.environment,
        unit,
        response.attachment.attachment_id,
        response.attachment.file_name,
        response.attachment.size_bytes,
        response.attachment.content_digest,
        if response.replayed {
            "同一幂等键的重放：附件没有新增。"
        } else {
            "已写入 CAS 并登记目标引用；未改写内部接受或覆盖判定。"
        }
    ))
}

// ---------------------------------------------------------------------------
// bod tracking draft
// ---------------------------------------------------------------------------

/// `bod tracking draft`：装配一份草稿，**不外发**（P8 7.5.3.4）。
///
/// 它不是「推进状态」，而是往时间轴上加一个可审的对象；与 `link` 不同，它**没有
/// `--expected-version`**：草稿不推进跟踪项版本，两个人同时起草不会互相吞掉决定。
///
/// 证据修订与缺口都不由命令行给出：前者由存储层从当前决定性观察派生，后者是事实缺口
/// 与人工补充的并集。让调用方自己填，等于让被审者自己写「我依据哪一版」。
pub fn draft(flags: &[String]) -> Result<String, String> {
    use bod_app::delivery_api::{DraftCreateRequest, DraftResponse, DraftStatus, TargetRef};

    let mut descriptor: Option<PathBuf> = None;
    let mut tracking_id: Option<String> = None;
    let mut key: Option<String> = None;
    let mut targets: Vec<TargetRef> = Vec::new();
    let mut purpose: Option<String> = None;
    let mut recipients: Vec<String> = Vec::new();
    let mut references: Vec<String> = Vec::new();
    let mut gaps: Vec<String> = Vec::new();
    let mut text = String::new();
    let mut correlation: Option<String> = None;
    let mut decided_at: Option<String> = None;
    let mut json = false;
    let mut index = 0;
    while index < flags.len() {
        match flags[index].as_str() {
            "--descriptor" => {
                descriptor = Some(PathBuf::from(arg(flags, index, "--descriptor")?));
                index += 2;
            }
            "--id" => {
                tracking_id = Some(arg(flags, index, "--id")?);
                index += 2;
            }
            "--key" => {
                key = Some(arg(flags, index, "--key")?);
                index += 2;
            }
            "--target" => {
                targets.push(crate::parse_target(&arg(flags, index, "--target")?)?);
                index += 2;
            }
            "--purpose" => {
                purpose = Some(arg(flags, index, "--purpose")?);
                index += 2;
            }
            "--recipient" => {
                recipients.push(arg(flags, index, "--recipient")?);
                index += 2;
            }
            "--reference" => {
                references.push(arg(flags, index, "--reference")?);
                index += 2;
            }
            "--gap" => {
                gaps.push(arg(flags, index, "--gap")?);
                index += 2;
            }
            "--text" => {
                // 空正文是合法输入：它表示「按规则摘要装配」，不是「参数写漏了」。
                text = flag_arg(flags, index, "--text")?;
                index += 2;
            }
            "--correlation" => {
                correlation = Some(arg(flags, index, "--correlation")?);
                index += 2;
            }
            "--decided-at" => {
                decided_at = Some(arg(flags, index, "--decided-at")?);
                index += 2;
            }
            "--json" => {
                json = true;
                index += 1;
            }
            flag @ ("--db" | "--company" | "--as") => {
                return Err(refuse_legacy_flag("draft", flag));
            }
            other => return Err(format!("tracking draft 不支持参数 {other}\n\n{}", usage())),
        }
    }

    let tracking_id =
        tracking_id.ok_or_else(|| format!("tracking draft 需要 --id <跟踪项>\n\n{}", usage()))?;
    let key = key.ok_or_else(|| format!("tracking draft 需要 --key <幂等键>\n\n{}", usage()))?;
    let purpose = purpose.ok_or_else(|| {
        format!(
            "tracking draft 需要 --purpose <用途>，例如 fixed-notice\n\n{}",
            usage()
        )
    })?;
    // 恰好一个目标：一条答复对应一个客户目标；写多个会让判定按目标收窄时出错。
    if targets.len() != 1 {
        return Err(format!(
            "tracking draft 的 --target 必须恰好一个，收到 {} 个。\
             一条事实落在多个目标上时请分条装配，否则打错的目标会被同一份答复顺带覆盖。",
            targets.len()
        ));
    }
    let target = targets.remove(0);

    let request = DraftCreateRequest {
        target: target.clone(),
        purpose,
        // 证据修订不作数（由存储层派生），这里不填：填了也只是让请求看起来更完整。
        evidence_revision: String::new(),
        references,
        gaps,
        text,
        // 显式给出（可能是空列表）：命令行的「没写 --recipient」就是要被拒绝的那种输入。
        recipients: Some(recipients),
        idempotency_key: Some(key),
        correlation_id: correlation.clone(),
        decided_at: decided_at.clone(),
    };
    let payload = serde_json::to_value(&request).map_err(|err| format!("序列化失败：{err}"))?;
    let path = format!("/api/v1/feedback-receipts/{tracking_id}/drafts");
    let (client, status, body) = post_to_host(descriptor, &path, &payload)?;
    if status != 200 {
        let (code, reason) = rejection_fields(&body);
        let hint = match code.as_str() {
            "DELIVERY_TARGET_NOT_IN_TRACKING" => format!(
                "\n目标 {}:{} 不在跟踪项 {tracking_id} 里。\
                 下一步：先挂上它——`bod tracking link --id {tracking_id} \
                 --key <新键> --expected-version <版本> --target {}:{}`；\
                 本命令不会凭一份草稿替你建客户记录。",
                target.customer_id, target.environment, target.customer_id, target.environment
            ),
            "DRAFT_NO_EVIDENCE" => format!(
                "\n下一步：先给这个目标登记一条观察，例如 `bod tracking observe \
                 --id {tracking_id} --key <新键> --target {}:{} --kind deployment \
                 --observed-at <RFC3339>`；没有证据修订就无法在发送时重验。",
                target.customer_id, target.environment
            ),
            "DRAFT_RECIPIENT_REQUIRED" => {
                "\n下一步：至少给一个 --recipient <收件人>；没有收件人的草稿不可审。".to_string()
            }
            "DRAFT_PURPOSE_REQUIRED" => "\n下一步：--purpose 不能为空。".to_string(),
            "BOD_NOT_FOUND" | "DELIVERY_TRACKING_NOT_FOUND" => {
                format!("\n下一步：跟踪项 {tracking_id} 在该宿主的库里不存在（或当前主体看不到）。")
            }
            _ => String::new(),
        };
        return Err(rejection_message(&code, &reason, &hint));
    }
    let outcome: DraftResponse =
        serde_json::from_str(&body).map_err(|_| unreadable_receipt(&body))?;

    if json {
        let mut value =
            serde_json::to_value(&outcome).map_err(|err| format!("序列化失败：{err}"))?;
        if let Some(object) = value.as_object_mut() {
            object.insert(
                "target".to_string(),
                serde_json::json!({
                    "customer_id": target.customer_id,
                    "environment": target.environment,
                    "deployment_unit": target.deployment_unit,
                }),
            );
            object.insert(
                "host".to_string(),
                serde_json::json!({
                    "instance_id": client.instance_id(),
                    "address": client.address(),
                }),
            );
        }
        let rendered = serde_json::to_string(&value).map_err(|err| format!("序列化失败：{err}"))?;
        return Ok(format!("{rendered}\n"));
    }

    let mut out = String::new();
    let _ = writeln!(out, "{}", host_line(&client));
    let _ = writeln!(
        out,
        "草稿 {}  跟踪项 {}  目标 {}  版本 {}",
        outcome.draft_id, outcome.tracking_id, outcome.target_id, outcome.version
    );
    let _ = writeln!(
        out,
        "依据证据修订 {}  草稿修订 {}  状态 {}",
        outcome.evidence_revision,
        outcome.revision,
        match outcome.status {
            DraftStatus::Draft => "draft",
            DraftStatus::PendingReview => "pending-review",
        }
    );
    let _ = writeln!(out, "起草人 {}", outcome.authored_by);
    let _ = writeln!(out, "规则摘要：\n{}", outcome.summary);
    if outcome.recorded {
        let _ = writeln!(
            out,
            "草稿已保存。**本次没有任何外发或渠道调用**；发送是 `bod tracking send` 的事。"
        );
    } else {
        let _ = writeln!(out, "同 ID 草稿已在库里，本次没有写第二份。");
    }
    if outcome.replayed {
        let _ = writeln!(
            out,
            "本次是重放：同一幂等键的命令已经执行过，返回当时的结果。"
        );
    }
    Ok(out)
}

// ---------------------------------------------------------------------------
// bod tracking send
// ---------------------------------------------------------------------------

/// `bod tracking send`：受理发送意图（P8 7.5.3.5）。**只登记，不调用渠道。**
///
/// 回传已审的文本修订与证据修订，两者任一与库里/当前事实不一致就拒绝。
/// 授权需求是发布操作人（Release），不是项目成员：发送有对外后果。
/// 这条判定在宿主里做——客户端不预判「我是不是发布操作人」。
pub fn send(flags: &[String]) -> Result<String, String> {
    use bod_app::delivery_api::{DeliveryStatus, DraftSendRequest, DraftSendResponse};

    let mut descriptor: Option<PathBuf> = None;
    let mut tracking_id: Option<String> = None;
    let mut draft_id: Option<String> = None;
    let mut key: Option<String> = None;
    let mut revision: Option<u64> = None;
    let mut evidence: Option<String> = None;
    let mut channel: Option<String> = None;
    let mut correlation: Option<String> = None;
    let mut decided_at: Option<String> = None;
    let mut json = false;
    let mut index = 0;
    while index < flags.len() {
        match flags[index].as_str() {
            "--descriptor" => {
                descriptor = Some(PathBuf::from(arg(flags, index, "--descriptor")?));
                index += 2;
            }
            "--id" => {
                tracking_id = Some(arg(flags, index, "--id")?);
                index += 2;
            }
            "--draft" => {
                draft_id = Some(arg(flags, index, "--draft")?);
                index += 2;
            }
            "--key" => {
                key = Some(arg(flags, index, "--key")?);
                index += 2;
            }
            "--text-revision" => {
                let raw = arg(flags, index, "--text-revision")?;
                revision = Some(raw.parse::<u64>().map_err(|_| {
                    format!("--text-revision 需要正整数，收到 {raw}\n\n{}", usage())
                })?);
                index += 2;
            }
            "--evidence-revision" => {
                evidence = Some(arg(flags, index, "--evidence-revision")?);
                index += 2;
            }
            "--target-channel" => {
                channel = Some(arg(flags, index, "--target-channel")?);
                index += 2;
            }
            "--correlation" => {
                correlation = Some(arg(flags, index, "--correlation")?);
                index += 2;
            }
            "--decided-at" => {
                decided_at = Some(arg(flags, index, "--decided-at")?);
                index += 2;
            }
            "--json" => {
                json = true;
                index += 1;
            }
            flag @ ("--db" | "--company" | "--as") => {
                return Err(refuse_legacy_flag("send", flag));
            }
            other => return Err(format!("tracking send 不支持参数 {other}\n\n{}", usage())),
        }
    }
    let tracking_id =
        tracking_id.ok_or_else(|| format!("tracking send 需要 --id <跟踪项>\n\n{}", usage()))?;
    let draft_id =
        draft_id.ok_or_else(|| format!("tracking send 需要 --draft <草稿 ID>\n\n{}", usage()))?;
    let key = key.ok_or_else(|| format!("tracking send 需要 --key <幂等键>\n\n{}", usage()))?;
    let revision = revision.ok_or_else(|| {
        format!(
            "tracking send 需要 --text-revision <已审修订>\n\n{}",
            usage()
        )
    })?;
    let evidence = evidence.ok_or_else(|| {
        format!(
            "tracking send 需要 --evidence-revision <已审证据修订>\n\n{}",
            usage()
        )
    })?;
    let channel = channel.ok_or_else(|| {
        format!(
            "tracking send 需要 --target-channel <渠道标识>\n\n{}",
            usage()
        )
    })?;

    let request = DraftSendRequest {
        text_revision: revision,
        evidence_revision: evidence,
        target_channel: channel,
        idempotency_key: key,
        correlation_id: correlation.clone(),
        decided_at: decided_at.clone(),
    };
    let payload = serde_json::to_value(&request).map_err(|err| format!("序列化失败：{err}"))?;
    let path = format!("/api/v1/feedback-receipts/{tracking_id}/drafts/{draft_id}/send");
    let (client, status, body) = post_to_host(descriptor, &path, &payload)?;
    if status != 200 {
        let (code, reason) = rejection_fields(&body);
        let hint = match code.as_str() {
            "SEND_NOT_RELEASE_OPERATOR" | "BOD_SCOPE_DENIED" => {
                "\n下一步：本机主体不在发布操作人名单里；写入侧按 Release 判定，\
                 项目成员身份不够。先由管理者登记发布操作人（`bod operator add`）。"
                    .to_string()
            }
            "SEND_EVIDENCE_CHANGED" => {
                "\n下一步：证据已变，旧草稿已转待重审。重新登记观察并重新装配、审签草稿。"
                    .to_string()
            }
            "SEND_DRAFT_NOT_FOUND" | "BOD_NOT_FOUND" => {
                "\n下一步：草稿 ID 由 `bod tracking draft` 返回；用 `bod tracking` 查这条跟踪项下的草稿。"
                    .to_string()
            }
            "SEND_REVISION_MISMATCH" | "SEND_EVIDENCE_MISMATCH" => {
                "\n下一步：回传草稿里实际存的 text_revision 与 evidence_revision；\
                 发送命令不能替你改这两项。"
                    .to_string()
            }
            "SEND_DRAFT_PENDING_REVIEW" => {
                "\n下一步：草稿待重审，先处理那处证据变化，再发送。".to_string()
            }
            _ => String::new(),
        };
        return Err(rejection_message(&code, &reason, &hint));
    }
    let outcome: DraftSendResponse =
        serde_json::from_str(&body).map_err(|_| unreadable_receipt(&body))?;

    if json {
        let mut value =
            serde_json::to_value(&outcome).map_err(|err| format!("序列化失败：{err}"))?;
        if let Some(object) = value.as_object_mut() {
            object.insert("tracking_id".to_string(), serde_json::json!(tracking_id));
            object.insert(
                "host".to_string(),
                serde_json::json!({
                    "instance_id": client.instance_id(),
                    "address": client.address(),
                }),
            );
        }
        let rendered = serde_json::to_string(&value).map_err(|err| format!("序列化失败：{err}"))?;
        return Ok(format!("{rendered}\n"));
    }
    let mut out = String::new();
    let _ = writeln!(out, "{}", host_line(&client));
    let _ = writeln!(
        out,
        "发送意图 {}  草稿 {}  文本修订 {}",
        outcome.send_intent_id, outcome.draft_id, outcome.text_revision
    );
    let _ = writeln!(
        out,
        "依据证据修订 {}  渠道 {}  状态 {}",
        outcome.evidence_revision, outcome.target_channel, outcome.status
    );
    match outcome.delivery_status {
        DeliveryStatus::Unknown => {
            let _ = writeln!(
                out,
                "送达状态 unknown：本次只登记意图，**没有渠道调用、没有外发**；渠道结果要另查。"
            );
        }
    }
    if outcome.replayed {
        let _ = writeln!(out, "本次是重放：返回首次受理的结果，没有第二个意图。");
    }
    Ok(out)
}

// ---------------------------------------------------------------------------
// bod tracking send-check / send-reconcile
// ---------------------------------------------------------------------------

/// `bod tracking send-check`：出站工作者的重验点，**不执行外发**。
///
/// 走 `POST /api/v1/delivery-send-intents/{id}/check`。请求只带意图 ID：
/// 草稿、修订、证据、通道全由宿主从库里读——让命令行声明「我认为发的是第几版」
/// 正是双点重验要挡的事。
///
/// 重验通过只表示可以进入渠道；真实文件写出走 `bod tracking dispatch`。
pub fn send_check(flags: &[String]) -> Result<String, String> {
    use bod_app::delivery_api::SendCheckResponse;

    let mut descriptor: Option<PathBuf> = None;
    let mut intent: Option<String> = None;
    let mut correlation: Option<String> = None;
    let mut decided_at: Option<String> = None;
    let mut json = false;
    let mut index = 0;
    while index < flags.len() {
        match flags[index].as_str() {
            "--descriptor" => {
                descriptor = Some(PathBuf::from(arg(flags, index, "--descriptor")?));
                index += 2;
            }
            "--intent" => {
                intent = Some(arg(flags, index, "--intent")?);
                index += 2;
            }
            "--correlation" => {
                correlation = Some(arg(flags, index, "--correlation")?);
                index += 2;
            }
            "--decided-at" => {
                decided_at = Some(arg(flags, index, "--decided-at")?);
                index += 2;
            }
            "--json" => {
                json = true;
                index += 1;
            }
            flag @ ("--db" | "--company" | "--as") => {
                return Err(refuse_legacy_flag("send-check", flag));
            }
            other => {
                return Err(format!(
                    "tracking send-check 不支持参数 {other}\n\n{}",
                    usage()
                ));
            }
        }
    }

    let intent = intent.ok_or_else(|| {
        format!(
            "tracking send-check 需要 --intent <发送意图>\n\n{}",
            usage()
        )
    })?;
    let mut payload = serde_json::json!({});
    if let Some(object) = payload.as_object_mut() {
        for (name, value) in [("correlation_id", correlation), ("decided_at", decided_at)] {
            if let Some(value) = value {
                object.insert(name.to_string(), serde_json::json!(value));
            }
        }
    }
    let path = format!("/api/v1/delivery-send-intents/{intent}/check");
    let (client, status, body) = post_to_host(descriptor, &path, &payload)?;
    if status != 200 {
        let (code, reason) = rejection_fields(&body);
        let hint = match code.as_str() {
            // 阻断不是回滚式拒绝：意图与草稿已经转待重审，别让人以为「重跑一次就好」。
            "SEND_BLOCKED" => format!(
                "\n下一步：意图 {intent} 与草稿已转待重审、仍可查；核对差异后重新审签。\
                 不要重发旧意图。"
            ),
            "SEND_INTENT_NOT_FOUND" => {
                format!(
                    "\n下一步：确认意图 ID {intent} 有没有抄错。`bod tracking send` 的回执里带 send_intent_id。"
                )
            }
            "SEND_NOT_RELEASE_OPERATOR" => "\n下一步：发送需要发布操作人授权。请管理员用 \
                 `bod release-operator` 登记本机主体，或换有权限的账户。"
                .to_string(),
            "BOD_API_DENIED" => "\n下一步：宿主没有可用的主体或写端口。用本机账户重新启动 \
                 `bod serve --db <库>`。"
                .to_string(),
            _ => String::new(),
        };
        return Err(rejection_message(&code, &reason, &hint));
    }
    let outcome: SendCheckResponse =
        serde_json::from_str(&body).map_err(|_| unreadable_receipt(&body))?;

    if json {
        let mut value =
            serde_json::to_value(&outcome).map_err(|err| format!("序列化失败：{err}"))?;
        if let Some(object) = value.as_object_mut() {
            object.insert(
                "host".to_string(),
                serde_json::json!({
                    "instance_id": client.instance_id(),
                    "address": client.address(),
                }),
            );
        }
        let rendered = serde_json::to_string(&value).map_err(|err| format!("序列化失败：{err}"))?;
        return Ok(format!("{rendered}\n"));
    }
    let mut out = String::new();
    let _ = writeln!(out, "{}", host_line(&client));
    let _ = writeln!(
        out,
        "发送意图 {}  重验通过 {}",
        outcome.send_intent_id, outcome.ready
    );
    let _ = writeln!(out, "{}", outcome.note);
    Ok(out)
}

// ---------------------------------------------------------------------------
// bod tracking upload
// ---------------------------------------------------------------------------

/// `bod tracking upload`：把已审草稿正文写进已登记的本地目录（P8 2.2 的第二时点）。
///
/// 走 `POST /api/v1/delivery-send-intents/{id}/dispatch`。**目的地只在
/// `bod channel register --path` 时绑定**，所以本命令不接受 `--path`：命令行再指定
/// 一次目录，等于把「东西投到另一个地方」降级成一次参数手误。同样不接受
/// `--digest` / `--commit`——摘要必须由写出后读回得到，否则回执证明的是调用方的说法。
///
/// 结果未知不得重发：判定在宿主（`outbox.status` 是 `unknown`/`dispatched` 就拒），
/// 客户端只把拒绝码翻成「先去对账」。
pub fn upload(flags: &[String]) -> Result<String, String> {
    use bod_app::delivery_api::DispatchSendResponse;

    let mut descriptor: Option<PathBuf> = None;
    let mut intent: Option<String> = None;
    let mut project: Option<String> = None;
    let mut connection: Option<String> = None;
    let mut correlation: Option<String> = None;
    let mut decided_at: Option<String> = None;
    let mut json = false;
    let mut index = 0;
    while index < flags.len() {
        match flags[index].as_str() {
            "--descriptor" => {
                descriptor = Some(PathBuf::from(arg(flags, index, "--descriptor")?));
                index += 2;
            }
            "--intent" => {
                intent = Some(arg(flags, index, "--intent")?);
                index += 2;
            }
            "--project" => {
                project = Some(arg(flags, index, "--project")?);
                index += 2;
            }
            "--connection" => {
                connection = Some(arg(flags, index, "--connection")?);
                index += 2;
            }
            "--correlation" => {
                correlation = Some(arg(flags, index, "--correlation")?);
                index += 2;
            }
            "--decided-at" => {
                decided_at = Some(arg(flags, index, "--decided-at")?);
                index += 2;
            }
            "--json" => {
                json = true;
                index += 1;
            }
            flag @ ("--db" | "--company" | "--as") => {
                return Err(refuse_legacy_flag("upload", flag));
            }
            // 不是「还不支持」，是「语义上不该存在」：目的地由渠道登记决定。
            "--path" => {
                return Err(
                    "tracking upload 不接受 --path：目的地目录在 `bod channel register --path` \
                     时绑定，外发时不得另指一个目录（否则同一渠道的旧登记可以被绕过）。\n\
                     下一步：要换目录，先 `bod channel revoke` 撤销旧登记，再按新目录 \
                     `bod channel register --path` 重新登记——目的地只在登记那一步决定。"
                        .to_string(),
                );
            }
            "--digest" | "--commit" => {
                return Err(
                    "tracking upload 不接受调用方声称的摘要：必须由写出后读回得到。".to_string(),
                );
            }
            other => {
                return Err(format!("tracking upload 不支持参数 {other}\n\n{}", usage()));
            }
        }
    }
    let intent =
        intent.ok_or_else(|| format!("tracking upload 需要 --intent <发送意图>\n\n{}", usage()))?;
    let project =
        project.ok_or_else(|| format!("tracking upload 需要 --project <项目>\n\n{}", usage()))?;
    let connection = connection.ok_or_else(|| {
        format!(
            "tracking upload 需要 --connection <已登记渠道>\n\n{}",
            usage()
        )
    })?;

    let payload = serde_json::json!({
        "project_id": project,
        "channel_id": connection,
        "correlation_id": correlation,
        "decided_at": decided_at,
    });
    let path = format!("/api/v1/delivery-send-intents/{intent}/dispatch");
    let (client, status, body) = post_to_host(descriptor, &path, &payload)?;
    if status != 200 {
        let (code, reason) = rejection_fields(&body);
        let hint = match code.as_str() {
            "FILE_UPLOAD_UNKNOWN_NO_RESEND" => format!(
                "\n下一步：先 `bod tracking send-reconcile --intent {intent} --result \
                 unknown|not-dispatched`，不要再 upload。"
            ),
            "FILE_UPLOAD_UNAUTHORIZED" => {
                "\n下一步：本机主体不在发布操作人名单里。由公司管理者用 `bod operator add` \
                 登记（CLI 上写不出别的归属）。"
                    .to_string()
            }
            "FILE_UPLOAD_NOT_REGISTERED" => format!(
                "\n下一步：渠道 {connection} 还没登记，先 `bod channel register --project <项目> \
                 --channel-id {connection} --path <目录>`。"
            ),
            "FILE_UPLOAD_CHANNEL_REVOKED" => format!(
                "\n下一步：渠道 {connection} 已撤销，旧身份不得再指向目的地；按现目录重新登记。"
            ),
            "FILE_UPLOAD_IDENTITY_MISMATCH" => {
                "\n下一步：登记时的目录身份与现在的不一致（目录被替换或挂载换了）。核对清楚正确 \
                 目录后，`bod channel revoke` 撤销旧登记，再按现目录 `bod channel register --path` \
                 重新登记。"
                    .to_string()
            }
            "FILE_UPLOAD_CHANNEL_MISMATCH" => format!(
                "\n下一步：意图绑定的不是 {connection}。用 `--connection` 传回它原本的通道。"
            ),
            "FILE_UPLOAD_SCOPE_MISMATCH" => format!(
                "\n下一步：渠道 {connection} 不属于项目 {project}；确认 --project 与登记时一致。"
            ),
            "FILE_UPLOAD_DEST_CONFLICT" => {
                "\n下一步：目的地已有同名但内容不同的文件。本命令不覆盖：人工确认后清掉它，\
                 或换一条通道。"
                    .to_string()
            }
            "SEND_BLOCKED" => "\n下一步：草稿或意图已被转回待重审（授权、证据或目标变了）。读 \
                 `bod tracking --id <跟踪项>` 看当前状态，重审后再 send。"
                .to_string(),
            "FILE_UPLOAD_INTENT_NOT_FOUND" | "BOD_NOT_FOUND" => {
                format!("\n下一步：核对发送意图 ID {intent} 有没有抄错。")
            }
            "BOD_API_DENIED" => "\n下一步：宿主没有可用的主体或写端口。用本机账户重新启动 \
                 `bod serve --db <库>`。"
                .to_string(),
            _ => String::new(),
        };
        return Err(rejection_message(&code, &reason, &hint));
    }
    let receipt: DispatchSendResponse =
        serde_json::from_str(&body).map_err(|_| unreadable_receipt(&body))?;

    if json {
        let mut value =
            serde_json::to_value(&receipt).map_err(|err| format!("序列化失败：{err}"))?;
        if let Some(object) = value.as_object_mut() {
            object.insert(
                "host".to_string(),
                serde_json::json!({
                    "instance_id": client.instance_id(),
                    "address": client.address(),
                }),
            );
        }
        let rendered = serde_json::to_string(&value).map_err(|err| format!("序列化失败：{err}"))?;
        return Ok(format!("{rendered}\n"));
    }
    let mut out = String::new();
    let _ = writeln!(out, "{}", host_line(&client));
    let _ = writeln!(
        out,
        "发送意图 {}  渠道 {}  文件 {}  sha256 {}",
        receipt.send_intent_id, receipt.channel_id, receipt.dest_file, receipt.content_sha256
    );
    let _ = writeln!(
        out,
        "外调 {}  状态 {}",
        receipt.outbound_calls,
        match receipt.delivery_status {
            bod_app::delivery_api::DispatchDeliveryStatus::Confirmed => "confirmed",
        }
    );
    if receipt.replayed {
        let _ = writeln!(out, "本次是重放：已有回执，没有再次写入。");
    }
    Ok(out)
}

/// `bod tracking send-reconcile`：回包丢失后的对账登记，**不推断送达**。
///
/// 走 `POST /api/v1/delivery-send-intents/{id}/reconcile`。只接受
/// `unknown` 与 `not-dispatched`：渠道是否送达必须另有查证记录，
/// 「口头 delivered」不入库，也不会触发补发。
pub fn send_reconcile(flags: &[String]) -> Result<String, String> {
    use bod_app::delivery_api::SendReconcileResponse;

    let mut descriptor: Option<PathBuf> = None;
    let mut intent: Option<String> = None;
    let mut result: Option<String> = None;
    let mut correlation: Option<String> = None;
    let mut decided_at: Option<String> = None;
    let mut json = false;
    let mut index = 0;
    while index < flags.len() {
        match flags[index].as_str() {
            "--descriptor" => {
                descriptor = Some(PathBuf::from(arg(flags, index, "--descriptor")?));
                index += 2;
            }
            "--intent" => {
                intent = Some(arg(flags, index, "--intent")?);
                index += 2;
            }
            "--result" => {
                result = Some(arg(flags, index, "--result")?);
                index += 2;
            }
            "--correlation" => {
                correlation = Some(arg(flags, index, "--correlation")?);
                index += 2;
            }
            "--decided-at" => {
                decided_at = Some(arg(flags, index, "--decided-at")?);
                index += 2;
            }
            "--json" => {
                json = true;
                index += 1;
            }
            flag @ ("--db" | "--company" | "--as") => {
                return Err(refuse_legacy_flag("send-reconcile", flag));
            }
            other => {
                return Err(format!(
                    "tracking send-reconcile 不支持参数 {other}\n\n{}",
                    usage()
                ));
            }
        }
    }

    let intent = intent.ok_or_else(|| {
        format!(
            "tracking send-reconcile 需要 --intent <发送意图>\n\n{}",
            usage()
        )
    })?;
    let result = result.ok_or_else(|| {
        format!(
            "tracking send-reconcile 需要 --result unknown|not-dispatched\n\n{}",
            usage()
        )
    })?;
    // 本地先挡一次词法错误：这条拒绝不归属任何业务对象，宿主那边也没有事务可回滚。
    // 取值域由宿主的 `ReconcileResult` 定，这里只复述，不另立一份答案。
    if !matches!(result.as_str(), "unknown" | "not-dispatched") {
        return Err(format!(
            "对账结果 {result} 不允许：只接受 unknown 或 not-dispatched；\
             渠道送达必须另有查证记录，不能口头写 confirmed（SEND_RECONCILE_RESULT_INVALID）"
        ));
    }
    let mut payload = serde_json::json!({ "result": result });
    if let Some(object) = payload.as_object_mut() {
        for (name, value) in [("correlation_id", correlation), ("decided_at", decided_at)] {
            if let Some(value) = value {
                object.insert(name.to_string(), serde_json::json!(value));
            }
        }
    }
    let path = format!("/api/v1/delivery-send-intents/{intent}/reconcile");
    let (client, status, body) = post_to_host(descriptor, &path, &payload)?;
    if status != 200 {
        let (code, reason) = rejection_fields(&body);
        let hint = match code.as_str() {
            "SEND_INTENT_NOT_FOUND" => {
                format!(
                    "\n下一步：确认意图 ID {intent} 有没有抄错。`bod tracking send` 的回执里带 send_intent_id。"
                )
            }
            "SEND_INTENT_STATE" => "\n下一步：意图已转待重审，说明它已经被判过「未进入渠道」。\
                 重走发送请重新审签，不要再用对账改状态。"
                .to_string(),
            "SEND_CHANNEL_UNBOUND" => "\n下一步：意图绑定的通道在出站台账里没有对应条目。\
                 先核对 outbox 与意图，不要按另一行派发。"
                .to_string(),
            "BOD_API_DENIED" => "\n下一步：宿主没有可用的主体或写端口。用本机账户重新启动 \
                 `bod serve --db <库>`。"
                .to_string(),
            _ => String::new(),
        };
        return Err(rejection_message(&code, &reason, &hint));
    }
    let outcome: SendReconcileResponse =
        serde_json::from_str(&body).map_err(|_| unreadable_receipt(&body))?;

    if json {
        let mut value =
            serde_json::to_value(&outcome).map_err(|err| format!("序列化失败：{err}"))?;
        if let Some(object) = value.as_object_mut() {
            object.insert(
                "host".to_string(),
                serde_json::json!({
                    "instance_id": client.instance_id(),
                    "address": client.address(),
                }),
            );
        }
        let rendered = serde_json::to_string(&value).map_err(|err| format!("序列化失败：{err}"))?;
        return Ok(format!("{rendered}\n"));
    }
    let mut out = String::new();
    let _ = writeln!(out, "{}", host_line(&client));
    let _ = writeln!(
        out,
        "发送意图 {}  对账 {}",
        outcome.send_intent_id, outcome.result
    );
    let _ = writeln!(out, "意图状态 {}  送达状态 unknown", outcome.intent_status);
    let _ = writeln!(out, "{}", outcome.note);
    Ok(out)
}

// ---------------------------------------------------------------------------
// bod tracking correct
// ---------------------------------------------------------------------------

/// `bod tracking correct`：追加一条更正（P8 6.x）。撤回与替代是两种不同的对象。
///
/// 覆盖范围恒为 `partial`，状态恒为 `open`：没有渠道回执时任何下游列表都不能证明穷举。
/// 这不是保守，是「不知道就是不知道」——写成 `complete` 会让未通知到的客户看起来已知会。
pub fn correct(flags: &[String]) -> Result<String, String> {
    use bod_app::delivery_api::{
        CorrectionOperationCode, DeliveryCorrectionRequest, DeliveryCorrectionResponse, TargetRef,
    };

    let mut descriptor: Option<PathBuf> = None;
    let mut tracking_id: Option<String> = None;
    let mut key: Option<String> = None;
    let mut previous: Option<String> = None;
    let mut operation: Option<bod_app::delivery_correction::CorrectionOperation> = None;
    let mut reason: Option<String> = None;
    let mut replacement = String::new();
    let mut targets: Vec<TargetRef> = Vec::new();
    let mut downstreams: Vec<String> = Vec::new();
    let mut downstream_open = false;
    let mut correlation: Option<String> = None;
    let mut decided_at: Option<String> = None;
    let mut json = false;
    let mut index = 0;
    while index < flags.len() {
        match flags[index].as_str() {
            "--descriptor" => {
                descriptor = Some(PathBuf::from(arg(flags, index, "--descriptor")?));
                index += 2;
            }
            "--id" => {
                tracking_id = Some(arg(flags, index, "--id")?);
                index += 2;
            }
            "--key" => {
                key = Some(arg(flags, index, "--key")?);
                index += 2;
            }
            "--previous" => {
                previous = Some(arg(flags, index, "--previous")?);
                index += 2;
            }
            "--operation" => {
                let raw = arg(flags, index, "--operation")?;
                operation = Some(
                    bod_app::delivery_correction::CorrectionOperation::parse(&raw).ok_or_else(
                        || format!("--operation 只接受 withdraw、supersede 或 reject，收到 {raw}"),
                    )?,
                );
                index += 2;
            }
            "--reason" => {
                reason = Some(arg(flags, index, "--reason")?);
                index += 2;
            }
            "--replacement" => {
                replacement = arg(flags, index, "--replacement")?;
                index += 2;
            }
            "--target" => {
                targets.push(crate::parse_target(&arg(flags, index, "--target")?)?);
                index += 2;
            }
            "--downstream" => {
                downstreams.push(arg(flags, index, "--downstream")?);
                index += 2;
            }
            "--downstream-open" => {
                downstream_open = true;
                index += 1;
            }
            "--correlation" => {
                correlation = Some(arg(flags, index, "--correlation")?);
                index += 2;
            }
            "--decided-at" => {
                decided_at = Some(arg(flags, index, "--decided-at")?);
                index += 2;
            }
            "--json" => {
                json = true;
                index += 1;
            }
            flag @ ("--db" | "--company" | "--as") => {
                return Err(refuse_legacy_flag("correct", flag));
            }
            other => {
                return Err(format!(
                    "tracking correct 不支持参数 {other}\n\n{}",
                    usage()
                ));
            }
        }
    }
    let tracking_id =
        tracking_id.ok_or_else(|| format!("tracking correct 需要 --id <跟踪项>\n\n{}", usage()))?;
    let key = key.ok_or_else(|| format!("tracking correct 需要 --key <幂等键>\n\n{}", usage()))?;
    let previous = previous
        .ok_or_else(|| format!("tracking correct 需要 --previous <发送意图>\n\n{}", usage()))?;
    let operation =
        operation.ok_or_else(|| format!("tracking correct 需要 --operation\n\n{}", usage()))?;
    let reason =
        reason.ok_or_else(|| format!("tracking correct 需要 --reason <原因>\n\n{}", usage()))?;

    let request = DeliveryCorrectionRequest {
        previous_send_intent_id: previous,
        operation: match operation {
            bod_app::delivery_correction::CorrectionOperation::Withdraw => {
                CorrectionOperationCode::Withdraw
            }
            bod_app::delivery_correction::CorrectionOperation::Supersede => {
                CorrectionOperationCode::Supersede
            }
            bod_app::delivery_correction::CorrectionOperation::Reject => {
                CorrectionOperationCode::Reject
            }
        },
        reason,
        affected: targets,
        // 空串等于没给：`withdraw` 必须省略 `--replacement`，给空串与给一个不存在的 ID
        // 不是同一件事，前者是「没有替代」，后者是「替代丢了」。
        replacement_draft_id: (!replacement.trim().is_empty()).then(|| replacement.clone()),
        known_downstreams: downstreams,
        downstreams_open: downstream_open,
        idempotency_key: key,
        correlation_id: correlation.clone(),
        decided_at: decided_at.clone(),
    };
    let payload = serde_json::to_value(&request).map_err(|err| format!("序列化失败：{err}"))?;
    let path = format!("/api/v1/delivery-tracking/{tracking_id}/corrections");
    let (client, status, body) = post_to_host(descriptor, &path, &payload)?;
    if status != 200 {
        let (code, reason) = rejection_fields(&body);
        let hint = match code.as_str() {
            "CORRECTION_PREVIOUS_NOT_FOUND" | "BOD_NOT_FOUND" => {
                "\n下一步：--previous 必须是 `bod tracking send` 返回的 send_intent_id，\
                 且属于这条跟踪项。"
                    .to_string()
            }
            "CORRECTION_REPLACEMENT_NOT_FOUND" => {
                "\n下一步：supersede 的 --replacement 必须是同一跟踪项下 \
                 `bod tracking draft` 产出的草稿 ID。"
                    .to_string()
            }
            "CORRECTION_TARGET_NOT_FOUND" => {
                "\n下一步：先用 `bod tracking link` 把该客户目标挂到这条跟踪项；\
                 更正不会凭空建客户记录。"
                    .to_string()
            }
            "CORRECTION_REPLACEMENT_REQUIRED" => {
                "\n下一步：supersede 必须给 --replacement；只要撤回请用 --operation withdraw。"
                    .to_string()
            }
            "CORRECTION_NO_AFFECTED_TARGET" => {
                "\n下一步：至少给一个 --target；没有目标的更正无法判断影响范围。".to_string()
            }
            _ => String::new(),
        };
        return Err(rejection_message(&code, &reason, &hint));
    }
    let outcome: DeliveryCorrectionResponse =
        serde_json::from_str(&body).map_err(|_| unreadable_receipt(&body))?;

    if json {
        let rendered =
            serde_json::to_string(&outcome).map_err(|err| format!("序列化失败：{err}"))?;
        return Ok(format!("{rendered}\n"));
    }
    let mut out = String::new();
    let _ = writeln!(out, "{}", host_line(&client));
    let _ = writeln!(
        out,
        "更正 {}  跟踪项 {}  操作 {}",
        outcome.correction_id,
        outcome.tracking_id,
        match outcome.operation {
            CorrectionOperationCode::Withdraw => "withdraw",
            CorrectionOperationCode::Supersede => "supersede",
            CorrectionOperationCode::Reject => "reject",
        }
    );
    let _ = writeln!(
        out,
        "被更正意图 {}  覆盖 partial  状态 open",
        outcome.previous_send_intent_id
    );
    let _ = writeln!(
        out,
        "受影响目标 {}  已知下游 {}（均为待通知，未尝试投递）",
        outcome.affected_count, outcome.downstream_count
    );
    if outcome.replayed {
        let _ = writeln!(out, "幂等重放：返回首次执行结果，未新增记录。");
    }
    Ok(out)
}

// ---------------------------------------------------------------------------
// bod tracking dispatch / dispatch-check
// ---------------------------------------------------------------------------

/// `bod tracking dispatch`：受理制品分发意图（P10 2.1）。只登记六项绑定，不外调。
///
/// 走 `POST /api/v1/delivery-tracking/{id}/dispatches`。这条与
/// `bod tracking send` 之后的文件外发**不是一回事**：它只回答「哪一版制品、
/// 经哪条获准通道、发往哪个目的地」，`delivery_status` 恒为 `unknown`。
///
/// 不接受 `--as`：主体由本机账户确定，自报会让对外动作的归属可改写。
pub fn dispatch(flags: &[String]) -> Result<String, String> {
    use bod_app::delivery_api::DispatchAcceptResponse;

    let mut descriptor: Option<PathBuf> = None;
    let mut tracking_id: Option<String> = None;
    let mut target_id: Option<String> = None;
    let mut project_id: Option<String> = None;
    let mut artifact_revision: Option<String> = None;
    let mut verdict: Option<String> = None;
    let mut verdict_evidence: Option<String> = None;
    let mut channel: Option<String> = None;
    let mut dest_environment: Option<String> = None;
    let mut dest_identity: Option<String> = None;
    let mut correlation: Option<String> = None;
    let mut decided_at: Option<String> = None;
    let mut json = false;
    let mut index = 0;
    while index < flags.len() {
        match flags[index].as_str() {
            "--descriptor" => {
                descriptor = Some(PathBuf::from(arg(flags, index, "--descriptor")?));
                index += 2;
            }
            "--id" => {
                tracking_id = Some(arg(flags, index, "--id")?);
                index += 2;
            }
            "--target" => {
                target_id = Some(arg(flags, index, "--target")?);
                index += 2;
            }
            "--project" => {
                project_id = Some(arg(flags, index, "--project")?);
                index += 2;
            }
            "--artifact-revision" => {
                artifact_revision = Some(arg(flags, index, "--artifact-revision")?);
                index += 2;
            }
            "--verdict" => {
                verdict = Some(arg(flags, index, "--verdict")?);
                index += 2;
            }
            "--verdict-evidence" => {
                verdict_evidence = Some(arg(flags, index, "--verdict-evidence")?);
                index += 2;
            }
            "--channel" => {
                channel = Some(arg(flags, index, "--channel")?);
                index += 2;
            }
            "--dest-environment" => {
                dest_environment = Some(arg(flags, index, "--dest-environment")?);
                index += 2;
            }
            "--dest-identity" => {
                dest_identity = Some(arg(flags, index, "--dest-identity")?);
                index += 2;
            }
            "--correlation" => {
                correlation = Some(arg(flags, index, "--correlation")?);
                index += 2;
            }
            "--decided-at" => {
                decided_at = Some(arg(flags, index, "--decided-at")?);
                index += 2;
            }
            "--json" => {
                json = true;
                index += 1;
            }
            flag @ ("--db" | "--company" | "--as") => {
                return Err(refuse_legacy_flag("dispatch", flag));
            }
            other => {
                return Err(format!(
                    "tracking dispatch 不支持参数 {other}\n\n{}",
                    usage()
                ));
            }
        }
    }

    let tracking_id = tracking_id
        .ok_or_else(|| format!("tracking dispatch 需要 --id <跟踪项>\n\n{}", usage()))?;
    let target_id = target_id
        .ok_or_else(|| format!("tracking dispatch 需要 --target <目标 ID>\n\n{}", usage()))?;
    let project_id = project_id
        .ok_or_else(|| format!("tracking dispatch 需要 --project <项目>\n\n{}", usage()))?;
    let artifact_revision = artifact_revision.ok_or_else(|| {
        format!(
            "tracking dispatch 需要 --artifact-revision <已接受制品版本>\n\n{}",
            usage()
        )
    })?;
    let verdict = verdict
        .ok_or_else(|| format!("tracking dispatch 需要 --verdict <当前判定>\n\n{}", usage()))?;
    let verdict_evidence = verdict_evidence.ok_or_else(|| {
        format!(
            "tracking dispatch 需要 --verdict-evidence <判定依据的证据修订>\n\n{}",
            usage()
        )
    })?;
    let channel = channel
        .ok_or_else(|| format!("tracking dispatch 需要 --channel <获准通道>\n\n{}", usage()))?;
    let dest_environment = dest_environment.ok_or_else(|| {
        format!(
            "tracking dispatch 需要 --dest-environment <环境>\n\n{}",
            usage()
        )
    })?;
    let dest_identity = dest_identity.ok_or_else(|| {
        format!(
            "tracking dispatch 需要 --dest-identity <部署身份>\n\n{}",
            usage()
        )
    })?;

    let payload = serde_json::json!({
        "project_id": project_id,
        "target_id": target_id,
        "artifact_revision": artifact_revision,
        "verdict": verdict,
        "verdict_evidence_revision": verdict_evidence,
        "channel": channel,
        "dest_environment": dest_environment,
        "dest_identity": dest_identity,
        "correlation_id": correlation,
        "decided_at": decided_at,
    });
    let path = format!("/api/v1/delivery-tracking/{tracking_id}/dispatches");
    let (client, status, body) = post_to_host(descriptor, &path, &payload)?;
    if status != 200 {
        let (code, reason) = rejection_fields(&body);
        let hint = match code.as_str() {
            "DISPATCH_ARTIFACT_NOT_ACCEPTED" => {
                "\n下一步：先接受该制品版本，再带着同一修订来分发。".to_string()
            }
            "DISPATCH_VERDICT_MISSING" | "DISPATCH_VERDICT_MISMATCH" => format!(
                "\n下一步：用 `bod tracking --descriptor <描述文件> --id {tracking_id} --json` \
                 读当前判定再回传。"
            ),
            "DISPATCH_EVIDENCE_REVISION_MISMATCH" => format!(
                "\n下一步：证据修订也跟着变了。重读目标 `{target_id}` 的当前证据修订再提交。"
            ),
            "DISPATCH_TARGET_UNAUTHORIZED"
            | "DISPATCH_APPROVAL_REQUIRED"
            | "DISPATCH_POLICY_MISSING" => {
                "\n下一步：由项目负责人授予该目的地（必要时留下逐次批准）后再受理。".to_string()
            }
            "DISPATCH_TRACKING_NOT_FOUND" => {
                format!("\n下一步：确认跟踪项 ID {tracking_id} 有没有抄错。")
            }
            "BOD_API_DENIED" => "\n下一步：宿主没有可用的主体或写端口。用本机账户重新启动 \
                 `bod serve --db <库>`。"
                .to_string(),
            _ => String::new(),
        };
        return Err(rejection_message(&code, &reason, &hint));
    }
    let outcome: DispatchAcceptResponse =
        serde_json::from_str(&body).map_err(|_| unreadable_receipt(&body))?;

    if json {
        let mut value =
            serde_json::to_value(&outcome).map_err(|err| format!("序列化失败：{err}"))?;
        if let Some(object) = value.as_object_mut() {
            object.insert(
                "host".to_string(),
                serde_json::json!({
                    "instance_id": client.instance_id(),
                    "address": client.address(),
                }),
            );
        }
        let rendered = serde_json::to_string(&value).map_err(|err| format!("序列化失败：{err}"))?;
        return Ok(format!("{rendered}\n"));
    }
    let mut out = String::new();
    let _ = writeln!(out, "{}", host_line(&client));
    let _ = writeln!(
        out,
        "分发意图 {}  目标 {}  制品 {}",
        outcome.dispatch_id, outcome.target_id, outcome.artifact_revision
    );
    let _ = writeln!(
        out,
        "判定 {}  通道 {}  目的地 {}:{}",
        outcome.verdict, outcome.channel, outcome.dest_environment, outcome.dest_identity
    );
    let _ = writeln!(
        out,
        "送达状态 unknown：本次只登记意图，**没有渠道调用、没有外发**。"
    );
    if outcome.replayed {
        let _ = writeln!(
            out,
            "本次是重放：同一组绑定返回首次受理的结果，没有第二行。"
        );
    }
    Ok(out)
}

/// `bod tracking dispatch-check`：出站前按原绑定重验（P10 2.2）。不外发。
///
/// 走 `POST /api/v1/delivery-dispatches/{id}/check`。请求只带意图 ID：
/// 绑定、通道策略与当前判定全由宿主读——让命令行声明「绑的是哪个目的地」
/// 正是双点重验要挡的事。
pub fn dispatch_check(flags: &[String]) -> Result<String, String> {
    use bod_app::delivery_api::DispatchCheckResponse;

    let mut descriptor: Option<PathBuf> = None;
    let mut dispatch_id: Option<String> = None;
    let mut correlation: Option<String> = None;
    let mut decided_at: Option<String> = None;
    let mut json = false;
    let mut index = 0;
    while index < flags.len() {
        match flags[index].as_str() {
            "--descriptor" => {
                descriptor = Some(PathBuf::from(arg(flags, index, "--descriptor")?));
                index += 2;
            }
            "--dispatch" => {
                dispatch_id = Some(arg(flags, index, "--dispatch")?);
                index += 2;
            }
            "--correlation" => {
                correlation = Some(arg(flags, index, "--correlation")?);
                index += 2;
            }
            "--decided-at" => {
                decided_at = Some(arg(flags, index, "--decided-at")?);
                index += 2;
            }
            "--json" => {
                json = true;
                index += 1;
            }
            flag @ ("--db" | "--company" | "--as") => {
                return Err(refuse_legacy_flag("dispatch-check", flag));
            }
            other => {
                return Err(format!(
                    "tracking dispatch-check 不支持参数 {other}\n\n{}",
                    usage()
                ));
            }
        }
    }

    let dispatch_id = dispatch_id.ok_or_else(|| {
        format!(
            "tracking dispatch-check 需要 --dispatch <分发意图>\n\n{}",
            usage()
        )
    })?;
    let mut payload = serde_json::json!({});
    if let Some(object) = payload.as_object_mut() {
        for (name, value) in [("correlation_id", correlation), ("decided_at", decided_at)] {
            if let Some(value) = value {
                object.insert(name.to_string(), serde_json::json!(value));
            }
        }
    }
    let path = format!("/api/v1/delivery-dispatches/{dispatch_id}/check");
    let (client, status, body) = post_to_host(descriptor, &path, &payload)?;
    if status != 200 {
        let (code, reason) = rejection_fields(&body);
        let hint = match code.as_str() {
            // 阻断不是回滚式拒绝：意图已转待复核，别让人以为「重跑一次就好」。
            "DISPATCH_BLOCKED" => "\n下一步：分发意图已转待复核、仍可查；核对通道策略或当前判定\
                 后再重新受理。不要重发旧意图。"
                .to_string(),
            "DISPATCH_INTENT_NOT_FOUND" => format!(
                "\n下一步：确认分发意图 ID {dispatch_id} 有没有抄错。`bod tracking dispatch` 的回执里带 dispatch_id。"
            ),
            "DISPATCH_INTENT_STATE" => "\n下一步：这条意图已经不在 `prepared`，先读它的当前状态，\
                 不要拿旧状态再试。"
                .to_string(),
            "BOD_API_DENIED" => "\n下一步：宿主没有可用的主体或写端口。用本机账户重新启动 \
                 `bod serve --db <库>`。"
                .to_string(),
            _ => String::new(),
        };
        return Err(rejection_message(&code, &reason, &hint));
    }
    let outcome: DispatchCheckResponse =
        serde_json::from_str(&body).map_err(|_| unreadable_receipt(&body))?;

    if json {
        let mut value =
            serde_json::to_value(&outcome).map_err(|err| format!("序列化失败：{err}"))?;
        if let Some(object) = value.as_object_mut() {
            object.insert(
                "host".to_string(),
                serde_json::json!({
                    "instance_id": client.instance_id(),
                    "address": client.address(),
                }),
            );
        }
        let rendered = serde_json::to_string(&value).map_err(|err| format!("序列化失败：{err}"))?;
        return Ok(format!("{rendered}\n"));
    }
    let mut out = String::new();
    let _ = writeln!(out, "{}", host_line(&client));
    let _ = writeln!(
        out,
        "分发意图 {}  重验通过 {}",
        outcome.dispatch_id, outcome.ready
    );
    let _ = writeln!(out, "{}", outcome.note);
    Ok(out)
}

// ---------------------------------------------------------------------------
// bod tracking deploy-correct
// ---------------------------------------------------------------------------

/// `bod tracking deploy-correct`：受理部署纠正意图（P11 2.2 / MP-T6）。只登记，不外发。
///
/// 走 `POST /api/v1/delivery-dispatches/{id}/corrections`。与 `bod tracking correct`
/// （P8 答复更正）是两条命令：那边改的是「发给客户的答复」，绑发送意图与替代草稿；
/// 这边是「已落到环境的部署要回滚或重部署」，绑原分发行、要独立授权，原行只被引用
/// 不被改写（design D3）。
///
/// 四项输入刻意很少：原动作、获准修订、授予（必要时逐次批准）、幂等键。目标与目的地
/// 由原动作决定——命令行上再给一次，就等于把纠正变成一次新分发。
pub fn deploy_correct(flags: &[String]) -> Result<String, String> {
    use bod_app::delivery_api::DeployCorrectionResponse;

    let mut descriptor: Option<PathBuf> = None;
    let mut original: Option<String> = None;
    let mut revision: Option<String> = None;
    let mut grant: Option<String> = None;
    let mut approval: Option<String> = None;
    let mut key: Option<String> = None;
    let mut correlation: Option<String> = None;
    let mut decided_at: Option<String> = None;
    let mut json = false;
    let mut index = 0;
    while index < flags.len() {
        match flags[index].as_str() {
            "--descriptor" => {
                descriptor = Some(PathBuf::from(arg(flags, index, "--descriptor")?));
                index += 2;
            }
            "--dispatch" => {
                original = Some(arg(flags, index, "--dispatch")?);
                index += 2;
            }
            "--revision" => {
                revision = Some(arg(flags, index, "--revision")?);
                index += 2;
            }
            "--grant" => {
                grant = Some(arg(flags, index, "--grant")?);
                index += 2;
            }
            "--approval" => {
                approval = Some(arg(flags, index, "--approval")?);
                index += 2;
            }
            "--key" => {
                key = Some(arg(flags, index, "--key")?);
                index += 2;
            }
            "--correlation" => {
                correlation = Some(arg(flags, index, "--correlation")?);
                index += 2;
            }
            "--decided-at" => {
                decided_at = Some(arg(flags, index, "--decided-at")?);
                index += 2;
            }
            "--json" => {
                json = true;
                index += 1;
            }
            flag @ ("--db" | "--company" | "--as") => {
                return Err(refuse_legacy_flag("deploy-correct", flag));
            }
            // 不是「不支持」，是「语义上不该存在」：原动作已经定了目标与目的地，
            // 再来一个就成了另一次分发。所以先说清为什么，而不是给一句参数错误。
            flag @ ("--target" | "--dest-environment" | "--dest-identity") => {
                return Err(format!(
                    "deploy-correct 不接受 {flag}：纠正只能针对原动作的那个目标与目的地，\
                     另行指定就等于把纠正变成一次新分发。"
                ));
            }
            other => {
                return Err(format!(
                    "tracking deploy-correct 不支持参数 {other}\n\n{}",
                    usage()
                ));
            }
        }
    }

    let original = original.ok_or_else(|| {
        format!(
            "tracking deploy-correct 需要 --dispatch <原分发意图>\n\n{}",
            usage()
        )
    })?;
    let revision = revision.ok_or_else(|| {
        format!(
            "tracking deploy-correct 需要 --revision <获准修订>\n\n{}",
            usage()
        )
    })?;
    let grant = grant.ok_or_else(|| {
        format!(
            "tracking deploy-correct 需要 --grant <部署授予>\n\n{}",
            usage()
        )
    })?;
    let key =
        key.ok_or_else(|| format!("tracking deploy-correct 需要 --key <幂等键>\n\n{}", usage()))?;

    let payload = serde_json::json!({
        "approved_revision": revision,
        "grant_id": grant,
        "approval_id": approval,
        "idempotency_key": key,
        "correlation_id": correlation,
        "decided_at": decided_at,
    });
    let path = format!("/api/v1/delivery-dispatches/{original}/corrections");
    let (client, status, body) = post_to_host(descriptor, &path, &payload)?;
    if status != 200 {
        let (code, reason) = rejection_fields(&body);
        let hint = match code.as_str() {
            // 「未知先对账」是这条命令的核心判定，提示必须给出下一步而不是「被拒了」。
            "DEPLOY_CORRECTION_ORIGINAL_UNKNOWN" => format!(
                "\n下一步：先用回执或环境证据确认分发 {original} 到底有没有落地；\
                 对账完成前既不要重发，也不要另起纠正。"
            ),
            "DEPLOY_CORRECTION_ORIGINAL_NOT_FOUND" => {
                "\n下一步：核对 --dispatch 是否抄错；该跟踪项的分发记录可用 \
                 `bod tracking versions` 查看。"
                    .to_string()
            }
            "DEPLOY_CORRECTION_REVISION_NOT_ACCEPTED" => {
                "\n下一步：先接受该制品版本（验收记录未被取代），再带着同一修订来纠正。"
                    .to_string()
            }
            "DEPLOY_CORRECTION_GRANT_NOT_LIVE"
            | "DEPLOY_CORRECTION_APPROVAL_REQUIRED"
            | "DEPLOY_CORRECTION_APPROVAL_MISMATCH"
            | "DEPLOY_CORRECTION_POLICY_MISSING"
            | "DEPLOY_CORRECTION_POLICY_DISABLED" => {
                "\n下一步：由项目负责人为该目的地补一条当前有效的授予（必要时留下逐次批准）后再提交。"
                    .to_string()
            }
            "DEPLOY_CORRECTION_IDEMPOTENCY_CONFLICT" => {
                "\n下一步：重放请原样重提；要改内容就换 --key。".to_string()
            }
            "BOD_API_DENIED" => "\n下一步：宿主没有可用的主体或写端口。用本机账户重新启动 \
                 `bod serve --db <库>`。"
                .to_string(),
            _ => String::new(),
        };
        return Err(rejection_message(&code, &reason, &hint));
    }
    let outcome: DeployCorrectionResponse =
        serde_json::from_str(&body).map_err(|_| unreadable_receipt(&body))?;

    if json {
        let mut value =
            serde_json::to_value(&outcome).map_err(|err| format!("序列化失败：{err}"))?;
        if let Some(object) = value.as_object_mut() {
            object.insert(
                "host".to_string(),
                serde_json::json!({
                    "instance_id": client.instance_id(),
                    "address": client.address(),
                }),
            );
        }
        let rendered = serde_json::to_string(&value).map_err(|err| format!("序列化失败：{err}"))?;
        return Ok(format!("{rendered}\n"));
    }
    let mut out = String::new();
    let _ = writeln!(out, "{}", host_line(&client));
    let _ = writeln!(
        out,
        "纠正 {}  原分发 {}  目标 {}",
        outcome.correction_id, outcome.original_dispatch_id, outcome.target_id
    );
    let _ = writeln!(
        out,
        "获准修订 {}  目的地 {}:{}",
        outcome.approved_revision, outcome.dest_environment, outcome.dest_identity
    );
    let _ = writeln!(
        out,
        "{}",
        if outcome.replayed {
            "同一幂等键重放：未新增行，原分发行也未改写。"
        } else {
            "已登记纠正意图：原分发行未被改写；本次未外发，落地与否要看环境证据。"
        }
    );
    Ok(out)
}

// ---------------------------------------------------------------------------
// bod tracking delegate / delegate-revoke
// ---------------------------------------------------------------------------

/// `bod tracking delegate`：登记一条持续观察委任（P8 7.3.2）。
///
/// 委任回答的是「谁允许持续看哪个目标、看到什么时候」，不是「让某人执行什么」。
/// 六要素缺一不可：缺期限的持续观察不会自己停，缺预算的委任一登记就已耗尽。
///
/// 走 `POST /api/v1/delivery-tracking/{id}/delegations`。**目标必须已经挂在跟踪项上**——
/// 委任不能凭一次笔误建出客户记录，所以它和观察用同一道准入。
pub fn delegate(flags: &[String]) -> Result<String, String> {
    use bod_app::delivery_api::{DelegationCreateResponse, TargetRef};

    let mut descriptor: Option<PathBuf> = None;
    let mut tracking_id: Option<String> = None;
    let mut key: Option<String> = None;
    let mut target: Option<TargetRef> = None;
    let mut principal: Option<String> = None;
    let mut expires_at_raw: Option<String> = None;
    let mut frequency_secs: Option<i64> = None;
    let mut budget: Option<i64> = None;
    let mut allowed_actions: Vec<String> = Vec::new();
    let mut stop_conditions: Vec<String> = Vec::new();
    let mut correlation: Option<String> = None;
    let mut decided_at: Option<String> = None;
    let mut json = false;
    let mut index = 0;
    while index < flags.len() {
        match flags[index].as_str() {
            "--descriptor" => {
                descriptor = Some(PathBuf::from(arg(flags, index, "--descriptor")?));
                index += 2;
            }
            "--id" => {
                tracking_id = Some(arg(flags, index, "--id")?);
                index += 2;
            }
            "--key" => {
                key = Some(arg(flags, index, "--key")?);
                index += 2;
            }
            "--target" => {
                if target.is_some() {
                    return Err(
                        "delegate 只接受一个 --target：一条委任对应一个客户目标".to_string()
                    );
                }
                target = Some(parse_target(&arg(flags, index, "--target")?)?);
                index += 2;
            }
            "--principal" => {
                principal = Some(arg(flags, index, "--principal")?);
                index += 2;
            }
            "--expires-at" => {
                expires_at_raw = Some(arg(flags, index, "--expires-at")?);
                index += 2;
            }
            "--frequency-secs" => {
                frequency_secs = Some(
                    arg(flags, index, "--frequency-secs")?
                        .parse::<i64>()
                        .map_err(|err| format!("--frequency-secs 必须是整数秒：{err}"))?,
                );
                index += 2;
            }
            "--budget" => {
                budget = Some(
                    arg(flags, index, "--budget")?
                        .parse::<i64>()
                        .map_err(|err| format!("--budget 必须是整数条数：{err}"))?,
                );
                index += 2;
            }
            "--allowed-action" => {
                allowed_actions.push(arg(flags, index, "--allowed-action")?);
                index += 2;
            }
            "--stop-condition" => {
                stop_conditions.push(arg(flags, index, "--stop-condition")?);
                index += 2;
            }
            "--correlation" => {
                correlation = Some(arg(flags, index, "--correlation")?);
                index += 2;
            }
            "--decided-at" => {
                decided_at = Some(arg(flags, index, "--decided-at")?);
                index += 2;
            }
            "--json" => {
                json = true;
                index += 1;
            }
            flag @ ("--db" | "--company" | "--as") => {
                return Err(refuse_legacy_flag("delegate", flag));
            }
            other => {
                return Err(format!(
                    "tracking delegate 不支持参数 {other}\n\n{}",
                    usage()
                ));
            }
        }
    }

    let tracking_id = tracking_id
        .ok_or_else(|| format!("tracking delegate 需要 --id <跟踪项>\n\n{}", usage()))?;
    let key = key.ok_or_else(|| format!("tracking delegate 需要 --key <幂等键>\n\n{}", usage()))?;
    let target = target.ok_or_else(|| {
        format!(
            "tracking delegate 需要恰好一个 --target <客户>:<环境>[:<部署单元>]\n\n{}",
            usage()
        )
    })?;
    let principal = principal
        .ok_or_else(|| format!("tracking delegate 需要 --principal <主体>\n\n{}", usage()))?;
    let expires_at_raw = expires_at_raw.ok_or_else(|| {
        format!(
            "tracking delegate 需要 --expires-at <RFC3339>：没有期限的持续观察不会自己停\n\n{}",
            usage()
        )
    })?;
    // 本地先解析一次只为把话说清（哪一段不对、长什么样）；宿主入库前会再解析并规范化。
    let (expires_at, _) = bod_app::delivery_observation::parse_observed_at(&expires_at_raw)
        .map_err(|err| format!("{}（{}）", err.explain(), err.code()))?;
    let frequency_secs = frequency_secs.ok_or_else(|| {
        format!(
            "tracking delegate 需要 --frequency-secs <秒>\n\n{}",
            usage()
        )
    })?;
    let budget =
        budget.ok_or_else(|| format!("tracking delegate 需要 --budget <条数>\n\n{}", usage()))?;

    let mut payload = serde_json::json!({
        "idempotency_key": key,
        "target": target,
        "principal_id": principal,
        "expires_at": expires_at,
        "frequency_secs": frequency_secs,
        "budget": budget,
        "allowed_actions": allowed_actions,
        "stop_conditions": stop_conditions,
    });
    if let Some(object) = payload.as_object_mut() {
        for (name, value) in [("correlation_id", correlation), ("decided_at", decided_at)] {
            if let Some(value) = value {
                object.insert(name.to_string(), serde_json::json!(value));
            }
        }
    }
    let path = format!("/api/v1/delivery-tracking/{tracking_id}/delegations");
    let (client, status, body) = post_to_host(descriptor, &path, &payload)?;
    if status != 200 {
        let (code, reason) = rejection_fields(&body);
        let hint = match code.as_str() {
            "DELEGATION_TARGET_NOT_FOUND" => "\n下一步：先用 `bod tracking link` 把该目标挂到\
                 这条跟踪项；委任不会凭空建客户记录。"
                .to_string(),
            "BOD_NOT_FOUND" | "DELEGATION_NOT_FOUND" => format!(
                "\n下一步：跟踪项 {tracking_id} 在该宿主里不存在（或当前主体看不到）。\
                 先确认 ID。"
            ),
            "DELEGATION_ALREADY_REVOKED" => {
                "\n下一步：这条委任已撤销；历史仍可查。要恢复持续观察请登记一条新的委任。"
                    .to_string()
            }
            "BOD_API_DENIED" => "\n下一步：宿主没有可用的主体或写端口。用本机账户重新启动 \
                 `bod serve --db <库>`。"
                .to_string(),
            _ => String::new(),
        };
        return Err(rejection_message(&code, &reason, &hint));
    }
    let outcome: DelegationCreateResponse =
        serde_json::from_str(&body).map_err(|_| unreadable_receipt(&body))?;

    if json {
        let mut value =
            serde_json::to_value(&outcome).map_err(|err| format!("序列化失败：{err}"))?;
        if let Some(object) = value.as_object_mut() {
            object.insert(
                "host".to_string(),
                serde_json::json!({
                    "instance_id": client.instance_id(),
                    "address": client.address(),
                }),
            );
        }
        let rendered = serde_json::to_string(&value).map_err(|err| format!("序列化失败：{err}"))?;
        return Ok(format!("{rendered}\n"));
    }
    let mut out = String::new();
    let _ = writeln!(out, "{}", host_line(&client));
    let _ = writeln!(
        out,
        "委任 {}  跟踪项 {}  主体 {}",
        outcome.delegation_id, outcome.tracking_id, outcome.principal_id
    );
    let _ = writeln!(
        out,
        "目标 {}  至 {}  当前状态 {}",
        outcome.target_id, outcome.expires_at, outcome.state
    );
    if outcome.replayed {
        let _ = writeln!(out, "幂等重放：返回首次执行结果，未新增记录。");
    }
    Ok(out)
}

/// `bod tracking delegate-revoke`：撤销一条持续观察委任（P8 7.3.3）。
///
/// 撤销是**追加一条撤权事件**，原委任逐字不改：历史与「当时为什么撤」都要留着。
/// 走 `POST /api/v1/delivery-delegations/{id}/revoke`。
pub fn delegate_revoke(flags: &[String]) -> Result<String, String> {
    use bod_app::delivery_api::DelegationRevokeResponse;

    let mut descriptor: Option<PathBuf> = None;
    let mut delegation_id: Option<String> = None;
    let mut key: Option<String> = None;
    let mut reason: Option<String> = None;
    let mut correlation: Option<String> = None;
    let mut decided_at: Option<String> = None;
    let mut json = false;
    let mut index = 0;
    while index < flags.len() {
        match flags[index].as_str() {
            "--descriptor" => {
                descriptor = Some(PathBuf::from(arg(flags, index, "--descriptor")?));
                index += 2;
            }
            "--delegation" => {
                delegation_id = Some(arg(flags, index, "--delegation")?);
                index += 2;
            }
            "--key" => {
                key = Some(arg(flags, index, "--key")?);
                index += 2;
            }
            "--reason" => {
                reason = Some(arg(flags, index, "--reason")?);
                index += 2;
            }
            "--correlation" => {
                correlation = Some(arg(flags, index, "--correlation")?);
                index += 2;
            }
            "--decided-at" => {
                decided_at = Some(arg(flags, index, "--decided-at")?);
                index += 2;
            }
            "--json" => {
                json = true;
                index += 1;
            }
            flag @ ("--db" | "--company" | "--as") => {
                return Err(refuse_legacy_flag("delegate-revoke", flag));
            }
            other => {
                return Err(format!(
                    "tracking delegate-revoke 不支持参数 {other}\n\n{}",
                    usage()
                ));
            }
        }
    }

    let delegation_id = delegation_id.ok_or_else(|| {
        format!(
            "tracking delegate-revoke 需要 --delegation <委任 ID>\n\n{}",
            usage()
        )
    })?;
    let key = key.ok_or_else(|| {
        format!(
            "tracking delegate-revoke 需要 --key <幂等键>\n\n{}",
            usage()
        )
    })?;
    let reason = reason.ok_or_else(|| {
        format!(
            "tracking delegate-revoke 需要 --reason <原因>\n\n{}",
            usage()
        )
    })?;

    let mut payload = serde_json::json!({
        "idempotency_key": key,
        "reason": reason,
    });
    if let Some(object) = payload.as_object_mut() {
        for (name, value) in [("correlation_id", correlation), ("decided_at", decided_at)] {
            if let Some(value) = value {
                object.insert(name.to_string(), serde_json::json!(value));
            }
        }
    }
    let path = format!("/api/v1/delivery-delegations/{delegation_id}/revoke");
    let (client, status, body) = post_to_host(descriptor, &path, &payload)?;
    if status != 200 {
        let (code, reason_text) = rejection_fields(&body);
        let hint = match code.as_str() {
            "DELEGATION_ALREADY_REVOKED" => {
                "\n下一步：这条委任已撤销；历史仍可查。要恢复持续观察请登记一条新委任。".to_string()
            }
            "BOD_NOT_FOUND" | "DELEGATION_NOT_FOUND" => format!(
                "\n下一步：委任 {delegation_id} 在该宿主里不存在（或当前主体看不到）。\
                 先确认 ID。"
            ),
            "BOD_API_DENIED" => "\n下一步：宿主没有可用的主体或写端口。用本机账户重新启动 \
                 `bod serve --db <库>`。"
                .to_string(),
            _ => String::new(),
        };
        return Err(rejection_message(&code, &reason_text, &hint));
    }
    let outcome: DelegationRevokeResponse =
        serde_json::from_str(&body).map_err(|_| unreadable_receipt(&body))?;

    if json {
        let mut value =
            serde_json::to_value(&outcome).map_err(|err| format!("序列化失败：{err}"))?;
        if let Some(object) = value.as_object_mut() {
            object.insert(
                "host".to_string(),
                serde_json::json!({
                    "instance_id": client.instance_id(),
                    "address": client.address(),
                }),
            );
        }
        let rendered = serde_json::to_string(&value).map_err(|err| format!("序列化失败：{err}"))?;
        return Ok(format!("{rendered}\n"));
    }
    let mut out = String::new();
    let _ = writeln!(out, "{}", host_line(&client));
    let _ = writeln!(
        out,
        "委任 {}  已撤销 {}  时间 {}",
        outcome.delegation_id, outcome.revoked, outcome.revoked_at
    );
    if outcome.replayed {
        let _ = writeln!(out, "幂等重放：返回首次执行结果，未新增记录。");
    }
    Ok(out)
}

// ---------------------------------------------------------------------------
// bod tracking observe（上一轮迁移，本轮一并收拢到这里）
// ---------------------------------------------------------------------------

/// `bod tracking observe`：给某个客户目标登记一条观察（P8 7.5.3.3 第三条写入口）。
///
/// **谁在什么时候跑它**：操作者在「客户那边确实发生了什么」确定之后跑——连接器报了
/// 一次部署、现场把版本回滚了、离线安装的回执今天才拿到。它把「发生了什么」记到
/// 时间轴上，与 `import`（这件事在哪）和 `link`（对应我们哪段工作）三件事分开：
/// 三者常常不是同时知道的，合进一个命令就得逼操作者在一个还不知道的时刻填另一个。
///
/// 与 `bod observe` 的区别：那条读的是**宿主自身**的观测读数（队列、预算、交付计数），
/// 只读；这条往**某条交付**的证据时间轴上追加一行。
///
/// **写库的只有宿主**（切片 1 / 5.1）：本命令读描述文件、换会话密钥、把请求交给本机
/// `bod serve`，自己不 `SqliteStore::open`。没有宿主就是 `BOD_HOST_UNAVAILABLE`，
/// 不会退化成直连——「第二把写连接不存在」才叫唯一写者，靠约定禁止不算。
/// 因此 `--db` 与 `--company` 在这里被明确拒绝：库由宿主决定，公司由宿主的本机主体解析。
///
/// 三个判断写在这里，因为它们在命令行上会直接被使用者撞到：
///
/// 1. **`--observed-at` 必填**。业务时间是来源时间，不是入库时间。默认「现在」会让
///    晚到的补录把一周前的部署记成今天，于是「回滚是否晚于部署」翻结论，而且不报错。
/// 2. **没有 `--expected-version`**，也不推进版本。追加事实不是「照着某个状态做的决定」：
///    两个人同时各记一条，两条都该留下。`link` 要版本是因为它改关系集合，这里不改。
/// 3. **没有 `--authorized`**。授权范围是 §34.12 的判定结果；写入口给这个开关，
///    「授权」就变成被审者自己打的勾。未授权的人工补证不会让覆盖变成「已覆盖」，
///    这是安全的一侧——输出里明写，免得操作者以为补证生效了。
pub fn observe(flags: &[String]) -> Result<String, String> {
    use bod_app::delivery_api::{
        ArtifactRef, DeliveryObservationRequest, DeliveryObservationResponse,
        ObservationKind as ApiObservationKind, SourceRef, TargetRef,
    };
    use bod_app::delivery_tracking::{ContentKind, ObservationKind};
    use bod_app::host_client::HostClient;

    let mut descriptor: Option<std::path::PathBuf> = None;
    let mut tracking_id: Option<String> = None;
    let mut key: Option<String> = None;
    let mut targets: Vec<TargetRef> = Vec::new();
    let mut kind: Option<ObservationKind> = None;
    let mut content_kind: Option<ContentKind> = None;
    let mut observed_at_raw: Option<String> = None;
    let mut source_kind: Option<&'static str> = None;
    let mut source_ref = String::new();
    let mut source_revision: Option<String> = None;
    let mut artifact_revision: Option<String> = None;
    let mut digest = String::new();
    let mut revision = String::new();
    let mut note = String::new();
    let mut delegation_id: Option<String> = None;
    let mut correlation: Option<String> = None;
    let mut decided_at: Option<String> = None;
    let mut json = false;
    let mut index = 0;
    while index < flags.len() {
        match flags[index].as_str() {
            "--descriptor" => {
                descriptor = Some(std::path::PathBuf::from(flag_arg(
                    flags,
                    index,
                    "--descriptor",
                )?));
                index += 2;
            }
            "--id" => {
                tracking_id = Some(flag_arg(flags, index, "--id")?);
                index += 2;
            }
            "--key" => {
                key = Some(flag_arg(flags, index, "--key")?);
                index += 2;
            }
            "--target" => {
                targets.push(parse_target(&flag_arg(flags, index, "--target")?)?);
                index += 2;
            }
            "--delegation" => {
                delegation_id = Some(flag_arg(flags, index, "--delegation")?);
                index += 2;
            }
            "--kind" => {
                let raw = flag_arg(flags, index, "--kind")?;
                kind = Some(
                    ObservationKind::parse(&raw)
                        .map_err(|err| format!("{}（{}）", err.explain(), err.code()))?,
                );
                index += 2;
            }
            "--content-kind" => {
                let raw = flag_arg(flags, index, "--content-kind")?;
                content_kind = Some(
                    ContentKind::parse(&raw)
                        .map_err(|err| format!("{}（{}）", err.explain(), err.code()))?,
                );
                index += 2;
            }
            "--observed-at" => {
                observed_at_raw = Some(flag_arg(flags, index, "--observed-at")?);
                index += 2;
            }
            "--source-kind" => {
                let raw = flag_arg(flags, index, "--source-kind")?;
                source_kind = Some(
                    bod_app::delivery_tracking::parse_source_kind(&raw)
                        .map_err(|err| format!("{}（{}）", err.explain(), err.code()))?,
                );
                index += 2;
            }
            "--source-ref" => {
                source_ref = flag_arg(flags, index, "--source-ref")?;
                index += 2;
            }
            "--source-revision" => {
                source_revision = Some(flag_arg(flags, index, "--source-revision")?);
                index += 2;
            }
            "--artifact-revision" => {
                artifact_revision = Some(flag_arg(flags, index, "--artifact-revision")?);
                index += 2;
            }
            "--digest" => {
                digest = flag_arg(flags, index, "--digest")?;
                index += 2;
            }
            "--revision" => {
                revision = flag_arg(flags, index, "--revision")?;
                index += 2;
            }
            "--note" => {
                note = flag_arg(flags, index, "--note")?;
                index += 2;
            }
            "--correlation" => {
                correlation = Some(flag_arg(flags, index, "--correlation")?);
                index += 2;
            }
            "--decided-at" => {
                decided_at = Some(flag_arg(flags, index, "--decided-at")?);
                index += 2;
            }
            "--json" => {
                json = true;
                index += 1;
            }
            // 下面三条不是「不支持」，而是「不再由本命令决定」。只说「不支持」会让人
            // 以为换个写法还能用，所以每条都给出替代动作。
            "--db" => {
                return Err(
                    "tracking observe 不再直接打开数据库：写库的只有本机宿主。\n\
                     先运行 `bod serve --db <库>`，再重跑本命令。宿主描述文件默认 \
                     $BOD_HOME/host.endpoint.json，也可以用 --descriptor 指定。"
                        .to_string(),
                );
            }
            "--company" => {
                return Err(
                    "tracking observe 不接受 --company：公司归属由宿主的本机主体解析，\
                     命令行上不得自报（请求体里也没有这个字段）"
                        .to_string(),
                );
            }
            "--as" => {
                return Err(
                    "tracking observe 不接受 --as：主体由宿主所在机器的账户确定，\
                     命令行上不得自报"
                        .to_string(),
                );
            }
            other => return Err(format!("tracking observe 不支持参数 {other}\n\n{USAGE}")),
        }
    }

    // 先在本地把「命令本身写错了」判掉：缺业务时间、坏时间、多目标都不需要宿主参与，
    // 先拒掉就不会让「宿主没起」盖住「命令写错了」——那是最难查的一类误导。
    let tracking_id = tracking_id.ok_or_else(|| {
        format!("tracking observe 需要 --id <跟踪项>（跟踪项由宿主所在库决定）\n\n{USAGE}")
    })?;
    let key = key.ok_or_else(|| {
        format!("tracking observe 需要 --key <幂等键>（重试要落回同一条观察）\n\n{USAGE}")
    })?;
    let kind = kind.ok_or_else(|| {
        format!(
            "tracking observe 需要 --kind deployment|rollback|manual-evidence：\
             部署与回滚是两件不同的事实，没有可以顶替的缺省\n\n{USAGE}"
        )
    })?;
    let observed_at_raw = observed_at_raw.ok_or_else(|| {
        format!(
            "tracking observe 需要 --observed-at <RFC3339>：这条事实是**什么时候**发生的。\
             不默认取现在——晚到的补录不能记成今天\n\n{USAGE}"
        )
    })?;
    if targets.len() != 1 {
        return Err(format!(
            "tracking observe 需要恰好一个 --target（收到 {} 个）：一条事实落在多个客户目标上时，\
             请分多条命令各自登记——按目标各有一份证据才能各自判定\n\n{USAGE}",
            targets.len()
        ));
    }
    let target = targets.remove(0);
    // 本地只做格式校验（不落库、不判定）：坏时间要在连宿主之前被指出来，
    // 而且错误码必须与宿主那边一致，否则同一份输入在两条路径上给两个码。
    bod_app::delivery_observation::parse_observed_at(&observed_at_raw)
        .map_err(|err| format!("{}（{}）", err.explain(), err.code()))?;

    let request = DeliveryObservationRequest {
        tracking_id: Some(tracking_id.clone()),
        // 直指跟踪项时该字段不参与反查，留空即可：项目归属由宿主按跟踪项取。
        project_id: String::new(),
        targets: vec![target.clone()],
        artifact: if artifact_revision.is_some() || !digest.trim().is_empty() {
            Some(ArtifactRef {
                artifact_revision: artifact_revision.clone(),
                digest: (!digest.trim().is_empty()).then(|| digest.clone()),
            })
        } else {
            None
        },
        source: SourceRef {
            // 命令行的 `--source-ref` 是「来源引用」文本，不是连接实例 ID；
            // 真正参与落库的是下面显式的 `source_ref`，这里只是让结构不缺字段。
            connection_id: source_ref.clone(),
            // 命令行不声明来源对象类型，也不该猜一个上游对象类（PR / commit / build）。
            // `tracking_id` 直指跟踪项时它不参与身份派生；写 `manual` 表示这条观察由人工录入。
            object_type: "manual".to_string(),
            object_id: None,
            url: None,
            digest: None,
            observed_at: observed_at_raw.clone(),
        },
        // 命令行没有「来源内序号」这个概念：乱序重排是连接器路径的事。
        source_sequence: 1,
        kind: match kind {
            ObservationKind::Deployment => ApiObservationKind::Deployment,
            ObservationKind::Rollback => ApiObservationKind::Rollback,
            ObservationKind::ManualEvidence => ApiObservationKind::ManualEvidence,
        },
        content_kind,
        source_kind: source_kind.map(str::to_string),
        revision: revision.clone(),
        source_ref: (!source_ref.trim().is_empty()).then(|| source_ref.clone()),
        source_revision: source_revision.clone(),
        delegation_id: delegation_id.clone(),
        correlation_id: correlation.clone(),
        decided_at: decided_at.clone(),
        note: note.clone(),
        idempotency_key: key.clone(),
    };

    let descriptor = descriptor.unwrap_or_else(bod_app::host_handshake::default_descriptor_path);
    // 连不上宿主就是「没有可写的一方」，不是「库里有问题」：一个码、一句下一步。
    let client = HostClient::attach(&descriptor, HostClient::DEFAULT_TIMEOUT)
        .map_err(|err| format!("{}（{}）", err.explain(), err.code()))?;
    let payload = serde_json::to_string(&request).map_err(|err| format!("序列化失败：{err}"))?;
    let (status, body) = client
        .post_json("/api/v1/delivery-observations", &payload)
        .map_err(|err| format!("{}（{}）", err.explain(), err.code()))?;
    if status != 200 {
        return Err(observation_rejection(&body, &tracking_id, &target));
    }
    let outcome: DeliveryObservationResponse = serde_json::from_str(&body)
        .map_err(|err| format!("宿主回执不是合法 JSON：{err}（{body}）"))?;

    if json {
        let mut value =
            serde_json::to_value(&outcome).map_err(|err| format!("序列化失败：{err}"))?;
        if let Some(object) = value.as_object_mut() {
            // 回执里的 `target_id` 是库里那一行；这里补上操作者刚给的目标身份，
            // 免得读输出的人还得再去查一次 `target_id` 对应哪个客户。
            object.insert(
                "target".to_string(),
                serde_json::json!({
                    "customer_id": target.customer_id,
                    "environment": target.environment,
                    "deployment_unit": target.deployment_unit,
                }),
            );
        }
        let rendered = serde_json::to_string(&value).map_err(|err| format!("序列化失败：{err}"))?;
        return Ok(format!("{rendered}\n"));
    }

    let source_kind_label =
        source_kind.unwrap_or_else(|| bod_app::delivery_observation::default_source_kind(kind));
    let unit_label = target
        .deployment_unit
        .as_deref()
        .filter(|unit| !unit.is_empty())
        .unwrap_or("整个环境");
    let mut out = String::new();
    let _ = writeln!(out, "宿主 {}（{}）", client.instance_id(), client.address());
    let _ = writeln!(
        out,
        "跟踪项 {tracking_id}  目标 {}（{} / {} / {}）",
        outcome.target_id, target.customer_id, target.environment, unit_label
    );
    let _ = writeln!(
        out,
        "观察 {}（{}，来源 {}）业务时间 {}",
        outcome.observation_id,
        kind.as_str(),
        source_kind_label,
        observed_at_raw
    );
    if outcome.recorded {
        let _ = writeln!(out, "已写入时间轴。");
    } else {
        let _ = writeln!(
            out,
            "同一事实已在库里（同一条观察 ID），本次没有重复写入——\
             重复上报不该让时间线多出一行。"
        );
    }
    if outcome.replayed {
        let _ = writeln!(
            out,
            "本次是重放：同一幂等键的命令已经执行过，返回的是当时的结果。"
        );
    }
    if let Some(correction) = &outcome.correction_id {
        let _ = writeln!(
            out,
            "已追加更正 {correction}：原答复标为失效（覆盖范围 partial，已知下游只到「待通知」）。\
             原答复正文、原证据引用与原时点确认逐字未改。"
        );
    }
    let _ = writeln!(
        out,
        "版本：{}（未推进——追加事实不需要乐观并发闸门，所以也没有 --expected-version）",
        outcome.version
    );
    if kind == ObservationKind::ManualEvidence {
        let _ = writeln!(
            out,
            "授权：authorized={}。授权范围由 §34.12 的主体与目标判定给出，当前未实现；\
             这条补证只会留下 install-receipt-unauthorized，不会让覆盖变成「已覆盖」。",
            outcome.authorized
        );
    }
    Ok(out)
}

/// 宿主拒绝之后能照抄的下一步。
///
/// 业务判定留在宿主（它才知道库里有什么、委任还活不活）；这里只把**稳定码**翻成
/// 命令行的下一个动作。不在客户端重判一遍：两份判定迟早各自演化，而界面上看起来一样。
fn observation_rejection(
    body: &str,
    tracking_id: &str,
    target: &bod_app::delivery_api::TargetRef,
) -> String {
    let parsed: serde_json::Value = serde_json::from_str(body).unwrap_or(serde_json::Value::Null);
    let code = parsed["error"].as_str().unwrap_or("BOD_HOST_UNEXPECTED");
    let reason = parsed["reason"].as_str().unwrap_or("");
    let target_label = match target.deployment_unit.as_deref() {
        Some(unit) if !unit.is_empty() => {
            format!("{}:{}:{unit}", target.customer_id, target.environment)
        }
        _ => format!("{}:{}", target.customer_id, target.environment),
    };
    let hint = match code {
        "DELIVERY_TARGET_NOT_IN_TRACKING" => format!(
            "\n下一步：先把这个目标挂到跟踪项上——`bod tracking link --id {tracking_id} \
             --key <新键> --expected-version <版本> --target {target_label}`。\
             本命令不会替你建目标：凭一条观察建客户记录，会把笔误变成承诺。"
        ),
        "OBSERVATION_CONNECTOR_WITHOUT_SOURCE" => {
            "\n下一步：要么给 --source-revision <修订 ID>（导入回执里的 source_revision_id，\
             形如 dsr-…；内容摘要不是 ID），要么用 --source-kind manual 声明这是人工观察。"
                .to_string()
        }
        "DELIVERY_MANUAL_EVIDENCE_WITHOUT_NOTE" => {
            "\n下一步：人工补证要写清授权范围与复验依据，用 --note 给出。\
             空备注的补证不构成证据。"
                .to_string()
        }
        "DELEGATION_NOT_FOUND" => format!(
            "\n下一步：先登记委任——`bod tracking delegate --id {tracking_id} ...`。\
             没有委任就没有持续观察，但一次性补证不需要委任。"
        ),
        "DELEGATION_NOT_ACTIVE" => "\n下一步：这条委任已到期/耗尽/中断。历史观察仍可查；\
             要继续持续观察请用新的 `--key` 登记一条新委任。"
            .to_string(),
        "DELEGATION_PRINCIPAL_REVOKED" => "\n下一步：委任主体已被撤权。先重新授权并登记新委任；\
             不要把一次补证当成恢复持续观察。"
            .to_string(),
        "DELEGATION_TARGET_MISMATCH" => "\n下一步：这条委任不覆盖该目标；为这个目标单独登记委任，\
             不要拿别的客户的授权来记这条观察。"
            .to_string(),
        "BOD_NOT_FOUND" => "\n下一步：这个跟踪项在该宿主的库里不存在（或当前主体看不到）。\
             先 `bod tracking --db <库>` 看有哪些跟踪项。"
            .to_string(),
        "BOD_API_DENIED" => "\n下一步：宿主没有可用的主体或写端口。用本机账户重新启动 \
             `bod serve --db <库>`（主体在装配时读取，不接受请求自报）。"
            .to_string(),
        _ => String::new(),
    };
    let suffix = if reason.is_empty() {
        String::new()
    } else {
        format!("；{reason}")
    };
    format!("宿主拒绝写入（{code}{suffix}）{hint}")
}

/// `bod tracking accept`：登记客户签收回执（经宿主，不写内部接受）。
pub fn accept(flags: &[String]) -> Result<String, String> {
    use bod_app::delivery_api::{
        DeliveryAcceptanceReceiptRequest, DeliveryAcceptanceReceiptResponse, TargetRef,
    };

    let mut descriptor: Option<std::path::PathBuf> = None;
    let mut tracking_id: Option<String> = None;
    let mut target: Option<TargetRef> = None;
    let mut artifact_revision: Option<String> = None;
    let mut digest: Option<String> = None;
    let mut accepted_at: Option<String> = None;
    let mut signer: Option<String> = None;
    let mut signer_role = String::new();
    let mut note = String::new();
    let mut key: Option<String> = None;
    let mut correlation: Option<String> = None;
    let mut json = false;
    let mut index = 0;
    while index < flags.len() {
        match flags[index].as_str() {
            "--descriptor" => {
                descriptor = Some(std::path::PathBuf::from(flag_arg(
                    flags,
                    index,
                    "--descriptor",
                )?));
                index += 2;
            }
            "--id" => {
                tracking_id = Some(flag_arg(flags, index, "--id")?);
                index += 2;
            }
            "--target" => {
                target = Some(parse_target(&flag_arg(flags, index, "--target")?)?);
                index += 2;
            }
            "--artifact-revision" => {
                artifact_revision = Some(flag_arg(flags, index, "--artifact-revision")?);
                index += 2;
            }
            "--digest" => {
                digest = Some(flag_arg(flags, index, "--digest")?);
                index += 2;
            }
            "--accepted-at" => {
                accepted_at = Some(flag_arg(flags, index, "--accepted-at")?);
                index += 2;
            }
            "--signer" => {
                signer = Some(flag_arg(flags, index, "--signer")?);
                index += 2;
            }
            "--signer-role" => {
                signer_role = flag_arg(flags, index, "--signer-role")?;
                index += 2;
            }
            "--note" => {
                note = flag_arg(flags, index, "--note")?;
                index += 2;
            }
            "--key" => {
                key = Some(flag_arg(flags, index, "--key")?);
                index += 2;
            }
            "--correlation" => {
                correlation = Some(flag_arg(flags, index, "--correlation")?);
                index += 2;
            }
            "--json" => {
                json = true;
                index += 1;
            }
            "--db" | "--company" | "--as" => {
                return Err(refuse_write_flag("tracking accept", flags[index].as_str()));
            }
            other => return Err(format!("tracking accept 不支持参数 {other}")),
        }
    }
    let request = DeliveryAcceptanceReceiptRequest {
        tracking_id: tracking_id.ok_or("tracking accept 需要 --id <跟踪项>")?,
        target: target.ok_or("tracking accept 需要 --target <客户>:<环境>[:<部署单元>]")?,
        artifact_revision: artifact_revision
            .ok_or("tracking accept 需要 --artifact-revision <修订>")?,
        digest: digest.ok_or("tracking accept 需要 --digest <摘要>")?,
        accepted_at: accepted_at.ok_or("tracking accept 需要 --accepted-at <RFC3339>")?,
        signer: signer.ok_or("tracking accept 需要 --signer <签署人>")?,
        signer_role,
        note,
        correlation_id: correlation,
        idempotency_key: key.ok_or("tracking accept 需要 --key <幂等键>")?,
    };
    let payload = serde_json::to_value(&request).map_err(|err| format!("序列化失败：{err}"))?;
    let (client, status, body) =
        post_to_host(descriptor, "/api/v1/delivery-acceptance-receipts", &payload)?;
    if status != 200 {
        let parsed: serde_json::Value =
            serde_json::from_str(&body).unwrap_or(serde_json::Value::Null);
        let code = parsed["error"]
            .as_str()
            .unwrap_or("CUSTOMER_ACCEPTANCE_REJECTED");
        let reason = parsed["message"].as_str().unwrap_or("");
        return Err(if reason.is_empty() {
            code.to_string()
        } else {
            format!("{code}：{reason}")
        });
    }
    let response: DeliveryAcceptanceReceiptResponse =
        serde_json::from_str(&body).map_err(|err| format!("宿主回执不是合法 JSON：{err}"))?;
    if json {
        return Ok(format!(
            "{}\n",
            serde_json::to_string(&response).map_err(|err| format!("序列化失败：{err}"))?
        ));
    }
    let unit = response
        .receipt
        .target
        .deployment_unit
        .as_deref()
        .filter(|unit| !unit.is_empty())
        .unwrap_or("整个环境");
    Ok(format!(
        "宿主 {}（{}）\n跟踪项 {}  目标（{} / {} / {}）\n回执 {}  签署人 {}  签收于 {}\n{}",
        client.instance_id(),
        client.address(),
        request.tracking_id,
        response.receipt.target.customer_id,
        response.receipt.target.environment,
        unit,
        response.receipt.receipt_id,
        response.receipt.signer,
        response.receipt.accepted_at,
        if response.replayed {
            "同一幂等键的重放：回执没有新增。"
        } else {
            "已登记客户签收；未改写内部接受或覆盖判定。"
        }
    ))
}
