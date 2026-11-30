-- 已认领且已双亲检查项的合并树核对。不构成验证通过、接受或 ref 更新。
CREATE TABLE IF NOT EXISTS merge_queue_tree_checks (
    company_id TEXT NOT NULL,
    request_id TEXT NOT NULL,
    queue_version INTEGER NOT NULL CHECK(queue_version > 1),
    merge_commit TEXT NOT NULL CHECK(length(merge_commit) IN (40,64) AND merge_commit NOT GLOB '*[^0-9a-f]*'),
    merge_tree TEXT NOT NULL CHECK(length(merge_tree) IN (40,64) AND merge_tree NOT GLOB '*[^0-9a-f]*'),
    computed_tree TEXT NOT NULL CHECK(length(computed_tree) IN (40,64) AND computed_tree NOT GLOB '*[^0-9a-f]*'),
    CHECK(merge_tree = computed_tree),
    PRIMARY KEY(company_id, request_id, queue_version),
    FOREIGN KEY(company_id, request_id) REFERENCES merge_queue_items(company_id, request_id)
);
CREATE TRIGGER IF NOT EXISTS merge_queue_tree_check_guard BEFORE INSERT ON merge_queue_tree_checks
WHEN NOT EXISTS (
    SELECT 1 FROM merge_queue_git_inspections i
    JOIN merge_queue_items q
      ON q.company_id=i.company_id AND q.request_id=i.request_id AND q.version=i.queue_version
    JOIN merge_repository_bindings b
      ON b.company_id=q.company_id AND b.request_id=q.request_id
    WHERE i.company_id=NEW.company_id AND i.request_id=NEW.request_id AND i.queue_version=NEW.queue_version
      AND i.merge_commit=NEW.merge_commit
      AND q.state='verifying'
)
BEGIN SELECT RAISE(ABORT, 'invalid tree check'); END;
CREATE TRIGGER IF NOT EXISTS merge_queue_tree_checks_no_update BEFORE UPDATE ON merge_queue_tree_checks
BEGIN SELECT RAISE(ABORT, 'immutable tree check'); END;
CREATE TRIGGER IF NOT EXISTS merge_queue_tree_checks_no_delete BEFORE DELETE ON merge_queue_tree_checks
BEGIN SELECT RAISE(ABORT, 'immutable tree check'); END;
-- SQLite REPLACE 不触发 UPDATE；必须在 INSERT 前挡住覆盖。
CREATE TRIGGER IF NOT EXISTS merge_queue_tree_checks_no_replace BEFORE INSERT ON merge_queue_tree_checks
WHEN EXISTS (
    SELECT 1 FROM merge_queue_tree_checks t
    WHERE t.company_id=NEW.company_id AND t.request_id=NEW.request_id AND t.queue_version=NEW.queue_version
)
BEGIN SELECT RAISE(ABORT, 'cannot replace tree check'); END;
