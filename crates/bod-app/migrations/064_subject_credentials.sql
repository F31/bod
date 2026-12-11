CREATE TABLE IF NOT EXISTS subject_credentials (
    company_id    TEXT NOT NULL,
    credential_id TEXT NOT NULL,
    principal_id  TEXT NOT NULL,
    principal_kind TEXT NOT NULL,
    secret_digest TEXT NOT NULL,
    created_at_ms INTEGER NOT NULL,
    expires_at_ms INTEGER,
    revoked_at_ms INTEGER,
    revoked_reason TEXT NOT NULL DEFAULT '',
    issued_by     TEXT NOT NULL,
    PRIMARY KEY (company_id, credential_id)
);

CREATE INDEX IF NOT EXISTS idx_subject_credentials_principal
    ON subject_credentials (company_id, principal_id);
