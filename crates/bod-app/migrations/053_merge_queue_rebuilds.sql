-- 目标前进后的显式重建。036 CHECK 只有 queued|verifying|rejected，
-- 不能 ALTER CHECK、不能 DROP INDEX、不能改写 043 绑定的 candidate_head/base_target。
-- 重建必须新请求入队。rejected + rejection_reason='rebuilt' 释放 FIFO 与共享声明
-- （与 consumed 不同：consumed 继续占声明）。成功事实在本表；不更新 ref。
CREATE TABLE IF NOT EXISTS merge_queue_rebuilds (
    company_id TEXT NOT NULL,
    source_request TEXT NOT NULL,
    source_version INTEGER NOT NULL CHECK(source_version >= 1),
    new_request TEXT NOT NULL CHECK(length(trim(new_request)) > 0 AND new_request != source_request),
    prior_state TEXT NOT NULL CHECK(prior_state IN ('queued','verifying')),
    prior_base TEXT NOT NULL CHECK(length(prior_base) IN (40,64) AND prior_base NOT GLOB '*[^0-9a-f]*'),
    new_base TEXT NOT NULL CHECK(length(new_base) IN (40,64) AND new_base NOT GLOB '*[^0-9a-f]*'),
    candidate_head TEXT NOT NULL CHECK(length(candidate_head) IN (40,64) AND candidate_head NOT GLOB '*[^0-9a-f]*'),
    merge_commit TEXT NOT NULL CHECK(length(merge_commit) IN (40,64) AND merge_commit NOT GLOB '*[^0-9a-f]*'),
    CHECK(prior_base != new_base),
    CHECK(merge_commit != prior_base),
    CHECK(merge_commit != new_base),
    CHECK(merge_commit != candidate_head),
    PRIMARY KEY(company_id, source_request, source_version),
    FOREIGN KEY(company_id, source_request) REFERENCES merge_queue_items(company_id, request_id)
);
CREATE UNIQUE INDEX IF NOT EXISTS merge_queue_one_rebuild_source
    ON merge_queue_rebuilds(company_id, source_request);
CREATE UNIQUE INDEX IF NOT EXISTS merge_queue_one_rebuild_new
    ON merge_queue_rebuilds(company_id, new_request);
CREATE TRIGGER IF NOT EXISTS merge_queue_rebuild_guard BEFORE INSERT ON merge_queue_rebuilds
WHEN NOT EXISTS (
    SELECT 1 FROM merge_queue_items q
    JOIN merge_repository_bindings b
      ON b.company_id=q.company_id AND b.request_id=q.request_id
    WHERE q.company_id=NEW.company_id AND q.request_id=NEW.source_request
      AND q.version=NEW.source_version
      AND q.state=NEW.prior_state
      AND NEW.prior_state IN ('queued','verifying')
      AND q.state IN ('queued','verifying')
      AND q.base_target=NEW.prior_base
      AND q.candidate_head=NEW.candidate_head
      AND NEW.prior_base != NEW.new_base
      AND NEW.merge_commit != NEW.prior_base
      AND NEW.merge_commit != NEW.new_base
      AND NEW.merge_commit != NEW.candidate_head
)
OR EXISTS (
    SELECT 1 FROM merge_queue_acceptances a
    WHERE a.company_id=NEW.company_id AND a.request_id=NEW.source_request
)
OR EXISTS (
    SELECT 1 FROM merge_queue_consumptions c
    WHERE c.company_id=NEW.company_id AND c.request_id=NEW.source_request
)
OR EXISTS (
    SELECT 1 FROM merge_queue_items q
    WHERE q.company_id=NEW.company_id AND q.request_id=NEW.new_request
)
BEGIN SELECT RAISE(ABORT, 'invalid merge rebuild'); END;
CREATE TRIGGER IF NOT EXISTS merge_queue_rebuilds_no_update BEFORE UPDATE ON merge_queue_rebuilds
BEGIN SELECT RAISE(ABORT, 'immutable merge rebuild'); END;
CREATE TRIGGER IF NOT EXISTS merge_queue_rebuilds_no_delete BEFORE DELETE ON merge_queue_rebuilds
BEGIN SELECT RAISE(ABORT, 'immutable merge rebuild'); END;
CREATE TRIGGER IF NOT EXISTS merge_queue_rebuilds_no_replace BEFORE INSERT ON merge_queue_rebuilds
WHEN EXISTS (
    SELECT 1 FROM merge_queue_rebuilds r
    WHERE r.company_id=NEW.company_id AND r.source_request=NEW.source_request
)
BEGIN SELECT RAISE(ABORT, 'cannot replace merge rebuild'); END;
CREATE TRIGGER IF NOT EXISTS merge_queue_rebuilt_state_guard
BEFORE UPDATE OF state, rejection_reason ON merge_queue_items
WHEN NEW.state='rejected' AND NEW.rejection_reason='rebuilt'
AND NOT EXISTS (
    SELECT 1 FROM merge_queue_rebuilds r
    WHERE r.company_id=NEW.company_id AND r.source_request=NEW.request_id
      AND r.source_version=OLD.version
)
BEGIN SELECT RAISE(ABORT, 'rebuilt requires rebuild row'); END;
CREATE TRIGGER IF NOT EXISTS merge_queue_rebuilt_no_reopen
BEFORE UPDATE OF state, rejection_reason ON merge_queue_items
WHEN EXISTS (
    SELECT 1 FROM merge_queue_rebuilds r
    WHERE r.company_id=OLD.company_id AND r.source_request=OLD.request_id
)
AND NOT (NEW.state='rejected' AND NEW.rejection_reason='rebuilt')
BEGIN SELECT RAISE(ABORT, 'rebuilt occupancy is immutable'); END;
