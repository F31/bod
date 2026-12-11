//! 客户签收回执（v16 2.6 / `customer-acceptance`）。
//!
//! 客户签收是**独立事实**：它不写内部成果接受，也不单独改变覆盖判定。
//! 回执追加式保存，按 `(company_id, idempotency_key)` 幂等；同键异载荷必须冲突。
//! 本模块只有类型与校验，SQL 在 `store::acceptance`，授权在 `delivery_write`。
use crate::delivery_api::TargetRef;
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AcceptanceReceiptCommand {
    pub idempotency_key: String,
    pub company_id: String,
    pub tracking_id: String,
    pub target: TargetRef,
    pub artifact_revision: String,
    pub digest: String,
    pub accepted_at: String,
    pub accepted_at_ms: i64,
    pub signer: String,
    pub signer_role: String,
    pub note: String,
    pub actor_id: String,
    pub correlation_id: String,
    pub decided_at: String,
}

impl AcceptanceReceiptCommand {
    pub fn payload_fields(&self) -> Vec<(&'static str, String)> {
        vec![
            ("tracking_id", self.tracking_id.clone()),
            ("target", self.target_identity_key()),
            ("artifact_revision", self.artifact_revision.clone()),
            ("digest", self.digest.clone()),
            ("accepted_at", self.accepted_at.clone()),
            ("signer", self.signer.clone()),
            ("signer_role", self.signer_role.clone()),
        ]
    }

    pub fn target_identity_key(&self) -> String {
        format!(
            "{}|{}|{}",
            self.target.customer_id,
            self.target.environment,
            self.target.deployment_unit.as_deref().unwrap_or("")
        )
    }

    pub fn receipt_id(&self) -> String {
        let digest = bod_core::artifact::sha256_hex(
            format!(
                "{}|{}|{}|{}",
                self.company_id,
                self.tracking_id,
                self.target_identity_key(),
                self.idempotency_key
            )
            .as_bytes(),
        );
        format!("rcpt-{}", &digest[..32])
    }
}

/// 客户签收视图。`target` 是签收时的目标身份；`receipt_id` 是回执的稳定 ID。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct AcceptanceReceiptView {
    pub receipt_id: String,
    pub target: TargetRef,
    pub artifact_revision: String,
    pub digest: String,
    pub accepted_at: String,
    pub signer: String,
    pub signer_role: String,
    pub note: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AcceptanceReceiptOutcome {
    pub receipt: AcceptanceReceiptView,
    pub replayed: bool,
}

/// 详情读模型的一行。保留 target_id 供按目标分组；对外视图不暴露内部目标 ID。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AcceptanceReceiptRecord {
    pub receipt_id: String,
    pub target_id: String,
    pub target: TargetRef,
    pub artifact_revision: String,
    pub digest: String,
    pub accepted_at: String,
    pub accepted_at_ms: i64,
    pub signer: String,
    pub signer_role: String,
    pub note: String,
}

impl AcceptanceReceiptRecord {
    pub fn view(&self) -> AcceptanceReceiptView {
        AcceptanceReceiptView {
            receipt_id: self.receipt_id.clone(),
            target: self.target.clone(),
            artifact_revision: self.artifact_revision.clone(),
            digest: self.digest.clone(),
            accepted_at: self.accepted_at.clone(),
            signer: self.signer.clone(),
            signer_role: self.signer_role.clone(),
            note: self.note.clone(),
        }
    }
}
