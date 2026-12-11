//! `bod-execution/v1` 节点接入点的 SQLite 实现（P6 2.10—2.16）。
//!
//! 所有读写都在宿主单写连接的事务内完成。令牌只以 SHA-256 保存；
//! 设备令牌在 `NodePairing` 批准后短暂保留一次明文供节点轮询取走，取走后置空。

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};

use rusqlite::{OptionalExtension, params};
use serde_json::{Value, json};

use super::SqliteStore;
use crate::node_gateway::{
    self as wire, CONTRACT_REVISION, DeviceAuth, GatewayError, HOST_CAPABILITIES,
    MIN_SUPPORTED_NODE_REVISION, PROTOCOL, Result as WireResult, RunAuth,
};

#[derive(Debug, Clone)]
struct AssignmentRow {
    assignment_id: String,
    idempotency_key: String,
    run_id: String,
    project_id: String,
    work_package_id: String,
    work_package_revision: i64,
    adapter_id: String,
    isolation_required: String,
    workspace_json: String,
    scope_json: String,
    trigger: String,
    session_strategy: String,
    decision_timeout_ms: i64,
    context_digest: String,
    context_size: i64,
    node_id: Option<String>,
    attempt: u32,
    generation: u32,
    lease_id: Option<String>,
    lease_expires_at_ms: Option<i64>,
    accepted_through: u64,
}

impl AssignmentRow {
    fn lease_id(&self) -> WireResult<&str> {
        self.lease_id
            .as_deref()
            .ok_or_else(|| GatewayError::conflict("BOD_NODE_NOT_PAIRED", "任务尚未分配"))
    }

    fn expires(&self) -> WireResult<i64> {
        self.lease_expires_at_ms
            .ok_or_else(|| GatewayError::conflict("BOD_NODE_LEASE_EXPIRED", "任务没有有效租约"))
    }

    fn json(&self, run_token: &str, expires_at: &str) -> Value {
        json!({
            "message": "Assignment",
            "assignment_id": self.assignment_id,
            "idempotency_key": self.idempotency_key,
            "run_id": self.run_id,
            "project_id": self.project_id,
            "work_package_id": self.work_package_id,
            "work_package_revision": self.work_package_revision,
            "attempt": self.attempt,
            "generation": self.generation,
            "lease": {"lease_id": self.lease_id, "expires_at": expires_at},
            "run_token": run_token,
            "run_token_expires_at": expires_at,
            "workspace": serde_json::from_str::<Value>(&self.workspace_json).unwrap_or_else(|_| json!({})),
            "context": {
                "package_ref": format!("bod-context://{}/{}/rev-{}", self.project_id, self.work_package_id, self.work_package_revision),
                "digest": self.context_digest,
                "size": self.context_size,
                "format": "bod-context/v1"
            },
            "scope": serde_json::from_str::<Value>(&self.scope_json).unwrap_or_else(|_| json!({})),
            "adapter_id": self.adapter_id,
            "isolation_required": self.isolation_required,
            "trigger": self.trigger,
            "session_strategy": self.session_strategy,
            "decision_timeout_ms": self.decision_timeout_ms
        })
    }
}

pub struct StoreNodeGateway {
    port: std::sync::Arc<crate::store::read_port::StoreTrackingRead>,
    cas_root: Option<PathBuf>,
}

impl StoreNodeGateway {
    pub fn new(
        port: std::sync::Arc<crate::store::read_port::StoreTrackingRead>,
        cas_root: Option<PathBuf>,
    ) -> Self {
        Self { port, cas_root }
    }

    fn write<T>(&self, f: impl FnOnce(&mut SqliteStore) -> WireResult<T>) -> WireResult<T> {
        self.port.with_store_mut_typed(
            |store| {
                store
                    .conn
                    .execute_batch("BEGIN IMMEDIATE")
                    .map_err(|err| GatewayError::unavailable(format!("节点写入事务失败：{err}")))?;
                match f(store) {
                    Ok(value) => {
                        store
                            .conn
                            .execute_batch("COMMIT")
                            .map_err(|err| GatewayError::unavailable(format!("提交失败：{err}")))?;
                        Ok(value)
                    }
                    Err(err) => {
                        let _ = store.conn.execute_batch("ROLLBACK");
                        Err(err)
                    }
                }
            },
            || GatewayError::unavailable("节点写连接互斥量中毒"),
        )
    }

    fn read<T>(&self, f: impl FnOnce(&SqliteStore) -> WireResult<T>) -> WireResult<T> {
        self.port.with_store_mut_typed(
            |store| f(store),
            || GatewayError::unavailable("节点读连接互斥量中毒"),
        )
    }
}

fn map_store<E: std::fmt::Display>(err: E) -> GatewayError {
    GatewayError::unavailable(format!("节点库操作失败：{err}"))
}

impl StoreNodeGateway {
    fn device_from_hash(
        &self,
        store: &SqliteStore,
        hash: &str,
        now_ms: i64,
    ) -> WireResult<DeviceAuth> {
        let row = store
            .conn
            .query_row(
                "SELECT n.node_id, n.company_id, n.key_id, n.public_key, n.status,
                        n.contract_revision, n.max_concurrent_runs, n.parallel_project_scope
                 FROM node_tokens t JOIN nodes n ON n.node_id = t.node_id
                 WHERE t.token_hash = ?1 AND t.kind = 'device'
                   AND t.revoked_at_ms IS NULL",
                params![hash],
                |row| {
                    Ok((
                        row.get::<_, String>(0)?,
                        row.get::<_, String>(1)?,
                        row.get::<_, String>(2)?,
                        row.get::<_, String>(3)?,
                        row.get::<_, String>(4)?,
                        row.get::<_, i64>(5)?,
                        row.get::<_, i64>(6)?,
                        row.get::<_, String>(7)?,
                    ))
                },
            )
            .optional()
            .map_err(map_store)?;
        let Some((
            node_id,
            company_id,
            key_id,
            public_key,
            status,
            contract_revision,
            max_concurrent_runs,
            parallel_project_scope,
        )) = row
        else {
            return Err(GatewayError::unauthorized(
                "BOD_NODE_TOKEN_INVALID",
                "设备令牌无效",
            ));
        };
        if status != "active" {
            return Err(GatewayError::unauthorized(
                "BOD_NODE_DEVICE_REVOKED",
                "设备已撤销",
            ));
        }
        let mut projects = Vec::new();
        {
            let mut stmt = store
                .conn
                .prepare(
                    "SELECT project_id FROM node_projects
                     WHERE node_id = ?1 AND revoked_at_ms IS NULL AND role <> 'offer'
                     ORDER BY project_id",
                )
                .map_err(map_store)?;
            let rows = stmt
                .query_map(params![node_id], |row| row.get::<_, String>(0))
                .map_err(map_store)?;
            for item in rows {
                projects.push(item.map_err(map_store)?);
            }
        }
        let mut adapters = BTreeMap::new();
        {
            let mut stmt = store
                .conn
                .prepare(
                    "SELECT adapter_id, version, protocol, capabilities_json, isolation_level,
                            evidence_level, platform_json, session_strategies_json
                     FROM node_adapters WHERE node_id = ?1",
                )
                .map_err(map_store)?;
            let rows = stmt
                .query_map(params![node_id], |row| {
                    Ok((
                        row.get::<_, String>(0)?,
                        json!({
                            "adapter_id": row.get::<_, String>(0)?,
                            "version": row.get::<_, String>(1)?,
                            "protocol": row.get::<_, String>(2)?,
                            "capabilities": serde_json::from_str::<Value>(&row.get::<_, String>(3)?).unwrap_or(Value::Array(Vec::new())),
                            "isolation_level": row.get::<_, String>(4)?,
                            "evidence_level": row.get::<_, String>(5)?,
                            "platform": serde_json::from_str::<Value>(&row.get::<_, String>(6)?).unwrap_or(Value::Null),
                            "session_strategies": serde_json::from_str::<Value>(&row.get::<_, String>(7)?).unwrap_or(Value::Array(Vec::new()))
                        }),
                    ))
                })
                .map_err(map_store)?;
            for item in rows {
                let (id, value) = item.map_err(map_store)?;
                adapters.insert(id, value);
            }
        }
        store
            .conn
            .execute(
                "UPDATE nodes SET last_seen_ms = ?1 WHERE node_id = ?2",
                params![now_ms, node_id],
            )
            .map_err(map_store)?;
        Ok(DeviceAuth {
            node_id,
            company_id,
            key_id,
            public_key,
            contract_revision: contract_revision.max(1) as u32,
            max_concurrent_runs: max_concurrent_runs.max(1) as u32,
            parallel_project_scope,
            projects_offered: projects,
            adapters,
        })
    }

    fn run_from_hash(&self, store: &SqliteStore, hash: &str, now_ms: i64) -> WireResult<RunAuth> {
        let row = store
            .conn
            .query_row(
                "SELECT t.node_id, t.run_id, t.lease_id, t.attempt, t.generation,
                        t.expires_at_ms, t.revoked_at_ms, n.company_id
                 FROM node_tokens t JOIN nodes n ON n.node_id = t.node_id
                 WHERE t.token_hash = ?1 AND t.kind = 'run'",
                params![hash],
                |row| {
                    Ok((
                        row.get::<_, String>(0)?,
                        row.get::<_, String>(1)?,
                        row.get::<_, String>(2)?,
                        row.get::<_, i64>(3)?,
                        row.get::<_, i64>(4)?,
                        row.get::<_, Option<i64>>(5)?,
                        row.get::<_, Option<i64>>(6)?,
                        row.get::<_, String>(7)?,
                    ))
                },
            )
            .optional()
            .map_err(map_store)?;
        let Some((node_id, run_id, lease_id, attempt, generation, expires, revoked, company_id)) =
            row
        else {
            return Err(GatewayError::unauthorized(
                "BOD_NODE_TOKEN_INVALID",
                "运行令牌无效",
            ));
        };
        if revoked.is_some() {
            return Err(GatewayError::unauthorized(
                "BOD_NODE_TOKEN_EXPIRED",
                "运行令牌已失效",
            ));
        }
        if expires.is_some_and(|value| value <= now_ms) {
            return Err(GatewayError::unauthorized(
                "BOD_NODE_TOKEN_EXPIRED",
                "运行令牌已过期",
            ));
        }
        Ok(RunAuth {
            node_id,
            company_id,
            run_id,
            lease_id,
            attempt: attempt as u32,
            generation: generation as u32,
        })
    }

    fn load_assignment(&self, store: &SqliteStore, run_id: &str) -> WireResult<AssignmentRow> {
        assignment_by_run(store, run_id)
    }

    fn active_assignments(
        &self,
        store: &SqliteStore,
        node_id: &str,
        now_ms: i64,
    ) -> WireResult<Vec<Value>> {
        let mut stmt = store
            .conn
            .prepare(
                "SELECT assignment_id, idempotency_key, run_id, project_id, work_package_id,
                        work_package_revision, adapter_id, isolation_required, workspace_json,
                        scope_json, trigger, session_strategy, decision_timeout_ms,
                        context_digest, context_size, node_id, attempt, generation, lease_id,
                        lease_expires_at_ms, accepted_through
                 FROM node_assignments WHERE node_id = ?1 AND state = 'assigned'
                 ORDER BY created_at_ms",
            )
            .map_err(map_store)?;
        let rows = stmt
            .query_map(params![node_id], assignment_from_row)
            .map_err(map_store)?;
        let mut out = Vec::new();
        for item in rows {
            let row = item.map_err(map_store)?;
            let expires = row.expires().unwrap_or(now_ms);
            let token = issue_run_token(store, &row, expires, now_ms)?;
            out.push(row.json(&token, &now_time(expires)));
        }
        Ok(out)
    }
}

fn assignment_from_row(row: &rusqlite::Row<'_>) -> rusqlite::Result<AssignmentRow> {
    Ok(AssignmentRow {
        assignment_id: row.get(0)?,
        idempotency_key: row.get(1)?,
        run_id: row.get(2)?,
        project_id: row.get(3)?,
        work_package_id: row.get(4)?,
        work_package_revision: row.get(5)?,
        adapter_id: row.get(6)?,
        isolation_required: row.get(7)?,
        workspace_json: row.get(8)?,
        scope_json: row.get(9)?,
        trigger: row.get(10)?,
        session_strategy: row.get(11)?,
        decision_timeout_ms: row.get(12)?,
        context_digest: row.get(13)?,
        context_size: row.get(14)?,
        node_id: row.get(15)?,
        attempt: row.get::<_, i64>(16)? as u32,
        generation: row.get::<_, i64>(17)? as u32,
        lease_id: row.get(18)?,
        lease_expires_at_ms: row.get(19)?,
        accepted_through: row.get::<_, i64>(20)? as u64,
    })
}

fn assignment_by_run(store: &SqliteStore, run_id: &str) -> WireResult<AssignmentRow> {
    store
        .conn
        .query_row(
            "SELECT assignment_id, idempotency_key, run_id, project_id, work_package_id,
                    work_package_revision, adapter_id, isolation_required, workspace_json,
                    scope_json, trigger, session_strategy, decision_timeout_ms,
                    context_digest, context_size, node_id, attempt, generation, lease_id,
                    lease_expires_at_ms, accepted_through
             FROM node_assignments WHERE run_id = ?1",
            params![run_id],
            assignment_from_row,
        )
        .optional()
        .map_err(map_store)?
        .ok_or_else(|| GatewayError::bad_request("BOD_NODE_CONTEXT_UNAVAILABLE", "运行不存在"))
}

fn now_time(ms: i64) -> String {
    wire::now_utc(ms)
}

fn issue_run_token(
    store: &SqliteStore,
    row: &AssignmentRow,
    expires_at_ms: i64,
    now_ms: i64,
) -> WireResult<String> {
    let token = wire::random_token("bodrun");
    store
        .conn
        .execute(
            "UPDATE node_tokens SET revoked_at_ms = ?1
             WHERE kind = 'run' AND run_id = ?2 AND revoked_at_ms IS NULL",
            params![now_ms, row.run_id],
        )
        .map_err(map_store)?;
    let node_id = row
        .node_id
        .as_deref()
        .ok_or_else(|| GatewayError::conflict("BOD_NODE_NOT_PAIRED", "任务无节点"))?;
    store
        .conn
        .execute(
            "INSERT INTO node_tokens (token_hash, node_id, kind, run_id, lease_id, attempt,
                                      generation, expires_at_ms, created_at_ms)
             VALUES (?1, ?2, 'run', ?3, ?4, ?5, ?6, ?7, ?8)",
            params![
                wire::token_hash(&token),
                node_id,
                row.run_id,
                row.lease_id()?,
                row.attempt as i64,
                row.generation as i64,
                expires_at_ms,
                now_ms
            ],
        )
        .map_err(map_store)?;
    Ok(token)
}

fn request_digest(value: &Value) -> String {
    wire::sha256_ref(&serde_json::to_vec(value).unwrap_or_default())
}

fn remember_request(
    store: &SqliteStore,
    node_id: &str,
    message: &str,
    request_id: &str,
    digest: &str,
    response: &Value,
    now_ms: i64,
) -> WireResult<()> {
    if let Some((old_digest, old_response)) = store
        .conn
        .query_row(
            "SELECT payload_digest, response_json FROM node_requests
             WHERE node_id = ?1 AND message = ?2 AND request_id = ?3",
            params![node_id, message, request_id],
            |row| Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?)),
        )
        .optional()
        .map_err(map_store)?
    {
        if old_digest != digest {
            return Err(GatewayError::conflict(
                "BOD_NODE_IDEMPOTENCY_CONFLICT",
                "同一 request_id 的载荷不同",
            ));
        }
        let _ = old_response;
        return Ok(());
    }
    store
        .conn
        .execute(
            "INSERT INTO node_requests (node_id, message, request_id, payload_digest, response_json, created_at_ms)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
            params![node_id, message, request_id, digest, response.to_string(), now_ms],
        )
        .map_err(map_store)?;
    Ok(())
}

fn replay_request(
    store: &SqliteStore,
    node_id: &str,
    message: &str,
    request_id: &str,
    digest: &str,
) -> WireResult<Option<Value>> {
    let row = store
        .conn
        .query_row(
            "SELECT payload_digest, response_json FROM node_requests
             WHERE node_id = ?1 AND message = ?2 AND request_id = ?3",
            params![node_id, message, request_id],
            |row| Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?)),
        )
        .optional()
        .map_err(map_store)?;
    match row {
        None => Ok(None),
        Some((old, value)) if old == digest => {
            Ok(Some(serde_json::from_str(&value).map_err(|err| {
                GatewayError::unavailable(err.to_string())
            })?))
        }
        Some(_) => Err(GatewayError::conflict(
            "BOD_NODE_IDEMPOTENCY_CONFLICT",
            "同一 request_id 的载荷不同",
        )),
    }
}

fn replay_claim(
    store: &SqliteStore,
    node_id: &str,
    request_id: &str,
    digest: &str,
    now_ms: i64,
) -> WireResult<Option<Value>> {
    let row = store
        .conn
        .query_row(
            "SELECT payload_digest, response_json FROM node_requests
             WHERE node_id = ?1 AND message = 'Claim' AND request_id = ?2",
            params![node_id, request_id],
            |row| Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?)),
        )
        .optional()
        .map_err(map_store)?;
    let Some((old_digest, response)) = row else {
        return Ok(None);
    };
    if old_digest != digest {
        return Err(GatewayError::conflict(
            "BOD_NODE_IDEMPOTENCY_CONFLICT",
            "同一 request_id 的 Claim 载荷不同",
        ));
    }
    let marker: Value = serde_json::from_str(&response)
        .map_err(|err| GatewayError::unavailable(err.to_string()))?;
    match marker.get("message").and_then(Value::as_str) {
        Some("ClaimEmpty") => Ok(Some(marker)),
        Some("Assignment") => {
            let run_id = marker
                .get("run_id")
                .and_then(Value::as_str)
                .ok_or_else(|| GatewayError::unavailable("Claim 幂等记录缺 run_id"))?;
            let row = assignment_by_run(store, run_id)?;
            let expires = row.expires()?;
            let token = issue_run_token(store, &row, expires, now_ms)?;
            Ok(Some(row.json(&token, &now_time(expires))))
        }
        _ => Ok(None),
    }
}

impl crate::node_gateway::NodeGateway for StoreNodeGateway {
    fn mint_pairing_code(&self, ttl_ms: i64, max_attempts: u32, now_ms: i64) -> WireResult<Value> {
        self.write(|store| {
            let code = format!("PAIR-{}", &wire::random_token("code")[5..13].to_uppercase());
            let expires = now_ms.saturating_add(ttl_ms.max(60_000));
            store
                .conn
                .execute(
                    "INSERT INTO node_pairing_codes (code_hash, expires_at_ms, max_attempts, attempts, created_at_ms)
                     VALUES (?1, ?2, ?3, 0, ?4)",
                    params![wire::token_hash(&code), expires, max_attempts.max(1) as i64, now_ms],
                )
                .map_err(map_store)?;
            Ok(json!({"code": code, "expires_at": now_time(expires)}))
        })
    }

    fn request_pairing(&self, request: &Value, now_ms: i64) -> WireResult<Value> {
        let request_id = text(request, "request_id")?;
        let node_id = text(request, "node_id")?;
        let code = text(request, "pairing_code")?;
        let key_id = text(request, "key_id")?;
        let public_key = text(request, "public_key")?;
        let message = text(request, "message")?;
        if message != "PairingRequest" {
            return Err(GatewayError::bad_request(
                "BOD_NODE_PROTOCOL_INCOMPATIBLE",
                "消息不是 PairingRequest",
            ));
        }
        check_version(request)?;
        self.write(|store| {
            let code_hash = wire::token_hash(&code);
            let code_row = store
                .conn
                .query_row(
                    "SELECT expires_at_ms, max_attempts, attempts FROM node_pairing_codes WHERE code_hash = ?1",
                    params![code_hash],
                    |row| Ok((row.get::<_, i64>(0)?, row.get::<_, i64>(1)?, row.get::<_, i64>(2)?)),
                )
                .optional()
                .map_err(map_store)?;
            let Some((expires, max, attempts)) = code_row else {
                return Err(GatewayError::unauthorized("BOD_NODE_PAIRING_REJECTED", "配对码无效"));
            };
            if expires <= now_ms || attempts >= max {
                return Err(GatewayError::unauthorized("BOD_NODE_PAIRING_EXPIRED", "配对码已失效"));
            }
            store
                .conn
                .execute(
                    "UPDATE node_pairing_codes SET attempts = attempts + 1 WHERE code_hash = ?1",
                    params![code_hash],
                )
                .map_err(map_store)?;
            let existing = store
                .conn
                .query_row(
                    "SELECT state FROM node_pairings WHERE request_id = ?1",
                    params![request_id],
                    |row| row.get::<_, String>(0),
                )
                .optional()
                .map_err(map_store)?;
            if existing.is_none() {
                store
                    .conn
                    .execute(
                        "INSERT INTO node_pairings (
                            request_id, node_id, node_version, protocol_version, contract_revision,
                            platform_os, platform_arch, key_id, public_key, pairing_code_hash,
                            state, created_at_ms, expires_at_ms
                         ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, 'pending', ?11, ?12)",
                        params![
                            request_id,
                            node_id,
                            text(request, "node_version")?,
                            PROTOCOL,
                            CONTRACT_REVISION as i64,
                            text(request, "platform.os")?,
                            text(request, "platform.arch")?,
                            key_id,
                            public_key,
                            code_hash,
                            now_ms,
                            expires
                        ],
                    )
                    .map_err(map_store)?;
            }
            Ok(pairing_status_json(&request_id, "pending", Some(&node_id), None, now_ms))
        })
    }

    fn pairing_status(&self, request_id: &str, code: &str, now_ms: i64) -> WireResult<Value> {
        self.write(|store| {
            let row = store
                .conn
                .query_row(
                    "SELECT node_id, key_id, state, device_token, expires_at_ms, pairing_code_hash
                     FROM node_pairings WHERE request_id = ?1",
                    params![request_id],
                    |row| {
                        Ok((
                            row.get::<_, String>(0)?,
                            row.get::<_, String>(1)?,
                            row.get::<_, String>(2)?,
                            row.get::<_, Option<String>>(3)?,
                            row.get::<_, i64>(4)?,
                            row.get::<_, String>(5)?,
                        ))
                    },
                )
                .optional()
                .map_err(map_store)?;
            let Some((node_id, key_id, state, token, expires, code_hash)) = row else {
                return Err(GatewayError::unauthorized(
                    "BOD_NODE_PAIRING_REJECTED",
                    "配对请求不存在",
                ));
            };
            if code_hash != wire::token_hash(code) {
                return Err(GatewayError::unauthorized(
                    "BOD_NODE_PAIRING_REJECTED",
                    "配对码不匹配",
                ));
            }
            if state == "pending" && expires <= now_ms {
                store
                    .conn
                    .execute(
                        "UPDATE node_pairings SET state = 'expired' WHERE request_id = ?1",
                        params![request_id],
                    )
                    .map_err(map_store)?;
                return Ok(pairing_status_json(
                    request_id,
                    "expired",
                    Some(&node_id),
                    None,
                    now_ms,
                ));
            }
            if state == "approved"
                && let Some(token) = token
            {
                store
                    .conn
                    .execute(
                        "UPDATE node_pairings SET device_token = NULL WHERE request_id = ?1",
                        params![request_id],
                    )
                    .map_err(map_store)?;
                return Ok(pairing_status_json(
                    request_id,
                    "approved",
                    Some(&node_id),
                    Some((&key_id, &token)),
                    now_ms,
                ));
            }
            Ok(pairing_status_json(
                request_id,
                &state,
                Some(&node_id),
                None,
                now_ms,
            ))
        })
    }

    fn list_pairings(&self, now_ms: i64) -> WireResult<Vec<Value>> {
        self.read(|store| {
            let mut stmt = store
                .conn
                .prepare(
                    "SELECT request_id, node_id, key_id, public_key, platform_os, platform_arch,
                            state, created_at_ms, expires_at_ms
                     FROM node_pairings WHERE state = 'pending' ORDER BY created_at_ms",
                )
                .map_err(map_store)?;
            let rows = stmt
                .query_map([], |row| {
                    let key: String = row.get(3)?;
                    let fingerprint = wire::sha256_ref(
                        wire::parse_base64(&key, "ed25519:").unwrap_or_default().as_slice(),
                    );
                    Ok(json!({
                        "request_id": row.get::<_, String>(0)?,
                        "node_id": row.get::<_, String>(1)?,
                        "key_id": row.get::<_, String>(2)?,
                        "public_key_fingerprint": fingerprint,
                        "platform": {"os": row.get::<_, String>(4)?, "arch": row.get::<_, String>(5)?},
                        "state": row.get::<_, String>(6)?,
                        "created_at": now_time(row.get::<_, i64>(7)?),
                        "expires_at": now_time(row.get::<_, i64>(8)?),
                    }))
                })
                .map_err(map_store)?;
            let mut out = Vec::new();
            for item in rows {
                out.push(item.map_err(map_store)?);
            }
            let _ = now_ms;
            Ok(out)
        })
    }

    fn approve_pairing(
        &self,
        request_id: &str,
        approved_by: &str,
        project_ids: &[String],
        role: &str,
        now_ms: i64,
    ) -> WireResult<Value> {
        self.write(|store| {
            let row = store
                .conn
                .query_row(
                    "SELECT node_id, node_version, platform_os, platform_arch, key_id, public_key, state
                     FROM node_pairings WHERE request_id = ?1",
                    params![request_id],
                    |row| {
                        Ok((
                            row.get::<_, String>(0)?,
                            row.get::<_, String>(1)?,
                            row.get::<_, String>(2)?,
                            row.get::<_, String>(3)?,
                            row.get::<_, String>(4)?,
                            row.get::<_, String>(5)?,
                            row.get::<_, String>(6)?,
                        ))
                    },
                )
                .optional()
                .map_err(map_store)?;
            let Some((node_id, node_version, os, arch, key_id, public_key, state)) = row else {
                return Err(GatewayError::bad_request("BOD_NODE_PAIRING_REJECTED", "配对请求不存在"));
            };
            if state != "pending" {
                return Err(GatewayError::conflict("BOD_NODE_PAIRING_REJECTED", "配对请求不在待批状态"));
            }
            let company = crate::authorization::default_company().id.as_str().to_string();
            let token = wire::random_token("boddev");
            store
                .conn
                .execute(
                    "UPDATE node_tokens SET revoked_at_ms = ?1
                     WHERE node_id = ?2 AND kind = 'device' AND revoked_at_ms IS NULL",
                    params![now_ms, node_id],
                )
                .map_err(map_store)?;
            store
                .conn
                .execute(
                    "INSERT INTO nodes (node_id, company_id, key_id, public_key, status, platform_os,
                                        platform_arch, node_version, approved_by, paired_at_ms, last_seen_ms)
                     VALUES (?1, ?2, ?3, ?4, 'active', ?5, ?6, ?7, ?8, ?9, ?9)
                     ON CONFLICT(node_id) DO UPDATE SET key_id = excluded.key_id,
                        public_key = excluded.public_key, status = 'active',
                        platform_os = excluded.platform_os, platform_arch = excluded.platform_arch,
                        node_version = excluded.node_version, approved_by = excluded.approved_by,
                        last_seen_ms = excluded.last_seen_ms",
                    params![node_id, company, key_id, public_key, os, arch, node_version, approved_by, now_ms],
                )
                .map_err(map_store)?;
            store
                .conn
                .execute(
                    "INSERT INTO node_keys (node_id, key_id, public_key, state, created_at_ms)
                     VALUES (?1, ?2, ?3, 'active', ?4)
                     ON CONFLICT(node_id, key_id) DO UPDATE SET public_key = excluded.public_key, state = 'active'",
                    params![node_id, key_id, public_key, now_ms],
                )
                .map_err(map_store)?;
            for project in project_ids {
                store.conn.execute(
                    "INSERT INTO node_projects (node_id, project_id, role, granted_at_ms)
                     VALUES (?1, ?2, ?3, ?4)
                     ON CONFLICT(node_id, project_id, role) DO UPDATE SET revoked_at_ms = NULL",
                    params![node_id, project, role, now_ms],
                ).map_err(map_store)?;
            }
            store
                .conn
                .execute(
                    "INSERT INTO node_tokens (token_hash, node_id, kind, created_at_ms)
                     VALUES (?1, ?2, 'device', ?3)",
                    params![wire::token_hash(&token), node_id, now_ms],
                )
                .map_err(map_store)?;
            store
                .conn
                .execute(
                    "UPDATE node_pairings SET state = 'approved', approved_at_ms = ?1,
                        approved_by = ?2, device_token = ?3 WHERE request_id = ?4",
                    params![now_ms, approved_by, token, request_id],
                )
                .map_err(map_store)?;
            Ok(json!({"request_id": request_id, "node_id": node_id, "state": "approved"}))
        })
    }

    fn reject_pairing(&self, request_id: &str, reason: &str, now_ms: i64) -> WireResult<Value> {
        self.write(|store| {
            let changed = store
                .conn
                .execute(
                    "UPDATE node_pairings SET state = 'rejected', rejection_reason = ?1,
                        approved_at_ms = ?2 WHERE request_id = ?3 AND state = 'pending'",
                    params![reason, now_ms, request_id],
                )
                .map_err(map_store)?;
            if changed == 0 {
                return Err(GatewayError::conflict(
                    "BOD_NODE_PAIRING_REJECTED",
                    "配对请求不在待批状态",
                ));
            }
            Ok(json!({"request_id": request_id, "state": "rejected"}))
        })
    }

    fn register(&self, device: &DeviceAuth, request: &Value, now_ms: i64) -> WireResult<Value> {
        check_version(request)?;
        let request_id = text(request, "request_id")?;
        let digest = request_digest(request);
        let node_id = text(request, "node_id")?;
        if node_id != device.node_id {
            return Err(GatewayError::unauthorized(
                "BOD_NODE_TOKEN_INVALID",
                "令牌与 node_id 不符",
            ));
        }
        let key_id = text(request, "key_id")?;
        let public_key = text(request, "public_key")?;
        if key_id != device.key_id || public_key != device.public_key {
            return Err(GatewayError::unauthorized(
                "BOD_NODE_KEY_REVOKED",
                "登记公钥与配对记录不符",
            ));
        }
        self.write(|store| {
            let adapters = request
                .get("adapters")
                .and_then(Value::as_array)
                .ok_or_else(|| GatewayError::bad_request("BOD_NODE_AUTH_REJECTED", "Register 缺 adapters"))?;
            if adapters.is_empty() {
                return Err(GatewayError::bad_request("BOD_NODE_AUTH_REJECTED", "adapters 不能为空"));
            }
            for adapter in adapters {
                let id = text(adapter, "adapter_id")?;
                store.conn.execute(
                    "INSERT INTO node_adapters (node_id, adapter_id, version, protocol, capabilities_json,
                        isolation_level, evidence_level, platform_json, session_strategies_json, updated_at_ms)
                     VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10)
                     ON CONFLICT(node_id, adapter_id) DO UPDATE SET version = excluded.version,
                        protocol = excluded.protocol, capabilities_json = excluded.capabilities_json,
                        isolation_level = excluded.isolation_level, evidence_level = excluded.evidence_level,
                        platform_json = excluded.platform_json,
                        session_strategies_json = excluded.session_strategies_json,
                        updated_at_ms = excluded.updated_at_ms",
                    params![
                        node_id,
                        id,
                        text(adapter, "version")?,
                        text(adapter, "protocol")?,
                        adapter.get("capabilities").cloned().unwrap_or(Value::Array(Vec::new())).to_string(),
                        text(adapter, "isolation_level")?,
                        text(adapter, "evidence_level")?,
                        adapter.get("platform").cloned().unwrap_or(Value::Null).to_string(),
                        adapter.get("session_strategies").cloned().unwrap_or(Value::Array(Vec::new())).to_string(),
                        now_ms
                    ],
                ).map_err(map_store)?;
            }
            let node_revision = u64_value(request, "contract_revision")? as u32;
            let requested_concurrency = request
                .get("max_concurrent_runs")
                .and_then(Value::as_u64)
                .unwrap_or(4) as u32;
            if !(1..=64).contains(&requested_concurrency) {
                return Err(GatewayError::bad_request(
                    "BOD_NODE_AUTH_REJECTED",
                    "max_concurrent_runs 必须在 1..=64",
                ));
            }
            let max_concurrent_runs = if node_revision >= 2 {
                requested_concurrency
            } else {
                1
            };
            let parallel_project_scope = request
                .get("parallel_project_scope")
                .and_then(Value::as_str)
                .unwrap_or("same-project");
            if parallel_project_scope != "same-project" {
                return Err(GatewayError::bad_request(
                    "BOD_NODE_AUTH_REJECTED",
                    "parallel_project_scope 当前只允许 same-project",
                ));
            }
            store.conn.execute(
                "UPDATE nodes SET contract_revision = ?1, max_concurrent_runs = ?2,
                    parallel_project_scope = ?3, last_seen_ms = ?4 WHERE node_id = ?5",
                params![
                    node_revision as i64,
                    max_concurrent_runs as i64,
                    parallel_project_scope,
                    now_ms,
                    node_id
                ],
            ).map_err(map_store)?;
            let assignments = self.active_assignments(store, &node_id, now_ms)?;
            let mut response = json!({
                "message": "Registered",
                "request_id": request_id,
                "protocol_version": PROTOCOL,
                "contract_revision": CONTRACT_REVISION,
                "accepted": true,
                "host_capabilities": HOST_CAPABILITIES,
                "heartbeat_interval_secs": wire::DEFAULT_HEARTBEAT_SECS,
                "min_supported_node_revision": MIN_SUPPORTED_NODE_REVISION,
                "server_time": now_time(now_ms),
                "assignments": assignments
            });
            if node_revision >= 2 {
                response["max_concurrent_runs"] = json!(max_concurrent_runs);
                response["parallel_project_scope"] = json!(parallel_project_scope);
            }
            remember_request(store, &node_id, "Register", &request_id, &digest, &Value::Null, now_ms)?;
            Ok(response)
        })
    }

    fn claim(&self, device: &DeviceAuth, request: &Value, now_ms: i64) -> WireResult<Value> {
        let request_id = text(request, "request_id")?;
        let digest = request_digest(request);
        let node_id = text(request, "node_id")?;
        if node_id != device.node_id {
            return Err(GatewayError::unauthorized(
                "BOD_NODE_TOKEN_INVALID",
                "令牌与 node_id 不符",
            ));
        }
        let projects = request
            .get("project_ids")
            .and_then(Value::as_array)
            .ok_or_else(|| {
                GatewayError::bad_request("BOD_NODE_SCOPE_MISMATCH", "Claim 缺 project_ids")
            })?;
        let mut claimed = BTreeSet::new();
        for project in projects {
            let project = project.as_str().ok_or_else(|| {
                GatewayError::bad_request("BOD_NODE_SCOPE_MISMATCH", "项目 ID 不是字符串")
            })?;
            if !device.projects_offered.iter().any(|item| item == project) {
                return Err(GatewayError::bad_request(
                    "BOD_NODE_SCOPE_MISMATCH",
                    "领取项目不在授权集合",
                ));
            }
            claimed.insert(project.to_string());
        }
        if claimed.is_empty() {
            return Err(GatewayError::bad_request(
                "BOD_NODE_SCOPE_MISMATCH",
                "Claim 不能为空",
            ));
        }
        let adapter = request.get("adapter_id").and_then(Value::as_str);
        if let Some(adapter) = adapter {
            let declared = device.adapters.get(adapter).ok_or_else(|| {
                GatewayError::bad_request("BOD_NODE_ASSIGNMENT_UNSUPPORTED", "节点未声明该适配器")
            })?;
            if declared.get("evidence_level").and_then(Value::as_str) == Some("declared") {
                return Err(GatewayError::bad_request(
                    "BOD_NODE_ASSIGNMENT_UNSUPPORTED",
                    "适配器只有 declared 证据，宿主不据此调度",
                ));
            }
        }
        self.write(|store| {
            if let Some(reply) = replay_claim(store, &node_id, &request_id, &digest, now_ms)? {
                return Ok(reply);
            }
            let max_runs = device.max_concurrent_runs.max(1);
            if max_runs <= 1
                && let Some(existing) = store
                .conn
                .query_row(
                    "SELECT assignment_id, idempotency_key, run_id, project_id, work_package_id,
                            work_package_revision, adapter_id, isolation_required, workspace_json,
                            scope_json, trigger, session_strategy, decision_timeout_ms,
                            context_digest, context_size, node_id, attempt, generation, lease_id,
                            lease_expires_at_ms, accepted_through
                     FROM node_assignments WHERE node_id = ?1 AND state = 'assigned'
                     ORDER BY assigned_at_ms LIMIT 1",
                    params![node_id],
                    assignment_from_row,
                )
                .optional()
                .map_err(map_store)?
            {
                let expires = existing.expires()?;
                let token = issue_run_token(store, &existing, expires, now_ms)?;
                let response = existing.json(&token, &now_time(expires));
                remember_request(
                    store,
                    &node_id,
                    "Claim",
                    &request_id,
                    &digest,
                    &json!({"message": "Assignment", "run_id": existing.run_id}),
                    now_ms,
                )?;
                return Ok(response);
            }
            let active_count: i64 = store
                .conn
                .query_row(
                    "SELECT COUNT(*) FROM node_assignments WHERE node_id = ?1 AND state = 'assigned'",
                    params![node_id],
                    |row| row.get(0),
                )
                .map_err(map_store)?;
            let empty = || {
                let response = json!({
                    "message": "ClaimEmpty",
                    "request_id": request_id,
                    "node_id": node_id,
                    "retry_after_ms": 1000
                });
                remember_request(
                    store,
                    &node_id,
                    "Claim",
                    &request_id,
                    &digest,
                    &response,
                    now_ms,
                )?;
                Ok(response)
            };
            if active_count >= max_runs as i64 {
                return empty();
            }
            let active_project: Option<String> = store
                .conn
                .query_row(
                    "SELECT project_id FROM node_assignments
                     WHERE node_id = ?1 AND state = 'assigned' LIMIT 1",
                    params![node_id],
                    |row| row.get(0),
                )
                .optional()
                .map_err(map_store)?;
            let projects_to_scan: Vec<String> = match active_project {
                Some(project) if claimed.contains(&project) => vec![project],
                Some(_) => return empty(),
                None => claimed.iter().cloned().collect(),
            };
            let candidate = {
                let mut stmt = store.conn.prepare(
                    "SELECT assignment_id, idempotency_key, run_id, project_id, work_package_id,
                            work_package_revision, adapter_id, isolation_required, workspace_json,
                            scope_json, trigger, session_strategy, decision_timeout_ms,
                            context_digest, context_size, node_id, attempt, generation, lease_id,
                            lease_expires_at_ms, accepted_through
                     FROM node_assignments
                     WHERE state = 'queued' AND project_id = ?1
                       AND (?2 IS NULL OR adapter_id = ?2)
                     ORDER BY created_at_ms LIMIT 1",
                ).map_err(map_store)?;
                let mut candidate = None;
                for project in &projects_to_scan {
                    let mut rows = stmt
                        .query_map(params![project, adapter], assignment_from_row)
                        .map_err(map_store)?;
                    if let Some(row) = rows.next().transpose().map_err(map_store)? {
                        candidate = Some(row);
                        break;
                    }
                }
                candidate
            };
            let Some(mut row) = candidate else {
                let response = json!({
                    "message": "ClaimEmpty",
                    "request_id": request_id,
                    "node_id": node_id,
                    "retry_after_ms": 1000
                });
                remember_request(
                    store,
                    &node_id,
                    "Claim",
                    &request_id,
                    &digest,
                    &Value::Null,
                    now_ms,
                )?;
                return Ok(response);
            };
            let lease_id = format!("lease-{}", &wire::random_token("l")[2..18]);
            let expires = now_ms.saturating_add(15 * 60 * 1000);
            store
                .conn
                .execute(
                    "UPDATE node_assignments SET state = 'assigned', node_id = ?1, lease_id = ?2,
                    lease_expires_at_ms = ?3, assigned_at_ms = ?4
                 WHERE assignment_id = ?5 AND state = 'queued'",
                    params![node_id, lease_id, expires, now_ms, row.assignment_id],
                )
                .map_err(map_store)?;
            row.node_id = Some(node_id.to_string());
            row.lease_id = Some(lease_id);
            row.lease_expires_at_ms = Some(expires);
            let token = issue_run_token(store, &row, expires, now_ms)?;
            let response = row.json(&token, &now_time(expires));
            remember_request(
                store,
                &node_id,
                "Claim",
                &request_id,
                &digest,
                &json!({"message": "Assignment", "run_id": response["run_id"]}),
                now_ms,
            )?;
            Ok(response)
        })
    }

    fn renew(&self, run: &RunAuth, request: &Value, now_ms: i64) -> WireResult<Value> {
        let request_id = text(request, "request_id")?;
        let digest = request_digest(request);
        self.write(|store| {
            let row = self.load_assignment(store, &run.run_id)?;
            if row.lease_id()? != run.lease_id {
                return Err(GatewayError::conflict(
                    "BOD_NODE_LEASE_EXPIRED",
                    "租约不匹配",
                ));
            }
            if row.expires()? <= now_ms {
                return Err(GatewayError::conflict(
                    "BOD_NODE_LEASE_EXPIRED",
                    "租约已过期",
                ));
            }
            store
                .conn
                .execute(
                    "UPDATE node_tokens SET revoked_at_ms = ?1
                 WHERE kind = 'run' AND run_id = ?2 AND revoked_at_ms IS NULL",
                    params![now_ms, run.run_id],
                )
                .map_err(map_store)?;
            let expires = now_ms.saturating_add(15 * 60 * 1000);
            store
                .conn
                .execute(
                    "UPDATE node_assignments SET lease_expires_at_ms = ?1 WHERE run_id = ?2",
                    params![expires, run.run_id],
                )
                .map_err(map_store)?;
            let token = issue_run_token(store, &row, expires, now_ms)?;
            let response = json!({
                "message": "LeaseRenewed",
                "request_id": request_id,
                "node_id": run.node_id,
                "lease_id": run.lease_id,
                "expires_at": now_time(expires),
                "accepted_through": row.accepted_through,
                "run_token": token,
                "run_token_expires_at": now_time(expires)
            });
            remember_request(
                store,
                &run.node_id,
                "LeaseRenew",
                &request_id,
                &digest,
                &Value::Null,
                now_ms,
            )?;
            Ok(response)
        })
    }

    fn ingest_events(&self, run: &RunAuth, request: &Value, now_ms: i64) -> WireResult<Value> {
        let request_id = text(request, "request_id")?;
        let digest = request_digest(request);
        if let Some(value) = self
            .read(|store| replay_request(store, &run.node_id, "EventBatch", &request_id, &digest))?
        {
            return Ok(value);
        }
        self.write(|store| {
            if text(request, "node_id")? != run.node_id
                || text(request, "run_id")? != run.run_id
                || u32_value(request, "attempt")? != run.attempt
                || u32_value(request, "generation")? != run.generation
            {
                return Err(GatewayError::bad_request("BOD_NODE_SCOPE_MISMATCH", "批次目标与运行不符"));
            }
            let key_id = text(request, "key_id")?;
            let public_key = store
                .conn
                .query_row(
                    "SELECT public_key FROM node_keys WHERE node_id = ?1 AND key_id = ?2
                       AND state IN ('active', 'retired')",
                    params![run.node_id, key_id],
                    |row| row.get::<_, String>(0),
                )
                .optional()
                .map_err(map_store)?
                .ok_or_else(|| GatewayError::bad_request("BOD_NODE_KEY_REVOKED", "签名公钥未激活"))?;
            let events = request
                .get("events")
                .and_then(Value::as_array)
                .ok_or_else(|| GatewayError::bad_request("BOD_NODE_SIGNATURE_INVALID", "缺 events"))?;
            if events.is_empty() || events.len() > 256 {
                return Err(GatewayError::bad_request("BOD_NODE_PAYLOAD_TOO_LARGE", "事件数不在 1..=256"));
            }
            let mut checked = Vec::with_capacity(events.len());
            for event in events {
                if text(event, "node_id")? != run.node_id
                    || text(event, "run_id")? != run.run_id
                    || u32_value(event, "attempt")? != run.attempt
                    || u32_value(event, "generation")? != run.generation
                {
                    return Err(GatewayError::bad_request("BOD_NODE_SCOPE_MISMATCH", "事件目标与运行不符"));
                }
                if text(event, "key_id")? != key_id {
                    return Err(GatewayError::bad_request("BOD_NODE_KEY_REVOKED", "事件 key_id 与批次不符"));
                }
                let event_digest = wire::verify_event_signature(event, &public_key)?;
                checked.push((event.clone(), event_digest));
            }
            wire::verify_batch(request, &public_key)?;
            let from = u64_value(request, "from_sequence")?;
            let to = u64_value(request, "to_sequence")?;
            if to < from || to - from + 1 != checked.len() as u64 {
                return Err(GatewayError::bad_request("BOD_NODE_SEQUENCE_GAP", "序列区间与事件数不符"));
            }
            let row = self.load_assignment(store, &run.run_id)?;
            let next = row.accepted_through + 1;
            if from > next {
                return Err(GatewayError::conflict(
                    "BOD_NODE_SEQUENCE_GAP",
                    format!("下一期望序号 {next}"),
                ));
            }
            if to <= row.accepted_through {
                let response = json!({
                    "message": "BatchAck",
                    "request_id": request_id,
                    "accepted_through": row.accepted_through,
                    "next_expected": row.accepted_through + 1
                });
                remember_request(store, &run.node_id, "EventBatch", &request_id, &digest, &response, now_ms)?;
                return Ok(response);
            }
            let historical = from < next;
            let start = (next - from) as usize;
            for (event, event_digest) in checked.iter().skip(start) {
                let sequence = u64_value(event, "source_sequence")?;
                if sequence < next {
                    continue;
                }
                let kind = text(event, "kind")?;
                let event_id = text(event, "event_id")?;
                let payload = event.get("payload").cloned().unwrap_or(Value::Null);
                let inserted = store.conn.execute(
                    "INSERT OR IGNORE INTO node_events (node_id, run_id, attempt, generation,
                        source_sequence, event_id, kind, observed_at, payload_json, event_digest,
                        signature, historical, received_at_ms)
                     VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13)",
                    params![
                        run.node_id,
                        run.run_id,
                        run.attempt as i64,
                        run.generation as i64,
                        sequence as i64,
                        event_id,
                        kind,
                        text(event, "observed_at")?,
                        payload.to_string(),
                        event_digest.trim_start_matches("sha256:"),
                        text(event, "signature")?,
                        historical as i64,
                        now_ms
                    ],
                ).map_err(map_store)?;
                if inserted > 0
                    && !historical
                    && matches!(
                        kind.as_str(),
                        "intent.permission_request"
                            | "intent.plan_proposal"
                            | "intent.tool_call"
                            | "intent.budget_notice"
                    )
                {
                    self.record_intent(store, node_id_of(run), &run.run_id, run.attempt, run.generation, &event_id, &payload, now_ms)?;
                }
            }
            let accepted = to;
            store.conn.execute(
                "UPDATE node_assignments SET accepted_through = MAX(accepted_through, ?1) WHERE run_id = ?2",
                params![accepted as i64, run.run_id],
            ).map_err(map_store)?;
            let response = json!({
                "message": "BatchAck",
                "request_id": request_id,
                "accepted_through": accepted,
                "next_expected": accepted + 1
            });
            remember_request(store, &run.node_id, "EventBatch", &request_id, &digest, &response, now_ms)?;
            Ok(response)
        })
    }

    fn artifact_ticket(
        &self,
        run: &RunAuth,
        request: &Value,
        upload_base: &str,
        now_ms: i64,
    ) -> WireResult<Value> {
        let request_id = text(request, "request_id")?;
        let digest = request_digest(request);
        self.write(|store| {
            if text(request, "node_id")? != run.node_id
                || text(request, "run_id")? != run.run_id
                || u32_value(request, "attempt")? != run.attempt
                || u32_value(request, "generation")? != run.generation
            {
                return Err(GatewayError::bad_request("BOD_NODE_SCOPE_MISMATCH", "制品票目标与运行不符"));
            }
            let size = u64_value(request, "size")?;
            if size > wire::MAX_ARTIFACT_BYTES {
                return Err(GatewayError::bad_request("BOD_NODE_PAYLOAD_TOO_LARGE", "制品超过上限"));
            }
            let ticket_id = format!("ticket-{}", &wire::random_token("t")[2..18]);
            let token = wire::random_token("bodup");
            let expires = now_ms.saturating_add(5 * 60 * 1000);
            let name = text(request, "name")?;
            let sha256 = text(request, "sha256")?;
            store.conn.execute(
                "INSERT INTO node_artifact_tickets (ticket_id, node_id, run_id, attempt, generation,
                    name, size, sha256, media_type, expires_at_ms, created_at_ms)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11)",
                params![
                    ticket_id,
                    run.node_id,
                    run.run_id,
                    run.attempt as i64,
                    run.generation as i64,
                    name,
                    size as i64,
                    sha256,
                    request.get("media_type").and_then(Value::as_str),
                    expires,
                    now_ms
                ],
            ).map_err(map_store)?;
            store.conn.execute(
                "INSERT INTO node_tokens (token_hash, node_id, kind, run_id, lease_id, ticket_id,
                    expires_at_ms, created_at_ms)
                 VALUES (?1, ?2, 'upload', ?3, ?4, ?5, ?6, ?7)",
                params![
                    wire::token_hash(&token),
                    run.node_id,
                    run.run_id,
                    run.lease_id,
                    ticket_id,
                    expires,
                    now_ms
                ],
            ).map_err(map_store)?;
            let row = self.load_assignment(store, &run.run_id)?;
            let response = json!({
                "message": "ArtifactTicket",
                "ticket_id": ticket_id,
                "request_id": request_id,
                "upload_url": format!("{}/_bod/node/artifacts/upload/{}", upload_base.trim_end_matches('/'), ticket_id),
                "method": "PUT",
                "upload_credential": token,
                "expires_at": now_time(expires),
                "target": {
                    "project_id": row.project_id,
                    "run_id": row.run_id,
                    "attempt": run.attempt,
                    "generation": run.generation
                },
                "name": name,
                "size": size,
                "sha256": sha256,
                "max_bytes": wire::MAX_ARTIFACT_BYTES
            });
            remember_request(store, &run.node_id, "ArtifactTicket", &request_id, &digest, &Value::Null, now_ms)?;
            Ok(response)
        })
    }

    fn store_upload(
        &self,
        ticket_id: &str,
        credential: &str,
        bytes: &[u8],
        now_ms: i64,
    ) -> WireResult<()> {
        let token_hash = wire::token_hash(credential);
        self.write(|store| {
            let row = store.conn.query_row(
                "SELECT t.node_id, t.size, t.sha256, t.expires_at_ms, t.used_at_ms,
                        k.node_id, k.expires_at_ms, k.revoked_at_ms, k.used_at_ms
                 FROM node_artifact_tickets t
                 LEFT JOIN node_tokens k ON k.ticket_id = t.ticket_id AND k.kind = 'upload' AND k.token_hash = ?2
                 WHERE t.ticket_id = ?1",
                params![ticket_id, token_hash],
                |row| Ok((
                    row.get::<_, String>(0)?, row.get::<_, i64>(1)?, row.get::<_, String>(2)?,
                    row.get::<_, i64>(3)?, row.get::<_, Option<i64>>(4)?,
                    row.get::<_, Option<String>>(5)?, row.get::<_, Option<i64>>(6)?,
                    row.get::<_, Option<i64>>(7)?, row.get::<_, Option<i64>>(8)?,
                )),
            ).optional().map_err(map_store)?;
            let Some((node, size, sha, expires, used, token_node, token_expires, revoked, token_used)) = row else {
                return Err(GatewayError::bad_request("BOD_NODE_TOKEN_INVALID", "上传票据或凭据不存在"));
            };
            if used.is_some() || token_used.is_some() {
                return Err(GatewayError::conflict("BOD_NODE_TICKET_EXPIRED", "上传票据已使用"));
            }
            if token_node.as_deref() != Some(node.as_str()) || revoked.is_some() || token_expires.unwrap_or(0) <= now_ms || expires <= now_ms {
                return Err(GatewayError::unauthorized("BOD_NODE_TOKEN_EXPIRED", "上传凭据已失效"));
            }
            if bytes.len() as i64 != size {
                return Err(GatewayError::bad_request("BOD_NODE_DIGEST_MISMATCH", "上传大小与票据不符"));
            }
            if wire::hex(&wire::sha256_raw(bytes)) != sha {
                return Err(GatewayError::bad_request("BOD_NODE_DIGEST_MISMATCH", "上传摘要与票据不符"));
            }
            if let Some(root) = self.cas_root.as_ref() {
                let dir = root.join("node-artifacts");
                std::fs::create_dir_all(&dir).map_err(|err| GatewayError::unavailable(err.to_string()))?;
                write_atomic(&dir.join(ticket_id), bytes)?;
            }
            store.conn.execute("UPDATE node_artifact_tickets SET used_at_ms = ?1 WHERE ticket_id = ?2", params![now_ms, ticket_id]).map_err(map_store)?;
            store.conn.execute("UPDATE node_tokens SET used_at_ms = ?1 WHERE token_hash = ?2", params![now_ms, wire::token_hash(credential)]).map_err(map_store)?;
            Ok(())
        })
    }

    fn context(
        &self,
        run: &RunAuth,
        attempt: u32,
        generation: u32,
    ) -> WireResult<(Vec<u8>, String)> {
        self.read(|store| {
            let row = self.load_assignment(store, &run.run_id)?;
            if row.attempt != attempt || row.generation != generation {
                return Err(GatewayError::bad_request(
                    "BOD_NODE_CONTEXT_UNAVAILABLE",
                    "取回的运行代次不符",
                ));
            }
            let bytes: Vec<u8> = store
                .conn
                .query_row(
                    "SELECT context_bytes FROM node_assignments WHERE run_id = ?1",
                    params![run.run_id],
                    |row| row.get(0),
                )
                .map_err(map_store)?;
            if bytes.len() as i64 != row.context_size {
                return Err(GatewayError::bad_request(
                    "BOD_NODE_DIGEST_MISMATCH",
                    "上下文大小不符",
                ));
            }
            let actual = wire::sha256_ref(&bytes);
            if actual != row.context_digest {
                return Err(GatewayError::bad_request(
                    "BOD_NODE_DIGEST_MISMATCH",
                    "上下文摘要不符",
                ));
            }
            Ok((bytes, actual))
        })
    }

    fn result(&self, run: &RunAuth, request: &Value, now_ms: i64) -> WireResult<Value> {
        let request_id = text(request, "request_id")?;
        let digest = request_digest(request);
        if let Some(value) =
            self.read(|store| replay_request(store, &run.node_id, "Result", &request_id, &digest))?
        {
            return Ok(value);
        }
        self.write(|store| {
            if text(request, "run_id")? != run.run_id
                || u32_value(request, "attempt")? != run.attempt
                || u32_value(request, "generation")? != run.generation
            {
                return Err(GatewayError::bad_request("BOD_NODE_SCOPE_MISMATCH", "结果目标与运行不符"));
            }
            let status = text(request, "status")?;
            let state = match status.as_str() {
                "Completed" => "completed",
                "Failed" => "failed",
                "Cancelled" => "cancelled",
                "Unknown" => "unknown",
                _ => return Err(GatewayError::bad_request("BOD_NODE_AUTH_REJECTED", "结果状态不在闭集")),
            };
            store.conn.execute(
                "UPDATE node_assignments SET state = ?1, result_status = ?2, result_json = ?3,
                    finished_at_ms = ?4 WHERE run_id = ?5",
                params![state, status, request.to_string(), now_ms, run.run_id],
            ).map_err(map_store)?;
            let response = json!({"message": "BatchAck", "request_id": request_id, "accepted_through": 0, "next_expected": 1});
            remember_request(store, &run.node_id, "Result", &request_id, &digest, &response, now_ms)?;
            Ok(response)
        })
    }

    fn rotate_key(&self, device: &DeviceAuth, request: &Value, now_ms: i64) -> WireResult<Value> {
        self.write(|store| {
            if text(request, "node_id")? != device.node_id {
                return Err(GatewayError::unauthorized("BOD_NODE_TOKEN_INVALID", "令牌与 node_id 不符"));
            }
            let old_key_id = text(request, "old_key_id")?;
            let new_key_id = text(request, "new_key_id")?;
            let new_public = text(request, "new_public_key")?;
            let proof = text(request, "proof")?;
            let old_public = store.conn.query_row(
                "SELECT public_key FROM node_keys WHERE node_id = ?1 AND key_id = ?2
                       AND state IN ('active', 'retired')",
                params![device.node_id, old_key_id],
                |row| row.get::<_, String>(0),
            ).optional().map_err(map_store)?.ok_or_else(|| GatewayError::bad_request("BOD_NODE_KEY_REVOKED", "旧公钥未激活"))?;
            let mut unsigned = request.clone();
            unsigned.as_object_mut().map(|map| map.remove("proof"));
            let digest = wire::sha256_raw(&wire::canonical_object(&unsigned)?);
            let mut message = b"bod-execution/v1 key-rotate\n".to_vec();
            message.extend_from_slice(&digest);
            wire::verify_ed25519(&old_public, &proof, &message)?;
            store.conn.execute("UPDATE node_keys SET state = 'retired', ended_at_ms = ?1 WHERE node_id = ?2 AND key_id = ?3", params![now_ms, device.node_id, old_key_id]).map_err(map_store)?;
            store.conn.execute("INSERT INTO node_keys (node_id, key_id, public_key, state, created_at_ms) VALUES (?1, ?2, ?3, 'active', ?4)", params![device.node_id, new_key_id, new_public, now_ms]).map_err(map_store)?;
            store.conn.execute("UPDATE nodes SET key_id = ?1, public_key = ?2 WHERE node_id = ?3", params![new_key_id, new_public, device.node_id]).map_err(map_store)?;
            let active: Vec<String> = {
                let mut stmt = store.conn.prepare("SELECT key_id FROM node_keys WHERE node_id = ?1 AND state = 'active'").map_err(map_store)?;
                let rows = stmt.query_map(params![device.node_id], |row| row.get::<_, String>(0)).map_err(map_store)?;
                rows.collect::<std::result::Result<Vec<_>, _>>().map_err(map_store)?
            };
            Ok(json!({"message": "KeyRotated", "request_id": text(request, "request_id")?, "node_id": device.node_id, "active_key_ids": active, "retired_key_ids": [old_key_id]}))
        })
    }

    fn poll(&self, node_id: &str, cursor: u64) -> WireResult<Value> {
        self.read(|store| {
            let mut stmt = store.conn.prepare(
                "SELECT cursor, payload_json FROM node_downlink WHERE node_id = ?1 AND cursor > ?2 ORDER BY cursor LIMIT 100",
            ).map_err(map_store)?;
            let rows = stmt.query_map(params![node_id, cursor as i64], |row| Ok((row.get::<_, i64>(0)?, row.get::<_, String>(1)?))).map_err(map_store)?;
            let mut items = Vec::new();
            let mut latest = cursor;
            for item in rows {
                let (at, payload) = item.map_err(map_store)?;
                latest = latest.max(at as u64);
                items.push(json!({"cursor": at, "message": serde_json::from_str::<Value>(&payload).unwrap_or(Value::Null)}));
            }
            Ok(json!({"message": "DownlinkPoll", "cursor": latest, "items": items}))
        })
    }

    fn downlink_after(&self, node_id: &str, cursor: u64) -> WireResult<Vec<Value>> {
        self.read(|store| {
            let mut stmt = store.conn.prepare(
                "SELECT cursor, payload_json FROM node_downlink WHERE node_id = ?1 AND cursor > ?2 ORDER BY cursor LIMIT 100",
            ).map_err(map_store)?;
            let rows = stmt.query_map(params![node_id, cursor as i64], |row| Ok((row.get::<_, i64>(0)?, row.get::<_, String>(1)?))).map_err(map_store)?;
            let mut items = Vec::new();
            for item in rows {
                let (at, payload) = item.map_err(map_store)?;
                items.push(json!({"cursor": at, "message": serde_json::from_str::<Value>(&payload).unwrap_or(Value::Null)}));
            }
            Ok(items)
        })
    }

    fn enqueue_assignment(&self, request: &Value, now_ms: i64) -> WireResult<Value> {
        let project = text(request, "project_id")?;
        let adapter = text(request, "adapter_id")?;
        let work_package = text(request, "work_package_id")?;
        let revision = u64_value(request, "work_package_revision")?;
        let workspace = request
            .get("workspace")
            .cloned()
            .unwrap_or_else(|| json!({"base_revision": "HEAD"}));
        if workspace
            .get("base_revision")
            .and_then(Value::as_str)
            .is_none_or(|value| value.is_empty())
        {
            return Err(GatewayError::bad_request(
                "BOD_NODE_AUTH_REJECTED",
                "workspace.base_revision 必填",
            ));
        }
        let scope = request
            .get("scope")
            .cloned()
            .unwrap_or_else(|| json!({"allowed_paths": [], "allowed_actions": []}));
        let path_hint = workspace
            .get("path_hint")
            .and_then(Value::as_str)
            .unwrap_or("");
        let context = wire::context_package(
            &project,
            &work_package,
            path_hint,
            request
                .get("instructions")
                .and_then(Value::as_str)
                .unwrap_or(""),
        )?;
        let digest = wire::sha256_ref(&context);
        let assignment_id = format!("asg-{}", &wire::random_token("a")[2..18]);
        let run_id = format!("run-{}", &wire::random_token("r")[2..18]);
        let idempotency = request
            .get("idempotency_key")
            .and_then(Value::as_str)
            .map(str::to_string)
            .unwrap_or_else(|| format!("assign-{project}-{work_package}-{revision}"));
        self.write(|store| {
            store.conn.execute(
                "INSERT INTO node_assignments (assignment_id, idempotency_key, run_id, project_id,
                    work_package_id, work_package_revision, adapter_id, isolation_required,
                    workspace_json, scope_json, trigger, session_strategy, decision_timeout_ms,
                    context_digest, context_size, context_bytes, state, created_at_ms)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, ?15, ?16, 'queued', ?17)",
                params![
                    assignment_id, idempotency, run_id, project, work_package, revision as i64,
                    adapter, request.get("isolation_required").and_then(Value::as_str).unwrap_or("process"),
                    workspace.to_string(), scope.to_string(),
                    request.get("trigger").and_then(Value::as_str).unwrap_or("manual"),
                    request.get("session_strategy").and_then(Value::as_str).unwrap_or("per-attempt"),
                    request.get("decision_timeout_ms").and_then(Value::as_u64).unwrap_or(30_000) as i64,
                    digest, context.len() as i64, context, now_ms
                ],
            ).map_err(|err| {
                if err.to_string().contains("UNIQUE") {
                    GatewayError::conflict("BOD_NODE_IDEMPOTENCY_CONFLICT", "同一幂等键已存在")
                } else { map_store(err) }
            })?;
            Ok(json!({"assignment_id": assignment_id, "run_id": run_id, "state": "queued"}))
        })
    }

    fn cancel_assignment(
        &self,
        assignment_id: &str,
        reason: &str,
        now_ms: i64,
    ) -> WireResult<Value> {
        self.write(|store| {
            let row = store
                .conn
                .query_row(
                    "SELECT node_id, run_id FROM node_assignments WHERE assignment_id = ?1",
                    params![assignment_id],
                    |row| Ok((row.get::<_, Option<String>>(0)?, row.get::<_, String>(1)?)),
                )
                .optional()
                .map_err(map_store)?
                .ok_or_else(|| {
                    GatewayError::bad_request("BOD_NODE_CONTEXT_UNAVAILABLE", "Assignment 不存在")
                })?;
            let node_id = row.0.ok_or_else(|| {
                GatewayError::conflict("BOD_NODE_NOT_PAIRED", "Assignment 尚未分配")
            })?;
            let message = json!({
                "message": "Cancel",
                "request_id": format!("cancel-{assignment_id}"),
                "assignment_id": assignment_id,
                "run_id": row.1,
                "reason": reason.chars().take(256).collect::<String>()
            });
            store
                .conn
                .execute(
                    "INSERT INTO node_downlink (node_id, message, payload_json, created_at_ms)
                 VALUES (?1, 'Cancel', ?2, ?3)",
                    params![node_id, message.to_string(), now_ms],
                )
                .map_err(map_store)?;
            Ok(message)
        })
    }

    fn revoke_node(
        &self,
        node_id: &str,
        reason: &str,
        key_ids: Option<&[String]>,
        now_ms: i64,
    ) -> WireResult<Value> {
        self.write(|store| {
            if key_ids.is_none() {
                store.conn.execute("UPDATE nodes SET status = 'revoked' WHERE node_id = ?1", params![node_id]).map_err(map_store)?;
                store.conn.execute("UPDATE node_tokens SET revoked_at_ms = ?1 WHERE node_id = ?2 AND revoked_at_ms IS NULL", params![now_ms, node_id]).map_err(map_store)?;
            }
            if let Some(keys) = key_ids {
                for key in keys {
                    store.conn.execute(
                        "UPDATE node_keys SET state = 'revoked', ended_at_ms = ?1 WHERE node_id = ?2 AND key_id = ?3",
                        params![now_ms, node_id, key],
                    ).map_err(map_store)?;
                }
            }
            let message = if let Some(keys) = key_ids {
                json!({"message": "Revoke", "request_id": format!("revoke-{node_id}-{now_ms}"), "node_id": node_id, "reason": reason.chars().take(256).collect::<String>(), "key_ids": keys})
            } else {
                json!({"message": "Revoke", "request_id": format!("revoke-{node_id}-{now_ms}"), "node_id": node_id, "reason": reason.chars().take(256).collect::<String>()})
            };
            store.conn.execute(
                "INSERT INTO node_downlink (node_id, message, payload_json, created_at_ms)
                 VALUES (?1, 'Revoke', ?2, ?3)",
                params![node_id, message.to_string(), now_ms],
            ).map_err(map_store)?;
            Ok(message)
        })
    }

    fn list_intents(&self, run_id: Option<&str>) -> WireResult<Vec<Value>> {
        self.read(|store| {
            let sql = if run_id.is_some() {
                "SELECT intent_id, node_id, run_id, attempt, generation, request_event_id, request_digest,
                        state, decision, reason_code, allow_expires_at, created_at_ms, decided_at_ms
                 FROM node_intents WHERE run_id = ?1 ORDER BY created_at_ms"
            } else {
                "SELECT intent_id, node_id, run_id, attempt, generation, request_event_id, request_digest,
                        state, decision, reason_code, allow_expires_at, created_at_ms, decided_at_ms
                 FROM node_intents ORDER BY created_at_ms"
            };
            let mut stmt = store.conn.prepare(sql).map_err(map_store)?;
            let mapper = |row: &rusqlite::Row<'_>| Ok(json!({
                "intent_id": row.get::<_, String>(0)?,
                "node_id": row.get::<_, String>(1)?,
                "run_id": row.get::<_, String>(2)?,
                "attempt": row.get::<_, i64>(3)?,
                "generation": row.get::<_, i64>(4)?,
                "request_event_id": row.get::<_, String>(5)?,
                "request_digest": row.get::<_, String>(6)?,
                "state": row.get::<_, String>(7)?,
                "decision": row.get::<_, Option<String>>(8)?,
                "reason_code": row.get::<_, Option<String>>(9)?,
                "allow_expires_at": row.get::<_, Option<String>>(10)?,
                "created_at": now_time(row.get::<_, i64>(11)?),
                "decided_at": row.get::<_, Option<i64>>(12)?.map(now_time),
            }));
            let mut out = Vec::new();
            if let Some(run_id) = run_id {
                for item in stmt.query_map(params![run_id], mapper).map_err(map_store)? {
                    out.push(item.map_err(map_store)?);
                }
            } else {
                for item in stmt.query_map([], mapper).map_err(map_store)? {
                    out.push(item.map_err(map_store)?);
                }
            }
            Ok(out)
        })
    }

    fn decide_intent(
        &self,
        intent_id: &str,
        decision: &str,
        reason_code: &str,
        allow_expires_at: Option<&str>,
        now_ms: i64,
    ) -> WireResult<Value> {
        if !matches!(decision, "allow" | "deny") {
            return Err(GatewayError::bad_request(
                "BOD_NODE_AUTH_REJECTED",
                "裁定只能是 allow/deny",
            ));
        }
        if decision == "allow" && allow_expires_at.is_none() {
            return Err(GatewayError::bad_request(
                "BOD_NODE_AUTH_REJECTED",
                "allow 裁定必须带 allow_expires_at",
            ));
        }
        self.write(|store| {
            let row = store.conn.query_row(
                "SELECT node_id, run_id, attempt, generation, request_event_id, request_digest, state
                 FROM node_intents WHERE intent_id = ?1",
                params![intent_id],
                |row| Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?, row.get::<_, i64>(2)?, row.get::<_, i64>(3)?, row.get::<_, String>(4)?, row.get::<_, String>(5)?, row.get::<_, String>(6)?)),
            ).optional().map_err(map_store)?.ok_or_else(|| GatewayError::bad_request("BOD_NODE_AUTH_REJECTED", "意图不存在"))?;
            if row.6 != "pending" {
                return Err(GatewayError::conflict("BOD_NODE_IDEMPOTENCY_CONFLICT", "意图已裁定"));
            }
            store.conn.execute(
                "UPDATE node_intents SET state = 'decided', decision = ?1, reason_code = ?2,
                    allow_expires_at = ?3, decided_at_ms = ?4 WHERE intent_id = ?5",
                params![decision, reason_code, allow_expires_at, now_ms, intent_id],
            ).map_err(map_store)?;
            let mut payload = json!({
                "message": "IntentDecision",
                "request_id": format!("intent-req-{intent_id}"),
                "node_id": row.0,
                "run_id": row.1,
                "attempt": row.2,
                "generation": row.3,
                "intent_id": intent_id,
                "request_event_id": row.4,
                "request_digest": row.5,
                "decision": decision,
                "reason_code": reason_code,
                "decided_at": now_time(now_ms)
            });
            if let Some(expires) = allow_expires_at {
                payload["allow_expires_at"] = json!(expires);
            }
            store.conn.execute(
                "INSERT INTO node_downlink (node_id, message, payload_json, created_at_ms)
                 VALUES (?1, 'IntentDecision', ?2, ?3)",
                params![row.0, payload.to_string(), now_ms],
            ).map_err(map_store)?;
            Ok(payload)
        })
    }

    fn authenticate_device(&self, token: &str, now_ms: i64) -> WireResult<DeviceAuth> {
        self.read(|store| self.device_from_hash(store, &wire::token_hash(token), now_ms))
    }

    fn authenticate_run(&self, token: &str, now_ms: i64) -> WireResult<RunAuth> {
        self.read(|store| self.run_from_hash(store, &wire::token_hash(token), now_ms))
    }
}

impl StoreNodeGateway {
    #[allow(clippy::too_many_arguments)]
    fn record_intent(
        &self,
        store: &SqliteStore,
        node_id: &str,
        run_id: &str,
        attempt: u32,
        generation: u32,
        event_id: &str,
        payload: &Value,
        now_ms: i64,
    ) -> WireResult<Option<String>> {
        let action = payload.get("action").cloned().unwrap_or(Value::Null);
        let digest = wire::request_digest(&action)?;
        let intent_id = format!("intent-{}", &wire::random_token("i")[2..18]);
        let inserted = store.conn.execute(
            "INSERT OR IGNORE INTO node_intents (intent_id, node_id, run_id, attempt, generation,
                request_event_id, action_json, request_digest, state, created_at_ms)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, 'pending', ?9)",
            params![intent_id, node_id, run_id, attempt as i64, generation as i64, event_id, action.to_string(), digest, now_ms],
        ).map_err(map_store)?;
        Ok((inserted > 0).then_some(intent_id))
    }
}

fn text(value: &Value, field: &str) -> WireResult<String> {
    let mut current = value;
    for part in field.split('.') {
        current = current.get(part).ok_or_else(|| {
            GatewayError::bad_request("BOD_NODE_AUTH_REJECTED", format!("缺少字段 {field}"))
        })?;
    }
    current.as_str().map(str::to_string).ok_or_else(|| {
        GatewayError::bad_request("BOD_NODE_AUTH_REJECTED", format!("字段 {field} 不是字符串"))
    })
}

fn u32_value(value: &Value, field: &str) -> WireResult<u32> {
    u64_value(value, field).and_then(|value| {
        u32::try_from(value).map_err(|_| {
            GatewayError::bad_request("BOD_NODE_AUTH_REJECTED", format!("字段 {field} 超出 u32"))
        })
    })
}

fn u64_value(value: &Value, field: &str) -> WireResult<u64> {
    value.get(field).and_then(Value::as_u64).ok_or_else(|| {
        GatewayError::bad_request(
            "BOD_NODE_AUTH_REJECTED",
            format!("字段 {field} 不是非负整数"),
        )
    })
}

fn check_version(request: &Value) -> WireResult<()> {
    let protocol = request
        .get("protocol_version")
        .and_then(Value::as_str)
        .unwrap_or("");
    if protocol != PROTOCOL {
        return Err(GatewayError::bad_request(
            "BOD_NODE_PROTOCOL_INCOMPATIBLE",
            format!("协议 {protocol} 不兼容"),
        ));
    }
    let revision = request
        .get("contract_revision")
        .and_then(Value::as_u64)
        .unwrap_or(0);
    if revision < MIN_SUPPORTED_NODE_REVISION as u64 || revision > CONTRACT_REVISION as u64 {
        return Err(GatewayError::bad_request(
            "BOD_NODE_REVISION_UNSUPPORTED",
            format!(
                "修订号 {revision} 不在支持区间 [{MIN_SUPPORTED_NODE_REVISION}, {CONTRACT_REVISION}]"
            ),
        ));
    }
    Ok(())
}

fn pairing_status_json(
    request_id: &str,
    state: &str,
    node_id: Option<&str>,
    token: Option<(&str, &str)>,
    now_ms: i64,
) -> Value {
    let mut value = json!({
        "message": "PairingStatus",
        "request_id": request_id,
        "node_id": node_id.unwrap_or(""),
        "state": state,
        "server_time": now_time(now_ms)
    });
    if let Some((key_id, device_token)) = token {
        value["key_id"] = json!(key_id);
        value["device_token"] = json!(device_token);
        value["contract_revision"] = json!(CONTRACT_REVISION);
        value["heartbeat_interval_secs"] = json!(wire::DEFAULT_HEARTBEAT_SECS);
    }
    value
}

fn node_id_of(run: &RunAuth) -> &str {
    &run.node_id
}

fn write_atomic(path: &Path, bytes: &[u8]) -> WireResult<()> {
    let tmp = path.with_extension("tmp");
    std::fs::write(&tmp, bytes).map_err(|err| GatewayError::unavailable(err.to_string()))?;
    std::fs::rename(&tmp, path).map_err(|err| GatewayError::unavailable(err.to_string()))?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::node_gateway::{NodeGateway, batch_digest, event_digest, sha256_ref, token_hash};
    use base64::Engine as _;
    use ed25519_dalek::{Signer, SigningKey};

    fn gateway() -> (StoreNodeGateway, std::path::PathBuf) {
        let root = std::env::temp_dir().join(format!(
            "bod-node-gateway-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        std::fs::create_dir_all(root.join("cas")).unwrap();
        let store = SqliteStore::open(
            &root.join("bod.sqlite"),
            &crate::config::BodConfig::default(),
        )
        .unwrap();
        let port = std::sync::Arc::new(crate::store::read_port::StoreTrackingRead::new(store));
        (StoreNodeGateway::new(port, Some(root.join("cas"))), root)
    }

    fn signed_event(
        key: &SigningKey,
        run: &Value,
        sequence: u64,
        kind: &str,
        payload: Value,
    ) -> Value {
        let mut event = json!({
            "schema": "bod-execution/event/v1",
            "node_id": run["node_id"],
            "run_id": run["run_id"],
            "attempt": run["attempt"],
            "generation": run["generation"],
            "source_sequence": sequence,
            "event_id": format!("evt-test-{sequence}"),
            "kind": kind,
            "observed_at": "2026-12-11T00:00:00Z",
            "payload": payload,
            "key_id": "node-key-test"
        });
        event["payload_digest"] = json!(sha256_ref(
            &wire::canonical_object(&event["payload"]).unwrap()
        ));
        let digest = event_digest(&event).unwrap();
        let mut message = b"bod-execution/v1 event\n".to_vec();
        message.extend_from_slice(&hex_decode_for_test(digest.trim_start_matches("sha256:")));
        let signature = key.sign(&message);
        event["signature"] = json!(format!(
            "ed25519:{}",
            base64::engine::general_purpose::STANDARD.encode(signature.to_bytes())
        ));
        event
    }

    fn hex_decode_for_test(text: &str) -> [u8; 32] {
        let mut out = [0u8; 32];
        for (index, chunk) in text.as_bytes().chunks(2).take(32).enumerate() {
            let value = std::str::from_utf8(chunk).unwrap();
            out[index] = u8::from_str_radix(value, 16).unwrap();
        }
        out
    }

    fn signed_batch(key: &SigningKey, events: &[Value]) -> Value {
        let first = &events[0];
        let mut batch = json!({
            "message": "EventBatch",
            "request_id": "req-event-1",
            "node_id": first["node_id"],
            "run_id": first["run_id"],
            "attempt": first["attempt"],
            "generation": first["generation"],
            "key_id": "node-key-test",
            "from_sequence": first["source_sequence"],
            "to_sequence": events.last().unwrap()["source_sequence"],
            "events": events
        });
        let digest = batch_digest(&batch).unwrap();
        batch["batch_digest"] = json!(digest);
        let mut message = b"bod-execution/v1 batch\n".to_vec();
        message.extend_from_slice(&hex_decode_for_test(digest.trim_start_matches("sha256:")));
        let signature = key.sign(&message);
        batch["signature"] = json!(format!(
            "ed25519:{}",
            base64::engine::general_purpose::STANDARD.encode(signature.to_bytes())
        ));
        batch
    }

    #[test]
    fn pairing_register_claim_events_intent_and_upload_round_trip() {
        let (gateway, root) = gateway();
        let key = SigningKey::from_bytes(&[7u8; 32]);
        let public = format!(
            "ed25519:{}",
            base64::engine::general_purpose::STANDARD.encode(key.verifying_key().to_bytes())
        );
        let code = gateway.mint_pairing_code(600_000, 5, 1_000).unwrap()["code"]
            .as_str()
            .unwrap()
            .to_string();
        gateway
            .request_pairing(
                &json!({
                    "message": "PairingRequest",
                    "request_id": "pair-1",
                    "node_id": "node-test",
                    "node_version": "0.1.0",
                    "protocol_version": "bod-execution/v1",
                    "contract_revision": 1,
                    "platform": {"os": "linux", "arch": "x86_64"},
                    "key_id": "node-key-test",
                    "public_key": public,
                    "pairing_code": code
                }),
                2_000,
            )
            .unwrap();
        gateway
            .approve_pairing(
                "pair-1",
                "tester",
                &["proj-test".to_string()],
                "executor",
                3_000,
            )
            .unwrap();
        let status = gateway.pairing_status("pair-1", &code, 4_000).unwrap();
        let device_token = status["device_token"].as_str().unwrap().to_string();
        assert!(device_token.starts_with("boddev_"));
        let device = gateway.authenticate_device(&device_token, 4_000).unwrap();
        let register = gateway
            .register(
                &device,
                &json!({
                    "message": "Register",
                    "request_id": "reg-1",
                    "node_id": "node-test",
                    "node_version": "0.1.0",
                    "protocol_version": "bod-execution/v1",
                    "contract_revision": 2,
                    "max_concurrent_runs": 4,
                    "parallel_project_scope": "same-project",
                    "platform": {"os": "linux", "arch": "x86_64"},
                    "adapters": [{
                        "adapter_id": "workbuddy-acp",
                        "version": "0.1.0",
                        "protocol": "acp",
                        "capabilities": ["fs"],
                        "isolation_level": "process",
                        "evidence_level": "probed",
                        "platform": {"os": "linux", "arch": "x86_64"},
                        "session_strategies": ["per-attempt"]
                    }],
                    "key_id": "node-key-test",
                    "public_key": public,
                    "projects_offered": ["proj-test"]
                }),
                5_000,
            )
            .unwrap();
        assert_eq!(register["accepted"], true);
        assert_eq!(register["max_concurrent_runs"], 4);
        assert_eq!(register["parallel_project_scope"], "same-project");

        gateway
            .enqueue_assignment(
                &json!({
                    "project_id": "proj-test",
                    "work_package_id": "wp-1",
                    "work_package_revision": 1,
                    "adapter_id": "workbuddy-acp",
                    "workspace": {"base_revision": "abc", "path_hint": "svc"},
                    "scope": {"allowed_paths": ["svc/**"], "allowed_actions": ["file.write"]}
                }),
                6_000,
            )
            .unwrap();
        let device = gateway.authenticate_device(&device_token, 6_500).unwrap();
        let assignment = gateway
            .claim(&device, &json!({"message":"Claim","request_id":"claim-1","node_id":"node-test","project_ids":["proj-test"],"adapter_id":"workbuddy-acp"}), 7_000)
            .unwrap();
        assert_eq!(assignment["message"], "Assignment");
        let replay = gateway
            .claim(&device, &json!({"message":"Claim","request_id":"claim-1","node_id":"node-test","project_ids":["proj-test"],"adapter_id":"workbuddy-acp"}), 7_010)
            .unwrap();
        assert_eq!(replay["run_id"], assignment["run_id"]);
        gateway
            .enqueue_assignment(
                &json!({
                    "project_id": "proj-test",
                    "work_package_id": "wp-2",
                    "work_package_revision": 1,
                    "adapter_id": "workbuddy-acp",
                    "workspace": {"base_revision": "abc", "path_hint": "svc"},
                    "scope": {"allowed_paths": ["svc/**"], "allowed_actions": ["file.write"]}
                }),
                7_050,
            )
            .unwrap();
        let second = gateway
            .claim(&device, &json!({"message":"Claim","request_id":"claim-2","node_id":"node-test","project_ids":["proj-test"],"adapter_id":"workbuddy-acp"}), 7_100)
            .unwrap();
        assert_eq!(second["message"], "Assignment");
        assert_ne!(second["run_id"], assignment["run_id"]);
        let run_token = replay["run_token"].as_str().unwrap().to_string();
        assert!(run_token.starts_with("bodrun_"));
        let run = gateway.authenticate_run(&run_token, 7_000).unwrap();
        let context = gateway.context(&run, 1, 1).unwrap();
        assert_eq!(context.1, assignment["context"]["digest"]);

        let event = signed_event(
            &key,
            &json!({"node_id":"node-test","run_id":run.run_id,"attempt":1,"generation":1}),
            1,
            "intent.permission_request",
            json!({"action": {"type": "permission_request"}, "summary": "写文件"}),
        );
        let ack = gateway
            .ingest_events(&run, &signed_batch(&key, &[event]), 8_000)
            .unwrap();
        assert_eq!(ack["accepted_through"], 1);
        let intents = gateway.list_intents(Some(&run.run_id)).unwrap();
        assert_eq!(intents.len(), 1);
        let intent_id = intents[0]["intent_id"].as_str().unwrap();
        gateway
            .decide_intent(
                intent_id,
                "allow",
                "approved",
                Some("2026-12-11T01:00:00Z"),
                9_000,
            )
            .unwrap();
        let poll = gateway.poll("node-test", 0).unwrap();
        assert_eq!(poll["items"][0]["message"]["message"], "IntentDecision");

        let ticket = gateway
            .artifact_ticket(
                &run,
                &json!({
                    "message": "ArtifactTicketRequest",
                    "request_id": "ticket-1",
                    "node_id": "node-test",
                    "run_id": run.run_id,
                    "attempt": 1,
                    "generation": 1,
                    "name": "svc/report.txt",
                    "size": 2,
                    "sha256": sha256_ref(b"ok").trim_start_matches("sha256:")
                }),
                "https://example.invalid",
                10_000,
            )
            .unwrap();
        assert_eq!(ticket["method"], "PUT");
        gateway
            .store_upload(
                ticket["ticket_id"].as_str().unwrap(),
                ticket["upload_credential"].as_str().unwrap(),
                b"ok",
                10_000,
            )
            .unwrap();
        assert!(root.join("cas/node-artifacts").is_dir());
        let result = gateway
            .result(
                &run,
                &json!({
                    "message": "Result",
                    "request_id": "result-1",
                    "run_id": run.run_id,
                    "attempt": 1,
                    "generation": 1,
                    "status": "Completed",
                    "evidence_refs": []
                }),
                11_000,
            )
            .unwrap();
        assert_eq!(result["message"], "BatchAck");
        let _ = gateway;
        let _ = token_hash(&device_token);
        let _ = std::fs::remove_dir_all(root);
    }
}
