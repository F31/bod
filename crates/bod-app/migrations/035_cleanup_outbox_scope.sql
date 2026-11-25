-- 只从持久清理请求和同公司目标推导项目；无对象事实时不猜项目。
CREATE VIEW IF NOT EXISTS cleanup_project_facts AS
SELECT c.request_id, c.company_id, c.target_id AS project_id
FROM cleanup_requests c
WHERE c.target_kind = 'project' AND EXISTS (
    SELECT 1 FROM issues i WHERE i.company_id = c.company_id AND i.project_id = c.target_id)
UNION ALL
SELECT c.request_id, c.company_id, i.project_id
FROM cleanup_requests c JOIN issues i ON i.uid = c.target_id AND i.company_id = c.company_id
WHERE c.target_kind = 'issue' AND i.project_id IS NOT NULL AND length(trim(i.project_id)) > 0
UNION ALL
SELECT c.request_id, c.company_id, a.project_id
FROM cleanup_requests c JOIN artifacts a ON a.uid = c.target_id AND a.company_id = c.company_id
WHERE c.target_kind = 'artifact' AND length(trim(a.project_id)) > 0
UNION ALL
SELECT c.request_id, c.company_id, i.project_id
FROM cleanup_requests c JOIN runs r ON r.uid = c.target_id AND r.company_id = c.company_id
JOIN issues i ON i.uid = r.issue_uid AND i.company_id = c.company_id
WHERE c.target_kind = 'run' AND i.project_id IS NOT NULL AND length(trim(i.project_id)) > 0;

CREATE TABLE IF NOT EXISTS cleanup_outbox_scopes (
    event_or_command_id TEXT NOT NULL,
    destination_id TEXT NOT NULL CHECK (destination_id = 'cleanup'),
    company_id TEXT NOT NULL,
    project_id TEXT NOT NULL CHECK (length(trim(project_id)) > 0),
    request_id TEXT NOT NULL UNIQUE,
    PRIMARY KEY (event_or_command_id, destination_id),
    FOREIGN KEY (event_or_command_id, destination_id)
        REFERENCES outbox_deliveries(event_or_command_id, destination_id),
    FOREIGN KEY (request_id) REFERENCES cleanup_requests(request_id)
);

CREATE TRIGGER IF NOT EXISTS cleanup_outbox_scopes_validate
BEFORE INSERT ON cleanup_outbox_scopes
WHEN NOT EXISTS (
    SELECT 1 FROM outbox_deliveries o
    JOIN cleanup_requests c ON c.request_id = NEW.request_id AND c.company_id = NEW.company_id
    JOIN cleanup_project_facts f ON f.request_id = c.request_id AND f.company_id = c.company_id
      AND f.project_id = NEW.project_id
    WHERE o.event_or_command_id = NEW.event_or_command_id AND o.event_or_command_id = c.request_id
      AND o.destination_id = NEW.destination_id AND o.company_id = NEW.company_id
      AND o.queue_key = 'cleanup:' || c.target_kind || ':' || c.target_id
      AND o.request_digest = c.target_kind || ':' || c.target_id || '|' || c.request_id
)
BEGIN SELECT RAISE(ABORT, 'cleanup outbox scope inconsistent'); END;
CREATE TRIGGER IF NOT EXISTS cleanup_outbox_scopes_no_update
BEFORE UPDATE ON cleanup_outbox_scopes BEGIN
    SELECT RAISE(ABORT, 'cleanup outbox scope is immutable'); END;
CREATE TRIGGER IF NOT EXISTS cleanup_outbox_scopes_no_delete
BEFORE DELETE ON cleanup_outbox_scopes BEGIN
    SELECT RAISE(ABORT, 'cleanup outbox scope is immutable'); END;
