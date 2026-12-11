//! G-1e：原生桥接白名单守卫。
//!
//! 「业务写不经过 Tauri invoke 打 SQLite」这句话如果只是文档里的承诺，它会在第一次
//! 有人图省事时失效——`invoke` 能调到壳里任何已注册的命令，加一条命令不需要改前端。
//! 所以把两侧的清单都读出来比对：
//!
//! - 壳侧：`apps/desktop/shell/src/main.rs` 的 `generate_handler![...]`；
//! - 前端：`apps/workbench/src/bridge.ts` 的 `BRIDGE_COMMANDS`。
//!
//! 两边必须**相等**：只改一边（加了命令前端不知道、或前端白名单写了壳没有的命令）
//! 都算漂移。且都必须落在下面这份硬编码白名单里——那就是「允许前端碰什么」的全部。
//!
//! 为什么放在 xtask 而不是 shell 自己的单测：`apps/desktop/shell` 是**独立 workspace**
//! （tauri 依赖图约 427 个包，不并进主工作区），所以 `cargo test --workspace` 根本
//! 不编译它。没有这条守卫，壳侧的改动在本仓没有别的门禁会看。

use std::collections::BTreeSet;
use std::fs;
use std::path::Path;

/// 允许前端调用的命令全集。改这里是一次有意的扩大授权，不是顺手补一行。
///
/// 每条都必须只读：`connection_status` 回可公开的连接事实，`host_session` 回会话密钥，
/// `subject_session` 把本地长期凭据换成短期令牌（明文不过桥，也不写业务库）。
/// 任何「写」「查库」「跑命令」的命令都不该出现在这里——业务读写走宿主 HTTP 接口。
const ALLOWED: &[&str] = &["connection_status", "host_session", "subject_session"];

/// 壳侧源码里不应出现的存储访问痕迹。`bod-app` 虽然作为路径依赖进来（取
/// `default_descriptor_path`），但窗口层自己不该开库。
const STORE_TRACES: &[&str] = &["rusqlite", "Connection::open", "sqlite3_open"];

/// CSP 必须声明的指令。少一条就有一类注入面重新打开。
const CSP_REQUIRED: &[&str] = &[
    "default-src 'self'",
    "script-src 'self'",
    "object-src 'none'",
];

/// CSP 里绝不允许出现的片段。
const CSP_FORBIDDEN: &[&str] = &["unsafe-eval"];

/// 两侧解析出的命令清单。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BridgeFacts {
    pub shell: Vec<String>,
    pub frontend: Vec<String>,
}

impl BridgeFacts {
    /// 一致性的唯一定义：集合相等，且都 ⊆ 白名单。
    pub fn consistent(&self) -> Result<(), String> {
        let shell: BTreeSet<&str> = self.shell.iter().map(String::as_str).collect();
        let frontend: BTreeSet<&str> = self.frontend.iter().map(String::as_str).collect();
        let allowed: BTreeSet<&str> = ALLOWED.iter().copied().collect();

        let extra_shell: Vec<&&str> = shell.difference(&allowed).collect();
        if !extra_shell.is_empty() {
            return Err(format!(
                "壳注册了白名单外的命令：{extra_shell:?}（改白名单必须同步改本文件 ALLOWED）"
            ));
        }
        let extra_frontend: Vec<&&str> = frontend.difference(&allowed).collect();
        if !extra_frontend.is_empty() {
            return Err(format!("前端白名单含壳未批准的命令：{extra_frontend:?}"));
        }
        if shell != frontend {
            let only_shell: Vec<&&str> = shell.difference(&frontend).collect();
            let only_frontend: Vec<&&str> = frontend.difference(&shell).collect();
            return Err(format!(
                "两侧命令清单不一致：壳独有 {only_shell:?}，前端独有 {only_frontend:?}"
            ));
        }
        Ok(())
    }
}

/// 取 `head` 之后第一对 `open`..`close` 之间的内容。
fn between<'a>(source: &'a str, head: &str, open: char, close: char) -> Option<&'a str> {
    let start = source.find(head)?;
    let rest = &source[start..];
    let from = rest.find(open)?;
    let tail = &rest[from + open.len_utf8()..];
    let to = tail.find(close)?;
    Some(&tail[..to])
}

/// 解析 `generate_handler![a, b]`。
///
/// 只认裸标识符：带路径的写法（`module::cmd`）会原样保留，于是它一定不在白名单里而报错。
/// 这里宁可误报也不做模糊匹配——模糊匹配会把「换了一种写法的新命令」静默放过。
pub fn parse_shell_handler(source: &str) -> Option<Vec<String>> {
    let body = between(source, "generate_handler!", '[', ']')?;
    Some(
        body.split(',')
            .map(str::trim)
            .filter(|item| !item.is_empty())
            .map(str::to_string)
            .collect(),
    )
}

/// 解析 `BRIDGE_COMMANDS = ["a", "b"] as const;`。
pub fn parse_frontend_whitelist(source: &str) -> Option<Vec<String>> {
    let body = between(source, "BRIDGE_COMMANDS", '[', ']')?;
    let mut out = Vec::new();
    let mut rest = body;
    while let Some(start) = rest.find('"') {
        let after = &rest[start + 1..];
        let end = after.find('"')?;
        out.push(after[..end].to_string());
        rest = &after[end + 1..];
    }
    Some(out)
}

pub fn check(root: &Path) -> bool {
    let shell_path = root.join("apps/desktop/shell/src/main.rs");
    let frontend_path = root.join("apps/workbench/src/bridge.ts");
    let shell_source = match fs::read_to_string(&shell_path) {
        Ok(text) => text,
        Err(err) => {
            println!("[G-1e] FAIL 读不到壳源码 {}：{err}", shell_path.display());
            return false;
        }
    };
    let frontend_source = match fs::read_to_string(&frontend_path) {
        Ok(text) => text,
        Err(err) => {
            println!(
                "[G-1e] FAIL 读不到桥接源码 {}：{err}",
                frontend_path.display()
            );
            return false;
        }
    };

    let (Some(shell), Some(frontend)) = (
        parse_shell_handler(&shell_source),
        parse_frontend_whitelist(&frontend_source),
    ) else {
        println!("[G-1e] FAIL 解析不到命令清单（`generate_handler![...]` 或 `BRIDGE_COMMANDS`）");
        return false;
    };

    let facts = BridgeFacts { shell, frontend };
    if let Err(reason) = facts.consistent() {
        println!("[G-1e] FAIL {reason}");
        println!("  壳：{:?}", facts.shell);
        println!("  前端：{:?}", facts.frontend);
        return false;
    }

    let traces: Vec<&str> = STORE_TRACES
        .iter()
        .copied()
        .filter(|needle| shell_source.contains(needle))
        .collect();
    if !traces.is_empty() {
        println!("[G-1e] FAIL 窗口层出现存储访问痕迹：{traces:?}");
        return false;
    }

    if !check_csp(root) {
        return false;
    }

    println!(
        "[G-1e] PASS 桥接命令两侧一致且仅白名单（{:?}），窗口层不碰存储，CSP 已收紧",
        facts.shell
    );
    true
}

/// 从 `tauri.conf.json` 取 `security.csp` 的字符串值。`null` 或缺席都返回 `None`。
fn read_csp(conf: &str) -> Option<String> {
    let after = &conf[conf.find("\"csp\"")? + "\"csp\"".len()..];
    let after = after.trim_start().strip_prefix(':')?.trim_start();
    let rest = after.strip_prefix('"')?;
    let end = rest.find('"')?;
    Some(rest[..end].to_string())
}

/// CSP 的判据。「配置层已收紧」如果没人守，下一次有人图省事就退回 `null`。
fn check_csp(root: &Path) -> bool {
    let path = root.join("apps/desktop/shell/tauri.conf.json");
    let conf = match fs::read_to_string(&path) {
        Ok(text) => text,
        Err(err) => {
            println!("[G-1e] FAIL 读不到桌面壳配置 {}：{err}", path.display());
            return false;
        }
    };

    let Some(csp) = read_csp(&conf) else {
        println!(
            "[G-1e] FAIL `security.csp` 为 null 或被移除：WebView 里任何注入脚本都能拿到会话密钥"
        );
        return false;
    };

    let missing: Vec<&&str> = CSP_REQUIRED
        .iter()
        .filter(|needle| !csp.contains(**needle))
        .collect();
    if !missing.is_empty() {
        println!("[G-1e] FAIL CSP 缺少必需指令：{missing:?}");
        return false;
    }

    let forbidden: Vec<&&str> = CSP_FORBIDDEN
        .iter()
        .filter(|needle| csp.contains(**needle))
        .collect();
    if !forbidden.is_empty() {
        println!("[G-1e] FAIL CSP 含禁止片段：{forbidden:?}");
        return false;
    }

    // `style-src 'unsafe-inline'` 是允许的（Vue 会给元素写内联 style 属性），
    // 但 `script-src` 带 `unsafe` 等于把「注入脚本不能执行」这条直接作废。
    match script_src_is_safe(&csp) {
        Ok(()) => true,
        Err(reason) => {
            println!("[G-1e] FAIL {reason}");
            false
        }
    }
}

/// `script-src` 这一段的唯一判据：存在，且不含 `unsafe`。
fn script_src_is_safe(csp: &str) -> Result<(), String> {
    match csp
        .split(';')
        .map(str::trim)
        .find(|part| part.starts_with("script-src"))
    {
        Some(directive) if directive.contains("unsafe") => {
            Err(format!("script-src 含 unsafe：{directive}"))
        }
        Some(_) => Ok(()),
        None => Err("CSP 没有 script-src 指令".to_string()),
    }
}

/// 违例注入：证明 `consistent` 真会拦住三种漂移，而不是永远返回 Ok。
pub fn self_test() -> bool {
    let base = BridgeFacts {
        shell: vec!["connection_status".into(), "host_session".into()],
        frontend: vec!["connection_status".into(), "host_session".into()],
    };
    let cases = [
        ("合规样例通过", base.consistent().is_ok()),
        (
            "壳偷偷加一条命令被发现",
            BridgeFacts {
                shell: vec![
                    "connection_status".into(),
                    "host_session".into(),
                    "sql_query".into(),
                ],
                ..base.clone()
            }
            .consistent()
            .is_err(),
        ),
        (
            "前端白名单写了壳没有的命令被发现",
            BridgeFacts {
                frontend: vec![
                    "connection_status".into(),
                    "host_session".into(),
                    "history_list".into(),
                ],
                ..base.clone()
            }
            .consistent()
            .is_err(),
        ),
        (
            "两边都改但不在白名单内被发现",
            BridgeFacts {
                shell: vec!["read_file".into()],
                frontend: vec!["read_file".into()],
            }
            .consistent()
            .is_err(),
        ),
        (
            "解析器能从真实写法里取出命令",
            parse_shell_handler(
                "        .invoke_handler(tauri::generate_handler![connection_status, host_session])\n",
            ) == Some(vec!["connection_status".into(), "host_session".into()]),
        ),
        (
            "解析器能从前端常量里取出命令",
            parse_frontend_whitelist(
                "export const BRIDGE_COMMANDS = [\"connection_status\", \"host_session\"] as const;\n",
            ) == Some(vec!["connection_status".into(), "host_session".into()]),
        ),
    ];

    let failed: Vec<&str> = cases
        .iter()
        .filter(|(_, ok)| !ok)
        .map(|(name, _)| *name)
        .collect();
    if failed.is_empty() {
        true
    } else {
        println!("[self-test] FAIL 桥接守卫未拦住：{failed:?}");
        false
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn handler_parser_takes_bare_identifiers() {
        let parsed =
            parse_shell_handler("tauri::generate_handler![connection_status, host_session]");
        assert_eq!(
            parsed,
            Some(vec![
                "connection_status".to_string(),
                "host_session".to_string()
            ])
        );
    }

    #[test]
    fn frontend_parser_ignores_comments_around_the_array() {
        let source =
            "// 注释里有 \"引号\"\nexport const BRIDGE_COMMANDS = [\"a\", \"b\"] as const;\n";
        assert_eq!(
            parse_frontend_whitelist(source),
            Some(vec!["a".to_string(), "b".to_string()])
        );
    }

    #[test]
    fn consistency_rejects_one_sided_addition() {
        let facts = BridgeFacts {
            shell: vec!["connection_status".into()],
            frontend: vec!["connection_status".into(), "host_session".into()],
        };
        assert!(facts.consistent().is_err());
    }

    #[test]
    fn consistency_accepts_the_real_pair() {
        let facts = BridgeFacts {
            shell: vec!["connection_status".into(), "host_session".into()],
            frontend: vec!["host_session".into(), "connection_status".into()],
        };
        assert!(facts.consistent().is_ok(), "顺序不同不该算漂移");
    }

    #[test]
    fn missing_macro_is_not_silently_empty() {
        assert_eq!(parse_shell_handler("fn main() {}"), None);
    }

    #[test]
    fn csp_parser_reads_the_string_value() {
        let conf = r#"{ "security": { "csp": "default-src 'self'; script-src 'self'" } }"#;
        assert_eq!(
            read_csp(conf),
            Some("default-src 'self'; script-src 'self'".to_string())
        );
    }

    #[test]
    fn csp_null_is_not_a_value() {
        assert_eq!(read_csp(r#"{ "security": { "csp": null } }"#), None);
        assert_eq!(read_csp(r#"{ "security": {} }"#), None);
    }

    #[test]
    fn script_src_with_unsafe_is_rejected_but_style_unsafe_inline_is_fine() {
        assert!(
            script_src_is_safe("default-src 'self'; script-src 'self' 'unsafe-inline'").is_err()
        );
        assert!(script_src_is_safe("script-src 'self'; style-src 'self' 'unsafe-inline'").is_ok());
        assert!(script_src_is_safe("default-src 'self'").is_err());
    }
}
