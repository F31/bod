//! `bod management`：负责人任命、撤任与只读查询（P2 4.4）。
//!
//! 全部经本机宿主（ADR-0011）：CLI 不打开业务库，也不预判 ManageScope。
//! epoch 由宿主按头指针 +1 分配；撤任必须带调用方读到的版本。
use bod_app::host_client::HostClient;
use std::path::PathBuf;

const USAGE: &str = "\
用法:
  bod management appoint --project <项目> --manager <负责人> --grant-ref <授权> --command <命令>...
      [--scope project:<项目>|issue:<项目>/<根任务>] [--expires-at <RFC3339>]
      [--audience <受众>] [--appointed-at <RFC3339>] [--descriptor <描述文件>] [--json]
  bod management revoke --appointment <委任 ID> --version <当前版本> [--decided-at <RFC3339>]
      [--descriptor <描述文件>] [--json]
  bod management status --project <项目> [--scope <作用域>] [--descriptor <描述文件>] [--json]

写库的只有本机宿主：先 `bod serve --db <库>`。描述文件默认 $BOD_HOME/host.endpoint.json。
--command 可重复：plan_revise / assign_task / read_status / request_repair /
accept_intermediate / submit_delivery。治理命令 appoint_manager / revoke_appointment
不能写进委任命令集。
--version 是 status 或上一次回执里的版本；不带会把版本冲突伪装成撤任失败。";

pub(super) fn run(args: &[String]) -> Result<String, String> {
    let (action, flags) = args
        .split_first()
        .ok_or_else(|| format!("需要 appoint/revoke/status\n\n{USAGE}"))?;
    match action.as_str() {
        "appoint" => appoint(flags),
        "revoke" => revoke(flags),
        "status" => status(flags),
        other => Err(format!("未知子命令 {other}\n\n{USAGE}")),
    }
}

struct Parsed {
    descriptor: Option<PathBuf>,
    values: std::collections::BTreeMap<&'static str, String>,
    commands: Vec<String>,
    json: bool,
}

fn parse(flags: &[String], allowed: &[&'static str]) -> Result<Parsed, String> {
    let mut parsed = Parsed {
        descriptor: None,
        values: std::collections::BTreeMap::new(),
        commands: Vec::new(),
        json: false,
    };
    let mut index = 0;
    while index < flags.len() {
        match flags[index].as_str() {
            "--json" => {
                parsed.json = true;
                index += 1;
            }
            "--descriptor" => {
                parsed.descriptor = Some(PathBuf::from(arg(flags, index, "--descriptor")?));
                index += 2;
            }
            "--command" => {
                parsed.commands.push(arg(flags, index, "--command")?);
                index += 2;
            }
            flag if allowed.contains(&flag) => {
                let name = *allowed
                    .iter()
                    .find(|name| **name == flag)
                    .expect("上面的 contains 已确认");
                let value = arg(flags, index, name)?;
                if parsed.values.insert(name, value).is_some() {
                    return Err(format!("参数重复：{name}"));
                }
                index += 2;
            }
            "--db" | "--company" | "--as" => {
                return Err(format!(
                    "不接受 {flags:?}：公司/主体由宿主决定，库只由 `bod serve --db` 打开"
                ));
            }
            other => return Err(format!("不支持参数 {other}\n\n{USAGE}")),
        }
    }
    Ok(parsed)
}

fn arg(flags: &[String], index: usize, flag: &str) -> Result<String, String> {
    flags
        .get(index + 1)
        .cloned()
        .filter(|value| !value.trim().is_empty() && !value.starts_with("--"))
        .ok_or_else(|| format!("{flag} 缺少非空值\n\n{USAGE}"))
}

fn required(parsed: &Parsed, flag: &'static str) -> Result<String, String> {
    parsed
        .values
        .get(flag)
        .cloned()
        .ok_or_else(|| format!("需要 {flag}\n\n{USAGE}"))
}

fn client(descriptor: Option<PathBuf>) -> Result<HostClient, String> {
    let path = descriptor.unwrap_or_else(bod_app::host_handshake::default_descriptor_path);
    HostClient::attach(&path, HostClient::DEFAULT_TIMEOUT)
        .map_err(|err| format!("{}（{}）", err.explain(), err.code()))
}

fn appoint(flags: &[String]) -> Result<String, String> {
    let parsed = parse(
        flags,
        &[
            "--project",
            "--manager",
            "--grant-ref",
            "--scope",
            "--expires-at",
            "--audience",
            "--appointed-at",
        ],
    )?;
    let project = required(&parsed, "--project")?;
    let manager = required(&parsed, "--manager")?;
    let grant_ref = required(&parsed, "--grant-ref")?;
    if parsed.commands.is_empty() {
        return Err(format!("至少给一个 --command\n\n{USAGE}"));
    }
    let mut payload = serde_json::json!({
        "project_id": project,
        "manager_agent_id": manager,
        "grant_ref": grant_ref,
        "commands": parsed.commands,
    });
    for (flag, key) in [
        ("--scope", "scope"),
        ("--expires-at", "expires_at"),
        ("--audience", "audience"),
        ("--appointed-at", "appointed_at"),
    ] {
        if let Some(value) = parsed.values.get(flag) {
            payload[key] = serde_json::Value::String(value.clone());
        }
    }
    let client = client(parsed.descriptor)?;
    let body = serde_json::to_string(&payload).map_err(|err| format!("序列化失败：{err}"))?;
    let (status, text) = client
        .post_json("/api/v1/management-appointments", &body)
        .map_err(|err| format!("{}（{}）", err.explain(), err.code()))?;
    if status != 200 {
        return Err(rejection(status, &text));
    }
    if parsed.json {
        return Ok(format!("{text}\n"));
    }
    let value: serde_json::Value =
        serde_json::from_str(&text).map_err(|err| format!("宿主回包不是 JSON：{err}"))?;
    Ok(format!(
        "负责人 {} 已任命：{}，epoch {}，状态 {}\n",
        value["manager_agent_id"].as_str().unwrap_or(&manager),
        value["appointment_id"].as_str().unwrap_or("?"),
        value["authority_epoch"].as_u64().unwrap_or(0),
        value["status"].as_str().unwrap_or("?")
    ))
}

fn revoke(flags: &[String]) -> Result<String, String> {
    let parsed = parse(flags, &["--appointment", "--version", "--decided-at"])?;
    let appointment = required(&parsed, "--appointment")?;
    let version = required(&parsed, "--version")?
        .parse::<u64>()
        .ok()
        .filter(|value| *value > 0)
        .ok_or_else(|| "--version 必须是正整数".to_string())?;
    let mut payload = serde_json::json!({ "expected_version": version });
    if let Some(value) = parsed.values.get("--decided-at") {
        payload["decided_at"] = serde_json::Value::String(value.clone());
    }
    let path = format!(
        "/api/v1/management-appointments/{}/revoke",
        encode_segment(&appointment)
    );
    let client = client(parsed.descriptor)?;
    let body = serde_json::to_string(&payload).map_err(|err| format!("序列化失败：{err}"))?;
    let (status, text) = client
        .post_json(&path, &body)
        .map_err(|err| format!("{}（{}）", err.explain(), err.code()))?;
    if status != 200 {
        return Err(rejection(status, &text));
    }
    if parsed.json {
        return Ok(format!("{text}\n"));
    }
    let value: serde_json::Value =
        serde_json::from_str(&text).map_err(|err| format!("宿主回包不是 JSON：{err}"))?;
    Ok(format!(
        "负责人 {} 已撤任：epoch {}，状态 {}\n",
        value["appointment_id"].as_str().unwrap_or(&appointment),
        value["authority_epoch"].as_u64().unwrap_or(0),
        value["status"].as_str().unwrap_or("?")
    ))
}

fn status(flags: &[String]) -> Result<String, String> {
    let parsed = parse(flags, &["--project", "--scope"])?;
    let project = required(&parsed, "--project")?;
    let mut path = format!(
        "/api/v1/projects/{}/management-appointments",
        encode_segment(&project)
    );
    if let Some(scope) = parsed.values.get("--scope") {
        if scope.contains(['&', '#', '?']) {
            return Err("--scope 不能含 & # ?：那会改变请求指向的资源".to_string());
        }
        path.push_str("?scope=");
        path.push_str(scope);
    }
    let client = client(parsed.descriptor)?;
    let (status, text) = client
        .get(&path)
        .map_err(|err| format!("{}（{}）", err.explain(), err.code()))?;
    if status != 200 {
        return Err(rejection(status, &text));
    }
    if parsed.json {
        return Ok(format!("{text}\n"));
    }
    let value: serde_json::Value =
        serde_json::from_str(&text).map_err(|err| format!("宿主回包不是 JSON：{err}"))?;
    let mut out = String::new();
    out.push_str(&format!(
        "作用域 {}：当前负责人 {}（epoch {}）\n",
        value["scope"].as_str().unwrap_or("?"),
        value["current_appointment_id"].as_str().unwrap_or("无"),
        value["authority_epoch"].as_u64().unwrap_or(0)
    ));
    if let Some(items) = value["appointments"].as_array() {
        for item in items {
            out.push_str(&format!(
                "  {}  {}  epoch {}  {} 版本 {}\n",
                item["appointment_id"].as_str().unwrap_or("?"),
                item["manager_agent_id"].as_str().unwrap_or("?"),
                item["authority_epoch"].as_u64().unwrap_or(0),
                item["status"].as_str().unwrap_or("?"),
                item["version"].as_u64().unwrap_or(0)
            ));
        }
    }
    Ok(out)
}

/// 路径段只保留 RFC 3986 的 unreserved 与 `:`；其余按字节百分号编码。
fn encode_segment(value: &str) -> String {
    let mut out = String::with_capacity(value.len());
    for byte in value.bytes() {
        match byte {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'.' | b'_' | b'~' | b':' => {
                out.push(byte as char)
            }
            _ => out.push_str(&format!("%{byte:02X}")),
        }
    }
    out
}

fn rejection(status: u16, body: &str) -> String {
    let parsed: serde_json::Value = serde_json::from_str(body).unwrap_or(serde_json::Value::Null);
    let code = parsed["error"]
        .as_str()
        .unwrap_or("BOD_MANAGEMENT_REJECTED");
    let message = parsed["message"].as_str().unwrap_or("");
    if message.is_empty() {
        format!("宿主拒绝（{status}）：{code}")
    } else {
        format!("宿主拒绝（{status}）：{code}：{message}")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn path_segment_keeps_colons_and_encodes_structural_bytes() {
        assert_eq!(
            encode_segment("appointment:project:project-1#1"),
            "appointment:project:project-1%231"
        );
        assert_eq!(encode_segment("项目 1"), "%E9%A1%B9%E7%9B%AE%201");
    }
}
