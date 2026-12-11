//! 协调运行的端到端夹具（P9 6.1 / 6.4）。
//!
//! 这里把「七项事实都有行」的包用 SQL 种出来——与 `store/tests/coordination_facts.rs`
//! 的 `seed_complete` 同一组表、同一口径，但走真实二进制：命令层的装配、研判、规划、提交
//! 只有跑二进制才验证得到。
//!
//! 为什么不用库 API 造：`bod coordination regroup` 的契约包括参数解析、退出码与 JSON 形状，
//! 这些在库 API 上不存在。为什么不用替身：装配的每一条口径都是一句 SQL，替身只会验证替身。

use bod_app::config::BodConfig;
use bod_app::store::SqliteStore;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::{Duration, Instant};

const COMPANY: &str = "company-default";
const PROJECT: &str = "project-alpha";
const ISSUE: &str = "issue-1";
const REVISION: &str = "issue-1-r1";
const AGENT: &str = "agent-alpha";

static COUNTER: AtomicUsize = AtomicUsize::new(0);

fn db_path() -> PathBuf {
    let n = COUNTER.fetch_add(1, Ordering::Relaxed);
    std::env::temp_dir().join(format!("bod-coord-{}-{n}.sqlite", std::process::id()))
}

fn run(args: &[&str]) -> (i32, String, String) {
    let output = Command::new(env!("CARGO_BIN_EXE_bod"))
        .args(args)
        .env("USERNAME", "cli-actor")
        .env("USER", "cli-actor")
        .env("LOGNAME", "cli-actor")
        .output()
        .expect("应能启动 bod 二进制");
    (
        output.status.code().unwrap_or(-1),
        String::from_utf8_lossy(&output.stdout).to_string(),
        String::from_utf8_lossy(&output.stderr).to_string(),
    )
}

fn exec(path: &Path, sql: &str) {
    let conn = rusqlite::Connection::open(path).expect("应能打开库");
    conn.execute_batch(sql).expect("夹具 SQL 应能执行");
}

fn text(path: &Path, sql: &str) -> Option<String> {
    let conn = rusqlite::Connection::open(path).expect("应能打开库");
    conn.query_row(sql, [], |row| row.get::<_, Option<String>>(0))
        .ok()
        .flatten()
}

fn number(path: &Path, sql: &str) -> i64 {
    let conn = rusqlite::Connection::open(path).expect("应能打开库");
    conn.query_row(sql, [], |row| row.get::<_, i64>(0))
        .expect("应能读到计数")
}

/// 一个「七项事实都有行」的包：现任有在跑认领、派工授权、预算与并发上限、无 blocker、
/// 一条**别人**验收的成果、一条 L3 交接快照 + 两项 supported 声明，外加一条待补证缺口。
///
/// 少任何一项，研判都会落到「待决」并把缺项列出来——这正是 6.1 那三条要避免的
/// 「一个根本没接上的实现也能满足断言」。
fn seed_complete(path: &Path) {
    let _store = SqliteStore::open(path, &BodConfig::default()).expect("应可建库");
    exec(
        path,
        &format!(
            "INSERT INTO issues (uid, company_id, project_id, kind, title, owner_id, owner_kind)
             VALUES ('{ISSUE}', '{COMPANY}', '{PROJECT}', 'Coding', '标题', '{AGENT}', 'Agent');

             INSERT INTO work_queue
                 (company_id, queue_key, state, wanted_generation, claimed_generation,
                  lease_owner, lease_token)
             VALUES ('{COMPANY}', 'issue:{ISSUE}', 'running', 1, 1, '{AGENT}', 3);

             INSERT INTO grants (principal_id, company_id, project_id, permission, revision, active)
             VALUES ('{AGENT}', '{COMPANY}', '{PROJECT}', 'Dispatch', 2, 1);

             INSERT INTO budget_limits
                 (company_id, scope_kind, scope_id, dimension, currency, limit_value, version)
             VALUES ('{COMPANY}', 'project', '{PROJECT}', 'calls', '', 10, 1),
                    ('{COMPANY}', 'agent', '{AGENT}', 'concurrency', '', 4, 1);

             INSERT INTO work_package_states
                 (company_id, issue_uid, revision_id, required, accepted_revision, running, blockers)
             VALUES ('{COMPANY}', '{ISSUE}', '{REVISION}', 1, NULL, 0, '');

             INSERT INTO work_package_revisions
                 (revision_id, company_id, issue_uid, spec_revision, acceptance_revision, created_at)
             VALUES ('{REVISION}', '{COMPANY}', '{ISSUE}', 'spec-of-{REVISION}',
                     'acceptance-of-{REVISION}', '2026-01-01');

             INSERT INTO artifact_revisions
                 (revision_id, company_id, artifact_id, storage_kind, storage_ref,
                  digest, size_bytes, mime, produced_by, created_at_ms)
             VALUES ('art-rev-1', '{COMPANY}', 'artifact-1', 'cas', 'cas/art-rev-1',
                     '{digest}', 1, 'text/plain', '{AGENT}', 1);

             -- 成果由 AGENT 产出、由 agent-beta 验收：不是自产自验（独立性可判）。
             INSERT INTO acceptances
                 (acceptance_id, company_id, artifact_id, work_package_revision, input_baseline,
                  artifact_revision, verification_rules, target_environment, decision, actor_id,
                  reason, evidence_refs, accepted_at_ms, superseded_by)
             VALUES ('acc-1', '{COMPANY}', 'artifact-1', '{REVISION}', 'base-1', 'art-rev-1',
                     'rules-1', 'env-1', 'accepted', 'agent-beta', '', '[]', 1000, NULL);

             -- 能力：执行环境 + 交接等级 + 两个 L3 要求的槽都声明 supported 且不过期。
             INSERT INTO invocations
                 (invocation_id, company_id, run_id, work_package_revision, attempt_id,
                  binding_id, fencing_token, adapter_id, adapter_version,
                  params_canonical, params_digest, state, created_at_ms)
             VALUES ('inv-1', '{COMPANY}', 'run-1', '{REVISION}', 'attempt-1', 'binding-1', 1,
                     'adapter-runtime-1', '1.0', '{{}}', 'digest-1', 'Completed', 800);

             INSERT INTO handoff_snapshots
                 (company_id, snapshot_key, project_id, issue_id, work_package_revision,
                  source_attempt_id, level, source, completeness, missing_json,
                  integrity_json, input_revision, scene_revision, snapshot_seq,
                  payload_digest, captured_at, registered_at_ms)
             VALUES ('{COMPANY}', 'snap-1', '{PROJECT}', '{ISSUE}', '{REVISION}', 'attempt-1',
                     'L3', 'agent_submitted', 'complete', '[]', '[]', 'input-1', 'scene-1',
                     1, NULL, '2026-01-01', 900);

             INSERT INTO adapter_capabilities
                 (adapter_id, adapter_version, capability, level, evidence_level, source,
                  reason, observed_at_ms, expires_at_ms)
             VALUES ('adapter-runtime-1', '1.0', 'recovery', 'supported', 'probe_verified',
                     'platform_probe', NULL, 950, NULL),
                    ('adapter-runtime-1', '1.0', 'reliable_observation', 'supported',
                     'probe_verified', 'platform_probe', NULL, 980, NULL);

             -- 缺口：本次运行的触发对象（`organization_generations` 的复合外键要靠它）。
             INSERT INTO coordination_gaps
                 (company_id, subject_kind, subject_id, rule_revision, trigger_source,
                  window_key, state, first_seen_revision, last_seen_revision,
                  resolved_by_revision, superseded_by, created_at_ms, updated_at_ms)
             VALUES ('{COMPANY}', 'work_package', '{ISSUE}', 'rules-r1', 'evidence-change',
                     'win-1', 'needs-evidence', 1, 1, NULL, NULL, 1000, 1000);",
            digest = "0".repeat(64)
        ),
    );
}

struct Host {
    child: std::process::Child,
    descriptor: PathBuf,
    dir: PathBuf,
}

impl Host {
    fn start(db: &Path) -> Self {
        let dir = db.with_extension("host");
        std::fs::create_dir_all(&dir).expect("建宿主目录");
        let descriptor = dir.join("host.endpoint.json");
        let mut child = Command::new(env!("CARGO_BIN_EXE_bod"))
            .args(["serve", "--listen", "127.0.0.1:0", "--descriptor"])
            .arg(&descriptor)
            .arg("--db")
            .arg(db)
            .env("USERNAME", "cli-actor")
            .env("USER", "cli-actor")
            .env("LOGNAME", "cli-actor")
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .expect("应能启动 bod serve");
        let deadline = Instant::now() + Duration::from_secs(20);
        while Instant::now() < deadline {
            if descriptor.is_file() {
                return Self {
                    child,
                    descriptor,
                    dir,
                };
            }
            std::thread::sleep(Duration::from_millis(20));
        }
        let _ = child.kill();
        let _ = child.wait();
        panic!("宿主未在 20 s 内写出描述文件");
    }

    fn descriptor(&self) -> &str {
        self.descriptor.to_str().expect("描述文件路径是 UTF-8")
    }
}

impl Drop for Host {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

/// 跑一次协调运行。缺口五段：主体类:主体:规则修订:触发来源:窗口。
fn regroup(host: &Host, extra: &[&str]) -> (i32, String, String) {
    let mut args = vec![
        "coordination",
        "regroup",
        "--descriptor",
        host.descriptor(),
        "--package",
        ISSUE,
        "--revision",
        REVISION,
        "--next-revision",
        "issue-1-r2",
        "--evidence-revision",
        "7",
        "--budget",
        "project:project-alpha:calls",
        "--trigger",
        "evidence-change",
        "--run-trigger",
        "manual",
        "--gap",
        "work_package:issue-1:rules-r1:evidence-change:win-1",
        "--in-flight-runs",
        "0",
        "--json",
    ];
    args.extend_from_slice(extra);
    run(&args)
}

#[test]
fn a_complete_package_settles_without_planning() {
    // A-T1 的骨架：现任适格、证据修订变了 → 局部重验，**不调规划**，代次不前进。
    let path = db_path();
    seed_complete(&path);
    let host = Host::start(&path);

    let (code, stdout, stderr) = regroup(&host, &[]);
    assert_eq!(code, 0, "stdout={stdout}\nstderr={stderr}");

    assert_eq!(
        text(
            &path,
            "SELECT branch FROM coordination_runs ORDER BY rowid DESC LIMIT 1"
        )
        .as_deref(),
        Some("local-revalidate"),
        "七项事实齐全、证据修订变了 → 局部重验。输出：{stdout}"
    );
    assert_eq!(
        number(
            &path,
            "SELECT planning_calls FROM coordination_runs ORDER BY rowid DESC LIMIT 1"
        ),
        0,
        "不调规划就能定的分支，规划次数必须是 0"
    );
    assert_eq!(
        text(
            &path,
            "SELECT generation_before || '|' || generation_after
               FROM coordination_runs ORDER BY rowid DESC LIMIT 1"
        )
        .as_deref(),
        Some("1|1"),
        "无实质差量不前进代次"
    );
    assert_eq!(
        number(
            &path,
            "SELECT generation FROM work_package_tiers WHERE issue_uid = 'issue-1'"
        ),
        1,
        "包侧代次也不该前进"
    );
    assert_eq!(
        text(
            &path,
            "SELECT state FROM coordination_gaps WHERE window_key = 'win-1'"
        )
        .as_deref(),
        Some("needs-evidence"),
        "局部重验不关闭缺口：缺口要等重验结果"
    );
}

#[test]
fn the_same_input_triggered_twice_adds_no_generation() {
    // D09：同一输入反复触发重组，无实质差量 ⇒ 不产生组织新修订。
    // 这里**跑两遍**而不是断言一遍的性质：重复触发是这条的主角，
    // 而「第二遍也没前进」只有在两遍都留下运行记录时才看得出来。
    let path = db_path();
    seed_complete(&path);
    let host = Host::start(&path);

    for round in 1..=2 {
        let (code, stdout, stderr) = regroup(&host, &[]);
        assert_eq!(code, 0, "第 {round} 轮 stdout={stdout}\nstderr={stderr}");
        assert!(
            stdout.contains("\"wiring\":\"wired\""),
            "第 {round} 轮研判该是已接线分支：{stdout}"
        );
    }

    // 代次：两次运行都记 1 → 1，包侧仍是 1，且没有写下任何组级代次行。
    assert_eq!(
        number(&path, "SELECT COUNT(*) FROM coordination_runs"),
        2,
        "两次运行是两次运行"
    );
    assert_eq!(
        number(
            &path,
            "SELECT COUNT(*) FROM coordination_runs
               WHERE generation_before = 1 AND generation_after = 1"
        ),
        2,
        "两轮都不该前进代次"
    );
    assert_eq!(
        number(&path, "SELECT COUNT(*) FROM organization_generations"),
        0,
        "无实质差量不产生组织新修订"
    );
    assert_eq!(
        number(
            &path,
            "SELECT generation FROM work_package_tiers WHERE issue_uid = 'issue-1'"
        ),
        1
    );
    // 缺口：两轮之后仍是同一行、同一状态——重复触发不新建缺口，也不悄悄关闭它。
    assert_eq!(
        number(&path, "SELECT COUNT(*) FROM coordination_gaps"),
        1,
        "同键重复触发只该有一行"
    );
    assert_eq!(
        text(
            &path,
            "SELECT state FROM coordination_gaps WHERE window_key = 'win-1'"
        )
        .as_deref(),
        Some("needs-evidence")
    );
}

/// A-T1 的两客户场景：一个跟踪项、两个客户目标，同一修订各自有一条已部署观察，
/// 验证记录是 `verified`。**回滚只发生在 t-1**。
///
/// 为什么必须种两份目标：A-T1 的命题是「复用**另一目标**有效结论」。
/// 只有一个目标时，「另一目标的结论没被改」在结构上恒真——那种断言不能算覆盖。
/// `issue_uid` 直接挂到工作包上，让跟踪项与本次改组真的相关；不挂也一样能过，
/// 那正是要避免的「无关即恒真」。
fn seed_two_customers(path: &Path) {
    exec(
        path,
        &format!(
            "INSERT INTO delivery_tracking
                 (tracking_id, company_id, project_id, title, requirement, owner_id, state,
                  issue_uid, run_uid, attempt_id, resource_version, created_at_ms, updated_at_ms)
             VALUES ('dt-1', '{COMPANY}', '{PROJECT}', '登录失败', '两客户同一来源', '{AGENT}',
                     'open', '{ISSUE}', NULL, NULL, 1, 1, 1);

             INSERT INTO delivery_targets
                 (target_id, company_id, tracking_id, customer_id, environment, deployment_unit,
                  acceptance, switch_state, population_known, created_at_ms, updated_at_ms)
             VALUES ('t-1', '{COMPANY}', 'dt-1', 'acme', 'prod', 'web', '冒烟通过', 'synced', 1, 1, 1),
                    ('t-2', '{COMPANY}', 'dt-1', 'beta', 'prod', 'web', '冒烟通过', 'synced', 1, 1, 1);

             INSERT INTO verification_records
                 (record_id, company_id, revision_id, state, actor_id, reason, evidence_refs,
                  verification_rules, environment, observed_at_ms)
             VALUES ('vr-1', '{COMPANY}', 'rel-1', 'verified', 'ci', '', '[]', 'rules-1', 'prod',
                     1_763_715_600_100);

             -- t-1 先部署，随后回滚（A-T1 的触发）；t-2 部署后没有回滚。
             INSERT INTO delivery_observations
                 (observation_id, company_id, tracking_id, target_id, kind, source_kind,
                  source_ref, artifact_revision, digest, revision, note, actor_id, authorized,
                  observed_at, observed_at_ms, recorded_at_ms)
             VALUES ('o-1', '{COMPANY}', 'dt-1', 't-1', 'deployment', 'connector',
                     'acme/web#318', 'rel-1', 'sha256:abc', 'deploy-1', 'A 已部署', 'ci', 0,
                     '2026-11-21T10:00:00Z', 1_763_715_600_000, 1_763_715_600_500),
                    ('o-2', '{COMPANY}', 'dt-1', 't-2', 'deployment', 'connector',
                     'beta/web#12', 'rel-1', 'sha256:abc', 'deploy-1', 'B 已部署', 'ci', 0,
                     '2026-11-21T10:30:00Z', 1_763_717_400_000, 1_763_717_400_500),
                    ('o-3', '{COMPANY}', 'dt-1', 't-1', 'rollback', 'connector',
                     'acme/web#319', 'rel-1', 'sha256:abc', 'deploy-1', 'A 回滚', 'ci', 0,
                     '2026-11-21T12:00:00Z', 1_763_722_800_000, 1_763_722_800_500);"
        ),
    );
}

/// 读跟踪项的完整视图（真实二进制）。A-T1 的「另一目标结论仍有效」要靠它，
/// 而不是只数行数：行数不变但结论被改成「待核实」同样是失效。
fn tracking_view_json(path: &Path) -> String {
    let db = path.to_str().expect("路径应是合法 UTF-8");
    let (code, stdout, stderr) = run(&["tracking", "--db", db, "--id", "dt-1", "--json"]);
    assert_eq!(code, 0, "读取跟踪项应成功：{stderr}");
    stdout
}

/// A-T1：两客户之一回滚，原责任人仍适格 ⇒ 直接重验受影响目标，无组织调整建议或改组提交，
/// 复用另一目标有效结论，组织代次不变。
///
/// 五项逐条落：
/// ① `coordination_runs` 有一行且 `branch = local-revalidate`、`planning_calls = 0`；
/// ② 重验范围是 `package`（只碰这个包）而不是 `group`（依赖覆盖不足才扩大复核）；
/// ③ `organization_generations` **0 行**——没有提交任何改组，也就没有组织调整建议；
/// ④ 组织代次 1 → 1（运行记录与包侧两处都查）；
/// ⑤ 另一目标 t-2 的结论逐字未变（改组前后跟踪项视图完全一致），
///    且交付侧三张表的行数与状态都没被动过。
///
/// **边界**：本库的 `local-revalidate` 是**结论**，没有重验执行器——这里证明的是
/// 「判成了局部重验、且没有顺手改写任何交付侧事实」，不是「重验真的跑完了」。
/// 「依赖覆盖不足时扩大复核」那一句靠 ③ 的反面成立（范围落 `group` 时会不同），
/// 但真正的扩大复核同样要执行器，未覆盖。
#[test]
fn a_t1_one_rollback_revalidates_locally_and_reuses_the_other_conclusion() {
    let path = db_path();
    seed_complete(&path);
    seed_two_customers(&path);

    let before = tracking_view_json(&path);
    let observations_before = number(&path, "SELECT COUNT(*) FROM delivery_observations");
    let verifications_before = number(&path, "SELECT COUNT(*) FROM verification_records");
    let host = Host::start(&path);

    let (code, stdout, stderr) = regroup(&host, &[]);
    assert_eq!(code, 0, "stdout={stdout}\nstderr={stderr}");

    // ① 一行运行记录，分支与规划次数。
    assert_eq!(
        number(&path, "SELECT COUNT(*) FROM coordination_runs"),
        1,
        "失败路径与本路径都必须留记录：{stdout}"
    );
    assert_eq!(
        text(&path, "SELECT branch FROM coordination_runs").as_deref(),
        Some("local-revalidate"),
        "原责任人仍适格 + 证据变了 ⇒ 局部重验。输出：{stdout}"
    );
    assert_eq!(
        number(&path, "SELECT planning_calls FROM coordination_runs"),
        0,
        "不调规划：这一支不需要挑候选"
    );

    // ② 重验范围：只碰这个包。
    assert!(
        stdout.contains("\"revalidation_scope\":\"package\""),
        "重验范围要落在包级：{stdout}"
    );

    // ③ 没有改组提交，也就没有组织调整建议。
    assert_eq!(
        number(&path, "SELECT COUNT(*) FROM organization_generations"),
        0,
        "局部重验不许顺手提交一次改组"
    );
    assert!(
        stdout.contains("不调整"),
        "结论该是「不调整」而不是某种差量：{stdout}"
    );

    // ④ 组织代次不变，运行记录与包侧两处都查。
    assert_eq!(
        text(
            &path,
            "SELECT generation_before || '|' || generation_after FROM coordination_runs"
        )
        .as_deref(),
        Some("1|1")
    );
    assert_eq!(
        number(
            &path,
            "SELECT generation FROM work_package_tiers WHERE issue_uid = 'issue-1'"
        ),
        1,
        "包侧代次也不许动"
    );

    // ⑤ 另一目标的结论仍有效：整份视图逐字一致（行数不变但结论被改也是失效）。
    let after = tracking_view_json(&path);
    assert_eq!(before, after, "改组不该改写跟踪项视图（含 t-2 的结论）");
    assert_eq!(
        number(&path, "SELECT COUNT(*) FROM delivery_observations"),
        observations_before,
        "不许补写观察来「证明」重验过"
    );
    assert_eq!(
        number(&path, "SELECT COUNT(*) FROM verification_records"),
        verifications_before,
        "也不许补写验证记录"
    );
    assert_eq!(
        text(
            &path,
            "SELECT state FROM verification_records WHERE record_id = 'vr-1'"
        )
        .as_deref(),
        Some("verified"),
        "验证结论仍是 verified"
    );
}
