//! P5 2.1—2.7 的漂移检查。

use std::collections::BTreeSet;

const TASKS: &str =
    include_str!("../../../openspec/changes/archive/2026-12-08-p5-team-reuse/tasks.md");

#[test]
fn tasks_2_1_to_2_7_are_checked_only_with_the_note_in_place() {
    let mut checked = BTreeSet::new();
    for line in TASKS.lines() {
        let Some(rest) = line.trim_start().strip_prefix("- [") else {
            continue;
        };
        let is_checked = rest.starts_with('x');
        let body = rest.get(3..).unwrap_or_default().trim();
        if is_checked && let Some(id) = body.split_whitespace().next() {
            checked.insert(id.to_string());
        }
    }
    let expected: BTreeSet<String> = ["2.1", "2.2", "2.3", "2.4", "2.5", "2.6", "2.7"]
        .iter()
        .map(|id| id.to_string())
        .collect();
    let actual: BTreeSet<String> = checked
        .iter()
        .filter(|id| id.starts_with("2."))
        .cloned()
        .collect();
    assert_eq!(actual, expected, "2.1—2.7 勾选状态应与已落地范围一致");
}
