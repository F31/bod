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
use crate::material_disposal::{
    self, BackupWindow, DisposalAction, DisposalFacts, DisposalPreview, OtherTargetRef, ReadFacts,
    ReadVerdict, ViewerScope,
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
    let mut stmt = conn
        .prepare("SELECT 1 FROM backups WHERE company_id = ?1 AND status = 'verified' LIMIT 32")?;
    let backups = stmt
        .query_map(params![company_id], |_row| {
            Ok(BackupWindow {
                retain_until_ms: None,
            })
        })?
        .collect::<Result<Vec<_>, _>>()?;

    Ok(DisposalFacts {
        material_present: state == "present",
        material_retain_until_ms: retain_until_ms,
        other_targets,
        active_shared_access,
        backups,
        // 系统没有副本追踪表，登记数恒为 0；`preview` 不把它当成「没有副本」。
        registered_exports: 0,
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
        }))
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
fn finish_savepoint(
    conn: &Connection,
    name: &str,
    outcome: Result<DisposalOutcome, StoreError>,
) -> Result<DisposalOutcome, StoreError> {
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

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::BodConfig;
    use crate::store::SqliteStore;

    const COMPANY: &str = "company-default";
    const NOW: i64 = 1_763_600_000_000;

    fn store() -> SqliteStore {
        SqliteStore::in_memory(&BodConfig::default()).expect("内存库应可打开")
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
}
