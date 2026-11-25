-- 028：一次协调运行的记录（P9 / v1.3.4 §16）
--
-- 为什么需要这张表：§16 要求放行证据必须记录「触发证据修订、研判分支、规划调用次数、
-- 提交结果、认领、前后组织代次」六项。规划调用次数不是纯函数的属性，是**调用方**的记录；
-- 没有「一次运行」这个对象，六个字段无处安放，只能靠日志拼——而日志拼不出
-- 「这次运行调了几次规划」，更无法区分「调了 0 次」与「根本没接上」。
--
-- 为什么只建这一张：缺口 / 组织代次 / 档位三张表分别等各自的写入路径落地时再起 029–031。
-- 没有写入路径的表就是「打不响的守卫」；而本脚本一旦发布就不能再改（checksum 漂移）。

CREATE TABLE IF NOT EXISTS coordination_runs (
    run_id TEXT PRIMARY KEY,
    company_id TEXT NOT NULL,
    project_id TEXT NOT NULL,
    -- 触发类型只列已确定的来源；新增来源要同步本 CHECK 与 Rust 枚举。
    trigger_kind TEXT NOT NULL CHECK (trigger_kind IN (
        'evidence-change', 'authorization-change', 'observation', 'manual', 'reconcile')),
    -- 触发证据修订：空串等于「不知道是哪一版触发的」，那不是记录。
    trigger_revision TEXT NOT NULL CHECK (trigger_revision <> ''),
    -- 六个研判分支，与 v1.3.4 §二之一「下一个可行动作」一一对应。
    branch TEXT NOT NULL CHECK (branch IN (
        'direct-handle', 'local-revalidate', 'gather-evidence',
        'pause', 'pending', 'request-adjustment')),
    -- 规划调用次数：整数，不接受「未知」。
    planning_calls INTEGER NOT NULL CHECK (planning_calls >= 0),
    commit_outcome TEXT NOT NULL CHECK (commit_outcome IN (
        'committed', 'rejected', 'not-committed')),
    -- 未提交/被拒的原因。成功提交时可以为空串，但被拒时必须非空（下面的 CHECK）。
    commit_note TEXT NOT NULL DEFAULT '',
    -- 认领可以为空（例如直接处理不需要认领），但空与非空必须是两种可区分的事实。
    claim_id TEXT,
    generation_before INTEGER NOT NULL CHECK (generation_before >= 0),
    generation_after INTEGER NOT NULL CHECK (generation_after >= 0),
    created_at_ms INTEGER NOT NULL,

    -- §16 的第一条互证：请求调整必须真的调用过规划，其余分支一次都不许调。
    -- 写在库里而不是注释里，是因为「0 次」与「没接上」的差别只能靠这条约束守住。
    -- 约束带名字：应用层校验被绕过时，报错要能指认是哪一条互证被破坏。
    CONSTRAINT coordination_runs_planning_calls_match_branch CHECK (
        (branch = 'request-adjustment' AND planning_calls >= 1)
        OR (branch <> 'request-adjustment' AND planning_calls = 0)
    ),
    -- 被拒的提交不许前移代次：权威状态没写，代次就不可能变。
    CONSTRAINT coordination_runs_rejected_keeps_generation CHECK (
        commit_outcome <> 'rejected' OR generation_after = generation_before
    ),
    -- 提交成功不许让代次倒退（代次单调）。
    CONSTRAINT coordination_runs_committed_not_backwards CHECK (
        commit_outcome <> 'committed' OR generation_after >= generation_before
    ),
    -- 被拒必须说明原因：一句「拒绝了」不构成可核对的记录。
    CONSTRAINT coordination_runs_rejected_needs_note CHECK (
        commit_outcome <> 'rejected' OR commit_note <> ''
    )
);

CREATE INDEX IF NOT EXISTS idx_coordination_runs_scope
    ON coordination_runs(company_id, project_id, created_at_ms);

-- 追加式：一条运行记录是「当时发生的事」，改它等于篡改证据。
CREATE TRIGGER IF NOT EXISTS coordination_runs_no_update
BEFORE UPDATE ON coordination_runs
BEGIN
    SELECT RAISE(ABORT, 'coordination_runs 是追加式记录，禁止 UPDATE');
END;
CREATE TRIGGER IF NOT EXISTS coordination_runs_no_delete
BEFORE DELETE ON coordination_runs
BEGIN
    SELECT RAISE(ABORT, 'coordination_runs 是追加式记录，禁止 DELETE');
END;
