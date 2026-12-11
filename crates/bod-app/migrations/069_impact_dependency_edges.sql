-- PM02 依赖边事实源：显式登记「from 依赖 to」。
--
-- 边是追加式事实；预览按边反向扩散（谁依赖变化点）。只登记显式边，
-- 推测边仍留在纯逻辑层，不先落库以免把猜测当证据。
CREATE TABLE IF NOT EXISTS impact_dependency_edges (
    edge_id TEXT PRIMARY KEY CHECK(length(trim(edge_id)) > 0),
    company_id TEXT NOT NULL CHECK(length(trim(company_id)) > 0),
    project_id TEXT NOT NULL CHECK(length(trim(project_id)) > 0),
    from_revision TEXT NOT NULL CHECK(length(trim(from_revision)) > 0),
    to_revision TEXT NOT NULL CHECK(length(trim(to_revision)) > 0),
    kind TEXT NOT NULL CHECK(kind IN ('requires','implements','verifies','built_from','deployed_to')),
    scope TEXT NOT NULL DEFAULT '',
    basis TEXT NOT NULL CHECK(length(trim(basis)) > 0),
    correlation_id TEXT NOT NULL,
    decided_at TEXT NOT NULL,
    recorded_at_ms INTEGER NOT NULL,
    UNIQUE(company_id, project_id, from_revision, to_revision, kind)
);
CREATE INDEX IF NOT EXISTS idx_impact_dependency_edges_to
    ON impact_dependency_edges(company_id, project_id, to_revision, recorded_at_ms);

CREATE TRIGGER IF NOT EXISTS impact_dependency_edges_no_update
BEFORE UPDATE ON impact_dependency_edges
BEGIN
    SELECT RAISE(ABORT, 'impact dependency edge is append-only');
END;

CREATE TRIGGER IF NOT EXISTS impact_dependency_edges_no_delete
BEFORE DELETE ON impact_dependency_edges
BEGIN
    SELECT RAISE(ABORT, 'impact dependency edge is append-only');
END;
