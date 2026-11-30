//! Recoverable commit of a staged archive candidate into live `openspec/specs`,
//! then a rename of the Change directory into `openspec/changes/archive/<name>/`.
//!
//! This module does not invoke the OpenSpec CLI. Requirement-block merge of
//! ADDED/MODIFIED/REMOVED happens at stage time; this module swaps the staged tree.

use super::stage::{RESULT_DIR, STAGING_JSON, STAGING_ROOT, copy_tree};
use super::{
    ArchiveError, StageRecord, admit, load_json, replace_file, resolve_openspec, tree_digest,
    try_lock,
};
use serde::{Deserialize, Serialize};
use std::fs;
use std::path::Path;

const LOG_NAME: &str = ".archive-commit.json";
const SPECS: &str = "specs";
const SPECS_NEXT: &str = "specs.next";
const SPECS_PREV: &str = "specs.prev";
const SPECS_NEXT_PART: &str = "specs.next.part";
const CHANGES: &str = "changes";
const ARCHIVE_DIR: &str = "archive";

/// Successfully swapped live specs. `executed` / `committed` are type-level true.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CommitRecord {
    pub change_id: String,
    pub spec_digest: String,
    pub before_digest: String,
    pub after_digest: String,
    pub staged_digest: String,
    pub archived_as: String,
}

impl CommitRecord {
    pub const fn executed(&self) -> bool {
        true
    }

    pub const fn committed(&self) -> bool {
        true
    }

    pub fn cli_json(&self) -> serde_json::Value {
        serde_json::json!({
            "change_id": self.change_id,
            "spec_digest": self.spec_digest,
            "before_digest": self.before_digest,
            "after_digest": self.after_digest,
            "staged_digest": self.staged_digest,
            "archived_as": self.archived_as,
            "admitted": true,
            "executed": true,
            "committed": true,
        })
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct CommitLog {
    change_id: String,
    spec_digest: String,
    before_digest: String,
    after_digest: String,
    staged_digest: String,
    #[serde(default)]
    archived_as: String,
    phase: CommitPhase,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
enum CommitPhase {
    Prepared,
    Swapping,
    Moving,
    Committed,
}

impl From<CommitLog> for CommitRecord {
    fn from(log: CommitLog) -> Self {
        Self {
            change_id: log.change_id,
            spec_digest: log.spec_digest,
            before_digest: log.before_digest,
            after_digest: log.after_digest,
            staged_digest: log.staged_digest,
            archived_as: log.archived_as,
        }
    }
}

/// Hold the archive lock, recover any in-flight log, then swap live specs.
pub fn commit(root: &Path, name: &str) -> Result<CommitRecord, ArchiveError> {
    let _lock = try_lock(root)?;
    recover_locked(root)?;
    commit_locked(root, name)
}

fn recover_locked(root: &Path) -> Result<(), ArchiveError> {
    let openspec = resolve_openspec(root)?;
    let log_path = openspec.join(LOG_NAME);
    if !log_path.exists() {
        return recover_stray(&openspec);
    }
    let log: CommitLog = load_json(&log_path, "archive-commit")?;
    match log.phase {
        CommitPhase::Committed => recover_committed(root, &openspec, &log),
        CommitPhase::Prepared => recover_prepared(root, &openspec, &log),
        CommitPhase::Swapping => recover_swapping(root, &openspec, &log),
        CommitPhase::Moving => recover_moving(root, &openspec, &log),
    }
}

fn recover_stray(openspec: &Path) -> Result<(), ArchiveError> {
    let specs = openspec.join(SPECS);
    let next = openspec.join(SPECS_NEXT);
    let prev = openspec.join(SPECS_PREV);
    if !specs.exists() {
        if prev.is_dir() && !next.exists() {
            fs::rename(&prev, &specs).map_err(|err| ArchiveError::Io(err.to_string()))?;
            return Ok(());
        }
        return Err(ArchiveError::SiteMismatch {
            name: "archive-commit".into(),
        });
    }
    if next.exists() {
        return Err(ArchiveError::SiteMismatch {
            name: "archive-commit".into(),
        });
    }
    if prev.exists() {
        fs::remove_dir_all(&prev).map_err(|err| ArchiveError::Io(err.to_string()))?;
    }
    let _ = fs::remove_dir_all(openspec.join(SPECS_NEXT_PART));
    Ok(())
}

fn recover_committed(root: &Path, openspec: &Path, log: &CommitLog) -> Result<(), ArchiveError> {
    let live = digest_if_dir(&openspec.join(SPECS))?;
    match live.as_deref() {
        Some(digest) if digest == log.after_digest => {
            ensure_archived(openspec, log)?;
            cleanup_side_trees(openspec)
        }
        Some(_) => Err(ArchiveError::SiteMismatch {
            name: log.change_id.clone(),
        }),
        None => recover_missing_specs(root, openspec, log, true),
    }
}

fn recover_prepared(root: &Path, openspec: &Path, log: &CommitLog) -> Result<(), ArchiveError> {
    let live = digest_if_dir(&openspec.join(SPECS))?;
    match live.as_deref() {
        Some(digest) if digest == log.after_digest => complete_after_specs(openspec, log),
        Some(digest) if digest == log.before_digest => finish_from_staging(root, openspec, log),
        Some(_) => Err(ArchiveError::SiteMismatch {
            name: log.change_id.clone(),
        }),
        None => recover_missing_specs(root, openspec, log, false),
    }
}

fn recover_swapping(root: &Path, openspec: &Path, log: &CommitLog) -> Result<(), ArchiveError> {
    let live = digest_if_dir(&openspec.join(SPECS))?;
    match live.as_deref() {
        Some(digest) if digest == log.after_digest => complete_after_specs(openspec, log),
        Some(digest) if digest == log.before_digest => finish_from_staging(root, openspec, log),
        Some(_) => Err(ArchiveError::SiteMismatch {
            name: log.change_id.clone(),
        }),
        None => recover_missing_specs(root, openspec, log, false),
    }
}

fn recover_moving(root: &Path, openspec: &Path, log: &CommitLog) -> Result<(), ArchiveError> {
    let live = digest_if_dir(&openspec.join(SPECS))?;
    match live.as_deref() {
        Some(digest) if digest == log.after_digest => complete_after_specs(openspec, log),
        Some(_) => Err(ArchiveError::SiteMismatch {
            name: log.change_id.clone(),
        }),
        None => recover_missing_specs(root, openspec, log, false),
    }
}

fn recover_missing_specs(
    root: &Path,
    openspec: &Path,
    log: &CommitLog,
    committed: bool,
) -> Result<(), ArchiveError> {
    let prev = digest_if_dir(&openspec.join(SPECS_PREV))?;
    let next = digest_if_dir(&openspec.join(SPECS_NEXT))?;
    match (prev.as_deref(), next.as_deref()) {
        (Some(prev_digest), Some(next_digest))
            if prev_digest == log.before_digest && next_digest == log.after_digest =>
        {
            fs::rename(openspec.join(SPECS_NEXT), openspec.join(SPECS))
                .map_err(|err| ArchiveError::Io(err.to_string()))?;
            complete_after_specs(openspec, log)
        }
        (Some(prev_digest), None) if prev_digest == log.before_digest && !committed => {
            fs::rename(openspec.join(SPECS_PREV), openspec.join(SPECS))
                .map_err(|err| ArchiveError::Io(err.to_string()))?;
            finish_from_staging(root, openspec, log)
        }
        (Some(prev_digest), None) if prev_digest == log.before_digest && committed => {
            fs::rename(openspec.join(SPECS_PREV), openspec.join(SPECS))
                .map_err(|err| ArchiveError::Io(err.to_string()))?;
            Err(ArchiveError::SiteMismatch {
                name: log.change_id.clone(),
            })
        }
        _ => Err(ArchiveError::SiteMismatch {
            name: log.change_id.clone(),
        }),
    }
}

fn finish_from_staging(root: &Path, openspec: &Path, log: &CommitLog) -> Result<(), ArchiveError> {
    let staging = load_staging(root, &log.change_id)?;
    if staging.spec_digest != log.spec_digest
        || staging.before_digest != log.before_digest
        || staging.staged_digest != log.after_digest
    {
        return Err(ArchiveError::SiteMismatch {
            name: log.change_id.clone(),
        });
    }
    apply_swap(openspec, root, log, &staging)?;
    Ok(())
}

fn commit_locked(root: &Path, name: &str) -> Result<CommitRecord, ArchiveError> {
    let openspec = resolve_openspec(root)?;
    if let Some(record) = replay_committed(&openspec, name)? {
        return Ok(record);
    }
    let _admission = admit(root, name)?;
    let staging = load_staging(root, name)?;
    let live = tree_digest(&openspec.join(SPECS))?;
    if live != staging.before_digest {
        return Err(ArchiveError::Stale {
            name: name.to_string(),
            field: "现行规格基线",
        });
    }
    let dest = archive_dest(&openspec, name);
    if dest.exists() {
        return Err(ArchiveError::TargetExists {
            name: name.to_string(),
            path: format!("{CHANGES}/{ARCHIVE_DIR}/{name}"),
        });
    }
    let log = CommitLog {
        change_id: staging.change_id.clone(),
        spec_digest: staging.spec_digest.clone(),
        before_digest: staging.before_digest.clone(),
        after_digest: staging.staged_digest.clone(),
        staged_digest: staging.staged_digest.clone(),
        archived_as: staging.change_id.clone(),
        phase: CommitPhase::Prepared,
    };
    apply_swap(&openspec, root, &log, &staging)?;
    Ok(log.into())
}

fn replay_committed(openspec: &Path, name: &str) -> Result<Option<CommitRecord>, ArchiveError> {
    let log_path = openspec.join(LOG_NAME);
    if !log_path.exists() {
        return Ok(None);
    }
    let log: CommitLog = load_json(&log_path, "archive-commit")?;
    if log.phase != CommitPhase::Committed || log.change_id != name {
        return Ok(None);
    }
    let live = tree_digest(&openspec.join(SPECS))?;
    if live != log.after_digest {
        return Err(ArchiveError::SiteMismatch {
            name: name.to_string(),
        });
    }
    if !archive_dest(openspec, &archived_name(&log)).is_dir() {
        return Err(ArchiveError::SiteMismatch {
            name: name.to_string(),
        });
    }
    Ok(Some(log.into()))
}

fn apply_swap(
    openspec: &Path,
    root: &Path,
    log: &CommitLog,
    staging: &StageRecord,
) -> Result<(), ArchiveError> {
    let staged_result = resolve_openspec(root)?
        .join(STAGING_ROOT)
        .join(&staging.change_id)
        .join(RESULT_DIR);
    materialize_next(openspec, &staged_result, &log.after_digest)?;
    write_log(openspec, log, CommitPhase::Prepared)?;
    write_log(openspec, log, CommitPhase::Swapping)?;
    let specs = openspec.join(SPECS);
    let prev = openspec.join(SPECS_PREV);
    let next = openspec.join(SPECS_NEXT);
    if prev.exists() {
        fs::remove_dir_all(&prev).map_err(|err| ArchiveError::Io(err.to_string()))?;
    }
    fs::rename(&specs, &prev).map_err(|err| ArchiveError::Io(err.to_string()))?;
    #[cfg(test)]
    pause_after_specs_renamed();
    if specs.exists() {
        return Err(ArchiveError::SiteMismatch {
            name: log.change_id.clone(),
        });
    }
    match fs::rename(&next, &specs) {
        Ok(()) => {}
        Err(err) => {
            if specs.exists() {
                return Err(ArchiveError::SiteMismatch {
                    name: log.change_id.clone(),
                });
            }
            return Err(ArchiveError::Io(err.to_string()));
        }
    }
    let live = tree_digest(&specs)?;
    if live != log.after_digest {
        return Err(ArchiveError::SiteMismatch {
            name: log.change_id.clone(),
        });
    }
    complete_after_specs(openspec, log)
}

fn complete_after_specs(openspec: &Path, log: &CommitLog) -> Result<(), ArchiveError> {
    write_log(openspec, log, CommitPhase::Moving)?;
    ensure_archived(openspec, log)?;
    write_log(openspec, log, CommitPhase::Committed)?;
    cleanup_side_trees(openspec)
}

fn ensure_archived(openspec: &Path, log: &CommitLog) -> Result<(), ArchiveError> {
    let name = &log.change_id;
    let archived_as = archived_name(log);
    let source = change_source(openspec, name);
    let dest = archive_dest(openspec, &archived_as);
    refuse_symlink(&source)?;
    refuse_symlink(&dest)?;
    refuse_symlink(dest.parent().unwrap_or(openspec))?;
    match (source.is_dir(), dest.is_dir()) {
        (false, true) => Ok(()),
        (true, false) => {
            fs::create_dir_all(dest.parent().unwrap_or(openspec))
                .map_err(|err| ArchiveError::Io(err.to_string()))?;
            fs::rename(&source, &dest).map_err(|err| ArchiveError::Io(err.to_string()))
        }
        (true, true) | (false, false) => Err(ArchiveError::SiteMismatch { name: name.clone() }),
    }
}

fn archived_name(log: &CommitLog) -> String {
    if log.archived_as.is_empty() {
        log.change_id.clone()
    } else {
        log.archived_as.clone()
    }
}

fn change_source(openspec: &Path, name: &str) -> std::path::PathBuf {
    openspec.join(CHANGES).join(name)
}

fn archive_dest(openspec: &Path, name: &str) -> std::path::PathBuf {
    openspec.join(CHANGES).join(ARCHIVE_DIR).join(name)
}

fn refuse_symlink(path: &Path) -> Result<(), ArchiveError> {
    if path
        .symlink_metadata()
        .map(|meta| meta.file_type().is_symlink())
        .unwrap_or(false)
    {
        return Err(ArchiveError::PathEscape {
            name: path.display().to_string(),
        });
    }
    Ok(())
}

fn materialize_next(
    openspec: &Path,
    staged_result: &Path,
    expected: &str,
) -> Result<(), ArchiveError> {
    let part = openspec.join(SPECS_NEXT_PART);
    let next = openspec.join(SPECS_NEXT);
    if part.exists() {
        fs::remove_dir_all(&part).map_err(|err| ArchiveError::Io(err.to_string()))?;
    }
    fs::create_dir_all(&part).map_err(|err| ArchiveError::Io(err.to_string()))?;
    copy_tree(staged_result, &part)?;
    let actual = tree_digest(&part)?;
    if actual != expected {
        let _ = fs::remove_dir_all(&part);
        return Err(ArchiveError::Stale {
            name: "specs.next".into(),
            field: "暂存结果",
        });
    }
    if next.exists() {
        fs::remove_dir_all(&next).map_err(|err| ArchiveError::Io(err.to_string()))?;
    }
    fs::rename(&part, &next).map_err(|err| ArchiveError::Io(err.to_string()))
}

fn load_staging(root: &Path, name: &str) -> Result<StageRecord, ArchiveError> {
    let dest = resolve_openspec(root)?.join(STAGING_ROOT).join(name);
    let json_path = dest.join(STAGING_JSON);
    let result = dest.join(RESULT_DIR);
    if !json_path.exists() || !result.is_dir() {
        return Err(ArchiveError::MissingStaging {
            name: name.to_string(),
        });
    }
    let record: StageRecord = load_json(&json_path, name)?;
    let live_staged = tree_digest(&result)?;
    if record.change_id != name || record.staged_digest != live_staged {
        return Err(ArchiveError::Stale {
            name: name.to_string(),
            field: "暂存结果",
        });
    }
    Ok(record)
}

fn write_log(openspec: &Path, log: &CommitLog, phase: CommitPhase) -> Result<(), ArchiveError> {
    let written = CommitLog {
        phase,
        change_id: log.change_id.clone(),
        spec_digest: log.spec_digest.clone(),
        before_digest: log.before_digest.clone(),
        after_digest: log.after_digest.clone(),
        staged_digest: log.staged_digest.clone(),
        archived_as: archived_name(log),
    };
    replace_file(
        &openspec.join(LOG_NAME),
        &serde_json::to_vec_pretty(&written).map_err(|err| ArchiveError::Io(err.to_string()))?,
    )
}

fn cleanup_side_trees(openspec: &Path) -> Result<(), ArchiveError> {
    for name in [SPECS_PREV, SPECS_NEXT, SPECS_NEXT_PART] {
        let path = openspec.join(name);
        if path.exists() {
            fs::remove_dir_all(&path).map_err(|err| ArchiveError::Io(err.to_string()))?;
        }
    }
    Ok(())
}

fn digest_if_dir(path: &Path) -> Result<Option<String>, ArchiveError> {
    if !path.exists() {
        return Ok(None);
    }
    if path
        .symlink_metadata()
        .map(|meta| meta.file_type().is_symlink())
        .unwrap_or(false)
    {
        return Err(ArchiveError::PathEscape {
            name: path.display().to_string(),
        });
    }
    if !path.is_dir() {
        return Err(ArchiveError::Io(format!("{} 不是目录", path.display())));
    }
    Ok(Some(tree_digest(path)?))
}

#[cfg(test)]
fn pause_after_specs_renamed() {
    use std::time::{Duration, Instant};
    let Ok(pause) = std::env::var("BOD_ARCHIVE_SWAP_PAUSE") else {
        return;
    };
    if let Ok(ready) = std::env::var("BOD_ARCHIVE_SWAP_READY") {
        let _ = fs::write(ready, b"ready");
    }
    let pause = std::path::PathBuf::from(pause);
    let start = Instant::now();
    while !pause.exists() {
        assert!(
            start.elapsed() < Duration::from_secs(30),
            "swap pause timed out"
        );
        std::thread::sleep(Duration::from_millis(20));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::archive_coordination::{
        TestWorkspace, record_consistency, record_integration, stage, try_lock,
    };
    use std::process::Command;
    use std::time::{Duration, Instant};

    fn admit_named(root: &Path, name: &str) {
        record_integration(root, name, b"integration-ok").unwrap();
        record_consistency(root, name, b"consistency-ok").unwrap();
        admit(root, name).unwrap();
    }

    fn write_test_log(root: &Path, staging: &StageRecord, phase: CommitPhase) {
        let openspec = resolve_openspec(root).unwrap();
        let log = CommitLog {
            change_id: staging.change_id.clone(),
            spec_digest: staging.spec_digest.clone(),
            before_digest: staging.before_digest.clone(),
            after_digest: staging.staged_digest.clone(),
            staged_digest: staging.staged_digest.clone(),
            archived_as: staging.change_id.clone(),
            phase,
        };
        write_log(&openspec, &log, log.phase.clone()).unwrap();
    }

    #[test]
    fn commit_refuses_without_staging() {
        let root = TestWorkspace::added_capability();
        admit_named(root.path(), "demo");
        let err = commit(root.path(), "demo").unwrap_err();
        assert_eq!(err.as_code(), "BOD_ARCHIVE_MISSING_STAGING");
        assert!(!root.path().join("openspec/specs/added/spec.md").exists());
    }

    #[test]
    fn commit_writes_live_specs_and_is_idempotent() {
        let root = TestWorkspace::added_capability();
        admit_named(root.path(), "demo");
        let staged = stage(root.path(), "demo").unwrap();
        let record = commit(root.path(), "demo").unwrap();
        assert!(record.executed());
        assert!(record.committed());
        assert_eq!(record.before_digest, staged.before_digest);
        assert_eq!(record.after_digest, staged.staged_digest);
        let added = fs::read_to_string(root.path().join("openspec/specs/added/spec.md")).unwrap();
        assert!(added.contains("新增能力"));
        let existing =
            fs::read_to_string(root.path().join("openspec/specs/existing/spec.md")).unwrap();
        assert!(existing.contains("已归档"));
        assert!(!root.path().join("openspec/changes/demo").exists());
        assert!(
            root.path()
                .join("openspec/changes/archive/demo/tasks.md")
                .exists()
        );
        assert_eq!(record.archived_as, "demo");
        assert!(!root.path().join("openspec/specs.prev").exists());
        assert!(!root.path().join("openspec/specs.next").exists());
        let json = fs::read_to_string(root.path().join("openspec/.archive-commit.json")).unwrap();
        assert!(!json.contains("passed"));
        assert!(json.contains("\"phase\": \"committed\""));
        let again = commit(root.path(), "demo").unwrap();
        assert_eq!(record, again);
        assert!(root.path().join("openspec/changes/archive/demo").is_dir());
    }

    #[test]
    fn commit_second_holder_gets_busy() {
        let root = TestWorkspace::added_capability();
        admit_named(root.path(), "demo");
        stage(root.path(), "demo").unwrap();
        let _held = try_lock(root.path()).unwrap();
        assert_eq!(
            commit(root.path(), "demo").unwrap_err().as_code(),
            "BOD_ARCHIVE_BUSY"
        );
        assert!(!root.path().join("openspec/specs/added/spec.md").exists());
    }

    #[test]
    fn commit_refuses_when_before_digest_stale() {
        let root = TestWorkspace::added_capability();
        admit_named(root.path(), "demo");
        stage(root.path(), "demo").unwrap();
        fs::write(
            root.path().join("openspec/specs/existing/spec.md"),
            "# Baseline\n\n### Requirement: 并发编辑\n",
        )
        .unwrap();
        assert_eq!(
            commit(root.path(), "demo").unwrap_err().as_code(),
            "BOD_ARCHIVE_STALE"
        );
        assert!(!root.path().join("openspec/specs/added/spec.md").exists());
        let live = fs::read_to_string(root.path().join("openspec/specs/existing/spec.md")).unwrap();
        assert!(live.contains("并发编辑"));
    }

    #[test]
    fn second_change_restages_on_prior_result_then_commits() {
        let root = TestWorkspace::two_added_capabilities();
        admit_named(root.path(), "one");
        admit_named(root.path(), "two");
        stage(root.path(), "one").unwrap();
        stage(root.path(), "two").unwrap();
        commit(root.path(), "one").unwrap();
        assert!(root.path().join("openspec/specs/one/spec.md").exists());
        assert!(!root.path().join("openspec/changes/one").exists());
        assert!(
            root.path()
                .join("openspec/changes/archive/one/specs/one/spec.md")
                .exists()
        );
        assert!(root.path().join("openspec/changes/two").is_dir());
        assert_eq!(
            commit(root.path(), "two").unwrap_err().as_code(),
            "BOD_ARCHIVE_STALE"
        );
        assert!(!root.path().join("openspec/specs/two/spec.md").exists());
        record_integration(root.path(), "two", b"integration-ok").unwrap();
        record_consistency(root.path(), "two", b"consistency-ok").unwrap();
        admit(root.path(), "two").unwrap();
        let restaged = stage(root.path(), "two").unwrap();
        assert!(
            fs::read_to_string(
                root.path()
                    .join("openspec/.archive-staging/two/result/one/spec.md")
            )
            .unwrap()
            .contains("能力一")
        );
        commit(root.path(), "two").unwrap();
        assert!(!root.path().join("openspec/changes/two").exists());
        assert!(
            root.path()
                .join("openspec/changes/archive/two/specs/two/spec.md")
                .exists()
        );
        assert!(
            fs::read_to_string(root.path().join("openspec/specs/one/spec.md"))
                .unwrap()
                .contains("能力一")
        );
        assert!(
            fs::read_to_string(root.path().join("openspec/specs/two/spec.md"))
                .unwrap()
                .contains("能力二")
        );
        assert_eq!(
            tree_digest(&root.path().join("openspec/specs")).unwrap(),
            restaged.staged_digest
        );
    }

    #[test]
    fn recover_completes_swap_when_specs_missing() {
        let root = TestWorkspace::added_capability();
        admit_named(root.path(), "demo");
        let staged = stage(root.path(), "demo").unwrap();
        let openspec = resolve_openspec(root.path()).unwrap();
        copy_tree(
            &openspec.join(STAGING_ROOT).join("demo").join(RESULT_DIR),
            &openspec.join(SPECS_NEXT),
        )
        .unwrap();
        fs::rename(openspec.join(SPECS), openspec.join(SPECS_PREV)).unwrap();
        write_test_log(root.path(), &staged, CommitPhase::Swapping);
        assert!(!openspec.join(SPECS).exists());
        let record = commit(root.path(), "demo").unwrap();
        assert!(record.committed());
        let added = fs::read_to_string(root.path().join("openspec/specs/added/spec.md")).unwrap();
        assert!(added.contains("新增能力"));
        assert!(!openspec.join(SPECS_PREV).exists());
        assert!(!openspec.join(SPECS_NEXT).exists());
        assert!(!root.path().join("openspec/changes/demo").exists());
        assert!(
            root.path()
                .join("openspec/changes/archive/demo/tasks.md")
                .exists()
        );
    }

    #[test]
    fn recover_blocks_human_when_site_matches_neither() {
        let root = TestWorkspace::added_capability();
        admit_named(root.path(), "demo");
        let staged = stage(root.path(), "demo").unwrap();
        write_test_log(root.path(), &staged, CommitPhase::Swapping);
        fs::write(
            root.path().join("openspec/specs/existing/spec.md"),
            "# Baseline\n\n### Requirement: 现场被改成第三份\n",
        )
        .unwrap();
        assert_eq!(
            commit(root.path(), "demo").unwrap_err().as_code(),
            "BOD_ARCHIVE_SITE_MISMATCH"
        );
        let live = fs::read_to_string(root.path().join("openspec/specs/existing/spec.md")).unwrap();
        assert!(live.contains("现场被改成第三份"));
        assert!(!root.path().join("openspec/specs/added/spec.md").exists());
    }

    #[test]
    fn recover_completes_prepared_before_swap() {
        let root = TestWorkspace::added_capability();
        admit_named(root.path(), "demo");
        let staged = stage(root.path(), "demo").unwrap();
        write_test_log(root.path(), &staged, CommitPhase::Prepared);
        assert!(!root.path().join("openspec/specs/added/spec.md").exists());
        let record = commit(root.path(), "demo").unwrap();
        assert!(record.committed());
        assert!(
            fs::read_to_string(root.path().join("openspec/specs/added/spec.md"))
                .unwrap()
                .contains("新增能力")
        );
        assert!(
            root.path()
                .join("openspec/changes/archive/demo/tasks.md")
                .exists()
        );
    }

    #[test]
    fn recover_completes_move_when_specs_already_swapped() {
        let root = TestWorkspace::added_capability();
        admit_named(root.path(), "demo");
        let staged = stage(root.path(), "demo").unwrap();
        let openspec = resolve_openspec(root.path()).unwrap();
        fs::remove_dir_all(openspec.join(SPECS)).unwrap();
        copy_tree(
            &openspec.join(STAGING_ROOT).join("demo").join(RESULT_DIR),
            &openspec.join(SPECS),
        )
        .unwrap();
        write_test_log(root.path(), &staged, CommitPhase::Moving);
        assert!(root.path().join("openspec/changes/demo").is_dir());
        let record = commit(root.path(), "demo").unwrap();
        assert!(record.committed());
        assert!(!root.path().join("openspec/changes/demo").exists());
        assert!(
            root.path()
                .join("openspec/changes/archive/demo/specs/added/spec.md")
                .exists()
        );
        assert!(
            fs::read_to_string(root.path().join("openspec/specs/added/spec.md"))
                .unwrap()
                .contains("新增能力")
        );
    }

    #[test]
    fn commit_writes_merged_modified_requirement() {
        let root = TestWorkspace::openspec_only();
        fs::write(
            root.path().join("openspec/specs/existing/spec.md"),
            "# existing Specification\n\n## Requirements\n\n### Requirement: 已归档\n\n旧正文。\n\n### Requirement: 保持不动\n\n旁路。\n",
        )
        .unwrap();
        fs::create_dir_all(root.path().join("openspec/changes/demo/specs/existing")).unwrap();
        fs::write(
            root.path()
                .join("openspec/changes/demo/specs/existing/spec.md"),
            "## MODIFIED Requirements\n\n### Requirement: 已归档\n\n新正文。\n",
        )
        .unwrap();
        fs::write(
            root.path().join("openspec/changes/demo/tasks.md"),
            "- [ ] 1.1 未完成\n",
        )
        .unwrap();
        admit_named(root.path(), "demo");
        stage(root.path(), "demo").unwrap();
        let live_before =
            fs::read_to_string(root.path().join("openspec/specs/existing/spec.md")).unwrap();
        assert!(live_before.contains("旧正文"));
        let record = commit(root.path(), "demo").unwrap();
        assert!(record.committed());
        let live = fs::read_to_string(root.path().join("openspec/specs/existing/spec.md")).unwrap();
        assert!(live.contains("新正文"));
        assert!(live.contains("保持不动"));
        assert!(!live.contains("旧正文"));
        assert!(!root.path().join("openspec/changes/demo").exists());
        assert!(
            root.path()
                .join("openspec/changes/archive/demo/tasks.md")
                .exists()
        );
    }

    #[test]
    fn commit_refuses_when_archive_target_exists() {
        let root = TestWorkspace::added_capability();
        admit_named(root.path(), "demo");
        stage(root.path(), "demo").unwrap();
        fs::create_dir_all(root.path().join("openspec/changes/archive/demo")).unwrap();
        fs::write(
            root.path().join("openspec/changes/archive/demo/tasks.md"),
            "foreign\n",
        )
        .unwrap();
        let err = commit(root.path(), "demo").unwrap_err();
        assert_eq!(err.as_code(), "BOD_ARCHIVE_TARGET_EXISTS");
        assert!(!root.path().join("openspec/specs/added/spec.md").exists());
        assert!(root.path().join("openspec/changes/demo/tasks.md").exists());
        let foreign =
            fs::read_to_string(root.path().join("openspec/changes/archive/demo/tasks.md")).unwrap();
        assert_eq!(foreign, "foreign\n");
    }

    #[test]
    fn recorded_commit_json_rejects_passed_field() {
        let root = TestWorkspace::added_capability();
        admit_named(root.path(), "demo");
        let staged = stage(root.path(), "demo").unwrap();
        commit(root.path(), "demo").unwrap();
        let path = root.path().join("openspec/.archive-commit.json");
        let mut value: serde_json::Value =
            serde_json::from_str(&fs::read_to_string(&path).unwrap()).unwrap();
        value
            .as_object_mut()
            .unwrap()
            .insert("passed".into(), serde_json::json!(true));
        fs::write(&path, serde_json::to_vec_pretty(&value).unwrap()).unwrap();
        fs::write(
            root.path().join("openspec/specs/existing/spec.md"),
            "# Baseline\n\n### Requirement: 已归档\n\nextra\n",
        )
        .unwrap();
        assert_eq!(
            commit(root.path(), "demo").unwrap_err().as_code(),
            "BOD_ARCHIVE_UNKNOWN_FIELD"
        );
        let _ = staged;
    }

    const ENV_SWAP_ROOT: &str = "BOD_ARCHIVE_SWAP_ROOT";
    const ENV_SWAP_PAUSE: &str = "BOD_ARCHIVE_SWAP_PAUSE";
    const ENV_SWAP_READY: &str = "BOD_ARCHIVE_SWAP_READY";

    fn take_swap_worker() -> bool {
        let Ok(root) = std::env::var(ENV_SWAP_ROOT) else {
            return false;
        };
        match commit(Path::new(&root), "demo") {
            Ok(record) => {
                assert!(record.committed());
                println!("P3_ARCHIVE_SWAP=committed");
            }
            Err(error) => println!("P3_ARCHIVE_SWAP={}", error.as_code()),
        }
        true
    }

    fn spawn_swap_child(
        test: &str,
        root: &Path,
        pause: &Path,
        ready: &Path,
    ) -> std::process::Child {
        Command::new(std::env::current_exe().unwrap())
            .args(["--exact", test, "--nocapture"])
            .env(ENV_SWAP_ROOT, root)
            .env(ENV_SWAP_PAUSE, pause)
            .env(ENV_SWAP_READY, ready)
            .stdout(std::process::Stdio::piped())
            .spawn()
            .unwrap()
    }

    fn wait_for(path: &Path) {
        let start = Instant::now();
        while !path.exists() {
            assert!(
                start.elapsed() < Duration::from_secs(30),
                "timed out waiting for {}",
                path.display()
            );
            std::thread::sleep(Duration::from_millis(20));
        }
    }

    #[test]
    fn commit_second_process_busy_during_swap() {
        if take_swap_worker() {
            return;
        }
        let root = TestWorkspace::added_capability();
        admit_named(root.path(), "demo");
        stage(root.path(), "demo").unwrap();
        let pause = root.path().join("resume-swap");
        let ready = root.path().join("swap-ready");
        let child = spawn_swap_child(
            "archive_coordination::commit::tests::commit_second_process_busy_during_swap",
            root.path(),
            &pause,
            &ready,
        );
        wait_for(&ready);
        assert_eq!(
            commit(root.path(), "demo").unwrap_err().as_code(),
            "BOD_ARCHIVE_BUSY"
        );
        assert!(!root.path().join("openspec/specs/added/spec.md").exists());
        assert!(root.path().join("openspec/changes/demo").is_dir());
        fs::write(&pause, b"ok").unwrap();
        let output = child.wait_with_output().unwrap();
        assert!(output.status.success(), "{output:?}");
        assert!(
            String::from_utf8_lossy(&output.stdout).contains("P3_ARCHIVE_SWAP=committed"),
            "{}",
            String::from_utf8_lossy(&output.stdout)
        );
        assert!(
            fs::read_to_string(root.path().join("openspec/specs/added/spec.md"))
                .unwrap()
                .contains("新增能力")
        );
        assert!(!root.path().join("openspec/changes/demo").exists());
        assert!(
            root.path()
                .join("openspec/changes/archive/demo/tasks.md")
                .exists()
        );
    }

    #[test]
    fn commit_second_process_injects_during_swap() {
        if take_swap_worker() {
            return;
        }
        let root = TestWorkspace::added_capability();
        admit_named(root.path(), "demo");
        stage(root.path(), "demo").unwrap();
        let pause = root.path().join("resume-swap");
        let ready = root.path().join("swap-ready");
        let child = spawn_swap_child(
            "archive_coordination::commit::tests::commit_second_process_injects_during_swap",
            root.path(),
            &pause,
            &ready,
        );
        wait_for(&ready);
        assert!(!root.path().join("openspec/specs").exists());
        fs::create_dir_all(root.path().join("openspec/specs/existing")).unwrap();
        fs::write(
            root.path().join("openspec/specs/existing/spec.md"),
            "# Baseline\n\n### Requirement: 注入\n",
        )
        .unwrap();
        assert_eq!(
            commit(root.path(), "demo").unwrap_err().as_code(),
            "BOD_ARCHIVE_BUSY"
        );
        fs::write(&pause, b"ok").unwrap();
        let output = child.wait_with_output().unwrap();
        assert!(output.status.success(), "{output:?}");
        assert!(
            String::from_utf8_lossy(&output.stdout)
                .contains("P3_ARCHIVE_SWAP=BOD_ARCHIVE_SITE_MISMATCH"),
            "{}",
            String::from_utf8_lossy(&output.stdout)
        );
        let live = fs::read_to_string(root.path().join("openspec/specs/existing/spec.md")).unwrap();
        assert!(live.contains("注入"));
        assert!(!root.path().join("openspec/specs/added/spec.md").exists());
        assert!(root.path().join("openspec/changes/demo").is_dir());
        assert!(!root.path().join("openspec/changes/archive/demo").exists());
        assert_eq!(
            commit(root.path(), "demo").unwrap_err().as_code(),
            "BOD_ARCHIVE_SITE_MISMATCH"
        );
        let live = fs::read_to_string(root.path().join("openspec/specs/existing/spec.md")).unwrap();
        assert!(live.contains("注入"));
        assert!(!root.path().join("openspec/specs/added/spec.md").exists());
    }
}
