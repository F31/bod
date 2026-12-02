//! 产品接口的真实装配（P8 7.6.2 / 切片 1 3.2 / ADR-0007 第 6 条）。
//!
//! 这里验的不是 handler 的判定——那部分已由 `delivery_api` 的单测穷举——
//! 而是**装配真的发生在服务启动路径上**：
//!
//! 1. `serve --db <既有库>` 之后，不带任何自报头的请求能读到视图（200），
//!    在此之前它恒为 401；
//! 2. 主体来自宿主，所以**请求头改不动归属**：加一个 `X-Bod-Actor` 仍然看不到别人的跟踪项；
//! 3. 写宿主同时装配写端口：已签署会话的 POST 不再因未装配而 401；
//! 4. 未装配（没有可挂载的库）时 GET/POST 对任何 id 仍是一律 401，不回退成匿名主体；
//! 5. 显式指向不存在的库时启动失败，且不创建空库。
//!
//! 用真实子进程 + 真实 TCP：装配缺陷（例如忘了 `with_writable_delivery`）
//! 在进程内测试里看不出来。

use std::io::{Read, Write};
use std::net::TcpStream;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::time::{Duration, Instant};

/// 本机主体：测试通过子进程环境给出，与真实部署读的是同一个来源。
const HOST_PRINCIPAL: &str = "e2e-host-user";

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
        "bod-delivery-e2e-{tag}-{}-{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|value| value.as_nanos())
            .unwrap_or(0)
    ));
    std::fs::create_dir_all(&dir).expect("建临时目录");
    dir
}

/// 用公开的写入原语造一份真实的库：没有直接写 SQL，走的是与命令层同一条路径。
fn seed_database(db: &Path) {
    use bod_app::config::BodConfig;
    use bod_app::coverage_receipt::SwitchState;
    use bod_app::delivery_tracking::{TargetRow, TrackingRow, TrackingState};
    use bod_app::store::SqliteStore;

    let mut store = SqliteStore::open(db, &BodConfig::default()).expect("建库应成功");
    let uow = store.transaction().expect("开事务");

    let tracking = |id: &str, owner: &str, title: &str| TrackingRow {
        tracking_id: id.to_string(),
        company_id: "company-default".to_string(),
        project_id: "project-1".to_string(),
        title: title.to_string(),
        requirement: "登录偶发 500".to_string(),
        owner_id: owner.to_string(),
        state: TrackingState::Open,
        issue_uid: None,
        run_uid: None,
        attempt_id: None,
        resource_version: 1,
        created_at_ms: 1,
        updated_at_ms: 1,
    };
    let target = |tracking_id: &str, id: &str, customer: &str| TargetRow {
        target_id: id.to_string(),
        company_id: "company-default".to_string(),
        tracking_id: tracking_id.to_string(),
        customer_id: customer.to_string(),
        environment: "prod".to_string(),
        deployment_unit: String::new(),
        acceptance: "冒烟通过".to_string(),
        switch_state: SwitchState::Synced,
        population_known: true,
        created_at_ms: 1,
        updated_at_ms: 1,
    };

    // 本机主体是负责人：立场成立，整条视图可见。
    uow.insert_delivery_tracking(&tracking("dt-host", HOST_PRINCIPAL, "本机可见的交付"))
        .expect("写跟踪项");
    uow.insert_delivery_target(&target("dt-host", "t-acme", "acme"))
        .expect("写目标");
    uow.insert_delivery_target(&target("dt-host", "t-beta", "beta"))
        .expect("写目标");

    // 另一条属于别人：主体没换、id 换了，结果必须换。
    uow.insert_delivery_tracking(&tracking("dt-other", "someone-else", "别人的交付"))
        .expect("写跟踪项");
    uow.insert_delivery_target(&target("dt-other", "t-other", "acme"))
        .expect("写目标");

    uow.commit().expect("提交");
}

fn start_host_with(tag: &str, configure: impl FnOnce(&mut Command)) -> Host {
    let dir = temp_dir(tag);
    let descriptor = dir.join("host.endpoint.json");
    let mut command = Command::new(env!("CARGO_BIN_EXE_bod"));
    command
        .args(["serve", "--listen", "127.0.0.1:0", "--descriptor"])
        .arg(&descriptor);
    configure(&mut command);
    // 主体来自进程环境（真实部署取的是 OS 账户）。请求头不参与——这正是要验证的点。
    let mut child = command
        .env("USERNAME", HOST_PRINCIPAL)
        .env("USER", HOST_PRINCIPAL)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .expect("应能启动 bod serve");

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
    panic!("宿主未在 20 s 内写出描述文件");
}

fn start_host(tag: &str, db: Option<&Path>) -> Host {
    start_host_with(tag, |command| {
        if let Some(db) = db {
            command.arg("--db").arg(db);
        }
    })
}

fn descriptor_json(host: &Host) -> serde_json::Value {
    serde_json::from_str(&std::fs::read_to_string(&host.descriptor).expect("读描述文件"))
        .expect("描述文件是 JSON")
}

fn address_of(host: &Host) -> String {
    descriptor_json(host)["address"]
        .as_str()
        .expect("描述含地址")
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

fn session_key(host: &Host, address: &str) -> String {
    let token = descriptor_json(host)["handshake_token"]
        .as_str()
        .expect("描述含握手令牌")
        .to_string();
    let body = serde_json::json!({ "handshake_token": token }).to_string();
    let response = raw_request(
        address,
        &format!(
            "POST /_bod/handshake HTTP/1.1\r\nHost: {address}\r\nContent-Type: application/json\r\n\
             Content-Length: {}\r\nConnection: close\r\n\r\n{body}",
            body.len()
        ),
    );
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

/// 一次 GET，可附加额外的请求头（用来证明自报头无效）。
fn get_tracking(address: &str, key: &str, tracking_id: &str, extra_headers: &str) -> (u16, String) {
    let response = raw_request(
        address,
        &format!(
            "GET /api/v1/delivery-tracking/{tracking_id} HTTP/1.1\r\nHost: {address}\r\n\
             Authorization: Bearer {key}\r\n{extra_headers}Connection: close\r\n\r\n"
        ),
    );
    let status: u16 = response
        .split_whitespace()
        .nth(1)
        .and_then(|code| code.parse().ok())
        .unwrap_or(0);
    let body = response.split("\r\n\r\n").nth(1).unwrap_or("").to_string();
    (status, body)
}

fn post_json(address: &str, key: &str, path: &str, body: &str) -> (u16, String) {
    let response = raw_request(
        address,
        &format!(
            "POST {path} HTTP/1.1\r\nHost: {address}\r\nAuthorization: Bearer {key}\r\n\
             Content-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
            body.len()
        ),
    );
    let status: u16 = response
        .split_whitespace()
        .nth(1)
        .and_then(|code| code.parse().ok())
        .unwrap_or(0);
    let json = response.split("\r\n\r\n").nth(1).unwrap_or("").to_string();
    (status, json)
}

fn seed_member(db: &Path, principal: &str) {
    let conn = rusqlite::Connection::open(db).expect("打开夹具库");
    conn.execute(
        "INSERT INTO project_members (
             company_id, project_id, principal_id, kind, revision, active, updated_at_ms)
         VALUES ('company-default', 'project-1', ?1, 'user', 1, 1, 1)",
        [principal],
    )
    .expect("登记成员夹具");
}

#[test]
fn mounted_host_serves_the_view_and_ignores_self_reported_subject() {
    let dir = temp_dir("mounted");
    let db = dir.join("bod.db");
    seed_database(&db);

    let host = start_host("mounted-host", Some(&db));
    let address = address_of(&host);
    let key = session_key(&host, &address);

    // 1) 不带任何自报头：200，且两个目标都在（本机主体是负责人，容器整体可见）。
    let (status, body) = get_tracking(&address, &key, "dt-host", "");
    assert_eq!(status, 200, "装配完成后应为 200，实际响应：{body}");
    assert!(body.contains("\"tracking_id\":\"dt-host\""), "{body}");
    assert!(body.contains("\"customer_id\":\"acme\""), "{body}");
    assert!(body.contains("\"customer_id\":\"beta\""), "{body}");

    // 2) 换一个 id：主体没变，可见性必须变——装配没有把「能看」变成「都能看」。
    let (other_status, other_body) = get_tracking(&address, &key, "dt-other", "");
    assert_eq!(other_status, 404, "别人的跟踪项必须 404：{other_body}");
    assert!(other_body.contains("BOD_NOT_FOUND"), "{other_body}");

    // 3) 自报主体无效：头部说自己是 someone-else，仍然看不到 dt-other。
    //    这一条是 ADR-0007 第 6 条的对外证明——如果哪天有人加了 `X-Bod-Actor` 支持，
    //    这里会立刻变成 200。
    let (spoof_status, spoof_body) =
        get_tracking(&address, &key, "dt-other", "X-Bod-Actor: someone-else\r\n");
    assert_eq!(spoof_status, 404, "请求头不得改变主体归属：{spoof_body}");
}

#[test]
fn project_resume_rechecks_membership_and_hides_unbound_unknown_actions() {
    let dir = temp_dir("project-resume");
    let db = dir.join("bod.db");
    seed_database(&db);
    let conn = rusqlite::Connection::open(&db).unwrap();
    conn.execute("INSERT INTO project_members (company_id, project_id, principal_id, kind, revision, active, updated_at_ms) VALUES ('company-default', 'project-1', ?1, 'user', 1, 1, 1)", [HOST_PRINCIPAL]).unwrap();
    conn.execute_batch("INSERT INTO outbox_deliveries (event_or_command_id, destination_id, company_id, queue_key, request_digest, status, attempts, next_due_at_ms, created_at_ms) VALUES ('secret-unbound', 'secret-destination', 'company-default', 'q', 'd', 'unknown', 1, 0, 1)").unwrap();
    let host = start_host("resume-host", Some(&db));
    let address = address_of(&host);
    let key = session_key(&host, &address);
    let get = |project: &str| {
        raw_request(
            &address,
            &format!(
                "GET /api/v1/projects/{project}/resume HTTP/1.1\r\nHost: {address}\r\nAuthorization: Bearer {key}\r\nX-Bod-Actor: somebody-else\r\nConnection: close\r\n\r\n"
            ),
        )
    };
    let response = get("project-1");
    assert!(response.starts_with("HTTP/1.1 200"), "{response}");
    assert!(
        !response.contains("secret-unbound") && !response.contains("secret-destination"),
        "{response}"
    );
    assert!(get("project-2").starts_with("HTTP/1.1 404"));
    conn.execute("UPDATE project_members SET active = 0 WHERE company_id = 'company-default' AND project_id = 'project-1' AND principal_id = ?1", [HOST_PRINCIPAL]).unwrap();
    let response = get("project-1");
    assert!(
        response.starts_with("HTTP/1.1 404"),
        "成员资格撤销必须立即生效：{response}"
    );
}

#[test]
fn unmounted_product_api_still_denies_every_request() {
    // 没有 --db，且把默认库指到一个空目录：没有任何可挂载的库。
    let empty_home = temp_dir("unmounted-home");
    let host = start_host_with("unmounted", |command| {
        command.env("BOD_HOME", &empty_home);
    });
    let address = address_of(&host);
    let key = session_key(&host, &address);

    let (status, body) = get_tracking(&address, &key, "dt-host", "");
    assert_eq!(status, 401, "未装配时必须 401，实际：{body}");
    assert!(body.contains("BOD_API_DENIED"), "{body}");

    let (other_get, other_get_body) = get_tracking(&address, &key, "dt-other", "");
    assert_eq!(
        (other_get, other_get_body.contains("BOD_API_DENIED")),
        (status, true),
        "未装配时换 id 不得改码：{other_get_body}"
    );

    let import = r#"{"project_id":"project-1","source":{"connection_id":"c","object_type":"pull-request","object_id":"x","observed_at":"2026-11-29T12:00:00Z"},"targets":[{"customer_id":"acme","environment":"prod"}],"acceptance":"","idempotency_key":"k-unmounted"}"#;
    let (post, post_body) = post_json(&address, &key, "/api/v1/delivery-tracking/imports", import);
    assert_eq!(post, 401, "未装配写端口时 POST 必须 401：{post_body}");
    assert!(post_body.contains("BOD_API_DENIED"), "{post_body}");

    let (post_other, post_other_body) = post_json(
        &address,
        &key,
        "/api/v1/delivery-tracking/any-id/links",
        r#"{"targets":[],"expected_version":1,"idempotency_key":"k-unmounted-2"}"#,
    );
    assert_eq!(
        (post_other, post_other_body.contains("BOD_API_DENIED")),
        (post, true),
        "未装配时换路径标识不得改码：{post_other_body}"
    );

    assert!(
        !empty_home.join("bod.db").exists(),
        "控制面不得替默认路径建库"
    );
    let _ = std::fs::remove_dir_all(&empty_home);
}

/// 写宿主装配了写端口：已签署会话的导入不再因未装配而 401，跟踪项落库可读。
#[test]
fn mounted_host_accepts_signed_import() {
    let dir = temp_dir("writable");
    let db = dir.join("bod.db");
    seed_database(&db);
    seed_member(&db, HOST_PRINCIPAL);

    let host = start_host("writable-host", Some(&db));
    let address = address_of(&host);
    let key = session_key(&host, &address);

    let body = serde_json::json!({
        "project_id": "project-1",
        "source": {
            "connection_id": "gh-1",
            "object_type": "pull-request",
            "object_id": "PR_e2e_318",
            "url": "acme/web#318",
            "observed_at": "2026-11-29T12:00:00Z"
        },
        "targets": [{"customer_id": "acme", "environment": "prod"}],
        "acceptance": "登录偶发 500",
        "idempotency_key": "k-e2e-import-1"
    })
    .to_string();
    let (status, response) = post_json(&address, &key, "/api/v1/delivery-tracking/imports", &body);
    assert_eq!(status, 200, "已装配写宿主的导入应为 200：{response}");
    assert!(!response.contains("BOD_API_DENIED"), "{response}");
    let value: serde_json::Value = serde_json::from_str(&response).expect("导入响应是 JSON");
    assert_eq!(value["created"], true, "{response}");
    let tracking_id = value["tracking_id"]
        .as_str()
        .expect("导入返回跟踪项")
        .to_string();
    assert!(!tracking_id.is_empty(), "{response}");

    let (get_status, get_body) = get_tracking(&address, &key, &tracking_id, "");
    assert_eq!(get_status, 200, "导入后应可读回：{get_body}");
    assert!(
        get_body.contains(&format!("\"tracking_id\":\"{tracking_id}\"")),
        "{get_body}"
    );
}

fn run_cli(user: &str, args: &[&str]) -> (i32, String, String) {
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

fn import_payload(key: &str, object_id: &str) -> String {
    serde_json::json!({
        "project_id": "project-1",
        "source": {
            "connection_id": "gh-1",
            "object_type": "pull-request",
            "object_id": object_id,
            "url": "acme/web#318",
            "observed_at": "2026-11-29T12:00:00Z"
        },
        "targets": [{"customer_id": "acme", "environment": "prod"}],
        "acceptance": "登录偶发 500",
        "idempotency_key": key
    })
    .to_string()
}

/// HTTP 幂等与 CLI 同源：同键重放首次跟踪项、同键异载荷 409、过期版本什么都不写。
///
/// CLI 在写宿主退出后直连同一库（5.x 才改成打宿主）。能重放说明两条入口共享回执，
/// 不是 HTTP 另写了一套去重。
#[test]
fn mounted_host_idempotency_matches_cli() {
    let dir = temp_dir("idemp");
    let db = dir.join("bod.db");
    seed_database(&db);
    seed_member(&db, HOST_PRINCIPAL);
    const KEY: &str = "k-e2e-idemp-1";
    const OBJECT: &str = "PR_e2e_idemp";

    // 宿主活到用例结束：CLI 的写命令不再直连库，重放必须落在同一个宿主的回执表上。
    let host = start_host("idemp-host", Some(&db));
    let tracking_id = {
        let address = address_of(&host);
        let key = session_key(&host, &address);
        let body = import_payload(KEY, OBJECT);

        let (status, first) = post_json(&address, &key, "/api/v1/delivery-tracking/imports", &body);
        assert_eq!(status, 200, "首次导入应为 200：{first}");
        let first_json: serde_json::Value = serde_json::from_str(&first).expect("导入响应是 JSON");
        assert_eq!(first_json["created"], true, "{first}");
        let tracking_id = first_json["tracking_id"]
            .as_str()
            .expect("导入返回跟踪项")
            .to_string();

        let (status, replay) =
            post_json(&address, &key, "/api/v1/delivery-tracking/imports", &body);
        assert_eq!(status, 200, "同键重放应为 200：{replay}");
        let replay_json: serde_json::Value =
            serde_json::from_str(&replay).expect("重放响应是 JSON");
        assert_eq!(
            replay_json["tracking_id"].as_str(),
            Some(tracking_id.as_str()),
            "{replay}"
        );
        assert_eq!(
            replay_json["created"], false,
            "重放不得声称本次新建：{replay}"
        );

        let other = import_payload(KEY, "PR_other");
        let (status, conflict) =
            post_json(&address, &key, "/api/v1/delivery-tracking/imports", &other);
        assert_eq!(status, 409, "同键异载荷应为 409：{conflict}");
        assert!(
            conflict.contains("IDEMPOTENCY_KEY_REUSED_WITH_OTHER_PAYLOAD"),
            "{conflict}"
        );

        let (get_status, view) = get_tracking(&address, &key, &tracking_id, "");
        assert_eq!(get_status, 200, "{view}");
        let view_json: serde_json::Value = serde_json::from_str(&view).expect("视图是 JSON");
        let version = view_json["version"].as_u64().expect("视图带版本");

        let link = serde_json::json!({
            "work_package_revision": "wp-17",
            "targets": [],
            "expected_version": version,
            "idempotency_key": "k-e2e-link-1"
        })
        .to_string();
        let (status, linked) = post_json(
            &address,
            &key,
            &format!("/api/v1/delivery-tracking/{tracking_id}/links"),
            &link,
        );
        assert_eq!(status, 200, "首次关联应为 200：{linked}");
        let linked_json: serde_json::Value =
            serde_json::from_str(&linked).expect("关联响应是 JSON");
        assert_eq!(linked_json["appended"], true, "{linked}");
        let after = linked_json["version"].as_u64().expect("关联返回新版本");
        assert!(after > version, "{linked}");

        let stale = serde_json::json!({
            "work_package_revision": "wp-99",
            "targets": [],
            "expected_version": version,
            "idempotency_key": "k-e2e-link-stale"
        })
        .to_string();
        let (status, denied) = post_json(
            &address,
            &key,
            &format!("/api/v1/delivery-tracking/{tracking_id}/links"),
            &stale,
        );
        assert_eq!(status, 409, "过期版本应为 409：{denied}");
        assert!(denied.contains("LINK_VERSION_CONFLICT"), "{denied}");

        let (get_status, after_view) = get_tracking(&address, &key, &tracking_id, "");
        assert_eq!(get_status, 200, "{after_view}");
        let after_json: serde_json::Value =
            serde_json::from_str(&after_view).expect("冲突后视图是 JSON");
        assert_eq!(
            after_json["version"].as_u64(),
            Some(after),
            "拒绝不得推进版本：{after_view}"
        );

        tracking_id
    };

    let descriptor = host.descriptor.to_string_lossy().to_string();
    let (code, stdout, stderr) = run_cli(
        HOST_PRINCIPAL,
        &[
            "tracking",
            "import",
            "--descriptor",
            &descriptor,
            "--key",
            KEY,
            "--project",
            "project-1",
            "--connection",
            "gh-1",
            "--object-type",
            "pull-request",
            "--provider-object-id",
            OBJECT,
            "--locator",
            "acme/web#318",
            "--target",
            "acme:prod",
            "--requirement",
            "登录偶发 500",
            "--json",
        ],
    );
    assert_eq!(code, 0, "CLI 同源重放应成功：stderr {stderr}");
    let cli: serde_json::Value = serde_json::from_str(&stdout).expect("CLI 输出是 JSON");
    assert_eq!(cli["replayed"], true, "CLI 必须命中 HTTP 回执：{stdout}");
    assert_eq!(
        cli["tracking_id"].as_str(),
        Some(tracking_id.as_str()),
        "{stdout}"
    );

    let conn = rusqlite::Connection::open(&db).expect("打开库");
    let tracking: i64 = conn
        .query_row("SELECT COUNT(*) FROM delivery_tracking", [], |row| {
            row.get(0)
        })
        .expect("计跟踪项");
    assert_eq!(tracking, 3, "种子 2 条 + 本次导入 1 条，重放不得再新建");
    let packages: Vec<String> = {
        let mut stmt = conn
            .prepare("SELECT work_package_revision FROM delivery_tracking_work_packages")
            .expect("查工作包");
        stmt.query_map([], |row| row.get(0))
            .expect("读工作包")
            .collect::<Result<Vec<_>, _>>()
            .expect("工作包行")
    };
    assert_eq!(packages, vec!["wp-17".to_string()], "被拒的 wp-99 不得留下");
    let stale_receipt: i64 = conn
        .query_row(
            "SELECT COUNT(*) FROM delivery_command_receipts WHERE idempotency_key = 'k-e2e-link-stale'",
            [],
            |row| row.get(0),
        )
        .expect("查被拒回执");
    assert_eq!(stale_receipt, 0, "过期版本不得留下回执");
}

#[test]
fn explicit_database_that_does_not_exist_fails_startup_without_creating_it() {
    let dir = temp_dir("missing");
    let db = dir.join("absent.db");
    let descriptor = dir.join("host.endpoint.json");
    let output = Command::new(env!("CARGO_BIN_EXE_bod"))
        .args(["serve", "--listen", "127.0.0.1:0", "--descriptor"])
        .arg(&descriptor)
        .arg("--db")
        .arg(&db)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::piped())
        .output()
        .expect("应能运行 bod serve");
    assert!(!output.status.success(), "指向不存在的库必须启动失败");
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(stderr.contains("--db 指向的数据库不存在"), "{stderr}");
    assert!(!db.exists(), "启动失败不得留下空库");
    assert!(!descriptor.exists(), "启动失败不得留下描述文件");
    let _ = std::fs::remove_dir_all(&dir);
}

/// 桌面侧与 CLI 同一份结论：同一条跟踪项，HTTP 响应体与 `bod tracking --json` 逐字相同。
///
/// 两个入口不是各写一套投影——CLI 读的是同一个库、走的是同一个 `evaluate_read`，
/// 所以这里比的是**整份 JSON**，不是几个字段。差一个字段、差一个缺口码都算不一致。
/// 边界如实记：CLI 的**读**命令仍直接打开库（`--db`），只有写命令经宿主；
/// 这条断言证明的是「同一份事实 → 同一份结论」，不是「读也走了 HTTP」。
#[test]
fn cli_and_http_agree_on_the_same_tracking_conclusion() {
    let dir = temp_dir("cli-http-parity");
    let db = dir.join("bod.db");
    seed_database(&db);
    seed_member(&db, HOST_PRINCIPAL);

    let host = start_host("cli-parity-host", Some(&db));
    let address = address_of(&host);
    let key = session_key(&host, &address);

    let (status, body) = get_tracking(&address, &key, "dt-host", "");
    assert_eq!(status, 200, "宿主应可读：{body}");
    let via_http: serde_json::Value = serde_json::from_str(&body).expect("HTTP 响应是 JSON");

    let db_arg = db.to_string_lossy().to_string();
    let (code, stdout, stderr) = run_cli(
        HOST_PRINCIPAL,
        &["tracking", "--db", &db_arg, "--id", "dt-host", "--json"],
    );
    assert_eq!(code, 0, "CLI 读应成功：{stderr}");
    let via_cli: serde_json::Value = serde_json::from_str(&stdout).expect("CLI 输出是 JSON");

    assert_eq!(via_cli, via_http, "两条入口的结论必须逐字相同");
    // 逐字相等也可能是「两边都是空壳」——所以再钉一次这不是空响应。
    assert_eq!(via_cli["tracking_id"], "dt-host");
    assert_eq!(
        via_cli["targets"].as_array().map(Vec::len),
        Some(2),
        "两个目标都要在：{via_cli}"
    );

    let _ = std::fs::remove_dir_all(&dir);
}
