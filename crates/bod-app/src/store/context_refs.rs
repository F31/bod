//! 上下文引用的库层（P2 任务 3.1 的前置）。
//!
//! 值判断在 [`crate::context_refs`]：状态怎么分、空串怎么折、不认识的版本怎么降级。
//! 这里只做两件事——**把已经成立的引用写下来**，以及**把最新一条读回成读面形态**。
//!
//! 三条刻意的取舍：
//!
//! 1. **写入不做语义校验。** 这些字段这一版不参与判定，写进来的东西读回时也不做推断；
//!    入口只校验形态（字段非空、主体类型认识、版本 >= 1），语义归将来的启用切片。
//! 2. **重复登记不是故障。** `ref_id` 唯一；第二次写同一个标识只可能是重放或双写，
//!    处置是「换标识」或「查已有记录」，不是重试。所以给它单独的稳定码，
//!    不混进 `StoreError::Sql`——后者会被当成数据库故障去查磁盘。
//! 3. **读最新一条，不做合并。** 同一条对象换过引用时，旧记录仍留在库里可查；
//!    读面只回答「现在指向哪儿」。合并两份引用会造出一条从没存在过的记录。

use rusqlite::{Connection, OptionalExtension, params};

use super::{SqliteStore, StoreError};
use crate::context_refs::{
    ContextRefColumns, ContextRefView, SUPPORTED_SCHEMA_VERSION, is_known_subject_kind,
};

/// 写入一条上下文引用需要的全部事实（都是落库值，不做换算）。
pub struct NewContextRefs<'a> {
    /// 由调用方派生且唯一。重复标识在库里被拒，不会静默覆盖。
    pub ref_id: &'a str,
    pub company_id: &'a str,
    pub project_id: &'a str,
    pub subject_kind: &'a str,
    pub subject_id: &'a str,
    /// 写入方声明的语义版本。
    pub schema_version: i64,
    pub columns: ContextRefColumns<'a>,
    pub written_at_ms: i64,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ContextRefError {
    /// 缺主键或公司/主体类型/主体标识。
    EmptyField(&'static str),
    /// 主体类型不在本版本认识的两类里。**不静默当成「没有引用」**：
    /// 那会把一个不认识的引用面读成「什么都没登记」。
    UnknownSubjectKind(String),
    /// 版本号小于 1（库里的 CHECK 也拦，这里先给出可读的拒绝原因）。
    InvalidSchemaVersion(i64),
    /// 五项全空。一次「有引用」的登记必须至少指向一个东西；
    /// 全空记录只会在读面制造一条「登记了但什么都没有」的假事实。
    NothingToRecord,
    /// 同一个 `ref_id` 已经写过。
    DuplicateRef { ref_id: String },
}

impl ContextRefError {
    pub fn code(&self) -> &'static str {
        match self {
            Self::EmptyField(_) => "context-ref-missing-field",
            Self::UnknownSubjectKind(_) => "context-ref-unknown-subject-kind",
            Self::InvalidSchemaVersion(_) => "context-ref-invalid-schema-version",
            Self::NothingToRecord => "context-ref-nothing-to-record",
            Self::DuplicateRef { .. } => "context-ref-duplicate-id",
        }
    }

    pub fn explain(&self) -> String {
        match self {
            Self::EmptyField(name) => format!("上下文引用缺少 {name}"),
            Self::UnknownSubjectKind(kind) => {
                format!("不认识的主体类型：{kind}（本版本只认 decision / resume-action）")
            }
            Self::InvalidSchemaVersion(version) => {
                format!("上下文引用的 schema 版本不合法：{version}")
            }
            Self::NothingToRecord => "五项引用全为空：一次登记至少要指向一个东西".to_string(),
            Self::DuplicateRef { ref_id } => format!("上下文引用标识已存在：{ref_id}"),
        }
    }
}

impl std::fmt::Display for ContextRefError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.explain())
    }
}

impl std::error::Error for ContextRefError {}

// SQLite 扩展错误码：`ConstraintViolation` 同时覆盖 CHECK 与 UNIQUE，
// 混为一谈会把「字段为空」报成「标识重复」。
const SQLITE_CONSTRAINT_PRIMARYKEY: i32 = 1555;
const SQLITE_CONSTRAINT_UNIQUE: i32 = 2067;

impl SqliteStore {
    /// 登记一条上下文引用。追加式：已写下的引用不会被覆盖，重复写直接拒绝。
    pub fn record_context_refs(&self, row: &NewContextRefs<'_>) -> Result<(), StoreError> {
        for (value, name) in [
            (row.ref_id, "ref_id"),
            (row.company_id, "company_id"),
            (row.subject_kind, "subject_kind"),
            (row.subject_id, "subject_id"),
        ] {
            if value.trim().is_empty() {
                return Err(StoreError::ContextRefs(ContextRefError::EmptyField(name)));
            }
        }
        if !is_known_subject_kind(row.subject_kind) {
            return Err(StoreError::ContextRefs(
                ContextRefError::UnknownSubjectKind(row.subject_kind.to_string()),
            ));
        }
        if row.schema_version < 1 {
            return Err(StoreError::ContextRefs(
                ContextRefError::InvalidSchemaVersion(row.schema_version),
            ));
        }
        if row.columns.is_empty() {
            return Err(StoreError::ContextRefs(ContextRefError::NothingToRecord));
        }
        self.conn
            .execute(
                "INSERT INTO delivery_context_refs (
                     ref_id, company_id, project_id, subject_kind, subject_id,
                     schema_version, decision_ref, mandate_ref, session_ref,
                     source_event_id, milestone, written_at_ms
                 ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12)",
                params![
                    row.ref_id,
                    row.company_id,
                    row.project_id,
                    row.subject_kind,
                    row.subject_id,
                    row.schema_version,
                    row.columns.decision_ref,
                    row.columns.mandate_ref,
                    row.columns.session_ref,
                    row.columns.source_event_id,
                    row.columns.milestone,
                    row.written_at_ms,
                ],
            )
            .map(|_| ())
            .map_err(|err| match err {
                rusqlite::Error::SqliteFailure(inner, _)
                    if inner.extended_code == SQLITE_CONSTRAINT_UNIQUE
                        || inner.extended_code == SQLITE_CONSTRAINT_PRIMARYKEY =>
                {
                    StoreError::ContextRefs(ContextRefError::DuplicateRef {
                        ref_id: row.ref_id.to_string(),
                    })
                }
                other => StoreError::Sql(other),
            })
    }

    /// 读一条对象最新登记的引用。
    ///
    /// 取 `written_at_ms` 最大的一条；同一毫秒有两条时取版本更高的那条——
    /// 版本越高越可能超出本版本能解释的范围，取它才是保守的一侧。
    /// 没有记录返回 [`ContextRefView::absent`]，与「登记了但读不懂」分开。
    pub fn load_context_refs(
        &self,
        company_id: &str,
        subject_kind: &str,
        subject_id: &str,
    ) -> Result<ContextRefView, StoreError> {
        load_context_refs_on(&self.conn, company_id, subject_kind, subject_id)
    }
}

/// 在给定连接上读一条对象最新登记的引用。
///
/// 独立成一个函数是为了让「已在事务里的装配路径」（接续快照持 `&Connection`）
/// 复用同一套取最新 + 版本判定，而不是另写一份 SQL——两份 SQL 迟早会漂移，
/// 而这里漂移的后果是同一个对象在两个读面上显示两种引用状态。
pub(crate) fn load_context_refs_on(
    conn: &Connection,
    company_id: &str,
    subject_kind: &str,
    subject_id: &str,
) -> Result<ContextRefView, StoreError> {
    if !is_known_subject_kind(subject_kind) {
        return Err(StoreError::ContextRefs(
            ContextRefError::UnknownSubjectKind(subject_kind.to_string()),
        ));
    }
    let mut stmt = conn.prepare(
        "SELECT schema_version, decision_ref, mandate_ref, session_ref,
                source_event_id, milestone
         FROM delivery_context_refs
         WHERE company_id = ?1 AND subject_kind = ?2 AND subject_id = ?3
         ORDER BY written_at_ms DESC, schema_version DESC
         LIMIT 1",
    )?;
    let row = stmt
        .query_row(params![company_id, subject_kind, subject_id], |row| {
            Ok((
                row.get::<_, i64>(0)?,
                row.get::<_, String>(1)?,
                row.get::<_, String>(2)?,
                row.get::<_, String>(3)?,
                row.get::<_, String>(4)?,
                row.get::<_, String>(5)?,
            ))
        })
        .optional()?;
    let Some((schema_version, decision_ref, mandate_ref, session_ref, source_event_id, milestone)) =
        row
    else {
        return Ok(ContextRefView::absent());
    };
    if schema_version > SUPPORTED_SCHEMA_VERSION {
        return Ok(ContextRefView::unsupported(schema_version));
    }
    Ok(ContextRefView::present(
        schema_version,
        ContextRefColumns {
            decision_ref: decision_ref.as_str(),
            mandate_ref: mandate_ref.as_str(),
            session_ref: session_ref.as_str(),
            source_event_id: source_event_id.as_str(),
            milestone: milestone.as_str(),
        },
    ))
}
