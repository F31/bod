//! Read-only preview of shared OpenSpec requirements. This is not an archive gate.

use bod_app::openspec_integration::{
    ArchivePlan, ArchiveRequest, ChangeDocument, ConsistencyCheck, plan_archive_dependencies,
};
use std::collections::HashSet;
use std::fs;
use std::path::Path;

pub fn inspect(root: &Path, names: &[String]) -> Result<ArchivePlan, String> {
    if names.is_empty() {
        return Err("至少指定一个 Change".into());
    }
    let changes_root = root
        .join("openspec/changes")
        .canonicalize()
        .map_err(|e| e.to_string())?;
    let mut seen = HashSet::new();
    let mut requests = Vec::new();
    for name in names {
        if name.is_empty()
            || !name
                .bytes()
                .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == b'-')
            || !seen.insert(name)
        {
            return Err(format!("Change 名称无效或重复：{name}"));
        }
        let path = changes_root
            .join(name)
            .canonicalize()
            .map_err(|e| format!("{name}: {e}"))?;
        if path.parent() != Some(changes_root.as_path()) || !path.is_dir() {
            return Err(format!("Change 不在活动目录中：{name}"));
        }
        let document = ChangeDocument::load("workspace", &path, "unverified-working-tree", 0)
            .map_err(|e| e.to_string())?;
        if document.specs.is_empty()
            || document
                .specs
                .iter()
                .any(|spec| spec.requirements.is_empty())
        {
            return Err(format!("{name} 缺少可解析的规格需求"));
        }
        for spec in &document.specs {
            let text = fs::read_to_string(path.join(&spec.revision.spec_path))
                .map_err(|e| e.to_string())?;
            for line in text.lines().map(str::trim) {
                if line.starts_with("## ")
                    && line.ends_with(" Requirements")
                    && !matches!(line, "## ADDED Requirements" | "## MODIFIED Requirements")
                {
                    return Err(format!("{name} 含不支持预览的增量操作：{line}"));
                }
            }
        }
        let requirements = document
            .all_requirements()
            .into_iter()
            .map(|(path, id)| format!("{}/{}", path.replace('\\', "/"), id))
            .collect();
        requests.push(ArchiveRequest {
            change_id: name.clone(),
            requirements,
            integration_accepted: false,
            consistency: ConsistencyCheck::NotRun,
        });
    }
    Ok(plan_archive_dependencies(&requests))
}

pub fn run(root: &Path, names: &[String]) -> bool {
    match inspect(root, names) {
        Ok(plan) => {
            println!("[archive-plan] 只读预览；未检查集成验收和规格一致性，不执行归档");
            for step in &plan.steps {
                println!(
                    "[archive-plan] {}: {} 等待 {:?}",
                    step.position + 1,
                    step.change_id,
                    step.waits_for
                );
            }
            println!("[archive-plan] 共享需求: {:?}", plan.shared_requirements);
            true
        }
        Err(error) => {
            eprintln!("[archive-plan] FAIL {error}");
            false
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicU64, Ordering};
    static NEXT: AtomicU64 = AtomicU64::new(0);

    #[test]
    fn shared_requirement_is_serial_and_preview_changes_no_files() {
        let root = std::env::temp_dir().join(format!(
            "bod-archive-preview-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        let changes = root.join("openspec/changes");
        for name in ["first", "second"] {
            let path = changes.join(name);
            fs::create_dir_all(path.join("specs/capability")).unwrap();
            fs::write(path.join("tasks.md"), "- [ ] 1.1 未完成\n").unwrap();
            fs::write(path.join("specs/capability/spec.md"), "# Spec\n\n## ADDED Requirements\n\n### Requirement: 同一需求\n\n系统 SHALL 保留事实。\n\n#### Scenario: 样本\n- **WHEN** 输入\n- **THEN** 输出\n").unwrap();
        }
        let before = fs::read(changes.join("first/tasks.md")).unwrap();
        let plan = inspect(&root, &["first".into(), "second".into()]).unwrap();
        assert!(!plan.parallel_safe);
        assert_eq!(plan.steps[1].waits_for, vec!["first"]);
        assert_eq!(fs::read(changes.join("first/tasks.md")).unwrap(), before);
        assert!(!changes.join("archive").exists());
        assert!(inspect(&root, &["../first".into()]).is_err());
        fs::write(
            changes.join("second/specs/capability/spec.md"),
            "## REMOVED Requirements\n\n### Requirement: 同一需求\n",
        )
        .unwrap();
        assert!(inspect(&root, &["first".into(), "second".into()]).is_err());
        fs::remove_dir_all(&root).unwrap();
    }
}
