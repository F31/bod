-- V1.6.1 切片 1 / PRIV-T2：处置回执与恢复顺序（任务 1.5）。
-- 权威：规范 v1.6.1 §二之六、架构规格 v1.6.1 §4.9、客户端设计 v0.6 §3.9（PRIV-T2）。
--
-- 两件事在这张脚本里立住：
--
-- 1) 回执是**当时写下的记录**，不是事后重算的视图。规格要求「重连后读回的回执
--    与首次一致」，按需重算会随环境漂移（备份到期了、缓存被清了），于是同一次
--    处置前后读出两种结果——那不是回执，是再次观测。所以回执按处置落库，
--    每项结论连同观测时刻一起冻结。
--
-- 2) 恢复顺序有水位。恢复备份会把「撤销 / 删除」这些后续事务日志里的记录抹掉，
--    所以开放读之前必须先重放台账，并且能说清水位是否可信。水位不可确认时
--    reads_state 只能是 restricted——默认放行等于用一份旧备份悄悄复活已撤销的读权。
--
-- 三张表都追加式：回执与恢复批一旦写下不得改写，否则「当时说了什么」无从追责。
-- CREATE TABLE/INDEX 均 IF NOT EXISTS，脚本可重放；无破坏性 DDL。

CREATE TABLE IF NOT EXISTS material_disposal_receipts (
    receipt_id TEXT PRIMARY KEY CHECK(length(trim(receipt_id)) > 0),
    -- 一次处置一条回执。UNIQUE 让重复记账在数据库层就被挡掉，
    -- 不依赖应用层「记得先查一下」。
    disposal_id TEXT NOT NULL UNIQUE CHECK(length(trim(disposal_id)) > 0),
    company_id TEXT NOT NULL CHECK(length(trim(company_id)) > 0),
    action TEXT NOT NULL
        CHECK (action IN ('remove-reference', 'revoke-access', 'delete-material')),
    -- 与台账同口径：被门禁拒绝的处置也有回执，只是逐项结论都是「没做」。
    outcome TEXT NOT NULL CHECK (outcome IN ('applied', 'refused')),
    -- complete = 1 仅当每一项都拿到「已清理」。部分清理写成全量是这类功能最常见的谎。
    complete INTEGER NOT NULL DEFAULT 0 CHECK (complete IN (0, 1)),
    -- 决定时刻与观测时刻分开：观测可能晚于决定（异步清理），回执要能说出差多久。
    decided_at_ms INTEGER NOT NULL CHECK(decided_at_ms >= 0),
    observed_at_ms INTEGER NOT NULL CHECK(observed_at_ms >= 0),
    note TEXT NOT NULL DEFAULT ''
);
CREATE INDEX IF NOT EXISTS idx_material_receipts_company
    ON material_disposal_receipts(company_id, observed_at_ms);

CREATE TABLE IF NOT EXISTS material_receipt_items (
    receipt_id TEXT NOT NULL CHECK(length(trim(receipt_id)) > 0),
    area TEXT NOT NULL CHECK (area IN (
        'other-targets',
        'shared-access',
        'cache',
        'index',
        'backups',
        'exported-copies',
        'retention'
    )),
    -- 四态 + 待核对：
    --   cleared     已清理
    --   pending     待清理（还没做，但有明确做法）
    --   scheduled   到期处理（有到期时刻，到期后才消失）
    --   irreversible 无法撤回（离开本系统控制范围，例如已导出的副本、第三方留存）
    --   unconfirmed 待核对（没有登记、无法确认，进度未明时保留在这一态）
    state TEXT NOT NULL CHECK (state IN (
        'cleared',
        'pending',
        'scheduled',
        'irreversible',
        'unconfirmed'
    )),
    -- 仅 scheduled 有意义；0 表示没有确定时刻。禁止用 0 冒充「很快」。
    due_at_ms INTEGER NOT NULL DEFAULT 0 CHECK(due_at_ms >= 0),
    detail TEXT NOT NULL DEFAULT '',
    -- 被裁剪的条目只保留「有这件事」与条数，不落无权客户的名字。
    redacted INTEGER NOT NULL DEFAULT 0 CHECK (redacted IN (0, 1)),
    -- 预览里的原始顺序。读回时按它排，回执才是「同一份」，而不是按字母重排过的集合。
    position INTEGER NOT NULL DEFAULT 0 CHECK(position >= 0),
    PRIMARY KEY (receipt_id, area)
);

CREATE TABLE IF NOT EXISTS material_recovery_runs (
    run_id TEXT PRIMARY KEY CHECK(length(trim(run_id)) > 0),
    company_id TEXT NOT NULL CHECK(length(trim(company_id)) > 0),
    opened_at_ms INTEGER NOT NULL CHECK(opened_at_ms >= 0),
    closed_at_ms INTEGER NOT NULL DEFAULT 0 CHECK(closed_at_ms >= 0),
    -- 备份自报的水位（0 = 没报）。重放只针对水位之后的台账。
    backup_through_ms INTEGER NOT NULL DEFAULT 0 CHECK(backup_through_ms >= 0),
    -- 实际重放到的台账位置（本次重放的最大 created_at_ms；0 = 没有可重放的记录）。
    replayed_through_ms INTEGER NOT NULL DEFAULT 0 CHECK(replayed_through_ms >= 0),
    replayed_count INTEGER NOT NULL DEFAULT 0 CHECK(replayed_count >= 0),
    -- 水位是否可信。不可信时 reads_state 必须是 restricted。
    watermark_known INTEGER NOT NULL DEFAULT 0 CHECK (watermark_known IN (0, 1)),
    reads_state TEXT NOT NULL CHECK (reads_state IN ('restricted', 'open')),
    actor_id TEXT NOT NULL CHECK(length(trim(actor_id)) > 0),
    note TEXT NOT NULL DEFAULT ''
);
CREATE INDEX IF NOT EXISTS idx_material_recovery_runs_company
    ON material_recovery_runs(company_id, opened_at_ms);

-- 回执写给谁看：改写一条已经发出的回执，等于让「当时说了什么」变成可编辑。
CREATE TRIGGER IF NOT EXISTS material_disposal_receipt_no_update
BEFORE UPDATE ON material_disposal_receipts
BEGIN
    SELECT RAISE(ABORT, 'material disposal receipt is append-only');
END;

CREATE TRIGGER IF NOT EXISTS material_disposal_receipt_no_delete
BEFORE DELETE ON material_disposal_receipts
BEGIN
    SELECT RAISE(ABORT, 'material disposal receipt is append-only');
END;

CREATE TRIGGER IF NOT EXISTS material_receipt_item_no_update
BEFORE UPDATE ON material_receipt_items
BEGIN
    SELECT RAISE(ABORT, 'material receipt item is append-only');
END;

CREATE TRIGGER IF NOT EXISTS material_receipt_item_no_delete
BEFORE DELETE ON material_receipt_items
BEGIN
    SELECT RAISE(ABORT, 'material receipt item is append-only');
END;

-- 恢复批是历史：水位判断被改写一次，事后就无法解释「当时为什么放行」。
CREATE TRIGGER IF NOT EXISTS material_recovery_run_no_update
BEFORE UPDATE ON material_recovery_runs
BEGIN
    SELECT RAISE(ABORT, 'material recovery run is append-only');
END;

CREATE TRIGGER IF NOT EXISTS material_recovery_run_no_delete
BEFORE DELETE ON material_recovery_runs
BEGIN
    SELECT RAISE(ABORT, 'material recovery run is append-only');
END;
