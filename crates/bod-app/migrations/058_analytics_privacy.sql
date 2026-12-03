-- V1.6.1 切片 1 / PRIV-T1：产品统计的开关与独立待发队列。
-- 权威：规范 §二之六、架构规格 §4.9「用途清单、存储与发行」。
-- 产品统计默认关闭；关闭时停止新事件并清空待发队列。本队列与业务
-- outbox_deliveries 物理分离，禁用统计不影响业务证据账本与业务 Outbox。
-- 认证信息不用于生成统计身份：队列只收固定白名单字段，没有 principal 列。
-- CREATE TABLE/INDEX 均 IF NOT EXISTS，脚本可重放。
CREATE TABLE IF NOT EXISTS analytics_settings (
    company_id TEXT PRIMARY KEY CHECK(length(trim(company_id)) > 0),
    enabled INTEGER NOT NULL DEFAULT 0 CHECK(enabled IN (0, 1)),
    endpoint TEXT NOT NULL DEFAULT '',
    sent_count INTEGER NOT NULL DEFAULT 0 CHECK(sent_count >= 0),
    retry_count INTEGER NOT NULL DEFAULT 0 CHECK(retry_count >= 0),
    dropped_count INTEGER NOT NULL DEFAULT 0 CHECK(dropped_count >= 0),
    updated_at_ms INTEGER NOT NULL CHECK(updated_at_ms >= 0)
);
CREATE TABLE IF NOT EXISTS analytics_queue (
    event_id TEXT PRIMARY KEY CHECK(length(trim(event_id)) > 0),
    company_id TEXT NOT NULL CHECK(length(trim(company_id)) > 0),
    category TEXT NOT NULL CHECK(length(trim(category)) > 0),
    component TEXT NOT NULL CHECK(length(trim(component)) > 0),
    outcome TEXT NOT NULL CHECK(length(trim(outcome)) > 0),
    duration_ms INTEGER NOT NULL CHECK(duration_ms >= 0),
    queued_at_ms INTEGER NOT NULL CHECK(queued_at_ms >= 0)
);
CREATE INDEX IF NOT EXISTS analytics_queue_company_idx
    ON analytics_queue(company_id, queued_at_ms);
