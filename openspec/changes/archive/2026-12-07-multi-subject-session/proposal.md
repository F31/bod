## Why

ADR-0007 把主体固定为宿主进程的本地 OS 身份，只能覆盖单用户桌面；共享工作站、移动 Web、插件和 Agent 回报无法区分「谁提交的」，审计归属会失真。ADR-0014 已由项目负责人签署为 `accepted`，v1 已落地，但仓内只有 ADR 与实现、没有 openspec Change 载体。本 Change 把已实现的行为写成可测试规格与验收映射，明确桌面 v1 的边界，并把移动端与插件留成 Non-Goals，避免后续 Change 各自猜测多主体语义。

## What Changes

- 新增 `subject-session` 能力：宿主签发长期主体凭据（`bodsub_`，只存 SHA-256 摘要，明文只显示一次），客户端用凭据换短期 HMAC 会话令牌（`bodst_`，≤ 10 分钟），业务接口只认令牌。
- 产品接口主体解析只有一处：有效令牌 → 令牌中的主体；无凭据时保留宿主 OS 身份；请求体、查询串与自报头不参与判定。
- **回退关闭是机械的**：某公司存在至少一条有效主体凭据后，只带宿主会话密钥的 `/api/v1/*` 请求回 401。
- 管理入口只对本机宿主会话开放：`POST /api/v1/subject-credentials`（签发）、`GET /api/v1/subject-credentials`（列表，不含摘要/明文）、`POST /api/v1/subject-credentials/revoke`（撤销）；换令牌为 `POST /api/v1/sessions`。
- 撤销即时生效：置 `revoked_at_ms` 后，由该凭据换出的令牌下一次请求即 401；令牌无状态，每请求按 `credential_id` 复核，不建会话表。
- 审计记 `principal_id` + `credential_id` + 动作 + 依据；任何日志、审计、错误文案与列表都不含凭据明文或令牌文本。
- 客户端接线：CLI `bod subject issue|revoke|list` 与 `bod session mint`；桌面壳 `subject_session` 从 `BOD_SUBJECT_CREDENTIAL` 或描述文件旁 `subjects/` 读取长期凭据换令牌，长期凭据不过桥，令牌只进 WebView 内存。
- 本 Change **不改** ADR-0011 的唯一写者边界，也**不改** `authorization::access_record` 的授权判定；凭据只回答「谁」，不扩权。

## Capabilities

### New Capabilities
- `subject-session`: 宿主签发的主体凭据、短期会话令牌、主体解析、撤销即时失效、审计归属与回退关闭。

### Modified Capabilities
<!-- 无。identity-access 的既有需求不变；ADR-0007 §6 的修订已记录在 ADR-0014。 -->

## Impact

- 迁移：`crates/bod-app/migrations/064_subject_credentials.sql`（新增 `subject_credentials`，只存摘要与状态）。
- 应用层：`crates/bod-app/src/subject_credential.rs`、`store/subject.rs`、`http_router.rs`（`Auth::LocalAdmin` / `AuthenticatedSubject`）、`host_handshake.rs`（`resolve_subject`、进程内签名密钥、实例绑定）、`delivery_api.rs` 与 `material_disposal_api.rs`（按主体装配 actor）。
- CLI：`crates/bod/src/subject_commands.rs`、`main.rs` 分发；CLI 不打开可写库（G-1g 不放宽）。
- 桌面/前端：`apps/desktop/shell/src/main.rs` 的 `subject_session`（白名单第 3 条）、`apps/workbench` 的 `bridge.ts` / `api.ts` / `App.vue`；令牌不进 DOM/localStorage。
- 契约：OpenAPI 新增 IssueCommand / IssuedCredential / CredentialView / CredentialListResponse / RevokeCommand / SessionResponse / CredentialErrorResponse；DTO 由契约生成，不手抄。
- 依赖：不新增默认依赖；HMAC-SHA256 复用 `bod-core` 的 SHA-256，不做自研密码原语以外的密码库引入。
- 非目标：移动端与插件的主体接入；外部 IdP / OIDC；凭据级 scopes；远程/移动端管理入口；会话表或服务端会话 id；滑动续期；Tokio/Axum（ADR-0001 + ADR-0013 未撤销）。