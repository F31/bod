# bod-execution/v1 — 节点控制面契约产物（契约修订号 2）

本目录是 bod-execution/v1 节点控制面契约的**机器可读权威产物**，也是该协议唯一的线网定义。

## 权威关系

- 架构规格 §4.13（`docs/bod智能体协作与可验证交付技术架构规格-v1.6.5.md`）是**设计说明**：解释消息语义、通道分工与版本政策。
- 本目录的 `schema/`、`fixtures/`、`vectors/` 与 `compatibility.md` 是**验收依据**：宿主接入点与执行节点（如 bod-node）的实现一致性以 schema 校验、fixtures 通过和签名向量验签为准。
- 执行端项目钉住 `protocol_version` 与 `contract_revision` 消费本目录，不反向演化，不手写第二份消息定义（ADR-0015）。
- 主仓 `bod-core::execution` 与 `remote_delegation` 中的同名 `bod-execution/v1` 标识是宿主内部与本地适配器的值级模型，不是线网定义；两者之间的字段映射表见架构规格 §4.13，宿主接入实现时必须按映射转换，不得把内部模型直接序列化上线网。
- 节点内部 spool 信封可以在 wire 信封外追加存储字段另包一层，但不得改动 wire 字段语义。

## 目录

```text
schema/
  control-plane.schema.json     # 22 条消息：PairingRequest/Status、Register/Registered（r2 含并发能力字段）、Claim/ClaimEmpty、
                                # Assignment、LeaseRenew/LeaseRenewed、Cancel、Revoke、IntentDecision、AssignmentAvailable、DownlinkPoll、
                                # EventBatch/BatchAck、ArtifactTicketRequest/ArtifactTicket、Result、
                                # KeyRotate/KeyRotated、Error
  event.schema.json             # 事件信封（wire 格式，schema 标记 bod-execution/event/v1）
  artifact-manifest.schema.json # 候选制品清单（in-toto Statement 外壳 + 最小字段集）
fixtures/                       # 每条消息一个最小合法实例，双方实现必须能解析
  negative/                     # 负例：结构不合法或宿主必须返回指定错误码
vectors/
  signing-vector.json           # 真实密钥与签名的测试向量（密钥仅用于测试）
  request-digest-vector.json    # 意图请求摘要的测试向量
  bod-canonical-json-v1.json    # 规范 JSON 算法的测试向量
examples/flow.md                # 一次完整会话的消息序列示例
compatibility.md                # 版本政策、消息集、传输绑定、凭据、签名、状态映射、错误码
```

## 变更纪律

1. 删除字段、改变字段语义或类型属于不兼容变更，必须升主版本（v2），旧版本目录保留。
2. v1 内任何结构变更（新增可选字段、消息、事件 kind 或错误码）必须升 `contract_revision`，并同步修改 schema、fixtures、`compatibility.md` 的修订记录。
3. 改任何 schema 必须同步更新对应 fixture 与负例。
4. 凭据（配对码、设备令牌、运行令牌、上传凭据）只出现在协议字段或请求头中，不得写入事件载荷、日志，也不得在 fixtures 中使用真实值。
5. 本目录当前已定稿但尚未提交到仓库；提交后才算发布。主仓 `verify --stage P0` 的 `[contract]` 检查目前只核对文件存在、可解析、`$id`、消息名与 fixture 标记字段，按 schema 校验 fixture 与负例由 P6 2.12 补上。
