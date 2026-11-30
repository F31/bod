-- 已独立接受的认领项上的生产队列消费。
-- 036 CHECK 只有 queued|verifying|rejected，不能 ALTER CHECK、不能 DROP INDEX。
-- UNIQUE merge_queue_one_verifying 在 state=verifying 时占住队首，消费必须离开 verifying。
-- rejected + rejection_reason='consumed' 只释放 FIFO 占用，成功事实在本表；
-- 共享声明仍按本表占用（对应内存队列 accepted_claims）。CLI 投影为 consumed。
CREATE TABLE IF NOT EXISTS merge_queue_consumptions (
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
CREATE UNIQUE INDEX IF NOT EXISTS merge_queue_one_consumption
    ON merge_queue_consumptions(company_id, request_id);
CREATE TRIGGER IF NOT EXISTS merge_queue_consumption_guard BEFORE INSERT ON merge_queue_consumptions
WHEN NOT EXISTS (
    SELECT 1 FROM merge_queue_acceptances a
    JOIN merge_queue_items q
      ON q.company_id=a.company_id AND q.request_id=a.request_id AND q.version=a.queue_version
    JOIN merge_repository_bindings b
      ON b.company_id=q.company_id AND b.request_id=q.request_id
    WHERE a.company_id=NEW.company_id AND a.request_id=NEW.request_id AND a.queue_version=NEW.queue_version
      AND a.merge_commit=NEW.merge_commit
      AND a.expected_old=NEW.expected_old
      AND a.new_commit=NEW.new_commit
      AND NEW.merge_commit=NEW.new_commit
      AND q.state='verifying'
      AND q.base_target=NEW.expected_old
)
BEGIN SELECT RAISE(ABORT, 'invalid merge consumption'); END;
CREATE TRIGGER IF NOT EXISTS merge_queue_consumptions_no_update BEFORE UPDATE ON merge_queue_consumptions
BEGIN SELECT RAISE(ABORT, 'immutable merge consumption'); END;
CREATE TRIGGER IF NOT EXISTS merge_queue_consumptions_no_delete BEFORE DELETE ON merge_queue_consumptions
BEGIN SELECT RAISE(ABORT, 'immutable merge consumption'); END;
-- SQLite REPLACE 不触发 UPDATE；必须在 INSERT 前挡住覆盖。
CREATE TRIGGER IF NOT EXISTS merge_queue_consumptions_no_replace BEFORE INSERT ON merge_queue_consumptions
WHEN EXISTS (
    SELECT 1 FROM merge_queue_consumptions c
    WHERE c.company_id=NEW.company_id AND c.request_id=NEW.request_id
)
BEGIN SELECT RAISE(ABORT, 'cannot replace merge consumption'); END;
-- 哨兵 rejected/'consumed' 只能在本表已有对应 verifying 版本行之后写入。
CREATE TRIGGER IF NOT EXISTS merge_queue_consumed_state_guard
BEFORE UPDATE OF state, rejection_reason ON merge_queue_items
WHEN NEW.state='rejected' AND NEW.rejection_reason='consumed'
AND NOT EXISTS (
    SELECT 1 FROM merge_queue_consumptions c
    WHERE c.company_id=NEW.company_id AND c.request_id=NEW.request_id
      AND c.queue_version=OLD.version
)
BEGIN SELECT RAISE(ABORT, 'consumed requires consumption row'); END;
-- 已接受项不得用普通拒绝释放占用；必须走消费哨兵。
CREATE TRIGGER IF NOT EXISTS merge_queue_accepted_no_plain_reject
BEFORE UPDATE OF state, rejection_reason ON merge_queue_items
WHEN NEW.state='rejected'
 AND COALESCE(NEW.rejection_reason,'') != 'consumed'
 AND EXISTS (
    SELECT 1 FROM merge_queue_acceptances a
    WHERE a.company_id=OLD.company_id AND a.request_id=OLD.request_id
 )
BEGIN SELECT RAISE(ABORT, 'accepted item requires consumption'); END;
-- 已消费占用不可再改回 queued/verifying 或换成别的拒绝原因。
CREATE TRIGGER IF NOT EXISTS merge_queue_consumed_no_reopen
BEFORE UPDATE OF state, rejection_reason ON merge_queue_items
WHEN EXISTS (
    SELECT 1 FROM merge_queue_consumptions c
    WHERE c.company_id=OLD.company_id AND c.request_id=OLD.request_id
)
AND NOT (NEW.state='rejected' AND NEW.rejection_reason='consumed')
BEGIN SELECT RAISE(ABORT, 'consumed occupancy is immutable'); END;
