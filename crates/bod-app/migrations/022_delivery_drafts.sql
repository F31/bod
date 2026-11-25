-- P8 §11 / 7.5.3.4：草稿是文本与引用的组合，保存**不产生任何出站动作**。
--
-- 编号说明：021 由 p9（缺口 + 组织代次）保留，本迁移取 022。两张表之间没有依赖，
-- 所以即使 021 在 022 之后才落地（编号插在中间），已应用的本表也不需要重跑或修改。
--
-- 四条取舍：
-- 1. 证据修订不是可选项：没有决定性观察就没有可重验的锚，草稿不能装配。
-- 2. 收件范围、引用与缺口存 JSON 数组文本：它们是有序清单，拆表会让「保存一次草稿」
--    变成多行写入，而这里没有按引用查询的需求（ADR-0005：不为假想查询建表）。
-- 3. 起草者与验收者分开存：`accepted_by` 缺省为空串——草稿自己不验收，
--    把空串留着，等人工验收动作去填（7.4 的 C13）。
-- 4. 状态只有 draft / pending-review；发送不是状态，是另一个操作。

CREATE TABLE IF NOT EXISTS delivery_drafts (
    draft_id TEXT PRIMARY KEY,
    company_id TEXT NOT NULL,
    tracking_id TEXT NOT NULL,
    target_id TEXT NOT NULL,
    purpose TEXT NOT NULL CHECK (length(trim(purpose)) > 0),
    status TEXT NOT NULL DEFAULT 'draft' CHECK (status IN ('draft', 'pending-review')),
    revision INTEGER NOT NULL DEFAULT 1 CHECK (revision >= 1),
    evidence_revision TEXT NOT NULL CHECK (length(trim(evidence_revision)) > 0),
    recipients_json TEXT NOT NULL,
    references_json TEXT NOT NULL,
    gaps_json TEXT NOT NULL,
    text TEXT NOT NULL,
    summary TEXT NOT NULL,
    authored_by TEXT NOT NULL,
    accepted_by TEXT NOT NULL DEFAULT '',
    acceptance_evidence_revision TEXT NOT NULL DEFAULT '',
    created_at_ms INTEGER NOT NULL,
    updated_at_ms INTEGER NOT NULL,
    FOREIGN KEY (company_id, tracking_id)
        REFERENCES delivery_tracking(company_id, tracking_id),
    FOREIGN KEY (company_id, tracking_id, target_id)
        REFERENCES delivery_targets(company_id, tracking_id, target_id)
);
CREATE UNIQUE INDEX IF NOT EXISTS idx_delivery_drafts_tenant
    ON delivery_drafts(company_id, draft_id);
CREATE INDEX IF NOT EXISTS idx_delivery_drafts_target
    ON delivery_drafts(company_id, tracking_id, target_id, created_at_ms);
