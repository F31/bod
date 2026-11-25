-- 030：组织代次与包侧档位（P9 tasks 1.7/1.8；表与约束见 design D7/D11/D16）。
--
-- 为什么是两张表而不是「给 work_package_states 加列」：`SqliteStore::open` 每次打开都重放
-- 全部脚本，`ALTER TABLE ADD COLUMN` 不幂等（D11，017/026 已两次踩到）。所以代次与档位
-- 一律走独立表。
--
-- 为什么代次权威行在「项目（工作组）」而不是工作包：§16 要求记录「前后组织代次」为**单值**。
-- 若按包计代次，一次改组同时盖到多个包时，每个包的前后值不再相同，A-T1/A-T2 无法用一条
-- 断言写完（D7）。§16 的「工作组」在本库里就是 `issues.project_id`。
--
-- 初始代次 = 1，**不落组级行**：代次行是「发生过一次有效改组」的证据，凭空补一行
-- generation=1 会伪造一次不存在的改组。因此组级行一律 generation >= 2，且逐次只进一号
-- （`previous_generation = generation - 1`）。
--
-- 追加式：代次行是「当时依据什么改了谁」，改它就不是证据（与 028 同一条理由）。
--
-- 只建表、索引、触发器与幂等回填，不含 DROP/DELETE/ALTER 等破坏性 DDL。

CREATE TABLE IF NOT EXISTS organization_generations (
    company_id TEXT NOT NULL,
    -- §16 的「工作组」。空值没有意义：没有组的改组无处归属，由应用层拒绝（GENERATION_BLANK_PROJECT）。
    project_id TEXT NOT NULL CHECK (length(trim(project_id)) > 0),
    generation INTEGER NOT NULL CHECK (generation >= 2),
    previous_generation INTEGER NOT NULL,
    -- 触发本次改组的缺口（五段逻辑键）。复合外键指向 `coordination_gaps`：代次必须由一条
    -- **真实存在**的缺口触发，不能由调用方在参数里声明「我被某条缺口触发了」。
    gap_subject_kind TEXT NOT NULL,
    gap_subject_id TEXT NOT NULL,
    gap_rule_revision TEXT NOT NULL,
    gap_trigger_source TEXT NOT NULL,
    gap_window_key TEXT NOT NULL,
    -- 触发证据修订：改组以哪一版证据为依据。
    evidence_revision INTEGER NOT NULL CHECK (evidence_revision >= 0),
    delta_kind TEXT NOT NULL CHECK (delta_kind IN ('reinforcement', 'transfer', 'release')),
    -- 差量的规范化摘要（sha256 十六进制）：同一缺口重放时用它判断「是不是同一次改组」。
    delta_digest TEXT NOT NULL CHECK (length(delta_digest) = 64),
    delta_note TEXT NOT NULL,
    -- 候选与排除理由：D4 要求提交的差量，序列化为 `id:理由` 列表（分隔符与其余表一致）。
    candidates TEXT NOT NULL DEFAULT '[]',
    exclusions TEXT NOT NULL DEFAULT '[]',
    -- 复核结果。只有 'ok' 能落库：复核没过的改组根本不会有这一行（它在提交前就回滚了）。
    -- 列存在的意义是让「这一代是复核通过后才落的」可查，而不是靠代码约定。
    authorization_recheck TEXT NOT NULL,
    budget_recheck TEXT NOT NULL,
    created_at_ms INTEGER NOT NULL,

    PRIMARY KEY (company_id, project_id, generation),

    -- 具名：应用层被绕过时，报错能指认是哪条互证破了。
    CONSTRAINT organization_generations_step_is_one
        CHECK (previous_generation = generation - 1),
    CONSTRAINT organization_generations_recheck_passed
        CHECK (authorization_recheck = 'ok' AND budget_recheck = 'ok'),
    CONSTRAINT organization_generations_delta_note_not_blank
        CHECK (length(trim(delta_note)) > 0),
    CONSTRAINT organization_generations_gap_exists
        FOREIGN KEY (company_id, gap_subject_kind, gap_subject_id, gap_rule_revision,
                    gap_trigger_source, gap_window_key)
        REFERENCES coordination_gaps (company_id, subject_kind, subject_id, rule_revision,
                                      trigger_source, window_key)
);

-- 同一缺口只能对应一代：重放要能一眼查到「这条缺口已经改过组」，而不是再进一号。
CREATE INDEX IF NOT EXISTS idx_organization_generations_gap
    ON organization_generations(
        company_id, project_id, gap_subject_kind, gap_subject_id,
        gap_rule_revision, gap_trigger_source, gap_window_key);

CREATE TRIGGER IF NOT EXISTS organization_generations_no_update
BEFORE UPDATE ON organization_generations
BEGIN
    SELECT RAISE(ABORT, 'organization_generations 是追加式记录，禁止 UPDATE');
END;
CREATE TRIGGER IF NOT EXISTS organization_generations_no_delete
BEFORE DELETE ON organization_generations
BEGIN
    SELECT RAISE(ABORT, 'organization_generations 是追加式记录，禁止 DELETE');
END;

-- 包侧档位与代次引用。
--
-- **一个工作包恰好一行**（主键是 `issue_uid`），不是「一修订一行」：守卫要回答的是
-- 「这个包现在在第几代」，按修订分行会让守卫先得知道「哪一行是当前行」——那等于把代次判定
-- 变成一个查询次序问题。`revision_id` 是**当前业务修订指针**，由改组写入（移交必须产生新修订，
-- 见 D10 纪律 3）；为空表示「本包还没有被改组过」。
--
-- 档位三列可空：档位由任务事实决定（5.1 才落地），在算出来之前记 NULL 比记一个默认值诚实
-- ——默认值会让「没算过」看起来像「算过且是 G1」。
CREATE TABLE IF NOT EXISTS work_package_tiers (
    company_id TEXT NOT NULL,
    issue_uid TEXT PRIMARY KEY,
    revision_id TEXT,
    generation INTEGER NOT NULL DEFAULT 1 CHECK (generation >= 1),
    compute_tier TEXT CHECK (compute_tier IS NULL OR compute_tier IN ('G0', 'G1', 'G2', 'G3')),
    autonomy_level TEXT CHECK (autonomy_level IS NULL OR autonomy_level IN ('L1', 'L2', 'L3')),
    risk_class TEXT,
    updated_at_ms INTEGER NOT NULL,
    FOREIGN KEY (issue_uid) REFERENCES issues (uid)
);

-- 新工作包自动得到一行（代次 1）。做成触发器而不是让每个 issue 插入点各写一次：
-- 「一包一行」若靠调用方自觉，漏一处就有一个包永远没有代次行，而那种缺失只会在
-- 改组时才暴露。`INSERT OR IGNORE` 让重复触发无害。
CREATE TRIGGER IF NOT EXISTS issues_seed_work_package_tier
AFTER INSERT ON issues
BEGIN
    INSERT OR IGNORE INTO work_package_tiers (company_id, issue_uid, generation, updated_at_ms)
    VALUES (NEW.company_id, NEW.uid, 1, CAST(strftime('%s', 'now') AS INTEGER) * 1000);
END;

-- 旧库回填：既有工作包各补一行，代次 1。**不按 `issues.generation` 回填**——那是规格代数，
-- 与组织代次同名字不同义（write-points-inventory §2①）。历史改组从未被记录，因此不编造历史。
-- 幂等由 WHERE NOT EXISTS 保证（与 026 同一写法）。
INSERT INTO work_package_tiers (company_id, issue_uid, generation, updated_at_ms)
SELECT i.company_id, i.uid, 1, CAST(strftime('%s', 'now') AS INTEGER) * 1000
  FROM issues i
 WHERE NOT EXISTS (SELECT 1 FROM work_package_tiers t WHERE t.issue_uid = i.uid);
