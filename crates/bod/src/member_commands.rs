//! `bod member` / `bod operator`：项目成员与发布操作人的登记、停用（切片 1 / 5.3）。
//!
//! 两条命令都**只经宿主**：它们不接收 `--db`，也不打开 SQLite。成员与发布操作人是
//! 授权判定的输入，谁能在哪张表上写，决定了后面所有写入口的准入——这条路径上多一把
//! 写连接，等于把「唯一业务写者」让给了约定。
//!
//! 命令层（`membership::apply` / `release_operator::apply`）的判定留在宿主：
//! 客户端不预判「我是不是管理者」。预判会产生第二套权限答案，而两套答案迟早不一致。

use bod_app::host_client::HostClient;
use std::path::PathBuf;

const USAGE: &str = "\
用法:
  bod member add --project <项目> --principal <主体> [--kind user|agent] [--descriptor <描述文件>] [--json]
  bod member remove --project <项目> --principal <主体> [--descriptor <描述文件>] [--json]
  bod operator add --principal <主体> [--descriptor <描述文件>] [--json]
  bod operator remove --principal <主体> [--descriptor <描述文件>] [--json]

写库的只有本机宿主：先 `bod serve --db <库>`。描述文件默认 $BOD_HOME/host.endpoint.json。

  --kind       成员主体类别，只有 user / agent（缺省 user）；发布操作人没有这一项
  --json       机器可读

退出码 0 表示宿主受理并给出了结论；**不表示**这次一定改了库：
`unchanged` / `already-inactive` 也会回 0——目标状态已经成立，不会写第二笔审计。";

/// 一次变更的公共参数。
struct Flags {
    descriptor: Option<PathBuf>,
    project: Option<String>,
    principal: Option<String>,
    kind: Option<String>,
    json: bool,
}

fn parse(flags: &[String], needs_project: bool, allows_kind: bool) -> Result<Flags, String> {
    let mut parsed = Flags {
        descriptor: None,
        project: None,
        principal: None,
        kind: None,
        json: false,
    };
    let mut index = 0;
    while index < flags.len() {
        match flags[index].as_str() {
            "--descriptor" => {
                parsed.descriptor = Some(PathBuf::from(arg(flags, index, "--descriptor")?));
                index += 2;
            }
            "--project" if needs_project => {
                parsed.project = Some(arg(flags, index, "--project")?);
                index += 2;
            }
            "--principal" => {
                parsed.principal = Some(arg(flags, index, "--principal")?);
                index += 2;
            }
            "--kind" if allows_kind => {
                parsed.kind = Some(arg(flags, index, "--kind")?);
                index += 2;
            }
            "--json" => {
                parsed.json = true;
                index += 1;
            }
            // 下面三条不是「不支持」，而是「不再由本命令决定」：只说「不支持」会让人
            // 以为换个写法还能用。
            "--db" => {
                return Err("成员与发布操作人不再直接打开数据库：写库的只有本机宿主。\n\
                     先运行 `bod serve --db <库>`，再重跑本命令。"
                    .to_string());
            }
            "--company" => {
                return Err(
                    "不接受 --company：公司归属由宿主的本机主体解析，命令行上不得自报".to_string(),
                );
            }
            "--as" => {
                return Err(
                    "不接受 --as：主体由宿主所在机器的账户确定；能改写主体就等于把\
                     管理权的审计归属交给调用方"
                        .to_string(),
                );
            }
            other => return Err(format!("不支持参数 {other}\n\n{USAGE}")),
        }
    }

    if parsed.principal.is_none() {
        return Err(format!("需要 --principal <主体>\n\n{USAGE}"));
    }
    if needs_project && parsed.project.is_none() {
        return Err(format!(
            "member 需要 --project <项目>：成员资格是项目范围的事实，\
             没有可以顶替的缺省\n\n{USAGE}"
        ));
    }
    match parsed.kind.as_deref() {
        None | Some("user") | Some("agent") => {}
        Some(other) => {
            return Err(format!(
                "主体类别只有 user / agent（收到 {other}）。\
                 「登记一个连接器」不是成员资格：那类主体走绑定，不走成员表\n\n{USAGE}"
            ));
        }
    }
    Ok(parsed)
}

fn arg(flags: &[String], index: usize, name: &str) -> Result<String, String> {
    flags
        .get(index + 1)
        .cloned()
        .filter(|value| !value.trim().is_empty())
        .ok_or_else(|| format!("{name} 需要一个值\n\n{USAGE}"))
}

/// 主体 ID 进的是路径段（停用）。带分隔符的 ID 会被 URL 解析切成另一条路径——
/// 与其在客户端做一套百分号编码，不如在这里明确拒绝，并说清为什么。
fn path_safe(principal: &str) -> Result<(), String> {
    if principal
        .chars()
        .any(|c| matches!(c, '/' | '?' | '#' | '%') || c.is_whitespace())
    {
        return Err(format!(
            "主体 ID {principal:?} 含路径分隔符或空白：它会改变请求指向的资源。\
             主体 ID 由登记方决定，请改用不含这些字符的 ID"
        ));
    }
    Ok(())
}

pub fn member(args: &[String]) -> Result<String, String> {
    match args.split_first() {
        Some((action, rest)) if action == "add" => change(rest, Kind::MemberAdd),
        Some((action, rest)) if action == "remove" => change(rest, Kind::MemberRemove),
        _ => Err(format!("member 需要 add 或 remove\n\n{USAGE}")),
    }
}

pub fn operator(args: &[String]) -> Result<String, String> {
    match args.split_first() {
        Some((action, rest)) if action == "add" => change(rest, Kind::OperatorAdd),
        Some((action, rest)) if action == "remove" => change(rest, Kind::OperatorRemove),
        _ => Err(format!("operator 需要 add 或 remove\n\n{USAGE}")),
    }
}

#[derive(Clone, Copy)]
enum Kind {
    MemberAdd,
    MemberRemove,
    OperatorAdd,
    OperatorRemove,
}

impl Kind {
    fn is_project_scoped(self) -> bool {
        matches!(self, Self::MemberAdd | Self::MemberRemove)
    }

    fn is_removal(self) -> bool {
        matches!(self, Self::MemberRemove | Self::OperatorRemove)
    }

    /// 回执里的 `outcome` 是命令层的结论；这里只负责把它说成人话。
    fn label(self, outcome: &str) -> &'static str {
        match outcome {
            "registered" => "已登记",
            "reactivated" => "已重新启用",
            "unchanged" => "已经是目标状态（未改动）",
            "deactivated" => "已停用",
            "already-inactive" => "已经是停用状态（未改动）",
            _ => "宿主给了未知结论",
        }
    }

    fn subject(self) -> &'static str {
        match self {
            Self::MemberAdd | Self::MemberRemove => "项目成员",
            Self::OperatorAdd | Self::OperatorRemove => "发布操作人",
        }
    }
}

fn change(flags: &[String], kind: Kind) -> Result<String, String> {
    let parsed = parse(
        flags,
        kind.is_project_scoped(),
        matches!(kind, Kind::MemberAdd),
    )?;
    let principal = parsed
        .principal
        .clone()
        .ok_or_else(|| format!("需要 --principal <主体>\n\n{USAGE}"))?;
    if kind.is_removal() {
        path_safe(&principal)?;
    }
    let project = parsed.project.clone().unwrap_or_default();

    let descriptor = parsed
        .descriptor
        .clone()
        .unwrap_or_else(bod_app::host_handshake::default_descriptor_path);
    // 连不上宿主就是「没有可写的一方」，不是「库里有问题」：一个码、一句下一步。
    let client = HostClient::attach(&descriptor, HostClient::DEFAULT_TIMEOUT)
        .map_err(|err| format!("{}（{}）", err.explain(), err.code()))?;

    let (status, body) = if kind.is_removal() {
        let path = match kind {
            Kind::MemberRemove => {
                format!("/api/v1/projects/{project}/members/{principal}")
            }
            _ => format!("/api/v1/release-operators/{principal}"),
        };
        client.delete(&path)
    } else {
        let (path, payload) = match kind {
            Kind::MemberAdd => (
                format!("/api/v1/projects/{project}/members"),
                serde_json::json!({
                    "principal_id": principal,
                    "principal_kind": parsed.kind.clone().unwrap_or_else(|| "user".to_string()),
                }),
            ),
            _ => (
                "/api/v1/release-operators".to_string(),
                serde_json::json!({ "principal_id": principal }),
            ),
        };
        let payload =
            serde_json::to_string(&payload).map_err(|err| format!("序列化失败：{err}"))?;
        client.post_json(&path, &payload)
    }
    .map_err(|err| format!("{}（{}）", err.explain(), err.code()))?;

    if status != 200 {
        return Err(rejection(status, &body));
    }
    let outcome: bod_app::delivery_api::PrincipalChangeResponse = serde_json::from_str(&body)
        .map_err(|err| format!("宿主回执不是合法 JSON：{err}（{body}）"))?;

    if parsed.json {
        let mut value =
            serde_json::to_value(&outcome).map_err(|err| format!("序列化失败：{err}"))?;
        if let Some(object) = value.as_object_mut() {
            object.insert(
                "host".to_string(),
                serde_json::json!({ "instance_id": client.instance_id(), "address": client.address() }),
            );
            if !project.is_empty() {
                object.insert("project_id".to_string(), serde_json::json!(project));
            }
        }
        let rendered = serde_json::to_string(&value).map_err(|err| format!("序列化失败：{err}"))?;
        return Ok(format!("{rendered}\n"));
    }

    let mut out = String::new();
    out.push_str(&format!(
        "宿主 {}（{}）\n",
        client.instance_id(),
        client.address()
    ));
    let scope = if project.is_empty() {
        String::new()
    } else {
        format!("项目 {project} 的")
    };
    out.push_str(&format!(
        "{scope}{} {principal}：{}",
        kind.subject(),
        kind.label(&outcome.outcome)
    ));
    if let Some(revision) = outcome.revision {
        out.push_str(&format!("（修订 {revision}）"));
    }
    out.push('\n');
    out.push_str(&format!("审计关联 {}\n", outcome.correlation_id));
    if !outcome.changed {
        out.push_str("目标状态已经成立，本次没有写第二笔审计，也没有推进修订。\n");
    }
    Ok(out)
}

/// 宿主拒绝：把稳定码原样带出去，并按码给下一步。
///
/// 不复述请求内容：这条路径处理的是授权事实，回显主体名会把「谁被拒了」写进终端历史，
/// 而真正的归属已经由宿主记在审计里。
fn rejection(status: u16, body: &str) -> String {
    let parsed: serde_json::Value = serde_json::from_str(body).unwrap_or(serde_json::Value::Null);
    let code = parsed["error"].as_str().unwrap_or("BOD_HOST_UNEXPECTED");
    let reason = parsed["reason"]
        .as_str()
        .filter(|value| !value.is_empty())
        .map(|value| format!("：{value}"))
        .unwrap_or_default();
    let mut out = format!("{code}{reason}（HTTP {status}）");
    match code {
        "BOD_SCOPE_DENIED" => out.push_str(
            "\n下一步：登记成员需要项目范围 ManageScope，登记发布操作人需要公司范围 \
             ManageScope。当前主体是宿主所在机器的账户，命令行改不了它的授权——\
             要么换一个有管理权的主体运行宿主，要么由管理者先给它授权。",
        ),
        "BOD_INVALID_ARGUMENT" => {
            out.push_str("\n下一步：主体不能为空，主体类别只有 user / agent。")
        }
        "BOD_API_DENIED" => {
            out.push_str("\n下一步：这个宿主没有装配写端口（可能是 --readonly 副本）。")
        }
        _ => {}
    }
    out
}
