//! 待决的五节点时间线（客户端设计 v0.6 §3.2、规范 v1.6.1 §二之五·2）。
//!
//! 这里只做一件事：**按证据推进节点**。五格分别是问题已登记、答复已裁定、已送达、
//! 执行已接续、结果已核验；缺证据的格子停在 `pending`，不写成功。
//!
//! 最容易说错的一格是「已送达」：宿主受理了一条决定，只能推进「答复已裁定」，
//! 不能顺手把「已送达」「执行已接续」「结果已核验」一起点亮。那些格子各自要
//! 对端回执、接续观察与核验结论。`build` 的入参把四类证据分成四个独立字段，
//! 就是为了让「拿宿主回执冒充送达」在类型上做不到。
//!
//! 本模块不读库、不判权限；装配由 `workbench_ia` 负责，判定顺序保持在一处。

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

/// 五个节点的稳定标识与顺序。前端按 `id` 取格子，不按数组下标猜含义。
pub const NODE_IDS: [&str; 5] = [
    "issue-registered",
    "decision-resolved",
    "delivered",
    "execution-resumed",
    "result-verified",
];

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "kebab-case")]
pub enum TimelineNodeState {
    /// 有对应证据，节点成立。
    Confirmed,
    /// 缺证据或只有上游证据：显示待确认，不显示成功。
    Pending,
    /// 被拒绝、撤销或新修订取代：旧答复停止投递。
    Terminated,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct TimelineNode {
    pub id: String,
    pub title: String,
    pub state: TimelineNodeState,
    /// 业务时间；没有就留空并由 `detail` 说明「时间未知」，不填当前时间冒充。
    pub at: String,
    /// 来源**类别**，不是主体姓名、设备标识或地址。
    pub source: String,
    /// 这一格能证明什么、不能证明什么。
    pub scope: String,
    pub detail: String,
}

impl TimelineNode {
    fn pending(id: &str, title: &str, scope: &str, detail: &str) -> Self {
        Self {
            id: id.to_string(),
            title: title.to_string(),
            state: TimelineNodeState::Pending,
            at: String::new(),
            source: String::new(),
            scope: scope.to_string(),
            detail: detail.to_string(),
        }
    }
}

/// 一格证据。四类证据彼此独立，不能互相顶替。
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct TimelineEvidence {
    /// 人读时间。空表示「来源没给时间」，节点仍可成立，但 `at` 保持空。
    pub at: String,
    /// 来源类别。
    pub source: String,
    /// 证明范围。
    pub scope: String,
    /// 可回查的句柄（只写受控引用，不写客户材料）。
    pub reference: String,
}

/// 终止结局：拒绝、撤销或被新修订取代。
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct TimelineTerminal {
    pub reason: String,
    pub at: String,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct TimelineInput {
    pub decision_id: String,
    pub registered_at: String,
    pub resolution: Option<TimelineEvidence>,
    pub delivery: Option<TimelineEvidence>,
    pub execution: Option<TimelineEvidence>,
    pub verification: Option<TimelineEvidence>,
    pub terminal: Option<TimelineTerminal>,
}

const TITLES: [&str; 5] = [
    "问题已登记",
    "答复已裁定",
    "已送达",
    "执行已接续",
    "结果已核验",
];

/// 从证据装配五个节点。顺序固定，节点数恒为五；缺证据的格子明写待确认。
pub fn build(input: &TimelineInput) -> Vec<TimelineNode> {
    let mut nodes = Vec::with_capacity(NODE_IDS.len());

    // 登记：条目能被读出来，本身就证明它已被登记；时间缺失仍要让这一格说清。
    nodes.push(TimelineNode {
        id: NODE_IDS[0].to_string(),
        title: TITLES[0].to_string(),
        state: TimelineNodeState::Confirmed,
        at: input.registered_at.clone(),
        source: "宿主待决队列".to_string(),
        scope: "只证明这条待决已登记在宿主，不证明已有人答复".to_string(),
        detail: if input.registered_at.trim().is_empty() {
            "登记时间未知（宿主未给出）".to_string()
        } else {
            format!("待决 {}", input.decision_id)
        },
    });

    let slots = [
        (
            NODE_IDS[1],
            TITLES[1],
            &input.resolution,
            "宿主受理的有效决定",
            "只证明宿主受理了这条决定，不证明对端已收到或已执行",
            "尚未有宿主受理的有效决定",
        ),
        (
            NODE_IDS[2],
            TITLES[2],
            &input.delivery,
            "对端送达回执",
            "只证明对端回执存在，不证明内容已被执行",
            "只有宿主受理，没有对端送达回执；不把受理写成送达",
        ),
        (
            NODE_IDS[3],
            TITLES[3],
            &input.execution,
            "执行接续观察",
            "只证明观察到后续动作，不证明结果已核验",
            "尚未观察到执行接续（缺节点显示待确认）",
        ),
        (
            NODE_IDS[4],
            TITLES[4],
            &input.verification,
            "核验结论",
            "只证明这条目标有核验结论，不代替客户验收",
            "结果核验未知（没有可核对的结论）",
        ),
    ];

    for (id, title, evidence, fallback_source, scope, missing) in slots {
        match evidence {
            Some(value) => nodes.push(TimelineNode {
                id: id.to_string(),
                title: title.to_string(),
                state: TimelineNodeState::Confirmed,
                at: value.at.clone(),
                source: if value.source.trim().is_empty() {
                    fallback_source.to_string()
                } else {
                    value.source.clone()
                },
                scope: if value.scope.trim().is_empty() {
                    scope.to_string()
                } else {
                    value.scope.clone()
                },
                detail: if value.reference.trim().is_empty() {
                    "有证据，但宿主未给出可回查句柄".to_string()
                } else {
                    format!("证据：{}", value.reference)
                },
            }),
            None => nodes.push(TimelineNode::pending(id, title, scope, missing)),
        }
    }

    // 终止只截断「旧答复」：登记与已受理的决定留在历史里，后面的格子不再往前走。
    if let Some(terminal) = &input.terminal {
        let reason = terminal.reason.trim();
        let reason = if reason.is_empty() {
            "宿主未给出终止原因"
        } else {
            reason
        };
        for node in nodes.iter_mut().skip(2) {
            node.state = TimelineNodeState::Terminated;
            node.at.clear();
            node.source.clear();
            node.detail = format!("已终止：{reason}；旧答复停止投递，不继续往下推进");
        }
    }

    nodes
}

/// 一行结论。它只描述节点事实，不给界面编「已完成」。
pub fn headline(nodes: &[TimelineNode]) -> String {
    if nodes.len() != NODE_IDS.len() {
        return "时间线不可得（节点数不等于五）".to_string();
    }
    if nodes
        .iter()
        .any(|node| node.state == TimelineNodeState::Terminated)
    {
        return "已终止：旧答复停止投递，后续进度待核对".to_string();
    }
    let resolved = nodes[1].state == TimelineNodeState::Confirmed;
    let pending_tail = nodes[2..]
        .iter()
        .any(|node| node.state == TimelineNodeState::Pending);
    if resolved && pending_tail {
        return "已答复，接续待确认".to_string();
    }
    if nodes[2..]
        .iter()
        .all(|node| node.state == TimelineNodeState::Confirmed)
    {
        return "已核验".to_string();
    }
    "待裁定，接续未开始".to_string()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn evidence(at: &str, reference: &str) -> TimelineEvidence {
        TimelineEvidence {
            at: at.to_string(),
            source: "宿主受理的人工补证".to_string(),
            scope: String::new(),
            reference: reference.to_string(),
        }
    }

    #[test]
    fn v16_t1_five_nodes_are_always_present_in_fixed_order() {
        let nodes = build(&TimelineInput {
            decision_id: "coverage:trk-1:acme/prod".to_string(),
            ..TimelineInput::default()
        });
        assert_eq!(nodes.len(), 5);
        assert_eq!(
            nodes
                .iter()
                .map(|node| node.id.as_str())
                .collect::<Vec<_>>(),
            NODE_IDS
        );
        assert_eq!(nodes[0].state, TimelineNodeState::Confirmed);
        assert_eq!(nodes[0].detail, "登记时间未知（宿主未给出）");
        assert!(
            nodes[1..]
                .iter()
                .all(|node| node.state == TimelineNodeState::Pending)
        );
    }

    #[test]
    fn v16_t1_host_receipt_does_not_become_delivery_or_execution() {
        // 只有「答复已裁定」有证据：后三格必须停在待确认。
        let nodes = build(&TimelineInput {
            decision_id: "d-1".to_string(),
            registered_at: "2026-12-05T09:00:00Z".to_string(),
            resolution: Some(evidence("2026-12-05T09:01:00Z", "obs-1")),
            ..TimelineInput::default()
        });
        assert_eq!(nodes[1].state, TimelineNodeState::Confirmed);
        assert_eq!(nodes[2].state, TimelineNodeState::Pending);
        assert_eq!(nodes[3].state, TimelineNodeState::Pending);
        assert_eq!(nodes[4].state, TimelineNodeState::Pending);
        assert_eq!(headline(&nodes), "已答复，接续待确认");
        assert!(nodes[2].detail.contains("不把受理写成送达"));
    }

    #[test]
    fn v16_t1_read_only_executor_sees_answer_without_continuation() {
        let nodes = build(&TimelineInput {
            decision_id: "d-1".to_string(),
            resolution: Some(evidence("", "obs-1")),
            ..TimelineInput::default()
        });
        assert_eq!(headline(&nodes), "已答复，接续待确认");
        assert!(nodes[1].at.is_empty());
        assert_eq!(nodes[4].state, TimelineNodeState::Pending);
        assert!(nodes[4].detail.contains("结果核验未知"));
    }

    #[test]
    fn v16_t1_all_five_evidence_slots_produce_a_verified_headline() {
        let nodes = build(&TimelineInput {
            decision_id: "d-1".to_string(),
            registered_at: "t0".to_string(),
            resolution: Some(evidence("t1", "obs-1")),
            delivery: Some(evidence("t2", "receipt-1")),
            execution: Some(evidence("t3", "attempt-1")),
            verification: Some(evidence("t4", "verification-1")),
            terminal: None,
        });
        assert!(
            nodes
                .iter()
                .all(|node| node.state == TimelineNodeState::Confirmed)
        );
        assert_eq!(headline(&nodes), "已核验");
    }

    #[test]
    fn v16_t1_rejection_stops_the_old_answer_from_being_delivered() {
        let nodes = build(&TimelineInput {
            decision_id: "d-1".to_string(),
            registered_at: "t0".to_string(),
            resolution: Some(evidence("t1", "obs-1")),
            // 即便装配方错误地送来了送达证据，终止也必须截断旧答复的后续格子。
            delivery: Some(evidence("t2", "receipt-1")),
            terminal: Some(TimelineTerminal {
                reason: "被新修订取代（rev-2）".to_string(),
                at: "t2".to_string(),
            }),
            ..TimelineInput::default()
        });
        assert_eq!(nodes[1].state, TimelineNodeState::Confirmed);
        for node in nodes.iter().skip(2) {
            assert_eq!(node.state, TimelineNodeState::Terminated);
            assert!(node.detail.contains("旧答复停止投递"));
            assert!(node.at.is_empty());
        }
        assert_eq!(headline(&nodes), "已终止：旧答复停止投递，后续进度待核对");
    }

    #[test]
    fn v16_t1_unknown_timestamp_stays_unknown_instead_of_using_now() {
        let nodes = build(&TimelineInput {
            decision_id: "d-1".to_string(),
            resolution: Some(evidence("", "obs-1")),
            ..TimelineInput::default()
        });
        assert!(nodes[1].at.is_empty());
        assert!(!nodes[1].detail.contains("1970"));
    }

    #[test]
    fn v16_t1_empty_terminal_reason_is_not_a_silent_success() {
        let nodes = build(&TimelineInput {
            decision_id: "d-1".to_string(),
            terminal: Some(TimelineTerminal::default()),
            ..TimelineInput::default()
        });
        assert!(nodes[2].detail.contains("宿主未给出终止原因"));
    }

    #[test]
    fn v16_t1_headline_refuses_an_incomplete_node_list() {
        assert!(
            headline(
                &build(&TimelineInput::default())
                    .into_iter()
                    .take(4)
                    .collect::<Vec<_>>()
            )
            .contains("不可得")
        );
    }
}
