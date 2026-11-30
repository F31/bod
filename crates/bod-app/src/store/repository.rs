//! P3 本机仓库登记。授权复核、变更与审计在同一短事务内完成。
//! 主体必须由宿主认证提供；本模块不是认证入口，也不执行 Git 或开放生产队列。
use super::{SqliteStore, StoreError, facts::StageFactsPort};
use crate::audit_log::{AuditAction, AuditDecision, AuditEvent};
use crate::authorization::{
    Principal, RecordAccess, ScopedRecord, StageAction, StageDecision, StageTarget, access_record,
};
use crate::domain::Scope;
use crate::repository_identity::RepositoryObservation;
use rusqlite::{OptionalExtension, params};

/// company/project 来自宿主路由上下文；不能从 Agent 自报身份推导。
pub struct RepositoryCommand<'a> {
    pub scope: &'a Scope,
    pub repository_id: &'a str,
    pub actor: &'a Principal,
    pub correlation_id: &'a str,
    pub at: &'a str,
    pub at_ms: i64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RepositoryMutation {
    Registered,
    Replay,
    Revoked,
    Denied,
    InvalidScope,
    IdentityConflict,
    NotRegistered,
    AlreadyRevoked,
}

impl RepositoryMutation {
    fn code(self) -> &'static str {
        match self {
            Self::Registered => "registered",
            Self::Replay => "replay",
            Self::Revoked => "revoked",
            Self::Denied => "denied",
            Self::InvalidScope => "invalid_scope",
            Self::IdentityConflict => "identity_conflict",
            Self::NotRegistered => "not_registered",
            Self::AlreadyRevoked => "already_revoked",
        }
    }
    fn allowed(self) -> bool {
        matches!(self, Self::Registered | Self::Replay | Self::Revoked)
    }
}

/// 当前观察的匹配结果，仅供身份核查；Matched 不是派发或更新 ref 的准入凭据。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RepositoryCheck {
    NotRegistered,
    Revoked,
    ScopeMismatch,
    IdentityMismatch,
    Matched,
}

struct Registration {
    project: String,
    path: String,
    platform: String,
    volume: String,
    file: String,
    revoked: bool,
}

fn read_registration(
    conn: &rusqlite::Connection,
    company: &str,
    repository: &str,
) -> Result<Option<Registration>, StoreError> {
    Ok(conn.query_row("SELECT r.project_id,r.common_dir,r.platform,r.volume_id,r.file_id,EXISTS(SELECT 1 FROM repository_revocations v WHERE v.company_id=r.company_id AND v.repository_id=r.repository_id) FROM repository_registrations r WHERE r.company_id=?1 AND r.repository_id=?2", params![company,repository], |r| Ok(Registration { project:r.get(0)?,path:r.get(1)?,platform:r.get(2)?,volume:r.get(3)?,file:r.get(4)?,revoked:r.get(5)? })).optional()?)
}

fn matches_observation(row: &Registration, observation: &RepositoryObservation) -> bool {
    row.path == observation.common_dir.to_str().unwrap_or("")
        && row.platform == observation.identity.platform
        && row.volume == observation.identity.volume
        && row.file == observation.identity.file
}

pub(super) fn valid_scope(command: &RepositoryCommand<'_>) -> bool {
    !command.scope.company_id.as_str().trim().is_empty()
        && command
            .scope
            .project_id
            .as_ref()
            .is_some_and(|p| !p.as_str().trim().is_empty())
        && command.scope.issue_id.is_none()
        && !command.repository_id.trim().is_empty()
}

pub(super) fn authorized_repository_action(
    conn: &rusqlite::Connection,
    command: &RepositoryCommand<'_>,
    action: StageAction,
) -> Result<bool, StoreError> {
    let facts =
        StageFactsPort::new(conn).assemble(command.scope.company_id.as_str(), &command.actor.id)?;
    Ok(matches!(
        access_record(
            &facts,
            command.actor,
            &ScopedRecord::new(command.repository_id, command.scope.clone()),
            action,
            &StageTarget::new(command.scope.clone(), 1),
            command.at
        ),
        RecordAccess::Allowed(StageDecision::Allowed { .. })
    ))
}

fn audit(
    conn: &rusqlite::Connection,
    command: &RepositoryCommand<'_>,
    action: AuditAction,
    result: RepositoryMutation,
) -> Result<(), StoreError> {
    super::audit::insert_audit_event(
        conn,
        &AuditEvent {
            company_id: command.scope.company_id.as_str().into(),
            correlation_id: command.correlation_id.into(),
            actor: command.actor.id.clone(),
            action,
            scope: command.scope.clone(),
            // 不把本地路径或调用方自由文本抄进审计。
            basis: format!(
                "{}:{}:required_manage_scope:repository_sha256={}",
                action.as_str(),
                result.code(),
                crate::domain::artifact::sha256_hex(command.repository_id.as_bytes()),
            ),
            decision: if result.allowed() {
                AuditDecision::Allowed
            } else {
                AuditDecision::Denied
            },
            reason: (!result.allowed()).then(|| result.code().to_string()),
            decided_at: command.at.into(),
        },
        command.at_ms,
    )?;
    Ok(())
}

impl SqliteStore {
    /// 观察须在事务外取得。固定首次绑定；撤销后不可重用同一 ID 或物理身份。
    /// 观察至提交间的外部路径变化仍须由未来生产执行边界处理。
    pub fn register_repository(
        &mut self,
        command: &RepositoryCommand<'_>,
        observation: &RepositoryObservation,
    ) -> Result<RepositoryMutation, StoreError> {
        let tx = self.transaction()?;
        let result = if !valid_scope(command) || observation.common_dir.to_str().is_none() {
            RepositoryMutation::InvalidScope
        } else if !authorized_repository_action(tx.conn, command, StageAction::ManageScope)? {
            RepositoryMutation::Denied
        } else if let Some(row) = read_registration(
            tx.conn,
            command.scope.company_id.as_str(),
            command.repository_id,
        )? {
            if row.project != command.scope.project_id.as_ref().unwrap().as_str()
                || !matches_observation(&row, observation)
            {
                RepositoryMutation::IdentityConflict
            } else if row.revoked {
                RepositoryMutation::AlreadyRevoked
            } else {
                RepositoryMutation::Replay
            }
        } else {
            let collision: bool = tx.conn.query_row("SELECT EXISTS(SELECT 1 FROM repository_registrations WHERE platform=?1 AND volume_id=?2 AND file_id=?3)", params![observation.identity.platform, observation.identity.volume, observation.identity.file], |r| r.get(0))?;
            if collision {
                RepositoryMutation::IdentityConflict
            } else {
                tx.conn.execute("INSERT INTO repository_registrations(company_id,repository_id,project_id,common_dir,platform,volume_id,file_id,registered_by,registered_at_ms) VALUES(?1,?2,?3,?4,?5,?6,?7,?8,?9)", params![command.scope.company_id.as_str(),command.repository_id,command.scope.project_id.as_ref().unwrap().as_str(),observation.common_dir.to_str().unwrap(),observation.identity.platform,observation.identity.volume,observation.identity.file,command.actor.id.as_str(),command.at_ms])?;
                RepositoryMutation::Registered
            }
        };
        audit(tx.conn, command, AuditAction::RegisterRepository, result)?;
        tx.commit()?;
        Ok(result)
    }

    /// 从当前库重读授权；重放也不能绕过撤权。拒绝无业务写入，但保留拒绝审计。
    pub fn revoke_repository(
        &mut self,
        command: &RepositoryCommand<'_>,
    ) -> Result<RepositoryMutation, StoreError> {
        let tx = self.transaction()?;
        let result = if !valid_scope(command) {
            RepositoryMutation::InvalidScope
        } else if !authorized_repository_action(tx.conn, command, StageAction::ManageScope)? {
            RepositoryMutation::Denied
        } else if let Some(row) = read_registration(
            tx.conn,
            command.scope.company_id.as_str(),
            command.repository_id,
        )? {
            if row.project != command.scope.project_id.as_ref().unwrap().as_str() {
                RepositoryMutation::IdentityConflict
            } else if row.revoked {
                RepositoryMutation::Replay
            } else {
                tx.conn.execute("INSERT INTO repository_revocations(company_id,repository_id,revoked_by,revoked_at_ms) VALUES(?1,?2,?3,?4)", params![command.scope.company_id.as_str(),command.repository_id,command.actor.id.as_str(),command.at_ms])?;
                RepositoryMutation::Revoked
            }
        } else {
            RepositoryMutation::NotRegistered
        };
        audit(tx.conn, command, AuditAction::RevokeRepository, result)?;
        tx.commit()?;
        Ok(result)
    }

    /// 底层只读身份核查。调用方须先授权读取此 scope；结果不含路径或他人绑定详情。
    /// 旧队列没有登记时返回 NotRegistered，不自动补登记或推断权限。
    pub fn check_repository_observation(
        &self,
        scope: &Scope,
        repository: &str,
        observation: &RepositoryObservation,
    ) -> Result<RepositoryCheck, StoreError> {
        check_observation(&self.conn, scope, repository, observation)
    }
}

pub(super) fn check_observation(
    conn: &rusqlite::Connection,
    scope: &Scope,
    repository: &str,
    observation: &RepositoryObservation,
) -> Result<RepositoryCheck, StoreError> {
    let Some(row) = read_registration(conn, scope.company_id.as_str(), repository)? else {
        return Ok(RepositoryCheck::NotRegistered);
    };
    if scope.issue_id.is_some()
        || scope.project_id.as_ref().map(|p| p.as_str()) != Some(row.project.as_str())
    {
        return Ok(RepositoryCheck::ScopeMismatch);
    }
    if row.revoked {
        return Ok(RepositoryCheck::Revoked);
    }
    Ok(if matches_observation(&row, observation) {
        RepositoryCheck::Matched
    } else {
        RepositoryCheck::IdentityMismatch
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::BodConfig;
    use crate::domain::{DomainId, model::PrincipalKind};
    use std::path::{Path, PathBuf};
    use std::sync::atomic::{AtomicU64, Ordering};

    struct Fixture(PathBuf);
    impl Fixture {
        fn new() -> Self {
            static NEXT: AtomicU64 = AtomicU64::new(0);
            let path = std::env::temp_dir().join(format!(
                "bod-registry-{}-{}",
                std::process::id(),
                NEXT.fetch_add(1, Ordering::Relaxed)
            ));
            std::fs::create_dir(&path).unwrap();
            Self(path)
        }
        fn repo(&self, name: &str) -> PathBuf {
            let path = self.0.join(name);
            std::fs::create_dir(&path).unwrap();
            git(&path, &["init", "-q"]);
            git(
                &path,
                &[
                    "-c",
                    "user.name=fixture",
                    "-c",
                    "user.email=fixture@example.test",
                    "commit",
                    "-q",
                    "--allow-empty",
                    "-m",
                    "initial",
                ],
            );
            path
        }
    }
    impl Drop for Fixture {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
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
    fn scope(project: &str) -> Scope {
        Scope {
            company_id: DomainId::new("c"),
            project_id: Some(DomainId::new(project)),
            issue_id: None,
        }
    }
    fn actor() -> Principal {
        Principal {
            id: DomainId::new("u"),
            kind: PrincipalKind::User,
            claimed_roles: Vec::new(),
        }
    }
    fn command<'a>(scope: &'a Scope, actor: &'a Principal, id: &'a str) -> RepositoryCommand<'a> {
        RepositoryCommand {
            scope,
            actor,
            repository_id: id,
            correlation_id: "registry-test",
            at: "2026-11-28T00:00:00Z",
            at_ms: 0,
        }
    }
    fn seed(store: &SqliteStore) {
        store.conn.execute_batch("INSERT INTO project_members(company_id,project_id,principal_id,kind,revision,active,updated_at_ms) VALUES('c','p','u','user',1,1,0),('c','other','u','user',1,1,0); INSERT INTO grants(principal_id,company_id,project_id,permission,revision,active) VALUES('u','c','p','ManageScope',1,1);").unwrap();
    }

    #[test]
    fn common_directory_identity_unifies_worktrees_and_rejects_clones_and_replacement() {
        let fixture = Fixture::new();
        let repo = fixture.repo("repo");
        let linked = fixture.0.join("linked");
        git(
            &repo,
            &[
                "worktree",
                "add",
                "-q",
                "-b",
                "linked",
                linked.to_str().unwrap(),
            ],
        );
        let clone = fixture.0.join("clone");
        git(
            &fixture.0,
            &[
                "clone",
                "-q",
                "--no-hardlinks",
                repo.to_str().unwrap(),
                clone.to_str().unwrap(),
            ],
        );
        let old = RepositoryObservation::capture(&repo).unwrap();
        assert!(old.same_directory_as(&RepositoryObservation::capture(&linked).unwrap()));
        assert!(!old.same_directory_as(&RepositoryObservation::capture(&clone).unwrap()));
        std::fs::rename(repo.join(".git"), repo.join("old-git")).unwrap();
        git(&repo, &["init", "-q"]);
        let new = RepositoryObservation::capture(&repo).unwrap();
        assert_eq!(old.common_directory(), new.common_directory());
        assert!(!old.same_directory_as(&new));
        assert!(RepositoryObservation::capture(&fixture.0.join("missing")).is_err());
    }

    #[test]
    fn registration_survives_reopen_revocation_is_permanent_and_legacy_ids_are_unknown() {
        let fixture = Fixture::new();
        let repo = fixture.repo("repo");
        let db = fixture.0.join("host.sqlite");
        let mut store = SqliteStore::open(&db, &BodConfig::default()).unwrap();
        seed(&store);
        let scope = scope("p");
        let actor = actor();
        let cmd = command(&scope, &actor, "repo");
        let observed = RepositoryObservation::capture(&repo).unwrap();
        assert_eq!(
            store
                .check_repository_observation(&scope, "legacy-id", &observed)
                .unwrap(),
            RepositoryCheck::NotRegistered
        );
        assert_eq!(
            store.register_repository(&cmd, &observed).unwrap(),
            RepositoryMutation::Registered
        );
        assert_eq!(
            store.register_repository(&cmd, &observed).unwrap(),
            RepositoryMutation::Replay
        );
        drop(store);
        drop(observed);
        let mut store = SqliteStore::open(&db, &BodConfig::default()).unwrap();
        let observed = RepositoryObservation::capture(&repo).unwrap();
        assert_eq!(
            store
                .check_repository_observation(&scope, "repo", &observed)
                .unwrap(),
            RepositoryCheck::Matched
        );
        assert_eq!(
            store.revoke_repository(&cmd).unwrap(),
            RepositoryMutation::Revoked
        );
        assert_eq!(
            store.revoke_repository(&cmd).unwrap(),
            RepositoryMutation::Replay
        );
        assert_eq!(
            store.register_repository(&cmd, &observed).unwrap(),
            RepositoryMutation::AlreadyRevoked
        );
        assert_eq!(
            store
                .check_repository_observation(&scope, "repo", &observed)
                .unwrap(),
            RepositoryCheck::Revoked
        );
        assert_eq!(
            store.list_audit_events("c", "registry-test").unwrap().len(),
            5
        );
        drop(store);
        let store = SqliteStore::open(&db, &BodConfig::default()).unwrap();
        assert_eq!(
            store
                .check_repository_observation(&scope, "repo", &observed)
                .unwrap(),
            RepositoryCheck::Revoked
        );
    }

    #[test]
    fn registration_and_revocation_recheck_current_scoped_permission() {
        let fixture = Fixture::new();
        let repo = fixture.repo("repo");
        let observed = RepositoryObservation::capture(&repo).unwrap();
        let mut store = SqliteStore::in_memory(&BodConfig::default()).unwrap();
        seed(&store);
        let actor = actor();
        let wrong = scope("other");
        let right = scope("p");
        assert_eq!(
            store
                .register_repository(&command(&wrong, &actor, "repo"), &observed)
                .unwrap(),
            RepositoryMutation::Denied
        );
        let mut foreign = right.clone();
        foreign.company_id = DomainId::new("foreign");
        assert_eq!(
            store
                .register_repository(&command(&foreign, &actor, "repo"), &observed)
                .unwrap(),
            RepositoryMutation::Denied
        );
        let cmd = command(&right, &actor, "repo");
        assert_eq!(
            store.register_repository(&cmd, &observed).unwrap(),
            RepositoryMutation::Registered
        );
        assert_eq!(
            store
                .check_repository_observation(&wrong, "repo", &observed)
                .unwrap(),
            RepositoryCheck::ScopeMismatch
        );
        store
            .conn
            .execute_batch("UPDATE grants SET active=0;")
            .unwrap();
        assert_eq!(
            store.register_repository(&cmd, &observed).unwrap(),
            RepositoryMutation::Denied
        );
        assert_eq!(
            store.revoke_repository(&cmd).unwrap(),
            RepositoryMutation::Denied
        );
        assert_eq!(
            store
                .check_repository_observation(&right, "repo", &observed)
                .unwrap(),
            RepositoryCheck::Matched
        );
        assert_eq!(
            store
                .count_audit_events("c", AuditDecision::Denied)
                .unwrap(),
            3
        );
    }

    #[test]
    fn binding_cannot_be_reassigned_and_replaced_path_is_rejected() {
        let fixture = Fixture::new();
        let repo = fixture.repo("repo");
        let other = fixture.repo("other");
        let observed = RepositoryObservation::capture(&repo).unwrap();
        let mut store = SqliteStore::in_memory(&BodConfig::default()).unwrap();
        seed(&store);
        let scope = scope("p");
        let actor = actor();
        let cmd = command(&scope, &actor, "repo");
        assert_eq!(
            store.register_repository(&cmd, &observed).unwrap(),
            RepositoryMutation::Registered
        );
        assert_eq!(
            store
                .register_repository(&command(&scope, &actor, "alias"), &observed)
                .unwrap(),
            RepositoryMutation::IdentityConflict
        );
        assert_eq!(
            store
                .register_repository(&cmd, &RepositoryObservation::capture(&other).unwrap())
                .unwrap(),
            RepositoryMutation::IdentityConflict
        );
        std::fs::rename(repo.join(".git"), repo.join("old-git")).unwrap();
        git(&repo, &["init", "-q"]);
        let replacement = RepositoryObservation::capture(&repo).unwrap();
        assert_eq!(
            store
                .check_repository_observation(&scope, "repo", &replacement)
                .unwrap(),
            RepositoryCheck::IdentityMismatch
        );
        assert_eq!(
            store.register_repository(&cmd, &replacement).unwrap(),
            RepositoryMutation::IdentityConflict
        );
        for sql in [
            "UPDATE repository_registrations SET project_id='other'",
            "DELETE FROM repository_registrations",
        ] {
            assert!(store.conn.execute_batch(sql).is_err());
        }
        assert_eq!(
            store.revoke_repository(&cmd).unwrap(),
            RepositoryMutation::Revoked
        );
        for sql in [
            "UPDATE repository_revocations SET revoked_by='other'",
            "DELETE FROM repository_revocations",
        ] {
            assert!(store.conn.execute_batch(sql).is_err());
        }
    }

    #[test]
    fn two_connections_cannot_register_the_same_directory_under_two_ids() {
        let fixture = Fixture::new();
        let repo = fixture.repo("repo");
        let db = fixture.0.join("host.sqlite");
        let store = SqliteStore::open(&db, &BodConfig::default()).unwrap();
        seed(&store);
        drop(store);
        let barrier = std::sync::Arc::new(std::sync::Barrier::new(2));
        let handles: Vec<_> = ["first", "second"]
            .into_iter()
            .map(|id| {
                let db = db.clone();
                let repo = repo.clone();
                let barrier = barrier.clone();
                std::thread::spawn(move || {
                    let mut store = SqliteStore::open(&db, &BodConfig::default()).unwrap();
                    let observed = RepositoryObservation::capture(&repo).unwrap();
                    let scope = scope("p");
                    let actor = actor();
                    barrier.wait();
                    store
                        .register_repository(&command(&scope, &actor, id), &observed)
                        .unwrap()
                })
            })
            .collect();
        let results: Vec<_> = handles.into_iter().map(|t| t.join().unwrap()).collect();
        assert_eq!(
            results
                .iter()
                .filter(|r| **r == RepositoryMutation::Registered)
                .count(),
            1
        );
        assert_eq!(
            results
                .iter()
                .filter(|r| **r == RepositoryMutation::IdentityConflict)
                .count(),
            1
        );
        let store = SqliteStore::open(&db, &BodConfig::default()).unwrap();
        assert_eq!(
            store.list_audit_events("c", "registry-test").unwrap().len(),
            2
        );
    }

    #[test]
    fn audit_failure_rolls_back_registration_and_revocation() {
        let fixture = Fixture::new();
        let repo = fixture.repo("repo");
        let observed = RepositoryObservation::capture(&repo).unwrap();
        let mut store = SqliteStore::in_memory(&BodConfig::default()).unwrap();
        seed(&store);
        let scope = scope("p");
        let actor = actor();
        let mut cmd = command(&scope, &actor, "repo");
        cmd.correlation_id = "token=invalid-audit";
        assert!(store.register_repository(&cmd, &observed).is_err());
        assert_eq!(
            store
                .check_repository_observation(&scope, "repo", &observed)
                .unwrap(),
            RepositoryCheck::NotRegistered
        );
        cmd.correlation_id = "registry-test";
        assert_eq!(
            store.register_repository(&cmd, &observed).unwrap(),
            RepositoryMutation::Registered
        );
        cmd.correlation_id = "token=invalid-audit";
        assert!(store.revoke_repository(&cmd).is_err());
        assert_eq!(
            store
                .check_repository_observation(&scope, "repo", &observed)
                .unwrap(),
            RepositoryCheck::Matched
        );
    }
}
