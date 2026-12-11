//! §11 交付跟踪与答复草稿的应用接口（P8 2.2 路径冻结；切片 1 / 3.1 写路由 `served`）。
//!
//! 本模块声明产品接口路由与契约，并把五条 POST 接到既有 `delivery_write` /
//! `send_draft` 入口。3.4 另加 `POST /delivery-send-intents/{id}/dispatch`：
//! 写宿主按已登记渠道调用 `upload_file`，请求不含文件字节（5.1 之后
//! `bod tracking upload` 打的就是这条，目的地只在渠道登记时绑定）。3.5 另加
//! `POST /delivery-tracking/{id}/corrections`：经 `delivery_write::create_correction`
//! 追加独立更正对象，不改写原答复。不复制第二套幂等或审计。3.3 钉住：同键重放
//! 返回首次跟踪项、同键异载荷 409、`expected_version` 冲突什么都不写，且 CLI
//! 的 `import_delivery_source` 能命中 HTTP 写下的回执。3.6 把 `send` 登记进
//! HTTP `ACTIONS`：`allowed_actions` 对成员列出 `link-source`/`draft`，无草稿
//! 不列 `send`，只读副本入口为空。4.1 增加工作台三条列表 GET
//! （`/api/v1/workbench/assignments|decisions|deliverables`）：`served`，过滤在
//! 返回前完成，`total` 等于可见条数。4.2 把待决装配成覆盖待核实 / 发送被拦 /
//! 回执未知 / Question / 对账；动作只列已 served 入口。4.3
//! `POST /workbench/decisions/{id}` 带预期修订与幂等键，派到既有写入口。
//! 4.4 交办 POST 只开放 `import-artifact` / `import-git`。
//!
//! 三条必须写下来的判断：
//!
//! 1. **单独一张路由表，不并入 `/_bod/*`**。控制面的凭据是本机会话密钥，只证明
//!    「同一个用户在本机」；§11 的操作要求按 §34.12 的**主体与目标**判定权限。
//!    混在一张表里，文档就会把两种鉴权写成同一种，客户端无从判断。
//! 2. **`served` 不得声明 501**。未装配主体或写端口时回 `BOD_API_DENIED`，
//!    与 GET 同口径；那是装配缺失，不是「未实现」。
//! 3. **主体由会话装配，不由请求体自报**。`correlation_id` 由入口生成，
//!    禁止用幂等键顶替。

use schemars::JsonSchema;
use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};

use crate::host_handshake::HostServer;
use crate::http_router::{
    Auth, Contract, ContractBody, ContractResponse, EndpointRequest, Method, QueryParam, Reply,
    Route, RouteError,
};
use crate::store::facts::StageFactsError;

/// 产品接口前缀。分发层按它选择路由表（`host_handshake::handle`），
/// 所以注入式的前缀表与路由表必须一致——`openapi_contract` 有测试守这一条。
pub const PREFIX: &str = "/api/v1";

/// 每条计划中路由统一用在 401 上的拒绝码。
///
/// 名字只说「API 拒绝」，不说「范围不足」：字符串由 `RecordRejection` 派生（单一来源），
/// 但路由**只用第一档**——§8.1 的可见性与动作判定尚未接线，此时回 `BOD_SCOPE_DENIED`
/// 会把未实现的判定说成已实现的判定。三档码齐备而只用一档，是当前实现进度的如实表述。
pub const DENIED_CODE: &str = crate::authorization::RecordRejection::ApiDenied.as_code();

/// 计划中操作的统一 501 码。
pub const NOT_IMPLEMENTED_CODE: &str = "BOD_NOT_IMPLEMENTED";

// ---------------------------------------------------------------------------
// 读端口与请求主体（P8 3.6 B3 / B5）
// ---------------------------------------------------------------------------

/// 产品接口的请求主体：**谁**，以及**在哪个公司**。
///
/// 两者绑在一起是有意的。`Principal`（`bod-core`）只回答「是谁」，不带公司——
/// 主体与公司的关系是部署事实，不是主体定义的一部分。而装配 `StageFacts` 需要
/// `company_id`，接口层又不能从请求体里取（「Company 由主体解析得出，不由请求体声明」），
/// 所以这项对应由宿主在装配时给出。
///
/// **尚未决定的是「谁」从哪来**（会话 → 成员映射 / 宿主配置 / 请求头自报）。
/// 本结构不预设答案：宿主拿到主体后传进来，接口层只负责用。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DeliveryActor {
    pub company_id: String,
    pub principal: crate::authorization::Principal,
}

/// 交付跟踪的只读端口：宿主注入，接口层只依赖这个 trait，不依赖 `SqliteStore`。
///
/// 三条约束：
/// - **只读**：这些方法都不写库、不产生审计、不派发。
/// - **失败不降级**：读不出来返回 `StageFactsError`（503 / `BOD_FACTS_UNAVAILABLE`），
///   不得退回空事实。空事实会让每个请求都 `BOD_NOT_FOUND`，与「对象真不存在」不可区分。
/// - **一次请求一份**：调用方在单次请求内只调一次 `stage_facts`，不要放进循环。
pub trait TrackingRead: Send + Sync {
    /// 按主体装配授权事实（库侧实现见 `store::facts`）。
    fn stage_facts(
        &self,
        company_id: &str,
        principal: &crate::authorization::Principal,
    ) -> Result<crate::authorization::StageFacts, StageFactsError>;

    /// 读一条跟踪项的完整视图。`None` 表示这一条不存在（或不属于该公司）。
    fn tracking_view(
        &self,
        company_id: &str,
        tracking_id: &str,
    ) -> Result<Option<crate::delivery_tracking::TrackingView>, StageFactsError>;

    /// 交付物详情（6.5 屏幕 3.3–3.4）。默认 `None`：测试替身不必为了编译实现它，
    /// 而 `None` 在 HTTP 上就是 404——不会默默给出一份空详情。
    fn deliverable_detail(
        &self,
        _company_id: &str,
        _tracking_id: &str,
    ) -> Result<Option<crate::deliverable_detail::DetailRows>, StageFactsError> {
        Ok(None)
    }

    /// 一条对象的上下文引用（P2 任务 3.1 前置）。
    ///
    /// 默认返回 `absent`（宿主查过、没登记）：测试替身不必实现，而「没登记」与
    /// 「登记了但读不懂」在界面上含义不同，所以给的是明确状态而不是一个空结构。
    /// 这一条**不参与判定**——它只回答「这条东西引自哪儿」。
    fn context_refs(
        &self,
        _company_id: &str,
        _subject_kind: &str,
        _subject_id: &str,
    ) -> Result<crate::context_refs::ContextRefView, StageFactsError> {
        Ok(crate::context_refs::ContextRefView::absent())
    }

    /// 列出本公司跟踪项（有界）。默认空：测试替身不必实现列表。
    fn list_tracking(
        &self,
        _company_id: &str,
    ) -> Result<Vec<crate::delivery_tracking::TrackingRow>, StageFactsError> {
        Ok(Vec::new())
    }

    fn list_send_intents(
        &self,
        _company_id: &str,
    ) -> Result<Vec<crate::delivery_send::SendIntentSnapshot>, StageFactsError> {
        Ok(Vec::new())
    }

    fn list_reconciliation_cases(
        &self,
        _company_id: &str,
    ) -> Result<Vec<crate::recovery_models::ReconciliationCase>, StageFactsError> {
        Ok(Vec::new())
    }

    fn list_decision_questions(
        &self,
        _company_id: &str,
    ) -> Result<Vec<crate::workbench_projection::QuestionFact>, StageFactsError> {
        Ok(Vec::new())
    }

    /// 列出本公司的答复更正，供待决时间线记终止结局（2.3）。默认空：
    /// 测试替身不必为了编译实现它；空只表示「没有更正」，不会把待决错判成已终止。
    fn list_corrections(
        &self,
        _company_id: &str,
    ) -> Result<Vec<crate::deliverable_detail::CorrectionRecord>, StageFactsError> {
        Ok(Vec::new())
    }

    /// 到期复核（只读）。默认 `None`：未装配就是 404，不返回空复核。
    fn retention_review(
        &self,
        _company_id: &str,
        _principal: &crate::authorization::Principal,
        _now_ms: i64,
    ) -> Result<Option<crate::retention_review::RetentionReviewView>, StageFactsError> {
        Ok(None)
    }

    /// PM02 影响预览（只读）。默认 `None`：未装配就是 404，不给空影响面。
    fn impact_preview(
        &self,
        _company_id: &str,
        _project_id: &str,
        _work_package_revision: &str,
        _compare_to: Option<&str>,
        _principal: &crate::authorization::Principal,
    ) -> Result<Option<crate::impact_preview::ImpactPreviewView>, StageFactsError> {
        Ok(None)
    }

    /// 缺少实现时拒绝，不能退回公司级接续视图。
    fn project_resume(
        &self,
        _company_id: &str,
        _project_id: &str,
        _principal: &crate::authorization::Principal,
    ) -> Result<ProjectResumeRead, StageFactsError> {
        Ok(ProjectResumeRead::NotFound)
    }
    /// 读管理委任（P2 4.4）。默认 `None`：测试替身不必实现，真实宿主未装配时按 404。
    fn management_scope_view(
        &self,
        _company_id: &str,
        _principal: &crate::authorization::Principal,
        _scope: &crate::manager_transfer::ManagementScope,
        _at: &str,
    ) -> Result<Option<crate::management_api::ManagementScopeView>, StageFactsError> {
        Ok(None)
    }

    // 材料处置（1.4 / 1.5）。默认实现都是「查过、没有」而不是空章：
    // 测试替身不必实现，但真实宿主装上后读不到就是 404，不猜一个预览出来。
    fn material_scope(
        &self,
        _company_id: &str,
        _material_id: &str,
    ) -> Result<Option<crate::material_disposal_api::MaterialScope>, StageFactsError> {
        Ok(None)
    }

    fn material_disposal_preview(
        &self,
        _company_id: &str,
        _material_id: &str,
        _action: crate::material_disposal::DisposalAction,
        _viewer_principal_id: &str,
        _focus_target_id: &str,
        _now_ms: i64,
    ) -> Result<Option<crate::material_disposal::DisposalPreview>, StageFactsError> {
        Ok(None)
    }

    fn material_disposal_receipt(
        &self,
        _company_id: &str,
        _disposal_id: &str,
    ) -> Result<Option<crate::material_disposal::Receipt>, StageFactsError> {
        Ok(None)
    }

    /// 回执所属材料。与 `material_disposal_receipt` 分开读：回执按 disposal_id
    /// 唯一，不按材料唯一，跨材料取回执必须在这里挡住。
    fn material_of_disposal(
        &self,
        _company_id: &str,
        _disposal_id: &str,
    ) -> Result<Option<String>, StageFactsError> {
        Ok(None)
    }

    /// 最近一次恢复批与当前对外读取闸门。从未恢复过视为开放，与库层同口径。
    fn material_recovery_state(
        &self,
        _company_id: &str,
    ) -> Result<
        (
            bool,
            Option<crate::store::material_disposal::RecoveryRunRow>,
        ),
        StageFactsError,
    > {
        Ok((true, None))
    }
    /// 读一条主体凭据（不含明文，只含摘要与状态）。
    fn subject_credential(
        &self,
        company_id: &str,
        credential_id: &str,
    ) -> Result<Option<crate::subject_credential::CredentialRow>, StageFactsError>;

    /// 列本公司的全部主体凭据（`credential` 明文永不出现）。
    fn subject_credentials(
        &self,
        company_id: &str,
    ) -> Result<Vec<crate::subject_credential::CredentialRow>, StageFactsError>;

    /// 有效凭据数。用于「有凭据即关闭 OS 身份回退」的机械开关。
    fn active_subject_credential_count(
        &self,
        company_id: &str,
        now_ms: i64,
    ) -> Result<i64, StageFactsError>;

    /// 用长期凭据换令牌前的校验；失败一律 `None`（不区分不存在/过期/已撤销）。
    fn authenticate_subject_credential(
        &self,
        company_id: &str,
        presented: &str,
        now_ms: i64,
    ) -> Result<Option<crate::subject_credential::CredentialRow>, StageFactsError>;
}

/// 产品写端口：handler 是 `&HostServer`，实现用 Mutex 给出 `&mut SqliteStore`。
///
/// 导入/关联/观察/草稿/发送/更正转给 `delivery_write`；dispatch 转给
/// `file_upload_channel::dispatch_registered_upload`。不在接口层另写幂等或审计。
pub trait TrackingWrite: Send + Sync {
    fn import_source(
        &self,
        actor: &crate::authorization::Principal,
        command: &crate::delivery_source::ImportSourceCommand,
        now_ms: i64,
    ) -> Result<crate::delivery_source::ImportOutcome, crate::store::StoreError>;

    fn append_link(
        &self,
        actor: &crate::authorization::Principal,
        command: &crate::delivery_link::AppendLinkCommand,
        now_ms: i64,
    ) -> Result<crate::delivery_link::LinkOutcome, crate::store::StoreError>;

    fn record_observation(
        &self,
        actor: &crate::authorization::Principal,
        command: &crate::delivery_observation::RecordObservationCommand,
        now_ms: i64,
    ) -> Result<crate::delivery_observation::RecordObservationOutcome, crate::store::StoreError>;

    /// 登记一条客户签收回执（独立于内部接受与覆盖判定）。
    fn record_acceptance_receipt(
        &self,
        actor: &crate::authorization::Principal,
        command: &crate::delivery_acceptance::AcceptanceReceiptCommand,
        now_ms: i64,
    ) -> Result<crate::delivery_acceptance::AcceptanceReceiptOutcome, crate::store::StoreError>;

    /// 登记显式依赖边（PM02）。
    fn register_impact_edge(
        &self,
        actor: &crate::authorization::Principal,
        command: &crate::impact_edges::ImpactEdgeCommand,
        now_ms: i64,
    ) -> Result<crate::impact_edges::ImpactEdgeOutcome, crate::store::StoreError>;

    /// 登记附件引用（字节已在 CAS；复用材料读权）。
    fn register_attachment(
        &self,
        actor: &crate::authorization::Principal,
        command: &crate::delivery_attachment::AttachmentCommand,
        now_ms: i64,
    ) -> Result<crate::delivery_attachment::AttachmentOutcome, crate::store::StoreError>;

    /// 核对目标的当前事实（功能开关状态、受影响人群是否已知）。
    ///
    /// 与 `record_observation` 并列而不是它的一个观察类别：观察追加历史行，
    /// 这里改写目标行的两列现状，判定读的正是后者。
    fn record_target_facts(
        &self,
        actor: &crate::authorization::Principal,
        command: &crate::delivery_target_facts::RecordTargetFactsCommand,
        now_ms: i64,
    ) -> Result<crate::delivery_target_facts::RecordTargetFactsOutcome, crate::store::StoreError>;

    /// 登记一条设备签署（V16-T5 / 1.8 ① 的入口）。
    ///
    /// 只写「已经验过的」那一条：验签要的是「此刻目标是什么版本」，那是调用方读到
    /// 目标事实之后的事。在库层再判一次，等于同一件事有两处判据，而两处判完之后
    /// 仍然不知道调用方按哪一版签的。
    fn record_signoff(
        &self,
        row: &crate::store::signoff::NewSignoff<'_>,
    ) -> Result<(), crate::store::StoreError>;

    /// 登记本地文件渠道（`bod channel register` 的宿主入口）。
    ///
    /// 渠道身份是**打开目录读到的 volume/file**，不是调用方给的路径字符串：
    /// 观测由宿主现场 `DirectoryObservation::capture` 采集后交下来。
    fn register_file_channel(
        &self,
        command: &crate::file_upload_channel::FileChannelCommand<'_>,
        observation: &crate::repository_identity::DirectoryObservation,
    ) -> Result<crate::file_upload_channel::FileChannelMutation, crate::store::StoreError>;

    /// 撤销本地文件渠道（`bod channel revoke` 的宿主入口）。只按 id 停用，不动目录。
    fn revoke_file_channel(
        &self,
        command: &crate::file_upload_channel::FileChannelCommand<'_>,
    ) -> Result<crate::file_upload_channel::FileChannelMutation, crate::store::StoreError>;

    /// 判一次计算档位并在同一事务里写入（`bod tier decide` 的宿主入口）。
    ///
    /// `company_id` 与 `actor` 由装配时定，不接受命令自报（ADR-0007/0011）。
    fn decide_tier(
        &self,
        command: &crate::tier_command::TierCommand,
        company_id: &str,
        actor: &crate::authorization::Principal,
        now_ms: i64,
    ) -> Result<crate::tier_command::TierDecisionReport, crate::tier_command::TierCommandError>;

    /// 装配 → 研判 → 规划 → 提交一次协调改组（`bod coordination regroup` 的宿主入口）。
    ///
    /// 公司/主体由装配时定，命令不接受自报；结论从同一事务写下的运行记录回读。
    fn regroup_coordination(
        &self,
        command: &crate::coordination_command::RegroupCommand,
        company_id: &str,
        actor: &crate::authorization::Principal,
        now_ms: i64,
    ) -> Result<
        crate::coordination_command::RegroupReport,
        crate::coordination_command::RegroupCommandError,
    >;

    /// 签发一条主体凭据（明文只返回一次）。
    fn issue_subject_credential(
        &self,
        command: &crate::subject_credential::IssueCommand,
        actor: &DeliveryActor,
        now_ms: i64,
    ) -> Result<
        crate::subject_credential::IssuedCredential,
        crate::subject_credential::CredentialError,
    >;

    /// 撤销一条主体凭据（幂等：已撤销返回当前视图）。
    fn revoke_subject_credential(
        &self,
        command: &crate::subject_credential::RevokeCommand,
        actor: &DeliveryActor,
        now_ms: i64,
    ) -> Result<crate::subject_credential::CredentialView, crate::subject_credential::CredentialError>;

    /// 执行一次仓库命令（`bod repository ...` 的宿主入口）。
    ///
    /// 17 个操作都落库（检查命令写不可变检查行），因此全部经宿主；
    /// 观察由宿主采集，CAS 根由宿主提供，CLI 不接触业务库。
    fn repository_command(
        &self,
        request: &crate::repository_host::RepositoryCommandRequest,
        actor: &crate::authorization::Principal,
        company_id: &str,
        cas_root: &std::path::Path,
        now_ms: i64,
    ) -> Result<String, String>;

    fn create_draft(
        &self,
        actor: &crate::authorization::Principal,
        command: &crate::delivery_draft::CreateDraftCommand,
        now_ms: i64,
    ) -> Result<crate::delivery_draft::CreateDraftOutcome, crate::store::StoreError>;

    fn send_draft(
        &self,
        actor: &crate::authorization::Principal,
        command: &crate::delivery_send::SendDraftCommand,
        now_ms: i64,
    ) -> Result<crate::delivery_send::SendDraftOutcome, crate::store::StoreError>;

    /// 出站前重验（P8 6.2，5.1 的入口）。不调用渠道，`ready=true` 不等于已发出。
    fn check_send_intent(
        &self,
        actor: &crate::authorization::Principal,
        command: &crate::delivery_send::CheckSendIntentCommand,
        now_ms: i64,
    ) -> Result<crate::delivery_send::SendCheckOutcome, crate::store::StoreError>;

    /// 对账登记（P8 6.3，5.1 的入口）。只接受 `unknown` / `not-dispatched`。
    fn reconcile_send_intent(
        &self,
        actor: &crate::authorization::Principal,
        command: &crate::delivery_send::ReconcileSendIntentCommand,
        now_ms: i64,
    ) -> Result<crate::delivery_send::ReconcileOutcome, crate::store::StoreError>;

    fn dispatch_send_intent(
        &self,
        request: &crate::file_upload_channel::RegisteredUploadRequest,
        now_ms: i64,
    ) -> Result<crate::file_upload_channel::FileUploadReceipt, crate::store::StoreError>;

    /// 受理一条**制品分发意图**（P10 2.1，5.1 的入口）。只登记六项绑定，不调用渠道。
    ///
    /// 与 `dispatch_send_intent` 是两回事：这条登记「哪一版制品发往哪个目的地」，
    /// 那条按已登记渠道真的写出文件。
    fn accept_dispatch_intent(
        &self,
        command: &crate::delivery_dispatch::AcceptDispatchCommand,
        now_ms: i64,
    ) -> Result<crate::delivery_dispatch::DispatchAcceptOutcome, crate::store::StoreError>;

    /// 出站前按原绑定重验制品分发意图（P10 2.2，5.1 的入口）。不调用渠道。
    fn recheck_dispatch_intent(
        &self,
        command: &crate::delivery_dispatch::RecheckDispatchCommand,
        now_ms: i64,
    ) -> Result<crate::delivery_dispatch::DispatchCheckOutcome, crate::store::StoreError>;

    /// 受理一条部署纠正意图（P11 2.2 / MP-T6，5.1 的入口）。只登记，不调用渠道。
    ///
    /// 与 `create_correction`（P8 答复更正）不是一回事：那条改的是发给客户的答复，
    /// 这条是「已落到环境的部署要回滚或重部署」，绑原分发行、要独立授权。
    ///
    /// 不带 `actor`：判定全部读库里已登记的事实（原分发行、验收、通道策略、授予、
    /// 逐次批准），`requested_by` 由装配方从会话主体填进命令，与 P10 受理同形。
    /// 加一道成员闸门会造出 CLI 直连时没有的拒绝类——那是行为变更，不随宿主化做。
    fn accept_deploy_correction(
        &self,
        command: &crate::delivery_deploy_correction::AcceptDeployCorrectionCommand,
        now_ms: i64,
    ) -> Result<crate::delivery_deploy_correction::DeployCorrectionOutcome, crate::store::StoreError>;

    fn create_correction(
        &self,
        actor: &crate::authorization::Principal,
        command: &crate::delivery_correction::CreateCorrectionCommand,
        now_ms: i64,
    ) -> Result<crate::delivery_correction::CreateCorrectionOutcome, crate::store::StoreError>;

    fn tracking_id_for_source(
        &self,
        company_id: &str,
        source_id: &str,
    ) -> Result<Option<String>, crate::store::StoreError>;

    /// 按「跟踪项的来源 + 内容摘要」回查修订 ID（连接器观察只带摘要）。
    ///
    /// 修订 ID 不是摘要（[`crate::delivery_source::source_revision_id`]），所以端点不能
    /// 拿摘要去撞 ID；回查落在库上，端点在两条路径（CLI 直连与宿主）上共用同一份实现。
    fn source_revision_id_for_digest(
        &self,
        company_id: &str,
        tracking_id: &str,
        digest: &str,
    ) -> Result<Option<String>, crate::store::StoreError>;

    fn import_git_commit(
        &self,
        request: &crate::git_commit_source::GitCommitImportRequest,
        now_ms: i64,
    ) -> Result<crate::git_commit_source::GitCommitImport, crate::store::StoreError>;

    /// 登记或停用项目成员（切片 1 / 2.1 的命令层，5.3 的入口）。
    ///
    /// 走写端口而不是让 handler 自己拿库：准入判定（`ManageScope`）与写入必须在
    /// 同一个写宿主上完成，否则「判定通过」与「写入落下」之间可以插进另一次撤权。
    fn apply_project_membership(
        &self,
        command: &crate::membership::MembershipCommand<'_>,
    ) -> Result<crate::membership::MembershipOutcome, crate::store::StoreError>;

    /// 登记或停用发布操作人（切片 1 / 2.2，5.3 的入口）。
    fn apply_release_operator(
        &self,
        command: &crate::release_operator::ReleaseOperatorCommand<'_>,
    ) -> Result<crate::release_operator::ReleaseOperatorOutcome, crate::store::StoreError>;

    /// 登记一条持续观察委任（P8 7.3.2，5.1 的入口）。
    ///
    /// 带 `actor` 而不是只读 `command.actor_id`：准入要过 `access_record`，
    /// 它读的是 `StageFacts` + 主体，不是一个字符串。
    fn create_delegation(
        &self,
        actor: &crate::authorization::Principal,
        command: &crate::delivery_delegation::CreateDelegationCommand,
        now_ms: i64,
    ) -> Result<crate::delivery_delegation::CreateDelegationOutcome, crate::store::StoreError>;

    /// 撤销一条持续观察委任（P8 7.3.3）。原委任不改写，撤权是另一条追加事件。
    fn revoke_delegation(
        &self,
        actor: &crate::authorization::Principal,
        command: &crate::delivery_delegation::RevokeDelegationCommand,
        now_ms: i64,
    ) -> Result<crate::delivery_delegation::RevokeDelegationOutcome, crate::store::StoreError>;

    /// 记录一次零写入的拒绝（P8 3.5「拒绝路径留痕」）。
    ///
    /// 放在写端口而不是各个 handler 里：这条约束在两条路径（CLI 直连与宿主）上
    /// 必须是同一份实现，否则宿主化会把留痕悄悄留在旧路径上。语境（谁、哪家公司、
    /// 哪条链、什么时刻）由调用方给——只有它知道这次动作原本要做什么。
    ///
    /// **必须在业务事务之外调用**：拒绝会让业务事务回滚，同事务里的审计行跟着消失。
    fn record_rejection(
        &self,
        event: &crate::audit_log::AuditEvent,
        now_ms: i64,
    ) -> Result<i64, crate::store::StoreError>;

    /// 任命负责人（P2 4.4）。`ManageScope` 与写入都在宿主；请求不含 epoch。
    fn appoint_manager(
        &self,
        company_id: &str,
        actor: &crate::authorization::Principal,
        request: &crate::management_api::AppointManagerRequest,
        now_ms: i64,
    ) -> Result<
        crate::management_api::ManagementAppointmentView,
        crate::management_api::ManagementError,
    >;

    /// 撤任负责人（P2 4.4）。带期望版本；撤任递增 epoch，旧票当场失效。
    fn revoke_manager(
        &self,
        company_id: &str,
        actor: &crate::authorization::Principal,
        appointment_id: &str,
        request: &crate::management_api::RevokeManagerRequest,
        now_ms: i64,
    ) -> Result<
        crate::management_api::ManagementAppointmentView,
        crate::management_api::ManagementError,
    >;

    /// 设置备份保留期（公司管理者；备份本身不改写）。
    fn set_backup_retention(
        &self,
        command: &crate::material_disposal::BackupRetentionCommand,
        now_ms: i64,
    ) -> Result<crate::material_disposal_api::BackupRetentionView, crate::store::StoreError>;

    /// 登记一份已导出副本（材料事实源；不声称删除外部副本）。
    fn record_exported_copy(
        &self,
        command: &crate::material_disposal::ExportedCopyCommand,
        now_ms: i64,
    ) -> Result<crate::material_disposal_api::ExportedCopyView, crate::store::StoreError>;

    /// 材料处置三动作共用一个写入口。删除门禁在库层事务内重算，这里不预判。
    fn dispose_material(
        &self,
        action: crate::material_disposal::DisposalAction,
        command: &crate::store::material_disposal::DisposalCommand<'_>,
        now_ms: i64,
    ) -> Result<crate::store::material_disposal::DisposalOutcome, crate::store::StoreError>;

    /// 恢复：全量重放台账，水位只决定能不能开读。
    fn replay_material_disposals(
        &self,
        command: &crate::store::material_disposal::RecoveryCommand<'_>,
        now_ms: i64,
    ) -> Result<crate::store::material_disposal::RecoveryOutcome, crate::store::StoreError>;
}

impl TrackingWrite for crate::store::read_port::StoreTrackingRead {
    fn appoint_manager(
        &self,
        company_id: &str,
        actor: &crate::authorization::Principal,
        request: &crate::management_api::AppointManagerRequest,
        now_ms: i64,
    ) -> Result<
        crate::management_api::ManagementAppointmentView,
        crate::management_api::ManagementError,
    > {
        self.with_store_mut_typed(
            |store| crate::management_api::appoint(store, company_id, actor, request, now_ms),
            || crate::management_api::ManagementError {
                status: 503,
                code: "BOD_FACTS_UNAVAILABLE",
                message: "写连接互斥量中毒：上一次持锁期间发生 panic".to_string(),
            },
        )
    }

    fn revoke_manager(
        &self,
        company_id: &str,
        actor: &crate::authorization::Principal,
        appointment_id: &str,
        request: &crate::management_api::RevokeManagerRequest,
        now_ms: i64,
    ) -> Result<
        crate::management_api::ManagementAppointmentView,
        crate::management_api::ManagementError,
    > {
        self.with_store_mut_typed(
            |store| {
                crate::management_api::revoke(
                    store,
                    company_id,
                    actor,
                    appointment_id,
                    request,
                    now_ms,
                )
            },
            || crate::management_api::ManagementError {
                status: 503,
                code: "BOD_FACTS_UNAVAILABLE",
                message: "写连接互斥量中毒：上一次持锁期间发生 panic".to_string(),
            },
        )
    }

    fn import_source(
        &self,
        actor: &crate::authorization::Principal,
        command: &crate::delivery_source::ImportSourceCommand,
        now_ms: i64,
    ) -> Result<crate::delivery_source::ImportOutcome, crate::store::StoreError> {
        self.with_store_mut(|store| {
            crate::delivery_write::import_source(store, actor, command, now_ms)
        })
    }

    fn append_link(
        &self,
        actor: &crate::authorization::Principal,
        command: &crate::delivery_link::AppendLinkCommand,
        now_ms: i64,
    ) -> Result<crate::delivery_link::LinkOutcome, crate::store::StoreError> {
        self.with_store_mut(|store| {
            crate::delivery_write::append_link(store, actor, command, now_ms)
        })
    }

    fn record_observation(
        &self,
        actor: &crate::authorization::Principal,
        command: &crate::delivery_observation::RecordObservationCommand,
        now_ms: i64,
    ) -> Result<crate::delivery_observation::RecordObservationOutcome, crate::store::StoreError>
    {
        self.with_store_mut(|store| {
            crate::delivery_write::record_observation(store, actor, command, now_ms)
        })
    }

    fn record_acceptance_receipt(
        &self,
        actor: &crate::authorization::Principal,
        command: &crate::delivery_acceptance::AcceptanceReceiptCommand,
        now_ms: i64,
    ) -> Result<crate::delivery_acceptance::AcceptanceReceiptOutcome, crate::store::StoreError>
    {
        self.with_store_mut(|store| {
            crate::delivery_write::record_acceptance_receipt(store, actor, command, now_ms)
        })
    }

    fn register_attachment(
        &self,
        actor: &crate::authorization::Principal,
        command: &crate::delivery_attachment::AttachmentCommand,
        now_ms: i64,
    ) -> Result<crate::delivery_attachment::AttachmentOutcome, crate::store::StoreError> {
        self.with_store_mut(|store| {
            crate::delivery_write::register_attachment(store, actor, command, now_ms)
        })
    }

    fn register_impact_edge(
        &self,
        actor: &crate::authorization::Principal,
        command: &crate::impact_edges::ImpactEdgeCommand,
        now_ms: i64,
    ) -> Result<crate::impact_edges::ImpactEdgeOutcome, crate::store::StoreError> {
        self.with_store_mut(|store| {
            crate::delivery_write::register_impact_edge(store, actor, command, now_ms)
        })
    }

    fn record_target_facts(
        &self,
        actor: &crate::authorization::Principal,
        command: &crate::delivery_target_facts::RecordTargetFactsCommand,
        now_ms: i64,
    ) -> Result<crate::delivery_target_facts::RecordTargetFactsOutcome, crate::store::StoreError>
    {
        self.with_store_mut(|store| {
            crate::delivery_write::record_target_facts(store, actor, command, now_ms)
        })
    }

    fn record_signoff(
        &self,
        row: &crate::store::signoff::NewSignoff<'_>,
    ) -> Result<(), crate::store::StoreError> {
        self.with_store_mut(|store| store.record_signoff(row))
    }

    fn register_file_channel(
        &self,
        command: &crate::file_upload_channel::FileChannelCommand<'_>,
        observation: &crate::repository_identity::DirectoryObservation,
    ) -> Result<crate::file_upload_channel::FileChannelMutation, crate::store::StoreError> {
        self.with_store_mut(|store| store.register_file_upload_channel(command, observation))
    }

    fn revoke_file_channel(
        &self,
        command: &crate::file_upload_channel::FileChannelCommand<'_>,
    ) -> Result<crate::file_upload_channel::FileChannelMutation, crate::store::StoreError> {
        self.with_store_mut(|store| store.revoke_file_upload_channel(command))
    }

    fn decide_tier(
        &self,
        command: &crate::tier_command::TierCommand,
        company_id: &str,
        actor: &crate::authorization::Principal,
        now_ms: i64,
    ) -> Result<crate::tier_command::TierDecisionReport, crate::tier_command::TierCommandError>
    {
        self.with_store_mut_typed(
            |store| {
                crate::tier_command::decide(store, command, company_id, actor.id.as_str(), now_ms)
            },
            || crate::tier_command::TierCommandError {
                status: 503,
                code: "BOD_FACTS_UNAVAILABLE",
                message: "写连接互斥量中毒：上一次持锁期间发生 panic".to_string(),
            },
        )
    }

    fn regroup_coordination(
        &self,
        command: &crate::coordination_command::RegroupCommand,
        company_id: &str,
        actor: &crate::authorization::Principal,
        now_ms: i64,
    ) -> Result<
        crate::coordination_command::RegroupReport,
        crate::coordination_command::RegroupCommandError,
    > {
        self.with_store_mut_typed(
            |store| {
                crate::coordination_command::regroup(
                    store,
                    command,
                    company_id,
                    actor.id.as_str(),
                    now_ms,
                )
            },
            || crate::coordination_command::RegroupCommandError {
                status: 503,
                code: "BOD_FACTS_UNAVAILABLE",
                message: "写连接互斥量中毒：上一次持锁期间发生 panic".to_string(),
            },
        )
    }

    fn issue_subject_credential(
        &self,
        command: &crate::subject_credential::IssueCommand,
        actor: &DeliveryActor,
        now_ms: i64,
    ) -> Result<
        crate::subject_credential::IssuedCredential,
        crate::subject_credential::CredentialError,
    > {
        self.with_store_mut_typed(
            |store| {
                crate::subject_credential::issue(
                    store,
                    command,
                    &actor.company_id,
                    actor.principal.id.as_str(),
                    now_ms,
                )
            },
            || crate::subject_credential::CredentialError {
                status: 503,
                code: "CREDENTIAL_UNAVAILABLE",
                message: "写连接互斥量中毒：上一次持锁期间发生 panic".to_string(),
            },
        )
    }

    fn revoke_subject_credential(
        &self,
        command: &crate::subject_credential::RevokeCommand,
        actor: &DeliveryActor,
        now_ms: i64,
    ) -> Result<crate::subject_credential::CredentialView, crate::subject_credential::CredentialError>
    {
        self.with_store_mut_typed(
            |store| crate::subject_credential::revoke(store, command, &actor.company_id, now_ms),
            || crate::subject_credential::CredentialError {
                status: 503,
                code: "CREDENTIAL_UNAVAILABLE",
                message: "写连接互斥量中毒：上一次持锁期间发生 panic".to_string(),
            },
        )
    }

    fn create_draft(
        &self,
        actor: &crate::authorization::Principal,
        command: &crate::delivery_draft::CreateDraftCommand,
        now_ms: i64,
    ) -> Result<crate::delivery_draft::CreateDraftOutcome, crate::store::StoreError> {
        self.with_store_mut(|store| {
            crate::delivery_write::create_draft(store, actor, command, now_ms)
        })
    }

    fn send_draft(
        &self,
        actor: &crate::authorization::Principal,
        command: &crate::delivery_send::SendDraftCommand,
        now_ms: i64,
    ) -> Result<crate::delivery_send::SendDraftOutcome, crate::store::StoreError> {
        self.with_store_mut(|store| {
            crate::delivery_write::send_draft(store, actor, command, now_ms)
        })
    }

    fn check_send_intent(
        &self,
        actor: &crate::authorization::Principal,
        command: &crate::delivery_send::CheckSendIntentCommand,
        now_ms: i64,
    ) -> Result<crate::delivery_send::SendCheckOutcome, crate::store::StoreError> {
        self.with_store_mut(|store| {
            crate::delivery_write::check_send_intent(store, actor, command, now_ms)
        })
    }

    fn reconcile_send_intent(
        &self,
        actor: &crate::authorization::Principal,
        command: &crate::delivery_send::ReconcileSendIntentCommand,
        now_ms: i64,
    ) -> Result<crate::delivery_send::ReconcileOutcome, crate::store::StoreError> {
        self.with_store_mut(|store| {
            crate::delivery_write::reconcile_send_intent(store, actor, command, now_ms)
        })
    }

    fn dispatch_send_intent(
        &self,
        request: &crate::file_upload_channel::RegisteredUploadRequest,
        now_ms: i64,
    ) -> Result<crate::file_upload_channel::FileUploadReceipt, crate::store::StoreError> {
        self.with_store_mut(|store| {
            crate::file_upload_channel::dispatch_registered_upload(store, request, now_ms)
        })
    }

    fn accept_dispatch_intent(
        &self,
        command: &crate::delivery_dispatch::AcceptDispatchCommand,
        now_ms: i64,
    ) -> Result<crate::delivery_dispatch::DispatchAcceptOutcome, crate::store::StoreError> {
        self.with_store_mut(|store| {
            crate::delivery_write::accept_dispatch_intent(store, command, now_ms)
        })
    }

    fn recheck_dispatch_intent(
        &self,
        command: &crate::delivery_dispatch::RecheckDispatchCommand,
        now_ms: i64,
    ) -> Result<crate::delivery_dispatch::DispatchCheckOutcome, crate::store::StoreError> {
        self.with_store_mut(|store| {
            crate::delivery_write::recheck_dispatch_intent(store, command, now_ms)
        })
    }

    fn accept_deploy_correction(
        &self,
        command: &crate::delivery_deploy_correction::AcceptDeployCorrectionCommand,
        now_ms: i64,
    ) -> Result<crate::delivery_deploy_correction::DeployCorrectionOutcome, crate::store::StoreError>
    {
        self.with_store_mut(|store| {
            crate::delivery_write::accept_deploy_correction(store, command, now_ms)
        })
    }

    fn create_correction(
        &self,
        actor: &crate::authorization::Principal,
        command: &crate::delivery_correction::CreateCorrectionCommand,
        now_ms: i64,
    ) -> Result<crate::delivery_correction::CreateCorrectionOutcome, crate::store::StoreError> {
        self.with_store_mut(|store| {
            crate::delivery_write::create_correction(store, actor, command, now_ms)
        })
    }

    fn tracking_id_for_source(
        &self,
        company_id: &str,
        source_id: &str,
    ) -> Result<Option<String>, crate::store::StoreError> {
        self.with_store_mut(|store| store.tracking_id_for_source(company_id, source_id))
    }

    fn source_revision_id_for_digest(
        &self,
        company_id: &str,
        tracking_id: &str,
        digest: &str,
    ) -> Result<Option<String>, crate::store::StoreError> {
        self.with_store_mut(|store| {
            store.source_revision_id_for_digest(company_id, tracking_id, digest)
        })
    }

    fn import_git_commit(
        &self,
        request: &crate::git_commit_source::GitCommitImportRequest,
        now_ms: i64,
    ) -> Result<crate::git_commit_source::GitCommitImport, crate::store::StoreError> {
        self.with_store_mut(|store| {
            crate::git_commit_source::import_git_commit(store, request, now_ms)
        })
    }

    fn create_delegation(
        &self,
        actor: &crate::authorization::Principal,
        command: &crate::delivery_delegation::CreateDelegationCommand,
        now_ms: i64,
    ) -> Result<crate::delivery_delegation::CreateDelegationOutcome, crate::store::StoreError> {
        self.with_store_mut(|store| {
            crate::delivery_write::create_delegation(store, actor, command, now_ms)
        })
    }

    fn revoke_delegation(
        &self,
        actor: &crate::authorization::Principal,
        command: &crate::delivery_delegation::RevokeDelegationCommand,
        now_ms: i64,
    ) -> Result<crate::delivery_delegation::RevokeDelegationOutcome, crate::store::StoreError> {
        self.with_store_mut(|store| {
            crate::delivery_write::revoke_delegation(store, actor, command, now_ms)
        })
    }

    fn apply_project_membership(
        &self,
        command: &crate::membership::MembershipCommand<'_>,
    ) -> Result<crate::membership::MembershipOutcome, crate::store::StoreError> {
        // 命令结构持有 `&Principal`：这里必须重建一个同形的借用，不能把命令整体搬走
        // （`MembershipCommand` 不是 `Clone`，它的字段是借用）。
        let rebuilt = crate::membership::MembershipCommand {
            company_id: command.company_id,
            project_id: command.project_id,
            principal_id: command.principal_id,
            principal_kind: command.principal_kind,
            actor: command.actor,
            op: command.op,
            correlation_id: command.correlation_id,
            decided_at: command.decided_at,
            now_ms: command.now_ms,
        };
        self.with_store_mut(|store| crate::membership::apply(store, rebuilt))
    }

    fn apply_release_operator(
        &self,
        command: &crate::release_operator::ReleaseOperatorCommand<'_>,
    ) -> Result<crate::release_operator::ReleaseOperatorOutcome, crate::store::StoreError> {
        let rebuilt = crate::release_operator::ReleaseOperatorCommand {
            company_id: command.company_id,
            principal_id: command.principal_id,
            actor: command.actor,
            op: command.op,
            correlation_id: command.correlation_id,
            decided_at: command.decided_at,
            now_ms: command.now_ms,
        };
        self.with_store_mut(|store| crate::release_operator::apply(store, rebuilt))
    }

    fn record_rejection(
        &self,
        event: &crate::audit_log::AuditEvent,
        now_ms: i64,
    ) -> Result<i64, crate::store::StoreError> {
        // 一次性事务、与业务事务无关：`record_write_rejection` 自己开、自己提交。
        self.with_store_mut(|store| store.record_write_rejection(event, now_ms))
    }

    fn record_exported_copy(
        &self,
        command: &crate::material_disposal::ExportedCopyCommand,
        now_ms: i64,
    ) -> Result<crate::material_disposal_api::ExportedCopyView, crate::store::StoreError> {
        self.with_store_mut(|store| {
            crate::store::material_disposal::record_exported_copy(store, command, now_ms)
        })
    }

    fn set_backup_retention(
        &self,
        command: &crate::material_disposal::BackupRetentionCommand,
        now_ms: i64,
    ) -> Result<crate::material_disposal_api::BackupRetentionView, crate::store::StoreError> {
        self.with_store_mut(|store| {
            crate::store::material_disposal::set_backup_retention(store, command, now_ms)
        })
    }

    fn dispose_material(
        &self,
        action: crate::material_disposal::DisposalAction,
        command: &crate::store::material_disposal::DisposalCommand<'_>,
        now_ms: i64,
    ) -> Result<crate::store::material_disposal::DisposalOutcome, crate::store::StoreError> {
        self.with_store_mut(|store| {
            let mut uow = store.transaction()?;
            let outcome = match action {
                crate::material_disposal::DisposalAction::RemoveReference => {
                    uow.remove_material_reference(command, now_ms)
                }
                crate::material_disposal::DisposalAction::RevokeAccess => {
                    uow.revoke_material_access(command, now_ms)
                }
                crate::material_disposal::DisposalAction::DeleteMaterial => {
                    uow.delete_material(command, now_ms)
                }
            }?;
            uow.commit()?;
            Ok(outcome)
        })
    }

    fn replay_material_disposals(
        &self,
        command: &crate::store::material_disposal::RecoveryCommand<'_>,
        now_ms: i64,
    ) -> Result<crate::store::material_disposal::RecoveryOutcome, crate::store::StoreError> {
        self.with_store_mut(|store| {
            let mut uow = store.transaction()?;
            let outcome = uow.replay_material_disposals(command, now_ms)?;
            uow.commit()?;
            Ok(outcome)
        })
    }

    fn repository_command(
        &self,
        request: &crate::repository_host::RepositoryCommandRequest,
        actor: &crate::authorization::Principal,
        company_id: &str,
        cas_root: &std::path::Path,
        now_ms: i64,
    ) -> Result<String, String> {
        self.with_store_mut_typed(
            |store| {
                crate::repository_host::execute(store, request, actor, company_id, cas_root, now_ms)
            },
            || "BOD_REPOSITORY_UNAVAILABLE：写连接互斥量中毒".to_string(),
        )
    }
}

/// 业务写入被拒后补一条拒绝审计，把「没留成痕」的原因作为响应说明带出去。
///
/// 三条与 CLI 直连路径一致的口径：
/// - **没有稳定码的错误不记 `denied`**：IO/SQL 是故障，记成拒绝等于把「重试可能有用」
///   写成「这件事不该做」；
/// - **留痕失败不改状态码**：拒绝已经发生，换一个错误码会误导调用方；
/// - **沿用命令自己的关联 ID 与判定时刻**：另起一个 ID 等于把一次动作劈成两件。
fn trace_rejection(
    writer: &dyn TrackingWrite,
    actor: &DeliveryActor,
    action: crate::audit_log::AuditAction,
    project_id: Option<&str>,
    correlation_id: &str,
    decided_at: &str,
    err: &crate::store::StoreError,
) -> Option<&'static str> {
    use crate::audit_log::AuditEvent;
    use crate::domain::{DomainId, Scope};

    let code = err.as_code()?;
    let reason = err.rejection_reason().unwrap_or_else(|| err.to_string());
    let event = match AuditEvent::for_rejection(
        actor.company_id.clone(),
        correlation_id,
        DomainId::new(actor.principal.id.as_str()),
        action,
        Scope {
            company_id: DomainId::new(actor.company_id.as_str()),
            project_id: project_id.map(DomainId::new),
            issue_id: None,
        },
        code,
        reason,
        decided_at,
    ) {
        Ok(event) => event,
        Err(_) => return Some("拒绝已发生，但没能构造留痕事件"),
    };
    match writer.record_rejection(&event, now_ms()) {
        Ok(_) => None,
        Err(_) => Some("拒绝已发生，但审计留痕失败：这条拒绝没有进审计表"),
    }
}

/// 写路由的「拒绝即留痕」出口：先补 `denied`，再把路由错误交回去。
///
/// 留痕必须在业务事务**之外**：`delivery_write::*` 失败时事务已经回滚，同一事务里
/// 写的审计行会跟着消失——那正是旧 CLI 把这个调用放在 `commit_or_rollback` 之外的原因。
/// 留痕失败不改状态码（拒绝已经发生），只把原因挂在说明上。
fn reject_after_trace(
    writer: &dyn TrackingWrite,
    actor: &DeliveryActor,
    action: crate::audit_log::AuditAction,
    project_id: Option<&str>,
    correlation_id: &str,
    decided_at: &str,
    err: crate::store::StoreError,
) -> RouteError {
    let warning = trace_rejection(
        writer,
        actor,
        action,
        project_id,
        correlation_id,
        decided_at,
        &err,
    );
    let route = write_failed(err);
    match warning {
        Some(reason) => route.with_reason(reason),
        None => route,
    }
}

#[derive(Debug)]
pub enum ProjectResumeRead {
    Visible(crate::resume_inspect::ResumeSnapshot),
    NotFound,
    Revoked,
}

fn read_project_resume(
    server: &HostServer,
    endpoint: EndpointRequest,
) -> Result<Reply, RouteError> {
    use crate::authorization::RecordRejection;
    let actor = server
        .delivery_actor()
        .ok_or_else(|| deny(RecordRejection::ApiDenied))?;
    let reader = server
        .tracking_read()
        .ok_or_else(|| deny(RecordRejection::ApiDenied))?;
    let project = endpoint
        .param("id")
        .ok_or_else(|| deny(RecordRejection::NotFound))?;
    let result = reader
        .project_resume(&actor.company_id, project, &actor.principal)
        .map_err(|err| RouteError::new(err.http_status(), err.as_code()))?;
    match result {
        ProjectResumeRead::Visible(snapshot) => {
            let value = serde_json::to_value(snapshot)
                .map_err(|_| RouteError::new(500, "BOD_RESUME_UNREADABLE"))?;
            Ok(Reply::ok(value))
        }
        ProjectResumeRead::NotFound => Err(deny(RecordRejection::NotFound)),
        ProjectResumeRead::Revoked => Err(deny(RecordRejection::ApiDenied)),
    }
}

/// 未实现的 handler：按契约返回 501，不读请求体、不碰状态。
///
/// 刻意不做「解析一半再失败」：请求体尚未被任何实现校验过，报 422 等于
/// 声称这份 schema 已经生效。五条 POST 已接线后，本函数留给仍为 planned
/// 的路由，以及「声明与 handler 必须一致」的对照测试。
#[allow(dead_code)]
fn not_implemented(_state: &HostServer, _endpoint: EndpointRequest) -> Result<Reply, RouteError> {
    Err(RouteError::new(501, NOT_IMPLEMENTED_CODE))
}

/// 拒绝 → 路由错误。状态码与码都从 `RecordRejection` 派生，handler 里不出现第二份字面量。
fn deny(rejection: crate::authorization::RecordRejection) -> RouteError {
    RouteError::new(rejection.http_status(), rejection.as_code())
}

/// `GET /api/v1/delivery-tracking/{id}`（P8 3.6 B5）：真实实现。
///
/// 顺序即 §8.1：**主体 → 立场 → 目标粒度**。主体必须在对象之前判完：
/// 没配主体的宿主，对任意 id 都回同一档码，返回码不携带「这个 id 存不存在」。
///
/// 跟踪项与客户目标是两个粒度，这里刻意分两级判（理由见 `container_visible`）。
fn read_tracking(server: &HostServer, endpoint: EndpointRequest) -> Result<Reply, RouteError> {
    use crate::authorization::RecordRejection;

    // 阶段一：主体确认。会话密钥已由 `Auth::Bearer` 验过，但「认证通过」不等于
    // 「知道是谁」——宿主要么在装配时指定了操作者，要么这台机器上没有可归属的主体。
    // 两种缺失走同一档码：装配没完成是宿主的问题，不该用 403 写成「你没权限」。
    let Some(actor) = server.delivery_actor() else {
        return Err(deny(RecordRejection::ApiDenied));
    };
    let Some(reader) = server.tracking_read() else {
        return Err(deny(RecordRejection::ApiDenied));
    };
    let Some(tracking_id) = endpoint.param("id") else {
        return Err(deny(RecordRejection::NotFound));
    };

    let dto = evaluate_read(actor, reader, tracking_id, &write_surface_entries(server))?;
    let value =
        serde_json::to_value(&dto).map_err(|_| RouteError::new(500, "BOD_TRACKING_UNREADABLE"))?;
    Ok(Reply::ok(value))
}

/// `GET /api/v1/privacy/diagnostic-preview`（切片 1 / 1.3）。
///
/// 只读装配当前隐私口径和白名单字段：不写库、不入统计队列、不产生网络请求。
/// 预览里没有用户资料，因此不需要项目授权，但仍要求会话主体装配完成，
/// 与产品接口其余 GET 同口径拒绝未装配宿主。
fn read_diagnostic_preview(
    server: &HostServer,
    _endpoint: EndpointRequest,
) -> Result<Reply, RouteError> {
    use crate::authorization::RecordRejection;

    if server.delivery_actor().is_none() {
        return Err(deny(RecordRejection::ApiDenied));
    }
    let sample = crate::store::analytics::AnalyticsEvent {
        category: "diagnostic",
        component: "host",
        outcome: "preview",
        duration_ms: 0,
    };
    json_ok(&crate::diagnostic_preview::build_preview(
        server.privacy_config(),
        &sample,
    ))
}

const WORKBENCH_PROJECT_QUERY: &[QueryParam] = &[QueryParam {
    name: "project_id",
    description: "限定到该项目；缺省为当前主体全部可见项目的汇总",
    required: false,
}];

enum WorkbenchKind {
    Assignments,
    Decisions,
    Deliverables,
}

/// `GET /api/v1/workbench/assignments|decisions|deliverables`（切片 1 / 4.1）。
fn read_workbench_assignments(
    server: &HostServer,
    endpoint: EndpointRequest,
) -> Result<Reply, RouteError> {
    read_workbench(server, endpoint, WorkbenchKind::Assignments)
}

/// `POST /api/v1/workbench/assignments`（切片 1 / 4.4）。
///
/// 类型闸门在任何业务写入之前：未开放类型稳定拒绝，跟踪项/草稿/outbox 零行。
fn submit_workbench_assignment(
    server: &HostServer,
    endpoint: EndpointRequest,
) -> Result<Reply, RouteError> {
    use crate::workbench_ia::{
        ASSIGNMENT_TYPE_NOT_OPEN, AssignmentFormKind, assignment_write_open,
    };

    let (actor_owned, writer, reader) = write_ports(server, &endpoint)?;

    let actor = &actor_owned;
    let body: WorkbenchAssignmentRequest = parse_json(&endpoint)?;
    if !assignment_write_open(body.kind) {
        return Err(RouteError::new(422, ASSIGNMENT_TYPE_NOT_OPEN));
    }
    match body.kind {
        AssignmentFormKind::ImportArtifact => {
            let source = body
                .source
                .ok_or_else(|| RouteError::new(422, "BOD_INVALID_ARGUMENT"))?;
            let imported = import_artifact(
                actor,
                writer,
                reader,
                DeliveryImportRequest {
                    project_id: body.project_id,
                    source,
                    targets: body.targets,
                    acceptance: body.acceptance,
                    idempotency_key: body.idempotency_key,
                    // 工作台表单没有「定位 / 标题 / 负责人」这三项输入：
                    // 定位由来源身份派生，标题取定位，负责人取本次的调用主体。
                    locator: None,
                    title: None,
                    owner_id: None,
                    correlation_id: None,
                    decided_at: None,
                },
                &write_surface_entries(server),
            )?;
            // 交付物卡片必须挂在一条跟踪项上；只有定位的候选不是交付物。
            // 这条路不能跟着「候选」放行——那会让一张卡指向空 ID。
            if imported.tracking_id.is_empty() {
                return Err(RouteError::new(422, "BOD_INVALID_ARGUMENT"));
            }
            let view = evaluate_read(
                actor,
                reader,
                &imported.tracking_id,
                &write_surface_entries(server),
            )?;
            json_ok(&WorkbenchAssignmentResponse {
                kind: body.kind,
                tracking_id: imported.tracking_id,
                created: imported.created,
                version: view.version,
                // 制品导入不读 Git，没有提交事实可报。
                git: None,
            })
        }
        AssignmentFormKind::ImportGit => {
            let connection_id = body
                .connection_id
                .filter(|value| !value.trim().is_empty())
                .ok_or_else(|| RouteError::new(422, "BOD_INVALID_ARGUMENT"))?;
            let path = body
                .path
                .filter(|value| !value.trim().is_empty())
                .ok_or_else(|| RouteError::new(422, "BOD_INVALID_ARGUMENT"))?;
            let git_ref = body
                .git_ref
                .filter(|value| !value.trim().is_empty())
                .ok_or_else(|| RouteError::new(422, "BOD_INVALID_ARGUMENT"))?;
            let now = now_ms();
            // 审计语境与「导入的是什么」一样，都是调用方知道的事实：`--correlation` 用于把
            // 一次导入串进它自己的排障链路，缺省才由宿主取当下。
            let correlation_id = body.correlation_id.unwrap_or_else(|| format!("http-{now}"));
            let decided_at = body
                .decided_at
                .unwrap_or_else(|| crate::conformance_report::utc_stamp(now));
            // 需求栏的回落是刻意的：工作台表单只有一个 `acceptance` 输入框，
            // 而 `import-git` 在库里落的是需求说明。新字段优先，旧字段兜底，
            // 这样既有的 11 条 HTTP 夹具（只带 `acceptance`）不必跟着改。
            let requirement = body.requirement.unwrap_or(body.acceptance);
            // 导入点名了项目，审计范围用已知事实填；不像 link 那样只能知道跟踪项。
            let project_scope = body.project_id.clone();
            let imported = writer
                .import_git_commit(
                    &crate::git_commit_source::GitCommitImportRequest {
                        company_id: actor.company_id.clone(),
                        project_id: body.project_id,
                        connection_id,
                        path: std::path::PathBuf::from(path),
                        git_ref,
                        idempotency_key: body.idempotency_key,
                        title: body.title.unwrap_or_default(),
                        requirement,
                        // 空串交给存储层回落调用主体——「谁导入的」和「谁负责」默认同一个人，
                        // 但调用方可以明确换成别人。
                        owner_id: body.owner_id.unwrap_or_default(),
                        actor: actor.principal.clone(),
                        correlation_id: correlation_id.clone(),
                        decided_at: decided_at.clone(),
                    },
                    now,
                )
                .map_err(|err| {
                    // 拒绝留痕：旧 CLI 在直连路径上写过 `denied`，写搬进宿主后不补就会消失。
                    reject_after_trace(
                        writer,
                        actor,
                        crate::audit_log::AuditAction::ImportSource,
                        Some(project_scope.as_str()),
                        &correlation_id,
                        &decided_at,
                        err,
                    )
                })?;
            let tracking_id = imported
                .tracking_id
                .clone()
                .ok_or_else(|| RouteError::new(422, "BOD_INVALID_ARGUMENT"))?;
            let view = evaluate_read(actor, reader, &tracking_id, &write_surface_entries(server))?;
            json_ok(&WorkbenchAssignmentResponse {
                kind: body.kind,
                tracking_id,
                created: imported.created_tracking && !imported.replayed,
                version: view.version,
                git: Some(imported.into()),
            })
        }
        _ => Err(RouteError::new(422, ASSIGNMENT_TYPE_NOT_OPEN)),
    }
}

fn read_workbench_decisions(
    server: &HostServer,
    endpoint: EndpointRequest,
) -> Result<Reply, RouteError> {
    read_workbench(server, endpoint, WorkbenchKind::Decisions)
}

fn read_workbench_deliverables(
    server: &HostServer,
    endpoint: EndpointRequest,
) -> Result<Reply, RouteError> {
    read_workbench(server, endpoint, WorkbenchKind::Deliverables)
}

/// `GET /api/v1/workbench/deliverables/{id}`（6.5 屏幕 3.3–3.4）。
///
/// 与列表端点同一套授权：容器可见性 + 目标粒度**都在 `deliverable_detail::project` 里**，
/// 这里只负责装配事实与把「看不见」映射成 404。看不见与不存在同答——回 200 空 targets
/// 会泄漏「这条记录存在，只是里面没有你的目标」。
fn read_workbench_deliverable_detail(
    server: &HostServer,
    endpoint: EndpointRequest,
) -> Result<Reply, RouteError> {
    use crate::authorization::RecordRejection;
    use crate::deliverable_detail::DetailHidden;
    use crate::domain::{DomainId, Scope};

    let Some(actor) = server.delivery_actor() else {
        return Err(deny(RecordRejection::ApiDenied));
    };
    let Some(reader) = server.tracking_read() else {
        return Err(deny(RecordRejection::ApiDenied));
    };
    let Some(tracking_id) = endpoint.param("id") else {
        return Err(deny(RecordRejection::NotFound));
    };
    let facts = reader
        .stage_facts(&actor.company_id, &actor.principal)
        .map_err(|err| RouteError::new(err.http_status(), err.as_code()))?;
    if facts.revoked_at_revision.is_some() {
        return Err(deny(RecordRejection::ApiDenied));
    }
    let Some(rows) = reader
        .deliverable_detail(&actor.company_id, tracking_id)
        .map_err(|err| RouteError::new(err.http_status(), err.as_code()))?
    else {
        return Err(deny(RecordRejection::NotFound));
    };
    let scope = Scope {
        company_id: DomainId::new(actor.company_id.as_str()),
        project_id: Some(DomainId::new(rows.view.tracking.project_id.as_str())),
        issue_id: None,
    };
    match crate::deliverable_detail::project(&facts, &actor.principal, &rows, &scope) {
        Ok(detail) => json_ok(&detail),
        Err(DetailHidden) => Err(deny(RecordRejection::NotFound)),
    }
}

fn read_workbench(
    server: &HostServer,
    endpoint: EndpointRequest,
    kind: WorkbenchKind,
) -> Result<Reply, RouteError> {
    use crate::authorization::RecordRejection;
    use crate::workbench_ia::{project_assignments, project_deliverables};

    let Some(actor) = server.delivery_actor() else {
        return Err(deny(RecordRejection::ApiDenied));
    };
    let Some(reader) = server.tracking_read() else {
        return Err(deny(RecordRejection::ApiDenied));
    };
    let facts = reader
        .stage_facts(&actor.company_id, &actor.principal)
        .map_err(|err| RouteError::new(err.http_status(), err.as_code()))?;
    if facts.revoked_at_revision.is_some() {
        return Err(deny(RecordRejection::ApiDenied));
    }
    let project = crate::workbench_ia::project_query(endpoint.request.query_param("project_id"));
    let rows = reader
        .list_tracking(&actor.company_id)
        .map_err(|err| RouteError::new(err.http_status(), err.as_code()))?;
    match kind {
        WorkbenchKind::Assignments => json_ok(&project_assignments(
            &facts,
            &actor.principal,
            &rows,
            project,
        )),
        WorkbenchKind::Decisions => {
            let loaded = load_decision_list(actor, reader, &facts, &rows, project)?;
            json_ok(&loaded.list)
        }
        WorkbenchKind::Deliverables => {
            let mut views = Vec::new();
            for row in &rows {
                if let Some(view) = reader
                    .tracking_view(&actor.company_id, &row.tracking_id)
                    .map_err(|err| RouteError::new(err.http_status(), err.as_code()))?
                {
                    views.push(view);
                }
            }
            json_ok(&project_deliverables(
                &facts,
                &actor.principal,
                &views,
                project,
            ))
        }
    }
}

struct LoadedDecisions {
    views: Vec<crate::delivery_tracking::TrackingView>,
    list: crate::workbench_ia::DecisionList,
}

fn load_decision_list(
    actor: &DeliveryActor,
    reader: &dyn TrackingRead,
    facts: &crate::authorization::StageFacts,
    rows: &[crate::delivery_tracking::TrackingRow],
    project: Option<&str>,
) -> Result<LoadedDecisions, RouteError> {
    let mut views = Vec::new();
    for row in rows {
        if let Some(view) = reader
            .tracking_view(&actor.company_id, &row.tracking_id)
            .map_err(|err| RouteError::new(err.http_status(), err.as_code()))?
        {
            views.push(view);
        }
    }
    let intents = reader
        .list_send_intents(&actor.company_id)
        .map_err(|err| RouteError::new(err.http_status(), err.as_code()))?;
    let cases = reader
        .list_reconciliation_cases(&actor.company_id)
        .map_err(|err| RouteError::new(err.http_status(), err.as_code()))?;
    let questions = reader
        .list_decision_questions(&actor.company_id)
        .map_err(|err| RouteError::new(err.http_status(), err.as_code()))?;
    let corrections = reader
        .list_corrections(&actor.company_id)
        .map_err(|err| RouteError::new(err.http_status(), err.as_code()))?;
    let mut list = crate::workbench_ia::project_decisions(
        facts,
        &actor.principal,
        crate::workbench_ia::DecisionSources {
            views: &views,
            intents: &intents,
            cases: &cases,
            questions: &questions,
            corrections: &corrections,
        },
        project,
        is_served_decision_action,
    );
    // P2 任务 3.1 前置：把上下文引用透传到列表。
    //
    // 这一版**不参与任何判定**——`project_decisions` 仍是纯函数，不看这些字段；
    // 这里只补「这条待决引自哪儿」，让将来的启用切片有现成通道。
    // 读不出来按 503 报，不降级成 `absent`：把「没读到」显示成「没登记」是另一种说假话。
    for item in &mut list.items {
        item.context_refs = reader
            .context_refs(
                &actor.company_id,
                crate::context_refs::SUBJECT_DECISION,
                &item.id,
            )
            .map_err(|err| RouteError::new(err.http_status(), err.as_code()))?;
        // 判据②：读不懂的扩展不发放动作（回退只读）。
        //
        // 这一版五个字段确实不参与判定，但「更高版本写了什么」是本版本不知道的事——
        // 新版本可能带着本版本不理解的约束。读不懂就不让人在它上面继续操作，
        // 比照常发动作更保守：发出去的动作可能违反一条本版本根本没读到的规则。
        // 只清动作、不改摘要与处置：那两项是事实，事实不因读不懂扩展而变。
        if item.context_refs.requires_degrade() {
            item.available_actions.clear();
        }
    }
    Ok(LoadedDecisions { views, list })
}

/// `POST /api/v1/workbench/decisions/{id}`（切片 1 / 4.3）。
///
/// 先按当前授权重装待决，再比对预期修订，最后把动作派到既有写入口。
/// 投影层不改覆盖结论。
fn submit_workbench_decision(
    server: &HostServer,
    endpoint: EndpointRequest,
) -> Result<Reply, RouteError> {
    use crate::authorization::RecordRejection;
    use crate::delivery_tracking::ObservationKind;
    use crate::workbench_ia::decision_revision;

    let (actor_owned, writer, reader) = write_ports(server, &endpoint)?;

    let actor = &actor_owned;
    let decision_id = endpoint
        .param("id")
        .ok_or_else(|| deny(RecordRejection::NotFound))?;
    let body: WorkbenchDecisionRequest = parse_json(&endpoint)?;
    if body.idempotency_key.trim().is_empty() || body.action.trim().is_empty() {
        return Err(RouteError::new(422, "BOD_INVALID_ARGUMENT"));
    }
    let facts = reader
        .stage_facts(&actor.company_id, &actor.principal)
        .map_err(|err| RouteError::new(err.http_status(), err.as_code()))?;
    if facts.revoked_at_revision.is_some() {
        return Err(deny(RecordRejection::ApiDenied));
    }
    let rows = reader
        .list_tracking(&actor.company_id)
        .map_err(|err| RouteError::new(err.http_status(), err.as_code()))?;
    let loaded = load_decision_list(actor, reader, &facts, &rows, None)?;
    let item = loaded
        .list
        .items
        .iter()
        .find(|item| item.id == decision_id)
        .ok_or_else(|| deny(RecordRejection::NotFound))?;
    if !item
        .available_actions
        .iter()
        .any(|action| action == &body.action)
    {
        return Err(RouteError::new(422, "DECISION_ACTION_NOT_ALLOWED"));
    }
    let current = decision_revision(item, &loaded.views);
    if body.expected_revision != current {
        // 409 走 `Reply::Json` 而不是 `RouteError`：后者只有静态字段，
        // 装不下两个运行期修订值，而「差在哪」正是这一端继续办下去所需的全部信息。
        // 传输层按状态码记 `failed` 日志（`outcome_for_json_status`），观测口径不变。
        return json_status(
            409,
            &DecisionRevisionConflict {
                error: "DECISION_REVISION_CONFLICT",
                decision_id: decision_id.to_string(),
                expected_revision: body.expected_revision.clone(),
                current_revision: current,
            },
        );
    }
    match body.action.as_str() {
        "observe" => {
            let tracking_id = item
                .tracking_id
                .clone()
                .ok_or_else(|| RouteError::new(422, "DECISION_ACTION_UNSUPPORTED"))?;
            let customer_id = item
                .customer_id
                .clone()
                .ok_or_else(|| RouteError::new(422, "DECISION_ACTION_UNSUPPORTED"))?;
            let environment = item
                .environment
                .clone()
                .ok_or_else(|| RouteError::new(422, "DECISION_ACTION_UNSUPPORTED"))?;
            let observed_at = body.observed_at.as_deref().unwrap_or("");
            let (observed_at, observed_at_ms) =
                crate::delivery_observation::parse_observed_at(observed_at)
                    .map_err(|err| RouteError::new(422, err.code()))?;
            let kind = ObservationKind::ManualEvidence;
            let now = now_ms();
            let command = crate::delivery_observation::RecordObservationCommand {
                idempotency_key: body.idempotency_key.clone(),
                company_id: actor.company_id.clone(),
                tracking_id: tracking_id.clone(),
                target: TargetRef {
                    customer_id,
                    environment,
                    deployment_unit: None,
                },
                delegation_id: None,
                kind,
                content_kind: None,
                source_kind: crate::delivery_observation::default_source_kind(kind),
                source_ref: format!("workbench-decision:{decision_id}"),
                source_revision_id: None,
                artifact_revision: body.artifact_revision.clone(),
                digest: body.digest.clone().unwrap_or_default(),
                revision: body.revision.clone(),
                note: body.note.clone(),
                actor_id: actor.principal.id.as_str().to_string(),
                observed_at,
                observed_at_ms,
                correlation_id: format!("http-{now}"),
                decided_at: crate::conformance_report::utc_stamp(now),
            };
            let outcome = writer
                .record_observation(&actor.principal, &command, now)
                .map_err(write_failed)?;
            json_ok(&WorkbenchDecisionResponse {
                decision_id: decision_id.to_string(),
                action: body.action,
                replayed: outcome.replayed,
                // 重放不写第二笔：`recorded` 在重放里是存档时的 `true`（那次确实写过），
                // 直接透出去会让界面把「查询原提交」报成「本次又记了一笔」。
                dispatched: outcome.recorded && !outcome.replayed,
            })
        }
        _ => Err(RouteError::new(422, "DECISION_ACTION_UNSUPPORTED")),
    }
}

/// `GET /delivery-tracking/{id}` 的判定与投影，与传输层无关。
///
/// 单独一个函数有两个好处：用例可以直接驱动它（不必 bind 一个真端口），
/// 以及「判定顺序」这件事被固定在一处——顺序错了就是这里错了。
///
/// 顺序即 §8.1：**主体 → 立场 → 目标粒度**。主体必须在对象之前判完：
/// 没配主体的宿主，对任意 id 都回同一档码，返回码不携带「这个 id 存不存在」。
///
/// 跟踪项与客户目标是两个粒度，这里刻意分两级判（理由见 `ContainerRead`）。
fn evaluate_read(
    actor: &DeliveryActor,
    reader: &dyn TrackingRead,
    tracking_id: &str,
    entries: &[&'static str],
) -> Result<DeliveryTrackingView, RouteError> {
    use crate::authorization::{ContainerRead, RecordRejection, ScopedRecord};
    use crate::domain::{DomainId, Scope};

    // 一次请求只装配一次事实。装在循环里会让成本随目标数线性增长。
    let facts = reader
        .stage_facts(&actor.company_id, &actor.principal)
        .map_err(|err| {
            tracing::warn!(
                target: "bod.delivery_api",
                detail = %err.explain(),
                "授权事实装配失败；按 503 拒绝，不降级为空事实"
            );
            RouteError::new(err.http_status(), err.as_code())
        })?;

    // 撤权即时生效：事实里带着撤权修订，说明这个主体此刻不再可信。
    // 不放进 `read_container`——那是「按范围判可见」，撤权是主体级判定，
    // 两类理由混一处，日志里就分不清「没权限」和「已被撤权」。
    if facts.revoked_at_revision.is_some() {
        return Err(deny(RecordRejection::ApiDenied));
    }

    let Some(mut view) = reader
        .tracking_view(&actor.company_id, tracking_id)
        .map_err(|err| RouteError::new(err.http_status(), err.as_code()))?
    else {
        return Err(deny(RecordRejection::NotFound));
    };

    // 项目标识算一次并留着：动作判定也要用它（「关联来源」「起草」都要求项目成员）。
    let project = DomainId::new(view.tracking.project_id.as_str());
    let scope = Scope {
        company_id: DomainId::new(actor.company_id.as_str()),
        project_id: Some(project.clone()),
        issue_id: None,
    };
    let mut record = ScopedRecord::new(view.tracking.tracking_id.as_str(), scope);
    // 空负责人不是主体。`assigned_to("")` 会让空串与空串相等，等于给「没有负责人」
    // 的记录配了一个人人可当的指派身份。
    if !view.tracking.owner_id.trim().is_empty() {
        record = record.assigned_to(DomainId::new(view.tracking.owner_id.as_str()));
    }

    // 阶段二：这条容器能不能看。三档结果见 `ContainerRead`：内部成员整体可见，
    // 客户协作者按目标放行，其余不可见。**判定规则只在 `authorization` 里一份**，
    // 这里不自己查客户绑定——否则「谁能看容器」会有两个说法，且没人知道哪个是准的。
    let container = crate::authorization::read_container(&facts, &actor.principal, &record);
    if container == ContainerRead::Halted {
        return Err(deny(RecordRejection::NotFound));
    }

    // 阶段四：目标粒度。客户协作者只见本客户的目标；被排除的目标**不出现**，
    // 而不是留一个「无结论」的空位——空位等于承认这些目标存在。
    if container == ContainerRead::ByTarget {
        view.targets.retain(|target| {
            crate::authorization::target_visible(
                &facts,
                &actor.principal,
                Some(target.target.customer_id.as_str()),
            )
        });
        // 证据时间线按目标归属收窄。`EvidenceStamp` 不带 target_id（契约形状在 2.2 冻结），
        // 所以这里只能保留「被保留下来的结论所依据的那几版证据」——宁可少给，
        // 不把别的客户的证据修订一起送出去。
        let kept: std::collections::BTreeSet<&str> = view
            .targets
            .iter()
            .filter_map(|target| target.evidence_revision.as_deref())
            .collect();
        view.evidence
            .retain(|stamp| kept.contains(stamp.revision.as_str()));

        // 保留下来的那几条仍然带着来源类别与观察时间：类别指向「哪个外部通道在供货」，
        // 时间能被拿来对上是哪一次外部动作。客户协作者只需要核对「结论对上的是哪一版
        // 证据」，所以按 `revision` 保留、把另外两格裁掉。裁掉这件事本身要留痕
        // （`restricted=true`）——空串会被读成「没采到」，那是另一个意思。
        for stamp in view.evidence.iter_mut() {
            stamp.source = RESTRICTED_EVIDENCE_SOURCE.to_string();
            stamp.content_kind = None;
            stamp.observed_at = String::new();
            stamp.restricted = true;
        }

        // 一条都看不到时必须与「文档不存在」同答。回 200 空 targets 会泄漏
        // 「这条记录确实存在，只是里面没有你的目标」。
        if view.targets.is_empty() {
            return Err(deny(RecordRejection::NotFound));
        }
    }

    // 允许动作：状态上说得通（候选） + 这个面上有入口 + 需求已登记 + 当事人满足。
    // 四件事分开判，任何一件不成立就不列——「视图说能做」不能比「真能做」宽。
    // 只读副本把入口切片传成空：路由虽 served，本进程不受理写入。
    let actions = select_allowed(
        &view.action_candidates(),
        entries,
        &facts,
        &actor.principal,
        Some(&project),
    );
    view.to_dto(actions)
        .map_err(|_| RouteError::new(500, "BOD_TRACKING_UNREADABLE"))
}

/// 本进程能写时才把 HTTP 已接线动作交给视图；只读副本入口为空。
fn write_surface_entries(server: &HostServer) -> Vec<&'static str> {
    if server.accepts_product_writes() {
        available_on(ActionSurface::Http)
    } else {
        Vec::new()
    }
}

fn write_ports<'a>(
    server: &'a HostServer,
    endpoint: &EndpointRequest,
) -> Result<(DeliveryActor, &'a dyn TrackingWrite, &'a dyn TrackingRead), RouteError> {
    use crate::authorization::RecordRejection;
    let actor = acting_actor(server, endpoint)?;
    let writer = server
        .tracking_write()
        .ok_or_else(|| deny(RecordRejection::ApiDenied))?;
    let reader = server
        .tracking_read()
        .ok_or_else(|| deny(RecordRejection::ApiDenied))?;
    Ok((actor, writer, reader))
}

fn read_ports<'a>(
    server: &'a HostServer,
    endpoint: &EndpointRequest,
) -> Result<(DeliveryActor, &'a dyn TrackingRead), RouteError> {
    use crate::authorization::RecordRejection;
    let actor = acting_actor(server, endpoint)?;
    let reader = server
        .tracking_read()
        .ok_or_else(|| deny(RecordRejection::ApiDenied))?;
    Ok((actor, reader))
}

/// 本次请求的主体：有效主体令牌优先，否则用宿主装配时的 OS 身份。
fn acting_actor(
    server: &HostServer,
    endpoint: &EndpointRequest,
) -> Result<DeliveryActor, RouteError> {
    use crate::authorization::RecordRejection;
    match &endpoint.subject {
        Some(subject) => Ok(DeliveryActor {
            company_id: subject.company_id.clone(),
            principal: subject.principal.clone(),
        }),
        None => server
            .delivery_actor()
            .cloned()
            .ok_or_else(|| deny(RecordRejection::ApiDenied)),
    }
}

fn parse_json<T: DeserializeOwned>(endpoint: &EndpointRequest) -> Result<T, RouteError> {
    serde_json::from_str(&endpoint.request.body)
        .map_err(|_| RouteError::new(422, "BOD_INVALID_ARGUMENT"))
}

fn json_ok<T: serde::Serialize>(value: &T) -> Result<Reply, RouteError> {
    let value =
        serde_json::to_value(value).map_err(|_| RouteError::new(500, "BOD_TRACKING_UNREADABLE"))?;
    Ok(Reply::ok(value))
}

/// 非 200 的普通响应。给「错误码之外还要说清细节」的拒绝用（例如修订冲突）：
/// `RouteError` 只带静态字段，放不下运行期值。
fn json_status<T: serde::Serialize>(status: u16, value: &T) -> Result<Reply, RouteError> {
    let value =
        serde_json::to_value(value).map_err(|_| RouteError::new(500, "BOD_TRACKING_UNREADABLE"))?;
    Ok(Reply::json(status, value))
}

fn now_ms() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|duration| duration.as_millis() as i64)
        .unwrap_or(0)
}

fn source_locator(source: &SourceRef) -> String {
    source
        .url
        .as_deref()
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .map(str::to_string)
        .or_else(|| {
            source
                .object_id
                .as_deref()
                .map(str::trim)
                .filter(|value| !value.is_empty())
                .map(str::to_string)
        })
        .unwrap_or_else(|| source.connection_id.clone())
}

fn derived_source_id(company_id: &str, project_id: &str, source: &SourceRef) -> String {
    crate::delivery_source::ImportSourceCommand {
        idempotency_key: String::new(),
        company_id: company_id.to_string(),
        project_id: project_id.to_string(),
        connection_id: source.connection_id.clone(),
        object_type: nonempty_opt(&source.object_type),
        provider_object_id: source
            .object_id
            .as_deref()
            .map(str::trim)
            .filter(|value| !value.is_empty())
            .map(str::to_string),
        locator: source_locator(source),
        title: String::new(),
        requirement: String::new(),
        owner_id: String::new(),
        targets: Vec::new(),
        source_revision: None,
        new_tracking_id: String::new(),
        new_source_id: String::new(),
        new_candidate_id: String::new(),
        imported_by: String::new(),
        correlation_id: String::new(),
        decided_at: String::new(),
    }
    .with_derived_ids()
    .new_source_id
}

fn nonempty_opt(value: &str) -> Option<String> {
    let trimmed = value.trim();
    if trimmed.is_empty() {
        None
    } else {
        Some(trimmed.to_string())
    }
}

pub(crate) fn write_failed(err: crate::store::StoreError) -> RouteError {
    use crate::authorization::RecordRejection;
    use crate::delivery_link::LinkError;
    use crate::delivery_send::SendError;
    use crate::delivery_tracking::DeliveryError;
    use crate::store::StoreError;

    match &err {
        StoreError::Access(rejection) => deny(*rejection),
        StoreError::Facts(facts) => RouteError::new(facts.http_status(), facts.as_code()),
        StoreError::Idempotency(inner) => RouteError::new(409, inner.code()),
        StoreError::Link(LinkError::VersionConflict { .. }) => {
            RouteError::new(409, "LINK_VERSION_CONFLICT")
        }
        StoreError::Correction(
            crate::delivery_correction::CorrectionError::PreviousNotFound(_)
            | crate::delivery_correction::CorrectionError::ReplacementNotFound(_),
        ) => deny(RecordRejection::NotFound),
        StoreError::Send(SendError::DraftNotFound(_)) => deny(RecordRejection::NotFound),
        // 意图不存在与「意图存在但当前主体看不到」同答 NotFound：重验与对账都只
        // 拿路径上的 ID，用返回码区分二者等于让人枚举存在性。码仍保留对象前缀——
        // 「哪个东西没找到」是可操作信息，换成通用 BOD_NOT_FOUND 会把下一步提示弄丢。
        StoreError::Send(SendError::IntentNotFound(_)) => {
            RouteError::new(404, err.as_code().unwrap_or("BOD_NOT_FOUND"))
        }
        StoreError::Send(SendError::NotReleaseOperator) => {
            RouteError::new(403, SendError::NotReleaseOperator.code())
        }
        // 分发意图不存在、跟踪项不存在，都与「存在但当前主体看不到」同答 NotFound。
        // 码保留对象前缀：`DISPATCH_INTENT_NOT_FOUND` 与 `DISPATCH_TRACKING_NOT_FOUND`
        // 指向不同的下一步（抄错了 ID，还是跟踪项被删了），合成一个码就丢了这条信息。
        StoreError::Dispatch(
            crate::delivery_dispatch::DispatchError::IntentNotFound { .. }
            | crate::delivery_dispatch::DispatchError::TrackingNotFound { .. },
        ) => RouteError::new(404, err.as_code().unwrap_or("BOD_NOT_FOUND")),
        // 原分发行不存在与「存在但当前主体看不到」同答 NotFound；码保留对象前缀：
        // `DEPLOY_CORRECTION_ORIGINAL_NOT_FOUND` 指向「核对 --dispatch 有没有抄错」，
        // 与「授予不生效」那类 422 的下一步不同。
        StoreError::DeployCorrection(
            crate::delivery_deploy_correction::DeployCorrectionError::OriginalNotFound { .. },
        ) => RouteError::new(404, err.as_code().unwrap_or("BOD_NOT_FOUND")),
        StoreError::Send(
            SendError::RevisionMismatch { .. }
            | SendError::EvidenceMismatch { .. }
            | SendError::EvidenceChanged { .. }
            | SendError::Blocked { .. },
        ) => RouteError::new(409, err.as_code().unwrap_or("BOD_CONFLICT")),
        StoreError::FileUpload(crate::file_upload_channel::FileUploadError::Unauthorized) => {
            RouteError::new(
                403,
                crate::file_upload_channel::FileUploadError::Unauthorized.code(),
            )
        }
        StoreError::FileUpload(crate::file_upload_channel::FileUploadError::IntentNotFound) => {
            // 与发送意图的重验/对账同口径：不存在与「存在但看不到」同答 404，
            // 但码保留对象前缀——`FILE_UPLOAD_INTENT_NOT_FOUND` 指向「核对意图 ID」，
            // 换成通用 `BOD_NOT_FOUND` 会把下一步提示弄丢。
            RouteError::new(404, err.as_code().unwrap_or("BOD_NOT_FOUND"))
        }
        StoreError::FileUpload(
            crate::file_upload_channel::FileUploadError::UnknownNoResend
            | crate::file_upload_channel::FileUploadError::DestConflict,
        ) => RouteError::new(409, err.as_code().unwrap_or("BOD_CONFLICT")),
        StoreError::Delivery(DeliveryError::TrackingNotFound(_))
        | StoreError::Delivery(DeliveryError::TargetNotFound { .. }) => {
            deny(RecordRejection::NotFound)
        }
        StoreError::Delivery(DeliveryError::AttachmentAlreadyRegistered(_)) => {
            RouteError::new(409, "DELIVERY_ATTACHMENT_ALREADY_REGISTERED")
        }
        StoreError::Delivery(DeliveryError::AcceptanceArtifactMismatch { .. }) => RouteError::new(
            409,
            err.as_code()
                .unwrap_or("CUSTOMER_ACCEPTANCE_ARTIFACT_MISMATCH"),
        ),
        // 管理权被拒是 403，不是 422：这份权限说的是「你是谁」，改请求改不出来。
        // 放进兜底的 `as_code → 422` 会让「没有管理权」看起来像「参数写错了」。
        StoreError::Membership(crate::membership::MembershipError::Denied)
        | StoreError::ReleaseOperator(crate::release_operator::ReleaseOperatorError::Denied) => {
            deny(RecordRejection::ScopeDenied)
        }
        // 签收重复是冲突，不是参数错误：改请求改不出来，得去查那条已登记的回执。
        StoreError::Signoff(
            crate::store::signoff::SignoffError::DuplicateReceipt { .. }
            | crate::store::signoff::SignoffError::DuplicateSignoff { .. },
        ) => RouteError::new(409, err.as_code().unwrap_or("BOD_CONFLICT")),
        _ => match err.as_code() {
            Some(code) => RouteError::new(422, code),
            None => RouteError::new(500, "BOD_WRITE_FAILED"),
        },
    }
}

fn observation_kind(kind: ObservationKind) -> crate::delivery_tracking::ObservationKind {
    match kind {
        ObservationKind::Deployment => crate::delivery_tracking::ObservationKind::Deployment,
        ObservationKind::Rollback => crate::delivery_tracking::ObservationKind::Rollback,
        ObservationKind::ManualEvidence => {
            crate::delivery_tracking::ObservationKind::ManualEvidence
        }
    }
}

fn draft_status_of(status: &str) -> DraftStatus {
    if status == "pending-review" {
        DraftStatus::PendingReview
    } else {
        DraftStatus::Draft
    }
}

/// `POST /api/v1/delivery-tracking/imports`
fn import_tracking(server: &HostServer, endpoint: EndpointRequest) -> Result<Reply, RouteError> {
    let (actor_owned, writer, reader) = write_ports(server, &endpoint)?;
    let actor = &actor_owned;
    let body: DeliveryImportRequest = parse_json(&endpoint)?;
    json_ok(&import_artifact(
        actor,
        writer,
        reader,
        body,
        &write_surface_entries(server),
    )?)
}

fn import_artifact(
    actor: &DeliveryActor,
    writer: &dyn TrackingWrite,
    reader: &dyn TrackingRead,
    body: DeliveryImportRequest,
    entries: &[&'static str],
) -> Result<DeliveryImportResponse, RouteError> {
    // 提供方对象 ID 可以缺：只有定位时进「候选」，由负责人确认后才成为来源身份。
    // 早先这里强制非空，于是命令行上「只有定位」的导入在 HTTP 上根本表达不出来——
    // 那不是更严格，那是把一条真实路径挡在门外。
    let object_id = body
        .source
        .object_id
        .as_deref()
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .map(str::to_string);
    let now = now_ms();
    let locator = body
        .locator
        .as_deref()
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .map(str::to_string)
        .unwrap_or_else(|| source_locator(&body.source));
    let command = crate::delivery_source::ImportSourceCommand {
        idempotency_key: body.idempotency_key,
        company_id: actor.company_id.clone(),
        project_id: body.project_id,
        connection_id: body.source.connection_id.clone(),
        object_type: nonempty_opt(&body.source.object_type),
        provider_object_id: object_id,
        locator: locator.clone(),
        title: body
            .title
            .as_deref()
            .map(str::trim)
            .filter(|value| !value.is_empty())
            .map(str::to_string)
            .unwrap_or_else(|| locator.clone()),
        requirement: body.acceptance,
        owner_id: body
            .owner_id
            .as_deref()
            .map(str::trim)
            .filter(|value| !value.is_empty())
            .map(str::to_string)
            .unwrap_or_else(|| actor.principal.id.as_str().to_string()),
        // 契约里 `targets` 是必填，含义是「这次交付覆盖谁」：写进命令而不是在接口层
        // 另走一次挂目标——那样会有两个幂等键、两次审计，重放时还会各自重建一半。
        targets: body.targets,
        // 给了摘要就顺带登记一条来源修订：连接器随后的部署观察要挂「依据哪一版」，
        // 而那条观察只认得到已经存在的修订行。没给摘要就不写——空修订会被
        // `revision_fingerprint` 拒，凭空造一条等于替调用方伪造依据。
        source_revision: body
            .source
            .digest
            .as_deref()
            .map(str::trim)
            .filter(|value| !value.is_empty())
            .map(|digest| crate::delivery_source::ImportedSourceRevision {
                digest: digest.to_string(),
                observed_at: nonempty_opt(&body.source.observed_at),
            }),
        new_tracking_id: String::new(),
        new_source_id: String::new(),
        new_candidate_id: String::new(),
        imported_by: actor.principal.id.as_str().to_string(),
        correlation_id: body
            .correlation_id
            .filter(|value| !value.trim().is_empty())
            .unwrap_or_else(|| format!("http-{now}")),
        decided_at: nonempty_opt(body.decided_at.as_deref().unwrap_or(""))
            .unwrap_or_else(|| crate::conformance_report::utc_stamp(now)),
    }
    .with_derived_ids();
    let outcome = writer
        .import_source(&actor.principal, &command, now)
        .map_err(|err| {
            // 导入点名了项目：这里的项目是已知事实，不拿猜测填审计。
            reject_after_trace(
                writer,
                actor,
                crate::audit_log::AuditAction::ImportSource,
                Some(command.project_id.as_str()),
                &command.correlation_id,
                &command.decided_at,
                err,
            )
        })?;
    // 候选路径没有跟踪项：这时候没有目标、也没有缺口可读，两者都留空。
    // 用空串冒充「已可跟踪」比缺省更糟——调用方会拿它去 link，然后被 404。
    let tracking_id = outcome.tracking_id.clone().unwrap_or_default();
    let (targets, gaps) = if tracking_id.is_empty() {
        (Vec::new(), Vec::new())
    } else {
        let view = evaluate_read(actor, reader, &tracking_id, entries)?;
        (view.targets, view.gaps)
    };
    Ok(DeliveryImportResponse {
        tracking_id,
        created: outcome.created_tracking && !outcome.replayed,
        targets,
        created_targets: outcome.created_targets.clone(),
        gaps,
        source_id: outcome.source_id.clone(),
        source_revision_id: outcome.source_revision_id.clone(),
        candidate_id: outcome.candidate_id.clone(),
        created_tracking: outcome.created_tracking,
        created_source: outcome.created_source,
        created_candidate: outcome.created_candidate,
        replayed: outcome.replayed,
    })
}

/// `POST /api/v1/delivery-tracking/{id}/links`
fn append_tracking_link(
    server: &HostServer,
    endpoint: EndpointRequest,
) -> Result<Reply, RouteError> {
    use crate::authorization::RecordRejection;
    let (actor_owned, writer, reader) = write_ports(server, &endpoint)?;
    let actor = &actor_owned;
    let tracking_id = endpoint
        .param("id")
        .ok_or_else(|| deny(RecordRejection::NotFound))?;
    let body: DeliveryLinkRequest = parse_json(&endpoint)?;
    let project_id = reader
        .tracking_view(&actor.company_id, tracking_id)
        .map_err(|err| RouteError::new(err.http_status(), err.as_code()))?
        .ok_or_else(|| deny(RecordRejection::NotFound))?
        .tracking
        .project_id;
    let source_id = match (body.source.as_ref(), body.source_id.as_deref()) {
        // 直指来源 ID：不再反查身份字段。命令行手上就是这一个 ID。
        (None, Some(id)) if !id.trim().is_empty() => Some(id.trim().to_string()),
        // 给了身份字段：按它们派生来源 ID（连接器路径的写法）。
        (Some(source), None) => Some(derived_source_id(&actor.company_id, &project_id, source)),
        // 两种都给：谁覆盖谁说不清，宁可拒绝。
        (Some(_), Some(_)) => return Err(RouteError::new(422, "BOD_INVALID_ARGUMENT")),
        _ => None,
    };
    let link = crate::delivery_link::LinkRef::from_options(source_id, body.work_package_revision)
        .map_err(|err| RouteError::new(422, err.code()))?;
    let now = now_ms();
    let command = crate::delivery_link::AppendLinkCommand {
        idempotency_key: body.idempotency_key,
        company_id: actor.company_id.clone(),
        tracking_id: tracking_id.to_string(),
        link,
        targets: body.targets,
        expected_version: body.expected_version,
        linked_by: actor.principal.id.as_str().to_string(),
        correlation_id: nonempty_opt(body.correlation_id.as_deref().unwrap_or(""))
            .unwrap_or_else(|| format!("http-{now}")),
        decided_at: nonempty_opt(body.decided_at.as_deref().unwrap_or(""))
            .unwrap_or_else(|| crate::conformance_report::utc_stamp(now)),
    };
    let outcome = writer
        .append_link(&actor.principal, &command, now)
        .map_err(|err| {
            // 命令只知道跟踪项、不知道项目：范围列如实留空（`scope_project` 可空）。
            reject_after_trace(
                writer,
                actor,
                crate::audit_log::AuditAction::AppendLink,
                None,
                &command.correlation_id,
                &command.decided_at,
                err,
            )
        })?;
    json_ok(&outcome.to_dto())
}

/// `POST /api/v1/delivery-tracking/{id}/target-facts`
///
/// 先读一次跟踪项视图，为的是把「不可见」与「不存在」答成同一个 404——目标定位
/// 是客户侧的三个字符串，直接拿它去写库会让越权调用者从回执差别里试出别的客户
/// 在这条跟踪项下有没有目标。
fn record_target_facts(
    server: &HostServer,
    endpoint: EndpointRequest,
) -> Result<Reply, RouteError> {
    use crate::authorization::RecordRejection;
    use crate::coverage_receipt::SwitchState;
    let (actor_owned, writer, reader) = write_ports(server, &endpoint)?;
    let actor = &actor_owned;
    let tracking_id = endpoint
        .param("id")
        .ok_or_else(|| deny(RecordRejection::NotFound))?;
    let body: DeliveryTargetFactsRequest = parse_json(&endpoint)?;
    reader
        .tracking_view(&actor.company_id, tracking_id)
        .map_err(|err| RouteError::new(err.http_status(), err.as_code()))?
        .ok_or_else(|| deny(RecordRejection::NotFound))?;
    let switch_state = match body.switch_state.trim() {
        "synced" => SwitchState::Synced,
        "not-synced" => SwitchState::NotSynced,
        "unknown" => SwitchState::Unknown,
        // 词表外的值不猜：落成 `unknown` 会让一次笔误看起来像一次核对。
        _ => return Err(RouteError::new(422, "BOD_INVALID_ARGUMENT")),
    };
    let now = now_ms();
    let command = crate::delivery_target_facts::RecordTargetFactsCommand {
        company_id: actor.company_id.clone(),
        tracking_id: tracking_id.to_string(),
        target: body.target,
        switch_state,
        population_known: body.population_known,
        recorded_by: actor.principal.id.as_str().to_string(),
        note: nonempty_opt(body.note.as_deref().unwrap_or("")),
        idempotency_key: body.idempotency_key,
        correlation_id: nonempty_opt(body.correlation_id.as_deref().unwrap_or(""))
            .unwrap_or_else(|| format!("http-{now}")),
        decided_at: nonempty_opt(body.decided_at.as_deref().unwrap_or(""))
            .unwrap_or_else(|| crate::conformance_report::utc_stamp(now)),
    };
    let outcome = writer
        .record_target_facts(&actor.principal, &command, now)
        .map_err(|err| {
            // 命令只知道跟踪项、不知道项目：范围列如实留空（`scope_project` 可空）。
            reject_after_trace(
                writer,
                actor,
                crate::audit_log::AuditAction::RecordTargetFacts,
                None,
                &command.correlation_id,
                &command.decided_at,
                err,
            )
        })?;
    json_ok(&outcome.to_dto())
}

/// `POST /api/v1/delivery-tracking/{id}/signoffs`（V16-T5 / 1.8 ①）。
///
/// 设备签署的**发起入口**。在这之前这条链只活在库层与用例里：`mobile_control` 是纯值
/// 判断、`record_signoff` 只有测试在调，于是「签署能由设备发起」在仓库里找不到一个
/// 生产调用点。
///
/// 三件事分开说清楚：
///
/// 1. **验的是内容，不是设备身份。** 请求体里的摘要与修订号是「设备看到的」那一版，
///    宿主拿**此刻目标的制品事实**（最近一条带摘要的观察）与跟踪项当前修订去比，
///    对不上就拒（`SIGNOFF_DIGEST_CHANGED` / `SIGNOFF_REVISION_CHANGED`）。本仓没有
///    配对表与密钥注册表，所以 `device_id` / `key_id` / `key_revoked` 都是自报值——
///    写进库里只作线索，**不构成设备证明**。真正被宿主验过的是会话主体，落在
///    `signed_by` 一列：把那三格自报值当成「谁签的」，等于把「哪台机器」读成「谁」。
/// 2. **写的是追加。** 同一回执再发一次是重放：内容逐格相同就回 200 + `replayed`，
///    不同则 409（`SIGNOFF_RECEIPT_CONFLICT`），不会悄悄覆盖上一次签署。
/// 3. **准入是成员身份，不是发布权。** 签署不改对外承诺，只是把「这一版我看过了」
///    记下来，与 `link-source` / `target-facts` 同级。客户协作者能看到目标但不在
///    这一档：客户侧回执是另一条线（SB04），本轮不混进来。
fn record_tracking_signoff(
    server: &HostServer,
    endpoint: EndpointRequest,
) -> Result<Reply, RouteError> {
    use crate::authorization::{RecordRejection, StageRequirement};
    use crate::domain::{DomainId, Scope};
    use crate::mobile_control::{AcceptanceTarget, DeviceSignature, issue_receipt};

    let (actor_owned, writer, reader) = write_ports(server, &endpoint)?;

    let actor = &actor_owned;
    let tracking_id = endpoint
        .param("id")
        .ok_or_else(|| deny(RecordRejection::NotFound))?
        .to_string();
    let body: DeliverySignoffRequest = parse_json(&endpoint)?;

    let facts = reader
        .stage_facts(&actor.company_id, &actor.principal)
        .map_err(|err| RouteError::new(err.http_status(), err.as_code()))?;
    // 撤权即时生效：事实里带着撤权修订，说明这个主体此刻不再可信。
    if facts.revoked_at_revision.is_some() {
        return Err(deny(RecordRejection::ApiDenied));
    }

    let Some(rows) = reader
        .deliverable_detail(&actor.company_id, &tracking_id)
        .map_err(|err| RouteError::new(err.http_status(), err.as_code()))?
    else {
        return Err(deny(RecordRejection::NotFound));
    };

    let project = DomainId::new(rows.view.tracking.project_id.as_str());
    let scope = Scope {
        company_id: DomainId::new(actor.company_id.as_str()),
        project_id: Some(project.clone()),
        issue_id: None,
    };
    // 可见性复用详情读的**同一条规则**（`deliverable_detail::project`）：这里不另写一份
    // 「谁能看这个目标」。另写一份的后果是同一个问题有两个答案，且没人知道哪个准。
    let detail = crate::deliverable_detail::project(&facts, &actor.principal, &rows, &scope)
        .map_err(|_| deny(RecordRejection::NotFound))?;
    let visible = detail.targets.iter().any(|detail| {
        target_matches(
            &detail.target.customer_id,
            &detail.target.environment,
            detail.target.deployment_unit.as_deref().unwrap_or(""),
            &body.target,
        )
    });
    if !visible {
        // 看不见与不存在同答：回 403 会泄漏「这条目标确实存在，只是没有你的份」。
        return Err(deny(RecordRejection::NotFound));
    }

    let index = rows
        .view
        .targets
        .iter()
        .position(|view| {
            target_matches(
                &view.target.customer_id,
                &view.target.environment,
                &view.target.deployment_unit,
                &body.target,
            )
        })
        .ok_or_else(|| deny(RecordRejection::NotFound))?;
    let target_row = &rows.view.targets[index].target;

    // 成员身份：本轮只开放内部成员。客户协作者走 H5 回执，不在这一档。
    if !crate::authorization::requirement_met(
        &facts,
        &actor.principal,
        StageRequirement::Membership,
        Some(&project),
    ) {
        return Err(deny(RecordRejection::ScopeDenied));
    }

    // 此刻这一版：摘要取目标事实（最近一条带摘要的观察），修订号取跟踪项当前修订。
    // 没有摘要就是「现场还没被观察过」——签署没有可绑的对象，不拿空串凑一个。
    let Some(digest) = rows
        .facts
        .get(index)
        .and_then(|facts| facts.artifact_digest.as_deref())
        .map(str::trim)
        .filter(|digest| !digest.is_empty())
        .map(str::to_string)
    else {
        return Err(RouteError::new(409, "SIGNOFF_NO_ARTIFACT_FACTS"));
    };
    let current_revision = u32::try_from(rows.view.tracking.resource_version.max(0))
        .map_err(|_| RouteError::new(422, "SIGNOFF_INVALID_REVISION"))?;

    // 重放先判：同一条回执已经登记过。**放在验签之前**——重放问的是「这次签署是否
    // 已经记下」，而验签问的是「现在还能不能签这一版」。制品后来被更正时，重试一个
    // 早已登记的签署不该报「摘要变了」：那会让调用方以为没签上，其实签上了。
    // 内容逐格相同才算重放；用同一个回执号撞不同内容，既不能再写一条，也不能改旧的。
    if let Some(existing) = rows
        .signoffs
        .iter()
        .find(|record| record.receipt_id == body.receipt_id)
    {
        let same = existing.target_id == target_row.target_id
            && u64::from(existing.revision) == body.revision
            && existing.artifact_digest == body.artifact_digest.trim()
            && existing.device_id == body.device_id
            && existing.key_id == body.key_id;
        if !same {
            return Err(RouteError::new(409, "SIGNOFF_RECEIPT_CONFLICT"));
        }
        return json_ok(&DeliverySignoffResponse {
            signoff_id: existing.signoff_id.clone(),
            tracking_id,
            target_id: existing.target_id.clone(),
            receipt_id: existing.receipt_id.clone(),
            revision: u64::from(existing.revision),
            artifact_digest: existing.artifact_digest.clone(),
            device_id: existing.device_id.clone(),
            signed_by: existing.signed_by.clone(),
            signed_at: crate::deliverable_detail::rfc3339_from_ms(existing.signed_at_ms),
            replayed: true,
        });
    }

    let signature = DeviceSignature {
        device_id: body.device_id.clone(),
        key_id: body.key_id.clone(),
        artifact_digest: body.artifact_digest.clone(),
        revision: u32::try_from(body.revision)
            .map_err(|_| RouteError::new(422, "SIGNOFF_INVALID_REVISION"))?,
        signed_at_ms: body.signed_at_ms.unwrap_or_else(now_ms),
        biometric_confirmed: body.biometric_confirmed,
        key_revoked: body.key_revoked,
    };
    let accepted = AcceptanceTarget {
        artifact_digest: digest,
        revision: current_revision,
    };
    let receipt = match issue_receipt(&signature, &accepted, &body.receipt_id) {
        Ok(receipt) => receipt,
        Err(verdict) => return Err(signoff_rejection(verdict)),
    };

    let now = now_ms();
    // 主键由回执派生：同一次签署在两台机器上重试也落在同一行上，而不是靠随机 ID
    // 撞唯一约束来发现重复。
    let signoff_id = format!("so-{}", receipt.receipt_id);
    writer
        .record_signoff(&crate::store::signoff::NewSignoff {
            signoff_id: &signoff_id,
            company_id: &actor.company_id,
            tracking_id: &tracking_id,
            target_id: &target_row.target_id,
            revision: receipt.revision,
            artifact_digest: &receipt.artifact_digest,
            device_id: &receipt.device_id,
            key_id: &signature.key_id,
            signed_by: actor.principal.id.as_str(),
            receipt_id: &receipt.receipt_id,
            signed_at_ms: signature.signed_at_ms,
            recorded_at_ms: now,
        })
        .map_err(write_failed)?;

    json_ok(&DeliverySignoffResponse {
        signoff_id,
        tracking_id,
        target_id: target_row.target_id.clone(),
        receipt_id: receipt.receipt_id,
        revision: u64::from(receipt.revision),
        artifact_digest: receipt.artifact_digest,
        device_id: receipt.device_id,
        signed_by: actor.principal.id.as_str().to_string(),
        signed_at: crate::deliverable_detail::rfc3339_from_ms(signature.signed_at_ms),
        replayed: false,
    })
}

/// `POST /api/v1/management-appointments`
///
/// 任命负责人。`appointed_by` 只取会话主体；epoch 由宿主按头指针 +1 分配。
/// 当前 `ManageScope` 由事实装配判定，请求体不自报公司或主体。
fn appoint_manager(server: &HostServer, endpoint: EndpointRequest) -> Result<Reply, RouteError> {
    let (actor_owned, writer, _reader) = write_ports(server, &endpoint)?;
    let actor = &actor_owned;
    let body: crate::management_api::AppointManagerRequest = parse_json(&endpoint)?;
    match writer.appoint_manager(actor.company_id.as_str(), &actor.principal, &body, now_ms()) {
        Ok(view) => json_ok(&view),
        Err(err) => json_status(
            err.status,
            &crate::management_api::ManagementErrorResponse {
                error: err.code.to_string(),
                message: err.message,
            },
        ),
    }
}

/// `POST /api/v1/management-appointments/{id}/revoke`
///
/// 撤任必须带调用方读到的 `version`；撤任递增 epoch，撤任前签发的管理票证当场失效。
fn revoke_manager(server: &HostServer, endpoint: EndpointRequest) -> Result<Reply, RouteError> {
    use crate::authorization::RecordRejection;
    let (actor_owned, writer, _reader) = write_ports(server, &endpoint)?;
    let actor = &actor_owned;
    let appointment_id = endpoint
        .param("id")
        .ok_or_else(|| deny(RecordRejection::NotFound))?;
    let body: crate::management_api::RevokeManagerRequest = parse_json(&endpoint)?;
    match writer.revoke_manager(
        actor.company_id.as_str(),
        &actor.principal,
        appointment_id,
        &body,
        now_ms(),
    ) {
        Ok(view) => json_ok(&view),
        Err(err) => json_status(
            err.status,
            &crate::management_api::ManagementErrorResponse {
                error: err.code.to_string(),
                message: err.message,
            },
        ),
    }
}

/// `GET /api/v1/projects/{id}/management-appointments`
///
/// 只读作用域历史与当前头指针；需要该作用域的 `ManageScope`。
/// 无管理权与作用域不存在同答 404，不把权限差暴露成存在性枚举。
fn read_management_appointments(
    server: &HostServer,
    endpoint: EndpointRequest,
) -> Result<Reply, RouteError> {
    use crate::authorization::RecordRejection;
    let (actor_owned, reader) = read_ports(server, &endpoint)?;
    let actor = &actor_owned;
    let project_id = endpoint
        .param("id")
        .ok_or_else(|| deny(RecordRejection::NotFound))?;
    let scope =
        crate::management_api::parse_scope(project_id, endpoint.request.query_param("scope"))
            .map_err(|err| RouteError::new(err.status, err.code))?;
    let at = crate::conformance_report::utc_stamp(now_ms());
    let view = reader
        .management_scope_view(actor.company_id.as_str(), &actor.principal, &scope, &at)
        .map_err(|err| RouteError::new(err.http_status(), err.as_code()))?;
    match view {
        Some(view) => json_ok(&view),
        None => Err(deny(RecordRejection::NotFound)),
    }
}

/// `POST /api/v1/file-channels`
///
/// 登记/撤销本地文件上传渠道。登记时宿主自己采目录身份（volume/file），
/// 不信请求体里的路径字符串能代表「同一个目录」；撤销只按 id 停用。
fn apply_file_channel(server: &HostServer, endpoint: EndpointRequest) -> Result<Reply, RouteError> {
    let (actor_owned, writer, _reader) = write_ports(server, &endpoint)?;
    let actor = &actor_owned;
    let body: FileChannelRequest = parse_json(&endpoint)?;
    let now = now_ms();
    let correlation_id = body
        .correlation_id
        .clone()
        .filter(|value| !value.trim().is_empty())
        .unwrap_or_else(|| format!("http-{now}"));
    let decided_at = body
        .decided_at
        .clone()
        .filter(|value| !value.trim().is_empty())
        .unwrap_or_else(|| crate::conformance_report::utc_stamp(now));
    let scope = crate::domain::Scope {
        company_id: crate::domain::DomainId::new(actor.company_id.as_str()),
        project_id: Some(crate::domain::DomainId::new(body.project_id.as_str())),
        issue_id: None,
    };
    let command = crate::file_upload_channel::FileChannelCommand {
        scope: &scope,
        channel_id: &body.channel_id,
        actor: &actor.principal,
        correlation_id: &correlation_id,
        at: &decided_at,
        at_ms: now,
    };
    let outcome = match body.operation {
        FileChannelOperation::Register => {
            let path = body
                .path
                .as_deref()
                .map(str::trim)
                .filter(|path| !path.is_empty())
                .ok_or_else(|| {
                    RouteError::new(422, "BOD_CHANNEL_PATH_REQUIRED")
                        .with_reason("channel register 需要目的地目录")
                })?;
            let observation = crate::repository_identity::DirectoryObservation::capture(
                std::path::Path::new(path),
            )
            .map_err(|_| {
                RouteError::new(422, "BOD_CHANNEL_UNAVAILABLE")
                    .with_reason("目的地路径打不开或不是目录")
            })?;
            writer.register_file_channel(&command, &observation)
        }
        FileChannelOperation::Revoke => {
            if body.path.is_some() {
                return Err(RouteError::new(422, "BOD_CHANNEL_PATH_NOT_ALLOWED")
                    .with_reason("撤销只按渠道 id 停用；换目录请先 revoke 再 register"));
            }
            writer.revoke_file_channel(&command)
        }
    }
    .map_err(write_failed)?;
    file_channel_reply(outcome, body.channel_id, correlation_id)
}

fn file_channel_reply(
    outcome: crate::file_upload_channel::FileChannelMutation,
    channel_id: String,
    correlation_id: String,
) -> Result<Reply, RouteError> {
    use crate::file_upload_channel::FileChannelMutation as Mutation;
    match outcome {
        Mutation::Registered | Mutation::Revoked | Mutation::Replay => {
            json_ok(&FileChannelResponse {
                status: outcome.code().to_string(),
                channel_id,
                correlation_id,
            })
        }
        Mutation::Denied => Err(RouteError::new(403, "BOD_CHANNEL_DENIED")),
        Mutation::InvalidScope => Err(RouteError::new(422, "BOD_CHANNEL_INVALID_SCOPE")),
        Mutation::IdentityConflict => Err(RouteError::new(409, "BOD_CHANNEL_IDENTITY_CONFLICT")),
        Mutation::NotRegistered => Err(RouteError::new(404, "BOD_CHANNEL_NOT_REGISTERED")),
        Mutation::AlreadyRevoked => Err(RouteError::new(409, "BOD_CHANNEL_REVOKED")),
    }
}

/// `POST /api/v1/tier-decisions`
///
/// 读权威当前档位 → 判定 → 按结论在同一次写事务里落档位。判定是纯函数，
/// 归属（公司/主体）由宿主装配时定；命令里不接收这两项。
fn decide_tier(server: &HostServer, endpoint: EndpointRequest) -> Result<Reply, RouteError> {
    let (actor_owned, writer, _reader) = write_ports(server, &endpoint)?;
    let actor = &actor_owned;
    let command: crate::tier_command::TierCommand = parse_json(&endpoint)?;
    let now = now_ms();
    match writer.decide_tier(&command, actor.company_id.as_str(), &actor.principal, now) {
        Ok(report) => json_ok(&report),
        Err(err) => json_status(
            err.status,
            &crate::tier_command::TierErrorResponse {
                error: err.code.to_string(),
                message: err.message,
            },
        ),
    }
}

/// `POST /api/v1/coordination/regroup`
///
/// 装配 → 研判 → 规划（只读）→ 提交（唯一写事务）。公司/主体由宿主装配时定；
/// 请求体只带命令字符串，解析与拒绝都在宿主。结论从运行记录回读。
fn regroup_command(server: &HostServer, endpoint: EndpointRequest) -> Result<Reply, RouteError> {
    let (actor_owned, writer, _reader) = write_ports(server, &endpoint)?;
    let actor = &actor_owned;
    let command: crate::coordination_command::RegroupCommand = parse_json(&endpoint)?;
    let now = now_ms();
    match writer.regroup_coordination(&command, actor.company_id.as_str(), &actor.principal, now) {
        Ok(report) => json_ok(&report),
        Err(err) => json_status(
            err.status,
            &crate::coordination_command::RegroupErrorResponse {
                error: err.code.to_string(),
                message: err.message,
            },
        ),
    }
}

/// `POST /api/v1/impact-edges`
fn register_impact_edge(
    server: &HostServer,
    endpoint: EndpointRequest,
) -> Result<Reply, RouteError> {
    let (actor_owned, writer, _reader) = write_ports(server, &endpoint)?;
    let actor = &actor_owned;
    let body: crate::impact_edges::ImpactEdgeRequest = parse_json(&endpoint)?;
    let kind = crate::impact_edges::ImpactEdgeKind::parse(body.kind.trim())
        .ok_or_else(|| RouteError::new(422, "IMPACT_EDGE_INVALID_INPUT"))?;
    let now = now_ms();
    let correlation_id = body
        .correlation_id
        .as_deref()
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .map(str::to_string)
        .unwrap_or_else(|| format!("http-{now}"));
    let decided_at = body
        .decided_at
        .as_deref()
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .map(str::to_string)
        .unwrap_or_else(|| crate::conformance_report::utc_stamp(now));
    let command = crate::impact_edges::ImpactEdgeCommand {
        company_id: actor.company_id.clone(),
        project_id: body.project_id,
        from_revision: body.from_revision,
        to_revision: body.to_revision,
        kind,
        scope: body.scope,
        basis: body.basis,
        actor_id: actor.principal.id.as_str().to_string(),
        correlation_id: correlation_id.clone(),
        decided_at: decided_at.clone(),
    };
    match writer.register_impact_edge(&actor.principal, &command, now) {
        Ok(outcome) => json_ok(&crate::impact_edges::ImpactEdgeResponse {
            edge: outcome.edge,
            replayed: outcome.replayed,
        }),
        Err(err) => {
            let warning = trace_rejection(
                writer,
                actor,
                crate::audit_log::AuditAction::RegisterImpactEdge,
                Some(&command.project_id),
                &correlation_id,
                &decided_at,
                &err,
            );
            let route = write_failed(err);
            Err(match warning {
                Some(reason) => route.with_reason(reason),
                None => route,
            })
        }
    }
}

/// `GET /api/v1/privacy/retention-review`
fn retention_review(server: &HostServer, endpoint: EndpointRequest) -> Result<Reply, RouteError> {
    let (actor_owned, reader) = read_ports(server, &endpoint)?;
    let actor = &actor_owned;
    match reader.retention_review(&actor.company_id, &actor.principal, now_ms()) {
        Ok(Some(view)) => json_ok(&view),
        Ok(None) => Err(deny(crate::authorization::RecordRejection::NotFound)),
        Err(err) => Err(RouteError::new(err.http_status(), err.as_code())),
    }
}

/// `GET /api/v1/workbench/impact-previews`
fn impact_preview(server: &HostServer, endpoint: EndpointRequest) -> Result<Reply, RouteError> {
    let (actor_owned, reader) = read_ports(server, &endpoint)?;
    let actor = &actor_owned;
    let project = endpoint
        .request
        .query_param("project_id")
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .ok_or_else(|| RouteError::new(422, "IMPACT_PROJECT_REQUIRED"))?;
    let revision = endpoint
        .request
        .query_param("work_package_revision")
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .ok_or_else(|| RouteError::new(422, "IMPACT_REVISION_REQUIRED"))?;
    let compare_to = endpoint
        .request
        .query_param("compare_to")
        .map(str::trim)
        .filter(|value| !value.is_empty());
    match reader.impact_preview(
        &actor.company_id,
        project,
        revision,
        compare_to,
        &actor.principal,
    ) {
        Ok(Some(view)) => json_ok(&view),
        Ok(None) => Err(deny(crate::authorization::RecordRejection::NotFound)),
        Err(err) => Err(RouteError::new(err.http_status(), err.as_code())),
    }
}

/// `POST /api/v1/delivery-acceptance-receipts`
fn record_acceptance_receipt(
    server: &HostServer,
    endpoint: EndpointRequest,
) -> Result<Reply, RouteError> {
    let (actor_owned, writer, _reader) = write_ports(server, &endpoint)?;
    let actor = &actor_owned;
    let body: DeliveryAcceptanceReceiptRequest = parse_json(&endpoint)?;
    let (accepted_at, accepted_at_ms) =
        crate::delivery_observation::parse_observed_at(&body.accepted_at)
            .map_err(|err| RouteError::new(422, err.code()))?;
    let now = now_ms();
    let command = crate::delivery_acceptance::AcceptanceReceiptCommand {
        idempotency_key: body.idempotency_key,
        company_id: actor.company_id.clone(),
        tracking_id: body.tracking_id,
        target: body.target,
        artifact_revision: body.artifact_revision,
        digest: body.digest,
        accepted_at,
        accepted_at_ms,
        signer: body.signer,
        signer_role: body.signer_role,
        note: body.note,
        actor_id: actor.principal.id.as_str().to_string(),
        correlation_id: body
            .correlation_id
            .as_deref()
            .map(str::trim)
            .filter(|value| !value.is_empty())
            .map(str::to_string)
            .unwrap_or_else(|| format!("http-{now}")),
        decided_at: crate::conformance_report::utc_stamp(now),
    };
    let correlation_id = command.correlation_id.clone();
    let decided_at = command.decided_at.clone();
    match writer.record_acceptance_receipt(&actor.principal, &command, now) {
        Ok(outcome) => json_ok(&DeliveryAcceptanceReceiptResponse {
            receipt: outcome.receipt,
            replayed: outcome.replayed,
        }),
        Err(err) => {
            let warning = trace_rejection(
                writer,
                actor,
                crate::audit_log::AuditAction::RecordAcceptanceReceipt,
                None,
                &correlation_id,
                &decided_at,
                &err,
            );
            let route = write_failed(err);
            Err(match warning {
                Some(reason) => route.with_reason(reason),
                None => route,
            })
        }
    }
}

/// `POST /api/v1/delivery-attachments`
fn register_attachment(
    server: &HostServer,
    endpoint: EndpointRequest,
) -> Result<Reply, RouteError> {
    let (actor_owned, writer, _reader) = write_ports(server, &endpoint)?;
    let actor = &actor_owned;
    let body: DeliveryAttachmentRequest = parse_json(&endpoint)?;
    let bytes = crate::delivery_attachment::decode_hex(&body.content_hex)
        .map_err(|_| RouteError::new(422, "DELIVERY_ATTACHMENT_INVALID_INPUT"))?;
    if bytes.len() > crate::delivery_attachment::MAX_ATTACHMENT_BYTES {
        return Err(RouteError::new(413, "DELIVERY_ATTACHMENT_TOO_LARGE"));
    }
    let cas_root = server
        .cas_root()
        .ok_or_else(|| RouteError::new(503, "BOD_CAS_UNAVAILABLE"))?;
    let cas = crate::cas::CasStore::open(cas_root)
        .map_err(|_| RouteError::new(503, "BOD_CAS_UNAVAILABLE"))?;
    let object = cas
        .stage(&bytes, &body.content_type)
        .map_err(|_| RouteError::new(503, "BOD_CAS_UNAVAILABLE"))?;
    let now = now_ms();
    let command = crate::delivery_attachment::AttachmentCommand {
        idempotency_key: body.idempotency_key,
        company_id: actor.company_id.clone(),
        tracking_id: body.tracking_id,
        target: body.target,
        file_name: body.file_name,
        content_type: body.content_type,
        size_bytes: object.size_bytes,
        content_digest: object.digest.value.clone(),
        storage_ref: format!("cas:{}", object.digest.as_string()),
        actor_id: actor.principal.id.as_str().to_string(),
        correlation_id: body
            .correlation_id
            .as_deref()
            .map(str::trim)
            .filter(|value| !value.is_empty())
            .map(str::to_string)
            .unwrap_or_else(|| format!("http-{now}")),
        decided_at: crate::conformance_report::utc_stamp(now),
    };
    let correlation_id = command.correlation_id.clone();
    let decided_at = command.decided_at.clone();
    match writer.register_attachment(&actor.principal, &command, now) {
        Ok(outcome) => json_ok(&DeliveryAttachmentResponse {
            attachment: outcome.attachment,
            replayed: outcome.replayed,
        }),
        Err(err) => {
            let warning = trace_rejection(
                writer,
                actor,
                crate::audit_log::AuditAction::RegisterAttachment,
                None,
                &correlation_id,
                &decided_at,
                &err,
            );
            let route = write_failed(err);
            Err(match warning {
                Some(reason) => route.with_reason(reason),
                None => route,
            })
        }
    }
}

/// `POST /api/v1/repository-commands`：repository 全族写入口。
fn repository_command(server: &HostServer, endpoint: EndpointRequest) -> Result<Reply, RouteError> {
    let (actor_owned, writer, _reader) = write_ports(server, &endpoint)?;
    let actor = &actor_owned;
    let command: crate::repository_host::RepositoryCommandRequest = parse_json(&endpoint)?;
    let cas_root = server
        .cas_root()
        .ok_or_else(|| RouteError::new(503, "BOD_CAS_UNAVAILABLE"))?;
    match writer.repository_command(
        &command,
        &actor.principal,
        &actor.company_id,
        cas_root,
        now_ms(),
    ) {
        Ok(output) => json_ok(&crate::repository_host::RepositoryCommandResponse { output }),
        Err(err) => {
            let code = err.split('：').next().unwrap_or("BOD_REPOSITORY_REJECTED");
            let status = if err.starts_with("BOD_CAS_UNAVAILABLE") {
                503
            } else if err.starts_with("BOD_REPOSITORY_INVALID_INPUT")
                || err.starts_with("BOD_REPOSITORY_UNKNOWN_OPERATION")
            {
                422
            } else {
                409
            };
            json_status(
                status,
                &crate::repository_host::RepositoryCommandErrorResponse {
                    error: code.to_string(),
                    message: err,
                },
            )
        }
    }
}

/// `POST /api/v1/subject-credentials`（本地管理动作）。
fn issue_subject_credential(
    server: &HostServer,
    endpoint: EndpointRequest,
) -> Result<Reply, RouteError> {
    let (actor_owned, writer, _reader) = write_ports(server, &endpoint)?;
    let actor = &actor_owned;
    let command: crate::subject_credential::IssueCommand = parse_json(&endpoint)?;
    let now = now_ms();
    match writer.issue_subject_credential(&command, actor, now) {
        Ok(value) => json_ok(&value),
        Err(err) => json_status(
            err.status,
            &crate::subject_credential::CredentialErrorResponse {
                error: err.code.to_string(),
                message: err.message,
            },
        ),
    }
}

/// `GET /api/v1/subject-credentials`（本地管理动作）。
fn list_subject_credentials(
    server: &HostServer,
    endpoint: EndpointRequest,
) -> Result<Reply, RouteError> {
    let (actor_owned, reader) = read_ports(server, &endpoint)?;
    let actor = &actor_owned;
    let now = now_ms();
    match reader.subject_credentials(&actor.company_id) {
        Ok(rows) => {
            let value = crate::subject_credential::CredentialListResponse {
                credentials: rows.iter().map(|row| row.view(now)).collect(),
            };
            json_ok(&value)
        }
        Err(err) => json_status(
            503,
            &crate::subject_credential::CredentialErrorResponse {
                error: "CREDENTIAL_UNAVAILABLE".to_string(),
                message: err.explain(),
            },
        ),
    }
}

/// `POST /api/v1/subject-credentials/revoke`（本地管理动作）。
fn revoke_subject_credential(
    server: &HostServer,
    endpoint: EndpointRequest,
) -> Result<Reply, RouteError> {
    let (actor_owned, writer, _reader) = write_ports(server, &endpoint)?;
    let actor = &actor_owned;
    let command: crate::subject_credential::RevokeCommand = parse_json(&endpoint)?;
    let now = now_ms();
    match writer.revoke_subject_credential(&command, actor, now) {
        Ok(value) => json_ok(&value),
        // 404 由分发层统一生成，契约里不再声明；这里只给稳定码，不回自由文本。
        Err(err) if err.status == 404 => Err(RouteError::new(404, err.code)),
        Err(err) => json_status(
            err.status,
            &crate::subject_credential::CredentialErrorResponse {
                error: err.code.to_string(),
                message: err.message,
            },
        ),
    }
}

/// `POST /api/v1/sessions`：长期主体凭据换短期令牌。
fn mint_subject_session(
    server: &HostServer,
    endpoint: EndpointRequest,
) -> Result<Reply, RouteError> {
    let (actor_owned, reader) = read_ports(server, &endpoint)?;
    let actor = &actor_owned;
    let now = now_ms();
    let presented = endpoint
        .request
        .bearer_token()
        .ok_or_else(|| RouteError::new(401, DENIED_CODE))?;
    let row = reader
        .authenticate_subject_credential(&actor.company_id, presented, now)
        .map_err(|_| RouteError::new(503, "CREDENTIAL_UNAVAILABLE"))?
        .ok_or_else(|| RouteError::new(401, DENIED_CODE))?;
    let (token, expires_at_ms) = crate::subject_credential::mint_token(
        server.subject_signing_key(),
        server.instance_id(),
        &actor.company_id,
        &row.principal_id,
        &row.credential_id,
        now,
    );
    json_ok(&crate::subject_credential::SessionResponse {
        token,
        credential_id: row.credential_id,
        principal_id: row.principal_id,
        expires_at_ms,
    })
}

/// 三元组是否指向同一个目标。`delivery_targets.deployment_unit` 用空串表示
/// 「整个环境」，请求体里是缺省——两者同义，比较前统一裁空白。
fn target_matches(
    customer_id: &str,
    environment: &str,
    deployment_unit: &str,
    want: &TargetRef,
) -> bool {
    customer_id == want.customer_id
        && environment == want.environment
        && deployment_unit.trim() == want.deployment_unit.as_deref().unwrap_or("").trim()
}

/// 验签失败 → 稳定码。四种原因分开：下一步动作不同（换版本 / 重新核对 / 换密钥 /
/// 重做生物识别），合成一个 `SIGNOFF_REJECTED` 会把「该做什么」丢掉。
fn signoff_rejection(verdict: crate::mobile_control::SignatureVerdict) -> RouteError {
    use crate::mobile_control::SignatureVerdict;
    match verdict {
        SignatureVerdict::Valid => RouteError::new(500, "BOD_WRITE_FAILED"),
        SignatureVerdict::RejectedKeyRevoked => RouteError::new(409, "SIGNOFF_KEY_REVOKED"),
        SignatureVerdict::RejectedBiometricCancelled => {
            RouteError::new(409, "SIGNOFF_BIOMETRIC_CANCELLED")
        }
        SignatureVerdict::RejectedDigestChanged { .. } => {
            RouteError::new(409, "SIGNOFF_DIGEST_CHANGED")
        }
        SignatureVerdict::RejectedRevisionChanged { .. } => {
            RouteError::new(409, "SIGNOFF_REVISION_CHANGED")
        }
    }
}

/// `POST /api/v1/delivery-observations`
fn record_observation(server: &HostServer, endpoint: EndpointRequest) -> Result<Reply, RouteError> {
    use crate::authorization::RecordRejection;
    let (actor_owned, writer, reader) = write_ports(server, &endpoint)?;
    let actor = &actor_owned;
    let body: DeliveryObservationRequest = parse_json(&endpoint)?;
    if body.targets.len() != 1 {
        return Err(RouteError::new(422, "BOD_INVALID_ARGUMENT"));
    }
    let target = body.targets[0].clone();
    let (observed_at, observed_at_ms) =
        crate::delivery_observation::parse_observed_at(&body.source.observed_at)
            .map_err(|err| RouteError::new(422, err.code()))?;
    // 两条定位路径，语义不同，不合并：
    // - 给了 `tracking_id`：调用方已经点名跟踪项（CLI 就是这样），不再按来源反查。
    // - 没给：按来源身份反查，供连接器事件使用。
    let tracking_id = match body.tracking_id.as_deref().map(str::trim) {
        Some(tracking_id) if !tracking_id.is_empty() => tracking_id.to_string(),
        _ => {
            let source_id = derived_source_id(&actor.company_id, &body.project_id, &body.source);
            writer
                .tracking_id_for_source(&actor.company_id, &source_id)
                .map_err(write_failed)?
                .ok_or_else(|| deny(RecordRejection::NotFound))?
        }
    };
    let kind = observation_kind(body.kind);
    // 稳定取值映射到静态串：来源类别要参与观察 ID 的派生，不能是一个临时借用。
    // 未知值直接 422——静默回退会把「拼错的来源类别」写成一条看起来正常的人工补证。
    let source_kind = match body
        .source_kind
        .as_deref()
        .map(str::trim)
        .filter(|value| !value.is_empty())
    {
        None => crate::delivery_observation::default_source_kind(kind),
        Some("connector") => "connector",
        Some("manual") => "manual",
        Some("internal") => "internal",
        Some(_) => return Err(RouteError::new(422, "BOD_INVALID_ARGUMENT")),
    };
    let source_revision_id = match body
        .source_revision
        .as_deref()
        .map(str::trim)
        .filter(|value| !value.is_empty())
    {
        // 显式给优先：命令行上的 `--source-revision` 就是「这条观察依据哪一版来源」，
        // 不该再被 `source` 的字段覆盖。
        Some(revision) => Some(revision.to_string()),
        // 只带摘要的连接器观察：按「该跟踪项的来源 + 摘要」**回查**修订 ID。
        // 修订 ID 是 `(公司, 来源, 内容指纹)` 的派生值，不是摘要——摘要一旦当 ID，
        // 同一份内容挂在两条来源上就只能是两条修订里的一条，库里也找不到自己那一行。
        None if source_kind == "connector" => {
            let digest = body
                .source
                .digest
                .as_deref()
                .map(str::trim)
                .filter(|value| !value.is_empty());
            match digest {
                Some(digest) => {
                    let found = writer
                        .source_revision_id_for_digest(&actor.company_id, &tracking_id, digest)
                        .map_err(write_failed)?;
                    // 查不到就把调用方给的摘要原样交下去，让写入原语报
                    // `SOURCE_REVISION_NOT_FOUND`——替他挑一条别的修订，等于把
                    // 「依据不存在」写成一条成立的观察。
                    Some(found.unwrap_or_else(|| digest.to_string()))
                }
                None => body
                    .source
                    .object_id
                    .as_deref()
                    .map(str::trim)
                    .filter(|value| !value.is_empty())
                    .map(str::to_string),
            }
        }
        // 人工补证没有「来源修订」这一说：它的依据写在 `note` 里。
        None => None,
    };
    let now = now_ms();
    let command = crate::delivery_observation::RecordObservationCommand {
        idempotency_key: body.idempotency_key,
        company_id: actor.company_id.clone(),
        tracking_id: tracking_id.clone(),
        target: target.clone(),
        delegation_id: body
            .delegation_id
            .as_deref()
            .map(str::trim)
            .filter(|value| !value.is_empty())
            .map(str::to_string),
        kind,
        content_kind: body.content_kind,
        source_kind,
        source_ref: body
            .source_ref
            .as_deref()
            .map(str::trim)
            .filter(|value| !value.is_empty())
            .map(str::to_string)
            .unwrap_or_else(|| source_locator(&body.source)),
        source_revision_id,
        artifact_revision: body
            .artifact
            .as_ref()
            .and_then(|artifact| artifact.artifact_revision.clone()),
        digest: body
            .artifact
            .as_ref()
            .and_then(|artifact| artifact.digest.clone())
            .or_else(|| body.source.digest.clone())
            .unwrap_or_default(),
        // 「哪个版本」只能取显式修订或制品修订。这里**不能**回退到 `source.object_id`
        // 或摘要：对象 ID 是「哪个对象」，摘要是「内容什么样」，两者都不是版本。回退之后，
        // `delivery_tracking::digest_conflict`（判据是「同一版本两个摘要」）就永远
        // 看不到两个摘要落在同一个版本上——冲突判据被自己的兜底值废掉了。
        // 两处都没有就留空：这是诚实放弃「同一版本」这条判据，不是猜一个版本。
        revision: {
            let declared = body.revision.trim();
            if declared.is_empty() {
                body.artifact
                    .as_ref()
                    .and_then(|artifact| artifact.artifact_revision.clone())
                    .unwrap_or_default()
            } else {
                declared.to_string()
            }
        },
        note: body.note,
        actor_id: actor.principal.id.as_str().to_string(),
        observed_at,
        observed_at_ms,
        correlation_id: body
            .correlation_id
            .as_deref()
            .map(str::trim)
            .filter(|value| !value.is_empty())
            .map(str::to_string)
            .unwrap_or_else(|| format!("http-{now}")),
        decided_at: body
            .decided_at
            .as_deref()
            .map(str::trim)
            .filter(|value| !value.is_empty())
            .map(str::to_string)
            .unwrap_or_else(|| crate::conformance_report::utc_stamp(now)),
    };
    let correlation_id = command.correlation_id.clone();
    let decided_at = command.decided_at.clone();
    let outcome = match writer.record_observation(&actor.principal, &command, now) {
        Ok(outcome) => outcome,
        Err(err) => {
            // 拒绝必须在业务事务之外留痕：`record_observation` 的事务此时已经回滚，
            // 同一事务里写的审计行会跟着消失。
            let warning = trace_rejection(
                writer,
                actor,
                crate::audit_log::AuditAction::RecordObservation,
                None,
                &correlation_id,
                &decided_at,
                &err,
            );
            let route = write_failed(err);
            return Err(match warning {
                Some(reason) => route.with_reason(reason),
                None => route,
            });
        }
    };
    let view = evaluate_read(actor, reader, &tracking_id, &write_surface_entries(server))?;
    let affected_targets = view
        .targets
        .into_iter()
        .filter(|coverage| coverage.target == target)
        .collect();
    json_ok(&DeliveryObservationResponse {
        observation_id: outcome.observation_id,
        applied: outcome.recorded && !outcome.replayed,
        affected_targets,
        target_id: outcome.target_id,
        recorded: outcome.recorded,
        replayed: outcome.replayed,
        authorized: outcome.authorized,
        version: outcome.version,
        correction_id: outcome.correction_id,
    })
}

/// `POST /api/v1/feedback-receipts/{id}/drafts`
fn create_tracking_draft(
    server: &HostServer,
    endpoint: EndpointRequest,
) -> Result<Reply, RouteError> {
    use crate::authorization::RecordRejection;
    let (actor_owned, writer, _reader) = write_ports(server, &endpoint)?;
    let actor = &actor_owned;
    let tracking_id = endpoint
        .param("id")
        .ok_or_else(|| deny(RecordRejection::NotFound))?;
    let body: DraftCreateRequest = parse_json(&endpoint)?;
    let now = now_ms();
    let unit = body.target.deployment_unit.as_deref().unwrap_or("");
    let digest = crate::canonical_json::length_prefixed_digest(&[
        actor.company_id.as_str(),
        tracking_id,
        body.target.customer_id.as_str(),
        body.target.environment.as_str(),
        unit,
        body.purpose.as_str(),
        body.text.as_str(),
        body.evidence_revision.as_str(),
    ]);
    // 字段缺省才是「用目标客户 ID」这条旧行为；给了值（哪怕是空数组）就照传，
    // 空数组由存储层以 `DRAFT_RECIPIENT_REQUIRED` 拒绝——不在这一层替人补收件人。
    let recipients = match body.recipients.clone() {
        Some(recipients) => recipients,
        None => vec![body.target.customer_id.clone()],
    };
    let command = crate::delivery_draft::CreateDraftCommand {
        // 内容指纹是缺省幂等键：同内容重复保存落回同一份草稿。调用方给了键就用它的，
        // 因为「重试要落回同一次」是调用方的语义，指纹只是没人给时的合理缺省。
        idempotency_key: body
            .idempotency_key
            .as_deref()
            .map(str::trim)
            .filter(|value| !value.is_empty())
            .map(str::to_string)
            .unwrap_or_else(|| format!("http-draft-{digest}")),
        company_id: actor.company_id.clone(),
        tracking_id: tracking_id.to_string(),
        target: body.target,
        purpose: body.purpose,
        recipients,
        references: body.references.clone(),
        gaps: body.gaps,
        text: body.text,
        actor_id: actor.principal.id.as_str().to_string(),
        correlation_id: nonempty_opt(body.correlation_id.as_deref().unwrap_or(""))
            .unwrap_or_else(|| format!("http-{now}")),
        decided_at: nonempty_opt(body.decided_at.as_deref().unwrap_or(""))
            .unwrap_or_else(|| crate::conformance_report::utc_stamp(now)),
        evidence_revision: String::new(),
    };
    let outcome = writer
        .create_draft(&actor.principal, &command, now)
        .map_err(|err| {
            reject_after_trace(
                writer,
                actor,
                crate::audit_log::AuditAction::CreateDraft,
                None,
                &command.correlation_id,
                &command.decided_at,
                err,
            )
        })?;
    json_ok(&DraftResponse {
        draft_id: outcome.draft_id,
        revision: outcome.revision,
        evidence_revision: outcome.evidence_revision.clone(),
        citations: body
            .references
            .into_iter()
            .map(|reference| DraftCitation {
                evidence_revision: outcome.evidence_revision.clone(),
                reference,
                observed_at: outcome.created_at.clone(),
            })
            .collect(),
        status: draft_status_of(&outcome.status),
        created_at: outcome.created_at,
        tracking_id: outcome.tracking_id,
        target_id: outcome.target_id,
        version: outcome.version,
        summary: outcome.summary,
        recorded: outcome.recorded,
        replayed: outcome.replayed,
        authored_by: outcome.authored_by,
    })
}

/// `POST /api/v1/feedback-receipts/{id}/drafts/{draft_id}/send`
fn send_tracking_draft(
    server: &HostServer,
    endpoint: EndpointRequest,
) -> Result<Reply, RouteError> {
    use crate::authorization::RecordRejection;
    let (actor_owned, writer, _reader) = write_ports(server, &endpoint)?;
    let actor = &actor_owned;
    let tracking_id = endpoint
        .param("id")
        .ok_or_else(|| deny(RecordRejection::NotFound))?;
    let draft_id = endpoint
        .param("draft_id")
        .ok_or_else(|| deny(RecordRejection::NotFound))?;
    let body: DraftSendRequest = parse_json(&endpoint)?;
    let now = now_ms();
    let command = crate::delivery_send::SendDraftCommand {
        idempotency_key: body.idempotency_key,
        company_id: actor.company_id.clone(),
        tracking_id: tracking_id.to_string(),
        draft_id: draft_id.to_string(),
        text_revision: body.text_revision,
        evidence_revision: body.evidence_revision,
        target_channel: body.target_channel,
        actor_id: actor.principal.id.as_str().to_string(),
        correlation_id: nonempty_opt(body.correlation_id.as_deref().unwrap_or(""))
            .unwrap_or_else(|| format!("http-{now}")),
        decided_at: nonempty_opt(body.decided_at.as_deref().unwrap_or(""))
            .unwrap_or_else(|| crate::conformance_report::utc_stamp(now)),
    };
    let outcome = writer
        .send_draft(&actor.principal, &command, now)
        .map_err(|err| {
            reject_after_trace(
                writer,
                actor,
                crate::audit_log::AuditAction::SendDraft,
                None,
                &command.correlation_id,
                &command.decided_at,
                err,
            )
        })?;
    json_ok(&DraftSendResponse {
        send_intent_id: outcome.send_intent_id,
        registered: outcome.registered,
        delivery_status: outcome.delivery_status,
        draft_id: outcome.draft_id,
        text_revision: outcome.text_revision,
        evidence_revision: outcome.evidence_revision,
        target_channel: outcome.target_channel,
        status: outcome.status,
        replayed: outcome.replayed,
    })
}

/// `POST /api/v1/delivery-tracking/{id}/dispatches`
///
/// 受理**制品分发意图**（P10 2.1）：只登记六项绑定，不调用任何渠道。
/// 与 `/delivery-send-intents/{id}/dispatch` 不是一回事——那条真的写出文件。
fn accept_tracking_dispatch(
    server: &HostServer,
    endpoint: EndpointRequest,
) -> Result<Reply, RouteError> {
    use crate::authorization::RecordRejection;

    let (actor_owned, writer, _reader) = write_ports(server, &endpoint)?;

    let actor = &actor_owned;
    let tracking_id = endpoint
        .param("id")
        .ok_or_else(|| deny(RecordRejection::NotFound))?
        .to_string();
    let body: DispatchAcceptRequest = parse_json(&endpoint)?;
    let now = now_ms();
    let correlation_id = body.correlation_id.unwrap_or_else(|| format!("http-{now}"));
    let decided_at = body
        .decided_at
        .unwrap_or_else(|| crate::conformance_report::utc_stamp(now));
    let project_scope = body.project_id.clone();
    let command = crate::delivery_dispatch::AcceptDispatchCommand {
        dispatch: crate::delivery_dispatch::NewDispatch {
            company_id: actor.company_id.clone(),
            project_id: body.project_id,
            tracking_id,
            target_id: body.target_id,
            artifact_revision: body.artifact_revision,
            verdict: body.verdict,
            verdict_evidence_revision: body.verdict_evidence_revision,
            channel: body.channel,
            dest_environment: body.dest_environment,
            dest_identity: body.dest_identity,
            // 受理由本机主体发起：不接受请求体自报，否则对外动作的归属可改写。
            actor_id: actor.principal.id.as_str().to_string(),
        },
        correlation_id: correlation_id.clone(),
        decided_at: decided_at.clone(),
    };
    let outcome = writer
        .accept_dispatch_intent(&command, now)
        .map_err(|err| {
            // 受理点的拒绝回滚了业务事务，留痕只能在事务之外补。
            // 项目是请求点名给的，即便它与跟踪项不符，审计记的也是调用方声称的那个。
            reject_after_trace(
                writer,
                actor,
                crate::audit_log::AuditAction::CreateDispatch,
                Some(project_scope.as_str()),
                &correlation_id,
                &decided_at,
                err,
            )
        })?;
    json_ok(&DispatchAcceptResponse::from(outcome))
}

/// `POST /api/v1/delivery-dispatches/{id}/check`
///
/// 出站前按原绑定重验（P10 2.2），**不执行外发**。通过只表示可以进渠道。
fn recheck_tracking_dispatch(
    server: &HostServer,
    endpoint: EndpointRequest,
) -> Result<Reply, RouteError> {
    use crate::authorization::RecordRejection;

    let (actor_owned, writer, _reader) = write_ports(server, &endpoint)?;

    let actor = &actor_owned;
    let dispatch_id = endpoint
        .param("id")
        .ok_or_else(|| deny(RecordRejection::NotFound))?
        .to_string();
    let body: DispatchCheckRequest = parse_json(&endpoint)?;
    let now = now_ms();
    let correlation_id = body.correlation_id.unwrap_or_else(|| format!("http-{now}"));
    let decided_at = body
        .decided_at
        .unwrap_or_else(|| crate::conformance_report::utc_stamp(now));
    let command = crate::delivery_dispatch::RecheckDispatchCommand {
        company_id: actor.company_id.clone(),
        dispatch_id,
        actor_id: actor.principal.id.as_str().to_string(),
        correlation_id: correlation_id.clone(),
        decided_at: decided_at.clone(),
    };
    let outcome = writer
        .recheck_dispatch_intent(&command, now)
        .map_err(|err| {
            // 阻断路径已在同一段**已提交**事务里写过 `block-dispatch`（带真实原因），
            // 这里再补一条 `denied` 会把一次阻断记成两条。只有零写入的拒绝才要补。
            if err.as_code() == Some(crate::delivery_dispatch::BLOCKED_CODE) {
                return write_failed(err);
            }
            // 走到这里还没读到跟踪项：项目范围如实留空。
            reject_after_trace(
                writer,
                actor,
                crate::audit_log::AuditAction::BlockDispatch,
                None,
                &correlation_id,
                &decided_at,
                err,
            )
        })?;
    json_ok(&DispatchCheckResponse::from(outcome))
}

/// `POST /api/v1/delivery-dispatches/{id}/corrections`
///
/// 受理一条**部署纠正意图**（P11 2.2 / MP-T6）：只登记，不外发。这是新动作而
/// 不是 P8 的答复更正——它关联原分发行、要独立授权，原行只被引用不被改写。
///
/// 请求刻意很少：原动作、获准修订、授予（必要时逐次批准）、幂等键。目标与目的地
/// 由原动作决定，请求体里没有这两个字段——MP-T6 要防的正是「纠正时把东西投到
/// 另一个地方」。
fn accept_tracking_deploy_correction(
    server: &HostServer,
    endpoint: EndpointRequest,
) -> Result<Reply, RouteError> {
    use crate::authorization::RecordRejection;

    let (actor_owned, writer, _reader) = write_ports(server, &endpoint)?;

    let actor = &actor_owned;
    let original_dispatch_id = endpoint
        .param("id")
        .ok_or_else(|| deny(RecordRejection::NotFound))?
        .to_string();
    let body: DeployCorrectionRequest = parse_json(&endpoint)?;
    let now = now_ms();
    let correlation_id = body.correlation_id.unwrap_or_else(|| format!("http-{now}"));
    let decided_at = body
        .decided_at
        .unwrap_or_else(|| crate::conformance_report::utc_stamp(now));
    let command = crate::delivery_deploy_correction::AcceptDeployCorrectionCommand {
        correction: crate::delivery_deploy_correction::NewDeployCorrection {
            company_id: actor.company_id.clone(),
            original_dispatch_id,
            approved_revision: body.approved_revision,
            grant_id: body.grant_id,
            approval_id: body.approval_id,
            idempotency_key: body.idempotency_key,
            // 受理由本机主体发起：不接受请求体自报，否则这次部署的归属可改写。
            requested_by: actor.principal.id.as_str().to_string(),
        },
        correlation_id: correlation_id.clone(),
        decided_at: decided_at.clone(),
    };
    let outcome = writer
        .accept_deploy_correction(&command, now)
        .map_err(|err| {
            // 受理点的拒绝回滚了业务事务，留痕只能在事务之外补。
            // 项目范围如实留空：本端点**不接受**调用方自报项目（防止把纠正指到别处），
            // 而拒绝时连原分发行都可能不存在——填一个「从请求里捡来的项目」比留空更糟。
            reject_after_trace(
                writer,
                actor,
                crate::audit_log::AuditAction::CreateDeployCorrection,
                None,
                &correlation_id,
                &decided_at,
                err,
            )
        })?;
    json_ok(&DeployCorrectionResponse::from(outcome))
}

/// `POST /api/v1/delivery-send-intents/{id}/dispatch`
///
/// 第二时点的外调：按渠道登记写出草稿正文。`bod tracking upload` 打这条。
fn dispatch_tracking_send(
    server: &HostServer,
    endpoint: EndpointRequest,
) -> Result<Reply, RouteError> {
    use crate::authorization::RecordRejection;
    let (actor_owned, writer, _reader) = write_ports(server, &endpoint)?;
    let actor = &actor_owned;
    let intent_id = endpoint
        .param("id")
        .ok_or_else(|| deny(RecordRejection::NotFound))?
        .to_string();
    let body: DispatchSendRequest = parse_json(&endpoint)?;
    let now = now_ms();
    let correlation_id = body.correlation_id.unwrap_or_else(|| format!("http-{now}"));
    let decided_at = body
        .decided_at
        .unwrap_or_else(|| crate::conformance_report::utc_stamp(now));
    let project_scope = body.project_id.clone();
    let receipt = writer
        .dispatch_send_intent(
            &crate::file_upload_channel::RegisteredUploadRequest {
                company_id: actor.company_id.clone(),
                project_id: body.project_id,
                channel_id: body.channel_id,
                intent_id,
                actor: actor.principal.clone(),
                correlation_id: correlation_id.clone(),
                decided_at: decided_at.clone(),
            },
            now,
        )
        .map_err(|err| {
            // 受理点的拒绝（未登记渠道、非发布操作人、结果未知）在存储层零写入，
            // 留痕只能在事务之外补。`SEND_BLOCKED` 不补：证据失效那一步已经把
            // 「为什么不能发」写进同一事务并提交，再补一行 denied 会变成两行。
            if err.as_code() == Some(crate::delivery_send::BLOCKED_CODE) {
                return write_failed(err);
            }
            reject_after_trace(
                writer,
                actor,
                crate::audit_log::AuditAction::UploadFile,
                Some(project_scope.as_str()),
                &correlation_id,
                &decided_at,
                err,
            )
        })?;
    if receipt.delivery_status != "confirmed" {
        return Err(RouteError::new(500, "BOD_WRITE_FAILED"));
    }
    json_ok(&DispatchSendResponse {
        send_intent_id: receipt.send_intent_id,
        channel_id: receipt.channel_id,
        dest_file: receipt.dest_file,
        content_sha256: receipt.content_sha256,
        byte_count: receipt.byte_count,
        outbound_calls: receipt.outbound_calls,
        replayed: receipt.replayed,
        delivery_status: DispatchDeliveryStatus::Confirmed,
    })
}

/// `POST /api/v1/delivery-send-intents/{id}/check`
///
/// 出站工作者的重验点，**不执行外发**。通过只表示可以进入渠道；
/// 真实文件写出走 `POST /api/v1/delivery-send-intents/{id}/dispatch`。
fn recheck_tracking_send_intent(
    server: &HostServer,
    endpoint: EndpointRequest,
) -> Result<Reply, RouteError> {
    use crate::authorization::RecordRejection;

    let (actor_owned, writer, _reader) = write_ports(server, &endpoint)?;

    let actor = &actor_owned;
    let intent_id = endpoint
        .param("id")
        .ok_or_else(|| deny(RecordRejection::NotFound))?
        .to_string();
    let body: SendCheckRequest = parse_json(&endpoint)?;
    let now = now_ms();
    let correlation_id = body.correlation_id.unwrap_or_else(|| format!("http-{now}"));
    let decided_at = body
        .decided_at
        .unwrap_or_else(|| crate::conformance_report::utc_stamp(now));
    let command = crate::delivery_send::CheckSendIntentCommand {
        company_id: actor.company_id.clone(),
        intent_id,
        correlation_id: correlation_id.clone(),
        decided_at: decided_at.clone(),
    };
    let outcome = writer
        .check_send_intent(&actor.principal, &command, now)
        .map_err(|err| {
            // 阻断路径已在同一段**已提交**事务里写过 `block-send`（带真实原因），
            // 这里再补一条 `denied` 会把一次阻断记成两条。只有零写入的拒绝才要补。
            if err.as_code() == Some(crate::delivery_send::BLOCKED_CODE) {
                return write_failed(err);
            }
            // 走到这里还没读到跟踪项：项目范围如实留空。
            reject_after_trace(
                writer,
                actor,
                crate::audit_log::AuditAction::BlockSend,
                None,
                &correlation_id,
                &decided_at,
                err,
            )
        })?;
    json_ok(&SendCheckResponse::from(outcome))
}

/// `POST /api/v1/delivery-send-intents/{id}/reconcile`
///
/// 回包丢失后的对账登记。只接受 `unknown` / `not-dispatched`，
/// 任何一条都不会自动重发，也不会把「没查到」写成失败或送达。
fn reconcile_tracking_send_intent(
    server: &HostServer,
    endpoint: EndpointRequest,
) -> Result<Reply, RouteError> {
    use crate::authorization::RecordRejection;

    let (actor_owned, writer, _reader) = write_ports(server, &endpoint)?;

    let actor = &actor_owned;
    let intent_id = endpoint
        .param("id")
        .ok_or_else(|| deny(RecordRejection::NotFound))?
        .to_string();
    let body: SendReconcileRequest = parse_json(&endpoint)?;
    // 词法错误不归属任何业务对象：答 422 + 稳定码，不写审计（没有可回滚的事务，
    // 也没有「本来要做什么」可填）。理由由码本身说清：只接受 unknown / not-dispatched。
    let result = crate::delivery_send::ReconcileResult::parse(&body.result)
        .map_err(|err| RouteError::new(422, err.code()))?;
    let now = now_ms();
    let correlation_id = body.correlation_id.unwrap_or_else(|| format!("http-{now}"));
    let decided_at = body
        .decided_at
        .unwrap_or_else(|| crate::conformance_report::utc_stamp(now));
    let command = crate::delivery_send::ReconcileSendIntentCommand {
        company_id: actor.company_id.clone(),
        intent_id,
        result,
        correlation_id: correlation_id.clone(),
        decided_at: decided_at.clone(),
    };
    let outcome = writer
        .reconcile_send_intent(&actor.principal, &command, now)
        .map_err(|err| {
            // 对账被拒时一行都没写：业务事务已回滚，留痕只能在事务之外补。
            reject_after_trace(
                writer,
                actor,
                crate::audit_log::AuditAction::ReconcileSend,
                None,
                &correlation_id,
                &decided_at,
                err,
            )
        })?;
    json_ok(&SendReconcileResponse::from(outcome))
}

/// `POST /api/v1/delivery-tracking/{id}/corrections`
fn create_tracking_correction(
    server: &HostServer,
    endpoint: EndpointRequest,
) -> Result<Reply, RouteError> {
    use crate::authorization::RecordRejection;
    let (actor_owned, writer, _reader) = write_ports(server, &endpoint)?;
    let actor = &actor_owned;
    let tracking_id = endpoint
        .param("id")
        .ok_or_else(|| deny(RecordRejection::NotFound))?;
    let body: DeliveryCorrectionRequest = parse_json(&endpoint)?;
    let now = now_ms();
    let command = crate::delivery_correction::CreateCorrectionCommand {
        idempotency_key: body.idempotency_key,
        company_id: actor.company_id.clone(),
        tracking_id: tracking_id.to_string(),
        previous_send_intent_id: body.previous_send_intent_id,
        operation: match body.operation {
            CorrectionOperationCode::Withdraw => {
                crate::delivery_correction::CorrectionOperation::Withdraw
            }
            CorrectionOperationCode::Supersede => {
                crate::delivery_correction::CorrectionOperation::Supersede
            }
            CorrectionOperationCode::Reject => {
                crate::delivery_correction::CorrectionOperation::Reject
            }
        },
        reason: body.reason,
        affected: body.affected,
        replacement_draft_id: body.replacement_draft_id.unwrap_or_default(),
        known_downstreams: body.known_downstreams,
        downstreams_open: body.downstreams_open,
        actor_id: actor.principal.id.as_str().to_string(),
        correlation_id: nonempty_opt(body.correlation_id.as_deref().unwrap_or(""))
            .unwrap_or_else(|| format!("http-{now}")),
        decided_at: nonempty_opt(body.decided_at.as_deref().unwrap_or(""))
            .unwrap_or_else(|| crate::conformance_report::utc_stamp(now)),
    };
    let outcome = writer
        .create_correction(&actor.principal, &command, now)
        .map_err(|err| {
            reject_after_trace(
                writer,
                actor,
                crate::audit_log::AuditAction::CreateCorrection,
                None,
                &command.correlation_id,
                &command.decided_at,
                err,
            )
        })?;
    if outcome.coverage != "partial" || outcome.status != "open" {
        return Err(RouteError::new(500, "BOD_WRITE_FAILED"));
    }
    let operation = match outcome.operation.as_str() {
        "withdraw" => CorrectionOperationCode::Withdraw,
        "supersede" => CorrectionOperationCode::Supersede,
        "reject" => CorrectionOperationCode::Reject,
        _ => return Err(RouteError::new(500, "BOD_WRITE_FAILED")),
    };
    json_ok(&DeliveryCorrectionResponse {
        correction_id: outcome.correction_id,
        tracking_id: outcome.tracking_id,
        previous_send_intent_id: outcome.previous_send_intent_id,
        operation,
        coverage: CorrectionCoverage::Partial,
        affected_count: u64::try_from(outcome.affected_count).unwrap_or(u64::MAX),
        downstream_count: u64::try_from(outcome.downstream_count).unwrap_or(u64::MAX),
        status: CorrectionStatus::Open,
        recorded: outcome.recorded,
        replayed: outcome.replayed,
        created_at: outcome.created_at,
    })
}

// ---------------------------------------------------------------------------
// 持续观察委任（P8 7.3.2 / 7.3.3）
// ---------------------------------------------------------------------------

/// `POST /api/v1/delivery-tracking/{id}/delegations`
fn create_tracking_delegation(
    server: &HostServer,
    endpoint: EndpointRequest,
) -> Result<Reply, RouteError> {
    use crate::authorization::RecordRejection;

    let (actor_owned, writer, _reader) = write_ports(server, &endpoint)?;

    let actor = &actor_owned;
    let tracking_id = endpoint
        .param("id")
        .ok_or_else(|| deny(RecordRejection::NotFound))?
        .to_string();
    let body: DelegationCreateRequest = parse_json(&endpoint)?;
    let now = now_ms();
    let correlation_id = body.correlation_id.unwrap_or_else(|| format!("http-{now}"));
    let decided_at = body
        .decided_at
        .unwrap_or_else(|| crate::conformance_report::utc_stamp(now));
    let command = crate::delivery_delegation::CreateDelegationCommand {
        idempotency_key: body.idempotency_key,
        company_id: actor.company_id.clone(),
        tracking_id,
        target: body.target,
        principal_id: body.principal_id,
        expires_at: body.expires_at,
        frequency_secs: body.frequency_secs,
        budget: body.budget,
        allowed_actions: body.allowed_actions,
        stop_conditions: body.stop_conditions,
        actor_id: actor.principal.id.as_str().to_string(),
        correlation_id: correlation_id.clone(),
        decided_at: decided_at.clone(),
    };
    let outcome = writer
        .create_delegation(&actor.principal, &command, now)
        .map_err(|err| {
            // 委任只知道跟踪项、不知道项目：范围列如实留空。
            reject_after_trace(
                writer,
                actor,
                crate::audit_log::AuditAction::CreateDelegation,
                None,
                &correlation_id,
                &decided_at,
                err,
            )
        })?;
    json_ok(&DelegationCreateResponse::from(outcome))
}

/// `POST /api/v1/delivery-delegations/{id}/revoke`
fn revoke_tracking_delegation(
    server: &HostServer,
    endpoint: EndpointRequest,
) -> Result<Reply, RouteError> {
    use crate::authorization::RecordRejection;

    let (actor_owned, writer, _reader) = write_ports(server, &endpoint)?;

    let actor = &actor_owned;
    let delegation_id = endpoint
        .param("id")
        .ok_or_else(|| deny(RecordRejection::NotFound))?
        .to_string();
    let body: DelegationRevokeRequest = parse_json(&endpoint)?;
    let now = now_ms();
    let correlation_id = body.correlation_id.unwrap_or_else(|| format!("http-{now}"));
    let decided_at = body
        .decided_at
        .unwrap_or_else(|| crate::conformance_report::utc_stamp(now));
    let command = crate::delivery_delegation::RevokeDelegationCommand {
        idempotency_key: body.idempotency_key,
        company_id: actor.company_id.clone(),
        delegation_id,
        reason: body.reason,
        actor_id: actor.principal.id.as_str().to_string(),
        correlation_id: correlation_id.clone(),
        decided_at: decided_at.clone(),
    };
    let outcome = writer
        .revoke_delegation(&actor.principal, &command, now)
        .map_err(|err| {
            reject_after_trace(
                writer,
                actor,
                crate::audit_log::AuditAction::RevokeDelegation,
                None,
                &correlation_id,
                &decided_at,
                err,
            )
        })?;
    json_ok(&DelegationRevokeResponse::from(outcome))
}

// ---------------------------------------------------------------------------
// 成员与发布操作人（切片 1 / 2.1、2.2 的命令层；5.3 的入口）
// ---------------------------------------------------------------------------

/// 成员资格只有两种主体。未知取值 422，不静默回退。
fn principal_kind_of(raw: Option<&str>) -> Result<crate::authorization::PrincipalKind, RouteError> {
    use crate::authorization::PrincipalKind;
    match raw.map(str::trim).filter(|value| !value.is_empty()) {
        None | Some("user") => Ok(PrincipalKind::User),
        Some("agent") => Ok(PrincipalKind::Agent),
        Some(_) => Err(RouteError::new(422, "BOD_INVALID_ARGUMENT")),
    }
}

/// 宿主侧的审计语境。**不接受调用方指定**：判定时刻与关联 ID 都取受理当下。
fn audit_context() -> (String, String) {
    let now = now_ms();
    (
        format!("http-{now}"),
        crate::conformance_report::utc_stamp(now),
    )
}

fn member_change(
    principal_id: &str,
    outcome: crate::membership::MembershipOutcome,
    correlation_id: String,
) -> PrincipalChangeResponse {
    use crate::membership::MembershipOutcome as Outcome;
    let (label, revision) = match outcome {
        Outcome::Registered { revision } => ("registered", Some(revision)),
        Outcome::Reactivated { revision } => ("reactivated", Some(revision)),
        Outcome::Unchanged => ("unchanged", None),
        Outcome::Deactivated {
            revocation_revision,
        } => ("deactivated", Some(revocation_revision)),
        Outcome::AlreadyInactive => ("already-inactive", None),
    };
    PrincipalChangeResponse {
        principal_id: principal_id.to_string(),
        outcome: label.to_string(),
        changed: matches!(label, "registered" | "reactivated" | "deactivated"),
        revision,
        correlation_id,
    }
}

fn operator_change(
    principal_id: &str,
    outcome: crate::release_operator::ReleaseOperatorOutcome,
    correlation_id: String,
) -> PrincipalChangeResponse {
    use crate::release_operator::ReleaseOperatorOutcome as Outcome;
    let (label, revision) = match outcome {
        Outcome::Registered { revision } => ("registered", Some(revision)),
        Outcome::Reactivated { revision } => ("reactivated", Some(revision)),
        Outcome::Unchanged => ("unchanged", None),
        Outcome::Deactivated {
            revocation_revision,
        } => ("deactivated", Some(revocation_revision)),
        Outcome::AlreadyInactive => ("already-inactive", None),
    };
    PrincipalChangeResponse {
        principal_id: principal_id.to_string(),
        outcome: label.to_string(),
        changed: matches!(label, "registered" | "reactivated" | "deactivated"),
        revision,
        correlation_id,
    }
}

/// `POST /api/v1/projects/{id}/members`
fn register_project_member(
    server: &HostServer,
    endpoint: EndpointRequest,
) -> Result<Reply, RouteError> {
    use crate::authorization::RecordRejection;
    let (actor_owned, writer, _reader) = write_ports(server, &endpoint)?;
    let actor = &actor_owned;
    let project_id = endpoint
        .param("id")
        .ok_or_else(|| deny(RecordRejection::NotFound))?;
    let body: ProjectMemberRequest = parse_json(&endpoint)?;
    let kind = principal_kind_of(body.principal_kind.as_deref())?;
    let (correlation_id, decided_at) = audit_context();
    let command = crate::membership::MembershipCommand {
        company_id: actor.company_id.as_str(),
        project_id,
        principal_id: body.principal_id.as_str(),
        principal_kind: kind,
        actor: &actor.principal,
        op: crate::membership::MembershipOp::Register,
        correlation_id: &correlation_id,
        decided_at: &decided_at,
        now_ms: now_ms(),
    };
    let outcome = writer
        .apply_project_membership(&command)
        .map_err(write_failed)?;
    json_ok(&member_change(&body.principal_id, outcome, correlation_id))
}

/// `DELETE /api/v1/projects/{id}/members/{principal}`
///
/// 不带请求体：停用是一次资源删除，主体身份已经在路径里。**不接受体里的
/// `principal_id`**——两处都能指定主体时，写错一处会被另一处盖住。
fn deactivate_project_member(
    server: &HostServer,
    endpoint: EndpointRequest,
) -> Result<Reply, RouteError> {
    use crate::authorization::RecordRejection;
    let (actor_owned, writer, _reader) = write_ports(server, &endpoint)?;
    let actor = &actor_owned;
    let project_id = endpoint
        .param("id")
        .ok_or_else(|| deny(RecordRejection::NotFound))?;
    let principal_id = endpoint
        .param("principal")
        .ok_or_else(|| deny(RecordRejection::NotFound))?;
    let (correlation_id, decided_at) = audit_context();
    let command = crate::membership::MembershipCommand {
        company_id: actor.company_id.as_str(),
        project_id,
        principal_id,
        principal_kind: crate::authorization::PrincipalKind::User,
        actor: &actor.principal,
        op: crate::membership::MembershipOp::Deactivate,
        correlation_id: &correlation_id,
        decided_at: &decided_at,
        now_ms: now_ms(),
    };
    let outcome = writer
        .apply_project_membership(&command)
        .map_err(write_failed)?;
    json_ok(&member_change(principal_id, outcome, correlation_id))
}

/// `POST /api/v1/release-operators`
fn register_release_operator(
    server: &HostServer,
    endpoint: EndpointRequest,
) -> Result<Reply, RouteError> {
    let (actor_owned, writer, _reader) = write_ports(server, &endpoint)?;
    let actor = &actor_owned;
    let body: ReleaseOperatorRequest = parse_json(&endpoint)?;
    let (correlation_id, decided_at) = audit_context();
    let command = crate::release_operator::ReleaseOperatorCommand {
        company_id: actor.company_id.as_str(),
        principal_id: body.principal_id.as_str(),
        actor: &actor.principal,
        op: crate::release_operator::ReleaseOperatorOp::Register,
        correlation_id: &correlation_id,
        decided_at: &decided_at,
        now_ms: now_ms(),
    };
    let outcome = writer
        .apply_release_operator(&command)
        .map_err(write_failed)?;
    json_ok(&operator_change(
        &body.principal_id,
        outcome,
        correlation_id,
    ))
}

/// `DELETE /api/v1/release-operators/{principal}`
fn deactivate_release_operator(
    server: &HostServer,
    endpoint: EndpointRequest,
) -> Result<Reply, RouteError> {
    use crate::authorization::RecordRejection;
    let (actor_owned, writer, _reader) = write_ports(server, &endpoint)?;
    let actor = &actor_owned;
    let principal_id = endpoint
        .param("principal")
        .ok_or_else(|| deny(RecordRejection::NotFound))?;
    let (correlation_id, decided_at) = audit_context();
    let command = crate::release_operator::ReleaseOperatorCommand {
        company_id: actor.company_id.as_str(),
        principal_id,
        actor: &actor.principal,
        op: crate::release_operator::ReleaseOperatorOp::Deactivate,
        correlation_id: &correlation_id,
        decided_at: &decided_at,
        now_ms: now_ms(),
    };
    let outcome = writer
        .apply_release_operator(&command)
        .map_err(write_failed)?;
    json_ok(&operator_change(principal_id, outcome, correlation_id))
}

/// §11 的写操作加上 dispatch 与更正。顺序与规格 §11 接口表一致，dispatch 接在 send 之后。
static ROUTES: &[Route<HostServer>] = &[
    Route {
        method: Method::Get,
        pattern: "/api/v1/privacy/diagnostic-preview",
        auth: Auth::Bearer(DENIED_CODE),
        note: "会话密钥 + 会话主体；只读预览，不写库、不入队列、不上传、不改判定",
        contract: Contract {
            summary: "读取诊断上传前的载荷预览",
            request: None,
            query: &[],
            responses: &[ContractResponse::new(
                200,
                "目的地、字段、可能包含的用户材料、业务审计解释与黑盒边界",
                Some(ContractBody::json(
                    "DiagnosticPreview",
                    crate::openapi::schema_of::<crate::diagnostic_preview::DiagnosticPreview>,
                )),
            )],
            status: crate::http_router::Implementation::Served,
        },
        handler: read_diagnostic_preview,
    },
    Route {
        method: Method::Post,
        pattern: "/api/v1/privacy/backups/{id}/retention",
        auth: Auth::Bearer(DENIED_CODE),
        note: "公司范围 ManageScope 才能登记；保留期只写一次，改期拒绝。备份本身不改写。",
        contract: Contract {
            summary: "登记备份保留期",
            request: Some(ContractBody::json(
                "BackupRetentionRequest",
                crate::openapi::schema_of::<crate::material_disposal_api::BackupRetentionRequest>,
            )),
            query: &[],
            responses: &[ContractResponse::new(
                200,
                "保留期登记；replayed=true 表示同一值重放",
                Some(ContractBody::json(
                    "BackupRetentionView",
                    crate::openapi::schema_of::<crate::material_disposal_api::BackupRetentionView>,
                )),
            )],
            status: crate::http_router::Implementation::Served,
        },
        handler: crate::material_disposal_api::set_backup_retention,
    },
    Route {
        method: Method::Get,
        pattern: "/api/v1/privacy/retention-review",
        auth: Auth::Bearer(DENIED_CODE),
        note: "会话主体 + 项目成员；只读列出已到保留期的材料与已导出副本。\
               不删除、不写复核回执；备份保留期没有事实源时写未知",
        contract: Contract {
            summary: "读取到期复核清单",
            request: None,
            query: &[],
            responses: &[ContractResponse::new(
                200,
                "到期材料、到期副本与未知项",
                Some(ContractBody::json(
                    "RetentionReviewView",
                    crate::openapi::schema_of::<crate::retention_review::RetentionReviewView>,
                )),
            )],
            status: crate::http_router::Implementation::Served,
        },
        handler: retention_review,
    },
    Route {
        method: Method::Post,
        pattern: "/api/v1/privacy/materials/{id}/exported-copies",
        auth: Auth::Bearer(DENIED_CODE),
        note: "只认内部项目成员；登记副本去向与保留窗口。副本离开本系统，登记不声称已删除。",
        contract: Contract {
            summary: "登记一份已导出副本",
            request: Some(ContractBody::json(
                "ExportedCopyRequest",
                crate::openapi::schema_of::<crate::material_disposal_api::ExportedCopyRequest>,
            )),
            query: &[],
            responses: &[ContractResponse::new(
                200,
                "副本登记；replayed=true 表示同一副本已登记",
                Some(ContractBody::json(
                    "ExportedCopyView",
                    crate::openapi::schema_of::<crate::material_disposal_api::ExportedCopyView>,
                )),
            )],
            status: crate::http_router::Implementation::Served,
        },
        handler: crate::material_disposal_api::record_exported_copy,
    },
    Route {
        method: Method::Get,
        pattern: "/api/v1/privacy/materials/{id}/disposal-preview",
        auth: Auth::Bearer(DENIED_CODE),
        note: "会话主体 + 材料所属项目成员或绑定客户；预览装配阶段按客户裁剪。只读：不写台账、不开读闸门、不确认处置。",
        contract: Contract {
            summary: "读取材料处置前的影响预览与恢复闸门",
            request: None,
            query: &[
                QueryParam {
                    name: "action",
                    description: "remove-reference / revoke-access / delete-material",
                    required: true,
                },
                QueryParam {
                    name: "target_id",
                    description: "本次处置聚焦的目标；其他目标在装配阶段按权限裁剪",
                    required: true,
                },
            ],
            responses: &[ContractResponse::new(
                200,
                "逐项影响、四项计数与最近恢复批；不明的项保持不明",
                Some(ContractBody::json(
                    "MaterialDisposalPreviewView",
                    crate::openapi::schema_of::<
                        crate::material_disposal_api::MaterialDisposalPreviewView,
                    >,
                )),
            )],
            status: crate::http_router::Implementation::Served,
        },
        handler: crate::material_disposal_api::preview_disposal,
    },
    Route {
        method: Method::Post,
        pattern: "/api/v1/privacy/materials/{id}/disposals",
        auth: Auth::Bearer(DENIED_CODE),
        note: "只认内部项目成员；客户协作者可读预览但不能执行。删除门禁在库层事务内重算，不信预览。",
        contract: Contract {
            summary: "执行材料处置三动作之一并冻结回执",
            request: Some(ContractBody::json(
                "MaterialDisposalRequest",
                crate::openapi::schema_of::<crate::material_disposal_api::MaterialDisposalRequest>,
            )),
            query: &[],
            responses: &[
                ContractResponse::new(
                    200,
                    "处置结果与冻结回执；同一 disposal_id 重放只回读",
                    Some(ContractBody::json(
                        "MaterialDisposalResponse",
                        crate::openapi::schema_of::<
                            crate::material_disposal_api::MaterialDisposalResponse,
                        >,
                    )),
                ),
                ContractResponse::new(409, "同一处置号被换成另一个动作", None),
            ],
            status: crate::http_router::Implementation::Served,
        },
        handler: crate::material_disposal_api::execute_disposal,
    },
    Route {
        method: Method::Get,
        pattern: "/api/v1/privacy/materials/{id}/disposals/{disposal_id}/receipt",
        auth: Auth::Bearer(DENIED_CODE),
        note: "与预览同口径授权，另查回执所属材料：跨材料取回执按 404 处理，不泄漏另一份材料的存在。",
        contract: Contract {
            summary: "读回一次处置的冻结回执",
            request: None,
            query: &[],
            responses: &[ContractResponse::new(
                200,
                "处置当时的逐项结论，重连后与首次一致",
                // 组件名与 Rust 类型名刻意不同：`MaterialDisposalResponse` 内嵌的
                // ReceiptView 会由 $defs 提升成同名组件，这里再用同名注册会撞车。
                Some(ContractBody::json(
                    "MaterialReceiptView",
                    crate::openapi::schema_of::<crate::material_disposal_api::ReceiptView>,
                )),
            )],
            status: crate::http_router::Implementation::Served,
        },
        handler: crate::material_disposal_api::read_receipt,
    },
    Route {
        method: Method::Post,
        pattern: "/api/v1/privacy/materials/{id}/recovery",
        auth: Auth::Bearer(DENIED_CODE),
        note: "内部项目成员且为发布操作人；水位不可确认时仍全量重放，但限制对外读取。",
        contract: Contract {
            summary: "重放处置台账并按备份水位决定读取闸门",
            request: Some(ContractBody::json(
                "MaterialRecoveryRequest",
                crate::openapi::schema_of::<crate::material_disposal_api::MaterialRecoveryRequest>,
            )),
            query: &[],
            responses: &[ContractResponse::new(
                200,
                "重放条数、水位判定与读取闸门",
                Some(ContractBody::json(
                    "MaterialRecoveryResponse",
                    crate::openapi::schema_of::<
                        crate::material_disposal_api::MaterialRecoveryResponse,
                    >,
                )),
            )],
            status: crate::http_router::Implementation::Served,
        },
        handler: crate::material_disposal_api::recover_disposals,
    },
    Route {
        method: Method::Get,
        pattern: "/api/v1/projects/{id}/resume",
        auth: Auth::Bearer(DENIED_CODE),
        note: "只允许当前项目内部成员；客户绑定主体、未归属动作及其他项目动作不返回。授权与事实在同一只读快照中读取；撤权即时拒绝。",
        contract: Contract {
            summary: "按当前授权读取项目接续视图",
            request: None,
            query: &[],
            responses: &[ContractResponse::new(
                200,
                "项目接续视图，不包含未归属或其他项目的未知动作",
                Some(ContractBody::json(
                    "ResumeSnapshot",
                    crate::openapi::schema_of::<crate::resume_inspect::ResumeSnapshot>,
                )),
            )],
            status: crate::http_router::Implementation::Served,
        },
        handler: read_project_resume,
    },
    Route {
        method: Method::Get,
        pattern: "/api/v1/workbench/assignments",
        auth: Auth::Bearer(DENIED_CODE),
        note: "会话密钥 + 会话主体；按当前授权过滤交办。列表空仍 200。未装配主体回 BOD_API_DENIED",
        contract: Contract {
            summary: "读取当前主体可见的交办列表",
            request: None,
            query: WORKBENCH_PROJECT_QUERY,
            responses: &[ContractResponse::new(
                200,
                "可见交办；`total` 等于 items 条数，越权项目不出现",
                Some(ContractBody::json(
                    "AssignmentList",
                    crate::openapi::schema_of::<crate::workbench_ia::AssignmentList>,
                )),
            )],
            status: crate::http_router::Implementation::Served,
        },
        handler: read_workbench_assignments,
    },
    Route {
        method: Method::Post,
        pattern: "/api/v1/workbench/assignments",
        auth: Auth::Bearer(DENIED_CODE),
        note: "会话密钥 + 会话主体；本切片只开放 import-artifact 与 import-git。其余类型 ASSIGNMENT_TYPE_NOT_OPEN，零写入",
        contract: Contract {
            summary: "提交交办：仅已有成果导入可写入",
            request: Some(ContractBody::json(
                "WorkbenchAssignmentRequest",
                crate::openapi::schema_of::<WorkbenchAssignmentRequest>,
            )),
            query: &[],
            responses: &[
                ContractResponse::new(
                    200,
                    "已导入（或重放）的跟踪项：稳定 ID 与当前修订",
                    Some(ContractBody::json(
                        "WorkbenchAssignmentResponse",
                        crate::openapi::schema_of::<WorkbenchAssignmentResponse>,
                    )),
                ),
                ContractResponse::new(422, "交办类型本切片未开放，或导入载荷不成立", None),
            ],
            status: crate::http_router::Implementation::Served,
        },
        handler: submit_workbench_assignment,
    },
    Route {
        method: Method::Get,
        pattern: "/api/v1/workbench/decisions",
        auth: Auth::Bearer(DENIED_CODE),
        note: "会话密钥 + 会话主体；按当前授权过滤待决。覆盖待核实、发送被拦、回执未知、Question、对账案件；动作只列已 served 入口。列表空仍 200",
        contract: Contract {
            summary: "读取当前主体有权处理的待决列表",
            request: None,
            query: WORKBENCH_PROJECT_QUERY,
            responses: &[ContractResponse::new(
                200,
                "可见待决；`total` 等于 items 条数，越权项目不出现",
                Some(ContractBody::json(
                    "DecisionList",
                    crate::openapi::schema_of::<crate::workbench_ia::DecisionList>,
                )),
            )],
            status: crate::http_router::Implementation::Served,
        },
        handler: read_workbench_decisions,
    },
    Route {
        method: Method::Post,
        pattern: "/api/v1/workbench/decisions/{id}",
        auth: Auth::Bearer(DENIED_CODE),
        note: "会话密钥 + 会话主体；按当前授权重装待决后派到既有写入口。预期修订冲突 409 且不写；撤权后与不可见同答。投影不改覆盖结论",
        contract: Contract {
            summary: "提交一条待决决定",
            request: Some(ContractBody::json(
                "WorkbenchDecisionRequest",
                crate::openapi::schema_of::<WorkbenchDecisionRequest>,
            )),
            query: &[],
            responses: &[
                ContractResponse::new(
                    200,
                    "已派发到既有写入口；`replayed` 表示命中同一幂等键",
                    Some(ContractBody::json(
                        "WorkbenchDecisionResponse",
                        crate::openapi::schema_of::<WorkbenchDecisionResponse>,
                    )),
                ),
                ContractResponse::new(
                    409,
                    "预期修订与当前不一致：回 `expected_revision` 与 `current_revision` 供界面提示差异；原决定与业务行未改",
                    Some(ContractBody::json(
                        "DecisionRevisionConflict",
                        crate::openapi::schema_of::<DecisionRevisionConflict>,
                    )),
                ),
            ],
            status: crate::http_router::Implementation::Served,
        },
        handler: submit_workbench_decision,
    },
    Route {
        method: Method::Get,
        pattern: "/api/v1/workbench/deliverables",
        auth: Auth::Bearer(DENIED_CODE),
        note: "会话密钥 + 会话主体；按当前授权过滤交付物目标。客户协作者只见本客户。列表空仍 200",
        contract: Contract {
            summary: "读取当前主体可见的交付物列表",
            request: None,
            query: WORKBENCH_PROJECT_QUERY,
            responses: &[ContractResponse::new(
                200,
                "可见目标；`total` 等于 items 条数，越权项目与兄弟客户不出现",
                Some(ContractBody::json(
                    "DeliverableList",
                    crate::openapi::schema_of::<crate::workbench_ia::DeliverableList>,
                )),
            )],
            status: crate::http_router::Implementation::Served,
        },
        handler: read_workbench_deliverables,
    },
    Route {
        method: Method::Get,
        pattern: "/api/v1/workbench/deliverables/{id}",
        auth: Auth::Bearer(DENIED_CODE),
        note: "会话密钥 + 会话主体（6.5 屏幕 3.3–3.4）。按当前授权过滤：客户协作者只见本客户的目标，\
               一条都不可见时回 BOD_NOT_FOUND（与不存在同答）。三件事分列输出——分发受理、验证结论、\
               现场观察，不合成单一状态码；更正时间线保留每条当时的证据版本。\
               不提供「客户已使用」的验收回执：本仓没有该来源，缺字段好过恒 false 的字段",
        contract: Contract {
            summary: "读取一个跟踪项按目标分列的交付详情与更正时间线",
            request: None,
            query: &[],
            responses: &[ContractResponse::new(
                200,
                "每个可见目标：制品、分发受理、验证结论、现场观察与安装回执；另有更正时间线与待对账条目",
                Some(ContractBody::json(
                    "DeliverableDetail",
                    crate::openapi::schema_of::<crate::deliverable_detail::DeliverableDetail>,
                )),
            )],
            status: crate::http_router::Implementation::Served,
        },
        handler: read_workbench_deliverable_detail,
    },
    Route {
        method: Method::Post,
        pattern: "/api/v1/delivery-tracking/{id}/signoffs",
        auth: Auth::Bearer(DENIED_CODE),
        note: "会话密钥 + 会话主体（V16-T5 / 1.8 ①）。移动 Web 补证签收的发起入口：宿主拿此刻目标的制品摘要\
               与跟踪项当前修订去比对设备自报的那一版，对不上回 409（摘要/修订/密钥/生物识别四码分开）。\
               `device_id`/`key_id`/`key_revoked` 是自报值，不构成设备证明——落库的「谁签的」是会话主体\
               `signed_by`。准入是项目成员身份；客户协作者不在这一档。同一回执重放回 200 + `replayed`，\
               同回执换内容回 409 SIGNOFF_RECEIPT_CONFLICT；签署行追加，不可改写",
        contract: Contract {
            summary: "记录一次设备签署（移动补证签收）",
            request: Some(ContractBody::json(
                "DeliverySignoffRequest",
                crate::openapi::schema_of::<DeliverySignoffRequest>,
            )),
            query: &[],
            responses: &[
                ContractResponse::new(
                    200,
                    "已登记（或重放）的签署：回执、修订、摘要、设备与签署主体；`replayed` 表示命中同一回执",
                    Some(ContractBody::json(
                        "DeliverySignoffResponse",
                        crate::openapi::schema_of::<DeliverySignoffResponse>,
                    )),
                ),
                ContractResponse::new(
                    409,
                    "签名对不上此刻这一版（SIGNOFF_DIGEST_CHANGED / SIGNOFF_REVISION_CHANGED / \
                     SIGNOFF_KEY_REVOKED / SIGNOFF_BIOMETRIC_CANCELLED），或同回执换了内容、\
                     目标还没有制品事实；均零写入",
                    None,
                ),
            ],
            status: crate::http_router::Implementation::Served,
        },
        handler: record_tracking_signoff,
    },
    Route {
        method: Method::Post,
        pattern: "/api/v1/delivery-tracking/imports",
        auth: Auth::Bearer(DENIED_CODE),
        note: "会话密钥 + 会话主体；经 delivery_write 判项目成员（Submit）。导入权限与发布执行权限分开：\
               凭此不能部署、不能通知客户。同幂等键不同载荷回 409，重放返回原跟踪项。未装配写端口回 BOD_API_DENIED",
        contract: Contract {
            summary: "导入外部来源并建立交付跟踪项",
            request: Some(ContractBody::json(
                "DeliveryImportRequest",
                crate::openapi::schema_of::<DeliveryImportRequest>,
            )),
            query: &[],
            responses: &[ContractResponse::new(
                200,
                "已建立（或幂等重放命中）的跟踪项：稳定 ID、已关联目标与缺口；`created` 区分首次与重放",
                Some(ContractBody::json(
                    "DeliveryImportResponse",
                    crate::openapi::schema_of::<DeliveryImportResponse>,
                )),
            )],
            status: crate::http_router::Implementation::Served,
        },
        handler: import_tracking,
    },
    Route {
        method: Method::Post,
        pattern: "/api/v1/delivery-tracking/{id}/links",
        auth: Auth::Bearer(DENIED_CODE),
        note: "会话密钥 + 会话主体；经 delivery_write 判成员。追加来源或内部工作包关系，按 expected_version 防覆盖；\
               重复提交返回已有关系而不是第二条。未装配写端口回 BOD_API_DENIED",
        contract: Contract {
            summary: "给跟踪项追加来源或内部工作包关联",
            request: Some(ContractBody::json(
                "DeliveryLinkRequest",
                crate::openapi::schema_of::<DeliveryLinkRequest>,
            )),
            query: &[],
            responses: &[ContractResponse::new(
                200,
                "追加结果：关系 ID、是否新建与追加后的版本；重复提交时 `appended=false`",
                Some(ContractBody::json(
                    "DeliveryLinkResponse",
                    crate::openapi::schema_of::<DeliveryLinkResponse>,
                )),
            )],
            status: crate::http_router::Implementation::Served,
        },
        handler: append_tracking_link,
    },
    Route {
        method: Method::Post,
        pattern: "/api/v1/delivery-tracking/{id}/target-facts",
        auth: Auth::Bearer(DENIED_CODE),
        note: "会话密钥 + 会话主体；经 delivery_write 判成员。核对目标的**当前事实**（功能开关状态、\
               受影响人群是否已知），改写目标行而不追加观察。覆盖判定直接读这两列，所以这是\
               「这个目标能不能分发」在切片 1 里唯一的写入来源。目标必须已存在（不存在 404，\
               不顺手建目标）；两项都必填，缺一项 422。同值核对推进 updated_at_ms 但 changed=false",
        contract: Contract {
            summary: "核对交付目标的开关状态与受影响人群",
            request: Some(ContractBody::json(
                "DeliveryTargetFactsRequest",
                crate::openapi::schema_of::<DeliveryTargetFactsRequest>,
            )),
            query: &[],
            responses: &[
                ContractResponse::new(
                    200,
                    "核对结果：写入后的两项值、核对时刻、是否真的变了",
                    Some(ContractBody::json(
                        "DeliveryTargetFactsResponse",
                        crate::openapi::schema_of::<DeliveryTargetFactsResponse>,
                    )),
                ),
                ContractResponse::new(422, "开关状态不在词表内，或两项未同时给出", None),
            ],
            status: crate::http_router::Implementation::Served,
        },
        handler: record_target_facts,
    },
    Route {
        method: Method::Get,
        pattern: "/api/v1/delivery-tracking/{id}",
        auth: Auth::Bearer(DENIED_CODE),
        note: "会话密钥 + §34.12 主体/目标判定（P8 3.6 B5 已接线）。判定顺序：主体 → 记录立场 → \
               目标粒度；未配主体的宿主一律 BOD_API_DENIED，对任何 id 同答。读取按授权目标过滤：\
               对调用者不可见的客户不出现在 targets 里，一条都不可见时回 BOD_NOT_FOUND（与不存在同答）。\
               事实装配失败回 503 BOD_FACTS_UNAVAILABLE，不降级为空事实",
        contract: Contract {
            summary: "读取跟踪项的覆盖结论与允许动作",
            request: None,
            query: &[],
            responses: &[ContractResponse::new(
                200,
                "覆盖结论、证据版本与来源时间、缺口、负责人与允许动作",
                Some(ContractBody::json(
                    "DeliveryTrackingView",
                    crate::openapi::schema_of::<DeliveryTrackingView>,
                )),
            )],
            status: crate::http_router::Implementation::Served,
        },
        handler: read_tracking,
    },
    Route {
        method: Method::Post,
        pattern: "/api/v1/delivery-observations",
        auth: Auth::Bearer(DENIED_CODE),
        note: "会话密钥 + 会话主体；经 delivery_write 判成员。与 §34.10 的同一路径合并为一处契约：\
               按来源身份反查跟踪项，重复事件只确认一次。未装配写端口回 BOD_API_DENIED",
        contract: Contract {
            summary: "接收部署、回滚或人工补证观察",
            request: Some(ContractBody::json(
                "DeliveryObservationRequest",
                crate::openapi::schema_of::<DeliveryObservationRequest>,
            )),
            query: &[],
            responses: &[ContractResponse::new(
                200,
                "观察登记结果与受影响目标的新结论；乱序事件按来源序列落位，不回退已确认结论",
                Some(ContractBody::json(
                    "DeliveryObservationResponse",
                    crate::openapi::schema_of::<DeliveryObservationResponse>,
                )),
            )],
            status: crate::http_router::Implementation::Served,
        },
        handler: record_observation,
    },
    Route {
        method: Method::Post,
        pattern: "/api/v1/feedback-receipts/{id}/drafts",
        auth: Auth::Bearer(DENIED_CODE),
        note: "会话密钥 + 会话主体；经 delivery_write 判成员。保存草稿**不产生任何出站动作**，\
               本路径不调用渠道。未装配写端口回 BOD_API_DENIED",
        contract: Contract {
            summary: "为客户目标装配答复草稿（不外发）",
            request: Some(ContractBody::json(
                "DraftCreateRequest",
                crate::openapi::schema_of::<DraftCreateRequest>,
            )),
            query: &[],
            responses: &[ContractResponse::new(
                200,
                "草稿修订、所依据的证据修订与逐项引用；状态为 draft 或 pending-review",
                Some(ContractBody::json(
                    "DraftResponse",
                    crate::openapi::schema_of::<DraftResponse>,
                )),
            )],
            status: crate::http_router::Implementation::Served,
        },
        handler: create_tracking_draft,
    },
    Route {
        method: Method::Post,
        pattern: "/api/v1/feedback-receipts/{id}/drafts/{draft_id}/send",
        auth: Auth::Bearer(DENIED_CODE),
        note: "会话密钥 + 会话主体；发送走 UoW 发布操作人闸门。受理点与出站点各重验一次；\
               证据失效回 409。受理成功只表示意图已登记，渠道结果另查。未装配写端口回 BOD_API_DENIED",
        contract: Contract {
            summary: "提交草稿发送意图（渠道结果另查）",
            request: Some(ContractBody::json(
                "DraftSendRequest",
                crate::openapi::schema_of::<DraftSendRequest>,
            )),
            query: &[],
            responses: &[ContractResponse::new(
                200,
                "已登记的发送意图；`delivery_status` 只能是 unknown——提交成功不等于送达",
                Some(ContractBody::json(
                    "DraftSendResponse",
                    crate::openapi::schema_of::<DraftSendResponse>,
                )),
            )],
            status: crate::http_router::Implementation::Served,
        },
        handler: send_tracking_draft,
    },
    Route {
        method: Method::Post,
        pattern: "/api/v1/delivery-send-intents/{id}/dispatch",
        auth: Auth::Bearer(DENIED_CODE),
        note: "会话密钥 + 会话主体；写宿主按已登记渠道调用 upload_file。请求只带意图与渠道标识，\
               不含文件字节与目的地路径。入队后撤权或证据变化阻断且零写入；已有回执重放不二写。\
               未装配写端口回 BOD_API_DENIED",
        contract: Contract {
            summary: "按已登记渠道外发已入队的发送意图",
            request: Some(ContractBody::json(
                "DispatchSendRequest",
                crate::openapi::schema_of::<DispatchSendRequest>,
            )),
            query: &[],
            responses: &[ContractResponse::new(
                200,
                "文件回执：目的地文件名、内容摘要与是否重放；`delivery_status` 只在写出后为 confirmed",
                Some(ContractBody::json(
                    "DispatchSendResponse",
                    crate::openapi::schema_of::<DispatchSendResponse>,
                )),
            )],
            status: crate::http_router::Implementation::Served,
        },
        handler: dispatch_tracking_send,
    },
    Route {
        method: Method::Post,
        pattern: "/api/v1/delivery-send-intents/{id}/check",
        auth: Auth::Bearer(DENIED_CODE),
        note: "会话密钥 + 会话主体；经 delivery_write 做发布操作人判定。出站前重验，**不调用渠道**：\
               请求只带意图 ID，草稿/修订/证据/通道全由宿主读。证据变化或撤权时意图与草稿转待重审\
               并写 block-send（提交，不回滚）；零写入的拒绝补一条 denied。未装配写端口回 BOD_API_DENIED",
        contract: Contract {
            summary: "出站前重验发送意图（不外发）",
            request: Some(ContractBody::json(
                "SendCheckRequest",
                crate::openapi::schema_of::<SendCheckRequest>,
            )),
            query: &[],
            responses: &[ContractResponse::new(
                200,
                "重验结论：`ready=true` 只表示可以进渠道，`note` 明确本次未外发",
                Some(ContractBody::json(
                    "SendCheckResponse",
                    crate::openapi::schema_of::<SendCheckResponse>,
                )),
            )],
            status: crate::http_router::Implementation::Served,
        },
        handler: recheck_tracking_send_intent,
    },
    Route {
        method: Method::Post,
        pattern: "/api/v1/delivery-send-intents/{id}/reconcile",
        auth: Auth::Bearer(DENIED_CODE),
        note: "会话密钥 + 会话主体。回包丢失后的对账登记：只接受 unknown / not-dispatched，\
               不推断送达、不自动补发。被拒时零写入并补一条 denied（reconcile-send）。\
               未装配写端口回 BOD_API_DENIED",
        contract: Contract {
            summary: "登记发送意图的对账结论",
            request: Some(ContractBody::json(
                "SendReconcileRequest",
                crate::openapi::schema_of::<SendReconcileRequest>,
            )),
            query: &[],
            responses: &[ContractResponse::new(
                200,
                "对账结果：意图状态与 `delivery_status` 恒为 unknown；`note` 说明为何不重发",
                Some(ContractBody::json(
                    "SendReconcileResponse",
                    crate::openapi::schema_of::<SendReconcileResponse>,
                )),
            )],
            status: crate::http_router::Implementation::Served,
        },
        handler: reconcile_tracking_send_intent,
    },
    Route {
        method: Method::Post,
        pattern: "/api/v1/delivery-tracking/{id}/corrections",
        auth: Auth::Bearer(DENIED_CODE),
        note: "会话密钥 + 会话主体；经 delivery_write 判成员。追加独立更正对象，不改写原答复、\
               原证据引用或原发送意图。覆盖范围由系统判定为 partial，请求不得自报 coverage。\
               未装配写端口回 BOD_API_DENIED",
        contract: Contract {
            summary: "为跟踪项追加更正对象（不改写原答复）",
            request: Some(ContractBody::json(
                "DeliveryCorrectionRequest",
                crate::openapi::schema_of::<DeliveryCorrectionRequest>,
            )),
            query: &[],
            responses: &[ContractResponse::new(
                200,
                "已追加（或幂等重放）的更正：覆盖恒为 partial，状态恒为 open；`recorded` 区分首次与重放",
                Some(ContractBody::json(
                    "DeliveryCorrectionResponse",
                    crate::openapi::schema_of::<DeliveryCorrectionResponse>,
                )),
            )],
            status: crate::http_router::Implementation::Served,
        },
        handler: create_tracking_correction,
    },
    Route {
        method: Method::Post,
        pattern: "/api/v1/delivery-tracking/{id}/delegations",
        auth: Auth::Bearer(DENIED_CODE),
        note: "会话密钥 + 会话主体；经 delivery_write 判成员。目标必须已挂在跟踪项上，\
               委任不凭空建客户记录。未装配写端口回 BOD_API_DENIED",
        contract: Contract {
            summary: "登记一条持续观察委任（限时、限频、限条数、限允许动作）",
            request: Some(ContractBody::json(
                "DelegationCreateRequest",
                crate::openapi::schema_of::<DelegationCreateRequest>,
            )),
            query: &[],
            responses: &[
                ContractResponse::new(
                    200,
                    "已登记（或幂等重放）的委任：稳定 ID、当前状态与规范化后的期限",
                    Some(ContractBody::json(
                        "DelegationCreateResponse",
                        crate::openapi::schema_of::<DelegationCreateResponse>,
                    )),
                ),
                ContractResponse::new(422, "载荷不成立：缺期限、预算非正、目标不存在", None),
            ],
            status: crate::http_router::Implementation::Served,
        },
        handler: create_tracking_delegation,
    },
    Route {
        method: Method::Post,
        pattern: "/api/v1/delivery-delegations/{id}/revoke",
        auth: Auth::Bearer(DENIED_CODE),
        note: "会话密钥 + 会话主体；经 delivery_write 判成员。撤销是追加一条撤权事件，\
               原委任不改写；已撤销再撤回 already-revoked。未装配写端口回 BOD_API_DENIED",
        contract: Contract {
            summary: "撤销一条持续观察委任（不改写原委任）",
            request: Some(ContractBody::json(
                "DelegationRevokeRequest",
                crate::openapi::schema_of::<DelegationRevokeRequest>,
            )),
            query: &[],
            responses: &[ContractResponse::new(
                200,
                "撤销结果：`revoked=false` 表示此前已撤销（幂等重放）",
                Some(ContractBody::json(
                    "DelegationRevokeResponse",
                    crate::openapi::schema_of::<DelegationRevokeResponse>,
                )),
            )],
            status: crate::http_router::Implementation::Served,
        },
        handler: revoke_tracking_delegation,
    },
    Route {
        method: Method::Post,
        pattern: "/api/v1/delivery-tracking/{id}/dispatches",
        auth: Auth::Bearer(DENIED_CODE),
        note: "会话密钥 + 会话主体；受理**制品分发意图**（P10 2.1）：只登记六项绑定，\
               不调用渠道、不写送达状态。同一组绑定重放不二写。拒绝回滚业务事务并在事务外\
               补一条 denied（create-dispatch）。未装配写端口回 BOD_API_DENIED",
        contract: Contract {
            summary: "受理一条制品分发意图（不外发）",
            request: Some(ContractBody::json(
                "DispatchAcceptRequest",
                crate::openapi::schema_of::<DispatchAcceptRequest>,
            )),
            query: &[],
            responses: &[ContractResponse::new(
                200,
                "受理结果：稳定分发 ID 与六项绑定回显；`delivery_status` 恒 unknown",
                Some(ContractBody::json(
                    "DispatchAcceptResponse",
                    crate::openapi::schema_of::<DispatchAcceptResponse>,
                )),
            )],
            status: crate::http_router::Implementation::Served,
        },
        handler: accept_tracking_dispatch,
    },
    Route {
        method: Method::Post,
        pattern: "/api/v1/delivery-dispatches/{id}/check",
        auth: Auth::Bearer(DENIED_CODE),
        note: "会话密钥 + 会话主体。出站前按原绑定重验，**不调用渠道**：请求只带意图 ID，\
               绑定、通道策略与当前判定全由宿主读。策略失效时意图转待复核并写 block-dispatch\
               （提交，不回滚）；零写入的拒绝补一条 denied。未装配写端口回 BOD_API_DENIED",
        contract: Contract {
            summary: "出站前重验制品分发意图（不外发）",
            request: Some(ContractBody::json(
                "DispatchCheckRequest",
                crate::openapi::schema_of::<DispatchCheckRequest>,
            )),
            query: &[],
            responses: &[ContractResponse::new(
                200,
                "重验结论：`ready=true` 只表示可以进渠道，`note` 明确本次未外发",
                Some(ContractBody::json(
                    "DispatchCheckResponse",
                    crate::openapi::schema_of::<DispatchCheckResponse>,
                )),
            )],
            status: crate::http_router::Implementation::Served,
        },
        handler: recheck_tracking_dispatch,
    },
    Route {
        method: Method::Post,
        pattern: "/api/v1/delivery-dispatches/{id}/corrections",
        auth: Auth::Bearer(DENIED_CODE),
        note: "会话密钥 + 会话主体；受理**部署纠正意图**（P11 2.2 / MP-T6）：关联原分发行、\
               独立授权（授予 + 策略要求的逐次批准），原行只被引用不被改写，不外发。\
               原动作结果未知则拒并要求先对账（422），原动作不存在回 404。\
               零写入的拒绝在事务外补一条 denied（create-deploy-correction）",
        contract: Contract {
            summary: "登记一条部署纠正意图（不外发）",
            request: Some(ContractBody::json(
                "DeployCorrectionRequest",
                crate::openapi::schema_of::<DeployCorrectionRequest>,
            )),
            query: &[],
            responses: &[
                ContractResponse::new(
                    200,
                    "受理结果：稳定纠正 ID 与原动作继承来的目标/目的地；`outbound` 恒 none",
                    Some(ContractBody::json(
                        "DeployCorrectionResponse",
                        crate::openapi::schema_of::<DeployCorrectionResponse>,
                    )),
                ),
                ContractResponse::new(
                    422,
                    "获准修订未通过验收、原动作结果未知、授予不生效、逐次批准缺失或不属该授予、幂等键复用",
                    None,
                ),
            ],
            status: crate::http_router::Implementation::Served,
        },
        handler: accept_tracking_deploy_correction,
    },
    Route {
        method: Method::Post,
        pattern: "/api/v1/projects/{id}/members",
        auth: Auth::Bearer(DENIED_CODE),
        note: "会话密钥 + 会话主体；经 membership::apply 判 ManageScope。非管理者 403 BOD_SCOPE_DENIED 且零行；\
               已在职重放 outcome=unchanged，不推进修订、不写第二条审计",
        contract: Contract {
            summary: "把一个主体登记为项目成员（需要管理范围）",
            request: Some(ContractBody::json(
                "ProjectMemberRequest",
                crate::openapi::schema_of::<ProjectMemberRequest>,
            )),
            query: &[],
            responses: &[
                ContractResponse::new(
                    200,
                    "登记结果：`changed=false` 表示目标状态已经成立",
                    Some(ContractBody::json(
                        "PrincipalChangeResponse",
                        crate::openapi::schema_of::<PrincipalChangeResponse>,
                    )),
                ),
                ContractResponse::new(403, "调用者对该项目没有 ManageScope", None),
                ContractResponse::new(422, "主体类别不成立或主体为空", None),
            ],
            status: crate::http_router::Implementation::Served,
        },
        handler: register_project_member,
    },
    Route {
        method: Method::Delete,
        pattern: "/api/v1/projects/{id}/members/{principal}",
        auth: Auth::Bearer(DENIED_CODE),
        note: "会话密钥 + 会话主体；停用项目成员。主体身份只从路径取，不接受请求体。\
               非管理者 403 BOD_SCOPE_DENIED；已停用 outcome=already-inactive",
        contract: Contract {
            summary: "停用一个项目成员（需要管理范围）",
            request: None,
            query: &[],
            responses: &[
                ContractResponse::new(
                    200,
                    "停用结果；`revision` 是本次撤权修订",
                    Some(ContractBody::json(
                        "PrincipalChangeResponse",
                        crate::openapi::schema_of::<PrincipalChangeResponse>,
                    )),
                ),
                ContractResponse::new(403, "调用者对该项目没有 ManageScope", None),
            ],
            status: crate::http_router::Implementation::Served,
        },
        handler: deactivate_project_member,
    },
    Route {
        method: Method::Post,
        pattern: "/api/v1/release-operators",
        auth: Auth::Bearer(DENIED_CODE),
        note: "会话密钥 + 会话主体；经 release_operator::apply 判公司范围 ManageScope。\
               非管理者 403 BOD_SCOPE_DENIED 且名单不变",
        contract: Contract {
            summary: "把一个主体登记为发布操作人（需要公司范围管理权）",
            request: Some(ContractBody::json(
                "ReleaseOperatorRequest",
                crate::openapi::schema_of::<ReleaseOperatorRequest>,
            )),
            query: &[],
            responses: &[
                ContractResponse::new(
                    200,
                    "登记结果：`changed=false` 表示目标状态已经成立",
                    Some(ContractBody::json(
                        "PrincipalChangeResponse",
                        crate::openapi::schema_of::<PrincipalChangeResponse>,
                    )),
                ),
                ContractResponse::new(403, "调用者对该企业没有 ManageScope", None),
                ContractResponse::new(422, "主体为空", None),
            ],
            status: crate::http_router::Implementation::Served,
        },
        handler: register_release_operator,
    },
    Route {
        method: Method::Delete,
        pattern: "/api/v1/release-operators/{principal}",
        auth: Auth::Bearer(DENIED_CODE),
        note: "会话密钥 + 会话主体；停用发布操作人。主体身份只从路径取，不接受请求体",
        contract: Contract {
            summary: "停用一个发布操作人（需要公司范围管理权）",
            request: None,
            query: &[],
            responses: &[
                ContractResponse::new(
                    200,
                    "停用结果；`revision` 是本次撤权修订",
                    Some(ContractBody::json(
                        "PrincipalChangeResponse",
                        crate::openapi::schema_of::<PrincipalChangeResponse>,
                    )),
                ),
                ContractResponse::new(403, "调用者对该企业没有 ManageScope", None),
            ],
            status: crate::http_router::Implementation::Served,
        },
        handler: deactivate_release_operator,
    },
    Route {
        method: Method::Post,
        pattern: "/api/v1/management-appointments",
        auth: Auth::Bearer(DENIED_CODE),
        note: "会话密钥 + 会话主体；经 management_api 判当前作用域 ManageScope。               `appointed_by` 只取会话主体；epoch 由宿主按头指针 +1 分配，请求没有该字段。               同一作用域已有在任负责人回 409，不产生第二主",
        contract: Contract {
            summary: "任命一个管理负责人（需要作用域 ManageScope）",
            request: Some(ContractBody::json(
                "AppointManagerRequest",
                crate::openapi::schema_of::<crate::management_api::AppointManagerRequest>,
            )),
            query: &[],
            responses: &[
                ContractResponse::new(
                    200,
                    "新任委任：epoch、状态、版本与命令集",
                    Some(ContractBody::json(
                        "ManagementAppointmentView",
                        crate::openapi::schema_of::<crate::management_api::ManagementAppointmentView>,
                    )),
                ),
                ContractResponse::new(403, "调用者对该作用域没有 ManageScope", None),
                ContractResponse::new(409, "作用域已有在任负责人，或并发头指针冲突", None),
                ContractResponse::new(422, "命令集/scope/时间为空或不合法", None),
            ],
            status: crate::http_router::Implementation::Served,
        },
        handler: appoint_manager,
    },
    Route {
        method: Method::Post,
        pattern: "/api/v1/management-appointments/{id}/revoke",
        auth: Auth::Bearer(DENIED_CODE),
        note: "会话密钥 + 会话主体；撤任需要该作用域 ManageScope。必须带期望版本；               撤任递增 epoch，撤任前签发的管理票证当场失效。已撤销不可恢复",
        contract: Contract {
            summary: "撤任一个管理负责人",
            request: Some(ContractBody::json(
                "RevokeManagerRequest",
                crate::openapi::schema_of::<crate::management_api::RevokeManagerRequest>,
            )),
            query: &[],
            responses: &[
                ContractResponse::new(
                    200,
                    "撤任后的委任：状态 revoked、版本与头指针已推进",
                    Some(ContractBody::json(
                        "ManagementAppointmentView",
                        crate::openapi::schema_of::<crate::management_api::ManagementAppointmentView>,
                    )),
                ),
                ContractResponse::new(403, "调用者对该作用域没有 ManageScope", None),
                ContractResponse::new(409, "期望版本不符，或委任已撤销", None),
                ContractResponse::new(422, "时间不是规范形式", None),
            ],
            status: crate::http_router::Implementation::Served,
        },
        handler: revoke_manager,
    },
    Route {
        method: Method::Get,
        pattern: "/api/v1/projects/{id}/management-appointments",
        auth: Auth::Bearer(DENIED_CODE),
        note: "会话密钥 + 会话主体；只读作用域历史与当前头指针。需要该作用域 ManageScope；               无管理权与不存在同答 404。`scope` 缺省为 project:<id>，专项用 issue:<project>/<root>",
        contract: Contract {
            summary: "读取一个作用域的负责人委任历史",
            request: None,
            query: &[QueryParam {
                name: "scope",
                description: "可选：project:<id> 或 issue:<project>/<root>；缺省 project:<路径 id>",
                required: false,
            }],
            responses: &[ContractResponse::new(
                200,
                "当前头指针与按 epoch 升序的委任历史",
                Some(ContractBody::json(
                    "ManagementScopeView",
                    crate::openapi::schema_of::<crate::management_api::ManagementScopeView>,
                )),
            )],
            status: crate::http_router::Implementation::Served,
        },
        handler: read_management_appointments,
    },
    Route {
        method: Method::Post,
        pattern: "/api/v1/file-channels",
        auth: Auth::Bearer(DENIED_CODE),
        note: "会话密钥 + 会话主体；经 file_upload_channel 判项目成员与 ManageScope。\
               路径只在 register 时接受，宿主现场采集目录身份（volume/file），不靠路径字符串；\
               revoke 只按渠道 id 停用，带 path 直接 422。未装配写端口回 BOD_API_DENIED",
        contract: Contract {
            summary: "登记或撤销本地文件上传渠道",
            request: Some(ContractBody::json(
                "FileChannelRequest",
                crate::openapi::schema_of::<FileChannelRequest>,
            )),
            query: &[],
            responses: &[
                ContractResponse::new(
                    200,
                    "登记/撤销结果；replay 表示重复登记同目录，revoked 表示重复撤销",
                    Some(ContractBody::json(
                        "FileChannelResponse",
                        crate::openapi::schema_of::<FileChannelResponse>,
                    )),
                ),
                ContractResponse::new(403, "调用者不是项目成员或缺 ManageScope", None),
                ContractResponse::new(409, "同一目录已被另一渠道占用，或渠道已撤销", None),
                ContractResponse::new(
                    422,
                    "项目/渠道为空，或 register 缺路径、revoke 带路径",
                    None,
                ),
            ],
            status: crate::http_router::Implementation::Served,
        },
        handler: apply_file_channel,
    },
    Route {
        method: Method::Post,
        pattern: "/api/v1/tier-decisions",
        auth: Auth::Bearer(DENIED_CODE),
        note: "会话密钥 + 会话主体；判一次计算档位并在同一事务里写 work_package_tiers。\
               公司/主体由宿主装配时定，命令不接受自报；判定用当前权威档位，\
               显式 --current 只用于演练/纠正。被拒时回 409/422 与完整说明",
        contract: Contract {
            summary: "判定计算档位并按结论写入",
            request: Some(ContractBody::json(
                "TierCommand",
                crate::openapi::schema_of::<crate::tier_command::TierCommand>,
            )),
            query: &[],
            responses: &[
                ContractResponse::new(
                    200,
                    "判定结果：转换、处置、档位、依据、退出边界与写入行；dry-run/待决不写库",
                    Some(ContractBody::json(
                        "TierDecisionReport",
                        crate::openapi::schema_of::<crate::tier_command::TierDecisionReport>,
                    )),
                ),
                ContractResponse::new(
                    409,
                    "写档位被库层拒绝（稳定码与说明在响应体）",
                    Some(ContractBody::json(
                        "TierErrorResponse",
                        crate::openapi::schema_of::<crate::tier_command::TierErrorResponse>,
                    )),
                ),
                ContractResponse::new(
                    422,
                    "触发事实/档位/授权轴/恢复条件不合法（稳定码与说明在响应体）",
                    Some(ContractBody::json(
                        "TierErrorResponse",
                        crate::openapi::schema_of::<crate::tier_command::TierErrorResponse>,
                    )),
                ),
            ],
            status: crate::http_router::Implementation::Served,
        },
        handler: decide_tier,
    },
    Route {
        method: Method::Post,
        pattern: "/api/v1/coordination/regroup",
        auth: Auth::Bearer(DENIED_CODE),
        note: "会话密钥 + 会话主体；装配/研判/规划只读，提交在同一次写事务里落新一代。\
               公司/主体由宿主装配时定，命令不接受自报；缺口/预算/触发值域由宿主解析拒绝",
        contract: Contract {
            summary: "协调改组：装配、研判、规划并按结论提交",
            request: Some(ContractBody::json(
                "RegroupCommand",
                crate::openapi::schema_of::<crate::coordination_command::RegroupCommand>,
            )),
            query: &[],
            responses: &[
                ContractResponse::new(
                    200,
                    "运行记录与结论：分支、接线、缺口、重验范围、依据、候选、提交结果与前后代次",
                    Some(ContractBody::json(
                        "RegroupReport",
                        crate::openapi::schema_of::<crate::coordination_command::RegroupReport>,
                    )),
                ),
                ContractResponse::new(
                    409,
                    "提交被库层拒绝（稳定码与说明在响应体）",
                    Some(ContractBody::json(
                        "RegroupErrorResponse",
                        crate::openapi::schema_of::<
                            crate::coordination_command::RegroupErrorResponse,
                        >,
                    )),
                ),
                ContractResponse::new(
                    422,
                    "命令/缺口/预算/触发不合法（稳定码与说明在响应体）",
                    Some(ContractBody::json(
                        "RegroupErrorResponse",
                        crate::openapi::schema_of::<
                            crate::coordination_command::RegroupErrorResponse,
                        >,
                    )),
                ),
                ContractResponse::new(
                    503,
                    "装配或候选事实读不出来（稳定码与说明在响应体）",
                    Some(ContractBody::json(
                        "RegroupErrorResponse",
                        crate::openapi::schema_of::<
                            crate::coordination_command::RegroupErrorResponse,
                        >,
                    )),
                ),
            ],
            status: crate::http_router::Implementation::Served,
        },
        handler: regroup_command,
    },
    Route {
        method: Method::Post,
        pattern: "/api/v1/subject-credentials",
        auth: Auth::LocalAdmin(DENIED_CODE),
        note: "只认宿主会话密钥（本机 OS 身份）；主体令牌不能自我签发。\
               明文凭据只在 200 响应里出现一次，列表与审计都不含它",
        contract: Contract {
            summary: "签发一条主体凭据",
            request: Some(ContractBody::json(
                "IssueCommand",
                crate::openapi::schema_of::<crate::subject_credential::IssueCommand>,
            )),
            query: &[],
            responses: &[
                ContractResponse::new(
                    200,
                    "凭据 id、主体与一次性明文；之后任何读路径都不再返回明文",
                    Some(ContractBody::json(
                        "IssuedCredential",
                        crate::openapi::schema_of::<crate::subject_credential::IssuedCredential>,
                    )),
                ),
                ContractResponse::new(
                    409,
                    "写库被拒绝（稳定码与说明在响应体）",
                    Some(ContractBody::json(
                        "CredentialErrorResponse",
                        crate::openapi::schema_of::<
                            crate::subject_credential::CredentialErrorResponse,
                        >,
                    )),
                ),
                ContractResponse::new(
                    422,
                    "主体为空、类型非 user/agent，或到期时间不合法",
                    Some(ContractBody::json(
                        "CredentialErrorResponse",
                        crate::openapi::schema_of::<
                            crate::subject_credential::CredentialErrorResponse,
                        >,
                    )),
                ),
            ],
            status: crate::http_router::Implementation::Served,
        },
        handler: issue_subject_credential,
    },
    Route {
        method: Method::Get,
        pattern: "/api/v1/subject-credentials",
        auth: Auth::LocalAdmin(DENIED_CODE),
        note: "只认宿主会话密钥；返回 id/主体/状态/到期，不含摘要与明文",
        contract: Contract {
            summary: "列出主体凭据",
            request: None,
            query: &[],
            responses: &[
                ContractResponse::new(
                    200,
                    "凭据视图列表；明文与摘要都不出现",
                    Some(ContractBody::json(
                        "CredentialListResponse",
                        crate::openapi::schema_of::<
                            crate::subject_credential::CredentialListResponse,
                        >,
                    )),
                ),
                ContractResponse::new(
                    503,
                    "凭据表读不出来（稳定码与说明在响应体）",
                    Some(ContractBody::json(
                        "CredentialErrorResponse",
                        crate::openapi::schema_of::<
                            crate::subject_credential::CredentialErrorResponse,
                        >,
                    )),
                ),
            ],
            status: crate::http_router::Implementation::Served,
        },
        handler: list_subject_credentials,
    },
    Route {
        method: Method::Post,
        pattern: "/api/v1/subject-credentials/revoke",
        auth: Auth::LocalAdmin(DENIED_CODE),
        note: "只认宿主会话密钥；撤销幂等（已撤销返回当前视图），旧令牌下一次请求即失效",
        contract: Contract {
            summary: "撤销一条主体凭据",
            request: Some(ContractBody::json(
                "RevokeCommand",
                crate::openapi::schema_of::<crate::subject_credential::RevokeCommand>,
            )),
            query: &[],
            responses: &[
                ContractResponse::new(
                    200,
                    "撤销后的凭据视图（不含明文）",
                    Some(ContractBody::json(
                        "CredentialView",
                        crate::openapi::schema_of::<crate::subject_credential::CredentialView>,
                    )),
                ),
                ContractResponse::new(
                    409,
                    "写库被拒绝（稳定码与说明在响应体）",
                    Some(ContractBody::json(
                        "CredentialErrorResponse",
                        crate::openapi::schema_of::<
                            crate::subject_credential::CredentialErrorResponse,
                        >,
                    )),
                ),
            ],
            status: crate::http_router::Implementation::Served,
        },
        handler: revoke_subject_credential,
    },
    Route {
        method: Method::Post,
        pattern: "/api/v1/sessions",
        auth: Auth::InHandler(DENIED_CODE),
        note: "请求头 Bearer 携带长期主体凭据；换成短期令牌。不接受查询串令牌",
        contract: Contract {
            summary: "用主体凭据换取短期会话令牌",
            request: None,
            query: &[],
            responses: &[ContractResponse::new(
                200,
                "短期令牌与到期时间；令牌只出现在响应体",
                Some(ContractBody::json(
                    "SessionResponse",
                    crate::openapi::schema_of::<crate::subject_credential::SessionResponse>,
                )),
            )],
            status: crate::http_router::Implementation::Served,
        },
        handler: mint_subject_session,
    },
    Route {
        method: Method::Post,
        pattern: "/api/v1/delivery-acceptance-receipts",
        auth: Auth::Bearer(DENIED_CODE),
        note: "会话密钥 + 会话主体；登记客户签收回执。绑定跟踪项/目标/制品修订/摘要/签署人，\
               经 access_record 判成员与目标粒度；不写内部接受、不改覆盖判定。\
               同键异载荷 409；制品与已登记事实不符 409；目标不存在/不可见 404",
        contract: Contract {
            summary: "登记一条客户签收回执",
            request: Some(ContractBody::json(
                "DeliveryAcceptanceReceiptRequest",
                crate::openapi::schema_of::<DeliveryAcceptanceReceiptRequest>,
            )),
            query: &[],
            responses: &[
                ContractResponse::new(
                    200,
                    "回执；replayed=true 表示同一幂等键的重复提交",
                    Some(ContractBody::json(
                        "DeliveryAcceptanceReceiptResponse",
                        crate::openapi::schema_of::<DeliveryAcceptanceReceiptResponse>,
                    )),
                ),
                ContractResponse::new(403, "缺项目成员或目标授权", None),
                ContractResponse::new(409, "同键异载荷或制品与已登记事实不符", None),
                ContractResponse::new(422, "字段缺失或签收时间不合法", None),
            ],
            status: crate::http_router::Implementation::Served,
        },
        handler: record_acceptance_receipt,
    },
    Route {
        method: Method::Post,
        pattern: "/api/v1/impact-edges",
        auth: Auth::Bearer(DENIED_CODE),
        note: "会话密钥 + 会话主体；登记一条显式依赖边。项目成员才可写；\
               方向固定 from 依赖 to；重复登记返回原记录，不改写",
        contract: Contract {
            summary: "登记一条显式依赖边",
            request: Some(ContractBody::json(
                "ImpactEdgeRequest",
                crate::openapi::schema_of::<crate::impact_edges::ImpactEdgeRequest>,
            )),
            query: &[],
            responses: &[ContractResponse::new(
                200,
                "依赖边；replayed=true 表示同一条边已登记",
                Some(ContractBody::json(
                    "ImpactEdgeResponse",
                    crate::openapi::schema_of::<crate::impact_edges::ImpactEdgeResponse>,
                )),
            )],
            status: crate::http_router::Implementation::Served,
        },
        handler: register_impact_edge,
    },
    Route {
        method: Method::Get,
        pattern: "/api/v1/workbench/impact-previews",
        auth: Auth::Bearer(DENIED_CODE),
        note: "会话密钥 + 会话主体；只读影响预览。按工作包修订与交付目标关联列出候选影响面；\
               没有依赖边时明确写范围可能不完整，不把未知说成不受影响；非项目成员 404",
        contract: Contract {
            summary: "读取一次变更影响预览",
            request: None,
            query: &[
                QueryParam {
                    name: "project_id",
                    required: true,
                    description: "项目 ID",
                },
                QueryParam {
                    name: "work_package_revision",
                    required: true,
                    description: "发生变更的工作包修订 ID",
                },
                QueryParam {
                    name: "compare_to",
                    required: false,
                    description: "可选：比较的旧工作包修订 ID；只比较修订标识",
                },
            ],
            responses: &[ContractResponse::new(
                200,
                "候选影响面、待复核目标与未知项",
                Some(ContractBody::json(
                    "ImpactPreviewView",
                    crate::openapi::schema_of::<crate::impact_preview::ImpactPreviewView>,
                )),
            )],
            status: crate::http_router::Implementation::Served,
        },
        handler: impact_preview,
    },
    Route {
        method: Method::Post,
        pattern: "/api/v1/delivery-attachments",
        auth: Auth::Bearer(DENIED_CODE),
        note: "会话密钥 + 会话主体；登记附件。宿主先把字节写入 CAS，再登记材料、目标引用与 \
               幂等回执；经 access_record 判成员与目标粒度。CAS 未装配/失败 503 且零业务写入，\
               超限 413，同键异载荷 409，目标不存在/不可见 404",
        contract: Contract {
            summary: "登记一个附件引用",
            request: Some(ContractBody::json(
                "DeliveryAttachmentRequest",
                crate::openapi::schema_of::<DeliveryAttachmentRequest>,
            )),
            query: &[],
            responses: &[
                ContractResponse::new(
                    200,
                    "附件元数据；replayed=true 表示同一幂等键的重复提交",
                    Some(ContractBody::json(
                        "DeliveryAttachmentResponse",
                        crate::openapi::schema_of::<DeliveryAttachmentResponse>,
                    )),
                ),
                ContractResponse::new(403, "缺项目成员或目标授权", None),
                ContractResponse::new(409, "同键异载荷", None),
                ContractResponse::new(413, "附件超过 8 MiB 上限", None),
                ContractResponse::new(422, "字段缺失或十六进制载荷不合法", None),
                ContractResponse::new(503, "宿主未装配 CAS 或 CAS 写入失败", None),
            ],
            status: crate::http_router::Implementation::Served,
        },
        handler: register_attachment,
    },
    Route {
        method: Method::Post,
        pattern: "/api/v1/repository-commands",
        auth: Auth::Bearer(DENIED_CODE),
        note: "会话密钥 + 会话主体；执行 17 个 repository 操作。宿主采集仓库观察、拥有 CAS、\
               按 operation 校验必填字段；CLI 不打开可写业务库。未知 operation/缺字段 422，\
               业务拒绝 409，CAS 未装配 503",
        contract: Contract {
            summary: "执行一次 repository 命令（登记/撤销/队列/检查/绑定/计划）",
            request: Some(ContractBody::json(
                "RepositoryCommandRequest",
                crate::openapi::schema_of::<crate::repository_host::RepositoryCommandRequest>,
            )),
            query: &[],
            responses: &[
                ContractResponse::new(
                    200,
                    "原文本或 JSON 输出，装在 `output` 字段里",
                    Some(ContractBody::json(
                        "RepositoryCommandResponse",
                        crate::openapi::schema_of::<
                            crate::repository_host::RepositoryCommandResponse,
                        >,
                    )),
                ),
                ContractResponse::new(
                    409,
                    "业务拒绝（稳定码与说明在响应体）",
                    Some(ContractBody::json(
                        "RepositoryCommandErrorResponse",
                        crate::openapi::schema_of::<
                            crate::repository_host::RepositoryCommandErrorResponse,
                        >,
                    )),
                ),
                ContractResponse::new(
                    422,
                    "未知 operation 或缺少字段（稳定码与说明在响应体）",
                    Some(ContractBody::json(
                        "RepositoryCommandErrorResponse",
                        crate::openapi::schema_of::<
                            crate::repository_host::RepositoryCommandErrorResponse,
                        >,
                    )),
                ),
                ContractResponse::new(
                    503,
                    "CAS 或写端口不可用（稳定码与说明在响应体）",
                    Some(ContractBody::json(
                        "RepositoryCommandErrorResponse",
                        crate::openapi::schema_of::<
                            crate::repository_host::RepositoryCommandErrorResponse,
                        >,
                    )),
                ),
            ],
            status: crate::http_router::Implementation::Served,
        },
        handler: repository_command,
    },
];

/// 产品接口的路由表只读视图。分发层用它处理 `/api/v1` 前缀的请求。
pub fn routes() -> &'static [Route<HostServer>] {
    ROUTES
}

// ---------------------------------------------------------------------------
// 允许动作 ↔ 路由
// ---------------------------------------------------------------------------

/// `GET /delivery-tracking/{id}` 的 `allowed_actions` 里可能出现的动作码。
///
/// 一个动作「能不能做」由三件事同时决定，缺一不列：
/// 在这个**调用面**上有入口（`available_on`）、需求已登记（`action_requirement`）、
/// 当事人满足需求（`authorization::requirement_met`）。
/// 之前只看「路由是否 served」，于是 `allowed_actions` 恒为空而契约还写着「允许动作」——
/// 字段与承诺不符。三件事分开记，是为了让「视图说能做」和「这个主体真能做」不能分家。
pub const ACTION_LINK_SOURCE: &str = "link-source";
pub const ACTION_DRAFT: &str = "draft";
/// 发送有对外后果，需要发布操作人授权；读模型看见可发草稿之后才进入候选。
pub const ACTION_SEND: &str = "send";
pub const ACTION_OBSERVE: &str = "observe";
/// 核对目标的当前事实（开关状态 / 受影响人群）。
///
/// 与 `link-source`、`draft` 同级：它不改对外承诺，只是把现场已经成立的事实
/// 记进库里；因此要会员身份，不要批准权或发布权。
pub const ACTION_TARGET_FACTS: &str = "target-facts";
pub const ACTION_CORRECT: &str = "correct";

/// 调用面。同一个动作码在两个面上能不能做是不同的：HTTP 看路由是否 `served`，
/// CLI 看有没有对应子命令。合成一个布尔，就等于把两者都说成「已支持」。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ActionSurface {
    Http,
    Cli,
}

/// CLI 入口表：动作码 → 承载它的子命令。
///
/// 第一条条目随 `bod tracking import` 落地（P8 7.5.3），7.5.3.2 起指向真正承载
/// `link-source` 的子命令 `bod tracking link`。加条目要同时满足两件事，
/// 否则视图会宣称一个跑不起来的动作：
///
/// 1. 子命令真的存在且真的写库（`bod` crate 的用例
///    `the_command_named_in_the_entry_table_actually_exists` 拿 `--help` 对照这张表）；
/// 2. 读命令装配了主体事实（`store.stage_facts`），否则 `select_allowed` 拿不到事实、
///    一律不列——那会表现成「命令能跑但永远说没权限」。
///
/// 表里写子命令全文而不只写名字：将来出现 `bod tracking import --dry-run` 这类
/// 只在特定形态下可用的入口时，「有这个码」与「这个码在哪个命令上」不能含糊。
///
/// **`bod tracking import` 不登记动作码**（7.5.3.2 纠正）。`allowed_actions` 回答的是
/// 「对这条**已有**跟踪项能做什么」，而 import 是创建跟踪项的入口——它甚至可能在
/// 一条跟踪项都还没有的时候跑。上一轮为了让 CLI 面非空把它登记成 `link-source`，
/// 那是权宜：视图说「你能 link」而命令在 import，两边指的都不是同一件事。
/// 有真实 CLI 入口的动作码。草稿保存不外发，与 `link` 一样有操作者能跑的命令；
/// `send` 要求 Release，且只在读模型看见可发草稿时进入候选。
pub const CLI_ENTRIES: &[(&str, &str)] = &[
    (ACTION_LINK_SOURCE, "bod tracking link"),
    (ACTION_DRAFT, "bod tracking draft"),
    (ACTION_SEND, "bod tracking send"),
];

/// 该调用面上真有入口的动作码。
pub fn available_on(surface: ActionSurface) -> Vec<&'static str> {
    match surface {
        ActionSurface::Http => ACTIONS
            .iter()
            .filter(|(code, _, _)| is_served_action(code) == Some(true))
            .map(|(code, _, _)| *code)
            .collect(),
        ActionSurface::Cli => CLI_ENTRIES.iter().map(|(code, _)| *code).collect(),
    }
}

/// 动作码需要什么权限。**没登记的动作码永远不列**（fail-closed）：
/// 漏登记的表现是「少显示一个动作」，而不是「对所有人都放行」。
pub fn action_requirement(code: &str) -> Option<crate::authorization::StageRequirement> {
    use crate::authorization::StageRequirement;
    match code {
        // 关联来源与起草都是项目成员的日常职责：都不产生对外后果（起草不外发），
        // 因此不需要批准权或发布权。`send` 有对外后果，已单独给 Release，
        // 绝不沿用这一条。
        ACTION_LINK_SOURCE | ACTION_DRAFT | ACTION_TARGET_FACTS => {
            Some(StageRequirement::Membership)
        }
        // 有对外后果：发布操作人名单，跨段不派生，也不接受项目成员身份顶替。
        ACTION_SEND => Some(StageRequirement::Release),
        _ => None,
    }
}

/// 允许动作的选择：候选 ∩ 该面有入口 ∩ 需求已登记 ∩ 当事人满足需求。
///
/// `entries` 由调用方传入（生产路径传 `available_on(surface)`，用例传构造的切片），
/// 这样「入口」这件事只有一个实现，而规则本身可以脱离路由表被测试。
pub fn select_allowed(
    candidates: &[&'static str],
    entries: &[&'static str],
    facts: &crate::authorization::StageFacts,
    actor: &crate::authorization::Principal,
    project: Option<&crate::domain::DomainId>,
) -> Vec<&'static str> {
    candidates
        .iter()
        .copied()
        .filter(|code| entries.contains(code))
        .filter(|code| {
            action_requirement(code).is_some_and(|requirement| {
                crate::authorization::requirement_met(facts, actor, requirement, project)
            })
        })
        .collect()
}

/// 动作码 → 承载它的路由。`send` 已接线：路由 `served`，候选仍由读模型的
/// 草稿可见性决定，无草稿时不列。
const ACTIONS: &[(&str, Method, &str)] = &[
    (
        ACTION_LINK_SOURCE,
        Method::Post,
        "/api/v1/delivery-tracking/{id}/links",
    ),
    (
        ACTION_DRAFT,
        Method::Post,
        "/api/v1/feedback-receipts/{id}/drafts",
    ),
    (
        ACTION_SEND,
        Method::Post,
        "/api/v1/feedback-receipts/{id}/drafts/{draft_id}/send",
    ),
    (
        ACTION_TARGET_FACTS,
        Method::Post,
        "/api/v1/delivery-tracking/{id}/target-facts",
    ),
];

/// 待决可采取动作 ↔ 路由。观察与更正已 served，但不进跟踪项 `ACTIONS`
/// （那张表回答的是「对这条跟踪项能做什么」，observe/correct 另有入口）。
const DECISION_ACTIONS: &[(&str, Method, &str)] = &[
    (
        ACTION_LINK_SOURCE,
        Method::Post,
        "/api/v1/delivery-tracking/{id}/links",
    ),
    (
        ACTION_DRAFT,
        Method::Post,
        "/api/v1/feedback-receipts/{id}/drafts",
    ),
    (
        ACTION_SEND,
        Method::Post,
        "/api/v1/feedback-receipts/{id}/drafts/{draft_id}/send",
    ),
    (
        ACTION_OBSERVE,
        Method::Post,
        "/api/v1/delivery-observations",
    ),
    (
        ACTION_CORRECT,
        Method::Post,
        "/api/v1/delivery-tracking/{id}/corrections",
    ),
];

/// 待决动作是否已有 served 入口。未登记或仍 planned 都不列。
pub fn is_served_decision_action(code: &str) -> bool {
    let Some((_, method, pattern)) = DECISION_ACTIONS.iter().find(|(name, _, _)| *name == code)
    else {
        return false;
    };
    ROUTES.iter().any(|route| {
        route.method == *method
            && route.pattern == *pattern
            && matches!(
                route.contract.status,
                crate::http_router::Implementation::Served
            )
    })
}

/// 该动作码是否已有实现（`x-bod-status=served`）。
///
/// `None` 表示动作码没有登记路由——拼错的码不该被当成「不允许」而静默通过，
/// 调用方（与测试）应当把它当错误处理。
pub fn is_served_action(code: &str) -> Option<bool> {
    let (_, method, pattern) = ACTIONS.iter().find(|(name, _, _)| *name == code)?;
    let served = ROUTES.iter().any(|route| {
        route.method == *method
            && route.pattern == *pattern
            && matches!(
                route.contract.status,
                crate::http_router::Implementation::Served
            )
    });
    Some(served)
}

// ---------------------------------------------------------------------------
// 共用值对象
// ---------------------------------------------------------------------------

/// 客户目标：客户 × 环境 ×（可选）部署单元。
///
/// 没有 `company_id`：Company 由主体解析得出，不由请求体声明——请求体声明归属
/// 等于允许调用者指定别人的公司。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct TargetRef {
    /// 客户标识。同名环境分属不同客户时靠它区分。
    pub customer_id: String,
    /// 目标环境标识（客户侧命名，不要求全局唯一）。
    pub environment: String,
    /// 部署单元/客户组；缺省表示整个环境。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub deployment_unit: Option<String>,
}

/// 外部来源引用，对应来源身份五元组中「连接实例 + 对象类型 + 稳定对象 ID」三项。
///
/// Company 与 Project 不在结构里：前者由主体解析，后者由请求顶层 `project_id` 给出。
/// `object_id` 缺省即**候选**——只有 URL 或纯文本时不能成为身份，须负责人确认。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct SourceRef {
    /// 连接实例引用。凭据只存在连接实例里，请求体**不得**携带令牌。
    pub connection_id: String,
    /// 来源对象类型：`pull_request` / `commit` / `build` / `label` / `manual`。
    pub object_type: String,
    /// 提供方稳定对象 ID（如 PR 的内部 ID 而非编号）。缺省表示进入候选。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub object_id: Option<String>,
    /// 人类可读地址。仅用于候选展示与人工确认，**不参与身份判定**。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub url: Option<String>,
    /// 内容摘要。可变标签每次解析都记录当次摘要，不覆盖前一次。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub digest: Option<String>,
    /// 原始观察时间（RFC 3339）。这是来源修订的时间，不是入库时间。
    pub observed_at: String,
}

/// 制品引用。只有摘要、没有修订时也能登记——但覆盖结论会因此停在待补证。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct ArtifactRef {
    /// 制品修订 ID（`artifact_revisions.revision_id`）。缺省表示尚未建立修订。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub artifact_revision: Option<String>,
    /// 制品内容摘要；与修订同时给出时必须一致。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub digest: Option<String>,
}

/// 覆盖结论。取值与 `coverage_receipt::CoverageVerdict` 一一对应——
/// 这里只做线上表示，不做第二套判定。
///
/// 三个取值的含义：`covered` 部署已观察 + 验证通过 + 开关就绪；
/// `pending-verification` 已提供但缺部署观察或验证结论；
/// `pending-install` 缺安装回执（离线安装、人群未知）。
///
/// 另两值 `stale` / `unknown` 不是新的覆盖判定，而是**对外新鲜度**：
/// 委任到期、预算耗尽或观测中断时，上次成立的结论只能算陈旧；主体被撤权时连
/// 「是谁的结论」都不可信，算未知。两者都不携带旧结论的 `evidence_revision`，
/// 防止客户端拿它当当前依据。
///
/// 变体上不写注释：`schemars` 会把「带注释的变体」编译成 `oneOf` + `const`，
/// 客户端生成器便得到 union 而不是 enum。说明统一写在类型注释里，
/// schema 保持为朴素字符串枚举（ADR-0004 的撤销条件因此仍然不成立）。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "kebab-case")]
pub enum CoverageVerdictCode {
    Covered,
    PendingVerification,
    PendingInstall,
    Stale,
    Unknown,
}

/// 单个目标上的覆盖状态。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct TargetCoverage {
    pub target: TargetRef,
    pub verdict: CoverageVerdictCode,
    /// 不能给结论时的原因。`covered` 时不出现——给成功补一句原因会让人以为有条件。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reason: Option<String>,
    /// 该结论所依据的证据修订；缺省表示尚无证据。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub evidence_revision: Option<String>,
    /// 该证据的观察时间（RFC 3339）。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub observed_at: Option<String>,
}

/// 附件登记请求。字节用十六进制传输；宿主先写 CAS，再登记材料与目标引用。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct DeliveryAttachmentRequest {
    pub tracking_id: String,
    pub target: TargetRef,
    pub file_name: String,
    pub content_type: String,
    pub content_hex: String,
    pub idempotency_key: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub correlation_id: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct DeliveryAttachmentResponse {
    pub attachment: crate::delivery_attachment::AttachmentView,
    pub replayed: bool,
}

/// 客户签收回执入站请求。与观察分开：它绑定签署人、时间、制品修订与摘要。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct DeliveryAcceptanceReceiptRequest {
    pub tracking_id: String,
    pub target: TargetRef,
    pub artifact_revision: String,
    pub digest: String,
    pub accepted_at: String,
    pub signer: String,
    #[serde(default)]
    pub signer_role: String,
    #[serde(default)]
    pub note: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub correlation_id: Option<String>,
    pub idempotency_key: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct DeliveryAcceptanceReceiptResponse {
    pub receipt: crate::delivery_acceptance::AcceptanceReceiptView,
    pub replayed: bool,
}

/// 一条证据的时间戳与来源。GET 用它说明「结论是按哪一版证据得出的」。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct EvidenceStamp {
    pub revision: String,
    /// 来源类别：`connector` / `manual` / `internal`。
    ///
    /// 对只能按目标读的客户协作者，这一格是 `restricted`：类别本身就指向「有个外部
    /// 连接实例在给这条供货」，属于来源信息，不是结论。`revision` 照旧给——结论要靠
    /// 它对上证据，少给它就等于让人无法核对。
    pub source: String,
    /// 内容语义（执行端报告/测试结果/客户环境观测/客户签收）；`None` = 未分类。
    /// 与 `source` 并列，不从渠道推断。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub content_kind: Option<crate::delivery_tracking::ContentKind>,
    /// 该证据的观察时间（RFC 3339）。受限时为空串：时间能被拿来反推是哪次外部动作。
    pub observed_at: String,
    /// 来源与时间是否被披露策略裁掉了。
    ///
    /// 不加这一格的话，前端看到空串只能写「未知」——而「不知道」与「被挡住」是两件事，
    /// 前者可能只是数据没采到，后者是可以去要权限的。
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub restricted: bool,
}

/// 受限证据的 `source` 取值。与三个真实类别同形，客户端按值判断，不按「有没有」猜。
pub const RESTRICTED_EVIDENCE_SOURCE: &str = "restricted";

// ---------------------------------------------------------------------------
// POST /api/v1/delivery-tracking/imports
// ---------------------------------------------------------------------------

/// 外部导入请求。五项输入与规格 §11 接口表逐项对应。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct DeliveryImportRequest {
    pub project_id: String,
    pub source: SourceRef,
    /// 本次导入覆盖的客户目标。至少一项：没有目标的导入无法回答「对谁交付了什么」。
    pub targets: Vec<TargetRef>,
    /// 验收条件（规则修订或人可读条款）。空串表示尚未提供，覆盖结论必然停在待核实。
    pub acceptance: String,
    /// 命令幂等键。同键不同载荷回 409；与来源身份是两个概念，见 design D2。
    pub idempotency_key: String,
    /// 来源定位串覆盖。缺省由 `source` 的身份字段派生。
    ///
    /// 命令行只有一个 `--locator` 字符串，它可能不是 URL、也不是提供方对象 ID；
    /// 派生不出来就只剩「猜一个」和「拒绝」两条路，都不该由调用方承担。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub locator: Option<String>,
    /// 人可读标题。缺省取定位：空标题会在列表里留一行空白，编个名字又比定位难核对。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub title: Option<String>,
    /// 负责人的主体 ID。缺省取调用主体——导入的人先兜着，之后再改。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub owner_id: Option<String>,
    /// 调用方的关联 ID；缺省由宿主生成。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub correlation_id: Option<String>,
    /// 判定时刻（审计用）；缺省取宿主当前时刻。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub decided_at: Option<String>,
}

/// 导入结果。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct DeliveryImportResponse {
    /// 稳定跟踪 ID。重复导入同一来源时返回同一个 ID。
    ///
    /// 只有定位、进了候选时没有跟踪项，为空串——不用一个占位 ID 冒充「已可跟踪」。
    pub tracking_id: String,
    /// `true` 表示本次新建；`false` 表示幂等重放或来源已登记。
    pub created: bool,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub targets: Vec<TargetCoverage>,
    /// 本次新建的目标 ID。重放时返回首次执行建的那些。
    ///
    /// 与上面的 `targets`（当前视图）分开：视图里可能还有早先就建好的行，
    /// 而这里回答的是「这条命令当时建了什么」——调用方重试时靠它判断有没有重复建。
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub created_targets: Vec<String>,
    /// 缺口码（稳定字符串，不随语言变化）。
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub gaps: Vec<String>,
    /// 来源 ID；只有定位、进了候选时缺省。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub source_id: Option<String>,
    /// 这次导入登记的来源修订 ID（`dsr-…`）。命令没带摘要时不出现。
    ///
    /// 观察端点的 `source_revision` 收的是修订 ID，不是摘要；回传这一格，
    /// 调用方（含命令行）不必回库翻。与 `import-git` 回执同形。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub source_revision_id: Option<String>,
    /// 候选 ID；只在「只有定位、没有身份」时出现。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub candidate_id: Option<String>,
    /// 本次是否新建了跟踪项（重放也算 `true`：当时确实建了）。
    ///
    /// 与 `created` 分开：`created` 是「本次这条请求产生了新东西」，这个是
    /// 「跟踪项是不是这次导入的产物」。两者在重放时给出相反答案，而操作者两种都要知道。
    pub created_tracking: bool,
    pub created_source: bool,
    pub created_candidate: bool,
    /// `true` 表示同一条命令的重放（幂等键命中）。
    #[serde(default)]
    pub replayed: bool,
}

// ---------------------------------------------------------------------------
// POST /api/v1/delivery-tracking/{id}/links
// ---------------------------------------------------------------------------

/// 追加关联请求。
///
/// `source` / `source_id` / `work_package_revision` **恰好给一个**。不用 `oneOf` 表达：
/// OAS 外层由本仓维护，多态请求体会让客户端生成器与校验器分叉（ADR-0004）。
/// 该约束由实现校验并在 422 里说明，不在 schema 里假装已经表达。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct DeliveryLinkRequest {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub source: Option<SourceRef>,
    /// 已登记来源的 ID，直指一条来源。
    ///
    /// 与 `source` 分开：`source` 是「按身份字段重新派生来源 ID」，只适合手上只有
    /// 连接、对象类型、提供方对象 ID 的调用方；命令行手上只有一个来源 ID（`bod sources`
    /// 打出来的那一个），拿它去凑四个身份字段只能靠猜。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub source_id: Option<String>,
    /// 后来补入的内部工作包修订；只追加关联，不建 Attempt。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub work_package_revision: Option<String>,
    pub targets: Vec<TargetRef>,
    /// 期望的跟踪项版本；不一致回 409 并带当前版本。
    pub expected_version: u64,
    pub idempotency_key: String,
    /// 调用方的关联 ID；缺省由宿主生成。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub correlation_id: Option<String>,
    /// 判定时刻（审计用）；缺省取宿主当前时刻。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub decided_at: Option<String>,
}

/// 追加结果。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct DeliveryLinkResponse {
    pub tracking_id: String,
    pub link_id: String,
    /// `false` 表示关系已存在（重复提交），本次没有新增。
    pub appended: bool,
    /// 追加后的跟踪项版本。
    pub version: u64,
    /// 本次新建的目标 ID。
    ///
    /// 早期版本把它留在了契约外，理由是「`appended` 已经说明了有没有写」。
    /// 那是错的：`appended=true` 时目标可能全是命中已有的，而「这条命令当时建了哪个
    /// 客户」恰恰是操作者要核对的东西——让他再去读一次，读到的就是另一个时刻了。
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub created_targets: Vec<String>,
    /// `true` 表示同一条命令的重放（幂等键命中），本次没有第二次写入。
    ///
    /// 与 `appended=false` 不是一回事：全新提交但关系已在也会 `appended=false`。
    /// 两种都「没写」，但一种是别人先写了，一种是你自己刚写过——补救动作不同。
    #[serde(default)]
    pub replayed: bool,
}

// ---------------------------------------------------------------------------
// POST /api/v1/delivery-tracking/{id}/target-facts
// ---------------------------------------------------------------------------

/// 现场核对请求：把目标的两项**当前事实**写成给定值。
///
/// 两项都没有缺省值，缺一项就 422。这不是「严格」：只给一项时另一项会被写进默认值
/// （`unknown` / `0`），而覆盖判定读的正是这两列——那等于调用方顺手把「不知道」
/// 写成了事实。
///
/// 这条命令**核对现状，不建目标**：目标不存在就 404。要通过核对顺手建一个客户目标，
/// 会把一次笔误变成一条对外承诺（与「观察不建目标」同一条理由）。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct DeliveryTargetFactsRequest {
    /// 目标定位（客户 × 环境 × 部署单元）。必须指向已存在的目标。
    pub target: TargetRef,
    /// 功能开关状态：`synced` / `not-synced` / `unknown`。
    pub switch_state: String,
    /// 受影响人群是否已知。`false` 是「还不知道」，不是「没有人受影响」。
    pub population_known: bool,
    /// 核对依据（可空）。为空不拒绝：这两项本身就是可观察的现场状态，
    /// 不像人工补证那样需要一段叙述才构成证据；但给了就留档。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub note: Option<String>,
    pub idempotency_key: String,
    /// 调用方的关联 ID；缺省由宿主生成。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub correlation_id: Option<String>,
    /// 判定时刻（审计用）；缺省取宿主当前时刻。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub decided_at: Option<String>,
}

/// 核对结果。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct DeliveryTargetFactsResponse {
    pub target_id: String,
    /// 核对之后目标行上的开关状态。
    pub switch_state: String,
    /// 核对之后目标行上的人群已知标记。
    pub population_known: bool,
    /// 本次核对时刻（毫秒）。它记「最近一次核对」，不是「最近一次变更」。
    pub updated_at_ms: i64,
    /// 值是否真的变了。`false` 表示这次核对与现状一致，业务行未被改动。
    pub changed: bool,
    /// `true` 表示同一条命令的重放（幂等键命中），本次没有第二次写入。
    #[serde(default)]
    pub replayed: bool,
}

// ---------------------------------------------------------------------------
// POST /api/v1/delivery-tracking/{id}/signoffs（V16-T5 / 1.8 ①）
// ---------------------------------------------------------------------------

/// 设备签署入站请求（移动 Web 补证签收）。
///
/// `artifact_digest` 与 `revision` 是**设备看到的**那一版，不是宿主的判定输入：
/// 宿主拿此刻目标的制品事实与跟踪项当前修订去比对，对不上就拒。让调用方直接声明
/// 「我签的是当前版」，等于把验签交给签名的人。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct DeliverySignoffRequest {
    /// 目标定位（客户 × 环境 × 部署单元）。必须指向当前主体可见的目标。
    pub target: TargetRef,
    /// 设备标识。**自报值**：本仓没有配对表，宿主无法证明「这台设备属于这个主体」。
    pub device_id: String,
    /// 密钥标识。同样是自报值：没有密钥注册表，撤权状态也只能由设备自己说。
    pub key_id: String,
    /// 签名时看到的成果摘要。
    pub artifact_digest: String,
    /// 签名时看到的跟踪项修订号。
    pub revision: u64,
    /// 回执标识。同一次签署只有一条回执；重复提交走重放判定，不产生第二条。
    pub receipt_id: String,
    /// 签署时刻（毫秒）。缺省取宿主当前时刻——离线签署应显式带上设备时间，
    /// 它与落库时刻的差是「离线了多久」的唯一线索。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub signed_at_ms: Option<i64>,
    /// 生物识别是否确认。取消即为不合格签名，不以「设备在场」代替。
    pub biometric_confirmed: bool,
    /// 设备自报的密钥撤权状态。宿主没有密钥注册表，这一格只作线索。
    pub key_revoked: bool,
}

/// 一次签署的落库结果。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct DeliverySignoffResponse {
    pub signoff_id: String,
    pub tracking_id: String,
    pub target_id: String,
    pub receipt_id: String,
    /// 落库的修订号：恒等于签署时的跟踪项修订（不接受调用方另填一个）。
    pub revision: u64,
    pub artifact_digest: String,
    pub device_id: String,
    /// 发起签署的会话主体：宿主验过的那一格。
    pub signed_by: String,
    /// 签署时刻（RFC 3339）。
    pub signed_at: String,
    /// `true` 表示命中同一条回执的重放，本次没有第二次写入。
    pub replayed: bool,
}

// ---------------------------------------------------------------------------
// GET /api/v1/delivery-tracking/{id}
// ---------------------------------------------------------------------------

/// 跟踪项读取视图。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct DeliveryTrackingView {
    pub tracking_id: String,
    pub project_id: String,
    /// 当前版本；调用方追加关联时应把它作为 `expected_version`。
    pub version: u64,
    /// 负责人。未指派时字段缺省——不用空串冒充「有人负责」。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub owner: Option<String>,
    pub targets: Vec<TargetCoverage>,
    pub evidence: Vec<EvidenceStamp>,
    pub gaps: Vec<String>,
    /// 允许动作的稳定码（如 `link-source`、`draft`、`send`）。
    /// 这是服务端判定结果的投影，客户端不得据此自行放宽。
    pub allowed_actions: Vec<String>,
}

// ---------------------------------------------------------------------------
// POST /api/v1/delivery-observations
// ---------------------------------------------------------------------------

/// 观察类别。回滚是**新的观察**，不是把部署观察改成失败。
///
/// `manual-evidence` 指授权实施人提交的补证（离线安装、现场核对）；
/// 与连接器证据冲突时两份都保留，并进待核实。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "kebab-case")]
pub enum ObservationKind {
    Deployment,
    Rollback,
    ManualEvidence,
}

/// 观察入站请求。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct DeliveryObservationRequest {
    /// CLI 直指跟踪项时给出。给了就**不按来源反查**：命令行上已经点名了跟踪项，
    /// 再去反查一次只会让「来源没登记」这种无关原因伪装成「找不到跟踪项」。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tracking_id: Option<String>,
    /// 来源身份反查所属项目。直指跟踪项时该字段只用于归属校验，不再参与反查。
    #[serde(default)]
    pub project_id: String,
    pub targets: Vec<TargetRef>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub artifact: Option<ArtifactRef>,
    /// 来源事件。`observed_at` 即本次观察时间；`source_sequence` 用于乱序重排。
    pub source: SourceRef,
    /// 来源内的单调序号，从 1 开始。重复序号回 409，不回 200。
    pub source_sequence: u64,
    pub kind: ObservationKind,
    /// 内容语义：这条证据证明了什么。缺省为未分类，不从 `source_kind` 推断。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub content_kind: Option<crate::delivery_tracking::ContentKind>,
    /// 来源类别覆盖。缺省按类别推导（部署/回滚是 `connector`，人工补证是 `manual`）。
    /// CLI 允许显式声明「这是人工观察」，因此需要一个显式入口。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub source_kind: Option<String>,
    /// 部署修订标识。与 `digest` 是两件事：这是「哪个版本」，那是「内容什么样」。
    /// 缺省时取制品修订；两者都没有就留空——空表示不主张「同一版本」，不是猜一个。
    #[serde(default)]
    pub revision: String,
    /// 显式来源定位串（CLI / 工作台直填）。
    ///
    /// 连接器事件用 `source` 的对象身份定位；命令行只有一个「来源引用」字符串，
    /// 它既不是 URL 也不是提供方对象 ID，所以单独给一个字段，而不是塞进
    /// `source.url` 或 `source.object_id`——塞进去会让库里的来源类别写着 `manual`
    /// 却带着一个 URL，或者在连接器路径上把定位串当成对象身份。
    /// 显式给出时优先于从 `source` 派生的定位串。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub source_ref: Option<String>,
    /// 显式来源修订 ID（CLI / 工作台直填），形如 `dsr-…`，**不是内容摘要**。
    /// 仅 `source_kind = connector` 时有意义，显式给出时优先于 `source.digest` /
    /// `source.object_id`。不给时按「该跟踪项的来源 + `source.digest`」回查
    /// （`source_revision_id_for_digest`）：摘要说明内容，不标识修订。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub source_revision: Option<String>,
    /// 委任（持续观察）ID。一次性补证不给。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub delegation_id: Option<String>,
    /// 调用方的关联 ID；缺省由宿主生成。同一次动作的拒绝与回执要靠它串成一条链。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub correlation_id: Option<String>,
    /// 判定时刻（审计用）；缺省取宿主当前时刻。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub decided_at: Option<String>,
    /// 观察正文或说明；人工补证必须写清授权范围与复验依据。
    pub note: String,
    pub idempotency_key: String,
}

/// 观察登记结果。
///
/// 前三个字段是连接器视角（改没改判定）；从 `target_id` 起是**写入回执**：这次到底
/// 记了哪一行、是不是重放、跟踪项版本是多少。CLI 直连时打印的就是后者，宿主化之后
/// 如果只回 `applied`，命令行就只能靠再读一次库去猜版本——那是另一个时刻的版本。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct DeliveryObservationResponse {
    pub observation_id: String,
    /// `false` 表示该序号已处理过（重复事件），本次没有改变任何结论。
    pub applied: bool,
    pub affected_targets: Vec<TargetCoverage>,
    /// 这次写入落在哪个目标行（`delivery_targets.target_id`）。
    pub target_id: String,
    /// 这次是否真的新增了一行观察。同一事实已存在时为 `false`。
    pub recorded: bool,
    /// 本次是否为幂等键重放。
    pub replayed: bool,
    /// 恒为 `false`：写入口不产生授权（§34.12 未实现）。
    pub authorized: bool,
    /// 写入后的跟踪项版本。观察不推进版本，所以它等于写入前的版本。
    pub version: u64,
    /// 回滚观察触发的自动更正（P8 6.2）；没有可追加的更正时缺省。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub correction_id: Option<String>,
}

// ---------------------------------------------------------------------------
// POST /api/v1/feedback-receipts/{id}/drafts
// ---------------------------------------------------------------------------

/// 草稿装配请求。保存**不产生任何出站副作用**。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct DraftCreateRequest {
    pub target: TargetRef,
    /// 答复用途（如 `fixed-notice`、`provided-notice`、`correction`）。
    pub purpose: String,
    /// 调用方以为所依据的证据修订。
    ///
    /// **不作数**：证据修订由存储层从当前决定性观察派生，派生值在响应里回传。
    /// 保留这个字段是为了让已发布的请求体不失效，也为了让「按哪一版证据写的」这个
    /// 主张留在请求里可查——但它不参与判定，调用方写什么都不改变派生结果。
    #[serde(default)]
    pub evidence_revision: String,
    /// 逐项引用的证据或回执引用。
    #[serde(default)]
    pub references: Vec<String>,
    /// 已知缺口；有缺口时草稿不得声称已修复。
    #[serde(default)]
    pub gaps: Vec<String>,
    /// 人工编辑的正文；空串表示按规则摘要装配（无模型路径）。
    #[serde(default)]
    pub text: String,
    /// 收件人。**字段缺省与显式空数组语义不同**，不能合并：
    ///
    /// - 没有这个字段：沿用连接器路径的既有行为，取目标客户 ID 作为收件人；
    /// - 显式给空数组：调用方在说「不通知任何人」——那不可审，由存储层以
    ///   `DRAFT_RECIPIENT_REQUIRED` 拒绝。命令行永远走这一条（没写 `--recipient`
    ///   就是空列表），否则「省略」会替人悄悄决定通知谁。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub recipients: Option<Vec<String>>,
    /// 命令幂等键。缺省按内容指纹派生，于是「同内容重复保存」自然落回同一份草稿。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub idempotency_key: Option<String>,
    /// 调用方的关联 ID；缺省由宿主生成。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub correlation_id: Option<String>,
    /// 判定时刻（审计用）；缺省取宿主当前时刻。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub decided_at: Option<String>,
}

/// 草稿状态。只有两种：可编辑与待重审。发送不是状态，是另一个操作。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "kebab-case")]
pub enum DraftStatus {
    Draft,
    PendingReview,
}

/// 草稿里的一条引用。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct DraftCitation {
    pub evidence_revision: String,
    /// 引用本身的定位（回执 ID、来源对象 ID、链接）。
    pub reference: String,
    pub observed_at: String,
}

/// 草稿装配结果。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct DraftResponse {
    pub draft_id: String,
    /// 草稿修订号。每次保存 +1，发送时必须回传已审的那一版。
    pub revision: u64,
    pub evidence_revision: String,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub citations: Vec<DraftCitation>,
    pub status: DraftStatus,
    pub created_at: String,
    pub tracking_id: String,
    /// 草稿落在哪个客户目标行。
    pub target_id: String,
    /// 跟踪项版本：草稿附着于跟踪项，但不推进它。
    pub version: u64,
    /// 按规则装配的摘要正文（无模型路径）。人工正文在请求里，不回传。
    #[serde(default)]
    pub summary: String,
    /// 本次是否真的存了一版；`false` 表示与已存那一版逐字段相同。
    #[serde(default)]
    pub recorded: bool,
    /// `true` 表示同一条命令的重放（幂等键命中）。
    #[serde(default)]
    pub replayed: bool,
    pub authored_by: String,
}

// ---------------------------------------------------------------------------
// POST /api/v1/feedback-receipts/{id}/drafts/{draft_id}/send
// ---------------------------------------------------------------------------

/// 发送意图请求。回传已审的文本修订与证据修订，两者任一过期即 409。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct DraftSendRequest {
    /// 已审的草稿修订号。
    pub text_revision: u64,
    /// 已审的证据修订；与当前证据不一致时不得发出。
    pub evidence_revision: String,
    /// 目标通道标识（连接实例或渠道账号引用），不是令牌。
    pub target_channel: String,
    pub idempotency_key: String,
    /// 调用方的关联 ID；缺省由宿主生成。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub correlation_id: Option<String>,
    /// 判定时刻（审计用）；缺省取宿主当前时刻。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub decided_at: Option<String>,
}

/// 渠道送达状态。
///
/// 只有一个取值是刻意的：受理成功只表示**意图已登记**。渠道是否送达要另查，
/// 把「已提交」写成 `delivered` 或把「回包丢失」写成 `failed` 都是臆断。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "kebab-case")]
pub enum DeliveryStatus {
    Unknown,
}

/// 发送受理结果。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct DraftSendResponse {
    /// 发送意图 ID（`outbox_deliveries` 侧的稳定键）。用它去对账，不要重发。
    pub send_intent_id: String,
    /// 恒为 `true`：走到这个响应就说明意图已登记。
    pub registered: bool,
    pub delivery_status: DeliveryStatus,
    pub draft_id: String,
    /// 已审的文本修订（回执原样返回，便于核对发的是哪一版）。
    pub text_revision: u64,
    pub evidence_revision: String,
    pub target_channel: String,
    /// 意图自身的状态（如 `accepted` / `blocked`）。
    #[serde(default)]
    pub status: String,
    /// `true` 表示同键重放，返回首次受理的结果。
    #[serde(default)]
    pub replayed: bool,
}

// ---------------------------------------------------------------------------
// POST /api/v1/delivery-send-intents/{id}/dispatch
// ---------------------------------------------------------------------------

/// 外调请求。意图 ID 在路径上；目的地目录只在渠道登记时绑定。
///
/// 没有 `path` / `bytes` / `digest`：正文由宿主按草稿写出，客户端不得把文件
/// 字节当作权威载荷。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct DispatchSendRequest {
    pub project_id: String,
    /// 已登记的本地文件渠道实例，不是令牌，也不是目录路径。
    pub channel_id: String,
    /// 审计语境：这次外发属于哪条链。缺省由宿主生成 `http-<ts>`。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub correlation_id: Option<String>,
    /// 审计语境：这次外调的判定时刻。缺省取宿主当前时刻。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub decided_at: Option<String>,
}

// ---------------------------------------------------------------------------
// POST /api/v1/file-channels
// ---------------------------------------------------------------------------

/// 登记/撤销本地文件渠道的动作。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "kebab-case")]
pub enum FileChannelOperation {
    Register,
    Revoke,
}

/// 渠道登记/撤销请求。`path` 只在 register 时有意义，revoke 带 `path` 直接拒绝。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct FileChannelRequest {
    pub operation: FileChannelOperation,
    pub project_id: String,
    /// 已登记或待登记的渠道实例标识。
    pub channel_id: String,
    /// 目的地目录。只在 register 时接受；宿主会现场采集目录身份。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub path: Option<String>,
    /// 调用方的关联 ID；缺省由宿主生成。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub correlation_id: Option<String>,
    /// 判定时刻（审计用）；缺省取宿主当前时刻。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub decided_at: Option<String>,
}

/// 渠道登记/撤销结果。`status` 是 `registered` / `revoked` / `replay`。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct FileChannelResponse {
    pub status: String,
    pub channel_id: String,
    pub correlation_id: String,
}

/// 外调成功后的渠道状态。与受理点的 `DeliveryStatus::Unknown` 分开：
/// 走到这份响应说明文件已经按回执写出（或重放已有回执）。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "kebab-case")]
pub enum DispatchDeliveryStatus {
    Confirmed,
}

/// 文件外调回执。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct DispatchSendResponse {
    pub send_intent_id: String,
    pub channel_id: String,
    pub dest_file: String,
    pub content_sha256: String,
    pub byte_count: u64,
    pub outbound_calls: u32,
    /// `true` 表示命中已有回执，本次没有第二次写出。
    pub replayed: bool,
    pub delivery_status: DispatchDeliveryStatus,
}

// ---------------------------------------------------------------------------
// POST /api/v1/delivery-tracking/{id}/corrections
// ---------------------------------------------------------------------------

/// 更正操作。撤回、替代与人工拒绝是三种不同的终止结局，不能合成一个「改一下」。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "kebab-case")]
pub enum CorrectionOperationCode {
    Withdraw,
    Supersede,
    Reject,
}

/// 覆盖范围。取值只有 `partial`：没有渠道登记表时任何下游列表都不能证明穷举。
///
/// 调用方**没有** coverage 字段；这个枚举只出现在响应里。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "kebab-case")]
pub enum CorrectionCoverage {
    Partial,
}

/// 更正状态。没有渠道回执时恒为 open，不能写成 confirmed 或 complete。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "kebab-case")]
pub enum CorrectionStatus {
    Open,
}

/// 更正请求。跟踪项 ID 在路径上；Company 由会话主体解析。
///
/// 没有 `coverage`：覆盖范围由系统判定。没有文件字节。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct DeliveryCorrectionRequest {
    /// 被更正的已受理发送意图。
    pub previous_send_intent_id: String,
    pub operation: CorrectionOperationCode,
    pub reason: String,
    /// 受影响目标；未点名的客户结论保持原值。
    pub affected: Vec<TargetRef>,
    /// supersede 必填；withdraw 必须省略。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub replacement_draft_id: Option<String>,
    /// 已知下游坐标。只生成待通知行，不参与覆盖判定。
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub known_downstreams: Vec<String>,
    /// 还有列不出来的下游。同样不参与覆盖判定。
    #[serde(default)]
    pub downstreams_open: bool,
    pub idempotency_key: String,
    /// 调用方的关联 ID；缺省由宿主生成。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub correlation_id: Option<String>,
    /// 判定时刻（审计用）；缺省取宿主当前时刻。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub decided_at: Option<String>,
}

/// 更正追加结果。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct DeliveryCorrectionResponse {
    pub correction_id: String,
    pub tracking_id: String,
    pub previous_send_intent_id: String,
    pub operation: CorrectionOperationCode,
    pub coverage: CorrectionCoverage,
    pub affected_count: u64,
    pub downstream_count: u64,
    pub status: CorrectionStatus,
    /// `true` 表示本次写入了新行。
    pub recorded: bool,
    /// `true` 表示命中已有回执，没有第二条更正。
    pub replayed: bool,
    pub created_at: String,
}

/// 项目成员登记（切片 1 / 5.3）。
///
/// `principal_kind` 只有 `user` / `agent`：成员资格描述的是「谁能代表这个项目做事」，
/// 传别的字符串回 422 而不是静默落成 `user`——把「登记一个连接器」写成一个人，
/// 事后在 `project_members` 里看不出区别。
///
/// 请求里**没有** `correlation_id` / `decided_at`：两者都由宿主在受理时取当下。
/// 让调用方给「判定时刻」等于让它挑一个对自己有利的授权时间点（例如把时刻回拨到
/// 授权失效之前），而这条路径恰恰是管理权限的入口。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct ProjectMemberRequest {
    pub principal_id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub principal_kind: Option<String>,
}

/// 发布操作人登记（切片 1 / 5.3）。范围是公司，没有项目字段。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct ReleaseOperatorRequest {
    pub principal_id: String,
}

/// 成员/发布操作人的变更回执。
///
/// `outcome` 直接暴露命令层的五种结论：`unchanged` / `already-inactive` 不是失败，
/// 它们说明「目标状态已经成立」，因此 `changed=false` 且 `revision` 为空——
/// 调用方据此不写第二条审计，也不把修订往前推。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct PrincipalChangeResponse {
    pub principal_id: String,
    /// `registered` / `reactivated` / `unchanged` / `deactivated` / `already-inactive`
    pub outcome: String,
    pub changed: bool,
    /// 登记与重启用：成员/名单修订；停用：撤权修订。未变化时为空。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub revision: Option<u64>,
    /// 本次受理的审计关联 ID（宿主生成）。命令层没变时也照样回一个，
    /// 免得调用方以为「没写审计行 = 没被受理」。
    pub correlation_id: String,
}

/// 待决提交 409 的响应体：说清「差在哪」，而不只是「冲突了」。
///
/// 为什么不塞进 `RouteError`：那个结构只有 `&'static str` 字段（为了保 `Copy`，
/// 它在 `map_err(|_| deny(..))` 里到处用），而两个修订值都是运行期字符串。
/// 规格（`decision-continuity` 双端并发办理）要求另一端「展示最新修订及差异」，
/// 只回一个码等于让客户端自己猜哪一版过期了。
///
/// 字段取舍：只放判定必需的三项。不放开摘要、客户名、材料标识——
/// 这条响应发给「刚被抢走这一次」的一端，不该顺便透露它无权知道的变更内容。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct DecisionRevisionConflict {
    /// 与错误信封同名同值：按码分支的既有客户端不必改解析路径。
    pub error: &'static str,
    /// 被提交的那条待决。回执要能绑回「我打开的是哪一问题」。
    pub decision_id: String,
    /// 客户端提交时声称的修订（它打开待决时看到的那个）。
    pub expected_revision: String,
    /// 宿主受理时刻的有效修订。界面据此重新拉取并要求重新选择。
    pub current_revision: String,
}

/// 待决提交。动作必须是该条目当前 `available_actions` 里已 served 的码。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct WorkbenchDecisionRequest {
    pub action: String,
    /// 打开待决时看到的修订。与当前不一致回 409，不写。
    pub expected_revision: String,
    pub idempotency_key: String,
    /// 观察补证备注；`observe` + 人工补证时必填。
    #[serde(default)]
    pub note: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub observed_at: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub digest: Option<String>,
    /// 部署修订标识，与 `digest` 是两件事：`digest` 是这个版本的**内容摘要**，
    /// `revision` 是**哪个版本**。两者缺一，就没法判「同一版本出现两份摘要」。
    ///
    /// 缺省（或空串）表示调用方不声称版本：判据自动退回「只记摘要」，不自行把
    /// 摘要填进版本——拿摘要冒充版本会让 `delivery_tracking::digest_conflict`
    /// 永远返回 `None`（版本各不相同的观察当然只有一份摘要），冲突就再也报不出来。
    #[serde(default)]
    pub revision: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub artifact_revision: Option<String>,
}

/// 待决提交结果。副作用已走既有写入口。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct WorkbenchDecisionResponse {
    pub decision_id: String,
    pub action: String,
    pub replayed: bool,
    /// `true` 表示本次写入口记了一笔；重放为 `false`。
    pub dispatched: bool,
}

/// 交办提交。`kind` 闸门在写入之前。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct WorkbenchAssignmentRequest {
    pub kind: crate::workbench_ia::AssignmentFormKind,
    pub project_id: String,
    pub idempotency_key: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub source: Option<SourceRef>,
    #[serde(default)]
    pub targets: Vec<TargetRef>,
    #[serde(default)]
    pub acceptance: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub connection_id: Option<String>,
    /// 宿主本地仓库路径；仅 `import-git`。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub path: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub git_ref: Option<String>,
    /// 交办标题；仅 `import-git`。缺省由宿主按提交对象派生（`git-commit <对象 ID>`）。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub title: Option<String>,
    /// 需求说明；仅 `import-git`。**未给时回落到 `acceptance`**——工作台表单把需求写在
    /// 验收栏里，这条回落保证既有表单不因新字段分裂成两种行为。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub requirement: Option<String>,
    /// 负责人；仅 `import-git`。空或未给时由存储层回落本次调用主体。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub owner_id: Option<String>,
    /// 审计语境；仅 `import-git`，缺省由宿主取当下。
    ///
    /// 这两项在这里是可选、在成员路径上是「请求里根本没有」：成员登记说的是「谁有资格写」，
    /// 让调用方给判定时刻等于允许把授权时间点回拨到失效之前；导入说的是「导入了什么」，
    /// 调用方本来就知道自己何时按下了回车。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub correlation_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub decided_at: Option<String>,
}

/// 交办写入结果。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct WorkbenchAssignmentResponse {
    pub kind: crate::workbench_ia::AssignmentFormKind,
    pub tracking_id: String,
    pub created: bool,
    pub version: u64,
    /// `import-git` 的导入回执；其他交办形式不返回。
    ///
    /// 不并进顶层：`object_id` / `content_sha256` 只在「宿主真的读了一次提交」时才有意义，
    /// 放进通用交办回执会让 `import-artifact` 长出四个永远为空的字段。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub git: Option<GitCommitImportView>,
}

/// `import-git` 读出的提交事实。镜像 `GitCommitImport`，但只保留**回执需要**的字段：
/// 调用方要能据此说出「导入了哪个提交、内容摘要是什么、有没有外发」。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct GitCommitImportView {
    pub source_id: Option<String>,
    pub source_revision_id: String,
    pub created_tracking: bool,
    pub created_source: bool,
    pub replayed: bool,
    pub object_id: String,
    pub object_format: String,
    pub content_sha256: String,
    pub outbound: i64,
}

impl From<crate::git_commit_source::GitCommitImport> for GitCommitImportView {
    fn from(imported: crate::git_commit_source::GitCommitImport) -> Self {
        Self {
            source_id: imported.source_id,
            source_revision_id: imported.source_revision_id,
            created_tracking: imported.created_tracking,
            created_source: imported.created_source,
            replayed: imported.replayed,
            object_id: imported.object_id,
            object_format: imported.object_format,
            content_sha256: imported.content_sha256,
            outbound: imported.outbound,
        }
    }
}

// ---------------------------------------------------------------------------
// 持续观察委任（P8 7.3.2 / 7.3.3，5.1 的宿主入口）
// ---------------------------------------------------------------------------

/// `POST /api/v1/delivery-tracking/{id}/delegations` 的请求。
///
/// `tracking_id` 走路径而不是请求体：委任挂在一条具体跟踪项上，路径里写清楚，
/// 请求体就不用再重复一遍、也不会出现「路径一个 ID、体里另一个」的歧义。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct DelegationCreateRequest {
    pub idempotency_key: String,
    /// 目标必须已经挂在跟踪项上：委任不能凭一次笔误建出客户记录。
    pub target: TargetRef,
    /// 被委任的主体。不是「记录人」：记录人由宿主的本机账户解析。
    pub principal_id: String,
    /// RFC 3339 期限。没有期限的持续观察不会自己停，所以必填。
    pub expires_at: String,
    /// 相邻两次观察之间允许的最大间隔（秒）。
    pub frequency_secs: i64,
    /// 这条委任最多允许的观察条数。
    pub budget: i64,
    #[serde(default)]
    pub allowed_actions: Vec<String>,
    #[serde(default)]
    pub stop_conditions: Vec<String>,
    /// 审计语境。缺省由宿主取当下——导入与委任都属「调用方知道自己何时按下的回车」，
    /// 与成员登记那种「不能让调用方回拨授权时间」的路径不同。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub correlation_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub decided_at: Option<String>,
}

/// 一条委任登记之后的回执。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct DelegationCreateResponse {
    pub delegation_id: String,
    pub tracking_id: String,
    pub target_id: String,
    pub principal_id: String,
    pub expires_at: String,
    pub state: String,
    pub recorded: bool,
    pub replayed: bool,
    pub created_at: String,
}

impl From<crate::delivery_delegation::CreateDelegationOutcome> for DelegationCreateResponse {
    fn from(outcome: crate::delivery_delegation::CreateDelegationOutcome) -> Self {
        Self {
            delegation_id: outcome.delegation_id,
            tracking_id: outcome.tracking_id,
            target_id: outcome.target_id,
            principal_id: outcome.principal_id,
            expires_at: outcome.expires_at,
            state: outcome.state,
            recorded: outcome.recorded,
            replayed: outcome.replayed,
            created_at: outcome.created_at,
        }
    }
}

/// `POST /api/v1/delivery-delegations/{id}/revoke` 的请求。
///
/// 撤销是**追加一条撤权事件**，不是改写原委任：库里没有 `UPDATE ... SET revoked`，
/// 历史与「当时为什么撤」都要留着。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct DelegationRevokeRequest {
    pub idempotency_key: String,
    pub reason: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub correlation_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub decided_at: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct DelegationRevokeResponse {
    pub delegation_id: String,
    pub revoked: bool,
    pub replayed: bool,
    pub revoked_at: String,
}

impl From<crate::delivery_delegation::RevokeDelegationOutcome> for DelegationRevokeResponse {
    fn from(outcome: crate::delivery_delegation::RevokeDelegationOutcome) -> Self {
        Self {
            delegation_id: outcome.delegation_id,
            revoked: outcome.revoked,
            replayed: outcome.replayed,
            revoked_at: outcome.revoked_at,
        }
    }
}

// ---------------------------------------------------------------------------
// 出站前重验与对账（P8 6.2 / 6.3，5.1 的宿主入口）
// ---------------------------------------------------------------------------

/// `POST /api/v1/delivery-send-intents/{id}/check` 的请求。
///
/// 只有审计语境可选：草稿、修订、证据、通道全由宿主从库里读。
/// 让调用方传「我认为发的是第几版」正是双点重验要挡的事。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct SendCheckRequest {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub correlation_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub decided_at: Option<String>,
}

/// 重验结论。`ready=true` **不等于已经发出**。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct SendCheckResponse {
    pub send_intent_id: String,
    pub status: String,
    pub ready: bool,
    pub draft_id: String,
    pub text_revision: u64,
    pub evidence_revision: String,
    /// 重验通过时的诚实说明：本端点不外发。
    pub note: String,
}

impl From<crate::delivery_send::SendCheckOutcome> for SendCheckResponse {
    fn from(outcome: crate::delivery_send::SendCheckOutcome) -> Self {
        Self {
            send_intent_id: outcome.send_intent_id,
            status: outcome.status,
            ready: outcome.ready,
            draft_id: outcome.draft_id,
            text_revision: outcome.text_revision,
            evidence_revision: outcome.evidence_revision,
            note: outcome.note,
        }
    }
}

/// `POST /api/v1/delivery-send-intents/{id}/reconcile` 的请求。
///
/// `result` 保持字符串而不是枚举：非法取值要答 `SEND_RECONCILE_RESULT_INVALID`
/// （与 CLI 同一个码），serde 在解析阶段就把它变成 `BOD_INVALID_ARGUMENT` 会丢掉
/// 「你写错了哪个词」这条可用信息。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct SendReconcileRequest {
    /// `unknown` 或 `not-dispatched`。不接受 `delivered`：对账不推断送达。
    pub result: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub correlation_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub decided_at: Option<String>,
}

/// 对账登记结果。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct SendReconcileResponse {
    pub send_intent_id: String,
    /// 回显本次登记的口径（`unknown` / `not-dispatched`）。
    pub result: String,
    pub intent_status: String,
    /// 恒 `unknown`：本端点不写送达结论。
    pub delivery_status: DeliveryStatus,
    pub note: String,
}

impl From<crate::delivery_send::ReconcileOutcome> for SendReconcileResponse {
    fn from(outcome: crate::delivery_send::ReconcileOutcome) -> Self {
        Self {
            send_intent_id: outcome.send_intent_id,
            result: outcome.result,
            intent_status: outcome.intent_status,
            delivery_status: outcome.delivery_status,
            note: outcome.note,
        }
    }
}

/// `POST /api/v1/delivery-tracking/{id}/dispatches` 的请求。
///
/// 跟踪项走路径而不是请求体：分发意图挂在一条具体跟踪项上，路径里写清楚，
/// 体里就不用再重复一遍、也不会出现「路径一个 ID、体里另一个」的歧义。
///
/// 其余八项是 P10 2.1 的绑定，缺任何一项都不落行。`actor_id` 不在体里：
/// 受理由本机主体发起，自报会让对外动作的归属可改写。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct DispatchAcceptRequest {
    pub project_id: String,
    pub target_id: String,
    /// 已接受制品的版本；必须与 `acceptances` 里那条未作废的记录一致。
    pub artifact_revision: String,
    /// 当前判定。与目标上的判定不一致时拒绝，不替调用方「取最新」。
    pub verdict: String,
    pub verdict_evidence_revision: String,
    pub channel: String,
    pub dest_environment: String,
    pub dest_identity: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub correlation_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub decided_at: Option<String>,
}

/// 分发意图的受理结果。`delivery_status` 恒 `unknown`：本端点只登记意图。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct DispatchAcceptResponse {
    pub dispatch_id: String,
    pub project_id: String,
    pub tracking_id: String,
    pub target_id: String,
    pub artifact_revision: String,
    pub verdict: String,
    pub verdict_evidence_revision: String,
    pub channel: String,
    pub dest_environment: String,
    pub dest_identity: String,
    /// 同一组绑定再次提交：没有第二行、没有出站。
    pub replayed: bool,
    pub delivery_status: DeliveryStatus,
}

impl From<crate::delivery_dispatch::DispatchAcceptOutcome> for DispatchAcceptResponse {
    fn from(outcome: crate::delivery_dispatch::DispatchAcceptOutcome) -> Self {
        Self {
            dispatch_id: outcome.dispatch_id,
            project_id: outcome.project_id,
            tracking_id: outcome.tracking_id,
            target_id: outcome.target_id,
            artifact_revision: outcome.artifact_revision,
            verdict: outcome.verdict,
            verdict_evidence_revision: outcome.verdict_evidence_revision,
            channel: outcome.channel,
            dest_environment: outcome.dest_environment,
            dest_identity: outcome.dest_identity,
            replayed: outcome.replayed,
            delivery_status: DeliveryStatus::Unknown,
        }
    }
}

/// `POST /api/v1/delivery-dispatches/{id}/check` 的请求。
///
/// 只有审计语境可选：绑定、通道策略、当前判定全由宿主从库里读。
/// 让调用方传「我认为绑的是哪个目的地」正是重验要挡的事。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct DispatchCheckRequest {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub correlation_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub decided_at: Option<String>,
}

/// 分发意图的重验结论。`ready=true` **不等于已经发出**。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct DispatchCheckResponse {
    pub dispatch_id: String,
    /// 意图当前状态（`prepared` 表示可进渠道）。
    pub status: String,
    pub ready: bool,
    /// 重验通过时的诚实说明：本端点不外发。
    pub note: String,
}

impl From<crate::delivery_dispatch::DispatchCheckOutcome> for DispatchCheckResponse {
    fn from(outcome: crate::delivery_dispatch::DispatchCheckOutcome) -> Self {
        Self {
            dispatch_id: outcome.dispatch_id,
            status: outcome.status,
            ready: outcome.ready,
            note: outcome.note,
        }
    }
}

/// `POST /api/v1/delivery-dispatches/{id}/corrections` 的请求。
///
/// 只有四项必填 + 两项审计语境。**没有** `project_id` / `target_id` /
/// `dest_environment` / `dest_identity`：那四项由原动作决定，由 store 从
/// `delivery_dispatches` 读出来写进行里。给调用方一个填的机会，就多一类
/// 「纠正把东西投到另一个地方」的失败。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct DeployCorrectionRequest {
    /// 本次要落到环境的修订。可与原版本相同（重部署），但空串不算沿用。
    pub approved_revision: String,
    /// 独立授权：调用的那条部署授予。
    pub grant_id: String,
    /// 策略要求逐次批准时必填；填了就必须属于 `grant_id`。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub approval_id: Option<String>,
    /// 同公司内唯一的幂等键：同键重放返回原行，改内容要换键。
    pub idempotency_key: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub correlation_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub decided_at: Option<String>,
}

/// 部署纠正的受理结果。字段与写进行里的值一致，便于调用方逐个核对。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct DeployCorrectionResponse {
    pub correction_id: String,
    pub company_id: String,
    /// 由原动作继承；本端点不接受调用方填写。
    pub project_id: String,
    pub tracking_id: String,
    pub target_id: String,
    pub original_dispatch_id: String,
    pub approved_revision: String,
    pub grant_id: String,
    pub approval_id: Option<String>,
    pub dest_environment: String,
    pub dest_identity: String,
    /// 同一幂等键的第二次提交：返回已有那条，不新增行、不再写审计。
    pub replayed: bool,
    /// 恒为 `none`：本端点只登记，不调用渠道。
    pub outbound: String,
}

impl From<crate::delivery_deploy_correction::DeployCorrectionOutcome> for DeployCorrectionResponse {
    fn from(outcome: crate::delivery_deploy_correction::DeployCorrectionOutcome) -> Self {
        Self {
            correction_id: outcome.correction_id,
            company_id: outcome.company_id,
            project_id: outcome.project_id,
            tracking_id: outcome.tracking_id,
            target_id: outcome.target_id,
            original_dispatch_id: outcome.original_dispatch_id,
            approved_revision: outcome.approved_revision,
            grant_id: outcome.grant_id,
            approval_id: outcome.approval_id,
            dest_environment: outcome.dest_environment,
            dest_identity: outcome.dest_identity,
            replayed: outcome.replayed,
            outbound: "none".to_string(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 路由表必须覆盖规格 §11 的写操作与 dispatch，且路径都在产品前缀下。
    #[test]
    fn every_route_sits_under_the_product_prefix() {
        for (method, path) in [
            (Method::Post, "/api/v1/delivery-tracking/imports"),
            (Method::Post, "/api/v1/delivery-tracking/{id}/links"),
            (Method::Get, "/api/v1/delivery-tracking/{id}"),
            (Method::Get, "/api/v1/workbench/assignments"),
            (Method::Post, "/api/v1/workbench/assignments"),
            (Method::Get, "/api/v1/workbench/decisions"),
            (Method::Post, "/api/v1/workbench/decisions/{id}"),
            (Method::Get, "/api/v1/workbench/deliverables"),
            (Method::Get, "/api/v1/workbench/deliverables/{id}"),
            (Method::Post, "/api/v1/delivery-observations"),
            (Method::Post, "/api/v1/feedback-receipts/{id}/drafts"),
            (
                Method::Post,
                "/api/v1/feedback-receipts/{id}/drafts/{draft_id}/send",
            ),
            (Method::Post, "/api/v1/delivery-send-intents/{id}/dispatch"),
            (Method::Post, "/api/v1/delivery-send-intents/{id}/check"),
            (Method::Post, "/api/v1/delivery-send-intents/{id}/reconcile"),
            (Method::Post, "/api/v1/delivery-tracking/{id}/corrections"),
            (Method::Post, "/api/v1/delivery-tracking/{id}/dispatches"),
            (Method::Post, "/api/v1/delivery-dispatches/{id}/check"),
            (Method::Post, "/api/v1/delivery-dispatches/{id}/corrections"),
        ] {
            assert!(
                routes()
                    .iter()
                    .any(|route| route.method == method && route.pattern == path),
                "§11 缺少 {method:?} {path}"
            );
        }
        for route in routes() {
            assert!(
                route.pattern.starts_with(PREFIX),
                "{} 不在 {PREFIX} 前缀下，分发层会把它交给控制面路由表",
                route.pattern
            );
            assert!(
                !route.note.trim().is_empty(),
                "{} 缺鉴权理由",
                route.pattern
            );
        }
    }

    fn instantiate_pattern(pattern: &str) -> String {
        pattern
            .replace("{id}", "item-1")
            .replace("{draft_id}", "draft-1")
    }

    /// 3.7：新 POST 必须命中路由表，不能靠 `handle` 按路径分支。
    #[test]
    fn served_write_posts_match_the_route_table() {
        for route in routes() {
            if route.method != Method::Post {
                continue;
            }
            let path = instantiate_pattern(route.pattern);
            match crate::http_router::match_route(
                routes(),
                &crate::http_router::Request::new("POST", &path),
            ) {
                crate::http_router::Match::Found { route: hit, .. } => {
                    assert_eq!(hit.pattern, route.pattern, "POST {path} 应命中声明的模式");
                }
                _ => panic!("POST {path} 必须出现在路由表里"),
            }
        }
    }

    /// 3.7：`GET /delivery-tracking/imports` 不得被 `{id}` 吃成「查 id=imports」。
    #[test]
    fn get_imports_is_not_captured_as_a_tracking_id() {
        let request = crate::http_router::Request::new("GET", "/api/v1/delivery-tracking/imports");
        assert!(
            matches!(
                crate::http_router::match_route(routes(), &request),
                crate::http_router::Match::MethodMismatch
            ),
            "静态 POST 占用 imports 时，GET 必须是方法不符，不能回落成查跟踪项"
        );
        match crate::http_router::match_route(
            routes(),
            &crate::http_router::Request::new("GET", "/api/v1/delivery-tracking/track-7"),
        ) {
            crate::http_router::Match::Found { route, params } => {
                assert_eq!(route.pattern, "/api/v1/delivery-tracking/{id}");
                assert_eq!(params, vec![("id", "track-7".to_string())]);
            }
            _ => panic!("路径没被静态占用时，参数路由应照常命中"),
        }
    }

    /// 写专用路径上 GET 一律方法不符：对外 404，对内不是「查到了 id」。
    #[test]
    fn get_on_write_only_paths_is_method_mismatch() {
        for route in routes() {
            if route.method != Method::Post {
                continue;
            }
            if routes()
                .iter()
                .any(|other| other.method == Method::Get && other.pattern == route.pattern)
            {
                continue;
            }
            let path = instantiate_pattern(route.pattern);
            match crate::http_router::match_route(
                routes(),
                &crate::http_router::Request::new("GET", &path),
            ) {
                crate::http_router::Match::MethodMismatch => {}
                crate::http_router::Match::Found { route: hit, params } => {
                    panic!("GET {path} 不得命中 {}（params={params:?}）", hit.pattern);
                }
                crate::http_router::Match::NotFound => {
                    panic!("GET {path} 必须是方法不符，不能当路径不存在");
                }
            }
        }
    }

    /// 声明与实现必须一致，双向都不许含糊。
    ///
    /// - `planned` → handler 只能是 `not_implemented`，且必须声明 501。
    /// - `served` → handler 不得仍是 `not_implemented`，且**不得**再声明 501
    ///   （留着 501 等于告诉客户端「这个端点可能不受理」，与 served 自相矛盾）。
    ///
    /// 两个方向都判，是因为只判一个方向时，另一侧的错法无人拦：漏改 `planned`
    /// 会让实现假装未实现，漏改 handler 会让 served 假装已实现。
    #[test]
    fn declared_status_matches_the_handler_it_points_at() {
        use crate::http_router::Implementation;
        let unimplemented: crate::http_router::Handler<HostServer> = not_implemented;

        for route in routes() {
            let still_stub = std::ptr::fn_addr_eq(route.handler, unimplemented);
            let statuses: Vec<u16> = route
                .contract
                .responses
                .iter()
                .map(|response| response.status)
                .collect();

            match route.contract.status {
                Implementation::Planned => {
                    assert!(
                        still_stub,
                        "{} 声明 planned，但 handler 不是 not_implemented：要么接线，要么别声明",
                        route.pattern
                    );
                    assert!(
                        statuses.contains(&501),
                        "{} 未声明 501：计划中操作必须如实说明不会被受理",
                        route.pattern
                    );
                }
                Implementation::Served => {
                    assert!(
                        !still_stub,
                        "{} 声明 served，但 handler 仍是 not_implemented",
                        route.pattern
                    );
                    assert!(
                        !statuses.contains(&501),
                        "{} 已 served，却仍声明 501：契约与实现自相矛盾",
                        route.pattern
                    );
                }
            }

            assert!(
                !statuses.contains(&401) && !statuses.contains(&404),
                "{} 手写了 401/404；这两个码由 Auth 与分发层生成",
                route.pattern
            );
        }
    }

    /// 受理点只能报 unknown；外调成功才有 confirmed，两套枚举不能互转。
    #[test]
    fn delivery_status_cannot_claim_success() {
        let rendered = serde_json::to_value(DraftStatus::Draft).expect("应可序列化");
        assert_eq!(rendered, serde_json::json!("draft"));
        let unknown = serde_json::to_value(DeliveryStatus::Unknown).expect("应可序列化");
        assert_eq!(unknown, serde_json::json!("unknown"));
        let confirmed =
            serde_json::to_value(DispatchDeliveryStatus::Confirmed).expect("应可序列化");
        assert_eq!(confirmed, serde_json::json!("confirmed"));
        let partial = serde_json::to_value(CorrectionCoverage::Partial).expect("应可序列化");
        assert_eq!(partial, serde_json::json!("partial"));
        let open = serde_json::to_value(CorrectionStatus::Open).expect("应可序列化");
        assert_eq!(open, serde_json::json!("open"));
    }

    /// 动作码必须对得上真实路由：码与路径分家，视图就会推荐一个 404。
    #[test]
    fn action_codes_point_at_real_routes() {
        for (code, method, pattern) in ACTIONS {
            let found = routes()
                .iter()
                .filter(|route| route.method == *method && route.pattern == *pattern)
                .count();
            assert_eq!(found, 1, "动作 {code} 指向的路由 {pattern} 不存在或不唯一");
            assert_eq!(is_served_action(code), Some(true), "{code} 当前应为 served");
        }
        assert_eq!(
            is_served_action("send"),
            Some(true),
            "send 路由已 served，必须登记"
        );
        assert_eq!(
            is_served_action("link-soruce"),
            None,
            "拼错的码不得当成允许"
        );
    }

    /// 请求体拒绝未知字段：字段拼错时应当是 4xx 而不是被静默忽略。
    #[test]
    fn unknown_fields_are_rejected() {
        let err = serde_json::from_value::<DeliveryImportRequest>(serde_json::json!({
            "project_id": "p1",
            "source": {
                "connection_id": "c1",
                "object_type": "pull_request",
                "object_id": "4711",
                "observed_at": "2026-11-21T00:00:00Z"
            },
            "targets": [],
            "acceptance": "",
            "idempotency_key": "k1",
            "tenant": "other-company"
        }))
        .expect_err("未知字段必须被拒绝");
        assert!(err.to_string().contains("tenant"), "{err}");

        let err = serde_json::from_value::<DispatchSendRequest>(serde_json::json!({
            "project_id": "p1",
            "channel_id": "ch-1",
            "path": "/tmp/out",
            "bytes": "not-allowed"
        }))
        .expect_err("目的地路径与文件字节必须被拒绝");
        assert!(
            err.to_string().contains("path") || err.to_string().contains("unknown field"),
            "{err}"
        );

        let err = serde_json::from_value::<DeliveryCorrectionRequest>(serde_json::json!({
            "previous_send_intent_id": "si-1",
            "operation": "withdraw",
            "reason": "依据撤回",
            "affected": [{"customer_id": "customer-a", "environment": "prod"}],
            "idempotency_key": "k-correct-1",
            "coverage": "complete"
        }))
        .expect_err("调用方不得自报覆盖范围");
        assert!(
            err.to_string().contains("coverage") || err.to_string().contains("unknown field"),
            "{err}"
        );
    }

    // -----------------------------------------------------------------------
    // GET /delivery-tracking/{id}：四阶段的端到端用例（P8 3.6 B5）
    // -----------------------------------------------------------------------

    fn config() -> crate::config::BodConfig {
        let mut config = crate::config::BodConfig::default();
        config.sqlite.busy_timeout_ms = 5_000;
        config
    }

    /// 一条跟踪项 + 两个客户目标 + 各一条部署观察。
    ///
    /// 三个主体刻意都不重叠：`user-dev` 只是项目成员，`user-cust-a` 只绑了 `customer-a`，
    /// `user-outsider` 什么都没有。重叠会让「哪条规则在起作用」无法归因。
    fn store_with_two_customers() -> crate::store::SqliteStore {
        let store = crate::store::SqliteStore::in_memory(&config()).expect("内存库应可打开");
        store
            .execute_batch_for_test(
                "INSERT INTO delivery_tracking (
                     tracking_id, company_id, project_id, title, resource_version,
                     created_at_ms, updated_at_ms)
                 VALUES ('tracking-1', 'company-1', 'project-1', '两客户的交付', 3, 1000, 1000);
                 INSERT INTO delivery_targets (
                     target_id, company_id, tracking_id, customer_id, environment,
                     acceptance, switch_state, population_known, created_at_ms, updated_at_ms)
                 VALUES
                   ('target-a', 'company-1', 'tracking-1', 'customer-a', 'prod',
                    '验收条款', 'synced', 1, 1000, 1000),
                   ('target-b', 'company-1', 'tracking-1', 'customer-b', 'prod',
                    '验收条款', 'synced', 1, 1000, 1000);
                 INSERT INTO delivery_observations (
                     observation_id, company_id, tracking_id, target_id, kind, source_kind,
                     source_ref, revision, actor_id, authorized, observed_at, observed_at_ms,
                     recorded_at_ms)
                 VALUES
                   ('obs-a', 'company-1', 'tracking-1', 'target-a', 'deployment', 'connector',
                    'conn-a', 'rev-a', 'user-dev', 1, '2026-11-20T00:00:00Z', 1000, 1000),
                   ('obs-b', 'company-1', 'tracking-1', 'target-b', 'deployment', 'connector',
                    'conn-b', 'rev-b', 'user-dev', 1, '2026-11-20T00:00:00Z', 1000, 1000);
                 INSERT INTO project_members (
                     company_id, project_id, principal_id, kind, revision, active, updated_at_ms)
                 VALUES ('company-1', 'project-1', 'user-dev', 'user', 1, 1, 1000);
                 INSERT INTO customer_bindings (
                     company_id, principal_id, customer_id, revision, active, updated_at_ms)
                 VALUES
                   ('company-1', 'user-cust-a', 'customer-a', 1, 1, 1000),
                   ('company-1', 'user-cust-none', 'customer-z', 1, 1, 1000);",
            )
            .expect("夹具应写入成功");
        store
    }

    fn actor(id: &str) -> DeliveryActor {
        DeliveryActor {
            company_id: "company-1".to_string(),
            principal: crate::authorization::Principal {
                id: crate::domain::DomainId::new(id),
                kind: crate::authorization::PrincipalKind::User,
                claimed_roles: Vec::new(),
            },
        }
    }

    fn read_as(id: &str, tracking_id: &str) -> Result<DeliveryTrackingView, RouteError> {
        let reader = crate::store::read_port::StoreTrackingRead::new(store_with_two_customers());
        evaluate_read(
            &actor(id),
            &reader,
            tracking_id,
            &available_on(ActionSurface::Http),
        )
    }

    /// 项目成员看到全部目标与全部证据：阶段二整体放行，阶段四不适用。
    #[test]
    fn a_project_member_sees_every_target() {
        let view = read_as("user-dev", "tracking-1").expect("成员应可读取");
        assert_eq!(view.targets.len(), 2, "两个客户的目标都要在");
        assert_eq!(view.evidence.len(), 2, "两条证据都要在");
        assert_eq!(view.version, 3, "版本取库里的 resource_version");
        assert!(
            view.allowed_actions
                .iter()
                .any(|action| action == ACTION_LINK_SOURCE),
            "HTTP 面已 served 时成员应看到 link-source：{:?}",
            view.allowed_actions
        );
        assert!(
            !view
                .allowed_actions
                .iter()
                .any(|action| action == ACTION_DRAFT),
            "待核实目标不得列出 draft：{:?}",
            view.allowed_actions
        );
        assert!(
            !view
                .allowed_actions
                .iter()
                .any(|action| action == ACTION_SEND),
            "无草稿时不得列出 send：{:?}",
            view.allowed_actions
        );
    }

    /// 客户协作者只见本客户的目标，且证据时间线一并收窄。
    ///
    /// 只断言「看不到别人的」而不去断言「一定看得到自己的」：能否有结论取决于
    /// 覆盖判定，那是另一个模块的事。这条用例守的是**不越界**。
    #[test]
    fn a_customer_collaborator_sees_only_own_target() {
        let view = read_as("user-cust-a", "tracking-1").expect("有本客户目标时应可读取");
        assert_eq!(
            view.targets.len(),
            1,
            "只有自己那个客户？被排除的目标不该出现"
        );
        assert_eq!(view.targets[0].target.customer_id, "customer-a");
        assert!(
            view.evidence.iter().all(|stamp| stamp.revision != "rev-b"),
            "别的客户的证据修订不得随视图送出去：{:?}",
            view.evidence
        );
    }

    /// 2.2 判据：受限来源对无权者不泄露类别与更新时间。
    ///
    /// 客户协作者能核对「结论对上的是哪一版证据」（`revision` 保留），但来源类别与观察
    /// 时间这两格要裁掉：类别指向「哪个外部通道在供货」，时间能被拿来对上是哪一次外部
    /// 动作。裁剪本身留痕（`restricted`），否则空串会被读成「没采到」——那会让人去查一个
    /// 不存在的数据缺口，而不是去要权限。
    #[test]
    fn a_customer_collaborator_gets_redacted_evidence_stamps() {
        let view = read_as("user-cust-a", "tracking-1").expect("有本客户目标时应可读取");
        assert_eq!(view.targets.len(), 1, "只见本客户");
        assert!(
            !view.evidence.is_empty(),
            "要证明「留下来的证据被裁掉」，先得有一条留下来：{:?}",
            view.evidence
        );
        for stamp in &view.evidence {
            assert_eq!(stamp.source, RESTRICTED_EVIDENCE_SOURCE, "{stamp:?}");
            assert_eq!(stamp.observed_at, "", "观察时间会泄漏是哪一次外部动作");
            assert!(stamp.restricted, "裁掉这件事要留痕：{stamp:?}");
            assert!(
                !stamp.revision.trim().is_empty(),
                "结论要靠 revision 对上证据：{stamp:?}"
            );
        }

        // 项目成员拿到的仍是完整来源与时间：裁剪只针对「按目标放行」的读者。
        let full = read_as("user-dev", "tracking-1").expect("成员应可读取");
        assert!(
            full.evidence
                .iter()
                .any(|stamp| stamp.source == "connector" && !stamp.observed_at.is_empty()),
            "成员要看到真实来源类别与时间：{:?}",
            full.evidence
        );
        assert!(
            full.evidence.iter().all(|stamp| !stamp.restricted),
            "成员读到的不是受限形态：{:?}",
            full.evidence
        );
    }

    /// 有客户绑定、但这条记录里没有他的目标 → 与「记录不存在」同答。
    ///
    /// 回 200 空 targets 会泄漏「这条记录确实存在，只是里面没有你的目标」，
    /// 那等于把「别人在这里有交付」这件事告诉了不该知道的人。
    #[test]
    fn a_customer_without_target_here_gets_the_same_answer_as_missing() {
        let absent =
            read_as("user-cust-none", "tracking-1").expect_err("本客户无目标时不得返回视图");
        let missing = read_as("user-cust-none", "tracking-404").expect_err("记录不存在");
        assert_eq!(absent.status, 404);
        assert_eq!(absent.code, "BOD_NOT_FOUND");
        assert_eq!(
            (absent.status, absent.code),
            (missing.status, missing.code),
            "「有记录但没你的目标」与「没有这条记录」必须同答"
        );
    }

    /// 无关用户：不可见，且与「不存在」同答（不允许用返回码枚举存在性）。
    #[test]
    fn an_outsider_cannot_tell_existence_apart() {
        let invisible = read_as("user-outsider", "tracking-1").expect_err("既非成员也无绑定");
        let missing = read_as("user-outsider", "tracking-404").expect_err("记录不存在");
        assert_eq!(invisible.code, "BOD_NOT_FOUND");
        assert_eq!(
            (invisible.status, invisible.code),
            (missing.status, missing.code)
        );
    }

    /// 事实装配失败回 503，**不降级成空事实**。
    ///
    /// 这条用例同时守顺序：装配失败后不得继续去读视图（假实现里 panic 会炸出来），
    /// 否则「读不出来」会先花一次查询、再被当成「没有事实」。
    struct UnreadableFacts;

    impl TrackingRead for UnreadableFacts {
        fn subject_credential(
            &self,
            _company_id: &str,
            _credential_id: &str,
        ) -> Result<Option<crate::subject_credential::CredentialRow>, StageFactsError> {
            Ok(None)
        }

        fn subject_credentials(
            &self,
            _company_id: &str,
        ) -> Result<Vec<crate::subject_credential::CredentialRow>, StageFactsError> {
            Ok(Vec::new())
        }

        fn active_subject_credential_count(
            &self,
            _company_id: &str,
            _now_ms: i64,
        ) -> Result<i64, StageFactsError> {
            Ok(0)
        }

        fn authenticate_subject_credential(
            &self,
            _company_id: &str,
            _presented: &str,
            _now_ms: i64,
        ) -> Result<Option<crate::subject_credential::CredentialRow>, StageFactsError> {
            Ok(None)
        }
        fn stage_facts(
            &self,
            _company_id: &str,
            _principal: &crate::authorization::Principal,
        ) -> Result<crate::authorization::StageFacts, StageFactsError> {
            Err(StageFactsError::Unreadable {
                group: "grants",
                detail: "锁等待超时".to_string(),
            })
        }

        fn tracking_view(
            &self,
            _company_id: &str,
            _tracking_id: &str,
        ) -> Result<Option<crate::delivery_tracking::TrackingView>, StageFactsError> {
            panic!("事实装配失败后不得继续读视图");
        }
    }

    #[test]
    fn unreadable_facts_are_503_and_never_an_empty_snapshot() {
        let err = evaluate_read(
            &actor("user-dev"),
            &UnreadableFacts,
            "tracking-1",
            &available_on(ActionSurface::Http),
        )
        .expect_err("装配失败必须报错");
        assert_eq!(err.status, 503, "取不到事实是服务方的问题，不是权限问题");
        assert_eq!(err.code, "BOD_FACTS_UNAVAILABLE");
    }

    /// 撤权主体即便事实仍在（例如快照回放），读取也必须在读视图之前被拒。
    struct RevokedFacts(crate::store::read_port::StoreTrackingRead);

    impl TrackingRead for RevokedFacts {
        fn subject_credential(
            &self,
            company_id: &str,
            credential_id: &str,
        ) -> Result<Option<crate::subject_credential::CredentialRow>, StageFactsError> {
            self.0.subject_credential(company_id, credential_id)
        }

        fn subject_credentials(
            &self,
            company_id: &str,
        ) -> Result<Vec<crate::subject_credential::CredentialRow>, StageFactsError> {
            self.0.subject_credentials(company_id)
        }

        fn active_subject_credential_count(
            &self,
            company_id: &str,
            now_ms: i64,
        ) -> Result<i64, StageFactsError> {
            self.0.active_subject_credential_count(company_id, now_ms)
        }

        fn authenticate_subject_credential(
            &self,
            company_id: &str,
            presented: &str,
            now_ms: i64,
        ) -> Result<Option<crate::subject_credential::CredentialRow>, StageFactsError> {
            self.0
                .authenticate_subject_credential(company_id, presented, now_ms)
        }
        fn stage_facts(
            &self,
            company_id: &str,
            principal: &crate::authorization::Principal,
        ) -> Result<crate::authorization::StageFacts, StageFactsError> {
            let mut facts = self.0.stage_facts(company_id, principal)?;
            facts.revoked_at_revision = Some(1);
            Ok(facts)
        }

        fn tracking_view(
            &self,
            company_id: &str,
            tracking_id: &str,
        ) -> Result<Option<crate::delivery_tracking::TrackingView>, StageFactsError> {
            self.0.tracking_view(company_id, tracking_id)
        }
    }

    #[test]
    fn a_revoked_subject_is_denied_before_any_view_is_read() {
        let reader = RevokedFacts(crate::store::read_port::StoreTrackingRead::new(
            store_with_two_customers(),
        ));
        let err = evaluate_read(
            &actor("user-dev"),
            &reader,
            "tracking-1",
            &available_on(ActionSurface::Http),
        )
        .expect_err("撤权后不得读视图");
        assert_eq!(err.status, 401);
        assert_eq!(err.code, "BOD_API_DENIED");
    }

    /// 未装配主体的宿主一律拒绝，且**对任何 id 同答**。
    ///
    /// 这条守的是安全默认：装配缺失时不回退成「匿名用户」。匿名主体会让权限判定
    /// 与审计归属同时失真，而失真后的记录比没有记录更难查。
    #[test]
    fn a_host_without_an_actor_denies_before_looking_at_the_id() {
        let descriptor = std::env::temp_dir().join(format!(
            "bod-delivery-api-desc-{}-{}.json",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map(|d| d.as_nanos())
                .unwrap_or(0)
        ));
        let server = HostServer::bind("127.0.0.1:0", &descriptor, 0).expect("应可绑定本机端口");

        let ask = |tracking: &str| {
            let endpoint = EndpointRequest {
                request: crate::http_router::Request::new(
                    "GET",
                    &format!("/api/v1/delivery-tracking/{tracking}"),
                ),
                params: vec![("id", tracking.to_string())],
                subject: None,
            };
            read_tracking(&server, endpoint)
        };

        // `Reply` 没实现 `Debug`（它是传输层类型，不该为此加派生），所以用 match 而不用 `expect_err`。
        let existing = match ask("tracking-1") {
            Err(err) => err,
            Ok(_) => panic!("没有主体时不得返回视图"),
        };
        let absent = match ask("tracking-404") {
            Err(err) => err,
            Ok(_) => panic!("没有主体时不得返回视图"),
        };
        assert_eq!(existing.status, 401);
        assert_eq!(existing.code, "BOD_API_DENIED");
        assert_eq!(
            (existing.status, existing.code),
            (absent.status, absent.code),
            "主体未确认时，答案不得随对象变化"
        );

        // 装配完成后同一条路由开始走真判定：这条断言防的是「配了还是 401」——
        // 装配入口失效时它会先红，而不是等到线上才发现所有读取都被拒。
        let server = server.with_delivery(
            std::sync::Arc::new(crate::store::read_port::StoreTrackingRead::new(
                store_with_two_customers(),
            )),
            actor("user-dev"),
        );
        let endpoint = EndpointRequest {
            request: crate::http_router::Request::new(
                "GET",
                "/api/v1/delivery-tracking/tracking-1",
            ),
            params: vec![("id", "tracking-1".to_string())],
            subject: None,
        };
        let reply = read_tracking(&server, endpoint).expect("装配后成员应可读取");
        match reply {
            Reply::Json { status, value } => {
                assert_eq!(status, 200);
                assert_eq!(value["targets"].as_array().map(Vec::len), Some(2));
            }
            Reply::Upgrade { .. } | Reply::Bytes { .. } => {
                panic!("读取产出的是普通响应，不是长连接")
            }
        }
    }

    fn post_endpoint(
        path: &str,
        params: Vec<(&'static str, String)>,
        body: serde_json::Value,
    ) -> EndpointRequest {
        let mut request = crate::http_router::Request::new("POST", path);
        request.body = body.to_string();
        EndpointRequest {
            request,
            params,
            subject: None,
        }
    }

    fn import_body() -> serde_json::Value {
        import_body_with_targets(
            serde_json::json!([{"customer_id": "acme", "environment": "prod"}]),
        )
    }

    /// 同一份导入载荷、换一组目标：目标进载荷指纹，换目标就是另一条命令。
    fn import_body_with_targets(targets: serde_json::Value) -> serde_json::Value {
        serde_json::json!({
            "project_id": "project-1",
            "source": {
                "connection_id": "gh-1",
                "object_type": "pull-request",
                "object_id": "PR_kw318",
                "url": "acme/web#318",
                "observed_at": "2026-11-29T12:00:00Z"
            },
            "targets": targets,
            "acceptance": "登录偶发 500",
            "idempotency_key": "k-http-1"
        })
    }

    /// 同一份导入载荷 + 内容摘要。
    ///
    /// 摘要不是可选的装饰：它决定导入要不要顺带登记一条来源修订，而连接器随后的
    /// 部署观察只能挂到已经存在的修订上（§五）。要覆盖那条路径就得在导入时给摘要。
    fn import_body_with_digest(targets: serde_json::Value, digest: &str) -> serde_json::Value {
        let mut body = import_body_with_targets(targets);
        body["source"]["digest"] = serde_json::json!(digest);
        body
    }

    /// 只装配读取时 POST 与未装配同答：写端口缺失是装配问题，不是 501。
    #[test]
    fn a_read_only_mount_denies_writes_as_unassembled() {
        let descriptor = std::env::temp_dir().join(format!(
            "bod-delivery-api-ro-{}-{}.json",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map(|d| d.as_nanos())
                .unwrap_or(0)
        ));
        let server = HostServer::bind("127.0.0.1:0", &descriptor, 0)
            .expect("应可绑定")
            .with_delivery(
                std::sync::Arc::new(crate::store::read_port::StoreTrackingRead::new(
                    store_with_two_customers(),
                )),
                actor("user-dev"),
            );
        let endpoint = post_endpoint(
            "/api/v1/delivery-tracking/imports",
            Vec::new(),
            import_body(),
        );
        let err = match import_tracking(&server, endpoint) {
            Err(err) => err,
            Ok(_) => panic!("未装配写端口不得受理导入"),
        };
        assert_eq!(err.status, 401);
        assert_eq!(err.code, "BOD_API_DENIED");
    }

    /// 可写装配后导入真的落行：这是 served 的证明，不是契约上的声明。
    #[test]
    fn a_writable_mount_imports_a_source_into_the_store() {
        let store = crate::store::SqliteStore::in_memory(&config()).expect("内存库应可打开");
        store
            .execute_batch_for_test(
                "INSERT INTO project_members (
                     company_id, project_id, principal_id, kind, revision, active, updated_at_ms)
                 VALUES ('company-1', 'project-1', 'user-dev', 'user', 1, 1, 1000);",
            )
            .expect("成员夹具应写入");
        let descriptor = std::env::temp_dir().join(format!(
            "bod-delivery-api-wr-{}-{}.json",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map(|d| d.as_nanos())
                .unwrap_or(0)
        ));
        let port = std::sync::Arc::new(crate::store::read_port::StoreTrackingRead::new(store));
        let server = HostServer::bind("127.0.0.1:0", &descriptor, 0)
            .expect("应可绑定")
            .with_writable_delivery(port.clone(), port, actor("user-dev"));
        let endpoint = post_endpoint(
            "/api/v1/delivery-tracking/imports",
            Vec::new(),
            import_body(),
        );
        let reply = import_tracking(&server, endpoint).expect("成员导入应成功");
        let tracking_id = match reply {
            Reply::Json { status, value } => {
                assert_eq!(status, 200);
                assert_eq!(value["created"], true);
                value["tracking_id"]
                    .as_str()
                    .expect("响应必有跟踪项")
                    .to_string()
            }
            Reply::Upgrade { .. } | Reply::Bytes { .. } => panic!("导入产出的是普通响应"),
        };
        let view = evaluate_read(
            server.delivery_actor().expect("已装配主体"),
            server.tracking_read().expect("已装配读端口"),
            &tracking_id,
            &write_surface_entries(&server),
        )
        .expect("导入后应可读回");
        assert_eq!(view.tracking_id, tracking_id);
        assert_eq!(view.project_id, "project-1");
    }

    fn writable_mount() -> (
        HostServer,
        std::sync::Arc<crate::store::read_port::StoreTrackingRead>,
    ) {
        let store = crate::store::SqliteStore::in_memory(&config()).expect("内存库应可打开");
        store
            .execute_batch_for_test(
                "INSERT INTO project_members (
                     company_id, project_id, principal_id, kind, revision, active, updated_at_ms)
                 VALUES ('company-1', 'project-1', 'user-dev', 'user', 1, 1, 1000);",
            )
            .expect("成员夹具应写入");
        let descriptor = std::env::temp_dir().join(format!(
            "bod-delivery-api-idemp-{}-{}.json",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map(|d| d.as_nanos())
                .unwrap_or(0)
        ));
        let port = std::sync::Arc::new(crate::store::read_port::StoreTrackingRead::new(store));
        let server = HostServer::bind("127.0.0.1:0", &descriptor, 0)
            .expect("应可绑定")
            .with_writable_delivery(port.clone(), port.clone(), actor("user-dev"));
        (server, port)
    }

    /// 给主体种一条 `ManageScope` 授权（项目范围）。
    ///
    /// 只种授权，不种成员：这两件事在库里是两张表，混着种会让「有管理权但不是成员」
    /// 这种真实形态测不出来。
    fn grant_manage_scope(
        port: &crate::store::read_port::StoreTrackingRead,
        principal: &str,
        project: Option<&str>,
    ) {
        let (project_id, literal) = match project {
            Some(value) => (format!("'{value}'"), "project"),
            None => ("NULL".to_string(), "company"),
        };
        port.with_store_mut(|store| {
            store.execute_batch_for_test(&format!(
                "INSERT INTO grants (principal_id, company_id, project_id, permission, revision, active)
                 VALUES ('{principal}', 'company-1', {project_id}, 'ManageScope', 1, 1)"
            ))
        })
        .unwrap_or_else(|err| panic!("{literal} 范围管理者授权夹具应写入：{err}"));
    }

    fn delete_endpoint(path: &str, params: Vec<(&'static str, String)>) -> EndpointRequest {
        EndpointRequest {
            request: crate::http_router::Request::new("DELETE", path),
            params,
            subject: None,
        }
    }

    /// 负责人切换走真实宿主入口：任命 → 旧票有效 → 撤任 → 新负责人 epoch 前进 → 旧票过期。
    ///
    /// 这条覆盖 4.4 的产品入口，不把库内状态机当成“真实项目切换”：请求从 HTTP handler
    /// 进入，写的是同一把宿主库锁；旧票由 `ManagementGate` 读头指针判定。
    #[test]
    fn management_appointment_switch_moves_epoch_and_rejects_old_ticket() {
        use crate::manager_transfer::{
            ManagementAppointment, ManagementCommand, ManagementGate, ManagementTicket,
        };

        let (server, port) = writable_mount();
        grant_manage_scope(&port, "user-dev", Some("project-1"));
        let appoint = |manager: &str, at: &str| {
            appoint_manager(
                &server,
                post_endpoint(
                    "/api/v1/management-appointments",
                    Vec::new(),
                    serde_json::json!({
                        "project_id": "project-1",
                        "manager_agent_id": manager,
                        "grant_ref": "grant:manager-r2",
                        "appointed_at": at,
                        "expires_at": "2027-01-01T00:00:00Z",
                        "commands": ["read_status", "plan_revise"],
                    }),
                ),
            )
        };

        let (status, first) = json_of(appoint("agent-a", "2026-12-08T12:00:00Z").unwrap());
        assert_eq!(status, 200);
        assert_eq!(first["manager_agent_id"], "agent-a");
        assert_eq!(first["authority_epoch"], 1);
        assert_eq!(first["version"], 1);
        let first_id = first["appointment_id"].as_str().unwrap().to_string();

        let ticket = port
            .with_store_mut_typed(
                |store| {
                    let appointment = ManagementAppointment::load(store, "company-1", &first_id)?
                        .expect("委任应存在");
                    let ticket = ManagementTicket::issue(
                        &appointment,
                        ManagementCommand::ReadStatus,
                        "2026-12-08T12:00:00Z",
                        "2026-12-08T12:15:00Z",
                    )?;
                    let mut gate = ManagementGate::new(store, "company-1", "host:local");
                    let before = gate.submit(
                        &ticket,
                        "cmd-before-switch",
                        "2026-12-08T12:10:00Z",
                        now_ms(),
                    )?;
                    assert_eq!(before.authority_epoch, 1, "切换前旧票有效");
                    Ok::<_, crate::manager_transfer::TransferError>(ticket)
                },
                || crate::manager_transfer::TransferError::CorruptScopeHead {
                    scope_key: "project:project-1".to_string(),
                    detail: "写连接互斥量中毒".to_string(),
                },
            )
            .expect("切换前旧票应通过");

        let (status, revoked) = json_of(
            revoke_manager(
                &server,
                post_endpoint(
                    &format!("/api/v1/management-appointments/{first_id}/revoke"),
                    vec![("id", first_id.clone())],
                    serde_json::json!({
                        "expected_version": 1,
                        "decided_at": "2026-12-08T12:20:00Z"
                    }),
                ),
            )
            .unwrap(),
        );
        assert_eq!(status, 200);
        assert_eq!(revoked["status"], "revoked");
        assert_eq!(revoked["version"], 2);

        let (status, second) = json_of(appoint("agent-b", "2026-12-08T12:30:00Z").unwrap());
        assert_eq!(status, 200);
        assert_eq!(second["manager_agent_id"], "agent-b");
        assert_eq!(
            second["authority_epoch"], 3,
            "撤任占一个 epoch，新任命再 +1"
        );
        assert_eq!(second["version"], 1);

        port.with_store_mut_typed(
            |store| {
                let mut gate = ManagementGate::new(store, "company-1", "host:local");
                let err = gate
                    .submit(
                        &ticket,
                        "cmd-after-switch",
                        "2026-12-08T12:35:00Z",
                        now_ms(),
                    )
                    .expect_err("撤任后旧票必须失效");
                match err {
                    crate::manager_transfer::TransferError::Rejected {
                        code: crate::manager_transfer::CommandRejectionCode::StaleAppointment,
                        ..
                    } => {}
                    other => panic!("期望 stale_appointment，实际 {other:?}"),
                }
                Ok::<(), crate::manager_transfer::TransferError>(())
            },
            || crate::manager_transfer::TransferError::CorruptScopeHead {
                scope_key: "project:project-1".to_string(),
                detail: "写连接互斥量中毒".to_string(),
            },
        )
        .expect("旧票拒绝路径应可审计");

        let endpoint = EndpointRequest {
            request: crate::http_router::Request::new(
                "GET",
                "/api/v1/projects/project-1/management-appointments",
            ),
            params: vec![("id", "project-1".to_string())],
            subject: None,
        };
        let (status, view) = json_of(read_management_appointments(&server, endpoint).unwrap());
        assert_eq!(status, 200);
        assert_eq!(view["scope"], "project:project-1");
        assert_eq!(view["authority_epoch"], 3);
        assert_eq!(view["current_appointment_id"], second["appointment_id"]);
        assert_eq!(view["appointments"].as_array().map(Vec::len), Some(2));
    }

    /// 负责人任命不是任何人可做：没有作用域 ManageScope 时拒绝且不写数据库。
    #[test]
    fn management_appointment_requires_manage_scope() {
        let (server, port) = writable_mount();
        let reply = appoint_manager(
            &server,
            post_endpoint(
                "/api/v1/management-appointments",
                Vec::new(),
                serde_json::json!({
                    "project_id": "project-1",
                    "manager_agent_id": "agent-a",
                    "grant_ref": "grant:x",
                    "commands": ["read_status"],
                }),
            ),
        )
        .expect("403 是普通 JSON 响应，不是传输错误");
        let (status, value) = json_of(reply);
        assert_eq!(status, 403);
        assert_eq!(value["error"], "BOD_SCOPE_DENIED");
        assert_eq!(count_rows(&port, "management_appointments"), 0);
    }

    /// 渠道登记/撤销：路径只在 register 时采身份；撤销只按 id；无管理权 403。
    #[test]
    fn file_channel_endpoint_registers_revokes_and_rejects_bad_shapes() {
        let stamp = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or(0);
        let dir = std::env::temp_dir().join(format!(
            "bod-channel-endpoint-{}-{stamp}",
            std::process::id()
        ));
        std::fs::create_dir_all(&dir).expect("目的地目录应可建");
        let path = dir.to_str().expect("临时目录是 UTF-8").to_string();

        let (server, port) = writable_mount();
        grant_manage_scope(&port, "user-dev", Some("project-1"));
        let ask = |operation: &str, channel: &str, with_path: Option<&str>| {
            let mut body = serde_json::json!({
                "operation": operation,
                "project_id": "project-1",
                "channel_id": channel,
            });
            if let Some(path) = with_path {
                body["path"] = serde_json::json!(path);
            }
            apply_file_channel(
                &server,
                post_endpoint("/api/v1/file-channels", Vec::new(), body),
            )
        };

        // 登记 → registered，目录身份落库
        match ask("register", "ch-a", Some(&path)) {
            Ok(Reply::Json { status, value }) => {
                assert_eq!(status, 200);
                assert_eq!(value["status"], "registered");
                assert_eq!(value["channel_id"], "ch-a");
            }
            _ => panic!("登记应返回普通 JSON 响应"),
        }
        assert_eq!(count_rows(&port, "file_upload_channels"), 1);

        // 重复登记同目录 → replay，不产生第二行
        match ask("register", "ch-a", Some(&path)) {
            Ok(Reply::Json { status, value }) => {
                assert_eq!(status, 200);
                assert_eq!(value["status"], "replay");
            }
            _ => panic!("重复登记应重放"),
        }
        assert_eq!(count_rows(&port, "file_upload_channels"), 1);

        // register 缺 path、revoke 带 path 都是 422，且不写行
        let missing = match ask("register", "ch-b", None) {
            Err(err) => err,
            Ok(_) => panic!("register 缺 path 必须拒绝"),
        };
        assert_eq!(
            (missing.status, missing.code),
            (422, "BOD_CHANNEL_PATH_REQUIRED")
        );
        let with_path = match ask("revoke", "ch-a", Some(&path)) {
            Err(err) => err,
            Ok(_) => panic!("revoke 带 path 必须拒绝"),
        };
        assert_eq!(
            (with_path.status, with_path.code),
            (422, "BOD_CHANNEL_PATH_NOT_ALLOWED")
        );

        // 撤销 → revoked；再撤销 → replay
        match ask("revoke", "ch-a", None) {
            Ok(Reply::Json { value, .. }) => assert_eq!(value["status"], "revoked"),
            _ => panic!("撤销应成功"),
        }
        match ask("revoke", "ch-a", None) {
            Ok(Reply::Json { value, .. }) => assert_eq!(value["status"], "replay"),
            _ => panic!("重复撤销应重放"),
        }
        // 未登记渠道 → 404；与「不存在」同答
        let absent = match ask("revoke", "ch-missing", None) {
            Err(err) => err,
            Ok(_) => panic!("未登记渠道必须拒绝"),
        };
        assert_eq!(
            (absent.status, absent.code),
            (404, "BOD_CHANNEL_NOT_REGISTERED")
        );

        // 无 ManageScope → 403，且渠道行数不变
        let (server_denied, port_denied) = writable_mount();
        let denied = match apply_file_channel(
            &server_denied,
            post_endpoint(
                "/api/v1/file-channels",
                Vec::new(),
                serde_json::json!({
                    "operation": "register",
                    "project_id": "project-1",
                    "channel_id": "ch-denied",
                    "path": path,
                }),
            ),
        ) {
            Err(err) => err,
            Ok(_) => panic!("无 ManageScope 必须拒绝"),
        };
        assert_eq!((denied.status, denied.code), (403, "BOD_CHANNEL_DENIED"));
        assert_eq!(count_rows(&port_denied, "file_upload_channels"), 0);

        let _ = std::fs::remove_dir_all(&dir);
    }

    /// 档位命令的宿主入口：本地校验泄漏到接口时用稳定码 + 完整说明，而不是只给一个 422。
    #[test]
    fn tier_decision_endpoint_reports_unknown_facts_with_a_message() {
        let (server, _port) = writable_mount();
        let endpoint = post_endpoint(
            "/api/v1/tier-decisions",
            Vec::new(),
            serde_json::json!({
                "issue_uid": "issue-1",
                "observation_window": "window-1",
                "fired": ["counter-evidance"],
            }),
        );
        match decide_tier(&server, endpoint) {
            Ok(Reply::Json { status, value }) => {
                assert_eq!(status, 422);
                assert_eq!(value["error"], "TIER_UNKNOWN_TRIGGER");
                assert!(
                    value["message"]
                        .as_str()
                        .unwrap_or_default()
                        .contains("未知的触发事实"),
                    "应说明是哪个事实名错了：{value}"
                );
            }
            _ => panic!("未知触发事实应返回 422 JSON"),
        }
    }

    /// 成员登记是管理权入口：没授权的人打这条路由必须 403，且一行都不写。
    #[test]
    fn http_member_registration_requires_manage_scope() {
        let (server, port) = writable_mount();
        let before = count_rows(&port, "project_members");
        let endpoint = post_endpoint(
            "/api/v1/projects/project-1/members",
            vec![("id", "project-1".to_string())],
            serde_json::json!({"principal_id": "user-new"}),
        );
        let err = match register_project_member(&server, endpoint) {
            Ok(_) => panic!("非管理者必须被拒"),
            Err(err) => err,
        };
        assert_eq!(err.status, 403, "管理权被拒不是 422");
        assert_eq!(err.code, "BOD_SCOPE_DENIED");
        assert_eq!(
            count_rows(&port, "project_members"),
            before,
            "被拒不得留下成员行"
        );
    }

    /// 登记落库、重放不再推进修订、审计只有一行。
    #[test]
    fn http_member_registration_lands_and_replays_as_unchanged() {
        let (server, port) = writable_mount();
        grant_manage_scope(&port, "user-dev", Some("project-1"));
        let body = serde_json::json!({"principal_id": "user-new"});

        let first = register_project_member(
            &server,
            post_endpoint(
                "/api/v1/projects/project-1/members",
                vec![("id", "project-1".to_string())],
                body.clone(),
            ),
        )
        .expect("管理者登记应受理");
        let (status, value) = json_of(first);
        assert_eq!(status, 200);
        assert_eq!(value["outcome"], "registered");
        assert_eq!(value["changed"], true);
        assert_eq!(value["revision"], 1);
        assert_eq!(count_rows(&port, "project_members"), 2);

        // 同请求再来一次：目标状态已经成立，不推进修订、不写第二条审计。
        let replay = register_project_member(
            &server,
            post_endpoint(
                "/api/v1/projects/project-1/members",
                vec![("id", "project-1".to_string())],
                body,
            ),
        )
        .expect("在职重放不是失败");
        let (status, value) = json_of(replay);
        assert_eq!(status, 200);
        assert_eq!(value["outcome"], "unchanged");
        assert_eq!(value["changed"], false);
        assert!(
            value.get("revision").is_none(),
            "未变化不应回一个修订：{value}"
        );
        assert_eq!(count_rows(&port, "project_members"), 2);
        assert_eq!(
            count_rows(&port, "audit_events"),
            1,
            "在职重放不得追加第二条审计"
        );
    }

    /// 停用之后，下一次 StageFacts 装配不再把该主体当成员。
    ///
    /// 断言读的是**事实装配**而不是 `project_members.active`：把列更新了但事实装配
    /// 还在用旧快照，是这条路径最容易出的错，而只看列是看不出来的。
    #[test]
    fn http_member_deactivation_removes_the_principal_from_stage_facts() {
        use crate::membership::MembershipOp;

        let (server, port) = writable_mount();
        grant_manage_scope(&port, "user-dev", Some("project-1"));
        let registered = register_project_member(
            &server,
            post_endpoint(
                "/api/v1/projects/project-1/members",
                vec![("id", "project-1".to_string())],
                serde_json::json!({"principal_id": "user-new", "principal_kind": "agent"}),
            ),
        )
        .expect("管理者登记应受理");
        assert_eq!(json_of(registered).1["outcome"], "registered");
        let principal = crate::domain::DomainId::new("user-new");
        let facts_of = || {
            port.with_store_mut(|store| {
                store
                    .stage_facts("company-1", &principal)
                    .map_err(crate::store::StoreError::Facts)
            })
            .expect("事实应可装配")
        };
        let is_member = |facts: &crate::authorization::StageFacts| {
            facts
                .members
                .iter()
                .any(|(project_id, id)| project_id == "project-1" && *id == principal)
        };
        assert!(is_member(&facts_of()), "登记后事实装配应看到成员");

        let deactivated = deactivate_project_member(
            &server,
            delete_endpoint(
                "/api/v1/projects/project-1/members/user-new",
                vec![
                    ("id", "project-1".to_string()),
                    ("principal", "user-new".to_string()),
                ],
            ),
        )
        .expect("管理者停用应受理");
        let (status, value) = json_of(deactivated);
        assert_eq!(status, 200);
        assert_eq!(value["outcome"], "deactivated");
        assert_eq!(value["changed"], true);
        assert!(
            !is_member(&facts_of()),
            "停用后事实装配不得再把该主体当成员"
        );
        // 命令层确实走的是 Deactivate，不是靠删行实现的。
        let _ = MembershipOp::Deactivate;
    }

    /// 发布操作人：登记后名单生效，停用后即使保留行也不再算数。
    #[test]
    fn http_release_operator_registration_and_deactivation_move_the_roster() {
        let (server, port) = writable_mount();
        grant_manage_scope(&port, "user-dev", None);
        let registered = register_release_operator(
            &server,
            post_endpoint(
                "/api/v1/release-operators",
                Vec::new(),
                serde_json::json!({"principal_id": "user-dev"}),
            ),
        )
        .expect("公司范围管理者登记应受理");
        let (status, value) = json_of(registered);
        assert_eq!(status, 200);
        assert_eq!(value["outcome"], "registered");
        assert_eq!(count_rows(&port, "release_operators"), 1);

        let deactivated = deactivate_release_operator(
            &server,
            delete_endpoint(
                "/api/v1/release-operators/user-dev",
                vec![("principal", "user-dev".to_string())],
            ),
        )
        .expect("停用应受理");
        let (status, value) = json_of(deactivated);
        assert_eq!(status, 200);
        assert_eq!(value["outcome"], "deactivated");
        assert_eq!(
            count_rows(&port, "release_operators WHERE active = 1"),
            0,
            "停用必须让名单在下一轮判定里失效"
        );
    }

    fn json_of(reply: Reply) -> (u16, serde_json::Value) {
        match reply {
            Reply::Json { status, value } => (status, value),
            Reply::Upgrade { .. } | Reply::Bytes { .. } => panic!("写操作产出的是普通响应"),
        }
    }

    /// 设备签署请求体。默认「配对过、生物识别确认、密钥未撤权、签的是甲」，
    /// 各用例只改自己关心的那一格。
    fn signoff_body(
        customer_id: &str,
        artifact_digest: &str,
        revision: u64,
        receipt_id: &str,
    ) -> serde_json::Value {
        serde_json::json!({
            "target": {"customer_id": customer_id, "environment": "prod"},
            "device_id": "device-mobile-1",
            "key_id": "key-t5",
            "artifact_digest": artifact_digest,
            "revision": revision,
            "receipt_id": receipt_id,
            "signed_at_ms": 6_000,
            "biometric_confirmed": true,
            "key_revoked": false
        })
    }

    fn post_signoff(
        server: &HostServer,
        tracking_id: &str,
        body: serde_json::Value,
    ) -> Result<(u16, serde_json::Value), RouteError> {
        record_tracking_signoff(
            server,
            post_endpoint(
                &format!("/api/v1/delivery-tracking/{tracking_id}/signoffs"),
                vec![("id", tracking_id.to_string())],
                body,
            ),
        )
        .map(json_of)
    }

    fn count_rows(port: &crate::store::read_port::StoreTrackingRead, table: &str) -> i64 {
        port.with_store_mut(|store| {
            store
                .read_connection()
                .query_row(&format!("SELECT COUNT(*) FROM {table}"), [], |row| {
                    row.get(0)
                })
                .map_err(crate::store::StoreError::Sql)
        })
        .expect("计数应可读")
    }

    fn import_json(
        server: &HostServer,
        body: serde_json::Value,
    ) -> Result<(u16, serde_json::Value), RouteError> {
        import_tracking(
            server,
            post_endpoint("/api/v1/delivery-tracking/imports", Vec::new(), body),
        )
        .map(json_of)
    }

    fn get_json(server: &HostServer, tracking_id: &str) -> serde_json::Value {
        let endpoint = EndpointRequest {
            request: crate::http_router::Request::new(
                "GET",
                &format!("/api/v1/delivery-tracking/{tracking_id}"),
            ),
            params: vec![("id", tracking_id.to_string())],
            subject: None,
        };
        json_of(read_tracking(server, endpoint).expect("导入后应可读")).1
    }

    fn link_body(work_package: &str, expected_version: u64, key: &str) -> serde_json::Value {
        serde_json::json!({
            "work_package_revision": work_package,
            "targets": [],
            "expected_version": expected_version,
            "idempotency_key": key
        })
    }

    /// 同键同载荷重放返回首次跟踪项，不建第二条。
    #[test]
    fn http_import_replays_the_first_tracking_item() {
        let (server, port) = writable_mount();
        let (status, first) = import_json(&server, import_body()).expect("首次导入应成功");
        assert_eq!(status, 200);
        assert_eq!(first["created"], true);
        let tracking_id = first["tracking_id"]
            .as_str()
            .expect("首次导入返回跟踪项")
            .to_string();

        let (status, replay) = import_json(&server, import_body()).expect("同键重放应成功");
        assert_eq!(status, 200);
        assert_eq!(
            replay["tracking_id"].as_str(),
            Some(tracking_id.as_str()),
            "重放必须交回首次跟踪项"
        );
        assert_eq!(replay["created"], false, "重放不得声称本次新建：{replay}");
        assert_eq!(count_rows(&port, "delivery_tracking"), 1);
        assert_eq!(count_rows(&port, "delivery_command_receipts"), 1);
    }

    /// 同键换载荷是冲突，不是第二条导入。
    #[test]
    fn http_import_rejects_the_same_key_with_another_payload() {
        let (server, port) = writable_mount();
        import_json(&server, import_body()).expect("首次导入应成功");
        let mut other = import_body();
        other["source"]["object_id"] = serde_json::json!("PR_other");
        let err = match import_json(&server, other) {
            Err(err) => err,
            Ok((_, value)) => panic!("同键异载荷不得受理：{value}"),
        };
        assert_eq!(err.status, 409);
        assert_eq!(err.code, "IDEMPOTENCY_KEY_REUSED_WITH_OTHER_PAYLOAD");
        assert_eq!(count_rows(&port, "delivery_tracking"), 1);
        assert_eq!(count_rows(&port, "delivery_command_receipts"), 1);
    }

    /// 过期 `expected_version` 什么都不写：工作包、版本、回执都保持拒绝前的样子。
    #[test]
    fn http_link_stale_expected_version_writes_nothing() {
        let (server, port) = writable_mount();
        let (_, imported) = import_json(&server, import_body()).expect("导入应成功");
        let tracking_id = imported["tracking_id"]
            .as_str()
            .expect("导入返回跟踪项")
            .to_string();
        let version = get_json(&server, &tracking_id)["version"]
            .as_u64()
            .expect("视图带当前版本");

        let post_link = |work_package: &str, expected: u64, key: &str| {
            append_tracking_link(
                &server,
                post_endpoint(
                    &format!("/api/v1/delivery-tracking/{tracking_id}/links"),
                    vec![("id", tracking_id.clone())],
                    link_body(work_package, expected, key),
                ),
            )
        };

        let (status, linked) =
            json_of(post_link("wp-17", version, "k-link-1").expect("首次关联应成功"));
        assert_eq!(status, 200);
        assert_eq!(linked["appended"], true);
        let after = linked["version"].as_u64().expect("关联返回新版本");
        assert!(after > version, "追加成功必须推进版本：{linked}");

        let err = match post_link("wp-99", version, "k-link-stale") {
            Err(err) => err,
            Ok(reply) => panic!("过期版本不得受理：{:?}", json_of(reply)),
        };
        assert_eq!(err.status, 409);
        assert_eq!(err.code, "LINK_VERSION_CONFLICT");

        let view = server
            .tracking_read()
            .expect("已装配读端口")
            .tracking_view("company-1", &tracking_id)
            .expect("读视图")
            .expect("跟踪项仍在");
        assert_eq!(view.tracking.resource_version, after as i64);
        assert_eq!(view.work_packages.len(), 1, "被拒的工作包不得留下");
        assert_eq!(view.work_packages[0].work_package_revision, "wp-17");
        assert_eq!(
            count_rows(&port, "delivery_command_receipts"),
            2,
            "被拒绝的关联不得留下回执（导入 1 + 首次关联 1）"
        );
    }

    /// HTTP 写下的回执，CLI 同源入口（`UnitOfWork::import_delivery_source`）能重放。
    /// 5.x 才把 CLI 改成打宿主；在此之前两条入口已经共享同一张回执表。
    #[test]
    fn cli_import_replays_the_http_receipt() {
        let (server, port) = writable_mount();
        let (_, first) = import_json(&server, import_body()).expect("HTTP 首次导入");
        let tracking_id = first["tracking_id"]
            .as_str()
            .expect("HTTP 导入返回跟踪项")
            .to_string();

        let command = crate::delivery_source::ImportSourceCommand {
            idempotency_key: "k-http-1".to_string(),
            company_id: "company-1".to_string(),
            project_id: "project-1".to_string(),
            connection_id: "gh-1".to_string(),
            object_type: Some("pull-request".to_string()),
            provider_object_id: Some("PR_kw318".to_string()),
            locator: "acme/web#318".to_string(),
            title: "acme/web#318".to_string(),
            requirement: "登录偶发 500".to_string(),
            owner_id: "user-dev".to_string(),
            // 与 `import_body()` 的目标一致：同键同载荷才算重放，改目标就是另一条命令。
            targets: vec![TargetRef {
                customer_id: "acme".to_string(),
                environment: "prod".to_string(),
                deployment_unit: None,
            }],
            source_revision: None,
            new_tracking_id: String::new(),
            new_source_id: String::new(),
            new_candidate_id: String::new(),
            imported_by: "user-dev".to_string(),
            correlation_id: "cli-replay".to_string(),
            decided_at: "2026-11-29T12:00:00Z".to_string(),
        }
        .with_derived_ids();
        let outcome = port
            .with_store_mut(|store| {
                let uow = store.transaction()?;
                let outcome = uow.import_delivery_source(&command, 2_000)?;
                uow.commit()?;
                Ok(outcome)
            })
            .expect("CLI 同源入口应命中 HTTP 回执");
        assert!(outcome.replayed, "同键同载荷必须是重放：{outcome:?}");
        assert_eq!(outcome.tracking_id.as_deref(), Some(tracking_id.as_str()));
        assert_eq!(count_rows(&port, "delivery_tracking"), 1);
        assert_eq!(count_rows(&port, "delivery_command_receipts"), 1);
    }

    const CHANNEL: &str = "channel-acme";

    fn dest_dir() -> std::path::PathBuf {
        static NEXT: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
        let path = std::env::temp_dir().join(format!(
            "bod-http-dispatch-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed)
        ));
        std::fs::create_dir(&path).expect("目的地目录应可创建");
        path
    }

    fn dest_names(dir: &std::path::Path) -> Vec<String> {
        let mut names: Vec<String> = std::fs::read_dir(dir)
            .expect("目的地应可读")
            .filter_map(|entry| entry.ok())
            .map(|entry| entry.file_name().to_string_lossy().into_owned())
            .filter(|name| !name.starts_with('.'))
            .collect();
        names.sort();
        names
    }

    fn writable_dispatch_mount(
        dest: &std::path::Path,
    ) -> (
        HostServer,
        std::sync::Arc<crate::store::read_port::StoreTrackingRead>,
    ) {
        let store = crate::store::SqliteStore::in_memory(&config()).expect("内存库应可打开");
        store
            .execute_batch_for_test(
                "INSERT INTO delivery_tracking (
                     tracking_id, company_id, project_id, title, resource_version,
                     created_at_ms, updated_at_ms)
                 VALUES ('tracking-1', 'company-1', 'project-1', '客户 A 的修复', 1, 1000, 1000);
                 INSERT INTO delivery_targets (
                     target_id, company_id, tracking_id, customer_id, environment,
                     acceptance, switch_state, population_known, created_at_ms, updated_at_ms)
                 VALUES ('target-a', 'company-1', 'tracking-1', 'customer-a', 'prod',
                         '验收条款', 'synced', 1, 1000, 1000);
                 INSERT INTO delivery_observations (
                     observation_id, company_id, tracking_id, target_id, kind, source_kind,
                     source_ref, revision, actor_id, authorized, observed_at, observed_at_ms,
                     recorded_at_ms)
                 VALUES ('obs-a', 'company-1', 'tracking-1', 'target-a', 'deployment', 'connector',
                         'conn-a', 'rev-a', 'user-dev', 1, '2026-11-20T00:00:00Z', 1000, 1000);
                 INSERT INTO project_members (
                     company_id, project_id, principal_id, kind, revision, active, updated_at_ms)
                 VALUES ('company-1', 'project-1', 'user-dev', 'user', 1, 1, 1000);
                 INSERT INTO release_operators (
                     company_id, principal_id, revision, active, updated_at_ms)
                 VALUES ('company-1', 'user-dev', 1, 1, 1000);
                 INSERT INTO grants (
                     principal_id, company_id, project_id, permission, revision, active)
                 VALUES ('user-dev', 'company-1', 'project-1', 'ManageScope', 1, 1);",
            )
            .expect("发送夹具应写入");
        let descriptor = std::env::temp_dir().join(format!(
            "bod-delivery-api-dispatch-{}-{}.json",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map(|d| d.as_nanos())
                .unwrap_or(0)
        ));
        let port = std::sync::Arc::new(crate::store::read_port::StoreTrackingRead::new(store));
        register_local_channel(&port, dest);
        let server = HostServer::bind("127.0.0.1:0", &descriptor, 0)
            .expect("应可绑定")
            .with_writable_delivery(port.clone(), port.clone(), actor("user-dev"));
        (server, port)
    }

    /// 登记一条本地文件渠道：目的地身份绑定在登记这一刻的目录上。
    ///
    /// 抽成函数不是为了少写几行——V01 要证明「经已登记渠道分发」，而登记这一步
    /// 在分发夹具与 V01 夹具里必须**完全同一套**，否则两边测的就不是同一条渠道。
    fn register_local_channel(
        port: &crate::store::read_port::StoreTrackingRead,
        dest: &std::path::Path,
    ) {
        port.with_store_mut(|store| {
            let principal = crate::authorization::Principal {
                id: crate::domain::DomainId::new("user-dev"),
                kind: crate::authorization::PrincipalKind::User,
                claimed_roles: Vec::new(),
            };
            let scope = crate::domain::Scope {
                company_id: crate::domain::DomainId::new("company-1"),
                project_id: Some(crate::domain::DomainId::new("project-1")),
                issue_id: None,
            };
            let command = crate::file_upload_channel::FileChannelCommand {
                scope: &scope,
                channel_id: CHANNEL,
                actor: &principal,
                correlation_id: "corr-register",
                at: "2026-11-29T12:00:00Z",
                at_ms: 1,
            };
            let observation = crate::repository_identity::DirectoryObservation::capture(dest)
                .expect("目的地应可观察");
            let result = store
                .register_file_upload_channel(&command, &observation)
                .expect("渠道应可登记");
            assert!(matches!(
                result,
                crate::file_upload_channel::FileChannelMutation::Registered
                    | crate::file_upload_channel::FileChannelMutation::Replay
            ));
            Ok(())
        })
        .expect("渠道登记应成功");
    }

    fn dispatch_body() -> serde_json::Value {
        serde_json::json!({
            "project_id": "project-1",
            "channel_id": CHANNEL
        })
    }

    fn dispatch_json(
        server: &HostServer,
        intent: &str,
        body: serde_json::Value,
    ) -> Result<(u16, serde_json::Value), RouteError> {
        dispatch_tracking_send(
            server,
            post_endpoint(
                &format!("/api/v1/delivery-send-intents/{intent}/dispatch"),
                vec![("id", intent.to_string())],
                body,
            ),
        )
        .map(json_of)
    }

    /// 只走草稿这一步。受理点取证要在「草稿已在、意图还没建」的中间态撤权，
    /// 所以「存草稿」与「发送」必须能分开调——复制一份草稿请求就成了第二条路径。
    fn draft_only(server: &HostServer) -> (String, u64, String) {
        draft_with_text(server, "已修复")
    }

    /// 同一份草稿（同 target / purpose / 证据修订）换正文再存一次。
    ///
    /// 产品没有单独的「编辑草稿」端点：重复保存同一份草稿就是它的编辑方式，
    /// 存储层据此在同一个 `draft_id` 上把 `revision` 加一。用它造「审签之后
    /// 内容又被人改了」才是产品路径；直接改库里的修订号是测试替产品编事实。
    fn draft_with_text(server: &HostServer, text: &str) -> (String, u64, String) {
        let (status, draft) = json_of(
            create_tracking_draft(
                server,
                post_endpoint(
                    "/api/v1/feedback-receipts/tracking-1/drafts",
                    vec![("id", "tracking-1".to_string())],
                    serde_json::json!({
                        "target": {"customer_id": "customer-a", "environment": "prod"},
                        "purpose": "fixed-notice",
                        "evidence_revision": "",
                        "references": [],
                        "gaps": [],
                        "text": text
                    }),
                ),
            )
            .expect("草稿应可保存"),
        );
        assert_eq!(status, 200, "{draft}");
        (
            draft["draft_id"].as_str().expect("草稿 ID").to_string(),
            draft["revision"].as_u64().expect("草稿修订"),
            draft["evidence_revision"]
                .as_str()
                .expect("证据修订")
                .to_string(),
        )
    }

    fn send_draft_json(
        server: &HostServer,
        draft_id: &str,
        revision: u64,
        evidence: &str,
        key: &str,
    ) -> Result<(u16, serde_json::Value), RouteError> {
        send_tracking_draft(
            server,
            post_endpoint(
                &format!("/api/v1/feedback-receipts/tracking-1/drafts/{draft_id}/send"),
                vec![
                    ("id", "tracking-1".to_string()),
                    ("draft_id", draft_id.to_string()),
                ],
                serde_json::json!({
                    "text_revision": revision,
                    "evidence_revision": evidence,
                    "target_channel": CHANNEL,
                    "idempotency_key": key
                }),
            ),
        )
        .map(json_of)
    }

    fn draft_then_send(server: &HostServer) -> String {
        let (draft_id, revision, evidence) = draft_only(server);
        let (status, sent) = send_draft_json(server, &draft_id, revision, &evidence, "k-send-1")
            .expect("发送应受理");
        assert_eq!(status, 200, "{sent}");
        assert_eq!(sent["delivery_status"], "unknown");
        sent["send_intent_id"]
            .as_str()
            .expect("意图 ID")
            .to_string()
    }

    /// 写宿主按已登记目录写出正文；请求里没有路径或字节。
    #[test]
    fn http_dispatch_writes_the_registered_dest_file() {
        let dest = dest_dir();
        let (server, _port) = writable_dispatch_mount(&dest);
        let intent = draft_then_send(&server);
        let (status, receipt) =
            dispatch_json(&server, &intent, dispatch_body()).expect("外调应成功");
        assert_eq!(status, 200, "{receipt}");
        assert_eq!(receipt["replayed"], false);
        assert_eq!(receipt["delivery_status"], "confirmed");
        assert_eq!(receipt["outbound_calls"], 1);
        let expected = format!("{intent}.txt");
        assert_eq!(receipt["dest_file"].as_str(), Some(expected.as_str()));
        let body = std::fs::read_to_string(dest.join(format!("{intent}.txt"))).expect("应写出文件");
        assert_eq!(body, "已修复");
        let _ = std::fs::remove_dir_all(&dest);
    }

    /// 请求体带 path / bytes 是未知字段，422，目的地零文件。
    #[test]
    fn http_dispatch_rejects_path_or_bytes_in_the_body() {
        let dest = dest_dir();
        let (server, _port) = writable_dispatch_mount(&dest);
        let intent = draft_then_send(&server);
        let err = match dispatch_json(
            &server,
            &intent,
            serde_json::json!({
                "project_id": "project-1",
                "channel_id": CHANNEL,
                "path": dest.to_string_lossy(),
                "bytes": "sneak"
            }),
        ) {
            Err(err) => err,
            Ok((_, value)) => panic!("不得受理带路径或字节的外调：{value}"),
        };
        assert_eq!(err.status, 422);
        assert_eq!(err.code, "BOD_INVALID_ARGUMENT");
        assert!(
            dest_names(&dest).is_empty(),
            "被拒时不得写出：{:?}",
            dest_names(&dest)
        );
        let _ = std::fs::remove_dir_all(&dest);
    }

    /// T04 第一时点：受理点自己就挡住了——撤权发生在「草稿已在、意图还没建」之间。
    ///
    /// 与第二时点（`http_dispatch_after_revoke_writes_no_dest_file`）配成一对：两处都挡，
    /// 但**不是同一个码**。受理点的拒绝由 `StageRequirement::Release` 给出
    /// （`SEND_NOT_RELEASE_OPERATOR`），外调点的拒绝由已登记渠道的发布操作人名单给出
    /// （`FILE_UPLOAD_UNAUTHORIZED`）。两处共用一个码，事后翻审计就分不清
    /// 「根本没受理」和「受理了但没发出去」——这两件事的下一步完全不同。
    #[test]
    fn send_after_revoke_creates_no_intent_and_writes_no_dest_file() {
        let dest = dest_dir();
        let (server, port) = writable_dispatch_mount(&dest);
        let (draft_id, revision, evidence) = draft_only(&server);
        port.with_store_mut(|store| {
            store.execute_batch_for_test(
                "UPDATE release_operators SET active = 0 WHERE company_id = 'company-1'",
            )
        })
        .expect("撤权应可写入");

        let err = match send_draft_json(&server, &draft_id, revision, &evidence, "k-accept-denied")
        {
            Err(err) => err,
            Ok((_, value)) => panic!("撤权后不得受理发送：{value}"),
        };
        assert_eq!(err.status, 403);
        assert_eq!(err.code, "SEND_NOT_RELEASE_OPERATOR");
        assert!(
            dest_names(&dest).is_empty(),
            "受理点被拒时不得写出：{:?}",
            dest_names(&dest)
        );
        assert_eq!(
            count_rows(&port, "delivery_send_intents"),
            0,
            "受理点被拒时一行意图都不该有"
        );

        // 被拒那一次不能留下幂等记录。换个 key 能再发不算证据（本来就没人占这个 key）；
        // 只有**同一个 key** 重放时 `replayed=false` 才说明前一次真的什么都没写。
        port.with_store_mut(|store| {
            store.execute_batch_for_test(
                "UPDATE release_operators SET active = 1 WHERE company_id = 'company-1'",
            )
        })
        .expect("恢复权限应可写入");
        let (status, sent) =
            send_draft_json(&server, &draft_id, revision, &evidence, "k-accept-denied")
                .expect("恢复后应可受理");
        assert_eq!(status, 200, "{sent}");
        assert_eq!(sent["replayed"], false, "被拒那次不该留下幂等记录");
        assert_eq!(
            count_rows(&port, "delivery_send_intents"),
            1,
            "恢复后只应有一条意图"
        );
        let intent = sent["send_intent_id"]
            .as_str()
            .expect("意图 ID")
            .to_string();
        let (status, receipt) =
            dispatch_json(&server, &intent, dispatch_body()).expect("外调应成功");
        assert_eq!(status, 200, "{receipt}");
        assert_eq!(
            dest_names(&dest),
            vec![format!("{intent}.txt")],
            "恢复后这一条正好写出一个文件"
        );
        let _ = std::fs::remove_dir_all(&dest);
    }

    /// T04 第二时点：入队后撤发布权，外调阻断，目的地零文件，意图仍可查。
    #[test]
    fn http_dispatch_after_revoke_writes_no_dest_file() {
        let dest = dest_dir();
        let (server, port) = writable_dispatch_mount(&dest);
        let intent = draft_then_send(&server);
        port.with_store_mut(|store| {
            store.execute_batch_for_test(
                "UPDATE release_operators SET active = 0 WHERE company_id = 'company-1'",
            )
        })
        .expect("撤权应可写入");
        let err = match dispatch_json(&server, &intent, dispatch_body()) {
            Err(err) => err,
            Ok((_, value)) => panic!("撤权后不得外调：{value}"),
        };
        assert_eq!(err.status, 403);
        assert_eq!(err.code, "FILE_UPLOAD_UNAUTHORIZED");
        assert!(
            dest_names(&dest).is_empty(),
            "撤权后零写入：{:?}",
            dest_names(&dest)
        );
        assert_eq!(
            port.with_store_mut(|store| {
                store
                    .read_connection()
                    .query_row(
                        "SELECT status FROM delivery_send_intents WHERE send_intent_id = ?1",
                        [&intent],
                        |row| row.get::<_, String>(0),
                    )
                    .map_err(crate::store::StoreError::Sql)
            })
            .expect("意图应仍可查"),
            "prepared"
        );
        let _ = std::fs::remove_dir_all(&dest);
    }

    /// 零写入的拒绝要在宿主里留一行 denied，并沿用命令自己的关联 ID。
    ///
    /// 撤权后的外调不是「参数写错了」：它是「这件事现在不许做」。拒绝只回一个 403
    /// 而不留痕，事后就答不出「谁在什么时候被挡在门外」。
    #[test]
    fn a_rejected_upload_leaves_a_denial_audit_in_the_host() {
        let dest = dest_dir();
        let (server, port) = writable_dispatch_mount(&dest);
        let intent = draft_then_send(&server);
        port.with_store_mut(|store| {
            store.execute_batch_for_test(
                "UPDATE release_operators SET active = 0 WHERE company_id = 'company-1'",
            )
        })
        .expect("撤权应可写入");

        let err = match dispatch_json(
            &server,
            &intent,
            serde_json::json!({
                "project_id": "project-1",
                "channel_id": CHANNEL,
                "correlation_id": "corr-upload-rejected",
                "decided_at": "2026-11-30T09:00:00Z"
            }),
        ) {
            Err(err) => err,
            Ok((_, value)) => panic!("撤权后不得外调：{value}"),
        };
        assert_eq!(err.status, 403);
        assert_eq!(err.code, "FILE_UPLOAD_UNAUTHORIZED");
        assert!(
            dest_names(&dest).is_empty(),
            "被拒时不得写出：{:?}",
            dest_names(&dest)
        );

        let rows: Vec<String> = port
            .with_store_mut(|store| {
                let mut statement = store
                    .read_connection()
                    .prepare(
                        "SELECT decision || '|' || basis || '|' || correlation_id
                         FROM audit_events WHERE action = 'upload-file'",
                    )
                    .map_err(crate::store::StoreError::Sql)?;
                let rows = statement
                    .query_map([], |row| row.get::<_, String>(0))
                    .map_err(crate::store::StoreError::Sql)?;
                rows.collect::<Result<Vec<_>, _>>()
                    .map_err(crate::store::StoreError::Sql)
            })
            .expect("审计应可读");
        assert_eq!(
            rows,
            vec!["denied|upload-file:FILE_UPLOAD_UNAUTHORIZED|corr-upload-rejected".to_string()],
            "零写入的拒绝要留一行审计，并沿用调用方给的关联 ID"
        );
        let _ = std::fs::remove_dir_all(&dest);
    }

    /// T04 第二时点：入队后证据变化，外调阻断并转待重审，目的地零文件。
    #[test]
    fn http_dispatch_after_evidence_change_writes_no_dest_file() {
        let dest = dest_dir();
        let (server, port) = writable_dispatch_mount(&dest);
        let intent = draft_then_send(&server);
        port.with_store_mut(|store| {
            store.execute_batch_for_test(
                "INSERT INTO delivery_observations (
                     observation_id, company_id, tracking_id, target_id, kind, source_kind,
                     source_ref, revision, actor_id, authorized, observed_at, observed_at_ms,
                     recorded_at_ms)
                 VALUES ('obs-rollback', 'company-1', 'tracking-1', 'target-a', 'rollback',
                         'connector', 'conn-a', '', 'user-dev', 1, '2026-11-29T13:00:00Z',
                         3000, 3000);",
            )
        })
        .expect("回滚观察应可追加");
        let err = match dispatch_json(&server, &intent, dispatch_body()) {
            Err(err) => err,
            Ok((_, value)) => panic!("证据变化后不得外调：{value}"),
        };
        assert_eq!(err.status, 409);
        assert_eq!(err.code, "SEND_BLOCKED");
        assert!(
            dest_names(&dest).is_empty(),
            "证据变化后零写入：{:?}",
            dest_names(&dest)
        );
        assert_eq!(
            port.with_store_mut(|store| {
                store
                    .read_connection()
                    .query_row(
                        "SELECT status FROM delivery_send_intents WHERE send_intent_id = ?1",
                        [&intent],
                        |row| row.get::<_, String>(0),
                    )
                    .map_err(crate::store::StoreError::Sql)
            })
            .expect("意图应转为待重审"),
            "pending-review"
        );
        assert_eq!(
            port.with_store_mut(|store| {
                store
                    .read_connection()
                    .query_row("SELECT status FROM delivery_drafts", [], |row| {
                        row.get::<_, String>(0)
                    })
                    .map_err(crate::store::StoreError::Sql)
            })
            .expect("草稿应转为待重审"),
            "pending-review"
        );
        let _ = std::fs::remove_dir_all(&dest);
    }

    /// 已有回执重放不二写，外调计数不增加。
    #[test]
    fn http_dispatch_replays_an_existing_receipt_without_a_second_write() {
        let dest = dest_dir();
        let (server, port) = writable_dispatch_mount(&dest);
        let intent = draft_then_send(&server);
        let (_, first) = dispatch_json(&server, &intent, dispatch_body()).expect("首次外调应成功");
        let path = dest.join(first["dest_file"].as_str().expect("回执带文件名"));
        let before = std::fs::read(&path).expect("首次写出应可读");
        let (status, second) =
            dispatch_json(&server, &intent, dispatch_body()).expect("重放应成功");
        assert_eq!(status, 200);
        assert_eq!(second["replayed"], true);
        assert_eq!(second["send_intent_id"], first["send_intent_id"]);
        assert_eq!(second["content_sha256"], first["content_sha256"]);
        assert_eq!(second["outbound_calls"], 1);
        assert_eq!(std::fs::read(&path).expect("重放后应可读"), before);
        assert_eq!(count_rows(&port, "file_upload_receipts"), 1);
        let _ = std::fs::remove_dir_all(&dest);
    }

    /// 结果未知或正在对账时拒绝外调，目的地零文件。
    #[test]
    fn http_dispatch_unknown_refuses_resend() {
        let dest = dest_dir();
        let (server, port) = writable_dispatch_mount(&dest);
        let intent = draft_then_send(&server);
        port.with_store_mut(|store| {
            let uow = store.transaction()?;
            uow.reconcile_send_intent(
                "company-1",
                &intent,
                crate::delivery_send::ReconcileResult::Unknown,
                "user-dev",
                "corr-unknown",
                "2026-11-29T13:00:00Z",
                3_500,
            )?;
            uow.commit()?;
            Ok(())
        })
        .expect("对账应可把结果标为未知");
        let err = match dispatch_json(&server, &intent, dispatch_body()) {
            Err(err) => err,
            Ok((_, value)) => panic!("未知状态不得重发：{value}"),
        };
        assert_eq!(err.status, 409);
        assert_eq!(err.code, "FILE_UPLOAD_UNKNOWN_NO_RESEND");
        assert!(
            dest_names(&dest).is_empty(),
            "未知拒绝后零写入：{:?}",
            dest_names(&dest)
        );
        let _ = std::fs::remove_dir_all(&dest);
    }

    /// 未装配写端口时 dispatch 与其他写操作同答 401。
    #[test]
    fn http_dispatch_unassembled_is_401() {
        let descriptor = std::env::temp_dir().join(format!(
            "bod-delivery-api-dispatch-unassembled-{}-{}.json",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map(|d| d.as_nanos())
                .unwrap_or(0)
        ));
        let server = HostServer::bind("127.0.0.1:0", &descriptor, 0).expect("应可绑定");
        let err = match dispatch_json(&server, "intent-1", dispatch_body()) {
            Err(err) => err,
            Ok((_, value)) => panic!("未装配不得受理外调：{value}"),
        };
        assert_eq!(err.status, 401);
        assert_eq!(err.code, "BOD_API_DENIED");
    }

    fn writable_correction_mount() -> (
        HostServer,
        std::sync::Arc<crate::store::read_port::StoreTrackingRead>,
    ) {
        let store = store_with_two_customers();
        store
            .execute_batch_for_test(
                "INSERT INTO release_operators (
                     company_id, principal_id, revision, active, updated_at_ms)
                 VALUES ('company-1', 'user-dev', 1, 1, 1000);",
            )
            .expect("发布操作人夹具应写入");
        let descriptor = std::env::temp_dir().join(format!(
            "bod-delivery-api-correct-{}-{}.json",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map(|d| d.as_nanos())
                .unwrap_or(0)
        ));
        let port = std::sync::Arc::new(crate::store::read_port::StoreTrackingRead::new(store));
        let server = HostServer::bind("127.0.0.1:0", &descriptor, 0)
            .expect("应可绑定")
            .with_writable_delivery(port.clone(), port.clone(), actor("user-dev"));
        (server, port)
    }

    fn draft_then_send_for(
        server: &HostServer,
        customer_id: &str,
        text: &str,
        send_key: &str,
    ) -> (String, String) {
        draft_then_send_on(server, "tracking-1", customer_id, text, send_key)
    }

    /// 在指定跟踪项上对某个客户做「草稿 + 发送」。V01 的跟踪项是导入时生成的，
    /// 拿不到固定的 `tracking-1`，所以路径必须参数化而不是复制一份。
    fn draft_then_send_on(
        server: &HostServer,
        tracking_id: &str,
        customer_id: &str,
        text: &str,
        send_key: &str,
    ) -> (String, String) {
        let (status, draft) = json_of(
            create_tracking_draft(
                server,
                post_endpoint(
                    &format!("/api/v1/feedback-receipts/{tracking_id}/drafts"),
                    vec![("id", tracking_id.to_string())],
                    serde_json::json!({
                        "target": {"customer_id": customer_id, "environment": "prod"},
                        "purpose": "fixed-notice",
                        "evidence_revision": "",
                        "references": [],
                        "gaps": [],
                        "text": text
                    }),
                ),
            )
            .expect("草稿应可保存"),
        );
        assert_eq!(status, 200, "{draft}");
        let draft_id = draft["draft_id"].as_str().expect("草稿 ID").to_string();
        let revision = draft["revision"].as_u64().expect("草稿修订");
        let evidence = draft["evidence_revision"]
            .as_str()
            .expect("证据修订")
            .to_string();
        let (status, sent) = json_of(
            send_tracking_draft(
                server,
                post_endpoint(
                    &format!("/api/v1/feedback-receipts/{tracking_id}/drafts/{draft_id}/send"),
                    vec![
                        ("id", tracking_id.to_string()),
                        ("draft_id", draft_id.clone()),
                    ],
                    serde_json::json!({
                        "text_revision": revision,
                        "evidence_revision": evidence,
                        // 分发要按已登记渠道复核：意图上的渠道与登记的那条对不上会被拒
                        // （FILE_UPLOAD_CHANNEL_MISMATCH），所以这里直接用登记的那个 ID。
                        "target_channel": CHANNEL,
                        "idempotency_key": send_key
                    }),
                ),
            )
            .expect("发送应受理"),
        );
        assert_eq!(status, 200, "{sent}");
        let intent = sent["send_intent_id"]
            .as_str()
            .expect("意图 ID")
            .to_string();
        (draft_id, intent)
    }

    fn correct_json(
        server: &HostServer,
        tracking_id: &str,
        body: serde_json::Value,
    ) -> Result<(u16, serde_json::Value), RouteError> {
        create_tracking_correction(
            server,
            post_endpoint(
                &format!("/api/v1/delivery-tracking/{tracking_id}/corrections"),
                vec![("id", tracking_id.to_string())],
                body,
            ),
        )
        .map(json_of)
    }

    fn withdraw_body(previous: &str, customer_id: &str, key: &str) -> serde_json::Value {
        serde_json::json!({
            "previous_send_intent_id": previous,
            "operation": "withdraw",
            "reason": "唯一依据来源被撤回",
            "affected": [{"customer_id": customer_id, "environment": "prod"}],
            "idempotency_key": key
        })
    }

    fn target_of(view: &serde_json::Value, customer_id: &str) -> serde_json::Value {
        view["targets"]
            .as_array()
            .expect("视图带 targets")
            .iter()
            .find(|item| item["target"]["customer_id"] == customer_id)
            .cloned()
            .unwrap_or_else(|| panic!("目标 {customer_id} 应在视图里：{view}"))
    }

    fn query_text(port: &crate::store::read_port::StoreTrackingRead, sql: &str) -> String {
        port.with_store_mut(|store| {
            store
                .read_connection()
                .query_row(sql, [], |row| row.get(0))
                .map_err(crate::store::StoreError::Sql)
        })
        .expect("应能取值")
    }

    /// T05 / V01：甲撤回更正不改写原答复，乙的结论保持原值。
    #[test]
    fn http_correction_withdraws_a_without_changing_b() {
        let (server, port) = writable_correction_mount();
        let (draft_a, intent_a) =
            draft_then_send_for(&server, "customer-a", "答复甲原文", "k-send-a");
        let (draft_b, intent_b) =
            draft_then_send_for(&server, "customer-b", "答复乙原文", "k-send-b");
        let before = get_json(&server, "tracking-1");
        let b_before = target_of(&before, "customer-b");

        port.with_store_mut(|store| {
            store.execute_batch_for_test(
                "INSERT INTO delivery_observations (
                     observation_id, company_id, tracking_id, target_id, kind, source_kind,
                     source_ref, revision, actor_id, authorized, observed_at, observed_at_ms,
                     recorded_at_ms)
                 VALUES ('obs-rollback-a', 'company-1', 'tracking-1', 'target-a', 'rollback',
                         'connector', 'conn-a', '', 'user-dev', 1, '2026-11-29T13:00:00Z',
                         3000, 3000);",
            )
        })
        .expect("甲的回滚观察应可追加");

        let (status, first) = correct_json(
            &server,
            "tracking-1",
            withdraw_body(&intent_a, "customer-a", "k-correct-a"),
        )
        .expect("甲的撤回更正应可追加");
        assert_eq!(status, 200, "{first}");
        assert_eq!(first["operation"], "withdraw");
        assert_eq!(first["coverage"], "partial");
        assert_eq!(first["status"], "open");
        assert_eq!(first["recorded"], true);
        assert_eq!(first["replayed"], false);
        assert_eq!(first["affected_count"], 1);
        assert_eq!(first["previous_send_intent_id"], intent_a);
        assert_eq!(first["tracking_id"], "tracking-1");

        assert_eq!(
            query_text(
                &port,
                &format!("SELECT text FROM delivery_drafts WHERE draft_id = '{draft_a}'"),
            ),
            "答复甲原文",
            "原答复必须逐字保留"
        );
        assert_eq!(
            query_text(
                &port,
                &format!("SELECT text FROM delivery_drafts WHERE draft_id = '{draft_b}'"),
            ),
            "答复乙原文"
        );
        assert_eq!(
            query_text(
                &port,
                &format!(
                    "SELECT status FROM delivery_send_intents WHERE send_intent_id = '{intent_a}'"
                ),
            ),
            "prepared"
        );
        assert_eq!(
            query_text(
                &port,
                &format!(
                    "SELECT status FROM delivery_send_intents WHERE send_intent_id = '{intent_b}'"
                ),
            ),
            "prepared"
        );

        let after = get_json(&server, "tracking-1");
        assert_eq!(
            target_of(&after, "customer-b"),
            b_before,
            "乙的结论不得因甲的更正改写：{after}"
        );
        assert_eq!(
            target_of(&after, "customer-a")["verdict"],
            "pending-verification",
            "甲当前结论待重评：{}",
            target_of(&after, "customer-a")
        );
        assert_eq!(count_rows(&port, "delivery_corrections"), 1);
        assert_eq!(
            query_text(&port, "SELECT affected_json FROM delivery_corrections"),
            serde_json::json!(["target-a"]).to_string()
        );

        let (status, replay) = correct_json(
            &server,
            "tracking-1",
            withdraw_body(&intent_a, "customer-a", "k-correct-a"),
        )
        .expect("同键重放应成功");
        assert_eq!(status, 200, "{replay}");
        assert_eq!(replay["correction_id"], first["correction_id"]);
        assert_eq!(replay["replayed"], true);
        assert_eq!(replay["recorded"], false);
        assert_eq!(count_rows(&port, "delivery_corrections"), 1);
        assert_eq!(
            query_text(
                &port,
                &format!("SELECT text FROM delivery_drafts WHERE draft_id = '{draft_a}'"),
            ),
            "答复甲原文"
        );
        assert_eq!(
            target_of(&get_json(&server, "tracking-1"), "customer-b"),
            b_before
        );
    }

    /// CR-001 的同类第二处：观察端点的 `revision` 也不能拿对象 ID 或摘要顶替。
    ///
    /// `delivery_tracking::digest_conflict` 的判据是「同一版本两个摘要」。这条路径原先
    /// 把 `source.object_id`（哪个对象）或 `source.digest`（内容什么样）写进 `revision`，
    /// 于是每个版本号都自带唯一摘要——冲突永远判不出来，时间线上还显示一个假的版本号。
    #[test]
    fn http_observation_records_the_artifact_revision_not_the_object_id() {
        let (server, port) = writable_mount();
        let (_, imported) = import_json(&server, import_body()).expect("导入应成功");
        // 导入只建跟踪项与来源，目标要另经关联追加——观察不替调用方建目标。
        let tracking_id = imported["tracking_id"]
            .as_str()
            .expect("导入返回跟踪项")
            .to_string();
        let version = get_json(&server, &tracking_id)["version"]
            .as_u64()
            .expect("视图带当前版本");
        append_tracking_link(
            &server,
            post_endpoint(
                &format!("/api/v1/delivery-tracking/{tracking_id}/links"),
                vec![("id", tracking_id.clone())],
                serde_json::json!({
                    "source": {
                        "connection_id": "gh-1",
                        "object_type": "pull-request",
                        "object_id": "PR_kw318",
                        "url": "acme/web#318",
                        "observed_at": "2026-11-29T12:00:00Z"
                    },
                    "targets": [{"customer_id": "acme", "environment": "prod"}],
                    "expected_version": version,
                    "idempotency_key": "k-link-obs"
                }),
            ),
        )
        .map(json_of)
        .expect("关联目标应成功");

        let body = |sequence: u64, with_artifact: bool| {
            let mut value = serde_json::json!({
                "project_id": "project-1",
                "targets": [{"customer_id": "acme", "environment": "prod"}],
                "source": {
                    "connection_id": "gh-1",
                    "object_type": "pull-request",
                    "object_id": "PR_kw318",
                    "url": "acme/web#318",
                    "digest": "sha256:source",
                    "observed_at": format!("2026-11-29T1{sequence}:00:00Z")
                },
                "source_sequence": sequence,
                "kind": "manual-evidence",
                "note": "授权范围：验收条款；复验依据：现场核对",
                "idempotency_key": format!("k-obs-{sequence}")
            });
            if with_artifact {
                value["artifact"] = serde_json::json!({
                    "artifact_revision": "art-7",
                    "digest": "sha256:manual"
                });
            }
            value
        };

        // 两条观察：一条带制品修订，一条不带。副本与它的差别只有版本号能否得知。
        let mut seen_version: Option<u64> = None;
        for (sequence, with_artifact) in [(2_u64, true), (3_u64, false)] {
            let endpoint = post_endpoint(
                "/api/v1/delivery-observations",
                Vec::new(),
                body(sequence, with_artifact),
            );
            let (status, value) =
                json_of(record_observation(&server, endpoint).expect("观察应受理"));
            assert_eq!(status, 200, "第 {sequence} 条观察应被受理");
            // 回执要带写入事实：CLI 宿主化之后，「真写了一行没有、版本是多少」
            // 只能从响应里拿——再读一次库拿到的是另一个时刻的版本。
            assert_eq!(value["recorded"], serde_json::json!(true), "{value}");
            assert_eq!(value["replayed"], serde_json::json!(false), "{value}");
            assert_eq!(value["authorized"], serde_json::json!(false), "{value}");
            assert!(
                value["target_id"].as_str().is_some_and(|id| !id.is_empty()),
                "回执要给写入的目标行：{value}"
            );
            let version = value["version"].as_u64().expect("回执要带版本");
            assert_eq!(
                seen_version.get_or_insert(version),
                &version,
                "追加事实不推进版本：两次写入的版本必须相同"
            );
        }

        let rows: Vec<String> = port
            .with_store_mut(|store| {
                let mut statement = store
                    .read_connection()
                    .prepare(
                        "SELECT revision || '|' || digest FROM delivery_observations
                         ORDER BY observed_at_ms ASC, observation_id ASC",
                    )
                    .map_err(crate::store::StoreError::Sql)?;
                let rows = statement
                    .query_map([], |row| row.get::<_, String>(0))
                    .map_err(crate::store::StoreError::Sql)?;
                rows.collect::<Result<Vec<_>, _>>()
                    .map_err(crate::store::StoreError::Sql)
            })
            .expect("观察应可读");
        assert_eq!(
            rows,
            vec![
                "art-7|sha256:manual".to_string(),
                "|sha256:source".to_string(),
            ],
            "有制品修订就记修订，没有就留空；不得用对象 ID 或摘要冒充版本"
        );
    }

    /// 宿主拒绝要留痕（P8 3.5）：CLI 宿主化之后，拒绝审计只可能在宿主侧产生。
    ///
    /// 三条断言各挡一种「看起来做了」：
    /// - **业务行 0 行**：拒绝不是「先写再补」，事务此时已经回滚；
    /// - **审计一行、`denied`**：零写入的拒绝也要能回答「谁被拒、因为什么」；
    /// - **沿用命令自己的关联 ID 与判定时刻**：另起一个 ID 会把一次动作劈成两件。
    #[test]
    fn a_rejected_observation_leaves_a_denial_audit_in_the_host() {
        let (server, port) = writable_mount();
        let (_, imported) = import_json(&server, import_body()).expect("导入应成功");
        let tracking_id = imported["tracking_id"]
            .as_str()
            .expect("导入返回跟踪项")
            .to_string();
        let endpoint = post_endpoint(
            "/api/v1/delivery-observations",
            Vec::new(),
            serde_json::json!({
                "tracking_id": tracking_id,
                "project_id": "project-1",
                "targets": [{"customer_id": "acme", "environment": "staging"}],
                "source": {
                    "connection_id": "gh-1",
                    "object_type": "pull-request",
                    "observed_at": "2026-11-29T12:00:00Z"
                },
                "source_sequence": 1,
                "kind": "manual-evidence",
                "note": "授权范围：验收条款；复验依据：现场核对",
                "idempotency_key": "k-obs-rejected",
                "correlation_id": "corr-obs-rejected",
                "decided_at": "2026-11-29T12:00:01Z"
            }),
        );
        let err = match record_observation(&server, endpoint) {
            Err(err) => err,
            Ok(_) => panic!("未挂目标必须拒绝"),
        };
        assert_eq!(err.code, "DELIVERY_TARGET_NOT_IN_TRACKING");
        assert_eq!(
            count_rows(&port, "delivery_observations"),
            0,
            "拒绝不写业务行"
        );

        let rows: Vec<String> = port
            .with_store_mut(|store| {
                let mut statement = store
                    .read_connection()
                    .prepare(
                        "SELECT decision || '|' || action || '|' || basis || '|' || correlation_id
                         FROM audit_events WHERE action = 'record-observation'",
                    )
                    .map_err(crate::store::StoreError::Sql)?;
                let rows = statement
                    .query_map([], |row| row.get::<_, String>(0))
                    .map_err(crate::store::StoreError::Sql)?;
                rows.collect::<Result<Vec<_>, _>>()
                    .map_err(crate::store::StoreError::Sql)
            })
            .expect("审计应可读");
        assert_eq!(
            rows,
            vec![
                "denied|record-observation|record-observation:DELIVERY_TARGET_NOT_IN_TRACKING|\
                 corr-obs-rejected"
                    .to_string()
            ],
            "零写入的拒绝要留一行审计，并沿用命令自己的关联 ID"
        );
    }

    /// 请求自报 coverage 是未知字段，422，零行更正。
    #[test]
    fn http_correction_rejects_caller_declared_coverage() {
        let (server, port) = writable_correction_mount();
        let (_, intent_a) = draft_then_send_for(&server, "customer-a", "答复甲原文", "k-send-a");
        let mut body = withdraw_body(&intent_a, "customer-a", "k-correct-cov");
        body["coverage"] = serde_json::json!("complete");
        let err = match correct_json(&server, "tracking-1", body) {
            Err(err) => err,
            Ok((_, value)) => panic!("不得受理自报覆盖：{value}"),
        };
        assert_eq!(err.status, 422);
        assert_eq!(err.code, "BOD_INVALID_ARGUMENT");
        assert_eq!(count_rows(&port, "delivery_corrections"), 0);
    }

    /// 未装配写端口时更正与其他写操作同答 401。
    #[test]
    fn http_correction_unassembled_is_401() {
        let descriptor = std::env::temp_dir().join(format!(
            "bod-delivery-api-correct-unassembled-{}-{}.json",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map(|d| d.as_nanos())
                .unwrap_or(0)
        ));
        let server = HostServer::bind("127.0.0.1:0", &descriptor, 0).expect("应可绑定");
        let err = match correct_json(
            &server,
            "tracking-1",
            withdraw_body("si-1", "customer-a", "k-correct-1"),
        ) {
            Err(err) => err,
            Ok((_, value)) => panic!("未装配不得受理更正：{value}"),
        };
        assert_eq!(err.status, 401);
        assert_eq!(err.code, "BOD_API_DENIED");
    }

    fn store_with_covered_target(release: bool) -> crate::store::SqliteStore {
        let store = crate::store::SqliteStore::in_memory(&config()).expect("内存库应可打开");
        let release_sql = if release {
            "INSERT INTO release_operators (
                 company_id, principal_id, revision, active, updated_at_ms)
             VALUES ('company-1', 'user-dev', 1, 1, 1000);"
        } else {
            ""
        };
        store
            .execute_batch_for_test(&format!(
                "INSERT INTO delivery_tracking (
                     tracking_id, company_id, project_id, title, resource_version,
                     created_at_ms, updated_at_ms)
                 VALUES ('tracking-1', 'company-1', 'project-1', '已覆盖的交付', 1, 1000, 1000);
                 INSERT INTO delivery_targets (
                     target_id, company_id, tracking_id, customer_id, environment,
                     acceptance, switch_state, population_known, created_at_ms, updated_at_ms)
                 VALUES ('target-a', 'company-1', 'tracking-1', 'customer-a', 'prod',
                         '验收条款', 'synced', 1, 1000, 1000);
                 INSERT INTO delivery_observations (
                     observation_id, company_id, tracking_id, target_id, kind, source_kind,
                     source_ref, revision, digest, artifact_revision, actor_id, authorized,
                     observed_at, observed_at_ms, recorded_at_ms)
                 VALUES ('obs-a', 'company-1', 'tracking-1', 'target-a', 'deployment', 'connector',
                         'conn-a', 'rev-a', 'sha256:abc', 'rev-1', 'user-dev', 1,
                         '2026-11-20T00:00:00Z', 1000, 1000);
                 INSERT INTO verification_records (record_id, company_id, revision_id, state,
                     actor_id, reason, evidence_refs, verification_rules, environment, observed_at_ms)
                 VALUES ('vr-1', 'company-1', 'rev-1', 'verified', 'ci', '', '[]', 'smoke', 'prod', 1001);
                 INSERT INTO project_members (
                     company_id, project_id, principal_id, kind, revision, active, updated_at_ms)
                 VALUES ('company-1', 'project-1', 'user-dev', 'user', 1, 1, 1000);
                 {release_sql}"
            ))
            .expect("已覆盖夹具应写入");
        store
    }

    fn bind_host(label: &str) -> HostServer {
        let descriptor = std::env::temp_dir().join(format!(
            "bod-delivery-api-{label}-{}-{}.json",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map(|d| d.as_nanos())
                .unwrap_or(0)
        ));
        HostServer::bind("127.0.0.1:0", &descriptor, 0).expect("应可绑定")
    }

    #[test]
    fn diagnostic_preview_is_read_only_and_whitelisted() {
        let store = crate::store::SqliteStore::in_memory(&crate::config::BodConfig::default())
            .expect("内存库应可打开");
        let port = std::sync::Arc::new(crate::store::read_port::StoreTrackingRead::new(store));
        let server = bind_host("privacy-preview")
            .with_delivery(port.clone(), actor("user-dev"))
            .with_privacy(&crate::config::PrivacyConfig {
                product_analytics_enabled: false,
                analytics_endpoint: "https://user:pw@diag.example.test/collect?token=secret"
                    .to_string(),
            });
        let endpoint = EndpointRequest {
            request: crate::http_router::Request::new("GET", "/api/v1/privacy/diagnostic-preview"),
            params: Vec::new(),
            subject: None,
        };
        let (status, view) =
            json_of(read_diagnostic_preview(&server, endpoint).expect("预览应可读"));
        assert_eq!(status, 200);
        assert_eq!(view["destination"], "diag.example.test");
        assert_eq!(view["fields"].as_array().map(Vec::len), Some(4));
        assert_eq!(view["analytics_enabled"], false);
        let text = serde_json::to_string(&view).expect("响应可序列化");
        assert!(
            crate::diagnostic_preview::forbidden_hits(&text).is_empty(),
            "响应泄露无权字段: {text}"
        );
        let state = port
            .with_store_mut(|s| Ok(s.analytics_status("company-default")))
            .expect("读统计状态应成功");
        assert_eq!(state.pending, 0, "看预览不得入队");
        assert_eq!(state.sent_count, 0, "看预览不得产生发送记录");
    }

    fn covered_writable(
        release: bool,
    ) -> (
        HostServer,
        std::sync::Arc<crate::store::read_port::StoreTrackingRead>,
    ) {
        let port = std::sync::Arc::new(crate::store::read_port::StoreTrackingRead::new(
            store_with_covered_target(release),
        ));
        let server = bind_host("covered-wr").with_writable_delivery(
            port.clone(),
            port.clone(),
            actor("user-dev"),
        );
        (server, port)
    }

    fn listed_actions(view: &serde_json::Value) -> Vec<&str> {
        view["allowed_actions"]
            .as_array()
            .expect("allowed_actions 必有")
            .iter()
            .map(|item| item.as_str().expect("动作码是字符串"))
            .collect()
    }

    fn save_draft(server: &HostServer) {
        let (status, draft) = json_of(
            create_tracking_draft(
                server,
                post_endpoint(
                    "/api/v1/feedback-receipts/tracking-1/drafts",
                    vec![("id", "tracking-1".to_string())],
                    serde_json::json!({
                        "target": {"customer_id": "customer-a", "environment": "prod"},
                        "purpose": "fixed-notice",
                        "evidence_revision": "",
                        "references": [],
                        "gaps": [],
                        "text": "已修复"
                    }),
                ),
            )
            .expect("草稿应可保存"),
        );
        assert_eq!(status, 200, "{draft}");
    }

    /// 3.6：已覆盖目标上，成员看见 `link-source` 与 `draft`。
    #[test]
    fn http_member_sees_link_source_and_draft_when_a_target_is_covered() {
        let (server, _port) = covered_writable(false);
        let view = get_json(&server, "tracking-1");
        assert_eq!(view["targets"][0]["verdict"], "covered");
        let actions = listed_actions(&view);
        assert_eq!(
            actions,
            vec![ACTION_LINK_SOURCE, ACTION_DRAFT],
            "成员在已覆盖目标上应看到起草入口：{actions:?}"
        );
    }

    /// 3.6：无草稿不列 `send`；`pending-review` 不算可发；可发草稿 + 发布操作人才列。
    #[test]
    fn http_lists_send_only_with_a_sendable_draft_and_release() {
        let (server, port) = covered_writable(true);
        let before = get_json(&server, "tracking-1");
        assert!(
            !listed_actions(&before).contains(&ACTION_SEND),
            "无草稿时不得列出 send：{:?}",
            listed_actions(&before)
        );

        port.with_store_mut(|store| {
            store.execute_batch_for_test(
                "INSERT INTO delivery_drafts (
                     draft_id, company_id, tracking_id, target_id, purpose, status, revision,
                     evidence_revision, recipients_json, references_json, gaps_json, text, summary,
                     authored_by, created_at_ms, updated_at_ms)
                 VALUES ('d-pending', 'company-1', 'tracking-1', 'target-a', 'fixed-notice',
                         'pending-review', 1, 'rev-a', '[]', '[]', '[]', '已修复', '摘要',
                         'user-dev', 1000, 1000);",
            )
        })
        .expect("待重审草稿应可写入");
        let pending = get_json(&server, "tracking-1");
        assert!(
            !listed_actions(&pending).contains(&ACTION_SEND),
            "pending-review 不得冒充可发草稿：{:?}",
            listed_actions(&pending)
        );
        let pending_view = port
            .tracking_view("company-1", "tracking-1")
            .expect("视图应可读")
            .expect("跟踪项应在");
        assert!(
            !pending_view.has_sendable_draft,
            "待重审不得把 has_sendable_draft 置真"
        );

        save_draft(&server);
        let after = get_json(&server, "tracking-1");
        let actions = listed_actions(&after);
        assert!(
            actions.contains(&ACTION_SEND),
            "可发草稿 + 发布操作人应列出 send：{actions:?}"
        );
        assert!(
            actions.contains(&ACTION_LINK_SOURCE) && actions.contains(&ACTION_DRAFT),
            "列 send 不得挤掉成员动作：{actions:?}"
        );
    }

    /// 3.6：成员有草稿也看不到 `send`——发送要 Release，资格不够就不列。
    #[test]
    fn http_does_not_list_send_to_a_member_without_release() {
        let (server, _port) = covered_writable(false);
        save_draft(&server);
        let view = get_json(&server, "tracking-1");
        let actions = listed_actions(&view);
        assert!(
            actions.contains(&ACTION_DRAFT),
            "有草稿时成员仍应看到 draft：{actions:?}"
        );
        assert!(
            !actions.contains(&ACTION_SEND),
            "非发布操作人不得看到 send：{actions:?}"
        );
    }

    /// 3.6：只读副本入口为空，即使同一份事实在写宿主上会列出动作。
    #[test]
    fn readonly_replica_lists_no_allowed_actions() {
        let port = std::sync::Arc::new(crate::store::read_port::StoreTrackingRead::new(
            store_with_covered_target(true),
        ));
        let writer = bind_host("replica-wr").with_writable_delivery(
            port.clone(),
            port.clone(),
            actor("user-dev"),
        );
        save_draft(&writer);
        let writer_view = get_json(&writer, "tracking-1");
        let writer_actions = listed_actions(&writer_view);
        assert!(
            writer_actions.contains(&ACTION_SEND),
            "对照：写宿主在同一份事实上应列出 send：{writer_actions:?}"
        );

        let replica = bind_host("replica-ro").with_readonly_delivery(port, actor("user-dev"));
        let view = get_json(&replica, "tracking-1");
        assert_eq!(view["targets"][0]["verdict"], "covered");
        assert!(
            listed_actions(&view).is_empty(),
            "只读副本不得列出写动作：{:?}",
            listed_actions(&view)
        );
    }

    fn store_with_two_projects() -> crate::store::SqliteStore {
        let store = crate::store::SqliteStore::in_memory(&config()).expect("内存库应可打开");
        store
            .execute_batch_for_test(
                "INSERT INTO delivery_tracking (
                     tracking_id, company_id, project_id, title, resource_version,
                     created_at_ms, updated_at_ms)
                 VALUES
                   ('trk-a', 'company-1', 'project-1', '甲项目交付', 1, 1000, 1000),
                   ('trk-b', 'company-1', 'project-2', '乙项目交付', 1, 1100, 1100);
                 INSERT INTO delivery_targets (
                     target_id, company_id, tracking_id, customer_id, environment,
                     acceptance, switch_state, population_known, created_at_ms, updated_at_ms)
                 VALUES
                   ('t-a', 'company-1', 'trk-a', 'customer-a', 'prod',
                    '验收条款', 'synced', 1, 1000, 1000),
                   ('t-b', 'company-1', 'trk-b', 'customer-b', 'prod',
                    '验收条款', 'synced', 1, 1100, 1100);
                 INSERT INTO delivery_observations (
                     observation_id, company_id, tracking_id, target_id, kind, source_kind,
                     source_ref, revision, actor_id, authorized, observed_at, observed_at_ms,
                     recorded_at_ms)
                 VALUES
                   ('obs-a', 'company-1', 'trk-a', 't-a', 'deployment', 'connector',
                    'conn-a', 'rev-a', 'user-dev', 1, '2026-11-20T00:00:00Z', 1000, 1000),
                   ('obs-b', 'company-1', 'trk-b', 't-b', 'deployment', 'connector',
                    'conn-b', 'rev-b', 'user-other', 1, '2026-11-20T00:00:00Z', 1100, 1100);
                 INSERT INTO project_members (
                     company_id, project_id, principal_id, kind, revision, active, updated_at_ms)
                 VALUES
                   ('company-1', 'project-1', 'user-dev', 'user', 1, 1, 1000),
                   ('company-1', 'project-2', 'user-other', 'user', 1, 1, 1100);
                 INSERT INTO customer_bindings (
                     company_id, principal_id, customer_id, revision, active, updated_at_ms)
                 VALUES ('company-1', 'user-cust-a', 'customer-a', 1, 1, 1000);",
            )
            .expect("两项目夹具应写入");
        store
    }

    fn list_mount(principal: &str) -> HostServer {
        let port = std::sync::Arc::new(crate::store::read_port::StoreTrackingRead::new(
            store_with_two_projects(),
        ));
        bind_host("wb-list").with_delivery(port, actor(principal))
    }

    fn get_list(server: &HostServer, path: &str) -> serde_json::Value {
        let endpoint = EndpointRequest {
            request: crate::http_router::Request::new("GET", path),
            params: Vec::new(),
            subject: None,
        };
        let handler = if path.starts_with("/api/v1/workbench/assignments") {
            read_workbench_assignments
        } else if path.starts_with("/api/v1/workbench/decisions") {
            read_workbench_decisions
        } else {
            read_workbench_deliverables
        };
        json_of(handler(server, endpoint).expect("列表应可读")).1
    }

    /// 4.1：成员只看见本项目交办，`total` 等于可见条数。
    #[test]
    fn workbench_assignments_total_equals_visible_items() {
        let server = list_mount("user-dev");
        let body = get_list(&server, "/api/v1/workbench/assignments");
        assert_eq!(body["total"], 1);
        assert_eq!(body["items"].as_array().map(Vec::len), Some(1));
        assert_eq!(body["items"][0]["tracking_id"], "trk-a");
        assert_eq!(body["items"][0]["project_id"], "project-1");
        let rendered = body.to_string();
        assert!(
            !rendered.contains("project-2") && !rendered.contains("trk-b"),
            "越权项目不得出现：{rendered}"
        );
    }

    /// 4.1：指定无权项目时仍 200 空列表，不泄露乙的条目。
    #[test]
    fn workbench_lists_omit_unauthorized_projects() {
        let server = list_mount("user-dev");
        let assignments = get_list(
            &server,
            "/api/v1/workbench/assignments?project_id=project-2",
        );
        assert_eq!(assignments["total"], 0);
        assert_eq!(assignments["items"].as_array().map(Vec::len), Some(0));
        let deliverables = get_list(
            &server,
            "/api/v1/workbench/deliverables?project_id=project-2",
        );
        assert_eq!(deliverables["total"], 0);
        let rendered = format!("{assignments}{deliverables}");
        assert!(
            !rendered.contains("trk-b") && !rendered.contains("乙项目"),
            "指定无权项目不得带回条目：{rendered}"
        );
    }

    /// 4.1：交付物按目标过滤；客户协作者只见本客户。
    #[test]
    fn workbench_deliverables_are_filtered_before_return() {
        let member = list_mount("user-dev");
        let body = get_list(&member, "/api/v1/workbench/deliverables");
        assert_eq!(body["total"], 1);
        assert_eq!(body["items"][0]["tracking_id"], "trk-a");
        assert_eq!(body["items"][0]["customer_id"], "customer-a");
        assert!(
            !body.to_string().contains("project-2"),
            "成员交付物不得含乙项目：{}",
            body
        );

        let customer = list_mount("user-cust-a");
        let own = get_list(&customer, "/api/v1/workbench/deliverables");
        assert_eq!(own["total"], 1);
        assert_eq!(own["items"][0]["customer_id"], "customer-a");
        let assignments = get_list(&customer, "/api/v1/workbench/assignments");
        assert_eq!(
            assignments["total"], 0,
            "客户协作者对交办没有整体可见：{assignments}"
        );
    }

    /// 4.2：待核实覆盖进待决；越权项目与局外人看不到。
    #[test]
    fn workbench_decisions_project_pending_coverage() {
        let server = list_mount("user-dev");
        let body = get_list(&server, "/api/v1/workbench/decisions");
        assert_eq!(body["total"], 1);
        assert_eq!(body["items"][0]["kind"], "coverage");
        assert_eq!(body["items"][0]["tracking_id"], "trk-a");
        let actions = body["items"][0]["available_actions"]
            .as_array()
            .expect("可采取动作");
        assert!(
            actions.iter().any(|item| item == "observe"),
            "待核实应列出已 served 的 observe：{actions:?}"
        );
        assert!(
            !actions.iter().any(|item| item == "confirm_stop"),
            "不得列出未开放动作：{actions:?}"
        );
        let hidden = get_list(&server, "/api/v1/workbench/decisions?project_id=project-2");
        assert_eq!(hidden["total"], 0);
        let outsider = list_mount("user-outsider");
        let empty = get_list(&outsider, "/api/v1/workbench/decisions");
        assert_eq!(empty["total"], 0);
    }

    fn writable_list_mount(
        principal: &str,
    ) -> (
        HostServer,
        std::sync::Arc<crate::store::read_port::StoreTrackingRead>,
    ) {
        let port = std::sync::Arc::new(crate::store::read_port::StoreTrackingRead::new(
            store_with_two_projects(),
        ));
        let server = bind_host("wb-dec").with_writable_delivery(
            port.clone(),
            port.clone(),
            actor(principal),
        );
        (server, port)
    }

    fn observe_decision_body(expected: &str, key: &str) -> serde_json::Value {
        serde_json::json!({
            "action": "observe",
            "expected_revision": expected,
            "idempotency_key": key,
            "note": "授权范围：验收条款；复验依据：现场核对",
            "observed_at": "2026-11-29T15:00:00Z",
            "digest": "sha256:workbench"
        })
    }

    fn post_decision(
        server: &HostServer,
        decision_id: &str,
        body: serde_json::Value,
    ) -> Result<(u16, serde_json::Value), RouteError> {
        submit_workbench_decision(
            server,
            post_endpoint(
                &format!("/api/v1/workbench/decisions/{decision_id}"),
                vec![("id", decision_id.to_string())],
                body,
            ),
        )
        .map(json_of)
    }

    /// P2 任务 3.1 前置：上下文引用透传到待决列表，**且不改变待决本身**。
    ///
    /// 这条同时是判据①的读数：装了扩展之后，基础事实（摘要 / 动作 / 处置 / 修订 /
    /// 时间线）仍能照常交换——把 `context_refs` 摘掉，前后两版逐字相等。
    #[test]
    fn context_refs_are_passed_through_and_do_not_change_the_decision() {
        use crate::context_refs::SUBJECT_DECISION;
        use crate::store::context_refs::NewContextRefs;

        let (server, port) = writable_list_mount("user-dev");
        let before = get_list(&server, "/api/v1/workbench/decisions");
        let item = before["items"][0].clone();
        let decision_id = item["id"].as_str().expect("应有待决").to_string();
        assert_eq!(
            item["context_refs"]["state"], "absent",
            "没登记时必须报「查过、没有」，不是一个空结构：{item}"
        );
        let mut baseline = item.clone();
        baseline
            .as_object_mut()
            .expect("待决是对象")
            .remove("context_refs");

        port.with_store_mut(|store| {
            store.record_context_refs(&NewContextRefs {
                ref_id: "ctx-1",
                company_id: "company-1",
                project_id: "project-1",
                subject_kind: SUBJECT_DECISION,
                subject_id: &decision_id,
                schema_version: 1,
                columns: crate::context_refs::ContextRefColumns {
                    decision_ref: "dec-1",
                    mandate_ref: "mandate-9",
                    session_ref: "",
                    source_event_id: "evt-7",
                    milestone: "ms-3",
                },
                written_at_ms: 2000,
            })
        })
        .expect("登记应可写入");

        let after = get_list(&server, "/api/v1/workbench/decisions");
        let row = after["items"]
            .as_array()
            .expect("列表是数组")
            .iter()
            .find(|row| row["id"].as_str() == Some(decision_id.as_str()))
            .cloned()
            .expect("写入引用不该让待决消失");
        assert_eq!(row["context_refs"]["state"], "present");
        assert_eq!(row["context_refs"]["schema_version"], 1);
        assert_eq!(row["context_refs"]["decision_ref"], "dec-1");
        assert_eq!(row["context_refs"]["mandate_ref"], "mandate-9");
        assert_eq!(row["context_refs"]["source_event_id"], "evt-7");
        assert_eq!(row["context_refs"]["milestone"], "ms-3");
        // 没给的项整个键都不出现：前端 `undefined` 才是「未知」。
        assert!(
            row["context_refs"]["session_ref"].is_null(),
            "空串不该被写成空字符串：{}",
            row["context_refs"]
        );

        let mut after_without = row.clone();
        after_without
            .as_object_mut()
            .expect("待决是对象")
            .remove("context_refs");
        assert_eq!(
            after_without, baseline,
            "扩展引用不得改变待决的任何判定字段（摘要 / 动作 / 处置 / 修订 / 时间线）"
        );

        // 判据①的另一半：装了扩展之后，基础交换（人工补证）仍照常受理。
        // 只比对列表的静态字段不够——「可交换」要真走一次写路径。
        let expected = item["expected_revision"].as_str().expect("待决带预期修订");
        let (status, reply) = post_decision(
            &server,
            &decision_id,
            observe_decision_body(expected, "k-refs-still-works"),
        )
        .expect("装了上下文引用不该影响补证受理");
        assert_eq!(status, 200, "补证应照常受理：{reply}");
        assert_eq!(reply["replayed"], false);
        assert_eq!(
            reply["dispatched"], true,
            "本次应真记了一笔；读不懂扩展与重放不是一回事：{reply}"
        );
    }

    /// P2 任务 3.1 前置（判据②）：版本读不懂时，读面必须如实标出降级，不装作没有。
    #[test]
    fn future_context_schema_is_reported_as_unsupported_on_the_read_face() {
        use crate::context_refs::{SUBJECT_DECISION, SUPPORTED_SCHEMA_VERSION};
        use crate::store::context_refs::NewContextRefs;

        let (server, port) = writable_list_mount("user-dev");
        let before = get_list(&server, "/api/v1/workbench/decisions");
        let item = before["items"][0].clone();
        let decision_id = item["id"].as_str().expect("应有待决").to_string();

        port.with_store_mut(|store| {
            store.record_context_refs(&NewContextRefs {
                ref_id: "ctx-future",
                company_id: "company-1",
                project_id: "project-1",
                subject_kind: SUBJECT_DECISION,
                subject_id: &decision_id,
                schema_version: SUPPORTED_SCHEMA_VERSION + 1,
                columns: crate::context_refs::ContextRefColumns {
                    decision_ref: "dec-future",
                    mandate_ref: "",
                    session_ref: "",
                    source_event_id: "",
                    milestone: "",
                },
                written_at_ms: 2000,
            })
        })
        .expect("更高版本仍可写入：写入方可能比读方新");

        let after = get_list(&server, "/api/v1/workbench/decisions");
        let row = after["items"]
            .as_array()
            .expect("列表是数组")
            .iter()
            .find(|row| row["id"].as_str() == Some(decision_id.as_str()))
            .cloned()
            .expect("待决应仍在列表里");
        assert_eq!(
            row["context_refs"]["state"], "unsupported",
            "读不懂的版本必须显式标出，不能当作「没登记」或「已读通」：{row}"
        );
        assert_eq!(
            row["context_refs"]["schema_version"],
            SUPPORTED_SCHEMA_VERSION + 1
        );
        // 读不懂就不给字段值：给一半比不给更容易被当成完整记录。
        assert!(row["context_refs"]["decision_ref"].is_null());
        // 判据②：读不懂的扩展回退只读——不再发放任何动作。
        // 只清动作：摘要与处置是事实，事实不因「读不懂扩展」而改变。
        assert_eq!(
            row["available_actions"],
            serde_json::json!([]),
            "读不懂的扩展必须让这一条退回只读，不能照常发放动作：{row}"
        );
        assert_eq!(row["disposition"], item["disposition"]);
        assert_eq!(row["summary"], item["summary"]);
        assert_eq!(row["expected_revision"], item["expected_revision"]);
    }

    /// 4.3：预期修订过期回 409，观察与待决不改。
    #[test]
    fn workbench_decision_stale_revision_writes_nothing() {
        let (server, port) = writable_list_mount("user-dev");
        let before = get_list(&server, "/api/v1/workbench/decisions");
        let decision_id = before["items"][0]["id"]
            .as_str()
            .expect("应有待决")
            .to_string();
        let observations = count_rows(&port, "delivery_observations");
        let (status, conflict) = match post_decision(
            &server,
            &decision_id,
            observe_decision_body("0", "k-stale-rev"),
        ) {
            // 409 带响应体（说清差在哪），因此是 `Ok` 而不是 `Err`：
            // `RouteError` 只有静态字段，装不下两个修订值。
            Ok(reply) => reply,
            Err(err) => panic!("过期修订应回 409 体而不是纯错误码：{}", err.code),
        };
        assert_eq!(status, 409);
        assert_eq!(conflict["error"], "DECISION_REVISION_CONFLICT");
        assert!(
            !conflict["current_revision"]
                .as_str()
                .unwrap_or("")
                .is_empty(),
            "冲突体必须给出当前修订：{conflict}"
        );
        assert_eq!(count_rows(&port, "delivery_observations"), observations);
        let after = get_list(&server, "/api/v1/workbench/decisions");
        assert_eq!(after["items"][0]["id"], decision_id);
        assert_eq!(after["items"][0]["summary"], before["items"][0]["summary"]);
    }

    /// 1.6 / V16-T1：手机答复窗口开放时，桌面并发改了目标修订。
    ///
    /// 时序是可复现的，不靠两个线程抢：手机打开待决（记住修订）→ 桌面改目标 →
    /// 手机按旧修订提交。宿主按**受理时刻的有效修订**判，不按客户端声称的判。
    ///
    /// 四条判据各有对应断言：回执绑旧问题（`decision_id`）、新旧差异提示
    /// （`expected_revision` / `current_revision` 同时在场且不等）、发布动作数为零
    /// （观察 / 发送意图 / 草稿 / 幂等回执四张表计数不变）、旧批准不随草稿自动提交
    /// （待决摘要不动、同一把幂等键没被占用，刷新修订后才受理且只落一条）。
    #[test]
    fn v16_t1_mobile_reply_survives_desktop_revision_change() {
        let (server, port) = writable_list_mount("user-dev");
        let opened = get_list(&server, "/api/v1/workbench/decisions");
        assert_eq!(opened["total"], 1, "夹具应有且只有一条待决：{opened}");
        let decision_id = opened["items"][0]["id"]
            .as_str()
            .expect("应有待决")
            .to_string();
        let seen = opened["items"][0]["expected_revision"]
            .as_str()
            .expect("待决应带 expected_revision")
            .to_string();
        assert_eq!(seen, "1", "夹具变了：这条待决的起始修订是 1");

        // 桌面这一端挂了一个内部工作包（link-source，已 served 的真实写动作）：
        // 跟踪项版本经 `bump_delivery_version` 带乐观锁推进一格。不再直接改库——
        // 要复现的是「另一端真实操作改掉了修订」，不是「测试自己把版本号加一」。
        // user-dev 是 project-1 成员，trk-a 属 project-1，有权追加。
        let (link_status, linked) = json_of(
            append_tracking_link(
                &server,
                post_endpoint(
                    "/api/v1/delivery-tracking/trk-a/links",
                    vec![("id", "trk-a".to_string())],
                    link_body("wp-desktop-change", 1, "k-desktop-change"),
                ),
            )
            .expect("桌面端 link-source 应成功"),
        );
        assert_eq!(link_status, 200, "桌面端真实动作应受理：{linked}");
        assert_eq!(linked["appended"], true, "工作包应真实挂上：{linked}");

        let after = get_list(&server, "/api/v1/workbench/decisions");
        let current = after["items"][0]["expected_revision"]
            .as_str()
            .expect("待决应带 expected_revision")
            .to_string();
        assert_ne!(current, seen, "列表里的最新修订必须已经变了：{current}");

        let observations = count_rows(&port, "delivery_observations");
        let send_intents = count_rows(&port, "delivery_send_intents");
        let drafts = count_rows(&port, "delivery_drafts");
        let receipts = count_rows(&port, "delivery_command_receipts");

        // 手机端仍拿着打开时看到的 `seen` 提交：界面保留未发文字，不替人改修订。
        let (status, conflict) = post_decision(
            &server,
            &decision_id,
            observe_decision_body(&seen, "k-phone-1"),
        )
        .expect("冲突应回响应体，而不是让调用方只拿到一个码");
        assert_eq!(status, 409, "旧修订必须被拒：{conflict}");
        assert_eq!(conflict["error"], "DECISION_REVISION_CONFLICT");
        assert_eq!(
            conflict["decision_id"], decision_id,
            "回执要绑回手机打开的那条待决"
        );
        assert_eq!(
            conflict["expected_revision"], seen,
            "要让手机知道它手上是哪一版"
        );
        assert_eq!(
            conflict["current_revision"], current,
            "要让手机知道现在是哪一版"
        );
        assert_ne!(
            conflict["expected_revision"], conflict["current_revision"],
            "差异提示的两个值不能相同"
        );

        // 与前端共用同一份夹具：这份 409 真体就是「另一端」收到的东西。
        // 宿主改字段取值或前端改解析路径，任一侧用例红——不靠两边各自手写的假响应。
        let fixture_path = concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/../../apps/workbench/testdata/decision-conflict.json"
        );
        let fixture: serde_json::Value = serde_json::from_str(
            &std::fs::read_to_string(fixture_path)
                .unwrap_or_else(|err| panic!("读不到跨端冲突夹具 {fixture_path}：{err}")),
        )
        .expect("跨端冲突夹具应是合法 JSON");
        for field in [
            "error",
            "decision_id",
            "expected_revision",
            "current_revision",
        ] {
            assert_eq!(
                conflict[field], fixture[field],
                "宿主真 409 体与跨端夹具的 {field} 不一致：真体 {conflict}，夹具 {fixture}"
            );
        }

        // 发布动作数为零：冲突不写观察、不建发送意图、不落草稿、不占幂等键。
        assert_eq!(count_rows(&port, "delivery_observations"), observations);
        assert_eq!(count_rows(&port, "delivery_send_intents"), send_intents);
        assert_eq!(count_rows(&port, "delivery_drafts"), drafts);
        assert_eq!(count_rows(&port, "delivery_command_receipts"), receipts);

        // 旧批准没有随草稿自动提交：待决仍在原处、摘要未变。
        let still = get_list(&server, "/api/v1/workbench/decisions");
        assert_eq!(still["items"][0]["id"], decision_id);
        assert_eq!(
            still["items"][0]["summary"], opened["items"][0]["summary"],
            "被拒的旧答复不得改动待决内容"
        );

        // 重新选择之后才受理：同一把幂等键换新修订提交，只落一条观察。
        let (status, accepted) = post_decision(
            &server,
            &decision_id,
            observe_decision_body(&current, "k-phone-1"),
        )
        .expect("刷新修订后应受理");
        assert_eq!(status, 200);
        assert_eq!(accepted["decision_id"], decision_id);
        assert_eq!(accepted["replayed"], false, "旧键没有被上一次拒绝占用");
        assert_eq!(
            count_rows(&port, "delivery_observations"),
            observations + 1,
            "同一决定在时间线上只留一条"
        );
    }

    /// 2.3① 规格判据「双端并发办理」的完整接力：先受理的有效决定进历史，另一端保留未发文字、
    /// 展示最新修订及差异要求重新选择，同一决定只留一条。
    ///
    /// 第四轮用例证明了「旧修订 409 + 用 409 体的 current 重提」，但重提时直接从 409 响应取
    /// 修订，跳过了「另一端**刷新列表**拿到新修订」这一步——真实客户端是先刷新、再按列表上的
    /// 新摘要重新决定。本用例把这一步补上并钉住两端读数一致：409 体里的 current 必须等于
    /// 刷新后列表里的 expected_revision，重提用的是刷新值而不是从冲突体里抄的数。
    #[test]
    fn v16_t1_stale_client_refreshes_then_redecides_keeping_its_own_text() {
        let (server, port) = writable_list_mount("user-dev");

        // 手机端打开待决：记下它填的未发文字与当时看到的修订。
        let opened = get_list(&server, "/api/v1/workbench/decisions");
        let decision_id = opened["items"][0]["id"].as_str().unwrap().to_string();
        let phone_revision = opened["items"][0]["expected_revision"]
            .as_str()
            .unwrap()
            .to_string();
        assert_eq!(phone_revision, "1", "夹具起始修订应是 1");
        let phone_text = "授权范围：现场核对；复验依据：客户环境观测";
        let phone_note = format!("{{\"text\":\"{phone_text}\"}}");

        // 桌面端受理决定：真实 link-source 把修订推进一格（不是测试改库）。
        let (link_status, linked) = json_of(
            append_tracking_link(
                &server,
                post_endpoint(
                    "/api/v1/delivery-tracking/trk-a/links",
                    vec![("id", "trk-a".to_string())],
                    link_body("wp-other-end-accepts", 1, "k-desktop-accept"),
                ),
            )
            .expect("桌面端受理动作应成功"),
        );
        assert_eq!(link_status, 200, "桌面端受理应成功：{linked}");

        let observations_before = count_rows(&port, "delivery_observations");
        let receipts_before = count_rows(&port, "delivery_command_receipts");

        // 手机按打开时的修订提交 → 409，带双修订差异。
        let mut stale_body = observe_decision_body(&phone_revision, "k-phone-relay");
        stale_body["note"] = serde_json::Value::String(phone_note.clone());
        let (status, conflict) =
            post_decision(&server, &decision_id, stale_body).expect("旧修订应回 409 响应体");
        assert_eq!(status, 409, "未刷新的修订必须被拒：{conflict}");
        assert_eq!(conflict["error"], "DECISION_REVISION_CONFLICT");
        assert_eq!(conflict["expected_revision"], phone_revision);
        assert_eq!(
            count_rows(&port, "delivery_observations"),
            observations_before,
            "被拒的提交不得留观察"
        );

        // 手机**刷新列表**：从列表读到当前修订，而不是从 409 体里抄。
        let refreshed = get_list(&server, "/api/v1/workbench/decisions");
        let refreshed_revision = refreshed["items"][0]["expected_revision"]
            .as_str()
            .expect("刷新后的待决应带修订")
            .to_string();
        assert_eq!(
            refreshed_revision, conflict["current_revision"],
            "409 体里的当前修订必须等于刷新后列表的读数（两端一致）：{refreshed_revision}"
        );
        assert_ne!(refreshed_revision, phone_revision, "刷新后修订必须前进");

        // 手机用**刷新后的修订** + 保留的未发文字重提 → 200。
        let mut fresh_body = observe_decision_body(&refreshed_revision, "k-phone-relay");
        fresh_body["note"] = serde_json::Value::String(phone_note.clone());
        let (status, accepted) =
            post_decision(&server, &decision_id, fresh_body).expect("刷新后重提应受理");
        assert_eq!(status, 200, "刷新后的修订应被受理：{accepted}");
        assert_eq!(accepted["replayed"], false, "被拒那次没占用幂等键");

        // 只留一条决定：观察与回执各只 +1，待决唯一、时间线只有一条首行结论。
        assert_eq!(
            count_rows(&port, "delivery_observations"),
            observations_before + 1,
            "同一决定只留一条观察"
        );
        assert_eq!(
            count_rows(&port, "delivery_command_receipts"),
            receipts_before + 1,
            "同一决定只留一条回执"
        );
        let final_list = get_list(&server, "/api/v1/workbench/decisions");
        assert_eq!(final_list["total"], 1, "接力后仍只有一条待决");
    }

    /// 2.3① 双端并发办理（真线程压力）：两个客户端同时提交同一待决的**同一决定**，
    /// 宿主只写一条观察、一条幂等回执，两端都拿到 200 但只有一端是首次写入。
    ///
    /// 单宿主写者（ADR-0011 + host_lease）下不存在「两个宿主进程写同一库」；
    /// 「两端」是两个客户端经同一宿主的写端口并发到达。这里用两个 OS 线程 +
    /// Barrier 让它们真的同时进入 handler：若幂等去重或 Mutex 串行有缺陷，
    /// 会暴露成两条观察 / 两个 replayed=false。
    ///
    /// 注意边界：两端拿的是**同一把幂等键**（同一决定，例如回包丢失后重试与另一端同时到达）。
    /// 不同幂等键的并发答复当前会各写一条——因为 `observe` 不推进修订、真正的
    /// 「决定受理」动作没有接进工作台写端点，这是规格「另一端被要求重新选择」
    /// 尚未闭环的根因，不是本压力用例能替代的读数。
    #[test]
    fn v16_t1_two_clients_concurrently_submit_one_decision_keep_one() {
        let (server, port) = writable_list_mount("user-dev");
        let opened = get_list(&server, "/api/v1/workbench/decisions");
        assert_eq!(opened["total"], 1, "夹具应有且只有一条待决：{opened}");
        let decision_id = opened["items"][0]["id"]
            .as_str()
            .expect("应有待决")
            .to_string();
        let revision = opened["items"][0]["expected_revision"]
            .as_str()
            .expect("待决应带 expected_revision")
            .to_string();
        assert_eq!(revision, "1", "夹具变了：这条待决的起始修订是 1");

        let observations_before = count_rows(&port, "delivery_observations");
        let receipts_before = count_rows(&port, "delivery_command_receipts");

        let barrier = std::sync::Arc::new(std::sync::Barrier::new(2));
        let responses: Vec<(u16, serde_json::Value)> = std::thread::scope(|scope| {
            let handles: Vec<_> = (0..2)
                .map(|_| {
                    let barrier = std::sync::Arc::clone(&barrier);
                    let server = &server;
                    let decision_id = &decision_id;
                    // 两端拿同一把幂等键 = 同一决定；载荷相同（revision + note + digest 都来自同一模板）。
                    let body = observe_decision_body(&revision, "k-concurrent-one-decision");
                    scope.spawn(move || {
                        barrier.wait();
                        post_decision(server, decision_id, body).expect("并发提交不应报错")
                    })
                })
                .collect();
            handles
                .into_iter()
                .map(|handle| handle.join().expect("提交线程不应 panic"))
                .collect()
        });

        let mut first = 0;
        let mut replayed = 0;
        for (status, body) in &responses {
            assert_eq!(*status, 200, "并发提交都应受理：{body}");
            assert_eq!(body["decision_id"], decision_id, "回执绑回同一条待决");
            assert_eq!(body["action"], "observe");
            if body["replayed"] == true {
                replayed += 1;
            } else {
                first += 1;
            }
        }
        assert_eq!(first, 1, "只有一个线程首次写入：{responses:?}");
        assert_eq!(replayed, 1, "另一个线程应重放：{responses:?}");

        assert_eq!(
            count_rows(&port, "delivery_observations"),
            observations_before + 1,
            "同一决定并发提交只留一条观察"
        );
        assert_eq!(
            count_rows(&port, "delivery_command_receipts"),
            receipts_before + 1,
            "幂等回执也只记一条"
        );

        // 同一决定在时间线上只保留一条：待决仍是原来那条，没有被并发拆成两条。
        let after = get_list(&server, "/api/v1/workbench/decisions");
        assert_eq!(after["total"], 1, "并发提交不得新增待决：{after}");
        assert_eq!(after["items"][0]["id"], decision_id);
    }

    /// 1.6 第四条判据：旧批准不能随（被改过的）草稿自动提交。
    ///
    /// 审签那一刻记下的是「哪一版正文」（`text_revision`）与「哪一版证据」
    /// （`evidence_revision`）。草稿被改之后这两个值都成了旧事实，拿它们去发，
    /// 等于把没人复核过的内容当成已审内容送出去。三条判定都在真发送端点上验：
    /// 旧正文修订 → `SEND_REVISION_MISMATCH`；正文已更新但拿另一版证据 → `SEND_EVIDENCE_MISMATCH`；
    /// 两个值都对上当前版本才受理。
    #[test]
    fn v16_t1_stale_approval_cannot_ride_an_edited_draft() {
        let dest = dest_dir();
        let (server, port) = writable_dispatch_mount(&dest);

        // 审签：记下这一版正文与证据。
        let (draft_id, approved_revision, approved_evidence) = draft_only(&server);
        assert_eq!(approved_revision, 1, "夹具变了：草稿起始修订应为 1");
        assert_eq!(
            approved_evidence, "obs-a",
            "夹具变了：目标证据修订应是这条观察的标识"
        );

        // 另一处真实操作改了正文：同一 `draft_id`、同一证据、修订 +1。
        let (edited_id, current_revision, current_evidence) =
            draft_with_text(&server, "已修复，另附排查说明");
        assert_eq!(edited_id, draft_id, "改正文应落在同一份草稿上");
        assert_eq!(
            current_revision,
            approved_revision + 1,
            "改正文必须推进草稿修订，否则「旧批准」无从区分"
        );
        assert_eq!(current_evidence, approved_evidence, "改正文不改证据修订");

        let intents_before = count_rows(&port, "delivery_send_intents");
        let receipts_before = count_rows(&port, "delivery_command_receipts");

        // ① 旧正文修订：草稿已经到 `current_revision`，审签还停在 `approved_revision`。
        let err = match send_draft_json(
            &server,
            &draft_id,
            approved_revision,
            &approved_evidence,
            "k-stale-approval-text",
        ) {
            Err(err) => err,
            Ok((_, value)) => panic!("旧正文修订不得受理：{value}"),
        };
        assert_eq!(err.status, 409, "旧批准是冲突，不是参数错误");
        assert_eq!(err.code, "SEND_REVISION_MISMATCH");

        // ② 正文已是最新，但拿另一版证据来配：发送命令不能替调用方改这两项。
        let err = match send_draft_json(
            &server,
            &draft_id,
            current_revision,
            "rev-not-reviewed",
            "k-stale-approval-evidence",
        ) {
            Err(err) => err,
            Ok((_, value)) => panic!("未审证据不得受理：{value}"),
        };
        assert_eq!(err.status, 409);
        assert_eq!(err.code, "SEND_EVIDENCE_MISMATCH");

        // 两次拒绝都没有留下意图、没占幂等键、没有外写。
        assert_eq!(
            count_rows(&port, "delivery_send_intents"),
            intents_before,
            "被拒的发送不得建意图"
        );
        assert_eq!(
            count_rows(&port, "delivery_command_receipts"),
            receipts_before,
            "被拒的发送不得占幂等键"
        );
        assert!(
            dest_names(&dest).is_empty(),
            "被拒时目的地必须零文件：{:?}",
            dest_names(&dest)
        );

        // ③ 两个值都对上当前版本才受理——旧批准没有被悄悄补成新的。
        let (status, sent) = send_draft_json(
            &server,
            &draft_id,
            current_revision,
            &approved_evidence,
            "k-current-approval",
        )
        .expect("当前版本的审签应受理");
        assert_eq!(status, 200, "{sent}");
        assert_eq!(sent["draft_id"], draft_id);
        assert_eq!(sent["text_revision"], current_revision);
        assert_eq!(sent["evidence_revision"], approved_evidence);
        assert_eq!(
            count_rows(&port, "delivery_send_intents"),
            intents_before + 1,
            "只建一条意图"
        );
        assert!(
            dest_names(&dest).is_empty(),
            "受理只登记意图，不外写：{:?}",
            dest_names(&dest)
        );
        let _ = std::fs::remove_dir_all(&dest);
    }

    /// 4.3：撤权后提交被拒，零写入。
    #[test]
    fn workbench_decision_after_revoke_is_rejected() {
        let (server, port) = writable_list_mount("user-dev");
        let before = get_list(&server, "/api/v1/workbench/decisions");
        let decision_id = before["items"][0]["id"]
            .as_str()
            .expect("应有待决")
            .to_string();
        let revision = before["items"][0]["expected_revision"]
            .as_str()
            .expect("待决应带 expected_revision")
            .to_string();
        port.with_store_mut(|store| {
            store.execute_batch_for_test(
                "UPDATE project_members SET active = 0
                 WHERE company_id = 'company-1' AND principal_id = 'user-dev';",
            )
        })
        .expect("撤权应可写入");
        let observations = count_rows(&port, "delivery_observations");
        let err = match post_decision(
            &server,
            &decision_id,
            observe_decision_body(&revision, "k-revoked"),
        ) {
            Err(err) => err,
            Ok((_, value)) => panic!("撤权后不得受理：{value}"),
        };
        assert_eq!(err.status, 404);
        assert_eq!(err.code, "BOD_NOT_FOUND");
        assert_eq!(count_rows(&port, "delivery_observations"), observations);
    }

    /// 4.3：同键重放返回首次结果，观察不二写。
    #[test]
    fn workbench_decision_replays_the_same_idempotency_key() {
        let (server, port) = writable_list_mount("user-dev");
        let before = get_list(&server, "/api/v1/workbench/decisions");
        let decision_id = before["items"][0]["id"]
            .as_str()
            .expect("应有待决")
            .to_string();
        let revision = before["items"][0]["expected_revision"]
            .as_str()
            .expect("待决应带 expected_revision")
            .to_string();
        let observations = count_rows(&port, "delivery_observations");
        let (status, first) = post_decision(
            &server,
            &decision_id,
            observe_decision_body(&revision, "k-dec-1"),
        )
        .expect("首次提交应成功");
        assert_eq!(status, 200);
        assert_eq!(first["replayed"], false);
        assert_eq!(first["dispatched"], true);
        assert_eq!(count_rows(&port, "delivery_observations"), observations + 1);
        let (status, replay) = post_decision(
            &server,
            &decision_id,
            observe_decision_body(&revision, "k-dec-1"),
        )
        .expect("重放应成功");
        assert_eq!(status, 200);
        assert_eq!(replay["replayed"], true);
        assert_eq!(count_rows(&port, "delivery_observations"), observations + 1);
    }

    /// 1.11 / PM-T4：旧修订与撤权下的移动提交被宿主拒绝，同一把键只受理一次。
    ///
    /// 与 `v16_t1` **共用** `writable_list_mount` 夹具：同一份事实、同一条待决。
    /// 本切片的决策入口只派发 `observe`，所以「审批被拒」在这里的形态就是「补证提交被拒」——
    /// 不换别的动作码来顶替，否则这条读数证的是另一件事。
    ///
    /// 四段各自独立可读：① 旧修订 409；② 撤权与「不可见」同答；③ 恢复授权后同一把键仍未被
    /// 占用（说明被拒的两次没有留下任何消费痕迹）；④ 回包丢失后同键重发命中回执，不写第二笔。
    /// 「零派发」在每一步之后都重数一遍派发表：审批（这里是一次补证受理）之前没有分发。
    #[test]
    fn pm_t4_stale_revision_and_revoked_authority_reject_the_mobile_submission() {
        const TABLES: &[&str] = &[
            "delivery_observations",
            "delivery_send_intents",
            "delivery_drafts",
            "delivery_command_receipts",
            "delivery_dispatches",
        ];
        let snapshot = |port: &crate::store::read_port::StoreTrackingRead| -> Vec<i64> {
            TABLES.iter().map(|table| count_rows(port, table)).collect()
        };

        let (server, port) = writable_list_mount("user-dev");
        let opened = get_list(&server, "/api/v1/workbench/decisions");
        assert_eq!(opened["total"], 1, "夹具应有且只有一条待决：{opened}");
        let decision_id = opened["items"][0]["id"]
            .as_str()
            .expect("应有待决")
            .to_string();
        let seen = opened["items"][0]["expected_revision"]
            .as_str()
            .expect("待决应带 expected_revision")
            .to_string();
        assert_eq!(seen, "1", "夹具变了：这条待决的起始修订是 1");
        let baseline = snapshot(&port);
        assert_eq!(
            baseline[4], 0,
            "夹具变了：审批前就已经有分发记录，这条判据就没有读数了"
        );

        // ① 旧修订：桌面推进了目标修订，手机仍按打开时看到的那版提交。
        port.with_store_mut(|store| {
            store.execute_batch_for_test(
                "UPDATE delivery_tracking SET resource_version = resource_version + 1
                 WHERE company_id = 'company-1' AND tracking_id = 'trk-a';",
            )
        })
        .expect("目标修订应可推进");
        let (status, conflict) = post_decision(
            &server,
            &decision_id,
            observe_decision_body(&seen, "k-pm-t4"),
        )
        .expect("旧修订应回响应体");
        assert_eq!(status, 409, "旧修订必须被拒：{conflict}");
        assert_eq!(conflict["error"], "DECISION_REVISION_CONFLICT");
        assert_eq!(conflict["decision_id"], decision_id);
        assert_eq!(conflict["expected_revision"], seen);
        assert_ne!(conflict["expected_revision"], conflict["current_revision"]);
        assert_eq!(snapshot(&port), baseline, "被拒的提交不得动任何一张表");

        // ② 撤权：成员被停用后提交，宿主与「这条看不见」同答——回执不携带「存在但无权」。
        port.with_store_mut(|store| {
            store.execute_batch_for_test(
                "UPDATE project_members SET active = 0
                 WHERE company_id = 'company-1' AND principal_id = 'user-dev';",
            )
        })
        .expect("撤权应可写入");
        let revoked = post_decision(
            &server,
            &decision_id,
            observe_decision_body(&seen, "k-pm-t4"),
        );
        match revoked {
            Err(err) => {
                assert_eq!(err.status, 404, "撤权应与不可见同答：{}", err.code);
                assert_eq!(err.code, "BOD_NOT_FOUND");
            }
            Ok((_, value)) => panic!("撤权后不得受理：{value}"),
        }
        assert_eq!(snapshot(&port), baseline, "撤权被拒同样零写入");

        // ③ 恢复授权后按刷新到的新修订提交：同一把键仍未被占用（前两次没有消费它）。
        port.with_store_mut(|store| {
            store.execute_batch_for_test(
                "UPDATE project_members SET active = 1
                 WHERE company_id = 'company-1' AND principal_id = 'user-dev';",
            )
        })
        .expect("恢复授权应可写入");
        let refreshed = get_list(&server, "/api/v1/workbench/decisions");
        let current = refreshed["items"][0]["expected_revision"]
            .as_str()
            .expect("待决应带 expected_revision")
            .to_string();
        assert_ne!(current, seen, "① 之后修订已经变了：{current}");
        let (status, accepted) = post_decision(
            &server,
            &decision_id,
            observe_decision_body(&current, "k-pm-t4"),
        )
        .expect("按新修订提交应受理");
        assert_eq!(status, 200);
        assert_eq!(accepted["replayed"], false, "旧键没有被前两次拒绝占用");
        assert_eq!(accepted["dispatched"], true);
        let after_accept = snapshot(&port);
        assert_eq!(after_accept[0], baseline[0] + 1, "只多一条观察");
        assert_eq!(after_accept[1], baseline[1], "补证不建发送意图");
        assert_eq!(after_accept[2], baseline[2], "补证不落草稿");
        assert_eq!(after_accept[3], baseline[3] + 1, "只多一条命令回执");
        assert_eq!(after_accept[4], baseline[4], "补证不是分发：派发表一条不动");

        // ④ 回包丢失：同键重发就是「查询原提交」——命中回执，不再写第二笔。
        let (status, replay) = post_decision(
            &server,
            &decision_id,
            observe_decision_body(&current, "k-pm-t4"),
        )
        .expect("同键重发应命中回执");
        assert_eq!(status, 200);
        assert_eq!(replay["replayed"], true);
        assert_eq!(
            replay["dispatched"], false,
            "重放没有写第二笔，不能报成「本次记了一笔」"
        );
        assert_eq!(
            snapshot(&port),
            after_accept,
            "重放之后四张业务表与派发表都必须逐字不变"
        );
    }

    /// 6.4：屏幕 3.2 装配出的请求体，喂给 4.2/4.3 同一夹具的提交入口必须被受理。
    ///
    /// 请求体来自 `apps/workbench/testdata/screen32-observe.json`——正是前端用例
    /// `screen32.test.ts` 断言的同一份文本。两边共用一个文件，字段改名时不会各测各的绿：
    /// 前端改了字段名，`WorkbenchDecisionRequest` 的 `deny_unknown_fields` 在这里就报错。
    #[test]
    fn workbench_decision_accepts_the_workbench_request_body() {
        const BODY: &str = include_str!("../../../apps/workbench/testdata/screen32-observe.json");
        let (server, port) = writable_list_mount("user-dev");
        let before = get_list(&server, "/api/v1/workbench/decisions");
        assert_eq!(
            before["items"][0]["id"], "coverage:trk-a:t-a",
            "夹具变了：屏幕 3.2 的那份请求体是按这条待决装配的"
        );
        assert_eq!(
            before["items"][0]["expected_revision"], "1",
            "夹具的修订变了：请求体里的 expected_revision 要一起改"
        );
        let body: serde_json::Value = serde_json::from_str(BODY).expect("请求体应是合法 JSON");
        let observations = count_rows(&port, "delivery_observations");

        let (status, receipt) = post_decision(&server, "coverage:trk-a:t-a", body)
            .expect("屏幕 3.2 装配的请求体应被受理");
        assert_eq!(status, 200);
        assert_eq!(receipt["action"], "observe");
        assert_eq!(receipt["replayed"], false);
        assert_eq!(receipt["dispatched"], true);
        assert_eq!(count_rows(&port, "delivery_observations"), observations + 1);

        // 备注与观察时刻原样落库：界面写的「什么时候看到的」不能被宿主收文时刻替换。
        let stored: String = port
            .with_store_mut(|store| {
                store
                    .read_connection()
                    .query_row(
                        "SELECT note || '|' || observed_at FROM delivery_observations
                         WHERE source_ref = 'workbench-decision:coverage:trk-a:t-a'",
                        [],
                        |row| row.get(0),
                    )
                    .map_err(crate::store::StoreError::Sql)
            })
            .expect("补证应落库");
        assert_eq!(
            stored,
            "复验：现场版本 3.5.2，界面已修复|2026-12-01T10:00:00Z"
        );
    }

    /// 评审 CR-001：经 HTTP 提交的补证必须把**版本**原样落库。
    ///
    /// 之前这一行把 `digest` 填进 `revision`，于是「同一版本两份摘要」这条判据
    /// 永远造不出来：版本随摘要一起变，`digest_conflict` 每次都只看到一组唯一摘要，
    /// 冲突再也报不出来。这条用例同时钉两件事——存储行里的版本是调用方给的值，
    /// 且冲突真的让目标停在待核实（而不是停在「缺验证」这类别的原因上）。
    #[test]
    fn observe_decision_keeps_the_revision_so_digest_conflict_surfaces() {
        let (server, port) = writable_list_mount("user-dev");
        // 先种一条带摘要的连接器证据：两项目夹具只写了版本，摘要留空。
        // 留空的摘要会被 `digest_conflict` 跳过（空摘要不构成「描述了内容」）。
        // 观察表是 append-only（`UPDATE` 被触发器拒绝），所以这里只能追加，不能改 `obs-a`。
        port.with_store_mut(|store| {
            store.execute_batch_for_test(
                "INSERT INTO delivery_observations (
                     observation_id, company_id, tracking_id, target_id, kind, source_kind,
                     source_ref, revision, digest, actor_id, authorized,
                     observed_at, observed_at_ms, recorded_at_ms)
                 VALUES ('obs-connector-digest', 'company-1', 'trk-a', 't-a', 'deployment',
                         'connector', 'conn-a', 'rev-a', 'sha256:connector', 'user-dev', 1,
                         '2026-11-20T00:00:00Z', 1000, 1000);",
            )
        })
        .expect("连接器证据应可追加");

        let before = get_list(&server, "/api/v1/workbench/decisions");
        let decision_id = before["items"][0]["id"]
            .as_str()
            .expect("应有待决")
            .to_string();
        let expected = before["items"][0]["expected_revision"]
            .as_str()
            .expect("待决应带 expected_revision")
            .to_string();

        let mut body = observe_decision_body(&expected, "k-conflict");
        // 同一个版本（rev-a），不同摘要：这正是要保留两者的那种冲突。
        body["revision"] = serde_json::json!("rev-a");
        let (status, _) = post_decision(&server, &decision_id, body).expect("补证应受理");
        assert_eq!(status, 200);

        let stored: String = port
            .with_store_mut(|store| {
                store
                    .read_connection()
                    .query_row(
                        "SELECT revision || '|' || digest FROM delivery_observations
                         WHERE source_ref LIKE 'workbench-decision:%'",
                        [],
                        |row| row.get(0),
                    )
                    .map_err(crate::store::StoreError::Sql)
            })
            .expect("补证应落库");
        assert_eq!(
            stored, "rev-a|sha256:workbench",
            "版本必须原样落库；拿摘要冒充版本会让冲突判据永不成立"
        );

        let view = get_json(&server, "trk-a");
        assert_eq!(
            view["targets"][0]["verdict"], "pending-verification",
            "同版本双摘要必须停在待核实：{view}"
        );
        let reason = view["targets"][0]["reason"].as_str().unwrap_or("");
        assert!(
            reason.contains("2 个不同摘要"),
            "原因应指名冲突的版本与摘要，实际：{reason}"
        );
        assert!(
            reason.contains("rev-a"),
            "原因应带上冲突发生在哪个版本，实际：{reason}"
        );
    }

    fn post_assignment(
        server: &HostServer,
        body: serde_json::Value,
    ) -> Result<(u16, serde_json::Value), RouteError> {
        submit_workbench_assignment(
            server,
            post_endpoint("/api/v1/workbench/assignments", Vec::new(), body),
        )
        .map(json_of)
    }

    /// 4.4：需求/问题单等未开放类型稳定拒绝，零行。
    #[test]
    fn workbench_assignment_closed_types_write_nothing() {
        let (server, port) = writable_mount();
        let tracking = count_rows(&port, "delivery_tracking");
        let drafts = count_rows(&port, "delivery_drafts");
        let outbox = count_rows(&port, "outbox_deliveries");
        for kind in ["requirement", "issue", "design", "test", "scene-pack"] {
            let err = match post_assignment(
                &server,
                serde_json::json!({
                    "kind": kind,
                    "project_id": "project-1",
                    "idempotency_key": format!("k-{kind}")
                }),
            ) {
                Err(err) => err,
                Ok((_, value)) => panic!("{kind} 不得写入：{value}"),
            };
            assert_eq!(err.status, 422, "{kind}");
            assert_eq!(
                err.code,
                crate::workbench_ia::ASSIGNMENT_TYPE_NOT_OPEN,
                "{kind}"
            );
        }
        assert_eq!(count_rows(&port, "delivery_tracking"), tracking);
        assert_eq!(count_rows(&port, "delivery_drafts"), drafts);
        assert_eq!(count_rows(&port, "outbox_deliveries"), outbox);
    }

    /// 4.4：import-artifact 走既有导入，返回跟踪项与修订。
    #[test]
    fn workbench_assignment_import_artifact_creates_tracking() {
        let (server, port) = writable_mount();
        let (status, body) = post_assignment(
            &server,
            serde_json::json!({
                "kind": "import-artifact",
                "project_id": "project-1",
                "idempotency_key": "k-assign-1",
                "source": {
                    "connection_id": "gh-1",
                    "object_type": "pull-request",
                    "object_id": "PR_kw318",
                    "url": "acme/web#318",
                    "observed_at": "2026-11-29T12:00:00Z"
                },
                "targets": [{"customer_id": "acme", "environment": "prod"}],
                "acceptance": "登录偶发 500"
            }),
        )
        .expect("已有成果导入应成功");
        assert_eq!(status, 200);
        assert_eq!(body["kind"], "import-artifact");
        assert_eq!(body["created"], true);
        let tracking_id = body["tracking_id"].as_str().expect("应有跟踪项");
        assert_eq!(count_rows(&port, "delivery_tracking"), 1);
        assert_eq!(count_rows(&port, "delivery_drafts"), 0);
        assert_eq!(count_rows(&port, "outbox_deliveries"), 0);
        let view = get_json(&server, tracking_id);
        assert_eq!(view["version"], body["version"]);
        let list = get_list(&server, "/api/v1/workbench/assignments");
        assert_eq!(list["total"], 1);
        assert_eq!(list["items"][0]["tracking_id"], tracking_id);
    }

    /// 屏幕 3.1 的草稿入口。返回 `(draft_id, revision, evidence_revision)`。
    fn save_draft_with_text(server: &HostServer, text: &str) -> (String, u64, String) {
        let (status, draft) = json_of(
            create_tracking_draft(
                server,
                post_endpoint(
                    "/api/v1/feedback-receipts/tracking-1/drafts",
                    vec![("id", "tracking-1".to_string())],
                    serde_json::json!({
                        "target": {"customer_id": "customer-a", "environment": "prod"},
                        "purpose": "fixed-notice",
                        "evidence_revision": "",
                        "references": [],
                        "gaps": [],
                        "text": text
                    }),
                ),
            )
            .expect("草稿应可保存"),
        );
        assert_eq!(status, 200, "{draft}");
        (
            draft["draft_id"].as_str().expect("草稿 ID").to_string(),
            draft["revision"].as_u64().expect("草稿修订"),
            draft["evidence_revision"]
                .as_str()
                .expect("证据修订")
                .to_string(),
        )
    }

    /// 6.3 判据一：保存草稿后 outbox 为 0。
    ///
    /// 「草稿未提交」不能靠界面上的文案保证，只能靠这张表仍是空的。发送意图表一起断言：
    /// 草稿若顺手登记了意图，outbox 为 0 也可能只是还没派发。
    #[test]
    fn http_draft_save_leaves_outbox_and_intents_empty() {
        let (server, port) = writable_correction_mount();
        let before = count_rows(&port, "delivery_drafts");
        let (draft_id, revision, _) = save_draft_with_text(&server, "初稿：已按约定修复");
        assert!(!draft_id.is_empty());
        assert!(revision >= 1, "草稿应有修订号：{revision}");
        assert_eq!(
            count_rows(&port, "delivery_drafts"),
            before + 1,
            "草稿必须真的落库，否则「未提交」无从谈起"
        );
        assert_eq!(
            count_rows(&port, "delivery_send_intents"),
            0,
            "保存草稿不得登记发送意图"
        );
        assert_eq!(
            count_rows(&port, "outbox_deliveries"),
            0,
            "保存草稿不得产生出站行"
        );
    }

    /// 6.3 判据二：提交走 HTTP 幂等键，同键重放返回首次受理。
    #[test]
    fn http_draft_send_replays_on_the_same_idempotency_key() {
        let (server, port) = writable_correction_mount();
        let (draft_id, revision, evidence) = save_draft_with_text(&server, "已按约定修复");
        let body = serde_json::json!({
            "text_revision": revision,
            "evidence_revision": evidence,
            "target_channel": "channel-local",
            "idempotency_key": "k-http-send-1"
        });
        let send = |payload: serde_json::Value| {
            json_of(
                send_tracking_draft(
                    &server,
                    post_endpoint(
                        &format!("/api/v1/feedback-receipts/tracking-1/drafts/{draft_id}/send"),
                        vec![
                            ("id", "tracking-1".to_string()),
                            ("draft_id", draft_id.clone()),
                        ],
                        payload,
                    ),
                )
                .expect("发送应受理"),
            )
        };

        let (status, first) = send(body.clone());
        assert_eq!(status, 200, "{first}");
        assert_eq!(first["replayed"], false, "首次不得标成重放：{first}");
        assert_eq!(count_rows(&port, "delivery_send_intents"), 1);
        assert_eq!(count_rows(&port, "outbox_deliveries"), 1);

        let (status, second) = send(body);
        assert_eq!(status, 200, "{second}");
        assert_eq!(
            second["replayed"], true,
            "同键必须落回首次受理，而不是再发一次：{second}"
        );
        assert_eq!(
            second["send_intent_id"], first["send_intent_id"],
            "重放要给同一个意图 ID，否则调用方无法拿它去对账"
        );
        assert_eq!(
            count_rows(&port, "delivery_send_intents"),
            1,
            "重放不得追加意图"
        );
        assert_eq!(
            count_rows(&port, "outbox_deliveries"),
            1,
            "重放不得追加出站行"
        );
    }

    /// 6.3：交办提交也走同一套幂等语义。响应没有 `replayed`，用 `created` 与行数判。
    #[test]
    fn http_assignment_replays_on_the_same_idempotency_key() {
        let (server, port) = writable_mount();
        let body = serde_json::json!({
            "kind": "import-artifact",
            "project_id": "project-1",
            "idempotency_key": "k-assign-replay",
            "source": {
                "connection_id": "gh-1",
                "object_type": "pull-request",
                "object_id": "PR_kw318",
                "url": "acme/web#318",
                "observed_at": "2026-11-29T12:00:00Z"
            },
            "targets": [{"customer_id": "acme", "environment": "prod"}],
            "acceptance": "登录偶发 500"
        });
        let (status, first) = post_assignment(&server, body.clone()).expect("首次导入应成功");
        assert_eq!(status, 200);
        assert_eq!(first["created"], true);
        let tracking = count_rows(&port, "delivery_tracking");

        let (status, second) = post_assignment(&server, body).expect("重放应成功");
        assert_eq!(status, 200);
        assert_eq!(second["created"], false, "同键重放不是新建：{second}");
        assert_eq!(
            second["tracking_id"], first["tracking_id"],
            "重放要给同一个宿主引用"
        );
        assert_eq!(second["version"], first["version"], "重放不得推进版本");
        assert_eq!(
            count_rows(&port, "delivery_tracking"),
            tracking,
            "重放不得追加跟踪项"
        );
        assert_eq!(count_rows(&port, "outbox_deliveries"), 0, "导入不是出站");
    }

    // -----------------------------------------------------------------------
    // 6.5 交付物详情（屏幕 3.3–3.4）
    // -----------------------------------------------------------------------

    /// 两客户共享同一跟踪项；甲有分发 + 现场观察 + 验证通过，乙只有一条旧的部署观察。
    ///
    /// 甲、乙刻意共享同一个制品修订 `rev-1`：规格要求「同一制品被两个目标引用时，
    /// 各目标的验收与回执独立呈现」，共享制品才测得出「结论没被对方传染」。
    fn store_with_detail() -> crate::store::SqliteStore {
        let store = crate::store::SqliteStore::in_memory(&config()).expect("内存库应可打开");
        store
            .execute_batch_for_test(
                "INSERT INTO delivery_tracking (
                     tracking_id, company_id, project_id, title, resource_version,
                     created_at_ms, updated_at_ms)
                 VALUES ('tracking-1', 'company-1', 'project-1', '共享制品的交付', 5, 1000, 1000);
                 INSERT INTO delivery_targets (
                     target_id, company_id, tracking_id, customer_id, environment,
                     acceptance, switch_state, population_known, created_at_ms, updated_at_ms)
                 VALUES
                   ('target-a', 'company-1', 'tracking-1', 'customer-a', 'prod',
                    '验收条款：现场可用', 'synced', 1, 1000, 1000),
                   ('target-b', 'company-1', 'tracking-1', 'customer-b', 'prod',
                    '验收条款：现场可用', 'synced', 1, 1000, 1000);
                 INSERT INTO delivery_observations (
                     observation_id, company_id, tracking_id, target_id, kind, source_kind,
                     source_ref, revision, digest, artifact_revision, actor_id, authorized,
                     observed_at, observed_at_ms, recorded_at_ms)
                 VALUES
                   ('obs-a', 'company-1', 'tracking-1', 'target-a', 'deployment', 'connector',
                    'conn-a', 'rev-a', 'sha256:aaa', 'rev-1', 'user-dev', 1,
                    '2026-11-20T00:00:00Z', 1000, 1000),
                   ('obs-b', 'company-1', 'tracking-1', 'target-b', 'deployment', 'connector',
                    'conn-b', 'rev-b', 'sha256:aaa', 'rev-1', 'user-dev', 1,
                    '2026-11-18T00:00:00Z', 900, 900);
                 INSERT INTO verification_records (record_id, company_id, revision_id, state,
                     actor_id, reason, evidence_refs, verification_rules, environment, observed_at_ms)
                 VALUES ('vr-1', 'company-1', 'rev-1', 'verified', 'ci', '', '[]', 'smoke', 'prod', 1001);
                 INSERT INTO delivery_dispatches (
                     dispatch_id, company_id, project_id, tracking_id, target_id,
                     artifact_revision, verdict, verdict_evidence_revision, channel,
                     dest_environment, dest_identity, accepted_by, created_at_ms)
                 VALUES ('disp-a', 'company-1', 'project-1', 'tracking-1', 'target-a',
                         'rev-1', 'covered', 'rev-1', 'deploy', 'prod', 'deploy-bot',
                         'user-dev', 2000);
                 INSERT INTO delivery_drafts (
                     draft_id, company_id, tracking_id, target_id, purpose, status, revision,
                     evidence_revision, recipients_json, references_json, gaps_json, text,
                     summary, authored_by, created_at_ms, updated_at_ms)
                 VALUES ('draft-1', 'company-1', 'tracking-1', 'target-a', 'fixed-notice', 'draft',
                         2, 'rev-1', '[]', '[]', '[]', '已修复', '修复通知', 'user-dev', 1500, 1500);
                 INSERT INTO delivery_send_intents (
                     send_intent_id, company_id, tracking_id, draft_id, target_channel,
                     text_revision, evidence_revision, status, accepted_by, created_at_ms,
                     updated_at_ms)
                 VALUES ('si-1', 'company-1', 'tracking-1', 'draft-1', 'deploy',
                         2, 'rev-1', 'prepared', 'user-dev', 1600, 1600);
                 INSERT INTO delivery_corrections (
                     correction_id, company_id, tracking_id, previous_send_intent_id,
                     operation, reason, affected_json, coverage, replacement_draft_id,
                     created_by, correlation_id, decided_at, created_at_ms)
                 VALUES ('cor-1', 'company-1', 'tracking-1', 'si-1', 'withdraw',
                         '依据撤回：现场是旧版', '[\"target-a\"]', 'partial', '',
                         'user-dev', 'corr-1', '2026-11-21T00:00:00Z', 2100),
                        ('cor-2', 'company-1', 'tracking-1', 'si-1', 'supersede',
                         '改用新依据重发', '[\"target-a\"]', 'partial', 'draft-1',
                         'user-dev', 'corr-2', '2026-11-22T00:00:00Z', 2200);
                 INSERT INTO project_members (
                     company_id, project_id, principal_id, kind, revision, active, updated_at_ms)
                 VALUES ('company-1', 'project-1', 'user-dev', 'user', 1, 1, 1000);
                 INSERT INTO customer_bindings (
                     company_id, principal_id, customer_id, revision, active, updated_at_ms)
                 VALUES
                   ('company-1', 'user-cust-a', 'customer-a', 1, 1, 1000),
                   ('company-1', 'user-cust-none', 'customer-z', 1, 1, 1000);",
            )
            .expect("详情夹具应写入成功");
        store
    }

    fn detail_mount(principal: &str) -> HostServer {
        let port = std::sync::Arc::new(crate::store::read_port::StoreTrackingRead::new(
            store_with_detail(),
        ));
        bind_host("wb-detail").with_delivery(port, actor(principal))
    }

    fn get_detail(server: &HostServer, tracking_id: &str) -> Result<serde_json::Value, RouteError> {
        let endpoint = EndpointRequest {
            request: crate::http_router::Request::new(
                "GET",
                &format!("/api/v1/workbench/deliverables/{tracking_id}"),
            ),
            params: vec![("id", tracking_id.to_string())],
            subject: None,
        };
        read_workbench_deliverable_detail(server, endpoint).map(|reply| json_of(reply).1)
    }

    /// 在详情里按客户找目标。找不到就 panic 并打出整份详情——静默跳过会让
    /// 「目标被裁掉了」看起来像「这条断言通过了」。
    fn detail_target_of<'a>(
        detail: &'a serde_json::Value,
        customer: &str,
    ) -> &'a serde_json::Value {
        detail["targets"]
            .as_array()
            .expect("targets 是数组")
            .iter()
            .find(|target| target["target"]["customer_id"] == customer)
            .unwrap_or_else(|| panic!("详情里缺 {customer}：{detail}"))
    }

    // -----------------------------------------------------------------------
    // V16-T4：执行器完成、CI 通过、客户 A 仍运行旧版
    // -----------------------------------------------------------------------

    /// 一个客户目标，三条事实可独立摆放。
    ///
    /// - 分发 `disp-t4`：执行器已受理，交付的是 `rev-1`（事实一）；
    /// - 验证记录按 `rev-1` 归属，状态由 `verification_state` 给（事实二）；
    /// - 部署观察 `rev-1` 在 T1，`rollback` 为真时再追加一条回到 `rev-old` 的回滚观察（事实三）。
    ///
    /// 刻意只造一条目标：V16-T4 说的是「对同一个客户，三件事同时成立」，两个客户会引入
    /// 「谁借了谁的分发」这种与本案无关的变量。
    fn store_v16_t4(rollback: bool, verification_state: &str) -> crate::store::SqliteStore {
        let store = crate::store::SqliteStore::in_memory(&config()).expect("内存库应可打开");
        let rollback_sql = if rollback {
            "INSERT INTO delivery_observations (
                 observation_id, company_id, tracking_id, target_id, kind, source_kind,
                 source_ref, revision, digest, artifact_revision, actor_id, authorized,
                 observed_at, observed_at_ms, recorded_at_ms)
             VALUES ('obs-t4-old', 'company-1', 'trk-t4', 'target-t4', 'rollback', 'connector',
                     'conn-t4', 'rev-old', 'sha256:old', 'rev-1', 'user-dev', 1,
                     '2026-12-01T09:00:00Z', 2000, 2000);"
        } else {
            ""
        };
        store
            .execute_batch_for_test(&format!(
                "INSERT INTO delivery_tracking (
                     tracking_id, company_id, project_id, title, resource_version,
                     created_at_ms, updated_at_ms)
                 VALUES ('trk-t4', 'company-1', 'project-1', '执行器完成但客户仍在旧版', 1, 1000, 1000);
                 INSERT INTO delivery_targets (
                     target_id, company_id, tracking_id, customer_id, environment,
                     acceptance, switch_state, population_known, created_at_ms, updated_at_ms)
                 VALUES ('target-t4', 'company-1', 'trk-t4', 'customer-a', 'prod',
                         '验收条款：现场可用', 'synced', 1, 1000, 1000);
                 INSERT INTO delivery_observations (
                     observation_id, company_id, tracking_id, target_id, kind, source_kind,
                     source_ref, revision, digest, artifact_revision, actor_id, authorized,
                     observed_at, observed_at_ms, recorded_at_ms)
                 VALUES ('obs-t4-new', 'company-1', 'trk-t4', 'target-t4', 'deployment', 'connector',
                         'conn-t4', 'rev-1', 'sha256:new', 'rev-1', 'user-dev', 1,
                         '2026-11-30T09:00:00Z', 1000, 1000);
                 {rollback_sql}
                 INSERT INTO verification_records (record_id, company_id, revision_id, state,
                     actor_id, reason, evidence_refs, verification_rules, environment, observed_at_ms)
                 VALUES ('vr-t4', 'company-1', 'rev-1', '{verification_state}', 'ci', '', '[]',
                         'smoke', 'prod', 1001);
                 INSERT INTO delivery_dispatches (
                     dispatch_id, company_id, project_id, tracking_id, target_id,
                     artifact_revision, verdict, verdict_evidence_revision, channel,
                     dest_environment, dest_identity, accepted_by, created_at_ms)
                 VALUES ('disp-t4', 'company-1', 'project-1', 'trk-t4', 'target-t4',
                         'rev-1', 'covered', 'rev-1', 'deploy', 'prod', 'deploy-bot',
                         'user-dev', 2000);
                 INSERT INTO project_members (
                     company_id, project_id, principal_id, kind, revision, active, updated_at_ms)
                 VALUES ('company-1', 'project-1', 'user-dev', 'user', 1, 1, 1000);",
            ))
            .expect("V16-T4 夹具应写入");
        store
    }

    fn v16_t4_mount(rollback: bool, verification_state: &str) -> HostServer {
        let port = std::sync::Arc::new(crate::store::read_port::StoreTrackingRead::new(
            store_v16_t4(rollback, verification_state),
        ));
        bind_host("v16-t4").with_delivery(port, actor("user-dev"))
    }

    /// V16-T4 缺口① 的夹具：本次交付是 `rev-2`，现场观察到的仍是 `rev-1`。
    ///
    /// 这是「客户 A 仍运行旧版」最容易被判错的一种形态——**有**一条部署观察，
    /// 所以只看「部署过没有」会得出 `covered`；只有比对制品修订才看得出装的是旧包。
    fn v16_t4_stale_site() -> HostServer {
        let store = store_v16_t4(false, "verified");
        store
            .execute_batch_for_test(
                "UPDATE delivery_dispatches SET artifact_revision = 'rev-2'
                 WHERE dispatch_id = 'disp-t4';",
            )
            .expect("改这次交付的制品修订应成功");
        let port = std::sync::Arc::new(crate::store::read_port::StoreTrackingRead::new(store));
        bind_host("v16-t4-stale").with_delivery(port, actor("user-dev"))
    }

    fn only_target(body: &serde_json::Value) -> &serde_json::Value {
        let targets = body["targets"].as_array().expect("targets 是数组");
        assert_eq!(targets.len(), 1, "只应有一个客户目标：{body}");
        &targets[0]
    }

    /// V16-T4：执行器完成 + CI 通过 + 客户 A 仍运行旧版。
    ///
    /// 三条事实各占一格，谁也不从谁推出来——合成一个状态码时，这句话根本说不出来，
    /// 而「还不能说已修复」的全部理由就是这句话同时成立。
    ///
    /// 出口读数：分发 `rev-1` / 验证 `passed` / 现场 `rolled-back` 到 `rev-old`；
    /// 结论 `pending-verification` 且原因指向现场回滚；没有客户已使用的验收回执；
    /// 允许动作里没有 `deploy-*`（本切片未声明部署能力，专项不适用）。
    #[test]
    fn v16_t4_executor_done_ci_passed_customer_still_on_old_version() {
        let server = v16_t4_mount(true, "verified");
        let body = get_detail(&server, "trk-t4").expect("成员应可读详情");
        let target = only_target(&body);

        // 事实一：执行器完成——分发已受理，交付的是 rev-1。
        assert_eq!(
            target["distribution"]["artifact_revision"], "rev-1",
            "执行器完成这一格应由分发承载：{target}"
        );
        // 事实二：CI 通过——验证结论按制品修订归属。
        assert_eq!(
            target["verification"]["conclusion"], "passed",
            "CI 通过这一格不得被现场改写：{target}"
        );
        // 事实三：客户现场仍是旧版——回滚观察晚于部署观察。
        assert_eq!(
            target["field"]["deployment"], "rolled-back",
            "客户仍在旧版这一格必须如实呈现：{target}"
        );
        assert_eq!(
            target["field"]["revision"], "rev-old",
            "现场那一版是旧版，不是新交付的 rev-1：{target}"
        );
        // 三条事实互不推导的第一层：验证通过没有把现场写成 observed。
        assert_ne!(
            target["verification"]["conclusion"], target["field"]["deployment"],
            "两格是不同的维度，取值不应相同"
        );

        // 客户目标保持未满足。
        assert_eq!(
            target["verdict"], "pending-verification",
            "现场在旧版时不得声称已覆盖：{target}"
        );
        let reason = target["reason"].as_str().unwrap_or_default();
        assert!(
            reason.contains("回滚"),
            "原因要说明现场退回旧版，而不是笼统的「待核实」：{reason}"
        );

        // 没有客户已使用的验收回执：本仓没有这个来源，字段不能凭空出现——
        // 一个恒 false 的字段会被读成「查过了，没有」。
        assert!(
            target.get("customer_used_receipt").is_none()
                && body.get("customer_used_receipt").is_none()
                && target.get("customer_used").is_none(),
            "不得凭空输出验收回执：{body}"
        );

        // 部署命令专项仅对声明该能力者适用；本切片没有声明，允许动作里就不该有它。
        // 动作码只出现在跟踪项视图（详情视图没有这个字段），所以这里读另一条读面。
        let view = get_json(&server, "trk-t4");
        let actions = view["allowed_actions"]
            .as_array()
            .expect("allowed_actions 必有");
        assert!(
            actions
                .iter()
                .all(|action| !action.as_str().unwrap_or("").starts_with("deploy")),
            "未声明部署能力却给出部署动作：{actions:?}"
        );
    }

    /// V16-T4 缺口①：现场有部署观察，但装的是**旧包**。
    ///
    /// 修之前这条会读出 `covered`：判定只问「有没有部署观察」，不问「装的是不是
    /// 这次交付的那一版」。于是「客户仍运行旧版」被系统说成「已覆盖」。
    ///
    /// 走的是真 SQL 读路径（分发 → 目标 → 观察 → 验证 → 判定），不是纯函数：
    /// 判定改对了而读路径没把分发修订带进来，这条会红。
    #[test]
    fn v16_t4_deployment_of_an_older_artifact_is_not_coverage() {
        let server = v16_t4_stale_site();
        let body = get_detail(&server, "trk-t4").expect("成员应可读详情");
        let target = only_target(&body);

        // 三格事实各自都在，谁也不缺：这正是「看起来都做了」的现场。
        assert_eq!(
            target["distribution"]["artifact_revision"], "rev-2",
            "本次交付的是 rev-2：{target}"
        );
        assert_eq!(
            target["field"]["deployment"], "observed",
            "现场确实有部署观察：{target}"
        );
        assert_eq!(
            target["field"]["revision"], "rev-1",
            "但那条部署装的是 rev-1：{target}"
        );
        assert_eq!(
            target["verification"]["conclusion"], "passed",
            "验证也通过了——三条都成立，仍然不能说这一版生效：{target}"
        );

        assert_eq!(
            target["verdict"], "pending-verification",
            "装了别的版本不等于这一版生效：{target}"
        );
        let reason = target["reason"].as_str().unwrap_or_default();
        assert!(
            reason.contains("rev-1") && reason.contains("rev-2"),
            "原因要把现场那一版与交付那一版都说出来：{reason}"
        );
    }

    /// V16-T4 缺口①的反向守卫：交付与现场是同一个制品 → 仍然 `covered`。
    ///
    /// 少了这一半，上一条只证明了「加了比较之后永远待核实」。
    #[test]
    fn v16_t4_matching_artifact_revision_still_counts_as_coverage() {
        let server = v16_t4_mount(false, "verified");
        let body = get_detail(&server, "trk-t4").expect("成员应可读详情");
        let target = only_target(&body);
        assert_eq!(target["distribution"]["artifact_revision"], "rev-1");
        assert_eq!(target["field"]["revision"], "rev-1");
        assert_eq!(
            target["verdict"], "covered",
            "现场装的就是交付的那一版：{target}"
        );
    }

    /// V16-T4 反例：三条事实互不推导——只动一条，另外两条不动，结论跟着动的那一条走。
    ///
    /// 若任何一条能从另一条推出来，下面三组读数不可能同时成立：
    /// 甲（现场旧版 + CI 通过）→ 待核实；乙（现场已装 rev-1 + CI 通过）→ 已覆盖；
    /// 丙（现场已装 rev-1 + CI 未通过）→ 待核实。乙、丙之间只差验证，甲、乙之间只差现场。
    #[test]
    fn v16_t4_facts_do_not_derive_from_each_other() {
        let old = v16_t4_mount(true, "verified");
        let old_body = get_detail(&old, "trk-t4").expect("成员应可读详情");
        let old_target = only_target(&old_body);
        assert_eq!(
            old_target["verdict"], "pending-verification",
            "{old_target}"
        );
        assert_eq!(old_target["verification"]["conclusion"], "passed");

        let shipped = v16_t4_mount(false, "verified");
        let shipped_body = get_detail(&shipped, "trk-t4").expect("成员应可读详情");
        let shipped_target = only_target(&shipped_body);
        assert_eq!(
            shipped_target["field"]["deployment"], "observed",
            "现场已装上 rev-1：{shipped_target}"
        );
        assert_eq!(
            shipped_target["verdict"], "covered",
            "现场观察 + CI 通过 + 开关与人群齐备才算覆盖：{shipped_target}"
        );
        // 只动了现场：分发那一格逐字未变，验证结论也未变。
        // 不比整格：`evidence_revision` 指的是「判定所依据的那条证据」，现场变了它就该跟着变
        // ——把它也比进来，等于要求系统在换了依据之后仍指着旧证据。
        assert_eq!(
            shipped_target["distribution"], old_target["distribution"],
            "现场变化不得改写分发事实"
        );
        assert_eq!(
            shipped_target["verification"]["conclusion"], old_target["verification"]["conclusion"],
            "现场变化不得改写验证结论"
        );

        let failing = v16_t4_mount(false, "rejected");
        let failing_body = get_detail(&failing, "trk-t4").expect("成员应可读详情");
        let failing_target = only_target(&failing_body);
        assert_eq!(
            failing_target["field"]["deployment"], "observed",
            "验证失败不得把现场改写成未观察：{failing_target}"
        );
        assert_eq!(
            failing_target["verdict"], "pending-verification",
            "CI 未通过时不得因为现场已装就说已覆盖：{failing_target}"
        );
        let reason = failing_target["reason"].as_str().unwrap_or_default();
        assert!(
            reason.contains("failed"),
            "原因要指向验证结论，而不是现场：{reason}"
        );
        // 只动了验证：现场那一格与乙逐字相同。
        assert_eq!(
            failing_target["field"], shipped_target["field"],
            "验证结论不得改写现场事实"
        );
    }

    // -----------------------------------------------------------------------
    // V16-T5：零 Agent 人工作业——手机补证签收，之后制品更正
    // -----------------------------------------------------------------------

    /// 甲、乙都先到「已覆盖」，再只改甲的那份制品。
    ///
    /// 为什么要补两条带 `artifact_revision` 的观察：判定侧的验证结论是
    /// `verification_records.revision_id = observations.artifact_revision` 关联出来的，
    /// 既有夹具的观察没有这一列，结论恒为 Unknown、两目标都是待核实——那样
    /// 「仅甲待重验」根本无从观察。
    fn v16_t5_mount() -> (
        HostServer,
        std::sync::Arc<crate::store::read_port::StoreTrackingRead>,
    ) {
        let (server, port) = writable_correction_mount();
        port.with_store_mut(|store| {
            store.execute_batch_for_test(
                "INSERT INTO verification_records (record_id, company_id, revision_id, state,
                     actor_id, reason, evidence_refs, verification_rules, environment, observed_at_ms)
                 VALUES ('vr-t5-a', 'company-1', 'rev-a', 'verified', 'ci', '', '[]', 'smoke', 'prod', 4000),
                        ('vr-t5-b', 'company-1', 'rev-b', 'verified', 'ci', '', '[]', 'smoke', 'prod', 4000);
                 INSERT INTO delivery_observations (
                     observation_id, company_id, tracking_id, target_id, kind, source_kind,
                     source_ref, revision, digest, artifact_revision, actor_id, authorized,
                     observed_at, observed_at_ms, recorded_at_ms)
                 VALUES ('obs-t5-a', 'company-1', 'tracking-1', 'target-a', 'deployment', 'connector',
                         'conn-t5-a', 'rev-a', 'sha256:aaa', 'rev-a', 'user-dev', 1,
                         '2026-12-01T00:00:00Z', 5000, 5000),
                        ('obs-t5-b', 'company-1', 'tracking-1', 'target-b', 'deployment', 'connector',
                         'conn-t5-b', 'rev-b', 'sha256:bbb', 'rev-b', 'user-dev', 1,
                         '2026-12-01T00:00:00Z', 5000, 5000);",
            )
        })
        .expect("V16-T5 夹具应写入");
        (server, port)
    }

    /// 换一个宿主实例读同一份数据：不带上一个实例的任何会话状态。
    fn v16_t5_remount(
        port: &std::sync::Arc<crate::store::read_port::StoreTrackingRead>,
    ) -> HostServer {
        bind_host("v16-t5-reconnect").with_writable_delivery(
            port.clone(),
            port.clone(),
            actor("user-dev"),
        )
    }

    /// V16-T5：手机补证签收之后，制品被更正——只有那个目标回到待重验。
    ///
    /// 三条判据各自的读法：签署绑定成果（同一份签名对新摘要被拒，回执不被改写）；
    /// 无会话依赖（换一个宿主实例读回同一结论）；仅受影响目标待重验（甲的结论变了，
    /// 乙整格逐字未变、乙的发送意图状态不变）。
    #[test]
    fn v16_t5_mobile_signoff_survives_a_later_artifact_correction() {
        use crate::mobile_control::{
            AcceptanceTarget, DeviceSignature, SignatureVerdict, recheck_prompt, verify_signature,
        };

        let (server, port) = v16_t5_mount();
        let (_draft_a, _intent_a) =
            draft_then_send_for(&server, "customer-a", "答复甲原文", "k-send-t5-a");
        let (_draft_b, intent_b) =
            draft_then_send_for(&server, "customer-b", "答复乙原文", "k-send-t5-b");

        let before = get_json(&server, "tracking-1");
        let a_before = target_of(&before, "customer-a");
        let b_before = target_of(&before, "customer-b");
        assert_eq!(a_before["verdict"], "covered", "签收前甲应已覆盖：{before}");
        assert_eq!(b_before["verdict"], "covered", "签收前乙应已覆盖：{before}");

        // 手机补证：签的是「此刻这一版」——摘要取甲现场那份制品，修订号取跟踪项当前修订。
        // 走 HTTP 写入口（1.8 ①）：此前这条链只在库层与用例里，生产路径没有调用点。
        let signed_digest = "sha256:aaa";
        let signed_revision = before["version"].as_u64().expect("视图带修订号");
        let (status, signed) = post_signoff(
            &server,
            "tracking-1",
            signoff_body("customer-a", signed_digest, signed_revision, "rcpt-t5-a"),
        )
        .expect("签署应受理");
        assert_eq!(status, 200, "签署应成立：{signed}");
        assert_eq!(signed["receipt_id"], "rcpt-t5-a");
        assert_eq!(signed["replayed"], false, "首次签署不是重放：{signed}");
        assert_eq!(
            signed["revision"].as_u64(),
            Some(signed_revision),
            "落库的修订号必须是签署时那一版：{signed}"
        );
        assert_eq!(signed["artifact_digest"], signed_digest);
        assert_eq!(
            signed["signed_by"], "user-dev",
            "「谁签的」是会话主体，不是设备自称：{signed}"
        );
        assert_eq!(
            signed["signoff_id"], "so-rcpt-t5-a",
            "主键由回执派生，重试落在同一行：{signed}"
        );
        let signed_revision = u32::try_from(signed_revision).expect("修订号在 u32 内");

        // 同一层判据仍可在值层复核：签名绑的是这一版的摘要与修订号。
        let signature = DeviceSignature {
            device_id: "device-mobile-1".to_string(),
            key_id: "key-t5".to_string(),
            artifact_digest: signed_digest.to_string(),
            revision: signed_revision,
            signed_at_ms: 6_000,
            biometric_confirmed: true,
            key_revoked: false,
        };

        // 读回：HTTP 详情里能看到这次签署，且修订与摘要都对得上签署时那一版。
        let signed_detail = get_detail(&server, "tracking-1").expect("签收后详情应可读");
        let signed_a = detail_target_of(&signed_detail, "customer-a");
        let signed_entries = signed_a["signoffs"].as_array().expect("signoffs 是数组");
        assert_eq!(
            signed_entries.len(),
            1,
            "刚落库的签署应能从详情读回：{signed_a}"
        );
        assert_eq!(signed_entries[0]["receipt_id"], "rcpt-t5-a");
        assert_eq!(
            signed_entries[0]["revision"].as_u64(),
            Some(u64::from(signed_revision)),
            "读回的修订号必须是签署时那一版：{signed_a}"
        );
        assert_eq!(signed_entries[0]["artifact_digest"], "sha256:aaa");
        assert_eq!(signed_entries[0]["applicability"], "current");
        assert_eq!(
            detail_target_of(&signed_detail, "customer-b")["signoffs"]
                .as_array()
                .expect("signoffs 是数组")
                .len(),
            0,
            "乙没有签署，不得凭空出现一条"
        );

        // 制品更正：甲那份被换成 rev-a2，且新制品还没有验证结论。
        port.with_store_mut(|store| {
            store.execute_batch_for_test(
                "INSERT INTO delivery_observations (
                     observation_id, company_id, tracking_id, target_id, kind, source_kind,
                     source_ref, revision, digest, artifact_revision, actor_id, authorized,
                     observed_at, observed_at_ms, recorded_at_ms)
                 VALUES ('obs-t5-a2', 'company-1', 'tracking-1', 'target-a', 'deployment',
                         'connector', 'conn-t5-a', 'rev-a2', 'sha256:aaa2', 'rev-a2',
                         'user-dev', 1, '2026-12-02T00:00:00Z', 6000, 6000);",
            )
        })
        .expect("制品更正应可追加");

        // 无会话依赖：换一个宿主实例读回。
        let reconnected = v16_t5_remount(&port);
        let after = get_json(&reconnected, "tracking-1");

        // 仅受影响目标待重验：甲回到待核实，结论落在新制品上。
        let a_after = target_of(&after, "customer-a");
        assert_eq!(
            a_after["verdict"], "pending-verification",
            "被更正的制品不得沿用旧验证结论：{a_after}"
        );
        assert_eq!(
            a_after["evidence_revision"], "obs-t5-a2",
            "甲的结论应落在新观察上（该观察没有制品来源修订，引用按规则回落到观察标识）：{a_after}"
        );
        assert_eq!(
            a_after["observed_at"], "2026-12-02T00:00:00Z",
            "决定性证据应是更正后的那次观察：{a_after}"
        );
        assert!(
            a_after["reason"]
                .as_str()
                .unwrap_or_default()
                .contains("unknown"),
            "原因要指向新制品缺验证结论，而不是笼统的待核实：{a_after}"
        );
        // 另一目标的判定与证据逐字未变；它的发送意图也没被动过。
        assert_eq!(
            target_of(&after, "customer-b"),
            b_before,
            "乙不得因甲的制品更正被重验：{after}"
        );
        assert_eq!(
            query_text(
                &port,
                &format!(
                    "SELECT status FROM delivery_send_intents WHERE send_intent_id = '{intent_b}'"
                ),
            ),
            "prepared",
            "乙的发送意图状态不得被甲的重验改写"
        );

        // 签署绑定成果：摘要变了，旧签名就不再成立——即便修订号没动。
        let current_revision = u32::try_from(after["version"].as_u64().expect("视图带修订号"))
            .expect("修订号在 u32 内");
        let corrected_target = AcceptanceTarget {
            artifact_digest: "sha256:aaa2".to_string(),
            revision: current_revision,
        };
        let verdict = verify_signature(&signature, &corrected_target);
        assert!(
            matches!(
                verdict,
                SignatureVerdict::RejectedDigestChanged { .. }
                    | SignatureVerdict::RejectedRevisionChanged { .. }
            ),
            "旧签名对新制品必须被拒，实际 {verdict:?}"
        );
        assert!(
            recheck_prompt(&signature, &corrected_target).contains("需重新核对"),
            "提示必须要求重新核对：{}",
            recheck_prompt(&signature, &corrected_target)
        );
        // 旧签名对新制品必须被拒——即便修订号没动。走同一个 HTTP 入口再签一次
        // （换一个回执号）：宿主拿此刻事实比对，拒绝且零写入。
        let stale = match post_signoff(
            &server,
            "tracking-1",
            signoff_body(
                "customer-a",
                "sha256:aaa",
                u64::from(current_revision),
                "rcpt-t5-a3",
            ),
        ) {
            Err(err) => err,
            Ok((_, value)) => panic!("旧摘要对不上此刻这一版，不得受理：{value}"),
        };
        assert_eq!(stale.status, 409, "旧制品上的签署是冲突，不是参数错误");
        assert_eq!(
            stale.code, "SIGNOFF_DIGEST_CHANGED",
            "要指名「摘要变了」，而不是笼统拒绝"
        );

        // 落库的那一条也不因更正被改写，只是适用性变了：签的不是此刻这一版。
        let corrected_detail = get_detail(&reconnected, "tracking-1").expect("更正后详情应可读");
        let corrected_a = detail_target_of(&corrected_detail, "customer-a");
        let kept_entries = corrected_a["signoffs"].as_array().expect("signoffs 是数组");
        assert_eq!(kept_entries.len(), 1, "更正不改写签署历史：{corrected_a}");
        assert_eq!(kept_entries[0]["receipt_id"], "rcpt-t5-a");
        assert_eq!(
            kept_entries[0]["revision"].as_u64(),
            Some(u64::from(signed_revision)),
            "历史里的修订号必须是签署时那一版：{corrected_a}"
        );
        assert_eq!(kept_entries[0]["artifact_digest"], "sha256:aaa");
        assert_eq!(
            kept_entries[0]["applicability"], "superseded",
            "摘要已变，这条签署不再适用：{corrected_a}"
        );

        // 重新签署新制品才生成新回执——同样走 HTTP 入口。
        let (status, renewed) = post_signoff(
            &server,
            "tracking-1",
            signoff_body(
                "customer-a",
                "sha256:aaa2",
                u64::from(current_revision),
                "rcpt-t5-a2",
            ),
        )
        .expect("重新签署新制品应成立");
        assert_eq!(status, 200, "重签应受理：{renewed}");
        assert_eq!(renewed["receipt_id"], "rcpt-t5-a2");
        assert_eq!(renewed["artifact_digest"], "sha256:aaa2");
        assert_eq!(renewed["replayed"], false);

        // 重放：把最早那次签署原样再发一次。制品已经被更正，但那条签署**确实记下了**，
        // 所以回 200 + `replayed`，而不是拿「摘要变了」让人以为没签上。
        let (status, replay) = post_signoff(
            &server,
            "tracking-1",
            signoff_body(
                "customer-a",
                "sha256:aaa",
                u64::from(signed_revision),
                "rcpt-t5-a",
            ),
        )
        .expect("已登记的签署重放应受理");
        assert_eq!(status, 200, "重放不是冲突：{replay}");
        assert_eq!(replay["replayed"], true);
        assert_eq!(replay["signoff_id"], "so-rcpt-t5-a");
        assert_eq!(replay["artifact_digest"], "sha256:aaa");

        // 同一个回执号换内容：既不能再写一条，也不能覆盖已有那条。
        let mut conflicting = signoff_body(
            "customer-a",
            "sha256:aaa2",
            u64::from(current_revision),
            "rcpt-t5-a",
        );
        conflicting["device_id"] = serde_json::json!("device-mobile-2");
        let conflict = match post_signoff(&server, "tracking-1", conflicting) {
            Err(err) => err,
            Ok((_, value)) => panic!("同回执换内容不得受理：{value}"),
        };
        assert_eq!(conflict.status, 409);
        assert_eq!(conflict.code, "SIGNOFF_RECEIPT_CONFLICT");

        let resigned_detail = get_detail(&reconnected, "tracking-1").expect("重签后详情应可读");
        let resigned_a = detail_target_of(&resigned_detail, "customer-a");
        let resigned_entries = resigned_a["signoffs"].as_array().expect("signoffs 是数组");
        assert_eq!(
            resigned_entries.len(),
            2,
            "重签是追加，不是覆盖：{resigned_a}"
        );
        assert_eq!(resigned_entries[0]["receipt_id"], "rcpt-t5-a");
        assert_eq!(resigned_entries[1]["receipt_id"], "rcpt-t5-a2");
        assert_eq!(resigned_entries[1]["artifact_digest"], "sha256:aaa2");
        assert_eq!(
            resigned_entries[1]["applicability"], "current",
            "新签署对上此刻这一版：{resigned_a}"
        );
    }

    /// 设备签署入口把「签什么」「设备状态」「谁能签」分开拒，每一类给不同的稳定码，
    /// 而且**一条都不写**。合成一个「签署被拒」会让调用方不知道该换版本、换密钥，
    /// 还是该换主体。
    #[test]
    fn v16_t5_signoff_endpoint_gates_membership_and_device_facts() {
        // 没有制品事实：这些观察不带摘要，签署没有可绑的对象。
        let (server, port) = writable_correction_mount();
        let err = match post_signoff(
            &server,
            "tracking-1",
            signoff_body("customer-a", "sha256:aaa", 3, "rcpt-gate-1"),
        ) {
            Err(err) => err,
            Ok((_, value)) => panic!("没有制品事实不得受理：{value}"),
        };
        assert_eq!(err.status, 409, "缺事实是冲突而非参数错误");
        assert_eq!(err.code, "SIGNOFF_NO_ARTIFACT_FACTS");
        assert_eq!(count_rows(&port, "delivery_signoffs"), 0, "被拒不得留痕");

        let (server, port) = v16_t5_mount();
        let revision = get_json(&server, "tracking-1")["version"]
            .as_u64()
            .expect("视图带修订号");

        let mut cancelled = signoff_body("customer-a", "sha256:aaa", revision, "rcpt-gate-2");
        cancelled["biometric_confirmed"] = serde_json::json!(false);
        let err = match post_signoff(&server, "tracking-1", cancelled) {
            Err(err) => err,
            Ok((_, value)) => panic!("生物识别取消不得受理：{value}"),
        };
        assert_eq!(err.code, "SIGNOFF_BIOMETRIC_CANCELLED");

        let mut revoked = signoff_body("customer-a", "sha256:aaa", revision, "rcpt-gate-3");
        revoked["key_revoked"] = serde_json::json!(true);
        let err = match post_signoff(&server, "tracking-1", revoked) {
            Err(err) => err,
            Ok((_, value)) => panic!("密钥已撤不得受理：{value}"),
        };
        assert_eq!(err.code, "SIGNOFF_KEY_REVOKED");

        let err = match post_signoff(
            &server,
            "tracking-1",
            signoff_body("customer-a", "sha256:zzz", revision, "rcpt-gate-4"),
        ) {
            Err(err) => err,
            Ok((_, value)) => panic!("摘要对不上不得受理：{value}"),
        };
        assert_eq!(err.code, "SIGNOFF_DIGEST_CHANGED");

        let err = match post_signoff(
            &server,
            "tracking-1",
            signoff_body("customer-a", "sha256:aaa", revision + 1, "rcpt-gate-5"),
        ) {
            Err(err) => err,
            Ok((_, value)) => panic!("修订号对不上不得受理：{value}"),
        };
        assert_eq!(err.code, "SIGNOFF_REVISION_CHANGED");

        // 目标不在三元组里：与不存在同答。
        let err = match post_signoff(
            &server,
            "tracking-1",
            signoff_body("customer-z", "sha256:aaa", revision, "rcpt-gate-6"),
        ) {
            Err(err) => err,
            Ok((_, value)) => panic!("不存在的目标不得受理：{value}"),
        };
        assert_eq!(err.status, 404);

        // 客户协作者看得到客户甲的目标，但签署是内部动作：403，不写库。
        let customer = bind_host("v16-t5-customer").with_writable_delivery(
            port.clone(),
            port.clone(),
            actor("user-cust-a"),
        );
        let err = match post_signoff(
            &customer,
            "tracking-1",
            signoff_body("customer-a", "sha256:aaa", revision, "rcpt-gate-7"),
        ) {
            Err(err) => err,
            Ok((_, value)) => panic!("客户协作者不得以内部身份签署：{value}"),
        };
        assert_eq!(err.status, 403, "看得见但不在这一档：{}", err.code);
        assert_eq!(err.code, "BOD_SCOPE_DENIED");
        assert_eq!(
            count_rows(&port, "delivery_signoffs"),
            0,
            "七次拒绝一条都不该落库"
        );
    }

    /// 6.5 判据一：同一制品被两个目标引用，三件事各自独立呈现。
    ///
    /// 甲：已分发、已验证、现场已观察；乙：只有旧观察，没有分发也没有验证。
    /// 若把三件事合成一个状态码，乙就会被甲的验证结论带成「已覆盖」。
    #[test]
    fn detail_keeps_distribution_verification_and_field_separate_per_target() {
        let server = detail_mount("user-dev");
        let body = get_detail(&server, "tracking-1").expect("成员应可读详情");
        let targets = body["targets"].as_array().expect("targets 是数组");
        assert_eq!(targets.len(), 2, "两个目标都在：{body}");

        let find = |customer: &str| {
            targets
                .iter()
                .find(|target| target["target"]["customer_id"] == customer)
                .unwrap_or_else(|| panic!("缺 {customer}：{body}"))
        };
        let a = find("customer-a");
        let b = find("customer-b");

        assert_eq!(a["distribution"]["dispatch_id"], "disp-a");
        assert_eq!(a["distribution"]["artifact_revision"], "rev-1");
        assert_eq!(a["verification"]["conclusion"], "passed");
        assert_eq!(a["field"]["deployment"], "observed");
        assert_eq!(a["artifact"]["digest"], "sha256:aaa");

        assert!(
            b["distribution"].is_null(),
            "乙没有分发，不能借用甲的分发：{b}"
        );
        assert_eq!(
            b["verification"]["conclusion"], "passed",
            "验证按制品修订归属，共享制品时两边同结论——这是事实，不是传染"
        );
        assert_eq!(b["field"]["deployment"], "observed");
        assert_eq!(
            b["field"]["observed_at"], "2026-11-18T00:00:00Z",
            "乙的现场时间是它自己的观察，不是甲那条"
        );

        // 规格明令：现场未生效时不得给出「客户已使用」的验收回执。本仓没有该来源，
        // 所以字段根本不存在——用一个恒 false 的字段会被读成「查过了，没有」。
        assert!(
            body.get("customer_used_receipt").is_none() && a.get("customer_used").is_none(),
            "不得凭空输出验收回执字段：{body}"
        );
    }

    /// 6.5 判据二：更正时间线保留每条当时的证据版本，并标出当前适用性。
    #[test]
    fn detail_timeline_keeps_the_version_each_correction_replaced() {
        let server = detail_mount("user-dev");
        let body = get_detail(&server, "tracking-1").expect("成员应可读详情");
        let entries = body["corrections"].as_array().expect("corrections 是数组");
        assert_eq!(entries.len(), 2, "两条更正都要在：{body}");

        assert_eq!(entries[0]["correction_id"], "cor-1");
        assert_eq!(entries[0]["operation"], "withdraw");
        assert_eq!(entries[0]["applicability"], "superseded");
        assert_eq!(entries[1]["applicability"], "current");

        // 「当时版本」取自被更正的发送意图，不是跟踪项今天的 5。
        for entry in entries {
            assert_eq!(entry["previous_text_revision"], 2, "{entry}");
            assert_eq!(entry["previous_evidence_revision"], "rev-1", "{entry}");
        }
        assert_eq!(entries[1]["replacement_draft_id"], "draft-1");
        assert!(
            entries[0].get("replacement_draft_id").is_none(),
            "撤回没有替代草稿，空串不该出现：{}",
            entries[0]
        );
    }

    /// 6.5 判据三：客户协作者只见本客户的目标；一条都不可见时与不存在同答。
    #[test]
    fn detail_hides_other_customers_targets_and_says_not_found_when_none_remain() {
        let server = detail_mount("user-cust-a");
        let body = get_detail(&server, "tracking-1").expect("绑定客户应可读");
        let targets = body["targets"].as_array().expect("targets 是数组");
        assert_eq!(targets.len(), 1, "只见本客户：{body}");
        assert_eq!(targets[0]["target"]["customer_id"], "customer-a");

        let entries = body["corrections"].as_array().expect("corrections 是数组");
        assert_eq!(entries.len(), 2);
        assert!(
            entries
                .iter()
                .all(|entry| entry["affected"].as_array().map(Vec::len) == Some(1)),
            "更正里只留自己能看的目标：{body}"
        );

        let none = detail_mount("user-cust-none");
        let err = get_detail(&none, "tracking-1").expect_err("看不到任何目标时必须 404");
        assert_eq!(err.status, 404);
        assert_eq!(err.code, "BOD_NOT_FOUND");
    }

    /// 递归收集对象键名。问「有没有冒出某个字段」必须扫全树：只看第一层，
    /// 嵌在目标里的那一格就会漏掉。
    fn all_keys(value: &serde_json::Value, out: &mut Vec<String>) {
        match value {
            serde_json::Value::Object(map) => {
                for (key, inner) in map {
                    out.push(key.clone());
                    all_keys(inner, out);
                }
            }
            serde_json::Value::Array(items) => {
                for item in items {
                    all_keys(item, out);
                }
            }
            _ => {}
        }
    }

    /// C03 具名用例：外部执行完成、测试通过、现场仍是旧版——三格分列，没有「客户已使用」。
    ///
    /// 时间顺序全走产品入口：导入（连同客户目标）→ 挂来源关联 → 部署观察（art-v02）
    /// → 草稿/发送（已交通道）→ 回滚观察（现场回到 art-old）→ 撤回更正。只有两行事实是直写的，理由如下：
    /// ① `verification_records`——CI 写验证记录不在切片 1 的 HTTP 入口内；
    /// ② `delivery_dispatches`——受理分发（P10 2.1）要接受记录、通道策略、目的地授权三套
    ///    夹具，那是 P10 自己的用例；C03 要证的是投影有没有把三件事分开，不是再证一遍受理。
    ///
    /// 要证的是**三件事不能互相冒充**：分发受理过、测试通过过，都不能把「现场仍是旧版」
    /// 变成「客户已用上」。所以断言落在同一条目标上：分发布、验证 passed、现场 rolled-back
    /// 到 art-old，三者并存，覆盖结论仍是待核实。
    #[test]
    fn c03_external_completion_test_pass_and_stale_field_stay_three_separate_cells() {
        let dest = dest_dir();
        let (server, port) = v01_mount(&dest);

        // ① 导入：来源身份、跟踪项，连同声明的那一个客户目标一起建出来。
        //    `targets` 在契约里是必填，只收下不写，下一步（部署观察）就必然 422。
        let (status, imported) = json_of(
            import_tracking(
                &server,
                post_endpoint(
                    "/api/v1/delivery-tracking/imports",
                    Vec::new(),
                    import_body_with_digest(
                        serde_json::json!([{"customer_id": "customer-a", "environment": "prod"}]),
                        "sha256:v02",
                    ),
                ),
            )
            .expect("导入应受理"),
        );
        assert_eq!(status, 200, "{imported}");
        let tracking_id = imported["tracking_id"]
            .as_str()
            .expect("导入返回跟踪项")
            .to_string();
        let source_id = imported["source_id"]
            .as_str()
            .expect("导入返回来源 ID")
            .to_string();

        // 来源修订由导入自己登记（§五 的缺口就在这一步）：这里只读回核对。
        // 修订 ID 是 `(公司, 来源, 内容指纹)` 的派生值，**不是摘要**——下一步的部署观察
        // 只带摘要，靠「来源 + 摘要」回查这一行，回查不到就差一位。
        let revision_id: String = port
            .with_store_mut(|store| {
                let revisions = store.list_source_revisions("company-1", &source_id)?;
                assert_eq!(revisions.len(), 1, "导入应登记恰好一条来源修订");
                assert_eq!(revisions[0].digest, "sha256:v02");
                assert!(
                    revisions[0].source_revision_id.starts_with("dsr-"),
                    "修订 ID 由来源派生：{}",
                    revisions[0].source_revision_id
                );
                assert!(
                    revisions[0].version.is_empty(),
                    "导入只知道内容、不知道版本：不能拿摘要冒充版本"
                );
                Ok(revisions[0].source_revision_id.clone())
            })
            .expect("来源修订应可读");
        assert_eq!(
            imported["source_revision_id"].as_str(),
            Some(revision_id.as_str()),
            "导入回执要回传它登记的修订 ID（观察收的就是它）：{imported}"
        );

        // ② 一件制品挂到一个客户。
        let version = get_json(&server, &tracking_id)["version"]
            .as_u64()
            .expect("视图带版本");
        let (status, linked) = json_of(
            append_tracking_link(
                &server,
                post_endpoint(
                    &format!("/api/v1/delivery-tracking/{tracking_id}/links"),
                    vec![("id", tracking_id.clone())],
                    serde_json::json!({
                        "source": {
                            "connection_id": "gh-1",
                            "object_type": "pull-request",
                            "object_id": "PR_kw318",
                            "url": "acme/web#318",
                            "digest": "sha256:v02",
                            "observed_at": "2026-11-29T12:00:00Z"
                        },
                        "targets": [{"customer_id": "customer-a", "environment": "prod"}],
                        "expected_version": version,
                        "idempotency_key": "k-c03-link"
                    }),
                ),
            )
            .expect("挂目标应受理"),
        );
        assert_eq!(status, 200, "{linked}");
        assert_eq!(
            linked["created_targets"]
                .as_array()
                .map(Vec::len)
                .unwrap_or(0),
            0,
            "目标在导入那一步已建过：这里只补来源关联，不重建行：{linked}"
        );

        // ③ 部署观察：现场当时确实装上了 art-v02。
        let (status, recorded) = json_of(
            record_observation(
                &server,
                post_endpoint(
                    "/api/v1/delivery-observations",
                    Vec::new(),
                    serde_json::json!({
                        "tracking_id": tracking_id,
                        "project_id": "project-1",
                        "targets": [{"customer_id": "customer-a", "environment": "prod"}],
                        "artifact": {"artifact_revision": "art-v02", "digest": "sha256:v02"},
                        "source": {
                            "connection_id": "gh-1",
                            "object_type": "pull-request",
                            "object_id": "PR_kw318",
                            "url": "acme/web#318",
                            "digest": "sha256:v02",
                            "observed_at": "2026-12-01T10:00:00Z"
                        },
                        "source_sequence": 1,
                        "kind": "deployment",
                        "revision": "art-v02",
                        "note": "C03：现场先装上了 v2",
                        "idempotency_key": "k-c03-obs-deploy"
                    }),
                ),
            )
            .expect("部署观察应受理"),
        );
        assert_eq!(status, 200, "{recorded}");
        assert_eq!(recorded["recorded"], true, "{recorded}");

        // 这条观察挂的是**派生 ID 那一行**，不是摘要：回查在写入之前完成，挂错了要么
        // 直接 422（`SOURCE_REVISION_NOT_FOUND`），要么在关联表里指向不存在的修订。
        let linked: i64 = port
            .with_store_mut(|store| {
                store
                    .read_connection()
                    .query_row(
                        "SELECT COUNT(*) FROM delivery_observation_sources
                          WHERE company_id = 'company-1' AND source_revision_id = ?1",
                        [&revision_id],
                        |row| row.get(0),
                    )
                    .map_err(crate::store::StoreError::Sql)
            })
            .expect("观察与来源修订的关联应可读");
        assert_eq!(linked, 1, "部署观察应挂在那条派生 ID 的修订上");

        // ④ 两行直写事实（理由见函数文档）：CI 的验证结论、已受理的分发。
        let target_id: String = port
            .with_store_mut(|store| {
                store
                    .read_connection()
                    .query_row(
                        "SELECT target_id FROM delivery_targets
                          WHERE company_id = 'company-1' AND tracking_id = ?1",
                        [&tracking_id],
                        |row| row.get(0),
                    )
                    .map_err(crate::store::StoreError::Sql)
            })
            .expect("目标应可读");
        port.with_store_mut(|store| {
            store.execute_batch_for_test(&format!(
                "INSERT INTO verification_records (record_id, company_id, revision_id, state,
                    actor_id, reason, evidence_refs, verification_rules, environment, observed_at_ms)
                 VALUES ('vr-c03', 'company-1', 'art-v02', 'verified', 'ci', '', '[]', 'smoke',
                         'prod', 2000);
                 INSERT INTO delivery_dispatches (
                    dispatch_id, company_id, project_id, tracking_id, target_id,
                    artifact_revision, verdict, verdict_evidence_revision, channel,
                    dest_environment, dest_identity, accepted_by, created_at_ms)
                 VALUES ('disp-c03', 'company-1', 'project-1', '{tracking_id}', '{target_id}',
                         'art-v02', 'covered', 'sha256:v02', 'deploy', 'prod', 'deploy-bot',
                         'user-dev', 2000);"
            ))
        })
        .expect("验证与分发事实应可写入");

        // ⑤ 已交通道：草稿 + 发送。这一步只登记意图，不等于送达。
        let (_draft_id, intent) =
            draft_then_send_on(&server, &tracking_id, "customer-a", "已修复", "k-c03-send");

        // ⑥ 现场退回旧版：回滚是**新的观察**，不改写第 ③ 条。
        //    不带 `artifact`：这条观察没有摘要，制品那格仍取第 ③ 条（art-v02）。
        let (status, rolled) = json_of(
            record_observation(
                &server,
                post_endpoint(
                    "/api/v1/delivery-observations",
                    Vec::new(),
                    serde_json::json!({
                        "tracking_id": tracking_id,
                        "project_id": "project-1",
                        "targets": [{"customer_id": "customer-a", "environment": "prod"}],
                        "source": {
                            "connection_id": "gh-1",
                            "object_type": "pull-request",
                            "object_id": "PR_kw318",
                            "url": "acme/web#318",
                            "observed_at": "2026-12-01T12:00:00Z"
                        },
                        // 显式给的是**修订 ID**（① 读回来的那一行），不是摘要：
                        // 摘要只是「内容什么样」，同一份内容可以挂在两条来源上。
                        "source_revision": revision_id.as_str(),
                        "source_sequence": 2,
                        "kind": "rollback",
                        "revision": "art-old",
                        "note": "C03：现场退回旧版",
                        "idempotency_key": "k-c03-obs-rollback"
                    }),
                ),
            )
            .expect("回滚观察应受理"),
        );
        assert_eq!(status, 200, "{rolled}");

        // ⑦ T05：撤回更正追加在原意图上，原答复与当时版本逐字保留。
        let (status, correction) = correct_json(
            &server,
            &tracking_id,
            withdraw_body(&intent, "customer-a", "k-c03-correction"),
        )
        .expect("撤回更正应受理");
        assert_eq!(status, 200, "{correction}");

        // ⑧ 读详情：三格各说各的。
        let body = get_detail(&server, &tracking_id).expect("成员应可读详情");
        let targets = body["targets"].as_array().expect("targets 是数组");
        assert_eq!(targets.len(), 1, "只有一条目标：{body}");
        let target = &targets[0];

        // 制品：交付的是 art-v02，来自第 ③ 条观察。
        assert_eq!(target["artifact"]["revision"], "art-v02", "{target}");
        assert_eq!(target["artifact"]["digest"], "sha256:v02", "{target}");
        // 分发：已受理并交给通道（外部执行完成的那一侧事实）。
        assert_eq!(
            target["distribution"]["dispatch_id"], "disp-c03",
            "{target}"
        );
        assert_eq!(
            target["distribution"]["artifact_revision"], "art-v02",
            "{target}"
        );
        // 验证：测试通过，按制品修订归属。
        assert_eq!(target["verification"]["conclusion"], "passed", "{target}");
        // 现场：回滚到旧版。这一格不因为「分发过、验证过」变成生效。
        assert_eq!(target["field"]["deployment"], "rolled-back", "{target}");
        assert_eq!(target["field"]["revision"], "art-old", "{target}");
        assert_eq!(
            target["field"]["observed_at"], "2026-12-01T12:00:00Z",
            "{target}"
        );
        // 三件事并存时，覆盖结论仍是待核实——「曾分发 + 曾验证」不是「现场生效」。
        // 停在哪一朵闸门由目标的输入决定，不由本用例决定：`links` 建出来的目标是
        // `acceptance = ''` / `switch_state = 'unknown'` / `population_known = 0`
        // （`store/delivery.rs` 的插入语句写死），实测补上 acceptance 之后又停在
        // 「受影响人群未知」。切片 1 的 HTTP 路径因此造不出 `covered` 目标——这条缺口已登记，
        // 所以这里只要求「没有声称已生效」，并把原因是否给出也钉住。
        assert_eq!(target["verdict"], "pending-verification", "{target}");
        assert!(
            !target["reason"].as_str().unwrap_or_default().is_empty(),
            "待核实必须给原因：{target}"
        );

        // 更正时间线：当时版本取自被更正的发送意图，不是跟踪项今天的版本。
        let intent_text_revision: i64 = port
            .with_store_mut(|store| {
                store
                    .read_connection()
                    .query_row(
                        "SELECT text_revision FROM delivery_send_intents
                          WHERE send_intent_id = ?1",
                        [&intent],
                        |row| row.get(0),
                    )
                    .map_err(crate::store::StoreError::Sql)
            })
            .expect("意图应可读");
        let entries = body["corrections"].as_array().expect("corrections 是数组");
        assert_eq!(entries.len(), 1, "更正已追加：{body}");
        assert_eq!(entries[0]["operation"], "withdraw", "{}", entries[0]);
        assert_eq!(entries[0]["applicability"], "current", "{}", entries[0]);
        assert_eq!(
            entries[0]["previous_text_revision"].as_u64(),
            Some(intent_text_revision as u64),
            "当时版本取自意图行：{}",
            entries[0]
        );
        assert_eq!(
            entries[0]["previous_evidence_revision"].as_str(),
            Some(revision_id.as_str()),
            "撤回记下的是当时依据的那一行修订（派生 ID，不是摘要）：{}",
            entries[0]
        );

        // 本夹具没有客户签收：字段可以存在，但必须是空数组；不得出现「已使用」，
        // 也不得把空数组写成一条回执。
        assert_eq!(
            body["targets"][0]["acceptance_receipts"]
                .as_array()
                .map(Vec::len),
            Some(0),
            "没有签收时必须为空，不得凭空造一条：{body}"
        );
        let mut keys = Vec::new();
        all_keys(&body, &mut keys);
        for key in &keys {
            assert!(
                !key.contains("used")
                    && (!key.contains("acceptance") || key == "acceptance_receipts"),
                "不得凭空输出验收/使用回执字段 `{key}`：{body}"
            );
        }
        let text = serde_json::to_string(&body).expect("序列化");
        assert!(
            !text.contains("客户已使用") && !text.contains("客户已用上"),
            "不得凭空写出「客户已使用」：{body}"
        );
        let _ = std::fs::remove_dir_all(&dest);
    }

    /// V01 的起点：库里只有成员、发布操作人与管理权，业务数据全部由 HTTP 写出来。
    ///
    /// 不预置跟踪项、目标与观察：那些是 V01 要证明的东西。预置等于先把结论摆好，
    /// 再断言「结论存在」。
    fn v01_mount(
        dest: &std::path::Path,
    ) -> (
        HostServer,
        std::sync::Arc<crate::store::read_port::StoreTrackingRead>,
    ) {
        let store = crate::store::SqliteStore::in_memory(&config()).expect("内存库应可打开");
        store
            .execute_batch_for_test(
                "INSERT INTO project_members (
                     company_id, project_id, principal_id, kind, revision, active, updated_at_ms)
                 VALUES ('company-1', 'project-1', 'user-dev', 'user', 1, 1, 1000);
                 INSERT INTO release_operators (
                     company_id, principal_id, revision, active, updated_at_ms)
                 VALUES ('company-1', 'user-dev', 1, 1, 1000);
                 INSERT INTO grants (principal_id, company_id, project_id, permission, revision, active)
                 VALUES ('user-dev', 'company-1', 'project-1', 'ManageScope', 1, 1);",
            )
            .expect("V01 夹具应写入");
        let port = std::sync::Arc::new(crate::store::read_port::StoreTrackingRead::new(store));
        register_local_channel(&port, dest);
        let server = bind_host("wb-v01").with_writable_delivery(
            port.clone(),
            port.clone(),
            actor("user-dev"),
        );
        (server, port)
    }

    /// V01：两客户共享一件已导入的制品，甲更正只动甲，乙的结论与历史逐字保留。
    ///
    /// 走的是产品入口而不是直写库：导入 → 挂两个目标 → 两条部署观察 → 逐目标判定 →
    /// 草稿/发送/分发 → 回执 → 甲撤回更正。每一步都留下外部可见的事实
    /// （目的地文件、意图行、更正行），所以「预期写入」可以逐条比对，而不是只报结论。
    #[test]
    fn v01_two_customers_share_one_artifact_and_withdrawal_leaves_customer_b_intact() {
        let dest = dest_dir();
        let (server, port) = v01_mount(&dest);

        // ① 导入已有制品：成品来自一次 PR。导入一次说清「这件东西交付给谁」——
        //    契约里 `targets` 是必填，两个客户各建一行目标，与跟踪项同一次提交。
        let (status, imported) = json_of(
            import_tracking(
                &server,
                post_endpoint(
                    "/api/v1/delivery-tracking/imports",
                    Vec::new(),
                    import_body_with_digest(
                        serde_json::json!([
                            {"customer_id": "customer-a", "environment": "prod"},
                            {"customer_id": "customer-b", "environment": "prod"}
                        ]),
                        "sha256:v01",
                    ),
                ),
            )
            .expect("导入应受理"),
        );
        assert_eq!(status, 200, "{imported}");
        assert_eq!(
            imported["created"], true,
            "首次导入应新建跟踪项：{imported}"
        );
        assert_eq!(
            imported["targets"].as_array().map(Vec::len),
            Some(2),
            "导入声明两个客户，回执就该看得见两行目标：{imported}"
        );
        let tracking_id = imported["tracking_id"]
            .as_str()
            .expect("导入返回跟踪项")
            .to_string();

        // 来源修订由导入自己登记（§五 的缺口就在这里）。读回核对两件事：
        // ID 是 `(公司, 来源, 内容指纹)` 的派生值（**不是摘要**），版本必须为空。
        let source_id = imported["source_id"]
            .as_str()
            .expect("导入返回来源 ID")
            .to_string();
        let revision_id: String = port
            .with_store_mut(|store| {
                let revisions = store.list_source_revisions("company-1", &source_id)?;
                assert_eq!(revisions.len(), 1, "导入应登记恰好一条来源修订");
                assert_eq!(revisions[0].digest, "sha256:v01");
                assert!(
                    revisions[0].source_revision_id.starts_with("dsr-"),
                    "修订 ID 由来源派生：{}",
                    revisions[0].source_revision_id
                );
                assert!(
                    revisions[0].version.is_empty(),
                    "导入只知道内容、不知道版本：不能拿摘要冒充版本"
                );
                Ok(revisions[0].source_revision_id.clone())
            })
            .expect("来源修订应可读");

        // ② 来源与两个客户的关系：目标在导入那一步就建好了，这里补的是来源关联本身
        //    （带 digest 说明依据哪一版）。同一组目标重挂是幂等的，不重建行也不推进版本。
        let version = get_json(&server, &tracking_id)["version"]
            .as_u64()
            .expect("视图带版本");
        let (status, linked) = json_of(
            append_tracking_link(
                &server,
                post_endpoint(
                    &format!("/api/v1/delivery-tracking/{tracking_id}/links"),
                    vec![("id", tracking_id.clone())],
                    serde_json::json!({
                        "source": {
                            "connection_id": "gh-1",
                            "object_type": "pull-request",
                            "object_id": "PR_kw318",
                            "url": "acme/web#318",
                            // 与观察同一份来源身份：object_id 决定「哪个对象」，
                            // digest 决定「哪一版」，两者都不能省。
                            "digest": "sha256:v01",
                            "observed_at": "2026-11-29T12:00:00Z"
                        },
                        "targets": [
                            {"customer_id": "customer-a", "environment": "prod"},
                            {"customer_id": "customer-b", "environment": "prod"}
                        ],
                        "expected_version": version,
                        "idempotency_key": "k-v01-link"
                    }),
                ),
            )
            .expect("挂两个目标应受理"),
        );
        assert_eq!(status, 200, "{linked}");
        assert_eq!(
            linked["created_targets"]
                .as_array()
                .map(Vec::len)
                .unwrap_or(0),
            0,
            "两行目标导入时已建：重挂同一组目标不重建、不推进版本：{linked}"
        );

        // ③ 同一个构建（art-v01）在两个现场各部署一次：这是「共享制品」，
        //    不是两次不同交付；两条观察各记一份来源序号，互不覆盖。
        for (sequence, customer) in [(1_u64, "customer-a"), (2_u64, "customer-b")] {
            let (status, recorded) = json_of(
                record_observation(
                    &server,
                    post_endpoint(
                        "/api/v1/delivery-observations",
                        Vec::new(),
                        serde_json::json!({
                            "tracking_id": tracking_id,
                            "project_id": "project-1",
                            "targets": [{"customer_id": customer, "environment": "prod"}],
                            "artifact": {
                                "artifact_revision": "art-v01",
                                "digest": "sha256:v01"
                            },
                            "source": {
                                "connection_id": "gh-1",
                                "object_type": "pull-request",
                                "object_id": "PR_kw318",
                                "url": "acme/web#318",
                                "digest": "sha256:v01",
                                "observed_at": format!("2026-12-01T1{sequence}:00:00Z")
                            },
                            "source_sequence": sequence,
                            "kind": "deployment",
                            "revision": "art-v01",
                            "note": "V01：同一构建部署到两个客户现场",
                            "idempotency_key": format!("k-v01-obs-{customer}")
                        }),
                    ),
                )
                .expect("部署观察应受理"),
            );
            assert_eq!(status, 200, "{recorded}");
            assert_eq!(recorded["recorded"], true, "{recorded}");
        }

        // ④ 逐目标判定：共享的是构建版本，不是结论。
        let before = get_json(&server, &tracking_id);
        let target_a_before = target_of(&before, "customer-a");
        let target_b_before = target_of(&before, "customer-b");
        assert_eq!(
            before["targets"].as_array().expect("视图带 targets").len(),
            2,
            "两个客户必须是两行目标：{before}"
        );
        assert_eq!(
            target_a_before["evidence_revision"], target_b_before["evidence_revision"],
            "共享制品：两个客户依据同一版来源：{before}"
        );
        assert_eq!(
            target_a_before["evidence_revision"].as_str(),
            Some(revision_id.as_str()),
            "依据是导入登记的那一行修订（派生 ID），不是摘要：{target_a_before}"
        );

        // ⑤ 负责人侧：两条草稿、两次发送、两次分发。受理不算外调。
        let (draft_a, intent_a) = draft_then_send_on(
            &server,
            &tracking_id,
            "customer-a",
            "答复甲原文",
            "k-v01-send-a",
        );
        let (draft_b, intent_b) = draft_then_send_on(
            &server,
            &tracking_id,
            "customer-b",
            "答复乙原文",
            "k-v01-send-b",
        );
        assert!(
            dest_names(&dest).is_empty(),
            "受理不是外调：草稿与意图不得写出文件：{:?}",
            dest_names(&dest)
        );

        let (status, receipt_a) =
            dispatch_json(&server, &intent_a, dispatch_body()).expect("甲的分发应成功");
        assert_eq!(status, 200, "{receipt_a}");
        assert_eq!(receipt_a["delivery_status"], "confirmed", "{receipt_a}");
        assert_eq!(receipt_a["outbound_calls"], 1, "{receipt_a}");
        assert_eq!(receipt_a["replayed"], false, "{receipt_a}");
        let (status, receipt_b) =
            dispatch_json(&server, &intent_b, dispatch_body()).expect("乙的分发应成功");
        assert_eq!(status, 200, "{receipt_b}");
        assert_eq!(receipt_b["outbound_calls"], 1, "{receipt_b}");
        let intent_status = |id: &str| {
            query_text(
                &port,
                &format!("SELECT status FROM delivery_send_intents WHERE send_intent_id = '{id}'"),
            )
        };
        let statuses_after_dispatch = (intent_status(&intent_a), intent_status(&intent_b));

        // 外部副作用计数：恰好两个文件，一个意图一个，正文逐字等于草稿。
        let mut expected = vec![format!("{intent_a}.txt"), format!("{intent_b}.txt")];
        expected.sort();
        assert_eq!(
            dest_names(&dest),
            expected,
            "外部副作用恰好两个文件，且按意图命名"
        );
        assert_eq!(
            std::fs::read_to_string(dest.join(format!("{intent_a}.txt"))).expect("甲的文件"),
            "答复甲原文"
        );
        assert_eq!(
            std::fs::read_to_string(dest.join(format!("{intent_b}.txt"))).expect("乙的文件"),
            "答复乙原文"
        );

        // ⑥ 甲更正：撤回自己的答复。已写出的文件不会被收回来——更正改的是结论与历史。
        let b_before_correction = target_of(&get_json(&server, &tracking_id), "customer-b");
        let (status, corrected) = correct_json(
            &server,
            &tracking_id,
            withdraw_body(&intent_a, "customer-a", "k-v01-correct-a"),
        )
        .expect("甲的撤回更正应受理");
        assert_eq!(status, 200, "{corrected}");
        assert_eq!(corrected["operation"], "withdraw", "{corrected}");
        assert_eq!(corrected["affected_count"], 1, "只影响甲：{corrected}");
        assert_eq!(corrected["recorded"], true, "{corrected}");

        let after = get_json(&server, &tracking_id);
        assert_eq!(
            target_of(&after, "customer-b"),
            b_before_correction,
            "乙的结论不得因甲的更正改写：{after}"
        );
        assert_eq!(
            target_of(&after, "customer-a"),
            target_a_before,
            "更正改的是答复历史，不是覆盖判定：甲的部署事实没变，目标结论也不该变：{after}"
        );
        assert_eq!(
            (intent_status(&intent_a), intent_status(&intent_b)),
            statuses_after_dispatch,
            "更正只追加一行事件，不改写任何一条发送意图的状态"
        );
        assert_eq!(
            dest_names(&dest).len(),
            2,
            "撤销不是收回已经写出的文件：{:?}",
            dest_names(&dest)
        );

        // ⑦ 历史保留：两份草稿逐字不变，两条意图都还在，更正只追加一行。
        assert_eq!(
            query_text(
                &port,
                &format!("SELECT text FROM delivery_drafts WHERE draft_id = '{draft_a}'")
            ),
            "答复甲原文",
            "原答复必须逐字保留"
        );
        assert_eq!(
            query_text(
                &port,
                &format!("SELECT text FROM delivery_drafts WHERE draft_id = '{draft_b}'")
            ),
            "答复乙原文"
        );
        assert_eq!(count_rows(&port, "delivery_send_intents"), 2);
        assert_eq!(count_rows(&port, "delivery_corrections"), 1);
        let target_a_id = query_text(
            &port,
            "SELECT target_id FROM delivery_targets WHERE customer_id = 'customer-a'",
        );
        assert_eq!(
            query_text(&port, "SELECT affected_json FROM delivery_corrections"),
            serde_json::json!([target_a_id]).to_string(),
            "受影响目标只有甲"
        );

        // ⑧ 负责人侧的详情视图与列表结论一致：更正落在时间线上，乙的分发不受影响。
        let detail = get_detail(&server, &tracking_id).expect("交付物详情应可读");
        assert_eq!(
            detail["targets"].as_array().expect("详情带 targets").len(),
            2,
            "{detail}"
        );
        let target_detail_a = detail["targets"]
            .as_array()
            .expect("详情带 targets")
            .iter()
            .find(|target| target["target"]["customer_id"] == "customer-a")
            .expect("甲的目标应在详情里");
        assert_eq!(
            target_detail_a["artifact"]["revision"], "art-v01",
            "构建版本是共享制品的 art-v01：{target_detail_a}"
        );
        let corrections = detail["corrections"].as_array().expect("详情带更正时间线");
        assert_eq!(corrections.len(), 1, "只追加了一条更正：{detail}");
        assert_eq!(corrections[0]["operation"], "withdraw");
        assert_eq!(
            corrections[0]["affected"],
            serde_json::json!([{"customer_id": "customer-a", "environment": "prod"}]),
            "更正点名的目标与写入时一致：{detail}"
        );

        let _ = std::fs::remove_dir_all(&dest);
    }

    /// 2.3 ④ 真 SQL → HTTP：库里一条 withdraw 更正，经读端口进待决列表，
    /// 让被撤回答复的时间线真的显示终止；不是只在纯逻辑夹具里成立。
    /// 2.3④：人工拒绝走真 correct 端点写入，终止事实进决策列表的时间线。
    /// 前置 SQL 只造「有一份失联答复」这个状态；拒绝本身由被测端点写，不在库里手抠。
    #[test]
    fn v16_t1_human_rejection_via_correct_endpoint_reaches_decision_timeline() {
        let (server, port) = writable_list_mount("user-dev");
        port.with_store_mut(|store| {
            store.execute_batch_for_test(
                "INSERT INTO delivery_drafts (
                     draft_id, company_id, tracking_id, target_id, purpose, status, revision,
                     evidence_revision, recipients_json, references_json, gaps_json,
                     text, summary, authored_by, created_at_ms, updated_at_ms)
                 VALUES ('draft-rej', 'company-1', 'trk-a', 't-a', '交付答复', 'draft', 1,
                         'rev-a', '[]', '[]', '[]', '原答复', '原答复', 'user-dev', 1000, 1000);
                 INSERT INTO delivery_send_intents (
                     send_intent_id, company_id, tracking_id, draft_id, target_channel,
                     text_revision, evidence_revision, status, reconcile_note,
                     accepted_by, created_at_ms, updated_at_ms)
                 VALUES ('si-rej', 'company-1', 'trk-a', 'draft-rej', 'local-file',
                         1, 'rev-a', 'reconciling', '渠道已停止', 'user-dev', 1000, 1000);
                 INSERT INTO delivery_send_intent_bindings (
                     send_intent_id, company_id, tracking_id, target_id, project_id, bound_at_ms)
                 VALUES ('si-rej', 'company-1', 'trk-a', 't-a', 'project-1', 1000);",
            )
        })
        .expect("失联答复夹具应写入");

        // 拒绝前：这份答复的待决在列表里，时间线不终止。
        let before = get_list(&server, "/api/v1/workbench/decisions");
        let item_before = before["items"]
            .as_array()
            .expect("items 是数组")
            .iter()
            .find(|entry| entry["id"] == "send-unknown:si-rej")
            .cloned()
            .expect("失联答复应生成待决");
        assert_ne!(
            item_before["timeline_headline"],
            "已终止：旧答复停止投递，后续进度待核对"
        );

        // 真 HTTP 写端点：operation=reject，reason 是终止原因。
        let body = serde_json::json!({
            "previous_send_intent_id": "si-rej",
            "operation": "reject",
            "reason": "客户明确拒绝当前答复",
            "affected": [{"customer_id": "customer-a", "environment": "prod"}],
            "idempotency_key": "k-reject-a"
        });
        let (status, result) = correct_json(&server, "trk-a", body).expect("拒绝更正应可追加");
        assert_eq!(status, 200, "{result}");
        assert_eq!(result["operation"], "reject");
        assert_eq!(result["recorded"], true);
        assert_eq!(result["replayed"], false);
        assert_eq!(result["previous_send_intent_id"], "si-rej");

        // 落库在独立追加表，不在 024 的 delivery_corrections 里。
        let count_rejections = |table: &str| -> i64 {
            port.with_store_mut(|store| {
                store
                    .read_connection()
                    .query_row(
                        &format!(
                            "SELECT COUNT(*) FROM {table}
                             WHERE previous_send_intent_id = 'si-rej'"
                        ),
                        [],
                        |row| row.get(0),
                    )
                    .map_err(crate::store::StoreError::Sql)
            })
            .expect("计数应可读")
        };
        assert_eq!(count_rejections("delivery_rejections"), 1);
        assert_eq!(count_rejections("delivery_corrections"), 0);

        // 真 HTTP 读：同一份待决的时间线后三格终止，写明人工拒绝与终止原因。
        let after = get_list(&server, "/api/v1/workbench/decisions");
        let item = after["items"]
            .as_array()
            .expect("items 是数组")
            .iter()
            .find(|entry| entry["id"] == "send-unknown:si-rej")
            .unwrap_or_else(|| panic!("被拒答复的待决应仍在列表：{after}"));
        assert_eq!(
            item["timeline_headline"],
            "已终止：旧答复停止投递，后续进度待核对"
        );
        let nodes = item["timeline"].as_array().expect("timeline 是数组");
        assert_eq!(nodes.len(), 5);
        for node in &nodes[2..] {
            assert_eq!(node["state"], "terminated");
            let detail = node["detail"].as_str().unwrap_or_default();
            assert!(
                detail.contains("人工拒绝"),
                "终止原因须写明人工拒绝：{detail}"
            );
            assert!(
                detail.contains("客户明确拒绝当前答复"),
                "终止原因须逐字保留：{detail}"
            );
        }

        // 读端口把两张表 UNION 成统一更正流，operation 原样保留。
        let rows = port.list_corrections("company-1").expect("更正应可读");
        let reject = rows
            .iter()
            .find(|row| row.previous_send_intent_id == "si-rej")
            .expect("人工拒绝应出现在统一更正流里");
        assert_eq!(reject.operation, "reject");
        assert_eq!(reject.reason, "客户明确拒绝当前答复");

        // 同一把键重放：不写第二条，仍回报 reject。
        let (status2, replay) = correct_json(
            &server,
            "trk-a",
            serde_json::json!({
                "previous_send_intent_id": "si-rej",
                "operation": "reject",
                "reason": "客户明确拒绝当前答复",
                "affected": [{"customer_id": "customer-a", "environment": "prod"}],
                "idempotency_key": "k-reject-a"
            }),
        )
        .expect("重放应仍受理");
        assert_eq!(status2, 200, "{replay}");
        assert_eq!(replay["operation"], "reject");
        assert_eq!(replay["recorded"], false);
        assert_eq!(replay["replayed"], true);
        assert_eq!(
            count_rejections("delivery_rejections"),
            1,
            "同键重放不得写第二条拒绝"
        );
    }

    #[test]
    fn v16_t1_withdrawal_reaches_the_decision_list_from_sql() {
        let store = store_with_two_projects();
        store
            .execute_batch_for_test(
                "INSERT INTO delivery_drafts (
                     draft_id, company_id, tracking_id, target_id, purpose, status, revision,
                     evidence_revision, recipients_json, references_json, gaps_json,
                     text, summary, authored_by, created_at_ms, updated_at_ms)
                 VALUES ('draft-wb', 'company-1', 'trk-a', 't-a', '交付答复', 'draft', 1,
                         'rev-a', '[]', '[]', '[]', '原答复', '原答复', 'user-dev', 1000, 1000);
                 INSERT INTO delivery_send_intents (
                     send_intent_id, company_id, tracking_id, draft_id, target_channel,
                     text_revision, evidence_revision, status, reconcile_note,
                     accepted_by, created_at_ms, updated_at_ms)
                 VALUES ('si-wb', 'company-1', 'trk-a', 'draft-wb', 'local-file',
                         1, 'rev-a', 'reconciling', '渠道已停止', 'user-dev', 1000, 1000);
                 INSERT INTO delivery_send_intent_bindings (
                     send_intent_id, company_id, tracking_id, target_id, project_id, bound_at_ms)
                 VALUES ('si-wb', 'company-1', 'trk-a', 't-a', 'project-1', 1000);
                 INSERT INTO delivery_corrections (
                     correction_id, company_id, tracking_id, previous_send_intent_id,
                     operation, reason, affected_json, coverage, created_by,
                     correlation_id, decided_at, created_at_ms)
                 VALUES ('cor-wb', 'company-1', 'trk-a', 'si-wb', 'withdraw',
                         '客户改期', '[\"t-a\"]', 'partial', 'user-dev',
                         'req-wb', '2026-12-05T10:00:00Z', 2000);",
            )
            .expect("更正夹具应写入");

        let port = std::sync::Arc::new(crate::store::read_port::StoreTrackingRead::new(store));
        let server = bind_host("wb-term").with_delivery(port.clone(), actor("user-dev"));
        let list = get_list(&server, "/api/v1/workbench/decisions");
        let items = list["items"].as_array().expect("items 是数组");
        let item = items
            .iter()
            .find(|entry| entry["id"] == "send-unknown:si-wb")
            .unwrap_or_else(|| panic!("被撤回答复的待决应出现在列表里：{list}"));
        assert_eq!(
            item["timeline_headline"],
            "已终止：旧答复停止投递，后续进度待核对"
        );
        let nodes = item["timeline"].as_array().expect("timeline 是数组");
        assert_eq!(nodes.len(), 5);
        for node in &nodes[2..] {
            assert_eq!(node["state"], "terminated");
            assert!(
                node["detail"]
                    .as_str()
                    .unwrap_or_default()
                    .contains("客户改期")
            );
        }

        // 读端口的更正方法本身有读数：不是靠投影凭空造一条终止。
        let rows = port.list_corrections("company-1").expect("更正应可读");
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0].previous_send_intent_id, "si-wb");
        assert_eq!(rows[0].operation, "withdraw");
    }
}

#[cfg(test)]
mod action_rules {
    //! 「允许动作」的四道关：候选 → 该面有入口 → 需求已登记 → 当事人满足需求。
    //!
    //! 这里用**合成的入口切片**来驱动 `select_allowed`，而不是去改路由表或加测试开关：
    //! 生产路径传的是 `available_on(surface)`，两边调用的是同一个函数，
    //! 所以「入口表里有什么」可以变，「四道关的顺序与判据」只有一份。

    use super::{
        ACTION_DRAFT, ACTION_LINK_SOURCE, ACTION_SEND, ACTION_TARGET_FACTS, ActionSurface,
        CLI_ENTRIES, available_on, select_allowed,
    };
    use crate::authorization::{Principal, PrincipalKind, StageFacts};
    use crate::domain::DomainId;

    const PROJECT: &str = "project-1";

    fn facts() -> StageFacts {
        let mut facts = StageFacts::default();
        facts
            .members
            .push((PROJECT.to_string(), DomainId::new("user-1")));
        facts
    }

    fn member() -> Principal {
        Principal {
            id: DomainId::new("user-1"),
            kind: PrincipalKind::User,
            claimed_roles: Vec::new(),
        }
    }

    fn project() -> DomainId {
        DomainId::new(PROJECT)
    }

    /// 关一：没有入口就不列。
    ///
    /// 这是 7.8 之前 `allowed_actions` 恒空的**真实原因**：两条动作路由都还是 planned。
    /// 断言它，是为了让「空」有解释——而不是让人以为判定坏了。
    #[test]
    fn no_entry_means_no_action_even_when_the_actor_may_do_it() {
        let allowed = select_allowed(
            &[ACTION_LINK_SOURCE, ACTION_DRAFT],
            &[],
            &facts(),
            &member(),
            Some(&project()),
        );
        assert!(allowed.is_empty(), "没有入口时不得宣称可做：{allowed:?}");
    }

    /// 关二：入口存在但需求没登记，也**不列**（fail-closed）。
    ///
    /// 合成的 `teleport` 码没有 `action_requirement`。这条用例挡的是「新加一个动作码、
    /// 忘了想清楚谁能做」——那种情况下静默放行比少显示一个动作危险。
    #[test]
    fn entry_without_a_declared_requirement_is_never_advertised() {
        let allowed = select_allowed(&["teleport"], &["teleport"], &facts(), &member(), None);
        assert!(
            allowed.is_empty(),
            "需求未登记的动作必须 fail-closed，实际：{allowed:?}"
        );
    }

    /// 关三与关四：有入口 + 需求已登记 + 当事人是项目成员 → 列。
    ///
    /// 反过来说，这条用例是「允许动作在接线之后真的会出现」的证明：
    /// 只断言前两条（永远为空）会把一个坏掉的判定伪装成正确。
    #[test]
    fn entry_plus_membership_is_advertised() {
        let allowed = select_allowed(
            &[ACTION_LINK_SOURCE, ACTION_DRAFT],
            &[ACTION_LINK_SOURCE, ACTION_DRAFT],
            &facts(),
            &member(),
            Some(&project()),
        );
        assert_eq!(allowed, vec![ACTION_LINK_SOURCE, ACTION_DRAFT]);
    }

    /// 关四的反面：入口与需求都在，但当事人不是成员 → 不列。
    #[test]
    fn non_member_sees_nothing_even_with_an_entry() {
        let stranger = Principal {
            id: DomainId::new("user-9"),
            kind: PrincipalKind::User,
            claimed_roles: Vec::new(),
        };
        let allowed = select_allowed(
            &[ACTION_LINK_SOURCE],
            &[ACTION_LINK_SOURCE],
            &facts(),
            &stranger,
            Some(&project()),
        );
        assert!(allowed.is_empty(), "非成员不得看到动作：{allowed:?}");
    }

    /// 项目不明时不猜：`Membership` 需要项目，缺项目一律不满足。
    #[test]
    fn membership_without_a_project_is_not_satisfied() {
        let allowed = select_allowed(
            &[ACTION_LINK_SOURCE],
            &[ACTION_LINK_SOURCE],
            &facts(),
            &member(),
            None,
        );
        assert!(allowed.is_empty(), "缺项目时不得默认满足：{allowed:?}");
    }

    /// CLI 面已接线（7.5.3 第一条 `bod tracking import` 落地后由哨兵转正向断言）。
    ///
    /// 原来这条断言「`CLI_ENTRIES` 必须为空」，作用是提醒加条目的人先装配事实。
    /// 现在事实装配已经在 `bod tracking --id` 里做了，所以它换成正向断言：
    /// 表里每个条目都必须（a）有登记的需求、（b）指向一个非空命令全文、
    /// （c）真的出现在 `available_on(Cli)` 里。三条缺一条，视图就会宣称一个坏动作。
    #[test]
    fn every_cli_entry_is_wired_to_a_registered_requirement() {
        assert!(
            !CLI_ENTRIES.is_empty(),
            "CLI 入口表被清空了：ADR-0009 选 B（写入只走 CLI），空表意味着没有任何写入路径"
        );
        for (code, command) in CLI_ENTRIES {
            assert!(
                super::action_requirement(code).is_some(),
                "CLI 入口 {code} 没有登记需求：未登记的动作一律不列，这条命令会被静默隐藏"
            );
            assert!(
                command.starts_with("bod "),
                "CLI 入口 {code} 的子命令写成 {command:?}：要写命令全文，便于与 --help 对照"
            );
            assert!(
                available_on(ActionSurface::Cli).contains(code),
                "CLI 入口 {code} 在表里却不在 available_on(Cli) 里，说明两处口径分叉"
            );
        }
    }

    /// 端到端的一步：CLI 面非空 + 当事人是成员 → 动作真的出现。
    ///
    /// 这条是「允许动作不是永远为空」的证明。没有它，上面那些断言全绿也可能只是
    /// 一个恒定返回空集的判定。
    #[test]
    fn the_cli_surface_advertises_link_source_to_a_member() {
        let allowed = select_allowed(
            &[ACTION_LINK_SOURCE],
            &available_on(ActionSurface::Cli),
            &facts(),
            &member(),
            Some(&project()),
        );
        assert_eq!(allowed, vec![ACTION_LINK_SOURCE]);
    }

    /// HTTP 面随路由 `served` 露出入口：`link-source` / `draft` / `send` 都在。
    /// 成员仍看不到 `send`：发送要 Release，资格不够就不列。
    #[test]
    fn http_surface_lists_served_actions() {
        let http = available_on(ActionSurface::Http);
        assert_eq!(
            http,
            vec![
                ACTION_LINK_SOURCE,
                ACTION_DRAFT,
                ACTION_SEND,
                ACTION_TARGET_FACTS
            ]
        );
        let allowed = select_allowed(
            &[
                ACTION_LINK_SOURCE,
                ACTION_DRAFT,
                ACTION_SEND,
                ACTION_TARGET_FACTS,
            ],
            &http,
            &facts(),
            &member(),
            Some(&project()),
        );
        // 会员能关联、起草、核对现场事实；发送要求发布权，所以不在这一档里。
        assert_eq!(
            allowed,
            vec![ACTION_LINK_SOURCE, ACTION_DRAFT, ACTION_TARGET_FACTS]
        );
    }

    /// 发布操作人同时满足 Membership 与 Release：HTTP 面三个已接线动作都出现。
    #[test]
    fn http_surface_lists_send_to_a_release_operator() {
        let mut facts = facts();
        facts.release_operators.push(DomainId::new("user-1"));
        let allowed = select_allowed(
            &[ACTION_LINK_SOURCE, ACTION_DRAFT, ACTION_SEND],
            &available_on(ActionSurface::Http),
            &facts,
            &member(),
            Some(&project()),
        );
        assert_eq!(allowed, vec![ACTION_LINK_SOURCE, ACTION_DRAFT, ACTION_SEND]);
    }

    // ------------------------------------------------ 1.4 / 1.5 材料处置 HTTP 面
    //
    // 这一组用例放在 action_rules 模块里，故意自带夹具：它要证明的是新端点
    // 在**没有**上一组交付夹具的前提下也能成立——材料处置不依赖跟踪项。
    use crate::host_handshake::HostServer;
    use crate::http_router::{EndpointRequest, Reply};

    fn config() -> crate::config::BodConfig {
        let mut config = crate::config::BodConfig::default();
        config.sqlite.busy_timeout_ms = 5_000;
        config
    }

    fn actor(id: &str) -> crate::delivery_api::DeliveryActor {
        crate::delivery_api::DeliveryActor {
            company_id: "company-1".to_string(),
            principal: crate::authorization::Principal {
                id: crate::domain::DomainId::new(id),
                kind: crate::authorization::PrincipalKind::User,
                claimed_roles: Vec::new(),
            },
        }
    }

    fn post_endpoint(
        path: &str,
        params: Vec<(&'static str, String)>,
        body: serde_json::Value,
    ) -> EndpointRequest {
        let mut request = crate::http_router::Request::new("POST", path);
        request.body = body.to_string();
        EndpointRequest {
            request,
            params,
            subject: None,
        }
    }

    fn json_of(reply: Reply) -> (u16, serde_json::Value) {
        match reply {
            Reply::Json { status, value } => (status, value),
            Reply::Upgrade { .. } | Reply::Bytes { .. } => panic!("处置端点不产出长连接"),
        }
    }

    /// `Result::expect_err` 要求成功类型实现 Debug，而 `Reply` 持有不可 Debug 的
    /// 长连接闭包。这里只需要「必须被拒」以及拒绝码，显式匹配更直接。
    fn expect_route_error(
        result: Result<Reply, crate::http_router::RouteError>,
    ) -> crate::http_router::RouteError {
        match result {
            Err(err) => err,
            Ok(_) => panic!("预期端点拒绝，实际返回了 200"),
        }
    }

    /// 一份材料挂两个客户的目标，加一条共享访问；内部成员与发布操作人是 `user-dev`，
    /// 客户协作者 `user-customer` 只绑定 `customer-a`。授权的四种形态都在同一夹具里。
    fn material_mount(
        principal: &str,
    ) -> (
        HostServer,
        std::sync::Arc<crate::store::read_port::StoreTrackingRead>,
    ) {
        let store = crate::store::SqliteStore::in_memory(&config()).expect("内存库应可打开");
        store
            .execute_batch_for_test(
                "INSERT INTO project_members (
                     company_id, project_id, principal_id, kind, revision, active, updated_at_ms)
                 VALUES ('company-1', 'project-1', 'user-dev', 'user', 1, 1, 1000);
                 INSERT INTO release_operators (
                     company_id, principal_id, revision, active, updated_at_ms)
                 VALUES ('company-1', 'user-dev', 1, 1, 1000);
                 INSERT INTO customer_bindings (
                     company_id, principal_id, customer_id, revision, active, updated_at_ms)
                 VALUES ('company-1', 'user-customer', 'customer-a', 1, 1, 1000);",
            )
            .expect("成员与绑定夹具应写入");
        let port = std::sync::Arc::new(crate::store::read_port::StoreTrackingRead::new(store));
        port.with_store_mut(|store| {
            use crate::store::material_disposal::{AccessGrantRow, MaterialRow, ReferenceRow};
            for (id, customer) in [("mat-1", ""), ("mat-2", "")] {
                store.register_material(&MaterialRow {
                    material_id: id,
                    company_id: "company-1",
                    project_id: "project-1",
                    customer_id: customer,
                    storage_ref: "sha256:abc",
                    retain_until_ms: 0,
                    created_at_ms: 1000,
                })?;
            }
            for (id, target, customer) in [
                ("ref-a", "target-a", "customer-a"),
                ("ref-b", "target-b", "customer-b"),
            ] {
                store.attach_material_reference(&ReferenceRow {
                    reference_id: id,
                    company_id: "company-1",
                    project_id: "project-1",
                    target_id: target,
                    material_id: "mat-1",
                    customer_id: customer,
                    added_by: "user-dev",
                    added_at_ms: 1000,
                })?;
            }
            store.grant_material_access(&AccessGrantRow {
                grant_id: "grant-a",
                company_id: "company-1",
                material_id: "mat-1",
                principal_id: "user-a",
                granted_at_ms: 1000,
            })
        })
        .expect("材料夹具应写入");
        let descriptor = std::env::temp_dir().join(format!(
            "bod-material-api-{}-{}-{}.json",
            principal,
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map(|d| d.as_nanos())
                .unwrap_or(0)
        ));
        let server = HostServer::bind("127.0.0.1:0", &descriptor, 0)
            .expect("应可绑定")
            .with_writable_delivery(port.clone(), port.clone(), actor(principal));
        (server, port)
    }

    fn material_get(path: &str, params: Vec<(&'static str, String)>) -> EndpointRequest {
        EndpointRequest {
            request: crate::http_router::Request::new("GET", path),
            params,
            subject: None,
        }
    }

    fn preview_endpoint(action: &str, target: &str) -> EndpointRequest {
        let mut request = crate::http_router::Request::new(
            "GET",
            &format!(
                "/api/v1/privacy/materials/mat-1/disposal-preview?action={action}&target_id={target}"
            ),
        );
        request
            .headers
            .push(("X-Test".to_string(), "1".to_string()));
        EndpointRequest {
            request,
            params: vec![("id", "mat-1".to_string())],
            subject: None,
        }
    }

    fn disposal_body(action: &str, id: &str, target: &str, principal: &str) -> serde_json::Value {
        serde_json::json!({
            "action": action,
            "target_id": target,
            "principal_id": principal,
            "disposal_id": id,
            "reason": "人工确认处置",
        })
    }

    #[test]
    fn material_disposal_http_preview_is_read_only_and_three_actions_differ() {
        let (server, port) = material_mount("user-dev");
        let mut previews = Vec::new();
        for action in ["remove-reference", "revoke-access", "delete-material"] {
            let (status, body) = json_of(
                crate::material_disposal_api::preview_disposal(
                    &server,
                    preview_endpoint(action, "target-a"),
                )
                .expect("预览应可读"),
            );
            assert_eq!(status, 200, "{body}");
            assert_eq!(body["action"], action);
            previews.push(body);
        }
        assert_eq!(previews[0]["action_label"], "从目标移除引用");
        assert_eq!(previews[1]["action_label"], "撤销共享访问");
        assert_eq!(previews[2]["action_label"], "删除源材料");

        // 删除才列缓存/索引，且「代码里没有」不是观测 —— 保持 unknown。
        let delete_areas: Vec<&str> = previews[2]["items"]
            .as_array()
            .expect("items")
            .iter()
            .map(|item| item["area"].as_str().expect("area"))
            .collect();
        assert!(delete_areas.contains(&"cache") && delete_areas.contains(&"index"));
        assert!(
            previews[2]["items"]
                .as_array()
                .expect("items")
                .iter()
                .any(|item| {
                    item["clearance"] == "unknown" && item["clearance_label"] == "不明"
                })
        );
        // 移除引用不涉及备份；把备份列进来等于给用户一份无关噪音。
        let remove_areas: Vec<&str> = previews[0]["items"]
            .as_array()
            .expect("items")
            .iter()
            .map(|item| item["area"].as_str().expect("area"))
            .collect();
        assert!(!remove_areas.contains(&"backups"));

        // 三次预览一次都没写台账，也没改读取闸门。
        let ledger = port
            .with_store_mut(|store| store.material_disposal_ledger("company-1", "mat-1"))
            .expect("台账应可读");
        assert!(ledger.is_empty(), "预览不得写台账");
        assert_eq!(previews[0]["reads_open"], true);
    }

    #[test]
    fn material_disposal_http_customer_scopes_the_preview_and_blocks_execution() {
        let (server, _port) = material_mount("user-customer");
        let (status, body) = json_of(
            crate::material_disposal_api::preview_disposal(
                &server,
                preview_endpoint("remove-reference", "target-a"),
            )
            .expect("绑定客户可读预览"),
        );
        assert_eq!(status, 200, "{body}");
        let other = body["items"]
            .as_array()
            .expect("items")
            .iter()
            .find(|item| item["area"] == "other-targets")
            .expect("应有其他目标项");
        assert_eq!(other["redacted"], true, "无权客户的名字必须被裁掉");
        assert!(
            !serde_json::to_string(other)
                .expect("序列化")
                .contains("target-b"),
            "无权目标名不得出现在预览里：{other}"
        );

        let endpoint = post_endpoint(
            "/api/v1/privacy/materials/mat-1/disposals",
            vec![("id", "mat-1".to_string())],
            disposal_body("remove-reference", "d-customer", "target-a", ""),
        );
        let err = expect_route_error(crate::material_disposal_api::execute_disposal(
            &server, endpoint,
        ));
        assert_eq!(err.status, 403, "{err:?}");
    }

    #[test]
    fn material_disposal_http_freezes_receipt_and_replay_writes_no_second_ledger() {
        let (server, port) = material_mount("user-dev");
        let endpoint = post_endpoint(
            "/api/v1/privacy/materials/mat-1/disposals",
            vec![("id", "mat-1".to_string())],
            disposal_body("remove-reference", "d-1", "target-a", ""),
        );
        let (status, body) = json_of(
            crate::material_disposal_api::execute_disposal(&server, endpoint).expect("处置应成功"),
        );
        assert_eq!(status, 200, "{body}");
        assert_eq!(body["applied"], true);
        assert_eq!(body["replayed"], false);
        assert_eq!(body["receipt"]["outcome"], "applied");
        assert_eq!(
            body["receipt"]["items"].as_array().expect("回执项").len(),
            3
        );

        let receipt_path = "/api/v1/privacy/materials/mat-1/disposals/d-1/receipt";
        let (status, read_back) = json_of(
            crate::material_disposal_api::read_receipt(
                &server,
                material_get(
                    receipt_path,
                    vec![
                        ("id", "mat-1".to_string()),
                        ("disposal_id", "d-1".to_string()),
                    ],
                ),
            )
            .expect("回执应可重连读回"),
        );
        assert_eq!(status, 200);
        assert_eq!(read_back, body["receipt"], "回执是冻结的，不是事后重算");

        let replay = post_endpoint(
            "/api/v1/privacy/materials/mat-1/disposals",
            vec![("id", "mat-1".to_string())],
            disposal_body("remove-reference", "d-1", "target-a", ""),
        );
        let (status, replayed) = json_of(
            crate::material_disposal_api::execute_disposal(&server, replay)
                .expect("重放应返回同一回执"),
        );
        assert_eq!(status, 200);
        assert_eq!(replayed["replayed"], true);
        assert_eq!(replayed["applied"], false);
        assert_eq!(replayed["receipt"], body["receipt"]);

        // 同一处置号换成另一个动作：409，不能悄悄覆盖历史台账。
        let conflict = post_endpoint(
            "/api/v1/privacy/materials/mat-1/disposals",
            vec![("id", "mat-1".to_string())],
            disposal_body("revoke-access", "d-1", "", "user-a"),
        );
        let err = expect_route_error(crate::material_disposal_api::execute_disposal(
            &server, conflict,
        ));
        assert_eq!(err.status, 409);

        // 跨材料取回执：另一份材料有权限，但回执不属于它 → 404。
        let cross = expect_route_error(crate::material_disposal_api::read_receipt(
            &server,
            material_get(
                "/api/v1/privacy/materials/mat-2/disposals/d-1/receipt",
                vec![
                    ("id", "mat-2".to_string()),
                    ("disposal_id", "d-1".to_string()),
                ],
            ),
        ));
        assert_eq!(cross.status, 404);

        let ledger = port
            .with_store_mut(|store| store.material_disposal_ledger("company-1", "mat-1"))
            .expect("台账应可读");
        assert_eq!(ledger.len(), 1, "重放不得写第二条台账");
        assert_eq!(ledger[0].disposal_id, "d-1");
    }

    #[test]
    fn material_disposal_http_recovery_gates_reads_on_the_watermark() {
        let (server, port) = material_mount("user-dev");
        let endpoint = post_endpoint(
            "/api/v1/privacy/materials/mat-1/recovery",
            vec![("id", "mat-1".to_string())],
            serde_json::json!({"run_id": "run-1", "backup_through_ms": null}),
        );
        let (status, body) = json_of(
            crate::material_disposal_api::recover_disposals(&server, endpoint).expect("恢复应执行"),
        );
        assert_eq!(status, 200, "{body}");
        assert_eq!(body["watermark_known"], false);
        assert_eq!(body["reads_open"], false, "水位不可确认就不能开放读取");

        let (_, preview) = json_of(
            crate::material_disposal_api::preview_disposal(
                &server,
                preview_endpoint("remove-reference", "target-a"),
            )
            .expect("预览应可读"),
        );
        assert_eq!(preview["reads_open"], false);
        assert_eq!(preview["last_recovery"]["reads_state"], "restricted");

        // 受限是全局闸门：未受本次处置影响的另一目标也一律关门。
        let verdict = port
            .with_store_mut(|store| {
                store.material_read_verdict(&crate::store::material_disposal::ReadQuery {
                    company_id: "company-1",
                    principal_id: "user-dev",
                    target_id: "target-b",
                    material_id: "mat-1",
                })
            })
            .expect("读权判定应成功");
        assert!(!verdict.is_allowed(), "水位不明时任何目标都不得对外读");

        // 水位可信的另一次恢复才重新开放；旧批次的 restricted 不能覆盖它。
        let endpoint = post_endpoint(
            "/api/v1/privacy/materials/mat-1/recovery",
            vec![("id", "mat-1".to_string())],
            serde_json::json!({"run_id": "run-2", "backup_through_ms": 2000}),
        );
        let (status, reopened) = json_of(
            crate::material_disposal_api::recover_disposals(&server, endpoint)
                .expect("第二次恢复应执行"),
        );
        assert_eq!(status, 200);
        assert_eq!(reopened["watermark_known"], true);
        assert_eq!(reopened["reads_open"], true);
    }
}
