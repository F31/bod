//! bod-execution/v1 节点接入点（P6 2.10—2.16）。
//!
//! 本模块只定义宿主对节点的持久端口与线网校验；SQLite 实现在
//! `store/node_gateway.rs`。边界：
//! - 设备/运行/上传令牌只从 `Authorization` 头进入，库中只留 SHA-256；
//! - 事件先验签、再幂等、再水位，验签失败不落任何事件；
//! - 消息结构以 `docs/contracts/bod-execution-v1/` 为准，本模块不另造第二份线网定义。
//! - TLS 不在本模块终止；ADR-0016 规定由前置代理负责，本模块只处理明文 HTTP。

use std::collections::BTreeMap;

use base64::Engine as _;
use serde_json::{Value, json};
use sha2::{Digest as _, Sha256};

pub const PROTOCOL: &str = "bod-execution/v1";
pub const CONTRACT_REVISION: u32 = 2;
pub const MIN_SUPPORTED_NODE_REVISION: u32 = 1;
pub const HOST_CAPABILITIES: &[&str] = &["artifact_upload", "decision_downlink", "key_rotation"];
pub const MAX_ARTIFACT_BYTES: u64 = 52_428_800;
pub const DEFAULT_HEARTBEAT_SECS: u64 = 30;

pub type Result<T> = std::result::Result<T, GatewayError>;

#[derive(Debug, Clone)]
pub struct GatewayError {
    pub status: u16,
    pub code: &'static str,
    pub message: String,
}

impl GatewayError {
    pub fn new(status: u16, code: &'static str, message: impl Into<String>) -> Self {
        Self {
            status,
            code,
            message: message.into(),
        }
    }

    pub fn unauthorized(code: &'static str, message: impl Into<String>) -> Self {
        Self::new(401, code, message)
    }

    pub fn conflict(code: &'static str, message: impl Into<String>) -> Self {
        Self::new(409, code, message)
    }

    pub fn bad_request(code: &'static str, message: impl Into<String>) -> Self {
        Self::new(400, code, message)
    }

    pub fn unavailable(message: impl Into<String>) -> Self {
        Self::new(503, "BOD_NODE_OVERLOADED", message)
    }
}

#[derive(Debug, Clone)]
pub struct DeviceAuth {
    pub node_id: String,
    pub company_id: String,
    pub key_id: String,
    pub public_key: String,
    pub contract_revision: u32,
    pub max_concurrent_runs: u32,
    pub parallel_project_scope: String,
    pub projects_offered: Vec<String>,
    pub adapters: BTreeMap<String, Value>,
}

#[derive(Debug, Clone)]
pub struct RunAuth {
    pub node_id: String,
    pub company_id: String,
    pub run_id: String,
    pub lease_id: String,
    pub attempt: u32,
    pub generation: u32,
}

#[derive(Debug, Clone)]
pub struct AssignmentView {
    pub assignment_id: String,
    pub run_id: String,
    pub node_id: String,
    pub project_id: String,
    pub adapter_id: String,
    pub attempt: u32,
    pub generation: u32,
    pub lease_id: String,
    pub lease_expires_at_ms: i64,
    pub accepted_through: u64,
}

/// 宿主节点接入点的持久端口。所有方法都在单写 UnitOfWork 内执行。
pub trait NodeGateway: Send + Sync {
    fn mint_pairing_code(&self, ttl_ms: i64, max_attempts: u32, now_ms: i64) -> Result<Value>;
    fn request_pairing(&self, request: &Value, now_ms: i64) -> Result<Value>;
    fn pairing_status(&self, request_id: &str, code: &str, now_ms: i64) -> Result<Value>;
    fn list_pairings(&self, now_ms: i64) -> Result<Vec<Value>>;
    fn approve_pairing(
        &self,
        request_id: &str,
        approved_by: &str,
        project_ids: &[String],
        role: &str,
        now_ms: i64,
    ) -> Result<Value>;
    fn reject_pairing(&self, request_id: &str, reason: &str, now_ms: i64) -> Result<Value>;

    fn register(&self, device: &DeviceAuth, request: &Value, now_ms: i64) -> Result<Value>;
    fn claim(&self, device: &DeviceAuth, request: &Value, now_ms: i64) -> Result<Value>;
    fn renew(&self, run: &RunAuth, request: &Value, now_ms: i64) -> Result<Value>;
    fn ingest_events(&self, run: &RunAuth, request: &Value, now_ms: i64) -> Result<Value>;
    fn artifact_ticket(
        &self,
        run: &RunAuth,
        request: &Value,
        upload_base: &str,
        now_ms: i64,
    ) -> Result<Value>;
    fn store_upload(
        &self,
        ticket_id: &str,
        credential: &str,
        bytes: &[u8],
        now_ms: i64,
    ) -> Result<()>;
    fn context(&self, run: &RunAuth, attempt: u32, generation: u32) -> Result<(Vec<u8>, String)>;
    fn result(&self, run: &RunAuth, request: &Value, now_ms: i64) -> Result<Value>;
    fn rotate_key(&self, device: &DeviceAuth, request: &Value, now_ms: i64) -> Result<Value>;
    fn poll(&self, node_id: &str, cursor: u64) -> Result<Value>;
    fn downlink_after(&self, node_id: &str, cursor: u64) -> Result<Vec<Value>>;

    fn enqueue_assignment(&self, request: &Value, now_ms: i64) -> Result<Value>;
    fn cancel_assignment(&self, assignment_id: &str, reason: &str, now_ms: i64) -> Result<Value>;
    fn revoke_node(
        &self,
        node_id: &str,
        reason: &str,
        key_ids: Option<&[String]>,
        now_ms: i64,
    ) -> Result<Value>;
    fn list_intents(&self, run_id: Option<&str>) -> Result<Vec<Value>>;
    fn decide_intent(
        &self,
        intent_id: &str,
        decision: &str,
        reason_code: &str,
        allow_expires_at: Option<&str>,
        now_ms: i64,
    ) -> Result<Value>;

    fn authenticate_device(&self, token: &str, now_ms: i64) -> Result<DeviceAuth>;
    fn authenticate_run(&self, token: &str, now_ms: i64) -> Result<RunAuth>;
}

// ---------------------------------------------------------------------------
// 凭据与摘要
// ---------------------------------------------------------------------------

pub fn random_token(prefix: &str) -> String {
    let mut bytes = [0u8; 32];
    getrandom::fill(&mut bytes).expect("OS 熵不可用");
    format!("{prefix}_{}", hex(&bytes))
}

pub fn token_hash(token: &str) -> String {
    format!("sha256:{}", hex(&Sha256::digest(token.as_bytes())))
}

pub fn sha256_ref(bytes: &[u8]) -> String {
    format!("sha256:{}", hex(&Sha256::digest(bytes)))
}

pub fn sha256_raw(bytes: &[u8]) -> [u8; 32] {
    Sha256::digest(bytes).into()
}

pub fn hex(bytes: &[u8]) -> String {
    let mut out = String::with_capacity(bytes.len() * 2);
    for byte in bytes {
        use std::fmt::Write as _;
        let _ = write!(out, "{byte:02x}");
    }
    out
}

pub fn now_utc(now_ms: i64) -> String {
    // 契约只要求秒级 UTC；本仓没有 chrono，按 Unix 秒做民用日期换算。
    let secs = now_ms.div_euclid(1000);
    let (year, month, day, hour, minute, second) = civil_from_unix(secs);
    format!("{year:04}-{month:02}-{day:02}T{hour:02}:{minute:02}:{second:02}Z")
}

fn civil_from_unix(secs: i64) -> (i64, u32, u32, u32, u32, u32) {
    let days = secs.div_euclid(86_400);
    let rem = secs.rem_euclid(86_400) as u32;
    let z = days + 719_468;
    let era = if z >= 0 { z } else { z - 146_096 } / 146_097;
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let y = yoe + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let year = if m <= 2 { y + 1 } else { y };
    (
        year,
        m as u32,
        d as u32,
        rem / 3600,
        (rem % 3600) / 60,
        rem % 60,
    )
}

pub fn parse_base64(value: &str, prefix: &str) -> Result<Vec<u8>> {
    let body = value.strip_prefix(prefix).ok_or_else(|| {
        GatewayError::bad_request("BOD_NODE_SIGNATURE_INVALID", "签名或公钥前缀不符")
    })?;
    base64::engine::general_purpose::STANDARD
        .decode(body)
        .map_err(|_| GatewayError::bad_request("BOD_NODE_SIGNATURE_INVALID", "base64 不可解码"))
}

pub fn canonical_object(value: &Value) -> Result<Vec<u8>> {
    let text = value.to_string();
    crate::canonical_json::CanonicalValue::parse(&text)
        .map(|value| value.canonical_bytes())
        .map_err(|err| GatewayError::bad_request("BOD_NODE_SIGNATURE_INVALID", err.to_string()))
}

pub fn event_digest(event: &Value) -> Result<String> {
    let mut object = event
        .as_object()
        .cloned()
        .ok_or_else(|| GatewayError::bad_request("BOD_NODE_SIGNATURE_INVALID", "事件不是对象"))?;
    object.remove("signature");
    Ok(sha256_ref(&canonical_object(&Value::Object(object))?))
}

pub fn verify_ed25519(public_key: &str, signature: &str, message: &[u8]) -> Result<()> {
    use ed25519_dalek::{Signature, Verifier, VerifyingKey};
    let key_bytes: [u8; 32] = parse_base64(public_key, "ed25519:")?
        .try_into()
        .map_err(|_| GatewayError::bad_request("BOD_NODE_SIGNATURE_INVALID", "公钥不是 32 字节"))?;
    let sig_bytes: [u8; 64] = parse_base64(signature, "ed25519:")?
        .try_into()
        .map_err(|_| GatewayError::bad_request("BOD_NODE_SIGNATURE_INVALID", "签名不是 64 字节"))?;
    let key = VerifyingKey::from_bytes(&key_bytes).map_err(|_| {
        GatewayError::bad_request("BOD_NODE_SIGNATURE_INVALID", "Ed25519 公钥不合法")
    })?;
    let signature = Signature::from_bytes(&sig_bytes);
    key.verify(message, &signature)
        .map_err(|_| GatewayError::bad_request("BOD_NODE_SIGNATURE_INVALID", "签名验证失败"))
}

pub fn verify_event_signature(event: &Value, public_key: &str) -> Result<String> {
    let digest = event_digest(event)?;
    let raw: [u8; 32] = hex_decode(digest.trim_start_matches("sha256:"))
        .try_into()
        .map_err(|_| GatewayError::bad_request("BOD_NODE_SIGNATURE_INVALID", "事件摘要长度错误"))?;
    let mut message = b"bod-execution/v1 event\n".to_vec();
    message.extend_from_slice(&raw);
    let signature = event
        .get("signature")
        .and_then(Value::as_str)
        .ok_or_else(|| GatewayError::bad_request("BOD_NODE_SIGNATURE_INVALID", "事件缺签名"))?;
    verify_ed25519(public_key, signature, &message)?;
    Ok(digest)
}

pub fn batch_digest(batch: &Value) -> Result<String> {
    let digests = if let Some(digests) = batch.get("event_digests").and_then(Value::as_array) {
        digests
            .iter()
            .map(|value| {
                value.as_str().map(str::to_string).ok_or_else(|| {
                    GatewayError::bad_request(
                        "BOD_NODE_SIGNATURE_INVALID",
                        "event_digests 不是字符串",
                    )
                })
            })
            .collect::<Result<Vec<_>>>()?
    } else {
        let events = batch
            .get("events")
            .and_then(Value::as_array)
            .ok_or_else(|| {
                GatewayError::bad_request("BOD_NODE_SIGNATURE_INVALID", "批次缺 events")
            })?;
        events
            .iter()
            .map(event_digest)
            .collect::<Result<Vec<_>>>()?
    };
    let mut object = serde_json::Map::new();
    for key in [
        "node_id",
        "run_id",
        "attempt",
        "generation",
        "key_id",
        "from_sequence",
        "to_sequence",
    ] {
        object.insert(
            key.to_string(),
            batch.get(key).cloned().ok_or_else(|| {
                GatewayError::bad_request("BOD_NODE_SIGNATURE_INVALID", format!("批次缺 {key}"))
            })?,
        );
    }
    object.insert("event_digests".to_string(), json!(digests));
    Ok(sha256_ref(&canonical_object(&Value::Object(object))?))
}

pub fn verify_batch(batch: &Value, public_key: &str) -> Result<String> {
    let actual = batch_digest(batch)?;
    let declared = batch
        .get("batch_digest")
        .and_then(Value::as_str)
        .ok_or_else(|| {
            GatewayError::bad_request("BOD_NODE_SIGNATURE_INVALID", "批次缺 batch_digest")
        })?;
    if declared != actual {
        return Err(GatewayError::bad_request(
            "BOD_NODE_SIGNATURE_INVALID",
            "batch_digest 与批次内容不符",
        ));
    }
    let raw: [u8; 32] = hex_decode(actual.trim_start_matches("sha256:"))
        .try_into()
        .map_err(|_| GatewayError::bad_request("BOD_NODE_SIGNATURE_INVALID", "批次摘要长度错误"))?;
    let mut message = b"bod-execution/v1 batch\n".to_vec();
    message.extend_from_slice(&raw);
    let signature = batch
        .get("signature")
        .and_then(Value::as_str)
        .ok_or_else(|| GatewayError::bad_request("BOD_NODE_SIGNATURE_INVALID", "批次缺签名"))?;
    verify_ed25519(public_key, signature, &message)?;
    Ok(actual)
}

pub fn request_digest(action: &Value) -> Result<String> {
    Ok(sha256_ref(&canonical_object(action)?))
}

fn hex_decode(text: &str) -> Vec<u8> {
    let bytes = text.as_bytes();
    let mut out = Vec::with_capacity(bytes.len() / 2);
    let mut index = 0;
    while index + 1 < bytes.len() {
        let high = (bytes[index] as char).to_digit(16).unwrap_or(0) as u8;
        let low = (bytes[index + 1] as char).to_digit(16).unwrap_or(0) as u8;
        out.push(high * 16 + low);
        index += 2;
    }
    out
}

// ---------------------------------------------------------------------------
// 上下文包（bod-context/v1）
// ---------------------------------------------------------------------------

pub fn context_package(
    project_id: &str,
    work_package_id: &str,
    path_hint: &str,
    instructions: &str,
) -> Result<Vec<u8>> {
    let manifest = json!({
        "format": "bod-context/v1",
        "project_id": project_id,
        "work_package_id": work_package_id,
        "instructions": instructions,
        "files": []
    });
    let mut entries: Vec<(String, u8, Vec<u8>)> = vec![
        (
            "manifest.json".to_string(),
            b'0',
            manifest.to_string().into_bytes(),
        ),
        ("payload/".to_string(), b'5', Vec::new()),
    ];
    let hint = path_hint.trim_matches('/');
    if hint.split('/').any(|part| part == ".." || part == ".") {
        return Err(GatewayError::bad_request(
            "BOD_NODE_CONTEXT_UNAVAILABLE",
            "path_hint 不得包含 . 或 .. 段",
        ));
    }
    if !hint.is_empty() {
        entries.push((format!("payload/{hint}/"), b'5', Vec::new()));
    }
    let mut out = Vec::new();
    for (name, kind, data) in entries {
        out.extend_from_slice(&tar_header(&name, data.len(), kind)?);
        out.extend_from_slice(&data);
        let pad = (512 - data.len() % 512) % 512;
        out.extend(std::iter::repeat_n(0u8, pad));
    }
    out.extend(std::iter::repeat_n(0u8, 1024));
    Ok(out)
}

fn tar_header(name: &str, size: usize, kind: u8) -> Result<[u8; 512]> {
    if name.len() > 100 {
        return Err(GatewayError::bad_request(
            "BOD_CONTEXT_UNAVAILABLE",
            "上下文路径过长",
        ));
    }
    let mut header = [0u8; 512];
    header[..name.len()].copy_from_slice(name.as_bytes());
    let mode = if kind == b'5' {
        b"0000755\0"
    } else {
        b"0000644\0"
    };
    header[100..108].copy_from_slice(mode);
    header[108..116].copy_from_slice(b"0000000\0");
    header[116..124].copy_from_slice(b"0000000\0");
    let size_text = format!("{size:011o}\0");
    header[124..136].copy_from_slice(size_text.as_bytes());
    header[136..148].copy_from_slice(b"00000000000\0");
    header[156] = kind;
    header[257..263].copy_from_slice(b"ustar\0");
    header[263..265].copy_from_slice(b"00");
    // 规范：计算校验和时校验和字段本身按 8 个空格参与。
    header[148..156].fill(b' ');
    let checksum: u32 = header.iter().map(|byte| u32::from(*byte)).sum();
    let text = format!("{checksum:06o}\0 ");
    header[148..156].copy_from_slice(text.as_bytes());
    Ok(header)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn verifies_signing_vector_events_and_batch() {
        let vector: Value = serde_json::from_str(include_str!(
            "../../../docs/contracts/bod-execution-v1/vectors/signing-vector.json"
        ))
        .unwrap();
        let public = vector["public_key"].as_str().unwrap();
        let mut digests = Vec::new();
        for key in ["event_1", "event_2"] {
            let mut event = vector[key]["event_without_signature"].clone();
            event["signature"] = vector[key]["signature"].clone();
            let digest = verify_event_signature(&event, public).expect("事件签名应通过");
            assert_eq!(digest, vector[key]["event_digest"].as_str().unwrap());
            assert_eq!(
                hex(&canonical_object(&vector[key]["event_without_signature"]).unwrap()),
                hex(&serde_json::from_str::<Value>(
                    vector[key]["canonical_event_json"].as_str().unwrap()
                )
                .map(|value| canonical_object(&value).unwrap())
                .unwrap())
            );
            digests.push(digest);
        }
        let mut batch = vector["batch"]["batch_object"].clone();
        batch["signature"] = vector["batch"]["signature"].clone();
        batch["batch_digest"] = vector["batch"]["batch_digest"].clone();
        assert_eq!(
            verify_batch(&batch, public).expect("批次签名应通过"),
            vector["batch"]["batch_digest"].as_str().unwrap()
        );
    }

    #[test]
    fn context_package_is_an_extractable_bod_context_tar() {
        let bytes = context_package("proj-1", "wp-1", "svc/api", "do it").unwrap();
        assert!(bytes.len() > 2048);
        assert_eq!(bytes[257..263], *b"ustar\0");
        assert!(bytes.windows(13).any(|window| window == b"manifest.json"));
        assert!(bytes.windows(12).any(|window| window == b"payload/svc/"));
    }
}
