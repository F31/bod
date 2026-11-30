//! P1 切片 4.4：本地验证报告绑定与交付备份核验（G-6/G-9）。
//!
//! 权威语义：`direct-delivery` 的「本地验证与备份」——退出码 0 或 Agent 自述通过
//! **不是**接受证据；报告必须记录被测 commit、规则版本、环境、执行者与时间，
//! 且备份缺少 WAL/CAS 引用不得标可恢复。
//!
//! 本模块不重复实现 P0 的验证状态机与备份快照：它负责
//! 1) 真实执行本地命令并把正文（含每条命令的输出摘要）落 CAS；
//! 2) 从宿主验证记录反查 CAS 正文，核验报告 ↔ 正文 ↔ 候选一致；
//! 3) 在 P0 `verify_backup` 之外补交付级 CAS 引用覆盖检查，缺一项即不可恢复。

use crate::cas::{CasError, CasObject, CasStore};
use crate::coding_integration::{
    CodingIntegrationError, DeliveryCandidate, LocalVerificationReport, resolve_head,
};
use crate::domain::DomainId;
use crate::domain::artifact::Digest;
use crate::domain::sha256_hex;
use crate::migration_safety::verify_backup;
use crate::recovery_models::BackupRecord;
use crate::store::{SqliteStore, StoreError};
use std::fmt;
use std::io::Read;
use std::path::Path;
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, mpsc};
use std::thread;
use std::time::{Duration, Instant};

/// 报告正文格式版本；格式变化必须换版本，避免旧正文被按新规则解释。
pub const REPORT_BODY_VERSION: &str = "bod.local-verification/3";
pub const REPORT_MIME: &str = "application/vnd.bod.local-verification+text";
/// 单个输出流的最大可摘要字节数；超出时不生成验证报告。
const MAX_CHECK_OUTPUT_BYTES: usize = 1024 * 1024;
const MAX_OUTPUT_READER_GROUPS: usize = 64;
const OUTPUT_DRAIN_GRACE: Duration = Duration::from_secs(1);
static OUTPUT_READER_GROUPS: AtomicUsize = AtomicUsize::new(0);

struct OutputReaderPermit;

impl OutputReaderPermit {
    fn acquire() -> Option<Arc<Self>> {
        OUTPUT_READER_GROUPS
            .fetch_update(Ordering::AcqRel, Ordering::Acquire, |count| {
                (count < MAX_OUTPUT_READER_GROUPS).then_some(count + 1)
            })
            .ok()?;
        Some(Arc::new(Self))
    }
}

impl Drop for OutputReaderPermit {
    fn drop(&mut self) {
        OUTPUT_READER_GROUPS.fetch_sub(1, Ordering::AcqRel);
    }
}

// ---------------------------------------------------------------------------
// 错误
// ---------------------------------------------------------------------------

#[derive(Debug)]
pub enum VerificationExecutionError {
    EmptyChecks,
    EmptyCompany,
    EmptyProject,
    Git(CodingIntegrationError),
    Io(std::io::Error),
    Cas(CasError),
    Store(StoreError),
    Timeout { label: String, timeout_ms: u64 },
    HeadChanged { before: String, after: String },
    WorkspaceInspectionFailed,
    RepositoryIdentityUnavailable,
    RepositoryChanged,
    OutputTooLarge { label: String, stream: &'static str },
    OutputReadFailed { label: String, stream: &'static str },
    OutputDrainTimeout { label: String },
    OutputReadersBusy,
}

impl fmt::Display for VerificationExecutionError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::EmptyChecks => write!(f, "没有实际验证项"),
            Self::EmptyCompany => write!(f, "未指定执行公司"),
            Self::EmptyProject => write!(f, "未指定执行项目"),
            Self::Git(err) => write!(f, "仓库提交解析失败：{err}"),
            Self::Io(err) => write!(f, "本地验证 IO 失败：{err}"),
            Self::Cas(err) => write!(f, "验证报告 CAS 写入失败：{err}"),
            Self::Store(err) => write!(f, "宿主存储失败：{err}"),
            Self::Timeout { label, timeout_ms } => {
                write!(f, "验证项 {label} 超过 {timeout_ms}ms 未完成")
            }
            Self::HeadChanged { before, after } => write!(
                f,
                "验证期间 HEAD 发生变化（{before} → {after}），不能生成绑定原提交的报告"
            ),
            Self::WorkspaceInspectionFailed => write!(f, "无法检查工作区状态，不能生成验证报告"),
            Self::RepositoryIdentityUnavailable => write!(f, "无法确定验证仓库的 Git 公共目录"),
            Self::RepositoryChanged => write!(f, "验证期间仓库公共目录变化，不能生成报告"),
            Self::OutputTooLarge { label, stream } => {
                write!(f, "验证项 {label} 的 {stream} 超过输出上限，不能生成报告")
            }
            Self::OutputReadFailed { label, stream } => {
                write!(f, "验证项 {label} 的 {stream} 读取失败，不能生成报告")
            }
            Self::OutputDrainTimeout { label } => {
                write!(f, "验证项 {label} 的输出管道未在期限内关闭，不能生成报告")
            }
            Self::OutputReadersBusy => write!(f, "验证输出读取资源已耗尽，不能启动验证"),
        }
    }
}

impl From<CodingIntegrationError> for VerificationExecutionError {
    fn from(err: CodingIntegrationError) -> Self {
        Self::Git(err)
    }
}

impl From<std::io::Error> for VerificationExecutionError {
    fn from(err: std::io::Error) -> Self {
        Self::Io(err)
    }
}

impl From<CasError> for VerificationExecutionError {
    fn from(err: CasError) -> Self {
        Self::Cas(err)
    }
}

impl From<StoreError> for VerificationExecutionError {
    fn from(err: StoreError) -> Self {
        Self::Store(err)
    }
}

#[derive(Debug)]
pub enum EvidenceError {
    NoVerification,
    NotVerified(String),
    MissingCasRef,
    MissingDigestRef,
    InvalidCasRef,
    CasRead(CasError),
    BodyDigestMismatch { expected: String, actual: String },
    BodyDoesNotMatchReport,
    Store(StoreError),
}

impl fmt::Display for EvidenceError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::NoVerification => write!(f, "没有可核验的验证记录"),
            Self::NotVerified(state) => write!(f, "验证状态不是 Verified：{state}"),
            Self::MissingCasRef => write!(f, "验证记录缺少报告 CAS 引用"),
            Self::MissingDigestRef => write!(f, "验证记录缺少报告摘要引用"),
            Self::InvalidCasRef => write!(f, "验证记录的报告 CAS 引用不是有效的 SHA-256 摘要"),
            Self::CasRead(err) => write!(f, "报告正文读取失败：{err}"),
            Self::BodyDigestMismatch { expected, actual } => {
                write!(f, "报告正文摘要不匹配：期望 {expected}，实际 {actual}")
            }
            Self::BodyDoesNotMatchReport => write!(f, "报告正文与摘要字段不一致"),
            Self::Store(err) => write!(f, "宿主存储失败：{err}"),
        }
    }
}

impl From<StoreError> for EvidenceError {
    fn from(err: StoreError) -> Self {
        Self::Store(err)
    }
}

// ---------------------------------------------------------------------------
// 执行与报告
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct VerificationCheckSpec {
    /// 展示用稳定标签，不参与权限判断。
    pub label: String,
    /// argv[0] 是可执行程序，其余为参数；不使用 shell 字符串拼接。
    pub argv: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ExecutedCheck {
    pub label: String,
    pub argv: Vec<String>,
    pub exit_code: i32,
    pub stdout_sha256: String,
    pub stderr_sha256: String,
    pub timed_out: bool,
}

impl ExecutedCheck {
    pub(crate) fn canonical(&self) -> String {
        format!(
            "{}|argv={}|exit={}|stdout={}|stderr={}|timeout={}",
            self.label,
            self.argv.join("\u{1f}"),
            self.exit_code,
            self.stdout_sha256,
            self.stderr_sha256,
            self.timed_out
        )
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ExecutionReceipt {
    company_id: String,
    project_id: String,
    repository_common_dir: std::path::PathBuf,
    report_digest: Digest,
    cas_digest: Digest,
}

impl ExecutionReceipt {
    /// 仅检查回执携带的公司标识，不代替主体授权。
    pub fn matches_company(&self, company_id: &str) -> bool {
        self.company_id == company_id
    }
    /// 仅核对执行时登记的项目标识，不代替项目授权。
    pub fn matches_project(&self, project_id: &str) -> bool {
        self.project_id == project_id
    }
    pub(crate) fn matches_repository(&self, common_dir: &Path) -> bool {
        self.repository_common_dir == common_dir
    }
    /// 只证明回执对应此进程的执行结果；不证明执行环境隔离或主体授权。
    pub fn matches_report(&self, report: &LocalVerificationReport) -> bool {
        let Ok(rebuilt) = LocalVerificationReport::new(
            report.commit.clone(),
            report.rules_revision.clone(),
            report.environment.clone(),
            report.actor.clone(),
            report.checks.clone(),
            report.passed,
            report.observed_at_ms,
        ) else {
            return false;
        };
        rebuilt.digest == report.digest
            && rebuilt.report_id == report.report_id
            && report.digest == self.report_digest
            && report
                .evidence_refs
                .iter()
                .any(|value| value == &format!("cas:{}", self.cas_digest.value))
            && report
                .evidence_refs
                .iter()
                .any(|value| value == &format!("sha256:{}", self.report_digest.value))
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ExecutedVerification {
    pub report: LocalVerificationReport,
    pub commit: String,
    pub checks: Vec<ExecutedCheck>,
    pub body: Vec<u8>,
    pub cas_object: CasObject,
    receipt: ExecutionReceipt,
}

impl ExecutedVerification {
    pub fn receipt(&self) -> &ExecutionReceipt {
        &self.receipt
    }
    /// 供验证记录与备份核验使用：`cas:<digest>` + `sha256:<报告摘要>`。
    pub fn evidence_refs(&self) -> Vec<String> {
        vec![
            format!("cas:{}", self.cas_object.digest.value),
            format!("sha256:{}", self.report.digest.value),
        ]
    }

    pub fn cas_digest(&self) -> &Digest {
        &self.cas_object.digest
    }
}

/// 真实执行命令、落盘报告正文、生成绑定报告。
///
/// 每一项都有超时上限；超时会杀掉进程并标记 `timed_out`，不会把"没跑完"当成通过。
#[allow(clippy::too_many_arguments)]
pub fn execute_verification(
    repo: &Path,
    company_id: &str,
    project_id: &str,
    checks: &[VerificationCheckSpec],
    rules_revision: &DomainId,
    environment: &DomainId,
    actor: &DomainId,
    timeout_ms: u64,
    now_ms: i64,
    cas: &CasStore,
) -> Result<ExecutedVerification, VerificationExecutionError> {
    if company_id.trim().is_empty() {
        return Err(VerificationExecutionError::EmptyCompany);
    }
    if project_id.trim().is_empty() {
        return Err(VerificationExecutionError::EmptyProject);
    }
    if checks.is_empty() {
        return Err(VerificationExecutionError::EmptyChecks);
    }
    let repository_common_dir = crate::merge_queue::git_common_directory(repo)
        .ok_or(VerificationExecutionError::RepositoryIdentityUnavailable)?;
    let commit = resolve_head(repo)?.to_ascii_lowercase();
    let mut clean_checkpoints = workspace_is_clean(repo)?;
    let mut executed = Vec::with_capacity(checks.len());
    for spec in checks {
        let check = run_check(spec, repo, timeout_ms)?;
        if crate::merge_queue::git_common_directory(repo).as_ref() != Some(&repository_common_dir) {
            return Err(VerificationExecutionError::RepositoryChanged);
        }
        let after = resolve_head(repo)?.to_ascii_lowercase();
        if after != commit {
            return Err(VerificationExecutionError::HeadChanged {
                before: commit,
                after,
            });
        }
        clean_checkpoints &= workspace_is_clean(repo)?;
        executed.push(check);
    }
    let canonical_checks: Vec<String> = executed.iter().map(ExecutedCheck::canonical).collect();
    let body = format!(
        "{REPORT_BODY_VERSION}\ncommit:{commit}\nrules:{}\nenvironment:{}\nactor:{}\nclean-checkpoints:{clean_checkpoints}\nchecks:{}\n{}\nat:{now_ms}\n",
        rules_revision.as_str(),
        environment.as_str(),
        actor.as_str(),
        canonical_checks.len(),
        canonical_checks.join("\n")
    )
    .into_bytes();
    let cas_object = cas.stage(&body, REPORT_MIME)?;
    let passed = clean_checkpoints
        && executed
            .iter()
            .all(|check| check.exit_code == 0 && !check.timed_out);
    let mut report = LocalVerificationReport::new(
        commit.clone(),
        rules_revision.clone(),
        environment.clone(),
        actor.clone(),
        canonical_checks,
        passed,
        now_ms,
    )?;
    report.evidence_refs = vec![
        format!("cas:{}", cas_object.digest.value),
        format!("sha256:{}", report.digest.value),
    ];
    let receipt = ExecutionReceipt {
        company_id: company_id.to_string(),
        project_id: project_id.to_string(),
        repository_common_dir,
        report_digest: report.digest.clone(),
        cas_digest: cas_object.digest.clone(),
    };
    report.execution_receipt = Some(receipt.clone());
    Ok(ExecutedVerification {
        report,
        commit,
        checks: executed,
        body,
        cas_object,
        receipt,
    })
}

/// 只检查 Git 可见的跟踪与未忽略文件；不能证明命令期间没有瞬时修改。
fn workspace_is_clean(repo: &Path) -> Result<bool, VerificationExecutionError> {
    let output = crate::merge_queue::scoped_git(repo)
        .env("GIT_OPTIONAL_LOCKS", "0")
        .env("GIT_TERMINAL_PROMPT", "0")
        .args([
            "-c",
            "core.fsmonitor=false",
            "status",
            "--porcelain=v1",
            "--untracked-files=all",
            "--ignore-submodules=none",
        ])
        .output()
        .map_err(|_| VerificationExecutionError::WorkspaceInspectionFailed)?;
    if !output.status.success() {
        return Err(VerificationExecutionError::WorkspaceInspectionFailed);
    }
    Ok(output.stdout.is_empty())
}

pub(crate) fn run_check(
    spec: &VerificationCheckSpec,
    cwd: &Path,
    timeout_ms: u64,
) -> Result<ExecutedCheck, VerificationExecutionError> {
    let (program, args) = spec
        .argv
        .split_first()
        .ok_or(VerificationExecutionError::EmptyChecks)?;
    let permit =
        OutputReaderPermit::acquire().ok_or(VerificationExecutionError::OutputReadersBusy)?;
    let deadline = Instant::now()
        .checked_add(Duration::from_millis(timeout_ms))
        .and_then(|at| at.checked_add(OUTPUT_DRAIN_GRACE))
        .ok_or_else(|| VerificationExecutionError::Timeout {
            label: spec.label.clone(),
            timeout_ms,
        })?;
    let process_deadline = deadline - OUTPUT_DRAIN_GRACE;
    let mut command = Command::new(program);
    crate::merge_queue::clear_git_repository_environment(&mut command);
    let mut child = command
        .args(args)
        .current_dir(cwd)
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()?;
    let stdout_pipe = child.stdout.take().expect("stdout is piped");
    let stderr_pipe = child.stderr.take().expect("stderr is piped");
    let (sender, receiver) = mpsc::channel();
    let stdout_sender = sender.clone();
    let stdout_permit = Arc::clone(&permit);
    thread::spawn(move || {
        let _permit = stdout_permit;
        let mut pipe = stdout_pipe;
        let _ = stdout_sender.send(("stdout", read_check_output(&mut pipe)));
    });
    thread::spawn(move || {
        let _permit = permit;
        let mut pipe = stderr_pipe;
        let _ = sender.send(("stderr", read_check_output(&mut pipe)));
    });
    let mut timed_out = false;
    let status = loop {
        if let Some(status) = child.try_wait()? {
            break status;
        }
        if Instant::now() >= process_deadline {
            child.kill()?;
            timed_out = true;
            break child.wait()?;
        }
        thread::sleep(Duration::from_millis(10));
    };
    let mut stdout = None;
    let mut stderr = None;
    for _ in 0..2 {
        let (stream, result) = receiver
            .recv_timeout(deadline.saturating_duration_since(Instant::now()))
            .map_err(|_| VerificationExecutionError::OutputDrainTimeout {
                label: spec.label.clone(),
            })?;
        let bytes = result.map_err(|_| VerificationExecutionError::OutputReadFailed {
            label: spec.label.clone(),
            stream,
        })?;
        if bytes.len() > MAX_CHECK_OUTPUT_BYTES {
            return Err(VerificationExecutionError::OutputTooLarge {
                label: spec.label.clone(),
                stream,
            });
        }
        match stream {
            "stdout" => stdout = Some(bytes),
            "stderr" => stderr = Some(bytes),
            _ => unreachable!(),
        }
    }
    let stdout = stdout.expect("stdout reader sends exactly once");
    let stderr = stderr.expect("stderr reader sends exactly once");
    Ok(ExecutedCheck {
        label: spec.label.clone(),
        argv: spec.argv.clone(),
        exit_code: status.code().unwrap_or(1),
        stdout_sha256: sha256_hex(&stdout),
        stderr_sha256: sha256_hex(&stderr),
        timed_out,
    })
}

fn read_check_output(reader: &mut impl Read) -> std::io::Result<Vec<u8>> {
    let mut bytes = Vec::new();
    reader
        .take((MAX_CHECK_OUTPUT_BYTES + 1) as u64)
        .read_to_end(&mut bytes)?;
    Ok(bytes)
}

// ---------------------------------------------------------------------------
// 证据核验
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EvidenceVerification {
    pub report_id: DomainId,
    pub commit: String,
    pub cas_ref: String,
    pub body_bytes: usize,
    pub checks: usize,
}

/// 从宿主验证记录反查报告正文：正文必须存在、摘要一致、字段与报告逐项对应。
pub fn verify_report_evidence(
    store: &mut SqliteStore,
    cas: &CasStore,
    candidate: &DeliveryCandidate,
    report: &LocalVerificationReport,
) -> Result<EvidenceVerification, EvidenceError> {
    let record = store
        .transaction()?
        .latest_verification_for_company(
            candidate.company_id.as_str(),
            candidate.revision_id.as_str(),
        )?
        .ok_or(EvidenceError::NoVerification)?;
    if record.state != crate::domain::artifact::VerificationState::Verified {
        return Err(EvidenceError::NotVerified(
            record.state.as_str().to_string(),
        ));
    }
    if record.actor != report.actor
        || record.verification_rules != report.rules_revision
        || record.environment != report.environment
    {
        return Err(EvidenceError::BodyDoesNotMatchReport);
    }
    let validated = validate_report_content(cas, candidate, report)?;
    if !record
        .evidence_refs
        .iter()
        .any(|item| item == &validated.cas_ref)
    {
        return Err(EvidenceError::MissingCasRef);
    }
    let expected_digest = format!("sha256:{}", report.digest.value);
    if !record
        .evidence_refs
        .iter()
        .any(|item| item == &expected_digest)
    {
        return Err(EvidenceError::MissingDigestRef);
    }
    Ok(validated)
}

/// 检查候选、报告与 CAS 内容，不要求已有 Verified 记录。
/// 内容一致性不能证明命令确实执行；尚须可信执行来源与授权。
pub fn validate_report_content(
    cas: &CasStore,
    candidate: &DeliveryCandidate,
    report: &LocalVerificationReport,
) -> Result<EvidenceVerification, EvidenceError> {
    let rebuilt = LocalVerificationReport::new(
        report.commit.clone(),
        report.rules_revision.clone(),
        report.environment.clone(),
        report.actor.clone(),
        report.checks.clone(),
        report.passed,
        report.observed_at_ms,
    )
    .map_err(|_| EvidenceError::BodyDoesNotMatchReport)?;
    if rebuilt.digest != report.digest
        || rebuilt.report_id != report.report_id
        || !report.passed
        || !report.matches(
            candidate,
            &candidate.binding.verification_rules,
            &candidate.binding.target_environment,
        )
    {
        return Err(EvidenceError::BodyDoesNotMatchReport);
    }
    let cas_value = report
        .evidence_refs
        .iter()
        .find_map(|item| item.strip_prefix("cas:"))
        .ok_or(EvidenceError::MissingCasRef)?;
    let cas_prefix = format!("cas:{cas_value}");
    let expected_digest = format!("sha256:{}", report.digest.value);
    if !report
        .evidence_refs
        .iter()
        .any(|item| item == &expected_digest)
    {
        return Err(EvidenceError::MissingDigestRef);
    }
    let digest =
        Digest::parse(&format!("sha256:{cas_value}")).ok_or(EvidenceError::InvalidCasRef)?;
    let bytes = match cas.read(&digest) {
        Ok(bytes) => bytes,
        Err(err) => return Err(EvidenceError::CasRead(err)),
    };
    let actual = Digest::of_bytes(&bytes);
    if actual != digest {
        return Err(EvidenceError::BodyDigestMismatch {
            expected: digest.as_string(),
            actual: actual.as_string(),
        });
    }
    let text = std::str::from_utf8(&bytes).map_err(|_| EvidenceError::BodyDoesNotMatchReport)?;
    if !report_body_matches(text, report) {
        return Err(EvidenceError::BodyDoesNotMatchReport);
    }
    Ok(EvidenceVerification {
        report_id: report.report_id.clone(),
        commit: report.commit.clone(),
        cas_ref: cas_prefix,
        body_bytes: bytes.len(),
        checks: report.checks.len(),
    })
}

/// v2 为历史格式；v3 的通过报告还必须在全部检查点观察到干净状态。
fn report_body_matches(body: &str, report: &LocalVerificationReport) -> bool {
    let mut lines = body.split('\n');
    let version = match lines.next() {
        Some("bod.local-verification/2") => 2,
        Some("bod.local-verification/3") => 3,
        _ => return false,
    };
    if lines.next() != Some(format!("commit:{}", report.commit).as_str())
        || lines.next() != Some(format!("rules:{}", report.rules_revision.as_str()).as_str())
        || lines.next() != Some(format!("environment:{}", report.environment.as_str()).as_str())
        || lines.next() != Some(format!("actor:{}", report.actor.as_str()).as_str())
    {
        return false;
    }
    if version == 3 && lines.next() != Some("clean-checkpoints:true") {
        return false;
    }
    let Some(count_text) = lines.next().and_then(|line| line.strip_prefix("checks:")) else {
        return false;
    };
    let Ok(count) = count_text.parse::<usize>() else {
        return false;
    };
    if count == 0 || count_text != count.to_string() || count > body.len() {
        return false;
    }
    let mut checks = Vec::with_capacity(count);
    for _ in 0..count {
        let Some(check) = lines.next() else {
            return false;
        };
        if !passed_check_is_well_formed(check) {
            return false;
        }
        checks.push(check.to_owned());
    }
    checks.sort();
    checks.dedup();
    if checks != report.checks {
        return false;
    }
    lines.next() == Some(format!("at:{}", report.observed_at_ms).as_str())
        && lines.next() == Some("")
        && lines.next().is_none()
}

/// 从右向左解析固定尾部，避免命令参数中的竖线被误当作状态字段。
fn passed_check_is_well_formed(check: &str) -> bool {
    let Some((prefix, timeout)) = check.rsplit_once("|timeout=") else {
        return false;
    };
    let Some((prefix, stderr)) = prefix.rsplit_once("|stderr=") else {
        return false;
    };
    let Some((prefix, stdout)) = prefix.rsplit_once("|stdout=") else {
        return false;
    };
    let Some((prefix, exit)) = prefix.rsplit_once("|exit=") else {
        return false;
    };
    let Some((label, argv)) = prefix.split_once("|argv=") else {
        return false;
    };
    let valid_digest = |s: &str| {
        s.len() == 64
            && s.bytes()
                .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
    };
    !label.trim().is_empty()
        && !argv
            .split('\u{1f}')
            .next()
            .unwrap_or_default()
            .trim()
            .is_empty()
        && timeout == "false"
        && exit == "0"
        && valid_digest(stdout)
        && valid_digest(stderr)
}

// ---------------------------------------------------------------------------
// 备份可恢复性（G-6 的交付级补强）
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BackupVerification {
    pub backup_id: String,
    pub recoverable: bool,
    pub problems: Vec<String>,
}

/// P0 `verify_backup` 只检查快照自身；这里再核对交付报告引用的 CAS 对象确实在场。
/// 任一引用缺失、快照缺 WAL 或摘要被改，均不得标可恢复。
pub fn verify_backup_for_delivery(
    record: &BackupRecord,
    cas: &CasStore,
    expected_digests: &[Digest],
) -> BackupVerification {
    let mut problems = verify_backup(record);
    if record.status != crate::recovery_models::BackupStatus::Verified {
        problems.push("备份记录本身不是 verified，不得声称可恢复".to_string());
    }
    for digest in expected_digests {
        if !cas.contains(digest) {
            problems.push(format!("交付证据 CAS 引用缺失：{}", digest.as_string()));
        }
    }
    if record.cas_object_count < expected_digests.len() as i64 {
        problems.push(format!(
            "备份记录的 CAS 对象数 {} 少于交付证据引用数 {}",
            record.cas_object_count,
            expected_digests.len()
        ));
    }
    let recoverable = problems.is_empty() && record.wal_included && record.status.is_recoverable();
    BackupVerification {
        backup_id: record.backup_id.clone(),
        recoverable,
        problems,
    }
}

/// 备份核验使用的交付证据摘要列表；正文已在 [`execute_verification`] 中落 CAS。
pub fn expected_report_digests(executed: &ExecutedVerification) -> Vec<Digest> {
    vec![executed.cas_object.digest.clone()]
}

// ---------------------------------------------------------------------------
// 测试
// ---------------------------------------------------------------------------

#[cfg(test)]
mod tests {
    use super::*;
    use crate::artifact_acceptance::current_acceptance;
    use crate::coding_integration::{
        DeliveryAcceptance, DeliveryBaseline, accept_delivery, record_local_verification,
        register_git_candidate,
    };
    use crate::config::BodConfig;
    use crate::domain::artifact::AcceptancePolicy;
    use crate::migration_safety::{BackupInput, create_backup};
    use crate::recovery_models::BackupStatus;
    use std::fs;
    use std::path::PathBuf;
    use std::process::Command as StdCommand;
    use std::sync::atomic::{AtomicU64, Ordering};

    const COMPANY: &str = "company-verification";
    const NOW: i64 = 1_763_800_000_000;
    static FIXTURE_SEQUENCE: AtomicU64 = AtomicU64::new(0);

    struct Fixture {
        _root: PathBuf,
        repo: PathBuf,
        db: PathBuf,
        cas_root: PathBuf,
        backups: PathBuf,
    }

    impl Fixture {
        fn new() -> Self {
            let seq = FIXTURE_SEQUENCE.fetch_add(1, Ordering::Relaxed);
            let root =
                std::env::temp_dir().join(format!("bod-verification-{}-{seq}", std::process::id()));
            let repo = root.join("repo");
            fs::create_dir_all(repo.join("src")).unwrap();
            fs::write(repo.join("src/lib.rs"), "pub fn ok() {}\n").unwrap();
            git(&repo, &["init", "-q"]);
            git(&repo, &["add", "."]);
            git(
                &repo,
                &[
                    "-c",
                    "user.name=bod",
                    "-c",
                    "user.email=bod@local",
                    "commit",
                    "-q",
                    "-m",
                    "init",
                ],
            );
            Self {
                _root: root.clone(),
                repo,
                db: root.join("bod.sqlite"),
                cas_root: root.join("cas"),
                backups: root.join("backups"),
            }
        }

        fn store(&self) -> SqliteStore {
            SqliteStore::open(&self.db, &BodConfig::default()).unwrap()
        }

        fn cas(&self) -> CasStore {
            CasStore::open(&self.cas_root).unwrap()
        }

        fn rules() -> DomainId {
            DomainId::new("rules-v3")
        }

        fn environment() -> DomainId {
            DomainId::new("env-local")
        }

        fn verifier() -> DomainId {
            DomainId::new("verifier-human")
        }

        fn checks() -> Vec<VerificationCheckSpec> {
            vec![
                VerificationCheckSpec {
                    label: "commit-is-resolvable".to_string(),
                    argv: vec![
                        "git".to_string(),
                        "rev-parse".to_string(),
                        "--verify".to_string(),
                        "HEAD".to_string(),
                    ],
                },
                VerificationCheckSpec {
                    label: "worktree-clean".to_string(),
                    argv: vec!["git".to_string(), "diff".to_string(), "--quiet".to_string()],
                },
            ]
        }

        fn candidate(&self, store: &mut SqliteStore) -> DeliveryCandidate {
            let baseline = DeliveryBaseline {
                artifact_id: DomainId::new("delivery-verification"),
                work_package_revision: DomainId::new("wp-v1"),
                spec_revision: DomainId::new("spec-v1"),
                rules_revision: Self::rules(),
                environment: Self::environment(),
            };
            register_git_candidate(
                store,
                COMPANY,
                &self.repo,
                &baseline,
                &DomainId::new("agent-implementer"),
                NOW,
            )
            .unwrap()
        }

        fn backup(&self, store: &mut SqliteStore, cas: &CasStore) -> BackupRecord {
            create_backup(
                store,
                cas,
                &BackupInput {
                    company_id: COMPANY,
                    destination: &self.backups,
                    config_revision: "cfg-r1",
                    adapter_versions: "git=2.47",
                    key_recovery_note: "凭据管理器",
                },
                "b-delivery",
                NOW + 10,
            )
            .unwrap()
        }
    }

    fn git(repo: &Path, args: &[&str]) -> String {
        let output = StdCommand::new("git")
            .current_dir(repo)
            .args(args)
            .output()
            .expect("git 应可执行");
        assert!(
            output.status.success(),
            "git {args:?} 失败：{}",
            String::from_utf8_lossy(&output.stderr)
        );
        String::from_utf8_lossy(&output.stdout).trim().to_string()
    }

    #[test]
    fn executed_report_binds_commit_checks_and_cas_body() {
        let fixture = Fixture::new();
        let cas = fixture.cas();
        let executed = execute_verification(
            &fixture.repo,
            COMPANY,
            "project-local",
            &Fixture::checks(),
            &Fixture::rules(),
            &Fixture::environment(),
            &Fixture::verifier(),
            10_000,
            NOW + 1,
            &cas,
        )
        .unwrap();

        assert!(executed.report.passed);
        assert!(executed.receipt().matches_report(&executed.report));
        let mut altered = executed.report.clone();
        altered.evidence_refs[0] = format!("cas:{}", "0".repeat(64));
        assert!(!executed.receipt().matches_report(&altered));
        let mut altered = executed.report.clone();
        altered.environment = DomainId::new("other-environment");
        assert!(!executed.receipt().matches_report(&altered));
        assert_eq!(executed.commit, git(&fixture.repo, &["rev-parse", "HEAD"]));
        assert_eq!(executed.checks.len(), 2);
        assert!(executed.checks.iter().all(|check| check.exit_code == 0));
        assert_eq!(executed.report.evidence_refs, executed.evidence_refs());
        assert!(cas.contains(&executed.cas_object.digest));
        let body = String::from_utf8_lossy(&executed.body);
        assert!(body.contains(&format!("commit:{}\n", executed.commit)));
        assert!(body.contains("bod.local-verification/3"));
        assert!(body.contains("clean-checkpoints:true"));
    }

    #[test]
    fn oversized_real_command_output_cannot_generate_report() {
        let fixture = Fixture::new();
        fs::write(
            fixture.repo.join("large.txt"),
            vec![b'x'; MAX_CHECK_OUTPUT_BYTES + 1],
        )
        .unwrap();
        git(&fixture.repo, &["add", "large.txt"]);
        git(
            &fixture.repo,
            &[
                "-c",
                "user.name=bod",
                "-c",
                "user.email=bod@local",
                "commit",
                "-q",
                "-m",
                "large output",
            ],
        );
        let cas = fixture.cas();
        let checks = [VerificationCheckSpec {
            label: "large".into(),
            argv: vec!["git".into(), "show".into(), "HEAD:large.txt".into()],
        }];
        assert!(matches!(
            execute_verification(
                &fixture.repo,
                COMPANY,
                "project-local",
                &checks,
                &Fixture::rules(),
                &Fixture::environment(),
                &Fixture::verifier(),
                10_000,
                NOW,
                &cas
            ),
            Err(VerificationExecutionError::OutputTooLarge {
                stream: "stdout",
                ..
            })
        ));
    }

    #[test]
    fn bounded_output_rejects_read_errors_and_detects_the_first_excess_byte() {
        struct Broken;
        impl Read for Broken {
            fn read(&mut self, _: &mut [u8]) -> std::io::Result<usize> {
                Err(std::io::Error::other("injected"))
            }
        }
        assert!(read_check_output(&mut Broken).is_err());
        let input = vec![b'x'; MAX_CHECK_OUTPUT_BYTES + 100];
        assert_eq!(
            read_check_output(&mut input.as_slice()).unwrap().len(),
            MAX_CHECK_OUTPUT_BYTES + 1
        );
    }

    #[test]
    fn git_environment_cannot_redirect_head_or_workspace_inspection() {
        const TARGET_REPO: &str = "BOD_TEST_GIT_ENV_TARGET_REPO";
        const TARGET_HEAD: &str = "BOD_TEST_GIT_ENV_TARGET_HEAD";
        if let Some(repo) = std::env::var_os(TARGET_REPO) {
            let repo = Path::new(&repo);
            let expected = std::env::var(TARGET_HEAD).unwrap();
            assert_eq!(resolve_head(repo).unwrap(), expected);
            assert!(
                workspace_is_clean(repo).unwrap(),
                "其他工作区脏状态不得影响目标仓库"
            );
            let check = VerificationCheckSpec {
                label: "head".into(),
                argv: vec!["git".into(), "rev-parse".into(), "HEAD".into()],
            };
            let result = run_check(&check, repo, 10_000).unwrap();
            assert_eq!(
                result.stdout_sha256,
                sha256_hex(format!("{expected}\n").as_bytes())
            );
            return;
        }
        let target = Fixture::new();
        let foreign = Fixture::new();
        let expected = git(&target.repo, &["rev-parse", "HEAD"]);
        fs::write(foreign.repo.join("src/lib.rs"), "pub fn foreign() {}\n").unwrap();
        git(
            &foreign.repo,
            &[
                "-c",
                "user.name=bod",
                "-c",
                "user.email=bod@local",
                "commit",
                "-q",
                "-am",
                "foreign",
            ],
        );
        assert_ne!(git(&foreign.repo, &["rev-parse", "HEAD"]), expected);
        fs::write(foreign.repo.join("src/lib.rs"), "dirty foreign workspace\n").unwrap();
        let output = Command::new(std::env::current_exe().unwrap())
            .args(["--exact", "delivery_verification::tests::git_environment_cannot_redirect_head_or_workspace_inspection", "--nocapture"])
            .env(TARGET_REPO, &target.repo)
            .env(TARGET_HEAD, expected)
            .env("GIT_DIR", foreign.repo.join(".git"))
            .env("GIT_WORK_TREE", &foreign.repo)
            .env("GIT_INDEX_FILE", foreign.repo.join(".git/index"))
            .output().unwrap();
        assert!(
            output.status.success(),
            "子进程验证失败: {}",
            String::from_utf8_lossy(&output.stderr)
        );
    }

    #[test]
    #[ignore = "子进程夹具，仅由管道超时测试启动"]
    fn output_fixture_holds_inherited_pipes() {
        std::thread::sleep(Duration::from_secs(25));
    }

    #[test]
    #[ignore = "子进程夹具，仅由管道超时测试启动"]
    // 夹具必须让父进程退出而后代继续持有管道，才能复现真实故障。
    #[allow(clippy::zombie_processes)]
    fn output_fixture_spawns_pipe_holder() {
        Command::new(std::env::current_exe().unwrap())
            .args([
                "--exact",
                "delivery_verification::tests::output_fixture_holds_inherited_pipes",
                "--ignored",
                "--nocapture",
            ])
            .spawn()
            .unwrap();
    }

    #[test]
    fn inherited_output_pipe_times_out_without_generating_a_check() {
        let check = VerificationCheckSpec {
            label: "inherited-pipe".into(),
            argv: vec![
                std::env::current_exe()
                    .unwrap()
                    .to_string_lossy()
                    .into_owned(),
                "--exact".into(),
                "delivery_verification::tests::output_fixture_spawns_pipe_holder".into(),
                "--ignored".into(),
                "--nocapture".into(),
            ],
        };
        let started = Instant::now();
        let result = run_check(&check, &std::env::temp_dir(), 10_000);
        assert!(
            matches!(
                result,
                Err(VerificationExecutionError::OutputDrainTimeout { .. })
            ),
            "实际结果: {result:?}"
        );
        assert!(
            started.elapsed() < Duration::from_secs(22),
            "不得等待后代自行退出"
        );
    }

    #[test]
    fn timed_out_direct_child_still_produces_failed_check_when_pipes_close() {
        let check = VerificationCheckSpec {
            label: "direct-timeout".into(),
            argv: vec![
                std::env::current_exe()
                    .unwrap()
                    .to_string_lossy()
                    .into_owned(),
                "--exact".into(),
                "delivery_verification::tests::output_fixture_holds_inherited_pipes".into(),
                "--ignored".into(),
                "--nocapture".into(),
            ],
        };
        assert!(
            run_check(&check, &std::env::temp_dir(), 500)
                .unwrap()
                .timed_out
        );
    }

    #[test]
    fn verification_command_that_moves_head_cannot_produce_a_report() {
        let fixture = Fixture::new();
        let first = git(&fixture.repo, &["rev-parse", "HEAD"]);
        fs::write(fixture.repo.join("src/lib.rs"), "pub fn next() {}\n").unwrap();
        git(&fixture.repo, &["add", "."]);
        git(
            &fixture.repo,
            &[
                "-c",
                "user.name=bod",
                "-c",
                "user.email=bod@local",
                "commit",
                "-q",
                "-m",
                "next",
            ],
        );
        let before = git(&fixture.repo, &["rev-parse", "HEAD"]);
        let checks = [VerificationCheckSpec {
            label: "move-head".into(),
            argv: vec![
                "git".into(),
                "checkout".into(),
                "--detach".into(),
                first.clone(),
            ],
        }];
        let result = execute_verification(
            &fixture.repo,
            COMPANY,
            "project-local",
            &checks,
            &Fixture::rules(),
            &Fixture::environment(),
            &Fixture::verifier(),
            10_000,
            NOW + 1,
            &fixture.cas(),
        );
        assert!(
            matches!(result, Err(VerificationExecutionError::HeadChanged { before: ref initial, after: ref changed }) if initial == &before && changed == &first)
        );
    }

    #[test]
    fn dirty_workspace_cannot_pass_when_command_only_checks_head() {
        let fixture = Fixture::new();
        let cas = fixture.cas();
        let checks = &Fixture::checks()[..1];
        fs::write(fixture.repo.join("src/lib.rs"), "pub fn modified() {}\n").unwrap();
        let executed = execute_verification(
            &fixture.repo,
            COMPANY,
            "project-local",
            checks,
            &Fixture::rules(),
            &Fixture::environment(),
            &Fixture::verifier(),
            10_000,
            NOW + 1,
            &cas,
        )
        .unwrap();
        assert_eq!(executed.checks[0].exit_code, 0);
        assert!(!executed.report.passed);
        assert!(String::from_utf8_lossy(&executed.body).contains("clean-checkpoints:false"));
    }

    #[test]
    fn command_that_dirties_index_cannot_pass_even_when_exit_is_zero() {
        let fixture = Fixture::new();
        let checks = [VerificationCheckSpec {
            label: "remove-from-index".into(),
            argv: vec![
                "git".into(),
                "rm".into(),
                "--cached".into(),
                "src/lib.rs".into(),
            ],
        }];
        let executed = execute_verification(
            &fixture.repo,
            COMPANY,
            "project-local",
            &checks,
            &Fixture::rules(),
            &Fixture::environment(),
            &Fixture::verifier(),
            10_000,
            NOW + 1,
            &fixture.cas(),
        )
        .unwrap();
        assert_eq!(executed.checks[0].exit_code, 0);
        assert!(!executed.report.passed);
        assert!(String::from_utf8_lossy(&executed.body).contains("clean-checkpoints:false"));
    }

    #[test]
    fn failing_local_command_marks_report_not_passed() {
        let fixture = Fixture::new();
        let cas = fixture.cas();
        let passed = execute_verification(
            &fixture.repo,
            COMPANY,
            "project-local",
            &Fixture::checks(),
            &Fixture::rules(),
            &Fixture::environment(),
            &Fixture::verifier(),
            10_000,
            NOW + 1,
            &cas,
        )
        .unwrap();
        assert!(passed.report.passed);

        fs::write(fixture.repo.join("src/lib.rs"), "pub fn dirty() {}\n").unwrap();
        let failed = execute_verification(
            &fixture.repo,
            COMPANY,
            "project-local",
            &Fixture::checks(),
            &Fixture::rules(),
            &Fixture::environment(),
            &Fixture::verifier(),
            10_000,
            NOW + 2,
            &cas,
        )
        .unwrap();
        assert!(!failed.report.passed);
        assert!(
            failed
                .checks
                .iter()
                .any(|check| check.label == "worktree-clean" && check.exit_code == 1)
        );

        let mut store = fixture.store();
        let candidate = fixture.candidate(&mut store);
        let outcome = record_local_verification(
            &mut store,
            &fixture.cas(),
            COMPANY,
            &candidate,
            Some(&failed.report),
            &Fixture::verifier(),
            NOW + 3,
        )
        .unwrap();
        assert!(!matches!(
            outcome,
            crate::coding_integration::VerificationOutcome::Verified(_)
        ));
    }

    #[test]
    fn report_from_other_commit_cannot_accept_candidate() {
        let fixture = Fixture::new();
        let cas = fixture.cas();
        let mut store = fixture.store();
        let candidate = fixture.candidate(&mut store);

        fs::write(fixture.repo.join("src/lib.rs"), "pub fn next() {}\n").unwrap();
        git(
            &fixture.repo,
            &[
                "-c",
                "user.name=bod",
                "-c",
                "user.email=bod@local",
                "commit",
                "-q",
                "-am",
                "next",
            ],
        );
        let later = execute_verification(
            &fixture.repo,
            COMPANY,
            "project-local",
            &Fixture::checks(),
            &Fixture::rules(),
            &Fixture::environment(),
            &Fixture::verifier(),
            10_000,
            NOW + 1,
            &cas,
        )
        .unwrap();
        assert_ne!(later.commit, candidate.commit);

        let outcome = record_local_verification(
            &mut store,
            &fixture.cas(),
            COMPANY,
            &candidate,
            Some(&later.report),
            &Fixture::verifier(),
            NOW + 2,
        )
        .unwrap();
        assert!(!matches!(
            outcome,
            crate::coding_integration::VerificationOutcome::Verified(_)
        ));
        let blocked = accept_delivery(
            &mut store,
            &fixture.cas(),
            COMPANY,
            &candidate,
            Some(&later.report),
            &crate::domain::model::Principal {
                id: DomainId::new("user-1"),
                kind: crate::domain::model::PrincipalKind::User,
                claimed_roles: Vec::new(),
            },
            &AcceptancePolicy::default(),
            &DomainId::new("acc-other-commit"),
            NOW + 3,
        )
        .unwrap();
        assert!(
            current_acceptance(&mut store, &candidate.artifact_id)
                .unwrap()
                .is_none()
        );
        assert!(!matches!(blocked, DeliveryAcceptance::Accepted(_)));
    }

    #[test]
    fn self_report_without_executed_report_keeps_pending() {
        let fixture = Fixture::new();
        let mut store = fixture.store();
        let candidate = fixture.candidate(&mut store);
        let outcome = record_local_verification(
            &mut store,
            &fixture.cas(),
            COMPANY,
            &candidate,
            None,
            &Fixture::verifier(),
            NOW + 1,
        )
        .unwrap();
        assert!(!matches!(
            outcome,
            crate::coding_integration::VerificationOutcome::Verified(_)
        ));
        let blocked = accept_delivery(
            &mut store,
            &fixture.cas(),
            COMPANY,
            &candidate,
            None,
            &crate::domain::model::Principal {
                id: DomainId::new("user-1"),
                kind: crate::domain::model::PrincipalKind::User,
                claimed_roles: Vec::new(),
            },
            &AcceptancePolicy::default(),
            &DomainId::new("acc-self-report"),
            NOW + 2,
        )
        .unwrap();
        assert_eq!(blocked, DeliveryAcceptance::Blocked("没有本地验证报告"));
        assert!(
            current_acceptance(&mut store, &candidate.artifact_id)
                .unwrap()
                .is_none()
        );
    }

    #[test]
    fn evidence_verification_detects_missing_cas_body() {
        let fixture = Fixture::new();
        let cas = fixture.cas();
        let executed = execute_verification(
            &fixture.repo,
            COMPANY,
            "project-local",
            &Fixture::checks(),
            &Fixture::rules(),
            &Fixture::environment(),
            &Fixture::verifier(),
            10_000,
            NOW + 1,
            &cas,
        )
        .unwrap();
        let mut store = fixture.store();
        let candidate = fixture.candidate(&mut store);
        record_local_verification(
            &mut store,
            &fixture.cas(),
            COMPANY,
            &candidate,
            Some(&executed.report),
            &Fixture::verifier(),
            NOW + 2,
        )
        .unwrap();

        let verified =
            verify_report_evidence(&mut store, &cas, &candidate, &executed.report).unwrap();
        assert_eq!(verified.commit, executed.commit);
        assert_eq!(verified.checks, executed.report.checks.len());

        let object_path = cas.object_path(&executed.cas_object.digest);
        fs::remove_file(&object_path).unwrap();
        assert!(matches!(
            verify_report_evidence(&mut store, &cas, &candidate, &executed.report),
            Err(EvidenceError::CasRead(_))
        ));
    }

    #[test]
    fn content_preflight_checks_cas_before_verified_record_exists() {
        let fixture = Fixture::new();
        let cas = fixture.cas();
        let executed = execute_verification(
            &fixture.repo,
            COMPANY,
            "project-local",
            &Fixture::checks(),
            &Fixture::rules(),
            &Fixture::environment(),
            &Fixture::verifier(),
            10_000,
            NOW + 1,
            &cas,
        )
        .unwrap();
        let mut store = fixture.store();
        let candidate = fixture.candidate(&mut store);
        assert!(matches!(
            verify_report_evidence(&mut store, &cas, &candidate, &executed.report),
            Err(EvidenceError::NotVerified(_))
        ));
        assert_eq!(
            validate_report_content(&cas, &candidate, &executed.report)
                .unwrap()
                .commit,
            candidate.commit
        );
        fs::remove_file(cas.object_path(&executed.cas_object.digest)).unwrap();
        assert!(matches!(
            validate_report_content(&cas, &candidate, &executed.report),
            Err(EvidenceError::CasRead(_))
        ));
        assert!(matches!(
            record_local_verification(
                &mut store,
                &cas,
                COMPANY,
                &candidate,
                Some(&executed.report),
                &Fixture::verifier(),
                NOW + 2
            )
            .unwrap(),
            crate::coding_integration::VerificationOutcome::NeedsRevalidation(_)
        ));
    }

    #[test]
    fn matching_cas_and_report_without_execution_receipt_cannot_be_verified() {
        let fixture = Fixture::new();
        let cas = fixture.cas();
        let executed = execute_verification(
            &fixture.repo,
            COMPANY,
            "project-local",
            &Fixture::checks(),
            &Fixture::rules(),
            &Fixture::environment(),
            &Fixture::verifier(),
            10_000,
            NOW + 1,
            &cas,
        )
        .unwrap();
        let original = &executed.report;
        let mut reconstructed = LocalVerificationReport::new(
            original.commit.clone(),
            original.rules_revision.clone(),
            original.environment.clone(),
            original.actor.clone(),
            original.checks.clone(),
            original.passed,
            original.observed_at_ms,
        )
        .unwrap();
        reconstructed.evidence_refs = original.evidence_refs.clone();
        let mut store = fixture.store();
        let candidate = fixture.candidate(&mut store);
        assert!(validate_report_content(&cas, &candidate, &reconstructed).is_ok());
        assert!(matches!(
            record_local_verification(
                &mut store,
                &cas,
                COMPANY,
                &candidate,
                Some(&reconstructed),
                &Fixture::verifier(),
                NOW + 2
            )
            .unwrap(),
            crate::coding_integration::VerificationOutcome::NeedsRevalidation(_)
        ));
    }

    #[test]
    fn execution_receipt_cannot_be_reused_across_companies() {
        let fixture = Fixture::new();
        let cas = fixture.cas();
        let executed = execute_verification(
            &fixture.repo,
            "other-company",
            "project-local",
            &Fixture::checks(),
            &Fixture::rules(),
            &Fixture::environment(),
            &Fixture::verifier(),
            10_000,
            NOW + 1,
            &cas,
        )
        .unwrap();
        assert!(executed.receipt().matches_report(&executed.report));
        assert!(!executed.receipt().matches_company(COMPANY));
        let mut store = fixture.store();
        let candidate = fixture.candidate(&mut store);
        assert!(matches!(
            record_local_verification(
                &mut store,
                &cas,
                COMPANY,
                &candidate,
                Some(&executed.report),
                &Fixture::verifier(),
                NOW + 2
            )
            .unwrap(),
            crate::coding_integration::VerificationOutcome::NeedsRevalidation(_)
        ));
    }

    #[test]
    fn execution_receipt_cannot_be_reused_across_projects() {
        let fixture = Fixture::new();
        let cas = fixture.cas();
        let executed = execute_verification(
            &fixture.repo,
            COMPANY,
            "other-project",
            &Fixture::checks(),
            &Fixture::rules(),
            &Fixture::environment(),
            &Fixture::verifier(),
            10_000,
            NOW + 1,
            &cas,
        )
        .unwrap();
        assert!(executed.receipt().matches_company(COMPANY));
        assert!(!executed.receipt().matches_project("project-local"));
        let mut store = fixture.store();
        let candidate = fixture.candidate(&mut store);
        assert!(matches!(
            record_local_verification(
                &mut store,
                &cas,
                COMPANY,
                &candidate,
                Some(&executed.report),
                &Fixture::verifier(),
                NOW + 2
            )
            .unwrap(),
            crate::coding_integration::VerificationOutcome::NeedsRevalidation(_)
        ));
    }

    #[test]
    fn same_commit_from_another_clone_cannot_verify_candidate() {
        let fixture = Fixture::new();
        let clone = fixture._root.join("clone");
        git(
            &fixture.repo,
            &["clone", "-q", ".", clone.to_str().unwrap()],
        );
        assert_eq!(
            git(&fixture.repo, &["rev-parse", "HEAD"]),
            git(&clone, &["rev-parse", "HEAD"])
        );
        let cas = fixture.cas();
        let executed = execute_verification(
            &clone,
            COMPANY,
            "project-local",
            &Fixture::checks(),
            &Fixture::rules(),
            &Fixture::environment(),
            &Fixture::verifier(),
            10_000,
            NOW + 1,
            &cas,
        )
        .unwrap();
        let mut store = fixture.store();
        let candidate = fixture.candidate(&mut store);
        assert_eq!(candidate.commit, executed.commit);
        assert!(matches!(
            record_local_verification(
                &mut store,
                &cas,
                COMPANY,
                &candidate,
                Some(&executed.report),
                &Fixture::verifier(),
                NOW + 2
            )
            .unwrap(),
            crate::coding_integration::VerificationOutcome::NeedsRevalidation(_)
        ));
    }

    #[test]
    fn same_repository_worktree_can_verify_candidate() {
        let fixture = Fixture::new();
        let worktree = fixture._root.join("linked-worktree");
        git(
            &fixture.repo,
            &[
                "worktree",
                "add",
                "-q",
                "--detach",
                worktree.to_str().unwrap(),
                "HEAD",
            ],
        );
        let cas = fixture.cas();
        let executed = execute_verification(
            &worktree,
            COMPANY,
            "project-local",
            &Fixture::checks(),
            &Fixture::rules(),
            &Fixture::environment(),
            &Fixture::verifier(),
            10_000,
            NOW + 1,
            &cas,
        )
        .unwrap();
        let mut store = fixture.store();
        let candidate = fixture.candidate(&mut store);
        let outcome = record_local_verification(
            &mut store,
            &cas,
            COMPANY,
            &candidate,
            Some(&executed.report),
            &Fixture::verifier(),
            NOW + 2,
        )
        .unwrap();
        assert!(
            matches!(
                outcome,
                crate::coding_integration::VerificationOutcome::Verified(_)
            ),
            "outcome={outcome:?}, report={:?}, checks={:?}",
            executed.report,
            executed.checks
        );
    }

    #[test]
    fn report_body_rejects_duplicate_fields_and_unexpected_version() {
        let fixture = Fixture::new();
        let cas = fixture.cas();
        let executed = execute_verification(
            &fixture.repo,
            COMPANY,
            "project-local",
            &Fixture::checks(),
            &Fixture::rules(),
            &Fixture::environment(),
            &Fixture::verifier(),
            10_000,
            NOW + 1,
            &cas,
        )
        .unwrap();
        let mut store = fixture.store();
        let candidate = fixture.candidate(&mut store);
        let text = std::str::from_utf8(&executed.body).unwrap();
        let legacy = text
            .replacen(
                "bod.local-verification/3\n",
                "bod.local-verification/2\n",
                1,
            )
            .replacen("clean-checkpoints:true\n", "", 1);
        assert!(report_body_matches(&legacy, &executed.report));
        assert!(!report_body_matches(
            &text.replacen("clean-checkpoints:true", "clean-checkpoints:false", 1),
            &executed.report
        ));
        let injected = format!(
            "{}environment:{}\n",
            text.replace("environment:env-local\n", "environment:wrong\n"),
            Fixture::environment().as_str()
        );
        let future = text.replacen("bod.local-verification/3", "bod.local-verification/999", 1);
        for body in [injected, future] {
            let object = cas.stage(body.as_bytes(), REPORT_MIME).unwrap();
            let mut forged = executed.report.clone();
            forged.evidence_refs[0] = format!("cas:{}", object.digest.value);
            assert!(matches!(
                validate_report_content(&cas, &candidate, &forged),
                Err(EvidenceError::BodyDoesNotMatchReport)
            ));
        }
    }

    #[test]
    fn passing_flag_cannot_hide_failed_or_timed_out_checks() {
        let fixture = Fixture::new();
        let cas = fixture.cas();
        let executed = execute_verification(
            &fixture.repo,
            COMPANY,
            "project-local",
            &Fixture::checks()[..1],
            &Fixture::rules(),
            &Fixture::environment(),
            &Fixture::verifier(),
            10_000,
            NOW + 1,
            &cas,
        )
        .unwrap();
        let mut store = fixture.store();
        let candidate = fixture.candidate(&mut store);
        let original = &executed.report.checks[0];
        for modified in [
            original.replace("|exit=0|", "|exit=1|"),
            original.replace("|timeout=false", "|timeout=true"),
        ] {
            assert_ne!(&modified, original);
            let body = std::str::from_utf8(&executed.body)
                .unwrap()
                .replace(original, &modified);
            let object = cas.stage(body.as_bytes(), REPORT_MIME).unwrap();
            let mut forged = LocalVerificationReport::new(
                executed.commit.clone(),
                Fixture::rules(),
                Fixture::environment(),
                Fixture::verifier(),
                vec![modified],
                true,
                NOW + 1,
            )
            .unwrap();
            forged
                .evidence_refs
                .insert(0, format!("cas:{}", object.digest.value));
            assert!(matches!(
                validate_report_content(&cas, &candidate, &forged),
                Err(EvidenceError::BodyDoesNotMatchReport)
            ));
        }
    }

    #[test]
    fn malformed_cas_reference_is_rejected_without_panicking() {
        let fixture = Fixture::new();
        let cas = fixture.cas();
        let mut executed = execute_verification(
            &fixture.repo,
            COMPANY,
            "project-local",
            &Fixture::checks(),
            &Fixture::rules(),
            &Fixture::environment(),
            &Fixture::verifier(),
            10_000,
            NOW + 1,
            &cas,
        )
        .unwrap();
        executed.report.evidence_refs[0] = "cas:not-a-sha256".into();
        let mut store = fixture.store();
        let candidate = fixture.candidate(&mut store);
        let outcome = record_local_verification(
            &mut store,
            &fixture.cas(),
            COMPANY,
            &candidate,
            Some(&executed.report),
            &Fixture::verifier(),
            NOW + 2,
        )
        .unwrap();
        assert!(matches!(
            validate_report_content(&cas, &candidate, &executed.report),
            Err(EvidenceError::InvalidCasRef)
        ));
        assert!(matches!(
            outcome,
            crate::coding_integration::VerificationOutcome::NeedsRevalidation(_)
        ));
    }

    #[test]
    fn report_fields_cannot_be_altered_after_verification_recorded() {
        let fixture = Fixture::new();
        let cas = fixture.cas();
        let mut executed = execute_verification(
            &fixture.repo,
            COMPANY,
            "project-local",
            &Fixture::checks(),
            &Fixture::rules(),
            &Fixture::environment(),
            &Fixture::verifier(),
            10_000,
            NOW + 1,
            &cas,
        )
        .unwrap();
        let mut store = fixture.store();
        let candidate = fixture.candidate(&mut store);
        record_local_verification(
            &mut store,
            &fixture.cas(),
            COMPANY,
            &candidate,
            Some(&executed.report),
            &Fixture::verifier(),
            NOW + 2,
        )
        .unwrap();
        executed.report.environment = DomainId::new("other-environment");
        assert!(matches!(
            verify_report_evidence(&mut store, &cas, &candidate, &executed.report),
            Err(EvidenceError::BodyDoesNotMatchReport)
        ));
    }

    #[test]
    fn delivery_backup_is_recoverable_with_report_cas() {
        let fixture = Fixture::new();
        let cas = fixture.cas();
        let executed = execute_verification(
            &fixture.repo,
            COMPANY,
            "project-local",
            &Fixture::checks(),
            &Fixture::rules(),
            &Fixture::environment(),
            &Fixture::verifier(),
            10_000,
            NOW + 1,
            &cas,
        )
        .unwrap();
        let digests = expected_report_digests(&executed);
        let mut store = fixture.store();
        let record = fixture.backup(&mut store, &cas);
        assert_eq!(record.status, BackupStatus::Verified);
        let checked = verify_backup_for_delivery(&record, &cas, &digests);
        assert!(checked.recoverable, "问题：{:?}", checked.problems);
        assert!(checked.problems.is_empty());

        let mut forge = record.clone();
        forge.wal_included = false;
        let without_wal = verify_backup_for_delivery(&forge, &cas, &digests);
        assert!(!without_wal.recoverable);
        assert!(
            without_wal
                .problems
                .iter()
                .any(|problem| problem.contains("WAL"))
        );

        fs::remove_file(cas.object_path(&executed.cas_object.digest)).unwrap();
        let missing = verify_backup_for_delivery(&record, &cas, &digests);
        assert!(!missing.recoverable);
        assert!(
            missing
                .problems
                .iter()
                .any(|problem| problem.contains("CAS 引用缺失"))
        );
    }

    #[test]
    fn tampered_snapshot_is_not_recoverable() {
        let fixture = Fixture::new();
        let cas = fixture.cas();
        let mut store = fixture.store();
        let record = fixture.backup(&mut store, &cas);
        let checked = verify_backup_for_delivery(&record, &cas, &[]);
        assert!(checked.recoverable, "问题：{:?}", checked.problems);
        fs::write(Path::new(&record.path), b"tampered").unwrap();
        let tampered = verify_backup_for_delivery(&record, &cas, &[]);
        assert!(!tampered.recoverable);
        assert!(
            tampered
                .problems
                .iter()
                .any(|problem| problem.contains("摘要变化") || problem.contains("完整性"))
        );
    }
}
