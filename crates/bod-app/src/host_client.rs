//! CLI 侧的宿主客户端（切片 1 / 5.1）。
//!
//! 写命令不再自己打开 SQLite：它们读描述文件、换会话密钥、把请求交给本机宿主。
//! 这样「唯一业务写者」才成立——第二把写连接不是被约定禁止，而是根本没有那一行代码。
//!
//! 这一层刻意只做三件事：定位、探活、转发。业务判定留在宿主那边，客户端不做预判，
//! 否则 CLI 与 HTTP 会各自演化出一套「谁有权限」的答案。

use crate::host_handshake::{self, AttachedHost, HostError};
use std::path::Path;
use std::time::Duration;

/// 描述文件缺失、宿主未运行或描述过期：写命令的统一拒绝码。
///
/// 与「宿主拒绝写入」（`BOD_API_DENIED` / 业务码）分开，是因为处置不同：
/// 前者要人先把宿主起起来，后者是这次请求本身不成立。
pub const HOST_UNAVAILABLE: &str = "BOD_HOST_UNAVAILABLE";

/// 客户端侧失败。不携带令牌，也不重复宿主的状态码语义。
#[derive(Debug)]
pub enum ClientError {
    /// 没有宿主可用：描述文件缺失/不可读、连接失败、健康检查或握手失败。
    Unavailable(String),
    /// 宿主明确拒绝会话（握手 401）。
    Denied,
    /// 宿主在，但响应不符合协议。
    Protocol(String),
}

impl ClientError {
    pub fn code(&self) -> &'static str {
        match self {
            Self::Unavailable(_) => HOST_UNAVAILABLE,
            Self::Denied => "BOD_API_DENIED",
            Self::Protocol(_) => "BOD_HOST_PROTOCOL",
        }
    }

    pub fn explain(&self) -> String {
        match self {
            Self::Unavailable(detail) => format!(
                "本机没有可用的写宿主（{detail}）。先运行 `bod serve --db <库>`，\
                 写命令只经宿主落库；本命令不会自己打开可写数据库"
            ),
            Self::Denied => {
                "宿主拒绝了会话密钥：描述文件可能已被替换，重启宿主后重新读取".to_string()
            }
            Self::Protocol(detail) => format!("宿主响应不符合协议：{detail}"),
        }
    }
}

impl std::fmt::Display for ClientError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.explain())
    }
}

impl std::error::Error for ClientError {}

impl From<HostError> for ClientError {
    fn from(err: HostError) -> Self {
        match err {
            HostError::Denied => Self::Denied,
            HostError::Protocol(detail) => Self::Protocol(detail),
            HostError::Descriptor(detail) => Self::Unavailable(detail),
            HostError::Unreachable(detail) => Self::Unavailable(detail),
            HostError::Io(detail) => Self::Unavailable(detail),
        }
    }
}

/// 已连上的宿主。持有会话密钥，因此不派生 `Debug`/`Display`。
pub struct HostClient {
    attached: AttachedHost,
    timeout: Duration,
}

impl HostClient {
    /// 默认超时。本机回环，2 秒够用；太长会把「宿主卡住」表现成「命令很慢」。
    pub const DEFAULT_TIMEOUT: Duration = Duration::from_secs(2);

    /// 读描述文件并握手。任何一步失败都是 `BOD_HOST_UNAVAILABLE`。
    pub fn attach(descriptor_path: &Path, timeout: Duration) -> Result<Self, ClientError> {
        let attached = host_handshake::probe(descriptor_path, timeout)?;
        Ok(Self { attached, timeout })
    }

    /// 可安全记录的一段事实：不含令牌。
    pub fn address(&self) -> &str {
        &self.attached.descriptor.address
    }

    pub fn instance_id(&self) -> &str {
        &self.attached.descriptor.instance_id
    }

    /// 带会话密钥发一个 JSON 请求。传输层失败与业务状态码分开返回：
    /// 4xx/5xx 是宿主的**回答**，调用方要按码解释，不能当成「连不上」。
    pub fn post_json(&self, path: &str, body: &str) -> Result<(u16, String), ClientError> {
        self.call("POST", path, Some(body))
    }

    /// 用调用方给的 Bearer 发 POST。只用于「用长期主体凭据换短期令牌」：
    /// 那条路由不认宿主会话密钥（ADR-0014）。
    pub fn post_json_as(
        &self,
        path: &str,
        bearer: &str,
        body: &str,
    ) -> Result<(u16, String), ClientError> {
        self.call_with_bearer("POST", path, Some(body), bearer)
    }

    pub fn get(&self, path: &str) -> Result<(u16, String), ClientError> {
        self.call("GET", path, None)
    }

    /// 删除一个资源（成员/发布操作人的停用）。
    ///
    /// 停用不带请求体：被停用的主体身份在路径里。允许「路径 + 体」两处都能指定主体，
    /// 写错一处就会被另一处盖住，而这里盖掉的是权限。
    pub fn delete(&self, path: &str) -> Result<(u16, String), ClientError> {
        self.call("DELETE", path, None)
    }

    fn call(
        &self,
        method: &str,
        path: &str,
        body: Option<&str>,
    ) -> Result<(u16, String), ClientError> {
        self.call_with_bearer(method, path, body, &self.attached.session_key)
    }

    fn call_with_bearer(
        &self,
        method: &str,
        path: &str,
        body: Option<&str>,
        bearer: &str,
    ) -> Result<(u16, String), ClientError> {
        let address = &self.attached.descriptor.address;
        let payload = body.unwrap_or("");
        let mut request = format!(
            "{method} {path} HTTP/1.1\r\nHost: {address}\r\n\
             Authorization: Bearer {bearer}\r\n\
             Content-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
            payload.len()
        );
        request.push_str(payload);
        host_handshake::roundtrip(address, self.timeout, &request).map_err(ClientError::from)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 描述文件不存在时必须是「没有宿主」，而不是 I/O 报错的原文：
    /// 写命令的退出码与提示都靠这一个码分流。
    #[test]
    fn a_missing_descriptor_is_reported_as_no_host() {
        let path = std::env::temp_dir().join(format!(
            "bod-host-client-missing-{}-{}.json",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map(|value| value.as_nanos())
                .unwrap_or(0)
        ));
        let err = match HostClient::attach(&path, HostClient::DEFAULT_TIMEOUT) {
            Err(err) => err,
            Ok(_) => panic!("没有描述文件时不得连上宿主"),
        };
        assert_eq!(err.code(), HOST_UNAVAILABLE);
        assert!(
            err.explain().contains("bod serve"),
            "提示要给出下一步：{}",
            err.explain()
        );
    }

    /// 描述文件在、宿主不在：同样是「没有宿主」，不是协议错。
    #[test]
    fn a_stale_descriptor_is_reported_as_no_host() {
        let dir = std::env::temp_dir().join(format!(
            "bod-host-client-stale-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map(|value| value.as_nanos())
                .unwrap_or(0)
        ));
        std::fs::create_dir_all(&dir).expect("应可建目录");
        let path = dir.join(host_handshake::DESCRIPTOR_FILE);
        let descriptor = host_handshake::HostDescriptor {
            protocol: host_handshake::PROTOCOL.to_string(),
            // 无人监听的端口：连接会立刻被拒。
            address: "127.0.0.1:1".to_string(),
            pid: std::process::id(),
            instance_id: "inst-gone".to_string(),
            handshake_token: "token".to_string(),
            written_at_ms: 0,
        };
        host_handshake::write_descriptor(&path, &descriptor).expect("描述应可写");
        let err = match HostClient::attach(&path, Duration::from_millis(300)) {
            Err(err) => err,
            Ok(_) => panic!("没有监听者时不得连上宿主"),
        };
        assert_eq!(err.code(), HOST_UNAVAILABLE);
        let _ = std::fs::remove_dir_all(&dir);
    }
}
