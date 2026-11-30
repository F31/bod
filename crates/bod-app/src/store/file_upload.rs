//! 本机文件上传渠道的登记、外调前复核与回执。
//! 写文件在本模块外完成；这里只复核授权/证据/目录身份并落库。
use super::{SqliteStore, StoreError, facts::StageFactsPort, is_unique_violation};
use crate::audit_log::{AuditAction, AuditDecision, AuditEvent};
use crate::authorization::{
    RecordAccess, ScopedRecord, StageAction, StageDecision, StageRequirement, StageTarget,
    access_record, requirement_met,
};
use crate::domain::Scope;
use crate::domain::queue::EffectStatus;
use crate::file_upload_channel::{
    FileChannelCommand, FileChannelMutation, FileUploadError, FileUploadReceipt, UploadAttempt,
};
use crate::repository_identity::DirectoryObservation;
use rusqlite::{OptionalExtension, params};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FileChannelCheck {
    NotRegistered,
    Revoked,
    ScopeMismatch,
    IdentityMismatch,
    Matched,
}

struct Registration {
    project: String,
    platform: String,
    volume: String,
    file: String,
    revoked: bool,
}

fn read_registration(
    conn: &rusqlite::Connection,
    company: &str,
    channel: &str,
) -> Result<Option<Registration>, StoreError> {
    Ok(conn
        .query_row(
            "SELECT c.project_id, c.platform, c.volume_id, c.file_id,
                    EXISTS(SELECT 1 FROM file_upload_channel_revocations v
                           WHERE v.company_id = c.company_id AND v.channel_id = c.channel_id)
             FROM file_upload_channels c
             WHERE c.company_id = ?1 AND c.channel_id = ?2",
            params![company, channel],
            |row| {
                Ok(Registration {
                    project: row.get(0)?,
                    platform: row.get(1)?,
                    volume: row.get(2)?,
                    file: row.get(3)?,
                    revoked: row.get(4)?,
                })
            },
        )
        .optional()?)
}

fn matches_observation(row: &Registration, observation: &DirectoryObservation) -> bool {
    row.platform == observation.identity.platform
        && row.volume == observation.identity.volume
        && row.file == observation.identity.file
}

pub(super) fn valid_channel_scope(command: &FileChannelCommand<'_>) -> bool {
    !command.scope.company_id.as_str().trim().is_empty()
        && command
            .scope
            .project_id
            .as_ref()
            .is_some_and(|p| !p.as_str().trim().is_empty())
        && command.scope.issue_id.is_none()
        && !command.channel_id.trim().is_empty()
}

fn register_channel_row(
    conn: &rusqlite::Connection,
    command: &FileChannelCommand<'_>,
    observation: &DirectoryObservation,
    dest: &str,
) -> Result<FileChannelMutation, StoreError> {
    let Some(project) = command.scope.project_id.as_ref() else {
        return Ok(FileChannelMutation::InvalidScope);
    };
    if !authorized_channel_action(conn, command, StageAction::ManageScope)? {
        return Ok(FileChannelMutation::Denied);
    }
    if let Some(row) =
        read_registration(conn, command.scope.company_id.as_str(), command.channel_id)?
    {
        if row.project != project.as_str() || !matches_observation(&row, observation) {
            return Ok(FileChannelMutation::IdentityConflict);
        }
        if row.revoked {
            return Ok(FileChannelMutation::AlreadyRevoked);
        }
        return Ok(FileChannelMutation::Replay);
    }
    let collision: bool = conn.query_row(
        "SELECT EXISTS(SELECT 1 FROM file_upload_channels
                       WHERE platform = ?1 AND volume_id = ?2 AND file_id = ?3)",
        params![
            observation.identity.platform,
            observation.identity.volume,
            observation.identity.file
        ],
        |row| row.get(0),
    )?;
    if collision {
        return Ok(FileChannelMutation::IdentityConflict);
    }
    conn.execute(
        "INSERT INTO file_upload_channels(
            company_id, channel_id, project_id, dest_dir, platform,
            volume_id, file_id, registered_by, registered_at_ms
         ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9)",
        params![
            command.scope.company_id.as_str(),
            command.channel_id,
            project.as_str(),
            dest,
            observation.identity.platform,
            observation.identity.volume,
            observation.identity.file,
            command.actor.id.as_str(),
            command.at_ms
        ],
    )?;
    Ok(FileChannelMutation::Registered)
}

fn authorized_channel_action(
    conn: &rusqlite::Connection,
    command: &FileChannelCommand<'_>,
    action: StageAction,
) -> Result<bool, StoreError> {
    let facts =
        StageFactsPort::new(conn).assemble(command.scope.company_id.as_str(), &command.actor.id)?;
    Ok(matches!(
        access_record(
            &facts,
            command.actor,
            &ScopedRecord::new(command.channel_id, command.scope.clone()),
            action,
            &StageTarget::new(command.scope.clone(), 1),
            command.at
        ),
        RecordAccess::Allowed(StageDecision::Allowed { .. })
    ))
}

fn check_observation(
    conn: &rusqlite::Connection,
    scope: &Scope,
    channel: &str,
    observation: &DirectoryObservation,
) -> Result<FileChannelCheck, StoreError> {
    let Some(row) = read_registration(conn, scope.company_id.as_str(), channel)? else {
        return Ok(FileChannelCheck::NotRegistered);
    };
    if scope.issue_id.is_some()
        || scope.project_id.as_ref().map(|p| p.as_str()) != Some(row.project.as_str())
    {
        return Ok(FileChannelCheck::ScopeMismatch);
    }
    if row.revoked {
        return Ok(FileChannelCheck::Revoked);
    }
    Ok(if matches_observation(&row, observation) {
        FileChannelCheck::Matched
    } else {
        FileChannelCheck::IdentityMismatch
    })
}

fn audit_channel(
    conn: &rusqlite::Connection,
    command: &FileChannelCommand<'_>,
    action: AuditAction,
    result: FileChannelMutation,
) -> Result<(), StoreError> {
    super::audit::insert_audit_event(
        conn,
        &AuditEvent {
            company_id: command.scope.company_id.as_str().into(),
            correlation_id: command.correlation_id.into(),
            actor: command.actor.id.clone(),
            action,
            scope: command.scope.clone(),
            basis: format!(
                "{}:{}:required_manage_scope:channel_sha256={}",
                action.as_str(),
                result.code(),
                crate::domain::artifact::sha256_hex(command.channel_id.as_bytes()),
            ),
            decision: if result.allowed() {
                AuditDecision::Allowed
            } else {
                AuditDecision::Denied
            },
            reason: (!result.allowed()).then(|| result.code().to_string()),
            decided_at: command.at.into(),
        },
        command.at_ms,
    )?;
    Ok(())
}

fn audit_upload(
    conn: &rusqlite::Connection,
    command: &FileChannelCommand<'_>,
    intent_id: &str,
    code: &str,
    allowed: bool,
    reason: Option<String>,
) -> Result<(), StoreError> {
    super::audit::insert_audit_event(
        conn,
        &AuditEvent {
            company_id: command.scope.company_id.as_str().into(),
            correlation_id: command.correlation_id.into(),
            actor: command.actor.id.clone(),
            action: AuditAction::UploadFile,
            scope: command.scope.clone(),
            basis: format!(
                "upload-file:{code}:intent_sha256={}",
                crate::domain::artifact::sha256_hex(intent_id.as_bytes()),
            ),
            decision: if allowed {
                AuditDecision::Allowed
            } else {
                AuditDecision::Denied
            },
            reason,
            decided_at: command.at.into(),
        },
        command.at_ms,
    )?;
    Ok(())
}

fn read_receipt(
    conn: &rusqlite::Connection,
    company: &str,
    intent_id: &str,
) -> Result<Option<FileUploadReceipt>, StoreError> {
    Ok(conn
        .query_row(
            "SELECT channel_id, dest_file, content_sha256, byte_count, outbound_calls
             FROM file_upload_receipts
             WHERE company_id = ?1 AND send_intent_id = ?2",
            params![company, intent_id],
            |row| {
                Ok(FileUploadReceipt {
                    send_intent_id: intent_id.to_string(),
                    channel_id: row.get(0)?,
                    dest_file: row.get(1)?,
                    content_sha256: row.get(2)?,
                    byte_count: row.get::<_, i64>(3)? as u64,
                    outbound_calls: row.get::<_, i64>(4)? as u32,
                    replayed: true,
                    delivery_status: "confirmed",
                })
            },
        )
        .optional()?)
}

fn intent_row(
    conn: &rusqlite::Connection,
    company: &str,
    intent_id: &str,
) -> Result<Option<(String, String, String)>, StoreError> {
    Ok(conn
        .query_row(
            "SELECT status, target_channel, draft_id
             FROM delivery_send_intents
             WHERE company_id = ?1 AND send_intent_id = ?2",
            params![company, intent_id],
            |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
        )
        .optional()?)
}

fn release_operator(
    conn: &rusqlite::Connection,
    command: &FileChannelCommand<'_>,
) -> Result<bool, StoreError> {
    let facts =
        StageFactsPort::new(conn).assemble(command.scope.company_id.as_str(), &command.actor.id)?;
    let project = command.scope.project_id.as_ref();
    Ok(requirement_met(
        &facts,
        command.actor,
        StageRequirement::Release,
        project,
    ))
}

fn admit_channel(
    conn: &rusqlite::Connection,
    command: &FileChannelCommand<'_>,
    observation: &DirectoryObservation,
) -> Result<(), StoreError> {
    if command.channel_id.trim().is_empty() {
        return Err(FileUploadError::EmptyChannel.into());
    }
    if !valid_channel_scope(command) {
        return Err(FileUploadError::InvalidScope.into());
    }
    if !release_operator(conn, command)? {
        return Err(FileUploadError::Unauthorized.into());
    }
    match check_observation(conn, command.scope, command.channel_id, observation)? {
        FileChannelCheck::Matched => Ok(()),
        FileChannelCheck::NotRegistered => Err(FileUploadError::NotRegistered.into()),
        FileChannelCheck::Revoked => Err(FileUploadError::Revoked.into()),
        FileChannelCheck::ScopeMismatch => Err(FileUploadError::ScopeMismatch.into()),
        FileChannelCheck::IdentityMismatch => Err(FileUploadError::IdentityMismatch.into()),
    }
}

impl SqliteStore {
    pub fn register_file_upload_channel(
        &mut self,
        command: &FileChannelCommand<'_>,
        observation: &DirectoryObservation,
    ) -> Result<FileChannelMutation, StoreError> {
        let tx = self.transaction()?;
        let result = match observation.path.to_str() {
            Some(dest) if valid_channel_scope(command) => {
                register_channel_row(tx.conn, command, observation, dest)?
            }
            _ => FileChannelMutation::InvalidScope,
        };
        audit_channel(tx.conn, command, AuditAction::RegisterFileChannel, result)?;
        tx.commit()?;
        Ok(result)
    }

    pub fn revoke_file_upload_channel(
        &mut self,
        command: &FileChannelCommand<'_>,
    ) -> Result<FileChannelMutation, StoreError> {
        let tx = self.transaction()?;
        let result = if !valid_channel_scope(command) {
            FileChannelMutation::InvalidScope
        } else if !authorized_channel_action(tx.conn, command, StageAction::ManageScope)? {
            FileChannelMutation::Denied
        } else if let Some(row) = read_registration(
            tx.conn,
            command.scope.company_id.as_str(),
            command.channel_id,
        )? {
            if row.project != command.scope.project_id.as_ref().unwrap().as_str() {
                FileChannelMutation::IdentityConflict
            } else if row.revoked {
                FileChannelMutation::Replay
            } else {
                tx.conn.execute(
                    "INSERT INTO file_upload_channel_revocations(
                        company_id, channel_id, revoked_by, revoked_at_ms
                     ) VALUES (?1, ?2, ?3, ?4)",
                    params![
                        command.scope.company_id.as_str(),
                        command.channel_id,
                        command.actor.id.as_str(),
                        command.at_ms
                    ],
                )?;
                FileChannelMutation::Revoked
            }
        } else {
            FileChannelMutation::NotRegistered
        };
        audit_channel(tx.conn, command, AuditAction::RevokeFileChannel, result)?;
        tx.commit()?;
        Ok(result)
    }

    pub fn file_upload_receipt(
        &self,
        company_id: &str,
        intent_id: &str,
    ) -> Result<Option<FileUploadReceipt>, StoreError> {
        read_receipt(&self.conn, company_id, intent_id)
    }

    /// 渠道登记时绑定的目的地目录。HTTP 外调从这里取路径，不从请求体取。
    ///
    /// 撤销后行仍在：调用方先拿到路径再走 `admit`，由 `admit` 报 `Revoked`。
    /// 没有登记行才是 `None`。
    pub fn file_upload_dest_dir(
        &self,
        company_id: &str,
        channel_id: &str,
    ) -> Result<Option<String>, StoreError> {
        Ok(self
            .conn
            .query_row(
                "SELECT dest_dir FROM file_upload_channels
                 WHERE company_id = ?1 AND channel_id = ?2",
                params![company_id, channel_id],
                |row| row.get(0),
            )
            .optional()?)
    }

    pub fn draft_text_for_send_intent(
        &self,
        company_id: &str,
        intent_id: &str,
    ) -> Result<String, StoreError> {
        let text: Option<String> = self
            .conn
            .query_row(
                "SELECT d.text FROM delivery_drafts d
                 JOIN delivery_send_intents i
                   ON i.company_id = d.company_id AND i.draft_id = d.draft_id
                 WHERE i.company_id = ?1 AND i.send_intent_id = ?2",
                params![company_id, intent_id],
                |row| row.get(0),
            )
            .optional()?;
        text.ok_or_else(|| FileUploadError::IntentNotFound.into())
    }

    pub fn admit_file_upload(
        &mut self,
        command: &FileChannelCommand<'_>,
        observation: &DirectoryObservation,
        intent_id: &str,
        now_ms: i64,
    ) -> Result<(), StoreError> {
        let facts = StageFactsPort::new(&self.conn)
            .assemble(command.scope.company_id.as_str(), &command.actor.id)?;
        let uow = self.transaction()?;
        let result = admit_upload(&uow, command, observation, intent_id, &facts, now_ms);
        match result {
            Ok(()) => {
                uow.commit()?;
                Ok(())
            }
            Err(err) => {
                // 证据变化时 recheck 已经把待重审写进同一事务，必须提交。
                if err.as_code() == Some(crate::delivery_send::BLOCKED_CODE) {
                    uow.commit()?;
                }
                Err(err)
            }
        }
    }

    pub fn persist_file_upload(
        &mut self,
        command: &FileChannelCommand<'_>,
        observation: &DirectoryObservation,
        intent_id: &str,
        attempt: &UploadAttempt,
        now_ms: i64,
    ) -> Result<FileUploadReceipt, StoreError> {
        let uow = self.transaction()?;
        match persist_upload(&uow, command, observation, intent_id, attempt, now_ms) {
            Ok(value) => {
                uow.commit()?;
                Ok(value)
            }
            Err(err) => {
                if matches!(
                    err.as_code(),
                    Some("FILE_UPLOAD_DEST_CONFLICT" | "FILE_UPLOAD_WRITE_FAILED")
                ) {
                    uow.commit()?;
                }
                Err(err)
            }
        }
    }
}

fn admit_upload(
    uow: &super::UnitOfWork<'_>,
    command: &FileChannelCommand<'_>,
    observation: &DirectoryObservation,
    intent_id: &str,
    facts: &crate::authorization::StageFacts,
    now_ms: i64,
) -> Result<(), StoreError> {
    admit_channel(uow.conn, command, observation)?;
    let company = command.scope.company_id.as_str();
    let (status, channel, _draft) =
        intent_row(uow.conn, company, intent_id)?.ok_or(FileUploadError::IntentNotFound)?;
    if channel != command.channel_id {
        return Err(FileUploadError::ChannelMismatch {
            intent: channel,
            channel: command.channel_id.to_string(),
        }
        .into());
    }
    if status == "reconciling" {
        return Err(FileUploadError::UnknownNoResend.into());
    }
    if status != "prepared" {
        return Err(crate::delivery_send::SendError::IntentState {
            intent_id: intent_id.to_string(),
            status,
        }
        .into());
    }
    let outbox = uow
        .get_outbox(intent_id, command.channel_id)?
        .ok_or_else(|| crate::delivery_send::SendError::ChannelUnbound {
            intent_id: intent_id.to_string(),
            channel: command.channel_id.to_string(),
        })?;
    if matches!(
        outbox.status,
        EffectStatus::Unknown | EffectStatus::Dispatched
    ) {
        return Err(FileUploadError::UnknownNoResend.into());
    }
    if outbox.status == EffectStatus::Confirmed {
        return Ok(());
    }
    uow.recheck_send_intent(
        company,
        intent_id,
        facts,
        command.actor.id.as_str(),
        command.correlation_id,
        command.at,
        now_ms,
    )?;
    Ok(())
}

fn persist_upload(
    uow: &super::UnitOfWork<'_>,
    command: &FileChannelCommand<'_>,
    observation: &DirectoryObservation,
    intent_id: &str,
    attempt: &UploadAttempt,
    now_ms: i64,
) -> Result<FileUploadReceipt, StoreError> {
    let company = command.scope.company_id.as_str();
    if let Some(existing) = read_receipt(uow.conn, company, intent_id)? {
        return Ok(existing);
    }
    // 写已经发生：回执必须留下。撤销挡在外调前，不挡已完成写入的登记。
    let _ = observation;
    let (status, channel, _) =
        intent_row(uow.conn, company, intent_id)?.ok_or(FileUploadError::IntentNotFound)?;
    if channel != command.channel_id {
        return Err(FileUploadError::ChannelMismatch {
            intent: channel,
            channel: command.channel_id.to_string(),
        }
        .into());
    }
    let outbox = uow
        .get_outbox(intent_id, command.channel_id)?
        .ok_or_else(|| crate::delivery_send::SendError::ChannelUnbound {
            intent_id: intent_id.to_string(),
            channel: command.channel_id.to_string(),
        })?;
    match attempt {
        UploadAttempt::Written {
            dest_file,
            digest,
            bytes,
        }
        | UploadAttempt::AlreadyPresent {
            dest_file,
            digest,
            bytes,
        } => {
            let calls = outbox.attempts.saturating_add(1);
            match uow.conn.execute(
                "INSERT INTO file_upload_receipts(
                    company_id, send_intent_id, channel_id, dest_file,
                    content_sha256, byte_count, outbound_calls, recorded_at_ms
                 ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)",
                params![
                    company,
                    intent_id,
                    command.channel_id,
                    dest_file,
                    digest,
                    *bytes as i64,
                    calls as i64,
                    now_ms
                ],
            ) {
                Ok(_) => {}
                Err(err) if is_unique_violation(&err) => {
                    return read_receipt(uow.conn, company, intent_id)?.ok_or_else(|| {
                        FileUploadError::WriteFailed("回执主键冲突但读不到原行".to_string()).into()
                    });
                }
                Err(err) => return Err(err.into()),
            }
            uow.set_outbox_status(
                intent_id,
                command.channel_id,
                EffectStatus::Confirmed,
                calls,
                now_ms,
                Some(digest),
            )?;
            audit_upload(uow.conn, command, intent_id, "receipt", true, None)?;
            let _ = status;
            Ok(FileUploadReceipt {
                send_intent_id: intent_id.to_string(),
                channel_id: command.channel_id.to_string(),
                dest_file: dest_file.clone(),
                content_sha256: digest.clone(),
                byte_count: *bytes as u64,
                outbound_calls: calls,
                replayed: false,
                delivery_status: "confirmed",
            })
        }
        UploadAttempt::Unreadable { dest_file } => {
            uow.conn.execute(
                "UPDATE delivery_send_intents
                    SET status = 'reconciling',
                        reconcile_note = '文件已写出但读回失败：保持未知，不重发',
                        updated_at_ms = ?3
                 WHERE company_id = ?1 AND send_intent_id = ?2",
                params![company, intent_id, now_ms],
            )?;
            uow.set_outbox_status(
                intent_id,
                command.channel_id,
                EffectStatus::Unknown,
                outbox.attempts.saturating_add(1),
                now_ms,
                Some(dest_file),
            )?;
            audit_upload(uow.conn, command, intent_id, "unknown", true, None)?;
            Err(FileUploadError::WriteFailed(format!(
                "写出后无法读回 {dest_file}：已记 unknown，不得盲重发"
            ))
            .into())
        }
        UploadAttempt::Conflict => {
            uow.set_outbox_status(
                intent_id,
                command.channel_id,
                EffectStatus::Failed,
                outbox.attempts.saturating_add(1),
                now_ms,
                Some("dest-conflict"),
            )?;
            audit_upload(uow.conn, command, intent_id, "failed", true, None)?;
            Err(FileUploadError::DestConflict.into())
        }
        UploadAttempt::WriteFailed(detail) => {
            uow.set_outbox_status(
                intent_id,
                command.channel_id,
                EffectStatus::Failed,
                outbox.attempts.saturating_add(1),
                now_ms,
                Some("write-failed"),
            )?;
            audit_upload(uow.conn, command, intent_id, "failed", true, None)?;
            Err(FileUploadError::WriteFailed(detail.clone()).into())
        }
    }
}
