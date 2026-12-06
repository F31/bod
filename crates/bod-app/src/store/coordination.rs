//! 协调运行记录的读写（P9 / v1.3.4 §16）。
//!
//! 只有本模块碰 `coordination_runs`。表是追加式（触发器拒 UPDATE/DELETE），
//! 所以这里**没有** update/delete 方法——不是忘了写，是不该有。
//!
//! 读取一律按 `company_id` 限定：跨公司可见性不是本模块能决定的事，
//! 只做「给定公司内的读取」，授权过滤仍在调用方。
//!
//! 两层入口共用同一份 SQL：`SqliteStore` 用于独立读写（命令层查历史），
//! `UnitOfWork` 用于**与业务写入同事务**登记（4.4 的接线要求）。
//! 没有把 `UnitOfWork` 版本写成「开个新事务再写一条」——那样提交失败时
//! 运行记录会留下、或者反过来两者都不留，两种都不是「同一次运行」的意思。

use super::*;
use crate::coordination_run::CoordinationRunRow;
use crate::resume_inspect::{ResumeGap, ResumePackage, ResumeSnapshot, ResumeUnknownAction};
use rusqlite::{OptionalExtension, Row, params};

const RUN_SELECT: &str = "SELECT run_id, company_id, project_id, trigger_kind, trigger_revision,
        branch, planning_calls, commit_outcome, commit_note, claim_id,
        generation_before, generation_after, created_at_ms
     FROM coordination_runs";

/// 追加一条运行记录。返回 `false` 表示同 `run_id` 已存在（主键冲突），
/// 由调用方决定是「重放」还是「错用」——库层不替它猜。
fn insert_run(conn: &Connection, row: &CoordinationRunRow) -> Result<bool, StoreError> {
    let inserted = conn.execute(
        "INSERT INTO coordination_runs (
            run_id, company_id, project_id, trigger_kind, trigger_revision,
            branch, planning_calls, commit_outcome, commit_note, claim_id,
            generation_before, generation_after, created_at_ms
         ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13)
         ON CONFLICT(run_id) DO NOTHING",
        params![
            row.run_id,
            row.company_id,
            row.project_id,
            row.trigger_kind,
            row.trigger_revision,
            row.branch,
            row.planning_calls,
            row.commit_outcome,
            row.commit_note,
            row.claim_id,
            row.generation_before as i64,
            row.generation_after as i64,
            row.created_at_ms,
        ],
    )?;
    Ok(inserted == 1)
}

fn get_run(
    conn: &Connection,
    company_id: &str,
    run_id: &str,
) -> Result<Option<CoordinationRunRow>, StoreError> {
    Ok(conn
        .query_row(
            &format!("{RUN_SELECT} WHERE company_id = ?1 AND run_id = ?2"),
            params![company_id, run_id],
            CoordinationRunRow::from_row,
        )
        .optional()?)
}

/// 按项目列出运行记录，顺序固定为「时间 → run_id」：同一毫秒内也要有确定次序，
/// 否则两份相同的记录会因查询顺序不同而得出不同的「第一次运行是哪次」。
fn list_runs(
    conn: &Connection,
    company_id: &str,
    project_id: &str,
) -> Result<Vec<CoordinationRunRow>, StoreError> {
    let mut stmt = conn.prepare(&format!(
        "{RUN_SELECT} WHERE company_id = ?1 AND project_id = ?2
         ORDER BY created_at_ms, run_id"
    ))?;
    let rows = stmt.query_map(
        params![company_id, project_id],
        CoordinationRunRow::from_row,
    )?;
    Ok(rows.collect::<Result<Vec<_>, _>>()?)
}

fn inspect_resume(
    conn: &Connection,
    company_id: &str,
    project_id: &str,
) -> Result<ResumeSnapshot, StoreError> {
    let generation: Option<i64> = conn.query_row(
        "SELECT MAX(generation) FROM organization_generations
         WHERE company_id = ?1 AND project_id = ?2",
        params![company_id, project_id],
        |row| row.get(0),
    )?;
    let generation = generation.map_or(1, |value| value.max(1) as u64);

    let mut package_stmt = conn.prepare(
        "SELECT i.uid, i.owner_id, i.phase, COALESCE(t.generation, 1), t.revision_id
         FROM issues i
         LEFT JOIN work_package_tiers t ON t.issue_uid = i.uid
         WHERE i.company_id = ?1 AND i.project_id = ?2
         ORDER BY i.uid",
    )?;
    let packages = package_stmt
        .query_map(params![company_id, project_id], |row| {
            Ok(ResumePackage {
                issue_uid: row.get(0)?,
                owner_id: row.get(1)?,
                phase: row.get(2)?,
                generation: row.get::<_, i64>(3)? as u64,
                revision_id: row.get(4)?,
            })
        })?
        .collect::<Result<Vec<_>, _>>()?;

    let mut gap_stmt = conn.prepare(
        "SELECT g.subject_id, g.state, g.rule_revision, g.trigger_source, g.window_key
         FROM coordination_gaps g
         INNER JOIN issues i
            ON i.uid = g.subject_id AND i.company_id = g.company_id
         WHERE g.company_id = ?1 AND i.project_id = ?2
           AND g.subject_kind = 'work_package'
           AND g.state LIKE 'needs-%'
         ORDER BY g.created_at_ms, g.window_key",
    )?;
    let open_gaps = gap_stmt
        .query_map(params![company_id, project_id], |row| {
            Ok(ResumeGap {
                subject_id: row.get(0)?,
                state: row.get(1)?,
                rule_revision: row.get(2)?,
                trigger_source: row.get(3)?,
                window_key: row.get(4)?,
            })
        })?
        .collect::<Result<Vec<_>, _>>()?;

    let mut unknown_stmt = conn.prepare(
        "SELECT o.event_or_command_id, o.destination_id, o.attempts,
                CASE WHEN t.project_id IS NOT NULL AND i.uid IS NULL AND cf.project_id IS NULL THEN t.project_id
                     WHEN t.project_id IS NULL AND i.uid IS NOT NULL AND cf.project_id IS NULL THEN bs.project_id
                     WHEN t.project_id IS NULL AND i.uid IS NULL AND cf.project_id IS NOT NULL THEN cs.project_id
                     ELSE NULL END,
                CASE WHEN t.project_id IS NOT NULL AND i.uid IS NULL AND cf.project_id IS NULL THEN b.target_id ELSE NULL END
         FROM outbox_deliveries o
         LEFT JOIN delivery_send_intents s
           ON s.company_id = o.company_id AND s.send_intent_id = o.event_or_command_id
          AND s.target_channel = o.destination_id
         LEFT JOIN delivery_send_intent_bindings b
           ON b.company_id = s.company_id AND b.send_intent_id = s.send_intent_id
          AND b.tracking_id = s.tracking_id
         LEFT JOIN delivery_tracking t
           ON t.company_id = b.company_id AND t.tracking_id = b.tracking_id
          AND t.project_id = b.project_id
         LEFT JOIN budget_outbox_scopes bs
           ON bs.event_or_command_id = o.event_or_command_id AND bs.destination_id = o.destination_id
          AND bs.company_id = o.company_id
         LEFT JOIN reservations r
           ON r.reservation_id = bs.reservation_id AND r.company_id = bs.company_id
          AND r.project_id = bs.project_id AND r.work_package_id = bs.work_package_id
          AND r.logical_key = o.event_or_command_id AND o.queue_key = bs.work_package_id
         LEFT JOIN ledger_entries l
           ON l.entry_id = 'ledger-reserve-' || r.reservation_id AND l.reservation_id = r.reservation_id
          AND l.company_id = bs.company_id AND l.project_id = bs.project_id
          AND l.work_package_id = bs.work_package_id AND l.entry_kind = 'reserve'
         LEFT JOIN issues i
           ON i.uid = bs.work_package_id AND i.company_id = bs.company_id
          AND i.project_id = bs.project_id AND l.entry_id IS NOT NULL
         LEFT JOIN cleanup_outbox_scopes cs
           ON cs.event_or_command_id = o.event_or_command_id AND cs.destination_id = o.destination_id
          AND cs.company_id = o.company_id
         LEFT JOIN cleanup_requests cr ON cr.request_id = cs.request_id AND cr.company_id = cs.company_id
          AND cr.request_id = o.event_or_command_id AND o.destination_id = 'cleanup'
          AND o.queue_key = 'cleanup:' || cr.target_kind || ':' || cr.target_id
          AND o.request_digest = cr.target_kind || ':' || cr.target_id || '|' || cr.request_id
         LEFT JOIN cleanup_project_facts cf ON cf.request_id = cr.request_id
          AND cf.company_id = cs.company_id AND cf.project_id = cs.project_id
         WHERE o.company_id = ?1 AND o.status = 'unknown'
         ORDER BY o.created_at_ms, o.event_or_command_id, o.destination_id",
    )?;
    let unknown_actions = {
        // 先把行收完再补引用：`unknown_stmt` 借住了 `conn`，逐行再查一次引用时
        // 需要能再借一次同一个连接。先出块让语句析构，避免两份借用挤在一起。
        let rows = unknown_stmt
            .query_map(params![company_id], |row| {
                Ok((
                    row.get::<_, String>(0)?,
                    row.get::<_, String>(1)?,
                    row.get::<_, i64>(2)?,
                    row.get::<_, Option<String>>(3)?,
                    row.get::<_, Option<String>>(4)?,
                ))
            })?
            .collect::<Result<Vec<_>, _>>()?;
        rows.into_iter()
            .map(
                |(event_or_command_id, destination_id, attempts, project_id, target_id)| {
                    // 引用的读取口径与待决面共用同一份实现（取最新一条 + 版本判定）。
                    // 另写一份 SQL 的话，同一个对象在两个读面上迟早会给出两种状态。
                    //
                    // 主体标识用「事件 + 目的地」：同一个事件发往两个目的地是两条动作，
                    // 只用事件标识会让两条共享同一份引用。
                    let subject_id = crate::context_refs::resume_action_subject_id(
                        &event_or_command_id,
                        &destination_id,
                    );
                    let context_refs = super::context_refs::load_context_refs_on(
                        conn,
                        company_id,
                        crate::context_refs::SUBJECT_RESUME_ACTION,
                        &subject_id,
                    )?;
                    Ok(ResumeUnknownAction {
                        event_or_command_id,
                        destination_id,
                        attempts: attempts as u32,
                        project_id: project_id.clone(),
                        target_id: if project_id.is_some() {
                            target_id
                        } else {
                            None
                        },
                        context_refs,
                    })
                },
            )
            .collect::<Result<Vec<_>, StoreError>>()?
    };

    Ok(ResumeSnapshot {
        company_id: company_id.to_string(),
        project_id: project_id.to_string(),
        generation,
        packages,
        open_gaps,
        unknown_actions,
    })
}

impl SqliteStore {
    pub fn insert_coordination_run(&self, row: &CoordinationRunRow) -> Result<bool, StoreError> {
        insert_run(&self.conn, row)
    }

    pub fn get_coordination_run(
        &self,
        company_id: &str,
        run_id: &str,
    ) -> Result<Option<CoordinationRunRow>, StoreError> {
        get_run(&self.conn, company_id, run_id)
    }

    pub fn list_coordination_runs(
        &self,
        company_id: &str,
        project_id: &str,
    ) -> Result<Vec<CoordinationRunRow>, StoreError> {
        list_runs(&self.conn, company_id, project_id)
    }

    /// 长程接续投影（P11 / LR01）。只读，不写 outbox、不推进代次。
    pub fn inspect_resume(
        &self,
        company_id: &str,
        project_id: &str,
    ) -> Result<ResumeSnapshot, StoreError> {
        inspect_resume(&self.conn, company_id, project_id)
    }
}

impl UnitOfWork<'_> {
    /// 在**当前事务里**追加一条运行记录（4.4：与业务写入同生共死）。
    ///
    /// 与 [`SqliteStore::insert_coordination_run`] 是同一份 SQL、同一套约束；
    /// 分两个入口只是因为一个持连接、一个持事务，不是两套规则。
    pub fn insert_coordination_run(&self, row: &CoordinationRunRow) -> Result<bool, StoreError> {
        insert_run(self.conn, row)
    }

    /// 事务内读回：提交后复核与「同一次运行只登记一次」都要在事务里判，
    /// 拿事务外的连接去读会看不到本事务尚未提交的行。
    pub fn get_coordination_run(
        &self,
        company_id: &str,
        run_id: &str,
    ) -> Result<Option<CoordinationRunRow>, StoreError> {
        get_run(self.conn, company_id, run_id)
    }

    pub fn list_coordination_runs(
        &self,
        company_id: &str,
        project_id: &str,
    ) -> Result<Vec<CoordinationRunRow>, StoreError> {
        list_runs(self.conn, company_id, project_id)
    }
}

impl CoordinationRunRow {
    fn from_row(row: &Row<'_>) -> rusqlite::Result<Self> {
        Ok(Self {
            run_id: row.get(0)?,
            company_id: row.get(1)?,
            project_id: row.get(2)?,
            trigger_kind: row.get(3)?,
            trigger_revision: row.get(4)?,
            branch: row.get(5)?,
            planning_calls: row.get(6)?,
            commit_outcome: row.get(7)?,
            commit_note: row.get(8)?,
            claim_id: row.get(9)?,
            // SQLite 的整数是 i64，而代次在代码里是 u64（与 `latest_generation` 一致）。
            // 这一层的换算是既有约定（`organization_generations` 的读写同样这么写），
            // 负值只可能来自外部直接写库，按 0 解释而不是回绕成天文数字。
            generation_before: row.get::<_, i64>(10)?.max(0) as u64,
            generation_after: row.get::<_, i64>(11)?.max(0) as u64,
            created_at_ms: row.get(12)?,
        })
    }
}
