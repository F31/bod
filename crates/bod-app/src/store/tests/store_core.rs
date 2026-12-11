//! 迁移、pragma、事务边界、条件更新与版本冲突。

use super::*;

use crate::domain::model::{Phase, Principal, ResourceMeta, ResourceStatus, WriterKind};
use crate::domain::rules::assign_issue;
use std::path::PathBuf;
use std::sync::{Arc, Barrier};
use std::thread;

#[test]
fn historical_cross_company_verification_cannot_override_scoped_state() {
    let mut store = SqliteStore::in_memory(&config()).unwrap();
    store.conn.execute_batch("INSERT INTO artifacts(uid,company_id,project_id,kind,title,owner_id,created_at_ms) VALUES('scope-a','company-a','p','source_code','t','actor',0); INSERT INTO artifact_revisions(revision_id,company_id,artifact_id,storage_kind,storage_ref,digest,size_bytes,mime,produced_by,created_at_ms) VALUES('scope-r','company-a','scope-a','external','git:x#y','aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa',1,'x','actor',0); INSERT INTO verification_records(record_id,company_id,revision_id,state,actor_id,verification_rules,environment,observed_at_ms) VALUES('good','company-a','scope-r','pending','a','rules','env',1); DROP TRIGGER verification_records_scope_guard; INSERT INTO verification_records(record_id,company_id,revision_id,state,actor_id,verification_rules,environment,observed_at_ms) VALUES('legacy-foreign','company-b','scope-r','verified','b','rules','env',2);").unwrap();
    store.conn.execute("INSERT INTO verification_records(record_id,company_id,revision_id,state,actor_id,verification_rules,environment,observed_at_ms) VALUES('legacy-foreign-2','company-b','scope-r','rejected','b','rules','env',3)", []).unwrap();
    store
        .conn
        .execute_batch(include_str!(
            "../../../migrations/041_verification_scope_guard.sql"
        ))
        .unwrap();
    assert_eq!(
        store
            .transaction()
            .unwrap()
            .latest_verification_for_company("company-a", "scope-r")
            .unwrap()
            .unwrap()
            .state,
        VerificationState::Pending
    );
    assert!(
        store
            .list_verifications_for_company("company-b")
            .unwrap()
            .is_empty()
    );
    assert!(store.conn.execute("INSERT INTO verification_records(record_id,company_id,revision_id,state,actor_id,verification_rules,environment,observed_at_ms) VALUES('new-foreign','company-b','scope-r','verified','b','rules','env',3)", []).is_err());
    let anomalies = store
        .verification_scope_anomalies("company-a", 0, 1)
        .unwrap();
    assert_eq!(anomalies.len(), 1);
    assert_eq!(anomalies[0].record_id, "legacy-foreign");
    assert_eq!(anomalies[0].reason, "verification_company_mismatch");
    assert_eq!(
        store
            .count_verification_scope_anomalies("company-a")
            .unwrap(),
        2
    );
    assert!(
        store
            .verification_scope_anomalies("company-b", 0, 10)
            .unwrap()
            .is_empty()
    );
    assert!(
        store
            .verification_scope_anomalies("company-a", 0, 0)
            .unwrap()
            .is_empty()
    );
    let next = store
        .verification_scope_anomalies("company-a", anomalies[0].sequence, 1)
        .unwrap();
    assert_eq!(next.len(), 1);
    assert_eq!(next[0].record_id, "legacy-foreign-2");
    assert!(
        store
            .verification_scope_anomalies("company-a", next[0].sequence, 1)
            .unwrap()
            .is_empty()
    );
    let changes_before: i64 = store
        .conn
        .query_row("SELECT total_changes()", [], |row| row.get(0))
        .unwrap();
    let report = crate::lifecycle_recovery::run_doctor(
        &mut store,
        "company-a",
        &crate::lifecycle_recovery::DoctorOptions::default(),
        10,
    )
    .unwrap();
    let changes_after: i64 = store
        .conn
        .query_row("SELECT total_changes()", [], |row| row.get(0))
        .unwrap();
    assert_eq!(changes_before, changes_after, "诊断不得写入业务记录");
    assert_eq!(
        report.check("verification_scope_integrity").unwrap().status,
        crate::lifecycle_recovery::CheckStatus::Warn
    );
    assert!(report.gate.allowed, "异常仅提示对账，不冻结无关派发");
    assert!(
        store
            .conn
            .query_row(
                "SELECT COUNT(*) FROM verification_records WHERE record_id='legacy-foreign'",
                [],
                |row| row.get::<_, i64>(0)
            )
            .unwrap()
            == 1,
        "历史异常需保留供核查"
    );
}

#[test]
fn verification_order_survives_vacuum_snapshot_and_is_immutable() {
    let source = temp_db();
    let snapshot = temp_db();
    let mut store = SqliteStore::open(&source, &config()).unwrap();
    store.conn.execute_batch("INSERT INTO verification_records(record_id,company_id,revision_id,state,actor_id,verification_rules,environment,observed_at_ms) VALUES('o1','c','r','verified','a','rules','env',1000),('o2','c','r','waived','a','rules','env',1);").unwrap();
    assert_eq!(
        store
            .transaction()
            .unwrap()
            .latest_verification("r")
            .unwrap()
            .unwrap()
            .state,
        VerificationState::Waived
    );
    assert!(
        store
            .conn
            .execute(
                "UPDATE verification_record_order SET seq=99 WHERE record_id='o1'",
                []
            )
            .is_err()
    );
    assert!(
        store
            .conn
            .execute(
                "DELETE FROM verification_record_order WHERE record_id='o1'",
                []
            )
            .is_err()
    );
    assert!(
        store
            .conn
            .execute(
                "UPDATE verification_records SET state='verified' WHERE record_id='o2'",
                []
            )
            .is_err()
    );
    store
        .conn
        .execute(
            "VACUUM INTO ?1",
            rusqlite::params![snapshot.to_str().unwrap()],
        )
        .unwrap();
    let mut restored = SqliteStore::open(&snapshot, &config()).unwrap();
    assert_eq!(
        restored
            .transaction()
            .unwrap()
            .latest_verification("r")
            .unwrap()
            .unwrap()
            .state,
        VerificationState::Waived
    );
    let seqs: Vec<i64> = restored
        .conn
        .prepare("SELECT seq FROM verification_record_order ORDER BY seq")
        .unwrap()
        .query_map([], |row| row.get(0))
        .unwrap()
        .collect::<Result<_, _>>()
        .unwrap();
    assert_eq!(seqs.len(), 2);
    assert!(seqs[0] < seqs[1]);
    drop(restored);
    drop(store);
    let _ = std::fs::remove_file(source);
    let _ = std::fs::remove_file(snapshot);
}

#[test]
fn verification_order_backfills_existing_rows_in_observed_database_order() {
    let conn = rusqlite::Connection::open_in_memory().unwrap();
    conn.execute_batch("CREATE TABLE verification_records(record_id TEXT PRIMARY KEY); INSERT INTO verification_records(record_id) VALUES('old-a'),('old-b');").unwrap();
    conn.execute_batch(include_str!(
        "../../../migrations/040_verification_record_order.sql"
    ))
    .unwrap();
    conn.execute_batch(include_str!(
        "../../../migrations/040_verification_record_order.sql"
    ))
    .unwrap();
    let names: Vec<String> = conn
        .prepare("SELECT record_id FROM verification_record_order ORDER BY seq")
        .unwrap()
        .query_map([], |row| row.get(0))
        .unwrap()
        .collect::<Result<_, _>>()
        .unwrap();
    assert_eq!(names, vec!["old-a", "old-b"]);
}

fn temp_db() -> PathBuf {
    // 独占目录 + 尚不存在的库文件：PID 复用不会打开上一次运行留下的库。
    crate::test_support::fresh_db("store-test")
}

fn issue() -> Issue {
    Issue {
        meta: ResourceMeta {
            uid: DomainId::new("issue-1"),
            company_id: DomainId::new("company-default"),
            project_id: Some(DomainId::new("project-1")),
            resource_version: Version::INITIAL,
            generation: 1,
            deletion_requested_at: None,
        },
        kind: IssueKind::Coding,
        repository: Some(crate::domain::RepositoryContext {
            provider: "local".to_string(),
            repository_id: "repo-1".to_string(),
        }),
        spec: crate::domain::IssueSpec {
            title: "实现登录".to_string(),
            assignment: None,
            acceptance: AcceptanceCriteria {
                criteria: vec!["测试通过".to_string()],
            },
        },
        status: ResourceStatus {
            phase: Phase::Pending,
            observed_generation: 1,
            conditions: Vec::new(),
        },
    }
}

#[test]
fn migration_creates_all_d1_tables() {
    let store = SqliteStore::in_memory(&config()).expect("内存库应可打开");
    let count: i64 = store
        .conn
        .query_row(
            "SELECT COUNT(*) FROM sqlite_master WHERE type = 'table' AND name NOT LIKE 'sqlite_%'",
            [],
            |row| row.get(0),
        )
        .expect("应能查询表目录");
    assert_eq!(
        count, 145,
        "应创建 9 张 D1 + 3 张 D2 + 4 张 D3 + 6 张 D4 + 10 张 D5 + 5 张 D6 + 12 张 P2 表 \
             + 1 张审计表 + 3 张交付跟踪表（016）+ 4 张来源表（017：身份/候选/修订/观察关联）\
             + 2 张去重表（018：命令回执/来源关系）\
             + 1 张关联表（019：内部工作包关联）\
             + 4 张授权事实表（020：项目成员/客户绑定/发布操作人/撤权修订）\
             + 2 张表（022：delivery_drafts；023：delivery_send_intents；021 已作废）\
             + 2 张更正表（024：delivery_corrections / delivery_correction_downstreams）\
             + 3 张委任表（025：委任 / 撤权事件 / 观察关联）\
             + 1 张目标绑定表（026：delivery_send_intent_bindings）\
             + 4 张分发授权表（027：负责人/通道策略/目标授予/逐次批准）\
             + 1 张协调运行表（028：coordination_runs）\
             + 1 张缺口表（029：coordination_gaps）\
             + 2 张代次表（030：organization_generations / work_package_tiers）\
             + 1 张分发意图表（031：delivery_dispatches）\
             + 1 张部署纠正表（032：delivery_deploy_corrections）\
             + 1 张分发重验表（033：delivery_dispatch_reviews）\
             + 1 张预算出站归属表（034：budget_outbox_scopes）\
             + 1 张清理出站归属表（035：cleanup_outbox_scopes）\
             + 1 张合并队列表（036：merge_queue_items）\
             + 1 张共享声明表（037：merge_queue_claims）\
             + 1 张目标观察表（038：merge_queue_target_observations）\
             + 1 张交付候选绑定表（039：delivery_candidate_bindings）\
             + 1 张验证追加顺序表（040：verification_record_order）\
             + 2 张仓库身份表（042：repository_registrations / repository_revocations）\
             + 1 张合并仓库绑定表（043：merge_repository_bindings）\
             + 3 张文件上传表（044：渠道/撤销/回执）\
             + 1 张合并 Git 双亲检查表（045：merge_queue_git_inspections）\
             + 1 张合并树核对表（046：merge_queue_tree_checks）\
             + 1 张合并宿主命令证据表（047：merge_queue_host_checks）\
             + 1 张合并 expected-old 更新表（048：merge_queue_ref_updates）\
             + 1 张合并独立接受表（049：merge_queue_acceptances）\
             + 1 张历史无绑定撤回表（050：merge_queue_legacy_withdrawals）\
             + 4 张权威计划表（051：plan_revisions / plan_revision_items / plan_revision_claims / merge_queue_plan_sources）\
             + 1 张合并队列消费表（052：merge_queue_consumptions）\
             + 1 张合并队列重建表（053：merge_queue_rebuilds）\
             + 1 张合并队列 D5 验证指针表（054：merge_queue_verifications）\
             + 1 张合并队列 D5 接受指针表（055：merge_queue_artifact_acceptances）\
             + 1 张合并队列票据核销表（056：merge_queue_ticket_redemptions）\
             + 1 张宿主运行记录表（057：host_runtime）\
             + 2 张隐私统计表（058：analytics_settings / analytics_queue）\
             + 4 张材料处置表（059：materials / material_references / material_access_grants / material_disposals）\
             + 3 张处置回执与恢复表（060：material_disposal_receipts / material_receipt_items / material_recovery_runs）\
             + 1 张设备签署表（061：delivery_signoffs）\
             + 1 张人工拒绝表（062：delivery_rejections）\
             + 1 张上下文引用表（063：delivery_context_refs）\
             + 1 张主体凭据表（064：subject_credentials）\
             + 1 张观察内容语义表（065：delivery_observation_semantics）\
             + 1 张客户签收回执表（066：delivery_acceptance_receipts）\
             + 1 张附件元数据表（067：material_attachments）\
             + 1 张委任 epoch 表（068：observation_delegation_authority）\
             + 1 张影响依赖边表（069：impact_dependency_edges）\
             + 1 张已导出副本表（070：material_exported_copies）\
             + 1 张备份保留期表（071：backup_retention）\n             + 13 张节点接入表（072：配对码/配对/节点/公钥/令牌/适配器/项目/任务/事件/请求/意图/下行/制品票）"
    );
}

#[test]
fn pragma_profile_is_verified() {
    let path = temp_db();
    let store = SqliteStore::open(&path, &config()).expect("文件库应可打开");
    let journal: String = store
        .conn
        .query_row("PRAGMA journal_mode", [], |row| row.get(0))
        .unwrap();
    assert_eq!(journal.to_ascii_lowercase(), "wal");
    let synchronous: i64 = store
        .conn
        .query_row("PRAGMA synchronous", [], |row| row.get(0))
        .unwrap();
    assert_eq!(synchronous, 2, "FULL 对应 SQLite synchronous=2");
    let busy: i64 = store
        .conn
        .query_row("PRAGMA busy_timeout", [], |row| row.get(0))
        .unwrap();
    assert_eq!(busy, 5_000);
    drop(store);
    for suffix in ["", "-wal", "-shm"] {
        let _ = fs::remove_file(PathBuf::from(format!("{}{}", path.display(), suffix)));
    }
}

#[test]
fn event_and_grant_commit_in_one_uow() {
    let mut store = SqliteStore::in_memory(&config()).expect("内存库应可打开");
    let scope = Scope {
        company_id: DomainId::new("company-default"),
        project_id: Some(DomainId::new("project-1")),
        issue_id: None,
    };
    let grant = Grant {
        principal_id: DomainId::new("coder-1"),
        scope: scope.clone(),
        permission: Permission::Dispatch,
        revision: 7,
        active: true,
    };
    {
        let uow = store.transaction().expect("BEGIN IMMEDIATE 应成功");
        uow.insert_event("evt-1", "company-default", "issue-1", 1, "{}")
            .unwrap();
        uow.insert_grant(&grant).unwrap();
        uow.commit().unwrap();
    }
    let events: i64 = store
        .conn
        .query_row("SELECT COUNT(*) FROM events", [], |row| row.get(0))
        .unwrap();
    let grants: i64 = store
        .conn
        .query_row("SELECT COUNT(*) FROM grants", [], |row| row.get(0))
        .unwrap();
    assert_eq!((events, grants), (1, 1));
}

#[test]
fn rollback_leaves_no_partial_write() {
    let mut store = SqliteStore::in_memory(&config()).expect("内存库应可打开");
    let uow = store.transaction().unwrap();
    uow.insert_issue(&issue()).unwrap();
    uow.rollback().unwrap();
    let count: i64 = store
        .conn
        .query_row("SELECT COUNT(*) FROM issues", [], |row| row.get(0))
        .unwrap();
    assert_eq!(count, 0, "回滚后不应留下部分写入");
}

#[test]
fn concurrent_conditional_update_only_one_succeeds() {
    let path = temp_db();
    let cfg = config();
    {
        let mut store = SqliteStore::open(&path, &cfg).expect("建库应成功");
        let uow = store.transaction().unwrap();
        uow.insert_issue(&issue()).unwrap();
        uow.commit().unwrap();
    }

    // 屏障放在「连接已建立、写锁还没拿」这一步：这条用例要测的是**并发条件更新**，
    // 不是**并发打开**。两个线程同时 open 同一个库时，其中一个会撞上「应用迁移期间
    // 文件暂时不可写」（`attempt to write a readonly database`）——那是 SQLite 的打开
    // 竞态，与条件更新的语义无关。063 新增一个迁移脚本之后 open 的写窗口变长，
    // 这条用例因此在全量并发下偶发红（单跑 3 次全绿，见报告 §37.7）。
    // 把 barrier 移到 open 之后：两个线程仍在同一时刻抢写锁，断言一条没改。
    let barrier = Arc::new(Barrier::new(2));
    let results: Vec<bool> = thread::scope(|scope| {
        let handles: Vec<_> = (0..2)
            .map(|_| {
                let path = path.clone();
                let cfg = cfg.clone();
                let barrier = Arc::clone(&barrier);
                scope.spawn(move || {
                    let mut store = match SqliteStore::open(&path, &cfg) {
                        Ok(store) => store,
                        Err(err) => panic!("连接失败: {err}"),
                    };
                    barrier.wait();
                    let uow = match store.transaction() {
                        Ok(uow) => uow,
                        // 写锁竞争失败：不成功，但不视为测试错误。
                        Err(err) if err.to_string().contains("database is locked") => {
                            return false;
                        }
                        Err(err) => panic!("BEGIN IMMEDIATE 失败: {err}"),
                    };
                    // 领域命令会把 resourceVersion 从 1 递增到 2 后再做条件更新。
                    let mut next = issue();
                    next.meta.resource_version = Version(2);
                    match uow.update_issue_conditional(&next, Version::INITIAL) {
                        Ok(()) => uow.commit().is_ok(),
                        Err(StoreError::VersionConflict { .. }) => false,
                        Err(err) => panic!("条件更新失败: {err}"),
                    }
                })
            })
            .collect();
        handles
            .into_iter()
            .map(|handle| handle.join().expect("线程不应 panic"))
            .collect()
    });

    assert_eq!(
        results.iter().filter(|ok| **ok).count(),
        1,
        "只有一个条件更新成功: {results:?}"
    );
    let _ = fs::remove_file(&path);
}

#[test]
fn stale_version_update_returns_current_version() {
    let path = temp_db();
    let cfg = config();
    let committed = {
        let mut store = SqliteStore::open(&path, &cfg).expect("建库应成功");
        let uow = store.transaction().unwrap();
        uow.insert_issue(&issue()).unwrap();
        uow.commit().unwrap();
        let mut next = issue();
        next.meta.resource_version = Version(2);
        next.spec.title = "第二次写入".to_string();
        let uow = store.transaction().unwrap();
        uow.update_issue_conditional(&next, Version::INITIAL)
            .unwrap();
        uow.commit().unwrap();
        next
    };
    let mut store = SqliteStore::open(&path, &cfg).expect("第二连接应成功");
    let uow = store.transaction().unwrap();
    let err = uow
        .update_issue_conditional(&committed, Version::INITIAL)
        .expect_err("过期版本必须被拒绝");
    assert!(matches!(
        err,
        StoreError::VersionConflict {
            current: Version(2)
        }
    ));
    uow.rollback().expect("测试结束应显式回滚");
    let _ = fs::remove_file(&path);
}

#[test]
fn assigned_issue_persists_owner_and_revision() {
    let mut store = SqliteStore::in_memory(&config()).unwrap();
    let scope = Scope {
        company_id: DomainId::new("company-default"),
        project_id: Some(DomainId::new("project-1")),
        issue_id: None,
    };
    let grants = vec![
        Grant {
            principal_id: DomainId::new("manager-1"),
            scope: scope.clone(),
            permission: Permission::ManageScope,
            revision: 1,
            active: true,
        },
        Grant {
            principal_id: DomainId::new("coder-1"),
            scope: scope.clone(),
            permission: Permission::Dispatch,
            revision: 7,
            active: true,
        },
    ];
    let assigned = assign_issue(
        &issue(),
        crate::domain::Owner {
            kind: OwnerKind::Agent,
            id: DomainId::new("coder-1"),
        },
        7,
        &Principal {
            id: DomainId::new("manager-1"),
            kind: crate::domain::PrincipalKind::User,
            claimed_roles: Vec::new(),
        },
        &grants,
    )
    .expect("直接指派应成功");
    let _ = WriterKind::DomainCommand;
    let uow = store.transaction().unwrap();
    uow.insert_issue(&assigned).unwrap();
    uow.commit().unwrap();
    let (owner, revision): (String, i64) = store
        .conn
        .query_row(
            "SELECT owner_id, assignment_grant_revision FROM issues WHERE uid = 'issue-1'",
            [],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )
        .unwrap();
    assert_eq!(owner, "coder-1");
    assert_eq!(revision, 7);
}

/// 只读挂载（P8 7.6.2）：能读既有库，写不进去，缺文件时不建空库。
///
/// 三条断言各挡一个具体缺陷：
/// - 读不到 → 控制面每次请求 404，看起来像权限问题；
/// - 写得进 → 控制面成了第二个写者，违反 8.1 的单写边界；
/// - 建空库 → 路径写错被伪装成「库里没数据」，且在生产目录留下一个空库。
#[test]
fn readonly_mount_reads_existing_db_and_refuses_to_write_or_create() {
    let path = temp_db();
    {
        let store = SqliteStore::open(&path, &config()).expect("建库应成功");
        store
            .execute_batch_for_test("CREATE TABLE readonly_probe (x INTEGER)")
            .expect("写库应成功");
    }

    let read = SqliteStore::open_existing_readonly(&path, &config()).expect("只读挂载应成功");
    let tables: i64 = read
        .read_connection()
        .query_row("SELECT COUNT(*) FROM readonly_probe", [], |row| row.get(0))
        .expect("只读连接应读得到既有表");
    assert_eq!(tables, 0, "读得到内容，只是没有行");

    let denied = read.execute_batch_for_test("INSERT INTO readonly_probe VALUES (1)");
    assert!(denied.is_err(), "只读连接必须写不进去");

    let missing = path.with_extension("absent.db");
    match SqliteStore::open_existing_readonly(&missing, &config()) {
        Err(StoreError::MissingDatabase(reported)) => assert_eq!(reported, missing),
        Err(other) => panic!("缺文件必须报 MissingDatabase，实际：{other}"),
        Ok(_) => panic!("缺文件不得被打开（那意味着顺手建了空库）"),
    }
    assert!(!missing.exists(), "只读挂载不得创建空库");
    let _ = std::fs::remove_file(&path);
}

/// 028 必须可重放：同一个文件库连开两次，第二次不得报错。
///
/// 这条用例不是形式主义——`026` 就是因为给已有表 `ALTER TABLE ADD COLUMN`，
/// 第二次打开直接报 `duplicate column name`，而当时只在全量测试里才暴露。
/// 迁移是**每次 `open` 都重放**（`store.rs` 的 `for migration in MIGRATIONS`），
/// 所以任何新脚本都要过这一关；只查「表建出来了」不算过。
#[test]
fn reopening_the_database_replays_028_and_029_without_error() {
    let path = temp_db();

    let first = SqliteStore::open(&path, &config()).expect("首次打开应成功");
    let tables_first: i64 = first
        .conn
        .query_row(
            "SELECT COUNT(*) FROM sqlite_master WHERE type = 'table' AND name NOT LIKE 'sqlite_%'",
            [],
            |row| row.get(0),
        )
        .expect("应能查表目录");
    drop(first);

    let second = SqliteStore::open(&path, &config()).expect("重开应成功：迁移必须可重放");
    let tables_second: i64 = second
        .conn
        .query_row(
            "SELECT COUNT(*) FROM sqlite_master WHERE type = 'table' AND name NOT LIKE 'sqlite_%'",
            [],
            |row| row.get(0),
        )
        .expect("应能查表目录");
    assert_eq!(
        tables_first, tables_second,
        "重放不得改变表数量：变了说明有脚本不幂等"
    );

    let runs: i64 = second
        .conn
        .query_row("SELECT COUNT(*) FROM coordination_runs", [], |row| {
            row.get(0)
        })
        .expect("028 的表应存在");
    assert_eq!(runs, 0, "新表初始为空");

    // 029 与 028 同一类风险：只要有一条语句不幂等，第二次打开就会炸或被 CHECK 拒。
    let gaps: i64 = second
        .conn
        .query_row("SELECT COUNT(*) FROM coordination_gaps", [], |row| {
            row.get(0)
        })
        .expect("029 的表应存在");
    assert_eq!(gaps, 0, "新表初始为空");

    let _ = std::fs::remove_file(&path);
}
