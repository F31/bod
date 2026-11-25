-- P10 1.3：分发授权三处授予 + 负责人。
--
-- 规格（delivery-dispatch）：通道须被项目策略允许；具体目标与目的地须由有权审批者
-- 授权；策略要求逐次批准时记录该批准。三者 MUST 分开保存。
--
-- 四张表，各一件事：
-- 1. project_owners          有权审批者（也是策略维护人）。FK 到 project_members。
-- 2. project_channel_policies 项目允许哪些通道、是否要逐次批准。不含「谁维护」。
-- 3. dispatch_target_grants   哪个目标+目的地被授予。granted_by FK 到 owners。
-- 4. dispatch_approvals       每一次批准。追加式。approver FK 到 owners，对象是 grant。
--
-- 不把三者压进一列 kind：那样「策略允许了但目标没授」和「目标授了但没批准」
-- 会变成同一行的不同取值，缺哪一项从库结构上看不出来。
--
-- 不复用 management_appointments：那是宿主→Agent 的执行授权，不是项目确认权。
-- 不给 project_members 加 role：加列不幂等，且会把成员身份与确认权压进一行。
--
-- 编号 027：阶段 0 留给本切片。插在 026 与 028 之间（数组顺序即应用顺序）。
-- 不引用 031：批准对象是目标授予，不是分发意图；027 若 FK 到 031，新库会在
-- 031 建表前执行 027 而失败。
-- 通道 CHECK 与 031 同一单向门：只允许 deploy。
-- scope_revocations 不在本切片（design D2，归 MP-T5）。

CREATE TABLE IF NOT EXISTS project_owners (
    company_id TEXT NOT NULL,
    project_id TEXT NOT NULL,
    principal_id TEXT NOT NULL,
    revision INTEGER NOT NULL CHECK (revision >= 1),
    active INTEGER NOT NULL DEFAULT 1 CHECK (active IN (0, 1)),
    updated_at_ms INTEGER NOT NULL,
    PRIMARY KEY (company_id, project_id, principal_id),
    CHECK (length(trim(project_id)) > 0),
    CHECK (length(trim(principal_id)) > 0),
    FOREIGN KEY (company_id, project_id, principal_id)
        REFERENCES project_members(company_id, project_id, principal_id)
);

CREATE INDEX IF NOT EXISTS idx_project_owners_active
    ON project_owners(company_id, project_id, active);

CREATE TABLE IF NOT EXISTS project_channel_policies (
    company_id TEXT NOT NULL,
    project_id TEXT NOT NULL,
    channel TEXT NOT NULL,
    enabled INTEGER NOT NULL DEFAULT 1 CHECK (enabled IN (0, 1)),
    -- 1 = 该通道上每次目标授予还要留下一条批准。默认 1：缺批准不得当成已放行。
    requires_approval INTEGER NOT NULL DEFAULT 1 CHECK (requires_approval IN (0, 1)),
    revision INTEGER NOT NULL CHECK (revision >= 1),
    updated_at_ms INTEGER NOT NULL,
    PRIMARY KEY (company_id, project_id, channel),
    CHECK (length(trim(project_id)) > 0),
    CONSTRAINT project_channel_policies_channel_is_declared
        CHECK (channel = 'deploy')
);

CREATE TABLE IF NOT EXISTS dispatch_target_grants (
    grant_id TEXT PRIMARY KEY,
    company_id TEXT NOT NULL,
    project_id TEXT NOT NULL,
    tracking_id TEXT NOT NULL,
    target_id TEXT NOT NULL,
    channel TEXT NOT NULL,
    dest_environment TEXT NOT NULL DEFAULT '',
    dest_identity TEXT NOT NULL DEFAULT '',
    granted_by TEXT NOT NULL,
    revision INTEGER NOT NULL CHECK (revision >= 1),
    active INTEGER NOT NULL DEFAULT 1 CHECK (active IN (0, 1)),
    updated_at_ms INTEGER NOT NULL,
    FOREIGN KEY (company_id, tracking_id, target_id)
        REFERENCES delivery_targets(company_id, tracking_id, target_id),
    FOREIGN KEY (company_id, project_id, granted_by)
        REFERENCES project_owners(company_id, project_id, principal_id),
    CONSTRAINT dispatch_target_grants_channel_is_declared
        CHECK (channel = 'deploy'),
    CONSTRAINT dispatch_target_grants_deploy_destination
        CHECK (
            channel <> 'deploy'
            OR (
                length(trim(dest_environment)) > 0
                AND length(trim(dest_identity)) > 0
            )
        )
);

CREATE UNIQUE INDEX IF NOT EXISTS idx_dispatch_target_grants_dest
    ON dispatch_target_grants(
        company_id, tracking_id, target_id, channel, dest_environment, dest_identity);

CREATE TABLE IF NOT EXISTS dispatch_approvals (
    approval_id TEXT PRIMARY KEY,
    company_id TEXT NOT NULL,
    project_id TEXT NOT NULL,
    grant_id TEXT NOT NULL,
    approver_id TEXT NOT NULL,
    decided_at_ms INTEGER NOT NULL,
    note TEXT NOT NULL DEFAULT '',
    FOREIGN KEY (grant_id) REFERENCES dispatch_target_grants(grant_id),
    FOREIGN KEY (company_id, project_id, approver_id)
        REFERENCES project_owners(company_id, project_id, principal_id),
    CHECK (length(trim(grant_id)) > 0),
    CHECK (length(trim(approver_id)) > 0)
);

CREATE INDEX IF NOT EXISTS idx_dispatch_approvals_grant
    ON dispatch_approvals(company_id, grant_id, decided_at_ms);

CREATE TRIGGER IF NOT EXISTS dispatch_approvals_no_update
BEFORE UPDATE ON dispatch_approvals
BEGIN
    SELECT RAISE(ABORT, 'dispatch_approvals 是追加式记录，禁止 UPDATE');
END;
CREATE TRIGGER IF NOT EXISTS dispatch_approvals_no_delete
BEFORE DELETE ON dispatch_approvals
BEGIN
    SELECT RAISE(ABORT, 'dispatch_approvals 是追加式记录，禁止 DELETE');
END;
