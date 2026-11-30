//! 项目成员的库侧写入（切片 1 / 2.1）。
//!
//! 本模块是 `project_members` 的**生产写入者**：登记与停用都走这里，
//! 测试夹具直写 SQL 不得冒充这条路径。判定在 `membership::apply`
//! （`ManageScope`），这里只在已经放行之后落行、写审计、停用时追加撤权修订。
//! 审计与业务同 SAVEPOINT：审计拒收则 `ROLLBACK TO`，Unchanged / AlreadyInactive
//! 不写第二行（切片 1 / 2.4）。
//!
//! 停用沿用 `020_stage_facts.sql` 的口径：置 `active = 0`、不删除，
//! 并往 `authorization_revocations` 追加一行，让下一轮 `StageFacts`
//! 既看不到成员、也能读到新的 `revoked_at_revision`。范围是**一个项目**，
//! 不走 `revoke_authorization` 的公司级四清。

use rusqlite::{OptionalExtension, params};

use super::{StoreError, UnitOfWork};
use crate::audit_log::{AuditAction, AuditEvent};
use crate::authorization::PrincipalKind;
use crate::domain::{DomainId, Scope};
use crate::membership::{MembershipCommand, MembershipOutcome};

impl<'a> UnitOfWork<'a> {
    pub(crate) fn register_project_member(
        &mut self,
        command: &MembershipCommand<'_>,
    ) -> Result<MembershipOutcome, StoreError> {
        self.conn
            .execute_batch("SAVEPOINT register_project_member")?;
        let outcome = (|| -> Result<MembershipOutcome, StoreError> {
            let existing: Option<(i64, i64)> = self
                .conn
                .query_row(
                    "SELECT active, revision FROM project_members
                     WHERE company_id = ?1 AND project_id = ?2 AND principal_id = ?3",
                    params![command.company_id, command.project_id, command.principal_id],
                    |row| Ok((row.get(0)?, row.get(1)?)),
                )
                .optional()?;

            match existing {
                Some((1, _)) => Ok(MembershipOutcome::Unchanged),
                Some((0, revision)) => {
                    let next = revision.checked_add(1).ok_or(StoreError::Sql(
                        rusqlite::Error::IntegralValueOutOfRange(0, revision),
                    ))?;
                    self.conn.execute(
                        "UPDATE project_members
                         SET active = 1, kind = ?4, revision = ?5, updated_at_ms = ?6
                         WHERE company_id = ?1 AND project_id = ?2 AND principal_id = ?3",
                        params![
                            command.company_id,
                            command.project_id,
                            command.principal_id,
                            kind_sql(command.principal_kind),
                            next,
                            command.now_ms
                        ],
                    )?;
                    self.append_member_audit(command, AuditAction::RegisterProjectMember)?;
                    Ok(MembershipOutcome::Reactivated {
                        revision: u64::try_from(next).map_err(|_| {
                            StoreError::Sql(rusqlite::Error::IntegralValueOutOfRange(0, next))
                        })?,
                    })
                }
                Some(_) => Err(StoreError::Sql(rusqlite::Error::FromSqlConversionFailure(
                    0,
                    rusqlite::types::Type::Integer,
                    Box::new(std::io::Error::new(
                        std::io::ErrorKind::InvalidData,
                        "project_members.active 出现表外取值",
                    )),
                ))),
                None => {
                    self.conn.execute(
                        "INSERT INTO project_members (
                             company_id, project_id, principal_id, kind, revision, active, updated_at_ms
                         ) VALUES (?1, ?2, ?3, ?4, 1, 1, ?5)",
                        params![
                            command.company_id,
                            command.project_id,
                            command.principal_id,
                            kind_sql(command.principal_kind),
                            command.now_ms
                        ],
                    )?;
                    self.append_member_audit(command, AuditAction::RegisterProjectMember)?;
                    Ok(MembershipOutcome::Registered { revision: 1 })
                }
            }
        })();
        finish_savepoint(self, "register_project_member", outcome)
    }

    pub(crate) fn deactivate_project_member(
        &mut self,
        command: &MembershipCommand<'_>,
    ) -> Result<MembershipOutcome, StoreError> {
        self.conn
            .execute_batch("SAVEPOINT deactivate_project_member")?;
        let outcome = (|| -> Result<MembershipOutcome, StoreError> {
            let disabled = self.conn.execute(
                "UPDATE project_members SET active = 0, updated_at_ms = ?4
                 WHERE company_id = ?1 AND project_id = ?2 AND principal_id = ?3 AND active = 1",
                params![
                    command.company_id,
                    command.project_id,
                    command.principal_id,
                    command.now_ms
                ],
            )?;
            if disabled == 0 {
                return Ok(MembershipOutcome::AlreadyInactive);
            }

            let next_revision: i64 = self.conn.query_row(
                "SELECT COALESCE(MAX(revision), 0) + 1 FROM authorization_revocations
                 WHERE company_id = ?1",
                params![command.company_id],
                |row| row.get(0),
            )?;
            let revision = u64::try_from(next_revision).map_err(|_| {
                StoreError::Sql(rusqlite::Error::IntegralValueOutOfRange(0, next_revision))
            })?;
            self.conn.execute(
                "INSERT INTO authorization_revocations (
                    company_id, revision, principal_id, revoked_at_ms, reason
                 ) VALUES (?1, ?2, ?3, ?4, ?5)",
                params![
                    command.company_id,
                    next_revision,
                    command.principal_id,
                    command.now_ms,
                    "project_member_inactive",
                ],
            )?;
            self.append_member_audit(command, AuditAction::DeactivateProjectMember)?;
            Ok(MembershipOutcome::Deactivated {
                revocation_revision: revision,
            })
        })();
        finish_savepoint(self, "deactivate_project_member", outcome)
    }

    fn append_member_audit(
        &self,
        command: &MembershipCommand<'_>,
        action: AuditAction,
    ) -> Result<(), StoreError> {
        let event = AuditEvent::for_write(
            command.company_id,
            command.correlation_id,
            command.actor.id.clone(),
            action,
            Scope {
                company_id: DomainId::new(command.company_id),
                project_id: Some(DomainId::new(command.project_id)),
                issue_id: None,
            },
            "project_member",
            command.decided_at,
        )
        .map_err(StoreError::Audit)?;
        self.append_audit_event(&event, command.now_ms)?;
        Ok(())
    }
}

fn kind_sql(kind: PrincipalKind) -> &'static str {
    match kind {
        PrincipalKind::User => "user",
        PrincipalKind::Agent => "agent",
    }
}

fn finish_savepoint<T>(
    uow: &mut UnitOfWork<'_>,
    name: &str,
    outcome: Result<T, StoreError>,
) -> Result<T, StoreError> {
    match outcome {
        Ok(value) => {
            uow.conn.execute_batch(&format!("RELEASE {name}"))?;
            Ok(value)
        }
        Err(err) => {
            let _ = uow
                .conn
                .execute_batch(&format!("ROLLBACK TO {name}; RELEASE {name}"));
            Err(err)
        }
    }
}
