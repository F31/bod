//! 业务审计事件（CR-002 / V2.9.8 §8）。
//!
//! 边界：本模块只定义**事件的形状**与**能否落库**，不负责写库（`store` 负责）
//! 与输出（`telemetry` 负责）。这样同一份判定既能落表又能进日志，不会长出两套字段。
//!
//! 与 `authorization::StageAudit` 的关系：后者是**判定过程的内存产物**，随请求结束消失；
//! 本模块把它变成可持久的事实。`AuditEvent::from_stage` 是阶段判定的唯一转换入口——
//! 两处各自拼字段是审计字段漂移的常见来源，所以只留一条路。
//!
//! 准入之外的持久写入（导入来源、追加关联）不走 `from_stage`：它们没有阶段判定，
//! 走 `AuditEvent::for_write`。两个入口各自挡住错的那一类动作，见 `AuditAction`。
//!
//! 为什么拒绝也要记：§8 要求「拒绝路径应无外部调用或待发意图」，要证明这一点，
//! 必须先能查到「谁在什么时候被拒绝、因为什么」。拒绝不产生业务事实，
//! 靠业务表反推不出来。

use crate::authorization::{StageAction, StageDecision};
use crate::domain::{DomainId, Scope};

/// 审计只区分两种结局。没有第三种：待定不是审计事件，是未完成的判定。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AuditDecision {
    Allowed,
    Denied,
}

impl AuditDecision {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Allowed => "allowed",
            Self::Denied => "denied",
        }
    }

    pub fn parse(text: &str) -> Option<Self> {
        match text {
            "allowed" => Some(Self::Allowed),
            "denied" => Some(Self::Denied),
            _ => None,
        }
    }
}

/// 审计的动作词表。
///
/// 与 `authorization::StageAction` **分开**（ADR-0007 第 1 条「不扩 `StageAction`」的延伸）：
/// 阶段动作是**准入**词表，每个变体都必须能回答「需要什么凭据」（`StageRequirement`）；
/// 审计是**事实**词表，它要记的不止准入，还有准入之外的持久写入（导入来源、追加关联）。
/// 合成一个枚举只有两条路可走——给业务写入编一个假的阶段要求（`requirement()` 无法
/// 诚实回答），或者这些动作永远进不了审计。两条都在说谎，所以拆成两个闭集。
///
/// 映射只有一个方向：`From<StageAction>`。审计知道阶段动作，阶段判定不知道审计动作。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AuditAction {
    // —— 阶段准入：与 `StageAction` 一一对应 ——
    Submit,
    ManageScope,
    Dispatch,
    Develop,
    Review,
    Accept,
    Release,
    Rollback,
    Prove,
    Reopen,
    // —— 业务写入：不产生阶段判定，所以没有 `StageRequirement` ——
    /// 导入外部来源：登记来源身份或提交候选，并挂到（或建立）跟踪项。
    ImportSource,
    /// 给跟踪项追加来源或内部工作包关联。
    AppendLink,
    /// 给某个客户目标登记一条观察（部署、回滚、人工补证）。
    ///
    /// 三类观察共用一个动作词：审计要回答的是「谁登记了一条证据」，
    /// 而证据类别已经写在业务行的 `kind` 上——词表里再分三种，
    /// 只是把同一件事说三遍，且新增类别时又要改一次词表。
    RecordObservation,
    /// 登记客户签收回执。与内部 `Accept` 分开：客户签收是外部事实，不改成果接受。
    RecordAcceptanceReceipt,
    /// 登记附件引用。附件字节已在 CAS；这条只记材料与目标引用，不是内部接受。
    RegisterAttachment,
    /// 登记一条显式依赖边；推测边不落库。
    RegisterImpactEdge,
    /// 登记一份已导出副本；副本离开本系统，不能声称已删除。
    RegisterExportedCopy,
    /// 设置备份保留期；备份本身不改写。
    SetBackupRetention,
    /// 核对某个客户目标的当前事实（功能开关状态、受影响人群是否已知）。
    ///
    /// 与 `RecordObservation` 分开记：观察回答「发生过什么」，这条回答「现在是什么」。
    /// 合成一个动作词，审计就读不出「这次是加了一条证据，还是改了一个现状」。
    RecordTargetFacts,
    /// 装配一份草稿（不外发）。审计记的是「谁起草了哪一版」，不是「谁发了」。
    CreateDraft,
    /// 受理发送意图（只登记，不外发）。
    SendDraft,
    /// 受理前/出站前因事实变化阻断发送，草稿与意图转待重审。
    BlockSend,
    /// 回包丢失后的对账登记。
    ReconcileSend,
    /// 对已外发答复追加更正对象（撤回 / 替代），不改写原答复。
    CreateCorrection,
    /// 撤销某个主体在本公司的全部生效授权。
    ///
    /// 它不是阶段动作：撤权不改变任何交付目标的状态，也不回答「改这件事需要什么凭据」
    /// ——它就是改凭据本身。所以它进审计词表，不进 `StageAction`。
    RevokeAuthorization,
    /// 登记一条持续观察委任：它与执行指派分开记录，撤销指派不撤销这条。
    CreateDelegation,
    /// 撤销持续观察委任；原委任不改写，撤权是另一条追加事件。
    RevokeDelegation,
    /// 受理一条制品分发意图（P10 2.1）：只登记六项绑定，不外调。
    CreateDispatch,
    /// 出站前因通道策略或判定失效阻断分发，意图转待复核。
    BlockDispatch,
    /// 改变工作包的计算档位（P9 §4.1）。
    ///
    /// 为什么它是审计动作而不是阶段动作：档位变化不回答「改这件事需要什么凭据」，
    /// 它记的是「谁按什么事实把 G 从哪一档改到哪一档」。§4.1 要求档位变化必须记录
    /// 触发事实、观察窗口与退出条件，那三项只能落在审计的 `basis` 上。
    ///
    /// 它**不覆盖**授权与预算：升档不许增加额度或授权范围（A01），撤权独立于档位生效（A02）。
    /// 所以本动作的审计行里不该出现额度或凭据变更——那些各有自己的动作词。
    ChangeComputeTier,
    /// 受理一条部署纠正意图（P11 2.2 / MP-T6）：只登记「原动作 + 获准版本 + 独立授权」，
    /// 不外调、不改写原分发行。
    ///
    /// 与 `CreateCorrection`（P8 答复更正）分开：那个绑发送意图与替代草稿，
    /// 没有独立授权；把两者并成一个词，审计里就看不出这次是「改了答复」还是「重部署」。
    CreateDeployCorrection,
    /// 本机 Git 公共目录的项目登记/撤销（P3）；不授权 Git 写入。
    RegisterRepository,
    RevokeRepository,
    /// P3 受控队列受理/认领，不包含 Git ref 更新或成果接受。
    EnqueueRegisteredMerge,
    ClaimRegisteredMerge,
    /// 对已认领项做只读双亲检查；不核销、不接受、不更新 ref。
    InspectClaimedMerge,
    /// 对已检查双亲的认领项核对 merge-tree 与提交树；不核销、不接受、不更新 ref。
    CheckClaimedMergeTree,
    /// 在已核对树的认领项上执行宿主编译/测试命令；不核销、不接受、不更新 ref。
    VerifyClaimedMergeHost,
    /// 对已核对宿主命令的认领项做 expected-old 目标 ref 更新；不接受成果。
    UpdateClaimedMergeRef,
    /// 对已按 expected-old 更新目标 ref 的认领项做独立接受；不消费队列，不写 D5 acceptances。
    AcceptClaimedMerge,
    /// 显式撤回仍占 FIFO/共享声明的历史无绑定队列项；不补绑、不消费已绑定项。
    RetireUnboundMerge,
    /// 持久登记已形成的 PlanRevision 事实；不重跑图准入。
    RecordPlanRevision,
    /// 从已登记计划项与候选绑定派生入队；不接受调用方 SHA/声明。
    EnqueuePlannedMerge,
    /// 对已独立接受的认领项做生产队列消费；释放 FIFO，保留已接受声明占用。
    ConsumeClaimedMerge,
    /// 目标前进后显式重建候选：新请求入队，旧项标 rebuilt 释放占用；不更新 ref。
    RebuildStaleMerge,
    /// 对已核对宿主命令且有计划来源的认领项写入 D5 验证记录；不接受成果。
    RecordClaimedMergeVerification,
    /// 对已 D5 验证通过的认领项写入 D5 接受记录；不消费队列、不写 merge_queue_acceptances。
    RecordClaimedMergeArtifactAcceptance,
    /// 对已 D5 接受的认领项核销内存队列 Git 票据；不消费队列、不更新 ref。
    RedeemClaimedMergeTicket,
    /// 本机文件上传渠道的项目登记/撤销（resume-scope 2.2）；不授予外发权。
    RegisterFileChannel,
    RevokeFileChannel,
    /// 把已审草稿正文写入已登记目的地，并登记回执。
    UploadFile,
    /// 登记一名项目成员（切片 1 / 2.1）。不是阶段动作：它改的是凭据本身。
    RegisterProjectMember,
    /// 停用一名项目成员：置 `active = 0` 并追加撤权修订。范围是一个项目。
    DeactivateProjectMember,
    /// 登记一名发布操作人（切片 1 / 2.2）。范围是一家公司。
    RegisterReleaseOperator,
    /// 停用一名发布操作人：置 `active = 0` 并追加撤权修订。范围是一家公司。
    DeactivateReleaseOperator,
    /// 冷启动把公司范围 `ManageScope` 授给本机账户（切片 1 / 5.3 前置）。
    ///
    /// 它改的是**管理权本身**，不是某张名单，所以单独一个动作词：
    /// 事后要回答「这家公司的第一个管理者是谁、什么时候来的」，
    /// 只能靠这一行。审计的 `actor` 就是被授权的主体——本机账户给自己授权，
    /// 这不是自报，而是这条路径唯一诚实的写法。
    BootstrapCompanyAdmin,
    /// 从目标移除一条材料引用（切片 1 / PRIV-T2）：只关该目标的读权，不删源材料。
    ///
    /// 三个处置动作用三个词而不是一个 `DisposeMaterial`：三分开的全部意义就是
    /// 「事后能分别查」。合成一词之后，「移除了引用」与「删了源材料」在审计里
    /// 长得一样，而这正是最需要分清的两件事。
    RemoveMaterialReference,
    /// 撤销某主体对某材料的共享访问；引用记录不动。
    RevokeMaterialAccess,
    /// 删除源材料本体：只在无有效引用且保留期已过时发生，被门禁拒绝时也留一行。
    DeleteMaterial,
    /// 恢复后重放处置台账。与三个处置动作分开：重放**不是**一次新的处置决定，
    /// 它只是把已被备份抹掉的既有决定重新落回库里，混进 dispose-* 会让人以为
    /// 恢复动作本身又撤了一次权。
    ReplayMaterialDisposals,
}

impl AuditAction {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Submit => "submit",
            Self::ManageScope => "manage_scope",
            Self::Dispatch => "dispatch",
            Self::Develop => "develop",
            Self::Review => "review",
            Self::Accept => "accept",
            Self::Release => "release",
            Self::Rollback => "rollback",
            Self::Prove => "prove",
            Self::Reopen => "reopen",
            Self::ImportSource => "import-source",
            Self::AppendLink => "append-link",
            Self::RecordObservation => "record-observation",
            Self::RecordAcceptanceReceipt => "record-acceptance-receipt",
            Self::RegisterAttachment => "register-attachment",
            Self::RegisterImpactEdge => "register-impact-edge",
            Self::RegisterExportedCopy => "register-exported-copy",
            Self::SetBackupRetention => "set-backup-retention",
            Self::RecordTargetFacts => "record-target-facts",
            Self::CreateDraft => "create-draft",
            Self::SendDraft => "send-draft",
            Self::BlockSend => "block-send",
            Self::ReconcileSend => "reconcile-send",
            Self::CreateCorrection => "create-correction",
            Self::RevokeAuthorization => "revoke-authorization",
            Self::CreateDelegation => "create-delegation",
            Self::RevokeDelegation => "revoke-delegation",
            Self::CreateDispatch => "create-dispatch",
            Self::BlockDispatch => "block-dispatch",
            Self::ChangeComputeTier => "change-compute-tier",
            Self::CreateDeployCorrection => "create-deploy-correction",
            Self::RegisterRepository => "register-repository",
            Self::RevokeRepository => "revoke-repository",
            Self::EnqueueRegisteredMerge => "enqueue-registered-merge",
            Self::ClaimRegisteredMerge => "claim-registered-merge",
            Self::InspectClaimedMerge => "inspect-claimed-merge",
            Self::CheckClaimedMergeTree => "check-claimed-merge-tree",
            Self::VerifyClaimedMergeHost => "verify-claimed-merge-host",
            Self::UpdateClaimedMergeRef => "update-claimed-merge-ref",
            Self::AcceptClaimedMerge => "accept-claimed-merge",
            Self::RetireUnboundMerge => "retire-unbound-merge",
            Self::RecordPlanRevision => "record-plan-revision",
            Self::EnqueuePlannedMerge => "enqueue-planned-merge",
            Self::ConsumeClaimedMerge => "consume-claimed-merge",
            Self::RebuildStaleMerge => "rebuild-stale-merge",
            Self::RecordClaimedMergeVerification => "record-claimed-merge-verification",
            Self::RecordClaimedMergeArtifactAcceptance => {
                "record-claimed-merge-artifact-acceptance"
            }
            Self::RedeemClaimedMergeTicket => "redeem-claimed-merge-ticket",
            Self::RegisterFileChannel => "register-file-channel",
            Self::RevokeFileChannel => "revoke-file-channel",
            Self::UploadFile => "upload-file",
            Self::RegisterProjectMember => "register-project-member",
            Self::DeactivateProjectMember => "deactivate-project-member",
            Self::RegisterReleaseOperator => "register-release-operator",
            Self::DeactivateReleaseOperator => "deactivate-release-operator",
            Self::BootstrapCompanyAdmin => "bootstrap-company-admin",
            Self::RemoveMaterialReference => "remove-material-reference",
            Self::RevokeMaterialAccess => "revoke-material-access",
            Self::DeleteMaterial => "delete-material",
            Self::ReplayMaterialDisposals => "replay-material-disposals",
        }
    }

    /// 读库用。表外值返回 `None`，由调用方报错——不静默回退（见 `store::audit` 的行映射）。
    pub fn parse(text: &str) -> Option<Self> {
        match text {
            "submit" => Some(Self::Submit),
            "manage_scope" => Some(Self::ManageScope),
            "dispatch" => Some(Self::Dispatch),
            "develop" => Some(Self::Develop),
            "review" => Some(Self::Review),
            "accept" => Some(Self::Accept),
            "release" => Some(Self::Release),
            "rollback" => Some(Self::Rollback),
            "prove" => Some(Self::Prove),
            "reopen" => Some(Self::Reopen),
            "import-source" => Some(Self::ImportSource),
            "append-link" => Some(Self::AppendLink),
            "record-observation" => Some(Self::RecordObservation),
            "record-acceptance-receipt" => Some(Self::RecordAcceptanceReceipt),
            "register-attachment" => Some(Self::RegisterAttachment),
            "register-impact-edge" => Some(Self::RegisterImpactEdge),
            "register-exported-copy" => Some(Self::RegisterExportedCopy),
            "set-backup-retention" => Some(Self::SetBackupRetention),
            "create-draft" => Some(Self::CreateDraft),
            "send-draft" => Some(Self::SendDraft),
            "block-send" => Some(Self::BlockSend),
            "reconcile-send" => Some(Self::ReconcileSend),
            "create-correction" => Some(Self::CreateCorrection),
            "revoke-authorization" => Some(Self::RevokeAuthorization),
            "create-delegation" => Some(Self::CreateDelegation),
            "revoke-delegation" => Some(Self::RevokeDelegation),
            "create-dispatch" => Some(Self::CreateDispatch),
            "block-dispatch" => Some(Self::BlockDispatch),
            "change-compute-tier" => Some(Self::ChangeComputeTier),
            "create-deploy-correction" => Some(Self::CreateDeployCorrection),
            "register-repository" => Some(Self::RegisterRepository),
            "revoke-repository" => Some(Self::RevokeRepository),
            "enqueue-registered-merge" => Some(Self::EnqueueRegisteredMerge),
            "claim-registered-merge" => Some(Self::ClaimRegisteredMerge),
            "inspect-claimed-merge" => Some(Self::InspectClaimedMerge),
            "check-claimed-merge-tree" => Some(Self::CheckClaimedMergeTree),
            "verify-claimed-merge-host" => Some(Self::VerifyClaimedMergeHost),
            "update-claimed-merge-ref" => Some(Self::UpdateClaimedMergeRef),
            "accept-claimed-merge" => Some(Self::AcceptClaimedMerge),
            "retire-unbound-merge" => Some(Self::RetireUnboundMerge),
            "record-plan-revision" => Some(Self::RecordPlanRevision),
            "enqueue-planned-merge" => Some(Self::EnqueuePlannedMerge),
            "consume-claimed-merge" => Some(Self::ConsumeClaimedMerge),
            "rebuild-stale-merge" => Some(Self::RebuildStaleMerge),
            "record-claimed-merge-verification" => Some(Self::RecordClaimedMergeVerification),
            "record-claimed-merge-artifact-acceptance" => {
                Some(Self::RecordClaimedMergeArtifactAcceptance)
            }
            "redeem-claimed-merge-ticket" => Some(Self::RedeemClaimedMergeTicket),
            "register-file-channel" => Some(Self::RegisterFileChannel),
            "revoke-file-channel" => Some(Self::RevokeFileChannel),
            "upload-file" => Some(Self::UploadFile),
            "register-project-member" => Some(Self::RegisterProjectMember),
            "deactivate-project-member" => Some(Self::DeactivateProjectMember),
            "register-release-operator" => Some(Self::RegisterReleaseOperator),
            "deactivate-release-operator" => Some(Self::DeactivateReleaseOperator),
            "bootstrap-company-admin" => Some(Self::BootstrapCompanyAdmin),
            "remove-material-reference" => Some(Self::RemoveMaterialReference),
            "revoke-material-access" => Some(Self::RevokeMaterialAccess),
            "delete-material" => Some(Self::DeleteMaterial),
            "replay-material-disposals" => Some(Self::ReplayMaterialDisposals),
            _ => None,
        }
    }

    /// 是否属于阶段准入词表。写库前的闸门用它把两类动作用不同的构造入口分开。
    ///
    /// 判断**不再手写一份名单**，而是问 `StageAction::parse` 认不认这个字符串：
    /// 阶段动作与它的字符串形一一对应（`From<StageAction>` 就是这个契约），
    /// 业务写入的字符串在 `StageAction` 里没有对应物。原先的
    /// `!matches!(self, ImportSource | AppendLink)` 是黑名单——新增一个业务写入却忘了
    /// 加进列表，`for_write` 会当场报 `ActionKindMismatch`；改走单一来源后这类遗忘
    /// 不再存在，而且两份词表无法再各自漂移。
    pub fn is_stage(self) -> bool {
        crate::authorization::StageAction::parse(self.as_str()).is_some()
    }
}

impl From<StageAction> for AuditAction {
    fn from(action: StageAction) -> Self {
        match action {
            StageAction::Submit => Self::Submit,
            StageAction::ManageScope => Self::ManageScope,
            StageAction::Dispatch => Self::Dispatch,
            StageAction::Develop => Self::Develop,
            StageAction::Review => Self::Review,
            StageAction::Accept => Self::Accept,
            StageAction::Release => Self::Release,
            StageAction::Rollback => Self::Rollback,
            StageAction::Prove => Self::Prove,
            StageAction::Reopen => Self::Reopen,
        }
    }
}

/// 一条审计事件。
///
/// 字段与 §8 的六项要求一一对应：谁（`actor`）、做了什么（`action`）、
/// 作用范围（`scope`）、依据（`basis`）、决策（`decision`）与原因（`reason`），
/// 外加贯穿一次动作的关联 ID（`correlation_id`）。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AuditEvent {
    pub company_id: String,
    /// 一次用户动作贯穿的链：入口解析、阶段校验、外部效果、回执共用同一值。
    pub correlation_id: String,
    pub actor: DomainId,
    pub action: AuditAction,
    pub scope: Scope,
    /// 判定的依据标识，形如 `submit:project_membership` / `accept:not_a_member`。
    /// 前缀是动作，便于按动作聚合；后缀是凭据或拒绝码，便于按原因聚合。
    pub basis: String,
    pub decision: AuditDecision,
    /// 拒绝原因（人可读）。放行时必须为 `None`——库层 CHECK 与 `validate` 都拦。
    pub reason: Option<String>,
    /// 业务时间（调用方给的时刻）。与落库时间分开存，恢复重放时才能保留原值。
    pub decided_at: String,
}

/// 拒绝写入的原因。用枚举而非 `String`：调用方要能区分「字段缺失」与「含秘密」，
/// 前者是编程错误，后者是安全问题，处理方式不同。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AuditRejection {
    /// 必填字段为空或全空白。
    BlankField(&'static str),
    /// `allowed` 带了原因，或 `denied` 没带原因。
    DecisionReasonMismatch,
    /// 文本里出现凭据形态。审计表可读，写进去等于泄露。
    SecretInText(&'static str),
    /// 动作与构造入口不匹配：阶段动作只能出自 `from_stage`，业务写入只能出自 `for_write`。
    /// 放过去的话，「准入被拒」与「写入成功」会在同一张表里长得一样。
    ActionKindMismatch(&'static str),
    /// 事务之外的补写只接受 `denied`。
    ///
    /// 业务写入的 `allowed` 审计必须与业务行同事务（写不成整条回滚），
    /// 事后再补一条 `allowed` 等于给一个可能没发生的事实作证。
    ExpectsDenial,
}

impl AuditRejection {
    pub fn explain(self) -> String {
        match self {
            Self::BlankField(field) => format!("审计字段 {field} 为空"),
            Self::DecisionReasonMismatch => {
                "审计的决策与原因不一致：放行不得带原因，拒绝必须带原因".to_string()
            }
            Self::SecretInText(field) => {
                format!("审计字段 {field} 含凭据形态，拒绝落库（审计表可读）")
            }
            Self::ActionKindMismatch(why) => format!("审计动作与构造入口不匹配：{why}"),
            Self::ExpectsDenial => {
                "事务之外只能补写拒绝事件：放行审计必须与业务写入同事务，事后补写会为不存在的事实作证"
                    .to_string()
            }
        }
    }
}

/// 凭据形态的标记。匹配是大小写不敏感的**子串**，宁可误拒也不放行：
/// 误拒的代价是改写一句说明，误放的代价是令牌进了一张长期保留的表。
///
/// 有意不含裸 `token` ——「handshake_token 缺失」这类合法理由会被误伤，
/// 而真正的令牌值前面通常跟着 `=`、`:` 或 `Bearer `。
const SECRET_MARKERS: &[&str] = &[
    "bearer ",
    "authorization:",
    "token=",
    "token:",
    "secret",
    "password",
    "passwd",
    "api_key",
    "apikey",
    "private_key",
];

impl AuditEvent {
    /// 落库前的唯一闸门。`store` 在写之前必须调用它，不允许绕过。
    pub fn validate(&self) -> Result<(), AuditRejection> {
        for (field, value) in [
            ("company_id", Some(self.company_id.as_str())),
            ("correlation_id", Some(self.correlation_id.as_str())),
            ("actor", Some(self.actor.as_str())),
            ("basis", Some(self.basis.as_str())),
            ("decided_at", Some(self.decided_at.as_str())),
        ] {
            match value {
                Some(text) if !text.trim().is_empty() => {}
                _ => return Err(AuditRejection::BlankField(field)),
            }
        }

        match (self.decision, self.reason.as_deref()) {
            (AuditDecision::Allowed, Some(_)) => {
                return Err(AuditRejection::DecisionReasonMismatch);
            }
            (AuditDecision::Denied, None) => {
                return Err(AuditRejection::DecisionReasonMismatch);
            }
            (AuditDecision::Denied, Some(reason)) if reason.trim().is_empty() => {
                return Err(AuditRejection::DecisionReasonMismatch);
            }
            _ => {}
        }

        // `basis` 的前缀恒为 `<action>:`，由 `for_write` / `from_stage` 拼装，是常量；
        // 只有后半段是外部文本。检查整段会**误伤**：`revoke-authorization:` 里就含
        // `authorization:`，而那个标记本来是用来抓 HTTP `Authorization` 头的。
        // 只剥掉「本事件自己的动作名 + 冒号」，剥不掉就整段检查——防的是有人把
        // `authorization: Bearer x` 直接存进 basis 冒充动作前缀。
        let basis_body = self
            .basis
            .strip_prefix(&format!("{}:", self.action.as_str()))
            .unwrap_or(self.basis.as_str());
        for (field, value) in [
            ("correlation_id", Some(self.correlation_id.as_str())),
            ("actor", Some(self.actor.as_str())),
            ("basis", Some(basis_body)),
            ("reason", self.reason.as_deref()),
        ] {
            let Some(text) = value else { continue };
            let lowered = text.to_ascii_lowercase();
            if let Some(marker) = SECRET_MARKERS
                .iter()
                .find(|marker| lowered.contains(**marker))
            {
                let _ = marker;
                return Err(AuditRejection::SecretInText(field));
            }
        }

        Ok(())
    }

    /// 从六阶段判定生成审计事件。`correlation_id` 由调用方给：
    /// 它属于「这次动作」，不属于判定函数——判定函数不知道外部效果那一段。
    pub fn from_stage(
        company_id: impl Into<String>,
        correlation_id: impl Into<String>,
        decision: &StageDecision,
        decided_at: impl Into<String>,
    ) -> Self {
        let audit = decision.audit();
        let (outcome, evidence, reason) = match decision {
            StageDecision::Allowed { basis, .. } => (AuditDecision::Allowed, basis.as_str(), None),
            StageDecision::Denied { reason, .. } => (
                AuditDecision::Denied,
                reason.as_str(),
                Some(audit.basis.clone()),
            ),
        };
        Self {
            company_id: company_id.into(),
            correlation_id: correlation_id.into(),
            actor: audit.actor.clone(),
            action: AuditAction::from(audit.action),
            scope: audit.scope.clone(),
            // 前缀是动作：同一条链里可能有多段判定（提交 → 接受），只按凭据名读会串。
            basis: format!("{}:{}", audit.action.as_str(), evidence),
            decision: outcome,
            reason,
            decided_at: decided_at.into(),
        }
    }

    /// 准入之外的**持久写入**的审计事件（导入来源、追加关联）。
    ///
    /// 与 `from_stage` 分开而不是共用一个函数：这两类事件的决策段语义不同。
    /// 阶段判定的 `allowed` 是「这次动作被允许」；写入的 `allowed` 是「这次写入发生了」——
    /// 因为写不成的路径会连业务行一起回滚，审计也就不会留下，所以能写进表里的写入审计
    /// 必然是既成事实。共用一个构造函数会让这句话在代码里看不出来。
    ///
    /// `evidence` 是「凭什么这么做」的那一段（如 `source_identity` / `work_package`），
    /// 与阶段动作一样拼成 `动作:依据`。
    ///
    /// 拒绝路径（如 `SOURCE_ALREADY_LINKED`）不走本函数：拒绝会让业务事务回滚，
    /// 回滚会带走同一事务里的审计行。这类事件由 [`for_rejection`](Self::for_rejection)
    /// 构造，并由 `SqliteStore::record_write_rejection` 在事务之外补写。
    pub fn for_write(
        company_id: impl Into<String>,
        correlation_id: impl Into<String>,
        actor: DomainId,
        action: AuditAction,
        scope: Scope,
        evidence: &str,
        decided_at: impl Into<String>,
    ) -> Result<Self, AuditRejection> {
        if action.is_stage() {
            return Err(AuditRejection::ActionKindMismatch(
                "阶段动作必须由 from_stage 生成：准入被拒与写入成功不能记成同一件事",
            ));
        }
        if evidence.trim().is_empty() {
            return Err(AuditRejection::BlankField("evidence"));
        }
        Ok(Self {
            company_id: company_id.into(),
            correlation_id: correlation_id.into(),
            actor,
            action,
            scope,
            basis: format!("{}:{evidence}", action.as_str()),
            // 写入既成事实才算数，所以恒为 allowed、恒无原因。
            decision: AuditDecision::Allowed,
            reason: None,
            decided_at: decided_at.into(),
        })
    }

    /// 一次**被拒绝的持久写入**的审计事件（P8 3.5「拒绝路径留痕」）。
    ///
    /// 为什么要有独立入口：拒绝会让业务事务回滚，同事务里的审计行跟着消失；
    /// 而 §8 要证明的恰恰是「谁在什么时候被拒绝、因为什么」。所以这类事件必须在
    /// 事务之外补写，构造时也就不能声称「写入发生了」——它恒为 `denied`。
    ///
    /// `code` 是领域层给出的稳定错误码（`LinkError::code` 等），拼进 `basis` 的
    /// 动作前缀之后，形如 `append-link:LINK_VERSION_CONFLICT`；`reason` 是人可读的
    /// 拒绝原因。两者都不由调用方自由发挥：码来自错误枚举，原因来自 `explain()`，
    /// 否则审计会变成「调用方写什么就是什么」。
    ///
    /// 与 `from_stage` 的区别：那条记的是**准入判定**（改这件事需要什么凭据），
    /// 这条记的是**写入被业务规则挡下**（凭据没问题，事实变了 / 已经挂过了）。
    /// 混成一个构造入口，读表的人就分不清「没权限」与「改不了」。
    /// 八个参数是有意的：码与原因必须分开传（并成一个结构体会让调用点看不出
    /// 「拒绝 = 稳定码 + 人可读原因」这一对），其余六个与 `for_write` 同形。
    #[allow(clippy::too_many_arguments)]
    pub fn for_rejection(
        company_id: impl Into<String>,
        correlation_id: impl Into<String>,
        actor: DomainId,
        action: AuditAction,
        scope: Scope,
        code: &str,
        reason: impl Into<String>,
        decided_at: impl Into<String>,
    ) -> Result<Self, AuditRejection> {
        if action.is_stage() {
            return Err(AuditRejection::ActionKindMismatch(
                "阶段准入的拒绝必须由 from_stage 生成：没权限与改不了不是同一件事",
            ));
        }
        if code.trim().is_empty() {
            return Err(AuditRejection::BlankField("code"));
        }
        let reason = reason.into();
        if reason.trim().is_empty() {
            return Err(AuditRejection::BlankField("reason"));
        }
        Ok(Self {
            company_id: company_id.into(),
            correlation_id: correlation_id.into(),
            actor,
            action,
            scope,
            basis: format!("{}:{code}", action.as_str()),
            decision: AuditDecision::Denied,
            reason: Some(reason),
            decided_at: decided_at.into(),
        })
    }
}

/// 从库里读回的一行。`sequence` 是读库顺序的唯一依据——业务时间可能相同，
/// 落库时间可能被恢复脚本重写，只有自增序号永远单调。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AuditRecord {
    pub sequence: i64,
    pub event: AuditEvent,
    pub recorded_at_ms: i64,
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::authorization::{StageAction, StageFacts, StageTarget, authorize_stage};
    use crate::domain::{Principal, PrincipalKind};

    fn scope() -> Scope {
        Scope {
            company_id: DomainId::new("c-1"),
            project_id: Some(DomainId::new("p-1")),
            issue_id: None,
        }
    }

    fn base() -> AuditEvent {
        AuditEvent {
            company_id: "c-1".to_string(),
            correlation_id: "req-7".to_string(),
            actor: DomainId::new("u-1"),
            action: AuditAction::Submit,
            scope: scope(),
            basis: "submit:project_membership".to_string(),
            decision: AuditDecision::Allowed,
            reason: None,
            decided_at: "2026-11-21T10:00:00Z".to_string(),
        }
    }

    #[test]
    fn allowed_with_reason_is_rejected() {
        let event = AuditEvent {
            reason: Some("多余的解释".to_string()),
            ..base()
        };
        assert_eq!(
            event.validate(),
            Err(AuditRejection::DecisionReasonMismatch),
            "放行带原因会让『有无原因』失去判别力"
        );
    }

    #[test]
    fn denied_without_reason_is_rejected() {
        let event = AuditEvent {
            decision: AuditDecision::Denied,
            ..base()
        };
        assert_eq!(
            event.validate(),
            Err(AuditRejection::DecisionReasonMismatch),
            "拒绝不写原因，审计就回答不了『为什么』"
        );
    }

    #[test]
    fn denied_with_blank_reason_is_rejected() {
        let event = AuditEvent {
            decision: AuditDecision::Denied,
            reason: Some("   ".to_string()),
            ..base()
        };
        assert_eq!(
            event.validate(),
            Err(AuditRejection::DecisionReasonMismatch)
        );
    }

    #[test]
    fn blank_required_field_names_the_field() {
        let event = AuditEvent {
            correlation_id: " ".to_string(),
            ..base()
        };
        assert_eq!(
            event.validate(),
            Err(AuditRejection::BlankField("correlation_id"))
        );
    }

    #[test]
    fn secret_shaped_basis_is_rejected() {
        for text in [
            "Authorization: Bearer abc123",
            "handshake_token=deadbeef",
            "client_secret 轮换后",
            "db password 在环境变量",
        ] {
            let event = AuditEvent {
                basis: text.to_string(),
                ..base()
            };
            assert!(
                matches!(event.validate(), Err(AuditRejection::SecretInText(_))),
                "{text} 应被判为含凭据"
            );
        }
    }

    #[test]
    fn ordinary_explanations_are_not_mistaken_for_secrets() {
        // 反向用例：误伤会让合法审计写不进去，等于把闸门调成常闭。
        for text in [
            "submit:project_membership",
            "accept:not_a_member",
            "项目成员，当前 Grant 有效",
            "handshake_token 缺失（未读取字段值）",
            "依据 I-65 检查点游标",
        ] {
            let event = AuditEvent {
                basis: text.to_string(),
                ..base()
            };
            assert_eq!(event.validate(), Ok(()), "{text} 不应被判为含凭据");
        }
    }

    #[test]
    fn from_stage_carries_basis_and_reason_apart() {
        let facts = StageFacts::default();
        let actor = Principal {
            id: DomainId::new("u-1"),
            kind: PrincipalKind::User,
            claimed_roles: Vec::new(),
        };
        let target = StageTarget::new(scope(), 1);
        let decision = authorize_stage(
            &facts,
            &actor,
            StageAction::Submit,
            &target,
            "2026-11-21T10:00:00Z",
        );
        assert!(!decision.is_allowed(), "空事实下提交应被拒（不是成员）");
        let event = AuditEvent::from_stage("c-1", "req-7", &decision, "2026-11-21T10:00:00Z");
        assert_eq!(event.decision, AuditDecision::Denied);
        assert_eq!(event.basis, "submit:not_a_member");
        assert_eq!(event.reason.as_deref(), Some("不是该项目成员"));
        assert_eq!(event.validate(), Ok(()));
    }

    #[test]
    fn decision_round_trips_through_text() {
        for decision in [AuditDecision::Allowed, AuditDecision::Denied] {
            assert_eq!(AuditDecision::parse(decision.as_str()), Some(decision));
        }
        assert_eq!(AuditDecision::parse("maybe"), None);
    }

    /// 词表是闭集：每个取值都能往返，表外值一律 `None`（读库时报错，不静默回退）。
    #[test]
    fn action_vocabulary_is_closed_under_round_trip() {
        for action in [
            AuditAction::Submit,
            AuditAction::ManageScope,
            AuditAction::Dispatch,
            AuditAction::Develop,
            AuditAction::Review,
            AuditAction::Accept,
            AuditAction::Release,
            AuditAction::Rollback,
            AuditAction::Prove,
            AuditAction::Reopen,
            AuditAction::ImportSource,
            AuditAction::AppendLink,
            AuditAction::RecordObservation,
            AuditAction::RegisterProjectMember,
            AuditAction::DeactivateProjectMember,
            AuditAction::RegisterReleaseOperator,
            AuditAction::DeactivateReleaseOperator,
            AuditAction::BootstrapCompanyAdmin,
        ] {
            assert_eq!(AuditAction::parse(action.as_str()), Some(action));
        }
        assert_eq!(
            AuditAction::parse("import_source"),
            None,
            "下划线不是词表取值"
        );
        assert_eq!(AuditAction::parse("link"), None);
    }

    /// 阶段准入与业务写入必须分得开：混在一起，`StageRequirement` 就无法诚实回答。
    #[test]
    fn stage_actions_and_business_writes_are_disjoint() {
        for action in [
            AuditAction::Submit,
            AuditAction::ManageScope,
            AuditAction::Dispatch,
            AuditAction::Develop,
            AuditAction::Review,
            AuditAction::Accept,
            AuditAction::Release,
            AuditAction::Rollback,
            AuditAction::Prove,
            AuditAction::Reopen,
        ] {
            assert!(action.is_stage(), "{} 必须是阶段动作", action.as_str());
        }
        for action in [
            AuditAction::ImportSource,
            AuditAction::AppendLink,
            AuditAction::RecordObservation,
            AuditAction::RevokeAuthorization,
            AuditAction::CreateDispatch,
            AuditAction::BlockDispatch,
            AuditAction::RegisterProjectMember,
            AuditAction::DeactivateProjectMember,
            AuditAction::RegisterReleaseOperator,
            AuditAction::DeactivateReleaseOperator,
            AuditAction::BootstrapCompanyAdmin,
        ] {
            assert!(!action.is_stage(), "{} 不是阶段动作", action.as_str());
        }
        // 阶段判定与词表**同源**：凡是 `StageAction` 认得的字符串，`is_stage` 必须为真；
        // 反之业务写入的字符串 `StageAction::parse` 必须不认。这条断言盯的是
        // 「以后有人给审计加了个阶段动作的字符串，却忘了让 `StageAction` 认识它」——
        // 那种情况下 `for_write` 会放行一个本该只由判定生成的阶段事件。
        for action in [
            AuditAction::ImportSource,
            AuditAction::AppendLink,
            AuditAction::RecordObservation,
            AuditAction::RevokeAuthorization,
            AuditAction::CreateDispatch,
            AuditAction::BlockDispatch,
            AuditAction::RegisterProjectMember,
            AuditAction::DeactivateProjectMember,
            AuditAction::RegisterReleaseOperator,
            AuditAction::DeactivateReleaseOperator,
            AuditAction::BootstrapCompanyAdmin,
        ] {
            assert!(
                StageAction::parse(action.as_str()).is_none(),
                "{} 是业务写入，不应被 `StageAction` 认识",
                action.as_str()
            );
        }
        // `StageAction` 的每个变体都能映射进来，且映射结果仍是阶段动作——
        // 漏映射会让 `from_stage` 生成的 basis 前缀与实际动作不符。
        for action in [
            StageAction::Submit,
            StageAction::ManageScope,
            StageAction::Dispatch,
            StageAction::Develop,
            StageAction::Review,
            StageAction::Accept,
            StageAction::Release,
            StageAction::Rollback,
            StageAction::Prove,
            StageAction::Reopen,
        ] {
            let mapped = AuditAction::from(action);
            assert!(mapped.is_stage());
            assert_eq!(mapped.as_str(), action.as_str(), "词表必须同形");
        }
    }

    /// 脱敏闸门只看 `basis` 的正文：动作前缀是程序拼的常量，不该被当成凭据文本。
    ///
    /// 这条也是 `revoke-authorization` 这个动作名能成立的前提——它的前缀里含
    /// `authorization:`（标记表里那一条本来是抓 HTTP `Authorization` 头的）。
    /// 若整段检查，撤权审计永远写不进去，而报错只会说「basis 含凭据」，
    /// 病因离现场很远。
    #[test]
    fn secret_markers_scan_the_basis_body_not_the_action_prefix() {
        let mut event = base();
        event.action = AuditAction::RevokeAuthorization;
        event.basis = "revoke-authorization:principal_revocation".to_string();
        assert!(event.validate().is_ok(), "动作前缀不该被当成凭据文本");

        // 前缀剥不掉时整段检查：不能靠「随便加个像前缀的东西」绕过闸门。
        let mut forged = base();
        forged.basis = "authorization: Bearer abc".to_string();
        assert!(
            matches!(
                forged.validate(),
                Err(AuditRejection::SecretInText("basis"))
            ),
            "冒充前缀的整段文本必须照旧被拒"
        );

        // 剥掉真前缀之后，正文仍要检查。
        let mut body = base();
        body.basis = "submit:authorization: Bearer abc".to_string();
        assert!(
            matches!(body.validate(), Err(AuditRejection::SecretInText("basis"))),
            "正文里的凭据形态仍然要拦"
        );
    }

    /// `for_write` 拒绝阶段动作：那种事件只能出自判定，不能由调用方凭空构造。
    #[test]
    fn for_write_refuses_stage_actions() {
        let err = AuditEvent::for_write(
            "c-1",
            "k-1",
            DomainId::new("u-1"),
            AuditAction::Accept,
            scope(),
            "grant:accept",
            "2026-11-22T00:00:00Z",
        )
        .expect_err("阶段动作不得由 for_write 生成");
        assert!(matches!(err, AuditRejection::ActionKindMismatch(_)));
    }

    /// 写入审计恒为 allowed 且无原因，basis 以动作名开头——与阶段动作同形，便于按动作聚合。
    #[test]
    fn for_write_marks_an_established_write() {
        let event = AuditEvent::for_write(
            "c-1",
            "k-1",
            DomainId::new("u-1"),
            AuditAction::ImportSource,
            scope(),
            "source_identity",
            "2026-11-22T00:00:00Z",
        )
        .expect("业务写入应可构造");
        assert_eq!(event.action, AuditAction::ImportSource);
        assert_eq!(event.basis, "import-source:source_identity");
        assert_eq!(event.decision, AuditDecision::Allowed);
        assert_eq!(event.reason, None);
        assert_eq!(event.validate(), Ok(()));
    }

    /// 依据为空等于没写「凭什么」，与字段缺失同档处理。
    #[test]
    fn for_write_requires_evidence() {
        let err = AuditEvent::for_write(
            "c-1",
            "k-1",
            DomainId::new("u-1"),
            AuditAction::AppendLink,
            scope(),
            "   ",
            "2026-11-22T00:00:00Z",
        )
        .expect_err("空依据不得写入");
        assert_eq!(err, AuditRejection::BlankField("evidence"));
    }

    /// 拒绝事件恒为 `denied`，码进 `basis` 的动作前缀之后，原因原样保留。
    #[test]
    fn for_rejection_marks_a_denied_write() {
        let event = AuditEvent::for_rejection(
            "c-1",
            "req-9",
            DomainId::new("u-1"),
            AuditAction::AppendLink,
            scope(),
            "LINK_VERSION_CONFLICT",
            "期望版本 1，当前版本 2",
            "2026-11-23T10:00:00Z",
        )
        .expect("拒绝事件应可构造");
        assert_eq!(event.decision, AuditDecision::Denied);
        assert_eq!(event.basis, "append-link:LINK_VERSION_CONFLICT");
        assert_eq!(event.reason.as_deref(), Some("期望版本 1，当前版本 2"));
        assert_eq!(event.validate(), Ok(()), "自造的拒绝事件必须能落库");
    }

    /// 阶段动作的拒绝不得从这里出：那条路要回答「缺什么凭据」，由 `from_stage` 负责。
    #[test]
    fn for_rejection_refuses_stage_actions() {
        let err = AuditEvent::for_rejection(
            "c-1",
            "req-9",
            DomainId::new("u-1"),
            AuditAction::Release,
            scope(),
            "RELEASE_NOT_OPERATOR",
            "不是发布操作人",
            "2026-11-23T10:00:00Z",
        )
        .expect_err("阶段动作的拒绝不得由 for_rejection 生成");
        assert!(matches!(err, AuditRejection::ActionKindMismatch(_)));
    }

    /// 码与原因都是必填：缺任一项，审计就回答不了「为什么被拒」。
    #[test]
    fn for_rejection_requires_code_and_reason() {
        let blank_code = AuditEvent::for_rejection(
            "c-1",
            "req-9",
            DomainId::new("u-1"),
            AuditAction::AppendLink,
            scope(),
            " ",
            "原因",
            "2026-11-23T10:00:00Z",
        )
        .expect_err("空码不得写入");
        assert_eq!(blank_code, AuditRejection::BlankField("code"));

        let blank_reason = AuditEvent::for_rejection(
            "c-1",
            "req-9",
            DomainId::new("u-1"),
            AuditAction::AppendLink,
            scope(),
            "LINK_VERSION_CONFLICT",
            "  ",
            "2026-11-23T10:00:00Z",
        )
        .expect_err("空原因不得写入");
        assert_eq!(blank_reason, AuditRejection::BlankField("reason"));
    }

    /// 拒绝原因同样要过脱敏闸门：错误文本里可能带用户输入。
    #[test]
    fn for_rejection_reason_is_still_scrutinized() {
        let event = AuditEvent::for_rejection(
            "c-1",
            "req-9",
            DomainId::new("u-1"),
            AuditAction::AppendLink,
            scope(),
            "LINK_VERSION_CONFLICT",
            "客户端传了 Authorization: Bearer abc",
            "2026-11-23T10:00:00Z",
        )
        .expect("构造阶段不看内容");
        assert!(
            matches!(
                event.validate(),
                Err(AuditRejection::SecretInText("reason"))
            ),
            "拒绝原因含凭据形态时不得落库"
        );
    }
}
