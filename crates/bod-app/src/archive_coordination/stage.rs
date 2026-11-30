//! Isolated staging of a complete archive candidate. Does not write `openspec/specs`.
//!
//! Same-path `spec.md` files are merged by requirement block (ADDED / MODIFIED /
//! REMOVED). A same-path file with no delta sections still refuses overlay.

use super::delta::{OverlayAction, overlay_spec_text};
use super::{
    AdmissionRecord, ArchiveError, admit, collect_files, live_digests, load_json, resolve_change,
    resolve_openspec, tree_digest, try_lock, write_new,
};
use serde::{Deserialize, Serialize};
use std::fs;
use std::path::{Component, Path};

pub(super) const STAGING_ROOT: &str = ".archive-staging";
pub(super) const RESULT_DIR: &str = "result";
pub(super) const STAGING_JSON: &str = "staging.json";

/// Isolated candidate tree. `executed` / `committed` are type-level false.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct StageRecord {
    pub change_id: String,
    pub spec_digest: String,
    pub baseline_digest: String,
    pub before_digest: String,
    pub staged_digest: String,
}

impl StageRecord {
    pub const fn executed(&self) -> bool {
        false
    }

    pub const fn committed(&self) -> bool {
        false
    }

    pub fn cli_json(&self) -> serde_json::Value {
        serde_json::json!({
            "change_id": self.change_id,
            "spec_digest": self.spec_digest,
            "baseline_digest": self.baseline_digest,
            "before_digest": self.before_digest,
            "staged_digest": self.staged_digest,
            "admitted": true,
            "executed": false,
            "committed": false,
        })
    }
}

/// Hold the archive lock, re-check admission, compute the candidate tree in isolation.
pub fn stage(root: &Path, name: &str) -> Result<StageRecord, ArchiveError> {
    let _lock = try_lock(root)?;
    stage_locked(root, name)
}

fn stage_locked(root: &Path, name: &str) -> Result<StageRecord, ArchiveError> {
    let admission = admit(root, name)?;
    let change = resolve_change(root, name)?;
    let (spec_digest, baseline_digest) = live_digests(root, &change, name)?;
    if spec_digest != admission.spec_digest || baseline_digest != admission.baseline_digest {
        return Err(ArchiveError::Stale {
            name: name.to_string(),
            field: "规格树",
        });
    }
    let openspec = resolve_openspec(root)?;
    let dest = openspec.join(STAGING_ROOT).join(name);
    if dest.exists() {
        match replay_or_conflict(&dest, name, &admission, &spec_digest, &baseline_digest)? {
            Some(record) => return Ok(record),
            None => {
                fs::remove_dir_all(&dest).map_err(|err| ArchiveError::Io(err.to_string()))?;
            }
        }
    }
    let work = openspec.join(STAGING_ROOT).join(format!("{name}.part"));
    if work.exists() {
        fs::remove_dir_all(&work).map_err(|err| ArchiveError::Io(err.to_string()))?;
    }
    let result = work.join(RESULT_DIR);
    fs::create_dir_all(&result).map_err(|err| ArchiveError::Io(err.to_string()))?;
    copy_tree(&openspec.join("specs"), &result)?;
    overlay_change_specs(&change.join("specs"), &result, name)?;
    let after_baseline = tree_digest(&openspec.join("specs"))?;
    if after_baseline != baseline_digest {
        let _ = fs::remove_dir_all(&work);
        return Err(ArchiveError::Stale {
            name: name.to_string(),
            field: "现行规格基线",
        });
    }
    let staged_digest = tree_digest(&result)?;
    let record = StageRecord {
        change_id: admission.change_id,
        spec_digest,
        baseline_digest: baseline_digest.clone(),
        before_digest: baseline_digest,
        staged_digest,
    };
    write_new(
        &work.join(STAGING_JSON),
        &serde_json::to_vec_pretty(&record).map_err(|err| ArchiveError::Io(err.to_string()))?,
        name,
        STAGING_JSON,
    )?;
    fs::create_dir_all(openspec.join(STAGING_ROOT))
        .map_err(|err| ArchiveError::Io(err.to_string()))?;
    fs::rename(&work, &dest).map_err(|err| ArchiveError::Io(err.to_string()))?;
    Ok(record)
}

/// `Some` 为同摘要重放；`None` 为基线已前进，调用方丢弃后重算。
fn replay_or_conflict(
    dest: &Path,
    name: &str,
    admission: &AdmissionRecord,
    spec_digest: &str,
    baseline_digest: &str,
) -> Result<Option<StageRecord>, ArchiveError> {
    let json_path = dest.join(STAGING_JSON);
    let result = dest.join(RESULT_DIR);
    if !json_path.exists() || !result.is_dir() {
        return Err(ArchiveError::IncompleteFacts {
            name: name.to_string(),
            file: STAGING_JSON,
        });
    }
    let existing: StageRecord = load_json(&json_path, name)?;
    let live_staged = tree_digest(&result)?;
    if existing.change_id == name
        && existing.spec_digest == spec_digest
        && existing.baseline_digest == baseline_digest
        && existing.before_digest == admission.baseline_digest
        && existing.staged_digest == live_staged
    {
        return Ok(Some(existing));
    }
    if existing.change_id == name && existing.before_digest != *baseline_digest {
        return Ok(None);
    }
    Err(ArchiveError::Conflict {
        name: name.to_string(),
        file: STAGING_JSON,
    })
}

pub(super) fn copy_tree(from: &Path, to: &Path) -> Result<(), ArchiveError> {
    let mut files = Vec::new();
    collect_files(from, from, &mut files)?;
    for (rel, bytes) in files {
        write_rel(to, &rel, &bytes)?;
    }
    Ok(())
}

fn overlay_change_specs(from: &Path, to: &Path, name: &str) -> Result<(), ArchiveError> {
    let mut files = Vec::new();
    collect_files(from, from, &mut files)?;
    for (rel, bytes) in files {
        let dest = to.join(&rel);
        let dest_exists = dest.exists();
        if is_spec_md(&rel) {
            let text =
                std::str::from_utf8(&bytes).map_err(|err| ArchiveError::Io(err.to_string()))?;
            let baseline = if dest_exists {
                Some(fs::read_to_string(&dest).map_err(|err| ArchiveError::Io(err.to_string()))?)
            } else {
                None
            };
            match overlay_spec_text(name, &rel, baseline.as_deref(), text)? {
                OverlayAction::CopyBytes => write_rel(to, &rel, &bytes)?,
                OverlayAction::RefuseTargetExists => {
                    return Err(ArchiveError::TargetExists {
                        name: name.to_string(),
                        path: rel,
                    });
                }
                OverlayAction::Write(merged) => write_rel(to, &rel, merged.as_bytes())?,
            }
        } else if dest_exists {
            return Err(ArchiveError::TargetExists {
                name: name.to_string(),
                path: rel,
            });
        } else {
            write_rel(to, &rel, &bytes)?;
        }
    }
    Ok(())
}

fn is_spec_md(rel: &str) -> bool {
    rel.rsplit('/').next() == Some("spec.md")
}

fn write_rel(root: &Path, rel: &str, bytes: &[u8]) -> Result<(), ArchiveError> {
    if rel.is_empty()
        || Path::new(rel)
            .components()
            .any(|component| matches!(component, Component::ParentDir | Component::Prefix(_)))
    {
        return Err(ArchiveError::PathEscape {
            name: rel.to_string(),
        });
    }
    let dest = root.join(rel);
    if let Some(parent) = dest.parent() {
        fs::create_dir_all(parent).map_err(|err| ArchiveError::Io(err.to_string()))?;
    }
    fs::write(&dest, bytes).map_err(|err| ArchiveError::Io(err.to_string()))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::archive_coordination::{
        TestWorkspace, record_consistency, record_integration, try_lock,
    };

    const LIVING: &str = "# existing Specification\n\n## Purpose\n保留。\n\n## Requirements\n\n### Requirement: 已归档\n\n旧正文。\n\n#### Scenario: 旧场景\n- **WHEN** 输入\n- **THEN** 旧输出\n\n### Requirement: 保持不动\n\n旁路。\n";

    fn admit_added(root: &Path) {
        record_integration(root, "demo", b"integration-ok").unwrap();
        record_consistency(root, "demo", b"consistency-ok").unwrap();
        admit(root, "demo").unwrap();
    }

    fn admit_change_spec(root: &Path, cap: &str, delta: &str) {
        fs::create_dir_all(root.join(format!("openspec/changes/demo/specs/{cap}"))).unwrap();
        fs::write(
            root.join(format!("openspec/changes/demo/specs/{cap}/spec.md")),
            delta,
        )
        .unwrap();
        fs::write(
            root.join("openspec/changes/demo/tasks.md"),
            "- [ ] 1.1 未完成\n",
        )
        .unwrap();
        record_integration(root, "demo", b"integration-ok").unwrap();
        record_consistency(root, "demo", b"consistency-ok").unwrap();
        admit(root, "demo").unwrap();
    }

    fn staged_spec(root: &Path, cap: &str) -> String {
        fs::read_to_string(root.join(format!(
            "openspec/.archive-staging/demo/result/{cap}/spec.md"
        )))
        .unwrap()
    }

    #[test]
    fn stage_refuses_without_admission() {
        let root = TestWorkspace::added_capability();
        let err = stage(root.path(), "demo").unwrap_err();
        assert_eq!(err.as_code(), "BOD_ARCHIVE_MISSING_FACTS");
        assert!(!root.path().join("openspec/.archive-staging/demo").exists());
        let live = fs::read_to_string(root.path().join("openspec/specs/existing/spec.md")).unwrap();
        assert!(live.contains("已归档"));
    }

    #[test]
    fn stage_refuses_when_admission_stale() {
        let root = TestWorkspace::added_capability();
        admit_added(root.path());
        fs::write(
            root.path()
                .join("openspec/changes/demo/specs/added/spec.md"),
            "# Spec\n\n### Requirement: 已改写\n",
        )
        .unwrap();
        assert_eq!(
            stage(root.path(), "demo").unwrap_err().as_code(),
            "BOD_ARCHIVE_STALE"
        );
        assert!(!root.path().join("openspec/.archive-staging/demo").exists());
    }

    #[test]
    fn stage_writes_isolated_result_without_touching_live_specs() {
        let root = TestWorkspace::added_capability();
        admit_added(root.path());
        let before = fs::read(root.path().join("openspec/specs/existing/spec.md")).unwrap();
        let record = stage(root.path(), "demo").unwrap();
        assert!(!record.executed());
        assert!(!record.committed());
        assert_eq!(record.before_digest, record.baseline_digest);
        assert_ne!(record.staged_digest, record.before_digest);
        assert_eq!(
            fs::read(root.path().join("openspec/specs/existing/spec.md")).unwrap(),
            before
        );
        assert!(!root.path().join("openspec/specs/added/spec.md").exists());
        let staged = fs::read_to_string(
            root.path()
                .join("openspec/.archive-staging/demo/result/added/spec.md"),
        )
        .unwrap();
        assert!(staged.contains("新增能力"));
        let json = fs::read_to_string(
            root.path()
                .join("openspec/.archive-staging/demo/staging.json"),
        )
        .unwrap();
        assert!(!json.contains("passed"));
        assert!(!json.contains("executed"));
        assert!(!json.contains("committed"));
        let again = stage(root.path(), "demo").unwrap();
        assert_eq!(record, again);
    }

    #[test]
    fn stage_refuses_overlay_onto_existing_baseline_path() {
        let root = TestWorkspace::openspec_only();
        admit_change_spec(
            root.path(),
            "existing",
            "# Delta\n\n### Requirement: 覆盖\n",
        );
        let err = stage(root.path(), "demo").unwrap_err();
        assert_eq!(err.as_code(), "BOD_ARCHIVE_TARGET_EXISTS");
        assert!(
            !root
                .path()
                .join("openspec/specs/existing/spec.md.bak")
                .exists()
        );
        let live = fs::read_to_string(root.path().join("openspec/specs/existing/spec.md")).unwrap();
        assert!(live.contains("已归档"));
    }

    #[test]
    fn stage_merges_modified_requirement_onto_existing_spec() {
        let root = TestWorkspace::openspec_only();
        fs::write(root.path().join("openspec/specs/existing/spec.md"), LIVING).unwrap();
        admit_change_spec(
            root.path(),
            "existing",
            "## MODIFIED Requirements\n\n### Requirement:  已归档\n\n新正文。\n\n#### Scenario: 新场景\n- **WHEN** 输入\n- **THEN** 新输出\n",
        );
        let before = fs::read(root.path().join("openspec/specs/existing/spec.md")).unwrap();
        let record = stage(root.path(), "demo").unwrap();
        assert!(!record.executed());
        assert!(!record.committed());
        assert_ne!(record.staged_digest, record.before_digest);
        assert_eq!(
            fs::read(root.path().join("openspec/specs/existing/spec.md")).unwrap(),
            before
        );
        let staged = staged_spec(root.path(), "existing");
        assert!(staged.contains("新正文"));
        assert!(staged.contains("保持不动"));
        assert!(staged.contains("保留。"));
        assert!(!staged.contains("旧正文"));
        assert!(!staged.contains("## MODIFIED Requirements"));
    }

    #[test]
    fn stage_appends_added_requirement_onto_existing_spec() {
        let root = TestWorkspace::openspec_only();
        fs::write(root.path().join("openspec/specs/existing/spec.md"), LIVING).unwrap();
        admit_change_spec(
            root.path(),
            "existing",
            "## ADDED Requirements\n\n### Requirement: 追加\n\n新能力。\n",
        );
        let before = fs::read(root.path().join("openspec/specs/existing/spec.md")).unwrap();
        stage(root.path(), "demo").unwrap();
        assert_eq!(
            fs::read(root.path().join("openspec/specs/existing/spec.md")).unwrap(),
            before
        );
        let staged = staged_spec(root.path(), "existing");
        assert!(staged.contains("已归档"));
        assert!(staged.contains("### Requirement: 追加"));
        assert!(staged.contains("新能力。"));
        assert!(!staged.contains("## ADDED Requirements"));
    }

    #[test]
    fn stage_removes_requirement_from_existing_spec() {
        let root = TestWorkspace::openspec_only();
        fs::write(root.path().join("openspec/specs/existing/spec.md"), LIVING).unwrap();
        admit_change_spec(
            root.path(),
            "existing",
            "## REMOVED Requirements\n\n### Requirement: 已归档\n",
        );
        let before = fs::read(root.path().join("openspec/specs/existing/spec.md")).unwrap();
        stage(root.path(), "demo").unwrap();
        assert_eq!(
            fs::read(root.path().join("openspec/specs/existing/spec.md")).unwrap(),
            before
        );
        let staged = staged_spec(root.path(), "existing");
        assert!(!staged.contains("已归档"));
        assert!(staged.contains("保持不动"));
    }

    #[test]
    fn stage_refuses_modified_when_title_missing() {
        let root = TestWorkspace::openspec_only();
        admit_change_spec(
            root.path(),
            "existing",
            "## MODIFIED Requirements\n\n### Requirement: 不存在\n\n正文。\n",
        );
        assert_eq!(
            stage(root.path(), "demo").unwrap_err().as_code(),
            "BOD_ARCHIVE_REQUIREMENT_MISSING"
        );
        let live = fs::read_to_string(root.path().join("openspec/specs/existing/spec.md")).unwrap();
        assert!(live.contains("已归档"));
        assert!(!live.contains("不存在"));
    }

    #[test]
    fn stage_refuses_added_when_title_already_exists() {
        let root = TestWorkspace::openspec_only();
        fs::write(root.path().join("openspec/specs/existing/spec.md"), LIVING).unwrap();
        admit_change_spec(
            root.path(),
            "existing",
            "## ADDED Requirements\n\n### Requirement: 已归档\n\n重复。\n",
        );
        assert_eq!(
            stage(root.path(), "demo").unwrap_err().as_code(),
            "BOD_ARCHIVE_REQUIREMENT_EXISTS"
        );
        let live = fs::read_to_string(root.path().join("openspec/specs/existing/spec.md")).unwrap();
        assert!(live.contains("旧正文"));
        assert!(!live.contains("重复。"));
    }

    #[test]
    fn stage_refuses_renamed_delta() {
        let root = TestWorkspace::openspec_only();
        admit_change_spec(
            root.path(),
            "existing",
            "## RENAMED Requirements\n\n- FROM: `已归档`\n- TO: `新名`\n",
        );
        assert_eq!(
            stage(root.path(), "demo").unwrap_err().as_code(),
            "BOD_ARCHIVE_UNSUPPORTED_DELTA"
        );
        let live = fs::read_to_string(root.path().join("openspec/specs/existing/spec.md")).unwrap();
        assert!(live.contains("已归档"));
        assert!(!live.contains("新名"));
    }

    #[test]
    fn stage_materializes_new_capability_from_added_section() {
        let root = TestWorkspace::openspec_only();
        admit_change_spec(
            root.path(),
            "added",
            "# Spec Delta: added\n\n## Purpose\n说明。\n\n## ADDED Requirements\n\n### Requirement: 新增\n\n系统 SHALL 保留事实。\n",
        );
        let before = fs::read(root.path().join("openspec/specs/existing/spec.md")).unwrap();
        stage(root.path(), "demo").unwrap();
        assert_eq!(
            fs::read(root.path().join("openspec/specs/existing/spec.md")).unwrap(),
            before
        );
        assert!(!root.path().join("openspec/specs/added/spec.md").exists());
        let staged = staged_spec(root.path(), "added");
        assert!(staged.starts_with("# added Specification\n"));
        assert!(staged.contains("## Purpose\n\n说明。\n"));
        assert!(staged.contains("## Requirements\n"));
        assert!(staged.contains("### Requirement: 新增"));
        assert!(!staged.contains("## ADDED Requirements"));
        assert!(!staged.contains("Spec Delta"));
    }

    #[test]
    fn stage_second_holder_gets_busy() {
        let root = TestWorkspace::added_capability();
        admit_added(root.path());
        let _held = try_lock(root.path()).unwrap();
        assert_eq!(
            stage(root.path(), "demo").unwrap_err().as_code(),
            "BOD_ARCHIVE_BUSY"
        );
        assert!(!root.path().join("openspec/.archive-staging/demo").exists());
    }

    #[test]
    fn recorded_staging_json_rejects_passed_field() {
        let root = TestWorkspace::added_capability();
        admit_added(root.path());
        stage(root.path(), "demo").unwrap();
        let path = root
            .path()
            .join("openspec/.archive-staging/demo/staging.json");
        let mut value: serde_json::Value =
            serde_json::from_str(&fs::read_to_string(&path).unwrap()).unwrap();
        value
            .as_object_mut()
            .unwrap()
            .insert("passed".into(), serde_json::json!(true));
        fs::write(&path, serde_json::to_vec_pretty(&value).unwrap()).unwrap();
        assert_eq!(
            stage(root.path(), "demo").unwrap_err().as_code(),
            "BOD_ARCHIVE_UNKNOWN_FIELD"
        );
    }
}
