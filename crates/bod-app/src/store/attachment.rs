//! 附件的持久化（v16 2.5）。
//!
//! 字节已在 CAS；这里只登记材料、目标引用、展示元数据与一次幂等回执。
//! 读权复用材料处置的 `material_references`，不另建一套。
use super::{SqliteStore, StoreError};
use crate::delivery_api::TargetRef;
use crate::delivery_attachment::{
    AttachmentCommand, AttachmentOutcome, AttachmentRecord, MAX_ATTACHMENT_BYTES,
};
use crate::delivery_idempotency::{payload_fingerprint, validate_key};
use crate::delivery_tracking::DeliveryError;
use rusqlite::{OptionalExtension, params};

impl SqliteStore {
    pub fn register_delivery_attachment(
        &mut self,
        command: &AttachmentCommand,
        now_ms: i64,
    ) -> Result<AttachmentOutcome, StoreError> {
        validate(command)?;
        let key = validate_key(&command.idempotency_key)?;
        let owned = command.payload_fields();
        let borrowed: Vec<(&str, &str)> = owned
            .iter()
            .map(|(name, value)| (*name, value.as_str()))
            .collect();
        let fingerprint = payload_fingerprint(&borrowed)?;

        let uow = self.transaction()?;
        let project_id: Option<String> = uow
            .conn
            .query_row(
                "SELECT project_id FROM delivery_tracking WHERE company_id = ?1 AND tracking_id = ?2",
                params![command.company_id, command.tracking_id],
                |row| row.get(0),
            )
            .optional()?;
        let Some(project_id) = project_id else {
            return Err(DeliveryError::TrackingNotFound(command.tracking_id.clone()).into());
        };
        let unit = command.target.deployment_unit.as_deref().unwrap_or("");
        let target_id: Option<String> = uow
            .conn
            .query_row(
                "SELECT target_id FROM delivery_targets
                 WHERE company_id = ?1 AND tracking_id = ?2 AND customer_id = ?3
                   AND environment = ?4 AND deployment_unit = ?5",
                params![
                    command.company_id,
                    command.tracking_id,
                    command.target.customer_id,
                    command.target.environment,
                    unit
                ],
                |row| row.get(0),
            )
            .optional()?;
        let Some(target_id) = target_id else {
            return Err(DeliveryError::TargetNotFound {
                tracking_id: command.tracking_id.clone(),
                target_id: command.target_identity_key(),
            }
            .into());
        };

        if let Some(existing) = existing_attachment(uow.conn, &command.company_id, key)? {
            if existing.payload_digest == fingerprint {
                let record = load_attachment(
                    uow.conn,
                    &command.company_id,
                    &command.tracking_id,
                    &existing.material_id,
                )?
                .ok_or(DeliveryError::TrackingNotFound(command.tracking_id.clone()))?;
                return Ok(AttachmentOutcome {
                    attachment: record.view(),
                    replayed: true,
                });
            }
            return Err(
                crate::delivery_idempotency::IdempotencyError::KeyReusedWithOtherPayload {
                    recorded: existing.payload_digest,
                    presented: fingerprint,
                }
                .into(),
            );
        }

        let material_id = material_id(command, &project_id, &target_id);
        let already: Option<String> = uow
            .conn
            .query_row(
                "SELECT material_id FROM material_attachments WHERE material_id = ?1",
                params![material_id],
                |row| row.get(0),
            )
            .optional()?;
        if let Some(existing) = already {
            return Err(DeliveryError::AttachmentAlreadyRegistered(existing).into());
        }
        let reference_id = reference_id(&command.company_id, &target_id, &material_id);
        uow.conn.execute(
            "INSERT INTO materials (material_id, company_id, project_id, customer_id, \
             storage_ref, retain_until_ms, state, created_at_ms, deleted_at_ms) \
             VALUES (?1, ?2, ?3, ?4, ?5, 0, 'present', ?6, 0) \
             ON CONFLICT(material_id) DO NOTHING",
            params![
                material_id,
                command.company_id,
                project_id,
                command.target.customer_id,
                command.storage_ref,
                now_ms
            ],
        )?;
        uow.conn.execute(
            "INSERT INTO material_attachments (material_id, company_id, tracking_id, target_id, \
             idempotency_key, payload_digest, file_name, content_type, size_bytes, \
             content_digest, uploaded_at_ms) \
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11)",
            params![
                material_id,
                command.company_id,
                command.tracking_id,
                target_id,
                key,
                fingerprint,
                command.file_name,
                command.content_type,
                command.size_bytes,
                command.content_digest,
                now_ms
            ],
        )?;
        uow.conn.execute(
            "INSERT INTO material_references (reference_id, company_id, project_id, target_id, \
             material_id, customer_id, added_by, added_at_ms, active, removed_by, removed_at_ms) \
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, 1, '', 0) \
             ON CONFLICT(company_id, target_id, material_id) DO UPDATE SET \
             active = 1, customer_id = excluded.customer_id, \
             removed_by = '', removed_at_ms = 0",
            params![
                reference_id,
                command.company_id,
                project_id,
                target_id,
                material_id,
                command.target.customer_id,
                command.actor_id,
                now_ms
            ],
        )?;
        let event = crate::audit_log::AuditEvent::for_write(
            command.company_id.as_str(),
            command.correlation_id.as_str(),
            crate::domain::DomainId::new(command.actor_id.as_str()),
            crate::audit_log::AuditAction::RegisterAttachment,
            crate::domain::Scope {
                company_id: crate::domain::DomainId::new(command.company_id.as_str()),
                project_id: Some(crate::domain::DomainId::new(project_id.as_str())),
                issue_id: None,
            },
            material_id.as_str(),
            command.decided_at.as_str(),
        )
        .map_err(StoreError::Audit)?;
        uow.append_audit_event(&event, now_ms)?;
        uow.commit()?;

        Ok(AttachmentOutcome {
            attachment: AttachmentRecord {
                attachment_id: material_id,
                target_id,
                target: command.target.clone(),
                file_name: command.file_name.clone(),
                content_type: command.content_type.clone(),
                size_bytes: command.size_bytes,
                content_digest: command.content_digest.clone(),
                uploaded_at_ms: now_ms,
            }
            .view(),
            replayed: false,
        })
    }
}

pub(crate) fn attachments_for(
    conn: &rusqlite::Connection,
    company_id: &str,
    tracking_id: &str,
) -> Result<Vec<AttachmentRecord>, StoreError> {
    let mut stmt = conn.prepare(
        "SELECT a.material_id, a.target_id, a.file_name, a.content_type, a.size_bytes, \
                a.content_digest, a.uploaded_at_ms, t.customer_id, t.environment, \
                t.deployment_unit \
         FROM material_attachments a \
         JOIN delivery_targets t \
           ON t.company_id = a.company_id AND t.tracking_id = a.tracking_id \
          AND t.target_id = a.target_id \
         WHERE a.company_id = ?1 AND a.tracking_id = ?2 \
         ORDER BY a.uploaded_at_ms, a.material_id",
    )?;
    let rows = stmt.query_map(params![company_id, tracking_id], |row| {
        let unit: String = row.get(9)?;
        Ok(AttachmentRecord {
            attachment_id: row.get(0)?,
            target_id: row.get(1)?,
            target: TargetRef {
                customer_id: row.get(7)?,
                environment: row.get(8)?,
                deployment_unit: Some(unit).filter(|value| !value.trim().is_empty()),
            },
            file_name: row.get(2)?,
            content_type: row.get(3)?,
            size_bytes: row.get(4)?,
            content_digest: row.get(5)?,
            uploaded_at_ms: row.get(6)?,
        })
    })?;
    rows.collect::<Result<Vec<_>, _>>().map_err(StoreError::Sql)
}

struct ExistingAttachment {
    material_id: String,
    payload_digest: String,
}

fn existing_attachment(
    conn: &rusqlite::Connection,
    company_id: &str,
    idempotency_key: &str,
) -> Result<Option<ExistingAttachment>, StoreError> {
    conn.query_row(
        "SELECT material_id, payload_digest FROM material_attachments \
         WHERE company_id = ?1 AND idempotency_key = ?2",
        params![company_id, idempotency_key],
        |row| {
            Ok(ExistingAttachment {
                material_id: row.get(0)?,
                payload_digest: row.get(1)?,
            })
        },
    )
    .optional()
    .map_err(StoreError::Sql)
}

fn load_attachment(
    conn: &rusqlite::Connection,
    company_id: &str,
    tracking_id: &str,
    material_id: &str,
) -> Result<Option<AttachmentRecord>, StoreError> {
    conn.query_row(
        "SELECT a.material_id, a.target_id, a.file_name, a.content_type, a.size_bytes, \
                a.content_digest, a.uploaded_at_ms, t.customer_id, t.environment, \
                t.deployment_unit \
         FROM material_attachments a \
         JOIN delivery_targets t \
           ON t.company_id = a.company_id AND t.tracking_id = a.tracking_id \
          AND t.target_id = a.target_id \
         WHERE a.company_id = ?1 AND a.tracking_id = ?2 AND a.material_id = ?3",
        params![company_id, tracking_id, material_id],
        |row| {
            let unit: String = row.get(9)?;
            Ok(AttachmentRecord {
                attachment_id: row.get(0)?,
                target_id: row.get(1)?,
                target: TargetRef {
                    customer_id: row.get(7)?,
                    environment: row.get(8)?,
                    deployment_unit: Some(unit).filter(|value| !value.trim().is_empty()),
                },
                file_name: row.get(2)?,
                content_type: row.get(3)?,
                size_bytes: row.get(4)?,
                content_digest: row.get(5)?,
                uploaded_at_ms: row.get(6)?,
            })
        },
    )
    .optional()
    .map_err(StoreError::Sql)
}

fn validate(command: &AttachmentCommand) -> Result<(), StoreError> {
    let fail = |detail: &str| -> StoreError {
        DeliveryError::AttachmentInvalidInput(detail.to_string()).into()
    };
    if command.tracking_id.trim().is_empty() {
        return Err(fail("tracking_id 为空"));
    }
    if command.target.customer_id.trim().is_empty() || command.target.environment.trim().is_empty()
    {
        return Err(fail("目标缺少客户或环境"));
    }
    if command.file_name.trim().is_empty() {
        return Err(fail("file_name 为空"));
    }
    if command.file_name.len() > 255 || has_control(&command.file_name) {
        return Err(fail("file_name 含控制字符或超过 255 字节"));
    }
    if command.content_type.trim().is_empty()
        || command.content_type.len() > 255
        || has_control(&command.content_type)
    {
        return Err(fail("content_type 为空、含控制字符或超过 255 字节"));
    }
    if command.size_bytes < 0 || command.size_bytes as usize > MAX_ATTACHMENT_BYTES {
        return Err(fail("附件超过上限或字节数为负"));
    }
    if command.content_digest.len() != 64
        || !command
            .content_digest
            .bytes()
            .all(|byte| byte.is_ascii_hexdigit())
    {
        return Err(fail("content_digest 必须是 64 位十六进制"));
    }
    if command.storage_ref.trim().is_empty() {
        return Err(fail("storage_ref 为空"));
    }
    Ok(())
}

fn has_control(value: &str) -> bool {
    value.chars().any(|ch| ch.is_control())
}

fn material_id(command: &AttachmentCommand, project_id: &str, target_id: &str) -> String {
    let digest = bod_core::artifact::sha256_hex(
        format!(
            "{}|{}|{}|{}|{}|{}",
            command.company_id,
            project_id,
            target_id,
            command.content_digest,
            command.file_name,
            command.content_type
        )
        .as_bytes(),
    );
    format!("mat-{}", &digest[..32])
}

fn reference_id(company_id: &str, target_id: &str, material_id: &str) -> String {
    let digest = bod_core::artifact::sha256_hex(
        format!("{company_id}|{target_id}|{material_id}").as_bytes(),
    );
    format!("mref-{}", &digest[..32])
}
