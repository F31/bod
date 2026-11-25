//! 组织代次（P9 1.7/1.8/1.9）：无差量不加代次、有差量只进一号且多包同号、
//! 旧代次被拒、同缺口重放不前进、复核失败整条回滚。
//!
//! 这里有一条用例**故意让事务失败再读库**：只断言「返回了错误」是不够的——真正的风险是
//! 组级行写进去了、包侧号也走了，而调用方只看到一句错误。断言必须落在库里的行数上。

use super::*;

use crate::collaboration_plan::{DeltaKind, PlanChange, ReorgDelta, ReorgOutcome};
use crate::coordination_run::{Branch, CommitOutcome, TriggerKind};
use crate::domain::DomainId;
use crate::domain::WorkPackageState;
use crate::store::gaps::{GapKey, GapState, NewGap, SubjectKind};
use crate::store::generations::{
    CommitResult, GenerationError, PackageAssignment, RegroupRequest, RunContext, RunOutcome,
};
use rusqlite::params;
use std::path::PathBuf;
use std::sync::atomic::{AtomicUsize, Ordering};

const COMPANY: &str = "company-default";
const PROJECT: &str = "project-alpha";
/// 执行改组的主体。改组要有派工权（4.2 的授权围栏），所以每个「本该提交成功」的
/// 夹具都得先给它一行 `Dispatch`——这不是装饰，缺了它提交就该被拒。
const ACTOR: &str = "user-dispatcher";

static COUNTER: AtomicUsize = AtomicUsize::new(0);

fn temp_db() -> PathBuf {
    let n = COUNTER.fetch_add(1, Ordering::Relaxed);
    std::env::temp_dir().join(format!("bod-gen-test-{}-{n}.db", std::process::id()))
}

fn store() -> SqliteStore {
    SqliteStore::in_memory(&config()).expect("内存库应可打开")
}

/// 直接插一行工作包：这些用例关心的是代次表与围栏，不是 `Issue` 领域对象的装配。
/// 顺带把「新包自动得到包侧行」这条触发器也走通了。
fn insert_issue(store: &mut SqliteStore, uid: &str, project: &str) {
    with_uow(store, |uow| {
        uow.conn
            .execute(
                "INSERT INTO issues (uid, company_id, project_id, kind, title)
                 VALUES (?1, ?2, ?3, 'Coding', ?4)",
                params![uid, COMPANY, project, format!("标题 {uid}")],
            )
            .expect("插入工作包");
    });
}

/// 给执行者一行覆盖本项目的派工权。`OR IGNORE`：同一主体多行同修订在
/// `grants` 主键上会撞，重复播种是夹具的常态而不是错误。
fn grant_dispatch(store: &mut SqliteStore, principal: &str, project: &str) {
    with_uow(store, |uow| {
        uow.conn
            .execute(
                "INSERT OR IGNORE INTO grants
                     (principal_id, company_id, project_id, permission, revision, active)
                 VALUES (?1, ?2, ?3, 'Dispatch', 1, 1)",
                params![principal, COMPANY, project],
            )
            .expect("写入派工权");
    });
}

fn gap_key(subject: &str) -> GapKey {
    GapKey {
        company_id: COMPANY.to_string(),
        subject_kind: SubjectKind::WorkPackage,
        subject_id: subject.to_string(),
        rule_revision: "rules-r3".to_string(),
        trigger_source: "evidence-change".to_string(),
        window_key: "win-1".to_string(),
    }
}

fn open_gap(store: &mut SqliteStore, key: &GapKey, revision: i64) {
    with_uow(store, |uow| {
        let (row, inserted) = uow
            .open_or_touch_gap(
                &NewGap {
                    key: key.clone(),
                    state: GapState::NeedsEvidence,
                    first_seen_revision: revision,
                    last_seen_revision: revision,
                },
                1_000,
            )
            .expect("开缺口应成功");
        assert!(inserted, "第一次触发应新建");
        assert_eq!(row.state, GapState::NeedsEvidence);
    });
}

fn gap_state(store: &mut SqliteStore, key: &GapKey) -> GapState {
    store
        .transaction()
        .expect("只读事务")
        .get_gap(key)
        .expect("查询应成功")
        .expect("缺口应存在")
        .state
}

fn generation_rows(store: &mut SqliteStore) -> i64 {
    store
        .transaction()
        .expect("只读事务")
        .conn
        .query_row("SELECT COUNT(*) FROM organization_generations", [], |row| {
            row.get(0)
        })
        .expect("应能计数")
}

fn tier_revision(store: &mut SqliteStore, uid: &str) -> Option<String> {
    store
        .transaction()
        .expect("只读事务")
        .conn
        .query_row(
            "SELECT revision_id FROM work_package_tiers WHERE issue_uid = ?1",
            params![uid],
            |row| row.get(0),
        )
        .expect("应能读包侧行")
}

fn transfer(package: &str, revision: &str) -> ReorgOutcome {
    ReorgOutcome::Changes(ReorgDelta {
        kind: DeltaKind::Transfer,
        assignee: Some("agent-b".to_string()),
        previous_assignee: Some("agent-old".to_string()),
        changes: vec![PlanChange::NewWorkPackageRevision {
            package_id: package.to_string(),
            revision: revision.to_string(),
        }],
        note: format!("{package} 移交 agent-old → agent-b"),
    })
}

fn request(key: &GapKey, expected: u64, packages: &[(&str, Option<&str>)]) -> RegroupRequest {
    RegroupRequest {
        company_id: COMPANY.to_string(),
        project_id: PROJECT.to_string(),
        actor: ACTOR.to_string(),
        gap: key.clone(),
        evidence_revision: 9,
        expected_generation: expected,
        packages: packages
            .iter()
            .map(|(uid, revision)| PackageAssignment {
                issue_uid: (*uid).to_string(),
                revision_id: revision.map(str::to_string),
                // 默认不做修订围栏：这些用例关心的是代次与差量，修订围栏另有专门用例。
                expected_revision: None,
            })
            .collect(),
        candidates: vec!["agent-a".to_string()],
        exclusions: vec!["agent-b:能力不覆盖".to_string()],
        created_at_ms: 2_000,
    }
}

fn commit(store: &mut SqliteStore, req: &RegroupRequest, outcome: &ReorgOutcome) -> CommitResult {
    with_uow(store, |uow| {
        uow.commit_regroup(req, outcome, |_| Ok(()))
            .expect("提交应成功")
    })
}

fn commit_err(store: &mut SqliteStore, req: &RegroupRequest, outcome: &ReorgOutcome) -> StoreError {
    let uow = UnitOfWork::begin(&mut store.conn).expect("开启事务");
    let err = uow
        .commit_regroup(req, outcome, |_| Ok(()))
        .expect_err("本次提交应当被拒");
    // 不 commit：Drop 触发 ROLLBACK，库里不该留下任何痕迹。
    err
}

#[test]
fn no_delta_keeps_generation_and_writes_nothing() {
    let mut store = store();
    insert_issue(&mut store, "issue-1", PROJECT);
    grant_dispatch(&mut store, ACTOR, PROJECT);
    let key = gap_key("issue-1");
    open_gap(&mut store, &key, 3);
    let req = request(&key, 1, &[("issue-1", Some("issue-1-r2"))]);

    let continuing = commit(
        &mut store,
        &req,
        &ReorgOutcome::Continue {
            note: "证据未变".to_string(),
        },
    );
    assert_eq!(
        continuing,
        CommitResult::Continuing {
            note: "证据未变".to_string()
        }
    );

    // 「继续」与「待决」都不写行，但必须是两种结论：合并会让「改不了」失去落点。
    let blocked = commit(
        &mut store,
        &req,
        &ReorgOutcome::Blocked {
            reason: "无合格接手者".to_string(),
        },
    );
    assert_eq!(
        blocked,
        CommitResult::Blocked {
            reason: "无合格接手者".to_string()
        }
    );

    assert_eq!(generation_rows(&mut store), 0, "无差量不得写组级行");
    assert_eq!(
        store
            .transaction()
            .unwrap()
            .package_generation("issue-1")
            .unwrap(),
        1,
        "无差量不得前进包侧代次"
    );
    assert_eq!(
        tier_revision(&mut store, "issue-1"),
        None,
        "无差量不得改写业务修订指针"
    );
    assert_eq!(
        gap_state(&mut store, &key),
        GapState::NeedsEvidence,
        "没有改组就不该关缺口"
    );
}

#[test]
fn empty_delta_content_is_not_a_delta() {
    let mut store = store();
    insert_issue(&mut store, "issue-1", PROJECT);
    grant_dispatch(&mut store, ACTOR, PROJECT);
    let key = gap_key("issue-1");
    open_gap(&mut store, &key, 3);
    let req = request(&key, 1, &[("issue-1", Some("issue-1-r2"))]);
    let empty = ReorgOutcome::Changes(ReorgDelta {
        kind: DeltaKind::Transfer,
        assignee: None,
        previous_assignee: None,
        changes: Vec::new(),
        note: "看起来要改".to_string(),
    });

    // 枚举是 `Changes` 但内容为空：代次不能白走一号。
    assert!(matches!(
        commit(&mut store, &req, &empty),
        CommitResult::Continuing { .. }
    ));
    assert_eq!(generation_rows(&mut store), 0);
}

#[test]
fn delta_advances_by_one_and_all_packages_share_the_same_number() {
    let mut store = store();
    insert_issue(&mut store, "issue-1", PROJECT);
    grant_dispatch(&mut store, ACTOR, PROJECT);
    insert_issue(&mut store, "issue-2", PROJECT);
    grant_dispatch(&mut store, ACTOR, PROJECT);
    let key = gap_key("issue-1");
    open_gap(&mut store, &key, 3);
    let req = request(
        &key,
        1,
        &[
            ("issue-1", Some("issue-1-r2")),
            ("issue-2", Some("issue-2-r2")),
        ],
    );
    let outcome = ReorgOutcome::Changes(ReorgDelta {
        kind: DeltaKind::Reinforcement,
        assignee: Some("agent-b".to_string()),
        previous_assignee: None,
        changes: vec![
            PlanChange::NewWorkPackageRevision {
                package_id: "issue-1".to_string(),
                revision: "issue-1-r2".to_string(),
            },
            PlanChange::NewWorkPackageRevision {
                package_id: "issue-2".to_string(),
                revision: "issue-2-r2".to_string(),
            },
        ],
        note: "拆包增援".to_string(),
    });

    let CommitResult::Advanced(record) = commit(&mut store, &req, &outcome) else {
        panic!("有差量应前进一步");
    };

    // 差量可读回：类别、摘要、备注、候选与排除理由。
    assert_eq!(record.generation, 2);
    assert_eq!(record.previous_generation, 1);
    assert_eq!(record.delta_kind, DeltaKind::Reinforcement);
    assert_eq!(record.delta_note, "拆包增援");
    assert_eq!(record.evidence_revision, 9);
    assert_eq!(record.candidates, vec!["agent-a".to_string()]);
    assert_eq!(record.exclusions, vec!["agent-b:能力不覆盖".to_string()]);
    assert_eq!(record.delta_digest.len(), 64);
    assert_eq!(record.authorization_recheck, "ok");
    assert_eq!(record.budget_recheck, "ok");

    // §16 要的是单值：同一次改组的多个包必须读到同一个号。
    let uow = store.transaction().expect("只读事务");
    for uid in ["issue-1", "issue-2"] {
        assert_eq!(
            uow.package_generation(uid).unwrap(),
            2,
            "{uid} 的代次应与其组一致"
        );
    }
    assert_eq!(uow.latest_generation(COMPANY, PROJECT).unwrap(), 2);
    assert_eq!(uow.list_generations(COMPANY, PROJECT).unwrap().len(), 1);
    drop(uow);

    assert_eq!(
        tier_revision(&mut store, "issue-1").as_deref(),
        Some("issue-1-r2")
    );
    assert_eq!(
        gap_state(&mut store, &key),
        GapState::Resolved,
        "改组完成即关掉触发它的缺口"
    );
    let resolved_by: Option<i64> = store
        .transaction()
        .unwrap()
        .conn
        .query_row(
            "SELECT resolved_by_revision FROM coordination_gaps
             WHERE company_id = ?1 AND subject_id = ?2",
            params![COMPANY, "issue-1"],
            |row| row.get(0),
        )
        .unwrap();
    assert_eq!(resolved_by, Some(9));
}

#[test]
fn stale_generation_is_rejected_without_writing_anything() {
    let mut store = store();
    insert_issue(&mut store, "issue-1", PROJECT);
    grant_dispatch(&mut store, ACTOR, PROJECT);
    let key = gap_key("issue-1");
    open_gap(&mut store, &key, 3);
    let first = request(&key, 1, &[("issue-1", Some("issue-1-r2"))]);
    assert!(matches!(
        commit(&mut store, &first, &transfer("issue-1", "issue-1-r2")),
        CommitResult::Advanced(_)
    ));

    // 另一个窗口的缺口，仍按「我看到的是第 1 代」提交：代次已经走了，必须拒。
    let mut late_key = gap_key("issue-1");
    late_key.window_key = "win-2".to_string();
    open_gap(&mut store, &late_key, 4);
    let late = request(&late_key, 1, &[("issue-1", Some("issue-1-r3"))]);

    let err = commit_err(&mut store, &late, &transfer("issue-1", "issue-1-r3"));
    assert!(
        matches!(
            err,
            StoreError::Generation(GenerationError::StaleGeneration {
                expected: 1,
                current: 2
            })
        ),
        "应返回 StaleGeneration，实际 {err:?}"
    );
    assert_eq!(generation_rows(&mut store), 1, "被拒的提交不得写代次行");
}

#[test]
fn replaying_the_same_gap_reuses_the_generation_instead_of_advancing() {
    let mut store = store();
    insert_issue(&mut store, "issue-1", PROJECT);
    grant_dispatch(&mut store, ACTOR, PROJECT);
    let key = gap_key("issue-1");
    open_gap(&mut store, &key, 3);
    let outcome = transfer("issue-1", "issue-1-r2");

    let first = request(&key, 1, &[("issue-1", Some("issue-1-r2"))]);
    let CommitResult::Advanced(record) = commit(&mut store, &first, &outcome) else {
        panic!("首次提交应前进");
    };
    assert_eq!(record.generation, 2);

    // 重放：缺口已关闭、代次已是 2。同一缺口 + 同一差量 → 复用，不再前进。
    let replay = request(&key, 2, &[("issue-1", Some("issue-1-r2"))]);
    let CommitResult::Replayed(again) = commit(&mut store, &replay, &outcome) else {
        panic!("重放应复用原代次");
    };
    assert_eq!(again.generation, 2);
    assert_eq!(generation_rows(&mut store), 1, "重放不得写第二行");
    assert_eq!(
        store
            .transaction()
            .unwrap()
            .latest_generation(COMPANY, PROJECT)
            .unwrap(),
        2
    );
}

#[test]
fn same_gap_with_a_different_delta_is_refused() {
    let mut store = store();
    insert_issue(&mut store, "issue-1", PROJECT);
    grant_dispatch(&mut store, ACTOR, PROJECT);
    let key = gap_key("issue-1");
    open_gap(&mut store, &key, 3);
    let first = request(&key, 1, &[("issue-1", Some("issue-1-r2"))]);
    assert!(matches!(
        commit(&mut store, &first, &transfer("issue-1", "issue-1-r2")),
        CommitResult::Advanced(_)
    ));

    // 同一缺口换了一份差量：这不是重放，而是覆盖「那一代是怎么来的」。
    let other = request(&key, 2, &[("issue-1", Some("issue-1-r9"))]);
    let err = commit_err(&mut store, &other, &transfer("issue-1", "issue-1-r9"));
    assert!(
        matches!(
            err,
            StoreError::Generation(GenerationError::GapAlreadyCommitted { generation: 2 })
        ),
        "应拒绝覆盖同一缺口的差量，实际 {err:?}"
    );
    assert_eq!(generation_rows(&mut store), 1);
    assert_eq!(
        tier_revision(&mut store, "issue-1").as_deref(),
        Some("issue-1-r2")
    );
}

#[test]
fn package_outside_the_project_is_refused() {
    let mut store = store();
    insert_issue(&mut store, "issue-1", PROJECT);
    grant_dispatch(&mut store, ACTOR, PROJECT);
    insert_issue(&mut store, "issue-9", "project-beta");
    let key = gap_key("issue-1");
    open_gap(&mut store, &key, 3);
    let req = request(
        &key,
        1,
        &[
            ("issue-1", Some("issue-1-r2")),
            ("issue-9", Some("issue-9-r2")),
        ],
    );

    let err = commit_err(&mut store, &req, &transfer("issue-1", "issue-1-r2"));
    assert!(
        matches!(
            err,
            StoreError::Generation(GenerationError::PackageNotInProject { .. })
        ),
        "跨项目盖号必须被拒，实际 {err:?}"
    );
    assert_eq!(generation_rows(&mut store), 0);
}

#[test]
fn recheck_failure_rolls_back_the_generation_row_and_the_package_rows() {
    let mut store = store();
    insert_issue(&mut store, "issue-1", PROJECT);
    grant_dispatch(&mut store, ACTOR, PROJECT);
    let key = gap_key("issue-1");
    open_gap(&mut store, &key, 3);
    let req = request(&key, 1, &[("issue-1", Some("issue-1-r2"))]);
    let outcome = transfer("issue-1", "issue-1-r2");

    let marker = StoreError::Generation(GenerationError::StaleGeneration {
        expected: 0,
        current: 0,
    });
    {
        let uow = UnitOfWork::begin(&mut store.conn).expect("开启事务");
        let err = uow
            .commit_regroup(&req, &outcome, |_| {
                Err(StoreError::Generation(GenerationError::StaleGeneration {
                    expected: 0,
                    current: 0,
                }))
            })
            .expect_err("复核失败必须整体失败");
        assert_eq!(
            err.to_string(),
            marker.to_string(),
            "应是复核抛出的那个错误"
        );
        // 不 commit：Drop 回滚。此时组级行、包侧行、缺口关闭都已在事务内写过，
        // 因此下面的断言检验的是「真的回滚了」，而不是「什么都没做」。
    }

    assert_eq!(generation_rows(&mut store), 0, "组级行必须回滚");
    assert_eq!(
        store
            .transaction()
            .unwrap()
            .package_generation("issue-1")
            .unwrap(),
        1,
        "包侧代次必须回滚"
    );
    assert_eq!(
        tier_revision(&mut store, "issue-1"),
        None,
        "修订指针必须回滚"
    );
    assert_eq!(
        gap_state(&mut store, &key),
        GapState::NeedsEvidence,
        "缺口关闭必须回滚"
    );
}

#[test]
fn old_revision_writes_are_rejected_after_a_regroup() {
    let mut store = store();
    insert_issue(&mut store, "issue-1", PROJECT);
    grant_dispatch(&mut store, ACTOR, PROJECT);
    let key = gap_key("issue-1");
    open_gap(&mut store, &key, 3);
    let req = request(&key, 1, &[("issue-1", Some("issue-1-r2"))]);
    assert!(matches!(
        commit(&mut store, &req, &transfer("issue-1", "issue-1-r2")),
        CommitResult::Advanced(_)
    ));

    let old = WorkPackageState {
        revision: DomainId::new("issue-1-r1"),
        required: true,
        accepted_revision: None,
        running: true,
        blockers: Vec::new(),
    };
    let err = with_uow(&mut store, |uow| {
        uow.upsert_work_package_state(COMPANY, "issue-1", &old)
    })
    .expect_err("旧修订的推进型写入必须被拒");
    assert!(
        matches!(
            err,
            StoreError::Generation(GenerationError::StaleRevision { .. })
        ),
        "应返回 StaleRevision，实际 {err:?}"
    );

    // 当前修订的写入照常。
    let current = WorkPackageState {
        revision: DomainId::new("issue-1-r2"),
        required: true,
        accepted_revision: None,
        running: true,
        blockers: Vec::new(),
    };
    with_uow(&mut store, |uow| {
        uow.upsert_work_package_state(COMPANY, "issue-1", &current)
    })
    .expect("当前修订应可写");

    // 从未改组过的包不设围栏：那时代次没变过，谈不上过期。
    insert_issue(&mut store, "issue-2", PROJECT);
    grant_dispatch(&mut store, ACTOR, PROJECT);
    let untouched = WorkPackageState {
        revision: DomainId::new("issue-2-r1"),
        required: true,
        accepted_revision: None,
        running: false,
        blockers: Vec::new(),
    };
    with_uow(&mut store, |uow| {
        uow.upsert_work_package_state(COMPANY, "issue-2", &untouched)
    })
    .expect("未改组过的包应可写");
}

/// 1.7 的必测项：旧库连开两次不报错、`work_package_tiers` 对每个已存在的工作包恰好一行
/// （回填幂等），另外三张新表为空。
///
/// 复现命令：`cargo test -p bod-app --lib store::tests::generations`
#[test]
fn old_database_backfills_one_tier_row_per_package_and_reopens_cleanly() {
    let path = temp_db();
    let mut first = SqliteStore::open(&path, &config()).expect("首次打开应成功");
    insert_issue(&mut first, "issue-1", PROJECT);
    insert_issue(&mut first, "issue-2", PROJECT);
    // 模拟「030 之前的库」：包侧行只会由触发器（新插入）与回填（迁移时已存在）产生，
    // 删掉后再重开，走的就是回填那条路。
    first
        .conn
        .execute("DELETE FROM work_package_tiers", [])
        .expect("清理以模拟旧库");
    drop(first);

    let second = SqliteStore::open(&path, &config()).expect("重开应成功：迁移必须可重放");
    let tiers: i64 = second
        .conn
        .query_row("SELECT COUNT(*) FROM work_package_tiers", [], |row| {
            row.get(0)
        })
        .expect("应能计数");
    assert_eq!(tiers, 2, "回填应为每个已存在的工作包各补一行");
    for table in [
        "organization_generations",
        "coordination_runs",
        "coordination_gaps",
    ] {
        let rows: i64 = second
            .conn
            .query_row(&format!("SELECT COUNT(*) FROM {table}"), [], |row| {
                row.get(0)
            })
            .expect("应能计数");
        assert_eq!(rows, 0, "{table} 在没有发生改组时应为空");
    }
    drop(second);

    let third = SqliteStore::open(&path, &config()).expect("第三次打开应成功");
    let tiers: i64 = third
        .conn
        .query_row("SELECT COUNT(*) FROM work_package_tiers", [], |row| {
            row.get(0)
        })
        .expect("应能计数");
    assert_eq!(tiers, 2, "回填必须幂等：重复重放不得多出行");
    drop(third);
    let _ = std::fs::remove_file(&path);
}

/// 库层具名约束要被真的用上，而不是只写在 DDL 里等人读：这里绕开 `commit_regroup` 手写行，
/// 证明「缺口不存在」由复合外键拒、「跳号」由具名 CHECK 拒。
#[test]
fn hand_written_generation_rows_are_stopped_by_the_database() {
    let mut store = store();
    insert_issue(&mut store, "issue-1", PROJECT);
    grant_dispatch(&mut store, ACTOR, PROJECT);
    let key = gap_key("issue-1");
    open_gap(&mut store, &key, 3);

    let uow = store.transaction().expect("事务");
    let insert = |subject: &str, generation: i64, previous: i64| {
        uow.conn.execute(
            "INSERT INTO organization_generations (
                company_id, project_id, generation, previous_generation, gap_subject_kind,
                gap_subject_id, gap_rule_revision, gap_trigger_source, gap_window_key,
                evidence_revision, delta_kind, delta_digest, delta_note, candidates, exclusions,
                authorization_recheck, budget_recheck, created_at_ms)
             VALUES (?1, ?2, ?3, ?4, 'work_package', ?5, ?6, ?7, ?8, 9, 'transfer', ?9,
                     '手写行', '[]', '[]', 'ok', 'ok', 1)",
            params![
                COMPANY,
                PROJECT,
                generation,
                previous,
                subject,
                key.rule_revision,
                key.trigger_source,
                key.window_key,
                "0".repeat(64),
            ],
        )
    };

    let bogus = insert("issue-none", 2, 1).expect_err("缺口不存在时库层必须拒");
    assert!(
        bogus.to_string().to_uppercase().contains("FOREIGN KEY"),
        "应由复合外键拒，实际 {bogus}"
    );

    let skipped = insert("issue-1", 3, 1).expect_err("代次不得跳号");
    assert!(
        skipped
            .to_string()
            .contains("organization_generations_step_is_one"),
        "应由具名 CHECK 拒并指认规则，实际 {skipped}"
    );
}

/// 组级行是证据：追加式，改一行就等于篡改「那一代是怎么来的」。
#[test]
fn generation_rows_are_append_only() {
    let mut store = store();
    insert_issue(&mut store, "issue-1", PROJECT);
    grant_dispatch(&mut store, ACTOR, PROJECT);
    let key = gap_key("issue-1");
    open_gap(&mut store, &key, 3);
    let req = request(&key, 1, &[("issue-1", Some("issue-1-r2"))]);
    let CommitResult::Advanced(record) =
        commit(&mut store, &req, &transfer("issue-1", "issue-1-r2"))
    else {
        panic!("应前进");
    };
    assert_eq!(record.generation, 2);

    let update = store.transaction().unwrap().conn.execute(
        "UPDATE organization_generations SET delta_note = '改一下'",
        [],
    );
    let err = update.expect_err("追加式表不得 UPDATE");
    assert!(
        err.to_string().contains("追加式"),
        "报错应指认规则，实际 {err}"
    );
}

// ---------------------------------------------------------------------------
// 4.2 提交以 CAS 定位：证据 / 业务修订 / 当前授权三道围栏
// ---------------------------------------------------------------------------

/// 按旧证据规划：缺口最后一次被看到是第 12 版，提交却带着第 9 版。
///
/// 这条不是「数字大小」的挑刺：两者之间发生了新观察，而差量是按第 9 版算的。
/// 允许写入就等于让一次已经过时的改组盖掉新证据带来的结论。
#[test]
fn planning_on_stale_evidence_is_refused() {
    let mut store = store();
    insert_issue(&mut store, "issue-1", PROJECT);
    grant_dispatch(&mut store, ACTOR, PROJECT);
    let key = gap_key("issue-1");
    // 缺口在第 12 版上被再次看到（`open_or_touch_gap` 只前进 last_seen）。
    open_gap(&mut store, &key, 12);
    let req = request(&key, 1, &[("issue-1", Some("issue-1-r2"))]);

    let err = commit_err(&mut store, &req, &transfer("issue-1", "issue-1-r2"));
    assert_eq!(err.as_code(), Some("GENERATION_STALE_EVIDENCE"), "{err}");
    assert!(
        err.to_string().contains("12"),
        "应指出要求的最小修订：{err}"
    );
    assert_eq!(generation_rows(&mut store), 0, "被拒不得留下组级行");
}

/// 规划之后指针被别人改走：按旧修订算的差量不能把别人的改动盖掉。
#[test]
fn revision_drift_after_planning_is_refused() {
    let mut store = store();
    insert_issue(&mut store, "issue-1", PROJECT);
    grant_dispatch(&mut store, ACTOR, PROJECT);
    let key = gap_key("issue-1");
    open_gap(&mut store, &key, 3);

    // 第一代：指针从空变成 issue-1-r2。
    let first = request(&key, 1, &[("issue-1", Some("issue-1-r2"))]);
    commit(&mut store, &first, &transfer("issue-1", "issue-1-r2"));
    assert_eq!(
        tier_revision(&mut store, "issue-1").as_deref(),
        Some("issue-1-r2")
    );

    // 第二个缺口、第二代：规划时看到的是 r2，但库里已经是 r3（另一次改组写进去的），
    // 于是本次提交要按 r2 的假设改走——拒绝。
    let mut second = request(&key, 2, &[("issue-1", Some("issue-1-r3"))]);
    second.gap.window_key = "win-2".to_string();
    second.packages[0].expected_revision = Some("issue-1-r1".to_string());
    open_gap(&mut store, &second.gap, 3);
    let err = commit_err(&mut store, &second, &transfer("issue-1", "issue-1-r3"));
    assert_eq!(err.as_code(), Some("GENERATION_REVISION_DRIFTED"), "{err}");
    assert!(
        err.to_string().contains("issue-1-r2") && err.to_string().contains("issue-1-r1"),
        "应同时指出当前值与规划值：{err}"
    );
    assert_eq!(generation_rows(&mut store), 1, "被拒不得多写一代");
}

/// 从来没有派工权的人不能改组。
#[test]
fn an_actor_without_dispatch_cannot_regroup() {
    let mut store = store();
    insert_issue(&mut store, "issue-1", PROJECT);
    // 故意不播种派工权。
    let key = gap_key("issue-1");
    open_gap(&mut store, &key, 3);
    let req = request(&key, 1, &[("issue-1", Some("issue-1-r2"))]);

    let err = commit_err(&mut store, &req, &transfer("issue-1", "issue-1-r2"));
    assert_eq!(
        err.as_code(),
        Some("GENERATION_ACTOR_NOT_AUTHORIZED"),
        "{err}"
    );
    assert!(
        err.to_string().contains("missing"),
        "应说清是「一条授权都没有」而不是「被撤权」：{err}"
    );
    assert_eq!(generation_rows(&mut store), 0);
}

/// 撤权即时生效：规划时有效、提交前被撤，提交必须被拒。
///
/// 这是 A02 的落点——计算停止不构成接受，反过来「撤权」也不能被一次已经在路上的
/// 改组绕过。`authorization_revocations` 的主键是修订号，水位 ≥ 授权修订即已撤。
#[test]
fn a_revocation_that_lands_before_the_commit_wins() {
    let mut store = store();
    insert_issue(&mut store, "issue-1", PROJECT);
    grant_dispatch(&mut store, ACTOR, PROJECT);
    let key = gap_key("issue-1");
    open_gap(&mut store, &key, 3);
    let req = request(&key, 1, &[("issue-1", Some("issue-1-r2"))]);

    with_uow(&mut store, |uow| {
        uow.conn
            .execute(
                "INSERT INTO authorization_revocations
                     (company_id, principal_id, revision, revoked_at_ms, reason)
                 VALUES (?1, ?2, 2, 2_000, '换岗')",
                params![COMPANY, ACTOR],
            )
            .expect("写入撤权");
    });

    let err = commit_err(&mut store, &req, &transfer("issue-1", "issue-1-r2"));
    assert_eq!(
        err.as_code(),
        Some("GENERATION_ACTOR_NOT_AUTHORIZED"),
        "{err}"
    );
    assert!(
        err.to_string().contains("revoked@2"),
        "应指出撤销到第几版：{err}"
    );
    assert_eq!(generation_rows(&mut store), 0);
}

// ---------------------------------------------------------------------------
// 4.3 / 4.4 过期建议不落权威状态；每次运行（含被拒）都在同事务里留记录
// ---------------------------------------------------------------------------

fn run_of(branch: Branch, planning_calls: u32) -> RunContext {
    RunContext {
        run_id: format!("run-{}-{planning_calls}", branch.as_str()),
        trigger_kind: TriggerKind::EvidenceChange,
        branch,
        planning_calls,
        claim_id: Some("issue:issue-1#1".to_string()),
        recorded_at_ms: 5_000,
    }
}

fn commit_with_run(
    store: &mut SqliteStore,
    req: &RegroupRequest,
    outcome: &ReorgOutcome,
    run: &RunContext,
) -> Result<RunOutcome, StoreError> {
    with_uow(store, |uow| {
        uow.commit_regroup_with_run(req, outcome, run, |_| Ok(()))
    })
}

fn run_rows(store: &mut SqliteStore) -> Vec<(String, String, String, u64, u64)> {
    let uow = store.transaction().expect("只读事务");
    uow.list_coordination_runs(COMPANY, PROJECT)
        .expect("列出运行记录")
        .into_iter()
        .map(|row| {
            (
                row.run_id,
                row.commit_outcome,
                row.commit_note,
                row.generation_before,
                row.generation_after,
            )
        })
        .collect()
}

fn outbox_rows(store: &mut SqliteStore) -> i64 {
    store
        .transaction()
        .expect("只读事务")
        .conn
        .query_row("SELECT COUNT(*) FROM outbox_deliveries", [], |row| {
            row.get(0)
        })
        .expect("应能计数")
}

/// 被拒时：权威状态一行不写、受控外部动作一个不发，但运行记录必须留下原因。
///
/// 「一行不写」与「留一条记录」是相反方向的要求，只有保存点能同时满足：
/// 回滚到保存点丢掉业务写入，事务本身继续活着写记录。
#[test]
fn a_rejected_commit_writes_no_authority_but_records_the_reason() {
    let mut store = store();
    insert_issue(&mut store, "issue-1", PROJECT);
    grant_dispatch(&mut store, ACTOR, PROJECT);
    let key = gap_key("issue-1");
    open_gap(&mut store, &key, 3);

    // 代次过期：调用方看到的还是第 1 代，实际已被别人推到第 2 代。
    with_uow(&mut store, |uow| {
        uow.conn
            .execute(
                "INSERT INTO organization_generations (
                    company_id, project_id, generation, previous_generation,
                    gap_subject_kind, gap_subject_id, gap_rule_revision, gap_trigger_source,
                    gap_window_key, evidence_revision, delta_kind, delta_digest, delta_note,
                    candidates, exclusions, authorization_recheck, budget_recheck, created_at_ms)
                 VALUES (?1, ?2, 2, 1, 'work_package', 'issue-1', 'rules-r3', 'evidence-change',
                    'win-1', 3, 'transfer', ?3, '别人提交的一代', '', '', 'ok', 'ok', 1)",
                params![COMPANY, PROJECT, "0".repeat(64)],
            )
            .expect("插入别人那一代");
    });
    let req = request(&key, 1, &[("issue-1", Some("issue-1-r2"))]);
    let run = run_of(Branch::RequestAdjustment, 1);

    let outcome = commit_with_run(&mut store, &req, &transfer("issue-1", "issue-1-r2"), &run)
        .expect("记录应当写成，被拒不算存储故障");
    let RunOutcome::Rejected { error, run } = outcome else {
        panic!("代次过期必须被拒");
    };
    assert_eq!(error.as_code(), Some("STALE_GENERATION"), "{error}");
    assert_eq!(run.draft.commit_outcome, CommitOutcome::Rejected);
    assert_eq!(
        run.draft.generation_before, run.draft.generation_after,
        "被拒不得前进代次——这是 `RunDraft` 自己就会拦的矛盾"
    );
    assert!(
        run.draft.commit_note.contains("第 1 代"),
        "记录里要写清原因，而不是一句「拒绝了」：{}",
        run.draft.commit_note
    );

    // 权威状态：没有新的一代，包侧指针没被改写，缺口还开着。
    assert_eq!(generation_rows(&mut store), 1, "只有别人那一代");
    assert_eq!(
        tier_revision(&mut store, "issue-1"),
        None,
        "包侧指针不得被写"
    );
    assert_eq!(gap_state(&mut store, &key), GapState::NeedsEvidence);
    // 受控外部动作：没有出站条目。
    assert_eq!(outbox_rows(&mut store), 0, "被拒不得产生任何外发");

    // 记录必须真的在库里，且只有一条。前后代次都是「别人那一代」——被拒既不前进，
    // 也不会退回，记录如实反映「提交时组织停在第 2 代」。
    let rows = run_rows(&mut store);
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0].1, "rejected");
    assert_eq!((rows[0].3, rows[0].4), (2, 2));
}

/// 提交成功时，运行记录与业务写入同生共死：一条 `committed`，代次前后对得上。
#[test]
fn a_settled_commit_records_the_run_in_the_same_transaction() {
    let mut store = store();
    insert_issue(&mut store, "issue-1", PROJECT);
    grant_dispatch(&mut store, ACTOR, PROJECT);
    let key = gap_key("issue-1");
    open_gap(&mut store, &key, 3);
    let req = request(&key, 1, &[("issue-1", Some("issue-1-r2"))]);
    let run = run_of(Branch::RequestAdjustment, 1);

    let outcome = commit_with_run(&mut store, &req, &transfer("issue-1", "issue-1-r2"), &run)
        .expect("提交应成功");
    let RunOutcome::Settled { result, run } = outcome else {
        panic!("应当提交成功");
    };
    assert!(matches!(result, CommitResult::Advanced(_)));
    assert_eq!(run.draft.commit_outcome, CommitOutcome::Committed);
    assert_eq!(
        (run.draft.generation_before, run.draft.generation_after),
        (1, 2)
    );
    // 触发修订与代次行里的证据修订是同一个值：由一处取值，不靠调用方对齐。
    assert_eq!(run.draft.trigger_revision, "9");

    let rows = run_rows(&mut store);
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0].1, "committed");
    assert_eq!((rows[0].3, rows[0].4), (1, 2));
}

/// 无差量：不写权威状态，但「跑过一次、结论是什么」仍要留下。
#[test]
fn a_continued_run_is_recorded_as_not_committed() {
    let mut store = store();
    insert_issue(&mut store, "issue-1", PROJECT);
    grant_dispatch(&mut store, ACTOR, PROJECT);
    let key = gap_key("issue-1");
    open_gap(&mut store, &key, 3);
    let req = request(&key, 1, &[("issue-1", Some("issue-1-r2"))]);
    let run = run_of(Branch::DirectHandle, 0);

    let outcome = commit_with_run(
        &mut store,
        &req,
        &ReorgOutcome::Continue {
            note: "现任适格，无需改组".to_string(),
        },
        &run,
    )
    .expect("记录应写成");
    let RunOutcome::Settled { result, run } = outcome else {
        panic!("无差量不是被拒");
    };
    assert!(matches!(result, CommitResult::Continuing { .. }));
    assert_eq!(run.draft.commit_outcome, CommitOutcome::NotCommitted);
    assert_eq!(run.draft.commit_note, "现任适格，无需改组");
    assert_eq!(generation_rows(&mut store), 0);
    assert_eq!(gap_state(&mut store, &key), GapState::NeedsEvidence);
    assert_eq!(run_rows(&mut store).len(), 1);
}

/// 记录写不成时，业务写入一起回滚。
///
/// 这条是「同事务」的证明：如果记录走的是另一个事务，组级行会留下来，
/// 于是库里出现「改了一代但没有这次运行的记录」——§16 的六项从此对不上。
#[test]
fn the_run_record_rolls_back_with_the_business_write() {
    let mut store = store();
    insert_issue(&mut store, "issue-1", PROJECT);
    grant_dispatch(&mut store, ACTOR, PROJECT);
    let key = gap_key("issue-1");
    open_gap(&mut store, &key, 3);
    let req = request(&key, 1, &[("issue-1", Some("issue-1-r2"))]);
    let run = run_of(Branch::RequestAdjustment, 1);

    // 先用掉这个 run_id：第二次登记会撞主键，`RunError::Duplicate`。
    with_uow(&mut store, |uow| {
        uow.insert_coordination_run(&crate::coordination_run::CoordinationRunRow {
            run_id: run.run_id.clone(),
            company_id: COMPANY.to_string(),
            project_id: PROJECT.to_string(),
            trigger_kind: "manual".to_string(),
            trigger_revision: "rev-0".to_string(),
            branch: "direct-handle".to_string(),
            planning_calls: 0,
            commit_outcome: "not-committed".to_string(),
            commit_note: String::new(),
            claim_id: None,
            generation_before: 1,
            generation_after: 1,
            created_at_ms: 1,
        })
        .expect("先占住这个 run_id");
    });

    let err = commit_with_run(&mut store, &req, &transfer("issue-1", "issue-1-r2"), &run)
        .expect_err("run_id 重复必须整体失败");
    assert_eq!(err.as_code(), Some("RUN_DUPLICATE"), "{err}");
    assert_eq!(generation_rows(&mut store), 0, "业务写入必须跟着回滚");
    assert_eq!(tier_revision(&mut store, "issue-1"), None);
    assert_eq!(gap_state(&mut store, &key), GapState::NeedsEvidence);
}

/// 故障不是拒绝：复核闭包返回装配/存储类错误时，不留 `rejected` 记录。
///
/// 混成一档的后果很具体——之后读证据的人会把「库坏了」读成「建议过期」，
/// 而没有任何一行能纠正这个误判。
#[test]
fn infrastructure_failures_are_not_recorded_as_rejections() {
    let mut store = store();
    insert_issue(&mut store, "issue-1", PROJECT);
    grant_dispatch(&mut store, ACTOR, PROJECT);
    let key = gap_key("issue-1");
    open_gap(&mut store, &key, 3);
    let req = request(&key, 1, &[("issue-1", Some("issue-1-r2"))]);
    let run = run_of(Branch::RequestAdjustment, 1);

    let err = with_uow(&mut store, |uow| {
        uow.commit_regroup_with_run(&req, &transfer("issue-1", "issue-1-r2"), &run, |_| {
            Err(StoreError::Pragma("busy_timeout 读不出来"))
        })
    })
    .expect_err("复核失败必须整体失败");
    assert_eq!(err.as_code(), None, "故障类没有业务码：{err}");
    assert_eq!(generation_rows(&mut store), 0);
    assert!(
        run_rows(&mut store).is_empty(),
        "故障不得被记成 rejected——那会让之后的读者把「库坏了」读成「建议过期」"
    );
}
