//! 本机文件上传渠道登记/撤销。路径是定位，身份是目录句柄。
//!
//! 切片 1 之后写库的只有本机宿主（ADR-0011）：这里读描述文件、换会话密钥、
//! 把请求交给宿主，不再自己打开可写库。没有宿主就是 `BOD_HOST_UNAVAILABLE`，
//! 不会退化成直连——「第二把写连接不存在」才叫唯一写者。
use crate::tracking_writes::{post_to_host, refuse_write_flag};
use std::collections::BTreeMap;
use std::path::PathBuf;

pub(super) fn run(args: &[String]) -> Result<String, String> {
    let (operation, flags) = args.split_first().ok_or("需要 channel register/revoke")?;
    if !matches!(operation.as_str(), "register" | "revoke") {
        return Err("仅支持 channel register/revoke；外发走 bod tracking upload".into());
    }
    let mut descriptor: Option<PathBuf> = None;
    let mut values: BTreeMap<&str, String> = BTreeMap::new();
    let mut json = false;
    let mut index = 0;
    while index < flags.len() {
        let flag = flags[index].as_str();
        match flag {
            "--json" if !json => {
                json = true;
                index += 1;
            }
            "--descriptor" => {
                descriptor = Some(PathBuf::from(value(flags, index, flag)?));
                index += 2;
            }
            "--as" | "--db" | "--company" => {
                return Err(refuse_write_flag(&format!("channel {operation}"), flag));
            }
            "--project" | "--channel-id" | "--correlation" | "--decided-at" => {
                let found = value(flags, index, flag)?;
                if values.insert(flag, found).is_some() {
                    return Err(format!("参数重复：{flag}"));
                }
                index += 2;
            }
            "--path" if operation == "register" => {
                let found = value(flags, index, flag)?;
                if values.insert(flag, found).is_some() {
                    return Err(format!("参数重复：{flag}"));
                }
                index += 2;
            }
            "--path" => {
                return Err("channel revoke 不接受 --path：换目录请先 revoke 再 register".into());
            }
            other => return Err(format!("不支持或重复的参数 {other}")),
        }
    }
    let required = |name| {
        values
            .get(name)
            .cloned()
            .ok_or_else(|| format!("需要 {name}"))
    };
    let project = required("--project")?;
    let channel = required("--channel-id")?;
    let mut payload = serde_json::json!({
        "operation": operation,
        "project_id": project,
        "channel_id": channel,
    });
    for (flag, key) in [
        ("--path", "path"),
        ("--correlation", "correlation_id"),
        ("--decided-at", "decided_at"),
    ] {
        if let Some(found) = values.get(flag) {
            payload[key] = serde_json::Value::String(found.clone());
        }
    }
    let (_, status, text) = post_to_host(descriptor, "/api/v1/file-channels", &payload)?;
    if status != 200 {
        return Err(explain_rejection(status, &text));
    }
    let response: serde_json::Value =
        serde_json::from_str(&text).map_err(|err| format!("宿主回包不是 JSON：{err}"))?;
    let status_text = response["status"].as_str().unwrap_or("unknown");
    if json {
        Ok(response.to_string())
    } else {
        Ok(format!(
            "渠道 {channel}：{status_text}；仅登记/撤销，未外发"
        ))
    }
}

fn value(flags: &[String], index: usize, flag: &str) -> Result<String, String> {
    flags
        .get(index + 1)
        .cloned()
        .filter(|value| !value.starts_with("--") && !value.trim().is_empty())
        .ok_or_else(|| format!("{flag} 缺少非空值"))
}

/// 把宿主拒绝码翻成下一步。业务判定在宿主，客户端不预判。
fn explain_rejection(status: u16, body: &str) -> String {
    let parsed: serde_json::Value = serde_json::from_str(body).unwrap_or(serde_json::Value::Null);
    let code = parsed["error"].as_str().unwrap_or("BOD_CHANNEL_REJECTED");
    match code {
        "BOD_CHANNEL_DENIED" => {
            "BOD_CHANNEL_DENIED：需要当前项目成员资格与 ManageScope 授权".into()
        }
        "BOD_CHANNEL_INVALID_SCOPE" => "BOD_CHANNEL_INVALID_SCOPE".into(),
        "BOD_CHANNEL_IDENTITY_CONFLICT" => {
            "BOD_CHANNEL_IDENTITY_CONFLICT：同一目录已绑定另一渠道".into()
        }
        "BOD_CHANNEL_NOT_REGISTERED" => "BOD_CHANNEL_NOT_REGISTERED".into(),
        "BOD_CHANNEL_REVOKED" => "BOD_CHANNEL_REVOKED".into(),
        "BOD_CHANNEL_PATH_REQUIRED" => "channel register 需要 --path <目的地目录>".into(),
        "BOD_CHANNEL_PATH_NOT_ALLOWED" => {
            "channel revoke 不接受 --path：换目录请先 revoke 再 register".into()
        }
        "BOD_CHANNEL_UNAVAILABLE" => "BOD_CHANNEL_UNAVAILABLE：路径打不开或不是目录".into(),
        other => format!("宿主拒绝（{status}）：{other}"),
    }
}
