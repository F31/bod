//! 三证并列，各自留证、不可互推（v1.3.3 规范 §一之一；P8 阶段 3 的读侧）。
//!
//! 三证是：
//!
//! 1. **验收** —— 某个制品版本通过了规定检查（`acceptances`）；
//! 2. **外发与送达** —— 谁通过哪条通道、把哪一版发到了哪里（`delivery_send_intents`
//!    + `outbox_deliveries`）；
//! 3. **目标覆盖** —— 本客户目标上有没有部署/回填证据（`delivery_observations`）。
//!
//! 规范把它们写成**并列**而不是串行蕴含：「三者分别留证」，且「外发结果不能反向证明
//! 目标覆盖」。所以这一层只做一件事：**把三组记录并列摆出来，各自带来源表与不可得原因**。
//! 它不判覆盖——覆盖只有一个判定入口（`coverage_receipt::judge_coverage`，I-72），
//! 这里再算一遍就会长出第二份会漂移的结论。它也**不**给出「可以分发」的结论：
//! 分发还要通道获准与目的地授权（MP04，未实现）。
//!
//! ## 「验收 → 目标」为什么只能是候选匹配
//!
//! `acceptances.target_environment` 是一个环境标识（`DomainId`），而
//! `delivery_targets.environment` 的列注释写明「客户侧命名，**不要求全局唯一**」。
//! 两者之间没有外键，也没有绑定表。唯一可用的对齐规则是：
//!
//! * 项目对齐：`acceptances.artifact_id → artifacts.project_id` 与跟踪项的项目相同
//!   （既有先例：`store::artifact::list_project_acceptances` 就是这么 JOIN 的）；
//! * 环境对齐：`acceptances.target_environment == delivery_targets.environment`。
//!
//! 于是「这条验收属于本项目哪个目标」只在**同一项目内同一环境只有一个目标**时可唯一
//! 恢复；同一环境有多个目标（不同客户、或不同部署单元）时，验收记录只能定位到一个
//! **候选集合**。这时本模块报 `Ambiguous` 并给出候选数，**不挑一个**——挑一个就是把
//! 「无法确定」伪装成「已确定」。这不满足架构 §15 对「可唯一恢复」的要求，所以正式分发
//! 仍不得拿验收记录充当目标绑定；那需要 MP04 的目的地授权。
//!
//! ## 「送达 → 目标」为什么能唯一恢复
//!
//! `outbox_deliveries` 的主键头是 `event_or_command_id`，发送命令写入的值就是
//! `send_intent_id`；而 `026` 的 `delivery_send_intent_bindings` 把每条意图绑到唯一目标。
//! 两跳都是不可变引用（意图不改目标、绑定是主键唯一），属于 §15 认可的
//! 「通过不可变、可验证的引用恢复」。这条链路是 `026` 顺带打开的，不是另造的。

use crate::delivery_tracking::{ObservationKind, TargetRow};

/// 三证之一。顺序与规范书写顺序一致，渲染与 JSON 都按它来。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum EvidenceLeg {
    /// 制品验收：某个版本通过了规定检查。
    Acceptance,
    /// 外发与送达：授权、通道、目的地与出站状态。
    Dispatch,
    /// 目标覆盖：本客户目标上的部署或授权补证。
    Deployment,
}

impl EvidenceLeg {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Acceptance => "acceptance",
            Self::Dispatch => "dispatch",
            Self::Deployment => "deployment",
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::Acceptance => "验收",
            Self::Dispatch => "送达",
            Self::Deployment => "部署",
        }
    }

    /// 这组证据的权威来源。输出里必须带上：没有来源的证据无法被复核。
    pub fn source_table(self) -> &'static str {
        match self {
            Self::Acceptance => "acceptances",
            // 送达证据横跨两表：意图记「谁受理了哪一版」，出站台账记「发往哪里、结果如何」。
            // 只写其中一张都会让人以为另一半不存在。
            Self::Dispatch => "delivery_send_intents + outbox_deliveries",
            Self::Deployment => "delivery_observations",
        }
    }
}

/// 一组证据的可得性。
///
/// 刻意不用 `Ok/Failed` 那种说法：这里没有失败，只有「有没有、能不能确定归属于本目标」。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum EvidenceAvailability {
    /// 找到了**能唯一归到本目标**的记录。
    ///
    /// 只表示有记录，**不表示要求的效果已经达成**：送达证据是不是送达，看它自己的
    /// 出站状态，而不是看这一格是不是 `Found`。
    Found,
    /// 查过了，确实没有这样的记录。
    Absent,
    /// 有候选记录，但无法唯一确定是否属于本目标。按规范**不得任选一个**。
    Ambiguous,
}

impl EvidenceAvailability {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Found => "found",
            Self::Absent => "absent",
            Self::Ambiguous => "ambiguous",
        }
    }

    pub fn is_found(self) -> bool {
        self == Self::Found
    }
}

/// 一条证据引用：稳定 ID + 给不看库的人读的细节。
///
/// `detail` 是**呈现**，不参与任何判定：把它当结论用，等于又造了一份会漂移的结论。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EvidenceRef {
    pub id: String,
    pub detail: String,
}

impl EvidenceRef {
    pub fn new(id: impl Into<String>, detail: impl Into<String>) -> Self {
        Self {
            id: id.into(),
            detail: detail.into(),
        }
    }
}

/// 一组证据。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LegEvidence {
    pub leg: EvidenceLeg,
    pub availability: EvidenceAvailability,
    /// 候选或命中的记录，按时间倒序（最新在前）。
    pub refs: Vec<EvidenceRef>,
    /// 不可得或不可唯一确定的原因。`Found` 时也可能有值（例如候选只剩一个的理由）。
    pub reason: Option<String>,
}

impl LegEvidence {
    pub fn found(leg: EvidenceLeg, refs: Vec<EvidenceRef>, note: Option<String>) -> Self {
        Self {
            leg,
            availability: EvidenceAvailability::Found,
            refs,
            reason: note,
        }
    }

    pub fn absent(leg: EvidenceLeg, reason: impl Into<String>) -> Self {
        Self {
            leg,
            availability: EvidenceAvailability::Absent,
            refs: Vec::new(),
            reason: Some(reason.into()),
        }
    }

    pub fn ambiguous(leg: EvidenceLeg, reason: impl Into<String>, refs: Vec<EvidenceRef>) -> Self {
        Self {
            leg,
            availability: EvidenceAvailability::Ambiguous,
            refs,
            reason: Some(reason.into()),
        }
    }
}

/// 一个客户目标上的三证投影。
///
/// 字段刻意是三个并列的具名字段而不是 `Vec<LegEvidence>`：三证是**固定的三样**，
/// 用向量就会有人往里加第四样，而第四样必然是某个结论。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TargetEvidenceView {
    pub company_id: String,
    pub project_id: String,
    pub tracking_id: String,
    pub target: TargetRow,
    pub acceptance: LegEvidence,
    pub dispatch: LegEvidence,
    pub deployment: LegEvidence,
}

impl TargetEvidenceView {
    pub fn legs(&self) -> [&LegEvidence; 3] {
        [&self.acceptance, &self.dispatch, &self.deployment]
    }

    /// 三组记录都在。**这不是「可以分发」**：分发还要通道获准与目的地授权，
    /// 也不是「已覆盖」：覆盖只有一个判定入口。
    pub fn all_found(&self) -> bool {
        self.legs().iter().all(|leg| leg.availability.is_found())
    }

    /// 文本呈现。给本机操作者看，逐组列出可得的与不可得的原因。
    pub fn render(&self) -> String {
        use std::fmt::Write as _;

        let mut out = String::new();
        let unit = if self.target.deployment_unit.is_empty() {
            "整个环境".to_string()
        } else {
            self.target.deployment_unit.clone()
        };
        let _ = writeln!(
            out,
            "三证并列（各自留证，不可互推）：{}/{} → {}/{}（{}）",
            self.company_id,
            self.tracking_id,
            self.target.customer_id,
            self.target.environment,
            unit
        );
        let _ = writeln!(out, "目标 {}\n", self.target.target_id);

        for leg in self.legs() {
            let _ = writeln!(
                out,
                "{}（{}）{}",
                leg.leg.label(),
                leg.leg.source_table(),
                match leg.availability {
                    EvidenceAvailability::Found => format!("found {} 条", leg.refs.len()),
                    EvidenceAvailability::Absent => "absent".to_string(),
                    EvidenceAvailability::Ambiguous =>
                        format!("ambiguous {} 条候选", leg.refs.len()),
                }
            );
            for reference in &leg.refs {
                let _ = writeln!(out, "  {}  {}", reference.id, reference.detail);
            }
            if let Some(reason) = &leg.reason {
                let _ = writeln!(out, "  依据：{reason}");
            }
            out.push('\n');
        }

        if self.all_found() {
            let _ = writeln!(
                out,
                "三组记录都在。这不等于「可以分发」（还要通道获准与目的地授权），\
                 也不等于「已覆盖」（覆盖结论见 `bod tracking --id`）。"
            );
        } else {
            let missing: Vec<&str> = self
                .legs()
                .iter()
                .filter(|leg| !leg.availability.is_found())
                .map(|leg| leg.leg.label())
                .collect();
            let _ = writeln!(
                out,
                "缺口：{}。三证不可互推——某一组在，不能替另一组补上。",
                missing.join("、")
            );
        }
        out
    }

    /// 机器可读形态。
    ///
    /// 不并进 `GET /api/v1/delivery-tracking/{id}` 的冻结响应体：那个形状在 2.2 已冻结，
    /// 加字段等于改契约；而三证的第一读者是**本机操作者**（与 `bod tracking --id` 同源），
    /// 跨主体视角要等 §34.12 的主体判定落地。
    pub fn to_json(&self) -> serde_json::Value {
        let leg = |leg: &LegEvidence| {
            serde_json::json!({
                "leg": leg.leg.as_str(),
                "source_table": leg.leg.source_table(),
                "availability": leg.availability.as_str(),
                "reason": leg.reason,
                "refs": leg
                    .refs
                    .iter()
                    .map(|reference| serde_json::json!({
                        "id": reference.id,
                        "detail": reference.detail,
                    }))
                    .collect::<Vec<_>>(),
            })
        };
        serde_json::json!({
            "company_id": self.company_id,
            "project_id": self.project_id,
            "tracking_id": self.tracking_id,
            "target": {
                "target_id": self.target.target_id,
                "customer_id": self.target.customer_id,
                "environment": self.target.environment,
                "deployment_unit": if self.target.deployment_unit.is_empty() {
                    serde_json::Value::Null
                } else {
                    serde_json::Value::String(self.target.deployment_unit.clone())
                },
            },
            "acceptance": leg(&self.acceptance),
            "dispatch": leg(&self.dispatch),
            "deployment": leg(&self.deployment),
            "all_found": self.all_found(),
        })
    }
}

/// 部署证的记录里，哪些算「声称已经装上了」。
///
/// 回滚不算：`delivery_observations` 的注释写明「回滚是新的观察，不是把部署观察改判为
/// 失败」，它证明「曾经装过、又被撤下」。若只剩回滚，部署证就是**没有**——报 `Absent`，
/// 而不是靠一条回滚把这一格点亮。
pub fn asserts_installed(kind: ObservationKind) -> bool {
    matches!(
        kind,
        ObservationKind::Deployment | ObservationKind::ManualEvidence
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::coverage_receipt::SwitchState;

    fn target() -> TargetRow {
        TargetRow {
            target_id: "t-1".to_string(),
            company_id: "company-default".to_string(),
            tracking_id: "dt-1".to_string(),
            customer_id: "acme".to_string(),
            environment: "prod".to_string(),
            deployment_unit: String::new(),
            acceptance: "冒烟通过".to_string(),
            switch_state: SwitchState::Synced,
            population_known: true,
            created_at_ms: 1,
            updated_at_ms: 1,
        }
    }

    fn view(
        acceptance: LegEvidence,
        dispatch: LegEvidence,
        deployment: LegEvidence,
    ) -> TargetEvidenceView {
        TargetEvidenceView {
            company_id: "company-default".to_string(),
            project_id: "project-1".to_string(),
            tracking_id: "dt-1".to_string(),
            target: target(),
            acceptance,
            dispatch,
            deployment,
        }
    }

    /// 三证齐全只说明「三组记录都在」，不得据此说成可以分发或已覆盖。
    #[test]
    fn all_found_is_only_about_records_not_about_being_covered() {
        let found = |leg| LegEvidence::found(leg, vec![EvidenceRef::new("x-1", "d")], None);
        let three = view(
            found(EvidenceLeg::Acceptance),
            found(EvidenceLeg::Dispatch),
            found(EvidenceLeg::Deployment),
        );
        assert!(three.all_found());
        let text = three.render();
        assert!(text.contains("不等于「可以分发」"), "{text}");
        assert!(text.contains("不等于「已覆盖」"), "{text}");
        // 一组在、另两组缺：缺口必须按缺口报，而不是被「有一组了」盖过去。
        let partial = view(
            found(EvidenceLeg::Acceptance),
            found(EvidenceLeg::Dispatch),
            LegEvidence::absent(EvidenceLeg::Deployment, "没有部署观察"),
        );
        assert!(!partial.all_found());
        let text = partial.render();
        assert!(text.contains("缺口：部署"), "{text}");
    }

    /// 回滚不算「装上了」。只有回滚时部署证是「没有」，不是「有」。
    #[test]
    fn a_rollback_observation_does_not_light_up_the_deployment_leg() {
        assert!(asserts_installed(ObservationKind::Deployment));
        assert!(asserts_installed(ObservationKind::ManualEvidence));
        assert!(!asserts_installed(ObservationKind::Rollback));
    }

    /// 不可唯一确定时必须是 `Ambiguous`，且 JSON 里不能出现一个被挑出来的「唯一」。
    #[test]
    fn ambiguity_is_reported_as_ambiguity_not_as_a_pick() {
        let leg = LegEvidence::ambiguous(
            EvidenceLeg::Acceptance,
            "同一项目同一环境有 2 个目标",
            vec![EvidenceRef::new("acc-1", "artifact=repo-x")],
        );
        assert_eq!(leg.availability.as_str(), "ambiguous");
        assert!(!leg.availability.is_found());
        let json = leg_json(&leg);
        assert_eq!(json["acceptance"]["availability"], "ambiguous");
        assert_eq!(
            json["acceptance"]["refs"]
                .as_array()
                .expect("refs 是数组")
                .len(),
            1
        );
        // 其他两组仍各自如实为空：模糊的验收不替它们补位。
        assert_eq!(json["dispatch"]["availability"], "absent");
        assert_eq!(json["deployment"]["availability"], "absent");
    }

    fn leg_json(leg: &LegEvidence) -> serde_json::Value {
        let view = view(
            leg.clone(),
            LegEvidence::absent(EvidenceLeg::Dispatch, "没有发送意图"),
            LegEvidence::absent(EvidenceLeg::Deployment, "没有部署观察"),
        );
        view.to_json()
    }

    /// 枚举与字符串的一一对应：输出给人和给机器用的是同一套取值。
    #[test]
    fn leg_and_availability_codes_are_the_documented_ones() {
        assert_eq!(EvidenceLeg::Acceptance.as_str(), "acceptance");
        assert_eq!(EvidenceLeg::Dispatch.as_str(), "dispatch");
        assert_eq!(EvidenceLeg::Deployment.as_str(), "deployment");
        assert_eq!(EvidenceAvailability::Found.as_str(), "found");
        assert_eq!(EvidenceAvailability::Absent.as_str(), "absent");
        assert_eq!(EvidenceAvailability::Ambiguous.as_str(), "ambiguous");
    }
}
