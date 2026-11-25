-- P8 §11 / 7.3：主动持续观察的独立委任（T07）。
--
-- 委任回答「谁允许这台机器持续看哪个目标、看到什么时候、按什么频率、花多少预算、
-- 允许做什么、什么情况下必须停」。它与执行指派是两件事：撤掉指派不自动撤委任，
-- 撤掉委任也不等于换人执行。两者混一行，就再也分不清「谁允许看」和「谁负责做」。
--
-- 编号：021=p9、022=草稿、023=发送意图、024=更正对象，本表取 025。
-- 不回头改已发布的 016/017（每次打开都会重放），也不挤进 p9 的 021。
--
-- 三张表都是追加式：到期、预算耗尽、撤权都不是「改写委任」，而是时间或新事件带来的
-- 当前状态。状态由读路径按委托事实 + 观察事实算，不存一个会漂移的 status 列。

CREATE TABLE IF NOT EXISTS observation_delegations (
    delegation_id TEXT PRIMARY KEY,
    company_id TEXT NOT NULL,
    tracking_id TEXT NOT NULL,
    target_id TEXT NOT NULL,
    -- 被委任的主体。撤权按这个 id 生效：revoke_authorization 停用该主体的事实后，
    -- 这条委任下不得再写入新观察，对外结论也不得再充当前结论。
    principal_id TEXT NOT NULL CHECK (length(trim(principal_id)) > 0),
    -- 期限/频率/预算/允许动作/停止条件是委任的六要素里除目标以外的五条。
    -- 频率是相邻两次观察之间允许的最大间隔（秒）；预算是最多允许的观察条数。
    expires_at_ms INTEGER NOT NULL,
    frequency_secs INTEGER NOT NULL CHECK (frequency_secs > 0),
    budget INTEGER NOT NULL CHECK (budget > 0),
    -- JSON 字符串数组。空数组由写入原语拒绝：不写明允许动作就启动观察等于全许可。
    allowed_actions_json TEXT NOT NULL,
    -- JSON 字符串数组。空数组同样拒绝：没有停止条件就没有「什么时候必须停」。
    stop_conditions_json TEXT NOT NULL,
    created_by TEXT NOT NULL,
    correlation_id TEXT NOT NULL,
    decided_at TEXT NOT NULL,
    created_at_ms INTEGER NOT NULL,
    FOREIGN KEY (company_id, tracking_id, target_id)
        REFERENCES delivery_targets(company_id, tracking_id, target_id)
);
CREATE UNIQUE INDEX IF NOT EXISTS idx_observation_delegations_tenant
    ON observation_delegations(company_id, delegation_id);
CREATE INDEX IF NOT EXISTS idx_observation_delegations_target
    ON observation_delegations(company_id, tracking_id, target_id);
CREATE TRIGGER IF NOT EXISTS observation_delegations_no_update
BEFORE UPDATE ON observation_delegations
BEGIN
    SELECT RAISE(ABORT, 'observation_delegations 是追加式对象，禁止 UPDATE');
END;
CREATE TRIGGER IF NOT EXISTS observation_delegations_no_delete
BEFORE DELETE ON observation_delegations
BEGIN
    SELECT RAISE(ABORT, 'observation_delegations 是追加式对象，禁止 DELETE');
END;

-- 撤委任是独立事件，不是把原委任改成 revoked：原记录仍可查「当时允许了什么」。
CREATE TABLE IF NOT EXISTS observation_delegation_revocations (
    company_id TEXT NOT NULL,
    delegation_id TEXT NOT NULL,
    reason TEXT NOT NULL CHECK (length(trim(reason)) > 0),
    revoked_by TEXT NOT NULL,
    correlation_id TEXT NOT NULL,
    decided_at TEXT NOT NULL,
    revoked_at_ms INTEGER NOT NULL,
    PRIMARY KEY (company_id, delegation_id),
    FOREIGN KEY (company_id, delegation_id)
        REFERENCES observation_delegations(company_id, delegation_id)
);
CREATE TRIGGER IF NOT EXISTS observation_delegation_revocations_no_update
BEFORE UPDATE ON observation_delegation_revocations
BEGIN
    SELECT RAISE(ABORT, 'observation_delegation_revocations 是追加式事件，禁止 UPDATE');
END;
CREATE TRIGGER IF NOT EXISTS observation_delegation_revocations_no_delete
BEFORE DELETE ON observation_delegation_revocations
BEGIN
    SELECT RAISE(ABORT, 'observation_delegation_revocations 是追加式事件，禁止 DELETE');
END;

-- 一条持续观察挂在哪个委任下。不改 delivery_observations 的表结构：
-- 老观察没有委任（一次性补证），新观察有，两种事实不会互相污染。
CREATE TABLE IF NOT EXISTS observation_delegation_links (
    company_id TEXT NOT NULL,
    delegation_id TEXT NOT NULL,
    observation_id TEXT NOT NULL,
    recorded_at_ms INTEGER NOT NULL,
    PRIMARY KEY (company_id, delegation_id, observation_id),
    FOREIGN KEY (company_id, delegation_id)
        REFERENCES observation_delegations(company_id, delegation_id),
    -- 父键用 observation_id 单列：016 只把 observation_id 声明为主键，
    -- (company_id, observation_id) 不是唯一键，复合外键在 SQLite 里会直接报
    -- foreign key mismatch（真库用例撞出来的，不是猜的）。
    FOREIGN KEY (observation_id)
        REFERENCES delivery_observations(observation_id)
);
CREATE INDEX IF NOT EXISTS idx_observation_delegation_links_observation
    ON observation_delegation_links(company_id, observation_id);
