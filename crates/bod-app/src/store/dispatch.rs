//! 分发意图、分发授权、旧行回填与受理点（P10 1.2—2.1）。
//!
//! 1.2 碰 `delivery_dispatches`：通道 CHECK 由 031 守住。
//! 1.3 碰 027 的四张表：负责人、通道策略、目标授予、逐次批准。
//! 1.4 只读分类旧目标 / 旧发送意图 / 已落库分发：不猜目标、不写授予。
//! 2.1 `accept_delivery_dispatch` 在受理点核六项，缺一即拒且不写 outbox。

use super::*;
use crate::coverage_receipt::CoverageVerdict;
use crate::delivery_dispatch::{
    AcceptDispatchCommand, ChannelPolicy, DispatchAcceptOutcome, DispatchApprovalRow,
    DispatchAuthQuery, DispatchCheckOutcome, DispatchClearance, DispatchError, DispatchRow,
    LegacyDispatchFacts, LegacySendFacts, LegacyTargetFacts, NewChannelPolicy, NewDispatch,
    NewTargetGrant, RecheckDispatchCommand, ResumeDecision, TargetGrantRow, TargetVersionView,
    VersionEvidence, VersionLeg, VersionRecord, approval_id, dispatch_id, resume_dispatch,
    resume_send_intent, resume_target, target_grant_id,
};
use crate::delivery_evidence::asserts_installed;
use crate::delivery_tracking::ObservationKind;
use crate::delivery_tracking::TrackingState;
use rusqlite::{OptionalExtension, params};

impl<'a> UnitOfWork<'a> {
    /// 登记一条分发意图。目标必须已存在（复合外键）；未声明通道由库层 CHECK 拒绝。
    pub fn insert_delivery_dispatch(
        &self,
        command: &NewDispatch,
        now_ms: i64,
    ) -> Result<DispatchRow, StoreError> {
        command.validate().map_err(StoreError::Dispatch)?;
        if self
            .conn
            .query_row(
                "SELECT 1 FROM delivery_targets
                 WHERE company_id = ?1 AND tracking_id = ?2 AND target_id = ?3",
                params![command.company_id, command.tracking_id, command.target_id],
                |_| Ok(()),
            )
            .optional()?
            .is_none()
        {
            return Err(StoreError::Dispatch(DispatchError::TargetNotFound {
                tracking_id: command.tracking_id.clone(),
                target_id: command.target_id.clone(),
            }));
        }
        let id = dispatch_id(command);
        let result = self.conn.execute(
            "INSERT INTO delivery_dispatches (
                dispatch_id, company_id, project_id, tracking_id, target_id,
                artifact_revision, verdict, verdict_evidence_revision, channel,
                dest_environment, dest_identity, accepted_by, created_at_ms
             ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13)",
            params![
                id,
                command.company_id,
                command.project_id,
                command.tracking_id,
                command.target_id,
                command.artifact_revision,
                command.verdict,
                command.verdict_evidence_revision,
                command.channel,
                command.dest_environment,
                command.dest_identity,
                command.actor_id,
                now_ms,
            ],
        );
        if let Err(err) = &result
            && is_undeclared_channel(err)
        {
            return Err(StoreError::Dispatch(DispatchError::UndeclaredChannel(
                command.channel.clone(),
            )));
        }
        result?;
        Ok(DispatchRow {
            dispatch_id: id,
            company_id: command.company_id.clone(),
            project_id: command.project_id.clone(),
            tracking_id: command.tracking_id.clone(),
            target_id: command.target_id.clone(),
            artifact_revision: command.artifact_revision.clone(),
            verdict: command.verdict.clone(),
            verdict_evidence_revision: command.verdict_evidence_revision.clone(),
            channel: command.channel.clone(),
            dest_environment: command.dest_environment.clone(),
            dest_identity: command.dest_identity.clone(),
            accepted_by: command.actor_id.clone(),
            created_at_ms: now_ms,
        })
    }

    /// 受理点：六项齐全才落行。缺任何一项都回滚，不留下可外调意图。
    pub fn accept_delivery_dispatch(
        &self,
        command: &AcceptDispatchCommand,
        now_ms: i64,
    ) -> Result<DispatchAcceptOutcome, StoreError> {
        let dispatch = &command.dispatch;
        dispatch.validate().map_err(StoreError::Dispatch)?;
        let view = crate::store::delivery::tracking_view(
            self.conn,
            &dispatch.company_id,
            &dispatch.tracking_id,
        )?
        .ok_or_else(|| {
            StoreError::Dispatch(DispatchError::TrackingNotFound {
                tracking_id: dispatch.tracking_id.clone(),
            })
        })?;
        if view.tracking.state == TrackingState::Closed {
            return Err(StoreError::Dispatch(DispatchError::TrackingClosed {
                tracking_id: dispatch.tracking_id.clone(),
            }));
        }
        if view.tracking.project_id != dispatch.project_id {
            return Err(StoreError::Dispatch(DispatchError::ProjectMismatch {
                tracking_project: view.tracking.project_id.clone(),
                presented: dispatch.project_id.clone(),
            }));
        }
        let target = view
            .targets
            .iter()
            .find(|item| item.target.target_id == dispatch.target_id)
            .ok_or_else(|| {
                StoreError::Dispatch(DispatchError::TargetNotFound {
                    tracking_id: dispatch.tracking_id.clone(),
                    target_id: dispatch.target_id.clone(),
                })
            })?;
        let current_verdict = target.verdict.as_str().to_string();
        if !matches!(target.verdict, CoverageVerdict::Covered { .. }) {
            return Err(StoreError::Dispatch(DispatchError::VerdictMissing {
                target_id: dispatch.target_id.clone(),
                current: current_verdict,
            }));
        }
        if dispatch.verdict != current_verdict {
            return Err(StoreError::Dispatch(DispatchError::VerdictMismatch {
                current: current_verdict,
                presented: dispatch.verdict.clone(),
            }));
        }
        let current_evidence = target.evidence_revision.clone().unwrap_or_default();
        if dispatch.verdict_evidence_revision != current_evidence {
            return Err(StoreError::Dispatch(
                DispatchError::EvidenceRevisionMismatch {
                    current: current_evidence,
                    presented: dispatch.verdict_evidence_revision.clone(),
                },
            ));
        }
        let accepted: Option<String> = self
            .conn
            .query_row(
                "SELECT a.acceptance_id FROM acceptances a
                 JOIN artifacts art
                   ON art.uid = a.artifact_id AND art.company_id = a.company_id
                 WHERE a.company_id = ?1 AND art.project_id = ?2
                   AND a.artifact_revision = ?3
                   AND a.decision IN ('accepted', 'auto_accepted')
                   AND a.superseded_by IS NULL
                 LIMIT 1",
                params![
                    dispatch.company_id,
                    dispatch.project_id,
                    dispatch.artifact_revision
                ],
                |row| row.get(0),
            )
            .optional()?;
        if accepted.is_none() {
            return Err(StoreError::Dispatch(DispatchError::ArtifactNotAccepted {
                artifact_revision: dispatch.artifact_revision.clone(),
            }));
        }
        inspect_dispatch_authorization(
            self.conn,
            &DispatchAuthQuery {
                company_id: dispatch.company_id.clone(),
                project_id: dispatch.project_id.clone(),
                tracking_id: dispatch.tracking_id.clone(),
                target_id: dispatch.target_id.clone(),
                channel: dispatch.channel.clone(),
                dest_environment: dispatch.dest_environment.clone(),
                dest_identity: dispatch.dest_identity.clone(),
            },
        )?;
        let inserted = self.insert_delivery_dispatch(dispatch, now_ms);
        let (row, replayed) = match inserted {
            Ok(row) => (row, false),
            Err(StoreError::Sql(err)) if is_unique_violation(&err) => {
                let id = dispatch_id(dispatch);
                let row = load_delivery_dispatch(self.conn, &dispatch.company_id, &id)?
                    .ok_or(StoreError::Sql(err))?;
                (row, true)
            }
            Err(err) => return Err(err),
        };
        self.ensure_dispatch_review(&row.company_id, &row.dispatch_id, now_ms)?;
        if !replayed {
            let event = crate::audit_log::AuditEvent::for_write(
                dispatch.company_id.as_str(),
                command.correlation_id.as_str(),
                crate::domain::DomainId::new(dispatch.actor_id.as_str()),
                crate::audit_log::AuditAction::CreateDispatch,
                crate::domain::Scope {
                    company_id: crate::domain::DomainId::new(dispatch.company_id.as_str()),
                    project_id: Some(crate::domain::DomainId::new(dispatch.project_id.as_str())),
                    issue_id: None,
                },
                format!(
                    "{} {} -> {}:{}",
                    dispatch.target_id,
                    dispatch.artifact_revision,
                    dispatch.dest_environment,
                    dispatch.dest_identity
                )
                .as_str(),
                command.decided_at.as_str(),
            )
            .map_err(StoreError::Audit)?;
            self.append_audit_event(&event, now_ms)?;
        }
        Ok(DispatchAcceptOutcome {
            dispatch_id: row.dispatch_id,
            project_id: row.project_id,
            tracking_id: row.tracking_id,
            target_id: row.target_id,
            artifact_revision: row.artifact_revision,
            verdict: row.verdict,
            verdict_evidence_revision: row.verdict_evidence_revision,
            channel: row.channel,
            dest_environment: row.dest_environment,
            dest_identity: row.dest_identity,
            replayed,
        })
    }

    fn ensure_dispatch_review(
        &self,
        company_id: &str,
        dispatch_id: &str,
        now_ms: i64,
    ) -> Result<(), StoreError> {
        self.conn.execute(
            "INSERT INTO delivery_dispatch_reviews (
                dispatch_id, company_id, status, block_reason, checked_at_ms)
             VALUES (?1, ?2, 'prepared', '', ?3)
             ON CONFLICT(dispatch_id) DO NOTHING",
            params![dispatch_id, company_id, now_ms],
        )?;
        Ok(())
    }

    /// 出站前按原绑定重装当前事实。通道策略或判定失效则转待复核并写审计。
    pub fn recheck_delivery_dispatch(
        &self,
        command: &RecheckDispatchCommand,
        now_ms: i64,
    ) -> Result<DispatchCheckOutcome, StoreError> {
        let row = load_delivery_dispatch(self.conn, &command.company_id, &command.dispatch_id)?
            .ok_or_else(|| {
                StoreError::Dispatch(DispatchError::IntentNotFound {
                    dispatch_id: command.dispatch_id.clone(),
                })
            })?;
        self.ensure_dispatch_review(&row.company_id, &row.dispatch_id, now_ms)?;
        let status: String = self.conn.query_row(
            "SELECT status FROM delivery_dispatch_reviews
             WHERE company_id = ?1 AND dispatch_id = ?2",
            params![row.company_id, row.dispatch_id],
            |row| row.get(0),
        )?;
        if status != "prepared" {
            return Err(StoreError::Dispatch(DispatchError::IntentState {
                dispatch_id: row.dispatch_id,
                status,
            }));
        }
        let reason = self.dispatch_recheck_failure(&row)?;
        if let Some(reason) = reason {
            self.mark_dispatch_blocked(
                &row,
                &command.actor_id,
                &command.correlation_id,
                &command.decided_at,
                &reason,
                now_ms,
            )?;
            return Err(StoreError::Dispatch(DispatchError::Blocked {
                dispatch_id: row.dispatch_id,
                reason,
            }));
        }
        self.conn.execute(
            "UPDATE delivery_dispatch_reviews
                SET checked_at_ms = ?3
              WHERE company_id = ?1 AND dispatch_id = ?2 AND status = 'prepared'",
            params![row.company_id, row.dispatch_id, now_ms],
        )?;
        Ok(DispatchCheckOutcome {
            dispatch_id: row.dispatch_id,
            status: "prepared".to_string(),
            ready: true,
            note: "重验通过；本仓没有渠道调用点，本次未外发。渠道结果须另行查证。".to_string(),
        })
    }

    fn dispatch_recheck_failure(&self, row: &DispatchRow) -> Result<Option<String>, StoreError> {
        let view =
            crate::store::delivery::tracking_view(self.conn, &row.company_id, &row.tracking_id)?;
        let Some(view) = view else {
            return Ok(Some(
                DispatchError::TrackingNotFound {
                    tracking_id: row.tracking_id.clone(),
                }
                .explain(),
            ));
        };
        let Some(target) = view
            .targets
            .iter()
            .find(|item| item.target.target_id == row.target_id)
        else {
            return Ok(Some(
                DispatchError::TargetNotFound {
                    tracking_id: row.tracking_id.clone(),
                    target_id: row.target_id.clone(),
                }
                .explain(),
            ));
        };
        let current_verdict = target.verdict.as_str().to_string();
        if !matches!(target.verdict, CoverageVerdict::Covered { .. }) {
            return Ok(Some(
                DispatchError::VerdictMissing {
                    target_id: row.target_id.clone(),
                    current: current_verdict,
                }
                .explain(),
            ));
        }
        let current_evidence = target.evidence_revision.clone().unwrap_or_default();
        if row.verdict_evidence_revision != current_evidence {
            return Ok(Some(
                DispatchError::EvidenceRevisionMismatch {
                    current: current_evidence,
                    presented: row.verdict_evidence_revision.clone(),
                }
                .explain(),
            ));
        }
        match inspect_dispatch_authorization(
            self.conn,
            &DispatchAuthQuery {
                company_id: row.company_id.clone(),
                project_id: row.project_id.clone(),
                tracking_id: row.tracking_id.clone(),
                target_id: row.target_id.clone(),
                channel: row.channel.clone(),
                dest_environment: row.dest_environment.clone(),
                dest_identity: row.dest_identity.clone(),
            },
        ) {
            Ok(_) => Ok(None),
            Err(StoreError::Dispatch(err)) => Ok(Some(err.explain())),
            Err(err) => Err(err),
        }
    }

    fn mark_dispatch_blocked(
        &self,
        row: &DispatchRow,
        actor_id: &str,
        correlation_id: &str,
        decided_at: &str,
        reason: &str,
        now_ms: i64,
    ) -> Result<(), StoreError> {
        self.conn.execute(
            "UPDATE delivery_dispatch_reviews
                SET status = 'pending-review', block_reason = ?3, checked_at_ms = ?4
              WHERE company_id = ?1 AND dispatch_id = ?2",
            params![row.company_id, row.dispatch_id, reason, now_ms],
        )?;
        let event = crate::audit_log::AuditEvent::for_write(
            row.company_id.as_str(),
            correlation_id,
            crate::domain::DomainId::new(actor_id),
            crate::audit_log::AuditAction::BlockDispatch,
            crate::domain::Scope {
                company_id: crate::domain::DomainId::new(row.company_id.as_str()),
                project_id: Some(crate::domain::DomainId::new(row.project_id.as_str())),
                issue_id: None,
            },
            reason,
            decided_at,
        )
        .map_err(StoreError::Audit)?;
        self.append_audit_event(&event, now_ms)?;
        Ok(())
    }
}

impl SqliteStore {
    pub fn get_delivery_dispatch(
        &self,
        company_id: &str,
        dispatch_id: &str,
    ) -> Result<Option<DispatchRow>, StoreError> {
        load_delivery_dispatch(&self.conn, company_id, dispatch_id)
    }

    /// 分发前核验：策略 → 目标授予 →（若需要）批准。三项分开失败。
    pub fn inspect_dispatch_authorization(
        &self,
        query: &DispatchAuthQuery,
    ) -> Result<DispatchClearance, StoreError> {
        inspect_dispatch_authorization(&self.conn, query)
    }

    /// 旧目标与旧意图的回填判据。只读：不猜目标、不写授予、不把发送意图变成分发。
    pub fn inspect_legacy_dispatch(
        &self,
        company_id: &str,
    ) -> Result<Vec<ResumeDecision>, StoreError> {
        inspect_legacy_dispatch(&self.conn, company_id)
    }

    /// 目标级「验收过哪版 / 分发过哪版 / 生效哪版」。只读，不写结论表。
    pub fn dispatch_version_view(
        &self,
        company_id: &str,
        tracking_id: &str,
        target_id: &str,
    ) -> Result<Option<TargetVersionView>, StoreError> {
        dispatch_version_view(&self.conn, company_id, tracking_id, target_id)
    }
}

impl<'a> UnitOfWork<'a> {
    /// 登记项目负责人。必须已经是 `project_members` 里的生效成员。
    pub fn insert_project_owner(
        &self,
        company_id: &str,
        project_id: &str,
        principal_id: &str,
        now_ms: i64,
    ) -> Result<(), StoreError> {
        let member_active: Option<i64> = self
            .conn
            .query_row(
                "SELECT active FROM project_members
                 WHERE company_id = ?1 AND project_id = ?2 AND principal_id = ?3",
                params![company_id, project_id, principal_id],
                |row| row.get(0),
            )
            .optional()?;
        if member_active != Some(1) {
            return Err(StoreError::Dispatch(DispatchError::NotProjectMember {
                principal_id: principal_id.to_string(),
            }));
        }
        let revision: i64 = self.conn.query_row(
            "SELECT COALESCE(MAX(revision), 0) + 1 FROM project_owners
             WHERE company_id = ?1 AND project_id = ?2",
            params![company_id, project_id],
            |row| row.get(0),
        )?;
        self.conn.execute(
            "INSERT INTO project_owners (
                company_id, project_id, principal_id, revision, active, updated_at_ms)
             VALUES (?1, ?2, ?3, ?4, 1, ?5)
             ON CONFLICT(company_id, project_id, principal_id) DO UPDATE SET
                active = 1, revision = excluded.revision, updated_at_ms = excluded.updated_at_ms",
            params![company_id, project_id, principal_id, revision, now_ms],
        )?;
        Ok(())
    }

    /// 写入项目通道策略。维护人必须是生效负责人；策略行本身不存维护人。
    pub fn put_channel_policy(
        &self,
        policy: &NewChannelPolicy,
        actor_id: &str,
        now_ms: i64,
    ) -> Result<ChannelPolicy, StoreError> {
        require_declared_channel(&policy.channel)?;
        require_active_owner(self.conn, &policy.company_id, &policy.project_id, actor_id)?;
        let revision: i64 = self.conn.query_row(
            "SELECT COALESCE(MAX(revision), 0) + 1 FROM project_channel_policies
             WHERE company_id = ?1 AND project_id = ?2 AND channel = ?3",
            params![&policy.company_id, &policy.project_id, &policy.channel],
            |row| row.get(0),
        )?;
        self.conn.execute(
            "INSERT INTO project_channel_policies (
                company_id, project_id, channel, enabled, requires_approval, revision, updated_at_ms)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)
             ON CONFLICT(company_id, project_id, channel) DO UPDATE SET
                enabled = excluded.enabled,
                requires_approval = excluded.requires_approval,
                revision = excluded.revision,
                updated_at_ms = excluded.updated_at_ms",
            params![
                &policy.company_id,
                &policy.project_id,
                &policy.channel,
                policy.enabled as i64,
                policy.requires_approval as i64,
                revision,
                now_ms,
            ],
        )?;
        Ok(ChannelPolicy {
            company_id: policy.company_id.clone(),
            project_id: policy.project_id.clone(),
            channel: policy.channel.clone(),
            enabled: policy.enabled,
            requires_approval: policy.requires_approval,
            revision: revision as u64,
            updated_at_ms: now_ms,
        })
    }

    /// 授予一个目标+目的地。授予人必须是生效负责人。
    pub fn insert_dispatch_target_grant(
        &self,
        grant: &NewTargetGrant,
        now_ms: i64,
    ) -> Result<TargetGrantRow, StoreError> {
        require_declared_channel(&grant.channel)?;
        if grant.dest_environment.trim().is_empty() {
            return Err(StoreError::Dispatch(DispatchError::BlankField(
                "dest_environment",
            )));
        }
        if grant.dest_identity.trim().is_empty() {
            return Err(StoreError::Dispatch(DispatchError::BlankField(
                "dest_identity",
            )));
        }
        require_active_owner(
            self.conn,
            &grant.company_id,
            &grant.project_id,
            &grant.granted_by,
        )?;
        if self
            .conn
            .query_row(
                "SELECT 1 FROM delivery_targets
                 WHERE company_id = ?1 AND tracking_id = ?2 AND target_id = ?3",
                params![grant.company_id, grant.tracking_id, grant.target_id],
                |_| Ok(()),
            )
            .optional()?
            .is_none()
        {
            return Err(StoreError::Dispatch(DispatchError::TargetNotFound {
                tracking_id: grant.tracking_id.clone(),
                target_id: grant.target_id.clone(),
            }));
        }
        let id = target_grant_id(grant);
        self.conn.execute(
            "INSERT INTO dispatch_target_grants (
                grant_id, company_id, project_id, tracking_id, target_id, channel,
                dest_environment, dest_identity, granted_by, revision, active, updated_at_ms)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, 1, 1, ?10)
             ON CONFLICT(grant_id) DO UPDATE SET
                active = 1, granted_by = excluded.granted_by,
                revision = dispatch_target_grants.revision + 1,
                updated_at_ms = excluded.updated_at_ms",
            params![
                id,
                grant.company_id,
                grant.project_id,
                grant.tracking_id,
                grant.target_id,
                grant.channel,
                grant.dest_environment,
                grant.dest_identity,
                grant.granted_by,
                now_ms,
            ],
        )?;
        load_target_grant(self.conn, &grant.company_id, &id)?.ok_or_else(|| {
            StoreError::Dispatch(DispatchError::TargetUnauthorized {
                target_id: grant.target_id.clone(),
            })
        })
    }

    /// 留下一次批准。批准人必须是生效负责人；批准对象是已有的目标授予。
    pub fn insert_dispatch_approval(
        &self,
        company_id: &str,
        project_id: &str,
        grant_id: &str,
        approver_id: &str,
        note: &str,
        decided_at_ms: i64,
    ) -> Result<DispatchApprovalRow, StoreError> {
        require_active_owner(self.conn, company_id, project_id, approver_id)?;
        let grant_exists: Option<i64> = self
            .conn
            .query_row(
                "SELECT active FROM dispatch_target_grants
                 WHERE company_id = ?1 AND grant_id = ?2",
                params![company_id, grant_id],
                |row| row.get(0),
            )
            .optional()?;
        if grant_exists != Some(1) {
            return Err(StoreError::Dispatch(DispatchError::TargetUnauthorized {
                target_id: grant_id.to_string(),
            }));
        }
        let id = approval_id(company_id, grant_id, approver_id, decided_at_ms);
        self.conn.execute(
            "INSERT INTO dispatch_approvals (
                approval_id, company_id, project_id, grant_id, approver_id, decided_at_ms, note)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)
             ON CONFLICT(approval_id) DO NOTHING",
            params![
                id,
                company_id,
                project_id,
                grant_id,
                approver_id,
                decided_at_ms,
                note,
            ],
        )?;
        Ok(DispatchApprovalRow {
            approval_id: id,
            company_id: company_id.to_string(),
            project_id: project_id.to_string(),
            grant_id: grant_id.to_string(),
            approver_id: approver_id.to_string(),
            decided_at_ms,
            note: note.to_string(),
        })
    }
}

fn require_declared_channel(channel: &str) -> Result<(), StoreError> {
    crate::delivery_dispatch::DispatchChannel::parse(channel)
        .ok_or_else(|| StoreError::Dispatch(DispatchError::UndeclaredChannel(channel.to_string())))
        .map(|_| ())
}

fn require_active_owner(
    conn: &Connection,
    company_id: &str,
    project_id: &str,
    principal_id: &str,
) -> Result<(), StoreError> {
    let active: Option<i64> = conn
        .query_row(
            "SELECT active FROM project_owners
             WHERE company_id = ?1 AND project_id = ?2 AND principal_id = ?3",
            params![company_id, project_id, principal_id],
            |row| row.get(0),
        )
        .optional()?;
    if active == Some(1) {
        Ok(())
    } else {
        Err(StoreError::Dispatch(DispatchError::NotProjectOwner {
            principal_id: principal_id.to_string(),
        }))
    }
}

fn load_target_grant(
    conn: &Connection,
    company_id: &str,
    grant_id: &str,
) -> Result<Option<TargetGrantRow>, StoreError> {
    Ok(conn
        .query_row(
            "SELECT grant_id, company_id, project_id, tracking_id, target_id, channel,
                    dest_environment, dest_identity, granted_by, revision, active, updated_at_ms
             FROM dispatch_target_grants
             WHERE company_id = ?1 AND grant_id = ?2",
            params![company_id, grant_id],
            |row| {
                Ok(TargetGrantRow {
                    grant_id: row.get(0)?,
                    company_id: row.get(1)?,
                    project_id: row.get(2)?,
                    tracking_id: row.get(3)?,
                    target_id: row.get(4)?,
                    channel: row.get(5)?,
                    dest_environment: row.get(6)?,
                    dest_identity: row.get(7)?,
                    granted_by: row.get(8)?,
                    revision: row.get::<_, i64>(9)? as u64,
                    active: row.get::<_, i64>(10)? == 1,
                    updated_at_ms: row.get(11)?,
                })
            },
        )
        .optional()?)
}

fn inspect_dispatch_authorization(
    conn: &Connection,
    query: &DispatchAuthQuery,
) -> Result<DispatchClearance, StoreError> {
    require_declared_channel(&query.channel)?;
    let policy: Option<(i64, i64)> = conn
        .query_row(
            "SELECT enabled, requires_approval FROM project_channel_policies
             WHERE company_id = ?1 AND project_id = ?2 AND channel = ?3",
            params![&query.company_id, &query.project_id, &query.channel],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )
        .optional()?;
    match policy {
        None => {
            return Err(StoreError::Dispatch(DispatchError::PolicyMissing {
                project_id: query.project_id.clone(),
                channel: query.channel.clone(),
            }));
        }
        Some((0, _)) => {
            return Err(StoreError::Dispatch(DispatchError::PolicyDisabled {
                project_id: query.project_id.clone(),
                channel: query.channel.clone(),
            }));
        }
        Some((_, _)) => {}
    }
    let requires_approval = policy.map(|(_, req)| req == 1).unwrap_or(true);
    let grant: Option<(String, i64)> = conn
        .query_row(
            "SELECT grant_id, active FROM dispatch_target_grants
             WHERE company_id = ?1 AND project_id = ?2
               AND tracking_id = ?3 AND target_id = ?4
               AND channel = ?5 AND dest_environment = ?6 AND dest_identity = ?7",
            params![
                &query.company_id,
                &query.project_id,
                &query.tracking_id,
                &query.target_id,
                &query.channel,
                &query.dest_environment,
                &query.dest_identity,
            ],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )
        .optional()?;
    let grant_id = match grant {
        Some((id, 1)) => id,
        _ => {
            return Err(StoreError::Dispatch(DispatchError::TargetUnauthorized {
                target_id: query.target_id.clone(),
            }));
        }
    };
    if !requires_approval {
        return Ok(DispatchClearance {
            grant_id,
            approval_id: None,
        });
    }
    let approval: Option<String> = conn
        .query_row(
            "SELECT approval_id FROM dispatch_approvals
             WHERE company_id = ?1 AND grant_id = ?2
             ORDER BY decided_at_ms, approval_id LIMIT 1",
            params![&query.company_id, grant_id],
            |row| row.get(0),
        )
        .optional()?;
    match approval {
        Some(approval_id) => Ok(DispatchClearance {
            grant_id,
            approval_id: Some(approval_id),
        }),
        None => Err(StoreError::Dispatch(DispatchError::ApprovalRequired {
            grant_id,
        })),
    }
}

fn load_delivery_dispatch(
    conn: &Connection,
    company_id: &str,
    dispatch_id: &str,
) -> Result<Option<DispatchRow>, StoreError> {
    Ok(conn
        .query_row(
            "SELECT dispatch_id, company_id, project_id, tracking_id, target_id,
                    artifact_revision, verdict, verdict_evidence_revision, channel,
                    dest_environment, dest_identity, accepted_by, created_at_ms
             FROM delivery_dispatches
             WHERE company_id = ?1 AND dispatch_id = ?2",
            params![company_id, dispatch_id],
            |row| {
                Ok(DispatchRow {
                    dispatch_id: row.get(0)?,
                    company_id: row.get(1)?,
                    project_id: row.get(2)?,
                    tracking_id: row.get(3)?,
                    target_id: row.get(4)?,
                    artifact_revision: row.get(5)?,
                    verdict: row.get(6)?,
                    verdict_evidence_revision: row.get(7)?,
                    channel: row.get(8)?,
                    dest_environment: row.get(9)?,
                    dest_identity: row.get(10)?,
                    accepted_by: row.get(11)?,
                    created_at_ms: row.get(12)?,
                })
            },
        )
        .optional()?)
}

fn inspect_legacy_dispatch(
    conn: &Connection,
    company_id: &str,
) -> Result<Vec<ResumeDecision>, StoreError> {
    let mut decisions = Vec::new();
    {
        let mut stmt = conn.prepare(
            "SELECT i.send_intent_id, i.tracking_id, i.status, b.target_id,
                    (SELECT COUNT(*) FROM delivery_targets t
                      WHERE t.company_id = i.company_id AND t.tracking_id = i.tracking_id),
                    CASE WHEN b.target_id IS NULL OR length(trim(b.target_id)) = 0 THEN 0
                         ELSE EXISTS(
                            SELECT 1 FROM delivery_targets t
                             WHERE t.company_id = i.company_id
                               AND t.tracking_id = i.tracking_id
                               AND t.target_id = b.target_id)
                    END,
                    EXISTS(
                        SELECT 1 FROM outbox_deliveries o
                         WHERE o.company_id = i.company_id
                           AND o.event_or_command_id = i.send_intent_id)
             FROM delivery_send_intents i
             LEFT JOIN delivery_send_intent_bindings b
               ON b.company_id = i.company_id AND b.send_intent_id = i.send_intent_id
             WHERE i.company_id = ?1
             ORDER BY i.send_intent_id",
        )?;
        let rows = stmt.query_map(params![company_id], |row| {
            let bound: Option<String> = row.get(3)?;
            Ok(LegacySendFacts {
                send_intent_id: row.get(0)?,
                tracking_id: row.get(1)?,
                status: row.get(2)?,
                bound_target_id: bound,
                tracking_target_count: row.get::<_, i64>(4)? as u64,
                bound_target_exists: row.get::<_, i64>(5)? == 1,
                outbound_recorded: row.get::<_, i64>(6)? == 1,
            })
        })?;
        for row in rows {
            decisions.push(resume_send_intent(&row?));
        }
    }
    {
        let mut stmt = conn.prepare(
            "SELECT t.target_id, t.tracking_id, t.environment,
                    EXISTS(
                        SELECT 1 FROM dispatch_target_grants g
                         WHERE g.company_id = t.company_id
                           AND g.tracking_id = t.tracking_id
                           AND g.target_id = t.target_id
                           AND g.active = 1)
             FROM delivery_targets t
             WHERE t.company_id = ?1
             ORDER BY t.target_id",
        )?;
        let rows = stmt.query_map(params![company_id], |row| {
            Ok(LegacyTargetFacts {
                target_id: row.get(0)?,
                tracking_id: row.get(1)?,
                environment: row.get(2)?,
                has_active_grant: row.get::<_, i64>(3)? == 1,
            })
        })?;
        for row in rows {
            if let Some(decision) = resume_target(&row?) {
                decisions.push(decision);
            }
        }
    }
    {
        let mut stmt = conn.prepare(
            "SELECT d.dispatch_id, d.target_id,
                    EXISTS(
                        SELECT 1 FROM delivery_targets t
                         WHERE t.company_id = d.company_id
                           AND t.tracking_id = d.tracking_id
                           AND t.target_id = d.target_id),
                    EXISTS(
                        SELECT 1 FROM outbox_deliveries o
                         WHERE o.company_id = d.company_id
                           AND o.event_or_command_id = d.dispatch_id)
             FROM delivery_dispatches d
             WHERE d.company_id = ?1
             ORDER BY d.dispatch_id",
        )?;
        let rows = stmt.query_map(params![company_id], |row| {
            Ok(LegacyDispatchFacts {
                dispatch_id: row.get(0)?,
                target_id: row.get(1)?,
                target_exists: row.get::<_, i64>(2)? == 1,
                outbound_recorded: row.get::<_, i64>(3)? == 1,
            })
        })?;
        for row in rows {
            decisions.push(resume_dispatch(&row?));
        }
    }
    Ok(decisions)
}

fn dispatch_version_view(
    conn: &Connection,
    company_id: &str,
    tracking_id: &str,
    target_id: &str,
) -> Result<Option<TargetVersionView>, StoreError> {
    let view = crate::store::delivery::tracking_view(conn, company_id, tracking_id)?;
    let Some(view) = view else {
        return Ok(None);
    };
    let Some(target) = view
        .targets
        .iter()
        .find(|item| item.target.target_id == target_id)
        .map(|item| item.target.clone())
    else {
        return Ok(None);
    };
    let accepted = accepted_versions(conn, company_id, &view.tracking.project_id, &target)?;
    let dispatched = dispatched_versions(conn, company_id, tracking_id, target_id)?;
    let effective = effective_versions(conn, company_id, tracking_id, target_id)?;
    Ok(Some(TargetVersionView {
        company_id: company_id.to_string(),
        project_id: view.tracking.project_id,
        tracking_id: tracking_id.to_string(),
        target_id: target.target_id,
        customer_id: target.customer_id,
        environment: target.environment,
        accepted,
        dispatched,
        effective,
    }))
}

fn accepted_versions(
    conn: &Connection,
    company_id: &str,
    project_id: &str,
    target: &crate::delivery_tracking::TargetRow,
) -> Result<VersionEvidence, StoreError> {
    let mut stmt = conn.prepare(
        "SELECT a.acceptance_id, a.artifact_revision, a.decision, a.superseded_by
           FROM acceptances a
           JOIN artifacts ar
             ON ar.company_id = a.company_id AND ar.uid = a.artifact_id
          WHERE a.company_id = ?1 AND ar.project_id = ?2 AND a.target_environment = ?3
            AND a.decision IN ('accepted', 'auto_accepted')
          ORDER BY a.accepted_at_ms DESC, a.acceptance_id ASC",
    )?;
    let rows = stmt
        .query_map(
            params![company_id, project_id, &target.environment],
            |row| {
                Ok((
                    row.get::<_, String>(0)?,
                    row.get::<_, String>(1)?,
                    row.get::<_, String>(2)?,
                    row.get::<_, Option<String>>(3)?,
                ))
            },
        )?
        .collect::<Result<Vec<_>, _>>()?;
    if rows.is_empty() {
        return Ok(VersionEvidence::absent(
            VersionLeg::Accepted,
            format!(
                "项目 {project_id} 下没有针对环境 {} 的生效接受记录",
                target.environment
            ),
        ));
    }
    let versions: Vec<VersionRecord> = rows
        .iter()
        .map(|(id, revision, decision, superseded)| {
            let superseded = superseded
                .as_deref()
                .map(|value| format!(" superseded_by={value}"))
                .unwrap_or_default();
            VersionRecord {
                revision: revision.clone(),
                id: id.clone(),
                detail: format!("decision={decision}{superseded}"),
            }
        })
        .collect();
    let same_environment: i64 = conn.query_row(
        "SELECT COUNT(*)
           FROM delivery_targets g
           JOIN delivery_tracking t
             ON t.company_id = g.company_id AND t.tracking_id = g.tracking_id
          WHERE g.company_id = ?1 AND t.project_id = ?2 AND g.environment = ?3",
        params![company_id, project_id, &target.environment],
        |row| row.get(0),
    )?;
    if same_environment > 1 {
        return Ok(VersionEvidence::ambiguous(
            VersionLeg::Accepted,
            format!(
                "项目 {project_id} 内在环境 {} 上有 {same_environment} 个目标；\
                 验收只到环境，无法唯一归到 {}",
                target.environment, target.target_id
            ),
            versions,
        ));
    }
    Ok(VersionEvidence::found(
        VersionLeg::Accepted,
        versions,
        Some(format!(
            "同一项目内环境 {} 只有本目标一个，验收版本可归到 {}",
            target.environment, target.target_id
        )),
    ))
}

fn dispatched_versions(
    conn: &Connection,
    company_id: &str,
    tracking_id: &str,
    target_id: &str,
) -> Result<VersionEvidence, StoreError> {
    let mut stmt = conn.prepare(
        "SELECT d.dispatch_id, d.artifact_revision, d.dest_environment, d.dest_identity,
                COALESCE(r.status, 'prepared')
           FROM delivery_dispatches d
      LEFT JOIN delivery_dispatch_reviews r
             ON r.company_id = d.company_id AND r.dispatch_id = d.dispatch_id
          WHERE d.company_id = ?1 AND d.tracking_id = ?2 AND d.target_id = ?3
          ORDER BY d.created_at_ms DESC, d.dispatch_id ASC",
    )?;
    let rows = stmt
        .query_map(params![company_id, tracking_id, target_id], |row| {
            Ok((
                row.get::<_, String>(0)?,
                row.get::<_, String>(1)?,
                row.get::<_, String>(2)?,
                row.get::<_, String>(3)?,
                row.get::<_, String>(4)?,
            ))
        })?
        .collect::<Result<Vec<_>, _>>()?;
    if rows.is_empty() {
        return Ok(VersionEvidence::absent(
            VersionLeg::Dispatched,
            "本目标没有制品分发意图（发送意图不算分发）",
        ));
    }
    let versions = rows
        .into_iter()
        .map(|(id, revision, env, dest, status)| VersionRecord {
            revision,
            id,
            detail: format!("dest={env}:{dest} status={status}"),
        })
        .collect();
    Ok(VersionEvidence::found(
        VersionLeg::Dispatched,
        versions,
        Some("分发意图按目标外键唯一归属；受理成功不等于已送达".to_string()),
    ))
}

fn effective_versions(
    conn: &Connection,
    company_id: &str,
    tracking_id: &str,
    target_id: &str,
) -> Result<VersionEvidence, StoreError> {
    let mut stmt = conn.prepare(
        "SELECT observation_id, kind, artifact_revision
           FROM delivery_observations
          WHERE company_id = ?1 AND tracking_id = ?2 AND target_id = ?3
          ORDER BY observed_at_ms DESC, recorded_at_ms DESC, observation_id DESC",
    )?;
    let rows = stmt
        .query_map(params![company_id, tracking_id, target_id], |row| {
            Ok((
                row.get::<_, String>(0)?,
                row.get::<_, String>(1)?,
                row.get::<_, Option<String>>(2)?,
            ))
        })?
        .collect::<Result<Vec<_>, _>>()?;
    if rows.is_empty() {
        return Ok(VersionEvidence::absent(
            VersionLeg::Effective,
            "本目标上没有任何观察",
        ));
    }
    let mut installed = Vec::new();
    let mut listed = Vec::new();
    for (id, kind_text, revision) in rows {
        let kind = ObservationKind::parse(&kind_text).map_err(StoreError::Delivery)?;
        let revision = revision.unwrap_or_default();
        listed.push(VersionRecord {
            revision: revision.clone(),
            id: id.clone(),
            detail: format!("kind={}", kind.as_str()),
        });
        if asserts_installed(kind) {
            installed.push((id, revision));
        }
    }
    let with_version: Vec<VersionRecord> = installed
        .iter()
        .filter(|(_, revision)| !revision.trim().is_empty())
        .map(|(id, revision)| VersionRecord {
            revision: revision.clone(),
            id: id.clone(),
            detail: "声称已装上的观察".to_string(),
        })
        .collect();
    if !with_version.is_empty() {
        return Ok(VersionEvidence::found(
            VersionLeg::Effective,
            with_version,
            Some("生效版本只认带制品修订的部署或补证；回滚不点亮这一组".to_string()),
        ));
    }
    if installed.is_empty() {
        return Ok(VersionEvidence::absent_with_refs(
            VersionLeg::Effective,
            "只有回滚观察，没有任何声称已装上的观察：回滚证明撤下过，不证明当前生效",
            listed,
        ));
    }
    Ok(VersionEvidence::absent_with_refs(
        VersionLeg::Effective,
        "有声称已装上的观察，但没有制品版本，无法回答生效哪版",
        listed,
    ))
}

fn is_undeclared_channel(err: &rusqlite::Error) -> bool {
    let text = err.to_string();
    text.contains("delivery_dispatches_channel_is_declared")
}
