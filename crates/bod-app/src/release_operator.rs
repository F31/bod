//! 发布操作人的生产命令（切片 1 / 2.2）。
//!
//! 登记与停用必须经写宿主、由具备公司范围 `ManageScope` 的主体执行。
//! 判定用当前 `StageFacts`，写入走 `store/release_operator.rs`。
//! 测试夹具直写 `release_operators` 不得作为这条路径的唯一写入者。
//! 名单为空或该主体已被停用时，后续 `send` fail-closed（零 outbox）。
//! HTTP / CLI 入口分别由 3.x 与 5.3 接线；写宿主上的调用点是
//! `WriteHost::apply_release_operator`。

use crate::authorization::{Principal, RecordRejection, StageAction, StageTarget, authorize_stage};
use crate::domain::{DomainId, Scope};
use crate::store::{SqliteStore, StoreError};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ReleaseOperatorOp {
    Register,
    Deactivate,
}

/// 一次发布操作人登记或停用。范围是 Company，没有项目字段。
pub struct ReleaseOperatorCommand<'a> {
    pub company_id: &'a str,
    pub principal_id: &'a str,
    pub actor: &'a Principal,
    pub op: ReleaseOperatorOp,
    pub correlation_id: &'a str,
    pub decided_at: &'a str,
    pub now_ms: i64,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ReleaseOperatorOutcome {
    Registered {
        revision: u64,
    },
    Reactivated {
        revision: u64,
    },
    /// 已经是目标状态：不推进修订、不写第二行审计。
    Unchanged,
    Deactivated {
        revocation_revision: u64,
    },
    AlreadyInactive,
}

impl ReleaseOperatorOutcome {
    pub fn changed(&self) -> bool {
        matches!(
            self,
            Self::Registered { .. } | Self::Reactivated { .. } | Self::Deactivated { .. }
        )
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ReleaseOperatorError {
    EmptyCompany,
    EmptyPrincipal,
    EmptyActor,
    /// 调用者对该公司没有 `ManageScope`。
    Denied,
}

impl ReleaseOperatorError {
    pub fn as_code(&self) -> &'static str {
        match self {
            Self::Denied => RecordRejection::ScopeDenied.as_code(),
            Self::EmptyCompany | Self::EmptyPrincipal | Self::EmptyActor => "BOD_OPERATOR_INVALID",
        }
    }

    pub fn explain(&self) -> &'static str {
        match self {
            Self::EmptyCompany => "登记发布操作人需要非空的 company_id",
            Self::EmptyPrincipal => "登记发布操作人需要非空的 principal_id",
            Self::EmptyActor => "登记发布操作人需要非空的操作者",
            Self::Denied => RecordRejection::ScopeDenied.message(),
        }
    }
}

impl std::fmt::Display for ReleaseOperatorError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.explain())
    }
}

impl std::error::Error for ReleaseOperatorError {}

impl ReleaseOperatorCommand<'_> {
    fn validate(&self) -> Result<(), ReleaseOperatorError> {
        if self.company_id.trim().is_empty() {
            return Err(ReleaseOperatorError::EmptyCompany);
        }
        if self.principal_id.trim().is_empty() {
            return Err(ReleaseOperatorError::EmptyPrincipal);
        }
        if self.actor.id.as_str().trim().is_empty() {
            return Err(ReleaseOperatorError::EmptyActor);
        }
        Ok(())
    }
}

/// 经可写库执行一次发布操作人登记或停用。调用方必须已持有写宿主。
pub fn apply(
    store: &mut SqliteStore,
    command: ReleaseOperatorCommand<'_>,
) -> Result<ReleaseOperatorOutcome, StoreError> {
    command.validate().map_err(StoreError::from)?;
    let facts = store.stage_facts(command.company_id, &command.actor.id)?;
    let scope = Scope {
        company_id: DomainId::new(command.company_id),
        project_id: None,
        issue_id: None,
    };
    let decision = authorize_stage(
        &facts,
        command.actor,
        StageAction::ManageScope,
        &StageTarget::new(scope, 1),
        command.decided_at,
    );
    if !decision.is_allowed() {
        return Err(ReleaseOperatorError::Denied.into());
    }
    let mut uow = store.transaction()?;
    let outcome = match command.op {
        ReleaseOperatorOp::Register => uow.register_release_operator(&command)?,
        ReleaseOperatorOp::Deactivate => uow.deactivate_release_operator(&command)?,
    };
    uow.commit()?;
    Ok(outcome)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::authorization::PrincipalKind;
    use crate::config::BodConfig;
    use crate::coverage_receipt::SwitchState;
    use crate::delivery_api::TargetRef;
    use crate::delivery_draft::CreateDraftCommand;
    use crate::delivery_send::{SendDraftCommand, SendError};
    use crate::delivery_tracking::{
        ObservationKind, ObservationRow, TargetRow, TrackingRow, TrackingState,
    };
    use crate::host_lease::claim_write_host;
    use std::path::PathBuf;
    use std::time::{SystemTime, UNIX_EPOCH};

    const COMPANY: &str = "company-default";
    const ADMIN: &str = "user-admin";
    const OPERATOR: &str = "alice";
    const AT: &str = "2026-11-29T12:00:00Z";
    const NOW: i64 = 1_763_900_000_000;

    fn config() -> BodConfig {
        let mut config = BodConfig::default();
        config.sqlite.busy_timeout_ms = 5_000;
        config
    }

    fn open_store() -> crate::store::SqliteStore {
        crate::store::SqliteStore::in_memory(&config()).expect("内存库应可打开")
    }

    fn admin() -> Principal {
        Principal {
            id: DomainId::new(ADMIN),
            kind: PrincipalKind::User,
            claimed_roles: Vec::new(),
        }
    }

    fn outsider() -> Principal {
        Principal {
            id: DomainId::new("user-outsider"),
            kind: PrincipalKind::User,
            claimed_roles: vec!["admin".to_string()],
        }
    }

    fn seed_company_manager(store: &crate::store::SqliteStore) {
        store
            .execute_batch_for_test(
                "INSERT INTO grants (principal_id, company_id, project_id, permission, revision, active)
                 VALUES ('user-admin', 'company-default', NULL, 'ManageScope', 1, 1)",
            )
            .expect("公司范围管理者授权夹具应写入");
    }

    fn command<'a>(
        actor: &'a Principal,
        principal_id: &'a str,
        op: ReleaseOperatorOp,
        correlation_id: &'a str,
    ) -> ReleaseOperatorCommand<'a> {
        ReleaseOperatorCommand {
            company_id: COMPANY,
            principal_id,
            actor,
            op,
            correlation_id,
            decided_at: AT,
            now_ms: NOW,
        }
    }

    fn count_active(store: &crate::store::SqliteStore, principal: &str) -> i64 {
        store
            .read_connection()
            .query_row(
                "SELECT COUNT(*) FROM release_operators
                 WHERE company_id = ?1 AND principal_id = ?2 AND active = 1",
                rusqlite::params![COMPANY, principal],
                |row| row.get(0),
            )
            .expect("计数应成功")
    }

    fn count_all_operators(store: &crate::store::SqliteStore) -> i64 {
        store
            .read_connection()
            .query_row("SELECT COUNT(*) FROM release_operators", [], |row| {
                row.get(0)
            })
            .expect("计数应成功")
    }

    fn count_outbox(store: &crate::store::SqliteStore) -> i64 {
        store
            .read_connection()
            .query_row("SELECT COUNT(*) FROM outbox_deliveries", [], |row| {
                row.get(0)
            })
            .expect("outbox 计数应成功")
    }

    fn count_audit(store: &crate::store::SqliteStore, correlation_id: &str) -> i64 {
        store
            .read_connection()
            .query_row(
                "SELECT COUNT(*) FROM audit_events
                 WHERE company_id = ?1 AND correlation_id = ?2",
                rusqlite::params![COMPANY, correlation_id],
                |row| row.get(0),
            )
            .expect("审计计数应成功")
    }

    fn facts_of(
        store: &crate::store::SqliteStore,
        principal: &str,
    ) -> crate::authorization::StageFacts {
        store
            .stage_facts(COMPANY, &DomainId::new(principal))
            .expect("应可装配")
    }

    fn seed_sendable_draft(store: &mut crate::store::SqliteStore) -> (String, u64, String) {
        let tracking = TrackingRow {
            tracking_id: "dt-1".to_string(),
            company_id: COMPANY.to_string(),
            project_id: "project-1".to_string(),
            title: "客户 A 的修复".to_string(),
            requirement: "登录失败".to_string(),
            owner_id: OPERATOR.to_string(),
            state: TrackingState::Open,
            issue_uid: None,
            run_uid: None,
            attempt_id: None,
            resource_version: 1,
            created_at_ms: 1,
            updated_at_ms: 1,
        };
        let target = TargetRow {
            target_id: "t-1".to_string(),
            company_id: COMPANY.to_string(),
            tracking_id: "dt-1".to_string(),
            customer_id: "acme".to_string(),
            environment: "prod".to_string(),
            deployment_unit: "web".to_string(),
            acceptance: "冒烟通过".to_string(),
            switch_state: SwitchState::Synced,
            population_known: true,
            created_at_ms: 1,
            updated_at_ms: 1,
        };
        let observation = ObservationRow {
            observation_id: "o-1".to_string(),
            company_id: COMPANY.to_string(),
            tracking_id: "dt-1".to_string(),
            target_id: "t-1".to_string(),
            kind: ObservationKind::Deployment,
            content_kind: None,
            source_kind: "connector",
            source_ref: "acme/repo#318".to_string(),
            source_revision_id: None,
            artifact_revision: Some("rev-1".to_string()),
            digest: "sha256:abc".to_string(),
            revision: "deploy-o-1".to_string(),
            note: "已部署".to_string(),
            actor_id: OPERATOR.to_string(),
            authorized: false,
            observed_at: "2026-11-21T10:00:00Z".to_string(),
            observed_at_ms: 1_000,
            recorded_at_ms: 1_000,
        };
        {
            let uow = store.transaction().expect("开启事务");
            uow.insert_delivery_tracking(&tracking)
                .expect("跟踪项应可写入");
            uow.insert_delivery_target(&target).expect("目标应可写入");
            uow.append_delivery_observation(&observation)
                .expect("观察应可写入");
            uow.commit().expect("提交夹具");
        }
        store
            .execute_batch_for_test(
                "INSERT INTO verification_records (record_id, company_id, revision_id, state,
                    actor_id, reason, evidence_refs, verification_rules, environment, observed_at_ms)
                 VALUES ('vr-1', 'company-default', 'rev-1', 'verified', 'ci', '', '[]', 'smoke', 'prod', 1001)",
            )
            .expect("验证记录应可写入");
        let draft = CreateDraftCommand {
            idempotency_key: "draft-key".to_string(),
            company_id: COMPANY.to_string(),
            tracking_id: "dt-1".to_string(),
            target: TargetRef {
                customer_id: "acme".to_string(),
                environment: "prod".to_string(),
                deployment_unit: Some("web".to_string()),
            },
            purpose: "fixed-notice".to_string(),
            recipients: vec!["ops@acme".to_string()],
            references: vec!["source-1".to_string()],
            gaps: Vec::new(),
            text: "已修复".to_string(),
            actor_id: OPERATOR.to_string(),
            correlation_id: "req-draft".to_string(),
            decided_at: "2026-11-23T10:00:00Z".to_string(),
            evidence_revision: String::new(),
        };
        let outcome = {
            let uow = store.transaction().expect("开启事务");
            let outcome = uow
                .create_delivery_draft(&draft, 2_000)
                .expect("草稿应可装配");
            uow.commit().expect("提交草稿");
            outcome
        };
        (
            outcome.draft_id,
            outcome.revision,
            outcome.evidence_revision,
        )
    }

    fn send_command(draft: &str, revision: u64, evidence: &str) -> SendDraftCommand {
        SendDraftCommand {
            idempotency_key: "send-key".to_string(),
            company_id: COMPANY.to_string(),
            tracking_id: "dt-1".to_string(),
            draft_id: draft.to_string(),
            text_revision: revision,
            evidence_revision: evidence.to_string(),
            target_channel: "channel-acme".to_string(),
            actor_id: OPERATOR.to_string(),
            correlation_id: "req-send".to_string(),
            decided_at: "2026-11-23T11:00:00Z".to_string(),
        }
    }

    fn try_send(
        store: &mut crate::store::SqliteStore,
        draft: &str,
        revision: u64,
        evidence: &str,
    ) -> Result<(), StoreError> {
        let facts = facts_of(store, OPERATOR);
        let command = send_command(draft, revision, evidence);
        let uow = store.transaction()?;
        let result = uow.send_delivery_draft(&command, &facts, 3_000);
        match result {
            Ok(_) => {
                uow.commit()?;
                Ok(())
            }
            Err(err) => {
                let _ = uow.rollback();
                Err(err)
            }
        }
    }

    #[test]
    fn manager_registers_an_operator_and_stage_facts_see_them() {
        let mut store = open_store();
        seed_company_manager(&store);
        let actor = admin();
        let outcome = apply(
            &mut store,
            command(&actor, OPERATOR, ReleaseOperatorOp::Register, "req-reg-1"),
        )
        .expect("管理者应能登记");
        assert_eq!(outcome, ReleaseOperatorOutcome::Registered { revision: 1 });
        assert_eq!(count_active(&store, OPERATOR), 1);

        let facts = facts_of(&store, OPERATOR);
        assert_eq!(
            facts.release_operators,
            vec![DomainId::new(OPERATOR)],
            "下一请求的 StageFacts 必须看见该发布操作人"
        );
        assert_eq!(count_audit(&store, "req-reg-1"), 1);
    }

    #[test]
    fn non_manager_is_scope_denied_and_writes_zero_rows() {
        let mut store = open_store();
        seed_company_manager(&store);
        let actor = outsider();
        let err = apply(
            &mut store,
            command(
                &actor,
                OPERATOR,
                ReleaseOperatorOp::Register,
                "req-denied-1",
            ),
        )
        .expect_err("非管理者必须被拒");
        assert_eq!(err.as_code(), Some(RecordRejection::ScopeDenied.as_code()));
        assert_eq!(count_all_operators(&store), 0, "拒绝不得产生操作人行");
        assert_eq!(count_audit(&store, "req-denied-1"), 0);
        assert!(facts_of(&store, OPERATOR).release_operators.is_empty());
    }

    #[test]
    fn project_scoped_manager_cannot_register_company_operators() {
        let mut store = open_store();
        store
            .execute_batch_for_test(
                "INSERT INTO grants (principal_id, company_id, project_id, permission, revision, active)
                 VALUES ('user-admin', 'company-default', 'project-1', 'ManageScope', 1, 1)",
            )
            .expect("项目范围授权应写入");
        let actor = admin();
        let err = apply(
            &mut store,
            command(&actor, OPERATOR, ReleaseOperatorOp::Register, "req-proj-1"),
        )
        .expect_err("项目范围批准权不得登记公司发布操作人");
        assert_eq!(err.as_code(), Some(RecordRejection::ScopeDenied.as_code()));
        assert_eq!(count_all_operators(&store), 0);
    }

    #[test]
    fn empty_roster_send_is_fail_closed() {
        let mut store = open_store();
        seed_company_manager(&store);
        let (draft, revision, evidence) = seed_sendable_draft(&mut store);
        assert!(
            facts_of(&store, OPERATOR).release_operators.is_empty(),
            "未走生产写入时名单必须为空"
        );

        let err =
            try_send(&mut store, &draft, revision, &evidence).expect_err("空名单必须 fail-closed");
        assert!(
            matches!(err, StoreError::Send(SendError::NotReleaseOperator)),
            "{err:?}"
        );
        assert_eq!(count_outbox(&store), 0, "被拒时不能留下待发意图");
    }

    #[test]
    fn registered_operator_can_send() {
        let mut store = open_store();
        seed_company_manager(&store);
        let actor = admin();
        apply(
            &mut store,
            command(
                &actor,
                OPERATOR,
                ReleaseOperatorOp::Register,
                "req-reg-send",
            ),
        )
        .unwrap();
        let (draft, revision, evidence) = seed_sendable_draft(&mut store);
        try_send(&mut store, &draft, revision, &evidence).expect("已登记的发布操作人应能受理发送");
        assert_eq!(count_outbox(&store), 1);
    }

    #[test]
    fn deactivate_takes_effect_before_the_next_send() {
        let mut store = open_store();
        seed_company_manager(&store);
        let actor = admin();
        apply(
            &mut store,
            command(&actor, OPERATOR, ReleaseOperatorOp::Register, "req-reg-2"),
        )
        .unwrap();
        assert_eq!(facts_of(&store, OPERATOR).release_operators.len(), 1);

        let outcome = apply(
            &mut store,
            command(&actor, OPERATOR, ReleaseOperatorOp::Deactivate, "req-off-1"),
        )
        .expect("管理者应能停用");
        assert_eq!(
            outcome,
            ReleaseOperatorOutcome::Deactivated {
                revocation_revision: 1
            }
        );
        assert_eq!(count_active(&store, OPERATOR), 0);

        let facts = facts_of(&store, OPERATOR);
        assert!(
            facts.release_operators.is_empty(),
            "停用后下一请求不得再把该主体视为发布操作人"
        );
        assert_eq!(facts.revoked_at_revision, Some(1), "停用必须追加撤权修订");

        let (draft, revision, evidence) = seed_sendable_draft(&mut store);
        let err =
            try_send(&mut store, &draft, revision, &evidence).expect_err("停用后发送必须立即被拒");
        assert!(matches!(
            err,
            StoreError::Send(SendError::NotReleaseOperator)
        ));
        assert_eq!(count_outbox(&store), 0, "停用后不得留下待发意图");
    }

    #[test]
    fn register_is_idempotent_when_already_active() {
        let mut store = open_store();
        seed_company_manager(&store);
        let actor = admin();
        apply(
            &mut store,
            command(&actor, OPERATOR, ReleaseOperatorOp::Register, "req-reg-3"),
        )
        .unwrap();
        let again = apply(
            &mut store,
            command(&actor, OPERATOR, ReleaseOperatorOp::Register, "req-reg-3b"),
        )
        .unwrap();
        assert_eq!(again, ReleaseOperatorOutcome::Unchanged);
        assert_eq!(count_active(&store, OPERATOR), 1);
        assert_eq!(count_audit(&store, "req-reg-3b"), 0, "纯重复不得追加审计");
    }

    #[test]
    fn reactivate_after_deactivate_restores_operator() {
        let mut store = open_store();
        seed_company_manager(&store);
        let actor = admin();
        apply(
            &mut store,
            command(&actor, OPERATOR, ReleaseOperatorOp::Register, "req-reg-4"),
        )
        .unwrap();
        apply(
            &mut store,
            command(&actor, OPERATOR, ReleaseOperatorOp::Deactivate, "req-off-2"),
        )
        .unwrap();
        let outcome = apply(
            &mut store,
            command(&actor, OPERATOR, ReleaseOperatorOp::Register, "req-reg-4b"),
        )
        .unwrap();
        assert_eq!(outcome, ReleaseOperatorOutcome::Reactivated { revision: 2 });
        assert_eq!(
            facts_of(&store, OPERATOR).release_operators,
            vec![DomainId::new(OPERATOR)]
        );
    }

    #[test]
    fn empty_ids_are_refused_before_any_write() {
        let mut store = open_store();
        seed_company_manager(&store);
        let actor = admin();
        let mut cmd = command(&actor, OPERATOR, ReleaseOperatorOp::Register, "req-empty");
        cmd.company_id = "  ";
        let err = apply(&mut store, cmd).expect_err("空公司必须拒绝");
        assert_eq!(err.as_code(), Some("BOD_OPERATOR_INVALID"));
        assert_eq!(count_all_operators(&store), 0);
    }

    #[test]
    fn write_host_is_the_production_entry() {
        struct TempRoot(PathBuf);
        impl TempRoot {
            fn create() -> Self {
                let seq = SystemTime::now()
                    .duration_since(UNIX_EPOCH)
                    .map(|value| value.as_nanos())
                    .unwrap_or(0);
                let path = std::env::temp_dir()
                    .join(format!("bod-operator-host-{}-{seq}", std::process::id()));
                std::fs::create_dir_all(&path).unwrap();
                Self(path)
            }
            fn db(&self) -> PathBuf {
                self.0.join("bod.sqlite")
            }
        }
        impl Drop for TempRoot {
            fn drop(&mut self) {
                let _ = std::fs::remove_dir_all(&self.0);
            }
        }

        let root = TempRoot::create();
        let mut host = claim_write_host(&root.db(), COMPANY, &config()).unwrap();
        seed_company_manager(&host.store);
        let actor = admin();
        host.apply_release_operator(command(
            &actor,
            OPERATOR,
            ReleaseOperatorOp::Register,
            "req-host-1",
        ))
        .expect("写宿主必须能登记发布操作人");
        assert_eq!(
            facts_of(&host.store, OPERATOR).release_operators.len(),
            1,
            "经写宿主登记后 StageFacts 必须看见该发布操作人"
        );
    }

    #[test]
    fn production_writer_lives_in_store_release_operator() {
        let writer = include_str!(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/src/store/release_operator.rs"
        ));
        assert!(
            writer.contains("INSERT INTO release_operators"),
            "登记必须落在生产写入者"
        );
        assert!(
            writer.contains("UPDATE release_operators SET active = 0"),
            "停用必须落在生产写入者"
        );
        let command = include_str!(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/src/release_operator.rs"
        ));
        assert!(
            command.contains("authorize_stage"),
            "命令层必须先判 ManageScope"
        );
        assert!(
            command.contains("WriteHost::apply_release_operator"),
            "生产调用点必须写明经写宿主"
        );
        assert!(
            command.contains("project_id: None"),
            "发布操作人的管理资格范围必须是 Company"
        );
    }
}
