//! 矩阵第 1 行证据：桌面连接控制器（壳实际使用的 `connect_or_spawn`）与 CLI 宿主
//! 同时在场时，只有一个写宿主；第二个写宿主被稳定拒绝。
//!
//! 边界如实写明：本用例覆盖**连接控制器 + CLI 宿主**，不是 GUI 窗口进程本身。
//! 真窗口双开（壳 + 壳）仍需在能构建 `apps/desktop/shell` 的机器上另跑。

use bod_app::config::BodConfig;
use bod_app::store::SqliteStore;
use bod_desktop::connection::{
    CloseAction, ConnectError, ConnectRequest, ConnectionLog, HostDescriptor, HostProbe,
    HostSpawner, StdHostControl, StdHostProbe, connect_or_spawn,
};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::time::{Duration, Instant};

struct Host {
    child: Child,
    descriptor: PathBuf,
    dir: PathBuf,
}

impl Drop for Host {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

fn temp_dir(tag: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!(
        "bod-desktop-attach-{tag}-{}-{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|value| value.as_nanos())
            .unwrap_or(0)
    ));
    std::fs::create_dir_all(&dir).expect("建临时目录");
    dir
}

fn bod_bin() -> PathBuf {
    if let Some(path) = std::env::var_os("BOD_BIN") {
        return PathBuf::from(path);
    }
    let exe = if cfg!(windows) { "bod.exe" } else { "bod" };
    let candidate = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../../target/debug")
        .join(exe);
    if candidate.is_file() {
        return candidate;
    }
    panic!("找不到 bod 宿主二进制：设 BOD_BIN，或先在主工作区 `cargo build -p bod`");
}

fn start_cli_host(db: &Path) -> Host {
    let dir = temp_dir("host");
    let descriptor = dir.join("host.endpoint.json");
    let mut child = Command::new(bod_bin())
        .args(["serve", "--listen", "127.0.0.1:0", "--descriptor"])
        .arg(&descriptor)
        .arg("--db")
        .arg(db)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .expect("应能启动 bod serve");
    let deadline = Instant::now() + Duration::from_secs(20);
    while Instant::now() < deadline {
        if descriptor.is_file() {
            return Host {
                child,
                descriptor,
                dir,
            };
        }
        std::thread::sleep(Duration::from_millis(20));
    }
    let _ = child.kill();
    let _ = child.wait();
    panic!("CLI 宿主未在 20 s 内写出描述文件");
}

fn epoch(db: &Path) -> i64 {
    SqliteStore::open_existing_readonly(db, &BodConfig::default())
        .expect("只读打开应成功")
        .load_host_runtime("company-default")
        .expect("读 host_runtime")
        .expect("写宿主应已登记 epoch")
        .epoch
}

/// 本用例要求「不 spawn」：只要 `connect_or_spawn` 走到启动分支就失败。
struct RefuseToSpawn;

impl HostSpawner for RefuseToSpawn {
    fn spawn_and_wait(&mut self) -> Result<(HostDescriptor, String), ConnectError> {
        Err(ConnectError::SpawnFailed(
            "已存在 CLI 宿主时桌面控制器不得再 spawn 第二个".into(),
        ))
    }
}

#[test]
#[allow(clippy::zombie_processes)]
fn desktop_controller_attaches_to_the_single_cli_writer() {
    let dir = temp_dir("db");
    let db = dir.join("bod.db");
    drop(SqliteStore::open(&db, &BodConfig::default()).expect("建库应成功"));

    let host = start_cli_host(&db);
    let before = epoch(&db);
    assert_eq!(before, 1, "第一份 CLI 宿主写入 epoch=1");

    let probe = StdHostProbe {
        timeout: Duration::from_millis(500),
    };
    let cli = probe.probe(&host.descriptor).expect("CLI 宿主应可握手");
    let mut spawner = RefuseToSpawn;
    let mut log = ConnectionLog::default();
    let request = ConnectRequest {
        descriptor_path: &host.descriptor,
        close_action: CloseAction::Detach,
        startup_timeout: Duration::from_secs(5),
    };

    // 第一个桌面客户端（壳使用的同一条控制器）接上已有 CLI 宿主，不另起写者。
    let first =
        connect_or_spawn(&request, &probe, &mut spawner, &mut log).expect("应接上已有 CLI 宿主");
    assert!(!first.spawned_by_desktop, "外部宿主不得被记为本次启动");
    assert_eq!(
        first.descriptor.instance_id, cli.0.instance_id,
        "桌面客户端必须接同一个宿主实例"
    );
    assert!(!first.session_key.is_empty(), "握手应下发会话密钥");

    // 第二个桌面客户端（等价于第二个壳）同样接上同一个实例。
    let mut second_log = ConnectionLog::default();
    let second = connect_or_spawn(&request, &probe, &mut spawner, &mut second_log)
        .expect("第二个桌面客户端也应接上同一宿主");
    assert!(!second.spawned_by_desktop);
    assert_eq!(
        second.descriptor.instance_id, first.descriptor.instance_id,
        "两个桌面客户端不能各起一个写宿主"
    );
    assert_eq!(epoch(&db), before, "连接不推进 epoch，也不产生第二个写者");

    // 真正的第二个写宿主（CLI）必须被稳定拒绝，且零写入。
    let second_dir = temp_dir("second");
    let second_descriptor = second_dir.join("host.endpoint.json");
    let stderr_path = second_dir.join("stderr.txt");
    let stderr = std::fs::File::create(&stderr_path).expect("建 stderr 文件");
    let mut rival = Command::new(bod_bin())
        .args(["serve", "--listen", "127.0.0.1:0", "--descriptor"])
        .arg(&second_descriptor)
        .arg("--db")
        .arg(&db)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(stderr)
        .spawn()
        .expect("应能启动第二份 bod serve");
    let deadline = Instant::now() + Duration::from_secs(15);
    let mut exited = false;
    while Instant::now() < deadline {
        if let Some(status) = rival.try_wait().expect("等第二份退出") {
            let _ = rival.wait();
            assert!(!status.success(), "第二份写宿主必须失败，实际 {status:?}");
            exited = true;
            break;
        }
        std::thread::sleep(Duration::from_millis(20));
    }
    if !exited {
        let _ = rival.kill();
        let _ = rival.wait();
        panic!("第二份 serve 应立即失败，却一直在运行");
    }
    let stderr = std::fs::read_to_string(&stderr_path).expect("读第二份 stderr");
    assert!(
        stderr.contains("BOD_HOST_ALREADY_RUNNING"),
        "稳定拒绝码必须出现：{stderr}"
    );
    assert!(!second_descriptor.exists(), "第二份失败不得留下描述文件");
    assert_eq!(epoch(&db), before, "第二份零写入：epoch 不得变化");

    // detach 不停止外部宿主。
    let mut control = StdHostControl {
        timeout: Duration::from_secs(5),
    };
    let mut close_log = ConnectionLog::default();
    let stopped = bod_desktop::connection::close_connection(
        &first,
        CloseAction::Detach,
        &mut control,
        &mut close_log,
    )
    .expect("detach 不应报错");
    assert!(!stopped, "detach 不得停止外部宿主");
    assert!(
        probe.probe(&host.descriptor).is_some(),
        "detach 后 CLI 宿主仍应可握手"
    );

    let _ = std::fs::remove_dir_all(&second_dir);
    let _ = std::fs::remove_dir_all(&dir);
}
