//! 写宿主世代（`host_runtime`，切片 1 / ADR-0011）。
//!
//! 本表一行对应一个 Company：`epoch` 从 1 起严格递增，身份与取得时间一并落下。
//! 锁文件在模块外（`host_lease`）；这里只做库内登记。Attempt 级 fencing 仍用既有 token。

use super::{SqliteStore, StoreError, UnitOfWork};
use rusqlite::{OptionalExtension, params};

/// `host_runtime` 的一行。字段都是已经写入库的值，不是调用方的愿望。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HostRuntimeRow {
    pub company_id: String,
    pub epoch: i64,
    pub instance_id: String,
    pub acquired_at_ms: i64,
}

const HOST_RUNTIME_SELECT: &str =
    "SELECT company_id, epoch, instance_id, acquired_at_ms FROM host_runtime WHERE company_id = ?1";

fn map_host_runtime_row(row: &rusqlite::Row<'_>) -> rusqlite::Result<HostRuntimeRow> {
    Ok(HostRuntimeRow {
        company_id: row.get(0)?,
        epoch: row.get(1)?,
        instance_id: row.get(2)?,
        acquired_at_ms: row.get(3)?,
    })
}

impl SqliteStore {
    /// 读回当前写宿主世代。没有行表示这个库还没有被写宿主认领过。
    pub fn load_host_runtime(
        &self,
        company_id: &str,
    ) -> Result<Option<HostRuntimeRow>, StoreError> {
        Ok(self
            .conn
            .query_row(
                HOST_RUNTIME_SELECT,
                params![company_id],
                map_host_runtime_row,
            )
            .optional()?)
    }
}

impl UnitOfWork<'_> {
    /// 登记或推进写宿主世代。
    ///
    /// 无行则写入 `epoch = 1`；已有行则 `epoch = 旧值 + 1` 并换上新的实例标识。
    /// 回退由库 trigger 拒绝，本方法不会发出那种 UPDATE。
    pub fn claim_host_runtime(
        &self,
        company_id: &str,
        instance_id: &str,
        acquired_at_ms: i64,
    ) -> Result<HostRuntimeRow, StoreError> {
        let existing = self
            .conn
            .query_row(
                HOST_RUNTIME_SELECT,
                params![company_id],
                map_host_runtime_row,
            )
            .optional()?;
        match existing {
            None => {
                self.conn.execute(
                    "INSERT INTO host_runtime (company_id, epoch, instance_id, acquired_at_ms)
                     VALUES (?1, 1, ?2, ?3)",
                    params![company_id, instance_id, acquired_at_ms],
                )?;
            }
            Some(previous) => {
                self.conn.execute(
                    "UPDATE host_runtime
                     SET epoch = ?1, instance_id = ?2, acquired_at_ms = ?3
                     WHERE company_id = ?4",
                    params![previous.epoch + 1, instance_id, acquired_at_ms, company_id],
                )?;
            }
        }
        self.conn
            .query_row(
                HOST_RUNTIME_SELECT,
                params![company_id],
                map_host_runtime_row,
            )
            .map_err(StoreError::Sql)
    }
}
