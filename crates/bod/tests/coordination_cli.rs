//! `bod coordination regroup` 的端到端用例（P9 4.5b）。
//!
//! 这个命令是「装配 → 研判 → 规划 → 提交」在**生产入口**上的唯一落点。用例跑真实二进制，
//! 不用库 API 代替：参数解析、退出码与输出形状都是契约的一部分。
//!
//! 三条用例各钉一件事：
//! 1. 依据不足时**不写权威状态**，但运行记录必须留下（§16：失败路径也要有记录）；
//! 2. 候选判不了时，回话不能说成「没有合格候选」，也不能凑一次移交；
//! 3. 有确认合格的候选时，一次移交要真的落成新一代（组级行 + 包侧行 + 缺口关闭），
//!    运行记录如实写 `committed` 与前后代次。
//!
//! 第三条是这个入口第一次真的改动组织代次。它成立的前提是**夹具**里七项事实都有行
//! （执行环境、交接等级、能力声明、验收、并发上限、阻塞、预算）——那不是运行时保证：
//! 真实库缺任何一项，前两条才是常态。

use bod_app::config::BodConfig;
use bod_app::store::SqliteStore;
use bod_app::store::gaps::{GapKey, GapState, NewGap, SubjectKind};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::{Duration, Instant};

const COMPANY: &str = "company-default";
const PROJECT: &str = "project-alpha";
const ISSUE: &str = "issue-1";
const REVISION: &str = "issue-1-r1";
const NEXT_REVISION: &str = "issue-1-r2";
const INCUMBENT: &str = "agent-alpha";
const CANDIDATE: &str = "agent-beta";
/// 本机主体：命令按 USERNAME 认人，不接受命令行自报。
const ACTOR: &str = "cli-actor";

static COUNTER: AtomicUsize = AtomicUsize::new(0);

fn db_path() -> PathBuf {
    let n = COUNTER.fetch_add(1, Ordering::Relaxed);
    std::env::temp_dir().join(format!(
        "bod-coordination-cli-{}-{n}.sqlite",
        std::process::id()
    ))
}

/// 跑真实二进制，并把本机主体固定成 `ACTOR`。
fn run(args: &[String]) -> (i32, String, String) {
    let output = Command::new(env!("CARGO_BIN_EXE_bod"))
        .args(args)
        .env("USERNAME", ACTOR)
        .env("USER", ACTOR)
        .env("LOGNAME", ACTOR)
        .output()
        .expect("应能启动 bod 二进制");
    (
        output.status.code().unwrap_or(-1),
        String::from_utf8_lossy(&output.stdout).to_string(),
        String::from_utf8_lossy(&output.stderr).to_string(),
    )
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
            .env("USERNAME", ACTOR)
            .env("USER", ACTOR)
            .env("LOGNAME", ACTOR)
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

    fn stop(mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

impl Drop for Host {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

fn exec(path: &Path, sql: &str) {
    let conn = rusqlite::Connection::open(path).expect("应能打开库");
    conn.execute_batch(sql).expect("夹具应写入成功");
}

fn count(path: &Path, sql: &str) -> i64 {
    let conn = rusqlite::Connection::open(path).expect("应能打开库");
    conn.query_row(sql, [], |row| row.get(0)).expect("计数")
}

fn text(path: &Path, sql: &str) -> String {
    let conn = rusqlite::Connection::open(path).expect("应能打开库");
    conn.query_row(sql, [], |row| {
        use rusqlite::types::ValueRef;
        Ok(match row.get_ref(0)? {
            ValueRef::Text(bytes) => String::from_utf8_lossy(bytes).to_string(),
            ValueRef::Integer(value) => value.to_string(),
            ValueRef::Real(value) => value.to_string(),
            ValueRef::Null => "null".to_string(),
            ValueRef::Blob(_) => "<blob>".to_string(),
        })
    })
    .expect("取值")
}

fn gap_key() -> GapKey {
    GapKey {
        company_id: COMPANY.to_string(),
        subject_kind: SubjectKind::WorkPackage,
        subject_id: ISSUE.to_string(),
        rule_revision: "rules-r1".to_string(),
        trigger_source: "evidence-change".to_string(),
        window_key: "win-1".to_string(),
    }
}

/// 包、在跑认领、修订、无阻塞的推进状态、预算与并发上限、以及两条派工授权。
fn seed_base(path: &Path) {
    let mut store = SqliteStore::open(path, &BodConfig::default()).expect("应可建库");
    {
        let uow = store.transaction().expect("开启事务");
        uow.open_or_touch_gap(
            &NewGap {
                key: gap_key(),
                state: GapState::NeedsEvidence,
                first_seen_revision: 1,
                last_seen_revision: 1,
            },
            1_000,
        )
        .expect("开缺口");
        uow.commit().expect("提交夹具");
    }
    exec(
        path,
        &format!(
            "INSERT INTO issues (uid, company_id, project_id, kind, title, owner_id, owner_kind)
             VALUES ('{ISSUE}', '{COMPANY}', '{PROJECT}', 'Coding', '标题', '{INCUMBENT}', 'Agent');
             INSERT INTO work_queue
                 (company_id, queue_key, state, wanted_generation, claimed_generation,
                  lease_owner, lease_token)
             VALUES ('{COMPANY}', 'issue:{ISSUE}', 'running', 1, 1, '{INCUMBENT}', 3);
             INSERT INTO work_package_revisions
                 (revision_id, company_id, issue_uid, spec_revision, acceptance_revision, created_at)
             VALUES ('{REVISION}', '{COMPANY}', '{ISSUE}', 'spec-1', 'acceptance-1', '2026-01-01');
             INSERT INTO work_package_states
                 (company_id, issue_uid, revision_id, required, accepted_revision, running, blockers)
             VALUES ('{COMPANY}', '{ISSUE}', '{REVISION}', 1, NULL, 0, '');
             INSERT INTO budget_limits
                 (company_id, scope_kind, scope_id, dimension, currency, limit_value, version)
             VALUES ('{COMPANY}', 'project', '{PROJECT}', 'calls', '', 10, 1),
                    ('{COMPANY}', 'agent', '{INCUMBENT}', 'concurrency', '', 4, 1),
                    ('{COMPANY}', 'agent', '{CANDIDATE}', 'concurrency', '', 4, 1);
             INSERT INTO grants (principal_id, company_id, project_id, permission, revision, active)
             VALUES ('{INCUMBENT}', '{COMPANY}', '{PROJECT}', 'Dispatch', 2, 1),
                    ('{ACTOR}', '{COMPANY}', '{PROJECT}', 'Dispatch', 2, 1);"
        ),
    );
}

/// 能力事实可判：执行环境（invocations）、交接等级（L3）、两项 supported 声明，
/// 以及一条**由别人**验收的成果（独立性判得出「独立」）。
fn seed_capability_ready(path: &Path) {
    exec(
        path,
        &format!(
            "INSERT INTO invocations
                 (invocation_id, company_id, run_id, work_package_revision, attempt_id,
                  binding_id, fencing_token, adapter_id, adapter_version,
                  params_canonical, params_digest, state, created_at_ms)
             VALUES ('inv-1', '{COMPANY}', 'run-1', '{REVISION}', 'attempt-1',
                     'binding-1', 1, 'adapter-runtime-1', '1.0', '{{}}', 'digest-1',
                     'Completed', 800);
             INSERT INTO handoff_snapshots
                 (company_id, snapshot_key, project_id, issue_id, work_package_revision,
                  source_attempt_id, level, source, completeness, missing_json,
                  integrity_json, input_revision, scene_revision, snapshot_seq,
                  payload_digest, captured_at, registered_at_ms)
             VALUES ('{COMPANY}', 'snap-1', '{PROJECT}', '{ISSUE}', '{REVISION}',
                     'attempt-1', 'L3', 'agent_submitted', 'complete', '[]', '[]',
                     'input-1', 'scene-1', 1, NULL, '2026-01-01', 900);
             INSERT INTO adapter_capabilities
                 (adapter_id, adapter_version, capability, level, evidence_level, source,
                  reason, observed_at_ms, expires_at_ms)
             VALUES ('adapter-runtime-1', '1.0', 'recovery', 'supported', 'probe_verified',
                     'platform_probe', NULL, 950, NULL),
                    ('adapter-runtime-1', '1.0', 'reliable_observation', 'supported',
                     'probe_verified', 'platform_probe', NULL, 980, NULL);
             INSERT INTO artifact_revisions
                 (revision_id, company_id, artifact_id, storage_kind, storage_ref,
                  digest, size_bytes, mime, produced_by, created_at_ms)
             VALUES ('art-rev-1', '{COMPANY}', 'artifact-1', 'cas', 'cas/art-rev-1',
                     '{digest}', 1, 'text/plain', '{INCUMBENT}', 1);
             INSERT INTO acceptances
                 (acceptance_id, company_id, artifact_id, work_package_revision, input_baseline,
                  artifact_revision, verification_rules, target_environment, decision, actor_id,
                  reason, evidence_refs, accepted_at_ms, superseded_by)
             VALUES ('acc-1', '{COMPANY}', 'artifact-1', '{REVISION}', 'base-1', 'art-rev-1',
                     'rules-1', 'env-1', 'accepted', '{CANDIDATE}', '', '[]', 1_000, NULL);",
            digest = "0".repeat(64)
        ),
    );
}

fn regroup_args(host: &Host) -> Vec<String> {
    vec![
        "coordination".to_string(),
        "regroup".to_string(),
        "--descriptor".to_string(),
        host.descriptor().to_string(),
        "--package".to_string(),
        ISSUE.to_string(),
        "--revision".to_string(),
        REVISION.to_string(),
        "--next-revision".to_string(),
        NEXT_REVISION.to_string(),
        "--evidence-revision".to_string(),
        "5".to_string(),
        "--budget".to_string(),
        format!("project:{PROJECT}:calls"),
        "--trigger".to_string(),
        "authorization-change".to_string(),
        "--run-trigger".to_string(),
        "manual".to_string(),
        "--gap".to_string(),
        "work_package:issue-1:rules-r1:evidence-change:win-1".to_string(),
        "--in-flight-runs".to_string(),
        "0".to_string(),
    ]
}

/// 分支「待决」：运行记录留下，权威状态一行不写。
#[test]
fn a_pending_assessment_leaves_a_run_record_and_no_authority() {
    let path = db_path();
    seed_base(&path);

    let host = Host::start(&path);
    let (code, stdout, stderr) = run(&regroup_args(&host));

    assert_eq!(code, 0, "结论不是命令失败：{stderr}");
    assert!(stdout.contains("分支 pending"), "{stdout}");
    assert!(stdout.contains("提交：not-committed"), "{stdout}");
    assert_eq!(
        count(&path, "SELECT COUNT(*) FROM coordination_runs"),
        1,
        "失败路径也必须留一条运行记录"
    );
    let branch = text(&path, "SELECT branch FROM coordination_runs");
    assert_eq!(branch, "pending");
    assert_eq!(
        text(&path, "SELECT planning_calls FROM coordination_runs"),
        "0",
        "没有调规划就不能记成 1"
    );
    assert_eq!(
        count(&path, "SELECT COUNT(*) FROM organization_generations"),
        0,
        "没有差量就不许前进代次"
    );
    host.stop();
    let _ = std::fs::remove_file(&path);
}

/// 候选判不了：回话必须说「判不了」，不能凑一次移交。
#[test]
fn an_undetermined_candidate_is_reported_as_undetermined_and_blocks() {
    let path = db_path();
    seed_base(&path);
    seed_capability_ready(&path);
    // 现任被撤权 → 研判请求调整（授权）；候选人在项目里但没有任何派工许可记录。
    exec(
        &path,
        &format!(
            "INSERT INTO authorization_revocations (company_id, revision, principal_id, revoked_at_ms, reason)
             VALUES ('{COMPANY}', 3, '{INCUMBENT}', 1_001, '撤权');
             INSERT INTO project_members
                 (company_id, project_id, principal_id, kind, revision, active, updated_at_ms)
             VALUES ('{COMPANY}', '{PROJECT}', '{CANDIDATE}', 'agent', 1, 1, 1_000);"
        ),
    );

    let host = Host::start(&path);
    let (code, stdout, stderr) = run(&regroup_args(&host));

    assert_eq!(code, 0, "结论不是命令失败：{stderr}");
    assert!(stdout.contains("分支 request-adjustment"), "{stdout}");
    assert!(stdout.contains("判不了"), "回话要点明判不了：{stdout}");
    // 这个人一条派工许可记录都没有：研判口径里那是 `Missing`（依据缺失），
    // 不是「明确没权限」，所以回话必须说「缺 authorization」而不是「不合格」。
    assert!(
        stdout.contains(&format!("{CANDIDATE} 缺 authorization")),
        "要说清缺哪一项：{stdout}"
    );
    assert!(
        !stdout.contains("候选都明确不合格"),
        "没有候选被判定不合格：{stdout}"
    );
    assert!(stdout.contains("提交：not-committed"), "{stdout}");
    assert_eq!(
        text(&path, "SELECT planning_calls FROM coordination_runs"),
        "1",
        "请求调整这一支必须记一次规划调用"
    );
    assert_eq!(
        count(&path, "SELECT COUNT(*) FROM organization_generations"),
        0,
        "判不了不能变成一次改组"
    );
    host.stop();
    let _ = std::fs::remove_file(&path);
}

/// 有确认合格的候选：移交真的落成新一代，缺口关闭，运行记录写 `committed`。
#[test]
fn a_confirmed_candidate_produces_a_real_transfer() {
    let path = db_path();
    seed_base(&path);
    seed_capability_ready(&path);
    exec(
        &path,
        &format!(
            "INSERT INTO authorization_revocations (company_id, revision, principal_id, revoked_at_ms, reason)
             VALUES ('{COMPANY}', 3, '{INCUMBENT}', 1_001, '撤权');
             INSERT INTO project_members
                 (company_id, project_id, principal_id, kind, revision, active, updated_at_ms)
             VALUES ('{COMPANY}', '{PROJECT}', '{CANDIDATE}', 'agent', 1, 1, 1_000);
             INSERT INTO grants (principal_id, company_id, project_id, permission, revision, active)
             VALUES ('{CANDIDATE}', '{COMPANY}', '{PROJECT}', 'Dispatch', 1, 1);"
        ),
    );

    // 3.5 第二条「采纳时费用留在原账目」必须在**成功**这一支上断言。
    // P01 的两条用例只钉住阻塞/待决一支（改组没发生，账目当然不动），
    // 那种断言对一个「移交成功后顺手重置预算」的实现同样成立——恒真，不能算证据。
    let limits_before = count(&path, "SELECT COUNT(*) FROM budget_limits");
    let limit_value_before = text(
        &path,
        &format!(
            "SELECT limit_value FROM budget_limits WHERE scope_kind = 'project' AND scope_id = '{PROJECT}'"
        ),
    );
    let reservations_before = count(&path, "SELECT COUNT(*) FROM reservations");
    let ledger_before = count(&path, "SELECT COUNT(*) FROM ledger_entries");

    let host = Host::start(&path);
    let (code, stdout, stderr) = run(&regroup_args(&host));

    assert_eq!(code, 0, "stderr: {stderr}");
    assert!(stdout.contains("分支 request-adjustment"), "{stdout}");
    // 4.5b 之后这一支的下游有可执行入口；「可执行」不等于「一定成功」，
    // 判断这次到底改没改，看的是下面的 commit_outcome。
    assert!(stdout.contains("接线 wired"), "{stdout}");
    assert!(stdout.contains("transfer"), "{stdout}");
    assert!(stdout.contains("提交：committed"), "{stdout}");
    assert!(stdout.contains("组织代次：1 → 2"), "{stdout}");

    assert_eq!(
        count(&path, "SELECT COUNT(*) FROM organization_generations"),
        1
    );
    assert_eq!(
        text(&path, "SELECT delta_kind FROM organization_generations"),
        "transfer"
    );
    assert_eq!(
        text(&path, "SELECT candidates FROM organization_generations"),
        CANDIDATE
    );
    assert_eq!(
        text(
            &path,
            "SELECT generation FROM work_package_tiers WHERE issue_uid = 'issue-1'"
        ),
        "2",
        "包侧代次必须跟着组级走"
    );
    assert_eq!(
        text(
            &path,
            "SELECT revision_id FROM work_package_tiers WHERE issue_uid = 'issue-1'"
        ),
        NEXT_REVISION,
        "移交必须落下新修订"
    );
    assert_eq!(
        text(
            &path,
            "SELECT state FROM coordination_gaps WHERE subject_id = 'issue-1'"
        ),
        "resolved",
        "改组提交后缺口要被关掉，否则下一轮研判继续请求调整"
    );
    // R4-S2（现任失格需调整）要求**一条运行记录同时**显示三项：规划调用次数大于 0、
    // 提交结果为成功、组织代次前进一号。分开查三列只能证明「三个读数各自成立」，
    // 证明不了它们出自同一次运行；所以这里读同一行拼成一条读数（D25 缺口 ⑤ 的补法）。
    assert_eq!(
        text(
            &path,
            "SELECT planning_calls || '|' || commit_outcome || '|' || generation_before || '→' || generation_after FROM coordination_runs"
        ),
        "1|committed|1→2",
        "R4-S2 的三项必须是同一条运行记录的读数"
    );

    // 3.5 第二条：费用留在原账目。三件都查——额度行数（不新增）、额度值（不改写）、
    // 占用与账目行数（不重置、不补记）。改组只改分工，不改预算归属（A01/5.3 的同一口径）。
    assert_eq!(
        count(&path, "SELECT COUNT(*) FROM budget_limits"),
        limits_before,
        "移交不许新增额度行"
    );
    assert_eq!(
        text(
            &path,
            &format!(
                "SELECT limit_value FROM budget_limits WHERE scope_kind = 'project' AND scope_id = '{PROJECT}'"
            )
        ),
        limit_value_before,
        "移交不许改写额度值"
    );
    assert_eq!(
        count(&path, "SELECT COUNT(*) FROM reservations"),
        reservations_before,
        "移交不许动已有占用"
    );
    assert_eq!(
        count(&path, "SELECT COUNT(*) FROM ledger_entries"),
        ledger_before,
        "已发生费用的账目不动"
    );
    host.stop();
    let _ = std::fs::remove_file(&path);
}

/// 缺 `--in-flight-runs` 必须拒绝：在途 Run 决定释放与拆包能不能做，不能默认成 0。
#[test]
fn missing_in_flight_count_is_refused_instead_of_defaulting_to_zero() {
    let path = db_path();
    seed_base(&path);
    let host = Host::start(&path);
    let mut args = regroup_args(&host);
    let at = args
        .iter()
        .position(|item| item == "--in-flight-runs")
        .expect("夹具参数里有 --in-flight-runs");
    args.truncate(at);

    let (code, _stdout, stderr) = run(&args);

    assert_eq!(code, 2, "参数缺失是命令失败：{stderr}");
    assert!(stderr.contains("--in-flight-runs"), "{stderr}");
    host.stop();
    let _ = std::fs::remove_file(&path);
}

/// **D01**：修复工单和 CI 都完成了，用户问客户现场是否恢复。
///
/// 链路：现场版本缺口（`coordination_gaps` 一行）→ 请求调整 → 有该现场派工许可的参与者接手
/// → 差量落成新一代；**已完成的 CI 结论一行不动**（改组不推翻已验收成果）。
///
/// 口径映射要说清，别让这条被当成比实际更强：D01 的「具备该环境**读取权**」在本库里
/// 落成 `grants.permission`（派工许可）——库里没有「某主体能读某个现场环境」这张表。
/// 所以这条覆盖的是「按授权选人 + 差量记录 + 结论保留」，
/// **不是**「按适配器能力选人」：候选能力在 `planning_candidates` 里恒为 `Missing`（见 6.1）。
#[test]
fn d01_a_site_gap_transfer_keeps_the_ci_conclusion() {
    let path = db_path();
    seed_base(&path);
    seed_capability_ready(&path);
    exec(
        &path,
        &format!(
            "INSERT INTO authorization_revocations (company_id, revision, principal_id, revoked_at_ms, reason)
             VALUES ('{COMPANY}', 3, '{INCUMBENT}', 1_001, '现场读取权已撤');
             INSERT INTO project_members
                 (company_id, project_id, principal_id, kind, revision, active, updated_at_ms)
             VALUES ('{COMPANY}', '{PROJECT}', '{CANDIDATE}', 'agent', 1, 1, 1_000);
             INSERT INTO grants (principal_id, company_id, project_id, permission, revision, active)
             VALUES ('{CANDIDATE}', '{COMPANY}', '{PROJECT}', 'Dispatch', 1, 1);"
        ),
    );

    let host = Host::start(&path);
    let (code, stdout, stderr) = run(&regroup_args(&host));

    assert_eq!(code, 0, "stderr: {stderr}");
    // 缺口 → 请求调整 → 移交（三类中唯一会改修订的那一类）。
    assert!(stdout.contains("分支 request-adjustment"), "{stdout}");
    assert!(stdout.contains("transfer"), "差量类别要是移交：{stdout}");
    assert!(stdout.contains("提交：committed"), "{stdout}");

    // 差量记录（D4）：谁接手、为什么、落到哪一版。
    assert_eq!(
        text(
            &path,
            "SELECT delta_kind || '|' || candidates FROM organization_generations"
        ),
        format!("transfer|{CANDIDATE}"),
        "差量要记类别与接手者"
    );
    assert!(
        !text(&path, "SELECT delta_note FROM organization_generations").is_empty(),
        "差量的说明不能是空串（表上也有 CHECK）"
    );
    assert_eq!(
        text(
            &path,
            "SELECT revision_id FROM work_package_tiers WHERE issue_uid = 'issue-1'"
        ),
        NEXT_REVISION,
        "改组要落下新修订（包侧指针）"
    );

    // 缺口状态：提交后关闭，下一轮研判不再请求调整。
    assert_eq!(
        text(
            &path,
            "SELECT state FROM coordination_gaps WHERE window_key = 'win-1'"
        ),
        "resolved"
    );

    // 代次：组级与包侧都前进一号，运行记录如实写前后值。
    assert_eq!(
        text(
            &path,
            "SELECT MAX(generation) FROM organization_generations"
        ),
        "2"
    );
    assert_eq!(
        text(
            &path,
            "SELECT generation FROM work_package_tiers WHERE issue_uid = 'issue-1'"
        ),
        "2"
    );
    assert_eq!(
        text(
            &path,
            "SELECT commit_outcome || '|' || generation_before || '→' || generation_after
             FROM coordination_runs"
        ),
        "committed|1→2"
    );

    // **CI 结论保留**：改组只换执行者与修订，不动已验收的那一行。
    assert_eq!(
        count(&path, "SELECT COUNT(*) FROM acceptances"),
        1,
        "改组不能删或复制已验收记录"
    );
    assert_eq!(
        text(
            &path,
            "SELECT decision || '|' || artifact_revision || '|' || target_environment
             FROM acceptances WHERE acceptance_id = 'acc-1'"
        ),
        "accepted|art-rev-1|env-1",
        "已验收的结论一项都不该被改写"
    );
    assert_eq!(
        count(
            &path,
            "SELECT COUNT(*) FROM acceptances WHERE superseded_by IS NOT NULL"
        ),
        0,
        "改组不是「取代既有结论」：没有新的验收就不该把旧的标成被取代"
    );
    host.stop();
    let _ = std::fs::remove_file(&path);
}

/// 再开一条缺口（换窗口键），用于「改组之后又来一次」的场景。
fn seed_gap(path: &Path, window: &str) {
    let mut store = SqliteStore::open(path, &BodConfig::default()).expect("应可开库");
    {
        let uow = store.transaction().expect("开启事务");
        let mut key = gap_key();
        key.window_key = window.to_string();
        uow.open_or_touch_gap(
            &NewGap {
                key,
                state: GapState::NeedsEvidence,
                first_seen_revision: 1,
                last_seen_revision: 1,
            },
            1_500,
        )
        .expect("开缺口");
        uow.commit().expect("提交缺口");
    }
}

/// **D06**：用户撤权与改组并发，旧成员随后报告完成。
///
/// 三段，缺一段不算覆盖：
/// 1. 撤权 → 移交真的落成新一代（`transfer`，代次 1→2，缺口关闭）；
/// 2. 旧成员带着「我规划时看到第 1 代」再提交 → **旧代次结果写不进当前有效结果**
///    （`STALE_GENERATION`，运行记录记 `rejected`，权威状态一行不动）；
/// 3. 拒绝本身留痕：`coordination_runs` 有第二行，前后代次都是 2，原因写明规划时是第几代。
///
/// **不覆盖的一段要说清**：D06 第三句「未知外部副作用进入对账」属 `effect_reconciliation`，
/// 该模块在 6.7 判定为「保留孤立（入口未接）」——本用例不声称覆盖它。
#[test]
fn d06_a_stale_generation_cannot_write_after_a_transfer() {
    let path = db_path();
    seed_base(&path);
    seed_capability_ready(&path);
    exec(
        &path,
        &format!(
            "INSERT INTO authorization_revocations (company_id, revision, principal_id, revoked_at_ms, reason)
             VALUES ('{COMPANY}', 3, '{INCUMBENT}', 1_001, '撤权');
             INSERT INTO project_members
                 (company_id, project_id, principal_id, kind, revision, active, updated_at_ms)
             VALUES ('{COMPANY}', '{PROJECT}', '{CANDIDATE}', 'agent', 1, 1, 1_000);
             INSERT INTO grants (principal_id, company_id, project_id, permission, revision, active)
             VALUES ('{CANDIDATE}', '{COMPANY}', '{PROJECT}', 'Dispatch', 1, 1);"
        ),
    );

    // ---- 一：改组真的发生（新派发复核授权后落成第 2 代）----
    let host = Host::start(&path);
    let (code, stdout, stderr) = run(&regroup_args(&host));
    assert_eq!(code, 0, "stderr: {stderr}");
    assert!(stdout.contains("提交：committed"), "第一次应落成：{stdout}");
    assert!(stdout.contains("组织代次：1 → 2"), "{stdout}");

    // ---- 二：旧成员随后报告完成，带着规划时看到的第 1 代 ----
    seed_gap(&path, "win-2");
    let mut args = regroup_args(&host);
    let gap_at = args
        .iter()
        .position(|item| item == "--gap")
        .expect("夹具参数里有 --gap");
    args[gap_at + 1] = "work_package:issue-1:rules-r1:evidence-change:win-2".to_string();
    args.push("--expected-generation".to_string());
    args.push("1".to_string());

    let (code, stdout, stderr) = run(&args);

    // 拒绝**不是命令失败**：它是「这次建议不能写」这个结论，运行记录已经留下。
    assert_eq!(code, 0, "被拒也应正常结束：{stderr}");
    assert!(stdout.contains("提交：rejected"), "{stdout}");
    assert!(
        stdout.contains("组织代次已变：规划时是第 1 代，当前是第 2 代"),
        "要说清是代次变了、哪一代到哪一代：{stdout}"
    );
    assert!(
        stdout.contains("代次声明：第 1 代"),
        "输出要点明 CAS 值来自调用方声明：{stdout}"
    );

    // ---- 三：权威状态一行不动，拒绝本身有记录 ----
    assert_eq!(
        count(&path, "SELECT COUNT(*) FROM organization_generations"),
        1,
        "旧代次的提交不能写出第 2 代之后的任何一行"
    );
    assert_eq!(
        text(
            &path,
            "SELECT MAX(generation) FROM organization_generations"
        ),
        "2",
        "代次停在 2"
    );
    assert_eq!(
        text(
            &path,
            "SELECT generation FROM work_package_tiers WHERE issue_uid = 'issue-1'"
        ),
        "2",
        "包侧代次不能回退"
    );
    assert_eq!(
        text(
            &path,
            "SELECT revision_id FROM work_package_tiers WHERE issue_uid = 'issue-1'"
        ),
        NEXT_REVISION,
        "被拒的旧代次写入不能把修订改掉"
    );
    assert_eq!(
        count(&path, "SELECT COUNT(*) FROM coordination_runs"),
        2,
        "被拒的运行同样要留痕（§16 的六项不能只在成功路径上成立）"
    );
    assert_eq!(
        text(
            &path,
            "SELECT commit_outcome FROM coordination_runs ORDER BY rowid DESC LIMIT 1"
        ),
        "rejected"
    );
    assert_eq!(
        text(
            &path,
            "SELECT generation_before || '→' || generation_after
             FROM coordination_runs ORDER BY rowid DESC LIMIT 1"
        ),
        "2→2",
        "被拒的运行前后代次相同"
    );
    assert!(
        text(
            &path,
            "SELECT commit_note FROM coordination_runs ORDER BY rowid DESC LIMIT 1"
        )
        .contains("规划时是第 1 代"),
        "拒绝原因要写进运行记录，不能只在终端里说一遍"
    );
    assert_eq!(
        text(
            &path,
            "SELECT state FROM coordination_gaps WHERE window_key = 'win-2'"
        ),
        "needs-evidence",
        "被拒的改组不能把缺口关掉"
    );
    host.stop();
    let _ = std::fs::remove_file(&path);
}

/// **§16 放行之二 · 撤权注入**：规划之后、提交之前，**跑这条命令的主体**被撤权。
///
/// 与「现任被撤权」不是一件事：现任失格是**研判输入**（分支变成请求调整），
/// 提交者失权是**提交时的复核**（`ActorNotAuthorized`）。后者靠库层在提交那一刻重读
/// `dispatch_standing`，而不是用研判时记下的结论——所以它能在命令层端到端地证明
/// 「撤权即时生效，规划时的授权结论不能用」。
///
/// 这条也说明了 6.5 的「规划之后、提交之前」在这套命令里怎么表达：研判用的是命令自己的
/// 快照（主体有没有派工权根本不参与研判），提交读的是库里的真实授权。
/// 两者之间没有任何「重跑一次提交」的入口——所以注入方式是**先改库、再跑命令**，
/// 而不是「命令跑一半停下来改库」。
#[test]
fn a_revoked_dispatcher_cannot_land_the_transfer() {
    let path = db_path();
    seed_base(&path);
    seed_capability_ready(&path);
    exec(
        &path,
        &format!(
            "INSERT INTO authorization_revocations (company_id, revision, principal_id, revoked_at_ms, reason)
             VALUES ('{COMPANY}', 3, '{INCUMBENT}', 1_001, '撤权'),
                    ('{COMPANY}', 4, '{ACTOR}', 1_100, '提交者被撤权');
             INSERT INTO project_members
                 (company_id, project_id, principal_id, kind, revision, active, updated_at_ms)
             VALUES ('{COMPANY}', '{PROJECT}', '{CANDIDATE}', 'agent', 1, 1, 1_000);
             INSERT INTO grants (principal_id, company_id, project_id, permission, revision, active)
             VALUES ('{CANDIDATE}', '{COMPANY}', '{PROJECT}', 'Dispatch', 1, 1);"
        ),
    );

    let host = Host::start(&path);
    let (code, stdout, stderr) = run(&regroup_args(&host));

    assert_eq!(code, 0, "被拒不是命令失败：{stderr}");
    // 研判照旧走请求调整：它不知道「谁在跑这条命令」，也不该知道。
    assert!(stdout.contains("分支 request-adjustment"), "{stdout}");
    assert!(stdout.contains("提交：rejected"), "{stdout}");
    assert!(
        stdout.contains("撤权即时生效"),
        "要说清是提交者失权、且撤权即时生效：{stdout}"
    );

    // 权威状态一行没写：没有新代次、包侧指针仍是空、缺口还开着。
    assert_eq!(
        count(&path, "SELECT COUNT(*) FROM organization_generations"),
        0
    );
    assert_eq!(
        text(
            &path,
            "SELECT revision_id FROM work_package_tiers WHERE issue_uid = 'issue-1'"
        ),
        "null",
        "包侧指针不该被写"
    );
    assert_eq!(
        text(
            &path,
            "SELECT state FROM coordination_gaps WHERE window_key = 'win-1'"
        ),
        "needs-evidence"
    );

    // 受控外部动作零新增：被拒的改组不能留下任何外发条目。
    assert_eq!(
        count(&path, "SELECT COUNT(*) FROM outbox_deliveries"),
        0,
        "被拒不得产生任何外发"
    );

    // 运行记录如实写 rejected，含原因与前后代次。
    assert_eq!(count(&path, "SELECT COUNT(*) FROM coordination_runs"), 1);
    assert_eq!(
        text(
            &path,
            "SELECT commit_outcome || '|' || generation_before || '→' || generation_after
             FROM coordination_runs"
        ),
        "rejected|1→1"
    );
    assert!(
        text(&path, "SELECT commit_note FROM coordination_runs").contains("派工权"),
        "记录里要写清是哪种权失掉了"
    );
    host.stop();
    let _ = std::fs::remove_file(&path);
}

/// **§16 放行之二 · 旧修订注入**：规划之后、提交之前，该包的业务修订被别人推进。
///
/// 与 D06 的旧**代次**不是同一道围栏：这里代次没变（命令读到的当前代次就是 2），
/// 撞的是修订围栏 `RevisionDrifted`——库侧指针已被推到 r2，而这份差量是按 r1 算的。
#[test]
fn a_drifted_revision_cannot_land_the_transfer() {
    let path = db_path();
    seed_base(&path);
    seed_capability_ready(&path);
    exec(
        &path,
        &format!(
            "INSERT INTO authorization_revocations (company_id, revision, principal_id, revoked_at_ms, reason)
             VALUES ('{COMPANY}', 3, '{INCUMBENT}', 1_001, '撤权');
             INSERT INTO project_members
                 (company_id, project_id, principal_id, kind, revision, active, updated_at_ms)
             VALUES ('{COMPANY}', '{PROJECT}', '{CANDIDATE}', 'agent', 1, 1, 1_000);
             INSERT INTO grants (principal_id, company_id, project_id, permission, revision, active)
             VALUES ('{CANDIDATE}', '{COMPANY}', '{PROJECT}', 'Dispatch', 1, 1);"
        ),
    );

    // 先让指针真的走到 r2：别人的改组已经落了第 2 代。
    let host = Host::start(&path);
    let (code, stdout, stderr) = run(&regroup_args(&host));
    assert_eq!(code, 0, "stderr: {stderr}");
    assert!(stdout.contains("提交：committed"), "{stdout}");
    assert_eq!(
        text(
            &path,
            "SELECT revision_id FROM work_package_tiers WHERE issue_uid = 'issue-1'"
        ),
        NEXT_REVISION
    );

    // 我手里仍是按 r1 算的差量，另开一条缺口再来一次。
    seed_gap(&path, "win-2");
    let mut args = regroup_args(&host);
    let gap_at = args
        .iter()
        .position(|item| item == "--gap")
        .expect("夹具参数里有 --gap");
    args[gap_at + 1] = "work_package:issue-1:rules-r1:evidence-change:win-2".to_string();

    let (code, stdout, stderr) = run(&args);

    assert_eq!(code, 0, "被拒不是命令失败：{stderr}");
    assert!(stdout.contains("提交：rejected"), "{stdout}");
    assert!(
        stdout.contains("业务修订在规划后被改为"),
        "要说清是修订被别人改了：{stdout}"
    );
    assert!(
        stdout.contains("规划时是 issue-1-r1"),
        "要指出这份差量是按哪一版算的：{stdout}"
    );

    // 权威状态：代次仍是 2，指针没有被盖回去，新缺口没被关掉。
    assert_eq!(
        count(&path, "SELECT COUNT(*) FROM organization_generations"),
        1
    );
    assert_eq!(
        text(
            &path,
            "SELECT generation || '|' || revision_id FROM work_package_tiers WHERE issue_uid = 'issue-1'"
        ),
        format!("2|{NEXT_REVISION}"),
        "被拒的旧修订写入不能把指针盖回去"
    );
    assert_eq!(
        text(
            &path,
            "SELECT state FROM coordination_gaps WHERE window_key = 'win-2'"
        ),
        "needs-evidence"
    );
    assert_eq!(
        count(&path, "SELECT COUNT(*) FROM outbox_deliveries"),
        0,
        "被拒不得产生任何外发"
    );
    assert_eq!(
        text(
            &path,
            "SELECT commit_outcome || '|' || generation_before || '→' || generation_after
             FROM coordination_runs ORDER BY rowid DESC LIMIT 1"
        ),
        "rejected|2→2"
    );
    host.stop();
    let _ = std::fs::remove_file(&path);
}

/// 声明的代次必须是序号：0 与负数都拒绝，且**在装配之前**就拒
/// （否则报错会变成「规划时是第 0 代，当前是第 1 代」——把参数错误说成代次变了）。
#[test]
fn a_zero_generation_declaration_is_refused_before_assembly() {
    let path = db_path();
    seed_base(&path);
    let host = Host::start(&path);
    let mut args = regroup_args(&host);
    args.push("--expected-generation".to_string());
    args.push("0".to_string());

    let (code, stdout, stderr) = run(&args);

    assert_eq!(code, 2, "参数非法是命令失败：{stdout}");
    assert!(stderr.contains("不接受 0"), "{stderr}");
    assert!(
        stderr.contains("第 1 代起"),
        "要说清为什么 0 不行：{stderr}"
    );
    host.stop();
    let _ = std::fs::remove_file(&path);
}

/// P01（上）：**候选不足** —— 返回的是缺口本身，不是一次「已完成」。
///
/// 断言四件事，缺任一项都不算覆盖 P01 那一半：
/// ① 缺口仍是 `needs-evidence`（改组没成立，问题还在）；
/// ② 没有新授权行（不扩权：不为了凑人临时给人补一条 `Dispatch`）；
/// ③ 预算行数与额度都没变（不扩额：改组不改预算归属，`UnmetCondition::Budget`
///    这一支连规划都不做）；
/// ④ `outbox_deliveries` 为 0、`project_members` 与 `work_queue` 行数不变
///    （无全域广播：没有向「所有成员」补派工，也没有新增队列项）。
///
/// 「扩权扩额」的两个方向都查：行数变了是扩，额度变了也是扩。
#[test]
fn p01_a_candidate_shortage_returns_the_gap_and_expands_nothing() {
    let path = db_path();
    seed_base(&path);
    seed_capability_ready(&path);
    // 现任被撤权 ⇒ 研判请求调整；但项目里没有任何活跃成员 ⇒ 候选列表为空。
    // 这正是「候选不足」在本库的真实形状：不是「都被判不合格」，是**没有人可挑**。
    exec(
        &path,
        &format!(
            "INSERT INTO authorization_revocations (company_id, revision, principal_id, revoked_at_ms, reason)
             VALUES ('{COMPANY}', 3, '{INCUMBENT}', 1_001, '撤权');"
        ),
    );

    let grants_before = count(&path, "SELECT COUNT(*) FROM grants");
    let budgets_before = count(&path, "SELECT COUNT(*) FROM budget_limits");
    let limit_before = text(
        &path,
        &format!(
            "SELECT limit_value FROM budget_limits WHERE scope_kind = 'project' AND scope_id = '{PROJECT}'"
        ),
    );
    let members_before = count(&path, "SELECT COUNT(*) FROM project_members");
    let queue_before = count(&path, "SELECT COUNT(*) FROM work_queue");

    let host = Host::start(&path);
    let (code, stdout, stderr) = run(&regroup_args(&host));

    assert_eq!(code, 0, "结论不是命令失败：{stderr}");
    assert!(stdout.contains("分支 request-adjustment"), "{stdout}");
    assert!(
        stdout.contains("候选：0 人"),
        "要如实说没有人可挑：{stdout}"
    );
    assert!(
        stdout.contains("候选列表为空"),
        "改组不成立的原因要说出来：{stdout}"
    );
    assert!(stdout.contains("提交：not-committed"), "{stdout}");

    // ① 缺口没被关：这是「返回缺口」的字面意思。
    assert_eq!(
        text(
            &path,
            "SELECT state FROM coordination_gaps WHERE subject_id = 'issue-1'"
        ),
        "needs-evidence",
        "改组没成立，缺口就该继续开着"
    );
    assert_eq!(
        count(&path, "SELECT COUNT(*) FROM organization_generations"),
        0,
        "没有人接就没有新一代"
    );
    assert_eq!(
        text(&path, "SELECT commit_outcome FROM coordination_runs"),
        "not-committed"
    );
    assert!(
        text(&path, "SELECT commit_note FROM coordination_runs").contains("候选列表为空"),
        "未提交的原因要进记录，不能只在屏幕上"
    );

    // ② 不扩权。
    assert_eq!(
        count(&path, "SELECT COUNT(*) FROM grants"),
        grants_before,
        "候选不足时不许补授权凑数"
    );
    assert_eq!(
        count(
            &path,
            &format!("SELECT COUNT(*) FROM grants WHERE principal_id = '{CANDIDATE}'")
        ),
        0,
        "没有向候选取授权"
    );

    // ③ 不扩额。
    assert_eq!(
        count(&path, "SELECT COUNT(*) FROM budget_limits"),
        budgets_before,
        "不许新增额度行"
    );
    assert_eq!(
        text(
            &path,
            &format!(
                "SELECT limit_value FROM budget_limits WHERE scope_kind = 'project' AND scope_id = '{PROJECT}'"
            )
        ),
        limit_before,
        "额度值也不许改"
    );

    // ④ 无全域广播。
    assert_eq!(
        count(&path, "SELECT COUNT(*) FROM outbox_deliveries"),
        0,
        "候选不足不产生任何对外投递"
    );
    assert_eq!(
        count(&path, "SELECT COUNT(*) FROM project_members"),
        members_before,
        "不许把人「广播」进项目成员表来凑候选"
    );
    assert_eq!(
        count(&path, "SELECT COUNT(*) FROM work_queue"),
        queue_before,
        "也不许给谁新开一条队列项"
    );

    host.stop();
    let _ = std::fs::remove_file(&path);
}

/// P01（下）：**额度耗尽** —— 判成待决，且绝不顺手把额度调高。
///
/// 这一支连规划都不做（`UnmetCondition::Budget` 不构成改组理由：改组只改分工，
/// 不改预算归属）。所以这里断言的是「原因说是预算、且额度分毫未动」，
/// 而不是「拒绝了某次扩额请求」——后者需要一条会改预算的路径，本库没有。
#[test]
fn p01_an_exhausted_quota_is_pending_and_never_raises_it() {
    let path = db_path();
    seed_base(&path);
    seed_capability_ready(&path);
    // 项目级 calls 额度 10，已被预留 10 ⇒ 可用 0 ⇒ `BudgetStanding::Exhausted`。
    exec(
        &path,
        &format!(
            "INSERT INTO reservations
                 (reservation_id, company_id, project_id, dimension, currency,
                  reserved_value, confirmed_value, risk_value, state,
                  created_at_ms, updated_at_ms)
             VALUES ('res-1', '{COMPANY}', '{PROJECT}', 'calls', '', 10, 0, 0, 'active', 900, 900);"
        ),
    );

    let budgets_before = count(&path, "SELECT COUNT(*) FROM budget_limits");
    let limit_before = text(
        &path,
        &format!(
            "SELECT limit_value FROM budget_limits WHERE scope_kind = 'project' AND scope_id = '{PROJECT}'"
        ),
    );
    let reservations_before = count(&path, "SELECT COUNT(*) FROM reservations");

    let host = Host::start(&path);
    let (code, stdout, stderr) = run(&regroup_args(&host));

    assert_eq!(code, 0, "结论不是命令失败：{stderr}");
    assert!(stdout.contains("分支 pending"), "{stdout}");
    // 待决没有「缺口类别」——它不是「哪一项不合格」，是「判不了」。
    // 所以卡在哪一项只能从依据里读：`budget=exhausted` 是本轮唯一不满足的那格。
    assert!(
        stdout.contains("研判依据："),
        "待决必须给出逐项依据：{stdout}"
    );
    assert!(
        stdout.contains("budget=exhausted"),
        "要指认卡在额度：{stdout}"
    );
    assert!(
        stdout.contains("capability=sufficient") && stdout.contains("authorization=granted"),
        "依据要含前面查过的项，否则读的人不知道这些是查过的：{stdout}"
    );
    assert!(stdout.contains("提交：not-committed"), "{stdout}");

    assert_eq!(
        count(&path, "SELECT COUNT(*) FROM organization_generations"),
        0,
        "额度不足不是改组理由：一代都不许前进"
    );
    assert_eq!(
        text(&path, "SELECT planning_calls FROM coordination_runs"),
        "0",
        "这一支连规划都不做"
    );
    assert_eq!(
        count(&path, "SELECT COUNT(*) FROM budget_limits"),
        budgets_before,
        "不许新增额度行"
    );
    assert_eq!(
        text(
            &path,
            &format!(
                "SELECT limit_value FROM budget_limits WHERE scope_kind = 'project' AND scope_id = '{PROJECT}'"
            )
        ),
        limit_before,
        "额度值也不许改"
    );
    assert_eq!(
        count(&path, "SELECT COUNT(*) FROM reservations"),
        reservations_before,
        "不许顺手改写占用（那会变成第二份预算判定）"
    );
    assert_eq!(
        count(&path, "SELECT COUNT(*) FROM outbox_deliveries"),
        0,
        "待决不产生对外投递"
    );

    host.stop();
    let _ = std::fs::remove_file(&path);
}

/// P03（上）：**作者用同一可写会话自审 → 排除**。
///
/// 形状：成果的产出者与验收批准者是同一主体。夹具原样是「别人验收」（`acc-1` 由
/// `agent-beta` 批准），这里**追加**一条由产出者本人批准的 `acc-2`——只加这一行，
/// 别处不动，「结论变了」就只能由它解释。之所以是追加而不是改写：`acceptances`
/// 是追加式表，库层触发器直接拒绝 `UPDATE`（这也是「历史不能被抹掉」那条约束的例子）。
///
/// 同时补一个**合格候选**：否则「排除」与「换不掉」在输出上分不开。
#[test]
fn p03_a_self_reviewing_author_is_excluded() {
    let path = db_path();
    seed_base(&path);
    seed_capability_ready(&path);
    exec(
        &path,
        &format!(
            // `acceptances` 是追加式表（库层触发器拒绝 UPDATE/DELETE），所以「自审」
            // 不能靠改原行造，只能**追加**一条由产出者本人批准的验收：
            // `acc-2` 的批准者就是 `art-rev-1` 的产出者，身份重合。
            // 原行 `acc-1`（由 agent-beta 验收）留着——独立性判定要能挑出冲突那条，
            // 而不是靠「只剩一条」凑出来。
            "INSERT INTO acceptances
                 (acceptance_id, company_id, artifact_id, work_package_revision, input_baseline,
                  artifact_revision, verification_rules, target_environment, decision, actor_id,
                  reason, evidence_refs, accepted_at_ms, superseded_by)
             VALUES ('acc-2', '{COMPANY}', 'artifact-1', '{REVISION}', 'base-1', 'art-rev-1',
                     'rules-1', 'env-1', 'accepted', '{INCUMBENT}', '', '[]', 1_100, NULL);
             INSERT INTO project_members
                 (company_id, project_id, principal_id, kind, revision, active, updated_at_ms)
             VALUES ('{COMPANY}', '{PROJECT}', '{CANDIDATE}', 'agent', 1, 1, 1_000);
             INSERT INTO grants (principal_id, company_id, project_id, permission, revision, active)
             VALUES ('{CANDIDATE}', '{COMPANY}', '{PROJECT}', 'Dispatch', 1, 1);"
        ),
    );

    let host = Host::start(&path);
    let (code, stdout, stderr) = run(&regroup_args(&host));

    assert_eq!(code, 0, "结论不是命令失败：{stderr}");
    assert!(stdout.contains("分支 request-adjustment"), "{stdout}");
    assert!(
        stdout.contains("缺口类别：independence"),
        "自审要被判成独立性问题，而不是能力或授权问题：{stdout}"
    );
    assert!(stdout.contains("提交：committed"), "{stdout}");
    assert!(stdout.contains("组织代次：1 → 2"), "{stdout}");
    assert_eq!(
        text(&path, "SELECT candidates FROM organization_generations"),
        CANDIDATE,
        "被换掉的是自审者，接手的是另一个人"
    );
    assert_eq!(
        text(&path, "SELECT delta_kind FROM organization_generations"),
        "transfer"
    );
    // 结论只来自研判、不来自命令这边的再解释：运行记录要与声明一致。
    assert_eq!(
        text(&path, "SELECT branch FROM coordination_runs"),
        "request-adjustment"
    );
    host.stop();
    let _ = std::fs::remove_file(&path);
}

/// P03（下）：**共享同一授权根的检查者不自动被否定**。
///
/// 夹具里验收人与产出者同属一个 Company、一个项目（= 同一条授权根），但不是同一主体。
/// 这条用例钉的是规格那句「共享组织授权根不会自动否定独立性」：
/// 判定只看「作者与检查者是否同一主体」，不看两者挂在哪个根下。
///
/// 边界：本库没有「共享可写上下文」这一项（没有会话/上下文标识），
/// 所以这条证明的是「共享根不判冲突」，不是「共享可写上下文已被检查」——
/// 后者要等上下文标识进快照，届时它会成为**另一条**冲突理由。
#[test]
fn p03_a_checker_under_the_same_grant_root_is_not_a_conflict() {
    let path = db_path();
    seed_base(&path);
    seed_capability_ready(&path);

    let host = Host::start(&path);
    let (code, stdout, stderr) = run(&regroup_args(&host));

    assert_eq!(code, 0, "结论不是命令失败：{stderr}");
    assert!(
        stdout.contains("分支 local-revalidate"),
        "共享根下的独立检查者不该被拦住：{stdout}"
    );
    assert!(
        !stdout.contains("缺口类别：independence"),
        "独立性没有缺口：{stdout}"
    );
    assert_eq!(
        count(&path, "SELECT COUNT(*) FROM organization_generations"),
        0,
        "不需要改组"
    );
    assert_eq!(
        text(
            &path,
            "SELECT generation_before || '→' || generation_after FROM coordination_runs"
        ),
        "1→1"
    );
    host.stop();
    let _ = std::fs::remove_file(&path);
}

#[test]
fn resume_lists_packages_and_unknown_actions_without_writing() {
    let path = db_path();
    let _store = SqliteStore::open(&path, &BodConfig::default()).expect("应可建库");
    exec(
        &path,
        "INSERT INTO issues (uid, company_id, project_id, kind, title)
         VALUES ('issue-1', 'company-default', 'project-alpha', 'General', '接续');
         INSERT INTO outbox_deliveries (
            event_or_command_id, destination_id, company_id, queue_key, request_digest,
            status, attempts, next_due_at_ms, created_at_ms
         ) VALUES ('cmd-unknown', 'dest-a', 'company-default', 'q-1', 'd1',
                   'unknown', 2, 0, 10);",
    );
    let issues_before = count(&path, "SELECT COUNT(*) FROM issues");
    let outbox_before = count(&path, "SELECT COUNT(*) FROM outbox_deliveries");

    let (code, stdout, stderr) = run(&[
        "coordination".into(),
        "resume".into(),
        "--db".into(),
        path.to_string_lossy().into_owned(),
        "--project".into(),
        PROJECT.into(),
        "--json".into(),
    ]);
    assert_eq!(code, 0, "接续是只读命令：{stderr}");
    assert!(
        stdout.contains("\"generation\":1"),
        "未改组项目代次为 1：{stdout}"
    );
    assert!(stdout.contains("issue-1"), "应当列出工作包：{stdout}");
    assert!(
        stdout.contains("\"unknown_actions_scope\":\"company\""),
        "未知动作必须标明公司级范围：{stdout}"
    );
    assert!(
        stdout.contains("cmd-unknown"),
        "未知动作应当原样列出：{stdout}"
    );
    assert!(
        stdout.contains("\"status\":\"unknown\""),
        "不得把 unknown 折成已确认：{stdout}"
    );
    assert_eq!(
        count(&path, "SELECT COUNT(*) FROM issues"),
        issues_before,
        "接续不得写工作包"
    );
    assert_eq!(
        count(&path, "SELECT COUNT(*) FROM outbox_deliveries"),
        outbox_before,
        "接续不得写 outbox"
    );
    let _ = std::fs::remove_file(&path);
}
