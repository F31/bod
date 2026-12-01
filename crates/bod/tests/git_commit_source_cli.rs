//! 真实二进制：`bod tracking import-git` 读本地 Git 提交，不接受调用方声称的对象 ID。
//!
//! 切片 1 之后这条命令不自己开库：它把「按这个引用去读」交给本机宿主，宿主读 Git、
//! 复核成员与连接，再写。所以夹具的顺序是**先登记仓库（那时还没有宿主，CLI 直连写），
//! 再起宿主，最后导入**——宿主握着写锁，反过来就会撞 `database is locked`。
use std::path::{Path, PathBuf};
use std::process::{Command, Output};
use std::sync::atomic::{AtomicU64, Ordering};

/// 已启动的宿主。`Drop` 负责杀掉，未起的用例不付这个代价。
struct Host {
    child: std::process::Child,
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

struct Fixture {
    root: PathBuf,
    db: PathBuf,
    repo: PathBuf,
    host: Option<Host>,
}

impl Fixture {
    fn new() -> Self {
        static NEXT: AtomicU64 = AtomicU64::new(0);
        let root = std::env::temp_dir().join(format!(
            "bod-import-git-cli-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        std::fs::create_dir(&root).unwrap();
        let f = Self {
            db: root.join("host.sqlite"),
            repo: root.join("repo"),
            root,
            host: None,
        };
        std::fs::create_dir(&f.repo).unwrap();
        assert!(
            Command::new("git")
                .args(["init", "-q"])
                .current_dir(&f.repo)
                .env_remove("GIT_DIR")
                .env_remove("GIT_WORK_TREE")
                .status()
                .unwrap()
                .success()
        );
        drop(
            bod_app::store::SqliteStore::open(&f.db, &bod_app::config::BodConfig::default())
                .unwrap(),
        );
        rusqlite::Connection::open(&f.db).unwrap().execute_batch(
            // 公司必须是 `company-default`：宿主没有 `--company`（ADR-0011），
            // 它按本机账户解析出的公司就是这个值。夹具若把成员种在别的公司下，
            // 导入会被判成「不是成员」——那不是用例要验的东西。
            "INSERT INTO project_members(company_id,project_id,principal_id,kind,revision,active,updated_at_ms) \
             VALUES('company-default','p','operator','user',1,1,0); \
             INSERT INTO grants(principal_id,company_id,project_id,permission,revision,active) \
             VALUES('operator','company-default','p','ManageScope',1,1);",
        ).unwrap();
        f
    }

    fn commit(&self, message: &str) {
        assert!(
            Command::new("git")
                .current_dir(&self.repo)
                .args([
                    "-c",
                    "user.name=fixture",
                    "-c",
                    "user.email=fixture@example.test",
                    "commit",
                    "--allow-empty",
                    "-qm",
                    message,
                ])
                .status()
                .unwrap()
                .success()
        );
    }

    fn register(&self) -> Output {
        Command::new(env!("CARGO_BIN_EXE_bod"))
            .args([
                "repository",
                "register",
                "--db",
                self.db.to_str().unwrap(),
                "--company",
                "company-default",
                "--project",
                "p",
                "--repository-id",
                "conn-a",
                "--path",
                self.repo.to_str().unwrap(),
                "--json",
            ])
            .env("USERNAME", "operator")
            .env("USER", "operator")
            .env("LOGNAME", "operator")
            .output()
            .unwrap()
    }

    /// 起宿主。**必须在 `register()` 之后**：登记仓库走的是 CLI 直连（`repository` 命令
    /// 不在本切片的宿主化范围内），宿主一启动就握着写锁，先起会让登记失败。
    fn start_host(&mut self) {
        assert!(self.host.is_none(), "宿主已经起过，不要重复启动");
        let dir = self.root.join("host");
        std::fs::create_dir_all(&dir).unwrap();
        let descriptor = dir.join("host.endpoint.json");
        let mut child = Command::new(env!("CARGO_BIN_EXE_bod"))
            .args(["serve", "--listen", "127.0.0.1:0", "--descriptor"])
            .arg(&descriptor)
            .arg("--db")
            .arg(&self.db)
            .env("USERNAME", "operator")
            .env("USER", "operator")
            .env("LOGNAME", "operator")
            .stdin(std::process::Stdio::null())
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .spawn()
            .expect("应能启动 bod serve");
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(20);
        while std::time::Instant::now() < deadline {
            if descriptor.exists() {
                self.host = Some(Host {
                    child,
                    descriptor,
                    dir,
                });
                return;
            }
            std::thread::sleep(std::time::Duration::from_millis(20));
        }
        let _ = child.kill();
        let _ = child.wait();
        let _ = std::fs::remove_dir_all(&dir);
        panic!("宿主未在 20 s 内写出描述文件");
    }

    fn descriptor(&self) -> &Path {
        &self
            .host
            .as_ref()
            .expect("先调用 start_host：import-git 经宿主写入")
            .descriptor
    }

    fn import_git(&self, extra: &[&str]) -> Output {
        Command::new(env!("CARGO_BIN_EXE_bod"))
            .args(["tracking", "import-git", "--descriptor"])
            .arg(self.descriptor())
            .args([
                "--project",
                "p",
                "--connection",
                "conn-a",
                "--path",
                self.repo.to_str().unwrap(),
                "--ref",
                "HEAD",
                "--key",
                "k-1",
                "--json",
            ])
            .args(extra)
            .env("USERNAME", "operator")
            .env("USER", "operator")
            .env("LOGNAME", "operator")
            .output()
            .unwrap()
    }

    fn count(&self, table: &str) -> i64 {
        rusqlite::Connection::open(&self.db)
            .unwrap()
            .query_row(&format!("SELECT COUNT(*) FROM {table}"), [], |row| {
                row.get(0)
            })
            .unwrap()
    }

    fn text(&self, sql: &str) -> String {
        rusqlite::Connection::open(&self.db)
            .unwrap()
            .query_row(sql, [], |row| row.get(0))
            .unwrap()
    }

    fn number(&self, sql: &str) -> i64 {
        rusqlite::Connection::open(&self.db)
            .unwrap()
            .query_row(sql, [], |row| row.get(0))
            .unwrap()
    }
}

impl Drop for Fixture {
    fn drop(&mut self) {
        // 先杀宿主再删目录：宿主握着 sqlite 句柄，Windows 上会让 remove_dir_all 失败。
        self.host.take();
        if self.root.starts_with(std::env::temp_dir()) {
            let _ = std::fs::remove_dir_all(&self.root);
        }
    }
}

fn stdout(out: &Output) -> String {
    String::from_utf8_lossy(&out.stdout).into()
}

fn stderr(out: &Output) -> String {
    String::from_utf8_lossy(&out.stderr).into()
}

#[test]
fn import_git_registers_a_real_commit_and_creates_no_outbound() {
    let mut fx = Fixture::new();
    fx.commit("initial");
    let registered = fx.register();
    assert!(registered.status.success(), "{}", stderr(&registered));
    fx.start_host();
    let out = fx.import_git(&[]);
    assert!(out.status.success(), "{}", stderr(&out));
    let body: serde_json::Value = serde_json::from_str(&stdout(&out)).unwrap();
    assert_eq!(body["object_format"], "sha1");
    assert_eq!(body["outbound"], 0);
    assert_eq!(body["created_source"], true);
    // 摊平后的提交事实必须落在顶层：套一层 `git` 会让既有消费者静默读空值。
    assert!(
        body.get("git").is_none(),
        "`--json` 不应把提交事实包在 git 段里：{body}"
    );
    assert_eq!(fx.count("outbox_deliveries"), 0);
    assert_eq!(fx.count("delivery_sources"), 1);
}

/// 同键重跑必须落回同一次导入，并如实说「这是重放」。
#[test]
fn import_git_replays_under_the_same_key() {
    let mut fx = Fixture::new();
    fx.commit("initial");
    assert!(fx.register().status.success());
    fx.start_host();
    assert!(fx.import_git(&[]).status.success());

    let again = fx.import_git(&[]);
    assert!(again.status.success(), "{}", stderr(&again));
    let body: serde_json::Value = serde_json::from_str(&stdout(&again)).unwrap();
    assert_eq!(body["replayed"], true);
    // `created_*` 在重放里返回的是**存档值**，不是「这次做了什么」：
    // 第一次那条命令确实新建了来源，回执要照原样回答「当时发生了什么」，
    // 只有 `replayed` 是此刻的事实。写成 `false` 会读成「来源不是这条命令建的」。
    assert_eq!(body["created_source"], true);
    assert_eq!(body["created_tracking"], true);
    assert_eq!(fx.count("delivery_sources"), 1, "重放不得再写一行来源");
}

#[test]
fn import_git_refuses_a_claimed_commit_flag() {
    let fx = Fixture::new();
    fx.commit("initial");
    let out = Command::new(env!("CARGO_BIN_EXE_bod"))
        .args([
            "tracking",
            "import-git",
            "--project",
            "p",
            "--connection",
            "conn-a",
            "--path",
            fx.repo.to_str().unwrap(),
            "--ref",
            "HEAD",
            "--key",
            "k-1",
            "--commit",
            "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa",
        ])
        .env("USERNAME", "operator")
        .output()
        .unwrap();
    assert!(!out.status.success());
    assert!(stderr(&out).contains("不接受 --commit"), "{}", stderr(&out));
    assert_eq!(fx.count("delivery_sources"), 0);
}

/// `--db` 不是「不支持」而是「不再由本命令决定」：措辞要说清替代动作。
#[test]
fn import_git_refuses_the_legacy_db_flag() {
    let fx = Fixture::new();
    fx.commit("initial");
    let out = Command::new(env!("CARGO_BIN_EXE_bod"))
        .args([
            "tracking",
            "import-git",
            "--db",
            fx.db.to_str().unwrap(),
            "--project",
            "p",
            "--connection",
            "conn-a",
            "--path",
            fx.repo.to_str().unwrap(),
            "--ref",
            "HEAD",
            "--key",
            "k-1",
        ])
        .env("USERNAME", "operator")
        .output()
        .unwrap();
    assert!(!out.status.success());
    let text = stderr(&out);
    assert!(text.contains("不再直接打开数据库"), "{text}");
    assert!(text.contains("bod serve"), "拒绝必须给出下一步：{text}");
    assert_eq!(fx.count("delivery_sources"), 0);
}

#[test]
fn import_git_refuses_when_the_operator_is_not_a_member() {
    let mut fx = Fixture::new();
    fx.commit("initial");
    assert!(fx.register().status.success());
    // 改库必须在起宿主之前：宿主握着写锁。这条用例验的正是「宿主按当前授权判定」，
    // 所以撤权的时刻早于宿主启动，结论不依赖读快照的早晚。
    rusqlite::Connection::open(&fx.db)
        .unwrap()
        .execute(
            "UPDATE project_members SET active = 0 WHERE principal_id = 'operator'",
            [],
        )
        .unwrap();
    fx.start_host();
    let out = fx.import_git(&[]);
    assert!(!out.status.success(), "{}", stdout(&out));
    assert!(
        stderr(&out).contains("GIT_SOURCE_UNAUTHORIZED"),
        "{}",
        stderr(&out)
    );
    assert_eq!(fx.count("delivery_sources"), 0);
    // 拒绝留痕：旧 CLI 在直连路径上写过 `denied`，写搬进宿主之后必须仍有人写。
    // 这条断言守的是「业务零行 + 审计一行」这一对，缺任何一半都说明留痕漏了。
    // 只数 `denied`：`repository register` 那次成功写入也留了一行 `allowed`，
    // 数总数会把成功路径混进拒绝断言里。
    assert_eq!(
        fx.number("SELECT COUNT(*) FROM audit_events WHERE decision = 'denied'"),
        1,
        "一次拒绝留一行审计"
    );
    assert_eq!(
        fx.text("SELECT action FROM audit_events WHERE decision = 'denied'"),
        "import-source"
    );
    assert_eq!(
        fx.text("SELECT basis FROM audit_events WHERE decision = 'denied'"),
        "import-source:GIT_SOURCE_UNAUTHORIZED",
        "码进 basis 的动作前缀之后，便于按原因聚合"
    );
    assert_eq!(
        fx.text("SELECT scope_project FROM audit_events WHERE decision = 'denied'"),
        "p",
        "导入点名了项目，审计范围不该留空"
    );
}
