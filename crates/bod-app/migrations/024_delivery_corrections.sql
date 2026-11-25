-- P8 §11 / 7.2.1：已外发答复的更正对象（T05）。
--
-- 与草稿、发送意图的分工：草稿是「准备发什么」，发送意图是「受理了哪一版」，
-- 更正对象是「那一版现在要撤回 / 由哪一版替代」。三者都是追加对象，
-- 原答复、原证据引用与原时点确认都不改写。
--
-- 编号：021=p9、022=草稿、023=发送意图，本表取 024；不回头改已发布的 016/017。
-- 025 留给观察委任。

CREATE TABLE IF NOT EXISTS delivery_corrections (
    correction_id TEXT PRIMARY KEY,
    company_id TEXT NOT NULL,
    tracking_id TEXT NOT NULL,
    -- 被更正的是已受理的发送意图；仓里没有渠道回执，故不声称「已确认送达」。
    previous_send_intent_id TEXT NOT NULL,
    operation TEXT NOT NULL CHECK (operation IN ('withdraw', 'supersede')),
    reason TEXT NOT NULL CHECK (length(trim(reason)) > 0),
    -- 受影响目标 ID 数组（JSON）。目标身份在 delivery_targets，不在这里复制第二份。
    affected_json TEXT NOT NULL,
    -- 由系统按「已知下游能否穷举」判定，调用方不得声明。当前无渠道登记表，
    -- 任何有限列表都不能证明穷举，所以生产入口恒写 partial；complete 留给登记表接线后。
    coverage TEXT NOT NULL CHECK (coverage IN ('complete', 'partial')),
    replacement_draft_id TEXT NOT NULL DEFAULT '',
    created_by TEXT NOT NULL,
    correlation_id TEXT NOT NULL,
    decided_at TEXT NOT NULL,
    created_at_ms INTEGER NOT NULL,
    FOREIGN KEY (company_id, tracking_id)
        REFERENCES delivery_tracking(company_id, tracking_id),
    FOREIGN KEY (company_id, previous_send_intent_id)
        REFERENCES delivery_send_intents(company_id, send_intent_id),
    CHECK (
        (operation = 'supersede' AND length(trim(replacement_draft_id)) > 0)
        OR (operation = 'withdraw' AND replacement_draft_id = '')
    )
);
CREATE UNIQUE INDEX IF NOT EXISTS idx_delivery_corrections_tenant
    ON delivery_corrections(company_id, correction_id);
CREATE INDEX IF NOT EXISTS idx_delivery_corrections_previous
    ON delivery_corrections(company_id, tracking_id, previous_send_intent_id);

-- 更正对象是追加的：更正一旦登记，内容不改写；更正错了就再追加一条。
CREATE TRIGGER IF NOT EXISTS delivery_corrections_no_update
BEFORE UPDATE ON delivery_corrections
BEGIN
    SELECT RAISE(ABORT, 'delivery_corrections 是追加式对象，禁止 UPDATE');
END;
CREATE TRIGGER IF NOT EXISTS delivery_corrections_no_delete
BEFORE DELETE ON delivery_corrections
BEGIN
    SELECT RAISE(ABORT, 'delivery_corrections 是追加式对象，禁止 DELETE');
END;

-- 每个已知下游各自一份可重试状态。更正对象的完成与否不取决于这些行的猜测：
-- 仓里没有渠道适配器，行只表示「仍需通知」，不表示已经发过通知。
CREATE TABLE IF NOT EXISTS delivery_correction_downstreams (
    company_id TEXT NOT NULL,
    correction_id TEXT NOT NULL,
    downstream_ref TEXT NOT NULL CHECK (length(trim(downstream_ref)) > 0),
    status TEXT NOT NULL DEFAULT 'pending'
        CHECK (status IN ('pending', 'confirmed', 'failed')),
    note TEXT NOT NULL DEFAULT '',
    attempt_count INTEGER NOT NULL DEFAULT 0 CHECK (attempt_count >= 0),
    updated_at_ms INTEGER NOT NULL,
    PRIMARY KEY (company_id, correction_id, downstream_ref),
    FOREIGN KEY (company_id, correction_id)
        REFERENCES delivery_corrections(company_id, correction_id)
);
