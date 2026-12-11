//! 附件引用登记（v16 2.5）。
//!
//! 附件字节先由宿主写入 CAS；本模块只定义登记命令、视图与十六进制载荷边界。
//! 读权复用材料处置（`materials` / `material_references`），不另判一套。
use crate::delivery_api::TargetRef;
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

/// 请求体上限。超过即拒绝，不截断、不落库。
pub const MAX_ATTACHMENT_BYTES: usize = 8 * 1024 * 1024;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AttachmentCommand {
    pub idempotency_key: String,
    pub company_id: String,
    pub tracking_id: String,
    pub target: TargetRef,
    pub file_name: String,
    pub content_type: String,
    pub size_bytes: i64,
    pub content_digest: String,
    pub storage_ref: String,
    pub actor_id: String,
    pub correlation_id: String,
    pub decided_at: String,
}

impl AttachmentCommand {
    pub fn target_identity_key(&self) -> String {
        format!(
            "{}|{}|{}",
            self.target.customer_id,
            self.target.environment,
            self.target.deployment_unit.as_deref().unwrap_or("")
        )
    }

    pub fn payload_fields(&self) -> Vec<(&'static str, String)> {
        vec![
            ("tracking_id", self.tracking_id.clone()),
            ("target", self.target_identity_key()),
            ("file_name", self.file_name.clone()),
            ("content_type", self.content_type.clone()),
            ("size_bytes", self.size_bytes.to_string()),
            ("content_digest", self.content_digest.clone()),
        ]
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct AttachmentView {
    pub attachment_id: String,
    pub target: TargetRef,
    pub file_name: String,
    pub content_type: String,
    pub size_bytes: i64,
    pub content_digest: String,
    pub uploaded_at: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AttachmentRecord {
    pub attachment_id: String,
    pub target_id: String,
    pub target: TargetRef,
    pub file_name: String,
    pub content_type: String,
    pub size_bytes: i64,
    pub content_digest: String,
    pub uploaded_at_ms: i64,
}

impl AttachmentRecord {
    pub fn view(&self) -> AttachmentView {
        AttachmentView {
            attachment_id: self.attachment_id.clone(),
            target: self.target.clone(),
            file_name: self.file_name.clone(),
            content_type: self.content_type.clone(),
            size_bytes: self.size_bytes,
            content_digest: self.content_digest.clone(),
            uploaded_at: crate::deliverable_detail::rfc3339_from_ms(self.uploaded_at_ms),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AttachmentOutcome {
    pub attachment: AttachmentView,
    pub replayed: bool,
}

pub fn encode_hex(bytes: &[u8]) -> String {
    let mut out = String::with_capacity(bytes.len() * 2);
    for byte in bytes {
        use std::fmt::Write as _;
        let _ = write!(out, "{byte:02x}");
    }
    out
}

pub fn decode_hex(input: &str) -> Result<Vec<u8>, String> {
    let text = input.trim();
    if !text.len().is_multiple_of(2) {
        return Err("附件载荷的十六进制长度必须为偶数".to_string());
    }
    let mut bytes = Vec::with_capacity(text.len() / 2);
    let raw = text.as_bytes();
    for chunk in raw.chunks_exact(2) {
        let pair =
            std::str::from_utf8(chunk).map_err(|_| "附件载荷不是合法十六进制".to_string())?;
        let byte =
            u8::from_str_radix(pair, 16).map_err(|_| "附件载荷不是合法十六进制".to_string())?;
        bytes.push(byte);
    }
    Ok(bytes)
}
