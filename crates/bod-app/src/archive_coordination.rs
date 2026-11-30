//! P3 6.2：归档准入、跨进程互斥、隔离暂存与可恢复提交。
//!
//! 本模块回答：
//! 1. 集成接受与一致性检查是否已经以**文件副本**落在 Change 的 `archive-facts/`；
//! 2. 登记时绑定的规格树 / 现行规格基线摘要，现在是否仍与磁盘一致；
//! 3. 归档执行者能否以操作系统句柄锁串行化共享生效点（活锁无过期窃取）；
//! 4. 完整候选树能否在 `openspec/.archive-staging/` 算完并校验，而不改 `openspec/specs`；
//! 5. 同路径文件能否按 ADDED/MODIFIED/REMOVED 需求块合成完整规格后再暂存；
//!    无增量段落仍拒绝整文件覆盖；
//! 6. 提交能否按可恢复日志把候选树换进现行规格，中断后按 before/after 完成或人工阻塞；
//! 7. 规格换名之后能否把 Change 目录迁入 `changes/archive/<name>/`，迁完才记 committed；
//! 8. 换名窗口里第二进程写入第三份规格树时，能否 `SITE_MISMATCH` 且不覆盖注入内容。
//!
//! 不调用 OpenSpec CLI。准入与暂存的 `executed` / `committed` 在类型上恒为 false；
//! 只有 `CommitRecord` 在规格换名且 Change 迁入 archive 后为 true。CLI 自报 `passed`
//! 没有字段可写：事实 JSON 使用 `deny_unknown_fields`。

use crate::domain::artifact::sha256_hex;
use serde::{Deserialize, Serialize};
use std::fs;
use std::path::{Path, PathBuf};

mod commit;
mod delta;
mod lock;
mod stage;

pub use commit::{CommitRecord, commit};
pub use lock::{ArchiveLock, try_lock};
pub use stage::{StageRecord, stage};

const FACTS_DIR: &str = "archive-facts";
const INTEGRATION_JSON: &str = "integration.json";
const INTEGRATION_EVIDENCE: &str = "integration.evidence";
const CONSISTENCY_JSON: &str = "consistency.json";
const CONSISTENCY_EVIDENCE: &str = "consistency.evidence";
pub(super) const ADMISSION_JSON: &str = "admission.json";
const MAX_EVIDENCE_BYTES: usize = 16 * 1024 * 1024;

/// 稳定拒绝码。CLI 与测试都按码分支，改码等于改契约。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ArchiveError {
    PathEscape {
        name: String,
    },
    MissingChange {
        name: String,
    },
    MissingBaseline,
    MissingSpecs {
        name: String,
    },
    MissingFacts {
        name: String,
        missing: &'static str,
    },
    Stale {
        name: String,
        field: &'static str,
    },
    EmptyEvidence,
    EvidenceTooLarge {
        size: usize,
    },
    Conflict {
        name: String,
        file: &'static str,
    },
    UnknownField {
        name: String,
        detail: String,
    },
    IncompleteFacts {
        name: String,
        file: &'static str,
    },
    Busy,
    TargetExists {
        name: String,
        path: String,
    },
    RequirementMissing {
        name: String,
        path: String,
        title: String,
    },
    RequirementExists {
        name: String,
        path: String,
        title: String,
    },
    UnsupportedDelta {
        name: String,
        path: String,
        section: String,
    },
    MissingStaging {
        name: String,
    },
    SiteMismatch {
        name: String,
    },
    Io(String),
}

impl ArchiveError {
    pub fn as_code(&self) -> &'static str {
        match self {
            Self::PathEscape { .. } => "BOD_ARCHIVE_PATH_ESCAPE",
            Self::MissingChange { .. } => "BOD_ARCHIVE_MISSING_CHANGE",
            Self::MissingBaseline => "BOD_ARCHIVE_MISSING_BASELINE",
            Self::MissingSpecs { .. } => "BOD_ARCHIVE_MISSING_SPECS",
            Self::MissingFacts { .. } => "BOD_ARCHIVE_MISSING_FACTS",
            Self::Stale { .. } => "BOD_ARCHIVE_STALE",
            Self::EmptyEvidence => "BOD_ARCHIVE_EMPTY_EVIDENCE",
            Self::EvidenceTooLarge { .. } => "BOD_ARCHIVE_EVIDENCE_TOO_LARGE",
            Self::Conflict { .. } => "BOD_ARCHIVE_CONFLICT",
            Self::UnknownField { .. } => "BOD_ARCHIVE_UNKNOWN_FIELD",
            Self::IncompleteFacts { .. } => "BOD_ARCHIVE_INCOMPLETE_FACTS",
            Self::Busy => "BOD_ARCHIVE_BUSY",
            Self::TargetExists { .. } => "BOD_ARCHIVE_TARGET_EXISTS",
            Self::RequirementMissing { .. } => "BOD_ARCHIVE_REQUIREMENT_MISSING",
            Self::RequirementExists { .. } => "BOD_ARCHIVE_REQUIREMENT_EXISTS",
            Self::UnsupportedDelta { .. } => "BOD_ARCHIVE_UNSUPPORTED_DELTA",
            Self::MissingStaging { .. } => "BOD_ARCHIVE_MISSING_STAGING",
            Self::SiteMismatch { .. } => "BOD_ARCHIVE_SITE_MISMATCH",
            Self::Io(_) => "BOD_ARCHIVE_IO",
        }
    }
}

impl std::fmt::Display for ArchiveError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::PathEscape { name } => {
                write!(f, "Change 路径逃出 openspec/changes：{name}")
            }
            Self::MissingChange { name } => write!(f, "Change 不存在：{name}"),
            Self::MissingBaseline => write!(f, "缺少 openspec/specs 基线"),
            Self::MissingSpecs { name } => write!(f, "{name} 缺少 specs/"),
            Self::MissingFacts { name, missing } => {
                write!(f, "{name} 缺少已登记的{missing}")
            }
            Self::Stale { name, field } => {
                write!(f, "{name} 的{field}已与登记摘要不一致")
            }
            Self::EmptyEvidence => write!(f, "证据文件为空"),
            Self::EvidenceTooLarge { size } => {
                write!(f, "证据超过 {MAX_EVIDENCE_BYTES} 字节（实际 {size}）")
            }
            Self::Conflict { name, file } => {
                write!(f, "{name} 已有不同内容的 {file}，拒绝覆盖")
            }
            Self::UnknownField { name, detail } => {
                write!(f, "{name} 事实含未知字段：{detail}")
            }
            Self::IncompleteFacts { name, file } => {
                write!(f, "{name} 的 {file} 与证据副本不成对")
            }
            Self::Busy => write!(f, "归档生效点正被占用"),
            Self::TargetExists { name, path } => {
                write!(
                    f,
                    "{name} 的 {path} 已在现行规格中，且没有 ADDED/MODIFIED/REMOVED 需求段落，拒绝整文件覆盖"
                )
            }
            Self::RequirementMissing { name, path, title } => {
                write!(
                    f,
                    "{name} 的 {path} 要改写或删除「{title}」，但现行规格没有这条需求"
                )
            }
            Self::RequirementExists { name, path, title } => {
                write!(
                    f,
                    "{name} 的 {path} 要追加「{title}」，但现行规格已有同名需求"
                )
            }
            Self::UnsupportedDelta {
                name,
                path,
                section,
            } => {
                write!(f, "{name} 的 {path} 含本入口不支持的增量段落：{section}")
            }
            Self::MissingStaging { name } => write!(f, "{name} 缺少隔离暂存结果"),
            Self::SiteMismatch { name } => {
                write!(
                    f,
                    "{name} 的现场规格摘要与提交日志 before/after 均不符，阻塞人工核查"
                )
            }
            Self::Io(message) => write!(f, "{message}"),
        }
    }
}

/// 集成接受事实。没有 `passed` 字段。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct IntegrationFact {
    pub change_id: String,
    pub spec_digest: String,
    pub baseline_digest: String,
    pub evidence_digest: String,
}

/// 一致性检查事实。没有 `passed` 字段。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ConsistencyFact {
    pub change_id: String,
    pub spec_digest: String,
    pub baseline_digest: String,
    pub report_digest: String,
}

/// 准入绑定。文件里同样没有 `admitted` / `executed` / `passed`。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct AdmissionRecord {
    pub change_id: String,
    pub spec_digest: String,
    pub baseline_digest: String,
    pub evidence_digest: String,
    pub report_digest: String,
}

impl AdmissionRecord {
    /// 本刀能做的只有准入。
    pub const fn admitted(&self) -> bool {
        true
    }

    /// 本刀不执行归档；类型上没有把该值写成 true 的路径。
    pub const fn executed(&self) -> bool {
        false
    }

    pub fn cli_json(&self) -> serde_json::Value {
        serde_json::json!({
            "change_id": self.change_id,
            "spec_digest": self.spec_digest,
            "baseline_digest": self.baseline_digest,
            "evidence_digest": self.evidence_digest,
            "report_digest": self.report_digest,
            "admitted": true,
            "executed": false,
        })
    }
}

/// 把集成接受证据拷进 Change 并绑定当前规格 / 基线摘要。
pub fn record_integration(
    root: &Path,
    name: &str,
    evidence: &[u8],
) -> Result<IntegrationFact, ArchiveError> {
    let change = resolve_change(root, name)?;
    let (spec_digest, baseline_digest) = live_digests(root, &change, name)?;
    let evidence_digest = hash_evidence(evidence)?;
    let facts = facts_dir(&change);
    let fact = IntegrationFact {
        change_id: name.to_string(),
        spec_digest: spec_digest.clone(),
        baseline_digest: baseline_digest.clone(),
        evidence_digest,
    };
    persist_pair(
        &facts,
        name,
        INTEGRATION_JSON,
        INTEGRATION_EVIDENCE,
        evidence,
        &serde_json::to_vec_pretty(&fact).map_err(|err| ArchiveError::Io(err.to_string()))?,
    )?;
    // 同证据重放返回已登记行。Change 规格树未变、仅基线前进时重绑 baseline。
    rebind_integration(
        &facts.join(INTEGRATION_JSON),
        name,
        &spec_digest,
        &baseline_digest,
    )
}

/// 把一致性检查报告拷进 Change 并绑定当前规格 / 基线摘要。
pub fn record_consistency(
    root: &Path,
    name: &str,
    report: &[u8],
) -> Result<ConsistencyFact, ArchiveError> {
    let change = resolve_change(root, name)?;
    let (spec_digest, baseline_digest) = live_digests(root, &change, name)?;
    let report_digest = hash_evidence(report)?;
    let facts = facts_dir(&change);
    let fact = ConsistencyFact {
        change_id: name.to_string(),
        spec_digest: spec_digest.clone(),
        baseline_digest: baseline_digest.clone(),
        report_digest,
    };
    persist_pair(
        &facts,
        name,
        CONSISTENCY_JSON,
        CONSISTENCY_EVIDENCE,
        report,
        &serde_json::to_vec_pretty(&fact).map_err(|err| ArchiveError::Io(err.to_string()))?,
    )?;
    rebind_consistency(
        &facts.join(CONSISTENCY_JSON),
        name,
        &spec_digest,
        &baseline_digest,
    )
}

/// 重算活树与证据副本；一致才写下准入绑定。不写规格。
pub fn admit(root: &Path, name: &str) -> Result<AdmissionRecord, ArchiveError> {
    let change = resolve_change(root, name)?;
    let (spec_digest, baseline_digest) = live_digests(root, &change, name)?;
    let facts = facts_dir(&change);
    let integration: IntegrationFact = load_required_json(
        &facts.join(INTEGRATION_JSON),
        &facts.join(INTEGRATION_EVIDENCE),
        name,
        "集成接受证据",
    )?;
    let consistency: ConsistencyFact = load_required_json(
        &facts.join(CONSISTENCY_JSON),
        &facts.join(CONSISTENCY_EVIDENCE),
        name,
        "一致性检查报告",
    )?;
    if integration.change_id != name || consistency.change_id != name {
        return Err(ArchiveError::Stale {
            name: name.to_string(),
            field: "change_id",
        });
    }
    check_live("规格树", name, &integration.spec_digest, &spec_digest)?;
    check_live("规格树", name, &consistency.spec_digest, &spec_digest)?;
    check_live(
        "现行规格基线",
        name,
        &integration.baseline_digest,
        &baseline_digest,
    )?;
    check_live(
        "现行规格基线",
        name,
        &consistency.baseline_digest,
        &baseline_digest,
    )?;
    verify_copy(
        &facts.join(INTEGRATION_EVIDENCE),
        &integration.evidence_digest,
        name,
        INTEGRATION_EVIDENCE,
    )?;
    verify_copy(
        &facts.join(CONSISTENCY_EVIDENCE),
        &consistency.report_digest,
        name,
        CONSISTENCY_EVIDENCE,
    )?;
    let record = AdmissionRecord {
        change_id: name.to_string(),
        spec_digest,
        baseline_digest,
        evidence_digest: integration.evidence_digest,
        report_digest: consistency.report_digest,
    };
    let path = facts.join(ADMISSION_JSON);
    let bytes =
        serde_json::to_vec_pretty(&record).map_err(|err| ArchiveError::Io(err.to_string()))?;
    if path.exists() {
        let existing: AdmissionRecord = load_json(&path, name)?;
        if existing == record {
            return Ok(existing);
        }
        if existing.change_id == record.change_id
            && existing.spec_digest == record.spec_digest
            && existing.evidence_digest == record.evidence_digest
            && existing.report_digest == record.report_digest
            && existing.baseline_digest != record.baseline_digest
        {
            replace_file(&path, &bytes)?;
            return Ok(record);
        }
        return Err(ArchiveError::Conflict {
            name: name.to_string(),
            file: ADMISSION_JSON,
        });
    }
    fs::create_dir_all(&facts).map_err(|err| ArchiveError::Io(err.to_string()))?;
    write_new(&path, &bytes, name, ADMISSION_JSON)?;
    Ok(record)
}

fn rebind_integration(
    path: &Path,
    name: &str,
    spec_digest: &str,
    baseline_digest: &str,
) -> Result<IntegrationFact, ArchiveError> {
    let existing: IntegrationFact = load_json(path, name)?;
    if existing.spec_digest == spec_digest && existing.baseline_digest != baseline_digest {
        let updated = IntegrationFact {
            baseline_digest: baseline_digest.to_string(),
            ..existing
        };
        replace_file(
            path,
            &serde_json::to_vec_pretty(&updated)
                .map_err(|err| ArchiveError::Io(err.to_string()))?,
        )?;
        return Ok(updated);
    }
    Ok(existing)
}

fn rebind_consistency(
    path: &Path,
    name: &str,
    spec_digest: &str,
    baseline_digest: &str,
) -> Result<ConsistencyFact, ArchiveError> {
    let existing: ConsistencyFact = load_json(path, name)?;
    if existing.spec_digest == spec_digest && existing.baseline_digest != baseline_digest {
        let updated = ConsistencyFact {
            baseline_digest: baseline_digest.to_string(),
            ..existing
        };
        replace_file(
            path,
            &serde_json::to_vec_pretty(&updated)
                .map_err(|err| ArchiveError::Io(err.to_string()))?,
        )?;
        return Ok(updated);
    }
    Ok(existing)
}

fn persist_pair(
    facts: &Path,
    name: &str,
    json_name: &'static str,
    evidence_name: &'static str,
    evidence: &[u8],
    json_bytes: &[u8],
) -> Result<(), ArchiveError> {
    let json_path = facts.join(json_name);
    let evidence_path = facts.join(evidence_name);
    match (json_path.exists(), evidence_path.exists()) {
        (false, false) => {
            fs::create_dir_all(facts).map_err(|err| ArchiveError::Io(err.to_string()))?;
            write_new(&evidence_path, evidence, name, evidence_name)?;
            write_new(&json_path, json_bytes, name, json_name)?;
            Ok(())
        }
        (true, true) => {
            let copied =
                fs::read(&evidence_path).map_err(|err| ArchiveError::Io(err.to_string()))?;
            if copied == evidence {
                Ok(())
            } else {
                Err(ArchiveError::Conflict {
                    name: name.to_string(),
                    file: json_name,
                })
            }
        }
        _ => Err(ArchiveError::IncompleteFacts {
            name: name.to_string(),
            file: json_name,
        }),
    }
}

fn load_required_json<T>(
    json_path: &Path,
    evidence_path: &Path,
    name: &str,
    missing: &'static str,
) -> Result<T, ArchiveError>
where
    T: for<'de> Deserialize<'de>,
{
    match (json_path.exists(), evidence_path.exists()) {
        (false, false) => Err(ArchiveError::MissingFacts {
            name: name.to_string(),
            missing,
        }),
        (true, true) => load_json(json_path, name),
        _ => Err(ArchiveError::IncompleteFacts {
            name: name.to_string(),
            file: missing,
        }),
    }
}

pub(super) fn load_json<T>(path: &Path, name: &str) -> Result<T, ArchiveError>
where
    T: for<'de> Deserialize<'de>,
{
    let text = fs::read_to_string(path).map_err(|err| ArchiveError::Io(err.to_string()))?;
    serde_json::from_str(&text).map_err(|err| {
        let detail = err.to_string();
        if detail.contains("unknown field") {
            ArchiveError::UnknownField {
                name: name.to_string(),
                detail,
            }
        } else {
            ArchiveError::Io(detail)
        }
    })
}

fn verify_copy(
    path: &Path,
    expected: &str,
    name: &str,
    file: &'static str,
) -> Result<(), ArchiveError> {
    let bytes = fs::read(path).map_err(|err| ArchiveError::Io(err.to_string()))?;
    let actual = format!("sha256:{}", sha256_hex(&bytes));
    if actual == expected {
        Ok(())
    } else {
        Err(ArchiveError::Stale {
            name: name.to_string(),
            field: file,
        })
    }
}

fn check_live(
    field: &'static str,
    name: &str,
    recorded: &str,
    live: &str,
) -> Result<(), ArchiveError> {
    if recorded == live {
        Ok(())
    } else {
        Err(ArchiveError::Stale {
            name: name.to_string(),
            field,
        })
    }
}

fn hash_evidence(bytes: &[u8]) -> Result<String, ArchiveError> {
    if bytes.is_empty() {
        return Err(ArchiveError::EmptyEvidence);
    }
    if bytes.len() > MAX_EVIDENCE_BYTES {
        return Err(ArchiveError::EvidenceTooLarge { size: bytes.len() });
    }
    Ok(format!("sha256:{}", sha256_hex(bytes)))
}

pub(super) fn live_digests(
    root: &Path,
    change: &Path,
    name: &str,
) -> Result<(String, String), ArchiveError> {
    let spec_root = change.join("specs");
    if !spec_root.is_dir() {
        return Err(ArchiveError::MissingSpecs {
            name: name.to_string(),
        });
    }
    let spec_digest = tree_digest(&spec_root)?;
    let baseline_root = root.join("openspec").join("specs");
    if !baseline_root.is_dir() {
        return Err(ArchiveError::MissingBaseline);
    }
    let baseline_digest = tree_digest(&baseline_root)?;
    Ok((spec_digest, baseline_digest))
}

pub(super) fn tree_digest(dir: &Path) -> Result<String, ArchiveError> {
    let mut files = Vec::new();
    collect_files(dir, dir, &mut files)?;
    if files.is_empty() {
        return Err(ArchiveError::MissingSpecs {
            name: dir.display().to_string(),
        });
    }
    files.sort_by(|left, right| left.0.cmp(&right.0));
    let mut buf = Vec::new();
    for (path, content) in &files {
        buf.extend_from_slice(&(path.len() as u64).to_be_bytes());
        buf.extend_from_slice(path.as_bytes());
        buf.extend_from_slice(&(content.len() as u64).to_be_bytes());
        buf.extend_from_slice(content);
    }
    Ok(format!("sha256:{}", sha256_hex(&buf)))
}

pub(super) fn collect_files(
    dir: &Path,
    root: &Path,
    out: &mut Vec<(String, Vec<u8>)>,
) -> Result<(), ArchiveError> {
    let entries = fs::read_dir(dir).map_err(|err| ArchiveError::Io(err.to_string()))?;
    for entry in entries {
        let entry = entry.map_err(|err| ArchiveError::Io(err.to_string()))?;
        let file_type = entry
            .file_type()
            .map_err(|err| ArchiveError::Io(err.to_string()))?;
        if file_type.is_symlink() {
            return Err(ArchiveError::PathEscape {
                name: entry.path().display().to_string(),
            });
        }
        let path = entry.path();
        if file_type.is_dir() {
            collect_files(&path, root, out)?;
        } else if file_type.is_file() {
            let rel = path
                .strip_prefix(root)
                .map_err(|_| ArchiveError::PathEscape {
                    name: path.display().to_string(),
                })?
                .to_string_lossy()
                .replace('\\', "/");
            let bytes = fs::read(&path).map_err(|err| ArchiveError::Io(err.to_string()))?;
            out.push((rel, bytes));
        }
    }
    Ok(())
}

pub(super) fn resolve_openspec(root: &Path) -> Result<PathBuf, ArchiveError> {
    root.join("openspec")
        .canonicalize()
        .map_err(|err| ArchiveError::Io(err.to_string()))
}

pub(super) fn resolve_change(root: &Path, name: &str) -> Result<PathBuf, ArchiveError> {
    if name.is_empty()
        || name == "archive"
        || !name
            .bytes()
            .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == b'-')
    {
        return Err(ArchiveError::PathEscape {
            name: name.to_string(),
        });
    }
    let changes_root = root
        .join("openspec")
        .join("changes")
        .canonicalize()
        .map_err(|err| ArchiveError::Io(err.to_string()))?;
    let path = changes_root.join(name);
    let canonical = path
        .canonicalize()
        .map_err(|_| ArchiveError::MissingChange {
            name: name.to_string(),
        })?;
    if canonical.parent() != Some(changes_root.as_path()) || !canonical.is_dir() {
        return Err(ArchiveError::PathEscape {
            name: name.to_string(),
        });
    }
    Ok(canonical)
}

fn facts_dir(change: &Path) -> PathBuf {
    change.join(FACTS_DIR)
}

pub(super) fn replace_file(path: &Path, bytes: &[u8]) -> Result<(), ArchiveError> {
    let tmp = {
        let mut file_name = path
            .file_name()
            .ok_or_else(|| ArchiveError::Io("目标没有文件名".into()))?
            .to_os_string();
        file_name.push(".part");
        path.with_file_name(file_name)
    };
    fs::write(&tmp, bytes).map_err(|err| ArchiveError::Io(err.to_string()))?;
    if path.exists() {
        fs::remove_file(path).map_err(|err| ArchiveError::Io(err.to_string()))?;
    }
    match fs::rename(&tmp, path) {
        Ok(()) => Ok(()),
        Err(err) => {
            let _ = fs::remove_file(&tmp);
            Err(ArchiveError::Io(err.to_string()))
        }
    }
}

pub(super) fn write_new(
    path: &Path,
    bytes: &[u8],
    name: &str,
    file: &'static str,
) -> Result<(), ArchiveError> {
    let tmp = {
        let mut file_name = path
            .file_name()
            .ok_or_else(|| ArchiveError::Io("目标没有文件名".into()))?
            .to_os_string();
        file_name.push(".part");
        path.with_file_name(file_name)
    };
    fs::write(&tmp, bytes).map_err(|err| ArchiveError::Io(err.to_string()))?;
    match fs::rename(&tmp, path) {
        Ok(()) => Ok(()),
        Err(err) => {
            let _ = fs::remove_file(&tmp);
            if path.exists() {
                Err(ArchiveError::Conflict {
                    name: name.to_string(),
                    file,
                })
            } else {
                Err(ArchiveError::Io(err.to_string()))
            }
        }
    }
}

#[cfg(test)]
pub(super) struct TestWorkspace {
    path: PathBuf,
}

#[cfg(test)]
impl TestWorkspace {
    pub(super) fn path(&self) -> &Path {
        &self.path
    }

    pub(super) fn openspec_only() -> Self {
        Self::with("bod-archive-lock", |path| {
            fs::create_dir_all(path.join("openspec/specs/existing")).unwrap();
            fs::write(
                path.join("openspec/specs/existing/spec.md"),
                "# Baseline\n\n### Requirement: 已归档\n",
            )
            .unwrap();
        })
    }

    pub(super) fn added_capability() -> Self {
        Self::with("bod-archive-stage", |path| {
            fs::create_dir_all(path.join("openspec/changes/demo/specs/added")).unwrap();
            fs::create_dir_all(path.join("openspec/specs/existing")).unwrap();
            fs::write(
                path.join("openspec/changes/demo/specs/added/spec.md"),
                "# Spec\n\n### Requirement: 新增能力\n",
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
        })
    }

    pub(super) fn two_added_capabilities() -> Self {
        Self::with("bod-archive-commit", |path| {
            for (name, title) in [("one", "能力一"), ("two", "能力二")] {
                fs::create_dir_all(path.join(format!("openspec/changes/{name}/specs/{name}")))
                    .unwrap();
                fs::write(
                    path.join(format!("openspec/changes/{name}/specs/{name}/spec.md")),
                    format!("# Spec\n\n### Requirement: {title}\n"),
                )
                .unwrap();
                fs::write(
                    path.join(format!("openspec/changes/{name}/tasks.md")),
                    "- [ ] 1.1 未完成\n",
                )
                .unwrap();
            }
            fs::create_dir_all(path.join("openspec/specs/existing")).unwrap();
            fs::write(
                path.join("openspec/specs/existing/spec.md"),
                "# Baseline\n\n### Requirement: 已归档\n",
            )
            .unwrap();
        })
    }

    fn with(prefix: &str, fill: impl FnOnce(&Path)) -> Self {
        static NEXT: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
        let path = std::env::temp_dir().join(format!(
            "{prefix}-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed)
        ));
        fs::create_dir_all(path.join("openspec/changes")).unwrap();
        fill(&path);
        Self { path }
    }
}

#[cfg(test)]
impl Drop for TestWorkspace {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.path);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicU64, Ordering};

    static NEXT: AtomicU64 = AtomicU64::new(0);

    struct TempRoot(PathBuf);

    impl TempRoot {
        fn new() -> Self {
            let path = std::env::temp_dir().join(format!(
                "bod-archive-admit-{}-{}",
                std::process::id(),
                NEXT.fetch_add(1, Ordering::Relaxed)
            ));
            fs::create_dir_all(path.join("openspec/changes/demo/specs/cap")).unwrap();
            fs::create_dir_all(path.join("openspec/specs/cap")).unwrap();
            fs::write(
                path.join("openspec/changes/demo/specs/cap/spec.md"),
                "# Spec\n\n### Requirement: 样本\n",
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
            Self(path)
        }

        fn path(&self) -> &Path {
            &self.0
        }
    }

    impl Drop for TempRoot {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    fn record_both(root: &Path) {
        record_integration(root, "demo", b"integration-ok").unwrap();
        record_consistency(root, "demo", b"consistency-ok").unwrap();
    }

    #[test]
    fn admit_refuses_without_persisted_evidence() {
        let root = TempRoot::new();
        let err = admit(root.path(), "demo").unwrap_err();
        assert_eq!(err.as_code(), "BOD_ARCHIVE_MISSING_FACTS");
        record_integration(root.path(), "demo", b"integration-ok").unwrap();
        let err = admit(root.path(), "demo").unwrap_err();
        assert_eq!(err.as_code(), "BOD_ARCHIVE_MISSING_FACTS");
        assert!(
            !root
                .path()
                .join("openspec/changes/demo/archive-facts/admission.json")
                .exists()
        );
    }

    #[test]
    fn admit_refuses_when_spec_or_baseline_digest_moved() {
        let root = TempRoot::new();
        record_both(root.path());
        fs::write(
            root.path().join("openspec/changes/demo/specs/cap/spec.md"),
            "# Spec\n\n### Requirement: 已改写\n",
        )
        .unwrap();
        let err = admit(root.path(), "demo").unwrap_err();
        assert_eq!(err.as_code(), "BOD_ARCHIVE_STALE");
        assert!(
            !root
                .path()
                .join("openspec/changes/demo/archive-facts/admission.json")
                .exists()
        );

        let root = TempRoot::new();
        record_both(root.path());
        fs::write(
            root.path().join("openspec/specs/cap/spec.md"),
            "# Baseline\n\n### Requirement: 基线已前进\n",
        )
        .unwrap();
        let err = admit(root.path(), "demo").unwrap_err();
        assert_eq!(err.as_code(), "BOD_ARCHIVE_STALE");
        assert!(
            !root
                .path()
                .join("openspec/changes/demo/archive-facts/admission.json")
                .exists()
        );
    }

    #[test]
    fn admit_binds_digests_once_and_replays() {
        let root = TempRoot::new();
        record_both(root.path());
        let first = admit(root.path(), "demo").unwrap();
        assert!(first.admitted());
        assert!(!first.executed());
        assert!(first.spec_digest.starts_with("sha256:"));
        assert!(first.baseline_digest.starts_with("sha256:"));
        assert_ne!(first.spec_digest, first.baseline_digest);
        let again = admit(root.path(), "demo").unwrap();
        assert_eq!(first, again);
        let text = fs::read_to_string(
            root.path()
                .join("openspec/changes/demo/archive-facts/admission.json"),
        )
        .unwrap();
        assert!(!text.contains("passed"));
        assert!(!text.contains("executed"));
        assert!(!text.contains("admitted"));
        assert!(!root.path().join("openspec/specs/cap/spec.md.bak").exists());
        let baseline = fs::read_to_string(root.path().join("openspec/specs/cap/spec.md")).unwrap();
        assert!(baseline.contains("已归档"));
    }

    #[test]
    fn admit_refuses_path_escape() {
        let root = TempRoot::new();
        for name in [
            "../demo",
            "demo/../demo",
            "Demo",
            "demo/spec",
            "",
            "archive",
        ] {
            let err = admit(root.path(), name).unwrap_err();
            assert_eq!(err.as_code(), "BOD_ARCHIVE_PATH_ESCAPE", "{name}: {err}");
        }
        let err = record_integration(root.path(), "../demo", b"x").unwrap_err();
        assert_eq!(err.as_code(), "BOD_ARCHIVE_PATH_ESCAPE");
    }

    #[test]
    fn recorded_facts_have_no_passed_field() {
        let root = TempRoot::new();
        record_both(root.path());
        let facts = root.path().join("openspec/changes/demo/archive-facts");
        for name in [INTEGRATION_JSON, CONSISTENCY_JSON] {
            let value: serde_json::Value =
                serde_json::from_str(&fs::read_to_string(facts.join(name)).unwrap()).unwrap();
            let object = value.as_object().unwrap();
            assert!(!object.contains_key("passed"), "{name} 不得有 passed");
            assert!(!object.contains_key("executed"));
        }
        let mut injected: serde_json::Value =
            serde_json::from_str(&fs::read_to_string(facts.join(INTEGRATION_JSON)).unwrap())
                .unwrap();
        injected
            .as_object_mut()
            .unwrap()
            .insert("passed".into(), serde_json::json!(true));
        fs::write(
            facts.join(INTEGRATION_JSON),
            serde_json::to_vec_pretty(&injected).unwrap(),
        )
        .unwrap();
        let err = admit(root.path(), "demo").unwrap_err();
        assert_eq!(err.as_code(), "BOD_ARCHIVE_UNKNOWN_FIELD");
        assert!(!facts.join(ADMISSION_JSON).exists());
    }

    #[test]
    fn empty_evidence_is_refused() {
        let root = TempRoot::new();
        assert_eq!(
            record_integration(root.path(), "demo", b"")
                .unwrap_err()
                .as_code(),
            "BOD_ARCHIVE_EMPTY_EVIDENCE"
        );
    }

    #[test]
    fn different_evidence_does_not_overwrite() {
        let root = TempRoot::new();
        record_integration(root.path(), "demo", b"first").unwrap();
        let err = record_integration(root.path(), "demo", b"second").unwrap_err();
        assert_eq!(err.as_code(), "BOD_ARCHIVE_CONFLICT");
        let copied = fs::read(
            root.path()
                .join("openspec/changes/demo/archive-facts/integration.evidence"),
        )
        .unwrap();
        assert_eq!(copied, b"first");
    }

    #[test]
    fn identical_evidence_replays_without_rewriting_spec_binding() {
        let root = TempRoot::new();
        let first = record_integration(root.path(), "demo", b"same").unwrap();
        fs::write(
            root.path().join("openspec/changes/demo/specs/cap/spec.md"),
            "# Spec\n\n### Requirement: 改过\n",
        )
        .unwrap();
        let again = record_integration(root.path(), "demo", b"same").unwrap();
        assert_eq!(first, again);
        record_consistency(root.path(), "demo", b"report").unwrap();
        assert_eq!(
            admit(root.path(), "demo").unwrap_err().as_code(),
            "BOD_ARCHIVE_STALE"
        );
    }

    #[test]
    fn identical_evidence_rebinds_when_only_baseline_moved() {
        let root = TempRoot::new();
        let first = record_integration(root.path(), "demo", b"same").unwrap();
        fs::write(
            root.path().join("openspec/specs/cap/spec.md"),
            "# Baseline\n\n### Requirement: 前一归档已落地\n",
        )
        .unwrap();
        let again = record_integration(root.path(), "demo", b"same").unwrap();
        assert_eq!(again.spec_digest, first.spec_digest);
        assert_ne!(again.baseline_digest, first.baseline_digest);
        record_consistency(root.path(), "demo", b"report").unwrap();
        let admitted = admit(root.path(), "demo").unwrap();
        assert_eq!(admitted.baseline_digest, again.baseline_digest);
        let once_more = admit(root.path(), "demo").unwrap();
        fs::write(
            root.path().join("openspec/specs/cap/spec.md"),
            "# Baseline\n\n### Requirement: 又前进\n",
        )
        .unwrap();
        record_integration(root.path(), "demo", b"same").unwrap();
        record_consistency(root.path(), "demo", b"report").unwrap();
        let rebound = admit(root.path(), "demo").unwrap();
        assert_eq!(rebound.spec_digest, once_more.spec_digest);
        assert_ne!(rebound.baseline_digest, once_more.baseline_digest);
    }
}
