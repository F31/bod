-- v16 1.11①：持续观察委任与项目作用域 authority_epoch 绑定。
--
-- 委任本身是追加式对象；epoch 是登记时的授权世代快照，不能靠改委任行表达。
-- 管理换代后旧委任不得继续写观察，但历史观察与委任原行都保留。
CREATE TABLE IF NOT EXISTS observation_delegation_authority (
    delegation_id TEXT PRIMARY KEY CHECK(length(trim(delegation_id)) > 0),
    company_id TEXT NOT NULL CHECK(length(trim(company_id)) > 0),
    project_id TEXT NOT NULL CHECK(length(trim(project_id)) > 0),
    scope_key TEXT NOT NULL CHECK(length(trim(scope_key)) > 0),
    authority_epoch INTEGER NOT NULL CHECK(authority_epoch >= 0),
    recorded_at_ms INTEGER NOT NULL CHECK(recorded_at_ms >= 0),
    FOREIGN KEY (company_id, delegation_id)
        REFERENCES observation_delegations(company_id, delegation_id)
);
CREATE INDEX IF NOT EXISTS idx_observation_delegation_authority_scope
    ON observation_delegation_authority(company_id, scope_key, authority_epoch);

CREATE TRIGGER IF NOT EXISTS observation_delegation_authority_no_update
BEFORE UPDATE ON observation_delegation_authority
BEGIN
    SELECT RAISE(ABORT, 'observation delegation authority is append-only');
END;

CREATE TRIGGER IF NOT EXISTS observation_delegation_authority_no_delete
BEFORE DELETE ON observation_delegation_authority
BEGIN
    SELECT RAISE(ABORT, 'observation delegation authority is append-only');
END;

-- 回填既有委任：没有管理头指针时记 0，与新建路径一致。
INSERT OR IGNORE INTO observation_delegation_authority (
    delegation_id, company_id, project_id, scope_key, authority_epoch, recorded_at_ms
)
SELECT d.delegation_id, d.company_id, t.project_id,
       'project:' || t.project_id,
       COALESCE(h.authority_epoch, 0),
       d.created_at_ms
FROM observation_delegations d
JOIN delivery_tracking t
  ON t.company_id = d.company_id AND t.tracking_id = d.tracking_id
LEFT JOIN management_scope_heads h
  ON h.company_id = d.company_id AND h.scope_key = 'project:' || t.project_id;
