-- 切片 1 / ADR-0011：每个 Company 库的写宿主世代。
-- 锁文件在库外；本表回答「当前写者是哪一代」。Attempt fencing 仍用既有 token。
-- 一文件多公司不在范围内（design D1 / Open Question 2）：company_id 即打开该文件的公司。
-- CREATE TABLE/TRIGGER 均 IF NOT EXISTS，脚本可重放。
CREATE TABLE IF NOT EXISTS host_runtime (
    company_id TEXT PRIMARY KEY CHECK(length(trim(company_id)) > 0),
    epoch INTEGER NOT NULL CHECK(epoch >= 1),
    instance_id TEXT NOT NULL CHECK(length(trim(instance_id)) > 0),
    acquired_at_ms INTEGER NOT NULL
);
CREATE TRIGGER IF NOT EXISTS host_runtime_insert_epoch_one
BEFORE INSERT ON host_runtime
WHEN NEW.epoch <> 1
BEGIN SELECT RAISE(ABORT, 'host runtime first epoch must be 1'); END;
CREATE TRIGGER IF NOT EXISTS host_runtime_no_epoch_rollback
BEFORE UPDATE ON host_runtime
WHEN NEW.epoch <= OLD.epoch
BEGIN SELECT RAISE(ABORT, 'host runtime epoch cannot decrease'); END;
CREATE TRIGGER IF NOT EXISTS host_runtime_no_delete
BEFORE DELETE ON host_runtime
BEGIN SELECT RAISE(ABORT, 'host runtime row cannot be deleted'); END;
