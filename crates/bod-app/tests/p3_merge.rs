//! P3 3.1—3.6 的漂移检查。

use std::collections::BTreeSet;

const MODULE: &str = include_str!("../src/merge_queue.rs");
const BINDING: &str = include_str!("../src/store/merge_binding.rs");
const LIB: &str = include_str!("../src/lib.rs");
const TASKS: &str =
    include_str!("../../../openspec/changes/archive/2026-12-07-p3-change-collaboration/tasks.md");

#[test]
fn module_is_exported_and_four_write_limits_are_kept() {
    assert!(LIB.contains("pub mod merge_queue;"), "模块必须导出");
    assert!(MODULE.contains("pub const DEFAULT_WRITE_LIMITS"));
    assert!(MODULE.contains("\"symlink_traversal\""));
    assert!(MODULE.contains("\"git_admin_dir\""));
}

#[test]
fn tasks_3_1_to_3_6_are_checked() {
    let mut checked = BTreeSet::new();
    for line in TASKS.lines() {
        let trimmed = line.trim_start();
        let Some(rest) = trimmed.strip_prefix("- [x] ") else {
            continue;
        };
        if let Some(id) = rest.split_whitespace().next() {
            checked.insert(id.to_string());
        }
    }
    for id in ["3.1", "3.2", "3.3", "3.4", "3.5", "3.6"] {
        assert!(checked.contains(id), "任务 {id} 应已勾选");
    }
}

#[test]
fn six_three_is_checked_after_production_queue_and_narrowing() {
    assert!(
        TASKS.lines().any(|line| line.contains("- [x] 6.3 ")),
        "6.3 原文已由生产队列兑现并收窄勾选"
    );
    assert!(
        !TASKS.lines().any(|line| line.contains("- [ ] 6.3 ")),
        "6.3 不得保持未勾"
    );
}

#[test]
fn six_four_is_checked_after_final_review() {
    assert!(
        TASKS.lines().any(|line| line.contains("- [x] 6.4 ")),
        "6.4 终评后应勾选"
    );
    assert!(
        !TASKS.lines().any(|line| line.contains("- [ ] 6.4 ")),
        "6.4 不得保持未勾"
    );
}

#[test]
fn g7_closed_loop_case_is_named_on_the_persist_path() {
    assert!(
        BINDING.contains(
            "fn two_attempts_close_the_repository_loop_with_conflict_rebuild_and_combination"
        ),
        "G-7 双 Attempt 闭环必须落在持久生产入口上"
    );
    assert!(
        BINDING.contains("同一公共 schema 的第二 Attempt 必须被契约冲突门拦住"),
        "共享契约冲突断言不得被删成空转"
    );
}
