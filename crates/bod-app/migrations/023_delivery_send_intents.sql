-- P8 §11 / 7.5.3.5：发送意图台账。
--
-- 与 outbox_deliveries 的分工：outbox 记「要发什么、发到哪里、渠道回包状态」；
-- 本表记「已审的哪一版、谁受理、出站点重验到哪一步、对账到哪一步」。
-- 两者都不记「渠道已送达」——那是渠道查证结果，本仓没有渠道调用点，不造这一列。
--
-- 编号：021 留给 p9，022 是草稿，本表取 023。三张表互不依赖。

CREATE TABLE IF NOT EXISTS delivery_send_intents (
    send_intent_id TEXT PRIMARY KEY,
    company_id TEXT NOT NULL,
    tracking_id TEXT NOT NULL,
    draft_id TEXT NOT NULL,
    target_channel TEXT NOT NULL CHECK (length(trim(target_channel)) > 0),
    text_revision INTEGER NOT NULL CHECK (text_revision >= 1),
    evidence_revision TEXT NOT NULL CHECK (length(trim(evidence_revision)) > 0),
    status TEXT NOT NULL DEFAULT 'prepared'
        CHECK (status IN ('prepared', 'pending-review', 'reconciling')),
    block_reason TEXT NOT NULL DEFAULT '',
    reconcile_note TEXT NOT NULL DEFAULT '',
    accepted_by TEXT NOT NULL,
    created_at_ms INTEGER NOT NULL,
    updated_at_ms INTEGER NOT NULL,
    FOREIGN KEY (company_id, draft_id) REFERENCES delivery_drafts(company_id, draft_id)
);
CREATE UNIQUE INDEX IF NOT EXISTS idx_delivery_send_intents_tenant
    ON delivery_send_intents(company_id, send_intent_id);
CREATE INDEX IF NOT EXISTS idx_delivery_send_intents_draft
    ON delivery_send_intents(company_id, tracking_id, draft_id);
