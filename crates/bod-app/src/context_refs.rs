//! 待决与接续的上下文引用（P2 任务 3.1 的前置）。
//!
//! 五个可选字段——`decision_ref` / `mandate_ref` / `session_ref` / `source_event_id` /
//! `milestone`——在这一版**不参与任何判定**。它们只回答一件事：「这条东西引自哪儿」。
//!
//! 三条刻意的取舍：
//!
//! 1. **与安全判定字段不混写。** `authority_epoch` / `expires_at` / `policy_version` 是
//!    「谁有权、何时失效、按哪版策略」，这五个是「指向哪条决定、哪份委任、哪个会话」。
//!    混在同一组字段里，读的人会把「引用了某份委任」读成「持有该委任的授权」。
//! 2. **缺字段是 `None`，不是空串。** 「旧记录没这一列」与「登记了但是空的」在界面上
//!    含义不同：前者是未知，后者是没有。库层用空串存（与 `artifacts.milestone` 一致），
//!    读出来统一折成 `None`。
//! 3. **不认识的 schema 版本不装作没看见。** 读到高于本版本能解释的版本时返回
//!    [`ContextRefState::Unsupported`]，读面据此降级。新版本可能带着本版本不理解的约束，
//!    忽略它等于让约束静默消失。
//!
//! 这一层只做值判断，不碰库；写入与读回在 [`crate::store::context_refs`]。

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

/// 本版本能解释的最高 schema 版本。
///
/// 判据不是「等于」而是「不高于」：低版本记录仍可读（缺的字段折成 `None`），
/// 只有更高版本才降级——这样加字段不必强制回填历史。
pub const SUPPORTED_SCHEMA_VERSION: i64 = 1;

/// 待决条目（`workbench_ia::DecisionItem.id`）。
pub const SUBJECT_DECISION: &str = "decision";
/// 接续快照里的未知动作（`resume_inspect::ResumeUnknownAction.event_or_command_id`）。
pub const SUBJECT_RESUME_ACTION: &str = "resume-action";

/// 主体类型是否被本版本认识。
///
/// 不认识就不能当成「没有引用」处理：那会把一个不认识的引用面读成「什么都没登记」。
pub fn is_known_subject_kind(kind: &str) -> bool {
    matches!(kind, SUBJECT_DECISION | SUBJECT_RESUME_ACTION)
}

/// 接续未知动作的主体标识。
///
/// 一条未知动作是「某次外发发往某个目的地」，**两个键缺一不可**：同一个
/// `event_or_command_id` 可能发往两个目的地（一次答复走两个渠道），那是两条动作。
/// 只用事件标识做主体，两条会共享同一份引用——其中一条补了引用，另一条会被顺带点亮。
///
/// 分隔符用 `|`：业务标识（意图 / 通道标识）的字符集里没有它，不需要转义。
pub fn resume_action_subject_id(event_or_command_id: &str, destination_id: &str) -> String {
    format!("{event_or_command_id}|{destination_id}")
}

/// 读面的状态。`Absent` 与 `Present` 必须分开：前者是「宿主查过，没有登记」，
/// 后者是「登记了」。把两者都写成空结构，界面就无法区分「旧记录」与「登记为空」。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "kebab-case")]
pub enum ContextRefState {
    Absent,
    Present,
    Unsupported,
}

/// 一条对象的上下文引用（读面形态）。
///
/// 五个字段平铺、各自可选：这样前端拿到的就是「哪几项有值」，不必再解一层嵌套；
/// `skip_serializing_if` 让缺项整个键都不出现，前端 `undefined` 即「未知」。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct ContextRefView {
    /// `absent` / `present` / `unsupported`。
    pub state: ContextRefState,
    /// 登记时写入方声明的版本。`Absent` 时没有意义，故缺省不出现。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub schema_version: Option<i64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub decision_ref: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub mandate_ref: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub session_ref: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub source_event_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub milestone: Option<String>,
}

impl ContextRefView {
    /// 宿主查过，这条对象没有登记过引用（多数旧记录都是这一态）。
    pub fn absent() -> Self {
        Self {
            state: ContextRefState::Absent,
            schema_version: None,
            decision_ref: None,
            mandate_ref: None,
            session_ref: None,
            source_event_id: None,
            milestone: None,
        }
    }

    /// 登记了，且版本在本版本能解释的范围内。空串折成 `None`。
    pub fn present(schema_version: i64, columns: ContextRefColumns<'_>) -> Self {
        let fold = |value: &str| {
            let trimmed = value.trim();
            (!trimmed.is_empty()).then(|| trimmed.to_string())
        };
        Self {
            state: ContextRefState::Present,
            schema_version: Some(schema_version),
            decision_ref: fold(columns.decision_ref),
            mandate_ref: fold(columns.mandate_ref),
            session_ref: fold(columns.session_ref),
            source_event_id: fold(columns.source_event_id),
            milestone: fold(columns.milestone),
        }
    }

    /// 登记了，但版本高于本版本能解释的。带上版本号，让读者知道缺的是什么。
    pub fn unsupported(schema_version: i64) -> Self {
        Self {
            state: ContextRefState::Unsupported,
            schema_version: Some(schema_version),
            decision_ref: None,
            mandate_ref: None,
            session_ref: None,
            source_event_id: None,
            milestone: None,
        }
    }

    /// 这一态是否要求读面降级（只读 / 待决），而不是照常处理。
    ///
    /// 只有 `Unsupported` 要求降级：`Absent` 是「本来就没有」，不是「有但读不懂」。
    pub fn requires_degrade(&self) -> bool {
        self.state == ContextRefState::Unsupported
    }
}

/// 库里读到的一行原始列（空串表示没有）。放在这里而不是 store，是为了让
/// 「空串 → `None`」这条折法只有一处。
pub struct ContextRefColumns<'a> {
    pub decision_ref: &'a str,
    pub mandate_ref: &'a str,
    pub session_ref: &'a str,
    pub source_event_id: &'a str,
    pub milestone: &'a str,
}

impl ContextRefColumns<'_> {
    /// 五项都没填。写入方要登记的是一次「有引用」的记录，全空没有信息量。
    pub fn is_empty(&self) -> bool {
        [
            self.decision_ref,
            self.mandate_ref,
            self.session_ref,
            self.source_event_id,
            self.milestone,
        ]
        .iter()
        .all(|value| value.trim().is_empty())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn columns(
        decision_ref: &'static str,
        mandate_ref: &'static str,
        session_ref: &'static str,
        source_event_id: &'static str,
        milestone: &'static str,
    ) -> ContextRefColumns<'static> {
        ContextRefColumns {
            decision_ref,
            mandate_ref,
            session_ref,
            source_event_id,
            milestone,
        }
    }

    #[test]
    fn absent_and_present_are_different_states_not_empty_structs() {
        let absent = ContextRefView::absent();
        assert_eq!(absent.state, ContextRefState::Absent);
        assert!(absent.decision_ref.is_none());
        // 没有登记与登记为空必须能分开：后者仍是 `Present`，只是五项都没值。
        let present = ContextRefView::present(1, columns("", "", "", "", ""));
        assert_eq!(present.state, ContextRefState::Present);
        assert_eq!(present.schema_version, Some(1));
        assert!(present.decision_ref.is_none());
        assert_ne!(absent.state, present.state);
    }

    #[test]
    fn blank_columns_fold_to_none_and_values_are_trimmed() {
        let view = ContextRefView::present(
            SUPPORTED_SCHEMA_VERSION,
            columns("dec-1", "  ", "sess-9", "", "ms-3"),
        );
        assert_eq!(view.decision_ref.as_deref(), Some("dec-1"));
        // 空白字符串不是「有值」：否则界面会把「填了空格」显示成一个引用。
        assert!(view.mandate_ref.is_none());
        assert_eq!(view.session_ref.as_deref(), Some("sess-9"));
        assert!(view.source_event_id.is_none());
        assert_eq!(view.milestone.as_deref(), Some("ms-3"));
    }

    #[test]
    fn only_unsupported_requires_degrade() {
        assert!(!ContextRefView::absent().requires_degrade());
        assert!(
            !ContextRefView::present(1, columns("d", "", "", "", "")).requires_degrade(),
            "认识了就不该降级"
        );
        let future = ContextRefView::unsupported(SUPPORTED_SCHEMA_VERSION + 1);
        assert!(future.requires_degrade());
        assert_eq!(future.schema_version, Some(SUPPORTED_SCHEMA_VERSION + 1));
        // 不认识的版本不给字段值：给一半比不给更容易被误读成完整记录。
        assert!(future.decision_ref.is_none());
    }

    #[test]
    fn unknown_subject_kind_is_not_treated_as_absent() {
        assert!(is_known_subject_kind(SUBJECT_DECISION));
        assert!(is_known_subject_kind(SUBJECT_RESUME_ACTION));
        assert!(
            !is_known_subject_kind("something-else"),
            "不认识的主体类型必须被拒，不能静默当成「没有引用」"
        );
    }

    #[test]
    fn all_blank_columns_report_empty() {
        assert!(columns("", " ", "", "", "").is_empty());
        assert!(!columns("", "", "", "", "ms-1").is_empty());
    }

    #[test]
    fn resume_action_subject_keeps_event_and_destination_together() {
        // 同一个事件发往两个目的地是两条动作。只用事件标识做主体，两条会共享
        // 同一份引用——这条用例就是那次串味的回归守卫。
        let acme = resume_action_subject_id("si-1", "channel-acme");
        let other = resume_action_subject_id("si-1", "other-channel");
        assert_ne!(acme, other);
        assert_eq!(acme, "si-1|channel-acme");
        // 反向：不同事件发往同一目的地也不该合并。
        assert_ne!(acme, resume_action_subject_id("si-2", "channel-acme"));
    }
}
