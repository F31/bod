-- 新登记候选的原始交付绑定；不为历史修订猜测回填。
CREATE TABLE IF NOT EXISTS delivery_candidate_bindings (
    revision_id TEXT PRIMARY KEY REFERENCES artifact_revisions(revision_id),
    company_id TEXT NOT NULL CHECK(length(trim(company_id)) > 0),
    project_id TEXT NOT NULL CHECK(length(trim(project_id)) > 0),
    artifact_id TEXT NOT NULL REFERENCES artifacts(uid),
    work_package_revision TEXT NOT NULL CHECK(length(trim(work_package_revision)) > 0),
    input_baseline TEXT NOT NULL CHECK(length(trim(input_baseline)) > 0),
    verification_rules TEXT NOT NULL CHECK(length(trim(verification_rules)) > 0),
    target_environment TEXT NOT NULL CHECK(length(trim(target_environment)) > 0),
    merge_combination TEXT
);
CREATE TRIGGER IF NOT EXISTS delivery_candidate_bindings_no_update BEFORE UPDATE ON delivery_candidate_bindings BEGIN SELECT RAISE(ABORT, 'immutable candidate binding'); END;
CREATE TRIGGER IF NOT EXISTS delivery_candidate_bindings_no_delete BEFORE DELETE ON delivery_candidate_bindings BEGIN SELECT RAISE(ABORT, 'immutable candidate binding'); END;
