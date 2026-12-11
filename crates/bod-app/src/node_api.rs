//! bod-execution/v1 的 HTTP 面（P6 2.10—2.16）。
//!
//! 路由表仍在 `host_handshake::ROUTES`：`/_bod/*` 只有一张分发表。
//! handler 只做：取 Bearer → 交给 `NodeGateway` 验令牌 → 解析 JSON → 调端口。
//! 不在本模块拼 SQL、不保存令牌、不把令牌写进错误文本。

use std::io::Write as _;
use std::time::Duration;

use serde_json::{Value, json};

use crate::http_router::{EndpointRequest, Reply, Request, RouteError};
use crate::node_gateway::{DeviceAuth, GatewayError, NodeGateway, RunAuth};

fn wall_clock_ms() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|value| value.as_millis() as i64)
        .unwrap_or(0)
}

fn gateway(
    state: &crate::host_handshake::HostServer,
) -> Result<&std::sync::Arc<dyn NodeGateway>, RouteError> {
    state
        .node_gateway()
        .ok_or_else(|| RouteError::new(401, "BOD_NODE_NOT_PAIRED").with_reason("节点接入点未装配"))
}

fn wire_error(status: u16, request_id: Option<&str>, code: &str, message: &str) -> Reply {
    Reply::json(
        status,
        json!({
            "message": "Error",
            "request_id": request_id.unwrap_or(""),
            "error": {"code": code, "message": message}
        }),
    )
}

fn from_gateway(err: GatewayError, request_id: Option<&str>) -> Reply {
    wire_error(err.status, request_id, err.code, &err.message)
}

fn body_value(request: &Request) -> Result<Value, Reply> {
    serde_json::from_str(&request.body).map_err(|err| {
        wire_error(
            400,
            None,
            "BOD_NODE_AUTH_REJECTED",
            &format!("请求体不是 JSON：{err}"),
        )
    })
}

fn body_request_id(body: &Value) -> Option<&str> {
    body.get("request_id").and_then(Value::as_str)
}

fn device(
    state: &crate::host_handshake::HostServer,
    request: &Request,
) -> Result<DeviceAuth, Reply> {
    let token = request.bearer_token().ok_or_else(|| {
        wire_error(
            401,
            None,
            "BOD_NODE_TOKEN_INVALID",
            "缺 Authorization Bearer",
        )
    })?;
    gateway(state)
        .map_err(|_| wire_error(401, None, "BOD_NODE_NOT_PAIRED", "节点接入点未装配"))?
        .authenticate_device(token, wall_clock_ms())
        .map_err(|err| from_gateway(err, None))
}

fn run(state: &crate::host_handshake::HostServer, request: &Request) -> Result<RunAuth, Reply> {
    let token = request.bearer_token().ok_or_else(|| {
        wire_error(
            401,
            None,
            "BOD_NODE_TOKEN_INVALID",
            "缺 Authorization Bearer",
        )
    })?;
    gateway(state)
        .map_err(|_| wire_error(401, None, "BOD_NODE_NOT_PAIRED", "节点接入点未装配"))?
        .authenticate_run(token, wall_clock_ms())
        .map_err(|err| from_gateway(err, None))
}

fn json_body_reply(
    state: &crate::host_handshake::HostServer,
    request: &Request,
    handle: impl FnOnce(&dyn NodeGateway, Value) -> Result<Value, GatewayError>,
) -> Result<Reply, RouteError> {
    let body = match body_value(request) {
        Ok(value) => value,
        Err(reply) => return Ok(reply),
    };
    let request_id = body_request_id(&body).map(str::to_string);
    let Some(gw) = state.node_gateway() else {
        return Ok(wire_error(
            401,
            request_id.as_deref(),
            "BOD_NODE_NOT_PAIRED",
            "节点接入点未装配",
        ));
    };
    match handle(gw.as_ref(), body) {
        Ok(value) => Ok(Reply::ok(value)),
        Err(err) => Ok(from_gateway(err, request_id.as_deref())),
    }
}

pub fn pairing_request(
    state: &crate::host_handshake::HostServer,
    endpoint: EndpointRequest,
) -> Result<Reply, RouteError> {
    json_body_reply(state, &endpoint.request, |gw, body| {
        gw.request_pairing(&body, wall_clock_ms())
    })
}

pub fn pairing_status(
    state: &crate::host_handshake::HostServer,
    endpoint: EndpointRequest,
) -> Result<Reply, RouteError> {
    let request_id = endpoint.param("request_id").unwrap_or("");
    let Some(code) = endpoint.request.bearer_token() else {
        return Ok(wire_error(
            401,
            Some(request_id),
            "BOD_NODE_TOKEN_INVALID",
            "缺配对码",
        ));
    };
    let Some(gw) = state.node_gateway() else {
        return Ok(wire_error(
            401,
            Some(request_id),
            "BOD_NODE_NOT_PAIRED",
            "节点接入点未装配",
        ));
    };
    match gw.pairing_status(request_id, code, wall_clock_ms()) {
        Ok(value) => Ok(Reply::ok(value)),
        Err(err) => Ok(from_gateway(err, Some(request_id))),
    }
}

pub fn register(
    state: &crate::host_handshake::HostServer,
    endpoint: EndpointRequest,
) -> Result<Reply, RouteError> {
    let device = match device(state, &endpoint.request) {
        Ok(value) => value,
        Err(reply) => return Ok(reply),
    };
    let body = match body_value(&endpoint.request) {
        Ok(value) => value,
        Err(reply) => return Ok(reply),
    };
    let request_id = body_request_id(&body).map(str::to_string);
    match gateway(state)?.register(&device, &body, wall_clock_ms()) {
        Ok(value) => Ok(Reply::ok(value)),
        Err(err) => Ok(from_gateway(err, request_id.as_deref())),
    }
}

pub fn claim(
    state: &crate::host_handshake::HostServer,
    endpoint: EndpointRequest,
) -> Result<Reply, RouteError> {
    let device = match device(state, &endpoint.request) {
        Ok(value) => value,
        Err(reply) => return Ok(reply),
    };
    let body = match body_value(&endpoint.request) {
        Ok(value) => value,
        Err(reply) => return Ok(reply),
    };
    let request_id = body_request_id(&body).map(str::to_string);
    match gateway(state)?.claim(&device, &body, wall_clock_ms()) {
        Ok(value) => Ok(Reply::ok(value)),
        Err(err) => Ok(from_gateway(err, request_id.as_deref())),
    }
}

pub fn renew(
    state: &crate::host_handshake::HostServer,
    endpoint: EndpointRequest,
) -> Result<Reply, RouteError> {
    let run = match run(state, &endpoint.request) {
        Ok(value) => value,
        Err(reply) => return Ok(reply),
    };
    let body = match body_value(&endpoint.request) {
        Ok(value) => value,
        Err(reply) => return Ok(reply),
    };
    let request_id = body_request_id(&body).map(str::to_string);
    match gateway(state)?.renew(&run, &body, wall_clock_ms()) {
        Ok(value) => Ok(Reply::ok(value)),
        Err(err) => Ok(from_gateway(err, request_id.as_deref())),
    }
}

pub fn events(
    state: &crate::host_handshake::HostServer,
    endpoint: EndpointRequest,
) -> Result<Reply, RouteError> {
    if endpoint.request.body.len() > 1024 * 1024 {
        return Ok(wire_error(
            413,
            None,
            "BOD_NODE_PAYLOAD_TOO_LARGE",
            "事件批次超过 1 MiB",
        ));
    }
    let run = match run(state, &endpoint.request) {
        Ok(value) => value,
        Err(reply) => return Ok(reply),
    };
    let body = match body_value(&endpoint.request) {
        Ok(value) => value,
        Err(reply) => return Ok(reply),
    };
    let request_id = body_request_id(&body).map(str::to_string);
    match gateway(state)?.ingest_events(&run, &body, wall_clock_ms()) {
        Ok(value) => Ok(Reply::ok(value)),
        Err(err) => Ok(from_gateway(err, request_id.as_deref())),
    }
}

pub fn artifact_ticket(
    state: &crate::host_handshake::HostServer,
    endpoint: EndpointRequest,
) -> Result<Reply, RouteError> {
    let run = match run(state, &endpoint.request) {
        Ok(value) => value,
        Err(reply) => return Ok(reply),
    };
    let body = match body_value(&endpoint.request) {
        Ok(value) => value,
        Err(reply) => return Ok(reply),
    };
    let request_id = body_request_id(&body).map(str::to_string);
    let base = state.node_public_url().to_string();
    match gateway(state)?.artifact_ticket(&run, &body, &base, wall_clock_ms()) {
        Ok(value) => Ok(Reply::ok(value)),
        Err(err) => Ok(from_gateway(err, request_id.as_deref())),
    }
}

pub fn artifact_upload(
    state: &crate::host_handshake::HostServer,
    endpoint: EndpointRequest,
) -> Result<Reply, RouteError> {
    let Some(ticket_id) = endpoint.param("ticket_id") else {
        return Ok(wire_error(
            400,
            None,
            "BOD_NODE_TOKEN_INVALID",
            "缺 ticket_id",
        ));
    };
    let Some(token) = endpoint.request.bearer_token() else {
        return Ok(wire_error(
            401,
            None,
            "BOD_NODE_TOKEN_INVALID",
            "缺上传凭据",
        ));
    };
    if endpoint.request.body_bytes.len() > crate::node_gateway::MAX_ARTIFACT_BYTES as usize {
        return Ok(wire_error(
            413,
            None,
            "BOD_NODE_PAYLOAD_TOO_LARGE",
            "上传超过制品上限",
        ));
    }
    match gateway(state)?.store_upload(
        ticket_id,
        token,
        &endpoint.request.body_bytes,
        wall_clock_ms(),
    ) {
        Ok(()) => Ok(Reply::ok(json!({"ok": true}))),
        Err(err) => Ok(from_gateway(err, None)),
    }
}

pub fn context(
    state: &crate::host_handshake::HostServer,
    endpoint: EndpointRequest,
) -> Result<Reply, RouteError> {
    let run = match run(state, &endpoint.request) {
        Ok(value) => value,
        Err(reply) => return Ok(reply),
    };
    let run_id = endpoint.param("run_id").unwrap_or("");
    if run_id != run.run_id {
        return Ok(wire_error(
            403,
            None,
            "BOD_NODE_CONTEXT_UNAVAILABLE",
            "上下文不属于此运行",
        ));
    }
    let attempt = endpoint
        .request
        .query_param("attempt")
        .and_then(|value| value.parse().ok())
        .unwrap_or(0);
    let generation = endpoint
        .request
        .query_param("generation")
        .and_then(|value| value.parse().ok())
        .unwrap_or(0);
    match gateway(state)?.context(&run, attempt, generation) {
        Ok((bytes, digest)) => Ok(Reply::bytes(
            200,
            "application/octet-stream",
            vec![("Bod-Content-Digest", digest)],
            bytes,
        )),
        Err(err) => Ok(from_gateway(err, None)),
    }
}

pub fn result(
    state: &crate::host_handshake::HostServer,
    endpoint: EndpointRequest,
) -> Result<Reply, RouteError> {
    let run = match run(state, &endpoint.request) {
        Ok(value) => value,
        Err(reply) => return Ok(reply),
    };
    let body = match body_value(&endpoint.request) {
        Ok(value) => value,
        Err(reply) => return Ok(reply),
    };
    let request_id = body_request_id(&body).map(str::to_string);
    match gateway(state)?.result(&run, &body, wall_clock_ms()) {
        Ok(value) => Ok(Reply::ok(value)),
        Err(err) => Ok(from_gateway(err, request_id.as_deref())),
    }
}

pub fn rotate_key(
    state: &crate::host_handshake::HostServer,
    endpoint: EndpointRequest,
) -> Result<Reply, RouteError> {
    let device = match device(state, &endpoint.request) {
        Ok(value) => value,
        Err(reply) => return Ok(reply),
    };
    let body = match body_value(&endpoint.request) {
        Ok(value) => value,
        Err(reply) => return Ok(reply),
    };
    let request_id = body_request_id(&body).map(str::to_string);
    match gateway(state)?.rotate_key(&device, &body, wall_clock_ms()) {
        Ok(value) => Ok(Reply::ok(value)),
        Err(err) => Ok(from_gateway(err, request_id.as_deref())),
    }
}

pub fn poll(
    state: &crate::host_handshake::HostServer,
    endpoint: EndpointRequest,
) -> Result<Reply, RouteError> {
    let device = match device(state, &endpoint.request) {
        Ok(value) => value,
        Err(reply) => return Ok(reply),
    };
    let cursor = endpoint
        .request
        .query_param("cursor")
        .and_then(|value| value.parse().ok())
        .unwrap_or(0);
    match gateway(state)?.poll(&device.node_id, cursor) {
        Ok(value) => Ok(Reply::ok(value)),
        Err(err) => Ok(from_gateway(err, None)),
    }
}

pub fn stream(
    state: &crate::host_handshake::HostServer,
    endpoint: EndpointRequest,
) -> Result<Reply, RouteError> {
    let device = match device(state, &endpoint.request) {
        Ok(value) => value,
        Err(reply) => return Ok(reply),
    };
    let Some(gw) = state.node_gateway().cloned() else {
        return Ok(wire_error(
            401,
            None,
            "BOD_NODE_NOT_PAIRED",
            "节点接入点未装配",
        ));
    };
    let mut cursor = endpoint
        .request
        .query_param("cursor")
        .and_then(|value| value.parse().ok())
        .unwrap_or(0);
    let node_id = device.node_id.clone();
    Ok(Reply::upgrade(Box::new(move |mut stream| {
        let _ = stream.write_all(b"HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nCache-Control: no-cache\r\nConnection: keep-alive\r\n\r\n");
        loop {
            match gw.downlink_after(&node_id, cursor) {
                Ok(items) if !items.is_empty() => {
                    for item in items {
                        let at = item.get("cursor").and_then(Value::as_u64).unwrap_or(cursor);
                        let message = item.get("message").cloned().unwrap_or(Value::Null);
                        let name = message
                            .get("message")
                            .and_then(Value::as_str)
                            .unwrap_or("message");
                        cursor = cursor.max(at);
                        let frame = format!("id: {cursor}\nevent: {name}\ndata: {message}\n\n");
                        if stream.write_all(frame.as_bytes()).is_err() {
                            return;
                        }
                    }
                    let _ = stream.flush();
                }
                Ok(_) => std::thread::sleep(Duration::from_millis(250)),
                Err(_) => return,
            }
        }
    })))
}

pub fn mint_pairing_code(
    state: &crate::host_handshake::HostServer,
    endpoint: EndpointRequest,
) -> Result<Reply, RouteError> {
    let body = serde_json::from_str::<Value>(&endpoint.request.body).unwrap_or_else(|_| json!({}));
    let ttl = body
        .get("expires_in_ms")
        .and_then(Value::as_i64)
        .unwrap_or(600_000);
    let attempts = body
        .get("max_attempts")
        .and_then(Value::as_u64)
        .unwrap_or(5) as u32;
    match gateway(state)?.mint_pairing_code(ttl, attempts, wall_clock_ms()) {
        Ok(value) => Ok(Reply::ok(value)),
        Err(err) => Ok(from_gateway(err, None)),
    }
}

pub fn list_pairings(
    state: &crate::host_handshake::HostServer,
    _endpoint: EndpointRequest,
) -> Result<Reply, RouteError> {
    match gateway(state)?.list_pairings(wall_clock_ms()) {
        Ok(value) => Ok(Reply::ok(json!({"items": value}))),
        Err(err) => Ok(from_gateway(err, None)),
    }
}

pub fn approve_pairing(
    state: &crate::host_handshake::HostServer,
    endpoint: EndpointRequest,
) -> Result<Reply, RouteError> {
    let request_id = endpoint.param("request_id").unwrap_or("");
    let body = serde_json::from_str::<Value>(&endpoint.request.body).unwrap_or_else(|_| json!({}));
    let projects = body
        .get("project_ids")
        .and_then(Value::as_array)
        .map(|items| {
            items
                .iter()
                .filter_map(Value::as_str)
                .map(str::to_string)
                .collect::<Vec<_>>()
        })
        .unwrap_or_default();
    let role = body
        .get("role")
        .and_then(Value::as_str)
        .unwrap_or("executor");
    let approved_by = state
        .delivery_actor()
        .map(|actor| actor.principal.id.as_str().to_string())
        .or_else(crate::host_handshake::local_principal_id)
        .unwrap_or_else(|| "local-user".to_string());
    match gateway(state)?.approve_pairing(
        request_id,
        &approved_by,
        &projects,
        role,
        wall_clock_ms(),
    ) {
        Ok(value) => Ok(Reply::ok(value)),
        Err(err) => Ok(from_gateway(err, Some(request_id))),
    }
}

pub fn reject_pairing(
    state: &crate::host_handshake::HostServer,
    endpoint: EndpointRequest,
) -> Result<Reply, RouteError> {
    let request_id = endpoint.param("request_id").unwrap_or("");
    let body = serde_json::from_str::<Value>(&endpoint.request.body).unwrap_or_else(|_| json!({}));
    let reason = body
        .get("reason")
        .and_then(Value::as_str)
        .unwrap_or("rejected");
    match gateway(state)?.reject_pairing(request_id, reason, wall_clock_ms()) {
        Ok(value) => Ok(Reply::ok(value)),
        Err(err) => Ok(from_gateway(err, Some(request_id))),
    }
}

pub fn enqueue_assignment(
    state: &crate::host_handshake::HostServer,
    endpoint: EndpointRequest,
) -> Result<Reply, RouteError> {
    json_body_reply(state, &endpoint.request, |gw, body| {
        gw.enqueue_assignment(&body, wall_clock_ms())
    })
}

pub fn cancel_assignment(
    state: &crate::host_handshake::HostServer,
    endpoint: EndpointRequest,
) -> Result<Reply, RouteError> {
    let assignment_id = endpoint.param("assignment_id").unwrap_or("");
    let body = serde_json::from_str::<Value>(&endpoint.request.body).unwrap_or_else(|_| json!({}));
    let reason = body
        .get("reason")
        .and_then(Value::as_str)
        .unwrap_or("cancelled");
    match gateway(state)?.cancel_assignment(assignment_id, reason, wall_clock_ms()) {
        Ok(value) => Ok(Reply::ok(value)),
        Err(err) => Ok(from_gateway(err, None)),
    }
}

pub fn revoke_node(
    state: &crate::host_handshake::HostServer,
    endpoint: EndpointRequest,
) -> Result<Reply, RouteError> {
    let node_id = endpoint.param("node_id").unwrap_or("");
    let body = serde_json::from_str::<Value>(&endpoint.request.body).unwrap_or_else(|_| json!({}));
    let reason = body
        .get("reason")
        .and_then(Value::as_str)
        .unwrap_or("revoked");
    let key_ids = body.get("key_ids").and_then(Value::as_array).map(|items| {
        items
            .iter()
            .filter_map(Value::as_str)
            .map(str::to_string)
            .collect::<Vec<_>>()
    });
    match gateway(state)?.revoke_node(node_id, reason, key_ids.as_deref(), wall_clock_ms()) {
        Ok(value) => Ok(Reply::ok(value)),
        Err(err) => Ok(from_gateway(err, None)),
    }
}

pub fn list_intents(
    state: &crate::host_handshake::HostServer,
    endpoint: EndpointRequest,
) -> Result<Reply, RouteError> {
    let run_id = endpoint.request.query_param("run_id");
    match gateway(state)?.list_intents(run_id) {
        Ok(value) => Ok(Reply::ok(json!({"items": value}))),
        Err(err) => Ok(from_gateway(err, None)),
    }
}

pub fn decide_intent(
    state: &crate::host_handshake::HostServer,
    endpoint: EndpointRequest,
) -> Result<Reply, RouteError> {
    let intent_id = endpoint.param("intent_id").unwrap_or("");
    let body = serde_json::from_str::<Value>(&endpoint.request.body).unwrap_or_else(|_| json!({}));
    let decision = body
        .get("decision")
        .and_then(Value::as_str)
        .unwrap_or("deny");
    let reason = body
        .get("reason_code")
        .and_then(Value::as_str)
        .unwrap_or("denied_by_user");
    let allow = body.get("allow_expires_at").and_then(Value::as_str);
    match gateway(state)?.decide_intent(intent_id, decision, reason, allow, wall_clock_ms()) {
        Ok(value) => Ok(Reply::ok(value)),
        Err(err) => Ok(from_gateway(err, Some(intent_id))),
    }
}

// ---------------------------------------------------------------------------
// OpenAPI：直接引用机器可读契约，不在这里手写第二份字段表。
// ---------------------------------------------------------------------------

pub fn schema(name: &'static str) -> serde_json::Value {
    let control: Value = serde_json::from_str(include_str!(
        "../../../docs/contracts/bod-execution-v1/schema/control-plane.schema.json"
    ))
    .expect("控制面契约 schema 必须可解析");
    let event: Value = serde_json::from_str(include_str!(
        "../../../docs/contracts/bod-execution-v1/schema/event.schema.json"
    ))
    .expect("事件契约 schema 必须可解析");
    let mut defs = control
        .get("$defs")
        .and_then(Value::as_object)
        .cloned()
        .unwrap_or_default();
    if let Some(event_defs) = event.get("$defs").and_then(Value::as_object) {
        for (key, value) in event_defs {
            defs.insert(key.clone(), value.clone());
        }
    }
    defs.insert("Event".to_string(), event.clone());
    let mut root = defs
        .get(name)
        .cloned()
        .unwrap_or_else(|| json!({"type": "object"}));
    rewrite_event_ref(&mut root);
    let mut used = std::collections::BTreeSet::new();
    collect_def_refs(&root, &mut used);
    let mut pending: Vec<String> = used.iter().cloned().collect();
    while let Some(next) = pending.pop() {
        if let Some(definition) = defs.get(&next).cloned() {
            let mut extra = std::collections::BTreeSet::new();
            collect_def_refs(&definition, &mut extra);
            for item in extra {
                if used.insert(item.clone()) {
                    pending.push(item);
                }
            }
        }
    }
    let minimal: serde_json::Map<String, Value> = used
        .into_iter()
        .filter_map(|key| defs.get(&key).cloned().map(|value| (key, value)))
        .collect();
    if let Some(object) = root.as_object_mut() {
        object.remove("$id");
        object.remove("$schema");
        if !minimal.is_empty() {
            object.insert("$defs".to_string(), Value::Object(minimal));
        }
    }
    normalize_schema(&mut root);
    root
}

/// OpenAPI 生成器要求每个叶子有 `type`；契约里的 `{"const":"..."}` 语义明确，
/// 但客户端类型生成需要 `type` 才能落到字面量联合。只补类型，不改变 const。
fn normalize_schema(value: &mut Value) {
    match value {
        Value::Object(map) => {
            if !map.contains_key("type")
                && let Some(constant) = map.get("const")
            {
                let kind = match constant {
                    Value::String(_) => Some("string"),
                    Value::Bool(_) => Some("boolean"),
                    Value::Number(number) if number.is_i64() || number.is_u64() => Some("integer"),
                    _ => None,
                };
                if let Some(kind) = kind {
                    map.insert("type".to_string(), json!(kind));
                }
            }
            if map.get("type").and_then(Value::as_str) == Some("object")
                && !map.contains_key("properties")
                && !map.contains_key("additionalProperties")
                && !map.contains_key("oneOf")
                && !map.contains_key("anyOf")
                && !map.contains_key("allOf")
            {
                map.insert("additionalProperties".to_string(), json!(true));
            }
            for nested in map.values_mut() {
                normalize_schema(nested);
            }
        }
        Value::Array(items) => {
            for nested in items {
                normalize_schema(nested);
            }
        }
        _ => {}
    }
}

fn collect_def_refs(value: &Value, used: &mut std::collections::BTreeSet<String>) {
    match value {
        Value::Object(map) => {
            if let Some(target) = map.get("$ref").and_then(Value::as_str)
                && let Some(name) = target.strip_prefix("#/$defs/")
            {
                used.insert(name.to_string());
            }
            for nested in map.values() {
                collect_def_refs(nested, used);
            }
        }
        Value::Array(items) => {
            for nested in items {
                collect_def_refs(nested, used);
            }
        }
        _ => {}
    }
}

fn rewrite_event_ref(value: &mut Value) {
    match value {
        Value::Object(map) => {
            if map.get("$ref").and_then(Value::as_str) == Some("event.schema.json") {
                map.insert("$ref".to_string(), json!("#/$defs/Event"));
            }
            for nested in map.values_mut() {
                rewrite_event_ref(nested);
            }
        }
        Value::Array(items) => {
            for nested in items {
                rewrite_event_ref(nested);
            }
        }
        _ => {}
    }
}
