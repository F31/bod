//! 草稿装配（P8 7.5.3.4 / §11）：把已确认事实组装成可编辑文本，**不外发**。
//!
//! 这个模块只回答四件事，多一件都不做：
//! 1. 证据修订由事实决定，不由调用方声称——没有决定性观察就不能装配草稿，
//!    否则后面的双点重验没有可比的锚（5.3）。
//! 2. 规则摘要来自已有的覆盖判定，不来自模型。模型即使存在也只能起草措辞，
//!    不能改 verdict；所以这里没有任何模型调用点（ADR-0008）。
//! 3. 草稿 ID 由「写了什么」派生，不由「谁在什么时候写的」派生：
//!    同一份内容换操作者、换幂等键仍落到同一行，重放不产生第二份草稿。
//! 4. 已知缺口进摘要，且摘要里不出现「已修复」一类断言——缺口来自事实与人工补充，
//!    两者都必须在草稿正文之外可见。
//!
//! 刻意**没有**的东西：渠道调用、outbox 写入、送达状态。保存草稿只能写出一行
//! `delivery_drafts` 与一条审计；要外发是 `send` 命令的事（7.5.3.5）。

use crate::delivery_api::{CoverageVerdictCode, TargetRef};
use crate::delivery_tracking::TargetCoverageView;

fn joined(entries: &[String]) -> String {
    let borrowed: Vec<&str> = entries.iter().map(String::as_str).collect();
    crate::canonical_json::length_prefixed_parts(&borrowed)
}

/// 草稿装配的拒绝原因。每一条都是「改请求」而不是「重试」。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum DraftError {
    /// 用途空：不知道这份答复要回答什么。
    PurposeRequired,
    /// 收件范围空：没有收件人的草稿不能被审，也不该出现在待发列表里。
    RecipientRequired,
    /// 清单里有空白项；空白引用与空白收件人会让摘要看起来有内容而实际没有。
    EmptyEntry { field: &'static str },
    /// 目标没有决定性证据修订：草稿无法在发送时被重验。
    NoEvidence,
    /// 跟踪项已关闭：关闭后不再装配新草稿（与读侧动作候选同口径）。
    TrackingClosed(String),
}

impl DraftError {
    pub fn code(&self) -> &'static str {
        match self {
            Self::PurposeRequired => "DRAFT_PURPOSE_REQUIRED",
            Self::RecipientRequired => "DRAFT_RECIPIENT_REQUIRED",
            Self::EmptyEntry { .. } => "DRAFT_EMPTY_ENTRY",
            Self::NoEvidence => "DRAFT_NO_EVIDENCE",
            Self::TrackingClosed(_) => "DRAFT_TRACKING_CLOSED",
        }
    }

    pub fn explain(&self) -> String {
        match self {
            Self::PurposeRequired => "草稿需要 --purpose（这份答复的用途）".to_string(),
            Self::RecipientRequired => {
                "草稿需要至少一个 --recipient（收件范围）；没有收件人的草稿不可审".to_string()
            }
            Self::EmptyEntry { field } => format!("{field} 里不能有空白项"),
            Self::NoEvidence => "这个目标还没有决定性证据修订，草稿无从重验。先登记观察，\
                 再重新装配草稿"
                .to_string(),
            Self::TrackingClosed(id) => {
                format!("跟踪项 {id} 已关闭，不再装配新草稿")
            }
        }
    }
}

/// 幂等回执里的命令名。与对象 ID 分开：换命令就是换作业，不是同一件事重放。
pub const COMMAND_CREATE_DRAFT: &str = "create-delivery-draft";

/// 草稿装配命令。`evidence_revision` 与 `gaps` 由存储层按当前事实填入，
/// 调用方给出的同名信息不参与「证据是什么」的决定。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CreateDraftCommand {
    pub idempotency_key: String,
    pub company_id: String,
    pub tracking_id: String,
    pub target: TargetRef,
    pub purpose: String,
    pub recipients: Vec<String>,
    pub references: Vec<String>,
    pub gaps: Vec<String>,
    /// 人工编辑正文；空串表示用规则摘要装配（无模型路径）。
    pub text: String,
    /// 起草者。进审计与草稿行，**不进**草稿 ID——换人写同一份内容不该变成两份草稿。
    pub actor_id: String,
    pub correlation_id: String,
    pub decided_at: String,
    /// 由存储层从决定性观察派生；空串表示还没派生。
    pub evidence_revision: String,
}

impl CreateDraftCommand {
    /// 只校验调用方能给的东西。证据与缺口由存储层校验（`NoEvidence`）。
    pub fn validate(&self) -> Result<(), DraftError> {
        if self.purpose.trim().is_empty() {
            return Err(DraftError::PurposeRequired);
        }
        if self.recipients.is_empty() {
            return Err(DraftError::RecipientRequired);
        }
        for (field, entries) in [
            ("--recipient", &self.recipients),
            ("--reference", &self.references),
            ("--gap", &self.gaps),
        ] {
            if entries.iter().any(|entry| entry.trim().is_empty()) {
                return Err(DraftError::EmptyEntry { field });
            }
        }
        Ok(())
    }

    /// 幂等指纹的输入：包含「写了什么」与「谁写的」，不包含幂等键本身。
    /// 同一把键换正文、换起草人，都属于键被复用而不是重放。
    pub fn payload_fields(&self) -> Vec<(&'static str, String)> {
        let unit = self.target.deployment_unit.as_deref().unwrap_or("");
        vec![
            ("company", self.company_id.clone()),
            ("tracking", self.tracking_id.clone()),
            ("customer", self.target.customer_id.clone()),
            ("environment", self.target.environment.clone()),
            ("unit", unit.to_string()),
            ("purpose", self.purpose.clone()),
            ("recipients", joined(&self.recipients)),
            ("references", joined(&self.references)),
            ("gaps", joined(&self.gaps)),
            ("text", self.text.clone()),
            ("evidence", self.evidence_revision.clone()),
            ("actor", self.actor_id.clone()),
        ]
    }
}

/// 规则摘要：从已有覆盖判定派生，不引入第二个结论来源。
///
/// `gaps` 是「事实缺口 ∪ 人工补充缺口」的并集（存储层合并）；有缺口时摘要只列缺口，
/// 绝不说「已修复」。这是 §11「有缺口不得声称已修复」在文本层的最小落点。
pub fn rule_summary(view: &TargetCoverageView, gaps: &[String]) -> String {
    let verdict = match crate::delivery_tracking::verdict_code(&view.verdict) {
        CoverageVerdictCode::Covered => "已覆盖",
        CoverageVerdictCode::PendingVerification => "待核实",
        CoverageVerdictCode::PendingInstall => "待安装",
        // `verdict_code` 只会产出前三种；这两支是穷尽性保护。若哪天有人把新鲜度
        // 混进判定层，草稿也必须说「陈旧/未知」，不能悄悄回显旧结论。
        CoverageVerdictCode::Stale => "陈旧",
        CoverageVerdictCode::Unknown => "未知",
    };
    let mut lines = vec![format!("结论：{verdict}")];
    if let Some(reason) = &view.reason {
        lines.push(format!("原因：{reason}"));
    }
    lines.push(format!(
        "依据证据修订：{}",
        view.evidence_revision.as_deref().unwrap_or("（无）")
    ));
    if gaps.is_empty() {
        lines.push("已知缺口：无".to_string());
    } else {
        lines.push(format!("已知缺口：{}", gaps.join("、")));
    }
    lines.join("\n")
}

/// 草稿 ID：进 ID 的是「哪份草稿的锚」——公司、跟踪项、目标身份、用途、证据修订。
///
/// 正文/收件人/引用/缺口**不进** ID：它们是同一份草稿的历次修订，改正文应该在同一个
/// draft_id 上把 revision +1，而不是凭空多出一份草稿——否则 `send` 回传「已审那一版」
/// 就找不到落点（DraftResponse 的 revision 语义）。操作者、幂等键、审计关联也不进 ID，
/// 因为那些是「怎么记的」，不是「记的是什么」。
pub fn draft_id(command: &CreateDraftCommand) -> String {
    let unit = command.target.deployment_unit.as_deref().unwrap_or("");
    let parts = [
        "delivery-draft-v2",
        &command.company_id,
        &command.tracking_id,
        &command.target.customer_id,
        &command.target.environment,
        unit,
        &command.purpose,
        &command.evidence_revision,
    ];
    format!(
        "draft-{}",
        crate::canonical_json::length_prefixed_digest(&parts)
    )
}

/// 一次装配的结果。与原样重放的回执同形。
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct CreateDraftOutcome {
    pub draft_id: String,
    pub tracking_id: String,
    pub target_id: String,
    pub revision: u64,
    pub evidence_revision: String,
    pub status: String,
    pub summary: String,
    /// 本次是否真的保存了一版（新草稿或同一草稿 revision +1）；
    /// false 表示内容与已存那一版逐字段相同。
    pub recorded: bool,
    pub replayed: bool,
    /// 跟踪项版本：草稿附着于跟踪项，但不推进它（与观察相同）。
    pub version: u64,
    pub authored_by: String,
    pub created_at: String,
}

impl CreateDraftOutcome {
    /// 回执里的首次结果原样返回，只把 `replayed` 改成 true。
    pub fn replayed_from(detail: &str) -> Result<Self, String> {
        let mut outcome: Self =
            serde_json::from_str(detail).map_err(|err| format!("结果体不是合法 JSON：{err}"))?;
        outcome.replayed = true;
        Ok(outcome)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn command() -> CreateDraftCommand {
        CreateDraftCommand {
            idempotency_key: "key-1".to_string(),
            company_id: "company-default".to_string(),
            tracking_id: "dt-1".to_string(),
            target: TargetRef {
                customer_id: "acme".to_string(),
                environment: "prod".to_string(),
                deployment_unit: Some("web".to_string()),
            },
            purpose: "fixed-notice".to_string(),
            recipients: vec!["ops@acme".to_string()],
            references: vec!["source-1".to_string()],
            gaps: Vec::new(),
            text: String::new(),
            actor_id: "alice".to_string(),
            correlation_id: "req-1".to_string(),
            decided_at: "2026-11-23T10:00:00Z".to_string(),
            evidence_revision: "rev-1".to_string(),
        }
    }

    #[test]
    fn empty_recipients_are_refused() {
        let mut command = command();
        command.recipients.clear();
        assert_eq!(
            command.validate(),
            Err(DraftError::RecipientRequired),
            "没有收件人的草稿不可审"
        );
        assert_eq!(
            DraftError::RecipientRequired.code(),
            "DRAFT_RECIPIENT_REQUIRED"
        );
    }

    #[test]
    fn blank_entries_are_refused() {
        let mut command = command();
        command.references.push("  ".to_string());
        assert_eq!(
            command.validate(),
            Err(DraftError::EmptyEntry {
                field: "--reference"
            })
        );
    }

    #[test]
    fn id_is_the_anchor_not_the_text() {
        let first = command();
        let mut same_anchor = first.clone();
        same_anchor.actor_id = "bob".to_string();
        same_anchor.idempotency_key = "key-2".to_string();
        same_anchor.correlation_id = "req-2".to_string();
        same_anchor.text = "人工改过".to_string();
        same_anchor.recipients.push("second@acme".to_string());
        assert_eq!(draft_id(&first), draft_id(&same_anchor));

        let mut new_evidence = first.clone();
        new_evidence.evidence_revision = "rev-2".to_string();
        assert_ne!(
            draft_id(&first),
            draft_id(&new_evidence),
            "换证据就是另一份草稿"
        );

        let mut new_purpose = first.clone();
        new_purpose.purpose = "correction".to_string();
        assert_ne!(draft_id(&first), draft_id(&new_purpose));
    }

    #[test]
    fn actor_is_in_the_fingerprint_even_though_not_in_the_id() {
        let first = command();
        let mut other_actor = first.clone();
        other_actor.actor_id = "bob".to_string();
        let field = |command: &CreateDraftCommand, name| {
            command
                .payload_fields()
                .into_iter()
                .find(|(key, _)| *key == name)
                .map(|(_, value)| value)
                .expect("字段应存在")
        };
        assert_eq!(field(&first, "evidence"), "rev-1");
        assert_ne!(field(&first, "actor"), field(&other_actor, "actor"));
    }
}
