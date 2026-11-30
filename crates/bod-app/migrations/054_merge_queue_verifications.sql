-- 已核对宿主命令、且有权威计划来源的认领项上的 D5 验证记录指针。
-- 结论读 verification_records.state，不把 verified 存进本表。
-- SHA 入队没有计划来源，不能发明规则/环境，故不得落行。
-- 不构成 D5 接受、不改队列状态、不更新 ref。
CREATE TABLE IF NOT EXISTS merge_queue_verifications (
    company_id TEXT NOT NULL,
    request_id TEXT NOT NULL,
    queue_version INTEGER NOT NULL CHECK(queue_version > 1),
    merge_commit TEXT NOT NULL CHECK(length(merge_commit) IN (40,64) AND merge_commit NOT GLOB '*[^0-9a-f]*'),
    command_digest TEXT NOT NULL CHECK(length(command_digest)=64 AND command_digest NOT GLOB '*[^0-9a-f]*'),
    revision_id TEXT NOT NULL CHECK(length(trim(revision_id)) > 0),
    record_id TEXT NOT NULL CHECK(length(trim(record_id)) > 0),
    report_digest TEXT NOT NULL CHECK(length(report_digest)=64 AND report_digest NOT GLOB '*[^0-9a-f]*'),
    cas_digest TEXT NOT NULL CHECK(length(cas_digest)=64 AND cas_digest NOT GLOB '*[^0-9a-f]*'),
    PRIMARY KEY(company_id, request_id, queue_version),
    FOREIGN KEY(company_id, request_id) REFERENCES merge_queue_items(company_id, request_id)
);
CREATE TRIGGER IF NOT EXISTS merge_queue_verification_guard BEFORE INSERT ON merge_queue_verifications
WHEN NOT EXISTS (
    SELECT 1 FROM merge_queue_host_checks h
    JOIN merge_queue_items q
      ON q.company_id=h.company_id AND q.request_id=h.request_id AND q.version=h.queue_version
    JOIN merge_repository_bindings b
      ON b.company_id=q.company_id AND b.request_id=q.request_id
    JOIN merge_queue_plan_sources s
      ON s.company_id=q.company_id AND s.request_id=q.request_id
    JOIN verification_records v
      ON v.record_id=NEW.record_id AND v.revision_id=NEW.revision_id AND v.company_id=NEW.company_id
    WHERE h.company_id=NEW.company_id AND h.request_id=NEW.request_id AND h.queue_version=NEW.queue_version
      AND h.merge_commit=NEW.merge_commit
      AND h.command_digest=NEW.command_digest
      AND q.state='verifying'
)
BEGIN SELECT RAISE(ABORT, 'invalid merge verification'); END;
CREATE TRIGGER IF NOT EXISTS merge_queue_verifications_no_update BEFORE UPDATE ON merge_queue_verifications
BEGIN SELECT RAISE(ABORT, 'immutable merge verification'); END;
CREATE TRIGGER IF NOT EXISTS merge_queue_verifications_no_delete BEFORE DELETE ON merge_queue_verifications
BEGIN SELECT RAISE(ABORT, 'immutable merge verification'); END;
CREATE TRIGGER IF NOT EXISTS merge_queue_verifications_no_replace BEFORE INSERT ON merge_queue_verifications
WHEN EXISTS (
    SELECT 1 FROM merge_queue_verifications v
    WHERE v.company_id=NEW.company_id AND v.request_id=NEW.request_id AND v.queue_version=NEW.queue_version
)
BEGIN SELECT RAISE(ABORT, 'cannot replace merge verification'); END;
