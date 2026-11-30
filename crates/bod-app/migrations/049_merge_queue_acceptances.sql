-- 已按 expected-old 更新目标 ref 的认领项上的独立接受。不消费队列，不写 D5 acceptances。
CREATE TABLE IF NOT EXISTS merge_queue_acceptances (
    company_id TEXT NOT NULL,
    request_id TEXT NOT NULL,
    queue_version INTEGER NOT NULL CHECK(queue_version > 1),
    merge_commit TEXT NOT NULL CHECK(length(merge_commit) IN (40,64) AND merge_commit NOT GLOB '*[^0-9a-f]*'),
    expected_old TEXT NOT NULL CHECK(length(expected_old) IN (40,64) AND expected_old NOT GLOB '*[^0-9a-f]*'),
    new_commit TEXT NOT NULL CHECK(length(new_commit) IN (40,64) AND new_commit NOT GLOB '*[^0-9a-f]*'),
    CHECK(merge_commit = new_commit),
    CHECK(expected_old != new_commit),
    PRIMARY KEY(company_id, request_id, queue_version),
    FOREIGN KEY(company_id, request_id) REFERENCES merge_queue_items(company_id, request_id)
);
CREATE TRIGGER IF NOT EXISTS merge_queue_acceptance_guard BEFORE INSERT ON merge_queue_acceptances
WHEN NOT EXISTS (
    SELECT 1 FROM merge_queue_ref_updates u
    JOIN merge_queue_items q
      ON q.company_id=u.company_id AND q.request_id=u.request_id AND q.version=u.queue_version
    JOIN merge_repository_bindings b
      ON b.company_id=q.company_id AND b.request_id=q.request_id
    WHERE u.company_id=NEW.company_id AND u.request_id=NEW.request_id AND u.queue_version=NEW.queue_version
      AND u.new_commit=NEW.new_commit
      AND u.expected_old=NEW.expected_old
      AND NEW.merge_commit=NEW.new_commit
      AND q.state='verifying'
      AND q.base_target=NEW.expected_old
      AND q.target_ref=u.target_ref
)
BEGIN SELECT RAISE(ABORT, 'invalid merge acceptance'); END;
CREATE TRIGGER IF NOT EXISTS merge_queue_acceptances_no_update BEFORE UPDATE ON merge_queue_acceptances
BEGIN SELECT RAISE(ABORT, 'immutable merge acceptance'); END;
CREATE TRIGGER IF NOT EXISTS merge_queue_acceptances_no_delete BEFORE DELETE ON merge_queue_acceptances
BEGIN SELECT RAISE(ABORT, 'immutable merge acceptance'); END;
-- SQLite REPLACE 不触发 UPDATE；必须在 INSERT 前挡住覆盖。
CREATE TRIGGER IF NOT EXISTS merge_queue_acceptances_no_replace BEFORE INSERT ON merge_queue_acceptances
WHEN EXISTS (
    SELECT 1 FROM merge_queue_acceptances a
    WHERE a.company_id=NEW.company_id AND a.request_id=NEW.request_id AND a.queue_version=NEW.queue_version
)
BEGIN SELECT RAISE(ABORT, 'cannot replace merge acceptance'); END;
