//! P4 5.4 的漂移检查：出口报告、支持矩阵与任务勾选三处不能各说各话。

use std::collections::BTreeSet;

const TASKS: &str =
    include_str!("../../../openspec/changes/archive/2026-12-08-p4-runtime-delivery/tasks.md");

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

const FLOW: &str = include_str!("../../../verification/p4-real-flow.json");

#[test]
fn real_flow_status_and_tasks_are_in_sync() {
    let flow: serde_json::Value = serde_json::from_str(FLOW).expect("真实流程状态是 JSON");
    let complete = flow["complete"].as_bool() == Some(true);
    assert_eq!(
        task_state("5.2"),
        Some(complete),
        "5.2 与真实流程状态不一致"
    );
    assert_eq!(
        task_state("5.3"),
        Some(complete),
        "5.3 与真实流程状态不一致"
    );
    let baselines = flow["baselines"].as_array().cloned().unwrap_or_default();
    assert_eq!(baselines.len(), 3, "三类基线必须各有一条");
    assert_eq!(flow["tests_failed"], 0, "真实流程不得有测试失败");
    for id in ["5.1", "5.4"] {
        assert_eq!(task_state(id), Some(true), "任务 {id} 应已勾选");
    }
    for id in ["1.1", "1.6", "2.1", "2.6", "3.1", "3.6", "4.1", "4.6"] {
        assert_eq!(task_state(id), Some(true), "任务 {id} 应已勾选");
    }
}

#[test]
fn every_cited_target_exists_on_disk() {
    let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR"));
    for target in [
        "p4_verification",
        "p4_evidence",
        "p4_release",
        "p4_coverage",
        "p4_gates",
    ] {
        let path = root.join("tests").join(format!("{target}.rs"));
        assert!(path.is_file(), "报告引用的测试目标 {target} 不存在");
    }
    for module in [
        "runtime_verification",
        "stage_manifest",
        "release_governance",
        "maintenance",
        "coverage_receipt",
        "artifact_acceptance",
        "authorization",
        "coding_integration",
    ] {
        let path = root.join("src").join(format!("{module}.rs"));
        assert!(path.is_file(), "报告引用的模块 {module} 不存在");
    }
    // spec note 在 `docs/spec-notes/` 下，而 `docs/` 自 `988b1b0`
    // （chore: 文档与规格手册改为仅本地保留）起**不在仓库里**（`.gitignore:54`）。
    //
    // 所以这一段只能在「这台机器上有 docs 树」时检查。此前它是无条件断言，结果是
    // CI 的「全量测试」从 2026-11-21 起一直红——红的不是代码，是要求 CI 去验证一个
    // 它按定义拿不到的东西。**这跟「放宽门禁」是两件事**：被验的对象本身不在仓库内，
    // 仓库内守得住的只有上面两组（测试目标与模块），它们仍是硬断言。
    //
    // 反过来也不许静默通过：docs 缺席时打一行到 stderr，本机跑
    // `cargo test --test p4_exit -- --nocapture` 就能看见「这一半今天没验」。
    // 判据用 `docs` 目录本身而不是 `spec-notes`：docs 在、spec-notes 缺是本机真的
    // 坏了，那种情况必须红。
    let docs = root.join("..").join("..").join("docs");
    let notes = [
        "p4-verification",
        "p4-evidence",
        "p4-release",
        "p4-coverage",
    ];
    if docs.is_dir() {
        for note in notes {
            let path = docs.join("spec-notes").join(format!("{note}.md"));
            assert!(
                path.is_file(),
                "报告引用的 spec note {note} 不存在（{}）",
                path.display()
            );
        }
    } else {
        eprintln!(
            "skip: {} 不存在，spec note 的存在性本次未校验（docs/ 只在本机保留）",
            docs.display()
        );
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
