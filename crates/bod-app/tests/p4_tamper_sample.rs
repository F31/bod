//! P4 G-33 真实包样本：内容篡改使完整性失败，旧包验证仍成立，自签不宣称身份。

use bod_app::stage_manifest::{
    AcceptanceRef, ArtifactRef, CheckSection, DeliveryRef, EvidencePackage, SectionVerdict,
    SignatureRef, SignerTrust, TimelineEvent, TrustSource, VerificationRef, offline_check,
};

fn package(digest: &str) -> EvidencePackage {
    let mut package = EvidencePackage::new(
        DeliveryRef::new("system-release", "rev-1"),
        "两项目联合交付证据",
    );
    package.authorization_index = vec!["grant:project-a".to_string()];
    package.timeline = vec![TimelineEvent {
        at: "2026-12-08T20:40:00Z".to_string(),
        what: "本机真实候选构建与测试".to_string(),
    }];
    package.artifacts = vec![ArtifactRef {
        artifact_id: "danmaku".to_string(),
        digest: digest.to_string(),
    }];
    package.verification = vec![VerificationRef {
        check_id: "cargo-test".to_string(),
        outcome: "85 passed".to_string(),
        artifact_id: "danmaku".to_string(),
        raw_ref: "/tmp/p4-real/test.log".to_string(),
    }];
    package.provenance = "本机 WSL2 构建；候选 danmaku@4164977".to_string();
    package.revalidation = vec!["cargo test --workspace -- --test-threads=1".to_string()];
    package.signatures = vec![SignatureRef {
        signer: "local-builder".to_string(),
        covers: digest.to_string(),
    }];
    package.acceptance = Some(AcceptanceRef {
        acceptance_id: "acceptance:danmaku".to_string(),
        decision: "accepted".to_string(),
    });
    package
}

#[test]
fn tampered_package_fails_integrity_but_old_package_still_verifies() {
    let good = "d4dfc3c70acd509610f9a7338a40fe21c4200fc9d2aa6cfb79ec30fd0f4edec3";
    let trust = SignerTrust {
        source: TrustSource::SelfSigned,
        key_embedded: false,
    };

    let original = package(good);
    let report = offline_check(&original, trust);
    assert_eq!(
        report.verdict(CheckSection::Integrity),
        Some(&SectionVerdict::Pass)
    );
    assert_eq!(
        report.verdict(CheckSection::SignerIdentity),
        Some(&SectionVerdict::Unknown),
        "自签包不能宣称外部身份已证实"
    );
    assert!(!report.external_identity_trusted);
    assert!(!report.overall().is_fully_verified());

    let tampered = package("not-a-digest");
    let tampered_report = offline_check(&tampered, trust);
    assert_eq!(
        tampered_report.verdict(CheckSection::Integrity),
        Some(&SectionVerdict::Fail),
        "内容摘要被改必须失败"
    );

    // 篡改包不回头改写旧包：同一份原始包再次校验仍然通过完整性。
    let rechecked = offline_check(&original, trust);
    assert_eq!(
        rechecked.verdict(CheckSection::Integrity),
        Some(&SectionVerdict::Pass)
    );
}
