-- resume-scope 2.2：本机文件上传渠道。目的地目录是定位，身份是文件系统句柄。
-- 加列不幂等（见 017），所以回执另建表，不改 delivery_send_intents 的 CHECK。
CREATE TABLE IF NOT EXISTS file_upload_channels (
    company_id TEXT NOT NULL CHECK(length(trim(company_id)) > 0),
    channel_id TEXT NOT NULL CHECK(length(trim(channel_id)) > 0),
    project_id TEXT NOT NULL CHECK(length(trim(project_id)) > 0),
    dest_dir TEXT NOT NULL CHECK(length(dest_dir) > 0),
    platform TEXT NOT NULL CHECK(length(platform) > 0),
    volume_id TEXT NOT NULL CHECK(length(volume_id) > 0),
    file_id TEXT NOT NULL CHECK(length(file_id) > 0),
    registered_by TEXT NOT NULL,
    registered_at_ms INTEGER NOT NULL,
    PRIMARY KEY(company_id, channel_id),
    UNIQUE(platform, volume_id, file_id)
);
CREATE TABLE IF NOT EXISTS file_upload_channel_revocations (
    company_id TEXT NOT NULL,
    channel_id TEXT NOT NULL,
    revoked_by TEXT NOT NULL,
    revoked_at_ms INTEGER NOT NULL,
    PRIMARY KEY(company_id, channel_id),
    FOREIGN KEY(company_id, channel_id) REFERENCES file_upload_channels(company_id, channel_id)
);
CREATE TABLE IF NOT EXISTS file_upload_receipts (
    company_id TEXT NOT NULL,
    send_intent_id TEXT NOT NULL,
    channel_id TEXT NOT NULL,
    dest_file TEXT NOT NULL CHECK(length(dest_file) > 0),
    content_sha256 TEXT NOT NULL CHECK(length(content_sha256) = 64),
    byte_count INTEGER NOT NULL CHECK(byte_count >= 0),
    outbound_calls INTEGER NOT NULL CHECK(outbound_calls >= 1),
    recorded_at_ms INTEGER NOT NULL,
    PRIMARY KEY(company_id, send_intent_id)
);
CREATE TRIGGER IF NOT EXISTS file_upload_channel_no_update BEFORE UPDATE ON file_upload_channels
BEGIN SELECT RAISE(ABORT, 'immutable file upload channel'); END;
CREATE TRIGGER IF NOT EXISTS file_upload_channel_no_delete BEFORE DELETE ON file_upload_channels
BEGIN SELECT RAISE(ABORT, 'immutable file upload channel'); END;
CREATE TRIGGER IF NOT EXISTS file_upload_channel_revocation_no_update BEFORE UPDATE ON file_upload_channel_revocations
BEGIN SELECT RAISE(ABORT, 'immutable file upload channel revocation'); END;
CREATE TRIGGER IF NOT EXISTS file_upload_channel_revocation_no_delete BEFORE DELETE ON file_upload_channel_revocations
BEGIN SELECT RAISE(ABORT, 'immutable file upload channel revocation'); END;
CREATE TRIGGER IF NOT EXISTS file_upload_receipt_no_update BEFORE UPDATE ON file_upload_receipts
BEGIN SELECT RAISE(ABORT, 'immutable file upload receipt'); END;
CREATE TRIGGER IF NOT EXISTS file_upload_receipt_no_delete BEFORE DELETE ON file_upload_receipts
BEGIN SELECT RAISE(ABORT, 'immutable file upload receipt'); END;
