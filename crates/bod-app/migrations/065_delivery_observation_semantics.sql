-- 观察证据的内容语义（v16 2.6）。独立于来源渠道：
-- source_kind 回答「从哪条渠道来」，content_kind 回答「这条证据证明了什么」。
-- 单独建侧表而不是给 016 加列：open 会重放全部迁移，ALTER TABLE ADD COLUMN 不幂等。
CREATE TABLE IF NOT EXISTS delivery_observation_semantics (
    observation_id TEXT PRIMARY KEY,
    company_id TEXT NOT NULL,
    content_kind TEXT NOT NULL CHECK (content_kind IN (
        'execution-report',
        'test-result',
        'customer-environment-observation',
        'customer-signoff'
    )),
    recorded_at_ms INTEGER NOT NULL,
    FOREIGN KEY (observation_id) REFERENCES delivery_observations(observation_id)
);
CREATE INDEX IF NOT EXISTS idx_delivery_observation_semantics_kind
    ON delivery_observation_semantics(company_id, content_kind);

-- 内容语义是历史：登记后不改写、不删除。
CREATE TRIGGER IF NOT EXISTS delivery_observation_semantics_no_update
BEFORE UPDATE ON delivery_observation_semantics
BEGIN
    SELECT RAISE(ABORT, 'delivery observation semantics are append-only');
END;
CREATE TRIGGER IF NOT EXISTS delivery_observation_semantics_no_delete
BEFORE DELETE ON delivery_observation_semantics
BEGIN
    SELECT RAISE(ABORT, 'delivery observation semantics are append-only');
END;
