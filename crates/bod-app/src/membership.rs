//! 项目成员的生产命令（切片 1 / 2.1）。
//!
//! 登记与停用必须经写宿主、由具备 `ManageScope` 的主体执行。
//! 判定用当前 `StageFacts`，写入走 `store/membership.rs`。
//! 测试夹具直写 `project_members` 不得作为这条路径的唯一写入者。
//! HTTP / CLI 入口分别由 3.x 与 5.3 接线；写宿主上的调用点是
//! `WriteHost::apply_project_membership`。

use crate::authorization::{
    Principal, PrincipalKind, RecordRejection, StageAction, StageTarget, authorize_stage,
};
use crate::domain::{DomainId, Scope};
use crate::store::{SqliteStore, StoreError};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MembershipOp {
    Register,
    Deactivate,
}

/// 一次成员登记或停用。
pub struct MembershipCommand<'a> {
    pub company_id: &'a str,
    pub project_id: &'a str,
    pub principal_id: &'a str,
    pub principal_kind: PrincipalKind,
    pub actor: &'a Principal,
    pub op: MembershipOp,
    pub correlation_id: &'a str,
    pub decided_at: &'a str,
    pub now_ms: i64,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum MembershipOutcome {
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

impl MembershipOutcome {
    pub fn changed(&self) -> bool {
        matches!(
            self,
            Self::Registered { .. } | Self::Reactivated { .. } | Self::Deactivated { .. }
        )
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum MembershipError {
    EmptyCompany,
    EmptyProject,
    EmptyPrincipal,
    EmptyActor,
    /// 调用者对该项目没有 `ManageScope`。
    Denied,
}

impl MembershipError {
    pub fn as_code(&self) -> &'static str {
        match self {
            Self::Denied => RecordRejection::ScopeDenied.as_code(),
            Self::EmptyCompany | Self::EmptyProject | Self::EmptyPrincipal | Self::EmptyActor => {
                "BOD_MEMBER_INVALID"
            }
        }
    }

    pub fn explain(&self) -> &'static str {
        match self {
            Self::EmptyCompany => "登记项目成员需要非空的 company_id",
            Self::EmptyProject => "登记项目成员需要非空的 project_id",
            Self::EmptyPrincipal => "登记项目成员需要非空的 principal_id",
            Self::EmptyActor => "登记项目成员需要非空的操作者",
            Self::Denied => RecordRejection::ScopeDenied.message(),
        }
    }
}

impl std::fmt::Display for MembershipError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.explain())
    }
}

impl std::error::Error for MembershipError {}

impl MembershipCommand<'_> {
    fn validate(&self) -> Result<(), MembershipError> {
        if self.company_id.trim().is_empty() {
            return Err(MembershipError::EmptyCompany);
        }
        if self.project_id.trim().is_empty() {
            return Err(MembershipError::EmptyProject);
        }
        if self.principal_id.trim().is_empty() {
            return Err(MembershipError::EmptyPrincipal);
        }
        if self.actor.id.as_str().trim().is_empty() {
            return Err(MembershipError::EmptyActor);
        }
        Ok(())
    }
}

/// 经可写库执行一次成员登记或停用。调用方必须已持有写宿主。
pub fn apply(
    store: &mut SqliteStore,
    command: MembershipCommand<'_>,
) -> Result<MembershipOutcome, StoreError> {
    command.validate().map_err(StoreError::from)?;
    let facts = store.stage_facts(command.company_id, &command.actor.id)?;
    let scope = Scope {
        company_id: DomainId::new(command.company_id),
        project_id: Some(DomainId::new(command.project_id)),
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
        return Err(MembershipError::Denied.into());
    }
    let mut uow = store.transaction()?;
    let outcome = match command.op {
        MembershipOp::Register => uow.register_project_member(&command)?,
        MembershipOp::Deactivate => uow.deactivate_project_member(&command)?,
    };
    uow.commit()?;
    Ok(outcome)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::BodConfig;
    use crate::host_lease::claim_write_host;
    use std::path::PathBuf;
    use std::time::{SystemTime, UNIX_EPOCH};

    const COMPANY: &str = "company-default";
    const PROJECT: &str = "project-1";
    const ADMIN: &str = "user-admin";
    const MEMBER: &str = "user-worker";
    const AT: &str = "2026-11-29T12:00:00Z";
    const NOW: i64 = 1_763_900_000_000;

    fn config() -> BodConfig {
        let mut config = BodConfig::default();
        config.sqlite.busy_timeout_ms = 5_000;
        config
    }

    fn open_store() -> SqliteStore {
        SqliteStore::in_memory(&config()).expect("内存库应可打开")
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

    fn seed_manager(store: &SqliteStore) {
        store
            .execute_batch_for_test(
                "INSERT INTO grants (principal_id, company_id, project_id, permission, revision, active)
                 VALUES ('user-admin', 'company-default', 'project-1', 'ManageScope', 1, 1)",
            )
            .expect("管理者授权夹具应写入");
    }

    fn command<'a>(
        actor: &'a Principal,
        principal_id: &'a str,
        op: MembershipOp,
        correlation_id: &'a str,
    ) -> MembershipCommand<'a> {
        MembershipCommand {
            company_id: COMPANY,
            project_id: PROJECT,
            principal_id,
            principal_kind: PrincipalKind::User,
            actor,
            op,
            correlation_id,
            decided_at: AT,
            now_ms: NOW,
        }
    }

    fn count_active(store: &SqliteStore, principal: &str) -> i64 {
        store
            .read_connection()
            .query_row(
                "SELECT COUNT(*) FROM project_members
                 WHERE company_id = ?1 AND project_id = ?2 AND principal_id = ?3 AND active = 1",
                rusqlite::params![COMPANY, PROJECT, principal],
                |row| row.get(0),
            )
            .expect("计数应成功")
    }

    fn count_all_members(store: &SqliteStore) -> i64 {
        store
            .read_connection()
            .query_row("SELECT COUNT(*) FROM project_members", [], |row| row.get(0))
            .expect("计数应成功")
    }

    fn count_audit(store: &SqliteStore, correlation_id: &str) -> i64 {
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

    fn count_audit_all(store: &SqliteStore) -> i64 {
        store
            .read_connection()
            .query_row("SELECT COUNT(*) FROM audit_events", [], |row| row.get(0))
            .expect("审计计数应成功")
    }

    fn count_revocations(store: &SqliteStore) -> i64 {
        store
            .read_connection()
            .query_row(
                "SELECT COUNT(*) FROM authorization_revocations",
                [],
                |row| row.get(0),
            )
            .expect("撤权计数应成功")
    }

    fn facts_of(store: &SqliteStore, principal: &str) -> crate::authorization::StageFacts {
        store
            .stage_facts(COMPANY, &DomainId::new(principal))
            .expect("应可装配")
    }

    #[test]
    fn manager_registers_a_member_and_stage_facts_see_them() {
        let mut store = open_store();
        seed_manager(&store);
        let actor = admin();
        let outcome = apply(
            &mut store,
            command(&actor, MEMBER, MembershipOp::Register, "req-reg-1"),
        )
        .expect("管理者应能登记");
        assert_eq!(outcome, MembershipOutcome::Registered { revision: 1 });
        assert_eq!(count_active(&store, MEMBER), 1);

        let facts = facts_of(&store, MEMBER);
        assert_eq!(
            facts.members,
            vec![(PROJECT.to_string(), DomainId::new(MEMBER))],
            "下一请求的 StageFacts 必须看见该成员"
        );
        assert_eq!(count_audit(&store, "req-reg-1"), 1);
    }

    #[test]
    fn non_manager_is_scope_denied_and_writes_zero_rows() {
        let mut store = open_store();
        seed_manager(&store);
        let actor = outsider();
        let err = apply(
            &mut store,
            command(&actor, MEMBER, MembershipOp::Register, "req-denied-1"),
        )
        .expect_err("非管理者必须被拒");
        assert_eq!(err.as_code(), Some(RecordRejection::ScopeDenied.as_code()));
        assert_eq!(count_all_members(&store), 0, "拒绝不得产生成员行");
        assert_eq!(count_audit(&store, "req-denied-1"), 0);
        assert!(facts_of(&store, MEMBER).members.is_empty());
    }

    #[test]
    fn deactivate_drops_member_from_the_next_stage_facts() {
        let mut store = open_store();
        seed_manager(&store);
        let actor = admin();
        apply(
            &mut store,
            command(&actor, MEMBER, MembershipOp::Register, "req-reg-2"),
        )
        .unwrap();
        assert_eq!(facts_of(&store, MEMBER).members.len(), 1);

        let outcome = apply(
            &mut store,
            command(&actor, MEMBER, MembershipOp::Deactivate, "req-off-1"),
        )
        .expect("管理者应能停用");
        assert_eq!(
            outcome,
            MembershipOutcome::Deactivated {
                revocation_revision: 1
            }
        );
        assert_eq!(count_active(&store, MEMBER), 0);

        let facts = facts_of(&store, MEMBER);
        assert!(
            facts.members.is_empty(),
            "停用后下一请求不得再把该主体视为成员"
        );
        assert_eq!(facts.revoked_at_revision, Some(1), "停用必须追加撤权修订");
    }

    #[test]
    fn register_is_idempotent_when_already_active() {
        let mut store = open_store();
        seed_manager(&store);
        let actor = admin();
        apply(
            &mut store,
            command(&actor, MEMBER, MembershipOp::Register, "req-reg-3"),
        )
        .unwrap();
        assert_eq!(count_audit_all(&store), 1, "首次登记恰好一行审计");

        let replay = apply(
            &mut store,
            command(&actor, MEMBER, MembershipOp::Register, "req-reg-3"),
        )
        .unwrap();
        assert_eq!(replay, MembershipOutcome::Unchanged);
        assert_eq!(count_active(&store, MEMBER), 1);
        assert_eq!(
            count_audit(&store, "req-reg-3"),
            1,
            "同关联重放不得追加第二行审计"
        );
        assert_eq!(count_audit_all(&store), 1);

        let again = apply(
            &mut store,
            command(&actor, MEMBER, MembershipOp::Register, "req-reg-3b"),
        )
        .unwrap();
        assert_eq!(again, MembershipOutcome::Unchanged);
        assert_eq!(count_audit(&store, "req-reg-3b"), 0, "纯重复不得追加审计");
        assert_eq!(count_audit_all(&store), 1, "无变更的请求合计仍是一行审计");
    }

    /// 审计写不进去，整条登记回滚：不允许「成员行成了、审计没有」。
    ///
    /// 构造方式是让业务字段全部合法、只有 `correlation_id` 过不了脱敏闸门。
    /// 授权先过（管理者 Grant 仍在），INSERT 发生在审计之前；若审计被放在
    /// 事务外，这个用例会看到一条落库的成员行——那正是要害。
    #[test]
    fn register_rolls_back_when_the_audit_row_is_refused() {
        let mut store = open_store();
        seed_manager(&store);
        let actor = admin();
        let err = apply(
            &mut store,
            command(&actor, MEMBER, MembershipOp::Register, "req-secret"),
        )
        .expect_err("审计拒收时登记必须失败");
        assert!(
            matches!(
                err,
                StoreError::Audit(crate::audit_log::AuditRejection::SecretInText(
                    "correlation_id"
                ))
            ),
            "{err:?}"
        );
        assert_eq!(count_all_members(&store), 0, "成员行必须一并回滚");
        assert_eq!(count_audit_all(&store), 0, "审计本身也不得留半条");
        assert_eq!(count_revocations(&store), 0, "失败不得留下撤权修订");
        assert!(
            facts_of(&store, MEMBER).members.is_empty(),
            "回滚后 StageFacts 不得把该主体当成成员"
        );

        apply(
            &mut store,
            command(&actor, MEMBER, MembershipOp::Register, "req-reg-after"),
        )
        .expect("回滚后连接必须能再开事务");
        assert_eq!(count_active(&store, MEMBER), 1);
        assert_eq!(count_audit_all(&store), 1);
    }

    #[test]
    fn reactivate_after_deactivate_restores_membership() {
        let mut store = open_store();
        seed_manager(&store);
        let actor = admin();
        apply(
            &mut store,
            command(&actor, MEMBER, MembershipOp::Register, "req-reg-4"),
        )
        .unwrap();
        apply(
            &mut store,
            command(&actor, MEMBER, MembershipOp::Deactivate, "req-off-2"),
        )
        .unwrap();
        let outcome = apply(
            &mut store,
            command(&actor, MEMBER, MembershipOp::Register, "req-reg-4b"),
        )
        .unwrap();
        assert_eq!(outcome, MembershipOutcome::Reactivated { revision: 2 });
        assert_eq!(
            facts_of(&store, MEMBER).members,
            vec![(PROJECT.to_string(), DomainId::new(MEMBER))]
        );
    }

    #[test]
    fn empty_ids_are_refused_before_any_write() {
        let mut store = open_store();
        seed_manager(&store);
        let actor = admin();
        let mut cmd = command(&actor, MEMBER, MembershipOp::Register, "req-empty");
        cmd.project_id = "  ";
        let err = apply(&mut store, cmd).expect_err("空项目必须拒绝");
        assert_eq!(err.as_code(), Some("BOD_MEMBER_INVALID"));
        assert_eq!(count_all_members(&store), 0);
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
                    .join(format!("bod-member-host-{}-{seq}", std::process::id()));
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
        seed_manager(&host.store);
        let actor = admin();
        host.apply_project_membership(command(
            &actor,
            MEMBER,
            MembershipOp::Register,
            "req-host-1",
        ))
        .expect("写宿主必须能登记成员");
        assert_eq!(
            facts_of(&host.store, MEMBER).members.len(),
            1,
            "经写宿主登记后 StageFacts 必须看见该成员"
        );
    }

    #[test]
    fn production_writer_lives_in_store_membership() {
        let writer = include_str!(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/src/store/membership.rs"
        ));
        assert!(
            writer.contains("INSERT INTO project_members"),
            "登记必须落在生产写入者"
        );
        assert!(
            writer.contains("UPDATE project_members SET active = 0"),
            "停用必须落在生产写入者"
        );
        let command = include_str!(concat!(env!("CARGO_MANIFEST_DIR"), "/src/membership.rs"));
        assert!(
            command.contains("authorize_stage"),
            "命令层必须先判 ManageScope"
        );
        assert!(
            command.contains("WriteHost::apply_project_membership"),
            "生产调用点必须写明经写宿主"
        );
    }
}
