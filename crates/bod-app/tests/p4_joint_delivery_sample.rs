//! P4 G-24 联合交付样本：两个独立项目的真实制品分别接受，再聚合到一份清单。
//!
//! 这里用的是本机真实产出的两个制品摘要：
//! - `danmaku@4164977` 的 release 二进制；
//! - 本仓当前 release 的 `bod` 二进制。
//!
//! 清单同时钉住两个项目的制品与各自接受记录；接受指针只指向这一聚合修订。

use bod_app::stage_manifest::{
    ArtifactPin, ManifestBook, ManifestDraft, ProposeOutcome, RevisionState,
};

const DANMAKU_DIGEST: &str = "d4dfc3c70acd509610f9a7338a40fe21c4200fc9d2aa6cfb79ec30fd0f4edec3";
const BOD_DIGEST: &str = "bebea1bf2d2ab068550f65440cd1f3fd977609d5a15e0738d2acb2eee7096aa2";

#[test]
fn joint_manifest_pins_two_project_acceptances() {
    let mut book = ManifestBook::new();
    let draft = ManifestDraft::new("system-release", None)
        .with_artifact(ArtifactPin::new("danmaku", "4164977", DANMAKU_DIGEST))
        .with_artifact(ArtifactPin::new("bod", "worktree", BOD_DIGEST))
        .with_acceptance("acceptance:danmaku:4164977")
        .with_acceptance("acceptance:bod:worktree")
        .with_note("两个独立项目分别接受后聚合");

    let outcome = book.propose(draft, "rev-1");
    assert!(
        matches!(outcome, ProposeOutcome::Accepted { .. }),
        "聚合清单应被接受：{outcome:?}"
    );
    let revision = book
        .revision("system-release", "rev-1")
        .expect("聚合修订应存在");
    assert_eq!(revision.state, RevisionState::Frozen);
    assert_eq!(revision.artifacts.len(), 2, "必须同时钉住两个项目制品");
    assert_eq!(
        revision.artifacts[0].artifact_id, "danmaku",
        "第一个项目不能被第二个覆盖"
    );
    assert_eq!(revision.artifacts[1].artifact_id, "bod");
    assert_eq!(revision.acceptances.len(), 2, "两个项目各自接受");
    assert_eq!(book.accepted_revision("system-release"), Some("rev-1"));

    // 聚合不是按项目名自动推导：只引用一个项目时，另一个项目的制品不在清单里。
    let single = ManifestDraft::new("single-project", None)
        .with_artifact(ArtifactPin::new("danmaku", "4164977", DANMAKU_DIGEST))
        .with_acceptance("acceptance:danmaku:4164977");
    let single_book = {
        let mut copy = ManifestBook::new();
        assert!(matches!(
            copy.propose(single, "rev-1"),
            ProposeOutcome::Accepted { .. }
        ));
        copy
    };
    assert_eq!(
        single_book
            .revision("single-project", "rev-1")
            .unwrap()
            .artifacts
            .len(),
        1,
        "单项目清单不能冒充联合交付"
    );
}
