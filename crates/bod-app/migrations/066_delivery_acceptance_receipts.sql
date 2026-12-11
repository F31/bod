-- 客户签收回执（v16 2.6 / `customer-acceptance`）。
-- 独立于内部成果接受与覆盖判定；追加式，按 (company_id, idempotency_key) 幂等。
CREATE TABLE IF NOT EXISTS delivery_acceptance_receipts (
    receipt_id TEXT PRIMARY KEY,
    company_id TEXT NOT NULL,
    tracking_id TEXT NOT NULL,
    target_id TEXT NOT NULL,
    idempotency_key TEXT NOT NULL,
    payload_digest TEXT NOT NULL,
    artifact_revision TEXT NOT NULL CHECK (length(trim(artifact_revision)) > 0),
    digest TEXT NOT NULL CHECK (length(trim(digest)) > 0),
    accepted_at TEXT NOT NULL,
    accepted_at_ms INTEGER NOT NULL,
    signer TEXT NOT NULL CHECK (length(trim(signer)) > 0),
    signer_role TEXT NOT NULL DEFAULT '',
    note TEXT NOT NULL DEFAULT '',
    correlation_id TEXT NOT NULL,
    recorded_at_ms INTEGER NOT NULL,
    UNIQUE (company_id, idempotency_key),
    FOREIGN KEY (company_id, tracking_id, target_id)
        REFERENCES delivery_targets(company_id, tracking_id, target_id)
);
CREATE INDEX IF NOT EXISTS idx_delivery_acceptance_receipts_target
    ON delivery_acceptance_receipts(company_id, tracking_id, target_id, accepted_at_ms);

CREATE TRIGGER IF NOT EXISTS delivery_acceptance_receipts_no_update
BEFORE UPDATE ON delivery_acceptance_receipts
BEGIN
    SELECT RAISE(ABORT, 'delivery acceptance receipts are append-only');
END;
CREATE TRIGGER IF NOT EXISTS delivery_acceptance_receipts_no_delete
BEFORE DELETE ON delivery_acceptance_receipts
BEGIN
    SELECT RAISE(ABORT, 'delivery acceptance receipts are append-only');
END;
