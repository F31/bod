//! `bod subject issue|revoke|list`：主体凭据的本地管理（ADR-0014）。
//!
//! 写库的只有宿主；这里只把请求交给它。签发/撤销只接受宿主会话密钥，
//! 所以 CLI 不提供 `--as`/`--company`，也不接收 `--db`。

use crate::tracking_writes::{post_to_host, refuse_write_flag};
use bod_app::host_client::HostClient;
use std::path::PathBuf;

pub(super) fn run(args: &[String]) -> Result<String, String> {
    let (operation, flags) = args.split_first().ok_or("需要 subject issue/revoke/list")?;
    match operation.as_str() {
        "issue" => issue(flags),
        "revoke" => revoke(flags),
        "list" => list(flags),
        other => Err(format!("不支持 subject {other}；仅支持 issue/revoke/list")),
    }
}

pub(super) fn mint(flags: &[String]) -> Result<String, String> {
    let mut descriptor: Option<PathBuf> = None;
    let mut credential: Option<String> = None;
    let mut json = false;
    let mut index = 0;
    while index < flags.len() {
        match flags[index].as_str() {
            "--json" => {
                json = true;
                index += 1;
            }
            "--descriptor" => {
                descriptor = Some(PathBuf::from(value(flags, index, "--descriptor")?));
                index += 2;
            }
            "--credential" => {
                credential = Some(value(flags, index, "--credential")?);
                index += 2;
            }
            "--db" | "--company" | "--as" => {
                return Err(refuse_write_flag("session mint", flags[index].as_str()));
            }
            other => return Err(format!("session mint 不支持参数 {other}")),
        }
    }
    let credential = credential
        .or_else(|| std::env::var("BOD_SUBJECT_CREDENTIAL").ok())
        .filter(|value| !value.trim().is_empty())
        .ok_or("session mint 需要 --credential <长期凭据> 或 BOD_SUBJECT_CREDENTIAL")?;
    let descriptor = descriptor.unwrap_or_else(bod_app::host_handshake::default_descriptor_path);
    let client = HostClient::attach(&descriptor, HostClient::DEFAULT_TIMEOUT)
        .map_err(|err| format!("{}（{}）", err.explain(), err.code()))?;
    let (status, text) = client
        .post_json_as("/api/v1/sessions", &credential, "")
        .map_err(|err| format!("{}（{}）", err.explain(), err.code()))?;
    if status != 200 {
        return Err(rejection(&text));
    }
    if json {
        return Ok(format!("{text}\n"));
    }
    let value: serde_json::Value =
        serde_json::from_str(&text).map_err(|err| format!("宿主回包不是 JSON：{err}"))?;
    Ok(format!("{}\n", value["token"].as_str().unwrap_or("?")))
}

fn issue(flags: &[String]) -> Result<String, String> {
    let mut descriptor: Option<PathBuf> = None;
    let mut principal: Option<String> = None;
    let mut kind = "user".to_string();
    let mut expires: Option<i64> = None;
    let mut json = false;
    let mut index = 0;
    while index < flags.len() {
        match flags[index].as_str() {
            "--json" => {
                json = true;
                index += 1;
            }
            "--descriptor" => {
                descriptor = Some(PathBuf::from(value(flags, index, "--descriptor")?));
                index += 2;
            }
            "--db" | "--company" | "--as" => {
                return Err(refuse_write_flag("subject issue", flags[index].as_str()));
            }
            "--principal" => {
                principal = Some(value(flags, index, "--principal")?);
                index += 2;
            }
            "--kind" => {
                kind = value(flags, index, "--kind")?;
                index += 2;
            }
            "--expires-at" => {
                let raw = value(flags, index, "--expires-at")?;
                expires = Some(
                    raw.parse::<i64>()
                        .map_err(|_| format!("--expires-at 需要毫秒整数，收到 {raw}"))?,
                );
                index += 2;
            }
            other => return Err(format!("subject issue 不支持参数 {other}")),
        }
    }
    let principal = principal.ok_or("subject issue 需要 --principal <主体 id>")?;
    let mut payload = serde_json::json!({
        "principal_id": principal,
        "principal_kind": kind,
    });
    if let Some(expires) = expires {
        payload["expires_at_ms"] = serde_json::json!(expires);
    }
    let (_, status, text) = post_to_host(descriptor, "/api/v1/subject-credentials", &payload)?;
    if status != 200 {
        return Err(rejection(&text));
    }
    if json {
        return Ok(format!("{text}\n"));
    }
    let value: serde_json::Value =
        serde_json::from_str(&text).map_err(|err| format!("宿主回包不是 JSON：{err}"))?;
    Ok(format!(
        "已签发 {}：主体 {}（{}）\n凭据明文（只显示这一次，请立即保管）：{}\n",
        value["credential_id"].as_str().unwrap_or("?"),
        value["principal_id"].as_str().unwrap_or("?"),
        value["principal_kind"].as_str().unwrap_or("?"),
        value["credential"].as_str().unwrap_or("?")
    ))
}

fn revoke(flags: &[String]) -> Result<String, String> {
    let mut descriptor: Option<PathBuf> = None;
    let mut credential_id: Option<String> = None;
    let mut reason = String::new();
    let mut json = false;
    let mut index = 0;
    while index < flags.len() {
        match flags[index].as_str() {
            "--json" => {
                json = true;
                index += 1;
            }
            "--descriptor" => {
                descriptor = Some(PathBuf::from(value(flags, index, "--descriptor")?));
                index += 2;
            }
            "--db" | "--company" | "--as" => {
                return Err(refuse_write_flag("subject revoke", flags[index].as_str()));
            }
            "--reason" => {
                reason = value(flags, index, "--reason")?;
                index += 2;
            }
            other if !other.starts_with("--") && credential_id.is_none() => {
                credential_id = Some(other.to_string());
                index += 1;
            }
            other => return Err(format!("subject revoke 不支持参数 {other}")),
        }
    }
    let credential_id = credential_id.ok_or("subject revoke 需要 <credential_id>")?;
    let payload = serde_json::json!({ "credential_id": credential_id, "reason": reason });
    let (_, status, text) =
        post_to_host(descriptor, "/api/v1/subject-credentials/revoke", &payload)?;
    if status != 200 {
        return Err(rejection(&text));
    }
    if json {
        return Ok(format!("{text}\n"));
    }
    let value: serde_json::Value =
        serde_json::from_str(&text).map_err(|err| format!("宿主回包不是 JSON：{err}"))?;
    Ok(format!(
        "凭据 {}：{}\n",
        value["credential_id"].as_str().unwrap_or("?"),
        value["status"].as_str().unwrap_or("?")
    ))
}

fn list(flags: &[String]) -> Result<String, String> {
    let mut descriptor: Option<PathBuf> = None;
    let mut json = false;
    let mut index = 0;
    while index < flags.len() {
        match flags[index].as_str() {
            "--json" => {
                json = true;
                index += 1;
            }
            "--descriptor" => {
                descriptor = Some(PathBuf::from(value(flags, index, "--descriptor")?));
                index += 2;
            }
            "--db" | "--company" | "--as" => {
                return Err(refuse_write_flag("subject list", flags[index].as_str()));
            }
            other => return Err(format!("subject list 不支持参数 {other}")),
        }
    }
    let descriptor = descriptor.unwrap_or_else(bod_app::host_handshake::default_descriptor_path);
    let client = HostClient::attach(&descriptor, HostClient::DEFAULT_TIMEOUT)
        .map_err(|err| format!("{}（{}）", err.explain(), err.code()))?;
    let (status, text) = client
        .get("/api/v1/subject-credentials")
        .map_err(|err| format!("{}（{}）", err.explain(), err.code()))?;
    if status != 200 {
        return Err(rejection(&text));
    }
    if json {
        return Ok(format!("{text}\n"));
    }
    let value: serde_json::Value =
        serde_json::from_str(&text).map_err(|err| format!("宿主回包不是 JSON：{err}"))?;
    let rows = value["credentials"].as_array().cloned().unwrap_or_default();
    if rows.is_empty() {
        return Ok("（没有主体凭据）\n".to_string());
    }
    let mut out = String::new();
    for row in rows {
        let expires = row["expires_at_ms"]
            .as_i64()
            .map(|value| value.to_string())
            .unwrap_or_else(|| "无".to_string());
        out.push_str(&format!(
            "{}  主体 {}（{}）  状态 {}  到期 {}\n",
            row["credential_id"].as_str().unwrap_or("?"),
            row["principal_id"].as_str().unwrap_or("?"),
            row["principal_kind"].as_str().unwrap_or("?"),
            row["status"].as_str().unwrap_or("?"),
            expires
        ));
    }
    Ok(out)
}

fn value(flags: &[String], index: usize, flag: &str) -> Result<String, String> {
    flags
        .get(index + 1)
        .cloned()
        .filter(|value| !value.starts_with("--") && !value.trim().is_empty())
        .ok_or_else(|| format!("{flag} 缺少非空值"))
}

fn rejection(body: &str) -> String {
    let parsed: serde_json::Value = serde_json::from_str(body).unwrap_or(serde_json::Value::Null);
    let code = parsed["error"].as_str().unwrap_or("CREDENTIAL_REJECTED");
    let message = parsed["message"].as_str().unwrap_or("");
    if message.is_empty() {
        format!("宿主拒绝（{code}）")
    } else {
        format!("宿主拒绝（{code}）：{message}")
    }
}
