//! Git 提交来源的准入与入库。Git 本身在本模块外读取，这里只复核连接并写入。
use super::repository::{RepositoryCheck, RepositoryCommand, check_observation, valid_scope};
use super::{SqliteStore, StoreError, UnitOfWork};
use crate::authorization::{
    RecordAccess, ScopedRecord, StageAction, StageDecision, StageTarget, access_record,
};
use crate::delivery_source::{
    ImportSourceCommand, SourceRevisionRow, revision_fingerprint, source_revision_id,
};
use crate::git_commit_source::{GitCommitImport, GitCommitSourceError, ResolvedCommit};
use crate::repository_identity::RepositoryObservation;
use crate::store::facts::StageFactsPort;
use rusqlite::params;

impl SqliteStore {
    pub fn admit_git_commit_source(
        &self,
        command: &RepositoryCommand<'_>,
        observation: &RepositoryObservation,
    ) -> Result<(), StoreError> {
        admit(&self.conn, command, observation)
    }

    pub fn persist_git_commit_source(
        &mut self,
        command: &RepositoryCommand<'_>,
        observation: &RepositoryObservation,
        import: &ImportSourceCommand,
        commit: &ResolvedCommit,
        now_ms: i64,
    ) -> Result<GitCommitImport, StoreError> {
        let uow = self.transaction()?;
        match persist(&uow, command, observation, import, commit, now_ms) {
            Ok(value) => {
                uow.commit()?;
                Ok(value)
            }
            Err(err) => {
                drop(uow);
                Err(err)
            }
        }
    }
}

fn admit(
    conn: &rusqlite::Connection,
    command: &RepositoryCommand<'_>,
    observation: &RepositoryObservation,
) -> Result<(), StoreError> {
    if command.repository_id.trim().is_empty() {
        return Err(GitCommitSourceError::EmptyConnection.into());
    }
    if !valid_scope(command) {
        return Err(GitCommitSourceError::InvalidScope.into());
    }
    if !member_may_import(conn, command)? {
        return Err(GitCommitSourceError::Unauthorized.into());
    }
    match check_observation(conn, command.scope, command.repository_id, observation)? {
        RepositoryCheck::Matched => Ok(()),
        RepositoryCheck::NotRegistered => Err(GitCommitSourceError::NotRegistered.into()),
        RepositoryCheck::Revoked => Err(GitCommitSourceError::Revoked.into()),
        RepositoryCheck::ScopeMismatch => Err(GitCommitSourceError::ScopeMismatch.into()),
        RepositoryCheck::IdentityMismatch => Err(GitCommitSourceError::IdentityMismatch.into()),
    }
}

fn member_may_import(
    conn: &rusqlite::Connection,
    command: &RepositoryCommand<'_>,
) -> Result<bool, StoreError> {
    let facts =
        StageFactsPort::new(conn).assemble(command.scope.company_id.as_str(), &command.actor.id)?;
    Ok(matches!(
        access_record(
            &facts,
            command.actor,
            &ScopedRecord::new(command.repository_id, command.scope.clone()),
            StageAction::Submit,
            &StageTarget::new(command.scope.clone(), 1),
            command.at
        ),
        RecordAccess::Allowed(StageDecision::Allowed { .. })
    ))
}

fn persist(
    uow: &UnitOfWork<'_>,
    command: &RepositoryCommand<'_>,
    observation: &RepositoryObservation,
    import: &ImportSourceCommand,
    commit: &ResolvedCommit,
    now_ms: i64,
) -> Result<GitCommitImport, StoreError> {
    admit(uow.conn, command, observation)?;
    let outcome = uow.import_delivery_source(import, now_ms)?;
    let source_id = outcome
        .source_id
        .clone()
        .ok_or(GitCommitSourceError::SourceNotCreated)?;
    let version = format!("{}:{}", commit.object_format, commit.object_id);
    let fingerprint = revision_fingerprint(&version, &commit.content_sha256)?;
    // 与 HTTP 导入共用同一条派生规则（`delivery_source::source_revision_id`）：
    // 各写一份迟早漂移，漂移的表现是「同一来源的两条修订拿到两个 ID」。
    let revision_id = source_revision_id(
        command.scope.company_id.as_str(),
        source_id.as_str(),
        fingerprint.as_str(),
    );
    let appended = uow.append_source_revision(&SourceRevisionRow {
        source_revision_id: revision_id,
        company_id: command.scope.company_id.as_str().into(),
        source_id,
        version,
        digest: commit.content_sha256.clone(),
        content_fingerprint: fingerprint,
        actor_id: command.actor.id.as_str().into(),
        observed_at: command.at.into(),
        observed_at_ms: now_ms,
        recorded_at_ms: now_ms,
    })?;
    let outbound: i64 = uow.conn.query_row(
        "SELECT COUNT(*) FROM outbox_deliveries WHERE company_id = ?1",
        params![command.scope.company_id.as_str()],
        |row| row.get(0),
    )?;
    Ok(GitCommitImport {
        tracking_id: outcome.tracking_id,
        source_id: outcome.source_id,
        source_revision_id: appended.source_revision_id,
        created_tracking: outcome.created_tracking,
        created_source: outcome.created_source,
        replayed: outcome.replayed,
        object_id: commit.object_id.clone(),
        object_format: commit.object_format.clone(),
        content_sha256: commit.content_sha256.clone(),
        outbound,
    })
}
