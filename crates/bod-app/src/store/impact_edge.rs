//! 显式依赖边的持久化与读取。边是追加式事实；重复登记返回原记录。
use super::{SqliteStore, StoreError};
use crate::impact_edges::{ImpactEdgeCommand, ImpactEdgeOutcome, ImpactEdgeRecord};
use rusqlite::{OptionalExtension, params};

impl SqliteStore {
    pub fn register_impact_edge(
        &mut self,
        command: &ImpactEdgeCommand,
        now_ms: i64,
    ) -> Result<ImpactEdgeOutcome, StoreError> {
        validate(command)?;
        let edge_id = edge_id(command);
        let uow = self.transaction()?;
        let existing: Option<(String, String, String, String, String)> = uow
            .conn
            .query_row(
                "SELECT edge_id, from_revision, to_revision, kind, basis
                 FROM impact_dependency_edges
                 WHERE company_id = ?1 AND project_id = ?2 AND from_revision = ?3
                   AND to_revision = ?4 AND kind = ?5",
                params![
                    command.company_id,
                    command.project_id,
                    command.from_revision,
                    command.to_revision,
                    command.kind.as_str()
                ],
                |row| {
                    Ok((
                        row.get(0)?,
                        row.get(1)?,
                        row.get(2)?,
                        row.get(3)?,
                        row.get(4)?,
                    ))
                },
            )
            .optional()?;
        if let Some((id, from, to, _kind, basis)) = existing {
            return Ok(ImpactEdgeOutcome {
                edge: ImpactEdgeRecord {
                    edge_id: id,
                    project_id: command.project_id.clone(),
                    from_revision: from,
                    to_revision: to,
                    kind: command.kind,
                    scope: command.scope.clone(),
                    basis,
                }
                .view(),
                replayed: true,
            });
        }
        uow.conn.execute(
            "INSERT INTO impact_dependency_edges (
                edge_id, company_id, project_id, from_revision, to_revision, kind, scope,
                basis, correlation_id, decided_at, recorded_at_ms
             ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11)",
            params![
                edge_id,
                command.company_id,
                command.project_id,
                command.from_revision,
                command.to_revision,
                command.kind.as_str(),
                command.scope,
                command.basis,
                command.correlation_id,
                command.decided_at,
                now_ms
            ],
        )?;
        let event = crate::audit_log::AuditEvent::for_write(
            command.company_id.as_str(),
            command.correlation_id.as_str(),
            crate::domain::DomainId::new(command.actor_id.as_str()),
            crate::audit_log::AuditAction::RegisterImpactEdge,
            crate::domain::Scope {
                company_id: crate::domain::DomainId::new(command.company_id.as_str()),
                project_id: Some(crate::domain::DomainId::new(command.project_id.as_str())),
                issue_id: None,
            },
            edge_id.as_str(),
            command.decided_at.as_str(),
        )
        .map_err(StoreError::Audit)?;
        uow.append_audit_event(&event, now_ms)?;
        uow.commit()?;
        Ok(ImpactEdgeOutcome {
            edge: ImpactEdgeRecord {
                edge_id,
                project_id: command.project_id.clone(),
                from_revision: command.from_revision.clone(),
                to_revision: command.to_revision.clone(),
                kind: command.kind,
                scope: command.scope.clone(),
                basis: command.basis.clone(),
            }
            .view(),
            replayed: false,
        })
    }
}

pub(crate) fn impact_edges_for_project(
    conn: &rusqlite::Connection,
    company_id: &str,
    project_id: &str,
) -> Result<Vec<ImpactEdgeRecord>, StoreError> {
    let mut stmt = conn.prepare(
        "SELECT edge_id, project_id, from_revision, to_revision, kind, scope, basis
         FROM impact_dependency_edges
         WHERE company_id = ?1 AND project_id = ?2
         ORDER BY recorded_at_ms, edge_id",
    )?;
    let rows = stmt.query_map(params![company_id, project_id], |row| {
        let kind: String = row.get(4)?;
        Ok(ImpactEdgeRecord {
            edge_id: row.get(0)?,
            project_id: row.get(1)?,
            from_revision: row.get(2)?,
            to_revision: row.get(3)?,
            kind: crate::impact_edges::ImpactEdgeKind::parse(&kind).ok_or_else(|| {
                rusqlite::Error::InvalidColumnType(4, kind.clone(), rusqlite::types::Type::Text)
            })?,
            scope: row.get(5)?,
            basis: row.get(6)?,
        })
    })?;
    rows.collect::<Result<Vec<_>, _>>().map_err(StoreError::Sql)
}

fn validate(command: &ImpactEdgeCommand) -> Result<(), StoreError> {
    let fail = |detail: &str| -> StoreError {
        crate::delivery_tracking::DeliveryError::ImpactEdgeInvalidInput(detail.to_string()).into()
    };
    for (value, name) in [
        (command.company_id.as_str(), "company_id"),
        (command.project_id.as_str(), "project_id"),
        (command.from_revision.as_str(), "from_revision"),
        (command.to_revision.as_str(), "to_revision"),
        (command.basis.as_str(), "basis"),
        (command.actor_id.as_str(), "actor_id"),
    ] {
        if value.trim().is_empty() {
            return Err(fail(name));
        }
        if value.chars().any(|ch| ch.is_control()) {
            return Err(fail("字段含控制字符"));
        }
    }
    if command.from_revision == command.to_revision {
        return Err(fail("from 与 to 不能是同一修订"));
    }
    Ok(())
}

fn edge_id(command: &ImpactEdgeCommand) -> String {
    let digest = bod_core::artifact::sha256_hex(
        format!(
            "{}|{}|{}|{}|{}",
            command.company_id,
            command.project_id,
            command.from_revision,
            command.to_revision,
            command.kind.as_str()
        )
        .as_bytes(),
    );
    format!("edge-{}", &digest[..32])
}
