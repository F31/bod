//! 缺口（P9 1.5/1.6）：同键只前进、换窗口新建、关闭必须有依据、终态不回头。
//!
//! 这些用例都打真实 SQLite，而且**故意有一条绕过 store 直接打 SQL**：
//! 「已解决不得回到待办」这条规格要求如果只在 Rust 里成立，那么任何一次直接改库
//! （迁移脚本、运维脚本、将来的批处理）都能把它破掉。库层触发器的意义就在这里。

use super::*;

use crate::store::gaps::{GapError, GapKey, GapRow, GapState, NewGap, SubjectKind};

const COMPANY: &str = "company-default";
const SUBJECT: &str = "issue-p9-1";

fn key(window: &str) -> GapKey {
    GapKey {
        company_id: COMPANY.to_string(),
        subject_kind: SubjectKind::WorkPackage,
        subject_id: SUBJECT.to_string(),
        rule_revision: "rules-r3".to_string(),
        trigger_source: "evidence-change".to_string(),
        window_key: window.to_string(),
    }
}

fn new_gap(window: &str, state: GapState, first: i64, last: i64) -> NewGap {
    NewGap {
        key: key(window),
        state,
        first_seen_revision: first,
        last_seen_revision: last,
    }
}

fn gap_row(store: &mut SqliteStore, window: &str) -> GapRow {
    store
        .transaction()
        .expect("只读事务")
        .get_gap(&key(window))
        .expect("查询应成功")
        .expect("缺口应存在")
}

#[test]
fn same_key_twice_keeps_one_row_and_only_advances_last_seen() {
    let mut store = SqliteStore::in_memory(&config()).expect("内存库应可打开");

    with_uow(&mut store, |uow| {
        let (row, inserted) = uow
            .open_or_touch_gap(&new_gap("win-1", GapState::NeedsEvidence, 7, 7), 1_000)
            .expect("首次触发应可写入");
        assert!(inserted, "首次触发必须新建");
        assert_eq!(row.state, GapState::NeedsEvidence);
        assert_eq!(row.last_seen_revision, 7);
    });

    with_uow(&mut store, |uow| {
        let (row, inserted) = uow
            .open_or_touch_gap(&new_gap("win-1", GapState::NeedsEvidence, 7, 9), 2_000)
            .expect("同键重复触发应可写入");
        assert!(!inserted, "同键重复触发不得新建");
        assert_eq!(row.last_seen_revision, 9, "last_seen 应前进到 9");
        assert_eq!(row.first_seen_revision, 7, "first_seen 不得被改写");
        assert_eq!(row.updated_at_ms, 2_000);
    });

    // 迟到的旧触发（revision 更小）不得把水位拽回去。
    with_uow(&mut store, |uow| {
        let (row, inserted) = uow
            .open_or_touch_gap(&new_gap("win-1", GapState::NeedsEvidence, 7, 8), 3_000)
            .expect("旧触发也应能写（只是不该前进）");
        assert!(!inserted);
        assert_eq!(row.last_seen_revision, 9, "「只前进」意味着绝不回退");
    });

    assert_eq!(count_rows(&store, "coordination_gaps"), 1, "同键只有一行");
}

#[test]
fn new_window_creates_a_second_row_and_supersedes_the_old_one() {
    let mut store = SqliteStore::in_memory(&config()).expect("内存库应可打开");

    with_uow(&mut store, |uow| {
        uow.open_or_touch_gap(&new_gap("win-1", GapState::NeedsEvidence, 5, 5), 1_000)
            .expect("第一窗口应可写入");
    });
    with_uow(&mut store, |uow| {
        // 换窗口 = 这是「另一次观察」，规格要求新建一行并指向被取代的旧行。
        let (row, inserted) = uow
            .open_or_touch_gap(&new_gap("win-2", GapState::NeedsEvidence, 11, 11), 2_000)
            .expect("第二窗口应可写入");
        assert!(inserted, "换 window_key 必须新建");
        assert_eq!(row.key.window_key, "win-2");

        let old = uow
            .supersede_gap(&key("win-1"), "win-2", 2_000)
            .expect("旧行应可被取代");
        assert_eq!(old.state, GapState::Superseded);
        assert_eq!(old.superseded_by.as_deref(), Some("win-2"));
    });

    assert_eq!(count_rows(&store, "coordination_gaps"), 2, "两个窗口两行");

    let open = with_uow(&mut store, |uow| {
        uow.list_open_gaps(COMPANY, SubjectKind::WorkPackage, SUBJECT)
            .expect("待办列表应可读")
    });
    assert_eq!(open.len(), 1, "被取代的不算待办");
    assert_eq!(open[0].key.window_key, "win-2");
}

#[test]
fn resolved_gap_cannot_go_back_to_needs_evidence() {
    let mut store = SqliteStore::in_memory(&config()).expect("内存库应可打开");

    with_uow(&mut store, |uow| {
        uow.open_or_touch_gap(&new_gap("win-1", GapState::NeedsEvidence, 7, 7), 1_000)
            .expect("缺口应可写入");
        let resolved = uow
            .resolve_gap(&key("win-1"), Some(9), 1_100)
            .expect("带证据修订应可关闭");
        assert_eq!(resolved.state, GapState::Resolved);
        assert_eq!(resolved.resolved_by_revision, Some(9));
    });

    // 应用层：再关一次是非法转换（已解决不是待办）。
    with_uow(&mut store, |uow| {
        let err = uow
            .resolve_gap(&key("win-1"), Some(10), 1_200)
            .expect_err("已解决的缺口不得再关闭");
        assert!(matches!(
            err,
            StoreError::Gap(GapError::IllegalTransition {
                from: GapState::Resolved,
                to: GapState::Resolved
            })
        ));
    });

    // 同键再触发：复用但不重开。
    with_uow(&mut store, |uow| {
        let (row, inserted) = uow
            .open_or_touch_gap(&new_gap("win-1", GapState::NeedsEvidence, 7, 12), 1_300)
            .expect("重复触发应可写入");
        assert!(!inserted);
        assert_eq!(
            row.state,
            GapState::Resolved,
            "已解决的行不得因为「又触发了」被重开"
        );
        assert_eq!(row.last_seen_revision, 12, "但水位仍要前进");
    });

    // 库层：绕过 store 直接改回待补证，必须被 029 的触发器拒。
    let direct = store
        .conn
        .execute(
            "UPDATE coordination_gaps SET state = 'needs-evidence' WHERE window_key = 'win-1'",
            [],
        )
        .expect_err("库层必须拒绝已解决缺口回到待办");
    assert!(
        direct.to_string().contains("已关闭的缺口不得回到待办"),
        "报错应指认是哪条规则破了，实际: {direct}"
    );

    // 状态没被那次失败的写入动过。
    assert_eq!(gap_row(&mut store, "win-1").state, GapState::Resolved);
}

#[test]
fn resolve_without_evidence_revision_is_rejected_and_leaves_state_untouched() {
    let mut store = SqliteStore::in_memory(&config()).expect("内存库应可打开");

    with_uow(&mut store, |uow| {
        uow.open_or_touch_gap(&new_gap("win-1", GapState::NeedsAuthorization, 4, 4), 1_000)
            .expect("缺口应可写入");
    });

    with_uow(&mut store, |uow| {
        let err = uow
            .resolve_gap(&key("win-1"), None, 1_100)
            .expect_err("缺证据修订的关闭必须被拒");
        assert!(
            matches!(err, StoreError::Gap(GapError::MissingResolvedRevision)),
            "应是「缺依据」而不是别的错: {err}"
        );
    });

    let row = gap_row(&mut store, "win-1");
    assert_eq!(
        row.state,
        GapState::NeedsAuthorization,
        "被拒的关闭不得改变状态"
    );
    assert_eq!(row.resolved_by_revision, None, "也不得写进空依据");
    assert_eq!(row.updated_at_ms, 1_000, "被拒的写入不得留下时间戳");
}

#[test]
fn superseded_gap_cannot_be_resolved_and_self_supersede_is_refused() {
    let mut store = SqliteStore::in_memory(&config()).expect("内存库应可打开");

    with_uow(&mut store, |uow| {
        uow.open_or_touch_gap(&new_gap("win-1", GapState::NeedsEvidence, 7, 7), 1_000)
            .expect("缺口应可写入");

        // 指向自己是写错，不是「被取代」。
        let self_ref = uow
            .supersede_gap(&key("win-1"), "win-1", 1_100)
            .expect_err("自指取代必须被拒");
        assert!(matches!(self_ref, StoreError::Gap(GapError::SelfSupersede)));

        uow.supersede_gap(&key("win-1"), "win-2", 1_200)
            .expect("指向新窗口应可取代");
    });

    with_uow(&mut store, |uow| {
        let err = uow
            .resolve_gap(&key("win-1"), Some(9), 1_300)
            .expect_err("被取代的缺口不得再关闭");
        assert!(matches!(
            err,
            StoreError::Gap(GapError::IllegalTransition {
                from: GapState::Superseded,
                to: GapState::Resolved
            })
        ));
    });

    // 库层：superseded 是终态，直接改回 resolved 也不行。
    let direct = store
        .conn
        .execute(
            "UPDATE coordination_gaps SET state = 'resolved', resolved_by_revision = 9
             WHERE window_key = 'win-1'",
            [],
        )
        .expect_err("库层必须拒绝 superseded 改回其他状态");
    assert!(
        direct.to_string().contains("superseded 是终态"),
        "报错应指认终态规则，实际: {direct}"
    );

    let row = gap_row(&mut store, "win-1");
    assert_eq!(row.state, GapState::Superseded);
    assert_eq!(row.superseded_by.as_deref(), Some("win-2"));
}

#[test]
fn a_resolved_gap_cannot_be_superseded() {
    // 规格里两条场景在「旧行已解决」这一交叉情形上会给出相反结果：
    // 「换观察窗口」要旧行变被取代，「结论再次不足」要旧行保留已解决与关闭依据。
    // 裁决是后者优先——已解决的行不改写，换窗口另起一行。这条用例把裁决钉住。
    let mut store = SqliteStore::in_memory(&config()).expect("内存库应可打开");

    with_uow(&mut store, |uow| {
        uow.open_or_touch_gap(&new_gap("win-1", GapState::NeedsEvidence, 7, 7), 1_000)
            .expect("缺口应可写入");
        uow.resolve_gap(&key("win-1"), Some(9), 1_100)
            .expect("带证据修订应可关闭");
    });

    // 应用层：已解决不是「可以被取代的缺口」。
    with_uow(&mut store, |uow| {
        let err = uow
            .supersede_gap(&key("win-1"), "win-2", 1_200)
            .expect_err("已解决的缺口不得被取代");
        assert!(
            matches!(
                err,
                StoreError::Gap(GapError::IllegalTransition {
                    from: GapState::Resolved,
                    to: GapState::Superseded
                })
            ),
            "应是「resolved 不能转到 superseded」: {err}"
        );
    });

    // 库层：绕过 store 直接把已解决改成被取代，必须被 029 的触发器拒。
    let direct = store
        .conn
        .execute(
            "UPDATE coordination_gaps SET state = 'superseded', superseded_by = 'win-2'
             WHERE window_key = 'win-1'",
            [],
        )
        .expect_err("库层必须拒绝已解决缺口被取代");
    assert!(
        direct.to_string().contains("已解决的缺口不得被取代"),
        "报错应指认是哪条规则破了，实际: {direct}"
    );

    // 状态与关闭依据都没被那两次失败的写入动过。
    let row = gap_row(&mut store, "win-1");
    assert_eq!(row.state, GapState::Resolved);
    assert_eq!(row.resolved_by_revision, Some(9), "关闭依据不得被改写");
    assert_eq!(row.superseded_by, None, "也不得留下取代指针");
}

#[test]
fn creating_an_already_closed_gap_is_refused() {
    let mut store = SqliteStore::in_memory(&config()).expect("内存库应可打开");

    for state in [GapState::Resolved, GapState::Superseded] {
        with_uow(&mut store, |uow| {
            let err = uow
                .open_or_touch_gap(&new_gap("win-1", state, 7, 7), 1_000)
                .expect_err("新建即关闭必须被拒");
            assert!(
                matches!(err, StoreError::Gap(GapError::CreatedAsClosed { .. })),
                "{state:?} 应报 CreatedAsClosed，实际: {err}"
            );
        });
    }
    assert_eq!(
        count_rows(&store, "coordination_gaps"),
        0,
        "被拒的创建不得留行"
    );

    // 库层也要拦：绕过 store 直接插一条 resolved 而没有依据。
    let direct = store
        .conn
        .execute(
            "INSERT INTO coordination_gaps (company_id, subject_kind, subject_id, rule_revision,
                trigger_source, window_key, state, first_seen_revision, last_seen_revision,
                created_at_ms, updated_at_ms)
             VALUES ('company-default', 'work_package', 'issue-p9-1', 'rules-r3',
                'evidence-change', 'win-x', 'resolved', 1, 1, 1, 1)",
            [],
        )
        .expect_err("库层必须拒绝没有依据的已解决状态");
    assert!(
        direct.to_string().contains("resolved_needs_revision"),
        "报错应指认具名 CHECK，实际: {direct}"
    );
}
