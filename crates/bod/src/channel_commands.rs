//! 本机文件上传渠道登记/撤销。路径是定位，身份是目录句柄。
use bod_app::config::BodConfig;
use bod_app::domain::{DomainId, Scope};
use bod_app::file_upload_channel::FileChannelMutation;
use bod_app::repository_identity::DirectoryObservation;
use bod_app::store::SqliteStore;
use std::collections::BTreeMap;
use std::path::Path;

pub(super) fn run(args: &[String]) -> Result<String, String> {
    let (operation, flags) = args.split_first().ok_or("需要 channel register/revoke")?;
    if !matches!(operation.as_str(), "register" | "revoke") {
        return Err("仅支持 channel register/revoke；外发走 bod tracking upload".into());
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
        if flag == "--as" {
            return Err("channel 不接受 --as：主体由本机账户确定，命令行上不得自报".into());
        }
        let known = matches!(
            flag,
            "--db" | "--company" | "--project" | "--channel-id" | "--correlation"
        ) || (flag == "--path" && *operation == "register");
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
    let channel = required("--channel-id")?;
    let actor = super::cli_principal()?;
    if !Path::new(db).is_file() {
        return Err("BOD_DB_NOT_FOUND：需要已存在的宿主库；不自动建库或授予权限".into());
    }
    let observation = if *operation == "register" {
        let path = required("--path")?;
        Some(
            DirectoryObservation::capture(Path::new(path))
                .map_err(|err| format!("BOD_CHANNEL_UNAVAILABLE：{err}"))?,
        )
    } else {
        None
    };
    let mut store =
        SqliteStore::open(Path::new(db), &BodConfig::default()).map_err(|err| err.to_string())?;
    let now = super::now_ms();
    let at = bod_app::conformance_report::utc_stamp(now);
    let correlation = values
        .get("--correlation")
        .map(|s| (*s).to_string())
        .unwrap_or_else(|| format!("channel-{operation}-{}-{now}", std::process::id()));
    let command = bod_app::file_upload_channel::FileChannelCommand {
        scope: &scope,
        channel_id: channel,
        actor: &actor,
        correlation_id: &correlation,
        at: &at,
        at_ms: now,
    };
    let result = match observation.as_ref() {
        Some(observed) => store.register_file_upload_channel(&command, observed),
        None => store.revoke_file_upload_channel(&command),
    }
    .map_err(|err| err.to_string())?;
    let status = match result {
        FileChannelMutation::Registered => "registered",
        FileChannelMutation::Revoked => "revoked",
        FileChannelMutation::Replay => "replay",
        FileChannelMutation::Denied => {
            return Err("BOD_CHANNEL_DENIED：需要当前项目成员资格与 ManageScope 授权".into());
        }
        FileChannelMutation::InvalidScope => return Err("BOD_CHANNEL_INVALID_SCOPE".into()),
        FileChannelMutation::IdentityConflict => {
            return Err("BOD_CHANNEL_IDENTITY_CONFLICT".into());
        }
        FileChannelMutation::NotRegistered => return Err("BOD_CHANNEL_NOT_REGISTERED".into()),
        FileChannelMutation::AlreadyRevoked => return Err("BOD_CHANNEL_REVOKED".into()),
    };
    if json {
        Ok(serde_json::json!({
            "status": status,
            "channel_id": channel,
            "correlation_id": correlation,
        })
        .to_string())
    } else {
        Ok(format!("渠道 {channel}：{status}；仅登记/撤销，未外发"))
    }
}
