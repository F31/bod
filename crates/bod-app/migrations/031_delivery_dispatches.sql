-- P10 1.2：制品分发意图（MP04）。
--
-- 不复用 023 `delivery_send_intents`：那张表是「发一封已审的信」，57 条 CLI 用例
-- 依赖它的草稿/文本修订语义。分发意图绑定的是制品版本、目标判定和实际目的地。
--
-- 为什么是新表而不是给 023 加列：`open` 每次重放全部脚本，`ALTER TABLE ADD COLUMN`
-- 不幂等（017 / 026 已两次踩到）。
--
-- 通道 CHECK 是单向门：SQLite 不能 `ALTER` 改 CHECK。本 Change 只声明「部署」
-- （design D4）。以后加上传/文件发送必须新建表搬数据，不能改这一条。
--
-- 「按通道分列」：目的地不是 JSON。部署通道的目的地是环境标识 + 部署身份两列，
-- 缺一不可。未声明通道（upload / file / 空串）由具名 CHECK 在库层拒绝，
-- 不靠调用方自觉。
--
-- 编号 031：紧接 030 追加。027 已由 1.3 占用（负责人 / 通道策略 / 目标授予 / 逐次批准）；
-- P9 1.11 曾预留 031 给租约代次快照，但该表没有读取路径、P9 已改期，编号收回。
-- 032 仍归 P11 部署纠正。

CREATE TABLE IF NOT EXISTS delivery_dispatches (
    dispatch_id TEXT PRIMARY KEY,
    company_id TEXT NOT NULL,
    project_id TEXT NOT NULL CHECK (length(trim(project_id)) > 0),
    tracking_id TEXT NOT NULL,
    target_id TEXT NOT NULL CHECK (length(trim(target_id)) > 0),
    -- 已接受制品版本。空串不是「还没定」：没版本的分发意图无从对账。
    artifact_revision TEXT NOT NULL CHECK (length(trim(artifact_revision)) > 0),
    -- 受理时该目标的覆盖判定与其所依据的证据修订。空串无法事后恢复「当时凭什么判定」。
    verdict TEXT NOT NULL CHECK (length(trim(verdict)) > 0),
    verdict_evidence_revision TEXT NOT NULL CHECK (length(trim(verdict_evidence_revision)) > 0),
    channel TEXT NOT NULL,
    -- 部署通道的实际目的地：环境标识与部署身份。不用 JSON、不复用 target.environment
    -- 冒充目的地——「发给哪个环境」和「目标记录上的环境名」是两件事，错投用例要分得开。
    dest_environment TEXT NOT NULL DEFAULT '',
    dest_identity TEXT NOT NULL DEFAULT '',
    accepted_by TEXT NOT NULL CHECK (length(trim(accepted_by)) > 0),
    created_at_ms INTEGER NOT NULL,

    FOREIGN KEY (company_id, tracking_id)
        REFERENCES delivery_tracking(company_id, tracking_id),
    FOREIGN KEY (company_id, tracking_id, target_id)
        REFERENCES delivery_targets(company_id, tracking_id, target_id),

    -- 具名：应用层被绕过时，报错能指认是哪条。未声明通道走这一条，不是通用 NOT NULL。
    CONSTRAINT delivery_dispatches_channel_is_declared
        CHECK (channel = 'deploy'),
    -- 每通道一条：部署必须带环境与身份。写成蕴含式，是为了「通道取值」和「该通道字段」
    -- 分开失败——将来若（错误地）有人改了通道 CHECK，这条仍然挡住空目的地。
    CONSTRAINT delivery_dispatches_deploy_destination
        CHECK (
            channel <> 'deploy'
            OR (
                length(trim(dest_environment)) > 0
                AND length(trim(dest_identity)) > 0
            )
        )
);

CREATE UNIQUE INDEX IF NOT EXISTS idx_delivery_dispatches_tenant
    ON delivery_dispatches(company_id, dispatch_id);
CREATE INDEX IF NOT EXISTS idx_delivery_dispatches_target
    ON delivery_dispatches(company_id, tracking_id, target_id, created_at_ms);
