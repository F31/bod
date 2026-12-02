//! 切片 1 任务 1.5：写事务中途杀进程后，WAL 恢复不得留下半截业务行。
//!
//! HTTP 导入已 served（切片 1 / 3.1），生产装配在 3.2；这里走与 CLI 相同的
//! `import_delivery_source` 写路径：子进程 `BEGIN IMMEDIATE` 后写入、不提交，
//! 父进程 `TerminateProcess` / `kill` 再 `SqliteStore::open`。
//!
//! 两种都合法、都要验：
//! 1. 提交前被杀 → 跟踪项 / 来源 / 回执 / 审计均为 0；同一幂等键按首次执行完成。
//! 2. 提交后进程退出（调用方没拿到回执）→ 重放返回首次提交的完整结果。
//!
//! 子进程是本文件里 `#[ignore]` 的夹具，由父用例用 `--ignored --exact` 拉起。
//! 单独 `cargo test --ignored` 缺环境变量时夹具直接返回，不冒充通过业务断言。

use bod_app::config::BodConfig;
use bod_app::delivery_source::ImportSourceCommand;
use bod_app::delivery_tracking::{TrackingRow, TrackingState};
use bod_app::store::SqliteStore;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::time::{Duration, Instant};

const CLI_USER: &str = "cli-actor";
const IDEMPOTENCY_KEY: &str = "k-crash";
const HALF_TRACKING_ID: &str = "dt-half";
const ENV_DB: &str = "BOD_S1_CRASH_DB";
const ENV_READY: &str = "BOD_S1_CRASH_READY";

const BUSINESS_TABLES: &[&str] = &[
    "delivery_tracking",
    "delivery_sources",
    "delivery_tracking_sources",
    "delivery_command_receipts",
    "audit_events",
];

struct Fixture {
    child: Option<Child>,
    dir: PathBuf,
}

impl Drop for Fixture {
    fn drop(&mut self) {
        if let Some(mut child) = self.child.take() {
            let _ = child.kill();
            let _ = child.wait();
        }
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

fn temp_dir(tag: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!(
        "bod-host-crash-{tag}-{}-{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|value| value.as_nanos())
            .unwrap_or(0)
    ));
    std::fs::create_dir_all(&dir).expect("建临时目录");
    dir
}

fn import_command() -> ImportSourceCommand {
    ImportSourceCommand {
        idempotency_key: IDEMPOTENCY_KEY.to_string(),
        company_id: "company-default".to_string(),
        project_id: "project-1".to_string(),
        connection_id: "gh-1".to_string(),
        object_type: Some("pull-request".to_string()),
        provider_object_id: Some("PR_kw318".to_string()),
        locator: "acme/web#318".to_string(),
        title: "客户 A 登录失败".to_string(),
        requirement: String::new(),
        owner_id: CLI_USER.to_string(),
        targets: Vec::new(),
        source_revision: None,
        new_tracking_id: String::new(),
        new_source_id: String::new(),
        new_candidate_id: String::new(),
        imported_by: CLI_USER.to_string(),
        correlation_id: "crash-import".to_string(),
        decided_at: "2026-11-29T00:00:00Z".to_string(),
    }
    .with_derived_ids()
}

fn half_tracking_row() -> TrackingRow {
    TrackingRow {
        tracking_id: HALF_TRACKING_ID.to_string(),
        company_id: "company-default".to_string(),
        project_id: "project-1".to_string(),
        title: "半截跟踪项".to_string(),
        requirement: "只写入跟踪项、没有回执".to_string(),
        owner_id: CLI_USER.to_string(),
        state: TrackingState::Open,
        issue_uid: None,
        run_uid: None,
        attempt_id: None,
        resource_version: 1,
        created_at_ms: 1,
        updated_at_ms: 1,
    }
}

fn seed_database(db: &Path) {
    drop(SqliteStore::open(db, &BodConfig::default()).expect("建库应成功"));
    // 导入写的是调用方**点名**的项目：先把这个本机账户登记成成员。
    // 这条用例要验的是崩溃恢复，不是权限——缺这一行会先撞上 `BOD_SCOPE_DENIED`。
    rusqlite::Connection::open(db)
        .expect("应能打开库")
        .execute_batch(&format!(
            "INSERT INTO project_members(company_id,project_id,principal_id,kind,revision,active,updated_at_ms) \
             VALUES('company-default','project-1','{CLI_USER}','user',1,1,1);"
        ))
        .expect("成员资格应可写入");
}

/// 崩溃恢复之后给 CLI 用的写宿主：`tracking import` 不再直连库。
struct WriteHost {
    child: Child,
    descriptor: PathBuf,
    dir: PathBuf,
}

impl WriteHost {
    fn start(db: &Path) -> Self {
        let dir = db.with_extension("host");
        std::fs::create_dir_all(&dir).expect("建宿主目录");
        let descriptor = dir.join("host.endpoint.json");
        let mut child = Command::new(env!("CARGO_BIN_EXE_bod"))
            .args(["serve", "--listen", "127.0.0.1:0", "--descriptor"])
            .arg(&descriptor)
            .arg("--db")
            .arg(db)
            .env("USERNAME", CLI_USER)
            .env("USER", CLI_USER)
            .env("LOGNAME", CLI_USER)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .expect("应能启动 bod serve");
        let deadline = Instant::now() + Duration::from_secs(20);
        while Instant::now() < deadline {
            if descriptor.exists() {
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

impl Drop for WriteHost {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

fn table_count(path: &Path, table: &str) -> i64 {
    let conn = rusqlite::Connection::open(path).expect("应能打开库");
    conn.query_row(&format!("SELECT COUNT(*) FROM {table}"), [], |row| {
        row.get(0)
    })
    .expect("应能计数")
}

fn table_count_where(path: &Path, table: &str, tracking_id: &str) -> i64 {
    let conn = rusqlite::Connection::open(path).expect("应能打开库");
    conn.query_row(
        &format!("SELECT COUNT(*) FROM {table} WHERE tracking_id = ?1"),
        [tracking_id],
        |row| row.get(0),
    )
    .expect("应能按 id 计数")
}

fn assert_empty_business_tables(db: &Path) {
    for table in BUSINESS_TABLES {
        assert_eq!(
            table_count(db, table),
            0,
            "恢复后 {table} 必须为空，不能留下半截写入"
        );
    }
}

fn reopen_after_crash(db: &Path) {
    let deadline = Instant::now() + Duration::from_secs(5);
    loop {
        match SqliteStore::open(db, &BodConfig::default()) {
            Ok(store) => {
                drop(store);
                return;
            }
            Err(err) if Instant::now() < deadline => {
                let _ = err;
                std::thread::sleep(Duration::from_millis(20));
            }
            Err(err) => panic!("崩溃后打开库失败：{err}"),
        }
    }
}

fn spawn_child(test_name: &str, db: &Path, ready: &Path) -> Child {
    Command::new(std::env::current_exe().expect("当前测试二进制"))
        .args(["--ignored", "--exact", test_name, "--nocapture"])
        .env(ENV_DB, db)
        .env(ENV_READY, ready)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::piped())
        .spawn()
        .expect("应能拉起崩溃夹具子进程")
}

fn wait_ready(child: &mut Child, ready: &Path) {
    let deadline = Instant::now() + Duration::from_secs(20);
    while Instant::now() < deadline {
        if ready.is_file() {
            return;
        }
        if let Some(status) = child.try_wait().expect("探测子进程") {
            let stderr = child
                .stderr
                .take()
                .map(|mut pipe| {
                    let mut buf = String::new();
                    let _ = std::io::Read::read_to_string(&mut pipe, &mut buf);
                    buf
                })
                .unwrap_or_default();
            panic!("夹具在写出就绪标记前退出（{status}）：{stderr}");
        }
        std::thread::sleep(Duration::from_millis(20));
    }
    let _ = child.kill();
    let _ = child.wait();
    panic!("夹具未在 20 s 内写出就绪标记");
}

fn kill_child(child: &mut Child) {
    child.kill().expect("应能杀掉持有未提交事务的进程");
    let _ = child.wait();
}

fn cli_import(host: &WriteHost) -> (i32, serde_json::Value, String) {
    let output = Command::new(env!("CARGO_BIN_EXE_bod"))
        .args([
            "tracking",
            "import",
            "--descriptor",
            host.descriptor(),
            "--key",
            IDEMPOTENCY_KEY,
            "--project",
            "project-1",
            "--connection",
            "gh-1",
            "--object-type",
            "pull-request",
            "--provider-object-id",
            "PR_kw318",
            "--locator",
            "acme/web#318",
            "--title",
            "客户 A 登录失败",
            "--json",
        ])
        .env("USERNAME", CLI_USER)
        .env("USER", CLI_USER)
        .env("LOGNAME", CLI_USER)
        .output()
        .expect("应能启动 bod 二进制");
    let stdout = String::from_utf8_lossy(&output.stdout).to_string();
    let stderr = String::from_utf8_lossy(&output.stderr).to_string();
    let code = output.status.code().unwrap_or(-1);
    let value = if code == 0 {
        serde_json::from_str(&stdout).unwrap_or_else(|_| {
            panic!("导入应输出 JSON：stdout={stdout} stderr={stderr}");
        })
    } else {
        serde_json::Value::Null
    };
    (code, value, stderr)
}

fn child_paths() -> Option<(PathBuf, PathBuf)> {
    let db = std::env::var_os(ENV_DB)?;
    let ready = std::env::var_os(ENV_READY)?;
    Some((PathBuf::from(db), PathBuf::from(ready)))
}

fn signal_ready_and_hold(ready: &Path) -> ! {
    std::fs::write(ready, b"ready").expect("写出就绪标记");
    loop {
        std::thread::sleep(Duration::from_secs(60));
    }
}

/// 提交前被杀：WAL 恢复后半截跟踪项与完整导入都不得出现；同键按首次执行。
#[test]
fn killed_before_commit_leaves_no_half_tracking_and_same_key_is_first_run() {
    let dir = temp_dir("uncommitted");
    let db = dir.join("bod.db");
    let ready = dir.join("ready");
    seed_database(&db);

    let mut fixture = Fixture {
        child: Some(spawn_child("child_holds_uncommitted_import", &db, &ready)),
        dir,
    };
    let child = fixture.child.as_mut().expect("夹具子进程");
    wait_ready(child, &ready);
    kill_child(child);
    fixture.child = None;

    reopen_after_crash(&db);
    assert_empty_business_tables(&db);
    assert_eq!(
        table_count(&db, "delivery_tracking"),
        0,
        "半截跟踪项不得在恢复后出现"
    );

    let host = WriteHost::start(&db);
    let (code, outcome, stderr) = cli_import(&host);
    assert_eq!(code, 0, "同键重放必须可执行：{stderr}");
    assert_eq!(
        outcome["replayed"],
        serde_json::json!(false),
        "未提交的命令没有回执，必须作为首次执行：{outcome}"
    );
    assert_eq!(
        outcome["created_tracking"],
        serde_json::json!(true),
        "首次执行应建跟踪项：{outcome}"
    );
    assert_eq!(table_count(&db, "delivery_tracking"), 1);
    assert_eq!(table_count(&db, "delivery_command_receipts"), 1);
    assert_ne!(
        outcome["tracking_id"].as_str(),
        Some(HALF_TRACKING_ID),
        "恢复后的首次导入不得复用未提交的半截 id"
    );
    assert_eq!(
        table_count_where(&db, "delivery_tracking", HALF_TRACKING_ID),
        0,
        "半截跟踪项不得在提交后出现"
    );

    let (code, replay, stderr) = cli_import(&host);
    assert_eq!(code, 0, "提交后的同键重放必须成功：{stderr}");
    assert_eq!(
        replay["replayed"],
        serde_json::json!(true),
        "首次提交之后同键必须返回首次结果：{replay}"
    );
    assert_eq!(replay["tracking_id"], outcome["tracking_id"]);
    assert_eq!(table_count(&db, "delivery_tracking"), 1);
    assert_eq!(table_count(&db, "delivery_command_receipts"), 1);
}

/// 提交后进程被杀（调用方没拿到回执）：同一键重放首次完整结果。
#[test]
fn killed_after_commit_replays_the_first_result() {
    let dir = temp_dir("committed");
    let db = dir.join("bod.db");
    let ready = dir.join("ready");
    seed_database(&db);

    let mut fixture = Fixture {
        child: Some(spawn_child("child_holds_after_commit", &db, &ready)),
        dir,
    };
    let child = fixture.child.as_mut().expect("夹具子进程");
    wait_ready(child, &ready);
    kill_child(child);
    fixture.child = None;

    reopen_after_crash(&db);
    assert_eq!(table_count(&db, "delivery_tracking"), 1);
    assert_eq!(table_count(&db, "delivery_command_receipts"), 1);
    let tracking_id = rusqlite::Connection::open(&db)
        .expect("读跟踪项")
        .query_row("SELECT tracking_id FROM delivery_tracking", [], |row| {
            row.get::<_, String>(0)
        })
        .expect("应有一行跟踪项");

    let host = WriteHost::start(&db);
    let (code, outcome, stderr) = cli_import(&host);
    assert_eq!(code, 0, "同键重放必须成功：{stderr}");
    assert_eq!(
        outcome["replayed"],
        serde_json::json!(true),
        "已提交的导入必须返回首次结果：{outcome}"
    );
    assert_eq!(
        outcome["tracking_id"].as_str(),
        Some(tracking_id.as_str()),
        "{outcome}"
    );
    assert_eq!(table_count(&db, "delivery_tracking"), 1);
    assert_eq!(table_count(&db, "delivery_command_receipts"), 1);
}

#[test]
#[ignore = "由父用例以子进程拉起；单独跑没有库路径"]
fn child_holds_uncommitted_import() {
    let Some((db, ready)) = child_paths() else {
        return;
    };
    let mut store = SqliteStore::open(&db, &BodConfig::default()).expect("打开业务库");
    let uow = store.transaction().expect("BEGIN IMMEDIATE");
    uow.insert_delivery_tracking(&half_tracking_row())
        .expect("写入半截跟踪项");
    let imported = uow
        .import_delivery_source(&import_command(), 1_000)
        .expect("导入应写入事务");
    assert!(
        imported.created_tracking && !imported.replayed,
        "夹具必须真的写入，不能提前命中回执：{imported:?}"
    );
    signal_ready_and_hold(&ready);
}

#[test]
#[ignore = "由父用例以子进程拉起；单独跑没有库路径"]
fn child_holds_after_commit() {
    let Some((db, ready)) = child_paths() else {
        return;
    };
    let mut store = SqliteStore::open(&db, &BodConfig::default()).expect("打开业务库");
    {
        let uow = store.transaction().expect("BEGIN IMMEDIATE");
        let imported = uow
            .import_delivery_source(&import_command(), 1_000)
            .expect("导入应写入事务");
        assert!(imported.created_tracking && !imported.replayed);
        uow.commit().expect("提交");
    }
    drop(store);
    signal_ready_and_hold(&ready);
}
