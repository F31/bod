//! 业务审计事件（CR-002）的读写。
//!
//! 审计表 append-only：库层 trigger 拒绝 UPDATE/DELETE，读侧出现表外动作或
//! 表外决策一律报错，不静默回退——那说明有人绕过应用写库。

use super::*;

/// 审计表的读取列顺序。集中一处，避免三处查询各写一份列清单后互相错位。
const AUDIT_SELECT: &str = "SELECT sequence, company_id, correlation_id, actor_id, action,
            scope_company, scope_project, scope_issue, basis, decision, reason,
            decided_at, recorded_at_ms
     FROM audit_events";

/// 审计行映射。表外动作或表外决策一律报错，不静默回退：
/// 库里出现应用不认识的取值，说明有人绕过应用写库，读侧必须炸出来。
fn map_audit_row(row: &rusqlite::Row<'_>) -> rusqlite::Result<AuditRecord> {
    let action_text: String = row.get(4)?;
    let action = AuditAction::parse(&action_text).ok_or_else(|| {
        rusqlite::Error::FromSqlConversionFailure(
            4,
            rusqlite::types::Type::Text,
            Box::new(std::io::Error::new(
                std::io::ErrorKind::InvalidData,
                format!("audit_events.action 出现表外值：{action_text}"),
            )),
        )
    })?;
    let decision_text: String = row.get(9)?;
    let decision = AuditDecision::parse(&decision_text).ok_or_else(|| {
        rusqlite::Error::FromSqlConversionFailure(
            9,
            rusqlite::types::Type::Text,
            Box::new(std::io::Error::new(
                std::io::ErrorKind::InvalidData,
                format!("audit_events.decision 出现表外值：{decision_text}"),
            )),
        )
    })?;
    Ok(AuditRecord {
        sequence: row.get(0)?,
        event: AuditEvent {
            company_id: row.get(1)?,
            correlation_id: row.get(2)?,
            actor: DomainId::new(row.get::<_, String>(3)?),
            action,
            scope: Scope {
                company_id: DomainId::new(row.get::<_, String>(5)?),
                project_id: row.get::<_, Option<String>>(6)?.map(DomainId::new),
                issue_id: row.get::<_, Option<String>>(7)?.map(DomainId::new),
            },
            basis: row.get(8)?,
            decision,
            reason: row.get(10)?,
            decided_at: row.get(11)?,
        },
        recorded_at_ms: row.get(12)?,
    })
}

impl SqliteStore {
    /// 按关联 ID 读一条审计链（CR-002）。顺序由自增序号决定：
    /// 同一毫秒内可能写入多条，按时间戳排会得到不稳定顺序。
    pub fn list_audit_events(
        &self,
        company_id: &str,
        correlation_id: &str,
    ) -> Result<Vec<AuditRecord>, StoreError> {
        let mut stmt = self.conn.prepare(&format!(
            "{AUDIT_SELECT} WHERE company_id = ?1 AND correlation_id = ?2 ORDER BY sequence ASC"
        ))?;
        let rows = stmt.query_map(params![company_id, correlation_id], map_audit_row)?;
        rows.collect::<Result<Vec<_>, _>>().map_err(StoreError::Sql)
    }

    /// 按决策计数：§9 的拒绝率与审计分布都从这里出。
    pub fn count_audit_events(
        &self,
        company_id: &str,
        decision: AuditDecision,
    ) -> Result<i64, StoreError> {
        self.conn
            .query_row(
                "SELECT COUNT(*) FROM audit_events WHERE company_id = ?1 AND decision = ?2",
                params![company_id, decision.as_str()],
                |row| row.get(0),
            )
            .map_err(StoreError::Sql)
    }

    /// 最近的审计行（序号降序）。`limit` 由调用方给，不设默认值——
    /// 一个「顺手全表读」的默认值会在审计表变大后变成事故。
    pub fn latest_audit_events(
        &self,
        company_id: &str,
        limit: usize,
    ) -> Result<Vec<AuditRecord>, StoreError> {
        let mut stmt = self.conn.prepare(&format!(
            "{AUDIT_SELECT} WHERE company_id = ?1 ORDER BY sequence DESC LIMIT ?2"
        ))?;
        let rows = stmt.query_map(params![company_id, limit as i64], map_audit_row)?;
        rows.collect::<Result<Vec<_>, _>>().map_err(StoreError::Sql)
    }
}

impl<'a> UnitOfWork<'a> {
    /// 追加一条审计事件（CR-002）。
    ///
    /// 只有 INSERT：审计不可改写，所以没有 upsert。重复写同一条事件不是幂等问题，
    /// 而是调用方逻辑问题——去重会把「同一动作被执行了两次」这件事抹掉。
    ///
    /// 必须先过 `AuditEvent::validate()`。库层的 CHECK 只兜「决策与原因不一致」，
    /// 拦不住「理由文本里带令牌」——两道闸门分工不同，别以为有库约束就够了。
    pub fn append_audit_event(
        &self,
        event: &crate::audit_log::AuditEvent,
        recorded_at_ms: i64,
    ) -> Result<i64, StoreError> {
        insert_audit_event(self.conn, event, recorded_at_ms)
    }
}

/// 审计行的唯一 INSERT。
///
/// 两道闸门都在这里：`validate()` 拦「字段为空 / 决策与原因不一致 / 文本里带凭据」，
/// 库层 CHECK 只兜决策与原因那一半，拦不住凭据形态——所以不能因为库里有约束就跳过校验。
///
/// 为什么是自由函数而不是 `UnitOfWork` 上的方法：`SqliteStore` 已有同名方法，
/// 再在 `UnitOfWork` 上加一个同名的，会让 `self.append_audit_event(..)` 在两个候选之间
/// 产生歧义（`delivery.rs` 里十几处调用会一起报 E0034）。共用一个自由函数就够了——
/// 两种持有者都能把 `&Connection` 拿出来。
pub(super) fn insert_audit_event(
    conn: &Connection,
    event: &crate::audit_log::AuditEvent,
    recorded_at_ms: i64,
) -> Result<i64, StoreError> {
    event.validate().map_err(StoreError::Audit)?;
    conn.execute(
        "INSERT INTO audit_events (
            company_id, correlation_id, actor_id, action,
            scope_company, scope_project, scope_issue,
            basis, decision, reason, decided_at, recorded_at_ms
         ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12)",
        params![
            event.company_id,
            event.correlation_id,
            event.actor.as_str(),
            event.action.as_str(),
            event.scope.company_id.as_str(),
            event.scope.project_id.as_ref().map(DomainId::as_str),
            event.scope.issue_id.as_ref().map(DomainId::as_str),
            event.basis,
            event.decision.as_str(),
            event.reason,
            event.decided_at,
            recorded_at_ms,
        ],
    )?;
    Ok(conn.last_insert_rowid())
}

impl SqliteStore {
    /// 在**业务事务之外**补写一条拒绝审计（P8 3.5）。
    ///
    /// 为什么不能用 `UnitOfWork`：拒绝意味着业务事务要回滚，同事务里的审计行会被
    /// 一起带走——那正是「拒绝无痕」的成因。这里自己开一段短事务，与业务写入互不
    /// 相干：业务行回滚归零，审计行留下。
    ///
    /// 为什么不需要「另一个连接」：`&self` 拿到的是同一条连接，但此时业务事务已经
    /// 结束（`UnitOfWork` 持有 `&mut Connection`，它活着的时候编译器不允许这里拿
    /// `&self`）。所以「事务之外」不是靠自觉，而是被借用检查器强制的。
    ///
    /// 只接受 `denied`：业务写入的 `allowed` 审计必须与业务行同事务，事后补一条
    /// 放行等于给一个可能没发生的事实作证（见 `AuditRejection::ExpectsDenial`）。
    pub fn record_write_rejection(
        &self,
        event: &crate::audit_log::AuditEvent,
        recorded_at_ms: i64,
    ) -> Result<i64, StoreError> {
        if event.decision != AuditDecision::Denied {
            return Err(StoreError::Audit(
                crate::audit_log::AuditRejection::ExpectsDenial,
            ));
        }
        // 先校验再开事务：校验失败不该在连接上留下任何状态。
        event.validate().map_err(StoreError::Audit)?;
        self.conn.execute_batch("BEGIN IMMEDIATE")?;
        let outcome = self.insert_audit_row(event, recorded_at_ms);
        match outcome {
            Ok(sequence) => {
                self.conn.execute_batch("COMMIT")?;
                Ok(sequence)
            }
            Err(err) => {
                // 回滚失败不该盖掉真正的错误：写不进去的原因才是要报的那条。
                let _ = self.conn.execute_batch("ROLLBACK");
                Err(err)
            }
        }
    }

    /// `record_write_rejection` 的插入段。与 `UnitOfWork::append_audit_event` 共用
    /// 同一份列清单与参数顺序——两处各写一份，列序漂移时只会得到一条「写进去了但
    /// 字段错位」的审计，比报错难查得多。
    fn insert_audit_row(
        &self,
        event: &crate::audit_log::AuditEvent,
        recorded_at_ms: i64,
    ) -> Result<i64, StoreError> {
        self.conn.execute(
            "INSERT INTO audit_events (
                company_id, correlation_id, actor_id, action,
                scope_company, scope_project, scope_issue,
                basis, decision, reason, decided_at, recorded_at_ms
             ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12)",
            params![
                event.company_id,
                event.correlation_id,
                event.actor.as_str(),
                event.action.as_str(),
                event.scope.company_id.as_str(),
                event.scope.project_id.as_ref().map(DomainId::as_str),
                event.scope.issue_id.as_ref().map(DomainId::as_str),
                event.basis,
                event.decision.as_str(),
                event.reason,
                event.decided_at,
                recorded_at_ms,
            ],
        )?;
        Ok(self.conn.last_insert_rowid())
    }
}
