-- v16 1.5③：备份保留期登记。
--
-- `backups` 是快照事实；保留期是公司管理者的声明。单独一张表，副本不会因为
-- 改保留期而改写备份本身。保留期只登记一次；改期需要新的决定流程（本切片拒绝）。
CREATE TABLE IF NOT EXISTS backup_retention (
    backup_id TEXT PRIMARY KEY,
    company_id TEXT NOT NULL CHECK(length(trim(company_id)) > 0),
    retain_until_ms INTEGER NOT NULL CHECK(retain_until_ms >= 0),
    registered_by TEXT NOT NULL CHECK(length(trim(registered_by)) > 0),
    correlation_id TEXT NOT NULL,
    decided_at TEXT NOT NULL,
    recorded_at_ms INTEGER NOT NULL,
    FOREIGN KEY (backup_id) REFERENCES backups(backup_id)
);
CREATE INDEX IF NOT EXISTS idx_backup_retention_company
    ON backup_retention(company_id, retain_until_ms);
CREATE TRIGGER IF NOT EXISTS backup_retention_no_update
BEFORE UPDATE ON backup_retention
BEGIN
    SELECT RAISE(ABORT, 'backup retention is append-only');
END;
CREATE TRIGGER IF NOT EXISTS backup_retention_no_delete
BEFORE DELETE ON backup_retention
BEGIN
    SELECT RAISE(ABORT, 'backup retention is append-only');
END;
