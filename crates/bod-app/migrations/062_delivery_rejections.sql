-- V1.6.1 切片 1 / 2.3：人工拒绝终止结局（任务 2.3 ④）。
-- 权威：协作规范 v1.6.1 §二之五·2、客户端设计切片 1 · v0.6 §3.2。
--
-- 为什么另开一张表，而不在 024 的 delivery_corrections.operation 里加 'reject'：
--
-- 1) 024 的 CHECK 约束是 operation IN ('withdraw','supersede')，SQLite 无法 ALTER CHECK，
--    要改就得重建这张带 4 个索引、2 个触发器、2 个外键、还有下游子表的老表。本仓迁移史
--    从无重建先例，策略是「只追加、不改既有表」。为一个枚举值做不可逆 DDL 不值得。
--
-- 2) 人工拒绝在领域上是一类终止更正，与 withdraw/supersede 同族，故本表字段与 024 对齐
--    （读侧 list_corrections UNION 后上层看到统一更正流）。但拒绝是终局，没有「通知下游」
--    语义，所以本表不带 downstreams 子表，coverage 恒 partial、status 恒 open（没有渠道回执）。
--
-- 3) 追加式：与 024 一致，不给 UPDATE / DELETE——终止原因一旦登记就不改写，拒绝错了就再
--    追加一条新的决定，不抹掉历史。
--
-- CREATE TABLE/INDEX/TRIGGER 均 IF NOT EXISTS，脚本可重放；无破坏性 DDL。

CREATE TABLE IF NOT EXISTS delivery_rejections (
    correction_id TEXT PRIMARY KEY CHECK(length(trim(correction_id)) > 0),
    company_id TEXT NOT NULL CHECK(length(trim(company_id)) > 0),
    tracking_id TEXT NOT NULL CHECK(length(trim(tracking_id)) > 0),
    -- 被拒绝的是已受理的那份答复；精确指向它，不按跟踪项模糊匹配。
    previous_send_intent_id TEXT NOT NULL CHECK(length(trim(previous_send_intent_id)) > 0),
    -- 本表只存人工拒绝，operation 恒 'reject'；写死在 CHECK 里，不给调用方声明别的类型。
    operation TEXT NOT NULL DEFAULT 'reject' CHECK (operation = 'reject'),
    reason TEXT NOT NULL CHECK(length(trim(reason)) > 0),
    affected_json TEXT NOT NULL,
    coverage TEXT NOT NULL DEFAULT 'partial' CHECK (coverage = 'partial'),
    -- 人工拒绝不是替代：没有新草稿，这一列恒空（与 withdraw 一致）。
    replacement_draft_id TEXT NOT NULL DEFAULT '' CHECK (replacement_draft_id = ''),
    created_by TEXT NOT NULL CHECK(length(trim(created_by)) > 0),
    correlation_id TEXT NOT NULL CHECK(length(trim(correlation_id)) > 0),
    decided_at TEXT NOT NULL CHECK(length(trim(decided_at)) > 0),
    created_at_ms INTEGER NOT NULL CHECK(created_at_ms >= 0),
    FOREIGN KEY (company_id, tracking_id)
        REFERENCES delivery_tracking(company_id, tracking_id),
    FOREIGN KEY (company_id, previous_send_intent_id)
        REFERENCES delivery_send_intents(company_id, send_intent_id)
);
CREATE UNIQUE INDEX IF NOT EXISTS idx_delivery_rejections_tenant
    ON delivery_rejections(company_id, correction_id);
CREATE INDEX IF NOT EXISTS idx_delivery_rejections_previous
    ON delivery_rejections(company_id, tracking_id, previous_send_intent_id);

CREATE TRIGGER IF NOT EXISTS delivery_rejections_no_update
BEFORE UPDATE ON delivery_rejections
BEGIN
    SELECT RAISE(ABORT, 'delivery_rejections 是追加式对象，禁止 UPDATE');
END;
CREATE TRIGGER IF NOT EXISTS delivery_rejections_no_delete
BEFORE DELETE ON delivery_rejections
BEGIN
    SELECT RAISE(ABORT, 'delivery_rejections 是追加式对象，禁止 DELETE');
END;
