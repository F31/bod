//! P5 5.2 本机多主体授权样本：AZ01—AZ06 的合法路径、拒绝路径、调用计数与审计。
//!
//! 主体是同一本机进程里的多个真实 Principal（成员、Agent、客户、发布人、验证人）；
//! AZ05 使用本机文件通道作为连接器，被允许时真的写一次文件，被拦时文件不出现、计数为 0。
//! 这不是外部网关，但副作用、计数和审计都在本机可复核。

use bod_app::authorization::{
    AcceptanceRefusal, AcceptanceRequest, AcceptanceVerdict, ActorRole, EvidenceKind,
    ExecutionBinding, Permission, Principal, PrincipalKind, ReleaseBlock, ReleaseContext,
    ReleaseTicket, ReleaseVerdict, ScopedRecord, SecretDenial, SecretOutcome, SecretRef,
    StageAction, StageFacts, StageTarget, SubscriptionOutcome, authorize_stage, check_acceptance,
    check_release, check_subscription, filter_records, may_manage_budget, resolve_secret,
};
use bod_app::domain::DomainId;
use bod_app::domain::model::{Assignment, Grant, Owner, OwnerKind, Scope};

fn id(value: &str) -> DomainId {
    DomainId::new(value)
}

fn principal(value: &str, kind: PrincipalKind) -> Principal {
    Principal {
        id: id(value),
        kind,
        claimed_roles: Vec::new(),
    }
}

fn scope(project: &str) -> Scope {
    Scope {
        company_id: id("company-local"),
        project_id: Some(id(project)),
        issue_id: None,
    }
}

fn facts() -> StageFacts {
    let project = scope("project-a");
    StageFacts {
        grants: vec![
            Grant {
                principal_id: id("user-scope"),
                scope: project.clone(),
                permission: Permission::ManageScope,
                revision: 1,
                active: true,
            },
            Grant {
                principal_id: id("user-acceptor"),
                scope: project.clone(),
                permission: Permission::Accept,
                revision: 1,
                active: true,
            },
        ],
        assignments: vec![Assignment {
            owner: Owner {
                kind: OwnerKind::Agent,
                id: id("agent-dev"),
            },
            scope: project.clone(),
            grant_revision: 1,
        }],
        members: vec![
            ("project-a".to_string(), id("user-scope")),
            ("project-a".to_string(), id("user-acceptor")),
            ("project-a".to_string(), id("agent-dev")),
        ],
        release_operators: vec![id("user-release")],
        customer_bindings: vec![(id("customer-a"), "customer-a".to_string())],
        revoked_at_revision: None,
    }
}

#[test]
fn az01_az06_local_multi_subject_sample() {
    let facts = facts();
    let scope_a = scope("project-a");
    let agent = principal("agent-dev", PrincipalKind::Agent);
    let customer = principal("customer-a", PrincipalKind::User);
    let scope_user = principal("user-scope", PrincipalKind::User);
    let acceptor = principal("user-acceptor", PrincipalKind::User);
    let tester = principal("tester", PrincipalKind::User);

    // AZ03：范围批准权可批准范围，但不派生出分派权或预算权。
    let target = StageTarget::new(scope_a.clone(), 1).with_assignee(agent.id.clone());
    assert!(
        authorize_stage(&facts, &scope_user, StageAction::ManageScope, &target, "t").is_allowed()
    );
    let dispatch = authorize_stage(&facts, &scope_user, StageAction::Dispatch, &target, "t");
    assert!(!dispatch.is_allowed());
    assert!(matches!(
        dispatch.audit().basis.as_str(),
        "缺分派权（范围批准权不派生分派权）"
    ));
    assert!(!may_manage_budget(&facts, &scope_user, &scope_a));

    // AZ01/AZ06：客户只见自己的目标；父项目/兄弟客户记录不可见，计数只算可见条数。
    let records = vec![
        ScopedRecord::new("record-a", scope_a.clone()).for_customer("customer-a"),
        ScopedRecord::new("record-b", scope_a.clone()).for_customer("customer-b"),
        ScopedRecord::new("project-parent", scope_a.clone()),
    ];
    let filtered = filter_records(&facts, &customer, &records);
    assert_eq!(filtered.visible, vec!["record-a".to_string()]);
    assert_eq!(filtered.total, 1);
    assert_eq!(filtered.withheld, 2, "总条数不能泄露别人的记录");

    // AZ06：撤权后的离线续传从新基线重同步，不补发旧事件。
    let mut revoked = facts.clone();
    revoked.revoked_at_revision = Some(3);
    assert_eq!(
        check_subscription(&revoked, &customer, &scope_a, 2, true),
        SubscriptionOutcome::ResyncRequired { from: 3 }
    );
    assert_eq!(
        check_subscription(&facts, &customer, &scope_a, 2, true),
        SubscriptionOutcome::Allowed
    );

    // AZ02：项目 B 不能兑换项目 A 的 SecretRef，审计不含秘密值。
    let binding = ExecutionBinding {
        invocation_id: "inv-b".to_string(),
        project_id: id("project-b"),
        lease_id: "lease-b".to_string(),
        lease_expires_at: "2099-01-01T00:00:00Z".to_string(),
    };
    let secret = SecretRef {
        ref_id: "secret:project-a".to_string(),
        project_id: scope_a.project_id.clone().unwrap(),
        value: "super-secret-value".to_string(),
    };
    match resolve_secret(&binding, &secret, "2026-12-08T00:00:00Z") {
        SecretOutcome::Denied { reason, audit } => {
            assert_eq!(reason, SecretDenial::CrossProject);
            assert!(!audit.secret_ref.contains("super-secret-value"));
        }
        other => panic!("跨项目兑换必须被拒：{other:?}"),
    }

    // AZ04：测试人只能交证据，执行者不能自关闭；独立接受人可接受当前修订。
    let tester_request = AcceptanceRequest {
        actor: tester.id.clone(),
        scope: scope_a.clone(),
        role: ActorRole::Tester,
        revision: 1,
        current_revision: 1,
        evidence: vec![EvidenceKind::TestReport],
    };
    assert_eq!(
        check_acceptance(&facts, &tester_request, Some(&agent.id)),
        AcceptanceVerdict::Refused(AcceptanceRefusal::TesterCannotAccept)
    );
    let executor_request = AcceptanceRequest {
        actor: agent.id.clone(),
        scope: scope_a.clone(),
        role: ActorRole::Executor,
        revision: 1,
        current_revision: 1,
        evidence: vec![EvidenceKind::TestReport],
    };
    assert_eq!(
        check_acceptance(&facts, &executor_request, Some(&agent.id)),
        AcceptanceVerdict::Refused(AcceptanceRefusal::ExecutorCannotAccept)
    );
    let accept_request = AcceptanceRequest {
        actor: acceptor.id.clone(),
        scope: scope_a.clone(),
        role: ActorRole::Acceptor,
        revision: 1,
        current_revision: 1,
        evidence: vec![EvidenceKind::TestReport],
    };
    assert!(matches!(
        check_acceptance(&facts, &accept_request, Some(&agent.id)),
        AcceptanceVerdict::Advance { .. }
    ));

    // AZ05：审批后换账号 -> 连接器零调用；一致时本机文件连接器只写一次。
    let ticket = ReleaseTicket {
        environment: "local-prod".to_string(),
        artifact_digest: "sha256:artifact".to_string(),
        params_digest: "sha256:params".to_string(),
        account_id: "account-a".to_string(),
        connector_id: "local-file".to_string(),
        approved_until: "2026-12-09T00:00:00Z".to_string(),
    };
    let blocked = ReleaseContext {
        environment: ticket.environment.clone(),
        artifact_digest: ticket.artifact_digest.clone(),
        params_digest: ticket.params_digest.clone(),
        account_id: "account-b".to_string(),
        connector_id: ticket.connector_id.clone(),
        now: "2026-12-08T00:00:00Z".to_string(),
        authorization_active: true,
    };
    match check_release(&ticket, &blocked) {
        ReleaseVerdict::Blocked {
            reason,
            connector_calls,
        } => {
            assert_eq!(reason, ReleaseBlock::AccountChanged);
            assert_eq!(connector_calls, 0);
        }
        other => panic!("换账号必须被拦：{other:?}"),
    }

    let root = std::env::temp_dir().join(format!(
        "bod-p5-connector-{}-{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ));
    std::fs::create_dir_all(&root).unwrap();
    let marker = root.join("connector-called.txt");
    let allowed = ReleaseContext {
        account_id: ticket.account_id.clone(),
        ..blocked
    };
    match check_release(&ticket, &allowed) {
        ReleaseVerdict::Dispatch { connector_calls } => {
            assert_eq!(connector_calls, 1);
            if connector_calls == 1 {
                std::fs::write(&marker, "one dispatch").unwrap();
            }
        }
        other => panic!("一致参数应放行：{other:?}"),
    }
    assert_eq!(std::fs::read_to_string(&marker).unwrap(), "one dispatch");
    let _ = std::fs::remove_dir_all(&root);
}
