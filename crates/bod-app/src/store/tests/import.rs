//! 导入的幂等语义（P8 3.3）：同键重放、异载荷冲突、失败不污染键、审计同事务。

use super::*;
use crate::delivery_api::TargetRef;
use crate::delivery_link::LinkError;

/// §11 的并发导入用例：两人各用一个键导入同一个 PR，
/// 只产生**一个跟踪项与一条来源关系**；后到者拿到已有关系。
///
/// 两个键各自留一条回执——它们确实是两条命令，去重发生在来源身份上，不在键上。
#[test]
fn two_keys_importing_one_source_yield_one_tracking_item() {
    let mut store = SqliteStore::in_memory(&config()).expect("内存库应可打开");
    let first = with_uow(&mut store, |uow| {
        uow.import_delivery_source(&import_command("k-alice", "dt-1", "src-1"), 1_000)
    })
    .expect("首次导入应成功");
    assert!(first.created_tracking && first.created_source && !first.replayed);

    let second = with_uow(&mut store, |uow| {
        uow.import_delivery_source(&import_command("k-bob", "dt-2", "src-2"), 1_100)
    })
    .expect("重复导入应成功而不是报错");

    assert_eq!(
        second.tracking_id.as_deref(),
        Some("dt-1"),
        "后到者必须拿到已有跟踪项，不能建第二个"
    );
    assert_eq!(
        second.source_id.as_deref(),
        Some("src-1"),
        "五元组命中同一来源身份"
    );
    assert!(!second.created_tracking && !second.created_source);
    assert!(!second.replayed, "换键不是重放：这是另一条命令");

    assert_eq!(count_rows(&store, "delivery_tracking"), 1);
    assert_eq!(count_rows(&store, "delivery_tracking_sources"), 1);
    assert_eq!(count_rows(&store, "delivery_sources"), 1);
    assert_eq!(count_rows(&store, "delivery_command_receipts"), 2);
}

/// 同键同载荷：重放首次结果，**不写第二遍**。
#[test]
fn same_key_and_payload_replays_without_writing() {
    let mut store = SqliteStore::in_memory(&config()).expect("内存库应可打开");
    let command = import_command("k-1", "dt-1", "src-1");
    let first = with_uow(&mut store, |uow| {
        uow.import_delivery_source(&command, 1_000)
    })
    .expect("首次导入应成功");
    let snapshot: Vec<i64> = [
        "delivery_tracking",
        "delivery_sources",
        "delivery_tracking_sources",
        "delivery_command_receipts",
    ]
    .iter()
    .map(|table| count_rows(&store, table))
    .collect();

    let again = with_uow(&mut store, |uow| {
        uow.import_delivery_source(&command, 1_500)
    })
    .expect("重放应成功");
    assert!(again.replayed, "同键同载荷必须是重放");
    assert_eq!(again.tracking_id, first.tracking_id);
    // created_* 描述首次执行的事实，不因重放而改写。
    assert!(again.created_tracking && again.created_source);

    let after: Vec<i64> = [
        "delivery_tracking",
        "delivery_sources",
        "delivery_tracking_sources",
        "delivery_command_receipts",
    ]
    .iter()
    .map(|table| count_rows(&store, table))
    .collect();
    assert_eq!(snapshot, after, "重放不得写入任何一行");
}

/// 同键异载荷：冲突，且**什么都不写**（不是「覆盖上一次」）。
#[test]
fn same_key_with_other_payload_conflicts_and_writes_nothing() {
    let mut store = SqliteStore::in_memory(&config()).expect("内存库应可打开");
    let first = import_command("k-1", "dt-1", "src-1");
    with_uow(&mut store, |uow| uow.import_delivery_source(&first, 1_000)).expect("首次导入应成功");

    let mut retitled = first.clone();
    retitled.title = "改过的标题".to_string();
    let err = with_uow(&mut store, |uow| {
        uow.import_delivery_source(&retitled, 1_100)
    })
    .expect_err("同键异载荷必须冲突");
    assert!(
        matches!(
            err,
            StoreError::Idempotency(IdempotencyError::KeyReusedWithOtherPayload { .. })
        ),
        "{err:?}"
    );
    assert_eq!(count_rows(&store, "delivery_tracking"), 1);
    assert_eq!(count_rows(&store, "delivery_command_receipts"), 1);
}

/// 失败的导入不污染键：修正载荷后用**同一个键**重试应当是首次执行。
///
/// 这是「回执与业务写入同事务」的直接后果。若先写回执再干活，
/// 这里的重试会撞上自己伪造的冲突，然后人就再也不敢用那个键了。
#[test]
fn failed_import_does_not_poison_the_key() {
    let mut store = SqliteStore::in_memory(&config()).expect("内存库应可打开");
    let mut broken = import_command("k-1", "dt-1", "src-1");
    broken.object_type = None; // 有稳定 ID 却没类型：调用方漏字段
    let err = with_uow(&mut store, |uow| uow.import_delivery_source(&broken, 1_000))
        .expect_err("缺对象类型必须报错");
    assert!(
        matches!(err, StoreError::Source(SourceError::MissingObjectType)),
        "{err:?}"
    );
    assert_eq!(
        count_rows(&store, "delivery_command_receipts"),
        0,
        "失败的导入不得留下回执"
    );
    assert_eq!(count_rows(&store, "delivery_sources"), 0);

    let fixed = import_command("k-1", "dt-1", "src-1");
    let outcome = with_uow(&mut store, |uow| uow.import_delivery_source(&fixed, 1_100))
        .expect("修正后同键重试应成功");
    assert!(!outcome.replayed, "此前没有成功执行过，这不是重放");
    assert!(outcome.created_tracking && outcome.created_source);
}

/// 只有定位：进候选，**不建跟踪项**。候选没有稳定身份，撑不起覆盖结论。
#[test]
fn locator_only_import_creates_a_candidate_not_a_tracking_item() {
    let mut store = SqliteStore::in_memory(&config()).expect("内存库应可打开");
    let mut command = import_command("k-1", "dt-1", "src-1");
    command.provider_object_id = None;
    command.locator = "https://github.com/acme/web/pull/318".to_string();

    let outcome = with_uow(&mut store, |uow| {
        uow.import_delivery_source(&command, 1_000)
    })
    .expect("只有定位应进候选而不是报错");
    assert_eq!(outcome.candidate_id.as_deref(), Some("src-1-cand"));
    assert!(outcome.created_candidate);
    assert!(!outcome.created_tracking);
    assert!(outcome.tracking_id.is_none());
    assert_eq!(count_rows(&store, "delivery_tracking"), 0);
    assert_eq!(count_rows(&store, "delivery_source_candidates"), 1);

    let receipt = store
        .find_command_receipt("company-default", "k-1")
        .expect("应能读回执")
        .expect("回执应存在");
    assert_eq!(receipt.result_kind, ResultKind::Candidate);
    assert_eq!(receipt.result_id, "src-1-cand");
}

/// 导入到已存在的跟踪项：不建新项，只挂关系。
#[test]
fn import_can_attach_to_an_existing_tracking_item() {
    let mut store = SqliteStore::in_memory(&config()).expect("内存库应可打开");
    with_uow(&mut store, |uow| {
        uow.insert_delivery_tracking(&delivery_tracking("company-default", "dt-1"))
    })
    .expect("跟踪项应可写入");

    let outcome = with_uow(&mut store, |uow| {
        uow.import_delivery_source(&import_command("k-1", "dt-1", "src-1"), 1_000)
    })
    .expect("导入到已有跟踪项应成功");
    assert_eq!(outcome.tracking_id.as_deref(), Some("dt-1"));
    assert!(!outcome.created_tracking, "跟踪项本来就在，不算本次新建");
    assert!(outcome.created_source);
    assert_eq!(count_rows(&store, "delivery_tracking"), 1);
    assert_eq!(count_rows(&store, "delivery_tracking_sources"), 1);
}

/// 一个来源身份只承载一条跟踪关系：换一条跟踪项挂要明确拒绝，重复挂同一条则幂等。
#[test]
fn a_source_cannot_be_linked_to_a_second_tracking_item() {
    let mut store = SqliteStore::in_memory(&config()).expect("内存库应可打开");
    with_uow(&mut store, |uow| {
        uow.insert_delivery_tracking(&delivery_tracking("company-default", "dt-1"))?;
        uow.insert_delivery_tracking(&delivery_tracking("company-default", "dt-2"))?;
        uow.import_delivery_source(&import_command("k-1", "dt-1", "src-1"), 1_000)
            .map(|_| ())
    })
    .expect("首次导入应成功");

    let err = with_uow(&mut store, |uow| {
        uow.link_delivery_tracking_source("company-default", "src-1", "dt-2", "bob", 1_100)
    })
    .expect_err("改挂必须被拒绝");
    assert!(
        matches!(
            err,
            StoreError::Source(SourceError::SourceAlreadyLinked { .. })
        ),
        "{err:?}"
    );

    // 重复挂同一条：幂等，不新增行也不报错。
    let again = with_uow(&mut store, |uow| {
        uow.link_delivery_tracking_source("company-default", "src-1", "dt-1", "bob", 1_200)
    })
    .expect("重复挂同一条应幂等");
    assert!(!again.created);
    assert_eq!(count_rows(&store, "delivery_tracking_sources"), 1);
}

/// 跨项目的来源不得挂到本项目的交付上（复合外键读不出「项目不同」）。
#[test]
fn cross_project_link_is_refused() {
    let mut store = SqliteStore::in_memory(&config()).expect("内存库应可打开");
    let mut other_project = delivery_tracking("company-default", "dt-2");
    other_project.project_id = "project-2".to_string();
    with_uow(&mut store, |uow| {
        uow.insert_delivery_tracking(&other_project)?;
        uow.import_delivery_source(&import_command("k-1", "dt-1", "src-1"), 1_000)
            .map(|_| ())
    })
    .expect("首次导入应成功");

    let err = with_uow(&mut store, |uow| {
        uow.link_delivery_tracking_source("company-default", "src-1", "dt-2", "bob", 1_100)
    })
    .expect_err("跨项目挂载必须被拒绝");
    assert!(
        matches!(
            err,
            StoreError::Source(SourceError::SourceProjectMismatch { .. })
        ),
        "{err:?}"
    );
}

/// 回执不可改写：重放必须返回**当时**的结果，改写等于伪造历史。
#[test]
fn command_receipts_are_append_only() {
    let mut store = SqliteStore::in_memory(&config()).expect("内存库应可打开");
    with_uow(&mut store, |uow| {
        uow.import_delivery_source(&import_command("k-1", "dt-1", "src-1"), 1_000)
            .map(|_| ())
    })
    .expect("首次导入应成功");

    let update = store.execute_batch_for_test(
        "UPDATE delivery_command_receipts SET result_id = 'dt-9' WHERE idempotency_key = 'k-1'",
    );
    assert!(update.is_err(), "改写回执必须被拒绝");
    let delete = store.execute_batch_for_test(
        "DELETE FROM delivery_command_receipts WHERE idempotency_key = 'k-1'",
    );
    assert!(delete.is_err(), "删除回执必须被拒绝");
}

// ---------------------------------------------------------------------------

/// 导入的审计与业务写入同事务：读得到的审计必然对应一次真的发生过的写入。
#[test]
fn import_writes_audit_in_the_same_transaction() {
    let mut store = SqliteStore::in_memory(&config()).expect("内存库应可打开");
    let outcome = with_uow(&mut store, |uow| {
        uow.import_delivery_source(&import_command("k-audit", "dt-9", "src-9"), 1_000)
    })
    .expect("导入应成功");
    assert_eq!(outcome.tracking_id.as_deref(), Some("dt-9"));

    let rows = store
        .list_audit_events("company-default", "req-import")
        .expect("应可读回");
    assert_eq!(rows.len(), 1, "一次导入只留一条审计");
    let event = &rows[0].event;
    assert_eq!(event.action, AuditAction::ImportSource);
    assert_eq!(event.decision, AuditDecision::Allowed);
    assert_eq!(event.basis, "import-source:source_identity");
    assert_eq!(event.actor.as_str(), "alice");
    assert_eq!(
        event.scope.project_id.as_ref().map(DomainId::as_str),
        Some("project-1"),
        "审计范围要能定位到项目"
    );
    assert_eq!(
        event.decided_at, "2026-11-22T00:00:00Z",
        "业务时间取命令给的时刻，不从现在时刻反推"
    );
    assert_eq!(
        rows[0].recorded_at_ms, 1_000,
        "落库时间才是 now_ms——两者分开才有可恢复原值"
    );
}

/// 候选导入的审计依据是「凭什么」（只有定位），不是「产生了什么」。
#[test]
fn candidate_import_audits_the_candidate_basis() {
    let mut store = SqliteStore::in_memory(&config()).expect("内存库应可打开");
    let mut command = import_command("k-cand", "dt-c", "src-c");
    command.object_type = None;
    command.provider_object_id = None;
    command.locator = "https://acme.example/web/pull/318".to_string();
    with_uow(&mut store, |uow| {
        uow.import_delivery_source(&command, 1_000)
    })
    .expect("只有定位应进候选");

    let rows = store
        .list_audit_events("company-default", "req-import")
        .expect("应可读回");
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0].event.action, AuditAction::ImportSource);
    assert_eq!(rows[0].event.basis, "import-source:source_candidate");
}

/// 审计写不进去，整条导入回滚：不允许出现「业务成了、审计没有」的写入。
///
/// 构造方式是让业务字段全部合法、只有审计过不了闸门（`imported_by` 含凭据形态）。
/// 若审计被放在事务外，这个用例会看到一条落库的跟踪项——那正是要害。
#[test]
fn import_rolls_back_when_the_audit_row_is_refused() {
    let mut store = SqliteStore::in_memory(&config()).expect("内存库应可打开");
    let mut command = import_command("k-secret", "dt-x", "src-x");
    command.imported_by = "Authorization: Bearer abc123".to_string();

    let err = with_uow(&mut store, |uow| {
        uow.import_delivery_source(&command, 1_000)
    })
    .expect_err("审计拒收时导入必须失败");
    assert!(
        matches!(
            err,
            StoreError::Audit(crate::audit_log::AuditRejection::SecretInText("actor"))
        ),
        "{err:?}"
    );

    assert_eq!(
        count_rows(&store, "delivery_tracking"),
        0,
        "跟踪项必须一并回滚"
    );
    assert_eq!(
        count_rows(&store, "delivery_sources"),
        0,
        "来源身份必须一并回滚"
    );
    assert_eq!(
        count_rows(&store, "delivery_command_receipts"),
        0,
        "回执不得留下——否则重放会返回一个从未发生的成功"
    );
    assert_eq!(
        count_rows(&store, "audit_events"),
        0,
        "审计本身也不得留半条"
    );
}

// ---------------------------------------------------------------------------
// 导入建目标（契约里 `targets` 是必填，就不该只是「收下」）
// ---------------------------------------------------------------------------

fn target(customer: &str, environment: &str, unit: Option<&str>) -> TargetRef {
    TargetRef {
        customer_id: customer.to_string(),
        environment: environment.to_string(),
        deployment_unit: unit.map(str::to_string),
    }
}

/// 一次导入声明两个目标 → 恰好两行，不是「第一项生效」也不是「合成一行」。
#[test]
fn import_creates_one_target_row_per_declared_target() {
    let mut store = SqliteStore::in_memory(&config()).expect("内存库应可打开");
    let mut command = import_command("k-1", "dt-1", "src-1");
    command.targets = vec![
        target("acme", "prod", None),
        target("beta", "prod", Some("api")),
    ];

    let outcome = with_uow(&mut store, |uow| {
        uow.import_delivery_source(&command, 1_000)
    })
    .expect("导入应成功");

    assert!(outcome.created_tracking && outcome.created_source);
    assert_eq!(
        outcome.created_targets.len(),
        2,
        "回执要回答这次建了哪些目标：{outcome:?}"
    );
    let rows = target_rows(&store, "dt-1");
    assert_eq!(
        rows.iter()
            .map(|(customer, environment, unit, _)| (
                customer.as_str(),
                environment.as_str(),
                unit.as_str()
            ))
            .collect::<Vec<_>>(),
        vec![("acme", "prod", ""), ("beta", "prod", "api")],
        "两行、身份三段各按请求原样落库"
    );
}

/// 导入的验收条件落到**它建出的**目标上：否则判定停在「验收条件未提供」，
/// 目标存在却永远判不出结论——那只是把 422 换成了另一种走不通。
#[test]
fn import_acceptance_lands_on_the_targets_it_creates() {
    let mut store = SqliteStore::in_memory(&config()).expect("内存库应可打开");
    let mut command = import_command("k-1", "dt-1", "src-1");
    command.requirement = "登录 500 消失，且回归用例全绿".to_string();
    command.targets = vec![target("acme", "prod", None)];

    with_uow(&mut store, |uow| {
        uow.import_delivery_source(&command, 1_000)
    })
    .expect("导入应成功");

    let rows = target_rows(&store, "dt-1");
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0].3, "登录 500 消失，且回归用例全绿");
}

/// 同键重放不重建目标：目标行数、`created_targets` 都保持首次执行的事实。
#[test]
fn replaying_the_import_key_does_not_rebuild_targets() {
    let mut store = SqliteStore::in_memory(&config()).expect("内存库应可打开");
    let mut command = import_command("k-1", "dt-1", "src-1");
    command.targets = vec![target("acme", "prod", None), target("beta", "prod", None)];
    let first = with_uow(&mut store, |uow| {
        uow.import_delivery_source(&command, 1_000)
    })
    .expect("首次导入应成功");
    assert_eq!(first.created_targets.len(), 2);
    let version_after_first = tracking_version(&store, "dt-1");

    let again = with_uow(&mut store, |uow| {
        uow.import_delivery_source(&command, 1_500)
    })
    .expect("重放应成功");

    assert!(again.replayed);
    assert_eq!(
        again.created_targets, first.created_targets,
        "重放返回首次执行建了什么，不是「这次建了什么」"
    );
    assert_eq!(count_rows(&store, "delivery_targets"), 2, "重放不得再建行");
    assert_eq!(
        tracking_version(&store, "dt-1"),
        version_after_first,
        "重放没有写入，版本不动"
    );
}

/// 复用已有跟踪项又新挂目标：目标落库，且版本前进——否则按旧版本读的客户端看不见它。
#[test]
fn import_into_existing_tracking_adds_targets_and_bumps_version() {
    let mut store = SqliteStore::in_memory(&config()).expect("内存库应可打开");
    with_uow(&mut store, |uow| {
        uow.insert_delivery_tracking(&delivery_tracking("company-default", "dt-1"))
    })
    .expect("跟踪项应可写入");
    assert_eq!(tracking_version(&store, "dt-1"), 1);

    let mut first = import_command("k-1", "dt-1", "src-1");
    first.targets = vec![target("acme", "prod", None)];
    let one = with_uow(&mut store, |uow| uow.import_delivery_source(&first, 1_000))
        .expect("首次导入应成功");
    assert!(!one.created_tracking, "跟踪项本来就在");
    assert_eq!(one.created_targets.len(), 1);
    assert_eq!(
        tracking_version(&store, "dt-1"),
        2,
        "给已有跟踪项挂上目标是一次真实写入，版本必须前进"
    );

    // 换键再导同一来源：身份命中，复用 dt-1，只多挂一个目标。
    let mut second = import_command("k-2", "dt-1", "src-1");
    second.targets = vec![target("acme", "prod", None), target("beta", "prod", None)];
    let two = with_uow(&mut store, |uow| uow.import_delivery_source(&second, 1_100))
        .expect("第二次导入应成功");
    assert_eq!(two.tracking_id.as_deref(), Some("dt-1"));
    assert_eq!(two.created_targets.len(), 1, "只新建了 beta 那一行");
    assert_eq!(count_rows(&store, "delivery_targets"), 2);
    assert_eq!(tracking_version(&store, "dt-1"), 3);
}

/// 已有目标的验收条件不被后一次导入改写：那是事实，不是一次导入的措辞。
#[test]
fn import_does_not_overwrite_an_existing_targets_acceptance() {
    let mut store = SqliteStore::in_memory(&config()).expect("内存库应可打开");
    let mut first = import_command("k-1", "dt-1", "src-1");
    first.requirement = "第一版验收".to_string();
    first.targets = vec![target("acme", "prod", None)];
    with_uow(&mut store, |uow| uow.import_delivery_source(&first, 1_000)).expect("首次导入应成功");

    let mut second = import_command("k-2", "dt-1", "src-1");
    second.requirement = "第二版验收".to_string();
    second.targets = vec![target("acme", "prod", None)];
    let outcome = with_uow(&mut store, |uow| uow.import_delivery_source(&second, 1_100))
        .expect("第二次导入应成功");

    assert!(outcome.created_targets.is_empty(), "目标已在，本次没建");
    assert_eq!(
        target_rows(&store, "dt-1")[0].3,
        "第一版验收",
        "后一次导入不得覆盖已定下的验收条件"
    );
    assert_eq!(
        tracking_version(&store, "dt-1"),
        1,
        "两次都没有新增目标，版本不推进——推进了会让客户端白重读一次"
    );
}

/// 目标身份不成立就整条拒绝：不留跟踪项，也不留半行目标。
#[test]
fn import_with_blank_customer_is_refused_and_writes_nothing() {
    let mut store = SqliteStore::in_memory(&config()).expect("内存库应可打开");
    let mut command = import_command("k-1", "dt-1", "src-1");
    command.targets = vec![target("  ", "prod", None)];

    let err = with_uow(&mut store, |uow| {
        uow.import_delivery_source(&command, 1_000)
    })
    .expect_err("空白客户必须拒绝");
    assert!(
        matches!(
            err,
            StoreError::Link(LinkError::EmptyTargetField {
                field: "customer_id",
                ..
            })
        ),
        "{err:?}"
    );
    assert_eq!(
        count_rows(&store, "delivery_tracking"),
        0,
        "跟踪项必须一并回滚：目标建不出来，这条导入不算成立"
    );
    assert_eq!(count_rows(&store, "delivery_targets"), 0);
}

/// 目标行（客户, 环境, 部署单元, 验收条件），按客户排序——写库顺序不承载语义。
fn target_rows(store: &SqliteStore, tracking_id: &str) -> Vec<(String, String, String, String)> {
    let conn = store.read_connection();
    let mut statement = conn
        .prepare(
            "SELECT customer_id, environment, deployment_unit, acceptance
             FROM delivery_targets
             WHERE company_id = 'company-default' AND tracking_id = ?1
             ORDER BY customer_id",
        )
        .expect("应能准备查询");
    statement
        .query_map(params![tracking_id], |row| {
            Ok((row.get(0)?, row.get(1)?, row.get(2)?, row.get(3)?))
        })
        .expect("应能查询")
        .collect::<Result<Vec<_>, _>>()
        .expect("应能读取")
}

fn tracking_version(store: &SqliteStore, tracking_id: &str) -> i64 {
    store
        .read_connection()
        .query_row(
            "SELECT resource_version FROM delivery_tracking
             WHERE company_id = 'company-default' AND tracking_id = ?1",
            params![tracking_id],
            |row| row.get(0),
        )
        .expect("应能读版本")
}

/// 导入声明了内容摘要，就顺带登记一条来源修订（§五 的缺口）。
///
/// 四件事一起钉：
/// - 不给摘要就不写——没有内容就没有「哪一版」，凭空造一条等于替调用方伪造依据；
/// - 给了摘要，修订 ID 由 `(公司, 来源, 内容指纹)` 派生（**不是摘要**：修订属于某一条来源，
///   同一份内容挂在两条来源上是两行），摘要原样留在 `digest` 里；
/// - 版本留空（导入只知道内容、不知道版本，拿摘要冒充会让 `digest_conflict` 永远判不出来）；
/// - 同一摘要重复导入仍是那一行（追加本身幂等，不是「每次导入多一条」）。
#[test]
fn import_registers_the_source_revision_it_was_given() {
    let mut store = SqliteStore::in_memory(&config()).expect("内存库应可打开");

    let plain = with_uow(&mut store, |uow| {
        uow.import_delivery_source(&import_command("k-plain", "dt-1", "src-1"), 1_000)
    })
    .expect("不带摘要的导入应成功");
    assert_eq!(
        plain.source_revision_id, None,
        "没给摘要就没有修订，回执不许凭空给一个 ID"
    );
    assert_eq!(
        count_rows(&store, "delivery_source_revisions"),
        0,
        "没给摘要就没有修订可写"
    );

    // 换一个对象：五元组不同才会落成另一条来源，修订也才有独立的归属。
    let mut command = import_command("k-digest", "dt-2", "src-2");
    command.provider_object_id = Some("PR_kw999".to_string());
    command.locator = "acme/web#999".to_string();
    command.source_revision = Some(crate::delivery_source::ImportedSourceRevision {
        digest: "sha256:aaa".to_string(),
        observed_at: Some("2026-12-01T09:00:00Z".to_string()),
    });
    let outcome = with_uow(&mut store, |uow| {
        uow.import_delivery_source(&command, 2_000)
    })
    .expect("带摘要的导入应成功");

    let revisions = store
        .list_source_revisions("company-default", "src-2")
        .expect("时间线应可读");
    assert_eq!(revisions.len(), 1, "一次导入只登记一条修订");
    assert!(
        revisions[0].source_revision_id.starts_with("dsr-"),
        "修订 ID 是派生值：{}",
        revisions[0].source_revision_id
    );
    assert_ne!(
        revisions[0].source_revision_id, "sha256:aaa",
        "摘要不是修订 ID——拿摘要当 ID，两条来源共享内容时第二行会撞主键"
    );
    assert_eq!(revisions[0].digest, "sha256:aaa");
    assert!(
        revisions[0].version.is_empty(),
        "导入不知道版本，不能拿摘要冒充版本"
    );
    assert_eq!(revisions[0].observed_at, "2026-12-01T09:00:00Z");
    assert_eq!(revisions[0].actor_id, "alice", "登记人可追溯");
    assert_eq!(
        outcome.source_revision_id.as_deref(),
        Some(revisions[0].source_revision_id.as_str()),
        "回执要说出登记的是哪一行修订：观察那一步收的就是它"
    );

    // 同一个对象、同一摘要、换一个键再导入：仍是那一行。
    let mut again = import_command("k-digest-2", "dt-3", "src-3");
    again.provider_object_id = Some("PR_kw999".to_string());
    again.locator = "acme/web#999".to_string();
    again.source_revision = Some(crate::delivery_source::ImportedSourceRevision {
        digest: "sha256:aaa".to_string(),
        observed_at: None,
    });
    with_uow(&mut store, |uow| uow.import_delivery_source(&again, 3_000))
        .expect("同一对象再导入应成功");
    assert_eq!(
        count_rows(&store, "delivery_source_revisions"),
        1,
        "同一 (版本, 摘要) 只能有一条修订"
    );
}

/// 同一份内容挂在两条来源上：两条修订各有身份，不再争用同一个主键。
///
/// 这条边界是「拿摘要当修订 ID」的直接代价：`delivery_source_revisions` 的主键只有
/// `source_revision_id` 一个，摘要相同就是同一行，第二次导入**整条回滚**（不是少一条
/// 修订，是来源、跟踪项、目标一起没了）。修法两半：ID 由来源派生，观察端点按
/// 「来源 + 摘要」回查。
#[test]
fn two_sources_sharing_one_digest_get_one_revision_each() {
    let mut store = SqliteStore::in_memory(&config()).expect("内存库应可打开");

    // 两条来源、同一份内容摘要：五元组只差提供方对象 ID。
    for (key, tracking, source, object) in [
        ("k-share-a", "dt-share-a", "src-share-a", "PR_shareA"),
        ("k-share-b", "dt-share-b", "src-share-b", "PR_shareB"),
    ] {
        let mut command = import_command(key, tracking, source);
        command.provider_object_id = Some(object.to_string());
        command.locator = format!("acme/web#{object}");
        command.source_revision = Some(crate::delivery_source::ImportedSourceRevision {
            digest: "sha256:shared".to_string(),
            observed_at: Some("2026-12-01T09:00:00Z".to_string()),
        });
        with_uow(&mut store, |uow| {
            uow.import_delivery_source(&command, 1_000)
        })
        .expect("同一份内容挂到第二条来源上也应导入成功");
    }

    assert_eq!(count_rows(&store, "delivery_sources"), 2);
    assert_eq!(
        count_rows(&store, "delivery_source_revisions"),
        2,
        "两条来源各有一条修订：摘要相同不等于同一行"
    );

    let first = store
        .list_source_revisions("company-default", "src-share-a")
        .expect("第一条来源的时间线应可读");
    let second = store
        .list_source_revisions("company-default", "src-share-b")
        .expect("第二条来源的时间线应可读");
    assert_eq!(first.len(), 1);
    assert_eq!(second.len(), 1);
    assert_eq!(first[0].digest, "sha256:shared");
    assert_eq!(second[0].digest, "sha256:shared");
    assert_ne!(
        first[0].source_revision_id, second[0].source_revision_id,
        "同摘要、不同来源必须是两个修订 ID"
    );

    // 观察端点回查用的就是这一步：按「跟踪项的来源 + 摘要」各自找到自己那一行，
    // 而不是两条都指回同一个 ID。
    assert_eq!(
        store
            .source_revision_id_for_digest("company-default", "dt-share-a", "sha256:shared")
            .expect("回查应可读")
            .as_deref(),
        Some(first[0].source_revision_id.as_str())
    );
    assert_eq!(
        store
            .source_revision_id_for_digest("company-default", "dt-share-b", "sha256:shared")
            .expect("回查应可读")
            .as_deref(),
        Some(second[0].source_revision_id.as_str())
    );

    // 反证口径：没登记过的摘要回查就是 `None`——端点据此把调用方给的值原样交下去，
    // 由写入原语报 `SOURCE_REVISION_NOT_FOUND`，这里不替它挑一条别的修订。
    assert_eq!(
        store
            .source_revision_id_for_digest("company-default", "dt-share-a", "sha256:absent")
            .expect("回查应可读"),
        None
    );
}
