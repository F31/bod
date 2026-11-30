-- P3 持久队列基础：不提供 Git ref 更新或接受状态。
CREATE TABLE IF NOT EXISTS merge_queue_items (
    seq INTEGER PRIMARY KEY AUTOINCREMENT,
    company_id TEXT NOT NULL CHECK(length(trim(company_id)) > 0),
    repository_id TEXT NOT NULL CHECK(length(trim(repository_id)) > 0),
    target_ref TEXT NOT NULL CHECK(length(trim(target_ref)) > 0),
    request_id TEXT NOT NULL CHECK(length(trim(request_id)) > 0),
    candidate_head TEXT NOT NULL CHECK(length(trim(candidate_head)) > 0),
    base_target TEXT NOT NULL CHECK(length(trim(base_target)) > 0),
    state TEXT NOT NULL CHECK(state IN ('queued', 'verifying', 'rejected')),
    version INTEGER NOT NULL CHECK(version > 0),
    rejection_reason TEXT,
    UNIQUE(company_id, request_id),
    CHECK((state = 'rejected' AND rejection_reason IS NOT NULL AND length(trim(rejection_reason)) > 0) OR
          (state != 'rejected' AND rejection_reason IS NULL))
);
CREATE UNIQUE INDEX IF NOT EXISTS merge_queue_one_verifying
    ON merge_queue_items(company_id, repository_id, target_ref) WHERE state = 'verifying';
CREATE INDEX IF NOT EXISTS merge_queue_order
    ON merge_queue_items(company_id, repository_id, target_ref, state, seq);
