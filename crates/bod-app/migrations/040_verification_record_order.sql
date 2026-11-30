-- 历史数据按升级时可见的 rowid 顺序登记；无法重建此前丢失的历史顺序。
CREATE TABLE IF NOT EXISTS verification_record_order (
    seq INTEGER PRIMARY KEY AUTOINCREMENT,
    record_id TEXT NOT NULL UNIQUE REFERENCES verification_records(record_id)
);
INSERT INTO verification_record_order(record_id)
    SELECT v.record_id FROM verification_records v
    WHERE NOT EXISTS (SELECT 1 FROM verification_record_order o WHERE o.record_id=v.record_id)
    ORDER BY v.rowid;
CREATE TRIGGER IF NOT EXISTS verification_record_order_on_insert AFTER INSERT ON verification_records
BEGIN INSERT INTO verification_record_order(record_id) VALUES (NEW.record_id); END;
CREATE TRIGGER IF NOT EXISTS verification_record_order_no_update BEFORE UPDATE ON verification_record_order
BEGIN SELECT RAISE(ABORT, 'immutable verification order'); END;
CREATE TRIGGER IF NOT EXISTS verification_record_order_no_delete BEFORE DELETE ON verification_record_order
BEGIN SELECT RAISE(ABORT, 'immutable verification order'); END;
CREATE TRIGGER IF NOT EXISTS verification_records_no_update BEFORE UPDATE ON verification_records
BEGIN SELECT RAISE(ABORT, 'immutable verification record'); END;
CREATE TRIGGER IF NOT EXISTS verification_records_no_delete BEFORE DELETE ON verification_records
BEGIN SELECT RAISE(ABORT, 'immutable verification record'); END;
