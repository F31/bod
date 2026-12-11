//! 交付写路径的成员资格闸门（切片 1 / 2.3）。
//!
//! 导入、关联、观察、草稿与更正经写宿主时，必须用当前 `StageFacts` 走
//! `authorization::access_record`（`StageAction::Submit` → 项目成员）。
//! 非成员是「可见但缺权」→ `BOD_SCOPE_DENIED`；对象不可见与不存在同答
//! `BOD_NOT_FOUND`。事实装配失败不降级。底层 `UnitOfWork` 写入原语保持原样，
//! 本模块是经宿主的生产入口；HTTP 3.1 经 `TrackingWrite` 调用同名函数，
//! 生产 `serve` 装配在 3.2，CLI 5.x 接 `WriteHost`。
//!
//! 导入是往调用方点名的项目里写，没有一条可供隐藏的跟踪项：`access_record`
//! 对非成员会给出 Invisible，规格「非成员导入」要求缺权拒绝，因此这一条把
//! `NotFound` 收成 `ScopeDenied`。关联 / 观察 / 草稿 / 更正查的是已有跟踪项，
//! Invisible 保持 `NotFound`，避免用返回码枚举存在性。

use rusqlite::OptionalExtension;

use crate::authorization::{
    Principal, RecordRejection, ScopedRecord, StageAction, StageTarget, access_record,
    classify_access,
};
use crate::delivery_correction::{CreateCorrectionCommand, CreateCorrectionOutcome};
use crate::delivery_delegation::{
    CreateDelegationCommand, CreateDelegationOutcome, DelegationError, RevokeDelegationCommand,
    RevokeDelegationOutcome,
};
use crate::delivery_deploy_correction::{AcceptDeployCorrectionCommand, DeployCorrectionOutcome};
use crate::delivery_dispatch::{
    AcceptDispatchCommand, DispatchAcceptOutcome, DispatchCheckOutcome, RecheckDispatchCommand,
};
use crate::delivery_draft::{CreateDraftCommand, CreateDraftOutcome};
use crate::delivery_link::{AppendLinkCommand, LinkOutcome};
use crate::delivery_observation::{RecordObservationCommand, RecordObservationOutcome};
use crate::delivery_send::{
    CheckSendIntentCommand, ReconcileOutcome, ReconcileSendIntentCommand, SendCheckOutcome,
    SendDraftCommand, SendDraftOutcome,
};
use crate::delivery_source::{ImportOutcome, ImportSourceCommand};
use crate::delivery_target_facts::{RecordTargetFactsCommand, RecordTargetFactsOutcome};
use crate::domain::{DomainId, Scope};
use crate::store::{SqliteStore, StoreError};

fn project_scope(company_id: &str, project_id: &str) -> Scope {
    Scope {
        company_id: DomainId::new(company_id),
        project_id: Some(DomainId::new(project_id)),
        issue_id: None,
    }
}

fn admit_submit(
    facts: &crate::authorization::StageFacts,
    actor: &Principal,
    record: &ScopedRecord,
    at: &str,
) -> Result<(), RecordRejection> {
    classify_access(&access_record(
        facts,
        actor,
        record,
        StageAction::Submit,
        &StageTarget::new(record.scope.clone(), 1),
        at,
    ))
}

fn load_tracking_record(
    store: &SqliteStore,
    company_id: &str,
    tracking_id: &str,
) -> Result<Option<ScopedRecord>, StoreError> {
    let row: Option<(String, String)> = store
        .read_connection()
        .query_row(
            "SELECT project_id, owner_id FROM delivery_tracking
             WHERE company_id = ?1 AND tracking_id = ?2",
            rusqlite::params![company_id, tracking_id],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )
        .optional()?;
    Ok(row.map(|(project_id, owner_id)| {
        let mut record = ScopedRecord::new(tracking_id, project_scope(company_id, &project_id));
        if !owner_id.trim().is_empty() {
            record = record.assigned_to(DomainId::new(owner_id));
        }
        record
    }))
}

fn admit_named_project(
    store: &SqliteStore,
    actor: &Principal,
    company_id: &str,
    project_id: &str,
    at: &str,
) -> Result<(), StoreError> {
    let facts = store.stage_facts(company_id, &actor.id)?;
    let record = ScopedRecord::new(project_id, project_scope(company_id, project_id));
    match admit_submit(&facts, actor, &record, at) {
        Ok(()) => Ok(()),
        Err(RecordRejection::NotFound) => Err(RecordRejection::ScopeDenied.into()),
        Err(err) => Err(err.into()),
    }
}

fn admit_existing_tracking(
    store: &SqliteStore,
    actor: &Principal,
    company_id: &str,
    tracking_id: &str,
    customer_id: Option<&str>,
    at: &str,
) -> Result<(), StoreError> {
    let Some(mut record) = load_tracking_record(store, company_id, tracking_id)? else {
        return Err(RecordRejection::NotFound.into());
    };
    if let Some(customer) = customer_id.filter(|value| !value.trim().is_empty()) {
        record = record.for_customer(customer);
    }
    let facts = store.stage_facts(company_id, &actor.id)?;
    admit_submit(&facts, actor, &record, at).map_err(StoreError::from)
}

/// 经写宿主导入来源。非成员 `BOD_SCOPE_DENIED`，零行。
pub fn import_source(
    store: &mut SqliteStore,
    actor: &Principal,
    command: &ImportSourceCommand,
    now_ms: i64,
) -> Result<ImportOutcome, StoreError> {
    admit_named_project(
        store,
        actor,
        &command.company_id,
        &command.project_id,
        &command.decided_at,
    )?;
    let uow = store.transaction()?;
    match uow.import_delivery_source(command, now_ms) {
        Ok(outcome) => {
            uow.commit()?;
            Ok(outcome)
        }
        Err(err) => {
            let _ = uow.rollback();
            Err(err)
        }
    }
}

/// 经写宿主追加关联。不可见跟踪项与不存在同为 `BOD_NOT_FOUND`。
pub fn append_link(
    store: &mut SqliteStore,
    actor: &Principal,
    command: &AppendLinkCommand,
    now_ms: i64,
) -> Result<LinkOutcome, StoreError> {
    let customer = command
        .targets
        .first()
        .map(|target| target.customer_id.as_str());
    admit_existing_tracking(
        store,
        actor,
        &command.company_id,
        &command.tracking_id,
        customer,
        &command.decided_at,
    )?;
    let uow = store.transaction()?;
    match uow.append_delivery_link(command, now_ms) {
        Ok(outcome) => {
            uow.commit()?;
            Ok(outcome)
        }
        Err(err) => {
            let _ = uow.rollback();
            Err(err)
        }
    }
}

/// 经写宿主核对目标的当前事实。不可见与不存在同答。
///
/// 与 `record_observation` 只差一件语义上的事：这里改的是目标行的两列（**现状**），
/// 那里追加的是观察行（**历史**）。授权与可见性走同一条 `admit_existing_tracking`——
/// 核对现场和执行交付是同一批人的职责，不该多出一道批准权。
pub fn record_target_facts(
    store: &mut SqliteStore,
    actor: &Principal,
    command: &RecordTargetFactsCommand,
    now_ms: i64,
) -> Result<RecordTargetFactsOutcome, StoreError> {
    admit_existing_tracking(
        store,
        actor,
        &command.company_id,
        &command.tracking_id,
        Some(command.target.customer_id.as_str()),
        &command.decided_at,
    )?;
    let uow = store.transaction()?;
    match uow.record_target_facts(command, now_ms) {
        Ok(outcome) => {
            uow.commit()?;
            Ok(outcome)
        }
        Err(err) => {
            let _ = uow.rollback();
            Err(err)
        }
    }
}

/// 经写宿主登记观察。不可见与不存在同答。
pub fn record_observation(
    store: &mut SqliteStore,
    actor: &Principal,
    command: &RecordObservationCommand,
    now_ms: i64,
) -> Result<RecordObservationOutcome, StoreError> {
    admit_existing_tracking(
        store,
        actor,
        &command.company_id,
        &command.tracking_id,
        Some(command.target.customer_id.as_str()),
        &command.decided_at,
    )?;
    let uow = store.transaction()?;
    match uow.record_delivery_observation(command, now_ms) {
        Ok(outcome) => {
            uow.commit()?;
            Ok(outcome)
        }
        Err(err) => {
            let _ = uow.rollback();
            Err(err)
        }
    }
}

/// 经写宿主保存草稿。不外发、不写 outbox。
pub fn create_draft(
    store: &mut SqliteStore,
    actor: &Principal,
    command: &CreateDraftCommand,
    now_ms: i64,
) -> Result<CreateDraftOutcome, StoreError> {
    admit_existing_tracking(
        store,
        actor,
        &command.company_id,
        &command.tracking_id,
        Some(command.target.customer_id.as_str()),
        &command.decided_at,
    )?;
    let uow = store.transaction()?;
    match uow.create_delivery_draft(command, now_ms) {
        Ok(outcome) => {
            uow.commit()?;
            Ok(outcome)
        }
        Err(err) => {
            let _ = uow.rollback();
            Err(err)
        }
    }
}

/// 经写宿主追加更正。不可见与不存在同答。不改写原答复。
pub fn create_correction(
    store: &mut SqliteStore,
    actor: &Principal,
    command: &CreateCorrectionCommand,
    now_ms: i64,
) -> Result<CreateCorrectionOutcome, StoreError> {
    let customer = command
        .affected
        .first()
        .map(|target| target.customer_id.as_str());
    admit_existing_tracking(
        store,
        actor,
        &command.company_id,
        &command.tracking_id,
        customer,
        &command.decided_at,
    )?;
    let uow = store.transaction()?;
    match uow.create_delivery_correction(command, now_ms) {
        Ok(outcome) => {
            uow.commit()?;
            Ok(outcome)
        }
        Err(err) => {
            let _ = uow.rollback();
            Err(err)
        }
    }
}

/// 经写宿主受理发送意图。不调用渠道。
///
/// 证据失效时存储层已经把草稿转待重审：外层必须提交，不能回滚。
pub fn send_draft(
    store: &mut SqliteStore,
    actor: &Principal,
    command: &SendDraftCommand,
    now_ms: i64,
) -> Result<SendDraftOutcome, StoreError> {
    let facts = store.stage_facts(&command.company_id, &actor.id)?;
    let uow = store.transaction()?;
    let attempted = uow.send_delivery_draft(command, &facts, now_ms);
    uow.commit()?;
    attempted
}

/// 经写宿主做出站前重验（P8 6.2）。不调用渠道：`ready=true` 只表示可以进渠道。
///
/// 阻断路径在同一段事务里已经把意图与草稿转了待重审、并写了 `block-send`：
/// **必须提交**，回滚会让「为什么不能发」这条事实跟着消失。
pub fn check_send_intent(
    store: &mut SqliteStore,
    actor: &Principal,
    command: &CheckSendIntentCommand,
    now_ms: i64,
) -> Result<SendCheckOutcome, StoreError> {
    let facts = store.stage_facts(&command.company_id, &actor.id)?;
    let uow = store.transaction()?;
    let attempted = uow.recheck_send_intent(
        &command.company_id,
        &command.intent_id,
        &facts,
        actor.id.as_str(),
        &command.correlation_id,
        &command.decided_at,
        now_ms,
    );
    uow.commit()?;
    attempted
}

/// 经写宿主登记一次对账结论（P8 6.3）。不推断送达，也不自动补发。
///
/// 与重验相反：对账成功时状态变更与审计在同一段事务里，提交即落库；
/// 被拒时一行都没写，让事务回滚，留痕由调用方在事务之外补。
pub fn reconcile_send_intent(
    store: &mut SqliteStore,
    actor: &Principal,
    command: &ReconcileSendIntentCommand,
    now_ms: i64,
) -> Result<ReconcileOutcome, StoreError> {
    let uow = store.transaction()?;
    match uow.reconcile_send_intent(
        &command.company_id,
        &command.intent_id,
        command.result,
        actor.id.as_str(),
        &command.correlation_id,
        &command.decided_at,
        now_ms,
    ) {
        Ok(outcome) => {
            uow.commit()?;
            Ok(outcome)
        }
        Err(err) => {
            let _ = uow.rollback();
            Err(err)
        }
    }
}

/// 经写宿主受理一条制品分发意图（P10 2.1）。只登记六项绑定，不调用渠道。
///
/// 与发送重验相反：受理点被拒时一行都还没写，业务事务**必须回滚**，
/// 留痕由调用方在事务之外补——回滚掉的那段里没有可留的东西。
///
/// 不接 `actor` 参数：唯一性判定（目的地授权、通道策略、逐次批准）全部读库里
/// 已登记的事实，`actor_id` 由装配方从会话主体填进 `NewDispatch`，与
/// `dispatch_send_intent` 同形。
pub fn accept_dispatch_intent(
    store: &mut SqliteStore,
    command: &AcceptDispatchCommand,
    now_ms: i64,
) -> Result<DispatchAcceptOutcome, StoreError> {
    let uow = store.transaction()?;
    match uow.accept_delivery_dispatch(command, now_ms) {
        Ok(outcome) => {
            uow.commit()?;
            Ok(outcome)
        }
        Err(err) => {
            drop(uow);
            Err(err)
        }
    }
}

/// 经写宿主做出站前按原绑定重验（P10 2.2）。不调用渠道。
///
/// 与发送重验同一套事务语义：阻断路径已经在事务里把意图转待复核并写了
/// `block-dispatch`，**必须提交**，回滚会让「为什么不能发」跟着消失。
pub fn recheck_dispatch_intent(
    store: &mut SqliteStore,
    command: &RecheckDispatchCommand,
    now_ms: i64,
) -> Result<DispatchCheckOutcome, StoreError> {
    let uow = store.transaction()?;
    let attempted = uow.recheck_delivery_dispatch(command, now_ms);
    uow.commit()?;
    attempted
}

/// 经写宿主受理一条部署纠正意图（P11 2.2 / MP-T6）。
///
/// 与 P10 受理同一套事务语义：受理点被拒时一行都还没写，业务事务**必须回滚**，
/// 留痕由调用方在事务之外补——回滚掉的那段里没有可留的东西。
///
/// 不接 `actor` 参数：判定全部读库里已登记的事实（原分发行、验收、通道策略、
/// 授予、逐次批准），`requested_by` 由装配方从会话主体填进命令。补一道成员闸门
/// 会造出 CLI 直连时没有的拒绝类——那是行为变更，不随宿主化顺手做。
pub fn accept_deploy_correction(
    store: &mut SqliteStore,
    command: &AcceptDeployCorrectionCommand,
    now_ms: i64,
) -> Result<DeployCorrectionOutcome, StoreError> {
    let uow = store.transaction()?;
    match uow.accept_deploy_correction(command, now_ms) {
        Ok(outcome) => {
            uow.commit()?;
            Ok(outcome)
        }
        Err(err) => {
            let _ = uow.rollback();
            Err(err)
        }
    }
}

/// 经写宿主登记一条持续观察委任（P8 7.3.2）。
///
/// 命令点名了跟踪项，委任不凭空建客户记录：目标必须已经挂在跟踪项上，
/// 所以准入拿 `target.customer_id` 过滤目标——与观察同一道门。
pub fn create_delegation(
    store: &mut SqliteStore,
    actor: &Principal,
    command: &CreateDelegationCommand,
    now_ms: i64,
) -> Result<CreateDelegationOutcome, StoreError> {
    admit_existing_tracking(
        store,
        actor,
        &command.company_id,
        &command.tracking_id,
        Some(command.target.customer_id.as_str()),
        &command.decided_at,
    )?;
    let uow = store.transaction()?;
    match uow.create_observation_delegation(command, now_ms) {
        Ok(outcome) => {
            uow.commit()?;
            Ok(outcome)
        }
        Err(err) => {
            let _ = uow.rollback();
            Err(err)
        }
    }
}

/// 经写宿主撤销一条委任（P8 7.3.3）。
///
/// 命令只有委任 ID，所以先读快照拿到它所属的跟踪项与目标，再过同一道准入。
/// 「委任不存在」与「委任存在但当前主体看不到」同答 `NotFound`——先读快照不会
/// 用返回码枚举存在性，因为两者最后都落到同一个码上。
pub fn revoke_delegation(
    store: &mut SqliteStore,
    actor: &Principal,
    command: &RevokeDelegationCommand,
    now_ms: i64,
) -> Result<RevokeDelegationOutcome, StoreError> {
    let snapshot = store
        .delegation_snapshot(&command.company_id, &command.delegation_id)?
        .ok_or_else(|| DelegationError::NotFound(command.delegation_id.clone()))?;
    admit_existing_tracking(
        store,
        actor,
        &command.company_id,
        &snapshot.tracking_id,
        Some(snapshot.target_id.as_str()),
        &command.decided_at,
    )?;
    let uow = store.transaction()?;
    match uow.revoke_observation_delegation(command, now_ms) {
        Ok(outcome) => {
            uow.commit()?;
            Ok(outcome)
        }
        Err(err) => {
            let _ = uow.rollback();
            Err(err)
        }
    }
}

/// 客户签收：先走与其它写入口同一道 `access_record`（成员 + 目标粒度），
/// 再落独立回执。客户签收不写内部接受、不改覆盖判定。
pub(crate) fn record_acceptance_receipt(
    store: &mut SqliteStore,
    actor: &Principal,
    command: &crate::delivery_acceptance::AcceptanceReceiptCommand,
    now_ms: i64,
) -> Result<crate::delivery_acceptance::AcceptanceReceiptOutcome, StoreError> {
    let Some(mut record) = load_tracking_record(store, &command.company_id, &command.tracking_id)?
    else {
        return Err(RecordRejection::NotFound.into());
    };
    record = record.for_customer(command.target.customer_id.as_str());
    let facts = store.stage_facts(&command.company_id, &actor.id)?;
    admit_submit(&facts, actor, &record, &command.decided_at)?;
    store.record_delivery_acceptance_receipt(command, now_ms)
}

/// 附件登记：与其它写入口同一道 `access_record`（成员 + 目标粒度）。
/// 字节已由宿主写入 CAS；这里只登记材料与目标引用。
pub(crate) fn register_attachment(
    store: &mut SqliteStore,
    actor: &Principal,
    command: &crate::delivery_attachment::AttachmentCommand,
    now_ms: i64,
) -> Result<crate::delivery_attachment::AttachmentOutcome, StoreError> {
    let Some(mut record) = load_tracking_record(store, &command.company_id, &command.tracking_id)?
    else {
        return Err(RecordRejection::NotFound.into());
    };
    record = record.for_customer(command.target.customer_id.as_str());
    let facts = store.stage_facts(&command.company_id, &actor.id)?;
    admit_submit(&facts, actor, &record, &command.decided_at)?;
    store.register_delivery_attachment(command, now_ms)
}

/// 依赖边登记：项目成员才能写；边是追加式事实，不派发。
pub(crate) fn register_impact_edge(
    store: &mut SqliteStore,
    actor: &Principal,
    command: &crate::impact_edges::ImpactEdgeCommand,
    now_ms: i64,
) -> Result<crate::impact_edges::ImpactEdgeOutcome, StoreError> {
    let facts = store.stage_facts(&command.company_id, &actor.id)?;
    if !facts
        .members
        .iter()
        .any(|(project, member)| project == &command.project_id && member == &actor.id)
    {
        return Err(RecordRejection::ScopeDenied.into());
    }
    store.register_impact_edge(command, now_ms)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::authorization::{PrincipalKind, RecordRejection};
    use crate::config::BodConfig;
    use crate::coverage_receipt::SwitchState;
    use crate::delivery_api::TargetRef;
    use crate::delivery_link::LinkRef;
    use crate::delivery_observation::default_source_kind;
    use crate::delivery_tracking::{
        ObservationKind, ObservationRow, TargetRow, TrackingRow, TrackingState,
    };
    use crate::host_lease::claim_write_host;
    use crate::membership::{MembershipCommand, MembershipOp, apply as apply_membership};
    use std::path::PathBuf;
    use std::time::{SystemTime, UNIX_EPOCH};

    const COMPANY: &str = "company-default";
    const PROJECT: &str = "project-1";
    const ADMIN: &str = "user-admin";
    const MEMBER: &str = "alice";
    const OUTSIDER: &str = "user-outsider";
    const CUSTOMER: &str = "user-cust-a";
    const AT: &str = "2026-11-29T12:00:00Z";
    const NOW: i64 = 1_763_900_000_000;

    fn config() -> BodConfig {
        let mut config = BodConfig::default();
        config.sqlite.busy_timeout_ms = 5_000;
        config
    }

    fn open_store() -> SqliteStore {
        SqliteStore::in_memory(&config()).expect("内存库应可打开")
    }

    fn user(id: &str) -> Principal {
        Principal {
            id: DomainId::new(id),
            kind: PrincipalKind::User,
            claimed_roles: Vec::new(),
        }
    }

    fn seed_project_manager(store: &SqliteStore) {
        store
            .execute_batch_for_test(
                "INSERT INTO grants (principal_id, company_id, project_id, permission, revision, active)
                 VALUES ('user-admin', 'company-default', 'project-1', 'ManageScope', 1, 1)",
            )
            .expect("管理者授权夹具应写入");
    }

    fn register_member(store: &mut SqliteStore, principal_id: &str) {
        let actor = user(ADMIN);
        apply_membership(
            store,
            MembershipCommand {
                company_id: COMPANY,
                project_id: PROJECT,
                principal_id,
                principal_kind: PrincipalKind::User,
                actor: &actor,
                op: MembershipOp::Register,
                correlation_id: "req-member",
                decided_at: AT,
                now_ms: NOW,
            },
        )
        .expect("管理者应能登记成员");
    }

    fn deactivate_member(store: &mut SqliteStore, principal_id: &str) {
        let actor = user(ADMIN);
        apply_membership(
            store,
            MembershipCommand {
                company_id: COMPANY,
                project_id: PROJECT,
                principal_id,
                principal_kind: PrincipalKind::User,
                actor: &actor,
                op: MembershipOp::Deactivate,
                correlation_id: "req-member-off",
                decided_at: AT,
                now_ms: NOW + 1,
            },
        )
        .expect("管理者应能停用成员");
    }

    fn import_command(
        imported_by: &str,
        tracking_id: &str,
        source_id: &str,
    ) -> ImportSourceCommand {
        ImportSourceCommand {
            idempotency_key: format!("k-{tracking_id}"),
            company_id: COMPANY.to_string(),
            project_id: PROJECT.to_string(),
            connection_id: "gh-1".to_string(),
            object_type: Some("pull-request".to_string()),
            provider_object_id: Some(format!("PR_{source_id}")),
            locator: "acme/web#318".to_string(),
            title: "客户 A 登录失败".to_string(),
            requirement: "登录偶发 500".to_string(),
            owner_id: imported_by.to_string(),
            targets: Vec::new(),
            source_revision: None,
            new_tracking_id: tracking_id.to_string(),
            new_source_id: source_id.to_string(),
            new_candidate_id: format!("{source_id}-cand"),
            imported_by: imported_by.to_string(),
            correlation_id: "req-import".to_string(),
            decided_at: AT.to_string(),
        }
    }

    fn count(store: &SqliteStore, table: &str) -> i64 {
        store
            .read_connection()
            .query_row(&format!("SELECT COUNT(*) FROM {table}"), [], |row| {
                row.get(0)
            })
            .expect("应能计数")
    }

    fn observe_command(actor_id: &str, tracking_id: &str) -> RecordObservationCommand {
        RecordObservationCommand {
            idempotency_key: format!("obs-{actor_id}"),
            company_id: COMPANY.to_string(),
            tracking_id: tracking_id.to_string(),
            target: TargetRef {
                customer_id: "acme".to_string(),
                environment: "prod".to_string(),
                deployment_unit: Some("web".to_string()),
            },
            delegation_id: None,
            kind: ObservationKind::ManualEvidence,
            content_kind: None,
            source_kind: default_source_kind(ObservationKind::ManualEvidence),
            source_ref: "note".to_string(),
            source_revision_id: None,
            artifact_revision: None,
            digest: String::new(),
            revision: "manual-1".to_string(),
            note: "授权范围：现场；复验依据：核对单".to_string(),
            actor_id: actor_id.to_string(),
            observed_at: "2026-11-29T12:00:00Z".to_string(),
            observed_at_ms: NOW,
            correlation_id: "req-obs".to_string(),
            decided_at: AT.to_string(),
        }
    }

    fn seed_tracking_with_target(store: &mut SqliteStore, tracking_id: &str, owner_id: &str) {
        let tracking = TrackingRow {
            tracking_id: tracking_id.to_string(),
            company_id: COMPANY.to_string(),
            project_id: PROJECT.to_string(),
            title: "客户 A 的修复".to_string(),
            requirement: "登录失败".to_string(),
            owner_id: owner_id.to_string(),
            state: TrackingState::Open,
            issue_uid: None,
            run_uid: None,
            attempt_id: None,
            resource_version: 1,
            created_at_ms: 1,
            updated_at_ms: 1,
        };
        let target = TargetRow {
            target_id: "t-1".to_string(),
            company_id: COMPANY.to_string(),
            tracking_id: tracking_id.to_string(),
            customer_id: "acme".to_string(),
            environment: "prod".to_string(),
            deployment_unit: "web".to_string(),
            acceptance: "冒烟通过".to_string(),
            switch_state: SwitchState::Synced,
            population_known: true,
            created_at_ms: 1,
            updated_at_ms: 1,
        };
        let uow = store.transaction().expect("开启事务");
        uow.insert_delivery_tracking(&tracking)
            .expect("跟踪项应可写入");
        uow.insert_delivery_target(&target).expect("目标应可写入");
        uow.commit().expect("提交夹具");
    }

    fn seed_draft_evidence(store: &mut SqliteStore, tracking_id: &str) {
        let observation = ObservationRow {
            observation_id: "o-1".to_string(),
            company_id: COMPANY.to_string(),
            tracking_id: tracking_id.to_string(),
            target_id: "t-1".to_string(),
            kind: ObservationKind::Deployment,
            content_kind: None,
            source_kind: "connector",
            source_ref: "acme/repo#318".to_string(),
            source_revision_id: None,
            artifact_revision: Some("rev-1".to_string()),
            digest: "sha256:abc".to_string(),
            revision: "deploy-o-1".to_string(),
            note: "已部署".to_string(),
            actor_id: MEMBER.to_string(),
            authorized: false,
            observed_at: "2026-11-21T10:00:00Z".to_string(),
            observed_at_ms: 1_000,
            recorded_at_ms: 1_000,
        };
        {
            let uow = store.transaction().expect("开启事务");
            uow.append_delivery_observation(&observation)
                .expect("观察应可写入");
            uow.commit().expect("提交观察");
        }
        store
            .execute_batch_for_test(
                "INSERT INTO verification_records (record_id, company_id, revision_id, state,
                    actor_id, reason, evidence_refs, verification_rules, environment, observed_at_ms)
                 VALUES ('vr-1', 'company-default', 'rev-1', 'verified', 'ci', '', '[]', 'smoke', 'prod', 1001)",
            )
            .expect("验证记录应可写入");
    }

    #[test]
    fn non_member_import_is_scope_denied_and_writes_zero_rows() {
        let mut store = open_store();
        seed_project_manager(&store);
        let actor = user(OUTSIDER);
        let err = import_source(
            &mut store,
            &actor,
            &import_command(OUTSIDER, "dt-1", "src-1"),
            NOW,
        )
        .expect_err("非成员导入必须被拒");
        assert_eq!(err.as_code(), Some(RecordRejection::ScopeDenied.as_code()));
        assert_eq!(count(&store, "delivery_tracking"), 0);
        assert_eq!(count(&store, "delivery_sources"), 0);
        assert_eq!(count(&store, "delivery_command_receipts"), 0);
    }

    #[test]
    fn registered_member_can_import() {
        let mut store = open_store();
        seed_project_manager(&store);
        register_member(&mut store, MEMBER);
        let actor = user(MEMBER);
        let outcome = import_source(
            &mut store,
            &actor,
            &import_command(MEMBER, "dt-1", "src-1"),
            NOW,
        )
        .expect("已登记成员应能导入");
        assert_eq!(outcome.tracking_id.as_deref(), Some("dt-1"));
        assert!(outcome.created_tracking);
        assert_eq!(count(&store, "delivery_tracking"), 1);
        assert_eq!(count(&store, "delivery_sources"), 1);
    }

    #[test]
    fn outsider_observe_matches_missing_tracking() {
        let mut store = open_store();
        seed_project_manager(&store);
        register_member(&mut store, MEMBER);
        seed_tracking_with_target(&mut store, "dt-1", MEMBER);
        let actor = user(OUTSIDER);

        let invisible =
            record_observation(&mut store, &actor, &observe_command(OUTSIDER, "dt-1"), NOW)
                .expect_err("不可见跟踪项必须拒绝");
        let missing = record_observation(
            &mut store,
            &actor,
            &observe_command(OUTSIDER, "dt-missing"),
            NOW,
        )
        .expect_err("不存在的跟踪项必须拒绝");
        assert_eq!(
            invisible.as_code(),
            Some(RecordRejection::NotFound.as_code())
        );
        assert_eq!(invisible.as_code(), missing.as_code());
        assert_eq!(count(&store, "delivery_observations"), 0);
    }

    #[test]
    fn customer_collaborator_observe_is_scope_denied() {
        let mut store = open_store();
        seed_project_manager(&store);
        register_member(&mut store, MEMBER);
        seed_tracking_with_target(&mut store, "dt-1", MEMBER);
        store
            .execute_batch_for_test(
                "INSERT INTO customer_bindings
                    (company_id, principal_id, customer_id, revision, active, updated_at_ms)
                 VALUES ('company-default', 'user-cust-a', 'acme', 1, 1, 1)",
            )
            .expect("客户绑定夹具应写入");
        let actor = user(CUSTOMER);
        let err = record_observation(&mut store, &actor, &observe_command(CUSTOMER, "dt-1"), NOW)
            .expect_err("客户协作者没有成员资格，不得写观察");
        assert_eq!(err.as_code(), Some(RecordRejection::ScopeDenied.as_code()));
        assert_eq!(count(&store, "delivery_observations"), 0);
    }

    #[test]
    fn deactivated_member_cannot_link() {
        let mut store = open_store();
        seed_project_manager(&store);
        register_member(&mut store, MEMBER);
        let actor = user(MEMBER);
        import_source(
            &mut store,
            &actor,
            &import_command(MEMBER, "dt-1", "src-1"),
            NOW,
        )
        .unwrap();
        deactivate_member(&mut store, MEMBER);

        let command = AppendLinkCommand {
            idempotency_key: "k-link".to_string(),
            company_id: COMPANY.to_string(),
            tracking_id: "dt-1".to_string(),
            link: LinkRef::WorkPackage("wp-rev-1".to_string()),
            targets: vec![TargetRef {
                customer_id: "acme".to_string(),
                environment: "prod".to_string(),
                deployment_unit: Some("web".to_string()),
            }],
            expected_version: 1,
            linked_by: MEMBER.to_string(),
            correlation_id: "req-link".to_string(),
            decided_at: AT.to_string(),
        };
        let err =
            append_link(&mut store, &actor, &command, NOW + 2).expect_err("停用后立即不得追加关联");
        assert_eq!(err.as_code(), Some(RecordRejection::ScopeDenied.as_code()));
        assert_eq!(count(&store, "delivery_tracking_work_packages"), 0);
    }

    #[test]
    fn member_draft_writes_no_outbox() {
        let mut store = open_store();
        seed_project_manager(&store);
        register_member(&mut store, MEMBER);
        seed_tracking_with_target(&mut store, "dt-1", MEMBER);
        seed_draft_evidence(&mut store, "dt-1");
        let actor = user(MEMBER);
        let command = CreateDraftCommand {
            idempotency_key: "draft-key".to_string(),
            company_id: COMPANY.to_string(),
            tracking_id: "dt-1".to_string(),
            target: TargetRef {
                customer_id: "acme".to_string(),
                environment: "prod".to_string(),
                deployment_unit: Some("web".to_string()),
            },
            purpose: "fixed-notice".to_string(),
            recipients: vec!["ops@acme".to_string()],
            references: vec!["source-1".to_string()],
            gaps: Vec::new(),
            text: "已修复".to_string(),
            actor_id: MEMBER.to_string(),
            correlation_id: "req-draft".to_string(),
            decided_at: AT.to_string(),
            evidence_revision: String::new(),
        };
        create_draft(&mut store, &actor, &command, NOW).expect("成员应能保存草稿");
        assert_eq!(count(&store, "delivery_drafts"), 1);
        assert_eq!(count(&store, "outbox_deliveries"), 0, "草稿不得外发");
    }

    #[test]
    fn outsider_draft_is_not_found() {
        let mut store = open_store();
        seed_project_manager(&store);
        register_member(&mut store, MEMBER);
        seed_tracking_with_target(&mut store, "dt-1", MEMBER);
        seed_draft_evidence(&mut store, "dt-1");
        let actor = user(OUTSIDER);
        let command = CreateDraftCommand {
            idempotency_key: "draft-out".to_string(),
            company_id: COMPANY.to_string(),
            tracking_id: "dt-1".to_string(),
            target: TargetRef {
                customer_id: "acme".to_string(),
                environment: "prod".to_string(),
                deployment_unit: Some("web".to_string()),
            },
            purpose: "fixed-notice".to_string(),
            recipients: vec!["ops@acme".to_string()],
            references: vec!["source-1".to_string()],
            gaps: Vec::new(),
            text: "已修复".to_string(),
            actor_id: OUTSIDER.to_string(),
            correlation_id: "req-draft-out".to_string(),
            decided_at: AT.to_string(),
            evidence_revision: String::new(),
        };
        let err = create_draft(&mut store, &actor, &command, NOW).expect_err("局外人不得起草");
        assert_eq!(err.as_code(), Some(RecordRejection::NotFound.as_code()));
        assert_eq!(count(&store, "delivery_drafts"), 0);
    }

    #[test]
    fn write_host_is_the_production_entry() {
        struct TempRoot(PathBuf);
        impl TempRoot {
            fn create() -> Self {
                let seq = SystemTime::now()
                    .duration_since(UNIX_EPOCH)
                    .map(|value| value.as_nanos())
                    .unwrap_or(0);
                let path = std::env::temp_dir()
                    .join(format!("bod-write-host-{}-{seq}", std::process::id()));
                std::fs::create_dir_all(&path).unwrap();
                Self(path)
            }
            fn db(&self) -> PathBuf {
                self.0.join("bod.sqlite")
            }
        }
        impl Drop for TempRoot {
            fn drop(&mut self) {
                let _ = std::fs::remove_dir_all(&self.0);
            }
        }

        let root = TempRoot::create();
        let mut host = claim_write_host(&root.db(), COMPANY, &config()).unwrap();
        seed_project_manager(&host.store);
        register_member(&mut host.store, MEMBER);
        let actor = user(MEMBER);
        host.import_delivery_source(&actor, &import_command(MEMBER, "dt-host", "src-host"), NOW)
            .expect("写宿主必须能导入");
        assert_eq!(count(&host.store, "delivery_tracking"), 1);
    }

    #[test]
    fn production_gate_calls_access_record() {
        let source = include_str!(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/src/delivery_write.rs"
        ));
        assert!(
            source.contains("access_record"),
            "写路径必须接 access_record"
        );
        assert!(
            source.contains("StageAction::Submit"),
            "导入/关联/观察/草稿的需求是 Membership（Submit）"
        );
        assert!(source.contains("WriteHost"), "生产调用点必须写明经写宿主");
    }
}
