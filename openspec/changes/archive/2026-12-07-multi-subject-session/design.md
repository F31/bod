## Context

ADR-0007 §6 把产品接口主体固定为宿主进程的本地 OS 身份；ADR-0014（2026-12-07 签署 `accepted`）修订该条，允许宿主签发可撤销的主体凭据，并用短期令牌承接多主体会话。实现 v1 已落地：迁移 064、`subject_credential`、`store/subject`、四条路由、CLI、桌面壳 `subject_session`、真窗口断言。本 Change 的任务是把已实现行为写成规格与验收映射，并明确 v1 边界，不重新设计运行时。

约束：控制面仍是唯一业务写者（ADR-0011）；`authorization::access_record` 仍是唯一授权入口；CLI 不打开可写库（G-1g）；桥接命令只许白名单（G-1e）；不引入 Tokio/Axum（ADR-0001 + ADR-0013）。

## Goals / Non-Goals

**Goals:**
- 同一宿主上的多个主体可各自提交，审计归属到令牌主体而不是宿主 OS 账户。
- 长期凭据只换短期令牌；业务接口只认令牌；WebView 只持有令牌。
- 撤销立即生效；有有效凭据后，旧 OS 身份回退机械关闭。
- 凭据明文、摘要与令牌不进入日志、审计、列表、生成物或 DOM。
- 行为可被现有 e2e、单测与真窗口用例逐条复核。

**Non-Goals:**
- 移动端与插件的主体接入（保持 `Unverified`，另立 Change）。
- 外部 IdP / OIDC、跨部署身份联邦。
- 凭据级 scopes、远程/移动端管理入口。
- 会话表、服务端会话 id、滑动续期或刷新令牌。
- 用凭据替代 `access_record` 的授权判定。

## Decisions

### 1. 两层凭据：长期凭据只换令牌

长期凭据 `bodsub_<credential_id>.<secret>` 由宿主签发，明文只在签发响应出现一次；库中只存 `sha256(secret)`，主键 `(company_id, credential_id)`。业务接口不接受长期凭据，只接受 `POST /api/v1/sessions` 换出的 `bodst_` 令牌。

**替代**：长期凭据直接做 Bearer（暴露面大，撤销前无法缩短泄漏窗口）；会话表 + 服务端会话 id（引入第二份在线状态与清理逻辑）。两者都否决。

### 2. 令牌无状态，每请求复核凭据

令牌是 HMAC-SHA256 签名的紧凑文本，携带 `principal_id` / `company_id` / `credential_id` / `host_instance_id` / `issued_at` / `expires_at`（TTL 10 分钟）。校验顺序固定：签名 → 公司/实例 → 到期 → 凭据行仍有效且未撤销。任一不符都是 401，不对外细分原因。

**代价**：每请求一次索引读；凭据量增长时靠 `idx_subject_credentials_principal` 与主键查询。**不做**会话表与滑动续期：到期即重新换令牌，少一条状态。

### 3. 主体解析只有一处，回退关闭是机械判据

`host_handshake::resolve_subject` 在路由与鉴权之前解析 Bearer：

1. `bodst_` 有效 → 令牌主体；
2. `bodsub_` 只交给换令牌路由（`Auth::InHandler`）；
3. 无令牌 → 宿主 OS 身份，但仅当该公司有效凭据数为 0；否则 401。

判据可直接查：`subject_credentials WHERE company_id=? AND revoked_at_ms IS NULL` 的计数。回退在凭据出现后自动关闭，避免“上了凭据但旧路径仍可用”的装饰性多主体。

**替代**：在 handler 里各自判定（主体会分裂成多处）；用配置开关关闭回退（可被误配，且不是“有凭据即关闭”的事实判据）。

### 4. 管理员入口只认本机宿主会话

`POST/GET /api/v1/subject-credentials` 与 `POST /api/v1/subject-credentials/revoke` 使用 `Auth::LocalAdmin`（宿主会话密钥，走 Host/Origin 校验）；主体令牌不能签发、列或撤销别人。撤销用 `POST .../revoke` 而不是 ADR 草案里的 `DELETE`，以落地记录为准：避免部分客户端/代理对 DELETE 的兼容问题，语义不变。

**替代**：让主体令牌也能管理自己的凭据（自我扩权面）；远程管理入口（v1 无真实需求）。

### 5. 客户端保管：长期凭据不过桥，令牌只进内存

桌面壳 `subject_session` 从 `BOD_SUBJECT_CREDENTIAL` 或描述文件旁 `subjects/` 读取长期凭据，调用 `/api/v1/sessions` 换令牌；返回 `{token, expires_at_ms}`。前端只在内存缓存令牌，提前 30 秒重换；不写 DOM、localStorage、日志。桥接白名单从 2 条增至 3 条（`connection_status` / `host_session` / `subject_session`），`[G-1e]` 两侧集合相等。

**已知边界**：WebView 内注入脚本仍能读到内存中的令牌。v1 用短期、绑公司、绑实例的令牌把损失上界压到 10 分钟；这不等于消除 XSS，CSP 与 DOM 断言只降低风险。

### 6. 审计归属与失败码

审计事件记 `principal_id` / `credential_id` / 动作 / 依据；主体解析失败回 401，权限不足回 403，稳定码由路由表声明。列表响应只回 `credential_id`、主体、状态与到期，不含摘要或明文；错误文案不回显令牌或凭据。

### 7. 迁移与契约

`064_subject_credentials.sql` 用 `CREATE TABLE IF NOT EXISTS` / `CREATE INDEX IF NOT EXISTS`，因为 `open` 会重放全部迁移。OpenAPI 从路由表投影；新增 7 个组件后由 `xtask workbench-dto` 生成前端类型，DTO 不手抄。`same_schema_ignoring_title` 处理 schemars 独立形态带 `title`、嵌套形态不带 `title` 的差异；撤销路由不手写 404 响应。

## Risks / Trade-offs

- [XSS 仍可读内存令牌] → 短期 + 绑公司/实例 + 撤销即时；CSP 与真窗口 DOM 断言降低风险，但不宣称消除。
- [令牌 TTL 与时钟偏移] → 客户端提前 30 秒重换；服务端以自身时钟校验；不做滑动续期。
- [每请求一次凭据查询] → 主键 + 主体索引；凭据规模增长时按 ADR-0014 撤销条件 2 复核。
- [撤销不回溯已发生的外部副作用] → 与既有“撤权保留历史归属”同口径，审计保留事实。
- [v1 未接 OS keychain] → 先支持环境变量与 `subjects/` 目录；生产 keychain 留作后续，文档不得写成已支持。
- [真窗口证据未进 CI] → 继续记为本机证据；未进 CI 前不据此升 `Supported`。
- [旧代码回滚后忽略凭据] → 回滚会退回 OS 身份，审计归属可能回退；回滚前先撤销全部凭据并记录决定。
- [移动端/插件未接] → 明确 Non-Goals，支持矩阵保持 `Unverified`/`Planned`。

## Migration Plan

1. 应用迁移 064；不建会话表，不写默认凭据。
2. 无凭据时行为与 ADR-0007 一致；管理员用 `bod subject issue` 签发第一条凭据后，该公司 OS 回退自动关闭。
3. 客户端改用 `/api/v1/sessions` 换令牌；旧客户端只带会话密钥会得到 401，需在同一窗口内切换。
4. 回滚：先 `bod subject revoke` 撤销全部凭据，确认回退恢复；保留表不影响旧代码。若直接回滚代码，审计归属退回 OS 身份，必须记录原因。

## Open Questions

- 生产环境的 OS keychain 读取（macOS Keychain / Windows Credential Manager / Linux Secret Service）何时接入；v1 只做环境变量与 `subjects/`。
- 移动端与插件的凭据保管与令牌刷新是否共用本 Change 的协议，还是另立 Change。
- 是否需要在支持矩阵新增“多主体会话”行；补行前保持 0 Supported。
- 真窗口断言是否进入 Linux CI（需要 xvfb 与 Tauri 依赖）；未进 CI 前只记本机证据。