//! P1 切片 4.2：真实仓库直派闭环。
//!
//! 三条硬顺序：
//! 1. 共享指令/规则修订必须携带确定 base revision 并逐次 CAS，不能最后写覆盖（I-18/I-20）；
//! 2. 候选成果绑定 `git rev-parse HEAD` 的确定提交，执行端自报通过不改变 Pending；
//! 3. 接受只消费与提交/规格/规则/环境逐项匹配的本地验证报告，写入宿主库后重启可查。
//!
//! 本切片只做宿主侧绑定与门禁，不拉起 Agent、不写第二个业务库；工作台投影留 4.5。

use crate::artifact_acceptance::{
    AcceptOutcome, AcceptRequest, AcceptanceStoreError, accept, advance_verification_in,
    current_acceptance, ensure_artifact_in, register_external_revision_in,
};
use crate::domain::DomainId;
use crate::domain::artifact::{
    AcceptanceBinding, AcceptanceDecision, AcceptancePolicy, Artifact, ArtifactKind,
    ArtifactVisibility, Digest, VerificationRecord, VerificationState,
};
use crate::domain::model::Principal;
use crate::store::{SqliteStore, StoreError};
use std::collections::BTreeMap;
use std::fmt;
use std::path::Path;

// ---------------------------------------------------------------------------
// 错误
// ---------------------------------------------------------------------------

#[derive(Debug)]
pub enum CodingIntegrationError {
    Git { args: String, stderr: String },
    Io(std::io::Error),
    Store(StoreError),
    Acceptance(AcceptanceStoreError),
    Instruction(InstructionError),
    InvalidReport(&'static str),
    RepositoryIdentityUnavailable,
    CompanyScopeMismatch,
    CandidateMismatch,
    NotFound(&'static str),
}

impl fmt::Display for CodingIntegrationError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Git { args, stderr } => write!(f, "git {args} 失败：{stderr}"),
            Self::Io(err) => write!(f, "直派 IO 失败：{err}"),
            Self::Store(err) => write!(f, "直派存储失败：{err}"),
            Self::Acceptance(err) => write!(f, "接受门禁失败：{err}"),
            Self::Instruction(err) => write!(f, "共享修订门禁失败：{err}"),
            Self::InvalidReport(reason) => write!(f, "验证报告不可用：{reason}"),
            Self::RepositoryIdentityUnavailable => write!(f, "无法确定 Git 公共目录"),
            Self::CompanyScopeMismatch => write!(f, "候选不属于请求中的公司"),
            Self::CandidateMismatch => write!(f, "候选与登记的成果、修订或原始绑定不一致"),
            Self::NotFound(what) => write!(f, "未找到{what}"),
        }
    }
}

impl std::error::Error for CodingIntegrationError {}

impl From<std::io::Error> for CodingIntegrationError {
    fn from(value: std::io::Error) -> Self {
        Self::Io(value)
    }
}

impl From<StoreError> for CodingIntegrationError {
    fn from(value: StoreError) -> Self {
        Self::Store(value)
    }
}

impl From<AcceptanceStoreError> for CodingIntegrationError {
    fn from(value: AcceptanceStoreError) -> Self {
        Self::Acceptance(value)
    }
}

impl From<InstructionError> for CodingIntegrationError {
    fn from(value: InstructionError) -> Self {
        Self::Instruction(value)
    }
}

// ---------------------------------------------------------------------------
// 共享指令与规则修订（I-18 / I-20）
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum InstructionError {
    EmptyField(&'static str),
    IndefiniteRevision {
        field: &'static str,
        value: String,
    },
    InvalidContentDigest,
    BaseMismatch {
        path: String,
        expected: String,
        actual: String,
    },
    ConcurrentRole {
        path: String,
        holder: String,
        requester: String,
    },
    NotFound(String),
}

impl fmt::Display for InstructionError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::EmptyField(field) => write!(f, "{field} 不能为空"),
            Self::IndefiniteRevision { field, value } => {
                write!(f, "{field} 必须是确定修订，收到 {value}")
            }
            Self::InvalidContentDigest => write!(f, "content_digest 必须是 64 位十六进制"),
            Self::BaseMismatch {
                path,
                expected,
                actual,
            } => write!(f, "{path} 基础版本冲突：期望 {expected}，实际 {actual}"),
            Self::ConcurrentRole {
                path,
                holder,
                requester,
            } => write!(f, "{path} 正由 {holder} 修订，{requester} 不能并发覆盖"),
            Self::NotFound(path) => write!(f, "未找到共享条目 {path}"),
        }
    }
}

impl std::error::Error for InstructionError {}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RevisionProposal {
    pub path: String,
    /// 必须指向当前 revision 或初始哨兵 `genesis`，不接受 HEAD/latest。
    pub base_revision: String,
    /// 新正文的 sha256 十六进制；由调用方对确定字节计算。
    pub content_digest: String,
    pub author_role: String,
    pub decided_by: DomainId,
    pub decided_at_ms: i64,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct InstructionRevision {
    pub path: String,
    pub revision: String,
    pub base_revision: String,
    pub content_digest: String,
    pub author_role: String,
    pub decided_by: DomainId,
    pub decided_at_ms: i64,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RejectedRevision {
    pub path: String,
    pub base_revision: String,
    pub author_role: String,
    pub reason: InstructionError,
}

/// 共享指令/规则的串行修订账本：一次只接受一个 base，冲突候选留痕且不覆盖。
#[derive(Debug, Default)]
pub struct SharedInstructionLedger {
    records: BTreeMap<String, InstructionRevision>,
    rejected: Vec<RejectedRevision>,
}

impl SharedInstructionLedger {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn current(&self, path: &str) -> Option<&InstructionRevision> {
        self.records.get(path)
    }

    pub fn rejected(&self) -> &[RejectedRevision] {
        &self.rejected
    }

    /// 共享指令文件：同一路径只许一个角色持有修订权（I-18），且 base 必须命中当前修订（I-20）。
    pub fn propose_instruction(
        &mut self,
        proposal: RevisionProposal,
    ) -> Result<InstructionRevision, InstructionError> {
        self.check_fields(&proposal)?;
        if let Some(holder) = self.records.get(&proposal.path)
            && holder.author_role != proposal.author_role
        {
            let rejection = RejectedRevision {
                path: proposal.path.clone(),
                base_revision: proposal.base_revision.clone(),
                author_role: proposal.author_role.clone(),
                reason: InstructionError::ConcurrentRole {
                    path: proposal.path.clone(),
                    holder: holder.author_role.clone(),
                    requester: proposal.author_role.clone(),
                },
            };
            let error = rejection.reason.clone();
            self.rejected.push(rejection);
            return Err(error);
        }
        self.propose(proposal)
    }

    /// 验证规则修订：允许不同角色排队，但每次都必须基于当前确定修订（I-20）。
    pub fn propose_rule_revision(
        &mut self,
        proposal: RevisionProposal,
    ) -> Result<InstructionRevision, InstructionError> {
        self.check_fields(&proposal)?;
        self.propose(proposal)
    }

    fn check_fields(&self, proposal: &RevisionProposal) -> Result<(), InstructionError> {
        if proposal.path.trim().is_empty() {
            return Err(InstructionError::EmptyField("path"));
        }
        if proposal.author_role.trim().is_empty() {
            return Err(InstructionError::EmptyField("author_role"));
        }
        if proposal.content_digest.len() != 64
            || !proposal
                .content_digest
                .bytes()
                .all(|byte| byte.is_ascii_hexdigit())
        {
            return Err(InstructionError::InvalidContentDigest);
        }
        if proposal.base_revision.eq_ignore_ascii_case("genesis") {
            return Ok(());
        }
        const MUTABLE: &[&str] = &["head", "latest", "main", "master", "working"];
        if MUTABLE
            .iter()
            .any(|value| proposal.base_revision.eq_ignore_ascii_case(value))
        {
            return Err(InstructionError::IndefiniteRevision {
                field: "base_revision",
                value: proposal.base_revision.clone(),
            });
        }
        Ok(())
    }

    fn propose(
        &mut self,
        proposal: RevisionProposal,
    ) -> Result<InstructionRevision, InstructionError> {
        let actual = self
            .records
            .get(&proposal.path)
            .map(|record| record.revision.as_str())
            .unwrap_or("genesis");
        if actual != proposal.base_revision {
            let rejection = RejectedRevision {
                path: proposal.path.clone(),
                base_revision: proposal.base_revision.clone(),
                author_role: proposal.author_role.clone(),
                reason: InstructionError::BaseMismatch {
                    path: proposal.path.clone(),
                    expected: actual.to_string(),
                    actual: proposal.base_revision.clone(),
                },
            };
            let error = rejection.reason.clone();
            self.rejected.push(rejection);
            return Err(error);
        }
        let revision = InstructionRevision {
            path: proposal.path.clone(),
            revision: format!("ir-{}", proposal.content_digest),
            base_revision: proposal.base_revision.clone(),
            content_digest: proposal.content_digest.clone(),
            author_role: proposal.author_role.clone(),
            decided_by: proposal.decided_by,
            decided_at_ms: proposal.decided_at_ms,
        };
        self.records.insert(proposal.path.clone(), revision.clone());
        Ok(revision)
    }
}

// ---------------------------------------------------------------------------
// 真实仓库候选与本地验证报告
// ---------------------------------------------------------------------------

fn git_output(repo: &Path, args: &[&str]) -> Result<String, CodingIntegrationError> {
    let output = crate::merge_queue::scoped_git(repo)
        .args(args)
        .env("GIT_TERMINAL_PROMPT", "0")
        .output()?;
    if !output.status.success() {
        return Err(CodingIntegrationError::Git {
            args: args.join(" "),
            stderr: String::from_utf8_lossy(&output.stderr).trim().to_string(),
        });
    }
    Ok(String::from_utf8_lossy(&output.stdout).trim().to_string())
}

/// 解析到确定的 40 位提交号；指针（HEAD/main/latest）不能作为交付修订。
pub fn resolve_head(repo: &Path) -> Result<String, CodingIntegrationError> {
    let commit = git_output(repo, &["rev-parse", "HEAD"])?;
    if commit.len() != 40 || !commit.bytes().all(|byte| byte.is_ascii_hexdigit()) {
        return Err(CodingIntegrationError::InvalidReport(
            "git HEAD 不是确定提交",
        ));
    }
    Ok(commit.to_ascii_lowercase())
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DeliveryBaseline {
    pub artifact_id: DomainId,
    pub work_package_revision: DomainId,
    pub spec_revision: DomainId,
    pub rules_revision: DomainId,
    pub environment: DomainId,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DeliveryCandidate {
    pub(crate) company_id: DomainId,
    pub(crate) project_id: DomainId,
    pub(crate) original_binding: AcceptanceBinding,
    pub(crate) repository_common_dir: std::path::PathBuf,
    pub artifact_id: DomainId,
    pub revision_id: DomainId,
    pub commit: String,
    pub binding: AcceptanceBinding,
    pub produced_by: DomainId,
    pub digest: Digest,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LocalVerificationReport {
    pub report_id: DomainId,
    pub commit: String,
    pub rules_revision: DomainId,
    pub environment: DomainId,
    pub actor: DomainId,
    pub checks: Vec<String>,
    pub passed: bool,
    pub observed_at_ms: i64,
    pub digest: Digest,
    pub evidence_refs: Vec<String>,
    /// 仅当前进程的执行器可附加，不能从报告文本或 CAS 重建。
    pub(crate) execution_receipt: Option<crate::delivery_verification::ExecutionReceipt>,
}

impl LocalVerificationReport {
    /// 报告正文由确定字段规范化后摘要；checks 排序，避免同样结果产生不同报告。
    pub fn new(
        commit: impl Into<String>,
        rules_revision: DomainId,
        environment: DomainId,
        actor: DomainId,
        mut checks: Vec<String>,
        passed: bool,
        observed_at_ms: i64,
    ) -> Result<Self, CodingIntegrationError> {
        let commit = commit.into().to_ascii_lowercase();
        if commit.len() != 40 || !commit.bytes().all(|byte| byte.is_ascii_hexdigit()) {
            return Err(CodingIntegrationError::InvalidReport(
                "提交号不是 40 位十六进制",
            ));
        }
        if checks.is_empty() {
            return Err(CodingIntegrationError::InvalidReport("没有实际验证项"));
        }
        checks.sort();
        checks.dedup();
        let canonical = format!(
            "bod.local-verification/v1\ncommit:{commit}\nrules:{}\nenvironment:{}\nactor:{}\nchecks:{}\npassed:{passed}\nat:{observed_at_ms}",
            rules_revision.as_str(),
            environment.as_str(),
            actor.as_str(),
            checks.join(",")
        );
        let digest = Digest::of_bytes(canonical.as_bytes());
        Ok(Self {
            report_id: DomainId::new(format!("lvr-{}", &digest.value[..16])),
            commit,
            rules_revision,
            environment,
            actor,
            checks,
            passed,
            observed_at_ms,
            digest: digest.clone(),
            evidence_refs: vec![format!("sha256:{}", digest.value)],
            execution_receipt: None,
        })
    }

    pub fn matches(
        &self,
        candidate: &DeliveryCandidate,
        rules: &DomainId,
        environment: &DomainId,
    ) -> bool {
        self.commit == candidate.commit
            && self.rules_revision == *rules
            && self.environment == *environment
    }

    /// 重新计算摘要，避免可变报告字段与原有证据引用脱节。
    fn has_consistent_digest(&self) -> bool {
        let Ok(rebuilt) = Self::new(
            self.commit.clone(),
            self.rules_revision.clone(),
            self.environment.clone(),
            self.actor.clone(),
            self.checks.clone(),
            self.passed,
            self.observed_at_ms,
        ) else {
            return false;
        };
        rebuilt.digest == self.digest
            && rebuilt.report_id == self.report_id
            && self
                .evidence_refs
                .iter()
                .any(|value| value == &format!("sha256:{}", self.digest.value))
    }
}

/// 把真实仓库 HEAD 登记为候选：外部引用 + Pending 验证，绝不因实现结束而接受。
#[allow(clippy::too_many_arguments)]
pub fn register_git_candidate(
    store: &mut SqliteStore,
    company_id: &str,
    repo: &Path,
    baseline: &DeliveryBaseline,
    produced_by: &DomainId,
    now_ms: i64,
) -> Result<DeliveryCandidate, CodingIntegrationError> {
    register_git_candidate_in_project(
        store,
        company_id,
        "project-local",
        repo,
        baseline,
        produced_by,
        now_ms,
    )
}

/// 与 [`register_git_candidate`] 相同，但绑定首次使用路径解析出的真实项目 id。
pub fn register_git_candidate_in_project(
    store: &mut SqliteStore,
    company_id: &str,
    project_id: &str,
    repo: &Path,
    baseline: &DeliveryBaseline,
    produced_by: &DomainId,
    now_ms: i64,
) -> Result<DeliveryCandidate, CodingIntegrationError> {
    let repository_common_dir = crate::merge_queue::git_common_directory(repo)
        .ok_or(CodingIntegrationError::RepositoryIdentityUnavailable)?;
    let commit = resolve_head(repo)?;
    let artifact = Artifact {
        id: baseline.artifact_id.clone(),
        company_id: DomainId::new(company_id),
        project_id: DomainId::new(project_id),
        kind: ArtifactKind::SourceCode,
        title: format!("真实仓库交付 {}", &commit[..12]),
        owner: produced_by.clone(),
        visibility: ArtifactVisibility::Internal,
        accepted_revision: None,
    };
    let revision_id = DomainId::new(format!("git-{commit}"));
    let digest = Digest::of_bytes(format!("git-commit:{commit}").as_bytes());
    let locator = format!("git:{}#{commit}", repo.display());
    let source_note = format!("sha256(git-commit:{commit})");
    let uow = store.transaction()?;
    ensure_artifact_in(&uow, &artifact, now_ms)?;
    let revision = register_external_revision_in(
        &uow,
        company_id,
        &baseline.artifact_id,
        &revision_id,
        None,
        &locator,
        digest.clone(),
        commit.len() as i64,
        "application/vnd.bod.git-commit",
        produced_by,
        &source_note,
        now_ms,
    )?;
    let record = VerificationRecord {
        revision_id: revision_id.clone(),
        state: VerificationState::Pending,
        actor: produced_by.clone(),
        reason: "实现完成只产生候选".to_string(),
        evidence_refs: Vec::new(),
        verification_rules: baseline.rules_revision.clone(),
        environment: baseline.environment.clone(),
        observed_at_ms: now_ms,
    };
    let binding = AcceptanceBinding {
        work_package_revision: baseline.work_package_revision.clone(),
        input_baseline: baseline.spec_revision.clone(),
        artifact_revision: revision.revision_id.clone(),
        verification_rules: baseline.rules_revision.clone(),
        target_environment: baseline.environment.clone(),
        merge_combination: None,
    };
    uow.insert_candidate_binding(&crate::store::candidate_binding::CandidateBindingRow {
        company_id: company_id.to_string(),
        project_id: project_id.to_string(),
        artifact_id: baseline.artifact_id.clone(),
        binding: binding.clone(),
    })?;
    uow.insert_verification_record(
        &format!("vr-{}-pending", revision_id.as_str()),
        company_id,
        &record,
    )?;
    uow.commit()?;

    Ok(DeliveryCandidate {
        company_id: DomainId::new(company_id),
        project_id: DomainId::new(project_id),
        repository_common_dir,
        artifact_id: baseline.artifact_id.clone(),
        revision_id,
        commit,
        binding: binding.clone(),
        original_binding: binding,
        produced_by: produced_by.clone(),
        digest,
    })
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum VerificationOutcome {
    /// 报告与提交/规则/环境匹配，且由独立执行者出具。
    Verified(VerificationRecord),
    /// 报告缺失、自报或与候选不匹配：只标 NeedsRevision，不接受。
    NeedsRevalidation(VerificationRecord),
}

/// 入口重新读取宿主成果和不可变修订；内存候选不能改变生产者或登记绑定。
pub(crate) fn validate_candidate_record(
    store: &mut SqliteStore,
    company_id: &str,
    candidate: &DeliveryCandidate,
) -> Result<(), CodingIntegrationError> {
    if candidate.company_id.as_str() != company_id {
        return Err(CodingIntegrationError::CompanyScopeMismatch);
    }
    let uow = store.transaction()?;
    let artifact = uow
        .get_artifact(candidate.artifact_id.as_str())?
        .ok_or(CodingIntegrationError::CandidateMismatch)?;
    let revision = uow
        .get_artifact_revision(candidate.revision_id.as_str())?
        .ok_or(CodingIntegrationError::CandidateMismatch)?;
    let persisted = uow
        .candidate_binding(candidate.revision_id.as_str())?
        .ok_or(CodingIntegrationError::CandidateMismatch)?;
    if artifact.company_id != candidate.company_id
        || artifact.project_id != candidate.project_id
        || persisted.company_id != company_id
        || persisted.project_id != candidate.project_id.as_str()
        || persisted.artifact_id != candidate.artifact_id
        || persisted.binding != candidate.binding
        || revision.artifact_id != candidate.artifact_id
        || revision.produced_by != candidate.produced_by
        || revision.digest != candidate.digest
        || candidate.binding != candidate.original_binding
        || candidate.binding.artifact_revision != candidate.revision_id
        || candidate.revision_id.as_str() != format!("git-{}", candidate.commit)
        || candidate.digest
            != Digest::of_bytes(format!("git-commit:{}", candidate.commit).as_bytes())
        || !revision.storage.is_external()
        || !revision
            .storage
            .as_str()
            .ends_with(&format!("#{}", candidate.commit))
    {
        return Err(CodingIntegrationError::CandidateMismatch);
    }
    Ok(())
}

/// 写入本地验证结果。自报通过不算独立证据；报告不匹配不推进到 Verified。
pub fn record_local_verification(
    store: &mut SqliteStore,
    cas: &crate::cas::CasStore,
    company_id: &str,
    candidate: &DeliveryCandidate,
    report: Option<&LocalVerificationReport>,
    verifier: &DomainId,
    now_ms: i64,
) -> Result<VerificationOutcome, CodingIntegrationError> {
    validate_candidate_record(store, company_id, candidate)?;
    let rules = &candidate.binding.verification_rules;
    let environment = &candidate.binding.target_environment;
    let (state, reason, evidence) = match report {
        Some(report)
            if report.matches(candidate, rules, environment)
                && report.passed
                && report.has_consistent_digest()
                && report.execution_receipt.as_ref().is_some_and(|receipt| {
                    receipt.matches_company(company_id)
                        && receipt.matches_project(candidate.project_id.as_str())
                        && receipt.matches_repository(&candidate.repository_common_dir)
                        && receipt.matches_report(report)
                })
                && report.actor == *verifier
                && crate::delivery_verification::validate_report_content(
                    cas, candidate, report,
                )
                .is_ok()
                && report.actor != candidate.produced_by =>
        {
            (
                VerificationState::Verified,
                format!("本地验证报告 {}", report.report_id.as_str()),
                report.evidence_refs.clone(),
            )
        }
        Some(report) => (
            VerificationState::NeedsRevision,
            format!("报告不匹配或非独立验证：{}", report.report_id.as_str()),
            report.evidence_refs.clone(),
        ),
        None => (
            VerificationState::NeedsRevision,
            "执行端自报通过但没有绑定提交的验证报告".to_string(),
            Vec::new(),
        ),
    };
    let finished_at = now_ms
        .checked_add(1)
        .ok_or(CodingIntegrationError::InvalidReport("验证时间溢出"))?;
    let uow = store.transaction()?;
    advance_verification_in(
        &uow,
        company_id,
        &crate::domain::artifact::VerificationDraft {
            next: VerificationState::Verifying,
            actor: verifier,
            reason: "开始验证",
            revision: &candidate.revision_id,
            rules,
            environment,
            evidence_refs: Vec::new(),
            observed_at_ms: now_ms,
        },
    )?;
    let record = advance_verification_in(
        &uow,
        company_id,
        &crate::domain::artifact::VerificationDraft {
            next: state,
            actor: verifier,
            reason: &reason,
            revision: &candidate.revision_id,
            rules,
            environment,
            evidence_refs: evidence,
            observed_at_ms: finished_at,
        },
    )?;
    uow.commit()?;
    Ok(if record.state == VerificationState::Verified {
        VerificationOutcome::Verified(record)
    } else {
        VerificationOutcome::NeedsRevalidation(record)
    })
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum DeliveryAcceptance {
    Accepted(crate::domain::artifact::AcceptanceRecord),
    AutoAccepted(crate::domain::artifact::AcceptanceRecord),
    RequiresHuman,
    /// 报告缺失/未验证/不匹配：保持 Pending 或 NeedsRevalidation，不写接受记录。
    Blocked(&'static str),
}

/// 接受：人工主体或预授权策略，且只消费绑定本次提交/规格/规则/环境的报告。
#[allow(clippy::too_many_arguments)]
pub fn accept_delivery(
    store: &mut SqliteStore,
    cas: &crate::cas::CasStore,
    company_id: &str,
    candidate: &DeliveryCandidate,
    report: Option<&LocalVerificationReport>,
    actor: &Principal,
    policy: &AcceptancePolicy,
    acceptance_id: &DomainId,
    now_ms: i64,
) -> Result<DeliveryAcceptance, CodingIntegrationError> {
    validate_candidate_record(store, company_id, candidate)?;
    let Some(report) = report else {
        return Ok(DeliveryAcceptance::Blocked("没有本地验证报告"));
    };
    if !report.matches(
        candidate,
        &candidate.binding.verification_rules,
        &candidate.binding.target_environment,
    ) {
        return Ok(DeliveryAcceptance::Blocked(
            "报告绑定的提交/规则/环境与候选不一致",
        ));
    }
    let verification = {
        let uow = store.transaction()?;
        uow.latest_verification_for_company(company_id, candidate.revision_id.as_str())?
            .ok_or(CodingIntegrationError::NotFound("验证记录"))?
    };
    if verification.state != VerificationState::Verified {
        return Ok(DeliveryAcceptance::Blocked("验证未通过或已失效"));
    }
    if !report.passed
        || !report.has_consistent_digest()
        || report.actor == candidate.produced_by
        || verification.actor != report.actor
        || verification.verification_rules != report.rules_revision
        || verification.environment != report.environment
        || !verification
            .evidence_refs
            .iter()
            .any(|value| value == &format!("sha256:{}", report.digest.value))
        || report
            .evidence_refs
            .iter()
            .any(|value| !verification.evidence_refs.contains(value))
    {
        return Ok(DeliveryAcceptance::Blocked("报告与当前验证记录不一致"));
    }
    if crate::delivery_verification::verify_report_evidence(store, cas, candidate, report).is_err()
    {
        return Ok(DeliveryAcceptance::Blocked("验证报告正文缺失或不匹配"));
    }
    let request = AcceptRequest {
        acceptance_id: acceptance_id.clone(),
        binding: candidate.binding.clone(),
        checks_passed: report.passed && verification.state.is_verified(),
        blocking_risks: Vec::new(),
        reason: format!("绑定报告 {}", report.report_id.as_str()),
        evidence_refs: report.evidence_refs.clone(),
    };
    Ok(
        match accept(
            store,
            company_id,
            &candidate.artifact_id,
            &request,
            actor,
            policy,
            now_ms,
        )? {
            AcceptOutcome::Accepted(record) => DeliveryAcceptance::Accepted(record),
            AcceptOutcome::AutoAccepted(record) => DeliveryAcceptance::AutoAccepted(record),
            AcceptOutcome::RequiresHuman => DeliveryAcceptance::RequiresHuman,
        },
    )
}

/// 重启后可查询的交付快照：只从宿主库事实计算。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DeliverySnapshot {
    pub acceptance_id: DomainId,
    pub artifact_id: DomainId,
    pub binding: AcceptanceBinding,
    pub decision: AcceptanceDecision,
    pub evidence_refs: Vec<String>,
    pub storage_ref: String,
    pub produced_by: DomainId,
}

pub fn load_delivery(
    store: &mut SqliteStore,
    artifact_id: &DomainId,
) -> Result<Option<DeliverySnapshot>, CodingIntegrationError> {
    let Some(acceptance) = current_acceptance(store, artifact_id)? else {
        return Ok(None);
    };
    let revision = store
        .transaction()?
        .get_artifact_revision(acceptance.binding.artifact_revision.as_str())?
        .ok_or(CodingIntegrationError::NotFound("交付修订"))?;
    Ok(Some(DeliverySnapshot {
        acceptance_id: acceptance.acceptance_id,
        artifact_id: acceptance.artifact_id,
        binding: acceptance.binding,
        decision: acceptance.decision,
        evidence_refs: acceptance.evidence_refs,
        storage_ref: revision.storage.as_str().to_string(),
        produced_by: revision.produced_by,
    }))
}

// ---------------------------------------------------------------------------
// 测试
// ---------------------------------------------------------------------------

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::BodConfig;
    use crate::domain::model::PrincipalKind;
    use std::fs;
    use std::path::PathBuf;
    use std::process::Command;
    use std::sync::atomic::{AtomicU64, Ordering};
    static FIXTURE_SEQUENCE: AtomicU64 = AtomicU64::new(0);

    const NOW: i64 = 1_763_600_000_000;

    struct Fixture {
        _root: PathBuf,
        repo: PathBuf,
        db: PathBuf,
        first_commit: String,
    }

    impl Fixture {
        fn new() -> Self {
            let seq = FIXTURE_SEQUENCE.fetch_add(1, Ordering::Relaxed);
            let root =
                std::env::temp_dir().join(format!("bod-coding-{}-{seq}", std::process::id()));
            let repo = root.join("repo");
            fs::create_dir_all(&repo).unwrap();
            git(&repo, &["init", "-q"]);
            fs::write(repo.join("hello.txt"), "first\n").unwrap();
            git(&repo, &["add", "hello.txt"]);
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
            let first_commit = git(&repo, &["rev-parse", "HEAD"]);
            let db = root.join("bod.sqlite");
            Self {
                _root: root,
                repo,
                db,
                first_commit,
            }
        }

        fn store(&self) -> SqliteStore {
            SqliteStore::open(&self.db, &BodConfig::default()).unwrap()
        }

        fn cas(&self) -> crate::cas::CasStore {
            crate::cas::CasStore::open(self._root.join("cas")).unwrap()
        }

        fn executed_report(&self, now: i64) -> LocalVerificationReport {
            let baseline = Self::baseline();
            crate::delivery_verification::execute_verification(
                &self.repo,
                "company-default",
                "project-local",
                &[crate::delivery_verification::VerificationCheckSpec {
                    label: "git-head".into(),
                    argv: vec!["git".into(), "rev-parse".into(), "HEAD".into()],
                }],
                &baseline.rules_revision,
                &baseline.environment,
                &DomainId::new("verifier-1"),
                10_000,
                now,
                &self.cas(),
            )
            .unwrap()
            .report
        }

        fn second_commit(&self) -> String {
            fs::write(self.repo.join("hello.txt"), "second\n").unwrap();
            git(&self.repo, &["add", "hello.txt"]);
            git(
                &self.repo,
                &[
                    "-c",
                    "user.name=bod",
                    "-c",
                    "user.email=bod@local",
                    "commit",
                    "-q",
                    "-m",
                    "second",
                ],
            );
            git(&self.repo, &["rev-parse", "HEAD"])
        }

        fn baseline() -> DeliveryBaseline {
            DeliveryBaseline {
                artifact_id: DomainId::new("delivery-1"),
                work_package_revision: DomainId::new("wp-r1"),
                spec_revision: DomainId::new("spec-r7"),
                rules_revision: DomainId::new("rules-r3"),
                environment: DomainId::new("env-local"),
            }
        }
    }

    fn git(repo: &Path, args: &[&str]) -> String {
        let output = Command::new("git")
            .arg("-C")
            .arg(repo)
            .args(args)
            .env("GIT_TERMINAL_PROMPT", "0")
            .output()
            .unwrap();
        assert!(
            output.status.success(),
            "git {} 失败：{}",
            args.join(" "),
            String::from_utf8_lossy(&output.stderr)
        );
        String::from_utf8_lossy(&output.stdout).trim().to_string()
    }

    fn digest(value: &str) -> String {
        Digest::of_bytes(value.as_bytes()).value
    }

    fn proposal(path: &str, base: &str, body: &str, role: &str) -> RevisionProposal {
        RevisionProposal {
            path: path.to_string(),
            base_revision: base.to_string(),
            content_digest: digest(body),
            author_role: role.to_string(),
            decided_by: DomainId::new("decision-1"),
            decided_at_ms: NOW,
        }
    }

    fn user(value: &str) -> Principal {
        Principal {
            id: DomainId::new(value),
            kind: PrincipalKind::User,
            claimed_roles: Vec::new(),
        }
    }

    fn agent(value: &str) -> Principal {
        Principal {
            id: DomainId::new(value),
            kind: PrincipalKind::Agent,
            claimed_roles: vec!["reviewer".to_string()],
        }
    }

    fn report(commit: &str, actor: &str, checks: &[&str], passed: bool) -> LocalVerificationReport {
        LocalVerificationReport::new(
            commit,
            DomainId::new("rules-r3"),
            DomainId::new("env-local"),
            DomainId::new(actor),
            checks.iter().map(|value| value.to_string()).collect(),
            passed,
            NOW + 5,
        )
        .unwrap()
    }

    #[test]
    fn invariant_i_18_different_roles_cannot_concurrently_overwrite_shared_instructions() {
        let mut ledger = SharedInstructionLedger::new();
        let first = ledger
            .propose_instruction(proposal("AGENTS.md", "genesis", "v1", "architect"))
            .unwrap();
        let conflict = ledger
            .propose_instruction(proposal("AGENTS.md", &first.revision, "v2", "implementer"))
            .unwrap_err();
        assert!(matches!(
            conflict,
            InstructionError::ConcurrentRole { ref holder, .. } if holder == "architect"
        ));
        assert_eq!(ledger.current("AGENTS.md").unwrap(), &first);
        assert_eq!(ledger.rejected().len(), 1);
        assert_eq!(
            ledger.rejected()[0].reason,
            InstructionError::ConcurrentRole {
                path: "AGENTS.md".to_string(),
                holder: "architect".to_string(),
                requester: "implementer".to_string(),
            }
        );
        // 持有人在正确 base 上继续修订，不受被拒候选影响。
        let second = ledger
            .propose_instruction(proposal("AGENTS.md", &first.revision, "v2", "architect"))
            .unwrap();
        assert_eq!(second.base_revision, first.revision);
        assert_ne!(second.revision, first.revision);
    }

    #[test]
    fn invariant_i_20_concurrent_rule_revisions_check_base_revision() {
        let mut ledger = SharedInstructionLedger::new();
        let first = ledger
            .propose_rule_revision(proposal("verification/rules", "genesis", "r1", "qa"))
            .unwrap();
        let stale = ledger
            .propose_rule_revision(proposal("verification/rules", "genesis", "r2", "architect"))
            .unwrap_err();
        assert!(matches!(
            stale,
            InstructionError::BaseMismatch { ref expected, .. } if expected == &first.revision
        ));
        assert_eq!(ledger.current("verification/rules").unwrap(), &first);
        let second = ledger
            .propose_rule_revision(proposal(
                "verification/rules",
                &first.revision,
                "r2",
                "architect",
            ))
            .unwrap();
        assert_eq!(second.base_revision, first.revision);
        assert!(
            ledger
                .propose_rule_revision(proposal("verification/rules", "HEAD", "r3", "qa"))
                .is_err()
        );
    }

    #[test]
    fn git_candidate_binds_exact_head_and_rejects_mutable_pointer() {
        let fixture = Fixture::new();
        assert_eq!(resolve_head(&fixture.repo).unwrap(), fixture.first_commit);
        let pointer = LocalVerificationReport::new(
            "HEAD",
            DomainId::new("rules-r3"),
            DomainId::new("env-local"),
            DomainId::new("verifier-1"),
            vec!["cargo test".to_string()],
            true,
            NOW,
        );
        assert!(matches!(
            pointer,
            Err(CodingIntegrationError::InvalidReport(_))
        ));

        let mut store = fixture.store();
        let candidate = register_git_candidate(
            &mut store,
            "company-default",
            &fixture.repo,
            &Fixture::baseline(),
            &DomainId::new("coder-1"),
            NOW,
        )
        .unwrap();
        assert_eq!(candidate.commit, fixture.first_commit);
        assert_eq!(candidate.binding.input_baseline.as_str(), "spec-r7");
        assert_eq!(
            store
                .transaction()
                .unwrap()
                .get_artifact_revision(candidate.revision_id.as_str())
                .unwrap()
                .unwrap()
                .storage
                .as_str(),
            format!("git:{}#{}", fixture.repo.display(), fixture.first_commit)
        );

        // 新提交产生新候选修订；旧接受不得批准新提交。
        let second = fixture.second_commit();
        let next = register_git_candidate(
            &mut store,
            "company-default",
            &fixture.repo,
            &Fixture::baseline(),
            &DomainId::new("coder-1"),
            NOW + 2,
        )
        .unwrap();
        assert_eq!(next.commit, second);
        assert_ne!(next.revision_id, candidate.revision_id);
    }

    #[test]
    fn self_reported_pass_without_report_keeps_acceptance_pending() {
        let fixture = Fixture::new();
        let mut store = fixture.store();
        let candidate = register_git_candidate(
            &mut store,
            "company-default",
            &fixture.repo,
            &Fixture::baseline(),
            &DomainId::new("coder-1"),
            NOW,
        )
        .unwrap();
        let blocked = accept_delivery(
            &mut store,
            &fixture.cas(),
            "company-default",
            &candidate,
            None,
            &user("user-1"),
            &AcceptancePolicy::default(),
            &DomainId::new("acc-1"),
            NOW + 10,
        )
        .unwrap();
        assert_eq!(blocked, DeliveryAcceptance::Blocked("没有本地验证报告"));
        assert!(
            load_delivery(&mut store, &candidate.artifact_id)
                .unwrap()
                .is_none()
        );

        let outcome = record_local_verification(
            &mut store,
            &fixture.cas(),
            "company-default",
            &candidate,
            None,
            &DomainId::new("verifier-1"),
            NOW + 10,
        )
        .unwrap();
        assert!(matches!(outcome, VerificationOutcome::NeedsRevalidation(_)));
        // 即便随后补上一份格式正确的报告，已落库的 NeedsRevision 也不能直接放行；
        // 必须重新走本地验证并再次得到 Verified。
        let later_report = report(&candidate.commit, "verifier-1", &["cargo test"], true);
        let blocked = accept_delivery(
            &mut store,
            &fixture.cas(),
            "company-default",
            &candidate,
            Some(&later_report),
            &user("user-1"),
            &AcceptancePolicy::default(),
            &DomainId::new("acc-1"),
            NOW + 11,
        )
        .unwrap();
        assert_eq!(blocked, DeliveryAcceptance::Blocked("验证未通过或已失效"));
    }

    #[test]
    fn self_authored_report_is_not_independent_evidence() {
        let fixture = Fixture::new();
        let mut store = fixture.store();
        let candidate = register_git_candidate(
            &mut store,
            "company-default",
            &fixture.repo,
            &Fixture::baseline(),
            &DomainId::new("coder-1"),
            NOW,
        )
        .unwrap();
        let self_report = report(&candidate.commit, "coder-1", &["cargo test"], true);
        let outcome = record_local_verification(
            &mut store,
            &fixture.cas(),
            "company-default",
            &candidate,
            Some(&self_report),
            &DomainId::new("coder-1"),
            NOW + 10,
        )
        .unwrap();
        assert!(matches!(outcome, VerificationOutcome::NeedsRevalidation(_)));
        let blocked = accept_delivery(
            &mut store,
            &fixture.cas(),
            "company-default",
            &candidate,
            Some(&self_report),
            &user("user-1"),
            &AcceptancePolicy::default(),
            &DomainId::new("acc-1"),
            NOW + 11,
        )
        .unwrap();
        assert_eq!(blocked, DeliveryAcceptance::Blocked("验证未通过或已失效"));
    }

    #[test]
    fn stale_report_is_rejected_even_when_checks_passed() {
        let fixture = Fixture::new();
        let mut store = fixture.store();
        let candidate = register_git_candidate(
            &mut store,
            "company-default",
            &fixture.repo,
            &Fixture::baseline(),
            &DomainId::new("coder-1"),
            NOW,
        )
        .unwrap();
        let _ = fixture.second_commit();
        let stale = report(&fixture.first_commit, "verifier-1", &["cargo test"], true);
        let blocked = accept_delivery(
            &mut store,
            &fixture.cas(),
            "company-default",
            &candidate,
            Some(&stale),
            &user("user-1"),
            &AcceptancePolicy::default(),
            &DomainId::new("acc-1"),
            NOW + 10,
        )
        .unwrap();
        // 报告本身匹配候选，但未完成验证时仍不得接受。
        assert_eq!(blocked, DeliveryAcceptance::Blocked("验证未通过或已失效"));

        let mismatch = LocalVerificationReport::new(
            fixture.first_commit.clone(),
            DomainId::new("rules-OTHER"),
            DomainId::new("env-local"),
            DomainId::new("verifier-1"),
            vec!["cargo test".to_string()],
            true,
            NOW,
        )
        .unwrap();
        assert_eq!(
            accept_delivery(
                &mut store,
                &fixture.cas(),
                "company-default",
                &candidate,
                Some(&mismatch),
                &user("user-1"),
                &AcceptancePolicy::default(),
                &DomainId::new("acc-1"),
                NOW + 10,
            )
            .unwrap(),
            DeliveryAcceptance::Blocked("报告绑定的提交/规则/环境与候选不一致")
        );
    }

    #[test]
    fn human_acceptance_binds_commit_spec_report_and_survives_restart() {
        let fixture = Fixture::new();
        let baseline = Fixture::baseline();
        let report = fixture.executed_report(NOW + 1);
        let (artifact_id, revision_id) = {
            let mut store = fixture.store();
            let candidate = register_git_candidate(
                &mut store,
                "company-default",
                &fixture.repo,
                &baseline,
                &DomainId::new("coder-1"),
                NOW,
            )
            .unwrap();
            record_local_verification(
                &mut store,
                &fixture.cas(),
                "company-default",
                &candidate,
                Some(&report),
                &DomainId::new("verifier-1"),
                NOW + 2,
            )
            .unwrap();
            let accepted = accept_delivery(
                &mut store,
                &fixture.cas(),
                "company-default",
                &candidate,
                Some(&report),
                &user("user-1"),
                &AcceptancePolicy::default(),
                &DomainId::new("acc-1"),
                NOW + 10,
            )
            .unwrap();
            assert!(matches!(accepted, DeliveryAcceptance::Accepted(_)));
            (candidate.artifact_id, candidate.revision_id)
        };

        // 模拟桌面关闭/重启：丢弃 store，从同一 SQLite 文件重开。
        let mut reopened = fixture.store();
        let saved_binding = reopened
            .transaction()
            .unwrap()
            .candidate_binding(revision_id.as_str())
            .unwrap()
            .expect("重启后应保留候选绑定");
        assert_eq!(
            saved_binding.binding.work_package_revision,
            baseline.work_package_revision
        );
        assert_eq!(saved_binding.binding.input_baseline, baseline.spec_revision);
        let snapshot = load_delivery(&mut reopened, &artifact_id)
            .unwrap()
            .expect("重启后仍可查询交付");
        assert_eq!(snapshot.binding.artifact_revision, revision_id);
        assert_eq!(snapshot.binding.input_baseline, baseline.spec_revision);
        assert_eq!(
            snapshot.binding.work_package_revision,
            baseline.work_package_revision
        );
        assert_eq!(snapshot.binding.verification_rules, baseline.rules_revision);
        assert_eq!(snapshot.binding.target_environment, baseline.environment);
        assert_eq!(snapshot.decision, AcceptanceDecision::Accepted);
        assert_eq!(snapshot.evidence_refs, report.evidence_refs);
        assert!(snapshot.storage_ref.contains(&fixture.first_commit));
        assert_eq!(snapshot.produced_by.as_str(), "coder-1");
    }

    #[test]
    fn acceptance_rejects_report_swapped_after_verification() {
        let fixture = Fixture::new();
        let mut store = fixture.store();
        let candidate = register_git_candidate(
            &mut store,
            "company-default",
            &fixture.repo,
            &Fixture::baseline(),
            &DomainId::new("coder-1"),
            NOW,
        )
        .unwrap();
        let verified = fixture.executed_report(NOW + 1);
        let other = report(&candidate.commit, "verifier-1", &["different check"], true);
        assert!(matches!(
            record_local_verification(
                &mut store,
                &fixture.cas(),
                "company-default",
                &candidate,
                Some(&verified),
                &DomainId::new("verifier-1"),
                NOW + 1
            )
            .unwrap(),
            VerificationOutcome::Verified(_)
        ));
        assert_eq!(
            accept_delivery(
                &mut store,
                &fixture.cas(),
                "company-default",
                &candidate,
                Some(&other),
                &user("user-1"),
                &AcceptancePolicy::default(),
                &DomainId::new("acc-swapped"),
                NOW + 2
            )
            .unwrap(),
            DeliveryAcceptance::Blocked("报告与当前验证记录不一致")
        );
        assert!(
            current_acceptance(&mut store, &candidate.artifact_id)
                .unwrap()
                .is_none()
        );
    }

    #[test]
    fn report_actor_must_match_verifier() {
        let fixture = Fixture::new();
        let mut store = fixture.store();
        let candidate = register_git_candidate(
            &mut store,
            "company-default",
            &fixture.repo,
            &Fixture::baseline(),
            &DomainId::new("coder-1"),
            NOW,
        )
        .unwrap();
        let forged = report(&candidate.commit, "other-verifier", &["cargo test"], true);
        assert!(matches!(
            record_local_verification(
                &mut store,
                &fixture.cas(),
                "company-default",
                &candidate,
                Some(&forged),
                &DomainId::new("verifier-1"),
                NOW + 1
            )
            .unwrap(),
            VerificationOutcome::NeedsRevalidation(_)
        ));
    }

    #[test]
    fn candidate_scope_cannot_be_reused_across_companies_or_projects() {
        let fixture = Fixture::new();
        let mut store = fixture.store();
        let baseline = Fixture::baseline();
        let candidate = register_git_candidate(
            &mut store,
            "company-default",
            &fixture.repo,
            &baseline,
            &DomainId::new("coder-1"),
            NOW,
        )
        .unwrap();
        let before = store
            .transaction()
            .unwrap()
            .latest_verification(candidate.revision_id.as_str())
            .unwrap();
        assert!(matches!(
            register_git_candidate(
                &mut store,
                "company-other",
                &fixture.repo,
                &baseline,
                &DomainId::new("coder-1"),
                NOW + 1
            ),
            Err(CodingIntegrationError::Acceptance(
                AcceptanceStoreError::ScopeMismatch
            ))
        ));
        assert!(matches!(
            register_git_candidate_in_project(
                &mut store,
                "company-default",
                "project-other",
                &fixture.repo,
                &baseline,
                &DomainId::new("coder-1"),
                NOW + 1
            ),
            Err(CodingIntegrationError::Acceptance(
                AcceptanceStoreError::ScopeMismatch
            ))
        ));
        let report = fixture.executed_report(NOW + 2);
        assert!(matches!(
            record_local_verification(
                &mut store,
                &fixture.cas(),
                "company-other",
                &candidate,
                Some(&report),
                &DomainId::new("verifier-1"),
                NOW + 3
            ),
            Err(CodingIntegrationError::CompanyScopeMismatch)
        ));
        assert!(matches!(
            accept_delivery(
                &mut store,
                &fixture.cas(),
                "company-other",
                &candidate,
                Some(&report),
                &user("user-1"),
                &AcceptancePolicy::default(),
                &DomainId::new("acc-other"),
                NOW + 4
            ),
            Err(CodingIntegrationError::CompanyScopeMismatch)
        ));
        assert_eq!(
            store
                .transaction()
                .unwrap()
                .latest_verification(candidate.revision_id.as_str())
                .unwrap(),
            before
        );
        assert!(
            current_acceptance(&mut store, &candidate.artifact_id)
                .unwrap()
                .is_none()
        );
    }

    #[test]
    fn altered_candidate_cannot_change_producer_or_acceptance_binding() {
        let fixture = Fixture::new();
        let mut store = fixture.store();
        let candidate = register_git_candidate(
            &mut store,
            "company-default",
            &fixture.repo,
            &Fixture::baseline(),
            &DomainId::new("coder-1"),
            NOW,
        )
        .unwrap();
        let report = fixture.executed_report(NOW + 1);
        let before = store
            .transaction()
            .unwrap()
            .latest_verification(candidate.revision_id.as_str())
            .unwrap();
        let mut changed_producer = candidate.clone();
        changed_producer.produced_by = DomainId::new("different-producer");
        assert!(matches!(
            record_local_verification(
                &mut store,
                &fixture.cas(),
                "company-default",
                &changed_producer,
                Some(&report),
                &DomainId::new("verifier-1"),
                NOW + 2
            ),
            Err(CodingIntegrationError::CandidateMismatch)
        ));
        let mut changed_binding = candidate.clone();
        changed_binding.binding.work_package_revision = DomainId::new("unapproved-work-package");
        assert!(matches!(
            accept_delivery(
                &mut store,
                &fixture.cas(),
                "company-default",
                &changed_binding,
                Some(&report),
                &user("user-1"),
                &AcceptancePolicy::default(),
                &DomainId::new("acc-forged"),
                NOW + 3
            ),
            Err(CodingIntegrationError::CandidateMismatch)
        ));
        assert_eq!(
            store
                .transaction()
                .unwrap()
                .latest_verification(candidate.revision_id.as_str())
                .unwrap(),
            before
        );
        assert!(
            current_acceptance(&mut store, &candidate.artifact_id)
                .unwrap()
                .is_none()
        );
    }

    #[test]
    fn failed_candidate_binding_rolls_back_artifact_revision_and_pending_record() {
        let fixture = Fixture::new();
        let mut store = fixture.store();
        let mut baseline = Fixture::baseline();
        baseline.environment = DomainId::new("");
        let revision_id = format!("git-{}", fixture.first_commit);
        assert!(
            register_git_candidate(
                &mut store,
                "company-default",
                &fixture.repo,
                &baseline,
                &DomainId::new("coder-1"),
                NOW
            )
            .is_err()
        );
        let uow = store.transaction().unwrap();
        assert!(
            uow.get_artifact(baseline.artifact_id.as_str())
                .unwrap()
                .is_none()
        );
        assert!(uow.get_artifact_revision(&revision_id).unwrap().is_none());
        assert!(uow.candidate_binding(&revision_id).unwrap().is_none());
        assert!(uow.latest_verification(&revision_id).unwrap().is_none());
    }

    #[test]
    fn failed_final_verification_write_rolls_back_started_state() {
        let fixture = Fixture::new();
        let mut store = fixture.store();
        let candidate = register_git_candidate(
            &mut store,
            "company-default",
            &fixture.repo,
            &Fixture::baseline(),
            &DomainId::new("coder-1"),
            NOW,
        )
        .unwrap();
        let report = fixture.executed_report(NOW + 1);
        let blocker = VerificationRecord {
            revision_id: DomainId::new("other-revision"),
            state: VerificationState::Verified,
            actor: DomainId::new("other"),
            reason: "collision fixture".into(),
            evidence_refs: vec![],
            verification_rules: DomainId::new("r"),
            environment: DomainId::new("e"),
            observed_at_ms: NOW,
        };
        let tx = store.transaction().unwrap();
        tx.insert_verification_record(
            &format!(
                "vr-{}-verified-{}",
                candidate.revision_id.as_str(),
                NOW + 11
            ),
            "company-default",
            &blocker,
        )
        .unwrap();
        tx.commit().unwrap();
        assert!(
            record_local_verification(
                &mut store,
                &fixture.cas(),
                "company-default",
                &candidate,
                Some(&report),
                &DomainId::new("verifier-1"),
                NOW + 10
            )
            .is_err()
        );
        let latest = store
            .transaction()
            .unwrap()
            .latest_verification(candidate.revision_id.as_str())
            .unwrap()
            .unwrap();
        assert_eq!(latest.state, VerificationState::Pending);
    }

    #[test]
    fn verification_state_follows_append_order_when_clock_moves_backwards() {
        let fixture = Fixture::new();
        let mut store = fixture.store();
        let candidate = register_git_candidate(
            &mut store,
            "company-default",
            &fixture.repo,
            &Fixture::baseline(),
            &DomainId::new("coder-1"),
            NOW,
        )
        .unwrap();
        let report = fixture.executed_report(NOW - 100);
        assert!(matches!(
            record_local_verification(
                &mut store,
                &fixture.cas(),
                "company-default",
                &candidate,
                Some(&report),
                &DomainId::new("verifier-1"),
                NOW - 10
            )
            .unwrap(),
            VerificationOutcome::Verified(_)
        ));
        let latest = store
            .transaction()
            .unwrap()
            .latest_verification(candidate.revision_id.as_str())
            .unwrap()
            .unwrap();
        assert_eq!(latest.state, VerificationState::Verified);
        let visible = store
            .list_verifications_for_company("company-default")
            .unwrap();
        assert_eq!(
            visible
                .iter()
                .filter(|row| row.revision_id == candidate.revision_id)
                .count(),
            1
        );
        assert_eq!(
            visible
                .iter()
                .find(|row| row.revision_id == candidate.revision_id)
                .unwrap()
                .state,
            VerificationState::Verified
        );
    }

    #[test]
    fn concurrent_verification_starts_allow_only_one_transition() {
        use std::sync::{Arc, Barrier};
        let fixture = Fixture::new();
        let mut store = fixture.store();
        let candidate = register_git_candidate(
            &mut store,
            "company-default",
            &fixture.repo,
            &Fixture::baseline(),
            &DomainId::new("coder-1"),
            NOW,
        )
        .unwrap();
        drop(store);
        let barrier = Arc::new(Barrier::new(2));
        let threads: Vec<_> = (0..2)
            .map(|n| {
                let path = fixture.db.clone();
                let revision = candidate.revision_id.clone();
                let barrier = barrier.clone();
                std::thread::spawn(move || {
                    let mut store = SqliteStore::open(&path, &BodConfig::default()).unwrap();
                    barrier.wait();
                    crate::artifact_acceptance::begin_verification(
                        &mut store,
                        "company-default",
                        &revision,
                        &DomainId::new("verifier-1"),
                        &DomainId::new("rules-r3"),
                        &DomainId::new("env-local"),
                        NOW + 10 + n,
                    )
                    .is_ok()
                })
            })
            .collect();
        assert_eq!(
            threads
                .into_iter()
                .map(|thread| thread.join().unwrap())
                .filter(|success| *success)
                .count(),
            1
        );
    }

    #[test]
    fn acceptance_rejects_report_with_missing_cas_body() {
        let fixture = Fixture::new();
        let mut store = fixture.store();
        let candidate = register_git_candidate(
            &mut store,
            "company-default",
            &fixture.repo,
            &Fixture::baseline(),
            &DomainId::new("coder-1"),
            NOW,
        )
        .unwrap();
        let actual = fixture.executed_report(NOW + 1);
        record_local_verification(
            &mut store,
            &fixture.cas(),
            "company-default",
            &candidate,
            Some(&actual),
            &DomainId::new("verifier-1"),
            NOW + 2,
        )
        .unwrap();
        let cas_ref = actual
            .evidence_refs
            .iter()
            .find_map(|item| item.strip_prefix("cas:"))
            .unwrap();
        let digest = Digest::parse(&format!("sha256:{cas_ref}")).unwrap();
        fs::remove_file(fixture.cas().object_path(&digest)).unwrap();
        assert_eq!(
            accept_delivery(
                &mut store,
                &fixture.cas(),
                "company-default",
                &candidate,
                Some(&actual),
                &user("user-1"),
                &AcceptancePolicy::default(),
                &DomainId::new("acc-missing"),
                NOW + 3
            )
            .unwrap(),
            DeliveryAcceptance::Blocked("验证报告正文缺失或不匹配")
        );
        assert!(
            current_acceptance(&mut store, &candidate.artifact_id)
                .unwrap()
                .is_none()
        );
    }

    #[test]
    fn preauthorized_agent_acceptance_requires_policy_and_report() {
        let fixture = Fixture::new();
        let mut store = fixture.store();
        let candidate = register_git_candidate(
            &mut store,
            "company-default",
            &fixture.repo,
            &Fixture::baseline(),
            &DomainId::new("coder-1"),
            NOW,
        )
        .unwrap();
        let verified_report = fixture.executed_report(NOW + 1);
        record_local_verification(
            &mut store,
            &fixture.cas(),
            "company-default",
            &candidate,
            Some(&verified_report),
            &DomainId::new("verifier-1"),
            NOW + 2,
        )
        .unwrap();

        let strict = accept_delivery(
            &mut store,
            &fixture.cas(),
            "company-default",
            &candidate,
            Some(&verified_report),
            &agent("reviewer-agent"),
            &AcceptancePolicy::default(),
            &DomainId::new("acc-1"),
            NOW + 10,
        )
        .unwrap();
        assert_eq!(strict, DeliveryAcceptance::RequiresHuman);

        let preauthorized = AcceptancePolicy {
            auto_accept_enabled: true,
            required_checks: 1,
            high_risk: false,
            production_write: false,
        };
        let accepted = accept_delivery(
            &mut store,
            &fixture.cas(),
            "company-default",
            &candidate,
            Some(&verified_report),
            &agent("reviewer-agent"),
            &preauthorized,
            &DomainId::new("acc-2"),
            NOW + 11,
        )
        .unwrap();
        assert!(matches!(accepted, DeliveryAcceptance::AutoAccepted(_)));
        let snapshot = load_delivery(&mut store, &candidate.artifact_id)
            .unwrap()
            .unwrap();
        assert_eq!(snapshot.decision, AcceptanceDecision::AutoAccepted);
        assert_eq!(snapshot.acceptance_id.as_str(), "acc-2");

        // 实现者不得以 Agent 身份自批，即便策略允许自动接受。
        let second = fixture.second_commit();
        let next = register_git_candidate(
            &mut store,
            "company-default",
            &fixture.repo,
            &Fixture::baseline(),
            &DomainId::new("coder-1"),
            NOW + 12,
        )
        .unwrap();
        assert_eq!(next.commit, second);
        let self_report = fixture.executed_report(NOW + 13);
        record_local_verification(
            &mut store,
            &fixture.cas(),
            "company-default",
            &next,
            Some(&self_report),
            &DomainId::new("verifier-1"),
            NOW + 13,
        )
        .unwrap();
        let denied = accept_delivery(
            &mut store,
            &fixture.cas(),
            "company-default",
            &next,
            Some(&self_report),
            &agent("coder-1"),
            &preauthorized,
            &DomainId::new("acc-3"),
            NOW + 14,
        );
        assert!(matches!(
            denied,
            Err(CodingIntegrationError::Acceptance(
                AcceptanceStoreError::Domain(
                    crate::domain::artifact::AcceptanceError::SelfApprovalDenied { .. }
                )
            ))
        ));
    }

    #[test]
    fn report_digest_is_deterministic_and_order_independent() {
        let left = report(
            &"a".repeat(40),
            "verifier-1",
            &["cargo test", "fmt", "clippy"],
            true,
        );
        let right = report(
            &"a".repeat(40),
            "verifier-1",
            &["clippy", "fmt", "cargo test"],
            true,
        );
        assert_eq!(left.digest, right.digest);
        assert_eq!(left.report_id, right.report_id);
        assert_eq!(left.checks, vec!["cargo test", "clippy", "fmt"]);
        let changed = report(
            &"a".repeat(40),
            "verifier-1",
            &["cargo test", "fmt", "clippy"],
            false,
        );
        assert_ne!(left.digest, changed.digest);
    }
}
