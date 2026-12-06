//! 上下文引用的库层用例（P2 任务 3.1 前置）。
//!
//! 这组用例要证明四件事，缺一条这个前置就是「加了一张没人能验证的表」：
//!
//! 1. **迁移回放**：从空库跑完迁移后表可写、可读，且改写与删除被库拒绝；
//! 2. **读回**：五个字段逐字往返，空串折成 `None`（不是空字符串）；
//! 3. **三态分开**：没登记（`absent`）/ 登记了（`present`）/ 版本读不懂（`unsupported`）
//!    必须各有自己的读数——把「读不懂」显示成「没登记」比报错更危险；
//! 4. **追加语义**：同一条对象换了引用就在后面追加，读面取最新，旧记录仍可查。

use super::*;
use crate::context_refs::{ContextRefColumns, ContextRefState, SUBJECT_DECISION};

fn columns<'a>(
    decision_ref: &'a str,
    mandate_ref: &'a str,
    session_ref: &'a str,
    source_event_id: &'a str,
    milestone: &'a str,
) -> ContextRefColumns<'a> {
    ContextRefColumns {
        decision_ref,
        mandate_ref,
        session_ref,
        source_event_id,
        milestone,
    }
}

fn refs<'a>(
    ref_id: &'a str,
    subject_kind: &'a str,
    subject_id: &'a str,
    schema_version: i64,
    cols: ContextRefColumns<'a>,
    written_at_ms: i64,
) -> crate::store::context_refs::NewContextRefs<'a> {
    crate::store::context_refs::NewContextRefs {
        ref_id,
        company_id: "company-default",
        project_id: "project-1",
        subject_kind,
        subject_id,
        schema_version,
        columns: cols,
        written_at_ms,
    }
}

#[test]
fn migration_accepts_context_refs_and_rejects_rewrite() {
    let store = SqliteStore::in_memory(&config()).expect("内存库应可打开");
    store
        .record_context_refs(&refs(
            "ctx-1",
            SUBJECT_DECISION,
            "coverage:dt-1:t-1",
            1,
            columns("dec-1", "", "", "", ""),
            100,
        ))
        .expect("登记应可写入");
    assert_eq!(count_rows(&store, "delivery_context_refs"), 1);

    // 引用是当时写下的指向：改写它等于让「这条决定当时引自哪里」变成可编辑的。
    let update = store
        .conn
        .execute(
            "UPDATE delivery_context_refs SET decision_ref = 'dec-other' WHERE ref_id = 'ctx-1'",
            [],
        )
        .expect_err("改写必须被 trigger 拒绝");
    assert!(
        update.to_string().contains("append-only"),
        "拒绝原因要说明是追加式，而不是笼统的约束失败：{update}"
    );
    let delete = store
        .conn
        .execute(
            "DELETE FROM delivery_context_refs WHERE ref_id = 'ctx-1'",
            [],
        )
        .expect_err("删除必须被 trigger 拒绝");
    assert!(delete.to_string().contains("append-only"), "{delete}");
    // 两次被拒之后那一行仍在，且内容未被改动。
    let still: String = store
        .conn
        .query_row(
            "SELECT decision_ref FROM delivery_context_refs WHERE ref_id = 'ctx-1'",
            [],
            |row| row.get(0),
        )
        .expect("记录应仍在");
    assert_eq!(still, "dec-1");
}

#[test]
fn round_trip_keeps_five_columns_and_folds_blank_to_none() {
    let store = SqliteStore::in_memory(&config()).expect("内存库应可打开");
    store
        .record_context_refs(&refs(
            "ctx-1",
            SUBJECT_DECISION,
            "coverage:dt-1:t-1",
            1,
            columns("dec-1", "  ", "sess-9", "evt-7", "ms-3"),
            100,
        ))
        .expect("登记应可写入");
    let view = store
        .load_context_refs("company-default", SUBJECT_DECISION, "coverage:dt-1:t-1")
        .expect("应能读回");
    assert_eq!(view.state, ContextRefState::Present);
    assert_eq!(view.schema_version, Some(1));
    assert_eq!(view.decision_ref.as_deref(), Some("dec-1"));
    // 空白不是「有值」：否则界面会把「填了空格」显示成一个真实引用。
    assert!(view.mandate_ref.is_none());
    assert_eq!(view.session_ref.as_deref(), Some("sess-9"));
    assert_eq!(view.source_event_id.as_deref(), Some("evt-7"));
    assert_eq!(view.milestone.as_deref(), Some("ms-3"));
}

#[test]
fn nothing_registered_reads_as_absent_not_empty_present() {
    let store = SqliteStore::in_memory(&config()).expect("内存库应可打开");
    let view = store
        .load_context_refs("company-default", SUBJECT_DECISION, "never-registered")
        .expect("没登记不是错误");
    assert_eq!(view.state, ContextRefState::Absent);
    // 旧记录缺字段：schema_version 也不该凭空给一个值。
    assert!(view.schema_version.is_none());
    assert!(view.decision_ref.is_none());
}

#[test]
fn newer_schema_version_reads_as_unsupported_not_present() {
    let store = SqliteStore::in_memory(&config()).expect("内存库应可打开");
    store
        .record_context_refs(&refs(
            "ctx-future",
            SUBJECT_DECISION,
            "coverage:dt-1:t-1",
            crate::context_refs::SUPPORTED_SCHEMA_VERSION + 1,
            columns("dec-1", "", "", "", ""),
            100,
        ))
        .expect("更高版本仍可写入：写入方可能比读方新");
    let view = store
        .load_context_refs("company-default", SUBJECT_DECISION, "coverage:dt-1:t-1")
        .expect("应能读回");
    assert_eq!(view.state, ContextRefState::Unsupported);
    assert_eq!(
        view.schema_version,
        Some(crate::context_refs::SUPPORTED_SCHEMA_VERSION + 1)
    );
    // 读不懂就不给字段值：给一半比不给更容易被误读成完整记录。
    assert!(view.decision_ref.is_none());
    assert!(
        view.requires_degrade(),
        "读不懂的扩展必须要求读面降级，不能照常处理"
    );
}

#[test]
fn latest_registration_wins_and_history_stays_in_table() {
    let store = SqliteStore::in_memory(&config()).expect("内存库应可打开");
    for (ref_id, decision_ref, at) in [("ctx-old", "dec-old", 100), ("ctx-new", "dec-new", 200)] {
        store
            .record_context_refs(&refs(
                ref_id,
                SUBJECT_DECISION,
                "coverage:dt-1:t-1",
                1,
                columns(decision_ref, "", "", "", ""),
                at,
            ))
            .expect("登记应可写入");
    }
    let view = store
        .load_context_refs("company-default", SUBJECT_DECISION, "coverage:dt-1:t-1")
        .expect("应能读回");
    assert_eq!(
        view.decision_ref.as_deref(),
        Some("dec-new"),
        "读面只回答「现在指向哪儿」"
    );
    // 但旧记录留在库里：追溯链靠它。
    assert_eq!(count_rows(&store, "delivery_context_refs"), 2);
}

#[test]
fn duplicate_ref_id_is_a_stable_code_not_a_sql_failure() {
    let store = SqliteStore::in_memory(&config()).expect("内存库应可打开");
    let row = refs(
        "ctx-1",
        SUBJECT_DECISION,
        "coverage:dt-1:t-1",
        1,
        columns("dec-1", "", "", "", ""),
        100,
    );
    store.record_context_refs(&row).expect("第一次应成功");
    let err = store
        .record_context_refs(&row)
        .expect_err("同一标识重复登记必须被拒");
    assert_eq!(
        err.as_code(),
        Some("context-ref-duplicate-id"),
        "重复登记是调用方的重放/双写，要有自己的稳定码而不是 Sql：{err}"
    );
    assert_eq!(
        count_rows(&store, "delivery_context_refs"),
        1,
        "拒绝不得留痕"
    );
}

#[test]
fn unknown_subject_kind_is_rejected_on_both_paths() {
    let store = SqliteStore::in_memory(&config()).expect("内存库应可打开");
    let write = store
        .record_context_refs(&refs(
            "ctx-x",
            "some-future-subject",
            "id-1",
            1,
            columns("dec-1", "", "", "", ""),
            100,
        ))
        .expect_err("不认识的主体类型必须拒写");
    assert_eq!(write.as_code(), Some("context-ref-unknown-subject-kind"));
    let read = store
        .load_context_refs("company-default", "some-future-subject", "id-1")
        .expect_err("不认识的主体类型必须拒读");
    assert_eq!(
        read.as_code(),
        Some("context-ref-unknown-subject-kind"),
        "读路径也不能把不认识的主体静默当成「没有引用」"
    );
}

#[test]
fn blank_registration_is_rejected() {
    let store = SqliteStore::in_memory(&config()).expect("内存库应可打开");
    let err = store
        .record_context_refs(&refs(
            "ctx-blank",
            SUBJECT_DECISION,
            "coverage:dt-1:t-1",
            1,
            columns("", " ", "", "", ""),
            100,
        ))
        .expect_err("五项全空的登记没有信息量，必须拒");
    assert_eq!(err.as_code(), Some("context-ref-nothing-to-record"));
    assert_eq!(count_rows(&store, "delivery_context_refs"), 0);
}
