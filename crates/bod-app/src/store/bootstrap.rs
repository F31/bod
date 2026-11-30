//! 冷启动授权的库侧写入（切片 1 / 5.3 的前置）。
//!
//! 这是 `grants` 表**唯一**的生产写入者。在此之前该表只有测试夹具在写，
//! 于是「第一个管理者」只能手写 SQL——没有审计、没有一次性约束。
//!
//! 三件事必须在这个 SAVEPOINT 里一起成立：
//!
//! 1. 先数一遍生效的公司级 `ManageScope`。「已有管理者」与「插入授权行」若分在两次
//!    事务里，两次引导并发就会双双通过检查、各插一行——判定与写入必须在同一个
//!    `BEGIN IMMEDIATE` 里（ADR-0011 的写宿主本已串行，但这一层不依赖调用方守规矩）。
//! 2. 修订号按 `(principal_id, company_id, permission)` 取 `MAX + 1`：`grants` 的主键是
//!    `(principal_id, company_id, permission, revision)`，`project_id` 不在其中。撤权后
//!    再引导同一个主体，沿用修订 1 会撞主键——那不是「重复授权」，是写不进去。
//! 3. 审计与授权同一 SAVEPOINT：审计被拒则授权行一并回滚。

use rusqlite::params;

use super::{StoreError, UnitOfWork, finish_savepoint};
use crate::audit_log::{AuditAction, AuditEvent};
use crate::authorization::Permission;
use crate::bootstrap::{BootstrapCommand, BootstrapError, BootstrapOutcome};
use crate::domain::{DomainId, Scope};

impl UnitOfWork<'_> {
    pub(crate) fn bootstrap_company_admin(
        &mut self,
        command: &BootstrapCommand<'_>,
    ) -> Result<BootstrapOutcome, StoreError> {
        self.conn
            .execute_batch("SAVEPOINT bootstrap_company_admin")?;
        let outcome = (|| -> Result<BootstrapOutcome, StoreError> {
            let permission = Permission::ManageScope.as_str();
            let active: i64 = self.conn.query_row(
                "SELECT COUNT(*) FROM grants
                 WHERE company_id = ?1 AND permission = ?2
                   AND project_id IS NULL AND active = 1",
                params![command.company_id, permission],
                |row| row.get(0),
            )?;
            if active > 0 {
                let active_managers = u64::try_from(active).map_err(|_| {
                    StoreError::Sql(rusqlite::Error::IntegralValueOutOfRange(0, active))
                })?;
                return Err(StoreError::from(BootstrapError::AlreadyInitialized {
                    active_managers,
                }));
            }

            let next: i64 = self.conn.query_row(
                "SELECT COALESCE(MAX(revision), 0) + 1 FROM grants
                 WHERE principal_id = ?1 AND company_id = ?2 AND permission = ?3",
                params![command.principal_id, command.company_id, permission],
                |row| row.get(0),
            )?;
            self.conn.execute(
                "INSERT INTO grants (principal_id, company_id, project_id, permission, revision, active)
                 VALUES (?1, ?2, NULL, ?3, ?4, 1)",
                params![command.principal_id, command.company_id, permission, next],
            )?;
            let revision = u64::try_from(next)
                .map_err(|_| StoreError::Sql(rusqlite::Error::IntegralValueOutOfRange(0, next)))?;

            let event = AuditEvent::for_write(
                command.company_id,
                command.correlation_id,
                DomainId::new(command.principal_id),
                AuditAction::BootstrapCompanyAdmin,
                Scope {
                    company_id: DomainId::new(command.company_id),
                    project_id: None,
                    issue_id: None,
                },
                "local_host_account",
                command.decided_at,
            )
            .map_err(StoreError::Audit)?;
            self.append_audit_event(&event, command.now_ms)?;
            Ok(BootstrapOutcome::Granted { revision })
        })();
        finish_savepoint(self, "bootstrap_company_admin", outcome)
    }
}
