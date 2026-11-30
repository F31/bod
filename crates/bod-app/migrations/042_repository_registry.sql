-- P3 本机仓库身份登记基础；不回填旧队列，不授予执行/ref 更新权限。
CREATE TABLE IF NOT EXISTS repository_registrations (
    company_id TEXT NOT NULL CHECK(length(trim(company_id)) > 0),
    repository_id TEXT NOT NULL CHECK(length(trim(repository_id)) > 0),
    project_id TEXT NOT NULL CHECK(length(trim(project_id)) > 0),
    common_dir TEXT NOT NULL CHECK(length(common_dir) > 0),
    platform TEXT NOT NULL CHECK(length(platform) > 0),
    volume_id TEXT NOT NULL CHECK(length(volume_id) > 0),
    file_id TEXT NOT NULL CHECK(length(file_id) > 0),
    registered_by TEXT NOT NULL,
    registered_at_ms INTEGER NOT NULL,
    PRIMARY KEY(company_id, repository_id),
    UNIQUE(platform, volume_id, file_id)
);
CREATE TABLE IF NOT EXISTS repository_revocations (
    company_id TEXT NOT NULL,
    repository_id TEXT NOT NULL,
    revoked_by TEXT NOT NULL,
    revoked_at_ms INTEGER NOT NULL,
    PRIMARY KEY(company_id, repository_id),
    FOREIGN KEY(company_id, repository_id) REFERENCES repository_registrations(company_id, repository_id)
);
CREATE TRIGGER IF NOT EXISTS repository_registration_no_update BEFORE UPDATE ON repository_registrations
BEGIN SELECT RAISE(ABORT, 'immutable repository registration'); END;
CREATE TRIGGER IF NOT EXISTS repository_registration_no_delete BEFORE DELETE ON repository_registrations
BEGIN SELECT RAISE(ABORT, 'immutable repository registration'); END;
CREATE TRIGGER IF NOT EXISTS repository_revocation_no_update BEFORE UPDATE ON repository_revocations
BEGIN SELECT RAISE(ABORT, 'immutable repository revocation'); END;
CREATE TRIGGER IF NOT EXISTS repository_revocation_no_delete BEFORE DELETE ON repository_revocations
BEGIN SELECT RAISE(ABORT, 'immutable repository revocation'); END;
