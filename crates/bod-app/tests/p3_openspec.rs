//! P3 任务 1.6 的漂移检查：规格说明、实现与任务进度三者不能各说各话。
//!
//! 三类检查：
//! 1. **可追溯**：delta 里每条 requirement 的标题都要在 spec note 里出现（1.6 的验收条件）；
//! 2. **用例名不漂**：note「命名用例」表里列的每个名字，必须真是模块里的测试函数；
//! 3. **口径不松**：note 必须写明「勾选不是验收证据」「不按行号或显示编号」这两条硬规则。

const LIB: &str = include_str!("../src/lib.rs");
const COORD: &str = include_str!("../src/archive_coordination.rs");
const LOCK: &str = include_str!("../src/archive_coordination/lock.rs");
const STAGE: &str = include_str!("../src/archive_coordination/stage.rs");
const DELTA: &str = include_str!("../src/archive_coordination/delta.rs");
const COMMIT: &str = include_str!("../src/archive_coordination/commit.rs");
const TASKS: &str =
    include_str!("../../../openspec/changes/archive/2026-12-07-p3-change-collaboration/tasks.md");
const XTASK_ADMIT: &str = include_str!("../../../xtask/src/archive_admit.rs");
const XTASK_STAGE: &str = include_str!("../../../xtask/src/archive_stage.rs");
const XTASK_COMMIT: &str = include_str!("../../../xtask/src/archive_commit.rs");
const XTASK_MAIN: &str = include_str!("../../../xtask/src/main.rs");

#[test]
fn archive_coordination_is_wired_and_six_two_is_checked() {
    assert!(
        LIB.contains("pub mod archive_coordination;"),
        "准入模块必须导出"
    );
    assert!(
        XTASK_MAIN.contains("archive_admit::run"),
        "生产入口必须接到 xtask archive-admit"
    );
    assert!(
        XTASK_MAIN.contains("archive_stage::run"),
        "生产入口必须接到 xtask archive-stage"
    );
    assert!(
        XTASK_MAIN.contains("archive-admit CHANGE --evidence PATH --consistency PATH"),
        "帮助文本必须列出证据路径，不能暗示 --passed"
    );
    assert!(
        XTASK_MAIN.contains("archive-stage CHANGE"),
        "帮助文本必须列出暂存入口"
    );
    assert!(
        XTASK_MAIN.contains("archive_commit::run"),
        "生产入口必须接到 xtask archive-commit"
    );
    assert!(
        XTASK_MAIN.contains("archive-commit CHANGE"),
        "帮助文本必须列出提交入口"
    );
    assert!(
        !XTASK_ADMIT.contains("--passed") || XTASK_ADMIT.contains("BOD_ARCHIVE_SELF_REPORTED"),
        "CLI 若提到 --passed 只能是拒绝分支"
    );
    for name in [
        "fn admit_refuses_without_persisted_evidence",
        "fn admit_refuses_when_spec_or_baseline_digest_moved",
        "fn admit_binds_digests_once_and_replays",
        "fn admit_refuses_path_escape",
        "fn recorded_facts_have_no_passed_field",
    ] {
        assert!(COORD.contains(name), "缺少命名用例 {name}");
    }
    for name in [
        "fn live_lock_is_not_stolen_by_waiting",
        "fn concurrent_processes_second_gets_busy",
    ] {
        assert!(LOCK.contains(name), "缺少锁用例 {name}");
    }
    assert!(
        !LOCK.contains("fn steal")
            && !LOCK.contains("expires_at")
            && !LOCK.contains("fn recover")
            && !LOCK.contains("lease_ms"),
        "归档锁不得出现过期或窃取入口"
    );
    for name in [
        "fn stage_refuses_without_admission",
        "fn stage_writes_isolated_result_without_touching_live_specs",
        "fn stage_second_holder_gets_busy",
        "fn stage_refuses_overlay_onto_existing_baseline_path",
        "fn stage_merges_modified_requirement_onto_existing_spec",
        "fn stage_appends_added_requirement_onto_existing_spec",
        "fn stage_removes_requirement_from_existing_spec",
        "fn stage_refuses_modified_when_title_missing",
        "fn stage_refuses_added_when_title_already_exists",
        "fn stage_refuses_renamed_delta",
        "fn stage_materializes_new_capability_from_added_section",
    ] {
        assert!(STAGE.contains(name), "缺少暂存用例 {name}");
    }
    assert!(
        !XTASK_STAGE.contains("--passed") || XTASK_STAGE.contains("BOD_ARCHIVE_SELF_REPORTED"),
        "暂存 CLI 若提到 --passed 只能是拒绝分支"
    );
    for name in [
        "fn commit_writes_live_specs_and_is_idempotent",
        "fn commit_refuses_when_before_digest_stale",
        "fn second_change_restages_on_prior_result_then_commits",
        "fn recover_completes_swap_when_specs_missing",
        "fn recover_blocks_human_when_site_matches_neither",
        "fn recover_completes_move_when_specs_already_swapped",
        "fn commit_refuses_when_archive_target_exists",
        "fn commit_writes_merged_modified_requirement",
        "fn commit_second_process_busy_during_swap",
        "fn commit_second_process_injects_during_swap",
    ] {
        assert!(COMMIT.contains(name), "缺少提交用例 {name}");
    }
    assert!(
        !XTASK_COMMIT.contains("--passed") || XTASK_COMMIT.contains("BOD_ARCHIVE_SELF_REPORTED"),
        "提交 CLI 若提到 --passed 只能是拒绝分支"
    );
    assert!(
        !COMMIT.contains("openspec archive"),
        "不得调用 OpenSpec CLI"
    );
    let commit_tests_at = COMMIT.find("mod tests {").expect("commit tests");
    assert!(
        !COMMIT[..commit_tests_at].contains("Command::new"),
        "生产换名路径不得拉起进程"
    );
    assert!(
        !DELTA.contains("Command::new") && !DELTA.contains("openspec archive"),
        "需求块合并不得调用 OpenSpec CLI"
    );
    assert!(
        COORD.contains("pub const fn executed"),
        "executed 必须是类型上的恒假，不能做成可写字段"
    );
    assert!(
        TASKS.lines().any(|line| line.contains("- [x] 6.2 ")),
        "双进程换名中途注入已接通，应勾选 6.2"
    );
    assert!(
        !TASKS.lines().any(|line| line.contains("- [ ] 6.2 ")),
        "6.2 不得保持未勾"
    );
}
