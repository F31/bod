//! D08 端到端：同一目标先确定性输入、再来冲突新输入，补证后重验并允许收缩（P9 6.2）。
//!
//! 规范 v1.3.4 的 D08 原文（第 408 行）：「同一目标分别以确定性输入和出现冲突的新输入提交 /
//! 前者走 G0；后者按证据升档；补证后重验并允许收缩，档位轨迹及成本可查」。
//! 四个可观察结果，一条用例走完整个故事，因为**轨迹**只有在同一条时间线上才有意义：
//! 单看某一步都能过，拼起来才发现「升了没降回来」或「降了两档」。
//!
//! 两个边界先说清，免得把这里当成「全链路已接」的证据：
//!
//! 1. **提交入口是 `bod tier decide`**。`compute_tier::decide` 目前只有这一个调用点，
//!    协调提交链（`coordination regroup`）不调它——也就是说 D08 覆盖的是
//!    「档位判定 + 轨迹可查」，不是「协调提交时自动定档」。后者要等 4.1c 的能力口径。
//! 2. **成本**在这一层只有预算额度可查（`budget_limits`），`planning_calls` 属协调运行，
//!    由 6.4 的 A-T1 断言。所以这里断言的是「轨迹每一步都记了谁、何时、依据什么」
//!    与「升档没有顺带改额度」，而不是账单金额。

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
    std::env::temp_dir().join(format!("bod-d08-{}-{n}.sqlite", std::process::id()))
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

/// 去掉审计里 basis 的动作前缀。
///
/// `AuditEvent::for_write` 把依据拼成 `{action}:{evidence}`，所以落库的 basis 是
/// `change-compute-tier:conversion=...`。前缀里没有 `=`，证据段本身也不含 `:`
/// ——这两条是这个函数成立的前提，两边各自有依据（`audit_log::for_write` 与
/// `compute_tier::basis` 的格式）。
fn evidence(basis: &str) -> &str {
    match basis.split_once(':') {
        Some((head, rest)) if !head.contains('=') => rest,
        _ => basis,
    }
}

/// 从 `basis` 里取一个 `key=value` 段。`basis` 以 `;` 分段、段内不再有 `;`。
fn field<'a>(basis: &'a str, key: &str) -> Option<&'a str> {
    evidence(basis).split(';').find_map(|segment| {
        let rest = segment.strip_prefix(key)?.strip_prefix('=')?;
        Some(rest)
    })
}

/// 档位轨迹：按 `sequence` 升序取回 `(conversion, from, to)`。
///
/// 按 `sequence` 而不是 `decided_at`：同一毫秒内的两次判定是常态，用时间戳排序会抖。
/// 表头注释也写了这一点（`AUTOINCREMENT` 就是为稳定阅读顺序准备的）。
fn trail(path: &Path) -> Vec<(String, String, String)> {
    let conn = rusqlite::Connection::open(path).expect("应能打开库");
    let mut stmt = conn
        .prepare(
            "SELECT basis FROM audit_events
               WHERE action = 'change-compute-tier' ORDER BY sequence ASC",
        )
        .expect("应能准备查询");
    let rows = stmt
        .query_map([], |row| row.get::<_, String>(0))
        .expect("应能查轨迹");
    rows.map(|row| {
        let basis = row.expect("应能读 basis");
        let conversion = field(&basis, "conversion").unwrap_or("<缺失>").to_string();
        let from = field(&basis, "from").unwrap_or("<缺失>").to_string();
        let to = field(&basis, "to").unwrap_or("<缺失>").to_string();
        (conversion, from, to)
    })
    .collect()
}

fn decide(desc: &str, extra: &[&str]) -> (i32, String, String) {
    let mut args = vec!["tier", "decide", "--descriptor", desc, "--issue", ISSUE];
    args.extend_from_slice(extra);
    run(&args)
}

#[test]
fn the_same_target_goes_g0_then_rises_then_revalidates_then_descopes() {
    let path = db_path();
    seed(&path);
    let _host = Host::start(&path);
    let desc = _host.descriptor().to_string();

    let budget_rows_before = number(&path, "SELECT COUNT(*) FROM budget_limits");
    let budget_value_before = text(
        &path,
        "SELECT limit_value FROM budget_limits WHERE scope_id = 'project-alpha'",
    );

    // ① 确定性输入：输入确定 + 证据有效 + 必需检查具备 → 快路径 G0。
    let (code, stdout, stderr) = decide(
        &desc,
        &[
            "--trigger",
            "deterministic-input",
            "--trigger",
            "evidence-valid",
            "--trigger",
            "required-checks-available",
            "--window",
            "window-1",
        ],
    );
    assert_eq!(code, 0, "stdout={stdout} stderr={stderr}");
    assert!(
        stdout.contains("fast-path"),
        "确定性输入应走快路径：{stdout}"
    );
    assert!(
        stdout.contains("档位：首次写定 G0"),
        "库里本来没有档位，应记「首次写定」而不是「G0 → G0」：{stdout}"
    );

    // ② 冲突新输入：反证 + 现任适格，要求的档位是 G3 → 按证据升档。
    let (code, stdout, stderr) = decide(
        &desc,
        &[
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
        ],
    );
    assert_eq!(code, 0, "stdout={stdout} stderr={stderr}");
    assert!(stdout.contains("local-revalidate"), "{stdout}");
    assert!(
        stdout.contains("档位：G0 → G3"),
        "升档的起点应来自库里的当前档位：{stdout}"
    );
    assert_eq!(
        text(
            &path,
            "SELECT compute_tier || '|' || autonomy_level || '|' || risk_class
               FROM work_package_tiers WHERE issue_uid = 'issue-1'"
        )
        .as_deref(),
        Some("G3|L2|high"),
        "三轴一起写"
    );

    // ③ 补证后重验：证据补齐，但反证仍在 → 仍是局部重验，档位不掉。
    let (code, stdout, stderr) = decide(
        &desc,
        &[
            "--trigger",
            "counter-evidence",
            "--trigger",
            "incumbent-eligible",
            "--trigger",
            "evidence-valid",
            "--required",
            "G3",
            "--window",
            "window-3",
        ],
    );
    assert_eq!(code, 0, "stdout={stdout} stderr={stderr}");
    assert!(stdout.contains("local-revalidate"), "{stdout}");
    assert!(stdout.contains("档位：G3 → G3"), "补证不等于降档：{stdout}");

    // ④ 允许收缩：新证据有效 + 额外检查的价值下降 → 降一档。
    let (code, stdout, stderr) = decide(
        &desc,
        &[
            "--trigger",
            "check-value-declining",
            "--trigger",
            "evidence-valid",
            "--window",
            "window-4",
        ],
    );
    assert_eq!(code, 0, "stdout={stdout} stderr={stderr}");
    assert!(stdout.contains("descope"), "应允许收缩：{stdout}");
    assert!(
        stdout.contains("档位：G3 → G2"),
        "收缩只降一档，且从现行档位算起：{stdout}"
    );
    assert_eq!(
        text(
            &path,
            "SELECT compute_tier FROM work_package_tiers WHERE issue_uid = 'issue-1'"
        )
        .as_deref(),
        Some("G2"),
        "收缩后库里应是 G2"
    );

    // ⑤ 档位轨迹从审计读回：四步四行，且每步的起止档位连得上。
    let rows = trail(&path);
    assert_eq!(
        rows,
        vec![
            (
                "fast-path".to_string(),
                "none".to_string(),
                "G0".to_string()
            ),
            (
                "local-revalidate".to_string(),
                "G0".to_string(),
                "G3".to_string()
            ),
            (
                "local-revalidate".to_string(),
                "G3".to_string(),
                "G3".to_string()
            ),
            ("descope".to_string(), "G3".to_string(), "G2".to_string()),
        ],
        "轨迹应从审计里可重建（含起点与终点档位）"
    );
    // 连得上才是轨迹：后一行的起点必须是前一行的终点。
    for pair in rows.windows(2) {
        assert_eq!(pair[0].2, pair[1].1, "轨迹断档：{pair:?}");
    }

    // ⑥ 成本与责任可追：每一步都记了谁、何时；升档没有顺带改额度。
    assert_eq!(
        number(
            &path,
            "SELECT COUNT(*) FROM audit_events
               WHERE action = 'change-compute-tier' AND actor_id = 'cli-actor'"
        ),
        4,
        "四步都应记下执行主体"
    );
    assert_eq!(
        number(
            &path,
            "SELECT COUNT(*) FROM audit_events
               WHERE action = 'change-compute-tier'
                 AND (decided_at IS NULL OR trim(decided_at) = '')"
        ),
        0,
        "每一步都应有业务时间，否则人工投入无法按时间追"
    );
    assert_eq!(
        number(&path, "SELECT COUNT(*) FROM budget_limits"),
        budget_rows_before,
        "升档/收缩都不该新增预算行"
    );
    assert_eq!(
        text(
            &path,
            "SELECT limit_value FROM budget_limits WHERE scope_id = 'project-alpha'"
        ),
        budget_value_before,
        "升档/收缩都不该改额度"
    );
    // 档位判定不碰组织代次：D08 的轨迹是「档位」，不是「重组」。
    assert_eq!(
        number(
            &path,
            "SELECT generation FROM work_package_tiers WHERE issue_uid = 'issue-1'"
        ),
        1,
        "四次判定都不该推进组织代次"
    );
}
