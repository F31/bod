-- P6 2.10—2.16：执行节点接入点的持久状态（bod-execution/v1 修订号 1）。
-- 只在宿主单写连接内写入。设备/运行/上传凭据只存 SHA-256，不存原文。

CREATE TABLE IF NOT EXISTS node_pairing_codes (
    code_hash TEXT PRIMARY KEY,
    expires_at_ms INTEGER NOT NULL,
    max_attempts INTEGER NOT NULL,
    attempts INTEGER NOT NULL DEFAULT 0,
    created_at_ms INTEGER NOT NULL,
    CHECK (max_attempts >= 1 AND attempts >= 0)
);

CREATE TABLE IF NOT EXISTS node_pairings (
    request_id TEXT PRIMARY KEY,
    node_id TEXT NOT NULL,
    node_version TEXT NOT NULL,
    protocol_version TEXT NOT NULL,
    contract_revision INTEGER NOT NULL,
    platform_os TEXT NOT NULL,
    platform_arch TEXT NOT NULL,
    key_id TEXT NOT NULL,
    public_key TEXT NOT NULL,
    pairing_code_hash TEXT NOT NULL,
    state TEXT NOT NULL
        CHECK (state IN ('pending', 'approved', 'rejected', 'expired')),
    rejection_reason TEXT,
    device_token TEXT,
    created_at_ms INTEGER NOT NULL,
    expires_at_ms INTEGER NOT NULL,
    approved_at_ms INTEGER,
    approved_by TEXT,
    UNIQUE (node_id, key_id, pairing_code_hash)
);
CREATE INDEX IF NOT EXISTS idx_node_pairings_state
    ON node_pairings(state, created_at_ms);

CREATE TABLE IF NOT EXISTS nodes (
    node_id TEXT PRIMARY KEY,
    company_id TEXT NOT NULL,
    key_id TEXT NOT NULL,
    public_key TEXT NOT NULL,
    status TEXT NOT NULL CHECK (status IN ('active', 'revoked')),
    platform_os TEXT NOT NULL,
    platform_arch TEXT NOT NULL,
    node_version TEXT NOT NULL,
    approved_by TEXT NOT NULL,
    paired_at_ms INTEGER NOT NULL,
    last_seen_ms INTEGER NOT NULL,
    contract_revision INTEGER NOT NULL DEFAULT 1,
    max_concurrent_runs INTEGER NOT NULL DEFAULT 1,
    parallel_project_scope TEXT NOT NULL DEFAULT 'same-project'
);

CREATE TABLE IF NOT EXISTS node_keys (
    node_id TEXT NOT NULL,
    key_id TEXT NOT NULL,
    public_key TEXT NOT NULL,
    state TEXT NOT NULL CHECK (state IN ('active', 'retired', 'revoked')),
    created_at_ms INTEGER NOT NULL,
    ended_at_ms INTEGER,
    PRIMARY KEY (node_id, key_id)
);

CREATE TABLE IF NOT EXISTS node_tokens (
    token_hash TEXT PRIMARY KEY,
    node_id TEXT NOT NULL,
    kind TEXT NOT NULL CHECK (kind IN ('device', 'run', 'upload')),
    run_id TEXT,
    lease_id TEXT,
    attempt INTEGER,
    generation INTEGER,
    ticket_id TEXT,
    expires_at_ms INTEGER,
    created_at_ms INTEGER NOT NULL,
    revoked_at_ms INTEGER,
    used_at_ms INTEGER
);
CREATE INDEX IF NOT EXISTS idx_node_tokens_scope
    ON node_tokens(node_id, kind, run_id);

CREATE TABLE IF NOT EXISTS node_adapters (
    node_id TEXT NOT NULL,
    adapter_id TEXT NOT NULL,
    version TEXT NOT NULL,
    protocol TEXT NOT NULL,
    capabilities_json TEXT NOT NULL,
    isolation_level TEXT NOT NULL,
    evidence_level TEXT NOT NULL,
    platform_json TEXT NOT NULL,
    session_strategies_json TEXT NOT NULL,
    updated_at_ms INTEGER NOT NULL,
    PRIMARY KEY (node_id, adapter_id)
);

CREATE TABLE IF NOT EXISTS node_projects (
    node_id TEXT NOT NULL,
    project_id TEXT NOT NULL,
    role TEXT NOT NULL,
    granted_at_ms INTEGER NOT NULL,
    revoked_at_ms INTEGER,
    PRIMARY KEY (node_id, project_id, role)
);

CREATE TABLE IF NOT EXISTS node_assignments (
    assignment_id TEXT PRIMARY KEY,
    idempotency_key TEXT NOT NULL UNIQUE,
    run_id TEXT NOT NULL UNIQUE,
    project_id TEXT NOT NULL,
    work_package_id TEXT NOT NULL,
    work_package_revision INTEGER NOT NULL,
    adapter_id TEXT NOT NULL,
    isolation_required TEXT NOT NULL,
    workspace_json TEXT NOT NULL,
    scope_json TEXT NOT NULL,
    trigger TEXT NOT NULL,
    session_strategy TEXT NOT NULL,
    decision_timeout_ms INTEGER NOT NULL,
    context_digest TEXT NOT NULL,
    context_size INTEGER NOT NULL,
    context_bytes BLOB NOT NULL,
    state TEXT NOT NULL
        CHECK (state IN ('queued', 'assigned', 'completed', 'failed', 'cancelled', 'unknown')),
    node_id TEXT,
    attempt INTEGER NOT NULL DEFAULT 1,
    generation INTEGER NOT NULL DEFAULT 1,
    lease_id TEXT,
    lease_expires_at_ms INTEGER,
    accepted_through INTEGER NOT NULL DEFAULT 0,
    result_status TEXT,
    result_json TEXT,
    created_at_ms INTEGER NOT NULL,
    assigned_at_ms INTEGER,
    finished_at_ms INTEGER,
    CHECK (attempt >= 1 AND generation >= 1 AND accepted_through >= 0)
);
CREATE INDEX IF NOT EXISTS idx_node_assignments_claim
    ON node_assignments(state, project_id, adapter_id, created_at_ms);

CREATE TABLE IF NOT EXISTS node_events (
    node_id TEXT NOT NULL,
    run_id TEXT NOT NULL,
    attempt INTEGER NOT NULL,
    generation INTEGER NOT NULL,
    source_sequence INTEGER NOT NULL,
    event_id TEXT NOT NULL,
    kind TEXT NOT NULL,
    observed_at TEXT NOT NULL,
    payload_json TEXT NOT NULL,
    event_digest TEXT NOT NULL,
    signature TEXT NOT NULL,
    historical INTEGER NOT NULL DEFAULT 0,
    received_at_ms INTEGER NOT NULL,
    PRIMARY KEY (node_id, run_id, attempt, generation, source_sequence),
    UNIQUE (node_id, event_id)
);

CREATE TABLE IF NOT EXISTS node_requests (
    node_id TEXT NOT NULL,
    message TEXT NOT NULL,
    request_id TEXT NOT NULL,
    payload_digest TEXT NOT NULL,
    response_json TEXT NOT NULL,
    created_at_ms INTEGER NOT NULL,
    PRIMARY KEY (node_id, message, request_id)
);

CREATE TABLE IF NOT EXISTS node_intents (
    intent_id TEXT PRIMARY KEY,
    node_id TEXT NOT NULL,
    run_id TEXT NOT NULL,
    attempt INTEGER NOT NULL,
    generation INTEGER NOT NULL,
    request_event_id TEXT NOT NULL UNIQUE,
    action_json TEXT NOT NULL,
    request_digest TEXT NOT NULL,
    state TEXT NOT NULL CHECK (state IN ('pending', 'decided', 'timed_out')),
    decision TEXT CHECK (decision IN ('allow', 'deny')),
    reason_code TEXT,
    allow_expires_at TEXT,
    created_at_ms INTEGER NOT NULL,
    decided_at_ms INTEGER
);
CREATE INDEX IF NOT EXISTS idx_node_intents_pending
    ON node_intents(state, created_at_ms);

CREATE TABLE IF NOT EXISTS node_downlink (
    cursor INTEGER PRIMARY KEY AUTOINCREMENT,
    node_id TEXT NOT NULL,
    message TEXT NOT NULL,
    payload_json TEXT NOT NULL,
    created_at_ms INTEGER NOT NULL
);
CREATE INDEX IF NOT EXISTS idx_node_downlink_node
    ON node_downlink(node_id, cursor);

CREATE TABLE IF NOT EXISTS node_artifact_tickets (
    ticket_id TEXT PRIMARY KEY,
    node_id TEXT NOT NULL,
    run_id TEXT NOT NULL,
    attempt INTEGER NOT NULL,
    generation INTEGER NOT NULL,
    name TEXT NOT NULL,
    size INTEGER NOT NULL,
    sha256 TEXT NOT NULL,
    media_type TEXT,
    expires_at_ms INTEGER NOT NULL,
    used_at_ms INTEGER,
    created_at_ms INTEGER NOT NULL
);
