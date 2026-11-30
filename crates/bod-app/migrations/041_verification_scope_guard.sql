-- 已登记修订的验证记录必须与修订及成果公司一致；历史异常保留供核查。
CREATE TRIGGER IF NOT EXISTS verification_records_scope_guard
BEFORE INSERT ON verification_records
WHEN EXISTS (
    SELECT 1 FROM artifact_revisions r LEFT JOIN artifacts a ON a.uid=r.artifact_id
    WHERE r.revision_id=NEW.revision_id
      AND (r.company_id<>NEW.company_id OR a.uid IS NULL OR a.company_id<>NEW.company_id)
)
BEGIN SELECT RAISE(ABORT, 'verification scope mismatch'); END;
