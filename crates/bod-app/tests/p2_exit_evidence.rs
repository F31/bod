//! P2 出口状态与门禁的漂移检查。
//!
//! 报告在 `docs/`（本仓不跟踪），所以这里读**可跟踪的** `verification/p2-exit-status.json`：
//! 出口为 `blocked` 时禁止把 P2 门禁登记成 `implemented`；出口为 `ready` 时六个门禁
//! 必须都是 `implemented`。这样结论与门禁不会各自漂移，也不依赖本地文档。

const GATES: &str = include_str!("../../../verification/gates.yaml");
const STATUS: &str = include_str!("../../../verification/p2-exit-status.json");

fn gate_block(id: &str) -> Option<&'static str> {
    let marker = format!("- id: {id}\n");
    let start = GATES.find(&marker)?;
    let rest = &GATES[start + marker.len()..];
    let end = rest.find("\n- id: ").unwrap_or(rest.len());
    Some(&rest[..end])
}

#[test]
fn p2_gate_status_matches_exit_conclusion() {
    let status: serde_json::Value = serde_json::from_str(STATUS).expect("状态文件是 JSON");
    let ready = status["conclusion"].as_str() == Some("ready");
    for id in ["G-28", "G-38", "G-39", "G-40", "G-41", "G-42"] {
        let Some(block) = gate_block(id) else {
            panic!("{id} 未登记");
        };
        let implemented = block.contains("status: implemented");
        if ready {
            assert!(
                implemented,
                "出口 ready 时 {id} 必须是 implemented：{block}"
            );
        } else {
            assert!(
                !implemented,
                "出口 blocked 时 {id} 不得 implemented：{block}"
            );
        }
    }
}
