//! 到期复核（只读）：材料与已导出副本的保留期到点后，下一次读取就列出。
//!
//! 不删除任何东西，也不写复核回执：本切片只回答「哪些已经到期、归哪个项目」。
//! 备份没有保留期事实源，固定进未知项，不拿「没有备份」冒充。
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct DueMaterialView {
    pub material_id: String,
    pub project_id: String,
    pub retain_until_ms: i64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct DueCopyView {
    pub copy_id: String,
    pub material_id: String,
    pub destination: String,
    pub retain_until_ms: i64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct DueBackupView {
    pub backup_id: String,
    pub retain_until_ms: i64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct RetentionReviewView {
    pub reviewed_at_ms: i64,
    pub due_materials: Vec<DueMaterialView>,
    pub due_copies: Vec<DueCopyView>,
    pub due_backups: Vec<DueBackupView>,
    pub unknowns: Vec<String>,
}
