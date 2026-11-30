-- 已认领项的只读双亲检查。不构成验证通过、接受或 ref 更新。
CREATE TABLE IF NOT EXISTS merge_queue_git_inspections (
    company_id TEXT NOT NULL,
    request_id TEXT NOT NULL,
    queue_version INTEGER NOT NULL CHECK(queue_version > 1),
    merge_commit TEXT NOT NULL CHECK(length(merge_commit) IN (40,64) AND merge_commit NOT GLOB '*[^0-9a-f]*'),
    target_parent TEXT NOT NULL CHECK(length(target_parent) IN (40,64) AND target_parent NOT GLOB '*[^0-9a-f]*'),
    candidate_parent TEXT NOT NULL CHECK(length(candidate_parent) IN (40,64) AND candidate_parent NOT GLOB '*[^0-9a-f]*'),
    PRIMARY KEY(company_id, request_id, queue_version),
    FOREIGN KEY(company_id, request_id) REFERENCES merge_queue_items(company_id, request_id)
);
CREATE TRIGGER IF NOT EXISTS merge_queue_git_inspection_guard BEFORE INSERT ON merge_queue_git_inspections
WHEN NOT EXISTS (
    SELECT 1 FROM merge_queue_items q
    JOIN merge_repository_bindings b
      ON b.company_id=q.company_id AND b.request_id=q.request_id
    JOIN merge_queue_target_observations o
      ON o.company_id=q.company_id AND o.request_id=q.request_id AND o.queue_version=q.version
    WHERE q.company_id=NEW.company_id AND q.request_id=NEW.request_id
      AND q.state='verifying' AND q.version=NEW.queue_version
      AND o.target_head=NEW.target_parent
      AND q.base_target=NEW.target_parent
      AND q.candidate_head=NEW.candidate_parent
)
BEGIN SELECT RAISE(ABORT, 'invalid git inspection'); END;
CREATE TRIGGER IF NOT EXISTS merge_queue_git_inspections_no_update BEFORE UPDATE ON merge_queue_git_inspections
BEGIN SELECT RAISE(ABORT, 'immutable git inspection'); END;
CREATE TRIGGER IF NOT EXISTS merge_queue_git_inspections_no_delete BEFORE DELETE ON merge_queue_git_inspections
BEGIN SELECT RAISE(ABORT, 'immutable git inspection'); END;
-- SQLite REPLACE 不触发 UPDATE；必须在 INSERT 前挡住覆盖。
CREATE TRIGGER IF NOT EXISTS merge_queue_git_inspections_no_replace BEFORE INSERT ON merge_queue_git_inspections
WHEN EXISTS (
    SELECT 1 FROM merge_queue_git_inspections i
    WHERE i.company_id=NEW.company_id AND i.request_id=NEW.request_id AND i.queue_version=NEW.queue_version
)
BEGIN SELECT RAISE(ABORT, 'cannot replace git inspection'); END;
