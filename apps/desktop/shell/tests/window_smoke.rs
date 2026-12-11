//! 真窗口冒烟（P0 出口 5 的后一半）：开一个真 Tauri 窗口，由宿主侧驱动 DOM。
//!
//! 为什么不并入 `cargo test --workspace`：`apps/desktop/shell` 是独立 workspace
//! （tauri 依赖图约 427 个包），而且这条用例需要真 WebView2 与真窗口——无显示环境
//! 或容器里会挂。**它明确不是 CI 门禁**，跑法：
//!
//! ```text
//! cargo test --manifest-path apps/desktop/shell/Cargo.toml --test window_smoke -- --nocapture
//! ```
//!
//! 夹具与 `crates/bod/tests/delivery_read_e2e.rs` 同法：真库、真宿主、真 CLI 写入。
//! 唯一在进程内做的是「先建库」——宿主拒绝替不存在的库建 schema，而这一句与其它
//! e2e 用的是同一个入口（`SqliteStore::open`）。

use std::fs;
use std::io::{Read, Write};
use std::net::TcpStream;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Output, Stdio};
use std::time::{Duration, Instant};

use bod_app::config::BodConfig;
use bod_app::store::SqliteStore;
use serde_json::{Value, json};

const COMPANY: &str = "company-default";
const PROJECT: &str = "project-1";
const CHANNEL: &str = "channel-local";

/// 真窗口跑完一次要多久：页面加载 + 四五个交互 + 轮询余量。
const REPORT_WAIT: Duration = Duration::from_secs(240);

#[test]
fn real_window_renders_three_screens_and_imports_an_assignment() {
    let fixture = Fixture::start("view");
    fixture.seed_deliverable();
    let report = fixture.run_window("view");

    assert_eq!(
        report["ok"],
        json!(true),
        "冒烟未通过：{}",
        report["failure"]
    );

    let steps = report["steps"].as_array().expect("报告里必须有步骤");
    let find = |name: &str| {
        steps
            .iter()
            .find(|step| step["name"] == json!(name))
            .unwrap_or_else(|| panic!("报告里缺步骤 {name}：{steps:?}"))
    };

    // 交办：真输入框、真按钮、真回执。回执里的跟踪项 ID 是宿主发的，不是页面编的。
    let import = find("assign_import");
    assert_eq!(import["ok"], json!(true), "{import}");
    let receipt = import["detail"]["receipt"]
        .as_array()
        .expect("导入回执应为数组");
    assert!(
        receipt
            .iter()
            .any(|line| line.as_str().unwrap_or_default().contains("宿主引用 dt-")),
        "回执里没有宿主发的跟踪项 ID：{receipt:?}"
    );

    // 交付物：夹具预置了一条挂了目标的事实，所以这一屏必须真有行、且点开有详情。
    let deliverables = find("deliverables_view");
    assert_eq!(deliverables["ok"], json!(true), "{deliverables}");
    assert!(
        deliverables["detail"]["rows"].as_u64().unwrap_or(0) >= 1,
        "交付物一屏没有行，等于没验证到列表接线：{deliverables}"
    );
    assert_eq!(
        deliverables["detail"]["has_detail"],
        json!(true),
        "点开交付物没有详情卡片：{deliverables}"
    );

    // 待我决定：今天允许是空列表，但不允许「一直停在读取中」。
    let decisions = find("decisions_view");
    assert_eq!(decisions["ok"], json!(true), "{decisions}");

    // 2.1：有行就必须有「动词 · 对象」的首行，且一条行一个首行。
    // 这条读的是真 WebView 里的 DOM，不是 SSR 出来的字符串。
    let rows = decisions["detail"]["rows"].as_u64().unwrap_or(0);
    // 读数入账：`--nocapture` 时把这一屏的真窗口读数打出来，省得「通过」只有一行绿字。
    eprintln!("decisions_view: {}", decisions["detail"]);
    let first_lines = decisions["detail"]["first_lines"]
        .as_array()
        .cloned()
        .unwrap_or_default();
    assert_eq!(
        first_lines.len() as u64,
        rows,
        "首行数量与列表行数不一致（有行没画画，或画了看不到）：{decisions}"
    );
    for line in &first_lines {
        let text = line.as_str().unwrap_or_default();
        assert!(
            text.contains(" · "),
            "首行不是「动词 · 对象」：{text}（{decisions}）"
        );
    }

    // 2.3：五节点的一句话结论在真 WebView2 里也要看得见，不能只活在 SSR 字符串里。
    // 当前夹具里没有对端送达回执，所以只允许「待裁定」或「已答复，接续待确认」，
    // 不允许真窗口把缺证据的格子说成「已核验」。
    let timelines = decisions["detail"]["timeline_headlines"]
        .as_array()
        .cloned()
        .unwrap_or_default();
    assert_eq!(
        timelines.len() as u64,
        rows,
        "每条待决都要有时间线结论（有行没结论，或结论没进 DOM）：{decisions}"
    );
    for value in &timelines {
        let text = value.as_str().unwrap_or_default();
        assert!(
            !text.is_empty() && (text.contains("待裁定") || text.contains("接续待确认")),
            "时间线结论不允许把缺证据写成已核验：{text}（{decisions}）"
        );
    }

    // 2.3 ⑤：逐格 DOM 在真 WebView2 里点开后也要成立，不能只活在 SSR 字符串里。
    // 默认夹具没有对端回执、接续观察、核验结论与更正，所以后三格必须停在 pending。
    let expanded = find("decisions_timeline_expanded");
    assert_eq!(expanded["ok"], json!(true), "{expanded}");
    let toggles = expanded["detail"]["toggles"].as_u64().unwrap_or(0);
    assert_eq!(
        toggles, rows,
        "每条待决都要有可展开的「为什么需要我」：{expanded}"
    );
    let nodes = expanded["detail"]["nodes"]
        .as_array()
        .cloned()
        .unwrap_or_default();
    assert_eq!(
        nodes.len() as u64,
        rows * 5,
        "每条待决展开后必须正好五个节点：{expanded}"
    );
    const NODE_IDS: [&str; 5] = [
        "issue-registered",
        "decision-resolved",
        "delivered",
        "execution-resumed",
        "result-verified",
    ];
    for (index, node) in nodes.iter().enumerate() {
        let slot = index % 5;
        assert_eq!(
            node["id"],
            json!(NODE_IDS[slot]),
            "节点顺序被改过：第 {index} 格 {node}"
        );
        let state = node["state"].as_str().unwrap_or_default();
        let text = node["text"].as_str().unwrap_or_default();
        if slot >= 2 {
            assert_eq!(
                state, "pending",
                "默认夹具没有送达/接续/核验事实，第 {index} 格不得写成已确认：{node}"
            );
            assert_eq!(
                node["unknown"],
                json!("true"),
                "缺证据的格子要标未知：{node}"
            );
        }
        // 文案里的状态标签必须与 DOM 属性一致。不查「已核验」子串：证明范围那句
        // 「不证明结果已核验」是诚实的否定句，子串断言会把它误判成肯定。
        let label = match state {
            "confirmed" => "已确认",
            "pending" => "待确认",
            "terminated" => "已终止",
            _ => "状态未知",
        };
        assert!(
            text.contains(&format!(" · {label}｜")),
            "文案状态与 data-node-state 不一致：{node}"
        );
        if slot == 2 {
            assert!(
                text.contains("不把受理写成送达"),
                "送达格要说清宿主受理不等于对端送达：{node}"
            );
        }
        if slot == 4 {
            assert!(
                text.contains("结果核验未知"),
                "核验格要说清没有可核对的结论：{node}"
            );
        }
    }

    // 2.1 + 3.1：证据段四行在真 DOM 里必须是真读数。
    // 第三行「证明范围」读时间线已证实节点的 scope；第四行「上下文引用」读 3.1 前置，
    // 夹具里没登记过，所以必须是「未登记（宿主查过，这条没有）」——已知事实，不标未知。
    let evidence_rows = expanded["detail"]["evidence"]
        .as_array()
        .cloned()
        .unwrap_or_default();
    assert_eq!(
        evidence_rows.len() as u64,
        rows * 4,
        "证据段每条待决应有四行（摘要 / 修订 / 证明范围 / 上下文引用）：{expanded}"
    );
    for (index, line) in evidence_rows.iter().enumerate() {
        match index % 4 {
            2 => {
                let text = line["text"].as_str().unwrap_or_default();
                assert!(
                    text.starts_with("证明范围"),
                    "证据段第三行应当是证明范围：{line}"
                );
                assert!(
                    line["unknown"].is_null(),
                    "证明范围读了时间线里已证实节点的 scope，不该报未知：{line}"
                );
                assert!(
                    !text.contains("列表未给出") && !text.contains("时间线里没有已证实的节点"),
                    "证明范围不得写成「没给」：{line}"
                );
            }
            3 => {
                let text = line["text"].as_str().unwrap_or_default();
                assert!(
                    text.contains("上下文引用：未登记"),
                    "夹具没登记引用，这一行必须说「查过、没有」：{line}"
                );
                assert!(
                    line["unknown"].is_null(),
                    "「查过、没有」是已知事实，不该标成未知：{line}"
                );
            }
            _ => {}
        }
    }

    // CSP 在真窗口里真的挡住了页面里的内联脚本（此前只到「配置被接受」）。
    let csp = find("csp_blocks_inline_script");
    assert_eq!(csp["ok"], json!(true), "{csp}");
    assert_eq!(
        csp["detail"]["inline_script"],
        json!("blocked"),
        "内联脚本没有被拦住，等于 `script-src 'self'` 在真窗口里没生效：{csp}"
    );

    // 会话密钥不得出现在 DOM 里。
    let leak = find("session_key_not_in_dom");
    assert_eq!(leak["ok"], json!(true), "{leak}");
    assert_eq!(leak["detail"]["key_present"], json!(false), "{leak}");

    // 1.4/1.5 的设置页入口：真 DOM 里有处置区、只读预览入口与「尚未读取」提示；
    // 没有预览时不得出现可确认的按钮（确认话术以「确认：」开头）。
    let settings = find("settings_disposal_entry");
    assert_eq!(settings["ok"], json!(true), "{settings}");
    eprintln!("settings_disposal_entry: {}", settings["detail"]);
    let headings = settings["detail"]["headings"]
        .as_array()
        .cloned()
        .unwrap_or_default();
    assert!(
        headings
            .iter()
            .any(|h| h.as_str().unwrap_or_default() == "材料处置"),
        "设置页没有材料处置区：{settings}"
    );
    let buttons = settings["detail"]["buttons"]
        .as_array()
        .cloned()
        .unwrap_or_default();
    assert!(
        buttons
            .iter()
            .any(|b| b.as_str().unwrap_or_default() == "读取影响预览"),
        "没有只读预览入口：{settings}"
    );
    assert!(
        !buttons
            .iter()
            .any(|b| b.as_str().unwrap_or_default().starts_with("确认：")),
        "未读预览就出现确认按钮：{settings}"
    );
    let empty = settings["detail"]["empty"]
        .as_array()
        .cloned()
        .unwrap_or_default();
    assert_eq!(empty.len(), 1, "未读预览时应有一条诚实提示：{settings}");
    assert!(
        empty[0]
            .as_str()
            .unwrap_or_default()
            .contains("尚未读取预览"),
        "提示没有说清当前状态：{settings}"
    );
}

/// 真窗口走主体令牌：长期凭据由壳读、短期令牌只进内存，DOM 与审计都能对上。
#[test]
fn real_window_uses_subject_token_and_keeps_it_out_of_dom() {
    let fixture = Fixture::start("subject");
    fixture.seed_deliverable();
    let credential = fixture.issue_subject("window-subject");
    let report = fixture.run_window_with("view", Some(&credential));
    assert_eq!(
        report["ok"],
        json!(true),
        "主体令牌冒烟未通过：{}",
        report["failure"]
    );

    let steps = report["steps"].as_array().expect("报告里必须有步骤");
    let find = |name: &str| {
        steps
            .iter()
            .find(|step| step["name"] == json!(name))
            .unwrap_or_else(|| panic!("报告里缺步骤 {name}：{steps:?}"))
    };

    let leak = find("session_key_not_in_dom");
    assert_eq!(leak["ok"], json!(true), "{leak}");
    assert_eq!(
        leak["detail"]["subject_tokens_checked"],
        json!(1),
        "真窗口没有换出主体令牌，这条等于没验：{leak}"
    );
    assert_eq!(
        leak["detail"]["subject_token_present"],
        json!(false),
        "主体令牌出现在 DOM 里：{leak}"
    );

    // 窗口里那次导入的审计主体必须是令牌主体，不是宿主账户。
    let store =
        SqliteStore::open_existing_readonly(&fixture.root.join("bod.db"), &BodConfig::default())
            .expect("应能只读挂载");
    let events = store.latest_audit_events(COMPANY, 200).expect("应能读审计");
    let actor = events
        .iter()
        .find(|record| record.event.action.as_str() == "import-source")
        .map(|record| record.event.actor.as_str().to_string());
    assert_eq!(
        actor.as_deref(),
        Some("window-subject"),
        "窗口写入的审计主体不是令牌主体：{actor:?}"
    );
}

/// 切片 1 的完整提交链：导入 → 补证 → 草稿 → 提交意图。
///
/// 两道缺口先后被撞出来、先后被修：
/// ① `import_artifact` 收下 `targets` 却不建目标行（保存草稿必回 `DELIVERY_TARGET_NOT_IN_TRACKING`）；
/// ② 装配草稿要求目标有证据修订，而界面上没有登记观察的入口（实跑回 `DRAFT_NO_EVIDENCE`）。
/// 现在第 2 张卡片是「登记补证」，走的是**人工补证**（`manual-evidence`）——
/// 不是连接器部署观察：后者的来源修订行 HTTP 导入不写（报告 §五），补证走它必然 422，
/// 那是另一条独立缺口，不在本链的判定范围内。
///
/// `assign_submit` 的读数是 `accepted` / `rejected` 两种。**只有 `accepted` 才算走通**：
/// 界面如实报错也是一种「没说谎」，但那不是「做成了」——所以这里单独钉住 outcome，
/// 不靠 `report.ok` 混过去。
///
/// 它只证明「界面 + 服务端把这条链走完」，不证明覆盖结论成立：
/// 目标的人群与开关仍没有写入入口，判定会停在 `population-unknown`（见报告第六节）。
#[test]
fn full_submit_chain_from_the_window() {
    let fixture = Fixture::start("full");
    fixture.seed_deliverable();
    let report = fixture.run_window("full");
    assert_eq!(
        report["ok"],
        json!(true),
        "完整提交链未通过：{}",
        report["failure"]
    );

    let steps = report["steps"].as_array().expect("报告里必须有步骤");
    let find = |name: &str| {
        steps
            .iter()
            .find(|step| step["name"] == json!(name))
            .unwrap_or_else(|| panic!("报告里缺步骤 {name}：{steps:?}"))
    };

    // 每一步都得在，并且按顺序走的是「补证 → 草稿」而不是「直接草稿」。
    let names: Vec<&str> = steps
        .iter()
        .filter_map(|step| step["name"].as_str())
        .collect();
    for expected in [
        "assign_import",
        "assign_observe",
        "assign_draft",
        "assign_submit",
    ] {
        assert!(names.contains(&expected), "缺步骤 {expected}：{names:?}");
    }

    // 补证回执必须来自宿主：ID 是宿主发的，不是页面编的。
    let observe = find("assign_observe");
    assert_eq!(observe["ok"], json!(true), "{observe}");
    assert!(
        observe["detail"]["notice"]
            .as_str()
            .unwrap_or_default()
            .contains("补证 obs-"),
        "补证没有落在任何一条观察上：{observe}"
    );

    // 草稿必须真的存下来（这一步不动出站）。
    let draft = find("assign_draft");
    assert_eq!(draft["ok"], json!(true), "{draft}");
    assert!(
        draft["detail"]["receipts"]
            .as_array()
            .is_some_and(|rows| rows
                .iter()
                .any(|row| row.as_str().unwrap_or_default().starts_with("草稿 draft-"))),
        "草稿没有保存：{draft}"
    );

    // 提交必须被受理。`rejected` 也是一种「界面没说谎」，但不是「做成了」。
    let submit = find("assign_submit");
    assert_eq!(
        submit["detail"]["outcome"],
        json!("accepted"),
        "提交没有被受理（界面如实报错，但这条路没走通）：{submit}"
    );
    assert!(
        submit["detail"]["notice"]
            .as_str()
            .unwrap_or_default()
            .contains("已受理 · 意图 send-"),
        "受理回执里没有发送意图：{submit}"
    );
}

struct Fixture {
    root: PathBuf,
    descriptor: PathBuf,
    address: String,
    session_key: String,
    host: Child,
}

impl Drop for Fixture {
    fn drop(&mut self) {
        let _ = self.host.kill();
        let _ = self.host.wait();
    }
}

impl Fixture {
    fn start(tag: &str) -> Fixture {
        let root = temp_dir(tag);
        let db = root.join("bod.db");
        let descriptor = root.join("host.endpoint.json");
        let dest = root.join("dest");
        fs::create_dir_all(&dest).expect("建目的地目录");

        // 宿主不替不存在的库建 schema；这一句与 `delivery_read_e2e.rs` 用的是同一个入口。
        drop(SqliteStore::open(&db, &BodConfig::default()).expect("建库应成功"));

        let mut host = Command::new(bod_bin())
            .args(["serve", "--db"])
            .arg(&db)
            .args(["--descriptor"])
            .arg(&descriptor)
            .args(["--listen", "127.0.0.1:0", "--bootstrap-admin"])
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .expect("应能启动 bod serve");

        let deadline = Instant::now() + Duration::from_secs(30);
        while Instant::now() < deadline {
            if let Ok(text) = fs::read_to_string(&descriptor)
                && let Ok(value) = serde_json::from_str::<Value>(&text)
                && let (Some(address), Some(token)) =
                    (value["address"].as_str(), value["handshake_token"].as_str())
            {
                // 描述文件里的 `handshake_token` 不是会话密钥：业务接口只认握手下发的
                // `session_key`。直接拿它当 Bearer 会得到 401 BOD_API_DENIED——
                // 这跟「没挂载」是同一个码，所以这里必须握一次手，不能靠猜。
                let (status, body) = post_json(
                    address,
                    "/_bod/handshake",
                    &json!({"handshake_token": token}),
                    None,
                );
                // 从这里到 Fixture 建好之间不能裸 panic：那个窗口里没人回收子进程。
                if status != 200 {
                    let _ = host.kill();
                    let _ = host.wait();
                    panic!("握手应成功：{body}");
                }
                let Some(session_key) = body["session_key"].as_str().map(str::to_string) else {
                    let _ = host.kill();
                    let _ = host.wait();
                    panic!("握手没有下发会话密钥：{body}");
                };
                let fixture = Fixture {
                    root: root.clone(),
                    descriptor: descriptor.clone(),
                    address: address.to_string(),
                    session_key,
                    host,
                };
                fixture.provision(&dest);
                return fixture;
            }
            std::thread::sleep(Duration::from_millis(100));
        }
        let _ = host.kill();
        let _ = host.wait();
        panic!("宿主 30 秒内没有写出描述文件：{}", descriptor.display());
    }

    /// 成员、发布操作人、本地渠道：三件事都必须经产品入口写，不在库里手抠。
    fn provision(&self, dest: &Path) {
        let principal = bod_app::host_handshake::local_principal_id()
            .expect("本机必须有可识别的主体（USERNAME / USER / LOGNAME）");
        self.grant_roles(&principal);
        // 渠道登记同样只走宿主：`channel register --db` 已删除（ADR-0011）。
        let channel = self.bod(&[
            "channel",
            "register",
            "--descriptor",
            self.descriptor.to_str().expect("描述文件路径"),
            "--project",
            PROJECT,
            "--channel-id",
            CHANNEL,
            "--path",
            dest.to_str().expect("目的地路径"),
            "--json",
        ]);
        assert!(
            channel.status.success(),
            "登记本地渠道失败：{}",
            String::from_utf8_lossy(&channel.stderr)
        );
    }

    /// 给一个主体项目成员与发布操作人资格。会员与操作人都是产品写入口。
    fn grant_roles(&self, principal: &str) {
        let member = self.bod(&[
            "member",
            "add",
            "--project",
            PROJECT,
            "--principal",
            principal,
            "--descriptor",
            self.descriptor.to_str().expect("描述文件路径"),
            "--json",
        ]);
        assert!(
            member.status.success(),
            "登记项目成员失败：{}",
            String::from_utf8_lossy(&member.stderr)
        );
        let operator = self.bod(&[
            "operator",
            "add",
            "--principal",
            principal,
            "--descriptor",
            self.descriptor.to_str().expect("描述文件路径"),
            "--json",
        ]);
        assert!(
            operator.status.success(),
            "登记发布操作人失败：{}",
            String::from_utf8_lossy(&operator.stderr)
        );
    }

    /// 给一个主体签发长期凭据，返回明文（只给壳用，测试不落盘）。
    fn issue_subject(&self, principal: &str) -> String {
        self.grant_roles(principal);
        let output = self.bod(&[
            "subject",
            "issue",
            "--principal",
            principal,
            "--descriptor",
            self.descriptor.to_str().expect("描述文件路径"),
            "--json",
        ]);
        assert!(
            output.status.success(),
            "签发主体凭据失败：{}",
            String::from_utf8_lossy(&output.stderr)
        );
        let value: Value = serde_json::from_slice(&output.stdout).expect("签发回执是 JSON");
        value["credential"]
            .as_str()
            .expect("签发回执有明文")
            .to_string()
    }

    /// 预置一条「跟踪项 + 一个客户目标」：交付物与详情的接线要有真事实才验得出来。
    ///
    /// 走的是产品写入口（导入 + 挂目标），不是直接写库——这条路径也是 V01 用的那条。
    fn seed_deliverable(&self) {
        let (status, body) = self.post(
            "/api/v1/delivery-tracking/imports",
            json!({
                "project_id": PROJECT,
                "source": {
                    "connection_id": "gh-1",
                    "object_type": "pull-request",
                    "object_id": "PR-seed",
                    "url": "acme/web#1",
                    "observed_at": "2026-12-01T00:00:00Z"
                },
                "targets": [{"customer_id": "acme", "environment": "prod"}],
                "acceptance": "登录偶发 500",
                "idempotency_key": "k-smoke-seed"
            }),
        );
        assert_eq!(status, 200, "预置导入失败：{body}");
        let tracking = body["tracking_id"]
            .as_str()
            .unwrap_or_else(|| panic!("导入没有跟踪项 ID：{body}"))
            .to_string();
        // 挂目标必须说明「挂的是哪条关系」：`LINK_REFERENCE_MISSING` 就是漏了这一格。
        let source_id = body["source_id"]
            .as_str()
            .unwrap_or_else(|| panic!("导入没有来源 ID：{body}"))
            .to_string();
        let (status, body) = self.post(
            &format!("/api/v1/delivery-tracking/{tracking}/links"),
            json!({
                "source_id": source_id,
                "targets": [{"customer_id": "acme", "environment": "prod"}],
                "expected_version": 1,
                "idempotency_key": "k-smoke-link"
            }),
        );
        assert_eq!(status, 200, "挂目标失败：{body}");
    }

    fn bod(&self, args: &[&str]) -> Output {
        Command::new(bod_bin())
            .args(args)
            .output()
            .expect("应能运行 bod CLI")
    }

    fn post(&self, path: &str, body: Value) -> (u16, Value) {
        post_json(&self.address, path, &body, Some(&self.session_key))
    }

    fn run_window(&self, mode: &str) -> Value {
        self.run_window_with(mode, None)
    }

    fn run_window_with(&self, mode: &str, credential: Option<&str>) -> Value {
        let report = self.root.join(format!("report-{mode}.json"));
        let _ = fs::remove_file(&report);
        let mut command = Command::new(env!("CARGO_BIN_EXE_bod-desktop-shell"));
        command
            .env("BOD_DESCRIPTOR", &self.descriptor)
            .env("BOD_SMOKE_REPORT", &report)
            .env("BOD_SMOKE_STEPS", mode)
            .env("BOD_SMOKE_TIMEOUT_MS", "180000")
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null());
        if let Some(credential) = credential {
            command.env("BOD_SUBJECT_CREDENTIAL", credential);
        }
        let mut shell = command.spawn().expect("应能启动桌面壳");

        let deadline = Instant::now() + REPORT_WAIT;
        while Instant::now() < deadline {
            if report.exists() {
                // 文件可能刚建还没写完：读到能解析为止。
                if let Ok(text) = fs::read_to_string(&report)
                    && let Ok(value) = serde_json::from_str::<Value>(&text)
                {
                    let _ = shell.kill();
                    let _ = shell.wait();
                    println!("{}", serde_json::to_string_pretty(&value).unwrap());
                    return value;
                }
            }
            if let Some(status) = shell.try_wait().expect("查询桌面壳退出状态") {
                // 退出前可能刚写完报告，最后再读取一次。
                if let Ok(text) = fs::read_to_string(&report)
                    && let Ok(value) = serde_json::from_str::<Value>(&text)
                {
                    return value;
                }
                panic!(
                    "桌面壳已退出（{status}），未写出有效报告：{}",
                    report.display()
                );
            }
            std::thread::sleep(Duration::from_millis(200));
        }
        let _ = shell.kill();
        let _ = shell.wait();
        panic!(
            "{} 秒内没有等到冒烟报告：{}",
            REPORT_WAIT.as_secs(),
            report.display()
        );
    }
}

/// 最小 HTTP/1.1 POST：宿主只监听回环，夹具不值得为此引一个客户端库。
fn post_json(address: &str, path: &str, body: &Value, bearer: Option<&str>) -> (u16, Value) {
    let body = body.to_string();
    let mut stream = TcpStream::connect(address).expect("应能连上宿主");
    stream
        .set_read_timeout(Some(Duration::from_secs(30)))
        .expect("设置读超时");
    let auth = bearer
        .map(|key| format!("Authorization: Bearer {key}\r\n"))
        .unwrap_or_default();
    let request = format!(
        "POST {path} HTTP/1.1\r\nHost: {address}\r\n{auth}Content-Type: application/json\r\nContent-Length: {len}\r\nConnection: close\r\n\r\n{body}",
        len = body.len(),
    );
    stream.write_all(request.as_bytes()).expect("写请求");
    let mut raw = Vec::new();
    stream.read_to_end(&mut raw).expect("读响应");
    let text = String::from_utf8_lossy(&raw);
    let status = text
        .split_whitespace()
        .nth(1)
        .and_then(|code| code.parse().ok())
        .unwrap_or(0);
    let payload = text.split("\r\n\r\n").nth(1).unwrap_or("{}");
    let parsed = serde_json::from_str(payload).unwrap_or_else(|_| json!({ "raw": payload }));
    (status, parsed)
}

fn temp_dir(tag: &str) -> PathBuf {
    let stamp = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|elapsed| elapsed.as_millis())
        .unwrap_or(0);
    let dir = std::env::temp_dir().join(format!("bod-window-smoke-{tag}-{stamp}"));
    fs::create_dir_all(&dir).expect("建临时目录");
    dir
}

/// 宿主二进制：`BOD_BIN` 优先，其次当前 target 目录，最后回落到主工作区的构建产物。
/// 宿主二进制。**两条候选路径都可能指向陈旧的二进制**：仓库根 `target/debug/bod.exe`
/// 可能是很久以前在主工作区编的（实测有一次是两天前的），它连当时的 schema 都不认，
/// 症状是「宿主 30 秒内没写出描述文件」——看着像夹具坏了，其实是在跑旧代码。
/// 跑之前先 `cargo build -p bod`，或显式给 `BOD_BIN` 指到刚编出来的那一个。
fn bod_bin() -> PathBuf {
    if let Some(path) = std::env::var_os("BOD_BIN") {
        return PathBuf::from(path);
    }
    let exe = if cfg!(windows) { "bod.exe" } else { "bod" };
    let mut candidates: Vec<PathBuf> = Vec::new();
    if let Some(dir) = std::env::var_os("CARGO_TARGET_DIR") {
        candidates.push(PathBuf::from(dir).join("debug").join(exe));
    }
    let manifest = PathBuf::from(env!("CARGO_MANIFEST_DIR"));
    candidates.push(manifest.join("../../../target/debug").join(exe));
    for candidate in candidates {
        if candidate.is_file() {
            return candidate;
        }
    }
    panic!("找不到 bod 宿主二进制：设 BOD_BIN，或先在主工作区 `cargo build -p bod`");
}
