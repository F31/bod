//! P3 5.3 的漂移检查：出口报告、支持矩阵与任务勾选三处不能各说各话。
//! 6.4 终评后 6.1–6.4 均已勾；G-7 不得升 implemented，三项不得升 Supported。

use std::collections::BTreeSet;

const TASKS: &str =
    include_str!("../../../openspec/changes/archive/2026-12-07-p3-change-collaboration/tasks.md");
const GATES: &str = include_str!("../../../verification/gates.yaml");
const REVIEW: &str = include_str!("../../../reviews/p3-six-four-rereview.md");
const FINAL: &str = include_str!("../../../reviews/p3-six-four-final.md");
const NARROW: &str = include_str!("../../../reviews/p3-six-three-narrowing.md");
const DESIGN: &str =
    include_str!("../../../openspec/changes/archive/2026-12-07-p3-change-collaboration/design.md");

fn task_state(id: &str) -> Option<bool> {
    for line in TASKS.lines() {
        let trimmed = line.trim_start();
        let (checked, rest) = if let Some(rest) = trimmed.strip_prefix("- [x] ") {
            (true, rest)
        } else if let Some(rest) = trimmed.strip_prefix("- [ ] ") {
            (false, rest)
        } else {
            continue;
        };
        if rest.split_whitespace().next() == Some(id) {
            return Some(checked);
        }
    }
    None
}

#[test]
fn checked_tasks_match_available_evidence() {
    // 2.6 已用本仓库真实提交（a9c80d5 / 157298b）跑出 G-31 报告；
    // 5.2 已用同一对提交走完"发现 → 提案 → 真跑重验 → 漏项核对 → 再次接受"
    // （`xtask revalidate`，两平台各一次），故可勾选。
    assert_eq!(
        task_state("2.6"),
        Some(true),
        "2.6 已有真实接口样本与报告，应勾选"
    );
    assert_eq!(
        task_state("5.2"),
        Some(true),
        "5.2 已有两平台完整链路记录，应勾选"
    );
    for id in ["1.1", "1.6", "2.5", "3.6", "4.5", "5.1", "5.3"] {
        assert_eq!(task_state(id), Some(true), "任务 {id} 应已勾选");
    }
}

#[test]
fn every_cited_test_target_exists_on_disk() {
    let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR"));
    for target in ["p3_openspec", "p3_impact", "p3_merge", "p3_plan"] {
        let path = root.join("tests").join(format!("{target}.rs"));
        assert!(path.is_file(), "报告引用的测试目标 {target} 不存在");
    }
    for module in [
        "openspec_integration",
        "impact_revalidation",
        "merge_queue",
        "collaboration_plan",
        "coding_integration",
        "workspace_safety",
    ] {
        let path = root.join("src").join(format!("{module}.rs"));
        assert!(path.is_file(), "报告引用的模块 {module} 不存在");
    }
}

#[test]
fn checked_task_ids_are_unique() {
    let mut seen = BTreeSet::new();
    for line in TASKS.lines() {
        let trimmed = line.trim_start();
        let Some(rest) = trimmed
            .strip_prefix("- [x] ")
            .or_else(|| trimmed.strip_prefix("- [ ] "))
        else {
            continue;
        };
        let Some(id) = rest.split_whitespace().next() else {
            continue;
        };
        if !id.chars().next().is_some_and(|ch| ch.is_ascii_digit()) {
            continue;
        }
        assert!(seen.insert(id.to_string()), "任务编号 {id} 重复");
    }
}

fn gate_block(id: &str) -> &'static str {
    let marker = format!("- id: {id}");
    let start = GATES
        .find(&marker)
        .unwrap_or_else(|| panic!("gates.yaml 缺少 {id}"));
    let rest = &GATES[start + marker.len()..];
    let end = rest.find("\n- id: ").unwrap_or(rest.len());
    &rest[..end]
}

#[test]
fn six_four_is_checked_after_final_review() {
    assert_eq!(task_state("6.2"), Some(true), "6.2 归档协调应已勾选");
    assert_eq!(task_state("6.3"), Some(true), "6.3 按原文收窄后应勾选");
    assert_eq!(task_state("6.4"), Some(true), "6.4 终评后应勾选");
}

#[test]
fn g7_stays_planned_and_no_longer_lists_six_two_as_a_gap() {
    let block = gate_block("G-7");
    assert!(
        block.contains("status: planned"),
        "G-7 在 6.4 中期评审后仍须 planned：{block}"
    );
    assert!(
        !block.contains("status: implemented"),
        "6.4 不得把 G-7 升为 implemented：{block}"
    );
    assert!(
        !block.contains("\n  tests:"),
        "planned 不得填 tests，避免把计划路径当证据：{block}"
    );
    assert!(
        block.contains("两个 Agent 执行进程真实并发"),
        "G-7 剩余缺口须保留两个 Agent 执行进程：{block}"
    );
    assert!(
        block.contains("HTTP 写入口") && block.contains("ADR-0011"),
        "HTTP 写须标明现行归属（ADR-0011），不得再当 P3 缺口：{block}"
    );
    assert!(
        block.contains("跨宿主身份归 P6"),
        "跨宿主身份须标明归 P6：{block}"
    );
    assert!(
        block.contains("6.2 归档协调已接通"),
        "G-7 不得再把已勾选的 6.2 列进剩余缺口：{block}"
    );
    assert!(
        block.contains("6.3 生产合并队列已接通"),
        "G-7 不得再把已勾选的 6.3 列进剩余缺口：{block}"
    );
    assert!(
        block.contains("6.4 终评已勾选"),
        "G-7 须记下 6.4 终评已勾选：{block}"
    );
    assert!(
        !block.contains("与 6.2"),
        "G-7 note 不得再用「与 6.2」把归档协调写成未完成：{block}"
    );
}

#[test]
fn six_four_review_forbids_supported_promotion() {
    assert!(
        DESIGN.contains("### 6.4 出口中期评审"),
        "design.md 须留下 6.4 中期评审冻结"
    );
    assert!(REVIEW.contains("6.4 保持未勾"), "评审须写明 6.4 保持未勾");
    assert!(
        REVIEW.contains("0 行 Supported"),
        "评审须锁住支持矩阵 §9 为 0 行 Supported"
    );
    assert!(
        REVIEW.contains("多 Agent 并行") && REVIEW.contains("跨语言") && REVIEW.contains("强隔离"),
        "评审须点名三项不得升格的能力"
    );
    assert!(
        REVIEW.contains("G-7 保持 planned"),
        "评审须锁住 G-7 planned"
    );
    assert!(
        REVIEW.contains("不得因归档升为 Supported"),
        "中期评审须写明三项不得因归档升格"
    );
}

#[test]
fn six_four_final_review_checks_the_task_and_keeps_the_lock() {
    assert!(
        DESIGN.contains("### 6.4 出口终评"),
        "design.md 须留下 6.4 终评冻结"
    );
    assert!(
        FINAL.contains("6.4 按**原文**勾选") || FINAL.contains("6.4 按原文勾选"),
        "终评须写明按原文勾选"
    );
    assert!(
        FINAL.contains("0 行 Supported"),
        "终评须锁住支持矩阵 §9 为 0 行 Supported"
    );
    assert!(
        FINAL.contains("多 Agent 并行") && FINAL.contains("跨语言") && FINAL.contains("强隔离"),
        "终评须点名三项不得升格的能力"
    );
    assert!(
        FINAL.contains("G-7 保持 `planned`") || FINAL.contains("G-7 保持 planned"),
        "终评须锁住 G-7 planned"
    );
    assert!(
        FINAL.contains("不得因归档升为 Supported"),
        "终评须再锁三项不得因归档升格"
    );
    assert!(FINAL.contains("仍未归档"), "勾选 6.4 不得被读成 P3 已归档");
}

#[test]
fn six_three_narrowing_unbundles_g7_gaps_from_the_task() {
    assert!(
        DESIGN.contains("### 6.3 收窄勾选"),
        "design.md 须留下 6.3 收窄冻结"
    );
    assert!(
        NARROW.contains("6.3 按**原文**勾选") || NARROW.contains("6.3 按原文勾选"),
        "收窄评审须写明按原文勾选"
    );
    assert!(
        NARROW.contains("ADR-0009") && NARROW.contains("范围外"),
        "HTTP 写须定性为范围外"
    );
    assert!(NARROW.contains("等上游 P6"), "跨宿主身份须定性为等上游 P6");
    assert!(
        NARROW.contains("G-7 欠账") && NARROW.contains("G-7 保持 `planned`"),
        "两个 Agent 进程须留在 G-7 planned"
    );
    assert!(NARROW.contains("不勾选 6.4"), "收窄勾选不得顺手勾 6.4");
}

#[test]
fn g29_does_not_claim_strong_isolation() {
    let block = gate_block("G-29");
    assert!(
        block.contains("status: implemented"),
        "G-29 协作隔离保持 implemented：{block}"
    );
    assert!(
        block.contains("强隔离不在本门禁内"),
        "G-29 不得被读成强隔离已验证：{block}"
    );
}
