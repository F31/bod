//! §11 交付跟踪：跟踪项 / 目标 / 追加式观察 / 来源身份 / 幂等回执 / 关联追加。
//!
//! 这一簇是 P8 的全部写入面。三条不变量写在代码里而不是文档里：
//! 1. 观察只追加，摘要取「最近一条带摘要的观察」，回滚是新的观察；
//! 2. 命令重放（幂等键）与对象重复（来源五元组）是两套机制，不合并；
//! 3. 重复导入返回**已有跟踪项**，不建第二个；改挂报错而不是悄悄挪走。

use super::*;

use crate::delivery_evidence::{
    EvidenceLeg, EvidenceRef, LegEvidence, TargetEvidenceView, asserts_installed,
};

/// 交付跟踪的读取列顺序。集中一处，避免多处查询各写一份列清单后互相错位。
const TRACKING_SELECT: &str = "SELECT tracking_id, company_id, project_id, title, requirement,
            owner_id, state, issue_uid, run_uid, attempt_id, resource_version,
            created_at_ms, updated_at_ms
     FROM delivery_tracking";

const TARGET_SELECT: &str = "SELECT target_id, company_id, tracking_id, customer_id, environment,
            deployment_unit, acceptance, switch_state, population_known,
            created_at_ms, updated_at_ms
     FROM delivery_targets";

/// 观察读取列。第 17 列是关联表里的来源修订：一条观察最多挂一条修订（3.2）。
/// 用 LEFT JOIN 而不是给 016 的观察表加列——迁移每次打开都会重放，加列不幂等
/// （见 `017_delivery_sources.sql` 的说明）。
const OBSERVATION_SELECT: &str =
    "SELECT o.observation_id, o.company_id, o.tracking_id, o.target_id,
            o.kind, o.source_kind, o.source_ref, o.artifact_revision, o.digest, o.revision,
            o.note, o.actor_id, o.authorized, o.observed_at, o.observed_at_ms,
            o.recorded_at_ms, l.source_revision_id, sem.content_kind
     FROM delivery_observations o
     LEFT JOIN delivery_observation_sources l
       ON l.observation_id = o.observation_id AND l.company_id = o.company_id
     LEFT JOIN delivery_observation_semantics sem
       ON sem.observation_id = o.observation_id AND sem.company_id = o.company_id";

/// 交付跟踪的读侧取值错误。与审计一致：库里出现表外取值就炸，不静默回退。
fn delivery_row_error(
    index: usize,
    err: crate::delivery_tracking::DeliveryError,
) -> rusqlite::Error {
    rusqlite::Error::FromSqlConversionFailure(
        index,
        rusqlite::types::Type::Text,
        Box::new(std::io::Error::new(
            std::io::ErrorKind::InvalidData,
            err.explain(),
        )),
    )
}

fn map_tracking_row(row: &rusqlite::Row<'_>) -> rusqlite::Result<TrackingRow> {
    let state_text: String = row.get(6)?;
    let state = TrackingState::parse(&state_text).map_err(|err| delivery_row_error(6, err))?;
    Ok(TrackingRow {
        tracking_id: row.get(0)?,
        company_id: row.get(1)?,
        project_id: row.get(2)?,
        title: row.get(3)?,
        requirement: row.get(4)?,
        owner_id: row.get(5)?,
        state,
        issue_uid: row.get(7)?,
        run_uid: row.get(8)?,
        attempt_id: row.get(9)?,
        resource_version: row.get(10)?,
        created_at_ms: row.get(11)?,
        updated_at_ms: row.get(12)?,
    })
}

fn map_target_row(row: &rusqlite::Row<'_>) -> rusqlite::Result<TargetRow> {
    use crate::coverage_receipt::SwitchState;
    use crate::delivery_tracking::DeliveryError;
    let switch_text: String = row.get(7)?;
    let switch_state = match switch_text.as_str() {
        "synced" => SwitchState::Synced,
        "not-synced" => SwitchState::NotSynced,
        "unknown" => SwitchState::Unknown,
        other => {
            return Err(delivery_row_error(
                7,
                DeliveryError::UnknownSwitchState(other.to_string()),
            ));
        }
    };
    Ok(TargetRow {
        target_id: row.get(0)?,
        company_id: row.get(1)?,
        tracking_id: row.get(2)?,
        customer_id: row.get(3)?,
        environment: row.get(4)?,
        deployment_unit: row.get(5)?,
        acceptance: row.get(6)?,
        switch_state,
        population_known: row.get::<_, i64>(8)? != 0,
        created_at_ms: row.get(9)?,
        updated_at_ms: row.get(10)?,
    })
}

fn map_observation_row(row: &rusqlite::Row<'_>) -> rusqlite::Result<ObservationRow> {
    use crate::delivery_tracking::{ContentKind, ObservationKind, parse_source_kind};
    let kind_text: String = row.get(4)?;
    let kind = ObservationKind::parse(&kind_text).map_err(|err| delivery_row_error(4, err))?;
    let source_text: String = row.get(5)?;
    let source_kind = parse_source_kind(&source_text).map_err(|err| delivery_row_error(5, err))?;
    let content_text: Option<String> = row.get(17)?;
    let content_kind = content_text
        .map(|text| ContentKind::parse(&text).map_err(|err| delivery_row_error(17, err)))
        .transpose()?;
    Ok(ObservationRow {
        observation_id: row.get(0)?,
        company_id: row.get(1)?,
        tracking_id: row.get(2)?,
        target_id: row.get(3)?,
        kind,
        content_kind,
        source_kind,
        source_ref: row.get(6)?,
        source_revision_id: row.get(16)?,
        artifact_revision: row.get(7)?,
        digest: row.get(8)?,
        revision: row.get(9)?,
        note: row.get(10)?,
        actor_id: row.get(11)?,
        authorized: row.get::<_, i64>(12)? != 0,
        observed_at: row.get(13)?,
        observed_at_ms: row.get(14)?,
        recorded_at_ms: row.get(15)?,
    })
}

const SOURCE_SELECT: &str = "SELECT source_id, company_id, project_id, connection_id,
            object_type, provider_object_id, locator, confirmed_by, confirmed_at_ms, created_at_ms
     FROM delivery_sources";

const SOURCE_REVISION_SELECT: &str = "SELECT source_revision_id, company_id, source_id, version,
            digest, content_fingerprint, actor_id, observed_at, observed_at_ms, recorded_at_ms
     FROM delivery_source_revisions";

const SOURCE_CANDIDATE_SELECT: &str = "SELECT candidate_id, company_id, project_id, connection_id,
            object_type, locator, proposed_by, proposed_at_ms, state, resolved_source_id,
            decided_by, decided_at_ms
     FROM delivery_source_candidates";

fn map_source_row(row: &rusqlite::Row<'_>) -> rusqlite::Result<crate::delivery_source::SourceRow> {
    Ok(crate::delivery_source::SourceRow {
        source_id: row.get(0)?,
        company_id: row.get(1)?,
        project_id: row.get(2)?,
        connection_id: row.get(3)?,
        object_type: row.get(4)?,
        provider_object_id: row.get(5)?,
        locator: row.get(6)?,
        confirmed_by: row.get(7)?,
        confirmed_at_ms: row.get(8)?,
        created_at_ms: row.get(9)?,
    })
}

fn map_source_revision_row(
    row: &rusqlite::Row<'_>,
) -> rusqlite::Result<crate::delivery_source::SourceRevisionRow> {
    Ok(crate::delivery_source::SourceRevisionRow {
        source_revision_id: row.get(0)?,
        company_id: row.get(1)?,
        source_id: row.get(2)?,
        version: row.get(3)?,
        digest: row.get(4)?,
        content_fingerprint: row.get(5)?,
        actor_id: row.get(6)?,
        observed_at: row.get(7)?,
        observed_at_ms: row.get(8)?,
        recorded_at_ms: row.get(9)?,
    })
}

fn map_source_candidate_row(
    row: &rusqlite::Row<'_>,
) -> rusqlite::Result<crate::delivery_source::CandidateRow> {
    use crate::delivery_source::CandidateState;
    let state_text: String = row.get(8)?;
    let state = CandidateState::parse(&state_text).map_err(|err| {
        rusqlite::Error::FromSqlConversionFailure(
            8,
            rusqlite::types::Type::Text,
            Box::new(std::io::Error::new(
                std::io::ErrorKind::InvalidData,
                err.explain(),
            )),
        )
    })?;
    Ok(crate::delivery_source::CandidateRow {
        candidate_id: row.get(0)?,
        company_id: row.get(1)?,
        project_id: row.get(2)?,
        connection_id: row.get(3)?,
        object_type: row.get(4)?,
        locator: row.get(5)?,
        proposed_by: row.get(6)?,
        proposed_at_ms: row.get(7)?,
        state,
        resolved_source_id: row.get(9)?,
        decided_by: row.get(10)?,
        decided_at_ms: row.get(11)?,
    })
}

/// 回执读取列顺序。集中一处，读写两侧不会错位。
const RECEIPT_SELECT: &str = "SELECT company_id, idempotency_key, command, payload_fingerprint,
            result_kind, result_id, result_detail, recorded_at_ms
     FROM delivery_command_receipts";

/// 回执行映射。结果种类出现表外值一律报错：把它当成 tracking 会让重放返回一个
/// 类型错误的结果，而调用方会照着用。
fn map_receipt_row(row: &rusqlite::Row<'_>) -> rusqlite::Result<Receipt> {
    let kind_text: String = row.get(4)?;
    let result_kind = ResultKind::parse(&kind_text).ok_or_else(|| {
        rusqlite::Error::FromSqlConversionFailure(
            4,
            rusqlite::types::Type::Text,
            Box::new(std::io::Error::new(
                std::io::ErrorKind::InvalidData,
                format!("delivery_command_receipts.result_kind 出现表外值：{kind_text}"),
            )),
        )
    })?;
    Ok(Receipt {
        company_id: row.get(0)?,
        idempotency_key: row.get(1)?,
        command: row.get(2)?,
        payload_fingerprint: row.get(3)?,
        result_kind,
        result_id: row.get(5)?,
        result_detail: row.get(6)?,
        recorded_at_ms: row.get(7)?,
    })
}

/// 按 (公司, 幂等键) 读回执。裸 `Connection` 版本，供 `SqliteStore` 与 `UnitOfWork` 共用——
/// 两处各写一份 SQL 是列顺序漂移的老路。
fn find_receipt(
    conn: &rusqlite::Connection,
    company_id: &str,
    idempotency_key: &str,
) -> rusqlite::Result<Option<Receipt>> {
    conn.query_row(
        &format!("{RECEIPT_SELECT} WHERE company_id = ?1 AND idempotency_key = ?2"),
        params![company_id, idempotency_key.trim()],
        map_receipt_row,
    )
    .optional()
}

/// 来源 → 跟踪项。返回 `None` 表示这个身份还没挂任何交付。
fn lookup_tracking_for_source(
    conn: &rusqlite::Connection,
    company_id: &str,
    source_id: &str,
) -> rusqlite::Result<Option<String>> {
    conn.query_row(
        "SELECT tracking_id FROM delivery_tracking_sources
         WHERE company_id = ?1 AND source_id = ?2",
        params![company_id, source_id],
        |row| row.get(0),
    )
    .optional()
}

/// 跟踪项已关联的内部工作包（3.4），按关联时间升序。裸 `Connection` 版本：
/// 读视图在 `SqliteStore` 上、写路径在 `UnitOfWork` 上，两处共用一份 SQL。
fn work_package_links(
    conn: &rusqlite::Connection,
    company_id: &str,
    tracking_id: &str,
) -> Result<Vec<WorkPackageLink>, StoreError> {
    let mut stmt = conn.prepare(
        "SELECT tracking_id, work_package_revision, linked_by, linked_at_ms
         FROM delivery_tracking_work_packages
         WHERE company_id = ?1 AND tracking_id = ?2
         ORDER BY linked_at_ms ASC, work_package_revision ASC",
    )?;
    let rows = stmt.query_map(params![company_id, tracking_id], |row| {
        Ok(WorkPackageLink {
            tracking_id: row.get(0)?,
            work_package_revision: row.get(1)?,
            linked_by: row.get(2)?,
            linked_at_ms: row.get(3)?,
        })
    })?;
    rows.collect::<Result<Vec<_>, _>>().map_err(StoreError::Sql)
}

/// 按五元组查身份。查不到返回 `None`；**不做模糊匹配**——那会让两个来源悄悄合并。
fn find_source_id(
    conn: &rusqlite::Connection,
    identity: &crate::delivery_source::SourceIdentity,
) -> rusqlite::Result<Option<String>> {
    conn.query_row(
        "SELECT source_id FROM delivery_sources
         WHERE company_id = ?1 AND project_id = ?2 AND connection_id = ?3
           AND object_type = ?4 AND provider_object_id = ?5",
        params![
            identity.company_id,
            identity.project_id,
            identity.connection_id,
            identity.object_type,
            identity.provider_object_id,
        ],
        |row| row.get(0),
    )
    .optional()
}

/// 每个目标最近一次分发指向的制品修订（`target_id → artifact_revision`）。
///
/// 覆盖判定要比对「现场装的是不是本次交付的那个包」，所以读路径必须把分发事实
/// 带到判定输入里。取**最后一条**分发的修订：一个目标可能先后发过几版，
/// 最新的那次就是「这次交付」；按 `created_at_ms` 升序遍历、后写覆盖前写。
///
/// 没有分发记录时该目标不出现在返回里——判定拿到 `None`，不做版本比对。
fn latest_dispatch_revisions(
    conn: &rusqlite::Connection,
    company_id: &str,
    tracking_id: &str,
) -> Result<std::collections::HashMap<String, String>, StoreError> {
    let mut stmt = conn.prepare(
        "SELECT target_id, artifact_revision FROM delivery_dispatches
         WHERE company_id = ?1 AND tracking_id = ?2
         ORDER BY created_at_ms ASC, dispatch_id ASC",
    )?;
    let rows = stmt.query_map(params![company_id, tracking_id], |row| {
        Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?))
    })?;
    let mut latest = std::collections::HashMap::new();
    for row in rows {
        let (target_id, revision) = row?;
        latest.insert(target_id, revision);
    }
    Ok(latest)
}

pub(crate) fn tracking_view(
    conn: &rusqlite::Connection,
    company_id: &str,
    tracking_id: &str,
) -> Result<Option<TrackingView>, StoreError> {
    let tracking = conn
        .query_row(
            &format!("{TRACKING_SELECT} WHERE company_id = ?1 AND tracking_id = ?2"),
            params![company_id, tracking_id],
            map_tracking_row,
        )
        .optional()?;
    let Some(tracking) = tracking else {
        return Ok(None);
    };

    let mut stmt = conn.prepare(&format!(
        "{TARGET_SELECT} WHERE company_id = ?1 AND tracking_id = ?2
         ORDER BY customer_id ASC, environment ASC, deployment_unit ASC"
    ))?;
    let targets = stmt
        .query_map(params![company_id, tracking_id], map_target_row)?
        .collect::<Result<Vec<_>, _>>()?;

    let mut stmt = conn.prepare(&format!(
        "{OBSERVATION_SELECT} WHERE o.company_id = ?1 AND o.tracking_id = ?2
         ORDER BY o.observed_at_ms DESC, o.recorded_at_ms DESC, o.observation_id DESC"
    ))?;
    let observations = stmt
        .query_map(params![company_id, tracking_id], map_observation_row)?
        .collect::<Result<Vec<_>, _>>()?;

    let conclusions = delivery_verification_conclusions(conn, company_id, tracking_id)?;
    let delegations = delegation_snapshots(conn, company_id, tracking_id)?;
    let delivered = latest_dispatch_revisions(conn, company_id, tracking_id)?;
    let now_ms = crate::delivery_delegation::now_ms();
    let mut projected = Vec::with_capacity(targets.len());
    for target in &targets {
        // 克隆只为让投影不与连接共享借用；条数按目标计，不做全表扫描。
        let related: Vec<ObservationRow> = observations
            .iter()
            .filter(|observation| observation.target_id == target.target_id)
            .cloned()
            .collect();
        let conclusion = conclusions
            .get(&target.target_id)
            .copied()
            .unwrap_or(VerificationConclusion::Unknown);
        let mut view = project_target(
            &tracking.project_id,
            target,
            &related,
            conclusion,
            delivered.get(&target.target_id).map(String::as_str),
        );
        // 同一目标可能先后有过几条委任。取最新的一条：旧委任的到期不该把新委任下
        // 的证据判成陈旧；反过来也一样，新委任撤权后不能靠旧委任继续展示结论。
        if let Some(delegation) = delegations
            .iter()
            .filter(|item| item.target_id == target.target_id)
            .max_by_key(|item| (item.created_at_ms, item.delegation_id.as_str()))
        {
            view.freshness = delegation.state(now_ms).display();
        }
        projected.push(view);
    }

    let evidence = evidence_stamps(&observations);
    let has_sendable_draft: i64 = conn.query_row(
        "SELECT EXISTS(
             SELECT 1 FROM delivery_drafts
             WHERE company_id = ?1 AND tracking_id = ?2 AND status = 'draft'
         )",
        params![company_id, tracking_id],
        |row| row.get(0),
    )?;
    Ok(Some(TrackingView {
        tracking,
        targets: projected,
        evidence,
        work_packages: work_package_links(conn, company_id, tracking_id)?,
        has_sendable_draft: has_sendable_draft != 0,
    }))
}

/// 6.5 交付物详情读路径：在 `tracking_view` 之上补三件事——每目标的原始事实、分发、更正。
///
/// 为什么另开一个函数而不是扩 `tracking_view`：那个视图是既有契约（`DeliveryTrackingView`），
/// 目标项里没有制品/分发/验收的位置，塞进去要改契约；详情走独立端点，形状可以自由定。
///
/// 查询条数固定（视图 1 组 + 观察 1 + 验证 1 + 分发 1 + 意图 1 + 更正 1），不按目标数增长。
pub(crate) fn delivery_detail_rows(
    conn: &rusqlite::Connection,
    company_id: &str,
    tracking_id: &str,
) -> Result<Option<crate::deliverable_detail::DetailRows>, StoreError> {
    use crate::deliverable_detail::{CorrectionRecord, DetailRows, DispatchRecord, IntentRecord};

    let Some(view) = tracking_view(conn, company_id, tracking_id)? else {
        return Ok(None);
    };

    // 观察按目标分组后交给 `target_facts`：那里的「最新观察」规则与判定共用一份，
    // 详情页与结论不会各说各的。
    let mut stmt = conn.prepare(&format!(
        "{OBSERVATION_SELECT} WHERE o.company_id = ?1 AND o.tracking_id = ?2
         ORDER BY o.observed_at_ms DESC, o.recorded_at_ms DESC, o.observation_id DESC"
    ))?;
    let observations = stmt
        .query_map(params![company_id, tracking_id], map_observation_row)?
        .collect::<Result<Vec<_>, _>>()?;
    let conclusions = delivery_verification_conclusions(conn, company_id, tracking_id)?;
    let facts = view
        .targets
        .iter()
        .map(|target| {
            let related: Vec<_> = observations
                .iter()
                .filter(|observation| observation.target_id == target.target.target_id)
                .cloned()
                .collect();
            let conclusion = conclusions
                .get(&target.target.target_id)
                .copied()
                .unwrap_or(VerificationConclusion::Unknown);
            crate::delivery_tracking::target_facts(&related, conclusion)
        })
        .collect();

    // 分发：评审状态左连接。没有评审行时分发仍要出现——「已受理但还没评审」是事实。
    let mut stmt = conn.prepare(
        "SELECT d.dispatch_id, d.target_id, d.artifact_revision, d.channel, d.accepted_by,
                d.created_at_ms, COALESCE(r.status, 'prepared'), COALESCE(r.block_reason, '')
           FROM delivery_dispatches d
           LEFT JOIN delivery_dispatch_reviews r
             ON r.company_id = d.company_id AND r.dispatch_id = d.dispatch_id
          WHERE d.company_id = ?1 AND d.tracking_id = ?2
          ORDER BY d.created_at_ms ASC, d.dispatch_id ASC",
    )?;
    let dispatches = stmt
        .query_map(params![company_id, tracking_id], |row| {
            Ok(DispatchRecord {
                dispatch_id: row.get(0)?,
                target_id: row.get(1)?,
                artifact_revision: row.get(2)?,
                channel: row.get(3)?,
                accepted_by: row.get(4)?,
                accepted_at_ms: row.get(5)?,
                review_status: row.get(6)?,
                review_block_reason: row.get(7)?,
            })
        })?
        .collect::<Result<Vec<_>, _>>()?;

    let mut stmt = conn.prepare(
        "SELECT send_intent_id, target_channel, text_revision, evidence_revision,
                status, block_reason, accepted_by, created_at_ms
           FROM delivery_send_intents
          WHERE company_id = ?1 AND tracking_id = ?2
          ORDER BY created_at_ms ASC, send_intent_id ASC",
    )?;
    let intents = stmt
        .query_map(params![company_id, tracking_id], |row| {
            Ok(IntentRecord {
                send_intent_id: row.get(0)?,
                target_channel: row.get(1)?,
                text_revision: row.get::<_, i64>(2)?.max(0) as u64,
                evidence_revision: row.get(3)?,
                status: row.get(4)?,
                block_reason: row.get(5)?,
                accepted_by: row.get(6)?,
                created_at_ms: row.get(7)?,
            })
        })?
        .collect::<Result<Vec<_>, _>>()?;

    let mut stmt = conn.prepare(
        "SELECT correction_id, previous_send_intent_id, operation, reason, affected_json,
                replacement_draft_id, created_by, decided_at, created_at_ms
           FROM delivery_corrections
          WHERE company_id = ?1 AND tracking_id = ?2
          ORDER BY decided_at ASC, correction_id ASC",
    )?;
    let mut corrections = Vec::new();
    for row in stmt.query_map(params![company_id, tracking_id], |row| {
        Ok((
            row.get::<_, String>(0)?,
            row.get::<_, String>(1)?,
            row.get::<_, String>(2)?,
            row.get::<_, String>(3)?,
            row.get::<_, String>(4)?,
            row.get::<_, String>(5)?,
            row.get::<_, String>(6)?,
            row.get::<_, String>(7)?,
            row.get::<_, i64>(8)?,
        ))
    })? {
        let (
            correction_id,
            previous_send_intent_id,
            operation,
            reason,
            affected_json,
            replacement_draft_id,
            created_by,
            decided_at,
            created_at_ms,
        ) = row?;
        // 存的是 target_id 数组。解析失败不静默跳过——跳过等于把一条更正从时间线里抹掉，
        // 而时间线的全部价值就在「一条都不能少」。让读取直接失败更诚实。
        let affected: Vec<String> = serde_json::from_str(&affected_json).map_err(|err| {
            StoreError::Delivery(
                crate::delivery_tracking::DeliveryError::UnreadableCorrection(format!(
                    "更正 {correction_id}：{err}"
                )),
            )
        })?;
        corrections.push(CorrectionRecord {
            correction_id,
            previous_send_intent_id,
            operation,
            reason,
            affected,
            replacement_draft_id,
            created_by,
            decided_at,
            created_at_ms,
        });
    }

    // 签署历史一次取全量，按目标分组交给投影。查询条数固定（+1），不按目标数增长。
    let signoffs = super::signoff::signoffs_for(conn, company_id, tracking_id)?;
    let acceptance_receipts =
        super::acceptance::acceptance_receipts_for(conn, company_id, tracking_id)?;
    let attachments = super::attachment::attachments_for(conn, company_id, tracking_id)?;
    Ok(Some(DetailRows {
        view,
        facts,
        dispatches,
        intents,
        corrections,
        signoffs,
        acceptance_receipts,
        attachments,
    }))
}

/// 三证投影的读路径（v1.3.3 §一之一；阶段 3）。固定 4—5 条查询，不写库、不产生审计。
///
/// 三组证据各查各的，**不做任何交叉推断**：某一组在，不能替另一组补上。
/// 覆盖结论不在这里算——它只有一个判定入口（I-72）。
fn evidence_view(
    conn: &rusqlite::Connection,
    company_id: &str,
    tracking_id: &str,
    target_id: &str,
) -> Result<Option<TargetEvidenceView>, StoreError> {
    let project_id: Option<String> = conn
        .query_row(
            "SELECT project_id FROM delivery_tracking WHERE company_id = ?1 AND tracking_id = ?2",
            params![company_id, tracking_id],
            |row| row.get(0),
        )
        .optional()?;
    let Some(project_id) = project_id else {
        return Ok(None);
    };

    let target = conn
        .query_row(
            &format!(
                "{TARGET_SELECT} WHERE company_id = ?1 AND tracking_id = ?2 AND target_id = ?3"
            ),
            params![company_id, tracking_id, target_id],
            map_target_row,
        )
        .optional()?;
    let Some(target) = target else {
        return Ok(None);
    };

    let acceptance = acceptance_leg(conn, company_id, &project_id, &target)?;
    let dispatch = dispatch_leg(conn, company_id, tracking_id, target_id)?;
    let deployment = deployment_leg(conn, company_id, tracking_id, target_id)?;

    Ok(Some(TargetEvidenceView {
        company_id: company_id.to_string(),
        project_id,
        tracking_id: tracking_id.to_string(),
        target,
        acceptance,
        dispatch,
        deployment,
    }))
}

/// 验收证：经「成果归属的项目 + 目标环境」落到本目标。
///
/// 项目那一跳沿用 `list_project_acceptances` 的既有 JOIN；环境那一跳是纯文本比对，
/// 所以只能给候选集合——同一项目同一环境有多个目标时报 `Ambiguous`，不挑一个。
fn acceptance_leg(
    conn: &rusqlite::Connection,
    company_id: &str,
    project_id: &str,
    target: &TargetRow,
) -> Result<LegEvidence, StoreError> {
    let mut stmt = conn.prepare(
        "SELECT a.acceptance_id, a.artifact_id, a.artifact_revision, a.decision,
                a.accepted_at_ms
           FROM acceptances a
           JOIN artifacts ar
             ON ar.company_id = a.company_id AND ar.uid = a.artifact_id
          WHERE a.company_id = ?1 AND ar.project_id = ?2 AND a.target_environment = ?3
          ORDER BY a.accepted_at_ms DESC, a.acceptance_id ASC",
    )?;
    let rows = stmt
        .query_map(
            params![company_id, project_id, &target.environment],
            |row| {
                Ok((
                    row.get::<_, String>(0)?,
                    row.get::<_, String>(1)?,
                    row.get::<_, String>(2)?,
                    row.get::<_, String>(3)?,
                    row.get::<_, i64>(4)?,
                ))
            },
        )?
        .collect::<Result<Vec<_>, _>>()?;

    if rows.is_empty() {
        return Ok(LegEvidence::absent(
            EvidenceLeg::Acceptance,
            format!(
                "项目 {project_id} 下没有针对环境 {} 的验收记录\
                 （`acceptances.target_environment` 只到环境，不到目标）",
                target.environment
            ),
        ));
    }

    let refs: Vec<EvidenceRef> = rows
        .iter()
        .map(|(id, artifact, revision, decision, at_ms)| {
            EvidenceRef::new(
                id.clone(),
                format!(
                    "artifact={artifact} revision={revision} decision={decision} \
                     accepted_at_ms={at_ms}"
                ),
            )
        })
        .collect();

    // 同一项目同一环境有几个目标：只有 1 个时才谈得上「唯一恢复」。
    let same_environment: i64 = conn.query_row(
        "SELECT COUNT(*)
           FROM delivery_targets g
           JOIN delivery_tracking t
             ON t.company_id = g.company_id AND t.tracking_id = g.tracking_id
          WHERE g.company_id = ?1 AND t.project_id = ?2 AND g.environment = ?3",
        params![company_id, project_id, &target.environment],
        |row| row.get(0),
    )?;

    if same_environment > 1 {
        return Ok(LegEvidence::ambiguous(
            EvidenceLeg::Acceptance,
            format!(
                "项目 {project_id} 内在环境 {} 上有 {same_environment} 个目标；\
                 验收记录只到环境、不到目标，无法唯一归到 {}",
                target.environment, target.target_id
            ),
            refs,
        ));
    }

    Ok(LegEvidence::found(
        EvidenceLeg::Acceptance,
        refs,
        Some(format!(
            "同一项目内环境 {} 只有本目标一个，验收记录可唯一归到 {}",
            target.environment, target.target_id
        )),
    ))
}

/// 送达证：意图 → 绑定表 → 出站台账，两跳都是不可变引用。
///
/// `LEFT JOIN` 出站台账是刻意的：意图在、出站行不在（从未入队或已被清掉）也要能看见，
/// 那种行恰恰是最需要人看一眼的。状态原样带出，不在这里判「送达成功」。
fn dispatch_leg(
    conn: &rusqlite::Connection,
    company_id: &str,
    tracking_id: &str,
    target_id: &str,
) -> Result<LegEvidence, StoreError> {
    let mut stmt = conn.prepare(
        "SELECT i.send_intent_id, i.accepted_by, i.status,
                o.destination_id, o.status, o.result_ref
           FROM delivery_send_intent_bindings b
           JOIN delivery_send_intents i
             ON i.company_id = b.company_id AND i.send_intent_id = b.send_intent_id
      LEFT JOIN outbox_deliveries o
             ON o.company_id = i.company_id AND o.event_or_command_id = i.send_intent_id
          WHERE b.company_id = ?1 AND b.tracking_id = ?2 AND b.target_id = ?3
          ORDER BY i.created_at_ms DESC, i.send_intent_id ASC",
    )?;
    let rows = stmt
        .query_map(params![company_id, tracking_id, target_id], |row| {
            Ok((
                row.get::<_, String>(0)?,
                row.get::<_, String>(1)?,
                row.get::<_, String>(2)?,
                row.get::<_, Option<String>>(3)?,
                row.get::<_, Option<String>>(4)?,
                row.get::<_, Option<String>>(5)?,
            ))
        })?
        .collect::<Result<Vec<_>, _>>()?;

    if rows.is_empty() {
        return Ok(LegEvidence::absent(
            EvidenceLeg::Dispatch,
            "没有绑定到本目标的发送意图（`026` 绑定表为空）：本目标从未受理过外发",
        ));
    }

    let refs: Vec<EvidenceRef> = rows
        .iter()
        .map(|(intent, actor, intent_status, destination, outbox_status, result)| {
            EvidenceRef::new(
                intent.clone(),
                match (destination, outbox_status) {
                    (Some(destination), Some(status)) => format!(
                        "accepted_by={actor} intent_status={intent_status} destination={destination} \
                         outbox_status={status} result={}",
                        result.clone().unwrap_or_else(|| "-".to_string())
                    ),
                    // 意图在、出站行不在：如实写出来，不假装发过。
                    _ => format!(
                        "accepted_by={actor} intent_status={intent_status} 没有出站行（未入队）"
                    ),
                },
            )
        })
        .collect();

    Ok(LegEvidence::found(
        EvidenceLeg::Dispatch,
        refs,
        Some(
            "送达证据的强弱在出站状态里：只有 confirmed 才是回执确认送达；\
             prepared/dispatched/unknown 都不是"
                .to_string(),
        ),
    ))
}

/// 部署证：本目标上的观察。只有「声称已装上」的观察才点亮这一组。
fn deployment_leg(
    conn: &rusqlite::Connection,
    company_id: &str,
    tracking_id: &str,
    target_id: &str,
) -> Result<LegEvidence, StoreError> {
    let mut stmt = conn.prepare(
        "SELECT observation_id, kind, source_kind, observed_at, artifact_revision
           FROM delivery_observations
          WHERE company_id = ?1 AND tracking_id = ?2 AND target_id = ?3
          ORDER BY observed_at_ms DESC, recorded_at_ms DESC, observation_id DESC",
    )?;
    let rows = stmt
        .query_map(params![company_id, tracking_id, target_id], |row| {
            let kind_text: String = row.get(1)?;
            let kind =
                ObservationKind::parse(&kind_text).map_err(|err| delivery_row_error(1, err))?;
            Ok((
                row.get::<_, String>(0)?,
                kind,
                row.get::<_, String>(2)?,
                row.get::<_, String>(3)?,
                row.get::<_, Option<String>>(4)?,
            ))
        })?
        .collect::<Result<Vec<_>, _>>()?;

    if rows.is_empty() {
        return Ok(LegEvidence::absent(
            EvidenceLeg::Deployment,
            "本目标上没有任何观察：既没有部署记录，也没有授权补证",
        ));
    }

    let refs: Vec<EvidenceRef> = rows
        .iter()
        .map(|(id, kind, source_kind, observed_at, revision)| {
            EvidenceRef::new(
                id.clone(),
                format!(
                    "kind={} source={source_kind} observed_at={observed_at} revision={}",
                    kind.as_str(),
                    revision.clone().unwrap_or_else(|| "-".to_string())
                ),
            )
        })
        .collect();

    if rows.iter().any(|(_, kind, ..)| asserts_installed(*kind)) {
        return Ok(LegEvidence::found(
            EvidenceLeg::Deployment,
            refs,
            Some(
                "含至少一条声称已装上的观察（connector 观察或授权补证）；\
                 结论仍由 `bod tracking --id` 判定"
                    .to_string(),
            ),
        ));
    }

    // 只剩回滚：证明「曾经装过、又被撤下」，不证明现在还装着。
    Ok(LegEvidence {
        leg: EvidenceLeg::Deployment,
        availability: crate::delivery_evidence::EvidenceAvailability::Absent,
        refs,
        reason: Some(
            "只有回滚观察，没有任何声称已装上的观察：回滚证明撤下过，不证明当前生效".to_string(),
        ),
    })
}

/// 每个目标先定位「最近一条**带制品归属**的观察」，再找那份制品自己的验证结论。
///
/// 为什么不能直接「JOIN 后按时间倒序取第一条」：JOIN 会把「最新的那份制品还没有验证记录」
/// 整行过滤掉，剩下的第一条就退回到更早的制品——新制品一份验证都没有，判定却沿用旧制品的
/// `verified`，继续对外说「已覆盖」。制品更正正是这样被判成没有发生过。
///
/// 为什么又要跳过没有归属的观察：回滚观察说的是「现场退回了哪一版」（`revision`），并不声称
/// 「这次交付的是哪份制品」（`artifact_revision` 为空）。它不该盖掉交付制品的验证结论——
/// 否则「已交付、已验证、现场回滚」会被读成「验证结果未知」。
///
/// 所以规则是：在 `artifact_revision` 非空的观察里取最近一条；它没有验证记录就是这个目标没有
/// 结论（读侧按 `Unknown` 处理），**不**继续往更早的制品回落。
fn delivery_verification_conclusions(
    conn: &rusqlite::Connection,
    company_id: &str,
    tracking_id: &str,
) -> Result<std::collections::HashMap<String, VerificationConclusion>, StoreError> {
    let mut stmt = conn.prepare(
        "SELECT o.target_id, v.state
         FROM delivery_observations o
         LEFT JOIN verification_records v
           ON v.company_id = o.company_id AND v.revision_id = o.artifact_revision
          AND v.record_id = (SELECT v2.record_id FROM verification_records v2 JOIN verification_record_order o2 ON o2.record_id=v2.record_id WHERE v2.company_id = v.company_id AND v2.revision_id = v.revision_id ORDER BY o2.seq DESC LIMIT 1)
         WHERE o.company_id = ?1 AND o.tracking_id = ?2
           AND o.artifact_revision IS NOT NULL AND o.artifact_revision <> ''
           AND o.rowid = (SELECT o3.rowid FROM delivery_observations o3
                           WHERE o3.company_id = o.company_id
                             AND o3.tracking_id = o.tracking_id
                             AND o3.target_id = o.target_id
                             AND o3.artifact_revision IS NOT NULL AND o3.artifact_revision <> ''
                           ORDER BY o3.observed_at_ms DESC, o3.recorded_at_ms DESC, o3.rowid DESC
                           LIMIT 1)
           AND NOT EXISTS (SELECT 1 FROM artifact_revisions r LEFT JOIN artifacts a ON a.uid=r.artifact_id WHERE r.revision_id=v.revision_id AND (r.company_id<>v.company_id OR a.uid IS NULL OR a.company_id<>v.company_id))
         ORDER BY o.observed_at_ms DESC, o.recorded_at_ms DESC, o.rowid DESC",
    )?;
    let rows = stmt.query_map(params![company_id, tracking_id], |row| {
        Ok((row.get::<_, String>(0)?, row.get::<_, Option<String>>(1)?))
    })?;
    let mut conclusions = std::collections::HashMap::new();
    for row in rows {
        let (target_id, state) = row?;
        // 最新观察的制品没有验证记录：这个目标就没有验证结论，不回退到旧制品。
        let Some(state) = state else {
            continue;
        };
        if conclusions.contains_key(&target_id) {
            continue;
        }
        conclusions.insert(target_id, verification_conclusion(&state)?);
    }
    Ok(conclusions)
}

/// 一条委任的当前事实快照：登记事实 + 撤权事件 + 挂在它下面的观察计数。
///
/// 不读 `allowed_actions` / `stop_conditions`：那两项是登记时校验的约束，
/// 当前状态只看六要素里会随时间和事实变化的部分。
fn delegation_snapshot_by_id(
    conn: &rusqlite::Connection,
    company_id: &str,
    delegation_id: &str,
) -> Result<Option<crate::delivery_delegation::DelegationSnapshot>, StoreError> {
    conn.query_row(
        "SELECT d.delegation_id, d.company_id, d.tracking_id, d.target_id, d.principal_id,
                d.expires_at_ms, d.frequency_secs, d.budget, d.created_at_ms,
                r.revoked_at_ms,
                COUNT(l.observation_id), MAX(o.observed_at_ms)
         FROM observation_delegations d
         LEFT JOIN observation_delegation_revocations r
           ON r.company_id = d.company_id AND r.delegation_id = d.delegation_id
         LEFT JOIN observation_delegation_links l
           ON l.company_id = d.company_id AND l.delegation_id = d.delegation_id
         LEFT JOIN delivery_observations o
           ON o.company_id = l.company_id AND o.observation_id = l.observation_id
         WHERE d.company_id = ?1 AND d.delegation_id = ?2
         GROUP BY d.delegation_id",
        params![company_id, delegation_id],
        |row| {
            Ok(crate::delivery_delegation::DelegationSnapshot {
                delegation_id: row.get(0)?,
                company_id: row.get(1)?,
                tracking_id: row.get(2)?,
                target_id: row.get(3)?,
                principal_id: row.get(4)?,
                expires_at_ms: row.get(5)?,
                frequency_secs: row.get(6)?,
                budget: row.get(7)?,
                created_at_ms: row.get(8)?,
                revoked_at_ms: row.get(9)?,
                observation_count: row.get(10)?,
                last_observation_at_ms: row.get(11)?,
            })
        },
    )
    .optional()
    .map_err(StoreError::Sql)
}

/// 一条跟踪项下所有委任的快照。读路径按目标匹配，不做 N+1 查询。
fn delegation_snapshots(
    conn: &rusqlite::Connection,
    company_id: &str,
    tracking_id: &str,
) -> Result<Vec<crate::delivery_delegation::DelegationSnapshot>, StoreError> {
    let mut stmt = conn.prepare(
        "SELECT d.delegation_id, d.company_id, d.tracking_id, d.target_id, d.principal_id,
                d.expires_at_ms, d.frequency_secs, d.budget, d.created_at_ms,
                r.revoked_at_ms,
                COUNT(l.observation_id), MAX(o.observed_at_ms)
         FROM observation_delegations d
         LEFT JOIN observation_delegation_revocations r
           ON r.company_id = d.company_id AND r.delegation_id = d.delegation_id
         LEFT JOIN observation_delegation_links l
           ON l.company_id = d.company_id AND l.delegation_id = d.delegation_id
         LEFT JOIN delivery_observations o
           ON o.company_id = l.company_id AND o.observation_id = l.observation_id
         WHERE d.company_id = ?1 AND d.tracking_id = ?2
         GROUP BY d.delegation_id",
    )?;
    let rows = stmt.query_map(params![company_id, tracking_id], |row| {
        Ok(crate::delivery_delegation::DelegationSnapshot {
            delegation_id: row.get(0)?,
            company_id: row.get(1)?,
            tracking_id: row.get(2)?,
            target_id: row.get(3)?,
            principal_id: row.get(4)?,
            expires_at_ms: row.get(5)?,
            frequency_secs: row.get(6)?,
            budget: row.get(7)?,
            created_at_ms: row.get(8)?,
            revoked_at_ms: row.get(9)?,
            observation_count: row.get(10)?,
            last_observation_at_ms: row.get(11)?,
        })
    })?;
    rows.collect::<rusqlite::Result<Vec<_>>>()
        .map_err(StoreError::Sql)
}

/// 观察闸门的唯一实现。只在命令显式带 `--delegation` 时触发：
/// 一次性补证不需要委任，规格管的是「主动持续观察」。
///
/// 三道关的顺序：委任存在 → 目标匹配 → 当前生效 → 主体未被撤权。
/// 主体撤权放在最后是因为要读授权事实；前面任一关失败都没必要装配。
fn verify_delegation_for_observation(
    conn: &rusqlite::Connection,
    company_id: &str,
    delegation_id: &str,
    target_id: &str,
    now_ms: i64,
) -> Result<(), StoreError> {
    use crate::delivery_delegation::{DelegationError, DelegationState};

    let snapshot = delegation_snapshot_by_id(conn, company_id, delegation_id)?
        .ok_or_else(|| DelegationError::NotFound(delegation_id.to_string()))?;
    if snapshot.target_id != target_id {
        return Err(DelegationError::TargetMismatch {
            delegation_id: delegation_id.to_string(),
        }
        .into());
    }
    let state = snapshot.state(now_ms);
    if state != DelegationState::Active {
        return Err(DelegationError::NotActive {
            delegation_id: delegation_id.to_string(),
            state,
        }
        .into());
    }
    let principal = crate::domain::DomainId::new(snapshot.principal_id.as_str());
    let facts = crate::store::facts::StageFactsPort::new(conn).assemble(company_id, &principal)?;
    if facts.revoked_at_revision.is_some() {
        return Err(DelegationError::PrincipalRevoked {
            delegation_id: delegation_id.to_string(),
            principal_id: snapshot.principal_id,
        }
        .into());
    }
    let authority: Option<(String, i64)> = conn
        .query_row(
            "SELECT scope_key, authority_epoch FROM observation_delegation_authority
             WHERE company_id = ?1 AND delegation_id = ?2",
            params![company_id, delegation_id],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )
        .optional()?;
    if let Some((scope_key, recorded)) = authority {
        let current: Option<i64> = conn
            .query_row(
                "SELECT authority_epoch FROM management_scope_heads
                 WHERE company_id = ?1 AND scope_key = ?2",
                params![company_id, scope_key],
                |row| row.get(0),
            )
            .optional()?;
        let current = current.unwrap_or(0).max(0) as u64;
        let recorded = recorded.max(0) as u64;
        if current > recorded {
            return Err(DelegationError::AuthorityEpochChanged {
                delegation_id: delegation_id.to_string(),
                recorded,
                current,
            }
            .into());
        }
    }
    Ok(())
}

impl SqliteStore {
    /// 一条委任的当前事实快照（写层与读侧共用）。
    ///
    /// 写层要它做准入：撤销命令只带委任 ID，得先知道它属于哪条跟踪项、哪个目标，
    /// 才能走与登记时同一道 `access_record` 门。不把它做成「写层自己查表」——
    /// 那样快照口径会有第二份。
    pub fn delegation_snapshot(
        &self,
        company_id: &str,
        delegation_id: &str,
    ) -> Result<Option<crate::delivery_delegation::DelegationSnapshot>, StoreError> {
        delegation_snapshot_by_id(&self.conn, company_id, delegation_id)
    }

    /// 读一个客户目标的三证投影（v1.3.3 §一之一；阶段 3）：验收、送达、部署各一组。
    ///
    /// **只读**：不写库、不产生审计。三组证据并列输出，互不作为对方的依据；
    /// 覆盖结论仍由 `delivery_tracking_view` 的判定链给出（这里不重复判定）。
    ///
    /// 跟踪项或目标不存在时返回 `None`——不返回一个「三证全缺」的空壳：
    /// 那会让人以为目标存在而证据没了。
    pub fn delivery_evidence_view(
        &self,
        company_id: &str,
        tracking_id: &str,
        target_id: &str,
    ) -> Result<Option<TargetEvidenceView>, StoreError> {
        evidence_view(&self.conn, company_id, tracking_id, target_id)
    }

    /// 读一个跟踪项的完整视图（P8 3.1，3.4 起含内部工作包关联）：
    /// 跟踪项 + 目标 + 观察 + 各目标的验证结论 + 后补的工作包。
    ///
    /// 查询条数固定（5 条），不随目标数量增长：观察与验证记录一次 JOIN 取回，
    /// 再在内存里按目标归并。**不写库**：读路径不产生审计、不改任何状态。
    ///
    /// 覆盖结论在这里算出（`project_target` → `judge_coverage`），不从表里读——
    /// 库里只有事实，结论永远由同一处判定产生（design D1）。
    pub fn delivery_tracking_view(
        &self,
        company_id: &str,
        tracking_id: &str,
    ) -> Result<Option<TrackingView>, StoreError> {
        tracking_view(&self.conn, company_id, tracking_id)
    }

    /// 交付物详情（6.5）。包装自由函数，与 `delivery_tracking_view` 同样的分层。
    pub fn delivery_detail_rows(
        &self,
        company_id: &str,
        tracking_id: &str,
    ) -> Result<Option<crate::deliverable_detail::DetailRows>, StoreError> {
        delivery_detail_rows(&self.conn, company_id, tracking_id)
    }

    /// 列出本公司全部答复更正，供待决时间线记终止结局（2.3）。
    ///
    /// 只读 `delivery_corrections` 的「答复身份 + 操作 + 理由 + 时间」，
    /// 不碰 `affected_json` 的目标身份：终止结局按 `previous_send_intent_id`
    /// 精确匹配 send 类待决，目标身份属于详情页，不在这里二次解析。
    pub fn list_corrections(
        &self,
        company_id: &str,
    ) -> Result<Vec<crate::deliverable_detail::CorrectionRecord>, StoreError> {
        use crate::deliverable_detail::CorrectionRecord;

        // 人工拒绝（062）与撤回/取代（024）是同一族终止更正，读侧 UNION 成统一更正流。
        // 两表的 correction_id 都含 operation，不会撞车；UNION ALL 不去重是对的——
        // 真有同 ID 两行是数据错误，去重反而会掩盖它。外层的 ORDER BY 保证接线取
        // `max_by_key(decided_at, created_at_ms)` 时两个来源按同一时间轴比较。
        let mut stmt = self.conn.prepare(
            "SELECT correction_id, previous_send_intent_id, operation, reason, affected_json,
                    replacement_draft_id, created_by, decided_at, created_at_ms
               FROM delivery_corrections
              WHERE company_id = ?1
              UNION ALL
             SELECT correction_id, previous_send_intent_id, operation, reason, affected_json,
                    replacement_draft_id, created_by, decided_at, created_at_ms
               FROM delivery_rejections
              WHERE company_id = ?1
              ORDER BY decided_at ASC, correction_id ASC",
        )?;
        let mut corrections = Vec::new();
        for row in stmt.query_map(params![company_id], |row| {
            Ok((
                row.get::<_, String>(0)?,
                row.get::<_, String>(1)?,
                row.get::<_, String>(2)?,
                row.get::<_, String>(3)?,
                row.get::<_, String>(4)?,
                row.get::<_, String>(5)?,
                row.get::<_, String>(6)?,
                row.get::<_, String>(7)?,
                row.get::<_, i64>(8)?,
            ))
        })? {
            let (
                correction_id,
                previous_send_intent_id,
                operation,
                reason,
                affected_json,
                replacement_draft_id,
                created_by,
                decided_at,
                created_at_ms,
            ) = row?;
            // 与详情页同一口径：解析失败不静默跳过，跳过等于把一条终止从时间线抹掉。
            let affected: Vec<String> = serde_json::from_str(&affected_json).map_err(|err| {
                StoreError::Delivery(
                    crate::delivery_tracking::DeliveryError::UnreadableCorrection(format!(
                        "更正 {correction_id}：{err}"
                    )),
                )
            })?;
            corrections.push(CorrectionRecord {
                correction_id,
                previous_send_intent_id,
                operation,
                reason,
                affected,
                replacement_draft_id,
                created_by,
                decided_at,
                created_at_ms,
            });
        }
        Ok(corrections)
    }

    /// 列出某 Company 的跟踪项与目标数量。
    ///
    /// 列表刻意**不带覆盖结论**：结论离开证据没有意义，而列表里塞不下证据；
    /// 列出来就会被当成可以引用的结论。要结论请读单个跟踪项。
    pub fn list_delivery_tracking(
        &self,
        company_id: &str,
        limit: usize,
    ) -> Result<Vec<(TrackingRow, i64)>, StoreError> {
        let mut stmt = self.conn.prepare(
            "SELECT t.tracking_id, t.company_id, t.project_id, t.title, t.requirement,
                    t.owner_id, t.state, t.issue_uid, t.run_uid, t.attempt_id,
                    t.resource_version, t.created_at_ms, t.updated_at_ms,
                    COUNT(g.target_id)
             FROM delivery_tracking t
             LEFT JOIN delivery_targets g
               ON g.company_id = t.company_id AND g.tracking_id = t.tracking_id
             WHERE t.company_id = ?1
             GROUP BY t.tracking_id
             ORDER BY t.created_at_ms DESC, t.tracking_id ASC
             LIMIT ?2",
        )?;
        let rows = stmt.query_map(params![company_id, limit as i64], |row| {
            Ok((map_tracking_row(row)?, row.get::<_, i64>(13)?))
        })?;
        rows.collect::<Result<Vec<_>, _>>().map_err(StoreError::Sql)
    }

    /// 列出本公司发送意图与对应出站状态，供待决投影。只读。
    pub fn list_delivery_send_intents(
        &self,
        company_id: &str,
        limit: usize,
    ) -> Result<Vec<crate::delivery_send::SendIntentSnapshot>, StoreError> {
        let mut stmt = self.conn.prepare(
            "SELECT i.send_intent_id, i.tracking_id, IFNULL(b.project_id, ''),
                    IFNULL(b.target_id, ''), i.status, i.block_reason, i.reconcile_note,
                    i.evidence_revision, i.accepted_by, o.status
             FROM delivery_send_intents i
             LEFT JOIN delivery_send_intent_bindings b
               ON b.company_id = i.company_id AND b.send_intent_id = i.send_intent_id
             LEFT JOIN outbox_deliveries o
               ON o.company_id = i.company_id
              AND o.event_or_command_id = i.send_intent_id
              AND o.destination_id = i.target_channel
             WHERE i.company_id = ?1
             ORDER BY i.updated_at_ms DESC, i.send_intent_id ASC
             LIMIT ?2",
        )?;
        let rows = stmt.query_map(params![company_id, limit as i64], |row| {
            Ok(crate::delivery_send::SendIntentSnapshot {
                send_intent_id: row.get(0)?,
                tracking_id: row.get(1)?,
                project_id: row.get(2)?,
                target_id: row.get(3)?,
                status: row.get(4)?,
                block_reason: row.get(5)?,
                reconcile_note: row.get(6)?,
                evidence_revision: row.get(7)?,
                accepted_by: row.get(8)?,
                outbox_status: row.get(9)?,
            })
        })?;
        rows.collect::<Result<Vec<_>, _>>().map_err(StoreError::Sql)
    }

    /// 读一条命令回执（P8 3.3）。查不到返回 `None`，调用方据此判定「首次执行」。
    ///
    /// 只读：回执不可改写（库层触发器也拦），因为重放必须返回**当时**的结果。
    pub fn find_command_receipt(
        &self,
        company_id: &str,
        idempotency_key: &str,
    ) -> Result<Option<Receipt>, StoreError> {
        find_receipt(&self.conn, company_id, idempotency_key).map_err(StoreError::Sql)
    }

    /// 读一条来源关系（P8 3.3）：这个身份承载哪一条跟踪项。
    ///
    /// 查不到返回 `None`：来源可能刚登记、还没被任何交付引用。
    pub fn find_tracking_for_source(
        &self,
        company_id: &str,
        source_id: &str,
    ) -> Result<Option<String>, StoreError> {
        lookup_tracking_for_source(&self.conn, company_id, source_id).map_err(StoreError::Sql)
    }

    /// 读跟踪项已关联的内部工作包（P8 3.4），按关联时间升序。
    ///
    /// 只读：`bod tracking --id` 用它把「后补的内部工作包」显示出来。
    /// 不参与覆盖判定——工作包存在不等于交付完成，证据仍然只有观察。
    pub fn list_work_package_links(
        &self,
        company_id: &str,
        tracking_id: &str,
    ) -> Result<Vec<WorkPackageLink>, StoreError> {
        work_package_links(&self.conn, company_id, tracking_id)
    }

    /// 读一个来源身份。查不到返回 `None`——「不知道」与「没有」要分开。
    pub fn get_source(
        &self,
        company_id: &str,
        source_id: &str,
    ) -> Result<Option<crate::delivery_source::SourceRow>, StoreError> {
        self.conn
            .query_row(
                &format!("{SOURCE_SELECT} WHERE company_id = ?1 AND source_id = ?2"),
                params![company_id, source_id],
                map_source_row,
            )
            .optional()
            .map_err(StoreError::Sql)
    }

    /// 列出已确认的来源身份与各自的修订条数。
    ///
    /// 不返回「哪一版是最新」：那要比较版本语义（commit 序、语义化版本），
    /// 不同连接器的比较规则不同，本段不猜。时间线请读单个来源。
    pub fn list_sources(
        &self,
        company_id: &str,
        project_id: Option<&str>,
        limit: usize,
    ) -> Result<Vec<(crate::delivery_source::SourceRow, i64)>, StoreError> {
        let mut stmt = self.conn.prepare(
            "SELECT s.source_id, s.company_id, s.project_id, s.connection_id,
                    s.object_type, s.provider_object_id, s.locator, s.confirmed_by,
                    s.confirmed_at_ms, s.created_at_ms, COUNT(r.source_revision_id)
             FROM delivery_sources s
             LEFT JOIN delivery_source_revisions r
               ON r.company_id = s.company_id AND r.source_id = s.source_id
             WHERE s.company_id = ?1 AND (?2 IS NULL OR s.project_id = ?2)
             GROUP BY s.source_id
             ORDER BY s.created_at_ms DESC, s.source_id ASC
             LIMIT ?3",
        )?;
        let rows = stmt.query_map(params![company_id, project_id, limit as i64], |row| {
            Ok((map_source_row(row)?, row.get::<_, i64>(10)?))
        })?;
        rows.collect::<Result<Vec<_>, _>>().map_err(StoreError::Sql)
    }

    /// 一个来源的修订时间线，**按观察时间升序**（可变标签要看前后顺序）。
    pub fn list_source_revisions(
        &self,
        company_id: &str,
        source_id: &str,
    ) -> Result<Vec<crate::delivery_source::SourceRevisionRow>, StoreError> {
        let mut stmt = self.conn.prepare(&format!(
            "{SOURCE_REVISION_SELECT} WHERE company_id = ?1 AND source_id = ?2
             ORDER BY observed_at_ms ASC, recorded_at_ms ASC, source_revision_id ASC"
        ))?;
        let rows = stmt.query_map(params![company_id, source_id], map_source_revision_row)?;
        rows.collect::<Result<Vec<_>, _>>().map_err(StoreError::Sql)
    }

    /// 列出来源候选。`pending_only` 时只给待确认的——它们才是需要动作的那一类。
    pub fn list_source_candidates(
        &self,
        company_id: &str,
        project_id: Option<&str>,
        pending_only: bool,
        limit: usize,
    ) -> Result<Vec<crate::delivery_source::CandidateRow>, StoreError> {
        let mut stmt = self.conn.prepare(&format!(
            "{SOURCE_CANDIDATE_SELECT}
             WHERE company_id = ?1 AND (?2 IS NULL OR project_id = ?2)
               AND (?3 = 0 OR state = 'pending')
             ORDER BY CASE state WHEN 'pending' THEN 0 ELSE 1 END,
                      proposed_at_ms DESC, candidate_id ASC
             LIMIT ?4"
        ))?;
        let rows = stmt.query_map(
            params![company_id, project_id, pending_only as i64, limit as i64],
            map_source_candidate_row,
        )?;
        rows.collect::<Result<Vec<_>, _>>().map_err(StoreError::Sql)
    }

    /// 每个目标的验证结论：取「最近一条带制品修订的观察」对应的最新验证记录。
    ///
    /// 没带修订的观察不参与——「没给修订」不是否定证据，不该把已有的验证结论抹掉。
    /// `waived` 仍映射为 `Unknown`（见 `verification_conclusion`）。
    /// 只读列出 (Issue uid, 工作包修订) 关联，供工作台把首次使用的交付证据归属到任务页。
    pub fn list_work_package_issue_links(
        &self,
        company_id: &str,
    ) -> Result<Vec<(String, String)>, StoreError> {
        let mut stmt = self.conn.prepare(
            "SELECT issue_uid, revision_id FROM work_package_revisions WHERE company_id = ?1
             ORDER BY issue_uid ASC, revision_id ASC",
        )?;
        let rows = stmt.query_map(params![company_id], |row| {
            Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?))
        })?;
        rows.collect::<Result<Vec<_>, _>>().map_err(StoreError::Sql)
    }

    /// 来源身份挂着的跟踪项。HTTP 观察入口没有跟踪项路径参数，靠来源反查。
    pub fn tracking_id_for_source(
        &self,
        company_id: &str,
        source_id: &str,
    ) -> Result<Option<String>, StoreError> {
        lookup_tracking_for_source(&self.conn, company_id, source_id).map_err(StoreError::Sql)
    }

    /// 按「该跟踪项的来源 + 内容摘要」回查已登记的修订 ID。
    ///
    /// 连接器观察只知道摘要（`source.digest`），不知道修订 ID——修订 ID 是按来源派生的
    /// （`delivery_source::source_revision_id`）。拿摘要直接当 ID 曾经能对上，只是因为
    /// 导入那时恰好也用摘要当 ID；两者分开之后必须回查，否则观察会以
    /// `SOURCE_REVISION_NOT_FOUND` 被拒，而依据其实就在库里。
    ///
    /// 多条命中取**最近观察到**的一条：同一来源观察到同一份内容仍是一条修订
    /// （内容指纹相同，唯一索引拦住），只有「同一跟踪项挂了多条共享同一摘要的来源」才会
    /// 出现多条，那时最近的观察是唯一有依据的选择。
    pub fn source_revision_id_for_digest(
        &self,
        company_id: &str,
        tracking_id: &str,
        digest: &str,
    ) -> Result<Option<String>, StoreError> {
        let digest = digest.trim();
        if digest.is_empty() {
            return Ok(None);
        }
        self.conn
            .query_row(
                "SELECT r.source_revision_id
                 FROM delivery_source_revisions r
                 JOIN delivery_tracking_sources l
                   ON l.company_id = r.company_id AND l.source_id = r.source_id
                 WHERE l.company_id = ?1 AND l.tracking_id = ?2 AND r.digest = ?3
                 ORDER BY r.observed_at_ms DESC, r.recorded_at_ms DESC
                 LIMIT 1",
                params![company_id, tracking_id, digest],
                |row| row.get(0),
            )
            .optional()
            .map_err(StoreError::Sql)
    }
}

impl<'a> UnitOfWork<'a> {
    /// 登记一个跟踪项（P8 3.1 的写入原语，不是导入端点）。
    ///
    /// 幂等键、来源身份去重与目标追加语义分别在 3.3 / 3.4 / 3.5 落地；这里只保证
    /// 「一行能按约束写进去」，且内部引用（issue/run/attempt）缺省时**不伪造运行**（D3）。
    pub fn insert_delivery_tracking(&self, row: &TrackingRow) -> Result<(), StoreError> {
        self.conn.execute(
            "INSERT INTO delivery_tracking (
                tracking_id, company_id, project_id, title, requirement, owner_id, state,
                issue_uid, run_uid, attempt_id, resource_version, created_at_ms, updated_at_ms
             ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13)",
            params![
                row.tracking_id,
                row.company_id,
                row.project_id,
                row.title,
                row.requirement,
                row.owner_id,
                row.state.as_str(),
                row.issue_uid,
                row.run_uid,
                row.attempt_id,
                row.resource_version,
                row.created_at_ms,
                row.updated_at_ms,
            ],
        )?;
        Ok(())
    }

    /// 登记一个客户目标（同一跟踪项下「客户 × 环境 × 单元」唯一）。
    pub fn insert_delivery_target(&self, row: &TargetRow) -> Result<(), StoreError> {
        self.conn.execute(
            "INSERT INTO delivery_targets (
                target_id, company_id, tracking_id, customer_id, environment, deployment_unit,
                acceptance, switch_state, population_known, created_at_ms, updated_at_ms
             ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11)",
            params![
                row.target_id,
                row.company_id,
                row.tracking_id,
                row.customer_id,
                row.environment,
                row.deployment_unit,
                row.acceptance,
                row.switch_state.as_str(),
                row.population_known as i64,
                row.created_at_ms,
                row.updated_at_ms,
            ],
        )?;
        Ok(())
    }

    /// 追加一条观察。**只追加，不改写**——回滚是新的观察（3.1 的两条核心语义之一）。
    ///
    /// 两道显式校验先于库里约束，为的是给出可读原因：
    /// 人工补证没有授权范围与复验依据（`note` 为空）直接拒绝；
    /// 目标不属于该跟踪项直接拒绝（复合外键会拦，但报错信息读不出来）。
    pub fn append_delivery_observation(&self, row: &ObservationRow) -> Result<(), StoreError> {
        if row.kind == ObservationKind::ManualEvidence && row.note.trim().is_empty() {
            return Err(DeliveryError::EmptyManualEvidenceNote.into());
        }
        let belongs: i64 = self.conn.query_row(
            "SELECT COUNT(*) FROM delivery_targets
             WHERE company_id = ?1 AND tracking_id = ?2 AND target_id = ?3",
            params![row.company_id, row.tracking_id, row.target_id],
            |line| line.get(0),
        )?;
        if belongs == 0 {
            return Err(DeliveryError::TargetNotInTracking {
                target_id: row.target_id.clone(),
                tracking_id: row.tracking_id.clone(),
            }
            .into());
        }
        // 观察挂来源修订时，来源必须存在且属于同一项目：跨项目的来源不得挂到本项目交付上。
        // 复合外键只能保证「修订存在」，它读不出「项目不同」这件事。
        if let Some(revision_id) = &row.source_revision_id {
            let source_project: Option<String> = self
                .conn
                .query_row(
                    "SELECT s.project_id
                     FROM delivery_source_revisions r
                     JOIN delivery_sources s
                       ON s.company_id = r.company_id AND s.source_id = r.source_id
                     WHERE r.company_id = ?1 AND r.source_revision_id = ?2",
                    params![row.company_id, revision_id],
                    |line| line.get(0),
                )
                .optional()?;
            let Some(source_project) = source_project else {
                return Err(crate::delivery_source::SourceError::SourceRevisionNotFound(
                    revision_id.clone(),
                )
                .into());
            };
            let tracking_project: String = self.conn.query_row(
                "SELECT project_id FROM delivery_tracking
                 WHERE company_id = ?1 AND tracking_id = ?2",
                params![row.company_id, row.tracking_id],
                |line| line.get(0),
            )?;
            if source_project != tracking_project {
                return Err(crate::delivery_source::SourceError::SourceProjectMismatch {
                    source_project,
                    tracking_project,
                }
                .into());
            }
        }
        self.conn.execute(
            "INSERT INTO delivery_observations (
                observation_id, company_id, tracking_id, target_id, kind, source_kind, source_ref,
                artifact_revision, digest, revision, note, actor_id, authorized,
                observed_at, observed_at_ms, recorded_at_ms
             ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, ?15, ?16)",
            params![
                row.observation_id,
                row.company_id,
                row.tracking_id,
                row.target_id,
                row.kind.as_str(),
                row.source_kind,
                row.source_ref,
                row.artifact_revision,
                row.digest,
                row.revision,
                row.note,
                row.actor_id,
                row.authorized as i64,
                row.observed_at,
                row.observed_at_ms,
                row.recorded_at_ms,
            ],
        )?;
        if let Some(content_kind) = row.content_kind {
            self.conn.execute(
                "INSERT INTO delivery_observation_semantics (
                    observation_id, company_id, content_kind, recorded_at_ms
                 ) VALUES (?1, ?2, ?3, ?4)",
                params![
                    row.observation_id,
                    row.company_id,
                    content_kind.as_str(),
                    row.recorded_at_ms,
                ],
            )?;
        }
        if let Some(revision_id) = &row.source_revision_id {
            self.conn.execute(
                "INSERT INTO delivery_observation_sources (
                    observation_id, company_id, source_revision_id, linked_at_ms
                 ) VALUES (?1, ?2, ?3, ?4)",
                params![
                    row.observation_id,
                    row.company_id,
                    revision_id,
                    row.recorded_at_ms,
                ],
            )?;
        }
        Ok(())
    }

    /// 登记一个来源身份（五元组）。**幂等**：五元组已存在时返回已有 ID，
    /// 不覆盖首个确认人——「谁先把这个 ID 认成那个对象」是历史事实。
    ///
    /// `source_id` 只在新建时使用。ID 生成留给导入路径（3.5）：本函数与 3.1 的
    /// 写入原语一致，由调用方给主键，测试因此能确定地引用同一行。
    pub fn register_source(
        &self,
        source_id: &str,
        identity: &crate::delivery_source::SourceIdentity,
        locator: &str,
        confirmed_by: &str,
        now_ms: i64,
    ) -> Result<RegisteredSource, StoreError> {
        use crate::delivery_source::SourceError;
        identity.validate()?;
        if confirmed_by.trim().is_empty() {
            return Err(SourceError::MissingConfirmer.into());
        }
        if let Some(existing) = find_source_id(self.conn, identity)? {
            return Ok(RegisteredSource {
                source_id: existing,
                created: false,
            });
        }
        let result = self.conn.execute(
            "INSERT INTO delivery_sources (
                source_id, company_id, project_id, connection_id, object_type,
                provider_object_id, locator, confirmed_by, confirmed_at_ms, created_at_ms
             ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10)",
            params![
                source_id,
                identity.company_id,
                identity.project_id,
                identity.connection_id,
                identity.object_type,
                identity.provider_object_id,
                locator.trim(),
                confirmed_by,
                now_ms,
                now_ms,
            ],
        );
        match result {
            Ok(_) => Ok(RegisteredSource {
                source_id: source_id.to_string(),
                created: true,
            }),
            // 并发下两次登记同一身份：后到者拿已有行，而不是报一个没人看得懂的唯一约束错误。
            Err(err) if is_unique_violation(&err) => match find_source_id(self.conn, identity)? {
                Some(existing) => Ok(RegisteredSource {
                    source_id: existing,
                    created: false,
                }),
                None => Err(err.into()),
            },
            Err(err) => Err(err.into()),
        }
    }

    /// 提交一个来源候选。**幂等**：同一作用域下同一 `locator` 的待确认候选只留一条。
    ///
    /// 候选不是身份：它没有稳定 ID。重复提交同一 URL 应当得到同一条待办，
    /// 而不是四条等着同一个人点四次。
    pub fn propose_source_candidate(
        &self,
        candidate_id: &str,
        proposal: &crate::delivery_source::CandidateProposal,
        proposed_by: &str,
        now_ms: i64,
    ) -> Result<ProposedCandidate, StoreError> {
        use crate::delivery_source::SourceError;
        if proposal.locator.trim().is_empty() {
            return Err(SourceError::EmptyLocator.into());
        }
        if proposed_by.trim().is_empty() {
            return Err(SourceError::MissingProposer.into());
        }
        let lookup = |conn: &rusqlite::Connection| -> rusqlite::Result<Option<String>> {
            conn.query_row(
                "SELECT candidate_id FROM delivery_source_candidates
                 WHERE company_id = ?1 AND project_id = ?2 AND connection_id = ?3
                   AND locator = ?4 AND state = 'pending'",
                params![
                    proposal.company_id,
                    proposal.project_id,
                    proposal.connection_id,
                    proposal.locator.trim(),
                ],
                |row| row.get(0),
            )
            .optional()
        };
        if let Some(existing) = lookup(self.conn)? {
            return Ok(ProposedCandidate {
                candidate_id: existing,
                created: false,
            });
        }
        let result = self.conn.execute(
            "INSERT INTO delivery_source_candidates (
                candidate_id, company_id, project_id, connection_id, object_type,
                locator, proposed_by, proposed_at_ms, state
             ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, 'pending')",
            params![
                candidate_id,
                proposal.company_id,
                proposal.project_id,
                proposal.connection_id,
                proposal.object_type,
                proposal.locator.trim(),
                proposed_by,
                now_ms,
            ],
        );
        match result {
            Ok(_) => Ok(ProposedCandidate {
                candidate_id: candidate_id.to_string(),
                created: true,
            }),
            Err(err) if is_unique_violation(&err) => match lookup(self.conn)? {
                Some(id) => Ok(ProposedCandidate {
                    candidate_id: id,
                    created: false,
                }),
                None => Err(err.into()),
            },
            Err(err) => Err(err.into()),
        }
    }

    /// 确认候选：候选 → 身份，两个写入必须同生共死。
    ///
    /// 用 `SAVEPOINT` 包住，不是多余：调用方（导入路径）在自己的事务里，若这里
    /// 「身份登记成功、候选状态没改成」却返回失败，调用方很容易照样提交，
    /// 于是同一个定位会留下两条待确认候选。函数自己保证原子性。
    pub fn confirm_source_candidate(
        &self,
        company_id: &str,
        candidate_id: &str,
        source_id: &str,
        identity: &crate::delivery_source::SourceIdentity,
        decided_by: &str,
        now_ms: i64,
    ) -> Result<ConfirmedCandidate, StoreError> {
        use crate::delivery_source::{CandidateState, SourceError, decide, ensure_scope_matches};
        self.conn
            .execute_batch("SAVEPOINT confirm_source_candidate")?;
        let outcome = (|| -> Result<ConfirmedCandidate, StoreError> {
            let candidate = self
                .conn
                .query_row(
                    &format!(
                        "{SOURCE_CANDIDATE_SELECT} WHERE company_id = ?1 AND candidate_id = ?2"
                    ),
                    params![company_id, candidate_id],
                    map_source_candidate_row,
                )
                .optional()?
                .ok_or_else(|| SourceError::CandidateNotFound(candidate_id.to_string()))?;
            decide(candidate.state)?;
            ensure_scope_matches(&candidate, identity)?;
            if decided_by.trim().is_empty() {
                return Err(SourceError::MissingConfirmer.into());
            }
            let registered =
                self.register_source(source_id, identity, &candidate.locator, decided_by, now_ms)?;
            let changed = self.conn.execute(
                "UPDATE delivery_source_candidates
                 SET state = 'confirmed', resolved_source_id = ?1,
                     decided_by = ?2, decided_at_ms = ?3
                 WHERE company_id = ?4 AND candidate_id = ?5 AND state = 'pending'",
                params![
                    registered.source_id,
                    decided_by,
                    now_ms,
                    company_id,
                    candidate_id,
                ],
            )?;
            if changed != 1 {
                // 并发下另一个人先确认了：本次注册的身份随之回滚（savepoint），
                // 报告「已裁决」而不是留下一个没人引用的身份。
                return Err(SourceError::CandidateAlreadyDecided(
                    CandidateState::Confirmed.as_str().to_string(),
                )
                .into());
            }
            Ok(ConfirmedCandidate {
                candidate_id: candidate_id.to_string(),
                source_id: registered.source_id,
                source_created: registered.created,
            })
        })();
        match outcome {
            Ok(value) => {
                self.conn
                    .execute_batch("RELEASE confirm_source_candidate")?;
                Ok(value)
            }
            Err(err) => {
                let _ = self.conn.execute_batch(
                    "ROLLBACK TO confirm_source_candidate; RELEASE confirm_source_candidate",
                );
                Err(err)
            }
        }
    }

    /// 追加一条来源修订。**幂等**：内容指纹相同的事件返回已有修订。
    ///
    /// 指纹必须与 `(version, digest)` 重算结果一致——让调用方自己编指纹，
    /// 幂等键就成了「调用方承诺」，重复上报只要换个指纹就能插进来。
    pub fn append_source_revision(
        &self,
        revision: &crate::delivery_source::SourceRevisionRow,
    ) -> Result<AppendedRevision, StoreError> {
        use crate::delivery_source::{SourceError, revision_fingerprint};
        let derived = revision_fingerprint(&revision.version, &revision.digest)?;
        if derived != revision.content_fingerprint {
            return Err(SourceError::FingerprintMismatch {
                declared: revision.content_fingerprint.clone(),
                derived,
            }
            .into());
        }
        let exists: i64 = self.conn.query_row(
            "SELECT COUNT(*) FROM delivery_sources WHERE company_id = ?1 AND source_id = ?2",
            params![revision.company_id, revision.source_id],
            |row| row.get(0),
        )?;
        if exists == 0 {
            return Err(SourceError::SourceNotFound(revision.source_id.clone()).into());
        }
        let lookup = |conn: &rusqlite::Connection| -> rusqlite::Result<Option<String>> {
            conn.query_row(
                "SELECT source_revision_id FROM delivery_source_revisions
                 WHERE company_id = ?1 AND source_id = ?2 AND content_fingerprint = ?3",
                params![
                    revision.company_id,
                    revision.source_id,
                    revision.content_fingerprint,
                ],
                |row| row.get(0),
            )
            .optional()
        };
        if let Some(existing) = lookup(self.conn)? {
            return Ok(AppendedRevision {
                source_revision_id: existing,
                created: false,
            });
        }
        let result = self.conn.execute(
            "INSERT INTO delivery_source_revisions (
                source_revision_id, company_id, source_id, version, digest,
                content_fingerprint, actor_id, observed_at, observed_at_ms, recorded_at_ms
             ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10)",
            params![
                revision.source_revision_id,
                revision.company_id,
                revision.source_id,
                revision.version,
                revision.digest,
                revision.content_fingerprint,
                revision.actor_id,
                revision.observed_at,
                revision.observed_at_ms,
                revision.recorded_at_ms,
            ],
        );
        match result {
            Ok(_) => Ok(AppendedRevision {
                source_revision_id: revision.source_revision_id.clone(),
                created: true,
            }),
            Err(err) if is_unique_violation(&err) => match lookup(self.conn)? {
                Some(id) => Ok(AppendedRevision {
                    source_revision_id: id,
                    created: false,
                }),
                None => Err(err.into()),
            },
            Err(err) => Err(err.into()),
        }
    }

    /// 把来源身份挂到一条跟踪项上（§11「来源关系」）。
    ///
    /// 三条语义，逐条都有测试：
    /// - 已经挂着**同一条** → `created=false`，不重复写。重复导入走的就是这条。
    /// - 已经挂着**另一条** → `SourceAlreadyLinked`。不偷偷改挂：改挂是悄悄挪走一条
    ///   已经承诺出去的交付，而且会让「重复导入返回已有关系」失去唯一对象可返回。
    /// - 跨项目 → `SourceProjectMismatch`。复合外键只保证两边存在，读不出「项目不同」。
    pub fn link_delivery_tracking_source(
        &self,
        company_id: &str,
        source_id: &str,
        tracking_id: &str,
        linked_by: &str,
        now_ms: i64,
    ) -> Result<LinkedSource, StoreError> {
        if linked_by.trim().is_empty() {
            return Err(SourceError::MissingLinker.into());
        }
        let source_project: Option<String> = self
            .conn
            .query_row(
                "SELECT project_id FROM delivery_sources WHERE company_id = ?1 AND source_id = ?2",
                params![company_id, source_id],
                |row| row.get(0),
            )
            .optional()?;
        let Some(source_project) = source_project else {
            return Err(SourceError::SourceNotFound(source_id.to_string()).into());
        };
        let tracking_project: Option<String> = self
            .conn
            .query_row(
                "SELECT project_id FROM delivery_tracking WHERE company_id = ?1 AND tracking_id = ?2",
                params![company_id, tracking_id],
                |row| row.get(0),
            )
            .optional()?;
        let Some(tracking_project) = tracking_project else {
            return Err(DeliveryError::TrackingNotFound(tracking_id.to_string()).into());
        };
        if source_project != tracking_project {
            return Err(SourceError::SourceProjectMismatch {
                source_project,
                tracking_project,
            }
            .into());
        }
        if let Some(existing) = lookup_tracking_for_source(self.conn, company_id, source_id)? {
            if existing == tracking_id {
                return Ok(LinkedSource {
                    tracking_id: existing,
                    created: false,
                });
            }
            return Err(SourceError::SourceAlreadyLinked {
                source_id: source_id.to_string(),
                tracking_id: tracking_id.to_string(),
                linked_tracking_id: existing,
            }
            .into());
        }
        let result = self.conn.execute(
            "INSERT INTO delivery_tracking_sources (
                company_id, source_id, tracking_id, linked_by, linked_at_ms
             ) VALUES (?1, ?2, ?3, ?4, ?5)",
            params![company_id, source_id, tracking_id, linked_by, now_ms],
        );
        match result {
            Ok(_) => Ok(LinkedSource {
                tracking_id: tracking_id.to_string(),
                created: true,
            }),
            // 并发下另一个写入者刚挂上：后到者拿已有关系，不报一个读不懂的唯一约束错误。
            Err(err) if is_unique_violation(&err) => {
                match lookup_tracking_for_source(self.conn, company_id, source_id)? {
                    Some(existing) if existing == tracking_id => Ok(LinkedSource {
                        tracking_id: existing,
                        created: false,
                    }),
                    Some(existing) => Err(SourceError::SourceAlreadyLinked {
                        source_id: source_id.to_string(),
                        tracking_id: tracking_id.to_string(),
                        linked_tracking_id: existing,
                    }
                    .into()),
                    None => Err(err.into()),
                }
            }
            Err(err) => Err(err.into()),
        }
    }

    /// 导入一次外部来源：**两种去重在这里分工**（§11 / design D2）。
    ///
    /// 1. 先读回执（幂等键，管命令重放）：有回执 → 同命令同载荷就原样返回首次结果，
    ///    换命令或换载荷就报冲突。整段**不进入写入路径**。
    /// 2. 没有回执 → 解析来源。成为身份时登记五元组并挂来源关系；已有关系就复用它。
    ///    只有定位时进候选，**不建跟踪项**——候选没有稳定身份，支撑不了覆盖结论。
    /// 3. 最后写回执。整段包在 `SAVEPOINT` 里：任何一步失败都不留下「这个键已执行」。
    ///
    /// 为什么回执与业务写入必须同事务：先写回执再干活，失败后重试会撞上自己伪造的
    /// 冲突；先干活再写回执而不回滚，重试会重放出一个从未发生的成功。两种都错。
    pub fn import_delivery_source(
        &self,
        command: &ImportSourceCommand,
        now_ms: i64,
    ) -> Result<ImportOutcome, StoreError> {
        if command.company_id.trim().is_empty() {
            return Err(IdempotencyError::EmptyCompanyId.into());
        }
        let key = crate::delivery_idempotency::validate_key(&command.idempotency_key)?;
        // 指纹的字段值可能是一段摘要（目标集合），所以先取 owned 再借出切片——
        // 与 `append_delivery_link` 同款；直接把 `&str` 交出去就表达不了「拼出来的值」。
        let fields = command.payload_fields();
        let borrowed: Vec<(&str, &str)> = fields
            .iter()
            .map(|(name, value)| (*name, value.as_str()))
            .collect();
        let fingerprint = crate::delivery_idempotency::payload_fingerprint(&borrowed)?;

        // 重放判定在读回执这一步就结束：命中的命令不再碰任何业务表。
        let existing = find_receipt(self.conn, &command.company_id, key)?;
        if let Replay::Replayed(receipt) = classify(existing, COMMAND_IMPORT_SOURCE, &fingerprint)?
        {
            return ImportOutcome::replayed_from(&receipt.result_detail).map_err(|detail| {
                IdempotencyError::UnreadableReceipt {
                    key: key.to_string(),
                    detail,
                }
                .into()
            });
        }

        self.conn
            .execute_batch("SAVEPOINT import_delivery_source")?;
        let outcome = (|| -> Result<ImportOutcome, StoreError> {
            let mut imported = match crate::delivery_source::resolve(
                &command.company_id,
                &command.project_id,
                &command.connection_id,
                command.object_type.as_deref(),
                command.provider_object_id.as_deref(),
                &command.locator,
            )? {
                SourceResolution::Identity(identity) => {
                    self.import_identity(command, &identity, now_ms)?
                }
                SourceResolution::Candidate(proposal) => {
                    let proposed = self.propose_source_candidate(
                        &command.new_candidate_id,
                        &proposal,
                        &command.imported_by,
                        now_ms,
                    )?;
                    ImportOutcome::candidate(proposed.candidate_id, proposed.created)
                }
            };
            // 导入声明了内容摘要，就顺带登记一条来源修订。为什么在这里而不在接口层：
            // 修订必须与导入同事务（`git_source::persist` 就是这么做的），否则导入成功
            // 而修订失败会留下一个「有身份、没依据」的来源，后面的部署观察必被拒。
            //
            // 修订 ID 由 `(公司, 来源, 内容指纹)` 派生（`delivery_source::source_revision_id`），
            // **不是摘要本身**：修订属于某一条来源，同一份内容挂在两条来源上必须是两行；
            // 拿摘要当 ID，第二条会撞主键，整条导入失败（这条边界曾真实存在）。
            // 观察端点因此改成拿「来源 + 摘要」**回查**
            // （`TrackingWrite::source_revision_id_for_digest`），不再拿摘要去撞 ID。
            // 版本留空：导入只知道「内容是什么」，不知道「哪个版本」；拿摘要或对象 ID
            // 冒充版本会让 `digest_conflict`（同一版本两个摘要）永远判不出来。
            //
            // 追加本身幂等：同一 (版本, 摘要) 重复导入落回已有行，不会多出第二条。
            let mut registered_revision = None;
            if let (Some(revision), Some(source_id)) =
                (&command.source_revision, &imported.source_id)
            {
                let (observed_at, observed_at_ms) = match revision
                    .observed_at
                    .as_deref()
                    .map(str::trim)
                    .filter(|value| !value.is_empty())
                {
                    Some(raw) => crate::delivery_observation::parse_observed_at(raw)?,
                    // 没给来源观察时刻就用导入时刻：导入者确实是在此刻看到这份内容的。
                    // 这不是「从落库时间反推业务时间」，而是观察本来就发生在此刻。
                    None => (crate::conformance_report::utc_stamp(now_ms), now_ms),
                };
                let fingerprint =
                    crate::delivery_source::revision_fingerprint("", &revision.digest)?;
                let revision_id = crate::delivery_source::source_revision_id(
                    &command.company_id,
                    source_id,
                    &fingerprint,
                );
                let appended =
                    self.append_source_revision(&crate::delivery_source::SourceRevisionRow {
                        source_revision_id: revision_id,
                        company_id: command.company_id.clone(),
                        source_id: source_id.clone(),
                        version: String::new(),
                        digest: revision.digest.clone(),
                        content_fingerprint: fingerprint,
                        actor_id: command.imported_by.clone(),
                        observed_at,
                        observed_at_ms,
                        recorded_at_ms: now_ms,
                    })?;
                registered_revision = Some(appended.source_revision_id);
            }
            // 回执要能说出「这次登记的是哪一行修订」：观察那一步收的就是这个 ID，
            // 而调用方手里只有摘要。重放命中回执时也原样返回它。
            imported.source_revision_id = registered_revision;
            let detail = serde_json::to_string(&imported).map_err(|err| {
                IdempotencyError::ResultNotRecordable(format!("结果体无法编码为 JSON：{err}"))
            })?;
            let result_kind = if imported.candidate_id.is_some() {
                ResultKind::Candidate
            } else {
                ResultKind::Tracking
            };
            let result_id = imported
                .candidate_id
                .as_deref()
                .or(imported.tracking_id.as_deref())
                .unwrap_or_default();
            // 审计与业务写入同事务（SAVEPOINT 内）：先写回执会伪造冲突，先写审计而业务失败
            // 会留下一条「登记过」的假记录。两条路都由同一个 savepoint 兜住。
            //
            // correlation_id 取命令给的链路标识，不用幂等键：键是调用方自编的字符串，
            // 可能含 `secret` 之类形态，会让脱敏闸门拒掉整条导入。
            // 重放命中回执时不会走到这里（重放没有产生任何事实，不该再记一条）。
            let evidence = if imported.candidate_id.is_some() {
                "source_candidate"
            } else {
                "source_identity"
            };
            let event = crate::audit_log::AuditEvent::for_write(
                command.company_id.as_str(),
                command.correlation_id.as_str(),
                crate::domain::DomainId::new(command.imported_by.as_str()),
                AuditAction::ImportSource,
                crate::domain::Scope {
                    company_id: crate::domain::DomainId::new(command.company_id.as_str()),
                    project_id: Some(crate::domain::DomainId::new(command.project_id.as_str())),
                    issue_id: None,
                },
                evidence,
                command.decided_at.as_str(),
            )
            .map_err(StoreError::Audit)?;
            self.append_audit_event(&event, now_ms)?;
            self.conn.execute(
                "INSERT INTO delivery_command_receipts (
                    company_id, idempotency_key, command, payload_fingerprint,
                    result_kind, result_id, result_detail, recorded_at_ms
                 ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)",
                params![
                    command.company_id,
                    key,
                    COMMAND_IMPORT_SOURCE,
                    fingerprint,
                    result_kind.as_str(),
                    result_id,
                    detail,
                    now_ms,
                ],
            )?;
            Ok(imported)
        })();
        match outcome {
            Ok(value) => {
                self.conn.execute_batch("RELEASE import_delivery_source")?;
                Ok(value)
            }
            Err(err) => {
                let _ = self.conn.execute_batch(
                    "ROLLBACK TO import_delivery_source; RELEASE import_delivery_source",
                );
                Err(err)
            }
        }
    }

    /// 导入的身份分支：登记身份 → 找到或建跟踪项 → 挂关系。
    ///
    /// 三种情形，返回值只差 `created_*`：
    /// - 身份已承载跟踪项 → 复用它（**重复导入返回已有关系**，不建第二个跟踪项）；
    /// - 身份没有关系，但 `new_tracking_id` 已存在 → 挂到它上面（导入到指定跟踪项）；
    /// - 都不存在 → 建跟踪项再挂。
    fn import_identity(
        &self,
        command: &ImportSourceCommand,
        identity: &SourceIdentity,
        now_ms: i64,
    ) -> Result<ImportOutcome, StoreError> {
        let registered = self.register_source(
            &command.new_source_id,
            identity,
            &command.locator,
            &command.imported_by,
            now_ms,
        )?;
        let (tracking_id, created_tracking) = match lookup_tracking_for_source(
            self.conn,
            &command.company_id,
            &registered.source_id,
        )? {
            Some(existing) => (existing, false),
            None => {
                let exists: i64 = self.conn.query_row(
                    "SELECT COUNT(*) FROM delivery_tracking
                         WHERE company_id = ?1 AND tracking_id = ?2",
                    params![command.company_id, command.new_tracking_id],
                    |row| row.get(0),
                )?;
                if exists > 0 {
                    (command.new_tracking_id.clone(), false)
                } else {
                    self.insert_delivery_tracking(&TrackingRow {
                        tracking_id: command.new_tracking_id.clone(),
                        company_id: command.company_id.clone(),
                        project_id: command.project_id.clone(),
                        title: command.title.clone(),
                        requirement: command.requirement.clone(),
                        owner_id: command.owner_id.clone(),
                        state: crate::delivery_tracking::TrackingState::Open,
                        // 外部导入不伪造内部运行（D3）。
                        issue_uid: None,
                        run_uid: None,
                        attempt_id: None,
                        resource_version: 1,
                        created_at_ms: now_ms,
                        updated_at_ms: now_ms,
                    })?;
                    (command.new_tracking_id.clone(), true)
                }
            }
        };
        let linked = self.link_delivery_tracking_source(
            &command.company_id,
            &registered.source_id,
            &tracking_id,
            &command.imported_by,
            now_ms,
        )?;
        // 目标在**确定落到哪一条跟踪项之后**才归一：目标 ID 的身份四段里有一段就是它，
        // 而这一条可能是复用的已有项，不一定是命令里那个新生成的 ID。
        // 反过来先归一就会在「身份已存在」的情形下算出另一组 ID，建成两张同义的行。
        let targets = crate::delivery_link::normalize_targets(
            &command.company_id,
            &linked.tracking_id,
            &command.targets,
        )?;
        let mut created_targets = Vec::new();
        for target in &targets {
            if self.ensure_delivery_target(
                &command.company_id,
                &linked.tracking_id,
                target,
                // 导入是「这个来源对谁交付什么」的一次登记，验收条件就该落在它建出的目标上。
                // 空串是「明确没给」，不是「没这一项」——判定据此停在待核实，是对的。
                Some(command.requirement.as_str()),
                now_ms,
            )? {
                created_targets.push(target.target_id.clone());
            }
        }
        // 复用已有跟踪项又新挂了目标：这一版的内容变了，版本必须前进。
        // 不推进的话，按旧版本读的客户端看不见新目标，重启一次也发现不了。
        // 新建跟踪项时不必推进：版本 1 从落库那一刻就包含这些目标。
        if !created_targets.is_empty() && !created_tracking {
            let (current, _, _) =
                self.delivery_tracking_gate(&command.company_id, &linked.tracking_id)?;
            self.bump_delivery_version(&command.company_id, &linked.tracking_id, current, now_ms)?;
        }
        Ok(ImportOutcome::tracked(
            linked.tracking_id,
            registered.source_id,
            created_tracking,
            registered.created,
            created_targets,
        ))
    }

    /// 读跟踪项的写入闸门：当前版本与状态。
    ///
    /// 单独一条查询而不是复用 `delivery_tracking_view`：追加只需要两个标量，
    /// 读全量视图会把目标、观察、验证结论都算一遍，而那些值在读到时可能已经变了。
    /// 读跟踪项的版本、状态与所属项目。
    ///
    /// 三项一起取而不是分两次查：它们必须来自同一行，分两次读会在并发改动后拼出
    /// 「版本属于第一次、项目属于第二次」的结果。
    fn delivery_tracking_gate(
        &self,
        company_id: &str,
        tracking_id: &str,
    ) -> Result<(i64, TrackingState, String), StoreError> {
        let row = self
            .conn
            .query_row(
                "SELECT resource_version, state, project_id FROM delivery_tracking
                 WHERE company_id = ?1 AND tracking_id = ?2",
                params![company_id, tracking_id],
                |row| {
                    Ok((
                        row.get::<_, i64>(0)?,
                        row.get::<_, String>(1)?,
                        row.get::<_, String>(2)?,
                    ))
                },
            )
            .optional()?;
        let Some((version, state, project_id)) = row else {
            return Err(DeliveryError::TrackingNotFound(tracking_id.to_string()).into());
        };
        Ok((version, TrackingState::parse(&state)?, project_id))
    }

    /// 追加一条关联（P8 3.4）：来源或内部工作包，连同要确保存在的客户目标。
    ///
    /// 顺序固定：校验 → 读回执 → 期望版本闸门 → 挂关系 → 补目标 → 有实际新增才推进版本
    /// → 写回执，整段在 `SAVEPOINT` 里。四条语义各有测试：
    ///
    /// 1. **期望版本不一致就什么都不写**。不做「尽力而为」的合并：那次写入是照着
    ///    另一个状态做的决定，合并进去等于替调用方改主意。
    /// 2. **纯重复不推进版本**。关系和目标都已存在时 `appended=false`、版本不动；
    ///    若照样 +1，两个客户端会互相把对方的期望版本判过期，重试变成必冲突——
    ///    「重试不重复建项」就成了空话。
    /// 3. **已关闭的跟踪项不再追加**。与视图同口径：`allowed_actions` 在关闭时本来
    ///    就不给 `link-source`，写入口若还放行，视图与事实就分家了。
    /// 4. **重放返回首次结果，不回今天的版本**。当前版本可能已经更新，客户端拿它去追加
    ///    会得到 409 而不是静默覆盖——那是安全的一侧。
    pub fn append_delivery_link(
        &self,
        command: &AppendLinkCommand,
        now_ms: i64,
    ) -> Result<LinkOutcome, StoreError> {
        use crate::delivery_link::{COMMAND_APPEND_LINK, LinkError, LinkRef};

        command.validate()?;
        let targets = command.normalized_targets()?;
        let key = crate::delivery_idempotency::validate_key(&command.idempotency_key)?;
        let owned = command.payload_fields(&targets);
        let borrowed: Vec<(&str, &str)> = owned
            .iter()
            .map(|(name, value)| (*name, value.as_str()))
            .collect();
        let fingerprint = crate::delivery_idempotency::payload_fingerprint(&borrowed)?;

        if let Replay::Replayed(receipt) = classify(
            find_receipt(self.conn, &command.company_id, key)?,
            COMMAND_APPEND_LINK,
            &fingerprint,
        )? {
            return LinkOutcome::replayed_from(&receipt.result_detail).map_err(|detail| {
                IdempotencyError::UnreadableReceipt {
                    key: key.to_string(),
                    detail,
                }
                .into()
            });
        }

        self.conn.execute_batch("SAVEPOINT append_delivery_link")?;
        let outcome = (|| -> Result<LinkOutcome, StoreError> {
            let (current, state, project_id) =
                self.delivery_tracking_gate(&command.company_id, &command.tracking_id)?;
            if state != TrackingState::Open {
                return Err(LinkError::TrackingClosed(command.tracking_id.clone()).into());
            }
            let current_version =
                u64::try_from(current).map_err(|_| DeliveryError::InvalidVersion(current))?;
            if current_version != command.expected_version {
                return Err(LinkError::VersionConflict {
                    expected: command.expected_version,
                    current: current_version,
                }
                .into());
            }

            let mut appended = false;
            match &command.link {
                LinkRef::Source(source_id) => {
                    let linked = self.link_delivery_tracking_source(
                        &command.company_id,
                        source_id,
                        &command.tracking_id,
                        &command.linked_by,
                        now_ms,
                    )?;
                    appended |= linked.created;
                }
                LinkRef::WorkPackage(revision) => {
                    appended |= self.append_work_package_link(
                        &command.company_id,
                        &command.tracking_id,
                        revision,
                        &command.linked_by,
                        now_ms,
                    )?;
                }
            }
            let mut created_targets = Vec::new();
            for target in &targets {
                if self.ensure_delivery_target(
                    &command.company_id,
                    &command.tracking_id,
                    target,
                    // 追加关联不改验收条件：那是目标的事实，不归一次「挂关系」改写。
                    None,
                    now_ms,
                )? {
                    created_targets.push(target.target_id.clone());
                    appended = true;
                }
            }
            let version = if appended {
                self.bump_delivery_version(
                    &command.company_id,
                    &command.tracking_id,
                    current,
                    now_ms,
                )?
            } else {
                current_version
            };

            let outcome = LinkOutcome {
                tracking_id: command.tracking_id.clone(),
                link_id: command.link_id(),
                appended,
                version,
                created_targets,
                replayed: false,
            };
            let detail = serde_json::to_string(&outcome).map_err(|err| {
                IdempotencyError::ResultNotRecordable(format!("结果体无法编码为 JSON：{err}"))
            })?;
            // 只在真有新增时记审计：`appended=false` 是幂等的空操作（关系已在、目标已在），
            // 记一条「追加了」会让审计回答「谁改了什么」时凭空多出一次改动。
            if appended {
                let evidence = match &command.link {
                    LinkRef::Source(_) => "source_link",
                    LinkRef::WorkPackage(_) => "work_package_link",
                };
                let event = crate::audit_log::AuditEvent::for_write(
                    command.company_id.as_str(),
                    command.correlation_id.as_str(),
                    crate::domain::DomainId::new(command.linked_by.as_str()),
                    AuditAction::AppendLink,
                    crate::domain::Scope {
                        company_id: crate::domain::DomainId::new(command.company_id.as_str()),
                        project_id: Some(crate::domain::DomainId::new(project_id.as_str())),
                        issue_id: None,
                    },
                    evidence,
                    command.decided_at.as_str(),
                )
                .map_err(StoreError::Audit)?;
                self.append_audit_event(&event, now_ms)?;
            }
            // 结果种类记 `tracking`：关系是跟踪项的属性，回执要回答的是「哪条跟踪项被改了」。
            // 新增第三种种类要重建表（`result_kind` 的 CHECK 不受 ALTER 幂等保护），
            // 而换命令与换载荷已经由 `command` 列分清。
            self.conn.execute(
                "INSERT INTO delivery_command_receipts (
                    company_id, idempotency_key, command, payload_fingerprint,
                    result_kind, result_id, result_detail, recorded_at_ms
                 ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)",
                params![
                    command.company_id,
                    key,
                    COMMAND_APPEND_LINK,
                    fingerprint,
                    ResultKind::Tracking.as_str(),
                    command.tracking_id,
                    detail,
                    now_ms,
                ],
            )?;
            Ok(outcome)
        })();
        match outcome {
            Ok(value) => {
                self.conn.execute_batch("RELEASE append_delivery_link")?;
                Ok(value)
            }
            Err(err) => {
                let _ = self.conn.execute_batch(
                    "ROLLBACK TO append_delivery_link; RELEASE append_delivery_link",
                );
                Err(err)
            }
        }
    }

    /// 登记目标的当前事实（`switch_state` / `population_known`，P8 4.1 的缺口补口）。
    ///
    /// 与紧邻的 `record_delivery_observation` 的区别全是语义决定的：
    ///
    /// 1. **改写而不是追加**。这两列问的是「现在是什么」，不是「发生过什么」（见 `016`
    ///    迁移的列注释）。覆盖判定（`coverage_input`）直接读它们。写成一条观察会让回滚
    ///    时间线里凭空多出一条看着像部署事件的行，也让「已同步」退化成历史而不是现状。
    /// 2. **按身份四段定位**，与观察一致：库里可能已有手工 ID 的目标（用例夹具里就有），
    ///    身份才是「同一个客户目标」的判据。
    /// 3. **不推进跟踪项版本**。版本表达「这次决定基于哪个状态」，而核对现状不是决定；
    ///    照 `append_delivery_link` 的样子 +1 会让并发核对互相把对方判过期。
    /// 4. **同值也是核对**：`updated_at_ms` 前进到本次时刻（它记的是「最近一次核对」，
    ///    不是「最近一次变更」），但 `changed=false`，审计不记一条改动。
    ///
    /// 顺序：校验 → 读回执 → 定位目标 → 比较并写 → 只在真变化时记审计 → 写回执，
    /// 整段在一个 `SAVEPOINT` 里。
    pub fn record_target_facts(
        &self,
        command: &crate::delivery_target_facts::RecordTargetFactsCommand,
        now_ms: i64,
    ) -> Result<crate::delivery_target_facts::RecordTargetFactsOutcome, StoreError> {
        use crate::delivery_target_facts::{COMMAND_RECORD_TARGET_FACTS, RecordTargetFactsOutcome};

        let key = crate::delivery_idempotency::validate_key(&command.idempotency_key)?;
        let owned = command.payload_fields();
        let borrowed: Vec<(&str, &str)> = owned
            .iter()
            .map(|(name, value)| (*name, value.as_str()))
            .collect();
        let fingerprint = crate::delivery_idempotency::payload_fingerprint(&borrowed)?;

        if let Replay::Replayed(receipt) = classify(
            find_receipt(self.conn, &command.company_id, key)?,
            COMMAND_RECORD_TARGET_FACTS,
            &fingerprint,
        )? {
            return RecordTargetFactsOutcome::replayed_from(&receipt.result_detail).map_err(
                |detail| {
                    IdempotencyError::UnreadableReceipt {
                        key: key.to_string(),
                        detail,
                    }
                    .into()
                },
            );
        }

        self.conn.execute_batch("SAVEPOINT record_target_facts")?;
        let outcome = (|| -> Result<RecordTargetFactsOutcome, StoreError> {
            let (_current, _state, project_id) =
                self.delivery_tracking_gate(&command.company_id, &command.tracking_id)?;
            let unit = command.target.deployment_unit.as_deref().unwrap_or("");
            let before: Option<TargetRow> = self
                .conn
                .query_row(
                    &format!(
                        "{TARGET_SELECT}
                         WHERE company_id = ?1 AND tracking_id = ?2 AND customer_id = ?3
                           AND environment = ?4 AND deployment_unit = ?5"
                    ),
                    params![
                        command.company_id,
                        command.tracking_id,
                        command.target.customer_id,
                        command.target.environment,
                        unit
                    ],
                    map_target_row,
                )
                .optional()?;
            let Some(before) = before else {
                return Err(DeliveryError::TargetNotFound {
                    tracking_id: command.tracking_id.clone(),
                    // 库里没有这一行，但派生 ID 能让操作者看出「你说的是哪个目标」。
                    target_id: crate::delivery_link::target_id(
                        &command.company_id,
                        &command.tracking_id,
                        &command.target,
                    ),
                }
                .into());
            };
            let changed = before.switch_state != command.switch_state
                || before.population_known != command.population_known;
            let target_id = before.target_id.clone();
            self.conn.execute(
                "UPDATE delivery_targets
                    SET switch_state = ?1, population_known = ?2, updated_at_ms = ?3
                  WHERE target_id = ?4",
                params![
                    command.switch_state.as_str(),
                    command.population_known as i64,
                    now_ms,
                    target_id,
                ],
            )?;
            // 只在真变化时记审计：同值核对是幂等的空操作，记一条「改了开关」会让审计
            // 回答「谁改了什么」时凭空多出一次改动。
            if changed {
                let evidence = format!(
                    "{}/{}",
                    command.switch_state.as_str(),
                    if command.population_known {
                        "population-known"
                    } else {
                        "population-unknown"
                    }
                );
                let event = crate::audit_log::AuditEvent::for_write(
                    command.company_id.as_str(),
                    command.correlation_id.as_str(),
                    crate::domain::DomainId::new(command.recorded_by.as_str()),
                    AuditAction::RecordTargetFacts,
                    crate::domain::Scope {
                        company_id: crate::domain::DomainId::new(command.company_id.as_str()),
                        project_id: Some(crate::domain::DomainId::new(project_id.as_str())),
                        issue_id: None,
                    },
                    evidence.as_str(),
                    command.decided_at.as_str(),
                )
                .map_err(StoreError::Audit)?;
                self.append_audit_event(&event, now_ms)?;
            }
            let outcome = RecordTargetFactsOutcome {
                target_id: before.target_id.clone(),
                switch_state: command.switch_state.as_str().to_string(),
                population_known: command.population_known,
                updated_at_ms: now_ms,
                changed,
                replayed: false,
            };
            let detail = serde_json::to_string(&outcome).map_err(|err| {
                IdempotencyError::ResultNotRecordable(format!("结果体无法编码为 JSON：{err}"))
            })?;
            // 结果种类记 `tracking`：这两列是跟踪项下某个目标的属性，回执要回答的是
            // 「哪条跟踪项被改了」。换命令与换载荷由 `command` 列与指纹分清。
            self.conn.execute(
                "INSERT INTO delivery_command_receipts (
                    company_id, idempotency_key, command, payload_fingerprint,
                    result_kind, result_id, result_detail, recorded_at_ms
                 ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)",
                params![
                    command.company_id,
                    key,
                    COMMAND_RECORD_TARGET_FACTS,
                    fingerprint,
                    ResultKind::Tracking.as_str(),
                    command.tracking_id,
                    detail,
                    now_ms,
                ],
            )?;
            Ok(outcome)
        })();
        match outcome {
            Ok(value) => {
                self.conn.execute_batch("RELEASE record_target_facts")?;
                Ok(value)
            }
            Err(err) => {
                let _ = self
                    .conn
                    .execute_batch("ROLLBACK TO record_target_facts; RELEASE record_target_facts");
                Err(err)
            }
        }
    }

    /// 登记一条观察（P8 7.5.3.3）：部署、回滚、人工补证。
    ///
    /// 与 `append_delivery_link` 的三处不同，都是语义决定的，不是风格：
    ///
    /// 1. **不推进版本、不读期望版本**。观察往时间轴上追加，没有「照着某个状态做的
    ///    决定」可被覆盖；两个写入者同时各记一条，两条都该留下。若照 `link` 的样子
    ///    也 +1，并发记录会互相把对方判过期，而事实不该因为撞车被丢掉一条。
    /// 2. **不建目标**。目标不存在就报 `TargetNotInTracking`，让调用方先 `link`。
    ///    凭一条可能打错客户名的观察建客户记录，会把一次笔误变成一份对外承诺。
    /// 3. **已关闭的跟踪项仍接受观察**。与 `link` 相反，因为关闭表达的是「承诺结清」，
    ///    不是「事实停止发生」：离线安装的回执常常在承诺关闭之后才到，而回滚本身就是
    ///    新的观察。「委任到期/撤权后停止新增观察」是 7.3 主动观察的约束，不该由这条
    ///    命令代劳——真到那一步，拦的东西是委任，不是跟踪项状态。
    ///
    /// 顺序：校验 → 读回执 → 定位目标 → 写观察（同 ID 已存在则视为重复上报）→
    /// 只在真写入时记审计 → 写回执，整段在 `SAVEPOINT` 里。
    pub fn record_delivery_observation(
        &self,
        command: &crate::delivery_observation::RecordObservationCommand,
        now_ms: i64,
    ) -> Result<crate::delivery_observation::RecordObservationOutcome, StoreError> {
        use crate::delivery_observation::{COMMAND_RECORD_OBSERVATION, RecordObservationOutcome};

        command.validate()?;
        let key = crate::delivery_idempotency::validate_key(&command.idempotency_key)?;
        let owned = command.payload_fields();
        let borrowed: Vec<(&str, &str)> = owned
            .iter()
            .map(|(name, value)| (*name, value.as_str()))
            .collect();
        let fingerprint = crate::delivery_idempotency::payload_fingerprint(&borrowed)?;

        if let Replay::Replayed(receipt) = classify(
            find_receipt(self.conn, &command.company_id, key)?,
            COMMAND_RECORD_OBSERVATION,
            &fingerprint,
        )? {
            return RecordObservationOutcome::replayed_from(&receipt.result_detail).map_err(
                |detail| {
                    IdempotencyError::UnreadableReceipt {
                        key: key.to_string(),
                        detail,
                    }
                    .into()
                },
            );
        }

        self.conn
            .execute_batch("SAVEPOINT record_delivery_observation")?;
        let outcome = (|| -> Result<RecordObservationOutcome, StoreError> {
            let (current, _state, project_id) =
                self.delivery_tracking_gate(&command.company_id, &command.tracking_id)?;
            // 按**身份四段**定位目标，不按派生 ID：库里可能已有手工 ID 的目标
            // （用例夹具里就有 `t-1`），身份才是「同一个客户目标」的判据。
            let unit = command.target.deployment_unit.as_deref().unwrap_or("");
            let existing: Option<String> = self
                .conn
                .query_row(
                    "SELECT target_id FROM delivery_targets
                     WHERE company_id = ?1 AND tracking_id = ?2 AND customer_id = ?3
                       AND environment = ?4 AND deployment_unit = ?5",
                    params![
                        command.company_id,
                        command.tracking_id,
                        command.target.customer_id,
                        command.target.environment,
                        unit
                    ],
                    |row| row.get(0),
                )
                .optional()?;
            let Some(target_id) = existing else {
                // 错误里给的是**按身份派生的** target_id：库里没有这一行，
                // 但它能让操作者看出「你说的是哪个目标」。
                return Err(DeliveryError::TargetNotInTracking {
                    target_id: crate::delivery_link::target_id(
                        &command.company_id,
                        &command.tracking_id,
                        &command.target,
                    ),
                    tracking_id: command.tracking_id.clone(),
                }
                .into());
            };

            // 委任闸门在写观察之前：到期、超预算、目标不符、主体被撤权都不得留下新证据。
            // 一次性补证（没有 --delegation）不过这一关——规格管的是主动持续观察。
            if let Some(delegation_id) = command.delegation_id.as_deref() {
                verify_delegation_for_observation(
                    self.conn,
                    &command.company_id,
                    delegation_id,
                    &target_id,
                    now_ms,
                )?;
            }

            let row = command.to_row(&target_id, now_ms);
            let recorded = self.insert_observation_if_absent(&row)?;
            if recorded && let Some(delegation_id) = command.delegation_id.as_deref() {
                // 关联只在真写入时建：重复上报不能把同一条观察算进委任预算两次。
                self.conn.execute(
                    "INSERT INTO observation_delegation_links (
                        company_id, delegation_id, observation_id, recorded_at_ms
                     ) VALUES (?1, ?2, ?3, ?4)
                     ON CONFLICT(company_id, delegation_id, observation_id) DO NOTHING",
                    params![
                        command.company_id,
                        delegation_id,
                        row.observation_id,
                        now_ms,
                    ],
                )?;
            }
            let version =
                u64::try_from(current).map_err(|_| DeliveryError::InvalidVersion(current))?;

            // 只在真写入时记审计：同 ID 已存在说明这是一次重复上报，什么都没改。
            // 记一条「登记了观察」会让审计里凭空多出一次事实。
            if recorded {
                let event = crate::audit_log::AuditEvent::for_write(
                    command.company_id.as_str(),
                    command.correlation_id.as_str(),
                    crate::domain::DomainId::new(command.actor_id.as_str()),
                    AuditAction::RecordObservation,
                    crate::domain::Scope {
                        company_id: crate::domain::DomainId::new(command.company_id.as_str()),
                        project_id: Some(crate::domain::DomainId::new(project_id.as_str())),
                        issue_id: None,
                    },
                    command.kind.as_str(),
                    command.decided_at.as_str(),
                )
                .map_err(StoreError::Audit)?;
                self.append_audit_event(&event, now_ms)?;
            }

            // 回滚是「事实撤回」，不是「改答复」：原答复留着，另追加一条更正把它标为失效。
            //
            // 不看 `recorded`：同一条回滚被重报（换了幂等键、观察 ID 相同）时，这次调用
            // 确实没有新事实，但它对应的更正依然存在——回 `None` 会让调用方以为「这条回滚
            // 没有牵连任何答复」。去重靠 `cor-` ID（见 `append_rollback_correction` 判据 3），
            // 重报既不会多写一行，也不会多记一条审计。
            let correction_id =
                if command.kind == crate::delivery_tracking::ObservationKind::Rollback {
                    self.append_rollback_correction(
                        &command.company_id,
                        &command.tracking_id,
                        &project_id,
                        &target_id,
                        &command.actor_id,
                        &command.correlation_id,
                        &command.decided_at,
                        now_ms,
                    )?
                } else {
                    None
                };

            let outcome = RecordObservationOutcome {
                tracking_id: command.tracking_id.clone(),
                target_id: target_id.clone(),
                observation_id: row.observation_id.clone(),
                kind: command.kind.as_str().to_string(),
                source_kind: command.source_kind.to_string(),
                observed_at: command.observed_at.clone(),
                recorded,
                replayed: false,
                authorized: false,
                version,
                correction_id,
            };
            let detail = serde_json::to_string(&outcome).map_err(|err| {
                IdempotencyError::ResultNotRecordable(format!("结果体无法编码为 JSON：{err}"))
            })?;
            // 结果种类记 `tracking`：观察是跟踪项的证据，回执要回答的是「哪条跟踪项被改了」。
            self.conn.execute(
                "INSERT INTO delivery_command_receipts (
                    company_id, idempotency_key, command, payload_fingerprint,
                    result_kind, result_id, result_detail, recorded_at_ms
                 ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)",
                params![
                    command.company_id,
                    key,
                    COMMAND_RECORD_OBSERVATION,
                    fingerprint,
                    ResultKind::Tracking.as_str(),
                    command.tracking_id,
                    detail,
                    now_ms,
                ],
            )?;
            Ok(outcome)
        })();
        match outcome {
            Ok(value) => {
                self.conn
                    .execute_batch("RELEASE record_delivery_observation")?;
                Ok(value)
            }
            Err(err) => {
                let _ = self.conn.execute_batch(
                    "ROLLBACK TO record_delivery_observation; \
                     RELEASE record_delivery_observation",
                );
                Err(err)
            }
        }
    }

    /// 回滚观察到达时，给「可能已外发」的原答复追加一条 withdraw 更正（P8 6.2）。
    ///
    /// 规格的原话是「外部渠道受理后到达回滚事件时，系统 MUST 追加更正」。因此三条判据：
    ///
    /// 1. **只对可能已出站的答复追加**：outbox 行处于 `dispatched` / `confirmed` / `unknown`
    ///    才算「渠道可能已受理」。`prepared` 说明还没出站——出站前重验会把它挡在待重审
    ///    （5.3），这时追加更正等于替一次没发生的送达写更正。
    /// 2. **回滚不是撤回命令**：这里只追加对象，不改原答复正文、原证据引用、原意图状态。
    /// 3. **一条答复只撤回一次**：`cor-` ID 由（公司、跟踪项、原意图、操作、原因、目标）
    ///    派生，同一条意图上的第二次回滚落到同一行，不制造第二条更正。
    ///
    /// 原因用固定文本（不嵌观察 ID）：原因参与 ID 派生，带上观察 ID 会让每次回滚都生成
    /// 一条新更正，把「同一条答复被撤回多次」写成事实。触发它的观察由审计链指出——
    /// 这里的审计与本条观察共用 `correlation_id`。
    #[allow(clippy::too_many_arguments)] // 写入上下文（谁/哪家/哪条链/何时）必须逐个显式给出
    fn append_rollback_correction(
        &self,
        company_id: &str,
        tracking_id: &str,
        project_id: &str,
        target_id: &str,
        actor_id: &str,
        correlation_id: &str,
        decided_at: &str,
        now_ms: i64,
    ) -> Result<Option<String>, StoreError> {
        use crate::delivery_correction::{
            CorrectionOperation, CreateCorrectionCommand, correction_id,
        };

        let previous: Option<String> = self
            .conn
            .query_row(
                "SELECT i.send_intent_id
                 FROM delivery_send_intents i
                 JOIN delivery_drafts d
                   ON d.company_id = i.company_id AND d.draft_id = i.draft_id
                 WHERE i.company_id = ?1 AND d.target_id = ?2
                   AND EXISTS (SELECT 1 FROM outbox_deliveries o
                               WHERE o.company_id = i.company_id
                                 AND o.event_or_command_id = i.send_intent_id
                                 AND o.destination_id = i.target_channel
                                 AND o.status IN ('dispatched', 'confirmed', 'unknown'))
                 ORDER BY i.created_at_ms DESC, i.send_intent_id DESC
                 LIMIT 1",
                params![company_id, target_id],
                |row| row.get(0),
            )
            .optional()?;
        let Some(previous_send_intent_id) = previous else {
            return Ok(None);
        };

        let target = self
            .conn
            .query_row(
                "SELECT customer_id, environment, deployment_unit FROM delivery_targets
                 WHERE company_id = ?1 AND target_id = ?2",
                params![company_id, target_id],
                |row| {
                    Ok(crate::delivery_api::TargetRef {
                        customer_id: row.get(0)?,
                        environment: row.get(1)?,
                        deployment_unit: row.get(2)?,
                    })
                },
            )
            .optional()?
            .ok_or_else(|| DeliveryError::TargetNotInTracking {
                target_id: target_id.to_string(),
                tracking_id: tracking_id.to_string(),
            })?;

        // 手工路径要幂等键，自动路径没有调用方给的键：它靠 `cor-` ID 去重（判据 3），
        // 所以这里不写 `delivery_command_receipts`——回执回答的是「这把键执行过没有」，
        // 而这条更正没有键。写一条假键的回执会让重放语义凭空多出一个入口。
        let command = CreateCorrectionCommand {
            idempotency_key: String::new(),
            company_id: company_id.to_string(),
            tracking_id: tracking_id.to_string(),
            previous_send_intent_id,
            operation: CorrectionOperation::Withdraw,
            reason: "回滚观察到达：原答复所依据的目标事实已撤回".to_string(),
            affected: vec![target],
            replacement_draft_id: String::new(),
            known_downstreams: Vec::new(),
            downstreams_open: true,
            actor_id: actor_id.to_string(),
            correlation_id: correlation_id.to_string(),
            decided_at: decided_at.to_string(),
        };
        let id = correction_id(&command);
        let existing: Option<i64> = self
            .conn
            .query_row(
                "SELECT created_at_ms FROM delivery_corrections
                 WHERE company_id = ?1 AND correction_id = ?2",
                params![company_id, id],
                |row| row.get(0),
            )
            .optional()?;
        if existing.is_some() {
            return Ok(Some(id));
        }

        let affected_json = serde_json::to_string(&vec![target_id]).map_err(|err| {
            IdempotencyError::ResultNotRecordable(format!("目标清单无法编码：{err}"))
        })?;
        self.conn.execute(
            "INSERT INTO delivery_corrections (
                correction_id, company_id, tracking_id, previous_send_intent_id,
                operation, reason, affected_json, coverage, replacement_draft_id,
                created_by, correlation_id, decided_at, created_at_ms
             ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13)",
            params![
                id,
                command.company_id,
                command.tracking_id,
                command.previous_send_intent_id,
                command.operation.as_str(),
                command.reason,
                affected_json,
                // 与手工路径同一条口径：没有渠道登记表时，任何列表都不能证明穷举。
                crate::delivery_correction::derive_coverage(&[], true),
                command.replacement_draft_id,
                command.actor_id,
                command.correlation_id,
                command.decided_at,
                now_ms,
            ],
        )?;
        let event = crate::audit_log::AuditEvent::for_write(
            company_id,
            correlation_id,
            crate::domain::DomainId::new(actor_id),
            AuditAction::CreateCorrection,
            crate::domain::Scope {
                company_id: crate::domain::DomainId::new(company_id),
                project_id: Some(crate::domain::DomainId::new(project_id)),
                issue_id: None,
            },
            format!(
                "{}:{}",
                command.operation.as_str(),
                command.previous_send_intent_id
            )
            .as_str(),
            decided_at,
        )
        .map_err(StoreError::Audit)?;
        self.append_audit_event(&event, now_ms)?;
        Ok(Some(id))
    }

    /// 装配草稿（7.5.3.4）：证据修订取自当前决定性观察，缺口取自事实与人工补充的并集。
    ///
    /// 顺序：校验 → 按事实派生证据/缺口/摘要/ID → 读回执 → 同 ID 已在则只读回 →
    /// 写草稿行 → 只在真写入时记审计 → 写回执，整段在 `SAVEPOINT` 里。
    ///
    /// **这里没有任何出站写入**：没有渠道调用、没有 outbox 行、没有送达状态。
    /// 草稿是「可审的文本 + 引用」，把它发出去是 `send` 的职责（7.5.3.5）。
    pub fn create_delivery_draft(
        &self,
        command: &crate::delivery_draft::CreateDraftCommand,
        now_ms: i64,
    ) -> Result<crate::delivery_draft::CreateDraftOutcome, StoreError> {
        use crate::delivery_draft::{
            COMMAND_CREATE_DRAFT, CreateDraftOutcome, DraftError, draft_id, rule_summary,
        };

        command.validate()?;
        let key = crate::delivery_idempotency::validate_key(&command.idempotency_key)?;

        // 派生必须发生在指纹之前：指纹里带着「依据哪一版证据」，
        // 否则证据变了同一把键还会被当成重放，旧草稿会被当成新草稿返回。
        let (current, state, project_id) =
            self.delivery_tracking_gate(&command.company_id, &command.tracking_id)?;
        if state != TrackingState::Open {
            return Err(DraftError::TrackingClosed(command.tracking_id.clone()).into());
        }
        let view = tracking_view(self.conn, &command.company_id, &command.tracking_id)?
            .ok_or_else(|| DeliveryError::TrackingNotFound(command.tracking_id.clone()))?;
        let unit = command.target.deployment_unit.as_deref().unwrap_or("");
        let target = view
            .targets
            .iter()
            .find(|candidate| {
                candidate.target.customer_id == command.target.customer_id
                    && candidate.target.environment == command.target.environment
                    && candidate.target.deployment_unit.as_str() == unit
            })
            .ok_or_else(|| DeliveryError::TargetNotInTracking {
                target_id: crate::delivery_link::target_id(
                    &command.company_id,
                    &command.tracking_id,
                    &command.target,
                ),
                tracking_id: command.tracking_id.clone(),
            })?;
        let evidence_revision = target
            .evidence_revision
            .as_deref()
            .ok_or(DraftError::NoEvidence)?
            .to_string();

        let mut gaps: Vec<String> = target.gaps.iter().map(|gap| (*gap).to_string()).collect();
        gaps.extend(command.gaps.iter().cloned());
        gaps.sort();
        gaps.dedup();

        let mut resolved = command.clone();
        resolved.evidence_revision = evidence_revision;
        resolved.gaps = gaps;
        let summary = rule_summary(target, &resolved.gaps);
        let id = draft_id(&resolved);
        let owned = resolved.payload_fields();
        let borrowed: Vec<(&str, &str)> = owned
            .iter()
            .map(|(name, value)| (*name, value.as_str()))
            .collect();
        let fingerprint = crate::delivery_idempotency::payload_fingerprint(&borrowed)?;

        if let Replay::Replayed(receipt) = classify(
            find_receipt(self.conn, &command.company_id, key)?,
            COMMAND_CREATE_DRAFT,
            &fingerprint,
        )? {
            return CreateDraftOutcome::replayed_from(&receipt.result_detail).map_err(|detail| {
                IdempotencyError::UnreadableReceipt {
                    key: key.to_string(),
                    detail,
                }
                .into()
            });
        }

        self.conn.execute_batch("SAVEPOINT create_delivery_draft")?;
        let outcome = (|| -> Result<CreateDraftOutcome, StoreError> {
            // 先编码本次内容，再与已存那一版逐字段比：相同就不写，不同则在同一个
            // draft_id 上 revision +1。正文改了却新建一份草稿，会让 send 无从回传
            // 「已审的那一版」（DraftResponse.revision 的语义）。
            let recipients = serde_json::to_string(&resolved.recipients).map_err(|err| {
                IdempotencyError::ResultNotRecordable(format!("收件范围无法编码：{err}"))
            })?;
            let references = serde_json::to_string(&resolved.references).map_err(|err| {
                IdempotencyError::ResultNotRecordable(format!("引用无法编码：{err}"))
            })?;
            let gaps_json = serde_json::to_string(&resolved.gaps).map_err(|err| {
                IdempotencyError::ResultNotRecordable(format!("缺口无法编码：{err}"))
            })?;
            let existing: Option<(i64, i64, String, String, String, String, String)> = self
                .conn
                .query_row(
                    "SELECT revision, created_at_ms, recipients_json, references_json,
                            gaps_json, text, summary
                     FROM delivery_drafts WHERE company_id = ?1 AND draft_id = ?2",
                    params![command.company_id, id],
                    |row| {
                        Ok((
                            row.get(0)?,
                            row.get(1)?,
                            row.get(2)?,
                            row.get(3)?,
                            row.get(4)?,
                            row.get(5)?,
                            row.get(6)?,
                        ))
                    },
                )
                .optional()?;

            let (revision, created_at_ms, recorded) = match existing {
                Some((
                    rev,
                    created,
                    old_recipients,
                    old_references,
                    old_gaps,
                    old_text,
                    old_summary,
                )) if old_recipients == recipients
                    && old_references == references
                    && old_gaps == gaps_json
                    && old_text == resolved.text
                    && old_summary == summary =>
                {
                    (rev, created, false)
                }
                Some((rev, created, ..)) => {
                    let next = rev
                        .checked_add(1)
                        .ok_or(DeliveryError::InvalidVersion(rev))?;
                    self.conn.execute(
                        "UPDATE delivery_drafts SET revision = ?1, recipients_json = ?2,
                            references_json = ?3, gaps_json = ?4, text = ?5, summary = ?6,
                            updated_at_ms = ?7, authored_by = ?8
                         WHERE company_id = ?9 AND draft_id = ?10",
                        params![
                            next,
                            recipients,
                            references,
                            gaps_json,
                            resolved.text,
                            summary,
                            now_ms,
                            resolved.actor_id,
                            command.company_id,
                            id,
                        ],
                    )?;
                    (next, created, true)
                }
                None => {
                    self.conn.execute(
                        "INSERT INTO delivery_drafts (
                            draft_id, company_id, tracking_id, target_id, purpose, status, revision,
                            evidence_revision, recipients_json, references_json, gaps_json,
                            text, summary, authored_by, created_at_ms, updated_at_ms
                         ) VALUES (?1, ?2, ?3, ?4, ?5, 'draft', 1, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?13)",
                        params![
                            id,
                            command.company_id,
                            command.tracking_id,
                            target.target.target_id,
                            resolved.purpose,
                            resolved.evidence_revision,
                            recipients,
                            references,
                            gaps_json,
                            resolved.text,
                            summary,
                            resolved.actor_id,
                            now_ms,
                        ],
                    )?;
                    (1_i64, now_ms, true)
                }
            };

            let version =
                u64::try_from(current).map_err(|_| DeliveryError::InvalidVersion(current))?;
            if recorded {
                let event = crate::audit_log::AuditEvent::for_write(
                    command.company_id.as_str(),
                    command.correlation_id.as_str(),
                    crate::domain::DomainId::new(command.actor_id.as_str()),
                    AuditAction::CreateDraft,
                    crate::domain::Scope {
                        company_id: crate::domain::DomainId::new(command.company_id.as_str()),
                        project_id: Some(crate::domain::DomainId::new(project_id.as_str())),
                        issue_id: None,
                    },
                    format!("{} r{revision}", resolved.purpose).as_str(),
                    command.decided_at.as_str(),
                )
                .map_err(StoreError::Audit)?;
                self.append_audit_event(&event, now_ms)?;
            }

            let outcome = CreateDraftOutcome {
                draft_id: id.clone(),
                tracking_id: command.tracking_id.clone(),
                target_id: target.target.target_id.clone(),
                revision: u64::try_from(revision)
                    .map_err(|_| DeliveryError::InvalidVersion(revision))?,
                evidence_revision: resolved.evidence_revision.clone(),
                status: "draft".to_string(),
                summary: summary.clone(),
                recorded,
                replayed: false,
                version,
                authored_by: resolved.actor_id.clone(),
                created_at: crate::conformance_report::utc_stamp(created_at_ms),
            };
            let detail = serde_json::to_string(&outcome).map_err(|err| {
                IdempotencyError::ResultNotRecordable(format!("结果体无法编码为 JSON：{err}"))
            })?;
            self.conn.execute(
                "INSERT INTO delivery_command_receipts (
                    company_id, idempotency_key, command, payload_fingerprint,
                    result_kind, result_id, result_detail, recorded_at_ms
                 ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)",
                params![
                    command.company_id,
                    key,
                    COMMAND_CREATE_DRAFT,
                    fingerprint,
                    ResultKind::Tracking.as_str(),
                    command.tracking_id,
                    detail,
                    now_ms,
                ],
            )?;
            Ok(outcome)
        })();
        match outcome {
            Ok(value) => {
                self.conn.execute_batch("RELEASE create_delivery_draft")?;
                Ok(value)
            }
            Err(err) => {
                let _ = self.conn.execute_batch(
                    "ROLLBACK TO create_delivery_draft; RELEASE create_delivery_draft",
                );
                Err(err)
            }
        }
    }

    /// 观察行已存在则返回 `false`（重复上报），否则写入并返回 `true`。
    ///
    /// 写入仍走 3.1 的原语 `append_delivery_observation`：人工补证的空备注、目标归属、
    /// 来源跨项目这三条校验在那一处，入口不重写一遍——多一份规则就多一处会漂移的地方。
    fn insert_observation_if_absent(&self, row: &ObservationRow) -> Result<bool, StoreError> {
        let exists: i64 = self.conn.query_row(
            "SELECT COUNT(*) FROM delivery_observations
             WHERE company_id = ?1 AND observation_id = ?2",
            params![row.company_id, row.observation_id],
            |line| line.get(0),
        )?;
        if exists > 0 {
            return Ok(false);
        }
        match self.append_delivery_observation(row) {
            Ok(()) => Ok(true),
            // 并发下另一写入者刚插入同一行：按已有处理，不把唯一约束错误抛给调用方。
            Err(StoreError::Sql(err)) if is_unique_violation(&err) => Ok(false),
            Err(err) => Err(err),
        }
    }

    /// 推进跟踪项版本。带上 `resource_version = 当前值` 的条件：
    /// 读与写之间若有别的写入，这里会写 0 行，按版本冲突报出去而不是覆盖。
    fn bump_delivery_version(
        &self,
        company_id: &str,
        tracking_id: &str,
        current: i64,
        now_ms: i64,
    ) -> Result<u64, StoreError> {
        use crate::delivery_link::LinkError;

        let changed = self.conn.execute(
            "UPDATE delivery_tracking
             SET resource_version = resource_version + 1, updated_at_ms = ?3
             WHERE company_id = ?1 AND tracking_id = ?2 AND resource_version = ?4",
            params![company_id, tracking_id, now_ms, current],
        )?;
        if changed != 1 {
            let (latest, _, _) = self.delivery_tracking_gate(company_id, tracking_id)?;
            return Err(LinkError::VersionConflict {
                expected: u64::try_from(current)
                    .map_err(|_| DeliveryError::InvalidVersion(current))?,
                current: u64::try_from(latest)
                    .map_err(|_| DeliveryError::InvalidVersion(latest))?,
            }
            .into());
        }
        u64::try_from(current + 1).map_err(|_| DeliveryError::InvalidVersion(current + 1).into())
    }

    /// 确保一个客户目标存在。已存在返回 `false`，且**不改它的验收条件与开关**：
    /// 那是事实，不归一次关联改写。新建返回 `true`。
    ///
    /// 新建目标的开关与人群记为未知：没有证据就没有事实，不默认「已同步」。
    ///
    /// `acceptance` 只对**新建**生效：`None` 是「这条路径没有关于验收条件的事实」
    /// （`links` 追加关联就属于这一类），`Some(文本)` 是「调用方这次明确给了」。
    /// 已有目标的验收条件一律不动——后一次导入不该悄悄覆盖前一次定下的条款。
    fn ensure_delivery_target(
        &self,
        company_id: &str,
        tracking_id: &str,
        target: &NormalizedTarget,
        acceptance: Option<&str>,
        now_ms: i64,
    ) -> Result<bool, StoreError> {
        let existing: Option<String> = self
            .conn
            .query_row(
                "SELECT target_id FROM delivery_targets
                 WHERE company_id = ?1 AND tracking_id = ?2 AND customer_id = ?3
                   AND environment = ?4 AND deployment_unit = ?5",
                params![
                    company_id,
                    tracking_id,
                    target.customer_id,
                    target.environment,
                    target.deployment_unit
                ],
                |row| row.get(0),
            )
            .optional()?;
        if existing.is_some() {
            return Ok(false);
        }
        let inserted = self.conn.execute(
            "INSERT INTO delivery_targets (
                target_id, company_id, tracking_id, customer_id, environment, deployment_unit,
                acceptance, switch_state, population_known, created_at_ms, updated_at_ms
             ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, 'unknown', 0, ?8, ?9)",
            params![
                target.target_id,
                company_id,
                tracking_id,
                target.customer_id,
                target.environment,
                target.deployment_unit,
                acceptance.unwrap_or(""),
                now_ms,
                now_ms,
            ],
        );
        match inserted {
            Ok(_) => Ok(true),
            // 并发下另一个写入者刚建成同一目标：按已有处理，不报读不懂的唯一约束错误。
            Err(err) if is_unique_violation(&err) => Ok(false),
            Err(err) => Err(err.into()),
        }
    }

    /// 追加内部工作包关联。同一修订重复提交返回 `false`，不新增也不报错。
    fn append_work_package_link(
        &self,
        company_id: &str,
        tracking_id: &str,
        work_package_revision: &str,
        linked_by: &str,
        now_ms: i64,
    ) -> Result<bool, StoreError> {
        let inserted = self.conn.execute(
            "INSERT INTO delivery_tracking_work_packages (
                company_id, tracking_id, work_package_revision, linked_by, linked_at_ms
             ) VALUES (?1, ?2, ?3, ?4, ?5)",
            params![
                company_id,
                tracking_id,
                work_package_revision,
                linked_by,
                now_ms
            ],
        );
        match inserted {
            Ok(_) => Ok(true),
            Err(err) if is_unique_violation(&err) => Ok(false),
            Err(err) => Err(err.into()),
        }
    }
}

// ---------------------------------------------------------------------------
// 发送（P8 7.5.3.5）：受理点登记意图、出站前重验、回包未知先对账
// ---------------------------------------------------------------------------
//
// 三个方法刻意都落在 `UnitOfWork` 上：授权变化、证据变化、意图状态和 outbox 行
// 必须在同一条事务里落地。拆成「先写意图再检查」会让被拒的发送留下待发意图，
// 那正是规格禁止的「先入队再撤回」。

impl<'a> UnitOfWork<'a> {
    /// 把草稿与（已入队时的）意图转待重审，并留一条审计。不可静默丢弃。
    #[allow(clippy::too_many_arguments)] // 状态变更需要的审计上下文必须同事务传入
    fn mark_send_blocked(
        &self,
        company_id: &str,
        _tracking_id: &str,
        project_id: &str,
        draft_id: &str,
        intent_id: Option<&str>,
        actor_id: &str,
        correlation_id: &str,
        decided_at: &str,
        reason: &str,
        now_ms: i64,
    ) -> Result<(), StoreError> {
        self.conn.execute_batch("SAVEPOINT block_delivery_send")?;
        let done = (|| -> Result<(), StoreError> {
            self.conn.execute(
                "UPDATE delivery_drafts SET status = 'pending-review', updated_at_ms = ?3
                 WHERE company_id = ?1 AND draft_id = ?2",
                params![company_id, draft_id, now_ms],
            )?;
            if let Some(id) = intent_id {
                self.conn.execute(
                    "UPDATE delivery_send_intents
                        SET status = 'pending-review', block_reason = ?3, updated_at_ms = ?4
                     WHERE company_id = ?1 AND send_intent_id = ?2",
                    params![company_id, id, reason, now_ms],
                )?;
            }
            let event = crate::audit_log::AuditEvent::for_write(
                company_id,
                correlation_id,
                crate::domain::DomainId::new(actor_id),
                AuditAction::BlockSend,
                crate::domain::Scope {
                    company_id: crate::domain::DomainId::new(company_id),
                    project_id: Some(crate::domain::DomainId::new(project_id)),
                    issue_id: None,
                },
                reason,
                decided_at,
            )
            .map_err(StoreError::Audit)?;
            self.append_audit_event(&event, now_ms)?;
            Ok(())
        })();
        match done {
            Ok(()) => {
                self.conn.execute_batch("RELEASE block_delivery_send")?;
                Ok(())
            }
            Err(err) => {
                let _ = self
                    .conn
                    .execute_batch("ROLLBACK TO block_delivery_send; RELEASE block_delivery_send");
                Err(err)
            }
        }
    }

    /// 取当前事实下这条草稿所依据的证据修订。目标不在跟踪项里是数据错误，
    /// 不是「证据过期」——两者混为一谈会把挂错目标的草稿包装成证据变化。
    fn current_evidence_for_draft(
        &self,
        company_id: &str,
        tracking_id: &str,
        draft_target_id: &str,
    ) -> Result<String, StoreError> {
        let view = tracking_view(self.conn, company_id, tracking_id)?
            .ok_or_else(|| DeliveryError::TrackingNotFound(tracking_id.to_string()))?;
        let target = view
            .targets
            .iter()
            .find(|candidate| candidate.target.target_id == draft_target_id)
            .ok_or_else(|| DeliveryError::TargetNotInTracking {
                target_id: draft_target_id.to_string(),
                tracking_id: tracking_id.to_string(),
            })?;
        Ok(target.evidence_revision.clone().unwrap_or_default())
    }

    /// 发送命令的受理点：重验 → 登记 outbox 意图。**没有渠道调用**。
    ///
    /// 授权需求是 `Release`（发布操作人），不是 `Membership`：发送有对外后果。
    /// 受理前任何一项失效都拒绝且不写 outbox；证据变化额外把草稿转待重审。
    pub fn send_delivery_draft(
        &self,
        command: &crate::delivery_send::SendDraftCommand,
        facts: &crate::authorization::StageFacts,
        now_ms: i64,
    ) -> Result<crate::delivery_send::SendDraftOutcome, StoreError> {
        use crate::delivery_send::{
            COMMAND_SEND_DRAFT, SendDraftOutcome, SendError, send_intent_id,
        };

        command.validate()?;
        let key = crate::delivery_idempotency::validate_key(&command.idempotency_key)?;
        let (_current, state, project_id) =
            self.delivery_tracking_gate(&command.company_id, &command.tracking_id)?;
        if state != TrackingState::Open {
            return Err(SendError::TrackingClosed(command.tracking_id.clone()).into());
        }
        let principal = crate::authorization::Principal {
            id: crate::domain::DomainId::new(command.actor_id.as_str()),
            kind: crate::authorization::PrincipalKind::User,
            claimed_roles: Vec::new(),
        };
        if !crate::authorization::requirement_met(
            facts,
            &principal,
            crate::authorization::StageRequirement::Release,
            Some(&crate::domain::DomainId::new(project_id.as_str())),
        ) {
            return Err(SendError::NotReleaseOperator.into());
        }

        let draft: Option<(String, i64, String, String, String)> = self
            .conn
            .query_row(
                // 目标与修订一起读：意图要把「发的是哪个目标的哪一版」写成自己的列，
                // 两次查草稿会给两次查之间被改动的机会（ADR-0005：能一次读齐就不分两次）。
                "SELECT tracking_id, revision, evidence_revision, status, target_id
                 FROM delivery_drafts WHERE company_id = ?1 AND draft_id = ?2",
                params![command.company_id, command.draft_id],
                |row| {
                    Ok((
                        row.get(0)?,
                        row.get(1)?,
                        row.get(2)?,
                        row.get(3)?,
                        row.get(4)?,
                    ))
                },
            )
            .optional()?;
        let (_draft_tracking, revision, draft_evidence, draft_status, target_id) = draft
            .filter(|(tracking, ..)| tracking == &command.tracking_id)
            .ok_or_else(|| SendError::DraftNotFound(command.draft_id.clone()))?;
        if draft_status == "pending-review" {
            return Err(SendError::DraftPendingReview(command.draft_id.clone()).into());
        }
        let actual =
            u64::try_from(revision).map_err(|_| DeliveryError::InvalidVersion(revision))?;
        if actual != command.text_revision {
            return Err(SendError::RevisionMismatch {
                expected: command.text_revision,
                actual,
            }
            .into());
        }
        if draft_evidence != command.evidence_revision {
            return Err(SendError::EvidenceMismatch {
                draft: draft_evidence,
                presented: command.evidence_revision.clone(),
            }
            .into());
        }

        let current_evidence =
            self.current_evidence_for_draft(&command.company_id, &command.tracking_id, &target_id)?;
        if current_evidence != command.evidence_revision {
            let reason = SendError::EvidenceChanged {
                reviewed: command.evidence_revision.clone(),
                current: current_evidence.clone(),
            }
            .explain();
            self.mark_send_blocked(
                &command.company_id,
                &command.tracking_id,
                &project_id,
                &command.draft_id,
                None,
                &command.actor_id,
                &command.correlation_id,
                &command.decided_at,
                &reason,
                now_ms,
            )?;
            return Err(SendError::EvidenceChanged {
                reviewed: command.evidence_revision.clone(),
                current: current_evidence,
            }
            .into());
        }

        let id = send_intent_id(command);
        let owned = command.payload_fields();
        let borrowed: Vec<(&str, &str)> = owned
            .iter()
            .map(|(name, value)| (*name, value.as_str()))
            .collect();
        let fingerprint = crate::delivery_idempotency::payload_fingerprint(&borrowed)?;
        if let Replay::Replayed(receipt) = classify(
            find_receipt(self.conn, &command.company_id, key)?,
            COMMAND_SEND_DRAFT,
            &fingerprint,
        )? {
            return SendDraftOutcome::replayed_from(&receipt.result_detail).map_err(|detail| {
                IdempotencyError::UnreadableReceipt {
                    key: key.to_string(),
                    detail,
                }
                .into()
            });
        }

        let outbox = crate::domain::queue::OutboxDelivery {
            event_or_command_id: id.clone(),
            destination_id: command.target_channel.clone(),
            company_id: crate::domain::DomainId::new(command.company_id.as_str()),
            queue_key: format!("delivery-send:{}", command.draft_id),
            request_digest: fingerprint.clone(),
            status: EffectStatus::Prepared,
            attempts: 0,
            next_due_at_ms: 0,
            result_ref: None,
            created_at_ms: now_ms,
        };

        self.conn.execute_batch("SAVEPOINT send_delivery_draft")?;
        let outcome = (|| -> Result<SendDraftOutcome, StoreError> {
            self.put_outbox(&outbox)?;
            self.conn.execute(
                "INSERT INTO delivery_send_intents (
                    send_intent_id, company_id, tracking_id, draft_id, target_channel,
                    text_revision, evidence_revision, status, accepted_by,
                    created_at_ms, updated_at_ms
                 ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, 'prepared', ?8, ?9, ?9)",
                params![
                    id,
                    command.company_id,
                    command.tracking_id,
                    command.draft_id,
                    command.target_channel,
                    command.text_revision as i64,
                    command.evidence_revision,
                    command.actor_id,
                    now_ms,
                ],
            )?;
            // 目标绑定与意图同一事务写入（`026`）：意图记的是「哪一版」，绑定记的是
            // 「发给哪个客户目标的哪一版」。分成两行是迁移门禁的结果，不是语义上分家。
            self.conn.execute(
                "INSERT INTO delivery_send_intent_bindings (
                    send_intent_id, company_id, tracking_id, target_id, project_id, bound_at_ms
                 ) VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
                params![
                    id,
                    command.company_id,
                    command.tracking_id,
                    target_id,
                    project_id,
                    now_ms,
                ],
            )?;
            let event = crate::audit_log::AuditEvent::for_write(
                command.company_id.as_str(),
                command.correlation_id.as_str(),
                crate::domain::DomainId::new(command.actor_id.as_str()),
                AuditAction::SendDraft,
                crate::domain::Scope {
                    company_id: crate::domain::DomainId::new(command.company_id.as_str()),
                    project_id: Some(crate::domain::DomainId::new(project_id.as_str())),
                    issue_id: None,
                },
                format!(
                    "{} r{} -> {}",
                    command.draft_id, command.text_revision, command.target_channel
                )
                .as_str(),
                command.decided_at.as_str(),
            )
            .map_err(StoreError::Audit)?;
            self.append_audit_event(&event, now_ms)?;

            let outcome = SendDraftOutcome {
                send_intent_id: id.clone(),
                draft_id: command.draft_id.clone(),
                text_revision: command.text_revision,
                evidence_revision: command.evidence_revision.clone(),
                target_channel: command.target_channel.clone(),
                registered: true,
                delivery_status: crate::delivery_api::DeliveryStatus::Unknown,
                replayed: false,
                status: "prepared".to_string(),
                created_at: crate::conformance_report::utc_stamp(now_ms),
            };
            let detail = serde_json::to_string(&outcome).map_err(|err| {
                IdempotencyError::ResultNotRecordable(format!("结果体无法编码为 JSON：{err}"))
            })?;
            self.conn.execute(
                "INSERT INTO delivery_command_receipts (
                    company_id, idempotency_key, command, payload_fingerprint,
                    result_kind, result_id, result_detail, recorded_at_ms
                 ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)",
                params![
                    command.company_id,
                    key,
                    COMMAND_SEND_DRAFT,
                    fingerprint,
                    ResultKind::Tracking.as_str(),
                    command.tracking_id,
                    detail,
                    now_ms,
                ],
            )?;
            Ok(outcome)
        })();
        match outcome {
            Ok(value) => {
                self.conn.execute_batch("RELEASE send_delivery_draft")?;
                Ok(value)
            }
            Err(err) => {
                let _ = self
                    .conn
                    .execute_batch("ROLLBACK TO send_delivery_draft; RELEASE send_delivery_draft");
                Err(err)
            }
        }
    }

    /// 出站工作者的重验点。放行不代表已发出——本仓没有渠道调用点。
    ///
    /// 任一失效都把意图与草稿转待重审、写审计，outbox 行仍在（可查，不是静默丢弃），
    /// 然后返回拒绝。授权/证据/修订三处都在这一刻重新取，不用受理时的快照。
    ///
    /// 头两项查的是**绑定是否成立**而不是当前值：意图记的目标必须与草稿指向的目标一致，
    /// 意图记的通道必须有对应的出站条目。顺序是目标 → 通道：连「发给哪个客户目标」
    /// 都不确定时，谈发往哪里、授权通过与否都没有意义。
    #[allow(clippy::too_many_arguments)] // 状态变更需要的审计上下文必须同事务传入
    pub fn recheck_send_intent(
        &self,
        company_id: &str,
        intent_id: &str,
        facts: &crate::authorization::StageFacts,
        actor_id: &str,
        correlation_id: &str,
        decided_at: &str,
        now_ms: i64,
    ) -> Result<crate::delivery_send::SendCheckOutcome, StoreError> {
        use crate::delivery_send::{SendCheckOutcome, SendError};

        let row: Option<(String, String, String, i64, String, String)> = self
            .conn
            .query_row(
                "SELECT tracking_id, draft_id, status, text_revision, evidence_revision,
                        target_channel
                 FROM delivery_send_intents WHERE company_id = ?1 AND send_intent_id = ?2",
                params![company_id, intent_id],
                |row| {
                    Ok((
                        row.get(0)?,
                        row.get(1)?,
                        row.get(2)?,
                        row.get(3)?,
                        row.get(4)?,
                        row.get(5)?,
                    ))
                },
            )
            .optional()?;
        let (tracking_id, draft_id, status, revision, reviewed, channel) =
            row.ok_or_else(|| SendError::IntentNotFound(intent_id.to_string()))?;
        if status != "prepared" {
            return Err(SendError::IntentState {
                intent_id: intent_id.to_string(),
                status,
            }
            .into());
        }
        let (_, tracking_state, project_id) =
            self.delivery_tracking_gate(company_id, &tracking_id)?;
        let principal = crate::authorization::Principal {
            id: crate::domain::DomainId::new(actor_id),
            kind: crate::authorization::PrincipalKind::User,
            claimed_roles: Vec::new(),
        };
        let authorized = tracking_state == TrackingState::Open
            && crate::authorization::requirement_met(
                facts,
                &principal,
                crate::authorization::StageRequirement::Release,
                Some(&crate::domain::DomainId::new(project_id.as_str())),
            );
        let draft: Option<(i64, String, String)> = self
            .conn
            .query_row(
                "SELECT revision, evidence_revision, status FROM delivery_drafts
                 WHERE company_id = ?1 AND draft_id = ?2",
                params![company_id, draft_id],
                |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
            )
            .optional()?;
        let (draft_revision, draft_evidence, draft_status) =
            draft.ok_or_else(|| SendError::DraftNotFound(draft_id.clone()))?;
        let draft_target: String = self.conn.query_row(
            "SELECT target_id FROM delivery_drafts WHERE company_id = ?1 AND draft_id = ?2",
            params![company_id, draft_id],
            |row| row.get(0),
        )?;
        let current_evidence =
            self.current_evidence_for_draft(company_id, &tracking_id, &draft_target)?;

        // 意图绑定的目标：受理时写进 `delivery_send_intent_bindings`，不是从草稿现查。
        // 缺失有两种来源——`026` 之前的旧意图、以及恢复/手工改过的库——都不能靠
        // 「草稿上写的是什么」替它补一个答案：那等于用今天的草稿解释当初发的是什么。
        let bound_target: Option<String> = self
            .conn
            .query_row(
                "SELECT target_id FROM delivery_send_intent_bindings
                 WHERE company_id = ?1 AND send_intent_id = ?2",
                params![company_id, intent_id],
                |row| row.get(0),
            )
            .optional()?;

        // 意图绑定的通道必须真有对应的出站条目。出站工作者读的是
        // `outbox_deliveries.destination_id`，而意图记的是
        // `delivery_send_intents.target_channel`——两处不一致时，「意图绑定了发往何处」
        // 只是一句话，实际派发按另一行取值。所以先查绑定成不成立，再谈授权与证据：
        // 连发往哪里都不确定时，授权通过与否没有意义。
        let channel_bound = self.get_outbox(intent_id, &channel)?.is_some();

        let reason = if bound_target.is_none() {
            // 目标排在通道与授权之前：目标决定证据修订、覆盖结论与验收条件各指向哪一行。
            Some(
                SendError::TargetUnbound {
                    intent_id: intent_id.to_string(),
                }
                .explain(),
            )
        } else if bound_target.as_deref() != Some(draft_target.as_str()) {
            Some(
                SendError::TargetMismatch {
                    intent: bound_target.unwrap_or_default(),
                    draft: draft_target,
                }
                .explain(),
            )
        } else if !channel_bound {
            Some(
                SendError::ChannelUnbound {
                    intent_id: intent_id.to_string(),
                    channel: channel.clone(),
                }
                .explain(),
            )
        } else if !authorized {
            Some(SendError::NotReleaseOperator.explain())
        } else if tracking_state != TrackingState::Open {
            Some(SendError::TrackingClosed(tracking_id.clone()).explain())
        } else if draft_status == "pending-review" {
            Some(SendError::DraftPendingReview(draft_id.clone()).explain())
        } else if u64::try_from(draft_revision)
            .map_err(|_| DeliveryError::InvalidVersion(draft_revision))?
            != u64::try_from(revision).map_err(|_| DeliveryError::InvalidVersion(revision))?
        {
            Some(
                SendError::RevisionMismatch {
                    expected: u64::try_from(revision)
                        .map_err(|_| DeliveryError::InvalidVersion(revision))?,
                    actual: u64::try_from(draft_revision)
                        .map_err(|_| DeliveryError::InvalidVersion(draft_revision))?,
                }
                .explain(),
            )
        } else if draft_evidence != reviewed {
            Some(
                SendError::EvidenceMismatch {
                    draft: draft_evidence,
                    presented: reviewed.clone(),
                }
                .explain(),
            )
        } else if current_evidence != reviewed {
            Some(
                SendError::EvidenceChanged {
                    reviewed: reviewed.clone(),
                    current: current_evidence,
                }
                .explain(),
            )
        } else {
            None
        };

        if let Some(reason) = reason {
            self.mark_send_blocked(
                company_id,
                &tracking_id,
                &project_id,
                &draft_id,
                Some(intent_id),
                actor_id,
                correlation_id,
                decided_at,
                &reason,
                now_ms,
            )?;
            return Err(SendError::Blocked {
                intent_id: intent_id.to_string(),
                reason,
            }
            .into());
        }

        Ok(SendCheckOutcome {
            send_intent_id: intent_id.to_string(),
            status: "prepared".to_string(),
            ready: true,
            draft_id,
            text_revision: revision as u64,
            evidence_revision: reviewed,
            note: "重验通过；本次未外发。真实文件上传走 bod tracking upload。".to_string(),
        })
    }

    /// 回包丢失后的对账登记。只接受 `unknown` 与 `not-dispatched`；
    /// 任何一条都不会自动重发，也不会把「没查到」写成失败或送达。
    #[allow(clippy::too_many_arguments)] // 状态变更需要的审计上下文必须同事务传入
    pub fn reconcile_send_intent(
        &self,
        company_id: &str,
        intent_id: &str,
        result: crate::delivery_send::ReconcileResult,
        actor_id: &str,
        correlation_id: &str,
        decided_at: &str,
        now_ms: i64,
    ) -> Result<crate::delivery_send::ReconcileOutcome, StoreError> {
        use crate::delivery_send::{ReconcileOutcome, ReconcileResult, SendError};

        let row: Option<(String, String, String, String)> = self
            .conn
            .query_row(
                "SELECT tracking_id, draft_id, status, target_channel
                 FROM delivery_send_intents WHERE company_id = ?1 AND send_intent_id = ?2",
                params![company_id, intent_id],
                |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?, row.get(3)?)),
            )
            .optional()?;
        let (tracking_id, draft_id, status, channel) =
            row.ok_or_else(|| SendError::IntentNotFound(intent_id.to_string()))?;
        if status == "pending-review" {
            return Err(SendError::IntentState {
                intent_id: intent_id.to_string(),
                status,
            }
            .into());
        }
        let existing = self.get_outbox(intent_id, &channel)?;
        let (attempts, _digest) = existing
            .map(|line| (line.attempts, line.request_digest))
            // 对账要更新的是「意图所绑通道上的那一行」。这一行不存在，说明意图与
            // 出站台账已经不一致——此时说「意图不存在」会把人引去核对 `--intent`
            // 有没有抄错，而真正要核对的是两处通道是否指向同一个。
            .ok_or_else(|| SendError::ChannelUnbound {
                intent_id: intent_id.to_string(),
                channel: channel.clone(),
            })?;

        let (next_status, note) = match result {
            ReconcileResult::Unknown => (
                "reconciling",
                "渠道回包丢失或查不到：保持发送状态未知并进入对账，不重发、不记失败",
            ),
            ReconcileResult::NotDispatched => (
                "pending-review",
                "已查证未进入渠道：意图与草稿转待重审，人工重走发送；不自动补发",
            ),
        };
        self.conn
            .execute_batch("SAVEPOINT reconcile_delivery_send")?;
        let outcome = (|| -> Result<ReconcileOutcome, StoreError> {
            self.conn.execute(
                "UPDATE delivery_send_intents
                    SET status = ?3, reconcile_note = ?4, updated_at_ms = ?5
                 WHERE company_id = ?1 AND send_intent_id = ?2",
                params![company_id, intent_id, next_status, note, now_ms],
            )?;
            if result == ReconcileResult::NotDispatched {
                self.conn.execute(
                    "UPDATE delivery_drafts SET status = 'pending-review', updated_at_ms = ?3
                     WHERE company_id = ?1 AND draft_id = ?2",
                    params![company_id, draft_id, now_ms],
                )?;
            } else {
                self.set_outbox_status(
                    intent_id,
                    &channel,
                    EffectStatus::Unknown,
                    attempts,
                    now_ms,
                    None,
                )?;
            }
            let (_, project_id) = {
                let (_, _, project) = self.delivery_tracking_gate(company_id, &tracking_id)?;
                ((), project)
            };
            let event = crate::audit_log::AuditEvent::for_write(
                company_id,
                correlation_id,
                crate::domain::DomainId::new(actor_id),
                AuditAction::ReconcileSend,
                crate::domain::Scope {
                    company_id: crate::domain::DomainId::new(company_id),
                    project_id: Some(crate::domain::DomainId::new(project_id.as_str())),
                    issue_id: None,
                },
                result.as_str(),
                decided_at,
            )
            .map_err(StoreError::Audit)?;
            self.append_audit_event(&event, now_ms)?;
            Ok(ReconcileOutcome {
                send_intent_id: intent_id.to_string(),
                result: result.as_str().to_string(),
                intent_status: next_status.to_string(),
                delivery_status: crate::delivery_api::DeliveryStatus::Unknown,
                note: note.to_string(),
            })
        })();
        match outcome {
            Ok(value) => {
                self.conn.execute_batch("RELEASE reconcile_delivery_send")?;
                Ok(value)
            }
            Err(err) => {
                let _ = self.conn.execute_batch(
                    "ROLLBACK TO reconcile_delivery_send; RELEASE reconcile_delivery_send",
                );
                Err(err)
            }
        }
    }

    /// 追加一条更正对象（P8 7.2.1）。原答复、原证据引用、原确认都不改写。
    ///
    /// 覆盖范围由 `derive_coverage` 算，入口命令里没有 coverage 字段：
    /// 让调用方声明「已全部送达」正是规格禁止的那件事。
    pub fn create_delivery_correction(
        &self,
        command: &crate::delivery_correction::CreateCorrectionCommand,
        now_ms: i64,
    ) -> Result<crate::delivery_correction::CreateCorrectionOutcome, StoreError> {
        use crate::delivery_correction::{
            COMMAND_CREATE_CORRECTION, CorrectionError, CorrectionOperation,
            CreateCorrectionOutcome, correction_id, derive_coverage,
        };
        use crate::delivery_idempotency::{Replay, payload_fingerprint, validate_key};

        command.validate()?;
        let key = validate_key(&command.idempotency_key)?;
        // 不检查 TrackingState：已关闭的跟踪项仍可能需要更正历史答复。
        let (_, _, project_id) =
            self.delivery_tracking_gate(&command.company_id, &command.tracking_id)?;

        let owned = command.payload_fields();
        let borrowed: Vec<(&str, &str)> = owned
            .iter()
            .map(|(name, value)| (*name, value.as_str()))
            .collect();
        let fingerprint = payload_fingerprint(&borrowed)?;
        if let Replay::Replayed(receipt) = classify(
            find_receipt(self.conn, &command.company_id, key)?,
            COMMAND_CREATE_CORRECTION,
            &fingerprint,
        )? {
            return CreateCorrectionOutcome::replayed_from(&receipt.result_detail)
                .map(|mut value| {
                    value.replayed = true;
                    // 回执描述的是首次执行；本次重放没有再写一行，不能把 recorded 说成 true。
                    value.recorded = false;
                    value
                })
                .map_err(|detail| {
                    IdempotencyError::UnreadableReceipt {
                        key: key.to_string(),
                        detail,
                    }
                    .into()
                });
        }

        self.conn
            .execute_batch("SAVEPOINT create_delivery_correction")?;
        let outcome = (|| -> Result<CreateCorrectionOutcome, StoreError> {
            let previous: Option<String> = self
                .conn
                .query_row(
                    "SELECT tracking_id FROM delivery_send_intents
                 WHERE company_id = ?1 AND send_intent_id = ?2",
                    params![command.company_id, command.previous_send_intent_id],
                    |row| row.get(0),
                )
                .optional()?;
            if previous.as_deref() != Some(command.tracking_id.as_str()) {
                return Err(CorrectionError::PreviousNotFound(
                    command.previous_send_intent_id.clone(),
                )
                .into());
            }
            if command.operation == CorrectionOperation::Supersede {
                let replacement: Option<String> = self
                    .conn
                    .query_row(
                        "SELECT tracking_id FROM delivery_drafts
                     WHERE company_id = ?1 AND draft_id = ?2",
                        params![command.company_id, command.replacement_draft_id],
                        |row| row.get(0),
                    )
                    .optional()?;
                if replacement.as_deref() != Some(command.tracking_id.as_str()) {
                    return Err(CorrectionError::ReplacementNotFound(
                        command.replacement_draft_id.clone(),
                    )
                    .into());
                }
            }

            // 受影响目标按身份解析成库里的 target_id；凭一条打错的目标凭空建记录，
            // 会把笔误变成一份对外承诺（与 observe 的 --target 同一条规矩）。
            let mut affected_ids = std::collections::BTreeSet::new();
            for target in &command.affected {
                let unit = target.deployment_unit.as_deref().unwrap_or("");
                let id: Option<String> = self
                    .conn
                    .query_row(
                        "SELECT target_id FROM delivery_targets
                     WHERE company_id = ?1 AND tracking_id = ?2
                       AND customer_id = ?3 AND environment = ?4 AND deployment_unit = ?5",
                        params![
                            command.company_id,
                            command.tracking_id,
                            target.customer_id,
                            target.environment,
                            unit,
                        ],
                        |row| row.get(0),
                    )
                    .optional()?;
                let id = id.ok_or_else(|| CorrectionError::TargetNotFound(target.clone()))?;
                affected_ids.insert(id);
            }
            let affected_json = serde_json::to_string(&affected_ids.iter().collect::<Vec<_>>())
                .map_err(|err| {
                    IdempotencyError::ResultNotRecordable(format!("目标清单无法编码：{err}"))
                })?;

            let coverage = derive_coverage(&command.known_downstreams, command.downstreams_open);
            let id = correction_id(command);
            // 人工拒绝走独立追加表，不改 024 的 CHECK。两类更正的 ID 都含 operation，
            // 同键不会跨表撞车；读侧 list_corrections 把两张表 UNION 成统一更正流。
            let is_reject = command.operation == CorrectionOperation::Reject;
            let (select_sql, insert_sql) = if is_reject {
                (
                    "SELECT created_at_ms FROM delivery_rejections
                     WHERE company_id = ?1 AND correction_id = ?2",
                    "INSERT INTO delivery_rejections (
                        correction_id, company_id, tracking_id, previous_send_intent_id,
                        operation, reason, affected_json, coverage, replacement_draft_id,
                        created_by, correlation_id, decided_at, created_at_ms
                     ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13)",
                )
            } else {
                (
                    "SELECT created_at_ms FROM delivery_corrections
                     WHERE company_id = ?1 AND correction_id = ?2",
                    "INSERT INTO delivery_corrections (
                        correction_id, company_id, tracking_id, previous_send_intent_id,
                        operation, reason, affected_json, coverage, replacement_draft_id,
                        created_by, correlation_id, decided_at, created_at_ms
                     ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13)",
                )
            };
            let existing: Option<i64> = self
                .conn
                .query_row(select_sql, params![command.company_id, id], |row| {
                    row.get(0)
                })
                .optional()?;
            let (created_at_ms, recorded) = match existing {
                Some(created) => (created, false),
                None => {
                    self.conn.execute(
                        insert_sql,
                        params![
                            id,
                            command.company_id,
                            command.tracking_id,
                            command.previous_send_intent_id,
                            command.operation.as_str(),
                            command.reason,
                            affected_json,
                            coverage,
                            command.replacement_draft_id,
                            command.actor_id,
                            command.correlation_id,
                            command.decided_at,
                            now_ms,
                        ],
                    )?;
                    // 拒绝是终局，没有「通知下游」语义：不写 downstreams 子表。
                    if !is_reject {
                        for downstream in &command.known_downstreams {
                            self.conn.execute(
                                "INSERT INTO delivery_correction_downstreams (
                                    company_id, correction_id, downstream_ref, status, note,
                                    attempt_count, updated_at_ms
                                 ) VALUES (?1, ?2, ?3, 'pending',
                                           '未接入渠道适配器，尚未尝试投递', 0, ?4)
                                 ON CONFLICT(company_id, correction_id, downstream_ref) DO NOTHING",
                                params![command.company_id, id, downstream, now_ms],
                            )?;
                        }
                    }
                    (now_ms, true)
                }
            };
            let downstream_count: i64 = self.conn.query_row(
                "SELECT COUNT(*) FROM delivery_correction_downstreams
                 WHERE company_id = ?1 AND correction_id = ?2",
                params![command.company_id, id],
                |row| row.get(0),
            )?;

            if recorded {
                let basis = format!(
                    "{}:{}",
                    command.operation.as_str(),
                    command.previous_send_intent_id
                );
                let event = crate::audit_log::AuditEvent::for_write(
                    command.company_id.as_str(),
                    command.correlation_id.as_str(),
                    crate::domain::DomainId::new(command.actor_id.as_str()),
                    AuditAction::CreateCorrection,
                    crate::domain::Scope {
                        company_id: crate::domain::DomainId::new(command.company_id.as_str()),
                        project_id: Some(crate::domain::DomainId::new(project_id.as_str())),
                        issue_id: None,
                    },
                    basis.as_str(),
                    command.decided_at.as_str(),
                )
                .map_err(StoreError::Audit)?;
                self.append_audit_event(&event, now_ms)?;
            }

            let outcome = CreateCorrectionOutcome {
                correction_id: id.clone(),
                tracking_id: command.tracking_id.clone(),
                previous_send_intent_id: command.previous_send_intent_id.clone(),
                operation: command.operation.as_str().to_string(),
                coverage: coverage.to_string(),
                affected_count: affected_ids.len(),
                downstream_count: usize::try_from(downstream_count).unwrap_or(usize::MAX),
                status: "open".to_string(),
                recorded,
                replayed: false,
                created_at: crate::conformance_report::utc_stamp(created_at_ms),
            };
            let detail = serde_json::to_string(&outcome).map_err(|err| {
                IdempotencyError::ResultNotRecordable(format!("结果体无法编码为 JSON：{err}"))
            })?;
            if recorded {
                self.conn.execute(
                    "INSERT INTO delivery_command_receipts (
                        company_id, idempotency_key, command, payload_fingerprint,
                        result_kind, result_id, result_detail, recorded_at_ms
                     ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)",
                    params![
                        command.company_id,
                        key,
                        COMMAND_CREATE_CORRECTION,
                        fingerprint,
                        ResultKind::Tracking.as_str(),
                        id,
                        detail,
                        now_ms,
                    ],
                )?;
            }
            Ok(outcome)
        })();
        match outcome {
            Ok(value) => {
                self.conn
                    .execute_batch("RELEASE create_delivery_correction")?;
                Ok(value)
            }
            Err(err) => {
                let _ = self.conn.execute_batch(
                    "ROLLBACK TO create_delivery_correction; RELEASE create_delivery_correction",
                );
                Err(err)
            }
        }
    }

    /// 登记一条持续观察委任（P8 7.3.1）。六要素缺一不可，目标必须已挂在跟踪项下。
    ///
    /// 与执行指派分开：这里只回答「谁允许持续看哪个目标、看到什么时候」。
    /// 委任是追加对象——到期或撤权不改写这一行，当前状态由快照算。
    pub fn create_observation_delegation(
        &self,
        command: &crate::delivery_delegation::CreateDelegationCommand,
        now_ms: i64,
    ) -> Result<crate::delivery_delegation::CreateDelegationOutcome, StoreError> {
        use crate::delivery_delegation::{
            COMMAND_CREATE_DELEGATION, CreateDelegationOutcome, DelegationError,
        };
        use crate::delivery_idempotency::{Replay, payload_fingerprint, validate_key};

        command.validate()?;
        let key = validate_key(&command.idempotency_key)?;
        let (_, _, project_id) =
            self.delivery_tracking_gate(&command.company_id, &command.tracking_id)?;

        let owned = command.payload_fields();
        let borrowed: Vec<(&str, &str)> = owned
            .iter()
            .map(|(name, value)| (*name, value.as_str()))
            .collect();
        let fingerprint = payload_fingerprint(&borrowed)?;
        if let Replay::Replayed(receipt) = classify(
            find_receipt(self.conn, &command.company_id, key)?,
            COMMAND_CREATE_DELEGATION,
            &fingerprint,
        )? {
            return CreateDelegationOutcome::replayed_from(&receipt.result_detail)
                .map(|mut value| {
                    value.replayed = true;
                    value.recorded = false;
                    value
                })
                .map_err(|detail| {
                    IdempotencyError::UnreadableReceipt {
                        key: key.to_string(),
                        detail,
                    }
                    .into()
                });
        }

        self.conn
            .execute_batch("SAVEPOINT create_observation_delegation")?;
        let outcome = (|| -> Result<CreateDelegationOutcome, StoreError> {
            let unit = command.target.deployment_unit.as_deref().unwrap_or("");
            let target_id: Option<String> = self
                .conn
                .query_row(
                    "SELECT target_id FROM delivery_targets
                     WHERE company_id = ?1 AND tracking_id = ?2
                       AND customer_id = ?3 AND environment = ?4 AND deployment_unit = ?5",
                    params![
                        command.company_id,
                        command.tracking_id,
                        command.target.customer_id,
                        command.target.environment,
                        unit,
                    ],
                    |row| row.get(0),
                )
                .optional()?;
            let target_id =
                target_id.ok_or_else(|| DelegationError::TargetNotFound(command.target.clone()))?;

            let allowed_json = serde_json::to_string(&command.allowed_actions).map_err(|err| {
                IdempotencyError::ResultNotRecordable(format!("允许动作无法编码：{err}"))
            })?;
            let stop_json = serde_json::to_string(&command.stop_conditions).map_err(|err| {
                IdempotencyError::ResultNotRecordable(format!("停止条件无法编码：{err}"))
            })?;

            let id = command.delegation_id();
            let existing: Option<i64> = self
                .conn
                .query_row(
                    "SELECT created_at_ms FROM observation_delegations
                     WHERE company_id = ?1 AND delegation_id = ?2",
                    params![command.company_id, id],
                    |row| row.get(0),
                )
                .optional()?;
            let (created_at_ms, recorded) = match existing {
                Some(created) => (created, false),
                None => {
                    self.conn.execute(
                        "INSERT INTO observation_delegations (
                            delegation_id, company_id, tracking_id, target_id, principal_id,
                            expires_at_ms, frequency_secs, budget, allowed_actions_json,
                            stop_conditions_json, created_by, correlation_id, decided_at,
                            created_at_ms
                         ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10,
                                   ?11, ?12, ?13, ?14)",
                        params![
                            id,
                            command.company_id,
                            command.tracking_id,
                            target_id,
                            command.principal_id,
                            command.expires_at_ms()?,
                            command.frequency_secs,
                            command.budget,
                            allowed_json,
                            stop_json,
                            command.actor_id,
                            command.correlation_id,
                            command.decided_at,
                            now_ms,
                        ],
                    )?;
                    (now_ms, true)
                }
            };

            let snapshot = delegation_snapshot_by_id(self.conn, &command.company_id, &id)?
                .ok_or_else(|| DelegationError::NotFound(id.clone()))?;
            let state = snapshot.state(now_ms);

            if recorded {
                let scope_key = format!("project:{project_id}");
                let authority_epoch = self
                    .get_scope_head(&command.company_id, &scope_key)?
                    .map(|head| head.authority_epoch)
                    .unwrap_or(0);
                self.conn.execute(
                    "INSERT INTO observation_delegation_authority (
                        delegation_id, company_id, project_id, scope_key, authority_epoch,
                        recorded_at_ms
                     ) VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
                    params![
                        id,
                        command.company_id,
                        project_id,
                        scope_key,
                        authority_epoch as i64,
                        now_ms
                    ],
                )?;
            }

            if recorded {
                let event = AuditEvent::for_write(
                    command.company_id.as_str(),
                    command.correlation_id.as_str(),
                    crate::domain::DomainId::new(command.actor_id.as_str()),
                    AuditAction::CreateDelegation,
                    crate::domain::Scope {
                        company_id: crate::domain::DomainId::new(command.company_id.as_str()),
                        project_id: Some(crate::domain::DomainId::new(project_id.as_str())),
                        issue_id: None,
                    },
                    id.as_str(),
                    command.decided_at.as_str(),
                )
                .map_err(StoreError::Audit)?;
                self.append_audit_event(&event, now_ms)?;
            }

            let outcome = CreateDelegationOutcome {
                delegation_id: id.clone(),
                tracking_id: command.tracking_id.clone(),
                target_id: snapshot.target_id,
                principal_id: command.principal_id.clone(),
                expires_at: command.expires_at.clone(),
                state: state.as_str().to_string(),
                recorded,
                replayed: false,
                created_at: crate::conformance_report::utc_stamp(created_at_ms),
            };
            let detail = serde_json::to_string(&outcome).map_err(|err| {
                IdempotencyError::ResultNotRecordable(format!("结果体无法编码为 JSON：{err}"))
            })?;
            if recorded {
                self.conn.execute(
                    "INSERT INTO delivery_command_receipts (
                        company_id, idempotency_key, command, payload_fingerprint,
                        result_kind, result_id, result_detail, recorded_at_ms
                     ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)",
                    params![
                        command.company_id,
                        key,
                        COMMAND_CREATE_DELEGATION,
                        fingerprint,
                        ResultKind::Tracking.as_str(),
                        id,
                        detail,
                        now_ms,
                    ],
                )?;
            }
            Ok(outcome)
        })();
        match outcome {
            Ok(value) => {
                self.conn
                    .execute_batch("RELEASE create_observation_delegation")?;
                Ok(value)
            }
            Err(err) => {
                let _ = self.conn.execute_batch(
                    "ROLLBACK TO create_observation_delegation; \
                     RELEASE create_observation_delegation",
                );
                Err(err)
            }
        }
    }

    /// 撤销持续观察委任（P8 7.3.3）。原委任不改写，撤权是另一条追加事件。
    /// 同一委任用另一把键再撤会报 already-revoked，不静默写第二行。
    pub fn revoke_observation_delegation(
        &self,
        command: &crate::delivery_delegation::RevokeDelegationCommand,
        now_ms: i64,
    ) -> Result<crate::delivery_delegation::RevokeDelegationOutcome, StoreError> {
        use crate::delivery_delegation::{
            COMMAND_REVOKE_DELEGATION, DelegationError, RevokeDelegationOutcome,
        };
        use crate::delivery_idempotency::{Replay, payload_fingerprint, validate_key};

        command.validate()?;
        let key = validate_key(&command.idempotency_key)?;
        let owned = command.payload_fields();
        let borrowed: Vec<(&str, &str)> = owned
            .iter()
            .map(|(name, value)| (*name, value.as_str()))
            .collect();
        let fingerprint = payload_fingerprint(&borrowed)?;
        if let Replay::Replayed(receipt) = classify(
            find_receipt(self.conn, &command.company_id, key)?,
            COMMAND_REVOKE_DELEGATION,
            &fingerprint,
        )? {
            return RevokeDelegationOutcome::replayed_from(&receipt.result_detail)
                .map(|mut value| {
                    value.replayed = true;
                    value.revoked = false;
                    value
                })
                .map_err(|detail| {
                    IdempotencyError::UnreadableReceipt {
                        key: key.to_string(),
                        detail,
                    }
                    .into()
                });
        }

        self.conn
            .execute_batch("SAVEPOINT revoke_observation_delegation")?;
        let outcome = (|| -> Result<RevokeDelegationOutcome, StoreError> {
            let row: Option<(String, String)> = self
                .conn
                .query_row(
                    "SELECT d.tracking_id, t.project_id
                     FROM observation_delegations d
                     JOIN delivery_tracking t
                       ON t.company_id = d.company_id AND t.tracking_id = d.tracking_id
                     WHERE d.company_id = ?1 AND d.delegation_id = ?2",
                    params![command.company_id, command.delegation_id],
                    |row| Ok((row.get(0)?, row.get(1)?)),
                )
                .optional()?;
            let Some((_tracking_id, project_id)) = row else {
                return Err(DelegationError::NotFound(command.delegation_id.clone()).into());
            };
            let already: Option<i64> = self
                .conn
                .query_row(
                    "SELECT revoked_at_ms FROM observation_delegation_revocations
                     WHERE company_id = ?1 AND delegation_id = ?2",
                    params![command.company_id, command.delegation_id],
                    |row| row.get(0),
                )
                .optional()?;
            if already.is_some() {
                return Err(DelegationError::AlreadyRevoked(command.delegation_id.clone()).into());
            }

            self.conn.execute(
                "INSERT INTO observation_delegation_revocations (
                    company_id, delegation_id, reason, revoked_by, correlation_id,
                    decided_at, revoked_at_ms
                 ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)",
                params![
                    command.company_id,
                    command.delegation_id,
                    command.reason,
                    command.actor_id,
                    command.correlation_id,
                    command.decided_at,
                    now_ms,
                ],
            )?;

            let event = AuditEvent::for_write(
                command.company_id.as_str(),
                command.correlation_id.as_str(),
                crate::domain::DomainId::new(command.actor_id.as_str()),
                AuditAction::RevokeDelegation,
                crate::domain::Scope {
                    company_id: crate::domain::DomainId::new(command.company_id.as_str()),
                    project_id: Some(crate::domain::DomainId::new(project_id.as_str())),
                    issue_id: None,
                },
                command.delegation_id.as_str(),
                command.decided_at.as_str(),
            )
            .map_err(StoreError::Audit)?;
            self.append_audit_event(&event, now_ms)?;

            let outcome = RevokeDelegationOutcome {
                delegation_id: command.delegation_id.clone(),
                revoked: true,
                replayed: false,
                revoked_at: crate::conformance_report::utc_stamp(now_ms),
            };
            let detail = serde_json::to_string(&outcome).map_err(|err| {
                IdempotencyError::ResultNotRecordable(format!("结果体无法编码为 JSON：{err}"))
            })?;
            self.conn.execute(
                "INSERT INTO delivery_command_receipts (
                    company_id, idempotency_key, command, payload_fingerprint,
                    result_kind, result_id, result_detail, recorded_at_ms
                 ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)",
                params![
                    command.company_id,
                    key,
                    COMMAND_REVOKE_DELEGATION,
                    fingerprint,
                    ResultKind::Tracking.as_str(),
                    command.delegation_id,
                    detail,
                    now_ms,
                ],
            )?;
            Ok(outcome)
        })();
        match outcome {
            Ok(value) => {
                self.conn
                    .execute_batch("RELEASE revoke_observation_delegation")?;
                Ok(value)
            }
            Err(err) => {
                let _ = self.conn.execute_batch(
                    "ROLLBACK TO revoke_observation_delegation; \
                     RELEASE revoke_observation_delegation",
                );
                Err(err)
            }
        }
    }
}
