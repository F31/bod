//! 契约产物一致性守卫（`[contract]`）。
//!
//! bod-execution/v1 的权威验收依据是 `docs/contracts/bod-execution-v1/` 下的
//! schema + fixtures + vectors，散文（架构 §4.13）只是设计说明。本检查防四类漂移：
//! 1. 契约产物缺失或不可解析（「文档说支持、实现没有入口」）；
//! 2. fixture 与 schema 脱节（schema 改了、fixtures 没跟上）；
//! 3. 签名、摘要与向量不可验证（实现了验签却与发布向量不一致）；
//! 4. 错误码与事件 kind 在 schema 与 compatibility.md 之间不一致。

use base64::Engine as _;
use bod_app::canonical_json::canonicalize;
use ed25519_dalek::{Signature, Verifier, VerifyingKey};
use serde_json::{Value, json};
use sha2::{Digest as _, Sha256};
use std::fs;
use std::path::Path;

const CONTRACT_DIR: &str = "docs/contracts/bod-execution-v1";

const SCHEMAS: &[&str] = &[
    "schema/control-plane.schema.json",
    "schema/event.schema.json",
    "schema/artifact-manifest.schema.json",
];

const DOCS: &[&str] = &["README.md", "compatibility.md", "examples/flow.md"];

/// 控制面消息集：每个消息名必须出现在 control-plane schema 的 `$defs` 里。
const MESSAGES: &[&str] = &[
    "PairingRequest",
    "PairingStatus",
    "Register",
    "Registered",
    "Claim",
    "ClaimEmpty",
    "Assignment",
    "LeaseRenew",
    "LeaseRenewed",
    "Cancel",
    "Revoke",
    "IntentDecision",
    "EventBatch",
    "BatchAck",
    "ArtifactTicketRequest",
    "ArtifactTicket",
    "Result",
    "KeyRotate",
    "KeyRotated",
    "AssignmentAvailable",
    "DownlinkPoll",
    "Error",
];

/// fixture 文件 → 期望的标记字段与取值。
const FIXTURE_MARKERS: &[(&str, &str, &str)] = &[
    ("register.json", "message", "Register"),
    ("registered.json", "message", "Registered"),
    ("assignment.json", "message", "Assignment"),
    ("claim.json", "message", "Claim"),
    ("claim-empty.json", "message", "ClaimEmpty"),
    ("lease-renew.json", "message", "LeaseRenew"),
    ("lease-renewed.json", "message", "LeaseRenewed"),
    ("cancel.json", "message", "Cancel"),
    ("revoke.json", "message", "Revoke"),
    ("intent-decision.json", "message", "IntentDecision"),
    ("event-batch.json", "message", "EventBatch"),
    ("batch-ack.json", "message", "BatchAck"),
    (
        "artifact-ticket-request.json",
        "message",
        "ArtifactTicketRequest",
    ),
    ("artifact-ticket.json", "message", "ArtifactTicket"),
    ("result.json", "message", "Result"),
    ("pairing-request.json", "message", "PairingRequest"),
    ("pairing-status.json", "message", "PairingStatus"),
    ("key-rotate.json", "message", "KeyRotate"),
    ("key-rotated.json", "message", "KeyRotated"),
    (
        "assignment-available.json",
        "message",
        "AssignmentAvailable",
    ),
    ("downlink-poll.json", "message", "DownlinkPoll"),
    ("error.json", "message", "Error"),
    ("event.json", "schema", "bod-execution/event/v1"),
    (
        "artifact-manifest.json",
        "_type",
        "https://in-toto.io/Statement/v1",
    ),
];

pub fn check(root: &Path) -> bool {
    let mut problems: Vec<String> = Vec::new();
    let dir = root.join(CONTRACT_DIR);
    if !dir.is_dir() {
        println!("[contract] FAIL 缺少契约产物目录 {CONTRACT_DIR}");
        return false;
    }

    for doc in DOCS {
        if !dir.join(doc).is_file() {
            problems.push(format!("缺少 {doc}"));
        }
    }

    let mut parsed: Vec<(&str, Value)> = Vec::new();
    for schema in SCHEMAS {
        let path = dir.join(schema);
        match fs::read_to_string(&path) {
            Err(_) => problems.push(format!("缺少 {schema}")),
            Ok(text) => match serde_json::from_str::<Value>(&text) {
                Err(err) => problems.push(format!("{schema} 不是合法 JSON：{err}")),
                Ok(value) => {
                    let id_ok = value
                        .get("$id")
                        .and_then(|v| v.as_str())
                        .is_some_and(|id| id.contains("bod-execution-v1"));
                    if !id_ok {
                        problems.push(format!("{schema} 的 $id 未指向 bod-execution-v1"));
                    }
                    parsed.push((schema, value));
                }
            },
        }
    }

    let control = parsed
        .iter()
        .find(|(name, _)| name.contains("control-plane"))
        .map(|(_, v)| v.clone());
    let event = parsed
        .iter()
        .find(|(name, _)| name.contains("event.schema"))
        .map(|(_, v)| v.clone());
    let manifest = parsed
        .iter()
        .find(|(name, _)| name.contains("artifact-manifest"))
        .map(|(_, v)| v.clone());

    if let Some(control) = control.as_ref() {
        let defs = control.get("$defs").cloned().unwrap_or_default();
        for message in MESSAGES {
            if defs.get(message).is_none() {
                problems.push(format!("control-plane schema 缺 $defs.{message}"));
            }
        }
    }

    // 修订号与 r2 并发字段：文档、schema 与正例必须同版。
    let compatibility = fs::read_to_string(dir.join("compatibility.md")).unwrap_or_default();
    if let Some(revision) = compatibility.split("本版为").nth(1).and_then(|tail| {
        let digits: String = tail
            .trim_start()
            .chars()
            .take_while(|ch| ch.is_ascii_digit())
            .collect();
        digits.parse::<u64>().ok()
    }) {
        for message in ["Register", "Registered"] {
            let has_field = control
                .as_ref()
                .and_then(|control| {
                    control.pointer(&format!("/$defs/{message}/properties/max_concurrent_runs"))
                })
                .is_some();
            if !has_field {
                problems.push(format!(
                    "control-plane schema 的 {message} 缺 max_concurrent_runs"
                ));
            }
        }
        for file in ["register.json", "registered.json", "pairing-request.json"] {
            let path = dir.join("fixtures").join(file);
            if let Ok(text) = fs::read_to_string(path)
                && let Ok(value) = serde_json::from_str::<Value>(&text)
                && let Some(actual) = value.get("contract_revision").and_then(Value::as_u64)
                && actual != revision
            {
                problems.push(format!(
                    "fixtures/{file} 的 contract_revision={actual} 与 compatibility.md 的 {revision} 不一致"
                ));
            }
        }
    } else {
        problems.push("compatibility.md 缺「本版为 N」修订号".to_string());
    }

    // 枚举跨文件一致：schema 的错误码与事件 kind 必须出现在 compatibility.md。
    if let Some(codes) = control
        .as_ref()
        .and_then(|control| control.pointer("/$defs/error/properties/code/enum"))
        .and_then(|v| v.as_array())
    {
        for code in codes.iter().filter_map(|v| v.as_str()) {
            if !compatibility.contains(code) {
                problems.push(format!("compatibility.md 未收录错误码 {code}"));
            }
        }
    }
    if let Some(kinds) = event
        .as_ref()
        .and_then(|event| event.pointer("/properties/kind/enum"))
        .and_then(|v| v.as_array())
    {
        for kind in kinds.iter().filter_map(|v| v.as_str()) {
            if !compatibility.contains(kind) {
                problems.push(format!("compatibility.md 未收录事件 kind {kind}"));
            }
        }
    }

    // fixture 标记、schema 校验、负例期望与签名。
    let vector = fs::read_to_string(dir.join("vectors/signing-vector.json"))
        .ok()
        .and_then(|t| serde_json::from_str::<Value>(&t).ok());
    let public_key = vector
        .as_ref()
        .and_then(|v| v.get("public_key"))
        .and_then(|v| v.as_str())
        .and_then(parse_public_key);

    for (file, field, expected) in FIXTURE_MARKERS {
        let path = dir.join("fixtures").join(file);
        match fs::read_to_string(&path) {
            Err(_) => problems.push(format!("缺少 fixtures/{file}")),
            Ok(text) => match serde_json::from_str::<Value>(&text) {
                Err(err) => problems.push(format!("fixtures/{file} 不是合法 JSON：{err}")),
                Ok(value) => {
                    let marker_ok = value
                        .get(*field)
                        .and_then(|v| v.as_str())
                        .is_some_and(|actual| actual == *expected);
                    if !marker_ok {
                        problems.push(format!("fixtures/{file} 的 {field} 应为 {expected}"));
                    }
                    if let Some(control) = control.as_ref() {
                        validate_and_verify(
                            file,
                            &value,
                            control,
                            event.as_ref(),
                            manifest.as_ref(),
                            public_key,
                            false,
                            &mut problems,
                        );
                    }
                }
            },
        }
    }

    if let Ok(entries) = fs::read_dir(dir.join("fixtures/negative")) {
        for entry in entries.flatten() {
            let path = entry.path();
            let Some(file) = path.file_name().and_then(|s| s.to_str()) else {
                continue;
            };
            let Ok(text) = fs::read_to_string(&path) else {
                problems.push(format!("读不到 fixtures/negative/{file}"));
                continue;
            };
            let Ok(case) = serde_json::from_str::<Value>(&text) else {
                problems.push(format!("fixtures/negative/{file} 不是合法 JSON"));
                continue;
            };
            let Some(message) = case.get("message") else {
                problems.push(format!("fixtures/negative/{file} 缺 message"));
                continue;
            };
            let expect_schema_valid = case
                .pointer("/expect/schema_valid")
                .and_then(|v| v.as_bool())
                .unwrap_or(false);
            if let Some(expected_error) = case.pointer("/expect/error").and_then(|v| v.as_str()) {
                let known = control.as_ref().is_none_or(|control| {
                    control
                        .pointer("/$defs/error/properties/code/enum")
                        .and_then(|v| v.as_array())
                        .is_some_and(|codes| {
                            codes.iter().any(|c| c.as_str() == Some(expected_error))
                        })
                });
                if !known {
                    problems.push(format!(
                        "fixtures/negative/{file} 的 expect.error {expected_error} 不在错误码枚举中"
                    ));
                }
            }
            if let Some(control) = control.as_ref() {
                validate_and_verify(
                    file,
                    message,
                    control,
                    event.as_ref(),
                    manifest.as_ref(),
                    public_key,
                    true,
                    &mut problems,
                );
            }
            let actual_valid = if let Some(control) = control.as_ref() {
                schema_errors(message, control, event.as_ref(), manifest.as_ref()).is_empty()
            } else {
                true
            };
            if actual_valid != expect_schema_valid {
                problems.push(format!(
                    "fixtures/negative/{file} 的 schema_valid 期望 {expect_schema_valid}，实际 {actual_valid}"
                ));
            }
        }
    } else {
        problems.push("缺少 fixtures/negative 目录".to_string());
    }

    verify_vectors(&dir, public_key, &mut problems);

    if problems.is_empty() {
        println!(
            "[contract] PASS bod-execution/v1 契约产物齐备（{} schema / {} fixtures / 正负例与向量校验）",
            SCHEMAS.len(),
            FIXTURE_MARKERS.len()
        );
        true
    } else {
        for problem in &problems {
            println!("[contract] FAIL {problem}");
        }
        false
    }
}

#[allow(clippy::too_many_arguments)]
fn validate_and_verify(
    file: &str,
    value: &Value,
    control: &Value,
    event: Option<&Value>,
    manifest: Option<&Value>,
    public_key: Option<VerifyingKey>,
    negative: bool,
    problems: &mut Vec<String>,
) {
    let errors = schema_errors(value, control, event, manifest);
    if negative {
        // 负例的结构是否合法由 check() 与 expect.schema_valid 比对，这里只验签。
    } else if !errors.is_empty() {
        problems.push(format!("fixtures/{file} 不符合 schema：{}", errors[0]));
    }

    let message = value.get("message").and_then(|v| v.as_str());
    if message == Some("EventBatch") {
        let (batch_ok, events_ok) = match public_key {
            Some(key) => verify_batch(value, &key),
            None => (false, false),
        };
        let wants_invalid = negative && {
            // 负例文件里 expect 不随 message 传入；由调用方在 check() 比对了 schema；
            // 这里从 message 外部无法读取 expect，因此按文件签名是否应有效的约定判断。
            file == "signature-invalid.json"
        };
        if wants_invalid {
            if batch_ok {
                problems.push(format!(
                    "fixtures/negative/{file} 的批次签名本应无效却验签通过"
                ));
            }
        } else {
            if !batch_ok {
                problems.push(format!("fixtures/{file} 的批次签名验签失败"));
            }
            if !events_ok {
                problems.push(format!("fixtures/{file} 含验签失败的事件"));
            }
        }
    } else if value.get("schema").and_then(|v| v.as_str()) == Some("bod-execution/event/v1") {
        if let Some(key) = public_key {
            if !verify_event(value, &key) {
                problems.push(format!("fixtures/{file} 的事件签名验签失败"));
            }
        } else {
            problems.push("缺少可用公钥，无法验证事件签名".to_string());
        }
    } else if message == Some("KeyRotate") {
        match public_key {
            Some(key) => {
                if !verify_key_rotate(value, &key) {
                    problems.push(format!("fixtures/{file} 的 KeyRotate 证明验签失败"));
                }
            }
            None => problems.push("缺少可用公钥，无法验证 KeyRotate".to_string()),
        }
    }
}

fn schema_errors(
    value: &Value,
    control: &Value,
    event: Option<&Value>,
    manifest: Option<&Value>,
) -> Vec<String> {
    let is_event = value.get("schema").and_then(|v| v.as_str()) == Some("bod-execution/event/v1");
    let is_manifest = value
        .get("_type")
        .and_then(|v| v.as_str())
        .is_some_and(|t| t.starts_with("https://in-toto.io"));

    let (schema, instance) = if is_event {
        match event {
            Some(schema) => (schema.clone(), value.clone()),
            None => return vec!["缺少 event schema".to_string()],
        }
    } else if is_manifest {
        match manifest {
            Some(schema) => (schema.clone(), value.clone()),
            None => return vec!["缺少 artifact-manifest schema".to_string()],
        }
    } else {
        let mut inlined = control.clone();
        drop_event_ref(&mut inlined);
        (inlined, value.clone())
    };

    let mut errors: Vec<String> = match jsonschema::validator_for(&schema) {
        Ok(validator) => validator
            .iter_errors(&instance)
            .map(|e| e.to_string())
            .collect(),
        Err(err) => return vec![format!("schema 无法编译：{err}")],
    };

    // 批次外层由控制面 schema 校验；事件本身按 event schema 单独校验，避免内联时
    // `#/$defs/action` 等相对引用被解析到控制面根。
    let batch_event_schema =
        if instance.get("message").and_then(|v| v.as_str()) == Some("EventBatch") {
            event
        } else {
            None
        };
    if let Some(event_schema) = batch_event_schema {
        match jsonschema::validator_for(event_schema) {
            Ok(validator) => {
                if let Some(events) = instance.get("events").and_then(|v| v.as_array()) {
                    for (index, event_value) in events.iter().enumerate() {
                        for err in validator.iter_errors(event_value) {
                            errors.push(format!("events[{index}] 不符合 event schema：{err}"));
                        }
                    }
                }
            }
            Err(err) => errors.push(format!("event schema 无法编译：{err}")),
        }
    }

    errors
}

fn drop_event_ref(value: &mut Value) {
    if let Value::Object(map) = value {
        if map.get("$ref").and_then(|v| v.as_str()) == Some("event.schema.json") {
            *value = json!({});
            return;
        }
        for child in map.values_mut() {
            drop_event_ref(child);
        }
    } else if let Value::Array(items) = value {
        for child in items.iter_mut() {
            drop_event_ref(child);
        }
    }
}

fn verify_vectors(dir: &Path, public_key: Option<VerifyingKey>, problems: &mut Vec<String>) {
    let Some(key) = public_key else {
        problems.push("vectors/signing-vector.json 缺少可用公钥".to_string());
        return;
    };
    let Ok(text) = fs::read_to_string(dir.join("vectors/signing-vector.json")) else {
        problems.push("缺少 vectors/signing-vector.json".to_string());
        return;
    };
    let Ok(vector) = serde_json::from_str::<Value>(&text) else {
        problems.push("vectors/signing-vector.json 不是合法 JSON".to_string());
        return;
    };
    for (name, digest_field, domain) in [
        ("event_1", "event_digest", "bod-execution/v1 event\n"),
        ("event_2", "event_digest", "bod-execution/v1 event\n"),
        ("batch", "batch_digest", "bod-execution/v1 batch\n"),
    ] {
        let Some(section) = vector.get(name) else {
            problems.push(format!("signing-vector.json 缺 {name}"));
            continue;
        };
        let digest = section.get(digest_field).and_then(|v| v.as_str());
        let signature = section.get("signature").and_then(|v| v.as_str());
        match (digest, signature) {
            (Some(digest), Some(signature)) => {
                if !verify_digest_signature(domain, digest, signature, &key) {
                    problems.push(format!("signing-vector.json 的 {name} 验签失败"));
                }
            }
            _ => problems.push(format!("signing-vector.json 的 {name} 缺摘要或签名")),
        }
    }

    let Ok(text) = fs::read_to_string(dir.join("vectors/request-digest-vector.json")) else {
        problems.push("缺少 vectors/request-digest-vector.json".to_string());
        return;
    };
    let Ok(vector) = serde_json::from_str::<Value>(&text) else {
        problems.push("request-digest-vector.json 不是合法 JSON".to_string());
        return;
    };
    let action = vector.get("action").cloned().unwrap_or(Value::Null);
    let expected = vector.get("request_digest").and_then(|v| v.as_str());
    match (canonical_bytes(&action), expected) {
        (Some(bytes), Some(expected)) => {
            let actual = format!("sha256:{}", sha256_hex(&bytes));
            if actual != expected {
                problems.push(format!(
                    "request-digest-vector.json 摘要不符：期望 {expected}，实际 {actual}"
                ));
            }
        }
        _ => problems.push("request-digest-vector.json 缺 action 或 request_digest".to_string()),
    }
}

fn verify_event(event: &Value, key: &VerifyingKey) -> bool {
    let mut unsigned = event.clone();
    let Some(obj) = unsigned.as_object_mut() else {
        return false;
    };
    let Some(signature) = obj
        .remove("signature")
        .and_then(|v| v.as_str().map(str::to_owned))
    else {
        return false;
    };
    let Some(bytes) = canonical_bytes(&unsigned) else {
        return false;
    };
    let digest = format!("sha256:{}", sha256_hex(&bytes));
    verify_digest_signature("bod-execution/v1 event\n", &digest, &signature, key)
}

fn verify_batch(batch: &Value, key: &VerifyingKey) -> (bool, bool) {
    let Some(events) = batch.get("events").and_then(|v| v.as_array()) else {
        return (false, false);
    };
    let mut events_ok = true;
    let mut digests = Vec::new();
    for event in events {
        events_ok &= verify_event(event, key);
        let mut unsigned = event.clone();
        if let Some(obj) = unsigned.as_object_mut() {
            obj.remove("signature");
        }
        match canonical_bytes(&unsigned) {
            Some(bytes) => digests.push(format!("sha256:{}", sha256_hex(&bytes))),
            None => events_ok = false,
        }
    }
    let Some(obj) = batch.as_object() else {
        return (false, events_ok);
    };
    let batch_object = json!({
        "node_id": obj.get("node_id").cloned().unwrap_or(Value::Null),
        "run_id": obj.get("run_id").cloned().unwrap_or(Value::Null),
        "attempt": obj.get("attempt").cloned().unwrap_or(Value::Null),
        "generation": obj.get("generation").cloned().unwrap_or(Value::Null),
        "key_id": obj.get("key_id").cloned().unwrap_or(Value::Null),
        "from_sequence": obj.get("from_sequence").cloned().unwrap_or(Value::Null),
        "to_sequence": obj.get("to_sequence").cloned().unwrap_or(Value::Null),
        "event_digests": digests,
    });
    let Some(bytes) = canonical_bytes(&batch_object) else {
        return (false, events_ok);
    };
    let digest = format!("sha256:{}", sha256_hex(&bytes));
    let ok = obj
        .get("batch_digest")
        .and_then(|v| v.as_str())
        .is_some_and(|declared| declared == digest)
        && obj
            .get("signature")
            .and_then(|v| v.as_str())
            .is_some_and(|signature| {
                verify_digest_signature("bod-execution/v1 batch\n", &digest, signature, key)
            });
    (ok, events_ok)
}

fn verify_key_rotate(value: &Value, key: &VerifyingKey) -> bool {
    let mut unsigned = value.clone();
    let Some(obj) = unsigned.as_object_mut() else {
        return false;
    };
    let Some(proof) = obj
        .remove("proof")
        .and_then(|v| v.as_str().map(str::to_owned))
    else {
        return false;
    };
    let Some(bytes) = canonical_bytes(&unsigned) else {
        return false;
    };
    let digest = format!("sha256:{}", sha256_hex(&bytes));
    verify_digest_signature("bod-execution/v1 key-rotate\n", &digest, &proof, key)
}

fn verify_digest_signature(
    domain: &str,
    digest: &str,
    signature: &str,
    key: &VerifyingKey,
) -> bool {
    let Some(digest_hex) = digest.strip_prefix("sha256:") else {
        return false;
    };
    let Some(digest_bytes) = hex_decode(digest_hex) else {
        return false;
    };
    if digest_bytes.len() != 32 {
        return false;
    }
    let Some(signature) = signature.strip_prefix("ed25519:") else {
        return false;
    };
    let Ok(signature) = base64::engine::general_purpose::STANDARD.decode(signature) else {
        return false;
    };
    let Ok(signature) = Signature::from_slice(&signature) else {
        return false;
    };
    let mut message = domain.as_bytes().to_vec();
    message.extend_from_slice(&digest_bytes);
    key.verify(&message, &signature).is_ok()
}

fn parse_public_key(text: &str) -> Option<VerifyingKey> {
    let raw = text.strip_prefix("ed25519:")?;
    let bytes = base64::engine::general_purpose::STANDARD.decode(raw).ok()?;
    let bytes: [u8; 32] = bytes.try_into().ok()?;
    VerifyingKey::from_bytes(&bytes).ok()
}

fn canonical_bytes(value: &Value) -> Option<Vec<u8>> {
    let text = serde_json::to_string(value).ok()?;
    canonicalize(&text).ok().map(String::into_bytes)
}

fn sha256_hex(bytes: &[u8]) -> String {
    let mut hasher = Sha256::new();
    hasher.update(bytes);
    hex_encode(&hasher.finalize())
}

fn hex_encode(bytes: &[u8]) -> String {
    let mut out = String::with_capacity(bytes.len() * 2);
    for byte in bytes {
        out.push_str(&format!("{byte:02x}"));
    }
    out
}

fn hex_decode(text: &str) -> Option<Vec<u8>> {
    if !text.len().is_multiple_of(2) {
        return None;
    }
    let mut out = Vec::with_capacity(text.len() / 2);
    let bytes = text.as_bytes();
    for chunk in bytes.chunks(2) {
        let hi = (chunk[0] as char).to_digit(16)?;
        let lo = (chunk[1] as char).to_digit(16)?;
        out.push((hi * 16 + lo) as u8);
    }
    Some(out)
}

#[cfg(test)]
mod tests {
    use std::path::{Path, PathBuf};

    fn repo_root() -> &'static Path {
        Path::new(env!("CARGO_MANIFEST_DIR"))
            .parent()
            .expect("workspace root")
    }

    fn copy_contract_tree() -> PathBuf {
        let target =
            std::env::temp_dir().join(format!("xtask-contract-copy-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&target);
        copy_dir(
            &repo_root().join("docs/contracts/bod-execution-v1"),
            &target.join("docs/contracts/bod-execution-v1"),
        );
        target
    }

    fn copy_dir(from: &Path, to: &Path) {
        std::fs::create_dir_all(to).expect("建目录");
        for entry in std::fs::read_dir(from).expect("读目录") {
            let entry = entry.expect("目录项");
            let path = entry.path();
            let dest = to.join(entry.file_name());
            if path.is_dir() {
                copy_dir(&path, &dest);
            } else {
                std::fs::copy(&path, &dest).expect("复制文件");
            }
        }
    }

    #[test]
    fn contract_dir_passes_in_repo_root() {
        assert!(super::check(repo_root()), "仓库根目录的契约产物应通过检查");
    }

    #[test]
    fn missing_contract_dir_fails() {
        let tmp = std::env::temp_dir().join("xtask-contract-check-empty");
        let _ = std::fs::remove_dir_all(&tmp);
        std::fs::create_dir_all(&tmp).expect("建临时目录");
        assert!(!super::check(&tmp), "空目录必须 FAIL");
        let _ = std::fs::remove_dir_all(&tmp);
    }

    #[test]
    fn tampered_signature_fails() {
        let root = copy_contract_tree();
        let path = root.join("docs/contracts/bod-execution-v1/fixtures/event-batch.json");
        let mut value: serde_json::Value =
            serde_json::from_str(&std::fs::read_to_string(&path).expect("读批次")).expect("解析");
        let signature = value
            .get("signature")
            .and_then(|v| v.as_str())
            .expect("签名");
        let mut tampered = signature.to_owned();
        tampered.pop();
        tampered.push(if signature.ends_with('A') { 'B' } else { 'A' });
        value["signature"] = serde_json::Value::String(tampered);
        std::fs::write(&path, serde_json::to_string_pretty(&value).expect("序列化")).expect("写回");
        assert!(!super::check(&root), "篡改签名后必须 FAIL");
        let _ = std::fs::remove_dir_all(&root);
    }
}
