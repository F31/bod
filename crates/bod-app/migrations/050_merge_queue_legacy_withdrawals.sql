-- 历史无绑定队列的显式治理撤回。释放 FIFO 与共享声明占用，不补绑、不消费已绑定项。
CREATE TABLE IF NOT EXISTS merge_queue_legacy_withdrawals (
    company_id TEXT NOT NULL,
    request_id TEXT NOT NULL,
    queue_version INTEGER NOT NULL CHECK(queue_version > 0),
    repository_id TEXT NOT NULL CHECK(length(trim(repository_id)) > 0),
    prior_state TEXT NOT NULL CHECK(prior_state IN ('queued','verifying')),
    reason TEXT NOT NULL CHECK(length(trim(reason)) > 0),
    PRIMARY KEY(company_id, request_id, queue_version),
    FOREIGN KEY(company_id, request_id) REFERENCES merge_queue_items(company_id, request_id)
);
CREATE TRIGGER IF NOT EXISTS merge_queue_legacy_withdrawal_guard BEFORE INSERT ON merge_queue_legacy_withdrawals
WHEN NOT EXISTS (
    SELECT 1 FROM merge_queue_items q
    WHERE q.company_id=NEW.company_id AND q.request_id=NEW.request_id
      AND q.version=NEW.queue_version
      AND q.state=NEW.prior_state
      AND q.repository_id=NEW.repository_id
      AND NEW.prior_state IN ('queued','verifying')
      AND NOT EXISTS (
          SELECT 1 FROM merge_repository_bindings b
          WHERE b.company_id=q.company_id AND b.request_id=q.request_id
      )
)
BEGIN SELECT RAISE(ABORT, 'invalid legacy withdrawal'); END;
CREATE TRIGGER IF NOT EXISTS merge_queue_legacy_withdrawals_no_update BEFORE UPDATE ON merge_queue_legacy_withdrawals
BEGIN SELECT RAISE(ABORT, 'immutable legacy withdrawal'); END;
CREATE TRIGGER IF NOT EXISTS merge_queue_legacy_withdrawals_no_delete BEFORE DELETE ON merge_queue_legacy_withdrawals
BEGIN SELECT RAISE(ABORT, 'immutable legacy withdrawal'); END;
-- SQLite REPLACE 不触发 UPDATE；必须在 INSERT 前挡住覆盖。
CREATE TRIGGER IF NOT EXISTS merge_queue_legacy_withdrawals_no_replace BEFORE INSERT ON merge_queue_legacy_withdrawals
WHEN EXISTS (
    SELECT 1 FROM merge_queue_legacy_withdrawals w
    WHERE w.company_id=NEW.company_id AND w.request_id=NEW.request_id AND w.queue_version=NEW.queue_version
)
BEGIN SELECT RAISE(ABORT, 'cannot replace legacy withdrawal'); END;
