//! 主体凭据与短期令牌的端到端（ADR-0014）。
//!
//! 真实子进程 + 真实 TCP：签发/换令牌/撤销走 CLI 与宿主路由，身份是否生效看
//! `audit_events.actor_id`——不是看响应里说谁。

use bod_app::config::BodConfig;
use bod_app::host_client::HostClient;
use bod_app::store::SqliteStore;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::{Duration, Instant};

const COMPANY: &str = "company-default";
const HOST_ACTOR: &str = "host-admin";

static COUNTER: AtomicUsize = AtomicUsize::new(0);

fn db_path() -> PathBuf {
    let n = COUNTER.fetch_add(1, Ordering::Relaxed);
    std::env::temp_dir().join(format!("bod-subject-e2e-{}-{n}.sqlite", std::process::id()))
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
            .env("USERNAME", HOST_ACTOR)
            .env("USER", HOST_ACTOR)
            .env("LOGNAME", HOST_ACTOR)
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
        .env("USERNAME", HOST_ACTOR)
        .env("USER", HOST_ACTOR)
        .env("LOGNAME", HOST_ACTOR)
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

fn seed_issue(path: &Path, issue: &str) {
    exec(
        path,
        &format!(
            "INSERT INTO issues (uid, company_id, project_id, kind, title, owner_id, owner_kind)
             VALUES ('{issue}', '{COMPANY}', NULL, 'Coding', '标题', 'user-a', 'User');"
        ),
    );
}

fn issue(descriptor: &str, principal: &str) -> (String, String) {
    let (code, stdout, stderr) = run(&[
        "subject",
        "issue",
        "--descriptor",
        descriptor,
        "--principal",
        principal,
        "--json",
    ]);
    assert_eq!(code, 0, "签发应成功：{stdout}{stderr}");
    let value: serde_json::Value = serde_json::from_str(&stdout).expect("签发回执是 JSON");
    (
        value["credential"].as_str().expect("有明文").to_string(),
        value["credential_id"].as_str().expect("有 id").to_string(),
    )
}

fn mint(descriptor: &str, credential: &str) -> String {
    let (code, stdout, stderr) = run(&[
        "session",
        "mint",
        "--descriptor",
        descriptor,
        "--credential",
        credential,
        "--json",
    ]);
    assert_eq!(code, 0, "换令牌应成功：{stdout}{stderr}");
    let value: serde_json::Value = serde_json::from_str(&stdout).expect("换令牌回执是 JSON");
    value["token"].as_str().expect("有令牌").to_string()
}

fn tier_body(issue: &str) -> String {
    serde_json::json!({
        "issue_uid": issue,
        "observation_window": "win-1",
        "fired": ["deterministic-input", "evidence-valid", "required-checks-available"],
    })
    .to_string()
}

#[test]
fn two_subjects_keep_their_own_identity_and_revocation_is_immediate() {
    let path = db_path();
    {
        let mut store = SqliteStore::open(&path, &BodConfig::default()).expect("应可建库");
        drop(store.transaction().expect("开事务"));
        store = SqliteStore::open(&path, &BodConfig::default()).expect("重开");
        drop(store);
    }
    seed_issue(&path, "issue-a");
    seed_issue(&path, "issue-b");
    let host = Host::start(&path);
    let descriptor = host.descriptor();

    let (credential_a, id_a) = issue(descriptor, "user-a");
    let (credential_b, _id_b) = issue(descriptor, "user-b");
    let token_a = mint(descriptor, &credential_a);
    let token_b = mint(descriptor, &credential_b);

    let client =
        HostClient::attach(&host.descriptor, HostClient::DEFAULT_TIMEOUT).expect("应能连宿主");

    // 凭据存在后，纯会话密钥不再能写产品接口。
    let (status, body) = client
        .post_json("/api/v1/tier-decisions", &tier_body("issue-a"))
        .expect("请求应完成");
    assert_eq!(status, 401, "有凭据后会话密钥应 401：{body}");

    // 两个主体各自写入；审计归属必须是令牌里的主体，不是宿主账户。
    let (status, body) = client
        .post_json_as("/api/v1/tier-decisions", &token_a, &tier_body("issue-a"))
        .expect("请求应完成");
    assert_eq!(status, 200, "主体 A 应能写：{body}");
    let (status, body) = client
        .post_json_as("/api/v1/tier-decisions", &token_b, &tier_body("issue-b"))
        .expect("请求应完成");
    assert_eq!(status, 200, "主体 B 应能写：{body}");

    let actors: Vec<String> = {
        let conn = rusqlite::Connection::open(&path).expect("读库");
        let mut stmt = conn
            .prepare(
                "SELECT actor_id FROM audit_events
                 WHERE action = 'change-compute-tier' ORDER BY sequence ASC",
            )
            .expect("查询");
        let rows = stmt
            .query_map([], |row| row.get::<_, String>(0))
            .expect("取行");
        rows.collect::<Result<Vec<_>, _>>().expect("收集")
    };
    assert_eq!(actors, vec!["user-a", "user-b"], "审计归属按主体分列");

    // 撤销 A：旧令牌立即失效，B 不受影响。
    let (code, stdout, stderr) = run(&[
        "subject",
        "revoke",
        &id_a,
        "--descriptor",
        descriptor,
        "--reason",
        "测试撤销",
        "--json",
    ]);
    assert_eq!(code, 0, "撤销应成功：{stdout}{stderr}");
    let (status, _) = client
        .post_json_as("/api/v1/tier-decisions", &token_a, &tier_body("issue-a"))
        .expect("请求应完成");
    assert_eq!(status, 401, "已撤销凭据换出的令牌应失效");
    let (status, _) = client
        .post_json_as("/api/v1/tier-decisions", &token_b, &tier_body("issue-b"))
        .expect("请求应完成");
    assert_eq!(status, 200, "撤销 A 不影响 B");

    // 篡改令牌 → 401。
    let mut tampered = token_b.clone().into_bytes();
    let last = tampered.len() - 1;
    tampered[last] = if tampered[last] == b'0' { b'1' } else { b'0' };
    let tampered = String::from_utf8(tampered).expect("UTF-8");
    let (status, _) = client
        .post_json_as("/api/v1/tier-decisions", &tampered, &tier_body("issue-b"))
        .expect("请求应完成");
    assert_eq!(status, 401, "篡改令牌应被拒");

    // 列表只出 id/主体/状态，不出摘要与明文。
    let (code, stdout, stderr) = run(&["subject", "list", "--descriptor", descriptor, "--json"]);
    assert_eq!(code, 0, "列表应成功：{stdout}{stderr}");
    assert!(
        !stdout.contains("secret_digest"),
        "列表不得含摘要：{stdout}"
    );
    assert!(!stdout.contains("bodsub_"), "列表不得含明文：{stdout}");
    let value: serde_json::Value = serde_json::from_str(&stdout).expect("列表是 JSON");
    let rows = value["credentials"].as_array().expect("有列表");
    assert_eq!(rows.len(), 2);
    assert!(rows.iter().any(|row| row["status"] == "revoked"));
    assert!(rows.iter().any(|row| row["status"] == "active"));
}
