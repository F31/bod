//! xtask：P0 开发期门禁工具，零外部依赖。
//!
//! 当前实现：
//! - `verify --stage P0`：G-1 依赖方向守卫 + G-1b 前端依赖 + G-1c 工作台 DTO 漂移
//!   + G-1d 手抄契约类型 + G-1e 桥接白名单 + G-1f 出口结论 + AGENTS.md 存在性校验
//!   + `[contract]` 契约产物（docs/contracts/bod-execution-v1）一致性。
//! - `workbench-dto [--check]`：从契约生成工作台 TypeScript 类型，或只查漂移。
//! - `purpose-check [--check]`：校验数据用途清单并生成随版本报告，或只查报告漂移。
//! - `migration-check`：校验全部迁移（D1 领域 + D2 队列）含必需表且不含破坏性 DDL。
//! - `bench`：跑 P7 容量基线（`perf_probe::run`），输出 Markdown，可选写文件。
//! - `--self-test`：违例注入测试，证明守卫确实能阻断违例（不是永远返回通过）。
//!
//! 守卫规则来自 V2.9.6 §37.2 与 P0 design 决策 11：
//! - bod-core 不依赖 DB/Web/Tauri/Agent SDK，也不依赖 bod-app / bod / bod-desktop / xtask。
//! - bod-app 不反向依赖 bod（CLI/HTTP 装配）或 bod-desktop。

use std::env;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::ExitCode;

mod archive_admit;
mod archive_commit;
mod archive_plan;
mod archive_stage;
mod bridge_guard;
mod cli_write_guard;
mod contract_check;
mod cross_check;
mod exit_guard;
mod impact_sample;
mod purpose_check;
mod reach;
mod revalidate;
mod workbench_dto;

/// 依赖违规记录。
#[derive(Debug, Clone, PartialEq, Eq)]
struct Violation {
    crate_name: String,
    forbidden: String,
}

/// 每个 crate 禁止直接依赖的目标。键为 crate 名，值为禁止依赖列表。
fn forbidden_rules() -> Vec<(&'static str, &'static [&'static str])> {
    vec![
        (
            "bod-core",
            &[
                "bod-app",
                "bod",
                "bod-desktop",
                "xtask",
                "rusqlite",
                "sqlx",
                "tokio",
                "axum",
                "tauri",
                "reqwest",
            ],
        ),
        ("bod-app", &["bod", "bod-desktop"]),
    ]
}

/// 从 Cargo.toml 文本中提取 [dependencies] 段落里的依赖 crate 名。
/// 保守解析：只在 `[dependencies]` 段内取形如 `name = ...` 的行；忽略注释与空行。
/// 目的是守住依赖方向，不做完整 TOML 解析。
fn parse_dependencies(manifest: &str) -> Vec<String> {
    let mut in_dependencies = false;
    let mut deps = Vec::new();

    for raw in manifest.lines() {
        let line = raw.trim();
        if line.starts_with('[') && line.ends_with(']') {
            in_dependencies = line == "[dependencies]";
            continue;
        }
        if !in_dependencies || line.is_empty() || line.starts_with('#') {
            continue;
        }
        if let Some((key, _)) = line.split_once('=') {
            let name = key.trim().trim_matches('"');
            if !name.is_empty() {
                deps.push(name.to_string());
            }
        }
    }
    deps
}

/// 检查单个 crate 的 Cargo.toml 是否包含禁止依赖。
fn check_manifest(crate_name: &str, manifest: &str, forbidden: &[&str]) -> Vec<Violation> {
    let deps = parse_dependencies(manifest);
    let mut violations = Vec::new();
    for dep in deps {
        if forbidden.contains(&dep.as_str()) {
            violations.push(Violation {
                crate_name: crate_name.to_string(),
                forbidden: dep,
            });
        }
    }
    violations
}

fn workspace_root() -> PathBuf {
    // xtask 位于 <root>/xtask，其 CARGO_MANIFEST_DIR 的父目录即 workspace 根。
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .expect("xtask must live directly under workspace root")
        .to_path_buf()
}

fn collect_violations(root: &Path) -> Vec<Violation> {
    let mut all = Vec::new();
    for (crate_name, forbidden) in forbidden_rules() {
        let manifest_path = root.join("crates").join(crate_name).join("Cargo.toml");
        let manifest = match fs::read_to_string(&manifest_path) {
            Ok(m) => m,
            Err(_) => {
                // 若布局不同（如桌面壳），按 apps 或根 xtask 兜底查找。
                let alt = if crate_name == "bod-desktop" {
                    root.join("apps/desktop/src-tauri/Cargo.toml")
                } else {
                    root.join(crate_name).join("Cargo.toml")
                };
                match fs::read_to_string(&alt) {
                    Ok(m) => m,
                    Err(_) => continue,
                }
            }
        };
        all.extend(check_manifest(crate_name, &manifest, forbidden));
    }
    all
}

/// 前端依赖只允许出现在 `apps/workbench`（ADR-0012、config §9）。
///
/// 这条守卫查的不是「仓库里有没有 npm 包」，而是「Rust 侧有没有把界面依赖当成 crate 依赖」。
/// 两者混起来的后果很具体：用 Rust 打包前端、或某个 crate 反向依赖界面层，
/// 都会让「Rust 侧零前端依赖」这句话失效，而这句话正是「业务写入只经宿主」的前提之一。
///
/// 两种写法都要认：内联 `vue = "3"` 与表形式 `[dependencies.vue]`。只认前者时，
/// 一次反证就会暴露——把 `[dependencies.vue]` 写进清单，守卫仍报 PASS。
fn frontend_dep_hits(manifest: &str) -> Vec<String> {
    const FRONTEND: &[&str] = &["vue", "vite", "vue-router", "vue-tsc", "@vitejs/plugin-vue"];
    const DEP_TABLES: &[&str] = &["dependencies", "dev-dependencies", "build-dependencies"];

    // 段的最后一段是依赖表名 → 本段是依赖表，键就是 crate 名；
    // 依赖表名后面还有一段 → 表形式，那一段就是 crate 名。
    // 只按 '.' 切分，带点号的引号键（`target.'cfg(windows)'.dependencies`）会被切碎，
    // 但它只会让键名多出几段，不会漏报——判据是「最后一段是否命中」。
    fn dependency_scope(section: &str) -> Option<(bool, Option<String>)> {
        let parts: Vec<&str> = section.split('.').collect();
        for (index, part) in parts.iter().enumerate() {
            if DEP_TABLES.contains(part) {
                let tail = parts.get(index + 1);
                return Some((tail.is_none(), tail.map(|name| (*name).to_string())));
            }
        }
        None
    }

    let mut hits = Vec::new();
    let mut section = String::new();
    for raw in manifest.lines() {
        let line = raw.trim();
        if line.starts_with('[') && line.ends_with(']') {
            section = line.trim_matches(['[', ']'].as_slice()).to_string();
            if let Some((false, Some(name))) = dependency_scope(&section)
                && FRONTEND.contains(&name.as_str())
            {
                hits.push(section.clone());
            }
            continue;
        }
        let Some((true, _)) = dependency_scope(&section) else {
            continue;
        };
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        if let Some((key, _)) = line.split_once('=') {
            let name = key.trim().trim_matches('"');
            if FRONTEND.contains(&name) {
                hits.push(format!("{section}:{name}"));
            }
        }
    }
    hits
}

/// 收集仓库里全部 Rust 清单：crates/*、xtask、根清单与桌面 Tauri 壳。
fn rust_manifests(root: &Path) -> Vec<PathBuf> {
    let mut paths = Vec::new();
    for fixed in [
        "Cargo.toml",
        "xtask/Cargo.toml",
        "apps/desktop/src-tauri/Cargo.toml",
        "apps/desktop/Cargo.toml",
    ] {
        let path = root.join(fixed);
        if path.is_file() {
            paths.push(path);
        }
    }
    let mut crate_dirs: Vec<PathBuf> = fs::read_dir(root.join("crates"))
        .into_iter()
        .flatten()
        .filter_map(Result::ok)
        .map(|entry| entry.path().join("Cargo.toml"))
        .filter(|path| path.is_file())
        .collect();
    crate_dirs.sort();
    paths.extend(crate_dirs);
    paths
}

fn verify_stage_p0(root: &Path) -> bool {
    let mut ok = true;

    // G-1：依赖方向。
    let violations = collect_violations(root);
    if violations.is_empty() {
        println!("[G-1] PASS 依赖方向符合 §37.2");
    } else {
        ok = false;
        println!("[G-1] FAIL 发现禁止依赖：");
        for v in &violations {
            println!("  - {} -> {}", v.crate_name, v.forbidden);
        }
    }

    // G-1b：Rust 清单里不得出现前端依赖（ADR-0012）。
    let mut frontend_hits = Vec::new();
    for path in rust_manifests(root) {
        let Ok(manifest) = fs::read_to_string(&path) else {
            continue;
        };
        for hit in frontend_dep_hits(&manifest) {
            frontend_hits.push(format!("{} {hit}", path.display()));
        }
    }
    if frontend_hits.is_empty() {
        println!("[G-1b] PASS Rust 清单无 vue/vite，前端依赖只在 apps/workbench");
    } else {
        ok = false;
        println!("[G-1b] FAIL Rust 清单出现前端依赖：");
        for hit in &frontend_hits {
            println!("  - {hit}");
        }
    }

    // G-1c：工作台 DTO 必须与契约一致（6.2）。改契约不重新生成 → FAIL。
    if !workbench_dto::check(root) {
        ok = false;
    }

    // G-1d：工作台不得手抄契约类型名（6.2）。手抄的第二份类型不会随契约漂移。
    if !workbench_dto::check_hand_written(root) {
        ok = false;
    }

    // G-1e：原生桥接只允许白名单命令，两侧清单必须一致（6.6）。
    // 壳是独立 workspace，`cargo test --workspace` 不编译它，这条是它唯一的门禁。
    if !bridge_guard::check(root) {
        ok = false;
    }

    // G-1f：出口结论不得超出证据（7.6）。结论词、依赖任务、证据解析、矩阵 Supported 行。
    if !exit_guard::check(root) {
        ok = false;
    }

    // G-1g：CLI 不得另开可写业务库（ADR-0011）。只剩已登记例外。
    if !cli_write_guard::check(root) {
        ok = false;
    }

    // 任务 1.4：AGENTS.md 必须存在且声明当前切片与禁止行为。
    let agents = root.join("AGENTS.md");
    let agents_ok = match fs::read_to_string(&agents) {
        Ok(text) => {
            let has_slice = text.contains("当前切片");
            let has_forbidden = text.contains("禁止行为");
            if has_slice && has_forbidden {
                true
            } else {
                ok = false;
                println!("[AGENTS] FAIL 缺少“当前切片”或“禁止行为”声明");
                false
            }
        }
        Err(_) => {
            ok = false;
            println!("[AGENTS] FAIL 缺少 AGENTS.md");
            false
        }
    };
    if agents_ok {
        println!("[AGENTS] PASS 当前切片与禁止行为已声明");
    }

    // 契约产物守卫：bod-execution/v1 的 schema 与 fixtures 必须齐备、可解析、对应固定。
    if !contract_check::check(root) {
        ok = false;
    }

    // G-50：验证索引全量、真实目标与断言。
    if !g50_check(root) {
        ok = false;
    }

    ok
}

/// 遍历工作区源码，收集所有 `fn`/`mod` 名，用于确认索引里的测试路径真实存在。
fn collect_identifiers(root: &Path) -> std::collections::BTreeSet<String> {
    fn walk(dir: &Path, out: &mut std::collections::BTreeSet<String>) {
        let Ok(entries) = fs::read_dir(dir) else {
            return;
        };
        for entry in entries.filter_map(Result::ok) {
            let path = entry.path();
            if path.is_dir() {
                if path.file_name().is_some_and(|name| name == "target") {
                    continue;
                }
                walk(&path, out);
            } else if path.extension().is_some_and(|ext| ext == "rs") {
                let Ok(text) = fs::read_to_string(&path) else {
                    continue;
                };
                for line in text.lines() {
                    let trimmed = line.trim_start();
                    for prefix in ["fn ", "mod ", "pub fn ", "pub mod ", "async fn "] {
                        if let Some(rest) = trimmed.strip_prefix(prefix) {
                            let name: String = rest
                                .chars()
                                .take_while(|c| c.is_alphanumeric() || *c == '_')
                                .collect();
                            if !name.is_empty() {
                                out.insert(name);
                            }
                        }
                    }
                    // 处理 `pub(crate) fn` / `const fn` 等前缀组合。
                    if let Some(pos) = trimmed.find("fn ") {
                        let rest = &trimmed[pos + 3..];
                        let name: String = rest
                            .chars()
                            .take_while(|c| c.is_alphanumeric() || *c == '_')
                            .collect();
                        if !name.is_empty() {
                            out.insert(name);
                        }
                    }
                }
            }
        }
    }
    let mut out = std::collections::BTreeSet::new();
    for crate_dir in ["crates", "apps", "xtask"] {
        walk(&root.join(crate_dir), &mut out);
    }
    out
}

/// G-50：索引自洽 + 规格引用全覆盖 + 测试目标真实存在。
fn g50_check(root: &Path) -> bool {
    let report = match bod_app::verification_registry::g50_report() {
        Ok(report) => report,
        Err(err) => {
            println!("[G-50] FAIL 索引无法解析：{err}");
            return false;
        }
    };

    let identifiers = collect_identifiers(root);
    let registry = match bod_app::verification_registry::parse(
        bod_app::verification_registry::shipped_registry(),
    ) {
        Ok(registry) => registry,
        Err(err) => {
            println!("[G-50] FAIL 索引无法解析：{err}");
            return false;
        }
    };
    let mut missing_targets: Vec<String> = Vec::new();
    for binding in &registry.bindings {
        if binding.status != bod_app::verification_registry::BindingStatus::Implemented {
            continue;
        }
        let Some(tail) = binding.tests.rsplit("::").next() else {
            continue;
        };
        if !identifiers.contains(tail) {
            missing_targets.push(format!("{} -> {}", binding.id, binding.tests));
        }
    }
    missing_targets.sort();

    println!("[G-50] {}", report.summary());
    for binding in registry.bindings.iter().filter(|binding| {
        binding.status != bod_app::verification_registry::BindingStatus::Implemented
    }) {
        println!("  - 未完成绑定 {}：{}", binding.id, binding.note);
    }
    for gap in &report.gaps {
        println!("  - 规格引用未登记：{gap}");
    }
    for problem in &report.problems {
        println!("  - 结构问题：{problem}");
    }
    for target in &missing_targets {
        println!("  - 测试目标不存在：{target}");
    }
    if !report.unreferenced.is_empty() {
        println!(
            "  - 提示：索引中未被规格引用的条目 {}",
            report.unreferenced.join(", ")
        );
    }

    if report.ok() && missing_targets.is_empty() {
        println!("[G-50] PASS 验证索引全量、目标真实、无重复或未知引用");
        true
    } else {
        println!("[G-50] FAIL 见上方问题");
        false
    }
}

/// 迁移脚本与其中必须出现的表。001 为 D1 领域表，002 为 D2 队列/outbox。
const MIGRATION_TABLES: &[(&str, &[&str])] = &[
    (
        "001_initial.sql",
        &[
            "events",
            "issues",
            "work_package_revisions",
            "runs",
            "attempts",
            "leases",
            "members",
            "grants",
            "config_revisions",
        ],
    ),
    (
        "002_queue.sql",
        &["work_queue", "wake_receipts", "outbox_deliveries"],
    ),
    (
        "003_budget.sql",
        &[
            "budget_limits",
            "reservations",
            "ledger_entries",
            "usage_reports",
        ],
    ),
    (
        "004_execution.sql",
        &[
            "invocations",
            "start_audits",
            "observations",
            "observation_cursors",
            "adapter_capabilities",
            "probe_results",
        ],
    ),
    (
        "005_artifacts.sql",
        &[
            "artifacts",
            "artifact_revisions",
            "artifact_dependencies",
            "verification_records",
            "waivers",
            "acceptances",
            "decisions",
            "work_package_states",
            "manifests",
            "publications",
        ],
    ),
    (
        "006_recovery.sql",
        &[
            "migration_registry",
            "backups",
            "reconciliation_cases",
            "cleanup_requests",
            "cleanup_abandons",
        ],
    ),
    // P2 切片新增迁移：先前几片只更新了 store 的计数断言，没登记到这里，
    // 于是 `migration-check` 一直报「未登记」；3.2 收口时补齐（表仍只建表建索引）。
    ("007_handoff.sql", &["handoff_snapshots"]),
    (
        "008_handoff_events.sql",
        &["handoff_events", "handoff_acceptances"],
    ),
    ("009_takeover.sql", &["takeover_intents"]),
    (
        "010_management.sql",
        &[
            "management_appointments",
            "management_scope_heads",
            "management_commands",
        ],
    ),
    (
        "011_handover_review.sql",
        &["handover_checkpoints", "takeover_confirmations"],
    ),
    ("012_history_disputes.sql", &["history_disputes"]),
    (
        "013_scope_org.sql",
        &["issue_hierarchy", "agent_org_metadata"],
    ),
    // 014 只加 trigger，不改表结构，因此必需表清单为空；登记它只为让「未登记脚本」检查放行。
    ("014_history_triggers.sql", &[]),
    // 015—020 是 P8 期间加的，登记表没跟着补。这个缺口一直没人发现，是因为 CI 里
    // `migration-check` 排在「全量测试」之后，而后者从 2026-11-21 起一直红（浅克隆 +
    // docs/ 不在仓库里），于是这条步骤在 CI 上**从来没跑过**；本机也很少单独跑它。
    // 补登记不是放宽检查：`inspect_migration_tables` 的逻辑一个字没改，只是把这些
    // 文件真正纳入「必需表在不在、有没有破坏性 DDL」的检查范围。
    ("015_audit.sql", &["audit_events"]),
    (
        "016_delivery_tracking.sql",
        &[
            "delivery_tracking",
            "delivery_targets",
            "delivery_observations",
        ],
    ),
    (
        "017_delivery_sources.sql",
        &[
            "delivery_sources",
            "delivery_source_candidates",
            "delivery_source_revisions",
            "delivery_observation_sources",
        ],
    ),
    (
        "018_delivery_idempotency.sql",
        &["delivery_command_receipts", "delivery_tracking_sources"],
    ),
    (
        "019_delivery_links.sql",
        &["delivery_tracking_work_packages"],
    ),
    (
        "020_stage_facts.sql",
        &[
            "project_members",
            "customer_bindings",
            "release_operators",
            "authorization_revocations",
        ],
    ),
    // 021 由 p9 保留；草稿表取 022。补登记同样不是放宽检查，只是把新表纳入核对。
    ("022_delivery_drafts.sql", &["delivery_drafts"]),
    ("023_delivery_send_intents.sql", &["delivery_send_intents"]),
    (
        "024_delivery_corrections.sql",
        &["delivery_corrections", "delivery_correction_downstreams"],
    ),
    (
        "025_observation_delegations.sql",
        &[
            "observation_delegations",
            "observation_delegation_revocations",
            "observation_delegation_links",
        ],
    ),
    // 026 是「意图 → 目标」的一对一绑定表（加列不幂等，只能另建表）。
    (
        "026_send_intent_binding.sql",
        &["delivery_send_intent_bindings"],
    ),
    (
        "027_dispatch_authorization.sql",
        &[
            "project_owners",
            "project_channel_policies",
            "dispatch_target_grants",
            "dispatch_approvals",
        ],
    ),
    // 028 是一次协调运行的记录（v1.3.4 §16）。
    ("028_coordination_runs.sql", &["coordination_runs"]),
    ("029_coordination_gaps.sql", &["coordination_gaps"]),
    (
        "030_organization_generations.sql",
        &["organization_generations", "work_package_tiers"],
    ),
    // 031 是 P10 1.2 分发意图。授权三表在 027。
    ("031_delivery_dispatches.sql", &["delivery_dispatches"]),
    // 032 是 P11 2.1 部署纠正意图（T05 / MP-T6）。
    (
        "032_delivery_deploy_corrections.sql",
        &["delivery_deploy_corrections"],
    ),
    (
        "033_delivery_dispatch_reviews.sql",
        &["delivery_dispatch_reviews"],
    ),
    ("034_budget_outbox_scope.sql", &["budget_outbox_scopes"]),
    ("035_cleanup_outbox_scope.sql", &["cleanup_outbox_scopes"]),
    ("036_merge_queue.sql", &["merge_queue_items"]),
    ("037_merge_queue_claims.sql", &["merge_queue_claims"]),
    (
        "038_merge_queue_observations.sql",
        &["merge_queue_target_observations"],
    ),
    (
        "039_delivery_candidate_bindings.sql",
        &["delivery_candidate_bindings"],
    ),
    (
        "040_verification_record_order.sql",
        &["verification_record_order"],
    ),
    ("041_verification_scope_guard.sql", &[]),
    (
        "042_repository_registry.sql",
        &["repository_registrations", "repository_revocations"],
    ),
    (
        "043_merge_repository_bindings.sql",
        &["merge_repository_bindings"],
    ),
    (
        "044_file_upload_channel.sql",
        &[
            "file_upload_channels",
            "file_upload_channel_revocations",
            "file_upload_receipts",
        ],
    ),
    (
        "045_merge_queue_git_inspections.sql",
        &["merge_queue_git_inspections"],
    ),
    (
        "046_merge_queue_tree_checks.sql",
        &["merge_queue_tree_checks"],
    ),
    (
        "047_merge_queue_host_checks.sql",
        &["merge_queue_host_checks"],
    ),
    (
        "048_merge_queue_ref_updates.sql",
        &["merge_queue_ref_updates"],
    ),
    (
        "049_merge_queue_acceptances.sql",
        &["merge_queue_acceptances"],
    ),
    (
        "050_merge_queue_legacy_withdrawals.sql",
        &["merge_queue_legacy_withdrawals"],
    ),
    (
        "051_plan_revisions.sql",
        &[
            "plan_revisions",
            "plan_revision_items",
            "plan_revision_claims",
            "merge_queue_plan_sources",
        ],
    ),
    (
        "052_merge_queue_consumptions.sql",
        &["merge_queue_consumptions"],
    ),
    ("053_merge_queue_rebuilds.sql", &["merge_queue_rebuilds"]),
    (
        "054_merge_queue_verifications.sql",
        &["merge_queue_verifications"],
    ),
    (
        "055_merge_queue_artifact_acceptances.sql",
        &["merge_queue_artifact_acceptances"],
    ),
    (
        "056_merge_queue_ticket_redemptions.sql",
        &["merge_queue_ticket_redemptions"],
    ),
    ("057_host_runtime.sql", &["host_runtime"]),
    (
        "058_analytics_privacy.sql",
        &["analytics_settings", "analytics_queue"],
    ),
    (
        "059_material_disposal.sql",
        &[
            "materials",
            "material_references",
            "material_access_grants",
            "material_disposals",
        ],
    ),
    (
        "060_material_disposal_receipt.sql",
        &[
            "material_disposal_receipts",
            "material_receipt_items",
            "material_recovery_runs",
        ],
    ),
    // 061 是任务 1.8 ①：设备签署落库（追加式，绑定修订与摘要）。
    ("061_delivery_signoffs.sql", &["delivery_signoffs"]),
    // 062 是任务 2.3 ④：人工拒绝终止结局（独立追加表，不改 024 的 CHECK）。
    ("062_delivery_rejections.sql", &["delivery_rejections"]),
    // 063 是 P2 任务 3.1：待决/接续的上下文引用前置（追加式，本版不参与判定）。
    ("063_delivery_context_refs.sql", &["delivery_context_refs"]),
    // 064 是 ADR-0014：多主体会话的长期凭据（只存摘要，明文只显示一次）。
    ("064_subject_credentials.sql", &["subject_credentials"]),
    // 065 是 v16 2.6：观察证据的内容语义（侧表，追加式；主表不动）。
    (
        "065_delivery_observation_semantics.sql",
        &["delivery_observation_semantics"],
    ),
    // 066 是 v16 2.6：客户签收回执（追加式，独立于内部接受）。
    (
        "066_delivery_acceptance_receipts.sql",
        &["delivery_acceptance_receipts"],
    ),
    // 067 是 v16 2.5：附件字节的展示元数据与幂等登记（读权复用 059 的材料引用）。
    ("067_material_attachments.sql", &["material_attachments"]),
    // 068 是 v16 1.11①：委任登记时的项目 authority_epoch 快照。
    (
        "068_observation_delegation_authority.sql",
        &["observation_delegation_authority"],
    ),
    // 069 是 PM02：显式依赖边（追加式；预览按边反向扩散）。
    (
        "069_impact_dependency_edges.sql",
        &["impact_dependency_edges"],
    ),
    // 070 是 v16 1.4③：已导出副本登记（保留期 0 表示未定）。
    (
        "070_material_exported_copies.sql",
        &["material_exported_copies"],
    ),
    // 071 是 v16 1.5③：备份保留期登记。
    ("071_backup_retention.sql", &["backup_retention"]),
];

fn inspect_migration_tables<'a>(sql: &str, required: &'a [&str]) -> (Vec<&'a str>, Vec<String>) {
    let missing: Vec<&'a str> = required
        .iter()
        .copied()
        .filter(|table| !sql.contains(&format!("CREATE TABLE IF NOT EXISTS {table}")))
        .collect();
    let destructive: Vec<String> = sql
        .lines()
        .map(str::trim)
        .filter(|line| {
            let upper = line.to_ascii_uppercase();
            upper.starts_with("DROP ") || upper.starts_with("DELETE ")
        })
        .map(str::to_string)
        .collect();
    (missing, destructive)
}

/// 真实检查全部迁移脚本：必需表覆盖且不含破坏性 DDL（任务 2.6 + D2 3.1—3.4）。
fn migration_check(root: &Path) -> bool {
    let mut ok = true;
    let mut total_tables = 0usize;

    // 目录里有脚本但未登记 = 新增迁移未被检查覆盖，必须失败而不是静默放过。
    match fs::read_dir(root.join("crates/bod-app/migrations")) {
        Ok(entries) => {
            let mut unregistered: Vec<String> = entries
                .filter_map(Result::ok)
                .map(|entry| entry.file_name().to_string_lossy().to_string())
                .filter(|name| name.ends_with(".sql"))
                .filter(|name| !MIGRATION_TABLES.iter().any(|(file, _)| file == name))
                .collect();
            unregistered.sort();
            if !unregistered.is_empty() {
                ok = false;
                println!(
                    "[migration-check] FAIL 未登记的迁移脚本: {}",
                    unregistered.join(", ")
                );
            }
        }
        Err(err) => {
            ok = false;
            println!("[migration-check] FAIL 无法读取迁移目录: {err}");
        }
    }

    for (file, required) in MIGRATION_TABLES {
        let path = root.join("crates/bod-app/migrations").join(file);
        let sql = match fs::read_to_string(&path) {
            Ok(sql) => sql,
            Err(_) => {
                println!("[migration-check] FAIL 缺少迁移脚本 {file}");
                ok = false;
                continue;
            }
        };

        let (missing, destructive) = inspect_migration_tables(&sql, required);
        if missing.is_empty() && destructive.is_empty() {
            total_tables += required.len();
        } else {
            ok = false;
            if !missing.is_empty() {
                println!(
                    "[migration-check] FAIL {file} 缺少表: {}",
                    missing.join(", ")
                );
            }
            if !destructive.is_empty() {
                println!(
                    "[migration-check] FAIL {file} 含破坏性语句: {}",
                    destructive.join(" | ")
                );
            }
        }
    }
    if ok {
        println!(
            "[migration-check] PASS {} 个迁移脚本含 {} 张必需表且无破坏性 DDL",
            MIGRATION_TABLES.len(),
            total_tables
        );
    }
    ok
}

/// 违例注入自测：证明 check_manifest 确实能阻断违例，而非恒真。
fn self_test() -> bool {
    let fake_core = r#"
[dependencies]
bod-app = { path = "../bod-app" }
rustyline = "1"
"#;
    let rules = forbidden_rules();
    let core_forbidden = rules
        .iter()
        .find(|(name, _)| *name == "bod-core")
        .map(|(_, f)| *f)
        .unwrap_or(&[]);
    let v = check_manifest("bod-core", fake_core, core_forbidden);
    let detected = v.iter().any(|x| x.forbidden == "bod-app");

    let clean_core = r#"
[dependencies]
serde = "1"
"#;
    let v_clean = check_manifest("bod-core", clean_core, core_forbidden);

    // G-1b 的自测：前端依赖写进 Rust 清单必须被看见；只在 apps/workbench
    // 的 npm 依赖不归它管，所以「Rust 清单干净」的样例要为真干净。
    let fake_with_vue = r#"
[dependencies]
serde = "1"

[build-dependencies]
vite = "6"
"#;
    let fake_clean = r#"
[dependencies]
serde = "1"
"#;
    let frontend_detected = frontend_dep_hits(fake_with_vue)
        .iter()
        .any(|hit| hit.ends_with("vite"));
    let frontend_clean = frontend_dep_hits(fake_clean).is_empty();

    if detected
        && v_clean.is_empty()
        && frontend_detected
        && frontend_clean
        && bridge_guard::self_test()
        && exit_guard::self_test()
        && cli_write_guard::self_test()
    {
        println!(
            "[self-test] PASS 违例被阻断且合规样例通过（含桥接、出口与 CLI 直写守卫的合规 + 各类漂移）"
        );
        true
    } else {
        println!("[self-test] FAIL 守卫未能正确区分违例与合规样例");
        false
    }
}

fn environment_note() -> String {
    let rustc = std::process::Command::new("rustc")
        .arg("--version")
        .output()
        .ok()
        .filter(|out| out.status.success())
        .map(|out| String::from_utf8_lossy(&out.stdout).trim().to_string())
        .unwrap_or_else(|| "unknown".to_string());
    format!("{} / {} / {}", env::consts::OS, env::consts::ARCH, rustc)
}

fn commit_note() -> String {
    std::process::Command::new("git")
        .args(["rev-parse", "--short", "HEAD"])
        .output()
        .ok()
        .filter(|out| out.status.success())
        .map(|out| String::from_utf8_lossy(&out.stdout).trim().to_string())
        .unwrap_or_else(|| "unknown".to_string())
}

/// 当前 Unix 毫秒时间戳，写进演练记录便于回溯。
fn now_ms() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|value| value.as_millis() as i64)
        .unwrap_or(0)
}

/// P7 容量基线：跑一遍测量，打印 Markdown，可选落到文件。
///
/// 返回 `false` 表示**报告本身不可作为容量决策输入**（有 Target 项或某项缺命令/样本），
/// 这是 bench 的漂移信号，不是性能结论。
fn bench(out_path: Option<&str>) -> bool {
    let output = match bod_app::perf_probe::run_detailed(&environment_note(), &commit_note()) {
        Ok(output) => output,
        Err(err) => {
            println!("[bench] FAIL 测量未完成：{err}");
            return false;
        }
    };
    let report = &output.baseline;
    let markdown = bod_app::capacity_evaluation::render_markdown(report, &[]);
    if let Some(path) = out_path {
        if let Err(err) = fs::write(path, &markdown) {
            println!("[bench] FAIL 报告写入 {path} 失败：{err}");
            return false;
        }
        println!("[bench] 报告已写入 {path}");
    } else {
        println!("{markdown}");
    }
    println!(
        "[bench] Measured {} / Unverified {} / Target {}；可作决策输入：{}；全部目标达标：{}",
        report.measured_count(),
        report.unverified_count(),
        report.target_count(),
        if report.usable_for_decision() {
            "是"
        } else {
            "否"
        },
        if report.may_claim_all_targets() {
            "是"
        } else {
            "否"
        }
    );
    let unresolved = report.unresolved();
    if !unresolved.is_empty() {
        println!("[bench] 未能宣称达标的项：{}", unresolved.join(", "));
    }

    // 2.5：四类毕业信号分开报，缺数据写 unknown。
    let signals = output.signals();
    println!("[bench] 四类毕业信号：");
    for signal in &signals {
        let verdict = match signal.met {
            Some(true) => "越界",
            Some(false) => "未越界",
            None => "unknown（缺观测）",
        };
        println!(
            "  - {}：{}｜观测：{}｜阈值：{}",
            signal.signal.as_str(),
            verdict,
            signal.observed,
            signal.threshold
        );
    }
    match bod_app::capacity_evaluation::graduation(&signals, None) {
        bod_app::capacity_evaluation::Graduation::NoMigration { unknown, .. } => {
            println!("[bench] 毕业判定：不迁移（unknown {} 项）", unknown.len())
        }
        bod_app::capacity_evaluation::Graduation::Candidate { signals, .. } => println!(
            "[bench] 毕业判定：可进入方案对比（越界信号：{}）",
            signals
                .iter()
                .map(|signal| signal.as_str())
                .collect::<Vec<_>>()
                .join("、")
        ),
        bod_app::capacity_evaluation::Graduation::RejectedByEventCount { daily_events } => {
            println!("[bench] 毕业判定：拒绝（仅日均事件数 {daily_events}，无信号观测）")
        }
    }
    report.usable_for_decision()
}

/// 4.1：同一台机器连跑两轮同一测量集，输出两份报告 + 对比结论。
fn freeze(out_dir: Option<&str>) -> bool {
    let mut outputs = Vec::new();
    for phase in 1..=2 {
        match bod_app::perf_probe::run_detailed(&environment_note(), &commit_note()) {
            Ok(output) => outputs.push(output),
            Err(err) => {
                println!("[freeze] FAIL 第 {phase} 轮测量未完成：{err}");
                return false;
            }
        }
    }
    let (first, second) = (&outputs[0], &outputs[1]);
    if !first.baseline.usable_for_decision() || !second.baseline.usable_for_decision() {
        println!("[freeze] FAIL 有报告不可作为决策输入（存在 Target 项或缺命令/样本）");
        return false;
    }

    let tolerance = bod_app::capacity_evaluation::PHASE_TOLERANCE_PCT;
    let comparison =
        bod_app::capacity_evaluation::compare_phases(&first.baseline, &second.baseline, tolerance);
    let os = env::consts::OS;

    if let Some(dir) = out_dir {
        let phase1 = format!("{dir}/p7-phase1-{os}.md");
        let phase2 = format!("{dir}/p7-phase2-{os}.md");
        let summary = format!("{dir}/p7-two-phase-{os}.md");
        for (path, text) in [
            (
                phase1.as_str(),
                bod_app::capacity_evaluation::render_markdown(&first.baseline, &[]),
            ),
            (
                phase2.as_str(),
                bod_app::capacity_evaluation::render_markdown(&second.baseline, &[]),
            ),
            (
                summary.as_str(),
                bod_app::capacity_evaluation::render_phase_comparison(
                    &comparison,
                    &first.baseline,
                    &second.baseline,
                    tolerance,
                ),
            ),
        ] {
            if let Err(err) = fs::write(path, text) {
                println!("[freeze] FAIL 报告写入 {path} 失败：{err}");
                return false;
            }
            println!("[freeze] 已写入 {path}");
        }
    } else {
        println!(
            "{}",
            bod_app::capacity_evaluation::render_phase_comparison(
                &comparison,
                &first.baseline,
                &second.baseline,
                tolerance,
            )
        );
    }

    let promotable = comparison.promotable();
    let unresolved = comparison.unresolved();
    println!(
        "[freeze] 容差 ±{tolerance:.0}%：可转 Measured {} 项，保留原状态 {} 项",
        promotable.len(),
        unresolved.len()
    );
    match bod_app::capacity_evaluation::freeze_budget(&comparison.stage()) {
        Ok(label) => println!("[freeze] 预算冻结：{label}"),
        Err(reason) => println!("[freeze] 预算未冻结：{reason}"),
    }
    true
}

/// 证据发布检查：判定"能不能发"，脱敏命中只报类别与次数，不打印原值。
///
/// 外部发布必须显式给 `--approver` 与 `--scope`：工具不代替人批。
fn evidence(flags: &[String]) -> bool {
    use bod_app::evidence_publication::{Audience, HumanApproval, prepare, scrub};

    let mut mode: Option<&str> = None;
    let mut path: Option<&str> = None;
    let mut out: Option<&str> = None;
    let mut audience = Audience::TeamArchive;
    let mut approver: Option<&str> = None;
    let mut scope: Option<&str> = None;

    let mut index = 0;
    while index < flags.len() {
        match flags[index].as_str() {
            "--check" | "--scrub" => {
                mode = Some(flags[index].trim_start_matches('-'));
                path = flags.get(index + 1).map(String::as_str);
                index += 2;
            }
            "--out" => {
                out = flags.get(index + 1).map(String::as_str);
                index += 2;
            }
            "--audience" => {
                let Some(value) = flags.get(index + 1) else {
                    println!("[evidence] FAIL --audience 需要一个值");
                    return false;
                };
                match Audience::parse(value) {
                    Some(parsed) => audience = parsed,
                    None => {
                        println!("[evidence] FAIL 未知受众 {value}（local/team/external）");
                        return false;
                    }
                }
                index += 2;
            }
            "--approver" => {
                approver = flags.get(index + 1).map(String::as_str);
                index += 2;
            }
            "--scope" => {
                scope = flags.get(index + 1).map(String::as_str);
                index += 2;
            }
            other => {
                println!("[evidence] FAIL 不支持的参数 {other}");
                return false;
            }
        }
    }

    let (Some(mode), Some(path)) = (mode, path) else {
        println!("[evidence] FAIL 需要 --check <path> 或 --scrub <path>");
        return false;
    };
    let text = match fs::read_to_string(path) {
        Ok(text) => text,
        Err(err) => {
            println!("[evidence] FAIL 读取 {path} 失败：{err}");
            return false;
        }
    };

    if mode == "scrub" {
        let outcome = scrub(&text);
        println!(
            "[evidence] {}：{}",
            outcome.summary(),
            if outcome.is_clean() {
                "无残留"
            } else {
                "有残留"
            }
        );
        for finding in &outcome.residual {
            println!("  - 残留：{finding}");
        }
        match out {
            Some(target) => match fs::write(target, &outcome.body) {
                Ok(()) => {
                    println!("[evidence] 已写入脱敏副本 {target}");
                    true
                }
                Err(err) => {
                    println!("[evidence] FAIL 写入 {target} 失败：{err}");
                    false
                }
            },
            None => {
                print!("{}", outcome.body);
                true
            }
        }
    } else {
        let approval = match (approver, scope) {
            (Some(approver), Some(scope)) => Some(HumanApproval::new(approver, scope, now_ms())),
            _ => None,
        };
        match prepare(audience, &text, approval.as_ref()) {
            Ok(publication) => {
                println!(
                    "[evidence] 可发布（{}）：{}",
                    publication.audience.as_str(),
                    publication.outcome.summary()
                );
                if let Some(by) = publication.approved_by {
                    println!("[evidence] 批准人：{by}");
                }
                println!("[evidence] 注意：本检查只证明机械脱敏完成，业务事实仍需人工判断");
                true
            }
            Err(blockers) => {
                println!(
                    "[evidence] 不可发布（{}）：{} 项阻断",
                    audience.as_str(),
                    blockers.len()
                );
                for blocker in blockers {
                    println!("  - {blocker}");
                }
                false
            }
        }
    }
}

/// 跨平台验证触发判定。退出码直接编码结论，供脚本组合：
/// 0 可只跑单平台 / 1 必须跨平台 / 2 无法判定（按必须处理）。
fn cross(args: &[String]) -> ExitCode {
    use cross_check::DiffSpec;

    let mut from: Option<String> = None;
    let mut to: Option<String> = None;
    let mut staged = false;
    let mut worktree = false;
    let mut explain = false;

    let mut index = 0;
    while index < args.len() {
        match args[index].as_str() {
            "--from" => match args.get(index + 1) {
                Some(value) => {
                    from = Some(value.clone());
                    index += 2;
                }
                None => {
                    println!("[cross] FAIL --from 缺少参数");
                    return ExitCode::from(2);
                }
            },
            "--to" => match args.get(index + 1) {
                Some(value) => {
                    to = Some(value.clone());
                    index += 2;
                }
                None => {
                    println!("[cross] FAIL --to 缺少参数");
                    return ExitCode::from(2);
                }
            },
            "--staged" => {
                staged = true;
                index += 1;
            }
            "--worktree" => {
                worktree = true;
                index += 1;
            }
            "--explain" => {
                explain = true;
                index += 1;
            }
            other => {
                println!("[cross] FAIL 未知参数 {other}");
                println!(
                    "[cross] 用法：cross [--from REV] [--to REV] | --staged | --worktree [--explain]"
                );
                return ExitCode::from(2);
            }
        }
    }

    // 三种 diff 基准互斥：混着给会让人以为比较了某两处，实际只用了其中一个。
    let modes = [staged, worktree, from.is_some() || to.is_some()]
        .iter()
        .filter(|flag| **flag)
        .count();
    if modes > 1 {
        println!("[cross] FAIL --from/--to、--staged、--worktree 只能选一种");
        return ExitCode::from(2);
    }

    let spec = if staged {
        DiffSpec::Staged
    } else if worktree {
        DiffSpec::Worktree
    } else {
        DiffSpec::Range {
            from: from.unwrap_or_else(|| "HEAD~1".to_string()),
            to: to.unwrap_or_else(|| "HEAD".to_string()),
        }
    };

    let root = workspace_root();
    let result = cross_check::run(&root, &spec);
    print!(
        "{}",
        cross_check::render(&result.verdict, &result.scan, &spec, explain)
    );
    ExitCode::from(result.verdict.exit_code())
}

/// 模块可达性只读报表。成功即 0：孤岛是读数不是失败，避免变成第二个门禁。
/// 只有 `--check` 在「新增不可达 / 原可达退化」时退 1，格式错误一律退 2。
fn reach_command(args: &[String]) -> ExitCode {
    let mut crate_name = "bod-app".to_string();
    let mut top = 20usize;
    let mut all = false;
    let mut baseline_out: Option<String> = None;
    let mut baseline_in: Option<String> = None;

    let mut index = 0;
    while index < args.len() {
        let value = args.get(index + 1).cloned();
        match args[index].as_str() {
            "--crate" => match value {
                Some(text) => {
                    crate_name = text;
                    index += 2;
                }
                None => {
                    println!("[reach] FAIL --crate 缺少参数");
                    return ExitCode::from(2);
                }
            },
            "--top" => match value.and_then(|text| text.parse::<usize>().ok()) {
                Some(parsed) => {
                    top = parsed;
                    index += 2;
                }
                None => {
                    println!("[reach] FAIL --top 需要一个正整数");
                    return ExitCode::from(2);
                }
            },
            "--all" => {
                all = true;
                index += 1;
            }
            "--write-baseline" => match value {
                Some(text) => {
                    baseline_out = Some(text);
                    index += 2;
                }
                None => {
                    println!("[reach] FAIL --write-baseline 缺少路径");
                    return ExitCode::from(2);
                }
            },
            "--check" => match value {
                Some(text) => {
                    baseline_in = Some(text);
                    index += 2;
                }
                None => {
                    println!("[reach] FAIL --check 缺少路径");
                    return ExitCode::from(2);
                }
            },
            other => {
                println!("[reach] FAIL 未知参数 {other}");
                println!(
                    "[reach] 用法：reach [--crate NAME] [--top N | --all] | --write-baseline PATH | --check PATH"
                );
                return ExitCode::from(2);
            }
        }
    }

    let root = workspace_root();
    let report = match reach::collect(&root, &crate_name) {
        Ok(report) => report,
        Err(err) => {
            println!("[reach] FAIL {err}");
            return ExitCode::from(2);
        }
    };
    print!("{}", reach::render(&report, top, all));

    if let Some(path) = baseline_out {
        if let Some(parent) = Path::new(&path).parent()
            && !parent.as_os_str().is_empty()
            && let Err(err) = fs::create_dir_all(parent)
        {
            println!("[reach] FAIL 创建目录失败：{err}");
            return ExitCode::from(2);
        }
        if let Err(err) = fs::write(&path, reach::baseline_text(&report)) {
            println!("[reach] FAIL 写入基线失败：{err}");
            return ExitCode::from(2);
        }
        println!("[reach] 基线已写入 {path}");
    }

    if let Some(path) = baseline_in {
        let text = match fs::read_to_string(&path) {
            Ok(text) => text,
            Err(err) => {
                println!("[reach] FAIL 读不了基线 {path}：{err}");
                return ExitCode::from(2);
            }
        };
        let entries = match reach::parse_baseline(&text) {
            Ok(entries) => entries,
            Err(err) => {
                println!("[reach] FAIL 基线格式错误：{err}");
                return ExitCode::from(2);
            }
        };
        let drift = reach::compare(&report, &entries);
        print!("{}", reach::render_drift(&drift));
        if !drift.is_clean() {
            return ExitCode::from(1);
        }
    }

    ExitCode::SUCCESS
}

fn print_help() {
    println!("usage: xtask <command> [options]");
    println!(
        "  verify --stage P0   G-1 依赖方向、桥接白名单、出口结论、AGENTS.md 声明与契约产物校验"
    );
    println!("  migration-check     全部迁移表覆盖与破坏性 DDL 检查");
    println!("  archive-plan CHANGE...  只读预览共享需求与串行顺序，不执行归档");
    println!(
        "  archive-admit CHANGE --evidence PATH --consistency PATH  登记集成/一致性证据并准入，不执行归档"
    );
    println!("  archive-stage CHANGE  在跨进程锁下隔离暂存完整候选树，不写入现行规格");
    println!("  archive-commit CHANGE  按可恢复日志写入现行规格并把 Change 迁入 archive/");
    println!("  merge-inspect REPO TARGET CANDIDATE MERGE 只读核对 Git 提交双亲，不执行合并或验收");
    println!("  bench [--out PATH]  P7 容量基线实测（Markdown 报告）");
    println!("  freeze [--out-dir DIR] 连跑两轮同一测量集并对比（4.1 预算冻结）");
    println!("  drill --list        P2—P6 真实演练案件清单");
    println!("  drill --template CASE [--out PATH]  生成空白记录（填空后仍需人工判定）");
    println!("  drill --check PATH 校验记录完整性（只查是否填完，不给通过结论）");
    println!("  drill --render PATH  把记录渲染成报告片段（结论固定为未结论）");
    println!("  evidence --check PATH [--audience local|team|external] [--approver A --scope S]");
    println!("  evidence --scrub PATH [--out PATH]  输出脱敏副本（只打印命中类别，不回显原值）");
    println!("  impact [--from REV] [--to REV] [--out PATH]  P3 G-31：用真实提交跑影响评估");
    println!("  revalidate [--from REV] [--to REV] [--out PATH] [--budget N] [--cargo PATH]");
    println!("               P3 5.2：真跑重验 + rustc 真值核对漏项 + 走一遍再次接受");
    println!("  cross [--from REV] [--to REV] | --staged | --worktree [--explain]");
    println!("               跨平台验证触发判定：退出码 0 可单平台 / 1 必须跨平台 / 2 无法判定");
    println!("  reach [--crate NAME] [--top N | --all]   模块可达性只读报表（孤岛/仅测试）");
    println!("  reach --write-baseline PATH              冻结当前读数作为基线");
    println!("  reach --check PATH                       与基线比对：新增不可达或退化则退 1");
    println!(
        "  workbench-dto [--check]                  从 verification/openapi.json 生成工作台 DTO（--check 只查漂移）"
    );
    println!(
        "  purpose-check [--check]                  校验用途清单并生成 verification/reports/privacy-purposes-<版本>.md（--check 只查漂移）"
    );
    println!("  --self-test         违例注入自测");
}

/// P3 2.6：真实提交 → 真实模块图 → G-31 影响评估。只输出读数，不判通过。
fn impact(args: &[String]) -> bool {
    let mut from = "HEAD~1".to_string();
    let mut to = "HEAD".to_string();
    let mut out: Option<String> = None;
    let mut index = 0;
    while index < args.len() {
        let value = args.get(index + 1);
        match args[index].as_str() {
            "--from" => match value {
                Some(text) => {
                    from = text.clone();
                    index += 2;
                }
                None => {
                    println!("[impact] FAIL --from 缺少参数");
                    return false;
                }
            },
            "--to" => match value {
                Some(text) => {
                    to = text.clone();
                    index += 2;
                }
                None => {
                    println!("[impact] FAIL --to 缺少参数");
                    return false;
                }
            },
            "--out" => match value {
                Some(text) => {
                    out = Some(text.clone());
                    index += 2;
                }
                None => {
                    println!("[impact] FAIL --out 缺少参数");
                    return false;
                }
            },
            other => {
                println!("[impact] FAIL 未知参数 {other}");
                return false;
            }
        }
    }

    let root = workspace_root();
    let run = match impact_sample::run(&root, &from, &to, now_ms()) {
        Ok(run) => run,
        Err(err) => {
            println!("[impact] FAIL {err}");
            return false;
        }
    };
    let report = impact_sample::render(&run);
    if let Some(path) = out {
        if let Some(parent) = Path::new(&path).parent()
            && !parent.as_os_str().is_empty()
            && let Err(err) = fs::create_dir_all(parent)
        {
            println!("[impact] FAIL 创建目录失败：{err}");
            return false;
        }
        if let Err(err) = fs::write(&path, &report) {
            println!("[impact] FAIL 写入失败：{err}");
            return false;
        }
        println!("[impact] 已写入 {path}");
    } else {
        print!("{report}");
    }
    let certain: usize = run.assessments.iter().map(|(_, a)| a.certain.len()).sum();
    let possible: usize = run.assessments.iter().map(|(_, a)| a.possible.len()).sum();
    let unknown: usize = run.assessments.iter().map(|(_, a)| a.unknown.len()).sum();
    println!(
        "[impact] {} 个变化点；确定 {} / 可能 {} / 未知 {}；规则 {}；判定由评审给出",
        run.changes.len(),
        certain,
        possible,
        unknown,
        impact_sample::RULE_VERSION
    );
    true
}

/// P3 5.2：真跑重验、核对漏项、走一遍再次接受。只输出读数，不给通过结论。
fn revalidate(args: &[String]) -> bool {
    let root = workspace_root();
    let mut from = "HEAD~1".to_string();
    let mut to = "HEAD".to_string();
    let mut out: Option<String> = None;
    let mut budget = revalidate::DEFAULT_BUDGET;
    let mut cargo = env::var("CARGO").unwrap_or_else(|_| "cargo".to_string());
    let mut work: Option<PathBuf> = None;
    let mut operator = env::var("USERNAME")
        .or_else(|_| env::var("USER"))
        .unwrap_or_else(|_| "operator:local".to_string());
    let mut producer = "agent:workbuddy".to_string();

    let mut index = 0;
    while index < args.len() {
        let value = args.get(index + 1).cloned();
        let take = |value: Option<String>, flag: &str| -> Option<String> {
            match value {
                Some(text) => Some(text),
                None => {
                    println!("[revalidate] FAIL {flag} 缺少参数");
                    None
                }
            }
        };
        match args[index].as_str() {
            "--from" => match take(value, "--from") {
                Some(text) => {
                    from = text;
                    index += 2;
                }
                None => return false,
            },
            "--to" => match take(value, "--to") {
                Some(text) => {
                    to = text;
                    index += 2;
                }
                None => return false,
            },
            "--out" => match take(value, "--out") {
                Some(text) => {
                    out = Some(text);
                    index += 2;
                }
                None => return false,
            },
            "--budget" => match take(value, "--budget").and_then(|text| text.parse().ok()) {
                Some(parsed) => {
                    budget = parsed;
                    index += 2;
                }
                None => {
                    println!("[revalidate] FAIL --budget 需要正整数");
                    return false;
                }
            },
            "--cargo" => match take(value, "--cargo") {
                Some(text) => {
                    cargo = text;
                    index += 2;
                }
                None => return false,
            },
            "--work" => match take(value, "--work") {
                Some(text) => {
                    work = Some(PathBuf::from(text));
                    index += 2;
                }
                None => return false,
            },
            "--operator" => match take(value, "--operator") {
                Some(text) => {
                    operator = text;
                    index += 2;
                }
                None => return false,
            },
            "--producer" => match take(value, "--producer") {
                Some(text) => {
                    producer = text;
                    index += 2;
                }
                None => return false,
            },
            other => {
                println!("[revalidate] FAIL 未知参数 {other}");
                return false;
            }
        }
    }

    let sample = match impact_sample::run(&root, &from, &to, now_ms()) {
        Ok(sample) => sample,
        Err(err) => {
            println!("[revalidate] FAIL {err}");
            return false;
        }
    };
    let work = work.unwrap_or_else(|| root.join("tmp").join("p3-5.2"));
    let run = revalidate::full(&root, &cargo, &work, &operator, &producer, sample, budget);
    let report = revalidate::render(&run, impact_sample::RULE_VERSION);

    if let Some(path) = out {
        if let Some(parent) = Path::new(&path).parent()
            && !parent.as_os_str().is_empty()
            && let Err(err) = fs::create_dir_all(parent)
        {
            println!("[revalidate] FAIL 创建目录失败：{err}");
            return false;
        }
        if let Err(err) = fs::write(&path, &report) {
            println!("[revalidate] FAIL 写入失败：{err}");
            return false;
        }
        println!("[revalidate] 已写入 {path}");
    } else {
        print!("{report}");
    }

    let empty = run
        .runs
        .iter()
        .filter(|item| item.kind == revalidate::RunKind::NoTestsExecuted)
        .count();
    let failed = run
        .runs
        .iter()
        .filter(|item| item.kind == revalidate::RunKind::Failed)
        .count();
    let build_failed = run
        .runs
        .iter()
        .filter(|item| item.kind == revalidate::RunKind::BuildFailed)
        .count();
    let executed: usize = run.runs.iter().map(|item| item.passed).sum();
    println!(
        "[revalidate] 提案 {} 条（丢弃 {}）、无效重验 {}、用例失败 {}、构建失败 {}、实际执行用例 {}；漏项 {}；再次接受 {}",
        run.plan.items.len(),
        run.plan.dropped.len(),
        empty,
        failed,
        build_failed,
        executed,
        run.gaps.missed.len(),
        run.reaccept
            .as_ref()
            .map(|record| record.outcome.as_str())
            .unwrap_or("未执行"),
    );
    println!("[revalidate] 判定由评审给出，本命令只记录读数");
    // 只把"命令没跑起来"当工具失败；空跑与失败是被记录的事实，不是工具错误。
    run.reaccept_error.is_none() && failed == 0 && build_failed == 0
}

/// 列出真实演练案件：只打印需要离开本机才能证明的那些，避免"演练做完了其实没验证"。
fn drill_list() -> bool {
    use bod_app::drill::{DRILL_CASES, DrillPhase};
    for phase in DrillPhase::all() {
        println!("[{}]", phase.as_str());
        for case in DRILL_CASES.iter().filter(|case| case.phase == phase) {
            println!(
                "  {}  {:<14} {}（{} 步 / {} 项读数）",
                case.id,
                case.requirement,
                case.scenario,
                case.steps.len(),
                case.readings.len()
            );
        }
    }
    println!(
        "[drill] 共 {} 个案件；记录只含读数，判定由出口评审给出",
        DRILL_CASES.len()
    );
    true
}

/// 生成空白模板。模板本身**不允许**通过校验：必须先填完实际观察与读数。
fn drill_template(case_id: &str, out: Option<&str>) -> bool {
    use bod_app::drill::{case_by_id, template, to_json};
    let Some(case) = case_by_id(case_id) else {
        println!("[drill] FAIL 未登记的案件 {case_id}；先运行 xtask drill --list");
        return false;
    };
    let commit = commit_note();
    let record = template(case, &commit, now_ms());
    let text = match to_json(&record) {
        Ok(text) => text,
        Err(err) => {
            println!("[drill] FAIL 模板序列化失败：{err}");
            return false;
        }
    };
    match out {
        Some(path) => {
            if let Some(parent) = std::path::Path::new(path).parent()
                && !parent.as_os_str().is_empty()
                && let Err(err) = fs::create_dir_all(parent)
            {
                println!("[drill] FAIL 创建目录失败：{err}");
                return false;
            }
            match fs::write(path, &text) {
                Ok(()) => {
                    println!("[drill] 已写入空白记录 {path}（填写前不可作为演练结果）");
                    true
                }
                Err(err) => {
                    println!("[drill] FAIL 写入 {path} 失败：{err}");
                    false
                }
            }
        }
        None => {
            println!("{text}");
            true
        }
    }
}

/// 校验记录：只报"缺什么"，不判"通过"。缺项即返回非 0。
fn drill_check(path: &str) -> bool {
    use bod_app::drill::{from_json, render_markdown, validate};
    let text = match fs::read_to_string(path) {
        Ok(text) => text,
        Err(err) => {
            println!("[drill] FAIL 读取 {path} 失败：{err}");
            return false;
        }
    };
    let record = match from_json(&text) {
        Ok(record) => record,
        Err(err) => {
            println!("[drill] FAIL {err}");
            return false;
        }
    };
    let problems = validate(&record);
    if problems.is_empty() {
        println!(
            "[drill] 记录完整：{}（{} 步 / {} 项读数）——完整性不等于通过，判定仍由评审给出",
            record.case,
            record.steps.len(),
            record.readings.len()
        );
        let out = render_markdown(&record);
        if out.contains("未结论") {
            return true;
        }
        println!("[drill] FAIL 渲染结果缺少未结论声明");
        return false;
    }
    println!("[drill] 记录未完成（{} 项）：", problems.len());
    for problem in problems {
        println!("  - {problem}");
    }
    false
}

/// 把记录渲染成报告片段。即使未填完也渲染：报告里会列出未完成项，便于交接。
fn drill_render(path: &str) -> bool {
    use bod_app::drill::{from_json, render_markdown};
    let text = match fs::read_to_string(path) {
        Ok(text) => text,
        Err(err) => {
            println!("[drill] FAIL 读取 {path} 失败：{err}");
            return false;
        }
    };
    match from_json(&text) {
        Ok(record) => {
            print!("{}", render_markdown(&record));
            true
        }
        Err(err) => {
            println!("[drill] FAIL {err}");
            false
        }
    }
}

fn main() -> ExitCode {
    let args: Vec<String> = env::args().skip(1).collect();
    let root = workspace_root();

    let passed = match args.as_slice() {
        [cmd] if cmd == "--self-test" || cmd == "self-test" => self_test(),
        [cmd] if cmd == "migration-check" => migration_check(&root),
        [cmd] if cmd == "bench" => bench(None),
        [cmd, flag, path] if cmd == "bench" && flag == "--out" => bench(Some(path.as_str())),
        [cmd] if cmd == "freeze" => freeze(None),
        [cmd, flag, path] if cmd == "freeze" && flag == "--out-dir" => freeze(Some(path.as_str())),
        [cmd, flag] if cmd == "drill" && flag == "--list" => drill_list(),
        [cmd, flag, case] if cmd == "drill" && flag == "--template" => drill_template(case, None),
        [cmd, flag, case, out_flag, out]
            if cmd == "drill" && flag == "--template" && out_flag == "--out" =>
        {
            drill_template(case, Some(out.as_str()))
        }
        [cmd, flag, path] if cmd == "drill" && flag == "--check" => drill_check(path),
        [cmd, flag, path] if cmd == "drill" && flag == "--render" => drill_render(path),
        [cmd, rest @ ..] if cmd == "evidence" => evidence(rest),
        // cross 的退出码 2 表示「无法判定」，不能折叠成 false/FAILURE 的 1。
        [cmd, rest @ ..] if cmd == "cross" => return cross(rest),
        [cmd, rest @ ..] if cmd == "reach" => return reach_command(rest),
        [cmd, rest @ ..] if cmd == "impact" => impact(rest),
        [cmd, rest @ ..] if cmd == "revalidate" => revalidate(rest),
        [cmd, rest @ ..] if cmd == "workbench-dto" => workbench_dto::run(&root, rest),
        [cmd, rest @ ..] if cmd == "purpose-check" => purpose_check::run(&root, rest),
        [cmd, rest @ ..] if cmd == "archive-plan" => archive_plan::run(&root, rest),
        [cmd, rest @ ..] if cmd == "archive-admit" => archive_admit::run(&root, rest),
        [cmd, rest @ ..] if cmd == "archive-stage" => archive_stage::run(&root, rest),
        [cmd, rest @ ..] if cmd == "archive-commit" => archive_commit::run(&root, rest),
        [cmd, repo, target, candidate, merge] if cmd == "merge-inspect" => {
            use bod_app::merge_queue::{MergeCandidate, MergeQueue, MergeRequest};
            let mut queue = MergeQueue::new("inspection-only");
            queue.enqueue(MergeRequest {
                request_id: "inspection".into(),
                candidate: MergeCandidate {
                    candidate_id: "inspection".into(),
                    branch: "inspection".into(),
                    head_commit: candidate.clone(),
                    base_target: target.clone(),
                    claims: vec![],
                },
                target_ref: "inspection-only".into(),
            });
            match queue.begin_git_verification(Path::new(repo), target, merge) {
                Ok(ticket) => {
                    println!(
                        "[merge-inspect] 双亲匹配，提交 {}；未执行内容验证、ref 更新或验收",
                        ticket.combination
                    );
                    true
                }
                Err(err) => {
                    eprintln!("[merge-inspect] FAIL {err}");
                    false
                }
            }
        }
        [cmd, opt, stage] if cmd == "verify" && opt == "--stage" && stage == "P0" => {
            verify_stage_p0(&root)
        }
        _ => {
            print_help();
            false
        }
    };

    if passed {
        ExitCode::SUCCESS
    } else {
        ExitCode::FAILURE
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_dependencies_section_only() {
        let manifest = r#"
[package]
name = "x"

[dependencies]
serde = "1"
tokio = { version = "1", features = ["rt"] }

[dev-dependencies]
proptest = "1"
"#;
        let deps = parse_dependencies(manifest);
        assert_eq!(deps, vec!["serde", "tokio"]);
    }

    #[test]
    fn detects_forbidden_dependency() {
        let m = "[dependencies]\nbod-app = { path = \"../bod-app\" }\n";
        let rules = forbidden_rules();
        let core_forbidden = rules
            .iter()
            .find(|(name, _)| *name == "bod-core")
            .map(|(_, f)| *f)
            .unwrap();
        let v = check_manifest("bod-core", m, core_forbidden);
        assert!(v.iter().any(|x| x.forbidden == "bod-app"));
    }

    #[test]
    fn allows_clean_dependencies() {
        let m = "[dependencies]\nserde = \"1\"\n";
        let rules = forbidden_rules();
        let core_forbidden = rules
            .iter()
            .find(|(name, _)| *name == "bod-core")
            .map(|(_, f)| *f)
            .unwrap();
        assert!(check_manifest("bod-core", m, core_forbidden).is_empty());
    }

    #[test]
    fn self_test_passes() {
        assert!(self_test());
    }

    #[test]
    fn frontend_dependency_in_a_rust_manifest_is_a_violation() {
        let m = "[dependencies]\nserde = \"1\"\n\n[build-dependencies]\nvue = \"3\"\n";
        let hits = frontend_dep_hits(m);
        assert_eq!(hits, vec!["build-dependencies:vue".to_string()]);
    }

    #[test]
    fn frontend_dependency_is_not_confused_with_a_similarly_named_crate() {
        // `vues` / `vite-plugin` 这类名字不是前端依赖；判据必须是键名精确相等，
        // 否则守卫会因为别人的 crate 名里带个前缀就误报，最后被当成噪音关掉。
        let m = "[dependencies]\nvues = \"1\"\nvite-plugin = \"0.1\"\n";
        assert!(frontend_dep_hits(m).is_empty());
    }

    #[test]
    fn frontend_dependency_in_table_form_is_a_violation() {
        // 第一版守卫只认 `vue = "3"`，`[dependencies.vue]` 悄悄通过——反证时才发现。
        let m = "[dependencies.vue]\nversion = \"3\"\n";
        assert_eq!(frontend_dep_hits(m), vec!["dependencies.vue".to_string()]);

        let nested = "[target.'cfg(unix)'.dev-dependencies.vite]\nversion = \"6\"\n";
        assert_eq!(
            frontend_dep_hits(nested),
            vec!["target.'cfg(unix)'.dev-dependencies.vite".to_string()]
        );
    }

    #[test]
    fn migration_inspector_accepts_clean_script() {
        let (_, required) = MIGRATION_TABLES[0];
        let mut sql = String::new();
        for &table in required {
            sql.push_str(&format!(
                "CREATE TABLE IF NOT EXISTS {table} (id TEXT PRIMARY KEY);\n"
            ));
        }
        let (missing, destructive) = inspect_migration_tables(&sql, required);
        assert!(missing.is_empty());
        assert!(destructive.is_empty());
    }

    #[test]
    fn migration_inspector_detects_missing_table_and_destructive_ddl() {
        let sql = "CREATE TABLE IF NOT EXISTS events (id TEXT);\nDROP TABLE issues;\n";
        let (missing, destructive) = inspect_migration_tables(sql, &["events", "issues"]);
        assert!(missing.contains(&"issues"));
        assert_eq!(destructive, vec!["DROP TABLE issues;".to_string()]);
    }

    #[test]
    fn repository_migrations_pass() {
        let root = workspace_root();
        for (file, required) in MIGRATION_TABLES {
            let path = root.join("crates/bod-app/migrations").join(file);
            let sql = fs::read_to_string(path).expect("迁移脚本应存在");
            let (missing, destructive) = inspect_migration_tables(&sql, required);
            assert!(missing.is_empty(), "{file} 缺少表: {missing:?}");
            assert!(
                destructive.is_empty(),
                "{file} 含破坏性 DDL: {destructive:?}"
            );
        }
    }
}
