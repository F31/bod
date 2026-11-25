//! 部署纠正的受理与读回（P11 2.2）。
//!
//! 库层（032）已经能拦：原动作不存在、目标与原动作不一致、授予已停用或对不上、
//! 批准跨授予借用、同幂等键重复、事后改写删除。这里补的是**库层拦不了**的三件：
//!
//! 1. 「原动作结果未知则先对账」——事实源是 `outbox_deliveries`（design D8）；
//! 2. 「策略是否要求逐次批准」——`requires_approval` 在 027 的策略表，跨表判定；
//! 3. 「同键不同内容」——唯一索引只说「键重了」，说不出「是重放还是复用键」。
//!
//! 受理不写 outbox：登记纠正意图不是出站，出站要等第一个真实渠道适配器（D3 / D7）。

use super::{SqliteStore, StoreError, UnitOfWork, is_unique_violation};
use crate::delivery_deploy_correction::{
    AcceptDeployCorrectionCommand, DeployCorrectionError, DeployCorrectionOutcome, correction_id,
};
use rusqlite::{OptionalExtension, params};

impl<'a> UnitOfWork<'a> {
    /// 受理一条部署纠正意图。
    ///
    /// 顺序不是随意的：先确认原动作存在（后面四项都要拿它的值），再确认它不是「结果未知」，
    /// 然后才是授权，最后落行。把 unknown 判定放在授权之前，是因为「先对账」这个结论
    /// 与谁授权的无关——先查授权会让人以为补一份授权就能绕过对账。
    pub fn accept_deploy_correction(
        &self,
        command: &AcceptDeployCorrectionCommand,
        now_ms: i64,
    ) -> Result<DeployCorrectionOutcome, StoreError> {
        let correction = &command.correction;
        correction
            .validate()
            .map_err(StoreError::DeployCorrection)?;

        let original: Option<(String, String, String, String, String)> = self
            .conn
            .query_row(
                "SELECT project_id, tracking_id, target_id, dest_environment, dest_identity
                   FROM delivery_dispatches
                  WHERE company_id = ?1 AND dispatch_id = ?2",
                params![
                    correction.company_id.as_str(),
                    correction.original_dispatch_id.as_str()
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
        let (project_id, tracking_id, target_id, dest_environment, dest_identity) = original
            .ok_or_else(|| {
                StoreError::DeployCorrection(DeployCorrectionError::OriginalNotFound {
                    dispatch_id: correction.original_dispatch_id.clone(),
                })
            })?;

        // MP-T6 第一条分支：原动作结果未知 → 拒并对账。
        //
        // 判据是 outbox 里那条出站记录，不是 033 的重验状态：`dispatched` 已经发出但没有回执、
        // `unknown` 回执丢失，两者都「不知道落没落地」。`prepared` 还没发，`confirmed` /
        // `failed` 已有定论，都不拦——纠正那些不是「先对账」，是直接做。
        let unknown_status: Option<String> = self
            .conn
            .query_row(
                "SELECT status FROM outbox_deliveries
                  WHERE company_id = ?1 AND event_or_command_id = ?2
                    AND status IN ('dispatched', 'unknown')
                  LIMIT 1",
                params![
                    correction.company_id.as_str(),
                    correction.original_dispatch_id.as_str()
                ],
                |row| row.get(0),
            )
            .optional()?;
        if let Some(status) = unknown_status {
            return Err(StoreError::DeployCorrection(
                DeployCorrectionError::OriginalOutcomeUnknown {
                    dispatch_id: correction.original_dispatch_id.clone(),
                    status,
                },
            ));
        }

        // 获准修订必须真通过验收。与 P10 分发同一口径（`ArtifactNotAccepted` 那条）：
        // 「获准」不是调用方声明，得有验收记录、且没被后来的验收取代。
        // 不查这一项，纠正就成了绕过验收往环境里塞版本的通道。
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
                    correction.company_id.as_str(),
                    project_id.as_str(),
                    correction.approved_revision.as_str()
                ],
                |row| row.get(0),
            )
            .optional()?;
        if accepted.is_none() {
            return Err(StoreError::DeployCorrection(
                DeployCorrectionError::RevisionNotAccepted {
                    revision: correction.approved_revision.clone(),
                },
            ));
        }

        let policy: Option<(i64, i64)> = self
            .conn
            .query_row(
                "SELECT enabled, requires_approval FROM project_channel_policies
                  WHERE company_id = ?1 AND project_id = ?2 AND channel = 'deploy'",
                params![correction.company_id.as_str(), project_id.as_str()],
                |row| Ok((row.get(0)?, row.get(1)?)),
            )
            .optional()?;
        let requires_approval = match policy {
            None => {
                return Err(StoreError::DeployCorrection(
                    DeployCorrectionError::PolicyMissing {
                        project_id: project_id.clone(),
                    },
                ));
            }
            Some((0, _)) => {
                return Err(StoreError::DeployCorrection(
                    DeployCorrectionError::PolicyDisabled {
                        project_id: project_id.clone(),
                    },
                ));
            }
            Some((_, requires)) => requires == 1,
        };

        let live_grant: Option<i64> = self
            .conn
            .query_row(
                "SELECT 1 FROM dispatch_target_grants
                  WHERE grant_id = ?1 AND company_id = ?2 AND project_id = ?3
                    AND tracking_id = ?4 AND target_id = ?5 AND channel = 'deploy'
                    AND dest_environment = ?6 AND dest_identity = ?7 AND active = 1",
                params![
                    correction.grant_id.as_str(),
                    correction.company_id.as_str(),
                    project_id.as_str(),
                    tracking_id.as_str(),
                    target_id.as_str(),
                    dest_environment.as_str(),
                    dest_identity.as_str(),
                ],
                |row| row.get(0),
            )
            .optional()?;
        if live_grant.is_none() {
            return Err(StoreError::DeployCorrection(
                DeployCorrectionError::GrantNotLive {
                    grant_id: correction.grant_id.clone(),
                },
            ));
        }

        match correction.approval_id.as_deref() {
            None if requires_approval => {
                return Err(StoreError::DeployCorrection(
                    DeployCorrectionError::ApprovalRequired {
                        grant_id: correction.grant_id.clone(),
                    },
                ));
            }
            None => {}
            Some(approval_id) => {
                let fits: Option<i64> = self
                    .conn
                    .query_row(
                        "SELECT 1 FROM dispatch_approvals
                          WHERE approval_id = ?1 AND company_id = ?2
                            AND project_id = ?3 AND grant_id = ?4",
                        params![
                            approval_id,
                            correction.company_id.as_str(),
                            project_id.as_str(),
                            correction.grant_id.as_str(),
                        ],
                        |row| row.get(0),
                    )
                    .optional()?;
                if fits.is_none() {
                    return Err(StoreError::DeployCorrection(
                        DeployCorrectionError::ApprovalNotOfGrant {
                            approval_id: approval_id.to_string(),
                            grant_id: correction.grant_id.clone(),
                        },
                    ));
                }
            }
        }

        let id = correction_id(correction);
        let inserted = self.conn.execute(
            "INSERT INTO delivery_deploy_corrections (
                correction_id, company_id, project_id, tracking_id, target_id,
                original_dispatch_id, approved_revision, grant_id, approval_id,
                idempotency_key, dest_environment, dest_identity, requested_by,
                correlation_id, created_at_ms)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, ?15)",
            params![
                id.as_str(),
                correction.company_id.as_str(),
                project_id.as_str(),
                tracking_id.as_str(),
                target_id.as_str(),
                correction.original_dispatch_id.as_str(),
                correction.approved_revision.as_str(),
                correction.grant_id.as_str(),
                correction.approval_id.as_deref(),
                correction.idempotency_key.as_str(),
                dest_environment.as_str(),
                dest_identity.as_str(),
                correction.requested_by.as_str(),
                command.correlation_id.as_str(),
                now_ms,
            ],
        );
        let replayed = match inserted {
            Ok(_) => false,
            Err(err) if is_unique_violation(&err) => {
                // 撞的是 `(company_id, idempotency_key)` 那条索引：同一句话又来了。
                // 是重放还是复用键，看库里那行的 id 与本次算出的是否一致。
                let existing: Option<String> = self
                    .conn
                    .query_row(
                        "SELECT correction_id FROM delivery_deploy_corrections
                          WHERE company_id = ?1 AND idempotency_key = ?2",
                        params![
                            correction.company_id.as_str(),
                            correction.idempotency_key.as_str()
                        ],
                        |row| row.get(0),
                    )
                    .optional()?;
                match existing {
                    Some(existing_id) if existing_id == id => true,
                    Some(existing_id) => {
                        return Err(StoreError::DeployCorrection(
                            DeployCorrectionError::IdempotencyConflict {
                                idempotency_key: correction.idempotency_key.clone(),
                                existing_correction_id: existing_id,
                            },
                        ));
                    }
                    // 索引说重了、按键却查不到：不是幂等冲突，是库坏了。
                    None => return Err(StoreError::Sql(err)),
                }
            }
            Err(err) => return Err(StoreError::Sql(err)),
        };

        if !replayed {
            let event = crate::audit_log::AuditEvent::for_write(
                correction.company_id.as_str(),
                command.correlation_id.as_str(),
                crate::domain::DomainId::new(correction.requested_by.as_str()),
                crate::audit_log::AuditAction::CreateDeployCorrection,
                crate::domain::Scope {
                    company_id: crate::domain::DomainId::new(correction.company_id.as_str()),
                    project_id: Some(crate::domain::DomainId::new(project_id.as_str())),
                    issue_id: None,
                },
                format!(
                    "correct {} -> {} via {}:{}",
                    correction.original_dispatch_id,
                    correction.approved_revision,
                    dest_environment,
                    dest_identity
                )
                .as_str(),
                command.decided_at.as_str(),
            )
            .map_err(StoreError::Audit)?;
            self.append_audit_event(&event, now_ms)?;
        }

        Ok(DeployCorrectionOutcome {
            correction_id: id,
            company_id: correction.company_id.clone(),
            project_id,
            tracking_id,
            target_id,
            original_dispatch_id: correction.original_dispatch_id.clone(),
            approved_revision: correction.approved_revision.clone(),
            grant_id: correction.grant_id.clone(),
            approval_id: correction.approval_id.clone(),
            dest_environment,
            dest_identity,
            replayed,
        })
    }
}

impl SqliteStore {
    /// 只读：原动作所属项目。
    ///
    /// 存在的理由只有一个——拒绝留痕要把审计行挂到项目上，而拒绝可能发生在
    /// 「原动作根本不存在」的时候。那时返回 `None` 是事实，不是缺省值。
    pub fn dispatch_project_of(
        &self,
        company_id: &str,
        dispatch_id: &str,
    ) -> Result<Option<String>, StoreError> {
        Ok(self
            .conn
            .query_row(
                "SELECT project_id FROM delivery_dispatches
                  WHERE company_id = ?1 AND dispatch_id = ?2",
                params![company_id, dispatch_id],
                |row| row.get(0),
            )
            .optional()?)
    }

    /// 按标识读回一条纠正，供复原与核对用。读不到返回 `None`，不区分「没这条」与「没权限」——
    /// 本机操作者视图没有跨主体过滤（P10 D1 的可见性口径还没接）。
    pub fn load_deploy_correction(
        &self,
        company_id: &str,
        correction_id: &str,
    ) -> Result<Option<DeployCorrectionRow>, StoreError> {
        Ok(self
            .conn
            .query_row(
                "SELECT correction_id, company_id, project_id, tracking_id, target_id,
                        original_dispatch_id, approved_revision, grant_id, approval_id,
                        idempotency_key, dest_environment, dest_identity, requested_by,
                        created_at_ms
                   FROM delivery_deploy_corrections
                  WHERE company_id = ?1 AND correction_id = ?2",
                params![company_id, correction_id],
                |row| {
                    Ok(DeployCorrectionRow {
                        correction_id: row.get(0)?,
                        company_id: row.get(1)?,
                        project_id: row.get(2)?,
                        tracking_id: row.get(3)?,
                        target_id: row.get(4)?,
                        original_dispatch_id: row.get(5)?,
                        approved_revision: row.get(6)?,
                        grant_id: row.get(7)?,
                        approval_id: row.get(8)?,
                        idempotency_key: row.get(9)?,
                        dest_environment: row.get(10)?,
                        dest_identity: row.get(11)?,
                        requested_by: row.get(12)?,
                        created_at_ms: row.get(13)?,
                    })
                },
            )
            .optional()?)
    }
}

/// 已落库的部署纠正。字段与表列同名。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DeployCorrectionRow {
    pub correction_id: String,
    pub company_id: String,
    pub project_id: String,
    pub tracking_id: String,
    pub target_id: String,
    pub original_dispatch_id: String,
    pub approved_revision: String,
    pub grant_id: String,
    pub approval_id: Option<String>,
    pub idempotency_key: String,
    pub dest_environment: String,
    pub dest_identity: String,
    pub requested_by: String,
    pub created_at_ms: i64,
}
