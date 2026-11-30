//! 切片 1 任务 1.2 / 1.3 / 1.4：`bod serve --db` 是该库的唯一写宿主。
//! 任务 1.5（写事务中途杀进程 / WAL 恢复）在 `host_crash_recovery.rs`。
//!
//! 用真实子进程验证：
//! 1. 第一份 serve 取锁并写入 epoch=1；
//! 2. 第二份对同一库的 serve 失败，错误含稳定码 `BOD_HOST_ALREADY_RUNNING`；
//! 3. 第二进程没有写出描述文件、没有推进 epoch、没有改 instance_id；
//! 4. 第一份在被拒之后仍能握手；
//! 5. 杀掉写宿主后锁文件仍在，新 serve 取得写锁且 epoch 严格大于旧值；
//! 6. `--readonly` 与写宿主并存：不改 epoch，GET 可查询，POST 回 `BOD_HOST_READ_ONLY`。

use std::fs::File;
use std::io::{Read, Write};
use std::net::TcpStream;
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
        let _ = std::fs::remove_file(&self.descriptor);
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

fn temp_dir(tag: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!(
        "bod-host-singleton-{tag}-{}-{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|value| value.as_nanos())
            .unwrap_or(0)
    ));
    std::fs::create_dir_all(&dir).expect("建临时目录");
    dir
}

fn seed_database(db: &Path) {
    drop(
        bod_app::store::SqliteStore::open(db, &bod_app::config::BodConfig::default())
            .expect("建库应成功"),
    );
}

fn start_writer(tag: &str, db: &Path) -> Host {
    start_serve(tag, db, &[])
}

fn start_reader(tag: &str, db: &Path) -> Host {
    start_serve(tag, db, &["--readonly"])
}

fn start_serve(tag: &str, db: &Path, extra: &[&str]) -> Host {
    let dir = temp_dir(tag);
    let descriptor = dir.join("host.endpoint.json");
    let mut command = Command::new(env!("CARGO_BIN_EXE_bod"));
    command
        .args(["serve", "--listen", "127.0.0.1:0", "--descriptor"])
        .arg(&descriptor)
        .arg("--db")
        .arg(db)
        .args(extra)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null());
    let mut child = command.spawn().expect("应能启动 bod serve");
    let deadline = Instant::now() + Duration::from_secs(20);
    while Instant::now() < deadline {
        if descriptor.exists() {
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
    panic!("{tag} 宿主未在 20 s 内写出描述文件");
}

fn load_runtime(db: &Path) -> bod_app::store::host::HostRuntimeRow {
    bod_app::store::SqliteStore::open_existing_readonly(db, &bod_app::config::BodConfig::default())
        .expect("只读打开应成功")
        .load_host_runtime("company-default")
        .expect("读 host_runtime")
        .expect("写宿主应已登记 epoch")
}

fn descriptor_json(host: &Host) -> serde_json::Value {
    serde_json::from_str(&std::fs::read_to_string(&host.descriptor).expect("读描述文件"))
        .expect("描述文件是 JSON")
}

fn handshake_ok(host: &Host) {
    let address = descriptor_json(host)["address"]
        .as_str()
        .expect("描述含地址")
        .to_string();
    let token = descriptor_json(host)["handshake_token"]
        .as_str()
        .expect("描述含握手令牌")
        .to_string();
    let body = serde_json::json!({ "handshake_token": token }).to_string();
    let mut stream = TcpStream::connect(&address).expect("连接第一份宿主");
    stream
        .set_read_timeout(Some(Duration::from_secs(10)))
        .expect("设置读超时");
    let request = format!(
        "POST /_bod/handshake HTTP/1.1\r\nHost: {address}\r\nContent-Type: application/json\r\n\
         Content-Length: {}\r\nConnection: close\r\n\r\n{body}",
        body.len()
    );
    stream.write_all(request.as_bytes()).expect("写握手");
    let mut response = String::new();
    let _ = stream.read_to_string(&mut response);
    assert!(
        response.starts_with("HTTP/1.1 200"),
        "写宿主应可握手：{response}"
    );
}

// 这里的子进程在两条路径上都被回收：等到退出（try_wait 已回收）与超时（kill + wait）。
// clippy 的 zombie_processes 只认字面上的 wait 调用，看不到 try_wait 已经回收，因此显式豁免。
#[allow(clippy::zombie_processes)]
#[test]
fn second_serve_on_the_same_db_fails_with_stable_code_and_writes_nothing() {
    let dir = temp_dir("db");
    let db = dir.join("bod.db");
    seed_database(&db);
    assert!(
        bod_app::store::SqliteStore::open_existing_readonly(
            &db,
            &bod_app::config::BodConfig::default()
        )
        .unwrap()
        .load_host_runtime("company-default")
        .unwrap()
        .is_none(),
        "仅建库不得自行认领写宿主"
    );

    let host = start_writer("first", &db);
    let before = load_runtime(&db);
    assert_eq!(before.epoch, 1, "第一份 serve 写入 epoch=1");

    let second_dir = temp_dir("second");
    let second_descriptor = second_dir.join("host.endpoint.json");
    let stderr_path = second_dir.join("stderr.txt");
    let stdout_path = second_dir.join("stdout.txt");
    let stderr = File::create(&stderr_path).expect("建 stderr 文件");
    let stdout = File::create(&stdout_path).expect("建 stdout 文件");
    let mut second = Command::new(env!("CARGO_BIN_EXE_bod"))
        .args(["serve", "--listen", "127.0.0.1:0", "--descriptor"])
        .arg(&second_descriptor)
        .arg("--db")
        .arg(&db)
        .stdin(Stdio::null())
        .stdout(stdout)
        .stderr(stderr)
        .spawn()
        .expect("应能启动第二份 bod serve");

    let deadline = Instant::now() + Duration::from_secs(15);
    let mut status = None;
    while Instant::now() < deadline {
        if let Some(exit) = second.try_wait().expect("等第二份退出") {
            // try_wait 已经回收了这个子进程；再 wait 一次是让 clippy 的
            // zombie_processes 看到「所有路径都等过」，返回的是同一个状态。
            let _ = second.wait();
            status = Some(exit);
            break;
        }
        std::thread::sleep(Duration::from_millis(20));
    }
    if status.is_none() {
        let _ = second.kill();
        let _ = second.wait();
        panic!("第二份 serve 应立即失败，却一直在运行");
    }
    let status = status.unwrap();
    assert!(
        !status.success(),
        "第二份 serve 必须失败，实际退出 {status:?}"
    );

    let stderr = std::fs::read_to_string(&stderr_path).expect("读第二份 stderr");
    assert!(
        stderr.contains("BOD_HOST_ALREADY_RUNNING"),
        "稳定拒绝码必须出现：{stderr}"
    );
    let stdout = std::fs::read_to_string(&stdout_path).expect("读第二份 stdout");
    assert!(
        !stdout.contains("控制面已就绪") && !stdout.contains("\"ready\":true"),
        "第二份不得宣称就绪：{stdout}"
    );
    assert!(!second_descriptor.exists(), "第二份失败不得留下描述文件");

    let after = load_runtime(&db);
    assert_eq!(after, before, "第二进程零写入：epoch 与实例标识必须不变");
    handshake_ok(&host);
    let _ = std::fs::remove_dir_all(&dir);
    let _ = std::fs::remove_dir_all(&second_dir);
}

#[test]
fn killed_writer_is_taken_over_with_strictly_greater_epoch() {
    let dir = temp_dir("db-stale");
    let db = dir.join("bod.db");
    seed_database(&db);

    let mut host = start_writer("first-stale", &db);
    let before = load_runtime(&db);
    assert_eq!(before.epoch, 1, "第一份 serve 写入 epoch=1");
    let lock_path = bod_app::host_lease::lock_path_for(&db).expect("锁路径");
    assert!(lock_path.is_file(), "写宿主持锁期间锁文件必须存在");

    let _ = host.child.kill();
    let _ = host.child.wait();
    assert!(
        lock_path.is_file(),
        "进程被杀后锁文件仍在，接管靠 OS 锁释放而不是删文件"
    );
    wait_until_lock_released(&lock_path);

    {
        let successor = start_writer("successor", &db);
        let after = load_runtime(&db);
        assert!(
            after.epoch > before.epoch,
            "僵死接管必须推进 epoch：旧 {} 新 {}",
            before.epoch,
            after.epoch
        );
        assert_ne!(
            after.instance_id, before.instance_id,
            "新写宿主必须换实例标识"
        );
        handshake_ok(&successor);
    }
    let _ = std::fs::remove_dir_all(&dir);
}

fn wait_until_lock_released(lock_path: &Path) {
    let deadline = Instant::now() + Duration::from_secs(5);
    while Instant::now() < deadline {
        if std::fs::OpenOptions::new()
            .read(true)
            .write(true)
            .open(lock_path)
            .is_ok()
        {
            return;
        }
        std::thread::sleep(Duration::from_millis(20));
    }
    panic!("被杀的写宿主在 5 s 内没有释放锁文件");
}

fn session_key(host: &Host) -> String {
    let address = descriptor_json(host)["address"]
        .as_str()
        .expect("描述含地址")
        .to_string();
    let token = descriptor_json(host)["handshake_token"]
        .as_str()
        .expect("描述含握手令牌")
        .to_string();
    let body = serde_json::json!({ "handshake_token": token }).to_string();
    let mut stream = TcpStream::connect(&address).expect("连接宿主");
    stream
        .set_read_timeout(Some(Duration::from_secs(10)))
        .expect("设置读超时");
    let request = format!(
        "POST /_bod/handshake HTTP/1.1\r\nHost: {address}\r\nContent-Type: application/json\r\n\
         Content-Length: {}\r\nConnection: close\r\n\r\n{body}",
        body.len()
    );
    stream.write_all(request.as_bytes()).expect("写握手");
    let mut response = String::new();
    let _ = stream.read_to_string(&mut response);
    assert!(
        response.starts_with("HTTP/1.1 200"),
        "握手应成功：{response}"
    );
    let json: serde_json::Value =
        serde_json::from_str(response.split("\r\n\r\n").nth(1).unwrap_or(""))
            .expect("握手响应是 JSON");
    json["session_key"]
        .as_str()
        .expect("握手返回会话密钥")
        .to_string()
}

fn raw_request(address: &str, request: &str) -> String {
    let mut stream = TcpStream::connect(address).expect("连接宿主");
    stream
        .set_read_timeout(Some(Duration::from_secs(10)))
        .expect("设置读超时");
    stream.write_all(request.as_bytes()).expect("写请求");
    let mut response = String::new();
    let _ = stream.read_to_string(&mut response);
    response
}

// 同上：第二份写宿主被拒后由 try_wait/kill+wait 回收，不加字面 wait 也不留僵尸。
#[allow(clippy::zombie_processes)]
#[test]
fn readonly_serve_coexists_with_writer_and_refuses_posts() {
    let dir = temp_dir("db-readonly");
    let db = dir.join("bod.db");
    seed_database(&db);

    let writer = start_writer("writer", &db);
    let before = load_runtime(&db);
    assert_eq!(before.epoch, 1, "写宿主写入 epoch=1");
    let lock_path = bod_app::host_lease::lock_path_for(&db).expect("锁路径");
    assert!(lock_path.is_file(), "写宿主持锁期间锁文件必须存在");

    let reader = start_reader("reader", &db);
    let after = load_runtime(&db);
    assert_eq!(after, before, "只读副本不得改 epoch 或 instance_id");
    handshake_ok(&writer);
    handshake_ok(&reader);

    let reader_address = descriptor_json(&reader)["address"]
        .as_str()
        .expect("只读描述含地址")
        .to_string();
    let key = session_key(&reader);
    let get = raw_request(
        &reader_address,
        &format!(
            "GET /api/v1/delivery-tracking/missing HTTP/1.1\r\nHost: {reader_address}\r\n\
             Authorization: Bearer {key}\r\nConnection: close\r\n\r\n"
        ),
    );
    assert!(
        get.starts_with("HTTP/1.1 404"),
        "只读副本应能查询（缺对象 404），实际：{get}"
    );
    assert!(get.contains("BOD_NOT_FOUND"), "查询失败码必须稳定：{get}");

    let post = raw_request(
        &reader_address,
        &format!(
            "POST /api/v1/delivery-tracking/imports HTTP/1.1\r\nHost: {reader_address}\r\n\
             Authorization: Bearer {key}\r\nContent-Type: application/json\r\n\
             Content-Length: 2\r\nConnection: close\r\n\r\n{{}}"
        ),
    );
    assert!(
        post.starts_with("HTTP/1.1 403"),
        "只读副本的产品 POST 必须被拒：{post}"
    );
    assert!(
        post.contains("BOD_HOST_READ_ONLY"),
        "拒绝码必须稳定：{post}"
    );
    assert!(
        !post.contains("BOD_NOT_IMPLEMENTED"),
        "不得落到写宿主的 501：{post}"
    );

    let second_dir = temp_dir("second-writer");
    let second_descriptor = second_dir.join("host.endpoint.json");
    let stderr_path = second_dir.join("stderr.txt");
    let stderr = File::create(&stderr_path).expect("建 stderr 文件");
    let mut second = Command::new(env!("CARGO_BIN_EXE_bod"))
        .args(["serve", "--listen", "127.0.0.1:0", "--descriptor"])
        .arg(&second_descriptor)
        .arg("--db")
        .arg(&db)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(stderr)
        .spawn()
        .expect("应能启动第二份写 serve");
    let deadline = Instant::now() + Duration::from_secs(15);
    let mut status = None;
    while Instant::now() < deadline {
        if let Some(exit) = second.try_wait().expect("等第二份退出") {
            // try_wait 已经回收了这个子进程；再 wait 一次是让 clippy 的
            // zombie_processes 看到「所有路径都等过」，返回的是同一个状态。
            let _ = second.wait();
            status = Some(exit);
            break;
        }
        std::thread::sleep(Duration::from_millis(20));
    }
    if status.is_none() {
        let _ = second.kill();
        let _ = second.wait();
        panic!("只读并存时第二份写 serve 应立即失败");
    }
    let stderr = std::fs::read_to_string(&stderr_path).expect("读第二份 stderr");
    assert!(
        stderr.contains("BOD_HOST_ALREADY_RUNNING"),
        "写者仍唯一：{stderr}"
    );
    assert!(!second_descriptor.exists(), "第二份写者不得留下描述文件");
    let still = load_runtime(&db);
    assert_eq!(still, before, "第二份写者零写入");
    let _ = std::fs::remove_dir_all(&dir);
    let _ = std::fs::remove_dir_all(&second_dir);
}
