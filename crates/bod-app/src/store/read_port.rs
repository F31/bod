//! 交付跟踪的只读端口在库侧的实现（P8 3.6 B5）。
//!
//! 为什么需要这一层：`HostServer` 的 handler 签名是 `fn(&HostServer, EndpointRequest)`，
//! 而 `SqliteStore` 里只有一个 `rusqlite::Connection`——它 `Send` 但不 `Sync`，
//! 不能直接挂进需要 `Send + Sync` 的 trait object。
//!
//! 用 `Mutex` 而不是给每个请求开一个连接：
//! - 服务的请求循环本身是单线程串行的（`HostServer::run` 只有 SSE 才 spawn），
//!   所以锁上没有争用；`Mutex` 在这里是把「不是 Sync」这件事说出来，不是性能手段。
//! - 每请求开连接会把「库文件路径」变成 HTTP 层的配置项，而它属于宿主装配。
//!
//! **锁中毒不降级**：中毒说明上一次持锁时 panic 了，连接状态不可信。这时报
//! `StageFactsError::Unreadable`（503），不返回空事实——理由与装配端口一致。

use std::sync::Mutex;

use super::SqliteStore;
use super::facts::{StageFactsError, StageFactsPort};
use crate::authorization::{Principal, StageFacts};
use crate::delivery_api::{ProjectResumeRead, TrackingRead};
use crate::delivery_tracking::TrackingView;

/// 只读端口的库侧实现。持有 store 的所有权，靠 `Mutex` 提供 `Sync`。
pub struct StoreTrackingRead {
    store: Mutex<SqliteStore>,
}

impl StoreTrackingRead {
    pub fn new(store: SqliteStore) -> Self {
        Self {
            store: Mutex::new(store),
        }
    }

    /// 在锁内执行一次只读装配。出错一律转成 `StageFactsError`：
    /// 对调用方而言「读不出来」只有一种处置（503），分成两个类型只会让映射表重复。
    fn with_store<T>(
        &self,
        read: impl FnOnce(&SqliteStore) -> Result<T, StageFactsError>,
    ) -> Result<T, StageFactsError> {
        let guard = self.store.lock().map_err(|_| StageFactsError::Unreadable {
            group: "connection",
            detail: "只读连接互斥量中毒：上一次持锁期间发生 panic".to_string(),
        })?;
        read(&guard)
    }

    /// 在同一把锁里执行一次写入。handler 是 `&HostServer`，连接靠 Mutex 给出 `&mut`。
    ///
    /// 大多数写端口用 `StoreError`；档位这类命令有自己的稳定码与 4xx/409 映射，
    /// 用 `with_store_mut_typed` 保留原始错误类型，避免把判定信息压成通用 StoreError。
    pub fn with_store_mut<T>(
        &self,
        write: impl FnOnce(&mut SqliteStore) -> Result<T, super::StoreError>,
    ) -> Result<T, super::StoreError> {
        self.with_store_mut_typed(write, || {
            super::StoreError::Facts(StageFactsError::Unreadable {
                group: "connection",
                detail: "写连接互斥量中毒：上一次持锁期间发生 panic".to_string(),
            })
        })
    }

    pub fn with_store_mut_typed<T, E>(
        &self,
        write: impl FnOnce(&mut SqliteStore) -> Result<T, E>,
        on_poison: impl FnOnce() -> E,
    ) -> Result<T, E> {
        let mut guard = match self.store.lock() {
            Ok(guard) => guard,
            Err(_) => return Err(on_poison()),
        };
        write(&mut guard)
    }
}

impl TrackingRead for StoreTrackingRead {
    fn retention_review(
        &self,
        company_id: &str,
        principal: &Principal,
        now_ms: i64,
    ) -> Result<Option<crate::retention_review::RetentionReviewView>, StageFactsError> {
        self.with_store(|store| {
            let facts =
                StageFactsPort::new(store.read_connection()).assemble(company_id, &principal.id)?;
            if facts.revoked_at_revision.is_some() || facts.members.is_empty() {
                return Ok(None);
            }
            store
                .retention_review(company_id, principal.id.as_str(), now_ms)
                .map(Some)
                .map_err(|err| StageFactsError::Unreadable {
                    group: "retention",
                    detail: err.to_string(),
                })
        })
    }

    fn impact_preview(
        &self,
        company_id: &str,
        project_id: &str,
        work_package_revision: &str,
        compare_to: Option<&str>,
        principal: &Principal,
    ) -> Result<Option<crate::impact_preview::ImpactPreviewView>, StageFactsError> {
        self.with_store(|store| {
            let facts =
                StageFactsPort::new(store.read_connection()).assemble(company_id, &principal.id)?;
            if facts.revoked_at_revision.is_some()
                || !facts
                    .members
                    .iter()
                    .any(|(project, member)| project == project_id && member == &principal.id)
            {
                return Ok(None);
            }
            store
                .preview_impact(&crate::impact_preview::ImpactPreviewQuery {
                    company_id: company_id.to_string(),
                    project_id: project_id.to_string(),
                    work_package_revision: work_package_revision.to_string(),
                    compare_to: compare_to.map(str::to_string),
                })
                .map(Some)
                .map_err(|err| StageFactsError::Unreadable {
                    group: "impact",
                    detail: err.to_string(),
                })
        })
    }

    fn project_resume(
        &self,
        company_id: &str,
        project_id: &str,
        principal: &Principal,
    ) -> Result<ProjectResumeRead, StageFactsError> {
        use crate::authorization::{
            ContainerRead, RecordAccess, ScopedRecord, StageAction, StageTarget,
        };
        use crate::domain::{DomainId, Scope};

        self.with_store(|store| {
            let transaction = store
                .read_connection()
                .unchecked_transaction()
                .map_err(|err| StageFactsError::Unreadable {
                    group: "resume",
                    detail: err.to_string(),
                })?;
            let facts = StageFactsPort::new(&transaction).assemble(company_id, &principal.id)?;
            if facts.revoked_at_revision.is_some() {
                return Ok(ProjectResumeRead::Revoked);
            }
            let scope = Scope {
                company_id: DomainId::new(company_id),
                project_id: Some(DomainId::new(project_id)),
                issue_id: None,
            };
            let record = ScopedRecord::new(project_id, scope.clone());
            // 项目接续含内部工作包；客户主体即便绑定目标也不能读取整个项目。
            if crate::authorization::read_container(&facts, principal, &record)
                != ContainerRead::Whole
            {
                return Ok(ProjectResumeRead::NotFound);
            }
            let access = crate::authorization::access_record(
                &facts,
                principal,
                &record,
                StageAction::Submit,
                &StageTarget::new(scope, 1),
                "",
            );
            if !matches!(access, RecordAccess::Allowed(ref decision) if decision.is_allowed()) {
                return Ok(ProjectResumeRead::NotFound);
            }
            let mut snapshot = store
                .inspect_resume(company_id, project_id)
                .map_err(|err| StageFactsError::Unreadable {
                    group: "resume",
                    detail: err.to_string(),
                })?;
            snapshot
                .unknown_actions
                .retain(|action| action.project_id.as_deref() == Some(project_id));
            transaction
                .commit()
                .map_err(|err| StageFactsError::Unreadable {
                    group: "resume",
                    detail: err.to_string(),
                })?;
            Ok(ProjectResumeRead::Visible(snapshot))
        })
    }

    fn management_scope_view(
        &self,
        company_id: &str,
        principal: &Principal,
        scope: &crate::manager_transfer::ManagementScope,
        at: &str,
    ) -> Result<Option<crate::management_api::ManagementScopeView>, StageFactsError> {
        self.with_store(|store| {
            match crate::management_api::scope_view(store, company_id, principal, scope, at) {
                Ok(view) => Ok(view),
                Err(err) if matches!(err.status, 403 | 404) => Ok(None),
                Err(err) => Err(StageFactsError::Unreadable {
                    group: "management",
                    detail: err.to_string(),
                }),
            }
        })
    }

    fn stage_facts(
        &self,
        company_id: &str,
        principal: &Principal,
    ) -> Result<StageFacts, StageFactsError> {
        self.with_store(|store| {
            StageFactsPort::new(store.read_connection()).assemble(company_id, &principal.id)
        })
    }

    fn tracking_view(
        &self,
        company_id: &str,
        tracking_id: &str,
    ) -> Result<Option<TrackingView>, StageFactsError> {
        self.with_store(|store| {
            store
                .delivery_tracking_view(company_id, tracking_id)
                .map_err(|err| StageFactsError::Unreadable {
                    group: "delivery_tracking",
                    detail: err.to_string(),
                })
        })
    }

    fn deliverable_detail(
        &self,
        company_id: &str,
        tracking_id: &str,
    ) -> Result<Option<crate::deliverable_detail::DetailRows>, StageFactsError> {
        self.with_store(|store| {
            store
                .delivery_detail_rows(company_id, tracking_id)
                .map_err(|err| StageFactsError::Unreadable {
                    group: "delivery_detail",
                    detail: err.to_string(),
                })
        })
    }

    /// 上下文引用（P2 任务 3.1 前置）。
    ///
    /// 读不出来时按「读不到」报 503，**不返回 `absent`**：把故障降级成「没登记」
    /// 会让界面显示「这条没有引用」，而事实是「这次没读到」——与权限降级是同一个错。
    fn context_refs(
        &self,
        company_id: &str,
        subject_kind: &str,
        subject_id: &str,
    ) -> Result<crate::context_refs::ContextRefView, StageFactsError> {
        self.with_store(|store| {
            store
                .load_context_refs(company_id, subject_kind, subject_id)
                .map_err(|err| StageFactsError::Unreadable {
                    group: "context_refs",
                    detail: err.to_string(),
                })
        })
    }

    fn list_tracking(
        &self,
        company_id: &str,
    ) -> Result<Vec<crate::delivery_tracking::TrackingRow>, StageFactsError> {
        self.with_store(|store| {
            store
                .list_delivery_tracking(company_id, crate::workbench_ia::LIST_BOUND)
                .map(|rows| rows.into_iter().map(|(row, _)| row).collect())
                .map_err(|err| StageFactsError::Unreadable {
                    group: "delivery_tracking",
                    detail: err.to_string(),
                })
        })
    }

    fn list_send_intents(
        &self,
        company_id: &str,
    ) -> Result<Vec<crate::delivery_send::SendIntentSnapshot>, StageFactsError> {
        self.with_store(|store| {
            store
                .list_delivery_send_intents(company_id, crate::workbench_ia::LIST_BOUND)
                .map_err(|err| StageFactsError::Unreadable {
                    group: "delivery_send_intents",
                    detail: err.to_string(),
                })
        })
    }

    fn list_reconciliation_cases(
        &self,
        company_id: &str,
    ) -> Result<Vec<crate::recovery_models::ReconciliationCase>, StageFactsError> {
        self.with_store(|store| {
            store
                .list_reconciliation_cases(company_id, true)
                .map_err(|err| StageFactsError::Unreadable {
                    group: "reconciliation_cases",
                    detail: err.to_string(),
                })
        })
    }

    fn list_corrections(
        &self,
        company_id: &str,
    ) -> Result<Vec<crate::deliverable_detail::CorrectionRecord>, StageFactsError> {
        self.with_store(|store| {
            store
                .list_corrections(company_id)
                .map_err(|err| StageFactsError::Unreadable {
                    group: "delivery_corrections",
                    detail: err.to_string(),
                })
        })
    }

    fn material_scope(
        &self,
        company_id: &str,
        material_id: &str,
    ) -> Result<Option<crate::material_disposal_api::MaterialScope>, StageFactsError> {
        self.with_store(|store| {
            store
                .material_scope(company_id, material_id)
                .map(|row| {
                    row.map(|(project_id, customer_ids)| {
                        crate::material_disposal_api::MaterialScope {
                            project_id,
                            customer_ids,
                        }
                    })
                })
                .map_err(|err| StageFactsError::Unreadable {
                    group: "material_scope",
                    detail: err.to_string(),
                })
        })
    }

    fn material_disposal_preview(
        &self,
        company_id: &str,
        material_id: &str,
        action: crate::material_disposal::DisposalAction,
        viewer_principal_id: &str,
        focus_target_id: &str,
        now: i64,
    ) -> Result<Option<crate::material_disposal::DisposalPreview>, StageFactsError> {
        self.with_store(|store| {
            store
                .preview_material_disposal(
                    action,
                    company_id,
                    material_id,
                    viewer_principal_id,
                    focus_target_id,
                    now,
                )
                .map(Some)
                .map_err(|err| StageFactsError::Unreadable {
                    group: "material_disposal_preview",
                    detail: err.to_string(),
                })
        })
    }

    fn material_disposal_receipt(
        &self,
        company_id: &str,
        disposal_id: &str,
    ) -> Result<Option<crate::material_disposal::Receipt>, StageFactsError> {
        self.with_store(|store| {
            store
                .material_disposal_receipt(company_id, disposal_id)
                .map_err(|err| StageFactsError::Unreadable {
                    group: "material_disposal_receipt",
                    detail: err.to_string(),
                })
        })
    }

    fn material_of_disposal(
        &self,
        company_id: &str,
        disposal_id: &str,
    ) -> Result<Option<String>, StageFactsError> {
        self.with_store(|store| {
            store
                .material_of_disposal(company_id, disposal_id)
                .map_err(|err| StageFactsError::Unreadable {
                    group: "material_of_disposal",
                    detail: err.to_string(),
                })
        })
    }

    fn material_recovery_state(
        &self,
        company_id: &str,
    ) -> Result<
        (
            bool,
            Option<crate::store::material_disposal::RecoveryRunRow>,
        ),
        StageFactsError,
    > {
        self.with_store(|store| {
            let runs = store.material_recovery_runs(company_id).map_err(|err| {
                StageFactsError::Unreadable {
                    group: "material_recovery_runs",
                    detail: err.to_string(),
                }
            })?;
            let open = store
                .reads_open(company_id)
                .map_err(|err| StageFactsError::Unreadable {
                    group: "material_recovery_state",
                    detail: err.to_string(),
                })?;
            Ok((open, runs.into_iter().last()))
        })
    }
    fn subject_credential(
        &self,
        company_id: &str,
        credential_id: &str,
    ) -> Result<Option<crate::subject_credential::CredentialRow>, StageFactsError> {
        self.with_store(|store| {
            store
                .subject_credential(company_id, credential_id)
                .map_err(|err| StageFactsError::Unreadable {
                    group: "subject_credentials",
                    detail: err.to_string(),
                })
        })
    }

    fn subject_credentials(
        &self,
        company_id: &str,
    ) -> Result<Vec<crate::subject_credential::CredentialRow>, StageFactsError> {
        self.with_store(|store| {
            store
                .list_subject_credentials(company_id)
                .map_err(|err| StageFactsError::Unreadable {
                    group: "subject_credentials",
                    detail: err.to_string(),
                })
        })
    }

    fn active_subject_credential_count(
        &self,
        company_id: &str,
        now_ms: i64,
    ) -> Result<i64, StageFactsError> {
        self.with_store(|store| {
            store
                .active_subject_credential_count(company_id, now_ms)
                .map_err(|err| StageFactsError::Unreadable {
                    group: "subject_credentials",
                    detail: err.to_string(),
                })
        })
    }

    fn authenticate_subject_credential(
        &self,
        company_id: &str,
        presented: &str,
        now_ms: i64,
    ) -> Result<Option<crate::subject_credential::CredentialRow>, StageFactsError> {
        self.with_store(|store| {
            crate::subject_credential::authenticate(store, company_id, presented, now_ms).map_err(
                |err| StageFactsError::Unreadable {
                    group: "subject_credentials",
                    detail: err.to_string(),
                },
            )
        })
    }
}
