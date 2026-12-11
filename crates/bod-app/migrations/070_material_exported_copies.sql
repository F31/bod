-- v16 1.4③：已导出副本登记。
--
-- 副本离开本系统后无法按材料粒度删除；登记只能回答「谁在何时导到哪儿、
-- 保留到何时」。没有保留期记 0（未定），预览据此给「无法控制」而不是「已清理」。
CREATE TABLE IF NOT EXISTS material_exported_copies (
    copy_id TEXT PRIMARY KEY CHECK(length(trim(copy_id)) > 0),
    company_id TEXT NOT NULL CHECK(length(trim(company_id)) > 0),
    material_id TEXT NOT NULL CHECK(length(trim(material_id)) > 0),
    destination TEXT NOT NULL CHECK(length(trim(destination)) > 0),
    customer_id TEXT NOT NULL DEFAULT '',
    exported_at_ms INTEGER NOT NULL CHECK(exported_at_ms >= 0),
    -- 0 表示未登记保留期，不表示「立刻消失」。
    retain_until_ms INTEGER NOT NULL DEFAULT 0 CHECK(retain_until_ms >= 0),
    recorded_at_ms INTEGER NOT NULL,
    UNIQUE(company_id, material_id, destination, customer_id, exported_at_ms),
    FOREIGN KEY (material_id) REFERENCES materials(material_id)
);
CREATE INDEX IF NOT EXISTS idx_material_exported_copies_material
    ON material_exported_copies(company_id, material_id, exported_at_ms);
CREATE TRIGGER IF NOT EXISTS material_exported_copies_no_update
BEFORE UPDATE ON material_exported_copies
BEGIN
    SELECT RAISE(ABORT, 'material exported copy is append-only');
END;
CREATE TRIGGER IF NOT EXISTS material_exported_copies_no_delete
BEFORE DELETE ON material_exported_copies
BEGIN
    SELECT RAISE(ABORT, 'material exported copy is append-only');
END;
