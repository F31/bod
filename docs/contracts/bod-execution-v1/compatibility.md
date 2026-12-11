# bod-execution/v1 兼容性与判定规则（契约修订号 2）

本文件与 `schema/`、`fixtures/`、`vectors/` 共同构成 bod-execution/v1 的机器可读契约。schema 约束结构，本文件约束结构之外的行为：版本、通道、鉴权载体、序号、签名与错误码。两者冲突时以 schema 为准并修订本文件。

## 版本政策

- 协议标识由两部分组成：主版本 `protocol_version`（`bod-execution/v1`）与 `contract_revision`（正整数，本版为 2）。
- **封闭 schema**：所有消息与事件信封都是 `additionalProperties: false`，事件 `kind` 与错误码都是封闭枚举。v1 内任何结构变更（新增可选字段、新增消息、新增事件 kind、新增错误码）都必须升 `contract_revision`。
- 删除字段、改变字段语义或类型属于不兼容变更，必须升主版本（v2），旧版本目录保留。
- 节点在 `PairingRequest` 与 `Register` 中声明它钉住的确切修订号。宿主在 `Registered` 中返回当前修订号 `contract_revision` 与最低支持的节点修订号 `min_supported_node_revision`。节点修订号落在 `[min_supported_node_revision, contract_revision]` 之外时，宿主返回 `BOD_NODE_REVISION_UNSUPPORTED`。
- 宿主不得向节点发送其修订号未定义的消息、字段或事件 kind；需要新能力时先要求节点升级。节点收到修订号之外的结构时按 `BOD_NODE_REVISION_UNSUPPORTED` 拒绝，不猜测语义。
- 宿主先判主版本与修订号，再做结构校验。主版本不是 `bod-execution/v1` 的注册请求本身可能不符合 schema，宿主仍须返回 `BOD_NODE_PROTOCOL_INCOMPATIBLE`。
- 双机演练证据记录 `bod-execution/v1` 修订号（P6 2.8 的 `contract_version` 读数取 `bod-execution/v1` 加修订号，例如 `bod-execution/v1 r2`）。

## 消息集

| 消息 | 方向 | 鉴权 | 应答 |
|---|---|---|---|
| PairingRequest | 节点 → 宿主 | 配对码 | PairingStatus |
| PairingStatus | 宿主 → 节点 | — | — |
| Register | 节点 → 宿主 | 设备令牌 | Registered |
| Registered | 宿主 → 节点 | — | — |
| Claim | 节点 → 宿主 | 设备令牌 | Assignment、ClaimEmpty 或 Error |
| ClaimEmpty | 宿主 → 节点 | — | — |
| Assignment | 宿主 → 节点 | — | — |
| LeaseRenew | 节点 → 宿主 | 运行令牌 | LeaseRenewed 或 Error |
| LeaseRenewed | 宿主 → 节点 | — | — |
| Cancel | 宿主 → 节点（下行） | — | 节点以状态事件与 Result 确认 |
| Revoke | 宿主 → 节点（下行） | — | — |
| IntentDecision | 宿主 → 节点（下行） | — | 节点以 `intent.decision` 事件回执 |
| EventBatch | 节点 → 宿主 | 运行令牌 | BatchAck 或 Error |
| BatchAck | 宿主 → 节点 | — | — |
| ArtifactTicketRequest | 节点 → 宿主 | 运行令牌 | ArtifactTicket 或 Error |
| ArtifactTicket | 宿主 → 节点 | — | — |
| Result | 节点 → 宿主 | 运行令牌 | Error（失败时） |
| KeyRotate | 节点 → 宿主 | 设备令牌 + 旧私钥签名 | KeyRotated 或 Error |
| KeyRotated | 宿主 → 节点 | — | — |
| AssignmentAvailable | 宿主 → 节点（下行） | — | 节点收到后发起 Claim |
| DownlinkPoll | 长轮询应答 | — | — |
| Error | 宿主 → 节点 | — | 任一请求的失败应答 |

## 传输绑定

令牌只经 `Authorization: Bearer <token>` 请求头传递，不出现在 URL 查询串、消息体、事件载荷或日志中。唯一例外是 `PairingStatus` 下发设备令牌，以及 `Assignment`、`Registered.assignments` 下发运行令牌；节点收到后只保存在内存。

| 交换 | 通道 | 鉴权 |
|---|---|---|
| 配对提交与状态查询 | `POST /_bod/node/pairing`、`GET /_bod/node/pairing/{request_id}` | 配对码 |
| 注册 | `POST /_bod/node/register` | 设备令牌 |
| 领取 | `POST /_bod/node/claim` | 设备令牌 |
| 续租 | `POST /_bod/node/lease/renew` | 运行令牌 |
| 事件批次 | `POST /_bod/node/events` | 运行令牌 |
| 制品票申请 | `POST /_bod/node/artifacts/ticket` | 运行令牌 |
| 制品上传 | `ArtifactTicket.upload_url`，方法 `PUT` | `upload_credential`（请求头） |
| 结果 | `POST /_bod/node/result` | 运行令牌 |
| 上下文包取回 | `GET /_bod/node/context/{run_id}?attempt=&generation=`，返回 `application/octet-stream` 与 `Bod-Content-Digest` 头 | 运行令牌 |
| 公钥轮换 | `POST /_bod/node/keys/rotate` | 设备令牌 |
| 下行推送 | `GET /_bod/node/stream`（SSE）或 `GET /_bod/node/poll?cursor=`（长轮询） | 设备令牌 |

- 下行通道承载四种消息：`Cancel`、`Revoke`、`IntentDecision` 与 `AssignmentAvailable`（只作提示，节点收到后主动发起 Claim）。长轮询应答为 `DownlinkPoll`（`cursor` 加 `items`，每项含 `cursor` 与消息）；SSE 的 `event` 名为消息名、`data` 为消息 JSON、`id` 为游标。两种传输共用同一游标，切换时保留 `request_id` 与游标。
- 上下文包为 `bod-context/v1`：tar 包内含 `manifest.json` 与 `payload/`，可含 `repo.bundle`（对应 `workspace.base_revision`）。节点按 `Bod-Content-Digest` 核对 `context.digest`，不符或非本运行取回即拒绝启动；包不写入制品库。
- SSE 断连重连（进程未重启）先按持久记录与事件水位对账，确认未执行且仍获授权方可重试（NET07）。重连退避采用指数退避并加入抖动。
- 本表是节点实现所需的绑定。宿主实现这些路由时，必须登记在宿主路由表并经 OpenAPI 投影（ADR-0004 与 AGENTS.md 第 13、16 条）；路由表与本表的一致性由守卫比对，在宿主接入实现时补上（P6 2.12）。
- 首版接入点与宿主共部署在同一进程，使用独立监听地址；节点监听地址的 Host 策略与 TLS 需要先以 ADR 修订现行回环 Host 规则后再实现（P6 2.10）。

## 凭据规则

- **配对**：接入点地址只来自管理员写入的受信配置，不随配对码下发，也不能由命令行参数或环境变量改写。配对码经标准输入读取，不进入命令行参数、shell 历史或进程列表。`bod-node pair` 提交 `PairingRequest` 后进入等待，批准人在宿主端内核对节点公钥指纹并确认后，节点取得设备令牌；被拒绝或过期时节点停止，不自动重试。
- **设备令牌**：按配对记录长期有效，绑定已批准角色集；设备撤销或主体撤权后即时失效。
- **运行令牌**：随 Assignment 签发，绑定当次 Attempt 与代次，只进节点内存。`LeaseRenewed` 会重新签发运行令牌并延长租期，节点必须替换内存中的旧令牌；节点重启后由 `Registered.assignments` 重新签发；拿不到新令牌时停止该运行的动作并等待重新认领，不凭设备令牌续租。
- **上传凭据**：一次性，只经 `Authorization` 请求头发送；`upload_url` 本身不含凭据。票据与节点、运行、代次、文件名、大小和摘要绑定。
- fixtures 中的令牌一律是占位值。

## 序号、租约与代次

- `source_sequence` 的作用域是 `node_id`、`run_id`、`attempt`、`generation` 四元组，从 1 起连续。缺序只补传不跳序，宿主返回 `BOD_NODE_SEQUENCE_GAP` 与 `next_expected`。
- `request_id` 的幂等作用域是 `node_id` 与消息类型；同一作用域内同键异载荷拒绝。
- 校验顺序：鉴权 → 主版本与修订号 → 结构 → 签名 → 幂等 → 序号与代次。旧代次批次签名有效时返回 `BOD_NODE_GENERATION_STALE` 并以 `historical_through` 确认。
- 修订号 1 规定：一个节点进程同一时刻只持有一个在途 Assignment。因此 r1 节点的持久游标按运行维护一份即可。
- 修订号 2 新增可选并发能力：`Register.max_concurrent_runs`（1—64，缺省 4）与
  `Register.parallel_project_scope`（当前只允许 `same-project`）；`Registered` 回显宿主确认值。
  r2 节点可同时持有不超过该上限的 Assignment，每个运行独立工作区、运行令牌与四元组游标；
  达到上限时节点停止 Claim，释放后恢复。宿主派单不得超过节点声明值，也不得在未获隔离证明时
  跨项目并行。r1 节点不携带这两个字段，行为仍是单在途。
- 节点在租约到期前续租；`LeaseRenewed.expires_at` 是新的到期时间。租约过期后节点停止新动作，在途动作无法确认时记 Unknown；续租被拒后必须重新认领。
- 旧代次批次：宿主记入历史并在 `BatchAck.historical_through` 中确认，同时返回 `BOD_NODE_GENERATION_STALE`；这些事件不推进当前 Attempt，节点据此停止重发。
- 进程重启：校验本地日志与确认游标，重新注册，从 `Registered.assignments` 取回在途 Assignment 与新令牌，从最后确认的序号补传。旧代次结果只作历史证据。

## 决策点

1. 节点把权限请求、计划建议、工具调用与预算提示作为 `intent.*` 事件上报，payload 带 `action`（结构化内容）与 `summary`（供人阅读）。请求由信封的 `event_id` 标识，**节点上报时不携带 `intent_id`**。
2. 宿主受理后分配 `intent_id`，按当前授权纪元、修订与认领代次裁定，经下行通道发送 `IntentDecision`。`request_digest = sha256(bod-canonical-json-v1(action))`，带 `sha256:` 前缀、不加域分隔；向量见 `vectors/request-digest-vector.json`。
3. 节点只在 `request_digest` 与当前请求一致、`decision` 为 `allow` 且未超过 `allow_expires_at` 时放行，并发送 `intent.decision` 回执。摘要不一致的裁定不得套用。
4. 节点在 `Assignment.decision_timeout_ms` 内未收到裁定即按拒绝处理，并发送 `intent.decision` 回执：只带 `request_event_id`，不带 `intent_id`，`reason_code` 为 `denied_timeout_local`。之后到达的允许裁定不再生效；宿主两侧记录不一致时按待核实显示。
5. 重复上报同一请求（同一 `event_id`）返回已记录的裁定；同一 `event_id` 换了 `action` 按幂等冲突拒绝。
6. 裁定只依据结构化的 `action`；`summary` 与 Agent 输出按不可信内容处理，不参与自动裁定。
7. `action.type` 的可用集合：`permission_request` 用 file.write / file.delete / terminal.exec / network；`tool_call` 用 file.write / terminal.exec / network；`plan_proposal` 用 plan；`budget_notice` 用 budget。字段闭集见 `schema/event.schema.json` 的 `action`。
8. `Assignment.scope.allowed_paths` 是工作区相对路径前缀，区分大小写，按「相等或以 前缀 + / 开头」匹配，拒绝绝对路径、`..` 与真实路径逃逸工作区的符号链接；`allowed_actions` 为 file.write / file.delete / terminal.exec / network 的闭集。`terminal.exec` 只约束 cwd，不对 argv 做白名单。

## 取消与撤权

- `Cancel` 只表示请求已送达。节点依次发送状态 `Cancelling`、`Cancelled`，最终提交 `Result=Cancelled`。无法确认智能体已停止时提交 `Result=Unknown`，不得报成 Cancelled 或 Failed。
- `Revoke` 不带 `key_ids` 时撤销整个设备并关闭通道；带 `key_ids` 时只撤销列出的签名公钥，之后由这些公钥签名的批次按 `BOD_NODE_KEY_REVOKED` 拒绝。
- 撤权、租约过期或代次变化后，节点拒绝新的领取与新增受限动作；已产生的证据保留。

## 签名与摘要

规范化算法为 `bod-canonical-json-v1`（规则与测试向量见 `vectors/bod-canonical-json-v1.json`）：UTF-8 原样输出，只对 `"`、`\` 与 U+0000—U+001F 做最小编码；对象键按 UTF-8 字节序升序；只接受整数；拒绝重复键。因此事件 `payload` 中的数字必须是整数。

1. `payload_digest` = `SHA-256(payload 的规范 JSON 编码)`，形如 `sha256:<64 位十六进制>`。
2. 事件摘要 = `SHA-256(事件对象去掉 signature 字段后的规范 JSON 编码)`。
3. 事件签名 = `Ed25519(私钥, UTF8("bod-execution/v1 event\n") + 原始 32 字节事件摘要)`。
4. `batch_digest` = `SHA-256(batch_object 的规范 JSON 编码)`，`batch_object` 只含 `node_id`、`run_id`、`attempt`、`generation`、`key_id`、`from_sequence`、`to_sequence` 与 `event_digests`（按顺序列出批次内每个事件摘要，带 `sha256:` 前缀）。
5. 批次签名 = `Ed25519(私钥, UTF8("bod-execution/v1 batch\n") + 原始 32 字节 batch_digest)`。
6. 公钥与签名都是原始字节的标准 base64（带填充），分别带 `ed25519:` 前缀；公钥 32 字节，签名 64 字节。
7. `KeyRotate.proof` = `Ed25519(旧私钥, UTF8("bod-execution/v1 key-rotate\n") + 原始 32 字节 SHA-256(本消息去掉 proof 字段后的规范 JSON 编码))`。
8. 宿主必须同时校验事件签名与批次签名，并按四元组水位与 `event_id` 去重。**签名不防重放**：重放的是原始合法数据，验签必然通过，防重放依靠水位与去重。
9. 带真实密钥与签名的测试向量见 `vectors/signing-vector.json`，其中私钥只用于测试。宿主与节点都必须能用该向量独立验证自己的实现。

签名证明来源与完整性，不证明节点整机可信；节点沦陷时的闸门是宿主侧制品校验与验收路径。

## 状态机映射（权威枚举）

| 状态 | 进入条件 | 关联消息/事件 |
|---|---|---|
| Assigned | 收到 Assignment 或从 `Registered.assignments` 取回 | Assignment |
| WorkspaceReady | 工作区与 base revision 就绪，上下文包摘要核对通过 | node.state.changed |
| SessionUp | 智能体会话建立 | node.state.changed |
| Observing | 流式观察进行中 | agent.output / agent.session.update |
| Collecting | 收集制品与证据引用 | artifact.candidate |
| Cancelling | 收到 Cancel 或本地决定取消，正在请求智能体停止 | node.state.changed |
| Cancelled | 已取得智能体停止的独立证据 | node.state.changed |
| Result | 产出候选结果 | Result（Completed / Failed / Cancelled / Unknown） |

## 错误码

| 错误码 | 触发 | 节点侧动作 |
|---|---|---|
| BOD_NODE_PROTOCOL_INCOMPATIBLE | 主版本不在兼容矩阵 | 停止，提示升级 |
| BOD_NODE_REVISION_UNSUPPORTED | 修订号不在支持区间；拒绝应答同时返回 `contract_revision` 与 `min_supported_node_revision` | 节点据区间决定升级自己或等待宿主 |
| BOD_NODE_NOT_PAIRED | 设备未配对 | 执行配对 |
| BOD_NODE_PAIRING_REJECTED | 批准人拒绝配对 | 停止，联系批准人后重新配对 |
| BOD_NODE_PAIRING_EXPIRED | 配对码超时或次数耗尽 | 停止，申请新的配对码 |
| BOD_NODE_TOKEN_INVALID | 令牌缺失、无法解析或不属于该节点 | 停止，提示重新配对 |
| BOD_NODE_TOKEN_EXPIRED | 运行令牌过期后重放续租 | 不取得新租约与运行令牌；重新注册取回在途任务 |
| BOD_NODE_DEVICE_REVOKED | 设备已撤销 | 停止领取与续租，清除本地凭据 |
| BOD_NODE_KEY_REVOKED | 签名公钥已撤销 | 轮换密钥后重发 |
| BOD_NODE_LEASE_EXPIRED | 租约过期后继续动作 | 停止新动作，重新认领 |
| BOD_NODE_GENERATION_STALE | 旧代次事件 | 停止重发该批次 |
| BOD_NODE_SCOPE_MISMATCH | 领取声明集合之外的项目 | 停止领取该项目，报告负责人 |
| BOD_NODE_SIGNATURE_INVALID | 批次或事件验签失败 | 不自动重发，报告本机密钥状态 |
| BOD_NODE_SEQUENCE_GAP | source_sequence 缺序 | 从 `next_expected` 补传 |
| BOD_NODE_IDEMPOTENCY_CONFLICT | 同幂等键不同载荷 | 不重试，报告 |
| BOD_NODE_TICKET_EXPIRED | ArtifactTicket 过期使用 | 重新申请票据 |
| BOD_NODE_DIGEST_MISMATCH | 上传内容或上下文包与声明的摘要不符 | 丢弃内容，重新计算或重新申请 |
| BOD_NODE_PAYLOAD_TOO_LARGE | 超过大小上限 | 拆小批次；制品走制品通道 |
| BOD_NODE_OVERLOADED | 宿主过载或限流 | 按 `retry_after_ms` 退避重试 |
| BOD_NODE_AUTH_REJECTED | 注册被拒（如能力未验证、策略禁止） | 停止，报告负责人 |
| BOD_NODE_ASSIGNMENT_UNSUPPORTED | 节点无法支持所指派的适配器、隔离级别或会话策略 | 提交 Result=Failed 并附错误 |
| BOD_NODE_CONTEXT_UNAVAILABLE | 上下文包取不到、越权取回或不属于本运行 | 不启动智能体，提交 Result=Failed |
| BOD_NODE_AGENT_AUTH_REQUIRED | 智能体登录失效 | 不启动任务，提示登录持有人 |
| BOD_NODE_RESOURCE_EXHAUSTED | 本机磁盘或资源不足 | 停止领取新任务，保留证据 |

## 隔离级别与能力证据

- `isolation_level` 按强度排序：`none`(0) < `process`(1) < `os-account`(2) < `sandbox-light`(3) < `sandbox-heavy`(4)。任务的 `isolation_required` 取同一枚举，适配器级别不低于任务要求才可被调度；共享节点达不到要求时，任务调度到独立节点。
- `probed` 只是节点自测，不足以用于高隔离判定；修订号 1 的 MVP 不声明跨项目高隔离。修订号 2 允许同一项目内并行，但跨项目并行仍未放行；共享节点的高隔离任务留待宿主可独立证明的专用环境。
- `evidence_level`：`declared` 只是自报，`probed` 表示节点 probe 实测通过，`conformance` 表示有一致性报告。宿主不得把 `declared` 的能力用于调度。
- 适配器描述符的 `signature` 可选。宿主只信任其根密钥清单内的 `key_id`；清单外或缺失时按 `evidence_level=declared` 处理。

## 事件 kind

| kind | 说明 |
|---|---|
| node.state.changed | 节点状态变化（Assigned、WorkspaceReady、SessionUp、Observing、Collecting、Cancelling、Cancelled、Result） |
| agent.output | 智能体输出（stdout、stderr、status） |
| agent.session.update | 智能体会话更新 |
| intent.permission_request | 权限请求意图 |
| intent.plan_proposal | 计划建议意图 |
| intent.tool_call | 工具调用意图 |
| intent.budget_notice | 预算提示意图 |
| intent.decision | 节点对裁定的回执 |
| fs.write.request | ACP 协商的文件写入请求 |
| terminal.exec.request | ACP 协商的终端执行请求 |
| artifact.candidate | 候选制品登记 |
| memory.queried | 经验召回调用回执（宿主审计事件为 memory_queried） |
| lease.warning | 租约即将到期 |
| error | 节点侧错误 |

## 大小上限

| 对象 | 上限 |
|---|---|
| 单条 `agent.output` 的 `text` | 16384 字符，超出截断并保留摘要 |
| 单个 EventBatch 的事件数 | 256 |
| 单个 EventBatch 请求体 | 1 MiB |
| 单个制品 | 取 `ArtifactTicket.max_bytes`，超出一律拒绝；分片与断点不在修订号 1/2 |

## fixtures、负例与向量即验收依据

- `fixtures/*.json`：每条消息一个最小合法实例，必须通过对应 schema。`event.json` 与 `event-batch.json` 使用真实签名。
- `fixtures/negative/*.json`：负例。`expect.schema_valid` 为 `false` 的消息必须被 schema 拒绝；带 `expect.error` 的消息表示宿主必须返回该错误码。
- `vectors/signing-vector.json`：签名与摘要的真实测试向量。
- 宿主接入点与节点实现的契约测试必须覆盖以上全部文件。

主仓 `verify --stage P0` 的 `[contract]` 检查目前只核对文件存在、JSON 可解析、schema 的 `$id`、消息名与 fixture 标记字段；按 schema 校验 fixture 与负例由 P6 2.12 补上。

## 修订记录

### 修订号 1（2026-12-10）

v1 此前没有任何实现，本次直接在 v1 内补全为首个可实现版本：

- Assignment 增加 `run_id`、`context`、`scope`、`adapter_id` 与 `isolation_required`。
- 新增 PairingRequest、PairingStatus、Claim、ClaimEmpty、LeaseRenewed、IntentDecision、ArtifactTicketRequest、KeyRotate、KeyRotated 与 Error。
- 定义令牌载体：一律走 Authorization 请求头；`Registered.assignments` 解决重启后运行令牌丢失。
- ArtifactTicket 的上传凭据改为独立的 `upload_credential`，`upload_url` 不再携带凭据，并增加 `method`、`name`、`size`、`sha256` 与 `target.generation`。
- IntentDecision 成为宿主到节点的裁定消息；意图请求事件不再要求 `intent_id`，改为必填结构化的 `action`。
- 定义签名的规范化算法、签名原文、域分隔与编码，并提供真实测试向量。
- 引入 `contract_revision`，版本政策改为封闭 schema 加修订号。
- Result 增加 `Cancelled`，节点状态增加 `Cancelling` 与 `Cancelled`。
- 会话策略只保留 `per-attempt`；隔离级别定义强弱次序；描述符增加 `evidence_level`、`platform`、`digest` 与可选 `signature`。
- 错误码由 11 个扩充为 24 个；增加各类事件的 payload 约束、大小上限与负例 fixture。

### 评审收口（2026-12-10）

- 新增上下文包取回绑定与 `bod-context/v1` 格式；补 `AssignmentAvailable` 与 `DownlinkPoll`，定义 SSE 与长轮询信封。
- 本地超时回执改用 `request_event_id`，`intent_id` 仅宿主裁定后必填；新增 `denied_timeout_local`。
- `request_digest` 规则与向量；请求幂等作用域与校验顺序。
- `LeaseRenewed` 重新签发运行令牌；END-T2 的令牌注入改为重放续租。
- 意图 `action` 与 `scope` 改为闭集；上下文与上传摘要不符统一返回 `BOD_NODE_DIGEST_MISMATCH`；制品超限一律拒绝。
- 修订号拒绝返回支持区间；高隔离与共享节点的边界写明。

### 修订号 2（2026-12-11）

- `Register` 新增可选字段 `max_concurrent_runs`（1—64，缺省 4）与 `parallel_project_scope`
  （枚举当前只有 `same-project`）。`Registered` 新增对应回显字段；r1 宿主不返回它们。
- r2 节点可并行持有多个 Assignment；`source_sequence` 仍按 `(node_id, run_id, attempt, generation)`
  四元组各自连续，运行令牌与工作区按运行隔离。宿主不得派单超过节点确认上限。
- 达到上限时节点停止发起 Claim，对 `AssignmentAvailable` 不发起新认领；释放后恢复。
- 首版仍不允许跨项目并行；未声明 `parallel_project_scope` 的 r2 请求按 `same-project` 处理。
- r1 节点与 r2 宿主兼容：宿主最低支持修订号仍为 1；r2 字段只在节点声明修订号 2 时返回。
