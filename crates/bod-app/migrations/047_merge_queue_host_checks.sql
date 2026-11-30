-- 已核对合并树的认领项上的宿主编译/测试命令证据。不构成接受或 ref 更新。
CREATE TABLE IF NOT EXISTS merge_queue_host_checks (
    company_id TEXT NOT NULL,
    request_id TEXT NOT NULL,
    queue_version INTEGER NOT NULL CHECK(queue_version > 1),
    merge_commit TEXT NOT NULL CHECK(length(merge_commit) IN (40,64) AND merge_commit NOT GLOB '*[^0-9a-f]*'),
    command_digest TEXT NOT NULL CHECK(length(command_digest)=64 AND command_digest NOT GLOB '*[^0-9a-f]*'),
    result_digest TEXT NOT NULL CHECK(length(result_digest)=64 AND result_digest NOT GLOB '*[^0-9a-f]*'),
    PRIMARY KEY(company_id, request_id, queue_version),
    FOREIGN KEY(company_id, request_id) REFERENCES merge_queue_items(company_id, request_id)
);
CREATE TRIGGER IF NOT EXISTS merge_queue_host_check_guard BEFORE INSERT ON merge_queue_host_checks
WHEN NOT EXISTS (
    SELECT 1 FROM merge_queue_tree_checks t
    JOIN merge_queue_items q
      ON q.company_id=t.company_id AND q.request_id=t.request_id AND q.version=t.queue_version
    JOIN merge_repository_bindings b
      ON b.company_id=q.company_id AND b.request_id=q.request_id
    WHERE t.company_id=NEW.company_id AND t.request_id=NEW.request_id AND t.queue_version=NEW.queue_version
      AND t.merge_commit=NEW.merge_commit
      AND q.state='verifying'
)
BEGIN SELECT RAISE(ABORT, 'invalid host check'); END;
CREATE TRIGGER IF NOT EXISTS merge_queue_host_checks_no_update BEFORE UPDATE ON merge_queue_host_checks
BEGIN SELECT RAISE(ABORT, 'immutable host check'); END;
CREATE TRIGGER IF NOT EXISTS merge_queue_host_checks_no_delete BEFORE DELETE ON merge_queue_host_checks
BEGIN SELECT RAISE(ABORT, 'immutable host check'); END;
-- SQLite REPLACE 不触发 UPDATE；必须在 INSERT 前挡住覆盖。
CREATE TRIGGER IF NOT EXISTS merge_queue_host_checks_no_replace BEFORE INSERT ON merge_queue_host_checks
WHEN EXISTS (
    SELECT 1 FROM merge_queue_host_checks h
    WHERE h.company_id=NEW.company_id AND h.request_id=NEW.request_id AND h.queue_version=NEW.queue_version
)
BEGIN SELECT RAISE(ABORT, 'cannot replace host check'); END;
