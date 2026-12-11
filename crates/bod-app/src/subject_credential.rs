//! 主体凭据与会话令牌（ADR-0014）。
//!
//! 宿主签发长期凭据，只存摘要；客户端用凭据换取短期 HMAC 令牌，业务接口只认令牌。
//! 令牌无状态：每次请求按 `credential_id` 复核凭据是否仍有效。

use crate::authorization::{Principal, PrincipalKind};
use crate::store::{SqliteStore, StoreError};
use bod_core::artifact::{sha256, sha256_hex};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

pub const CREDENTIAL_PREFIX: &str = "bodsub_";
pub const TOKEN_PREFIX: &str = "bodst_";
/// 令牌寿命。续期靠重新换令牌，不做滑动续期。
pub const TOKEN_TTL_MS: i64 = 10 * 60 * 1000;

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct IssueCommand {
    pub principal_id: String,
    #[serde(default)]
    pub principal_kind: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub expires_at_ms: Option<i64>,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
pub struct IssuedCredential {
    pub credential_id: String,
    pub principal_id: String,
    pub principal_kind: String,
    /// 长期凭据明文。只在签发时出现一次。
    pub credential: String,
    pub created_at_ms: i64,
    pub expires_at_ms: Option<i64>,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
pub struct CredentialView {
    pub credential_id: String,
    pub principal_id: String,
    pub principal_kind: String,
    pub created_at_ms: i64,
    pub expires_at_ms: Option<i64>,
    pub revoked_at_ms: Option<i64>,
    pub revoked_reason: String,
    pub status: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct RevokeCommand {
    pub credential_id: String,
    #[serde(default)]
    pub reason: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
pub struct SessionResponse {
    pub token: String,
    pub credential_id: String,
    pub principal_id: String,
    pub expires_at_ms: i64,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
pub struct CredentialListResponse {
    pub credentials: Vec<CredentialView>,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
pub struct CredentialErrorResponse {
    pub error: String,
    pub message: String,
}

#[derive(Debug, Clone)]
pub struct CredentialError {
    pub status: u16,
    pub code: &'static str,
    pub message: String,
}

impl CredentialError {
    fn invalid(message: String) -> Self {
        Self {
            status: 422,
            code: "CREDENTIAL_INVALID_INPUT",
            message,
        }
    }

    fn not_found() -> Self {
        Self {
            status: 404,
            code: "CREDENTIAL_NOT_FOUND",
            message: "凭据不存在".to_string(),
        }
    }

    fn write(err: &StoreError) -> Self {
        Self {
            status: 409,
            code: "CREDENTIAL_WRITE_REJECTED",
            message: err.to_string(),
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CredentialRow {
    pub company_id: String,
    pub credential_id: String,
    pub principal_id: String,
    pub principal_kind: String,
    pub secret_digest: String,
    pub created_at_ms: i64,
    pub expires_at_ms: Option<i64>,
    pub revoked_at_ms: Option<i64>,
    pub revoked_reason: String,
    pub issued_by: String,
}

impl CredentialRow {
    pub fn is_active(&self, now_ms: i64) -> bool {
        self.revoked_at_ms.is_none() && self.expires_at_ms.map(|end| end > now_ms).unwrap_or(true)
    }

    /// 主体种类是库里的表外取值时报 `None`，不默认成 `User`。
    pub fn principal(&self) -> Option<Principal> {
        Some(Principal {
            id: bod_core::DomainId::new(self.principal_id.clone()),
            kind: parse_kind(&self.principal_kind)?,
            claimed_roles: Vec::new(),
        })
    }

    pub fn view(&self, now_ms: i64) -> CredentialView {
        let status = if self.revoked_at_ms.is_some() {
            "revoked"
        } else if self.expires_at_ms.map(|end| end <= now_ms).unwrap_or(false) {
            "expired"
        } else {
            "active"
        };
        CredentialView {
            credential_id: self.credential_id.clone(),
            principal_id: self.principal_id.clone(),
            principal_kind: self.principal_kind.clone(),
            created_at_ms: self.created_at_ms,
            expires_at_ms: self.expires_at_ms,
            revoked_at_ms: self.revoked_at_ms,
            revoked_reason: self.revoked_reason.clone(),
            status: status.to_string(),
        }
    }
}

/// 令牌载荷。字段名短是为了让令牌小一些；`inst` 绑宿主实例。
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TokenClaims {
    pub cid: String,
    pub pid: String,
    pub co: String,
    pub inst: String,
    pub iat: i64,
    pub exp: i64,
}

pub fn parse_kind(raw: &str) -> Option<PrincipalKind> {
    match raw.trim().to_ascii_lowercase().as_str() {
        "" | "user" => Some(PrincipalKind::User),
        "agent" => Some(PrincipalKind::Agent),
        _ => None,
    }
}

pub fn kind_str(kind: PrincipalKind) -> &'static str {
    match kind {
        PrincipalKind::User => "user",
        PrincipalKind::Agent => "agent",
    }
}

pub fn issue(
    store: &mut SqliteStore,
    command: &IssueCommand,
    company_id: &str,
    issuer: &str,
    now_ms: i64,
) -> Result<IssuedCredential, CredentialError> {
    if command.principal_id.trim().is_empty() {
        return Err(CredentialError::invalid(
            "principal_id 不能为空".to_string(),
        ));
    }
    let kind = parse_kind(&command.principal_kind).ok_or_else(|| {
        CredentialError::invalid(format!(
            "principal_kind 只接受 user / agent，收到 {}",
            command.principal_kind
        ))
    })?;
    if let Some(expires) = command.expires_at_ms
        && expires <= now_ms
    {
        return Err(CredentialError::invalid(
            "expires_at_ms 必须晚于签发时间".to_string(),
        ));
    }
    let secret = random_hex("subject-secret");
    let credential_id = format!("cred-{}", &random_hex("subject-id")[..16]);
    let row = CredentialRow {
        company_id: company_id.to_string(),
        credential_id: credential_id.clone(),
        principal_id: command.principal_id.trim().to_string(),
        principal_kind: kind_str(kind).to_string(),
        secret_digest: sha256_hex(secret.as_bytes()),
        created_at_ms: now_ms,
        expires_at_ms: command.expires_at_ms,
        revoked_at_ms: None,
        revoked_reason: String::new(),
        issued_by: issuer.to_string(),
    };
    let uow = store
        .transaction()
        .map_err(|err| CredentialError::write(&err))?;
    uow.insert_subject_credential(&row)
        .map_err(|err| CredentialError::write(&err))?;
    uow.commit().map_err(|err| CredentialError::write(&err))?;
    Ok(IssuedCredential {
        credential_id,
        principal_id: row.principal_id,
        principal_kind: row.principal_kind,
        credential: format!("{CREDENTIAL_PREFIX}{}.{}", row.credential_id, secret),
        created_at_ms: row.created_at_ms,
        expires_at_ms: row.expires_at_ms,
    })
}

pub fn revoke(
    store: &mut SqliteStore,
    command: &RevokeCommand,
    company_id: &str,
    now_ms: i64,
) -> Result<CredentialView, CredentialError> {
    let row = store
        .subject_credential(company_id, &command.credential_id)
        .map_err(|err| CredentialError::write(&err))?
        .ok_or_else(CredentialError::not_found)?;
    if row.revoked_at_ms.is_some() {
        return Ok(row.view(now_ms));
    }
    let uow = store
        .transaction()
        .map_err(|err| CredentialError::write(&err))?;
    uow.revoke_subject_credential(
        company_id,
        &command.credential_id,
        command.reason.trim(),
        now_ms,
    )
    .map_err(|err| CredentialError::write(&err))?;
    uow.commit().map_err(|err| CredentialError::write(&err))?;
    let row = store
        .subject_credential(company_id, &command.credential_id)
        .map_err(|err| CredentialError::write(&err))?
        .ok_or_else(CredentialError::not_found)?;
    Ok(row.view(now_ms))
}

pub fn authenticate(
    store: &SqliteStore,
    company_id: &str,
    presented: &str,
    now_ms: i64,
) -> Result<Option<CredentialRow>, StoreError> {
    let Some((credential_id, secret)) = parse_credential(presented) else {
        return Ok(None);
    };
    let Some(row) = store.subject_credential(company_id, credential_id)? else {
        return Ok(None);
    };
    if !row.is_active(now_ms) {
        return Ok(None);
    }
    let expected = sha256_hex(secret.as_bytes());
    if !constant_time_eq(row.secret_digest.as_bytes(), expected.as_bytes()) {
        return Ok(None);
    }
    Ok(Some(row))
}

pub fn parse_credential(raw: &str) -> Option<(&str, &str)> {
    let rest = raw.strip_prefix(CREDENTIAL_PREFIX)?;
    let (credential_id, secret) = rest.split_once('.')?;
    if credential_id.is_empty() || secret.is_empty() {
        return None;
    }
    Some((credential_id, secret))
}

pub fn mint_token(
    signing_key: &str,
    instance_id: &str,
    company_id: &str,
    principal_id: &str,
    credential_id: &str,
    now_ms: i64,
) -> (String, i64) {
    let expires_at_ms = now_ms + TOKEN_TTL_MS;
    let claims = TokenClaims {
        cid: credential_id.to_string(),
        pid: principal_id.to_string(),
        co: company_id.to_string(),
        inst: instance_id.to_string(),
        iat: now_ms,
        exp: expires_at_ms,
    };
    let json = serde_json::to_string(&claims).unwrap_or_default();
    let payload = to_hex(json.as_bytes());
    let mac = hmac_sha256(signing_key.as_bytes(), payload.as_bytes());
    (
        format!("{TOKEN_PREFIX}{payload}.{}", to_hex(&mac)),
        expires_at_ms,
    )
}

pub fn verify_token(
    token: &str,
    signing_key: &str,
    instance_id: &str,
    now_ms: i64,
) -> Option<TokenClaims> {
    let rest = token.strip_prefix(TOKEN_PREFIX)?;
    let (payload, mac_hex) = rest.split_once('.')?;
    let mac = from_hex(mac_hex)?;
    let expected = hmac_sha256(signing_key.as_bytes(), payload.as_bytes());
    if !constant_time_eq(&mac, &expected) {
        return None;
    }
    let bytes = from_hex(payload)?;
    let claims: TokenClaims = serde_json::from_slice(&bytes).ok()?;
    if claims.inst != instance_id || claims.exp <= now_ms {
        return None;
    }
    // 轻微时钟回拨可接受；签发时间在未来太远则判伪。
    if claims.iat > now_ms + 60_000 {
        return None;
    }
    if claims.cid.is_empty() || claims.pid.is_empty() || claims.co.is_empty() {
        return None;
    }
    Some(claims)
}

fn hmac_sha256(key: &[u8], message: &[u8]) -> [u8; 32] {
    const BLOCK: usize = 64;
    let mut normalized = [0u8; BLOCK];
    if key.len() > BLOCK {
        normalized[..32].copy_from_slice(&sha256(key));
    } else {
        normalized[..key.len()].copy_from_slice(key);
    }
    let mut inner = Vec::with_capacity(BLOCK + message.len());
    inner.extend(normalized.iter().map(|byte| byte ^ 0x36));
    inner.extend_from_slice(message);
    let inner_digest = sha256(&inner);
    let mut outer = Vec::with_capacity(BLOCK + 32);
    outer.extend(normalized.iter().map(|byte| byte ^ 0x5c));
    outer.extend_from_slice(&inner_digest);
    sha256(&outer)
}

fn constant_time_eq(left: &[u8], right: &[u8]) -> bool {
    if left.len() != right.len() {
        return false;
    }
    let mut diff = 0u8;
    for (a, b) in left.iter().zip(right.iter()) {
        diff |= a ^ b;
    }
    diff == 0
}

fn to_hex(bytes: &[u8]) -> String {
    let mut out = String::with_capacity(bytes.len() * 2);
    for byte in bytes {
        out.push_str(&format!("{byte:02x}"));
    }
    out
}

fn from_hex(text: &str) -> Option<Vec<u8>> {
    if !text.len().is_multiple_of(2) {
        return None;
    }
    let mut out = Vec::with_capacity(text.len() / 2);
    let bytes = text.as_bytes();
    for pair in bytes.chunks(2) {
        let high = hex_digit(pair[0])?;
        let low = hex_digit(pair[1])?;
        out.push((high << 4) | low);
    }
    Some(out)
}

fn hex_digit(byte: u8) -> Option<u8> {
    match byte {
        b'0'..=b'9' => Some(byte - b'0'),
        b'a'..=b'f' => Some(byte - b'a' + 10),
        b'A'..=b'F' => Some(byte - b'A' + 10),
        _ => None,
    }
}

fn random_hex(label: &str) -> String {
    use std::collections::hash_map::RandomState;
    use std::hash::{BuildHasher, Hasher};

    let mut material = Vec::new();
    for round in 0..2u8 {
        let mut hasher = RandomState::new().build_hasher();
        hasher.write(label.as_bytes());
        hasher.write_u32(std::process::id());
        hasher.write_u8(round);
        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|value| value.as_nanos())
            .unwrap_or(0);
        hasher.write_u128(nanos);
        material.extend_from_slice(&hasher.finish().to_le_bytes());
    }
    sha256_hex(&material)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hmac_matches_rfc4231_vector_one() {
        let mac = hmac_sha256(b"key", b"The quick brown fox jumps over the lazy dog");
        assert_eq!(
            to_hex(&mac),
            "f7bc83f430538424b13298e6aa6fb143ef4d59a14946175997479dbc2d1a3cd8"
        );
    }

    #[test]
    fn token_round_trips_and_rejects_tampering() {
        let (token, exp) = mint_token(
            "secret-key",
            "inst-1",
            "company-1",
            "user-a",
            "cred-1",
            1000,
        );
        let claims = verify_token(&token, "secret-key", "inst-1", 1001).expect("应通过");
        assert_eq!(claims.pid, "user-a");
        assert_eq!(claims.exp, exp);
        assert!(verify_token(&token, "other-key", "inst-1", 1001).is_none());
        assert!(verify_token(&token, "secret-key", "inst-2", 1001).is_none());
        assert!(verify_token(&token, "secret-key", "inst-1", exp + 1).is_none());
        let mut bytes = token.into_bytes();
        let last = bytes.len() - 1;
        bytes[last] = if bytes[last] == b'0' { b'1' } else { b'0' };
        let tampered = String::from_utf8(bytes).unwrap();
        assert!(verify_token(&tampered, "secret-key", "inst-1", 1001).is_none());
    }

    #[test]
    fn credential_parser_requires_prefix_and_secret() {
        assert_eq!(
            parse_credential("bodsub_cred-1.abc"),
            Some(("cred-1", "abc"))
        );
        assert_eq!(parse_credential("bodsub_.abc"), None);
        assert_eq!(parse_credential("bodsub_cred-1."), None);
        assert_eq!(parse_credential("cred-1.abc"), None);
    }
}
