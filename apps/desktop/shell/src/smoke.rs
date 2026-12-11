//! 真窗口冒烟驱动（P0 出口 5 的后一半）。
//!
//! 为什么要有它：三屏的 `load()` 接线此前只有 `vue-tsc` 与纯逻辑用例，
//! 「点开到底能不能看到」没有机器可读的证据。这里开一个**真窗口**（真 WebView2，
//! 不是 `tauri::test` 的 mock 运行时），由宿主侧注入脚本点真按钮、读真 DOM。
//!
//! 四条约束，都是为了不让它变成一台「自己给自己发绿灯」的机器：
//!
//! 1. **默认路径一行都不走**：只有设了 `BOD_SMOKE_REPORT` 才装载驱动。
//! 2. **页面只回答「现在 DOM 长什么样」，不回答「算不算通过」**：判定在调用方
//!    （`tests/window_smoke.rs`）手里，页面没有机会把失败说成成功。
//! 3. **会话密钥在 Rust 侧比对**：把它交回页面去查，等于为了查泄漏又多泄漏一次。
//! 4. **超时必留证据**：任何一步卡住都会写出报告并标明卡在哪一步，不静默退出。
//!
//! CSP 的实测也在这里：`script-src 'self'` 没有 `unsafe-eval`，所以页面世界里的
//! `eval` / `Function` 构造必须抛错。这条此前只到「配置被接受且能构建」。

use std::path::PathBuf;
use std::sync::{Mutex, OnceLock};
use std::time::{Duration, Instant};

use serde_json::{Value, json};
use tauri::{AppHandle, Manager, WebviewWindow, Wry};

/// 会话密钥（只在 Rust 侧用于泄漏比对，绝不进日志、绝不回页面）。
static SESSION_KEY: OnceLock<Option<String>> = OnceLock::new();

/// 壳换出来的短期令牌。同样只在 Rust 侧比对，不进页面、不进报告。
static SUBJECT_TOKENS: Mutex<Vec<String>> = Mutex::new(Vec::new());

/// 记下本次换出的令牌（只有冒烟模式）。令牌只用于 DOM 泄漏比对。
pub fn record_subject_token(token: &str) {
    if !requested() {
        return;
    }
    if let Ok(mut tokens) = SUBJECT_TOKENS.lock()
        && !tokens.iter().any(|existing| existing == token)
    {
        tokens.push(token.to_string());
    }
}

fn subject_tokens() -> Vec<String> {
    SUBJECT_TOKENS
        .lock()
        .map(|tokens| tokens.clone())
        .unwrap_or_default()
}

/// 冒烟是否被请求。没请求时调用方不该做任何额外的事。
pub fn requested() -> bool {
    std::env::var_os("BOD_SMOKE_REPORT").is_some()
}

/// 把驱动挂到页面加载完成之后。`session_key` 只用于泄漏比对。
pub fn install(builder: tauri::Builder<Wry>, session_key: Option<String>) -> tauri::Builder<Wry> {
    if !requested() {
        return builder;
    }
    let _ = SESSION_KEY.set(session_key);
    builder.on_page_load(|webview, payload| {
        if payload.event() != tauri::webview::PageLoadEvent::Finished {
            return;
        }
        // 一次导航只拉起一个驱动：`Finished` 会对每次导航都触发。
        static STARTED: OnceLock<()> = OnceLock::new();
        if STARTED.set(()).is_err() {
            return;
        }
        let app = webview.app_handle().clone();
        std::thread::spawn(move || drive(app));
    })
}

fn report_path() -> PathBuf {
    PathBuf::from(
        std::env::var_os("BOD_SMOKE_REPORT")
            .expect("冒烟报告路径缺失（只在 requested() 之后调用）"),
    )
}

fn timeout() -> Duration {
    let ms = std::env::var("BOD_SMOKE_TIMEOUT_MS")
        .ok()
        .and_then(|raw| raw.parse::<u64>().ok())
        .unwrap_or(120_000);
    Duration::from_millis(ms)
}

/// 驱动的总出口：先写报告，再退出。**不**在这里走 `finish()`——冒烟不是用户关窗，
/// 不该按 `close_action` 去停别人的宿主。
fn drive(app: AppHandle<Wry>) {
    let deadline = Instant::now() + timeout();
    let mut steps: Vec<Value> = Vec::new();
    let outcome = sequence(&app, deadline, &mut steps);
    let report = json!({
        "ok": outcome.is_ok(),
        "mode": std::env::var("BOD_SMOKE_STEPS").unwrap_or_else(|_| "view".to_string()),
        "failure": outcome.err(),
        "steps": steps,
        "deadline_ms": timeout().as_millis() as u64,
    });
    let path = report_path();
    let text = serde_json::to_string_pretty(&report).unwrap_or_else(|_| "{}".to_string());
    if let Err(err) = std::fs::write(&path, text.as_bytes()) {
        eprintln!("smoke: 写报告失败 {}", err);
    }
    // 直接退出：`app_handle.exit` 会走 RunEvent::Exit，那条路会按 close_action
    // 去动宿主，冒烟不该有这个副作用。
    std::process::exit(if report["ok"] == json!(true) { 0 } else { 1 });
}

/// 按序执行；任何一步失败即停（后续步骤的读数会失去意义）。
fn sequence(app: &AppHandle<Wry>, deadline: Instant, steps: &mut Vec<Value>) -> Result<(), String> {
    macro_rules! run {
        ($name:literal, $body:expr) => {{
            let started = Instant::now();
            let result: Result<Value, String> = $body;
            let ms = started.elapsed().as_millis() as u64;
            match result {
                Ok(detail) => {
                    steps.push(json!({"name": $name, "ok": true, "ms": ms, "detail": detail}));
                    detail
                }
                Err(err) => {
                    steps.push(json!({"name": $name, "ok": false, "ms": ms, "detail": err}));
                    return Err(format!("{}：{err}", $name));
                }
            }
        }};
    }

    // 两档：`view`（今天跑得通的那一半）与 `full`（含草稿与提交）。
    // 分档不是为了「挑好走的路」——`full` 那档现在被一处产品缺口挡着，
    // 它的红是证据，不该把 `view` 一起拖红。
    let full = std::env::var("BOD_SMOKE_STEPS")
        .map(|mode| mode == "full")
        .unwrap_or(false);

    let ready = run!("wait_ready", {
        poll(
            app,
            SNAPSHOT,
            step_deadline(deadline, Duration::from_secs(30)),
            |v| {
                v["state"]
                    .as_str()
                    .map(|text| text.contains("127.0.0.1:"))
                    .unwrap_or(false)
            },
        )
        .and_then(|v| {
            if v["error"].is_string() {
                return Err(format!("连接阶段出现错误文案：{}", v["error"]));
            }
            Ok(v)
        })
    });

    run!("three_tabs", {
        let tabs: Vec<String> = ready["tabs"]
            .as_array()
            .map(|rows| {
                rows.iter()
                    .filter_map(|row| row.as_str().map(str::to_string))
                    .collect()
            })
            .unwrap_or_default();
        // 切片 1 / 1.3 起「数据与连接」是第四个一级入口；它是只读预览，
        // 不能因为多了一个 tab 就把桌面三屏回归说成通过——这里显式核对四项。
        let expected = ["交办", "待我决定", "交付物", "数据与连接"];
        if tabs.iter().map(String::as_str).eq(expected) {
            Ok(json!({"tabs": tabs, "state": ready["state"]}))
        } else {
            Err(format!("四个入口与预期不符：{tabs:?}"))
        }
    });

    // ① 交办：导入一份已有制品。填的是真输入框、点的是真按钮。
    run!("assign_import", {
        let filled = call(
            app,
            &script(
                r#"
  const values = [
    ['project-1', 'project-1'],
    ['登录偶发 500', '登录偶发 500'],
    ['客户 ID（acme）', 'acme'],
    ['环境（prod）', 'prod'],
    ['gh-1', 'gh-1'],
    ['pull-request', 'pull-request'],
    ['PR_kw318', 'PR_kw318'],
  ];
  const seen = values.map(([p, v]) => [p, set(p, v)]);
  click('导入');
  return { filled: seen };
"#,
            ),
            Duration::from_secs(10),
        )?;
        let receipt = poll(
            app,
            SNAPSHOT,
            step_deadline(deadline, Duration::from_secs(30)),
            |v| {
                let receipt = v["receipts"].as_array().is_some_and(|rows| {
                    rows.iter()
                        .any(|row| row.as_str().unwrap_or_default().contains("宿主引用"))
                });
                // 界面报错也算「有结论了」：早点把错误码带出来，比等满超时再报「超时」有用得多。
                receipt || v["error"].is_string()
            },
        )
        .and_then(guard_error)?;
        Ok(json!({"filled": filled["filled"], "receipt": receipt["receipts"]}))
    });

    if full {
        // ② 补证：草稿要引用一个证据修订，而目标上还没有任何观察时保存必回
        //    `DRAFT_NO_EVIDENCE`。这一步走的是「人工补证」（`manual-evidence`），
        //    不是连接器部署观察——后者要来源修订，而 HTTP 导入不写那一行（报告 §五）。
        run!("assign_observe", {
            call(
                app,
                &script(
                    r#"
  set('核对依据（写给之后复查的人）', '现场核对：prod 已返回 200');
  click('登记补证');
  return { clicked: true };
"#,
                ),
                Duration::from_secs(10),
            )?;
            let snapshot = poll(
                app,
                SNAPSHOT,
                step_deadline(deadline, Duration::from_secs(30)),
                |v| {
                    let recorded = v["receipts"].as_array().is_some_and(|rows| {
                        rows.iter()
                            .any(|row| row.as_str().unwrap_or_default().starts_with("补证 "))
                    });
                    recorded || v["error"].is_string()
                },
            )
            .and_then(guard_error)?;
            Ok(json!({"receipts": snapshot["receipts"], "notice": snapshot["notice"]}))
        });

        // ③ 草稿：保存挂在刚导入的跟踪项上（这一步不动出站）。
        run!("assign_draft", {
            call(
                app,
                &script(
                    r#"
  set('已按约定修复，请复核。', '已按约定修复，请复核。');
  click('保存草稿');
  return { clicked: true };
"#,
                ),
                Duration::from_secs(10),
            )?;
            let snapshot = poll(
                app,
                SNAPSHOT,
                step_deadline(deadline, Duration::from_secs(30)),
                |v| {
                    let saved = v["receipts"].as_array().is_some_and(|rows| {
                        rows.iter()
                            .any(|row| row.as_str().unwrap_or_default().starts_with("草稿 "))
                    });
                    saved || v["error"].is_string()
                },
            )
            .and_then(guard_error)?;
            Ok(json!({"receipts": snapshot["receipts"]}))
        });

        // ④ 提交：登记过渠道就受理，没登记就**如实**报错。两者都算「界面没说谎」，
        //    但读数不同，所以结论里必须区分开，不能都记一笔「通过」。
        run!("assign_submit", {
            call(
                app,
                &script(
                    r#"
  set('channel-local', 'channel-local');
  click('提交');
  return { clicked: true };
"#,
                ),
                Duration::from_secs(10),
            )?;
            let snapshot = poll(
                app,
                SNAPSHOT,
                step_deadline(deadline, Duration::from_secs(30)),
                |v| {
                    let accepted = v["receipts"].as_array().is_some_and(|rows| {
                        rows.iter()
                            .any(|row| row.as_str().unwrap_or_default().starts_with("意图 "))
                    });
                    let rejected = v["error"].is_string();
                    accepted || rejected
                },
            )?;
            let accepted = snapshot["receipts"].as_array().is_some_and(|rows| {
                rows.iter()
                    .any(|row| row.as_str().unwrap_or_default().starts_with("意图 "))
            });
            if accepted {
                // 受理了却同时显示错误，也是一种「界面在自相矛盾」。
                if snapshot["error"].is_string() {
                    return Err(format!(
                        "提交已被受理，界面却仍显示错误：{}",
                        snapshot["error"]
                    ));
                }
                Ok(json!({
                    "outcome": "accepted",
                    "receipts": snapshot["receipts"],
                    "notice": snapshot["notice"],
                }))
            } else {
                Ok(json!({
                    "outcome": "rejected",
                    "error": snapshot["error"],
                    "receipts": snapshot["receipts"],
                }))
            }
        });
    }

    // ⑤ 待我决定：列表要么有行、要么是空状态文案，不能一直停在「读取中」。
    run!("decisions_view", {
        click_tab(app, "待我决定")?;
        let snapshot = poll(
            app,
            SNAPSHOT,
            step_deadline(deadline, Duration::from_secs(30)),
            |v| {
                v["active"].as_str() == Some("待我决定")
                    && (v["decisionRows"].as_u64().unwrap_or(0) > 0
                        || !v["inactive"].as_array().is_none_or(|rows| rows.is_empty()))
            },
        )
        .and_then(guard_error)?;
        Ok(json!({
            "rows": snapshot["decisionRows"],
            "first_lines": snapshot["decisionFirstLines"],
            "timeline_headlines": snapshot["decisionTimelineHeadlines"],
            "waiting": snapshot["decisionWaiting"],
            "inactive": snapshot["inactive"],
            "headings": snapshot["headings"],
        }))
    });

    // 2.3 ⑤：SSR 的逐格断言不算真窗口读数。在真 WebView2 里点开每条待决的
    //「为什么需要我」，按 data-node-id / data-node-state 采五个节点——缺证据的
    // 格子必须停在 pending，不许把宿主受理写成已送达或已核验。
    run!("decisions_timeline_expanded", {
        let detail = poll(
            app,
            r#"
              const toggles = qa('[data-role="why-toggle"]');
              for (const b of toggles) {
                if (b.getAttribute('aria-expanded') !== 'true') b.click();
              }
              return {
                toggles: toggles.length,
                nodes: qa('[data-section="timeline"] li[data-node-id]').map((e) => ({
                  id: e.getAttribute('data-node-id'),
                  state: e.getAttribute('data-node-state'),
                  unknown: e.getAttribute('data-unknown'),
                  text: t(e),
                })),
                // 2.1 的「证明范围」不是 SSR 字符串：它在证据段第三行，读的是
                // 时间线里最后一条已证实节点的 scope。这里把真 DOM 里的三行都采回来。
                evidence: qa('[data-section="evidence"] li').map((e) => ({
                  unknown: e.getAttribute('data-unknown'),
                  text: t(e),
                })),
              };
            "#,
            step_deadline(deadline, Duration::from_secs(30)),
            |v| v["nodes"].as_array().is_some_and(|nodes| !nodes.is_empty()),
        )?;
        Ok(detail)
    });

    // ⑥ 交付物：列表要有刚导入的那一行，点开要有详情——这条才是 `load()` 与
    //    `detail` 两条接线都通了的证据。
    run!("deliverables_view", {
        click_tab(app, "交付物")?;
        let listed = poll(
            app,
            SNAPSHOT,
            step_deadline(deadline, Duration::from_secs(30)),
            |v| {
                v["active"].as_str() == Some("交付物")
                    && (v["deliverableRows"].as_u64().unwrap_or(0) > 0
                        || !v["inactive"].as_array().is_none_or(|rows| rows.is_empty()))
            },
        )
        .and_then(guard_error)?;
        let rows = listed["deliverableRows"].as_u64().unwrap_or(0);
        if rows == 0 {
            return Err(format!(
                "交付物列表一行都没有，无法验证详情接线：{}",
                listed["inactive"]
            ));
        }
        call(
            app,
            &script(
                "const row = q('ul.deliverables li button.deliverable-row'); if (!row) throw new Error('找不到交付物行'); row.click(); return { clicked: true };",
            ),
            Duration::from_secs(10),
        )?;
        let detail = poll(
            app,
            SNAPSHOT,
            step_deadline(deadline, Duration::from_secs(30)),
            |v| v["hasDetail"] == json!(true),
        )
        .and_then(guard_error)?;
        Ok(json!({
            "rows": rows,
            "summary": listed["summary"],
            "has_detail": detail["hasDetail"],
            "headings": detail["headings"],
        }))
    });

    // ⑥ CSP 在真窗口里是否真的挡住了页面世界的**内联脚本**。
    //
    // 取证方式为什么要绕一道：宿主注入的脚本与页面不在同一个 world（实测：注入侧
    // `eval` / `Function` 一律放行，且注入侧写下的全局变量页面读不到）。所以判据必须
    // 落在**两边共享的东西**上——DOM。内联脚本一旦执行就改一行属性，注入侧再读回来；
    // 读得到就是没拦住，读不到才是 `script-src` 真的生效了。
    run!("csp_blocks_inline_script", {
        let probe = call(
            app,
            &script(
                r#"
  const root = document.documentElement;
  root.removeAttribute('data-smoke-inline');
  const el = document.createElement('script');
  el.textContent = "document.documentElement.setAttribute('data-smoke-inline','ran')";
  document.head.appendChild(el);
  const inline_script = root.getAttribute('data-smoke-inline') === 'ran' ? 'allowed' : 'blocked';
  el.remove();
  root.removeAttribute('data-smoke-inline');
  // 同一条注入里顺手记下注入世界里的 eval——只作对照，不作断言（那不是页面 CSP 的证据）。
  const probeEval = (fn) => {
    try { fn(); return 'allowed'; }
    catch (e) { return 'blocked:' + (e && e.name ? e.name : String(e)); }
  };
  return {
    inline_script: inline_script,
    injected_world_eval: probeEval(() => (0, eval)('1 + 1')),
    injected_world_function: probeEval(() => Function('return 1')()),
  };
"#,
            ),
            Duration::from_secs(10),
        )?;
        if probe["inline_script"].as_str() == Some("blocked") {
            Ok(probe)
        } else {
            Err(format!(
                "CSP 没有挡住页面里的内联脚本（script-src 'self' 应生效）：{probe}"
            ))
        }
    });

    // ⑦ 会话密钥不得出现在 DOM 里。密钥只在这侧出现，页面拿不到它做比对。
    run!("session_key_not_in_dom", {
        let key = SESSION_KEY
            .get()
            .and_then(|value| value.clone())
            .ok_or_else(|| {
                "没有拿到会话密钥：这次冒烟连宿主都没连上，泄漏检查会空过".to_string()
            })?;
        let html = call(
            app,
            &script("return { html: document.documentElement.outerHTML };"),
            Duration::from_secs(20),
        )?;
        let outer = html["html"]
            .as_str()
            .ok_or_else(|| format!("拿不到 DOM 文本：{html}"))?;
        if outer.contains(&key) {
            return Err(format!(
                "会话密钥出现在 DOM 里（DOM 长 {} 字节）",
                outer.len()
            ));
        }
        let tokens = subject_tokens();
        for token in &tokens {
            if outer.contains(token) {
                return Err(format!(
                    "主体令牌出现在 DOM 里（DOM 长 {} 字节）",
                    outer.len()
                ));
            }
        }
        Ok(json!({
            "html_len": outer.len(),
            "key_checked": true,
            "key_present": false,
            "subject_tokens_checked": tokens.len(),
            "subject_token_present": false,
        }))
    });

    // ⑨ 1.4/1.5：设置页入口在真 WebView2 里必须真的出现，且未读预览前
    // 没有可点的确认按钮。SSR 字符串不能代替这一步——按钮是否可点属于 DOM 事实。
    run!("settings_disposal_entry", {
        click_tab(app, "数据与连接")?;
        let detail = poll(
            app,
            r#"
              const section = qa('.material-console')[0];
              return {
                headings: qa('h2').map(t),
                present: !!section,
                empty: qa('[data-role="preview-empty"]').map(t),
                buttons: qa('.material-console button').map(t),
                previewSections: qa('[data-section="disposal-preview"]').length,
              };
            "#,
            step_deadline(deadline, Duration::from_secs(30)),
            |v| {
                v["present"] == json!(true)
                    && v["headings"].as_array().is_some_and(|h| !h.is_empty())
            },
        )?;
        Ok(detail)
    });

    Ok(())
}

fn step_deadline(deadline: Instant, budget: Duration) -> Instant {
    let candidate = Instant::now() + budget;
    if candidate < deadline {
        candidate
    } else {
        deadline
    }
}

/// 页面里出现了错误文案就不能当成功：那是界面在说「这件事没成」。
fn guard_error(snapshot: Value) -> Result<Value, String> {
    match snapshot["error"].as_str() {
        Some(text) if !text.is_empty() => Err(format!("界面显示错误：{text}")),
        _ => Ok(snapshot),
    }
}

fn click_tab(app: &AppHandle<Wry>, label: &str) -> Result<(), String> {
    let js = script(&format!(
        "const tab = qa('.tabs button').find((b) => t(b) === {label:?}); if (!tab) throw new Error('找不到入口：{label}'); tab.click(); return {{ clicked: true }};"
    ));
    call(app, &js, Duration::from_secs(10)).map(|_| ())
}

/// 注入一段脚本并等它回话。页面只回读数值，不参与判定。
fn call(app: &AppHandle<Wry>, js: &str, budget: Duration) -> Result<Value, String> {
    let window = window(app)?;
    let (tx, rx) = std::sync::mpsc::channel::<String>();
    window
        .eval_with_callback(js, move |value| {
            let _ = tx.send(value);
        })
        .map_err(|err| format!("注入失败：{err}"))?;
    let raw = rx
        .recv_timeout(budget)
        .map_err(|_| "等不到页面回话".to_string())?;
    let value: Value =
        serde_json::from_str(&raw).map_err(|err| format!("回话不是 JSON（{err}）：{raw}"))?;
    match value["threw"].as_str() {
        Some(threw) => Err(format!("页面脚本抛错：{threw}")),
        None => Ok(value),
    }
}

/// 反复取快照直到满足条件或超时；超时把最后一次读数一起带出来。
fn poll(
    app: &AppHandle<Wry>,
    body: &str,
    deadline: Instant,
    accept: impl Fn(&Value) -> bool,
) -> Result<Value, String> {
    let js = script(body);
    loop {
        // 超时判定放在每次取数之后：报错时手上就有「最后一次读到的样子」，
        // 不用先攒一个可能永远用不上的初始值。
        let outcome = call(app, &js, Duration::from_secs(20));
        let expired = Instant::now() >= deadline;
        match outcome {
            Ok(value) if accept(&value) => return Ok(value),
            Ok(value) => {
                if expired {
                    return Err(format!("超时；最后一次读数 {value}"));
                }
            }
            Err(err) => {
                if expired {
                    return Err(format!("超时；最后一次读数 {err}"));
                }
            }
        }
        std::thread::sleep(Duration::from_millis(150));
    }
}

fn window(app: &AppHandle<Wry>) -> Result<WebviewWindow<Wry>, String> {
    app.get_webview_window("main")
        .ok_or_else(|| "找不到 main 窗口".to_string())
}

/// 每次注入都自带这套小工具：页面不持有跨调用的状态，刷新/重渲染都不会让它失效。
const PRELUDE: &str = r#"
  const q = (s) => document.querySelector(s);
  const qa = (s) => Array.from(document.querySelectorAll(s));
  const t = (el) => (el ? el.textContent.trim().replace(/\s+/g, ' ') : null);
  const ph = (p) => {
    const el = qa('input,textarea').find((e) => e.placeholder === p);
    if (!el) throw new Error('找不到输入框：' + p + '；现有：' + qa('input,textarea').map((e) => e.placeholder).join('|'));
    return el;
  };
  const set = (p, v) => {
    const el = ph(p);
    const proto = el.tagName === 'TEXTAREA' ? HTMLTextAreaElement.prototype : HTMLInputElement.prototype;
    Object.getOwnPropertyDescriptor(proto, 'value').set.call(el, v);
    el.dispatchEvent(new Event('input', { bubbles: true }));
    el.dispatchEvent(new Event('change', { bubbles: true }));
    return el.value;
  };
  const click = (label) => {
    const b = qa('button').find((e) => t(e) === label);
    if (!b) throw new Error('找不到按钮：' + label + '；现有：' + qa('button').map(t).join('|'));
    if (b.disabled) throw new Error('按钮被禁用：' + label);
    b.click();
    return true;
  };
"#;

/// 快照只读 DOM：它回答「现在长什么样」，不回答「算不算通过」。
const SNAPSHOT: &str = r#"
  const refresh = q('.refresh');
  return {
    state: t(q('#state')),
    action: t(q('#action')),
    tabs: qa('.tabs button').map(t),
    active: t(q('.tabs button.active')),
    headings: qa('h2').map(t),
    error: t(q('.error')),
    notice: t(q('.notice')),
    receipts: qa('.receipt').map(t),
    decisionRows: qa('ul.decisions li').length,
    // 首行是「动词 · 对象」：真窗口里读一次，比只看 SSR 断言更接近用户看到的东西。
    decisionFirstLines: qa('[data-role="first-line"]').map(t),
    // 五节点时间线的一句话结论也在收起态可见：真窗口里读一次，防止它只存在于 SSR 字符串里。
    decisionTimelineHeadlines: qa('[data-role="timeline-headline"]').map(t),
    decisionWaiting: qa('ul.decisions.waiting li').length,
    deliverableRows: qa('ul.deliverables li').length,
    inactive: qa('.inactive-note').map(t),
    summary: refresh ? t(refresh) : null,
    hasDetail: qa('h2').some((h) => t(h) === '目标详情'),
  };
"#;

/// 包一层 try/catch：Windows 上 wry 会吞掉脚本异常，不自己接住就只剩一句「等不到回话」。
fn script(body: &str) -> String {
    format!(
        "(function() {{ try {{ {PRELUDE} {body} }} catch (e) {{ return {{ threw: String((e && e.message) || e) }}; }} }})()"
    )
}
