# ADR-0015 执行节点：独立项目、契约归属与依赖边界

- 状态：`accepted`（2026-12-10 项目负责人确认；与契约产物一同提交后生效）
- 日期：2026-12-10
- 决策者：项目负责人
- 关联：ADR-0011（控制面唯一写者）、ADR-0013（同步传输栈）、ADR-0004（契约单源投影）；
  规范 v1.6.5 END04/END05/NET02/END-T2；架构 v1.6.5 §4.7/§4.10/§4.13；P6 2.8/2.9/2.10–2.16；
  《bod-node 技术方案》v0.5

## 场景

v1.6.5 引入了「宿主 + 执行节点」的部署模型：节点在 Agent 机器上主动出站连接统一接入点，
领取任务、启动本机智能体、回传签名事件与候选制品。这一模型需要回答四个主仓之前没有
记录的问题：

1. 节点是独立项目还是主仓的一个 crate？
2. 节点控制面协议（bod-execution/v1）的权威定义在哪里，节点能不能自行扩展？
3. 节点会引入哪些新依赖，是否触碰 ADR-0001/0013 的 Tokio/Axum 禁令？
4. 节点算不算 ADR-0011 说的「第二业务写者」？

不记录这四项，实现时就会出现「文档说支持、实现没有入口」或「节点悄悄变成第二个宿主」。

## 决策

1. **独立项目、单独发布。**
   `bod-node` 是独立仓库与独立发布单元，只依赖宿主发布的契约包，不依赖 `bod-app`、
   `rusqlite` 或宿主 store；它不得成为第二个业务宿主，也不得承载工作台 UI。
   首版一个二进制 crate，出现第二个真实适配器或需要独立发布适配器时才拆 crate。

2. **契约归属宿主，机器可读产物是验收依据。**
   `docs/contracts/bod-execution-v1/`（契约修订号 1：`schema/` + `fixtures/` + `vectors/` +
   `compatibility.md`）是 bod-execution/v1 唯一的线网定义；架构 §4.13 等散文只是设计说明，
   schema、fixtures 与向量是节点实现的验收依据；节点钉版本消费、不反向演化，
   **禁止手写第二份消息定义**。契约修订号 1 已包含上下文包取回、下行信封
   （`DownlinkPoll`）、决策动作 `action` 闭集与 `request_digest` 规则；节点只消费契约，
   不自带消息定义。主仓 `bod-core::execution` 与 `remote_delegation`、
   `remote_partition` 中的同名模型是宿主内部与本地适配器的值级模型，不是线网定义；
   宿主接入实现时必须按架构 §4.13 的映射表转换，并由 P6 2.16 加守卫，防止内部模型直接上线网。
   `cargo run -p xtask -- verify --stage P0` 的 `[contract]` 检查守住主仓侧产物的存在性、
   可解析与 fixture↔消息对应关系；节点仓的契约测试必须解析全部 fixtures 并覆盖负例。

3. **依赖准入在节点仓落地，主仓只登记边界。**
   节点首版不引入 Tokio/Axum；HTTP 使用同步客户端（ureq + rustls），SSE 自建有界解析器。
   ACP SDK（`agent-client-protocol`）接入时钉稳定版并锁 `Cargo.lock`，仅启用会话所需的
   feature：启动子进程需要 `process` feature，`stdio` 只是传输，两者都不引入 Tokio。
   若需要异步，仅允许 `async-io`/`futures`，并按复杂度准入
   记录理由、版本与撤销条件。接入后必须实跑 `cargo tree -e normal` 证明无 tokio，
   结果写入节点仓 ADR。新增一级依赖（ureq、rustls、ed25519 等）同样按 §2.4 记录并锁版本。

4. **节点不是第二业务写者。**
   节点只保存本地 spool、工作区与制品候选，经控制面回传事件与制品引用；不打开业务库、
   不创建 Attempt/Accept、不做预算与验收判定。业务状态仍只由宿主经单一 UnitOfWork 写入
   （ADR-0011）；执行端反馈不能写 Attempt/Accept 状态。节点上任何「必须直接写业务库」
   的需求，应先改产品边界，不据此放宽 ADR-0011。

5. **fs/terminal 闸门只覆盖 ACP 协商调用，不是沙箱。**
   适配器实现的 fs/terminal 闸门仅对经 ACP client capability 协商的调用生效；
   未经过 ACP 的 Agent 行为可观察但不保证拦截。高隔离任务由节点声明的
    `isolation_level` 与宿主调度保证，不得依赖 ACP 闸门；适配器描述符必须声明实际隔离级别。

## 代价

- 节点须独立维护一份契约实现：消息编解码、`bod-canonical-json-v1` 规范化与 Ed25519 签名
  都要在节点仓再实现一次，并与主仓的 fixtures、负例和签名向量保持一致；两侧实现可能漂移，
  只能靠同一组向量检出。
- 宿主须新增接入点、配对、公钥登记与密钥名册、运行令牌签发、下行通道与制品票等实现；
  这些路由要登记进路由表并经 OpenAPI 投影。节点监听地址的 Host 策略与 TLS 还须先以 ADR
  修订现行回环 Host 规则（P6 2.10）。
- 主仓内部模型到线网消息多一层转换：宿主接入实现须按架构 §4.13 的映射表逐项转换，
  由守卫（P6 2.16）拦住内部模型直接上线网；映射表里尚未规定的取值对应须在实现时补定。
- 契约是封闭 schema：v1 内任何结构变更（哪怕只加一个可选字段）都要双方同步升
  `contract_revision`。节点必须钉住确切修订号，宿主须维护支持区间，演进比「向后兼容即可」
  的开放协议慢。
- 契约产物目前只定稿、未提交；在提交并补上按 schema 校验（P6 2.12）之前，主仓守卫只能
  证明文件存在、可解析及标记字段对应，不能证明 fixtures 合法。
- 同步传输栈下节点须自建有界 SSE 解析器，并自行处理重连退避与对账，没有现成的异步运行时
  设施可用。
- 上下文包取回与下行信封（长轮询/SSE 共用游标）增加了宿主侧路由与节点侧客户端的实现；
  两侧都要处理摘要核对、游标与传输切换。

## 否决的方案

| 方案 | 否决理由 |
|---|---|
| 把 bod-node 做成主仓 crate | 引入 Agent 运行时与平台进程管理依赖，污染主仓依赖图与发布边界；节点需要独立发布节奏 |
| 由节点文档自行定义 wire 协议 | 与 D11/契约单源冲突；宿主与节点各写一份必然漂移，且无法用 fixtures 机械验收 |
| 首版引入 Tokio 以换取 ACP SDK 兼容 | 违反 ADR-0001/0013 的撤销条件；条件 A/B 未成立，同步 I/O 已能满足首版控制面 |
| 让节点直接写业务库以简化回传 | 第二写者，破坏 ADR-0011 的事务边界与审计归属 |

## 撤销条件（可机械判断）

1. **ACP 异步不可行**：若 ACP SDK 在不引入 Tokio 的前提下无法完成 stdio 会话，且
   `async-io`/`futures` 方案实测不可行 → 另立 ADR 重评 D8；不得直接引入 Tokio 了事。
2. **契约出现第二消费方**：若 bod-execution/v1 的 schema 被宿主之外的第二个独立实现
   冻结消费并需要跨进程发布节奏 → 把 `docs/contracts/bod-execution-v1/` 升级为独立
   发布包（与 bod-memory 的拆分触发条件同构）。
3. **节点需求与单写边界冲突**：若验收要求节点直接写业务库才能成立 → 先改产品边界，
   本 ADR 不因此放宽 ADR-0011。
4. **ADR-0001/0013 的条件 A 或 B 成立**：节点侧同步传输栈随之重评，与本 ADR 的
   依赖准入一并处理。

## 代码体现

- `docs/contracts/bod-execution-v1/`：契约产物（契约修订号 1；schema + fixtures + vectors +
  compatibility），已定稿、待提交；含 24 个正例、9 个负例与 `signing-vector.json`、
  `request-digest-vector.json` 两类向量。
- `xtask/src/contract_check.rs`：`[contract]` 一致性守卫，接入 `verify --stage P0`；
  目前只核对存在性、可解析、`$id`、消息名与 fixture 标记字段；按 schema 校验 fixture、
  负例与签名向量由 P6 2.12 补上。
- `crates/bod-app/src/drill.rs` 的 `p6-double-host`：宿主 + 节点双机演练读数，
  含 `node_version` 与 `contract_version`。
- `crates/bod-core/src/execution.rs`、`crates/bod-app/src/remote_delegation.rs`、
  `crates/bod-app/src/remote_partition.rs`：宿主内部值级模型，不是线网定义；
  映射表见架构 v1.6.5 §4.13。
- `openspec/changes/p6-open-extension/tasks.md`：P6 2.9（契约产物）已勾选；
  宿主接入实现、传输绑定守卫与映射守卫由 P6 2.10–2.16 跟踪。
- `openspec/changes/p6-open-extension/specs/remote-execution/spec.md`：机器可读契约、
  隔离级别与凭据生命周期的需求与场景。
- 《bod-node 技术方案》v0.5（独立仓 `bod-node/docs/`）：节点侧实现方案。
