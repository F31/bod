# Spec Delta: remote-execution

## Purpose

定义远程节点与 webhook 的委派、签名、游标、分区与恢复边界，使外部执行不破坏宿主的唯一写权和 Unknown 对账纪律。

## ADDED Requirements

### Requirement: 委派契约

节点与 webhook SHALL 共用启动请求结构，并携带项目、目标设备、交接包版本与摘要、执行级 grant、预算预留、策略版本；管理动作另附 Appointment 与 authority_epoch。参数摘要 SHALL 随 invocation 持久化，同 ID 异参拒绝。

#### Scenario: 篡改委派参数
- **WHEN** 节点用同一 invocation 但改动工作区或预算参数重送委派
- **THEN** 宿主拒绝并保留原记录，不创建新执行

### Requirement: 机器可读控制面契约

宿主 SHALL 维护带版本的机器可读节点控制面契约（bod-execution/v1 的 schema、正例与负例 fixtures、签名向量与 compatibility），该契约 MUST 是此协议唯一的线网定义；执行节点 MUST 钉住主版本与契约修订号消费，不手写第二份消息定义；宿主内部的执行与委派模型 MUST NOT 直接作为线网消息发送。主版本不兼容或修订号不在宿主支持区间时节点 MUST 拒绝启动，不猜兼容。契约产物是节点实现验收依据，散文只作设计说明。

#### Scenario: 契约版本不兼容
- **WHEN** 节点以不兼容的协议版本注册
- **THEN** 宿主拒绝并返回稳定错误码 `BOD_NODE_PROTOCOL_INCOMPATIBLE`，不建立受管会话

#### Scenario: 契约 fixtures 验收
- **WHEN** 节点实现完成契约适配
- **THEN** 全部正例 fixtures 通过 schema 校验，负例（过期令牌、非法签名、缺序批次、同键异参、越集合领取等）返回契约 `compatibility.md` 的稳定错误码，签名向量验签通过

#### Scenario: 契约修订号不在支持区间
- **WHEN** 节点声明宿主不支持的契约修订号
- **THEN** 宿主返回 `BOD_NODE_REVISION_UNSUPPORTED`，不建立受管会话

### Requirement: 隔离级别与调度

节点与适配器 SHALL 声明实际支持的 `isolation_level`（强弱次序以机器可读契约为准）；宿主 MUST NOT 把高隔离任务调度到声明不足的节点，也 MUST NOT 把证据等级仅为声明的能力用于调度。共享节点 MUST 提供工作区、会话、凭据与缓存四类隔离证据，串行执行不能替代隔离证明。ACP client capability 的 fs/terminal 闸门只覆盖经 ACP 协商的调用，未经过 ACP 的行为可观察但不保证拦截，不得据此宣称完整沙箱。

#### Scenario: 高隔离任务调度到隔离不足节点
- **WHEN** 一个要求独立 OS 账户的任务被调度到只声明 `process` 隔离的节点
- **THEN** 宿主拒绝该调度或改派适格节点，不依赖 ACP 闸门兜底

### Requirement: 节点凭据生命周期

节点 SHALL 经限时、限次的配对码配对，并在配对时登记节点公钥；节点公钥 MUST 可轮换、可撤销，撤销后该 key 签名的批次一律拒绝。运行令牌 MUST 按单次认领签发、绑定当次 Attempt，且只进节点内存，不得写入 Agent 工作区、日志、事件载荷或持久文件。适配器描述符签名的信任根 SHALL 为宿主发布的根密钥清单。接入点地址 MUST 只来自管理员写入的受信配置。公钥轮换 MUST 由节点用旧私钥签名发起；按公钥撤销后，该公钥签名的批次 MUST 一律拒绝。

#### Scenario: 运行令牌回显与重放
- **WHEN** 节点把运行令牌写入日志或事件载荷，或以过期令牌重放认领
- **THEN** 回显被值级脱敏拦截，重放返回 `BOD_NODE_TOKEN_EXPIRED`，不取得新认领

#### Scenario: 公钥轮换后旧公钥重放
- **WHEN** 节点完成公钥轮换后，再用已撤销的旧公钥签名提交批次
- **THEN** 宿主按 `BOD_NODE_KEY_REVOKED` 拒绝该批次，不入账

### Requirement: 签名事件批次与游标

事件批次 SHALL 包含节点标识、密钥标识、运行标识、尝试、代次、起止 source_sequence、批次摘要与签名，签名 MUST 按契约规定的规范化算法与域分隔计算；宿主 MUST 同时校验事件签名与批次签名，按节点、运行、尝试、代次与序号去重（签名本身不防重放），缺序请求补传，持久化后确认连续游标。重送合法批次 MUST 只入账一次。

#### Scenario: 篡改批次后重送
- **WHEN** 一个被篡改的批次被拒绝后重送原合法批次
- **THEN** 宿主拒绝篡改内容，合法批次只入账一次，验收仍需独立证据（RM07）

#### Scenario: 旧代次批次补传
- **WHEN** 节点补传一个属于旧代次的合法批次
- **THEN** 宿主把它记入历史并确认收到，返回 `BOD_NODE_GENERATION_STALE`，不推进当前代次，节点停止重发

### Requirement: 失联与旧节点恢复

失联时 SHALL 暂停新的受管外部动作并持久化未上传事件，显示连接未知；恢复时 MUST 先核对授权 epoch、租约、尝试、游标与外部动作记录。旧节点迟到完成保留签名证据，过期 token MUST NOT 修改宿主受管状态；最终项目只有一份被接受的交付。

#### Scenario: 租约过期后新尝试完成
- **WHEN** 租约过期后建立新 Attempt 并完成，旧节点随后提交完成
- **THEN** 旧报告保留在旧 Attempt 历史，权威结果与预算按实际用量对账，无重复验收（RM03）

### Requirement: 外部动作对账

外部写入已发送但结果未知时 SHALL 按稳定业务动作 ID 查询目标；可查询目标只补记一次，不可查询目标显示待核实且无第二次盲写。目标不能查账或隔离旧写入时 MUST 阻塞冲突动作并列出核实责任人。

#### Scenario: 外部动作已生效但节点掉线
- **WHEN** 目标系统已生效而节点掉线、租约过期
- **THEN** 宿主按业务键补记一次或不显示待核实，不重复写（RM02）

### Requirement: 设备授权与撤权

配对与在线只说明设备可识别、链路可用；设备能力与用户项目权限 MUST 取交集。新增远程业务通道默认关闭，启用须声明命令与作用域；关闭后 MUST 终止控制会话并拒绝排队中未生效命令，已发外部操作按对账处理。

#### Scenario: 离线期间关闭交办权
- **WHEN** 设备具有交办权但离线期间该权被关闭
- **THEN** 重连后排队的交办命令不生效、停止命令被拒，获准查看继续（SB05）

### Requirement: 传输与信箱边界

HTTP/SSE SHALL 为基线，列表只收授权内摘要，详情按会话订阅；慢订阅者超限释放缓冲并按最后持久游标补拉，游标过期读带基准序列快照。中继只检验信箱投递授权，业务决定仍由宿主裁决；信箱满额或消息过期 MUST 明确反馈且至多一次有效业务决定。

#### Scenario: 切网与游标过期
- **WHEN** 慢订阅、切网与游标过期同时发生
- **THEN** 释放队列、从快照基准补齐，控制命令显示真实回执而非成功假象（RM06）

### Requirement: 执行端决策点裁定

节点上报意图时 MUST NOT 自行分配意图标识；宿主 MUST 分配意图标识与幂等键，只依据请求中的结构化动作裁定，并经下行消息回传裁定。节点 MUST 只对请求摘要一致的当前请求执行允许裁定；在裁定时限内未收到裁定 MUST 按拒绝处理并产生可观察事件。

#### Scenario: 决策点超时未裁定
- **WHEN** 宿主在裁定时限内没有给出裁定
- **THEN** 节点按拒绝处理并发送带超时原因的回执事件，之后到达的允许裁定不再生效

#### Scenario: 裁定被套用到其他请求
- **WHEN** 节点把某个允许裁定用于摘要不一致的另一个请求
- **THEN** 该裁定不生效，请求按未获批准处理

### Requirement: 节点令牌载体

节点令牌 MUST 只经 Authorization 请求头传递（宿主下发设备令牌与运行令牌的消息除外），不得出现在 URL 查询串、事件载荷或日志中；运行令牌 MUST 只保存在节点内存，节点重启后由宿主重新签发。

#### Scenario: 令牌出现在事件或地址中
- **WHEN** 节点把令牌写入事件载荷，或把它放进上传地址的查询串
- **THEN** 宿主拒绝该消息或该上传，节点日志与事件中不出现令牌原文

### Requirement: 上下文包取回

宿主 SHALL 以运行令牌鉴权的限域下载提供 `bod-context/v1` 上下文包（`GET /_bod/node/context/{run_id}`，响应带内容摘要头）；节点 MUST 核对摘要，取不到、越权或不属于本运行时不得启动智能体。上下文包 MUST NOT 进入制品库。

#### Scenario: 上下文摘要不符
- **WHEN** 节点取回的上下文包摘要与 Assignment 声明不一致
- **THEN** 宿主与节点都不接受该包，节点提交失败且不启动智能体

### Requirement: 下行通道与游标

下行 SHALL 提供 SSE 与长轮询两种传输，共用同一游标；长轮询应答为 `DownlinkPoll`（`cursor` 加 `items`），SSE 的 event 名为消息名、data 为消息 JSON、id 为游标。下行承载 `Cancel`、`Revoke`、`IntentDecision` 与 `AssignmentAvailable`，其中 `AssignmentAvailable` 只作领取提示，不携带任务内容。

#### Scenario: 切换传输
- **WHEN** 节点从 SSE 切换到长轮询并携带最后确认游标
- **THEN** 宿主不重复下发已确认消息，未确认消息按游标补齐

### Requirement: 运行令牌续签与请求幂等

运行令牌 MUST 绑定当次 Attempt 与代次，只进节点内存；续租时宿主 MUST 重新签发运行令牌并延长租期，节点重启后由 `Registered.assignments` 重签。`request_id` 的幂等作用域 MUST 为节点与消息类型；同一作用域内同键异载荷拒绝。宿主 MUST 按“鉴权、版本、结构、签名、幂等、序号与代次”的顺序校验。

#### Scenario: 过期运行令牌重放续租
- **WHEN** 节点用过期运行令牌重放续租
- **THEN** 宿主拒绝且不签发新租约或运行令牌

### Requirement: 意图动作与授权范围闭集

意图的 `action` MUST 使用契约闭集（文件写入/删除、终端执行、网络、预算、计划），按类型约束必填字段；`summary` MUST NOT 参与裁定。`Assignment.scope.allowed_paths` 为工作区相对路径前缀，节点 MUST 拒绝绝对路径、含 `..` 的路径与真实路径逃逸工作区的符号链接；`allowed_actions` MUST 为闭集。`terminal.exec` 只约束 cwd，不对 argv 做白名单。

#### Scenario: 动作越出范围
- **WHEN** 意图或 ACP 调用的动作越出 `scope` 或类型闭集
- **THEN** 节点拒绝并上报，宿主不因 `summary` 文本放行

### Requirement: 制品上传与摘要

制品 MUST 一票一文件，票据绑定节点、运行、代次、文件名、大小与摘要；上传凭据只经请求头。超过 `max_bytes` MUST 拒绝；上传内容摘要不符 MUST 返回稳定错误码且不入库。

#### Scenario: 上传摘要不符
- **WHEN** 上传内容与票据摘要不一致
- **THEN** 宿主拒绝入库并返回摘要不符错误，节点不重试同一票据

### Requirement: 内部模型与线网映射

宿主 MUST 按架构 §4.13 的映射表把内部执行与委派模型转换为线网消息；MUST NOT 把内部模型直接序列化上线网。守卫 SHALL 在该误用时失败。

#### Scenario: 内部模型直连
- **WHEN** 宿主实现把内部 `EventBatch` 或执行状态直接作为线网消息发送
- **THEN** 守卫失败，该实现不得进入出口证据
