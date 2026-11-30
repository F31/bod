-- 认领时的目标快照由调用方提供；不是 Git 读取或验证的证明。
CREATE TABLE IF NOT EXISTS merge_queue_target_observations (
    company_id TEXT NOT NULL,
    request_id TEXT NOT NULL,
    queue_version INTEGER NOT NULL CHECK(queue_version > 1),
    target_head TEXT NOT NULL CHECK(length(target_head) IN (40,64) AND target_head NOT GLOB '*[^0-9a-f]*'),
    PRIMARY KEY(company_id, request_id, queue_version),
    FOREIGN KEY(company_id, request_id) REFERENCES merge_queue_items(company_id, request_id)
);
CREATE TRIGGER IF NOT EXISTS merge_queue_observations_no_update BEFORE UPDATE ON merge_queue_target_observations BEGIN SELECT RAISE(ABORT, 'immutable merge observation'); END;
CREATE TRIGGER IF NOT EXISTS merge_queue_observations_no_delete BEFORE DELETE ON merge_queue_target_observations BEGIN SELECT RAISE(ABORT, 'immutable merge observation'); END;
