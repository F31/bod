//! 本地 Git 提交作为首个真实交付来源（resume-scope 2.1）。
//!
//! 连接实例复用 P3 的本机仓库登记：路径只是定位，身份是五元组
//! （公司 + 项目 + 已登记连接 + `git-commit` + Git 读到的完整对象 ID）。
//! Git 在写事务外以受控 argv 只读执行；入库前与入库事务内都按当前授权、
//! 撤销和目录身份复核。调用方声称的 commit / digest 没有入口。

use crate::authorization::Principal;
use crate::delivery_source::ImportSourceCommand;
use crate::domain::Scope;
use crate::domain::artifact::sha256_hex;
use crate::repository_identity::RepositoryObservation;
use crate::store::repository::RepositoryCommand;
use crate::store::{SqliteStore, StoreError};
use std::path::{Path, PathBuf};

pub const OBJECT_TYPE: &str = "git-commit";

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum GitCommitSourceError {
    EmptyConnection,
    InvalidScope,
    Unauthorized,
    NotRegistered,
    Revoked,
    ScopeMismatch,
    IdentityMismatch,
    InvalidRef,
    InvalidRepository(String),
    ObjectMissing,
    NotCommit,
    ReadFailed(String),
    SourceNotCreated,
}

impl GitCommitSourceError {
    pub fn code(&self) -> &'static str {
        match self {
            Self::EmptyConnection => "GIT_SOURCE_EMPTY_CONNECTION",
            Self::InvalidScope => "GIT_SOURCE_INVALID_SCOPE",
            Self::Unauthorized => "GIT_SOURCE_UNAUTHORIZED",
            Self::NotRegistered => "GIT_SOURCE_NOT_REGISTERED",
            Self::Revoked => "GIT_SOURCE_CONNECTION_REVOKED",
            Self::ScopeMismatch => "GIT_SOURCE_SCOPE_MISMATCH",
            Self::IdentityMismatch => "GIT_SOURCE_IDENTITY_MISMATCH",
            Self::InvalidRef => "GIT_SOURCE_INVALID_REF",
            Self::InvalidRepository(_) => "GIT_SOURCE_INVALID_REPOSITORY",
            Self::ObjectMissing => "GIT_SOURCE_OBJECT_MISSING",
            Self::NotCommit => "GIT_SOURCE_NOT_COMMIT",
            Self::ReadFailed(_) => "GIT_SOURCE_READ_FAILED",
            Self::SourceNotCreated => "GIT_SOURCE_NOT_CREATED",
        }
    }

    pub fn explain(&self) -> String {
        match self {
            Self::EmptyConnection => "Git 来源必须指定已登记的连接实例".into(),
            Self::InvalidScope => "Git 来源的公司、项目或连接标识不成立".into(),
            Self::Unauthorized => "当前主体不是该项目成员，不能导入 Git 提交".into(),
            Self::NotRegistered => "连接实例尚未登记，不能从该仓库导入".into(),
            Self::Revoked => "连接实例已撤销，旧身份不得再指向仓库".into(),
            Self::ScopeMismatch => "连接实例不属于这个项目".into(),
            Self::IdentityMismatch => "仓库目录身份与登记不一致：不得把旧连接指向另一仓库".into(),
            Self::InvalidRef => "引用名不是可解析的定位（空、过长、控制字符或前导破折号）".into(),
            Self::InvalidRepository(detail) => format!("路径不是可读取的 Git 仓库：{detail}"),
            Self::ObjectMissing => "引用未能解析到仓库里已有的提交对象".into(),
            Self::NotCommit => "解析结果不是提交对象（树、标签或 blob 不能当来源身份）".into(),
            Self::ReadFailed(detail) => format!("读取 Git 对象失败：{detail}"),
            Self::SourceNotCreated => "导入没有产生来源身份，Git 提交不得停在候选".into(),
        }
    }
}

impl std::fmt::Display for GitCommitSourceError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.explain())
    }
}

impl std::error::Error for GitCommitSourceError {}

#[derive(Debug, Clone)]
pub struct GitCommitImportRequest {
    pub company_id: String,
    pub project_id: String,
    pub connection_id: String,
    pub path: PathBuf,
    pub git_ref: String,
    pub idempotency_key: String,
    pub title: String,
    pub requirement: String,
    pub owner_id: String,
    pub actor: Principal,
    pub correlation_id: String,
    pub decided_at: String,
}

impl GitCommitImportRequest {
    fn scope(&self) -> Scope {
        Scope {
            company_id: crate::domain::DomainId::new(self.company_id.as_str()),
            project_id: Some(crate::domain::DomainId::new(self.project_id.as_str())),
            issue_id: None,
        }
    }

    pub(crate) fn import_command(&self, commit: &ResolvedCommit) -> ImportSourceCommand {
        let title = if self.title.trim().is_empty() {
            format!("git-commit {}", commit.object_id)
        } else {
            self.title.clone()
        };
        ImportSourceCommand {
            idempotency_key: self.idempotency_key.clone(),
            company_id: self.company_id.clone(),
            project_id: self.project_id.clone(),
            connection_id: self.connection_id.clone(),
            object_type: Some(OBJECT_TYPE.into()),
            provider_object_id: Some(commit.object_id.clone()),
            locator: self.git_ref.clone(),
            title,
            requirement: self.requirement.clone(),
            owner_id: if self.owner_id.trim().is_empty() {
                self.actor.id.as_str().to_string()
            } else {
                self.owner_id.clone()
            },
            // git 导入只登记来源与跟踪项：目标由调用方另行关联（P8 3.4 的 `links`）。
            targets: Vec::new(),
            source_revision: None,
            new_tracking_id: String::new(),
            new_source_id: String::new(),
            new_candidate_id: String::new(),
            imported_by: self.actor.id.as_str().to_string(),
            correlation_id: self.correlation_id.clone(),
            decided_at: self.decided_at.clone(),
        }
        .with_derived_ids()
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ResolvedCommit {
    pub object_id: String,
    pub object_format: String,
    pub content_sha256: String,
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
pub struct GitCommitImport {
    pub tracking_id: Option<String>,
    pub source_id: Option<String>,
    pub source_revision_id: String,
    pub created_tracking: bool,
    pub created_source: bool,
    pub replayed: bool,
    pub object_id: String,
    pub object_format: String,
    pub content_sha256: String,
    pub outbound: i64,
}

/// 读 Git、复核连接、写入来源身份与修订。Git 不在写事务内执行。
pub fn import_git_commit(
    store: &mut SqliteStore,
    request: &GitCommitImportRequest,
    now_ms: i64,
) -> Result<GitCommitImport, StoreError> {
    let scope = request.scope();
    let command = RepositoryCommand {
        scope: &scope,
        repository_id: request.connection_id.as_str(),
        actor: &request.actor,
        correlation_id: request.correlation_id.as_str(),
        at: request.decided_at.as_str(),
        at_ms: now_ms,
    };
    let observation = RepositoryObservation::capture(&request.path)
        .map_err(|err| GitCommitSourceError::InvalidRepository(err.to_string()))?;
    store.admit_git_commit_source(&command, &observation)?;
    let commit = resolve_commit(&request.path, &request.git_ref)?;
    let import = request.import_command(&commit);
    store.persist_git_commit_source(&command, &observation, &import, &commit, now_ms)
}

pub fn resolve_commit(repo: &Path, git_ref: &str) -> Result<ResolvedCommit, GitCommitSourceError> {
    validate_ref(git_ref)?;
    let object_id = match git_text(
        repo,
        &["rev-parse", "--verify", "--end-of-options", git_ref],
    ) {
        Ok(text) => text,
        Err(GitCommitSourceError::InvalidRepository(_)) => {
            return Err(GitCommitSourceError::InvalidRepository(
                "rev-parse 时仓库不可读".into(),
            ));
        }
        Err(_) => return Err(GitCommitSourceError::ObjectMissing),
    };
    let object_id = object_id.trim();
    if !is_object_id(object_id) {
        return Err(GitCommitSourceError::ReadFailed(format!(
            "rev-parse 没有返回完整对象 ID：{object_id}"
        )));
    }
    let kind = match git_text(repo, &["cat-file", "-t", object_id]) {
        Ok(text) => text,
        Err(GitCommitSourceError::InvalidRepository(_)) => {
            return Err(GitCommitSourceError::InvalidRepository(
                "cat-file 时仓库不可读".into(),
            ));
        }
        Err(_) => return Err(GitCommitSourceError::ObjectMissing),
    };
    if kind.trim() != "commit" {
        return Err(GitCommitSourceError::NotCommit);
    }
    let body = git_bytes(repo, &["cat-file", "commit", object_id])?;
    let mut encoded = format!("commit {}\0", body.len()).into_bytes();
    encoded.extend_from_slice(&body);
    Ok(ResolvedCommit {
        object_id: object_id.to_string(),
        object_format: detect_object_format(repo, object_id),
        content_sha256: sha256_hex(&encoded),
    })
}

fn validate_ref(value: &str) -> Result<(), GitCommitSourceError> {
    let value = value.trim();
    if value.is_empty() || value.len() > 256 || value.starts_with('-') {
        return Err(GitCommitSourceError::InvalidRef);
    }
    if value
        .bytes()
        .any(|byte| byte == 0 || byte == b'\n' || byte == b'\r')
    {
        return Err(GitCommitSourceError::InvalidRef);
    }
    Ok(())
}

fn is_object_id(value: &str) -> bool {
    matches!(value.len(), 40 | 64) && value.bytes().all(|byte| byte.is_ascii_hexdigit())
}

fn detect_object_format(repo: &Path, object_id: &str) -> String {
    git_text(repo, &["rev-parse", "--show-object-format"])
        .ok()
        .map(|text| text.trim().to_ascii_lowercase())
        .filter(|text| text == "sha1" || text == "sha256")
        .unwrap_or_else(|| {
            if object_id.len() == 64 {
                "sha256".into()
            } else {
                "sha1".into()
            }
        })
}

fn git_text(repo: &Path, args: &[&str]) -> Result<String, GitCommitSourceError> {
    String::from_utf8(git_bytes(repo, args)?)
        .map_err(|err| GitCommitSourceError::ReadFailed(err.to_string()))
}

fn git_bytes(repo: &Path, args: &[&str]) -> Result<Vec<u8>, GitCommitSourceError> {
    let output = crate::merge_queue::read_only_git(repo)
        .args(args)
        .output()
        .map_err(|err| GitCommitSourceError::ReadFailed(err.to_string()))?;
    if output.status.success() {
        return Ok(output.stdout);
    }
    let stderr = String::from_utf8_lossy(&output.stderr);
    Err(classify_git_failure(&stderr))
}

fn classify_git_failure(stderr: &str) -> GitCommitSourceError {
    let lower = stderr.to_ascii_lowercase();
    if lower.contains("not a git repository")
        || lower.contains("expected this directory")
        || lower.contains("not a valid object directory")
    {
        GitCommitSourceError::InvalidRepository(stderr.trim().into())
    } else if lower.contains("not a valid object name")
        || lower.contains("needed a single revision")
        || lower.contains("unknown revision")
        || lower.contains("bad revision")
        || lower.contains("ambiguous argument")
        || lower.contains("exists but is not")
        || lower.contains("could not parse object")
        || lower.contains("did not match any")
    {
        if lower.contains("not a commit") || lower.contains("^{commit}") {
            GitCommitSourceError::NotCommit
        } else {
            GitCommitSourceError::ObjectMissing
        }
    } else {
        GitCommitSourceError::ReadFailed(stderr.trim().into())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::BodConfig;
    use crate::domain::model::PrincipalKind;
    use crate::domain::{DomainId, Scope};
    use crate::store::repository::{RepositoryCommand, RepositoryMutation};
    use std::path::{Path, PathBuf};
    use std::sync::atomic::{AtomicU64, Ordering};

    struct Fixture {
        root: PathBuf,
        db: PathBuf,
    }

    impl Fixture {
        fn new() -> Self {
            static NEXT: AtomicU64 = AtomicU64::new(0);
            let root = std::env::temp_dir().join(format!(
                "bod-git-source-{}-{}",
                std::process::id(),
                NEXT.fetch_add(1, Ordering::Relaxed)
            ));
            std::fs::create_dir(&root).unwrap();
            let db = root.join("host.sqlite");
            drop(SqliteStore::open(&db, &BodConfig::default()).unwrap());
            Self { root, db }
        }

        fn repo(&self, name: &str) -> PathBuf {
            let path = self.root.join(name);
            std::fs::create_dir(&path).unwrap();
            git(&path, &["init", "-q"]);
            commit(&path, "initial");
            path
        }

        fn seed(&self, project: &str, manage: bool) {
            let conn = rusqlite::Connection::open(&self.db).unwrap();
            conn.execute_batch(&format!(
                "INSERT INTO project_members(company_id,project_id,principal_id,kind,revision,active,updated_at_ms) \
                 VALUES('c','{project}','operator','user',1,1,0);"
            ))
            .unwrap();
            if manage {
                conn.execute_batch(&format!(
                    "INSERT INTO grants(principal_id,company_id,project_id,permission,revision,active) \
                     VALUES('operator','c','{project}','ManageScope',1,1);"
                ))
                .unwrap();
            }
        }

        fn open(&self) -> SqliteStore {
            SqliteStore::open(&self.db, &BodConfig::default()).unwrap()
        }

        fn count(&self, table: &str) -> i64 {
            rusqlite::Connection::open(&self.db)
                .unwrap()
                .query_row(&format!("SELECT COUNT(*) FROM {table}"), [], |row| {
                    row.get(0)
                })
                .unwrap()
        }

        fn deactivate_member(&self) {
            rusqlite::Connection::open(&self.db)
                .unwrap()
                .execute(
                    "UPDATE project_members SET active = 0 WHERE principal_id = 'operator'",
                    [],
                )
                .unwrap();
        }
    }

    impl Drop for Fixture {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.root);
        }
    }

    fn git(path: &Path, args: &[&str]) {
        let output = crate::merge_queue::scoped_git(path)
            .args(args)
            .output()
            .unwrap();
        assert!(
            output.status.success(),
            "{}",
            String::from_utf8_lossy(&output.stderr)
        );
    }

    fn commit(path: &Path, message: &str) -> String {
        git(
            path,
            &[
                "-c",
                "user.name=fixture",
                "-c",
                "user.email=fixture@example.test",
                "commit",
                "--allow-empty",
                "-qm",
                message,
            ],
        );
        let output = crate::merge_queue::read_only_git(path)
            .args(["rev-parse", "HEAD"])
            .output()
            .unwrap();
        assert!(output.status.success());
        String::from_utf8(output.stdout).unwrap().trim().into()
    }

    fn actor() -> Principal {
        Principal {
            id: DomainId::new("operator"),
            kind: PrincipalKind::User,
            claimed_roles: Vec::new(),
        }
    }

    fn scope(project: &str) -> Scope {
        Scope {
            company_id: DomainId::new("c"),
            project_id: Some(DomainId::new(project)),
            issue_id: None,
        }
    }

    fn register(store: &mut SqliteStore, project: &str, repo_id: &str, path: &Path) {
        let actor = actor();
        let scope = scope(project);
        let command = RepositoryCommand {
            scope: &scope,
            repository_id: repo_id,
            actor: &actor,
            correlation_id: "corr",
            at: "2026-11-27T00:00:00Z",
            at_ms: 1,
        };
        let observation = RepositoryObservation::capture(path).unwrap();
        let result = store.register_repository(&command, &observation).unwrap();
        assert!(matches!(
            result,
            RepositoryMutation::Registered | RepositoryMutation::Replay
        ));
    }

    fn request(
        project: &str,
        connection: &str,
        path: &Path,
        git_ref: &str,
        key: &str,
    ) -> GitCommitImportRequest {
        GitCommitImportRequest {
            company_id: "c".into(),
            project_id: project.into(),
            connection_id: connection.into(),
            path: path.to_path_buf(),
            git_ref: git_ref.into(),
            idempotency_key: key.into(),
            title: String::new(),
            requirement: "fix login".into(),
            owner_id: String::new(),
            actor: actor(),
            correlation_id: format!("corr-{key}"),
            decided_at: "2026-11-27T00:00:00Z".into(),
        }
    }

    #[test]
    fn import_records_git_commit_identity_without_claiming_sha1_is_sha256() {
        let fx = Fixture::new();
        let repo = fx.repo("one");
        fx.seed("p", true);
        let mut store = fx.open();
        register(&mut store, "p", "conn-a", &repo);
        let imported = import_git_commit(
            &mut store,
            &request("p", "conn-a", &repo, "HEAD", "k-1"),
            10,
        )
        .unwrap();
        assert_eq!(imported.object_format, "sha1");
        assert_eq!(imported.object_id.len(), 40);
        assert_eq!(imported.content_sha256.len(), 64);
        assert_ne!(imported.content_sha256, imported.object_id);
        assert_eq!(imported.outbound, 0);
        assert!(imported.created_source);
        let source_id = imported.source_id.clone().unwrap();
        let row = store.get_source("c", &source_id).unwrap().unwrap();
        assert_eq!(row.connection_id, "conn-a");
        assert_eq!(row.object_type, OBJECT_TYPE);
        assert_eq!(row.provider_object_id, imported.object_id);
        let revisions = store.list_source_revisions("c", &source_id).unwrap();
        assert_eq!(revisions.len(), 1);
        assert!(revisions[0].version.starts_with("sha1:"));
        assert_eq!(revisions[0].digest, imported.content_sha256);
    }

    #[test]
    fn duplicate_import_of_same_commit_returns_existing_relation() {
        let fx = Fixture::new();
        let repo = fx.repo("dup");
        fx.seed("p", true);
        let mut store = fx.open();
        register(&mut store, "p", "conn-a", &repo);
        let first = import_git_commit(
            &mut store,
            &request("p", "conn-a", &repo, "HEAD", "k-1"),
            10,
        )
        .unwrap();
        let second = import_git_commit(
            &mut store,
            &request("p", "conn-a", &repo, "HEAD", "k-2"),
            20,
        )
        .unwrap();
        assert_eq!(first.source_id, second.source_id);
        assert_eq!(first.tracking_id, second.tracking_id);
        assert!(first.created_source);
        assert!(!second.created_source);
        assert_eq!(second.outbound, 0);
    }

    #[test]
    fn ref_advance_creates_a_new_source_identity() {
        let fx = Fixture::new();
        let repo = fx.repo("adv");
        fx.seed("p", true);
        let mut store = fx.open();
        register(&mut store, "p", "conn-a", &repo);
        let first = import_git_commit(
            &mut store,
            &request("p", "conn-a", &repo, "HEAD", "k-1"),
            10,
        )
        .unwrap();
        let next = commit(&repo, "second");
        let second = import_git_commit(
            &mut store,
            &request("p", "conn-a", &repo, "HEAD", "k-2"),
            20,
        )
        .unwrap();
        assert_ne!(first.object_id, second.object_id);
        assert_eq!(second.object_id, next);
        assert_ne!(first.source_id, second.source_id);
    }

    #[test]
    fn same_commit_in_two_repositories_does_not_merge() {
        let fx = Fixture::new();
        let first_repo = fx.repo("a");
        let clone = fx.root.join("b");
        git(
            &fx.root,
            &[
                "clone",
                "-q",
                first_repo.to_str().unwrap(),
                clone.to_str().unwrap(),
            ],
        );
        fx.seed("p", true);
        let mut store = fx.open();
        register(&mut store, "p", "conn-a", &first_repo);
        register(&mut store, "p", "conn-b", &clone);
        let left = import_git_commit(
            &mut store,
            &request("p", "conn-a", &first_repo, "HEAD", "k-a"),
            10,
        )
        .unwrap();
        let right = import_git_commit(
            &mut store,
            &request("p", "conn-b", &clone, "HEAD", "k-b"),
            20,
        )
        .unwrap();
        assert_eq!(left.object_id, right.object_id);
        assert_ne!(left.source_id, right.source_id);
    }

    #[test]
    fn missing_object_does_not_write() {
        let fx = Fixture::new();
        let repo = fx.repo("miss");
        fx.seed("p", true);
        let mut store = fx.open();
        register(&mut store, "p", "conn-a", &repo);
        let err = import_git_commit(
            &mut store,
            &request(
                "p",
                "conn-a",
                &repo,
                "0123456789abcdef0123456789abcdef01234567",
                "k-miss",
            ),
            10,
        )
        .unwrap_err();
        assert_eq!(err.as_code(), Some("GIT_SOURCE_OBJECT_MISSING"));
        drop(store);
        assert_eq!(fx.count("delivery_sources"), 0);
    }

    #[test]
    fn revoked_connection_is_refused_and_writes_nothing() {
        let fx = Fixture::new();
        let repo = fx.repo("rev");
        fx.seed("p", true);
        let mut store = fx.open();
        register(&mut store, "p", "conn-a", &repo);
        let actor = actor();
        let scope = scope("p");
        let command = RepositoryCommand {
            scope: &scope,
            repository_id: "conn-a",
            actor: &actor,
            correlation_id: "corr-rev",
            at: "2026-11-27T00:00:00Z",
            at_ms: 5,
        };
        assert_eq!(
            store.revoke_repository(&command).unwrap(),
            RepositoryMutation::Revoked
        );
        let err = import_git_commit(
            &mut store,
            &request("p", "conn-a", &repo, "HEAD", "k-1"),
            10,
        )
        .unwrap_err();
        assert_eq!(err.as_code(), Some("GIT_SOURCE_CONNECTION_REVOKED"));
        drop(store);
        assert_eq!(fx.count("delivery_sources"), 0);
    }

    #[test]
    fn unauthorized_member_is_refused_before_git_write() {
        let fx = Fixture::new();
        let repo = fx.repo("unauth");
        fx.seed("p", true);
        let mut store = fx.open();
        register(&mut store, "p", "conn-a", &repo);
        drop(store);
        fx.deactivate_member();
        let mut store = fx.open();
        let err = import_git_commit(
            &mut store,
            &request("p", "conn-a", &repo, "HEAD", "k-1"),
            10,
        )
        .unwrap_err();
        assert_eq!(err.as_code(), Some("GIT_SOURCE_UNAUTHORIZED"));
        drop(store);
        assert_eq!(fx.count("delivery_sources"), 0);
    }

    #[test]
    fn revoke_after_read_still_blocks_the_write_transaction() {
        let fx = Fixture::new();
        let repo = fx.repo("race");
        fx.seed("p", true);
        let mut store = fx.open();
        register(&mut store, "p", "conn-a", &repo);
        let actor = actor();
        let scope = scope("p");
        let command = RepositoryCommand {
            scope: &scope,
            repository_id: "conn-a",
            actor: &actor,
            correlation_id: "corr",
            at: "2026-11-27T00:00:00Z",
            at_ms: 1,
        };
        let observation = RepositoryObservation::capture(&repo).unwrap();
        store
            .admit_git_commit_source(&command, &observation)
            .unwrap();
        let commit = resolve_commit(&repo, "HEAD").unwrap();
        assert_eq!(
            store
                .revoke_repository(&RepositoryCommand {
                    scope: command.scope,
                    repository_id: command.repository_id,
                    actor: command.actor,
                    correlation_id: command.correlation_id,
                    at: command.at,
                    at_ms: 2,
                })
                .unwrap(),
            RepositoryMutation::Revoked
        );
        let import = request("p", "conn-a", &repo, "HEAD", "k-1").import_command(&commit);
        let err = store
            .persist_git_commit_source(&command, &observation, &import, &commit, 10)
            .unwrap_err();
        assert_eq!(err.as_code(), Some("GIT_SOURCE_CONNECTION_REVOKED"));
        drop(store);
        assert_eq!(fx.count("delivery_sources"), 0);
    }

    #[test]
    fn import_creates_zero_outbound_actions() {
        let fx = Fixture::new();
        let repo = fx.repo("out");
        fx.seed("p", true);
        let mut store = fx.open();
        register(&mut store, "p", "conn-a", &repo);
        let imported = import_git_commit(
            &mut store,
            &request("p", "conn-a", &repo, "HEAD", "k-1"),
            10,
        )
        .unwrap();
        assert_eq!(imported.outbound, 0);
        drop(store);
        assert_eq!(fx.count("outbox_deliveries"), 0);
    }

    #[test]
    fn non_commit_object_is_refused() {
        let fx = Fixture::new();
        let repo = fx.repo("blob");
        let mut child = crate::merge_queue::scoped_git(&repo)
            .args(["hash-object", "-w", "--stdin"])
            .stdin(std::process::Stdio::piped())
            .stdout(std::process::Stdio::piped())
            .stderr(std::process::Stdio::piped())
            .spawn()
            .unwrap();
        {
            use std::io::Write;
            child
                .stdin
                .as_mut()
                .unwrap()
                .write_all(b"not a commit")
                .unwrap();
        }
        let done = child.wait_with_output().unwrap();
        assert!(done.status.success());
        let blob = String::from_utf8(done.stdout).unwrap().trim().to_string();
        let err = resolve_commit(&repo, &blob).unwrap_err();
        assert_eq!(err.code(), "GIT_SOURCE_NOT_COMMIT");
    }
}
