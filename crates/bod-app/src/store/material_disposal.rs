//! 材料处置三分开的库层：三件独立的事，三套独立写入（V1.6.1 切片 1 / PRIV-T2）。
//!
//! 判定与预览在 [`crate::material_disposal`]，这里只做装配与写入。四条约定：
//!
//! 1. **删门禁在事务内重算。** 预览给的是「当时能不能删」，执行时再算一次——
//!    预览与执行之间可能有人新挂了一条引用，只信预览就会越权删除别人的材料。
//! 2. **拒绝也留台账。** 删除被门禁挡住时写 `outcome = refused` 并落一条
//!    `decision = denied` 的审计；不写的话，「试着删过但没删掉」与「从来没试过」
//!    在事后追责时长得一样。
//! 3. **no-op 不写台账。** 已经是目标状态（引用已移除、访问已撤销、材料已删）
//!    时返回 `applied = false`，不追加第二条记录、不写审计——与 `store::revoke`
//!    的取舍一致：只记真发生的事，重放不该留下第二条。
//! 4. **审计的 `reason` 只放固定文案。** 材料标识、目标标识都可能含外部可控字符串，
//!    拼进审计会撞上脱敏闸门，一个叫 `secret-...` 的目标就能让整条处置回滚。

use rusqlite::{Connection, OptionalExtension, params};

use super::{SqliteStore, StoreError, UnitOfWork};
use crate::audit_log::{AuditAction, AuditEvent};
use crate::domain::{DomainId, Scope};
use crate::material_disposal::ExportedCopyCommand;
use crate::material_disposal::{
    self, BackupWindow, DisposalAction, DisposalFacts, DisposalPreview, ImpactArea, OtherTargetRef,
    ReadFacts, ReadVerdict, Receipt, ReceiptItem, ReceiptOutcome, ReceiptState, ViewerScope,
};

/// 登记一份材料。重复登记不覆盖已有行：保留期与归属改口径要另立事实，
/// 不能靠一次「再登记」把历史改掉。
pub struct MaterialRow<'a> {
    pub material_id: &'a str,
    pub company_id: &'a str,
    pub project_id: &'a str,
    pub customer_id: &'a str,
    pub storage_ref: &'a str,
    pub retain_until_ms: i64,
    pub created_at_ms: i64,
}

/// 给目标挂一条材料引用。同一（公司, 目标, 材料）只有一行：
/// 重复挂是幂等的，已移除的引用会被重新激活（历史留在台账里）。
pub struct ReferenceRow<'a> {
    pub reference_id: &'a str,
    pub company_id: &'a str,
    pub project_id: &'a str,
    pub target_id: &'a str,
    pub material_id: &'a str,
    pub customer_id: &'a str,
    pub added_by: &'a str,
    pub added_at_ms: i64,
}

/// 授予某主体对某材料的共享访问。同一（公司, 材料, 主体）只有一行。
pub struct AccessGrantRow<'a> {
    pub grant_id: &'a str,
    pub company_id: &'a str,
    pub material_id: &'a str,
    pub principal_id: &'a str,
    pub granted_at_ms: i64,
}

/// 读权查询：谁、看哪个目标上的哪份材料。
pub struct ReadQuery<'a> {
    pub company_id: &'a str,
    pub principal_id: &'a str,
    pub target_id: &'a str,
    pub material_id: &'a str,
}

/// 一次处置命令。三个动作共用一个结构，各自只填自己那一格：
/// `target_id` 只有移除引用用，`principal_id` 只有撤销访问用。
pub struct DisposalCommand<'a> {
    /// 台账主键。由调用方给，便于把同一次用户动作的台账与审计对起来。
    pub disposal_id: &'a str,
    pub company_id: &'a str,
    pub material_id: &'a str,
    pub target_id: &'a str,
    pub principal_id: &'a str,
    pub actor_id: &'a str,
    pub correlation_id: &'a str,
    pub decided_at: &'a str,
    /// 人可读说明。进台账，不进审计（审计的 reason 只放固定文案）。
    pub reason: &'a str,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DisposalOutcome {
    pub action: DisposalAction,
    /// 是否真的改变了状态。`false` 表示已经是目标状态，本次没有新增台账行。
    pub applied: bool,
    /// 写入的台账行；no-op 时为 `None`。
    pub record_id: Option<String>,
    /// 给人看的结果说明（含被拒原因）。
    pub note: String,
}

/// 台账行。恢复路径按 `created_at_ms` 升序重放（任务 1.5）。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DisposalRecordRow {
    pub disposal_id: String,
    pub action: String,
    pub material_id: String,
    pub target_id: String,
    pub principal_id: String,
    pub actor_id: String,
    pub outcome: String,
    pub reason: String,
    pub created_at_ms: i64,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum DisposalError {
    /// 缺公司、材料、操作者或台账主键。
    EmptyField(&'static str),
    /// 移除引用却没给目标：不知道该关哪个目标的读权。
    MissingTarget,
    /// 撤销访问却没给主体：不知道该撤谁的权。
    MissingPrincipal,
    MaterialNotFound,
    /// 要移除的引用不存在：可能是目标标识写错，也可能是这条引用从来没挂过。
    ReferenceNotFound,
    AccessGrantNotFound,
    /// 库里出现了本版本不认识的动作名。重放遇到它必须整批失败：
    /// 跳过一条未知动作，等于漏撤一次权。
    UnknownAction(String),
    /// 库里的枚举值不合法（回执状态、影响项类别等）。
    InvalidField(&'static str, &'static str),
    /// 备份保留期已登记且与本次不同；改期需要新的决定流程。
    RetentionAlreadyRegistered,
}

impl DisposalError {
    pub fn code(&self) -> &'static str {
        match self {
            Self::EmptyField(_) => "material-disposal-missing-field",
            Self::MissingTarget => "material-disposal-missing-target",
            Self::MissingPrincipal => "material-disposal-missing-principal",
            Self::MaterialNotFound => "material-not-found",
            Self::ReferenceNotFound => "material-reference-not-found",
            Self::AccessGrantNotFound => "material-access-not-found",
            Self::UnknownAction(_) => "material-disposal-unknown-action",
            Self::InvalidField(_, _) => "material-disposal-invalid-field",
            Self::RetentionAlreadyRegistered => "backup-retention-already-registered",
        }
    }

    pub fn explain(&self) -> String {
        match self {
            Self::EmptyField(name) => format!("处置命令缺少 {name}"),
            Self::MissingTarget => "移除引用必须指明目标".to_string(),
            Self::MissingPrincipal => "撤销访问必须指明主体".to_string(),
            Self::MaterialNotFound => "材料不存在".to_string(),
            Self::ReferenceNotFound => "该目标没有这条材料引用".to_string(),
            Self::AccessGrantNotFound => "该主体没有这条共享访问".to_string(),
            Self::UnknownAction(action) => format!("未知的处置动作：{action}"),
            Self::InvalidField(field, why) => format!("{field} 不合法：{why}"),
            Self::RetentionAlreadyRegistered => {
                "备份保留期已登记且与本次不同；改期需要新的决定流程".to_string()
            }
        }
    }
}

impl std::fmt::Display for DisposalError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.explain())
    }
}

impl std::error::Error for DisposalError {}

/// 装配预览所需事实。`viewer_principal_id` 决定跨客户裁剪的范围；
/// `focus_target_id` 是本次处置针对的目标（空串表示不排除），
/// 装配时就把它从「其他目标」里去掉——预览的语义是「除本次处置对象外还剩什么」，
/// 让纯逻辑层再过滤一次只会多一个可能忘掉的分支。
pub(crate) fn disposal_facts(
    conn: &Connection,
    company_id: &str,
    material_id: &str,
    viewer_principal_id: &str,
    focus_target_id: &str,
    now_ms: i64,
) -> Result<DisposalFacts, StoreError> {
    let (state, retain_until_ms): (String, i64) = conn
        .query_row(
            "SELECT state, retain_until_ms FROM materials \
             WHERE company_id = ?1 AND material_id = ?2",
            params![company_id, material_id],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )
        .optional()?
        .ok_or(StoreError::Disposal(DisposalError::MaterialNotFound))?;

    let mut stmt = conn.prepare(
        "SELECT target_id, customer_id FROM material_references \
         WHERE company_id = ?1 AND material_id = ?2 AND active = 1 \
           AND (?3 = '' OR target_id <> ?3) \
         ORDER BY target_id",
    )?;
    let other_targets = stmt
        .query_map(params![company_id, material_id, focus_target_id], |row| {
            Ok(OtherTargetRef {
                target_id: row.get(0)?,
                customer_id: row.get(1)?,
            })
        })?
        .collect::<Result<Vec<_>, _>>()?;

    let active_references = count_active_references(conn, company_id, material_id)?;
    let active_shared_access = count_active_shared_access(conn, company_id, material_id)?;

    // 备份只按「已核验」的登记说话。本表没有保留期列，所以窗口一律未定：
    // 预览会把它标成「无法控制」，而不是编一个具体到期时刻。
    let mut stmt = conn.prepare(
        "SELECT r.retain_until_ms
         FROM backups b
         LEFT JOIN backup_retention r
           ON r.backup_id = b.backup_id AND r.company_id = b.company_id
         WHERE b.company_id = ?1 AND b.status = 'verified'
         ORDER BY b.created_at_ms, b.backup_id
         LIMIT 32",
    )?;
    let backups = stmt
        .query_map(params![company_id], |row| {
            let retain_until_ms: Option<i64> = row.get(0)?;
            Ok(BackupWindow {
                retain_until_ms: retain_until_ms.filter(|value| *value > 0),
            })
        })?
        .collect::<Result<Vec<_>, _>>()?;

    let mut stmt = conn.prepare(
        "SELECT retain_until_ms FROM material_exported_copies
         WHERE company_id = ?1 AND material_id = ?2
         ORDER BY exported_at_ms, copy_id",
    )?;
    let exported_copies = stmt
        .query_map(params![company_id, material_id], |row| {
            let retain_until_ms: i64 = row.get(0)?;
            Ok(BackupWindow {
                retain_until_ms: (retain_until_ms > 0).then_some(retain_until_ms),
            })
        })?
        .collect::<Result<Vec<_>, _>>()?;

    Ok(DisposalFacts {
        material_present: state == "present",
        material_retain_until_ms: retain_until_ms,
        other_targets,
        active_shared_access,
        backups,
        exported_copies,
        active_references,
        viewer: viewer_scope(conn, company_id, viewer_principal_id)?,
        now_ms,
    })
}

fn count_active_references(
    conn: &Connection,
    company_id: &str,
    material_id: &str,
) -> Result<u32, StoreError> {
    let n: i64 = conn.query_row(
        "SELECT COUNT(*) FROM material_references \
         WHERE company_id = ?1 AND material_id = ?2 AND active = 1",
        params![company_id, material_id],
        |row| row.get(0),
    )?;
    Ok(n.max(0) as u32)
}

fn count_active_shared_access(
    conn: &Connection,
    company_id: &str,
    material_id: &str,
) -> Result<u32, StoreError> {
    let n: i64 = conn.query_row(
        "SELECT COUNT(*) FROM material_access_grants \
         WHERE company_id = ?1 AND material_id = ?2 AND active = 1",
        params![company_id, material_id],
        |row| row.get(0),
    )?;
    Ok(n.max(0) as u32)
}

/// 查看者的可见范围。公司内有生效成员资格 ⇒ 内部成员，看全部客户；
/// 否则只按生效的客户绑定裁剪。
fn viewer_scope(
    conn: &Connection,
    company_id: &str,
    principal_id: &str,
) -> Result<ViewerScope, StoreError> {
    if principal_id.trim().is_empty() {
        // 没有主体就没有可见范围：按最窄处理，不默认成内部成员。
        return Ok(ViewerScope {
            sees_all_customers: false,
            visible_customers: Vec::new(),
        });
    }
    let is_member: i64 = conn.query_row(
        "SELECT EXISTS(SELECT 1 FROM project_members \
         WHERE company_id = ?1 AND principal_id = ?2 AND active = 1)",
        params![company_id, principal_id],
        |row| row.get(0),
    )?;
    if is_member != 0 {
        return Ok(ViewerScope::internal());
    }
    let mut stmt = conn.prepare(
        "SELECT customer_id FROM customer_bindings \
         WHERE company_id = ?1 AND principal_id = ?2 AND active = 1 \
           AND length(trim(customer_id)) > 0 \
         ORDER BY customer_id",
    )?;
    let visible_customers = stmt
        .query_map(params![company_id, principal_id], |row| row.get(0))?
        .collect::<Result<Vec<String>, _>>()?;
    Ok(ViewerScope {
        sees_all_customers: false,
        visible_customers,
    })
}

impl SqliteStore {
    pub fn register_material(&self, row: &MaterialRow<'_>) -> Result<(), StoreError> {
        if row.material_id.trim().is_empty() {
            return Err(StoreError::Disposal(DisposalError::EmptyField(
                "material_id",
            )));
        }
        if row.company_id.trim().is_empty() {
            return Err(StoreError::Disposal(DisposalError::EmptyField(
                "company_id",
            )));
        }
        if row.storage_ref.trim().is_empty() {
            return Err(StoreError::Disposal(DisposalError::EmptyField(
                "storage_ref",
            )));
        }
        self.conn.execute(
            "INSERT INTO materials (material_id, company_id, project_id, customer_id, \
             storage_ref, retain_until_ms, state, created_at_ms, deleted_at_ms) \
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, 'present', ?7, 0) \
             ON CONFLICT(material_id) DO NOTHING",
            params![
                row.material_id,
                row.company_id,
                row.project_id,
                row.customer_id,
                row.storage_ref,
                row.retain_until_ms,
                row.created_at_ms,
            ],
        )?;
        Ok(())
    }

    /// 挂引用。重复挂是幂等的；已移除的引用会被重新激活——
    /// 「移除过又挂回来」在台账里是两条记录，在引用表里仍是一行。
    pub fn attach_material_reference(&self, row: &ReferenceRow<'_>) -> Result<(), StoreError> {
        for (value, name) in [
            (row.reference_id, "reference_id"),
            (row.company_id, "company_id"),
            (row.target_id, "target_id"),
            (row.material_id, "material_id"),
        ] {
            if value.trim().is_empty() {
                return Err(StoreError::Disposal(DisposalError::EmptyField(name)));
            }
        }
        self.conn.execute(
            "INSERT INTO material_references (reference_id, company_id, project_id, target_id, \
             material_id, customer_id, added_by, added_at_ms, active, removed_by, removed_at_ms) \
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, 1, '', 0) \
             ON CONFLICT(company_id, target_id, material_id) DO UPDATE SET \
             active = 1, customer_id = excluded.customer_id, \
             removed_by = '', removed_at_ms = 0",
            params![
                row.reference_id,
                row.company_id,
                row.project_id,
                row.target_id,
                row.material_id,
                row.customer_id,
                row.added_by,
                row.added_at_ms,
            ],
        )?;
        Ok(())
    }

    pub fn grant_material_access(&self, row: &AccessGrantRow<'_>) -> Result<(), StoreError> {
        for (value, name) in [
            (row.grant_id, "grant_id"),
            (row.company_id, "company_id"),
            (row.material_id, "material_id"),
            (row.principal_id, "principal_id"),
        ] {
            if value.trim().is_empty() {
                return Err(StoreError::Disposal(DisposalError::EmptyField(name)));
            }
        }
        self.conn.execute(
            "INSERT INTO material_access_grants (grant_id, company_id, material_id, principal_id, \
             active, granted_at_ms, revoked_by, revoked_at_ms) \
             VALUES (?1, ?2, ?3, ?4, 1, ?5, '', 0) \
             ON CONFLICT(company_id, material_id, principal_id) DO UPDATE SET \
             active = 1, revoked_by = '', revoked_at_ms = 0",
            params![
                row.grant_id,
                row.company_id,
                row.material_id,
                row.principal_id,
                row.granted_at_ms,
            ],
        )?;
        Ok(())
    }

    pub fn material_disposal_facts(
        &self,
        company_id: &str,
        material_id: &str,
        viewer_principal_id: &str,
        focus_target_id: &str,
        now_ms: i64,
    ) -> Result<DisposalFacts, StoreError> {
        disposal_facts(
            &self.conn,
            company_id,
            material_id,
            viewer_principal_id,
            focus_target_id,
            now_ms,
        )
    }

    /// 材料的公司内范围。HTTP 授权只认这里的两列，不认请求体自报的项目。
    pub fn material_scope(
        &self,
        company_id: &str,
        material_id: &str,
    ) -> Result<Option<(String, Vec<String>)>, StoreError> {
        let header: Option<(String, String)> = self
            .conn
            .query_row(
                "SELECT project_id, customer_id FROM materials \
                 WHERE company_id = ?1 AND material_id = ?2",
                params![company_id, material_id],
                |row| Ok((row.get(0)?, row.get(1)?)),
            )
            .optional()?;
        let Some((project_id, owner_customer)) = header else {
            return Ok(None);
        };
        let mut stmt = self.conn.prepare(
            "SELECT DISTINCT customer_id FROM material_references \
             WHERE company_id = ?1 AND material_id = ?2 AND active = 1 \
               AND length(trim(customer_id)) > 0 ORDER BY customer_id",
        )?;
        let mut customers: Vec<String> = stmt
            .query_map(params![company_id, material_id], |row| row.get(0))?
            .collect::<Result<Vec<_>, _>>()?;
        if !owner_customer.trim().is_empty() && !customers.contains(&owner_customer) {
            customers.push(owner_customer);
        }
        Ok(Some((project_id, customers)))
    }

    /// 回执所属材料。回执按 `disposal_id` 唯一，不按材料唯一：
    /// 跨材料拿回执必须在这里挡住，否则客户可以借自己有权的材料读别人的回执。
    pub fn material_of_disposal(
        &self,
        company_id: &str,
        disposal_id: &str,
    ) -> Result<Option<String>, StoreError> {
        self.conn
            .query_row(
                "SELECT material_id FROM material_disposals \
                 WHERE company_id = ?1 AND disposal_id = ?2 LIMIT 1",
                params![company_id, disposal_id],
                |row| row.get(0),
            )
            .optional()
            .map_err(StoreError::from)
    }

    /// 处置预览。裁剪在这里发生：无权客户的名字不会进入预览结构。
    pub fn preview_material_disposal(
        &self,
        action: DisposalAction,
        company_id: &str,
        material_id: &str,
        viewer_principal_id: &str,
        focus_target_id: &str,
        now_ms: i64,
    ) -> Result<DisposalPreview, StoreError> {
        let facts = self.material_disposal_facts(
            company_id,
            material_id,
            viewer_principal_id,
            focus_target_id,
            now_ms,
        )?;
        Ok(material_disposal::preview(action, &facts))
    }

    /// 读权判定。三种读面共用这一条判定——见 `material_disposal::read_verdict`。
    pub fn material_read_verdict(&self, query: &ReadQuery<'_>) -> Result<ReadVerdict, StoreError> {
        let state: String = self
            .conn
            .query_row(
                "SELECT state FROM materials WHERE company_id = ?1 AND material_id = ?2",
                params![query.company_id, query.material_id],
                |row| row.get(0),
            )
            .optional()?
            .ok_or(StoreError::Disposal(DisposalError::MaterialNotFound))?;

        let reference_active: i64 = self.conn.query_row(
            "SELECT EXISTS(SELECT 1 FROM material_references \
             WHERE company_id = ?1 AND target_id = ?2 AND material_id = ?3 AND active = 1)",
            params![query.company_id, query.target_id, query.material_id],
            |row| row.get(0),
        )?;
        let shared_access: i64 = self.conn.query_row(
            "SELECT EXISTS(SELECT 1 FROM material_access_grants \
             WHERE company_id = ?1 AND material_id = ?2 AND principal_id = ?3 AND active = 1)",
            params![query.company_id, query.material_id, query.principal_id],
            |row| row.get(0),
        )?;
        // 目标可见性：公司内有生效成员资格，或持有该目标客户的生效绑定。
        // 客户维度从引用行取——引用被移除后这一行仍在，历史归属才查得到。
        let target_visible: i64 = self.conn.query_row(
            "SELECT CASE WHEN EXISTS(\
                 SELECT 1 FROM project_members pm \
                  WHERE pm.company_id = ?1 AND pm.principal_id = ?2 AND pm.active = 1) THEN 1 \
             WHEN EXISTS(\
                 SELECT 1 FROM customer_bindings cb \
                  WHERE cb.company_id = ?1 AND cb.principal_id = ?2 AND cb.active = 1 \
                    AND length(trim(cb.customer_id)) > 0 \
                    AND cb.customer_id = (\
                        SELECT mr.customer_id FROM material_references mr \
                         WHERE mr.company_id = ?1 AND mr.target_id = ?3 \
                           AND mr.material_id = ?4)) THEN 1 \
             ELSE 0 END",
            params![
                query.company_id,
                query.principal_id,
                query.target_id,
                query.material_id
            ],
            |row| row.get(0),
        )?;

        Ok(material_disposal::read_verdict(&ReadFacts {
            material_present: state == "present",
            shared_access: shared_access != 0,
            reference_active: reference_active != 0,
            target_visible: target_visible != 0,
            reads_open: self.reads_open(query.company_id)?,
        }))
    }

    /// 对外读取是否已开放。只认**最近一次**恢复批：旧批次的 open 不能覆盖
    /// 后来一次水位不明的恢复——那正是「用旧结论放行新风险」。
    ///
    /// 从未恢复过的库视为开放：不在恢复流程里的库没有被水位问题波及。
    pub fn reads_open(&self, company_id: &str) -> Result<bool, StoreError> {
        let state: Option<String> = self
            .conn
            .query_row(
                "SELECT reads_state FROM material_recovery_runs \
                 WHERE company_id = ?1 ORDER BY opened_at_ms DESC, run_id DESC LIMIT 1",
                params![company_id],
                |row| row.get(0),
            )
            .optional()?;
        Ok(match state.as_deref() {
            None => true,
            Some("open") => true,
            Some(_) => false,
        })
    }

    /// 处置台账（按时间升序）。1.5 的恢复路径按这个顺序重放。
    pub fn material_disposal_ledger(
        &self,
        company_id: &str,
        material_id: &str,
    ) -> Result<Vec<DisposalRecordRow>, StoreError> {
        let mut stmt = self.conn.prepare(
            "SELECT disposal_id, action, material_id, target_id, principal_id, actor_id, \
             outcome, reason, created_at_ms FROM material_disposals \
             WHERE company_id = ?1 AND material_id = ?2 ORDER BY created_at_ms, disposal_id",
        )?;
        let rows = stmt
            .query_map(params![company_id, material_id], |row| {
                Ok(DisposalRecordRow {
                    disposal_id: row.get(0)?,
                    action: row.get(1)?,
                    material_id: row.get(2)?,
                    target_id: row.get(3)?,
                    principal_id: row.get(4)?,
                    actor_id: row.get(5)?,
                    outcome: row.get(6)?,
                    reason: row.get(7)?,
                    created_at_ms: row.get(8)?,
                })
            })?
            .collect::<Result<Vec<_>, _>>()?;
        Ok(rows)
    }
}

impl UnitOfWork<'_> {
    /// 从目标移除一条材料引用。只关该目标的读权，不动共享访问、不动源材料。
    pub fn remove_material_reference(
        &mut self,
        command: &DisposalCommand<'_>,
        now_ms: i64,
    ) -> Result<DisposalOutcome, StoreError> {
        check_command(command)?;
        if command.target_id.trim().is_empty() {
            return Err(StoreError::Disposal(DisposalError::MissingTarget));
        }

        self.conn
            .execute_batch("SAVEPOINT dispose_material_reference")?;
        let outcome = (|| -> Result<DisposalOutcome, StoreError> {
            let row: Option<(String, String, i64)> = self
                .conn
                .query_row(
                    "SELECT project_id, reference_id, active FROM material_references \
                     WHERE company_id = ?1 AND target_id = ?2 AND material_id = ?3",
                    params![command.company_id, command.target_id, command.material_id],
                    |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
                )
                .optional()?;
            let (project_id, _reference_id, active) =
                row.ok_or(StoreError::Disposal(DisposalError::ReferenceNotFound))?;

            if active == 0 {
                return Ok(DisposalOutcome {
                    action: DisposalAction::RemoveReference,
                    applied: false,
                    record_id: None,
                    note: "该目标的引用已经是移除状态，本次未改变任何事实".to_string(),
                });
            }

            self.conn.execute(
                "UPDATE material_references SET active = 0, removed_by = ?4, removed_at_ms = ?5 \
                 WHERE company_id = ?1 AND target_id = ?2 AND material_id = ?3",
                params![
                    command.company_id,
                    command.target_id,
                    command.material_id,
                    command.actor_id,
                    now_ms,
                ],
            )?;

            self.record_disposal(
                command,
                DisposalAction::RemoveReference,
                "applied",
                command.reason,
                now_ms,
            )?;
            self.append_disposal_audit(
                command,
                DisposalAction::RemoveReference,
                Some(&project_id),
                "material_reference_removed",
                now_ms,
            )?;

            Ok(DisposalOutcome {
                action: DisposalAction::RemoveReference,
                applied: true,
                record_id: Some(command.disposal_id.to_string()),
                note: "已移除该目标的引用；源材料保留".to_string(),
            })
        })();

        finish_savepoint(self.conn, "dispose_material_reference", outcome)
    }

    /// 撤销某主体对某材料的共享访问。引用记录一行不动。
    pub fn revoke_material_access(
        &mut self,
        command: &DisposalCommand<'_>,
        now_ms: i64,
    ) -> Result<DisposalOutcome, StoreError> {
        check_command(command)?;
        if command.principal_id.trim().is_empty() {
            return Err(StoreError::Disposal(DisposalError::MissingPrincipal));
        }

        self.conn
            .execute_batch("SAVEPOINT dispose_material_access")?;
        let outcome = (|| -> Result<DisposalOutcome, StoreError> {
            let row: Option<(i64, String)> = self
                .conn
                .query_row(
                    "SELECT g.active, m.project_id FROM material_access_grants g \
                     JOIN materials m ON m.company_id = g.company_id AND m.material_id = g.material_id \
                     WHERE g.company_id = ?1 AND g.material_id = ?2 AND g.principal_id = ?3",
                    params![
                        command.company_id,
                        command.material_id,
                        command.principal_id
                    ],
                    |row| Ok((row.get(0)?, row.get(1)?)),
                )
                .optional()?;
            let (active, project_id) =
                row.ok_or(StoreError::Disposal(DisposalError::AccessGrantNotFound))?;

            if active == 0 {
                return Ok(DisposalOutcome {
                    action: DisposalAction::RevokeAccess,
                    applied: false,
                    record_id: None,
                    note: "该主体的共享访问已经是撤销状态，本次未改变任何事实".to_string(),
                });
            }

            self.conn.execute(
                "UPDATE material_access_grants SET active = 0, revoked_by = ?4, revoked_at_ms = ?5 \
                 WHERE company_id = ?1 AND material_id = ?2 AND principal_id = ?3",
                params![
                    command.company_id,
                    command.material_id,
                    command.principal_id,
                    command.actor_id,
                    now_ms,
                ],
            )?;

            self.record_disposal(
                command,
                DisposalAction::RevokeAccess,
                "applied",
                command.reason,
                now_ms,
            )?;
            self.append_disposal_audit(
                command,
                DisposalAction::RevokeAccess,
                Some(&project_id),
                "material_access_revoked",
                now_ms,
            )?;

            Ok(DisposalOutcome {
                action: DisposalAction::RevokeAccess,
                applied: true,
                record_id: Some(command.disposal_id.to_string()),
                note: "已撤销该主体的共享访问；目标引用不受影响".to_string(),
            })
        })();

        finish_savepoint(self.conn, "dispose_material_access", outcome)
    }

    /// 删除源材料本体。门禁在事务内重算：无生效引用，且保留期已过。
    ///
    /// 被门禁拒绝不是错误，而是一次 `refused` 结果：写台账、写 `denied` 审计，
    /// 由调用方决定怎么呈现。这样「删不掉」与「删的时候数据库坏了」不会混成一件事。
    pub fn delete_material(
        &mut self,
        command: &DisposalCommand<'_>,
        now_ms: i64,
    ) -> Result<DisposalOutcome, StoreError> {
        check_command(command)?;

        self.conn
            .execute_batch("SAVEPOINT dispose_material_delete")?;
        let outcome = (|| -> Result<DisposalOutcome, StoreError> {
            let (state, project_id): (String, String) = self
                .conn
                .query_row(
                    "SELECT state, project_id FROM materials \
                     WHERE company_id = ?1 AND material_id = ?2",
                    params![command.company_id, command.material_id],
                    |row| Ok((row.get(0)?, row.get(1)?)),
                )
                .optional()?
                .ok_or(StoreError::Disposal(DisposalError::MaterialNotFound))?;

            if state != "present" {
                return Ok(DisposalOutcome {
                    action: DisposalAction::DeleteMaterial,
                    applied: false,
                    record_id: None,
                    note: "源材料已经是删除状态，本次未改变任何事实".to_string(),
                });
            }

            // 事务内重算门禁：预览之后可能有人新挂了引用。
            // 删除不针对某个目标，所以不排除任何引用（focus 为空串）。
            let facts = disposal_facts(
                self.conn,
                command.company_id,
                command.material_id,
                command.actor_id,
                "",
                now_ms,
            )?;
            if let Err(refusal) = facts.delete_decision() {
                let reason = refusal.explain();
                self.record_disposal(
                    command,
                    DisposalAction::DeleteMaterial,
                    "refused",
                    &reason,
                    now_ms,
                )?;
                let event = AuditEvent::for_rejection(
                    command.company_id,
                    command.correlation_id,
                    DomainId::new(command.actor_id),
                    AuditAction::DeleteMaterial,
                    disposal_scope(command.company_id, Some(&project_id)),
                    refusal_code(refusal),
                    reason.clone(),
                    command.decided_at,
                )
                .map_err(StoreError::Audit)?;
                self.append_audit_event(&event, now_ms)?;
                return Ok(DisposalOutcome {
                    action: DisposalAction::DeleteMaterial,
                    applied: false,
                    record_id: Some(command.disposal_id.to_string()),
                    note: reason,
                });
            }

            self.conn.execute(
                "UPDATE materials SET state = 'deleted', deleted_at_ms = ?3 \
                 WHERE company_id = ?1 AND material_id = ?2",
                params![command.company_id, command.material_id, now_ms],
            )?;

            self.record_disposal(
                command,
                DisposalAction::DeleteMaterial,
                "applied",
                command.reason,
                now_ms,
            )?;
            self.append_disposal_audit(
                command,
                DisposalAction::DeleteMaterial,
                Some(&project_id),
                "material_deleted",
                now_ms,
            )?;

            Ok(DisposalOutcome {
                action: DisposalAction::DeleteMaterial,
                applied: true,
                record_id: Some(command.disposal_id.to_string()),
                note: "已删除源材料本体；引用与访问历史仍可查".to_string(),
            })
        })();

        finish_savepoint(self.conn, "dispose_material_delete", outcome)
    }

    fn record_disposal(
        &self,
        command: &DisposalCommand<'_>,
        action: DisposalAction,
        outcome: &str,
        reason: &str,
        now_ms: i64,
    ) -> Result<(), StoreError> {
        self.conn.execute(
            "INSERT INTO material_disposals (disposal_id, company_id, action, material_id, \
             target_id, principal_id, actor_id, outcome, reason, created_at_ms) \
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10)",
            params![
                command.disposal_id,
                command.company_id,
                action.as_str(),
                command.material_id,
                command.target_id,
                command.principal_id,
                command.actor_id,
                outcome,
                reason,
                now_ms,
            ],
        )?;
        self.record_receipt(command, action, outcome, now_ms)?;
        Ok(())
    }

    /// 回执随处置一起落库，不做事后重算。
    ///
    /// 重算会随环境漂移（备份到期了、缓存被清了），同一次处置前后能读出两种结果；
    /// 规格要的是「重连后读回与首次一致」，所以结论在写的那一刻冻结。
    /// `receipt_id` 由 `disposal_id` 派生，重放/重试都不会写出第二条。
    fn record_receipt(
        &self,
        command: &DisposalCommand<'_>,
        action: DisposalAction,
        outcome: &str,
        now_ms: i64,
    ) -> Result<(), StoreError> {
        // 移除引用针对某个目标，其余两种不排除任何目标（与写入时的装配口径一致）。
        let focus = match action {
            DisposalAction::RemoveReference => command.target_id,
            _ => "",
        };
        let facts = disposal_facts(
            self.conn,
            command.company_id,
            command.material_id,
            command.actor_id,
            focus,
            now_ms,
        )?;
        let preview = material_disposal::preview(action, &facts);
        let outcome = if outcome == "applied" {
            ReceiptOutcome::Applied
        } else {
            ReceiptOutcome::Refused
        };
        let receipt = material_disposal::receipt(&preview, outcome, &[], now_ms);
        let receipt_id = format!("rc-{}", command.disposal_id);

        self.conn.execute(
            "INSERT INTO material_disposal_receipts \
             (receipt_id, disposal_id, company_id, action, outcome, complete, \
              decided_at_ms, observed_at_ms) \
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8) \
             ON CONFLICT(disposal_id) DO NOTHING",
            params![
                receipt_id,
                command.disposal_id,
                command.company_id,
                action.as_str(),
                receipt.outcome.as_str(),
                i64::from(receipt.is_complete()),
                command.decided_at,
                now_ms,
            ],
        )?;

        for (position, item) in receipt.items.iter().enumerate() {
            self.conn.execute(
                "INSERT INTO material_receipt_items \
                 (receipt_id, area, state, due_at_ms, detail, redacted, position) \
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7) \
                 ON CONFLICT(receipt_id, area) DO NOTHING",
                params![
                    receipt_id,
                    item.area.as_str(),
                    item.state.as_str(),
                    item.state.due_at_ms().unwrap_or(0),
                    item.detail,
                    i64::from(item.redacted),
                    position as i64,
                ],
            )?;
        }
        Ok(())
    }

    fn append_disposal_audit(
        &mut self,
        command: &DisposalCommand<'_>,
        action: DisposalAction,
        project_id: Option<&str>,
        evidence: &str,
        now_ms: i64,
    ) -> Result<(), StoreError> {
        let audit_action = match action {
            DisposalAction::RemoveReference => AuditAction::RemoveMaterialReference,
            DisposalAction::RevokeAccess => AuditAction::RevokeMaterialAccess,
            DisposalAction::DeleteMaterial => AuditAction::DeleteMaterial,
        };
        let event = AuditEvent::for_write(
            command.company_id,
            command.correlation_id,
            DomainId::new(command.actor_id),
            audit_action,
            disposal_scope(command.company_id, project_id),
            evidence,
            command.decided_at,
        )
        .map_err(StoreError::Audit)?;
        self.append_audit_event(&event, now_ms)?;
        Ok(())
    }
}

/// 恢复批命令。`backup_through_ms = None` 表示备份自报不出水位。
pub struct RecoveryCommand<'a> {
    pub run_id: &'a str,
    pub company_id: &'a str,
    pub backup_through_ms: Option<i64>,
    pub actor_id: &'a str,
    pub correlation_id: &'a str,
    /// 决定时刻（RFC3339 字符串，与审计同一口径）。
    pub decided_at: &'a str,
}

/// 恢复到什么程度、能不能开放读取。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RecoveryOutcome {
    pub run_id: String,
    /// 水位是否可信。为假时 `reads_open` 必为假。
    pub watermark_known: bool,
    pub replayed_count: usize,
    pub replayed_through_ms: i64,
    pub reads_open: bool,
    pub note: String,
}

/// 恢复批的历史行（追加式，按时间升序）。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RecoveryRunRow {
    pub run_id: String,
    pub opened_at_ms: i64,
    pub backup_through_ms: i64,
    pub replayed_through_ms: i64,
    pub replayed_count: i64,
    pub watermark_known: bool,
    pub reads_state: String,
    pub actor_id: String,
}

impl UnitOfWork<'_> {
    /// 恢复备份后的第一件事：重放台账，再决定能不能开放读取。
    ///
    /// 顺序不能反。恢复会把后续事务日志抹掉，先开读等于让「已撤销」的读权
    /// 无声复活；而重放本身是幂等的，重复执行只是再写一条恢复批历史。
    ///
    /// 重放总是全量，水位只决定**能否开放读取**（保守判定）：
    /// - 备份自报不出水位 ⇒ 不可信；
    /// - 台账最早一条晚于备份水位 ⇒ 台账覆盖不到备份点，可能漏过记录，不可信；
    /// - 台账为空、水位有效 ⇒ 没有可重放的记录，可信。
    pub fn replay_material_disposals(
        &mut self,
        command: &RecoveryCommand<'_>,
        now_ms: i64,
    ) -> Result<RecoveryOutcome, StoreError> {
        for (value, name) in [
            (command.run_id, "run_id"),
            (command.company_id, "company_id"),
            (command.actor_id, "actor_id"),
        ] {
            if value.trim().is_empty() {
                return Err(StoreError::Disposal(DisposalError::EmptyField(name)));
            }
        }

        let savepoint = "replay_material_disposals";
        self.conn.execute_batch(&format!("SAVEPOINT {savepoint}"))?;

        let outcome = (|| -> Result<RecoveryOutcome, StoreError> {
            let bounds: (Option<i64>, Option<i64>) = self.conn.query_row(
                "SELECT MIN(created_at_ms), MAX(created_at_ms) FROM material_disposals \
                 WHERE company_id = ?1",
                params![command.company_id],
                |row| Ok((row.get(0)?, row.get(1)?)),
            )?;

            let watermark_known = match (command.backup_through_ms, bounds.0) {
                (Some(through), _) if through <= 0 => false,
                (Some(through), None) => through > 0,
                (Some(through), Some(first)) => first <= through,
                (None, _) => false,
            };

            // 重放**总是全量**，不看水位：重放是幂等的，多放一遍只是把已生效的
            // 再写一次；少放一条就是让撤销的读权悄悄复活。水位只决定能不能开读。
            let mut replayed_count = 0usize;
            let mut replayed_through_ms = 0i64;
            {
                let mut stmt = self.conn.prepare(
                    "SELECT action, material_id, target_id, principal_id, created_at_ms \
                     FROM material_disposals \
                     WHERE company_id = ?1 AND outcome = 'applied' \
                     ORDER BY created_at_ms, disposal_id",
                )?;
                let mut rows = stmt.query(params![command.company_id])?;
                let mut pending: Vec<(String, String, String, String, i64)> = Vec::new();
                while let Some(row) = rows.next()? {
                    pending.push((
                        row.get(0)?,
                        row.get(1)?,
                        row.get(2)?,
                        row.get(3)?,
                        row.get(4)?,
                    ));
                }
                drop(rows);
                drop(stmt);

                for (action, material_id, target_id, principal_id, created_at_ms) in pending {
                    self.apply_replayed_disposal(
                        command,
                        &action,
                        &material_id,
                        &target_id,
                        &principal_id,
                        now_ms,
                    )?;
                    replayed_count += 1;
                    replayed_through_ms = replayed_through_ms.max(created_at_ms);
                }
            }

            let reads_state = if watermark_known {
                "open"
            } else {
                "restricted"
            };
            self.conn.execute(
                "INSERT INTO material_recovery_runs \
                 (run_id, company_id, opened_at_ms, closed_at_ms, backup_through_ms, \
                  replayed_through_ms, replayed_count, watermark_known, reads_state, actor_id, note) \
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11)",
                params![
                    command.run_id,
                    command.company_id,
                    now_ms,
                    now_ms,
                    command.backup_through_ms.unwrap_or(0),
                    replayed_through_ms,
                    replayed_count as i64,
                    i64::from(watermark_known),
                    reads_state,
                    command.actor_id,
                    "restore-replay",
                ],
            )?;

            // 审计只留主体、决定、时间与受控引用：水位数字进证据串，
            // 材料/目标标识一律不进（它们可能含外部可控字符串）。
            let event = AuditEvent::for_write(
                command.company_id,
                command.correlation_id,
                DomainId::new(command.actor_id),
                AuditAction::ReplayMaterialDisposals,
                disposal_scope(command.company_id, None),
                if watermark_known {
                    "replayed-after-restore:watermark-known"
                } else {
                    "replayed-after-restore:watermark-unknown"
                },
                command.decided_at,
            )
            .map_err(StoreError::Audit)?;
            self.append_audit_event(&event, now_ms)?;

            Ok(RecoveryOutcome {
                run_id: command.run_id.to_string(),
                watermark_known,
                replayed_count,
                replayed_through_ms,
                reads_open: watermark_known,
                note: if watermark_known {
                    format!("重放 {replayed_count} 条处置记录，对外读取已开放")
                } else {
                    format!("重放 {replayed_count} 条处置记录，但水位不可确认：对外读取保持受限")
                },
            })
        })();

        finish_savepoint(self.conn, savepoint, outcome)
    }

    /// 把一条台账记录重新落到当前库上。幂等：已经生效的再写一次结果不变。
    fn apply_replayed_disposal(
        &self,
        command: &RecoveryCommand<'_>,
        action: &str,
        material_id: &str,
        target_id: &str,
        principal_id: &str,
        now_ms: i64,
    ) -> Result<(), StoreError> {
        match action {
            "remove-reference" => {
                self.conn.execute(
                    "UPDATE material_references \
                     SET active = 0, \
                         removed_by = CASE WHEN trim(removed_by) = '' THEN ?4 ELSE removed_by END, \
                         removed_at_ms = CASE WHEN removed_at_ms = 0 THEN ?5 ELSE removed_at_ms END \
                     WHERE company_id = ?1 AND target_id = ?2 AND material_id = ?3",
                    params![
                        command.company_id,
                        target_id,
                        material_id,
                        command.actor_id,
                        now_ms,
                    ],
                )?;
            }
            "revoke-access" => {
                self.conn.execute(
                    "UPDATE material_access_grants \
                     SET active = 0, \
                         revoked_by = CASE WHEN trim(revoked_by) = '' THEN ?4 ELSE revoked_by END, \
                         revoked_at_ms = CASE WHEN revoked_at_ms = 0 THEN ?5 ELSE revoked_at_ms END \
                     WHERE company_id = ?1 AND material_id = ?2 AND principal_id = ?3",
                    params![
                        command.company_id,
                        material_id,
                        principal_id,
                        command.actor_id,
                        now_ms,
                    ],
                )?;
            }
            "delete-material" => {
                self.conn.execute(
                    "UPDATE materials \
                     SET state = 'deleted', \
                         deleted_at_ms = CASE WHEN deleted_at_ms = 0 THEN ?3 ELSE deleted_at_ms END \
                     WHERE company_id = ?1 AND material_id = ?2",
                    params![command.company_id, material_id, now_ms],
                )?;
            }
            other => {
                // 未知动作不静默跳过：重放漏一条就是漏撤权，宁可整批回滚。
                return Err(StoreError::Disposal(DisposalError::UnknownAction(
                    other.to_string(),
                )));
            }
        }
        Ok(())
    }
}

impl SqliteStore {
    /// 读回处置回执。重连后再读必须是同一份——回执是当时写下的记录。
    pub fn material_disposal_receipt(
        &self,
        company_id: &str,
        disposal_id: &str,
    ) -> Result<Option<Receipt>, StoreError> {
        let header: Option<(String, String, String, i64)> = self
            .conn
            .query_row(
                "SELECT action, outcome, receipt_id, observed_at_ms \
                 FROM material_disposal_receipts \
                 WHERE company_id = ?1 AND disposal_id = ?2",
                params![company_id, disposal_id],
                |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?, row.get(3)?)),
            )
            .optional()?;
        let Some((action, outcome, receipt_id, observed_at_ms)) = header else {
            return Ok(None);
        };

        let action = DisposalAction::parse(&action)
            .ok_or_else(|| StoreError::Disposal(DisposalError::UnknownAction(action.clone())))?;
        let outcome = ReceiptOutcome::parse(&outcome).ok_or_else(|| {
            StoreError::Disposal(DisposalError::InvalidField(
                "outcome",
                "回执结果既不是 applied 也不是 refused",
            ))
        })?;

        let mut stmt = self.conn.prepare(
            "SELECT area, state, due_at_ms, detail, redacted FROM material_receipt_items \
             WHERE receipt_id = ?1 ORDER BY position, area",
        )?;
        let rows = stmt.query_map(params![receipt_id], |row| {
            Ok((
                row.get::<_, String>(0)?,
                row.get::<_, String>(1)?,
                row.get::<_, i64>(2)?,
                row.get::<_, String>(3)?,
                row.get::<_, i64>(4)?,
            ))
        })?;

        let mut items = Vec::new();
        for row in rows {
            let (area, state, due_at_ms, detail, redacted) = row?;
            let area = ImpactArea::parse(&area).ok_or_else(|| {
                StoreError::Disposal(DisposalError::InvalidField("area", "未知的影响项类别"))
            })?;
            let state = ReceiptState::parse(&state, due_at_ms).ok_or_else(|| {
                StoreError::Disposal(DisposalError::InvalidField("state", "未知的回执状态"))
            })?;
            items.push(ReceiptItem {
                area,
                state,
                detail,
                redacted: redacted != 0,
            });
        }

        Ok(Some(Receipt {
            action,
            outcome,
            items,
            observed_at_ms,
        }))
    }

    /// 恢复批历史（升序）。用来回答「当时为什么放行」。
    pub fn material_recovery_runs(
        &self,
        company_id: &str,
    ) -> Result<Vec<RecoveryRunRow>, StoreError> {
        let mut stmt = self.conn.prepare(
            "SELECT run_id, opened_at_ms, backup_through_ms, replayed_through_ms, \
                    replayed_count, watermark_known, reads_state, actor_id \
             FROM material_recovery_runs WHERE company_id = ?1 \
             ORDER BY opened_at_ms, run_id",
        )?;
        let rows = stmt.query_map(params![company_id], |row| {
            Ok(RecoveryRunRow {
                run_id: row.get(0)?,
                opened_at_ms: row.get(1)?,
                backup_through_ms: row.get(2)?,
                replayed_through_ms: row.get(3)?,
                replayed_count: row.get(4)?,
                watermark_known: row.get::<_, i64>(5)? != 0,
                reads_state: row.get(6)?,
                actor_id: row.get(7)?,
            })
        })?;
        let mut out = Vec::new();
        for row in rows {
            out.push(row?);
        }
        Ok(out)
    }
}

fn disposal_scope(company_id: &str, project_id: Option<&str>) -> Scope {
    Scope {
        company_id: DomainId::new(company_id),
        project_id: project_id.map(DomainId::new),
        issue_id: None,
    }
}

fn refusal_code(refusal: crate::material_disposal::DeleteRefusal) -> &'static str {
    use crate::material_disposal::DeleteRefusal;
    match refusal {
        DeleteRefusal::ActiveReferences(_) => "material-delete-active-references",
        DeleteRefusal::RetentionNotDue { .. } => "material-delete-retention-window",
    }
}

fn check_command(command: &DisposalCommand<'_>) -> Result<(), StoreError> {
    for (value, name) in [
        (command.disposal_id, "disposal_id"),
        (command.company_id, "company_id"),
        (command.material_id, "material_id"),
        (command.actor_id, "actor_id"),
    ] {
        if value.trim().is_empty() {
            return Err(StoreError::Disposal(DisposalError::EmptyField(name)));
        }
    }
    Ok(())
}

/// SAVEPOINT 收尾：成功就释放，失败就回滚到保存点再释放。
/// 用保存点而不是直接写当前事务，回滚粒度只到这一次处置，不连累调用方先前写入。
fn finish_savepoint<T>(
    conn: &Connection,
    name: &str,
    outcome: Result<T, StoreError>,
) -> Result<T, StoreError> {
    match outcome {
        Ok(value) => {
            conn.execute_batch(&format!("RELEASE {name}"))?;
            Ok(value)
        }
        Err(err) => {
            let _ = conn.execute_batch(&format!("ROLLBACK TO {name}; RELEASE {name}"));
            Err(err)
        }
    }
}

/// 备份保留期登记。只允许一次；同一值重放，不同值拒绝改期。
pub fn set_backup_retention(
    store: &mut SqliteStore,
    command: &crate::material_disposal::BackupRetentionCommand,
    now_ms: i64,
) -> Result<crate::material_disposal_api::BackupRetentionView, StoreError> {
    if command.retain_until_ms <= 0 {
        return Err(
            crate::store::material_disposal::DisposalError::InvalidField(
                "backup-retention",
                "retain_until 必须大于 0",
            )
            .into(),
        );
    }
    let backup_company: Option<String> = store
        .conn
        .query_row(
            "SELECT company_id FROM backups WHERE backup_id = ?1",
            params![command.backup_id],
            |row| row.get(0),
        )
        .optional()?;
    if backup_company.as_deref() != Some(command.company_id.as_str()) {
        return Err(StoreError::Disposal(
            crate::store::material_disposal::DisposalError::MaterialNotFound,
        ));
    }
    let existing: Option<i64> = store
        .conn
        .query_row(
            "SELECT retain_until_ms FROM backup_retention WHERE backup_id = ?1",
            params![command.backup_id],
            |row| row.get(0),
        )
        .optional()?;
    if let Some(retain_until_ms) = existing {
        if retain_until_ms == command.retain_until_ms {
            return Ok(crate::material_disposal_api::BackupRetentionView {
                backup_id: command.backup_id.clone(),
                retain_until_ms,
                replayed: true,
            });
        }
        return Err(StoreError::Disposal(
            crate::store::material_disposal::DisposalError::RetentionAlreadyRegistered,
        ));
    }
    let uow = store.transaction()?;
    uow.conn.execute(
        "INSERT INTO backup_retention (
            backup_id, company_id, retain_until_ms, registered_by, correlation_id,
            decided_at, recorded_at_ms
         ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)",
        params![
            command.backup_id,
            command.company_id,
            command.retain_until_ms,
            command.actor_id,
            command.correlation_id,
            command.decided_at,
            now_ms
        ],
    )?;
    let event = crate::audit_log::AuditEvent::for_write(
        command.company_id.as_str(),
        command.correlation_id.as_str(),
        crate::domain::DomainId::new(command.actor_id.as_str()),
        crate::audit_log::AuditAction::SetBackupRetention,
        crate::domain::Scope {
            company_id: crate::domain::DomainId::new(command.company_id.as_str()),
            project_id: None,
            issue_id: None,
        },
        command.backup_id.as_str(),
        command.decided_at.as_str(),
    )
    .map_err(StoreError::Audit)?;
    uow.append_audit_event(&event, now_ms)?;
    uow.commit()?;
    Ok(crate::material_disposal_api::BackupRetentionView {
        backup_id: command.backup_id.clone(),
        retain_until_ms: command.retain_until_ms,
        replayed: false,
    })
}

/// 已导出副本登记。副本是外部事实；同一身份重复登记返回原记录。
pub fn record_exported_copy(
    store: &mut SqliteStore,
    command: &ExportedCopyCommand,
    now_ms: i64,
) -> Result<crate::material_disposal_api::ExportedCopyView, StoreError> {
    let fail = |_detail: &str| -> StoreError {
        crate::store::material_disposal::DisposalError::InvalidField(
            "exported-copy",
            "destination/exported_at 不合法",
        )
        .into()
    };
    if command.destination.trim().is_empty() {
        return Err(fail("destination 为空"));
    }
    if command.exported_at_ms < 0 {
        return Err(fail("exported_at 为负"));
    }
    if command.destination.chars().any(|ch| ch.is_control()) {
        return Err(fail("destination 含控制字符"));
    }
    let project: Option<String> = store
        .conn
        .query_row(
            "SELECT project_id FROM materials WHERE company_id = ?1 AND material_id = ?2",
            params![command.company_id, command.material_id],
            |row| row.get(0),
        )
        .optional()?;
    let Some(project_id) = project else {
        return Err(StoreError::Disposal(
            crate::store::material_disposal::DisposalError::MaterialNotFound,
        ));
    };
    let copy_id = copy_id(command);
    let existing: Option<(String, String, i64, i64)> = store
        .conn
        .query_row(
            "SELECT copy_id, destination, exported_at_ms, retain_until_ms
             FROM material_exported_copies
             WHERE company_id = ?1 AND material_id = ?2 AND destination = ?3
               AND customer_id = ?4 AND exported_at_ms = ?5",
            params![
                command.company_id,
                command.material_id,
                command.destination,
                command.customer_id,
                command.exported_at_ms
            ],
            |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?, row.get(3)?)),
        )
        .optional()?;
    if let Some((id, destination, exported_at_ms, retain_until_ms)) = existing {
        return Ok(crate::material_disposal_api::ExportedCopyView {
            copy_id: id,
            material_id: command.material_id.clone(),
            destination,
            customer_id: command.customer_id.clone(),
            exported_at_ms,
            retain_until_ms: (retain_until_ms > 0).then_some(retain_until_ms),
            replayed: true,
        });
    }
    let uow = store.transaction()?;
    uow.conn.execute(
        "INSERT INTO material_exported_copies (
            copy_id, company_id, material_id, destination, customer_id,
            exported_at_ms, retain_until_ms, recorded_at_ms
         ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)",
        params![
            copy_id,
            command.company_id,
            command.material_id,
            command.destination,
            command.customer_id,
            command.exported_at_ms,
            command.retain_until_ms.unwrap_or(0),
            now_ms
        ],
    )?;
    let event = crate::audit_log::AuditEvent::for_write(
        command.company_id.as_str(),
        command.correlation_id.as_str(),
        crate::domain::DomainId::new(command.actor_id.as_str()),
        crate::audit_log::AuditAction::RegisterExportedCopy,
        crate::domain::Scope {
            company_id: crate::domain::DomainId::new(command.company_id.as_str()),
            project_id: Some(crate::domain::DomainId::new(project_id.as_str())),
            issue_id: None,
        },
        copy_id.as_str(),
        command.decided_at.as_str(),
    )
    .map_err(StoreError::Audit)?;
    uow.append_audit_event(&event, now_ms)?;
    uow.commit()?;
    Ok(crate::material_disposal_api::ExportedCopyView {
        copy_id,
        material_id: command.material_id.clone(),
        destination: command.destination.clone(),
        customer_id: command.customer_id.clone(),
        exported_at_ms: command.exported_at_ms,
        retain_until_ms: command.retain_until_ms,
        replayed: false,
    })
}

fn copy_id(command: &ExportedCopyCommand) -> String {
    let digest = bod_core::artifact::sha256_hex(
        format!(
            "{}|{}|{}|{}|{}",
            command.company_id,
            command.material_id,
            command.destination,
            command.customer_id,
            command.exported_at_ms
        )
        .as_bytes(),
    );
    format!("copy-{}", &digest[..32])
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::cas::CasStore;
    use crate::config::BodConfig;
    use crate::migration_safety::{BackupInput, create_backup, restore_to_new_host};
    use crate::recovery_models::BackupStatus;
    use crate::store::SqliteStore;
    use std::path::PathBuf;

    const COMPANY: &str = "company-default";
    const NOW: i64 = 1_763_600_000_000;

    fn store() -> SqliteStore {
        SqliteStore::in_memory(&BodConfig::default()).expect("内存库应可打开")
    }

    /// 真备份/真恢复用的文件库根目录。用纳秒序号避免同进程多用例撞路径
    /// （本仓测试夹具的已知泄漏：临时目录不自清理，见工程档案）。
    fn file_root(tag: &str) -> PathBuf {
        let seq = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|v| v.as_nanos())
            .unwrap_or(0);
        let dir = std::env::temp_dir().join(format!(
            "bod-mat-restore-{tag}-{}-{seq}",
            std::process::id()
        ));
        std::fs::create_dir_all(&dir).expect("临时根目录应可创建");
        dir
    }

    fn seed_members(store: &SqliteStore) {
        store
            .execute_batch_for_test(
                "INSERT INTO project_members (company_id, project_id, principal_id, kind, revision, active, updated_at_ms)
                 VALUES ('company-default', 'project-1', 'user-staff', 'user', 1, 1, 10);
                 INSERT INTO customer_bindings (company_id, principal_id, customer_id, revision, active, updated_at_ms)
                 VALUES ('company-default', 'user-a', 'customer-a', 1, 1, 20),
                        ('company-default', 'user-b', 'customer-b', 1, 1, 21);",
            )
            .expect("成员夹具应写入成功");
    }

    /// 两客户共用一份材料：甲乙各有一个目标引用它。
    fn seed_shared_material(store: &SqliteStore) {
        seed_members(store);
        store
            .register_material(&MaterialRow {
                material_id: "mat-1",
                company_id: COMPANY,
                project_id: "project-1",
                customer_id: "",
                storage_ref: "sha256:abc",
                retain_until_ms: 0,
                created_at_ms: NOW,
            })
            .expect("登记材料");
        for (id, target, customer) in [
            ("ref-a", "target-a", "customer-a"),
            ("ref-b", "target-b", "customer-b"),
        ] {
            store
                .attach_material_reference(&ReferenceRow {
                    reference_id: id,
                    company_id: COMPANY,
                    project_id: "project-1",
                    target_id: target,
                    material_id: "mat-1",
                    customer_id: customer,
                    added_by: "user-staff",
                    added_at_ms: NOW,
                })
                .expect("挂引用");
        }
    }

    fn command<'a>(id: &'a str, action: DisposalAction) -> DisposalCommand<'a> {
        let (target, principal) = match action {
            DisposalAction::RemoveReference => ("target-a", ""),
            DisposalAction::RevokeAccess => ("", "user-a"),
            DisposalAction::DeleteMaterial => ("", ""),
        };
        DisposalCommand {
            disposal_id: id,
            company_id: COMPANY,
            material_id: "mat-1",
            target_id: target,
            principal_id: principal,
            actor_id: "user-staff",
            correlation_id: "req-disposal-1",
            decided_at: "2026-12-03T10:00:00Z",
            reason: "",
        }
    }

    fn read_as(store: &SqliteStore, principal: &str, target: &str) -> ReadVerdict {
        store
            .material_read_verdict(&ReadQuery {
                company_id: COMPANY,
                principal_id: principal,
                target_id: target,
                material_id: "mat-1",
            })
            .expect("读权判定应成功")
    }

    /// PRIV-T2 的主场景：甲移除引用后失去三种读面，乙仍可核验，源材料仍在。
    #[test]
    fn removing_customer_a_reference_leaves_customer_b_able_to_verify() {
        let mut store = store();
        seed_shared_material(&store);

        assert!(read_as(&store, "user-a", "target-a").is_allowed());
        assert!(read_as(&store, "user-b", "target-b").is_allowed());

        let mut uow = store.transaction().expect("应能开始事务");
        let outcome = uow
            .remove_material_reference(&command("d-1", DisposalAction::RemoveReference), NOW)
            .expect("移除引用应成功");
        uow.commit().expect("应能提交");
        assert!(outcome.applied);
        assert_eq!(outcome.record_id.as_deref(), Some("d-1"));

        for surface in crate::material_disposal::ReadSurface::ALL {
            assert!(
                !read_as(&store, "user-a", "target-a").is_allowed(),
                "甲必须失去{}",
                surface.as_str()
            );
        }
        assert!(
            read_as(&store, "user-b", "target-b").is_allowed(),
            "乙必须仍可核验"
        );

        // 源材料仍在，且有生效引用 ⇒ 删除被拒。
        let facts = store
            .material_disposal_facts(COMPANY, "mat-1", "user-staff", "", NOW)
            .expect("装配事实");
        assert!(facts.material_present);
        assert_eq!(facts.active_references, 1, "只剩乙那条");

        let mut uow = store.transaction().expect("应能开始事务");
        let deleted = uow
            .delete_material(&command("d-2", DisposalAction::DeleteMaterial), NOW)
            .expect("删除命令应被受理");
        uow.commit().expect("应能提交");
        assert!(!deleted.applied, "仍有生效引用时不得删除");
        assert!(deleted.note.contains("1 条生效引用"), "{}", deleted.note);
    }

    /// 移除引用不动共享访问：要断干净必须再撤一次访问，两条记录分别可查。
    #[test]
    fn shared_access_is_a_separate_path_and_a_separate_record() {
        let mut store = store();
        seed_shared_material(&store);
        store
            .grant_material_access(&AccessGrantRow {
                grant_id: "grant-a",
                company_id: COMPANY,
                material_id: "mat-1",
                principal_id: "user-a",
                granted_at_ms: NOW,
            })
            .expect("授予共享访问");

        let mut uow = store.transaction().expect("应能开始事务");
        uow.remove_material_reference(&command("d-1", DisposalAction::RemoveReference), NOW)
            .expect("移除引用");
        uow.commit().expect("应能提交");

        assert!(
            read_as(&store, "user-a", "target-a").is_allowed(),
            "共享访问是独立路径：移除引用不该顺手把它关掉"
        );

        let mut uow = store.transaction().expect("应能开始事务");
        let revoked = uow
            .revoke_material_access(&command("d-2", DisposalAction::RevokeAccess), NOW)
            .expect("撤销访问");
        uow.commit().expect("应能提交");
        assert!(revoked.applied);

        assert_eq!(
            read_as(&store, "user-a", "target-a"),
            ReadVerdict::Denied(crate::material_disposal::DenyCause::ReferenceRemoved)
        );

        let ledger = store
            .material_disposal_ledger(COMPANY, "mat-1")
            .expect("读台账");
        assert_eq!(ledger.len(), 2, "两件事各一条记录");
        assert_eq!(ledger[0].action, "remove-reference");
        assert_eq!(ledger[1].action, "revoke-access");
        assert_eq!(ledger[0].outcome, "applied");
        assert_eq!(ledger[1].outcome, "applied");
    }

    /// 重复处置是 no-op：不追加第二条台账、不写第二条审计。
    #[test]
    fn repeating_a_disposal_is_a_noop_without_a_second_record() {
        let mut store = store();
        seed_shared_material(&store);

        let mut uow = store.transaction().expect("应能开始事务");
        uow.remove_material_reference(&command("d-1", DisposalAction::RemoveReference), NOW)
            .expect("首次移除");
        uow.commit().expect("应能提交");

        let mut uow = store.transaction().expect("应能开始事务");
        let again = uow
            .remove_material_reference(&command("d-2", DisposalAction::RemoveReference), NOW)
            .expect("再次移除");
        uow.commit().expect("应能提交");
        assert!(!again.applied);
        assert_eq!(again.record_id, None);

        assert_eq!(
            store
                .material_disposal_ledger(COMPANY, "mat-1")
                .expect("台账")
                .len(),
            1,
            "no-op 不得追加第二条"
        );
        let audits: i64 = store
            .read_connection()
            .query_row(
                "SELECT COUNT(*) FROM audit_events WHERE action = 'remove-material-reference'",
                [],
                |row| row.get(0),
            )
            .expect("审计计数");
        assert_eq!(audits, 1, "没发生的事不写审计");
    }

    /// 引用清零后仍受保留期约束；到点才删得掉，删掉之后所有路径都读不到。
    #[test]
    fn backup_retention_flows_into_preview_and_review() {
        let mut store = store();
        seed_shared_material(&store);
        store
            .execute_batch_for_test(&format!(
                "INSERT INTO backups (backup_id, company_id, path, db_sha256, status, created_at_ms)
                 VALUES ('b-1', 'company-default', '/tmp/b-1', 'sha', 'verified', {});",
                NOW - 100
            ))
            .expect("插入备份");
        let command = crate::material_disposal::BackupRetentionCommand {
            company_id: COMPANY.to_string(),
            backup_id: "b-1".to_string(),
            retain_until_ms: NOW - 1,
            actor_id: "user-staff".to_string(),
            correlation_id: "req-backup-retention".to_string(),
            decided_at: "2026-12-07T00:00:00Z".to_string(),
        };
        let first = set_backup_retention(&mut store, &command, NOW).expect("登记保留期");
        assert!(!first.replayed);
        let replay = set_backup_retention(&mut store, &command, NOW + 1).expect("重放");
        assert!(replay.replayed);

        let facts =
            disposal_facts(&store.conn, COMPANY, "mat-1", "user-staff", "", NOW).expect("装配事实");
        assert_eq!(facts.backups[0].retain_until_ms, Some(NOW - 1));

        let review = store
            .retention_review(COMPANY, "user-staff", NOW)
            .expect("复核可读");
        assert_eq!(review.due_backups.len(), 1);
        assert_eq!(review.due_backups[0].backup_id, "b-1");
    }

    #[test]
    fn retention_review_lists_due_materials_and_copies_for_members_only() {
        let mut store = store();
        seed_shared_material(&store);
        store
            .execute_batch_for_test(&format!(
                "UPDATE materials SET retain_until_ms = {} WHERE material_id = 'mat-1';",
                NOW - 1
            ))
            .expect("设置材料保留期");
        let command = crate::material_disposal::ExportedCopyCommand {
            company_id: COMPANY.to_string(),
            material_id: "mat-1".to_string(),
            destination: "customer-portal".to_string(),
            customer_id: "customer-a".to_string(),
            exported_at_ms: NOW - 10,
            retain_until_ms: Some(NOW - 1),
            actor_id: "user-staff".to_string(),
            correlation_id: "req-copy-review".to_string(),
            decided_at: "2026-12-07T00:00:00Z".to_string(),
        };
        record_exported_copy(&mut store, &command, NOW).expect("登记副本");
        store
            .execute_batch_for_test(&format!(
                "INSERT INTO backups (backup_id, company_id, path, db_sha256, status, created_at_ms)
                 VALUES ('b-review', 'company-default', '/tmp/b-review', 'sha', 'verified', {});",
                NOW - 100
            ))
            .expect("插入无保留期备份");

        let view = store
            .retention_review(COMPANY, "user-staff", NOW)
            .expect("复核可读");
        assert_eq!(view.due_materials.len(), 1);
        assert_eq!(view.due_copies.len(), 1);
        assert!(view.unknowns.iter().any(|item| item.contains("备份")));

        let hidden = store
            .retention_review(COMPANY, "user-a", NOW)
            .expect("复核可读");
        assert!(hidden.due_materials.is_empty(), "客户协作者不是项目成员");
        assert!(hidden.due_copies.is_empty());
    }

    #[test]
    fn exported_copies_are_registered_and_change_the_preview() {
        let mut store = store();
        seed_shared_material(&store);
        let command = crate::material_disposal::ExportedCopyCommand {
            company_id: COMPANY.to_string(),
            material_id: "mat-1".to_string(),
            destination: "customer-portal".to_string(),
            customer_id: "customer-a".to_string(),
            exported_at_ms: NOW,
            retain_until_ms: Some(NOW + 10_000),
            actor_id: "user-staff".to_string(),
            correlation_id: "req-copy".to_string(),
            decided_at: "2026-12-07T00:00:00Z".to_string(),
        };
        let first = record_exported_copy(&mut store, &command, NOW).expect("登记副本");
        assert!(!first.replayed);
        let replay = record_exported_copy(&mut store, &command, NOW + 1).expect("重放");
        assert!(replay.replayed);
        assert_eq!(replay.copy_id, first.copy_id);

        let facts =
            disposal_facts(&store.conn, COMPANY, "mat-1", "user-staff", "", NOW).expect("装配事实");
        assert_eq!(facts.exported_copies.len(), 1);
        assert_eq!(facts.exported_copies[0].retain_until_ms, Some(NOW + 10_000));
        let preview = crate::material_disposal::preview(
            crate::material_disposal::DisposalAction::DeleteMaterial,
            &facts,
        );
        let copy = preview
            .items
            .iter()
            .find(|item| item.area == crate::material_disposal::ImpactArea::ExportedCopies)
            .expect("副本影响项");
        assert!(matches!(
            copy.clearance,
            crate::material_disposal::ImpactClearance::PendingWindow { .. }
        ));
    }

    #[test]
    fn deletion_waits_for_the_retention_window_and_closes_every_path() {
        let mut store = store();
        seed_members(&store);
        store
            .register_material(&MaterialRow {
                material_id: "mat-1",
                company_id: COMPANY,
                project_id: "project-1",
                customer_id: "customer-a",
                storage_ref: "sha256:abc",
                retain_until_ms: NOW + 1_000,
                created_at_ms: NOW,
            })
            .expect("登记材料");

        let mut uow = store.transaction().expect("应能开始事务");
        let refused = uow
            .delete_material(&command("d-1", DisposalAction::DeleteMaterial), NOW)
            .expect("删除命令应被受理");
        uow.commit().expect("应能提交");
        assert!(!refused.applied, "保留期内不得删除");
        assert!(refused.note.contains("保留期未到"), "{}", refused.note);
        assert_eq!(refused.record_id.as_deref(), Some("d-1"), "拒绝也要留痕");

        let mut uow = store.transaction().expect("应能开始事务");
        let deleted = uow
            .delete_material(&command("d-2", DisposalAction::DeleteMaterial), NOW + 1_000)
            .expect("到点后应可删除");
        uow.commit().expect("应能提交");
        assert!(deleted.applied);

        let facts = store
            .material_disposal_facts(COMPANY, "mat-1", "user-staff", "", NOW + 1_000)
            .expect("装配事实");
        assert!(!facts.material_present);
        assert_eq!(
            store
                .material_read_verdict(&ReadQuery {
                    company_id: COMPANY,
                    principal_id: "user-staff",
                    target_id: "target-a",
                    material_id: "mat-1",
                })
                .expect("读权判定"),
            ReadVerdict::Denied(crate::material_disposal::DenyCause::MaterialDeleted)
        );

        let ledger = store
            .material_disposal_ledger(COMPANY, "mat-1")
            .expect("台账");
        assert_eq!(ledger.len(), 2);
        assert_eq!(ledger[0].outcome, "refused");
        assert_eq!(ledger[1].outcome, "applied");
    }

    /// 预览按查看者裁剪：客户协作者只看得到自己那一条，看不到别家客户的目标名。
    #[test]
    fn preview_redacts_other_customers_names() {
        let store = store();
        seed_shared_material(&store);

        let as_a = store
            .preview_material_disposal(
                DisposalAction::RemoveReference,
                COMPANY,
                "mat-1",
                "user-a",
                "target-a",
                NOW,
            )
            .expect("预览");
        let item = as_a
            .item(crate::material_disposal::ImpactArea::OtherTargets)
            .expect("其他目标项");
        assert!(item.redacted, "乙的客户不在甲的可见范围内");
        assert!(
            !item.detail.contains("target-b"),
            "无权客户的目标名不得出现：{}",
            item.detail
        );
        assert!(item.detail.contains("1 处引用"), "至少要给出条数");
        assert!(
            !item.detail.contains("target-a"),
            "本次处置对象不算「其他目标」"
        );

        let as_staff = store
            .preview_material_disposal(
                DisposalAction::RemoveReference,
                COMPANY,
                "mat-1",
                "user-staff",
                "target-a",
                NOW,
            )
            .expect("预览");
        let item = as_staff
            .item(crate::material_disposal::ImpactArea::OtherTargets)
            .expect("其他目标项");
        assert!(!item.redacted, "内部成员看得到全部，不算裁剪");
        assert!(item.detail.contains("target-b"));
    }

    /// 台账与引用都是追加式：改写或删除被 trigger 拒绝。
    #[test]
    fn disposal_ledger_and_references_cannot_be_deleted() {
        let mut store = store();
        seed_shared_material(&store);
        let mut uow = store.transaction().expect("应能开始事务");
        uow.remove_material_reference(&command("d-1", DisposalAction::RemoveReference), NOW)
            .expect("移除引用");
        uow.commit().expect("应能提交");

        for sql in [
            "DELETE FROM material_disposals",
            "UPDATE material_disposals SET reason = '改一下'",
            "DELETE FROM material_references",
        ] {
            let err = store
                .execute_batch_for_test(sql)
                .expect_err("追加式表必须拒绝改写");
            assert!(
                err.to_string().contains("append-only"),
                "{sql} 应被 trigger 拒绝：{err}"
            );
        }
    }

    /// 缺字段与找不到对象都在动库之前报错。
    #[test]
    fn invalid_commands_are_rejected_before_any_write() {
        let mut store = store();
        seed_shared_material(&store);

        let mut uow = store.transaction().expect("应能开始事务");
        let err = uow
            .remove_material_reference(
                &DisposalCommand {
                    target_id: "  ",
                    ..command("d-x", DisposalAction::RemoveReference)
                },
                NOW,
            )
            .expect_err("缺目标必须被拒");
        assert!(
            matches!(err, StoreError::Disposal(DisposalError::MissingTarget)),
            "{err}"
        );
        uow.commit().expect("空事务应可提交");

        let mut uow = store.transaction().expect("应能开始事务");
        let err = uow
            .remove_material_reference(
                &DisposalCommand {
                    target_id: "target-unknown",
                    ..command("d-y", DisposalAction::RemoveReference)
                },
                NOW,
            )
            .expect_err("不存在的引用必须被拒");
        assert!(
            matches!(err, StoreError::Disposal(DisposalError::ReferenceNotFound)),
            "{err}"
        );
        uow.commit().expect("空事务应可提交");

        assert_eq!(
            store
                .material_disposal_ledger(COMPANY, "mat-1")
                .expect("台账")
                .len(),
            0,
            "拒绝路径不得留下台账行"
        );
    }

    fn scalar(store: &SqliteStore, sql: &str) -> i64 {
        store
            .conn
            .query_row(sql, [], |row| row.get(0))
            .expect("标量查询应成功")
    }

    fn recovery<'a>(id: &'a str, through: Option<i64>) -> RecoveryCommand<'a> {
        RecoveryCommand {
            run_id: id,
            company_id: COMPANY,
            backup_through_ms: through,
            actor_id: "user-staff",
            correlation_id: "req-recovery-1",
            decided_at: "2026-12-03T10:30:00Z",
        }
    }

    /// 回执随处置落库，读回与写入时是同一份（规格：重连后读回与首次一致）。
    #[test]
    fn receipt_is_frozen_at_disposal_time_and_reads_back_identically() {
        let mut store = store();
        seed_shared_material(&store);

        let mut uow = store.transaction().expect("应能开始事务");
        uow.remove_material_reference(&command("d-1", DisposalAction::RemoveReference), NOW)
            .expect("移除引用");
        uow.commit().expect("提交");

        let first = store
            .material_disposal_receipt(COMPANY, "d-1")
            .expect("查回执")
            .expect("应有回执");
        assert_eq!(first.action, DisposalAction::RemoveReference);
        assert_eq!(first.outcome, ReceiptOutcome::Applied);
        assert_eq!(first.observed_at_ms, NOW);
        // 移除引用不动源材料，也不声称清掉了别的东西。
        assert_eq!(
            first
                .item(ImpactArea::OtherTargets)
                .expect("其他目标项")
                .state,
            ReceiptState::Cleared
        );
        assert_eq!(
            first.item(ImpactArea::Retention).expect("保留期项").state,
            ReceiptState::Cleared
        );
        assert!(
            first.item(ImpactArea::Backups).is_none(),
            "移除引用不该给备份项：影响面本来就不同"
        );

        // 再读一次：不重算，必须逐项相同。
        let second = store
            .material_disposal_receipt(COMPANY, "d-1")
            .expect("再查回执")
            .expect("仍应有回执");
        assert_eq!(first, second, "回执不得随环境变化");
    }

    /// 被门禁拒绝的删除也有回执，但一项都不许写成已清理。
    #[test]
    fn refused_deletion_receipt_claims_no_cleanup() {
        let mut store = store();
        seed_shared_material(&store);

        let mut uow = store.transaction().expect("应能开始事务");
        let outcome = uow
            .delete_material(&command("d-2", DisposalAction::DeleteMaterial), NOW)
            .expect("删除应返回结果而不是错误");
        assert!(!outcome.applied);
        uow.commit().expect("提交");

        let receipt = store
            .material_disposal_receipt(COMPANY, "d-2")
            .expect("查回执")
            .expect("被拒绝也要有回执");
        assert_eq!(receipt.outcome, ReceiptOutcome::Refused);
        assert!(
            receipt.items.iter().all(|item| !item.state.is_cleared()),
            "被拒绝的处置不得出现已清理项"
        );
        assert!(!receipt.is_complete());
    }

    /// 水位可信时开放读取，并把台账全量重放（幂等，多放一遍不会出错）。
    #[test]
    fn restore_replays_every_disposal_and_reopens_reads_when_watermark_is_known() {
        let mut store = store();
        seed_shared_material(&store);

        // d-old 在备份点之前（备份里已含），d-new 在备份点之后（恢复会把它抹掉）。
        // 两条动作必须不同：同一条引用再移除一次是 no-op，不会写台账。
        store
            .grant_material_access(&AccessGrantRow {
                grant_id: "grant-a",
                company_id: COMPANY,
                material_id: "mat-1",
                principal_id: "user-a",
                granted_at_ms: NOW,
            })
            .expect("授予共享访问");

        let mut uow = store.transaction().expect("应能开始事务");
        uow.revoke_material_access(&command("d-old", DisposalAction::RevokeAccess), NOW)
            .expect("撤销甲的共享访问");
        uow.commit().expect("提交");

        let mut uow = store.transaction().expect("应能开始事务");
        uow.remove_material_reference(
            &DisposalCommand {
                target_id: "target-a",
                ..command("d-new", DisposalAction::RemoveReference)
            },
            NOW + 1_000,
        )
        .expect("移除甲的引用");
        uow.commit().expect("提交");

        // 模拟恢复：备份把甲的引用带回 active = 1（乙那条没恢复，因为备份点在 d-old 之后）。
        store
            .execute_batch_for_test(
                "UPDATE material_references SET active = 1, removed_by = '', removed_at_ms = 0 \
                 WHERE target_id = 'target-a';",
            )
            .expect("模拟恢复");
        assert!(
            read_as(&store, "user-a", "target-a").is_allowed(),
            "恢复后确实回到了未撤销状态，否则用例证明不了重放"
        );

        let mut uow = store.transaction().expect("应能开始事务");
        let outcome = uow
            .replay_material_disposals(&recovery("run-1", Some(NOW + 500)), NOW + 2_000)
            .expect("重放");
        uow.commit().expect("提交");

        assert!(outcome.watermark_known, "台账从备份点之前就有记录");
        assert!(outcome.reads_open);
        assert_eq!(outcome.replayed_count, 2, "全量重放两条记录");
        assert_eq!(outcome.replayed_through_ms, NOW + 1_000);
        assert_eq!(
            read_as(&store, "user-a", "target-a"),
            ReadVerdict::Denied(crate::material_disposal::DenyCause::ReferenceRemoved),
            "甲仍不可读"
        );
        assert!(
            read_as(&store, "user-b", "target-b").is_allowed(),
            "乙仍可核验"
        );
    }

    /// 水位不可确认：全量重放，且对外读取保持受限而不是默认放行。
    #[test]
    fn restore_with_unknown_watermark_keeps_reads_restricted() {
        let mut store = store();
        seed_shared_material(&store);

        let mut uow = store.transaction().expect("应能开始事务");
        uow.remove_material_reference(&command("d-1", DisposalAction::RemoveReference), NOW)
            .expect("移除引用");
        uow.commit().expect("提交");

        assert!(
            store.reads_open(COMPANY).expect("读状态"),
            "没恢复过的库视为开放"
        );

        let mut uow = store.transaction().expect("应能开始事务");
        let outcome = uow
            .replay_material_disposals(&recovery("run-x", None), NOW + 500)
            .expect("重放");
        uow.commit().expect("提交");

        assert!(!outcome.watermark_known);
        assert!(!outcome.reads_open);
        assert!(!store.reads_open(COMPANY).expect("读状态"));

        // 受限是全局闸门：连本该可读的乙也必须关门。
        for (principal, target) in [("user-a", "target-a"), ("user-b", "target-b")] {
            assert_eq!(
                read_as(&store, principal, target),
                ReadVerdict::Denied(crate::material_disposal::DenyCause::RecoveryUnverified),
                "{principal} 在受限期间不得读到"
            );
        }
    }

    /// 重放是幂等的：第二次不改变读权，也不写出第二份回执。
    #[test]
    fn replay_twice_is_idempotent_and_writes_no_second_receipt() {
        let mut store = store();
        seed_shared_material(&store);

        let mut uow = store.transaction().expect("应能开始事务");
        uow.remove_material_reference(&command("d-1", DisposalAction::RemoveReference), NOW)
            .expect("移除引用");
        uow.commit().expect("提交");

        store
            .execute_batch_for_test(
                "UPDATE material_references SET active = 1 WHERE target_id = 'target-a';",
            )
            .expect("模拟恢复");

        for run in ["run-1", "run-2"] {
            let mut uow = store.transaction().expect("应能开始事务");
            uow.replay_material_disposals(&recovery(run, Some(NOW)), NOW + 1_000)
                .expect("重放");
            uow.commit().expect("提交");
        }

        assert_eq!(
            read_as(&store, "user-a", "target-a"),
            ReadVerdict::Denied(crate::material_disposal::DenyCause::ReferenceRemoved)
        );
        assert_eq!(
            scalar(
                &store,
                "SELECT COUNT(*) FROM material_disposal_receipts WHERE disposal_id = 'd-1'"
            ),
            1,
            "重放不得再写一份回执"
        );
        assert_eq!(
            store.material_recovery_runs(COMPANY).expect("恢复批").len(),
            2,
            "两次恢复是两段历史，不是一次"
        );
    }

    /// 审计只留主体、决定、时间与受控引用：材料与目标标识不进审计。
    #[test]
    fn recovery_audit_keeps_only_subject_decision_and_time() {
        let mut store = store();
        seed_shared_material(&store);

        let mut uow = store.transaction().expect("应能开始事务");
        uow.replay_material_disposals(&recovery("run-1", None), NOW)
            .expect("重放");
        uow.commit().expect("提交");

        let (action, basis): (String, String) = store
            .conn
            .query_row(
                "SELECT action, basis FROM audit_events \
                 WHERE action = 'replay-material-disposals' ORDER BY rowid DESC LIMIT 1",
                [],
                |row| Ok((row.get(0)?, row.get(1)?)),
            )
            .expect("应有审计行");
        assert_eq!(action, "replay-material-disposals");
        assert!(
            !basis.contains("mat-1") && !basis.contains("target-a"),
            "审计里不得出现材料或目标标识：{basis}"
        );
        assert!(basis.contains("watermark-unknown"), "{basis}");
    }

    /// 出口件 PRIV-T2「恢复备份前后读数」的真路径：不手抠库，走 VACUUM INTO 快照
    /// → restore_to_new_host 整库复制 → 在新宿主上重放台账 → 两客户读面对照。
    /// 备份在处置之后做，快照里已含撤销，重放只是幂等加固；这一条证明真恢复
    /// 不会把已生效的撤销读回来。
    #[test]
    fn real_backup_restore_preserves_two_customer_boundary() {
        let dir = file_root("boundary");
        let db_path = dir.join("bod.sqlite");
        let mut store = SqliteStore::open(&db_path, &BodConfig::default()).expect("文件库应可打开");
        seed_shared_material(&store);

        // 恢复前：甲乙都能读 → 真处置移除甲的引用 → 甲关门、乙仍可核验。
        assert!(read_as(&store, "user-a", "target-a").is_allowed());
        assert!(read_as(&store, "user-b", "target-b").is_allowed());
        let mut uow = store.transaction().expect("应能开始事务");
        uow.remove_material_reference(&command("d-boundary", DisposalAction::RemoveReference), NOW)
            .expect("移除甲引用");
        uow.commit().expect("提交");
        assert_eq!(
            read_as(&store, "user-a", "target-a"),
            ReadVerdict::Denied(crate::material_disposal::DenyCause::ReferenceRemoved)
        );
        let receipt_before = store
            .material_disposal_receipt(COMPANY, "d-boundary")
            .expect("读回执")
            .expect("处置应冻结回执");

        // 真备份：VACUUM INTO 生成一致快照（含台账与已撤销状态）。
        let cas = CasStore::open(dir.join("cas")).expect("CAS 应可打开");
        let backups = dir.join("backups");
        let record = create_backup(
            &mut store,
            &cas,
            &BackupInput {
                company_id: COMPANY,
                destination: &backups,
                config_revision: "cfg-r1",
                adapter_versions: "local-process=1",
                key_recovery_note: "密钥由外部 KMS 托管，恢复时重新注入",
            },
            "bk-boundary",
            NOW + 1_000,
        )
        .expect("应能创建可恢复备份");
        assert_eq!(record.status, BackupStatus::Verified, "备份应可恢复");

        // 真恢复到新宿主路径：整库快照复制，台账与已撤销状态一并带到新库。
        let target = dir.join("restored").join("bod.sqlite");
        let report =
            restore_to_new_host(&record, &target, &BodConfig::default()).expect("应能恢复到新宿主");
        assert!(report.accepted, "恢复应被接受");
        let mut restored =
            SqliteStore::open(&target, &BodConfig::default()).expect("恢复库应可打开");

        // 恢复后、重放前：撤销已随快照生效，甲仍不可读、乙仍可核验。
        assert_eq!(
            read_as(&restored, "user-a", "target-a"),
            ReadVerdict::Denied(crate::material_disposal::DenyCause::ReferenceRemoved),
            "真恢复后甲仍不可读"
        );
        assert!(
            read_as(&restored, "user-b", "target-b").is_allowed(),
            "真恢复后乙仍可核验"
        );
        let receipt_after_restore = restored
            .material_disposal_receipt(COMPANY, "d-boundary")
            .expect("读回执")
            .expect("恢复库应带回冻结回执");
        assert_eq!(
            receipt_after_restore, receipt_before,
            "跨真恢复读回逐字一致"
        );

        // 在新宿主上重放台账（备份水位已知）：幂等，不把撤销读回来。
        let mut uow = restored.transaction().expect("应能开始事务");
        let outcome = uow
            .replay_material_disposals(&recovery("run-boundary", Some(NOW + 1_000)), NOW + 2_000)
            .expect("重放应成功");
        uow.commit().expect("提交");
        assert!(outcome.watermark_known, "备份水位已知");
        assert!(outcome.reads_open);
        assert_eq!(outcome.replayed_count, 1, "全量重放唯一一条处置");
        assert_eq!(
            read_as(&restored, "user-a", "target-a"),
            ReadVerdict::Denied(crate::material_disposal::DenyCause::ReferenceRemoved),
            "重放后甲仍不可读"
        );
        assert!(read_as(&restored, "user-b", "target-b").is_allowed());
    }

    /// 边界读数：处置发生在备份之后时，真恢复（整库快照）会把台账与状态一起
    /// 回退到备份点，重放无账可放——这条如实暴露「备份点后的处置救不回」，
    /// 不把它写成「重放覆盖全部处置」。这是 1.4①/1.5① 出口件里真读数的缺口部分。
    #[test]
    fn real_backup_restore_cannot_replay_a_disposal_made_after_the_snapshot() {
        let dir = file_root("after-snapshot");
        let db_path = dir.join("bod.sqlite");
        let mut store = SqliteStore::open(&db_path, &BodConfig::default()).expect("文件库应可打开");
        seed_shared_material(&store);

        // 先备份（此时无处置），再做移除甲引用的处置。
        let cas = CasStore::open(dir.join("cas")).expect("CAS 应可打开");
        let backups = dir.join("backups");
        let record = create_backup(
            &mut store,
            &cas,
            &BackupInput {
                company_id: COMPANY,
                destination: &backups,
                config_revision: "cfg-r1",
                adapter_versions: "local-process=1",
                key_recovery_note: "密钥由外部 KMS 托管，恢复时重新注入",
            },
            "bk-before",
            NOW,
        )
        .expect("应能创建可恢复备份");
        assert_eq!(record.status, BackupStatus::Verified);

        let mut uow = store.transaction().expect("应能开始事务");
        uow.remove_material_reference(
            &command("d-after", DisposalAction::RemoveReference),
            NOW + 500,
        )
        .expect("备份后移除甲引用");
        uow.commit().expect("提交");
        assert_eq!(
            read_as(&store, "user-a", "target-a"),
            ReadVerdict::Denied(crate::material_disposal::DenyCause::ReferenceRemoved)
        );

        // 恢复到备份点：整库快照带回的是处置前状态与「无处置台账」。
        let target = dir.join("restored").join("bod.sqlite");
        let report =
            restore_to_new_host(&record, &target, &BodConfig::default()).expect("应能恢复到新宿主");
        assert!(report.accepted);
        let mut restored =
            SqliteStore::open(&target, &BodConfig::default()).expect("恢复库应可打开");

        // 恢复后甲引用回到 active（真实现为，不粉饰）。
        assert!(
            read_as(&restored, "user-a", "target-a").is_allowed(),
            "备份后的处置随整库快照回退，甲重新可读——这是真边界"
        );

        // 重放台账：备份点后无台账，重放到 0 条，甲仍可读。
        let mut uow = restored.transaction().expect("应能开始事务");
        let outcome = uow
            .replay_material_disposals(&recovery("run-after", Some(NOW)), NOW + 1_000)
            .expect("重放应成功");
        uow.commit().expect("提交");
        assert_eq!(outcome.replayed_count, 0, "快照里没有备份后的处置台账");
        assert!(
            read_as(&restored, "user-a", "target-a").is_allowed(),
            "无账可放，重放救不回备份后的处置"
        );
    }
}
