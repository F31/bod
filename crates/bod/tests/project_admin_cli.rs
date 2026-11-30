//! `bod member` / `bod operator` 的端到端用例（切片 1 / 5.3）。
//!
//! 这两条命令改的是**授权输入**：成员与发布操作人决定后面所有写入口的准入。
//! 所以用例跑真实二进制 + 真实宿主，而不是直接调命令层——参数解析、退出码、
//! 拒绝码与「库到底有没有被写」都是契约的一部分。
//!
//! 主体怎么来：宿主按本机账户装配（ADR-0007 第 6 条），用例只能改子进程环境。
//! 管理权怎么来：验收路径是 `bod serve --bootstrap-admin`（冷启动那一次）；
//! 需要「已经有管理者」的前置时，夹具直接写 `grants`——那些用例的被测对象是
//! 「有/没有管理权时行为是否不同」，授权本身已经在冷启动用例里验过。

use bod_app::config::BodConfig;
use bod_app::store::SqliteStore;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::atomic::{AtomicUsize, Ordering};

const CLI_USER: &str = "cli-actor";
const COMPANY: &str = "company-default";
const PROJECT: &str = "project-1";

static COUNTER: AtomicUsize = AtomicUsize::new(0);

fn db_path() -> PathBuf {
    let n = COUNTER.fetch_add(1, Ordering::Relaxed);
    std::env::temp_dir().join(format!("bod-admin-cli-{}-{n}.sqlite", std::process::id()))
}

/// 建库（跑迁移），不写业务事实。
fn seed_schema(path: &Path) {
    let _store = SqliteStore::open(path, &BodConfig::default()).expect("应可建库");
}

fn grant(path: &Path, principal: &str, project: Option<&str>) {
    let conn = rusqlite::Connection::open(path).expect("应能打开库");
    let project_value = project.map(str::to_string);
    conn.execute(
        "INSERT INTO grants (principal_id, company_id, project_id, permission, revision, active)
         VALUES (?1, ?2, ?3, 'ManageScope', 1, 1)",
        rusqlite::params![principal, COMPANY, project_value],
    )
    .expect("管理权夹具应写入");
}

fn count(path: &Path, sql: &str) -> i64 {
    let conn = rusqlite::Connection::open(path).expect("应能打开库");
    conn.query_row(sql, [], |row| row.get(0))
        .expect("计数应成功")
}

struct Host {
    child: std::process::Child,
    descriptor: String,
    dir: PathBuf,
}

impl Drop for Host {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

fn start_host(path: &Path) -> Host {
    start_host_with(path, &[])
}

/// 带额外启动参数的宿主。`--bootstrap-admin` 只在启动那一刻生效，
/// 所以冷启动授权只能在这条路径上验。
fn start_host_with(path: &Path, extra: &[&str]) -> Host {
    let dir = path.with_extension("host");
    std::fs::create_dir_all(&dir).expect("建宿主目录");
    let descriptor = dir.join("host.endpoint.json");
    let mut command = Command::new(env!("CARGO_BIN_EXE_bod"));
    command
        .args(["serve", "--listen", "127.0.0.1:0", "--descriptor"])
        .arg(&descriptor)
        .arg("--db")
        .arg(path)
        .args(extra)
        .env("USERNAME", CLI_USER)
        .env("USER", CLI_USER)
        .env("LOGNAME", CLI_USER)
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null());
    let mut child = command.spawn().expect("应能启动 bod serve");
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(20);
    while std::time::Instant::now() < deadline {
        if descriptor.exists() {
            return Host {
                child,
                descriptor: descriptor.to_string_lossy().to_string(),
                dir,
            };
        }
        std::thread::sleep(std::time::Duration::from_millis(20));
    }
    let _ = child.kill();
    let _ = child.wait();
    let _ = std::fs::remove_dir_all(&dir);
    panic!("宿主未在 20 s 内写出描述文件");
}

/// 启动后**应当退出**的 serve（预期失败的那些开关）。
///
/// 不直接用 `output()`：真出了「本该失败却服务起来了」的回归，`output()` 会一直等下去，
/// 而 CI 上表现成「用例卡死」——那是排障成本最高的一种红。
fn serve_to_exit(path: &Path, extra: &[&str]) -> (i32, String, String) {
    let dir = path.with_extension("host-exit");
    std::fs::create_dir_all(&dir).expect("建宿主目录");
    let descriptor = dir.join("host.endpoint.json");
    let mut child = Command::new(env!("CARGO_BIN_EXE_bod"))
        .args(["serve", "--listen", "127.0.0.1:0", "--descriptor"])
        .arg(&descriptor)
        .arg("--db")
        .arg(path)
        .args(extra)
        .env("USERNAME", CLI_USER)
        .env("USER", CLI_USER)
        .env("LOGNAME", CLI_USER)
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped())
        .spawn()
        .expect("应能启动 bod serve");
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(20);
    let status = loop {
        match child.try_wait().expect("应能查询子进程状态") {
            Some(status) => break status,
            None if std::time::Instant::now() > deadline => {
                let _ = child.kill();
                let _ = child.wait();
                let _ = std::fs::remove_dir_all(&dir);
                panic!("serve 没有在 20 s 内退出：{extra:?}");
            }
            None => std::thread::sleep(std::time::Duration::from_millis(20)),
        }
    };
    let output = child.wait_with_output().expect("应能取回输出");
    let _ = std::fs::remove_dir_all(&dir);
    (
        status.code().unwrap_or(-1),
        String::from_utf8_lossy(&output.stdout).to_string(),
        String::from_utf8_lossy(&output.stderr).to_string(),
    )
}

/// 以指定本机账户跑命令。主体由宿主装配，命令行上没有覆盖开关。
fn run_as(user: &str, args: &[&str]) -> (i32, String, String) {
    let output = Command::new(env!("CARGO_BIN_EXE_bod"))
        .args(args)
        .env("USERNAME", user)
        .env("USER", user)
        .env("LOGNAME", user)
        .output()
        .expect("应能启动 bod 二进制");
    (
        output.status.code().unwrap_or(-1),
        String::from_utf8_lossy(&output.stdout).to_string(),
        String::from_utf8_lossy(&output.stderr).to_string(),
    )
}

/// 没有管理权：拒绝码必须是 403 那一档，且一行都不写。
///
/// 这条路径最容易糊过去的方式是「先建行再说」——所以断言查的是表里有没有行，
/// 不是只查退出码。
#[test]
fn member_add_without_manage_scope_is_denied_and_writes_nothing() {
    let path = db_path();
    seed_schema(&path);
    let host = start_host(&path);

    let (code, stdout, stderr) = run_as(
        CLI_USER,
        &[
            "member",
            "add",
            "--project",
            PROJECT,
            "--principal",
            "user-new",
            "--descriptor",
            &host.descriptor,
        ],
    );
    assert_ne!(code, 0, "没有管理权必须失败，实际 stdout：{stdout}");
    assert!(
        stderr.contains("BOD_SCOPE_DENIED"),
        "拒绝码要与 2.1 一致：{stderr}"
    );
    assert_eq!(
        count(&path, "SELECT COUNT(*) FROM project_members"),
        0,
        "被拒不得留下成员行"
    );
    assert_eq!(
        count(&path, "SELECT COUNT(*) FROM audit_events"),
        0,
        "被拒不得留下审计行（拒绝留痕由写路径自己决定，不在客户端补）"
    );
}

/// 有管理权：登记落库；同请求重放不推进修订、不写第二笔审计。
#[test]
fn member_add_lands_and_replays_without_a_second_audit() {
    let path = db_path();
    seed_schema(&path);
    grant(&path, CLI_USER, Some(PROJECT));
    let host = start_host(&path);
    let args = [
        "member",
        "add",
        "--project",
        PROJECT,
        "--principal",
        "user-new",
        "--descriptor",
        &host.descriptor,
    ];

    let (code, stdout, stderr) = run_as(CLI_USER, &args);
    assert_eq!(code, 0, "管理者登记应成功：{stderr}");
    assert!(stdout.contains("已登记"), "输出要说清结论：{stdout}");
    assert_eq!(
        count(
            &path,
            "SELECT COUNT(*) FROM project_members WHERE active = 1"
        ),
        1
    );
    assert_eq!(count(&path, "SELECT COUNT(*) FROM audit_events"), 1);

    let (code, stdout, stderr) = run_as(CLI_USER, &args);
    assert_eq!(code, 0, "在职重放不是失败：{stderr}");
    assert!(
        stdout.contains("已经是目标状态"),
        "重放要说明没改动：{stdout}"
    );
    assert_eq!(
        count(&path, "SELECT COUNT(*) FROM project_members"),
        1,
        "重放不得写第二行成员"
    );
    assert_eq!(
        count(&path, "SELECT COUNT(*) FROM audit_events"),
        1,
        "重放不得追加第二条审计"
    );
}

/// 停用：主体从事实装配里消失（`active = 1` 的行归零）。
#[test]
fn member_remove_deactivates_the_member() {
    let path = db_path();
    seed_schema(&path);
    grant(&path, CLI_USER, Some(PROJECT));
    let host = start_host(&path);

    let (code, _, stderr) = run_as(
        CLI_USER,
        &[
            "member",
            "add",
            "--project",
            PROJECT,
            "--principal",
            "user-new",
            "--descriptor",
            &host.descriptor,
        ],
    );
    assert_eq!(code, 0, "登记应成功：{stderr}");

    let (code, stdout, stderr) = run_as(
        CLI_USER,
        &[
            "member",
            "remove",
            "--project",
            PROJECT,
            "--principal",
            "user-new",
            "--descriptor",
            &host.descriptor,
        ],
    );
    assert_eq!(code, 0, "停用应成功：{stderr}");
    assert!(stdout.contains("已停用"), "输出要说清结论：{stdout}");
    assert_eq!(
        count(
            &path,
            "SELECT COUNT(*) FROM project_members WHERE active = 1"
        ),
        0,
        "停用必须让成员在下一轮判定里失效"
    );
}

/// 停用同样是管理权入口：管理权被收回之后，连「停用」也做不了。
///
/// 这条用例要单独存在——只测「有授权时能停用」会让「删成员只要有主体就行」
/// 这种实现一样全绿。
#[test]
fn member_remove_without_manage_scope_is_denied() {
    let path = db_path();
    seed_schema(&path);
    grant(&path, CLI_USER, Some(PROJECT));
    let host = start_host(&path);

    let (code, _, stderr) = run_as(
        CLI_USER,
        &[
            "member",
            "add",
            "--project",
            PROJECT,
            "--principal",
            "user-new",
            "--descriptor",
            &host.descriptor,
        ],
    );
    assert_eq!(code, 0, "登记应成功：{stderr}");

    // 收回管理权（夹具直写：这一步模拟的是「管理者被停用」，不是被测对象）。
    let conn = rusqlite::Connection::open(&path).expect("应能打开库");
    conn.execute(
        "UPDATE grants SET active = 0 WHERE principal_id = ?1 AND permission = 'ManageScope'",
        rusqlite::params![CLI_USER],
    )
    .expect("撤权夹具应写入");

    let (code, stdout, stderr) = run_as(
        CLI_USER,
        &[
            "member",
            "remove",
            "--project",
            PROJECT,
            "--principal",
            "user-new",
            "--descriptor",
            &host.descriptor,
        ],
    );
    assert_ne!(code, 0, "失去管理权后不得停用成员，实际 stdout：{stdout}");
    assert!(stderr.contains("BOD_SCOPE_DENIED"), "{stderr}");
    assert_eq!(
        count(
            &path,
            "SELECT COUNT(*) FROM project_members WHERE active = 1"
        ),
        1,
        "被拒不得改动成员状态"
    );
}

/// 发布操作人是公司范围：项目范围的授权不够。
///
/// 这一条正是 2.2 的边界：拿项目管理权去改发布名单，等于把「谁能对外发东西」
/// 降级成「谁能管这个项目」。
#[test]
fn operator_add_needs_company_scope_not_project_scope() {
    let path = db_path();
    seed_schema(&path);
    grant(&path, CLI_USER, Some(PROJECT));
    let host = start_host(&path);

    let (code, _, stderr) = run_as(
        CLI_USER,
        &[
            "operator",
            "add",
            "--principal",
            "user-new",
            "--descriptor",
            &host.descriptor,
        ],
    );
    assert_ne!(code, 0, "项目范围授权不足以登记发布操作人");
    assert!(stderr.contains("BOD_SCOPE_DENIED"), "{stderr}");
    assert_eq!(
        count(&path, "SELECT COUNT(*) FROM release_operators"),
        0,
        "被拒不得留下名单行"
    );
}

/// 公司范围授权：登记生效，停用后名单不再算数。
#[test]
fn operator_add_lands_with_company_scope_and_remove_closes_the_roster() {
    let path = db_path();
    seed_schema(&path);
    grant(&path, CLI_USER, None);
    let host = start_host(&path);

    let (code, stdout, stderr) = run_as(
        CLI_USER,
        &[
            "operator",
            "add",
            "--principal",
            "user-new",
            "--descriptor",
            &host.descriptor,
        ],
    );
    assert_eq!(code, 0, "公司范围管理者登记应成功：{stderr}");
    assert!(stdout.contains("已登记"), "{stdout}");
    assert_eq!(
        count(
            &path,
            "SELECT COUNT(*) FROM release_operators WHERE active = 1"
        ),
        1
    );

    let (code, stdout, stderr) = run_as(
        CLI_USER,
        &[
            "operator",
            "remove",
            "--principal",
            "user-new",
            "--descriptor",
            &host.descriptor,
        ],
    );
    assert_eq!(code, 0, "停用应成功：{stderr}");
    assert!(stdout.contains("已停用"), "{stdout}");
    assert_eq!(
        count(
            &path,
            "SELECT COUNT(*) FROM release_operators WHERE active = 1"
        ),
        0,
        "停用必须让名单在下一轮判定里失效"
    );
}

/// 没有宿主：统一的 `BOD_HOST_UNAVAILABLE`，且**库文件不会被创建**。
///
/// 只断言退出码挡不住「先建库再抱怨没有宿主」——那等于把「唯一写者」让给了命令行。
#[test]
fn member_without_a_host_refuses_and_creates_nothing() {
    let path = db_path();
    let descriptor = path.with_extension("missing.json");
    assert!(!path.exists(), "前置应为不存在的路径");

    let (code, stdout, stderr) = run_as(
        CLI_USER,
        &[
            "member",
            "add",
            "--project",
            PROJECT,
            "--principal",
            "user-new",
            "--descriptor",
            descriptor.to_str().expect("路径应为 UTF-8"),
        ],
    );
    assert_ne!(code, 0, "无宿主必须失败，实际 stdout：{stdout}");
    assert!(
        stderr.contains("BOD_HOST_UNAVAILABLE"),
        "缺宿主要用统一码：{stderr}"
    );
    assert!(stderr.contains("bod serve"), "提示要给出下一步：{stderr}");
    assert!(!path.exists(), "不得创建库");
}

/// `--db` 被明确拒绝：接受但不使用是最坏的选择。
#[test]
fn member_refuses_to_open_the_database_itself() {
    let path = db_path();
    let (code, _, stderr) = run_as(
        CLI_USER,
        &[
            "member",
            "add",
            "--db",
            path.to_str().expect("路径应为 UTF-8"),
            "--project",
            PROJECT,
            "--principal",
            "user-new",
        ],
    );
    assert_ne!(code, 0);
    assert!(
        stderr.contains("不再直接打开数据库"),
        "要说明为什么不行：{stderr}"
    );
    assert!(!path.exists(), "被拒绝的参数不得顺手建库");
}

// ---------------------------------------------------------------------------
// 冷启动授权（切片 1 / 5.3 前置）
// ---------------------------------------------------------------------------

/// 空库 + `--bootstrap-admin`：本机账户拿到公司范围 ManageScope，
/// 随后**同一条命令组**（`bod member add`）就能落地。
///
/// 这条用例是「第一个管理者怎么来」的完整答案：没有它，`bod member add` 在真机上
/// 永远等不到第一个管理者——夹具写 `grants` 只是让其它用例能测别的东西。
#[test]
fn bootstrap_admin_unblocks_the_first_member_registration() {
    let path = db_path();
    seed_schema(&path);
    assert_eq!(
        count(&path, "SELECT COUNT(*) FROM grants"),
        0,
        "前置：没有任何授权行"
    );
    let host = start_host_with(&path, &["--bootstrap-admin"]);

    assert_eq!(
        count(
            &path,
            "SELECT COUNT(*) FROM grants
             WHERE principal_id = 'cli-actor' AND company_id = 'company-default'
               AND project_id IS NULL AND permission = 'ManageScope' AND active = 1"
        ),
        1,
        "冷启动授权必须落在本机账户上、公司范围、生效"
    );
    assert_eq!(
        count(
            &path,
            "SELECT COUNT(*) FROM audit_events WHERE action = 'bootstrap-company-admin'"
        ),
        1,
        "授权必须可审计"
    );

    let (code, stdout, stderr) = run_as(
        CLI_USER,
        &[
            "member",
            "add",
            "--project",
            PROJECT,
            "--principal",
            "user-first",
            "--descriptor",
            &host.descriptor,
        ],
    );
    assert_eq!(
        code, 0,
        "冷启动出来的管理者必须能登记成员：{stdout}{stderr}"
    );
    assert_eq!(
        count(
            &path,
            "SELECT COUNT(*) FROM project_members WHERE active = 1"
        ),
        1
    );
}

/// 已有管理者：第二次引导必须失败，且**宿主不启动**。
///
/// 失败而不是「默默无效」：让人以为授权成功了，比让人看到失败更危险——
/// 前者会以管理者的身份去发命令，然后被 403 挡回来。
#[test]
fn a_second_bootstrap_is_refused_before_the_host_comes_up() {
    let path = db_path();
    seed_schema(&path);
    grant(&path, CLI_USER, None);

    let (code, stdout, stderr) = serve_to_exit(&path, &["--bootstrap-admin"]);
    assert_ne!(code, 0, "已有公司级管理者时引导必须失败：{stdout}");
    assert!(
        stderr.contains("BOD_BOOTSTRAP_ALREADY_INITIALIZED"),
        "拒绝要有稳定码：{stderr}"
    );
    assert!(
        stderr.contains("去掉 --bootstrap-admin"),
        "要给出下一步：{stderr}"
    );
    assert_eq!(
        count(&path, "SELECT COUNT(*) FROM grants"),
        1,
        "被拒不得新增授权行"
    );
    assert_eq!(
        count(
            &path,
            "SELECT COUNT(*) FROM audit_events WHERE action = 'bootstrap-company-admin'"
        ),
        0,
        "被拒不得留下授权审计"
    );
}

/// 只读副本不改授权：这个组合必须当场拒绝，而不是「看起来生效」。
#[test]
fn bootstrap_refuses_the_read_only_replica() {
    let path = db_path();
    seed_schema(&path);

    let (code, stdout, stderr) = serve_to_exit(&path, &["--bootstrap-admin", "--readonly"]);
    assert_ne!(code, 0, "只读 + 引导必须失败：{stdout}");
    assert!(
        stderr.contains("--readonly"),
        "要指出是哪个开关冲突：{stderr}"
    );
    assert_eq!(
        count(&path, "SELECT COUNT(*) FROM grants"),
        0,
        "被拒不得留下授权行"
    );
}

/// 主体不接受命令行参数：能指定主体就等于把「谁是管理者」交给启动者。
///
/// 断言的是「明确拒绝并说明理由」，不是「忽略这个值」——忽略会让人以为授权给了
/// 那个名字，实际却给了本机账户，两者都错得很难发现。
#[test]
fn bootstrap_refuses_to_take_a_principal_from_the_command_line() {
    let path = db_path();
    seed_schema(&path);

    let (code, stdout, stderr) = serve_to_exit(&path, &["--bootstrap-admin", "alice"]);
    assert_ne!(code, 0, "带主体参数必须失败：{stdout}");
    assert!(
        stderr.contains("不接受主体参数"),
        "要说清为什么不接受：{stderr}"
    );
    assert_eq!(count(&path, "SELECT COUNT(*) FROM grants"), 0);
}
