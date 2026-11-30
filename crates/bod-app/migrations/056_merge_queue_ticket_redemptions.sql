-- 已有 D5 接受的认领项上的内存队列票据核销。
-- 结论是 MergeRecord 已按真实合并树形成；不把 redeemed 布尔存进本表。
-- 不改队列状态、不更新 ref、不消费、不写 merge_queue_acceptances。
CREATE TABLE IF NOT EXISTS merge_queue_ticket_redemptions (
    company_id TEXT NOT NULL,
    request_id TEXT NOT NULL,
    queue_version INTEGER NOT NULL CHECK(queue_version > 1),
    merge_commit TEXT NOT NULL CHECK(length(merge_commit) IN (40,64) AND merge_commit NOT GLOB '*[^0-9a-f]*'),
    command_digest TEXT NOT NULL CHECK(length(command_digest)=64 AND command_digest NOT GLOB '*[^0-9a-f]*'),
    combination TEXT NOT NULL CHECK(combination=merge_commit),
    PRIMARY KEY(company_id, request_id, queue_version),
    FOREIGN KEY(company_id, request_id) REFERENCES merge_queue_items(company_id, request_id)
);
CREATE TRIGGER IF NOT EXISTS merge_queue_ticket_redemption_guard BEFORE INSERT ON merge_queue_ticket_redemptions
WHEN NOT EXISTS (
    SELECT 1 FROM merge_queue_artifact_acceptances a
    JOIN merge_queue_items q
      ON q.company_id=a.company_id AND q.request_id=a.request_id AND q.version=a.queue_version
    JOIN merge_repository_bindings b
      ON b.company_id=q.company_id AND b.request_id=q.request_id
    JOIN merge_queue_host_checks h
      ON h.company_id=a.company_id AND h.request_id=a.request_id AND h.queue_version=a.queue_version
     AND h.merge_commit=a.merge_commit
    WHERE a.company_id=NEW.company_id AND a.request_id=NEW.request_id AND a.queue_version=NEW.queue_version
      AND a.merge_commit=NEW.merge_commit
      AND h.command_digest=NEW.command_digest
      AND NEW.combination=NEW.merge_commit
      AND q.state='verifying'
)
BEGIN SELECT RAISE(ABORT, 'invalid merge ticket redemption'); END;
CREATE TRIGGER IF NOT EXISTS merge_queue_ticket_redemptions_no_update BEFORE UPDATE ON merge_queue_ticket_redemptions
BEGIN SELECT RAISE(ABORT, 'immutable merge ticket redemption'); END;
CREATE TRIGGER IF NOT EXISTS merge_queue_ticket_redemptions_no_delete BEFORE DELETE ON merge_queue_ticket_redemptions
BEGIN SELECT RAISE(ABORT, 'immutable merge ticket redemption'); END;
CREATE TRIGGER IF NOT EXISTS merge_queue_ticket_redemptions_no_replace BEFORE INSERT ON merge_queue_ticket_redemptions
WHEN EXISTS (
    SELECT 1 FROM merge_queue_ticket_redemptions r
    WHERE r.company_id=NEW.company_id AND r.request_id=NEW.request_id AND r.queue_version=NEW.queue_version
)
BEGIN SELECT RAISE(ABORT, 'cannot replace merge ticket redemption'); END;
