//! 主体凭据（ADR-0014）的读写。
//!
//! 只存 SHA-256 摘要；明文在签发时返回一次，之后任何读路径都不再出现。

use super::*;
use crate::subject_credential::CredentialRow;

const SUBJECT_SELECT: &str = "SELECT company_id, credential_id, principal_id, principal_kind,
            secret_digest, created_at_ms, expires_at_ms, revoked_at_ms, revoked_reason, issued_by
     FROM subject_credentials";

fn map_row(row: &rusqlite::Row<'_>) -> rusqlite::Result<CredentialRow> {
    Ok(CredentialRow {
        company_id: row.get(0)?,
        credential_id: row.get(1)?,
        principal_id: row.get(2)?,
        principal_kind: row.get(3)?,
        secret_digest: row.get(4)?,
        created_at_ms: row.get(5)?,
        expires_at_ms: row.get(6)?,
        revoked_at_ms: row.get(7)?,
        revoked_reason: row.get(8)?,
        issued_by: row.get(9)?,
    })
}

impl SqliteStore {
    pub fn subject_credential(
        &self,
        company_id: &str,
        credential_id: &str,
    ) -> Result<Option<CredentialRow>, StoreError> {
        let mut stmt = self.conn.prepare(&format!(
            "{SUBJECT_SELECT} WHERE company_id = ?1 AND credential_id = ?2"
        ))?;
        let mut rows = stmt.query(params![company_id, credential_id])?;
        match rows.next()? {
            Some(row) => Ok(Some(map_row(row)?)),
            None => Ok(None),
        }
    }

    pub fn list_subject_credentials(
        &self,
        company_id: &str,
    ) -> Result<Vec<CredentialRow>, StoreError> {
        let mut stmt = self.conn.prepare(&format!(
            "{SUBJECT_SELECT} WHERE company_id = ?1 ORDER BY created_at_ms, credential_id"
        ))?;
        let rows = stmt.query_map(params![company_id], map_row)?;
        rows.collect::<Result<Vec<_>, _>>().map_err(StoreError::Sql)
    }

    pub fn active_subject_credential_count(
        &self,
        company_id: &str,
        now_ms: i64,
    ) -> Result<i64, StoreError> {
        self.conn
            .query_row(
                "SELECT COUNT(*) FROM subject_credentials
                 WHERE company_id = ?1 AND revoked_at_ms IS NULL
                   AND (expires_at_ms IS NULL OR expires_at_ms > ?2)",
                params![company_id, now_ms],
                |row| row.get(0),
            )
            .map_err(StoreError::Sql)
    }
}

impl<'a> UnitOfWork<'a> {
    pub fn insert_subject_credential(&self, row: &CredentialRow) -> Result<(), StoreError> {
        self.conn.execute(
            "INSERT INTO subject_credentials
                (company_id, credential_id, principal_id, principal_kind, secret_digest,
                 created_at_ms, expires_at_ms, revoked_at_ms, revoked_reason, issued_by)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10)",
            params![
                row.company_id,
                row.credential_id,
                row.principal_id,
                row.principal_kind,
                row.secret_digest,
                row.created_at_ms,
                row.expires_at_ms,
                row.revoked_at_ms,
                row.revoked_reason,
                row.issued_by,
            ],
        )?;
        Ok(())
    }

    /// 撤销一条凭据。只写一次：已撤销的行不再改写（`revoked_at_ms` 首次写入即定）。
    pub fn revoke_subject_credential(
        &self,
        company_id: &str,
        credential_id: &str,
        reason: &str,
        now_ms: i64,
    ) -> Result<usize, StoreError> {
        self.conn
            .execute(
                "UPDATE subject_credentials
                 SET revoked_at_ms = ?3, revoked_reason = ?4
                 WHERE company_id = ?1 AND credential_id = ?2 AND revoked_at_ms IS NULL",
                params![company_id, credential_id, now_ms, reason],
            )
            .map_err(StoreError::Sql)
    }
}
