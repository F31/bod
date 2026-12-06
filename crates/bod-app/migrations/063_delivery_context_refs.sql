-- V1.6.1 切片 1 / P2 任务 3.1：待决与接续的上下文引用前置存储。
-- 权威：协作规范 v1.6.1 §二之五（决策与接续的可选字段）、tasks.md 3.1。
--
-- 这一版**不启用**这些字段：没有任何判定读它们，也没有产品写入路径。
-- 它存在的唯一理由是「形状先定下来」——等切片 3 真正要委任、会话与里程碑语义时，
-- 不必那时再改表、再改 DTO、再补一次迁移。
--
-- 为什么五个字段单独一张表，而不往待决/接续的既有表加列：
--
-- 1) 待决是**纯投影**——它没有自己的表（`workbench_ia::project_decisions` 从覆盖缺口、
--    发送意图、对账案件、问题四类事实现算）。没有表可加列，只能另存。
--
-- 2) 即便将来待决落了表，这五个字段也是**上下文引用**而不是**业务事实**：
--    `decision_ref` 指向哪条决定、`mandate_ref` 指向哪份委任、`session_ref` 指向哪个会话、
--    `source_event_id` 指向哪条源事件、`milestone` 指向哪个里程碑。它们一起回答
--    「这条东西是从哪儿来的」，与「这条东西现在是什么状态」是两件事。
--
-- 3) 与 `authority_epoch` / `expires_at` / `policy_version` **不混写**（3.1 判据原文）。
--    那三个是**安全判定输入**（谁有权、何时失效、按哪版策略），混进同一组字段，
--    读的人会把「引用了某份委任」读成「持有该委任的授权」——一次读错就是一次越权。
--
-- 4) `schema_version` 必须落库，且读的时候要判。新版本写进来的引用可能带着本版本
--    不理解的约束；不认识就降级（只读 / 待决），不能当作普通记录继续用。忽略未知版本
--    等于让约束静默消失，比报错更危险。
--
-- 5) 追加式：引用是「当时写下它指向哪儿」，事后改写会让追溯链断掉。所以不给 UPDATE /
--    DELETE，由数据库直接拒绝（同 `delivery_signoffs` 的做法）。同一条对象换了引用，
--    就在后面追加一条，读路径取最新一条。
--
-- CREATE TABLE/INDEX/TRIGGER 均 IF NOT EXISTS，脚本可重放；无破坏性 DDL。

CREATE TABLE IF NOT EXISTS delivery_context_refs (
    ref_id TEXT PRIMARY KEY CHECK(length(trim(ref_id)) > 0),
    company_id TEXT NOT NULL CHECK(length(trim(company_id)) > 0),
    -- 项目可空：公司与项目级事实（例如公司级未知动作）也可能带引用。
    project_id TEXT NOT NULL DEFAULT '',
    -- 只认两类主体。多一类就要多一个读面，本任务只登记这两处。
    subject_kind TEXT NOT NULL CHECK(subject_kind IN ('decision', 'resume-action')),
    subject_id TEXT NOT NULL CHECK(length(trim(subject_id)) > 0),
    -- 写入方声明自己按哪一版语义写的。读方按它决定「认不认识」。
    schema_version INTEGER NOT NULL CHECK(schema_version >= 1),
    -- 五个引用都用空串表示「这一项没有」，不用 NULL：
    -- 与 `artifacts.milestone`（005）的既有约定一致，读的时候统一折成 `None`。
    decision_ref TEXT NOT NULL DEFAULT '',
    mandate_ref TEXT NOT NULL DEFAULT '',
    session_ref TEXT NOT NULL DEFAULT '',
    source_event_id TEXT NOT NULL DEFAULT '',
    milestone TEXT NOT NULL DEFAULT '',
    written_at_ms INTEGER NOT NULL CHECK(written_at_ms >= 0),
    -- 同一时刻同一版本只允许一条：重复登记是调用方的重放/双写，挡在库里比事后去重可靠。
    UNIQUE (company_id, subject_kind, subject_id, schema_version, written_at_ms)
);

-- 读路径固定按（公司, 主体类型, 主体标识）取最新一条；索引与排序一致。
CREATE INDEX IF NOT EXISTS idx_delivery_context_refs_subject
    ON delivery_context_refs(company_id, subject_kind, subject_id, written_at_ms DESC);

-- 引用是当时写下的指向：改写它，等于让「这条决定当时引自哪里」变成可编辑的。
CREATE TRIGGER IF NOT EXISTS delivery_context_refs_no_update
BEFORE UPDATE ON delivery_context_refs
BEGIN
    SELECT RAISE(ABORT, 'delivery context refs are append-only');
END;

CREATE TRIGGER IF NOT EXISTS delivery_context_refs_no_delete
BEFORE DELETE ON delivery_context_refs
BEGIN
    SELECT RAISE(ABORT, 'delivery context refs are append-only');
END;
