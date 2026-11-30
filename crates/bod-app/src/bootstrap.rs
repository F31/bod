//! 冷启动的第一条管理权（切片 1 / 5.3 的入口前置）。
//!
//! 为什么需要它：`grants` 表在应用里**没有生产写入者**，而 `membership::apply` 与
//! `release_operator::apply` 都先判 `ManageScope`。于是「第一个管理者怎么来」只能
//! 手写 SQL——那条路没有审计、没有「只做一次」的约束，重启一次就能悄悄多授一个人。
//!
//! 三条硬边界：
//!
//! 1. **只在本机写宿主上**。入口是 `bod serve --db <库> --bootstrap-admin`，不提供
//!    HTTP 路由。授权对象是本机账户（`host_handshake::local_principal_id`），命令
//!    行**不接受主体参数**：能指定主体就等于把「谁是管理者」交给启动者，而 ADR-0007
//!    第 6 条否决的正是这条路。能运行这个命令，本来就得先持有库文件与写锁。
//! 2. **只在没有公司级管理者时生效**。已有生效的公司范围 `ManageScope` 就拒绝
//!    （`BOD_BOOTSTRAP_ALREADY_INITIALIZED`），不重复授权。项目范围的管理权不算
//!    「公司已有管理者」——它签不出发布操作人名单。
//! 3. **审计与授权同事务**。审计写不进去，授权行一起回滚；不做「先授权、审计后补」。
//!
//! 恢复路径：公司级管理权全部被撤销（`active = 0`）之后允许再引导一次。执行者仍须
//! 持有库文件与写锁，所以这不是绕过，而是「库的所有者重新拿回管理权」的唯一入口。

use crate::authorization::PrincipalKind;
use crate::store::{SqliteStore, StoreError};

/// 一次冷启动授权。字段刻意少：没有 `actor`——执行者就是要被授权的主体。
pub struct BootstrapCommand<'a> {
    pub company_id: &'a str,
    /// 被授权的主体。由调用方（`serve`）从本机账户取，不来自命令行。
    pub principal_id: &'a str,
    pub principal_kind: PrincipalKind,
    pub correlation_id: &'a str,
    pub decided_at: &'a str,
    pub now_ms: i64,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum BootstrapOutcome {
    /// 已授出公司范围 `ManageScope`。`revision` 是该主体在该公司该权限上的授权修订。
    Granted { revision: u64 },
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum BootstrapError {
    EmptyCompany,
    EmptyPrincipal,
    /// 已有生效的公司级管理权：不重复授予。
    AlreadyInitialized {
        active_managers: u64,
    },
}

impl BootstrapError {
    pub fn as_code(&self) -> &'static str {
        match self {
            Self::EmptyCompany | Self::EmptyPrincipal => "BOD_BOOTSTRAP_INVALID",
            Self::AlreadyInitialized { .. } => "BOD_BOOTSTRAP_ALREADY_INITIALIZED",
        }
    }

    pub fn explain(&self) -> String {
        match self {
            Self::EmptyCompany => "冷启动授权需要非空的 company_id".to_string(),
            Self::EmptyPrincipal => {
                "冷启动授权需要非空的本机主体：取不到账户名时不授权，不退化成占位主体".to_string()
            }
            Self::AlreadyInitialized { active_managers } => format!(
                "这家公司已有 {active_managers} 条生效的公司范围 ManageScope；\
                 --bootstrap-admin 不重复授权，本次没有改动任何授权行"
            ),
        }
    }
}

impl std::fmt::Display for BootstrapError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.explain())
    }
}

impl std::error::Error for BootstrapError {}

impl BootstrapCommand<'_> {
    fn validate(&self) -> Result<(), BootstrapError> {
        if self.company_id.trim().is_empty() {
            return Err(BootstrapError::EmptyCompany);
        }
        if self.principal_id.trim().is_empty() {
            return Err(BootstrapError::EmptyPrincipal);
        }
        Ok(())
    }
}

/// 经可写库授予公司范围 `ManageScope`。调用方必须已持有写宿主。
pub fn apply(
    store: &mut SqliteStore,
    command: BootstrapCommand<'_>,
) -> Result<BootstrapOutcome, StoreError> {
    command.validate().map_err(StoreError::from)?;
    let mut uow = store.transaction()?;
    let outcome = uow.bootstrap_company_admin(&command)?;
    uow.commit()?;
    Ok(outcome)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::authorization::Principal;
    use crate::config::BodConfig;
    use crate::domain::DomainId;
    use crate::membership::{MembershipCommand, MembershipOp};
    use crate::store::SqliteStore;

    const COMPANY: &str = "company-default";
    const PROJECT: &str = "project-1";
    const LOCAL: &str = "local-owner";
    const AT: &str = "2026-11-30T10:00:00Z";
    const NOW: i64 = 1_764_500_000_000;

    fn config() -> BodConfig {
        let mut config = BodConfig::default();
        config.sqlite.busy_timeout_ms = 5_000;
        config
    }

    fn open_store() -> SqliteStore {
        SqliteStore::in_memory(&config()).expect("内存库应可打开")
    }

    fn command(correlation_id: &str) -> BootstrapCommand<'_> {
        BootstrapCommand {
            company_id: COMPANY,
            principal_id: LOCAL,
            principal_kind: PrincipalKind::User,
            correlation_id,
            decided_at: AT,
            now_ms: NOW,
        }
    }

    fn scalar(store: &SqliteStore, sql: &str) -> i64 {
        store
            .read_connection()
            .query_row(sql, [], |row| row.get(0))
            .expect("计数应成功")
    }

    fn grant_rows(store: &SqliteStore) -> i64 {
        scalar(store, "SELECT COUNT(*) FROM grants")
    }

    #[test]
    fn bootstrap_grants_company_scope_manage_scope_and_leaves_an_audit_row() {
        let mut store = open_store();
        let outcome = apply(&mut store, command("bootstrap-1")).expect("空库应可引导");
        assert_eq!(outcome, BootstrapOutcome::Granted { revision: 1 });
        assert_eq!(grant_rows(&store), 1);
        assert_eq!(
            scalar(
                &store,
                "SELECT COUNT(*) FROM grants
                 WHERE principal_id = 'local-owner' AND company_id = 'company-default'
                   AND project_id IS NULL AND permission = 'ManageScope' AND active = 1"
            ),
            1,
            "授权必须是公司范围、生效，且权限就是 ManageScope"
        );
        assert_eq!(
            scalar(
                &store,
                "SELECT COUNT(*) FROM audit_events
                 WHERE action = 'bootstrap-company-admin' AND decision = 'allowed'
                   AND correlation_id = 'bootstrap-1'"
            ),
            1,
            "授权必须留下可查的审计行"
        );
    }

    /// 真正的验收：引导出来的管理者能走**已有的**成员登记入口。
    ///
    /// 只断言「grants 里有一行」是不够的——那一行可能范围写错、权限写错，
    /// 而 `membership::apply` 照样会拒。这条用例把两件事接起来。
    #[test]
    fn the_bootstrapped_admin_can_register_the_first_member() {
        let mut store = open_store();
        apply(&mut store, command("bootstrap-2")).expect("空库应可引导");
        let actor = Principal {
            id: DomainId::new(LOCAL),
            kind: PrincipalKind::User,
            claimed_roles: Vec::new(),
        };
        let outcome = crate::membership::apply(
            &mut store,
            MembershipCommand {
                company_id: COMPANY,
                project_id: PROJECT,
                principal_id: "user-first-worker",
                principal_kind: PrincipalKind::User,
                actor: &actor,
                op: MembershipOp::Register,
                correlation_id: "req-first-member",
                decided_at: AT,
                now_ms: NOW,
            },
        )
        .expect("冷启动的管理者必须能登记第一个成员");
        assert!(outcome.changed(), "{outcome:?}");
        assert_eq!(
            scalar(
                &store,
                "SELECT COUNT(*) FROM project_members WHERE active = 1"
            ),
            1
        );
    }

    /// 第二次引导必须被拒：这是「只能成功一次」的唯一实现方式。
    #[test]
    fn a_second_bootstrap_is_refused_and_writes_nothing() {
        let mut store = open_store();
        apply(&mut store, command("bootstrap-3")).unwrap();
        let before = grant_rows(&store);

        let err = apply(&mut store, command("bootstrap-4")).expect_err("已有管理者时不得重复授权");
        assert_eq!(
            err.as_code(),
            Some("BOD_BOOTSTRAP_ALREADY_INITIALIZED"),
            "{err:?}"
        );
        assert_eq!(grant_rows(&store), before, "被拒不得新增授权行");
        assert_eq!(
            scalar(&store, "SELECT COUNT(*) FROM audit_events"),
            1,
            "被拒不得追加审计行"
        );
    }

    /// 项目范围的管理权不算「公司已有管理者」：它签不出发布操作人名单，
    /// 所以此时仍要允许引导公司级管理者。
    #[test]
    fn a_project_scoped_manager_does_not_block_the_company_bootstrap() {
        let mut store = open_store();
        store
            .execute_batch_for_test(
                "INSERT INTO grants (principal_id, company_id, project_id, permission, revision, active)
                 VALUES ('someone-else', 'company-default', 'project-1', 'ManageScope', 1, 1)",
            )
            .expect("夹具应写入项目范围授权");
        let outcome =
            apply(&mut store, command("bootstrap-5")).expect("公司级管理者仍缺，应可引导");
        assert_eq!(outcome, BootstrapOutcome::Granted { revision: 1 });
        assert_eq!(grant_rows(&store), 2);
    }

    /// 撤销之后的恢复路径：公司级管理权全部失效时允许再引导一次，
    /// 且同一主体的授权修订**必须推进**——`grants` 的主键是
    /// `(principal_id, company_id, permission, revision)`，沿用修订 1 会撞主键。
    #[test]
    fn bootstrap_is_allowed_again_after_the_company_admin_is_revoked() {
        let mut store = open_store();
        apply(&mut store, command("bootstrap-6")).unwrap();
        store
            .execute_batch_for_test(
                "UPDATE grants SET active = 0 WHERE permission = 'ManageScope' AND project_id IS NULL",
            )
            .expect("撤权夹具应写入");

        let outcome =
            apply(&mut store, command("bootstrap-7")).expect("没有生效管理者时应可再引导");
        assert_eq!(outcome, BootstrapOutcome::Granted { revision: 2 });
        assert_eq!(
            scalar(
                &store,
                "SELECT COUNT(*) FROM grants
                 WHERE principal_id = 'local-owner' AND active = 1"
            ),
            1
        );
        assert_eq!(grant_rows(&store), 2, "旧行保留，新行追加");
    }

    /// 空主体不得退化成占位主体：那会让审计归属变成一句假话。
    #[test]
    fn an_empty_principal_is_refused_before_any_write() {
        let mut store = open_store();
        let mut cmd = command("bootstrap-8");
        cmd.principal_id = "  ";
        let err = apply(&mut store, cmd).expect_err("空主体必须拒绝");
        assert_eq!(err.as_code(), Some("BOD_BOOTSTRAP_INVALID"));
        assert_eq!(grant_rows(&store), 0);
        assert_eq!(scalar(&store, "SELECT COUNT(*) FROM audit_events"), 0);
    }

    /// 审计被拒（关联 ID 撞脱敏闸门）时授权行一起回滚。
    /// 「授权成了、审计没有」正是要防的那种半截事实。
    #[test]
    fn the_grant_rolls_back_when_the_audit_row_is_refused() {
        let mut store = open_store();
        let err =
            apply(&mut store, command("bootstrap-secret")).expect_err("审计拒收时不得留下授权行");
        assert!(
            matches!(
                err,
                StoreError::Audit(crate::audit_log::AuditRejection::SecretInText(
                    "correlation_id"
                ))
            ),
            "{err:?}"
        );
        assert_eq!(grant_rows(&store), 0, "授权行必须一并回滚");
        assert_eq!(scalar(&store, "SELECT COUNT(*) FROM audit_events"), 0);

        apply(&mut store, command("bootstrap-9")).expect("回滚后连接必须能再开事务");
        assert_eq!(grant_rows(&store), 1);
    }

    /// 生产写入者必须落在 store 子模块，且入口只有宿主：把注释里的承诺钉成断言。
    #[test]
    fn the_writer_lives_in_the_store_and_is_only_reachable_from_serve() {
        let writer = include_str!(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/src/store/bootstrap.rs"
        ));
        assert!(
            writer.contains("INSERT INTO grants"),
            "授权行必须由这条生产写入者落库"
        );
        assert!(
            writer.contains("AuditAction::BootstrapCompanyAdmin"),
            "审计动作必须走词表里的动作，不能手写字符串"
        );
        let serve = include_str!(concat!(env!("CARGO_MANIFEST_DIR"), "/../bod/src/main.rs"));
        assert!(
            serve.contains("--bootstrap-admin"),
            "入口必须挂在 bod serve 上，不另开 HTTP 路由"
        );
        let api = include_str!(concat!(env!("CARGO_MANIFEST_DIR"), "/src/delivery_api.rs"));
        assert!(
            !api.contains("/bootstrap"),
            "HTTP 面不得出现引导入口：远程调用者不能给自己授管理权"
        );
    }
}
