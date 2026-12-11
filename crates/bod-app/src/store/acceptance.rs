//! 客户签收回执的持久化（v16 2.6 / `customer-acceptance`）。
//!
//! 回执追加式；`(company_id, idempotency_key)` 幂等；同键异载荷冲突。
//! 客户签收不写 `artifact_acceptance`，也不改覆盖判定。
use super::{SqliteStore, StoreError};
use crate::delivery_acceptance::{
    AcceptanceReceiptCommand, AcceptanceReceiptOutcome, AcceptanceReceiptRecord,
};
use crate::delivery_api::TargetRef;
use crate::delivery_idempotency::{payload_fingerprint, validate_key};
use crate::delivery_tracking::DeliveryError;
use rusqlite::{OptionalExtension, params};

impl SqliteStore {
    pub fn record_delivery_acceptance_receipt(
        &mut self,
        command: &AcceptanceReceiptCommand,
        now_ms: i64,
    ) -> Result<AcceptanceReceiptOutcome, StoreError> {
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
                target_id: command.receipt_id(),
            }
            .into());
        };

        if let Some(existing) = existing_receipt(uow.conn, &command.company_id, key)? {
            if existing.payload_digest == fingerprint {
                let receipt = existing.into_view(&command.target);
                return Ok(AcceptanceReceiptOutcome {
                    receipt,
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

        let matched: bool = uow.conn.query_row(
            "SELECT (EXISTS(
                 SELECT 1 FROM delivery_observations o
                 WHERE o.company_id = ?1 AND o.tracking_id = ?2 AND o.target_id = ?3
                   AND o.artifact_revision = ?4 AND o.digest = ?5
             ) OR EXISTS(
                 SELECT 1 FROM delivery_dispatches d
                 WHERE d.company_id = ?1 AND d.tracking_id = ?2 AND d.target_id = ?3
                   AND d.artifact_revision = ?4
             ))",
            params![
                command.company_id,
                command.tracking_id,
                target_id,
                command.artifact_revision,
                command.digest
            ],
            |row| row.get(0),
        )?;
        if !matched {
            return Err(DeliveryError::AcceptanceArtifactMismatch {
                target_id: target_id.clone(),
            }
            .into());
        }

        let receipt_id = command.receipt_id();
        uow.conn.execute(
            "INSERT INTO delivery_acceptance_receipts (
                receipt_id, company_id, tracking_id, target_id, idempotency_key,
                payload_digest, artifact_revision, digest, accepted_at, accepted_at_ms,
                signer, signer_role, note, correlation_id, recorded_at_ms
             ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, ?15)",
            params![
                receipt_id,
                command.company_id,
                command.tracking_id,
                target_id,
                key,
                fingerprint,
                command.artifact_revision,
                command.digest,
                command.accepted_at,
                command.accepted_at_ms,
                command.signer,
                command.signer_role,
                command.note,
                command.correlation_id,
                now_ms,
            ],
        )?;
        let event = crate::audit_log::AuditEvent::for_write(
            command.company_id.as_str(),
            command.correlation_id.as_str(),
            crate::domain::DomainId::new(command.actor_id.as_str()),
            crate::audit_log::AuditAction::RecordAcceptanceReceipt,
            crate::domain::Scope {
                company_id: crate::domain::DomainId::new(command.company_id.as_str()),
                project_id: Some(crate::domain::DomainId::new(project_id.as_str())),
                issue_id: None,
            },
            receipt_id.as_str(),
            command.decided_at.as_str(),
        )
        .map_err(StoreError::Audit)?;
        uow.append_audit_event(&event, now_ms)?;
        uow.commit()?;
        Ok(AcceptanceReceiptOutcome {
            receipt: AcceptanceReceiptRecord {
                receipt_id,
                target_id,
                target: command.target.clone(),
                artifact_revision: command.artifact_revision.clone(),
                digest: command.digest.clone(),
                accepted_at: command.accepted_at.clone(),
                accepted_at_ms: command.accepted_at_ms,
                signer: command.signer.clone(),
                signer_role: command.signer_role.clone(),
                note: command.note.clone(),
            }
            .view(),
            replayed: false,
        })
    }
}

fn validate(command: &AcceptanceReceiptCommand) -> Result<(), StoreError> {
    let fail = |detail: &str| -> StoreError {
        DeliveryError::AcceptanceInvalidInput(detail.to_string()).into()
    };
    if command.tracking_id.trim().is_empty() {
        return Err(fail("tracking_id 为空"));
    }
    if command.target.customer_id.trim().is_empty() || command.target.environment.trim().is_empty()
    {
        return Err(fail("目标缺少客户或环境"));
    }
    if command.artifact_revision.trim().is_empty() || command.digest.trim().is_empty() {
        return Err(fail("制品修订或摘要为空"));
    }
    if command.signer.trim().is_empty() {
        return Err(fail("签署人为空"));
    }
    if command.accepted_at.trim().is_empty() || command.accepted_at_ms <= 0 {
        return Err(fail("签收时间不合法"));
    }
    Ok(())
}

struct ExistingReceipt {
    receipt_id: String,
    payload_digest: String,
    artifact_revision: String,
    digest: String,
    accepted_at: String,
    signer: String,
    signer_role: String,
    note: String,
}

impl ExistingReceipt {
    fn into_view(self, target: &TargetRef) -> crate::delivery_acceptance::AcceptanceReceiptView {
        crate::delivery_acceptance::AcceptanceReceiptView {
            receipt_id: self.receipt_id,
            target: target.clone(),
            artifact_revision: self.artifact_revision,
            digest: self.digest,
            accepted_at: self.accepted_at,
            signer: self.signer,
            signer_role: self.signer_role,
            note: self.note,
        }
    }
}

fn existing_receipt(
    conn: &rusqlite::Connection,
    company_id: &str,
    key: &str,
) -> Result<Option<ExistingReceipt>, StoreError> {
    let row = conn
        .query_row(
            "SELECT receipt_id, payload_digest, artifact_revision, digest, accepted_at,
                    signer, signer_role, note
             FROM delivery_acceptance_receipts
             WHERE company_id = ?1 AND idempotency_key = ?2",
            params![company_id, key],
            |row| {
                Ok(ExistingReceipt {
                    receipt_id: row.get(0)?,
                    payload_digest: row.get(1)?,
                    artifact_revision: row.get(2)?,
                    digest: row.get(3)?,
                    accepted_at: row.get(4)?,
                    signer: row.get(5)?,
                    signer_role: row.get(6)?,
                    note: row.get(7)?,
                })
            },
        )
        .optional()?;
    Ok(row)
}

pub(crate) fn acceptance_receipts_for(
    conn: &rusqlite::Connection,
    company_id: &str,
    tracking_id: &str,
) -> Result<Vec<AcceptanceReceiptRecord>, StoreError> {
    let mut stmt = conn.prepare(
        "SELECT r.receipt_id, r.target_id, r.artifact_revision, r.digest, r.accepted_at,
                r.accepted_at_ms, r.signer, r.signer_role, r.note,
                t.customer_id, t.environment, t.deployment_unit
         FROM delivery_acceptance_receipts r
         JOIN delivery_targets t
           ON t.company_id = r.company_id AND t.tracking_id = r.tracking_id
          AND t.target_id = r.target_id
         WHERE r.company_id = ?1 AND r.tracking_id = ?2
         ORDER BY r.accepted_at_ms ASC, r.receipt_id ASC",
    )?;
    let rows = stmt.query_map(params![company_id, tracking_id], |row| {
        let unit: String = row.get(11)?;
        Ok(AcceptanceReceiptRecord {
            receipt_id: row.get(0)?,
            target_id: row.get(1)?,
            artifact_revision: row.get(2)?,
            digest: row.get(3)?,
            accepted_at: row.get(4)?,
            accepted_at_ms: row.get(5)?,
            signer: row.get(6)?,
            signer_role: row.get(7)?,
            note: row.get(8)?,
            target: TargetRef {
                customer_id: row.get(9)?,
                environment: row.get(10)?,
                deployment_unit: (!unit.trim().is_empty()).then_some(unit),
            },
        })
    })?;
    rows.collect::<Result<Vec<_>, _>>()
        .map_err(StoreError::from)
}
