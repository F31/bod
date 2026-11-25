-- P11 2.1：部署纠正意图（T05 / MP-T6）。
--
-- 为什么另起对象而不扩 024 `delivery_corrections`：024 绑的是**发送意图**与替代草稿，
-- 值域是 withdraw / supersede，且 P8 6.2 在观察写入同事务里自动插更正、**没有独立授权**。
-- MP-T6 要的是「关联原动作 + 独立授权 + 双点核验」的新动作，语义与授权链都不同（design D3）。
-- 给 024 加 `kind=deploy` 也不成立：ADD COLUMN 不幂等（D11）。
--
-- 本表只承载「纠正意图」这一件事：
--   原动作标识 → original_dispatch_id（指向 031 的分发意图）
--   目标       → project_id / tracking_id / target_id（必须与原动作一致，见下面的 trigger）
--   获准版本   → approved_revision（本次要落到环境的修订，可与原版本相同＝重部署）
--   独立授权   → grant_id（当前有效的部署授予）+ approval_id（策略要求逐次批准时必填）
--   幂等键     → idempotency_key（同公司内唯一）
--
-- 库层能拦的与拦不了的，分开写清楚：
--   能拦：原动作不存在、目标与原动作不一致、授予不存在/已停用/项目目标目的地不匹配、
--         批准不属于所引用的授予、同一幂等键重复提交、事后改写或删除纠正行。
--   拦不了：「原动作结果未知则先对账」——分发意图没有 unknown 态（031 无状态列，
--         033 的 CHECK 只有 prepared / pending-review），这条判定在 store 层 2.2 做，
--         具体事实源见 design D7。**不在这里建一条永远不会响的 trigger 冒充守卫。**
--   拦不了：「策略要求逐次批准」与否——`requires_approval` 在 027 的策略表，跨表判定留 2.2。
--
-- 编号 032：023 发送意图、024 答复更正、027 授权四表、031 分发意图（P10 1.2）、
-- 033 出站前重验状态（P10 2.2）。P11 1.x 零新表，2.x 才用 032。

CREATE TABLE IF NOT EXISTS delivery_deploy_corrections (
    -- 新的动作标识：纠正是新动作，不改写原分发行。
    correction_id TEXT PRIMARY KEY,
    company_id TEXT NOT NULL,
    project_id TEXT NOT NULL CHECK (length(trim(project_id)) > 0),
    tracking_id TEXT NOT NULL,
    target_id TEXT NOT NULL CHECK (length(trim(target_id)) > 0),
    -- 原动作：保留可追溯性，不复制原行的判定与证据（那些仍在 delivery_dispatches）。
    original_dispatch_id TEXT NOT NULL CHECK (length(trim(original_dispatch_id)) > 0),
    -- 本次要落到环境的修订。空串不是「沿用原版本」：没写清就没有可对照的生效判据。
    approved_revision TEXT NOT NULL CHECK (length(trim(approved_revision)) > 0),
    -- 独立授权：必须指向当前有效的部署授予；逐次批准按策略另填。
    grant_id TEXT NOT NULL CHECK (length(trim(grant_id)) > 0),
    approval_id TEXT,
    -- 幂等键由调用方给出，同公司内唯一（索引见下）。
    idempotency_key TEXT NOT NULL CHECK (length(trim(idempotency_key)) > 0),
    -- 目的地与 031 同形：部署通道必须带环境标识与部署身份，不用 JSON。
    dest_environment TEXT NOT NULL DEFAULT '',
    dest_identity TEXT NOT NULL DEFAULT '',
    requested_by TEXT NOT NULL CHECK (length(trim(requested_by)) > 0),
    correlation_id TEXT NOT NULL DEFAULT '',
    created_at_ms INTEGER NOT NULL,

    FOREIGN KEY (company_id, tracking_id)
        REFERENCES delivery_tracking(company_id, tracking_id),
    FOREIGN KEY (company_id, tracking_id, target_id)
        REFERENCES delivery_targets(company_id, tracking_id, target_id),
    FOREIGN KEY (company_id, original_dispatch_id)
        REFERENCES delivery_dispatches(company_id, dispatch_id),
    FOREIGN KEY (grant_id) REFERENCES dispatch_target_grants(grant_id),
    FOREIGN KEY (approval_id) REFERENCES dispatch_approvals(approval_id),

    CONSTRAINT delivery_deploy_corrections_destination
        CHECK (
            length(trim(dest_environment)) > 0
            AND length(trim(dest_identity)) > 0
        )
);

CREATE UNIQUE INDEX IF NOT EXISTS idx_delivery_deploy_corrections_idem
    ON delivery_deploy_corrections(company_id, idempotency_key);
CREATE INDEX IF NOT EXISTS idx_delivery_deploy_corrections_original
    ON delivery_deploy_corrections(company_id, original_dispatch_id, created_at_ms);

-- 纠正必须真的关联到一条存在且同项目同目标的原动作。FK 只保证「这条分发存在」，
-- 保证不了「值抄错了目标」——错投用例要分得开（031 也是这个理由不复制 target.environment）。
CREATE TRIGGER IF NOT EXISTS delivery_deploy_corrections_matches_original
BEFORE INSERT ON delivery_deploy_corrections
WHEN NOT EXISTS (
    SELECT 1 FROM delivery_dispatches d
     WHERE d.company_id = NEW.company_id
       AND d.dispatch_id = NEW.original_dispatch_id
       AND d.project_id = NEW.project_id
       AND d.tracking_id = NEW.tracking_id
       AND d.target_id = NEW.target_id
)
BEGIN
    SELECT RAISE(ABORT, 'delivery_deploy_corrections: 纠正必须关联原动作，且项目、跟踪项与目标与原动作一致');
END;

-- 授予必须是**当前有效**的那一条，且与本次纠正的项目、目标、目的地完全匹配。
-- FK 只证明「有这条授予」，证明不了「它还生效」——停用后仍能挂上去就是打不响的授权。
CREATE TRIGGER IF NOT EXISTS delivery_deploy_corrections_grant_is_live
BEFORE INSERT ON delivery_deploy_corrections
WHEN NOT EXISTS (
    SELECT 1 FROM dispatch_target_grants g
     WHERE g.grant_id = NEW.grant_id
       AND g.company_id = NEW.company_id
       AND g.project_id = NEW.project_id
       AND g.tracking_id = NEW.tracking_id
       AND g.target_id = NEW.target_id
       AND g.channel = 'deploy'
       AND g.dest_environment = NEW.dest_environment
       AND g.dest_identity = NEW.dest_identity
       AND g.active = 1
)
BEGIN
    SELECT RAISE(ABORT, 'delivery_deploy_corrections: 纠正只能引用当前有效的部署授予，且项目/目标/目的地须一致');
END;

-- 逐次批准若填写，必须属于所引用的那条授予：拿别处的批准来充数，等于绕过审批。
CREATE TRIGGER IF NOT EXISTS delivery_deploy_corrections_approval_fits_grant
BEFORE INSERT ON delivery_deploy_corrections
WHEN NEW.approval_id IS NOT NULL
 AND NOT EXISTS (
    SELECT 1 FROM dispatch_approvals a
     WHERE a.approval_id = NEW.approval_id
       AND a.company_id = NEW.company_id
       AND a.project_id = NEW.project_id
       AND a.grant_id = NEW.grant_id
)
BEGIN
    SELECT RAISE(ABORT, 'delivery_deploy_corrections: 逐次批准必须属于所引用的授予，不得跨授予借用');
END;

-- 纠正是追加式对象：登记后不改写，纠错了再追加一条（与 024 同一口径）。
-- 原动作 `delivery_dispatches` 也一并保护：更正不得回头改原行。
CREATE TRIGGER IF NOT EXISTS delivery_deploy_corrections_no_update
BEFORE UPDATE ON delivery_deploy_corrections
BEGIN
    SELECT RAISE(ABORT, 'delivery_deploy_corrections 是追加式对象，禁止 UPDATE');
END;
CREATE TRIGGER IF NOT EXISTS delivery_deploy_corrections_no_delete
BEFORE DELETE ON delivery_deploy_corrections
BEGIN
    SELECT RAISE(ABORT, 'delivery_deploy_corrections 是追加式对象，禁止 DELETE');
END;
