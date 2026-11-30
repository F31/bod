//! Production archive admission. This is not an archive execute gate.

use bod_app::archive_coordination::{
    AdmissionRecord, ArchiveError, admit, record_consistency, record_integration,
};
use std::fs;
use std::path::{Path, PathBuf};

pub fn run(root: &Path, args: &[String]) -> bool {
    match run_inner(root, args) {
        Ok(record) => match serde_json::to_string(&record.cli_json()) {
            Ok(json) => {
                println!("[archive-admit] 已准入，未执行归档");
                println!("{json}");
                true
            }
            Err(error) => {
                eprintln!("[archive-admit] FAIL BOD_ARCHIVE_IO {error}");
                false
            }
        },
        Err(error) => {
            eprintln!("[archive-admit] FAIL {} {error}", error.code);
            false
        }
    }
}

#[derive(Debug)]
struct AdmitFailure {
    code: String,
    message: String,
}

impl std::fmt::Display for AdmitFailure {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.message)
    }
}

impl From<ArchiveError> for AdmitFailure {
    fn from(error: ArchiveError) -> Self {
        Self {
            code: error.as_code().to_string(),
            message: error.to_string(),
        }
    }
}

#[derive(Debug)]
struct Args {
    name: String,
    evidence: PathBuf,
    consistency: PathBuf,
}

fn parse(args: &[String]) -> Result<Args, AdmitFailure> {
    let mut name = None;
    let mut evidence = None;
    let mut consistency = None;
    let mut index = 0;
    while index < args.len() {
        match args[index].as_str() {
            "--passed" | "--pass" | "--integration-accepted" => {
                return Err(AdmitFailure {
                    code: "BOD_ARCHIVE_SELF_REPORTED".into(),
                    message: "拒绝自报 passed；请提供 --evidence 与 --consistency 文件".into(),
                });
            }
            "--evidence" => {
                index += 1;
                let path = args.get(index).ok_or_else(|| AdmitFailure {
                    code: "BOD_ARCHIVE_INVALID_ARGS".into(),
                    message: "--evidence 需要路径".into(),
                })?;
                evidence = Some(PathBuf::from(path));
            }
            "--consistency" => {
                index += 1;
                let path = args.get(index).ok_or_else(|| AdmitFailure {
                    code: "BOD_ARCHIVE_INVALID_ARGS".into(),
                    message: "--consistency 需要路径".into(),
                })?;
                consistency = Some(PathBuf::from(path));
            }
            flag if flag.starts_with("--") => {
                return Err(AdmitFailure {
                    code: "BOD_ARCHIVE_INVALID_ARGS".into(),
                    message: format!("未知参数：{flag}"),
                });
            }
            other if name.is_none() => name = Some(other.to_string()),
            other => {
                return Err(AdmitFailure {
                    code: "BOD_ARCHIVE_INVALID_ARGS".into(),
                    message: format!("多余参数：{other}"),
                });
            }
        }
        index += 1;
    }
    Ok(Args {
        name: name.ok_or_else(|| AdmitFailure {
            code: "BOD_ARCHIVE_INVALID_ARGS".into(),
            message: "缺少 Change 名称".into(),
        })?,
        evidence: evidence.ok_or_else(|| AdmitFailure {
            code: "BOD_ARCHIVE_INVALID_ARGS".into(),
            message: "缺少 --evidence PATH".into(),
        })?,
        consistency: consistency.ok_or_else(|| AdmitFailure {
            code: "BOD_ARCHIVE_INVALID_ARGS".into(),
            message: "缺少 --consistency PATH".into(),
        })?,
    })
}

fn run_inner(root: &Path, args: &[String]) -> Result<AdmissionRecord, AdmitFailure> {
    let parsed = parse(args)?;
    let evidence = fs::read(&parsed.evidence).map_err(|err| AdmitFailure {
        code: "BOD_ARCHIVE_IO".into(),
        message: format!("读不了证据 {}: {err}", parsed.evidence.display()),
    })?;
    let report = fs::read(&parsed.consistency).map_err(|err| AdmitFailure {
        code: "BOD_ARCHIVE_IO".into(),
        message: format!("读不了一致性报告 {}: {err}", parsed.consistency.display()),
    })?;
    record_integration(root, &parsed.name, &evidence)?;
    record_consistency(root, &parsed.name, &report)?;
    Ok(admit(root, &parsed.name)?)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::archive_plan;
    use std::sync::atomic::{AtomicU64, Ordering};

    static NEXT: AtomicU64 = AtomicU64::new(0);

    struct TempRoot(PathBuf);

    impl TempRoot {
        fn new() -> Self {
            let path = std::env::temp_dir().join(format!(
                "bod-xtask-archive-admit-{}-{}",
                std::process::id(),
                NEXT.fetch_add(1, Ordering::Relaxed)
            ));
            fs::create_dir_all(path.join("openspec/changes/demo/specs/cap")).unwrap();
            fs::create_dir_all(path.join("openspec/specs/cap")).unwrap();
            fs::write(
                path.join("openspec/changes/demo/specs/cap/spec.md"),
                "# Spec\n\n## ADDED Requirements\n\n### Requirement: 样本\n\n系统 SHALL 保留事实。\n\n#### Scenario: 样本\n- **WHEN** 输入\n- **THEN** 输出\n",
            )
            .unwrap();
            fs::write(
                path.join("openspec/changes/demo/tasks.md"),
                "- [ ] 1.1 未完成\n",
            )
            .unwrap();
            fs::write(
                path.join("openspec/specs/cap/spec.md"),
                "# Baseline\n\n### Requirement: 已归档\n",
            )
            .unwrap();
            fs::write(path.join("integration.bin"), b"integration-bytes").unwrap();
            fs::write(path.join("consistency.bin"), b"consistency-bytes").unwrap();
            Self(path)
        }
    }

    impl Drop for TempRoot {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    #[test]
    fn archive_admit_cli_records_and_admits_without_writing_specs() {
        let root = TempRoot::new();
        let baseline_before = fs::read(root.0.join("openspec/specs/cap/spec.md")).unwrap();
        let record = run_inner(
            &root.0,
            &[
                "demo".into(),
                "--evidence".into(),
                root.0.join("integration.bin").display().to_string(),
                "--consistency".into(),
                root.0.join("consistency.bin").display().to_string(),
            ],
        )
        .unwrap();
        assert!(record.admitted());
        assert!(!record.executed());
        let json = record.cli_json();
        assert_eq!(json["admitted"], true);
        assert_eq!(json["executed"], false);
        assert!(json.get("passed").is_none());
        assert_eq!(
            fs::read(root.0.join("openspec/specs/cap/spec.md")).unwrap(),
            baseline_before
        );
        let again = run_inner(
            &root.0,
            &[
                "demo".into(),
                "--evidence".into(),
                root.0.join("integration.bin").display().to_string(),
                "--consistency".into(),
                root.0.join("consistency.bin").display().to_string(),
            ],
        )
        .unwrap();
        assert_eq!(record, again);
    }

    #[test]
    fn archive_admit_cli_refuses_self_reported_passed() {
        let err = parse(&[
            "demo".into(),
            "--passed".into(),
            "--evidence".into(),
            "a".into(),
            "--consistency".into(),
            "b".into(),
        ])
        .unwrap_err();
        assert_eq!(err.code, "BOD_ARCHIVE_SELF_REPORTED");
    }

    #[test]
    fn archive_plan_still_does_not_write_admission() {
        let root = TempRoot::new();
        let before = fs::read(root.0.join("openspec/changes/demo/tasks.md")).unwrap();
        archive_plan::inspect(&root.0, &["demo".into()]).unwrap();
        assert_eq!(
            fs::read(root.0.join("openspec/changes/demo/tasks.md")).unwrap(),
            before
        );
        assert!(!root.0.join("openspec/changes/demo/archive-facts").exists());
        assert!(
            !root
                .0
                .join("openspec/changes/demo/archive-facts/admission.json")
                .exists()
        );
    }
}
