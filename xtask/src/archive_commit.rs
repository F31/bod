//! Recoverable archive commit. Writes live `openspec/specs` from an isolated staging tree.

use bod_app::archive_coordination::{ArchiveError, CommitRecord, commit};
use std::path::Path;

pub fn run(root: &Path, args: &[String]) -> bool {
    match run_inner(root, args) {
        Ok(record) => match serde_json::to_string(&record.cli_json()) {
            Ok(json) => {
                println!("[archive-commit] 已写入现行规格，Change 已迁入 archive");
                println!("{json}");
                true
            }
            Err(error) => {
                eprintln!("[archive-commit] FAIL BOD_ARCHIVE_IO {error}");
                false
            }
        },
        Err(error) => {
            eprintln!("[archive-commit] FAIL {} {error}", error.code);
            false
        }
    }
}

#[derive(Debug)]
struct CommitFailure {
    code: String,
    message: String,
}

impl std::fmt::Display for CommitFailure {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.message)
    }
}

impl From<ArchiveError> for CommitFailure {
    fn from(error: ArchiveError) -> Self {
        Self {
            code: error.as_code().to_string(),
            message: error.to_string(),
        }
    }
}

fn parse_name(args: &[String]) -> Result<String, CommitFailure> {
    let mut name = None;
    for arg in args {
        match arg.as_str() {
            "--passed" | "--pass" | "--execute" => {
                return Err(CommitFailure {
                    code: "BOD_ARCHIVE_SELF_REPORTED".into(),
                    message: "拒绝自报 passed/execute；提交只接受 Change 名称".into(),
                });
            }
            flag if flag.starts_with("--") => {
                return Err(CommitFailure {
                    code: "BOD_ARCHIVE_INVALID_ARGS".into(),
                    message: format!("未知参数：{flag}"),
                });
            }
            other if name.is_none() => name = Some(other.to_string()),
            other => {
                return Err(CommitFailure {
                    code: "BOD_ARCHIVE_INVALID_ARGS".into(),
                    message: format!("多余参数：{other}"),
                });
            }
        }
    }
    name.ok_or_else(|| CommitFailure {
        code: "BOD_ARCHIVE_INVALID_ARGS".into(),
        message: "缺少 Change 名称".into(),
    })
}

fn run_inner(root: &Path, args: &[String]) -> Result<CommitRecord, CommitFailure> {
    let name = parse_name(args)?;
    Ok(commit(root, &name)?)
}

#[cfg(test)]
mod tests {
    use super::*;
    use bod_app::archive_coordination::{admit, record_consistency, record_integration, stage};
    use std::fs;
    use std::path::PathBuf;
    use std::sync::atomic::{AtomicU64, Ordering};

    static NEXT: AtomicU64 = AtomicU64::new(0);

    struct TempRoot(PathBuf);

    impl TempRoot {
        fn new() -> Self {
            let path = std::env::temp_dir().join(format!(
                "bod-xtask-archive-commit-{}-{}",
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
    fn archive_commit_cli_refuses_self_reported_passed() {
        let err = parse_name(&["demo".into(), "--passed".into()]).unwrap_err();
        assert_eq!(err.code, "BOD_ARCHIVE_SELF_REPORTED");
        let err = parse_name(&["demo".into(), "--execute".into()]).unwrap_err();
        assert_eq!(err.code, "BOD_ARCHIVE_SELF_REPORTED");
    }

    #[test]
    fn archive_commit_cli_writes_live_specs() {
        let root = TempRoot::new();
        record_integration(&root.0, "demo", b"integration-bytes").unwrap();
        record_consistency(&root.0, "demo", b"consistency-bytes").unwrap();
        admit(&root.0, "demo").unwrap();
        stage(&root.0, "demo").unwrap();
        let record = run_inner(&root.0, &["demo".into()]).unwrap();
        assert!(record.executed());
        assert!(record.committed());
        let json = record.cli_json();
        assert_eq!(json["executed"], true);
        assert_eq!(json["committed"], true);
        assert!(json.get("passed").is_none());
        assert!(
            fs::read_to_string(root.0.join("openspec/specs/added/spec.md"))
                .unwrap()
                .contains("新增")
        );
        assert!(!root.0.join("openspec/changes/demo").exists());
        assert!(
            root.0
                .join("openspec/changes/archive/demo/tasks.md")
                .exists()
        );
        assert_eq!(json["archived_as"], "demo");
        let again = run_inner(&root.0, &["demo".into()]).unwrap();
        assert_eq!(record, again);
    }

    #[test]
    fn archive_commit_cli_refuses_without_staging() {
        let root = TempRoot::new();
        record_integration(&root.0, "demo", b"integration-bytes").unwrap();
        record_consistency(&root.0, "demo", b"consistency-bytes").unwrap();
        admit(&root.0, "demo").unwrap();
        let err = run_inner(&root.0, &["demo".into()]).unwrap_err();
        assert_eq!(err.code, "BOD_ARCHIVE_MISSING_STAGING");
        assert!(!root.0.join("openspec/specs/added/spec.md").exists());
    }
}
