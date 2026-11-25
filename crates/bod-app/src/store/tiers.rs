//! 计算档位的读写（`work_package_tiers`，P9 5.2 / §4.1，design D15）。
//!
//! 三条取舍，写在这里而不是散在方法注释里：
//!
//! 1. **三列一起写**。`compute_tier` / `autonomy_level` / `risk_class` 是同一次判定的
//!    三条轴，分三次写就会留下「G 变了而 L 还是旧的」这种半截状态——而三条轴各自
//!    独立记录的目的，正是让人能看出它们**各自**是什么。
//!
//! 2. **审计与档位同事务**。§4.1 要求档位变化记录触发事实、观察窗口与退出条件；
//!    档位是权威状态，改它必须有依据可查。所以写入挂在 `UnitOfWork` 上，
//!    另起事务会出现「档位改了、依据没留」或反过来。
//!
//! 3. **`Pending` 不写**。待决没有结论，写一行会让人以为已经有结论了；
//!    而 `basis` 缺触发事实、观察窗口或退出边界时直接拒，不留一条说不清依据的审计
//!    ——规范 §二之一把这三项写成 MUST，只拦前两项等于第三项没人管。
//!
//! 不在这里做的事：不判该不该改档（`bod-core::compute_tier` 的事）、
//! 不动预算与授权（A01 / A02：升档不增额度，撤权独立于档位）。

use super::audit::insert_audit_event;
use super::*;
use crate::audit_log::{AuditAction, AuditEvent};
use crate::domain::compute_tier::{AutonomyLevel, ComputeTier, RiskClass, TierDecision};
use crate::domain::{DomainId, Scope};
use rusqlite::types::Type;
use rusqlite::{OptionalExtension, params};

/// `work_package_tiers` 的读取列顺序。集中一处：写入与读取各写一份列清单，
/// 迟早会错位，而错位不会报错——只会把 G 读成 L。
const TIER_SELECT: &str = "SELECT company_id, issue_uid, revision_id, generation,
            compute_tier, autonomy_level, risk_class, updated_at_ms
     FROM work_package_tiers WHERE issue_uid = ?1";

/// 档位写入的拒绝原因。
///
/// 每一项都是「改请求才有用」，不是「重试会有用」：所以它有稳定码，
/// 能被 `StoreError::as_code` 报出去，而不是混进 SQL 故障里。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TierError {
    /// 结论是待决。待决不写档位——写一行等于声称已有结论。
    PendingIsNotAConclusion,
    /// 非待决却没有档位。这是构造出错（`TierDecision::new` 之外的地方拼出的值）。
    MissingTier,
    /// `basis` 里没有已成立的触发事实。§4.1 要求「记录触发事实」，空列表不算记录。
    BasisMissingFacts,
    /// `basis` 里没有观察窗口。§4.1 要求「记录观察窗口」，空值不算记录。
    BasisMissingWindow,
    /// `basis` 里没有退出边界。§4.1 要求「记录退出条件」；缺了这段，审计能说明
    /// 「为什么改档」，却说明不了「改到什么程度就该停」。
    BasisMissingExit,
    /// 该工作包没有档位行。
    ///
    /// `030` 用触发器保证「一个 issue 一行」，所以正常路径不该出现。出现了只有两种解释：
    /// 该 issue 不存在，或者有人绕过触发器建了包。两者都不该被 UPSERT 悄悄补上——
    /// 那会让「一包一行」这条不变量失效而不报警。
    NoTierRow { issue_uid: String },
}

impl TierError {
    pub fn code(&self) -> &'static str {
        match self {
            Self::PendingIsNotAConclusion => "TIER_PENDING_NOT_A_CONCLUSION",
            Self::MissingTier => "TIER_MISSING_TIER",
            Self::BasisMissingFacts => "TIER_BASIS_MISSING_FACTS",
            Self::BasisMissingWindow => "TIER_BASIS_MISSING_WINDOW",
            Self::BasisMissingExit => "TIER_BASIS_MISSING_EXIT",
            Self::NoTierRow { .. } => "TIER_NO_ROW",
        }
    }

    pub fn explain(&self) -> String {
        match self {
            Self::PendingIsNotAConclusion => {
                "待决结论不能写档位：没有结论却写一行，读表的人会以为已经有结论了".to_string()
            }
            Self::MissingTier => {
                "结论不是待决，却没有给出档位：这是构造错误，不猜一个档位补上".to_string()
            }
            Self::BasisMissingFacts => {
                "依据里没有已成立的触发事实：§4.1 要求档位变化记录触发事实".to_string()
            }
            Self::BasisMissingWindow => {
                "依据里没有观察窗口：§4.1 要求档位变化记录观察窗口".to_string()
            }
            Self::BasisMissingExit => {
                "依据里没有退出边界：§4.1 要求档位变化记录退出条件（保留什么、改写什么）"
                    .to_string()
            }
            Self::NoTierRow { issue_uid } => format!(
                "工作包 {issue_uid} 没有档位行：迁移 030 的触发器本该为每个包建一行，\
                 缺行说明该包不存在或写入绕过了触发器"
            ),
        }
    }
}

/// `work_package_tiers` 的一行。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TierRow {
    pub company_id: String,
    pub issue_uid: String,
    pub revision_id: Option<String>,
    pub generation: u64,
    /// 三列都是 `Option`：`None` 是「还没有档位」，与「档位是 G0」不是一回事。
    pub compute_tier: Option<ComputeTier>,
    pub autonomy_level: Option<AutonomyLevel>,
    pub risk_class: Option<RiskClass>,
    pub updated_at_ms: i64,
}

/// 一次档位写入。
///
/// 用结构体而不是长参数列表：`company_id` 与 `issue_uid` 都是 `&str`，
/// 位置写反了编译器不会拦——而写反的后果是把 A 公司的档位记到 B 包上。
pub struct TierChangeRequest<'a> {
    pub company_id: &'a str,
    pub project_id: Option<&'a str>,
    pub issue_uid: &'a str,
    /// 执行这次改档的主体。审计要记「谁改的」，不能只记「改成了什么」。
    pub actor: &'a str,
    pub correlation_id: &'a str,
    pub decision: &'a TierDecision,
    /// 业务时间（RFC 3339 字符串）。与落库时间分开：重放旧事件时业务时间应保持原值。
    pub decided_at: &'a str,
    pub recorded_at_ms: i64,
}

impl UnitOfWork<'_> {
    /// 写一次档位变化，并在**同一事务内**留下审计。
    ///
    /// 顺序：校验结论（待决 / 缺档位 / 依据不全）→ 三列一起 UPDATE → 写审计 → 读回。
    /// 任一失败由调用方的事务整体回滚，不会留下「档位变了、审计没有」的半截。
    pub fn record_tier_change(
        &self,
        request: &TierChangeRequest<'_>,
    ) -> Result<TierRow, StoreError> {
        let decision = request.decision;

        if !decision.disposition.writes_tier() {
            return Err(StoreError::Tier(TierError::PendingIsNotAConclusion));
        }
        let Some(tier) = decision.tier else {
            return Err(StoreError::Tier(TierError::MissingTier));
        };
        validate_basis(&decision.basis)?;

        // 三列一起写。L 与风险取「判不了就是判不了」：`Fact::Missing` 写成 NULL，
        // 不补默认值——补一个 L1 会被读成「已确认最低授权」，那是最危险的方向。
        let autonomy = decision.autonomy.known().map(|level| level.as_str());
        let risk = decision.risk.known().map(|class| class.as_str());
        let updated = self.conn.execute(
            "UPDATE work_package_tiers
                SET compute_tier = ?2, autonomy_level = ?3, risk_class = ?4, updated_at_ms = ?5
              WHERE issue_uid = ?1",
            params![
                request.issue_uid,
                tier.as_str(),
                autonomy,
                risk,
                request.recorded_at_ms
            ],
        )?;
        if updated == 0 {
            return Err(StoreError::Tier(TierError::NoTierRow {
                issue_uid: request.issue_uid.to_string(),
            }));
        }

        // 审计：`for_write` 会把 basis 拼成 `change-compute-tier:{decision.basis}`，
        // 于是触发事实与观察窗口两段都留在表里，可被 §16 的放行证据引用。
        let event = AuditEvent::for_write(
            request.company_id,
            request.correlation_id,
            DomainId::new(request.actor),
            AuditAction::ChangeComputeTier,
            Scope {
                company_id: DomainId::new(request.company_id),
                project_id: request.project_id.map(DomainId::new),
                issue_id: Some(DomainId::new(request.issue_uid)),
            },
            decision.basis.as_str(),
            request.decided_at,
        )
        .map_err(StoreError::Audit)?;
        // 与 `SqliteStore::append_audit_event` 走同一条 INSERT：这里要的是「同事务」，
        // 不是「另写一份」。两处分写 SQL，字段顺序迟早会漂，而漂了不会报错——只会串列。
        insert_audit_event(&*self.conn, &event, request.recorded_at_ms)?;

        let row = self.tier_row(request.issue_uid)?.ok_or_else(|| {
            StoreError::Tier(TierError::NoTierRow {
                issue_uid: request.issue_uid.to_string(),
            })
        })?;
        Ok(row)
    }

    fn tier_row(&self, issue_uid: &str) -> Result<Option<TierRow>, StoreError> {
        Ok(self
            .conn
            .query_row(TIER_SELECT, params![issue_uid], row_to_tier)
            .optional()?)
    }
}

impl SqliteStore {
    /// 读某个工作包的档位行。`None` = 没有这一行（不是「三列都是 NULL」）。
    pub fn latest_tier(&self, issue_uid: &str) -> Result<Option<TierRow>, StoreError> {
        Ok(self
            .conn
            .query_row(TIER_SELECT, params![issue_uid], row_to_tier)
            .optional()?)
    }
}

/// §4.1 的三段必填依据。缺任一项在写入前拒绝，而不是写进去再让人去发现。
fn validate_basis(basis: &str) -> Result<(), StoreError> {
    let fired = basis
        .split("fired=[")
        .nth(1)
        .and_then(|rest| rest.split(']').next())
        .map(str::trim)
        .unwrap_or_default();
    if fired.is_empty() {
        return Err(StoreError::Tier(TierError::BasisMissingFacts));
    }
    let window = basis
        .split("window=")
        .nth(1)
        .and_then(|rest| rest.split(';').next())
        .map(str::trim)
        .unwrap_or_default();
    if window.is_empty() {
        return Err(StoreError::Tier(TierError::BasisMissingWindow));
    }
    // 退出边界与前两段判法不同：`keeps=[]` 是**合法结论**（例如换人重排时不保留任何东西），
    // 所以只要求「这一段被写了」，不要求它非空。照前两段那样解析出值再判空，
    // 会把一次正当的「什么都不保留」判成「没写退出条件」。
    if !basis.contains("keeps=[") || !basis.contains("updates=[") {
        return Err(StoreError::Tier(TierError::BasisMissingExit));
    }
    Ok(())
}

fn row_to_tier(row: &rusqlite::Row<'_>) -> rusqlite::Result<TierRow> {
    // `generation` 在库层是 `INTEGER ... CHECK (generation >= 1)`，但 SQLite 没有无符号整数，
    // 所以这里读 `i64` 再转。负数说明有人绕过了 CHECK（外部工具改库），
    // 转成 0 会让它看起来像一个合法的旧代次——所以报错。
    let generation_raw: i64 = row.get(3)?;
    let generation = u64::try_from(generation_raw).map_err(|_| {
        rusqlite::Error::FromSqlConversionFailure(
            3,
            Type::Integer,
            Box::new(std::io::Error::new(
                std::io::ErrorKind::InvalidData,
                format!("代次为负：{generation_raw}"),
            )),
        )
    })?;
    Ok(TierRow {
        company_id: row.get(0)?,
        issue_uid: row.get(1)?,
        revision_id: row.get(2)?,
        generation,
        compute_tier: parse_optional(4, row.get(4)?, ComputeTier::parse)?,
        autonomy_level: parse_optional(5, row.get(5)?, AutonomyLevel::parse)?,
        risk_class: parse_optional(6, row.get(6)?, RiskClass::parse)?,
        updated_at_ms: row.get(7)?,
    })
}

/// 把「NULL」与「表外值」分开：前者是「还没有档位」，后者是数据损坏。
///
/// 不能用 `Option::and_then(parse)`：那会把两种情形都变成 `None`，
/// 于是「列里存着 G9」看起来像「这个包还没定档」——一个数据损坏被读成了正常状态。
fn parse_optional<T>(
    index: usize,
    raw: Option<String>,
    parse: impl Fn(&str) -> Option<T>,
) -> rusqlite::Result<Option<T>> {
    match raw {
        None => Ok(None),
        Some(text) => match parse(&text) {
            Some(value) => Ok(Some(value)),
            // 库层 CHECK 只约束 `compute_tier` 与 `autonomy_level`；`risk_class` 没有 CHECK，
            // 所以这条读侧校验是它唯一的闸门。
            None => Err(rusqlite::Error::FromSqlConversionFailure(
                index,
                Type::Text,
                Box::new(std::io::Error::new(
                    std::io::ErrorKind::InvalidData,
                    format!("表外取值：{text}"),
                )),
            )),
        },
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// `decide()` 拼出来的完整依据。三条都写了。
    const FULL: &str = "conversion=fast-path;fired=[deterministic];required=G0;window=w1;\
policy=r7;keeps=[tier];updates=[audit]";

    fn code(basis: &str) -> Option<&'static str> {
        match validate_basis(basis) {
            Ok(()) => None,
            Err(StoreError::Tier(err)) => Some(err.code()),
            Err(_) => panic!("不该是别的错误"),
        }
    }

    #[test]
    fn a_complete_basis_passes() {
        assert_eq!(code(FULL), None);
    }

    #[test]
    fn a_basis_without_the_exit_boundary_is_rejected() {
        // 只剩前两段：能说明「为什么改」与「看多久」，说明不了「改到什么程度就停」。
        let basis = "conversion=regroup;fired=[capability-gap];required=G1;window=w1;policy=r7";
        assert_eq!(code(basis), Some("TIER_BASIS_MISSING_EXIT"));
        // 只有一半（有 kept、没 rewritten）同样算没写：退出边界是「保留 + 改写」一对。
        let half = "conversion=regroup;fired=[capability-gap];required=G1;window=w1;keeps=[tier]";
        assert_eq!(code(half), Some("TIER_BASIS_MISSING_EXIT"));
    }

    #[test]
    fn an_empty_exit_boundary_is_still_a_statement() {
        // 换人重排时「什么都不保留」是正当结论，不能被判成「没写退出条件」。
        let basis = "conversion=regroup;fired=[capability-gap];required=G1;window=w1;\
keeps=[];updates=[]";
        assert_eq!(code(basis), None);
    }

    #[test]
    fn a_basis_without_facts_or_window_is_rejected() {
        assert_eq!(
            code("conversion=fast-path;fired=[];required=G0;window=w1;keeps=[t];updates=[u]"),
            Some("TIER_BASIS_MISSING_FACTS")
        );
        assert_eq!(
            code("conversion=fast-path;fired=[low-risk];required=G0;window=;keeps=[t];updates=[u]"),
            Some("TIER_BASIS_MISSING_WINDOW")
        );
    }
}
