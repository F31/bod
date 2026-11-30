//! P3 持久队列的基础存取；不调用 Git，不产生验证或接受证据。
use super::{SqliteStore, StoreError, UnitOfWork};
use crate::workspace_safety::SharedClaim;
use rusqlite::{OptionalExtension, params};
use std::collections::BTreeSet;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum MergeEnqueueOutcome {
    Queued,
    Replay {
        state: String,
        version: i64,
    },
    IdempotencyConflict,
    InvalidClaim,
    Conflict {
        kind: String,
        value: String,
        holder_request: String,
    },
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MergeQueueInput {
    pub company_id: String,
    pub repository_id: String,
    pub target_ref: String,
    pub request_id: String,
    pub candidate_head: String,
    pub base_target: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MergeQueueItem {
    pub input: MergeQueueInput,
    pub state: String,
    pub version: i64,
    pub rejection_reason: Option<String>,
    /// 调用方提供的认领时目标；旧数据可能没有，不能当作可信 Git 观察。
    pub claimed_target: Option<String>,
}

/// 存储层冲突事实；查询调用方须先验证公司与仓库的读取权限。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MergeClaimConflict {
    pub kind: String,
    pub value: String,
    pub other_request: String,
    pub other_target_ref: String,
}

impl SqliteStore {
    /// 只读列出当前活动候选的声明冲突，不改变队列或决定权限。
    pub fn merge_claim_conflicts(
        &self,
        company: &str,
        request: &str,
    ) -> Result<Vec<MergeClaimConflict>, StoreError> {
        let mut query = self.conn.prepare("SELECT DISTINCT mine.kind,mine.value,other.request_id,other.target_ref FROM merge_queue_items item JOIN merge_queue_claims mine ON mine.company_id=item.company_id AND mine.request_id=item.request_id JOIN merge_queue_claims theirs ON theirs.company_id=mine.company_id AND theirs.kind=mine.kind AND theirs.value=mine.value JOIN merge_queue_items other ON other.company_id=theirs.company_id AND other.request_id=theirs.request_id WHERE item.company_id=?1 AND item.request_id=?2 AND (item.state IN ('queued','verifying') OR EXISTS (SELECT 1 FROM merge_queue_consumptions c WHERE c.company_id=item.company_id AND c.request_id=item.request_id)) AND other.repository_id=item.repository_id AND other.request_id<>item.request_id AND (other.state IN ('queued','verifying') OR EXISTS (SELECT 1 FROM merge_queue_consumptions c WHERE c.company_id=other.company_id AND c.request_id=other.request_id)) ORDER BY mine.kind,mine.value,other.request_id")?;
        let rows = query.query_map(params![company, request], |r| {
            Ok(MergeClaimConflict {
                kind: r.get(0)?,
                value: r.get(1)?,
                other_request: r.get(2)?,
                other_target_ref: r.get(3)?,
            })
        })?;
        rows.collect::<Result<Vec<_>, _>>()
            .map_err(StoreError::from)
    }
    /// 只读列出需要人工或未来对账流程处理的验证中请求；不重置状态或重试。
    pub fn pending_merge_recovery(&self, company: &str) -> Result<Vec<MergeQueueItem>, StoreError> {
        let mut query = self.conn.prepare("SELECT q.company_id, q.repository_id, q.target_ref, q.request_id, q.candidate_head, q.base_target, q.state, q.version, q.rejection_reason, (SELECT o.target_head FROM merge_queue_target_observations o WHERE o.company_id=q.company_id AND o.request_id=q.request_id AND o.queue_version=q.version) FROM merge_queue_items q WHERE q.company_id=?1 AND q.state='verifying' ORDER BY q.seq")?;
        let rows = query.query_map(params![company], |r| {
            Ok(MergeQueueItem {
                input: MergeQueueInput {
                    company_id: r.get(0)?,
                    repository_id: r.get(1)?,
                    target_ref: r.get(2)?,
                    request_id: r.get(3)?,
                    candidate_head: r.get(4)?,
                    base_target: r.get(5)?,
                },
                state: r.get(6)?,
                version: r.get(7)?,
                rejection_reason: r.get(8)?,
                claimed_target: r.get(9)?,
            })
        })?;
        rows.collect::<Result<Vec<_>, _>>()
            .map_err(StoreError::from)
    }

    pub fn merge_queue_item(
        &self,
        company: &str,
        request: &str,
    ) -> Result<Option<MergeQueueItem>, StoreError> {
        self.conn.query_row(
            "SELECT q.company_id, q.repository_id, q.target_ref, q.request_id, q.candidate_head, q.base_target, q.state, q.version, q.rejection_reason, (SELECT o.target_head FROM merge_queue_target_observations o WHERE o.company_id=q.company_id AND o.request_id=q.request_id AND o.queue_version=q.version) FROM merge_queue_items q WHERE q.company_id=?1 AND q.request_id=?2",
            params![company, request],
            |r| Ok(MergeQueueItem { input: MergeQueueInput { company_id:r.get(0)?, repository_id:r.get(1)?, target_ref:r.get(2)?, request_id:r.get(3)?, candidate_head:r.get(4)?, base_target:r.get(5)? }, state:r.get(6)?, version:r.get(7)?, rejection_reason:r.get(8)?, claimed_target:r.get(9)? }),
        ).optional().map_err(StoreError::from)
    }
}

impl UnitOfWork<'_> {
    /// 同一请求内容重放原状态；同键不同内容拒绝。声明与队列同事务登记。
    pub fn enqueue_merge_item(
        &mut self,
        item: &MergeQueueInput,
        claims: &[SharedClaim],
    ) -> Result<MergeEnqueueOutcome, StoreError> {
        let mut seen = BTreeSet::new();
        for claim in claims {
            if claim.value.trim().is_empty()
                || claim.attempt.trim().is_empty()
                || !seen.insert((claim.kind, claim.value.as_str()))
            {
                return Ok(MergeEnqueueOutcome::InvalidClaim);
            }
        }
        let existing: Option<(String, String, String, String, String, i64)> = self.conn.query_row(
            "SELECT repository_id,target_ref,candidate_head,base_target,state,version FROM merge_queue_items WHERE company_id=?1 AND request_id=?2",
            params![item.company_id,item.request_id],
            |r| Ok((r.get(0)?,r.get(1)?,r.get(2)?,r.get(3)?,r.get(4)?,r.get(5)?)),
        ).optional()?;
        if let Some((repository, target, candidate, base, state, version)) = existing {
            let mut query = self.conn.prepare("SELECT kind,value,attempt,note FROM merge_queue_claims WHERE company_id=?1 AND request_id=?2 ORDER BY kind,value")?;
            let stored: Vec<(String, String, String, String)> = query
                .query_map(params![item.company_id, item.request_id], |r| {
                    Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?))
                })?
                .collect::<Result<_, _>>()?;
            let mut incoming: Vec<_> = claims
                .iter()
                .map(|c| {
                    (
                        c.kind.as_str().to_string(),
                        c.value.clone(),
                        c.attempt.clone(),
                        c.note.clone(),
                    )
                })
                .collect();
            incoming.sort();
            if repository != item.repository_id
                || target != item.target_ref
                || candidate != item.candidate_head
                || base != item.base_target
                || stored != incoming
            {
                return Ok(MergeEnqueueOutcome::IdempotencyConflict);
            }
            return Ok(MergeEnqueueOutcome::Replay { state, version });
        }
        for claim in claims {
            let holder: Option<String> = self.conn.query_row(
                "SELECT q.request_id FROM merge_queue_items q JOIN merge_queue_claims c ON c.company_id=q.company_id AND c.request_id=q.request_id WHERE q.company_id=?1 AND q.repository_id=?2 AND (q.state IN ('queued','verifying') OR EXISTS (SELECT 1 FROM merge_queue_consumptions consumed WHERE consumed.company_id=q.company_id AND consumed.request_id=q.request_id)) AND c.kind=?3 AND c.value=?4 ORDER BY q.seq LIMIT 1",
                params![item.company_id,item.repository_id,claim.kind.as_str(),claim.value], |r| r.get(0),
            ).optional()?;
            if let Some(holder_request) = holder {
                return Ok(MergeEnqueueOutcome::Conflict {
                    kind: claim.kind.as_str().into(),
                    value: claim.value.clone(),
                    holder_request,
                });
            }
        }
        // 局部保存点保证调用方捕获 SQL 错误后提交外层事务也不会留下半条入队。
        self.conn.execute_batch("SAVEPOINT p3_enqueue_merge")?;
        let inserted = (|| -> Result<(), rusqlite::Error> {
            self.conn.execute(
                "INSERT INTO merge_queue_items(company_id,repository_id,target_ref,request_id,candidate_head,base_target,state,version) VALUES (?1,?2,?3,?4,?5,?6,'queued',1)",
                params![item.company_id,item.repository_id,item.target_ref,item.request_id,item.candidate_head,item.base_target],
            )?;
            for claim in claims {
                self.conn.execute("INSERT INTO merge_queue_claims(company_id,request_id,kind,value,attempt,note) VALUES (?1,?2,?3,?4,?5,?6)", params![item.company_id,item.request_id,claim.kind.as_str(),claim.value,claim.attempt,claim.note])?;
            }
            Ok(())
        })();
        match inserted {
            Ok(()) => self.conn.execute_batch("RELEASE p3_enqueue_merge")?,
            Err(error) => {
                self.conn
                    .execute_batch("ROLLBACK TO p3_enqueue_merge; RELEASE p3_enqueue_merge")?;
                return Err(error.into());
            }
        }
        Ok(MergeEnqueueOutcome::Queued)
    }

    /// 旧模型/存储接口只认领无仓库绑定的行；新绑定请求须经受控入口授权。
    pub fn claim_merge_item(
        &mut self,
        company: &str,
        request: &str,
        expected_version: i64,
        target_head: &str,
    ) -> Result<bool, StoreError> {
        self.claim_merge_item_with_binding(company, request, expected_version, target_head, false)
    }

    /// 受控入口已在同一事务完成身份及授权检查；此辅助方法不对外开放。
    pub(super) fn claim_merge_item_with_binding(
        &mut self,
        company: &str,
        request: &str,
        expected_version: i64,
        target_head: &str,
        require_binding: bool,
    ) -> Result<bool, StoreError> {
        let bound: bool = self.conn.query_row(
            "SELECT EXISTS(SELECT 1 FROM merge_repository_bindings WHERE company_id=?1 AND request_id=?2)",
            params![company, request], |r| r.get(0),
        )?;
        if bound != require_binding {
            return Ok(false);
        }
        if !matches!(target_head.len(), 40 | 64)
            || !target_head
                .bytes()
                .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
        {
            return Ok(false);
        }
        self.conn.execute_batch("SAVEPOINT p3_claim_merge")?;
        let result = (|| -> Result<bool, rusqlite::Error> {
            let changed = self.conn.execute(
            "UPDATE merge_queue_items AS item SET state='verifying',version=version+1 WHERE company_id=?1 AND request_id=?2 AND version=?3 AND state='queued' AND seq=(SELECT MIN(seq) FROM merge_queue_items WHERE company_id=item.company_id AND repository_id=item.repository_id AND target_ref=item.target_ref AND state IN ('queued','verifying')) AND NOT EXISTS (SELECT 1 FROM merge_queue_claims mine JOIN merge_queue_claims theirs ON theirs.company_id=mine.company_id AND theirs.kind=mine.kind AND theirs.value=mine.value JOIN merge_queue_items other ON other.company_id=theirs.company_id AND other.request_id=theirs.request_id WHERE mine.company_id=item.company_id AND mine.request_id=item.request_id AND other.repository_id=item.repository_id AND other.request_id<>item.request_id AND (other.state IN ('queued','verifying') OR EXISTS (SELECT 1 FROM merge_queue_consumptions consumed WHERE consumed.company_id=other.company_id AND consumed.request_id=other.request_id)))",
            params![company,request,expected_version],
        )? == 1;
            if changed {
                self.conn.execute("INSERT INTO merge_queue_target_observations(company_id,request_id,queue_version,target_head) SELECT company_id,request_id,version,?3 FROM merge_queue_items WHERE company_id=?1 AND request_id=?2", params![company,request,target_head])?;
            }
            Ok(changed)
        })();
        match result {
            Ok(changed) => {
                self.conn.execute_batch("RELEASE p3_claim_merge")?;
                Ok(changed)
            }
            Err(error) => {
                self.conn
                    .execute_batch("ROLLBACK TO p3_claim_merge; RELEASE p3_claim_merge")?;
                Err(error.into())
            }
        }
    }

    /// 仅当前版本的验证项可拒绝；拒绝不代表产生可信验证证据。
    pub fn reject_merge_item(
        &mut self,
        company: &str,
        request: &str,
        expected_version: i64,
        reason: &str,
    ) -> Result<bool, StoreError> {
        if reason.trim().is_empty() {
            return Ok(false);
        }
        Ok(self.conn.execute(
            "UPDATE merge_queue_items SET state='rejected',version=version+1,rejection_reason=?4 WHERE company_id=?1 AND request_id=?2 AND version=?3 AND state='verifying'",
            params![company,request,expected_version,reason],
        )? == 1)
    }

    /// 撤回仍在排队中的候选；调用方负责授权与审计，此处仅做版本条件更新。
    pub fn reject_queued_merge_item(
        &mut self,
        company: &str,
        request: &str,
        expected_version: i64,
        reason: &str,
    ) -> Result<bool, StoreError> {
        if reason.trim().is_empty() {
            return Ok(false);
        }
        Ok(self.conn.execute(
            "UPDATE merge_queue_items SET state='rejected',version=version+1,rejection_reason=?4 WHERE company_id=?1 AND request_id=?2 AND version=?3 AND state='queued'",
            params![company,request,expected_version,reason],
        )? == 1)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::BodConfig;
    use crate::workspace_safety::SharedKind;
    use std::sync::atomic::{AtomicU64, Ordering};
    const TARGET: &str = "0123456789abcdef0123456789abcdef01234567";

    #[test]
    fn shared_claims_block_other_refs_and_existing_conflicts_block_claims() {
        let mut store = SqliteStore::in_memory(&BodConfig::default()).unwrap();
        let item = |company: &str, repository: &str, target: &str, id: &str| MergeQueueInput {
            company_id: company.into(),
            repository_id: repository.into(),
            target_ref: target.into(),
            request_id: id.into(),
            candidate_head: "candidate".into(),
            base_target: "base".into(),
        };
        let a = item("c", "repo", "refs/heads/main", "a");
        let b = item("c", "repo", "refs/heads/release", "b");
        let other_repo = item("c", "other", "refs/heads/main", "other-repo");
        let other_company = item("other-company", "repo", "refs/heads/main", "other-company");
        let claim = SharedClaim::new(SharedKind::ApiSchema, "api/v1", "attempt");
        let mut tx = store.transaction().unwrap();
        assert_eq!(
            tx.enqueue_merge_item(&a, std::slice::from_ref(&claim))
                .unwrap(),
            MergeEnqueueOutcome::Queued
        );
        assert!(
            matches!(tx.enqueue_merge_item(&b, std::slice::from_ref(&claim)).unwrap(), MergeEnqueueOutcome::Conflict { holder_request, .. } if holder_request == "a")
        );
        assert_eq!(
            tx.enqueue_merge_item(&other_repo, std::slice::from_ref(&claim))
                .unwrap(),
            MergeEnqueueOutcome::Queued
        );
        assert_eq!(
            tx.enqueue_merge_item(&other_company, std::slice::from_ref(&claim))
                .unwrap(),
            MergeEnqueueOutcome::Queued
        );
        // 旧实现允许跨 ref 的相同声明，模拟升级后仍保留的历史队列。
        tx.conn.execute("INSERT INTO merge_queue_items(company_id,repository_id,target_ref,request_id,candidate_head,base_target,state,version) VALUES ('c','repo','refs/heads/release','b','candidate','base','queued',1)", []).unwrap();
        tx.conn.execute("INSERT INTO merge_queue_claims(company_id,request_id,kind,value,attempt,note) VALUES ('c','b','api-schema','api/v1','attempt','')", []).unwrap();
        tx.commit().unwrap();
        assert_eq!(
            store.merge_claim_conflicts("c", "a").unwrap(),
            vec![MergeClaimConflict {
                kind: "api-schema".into(),
                value: "api/v1".into(),
                other_request: "b".into(),
                other_target_ref: "refs/heads/release".into()
            }]
        );
        assert!(
            store
                .merge_claim_conflicts("other-company", "a")
                .unwrap()
                .is_empty()
        );
        assert!(
            store
                .merge_claim_conflicts("c", "other-repo")
                .unwrap()
                .is_empty()
        );
        let mut tx = store.transaction().unwrap();
        assert!(!tx.claim_merge_item("c", "a", 1, TARGET).unwrap());
        assert!(!tx.claim_merge_item("c", "b", 1, TARGET).unwrap());
        assert!(
            !tx.reject_queued_merge_item("c", "b", 2, "resolve conflict")
                .unwrap()
        );
        assert!(!tx.reject_queued_merge_item("c", "b", 1, " ").unwrap());
        assert!(
            tx.reject_queued_merge_item("c", "b", 1, "coordinated withdrawal")
                .unwrap()
        );
        assert!(tx.claim_merge_item("c", "a", 1, TARGET).unwrap());
        tx.commit().unwrap();
        assert!(store.merge_claim_conflicts("c", "a").unwrap().is_empty());
        let rejected = store.merge_queue_item("c", "b").unwrap().unwrap();
        assert_eq!(
            (
                rejected.state.as_str(),
                rejected.version,
                rejected.rejection_reason.as_deref()
            ),
            ("rejected", 2, Some("coordinated withdrawal"))
        );
        assert_eq!(
            store
                .merge_queue_item("c", "a")
                .unwrap()
                .unwrap()
                .claimed_target
                .as_deref(),
            Some(TARGET)
        );
    }

    #[test]
    fn shared_claim_conflict_is_atomic_and_rejected_items_release_claims() {
        let mut store = SqliteStore::in_memory(&BodConfig::default()).unwrap();
        let item = |id: &str| MergeQueueInput {
            company_id: "c".into(),
            repository_id: "repo".into(),
            target_ref: "refs/heads/main".into(),
            request_id: id.into(),
            candidate_head: "candidate".into(),
            base_target: "base".into(),
        };
        let claim = SharedClaim::new(SharedKind::ApiSchema, "api/v1", "attempt-a");
        let mut tx = store.transaction().unwrap();
        assert_eq!(
            tx.enqueue_merge_item(&item("a"), std::slice::from_ref(&claim))
                .unwrap(),
            MergeEnqueueOutcome::Queued
        );
        assert!(
            matches!(tx.enqueue_merge_item(&item("b"), std::slice::from_ref(&claim)).unwrap(), MergeEnqueueOutcome::Conflict { holder_request, .. } if holder_request == "a")
        );
        assert_eq!(
            tx.enqueue_merge_item(&item("duplicate"), &[claim.clone(), claim.clone()])
                .unwrap(),
            MergeEnqueueOutcome::InvalidClaim
        );
        assert!(tx.claim_merge_item("c", "a", 1, TARGET).unwrap());
        assert!(tx.reject_merge_item("c", "a", 2, "failed").unwrap());
        assert_eq!(
            tx.enqueue_merge_item(&item("invalid"), &[claim.clone(), claim.clone()])
                .unwrap(),
            MergeEnqueueOutcome::InvalidClaim
        );
        assert_eq!(
            tx.enqueue_merge_item(&item("b"), &[claim]).unwrap(),
            MergeEnqueueOutcome::Queued
        );
        tx.commit().unwrap();
        assert!(store.merge_queue_item("c", "duplicate").unwrap().is_none());
        assert!(store.merge_queue_item("c", "invalid").unwrap().is_none());
        assert_eq!(
            store.merge_queue_item("c", "b").unwrap().unwrap().state,
            "queued"
        );
    }

    #[test]
    fn replay_is_order_independent_and_rejects_changed_payload() {
        let mut store = SqliteStore::in_memory(&BodConfig::default()).unwrap();
        let item = MergeQueueInput {
            company_id: "c".into(),
            repository_id: "repo".into(),
            target_ref: "refs/heads/main".into(),
            request_id: "a".into(),
            candidate_head: "candidate".into(),
            base_target: "base".into(),
        };
        let a = SharedClaim::new(SharedKind::ApiSchema, "api/v1", "attempt-a");
        let b = SharedClaim::new(SharedKind::Migration, "036", "attempt-a");
        let mut tx = store.transaction().unwrap();
        assert_eq!(
            tx.enqueue_merge_item(&item, &[a.clone(), b.clone()])
                .unwrap(),
            MergeEnqueueOutcome::Queued
        );
        assert_eq!(
            tx.enqueue_merge_item(&item, &[b.clone(), a.clone()])
                .unwrap(),
            MergeEnqueueOutcome::Replay {
                state: "queued".into(),
                version: 1
            }
        );
        let mut changed = item.clone();
        changed.candidate_head = "other".into();
        assert_eq!(
            tx.enqueue_merge_item(&changed, &[a.clone(), b.clone()])
                .unwrap(),
            MergeEnqueueOutcome::IdempotencyConflict
        );
        let mut changed_claim = a.clone();
        changed_claim.note = "changed".into();
        assert_eq!(
            tx.enqueue_merge_item(&item, &[changed_claim, b.clone()])
                .unwrap(),
            MergeEnqueueOutcome::IdempotencyConflict
        );
        assert_eq!(
            tx.enqueue_merge_item(&item, std::slice::from_ref(&a))
                .unwrap(),
            MergeEnqueueOutcome::IdempotencyConflict
        );
        assert!(tx.claim_merge_item("c", "a", 1, TARGET).unwrap());
        assert!(tx.reject_merge_item("c", "a", 2, "failed").unwrap());
        assert_eq!(
            tx.enqueue_merge_item(&item, &[a, b]).unwrap(),
            MergeEnqueueOutcome::Replay {
                state: "rejected".into(),
                version: 3
            }
        );
        tx.commit().unwrap();
    }

    #[test]
    fn observation_write_failure_rolls_back_claim_even_if_caller_commits() {
        let mut store = SqliteStore::in_memory(&BodConfig::default()).unwrap();
        let item = MergeQueueInput {
            company_id: "c".into(),
            repository_id: "repo".into(),
            target_ref: "refs/heads/main".into(),
            request_id: "a".into(),
            candidate_head: "candidate".into(),
            base_target: "base".into(),
        };
        let mut tx = store.transaction().unwrap();
        assert_eq!(
            tx.enqueue_merge_item(&item, &[]).unwrap(),
            MergeEnqueueOutcome::Queued
        );
        tx.conn.execute_batch("CREATE TEMP TRIGGER fail_merge_observation BEFORE INSERT ON merge_queue_target_observations BEGIN SELECT RAISE(ABORT, 'injected'); END;").unwrap();
        assert!(tx.claim_merge_item("c", "a", 1, TARGET).is_err());
        tx.commit().unwrap();
        let row = store.merge_queue_item("c", "a").unwrap().unwrap();
        assert_eq!(
            (row.state.as_str(), row.version, row.claimed_target),
            ("queued", 1, None)
        );
    }

    #[test]
    fn persisted_fifo_claim_rejection_and_stale_version() {
        static NEXT: AtomicU64 = AtomicU64::new(0);
        let dir = std::env::temp_dir().join(format!(
            "bod-p3-merge-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        let path = dir.join("test.db");
        let config = BodConfig::default();
        let mut first = SqliteStore::open(&path, &config).unwrap();
        let mut second = SqliteStore::open(&path, &config).unwrap();
        let item = |id: &str| MergeQueueInput {
            company_id: "c".into(),
            repository_id: "repo".into(),
            target_ref: "refs/heads/main".into(),
            request_id: id.into(),
            candidate_head: "candidate".into(),
            base_target: "base".into(),
        };
        {
            let mut tx = first.transaction().unwrap();
            tx.enqueue_merge_item(&item("a"), &[]).unwrap();
            tx.enqueue_merge_item(&item("b"), &[]).unwrap();
            tx.commit().unwrap();
        }
        {
            let mut tx = second.transaction().unwrap();
            assert!(!tx.claim_merge_item("c", "a", 1, "invalid").unwrap());
            assert!(!tx.claim_merge_item("c", "b", 1, TARGET).unwrap());
            assert!(tx.claim_merge_item("c", "a", 1, TARGET).unwrap());
            tx.commit().unwrap();
        }
        drop(second);
        let mut reopened = SqliteStore::open(&path, &config).unwrap();
        let row = reopened.merge_queue_item("c", "a").unwrap().unwrap();
        assert_eq!((row.state.as_str(), row.version), ("verifying", 2));
        assert_eq!(row.claimed_target.as_deref(), Some(TARGET));
        assert_eq!(reopened.pending_merge_recovery("c").unwrap(), vec![row]);
        assert!(reopened.pending_merge_recovery("other").unwrap().is_empty());
        {
            let mut tx = first.transaction().unwrap();
            assert!(!tx.claim_merge_item("c", "b", 1, TARGET).unwrap());
            assert!(!tx.reject_merge_item("c", "a", 1, "failed").unwrap());
            assert!(!tx.reject_merge_item("c", "a", 2, " ").unwrap());
            assert!(tx.reject_merge_item("c", "a", 2, "failed").unwrap());
            assert!(tx.claim_merge_item("c", "b", 1, TARGET).unwrap());
            tx.commit().unwrap();
        }
        assert_eq!(
            reopened
                .merge_queue_item("c", "a")
                .unwrap()
                .unwrap()
                .rejection_reason
                .as_deref(),
            Some("failed")
        );
        assert_eq!(
            reopened.merge_queue_item("c", "b").unwrap().unwrap().state,
            "verifying"
        );
        assert_eq!(
            reopened.pending_merge_recovery("c").unwrap()[0]
                .input
                .request_id,
            "b"
        );
        {
            let mut tx = reopened.transaction().unwrap();
            tx.enqueue_merge_item(&item("rollback"), &[]).unwrap();
        }
        assert!(
            reopened
                .merge_queue_item("c", "rollback")
                .unwrap()
                .is_none()
        );
        drop(first);
        drop(reopened);
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn concurrent_connections_cannot_claim_same_version_twice() {
        use std::sync::{Arc, Barrier};
        let dir = std::env::temp_dir().join(format!("bod-p3-merge-race-{}", std::process::id()));
        let path = dir.join("test.db");
        let config = BodConfig::default();
        let mut store = SqliteStore::open(&path, &config).unwrap();
        let item = MergeQueueInput {
            company_id: "c".into(),
            repository_id: "repo".into(),
            target_ref: "refs/heads/main".into(),
            request_id: "race".into(),
            candidate_head: "candidate".into(),
            base_target: "base".into(),
        };
        let mut tx = store.transaction().unwrap();
        tx.enqueue_merge_item(&item, &[]).unwrap();
        tx.commit().unwrap();
        let barrier = Arc::new(Barrier::new(2));
        let threads: Vec<_> = (0..2)
            .map(|_| {
                let path = path.clone();
                let barrier = barrier.clone();
                std::thread::spawn(move || {
                    let mut db = SqliteStore::open(&path, &BodConfig::default()).unwrap();
                    barrier.wait();
                    let mut tx = db.transaction().unwrap();
                    let claimed = tx.claim_merge_item("c", "race", 1, TARGET).unwrap();
                    tx.commit().unwrap();
                    claimed
                })
            })
            .collect();
        assert_eq!(
            threads
                .into_iter()
                .map(|t| t.join().unwrap())
                .filter(|claimed| *claimed)
                .count(),
            1
        );
        assert_eq!(
            store
                .merge_queue_item("c", "race")
                .unwrap()
                .unwrap()
                .version,
            2
        );
        drop(store);
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn concurrent_processes_cannot_claim_same_version_twice() {
        const WORKER_DB: &str = "BOD_P3_MERGE_RACE_DB";
        if let Some(path) = std::env::var_os(WORKER_DB) {
            let mut store =
                SqliteStore::open(std::path::Path::new(&path), &BodConfig::default()).unwrap();
            let mut tx = store.transaction().unwrap();
            let claimed = tx.claim_merge_item("c", "race", 1, TARGET).unwrap();
            tx.commit().unwrap();
            println!("P3_PROCESS_CLAIM={claimed}");
            return;
        }
        let dir = std::env::temp_dir().join(format!("bod-p3-merge-process-{}", std::process::id()));
        let path = dir.join("test.db");
        let mut store = SqliteStore::open(&path, &BodConfig::default()).unwrap();
        let item = MergeQueueInput {
            company_id: "c".into(),
            repository_id: "repo".into(),
            target_ref: "refs/heads/main".into(),
            request_id: "race".into(),
            candidate_head: "candidate".into(),
            base_target: "base".into(),
        };
        let mut tx = store.transaction().unwrap();
        assert_eq!(
            tx.enqueue_merge_item(&item, &[]).unwrap(),
            MergeEnqueueOutcome::Queued
        );
        tx.commit().unwrap();
        let executable = std::env::current_exe().unwrap();
        let mut children: Vec<_> = (0..2).map(|_| std::process::Command::new(&executable)
            .args(["--exact", "store::merge_queue::tests::concurrent_processes_cannot_claim_same_version_twice", "--nocapture"])
            .env(WORKER_DB, &path)
            .stdout(std::process::Stdio::piped())
            .spawn().unwrap()).collect();
        let outputs: Vec<_> = children
            .drain(..)
            .map(|child| child.wait_with_output().unwrap())
            .collect();
        assert!(outputs.iter().all(|out| out.status.success()));
        let texts: Vec<_> = outputs
            .iter()
            .map(|out| String::from_utf8_lossy(&out.stdout))
            .collect();
        assert_eq!(
            texts
                .iter()
                .filter(|s| s.contains("P3_PROCESS_CLAIM=true"))
                .count(),
            1
        );
        assert_eq!(
            texts
                .iter()
                .filter(|s| s.contains("P3_PROCESS_CLAIM=false"))
                .count(),
            1
        );
        assert_eq!(
            store
                .merge_queue_item("c", "race")
                .unwrap()
                .unwrap()
                .version,
            2
        );
        drop(store);
        std::fs::remove_dir_all(dir).unwrap();
    }
}
