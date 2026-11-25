-- P8 §15（v1.3.3 T04）：发送意图必须绑定目标。
--
-- 为什么是「一对一绑定表」而不是给 023 加两列：`SqliteStore::open` 每次打开都会重放
-- 全部迁移脚本，所以每个脚本必须天然幂等。`CREATE TABLE IF NOT EXISTS` 幂等，
-- `ALTER TABLE ADD COLUMN` **不**幂等（SQLite 没有 `IF NOT EXISTS`），第二次打开就报
-- duplicate column。这条判据 017 已经写下（`017_delivery_sources.sql` 第 142—145 行），
-- 018/019 沿用它；改迁移机制要重新论证 25 个脚本的「重放安全」假设，为一个绑定不值当。
--
-- 关联表顺手把强度做真了，三条都是库层约束而不是应用层自觉：
-- 1. `target_id` 上有复合外键指向（公司 + 跟踪项 + 目标），所以「目标属于同一公司同一
--    跟踪项」由外键保证——不需要触发器那种可被 `PRAGMA recursive_triggers` 或批量导入
--    绕过的软约束；
-- 2. 空目标由 CHECK 拒绝（`length(trim(target_id)) > 0`）；
-- 3. `send_intent_id` 是主键：一条意图最多一条绑定，长不出第二份会漂移的真相。
--
-- 代价写清楚：绑定行与意图行在同一事务里两次写入，所以「意图存在而绑定缺失」是可能的
-- （旧库恢复、手工改行）。出站前重验把这种行当作**没有绑定**阻断，不按草稿现查的目标放行。
--
-- 回填幂等：只补还没有绑定的意图行，且只补草稿仍在（复合外键成立）的那些。
-- 编号：021 由 p9 保留，022—025 已用。

CREATE TABLE IF NOT EXISTS delivery_send_intent_bindings (
    send_intent_id TEXT PRIMARY KEY,
    company_id TEXT NOT NULL,
    tracking_id TEXT NOT NULL,
    target_id TEXT NOT NULL CHECK (length(trim(target_id)) > 0),
    project_id TEXT NOT NULL CHECK (length(trim(project_id)) > 0),
    bound_at_ms INTEGER NOT NULL,
    FOREIGN KEY (company_id, send_intent_id)
        REFERENCES delivery_send_intents(company_id, send_intent_id),
    FOREIGN KEY (company_id, tracking_id, target_id)
        REFERENCES delivery_targets(company_id, tracking_id, target_id)
);
CREATE UNIQUE INDEX IF NOT EXISTS idx_send_intent_bindings_tenant
    ON delivery_send_intent_bindings(company_id, send_intent_id);

-- 旧意图回填：目标取草稿（草稿的 `target_id` 不可变），项目取跟踪项。
INSERT INTO delivery_send_intent_bindings (
    send_intent_id, company_id, tracking_id, target_id, project_id, bound_at_ms)
SELECT i.send_intent_id, i.company_id, i.tracking_id, d.target_id, t.project_id, i.created_at_ms
  FROM delivery_send_intents i
  JOIN delivery_drafts d
    ON d.company_id = i.company_id AND d.draft_id = i.draft_id
  JOIN delivery_tracking t
    ON t.company_id = i.company_id AND t.tracking_id = i.tracking_id
 WHERE NOT EXISTS (
        SELECT 1 FROM delivery_send_intent_bindings b
         WHERE b.company_id = i.company_id AND b.send_intent_id = i.send_intent_id);
