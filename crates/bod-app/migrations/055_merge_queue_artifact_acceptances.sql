-- 已有 D5 验证通过的认领项上的 D5 接受指针。
-- 结论读 acceptances.decision，不把 accepted 存进本表。
-- 不改队列状态、不更新 ref、不消费、不写 merge_queue_acceptances。
CREATE TABLE IF NOT EXISTS merge_queue_artifact_acceptances (
    company_id TEXT NOT NULL,
    request_id TEXT NOT NULL,
    queue_version INTEGER NOT NULL CHECK(queue_version > 1),
    merge_commit TEXT NOT NULL CHECK(length(merge_commit) IN (40,64) AND merge_commit NOT GLOB '*[^0-9a-f]*'),
    revision_id TEXT NOT NULL CHECK(length(trim(revision_id)) > 0),
    acceptance_id TEXT NOT NULL CHECK(length(trim(acceptance_id)) > 0),
    PRIMARY KEY(company_id, request_id, queue_version),
    FOREIGN KEY(company_id, request_id) REFERENCES merge_queue_items(company_id, request_id)
);
CREATE TRIGGER IF NOT EXISTS merge_queue_artifact_acceptance_guard BEFORE INSERT ON merge_queue_artifact_acceptances
WHEN NOT EXISTS (
    SELECT 1 FROM merge_queue_verifications vq
    JOIN merge_queue_items q
      ON q.company_id=vq.company_id AND q.request_id=vq.request_id AND q.version=vq.queue_version
    JOIN merge_repository_bindings b
      ON b.company_id=q.company_id AND b.request_id=q.request_id
    JOIN merge_queue_plan_sources s
      ON s.company_id=q.company_id AND s.request_id=q.request_id
    JOIN verification_records vr
      ON vr.record_id=vq.record_id AND vr.revision_id=vq.revision_id AND vr.company_id=vq.company_id
     AND vr.state='verified'
    JOIN acceptances a
      ON a.acceptance_id=NEW.acceptance_id AND a.artifact_revision=NEW.revision_id AND a.company_id=NEW.company_id
     AND a.decision IN ('accepted','auto_accepted')
    WHERE vq.company_id=NEW.company_id AND vq.request_id=NEW.request_id AND vq.queue_version=NEW.queue_version
      AND vq.merge_commit=NEW.merge_commit
      AND vq.revision_id=NEW.revision_id
      AND q.state='verifying'
)
BEGIN SELECT RAISE(ABORT, 'invalid merge artifact acceptance'); END;
CREATE TRIGGER IF NOT EXISTS merge_queue_artifact_acceptances_no_update BEFORE UPDATE ON merge_queue_artifact_acceptances
BEGIN SELECT RAISE(ABORT, 'immutable merge artifact acceptance'); END;
CREATE TRIGGER IF NOT EXISTS merge_queue_artifact_acceptances_no_delete BEFORE DELETE ON merge_queue_artifact_acceptances
BEGIN SELECT RAISE(ABORT, 'immutable merge artifact acceptance'); END;
CREATE TRIGGER IF NOT EXISTS merge_queue_artifact_acceptances_no_replace BEFORE INSERT ON merge_queue_artifact_acceptances
WHEN EXISTS (
    SELECT 1 FROM merge_queue_artifact_acceptances a
    WHERE a.company_id=NEW.company_id AND a.request_id=NEW.request_id AND a.queue_version=NEW.queue_version
)
BEGIN SELECT RAISE(ABORT, 'cannot replace merge artifact acceptance'); END;
