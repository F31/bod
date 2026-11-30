-- P3 新队列请求与不可变仓库登记的关联。历史队列不推断回填。
CREATE TABLE IF NOT EXISTS merge_repository_bindings (
    company_id TEXT NOT NULL,
    request_id TEXT NOT NULL,
    repository_id TEXT NOT NULL,
    project_id TEXT NOT NULL CHECK(length(trim(project_id)) > 0),
    requested_by TEXT NOT NULL CHECK(length(trim(requested_by)) > 0),
    requested_by_kind TEXT NOT NULL CHECK(requested_by_kind IN ('user','agent')),
    bound_at_ms INTEGER NOT NULL,
    PRIMARY KEY(company_id,request_id),
    FOREIGN KEY(company_id,request_id) REFERENCES merge_queue_items(company_id,request_id),
    FOREIGN KEY(company_id,repository_id) REFERENCES repository_registrations(company_id,repository_id)
);
CREATE TRIGGER IF NOT EXISTS merge_repository_binding_guard BEFORE INSERT ON merge_repository_bindings
WHEN EXISTS (SELECT 1 FROM merge_repository_bindings b WHERE b.company_id=NEW.company_id AND b.request_id=NEW.request_id)
OR NOT EXISTS (
    SELECT 1 FROM merge_queue_items q JOIN repository_registrations r
    ON r.company_id=q.company_id AND r.repository_id=q.repository_id
    WHERE q.company_id=NEW.company_id AND q.request_id=NEW.request_id
      AND q.repository_id=NEW.repository_id AND r.project_id=NEW.project_id
      AND q.state='queued' AND q.version=1
      AND NOT EXISTS (SELECT 1 FROM repository_revocations v
                      WHERE v.company_id=r.company_id AND v.repository_id=r.repository_id)
)
BEGIN SELECT RAISE(ABORT, 'invalid merge repository binding'); END;
CREATE TRIGGER IF NOT EXISTS merge_repository_binding_no_update BEFORE UPDATE ON merge_repository_bindings
BEGIN SELECT RAISE(ABORT, 'immutable merge repository binding'); END;
CREATE TRIGGER IF NOT EXISTS merge_repository_binding_no_delete BEFORE DELETE ON merge_repository_bindings
BEGIN SELECT RAISE(ABORT, 'immutable merge repository binding'); END;
CREATE TRIGGER IF NOT EXISTS bound_merge_identity_no_update
BEFORE UPDATE OF seq,company_id,request_id,repository_id,target_ref,candidate_head,base_target ON merge_queue_items
WHEN EXISTS (SELECT 1 FROM merge_repository_bindings b WHERE b.company_id=OLD.company_id AND b.request_id=OLD.request_id)
BEGIN SELECT RAISE(ABORT, 'immutable bound merge request'); END;
-- SQLite REPLACE 不触发 UPDATE，隐式 DELETE 默认也不触发删除 trigger。
-- 因此必须在 INSERT 前挡住对已绑定队列、原登记和撤销记录的替换。
CREATE TRIGGER IF NOT EXISTS bound_merge_identity_no_replace BEFORE INSERT ON merge_queue_items
WHEN EXISTS (
    SELECT 1 FROM merge_queue_items q JOIN merge_repository_bindings b
    ON b.company_id=q.company_id AND b.request_id=q.request_id
    WHERE (q.company_id=NEW.company_id AND q.request_id=NEW.request_id) OR q.seq=NEW.seq
)
BEGIN SELECT RAISE(ABORT, 'cannot replace bound merge request'); END;
CREATE TRIGGER IF NOT EXISTS repository_registration_no_replace BEFORE INSERT ON repository_registrations
WHEN EXISTS (SELECT 1 FROM repository_registrations r
             WHERE (r.company_id=NEW.company_id AND r.repository_id=NEW.repository_id)
                OR (r.platform=NEW.platform AND r.volume_id=NEW.volume_id AND r.file_id=NEW.file_id))
BEGIN SELECT RAISE(ABORT, 'cannot replace repository registration'); END;
CREATE TRIGGER IF NOT EXISTS repository_revocation_no_replace BEFORE INSERT ON repository_revocations
WHEN EXISTS (SELECT 1 FROM repository_revocations v WHERE v.company_id=NEW.company_id AND v.repository_id=NEW.repository_id)
BEGIN SELECT RAISE(ABORT, 'cannot replace repository revocation'); END;
-- 先登记共享声明，再写绑定；绑定后不能通过追加/改写/删除改变原请求。
CREATE TRIGGER IF NOT EXISTS bound_merge_claim_no_insert BEFORE INSERT ON merge_queue_claims
WHEN EXISTS (SELECT 1 FROM merge_repository_bindings b WHERE b.company_id=NEW.company_id AND b.request_id=NEW.request_id)
BEGIN SELECT RAISE(ABORT, 'immutable bound merge claims'); END;
CREATE TRIGGER IF NOT EXISTS bound_merge_claim_no_update BEFORE UPDATE ON merge_queue_claims
WHEN EXISTS (SELECT 1 FROM merge_repository_bindings b
             WHERE (b.company_id=OLD.company_id AND b.request_id=OLD.request_id)
                OR (b.company_id=NEW.company_id AND b.request_id=NEW.request_id))
BEGIN SELECT RAISE(ABORT, 'immutable bound merge claims'); END;
CREATE TRIGGER IF NOT EXISTS bound_merge_claim_no_delete BEFORE DELETE ON merge_queue_claims
WHEN EXISTS (SELECT 1 FROM merge_repository_bindings b WHERE b.company_id=OLD.company_id AND b.request_id=OLD.request_id)
BEGIN SELECT RAISE(ABORT, 'immutable bound merge claims'); END;
