//! 真实二进制：`bod tracking import-git` 读本地 Git 提交，不接受调用方声称的对象 ID。
use std::path::PathBuf;
use std::process::{Command, Output};
use std::sync::atomic::{AtomicU64, Ordering};

struct Fixture {
    root: PathBuf,
    db: PathBuf,
    repo: PathBuf,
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
            "INSERT INTO project_members(company_id,project_id,principal_id,kind,revision,active,updated_at_ms) \
             VALUES('c','p','operator','user',1,1,0); \
             INSERT INTO grants(principal_id,company_id,project_id,permission,revision,active) \
             VALUES('operator','c','p','ManageScope',1,1);",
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
                "c",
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

    fn import_git(&self, extra: &[&str]) -> Output {
        Command::new(env!("CARGO_BIN_EXE_bod"))
            .args([
                "tracking",
                "import-git",
                "--db",
                self.db.to_str().unwrap(),
                "--company",
                "c",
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
}

impl Drop for Fixture {
    fn drop(&mut self) {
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
    let fx = Fixture::new();
    fx.commit("initial");
    let registered = fx.register();
    assert!(registered.status.success(), "{}", stderr(&registered));
    let out = fx.import_git(&[]);
    assert!(out.status.success(), "{}", stderr(&out));
    let body: serde_json::Value = serde_json::from_str(&stdout(&out)).unwrap();
    assert_eq!(body["object_format"], "sha1");
    assert_eq!(body["outbound"], 0);
    assert_eq!(body["created_source"], true);
    assert_eq!(fx.count("outbox_deliveries"), 0);
    assert_eq!(fx.count("delivery_sources"), 1);
}

#[test]
fn import_git_refuses_a_claimed_commit_flag() {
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

#[test]
fn import_git_refuses_when_the_operator_is_not_a_member() {
    let fx = Fixture::new();
    fx.commit("initial");
    assert!(fx.register().status.success());
    rusqlite::Connection::open(&fx.db)
        .unwrap()
        .execute(
            "UPDATE project_members SET active = 0 WHERE principal_id = 'operator'",
            [],
        )
        .unwrap();
    let out = fx.import_git(&[]);
    assert!(!out.status.success(), "{}", stdout(&out));
    assert!(
        stderr(&out).contains("GIT_SOURCE_UNAUTHORIZED"),
        "{}",
        stderr(&out)
    );
    assert_eq!(fx.count("delivery_sources"), 0);
}
