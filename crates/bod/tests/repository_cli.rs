//! P3 CLI 实际二进制、Git 目录和 SQLite 验收；账户环境只作为本机归属夹具。
use std::path::PathBuf;
use std::process::{Command, Output};
use std::sync::atomic::{AtomicU64, Ordering};
struct Fixture {
    root: PathBuf,
    db: PathBuf,
    repo: PathBuf,
    descriptor: PathBuf,
    host: std::process::Child,
}

impl Fixture {
    fn new() -> Self {
        static NEXT: AtomicU64 = AtomicU64::new(0);
        let root = std::env::temp_dir().join(format!(
            "bod-repository-cli-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        std::fs::create_dir(&root).unwrap();
        let db = root.join("host.sqlite");
        let repo = root.join("repo");
        let descriptor = root.join("host.endpoint.json");
        std::fs::create_dir(&repo).unwrap();
        assert!(
            Command::new("git")
                .arg("init")
                .arg("-q")
                .arg("-b")
                .arg("main")
                .current_dir(&repo)
                .env_remove("GIT_DIR")
                .env_remove("GIT_WORK_TREE")
                .status()
                .unwrap()
                .success()
        );
        let store =
            bod_app::store::SqliteStore::open(&db, &bod_app::config::BodConfig::default()).unwrap();
        drop(store);
        let conn = rusqlite::Connection::open(&db).unwrap();
        conn.execute_batch("INSERT INTO project_members(company_id,project_id,principal_id,kind,revision,active,updated_at_ms) VALUES('company-default','p','operator','user',1,1,0),('company-default','other','operator','user',1,1,0); INSERT INTO grants(principal_id,company_id,project_id,permission,revision,active) VALUES('operator','company-default','p','ManageScope',1,1);").unwrap();
        drop(conn);
        let mut host = Command::new(env!("CARGO_BIN_EXE_bod"))
            .args(["serve", "--listen", "127.0.0.1:0", "--descriptor"])
            .arg(&descriptor)
            .arg("--db")
            .arg(&db)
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
                return Self {
                    root,
                    db,
                    repo,
                    descriptor,
                    host,
                };
            }
            std::thread::sleep(std::time::Duration::from_millis(20));
        }
        let _ = host.kill();
        let _ = host.wait();
        panic!("宿主未在 20 s 内写出描述文件");
    }
    fn run(&self, operation: &str, extra: &[&str]) -> Output {
        self.run_project(operation, "p", extra)
    }
    fn run_project(&self, operation: &str, project: &str, extra: &[&str]) -> Output {
        Command::new(env!("CARGO_BIN_EXE_bod"))
            .args([
                "repository",
                operation,
                "--descriptor",
                self.descriptor.to_str().unwrap(),
                "--project",
                project,
                "--repository-id",
                "repo",
                "--correlation",
                "cli-test",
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
            .query_row(&format!("SELECT COUNT(*) FROM {table}"), [], |r| r.get(0))
            .unwrap()
    }
    fn allow_dispatch(&self) {
        rusqlite::Connection::open(&self.db).unwrap().execute_batch("INSERT INTO grants(principal_id,company_id,project_id,permission,revision,active) VALUES('operator','company-default','p','Dispatch',1,1);").unwrap();
    }
    fn allow_accept(&self) {
        rusqlite::Connection::open(&self.db).unwrap().execute_batch("INSERT INTO grants(principal_id,company_id,project_id,permission,revision,active) VALUES('operator','company-default','p','Accept',1,1);").unwrap();
    }
    fn head(&self) -> String {
        self.commit_empty("fixture")
    }
    fn commit_empty(&self, message: &str) -> String {
        self.git(&[
            "-c",
            "user.name=fixture",
            "-c",
            "user.email=fixture@example.test",
            "commit",
            "--allow-empty",
            "-qm",
            message,
        ]);
        self.rev_parse()
    }
    fn enqueue(&self, request: &str, head: &str, claims: &str) -> Output {
        self.run(
            "enqueue",
            &[
                "--path",
                self.repo.to_str().unwrap(),
                "--request",
                request,
                "--target-ref",
                "refs/heads/main",
                "--candidate",
                head,
                "--base-target",
                head,
                "--claims",
                claims,
            ],
        )
    }
    fn claim(&self, request: &str, head: &str) -> Output {
        self.run(
            "claim",
            &[
                "--path",
                self.repo.to_str().unwrap(),
                "--request",
                request,
                "--version",
                "1",
                "--target-head",
                head,
            ],
        )
    }
    fn inspect(&self, request: &str, version: &str, merge: &str) -> Output {
        self.run(
            "inspect",
            &[
                "--path",
                self.repo.to_str().unwrap(),
                "--request",
                request,
                "--version",
                version,
                "--merge",
                merge,
            ],
        )
    }
    fn tree_check(&self, request: &str, version: &str, merge: &str) -> Output {
        self.run(
            "tree-check",
            &[
                "--path",
                self.repo.to_str().unwrap(),
                "--request",
                request,
                "--version",
                version,
                "--merge",
                merge,
            ],
        )
    }
    fn update_ref(&self, request: &str, version: &str, merge: &str) -> Output {
        self.run(
            "update-ref",
            &[
                "--path",
                self.repo.to_str().unwrap(),
                "--request",
                request,
                "--version",
                version,
                "--merge",
                merge,
            ],
        )
    }
    fn retire_unbound(&self, request: &str, version: &str, reason: &str) -> Output {
        self.run(
            "retire-unbound",
            &[
                "--request",
                request,
                "--version",
                version,
                "--reason",
                reason,
            ],
        )
    }
    fn record_plan(&self, file: &str) -> Output {
        self.run("record-plan", &["--file", file])
    }
    fn enqueue_plan(
        &self,
        request: &str,
        head: &str,
        plan: &str,
        package: &str,
        revision: &str,
    ) -> Output {
        self.run(
            "enqueue-plan",
            &[
                "--path",
                self.repo.to_str().unwrap(),
                "--request",
                request,
                "--target-ref",
                "refs/heads/main",
                "--base-target",
                head,
                "--plan",
                plan,
                "--package",
                package,
                "--candidate-revision",
                revision,
            ],
        )
    }
    fn seed_candidate(&self, revision: &str, package: &str, commit: &str) {
        self.seed_candidate_as(revision, package, commit, "operator");
    }
    fn seed_candidate_as(&self, revision: &str, package: &str, commit: &str, produced_by: &str) {
        let digest = "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";
        let artifact = format!("art-{revision}");
        let locator = format!("git:whatever#{commit}");
        let conn = rusqlite::Connection::open(&self.db).unwrap();
        conn.execute(
            "INSERT INTO artifacts(uid,company_id,project_id,kind,title,owner_id,created_at_ms) VALUES(?1,'company-default','p','source_code','t',?2,0)",
            rusqlite::params![artifact, produced_by],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO artifact_revisions(revision_id,company_id,artifact_id,storage_kind,storage_ref,digest,size_bytes,mime,produced_by,created_at_ms) VALUES(?1,'company-default',?2,'external',?3,?4,1,'x',?5,0)",
            rusqlite::params![revision, artifact, locator, digest, produced_by],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO delivery_candidate_bindings(revision_id,company_id,project_id,artifact_id,work_package_revision,input_baseline,verification_rules,target_environment) VALUES(?1,'company-default','p',?2,?3,'input','rules','env')",
            rusqlite::params![revision, artifact, package],
        )
        .unwrap();
    }
    fn record_verification(
        &self,
        request: &str,
        version: &str,
        merge: &str,
        checks: &str,
    ) -> Output {
        self.run(
            "record-verification",
            &[
                "--path",
                self.repo.to_str().unwrap(),
                "--request",
                request,
                "--version",
                version,
                "--merge",
                merge,
                "--checks",
                checks,
            ],
        )
    }
    fn record_acceptance(&self, request: &str, version: &str, merge: &str) -> Output {
        self.run(
            "record-acceptance",
            &[
                "--path",
                self.repo.to_str().unwrap(),
                "--request",
                request,
                "--version",
                version,
                "--merge",
                merge,
            ],
        )
    }
    fn redeem(&self, request: &str, version: &str, merge: &str) -> Output {
        self.run(
            "redeem",
            &[
                "--path",
                self.repo.to_str().unwrap(),
                "--request",
                request,
                "--version",
                version,
                "--merge",
                merge,
            ],
        )
    }
    fn accept(&self, request: &str, version: &str, merge: &str) -> Output {
        self.run(
            "accept",
            &[
                "--path",
                self.repo.to_str().unwrap(),
                "--request",
                request,
                "--version",
                version,
                "--merge",
                merge,
            ],
        )
    }
    fn consume(&self, request: &str, version: &str, merge: &str) -> Output {
        self.run(
            "consume",
            &[
                "--path",
                self.repo.to_str().unwrap(),
                "--request",
                request,
                "--version",
                version,
                "--merge",
                merge,
            ],
        )
    }
    fn rebuild(&self, request: &str, version: &str, new_request: &str) -> Output {
        self.run(
            "rebuild",
            &[
                "--path",
                self.repo.to_str().unwrap(),
                "--request",
                request,
                "--version",
                version,
                "--new-request",
                new_request,
            ],
        )
    }
    fn host_check(&self, request: &str, version: &str, merge: &str, checks: &str) -> Output {
        self.run(
            "host-check",
            &[
                "--path",
                self.repo.to_str().unwrap(),
                "--request",
                request,
                "--version",
                version,
                "--merge",
                merge,
                "--checks",
                checks,
            ],
        )
    }
    fn git(&self, args: &[&str]) -> Output {
        let out = Command::new("git")
            .current_dir(&self.repo)
            .env_remove("GIT_DIR")
            .env_remove("GIT_WORK_TREE")
            .args(args)
            .output()
            .unwrap();
        assert!(
            out.status.success(),
            "{}",
            String::from_utf8_lossy(&out.stderr)
        );
        out
    }
    fn rev_parse(&self) -> String {
        String::from_utf8(self.git(&["rev-parse", "HEAD"]).stdout)
            .unwrap()
            .trim()
            .into()
    }
    fn two_parent_merge(&self) -> (String, String, String) {
        let _ = self.commit_empty("ancestor");
        let main = String::from_utf8(self.git(&["rev-parse", "--abbrev-ref", "HEAD"]).stdout)
            .unwrap()
            .trim()
            .to_string();
        self.git(&["checkout", "-q", "-b", "feature"]);
        let candidate = self.commit_empty("candidate");
        self.git(&["checkout", "-q", &main]);
        let target = self.commit_empty("target");
        self.git(&[
            "-c",
            "user.name=fixture",
            "-c",
            "user.email=fixture@example.test",
            "merge",
            "-q",
            "--no-ff",
            "-m",
            "merge",
            "feature",
        ]);
        let merged = self.rev_parse();
        let parents = String::from_utf8(
            self.git(&["rev-list", "--parents", "-n", "1", &merged])
                .stdout,
        )
        .unwrap();
        let expected = format!("{merged} {target} {candidate}");
        assert_eq!(parents.trim(), expected);
        (target, candidate, merged)
    }
    fn two_parent_content_merge(&self) -> (String, String, String) {
        let _ = self.commit_empty("ancestor");
        let main = String::from_utf8(self.git(&["rev-parse", "--abbrev-ref", "HEAD"]).stdout)
            .unwrap()
            .trim()
            .to_string();
        self.git(&["checkout", "-q", "-b", "feature"]);
        std::fs::write(self.repo.join("candidate.txt"), "candidate\n").unwrap();
        self.git(&["add", "candidate.txt"]);
        let candidate = self.commit_empty("candidate");
        self.git(&["checkout", "-q", &main]);
        std::fs::write(self.repo.join("target.txt"), "target\n").unwrap();
        self.git(&["add", "target.txt"]);
        let target = self.commit_empty("target");
        self.git(&[
            "-c",
            "user.name=fixture",
            "-c",
            "user.email=fixture@example.test",
            "merge",
            "-q",
            "--no-ff",
            "-m",
            "merge",
            "feature",
        ]);
        let merged = self.rev_parse();
        (target, candidate, merged)
    }
    fn two_parent_content_merge_kept_target(&self) -> (String, String, String) {
        let _ = self.commit_empty("ancestor");
        let main = String::from_utf8(self.git(&["rev-parse", "--abbrev-ref", "HEAD"]).stdout)
            .unwrap()
            .trim()
            .to_string();
        self.git(&["checkout", "-q", "-b", "feature"]);
        std::fs::write(self.repo.join("candidate.txt"), "candidate\n").unwrap();
        self.git(&["add", "candidate.txt"]);
        let candidate = self.commit_empty("candidate");
        self.git(&["checkout", "-q", &main]);
        std::fs::write(self.repo.join("target.txt"), "target\n").unwrap();
        self.git(&["add", "target.txt"]);
        let target = self.commit_empty("target");
        self.git(&["checkout", "-q", "-b", "merge-work"]);
        self.git(&[
            "-c",
            "user.name=fixture",
            "-c",
            "user.email=fixture@example.test",
            "merge",
            "-q",
            "--no-ff",
            "-m",
            "merge",
            "feature",
        ]);
        let merged = self.rev_parse();
        self.git(&["checkout", "-q", &main]);
        assert_eq!(self.rev_parse(), target);
        (target, candidate, merged)
    }
    fn two_attempts_kept_target(&self) -> (String, String, String, String) {
        let _ = self.commit_empty("ancestor");
        let base = self.rev_parse();
        self.git(&["checkout", "-q", "-b", "attempt-a"]);
        std::fs::write(self.repo.join("a.txt"), "a\n").unwrap();
        self.git(&["add", "a.txt"]);
        let candidate_a = self.commit_empty("attempt-a");
        self.git(&["checkout", "-q", "main"]);
        self.git(&["checkout", "-q", "-b", "attempt-b"]);
        std::fs::write(self.repo.join("b.txt"), "b\n").unwrap();
        self.git(&["add", "b.txt"]);
        let candidate_b = self.commit_empty("attempt-b");
        self.git(&["checkout", "-q", "main"]);
        self.git(&["checkout", "-q", "-b", "merge-a"]);
        self.git(&[
            "-c",
            "user.name=fixture",
            "-c",
            "user.email=fixture@example.test",
            "merge",
            "-q",
            "--no-ff",
            "-m",
            "merge-a",
            "attempt-a",
        ]);
        let merged_a = self.rev_parse();
        self.git(&["checkout", "-q", "main"]);
        assert_eq!(self.rev_parse(), base);
        (base, candidate_a, merged_a, candidate_b)
    }
    fn forged_target_tree(&self, target: &str, candidate: &str) -> String {
        let tree = String::from_utf8(
            self.git(&["rev-parse", &format!("{target}^{{tree}}")])
                .stdout,
        )
        .unwrap()
        .trim()
        .to_string();
        String::from_utf8(
            self.git(&[
                "-c",
                "user.name=fixture",
                "-c",
                "user.email=fixture@example.test",
                "commit-tree",
                &tree,
                "-p",
                target,
                "-p",
                candidate,
                "-m",
                "forged",
            ])
            .stdout,
        )
        .unwrap()
        .trim()
        .to_string()
    }
    fn enqueue_combo(&self, request: &str, candidate: &str, base: &str, claims: &str) -> Output {
        self.run(
            "enqueue",
            &[
                "--path",
                self.repo.to_str().unwrap(),
                "--request",
                request,
                "--target-ref",
                "refs/heads/main",
                "--candidate",
                candidate,
                "--base-target",
                base,
                "--claims",
                claims,
            ],
        )
    }
}
impl Drop for Fixture {
    fn drop(&mut self) {
        let _ = self.host.kill();
        let _ = self.host.wait();
        if self.root.starts_with(std::env::temp_dir()) {
            let _ = std::fs::remove_dir_all(&self.root);
        }
    }
}
fn status(out: Output) -> String {
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    let v: serde_json::Value = serde_json::from_slice(&out.stdout).unwrap();
    assert_eq!(v["git_updated"], false);
    v["status"].as_str().unwrap().into()
}

#[test]
fn register_replay_revoke_and_reopen_use_real_cli_without_touching_git() {
    let f = Fixture::new();
    let path = f.repo.to_str().unwrap();
    assert_eq!(status(f.run("register", &["--path", path])), "registered");
    assert_eq!(status(f.run("register", &["--path", path])), "replay");
    assert_eq!(f.count("repository_registrations"), 1);
    std::fs::rename(&f.repo, f.root.join("moved-repo")).unwrap();
    assert_eq!(status(f.run("revoke", &[])), "revoked");
    assert_eq!(status(f.run("revoke", &[])), "replay");
    let denied = f.run(
        "register",
        &["--path", f.root.join("moved-repo").to_str().unwrap()],
    );
    assert!(!denied.status.success());
    assert!(String::from_utf8_lossy(&denied.stderr).contains("BOD_REPOSITORY_IDENTITY_CONFLICT"));
    assert_eq!(f.count("repository_revocations"), 1);
    assert_eq!(f.count("merge_queue_items"), 0);
    assert_eq!(f.count("audit_events"), 5);
}

#[test]
fn current_grant_revocation_denies_mutation_and_records_rejection() {
    let f = Fixture::new();
    let path = f.repo.to_str().unwrap();
    assert_eq!(status(f.run("register", &["--path", path])), "registered");
    rusqlite::Connection::open(&f.db)
        .unwrap()
        .execute_batch("UPDATE grants SET active=0;")
        .unwrap();
    for op in ["register", "revoke"] {
        let extra = if op == "register" {
            vec!["--path", path]
        } else {
            vec![]
        };
        let out = f.run(op, &extra);
        assert!(!out.status.success());
        assert!(String::from_utf8_lossy(&out.stderr).contains("BOD_REPOSITORY_DENIED"));
    }
    assert_eq!(f.count("repository_revocations"), 0);
    assert_eq!(f.count("audit_events"), 3);
}

#[test]
fn membership_in_another_project_does_not_inherit_the_grant() {
    let f = Fixture::new();
    let out = f.run_project("register", "other", &["--path", f.repo.to_str().unwrap()]);
    assert!(!out.status.success());
    assert!(String::from_utf8_lossy(&out.stderr).contains("BOD_REPOSITORY_DENIED"));
    assert_eq!(f.count("repository_registrations"), 0);
    assert_eq!(f.count("audit_events"), 1);
}

#[test]
fn malformed_or_spoofed_arguments_do_not_write_or_create_a_database() {
    let f = Fixture::new();
    let path = f.repo.to_str().unwrap();
    for extra in [
        vec!["--path", path, "--as", "someone"],
        vec!["--path", path, "--project", "other"],
        vec![],
        vec!["--path", path, "--json"],
    ] {
        assert!(!f.run("register", &extra).status.success());
    }
    assert_eq!(f.count("repository_registrations"), 0);
    assert_eq!(f.count("audit_events"), 0);
    let absent = f.root.join("absent.sqlite");
    let out = f.run(
        "register",
        &["--path", path, "--db", absent.to_str().unwrap()],
    );
    assert!(!out.status.success());
    assert!(
        String::from_utf8_lossy(&out.stderr).contains("不再直接打开数据库"),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    assert!(!absent.exists());
}

#[test]
fn repository_write_without_host_is_refused_and_creates_no_database() {
    let f = Fixture::new();
    let missing_descriptor = f.root.join("missing-host.json");
    let absent_db = f.root.join("absent.sqlite");
    let out = Command::new(env!("CARGO_BIN_EXE_bod"))
        .args([
            "repository",
            "register",
            "--descriptor",
            missing_descriptor.to_str().unwrap(),
            "--project",
            "p",
            "--repository-id",
            "repo",
            "--path",
            f.repo.to_str().unwrap(),
        ])
        .env("USERNAME", "operator")
        .env("USER", "operator")
        .env("LOGNAME", "operator")
        .output()
        .unwrap();
    assert!(!out.status.success());
    assert!(
        String::from_utf8_lossy(&out.stderr).contains("BOD_HOST_UNAVAILABLE"),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    assert!(!absent_db.exists());
}

#[test]
fn repository_commands_refuse_unknown_operation_and_missing_fields() {
    let f = Fixture::new();
    let unknown = f.run("bogus", &[]);
    assert!(!unknown.status.success());
    assert!(
        String::from_utf8_lossy(&unknown.stderr).contains("BOD_REPOSITORY_UNKNOWN_OPERATION"),
        "{}",
        String::from_utf8_lossy(&unknown.stderr)
    );

    let missing = f.run("claim", &[]);
    assert!(!missing.status.success());
    assert!(
        String::from_utf8_lossy(&missing.stderr).contains("BOD_REPOSITORY_INVALID_INPUT"),
        "{}",
        String::from_utf8_lossy(&missing.stderr)
    );
    assert_eq!(f.count("merge_queue_items"), 0);
    assert_eq!(f.count("audit_events"), 0);
}

#[test]
fn queue_cli_replays_claims_once_and_never_reports_verified_or_accepted() {
    let f = Fixture::new();
    let head = f.head();
    let claims = f.root.join("claims.json");
    std::fs::write(&claims, "[]").unwrap();
    let claims = claims.to_str().unwrap();
    assert_eq!(
        status(f.run("register", &["--path", f.repo.to_str().unwrap()])),
        "registered"
    );
    let denied = f.enqueue("r", &head, claims);
    assert!(!denied.status.success());
    assert!(String::from_utf8_lossy(&denied.stderr).contains("BOD_MERGE_BLOCKED:Denied"));
    f.allow_dispatch();
    assert_eq!(status(f.enqueue("r", &head, claims)), "queued");
    assert_eq!(status(f.enqueue("r", &head, claims)), "replay");
    let other = f.head();
    let conflict = f.enqueue("r", &other, claims);
    assert!(!conflict.status.success());
    assert!(String::from_utf8_lossy(&conflict.stderr).contains("BOD_MERGE_IDEMPOTENCY_CONFLICT"));
    let out = f.claim("r", &head);
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    let v: serde_json::Value = serde_json::from_slice(&out.stdout).unwrap();
    assert_eq!(v["status"], "claimed");
    assert_eq!(v["state"], "verifying");
    assert_eq!(v["version"], 2);
    for flag in ["git_updated", "verified", "accepted"] {
        assert_eq!(v[flag], false);
    }
    assert!(!f.claim("r", &head).status.success());
    assert_eq!(f.count("merge_queue_items"), 1);
    let out = Command::new("git")
        .current_dir(&f.repo)
        .args(["rev-parse", "HEAD"])
        .output()
        .unwrap();
    assert_eq!(String::from_utf8(out.stdout).unwrap().trim(), other);
    assert_eq!(f.count("verification_records"), 0);
    assert_eq!(f.count("acceptances"), 0);
}

#[test]
fn queue_cli_rechecks_revocation_and_refuses_legacy_rows() {
    let f = Fixture::new();
    let head = f.head();
    f.allow_dispatch();
    let claims = f.root.join("claims.json");
    std::fs::write(&claims, "[]").unwrap();
    status(f.run("register", &["--path", f.repo.to_str().unwrap()]));
    status(f.enqueue("r", &head, claims.to_str().unwrap()));
    let conn = rusqlite::Connection::open(&f.db).unwrap();
    conn.execute_batch("UPDATE grants SET active=0 WHERE permission='Dispatch';")
        .unwrap();
    assert!(!f.claim("r", &head).status.success());
    conn.execute_batch("UPDATE grants SET active=1;").unwrap();
    status(f.run("revoke", &[]));
    let denied = f.claim("r", &head);
    assert!(!denied.status.success());
    assert!(String::from_utf8_lossy(&denied.stderr).contains("RepositoryRevoked"));
    conn.execute("INSERT INTO merge_queue_items(company_id,repository_id,target_ref,request_id,candidate_head,base_target,state,version) VALUES('company-default','repo','refs/heads/main','legacy',?1,?1,'queued',1)",[&head]).unwrap();
    let denied = f.claim("legacy", &head);
    assert!(!denied.status.success());
    assert!(String::from_utf8_lossy(&denied.stderr).contains("LegacyUnbound"));
    let state: (String, i64) = conn
        .query_row(
            "SELECT state,version FROM merge_queue_items WHERE request_id='r'",
            [],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .unwrap();
    assert_eq!(state, ("queued".into(), 1));
    assert_eq!(f.count("merge_queue_target_observations"), 0);
}

#[test]
fn shared_claim_conflicts_and_malformed_declarations_leave_no_partial_queue() {
    let f = Fixture::new();
    let head = f.head();
    f.allow_dispatch();
    status(f.run("register", &["--path", f.repo.to_str().unwrap()]));
    let claims = f.root.join("claims.json");
    std::fs::write(
        &claims,
        r#"[{"kind":"api-schema","value":"api/v1","attempt":"attempt"}]"#,
    )
    .unwrap();
    status(f.enqueue("first", &head, claims.to_str().unwrap()));
    let conflict = f.enqueue("second", &head, claims.to_str().unwrap());
    assert!(!conflict.status.success());
    assert!(String::from_utf8_lossy(&conflict.stderr).contains("BOD_MERGE_SHARED_CONFLICT"));
    std::fs::write(
        &claims,
        r#"[{"kind":"api-schema","value":"api/v1","attempt":"attempt","extra":true}]"#,
    )
    .unwrap();
    assert!(
        !f.enqueue("malformed", &head, claims.to_str().unwrap())
            .status
            .success()
    );
    assert_eq!(f.count("merge_queue_items"), 1);
    assert_eq!(f.count("merge_repository_bindings"), 1);
}

#[test]
fn queue_cli_rejects_missing_and_non_commit_objects() {
    let f = Fixture::new();
    let head = f.head();
    f.allow_dispatch();
    status(f.run("register", &["--path", f.repo.to_str().unwrap()]));
    let claims = f.root.join("claims.json");
    std::fs::write(&claims, "[]").unwrap();
    let claims = claims.to_str().unwrap();
    let missing = f.enqueue("missing", &"a".repeat(40), claims);
    assert!(!missing.status.success());
    assert!(String::from_utf8_lossy(&missing.stderr).contains("ObjectMissing"));
    assert_eq!(f.count("merge_queue_items"), 0);
    let tree = Command::new("git")
        .current_dir(&f.repo)
        .args(["rev-parse", "HEAD^{tree}"])
        .output()
        .unwrap();
    assert!(tree.status.success());
    let tree = String::from_utf8(tree.stdout).unwrap().trim().to_string();
    let not_commit = f.enqueue("tree", &tree, claims);
    assert!(!not_commit.status.success());
    assert!(String::from_utf8_lossy(&not_commit.stderr).contains("NotCommit"));
    assert_eq!(f.count("merge_queue_items"), 0);
    assert_eq!(status(f.enqueue("ok", &head, claims)), "queued");
}

#[test]
fn queue_cli_refuses_claim_when_target_moved() {
    let f = Fixture::new();
    let head = f.head();
    f.allow_dispatch();
    status(f.run("register", &["--path", f.repo.to_str().unwrap()]));
    let claims = f.root.join("claims.json");
    std::fs::write(&claims, "[]").unwrap();
    assert_eq!(
        status(f.enqueue("r", &head, claims.to_str().unwrap())),
        "queued"
    );
    let moved = f.head();
    let denied = f.claim("r", &moved);
    assert!(!denied.status.success());
    assert!(String::from_utf8_lossy(&denied.stderr).contains("NeedsRebuild"));
    assert_eq!(f.count("merge_queue_items"), 1);
    assert_eq!(f.count("merge_queue_target_observations"), 0);
    let state: (String, i64) = rusqlite::Connection::open(&f.db)
        .unwrap()
        .query_row(
            "SELECT state,version FROM merge_queue_items WHERE request_id='r'",
            [],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .unwrap();
    assert_eq!(state, ("queued".into(), 1));
    let out = Command::new("git")
        .current_dir(&f.repo)
        .args(["rev-parse", "HEAD"])
        .output()
        .unwrap();
    assert_eq!(String::from_utf8(out.stdout).unwrap().trim(), moved);
    assert_eq!(f.count("verification_records"), 0);
    assert_eq!(f.count("acceptances"), 0);
}

#[test]
fn queue_cli_refuses_inspect_before_claim() {
    let f = Fixture::new();
    f.allow_dispatch();
    status(f.run("register", &["--path", f.repo.to_str().unwrap()]));
    let claims = f.root.join("claims.json");
    std::fs::write(&claims, "[]").unwrap();
    let (target, candidate, merged) = f.two_parent_merge();
    assert_eq!(
        status(f.enqueue_combo("r", &candidate, &target, claims.to_str().unwrap())),
        "queued"
    );
    let denied = f.inspect("r", "1", &merged);
    assert!(!denied.status.success());
    assert!(String::from_utf8_lossy(&denied.stderr).contains("NotVerifying"));
    assert_eq!(f.count("merge_queue_git_inspections"), 0);
    let out = Command::new("git")
        .current_dir(&f.repo)
        .args(["rev-parse", "HEAD"])
        .output()
        .unwrap();
    assert_eq!(String::from_utf8(out.stdout).unwrap().trim(), merged);
    assert_eq!(f.count("verification_records"), 0);
    assert_eq!(f.count("acceptances"), 0);
}

#[test]
fn queue_cli_inspects_claimed_merge_parents_without_accepting() {
    let f = Fixture::new();
    f.allow_dispatch();
    status(f.run("register", &["--path", f.repo.to_str().unwrap()]));
    let claims = f.root.join("claims.json");
    std::fs::write(&claims, "[]").unwrap();
    let (target, candidate, merged) = f.two_parent_merge();
    assert_eq!(
        status(f.enqueue_combo("r", &candidate, &target, claims.to_str().unwrap())),
        "queued"
    );
    let claimed = f.claim("r", &target);
    assert!(
        claimed.status.success(),
        "{}",
        String::from_utf8_lossy(&claimed.stderr)
    );
    let mismatch = f.inspect("r", "2", &candidate);
    assert!(!mismatch.status.success());
    assert!(String::from_utf8_lossy(&mismatch.stderr).contains("ParentMismatch"));
    let out = f.inspect("r", "2", &merged);
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    let v: serde_json::Value = serde_json::from_slice(&out.stdout).unwrap();
    assert_eq!(v["status"], "inspected");
    assert_eq!(v["state"], "verifying");
    assert_eq!(v["version"], 2);
    assert_eq!(v["parents_matched"], true);
    assert_eq!(v["merge_commit"], merged);
    for flag in ["git_updated", "verified", "accepted"] {
        assert_eq!(v[flag], false);
    }
    assert_eq!(status(f.inspect("r", "2", &merged)), "inspected");
    assert_eq!(f.count("merge_queue_git_inspections"), 1);
    let out = Command::new("git")
        .current_dir(&f.repo)
        .args(["rev-parse", "HEAD"])
        .output()
        .unwrap();
    assert_eq!(String::from_utf8(out.stdout).unwrap().trim(), merged);
    assert_eq!(f.count("verification_records"), 0);
    assert_eq!(f.count("acceptances"), 0);
    std::fs::rename(f.repo.join(".git"), f.root.join("old-git")).unwrap();
    Command::new("git")
        .arg("init")
        .arg("-q")
        .current_dir(&f.repo)
        .status()
        .unwrap();
    let denied = f.inspect("r", "2", &merged);
    assert!(!denied.status.success());
    assert!(String::from_utf8_lossy(&denied.stderr).contains("IdentityMismatch"));
    assert_eq!(f.count("merge_queue_git_inspections"), 1);
}

#[test]
fn queue_cli_refuses_tree_check_before_inspect() {
    let f = Fixture::new();
    f.allow_dispatch();
    status(f.run("register", &["--path", f.repo.to_str().unwrap()]));
    let claims = f.root.join("claims.json");
    std::fs::write(&claims, "[]").unwrap();
    let (target, candidate, merged) = f.two_parent_content_merge();
    assert_eq!(
        status(f.enqueue_combo("r", &candidate, &target, claims.to_str().unwrap())),
        "queued"
    );
    let denied = f.tree_check("r", "1", &merged);
    assert!(!denied.status.success());
    assert!(String::from_utf8_lossy(&denied.stderr).contains("NotVerifying"));
    let claimed = f.claim("r", &target);
    assert!(
        claimed.status.success(),
        "{}",
        String::from_utf8_lossy(&claimed.stderr)
    );
    let denied = f.tree_check("r", "2", &merged);
    assert!(!denied.status.success());
    assert!(String::from_utf8_lossy(&denied.stderr).contains("NeedInspection"));
    let forged = f.forged_target_tree(&target, &candidate);
    assert_eq!(status(f.inspect("r", "2", &forged)), "inspected");
    let mismatch = f.tree_check("r", "2", &forged);
    assert!(!mismatch.status.success());
    assert!(String::from_utf8_lossy(&mismatch.stderr).contains("TreeMismatch"));
    assert_eq!(f.count("merge_queue_tree_checks"), 0);
    let out = Command::new("git")
        .current_dir(&f.repo)
        .args(["rev-parse", "HEAD"])
        .output()
        .unwrap();
    assert_eq!(String::from_utf8(out.stdout).unwrap().trim(), merged);
    assert_eq!(f.count("verification_records"), 0);
    assert_eq!(f.count("acceptances"), 0);
}

#[test]
fn queue_cli_checks_claimed_merge_tree_without_accepting() {
    let f = Fixture::new();
    f.allow_dispatch();
    status(f.run("register", &["--path", f.repo.to_str().unwrap()]));
    let claims = f.root.join("claims.json");
    std::fs::write(&claims, "[]").unwrap();
    let (target, candidate, merged) = f.two_parent_content_merge();
    assert_eq!(
        status(f.enqueue_combo("r", &candidate, &target, claims.to_str().unwrap())),
        "queued"
    );
    let claimed = f.claim("r", &target);
    assert!(
        claimed.status.success(),
        "{}",
        String::from_utf8_lossy(&claimed.stderr)
    );
    assert_eq!(status(f.inspect("r", "2", &merged)), "inspected");
    let out = f.tree_check("r", "2", &merged);
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    let v: serde_json::Value = serde_json::from_slice(&out.stdout).unwrap();
    assert_eq!(v["status"], "tree_checked");
    assert_eq!(v["state"], "verifying");
    assert_eq!(v["version"], 2);
    assert_eq!(v["tree_matched"], true);
    assert_eq!(v["merge_commit"], merged);
    for flag in ["git_updated", "verified", "accepted"] {
        assert_eq!(v[flag], false);
    }
    assert_eq!(status(f.tree_check("r", "2", &merged)), "tree_checked");
    assert_eq!(f.count("merge_queue_tree_checks"), 1);
    let out = Command::new("git")
        .current_dir(&f.repo)
        .args(["rev-parse", "HEAD"])
        .output()
        .unwrap();
    assert_eq!(String::from_utf8(out.stdout).unwrap().trim(), merged);
    assert_eq!(f.count("verification_records"), 0);
    assert_eq!(f.count("acceptances"), 0);
    std::fs::rename(f.repo.join(".git"), f.root.join("old-git")).unwrap();
    Command::new("git")
        .arg("init")
        .arg("-q")
        .current_dir(&f.repo)
        .status()
        .unwrap();
    let denied = f.tree_check("r", "2", &merged);
    assert!(!denied.status.success());
    assert!(String::from_utf8_lossy(&denied.stderr).contains("IdentityMismatch"));
    assert_eq!(f.count("merge_queue_tree_checks"), 1);
}

#[test]
fn queue_cli_refuses_host_check_before_tree_check() {
    let f = Fixture::new();
    f.allow_dispatch();
    status(f.run("register", &["--path", f.repo.to_str().unwrap()]));
    let claims = f.root.join("claims.json");
    std::fs::write(&claims, "[]").unwrap();
    let checks = f.root.join("checks.json");
    std::fs::write(
        &checks,
        r#"[{"label":"candidate","argv":["git","cat-file","-e","HEAD:candidate.txt"]},{"label":"target","argv":["git","cat-file","-e","HEAD:target.txt"]}]"#,
    )
    .unwrap();
    let missing = f.root.join("missing.json");
    std::fs::write(
        &missing,
        r#"[{"label":"missing","argv":["git","cat-file","-e","HEAD:missing.txt"]}]"#,
    )
    .unwrap();
    let (target, candidate, merged) = f.two_parent_content_merge();
    assert_eq!(
        status(f.enqueue_combo("r", &candidate, &target, claims.to_str().unwrap())),
        "queued"
    );
    let denied = f.host_check("r", "1", &merged, checks.to_str().unwrap());
    assert!(!denied.status.success());
    assert!(String::from_utf8_lossy(&denied.stderr).contains("NotVerifying"));
    let claimed = f.claim("r", &target);
    assert!(
        claimed.status.success(),
        "{}",
        String::from_utf8_lossy(&claimed.stderr)
    );
    assert_eq!(status(f.inspect("r", "2", &merged)), "inspected");
    let denied = f.host_check("r", "2", &merged, checks.to_str().unwrap());
    assert!(!denied.status.success());
    assert!(String::from_utf8_lossy(&denied.stderr).contains("NeedTreeCheck"));
    assert_eq!(status(f.tree_check("r", "2", &merged)), "tree_checked");
    let failed = f.host_check("r", "2", &merged, missing.to_str().unwrap());
    assert!(!failed.status.success());
    assert!(String::from_utf8_lossy(&failed.stderr).contains("HostCheckFailed"));
    assert_eq!(f.count("merge_queue_host_checks"), 0);
    let out = Command::new("git")
        .current_dir(&f.repo)
        .args(["rev-parse", "HEAD"])
        .output()
        .unwrap();
    assert_eq!(String::from_utf8(out.stdout).unwrap().trim(), merged);
    assert_eq!(f.count("verification_records"), 0);
    assert_eq!(f.count("acceptances"), 0);
}

#[test]
fn queue_cli_host_checks_claimed_merge_without_accepting() {
    let f = Fixture::new();
    f.allow_dispatch();
    status(f.run("register", &["--path", f.repo.to_str().unwrap()]));
    let claims = f.root.join("claims.json");
    std::fs::write(&claims, "[]").unwrap();
    let checks = f.root.join("checks.json");
    std::fs::write(
        &checks,
        r#"[{"label":"candidate","argv":["git","cat-file","-e","HEAD:candidate.txt"]},{"label":"target","argv":["git","cat-file","-e","HEAD:target.txt"]}]"#,
    )
    .unwrap();
    let missing = f.root.join("missing.json");
    std::fs::write(
        &missing,
        r#"[{"label":"missing","argv":["git","cat-file","-e","HEAD:missing.txt"]}]"#,
    )
    .unwrap();
    let (target, candidate, merged) = f.two_parent_content_merge();
    assert_eq!(
        status(f.enqueue_combo("r", &candidate, &target, claims.to_str().unwrap())),
        "queued"
    );
    let claimed = f.claim("r", &target);
    assert!(
        claimed.status.success(),
        "{}",
        String::from_utf8_lossy(&claimed.stderr)
    );
    assert_eq!(status(f.inspect("r", "2", &merged)), "inspected");
    assert_eq!(status(f.tree_check("r", "2", &merged)), "tree_checked");
    let out = f.host_check("r", "2", &merged, checks.to_str().unwrap());
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    let v: serde_json::Value = serde_json::from_slice(&out.stdout).unwrap();
    assert_eq!(v["status"], "host_checked");
    assert_eq!(v["state"], "verifying");
    assert_eq!(v["version"], 2);
    assert_eq!(v["commands_passed"], true);
    assert_eq!(v["merge_commit"], merged);
    for flag in ["git_updated", "verified", "accepted"] {
        assert_eq!(v[flag], false);
    }
    assert_eq!(
        status(f.host_check("r", "2", &merged, checks.to_str().unwrap())),
        "host_checked"
    );
    let conflict = f.host_check("r", "2", &merged, missing.to_str().unwrap());
    assert!(!conflict.status.success());
    assert!(String::from_utf8_lossy(&conflict.stderr).contains("HostCheckConflict"));
    assert_eq!(f.count("merge_queue_host_checks"), 1);
    let out = Command::new("git")
        .current_dir(&f.repo)
        .args(["rev-parse", "HEAD"])
        .output()
        .unwrap();
    assert_eq!(String::from_utf8(out.stdout).unwrap().trim(), merged);
    assert_eq!(f.count("verification_records"), 0);
    assert_eq!(f.count("acceptances"), 0);
    std::fs::rename(f.repo.join(".git"), f.root.join("old-git")).unwrap();
    Command::new("git")
        .arg("init")
        .arg("-q")
        .current_dir(&f.repo)
        .status()
        .unwrap();
    let denied = f.host_check("r", "2", &merged, checks.to_str().unwrap());
    assert!(!denied.status.success());
    assert!(String::from_utf8_lossy(&denied.stderr).contains("IdentityMismatch"));
    assert_eq!(f.count("merge_queue_host_checks"), 1);
}

#[test]
fn queue_cli_refuses_update_ref_before_host_check() {
    let f = Fixture::new();
    f.allow_dispatch();
    status(f.run("register", &["--path", f.repo.to_str().unwrap()]));
    let claims = f.root.join("claims.json");
    std::fs::write(&claims, "[]").unwrap();
    let checks = f.root.join("checks.json");
    std::fs::write(
        &checks,
        r#"[{"label":"candidate","argv":["git","cat-file","-e","HEAD:candidate.txt"]},{"label":"target","argv":["git","cat-file","-e","HEAD:target.txt"]}]"#,
    )
    .unwrap();
    let (target, candidate, merged) = f.two_parent_content_merge_kept_target();
    assert_eq!(
        status(f.enqueue_combo("r", &candidate, &target, claims.to_str().unwrap())),
        "queued"
    );
    let denied = f.update_ref("r", "1", &merged);
    assert!(!denied.status.success());
    assert!(String::from_utf8_lossy(&denied.stderr).contains("NotVerifying"));
    let claimed = f.claim("r", &target);
    assert!(
        claimed.status.success(),
        "{}",
        String::from_utf8_lossy(&claimed.stderr)
    );
    assert_eq!(status(f.inspect("r", "2", &merged)), "inspected");
    assert_eq!(status(f.tree_check("r", "2", &merged)), "tree_checked");
    let denied = f.update_ref("r", "2", &merged);
    assert!(!denied.status.success());
    assert!(String::from_utf8_lossy(&denied.stderr).contains("NeedHostCheck"));
    assert_eq!(
        status(f.host_check("r", "2", &merged, checks.to_str().unwrap())),
        "host_checked"
    );
    let moved = f.commit_empty("moved");
    let denied = f.update_ref("r", "2", &merged);
    assert!(!denied.status.success());
    assert!(String::from_utf8_lossy(&denied.stderr).contains("TargetMoved"));
    assert_eq!(f.count("merge_queue_ref_updates"), 0);
    let out = Command::new("git")
        .current_dir(&f.repo)
        .args(["rev-parse", "refs/heads/main"])
        .output()
        .unwrap();
    assert_eq!(String::from_utf8(out.stdout).unwrap().trim(), moved);
    assert_eq!(f.count("verification_records"), 0);
    assert_eq!(f.count("acceptances"), 0);
}

#[test]
fn queue_cli_updates_ref_with_expected_old_without_accepting() {
    let f = Fixture::new();
    f.allow_dispatch();
    status(f.run("register", &["--path", f.repo.to_str().unwrap()]));
    let claims = f.root.join("claims.json");
    std::fs::write(&claims, "[]").unwrap();
    let checks = f.root.join("checks.json");
    std::fs::write(
        &checks,
        r#"[{"label":"candidate","argv":["git","cat-file","-e","HEAD:candidate.txt"]},{"label":"target","argv":["git","cat-file","-e","HEAD:target.txt"]}]"#,
    )
    .unwrap();
    let (target, candidate, merged) = f.two_parent_content_merge_kept_target();
    assert_eq!(
        status(f.enqueue_combo("r", &candidate, &target, claims.to_str().unwrap())),
        "queued"
    );
    let claimed = f.claim("r", &target);
    assert!(
        claimed.status.success(),
        "{}",
        String::from_utf8_lossy(&claimed.stderr)
    );
    assert_eq!(status(f.inspect("r", "2", &merged)), "inspected");
    assert_eq!(status(f.tree_check("r", "2", &merged)), "tree_checked");
    assert_eq!(
        status(f.host_check("r", "2", &merged, checks.to_str().unwrap())),
        "host_checked"
    );
    let out = f.update_ref("r", "2", &merged);
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    let v: serde_json::Value = serde_json::from_slice(&out.stdout).unwrap();
    assert_eq!(v["status"], "ref_updated");
    assert_eq!(v["state"], "verifying");
    assert_eq!(v["version"], 2);
    assert_eq!(v["expected_old_matched"], true);
    assert_eq!(v["merge_commit"], merged);
    assert_eq!(v["git_updated"], true);
    for flag in ["verified", "accepted"] {
        assert_eq!(v[flag], false);
    }
    let replay = f.update_ref("r", "2", &merged);
    assert!(
        replay.status.success(),
        "{}",
        String::from_utf8_lossy(&replay.stderr)
    );
    let replay_v: serde_json::Value = serde_json::from_slice(&replay.stdout).unwrap();
    assert_eq!(replay_v["status"], "ref_updated");
    assert_eq!(replay_v["git_updated"], true);
    assert_eq!(f.count("merge_queue_ref_updates"), 1);
    let out = Command::new("git")
        .current_dir(&f.repo)
        .args(["rev-parse", "refs/heads/main"])
        .output()
        .unwrap();
    assert_eq!(String::from_utf8(out.stdout).unwrap().trim(), merged);
    assert_eq!(f.count("verification_records"), 0);
    assert_eq!(f.count("acceptances"), 0);
    std::fs::rename(f.repo.join(".git"), f.root.join("old-git")).unwrap();
    Command::new("git")
        .arg("init")
        .arg("-q")
        .current_dir(&f.repo)
        .status()
        .unwrap();
    let denied = f.update_ref("r", "2", &merged);
    assert!(!denied.status.success());
    assert!(String::from_utf8_lossy(&denied.stderr).contains("IdentityMismatch"));
    assert_eq!(f.count("merge_queue_ref_updates"), 1);
}

#[test]
fn queue_cli_refuses_accept_before_ref_update() {
    let f = Fixture::new();
    f.allow_dispatch();
    f.allow_accept();
    status(f.run("register", &["--path", f.repo.to_str().unwrap()]));
    let claims = f.root.join("claims.json");
    std::fs::write(&claims, "[]").unwrap();
    let checks = f.root.join("checks.json");
    std::fs::write(
        &checks,
        r#"[{"label":"candidate","argv":["git","cat-file","-e","HEAD:candidate.txt"]},{"label":"target","argv":["git","cat-file","-e","HEAD:target.txt"]}]"#,
    )
    .unwrap();
    let (target, candidate, merged) = f.two_parent_content_merge_kept_target();
    assert_eq!(
        status(f.enqueue_combo("r", &candidate, &target, claims.to_str().unwrap())),
        "queued"
    );
    let denied = f.accept("r", "1", &merged);
    assert!(!denied.status.success());
    assert!(String::from_utf8_lossy(&denied.stderr).contains("NotVerifying"));
    let claimed = f.claim("r", &target);
    assert!(
        claimed.status.success(),
        "{}",
        String::from_utf8_lossy(&claimed.stderr)
    );
    assert_eq!(status(f.inspect("r", "2", &merged)), "inspected");
    assert_eq!(status(f.tree_check("r", "2", &merged)), "tree_checked");
    assert_eq!(
        status(f.host_check("r", "2", &merged, checks.to_str().unwrap())),
        "host_checked"
    );
    let denied = f.accept("r", "2", &merged);
    assert!(!denied.status.success());
    assert!(String::from_utf8_lossy(&denied.stderr).contains("NeedRefUpdate"));
    let updated = f.update_ref("r", "2", &merged);
    assert!(
        updated.status.success(),
        "{}",
        String::from_utf8_lossy(&updated.stderr)
    );
    let moved = f.commit_empty("moved");
    let denied = f.accept("r", "2", &merged);
    assert!(!denied.status.success());
    assert!(String::from_utf8_lossy(&denied.stderr).contains("TargetMoved"));
    assert_eq!(f.count("merge_queue_acceptances"), 0);
    let out = Command::new("git")
        .current_dir(&f.repo)
        .args(["rev-parse", "refs/heads/main"])
        .output()
        .unwrap();
    assert_eq!(String::from_utf8(out.stdout).unwrap().trim(), moved);
    assert_eq!(f.count("verification_records"), 0);
    assert_eq!(f.count("acceptances"), 0);
}

#[test]
fn queue_cli_accepts_after_ref_update_without_consuming_queue() {
    let f = Fixture::new();
    f.allow_dispatch();
    status(f.run("register", &["--path", f.repo.to_str().unwrap()]));
    let claims = f.root.join("claims.json");
    std::fs::write(&claims, "[]").unwrap();
    let checks = f.root.join("checks.json");
    std::fs::write(
        &checks,
        r#"[{"label":"candidate","argv":["git","cat-file","-e","HEAD:candidate.txt"]},{"label":"target","argv":["git","cat-file","-e","HEAD:target.txt"]}]"#,
    )
    .unwrap();
    let (target, candidate, merged) = f.two_parent_content_merge_kept_target();
    assert_eq!(
        status(f.enqueue_combo("r", &candidate, &target, claims.to_str().unwrap())),
        "queued"
    );
    let claimed = f.claim("r", &target);
    assert!(
        claimed.status.success(),
        "{}",
        String::from_utf8_lossy(&claimed.stderr)
    );
    assert_eq!(status(f.inspect("r", "2", &merged)), "inspected");
    assert_eq!(status(f.tree_check("r", "2", &merged)), "tree_checked");
    assert_eq!(
        status(f.host_check("r", "2", &merged, checks.to_str().unwrap())),
        "host_checked"
    );
    let updated = f.update_ref("r", "2", &merged);
    assert!(
        updated.status.success(),
        "{}",
        String::from_utf8_lossy(&updated.stderr)
    );
    let denied = f.accept("r", "2", &merged);
    assert!(!denied.status.success());
    assert!(String::from_utf8_lossy(&denied.stderr).contains("Denied"));
    f.allow_accept();
    let out = f.accept("r", "2", &merged);
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    let v: serde_json::Value = serde_json::from_slice(&out.stdout).unwrap();
    assert_eq!(v["status"], "accepted");
    assert_eq!(v["state"], "verifying");
    assert_eq!(v["version"], 2);
    assert_eq!(v["accepted"], true);
    assert_eq!(v["merge_commit"], merged);
    assert_eq!(v["git_updated"], false);
    assert_eq!(v["verified"], false);
    let replay = f.accept("r", "2", &merged);
    assert!(
        replay.status.success(),
        "{}",
        String::from_utf8_lossy(&replay.stderr)
    );
    let replay_v: serde_json::Value = serde_json::from_slice(&replay.stdout).unwrap();
    assert_eq!(replay_v["status"], "accepted");
    assert_eq!(replay_v["accepted"], true);
    assert_eq!(f.count("merge_queue_acceptances"), 1);
    let out = Command::new("git")
        .current_dir(&f.repo)
        .args(["rev-parse", "refs/heads/main"])
        .output()
        .unwrap();
    assert_eq!(String::from_utf8(out.stdout).unwrap().trim(), merged);
    assert_eq!(f.count("verification_records"), 0);
    assert_eq!(f.count("acceptances"), 0);
    std::fs::rename(f.repo.join(".git"), f.root.join("old-git")).unwrap();
    Command::new("git")
        .arg("init")
        .arg("-q")
        .current_dir(&f.repo)
        .status()
        .unwrap();
    let denied = f.accept("r", "2", &merged);
    assert!(!denied.status.success());
    assert!(String::from_utf8_lossy(&denied.stderr).contains("IdentityMismatch"));
    assert_eq!(f.count("merge_queue_acceptances"), 1);
}

#[test]
fn queue_cli_refuses_consume_without_accept_and_when_target_moved() {
    let f = Fixture::new();
    f.allow_dispatch();
    status(f.run("register", &["--path", f.repo.to_str().unwrap()]));
    let claims = f.root.join("claims.json");
    std::fs::write(
        &claims,
        r#"[{"kind":"api-schema","value":"api/v1","attempt":"attempt"}]"#,
    )
    .unwrap();
    let checks = f.root.join("checks.json");
    std::fs::write(
        &checks,
        r#"[{"label":"candidate","argv":["git","cat-file","-e","HEAD:candidate.txt"]},{"label":"target","argv":["git","cat-file","-e","HEAD:target.txt"]}]"#,
    )
    .unwrap();
    let (target, candidate, merged) = f.two_parent_content_merge_kept_target();
    assert_eq!(
        status(f.enqueue_combo("r", &candidate, &target, claims.to_str().unwrap())),
        "queued"
    );
    let denied = f.consume("r", "1", &merged);
    assert!(!denied.status.success());
    assert!(String::from_utf8_lossy(&denied.stderr).contains("Denied"));
    f.allow_accept();
    let denied = f.consume("r", "1", &merged);
    assert!(!denied.status.success());
    assert!(String::from_utf8_lossy(&denied.stderr).contains("NotVerifying"));
    let claimed = f.claim("r", &target);
    assert!(
        claimed.status.success(),
        "{}",
        String::from_utf8_lossy(&claimed.stderr)
    );
    assert_eq!(status(f.inspect("r", "2", &merged)), "inspected");
    assert_eq!(status(f.tree_check("r", "2", &merged)), "tree_checked");
    assert_eq!(
        status(f.host_check("r", "2", &merged, checks.to_str().unwrap())),
        "host_checked"
    );
    let denied = f.consume("r", "2", &merged);
    assert!(!denied.status.success());
    assert!(String::from_utf8_lossy(&denied.stderr).contains("NeedAcceptance"));
    let updated = f.update_ref("r", "2", &merged);
    assert!(
        updated.status.success(),
        "{}",
        String::from_utf8_lossy(&updated.stderr)
    );
    let denied = f.consume("r", "2", &merged);
    assert!(!denied.status.success());
    assert!(String::from_utf8_lossy(&denied.stderr).contains("NeedAcceptance"));
    assert_eq!(status(f.accept("r", "2", &merged)), "accepted");
    let moved = f.commit_empty("moved");
    let denied = f.consume("r", "2", &merged);
    assert!(!denied.status.success());
    assert!(String::from_utf8_lossy(&denied.stderr).contains("TargetMoved"));
    assert_eq!(f.count("merge_queue_consumptions"), 0);
    let out = Command::new("git")
        .current_dir(&f.repo)
        .args(["rev-parse", "refs/heads/main"])
        .output()
        .unwrap();
    assert_eq!(String::from_utf8(out.stdout).unwrap().trim(), moved);
    assert_eq!(f.count("verification_records"), 0);
    assert_eq!(f.count("acceptances"), 0);
}

#[test]
fn queue_cli_consumes_after_accept_releases_fifo_without_artifact_accept() {
    let f = Fixture::new();
    f.allow_dispatch();
    f.allow_accept();
    status(f.run("register", &["--path", f.repo.to_str().unwrap()]));
    let claims = f.root.join("claims.json");
    std::fs::write(
        &claims,
        r#"[{"kind":"api-schema","value":"api/v1","attempt":"attempt"}]"#,
    )
    .unwrap();
    let empty = f.root.join("empty.json");
    std::fs::write(&empty, "[]").unwrap();
    let checks = f.root.join("checks.json");
    std::fs::write(
        &checks,
        r#"[{"label":"candidate","argv":["git","cat-file","-e","HEAD:candidate.txt"]},{"label":"target","argv":["git","cat-file","-e","HEAD:target.txt"]}]"#,
    )
    .unwrap();
    let (target, candidate, merged) = f.two_parent_content_merge_kept_target();
    assert_eq!(
        status(f.enqueue_combo("r", &candidate, &target, claims.to_str().unwrap())),
        "queued"
    );
    let claimed = f.claim("r", &target);
    assert!(
        claimed.status.success(),
        "{}",
        String::from_utf8_lossy(&claimed.stderr)
    );
    assert_eq!(status(f.inspect("r", "2", &merged)), "inspected");
    assert_eq!(status(f.tree_check("r", "2", &merged)), "tree_checked");
    assert_eq!(
        status(f.host_check("r", "2", &merged, checks.to_str().unwrap())),
        "host_checked"
    );
    let updated = f.update_ref("r", "2", &merged);
    assert!(
        updated.status.success(),
        "{}",
        String::from_utf8_lossy(&updated.stderr)
    );
    assert_eq!(status(f.accept("r", "2", &merged)), "accepted");
    let out = f.consume("r", "2", &merged);
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    let v: serde_json::Value = serde_json::from_slice(&out.stdout).unwrap();
    assert_eq!(v["status"], "consumed");
    assert_eq!(v["state"], "consumed");
    assert_eq!(v["version"], 3);
    assert_eq!(v["consumed"], true);
    assert_eq!(v["accepted"], true);
    assert_eq!(v["merge_commit"], merged);
    assert_eq!(v["git_updated"], false);
    assert_eq!(v["verified"], false);
    let replay = f.consume("r", "2", &merged);
    assert!(
        replay.status.success(),
        "{}",
        String::from_utf8_lossy(&replay.stderr)
    );
    let replay_v: serde_json::Value = serde_json::from_slice(&replay.stdout).unwrap();
    assert_eq!(replay_v["status"], "consumed");
    assert_eq!(replay_v["consumed"], true);
    assert_eq!(f.count("merge_queue_consumptions"), 1);
    let held = f.enqueue_combo("held", &merged, &merged, claims.to_str().unwrap());
    assert!(!held.status.success());
    assert!(String::from_utf8_lossy(&held.stderr).contains("BOD_MERGE_SHARED_CONFLICT"));
    assert_eq!(
        status(f.enqueue_combo("next", &merged, &merged, empty.to_str().unwrap())),
        "queued"
    );
    let next = f.claim("next", &merged);
    assert!(
        next.status.success(),
        "{}",
        String::from_utf8_lossy(&next.stderr)
    );
    let out = Command::new("git")
        .current_dir(&f.repo)
        .args(["rev-parse", "refs/heads/main"])
        .output()
        .unwrap();
    assert_eq!(String::from_utf8(out.stdout).unwrap().trim(), merged);
    assert_eq!(f.count("verification_records"), 0);
    assert_eq!(f.count("acceptances"), 0);
    std::fs::rename(f.repo.join(".git"), f.root.join("old-git")).unwrap();
    Command::new("git")
        .arg("init")
        .arg("-q")
        .current_dir(&f.repo)
        .status()
        .unwrap();
    let denied = f.consume("r", "2", &merged);
    assert!(!denied.status.success());
    assert!(String::from_utf8_lossy(&denied.stderr).contains("IdentityMismatch"));
    assert_eq!(f.count("merge_queue_consumptions"), 1);
}

#[test]
fn queue_cli_refuses_rebuild_when_unmoved_or_conflicting() {
    let f = Fixture::new();
    f.allow_dispatch();
    status(f.run("register", &["--path", f.repo.to_str().unwrap()]));
    let claims = f.root.join("claims.json");
    std::fs::write(
        &claims,
        r#"[{"kind":"api-schema","value":"api/v1","attempt":"attempt"}]"#,
    )
    .unwrap();
    let empty = f.root.join("empty.json");
    std::fs::write(&empty, "[]").unwrap();
    let head = f.head();
    assert_eq!(
        status(f.enqueue_combo("stale", &head, &head, claims.to_str().unwrap())),
        "queued"
    );
    let denied = f.rebuild("stale", "1", "stale");
    assert!(!denied.status.success());
    assert!(String::from_utf8_lossy(&denied.stderr).contains("InvalidInput"));
    let denied = f.rebuild("stale", "1", "next");
    assert!(!denied.status.success());
    assert!(String::from_utf8_lossy(&denied.stderr).contains("NotStale"));
    f.git(&["checkout", "-q", "-b", "conflict"]);
    std::fs::write(f.repo.join("conflict.txt"), "candidate\n").unwrap();
    f.git(&["add", "conflict.txt"]);
    let candidate = f.commit_empty("conflict-candidate");
    f.git(&["checkout", "-q", "main"]);
    assert_eq!(
        status(f.enqueue_combo("conflicted", &candidate, &head, empty.to_str().unwrap())),
        "queued"
    );
    std::fs::write(f.repo.join("conflict.txt"), "target\n").unwrap();
    f.git(&["add", "conflict.txt"]);
    let _moved = f.commit_empty("conflict-target");
    let denied = f.rebuild("conflicted", "1", "conflict-next");
    assert!(!denied.status.success());
    assert!(String::from_utf8_lossy(&denied.stderr).contains("TreeConflict"));
    assert_eq!(f.count("merge_queue_rebuilds"), 0);
    assert_eq!(f.count("verification_records"), 0);
    assert_eq!(f.count("acceptances"), 0);
}

#[test]
fn queue_cli_rebuilds_after_target_moves_releases_occupancy_without_updating_ref() {
    let f = Fixture::new();
    f.allow_dispatch();
    status(f.run("register", &["--path", f.repo.to_str().unwrap()]));
    let claims = f.root.join("claims.json");
    std::fs::write(
        &claims,
        r#"[{"kind":"api-schema","value":"api/v1","attempt":"attempt"}]"#,
    )
    .unwrap();
    let empty = f.root.join("empty.json");
    std::fs::write(&empty, "[]").unwrap();
    let (target, candidate, _) = f.two_parent_content_merge_kept_target();
    assert_eq!(
        status(f.enqueue_combo("stale", &candidate, &target, claims.to_str().unwrap())),
        "queued"
    );
    std::fs::write(f.repo.join("moved.txt"), "moved\n").unwrap();
    f.git(&["add", "moved.txt"]);
    let new_base = f.commit_empty("moved-target");
    let out = f.rebuild("stale", "1", "rebuilt");
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    let v: serde_json::Value = serde_json::from_slice(&out.stdout).unwrap();
    assert_eq!(v["status"], "rebuilt");
    assert_eq!(v["state"], "queued");
    assert_eq!(v["version"], 1);
    assert_eq!(v["request_id"], "rebuilt");
    assert_eq!(v["source_request"], "stale");
    assert_eq!(v["rebuilt"], true);
    assert_eq!(v["git_updated"], false);
    assert_eq!(v["verified"], false);
    assert_eq!(v["accepted"], false);
    let merge = v["merge_commit"].as_str().unwrap().to_string();
    let replay = f.rebuild("stale", "1", "rebuilt");
    assert!(
        replay.status.success(),
        "{}",
        String::from_utf8_lossy(&replay.stderr)
    );
    let replay_v: serde_json::Value = serde_json::from_slice(&replay.stdout).unwrap();
    assert_eq!(replay_v["status"], "rebuilt");
    assert_eq!(replay_v["merge_commit"], merge);
    let conflict = f.rebuild("stale", "1", "other");
    assert!(!conflict.status.success());
    assert!(String::from_utf8_lossy(&conflict.stderr).contains("RebuildConflict"));
    assert_eq!(f.count("merge_queue_rebuilds"), 1);
    let held = f.enqueue_combo("held", &candidate, &new_base, claims.to_str().unwrap());
    assert!(!held.status.success());
    assert!(String::from_utf8_lossy(&held.stderr).contains("BOD_MERGE_SHARED_CONFLICT"));
    assert_eq!(
        status(f.enqueue_combo("next", &candidate, &new_base, empty.to_str().unwrap())),
        "queued"
    );
    let claimed = f.claim("rebuilt", &new_base);
    assert!(
        claimed.status.success(),
        "{}",
        String::from_utf8_lossy(&claimed.stderr)
    );
    let out = Command::new("git")
        .current_dir(&f.repo)
        .args(["rev-parse", "refs/heads/main"])
        .output()
        .unwrap();
    assert_eq!(String::from_utf8(out.stdout).unwrap().trim(), new_base);
    let parents = Command::new("git")
        .current_dir(&f.repo)
        .args(["rev-list", "--parents", "-n", "1", &merge])
        .output()
        .unwrap();
    assert_eq!(
        String::from_utf8(parents.stdout).unwrap().trim(),
        format!("{merge} {new_base} {candidate}")
    );
    assert_eq!(f.count("verification_records"), 0);
    assert_eq!(f.count("acceptances"), 0);
}

#[test]
fn queue_cli_refuses_to_retire_bound_or_without_manage_scope() {
    let f = Fixture::new();
    f.allow_dispatch();
    status(f.run("register", &["--path", f.repo.to_str().unwrap()]));
    let claims = f.root.join("claims.json");
    std::fs::write(&claims, "[]").unwrap();
    let head = f.head();
    assert_eq!(
        status(f.enqueue("bound", &head, claims.to_str().unwrap())),
        "queued"
    );
    let denied = f.retire_unbound("bound", "1", "legacy occupancy");
    assert!(!denied.status.success());
    assert!(String::from_utf8_lossy(&denied.stderr).contains("HasBinding"));
    let conn = rusqlite::Connection::open(&f.db).unwrap();
    conn.execute(
        "INSERT INTO merge_queue_items(company_id,repository_id,target_ref,request_id,candidate_head,base_target,state,version) VALUES('company-default','repo','refs/heads/main','legacy',?1,?1,'queued',1)",
        [&head],
    )
    .unwrap();
    conn.execute_batch("UPDATE grants SET active=0 WHERE permission='ManageScope';")
        .unwrap();
    let denied = f.retire_unbound("legacy", "1", "legacy occupancy");
    assert!(!denied.status.success());
    assert!(String::from_utf8_lossy(&denied.stderr).contains("Denied"));
    assert_eq!(f.count("merge_queue_legacy_withdrawals"), 0);
    let state: (String, i64) = conn
        .query_row(
            "SELECT state,version FROM merge_queue_items WHERE request_id='legacy'",
            [],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .unwrap();
    assert_eq!(state, ("queued".into(), 1));
}

#[test]
fn queue_cli_retires_unbound_and_unblocks_bound_claim() {
    let f = Fixture::new();
    f.allow_dispatch();
    status(f.run("register", &["--path", f.repo.to_str().unwrap()]));
    let empty = f.root.join("empty.json");
    std::fs::write(&empty, "[]").unwrap();
    let claims = f.root.join("claims.json");
    std::fs::write(
        &claims,
        r#"[{"kind":"api-schema","value":"api/v1","attempt":"legacy"}]"#,
    )
    .unwrap();
    let head = f.head();
    let conn = rusqlite::Connection::open(&f.db).unwrap();
    conn.execute(
        "INSERT INTO merge_queue_items(company_id,repository_id,target_ref,request_id,candidate_head,base_target,state,version) VALUES('company-default','repo','refs/heads/main','legacy',?1,?1,'queued',1)",
        [&head],
    )
    .unwrap();
    conn.execute(
        "INSERT INTO merge_queue_claims(company_id,request_id,kind,value,attempt,note) VALUES('company-default','legacy','api-schema','api/v1','legacy','')",
        [],
    )
    .unwrap();
    let conflict = f.enqueue("bound", &head, claims.to_str().unwrap());
    assert!(!conflict.status.success());
    assert!(String::from_utf8_lossy(&conflict.stderr).contains("BOD_MERGE_SHARED_CONFLICT"));
    assert_eq!(
        status(f.enqueue("later", &head, empty.to_str().unwrap())),
        "queued"
    );
    let blocked = f.claim("later", &head);
    assert!(!blocked.status.success());
    let out = f.retire_unbound("legacy", "1", "legacy occupancy");
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    let v: serde_json::Value = serde_json::from_slice(&out.stdout).unwrap();
    assert_eq!(v["status"], "retired");
    assert_eq!(v["state"], "rejected");
    assert_eq!(v["version"], 2);
    assert_eq!(v["retired"], true);
    assert_eq!(v["git_updated"], false);
    assert_eq!(v["verified"], false);
    assert_eq!(v["accepted"], false);
    let replay = f.retire_unbound("legacy", "1", "legacy occupancy");
    assert!(
        replay.status.success(),
        "{}",
        String::from_utf8_lossy(&replay.stderr)
    );
    let replay_v: serde_json::Value = serde_json::from_slice(&replay.stdout).unwrap();
    assert_eq!(replay_v["status"], "retired");
    assert_eq!(replay_v["retired"], true);
    let conflict = f.retire_unbound("legacy", "1", "other reason");
    assert!(!conflict.status.success());
    assert!(String::from_utf8_lossy(&conflict.stderr).contains("WithdrawalConflict"));
    assert_eq!(f.count("merge_queue_legacy_withdrawals"), 1);
    assert_eq!(
        status(f.enqueue("bound", &head, claims.to_str().unwrap())),
        "queued"
    );
    let claimed = f.claim("later", &head);
    assert!(
        claimed.status.success(),
        "{}",
        String::from_utf8_lossy(&claimed.stderr)
    );
    assert_eq!(status(claimed), "claimed");
    let out = Command::new("git")
        .current_dir(&f.repo)
        .args(["rev-parse", "HEAD"])
        .output()
        .unwrap();
    assert_eq!(String::from_utf8(out.stdout).unwrap().trim(), head);
    assert_eq!(f.count("verification_records"), 0);
    assert_eq!(f.count("acceptances"), 0);
    let state: (String, i64) = rusqlite::Connection::open(&f.db)
        .unwrap()
        .query_row(
            "SELECT state,version FROM merge_queue_items WHERE request_id='legacy'",
            [],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .unwrap();
    assert_eq!(state, ("rejected".into(), 2));
}

#[test]
fn queue_cli_refuses_enqueue_plan_without_source() {
    let f = Fixture::new();
    let plan = f.root.join("plan.json");
    std::fs::write(
        &plan,
        r#"{"revision_id":"plan-1","inputs_digest":"sha256:plan","items":[{"package_id":"wp-1","assignee":"worker","claims":[]}]}"#,
    )
    .unwrap();
    rusqlite::Connection::open(&f.db)
        .unwrap()
        .execute_batch("UPDATE grants SET active=0 WHERE permission='ManageScope';")
        .unwrap();
    f.allow_dispatch();
    let denied = f.record_plan(plan.to_str().unwrap());
    assert!(!denied.status.success());
    assert!(String::from_utf8_lossy(&denied.stderr).contains("Denied"));
    rusqlite::Connection::open(&f.db)
        .unwrap()
        .execute_batch(
            "UPDATE grants SET active=1 WHERE permission='ManageScope'; DELETE FROM grants WHERE permission='Dispatch';",
        )
        .unwrap();
    assert_eq!(
        status(f.record_plan(plan.to_str().unwrap())),
        "plan_recorded"
    );
    status(f.run("register", &["--path", f.repo.to_str().unwrap()]));
    let head = f.head();
    f.seed_candidate("rev-1", "wp-1", &head);
    let denied = f.enqueue_plan("planned", &head, "plan-1", "wp-1", "rev-1");
    assert!(!denied.status.success());
    assert!(String::from_utf8_lossy(&denied.stderr).contains("Denied"));
    f.allow_dispatch();
    let denied = f.enqueue_plan("missing", &head, "plan-missing", "wp-1", "rev-1");
    assert!(!denied.status.success());
    assert!(String::from_utf8_lossy(&denied.stderr).contains("NeedPlan"));
    let unknown = f.run(
        "enqueue-plan",
        &[
            "--path",
            f.repo.to_str().unwrap(),
            "--request",
            "planned",
            "--target-ref",
            "refs/heads/main",
            "--base-target",
            &head,
            "--plan",
            "plan-1",
            "--package",
            "wp-1",
            "--candidate-revision",
            "rev-1",
            "--candidate",
            &head,
        ],
    );
    assert!(!unknown.status.success());
    assert!(String::from_utf8_lossy(&unknown.stderr).contains("不支持或重复的参数 --candidate"));
    assert_eq!(f.count("merge_queue_plan_sources"), 0);
    assert_eq!(f.count("merge_queue_items"), 0);
}

#[test]
fn queue_cli_enqueues_from_plan_and_candidate_without_caller_sha() {
    let f = Fixture::new();
    f.allow_dispatch();
    status(f.run("register", &["--path", f.repo.to_str().unwrap()]));
    let plan = f.root.join("plan.json");
    std::fs::write(
        &plan,
        r#"{"revision_id":"plan-1","inputs_digest":"sha256:plan","items":[{"package_id":"wp-1","assignee":"worker","claims":[{"kind":"api-schema","value":"api/v1","attempt":"plan"}]}]}"#,
    )
    .unwrap();
    assert_eq!(
        status(f.record_plan(plan.to_str().unwrap())),
        "plan_recorded"
    );
    let replay = f.record_plan(plan.to_str().unwrap());
    assert_eq!(status(replay), "plan_recorded");
    let head = f.head();
    f.seed_candidate("rev-1", "wp-1", &head);
    let out = f.enqueue_plan("planned", &head, "plan-1", "wp-1", "rev-1");
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    let v: serde_json::Value = serde_json::from_slice(&out.stdout).unwrap();
    assert_eq!(v["status"], "queued");
    assert_eq!(v["state"], "queued");
    assert_eq!(v["version"], 1);
    assert_eq!(v["plan_revision"], "plan-1");
    assert_eq!(v["package_id"], "wp-1");
    assert_eq!(v["candidate_revision"], "rev-1");
    assert_eq!(v["candidate_head"], head);
    assert_eq!(v["git_updated"], false);
    assert_eq!(v["verified"], false);
    assert_eq!(v["accepted"], false);
    let replay = f.enqueue_plan("planned", &head, "plan-1", "wp-1", "rev-1");
    assert_eq!(status(replay), "replay");
    assert_eq!(f.count("merge_queue_plan_sources"), 1);
    let empty = f.root.join("empty.json");
    std::fs::write(&empty, "[]").unwrap();
    assert_eq!(
        status(f.enqueue("caller", &head, empty.to_str().unwrap())),
        "queued"
    );
    let claims = f.root.join("claims.json");
    std::fs::write(
        &claims,
        r#"[{"kind":"api-schema","value":"api/v1","attempt":"caller"}]"#,
    )
    .unwrap();
    let conflict = f.enqueue("other", &head, claims.to_str().unwrap());
    assert!(!conflict.status.success());
    assert!(String::from_utf8_lossy(&conflict.stderr).contains("BOD_MERGE_SHARED_CONFLICT"));
    assert_eq!(f.count("verification_records"), 0);
    assert_eq!(f.count("acceptances"), 0);
}

#[test]
fn queue_cli_refuses_record_verification_before_host_check_or_plan() {
    let f = Fixture::new();
    f.allow_dispatch();
    status(f.run("register", &["--path", f.repo.to_str().unwrap()]));
    let claims = f.root.join("claims.json");
    std::fs::write(&claims, "[]").unwrap();
    let checks = f.root.join("checks.json");
    std::fs::write(
        &checks,
        r#"[{"label":"candidate","argv":["git","cat-file","-e","HEAD:candidate.txt"]},{"label":"target","argv":["git","cat-file","-e","HEAD:target.txt"]}]"#,
    )
    .unwrap();
    let (target, candidate, merged) = f.two_parent_content_merge();
    assert_eq!(
        status(f.enqueue_combo("r", &candidate, &target, claims.to_str().unwrap())),
        "queued"
    );
    let denied = f.record_verification("r", "1", &merged, checks.to_str().unwrap());
    assert!(!denied.status.success());
    assert!(String::from_utf8_lossy(&denied.stderr).contains("NotVerifying"));
    let claimed = f.claim("r", &target);
    assert!(
        claimed.status.success(),
        "{}",
        String::from_utf8_lossy(&claimed.stderr)
    );
    assert_eq!(status(f.inspect("r", "2", &merged)), "inspected");
    assert_eq!(status(f.tree_check("r", "2", &merged)), "tree_checked");
    let denied = f.record_verification("r", "2", &merged, checks.to_str().unwrap());
    assert!(!denied.status.success());
    assert!(String::from_utf8_lossy(&denied.stderr).contains("UnplannedRequest"));
    assert_eq!(
        status(f.host_check("r", "2", &merged, checks.to_str().unwrap())),
        "host_checked"
    );
    let denied = f.record_verification("r", "2", &merged, checks.to_str().unwrap());
    assert!(!denied.status.success());
    assert!(String::from_utf8_lossy(&denied.stderr).contains("UnplannedRequest"));
    assert_eq!(f.count("merge_queue_verifications"), 0);
    assert_eq!(f.count("verification_records"), 0);
    assert_eq!(f.count("acceptances"), 0);
}

#[test]
fn queue_cli_records_merge_verification_without_accepting() {
    let f = Fixture::new();
    f.allow_dispatch();
    status(f.run("register", &["--path", f.repo.to_str().unwrap()]));
    let plan = f.root.join("plan.json");
    std::fs::write(
        &plan,
        r#"{"revision_id":"plan-1","inputs_digest":"sha256:plan","items":[{"package_id":"wp-1","assignee":"worker","claims":[]}]}"#,
    )
    .unwrap();
    assert_eq!(
        status(f.record_plan(plan.to_str().unwrap())),
        "plan_recorded"
    );
    let checks = f.root.join("checks.json");
    std::fs::write(
        &checks,
        r#"[{"label":"candidate","argv":["git","cat-file","-e","HEAD:candidate.txt"]},{"label":"target","argv":["git","cat-file","-e","HEAD:target.txt"]}]"#,
    )
    .unwrap();
    let missing = f.root.join("missing.json");
    std::fs::write(
        &missing,
        r#"[{"label":"missing","argv":["git","cat-file","-e","HEAD:missing.txt"]}]"#,
    )
    .unwrap();
    let (target, candidate, merged) = f.two_parent_content_merge();
    f.seed_candidate_as("rev-1", "wp-1", &candidate, "implementer");
    let out = f.enqueue_plan("r", &target, "plan-1", "wp-1", "rev-1");
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    let claimed = f.claim("r", &target);
    assert!(
        claimed.status.success(),
        "{}",
        String::from_utf8_lossy(&claimed.stderr)
    );
    assert_eq!(status(f.inspect("r", "2", &merged)), "inspected");
    assert_eq!(status(f.tree_check("r", "2", &merged)), "tree_checked");
    let denied = f.record_verification("r", "2", &merged, checks.to_str().unwrap());
    assert!(!denied.status.success());
    assert!(String::from_utf8_lossy(&denied.stderr).contains("NeedHostCheck"));
    assert_eq!(
        status(f.host_check("r", "2", &merged, checks.to_str().unwrap())),
        "host_checked"
    );
    let out = f.record_verification("r", "2", &merged, checks.to_str().unwrap());
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    let v: serde_json::Value = serde_json::from_slice(&out.stdout).unwrap();
    assert_eq!(v["status"], "verification_recorded");
    assert_eq!(v["state"], "verifying");
    assert_eq!(v["version"], 2);
    assert_eq!(v["verified"], true);
    assert_eq!(v["accepted"], false);
    assert_eq!(v["git_updated"], false);
    assert_eq!(v["merge_commit"], merged);
    assert_eq!(
        status(f.record_verification("r", "2", &merged, checks.to_str().unwrap())),
        "verification_recorded"
    );
    let conflict = f.record_verification("r", "2", &merged, missing.to_str().unwrap());
    assert!(!conflict.status.success());
    assert!(String::from_utf8_lossy(&conflict.stderr).contains("HostCheckConflict"));
    assert_eq!(f.count("merge_queue_verifications"), 1);
    assert!(f.count("verification_records") >= 1);
    assert_eq!(f.count("acceptances"), 0);
}

#[test]
fn queue_cli_refuses_record_acceptance_before_verification() {
    let f = Fixture::new();
    f.allow_dispatch();
    f.allow_accept();
    status(f.run("register", &["--path", f.repo.to_str().unwrap()]));
    let claims = f.root.join("claims.json");
    std::fs::write(&claims, "[]").unwrap();
    let checks = f.root.join("checks.json");
    std::fs::write(
        &checks,
        r#"[{"label":"candidate","argv":["git","cat-file","-e","HEAD:candidate.txt"]},{"label":"target","argv":["git","cat-file","-e","HEAD:target.txt"]}]"#,
    )
    .unwrap();
    let (target, candidate, merged) = f.two_parent_content_merge();
    assert_eq!(
        status(f.enqueue_combo("r", &candidate, &target, claims.to_str().unwrap())),
        "queued"
    );
    let denied = f.record_acceptance("r", "1", &merged);
    assert!(!denied.status.success());
    assert!(String::from_utf8_lossy(&denied.stderr).contains("NotVerifying"));
    let claimed = f.claim("r", &target);
    assert!(
        claimed.status.success(),
        "{}",
        String::from_utf8_lossy(&claimed.stderr)
    );
    assert_eq!(status(f.inspect("r", "2", &merged)), "inspected");
    assert_eq!(status(f.tree_check("r", "2", &merged)), "tree_checked");
    assert_eq!(
        status(f.host_check("r", "2", &merged, checks.to_str().unwrap())),
        "host_checked"
    );
    let denied = f.record_acceptance("r", "2", &merged);
    assert!(!denied.status.success());
    assert!(String::from_utf8_lossy(&denied.stderr).contains("NeedVerification"));
    let f2 = Fixture::new();
    f2.allow_dispatch();
    f2.allow_accept();
    status(f2.run("register", &["--path", f2.repo.to_str().unwrap()]));
    let plan = f2.root.join("plan.json");
    std::fs::write(
        &plan,
        r#"{"revision_id":"plan-1","inputs_digest":"sha256:plan","items":[{"package_id":"wp-1","assignee":"worker","claims":[]}]}"#,
    )
    .unwrap();
    assert_eq!(
        status(f2.record_plan(plan.to_str().unwrap())),
        "plan_recorded"
    );
    let checks = f2.root.join("checks.json");
    std::fs::write(
        &checks,
        r#"[{"label":"candidate","argv":["git","cat-file","-e","HEAD:candidate.txt"]},{"label":"target","argv":["git","cat-file","-e","HEAD:target.txt"]}]"#,
    )
    .unwrap();
    let (target, candidate, merged) = f2.two_parent_content_merge();
    f2.seed_candidate_as("rev-1", "wp-1", &candidate, "operator");
    let out = f2.enqueue_plan("r", &target, "plan-1", "wp-1", "rev-1");
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    let claimed = f2.claim("r", &target);
    assert!(
        claimed.status.success(),
        "{}",
        String::from_utf8_lossy(&claimed.stderr)
    );
    assert_eq!(status(f2.inspect("r", "2", &merged)), "inspected");
    assert_eq!(status(f2.tree_check("r", "2", &merged)), "tree_checked");
    assert_eq!(
        status(f2.host_check("r", "2", &merged, checks.to_str().unwrap())),
        "host_checked"
    );
    let out = f2.record_verification("r", "2", &merged, checks.to_str().unwrap());
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    let v: serde_json::Value = serde_json::from_slice(&out.stdout).unwrap();
    assert_eq!(v["verified"], false);
    let denied = f2.record_acceptance("r", "2", &merged);
    assert!(!denied.status.success());
    assert!(String::from_utf8_lossy(&denied.stderr).contains("NeedVerified"));
    assert_eq!(f2.count("acceptances"), 0);
    assert_eq!(f2.count("merge_queue_artifact_acceptances"), 0);
}

#[test]
fn queue_cli_records_merge_acceptance_without_queue_accept() {
    let f = Fixture::new();
    f.allow_dispatch();
    f.allow_accept();
    status(f.run("register", &["--path", f.repo.to_str().unwrap()]));
    let plan = f.root.join("plan.json");
    std::fs::write(
        &plan,
        r#"{"revision_id":"plan-1","inputs_digest":"sha256:plan","items":[{"package_id":"wp-1","assignee":"worker","claims":[]}]}"#,
    )
    .unwrap();
    assert_eq!(
        status(f.record_plan(plan.to_str().unwrap())),
        "plan_recorded"
    );
    let checks = f.root.join("checks.json");
    std::fs::write(
        &checks,
        r#"[{"label":"candidate","argv":["git","cat-file","-e","HEAD:candidate.txt"]},{"label":"target","argv":["git","cat-file","-e","HEAD:target.txt"]}]"#,
    )
    .unwrap();
    let (target, candidate, merged) = f.two_parent_content_merge();
    f.seed_candidate_as("rev-1", "wp-1", &candidate, "implementer");
    let out = f.enqueue_plan("r", &target, "plan-1", "wp-1", "rev-1");
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    let claimed = f.claim("r", &target);
    assert!(
        claimed.status.success(),
        "{}",
        String::from_utf8_lossy(&claimed.stderr)
    );
    assert_eq!(status(f.inspect("r", "2", &merged)), "inspected");
    assert_eq!(status(f.tree_check("r", "2", &merged)), "tree_checked");
    assert_eq!(
        status(f.host_check("r", "2", &merged, checks.to_str().unwrap())),
        "host_checked"
    );
    let out = f.record_verification("r", "2", &merged, checks.to_str().unwrap());
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    let out = f.record_acceptance("r", "2", &merged);
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    let v: serde_json::Value = serde_json::from_slice(&out.stdout).unwrap();
    assert_eq!(v["status"], "acceptance_recorded");
    assert_eq!(v["state"], "verifying");
    assert_eq!(v["version"], 2);
    assert_eq!(v["verified"], true);
    assert_eq!(v["accepted"], true);
    assert_eq!(v["git_updated"], false);
    assert_eq!(v["merge_commit"], merged);
    assert_eq!(
        status(f.record_acceptance("r", "2", &merged)),
        "acceptance_recorded"
    );
    let conflict = f.record_acceptance("r", "2", &target);
    assert!(!conflict.status.success());
    assert!(String::from_utf8_lossy(&conflict.stderr).contains("ArtifactAcceptConflict"));
    assert_eq!(f.count("merge_queue_artifact_acceptances"), 1);
    assert_eq!(f.count("acceptances"), 1);
    assert_eq!(f.count("merge_queue_acceptances"), 0);
}

#[test]
fn queue_cli_refuses_redeem_before_artifact_acceptance() {
    let f = Fixture::new();
    f.allow_dispatch();
    f.allow_accept();
    status(f.run("register", &["--path", f.repo.to_str().unwrap()]));
    let claims = f.root.join("claims.json");
    std::fs::write(&claims, "[]").unwrap();
    let (target, candidate, merged) = f.two_parent_content_merge_kept_target();
    assert_eq!(
        status(f.enqueue_combo("r", &candidate, &target, claims.to_str().unwrap())),
        "queued"
    );
    let denied = f.redeem("r", "1", &merged);
    assert!(!denied.status.success());
    assert!(String::from_utf8_lossy(&denied.stderr).contains("NotVerifying"));
    let claimed = f.claim("r", &target);
    assert!(
        claimed.status.success(),
        "{}",
        String::from_utf8_lossy(&claimed.stderr)
    );
    let denied = f.redeem("r", "2", &merged);
    assert!(!denied.status.success());
    assert!(String::from_utf8_lossy(&denied.stderr).contains("NeedArtifactAcceptance"));
}

#[test]
fn queue_cli_redeems_git_ticket_without_queue_accept() {
    let f = Fixture::new();
    f.allow_dispatch();
    f.allow_accept();
    status(f.run("register", &["--path", f.repo.to_str().unwrap()]));
    let plan = f.root.join("plan.json");
    std::fs::write(
        &plan,
        r#"{"revision_id":"plan-1","inputs_digest":"sha256:plan","items":[{"package_id":"wp-1","assignee":"worker","claims":[]}]}"#,
    )
    .unwrap();
    assert_eq!(
        status(f.record_plan(plan.to_str().unwrap())),
        "plan_recorded"
    );
    let checks = f.root.join("checks.json");
    std::fs::write(
        &checks,
        r#"[{"label":"candidate","argv":["git","cat-file","-e","HEAD:candidate.txt"]},{"label":"target","argv":["git","cat-file","-e","HEAD:target.txt"]}]"#,
    )
    .unwrap();
    let (target, candidate, merged) = f.two_parent_content_merge_kept_target();
    f.seed_candidate_as("rev-1", "wp-1", &candidate, "implementer");
    let out = f.enqueue_plan("r", &target, "plan-1", "wp-1", "rev-1");
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    let claimed = f.claim("r", &target);
    assert!(
        claimed.status.success(),
        "{}",
        String::from_utf8_lossy(&claimed.stderr)
    );
    assert_eq!(status(f.inspect("r", "2", &merged)), "inspected");
    assert_eq!(status(f.tree_check("r", "2", &merged)), "tree_checked");
    assert_eq!(
        status(f.host_check("r", "2", &merged, checks.to_str().unwrap())),
        "host_checked"
    );
    let out = f.record_verification("r", "2", &merged, checks.to_str().unwrap());
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    assert_eq!(
        status(f.record_acceptance("r", "2", &merged)),
        "acceptance_recorded"
    );
    let out = f.redeem("r", "2", &merged);
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    let v: serde_json::Value = serde_json::from_slice(&out.stdout).unwrap();
    assert_eq!(v["status"], "ticket_redeemed");
    assert_eq!(v["state"], "verifying");
    assert_eq!(v["version"], 2);
    assert_eq!(v["verified"], true);
    assert_eq!(v["accepted"], true);
    assert_eq!(v["redeemed"], true);
    assert_eq!(v["git_updated"], false);
    assert_eq!(v["merge_commit"], merged);
    assert_eq!(status(f.redeem("r", "2", &merged)), "ticket_redeemed");
    let conflict = f.redeem("r", "2", &target);
    assert!(!conflict.status.success());
    assert!(String::from_utf8_lossy(&conflict.stderr).contains("TicketRedeemConflict"));
    assert_eq!(f.count("merge_queue_ticket_redemptions"), 1);
    assert_eq!(f.count("merge_queue_acceptances"), 0);
    assert_eq!(f.count("merge_queue_ref_updates"), 0);
}

#[test]
fn queue_cli_two_attempts_share_contract_then_serial_rebuild() {
    let f = Fixture::new();
    f.allow_dispatch();
    f.allow_accept();
    status(f.run("register", &["--path", f.repo.to_str().unwrap()]));
    let (base, candidate_a, merged_a, candidate_b) = f.two_attempts_kept_target();
    let schema = f.root.join("schema.json");
    std::fs::write(
        &schema,
        r#"[{"kind":"api-schema","value":"api/v1","attempt":"attempt-a"}]"#,
    )
    .unwrap();
    let migration = f.root.join("migration.json");
    std::fs::write(
        &migration,
        r#"[{"kind":"migration","value":"036","attempt":"attempt-b"}]"#,
    )
    .unwrap();
    let rival = f.root.join("rival.json");
    std::fs::write(
        &rival,
        r#"[{"kind":"api-schema","value":"api/v1","attempt":"attempt-rival"}]"#,
    )
    .unwrap();
    let checks = f.root.join("checks.json");
    std::fs::write(
        &checks,
        r#"[{"label":"a","argv":["git","cat-file","-e","HEAD:a.txt"]}]"#,
    )
    .unwrap();
    assert_eq!(
        status(f.enqueue_combo("attempt-a", &candidate_a, &base, schema.to_str().unwrap())),
        "queued"
    );
    let conflict = f.enqueue_combo(
        "attempt-rival",
        &candidate_b,
        &base,
        rival.to_str().unwrap(),
    );
    assert!(!conflict.status.success());
    assert!(String::from_utf8_lossy(&conflict.stderr).contains("BOD_MERGE_SHARED_CONFLICT"));
    assert_eq!(
        status(f.enqueue_combo(
            "attempt-b",
            &candidate_b,
            &base,
            migration.to_str().unwrap()
        )),
        "queued"
    );
    let skipped = f.claim("attempt-b", &base);
    assert!(!skipped.status.success());
    assert!(String::from_utf8_lossy(&skipped.stderr).contains("StateConflict"));
    let claimed = f.claim("attempt-a", &base);
    assert!(
        claimed.status.success(),
        "{}",
        String::from_utf8_lossy(&claimed.stderr)
    );
    assert_eq!(status(f.inspect("attempt-a", "2", &merged_a)), "inspected");
    assert_eq!(
        status(f.tree_check("attempt-a", "2", &merged_a)),
        "tree_checked"
    );
    assert_eq!(
        status(f.host_check("attempt-a", "2", &merged_a, checks.to_str().unwrap())),
        "host_checked"
    );
    let updated = f.update_ref("attempt-a", "2", &merged_a);
    assert!(
        updated.status.success(),
        "{}",
        String::from_utf8_lossy(&updated.stderr)
    );
    assert_eq!(status(f.accept("attempt-a", "2", &merged_a)), "accepted");
    let consumed = f.consume("attempt-a", "2", &merged_a);
    assert!(
        consumed.status.success(),
        "{}",
        String::from_utf8_lossy(&consumed.stderr)
    );
    let stale = f.claim("attempt-b", &merged_a);
    assert!(!stale.status.success());
    assert!(String::from_utf8_lossy(&stale.stderr).contains("NeedsRebuild"));
    let rebuilt = f.rebuild("attempt-b", "1", "attempt-b-next");
    assert!(
        rebuilt.status.success(),
        "{}",
        String::from_utf8_lossy(&rebuilt.stderr)
    );
    let v: serde_json::Value = serde_json::from_slice(&rebuilt.stdout).unwrap();
    assert_eq!(v["status"], "rebuilt");
    assert_eq!(v["request_id"], "attempt-b-next");
    let rebuilt_merge = v["merge_commit"].as_str().unwrap().to_string();
    let held = f.enqueue_combo("held", &candidate_b, &merged_a, rival.to_str().unwrap());
    assert!(!held.status.success());
    assert!(String::from_utf8_lossy(&held.stderr).contains("BOD_MERGE_SHARED_CONFLICT"));
    let next = f.claim("attempt-b-next", &merged_a);
    assert!(
        next.status.success(),
        "{}",
        String::from_utf8_lossy(&next.stderr)
    );
    assert_eq!(
        status(f.inspect("attempt-b-next", "2", &rebuilt_merge)),
        "inspected"
    );
    assert_eq!(
        status(f.tree_check("attempt-b-next", "2", &rebuilt_merge)),
        "tree_checked"
    );
    let out = Command::new("git")
        .current_dir(&f.repo)
        .args(["rev-parse", "refs/heads/main"])
        .output()
        .unwrap();
    assert_eq!(String::from_utf8(out.stdout).unwrap().trim(), merged_a);
    let parents = Command::new("git")
        .current_dir(&f.repo)
        .args(["rev-list", "--parents", "-n", "1", &rebuilt_merge])
        .output()
        .unwrap();
    assert_eq!(
        String::from_utf8(parents.stdout).unwrap().trim(),
        format!("{rebuilt_merge} {merged_a} {candidate_b}")
    );
}
