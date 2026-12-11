//! I-72：两条交付入口共用的规范化层（P8 4.1 / 4.2，design D1）。
//!
//! 两条入口是「外部导入」与「内部研发」。它们的原始事实形状不同：前者从来源修订、
//! 连接器观察与人工补证来；后者还带着内部工作包关联与 Run/Attempt 锚点。规格禁止
//! 把后者当成更高的证据，也禁止因为前者没有内部运行就降级——所以两条入口必须先
//! 归一到**同一组事实**，再交给同一个判定入口。
//!
//! 这一层刻意只做三件事：
//!
//! 1. 把入口特有的字段（内部锚点、工作包关联、来源类别）挡在判定输入之外；
//! 2. 产出 `CoverageEvidence`，它的 `input()` 调 `delivery_tracking::coverage_input`，
//!    不另写一份规范化；
//! 3. `evaluate()` 调 `delivery_tracking::project_target`，最终仍由
//!    `coverage_receipt::judge_coverage` 判定。
//!
//! 「证据等级」在本域就是已覆盖结论的**证据来源**（`CoverageSource`：
//! 观察到的部署 / 授权人工安装）；尚未覆盖时没有等级。它和能力协商里的
//! `EvidenceLevel`（self_declared … independently_verified）不是同一个概念，
//! 不得互相换算——前者说的是「这次覆盖靠什么成立」，后者说的是「能力声明靠什么验证」。

use crate::coverage_receipt::{
    CoverageInput, CoverageSource, CoverageVerdict, VerificationConclusion, judge_coverage,
};
use crate::delivery_link::WorkPackageLink;
use crate::delivery_tracking::{
    ObservationRow, TargetCoverageView, TargetRow, TrackingRow, coverage_input,
    decisive_observation, digest_conflict, evidence_reference, gaps_for, verdict_reason,
};

/// 原始事实来自哪条入口。它是元数据，**不进判定输入**。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DeliveryEntry {
    ExternalImport,
    InternalDevelopment,
}

impl DeliveryEntry {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::ExternalImport => "external-import",
            Self::InternalDevelopment => "internal-development",
        }
    }
}

/// 两条入口归一后共有的事实。没有结论、没有等级——那些都是判定的产物。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CoverageEvidence {
    pub entry: DeliveryEntry,
    pub project_id: String,
    pub target: TargetRow,
    pub observations: Vec<ObservationRow>,
    pub verification: VerificationConclusion,
    /// 本次交付指向的制品修订（最近一次分发）。`None` = 没有分发记录。
    ///
    /// 它**不**来自入口字段：两条入口都可能有分发，也都可以没有。放进共有事实，
    /// 是因为它回答的是「客户那边该装哪个包」，与「这件事谁做的」无关。
    pub delivered_revision: Option<String>,
}

impl CoverageEvidence {
    pub fn from_parts(
        entry: DeliveryEntry,
        project_id: &str,
        target: TargetRow,
        observations: Vec<ObservationRow>,
        verification: VerificationConclusion,
        delivered_revision: Option<&str>,
    ) -> Self {
        Self {
            entry,
            project_id: project_id.to_string(),
            target,
            observations,
            verification,
            delivered_revision: delivered_revision.map(str::to_string),
        }
    }

    /// 唯一的规范化输入。判定侧看到的是同一组字段，与入口无关。
    pub fn input(&self) -> CoverageInput {
        coverage_input(
            &self.project_id,
            &self.target,
            &self.observations,
            self.verification,
            self.delivered_revision.as_deref(),
        )
    }

    /// 唯一的判定路径。摘要冲突、缺口与决定性观察也在这里一起算出。
    pub fn evaluate(&self) -> TargetCoverageView {
        evaluate_from_facts(
            &self.project_id,
            &self.target,
            &self.observations,
            self.verification,
            self.delivered_revision.as_deref(),
        )
    }
}

/// 生产读路径与两条入口共用的判定链：规范化 →（冲突优先）判定 → 缺口 → 决定性观察。
///
/// 这也是 `delivery_tracking::project_target` 的唯一实现。把实现放在这一层而不是读模型里，
/// 是为了让「归一化入口」和「线上读路径」不可能各自长出一套判定。
pub fn evaluate_from_facts(
    project_id: &str,
    target: &TargetRow,
    observations: &[ObservationRow],
    verification: VerificationConclusion,
    delivered_revision: Option<&str>,
) -> TargetCoverageView {
    let input = coverage_input(
        project_id,
        target,
        observations,
        verification,
        delivered_revision,
    );
    // 冲突优先于判定：两份证据互相矛盾时，任何「选一份」的结论都是替人做决定。
    let verdict = match digest_conflict(observations) {
        Some(reason) => CoverageVerdict::PendingVerification { reason },
        None => judge_coverage(&input),
    };
    let gaps = gaps_for(&input, &verdict);
    let decisive = decisive_observation(&verdict, observations);
    TargetCoverageView {
        target: target.clone(),
        reason: verdict_reason(&verdict),
        verdict,
        gaps,
        evidence_revision: decisive.map(|observation| evidence_reference(observation).to_string()),
        observed_at: decisive.map(|observation| observation.observed_at.clone()),
        // 纯事实投影不知道委任是否存在；新鲜度由读路径按委任事实覆盖。
        freshness: crate::delivery_delegation::DisplayFreshness::Fresh,
    }
}

/// 覆盖结论的证据等级：已覆盖时看它是靠观察到的部署还是靠授权人工安装。
/// 未覆盖时没有等级——「待核实」不是一种证据。
pub fn coverage_evidence_level(verdict: &CoverageVerdict) -> Option<&CoverageSource> {
    match verdict {
        CoverageVerdict::Covered { source } => Some(source),
        _ => None,
    }
}

/// 外部导入侧的原始事实。
///
/// `tracking` 只贡献项目 ID：内部锚点（issue/run/attempt）即使后来被补挂上，
/// 也不能改变这条来源已经取得的证据等级。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ExternalImportFacts {
    pub tracking: TrackingRow,
    pub target: TargetRow,
    pub observations: Vec<ObservationRow>,
    pub verification: VerificationConclusion,
    /// 该目标最近一次分发指向的制品修订。外部导入同样可能有分发记录。
    pub delivered_revision: Option<String>,
}

impl ExternalImportFacts {
    pub fn normalize(self) -> CoverageEvidence {
        let Self {
            tracking,
            target,
            observations,
            verification,
            delivered_revision,
        } = self;
        CoverageEvidence::from_parts(
            DeliveryEntry::ExternalImport,
            &tracking.project_id,
            target,
            observations,
            verification,
            delivered_revision.as_deref(),
        )
    }
}

/// 内部研发侧的原始事实：比外部导入多出内部锚点与后补的工作包关联。
///
/// 这两组字段**故意不进** `CoverageEvidence`：它们是「这件事由谁做的」，
/// 不是「客户目标上发生了什么」。让它们进判定，就会出现「同样一份安装包，
/// 内部跑过所以等级更高」——正是规格禁止的第二条。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct InternalDevelopmentFacts {
    pub tracking: TrackingRow,
    pub target: TargetRow,
    pub observations: Vec<ObservationRow>,
    pub verification: VerificationConclusion,
    pub work_packages: Vec<WorkPackageLink>,
    /// 该目标最近一次分发指向的制品修订。
    pub delivered_revision: Option<String>,
}

impl InternalDevelopmentFacts {
    pub fn normalize(self) -> CoverageEvidence {
        let Self {
            tracking,
            target,
            observations,
            verification,
            delivered_revision,
            ..
        } = self;
        CoverageEvidence::from_parts(
            DeliveryEntry::InternalDevelopment,
            &tracking.project_id,
            target,
            observations,
            verification,
            delivered_revision.as_deref(),
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::coverage_receipt::SwitchState;
    use crate::delivery_tracking::{ObservationKind, TrackingState, project_target};

    const PROJECT: &str = "p1";

    fn target() -> TargetRow {
        TargetRow {
            target_id: "t1".to_string(),
            company_id: "c1".to_string(),
            tracking_id: "dt1".to_string(),
            customer_id: "acme".to_string(),
            environment: "prod".to_string(),
            deployment_unit: "web".to_string(),
            acceptance: "冒烟通过".to_string(),
            switch_state: SwitchState::Synced,
            population_known: true,
            created_at_ms: 1,
            updated_at_ms: 1,
        }
    }

    fn tracking(anchored: bool) -> TrackingRow {
        TrackingRow {
            tracking_id: "dt1".to_string(),
            company_id: "c1".to_string(),
            project_id: PROJECT.to_string(),
            title: "登录失败".to_string(),
            requirement: "登录失败".to_string(),
            owner_id: "alice".to_string(),
            state: TrackingState::Open,
            issue_uid: anchored.then(|| "issue-1".to_string()),
            run_uid: anchored.then(|| "run-1".to_string()),
            attempt_id: anchored.then(|| "attempt-1".to_string()),
            resource_version: 1,
            created_at_ms: 1,
            updated_at_ms: 1,
        }
    }

    fn observation(kind: ObservationKind, at_ms: i64, digest: &str) -> ObservationRow {
        ObservationRow {
            observation_id: "o1".to_string(),
            company_id: "c1".to_string(),
            tracking_id: "dt1".to_string(),
            target_id: "t1".to_string(),
            kind,
            content_kind: None,
            source_kind: "connector",
            source_ref: "acme/web#318".to_string(),
            source_revision_id: Some("rev-source-1".to_string()),
            artifact_revision: Some("rev-1".to_string()),
            digest: digest.to_string(),
            revision: "deploy-1".to_string(),
            note: "部署完成".to_string(),
            actor_id: "alice".to_string(),
            authorized: false,
            observed_at: format!("2026-11-21T00:00:{:02}Z", at_ms % 60),
            observed_at_ms: at_ms,
            recorded_at_ms: at_ms,
        }
    }

    fn work_package() -> WorkPackageLink {
        WorkPackageLink {
            tracking_id: "dt1".to_string(),
            work_package_revision: "wp-rev-1".to_string(),
            linked_by: "alice".to_string(),
            linked_at_ms: 1,
        }
    }

    /// I-72 的正例：同一目标、同一部署与验收证据，入口不同不改变任何判定产物。
    #[test]
    fn i_72_both_entries_reach_the_same_verdict_and_level() {
        let deployed = observation(ObservationKind::Deployment, 100, "sha256:abc");
        let mut internal_observation = deployed.clone();
        internal_observation.source_kind = "internal";

        let external = ExternalImportFacts {
            tracking: tracking(false),
            target: target(),
            observations: vec![deployed],
            verification: VerificationConclusion::Passed,
            delivered_revision: Some("rev-1".to_string()),
        }
        .normalize();
        let internal = InternalDevelopmentFacts {
            tracking: tracking(true),
            target: target(),
            observations: vec![internal_observation],
            verification: VerificationConclusion::Passed,
            delivered_revision: Some("rev-1".to_string()),
            work_packages: vec![work_package()],
        }
        .normalize();

        assert_ne!(external.entry, internal.entry, "两条入口必须真的不同");
        assert_eq!(
            external.input(),
            internal.input(),
            "入口字段与内部锚点不得进判定输入"
        );
        assert_eq!(
            external.evaluate().verdict,
            internal.evaluate().verdict,
            "同一证据必须得到逐字相同的结论"
        );
        assert_eq!(
            coverage_evidence_level(&external.evaluate().verdict),
            coverage_evidence_level(&internal.evaluate().verdict)
        );
        assert_eq!(
            coverage_evidence_level(&external.evaluate().verdict).map(|s| s.as_str()),
            Some("observed-deployment")
        );
    }

    /// 没有内部运行不得升级证据等级：内部锚点 + 工作包关联仍只认人工安装的证据。
    #[test]
    fn internal_anchor_does_not_upgrade_manual_install() {
        let mut manual = observation(ObservationKind::ManualEvidence, 100, "sha256:abc");
        manual.authorized = true;
        let external = ExternalImportFacts {
            tracking: tracking(false),
            target: target(),
            observations: vec![manual.clone()],
            verification: VerificationConclusion::Passed,
            delivered_revision: Some("rev-1".to_string()),
        }
        .normalize();
        let internal = InternalDevelopmentFacts {
            tracking: tracking(true),
            target: target(),
            observations: vec![manual],
            verification: VerificationConclusion::Passed,
            delivered_revision: Some("rev-1".to_string()),
            work_packages: vec![work_package()],
        }
        .normalize();

        let external_verdict = external.evaluate().verdict;
        let internal_verdict = internal.evaluate().verdict;
        assert_eq!(external_verdict, internal_verdict);
        assert_eq!(
            coverage_evidence_level(&external_verdict).map(|s| s.as_str()),
            Some("manual-install")
        );
        assert_eq!(
            coverage_evidence_level(&internal_verdict).map(|s| s.as_str()),
            Some("manual-install")
        );
    }

    /// 缺少内部运行不得降级：外部导入的观察部署照样是已覆盖。
    #[test]
    fn absent_internal_run_does_not_lower_coverage() {
        let deployed = observation(ObservationKind::Deployment, 100, "sha256:abc");
        let external = ExternalImportFacts {
            tracking: tracking(false),
            target: target(),
            observations: vec![deployed.clone()],
            verification: VerificationConclusion::Passed,
            delivered_revision: Some("rev-1".to_string()),
        }
        .normalize();
        assert!(external.evaluate().verdict.is_covered());
        assert_eq!(
            coverage_evidence_level(&external.evaluate().verdict).map(|s| s.as_str()),
            Some("observed-deployment")
        );

        let mut internal_observation = deployed;
        internal_observation.source_kind = "internal";
        let internal = InternalDevelopmentFacts {
            tracking: tracking(true),
            target: target(),
            observations: vec![internal_observation],
            verification: VerificationConclusion::Passed,
            delivered_revision: Some("rev-1".to_string()),
            work_packages: vec![work_package()],
        }
        .normalize();
        assert_eq!(external.evaluate().verdict, internal.evaluate().verdict);
    }

    /// 待核实也一样：两条入口停在同一个原因上，且不谎称有证据等级。
    #[test]
    fn pending_verdicts_agree_across_entries() {
        let deployed = observation(ObservationKind::Deployment, 100, "sha256:abc");
        let mut bad_target = target();
        bad_target.switch_state = SwitchState::NotSynced;
        let external = ExternalImportFacts {
            tracking: tracking(false),
            target: bad_target.clone(),
            observations: vec![deployed.clone()],
            verification: VerificationConclusion::Passed,
            delivered_revision: Some("rev-1".to_string()),
        }
        .normalize();
        let mut internal_observation = deployed;
        internal_observation.source_kind = "internal";
        let internal = InternalDevelopmentFacts {
            tracking: tracking(true),
            target: bad_target,
            observations: vec![internal_observation],
            verification: VerificationConclusion::Passed,
            delivered_revision: Some("rev-1".to_string()),
            work_packages: vec![work_package()],
        }
        .normalize();

        assert_eq!(external.evaluate().verdict, internal.evaluate().verdict);
        assert_eq!(external.evaluate().reason, internal.evaluate().reason);
        assert_eq!(coverage_evidence_level(&external.evaluate().verdict), None);
    }

    /// 目标没有验收条件时，两条入口都必须停在待核实，且原因一致。
    ///
    /// 这是列注释（`acceptance` 空串 ⇒ 必然待核实）在实现里的落点。放在两条入口这一层
    /// 验证，是因为「空验收条件」如果只在某一条入口被忽略，会得到「外面说覆盖了、
    /// 里面说没有」的双份结论——正是 I-72 要消灭的东西。
    #[test]
    fn missing_acceptance_keeps_both_entries_pending() {
        let deployed = observation(ObservationKind::Deployment, 100, "sha256:abc");
        let mut bare = target();
        bare.acceptance = String::new();
        let external = ExternalImportFacts {
            tracking: tracking(false),
            target: bare.clone(),
            observations: vec![deployed.clone()],
            verification: VerificationConclusion::Passed,
            delivered_revision: Some("rev-1".to_string()),
        }
        .normalize();
        let mut internal_observation = deployed;
        internal_observation.source_kind = "internal";
        let internal = InternalDevelopmentFacts {
            tracking: tracking(true),
            target: bare,
            observations: vec![internal_observation],
            verification: VerificationConclusion::Passed,
            delivered_revision: Some("rev-1".to_string()),
            work_packages: vec![work_package()],
        }
        .normalize();

        let outer = external.evaluate();
        let inner = internal.evaluate();
        assert_eq!(outer.verdict, inner.verdict, "两条入口同一结论");
        let reason = outer.reason.clone().expect("待核实必须带原因");
        assert!(
            reason.contains("验收条件"),
            "原因要说清是缺验收条件：{reason}"
        );
        assert_eq!(inner.reason, outer.reason, "原因也要一致");
        assert_eq!(coverage_evidence_level(&outer.verdict), None);
    }

    /// 归一化入口与生产读路径共用同一个判定函数：将来有一边私自改判定会红。
    #[test]
    fn evaluation_stays_the_production_read_path() {
        let deployed = observation(ObservationKind::Deployment, 100, "sha256:abc");
        let evidence = CoverageEvidence::from_parts(
            DeliveryEntry::ExternalImport,
            PROJECT,
            target(),
            vec![deployed.clone()],
            VerificationConclusion::Passed,
            None,
        );
        let production = project_target(
            PROJECT,
            &target(),
            &[deployed],
            VerificationConclusion::Passed,
            None,
        );
        assert_eq!(evidence.evaluate(), production);
    }
}
