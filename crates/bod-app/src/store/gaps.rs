//! 缺口（`coordination_gaps`）的读写：同键只前进、关闭必须带依据、终态不回头。
//!
//! 三条设计取舍，写在这里而不是散在方法注释里：
//!
//! 1. **只有本模块碰 `coordination_gaps`**。缺口是「还缺什么才能下结论」的待办，
//!    与 `delivery_observations`（发生了什么）是两类事实；两者不合并，也不互相自动关闭
//!    ——关闭是一次判定，必须由判定层给出所依据的证据修订。
//!
//! 2. **写入全在 `UnitOfWork` 上**。缺口的新建/关闭总是与「触发它的那次提交」同事务
//!    （研判结论、改组代次、预算预留），另起事务就会留下「缺口在、触发它的事不在」的半截状态。
//!    本模块不持有 `SqliteStore` 的写入口，签名上就拿不到「自己开事务」的能力。
//!
//! 3. **`resolve_gap` 的证据修订是 `Option<i64>`，而不是 `i64`**。用 `i64` 能让编译器挡住
//!    「忘了给」，但也让「调用方明确表示没有依据」这件事无法表达、更无法被拒。规格要求的是
//!    「缺依据的关闭 MUST 被拒绝且缺口保持原状态」——那必须有一条真实的拒绝路径，
//!    否则这条要求只能靠类型系统「不可能发生」来间接成立，测不到。
//!
//! 终态倒退（`resolved`/`superseded` → `needs-*`）由 `029` 的具名触发器在库层拦；
//! 本模块只做「当前状态允许转换到什么」的应用层判定，两层都要有，因为绕过本模块直接打 SQL
//! 是真实存在的（用例就那样写）。

use super::*;
use rusqlite::{OptionalExtension, Row, params};

/// 缺口挂在什么主体上。只列已确定会用的三类，不预留「以后可能要」的档。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SubjectKind {
    WorkPackage,
    Issue,
    Project,
}

impl SubjectKind {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::WorkPackage => "work_package",
            Self::Issue => "issue",
            Self::Project => "project",
        }
    }

    pub fn parse(value: &str) -> Option<Self> {
        match value {
            "work_package" => Some(Self::WorkPackage),
            "issue" => Some(Self::Issue),
            "project" => Some(Self::Project),
            _ => None,
        }
    }
}

/// 缺口的五态。取值与 `029_coordination_gaps.sql` 的 CHECK 逐字一致。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum GapState {
    NeedsEvidence,
    NeedsAuthorization,
    NeedsExternalFact,
    Resolved,
    Superseded,
}

impl GapState {
    pub const ALL: [Self; 5] = [
        Self::NeedsEvidence,
        Self::NeedsAuthorization,
        Self::NeedsExternalFact,
        Self::Resolved,
        Self::Superseded,
    ];

    pub fn as_str(self) -> &'static str {
        match self {
            Self::NeedsEvidence => "needs-evidence",
            Self::NeedsAuthorization => "needs-authorization",
            Self::NeedsExternalFact => "needs-external-fact",
            Self::Resolved => "resolved",
            Self::Superseded => "superseded",
        }
    }

    pub fn parse(value: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|state| state.as_str() == value)
    }

    /// 还是不是「需要做点什么」。列表、计数与「仅一次」判定都只认这三态。
    pub fn is_open(self) -> bool {
        matches!(
            self,
            Self::NeedsEvidence | Self::NeedsAuthorization | Self::NeedsExternalFact
        )
    }
}

/// 缺口的逻辑键——也就是主键。**没有随机 ID**：随机主键会让每次触发都新建一行，
/// 于是「同一缺口仅一次」只能靠应用层再去重，等于把唯一性约束降级成一段可能漏写的代码。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GapKey {
    pub company_id: String,
    pub subject_kind: SubjectKind,
    pub subject_id: String,
    /// 判定所依据的规则修订：规则换了就是另一条缺口。
    pub rule_revision: String,
    /// 与 `bod_core::TriggerReason::as_str` 的 10 个取值逐字一致。
    pub trigger_source: String,
    /// 观察窗口，由调用方给出（库没有时钟，不做时间推断）。
    pub window_key: String,
}

/// 一次触发带来的缺口候选。`state` 只能是三态之一——「创建即已解决」没有依据可写，
/// 因此不是合法输入（`GapError::CreatedAsClosed`）。
#[derive(Debug, Clone)]
pub struct NewGap {
    pub key: GapKey,
    pub state: GapState,
    pub first_seen_revision: i64,
    pub last_seen_revision: i64,
}

/// 读回的一行。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GapRow {
    pub key: GapKey,
    pub state: GapState,
    pub first_seen_revision: i64,
    pub last_seen_revision: i64,
    /// 已解决时必有；被取代的行保留它（否则回放时说不清它当初为何关闭）。
    pub resolved_by_revision: Option<i64>,
    pub superseded_by: Option<String>,
    pub created_at_ms: i64,
    pub updated_at_ms: i64,
}

/// 缺口的拒绝原因。**单独一档**而不是塞进 `Sql`：这些都是调用方或数据的问题，
/// 重试同一个请求只会得到同一个答案。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum GapError {
    /// 键指向的缺口不存在（或不属于该公司）。
    NotFound,
    /// 关闭缺口没有给证据修订：回放时无法说明它为何关闭。
    MissingResolvedRevision,
    /// 当前状态不允许转到目标状态。
    IllegalTransition { from: GapState, to: GapState },
    /// 新建时直接给了已关闭态：关闭必须有依据，不能靠创建参数声明。
    CreatedAsClosed { state: GapState },
    /// `superseded_by` 指向自己的窗口：回放链会成环。
    SelfSupersede,
}

impl GapError {
    pub fn code(&self) -> &'static str {
        match self {
            Self::NotFound => "GAP_NOT_FOUND",
            Self::MissingResolvedRevision => "GAP_MISSING_REVISION",
            Self::IllegalTransition { .. } => "GAP_ILLEGAL_TRANSITION",
            Self::CreatedAsClosed { .. } => "GAP_CREATED_CLOSED",
            Self::SelfSupersede => "GAP_SELF_SUPERSEDE",
        }
    }

    pub fn explain(&self) -> String {
        match self {
            Self::NotFound => "缺口不存在".to_string(),
            Self::MissingResolvedRevision => "关闭缺口必须给出解决它的证据修订".to_string(),
            Self::IllegalTransition { from, to } => {
                format!("缺口不能从 {} 转到 {}", from.as_str(), to.as_str())
            }
            Self::CreatedAsClosed { state } => format!(
                "新建缺口不能直接是 {}：关闭必须带证据修订，不能靠创建参数声明",
                state.as_str()
            ),
            Self::SelfSupersede => "缺口不能指向自己的窗口作为取代者".to_string(),
        }
    }
}

impl From<GapError> for StoreError {
    fn from(value: GapError) -> Self {
        Self::Gap(value)
    }
}

const GAP_SELECT: &str = "SELECT company_id, subject_kind, subject_id, rule_revision,
        trigger_source, window_key, state,
        first_seen_revision, last_seen_revision, resolved_by_revision, superseded_by,
        created_at_ms, updated_at_ms
     FROM coordination_gaps";

/// 逻辑键的六个列，读、写、条件更新共用一套顺序——顺序漂了会出现「按 A 写、按 B 查」的静默错位。
const GAP_KEY_WHERE: &str = "company_id = ?1 AND subject_kind = ?2 AND subject_id = ?3 AND rule_revision = ?4 \
     AND trigger_source = ?5 AND window_key = ?6";

fn key_params(key: &GapKey) -> [&str; 6] {
    [
        key.company_id.as_str(),
        key.subject_kind.as_str(),
        key.subject_id.as_str(),
        key.rule_revision.as_str(),
        key.trigger_source.as_str(),
        key.window_key.as_str(),
    ]
}

impl UnitOfWork<'_> {
    pub fn get_gap(&self, key: &GapKey) -> Result<Option<GapRow>, StoreError> {
        let [a, b, c, d, e, f] = key_params(key);
        Ok(self
            .conn
            .query_row(
                &format!("{GAP_SELECT} WHERE {GAP_KEY_WHERE}"),
                params![a, b, c, d, e, f],
                GapRow::from_row,
            )
            .optional()?)
    }

    /// 同键只前进 `last_seen_revision`，不新建行，也**不改状态**。
    ///
    /// 返回 `(行, 是否新建)`。已关闭的缺口被再次触发时返回的就是那条已关闭的行
    /// （`inserted = false`，`state` 仍是 `resolved`/`superseded`）：调用方据此知道
    /// 「这件事已经处理过」，而不会把它当成新的待办。规格要求「重新出现时新建一条」，
    /// 那一步必须由调用方**换一个 `window_key`** 来做，不能由本方法猜。
    pub fn open_or_touch_gap(
        &self,
        gap: &NewGap,
        now_ms: i64,
    ) -> Result<(GapRow, bool), StoreError> {
        if !gap.state.is_open() {
            return Err(GapError::CreatedAsClosed { state: gap.state }.into());
        }
        if let Some(existing) = self.get_gap(&gap.key)? {
            // 「只前进」在这里落地：取两者较大值，绝不回退。
            let last_seen = existing.last_seen_revision.max(gap.last_seen_revision);
            let [a, b, c, d, e, f] = key_params(&gap.key);
            self.conn.execute(
                &format!(
                    "UPDATE coordination_gaps
                     SET last_seen_revision = ?7, updated_at_ms = ?8
                     WHERE {GAP_KEY_WHERE}"
                ),
                params![a, b, c, d, e, f, last_seen, now_ms],
            )?;
            let mut row = existing;
            row.last_seen_revision = last_seen;
            row.updated_at_ms = now_ms;
            return Ok((row, false));
        }

        let [a, b, c, d, e, f] = key_params(&gap.key);
        self.conn.execute(
            "INSERT INTO coordination_gaps (
                company_id, subject_kind, subject_id, rule_revision, trigger_source, window_key,
                state, first_seen_revision, last_seen_revision,
                resolved_by_revision, superseded_by, created_at_ms, updated_at_ms
             ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, NULL, NULL, ?10, ?10)",
            params![
                a,
                b,
                c,
                d,
                e,
                f,
                gap.state.as_str(),
                gap.first_seen_revision,
                gap.last_seen_revision,
                now_ms,
            ],
        )?;
        let row = self
            .get_gap(&gap.key)?
            .ok_or_else(|| StoreError::Gap(GapError::NotFound))?;
        Ok((row, true))
    }

    /// 关闭缺口。只在 `needs-*` 三态上成功；`resolved`/`superseded` 一律拒。
    ///
    /// 「已解决 → 待补证」不是本方法的职责，也不该有任何方法能做：规格要求重新出现时
    /// **新建**一条并保留旧的已解决记录，库层触发器还会再拦一道。
    pub fn resolve_gap(
        &self,
        key: &GapKey,
        resolved_by_revision: Option<i64>,
        now_ms: i64,
    ) -> Result<GapRow, StoreError> {
        let existing = self
            .get_gap(key)?
            .ok_or(StoreError::Gap(GapError::NotFound))?;
        if !existing.state.is_open() {
            return Err(GapError::IllegalTransition {
                from: existing.state,
                to: GapState::Resolved,
            }
            .into());
        }
        let Some(revision) = resolved_by_revision else {
            return Err(GapError::MissingResolvedRevision.into());
        };
        let [a, b, c, d, e, f] = key_params(key);
        self.conn.execute(
            &format!(
                "UPDATE coordination_gaps
                 SET state = 'resolved', resolved_by_revision = ?7, updated_at_ms = ?8
                 WHERE {GAP_KEY_WHERE}"
            ),
            params![a, b, c, d, e, f, revision, now_ms],
        )?;
        self.get_gap(key)?
            .ok_or_else(|| StoreError::Gap(GapError::NotFound))
    }

    /// 把缺口标为「已被新修订取代」，并指向**新行的 `window_key`**。
    ///
    /// 只在 `needs-*` 三态上成功：`superseded` 是终态，`resolved` 也不许被取代。
    /// **为什么 `resolved` 要拒**（规格「缺口按逻辑键去重且有五态」的换窗口场景 vs
    /// 「缺口关闭必须绑定证据修订」的「结论再次不足」场景）：两条场景在「旧行已解决」这一
    /// 交叉情形上会给出相反的结果——前者要旧行变「被取代」，后者要旧行保持「已解决」并
    /// 保留关闭依据。裁决是**后者优先**：已解决的行不改写，新窗口另起一行。
    /// 这样「这条缺口当初是凭什么关掉的」永远读得出来，而取代关系也不丢（新行自带新窗口）。
    /// 库层另有一道同名触发器，绕过本方法直接改 SQL 也拦得住。
    ///
    /// 被取代行与新行共享 subject / rule / trigger，唯一区别是观察窗口，所以一个
    /// `window_key` 足以定位；指向自己会被库层 CHECK 拦（回放链会成环）。
    pub fn supersede_gap(
        &self,
        key: &GapKey,
        superseded_by: &str,
        now_ms: i64,
    ) -> Result<GapRow, StoreError> {
        let existing = self
            .get_gap(key)?
            .ok_or(StoreError::Gap(GapError::NotFound))?;
        if !existing.state.is_open() {
            return Err(GapError::IllegalTransition {
                from: existing.state,
                to: GapState::Superseded,
            }
            .into());
        }
        if superseded_by == key.window_key {
            return Err(GapError::SelfSupersede.into());
        }
        let [a, b, c, d, e, f] = key_params(key);
        self.conn.execute(
            &format!(
                "UPDATE coordination_gaps
                 SET state = 'superseded', superseded_by = ?7, updated_at_ms = ?8
                 WHERE {GAP_KEY_WHERE}"
            ),
            params![a, b, c, d, e, f, superseded_by, now_ms],
        )?;
        self.get_gap(key)?
            .ok_or_else(|| StoreError::Gap(GapError::NotFound))
    }

    /// 某主体当前还开着的缺口，顺序固定为「创建时间 → 窗口」：
    /// 同一毫秒内也要有确定次序，否则两份相同的缺口会因查询顺序不同而得出不同的「先来后到」。
    pub fn list_open_gaps(
        &self,
        company_id: &str,
        subject_kind: SubjectKind,
        subject_id: &str,
    ) -> Result<Vec<GapRow>, StoreError> {
        let mut stmt = self.conn.prepare(&format!(
            "{GAP_SELECT} WHERE company_id = ?1 AND subject_kind = ?2 AND subject_id = ?3
               AND state LIKE 'needs-%'
             ORDER BY created_at_ms, window_key"
        ))?;
        let rows = stmt.query_map(
            params![company_id, subject_kind.as_str(), subject_id],
            GapRow::from_row,
        )?;
        Ok(rows.collect::<Result<Vec<_>, _>>()?)
    }
}

impl GapRow {
    fn from_row(row: &Row<'_>) -> rusqlite::Result<Self> {
        let kind: String = row.get(1)?;
        let state: String = row.get(6)?;
        Ok(Self {
            key: GapKey {
                company_id: row.get(0)?,
                subject_kind: SubjectKind::parse(&kind).unwrap_or(SubjectKind::WorkPackage),
                subject_id: row.get(2)?,
                rule_revision: row.get(3)?,
                trigger_source: row.get(4)?,
                window_key: row.get(5)?,
            },
            state: GapState::parse(&state).unwrap_or(GapState::NeedsEvidence),
            first_seen_revision: row.get(7)?,
            last_seen_revision: row.get(8)?,
            resolved_by_revision: row.get(9)?,
            superseded_by: row.get(10)?,
            created_at_ms: row.get(11)?,
            updated_at_ms: row.get(12)?,
        })
    }
}
