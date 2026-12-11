//! `bod tier decide` 的宿主侧实现：读当前档位、判定、按结论写库。
//!
//! 判定本身是 `bod-core` 的纯函数；这里只做三件宿主必须做的事：
//! 读权威当前档位、把命令字符串解析成 `TierInput`、在同一次写事务里落档位。
//! CLI 不再打开可写库（ADR-0011），也不再自己解释结论——结论、依据与写入行
//! 都从这一份报告回读。
use crate::domain::compute_tier::{
    self, AutonomyLevel, ComputeTier, ResumeCondition, RiskClass, TierInput, Triggers,
};
use crate::domain::coordination::Fact;
use crate::store::tiers::{TierChangeRequest, TierRow};
use crate::store::{SqliteStore, StoreError};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

/// 13 个触发事实名。命令行与宿主共用同一份，避免两处词表漂移。
pub const TRIGGER_NAMES: &[&str] = &[
    "deterministic-input",
    "evidence-valid",
    "required-checks-available",
    "counter-evidence",
    "evidence-gap",
    "incumbent-eligible",
    "capability-missing",
    "authorization-missing",
    "handover-requested",
    "check-value-declining",
    "window-exhausted",
    "budget-exhausted",
    "rounds-exhausted",
];

/// 一次档位判定命令。字符串字段由调用方给，宿主负责解析与拒绝。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct TierCommand {
    pub issue_uid: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub project_id: Option<String>,
    /// 观察窗口。与策略版本一起构成 `StopOrEscalate` 的去重键。
    pub observation_window: String,
    #[serde(default = "default_policy")]
    pub policy_revision: String,
    /// 任务事实要求的最低档位；缺省是「判不了」，不当成 G0。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub required: Option<String>,
    /// 显式覆盖「当前档位」；缺省从库里读。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub current: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ceiling: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub autonomy: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub risk: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub resume_condition: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub resume_owner: Option<String>,
    /// 已成立的触发事实。
    #[serde(default)]
    pub fired: Vec<String>,
    /// 查过但没有这条记录的事实。
    #[serde(default)]
    pub missing: Vec<String>,
    /// 记录在但不足以判定的事实。
    #[serde(default)]
    pub unknown: Vec<String>,
    #[serde(default)]
    pub dry_run: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub correlation_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub decided_at: Option<String>,
}

fn default_policy() -> String {
    "policy-r1".to_string()
}

/// 判定结果的宿主回执。字段只放界面需要展示的事实，不放内部输入结构。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct TierDecisionReport {
    pub conversion: String,
    pub disposition: String,
    /// 结果档位。待决时缺省——待决不写库，也不该有一个「暂定档位」被读走。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tier: Option<String>,
    /// 判定时认定的「当前档位」（显式覆盖或库里的值）。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub current: Option<String>,
    pub capped_by_ceiling: bool,
    pub basis: String,
    pub keeps: Vec<String>,
    pub updates: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub dedupe_key: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub resume_condition: Option<String>,
    /// `dry-run` 或 `pending` 时说明为什么没有写；写了库时缺省。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub skipped: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub written: Option<TierWrittenRow>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct TierWrittenRow {
    pub issue_uid: String,
    pub generation: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub compute_tier: Option<String>,
}

/// 拒绝体：`error` 是稳定码，`message` 是给人看的完整说明。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct TierErrorResponse {
    pub error: String,
    pub message: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TierCommandError {
    pub status: u16,
    pub code: &'static str,
    pub message: String,
}

impl std::fmt::Display for TierCommandError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}（{}）", self.message, self.code)
    }
}

impl std::error::Error for TierCommandError {}

fn invalid(code: &'static str, message: impl Into<String>) -> TierCommandError {
    TierCommandError {
        status: 422,
        code,
        message: message.into(),
    }
}

fn store_error(err: StoreError) -> TierCommandError {
    let status = match err.as_code() {
        Some(code) if code.contains("TIER") => 409,
        _ => 500,
    };
    TierCommandError {
        status,
        code: err.as_code().unwrap_or("BOD_WRITE_FAILED"),
        message: err.to_string(),
    }
}

/// 本地校验：命令行先用它给出快速失败，宿主再用同一份校验兜底。
pub fn validate_command(command: &TierCommand) -> Result<(), TierCommandError> {
    for name in command
        .fired
        .iter()
        .chain(command.missing.iter())
        .chain(command.unknown.iter())
    {
        if !TRIGGER_NAMES.contains(&name.as_str()) {
            return Err(invalid(
                "TIER_UNKNOWN_TRIGGER",
                format!(
                    "未知的触发事实 {name}：可用的是 {}",
                    TRIGGER_NAMES.join(", ")
                ),
            ));
        }
    }
    match (
        command.resume_condition.as_deref(),
        command.resume_owner.as_deref(),
    ) {
        (None, None) => {}
        (Some(_), Some(_)) => {}
        _ => {
            return Err(invalid(
                "TIER_RESUME_PAIR",
                "--resume-condition 与 --resume-owner 必须同时给（只给一半等于没写恢复条件）",
            ));
        }
    }
    for (flag, raw) in [
        ("--required", command.required.as_deref()),
        ("--current", command.current.as_deref()),
        ("--ceiling", command.ceiling.as_deref()),
    ] {
        if let Some(raw) = raw {
            parse_tier(raw, flag)?;
        }
    }
    if let Some(raw) = command.autonomy.as_deref() {
        parse_autonomy(raw)?;
    }
    if let Some(raw) = command.risk.as_deref() {
        parse_risk(raw)?;
    }
    Ok(())
}

pub fn parse_tier(raw: &str, flag: &str) -> Result<ComputeTier, TierCommandError> {
    ComputeTier::parse(raw).ok_or_else(|| {
        invalid(
            "TIER_INVALID_TIER",
            format!("{flag} 只能是 G0 / G1 / G2 / G3，收到 {raw}"),
        )
    })
}

fn parse_autonomy(raw: &str) -> Result<AutonomyLevel, TierCommandError> {
    AutonomyLevel::parse(raw).ok_or_else(|| {
        invalid(
            "TIER_INVALID_AUTONOMY",
            format!("--autonomy 只能是 L1 / L2 / L3，收到 {raw}"),
        )
    })
}

fn parse_risk(raw: &str) -> Result<RiskClass, TierCommandError> {
    RiskClass::parse(raw).ok_or_else(|| {
        invalid(
            "TIER_INVALID_RISK",
            format!("--risk 只能是 low / medium / high，收到 {raw}"),
        )
    })
}

fn fact_value(name: &str, fired: &[String], absent: &[String], unsettled: &[String]) -> Fact<bool> {
    if fired.iter().any(|item| item == name) {
        Fact::Known(true)
    } else if absent.iter().any(|item| item == name) {
        Fact::Missing
    } else if unsettled.iter().any(|item| item == name) {
        Fact::Unknown
    } else {
        Fact::Known(false)
    }
}

/// 读当前档位、判定、按结论写库。`now_ms` 由宿主给，业务时间与落库时间分开。
/// 宿主写端口需要公司/主体，而命令里没有这两项（与 tracking 写同口径：
/// 归属由宿主装配时定，调用方不得自报）。这里把两项补进请求。
pub fn decide(
    store: &mut SqliteStore,
    command: &TierCommand,
    company_id: &str,
    actor: &str,
    now_ms: i64,
) -> Result<TierDecisionReport, TierCommandError> {
    validate_command(command)?;
    if command.observation_window.trim().is_empty() {
        return Err(invalid(
            "TIER_MISSING_WINDOW",
            "tier decide 需要 --window <观察窗口>",
        ));
    }
    let existing = store.latest_tier(&command.issue_uid).map_err(store_error)?;
    let input = build_input(command, existing.as_ref())?;
    let decision = compute_tier::decide(&input);
    let mut report = report_of(&decision, input.current);
    if command.dry_run {
        report.skipped = Some("dry-run".to_string());
        return Ok(report);
    }
    if !decision.disposition.writes_tier() {
        report.skipped = Some("pending".to_string());
        return Ok(report);
    }
    let decided_at = command
        .decided_at
        .clone()
        .filter(|value| !value.trim().is_empty())
        .unwrap_or_else(|| crate::conformance_report::utc_stamp(now_ms));
    let correlation_id = command
        .correlation_id
        .clone()
        .filter(|value| !value.trim().is_empty())
        .unwrap_or_else(|| format!("tier-{}-{now_ms}", command.issue_uid));
    let request = TierChangeRequest {
        company_id,
        project_id: command.project_id.as_deref(),
        issue_uid: command.issue_uid.as_str(),
        actor,
        correlation_id: correlation_id.as_str(),
        decision: &decision,
        decided_at: decided_at.as_str(),
        recorded_at_ms: now_ms,
    };
    let uow = store.transaction().map_err(store_error)?;
    let row = uow.record_tier_change(&request).map_err(store_error)?;
    uow.commit().map_err(store_error)?;
    report.written = Some(written_row(&row));
    Ok(report)
}

fn build_input(
    command: &TierCommand,
    existing: Option<&TierRow>,
) -> Result<TierInput, TierCommandError> {
    let tier_arg =
        |flag: &str, raw: Option<&str>| -> Result<Option<ComputeTier>, TierCommandError> {
            match raw {
                None => Ok(None),
                Some(text) => parse_tier(text, flag).map(Some),
            }
        };
    Ok(TierInput {
        required: match tier_arg("--required", command.required.as_deref())? {
            Some(tier) => Fact::Known(tier),
            None => Fact::Missing,
        },
        current: match tier_arg("--current", command.current.as_deref())? {
            Some(tier) => Some(tier),
            None => existing.and_then(|row| row.compute_tier),
        },
        ceiling: tier_arg("--ceiling", command.ceiling.as_deref())?,
        autonomy: match command.autonomy.as_deref() {
            None => Fact::Missing,
            Some(text) => Fact::Known(parse_autonomy(text)?),
        },
        risk: match command.risk.as_deref() {
            None => Fact::Missing,
            Some(text) => Fact::Known(parse_risk(text)?),
        },
        triggers: Triggers {
            deterministic_input: fact_value(
                "deterministic-input",
                &command.fired,
                &command.missing,
                &command.unknown,
            ),
            evidence_valid: fact_value(
                "evidence-valid",
                &command.fired,
                &command.missing,
                &command.unknown,
            ),
            required_checks_available: fact_value(
                "required-checks-available",
                &command.fired,
                &command.missing,
                &command.unknown,
            ),
            counter_evidence: fact_value(
                "counter-evidence",
                &command.fired,
                &command.missing,
                &command.unknown,
            ),
            evidence_gap: fact_value(
                "evidence-gap",
                &command.fired,
                &command.missing,
                &command.unknown,
            ),
            incumbent_eligible: fact_value(
                "incumbent-eligible",
                &command.fired,
                &command.missing,
                &command.unknown,
            ),
            capability_missing: fact_value(
                "capability-missing",
                &command.fired,
                &command.missing,
                &command.unknown,
            ),
            authorization_missing: fact_value(
                "authorization-missing",
                &command.fired,
                &command.missing,
                &command.unknown,
            ),
            handover_requested: command
                .fired
                .iter()
                .any(|item| item == "handover-requested"),
            check_value_declining: fact_value(
                "check-value-declining",
                &command.fired,
                &command.missing,
                &command.unknown,
            ),
            window_exhausted: fact_value(
                "window-exhausted",
                &command.fired,
                &command.missing,
                &command.unknown,
            ),
            budget_exhausted: fact_value(
                "budget-exhausted",
                &command.fired,
                &command.missing,
                &command.unknown,
            ),
            rounds_exhausted: fact_value(
                "rounds-exhausted",
                &command.fired,
                &command.missing,
                &command.unknown,
            ),
        },
        observation_window: command.observation_window.clone(),
        policy_revision: command.policy_revision.clone(),
        resume: match (
            command.resume_condition.clone(),
            command.resume_owner.clone(),
        ) {
            (None, None) => None,
            (Some(condition), Some(owner)) => Some(ResumeCondition { condition, owner }),
            _ => {
                return Err(invalid(
                    "TIER_RESUME_PAIR",
                    "--resume-condition 与 --resume-owner 必须同时给（只给一半等于没写恢复条件）",
                ));
            }
        },
    })
}

fn report_of(
    decision: &compute_tier::TierDecision,
    current: Option<ComputeTier>,
) -> TierDecisionReport {
    TierDecisionReport {
        conversion: decision.conversion.as_str().to_string(),
        disposition: decision.disposition.as_str().to_string(),
        tier: decision.tier.map(|tier| tier.as_str().to_string()),
        current: current.map(|tier| tier.as_str().to_string()),
        capped_by_ceiling: decision.capped_by_ceiling,
        basis: decision.basis.clone(),
        keeps: decision
            .exit
            .keeps
            .iter()
            .map(|item| item.to_string())
            .collect(),
        updates: decision
            .exit
            .updates
            .iter()
            .map(|item| item.to_string())
            .collect(),
        dedupe_key: decision.exit.dedupe_key.clone(),
        resume_condition: decision.exit.resume_condition.clone(),
        skipped: None,
        written: None,
    }
}

fn written_row(row: &TierRow) -> TierWrittenRow {
    TierWrittenRow {
        issue_uid: row.issue_uid.clone(),
        generation: row.generation,
        compute_tier: row.compute_tier.map(|tier| tier.as_str().to_string()),
    }
}
