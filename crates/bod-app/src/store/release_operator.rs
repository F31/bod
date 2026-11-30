//! 发布操作人的库侧写入（切片 1 / 2.2）。
//!
//! 本模块是 `release_operators` 的**生产写入者**：登记与停用都走这里，
//! 测试夹具直写 SQL 不得冒充这条路径。判定在 `release_operator::apply`
//! （公司范围 `ManageScope`），这里只在已经放行之后落行、写审计、
//! 停用时追加撤权修订。
//!
//! 停用沿用 `020_stage_facts.sql` 的口径：置 `active = 0`、不删除，
//! 并往 `authorization_revocations` 追加一行，让下一轮 `StageFacts`
//! 既看不到该发布操作人、也能读到新的 `revoked_at_revision`。范围是
//! **一家公司**，不走 `revoke_authorization` 的公司级四清。

use rusqlite::{OptionalExtension, params};

use super::{StoreError, UnitOfWork};
use crate::audit_log::{AuditAction, AuditEvent};
use crate::domain::{DomainId, Scope};
use crate::release_operator::{ReleaseOperatorCommand, ReleaseOperatorOutcome};

impl<'a> UnitOfWork<'a> {
    pub(crate) fn register_release_operator(
        &mut self,
        command: &ReleaseOperatorCommand<'_>,
    ) -> Result<ReleaseOperatorOutcome, StoreError> {
        self.conn
            .execute_batch("SAVEPOINT register_release_operator")?;
        let outcome = (|| -> Result<ReleaseOperatorOutcome, StoreError> {
            let existing: Option<(i64, i64)> = self
                .conn
                .query_row(
                    "SELECT active, revision FROM release_operators
                     WHERE company_id = ?1 AND principal_id = ?2",
                    params![command.company_id, command.principal_id],
                    |row| Ok((row.get(0)?, row.get(1)?)),
                )
                .optional()?;

            match existing {
                Some((1, _)) => Ok(ReleaseOperatorOutcome::Unchanged),
                Some((0, revision)) => {
                    let next = revision.checked_add(1).ok_or(StoreError::Sql(
                        rusqlite::Error::IntegralValueOutOfRange(0, revision),
                    ))?;
                    self.conn.execute(
                        "UPDATE release_operators
                         SET active = 1, revision = ?3, updated_at_ms = ?4
                         WHERE company_id = ?1 AND principal_id = ?2",
                        params![
                            command.company_id,
                            command.principal_id,
                            next,
                            command.now_ms
                        ],
                    )?;
                    self.append_operator_audit(command, AuditAction::RegisterReleaseOperator)?;
                    Ok(ReleaseOperatorOutcome::Reactivated {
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
                        "release_operators.active 出现表外取值",
                    )),
                ))),
                None => {
                    self.conn.execute(
                        "INSERT INTO release_operators (
                             company_id, principal_id, revision, active, updated_at_ms
                         ) VALUES (?1, ?2, 1, 1, ?3)",
                        params![command.company_id, command.principal_id, command.now_ms],
                    )?;
                    self.append_operator_audit(command, AuditAction::RegisterReleaseOperator)?;
                    Ok(ReleaseOperatorOutcome::Registered { revision: 1 })
                }
            }
        })();
        finish_savepoint(self, "register_release_operator", outcome)
    }

    pub(crate) fn deactivate_release_operator(
        &mut self,
        command: &ReleaseOperatorCommand<'_>,
    ) -> Result<ReleaseOperatorOutcome, StoreError> {
        self.conn
            .execute_batch("SAVEPOINT deactivate_release_operator")?;
        let outcome = (|| -> Result<ReleaseOperatorOutcome, StoreError> {
            let disabled = self.conn.execute(
                "UPDATE release_operators SET active = 0, updated_at_ms = ?3
                 WHERE company_id = ?1 AND principal_id = ?2 AND active = 1",
                params![command.company_id, command.principal_id, command.now_ms],
            )?;
            if disabled == 0 {
                return Ok(ReleaseOperatorOutcome::AlreadyInactive);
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
                    "release_operator_inactive",
                ],
            )?;
            self.append_operator_audit(command, AuditAction::DeactivateReleaseOperator)?;
            Ok(ReleaseOperatorOutcome::Deactivated {
                revocation_revision: revision,
            })
        })();
        finish_savepoint(self, "deactivate_release_operator", outcome)
    }

    fn append_operator_audit(
        &self,
        command: &ReleaseOperatorCommand<'_>,
        action: AuditAction,
    ) -> Result<(), StoreError> {
        let event = AuditEvent::for_write(
            command.company_id,
            command.correlation_id,
            command.actor.id.clone(),
            action,
            Scope {
                company_id: DomainId::new(command.company_id),
                project_id: None,
                issue_id: None,
            },
            "release_operator",
            command.decided_at,
        )
        .map_err(StoreError::Audit)?;
        self.append_audit_event(&event, command.now_ms)?;
        Ok(())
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
