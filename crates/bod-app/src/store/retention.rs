//! 到期复核的只读查询。只列出调用者项目内已到保留期的材料/副本。
use super::{SqliteStore, StoreError};
use crate::retention_review::{DueBackupView, DueCopyView, DueMaterialView, RetentionReviewView};
use rusqlite::params;

impl SqliteStore {
    pub fn retention_review(
        &self,
        company_id: &str,
        principal_id: &str,
        now_ms: i64,
    ) -> Result<RetentionReviewView, StoreError> {
        let mut stmt = self.conn.prepare(
            "SELECT m.material_id, m.project_id, m.retain_until_ms
             FROM materials m
             JOIN project_members pm
               ON pm.company_id = m.company_id AND pm.project_id = m.project_id
              AND pm.principal_id = ?2 AND pm.active = 1
             WHERE m.company_id = ?1 AND m.state = 'present'
               AND m.retain_until_ms > 0 AND m.retain_until_ms <= ?3
             ORDER BY m.retain_until_ms, m.material_id",
        )?;
        let due_materials = stmt
            .query_map(params![company_id, principal_id, now_ms], |row| {
                Ok(DueMaterialView {
                    material_id: row.get(0)?,
                    project_id: row.get(1)?,
                    retain_until_ms: row.get(2)?,
                })
            })?
            .collect::<Result<Vec<_>, _>>()?;

        let mut stmt = self.conn.prepare(
            "SELECT c.copy_id, c.material_id, c.destination, c.retain_until_ms
             FROM material_exported_copies c
             JOIN materials m
               ON m.company_id = c.company_id AND m.material_id = c.material_id
             JOIN project_members pm
               ON pm.company_id = m.company_id AND pm.project_id = m.project_id
              AND pm.principal_id = ?2 AND pm.active = 1
             WHERE c.company_id = ?1 AND c.retain_until_ms > 0
               AND c.retain_until_ms <= ?3
             ORDER BY c.retain_until_ms, c.copy_id",
        )?;
        let due_copies = stmt
            .query_map(params![company_id, principal_id, now_ms], |row| {
                Ok(DueCopyView {
                    copy_id: row.get(0)?,
                    material_id: row.get(1)?,
                    destination: row.get(2)?,
                    retain_until_ms: row.get(3)?,
                })
            })?
            .collect::<Result<Vec<_>, _>>()?;

        let mut stmt = self.conn.prepare(
            "SELECT r.backup_id, r.retain_until_ms
             FROM backup_retention r
             JOIN backups b ON b.backup_id = r.backup_id AND b.company_id = r.company_id
             WHERE r.company_id = ?1 AND b.status = 'verified'
               AND r.retain_until_ms > 0 AND r.retain_until_ms <= ?2
             ORDER BY r.retain_until_ms, r.backup_id",
        )?;
        let due_backups = stmt
            .query_map(params![company_id, now_ms], |row| {
                Ok(DueBackupView {
                    backup_id: row.get(0)?,
                    retain_until_ms: row.get(1)?,
                })
            })?
            .collect::<Result<Vec<_>, _>>()?;

        let mut unknowns = Vec::new();
        if due_materials.is_empty() && due_copies.is_empty() {
            unknowns.push("当前没有到期的材料或副本；这不代表不存在未登记的副本".to_string());
        }
        let unregistered: i64 = self.conn.query_row(
            "SELECT COUNT(*) FROM backups b
             LEFT JOIN backup_retention r ON r.backup_id = b.backup_id
             WHERE b.company_id = ?1 AND b.status = 'verified' AND r.backup_id IS NULL",
            params![company_id],
            |row| row.get(0),
        )?;
        if unregistered > 0 {
            unknowns.push(format!(
                "{unregistered} 份已核验备份没有保留期登记：无法判断其中的副本是否到期"
            ));
        }
        Ok(RetentionReviewView {
            reviewed_at_ms: now_ms,
            due_materials,
            due_copies,
            due_backups,
            unknowns,
        })
    }
}
