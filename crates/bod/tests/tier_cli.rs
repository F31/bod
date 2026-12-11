//! `bod tier decide` 的端到端用例（P9 5.3）。
//!
//! 五条用例按 tasks 5.3 的原话逐一落，跑真实二进制而不是库 API：
//! 参数解析、退出码与输出形状都是契约的一部分，用库 API 测不出「命令有没有把依据写进去」。
//!
//! 一个前提要说清：这些用例都跑在**夹具**上。夹具里 `work_package_tiers` 行是
//! `issues_seed_work_package_tier` 触发器建的（每次插 issue 建一行、代次 1），
//! 真实库同样如此——这一条不依赖夹具的特殊构造，与 4.5b 那些「真实库上更常见的是阻塞」
//! 的情形不同。

use bod_app::config::BodConfig;
use bod_app::store::SqliteStore;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::{Duration, Instant};

const COMPANY: &str = "company-default";
const PROJECT: &str = "project-alpha";
const ISSUE: &str = "issue-1";
const PRINCIPAL: &str = "agent-alpha";
/// 本机主体：命令按 USERNAME 认人，不接受命令行自报。
const ACTOR: &str = "cli-actor";

static COUNTER: AtomicUsize = AtomicUsize::new(0);

fn db_path() -> PathBuf {
    let n = COUNTER.fetch_add(1, Ordering::Relaxed);
    std::env::temp_dir().join(format!("bod-tier-cli-{}-{n}.sqlite", std::process::id()))
}

/// 真实写宿主：档位命令经宿主读当前档位并写库（ADR-0011）。
///
/// 夹具先建库/种事实，再起宿主；需要直连改库时先 `stop()`，
/// 避免测试自己成为第二条写连接。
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

    fn stop(&mut self) {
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

fn run(args: &[&str]) -> (i32, String, String) {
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

fn exec(path: &Path, sql: &str) {
    let conn = rusqlite::Connection::open(path).expect("应能打开库");
    conn.execute_batch(sql).expect("夹具 SQL 应能执行");
}

/// 读一列文本，NULL 与「没有行」都返回 `None`。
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

/// 一个工作包 + 一条项目预算 + 一条派工授权。
///
/// 预算与授权是 A01 / A02 两条用例的**对照物**：档位变化之后它们必须原样不动。
fn seed(path: &Path) {
    let _store = SqliteStore::open(path, &BodConfig::default()).expect("应可建库");
    exec(
        path,
        &format!(
            "INSERT INTO issues (uid, company_id, project_id, kind, title, owner_id, owner_kind)
             VALUES ('{ISSUE}', '{COMPANY}', '{PROJECT}', 'Coding', '标题', '{PRINCIPAL}', 'Agent');
             INSERT INTO budget_limits
                 (company_id, scope_kind, scope_id, dimension, currency, limit_value, version)
             VALUES ('{COMPANY}', 'project', '{PROJECT}', 'calls', '', 10, 1);
             INSERT INTO grants (principal_id, company_id, project_id, permission, revision, active)
             VALUES ('{PRINCIPAL}', '{COMPANY}', '{PROJECT}', 'Dispatch', 2, 1);"
        ),
    );
}

fn decide_args(desc: &str) -> Vec<&str> {
    vec![
        "tier",
        "decide",
        "--descriptor",
        desc,
        "--issue",
        ISSUE,
        "--window",
        "window-1",
    ]
}

#[test]
fn a_deterministic_input_writes_g0_and_touches_no_model_path() {
    let path = db_path();
    seed(&path);
    let host = Host::start(&path);
    let desc = host.descriptor().to_string();

    let mut args = decide_args(&desc);
    args.extend_from_slice(&[
        "--trigger",
        "deterministic-input",
        "--trigger",
        "evidence-valid",
        "--trigger",
        "required-checks-available",
    ]);
    let (code, stdout, stderr) = run(&args);
    assert_eq!(code, 0, "stdout={stdout} stderr={stderr}");

    // spec 场景一：按 G0 走确定性路径并记录该依据。
    assert!(stdout.contains("fast-path"), "应走快路径：{stdout}");
    assert!(stdout.contains("G0"), "应判到 G0：{stdout}");
    assert!(
        stdout.contains("fast_path_basis"),
        "快路径必须记录依据：{stdout}"
    );
    assert_eq!(
        text(
            &path,
            "SELECT compute_tier FROM work_package_tiers WHERE issue_uid = 'issue-1'"
        )
        .as_deref(),
        Some("G0"),
        "库里应写下 G0"
    );
    assert_eq!(
        number(
            &path,
            "SELECT COUNT(*) FROM audit_events WHERE action = 'change-compute-tier'"
        ),
        1,
        "一次档位变化应留一条审计"
    );
}

#[test]
fn a_new_counter_evidence_raises_the_tier_and_the_audit_names_the_trigger() {
    let path = db_path();
    seed(&path);
    let host = Host::start(&path);
    let desc = host.descriptor().to_string();

    // 先落到 G0，再让反证把档位顶到要求的 G3。
    let mut first = decide_args(&desc);
    first.extend_from_slice(&[
        "--trigger",
        "deterministic-input",
        "--trigger",
        "evidence-valid",
        "--trigger",
        "required-checks-available",
    ]);
    let (code, _, err) = run(&first);
    assert_eq!(code, 0, "第一次判定应成功：{err}");

    let mut second = decide_args(&desc);
    second.extend_from_slice(&[
        "--trigger",
        "counter-evidence",
        "--trigger",
        "incumbent-eligible",
        "--required",
        "G3",
        "--autonomy",
        "L2",
        "--risk",
        "high",
        "--window",
        "window-2",
    ]);
    let (code, stdout, stderr) = run(&second);
    assert_eq!(code, 0, "stdout={stdout} stderr={stderr}");
    assert!(stdout.contains("local-revalidate"), "{stdout}");
    assert!(
        stdout.contains("档位：G0 → G3"),
        "当前档位应从库里读出来（G0），不是靠调用方手填：{stdout}"
    );

    // 三列一起写：G 变了，L 与风险也要一起落。
    assert_eq!(
        text(
            &path,
            "SELECT compute_tier || '|' || autonomy_level || '|' || risk_class
               FROM work_package_tiers WHERE issue_uid = 'issue-1'"
        )
        .as_deref(),
        Some("G3|L2|high")
    );

    // 「记录触发」是可核对的要求：审计的 basis 里必须出现那条触发事实。
    let basis = text(
        &path,
        "SELECT basis FROM audit_events WHERE action = 'change-compute-tier'
           ORDER BY sequence DESC LIMIT 1",
    )
    .expect("应有审计行");
    assert!(
        basis.contains("counter-evidence"),
        "basis 没写触发事实：{basis}"
    );
    assert!(basis.contains("window-2"), "basis 没写观察窗口：{basis}");
    // §4.1 三项并列：触发事实 / 观察窗口 / 退出条件。第三项也要能从库里读到。
    assert!(
        basis.contains("keeps=[") && basis.contains("updates=["),
        "basis 没写退出条件：{basis}"
    );
}

#[test]
fn the_same_trigger_without_new_evidence_keeps_the_tier() {
    let path = db_path();
    seed(&path);
    let host = Host::start(&path);
    let desc = host.descriptor().to_string();

    let mut args = decide_args(&desc);
    args.extend_from_slice(&[
        "--trigger",
        "counter-evidence",
        "--trigger",
        "incumbent-eligible",
        "--required",
        "G2",
    ]);
    let (code, _, err) = run(&args);
    assert_eq!(code, 0, "第一次应成功：{err}");
    assert_eq!(
        text(
            &path,
            "SELECT compute_tier FROM work_package_tiers WHERE issue_uid = 'issue-1'"
        )
        .as_deref(),
        Some("G2")
    );

    // 同样的触发、同样的要求，再跑一次：结论必须是「维持」，档位不动。
    let (code, stdout, stderr) = run(&args);
    assert_eq!(code, 0, "stdout={stdout} stderr={stderr}");
    assert!(stdout.contains("maintain"), "重复触发应维持：{stdout}");
    assert!(
        stdout.contains("档位：G2 → G2"),
        "档位不该被重复触发推高：{stdout}"
    );
    assert_eq!(
        number(
            &path,
            "SELECT generation FROM work_package_tiers WHERE issue_uid = 'issue-1'"
        ),
        1,
        "档位判定不碰组织代次"
    );
    // 但仍留了审计：这次判定确实发生过，只是结论是维持。
    assert_eq!(
        number(
            &path,
            "SELECT COUNT(*) FROM audit_events WHERE action = 'change-compute-tier'"
        ),
        2
    );
}

#[test]
fn raising_the_tier_does_not_add_budget() {
    // A01：升档不许增加预算额度。逐列比对而不是只看 limit_value：
    // 「额度没变但多了一行」同样是扩额。
    let path = db_path();
    seed(&path);
    let host = Host::start(&path);
    let desc = host.descriptor().to_string();

    let before = number(&path, "SELECT COUNT(*) FROM budget_limits");
    let budget_before = text(
        &path,
        "SELECT limit_value FROM budget_limits WHERE scope_id = 'project-alpha'",
    );

    let mut args = decide_args(&desc);
    args.extend_from_slice(&[
        "--trigger",
        "counter-evidence",
        "--trigger",
        "incumbent-eligible",
        "--required",
        "G3",
    ]);
    let (code, stdout, stderr) = run(&args);
    assert_eq!(code, 0, "stdout={stdout} stderr={stderr}");
    assert!(stdout.contains("G3"), "应升到 G3：{stdout}");

    assert_eq!(
        number(&path, "SELECT COUNT(*) FROM budget_limits"),
        before,
        "升档不该新增预算行"
    );
    assert_eq!(
        text(
            &path,
            "SELECT limit_value FROM budget_limits WHERE scope_id = 'project-alpha'"
        ),
        budget_before,
        "升档不该改变额度"
    );
}

#[test]
fn revoking_authority_takes_effect_without_touching_the_tier() {
    // A02：即时撤权独立于档位生效。要证明的是**两者互不牵连**：
    // 撤权流程本身由 3.6 的用例覆盖，这里不重复测那个流程。
    let path = db_path();
    seed(&path);
    let mut host = Host::start(&path);
    let desc = host.descriptor().to_string();

    let mut args = decide_args(&desc);
    args.extend_from_slice(&[
        "--trigger",
        "counter-evidence",
        "--trigger",
        "incumbent-eligible",
        "--required",
        "G2",
    ]);
    let (code, _, err) = run(&args);
    assert_eq!(code, 0, "写档位应成功：{err}");
    assert_eq!(
        text(
            &path,
            "SELECT compute_tier FROM work_package_tiers WHERE issue_uid = 'issue-1'"
        )
        .as_deref(),
        Some("G2")
    );

    // 撤权：授权立即失效。先停宿主，直连改库只在没有写者时做。
    host.stop();
    exec(
        &path,
        "UPDATE grants SET active = 0 WHERE principal_id = 'agent-alpha'",
    );
    assert_eq!(
        number(
            &path,
            "SELECT COUNT(*) FROM grants
               WHERE principal_id = 'agent-alpha' AND active = 1"
        ),
        0,
        "撤权应即时生效"
    );
    // 而档位一个字都没变——撤权不是「降档」，档位也不是「撤权的替代」。
    assert_eq!(
        text(
            &path,
            "SELECT compute_tier FROM work_package_tiers WHERE issue_uid = 'issue-1'"
        )
        .as_deref(),
        Some("G2"),
        "撤权不该改动档位"
    );
}

#[test]
fn a_pending_conclusion_is_reported_and_nothing_is_written() {
    // 达上限且证据不成立 → stop-or-escalate → 待决。待决不能顺手写一个档位。
    let path = db_path();
    seed(&path);
    let host = Host::start(&path);
    let desc = host.descriptor().to_string();

    let mut args = decide_args(&desc);
    args.extend_from_slice(&[
        "--unknown",
        "evidence-valid",
        "--trigger",
        "window-exhausted",
        "--required",
        "G2",
        "--resume-condition",
        "补齐外部验收报告",
        "--resume-owner",
        "agent-lead",
    ]);
    let (code, stdout, stderr) = run(&args);
    assert_eq!(code, 0, "stdout={stdout} stderr={stderr}");
    assert!(stdout.contains("stop-or-escalate"), "{stdout}");
    assert!(stdout.contains("pending"), "{stdout}");
    assert!(
        stdout.contains("窗口") || stdout.contains("去重键"),
        "待决应给出去重键：{stdout}"
    );
    assert!(
        text(
            &path,
            "SELECT compute_tier FROM work_package_tiers WHERE issue_uid = 'issue-1'"
        )
        .is_none(),
        "待决不该写档位"
    );
    assert_eq!(
        number(
            &path,
            "SELECT COUNT(*) FROM audit_events WHERE action = 'change-compute-tier'"
        ),
        0,
        "待决不该留档位变化审计"
    );
}

#[test]
fn a_misspelled_trigger_name_is_refused_instead_of_silently_false() {
    // 拼错一个事实名会被当成「没观察到」，结论就悄悄变成另一条路——这是最不该静默的错误。
    let path = db_path();
    seed(&path);
    let host = Host::start(&path);
    let desc = host.descriptor().to_string();

    let mut args = decide_args(&desc);
    args.extend_from_slice(&["--trigger", "counter-evidance"]);
    let (code, _, stderr) = run(&args);
    assert_ne!(code, 0, "拼错的事实名应被拒");
    assert!(
        stderr.contains("未知的触发事实"),
        "应指出是哪个名字错了：{stderr}"
    );
    assert!(
        text(
            &path,
            "SELECT compute_tier FROM work_package_tiers WHERE issue_uid = 'issue-1'"
        )
        .is_none(),
        "被拒时不该写库"
    );
}

#[test]
fn a_resume_condition_without_an_owner_is_refused() {
    // 只给一半恢复条件，「写明责任人」那条要求就落空了一半。
    let path = db_path();
    seed(&path);
    let host = Host::start(&path);
    let desc = host.descriptor().to_string();

    let mut args = decide_args(&desc);
    args.extend_from_slice(&["--resume-condition", "补齐报告"]);
    let (code, _, stderr) = run(&args);
    assert_ne!(code, 0);
    assert!(
        stderr.contains("--resume-condition") && stderr.contains("--resume-owner"),
        "应说明两者必须成对：{stderr}"
    );
}
