-- P9 缺口驱动的一次有效改组：缺口的身份、五态与关闭依据（tasks 1.5；列与约束见 design D14）。
--
-- 逻辑键即主键：同一 (公司, 主体类型, 主体标识, 规则修订, 触发源, 观察窗口) 只有一条缺口，
-- 重复触发只前进 last_seen_revision，不新建行。
-- `superseded_by` 存**新行的 window_key**：被取代行与新行共享 subject/rule/trigger，
-- 唯一区别就是窗口，因此一个 window_key 足以定位（库层 CHECK 拒绝自指）。
--
-- 五态之间的**转换**不在应用层独断：两条具名触发器把「已关闭的不得重开」写死在库里，
-- 这样绕过 store/gaps.rs 直接打 SQL 也拦得住。转换矩阵的其余部分（needs-evidence →
-- needs-authorization 等）由应用层判定，因为那需要「为什么改性质」的理由，库层只该拦终态倒退。
--
-- 只建表、索引与触发器，不含 DROP/DELETE/ALTER 等破坏性 DDL。

CREATE TABLE IF NOT EXISTS coordination_gaps (
    company_id TEXT NOT NULL,
    subject_kind TEXT NOT NULL
        CHECK (subject_kind IN ('work_package', 'issue', 'project')),
    subject_id TEXT NOT NULL,
    -- 判定所依据的规则修订：规则换了就是另一条缺口，不复用旧行。
    rule_revision TEXT NOT NULL,
    -- 与 `bod-core::TriggerReason::as_str` 的 10 个取值逐字一致，不另造词表。
    trigger_source TEXT NOT NULL
        CHECK (trigger_source IN (
            'evidence-change', 'authorization-change', 'capability-expired', 'claim-lost',
            'capacity-pressure', 'dependency-blocked', 'independence-conflict',
            'manual', 'reconcile', 'observation')),
    window_key TEXT NOT NULL,
    state TEXT NOT NULL
        CHECK (state IN ('needs-evidence', 'needs-authorization', 'needs-external-fact',
                         'resolved', 'superseded')),
    first_seen_revision INTEGER NOT NULL,
    last_seen_revision INTEGER NOT NULL,
    -- 只有「已解决」必填；被取代的行保留它（否则回放时说不清它当初为何关闭）。
    resolved_by_revision INTEGER,
    superseded_by TEXT,
    created_at_ms INTEGER NOT NULL,
    updated_at_ms INTEGER NOT NULL,
    PRIMARY KEY (company_id, subject_kind, subject_id, rule_revision, trigger_source, window_key),
    -- 具名：应用层被绕过时，报错能指认是哪一条互证破了。
    CONSTRAINT coordination_gaps_resolved_needs_revision
        CHECK (state <> 'resolved' OR resolved_by_revision IS NOT NULL),
    CONSTRAINT coordination_gaps_superseded_needs_pointer
        CHECK (state <> 'superseded' OR superseded_by IS NOT NULL),
    CONSTRAINT coordination_gaps_last_seen_monotonic
        CHECK (last_seen_revision >= first_seen_revision),
    CONSTRAINT coordination_gaps_window_key_not_blank
        CHECK (length(trim(window_key)) > 0),
    -- 自指不是「被取代」，是写错：指向自己会让回放链成环。
    CONSTRAINT coordination_gaps_no_self_supersede
        CHECK (superseded_by IS NULL OR superseded_by <> window_key)
);

-- 待办列表按主体查：`needs-*` 三态是唯一会被当作「还要做点什么」的集合。
CREATE INDEX IF NOT EXISTS idx_coordination_gaps_open
    ON coordination_gaps(company_id, subject_kind, subject_id, state);

-- 已关闭的缺口不得回到待办（规范：重新出现要**新建**一条并保留旧的已解决记录）。
CREATE TRIGGER IF NOT EXISTS coordination_gaps_no_reopen
BEFORE UPDATE OF state ON coordination_gaps
WHEN OLD.state IN ('resolved', 'superseded') AND NEW.state LIKE 'needs-%'
BEGIN
    SELECT RAISE(ABORT, 'coordination_gaps: 已关闭的缺口不得回到待办，请新建一行');
END;

-- `superseded` 是终态：它已经把「后续由新行负责」这件事记在 superseded_by 上。
CREATE TRIGGER IF NOT EXISTS coordination_gaps_superseded_is_terminal
BEFORE UPDATE OF state ON coordination_gaps
WHEN OLD.state = 'superseded' AND NEW.state <> 'superseded'
BEGIN
    SELECT RAISE(ABORT, 'coordination_gaps: superseded 是终态，不得改回其他状态');
END;

-- 已解决的缺口不得被「取代」：它已经凭某次证据修订关闭，那条依据必须留在原地。
-- 换窗口的新缺口另起一行即可，不需要把旧行的状态改掉。
-- 规格里「换观察窗口 → 旧缺口变为被取代」只适用于**尚未关闭**的旧缺口；
-- 「结论再次不足 → 保留旧的已解决记录、不改写其关闭依据」优先于它。
-- 这条与 `no_reopen` 互补：那条拦「回到待办」，这条拦「改成另一个关闭态」。
CREATE TRIGGER IF NOT EXISTS coordination_gaps_resolved_is_not_superseded
BEFORE UPDATE OF state ON coordination_gaps
WHEN OLD.state = 'resolved' AND NEW.state = 'superseded'
BEGIN
    SELECT RAISE(ABORT, 'coordination_gaps: 已解决的缺口不得被取代，请保留其关闭依据');
END;
