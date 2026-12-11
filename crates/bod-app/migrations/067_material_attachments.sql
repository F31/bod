-- v16 2.5：附件引用登记（材料事实源）。
--
-- 附件不是新的读权模型：字节先进入 CAS，材料本体与目标引用复用 059 的
-- `materials` / `material_references`；本表只补「这份材料作为附件时」的展示元数据
-- 与一次登记事件的幂等键。UPDATE/DELETE 由 trigger 拒绝——文件名或摘要被改写，
-- 详情就会指向一份与字节不一致的附件。
CREATE TABLE IF NOT EXISTS material_attachments (
    material_id TEXT PRIMARY KEY CHECK(length(trim(material_id)) > 0),
    company_id TEXT NOT NULL CHECK(length(trim(company_id)) > 0),
    tracking_id TEXT NOT NULL CHECK(length(trim(tracking_id)) > 0),
    target_id TEXT NOT NULL CHECK(length(trim(target_id)) > 0),
    -- 幂等键的作用域是 (company_id, idempotency_key)，不含命令。
    idempotency_key TEXT NOT NULL CHECK(length(trim(idempotency_key)) > 0),
    -- 由载荷内容派生的指纹；同一键不同指纹一律拒绝。
    payload_digest TEXT NOT NULL CHECK(length(trim(payload_digest)) > 0),
    file_name TEXT NOT NULL CHECK(length(trim(file_name)) > 0),
    content_type TEXT NOT NULL CHECK(length(trim(content_type)) > 0),
    size_bytes INTEGER NOT NULL CHECK(size_bytes >= 0),
    content_digest TEXT NOT NULL CHECK(length(content_digest) = 64),
    uploaded_at_ms INTEGER NOT NULL CHECK(uploaded_at_ms >= 0),
    UNIQUE(company_id, idempotency_key),
    FOREIGN KEY (material_id) REFERENCES materials(material_id),
    FOREIGN KEY (company_id, tracking_id, target_id)
        REFERENCES delivery_targets(company_id, tracking_id, target_id)
);
CREATE INDEX IF NOT EXISTS idx_material_attachments_tracking
    ON material_attachments(company_id, tracking_id, uploaded_at_ms);

CREATE TRIGGER IF NOT EXISTS material_attachment_no_update
BEFORE UPDATE ON material_attachments
BEGIN
    SELECT RAISE(ABORT, 'material attachment is append-only');
END;

CREATE TRIGGER IF NOT EXISTS material_attachment_no_delete
BEFORE DELETE ON material_attachments
BEGIN
    SELECT RAISE(ABORT, 'material attachment is append-only');
END;
