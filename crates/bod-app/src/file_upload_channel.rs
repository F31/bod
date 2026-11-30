//! 本地目录文件上传渠道（resume-scope 2.2）。
//!
//! 连接实例是已登记的目的地目录：路径只是定位，身份是打开目录句柄读到的
//! volume/file。受理仍走 `bod tracking send`；本模块只做外调。外调前复核
//! 发布授权、证据与渠道登记；写文件在事务外；回执、失败与 unknown 分别落库。
//! 结果未知不得再写一次。失败可重试并累计外调次数；写出后无回执时重开宿主按相同摘要补记，不覆盖。

use crate::authorization::Principal;
use crate::domain::Scope;
use crate::domain::artifact::sha256_hex;
use crate::repository_identity::DirectoryObservation;
use crate::store::{SqliteStore, StoreError};
use std::path::{Path, PathBuf};

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum FileUploadError {
    EmptyChannel,
    InvalidScope,
    Unauthorized,
    NotRegistered,
    Revoked,
    ScopeMismatch,
    IdentityMismatch,
    InvalidDestination(String),
    IntentNotFound,
    ChannelMismatch { intent: String, channel: String },
    UnknownNoResend,
    DestConflict,
    WriteFailed(String),
}

impl FileUploadError {
    pub fn code(&self) -> &'static str {
        match self {
            Self::EmptyChannel => "FILE_UPLOAD_EMPTY_CHANNEL",
            Self::InvalidScope => "FILE_UPLOAD_INVALID_SCOPE",
            Self::Unauthorized => "FILE_UPLOAD_UNAUTHORIZED",
            Self::NotRegistered => "FILE_UPLOAD_NOT_REGISTERED",
            Self::Revoked => "FILE_UPLOAD_CHANNEL_REVOKED",
            Self::ScopeMismatch => "FILE_UPLOAD_SCOPE_MISMATCH",
            Self::IdentityMismatch => "FILE_UPLOAD_IDENTITY_MISMATCH",
            Self::InvalidDestination(_) => "FILE_UPLOAD_INVALID_DESTINATION",
            Self::IntentNotFound => "FILE_UPLOAD_INTENT_NOT_FOUND",
            Self::ChannelMismatch { .. } => "FILE_UPLOAD_CHANNEL_MISMATCH",
            Self::UnknownNoResend => "FILE_UPLOAD_UNKNOWN_NO_RESEND",
            Self::DestConflict => "FILE_UPLOAD_DEST_CONFLICT",
            Self::WriteFailed(_) => "FILE_UPLOAD_WRITE_FAILED",
        }
    }

    pub fn explain(&self) -> String {
        match self {
            Self::EmptyChannel => "文件上传必须指定已登记的渠道实例".into(),
            Self::InvalidScope => "文件上传的公司、项目或渠道标识不成立".into(),
            Self::Unauthorized => "当前主体不是发布操作人，不能外发文件".into(),
            Self::NotRegistered => "渠道实例尚未登记，不能向外发文件".into(),
            Self::Revoked => "渠道实例已撤销，旧身份不得再指向目的地".into(),
            Self::ScopeMismatch => "渠道实例不属于这个项目".into(),
            Self::IdentityMismatch => "目的地目录身份与登记不一致：不得把旧渠道指向另一目录".into(),
            Self::InvalidDestination(detail) => format!("路径不是可写入的目的地目录：{detail}"),
            Self::IntentNotFound => "发送意图不存在，或不属于这家公司".into(),
            Self::ChannelMismatch { intent, channel } => {
                format!("发送意图绑定通道 {intent}，上传请求的是 {channel}：不能换渠道外发")
            }
            Self::UnknownNoResend => "上次外发结果未知：必须先对账，不得盲重发".into(),
            Self::DestConflict => "目的地已有不同内容的同名文件：不覆盖，记失败".into(),
            Self::WriteFailed(detail) => format!("写入目的地失败：{detail}"),
        }
    }
}

impl std::fmt::Display for FileUploadError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.explain())
    }
}

impl std::error::Error for FileUploadError {}

pub struct FileChannelCommand<'a> {
    pub scope: &'a Scope,
    pub channel_id: &'a str,
    pub actor: &'a Principal,
    pub correlation_id: &'a str,
    pub at: &'a str,
    pub at_ms: i64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FileChannelMutation {
    Registered,
    Replay,
    Revoked,
    Denied,
    InvalidScope,
    IdentityConflict,
    NotRegistered,
    AlreadyRevoked,
}

impl FileChannelMutation {
    pub fn code(self) -> &'static str {
        match self {
            Self::Registered => "registered",
            Self::Replay => "replay",
            Self::Revoked => "revoked",
            Self::Denied => "denied",
            Self::InvalidScope => "invalid_scope",
            Self::IdentityConflict => "identity_conflict",
            Self::NotRegistered => "not_registered",
            Self::AlreadyRevoked => "already_revoked",
        }
    }

    pub fn allowed(self) -> bool {
        matches!(self, Self::Registered | Self::Replay | Self::Revoked)
    }
}

#[derive(Debug, Clone)]
pub struct FileUploadRequest {
    pub company_id: String,
    pub project_id: String,
    pub channel_id: String,
    pub path: PathBuf,
    pub intent_id: String,
    pub actor: Principal,
    pub correlation_id: String,
    pub decided_at: String,
}

impl FileUploadRequest {
    pub(crate) fn scope(&self) -> Scope {
        Scope {
            company_id: crate::domain::DomainId::new(self.company_id.as_str()),
            project_id: Some(crate::domain::DomainId::new(self.project_id.as_str())),
            issue_id: None,
        }
    }

    pub(crate) fn command<'a>(&'a self, scope: &'a Scope) -> FileChannelCommand<'a> {
        FileChannelCommand {
            scope,
            channel_id: self.channel_id.as_str(),
            actor: &self.actor,
            correlation_id: self.correlation_id.as_str(),
            at: self.decided_at.as_str(),
            at_ms: 0,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
pub struct FileUploadReceipt {
    pub send_intent_id: String,
    pub channel_id: String,
    pub dest_file: String,
    pub content_sha256: String,
    pub byte_count: u64,
    pub outbound_calls: u32,
    pub replayed: bool,
    pub delivery_status: &'static str,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum UploadAttempt {
    Written {
        dest_file: String,
        digest: String,
        bytes: usize,
    },
    AlreadyPresent {
        dest_file: String,
        digest: String,
        bytes: usize,
    },
    Unreadable {
        dest_file: String,
    },
    Conflict,
    WriteFailed(String),
}

pub fn dest_file_name(intent_id: &str) -> String {
    format!("{intent_id}.txt")
}

/// 把已审正文写到目的地。已有相同摘要则不再写；不同内容不覆盖。
pub fn write_payload(dest_dir: &Path, intent_id: &str, payload: &[u8]) -> UploadAttempt {
    let dest_file = dest_file_name(intent_id);
    let dest = dest_dir.join(&dest_file);
    let expected = sha256_hex(payload);
    if dest.exists() {
        return match std::fs::read(&dest) {
            Ok(existing) => {
                let digest = sha256_hex(&existing);
                if digest == expected {
                    UploadAttempt::AlreadyPresent {
                        dest_file,
                        digest,
                        bytes: existing.len(),
                    }
                } else {
                    UploadAttempt::Conflict
                }
            }
            Err(_) => UploadAttempt::Unreadable { dest_file },
        };
    }
    let part = dest_dir.join(format!(".{intent_id}.part"));
    if let Err(err) = std::fs::write(&part, payload) {
        let _ = std::fs::remove_file(&part);
        return UploadAttempt::WriteFailed(err.to_string());
    }
    if let Err(err) = std::fs::rename(&part, &dest) {
        let _ = std::fs::remove_file(&part);
        return UploadAttempt::WriteFailed(err.to_string());
    }
    match std::fs::read(&dest) {
        Ok(readback) if sha256_hex(&readback) == expected => UploadAttempt::Written {
            dest_file,
            digest: expected,
            bytes: readback.len(),
        },
        Ok(_) | Err(_) => UploadAttempt::Unreadable { dest_file },
    }
}

/// 写宿主上的第二时点入口：目的地只从渠道登记读取，调用方不传路径或字节。
#[derive(Debug, Clone)]
pub struct RegisteredUploadRequest {
    pub company_id: String,
    pub project_id: String,
    pub channel_id: String,
    pub intent_id: String,
    pub actor: Principal,
    pub correlation_id: String,
    pub decided_at: String,
}

/// 按已登记渠道写出草稿正文。请求里没有目的地路径，也没有文件字节。
pub fn dispatch_registered_upload(
    store: &mut SqliteStore,
    request: &RegisteredUploadRequest,
    now_ms: i64,
) -> Result<FileUploadReceipt, StoreError> {
    let dest = store
        .file_upload_dest_dir(&request.company_id, &request.channel_id)?
        .ok_or(FileUploadError::NotRegistered)?;
    upload_file(
        store,
        &FileUploadRequest {
            company_id: request.company_id.clone(),
            project_id: request.project_id.clone(),
            channel_id: request.channel_id.clone(),
            path: PathBuf::from(dest),
            intent_id: request.intent_id.clone(),
            actor: request.actor.clone(),
            correlation_id: request.correlation_id.clone(),
            decided_at: request.decided_at.clone(),
        },
        now_ms,
    )
}

/// 外调前复核，事务外写文件，再持久化回执 / 失败 / unknown。
pub fn upload_file(
    store: &mut SqliteStore,
    request: &FileUploadRequest,
    now_ms: i64,
) -> Result<FileUploadReceipt, StoreError> {
    let scope = request.scope();
    let mut command = request.command(&scope);
    command.at_ms = now_ms;
    let observation = DirectoryObservation::capture(&request.path)
        .map_err(|err| FileUploadError::InvalidDestination(err.to_string()))?;
    if let Some(existing) = store.file_upload_receipt(&request.company_id, &request.intent_id)? {
        return Ok(existing);
    }
    store.admit_file_upload(&command, &observation, &request.intent_id, now_ms)?;
    let payload = store.draft_text_for_send_intent(&request.company_id, &request.intent_id)?;
    let attempt = write_payload(&request.path, &request.intent_id, payload.as_bytes());
    store.persist_file_upload(&command, &observation, &request.intent_id, &attempt, now_ms)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicU64, Ordering};

    fn temp_dir() -> PathBuf {
        static NEXT: AtomicU64 = AtomicU64::new(0);
        let path = std::env::temp_dir().join(format!(
            "bod-file-upload-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        std::fs::create_dir(&path).unwrap();
        path
    }

    #[test]
    fn write_payload_creates_file_with_content_digest() {
        let dir = temp_dir();
        let attempt = write_payload(&dir, "send-a", b"hello");
        match attempt {
            UploadAttempt::Written {
                dest_file,
                digest,
                bytes,
            } => {
                assert_eq!(dest_file, "send-a.txt");
                assert_eq!(bytes, 5);
                assert_eq!(digest, sha256_hex(b"hello"));
                assert_eq!(std::fs::read(dir.join("send-a.txt")).unwrap(), b"hello");
            }
            other => panic!("{other:?}"),
        }
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn same_digest_is_already_present() {
        let dir = temp_dir();
        write_payload(&dir, "send-a", b"hello");
        let attempt = write_payload(&dir, "send-a", b"hello");
        assert!(matches!(attempt, UploadAttempt::AlreadyPresent { .. }));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn different_digest_does_not_overwrite() {
        let dir = temp_dir();
        write_payload(&dir, "send-a", b"hello");
        let attempt = write_payload(&dir, "send-a", b"other");
        assert_eq!(attempt, UploadAttempt::Conflict);
        assert_eq!(std::fs::read(dir.join("send-a.txt")).unwrap(), b"hello");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn unknown_no_resend_has_a_stable_code() {
        assert_eq!(
            FileUploadError::UnknownNoResend.code(),
            "FILE_UPLOAD_UNKNOWN_NO_RESEND"
        );
        assert!(FileUploadError::UnknownNoResend.explain().contains("对账"));
    }
}
