//! `bod tracking` 的端到端用例（P8 3.1）。
//!
//! 这个命令是交付跟踪读路径在**生产入口**上的唯一落点：库里放事实，结论在读取时由
//! `coverage_receipt::judge_coverage` 算出。用例跑真实二进制，不用库 API 代替——
//! 参数解析、退出码与输出形状都是契约的一部分。
//!
//! 为什么不是 HTTP：`GET /api/v1/delivery-tracking/{id}` 的契约承诺「按调用者授权目标过滤」，
//! §34.12 的主体判定还没实现；现在开放等于把不该给的客户给出去。

use bod_app::config::BodConfig;
use bod_app::coverage_receipt::SwitchState;
use bod_app::delivery_link::{AppendLinkCommand, LinkRef};
use bod_app::delivery_tracking::{
    ObservationKind, ObservationRow, TargetRow, TrackingRow, TrackingState,
};
use bod_app::domain::DomainId;
use bod_app::domain::artifact::{VerificationRecord, VerificationState};
use bod_app::store::SqliteStore;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::atomic::{AtomicUsize, Ordering};

static COUNTER: AtomicUsize = AtomicUsize::new(0);

fn db_path() -> PathBuf {
    let n = COUNTER.fetch_add(1, Ordering::Relaxed);
    std::env::temp_dir().join(format!(
        "bod-tracking-cli-{}-{n}.sqlite",
        std::process::id()
    ))
}

/// 测试里的写宿主。
///
/// 观察命令的写路径只有宿主（切片 1 / 5.1），所以这些用例必须给一个**真**宿主：
/// 用库 API 假造「已写入」会把「CLI 到底有没有走宿主」这件事重新藏起来。
struct Host {
    child: std::process::Child,
    descriptor: String,
    dir: PathBuf,
}

impl Host {
    /// 描述文件路径（给 `--descriptor`）。
    fn descriptor(&self) -> &str {
        &self.descriptor
    }

    /// 停掉宿主并将所有权交回调用方。
    ///
    /// 用例里有两类「直接写库造状态」的步骤（种成员、追加回滚观察、改验收行），
    /// 它们与宿主互斥：宿主在跑就握着写锁。与其让这些步骤绕过写路径悄悄改库，
    /// 不如显式停宿主 → 造状态 → 再起一个（`let host = start_host(&path);` 遮蔽即可）。
    fn stop(mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

impl Drop for Host {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

/// 起一个服务于该库的写宿主。主体用 `CLI_USER`，否则宿主侧的审计归属与 CLI 不一致。
fn start_host(path: &Path) -> Host {
    let dir = path.with_extension("host");
    std::fs::create_dir_all(&dir).expect("建宿主目录");
    let descriptor = dir.join("host.endpoint.json");
    let mut command = Command::new(env!("CARGO_BIN_EXE_bod"));
    command
        .args(["serve", "--listen", "127.0.0.1:0", "--descriptor"])
        .arg(&descriptor)
        .arg("--db")
        .arg(path)
        .env("USERNAME", CLI_USER)
        .env("USER", CLI_USER)
        .env("LOGNAME", CLI_USER)
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null());
    let mut child = command.spawn().expect("应能启动 bod serve");
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(20);
    while std::time::Instant::now() < deadline {
        if descriptor.exists() {
            return Host {
                child,
                descriptor: descriptor.to_string_lossy().to_string(),
                dir,
            };
        }
        std::thread::sleep(std::time::Duration::from_millis(20));
    }
    let _ = child.kill();
    let _ = child.wait();
    panic!("宿主未在 20 s 内写出描述文件");
}

/// 建一个空库（跑完迁移），等价于「这台机器上已经有业务库」。
///
/// 宿主不建库：它在既有库上取写租约。所以「第一条交付记录」得先有一个库——
/// 这一步留在用例里，是为了让「谁建库」这件事在测试中也是显式的。
fn create_empty_db(path: &Path) {
    let _ = SqliteStore::open(path, &BodConfig::default()).expect("应可建库");
}

/// 一个已覆盖的目标：部署被观察、验证通过、开关同步、人群已知、制品摘要齐全。
fn seed(path: &Path) {
    let mut store = SqliteStore::open(path, &BodConfig::default()).expect("应可建库");
    {
        let uow = store.transaction().expect("开启事务");
        uow.insert_delivery_tracking(&TrackingRow {
            tracking_id: "dt-1".to_string(),
            company_id: "company-default".to_string(),
            project_id: "project-1".to_string(),
            title: "客户 A 登录失败".to_string(),
            requirement: "登录偶发 500".to_string(),
            owner_id: "alice".to_string(),
            state: TrackingState::Open,
            // 外部交付：三个内部引用全为空，不许为了满足约束造假运行（D3）。
            issue_uid: None,
            run_uid: None,
            attempt_id: None,
            resource_version: 1,
            created_at_ms: 1,
            updated_at_ms: 1,
        })
        .expect("跟踪项应可写入");
        uow.insert_delivery_target(&TargetRow {
            target_id: "t-1".to_string(),
            company_id: "company-default".to_string(),
            tracking_id: "dt-1".to_string(),
            customer_id: "acme".to_string(),
            environment: "prod".to_string(),
            deployment_unit: "web".to_string(),
            acceptance: "冒烟通过".to_string(),
            switch_state: SwitchState::Synced,
            population_known: true,
            created_at_ms: 1,
            updated_at_ms: 1,
        })
        .expect("目标应可写入");
        uow.append_delivery_observation(&ObservationRow {
            observation_id: "o-1".to_string(),
            company_id: "company-default".to_string(),
            tracking_id: "dt-1".to_string(),
            target_id: "t-1".to_string(),
            kind: ObservationKind::Deployment,
            content_kind: None,
            source_kind: "connector",
            source_ref: "acme/web#318".to_string(),
            // 3.1 的观察还没有来源身份（3.2 起连接器观察必须带来源修订，属 3.5 的导入路径）。
            source_revision_id: None,
            artifact_revision: Some("rev-1".to_string()),
            digest: "sha256:abc".to_string(),
            revision: "deploy-2026-11-21".to_string(),
            note: "部署到客户生产环境".to_string(),
            actor_id: "ci".to_string(),
            authorized: false,
            observed_at: "2026-11-21T10:00:00Z".to_string(),
            observed_at_ms: 1_763_715_600_000,
            recorded_at_ms: 1_763_715_600_500,
        })
        .expect("观察应可写入");
        uow.insert_verification_record(
            "vr-1",
            "company-default",
            &VerificationRecord {
                revision_id: DomainId::new("rev-1"),
                state: VerificationState::Verified,
                actor: DomainId::new("ci"),
                reason: String::new(),
                evidence_refs: Vec::new(),
                verification_rules: DomainId::new("rules-1"),
                environment: DomainId::new("prod"),
                observed_at_ms: 1_763_715_600_100,
            },
        )
        .expect("验证记录应可写入");
        uow.commit().expect("提交事务");
    }
}

fn run(args: &[&str]) -> (i32, String, String) {
    let output = Command::new(env!("CARGO_BIN_EXE_bod"))
        .args(args)
        .output()
        .expect("应能启动 bod 二进制");
    (
        output.status.code().unwrap_or(-1),
        String::from_utf8_lossy(&output.stdout).to_string(),
        String::from_utf8_lossy(&output.stderr).to_string(),
    )
}

/// 详情：结论、决定该结论的证据、缺口与允许动作都在文本里。
#[test]
fn tracking_detail_renders_coverage_with_evidence() {
    let path = db_path();
    seed(&path);
    let db = path.to_string_lossy().to_string();
    let (code, stdout, stderr) = run(&["tracking", "--db", &db, "--id", "dt-1"]);
    assert_eq!(code, 0, "stderr: {stderr}");
    assert!(stdout.contains("跟踪项 dt-1（project-1）"), "{stdout}");
    assert!(
        stdout.contains("内部关联：无"),
        "外部交付不要求内部运行：{stdout}"
    );
    assert!(
        stdout.contains("客户 acme / 环境 prod / web：covered"),
        "{stdout}"
    );
    assert!(
        stdout.contains("证据：o-1"),
        "要能回答按哪一版证据：{stdout}"
    );
    assert!(stdout.contains("缺口合计：无"), "{stdout}");
    assert!(
        stdout.contains("允许动作：无"),
        "端点未实现时不得承诺动作：{stdout}"
    );
}

/// `--json` 输出的就是冻结契约的响应体形状，客户端不必再维护第二套模型。
#[test]
fn tracking_json_matches_contract_shape() {
    let path = db_path();
    seed(&path);
    let db = path.to_string_lossy().to_string();
    let (code, stdout, stderr) = run(&["tracking", "--db", &db, "--id", "dt-1", "--json"]);
    assert_eq!(code, 0, "stderr: {stderr}");
    let value: serde_json::Value = serde_json::from_str(&stdout).expect("应输出合法 JSON");
    assert_eq!(value["tracking_id"], serde_json::json!("dt-1"));
    assert_eq!(value["project_id"], serde_json::json!("project-1"));
    assert_eq!(value["version"], serde_json::json!(1));
    assert_eq!(value["targets"][0]["verdict"], serde_json::json!("covered"));
    assert_eq!(
        value["targets"][0]["target"]["deployment_unit"],
        serde_json::json!("web")
    );
    assert_eq!(value["gaps"], serde_json::json!([]));
    assert_eq!(value["allowed_actions"], serde_json::json!([]));
    assert!(
        value["evidence"]
            .as_array()
            .is_some_and(|items| !items.is_empty())
    );
}

/// 列表只给身份与规模：结论离开证据没有意义，列表里塞不下证据。
#[test]
fn tracking_list_reports_scale_not_conclusions() {
    let path = db_path();
    seed(&path);
    let db = path.to_string_lossy().to_string();
    let (code, stdout, stderr) = run(&["tracking", "--db", &db]);
    assert_eq!(code, 0, "stderr: {stderr}");
    assert!(stdout.contains("dt-1"), "{stdout}");
    assert!(stdout.contains("目标 1"), "{stdout}");
    for conclusion in ["covered", "pending-verification", "pending-install"] {
        assert!(
            !stdout.contains(conclusion),
            "列表不得出现结论 {conclusion}：{stdout}"
        );
    }

    // 机器可读的列表是**摘要**，不是契约响应体：键名用 target_count，
    // 不与契约里 `targets`（数组）同名，免得复用模型的人以为拿到了目标列表。
    let (code, stdout, stderr) = run(&["tracking", "--db", &db, "--json"]);
    assert_eq!(code, 0, "stderr: {stderr}");
    let value: serde_json::Value = serde_json::from_str(&stdout).expect("应输出合法 JSON");
    assert_eq!(value["company_id"], serde_json::json!("company-default"));
    assert_eq!(
        value["trackings"][0]["tracking_id"],
        serde_json::json!("dt-1")
    );
    assert_eq!(value["trackings"][0]["target_count"], serde_json::json!(1));
    assert!(value["trackings"][0].get("targets").is_none());
}

/// 找不到跟踪项时退出码非 0，且说清是哪个公司下没有，而不是返回空对象。
#[test]
fn unknown_tracking_id_fails_loudly() {
    let path = db_path();
    seed(&path);
    let db = path.to_string_lossy().to_string();
    let (code, stdout, stderr) = run(&["tracking", "--db", &db, "--id", "dt-missing"]);
    assert_ne!(code, 0, "找不到必须非 0 退出");
    assert!(stdout.is_empty(), "失败不该往 stdout 写半份结果：{stdout}");
    assert!(stderr.contains("dt-missing"), "{stderr}");
}

/// 缺少 `--db` 时给出用法提示，不猜一个默认库路径。
#[test]
fn missing_db_flag_is_refused() {
    let (code, _stdout, stderr) = run(&["tracking"]);
    assert_ne!(code, 0);
    assert!(stderr.contains("--db"), "{stderr}");
}

// 读命令不建库、不迁移：路径不存在就报错（P8 7.7.3）——**已搬到 `read_only_cli.rs`**。
//
// 这里原先只跑 `tracking` 与 `sources` 两条，而只读族实际有七条（另加 `observe` /
// `tracking evidence` / `tracking versions` / `coordination gaps` / `coordination resume`）。
// 5.2 把这张表、0 字节库「不跑迁移」的硬证据、以及 help 里「只读」字样与这张表的
// 一一对应，一起收进 `crates/bod/tests/read_only_cli.rs`——一个判据两份用例，
// 迟早只改一份。

/// 写命令没有宿主时必须拒绝，并且**不碰库**（切片 1 / 5.1 的验收判据）。
///
/// 三条断言各挡一件事：
/// - **稳定码**：`BOD_HOST_UNAVAILABLE` 与「宿主拒绝了这次请求」分开，
///   前者要人先把宿主起起来，后者是这次请求本身不成立；
/// - **不存半份结果**：失败时 stdout 必须空；
/// - **库没被创建**：这是「不再自己打开 SQLite」的硬证据。只断言退出码的话，
///   「先建库再抱怨没有宿主」也能过——而那仍然是一次可写打开。
#[test]
fn observe_without_a_host_refuses_and_creates_nothing() {
    let path = db_path();
    assert!(!path.exists(), "前置应为不存在的路径");
    let descriptor = path.with_extension("host").join("host.endpoint.json");
    assert!(!descriptor.exists());

    let (code, stdout, stderr) = run(&[
        "tracking",
        "observe",
        "--descriptor",
        &descriptor.to_string_lossy(),
        "--id",
        "dt-1",
        "--key",
        "k-obs-1",
        "--kind",
        "deployment",
        "--target",
        "acme:prod:web",
        "--observed-at",
        "2026-11-21T12:00:00Z",
        "--source-kind",
        "manual",
    ]);
    assert_ne!(code, 0, "没有宿主必须失败，实际 stdout：{stdout}");
    assert!(stdout.is_empty(), "失败不该往 stdout 写半份结果：{stdout}");
    assert!(
        stderr.contains("BOD_HOST_UNAVAILABLE"),
        "要带稳定码，调用方才能区分「去起宿主」与「请求不成立」：{stderr}"
    );
    assert!(
        stderr.contains("bod serve"),
        "提示要给出下一步（起宿主）：{stderr}"
    );
    assert!(!path.exists(), "没有宿主时不得打开/创建数据库");
}

/// 所有写命令在**没有宿主**时也必须拒绝，且一个字节都不碰库。
///
/// 判据不是「退出码非 0」：真正的失败是「先建库、再抱怨没有宿主」——
/// 那会把一台还没有业务库的机器变成「有一个空库」的机器，而空库会让人以为
/// 交付跟踪已经初始化过了。5.1 收尾后这张表覆盖全部写子命令（含 `upload`）。
#[test]
fn write_commands_without_a_host_refuse_and_create_nothing() {
    let path = db_path();
    assert!(!path.exists(), "前置应为不存在的路径");
    let descriptor = path.with_extension("host").join("host.endpoint.json");
    assert!(!descriptor.exists());
    let desc = descriptor.to_string_lossy().to_string();

    // 每条都带齐必填参数：缺参数会在本地先被挡下，就测不到「没有宿主」这一层。
    let cases: Vec<(&str, Vec<&str>)> = vec![
        (
            "import",
            vec![
                "tracking",
                "import",
                "--key",
                "k-1",
                "--project",
                "project-1",
                "--locator",
                "acme/web#318",
            ],
        ),
        (
            "link",
            vec![
                "tracking",
                "link",
                "--id",
                "dt-1",
                "--key",
                "k-1",
                "--expected-version",
                "1",
                "--work-package",
                "wp-1",
            ],
        ),
        (
            "draft",
            vec![
                "tracking",
                "draft",
                "--id",
                "dt-1",
                "--key",
                "k-1",
                "--purpose",
                "fixed-notice",
                "--target",
                "acme:prod:web",
                "--recipient",
                "ops@acme",
            ],
        ),
        (
            "send",
            vec![
                "tracking",
                "send",
                "--id",
                "dt-1",
                "--draft",
                "dd-1",
                "--key",
                "k-1",
                "--text-revision",
                "1",
                "--evidence-revision",
                "rev-1",
                "--target-channel",
                "channel-acme",
            ],
        ),
        (
            "correct",
            vec![
                "tracking",
                "correct",
                "--id",
                "dt-1",
                "--key",
                "k-1",
                "--previous",
                "si-1",
                "--operation",
                "withdraw",
                "--reason",
                "依据被撤回",
                "--target",
                "acme:prod:web",
            ],
        ),
        (
            "import-git",
            vec![
                "tracking",
                "import-git",
                "--key",
                "k-1",
                "--project",
                "project-1",
                "--connection",
                "conn-a",
                "--path",
                ".",
                "--ref",
                "HEAD",
            ],
        ),
        (
            "delegate",
            vec![
                "tracking",
                "delegate",
                "--id",
                "dt-1",
                "--key",
                "k-1",
                "--target",
                "acme:prod:web",
                "--principal",
                "alice",
                "--expires-at",
                "2030-01-01T00:00:00Z",
                "--frequency-secs",
                "3600",
                "--budget",
                "5",
                "--allowed-action",
                "observe",
                "--stop-condition",
                "客户要求停止",
            ],
        ),
        (
            "delegate-revoke",
            vec![
                "tracking",
                "delegate-revoke",
                "--delegation",
                "del-1",
                "--key",
                "k-1",
                "--reason",
                "客户撤权",
            ],
        ),
        (
            "send-check",
            vec!["tracking", "send-check", "--intent", "si-1"],
        ),
        (
            "send-reconcile",
            vec![
                "tracking",
                "send-reconcile",
                "--intent",
                "si-1",
                "--result",
                "unknown",
            ],
        ),
        (
            "dispatch",
            vec![
                "tracking",
                "dispatch",
                "--id",
                "dt-1",
                "--target",
                "t-1",
                "--project",
                "project-1",
                "--artifact-revision",
                "art-rev-1",
                "--verdict",
                "covered",
                "--verdict-evidence",
                "o-1",
                "--channel",
                "deploy",
                "--dest-environment",
                "prod",
                "--dest-identity",
                "cluster-a",
            ],
        ),
        (
            "dispatch-check",
            vec!["tracking", "dispatch-check", "--dispatch", "disp-1"],
        ),
        (
            "deploy-correct",
            vec![
                "tracking",
                "deploy-correct",
                "--dispatch",
                "disp-1",
                "--revision",
                "art-rev-1",
                "--grant",
                "dgr-1",
                "--key",
                "k-1",
            ],
        ),
        (
            "upload",
            vec![
                "tracking",
                "upload",
                "--intent",
                "si-1",
                "--project",
                "project-1",
                "--connection",
                "channel-acme",
            ],
        ),
    ];

    for (name, command) in cases {
        // `--descriptor` 紧跟在子命令之后：位置不敏感，但放在最前面读起来最省事。
        let mut args: Vec<&str> = command[..2].to_vec();
        args.extend_from_slice(&["--descriptor", desc.as_str()]);
        args.extend_from_slice(&command[2..]);
        let (code, stdout, stderr) = run(&args);
        assert_ne!(code, 0, "{name} 没有宿主必须失败，实际 stdout：{stdout}");
        assert!(stdout.is_empty(), "{name} 失败不该写半份结果：{stdout}");
        assert!(
            stderr.contains("BOD_HOST_UNAVAILABLE"),
            "{name} 要带稳定码：{stderr}"
        );
        assert!(
            stderr.contains("bod serve"),
            "{name} 的提示要给出下一步（起宿主）：{stderr}"
        );
        assert!(!path.exists(), "{name} 不得打开/创建数据库");
        assert!(!descriptor.exists(), "{name} 不得写出描述文件");
    }
}

// ---------------------------------------------------------------------------
// 后补的内部工作包（P8 3.4）
// ---------------------------------------------------------------------------

/// 追加的内部工作包在详情里可见，且版本随之推进。
///
/// 3.4 没有写命令入口（§34.12 的主体判定未实现），所以这里用库层入口造事实，
/// 再用唯一的读出口核对：写进去的东西必须看得见，否则等于没有记录。
#[test]
fn tracking_detail_shows_later_work_packages() {
    let path = db_path();
    seed(&path);
    {
        let mut store = SqliteStore::open(&path, &BodConfig::default()).expect("应可建库");
        let uow = store.transaction().expect("开启事务");
        uow.append_delivery_link(
            &AppendLinkCommand {
                idempotency_key: "k-wp".to_string(),
                company_id: "company-default".to_string(),
                tracking_id: "dt-1".to_string(),
                link: LinkRef::WorkPackage("wp-17".to_string()),
                targets: Vec::new(),
                expected_version: 1,
                linked_by: "alice".to_string(),
                correlation_id: "req-cli-1".to_string(),
                decided_at: "2026-11-22T00:00:00Z".to_string(),
            },
            1_763_715_601_000,
        )
        .expect("工作包关联应可追加");
        uow.commit().expect("提交事务");
    }
    let db = path.to_string_lossy().to_string();
    let (code, stdout, stderr) = run(&["tracking", "--db", &db, "--id", "dt-1"]);
    assert_eq!(code, 0, "stderr: {stderr}");
    assert!(stdout.contains("内部工作包：1 个"), "{stdout}");
    assert!(stdout.contains("wp-17"), "{stdout}");
    assert!(stdout.contains("alice"), "{stdout}");
    assert!(stdout.contains("版本：2"), "追加后版本要推进：{stdout}");
    // 补工作包不等于伪造运行：内部引用仍然是空。
    assert!(stdout.contains("内部关联：无"), "{stdout}");

    // 工作包不进 2.2 冻结的响应体：`--json` 形状不受影响。
    let (code, stdout, stderr) = run(&["tracking", "--db", &db, "--id", "dt-1", "--json"]);
    assert_eq!(code, 0, "stderr: {stderr}");
    let value: serde_json::Value = serde_json::from_str(&stdout).expect("应输出合法 JSON");
    assert_eq!(value["version"], serde_json::json!(2));
    assert!(value.get("work_packages").is_none(), "{stdout}");
}

// ---------------------------------------------------------------------------
// `bod sources`（P8 3.2）
// ---------------------------------------------------------------------------

/// 一个已确认来源 + 一条修订 + 一条待确认候选。
fn seed_sources(path: &Path) {
    use bod_app::delivery_source::{
        CandidateProposal, SourceIdentity, SourceRevisionRow, revision_fingerprint,
    };
    let mut store = SqliteStore::open(path, &BodConfig::default()).expect("应可建库");
    let uow = store.transaction().expect("开启事务");
    uow.register_source(
        "src-1",
        &SourceIdentity {
            company_id: "company-default".to_string(),
            project_id: "project-1".to_string(),
            connection_id: "gh-1".to_string(),
            object_type: "pull-request".to_string(),
            provider_object_id: "PR_kw318".to_string(),
        },
        "acme/web#318",
        "alice",
        100,
    )
    .expect("来源应可登记");
    uow.append_source_revision(&SourceRevisionRow {
        source_revision_id: "rev-1".to_string(),
        company_id: "company-default".to_string(),
        source_id: "src-1".to_string(),
        version: "v1.4.2".to_string(),
        digest: "sha256:abc".to_string(),
        content_fingerprint: revision_fingerprint("v1.4.2", "sha256:abc").expect("指纹"),
        actor_id: "ci".to_string(),
        observed_at: "2026-11-21T10:00:00Z".to_string(),
        observed_at_ms: 1_763_715_600_000,
        recorded_at_ms: 1_763_715_600_500,
    })
    .expect("修订应可写入");
    uow.propose_source_candidate(
        "cand-1",
        &CandidateProposal {
            company_id: "company-default".to_string(),
            project_id: "project-1".to_string(),
            connection_id: "gh-1".to_string(),
            object_type: String::new(),
            locator: "https://gitlab.example.com/acme/web/-/merge_requests/7".to_string(),
        },
        "bob",
        200,
    )
    .expect("候选应可提交");
    uow.commit().expect("提交事务");
}

/// 来源列表给身份坐标与修订条数；没加 `--candidates` 时不该出现候选。
#[test]
fn sources_list_shows_identity_and_revision_count() {
    let path = db_path();
    seed_sources(&path);
    let db = path.to_string_lossy().to_string();
    let (code, stdout, stderr) = run(&["sources", "--db", &db]);
    assert_eq!(code, 0, "stderr: {stderr}");
    assert!(stdout.contains("src-1"), "{stdout}");
    assert!(
        stdout.contains("company-default/project-1/gh-1/pull-request/PR_kw318"),
        "五元组坐标要能看懂：{stdout}"
    );
    assert!(stdout.contains("修订 1"), "{stdout}");
    assert!(
        !stdout.contains("cand-1"),
        "未加 --candidates 时不列候选：{stdout}"
    );
}

/// 候选只有 pending，且 `--json` 如实标出来——不能把候选显示成身份。
#[test]
fn sources_json_marks_pending_candidates() {
    let path = db_path();
    seed_sources(&path);
    let db = path.to_string_lossy().to_string();
    let (code, stdout, stderr) = run(&["sources", "--db", &db, "--candidates", "--json"]);
    assert_eq!(code, 0, "stderr: {stderr}");
    let value: serde_json::Value = serde_json::from_str(&stdout).expect("应输出合法 JSON");
    assert_eq!(
        value["sources"][0]["provider_object_id"],
        serde_json::json!("PR_kw318")
    );
    assert_eq!(value["sources"][0]["revision_count"], serde_json::json!(1));
    assert_eq!(
        value["candidates"][0]["candidate_id"],
        serde_json::json!("cand-1")
    );
    assert_eq!(
        value["candidates"][0]["state"],
        serde_json::json!("pending")
    );
    assert!(
        value["candidates"][0]["resolved_source_id"].is_null(),
        "待确认候选没有身份：{stdout}"
    );
    // 候选不得混进 sources：它没有稳定 ID，也就不是身份。
    assert_eq!(
        value["sources"].as_array().map(|items| items.len()),
        Some(1),
        "{stdout}"
    );
}

/// 按项目过滤：另一个项目的来源不出现。
#[test]
fn sources_can_be_scoped_to_one_project() {
    let path = db_path();
    seed_sources(&path);
    let db = path.to_string_lossy().to_string();
    let (code, stdout, stderr) = run(&["sources", "--db", &db, "--project", "project-2", "--json"]);
    assert_eq!(code, 0, "stderr: {stderr}");
    let value: serde_json::Value = serde_json::from_str(&stdout).expect("应输出合法 JSON");
    assert_eq!(value["sources"], serde_json::json!([]), "{stdout}");
}

// ---------------------------------------------------------------------------
// 写入入口（P8 7.5.3 第一条）：`bod tracking import`
// ---------------------------------------------------------------------------
//
// 这是交付域**第一条真实的写入口**：HTTP 的五条 POST 已 served（切片 1 / 3.1），
// 生产装配在 3.2。本命令仍直连业务库（5.x 改为打宿主）。用例跑真实二进制、
// 跑真实库——参数解析、退出码、幂等语义与「写进去读得到」都是契约的一部分。

/// 用例里的本机账户。真实部署读的是同一个环境变量，改不了，也不需要改。
const CLI_USER: &str = "cli-actor";

/// 以指定本机账户跑命令。
///
/// 主体由宿主按本地身份装配（ADR-0007 第 6 条），命令行上没有覆盖开关——
/// 所以用例要控制主体只能改子进程环境。这本身也是一次验证：`--as` 不存在。
fn run_as(user: &str, args: &[&str]) -> (i32, String, String) {
    let output = Command::new(env!("CARGO_BIN_EXE_bod"))
        .args(args)
        .env("USERNAME", user)
        .env("USER", user)
        .env("LOGNAME", user)
        .output()
        .expect("应能启动 bod 二进制");
    (
        output.status.code().unwrap_or(-1),
        String::from_utf8_lossy(&output.stdout).to_string(),
        String::from_utf8_lossy(&output.stderr).to_string(),
    )
}

/// 造一条「本机主体是本项目成员」的事实。
///
/// `project_members` 的生产入口是 `bod member add`（切片 1 / 5.3），用例仍直接写这一行，
/// 因为入口自己要先有管理者授权：从空库走到「有一个成员」，得先种 `grants`、起宿主、
/// 再跑 `member add`——那是 5.3 用例要证明的事，不是这些用例的前置。
/// 反过来说，也不会用库层 `membership::apply` 假装写入：那样会把「判定读不到事实」
/// 与「这个人没有权限」混成一样，而这两件事在界面上长得一模一样。
fn seed_project_member(path: &Path, principal: &str, project: &str) {
    let conn = rusqlite::Connection::open(path).expect("应能打开库");
    conn.execute(
        "INSERT INTO project_members
             (company_id, project_id, principal_id, kind, revision, active, updated_at_ms)
         VALUES ('company-default', ?1, ?2, 'user', 1, 1, 1)",
        rusqlite::params![project, principal],
    )
    .expect("成员资格应可写入");
}

fn import_args<'a>(host: &'a Host, key: &'a str, locator: &'a str) -> Vec<&'a str> {
    vec![
        "tracking",
        "import",
        "--descriptor",
        host.descriptor(),
        "--key",
        key,
        "--project",
        "project-1",
        "--connection",
        "gh-1",
        "--object-type",
        "pull-request",
        "--provider-object-id",
        "PR_kw318",
        "--locator",
        locator,
        "--title",
        "客户 A 登录失败",
        "--json",
    ]
}

/// 写进去 → 读得到；同一键重试是重放；换键导同一对象不建第二项。
#[test]
fn import_creates_a_tracked_source_and_replays_on_retry() {
    let path = db_path();
    // 宿主不建库：先在既有库上取租约。这条用例本来就没有预置状态，建一个空库即可。
    create_empty_db(&path);
    seed_project_member(&path, CLI_USER, "project-1");
    let db = path.to_string_lossy().to_string();
    let host = start_host(&path);
    let (code, stdout, stderr) = run_as(CLI_USER, &import_args(&host, "k-1", "acme/web#318"));
    assert_eq!(code, 0, "stderr: {stderr}");
    let first: serde_json::Value = serde_json::from_str(&stdout).expect("应输出合法 JSON");
    assert_eq!(
        first["created_tracking"],
        serde_json::json!(true),
        "{stdout}"
    );
    assert_eq!(first["created_source"], serde_json::json!(true), "{stdout}");
    assert_eq!(first["replayed"], serde_json::json!(false), "{stdout}");
    let tracking_id = first["tracking_id"]
        .as_str()
        .expect("导入应给出跟踪项")
        .to_string();
    assert!(
        tracking_id.starts_with("dt-"),
        "跟踪项 ID 由身份派生：{stdout}"
    );

    // 重试：同键同载荷 → 重放。`created_*` 保留首次执行的事实，`replayed` 说本次。
    let (code, stdout, stderr) = run_as(CLI_USER, &import_args(&host, "k-1", "acme/web#318"));
    assert_eq!(code, 0, "stderr: {stderr}");
    let replay: serde_json::Value = serde_json::from_str(&stdout).expect("应输出合法 JSON");
    assert_eq!(replay["replayed"], serde_json::json!(true), "{stdout}");
    assert_eq!(replay["tracking_id"].as_str(), Some(tracking_id.as_str()));
    assert_eq!(
        replay["created_tracking"],
        serde_json::json!(true),
        "重放回答的是「那条命令当时做了什么」：{stdout}"
    );

    // 换键导同一个对象（同一五元组）：命中已有来源与跟踪关系，不建第二项。
    let (code, stdout, stderr) = run_as(CLI_USER, &import_args(&host, "k-2", "acme/web#318"));
    assert_eq!(code, 0, "stderr: {stderr}");
    let second: serde_json::Value = serde_json::from_str(&stdout).expect("应输出合法 JSON");
    assert_eq!(
        second["created_tracking"],
        serde_json::json!(false),
        "{stdout}"
    );
    assert_eq!(
        second["created_source"],
        serde_json::json!(false),
        "{stdout}"
    );
    assert_eq!(
        second["tracking_id"].as_str(),
        Some(tracking_id.as_str()),
        "同一来源身份只承载一条跟踪关系：{stdout}"
    );

    // 写进去的东西必须读得到：写入口与读入口指向同一份事实。
    let (code, stdout, stderr) = run_as(
        CLI_USER,
        &["tracking", "--db", &db, "--id", &tracking_id, "--json"],
    );
    assert_eq!(code, 0, "stderr: {stderr}");
    let view: serde_json::Value = serde_json::from_str(&stdout).expect("应输出合法 JSON");
    assert_eq!(
        view["tracking_id"],
        serde_json::json!(tracking_id),
        "{stdout}"
    );
    assert_eq!(
        view["project_id"],
        serde_json::json!("project-1"),
        "{stdout}"
    );
}

/// 同键异载荷：拒绝，且不留下半条写入。
#[test]
fn import_with_a_different_payload_under_the_same_key_is_refused() {
    let path = db_path();
    create_empty_db(&path);
    seed_project_member(&path, CLI_USER, "project-1");
    let db = path.to_string_lossy().to_string();
    let host = start_host(&path);
    let (code, _, stderr) = run_as(CLI_USER, &import_args(&host, "k-1", "acme/web#318"));
    assert_eq!(code, 0, "stderr: {stderr}");

    let (code, stdout, stderr) = run_as(CLI_USER, &import_args(&host, "k-1", "acme/web#319"));
    assert_ne!(code, 0, "同键换载荷必须失败，实际 stdout：{stdout}");
    assert!(stdout.is_empty(), "失败不该往 stdout 写半份结果：{stdout}");
    assert!(
        stderr.contains("同一个幂等键"),
        "错误要说清是键的问题而不是数据的问题：{stderr}"
    );

    // 第一次导入仍然在：拒绝的是第二条命令，不是回滚第一条。
    let (code, stdout, stderr) = run_as(CLI_USER, &["sources", "--db", &db, "--json"]);
    assert_eq!(code, 0, "stderr: {stderr}");
    let value: serde_json::Value = serde_json::from_str(&stdout).expect("应输出合法 JSON");
    assert_eq!(
        value["sources"].as_array().map(Vec::len),
        Some(1),
        "被拒绝的导入不得影响已登记的来源：{stdout}"
    );
}

/// `--as` 被明确拒绝，而不是「不认识」——它看起来太合理了，静默忽略更危险。
///
/// 这里刻意**不**给 `--db`：`--db` 现在自己也会被拒，先撞上它就测不到 `--as` 了。
/// 断言「不建库」仍然成立：参数解析阶段就失败，比连宿主更早。
#[test]
fn import_refuses_a_self_reported_subject() {
    let path = db_path();
    let (code, stdout, stderr) = run_as(
        CLI_USER,
        &[
            "tracking",
            "import",
            "--key",
            "k-1",
            "--project",
            "project-1",
            "--locator",
            "acme/web#318",
            "--as",
            "mallory",
        ],
    );
    assert_ne!(code, 0, "自报主体必须失败，实际 stdout：{stdout}");
    assert!(stderr.contains("不得自报"), "{stderr}");
    assert!(!path.exists(), "取主体就该在碰库之前失败，不得建库");
}

/// 允许动作：成员看得到 `link-source`，非成员看不到；判定依据是真实装配的事实。
///
/// 这条用例同时钉住两件事：`CLI_ENTRIES` 非空之后视图不再恒空（判定不是坏的），
/// 以及「主体从哪来」——换 `USERNAME` 就换人，命令行上没有别的办法。
#[test]
fn tracking_detail_advertises_link_source_only_to_a_project_member() {
    let path = db_path();
    seed(&path);
    let db = path.to_string_lossy().to_string();

    let detail = |user: &str| {
        let (code, stdout, stderr) =
            run_as(user, &["tracking", "--db", &db, "--id", "dt-1", "--json"]);
        assert_eq!(code, 0, "stderr: {stderr}");
        serde_json::from_str::<serde_json::Value>(&stdout).expect("应输出合法 JSON")
    };

    let outsider = detail("nobody");
    assert_eq!(
        outsider["allowed_actions"],
        serde_json::json!([]),
        "非成员不得看到动作：{outsider}"
    );

    seed_project_member(&path, CLI_USER, "project-1");
    let member = detail(CLI_USER);
    let actions = member["allowed_actions"]
        .as_array()
        .expect("allowed_actions 是数组");
    for expected in ["link-source", "draft"] {
        assert!(
            actions.iter().any(|item| item.as_str() == Some(expected)),
            "成员应看到 {expected}（CLI 面有对应写命令）：{member}"
        );
    }
}

/// 入口表里写的子命令必须真的存在：表是数据，数据要有对应的行为。
#[test]
fn the_command_named_in_the_entry_table_actually_exists() {
    let (code, stdout, stderr) = run(&["--help"]);
    assert_eq!(code, 0, "stderr: {stderr}");
    assert!(
        !bod_app::delivery_api::CLI_ENTRIES.is_empty(),
        "ADR-0009 选 B 之后 CLI 是唯一写入面，入口表不得为空"
    );
    for (action, command) in bod_app::delivery_api::CLI_ENTRIES {
        assert!(
            stdout.contains(command),
            "入口表写着 {action} 由 `{command}` 承载，但 --help 里没有这条命令"
        );
    }
}

// ---------------------------------------------------------------------------
// 关联追加的写入口（P8 7.5.3.2）
// ---------------------------------------------------------------------------
//
// `bod tracking link` 是第二条真实写入口。3.4 的写原语早就在，缺的只是操作者手上有
// 一个能跑的命令——以及 `expected_version` 到底由谁给出这件事，在命令行上没有 HTTP
// 请求体可以携带。这一组用例钉住的是**入口的语义**，不是写原语（后者在 store 用例里）。

fn link_args<'a>(
    host: &'a Host,
    key: &'a str,
    flag: &'a str,
    value: &'a str,
    expected_version: &'a str,
) -> Vec<&'a str> {
    vec![
        "tracking",
        "link",
        "--descriptor",
        host.descriptor(),
        "--id",
        "dt-1",
        "--key",
        key,
        "--expected-version",
        expected_version,
        flag,
        value,
        "--json",
    ]
}

/// 补挂内部工作包：写进去、版本推进、读得到。
///
/// 这是「导入之后再定归属」的常用顺序：缺陷先到，工作包后挂。两条命令分开的代价是
/// 要带版本；收益是导入不必等归属确定。
#[test]
fn link_appends_a_work_package_and_bumps_the_version() {
    let path = db_path();
    seed(&path);
    seed_project_member(&path, CLI_USER, "project-1");
    let db = path.to_string_lossy().to_string();

    let host = start_host(&path);
    let (code, stdout, stderr) = run_as(
        CLI_USER,
        &link_args(&host, "k-1", "--work-package", "wp-17", "1"),
    );
    assert_eq!(code, 0, "stderr: {stderr}");
    let outcome: serde_json::Value = serde_json::from_str(&stdout).expect("应输出合法 JSON");
    assert_eq!(
        outcome["tracking_id"],
        serde_json::json!("dt-1"),
        "{stdout}"
    );
    assert_eq!(outcome["appended"], serde_json::json!(true), "{stdout}");
    assert_eq!(outcome["replayed"], serde_json::json!(false), "{stdout}");
    assert_eq!(outcome["version"], serde_json::json!(2), "{stdout}");
    assert!(
        outcome["link_id"]
            .as_str()
            .is_some_and(|id| id.starts_with("dl-")),
        "关系 ID 由身份派生：{stdout}"
    );

    // 写入口与读入口指向同一份事实：追加的东西必须看得见。
    let (code, stdout, stderr) = run_as(CLI_USER, &["tracking", "--db", &db, "--id", "dt-1"]);
    assert_eq!(code, 0, "stderr: {stderr}");
    assert!(stdout.contains("内部工作包：1 个"), "{stdout}");
    assert!(stdout.contains("wp-17"), "{stdout}");
    assert!(stdout.contains("版本：2"), "{stdout}");
}

/// 期望版本过期：拒绝、什么都不写、并把当前版本直接告诉操作者。
///
/// 这条用例是这个命令存在的理由。若 `--expected-version` 改成「自己读当前版本」，
/// 它会永远绿——因为读和写之间那段窗口被命令自己填平了，闸门不再有机会触发。
#[test]
fn link_refuses_a_stale_expected_version_and_names_the_current_one() {
    let path = db_path();
    seed(&path);
    seed_project_member(&path, CLI_USER, "project-1");
    let db = path.to_string_lossy().to_string();

    let host = start_host(&path);
    let (code, _, stderr) = run_as(
        CLI_USER,
        &link_args(&host, "k-1", "--work-package", "wp-17", "1"),
    );
    assert_eq!(code, 0, "第一次追加应成功，stderr: {stderr}");

    // 拿旧版本再追加另一条：版本已经变成 2，这条命令是照着 v1 的状态做的决定。
    let (code, stdout, stderr) = run_as(
        CLI_USER,
        &link_args(&host, "k-2", "--work-package", "wp-99", "1"),
    );
    assert_ne!(code, 0, "过期版本必须拒绝，实际 stdout：{stdout}");
    assert!(stdout.is_empty(), "失败不该往 stdout 写半份结果：{stdout}");
    assert!(
        stderr.contains("当前版本是 2"),
        "错误要直接给出当前版本，别让人再去猜：{stderr}"
    );
    assert!(
        stderr.contains("--expected-version 2"),
        "还要给出可照抄的下一步命令：{stderr}"
    );

    // 拒绝的那条没有留下半条写入：工作包仍是 1 个，版本仍是 2。
    let (code, stdout, stderr) = run_as(CLI_USER, &["tracking", "--db", &db, "--id", "dt-1"]);
    assert_eq!(code, 0, "stderr: {stderr}");
    assert!(stdout.contains("内部工作包：1 个"), "{stdout}");
    assert!(!stdout.contains("wp-99"), "{stdout}");
    assert!(stdout.contains("版本：2"), "{stdout}");
}

/// 同键重放：返回**首次**结果里的版本，不回今天读到的版本。
///
/// 两件事都重要：重放不该再写一次；重放也不该把「现在能做什么」混进「那条命令当时
/// 做了什么」——客户端拿今天的版本去追加，会得到冲突而不是静默覆盖，那是安全的一侧。
#[test]
fn link_replays_the_first_result_not_todays_version() {
    let path = db_path();
    seed(&path);
    seed_project_member(&path, CLI_USER, "project-1");
    let host = start_host(&path);

    let (code, _, stderr) = run_as(
        CLI_USER,
        &link_args(&host, "k-1", "--work-package", "wp-17", "1"),
    );
    assert_eq!(code, 0, "stderr: {stderr}");
    // 再追加一条，把当前版本推到 3。
    let (code, _, stderr) = run_as(
        CLI_USER,
        &link_args(&host, "k-2", "--work-package", "wp-18", "2"),
    );
    assert_eq!(code, 0, "stderr: {stderr}");

    let (code, stdout, stderr) = run_as(
        CLI_USER,
        &link_args(&host, "k-1", "--work-package", "wp-17", "1"),
    );
    assert_eq!(code, 0, "重放不是错误，stderr: {stderr}");
    let replay: serde_json::Value = serde_json::from_str(&stdout).expect("应输出合法 JSON");
    assert_eq!(replay["replayed"], serde_json::json!(true), "{stdout}");
    assert_eq!(
        replay["appended"],
        serde_json::json!(true),
        "重放回答的是「那条命令当时做了什么」：{stdout}"
    );
    assert_eq!(
        replay["version"],
        serde_json::json!(2),
        "重放不许把今天的版本塞回历史结果：{stdout}"
    );
}

/// 引用必须恰好给一个：都不给与都给，修法不同，报错也不能合成一档。
#[test]
fn link_requires_exactly_one_reference() {
    let path = db_path();
    seed(&path);
    seed_project_member(&path, CLI_USER, "project-1");

    // 引用二选一在本地就判掉：这条用例不需要宿主，也不需要先连上谁。
    let (code, stdout, stderr) = run_as(
        CLI_USER,
        &[
            "tracking",
            "link",
            "--id",
            "dt-1",
            "--key",
            "k-1",
            "--expected-version",
            "1",
        ],
    );
    assert_ne!(code, 0, "两个引用都不给必须失败，实际 stdout：{stdout}");
    assert!(
        stderr.contains("必须给一个"),
        "缺字段的提示要指向补什么：{stderr}"
    );

    let (code, stdout, stderr) = run_as(
        CLI_USER,
        &[
            "tracking",
            "link",
            "--id",
            "dt-1",
            "--key",
            "k-2",
            "--expected-version",
            "1",
            "--source",
            "ds-abc",
            "--work-package",
            "wp-17",
        ],
    );
    assert_ne!(code, 0, "两个引用都给必须失败，实际 stdout：{stdout}");
    assert!(
        stderr.contains("只能给一个"),
        "多余字段的提示要指向删什么：{stderr}"
    );
}

/// 不给期望版本就失败，并说清为什么不去替调用方读。
#[test]
fn link_refuses_to_guess_the_expected_version() {
    let path = db_path();
    seed(&path);
    seed_project_member(&path, CLI_USER, "project-1");

    // 缺期望版本同样在本地判掉：拒的理由是「不许替调用方读」，与宿主无关。
    let (code, stdout, stderr) = run_as(
        CLI_USER,
        &[
            "tracking",
            "link",
            "--id",
            "dt-1",
            "--key",
            "k-1",
            "--work-package",
            "wp-17",
        ],
    );
    assert_ne!(code, 0, "缺期望版本必须失败，实际 stdout：{stdout}");
    assert!(
        stderr.contains("不会替你读"),
        "要说明为什么不自动读，否则这看起来是个可以补的默认值：{stderr}"
    );
}

/// 按身份补目标：已有的不重建（seed 里的 `t-1` 就是 acme/prod/web），缺的才新建。
///
/// 新建的目标没有验收条件与开关状态（`acceptance=''`、`switch_state=unknown`），
/// 因此补挂一个未验收目标会让这条跟踪项的结论从「全覆盖」退回「有缺口」——
/// 这不是副作用，是事实：多一个客户目标就多一份没被证明的东西。
#[test]
fn link_creates_missing_targets_by_identity() {
    let path = db_path();
    seed(&path);
    seed_project_member(&path, CLI_USER, "project-1");
    let db = path.to_string_lossy().to_string();
    let host = start_host(&path);

    let (code, stdout, stderr) = run_as(
        CLI_USER,
        &[
            "tracking",
            "link",
            "--descriptor",
            host.descriptor(),
            "--id",
            "dt-1",
            "--key",
            "k-1",
            "--expected-version",
            "1",
            "--work-package",
            "wp-17",
            "--target",
            "acme:prod:web",
            "--target",
            "acme:staging",
            "--json",
        ],
    );
    assert_eq!(code, 0, "stderr: {stderr}");
    let outcome: serde_json::Value = serde_json::from_str(&stdout).expect("应输出合法 JSON");
    let created = outcome["created_targets"]
        .as_array()
        .expect("created_targets 是数组");
    assert_eq!(
        created.len(),
        1,
        "只有 acme:staging 是新的，acme:prod:web 按身份命中 seed 里的 t-1：{stdout}"
    );

    let (code, stdout, stderr) = run_as(CLI_USER, &["tracking", "--db", &db, "--id", "dt-1"]);
    assert_eq!(code, 0, "stderr: {stderr}");
    assert!(stdout.contains("环境 staging"), "新目标要看得见：{stdout}");
}

// ---------------------------------------------------------------------------
// 观察登记的写入口（P8 7.5.3.3）
// ---------------------------------------------------------------------------
//
// `bod tracking observe` 是第三条真实写入口。它与 `link` 的方向相反：`link` 改跟踪项的
// **关系**，要期望版本；观察只往**时间轴**追加，所以不接受版本——两件事实之间没有
// 「照着旧状态做决定」这层关系，硬加一个闸门只会让并发记录互相把对方判过期。
// 这一组用例钉的是入口语义，不是 3.1 的写入原语（后者在 store 用例里）。

fn observe_args<'a>(descriptor: &'a str, key: &'a str, kind: &'a str, at: &'a str) -> Vec<&'a str> {
    vec![
        "tracking",
        "observe",
        "--descriptor",
        descriptor,
        "--id",
        "dt-1",
        "--key",
        key,
        "--kind",
        kind,
        "--target",
        "acme:prod:web",
        "--observed-at",
        at,
        "--source-kind",
        "manual",
        "--json",
    ]
}

fn evidence_len(db: &str) -> usize {
    let (code, stdout, stderr) = run_as(
        CLI_USER,
        &["tracking", "--db", db, "--id", "dt-1", "--json"],
    );
    assert_eq!(code, 0, "读回失败，stderr: {stderr}");
    let view: serde_json::Value = serde_json::from_str(&stdout).expect("应输出合法 JSON");
    view["evidence"]
        .as_array()
        .map(|items| items.len())
        .unwrap_or(0)
}

/// 写进去、看得见、版本不动。
///
/// 「版本不动」不是省了一步，而是这条命令**不能**有期望版本的理由：版本若 +1，
/// 两个操作者同时各记一条部署，后一条会以「照着旧状态做决定」为由被拒——
/// 而两条都是事实，丢哪条都是丢证据。
#[test]
fn observe_records_a_deployment_without_bumping_the_version() {
    let path = db_path();
    seed(&path);
    seed_project_member(&path, CLI_USER, "project-1");
    let host = start_host(&path);
    let db = path.to_string_lossy().to_string();
    let desc = host.descriptor();
    let before = evidence_len(&db);

    let (code, stdout, stderr) = run_as(
        CLI_USER,
        &observe_args(desc, "k-obs-1", "deployment", "2026-11-21T12:00:00Z"),
    );
    assert_eq!(code, 0, "stderr: {stderr}");
    let outcome: serde_json::Value = serde_json::from_str(&stdout).expect("应输出合法 JSON");
    assert_eq!(outcome["recorded"], serde_json::json!(true), "{stdout}");
    assert_eq!(outcome["replayed"], serde_json::json!(false), "{stdout}");
    assert_eq!(
        outcome["version"],
        serde_json::json!(1),
        "追加事实不推进版本：{stdout}"
    );
    assert_eq!(
        outcome["authorized"],
        serde_json::json!(false),
        "写入口不产生授权：{stdout}"
    );
    let observation_id = outcome["observation_id"]
        .as_str()
        .expect("observation_id 是字符串")
        .to_string();
    assert!(observation_id.starts_with("obs-"), "{stdout}");

    // 与读入口指向同一份事实：证据时间线上多了一条，且引用就是这条观察。
    assert_eq!(evidence_len(&db), before + 1, "时间线要多一条");
    let (code, stdout, stderr) = run_as(
        CLI_USER,
        &["tracking", "--db", &db, "--id", "dt-1", "--json"],
    );
    assert_eq!(code, 0, "stderr: {stderr}");
    let view: serde_json::Value = serde_json::from_str(&stdout).expect("应输出合法 JSON");
    assert!(
        view["evidence"]
            .as_array()
            .expect("evidence 是数组")
            .iter()
            .any(|item| item["revision"] == serde_json::json!(observation_id)),
        "证据引用要是这条观察：{stdout}"
    );
}

/// 客户签收经宿主落库、幂等重放，且同键异载荷冲突。
#[test]
fn accept_records_a_customer_receipt_and_replays_idempotently() {
    let path = db_path();
    seed(&path);
    seed_project_member(&path, CLI_USER, "project-1");
    let host = start_host(&path);
    let db = path.to_string_lossy().to_string();
    let desc = host.descriptor();

    let (code, _stdout, stderr) = run_as(
        CLI_USER,
        &[
            "tracking",
            "observe",
            "--descriptor",
            desc,
            "--id",
            "dt-1",
            "--key",
            "k-obs-accept",
            "--kind",
            "deployment",
            "--target",
            "acme:prod:web",
            "--observed-at",
            "2026-11-21T12:00:00Z",
            "--artifact-revision",
            "rev-1",
            "--digest",
            "sha256:abc",
            "--source-kind",
            "manual",
        ],
    );
    assert_eq!(code, 0, "stderr: {stderr}");

    let accept = |signer: &str| {
        run_as(
            CLI_USER,
            &[
                "tracking",
                "accept",
                "--descriptor",
                desc,
                "--id",
                "dt-1",
                "--target",
                "acme:prod:web",
                "--artifact-revision",
                "rev-1",
                "--digest",
                "sha256:abc",
                "--accepted-at",
                "2026-11-21T12:05:00Z",
                "--signer",
                signer,
                "--key",
                "k-acc-1",
                "--json",
            ],
        )
    };

    let (code, stdout, stderr) = accept("customer-a");
    assert_eq!(code, 0, "stderr: {stderr}");
    let receipt: serde_json::Value = serde_json::from_str(&stdout).expect("应输出合法 JSON");
    assert_eq!(receipt["replayed"], serde_json::json!(false));
    let receipt_id = receipt["receipt"]["receipt_id"]
        .as_str()
        .expect("receipt_id")
        .to_string();

    let (code, stdout, stderr) = accept("customer-a");
    assert_eq!(code, 0, "stderr: {stderr}");
    let replay: serde_json::Value = serde_json::from_str(&stdout).expect("应输出合法 JSON");
    assert_eq!(replay["replayed"], serde_json::json!(true));
    assert_eq!(replay["receipt"]["receipt_id"], receipt_id.as_str());

    let (code, _stdout, stderr) = accept("someone-else");
    assert_ne!(code, 0, "同键异载荷必须失败");
    assert!(
        stderr.contains("IDEMPOTENCY_KEY_REUSED_WITH_OTHER_PAYLOAD"),
        "{stderr}"
    );
    let stored: i64 = rusqlite::Connection::open(&db)
        .unwrap()
        .query_row(
            "SELECT COUNT(*) FROM delivery_acceptance_receipts",
            [],
            |row| row.get(0),
        )
        .unwrap();
    assert_eq!(stored, 1, "冲突不得写第二行");
}

#[test]
fn attach_stages_bytes_and_replays_idempotently() {
    let path = db_path();
    seed(&path);
    seed_project_member(&path, CLI_USER, "project-1");
    let host = start_host(&path);
    let db = path.to_string_lossy().to_string();
    let desc = host.descriptor();
    let file = path.with_extension("log");
    std::fs::write(&file, b"hello bod\n").expect("写测试附件");

    let attach = |key: &str, file: &Path| {
        run_as(
            CLI_USER,
            &[
                "tracking",
                "attach",
                "--descriptor",
                desc,
                "--id",
                "dt-1",
                "--target",
                "acme:prod:web",
                "--file",
                file.to_str().expect("路径是 UTF-8"),
                "--file-name",
                "run.log",
                "--content-type",
                "text/plain",
                "--key",
                key,
                "--json",
            ],
        )
    };

    let (code, stdout, stderr) = attach("k-att-1", &file);
    assert_eq!(code, 0, "stderr: {stderr}");
    let first: serde_json::Value = serde_json::from_str(&stdout).expect("应输出合法 JSON");
    assert_eq!(first["replayed"], serde_json::json!(false));
    assert_eq!(first["attachment"]["size_bytes"], serde_json::json!(10));
    assert_eq!(
        first["attachment"]["file_name"],
        serde_json::json!("run.log")
    );
    let digest = first["attachment"]["content_digest"]
        .as_str()
        .expect("content_digest")
        .to_string();
    assert_eq!(digest.len(), 64, "{stdout}");
    let attachment_id = first["attachment"]["attachment_id"]
        .as_str()
        .expect("attachment_id")
        .to_string();

    let (code, stdout, stderr) = attach("k-att-1", &file);
    assert_eq!(code, 0, "stderr: {stderr}");
    let replay: serde_json::Value = serde_json::from_str(&stdout).expect("应输出合法 JSON");
    assert_eq!(replay["replayed"], serde_json::json!(true));
    assert_eq!(
        replay["attachment"]["attachment_id"],
        attachment_id.as_str()
    );

    let other = path.with_extension("other.log");
    std::fs::write(&other, b"different\n").expect("写第二个附件");
    let (code, _stdout, stderr) = attach("k-att-1", &other);
    assert_ne!(code, 0, "同键异载荷必须失败");
    assert!(
        stderr.contains("IDEMPOTENCY_KEY_REUSED_WITH_OTHER_PAYLOAD"),
        "{stderr}"
    );

    let stored: i64 = rusqlite::Connection::open(&db)
        .unwrap()
        .query_row("SELECT COUNT(*) FROM material_attachments", [], |row| {
            row.get(0)
        })
        .unwrap();
    assert_eq!(stored, 1, "冲突不得写第二行");
    let object = path
        .parent()
        .expect("parent")
        .join("cas/objects")
        .join(&digest[..2])
        .join(&digest);
    assert!(object.is_file(), "CAS 对象应已转正：{}", object.display());
    let _ = std::fs::remove_file(&file);
    let _ = std::fs::remove_file(&other);
}

#[test]
fn impact_preview_reads_work_package_targets_and_flags_unknown_scope() {
    let path = db_path();
    seed(&path);
    seed_project_member(&path, CLI_USER, "project-1");
    {
        let conn = rusqlite::Connection::open(&path).expect("打开库");
        conn.execute(
            "INSERT INTO work_package_revisions
             (revision_id, company_id, issue_uid, spec_revision, acceptance_revision, created_at)
             VALUES ('wp-rev-1', 'company-default', 'issue-1', 'spec-1', 'acc-1', '2026-12-07T00:00:00Z')",
            [],
        )
        .expect("工作包修订");
        conn.execute(
            "INSERT INTO work_package_revisions
             (revision_id, company_id, issue_uid, spec_revision, acceptance_revision, created_at)
             VALUES ('wp-rev-2', 'company-default', 'issue-1', 'spec-2', 'acc-2', '2026-12-07T00:00:00Z')",
            [],
        )
        .expect("第二个工作包修订");
        conn.execute(
            "INSERT INTO delivery_tracking_work_packages
             (company_id, tracking_id, work_package_revision, linked_by, linked_at_ms)
             VALUES ('company-default', 'dt-1', 'wp-rev-1', 'alice', 1)",
            [],
        )
        .expect("工作包关联");
    }
    let host = start_host(&path);
    let (code, stdout, stderr) = run_as(
        CLI_USER,
        &[
            "impact",
            "preview",
            "--descriptor",
            host.descriptor(),
            "--project",
            "project-1",
            "--revision",
            "wp-rev-1",
            "--json",
        ],
    );
    assert_eq!(code, 0, "stderr: {stderr}");
    let preview: serde_json::Value = serde_json::from_str(&stdout).expect("合法 JSON");
    assert_eq!(preview["issue_uid"], serde_json::json!("issue-1"));
    assert_eq!(preview["affected_targets"].as_array().unwrap().len(), 1);
    assert_eq!(
        preview["affected_targets"][0]["target"]["customer_id"],
        serde_json::json!("acme")
    );
    assert!(
        preview["unknowns"]
            .as_array()
            .unwrap()
            .iter()
            .any(|item| item.as_str().unwrap_or("").contains("依赖边")),
        "{stdout}"
    );

    let (code, stdout, stderr) = run_as(
        CLI_USER,
        &[
            "impact",
            "edge",
            "--descriptor",
            host.descriptor(),
            "--project",
            "project-1",
            "--from",
            "wp-rev-1",
            "--to",
            "wp-rev-2",
            "--kind",
            "implements",
            "--basis",
            "工作包依赖",
            "--json",
        ],
    );
    assert_eq!(code, 0, "stderr: {stderr}");
    let edge: serde_json::Value = serde_json::from_str(&stdout).expect("合法 JSON");
    assert_eq!(edge["replayed"], serde_json::json!(false));

    let (code, stdout, stderr) = run_as(
        CLI_USER,
        &[
            "impact",
            "preview",
            "--descriptor",
            host.descriptor(),
            "--project",
            "project-1",
            "--revision",
            "wp-rev-2",
            "--compare-to",
            "wp-rev-1",
            "--json",
        ],
    );
    assert_eq!(code, 0, "stderr: {stderr}");
    let preview: serde_json::Value = serde_json::from_str(&stdout).expect("合法 JSON");
    assert_eq!(
        preview["affected_targets"][0]["status"],
        serde_json::json!("certain"),
        "{stdout}"
    );
    assert_eq!(
        preview["revision_diff"]["spec_changed"],
        serde_json::json!(true),
        "{stdout}"
    );
}

#[test]
fn retention_sweep_dry_run_lists_and_apply_deletes_due_material() {
    let path = db_path();
    seed(&path);
    seed_project_member(&path, CLI_USER, "project-1");
    {
        let conn = rusqlite::Connection::open(&path).expect("打开库");
        conn.execute(
            "INSERT INTO materials (material_id, company_id, project_id, customer_id, storage_ref, retain_until_ms, state, created_at_ms)
             VALUES ('mat-sweep', 'company-default', 'project-1', '', 'sha256:sweep', 1, 'present', 1)",
            [],
        )
        .expect("插入到期材料");
    }
    let host = start_host(&path);
    let desc = host.descriptor();
    let record = path.with_extension("sweep.jsonl");

    let (code, stdout, stderr) = run_as(
        CLI_USER,
        &[
            "retention",
            "sweep",
            "--descriptor",
            desc,
            "--record",
            record.to_str().unwrap(),
            "--json",
        ],
    );
    assert_eq!(code, 0, "stderr: {stderr}");
    assert!(stdout.contains("mat-sweep"), "{stdout}");
    let plan: serde_json::Value = serde_json::from_str(&stdout).expect("合法 JSON");
    let digest = plan["plan_digest"].as_str().expect("计划摘要").to_string();
    let conn = rusqlite::Connection::open(&path).unwrap();
    let state: String = conn
        .query_row(
            "SELECT state FROM materials WHERE material_id = 'mat-sweep'",
            [],
            |row| row.get(0),
        )
        .unwrap();
    assert_eq!(state, "present", "dry-run 不得删除");

    let (code, _stdout, stderr) = run_as(
        CLI_USER,
        &[
            "retention",
            "sweep",
            "--descriptor",
            desc,
            "--apply",
            "--json",
        ],
    );
    assert_ne!(code, 0, "缺 confirm 必须失败");
    assert!(stderr.contains("--confirm"), "{stderr}");
    let state: String = conn
        .query_row(
            "SELECT state FROM materials WHERE material_id = 'mat-sweep'",
            [],
            |row| row.get(0),
        )
        .unwrap();
    assert_eq!(state, "present");

    let wrong = "0".repeat(64);
    let (code, _stdout, stderr) = run_as(
        CLI_USER,
        &[
            "retention",
            "sweep",
            "--descriptor",
            desc,
            "--apply",
            "--confirm",
            &wrong,
            "--json",
        ],
    );
    assert_ne!(code, 0, "错摘要必须失败");
    assert!(stderr.contains("确认摘要不匹配"), "{stderr}");
    let state: String = conn
        .query_row(
            "SELECT state FROM materials WHERE material_id = 'mat-sweep'",
            [],
            |row| row.get(0),
        )
        .unwrap();
    assert_eq!(state, "present");

    let (code, stdout, stderr) = run_as(
        CLI_USER,
        &[
            "retention",
            "sweep",
            "--descriptor",
            desc,
            "--apply",
            "--confirm",
            &digest,
            "--record",
            record.to_str().unwrap(),
            "--json",
        ],
    );
    assert_eq!(code, 0, "stderr: {stderr}");
    assert!(stdout.contains("\"deleted\":1"), "{stdout}");
    let state: String = conn
        .query_row(
            "SELECT state FROM materials WHERE material_id = 'mat-sweep'",
            [],
            |row| row.get(0),
        )
        .unwrap();
    assert_eq!(state, "deleted");
    let lines: Vec<String> = std::fs::read_to_string(&record)
        .expect("运行记录")
        .lines()
        .map(str::to_string)
        .collect();
    assert_eq!(lines.len(), 2, "dry-run 与 apply 各一行：{lines:?}");
    assert!(lines[0].contains("\"applied\":false"));
    assert!(lines[1].contains("\"deleted\":1"));
    let _ = std::fs::remove_file(record);
}

#[test]
fn retention_runs_reports_skipped_and_malformed_lines() {
    let path = db_path().with_extension("runs.jsonl");
    let digest = "a".repeat(64);
    let lines = [
        serde_json::json!({"at_ms": 1, "applied": false, "plan_digest": digest, "deleted": 0, "skipped": 0}),
        serde_json::json!({"at_ms": 2, "applied": true, "plan_digest": digest, "deleted": 1, "skipped": 1}),
    ];
    let mut text = String::new();
    for line in lines {
        text.push_str(&serde_json::to_string(&line).unwrap());
        text.push('\n');
    }
    text.push_str("{not-json}\n");
    std::fs::write(&path, text).expect("写运行记录");

    let (code, stdout, stderr) = run_as(
        CLI_USER,
        &[
            "retention",
            "runs",
            "--record",
            path.to_str().unwrap(),
            "--json",
        ],
    );
    assert_eq!(code, 0, "stderr: {stderr}");
    let report: serde_json::Value = serde_json::from_str(&stdout).expect("合法 JSON");
    let anomalies = report["anomalies"].as_array().expect("anomalies 数组");
    assert!(anomalies.len() >= 2, "{stdout}");

    let (code, _stdout, stderr) = run_as(
        CLI_USER,
        &[
            "retention",
            "runs",
            "--record",
            path.to_str().unwrap(),
            "--fail-on-anomaly",
        ],
    );
    assert_ne!(code, 0, "有异常时应非零退出");
    assert!(stderr.contains("异常"), "{stderr}");
    let _ = std::fs::remove_file(path);
}

#[test]
fn retention_rotate_keeps_recent_lines_and_refuses_to_overwrite_archive() {
    let path = db_path().with_extension("rotate.jsonl");
    let archive = path.with_file_name(format!("{}.1", path.file_name().unwrap().to_str().unwrap()));
    let mut text = String::new();
    for index in 0..5 {
        text.push_str(&format!("{{\"line\":{index}}}\n"));
    }
    std::fs::write(&path, text).expect("写记录");

    let (code, stdout, stderr) = run_as(
        CLI_USER,
        &[
            "retention",
            "rotate",
            "--record",
            path.to_str().unwrap(),
            "--keep",
            "2",
        ],
    );
    assert_eq!(code, 0, "stderr: {stderr}");
    assert!(stdout.contains("3 行移入"), "{stdout}");
    assert_eq!(std::fs::read_to_string(&path).unwrap().lines().count(), 2);
    assert_eq!(
        std::fs::read_to_string(&archive).unwrap().lines().count(),
        3
    );

    // 再添一行后 keep=1：已有 .1，必须拒绝覆盖。
    let mut more = std::fs::read_to_string(&path).unwrap();
    more.push_str("{\"line\":9}\n");
    std::fs::write(&path, more).unwrap();
    let (code, _stdout, stderr) = run_as(
        CLI_USER,
        &[
            "retention",
            "rotate",
            "--record",
            path.to_str().unwrap(),
            "--keep",
            "1",
        ],
    );
    assert_ne!(code, 0, "已有归档时应拒绝");
    assert!(stderr.contains("已存在"), "{stderr}");
    let _ = std::fs::remove_file(path);
    let _ = std::fs::remove_file(archive);
}

/// 内容语义独立于来源渠道：manual 也可以证明测试结果；缺省不推断。
#[test]
fn observe_records_content_kind_independently_of_source_kind() {
    let path = db_path();
    seed(&path);
    seed_project_member(&path, CLI_USER, "project-1");
    let host = start_host(&path);
    let db = path.to_string_lossy().to_string();
    let desc = host.descriptor();

    let mut args = observe_args(desc, "k-obs-content", "deployment", "2026-11-21T12:00:00Z");
    args.extend(["--content-kind", "test-result"]);
    let (code, stdout, stderr) = run_as(CLI_USER, &args);
    assert_eq!(code, 0, "stderr: {stderr}");
    let outcome: serde_json::Value = serde_json::from_str(&stdout).expect("应输出合法 JSON");
    let observation_id = outcome["observation_id"].as_str().expect("observation_id");

    let (code, stdout, stderr) = run_as(
        CLI_USER,
        &["tracking", "--db", &db, "--id", "dt-1", "--json"],
    );
    assert_eq!(code, 0, "stderr: {stderr}");
    let view: serde_json::Value = serde_json::from_str(&stdout).expect("应输出合法 JSON");
    let stamp = view["evidence"]
        .as_array()
        .expect("evidence 是数组")
        .iter()
        .find(|item| item["revision"] == serde_json::json!(observation_id))
        .expect("应能找到刚写入的证据");
    assert_eq!(stamp["source"], "manual");
    assert_eq!(stamp["content_kind"], "test-result");

    let (code, _stdout, stderr) = run_as(
        CLI_USER,
        &observe_args(
            desc,
            "k-obs-unclassified",
            "deployment",
            "2026-11-21T12:01:00Z",
        ),
    );
    assert_eq!(code, 0, "stderr: {stderr}");
    let (code, stdout, stderr) = run_as(
        CLI_USER,
        &["tracking", "--db", &db, "--id", "dt-1", "--json"],
    );
    assert_eq!(code, 0, "stderr: {stderr}");
    let view: serde_json::Value = serde_json::from_str(&stdout).expect("应输出合法 JSON");
    let unclassified = view["evidence"]
        .as_array()
        .expect("evidence 是数组")
        .iter()
        .find(|item| item["revision"] == "k-obs-unclassified");
    // 证据 revision 是观察 ID，不是幂等键；按 source/时间找第二条。
    let unclassified = unclassified.or_else(|| {
        view["evidence"]
            .as_array()
            .expect("evidence 是数组")
            .iter()
            .find(|item| item["source"] == "manual" && item.get("content_kind").is_none())
    });
    assert!(
        unclassified.is_some(),
        "缺省 content_kind 不应被推断出来：{stdout}"
    );
}

/// 缺 `--observed-at` 就失败，并说清为什么不替人填「现在」。
///
/// 这条是这条命令与 `import` / `link` 最大的不同：那两条的时间由入口取当前时刻就够了，
/// 观察的时间是**来源时间**。默认取现在会让晚到的补录把旧事件记成今天，
/// 而且不会报错——所以必须在入口就把「没写」与「写了」分开。
#[test]
fn observe_requires_the_business_time() {
    let path = db_path();
    seed(&path);

    let (code, stdout, stderr) = run_as(
        CLI_USER,
        &[
            "tracking",
            "observe",
            "--id",
            "dt-1",
            "--key",
            "k-obs-1",
            "--kind",
            "deployment",
            "--target",
            "acme:prod:web",
            "--source-kind",
            "manual",
        ],
    );
    assert_ne!(code, 0, "缺业务时间必须失败，实际 stdout：{stdout}");
    assert!(stdout.is_empty(), "失败不该往 stdout 写半份结果：{stdout}");
    assert!(
        stderr.contains("晚到的补录"),
        "要说明为什么不默认取现在：{stderr}"
    );
}

/// 时间不是 RFC 3339：拒绝，不猜。
#[test]
fn observe_refuses_a_time_it_cannot_read() {
    let path = db_path();
    seed(&path);

    let (code, stdout, stderr) = run_as(
        CLI_USER,
        &[
            "tracking",
            "observe",
            "--id",
            "dt-1",
            "--key",
            "k-obs-1",
            "--kind",
            "deployment",
            "--target",
            "acme:prod:web",
            "--observed-at",
            "2026-11-21 12:00",
            "--source-kind",
            "manual",
        ],
    );
    assert_ne!(code, 0, "坏时间必须失败，实际 stdout：{stdout}");
    assert!(stderr.contains("RFC 3339"), "错误要指向正确形态：{stderr}");
    assert!(
        stderr.contains("OBSERVATION_MALFORMED_TIME"),
        "稳定错误码要带出来：{stderr}"
    );
}

/// 声称连接器却给不出来源修订：拒绝，并把两条正当出路都写出来。
///
/// 不拦的话 `connector` 就只是一个谁都能写的词，「连接器观察」与「人眼看到后
/// 自称连接器」在库里长得一模一样，而证据等级正是按 `source_kind` 投影的。
#[test]
fn observe_refuses_a_connector_claim_without_a_source_revision() {
    let path = db_path();
    seed(&path);
    seed_project_member(&path, CLI_USER, "project-1");
    let host = start_host(&path);
    let db = path.to_string_lossy().to_string();
    let desc = host.descriptor();
    let before = evidence_len(&db);

    let (code, stdout, stderr) = run_as(
        CLI_USER,
        &[
            "tracking",
            "observe",
            "--descriptor",
            desc,
            "--id",
            "dt-1",
            "--key",
            "k-obs-1",
            "--kind",
            "deployment",
            "--target",
            "acme:prod:web",
            "--observed-at",
            "2026-11-21T12:00:00Z",
        ],
    );
    assert_ne!(code, 0, "缺来源修订必须失败，实际 stdout：{stdout}");
    assert!(
        stderr.contains("OBSERVATION_CONNECTOR_WITHOUT_SOURCE"),
        "稳定错误码要带出来：{stderr}"
    );
    assert!(
        stderr.contains("--source-revision") && stderr.contains("--source-kind manual"),
        "两条正当出路都要写出来，否则只剩「换个词蒙过去」：{stderr}"
    );
    assert_eq!(evidence_len(&db), before, "被拒的命令不写时间线");
}

/// 目标没挂到跟踪项上：拒绝，并给出可照抄的 `link` 命令。
///
/// 观察不建目标。凭一条可能打错客户名的观察建出客户记录，会把一次笔误变成
/// 一份对外承诺——而承诺一旦在库里，覆盖结论就会去追一个不存在的客户。
#[test]
fn observe_refuses_an_unlinked_target_and_names_the_fix() {
    let path = db_path();
    seed(&path);
    seed_project_member(&path, CLI_USER, "project-1");
    let host = start_host(&path);
    let desc = host.descriptor();

    let (code, stdout, stderr) = run_as(
        CLI_USER,
        &[
            "tracking",
            "observe",
            "--descriptor",
            desc,
            "--id",
            "dt-1",
            "--key",
            "k-obs-1",
            "--kind",
            "deployment",
            "--target",
            "acme:staging",
            "--observed-at",
            "2026-11-21T12:00:00Z",
            "--source-kind",
            "manual",
        ],
    );
    assert_ne!(code, 0, "未挂目标必须失败，实际 stdout：{stdout}");
    assert!(
        stderr.contains("DELIVERY_TARGET_NOT_IN_TRACKING"),
        "稳定错误码要带出来：{stderr}"
    );
    assert!(
        stderr.contains("bod tracking link") && stderr.contains("acme:staging"),
        "下一步命令要可照抄，且带上操作者刚给的目标：{stderr}"
    );
}

/// 一条事实落在多个目标上：拒绝，要求分条登记。
///
/// 允许一条命令写多个目标会让「按目标各有一份证据」失效：一条打错的目标会被
/// 同一条事实顺带覆盖，而判定是按目标做的。
#[test]
fn observe_takes_exactly_one_target() {
    let path = db_path();
    seed(&path);

    let (code, stdout, stderr) = run_as(
        CLI_USER,
        &[
            "tracking",
            "observe",
            "--id",
            "dt-1",
            "--key",
            "k-obs-1",
            "--kind",
            "deployment",
            "--target",
            "acme:prod:web",
            "--target",
            "acme:prod",
            "--observed-at",
            "2026-11-21T12:00:00Z",
            "--source-kind",
            "manual",
        ],
    );
    assert_ne!(code, 0, "两个目标必须失败，实际 stdout：{stdout}");
    assert!(
        stderr.contains("恰好一个"),
        "提示要指向「分条登记」：{stderr}"
    );
}

/// 人工补证缺备注：由写入原语拒绝，入口只负责把下一步说清。
#[test]
fn observe_manual_evidence_needs_a_note() {
    let path = db_path();
    seed(&path);
    seed_project_member(&path, CLI_USER, "project-1");
    let host = start_host(&path);
    let db = path.to_string_lossy().to_string();
    let desc = host.descriptor();
    let before = evidence_len(&db);

    let (code, stdout, stderr) = run_as(
        CLI_USER,
        &observe_args(desc, "k-obs-1", "manual-evidence", "2026-11-21T12:00:00Z"),
    );
    assert_ne!(code, 0, "空备注必须失败，实际 stdout：{stdout}");
    assert!(
        stderr.contains("DELIVERY_MANUAL_EVIDENCE_WITHOUT_NOTE"),
        "错误码来自写入原语，不是入口另编一个：{stderr}"
    );
    assert!(stderr.contains("--note"), "要指向补什么：{stderr}");
    assert_eq!(evidence_len(&db), before, "被拒的补证不写时间线");
}

/// 同键重放：不重复写时间线。
#[test]
fn observe_replays_without_duplicating_the_timeline() {
    let path = db_path();
    seed(&path);
    seed_project_member(&path, CLI_USER, "project-1");
    let host = start_host(&path);
    let db = path.to_string_lossy().to_string();
    let desc = host.descriptor();
    let args = observe_args(desc, "k-obs-1", "rollback", "2026-11-21T13:00:00Z");

    let (code, stdout, stderr) = run_as(CLI_USER, &args);
    assert_eq!(code, 0, "stderr: {stderr}");
    let first: serde_json::Value = serde_json::from_str(&stdout).expect("应输出合法 JSON");
    let after_first = evidence_len(&db);

    let (code, stdout, stderr) = run_as(CLI_USER, &args);
    assert_eq!(code, 0, "重放不是错误，stderr: {stderr}");
    let replay: serde_json::Value = serde_json::from_str(&stdout).expect("应输出合法 JSON");
    assert_eq!(replay["replayed"], serde_json::json!(true), "{stdout}");
    assert_eq!(
        replay["observation_id"], first["observation_id"],
        "重放回答的是「那条命令当时写了什么」：{stdout}"
    );
    assert_eq!(evidence_len(&db), after_first, "重放不新增时间线");

    // 换一个键、同样的内容：同一事实，仍然只有一行（连接器轮询是常态）。
    let (code, stdout, stderr) = run_as(
        CLI_USER,
        &observe_args(desc, "k-obs-2", "rollback", "2026-11-21T13:00:00Z"),
    );
    assert_eq!(code, 0, "重复上报不是错误，stderr: {stderr}");
    let repeated: serde_json::Value = serde_json::from_str(&stdout).expect("应输出合法 JSON");
    assert_eq!(repeated["recorded"], serde_json::json!(false), "{stdout}");
    assert_eq!(evidence_len(&db), after_first, "重复上报不刷屏时间线");
}

// ---------------------------------------------------------------------------
// 草稿装配的写入口（P8 7.5.3.4）
// ---------------------------------------------------------------------------
//
// 这一组用例钉的是「保存草稿」这件事的边界：证据修订由事实派生、结论不被起草改动、
// 库里多一行草稿但没有任何出站意图。发送（7.5.3.5）是另一个命令，不在这里。

fn draft_args<'a>(host: &'a Host, key: &'a str, text: &'a str) -> Vec<&'a str> {
    vec![
        "tracking",
        "draft",
        "--descriptor",
        host.descriptor(),
        "--id",
        "dt-1",
        "--key",
        key,
        "--purpose",
        "fixed-notice",
        "--target",
        "acme:prod:web",
        "--recipient",
        "ops@acme",
        "--text",
        text,
        "--json",
    ]
}

/// 只有跟踪项与目标、没有任何观察的库：用来钉住「无证据不能起草」。
/// 不通过 DELETE 造这个状态——观察表是追加式的，触发器会拒绝删除。
fn seed_without_evidence(path: &Path) {
    let mut store = SqliteStore::open(path, &BodConfig::default()).expect("应可建库");
    let uow = store.transaction().expect("开启事务");
    uow.insert_delivery_tracking(&TrackingRow {
        tracking_id: "dt-1".to_string(),
        company_id: "company-default".to_string(),
        project_id: "project-1".to_string(),
        title: "客户 A 登录失败".to_string(),
        requirement: "登录偶发 500".to_string(),
        owner_id: "alice".to_string(),
        state: TrackingState::Open,
        issue_uid: None,
        run_uid: None,
        attempt_id: None,
        resource_version: 1,
        created_at_ms: 1,
        updated_at_ms: 1,
    })
    .expect("跟踪项应可写入");
    uow.insert_delivery_target(&TargetRow {
        target_id: "t-1".to_string(),
        company_id: "company-default".to_string(),
        tracking_id: "dt-1".to_string(),
        customer_id: "acme".to_string(),
        environment: "prod".to_string(),
        deployment_unit: "web".to_string(),
        acceptance: "冒烟通过".to_string(),
        switch_state: SwitchState::Synced,
        population_known: true,
        created_at_ms: 1,
        updated_at_ms: 1,
    })
    .expect("目标应可写入");
    uow.commit().expect("提交事务");
}

fn table_count(path: &Path, table: &str) -> i64 {
    let conn = rusqlite::Connection::open(path).expect("应能打开库");
    conn.query_row(&format!("SELECT COUNT(*) FROM {table}"), [], |row| {
        row.get(0)
    })
    .expect("应能计数")
}

/// 草稿落库，但不产生一项出站；版本不动，覆盖结论也不被起草动作改动。
#[test]
fn draft_saves_without_outbound_and_uses_the_current_evidence_revision() {
    let path = db_path();
    seed(&path);
    seed_project_member(&path, CLI_USER, "project-1");
    let db = path.to_string_lossy().to_string();

    let host = start_host(&path);
    let before = run_as(
        CLI_USER,
        &["tracking", "--db", &db, "--id", "dt-1", "--json"],
    );
    assert_eq!(before.0, 0, "读回失败，stderr: {}", before.2);
    let view: serde_json::Value = serde_json::from_str(&before.1).expect("应输出合法 JSON");
    let verdict_before = view["targets"][0]["verdict"].clone();

    let (code, stdout, stderr) = run_as(CLI_USER, &draft_args(&host, "k-draft-1", "人工正文"));
    assert_eq!(code, 0, "stderr: {stderr}");
    let draft: serde_json::Value = serde_json::from_str(&stdout).expect("应输出合法 JSON");
    assert!(
        draft["draft_id"]
            .as_str()
            .is_some_and(|id| id.starts_with("draft-")),
        "{stdout}"
    );
    assert_eq!(draft["evidence_revision"], serde_json::json!("o-1"));
    assert_eq!(draft["version"], serde_json::json!(1), "草稿不推进版本");
    assert_eq!(draft["status"], serde_json::json!("draft"));
    assert_eq!(table_count(&path, "delivery_drafts"), 1);
    assert_eq!(
        table_count(&path, "outbox_deliveries"),
        0,
        "保存草稿不得产生出站意图"
    );
    assert_eq!(table_count(&path, "audit_events"), 1, "起草应留一条审计");

    let after = run_as(
        CLI_USER,
        &["tracking", "--db", &db, "--id", "dt-1", "--json"],
    );
    assert_eq!(after.0, 0, "stderr: {}", after.2);
    let after: serde_json::Value = serde_json::from_str(&after.1).expect("应输出合法 JSON");
    assert_eq!(
        after["targets"][0]["verdict"], verdict_before,
        "起草不改判定"
    );
}

/// 空正文走规则摘要：结论来自已有的判定函数，不是模型即兴写的。
#[test]
fn draft_without_text_uses_the_rule_summary() {
    let path = db_path();
    seed(&path);
    seed_project_member(&path, CLI_USER, "project-1");
    let host = start_host(&path);

    let (code, stdout, stderr) = run_as(CLI_USER, &draft_args(&host, "k-draft-2", ""));
    assert_eq!(code, 0, "stderr: {stderr}");
    let draft: serde_json::Value = serde_json::from_str(&stdout).expect("应输出合法 JSON");
    let summary = draft["summary"].as_str().expect("摘要应是字符串");
    assert!(summary.contains("结论"), "摘要应带结论: {summary}");
    assert!(summary.contains("o-1"), "摘要应列出依据修订: {summary}");
    assert!(summary.contains("已知缺口"), "缺口必须显式列出: {summary}");
}

/// 同键重放返回首次结果；换键同内容也只落一行。
#[test]
fn draft_replays_and_dedups_by_content() {
    let path = db_path();
    seed(&path);
    seed_project_member(&path, CLI_USER, "project-1");
    let host = start_host(&path);

    let args = draft_args(&host, "k-draft-replay", "同一份正文");
    let (code, stdout, stderr) = run_as(CLI_USER, &args);
    assert_eq!(code, 0, "stderr: {stderr}");
    let first: serde_json::Value = serde_json::from_str(&stdout).expect("应输出合法 JSON");

    let (code, stdout, stderr) = run_as(CLI_USER, &args);
    assert_eq!(code, 0, "重放不是错误，stderr: {stderr}");
    let replay: serde_json::Value = serde_json::from_str(&stdout).expect("应输出合法 JSON");
    assert_eq!(replay["replayed"], serde_json::json!(true), "{stdout}");
    assert_eq!(
        replay["created_at"], first["created_at"],
        "重放返回当时结果"
    );

    let other_key_args = draft_args(&host, "k-draft-other", "同一份正文");
    let (code, stdout, stderr) = run_as(CLI_USER, &other_key_args);
    assert_eq!(code, 0, "stderr: {stderr}");
    let repeated: serde_json::Value = serde_json::from_str(&stdout).expect("应输出合法 JSON");
    assert_eq!(repeated["recorded"], serde_json::json!(false), "{stdout}");
    assert_eq!(table_count(&path, "delivery_drafts"), 1);
}

/// 目标还没有证据：拒绝并给可照抄的 observe 命令，而不是替调用方假设「今天算证据」。
#[test]
fn draft_refuses_a_target_without_evidence_and_names_the_fix() {
    let path = db_path();
    seed_without_evidence(&path);
    seed_project_member(&path, CLI_USER, "project-1");
    let host = start_host(&path);

    let (code, _stdout, stderr) = run_as(CLI_USER, &draft_args(&host, "k-draft-no-evidence", ""));
    assert_ne!(code, 0, "没有证据必须拒绝");
    assert!(stderr.contains("DRAFT_NO_EVIDENCE"), "stderr: {stderr}");
    assert!(
        stderr.contains("bod tracking observe"),
        "要给出下一步: {stderr}"
    );
    assert_eq!(table_count(&path, "delivery_drafts"), 0);
}

/// 目标没挂到跟踪项：拒绝并给 link 命令，不凭一份草稿建客户记录。
#[test]
fn draft_refuses_an_unlinked_target_and_names_the_fix() {
    let path = db_path();
    seed(&path);
    seed_project_member(&path, CLI_USER, "project-1");
    let host = start_host(&path);
    let mut args = draft_args(&host, "k-draft-unlinked", "");
    let pos = args
        .iter()
        .position(|item| *item == "acme:prod:web")
        .expect("目标参数应在");
    args[pos] = "other:prod:web";

    let (code, _stdout, stderr) = run_as(CLI_USER, &args);
    assert_ne!(code, 0, "未挂目标必须拒绝");
    assert!(
        stderr.contains("DELIVERY_TARGET_NOT_IN_TRACKING"),
        "stderr: {stderr}"
    );
    assert!(
        stderr.contains("bod tracking link"),
        "要给出下一步: {stderr}"
    );
}

/// 收件范围空、自报主体、多个目标：三条入口约束各自独立。
#[test]
fn draft_refuses_empty_recipients_self_reported_subject_and_multiple_targets() {
    let path = db_path();
    seed(&path);
    seed_project_member(&path, CLI_USER, "project-1");
    let host = start_host(&path);

    let mut no_recipient = draft_args(&host, "k-draft-no-recipient", "");
    let pos = no_recipient
        .iter()
        .position(|item| *item == "--recipient")
        .expect("参数应在");
    no_recipient.drain(pos..pos + 2);
    let (code, _stdout, stderr) = run_as(CLI_USER, &no_recipient);
    assert_ne!(code, 0);
    assert!(
        stderr.contains("DRAFT_RECIPIENT_REQUIRED"),
        "stderr: {stderr}"
    );

    let mut self_reported = draft_args(&host, "k-draft-self", "");
    self_reported.extend_from_slice(&["--as", "someone-else"]);
    let (code, _stdout, stderr) = run_as(CLI_USER, &self_reported);
    assert_ne!(code, 0);
    assert!(stderr.contains("不接受 --as"), "stderr: {stderr}");

    let mut two_targets = draft_args(&host, "k-draft-two", "");
    two_targets.extend_from_slice(&["--target", "acme:prod:api"]);
    let (code, _stdout, stderr) = run_as(CLI_USER, &two_targets);
    assert_ne!(code, 0);
    assert!(stderr.contains("恰好一个"), "stderr: {stderr}");
}

/// 重新保存改过的正文：draft_id 不变、revision +1，send 才能回传已审那一版。
#[test]
fn draft_edit_bumps_revision_on_the_same_draft_id() {
    let path = db_path();
    seed(&path);
    seed_project_member(&path, CLI_USER, "project-1");
    let host = start_host(&path);

    let (code, stdout, stderr) = run_as(CLI_USER, &draft_args(&host, "k-draft-r1", "第一版"));
    assert_eq!(code, 0, "stderr: {stderr}");
    let first: serde_json::Value = serde_json::from_str(&stdout).expect("应输出合法 JSON");

    let (code, stdout, stderr) = run_as(CLI_USER, &draft_args(&host, "k-draft-r2", "第二版"));
    assert_eq!(code, 0, "stderr: {stderr}");
    let edited: serde_json::Value = serde_json::from_str(&stdout).expect("应输出合法 JSON");

    assert_eq!(edited["draft_id"], first["draft_id"]);
    assert_eq!(edited["revision"], serde_json::json!(2));
    assert_eq!(table_count(&path, "delivery_drafts"), 1);
}

// ---------------------------------------------------------------------------
// 发送的三条入口（P8 7.5.3.5）
// ---------------------------------------------------------------------------
//
// 这一组只测生产入口上的语义：`send` 登记意图但不外发、`send-check` 是出站重验点、
// `send-reconcile` 只登记对账不写送达。库层不变量在 store::tests::send 里。

fn seed_release_operator(path: &Path) {
    let conn = rusqlite::Connection::open(path).expect("应能打开库");
    conn.execute(
        "INSERT INTO release_operators \
            (company_id, principal_id, revision, active, updated_at_ms) \
         VALUES ('company-default', ?1, 1, 1, 1)",
        rusqlite::params![CLI_USER],
    )
    .expect("发布操作人应可登记");
}

fn create_draft_via_cli(host: &Host, key: &str, text: &str) -> (String, u64, String) {
    let (code, stdout, stderr) = run_as(CLI_USER, &draft_args(host, key, text));
    assert_eq!(code, 0, "stderr: {stderr}");
    let draft: serde_json::Value = serde_json::from_str(&stdout).expect("应输出合法 JSON");
    (
        draft["draft_id"]
            .as_str()
            .expect("应有 draft_id")
            .to_string(),
        draft["revision"].as_u64().expect("应有 revision"),
        draft["evidence_revision"]
            .as_str()
            .expect("应有证据修订")
            .to_string(),
    )
}

fn send_args<'a>(
    host: &'a Host,
    key: &'a str,
    draft_id: &'a str,
    revision: u64,
    evidence: &'a str,
) -> Vec<&'a str> {
    vec![
        "tracking",
        "send",
        "--descriptor",
        host.descriptor(),
        "--id",
        "dt-1",
        "--draft",
        draft_id,
        "--key",
        key,
        "--text-revision",
        Box::leak(revision.to_string().into_boxed_str()),
        "--evidence-revision",
        evidence,
        "--target-channel",
        "channel-acme",
        "--json",
    ]
}

fn sql_text(path: &Path, query: &str) -> String {
    let conn = rusqlite::Connection::open(path).expect("应能打开库");
    conn.query_row(query, [], |row| row.get(0))
        .expect("应能读到状态")
}

fn append_rollback(path: &Path) {
    let mut store = SqliteStore::open(path, &BodConfig::default()).expect("应能打开库");
    let uow = store.transaction().expect("开启事务");
    uow.append_delivery_observation(&ObservationRow {
        observation_id: "o-2".to_string(),
        company_id: "company-default".to_string(),
        tracking_id: "dt-1".to_string(),
        target_id: "t-1".to_string(),
        kind: ObservationKind::Rollback,
        content_kind: None,
        source_kind: "connector",
        source_ref: "acme/web#319".to_string(),
        source_revision_id: None,
        artifact_revision: None,
        digest: String::new(),
        revision: "rollback-2026-11-23".to_string(),
        note: "回滚到上一版".to_string(),
        actor_id: "ci".to_string(),
        authorized: false,
        observed_at: "2026-11-23T12:00:00Z".to_string(),
        observed_at_ms: 1_763_875_200_000,
        recorded_at_ms: 1_763_875_200_500,
    })
    .expect("回滚观察应可追加");
    uow.commit().expect("提交事务");
}

/// 受理成功只表示意图已登记：outbox 是 prepared，送达状态恒为 unknown。
#[test]
fn send_registers_an_intent_without_external_effect() {
    let path = db_path();
    seed(&path);
    seed_project_member(&path, CLI_USER, "project-1");
    seed_release_operator(&path);
    let host = start_host(&path);
    let (draft, revision, evidence) = create_draft_via_cli(&host, "k-send-draft-1", "人工正文");

    let (code, stdout, stderr) = run_as(
        CLI_USER,
        &send_args(&host, "k-send-1", &draft, revision, &evidence),
    );
    assert_eq!(code, 0, "stderr: {stderr}");
    let sent: serde_json::Value = serde_json::from_str(&stdout).expect("应输出合法 JSON");
    assert!(
        sent["send_intent_id"]
            .as_str()
            .is_some_and(|id| id.starts_with("send-")),
        "{stdout}"
    );
    assert_eq!(sent["registered"], serde_json::json!(true));
    assert_eq!(sent["delivery_status"], serde_json::json!("unknown"));
    assert_eq!(sent["status"], serde_json::json!("prepared"));
    assert_eq!(sent["text_revision"], serde_json::json!(revision));
    assert_eq!(table_count(&path, "delivery_send_intents"), 1);
    assert_eq!(table_count(&path, "outbox_deliveries"), 1);
    assert_eq!(
        sql_text(&path, "SELECT status FROM outbox_deliveries"),
        "prepared"
    );
    assert_eq!(
        sql_text(&path, "SELECT status FROM delivery_drafts"),
        "draft"
    );
    assert_eq!(
        table_count(&path, "audit_events"),
        2,
        "起草与受理各一条审计"
    );
}

/// 同一键重放返回首次意图，不产生第二个 outbox 行。
#[test]
fn send_replay_returns_the_first_intent() {
    let path = db_path();
    seed(&path);
    seed_project_member(&path, CLI_USER, "project-1");
    seed_release_operator(&path);
    let host = start_host(&path);
    let (draft, revision, evidence) = create_draft_via_cli(&host, "k-send-draft-2", "人工正文");
    let args = send_args(&host, "k-send-replay", &draft, revision, &evidence);

    let (code, stdout, stderr) = run_as(CLI_USER, &args);
    assert_eq!(code, 0, "stderr: {stderr}");
    let first: serde_json::Value = serde_json::from_str(&stdout).expect("应输出合法 JSON");
    let (code, stdout, stderr) = run_as(CLI_USER, &args);
    assert_eq!(code, 0, "stderr: {stderr}");
    let replay: serde_json::Value = serde_json::from_str(&stdout).expect("应输出合法 JSON");
    assert_eq!(replay["replayed"], serde_json::json!(true), "{stdout}");
    assert_eq!(replay["send_intent_id"], first["send_intent_id"]);
    assert_eq!(table_count(&path, "outbox_deliveries"), 1);
}

/// 项目成员身份不够：发布操作人名单为空时 fail-closed。
#[test]
fn send_requires_release_operator() {
    let path = db_path();
    seed(&path);
    seed_project_member(&path, CLI_USER, "project-1");
    let host = start_host(&path);
    let (draft, revision, evidence) = create_draft_via_cli(&host, "k-send-draft-3", "人工正文");

    let (code, _stdout, stderr) = run_as(
        CLI_USER,
        &send_args(&host, "k-send-no-release", &draft, revision, &evidence),
    );
    assert_ne!(code, 0, "没有发布授权必须拒绝");
    assert!(
        stderr.contains("SEND_NOT_RELEASE_OPERATOR"),
        "stderr: {stderr}"
    );
    assert_eq!(
        table_count(&path, "outbox_deliveries"),
        0,
        "拒绝不留待发意图"
    );
}

/// 回传的修订/证据必须与实际已审一致；发送命令不能替调用方改这两项。
#[test]
fn send_rejects_a_stale_text_revision() {
    let path = db_path();
    seed(&path);
    seed_project_member(&path, CLI_USER, "project-1");
    seed_release_operator(&path);
    let host = start_host(&path);
    let (draft, revision, evidence) = create_draft_via_cli(&host, "k-send-draft-4", "人工正文");

    let (code, _stdout, stderr) = run_as(
        CLI_USER,
        &send_args(&host, "k-send-stale", &draft, revision + 1, &evidence),
    );
    assert_ne!(code, 0);
    assert!(
        stderr.contains("SEND_REVISION_MISMATCH"),
        "stderr: {stderr}"
    );
    assert_eq!(table_count(&path, "outbox_deliveries"), 0);
}

/// 出站前重验：证据在入队后变化，意图和草稿转待重审但 outbox 行仍可查。
#[test]
fn send_check_blocks_after_a_post_enqueue_rollback() {
    let path = db_path();
    seed(&path);
    seed_project_member(&path, CLI_USER, "project-1");
    seed_release_operator(&path);
    let host = start_host(&path);
    let (draft, revision, evidence) = create_draft_via_cli(&host, "k-send-draft-5", "人工正文");
    let (code, stdout, stderr) = run_as(
        CLI_USER,
        &send_args(&host, "k-send-check", &draft, revision, &evidence),
    );
    assert_eq!(code, 0, "stderr: {stderr}");
    let sent: serde_json::Value = serde_json::from_str(&stdout).expect("应输出合法 JSON");
    let intent = sent["send_intent_id"].as_str().expect("应有意图 ID");
    append_rollback(&path);

    let (code, stdout, stderr) = run_as(
        CLI_USER,
        &[
            "tracking",
            "send-check",
            "--descriptor",
            host.descriptor(),
            "--intent",
            intent,
            "--json",
        ],
    );
    assert_ne!(code, 0, "出站前必须阻断");
    assert!(stderr.contains("SEND_BLOCKED"), "stderr: {stderr}");
    assert_eq!(
        sql_text(&path, "SELECT status FROM delivery_send_intents"),
        "pending-review"
    );
    assert_eq!(
        sql_text(&path, "SELECT status FROM delivery_drafts"),
        "pending-review"
    );
    assert_eq!(
        sql_text(&path, "SELECT status FROM outbox_deliveries"),
        "prepared"
    );
    assert_eq!(table_count(&path, "outbox_deliveries"), 1, "不能静默丢弃");
    // 阻断已在同一段已提交事务里写过 `block-send`（allowed，带真实原因），
    // CLI 不再补一条 `denied`：一次阻断记成两条，读的人会以为被拒了两次。
    assert_eq!(audit_count(&path, "action = 'block-send'"), 1);
    assert_eq!(
        audit_count(&path, "decision = 'denied'"),
        0,
        "阻断不是回滚式拒绝，不该有 denied 行"
    );
    let _ = stdout;
}

/// 零写入的拒绝要留痕：意图不存在时，业务行没动，但「谁被拒、为什么」必须查得到。
///
/// 与上一条用例成对：阻断走 `block-send`，拒绝走 `denied`。两者都写会让一次阻断
/// 记成两条；两者都不写，等于把「拒绝无痕」当已完成。
#[test]
fn a_refused_send_check_leaves_a_denial_audit_and_no_state_change() {
    let path = db_path();
    seed(&path);
    // 写命令必须有宿主：切片 1 之后 CLI 不再自己开库（见无宿主判据）。
    let host = start_host(&path);

    let (code, _, stderr) = run_as(
        CLI_USER,
        &[
            "tracking",
            "send-check",
            "--descriptor",
            host.descriptor(),
            "--intent",
            "si-missing",
            "--json",
        ],
    );
    assert_ne!(code, 0, "不存在的意图必须被拒");
    assert!(
        stderr.contains("SEND_INTENT_NOT_FOUND"),
        "拒绝要给稳定码：{stderr}"
    );
    assert_eq!(
        table_count(&path, "audit_events"),
        1,
        "一次零写入的拒绝留一行审计：seed 不写审计，这里也只该有一条"
    );
    assert_eq!(
        sql_text(&path, "SELECT decision FROM audit_events"),
        "denied"
    );
    assert_eq!(
        sql_text(&path, "SELECT action FROM audit_events"),
        "block-send",
        "动作词回答「本来要做什么」：出站重验被拒"
    );
    assert_eq!(
        sql_text(&path, "SELECT basis FROM audit_events"),
        "block-send:SEND_INTENT_NOT_FOUND"
    );
    assert_eq!(
        audit_count(&path, "scope_project IS NULL"),
        1,
        "连跟踪项都没读到，项目范围如实留空"
    );
}

/// 重验通过也不声称外发：仓里没有渠道调用点。
#[test]
fn send_check_ready_explicitly_says_nothing_was_sent() {
    let path = db_path();
    seed(&path);
    seed_project_member(&path, CLI_USER, "project-1");
    seed_release_operator(&path);
    let host = start_host(&path);
    let (draft, revision, evidence) = create_draft_via_cli(&host, "k-send-draft-6", "人工正文");
    let (code, stdout, stderr) = run_as(
        CLI_USER,
        &send_args(&host, "k-send-check-ready", &draft, revision, &evidence),
    );
    assert_eq!(code, 0, "stderr: {stderr}");
    let sent: serde_json::Value = serde_json::from_str(&stdout).expect("应输出合法 JSON");
    let intent = sent["send_intent_id"].as_str().expect("应有意图 ID");

    let (code, stdout, stderr) = run_as(
        CLI_USER,
        &[
            "tracking",
            "send-check",
            "--descriptor",
            host.descriptor(),
            "--intent",
            intent,
            "--json",
        ],
    );
    assert_eq!(code, 0, "stderr: {stderr}");
    let checked: serde_json::Value = serde_json::from_str(&stdout).expect("应输出合法 JSON");
    assert_eq!(checked["ready"], serde_json::json!(true), "{stdout}");
    assert!(
        checked["note"]
            .as_str()
            .is_some_and(|note| note.contains("未外发"))
    );
    assert_eq!(
        sql_text(&path, "SELECT status FROM outbox_deliveries"),
        "prepared"
    );
}

/// 回包丢失：对账登记后保持 unknown，不重发、不记失败。
#[test]
fn send_reconcile_unknown_never_resends() {
    let path = db_path();
    seed(&path);
    seed_project_member(&path, CLI_USER, "project-1");
    seed_release_operator(&path);
    let host = start_host(&path);
    let (draft, revision, evidence) = create_draft_via_cli(&host, "k-send-draft-7", "人工正文");
    let (code, stdout, stderr) = run_as(
        CLI_USER,
        &send_args(&host, "k-send-reconcile", &draft, revision, &evidence),
    );
    assert_eq!(code, 0, "stderr: {stderr}");
    let sent: serde_json::Value = serde_json::from_str(&stdout).expect("应输出合法 JSON");
    let intent = sent["send_intent_id"].as_str().expect("应有意图 ID");

    let (code, stdout, stderr) = run_as(
        CLI_USER,
        &[
            "tracking",
            "send-reconcile",
            "--descriptor",
            host.descriptor(),
            "--intent",
            intent,
            "--result",
            "unknown",
            "--json",
        ],
    );
    assert_eq!(code, 0, "stderr: {stderr}");
    let reconciled: serde_json::Value = serde_json::from_str(&stdout).expect("应输出合法 JSON");
    assert_eq!(reconciled["result"], serde_json::json!("unknown"));
    assert_eq!(
        reconciled["intent_status"],
        serde_json::json!("reconciling")
    );
    assert_eq!(reconciled["delivery_status"], serde_json::json!("unknown"));
    assert_eq!(
        sql_text(&path, "SELECT status FROM outbox_deliveries"),
        "unknown"
    );
    assert_eq!(table_count(&path, "outbox_deliveries"), 1, "对账不是重发");
}

/// 对账不接受口头 delivered；查证未发出则转待重审，不自动补发。
#[test]
fn send_reconcile_rejects_delivered_and_reviews_not_dispatched() {
    let path = db_path();
    seed(&path);
    seed_project_member(&path, CLI_USER, "project-1");
    seed_release_operator(&path);
    let host = start_host(&path);
    let (draft, revision, evidence) = create_draft_via_cli(&host, "k-send-draft-8", "人工正文");
    let (code, stdout, stderr) = run_as(
        CLI_USER,
        &send_args(&host, "k-send-reconcile-2", &draft, revision, &evidence),
    );
    assert_eq!(code, 0, "stderr: {stderr}");
    let sent: serde_json::Value = serde_json::from_str(&stdout).expect("应输出合法 JSON");
    let intent = sent["send_intent_id"].as_str().expect("应有意图 ID");

    let (code, _stdout, stderr) = run_as(
        CLI_USER,
        &[
            "tracking",
            "send-reconcile",
            "--descriptor",
            host.descriptor(),
            "--intent",
            intent,
            "--result",
            "delivered",
            "--json",
        ],
    );
    assert_ne!(code, 0);
    assert!(
        stderr.contains("SEND_RECONCILE_RESULT_INVALID"),
        "stderr: {stderr}"
    );

    let (code, stdout, stderr) = run_as(
        CLI_USER,
        &[
            "tracking",
            "send-reconcile",
            "--descriptor",
            host.descriptor(),
            "--intent",
            intent,
            "--result",
            "not-dispatched",
            "--json",
        ],
    );
    assert_eq!(code, 0, "stderr: {stderr}");
    let outcome: serde_json::Value = serde_json::from_str(&stdout).expect("应输出合法 JSON");
    assert_eq!(
        outcome["intent_status"],
        serde_json::json!("pending-review")
    );
    assert_eq!(
        sql_text(&path, "SELECT status FROM delivery_drafts"),
        "pending-review"
    );
    assert_eq!(table_count(&path, "outbox_deliveries"), 1, "不自动补发");
}

/// 对账指向不存在的意图：一行都没写，但拒绝要留痕。
///
/// 参数词法错误的拒绝（`--result delivered`）不在此列：它在**连宿主之前**就被挡下，
/// 没有可归属的业务对象，也没有事务可回滚——拿它写一条 `denied` 只能填猜测。
#[test]
fn a_refused_reconcile_leaves_a_denial_audit() {
    let path = db_path();
    seed(&path);
    let host = start_host(&path);

    let (code, _, stderr) = run_as(
        CLI_USER,
        &[
            "tracking",
            "send-reconcile",
            "--descriptor",
            host.descriptor(),
            "--intent",
            "si-missing",
            "--result",
            "unknown",
            "--json",
        ],
    );
    assert_ne!(code, 0, "不存在的意图必须被拒");
    assert!(
        stderr.contains("SEND_INTENT_NOT_FOUND"),
        "拒绝要给稳定码：{stderr}"
    );
    assert_eq!(table_count(&path, "audit_events"), 1);
    assert_eq!(
        sql_text(&path, "SELECT decision FROM audit_events"),
        "denied"
    );
    assert_eq!(
        sql_text(&path, "SELECT action FROM audit_events"),
        "reconcile-send"
    );
    assert_eq!(
        sql_text(&path, "SELECT basis FROM audit_events"),
        "reconcile-send:SEND_INTENT_NOT_FOUND"
    );
    assert_eq!(table_count(&path, "delivery_send_intents"), 0);
}

/// 受理前证据已变：草稿转待重审必须落库，且 outbox 里不留这条意图。
#[test]
fn send_blocks_before_acceptance_and_persists_the_review_state() {
    let path = db_path();
    seed(&path);
    seed_project_member(&path, CLI_USER, "project-1");
    seed_release_operator(&path);
    let host = start_host(&path);
    let (draft, revision, evidence) = create_draft_via_cli(&host, "k-send-draft-9", "人工正文");
    append_rollback(&path);

    let (code, _stdout, stderr) = run_as(
        CLI_USER,
        &send_args(&host, "k-send-pre-block", &draft, revision, &evidence),
    );
    assert_ne!(code, 0, "旧证据的草稿不能受理");
    assert!(stderr.contains("SEND_EVIDENCE_CHANGED"), "stderr: {stderr}");
    assert_eq!(
        sql_text(&path, "SELECT status FROM delivery_drafts"),
        "pending-review"
    );
    assert_eq!(
        table_count(&path, "outbox_deliveries"),
        0,
        "受理前不留待发意图"
    );
    assert_eq!(table_count(&path, "delivery_send_intents"), 0);
}

/// `bod tracking correct`：真实二进制追加一条撤回更正，原答复与 outbox 都不动。
#[test]
fn correct_appends_a_withdrawal_without_resending_the_answer() {
    let path = db_path();
    seed(&path);
    seed_project_member(&path, CLI_USER, "project-1");
    seed_release_operator(&path);
    let host = start_host(&path);
    let (draft, revision, evidence) = create_draft_via_cli(&host, "k-correct-draft", "原答复正文");
    let (code, stdout, stderr) = run_as(
        CLI_USER,
        &send_args(&host, "k-correct-send", &draft, revision, &evidence),
    );
    assert_eq!(code, 0, "stderr: {stderr}");
    let sent: serde_json::Value = serde_json::from_str(&stdout).expect("应输出合法 JSON");
    let intent = sent["send_intent_id"].as_str().expect("应有意图 ID");
    // 回滚观察是「直接写库造状态」：宿主在跑就握着写锁，先停它、写完再起回来。
    host.stop();
    append_rollback(&path);
    let host = start_host(&path);

    let args = vec![
        "tracking",
        "correct",
        "--descriptor",
        host.descriptor(),
        "--id",
        "dt-1",
        "--key",
        "k-correct-1",
        "--previous",
        intent,
        "--operation",
        "withdraw",
        "--reason",
        "唯一依据来源被撤回",
        "--target",
        "acme:prod:web",
        "--downstream",
        "ops@acme",
        "--json",
    ];
    let (code, stdout, stderr) = run_as(CLI_USER, &args);
    assert_eq!(code, 0, "stderr: {stderr}");
    let outcome: serde_json::Value = serde_json::from_str(&stdout).expect("应输出合法 JSON");
    assert_eq!(outcome["operation"], "withdraw");
    assert_eq!(outcome["coverage"], "partial", "调用方无法声明全部送达");
    assert_eq!(outcome["status"], "open");
    assert_eq!(outcome["downstream_count"], 1);

    assert_eq!(table_count(&path, "delivery_corrections"), 1);
    assert_eq!(table_count(&path, "delivery_correction_downstreams"), 1);
    assert_eq!(table_count(&path, "outbox_deliveries"), 1, "更正不是重发");
    assert_eq!(
        sql_text(&path, "SELECT text FROM delivery_drafts"),
        "原答复正文",
        "原答复不改写"
    );

    // 同键重放只返回首次结果，不产生第二条更正。
    let (code, stdout, stderr) = run_as(CLI_USER, &args);
    assert_eq!(code, 0, "stderr: {stderr}");
    let replay: serde_json::Value = serde_json::from_str(&stdout).expect("应输出合法 JSON");
    assert_eq!(replay["replayed"], true);
    assert_eq!(replay["correction_id"], outcome["correction_id"]);
    assert_eq!(table_count(&path, "delivery_corrections"), 1);
}

// ---------------------------------------------------------------------------
// P8 7.3：持续观察委任（真二进制端到端）
// ---------------------------------------------------------------------------

fn delegate_args<'a>(descriptor: &'a str, key: &'a str, expiry: &'a str) -> Vec<&'a str> {
    vec![
        "tracking",
        "delegate",
        "--descriptor",
        descriptor,
        "--id",
        "dt-1",
        "--key",
        key,
        "--target",
        "acme:prod:web",
        "--principal",
        CLI_USER,
        "--expires-at",
        expiry,
        "--frequency-secs",
        "3600",
        "--budget",
        "5",
        "--allowed-action",
        "observe",
        "--stop-condition",
        "客户要求停止",
        "--json",
    ]
}

fn observe_with_delegation<'a>(
    descriptor: &'a str,
    key: &'a str,
    delegation: &'a str,
) -> Vec<&'a str> {
    vec![
        "tracking",
        "observe",
        "--descriptor",
        descriptor,
        "--id",
        "dt-1",
        "--key",
        key,
        "--target",
        "acme:prod:web",
        "--kind",
        "deployment",
        "--source-kind",
        "manual",
        "--observed-at",
        "2026-11-23T10:00:00Z",
        "--delegation",
        delegation,
        "--json",
    ]
}

#[test]
fn delegation_gates_a_continuous_observation_on_the_real_cli() {
    let path = db_path();
    seed(&path);
    seed_project_member(&path, CLI_USER, "project-1");
    let host = start_host(&path);
    let desc = host.descriptor();

    // 没有委任就带 --delegation：拒绝，且不建任何关联。
    let (code, _, stderr) = run_as(
        CLI_USER,
        &observe_with_delegation(desc, "k-no-delegation", "del-missing"),
    );
    assert_ne!(code, 0);
    assert!(stderr.contains("DELEGATION_NOT_FOUND"), "stderr: {stderr}");

    let (code, stdout, stderr) = run_as(
        CLI_USER,
        &delegate_args(desc, "k-del", "2030-01-01T00:00:00Z"),
    );
    assert_eq!(code, 0, "stderr: {stderr}");
    let outcome: serde_json::Value = serde_json::from_str(&stdout).expect("应输出合法 JSON");
    let id = outcome["delegation_id"]
        .as_str()
        .expect("应给出委任 ID")
        .to_string();

    let (code, stdout, stderr) = run_as(CLI_USER, &observe_with_delegation(desc, "k-obs", &id));
    assert_eq!(code, 0, "stderr: {stderr}");
    let observed: serde_json::Value = serde_json::from_str(&stdout).expect("应输出合法 JSON");
    assert_eq!(observed["recorded"], true);
    assert_eq!(table_count(&path, "observation_delegation_links"), 1);

    // 一次性补证不带委任仍可写：规格管的是主动持续观察。
    let one_off = vec![
        "tracking",
        "observe",
        "--descriptor",
        desc,
        "--id",
        "dt-1",
        "--key",
        "k-one-off",
        "--target",
        "acme:prod:web",
        "--kind",
        "deployment",
        "--source-kind",
        "manual",
        "--observed-at",
        "2026-11-23T11:00:00Z",
    ];
    let (code, _, stderr) = run_as(CLI_USER, &one_off);
    assert_eq!(code, 0, "stderr: {stderr}");
}

#[test]
fn expired_delegation_shows_stale_and_refuses_new_observations() {
    let path = db_path();
    seed(&path);
    seed_project_member(&path, CLI_USER, "project-1");
    let host = start_host(&path);
    let db = path.to_string_lossy().to_string();
    let desc = host.descriptor();
    let (code, stdout, stderr) = run_as(
        CLI_USER,
        &delegate_args(desc, "k-past", "2020-01-01T00:00:00Z"),
    );
    assert_eq!(code, 0, "stderr: {stderr}");
    let outcome: serde_json::Value = serde_json::from_str(&stdout).expect("应输出合法 JSON");
    let id = outcome["delegation_id"].as_str().expect("应有 ID");
    assert_eq!(outcome["state"], "expired");

    let (code, _, stderr) = run_as(
        CLI_USER,
        &observe_with_delegation(desc, "k-expired-obs", id),
    );
    assert_ne!(code, 0);
    assert!(stderr.contains("DELEGATION_NOT_ACTIVE"), "stderr: {stderr}");
    assert!(
        stderr.contains("历史观察仍可查"),
        "要告诉操作者历史没被删：{stderr}"
    );
    assert_eq!(table_count(&path, "observation_delegation_links"), 0);

    let (code, stdout, stderr) = run_as(CLI_USER, &["tracking", "--db", &db, "--id", "dt-1"]);
    assert_eq!(code, 0, "stderr: {stderr}");
    assert!(stdout.contains("stale（陈旧，非当前结论）"), "{stdout}");
    assert!(
        !stdout.contains("证据：o-1"),
        "不得回显旧结论的证据：{stdout}"
    );
}

#[test]
fn revoked_delegation_shows_unknown_on_the_cli() {
    let path = db_path();
    seed(&path);
    seed_project_member(&path, CLI_USER, "project-1");
    let host = start_host(&path);
    let db = path.to_string_lossy().to_string();
    let desc = host.descriptor();
    let (code, stdout, stderr) = run_as(
        CLI_USER,
        &delegate_args(desc, "k-live", "2030-01-01T00:00:00Z"),
    );
    assert_eq!(code, 0, "stderr: {stderr}");
    let outcome: serde_json::Value = serde_json::from_str(&stdout).expect("应输出合法 JSON");
    let id = outcome["delegation_id"]
        .as_str()
        .expect("应有 ID")
        .to_string();

    let revoke = vec![
        "tracking",
        "delegate-revoke",
        "--descriptor",
        desc,
        "--delegation",
        id.as_str(),
        "--key",
        "k-revoke",
        "--reason",
        "客户撤权",
        "--json",
    ];
    let (code, stdout, stderr) = run_as(CLI_USER, &revoke);
    assert_eq!(code, 0, "stderr: {stderr}");
    let revoked: serde_json::Value = serde_json::from_str(&stdout).expect("应输出合法 JSON");
    assert_eq!(revoked["revoked"], true);

    let (code, _, stderr) = run_as(
        CLI_USER,
        &observe_with_delegation(desc, "k-after-revoke", &id),
    );
    assert_ne!(code, 0);
    assert!(stderr.contains("DELEGATION_NOT_ACTIVE"), "stderr: {stderr}");

    let (code, stdout, stderr) = run_as(CLI_USER, &["tracking", "--db", &db, "--id", "dt-1"]);
    assert_eq!(code, 0, "stderr: {stderr}");
    assert!(stdout.contains("unknown（未知，非当前结论）"), "{stdout}");
    assert!(!stdout.contains("证据：o-1"), "{stdout}");
    assert_eq!(table_count(&path, "observation_delegation_revocations"), 1);
}

/// 委任被拒也必须留 `denied`：宿主化之后这条命令不再自己写审计。
///
/// 断言分两半——业务零行（没有凭空建出一条委任）+ 审计恰好一行 `denied`。
/// 只验前者挡不住「拒绝时静默通过」，只验后者挡不住「留了痕但其实写了」。
#[test]
fn a_refused_delegation_leaves_a_denial_audit() {
    let path = db_path();
    seed(&path);
    seed_project_member(&path, CLI_USER, "project-1");
    let host = start_host(&path);
    let desc = host.descriptor();
    let before = table_count(&path, "observation_delegations");

    // 跟踪项不存在：准入答 `BOD_NOT_FOUND`（不枚举存在性）。
    let (code, _, stderr) = run_as(
        CLI_USER,
        &[
            "tracking",
            "delegate",
            "--descriptor",
            desc,
            "--id",
            "dt-missing",
            "--key",
            "k-ghost",
            "--target",
            "acme:prod:web",
            "--principal",
            CLI_USER,
            "--expires-at",
            "2030-01-01T00:00:00Z",
            "--frequency-secs",
            "3600",
            "--budget",
            "5",
            "--allowed-action",
            "observe",
            "--stop-condition",
            "客户要求停止",
        ],
    );
    assert_ne!(code, 0, "不存在的跟踪项必须被拒");
    assert!(stderr.contains("BOD_NOT_FOUND"), "拒绝要给稳定码：{stderr}");
    assert_eq!(
        table_count(&path, "observation_delegations"),
        before,
        "拒绝不得写出委任"
    );
    assert_eq!(
        audit_count(
            &path,
            "decision = 'denied' AND action = 'create-delegation'"
        ),
        1,
        "一次拒绝留一行审计"
    );
    assert_eq!(
        sql_text(
            &path,
            "SELECT basis FROM audit_events WHERE action = 'create-delegation'"
        ),
        "create-delegation:BOD_NOT_FOUND",
        "码进 basis 的动作前缀之后，便于按原因聚合"
    );

    // 撤销同样走这条留痕出口：委任不存在时也留一行。
    let (code, _, stderr) = run_as(
        CLI_USER,
        &[
            "tracking",
            "delegate-revoke",
            "--descriptor",
            desc,
            "--delegation",
            "del-missing",
            "--key",
            "k-revoke-ghost",
            "--reason",
            "客户撤权",
        ],
    );
    assert_ne!(code, 0, "不存在的委任必须被拒");
    assert!(
        stderr.contains("DELEGATION_NOT_FOUND") || stderr.contains("BOD_NOT_FOUND"),
        "{stderr}"
    );
    assert_eq!(
        audit_count(
            &path,
            "decision = 'denied' AND action = 'revoke-delegation'"
        ),
        1,
        "撤销被拒也要留痕"
    );
}

// ---------------------------------------------------------------------------
// §39.25 七场景端到端（P8 6.3）
//
// 每条用例只钉住该场景在**真实二进制 + 真库**上的通过条件；细节语义由
// delivery-draft / delivery-tracking 的 spec Scenario 与各域单测承担。
// 注释里的「对应」写明映射，避免以后有人以为这是重复用例而删掉。
// ---------------------------------------------------------------------------

/// 一个跟踪项 + 两个客户：A 已部署并验证（可答复已修复），B 只有未授权的人工补证
/// （只能答复已提供）。对应「A 部署 D1 并复验，B 离线且只收到安装包」。
fn seed_two_customers(path: &Path) {
    let mut store = SqliteStore::open(path, &BodConfig::default()).expect("应可建库");
    let uow = store.transaction().expect("开启事务");
    uow.insert_delivery_tracking(&TrackingRow {
        tracking_id: "dt-1".to_string(),
        company_id: "company-default".to_string(),
        project_id: "project-1".to_string(),
        title: "登录失败".to_string(),
        requirement: "两个客户同一来源".to_string(),
        owner_id: "alice".to_string(),
        state: TrackingState::Open,
        issue_uid: None,
        run_uid: None,
        attempt_id: None,
        resource_version: 1,
        created_at_ms: 1,
        updated_at_ms: 1,
    })
    .expect("跟踪项应可写入");
    for (id, customer) in [("t-1", "acme"), ("t-2", "beta")] {
        uow.insert_delivery_target(&TargetRow {
            target_id: id.to_string(),
            company_id: "company-default".to_string(),
            tracking_id: "dt-1".to_string(),
            customer_id: customer.to_string(),
            environment: "prod".to_string(),
            deployment_unit: "web".to_string(),
            acceptance: "冒烟通过".to_string(),
            switch_state: SwitchState::Synced,
            population_known: true,
            created_at_ms: 1,
            updated_at_ms: 1,
        })
        .expect("目标应可写入");
    }
    uow.append_delivery_observation(&ObservationRow {
        observation_id: "o-1".to_string(),
        company_id: "company-default".to_string(),
        tracking_id: "dt-1".to_string(),
        target_id: "t-1".to_string(),
        kind: ObservationKind::Deployment,
        content_kind: None,
        source_kind: "connector",
        source_ref: "acme/web#318".to_string(),
        source_revision_id: None,
        artifact_revision: Some("rev-1".to_string()),
        digest: "sha256:abc".to_string(),
        revision: "deploy-1".to_string(),
        note: "A 已部署".to_string(),
        actor_id: "ci".to_string(),
        authorized: false,
        observed_at: "2026-11-21T10:00:00Z".to_string(),
        observed_at_ms: 1_763_715_600_000,
        recorded_at_ms: 1_763_715_600_500,
    })
    .expect("A 部署应可写入");
    uow.append_delivery_observation(&ObservationRow {
        observation_id: "o-b".to_string(),
        company_id: "company-default".to_string(),
        tracking_id: "dt-1".to_string(),
        target_id: "t-2".to_string(),
        kind: ObservationKind::ManualEvidence,
        content_kind: None,
        source_kind: "manual",
        source_ref: "beta/offline-install".to_string(),
        source_revision_id: None,
        artifact_revision: Some("rev-1".to_string()),
        digest: "sha256:abc".to_string(),
        revision: String::new(),
        note: "离线安装包，待授权补证".to_string(),
        actor_id: "ci".to_string(),
        authorized: false,
        observed_at: "2026-11-21T11:00:00Z".to_string(),
        observed_at_ms: 1_763_719_200_000,
        recorded_at_ms: 1_763_719_200_500,
    })
    .expect("B 人工补证应可写入");
    uow.insert_verification_record(
        "vr-1",
        "company-default",
        &VerificationRecord {
            revision_id: DomainId::new("rev-1"),
            state: VerificationState::Verified,
            actor: DomainId::new("ci"),
            reason: String::new(),
            evidence_refs: Vec::new(),
            verification_rules: DomainId::new("rules-1"),
            environment: DomainId::new("prod"),
            observed_at_ms: 1_763_715_600_100,
        },
    )
    .expect("验证记录应可写入");
    uow.commit().expect("提交事务");
}

fn draft_for_args<'a>(
    host: &'a Host,
    key: &'a str,
    target: &'a str,
    purpose: &'a str,
    text: &'a str,
) -> Vec<&'a str> {
    vec![
        "tracking",
        "draft",
        "--descriptor",
        host.descriptor(),
        "--id",
        "dt-1",
        "--key",
        key,
        "--purpose",
        purpose,
        "--target",
        target,
        "--recipient",
        "ops@example",
        "--text",
        text,
        "--json",
    ]
}

/// 场景 1：零 Agent 导入同一 PR，两个幂等键各提交一次，落回同一条跟踪项。
///
/// 切片 1 之后主体由**宿主**决定（同一台机器 = 同一个本机账户），所以「两名负责人」
/// 在命令行上不再可表达：这里钉住的是「同一来源、两个键、一条跟踪关系」，不是两个身份。
/// 两个主体要两个宿主（各自的库）或未来的远程入口——这条限制写在 tasks.md 的 5.1 进展里。
#[test]
fn acceptance_sb01_zero_agent_import_and_two_owners_one_source() {
    let path = db_path();
    create_empty_db(&path);
    // 导入写的是调用方**点名**的项目：本机账户得先在这个项目里，否则是缺权拒绝。
    seed_project_member(&path, CLI_USER, "project-1");
    let db = path.to_string_lossy().to_string();
    let mut tracking_id = String::new();
    let host = start_host(&path);
    for key in ["sb01-a", "sb01-b"] {
        let (code, stdout, stderr) = run_as(CLI_USER, &import_args(&host, key, "acme/web#318"));
        assert_eq!(code, 0, "stderr: {stderr}");
        let value: serde_json::Value = serde_json::from_str(&stdout).expect("应输出合法 JSON");
        if key == "sb01-a" {
            assert_eq!(
                value["created_tracking"],
                serde_json::json!(true),
                "{stdout}"
            );
            tracking_id = value["tracking_id"]
                .as_str()
                .expect("导入应给出派生的跟踪项 ID")
                .to_string();
        } else {
            assert_eq!(
                value["created_tracking"],
                serde_json::json!(false),
                "{stdout}"
            );
            assert_eq!(
                value["created_source"],
                serde_json::json!(false),
                "{stdout}"
            );
            assert_eq!(
                value["tracking_id"].as_str(),
                Some(tracking_id.as_str()),
                "两名负责人应落在同一条跟踪项"
            );
        }
    }
    assert_eq!(table_count(&path, "delivery_tracking"), 1, "只建一个跟踪项");
    assert_eq!(
        table_count(&path, "delivery_sources"),
        1,
        "只登记一个来源身份"
    );
    assert_eq!(
        table_count(&path, "delivery_tracking_sources"),
        1,
        "只有一条关联"
    );
    assert_eq!(table_count(&path, "attempts"), 0, "零 Agent：不建 Attempt");
    assert_eq!(table_count(&path, "decisions"), 0, "不建历史审批");

    let (code, stdout, stderr) = run_as(
        "alice",
        &["tracking", "--db", &db, "--id", &tracking_id, "--json"],
    );
    assert_eq!(code, 0, "stderr: {stderr}");
    let view: serde_json::Value = serde_json::from_str(&stdout).expect("应输出合法 JSON");
    for target in view["targets"].as_array().expect("应有目标数组") {
        assert_ne!(
            target["verdict"],
            serde_json::json!("covered"),
            "只有 PR 不得直接得出已覆盖：{target}"
        );
    }
}

/// 场景 2：导入后补入内部工作包，重试后关联唯一，初次登记仍可查。
/// 对应 spec：`跨项目同名 PR`（身份不因后补关联而合并）与 link 写入口用例。
#[test]
fn acceptance_sb02_work_package_added_after_import_is_unique_and_readable() {
    let path = db_path();
    seed(&path);
    seed_project_member(&path, CLI_USER, "project-1");
    let db = path.to_string_lossy().to_string();
    let host = start_host(&path);
    let (code, stdout, stderr) = run_as(
        CLI_USER,
        &link_args(&host, "sb02", "--work-package", "wp-318", "1"),
    );
    assert_eq!(code, 0, "stderr: {stderr}");
    let first: serde_json::Value = serde_json::from_str(&stdout).expect("应输出合法 JSON");
    assert_eq!(first["appended"], serde_json::json!(true), "{stdout}");

    let (code, stdout, stderr) = run_as(
        CLI_USER,
        &link_args(&host, "sb02", "--work-package", "wp-318", "1"),
    );
    assert_eq!(code, 0, "stderr: {stderr}");
    let replay: serde_json::Value = serde_json::from_str(&stdout).expect("应输出合法 JSON");
    assert_eq!(replay["replayed"], serde_json::json!(true), "{stdout}");
    assert_eq!(
        replay["appended"],
        serde_json::json!(true),
        "重放回答的是那条命令当时做了什么，不是本次是否新增：{stdout}"
    );
    assert_eq!(replay["version"], serde_json::json!(2), "{stdout}");
    assert_eq!(
        table_count(&path, "delivery_tracking_work_packages"),
        1,
        "重试不得建立第二条关联"
    );

    let (code, stdout, stderr) = run_as(CLI_USER, &["tracking", "--db", &db, "--id", "dt-1"]);
    assert_eq!(code, 0, "stderr: {stderr}");
    assert!(stdout.contains("wp-318"), "后补关联应可读：{stdout}");
    assert_eq!(
        sql_text(
            &path,
            "SELECT actor_id FROM audit_events WHERE action = 'append-link'"
        ),
        CLI_USER,
        "初次登记的真实创建者应可查"
    );
}

/// 场景 3：A 已部署并复验 → 可答复已修复；B 离线只收到安装包 → 只能答复已提供。
/// 对应 spec：`仅有 PR 时仍待补证`（人工作用与授权边界）。
#[test]
fn acceptance_sb03_covered_a_and_offline_b_get_distinct_answers() {
    let path = db_path();
    seed_two_customers(&path);
    seed_project_member(&path, CLI_USER, "project-1");
    let db = path.to_string_lossy().to_string();

    let host = start_host(&path);
    let (code, stdout, stderr) = run_as(
        CLI_USER,
        &["tracking", "--db", &db, "--id", "dt-1", "--json"],
    );
    assert_eq!(code, 0, "stderr: {stderr}");
    let view: serde_json::Value = serde_json::from_str(&stdout).expect("应输出合法 JSON");
    let verdict = |customer: &str| -> serde_json::Value {
        view["targets"]
            .as_array()
            .expect("应有目标")
            .iter()
            .find(|item| item["target"]["customer_id"] == customer)
            .expect("目标应存在")["verdict"]
            .clone()
    };
    assert_eq!(verdict("acme"), serde_json::json!("covered"));
    assert_eq!(verdict("beta"), serde_json::json!("pending-install"));

    let (code, stdout, stderr) = run_as(
        CLI_USER,
        &draft_for_args(&host, "sb03-a", "acme:prod:web", "fixed-notice", ""),
    );
    assert_eq!(code, 0, "stderr: {stderr}");
    let a: serde_json::Value = serde_json::from_str(&stdout).expect("应输出合法 JSON");
    assert_eq!(a["status"], serde_json::json!("draft"), "{stdout}");

    let (code, stdout, stderr) = run_as(
        CLI_USER,
        &draft_for_args(&host, "sb03-b", "beta:prod:web", "provided-notice", ""),
    );
    assert_eq!(code, 0, "stderr: {stderr}");
    assert!(
        !stdout.contains("已修复"),
        "B 只有未授权安装包，不得按已修复答复：{stdout}"
    );
    assert_eq!(table_count(&path, "outbox_deliveries"), 0, "起草不外发");
}

/// 场景 4：同一组证据，外部导入形态与内部研发形态给出相同结论与证据等级。
/// 对应 spec：`相同证据不同入口`（I-72 的端到端版本）。
#[test]
fn acceptance_sb04_same_evidence_same_verdict_with_and_without_internal_anchor() {
    let external_db = db_path();
    seed(&external_db);
    seed_project_member(&external_db, CLI_USER, "project-1");
    let internal_db = db_path();
    seed(&internal_db);
    seed_project_member(&internal_db, CLI_USER, "project-1");
    // 两个库两个宿主：`--descriptor` 一次只指向一个宿主，主体与写锁都按宿主算。
    let internal_host = start_host(&internal_db);
    let (code, _, stderr) = run_as(
        CLI_USER,
        &link_args(&internal_host, "sb04", "--work-package", "wp-318", "1"),
    );
    assert_eq!(code, 0, "stderr: {stderr}");

    let read = |path: &Path| -> serde_json::Value {
        let db = path.to_string_lossy().to_string();
        let (code, stdout, stderr) = run_as(
            CLI_USER,
            &["tracking", "--db", &db, "--id", "dt-1", "--json"],
        );
        assert_eq!(code, 0, "stderr: {stderr}");
        serde_json::from_str(&stdout).expect("应输出合法 JSON")
    };
    let a = read(&external_db);
    let b = read(&internal_db);
    assert_eq!(
        a["targets"][0]["verdict"], b["targets"][0]["verdict"],
        "内部锚点不得改变结论"
    );
    assert_eq!(
        a["targets"][0]["evidence_revision"], b["targets"][0]["evidence_revision"],
        "内部锚点不得改变证据修订"
    );
    assert_eq!(a["evidence"], b["evidence"], "证据时间线应逐字相同");
}

/// 场景 5：A 草稿生成后回滚——提交前阻断、入队后发出前阻断；已发出的答复保留原记录
/// 并只对 A 追加更正，B 的送达与确认不动。
/// 对应 spec：`提交前发生回滚` / `入队后发出前发生回滚` / `A 回滚而 B 未变化`。
///
/// 两个生效点各用一个库：草稿 ID 由锚点（同一目标/用途/证据）派生，
/// 在同一库里先后起草两份内容相同的草稿只会得到同一个 ID 的下一版，
/// 第一次拒绝转待重审后第二次自然也被拒——那测不到「入队后」这一档。
#[test]
fn acceptance_sb05_rollback_blocks_both_points_and_corrects_only_a() {
    // 生效点一：受理前失效 → 拒绝，且不留任何待发意图或 outbox 行。
    let before_path = db_path();
    seed_two_customers(&before_path);
    seed_project_member(&before_path, CLI_USER, "project-1");
    seed_release_operator(&before_path);
    let host = start_host(&before_path);
    let (code, stdout, stderr) = run_as(
        CLI_USER,
        &draft_for_args(
            &host,
            "sb05-before-draft",
            "acme:prod:web",
            "fixed-notice",
            "A 已修复",
        ),
    );
    assert_eq!(code, 0, "stderr: {stderr}");
    let before_draft: serde_json::Value = serde_json::from_str(&stdout).expect("应输出合法 JSON");
    // 回滚观察是「直接写库造状态」：宿主在跑就握着写锁，先停它、写完再起回来。
    host.stop();
    append_rollback(&before_path);
    let host = start_host(&before_path);
    let (code, _, stderr) = run_as(
        CLI_USER,
        &send_args(
            &host,
            "sb05-before-send",
            before_draft["draft_id"].as_str().expect("应有 ID"),
            before_draft["revision"].as_u64().expect("应有修订"),
            before_draft["evidence_revision"]
                .as_str()
                .expect("应有证据"),
        ),
    );
    assert_ne!(code, 0, "受理前证据失效必须拒绝");
    assert!(stderr.contains("SEND_"), "应给出可见差异：{stderr}");
    assert_eq!(table_count(&before_path, "delivery_send_intents"), 0);
    assert_eq!(table_count(&before_path, "outbox_deliveries"), 0);

    // 生效点二：入队后、出站前失效 → 阻断并转待重审，outbox 行保留可查。
    let path = db_path();
    seed_two_customers(&path);
    seed_project_member(&path, CLI_USER, "project-1");
    seed_release_operator(&path);
    let db = path.to_string_lossy().to_string();
    // 这个库要有自己的宿主：`--descriptor` 指向哪个宿主，写就落在它的库上。
    let host = start_host(&path);
    let (code, stdout, stderr) = run_as(
        CLI_USER,
        &draft_for_args(
            &host,
            "sb05-queued-draft",
            "acme:prod:web",
            "fixed-notice",
            "A 已修复",
        ),
    );
    assert_eq!(code, 0, "stderr: {stderr}");
    let queued_draft: serde_json::Value = serde_json::from_str(&stdout).expect("应输出合法 JSON");
    let (code, stdout, stderr) = run_as(
        CLI_USER,
        &send_args(
            &host,
            "sb05-queued-send",
            queued_draft["draft_id"].as_str().expect("应有 ID"),
            queued_draft["revision"].as_u64().expect("应有修订"),
            queued_draft["evidence_revision"]
                .as_str()
                .expect("应有证据"),
        ),
    );
    assert_eq!(code, 0, "stderr: {stderr}");
    let queued: serde_json::Value = serde_json::from_str(&stdout).expect("应输出合法 JSON");
    let intent = queued["send_intent_id"].as_str().expect("应有意图 ID");
    assert_eq!(table_count(&path, "outbox_deliveries"), 1);

    // 入队之后要把库改回「证据已失效」：同样得先停宿主。
    host.stop();
    append_rollback(&path);
    // 造完状态再起一个宿主：写命令不再自己开库，`--db` 已经被拒绝。
    let host = start_host(&path);
    let (code, _, stderr) = run_as(
        CLI_USER,
        &[
            "tracking",
            "send-check",
            "--descriptor",
            host.descriptor(),
            "--intent",
            intent,
            "--json",
        ],
    );
    assert_ne!(code, 0, "出站前必须再次阻断：{stderr}");
    assert_eq!(
        table_count(&path, "outbox_deliveries"),
        1,
        "阻断不是丢弃：outbox 行保留可查"
    );
    assert_eq!(
        sql_text(&path, "SELECT status FROM delivery_send_intents"),
        "pending-review"
    );

    // 更正也走同一个宿主：上面那个宿主仍在服务这个库。
    let correct = vec![
        "tracking",
        "correct",
        "--descriptor",
        host.descriptor(),
        "--id",
        "dt-1",
        "--key",
        "sb05-correct",
        "--previous",
        intent,
        "--operation",
        "withdraw",
        "--reason",
        "A 目标回滚",
        "--target",
        "acme:prod:web",
        "--downstream",
        "ops@acme",
        "--json",
    ];
    let (code, stdout, stderr) = run_as(CLI_USER, &correct);
    assert_eq!(code, 0, "stderr: {stderr}");
    let outcome: serde_json::Value = serde_json::from_str(&stdout).expect("应输出合法 JSON");
    assert_eq!(outcome["coverage"], serde_json::json!("partial"));
    assert_eq!(outcome["affected_count"], serde_json::json!(1), "只影响 A");
    assert_eq!(table_count(&path, "delivery_correction_downstreams"), 1);
    assert_eq!(table_count(&path, "outbox_deliveries"), 1, "更正不是重发");

    let (code, stdout, stderr) = run_as(
        CLI_USER,
        &["tracking", "--db", &db, "--id", "dt-1", "--json"],
    );
    assert_eq!(code, 0, "stderr: {stderr}");
    let view: serde_json::Value = serde_json::from_str(&stdout).expect("应输出合法 JSON");
    let beta = view["targets"]
        .as_array()
        .expect("应有目标")
        .iter()
        .find(|item| item["target"]["customer_id"] == "beta")
        .expect("B 应仍可读");
    assert_eq!(beta["verdict"], serde_json::json!("pending-install"));
    assert_eq!(
        beta["evidence_revision"],
        serde_json::json!("o-b"),
        "B 未被改动"
    );
}

/// 场景 6：回包丢失不重发；随后主体被撤权，待发动作也被阻断且无跨客户泄漏。
/// 对应 spec：`回包丢失`；与 `撤权即时生效` 的写入侧后果。
#[test]
fn acceptance_sb06_lost_receipt_then_revocation_never_resends() {
    let path = db_path();
    seed(&path);
    seed_project_member(&path, CLI_USER, "project-1");
    seed_release_operator(&path);
    let host = start_host(&path);
    let (draft, revision, evidence) = create_draft_via_cli(&host, "sb06-draft", "人工正文");
    let (code, stdout, stderr) = run_as(
        CLI_USER,
        &send_args(&host, "sb06-send", &draft, revision, &evidence),
    );
    assert_eq!(code, 0, "stderr: {stderr}");
    let sent: serde_json::Value = serde_json::from_str(&stdout).expect("应输出合法 JSON");
    let intent = sent["send_intent_id"].as_str().expect("应有意图 ID");

    let (code, _, stderr) = run_as(
        CLI_USER,
        &[
            "tracking",
            "send-reconcile",
            "--descriptor",
            host.descriptor(),
            "--intent",
            intent,
            "--result",
            "unknown",
            "--json",
        ],
    );
    assert_eq!(code, 0, "stderr: {stderr}");
    assert_eq!(
        table_count(&path, "delivery_send_intents"),
        1,
        "不对账出第二个意图"
    );
    assert_eq!(table_count(&path, "outbox_deliveries"), 1, "不重发");
    assert_eq!(sent["delivery_status"], serde_json::json!("unknown"));

    {
        let mut store = SqliteStore::open(&path, &BodConfig::default()).expect("应能打开库");
        let mut uow = store.transaction().expect("开启事务");
        uow.revoke_authorization(
            &bod_app::store::revoke::RevokeCommand {
                company_id: "company-default",
                principal_id: CLI_USER,
                actor_id: "bob",
                reason: "SB06 撤权",
                correlation_id: "req-sb06-revoke",
                decided_at: "2026-11-23T12:00:00Z",
            },
            2_000,
        )
        .expect("撤权应成功");
        uow.commit().expect("提交撤权");
    }

    let (code, _, stderr) = run_as(
        CLI_USER,
        &[
            "tracking",
            "send-check",
            "--descriptor",
            host.descriptor(),
            "--intent",
            intent,
            "--json",
        ],
    );
    assert_ne!(code, 0, "撤权后待发动作必须阻断：{stderr}");
    assert_eq!(table_count(&path, "delivery_send_intents"), 1);
    assert_eq!(table_count(&path, "outbox_deliveries"), 1);
    let status = sql_text(&path, "SELECT status FROM delivery_send_intents");
    assert!(
        status == "reconciling" || status == "pending-review",
        "撤权后必须离开可发送状态，实际：{status}"
    );
}

/// 场景 7：不配置模型也能用规则摘要答复；接入前已有的内部执行关联与审计仍可读。
/// 对应 spec：`不配置模型` / `加模型起草` 的反面（无模型路径）。
#[test]
fn acceptance_sb07_rule_summary_without_model_and_legacy_links_stay_readable() {
    let path = db_path();
    seed(&path);
    seed_project_member(&path, CLI_USER, "project-1");
    let db = path.to_string_lossy().to_string();
    let host = start_host(&path);
    let (code, _, stderr) = run_as(
        CLI_USER,
        &link_args(&host, "sb07", "--work-package", "wp-legacy", "1"),
    );
    assert_eq!(code, 0, "stderr: {stderr}");

    let (code, stdout, stderr) = run_as(
        CLI_USER,
        &draft_for_args(&host, "sb07-draft", "acme:prod:web", "fixed-notice", ""),
    );
    assert_eq!(code, 0, "stderr: {stderr}");
    let draft: serde_json::Value = serde_json::from_str(&stdout).expect("应输出合法 JSON");
    let summary = draft["summary"].as_str().expect("摘要应是字符串");
    assert!(summary.contains("结论"), "规则摘要应有结论：{summary}");
    assert!(summary.contains("o-1"), "摘要应列出依据修订：{summary}");
    assert_eq!(table_count(&path, "outbox_deliveries"), 0, "起草不外发");

    let (code, stdout, stderr) = run_as(CLI_USER, &["tracking", "--db", &db, "--id", "dt-1"]);
    assert_eq!(code, 0, "stderr: {stderr}");
    assert!(stdout.contains("wp-legacy"), "旧有关联应可读：{stdout}");
    for action in ["append-link", "create-draft"] {
        let count = {
            let conn = rusqlite::Connection::open(&path).expect("应能打开库");
            conn.query_row(
                "SELECT COUNT(*) FROM audit_events WHERE action = ?1",
                [action],
                |row| row.get::<_, i64>(0),
            )
            .expect("应能计数")
        };
        assert_eq!(count, 1, "{action} 的审计应保留");
    }
}

// ---------------------------------------------------------------------------
// P8 3.5：拒绝路径留痕（真二进制 + 真库）
// ---------------------------------------------------------------------------

/// 带条件的审计行计数。`sql_text` 按 `String` 取第一列，查 `COUNT(*)` 会类型不匹配——
/// 计数一律走这里，别用 `sql_text` 硬套。
fn audit_count(path: &Path, predicate: &str) -> i64 {
    let conn = rusqlite::Connection::open(path).expect("应能打开库");
    conn.query_row(
        &format!("SELECT COUNT(*) FROM audit_events WHERE {predicate}"),
        [],
        |row| row.get::<_, i64>(0),
    )
    .expect("应能计数")
}

/// 版本冲突拒绝后，业务写入回滚、审计留痕仍在。
///
/// 这条用例守的是**顺序**：审计若与业务行同事务，回滚会把它一起带走，
/// 「谁在什么时候被拒绝」就永远查不到。所以断言分两半——业务表归零，
/// `audit_events` 里恰好一行 `denied`，码与原因都能读出来。
#[test]
fn a_rejected_link_still_leaves_a_denial_audit() {
    let path = db_path();
    seed(&path);
    seed_project_member(&path, CLI_USER, "project-1");
    let host = start_host(&path);

    // 版本 99 一定过期：seed 的跟踪项停在 1。
    let (code, _, stderr) = run_as(
        CLI_USER,
        &link_args(&host, "rej-link", "--work-package", "wp-rejected", "99"),
    );
    assert_ne!(code, 0, "过期版本必须被拒");
    assert!(
        stderr.contains("LINK_VERSION_CONFLICT"),
        "拒绝要给稳定码：{stderr}"
    );
    assert_eq!(
        table_count(&path, "delivery_tracking_work_packages"),
        0,
        "业务写入必须回滚"
    );
    assert_eq!(
        table_count(&path, "delivery_command_receipts"),
        0,
        "拒绝不留幂等回执"
    );

    assert_eq!(table_count(&path, "audit_events"), 1, "一次拒绝留一行审计");
    assert_eq!(
        sql_text(&path, "SELECT decision FROM audit_events"),
        "denied"
    );
    assert_eq!(
        sql_text(&path, "SELECT action FROM audit_events"),
        "append-link"
    );
    assert_eq!(
        sql_text(&path, "SELECT basis FROM audit_events"),
        "append-link:LINK_VERSION_CONFLICT",
        "码进 basis 的动作前缀之后，便于按原因聚合"
    );
    assert!(
        sql_text(&path, "SELECT reason FROM audit_events").contains("版本"),
        "原因要人可读"
    );
    assert_eq!(
        sql_text(&path, "SELECT actor_id FROM audit_events"),
        CLI_USER,
        "拒绝要记清是谁被拒"
    );
    assert_eq!(
        audit_count(&path, "scope_project IS NULL"),
        1,
        "只知道跟踪项时项目范围留空，不拿猜测填"
    );

    // 同一条命令换正确版本仍能成功：留痕没有在连接上留下悬空事务。
    let (code, _, stderr) = run_as(
        CLI_USER,
        &link_args(&host, "rej-link-ok", "--work-package", "wp-rejected", "1"),
    );
    assert_eq!(code, 0, "拒绝留痕之后仍应能正常写入：{stderr}");
    assert_eq!(
        table_count(&path, "delivery_tracking_work_packages"),
        1,
        "这次真的写进去了"
    );
    assert_eq!(
        audit_count(&path, "decision = 'denied'"),
        1,
        "成功写入不该再添拒绝行"
    );
}

/// 回包丢失之后再回滚：CLI 报出「已追加更正」，原答复与意图状态逐字未改。
///
/// 这是 6.2 的端到端面：库层证明「追加了 withdraw 更正」，这里证明**操作者看得见**
/// ——静默追加等于让人以为答复仍然成立。
#[test]
fn a_rollback_after_an_unknown_dispatch_reports_the_appended_correction() {
    let path = db_path();
    seed(&path);
    seed_project_member(&path, CLI_USER, "project-1");
    seed_release_operator(&path);
    let host = start_host(&path);
    let desc = host.descriptor();
    let (draft, revision, evidence) = create_draft_via_cli(&host, "k-send-draft-rb", "原答复正文");
    let (code, stdout, stderr) = run_as(
        CLI_USER,
        &send_args(&host, "k-send-rollback", &draft, revision, &evidence),
    );
    assert_eq!(code, 0, "stderr: {stderr}");
    let sent: serde_json::Value = serde_json::from_str(&stdout).expect("应输出合法 JSON");
    let intent = sent["send_intent_id"].as_str().expect("应有意图 ID");

    // 渠道可能已受理：对账把 outbox 置 unknown。
    let (code, _, stderr) = run_as(
        CLI_USER,
        &[
            "tracking",
            "send-reconcile",
            "--descriptor",
            desc,
            "--intent",
            intent,
            "--result",
            "unknown",
            "--json",
        ],
    );
    assert_eq!(code, 0, "stderr: {stderr}");

    let (code, stdout, stderr) = run_as(
        CLI_USER,
        &observe_args(desc, "k-rollback-cli", "rollback", "2026-11-21T13:00:00Z"),
    );
    assert_eq!(code, 0, "stderr: {stderr}");
    let observed: serde_json::Value = serde_json::from_str(&stdout).expect("应输出合法 JSON");
    let correction = observed["correction_id"]
        .as_str()
        .unwrap_or_else(|| panic!("回滚应追加更正：{stdout}"));
    assert!(correction.starts_with("cor-"), "{correction}");

    assert_eq!(table_count(&path, "delivery_corrections"), 1);
    assert_eq!(
        sql_text(&path, "SELECT operation FROM delivery_corrections"),
        "withdraw"
    );
    assert_eq!(
        sql_text(
            &path,
            "SELECT previous_send_intent_id FROM delivery_corrections"
        ),
        intent,
        "更正指向原答复，不是指向观察"
    );
    assert_eq!(
        sql_text(&path, "SELECT coverage FROM delivery_corrections"),
        "partial"
    );
    // 原答复、原意图状态不动；更正不是重发。
    assert_eq!(
        sql_text(&path, "SELECT text FROM delivery_drafts"),
        "原答复正文"
    );
    assert_eq!(
        sql_text(&path, "SELECT status FROM delivery_send_intents"),
        "reconciling"
    );
    assert_eq!(table_count(&path, "outbox_deliveries"), 1);
}

/// `bod tracking evidence`：三证并列输出，缺的那组必须说清为什么缺。
///
/// 这个种子只有部署观察，没有制品验收、没有发送意图，所以正确输出是「一 found 两 absent」。
/// 若哪天它变成「三证齐全」，说明有一组被别的东西补上了，那正是要禁止的互推。
#[test]
fn tracking_evidence_renders_the_three_legs_and_says_why_one_is_missing() {
    let path = db_path();
    seed(&path);
    let db = path.to_string_lossy().to_string();

    let (code, stdout, stderr) = run(&[
        "tracking", "evidence", "--db", &db, "--id", "dt-1", "--target", "t-1",
    ]);
    assert_eq!(code, 0, "stderr={stderr}");
    assert!(stdout.contains("三证并列"), "{stdout}");
    assert!(
        stdout.contains("部署（delivery_observations）found 1 条"),
        "{stdout}"
    );
    assert!(stdout.contains("验收（acceptances）absent"), "{stdout}");
    assert!(
        stdout.contains("送达（delivery_send_intents + outbox_deliveries）absent"),
        "{stdout}"
    );
    // 缺口按缺口报，而且点名是哪两组。
    assert!(stdout.contains("缺口：验收、送达"), "{stdout}");
    // 不能自我总结成「三证齐全」：齐全那句话只在三组都在时才该出现。
    assert!(!stdout.contains("三证齐全"), "{stdout}");

    let (code, stdout, stderr) = run(&[
        "tracking", "evidence", "--db", &db, "--id", "dt-1", "--target", "t-1", "--json",
    ]);
    assert_eq!(code, 0, "stderr={stderr}");
    let value: serde_json::Value = serde_json::from_str(stdout.trim()).expect("应是合法 JSON");
    assert_eq!(value["deployment"]["availability"], "found");
    assert_eq!(value["acceptance"]["availability"], "absent");
    assert_eq!(value["dispatch"]["availability"], "absent");
    assert_eq!(value["all_found"], false);
    assert_eq!(value["target"]["target_id"], "t-1");
}

/// 目标不存在时退出码非零、错误可读：不能返回一份「三证全缺」的空视图。
#[test]
fn tracking_evidence_refuses_an_unknown_target() {
    let path = db_path();
    seed(&path);
    let db = path.to_string_lossy().to_string();

    let (code, stdout, stderr) = run(&[
        "tracking",
        "evidence",
        "--db",
        &db,
        "--id",
        "dt-1",
        "--target",
        "t-unknown",
    ]);
    assert_ne!(code, 0, "stdout={stdout}");
    assert!(
        stderr.contains("没有跟踪项 dt-1 的目标 t-unknown"),
        "{stderr}"
    );
}

fn seed_dispatch_ready(path: &Path) {
    seed(path);
    seed_project_member(path, CLI_USER, "project-1");
    let conn = rusqlite::Connection::open(path).expect("应能打开库");
    conn.pragma_update(None, "foreign_keys", "ON")
        .expect("外键");
    conn.execute_batch(
        "INSERT INTO project_owners
            (company_id, project_id, principal_id, revision, active, updated_at_ms)
         VALUES ('company-default', 'project-1', 'cli-actor', 1, 1, 1);
         INSERT INTO project_channel_policies
            (company_id, project_id, channel, enabled, requires_approval, revision, updated_at_ms)
         VALUES ('company-default', 'project-1', 'deploy', 1, 1, 1, 1);
         INSERT INTO dispatch_target_grants
            (grant_id, company_id, project_id, tracking_id, target_id, channel,
             dest_environment, dest_identity, granted_by, revision, active, updated_at_ms)
         VALUES ('dgr-cli-1', 'company-default', 'project-1', 'dt-1', 't-1', 'deploy',
                 'prod', 'cluster-a', 'cli-actor', 1, 1, 1);
         INSERT INTO dispatch_approvals
            (approval_id, company_id, project_id, grant_id, approver_id, decided_at_ms, note)
         VALUES ('dap-cli-1', 'company-default', 'project-1', 'dgr-cli-1', 'cli-actor', 1, '允许');
         INSERT INTO artifacts (uid, company_id, project_id, kind, title, owner_id, created_at_ms)
         VALUES ('art-1', 'company-default', 'project-1', 'report', '修复包', 'cli-actor', 1);
         INSERT INTO acceptances (acceptance_id, company_id, artifact_id, work_package_revision,
            input_baseline, artifact_revision, verification_rules, target_environment,
            decision, actor_id, accepted_at_ms)
         VALUES ('acc-1', 'company-default', 'art-1', 'wp-1', 'base-1',
            'rev-1', 'smoke', 'prod', 'accepted', 'cli-actor', 1200);",
    )
    .expect("分发受理前置应可写入");
}

fn dispatch_args(desc: &str) -> Vec<&str> {
    vec![
        "tracking",
        "dispatch",
        "--descriptor",
        desc,
        "--id",
        "dt-1",
        "--target",
        "t-1",
        "--project",
        "project-1",
        // 分发的是被验证、也被观察到的那一版（`rev-1`）。刻意不用另一个标识：
        // 分发 `art-rev-1` 而现场/验证都记在 `rev-1` 上，等于分发一版没人验证过的制品，
        // 1.7 ① 的「已分发版本与现场不一致」一上线就会把这条受理判成待核实。
        "--artifact-revision",
        "rev-1",
        "--verdict",
        "covered",
        "--verdict-evidence",
        "o-1",
        "--channel",
        "deploy",
        "--dest-environment",
        "prod",
        "--dest-identity",
        "cluster-a",
        "--json",
    ]
}

#[test]
fn dispatch_accepts_without_an_outbound_effect() {
    let path = db_path();
    seed_dispatch_ready(&path);
    let host = start_host(&path);
    let desc = host.descriptor();
    let (code, stdout, stderr) = run_as(CLI_USER, &dispatch_args(desc));
    assert_eq!(code, 0, "stderr: {stderr}");
    let value: serde_json::Value = serde_json::from_str(&stdout).expect("应输出合法 JSON");
    assert!(
        value["dispatch_id"]
            .as_str()
            .is_some_and(|id| id.starts_with("disp-")),
        "{stdout}"
    );
    assert_eq!(value["replayed"], serde_json::json!(false));
    assert_eq!(value["delivery_status"], serde_json::json!("unknown"));
    assert_eq!(value["target_id"], serde_json::json!("t-1"));
    assert_eq!(value["verdict"], serde_json::json!("covered"));
    assert_eq!(table_count(&path, "delivery_dispatches"), 1);
    assert_eq!(table_count(&path, "outbox_deliveries"), 0);

    let (code, stdout, stderr) = run_as(CLI_USER, &dispatch_args(desc));
    assert_eq!(code, 0, "stderr: {stderr}");
    let replay: serde_json::Value = serde_json::from_str(&stdout).expect("重放 JSON");
    assert_eq!(replay["replayed"], serde_json::json!(true));
    assert_eq!(replay["dispatch_id"], value["dispatch_id"]);
    assert_eq!(table_count(&path, "delivery_dispatches"), 1);
    assert_eq!(table_count(&path, "outbox_deliveries"), 0);
}

#[test]
fn dispatch_rejects_an_unauthorized_destination_with_zero_outbound() {
    let path = db_path();
    seed(&path);
    seed_project_member(&path, CLI_USER, "project-1");
    let host = start_host(&path);
    let desc = host.descriptor();
    let (code, _stdout, stderr) = run_as(CLI_USER, &dispatch_args(desc));
    assert_ne!(code, 0, "未授权目的地必须拒绝");
    assert!(
        stderr.contains("DISPATCH_POLICY_MISSING")
            || stderr.contains("DISPATCH_TARGET_UNAUTHORIZED")
            || stderr.contains("DISPATCH_ARTIFACT_NOT_ACCEPTED"),
        "stderr: {stderr}"
    );
    assert_eq!(table_count(&path, "delivery_dispatches"), 0);
    assert_eq!(table_count(&path, "outbox_deliveries"), 0);
}

/// 受理点拒绝必须在事务外留痕：业务行回滚，`denied` + `create-dispatch` 仍在。
#[test]
fn dispatch_rejects_leave_a_denial_audit_and_no_intent() {
    let path = db_path();
    seed_dispatch_ready(&path);
    let host = start_host(&path);
    let desc = host.descriptor();
    let args = vec![
        "tracking",
        "dispatch",
        "--descriptor",
        desc,
        "--id",
        "dt-1",
        "--target",
        "t-1",
        "--project",
        "project-1",
        "--artifact-revision",
        "rev-1",
        "--verdict",
        "covered",
        "--verdict-evidence",
        "o-1",
        "--channel",
        "deploy",
        "--dest-environment",
        "prod",
        "--dest-identity",
        "cluster-b",
        "--json",
    ];
    let (code, _stdout, stderr) = run_as(CLI_USER, &args);
    assert_ne!(code, 0, "未授予的目的地必须拒绝");
    assert!(
        stderr.contains("DISPATCH_TARGET_UNAUTHORIZED"),
        "stderr: {stderr}"
    );
    assert_eq!(table_count(&path, "delivery_dispatches"), 0);
    assert_eq!(table_count(&path, "outbox_deliveries"), 0);
    assert_eq!(table_count(&path, "audit_events"), 1, "一次拒绝留一行审计");
    assert_eq!(
        sql_text(&path, "SELECT decision FROM audit_events"),
        "denied"
    );
    assert_eq!(
        sql_text(&path, "SELECT action FROM audit_events"),
        "create-dispatch"
    );
    assert_eq!(
        sql_text(&path, "SELECT basis FROM audit_events"),
        "create-dispatch:DISPATCH_TARGET_UNAUTHORIZED"
    );
    assert_eq!(
        sql_text(&path, "SELECT actor_id FROM audit_events"),
        CLI_USER
    );

    let (code, _, stderr) = run_as(CLI_USER, &dispatch_args(desc));
    assert_eq!(code, 0, "拒绝留痕之后仍应能正常受理：{stderr}");
    assert_eq!(table_count(&path, "delivery_dispatches"), 1);
    assert_eq!(
        audit_count(&path, "decision = 'denied'"),
        1,
        "成功写入不该再添拒绝行"
    );
}

#[test]
fn dispatch_rejects_a_missing_required_flag() {
    let path = db_path();
    seed_dispatch_ready(&path);
    let host = start_host(&path);
    let desc = host.descriptor();
    let (code, _stdout, stderr) = run_as(
        CLI_USER,
        &[
            "tracking",
            "dispatch",
            "--descriptor",
            desc,
            "--id",
            "dt-1",
            "--target",
            "t-1",
            "--project",
            "project-1",
            "--artifact-revision",
            "art-rev-1",
            "--verdict",
            "covered",
            "--channel",
            "deploy",
            "--dest-environment",
            "prod",
            "--dest-identity",
            "cluster-a",
        ],
    );
    assert_ne!(code, 0, "缺判定证据修订必须拒绝");
    assert!(stderr.contains("--verdict-evidence"), "stderr: {stderr}");
    assert_eq!(table_count(&path, "delivery_dispatches"), 0);
    assert_eq!(table_count(&path, "outbox_deliveries"), 0);
}

#[test]
fn dispatch_check_ready_says_nothing_was_sent() {
    let path = db_path();
    seed_dispatch_ready(&path);
    let host = start_host(&path);
    let desc = host.descriptor();
    let (code, stdout, stderr) = run_as(CLI_USER, &dispatch_args(desc));
    assert_eq!(code, 0, "stderr: {stderr}");
    let accepted: serde_json::Value = serde_json::from_str(&stdout).expect("受理 JSON");
    let id = accepted["dispatch_id"].as_str().expect("dispatch_id");
    let (code, stdout, stderr) = run_as(
        CLI_USER,
        &[
            "tracking",
            "dispatch-check",
            "--descriptor",
            desc,
            "--dispatch",
            id,
            "--json",
        ],
    );
    assert_eq!(code, 0, "stderr: {stderr}");
    let check: serde_json::Value = serde_json::from_str(&stdout).expect("重验 JSON");
    assert_eq!(check["ready"], serde_json::json!(true));
    assert_eq!(check["status"], serde_json::json!("prepared"));
    assert!(
        check["note"]
            .as_str()
            .is_some_and(|note| note.contains("未外发")),
        "{stdout}"
    );
    assert_eq!(table_count(&path, "outbox_deliveries"), 0);
}

#[test]
fn dispatch_check_blocks_when_the_channel_policy_is_disabled() {
    let path = db_path();
    seed_dispatch_ready(&path);
    let host = start_host(&path);
    let desc = host.descriptor();
    let (code, stdout, stderr) = run_as(CLI_USER, &dispatch_args(desc));
    assert_eq!(code, 0, "stderr: {stderr}");
    let accepted: serde_json::Value = serde_json::from_str(&stdout).expect("受理 JSON");
    let id = accepted["dispatch_id"].as_str().expect("dispatch_id");
    // 改库要先停宿主：宿主持着写连接，绕过它改库会让「凭什么是这个状态」说不清。
    host.stop();
    let conn = rusqlite::Connection::open(&path).expect("打开库");
    conn.execute(
        "UPDATE project_channel_policies SET enabled = 0 WHERE channel = 'deploy'",
        [],
    )
    .expect("关闭通道");
    drop(conn);
    let host = start_host(&path);
    let desc = host.descriptor();
    let (code, _stdout, stderr) = run_as(
        CLI_USER,
        &[
            "tracking",
            "dispatch-check",
            "--descriptor",
            desc,
            "--dispatch",
            id,
            "--json",
        ],
    );
    assert_ne!(code, 0, "策略失效必须阻断");
    assert!(stderr.contains("DISPATCH_BLOCKED"), "stderr: {stderr}");
    assert_eq!(
        sql_text(&path, "SELECT status FROM delivery_dispatch_reviews"),
        "pending-review"
    );
    assert_eq!(table_count(&path, "outbox_deliveries"), 0);
    assert_eq!(audit_count(&path, "action = 'block-dispatch'"), 1);
    assert_eq!(
        audit_count(&path, "decision = 'denied'"),
        0,
        "阻断不是回滚式拒绝"
    );

    let (code, _stdout, stderr) = run_as(
        CLI_USER,
        &[
            "tracking",
            "dispatch-check",
            "--descriptor",
            desc,
            "--dispatch",
            id,
            "--json",
        ],
    );
    assert_ne!(code, 0, "已待复核不得再改状态");
    assert!(stderr.contains("DISPATCH_INTENT_STATE"), "stderr: {stderr}");
    assert_eq!(
        sql_text(&path, "SELECT status FROM delivery_dispatch_reviews"),
        "pending-review",
        "第二次不得改写已待复核"
    );
    assert_eq!(
        audit_count(&path, "action = 'block-dispatch' AND decision = 'allowed'"),
        1,
        "阻断审计只有第一次那条"
    );
    assert_eq!(
        audit_count(&path, "decision = 'denied'"),
        1,
        "已待复核是零写入拒绝，要补 denied"
    );
}

#[test]
fn a_refused_dispatch_check_leaves_a_denial_audit_and_no_state_change() {
    let path = db_path();
    seed(&path);
    let host = start_host(&path);
    let desc = host.descriptor();
    let (code, _, stderr) = run_as(
        CLI_USER,
        &[
            "tracking",
            "dispatch-check",
            "--descriptor",
            desc,
            "--dispatch",
            "disp-missing",
            "--json",
        ],
    );
    assert_ne!(code, 0, "不存在的意图必须被拒");
    assert!(
        stderr.contains("DISPATCH_INTENT_NOT_FOUND"),
        "拒绝要给稳定码：{stderr}"
    );
    assert_eq!(table_count(&path, "delivery_dispatch_reviews"), 0);
    assert_eq!(audit_count(&path, "action = 'block-dispatch'"), 1);
    assert_eq!(
        sql_text(&path, "SELECT decision FROM audit_events"),
        "denied"
    );
}

#[test]
fn tracking_versions_lists_gaps_without_inferring_dispatch() {
    let path = db_path();
    seed(&path);
    let db = path.to_string_lossy().to_string();
    let (code, stdout, stderr) = run(&[
        "tracking", "versions", "--db", &db, "--id", "dt-1", "--target", "t-1",
    ]);
    assert_eq!(code, 0, "stderr={stderr}");
    assert!(stdout.contains("版本证据"), "{stdout}");
    assert!(
        stdout.contains("生效哪版（delivery_observations）found"),
        "{stdout}"
    );
    assert!(
        stdout.contains("验收过哪版（acceptances）absent"),
        "{stdout}"
    );
    assert!(
        stdout.contains("分发过哪版（delivery_dispatches）absent"),
        "{stdout}"
    );
    assert!(stdout.contains("缺口：验收过哪版、分发过哪版"), "{stdout}");
    assert!(!stdout.contains("已覆盖"), "{stdout}");

    let (code, stdout, stderr) = run(&[
        "tracking", "versions", "--db", &db, "--id", "dt-1", "--target", "t-1", "--json",
    ]);
    assert_eq!(code, 0, "stderr={stderr}");
    let value: serde_json::Value = serde_json::from_str(stdout.trim()).expect("JSON");
    assert_eq!(value["effective"]["availability"], "found");
    assert_eq!(value["effective"]["versions"][0]["revision"], "rev-1");
    assert_eq!(value["accepted"]["availability"], "absent");
    assert_eq!(value["dispatched"]["availability"], "absent");
}

#[test]
fn tracking_versions_shows_accepted_and_dispatched_revisions() {
    let path = db_path();
    seed_dispatch_ready(&path);
    // 受理走宿主；`versions` 还是只读直连（5.2 才迁），所以先让宿主退场再读。
    let host = start_host(&path);
    let desc = host.descriptor();
    let (code, _stdout, stderr) = run_as(CLI_USER, &dispatch_args(desc));
    assert_eq!(code, 0, "stderr: {stderr}");
    host.stop();
    let db = path.to_string_lossy().to_string();
    let (code, stdout, stderr) = run(&[
        "tracking", "versions", "--db", &db, "--id", "dt-1", "--target", "t-1", "--json",
    ]);
    assert_eq!(code, 0, "stderr={stderr}");
    let value: serde_json::Value = serde_json::from_str(stdout.trim()).expect("JSON");
    assert_eq!(value["accepted"]["availability"], "found");
    assert_eq!(value["accepted"]["versions"][0]["revision"], "rev-1");
    assert_eq!(value["dispatched"]["availability"], "found");
    assert_eq!(value["dispatched"]["versions"][0]["revision"], "rev-1");
    assert_eq!(value["effective"]["availability"], "found");
    assert_eq!(value["effective"]["versions"][0]["revision"], "rev-1");
}

#[test]
fn tracking_versions_refuses_an_unknown_target() {
    let path = db_path();
    seed(&path);
    let db = path.to_string_lossy().to_string();
    let (code, stdout, stderr) = run(&[
        "tracking",
        "versions",
        "--db",
        &db,
        "--id",
        "dt-1",
        "--target",
        "t-unknown",
    ]);
    assert_ne!(code, 0, "stdout={stdout}");
    assert!(
        stderr.contains("没有跟踪项 dt-1 的目标 t-unknown"),
        "{stderr}"
    );
}

// ---------------------------------------------------------------------------
// P11 2.2 / MP-T6：`bod tracking deploy-correct`
//
// 这一组钉三件：受理不外发、原行不被改写、拒绝留痕。第一条分支（原动作结果未知）
// 在库里造得出来（outbox 到 delivery_dispatches 没有外键），所以照实测，不跳过。
// ---------------------------------------------------------------------------

fn seed_second_acceptance(path: &Path) {
    let conn = rusqlite::Connection::open(path).expect("应能打开库");
    conn.execute_batch(
        "INSERT INTO artifacts (uid, company_id, project_id, kind, title, owner_id, created_at_ms)
         VALUES ('art-2', 'company-default', 'project-1', 'report', '修复包 v2', 'cli-actor', 1);
         INSERT INTO acceptances (acceptance_id, company_id, artifact_id, work_package_revision,
            input_baseline, artifact_revision, verification_rules, target_environment,
            decision, actor_id, accepted_at_ms)
         VALUES ('acc-2', 'company-default', 'art-2', 'wp-1', 'base-1',
            'art-rev-2', 'smoke', 'prod', 'accepted', 'cli-actor', 1300);",
    )
    .expect("第二次验收应可写入");
}

fn deploy_correct_args<'a>(
    desc: &'a str,
    dispatch_id: &'a str,
    revision: &'a str,
    grant: &'a str,
    approval: Option<&'a str>,
    key: &'a str,
) -> Vec<&'a str> {
    let mut args = vec![
        "tracking",
        "deploy-correct",
        "--descriptor",
        desc,
        "--dispatch",
        dispatch_id,
        "--revision",
        revision,
        "--grant",
        grant,
        "--key",
        key,
        "--json",
    ];
    if let Some(approval) = approval {
        args.extend(["--approval", approval]);
    }
    args
}

/// 受理一次分发并取回它的 ID：纠正要以它为原动作。
///
/// 受理与纠正现在走同一个宿主（切片 1 / 5.1 最后一条也搬完了），所以这里只在
/// 已经起好的宿主上跑一次分发，宿主由调用方持有。
fn accept_one_dispatch(desc: &str) -> String {
    let (code, stdout, stderr) = run_as(CLI_USER, &dispatch_args(desc));
    assert_eq!(code, 0, "stderr: {stderr}");
    let value: serde_json::Value = serde_json::from_str(&stdout).expect("应输出合法 JSON");
    value["dispatch_id"]
        .as_str()
        .expect("dispatch_id 应为字符串")
        .to_string()
}

#[test]
fn deploy_correct_records_the_correction_without_outbound_or_rewriting_the_original() {
    let path = db_path();
    seed_dispatch_ready(&path);
    seed_second_acceptance(&path);
    let host = start_host(&path);
    let desc = host.descriptor();
    let dispatch_id = accept_one_dispatch(desc);

    let args = deploy_correct_args(
        desc,
        dispatch_id.as_str(),
        "art-rev-2",
        "dgr-cli-1",
        Some("dap-cli-1"),
        "k-1",
    );
    let (code, stdout, stderr) = run_as(CLI_USER, &args);
    assert_eq!(code, 0, "stderr: {stderr}");
    let value: serde_json::Value = serde_json::from_str(&stdout).expect("应输出合法 JSON");
    assert!(
        value["correction_id"]
            .as_str()
            .is_some_and(|id| id.starts_with("dcr-")),
        "{stdout}"
    );
    assert_eq!(value["replayed"], serde_json::json!(false));
    assert_eq!(
        value["original_dispatch_id"],
        serde_json::json!(dispatch_id)
    );
    assert_eq!(value["target_id"], serde_json::json!("t-1"));
    assert_eq!(value["dest_identity"], serde_json::json!("cluster-a"));
    assert_eq!(
        value["outbound"],
        serde_json::json!("none"),
        "受理纠正不写台账：本仓没有渠道调用点"
    );

    assert_eq!(table_count(&path, "delivery_deploy_corrections"), 1);
    assert_eq!(table_count(&path, "outbox_deliveries"), 0);
    assert_eq!(
        sql_text(&path, "SELECT artifact_revision FROM delivery_dispatches"),
        "rev-1",
        "纠正不得回头改原动作的版本"
    );
    assert_eq!(
        table_count(
            &path,
            "audit_events WHERE action = 'create-deploy-correction'"
        ),
        1
    );

    // 同一幂等键重放：不新增行，也不再写一条审计。
    let (code, stdout, stderr) = run_as(CLI_USER, &args);
    assert_eq!(code, 0, "stderr: {stderr}");
    let replay: serde_json::Value = serde_json::from_str(&stdout).expect("重放 JSON");
    assert_eq!(replay["replayed"], serde_json::json!(true));
    assert_eq!(replay["correction_id"], value["correction_id"]);
    assert_eq!(table_count(&path, "delivery_deploy_corrections"), 1);
    assert_eq!(
        table_count(
            &path,
            "audit_events WHERE action = 'create-deploy-correction'"
        ),
        1,
        "重放不是一次新的登记"
    );
}

#[test]
fn deploy_correct_reports_a_missing_original_dispatch() {
    let path = db_path();
    seed_dispatch_ready(&path);
    let host = start_host(&path);
    let args = deploy_correct_args(
        host.descriptor(),
        "disp-does-not-exist",
        "art-rev-2",
        "dgr-cli-1",
        Some("dap-cli-1"),
        "k-1",
    );
    let (code, _stdout, stderr) = run_as(CLI_USER, &args);
    assert_ne!(code, 0, "原动作不存在必须拒绝");
    assert!(
        stderr.contains("DEPLOY_CORRECTION_ORIGINAL_NOT_FOUND"),
        "要带对象前缀码，下一步才知道是抄错了 ID：{stderr}"
    );
    assert_eq!(table_count(&path, "delivery_deploy_corrections"), 0);
    assert_eq!(
        table_count(
            &path,
            "audit_events WHERE action = 'create-deploy-correction' AND decision = 'denied'"
        ),
        1,
        "宿主侧的零写入拒绝也要在事务外留一行 denied"
    );
}

#[test]
fn deploy_correct_refuses_a_dispatch_whose_outcome_is_unknown() {
    let path = db_path();
    seed_dispatch_ready(&path);
    seed_second_acceptance(&path);
    // 造「结果未知」要直写库，而宿主握着写锁：先起宿主受理，再停它补那行。
    let dispatch_id = {
        let host = start_host(&path);
        accept_one_dispatch(host.descriptor())
    };
    // 本仓没有分发外发路径，所以「结果未知」只能用一行出站记录来造。
    // 判定本来就查 outbox（design D8），因此这不是绕过实现，而是构造它要看的事实。
    let conn = rusqlite::Connection::open(&path).expect("应能打开库");
    conn.execute_batch(&format!(
        "INSERT INTO outbox_deliveries (event_or_command_id, destination_id, company_id,
             queue_key, request_digest, status, attempts, next_due_at_ms, created_at_ms)
         VALUES ('{dispatch_id}', 'cluster-a', 'company-default', 'q', 'd', 'unknown', 1, 0, 10)"
    ))
    .expect("出站记录");

    let host = start_host(&path);
    let args = deploy_correct_args(
        host.descriptor(),
        dispatch_id.as_str(),
        "art-rev-2",
        "dgr-cli-1",
        Some("dap-cli-1"),
        "k-1",
    );
    let (code, _stdout, stderr) = run_as(CLI_USER, &args);
    assert_ne!(code, 0, "原动作结果未知时必须拒绝");
    assert!(
        stderr.contains("DEPLOY_CORRECTION_ORIGINAL_UNKNOWN"),
        "stderr: {stderr}"
    );
    assert!(
        stderr.contains("对账"),
        "要提示先对账，不能只说被拒：{stderr}"
    );
    assert_eq!(table_count(&path, "delivery_deploy_corrections"), 0);
    assert_eq!(
        table_count(
            &path,
            "audit_events WHERE action = 'create-deploy-correction' AND decision = 'denied'"
        ),
        1,
        "拒绝要在事务外留一行 denied"
    );
}

#[test]
fn deploy_correct_rejects_an_inactive_grant_with_zero_rows() {
    let path = db_path();
    seed_dispatch_ready(&path);
    seed_second_acceptance(&path);
    let dispatch_id = {
        let host = start_host(&path);
        accept_one_dispatch(host.descriptor())
    };
    // 停用授予同样要直写库：宿主在跑就握着写锁。
    let conn = rusqlite::Connection::open(&path).expect("应能打开库");
    conn.execute_batch("UPDATE dispatch_target_grants SET active = 0")
        .expect("停用授予");

    let host = start_host(&path);
    let args = deploy_correct_args(
        host.descriptor(),
        dispatch_id.as_str(),
        "art-rev-2",
        "dgr-cli-1",
        Some("dap-cli-1"),
        "k-1",
    );
    let (code, _stdout, stderr) = run_as(CLI_USER, &args);
    assert_ne!(code, 0, "停用的授予不得用于纠正");
    assert!(
        stderr.contains("DEPLOY_CORRECTION_GRANT_NOT_LIVE"),
        "stderr: {stderr}"
    );
    assert_eq!(table_count(&path, "delivery_deploy_corrections"), 0);
    assert_eq!(table_count(&path, "outbox_deliveries"), 0);
}

#[test]
fn deploy_correct_refuses_to_take_a_target_or_a_destination() {
    let path = db_path();
    let descriptor = path.with_extension("host").join("host.endpoint.json");
    let desc = descriptor.to_string_lossy().to_string();
    // 参数解析阶段就拒，不必先把原动作读出来，也不必真有宿主：
    // 这两类参数在语义上就不该存在。
    let (code, _stdout, stderr) = run_as(
        CLI_USER,
        &[
            "tracking",
            "deploy-correct",
            "--descriptor",
            desc.as_str(),
            "--dispatch",
            "disp-any",
            "--revision",
            "art-rev-1",
            "--grant",
            "dgr-cli-1",
            "--key",
            "k-1",
            "--target",
            "t-2",
        ],
    );
    assert_ne!(code, 0, "纠正不得另指定目标");
    assert!(
        stderr.contains("不接受目标或目的地参数") || stderr.contains("不接受 --target"),
        "要说明为什么拒：{stderr}"
    );
    assert!(
        !path.exists(),
        "参数被拒时连库都不该打开：这条命令已经没有第二把写连接"
    );
}
