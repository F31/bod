//! 真实二进制：`bod channel register` + `bod tracking upload` 写出站文件。
use bod_app::config::BodConfig;
use bod_app::coverage_receipt::SwitchState;
use bod_app::delivery_tracking::{
    ObservationKind, ObservationRow, TargetRow, TrackingRow, TrackingState,
};
use bod_app::domain::DomainId;
use bod_app::domain::artifact::{VerificationRecord, VerificationState};
use bod_app::store::SqliteStore;
use std::cell::RefCell;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::atomic::{AtomicU64, Ordering};

const CLI_USER: &str = "cli-actor";

/// 测试里的写宿主：`tracking` 的写路径只有宿主。
///
/// `channel register` 仍是直连库（5.1 只覆盖 `bod tracking` 这一族），而宿主在跑就
/// 握着写锁——所以登记必须落在宿主起来之前。
struct Host {
    child: std::process::Child,
    descriptor: PathBuf,
    dir: PathBuf,
}

impl Host {
    fn start(db: &Path) -> Self {
        let dir = db.with_extension("host");
        std::fs::create_dir_all(&dir).unwrap();
        let descriptor = dir.join("host.endpoint.json");
        let mut child = Command::new(env!("CARGO_BIN_EXE_bod"))
            .args(["serve", "--listen", "127.0.0.1:0", "--descriptor"])
            .arg(&descriptor)
            .arg("--db")
            .arg(db)
            .env("USERNAME", CLI_USER)
            .env("USER", CLI_USER)
            .env("LOGNAME", CLI_USER)
            .stdin(std::process::Stdio::null())
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .spawn()
            .expect("应能启动 bod serve");
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(20);
        while std::time::Instant::now() < deadline {
            if descriptor.exists() {
                return Self {
                    child,
                    descriptor,
                    dir,
                };
            }
            std::thread::sleep(std::time::Duration::from_millis(20));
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

struct Fixture {
    root: PathBuf,
    db: PathBuf,
    dest: PathBuf,
    /// 宿主只在第一次需要时起，之后一直活着：`tracking` 写命令全走它。
    host: RefCell<Option<Host>>,
}

impl Fixture {
    fn new() -> Self {
        static NEXT: AtomicU64 = AtomicU64::new(0);
        let root = std::env::temp_dir().join(format!(
            "bod-upload-cli-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        std::fs::create_dir(&root).unwrap();
        let f = Self {
            db: root.join("host.sqlite"),
            dest: root.join("dest"),
            root,
            host: RefCell::new(None),
        };
        std::fs::create_dir(&f.dest).unwrap();
        seed(&f.db);
        f
    }

    fn run(&self, args: &[&str]) -> (i32, String, String) {
        let output = Command::new(env!("CARGO_BIN_EXE_bod"))
            .args(args)
            .env("USERNAME", CLI_USER)
            .env("USER", CLI_USER)
            .env("LOGNAME", CLI_USER)
            .output()
            .unwrap();
        (
            output.status.code().unwrap_or(-1),
            String::from_utf8_lossy(&output.stdout).to_string(),
            String::from_utf8_lossy(&output.stderr).to_string(),
        )
    }

    /// 起宿主（只起一次）并交回描述文件路径。
    ///
    /// 返回 `String` 而不是 `&str`：宿主在 `RefCell` 里活着，借出去的引用活不过这个调用。
    fn descriptor(&self) -> String {
        let mut slot = self.host.borrow_mut();
        if slot.is_none() {
            *slot = Some(Host::start(&self.db));
        }
        slot.as_ref().expect("刚起过宿主").descriptor().to_string()
    }

    /// 停宿主（写锁交回去），下一次 `descriptor()` 会重新起一个。
    fn stop_host(&self) {
        let taken = self.host.borrow_mut().take();
        drop(taken);
    }

    /// 登记渠道（直连库）→ 起宿主 → 装配草稿 → 提交发送意图，交回意图 ID。
    fn prepare_send(&self) -> String {
        let db = self.db.to_str().unwrap();
        let dest = self.dest.to_str().unwrap();
        let (code, stdout, stderr) = self.run(&[
            "channel",
            "register",
            "--db",
            db,
            "--company",
            "company-default",
            "--project",
            "project-1",
            "--channel-id",
            "channel-acme",
            "--path",
            dest,
            "--json",
        ]);
        assert_eq!(code, 0, "stderr: {stderr} stdout: {stdout}");

        // 渠道登记已落库；现在起宿主，把后面的写命令全交给它。
        let desc = self.descriptor();
        let (code, stdout, stderr) = self.run(&[
            "tracking",
            "draft",
            "--descriptor",
            desc.as_str(),
            "--id",
            "dt-1",
            "--key",
            "k-draft",
            "--purpose",
            "fixed-notice",
            "--target",
            "acme:prod:web",
            "--recipient",
            "ops@acme",
            "--text",
            "已修复",
            "--json",
        ]);
        assert_eq!(code, 0, "stderr: {stderr}");
        let draft: serde_json::Value = serde_json::from_str(&stdout).unwrap();
        let draft_id = draft["draft_id"].as_str().unwrap();
        let revision = draft["revision"].as_u64().unwrap().to_string();
        let evidence = draft["evidence_revision"].as_str().unwrap();
        let (code, stdout, stderr) = self.run(&[
            "tracking",
            "send",
            "--descriptor",
            desc.as_str(),
            "--id",
            "dt-1",
            "--draft",
            draft_id,
            "--key",
            "k-send",
            "--text-revision",
            &revision,
            "--evidence-revision",
            evidence,
            "--target-channel",
            "channel-acme",
            "--json",
        ]);
        assert_eq!(code, 0, "stderr: {stderr}");
        let sent: serde_json::Value = serde_json::from_str(&stdout).unwrap();
        sent["send_intent_id"].as_str().unwrap().to_string()
    }
}

impl Drop for Fixture {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.root);
    }
}

fn seed(path: &Path) {
    let mut store = SqliteStore::open(path, &BodConfig::default()).unwrap();
    {
        let uow = store.transaction().unwrap();
        uow.insert_delivery_tracking(&TrackingRow {
            tracking_id: "dt-1".to_string(),
            company_id: "company-default".to_string(),
            project_id: "project-1".to_string(),
            title: "客户 A 登录失败".to_string(),
            requirement: "登录偶发 500".to_string(),
            owner_id: "alice".to_string(),
            state: TrackingState::Open,
            issue_uid: None,
            run_uid: None,
            attempt_id: None,
            resource_version: 1,
            created_at_ms: 1,
            updated_at_ms: 1,
        })
        .unwrap();
        uow.insert_delivery_target(&TargetRow {
            target_id: "t-1".to_string(),
            company_id: "company-default".to_string(),
            tracking_id: "dt-1".to_string(),
            customer_id: "acme".to_string(),
            environment: "prod".to_string(),
            deployment_unit: "web".to_string(),
            acceptance: "冒烟通过".to_string(),
            switch_state: SwitchState::Synced,
            population_known: true,
            created_at_ms: 1,
            updated_at_ms: 1,
        })
        .unwrap();
        uow.append_delivery_observation(&ObservationRow {
            observation_id: "o-1".to_string(),
            company_id: "company-default".to_string(),
            tracking_id: "dt-1".to_string(),
            target_id: "t-1".to_string(),
            kind: ObservationKind::Deployment,
            source_kind: "connector",
            source_ref: "acme/web#318".to_string(),
            source_revision_id: None,
            artifact_revision: Some("rev-1".to_string()),
            digest: "sha256:abc".to_string(),
            revision: "deploy-2026-11-21".to_string(),
            note: "部署到客户生产环境".to_string(),
            actor_id: "ci".to_string(),
            authorized: false,
            observed_at: "2026-11-21T10:00:00Z".to_string(),
            observed_at_ms: 1_763_715_600_000,
            recorded_at_ms: 1_763_715_600_500,
        })
        .unwrap();
        uow.insert_verification_record(
            "vr-1",
            "company-default",
            &VerificationRecord {
                revision_id: DomainId::new("rev-1"),
                state: VerificationState::Verified,
                actor: DomainId::new("ci"),
                reason: String::new(),
                evidence_refs: Vec::new(),
                verification_rules: DomainId::new("rules-1"),
                environment: DomainId::new("prod"),
                observed_at_ms: 1_763_715_600_100,
            },
        )
        .unwrap();
        uow.commit().unwrap();
    }
    rusqlite::Connection::open(path)
        .unwrap()
        .execute_batch(&format!(
            "INSERT INTO project_members(company_id,project_id,principal_id,kind,revision,active,updated_at_ms) \
             VALUES('company-default','project-1','{CLI_USER}','user',1,1,1);
             INSERT INTO grants(principal_id,company_id,project_id,permission,revision,active) \
             VALUES('{CLI_USER}','company-default','project-1','ManageScope',1,1);
             INSERT INTO release_operators(company_id,principal_id,revision,active,updated_at_ms) \
             VALUES('company-default','{CLI_USER}',1,1,1);"
        ))
        .unwrap();
}

fn table_count(path: &Path, table: &str) -> i64 {
    rusqlite::Connection::open(path)
        .unwrap()
        .query_row(&format!("SELECT COUNT(*) FROM {table}"), [], |row| {
            row.get(0)
        })
        .unwrap()
}

#[test]
fn upload_writes_the_draft_and_records_a_receipt() {
    let fx = Fixture::new();
    let intent = fx.prepare_send();
    let desc = fx.descriptor();

    let (code, stdout, stderr) = fx.run(&[
        "tracking",
        "upload",
        "--descriptor",
        desc.as_str(),
        "--project",
        "project-1",
        "--connection",
        "channel-acme",
        "--intent",
        &intent,
        "--json",
    ]);
    assert_eq!(code, 0, "stderr: {stderr} stdout: {stdout}");
    let receipt: serde_json::Value = serde_json::from_str(&stdout).unwrap();
    assert_eq!(receipt["replayed"], false);
    assert_eq!(receipt["outbound_calls"], 1);
    assert_eq!(receipt["delivery_status"], "confirmed");
    let body =
        std::fs::read_to_string(fx.dest.join(receipt["dest_file"].as_str().unwrap())).unwrap();
    assert_eq!(body, "已修复");
    assert_eq!(table_count(&fx.db, "file_upload_receipts"), 1);
    assert_eq!(table_count(&fx.db, "outbox_deliveries"), 1);
}

#[test]
fn upload_refuses_claimed_digest() {
    let fx = Fixture::new();
    let desc = fx.descriptor();
    let (code, _, stderr) = fx.run(&[
        "tracking",
        "upload",
        "--descriptor",
        desc.as_str(),
        "--project",
        "project-1",
        "--connection",
        "channel-acme",
        "--intent",
        "send-x",
        "--digest",
        "abc",
    ]);
    assert_ne!(code, 0);
    assert!(stderr.contains("摘要"), "{stderr}");
}

/// 目的地只在 `channel register` 时绑定：`--path` 是语义上不该存在的参数。
///
/// 判据不是「退出码非 0」：真正的失败是「参数被悄悄忽略、文件写到别处」。
/// 所以这里同时断言目的地零文件、回执零行。
#[test]
fn upload_refuses_a_path_argument() {
    let fx = Fixture::new();
    let intent = fx.prepare_send();
    let desc = fx.descriptor();
    let (code, _, stderr) = fx.run(&[
        "tracking",
        "upload",
        "--descriptor",
        desc.as_str(),
        "--project",
        "project-1",
        "--connection",
        "channel-acme",
        "--path",
        fx.dest.to_str().unwrap(),
        "--intent",
        &intent,
    ]);
    assert_ne!(code, 0, "带 --path 必须拒绝，不能悄悄忽略");
    assert!(
        stderr.contains("不接受 --path"),
        "要说明为什么拒，而不是只说参数不认识：{stderr}"
    );
    assert!(
        stderr.contains("channel register"),
        "要指出目的地由哪一步决定：{stderr}"
    );
    // 「先撤销、按新目录重登记」必须是**两条能跑的命令**，不能只写「撤销登记」四个字：
    // 上一版这里指的是 `bod channel list --json`——那条命令根本不存在（`channel` 只有
    // register / revoke），照做的人只会拿到另一条「仅支持 channel register/revoke」。
    assert!(
        stderr.contains("channel revoke"),
        "换目录的下一步要给出可执行的撤销命令：{stderr}"
    );
    assert_eq!(table_count(&fx.db, "file_upload_receipts"), 0);
    assert!(
        std::fs::read_dir(&fx.dest).unwrap().next().is_none(),
        "被拒时目的地不得出现文件"
    );
}

#[test]
fn unauthorized_member_cannot_upload() {
    let fx = Fixture::new();
    rusqlite::Connection::open(&fx.db)
        .unwrap()
        .execute_batch("UPDATE release_operators SET active = 0")
        .unwrap();
    let db = fx.db.to_str().unwrap();
    let dest = fx.dest.to_str().unwrap();
    let (code, stdout, stderr) = fx.run(&[
        "channel",
        "register",
        "--db",
        db,
        "--company",
        "company-default",
        "--project",
        "project-1",
        "--channel-id",
        "channel-acme",
        "--path",
        dest,
        "--json",
    ]);
    assert_eq!(code, 0, "stderr: {stderr} stdout: {stdout}");
    let desc = fx.descriptor();
    let (code, _, stderr) = fx.run(&[
        "tracking",
        "upload",
        "--descriptor",
        desc.as_str(),
        "--project",
        "project-1",
        "--connection",
        "channel-acme",
        "--intent",
        "send-missing",
    ]);
    assert_ne!(code, 0);
    assert!(
        stderr.contains("FILE_UPLOAD_UNAUTHORIZED") || stderr.contains("发布操作人"),
        "{stderr}"
    );
}

#[test]
fn upload_recovers_after_host_reopen_when_file_already_written() {
    let fx = Fixture::new();
    let intent = fx.prepare_send();
    let path = fx.dest.join(format!("{intent}.txt"));
    std::fs::write(&path, "已修复").unwrap();
    let before = std::fs::read(&path).unwrap();
    assert_eq!(table_count(&fx.db, "file_upload_receipts"), 0);

    // 写出后、回执前宿主退出：这是「关开补记」要覆盖的那一段。
    fx.stop_host();
    let desc = fx.descriptor();

    let (code, stdout, stderr) = fx.run(&[
        "tracking",
        "upload",
        "--descriptor",
        desc.as_str(),
        "--project",
        "project-1",
        "--connection",
        "channel-acme",
        "--intent",
        &intent,
        "--json",
    ]);
    assert_eq!(code, 0, "stderr: {stderr} stdout: {stdout}");
    let receipt: serde_json::Value = serde_json::from_str(&stdout).unwrap();
    assert_eq!(receipt["replayed"], false);
    assert_eq!(receipt["outbound_calls"], 1);
    assert_eq!(receipt["delivery_status"], "confirmed");
    assert_eq!(std::fs::read(&path).unwrap(), before);
    assert_eq!(table_count(&fx.db, "file_upload_receipts"), 1);
}
