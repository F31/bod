-- V1.6.1 切片 1 / PRIV-T2：材料处置三分开。
-- 权威：规范 v1.6.1 §二之六「材料、审计与组织经验」、架构规格 v1.6.1 §4.9、
-- 客户端设计 v0.6 §3.9（PRIV-T2）。
--
-- 三件事各自登记，互不级联——没有一个「删除」按钮顺手执行另外两件：
--   1) 从目标移除引用：只关掉该目标对该材料的读权。引用行置 active = 0 而不删，
--      因为「这个目标曾经引用过什么」本身就是审计要回答的问题。
--   2) 撤销共享访问：独立于引用。撤掉某主体的共享读权，引用记录一行不动；
--      反过来，移除引用也不撤销共享访问——两件都做才断得干净，所以必须分开登记。
--   3) 删除源材料：仅在无有效引用且保留期已过时执行。删除只把 materials.state
--      标成 deleted，不删台账；引用与访问历史仍然可查。
--
-- 三个动作无论成败都写 material_disposals：拒绝也要留痕，否则「谁试过删、
-- 因为什么没删掉」事后无从查证。恢复路径先重放这三类记录再开放读取（任务 1.5）。
--
-- CREATE TABLE/INDEX 均 IF NOT EXISTS，脚本可重放；无破坏性 DDL。

CREATE TABLE IF NOT EXISTS materials (
    material_id TEXT PRIMARY KEY CHECK(length(trim(material_id)) > 0),
    company_id TEXT NOT NULL CHECK(length(trim(company_id)) > 0),
    project_id TEXT NOT NULL CHECK(length(trim(project_id)) > 0),
    -- 材料归属客户。空串表示内部材料，不参与跨客户裁剪。
    customer_id TEXT NOT NULL DEFAULT '',
    -- 源内容位置（CAS 摘要或外部存储引用）。删除材料不抹掉它：
    -- 「曾经有一份内容、现在已不存在」与「从来没有过」是两件事。
    storage_ref TEXT NOT NULL CHECK(length(trim(storage_ref)) > 0),
    -- 保留期截止。0 表示未设保留期（可随时删除）；> 0 时未到期不得删除。
    retain_until_ms INTEGER NOT NULL DEFAULT 0 CHECK(retain_until_ms >= 0),
    state TEXT NOT NULL DEFAULT 'present' CHECK (state IN ('present', 'deleted')),
    created_at_ms INTEGER NOT NULL CHECK(created_at_ms >= 0),
    deleted_at_ms INTEGER NOT NULL DEFAULT 0 CHECK(deleted_at_ms >= 0)
);
CREATE INDEX IF NOT EXISTS idx_materials_company
    ON materials(company_id, project_id, material_id);

CREATE TABLE IF NOT EXISTS material_references (
    reference_id TEXT PRIMARY KEY CHECK(length(trim(reference_id)) > 0),
    company_id TEXT NOT NULL CHECK(length(trim(company_id)) > 0),
    project_id TEXT NOT NULL CHECK(length(trim(project_id)) > 0),
    target_id TEXT NOT NULL CHECK(length(trim(target_id)) > 0),
    material_id TEXT NOT NULL CHECK(length(trim(material_id)) > 0),
    -- 目标归属客户。裁剪与「乙仍可核验」的判定靠它，不在读的时候临时反查目标表：
    -- 目标被删除或搬迁后，历史引用仍要能回答「当时属于哪个客户」。
    customer_id TEXT NOT NULL DEFAULT '',
    added_by TEXT NOT NULL CHECK(length(trim(added_by)) > 0),
    added_at_ms INTEGER NOT NULL CHECK(added_at_ms >= 0),
    active INTEGER NOT NULL DEFAULT 1 CHECK(active IN (0, 1)),
    removed_by TEXT NOT NULL DEFAULT '',
    removed_at_ms INTEGER NOT NULL DEFAULT 0 CHECK(removed_at_ms >= 0),
    -- 同一目标对同一材料只有一条引用：重复挂引用是幂等的，
    -- 不然「移除」只关掉一条，另一条仍是有效引用，删除门禁会被绕过。
    UNIQUE(company_id, target_id, material_id)
);
CREATE INDEX IF NOT EXISTS idx_material_references_material
    ON material_references(company_id, material_id, active);
CREATE INDEX IF NOT EXISTS idx_material_references_target
    ON material_references(company_id, target_id, active);

CREATE TABLE IF NOT EXISTS material_access_grants (
    grant_id TEXT PRIMARY KEY CHECK(length(trim(grant_id)) > 0),
    company_id TEXT NOT NULL CHECK(length(trim(company_id)) > 0),
    material_id TEXT NOT NULL CHECK(length(trim(material_id)) > 0),
    principal_id TEXT NOT NULL CHECK(length(trim(principal_id)) > 0),
    active INTEGER NOT NULL DEFAULT 1 CHECK(active IN (0, 1)),
    granted_at_ms INTEGER NOT NULL CHECK(granted_at_ms >= 0),
    revoked_by TEXT NOT NULL DEFAULT '',
    revoked_at_ms INTEGER NOT NULL DEFAULT 0 CHECK(revoked_at_ms >= 0),
    -- 一个主体对同一材料只有一条共享访问：再授予是幂等的，撤权才有确定对象。
    UNIQUE(company_id, material_id, principal_id)
);

CREATE TABLE IF NOT EXISTS material_disposals (
    disposal_id TEXT PRIMARY KEY CHECK(length(trim(disposal_id)) > 0),
    company_id TEXT NOT NULL CHECK(length(trim(company_id)) > 0),
    action TEXT NOT NULL
        CHECK (action IN ('remove-reference', 'revoke-access', 'delete-material')),
    material_id TEXT NOT NULL CHECK(length(trim(material_id)) > 0),
    -- 引用与访问各有自己的对象；删除材料两者都为空。
    target_id TEXT NOT NULL DEFAULT '',
    principal_id TEXT NOT NULL DEFAULT '',
    actor_id TEXT NOT NULL CHECK(length(trim(actor_id)) > 0),
    -- applied：已生效；refused：被门禁拒绝。拒绝也留痕——「试着删过但没删掉」
    -- 与「从来没试过」在事后追责时是两回事。
    outcome TEXT NOT NULL CHECK (outcome IN ('applied', 'refused')),
    reason TEXT NOT NULL DEFAULT '',
    created_at_ms INTEGER NOT NULL CHECK(created_at_ms >= 0)
);
CREATE INDEX IF NOT EXISTS idx_material_disposals_material
    ON material_disposals(company_id, material_id, created_at_ms);

-- 引用与共享访问只停用、不删除：物理删掉之后「曾经引用过」就查不到了，
-- 而重新挂引用会生成一条没有历史的新行。
CREATE TRIGGER IF NOT EXISTS material_reference_no_delete
BEFORE DELETE ON material_references
BEGIN
    SELECT RAISE(ABORT, 'material reference is append-only: set active = 0 instead');
END;

CREATE TRIGGER IF NOT EXISTS material_access_grant_no_delete
BEFORE DELETE ON material_access_grants
BEGIN
    SELECT RAISE(ABORT, 'material access grant is append-only: set active = 0 instead');
END;

-- 处置台账是追加式的：改写或删除都被数据库直接拒绝，不只靠应用层约定。
CREATE TRIGGER IF NOT EXISTS material_disposal_no_update
BEFORE UPDATE ON material_disposals
BEGIN
    SELECT RAISE(ABORT, 'material disposal record is append-only');
END;

CREATE TRIGGER IF NOT EXISTS material_disposal_no_delete
BEFORE DELETE ON material_disposals
BEGIN
    SELECT RAISE(ABORT, 'material disposal record is append-only');
END;
