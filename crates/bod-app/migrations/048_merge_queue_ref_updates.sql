-- 已核对宿主命令的认领项上的 expected-old 目标 ref 更新。不构成接受。
CREATE TABLE IF NOT EXISTS merge_queue_ref_updates (
    company_id TEXT NOT NULL,
    request_id TEXT NOT NULL,
    queue_version INTEGER NOT NULL CHECK(queue_version > 1),
    target_ref TEXT NOT NULL CHECK(target_ref LIKE 'refs/heads/%' AND length(target_ref) > 11 AND target_ref NOT GLOB '*[^ -~]*'),
    expected_old TEXT NOT NULL CHECK(length(expected_old) IN (40,64) AND expected_old NOT GLOB '*[^0-9a-f]*'),
    new_commit TEXT NOT NULL CHECK(length(new_commit) IN (40,64) AND new_commit NOT GLOB '*[^0-9a-f]*'),
    CHECK(expected_old != new_commit),
    PRIMARY KEY(company_id, request_id, queue_version),
    FOREIGN KEY(company_id, request_id) REFERENCES merge_queue_items(company_id, request_id)
);
CREATE TRIGGER IF NOT EXISTS merge_queue_ref_update_guard BEFORE INSERT ON merge_queue_ref_updates
WHEN NOT EXISTS (
    SELECT 1 FROM merge_queue_host_checks h
    JOIN merge_queue_items q
      ON q.company_id=h.company_id AND q.request_id=h.request_id AND q.version=h.queue_version
    JOIN merge_queue_target_observations o
      ON o.company_id=q.company_id AND o.request_id=q.request_id AND o.queue_version=q.version
    JOIN merge_repository_bindings b
      ON b.company_id=q.company_id AND b.request_id=q.request_id
    WHERE h.company_id=NEW.company_id AND h.request_id=NEW.request_id AND h.queue_version=NEW.queue_version
      AND h.merge_commit=NEW.new_commit
      AND q.state='verifying'
      AND q.target_ref=NEW.target_ref
      AND q.base_target=NEW.expected_old
      AND o.target_head=NEW.expected_old
)
BEGIN SELECT RAISE(ABORT, 'invalid ref update'); END;
CREATE TRIGGER IF NOT EXISTS merge_queue_ref_updates_no_update BEFORE UPDATE ON merge_queue_ref_updates
BEGIN SELECT RAISE(ABORT, 'immutable ref update'); END;
CREATE TRIGGER IF NOT EXISTS merge_queue_ref_updates_no_delete BEFORE DELETE ON merge_queue_ref_updates
BEGIN SELECT RAISE(ABORT, 'immutable ref update'); END;
-- SQLite REPLACE 不触发 UPDATE；必须在 INSERT 前挡住覆盖。
CREATE TRIGGER IF NOT EXISTS merge_queue_ref_updates_no_replace BEFORE INSERT ON merge_queue_ref_updates
WHEN EXISTS (
    SELECT 1 FROM merge_queue_ref_updates u
    WHERE u.company_id=NEW.company_id AND u.request_id=NEW.request_id AND u.queue_version=NEW.queue_version
)
BEGIN SELECT RAISE(ABORT, 'cannot replace ref update'); END;
