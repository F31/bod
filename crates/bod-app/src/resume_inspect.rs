//! 长程接续投影（P11 / v1.5.1 LR01）。
//!
//! 从已落库的工作包、组织代次、开放缺口与未知外部动作装配只读视图。
//! 装配不写库、不派发、不把 `unknown` 折成成功。
//!
//! 空项目合法：当前代次为 1、包列表为空。未改组过的项目没有
//! `organization_generations` 行，不得伪造一代改组记录。

/// 一个项目在接续时能从持久记录恢复的事实。
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, schemars::JsonSchema)]
pub struct ResumeSnapshot {
    pub company_id: String,
    pub project_id: String,
    /// 没有组级行就是初始代次 1。
    pub generation: u64,
    pub packages: Vec<ResumePackage>,
    pub open_gaps: Vec<ResumeGap>,
    /// Company inspection includes unbound actions; the authorized project endpoint
    /// includes only actions whose durable binding proves this project.
    pub unknown_actions: Vec<ResumeUnknownAction>,
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, schemars::JsonSchema)]
pub struct ResumePackage {
    pub issue_uid: String,
    pub generation: u64,
    pub revision_id: Option<String>,
    pub owner_id: Option<String>,
    pub phase: String,
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, schemars::JsonSchema)]
pub struct ResumeGap {
    pub subject_id: String,
    pub state: String,
    pub rule_revision: String,
    pub trigger_source: String,
    pub window_key: String,
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, schemars::JsonSchema)]
pub struct ResumeUnknownAction {
    pub event_or_command_id: String,
    pub destination_id: String,
    pub attempts: u32,
    /// Present only when the durable send binding agrees with the outbox and tracking item.
    pub project_id: Option<String>,
    pub target_id: Option<String>,
    /// 上下文引用（P2 任务 3.1 前置）：这条未知动作引自哪条决定 / 哪份委任 / 哪个会话 /
    /// 哪条源事件 / 哪个里程碑。
    ///
    /// 这一版不参与判定，也没有产品写入路径：没有登记时是 `absent`
    /// （宿主查过、确实没登记），与「登记了但读不懂」的 `unsupported` 分开。
    /// 它刻意不与 `authority_epoch` / `policy_version` 混写——那些是安全判定输入。
    pub context_refs: crate::context_refs::ContextRefView,
}

impl ResumeSnapshot {
    pub fn empty(company_id: impl Into<String>, project_id: impl Into<String>) -> Self {
        Self {
            company_id: company_id.into(),
            project_id: project_id.into(),
            generation: 1,
            packages: Vec::new(),
            open_gaps: Vec::new(),
            unknown_actions: Vec::new(),
        }
    }
}

#[cfg(test)]
mod tests {
    use crate::config::BodConfig;
    use crate::domain::Scope;
    use crate::domain::model::{
        AcceptanceCriteria, Assignment, Issue, IssueKind, IssueSpec, Owner, OwnerKind, Phase,
        ResourceMeta, ResourceStatus,
    };
    use crate::domain::queue::{EffectStatus, OutboxDelivery};
    use crate::domain::{DomainId, Version};
    use crate::store::SqliteStore;

    fn config() -> BodConfig {
        BodConfig::default()
    }

    fn sample_issue(uid: &str, project: &str) -> Issue {
        Issue {
            meta: ResourceMeta {
                uid: DomainId::new(uid),
                company_id: DomainId::new("company-default"),
                project_id: Some(DomainId::new(project)),
                resource_version: Version::INITIAL,
                generation: 1,
                deletion_requested_at: None,
            },
            kind: IssueKind::General,
            repository: None,
            spec: IssueSpec {
                title: "接续夹具".to_string(),
                assignment: None,
                acceptance: AcceptanceCriteria { criteria: vec![] },
            },
            status: ResourceStatus {
                phase: Phase::Pending,
                observed_generation: 1,
                conditions: Vec::new(),
            },
        }
    }

    /// 带指派的包：`owner_id` 这一路只有指派了才写得进 `issues.owner_id`。
    fn sample_assigned_issue(uid: &str, project: &str, owner: &str) -> Issue {
        let mut issue = sample_issue(uid, project);
        issue.spec.assignment = Some(Assignment {
            owner: Owner {
                kind: OwnerKind::Agent,
                id: DomainId::new(owner),
            },
            scope: Scope {
                company_id: DomainId::new("company-default"),
                project_id: Some(DomainId::new(project)),
                issue_id: Some(DomainId::new(uid)),
            },
            grant_revision: 3,
        });
        issue
    }

    fn table_count(store: &SqliteStore, table: &str) -> i64 {
        store
            .read_connection()
            .query_row(&format!("SELECT COUNT(*) FROM {table}"), [], |row| {
                row.get(0)
            })
            .expect("计数")
    }

    #[test]
    fn an_empty_project_resumes_at_generation_one_without_writing() {
        let store = SqliteStore::in_memory(&config()).expect("内存库");
        let before_issues = table_count(&store, "issues");
        let before_outbox = table_count(&store, "outbox_deliveries");
        let snapshot = store
            .inspect_resume("company-default", "project-missing")
            .expect("空项目也应装配");
        assert_eq!(snapshot.generation, 1);
        assert!(snapshot.packages.is_empty());
        assert!(snapshot.open_gaps.is_empty());
        assert!(snapshot.unknown_actions.is_empty());
        assert_eq!(table_count(&store, "issues"), before_issues);
        assert_eq!(table_count(&store, "outbox_deliveries"), before_outbox);
        // 「代次为 1」有两种来源：真的没有改组记录，或凭空补了一行。只断言返回 1
        // 分不出这两者，所以要断言表里没有行——不得伪造一代改组记录。
        assert_eq!(
            table_count(&store, "organization_generations"),
            0,
            "空项目不得留下改组记录"
        );
    }

    #[test]
    fn packages_and_unknown_actions_are_listed_and_foreign_company_is_excluded() {
        let mut store = SqliteStore::in_memory(&config()).expect("内存库");
        {
            let uow = store.transaction().expect("事务");
            uow.insert_issue(&sample_issue("issue-1", "project-alpha"))
                .expect("插包");
            // 第二个包带指派：`owner_id` 与「包侧代次 / 修订指针」两条只有这种包才走得到。
            uow.insert_issue(&sample_assigned_issue(
                "issue-2",
                "project-alpha",
                "agent-7",
            ))
            .expect("插带指派的包");
            uow.put_outbox(&OutboxDelivery {
                event_or_command_id: "cmd-unknown".to_string(),
                destination_id: "dest-a".to_string(),
                company_id: DomainId::new("company-default"),
                queue_key: "q-1".to_string(),
                request_digest: "d1".to_string(),
                status: EffectStatus::Unknown,
                attempts: 2,
                next_due_at_ms: 0,
                result_ref: None,
                created_at_ms: 10,
            })
            .expect("本公司未知动作");
            uow.put_outbox(&OutboxDelivery {
                event_or_command_id: "cmd-other".to_string(),
                destination_id: "dest-b".to_string(),
                company_id: DomainId::new("company-other"),
                queue_key: "q-2".to_string(),
                request_digest: "d2".to_string(),
                status: EffectStatus::Unknown,
                attempts: 1,
                next_due_at_ms: 0,
                result_ref: None,
                created_at_ms: 11,
            })
            .expect("外公司未知动作");
            uow.put_outbox(&OutboxDelivery {
                event_or_command_id: "cmd-ok".to_string(),
                destination_id: "dest-c".to_string(),
                company_id: DomainId::new("company-default"),
                queue_key: "q-3".to_string(),
                request_digest: "d3".to_string(),
                status: EffectStatus::Confirmed,
                attempts: 1,
                next_due_at_ms: 0,
                result_ref: Some("ok".to_string()),
                created_at_ms: 12,
            })
            .expect("已确认不得进未知列表");
            uow.commit().expect("提交");
        }
        // 包侧代次与业务修订指针：`030` 给每个包自动种一行代次 1，改组才推进。
        // 直接改到「改过组」的形态，否则这一路读的永远是与兜底同值的 1。
        store
            .execute_batch_for_test(
                "UPDATE work_package_tiers
                    SET generation = 2, revision_id = 'rev-7', updated_at_ms = 20
                  WHERE company_id = 'company-default' AND issue_uid = 'issue-2'",
            )
            .expect("包侧代次");

        let snapshot = store
            .inspect_resume("company-default", "project-alpha")
            .expect("应能装配");
        assert_eq!(snapshot.generation, 1, "项目没有改组记录，代次仍是 1");
        assert_eq!(snapshot.packages.len(), 2);
        // 按 uid 排序：issue-1 未指派、未改组，issue-2 指派给 agent-7、包侧代次 2。
        assert_eq!(snapshot.packages[0].issue_uid, "issue-1");
        assert_eq!(snapshot.packages[0].generation, 1);
        assert_eq!(snapshot.packages[0].owner_id, None, "未指派的包不猜责任人");
        assert_eq!(
            snapshot.packages[0].revision_id, None,
            "未改组的包没有修订指针"
        );
        assert_eq!(snapshot.packages[1].issue_uid, "issue-2");
        assert_eq!(snapshot.packages[1].generation, 2, "包侧代次来自 tiers 行");
        assert_eq!(
            snapshot.packages[1].owner_id.as_deref(),
            Some("agent-7"),
            "责任人来自 issues.owner_id"
        );
        assert_eq!(
            snapshot.packages[1].revision_id.as_deref(),
            Some("rev-7"),
            "业务修订指针来自 tiers.revision_id"
        );
        assert_eq!(
            snapshot
                .unknown_actions
                .iter()
                .map(|row| (
                    row.event_or_command_id.as_str(),
                    row.destination_id.as_str()
                ))
                .collect::<Vec<_>>(),
            vec![("cmd-unknown", "dest-a")],
            "未知动作要同时给出稳定标识与目的地"
        );
        assert_eq!(snapshot.unknown_actions[0].attempts, 2);
        assert!(
            snapshot
                .unknown_actions
                .iter()
                .all(|row| row.event_or_command_id != "cmd-ok")
        );
    }
}
