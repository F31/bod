-- P10 2.2：分发出站前重验的状态。
--
-- 不能给 031 加 status 列：`open` 每次重放全部脚本，`ALTER TABLE ADD COLUMN`
-- 不幂等。032 归 P11 部署纠正，本表取 033。
--
-- 与发送意图同形：prepared 可重验；pending-review 表示本次已改状态并写过
-- block-dispatch 审计（SEND_BLOCKED 语义）。不写 outbox。
--
-- 回填：031 已有的分发行补一条 prepared，幂等。

CREATE TABLE IF NOT EXISTS delivery_dispatch_reviews (
    dispatch_id TEXT PRIMARY KEY,
    company_id TEXT NOT NULL,
    status TEXT NOT NULL DEFAULT 'prepared'
        CHECK (status IN ('prepared', 'pending-review')),
    block_reason TEXT NOT NULL DEFAULT '',
    checked_at_ms INTEGER NOT NULL,
    FOREIGN KEY (company_id, dispatch_id)
        REFERENCES delivery_dispatches(company_id, dispatch_id)
);
CREATE UNIQUE INDEX IF NOT EXISTS idx_delivery_dispatch_reviews_tenant
    ON delivery_dispatch_reviews(company_id, dispatch_id);
CREATE INDEX IF NOT EXISTS idx_delivery_dispatch_reviews_status
    ON delivery_dispatch_reviews(company_id, status);

INSERT INTO delivery_dispatch_reviews (
    dispatch_id, company_id, status, block_reason, checked_at_ms)
SELECT d.dispatch_id, d.company_id, 'prepared', '', d.created_at_ms
  FROM delivery_dispatches d
 WHERE NOT EXISTS (
        SELECT 1 FROM delivery_dispatch_reviews r
         WHERE r.dispatch_id = d.dispatch_id);
