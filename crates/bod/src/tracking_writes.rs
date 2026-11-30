//! `bod tracking import|link|draft|send|correct`：交付写子命令的宿主客户端（切片 1 / 5.1）。
//!
//! 五条命令都是**写**命令：它们各自推进一次交付记录（导入来源、追加关联、装配草稿、
//! 登记发送意图、追加更正）。切片 1 之后，写库的只有本机宿主（ADR-0011），所以这里
//! 没有一行 `SqliteStore::open`——第二把写连接不是被约定禁止，而是不存在。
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

/// 三类参数不是「不支持」，而是「不再由本命令决定」。
///
/// 只说「不支持」会让人以为换个写法还能用：`--db` 曾经能指定库，`--company` 曾经能
/// 指定归属。现在两者都由宿主在装配时定下来，命令行再给一个值只会产生「看起来生效了」
/// 的错觉。所以每条都明确拒绝，并给出替代动作。
fn refuse_legacy_flag(command: &str, flag: &str) -> String {
    match flag {
        "--db" => format!(
            "tracking {command} 不再直接打开数据库：写库的只有本机宿主。\n\
             先运行 `bod serve --db <库>`，再重跑本命令。宿主描述文件默认 \
             $BOD_HOME/host.endpoint.json，也可以用 --descriptor 指定。"
        ),
        "--company" => format!(
            "tracking {command} 不接受 --company：公司归属由宿主的本机主体解析，\
             命令行上不得自报（请求体里也没有这个字段）"
        ),
        _ => format!(
            "tracking {command} 不接受 --as：主体由宿主所在机器的账户确定，\
             命令行上不得自报"
        ),
    }
}

/// 连宿主 → 发一个 JSON 请求。五条命令共用，免得「没有宿主」的措辞漂成五份。
fn post_to_host(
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
    use bod_app::delivery_api::{DeliveryImportRequest, DeliveryImportResponse, SourceRef};

    let mut descriptor: Option<PathBuf> = None;
    let mut key: Option<String> = None;
    let mut project: Option<String> = None;
    let mut locator: Option<String> = None;
    let mut connection_id = String::new();
    let mut object_type = String::new();
    let mut provider_object_id: Option<String> = None;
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
            digest: None,
            // 命令行没有「来源观察时间」这个概念，这里留空。宿主侧的导入命令不读它：
            // 它只用来源身份与定位。填「现在」会凭空造一个业务时间。
            observed_at: String::new(),
        },
        // 目标在导入时还不知道（客户往往是之后才定的），这里给空数组；
        // 导入本身的产出是「跟踪项 + 来源」，把目标挂上去是 `link` 的事。
        targets: Vec::new(),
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
                        || format!("--operation 只接受 withdraw 或 supersede，收到 {raw}"),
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
    use bod_app::delivery_tracking::ObservationKind;
    use bod_app::host_client::HostClient;

    let mut descriptor: Option<std::path::PathBuf> = None;
    let mut tracking_id: Option<String> = None;
    let mut key: Option<String> = None;
    let mut targets: Vec<TargetRef> = Vec::new();
    let mut kind: Option<ObservationKind> = None;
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
            "\n下一步：要么给 --source-revision <来源修订>（先 `bod sources --db <库>` 找到它），\
             要么用 --source-kind manual 声明这是人工观察。"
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
