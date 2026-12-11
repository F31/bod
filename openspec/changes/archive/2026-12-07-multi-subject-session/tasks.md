## 1. 规格与账本

- [x] 1.1 写 proposal / design / `subject-session` 规格，明确桌面 v1、回退关闭与 Non-Goals
- [x] 1.2 在 ADR-0014 落地记录、README 与 AGENTS 当前推进中记录签署与边界

## 2. 存储与迁移

- [x] 2.1 迁移 `064_subject_credentials.sql`：只存 `secret_digest` 与状态，主键 `(company_id, credential_id)`，主体索引
- [x] 2.2 `store/subject.rs` 提供签发、列表、有效凭据计数与撤销读写，撤销只置时间不删行

## 3. 凭据与令牌

- [x] 3.1 `subject_credential.rs` 提供签发/列表/撤销/长期凭据验证，明文只在签发响应出现
- [x] 3.2 令牌用 HMAC-SHA256 签名，绑定公司、宿主实例与 `credential_id`，TTL 10 分钟；含 RFC 4231 向量自检
- [x] 3.3 表外主体类型拒绝签发；列表与错误响应不回显摘要、明文或令牌

## 4. 宿主接线

- [x] 4.1 `http_router` 增加 `Auth::LocalAdmin`、`AuthenticatedSubject` 与按主体分发
- [x] 4.2 `host_handshake::resolve_subject` 验令牌并按 `credential_id` 复核撤销；有效凭据存在时关闭 OS 回退
- [x] 4.3 `delivery_api` / `material_disposal_api` 的读写端口按已解析主体装配 actor
- [x] 4.4 绑定 `POST/GET /api/v1/subject-credentials`、`POST /api/v1/subject-credentials/revoke` 与 `POST /api/v1/sessions`

## 5. 客户端

- [x] 5.1 CLI `bod subject issue|revoke|list` 与 `bod session mint` 走宿主客户端，不打开可写库
- [x] 5.2 桌面壳 `subject_session` 读取长期凭据换令牌，长期凭据不过桥；桥接白名单 3 条两侧相等
- [x] 5.3 工作台每次请求取短期令牌，令牌只放内存，不写 DOM/localStorage；到期前重换

## 6. 契约与测试

- [x] 6.1 OpenAPI 新增 7 个组件并由 `xtask workbench-dto` 生成前端类型，不手抄
- [x] 6.2 `subject_session_e2e` 覆盖两主体审计归属、回退关闭、撤销即时、篡改拒绝、列表无秘密
- [x] 6.3 `window_smoke` 真窗口 3 条通过；主体令牌用例断言令牌不进 DOM、审计 actor 为令牌主体
- [x] 6.4 单元测试覆盖凭据签发/撤销/令牌校验与路由鉴权

## 7. 出口

- [x] 7.1 跑 `openspec validate --all --strict`、Rust/前端测试、clippy 与 `verify --stage P0`
- [x] 7.2 已知限制写明：移动端/插件未接、真窗口未进 CI、支持矩阵无多主体行、不升 Supported
- [x] 7.3 归档本 Change，`subject-session` 同步进 `openspec/specs/`