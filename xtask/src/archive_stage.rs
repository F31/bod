//! Isolated archive staging. This is not a commit or execute gate.

use bod_app::archive_coordination::{ArchiveError, StageRecord, stage};
use std::path::Path;

pub fn run(root: &Path, args: &[String]) -> bool {
    match run_inner(root, args) {
        Ok(record) => match serde_json::to_string(&record.cli_json()) {
            Ok(json) => {
                println!("[archive-stage] 已暂存，未写入现行规格，未执行归档");
                println!("{json}");
                true
            }
            Err(error) => {
                eprintln!("[archive-stage] FAIL BOD_ARCHIVE_IO {error}");
                false
            }
        },
        Err(error) => {
            eprintln!("[archive-stage] FAIL {} {error}", error.code);
            false
        }
    }
}

#[derive(Debug)]
struct StageFailure {
    code: String,
    message: String,
}

impl std::fmt::Display for StageFailure {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.message)
    }
}

impl From<ArchiveError> for StageFailure {
    fn from(error: ArchiveError) -> Self {
        Self {
            code: error.as_code().to_string(),
            message: error.to_string(),
        }
    }
}

fn parse_name(args: &[String]) -> Result<String, StageFailure> {
    let mut name = None;
    for arg in args {
        match arg.as_str() {
            "--passed" | "--pass" | "--execute" | "--commit" => {
                return Err(StageFailure {
                    code: "BOD_ARCHIVE_SELF_REPORTED".into(),
                    message: "拒绝自报 passed/execute/commit；暂存只接受 Change 名称".into(),
                });
            }
            flag if flag.starts_with("--") => {
                return Err(StageFailure {
                    code: "BOD_ARCHIVE_INVALID_ARGS".into(),
                    message: format!("未知参数：{flag}"),
                });
            }
            other if name.is_none() => name = Some(other.to_string()),
            other => {
                return Err(StageFailure {
                    code: "BOD_ARCHIVE_INVALID_ARGS".into(),
                    message: format!("多余参数：{other}"),
                });
            }
        }
    }
    name.ok_or_else(|| StageFailure {
        code: "BOD_ARCHIVE_INVALID_ARGS".into(),
        message: "缺少 Change 名称".into(),
    })
}

fn run_inner(root: &Path, args: &[String]) -> Result<StageRecord, StageFailure> {
    let name = parse_name(args)?;
    Ok(stage(root, &name)?)
}

#[cfg(test)]
mod tests {
    use super::*;
    use bod_app::archive_coordination::{admit, record_consistency, record_integration};
    use std::fs;
    use std::path::PathBuf;
    use std::sync::atomic::{AtomicU64, Ordering};

    static NEXT: AtomicU64 = AtomicU64::new(0);

    struct TempRoot(PathBuf);

    impl TempRoot {
        fn new() -> Self {
            let path = std::env::temp_dir().join(format!(
                "bod-xtask-archive-stage-{}-{}",
                std::process::id(),
                NEXT.fetch_add(1, Ordering::Relaxed)
            ));
            fs::create_dir_all(path.join("openspec/changes/demo/specs/added")).unwrap();
            fs::create_dir_all(path.join("openspec/specs/existing")).unwrap();
            fs::write(
                path.join("openspec/changes/demo/specs/added/spec.md"),
                "# Spec\n\n## ADDED Requirements\n\n### Requirement: 新增\n\n系统 SHALL 保留事实。\n\n#### Scenario: 样本\n- **WHEN** 输入\n- **THEN** 输出\n",
            )
            .unwrap();
            fs::write(
                path.join("openspec/changes/demo/tasks.md"),
                "- [ ] 1.1 未完成\n",
            )
            .unwrap();
            fs::write(
                path.join("openspec/specs/existing/spec.md"),
                "# Baseline\n\n### Requirement: 已归档\n",
            )
            .unwrap();
            Self(path)
        }
    }

    impl Drop for TempRoot {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    #[test]
    fn archive_stage_cli_refuses_self_reported_passed() {
        let err = parse_name(&["demo".into(), "--passed".into()]).unwrap_err();
        assert_eq!(err.code, "BOD_ARCHIVE_SELF_REPORTED");
        let err = parse_name(&["demo".into(), "--commit".into()]).unwrap_err();
        assert_eq!(err.code, "BOD_ARCHIVE_SELF_REPORTED");
    }

    #[test]
    fn archive_stage_cli_stages_without_writing_specs() {
        let root = TempRoot::new();
        record_integration(&root.0, "demo", b"integration-bytes").unwrap();
        record_consistency(&root.0, "demo", b"consistency-bytes").unwrap();
        admit(&root.0, "demo").unwrap();
        let before = fs::read(root.0.join("openspec/specs/existing/spec.md")).unwrap();
        let record = run_inner(&root.0, &["demo".into()]).unwrap();
        assert!(!record.executed());
        assert!(!record.committed());
        let json = record.cli_json();
        assert_eq!(json["executed"], false);
        assert_eq!(json["committed"], false);
        assert!(json.get("passed").is_none());
        assert_eq!(
            fs::read(root.0.join("openspec/specs/existing/spec.md")).unwrap(),
            before
        );
        assert!(!root.0.join("openspec/specs/added/spec.md").exists());
        let again = run_inner(&root.0, &["demo".into()]).unwrap();
        assert_eq!(record, again);
    }

    #[test]
    fn archive_stage_cli_refuses_without_admission() {
        let root = TempRoot::new();
        let err = run_inner(&root.0, &["demo".into()]).unwrap_err();
        assert_eq!(err.code, "BOD_ARCHIVE_MISSING_FACTS");
        assert!(!root.0.join("openspec/.archive-staging/demo").exists());
    }
}
