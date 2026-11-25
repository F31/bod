# Design: P8 双入口交付

## Context

动机见 `proposal.md`。约束来自三处，任何设计都不能绕过：

- V2.9.8 §11：两条入口共同使用覆盖投影，同一组有效证据应得出同一结论；路径在 OpenAPI 冻结时定稿。
- §5 单写事务：关联来源、目标与回执意图在**现有 Company 单写事务**内提交，不新建第二个写入者。
- 仓库现状：`bod-app::coverage_receipt::judge_coverage(&CoverageInput) -> CoverageVerdict` 已是纯函数，
  结论可复用；但它是当前 15 个零引用模块之一，只被漂移检查「提到」，没有真实调用方。

## Goals / Non-Goals

- 目标：外部导入能独立成立（无内部 Run/Attempt/审批），且与内部研发路径给出同一覆盖结论。
- 目标：重复导入不产生重复回执、不覆盖已登记的外部来源；跨项目同名 PR、跨客户同名环境分别解析。
- 目标：草稿保存与发送彻底分离；证据或授权变化后旧草稿不能发出。
- 非目标：模型调用、渠道 SDK 抽象、多租户权限模型（P5）、远程节点（P6）。

## Decisions

### D1 覆盖判定只做一次，两条入口共用

`judge_coverage` 作为**唯一**判定入口，两条入口都先把各自的原始事实规范化成 `CoverageInput`：

| 入口 | 规范化时补齐 | 不许做的事 |
|---|---|---|
| 内部研发 | 从 WorkPackage/Attempt/Accept 取证据 | 不得因为「有内部运行」就提高证据等级 |
| 外部导入 | 从来源修订、制品摘要、人工补证取证据 | 不得因为「没有内部运行」就降级或跳过核对 |

「同一结论」的判定方式：同一组 `CoverageInput` 字段值 → 同一 `CoverageVerdict`。
这条可以用纯函数直接测（I-72），不需要两边端到端跑完才敢说成立。

**2026-11-23 落地（4.1/4.2）**：归一层是 `delivery_coverage`。两条入口的原始事实
分别装进 `ExternalImportFacts` / `InternalDevelopmentFacts`，再归一到同一个
`CoverageEvidence`；入口标记、内部锚点、工作包关联都不进 `CoverageInput`。
「证据等级」在本域等价于已覆盖结论的 `CoverageSource`（观察到的部署 / 授权人工安装），
未覆盖时没有等级；它不与能力协商的 `EvidenceLevel` 换算。
I-72 已在 `verification/gates.yaml` 转 implemented，绑定跨入口用例。
判定链由 `evaluate_from_facts` 承载，生产读路径 `project_target` 委托给它；
`reach --check` 抓到过「新模块只注册、无生产调用者」，因此接线不放宽基线。
仍未做：两条入口各自端到端跑一遍的集成证据；以及内部研发侧的部署/开关/人群
独立事实来源（规格未定义，见 `docs/reports/v299-spec-review-and-plan.md` §11.1）。

### D2 来源身份是五元组，不是 URL

身份 = Company + Project + 连接实例 + 来源对象类型 + 提供方稳定对象 ID。
只有 URL 或纯文本时**进候选**，由负责人确认后才成为身份。
代价：导入路径比「存个链接」麻烦得多；收益：跨项目同名 PR 不会互相覆盖。

两条去重语义分开：幂等键管「同一次命令重放」，来源身份管「不同命令导入同一对象」。
把两者合成一个键，会出现「重放被当成新导入」或「不同对象被当成重放」。

### D3 跟踪项不依赖内部 Attempt 外键

跟踪项必须能独立成立。实施前先盘查真实 schema/DAO/查询/UI 是否强制内部外键：

- 若允许独立成立 → 复用已有关系；
- 若受限 → 按 §33.7 做增量迁移或显式关联表，并用**真实旧库**验证：旧运行仍可追溯、
  外部记录可无运行、重复导入无重复回执。

禁止路径：为了满足外键而创建假 Attempt。那是在权威记录里写假数据，比缺功能严重。

### D4 草稿保存与外发是两条路径

草稿只写「目标 / 收件范围 / 证据修订 / 引用 / 缺口 / 文本修订」，保存动作**不产生任何出站副作用**。
发送要在两个生效点各查一次：命令受理时、出站工作者真正发时。两次之间证据或授权变化 →
旧草稿进待重审并提示差异，不允许「已入队就照发」。

发送结果与渠道送达分开记录：提交成功只表示意图已登记；回包丢失先对账，保持发送状态未知，
不推断为失败也不重发。

### D5 端点先冻结再实现

§11 的 6 个操作先带 `contract` 进路由表并重生成 `verification/openapi.json`，
路径冻结后才写 handler。理由：路径改名对客户端的破坏远大于实现顺序调整；
而冻结的成本是一条命令（ADR-0004 的黄金比对）。

冻结时定下的两点（实施后补记）：

- **产品接口单独一张表**（`delivery_api::routes`，前缀 `/api/v1`），不并入控制面
  `ROUTES`。分发层按前缀分流。理由是鉴权语义不同：控制面凭据是本机会话密钥，
  §11 要按 §34.12 的主体与目标判定；混在一张表里，文档会把两者写成同一种鉴权。
- **`x-bod-status`**：每条操作声明 `served` 或 `planned`（`Contract.status`，无默认值）。
  计划中操作一律 `planned` + 声明 501，handler 只有 `not_implemented` 一个；
  测试断言「planned 必须声明 501、served 不得声明 501」，实现落地时必须改状态。

当前鉴权只到会话级（`Auth::Bearer(BOD_API_DENIED)`），§34.12 未实现——
这一点写在每条路由的 `note` 里，也写进文档的 operation description。

### D6 更正是独立对象，不是对原答复的改写

已外发的答复不可修改，只能被追加更正。三条理由，都影响实现形态：

- **追加式**：原答复、原证据引用、原时点确认各自保留原值；更正对象引用它们而不覆盖。
- **覆盖范围由系统判定**：`complete` 只有在系统能枚举「已知下游」时才成立；枚举不出就是
  `partial`。这一点交给调用方声明等于让最想说「已全部通知」的人来决定这件事。
- **不提供删除**：能删的更正就不是追加式记录。要撤销更正的更正，仍然只能再追加一条。

**回滚自动追加更正（2026-11-23）**：规格要求「渠道受理后到达回滚事件时必须追加更正」，
落在 `record_delivery_observation` 的同事务里（`append_rollback_correction`），三条判据：

- **只对可能已出站的答复追加**：outbox 处于 `dispatched` / `confirmed` / `unknown` 才算
  「渠道可能已受理」；`prepared` 说明还没出站，出站前重验会先挡在待重审（D5 的双点重验），
  这时追加更正等于替一次没发生的送达写更正。
- **去重靠派生 ID，不靠幂等键**：自动路径没有调用方给的键，`cor-` ID 由
  （公司、跟踪项、原意图、操作、原因、目标）派生，同一条答复第二次回滚落到同一行；
  也不写 `delivery_command_receipts`——回执回答「这把键执行过没有」，假键会让重放语义
  凭空多出一个入口。
- **原因不含观察 ID**：原因参与 ID 派生，嵌观察 ID 会让每次回滚都生成一条新更正，
  把「同一条答复被撤回多次」写成事实；触发它的观察由审计的 `correlation_id` 指出。

### D7 观察委任是独立对象，且「陈旧」是状态不是措辞

主动持续观察必须有独立委任（目标、期限、频率、预算、允许动作、停止条件），
与执行指派分开记录。两条实现约束：

- **入口处拒绝，而不是运行中停止**：无委任时在启动点就不建观察；先跑起来再停，
  会先产生一份没有授权的证据，撤都撤不掉。
- **「陈旧 / 未知」必须是可判定的状态**：视图要能区分「结论现在成立」与「结论曾经成立」，
  否则前端只能拿旧结论填，而填了以后没有人能看出它是旧的。

## Risks / Trade-offs

| 风险 | 处理 |
|---|---|
| 旧库强制内部外键，迁移面比预期大 | 先盘点再动；必要时拆成两个切片（读路径先通、写路径后迁） |
| `coverage_receipt` 是零引用模块，接线时才发现设计与真实数据不匹配 | 首切片就用真实数据喂 `judge_coverage`，不先写「演示用」聚合 |
| 渠道无幂等能力时重复发送 | 标待核实 + 人工对账，不假装有 exactly-once |
| 6 个端点一次进表，开放文档的组件命名成为约束 | 组件名用聚合名（`DeliveryTracking`/`DeliveryDraft`），不用端点名 |

## Migration Plan

### 2.1 盘点结果（只读，2026-11-21；不改代码）

盘查范围：15 个迁移（50 张表）、`store.rs` 的 171 个查询函数、`apps/*` 全部前端源码。
结论先说：**没有任何外键指向 `attempts`/`runs`**，所以 D3 不需要靠迁移来「解绑」；
真正的阻断点只有一处——接受记录表把内部工作包修订写成了 `NOT NULL`。

| 检查项 | 实测 | 对 D3 的影响 |
|---|---|---|
| 外键约束 | 全库仅 1 条：`wake_receipts` → `work_queue(company_id, queue_key)`；**无一条指向 `attempts`/`runs`** | 跟踪项可独立成立，无需放宽或删除约束 |
| 强制内部身份的列 | `attempts.run_uid`、`invocations.run_id/attempt_id/binding_id/fencing_token`、`handoff_snapshots.source_attempt_id`、`takeover_intents.from_attempt_id` 均 `NOT NULL` | 这四张表只能装内部运行；外部导入不得借用（借了就得编 ID） |
| 接受记录 | `acceptances.work_package_revision` / `input_baseline` / `artifact_revision` 均 `NOT NULL`；`work_package_states` 主键为 `(issue_uid, revision_id)` | **阻断点**：外部交付没有内部工作包，写入必须编一个 WPR——正是 D3 禁止的路径。因此外部回执不复用 `acceptances`，另表承载 |
| 制品 | `artifacts.project_id NOT NULL`，无 attempt 列；`artifact_revisions.produced_by` 是自由文本 | 可复用：外部制品按项目归属登记，`produced_by` 记来源 |
| 验证记录 | `verification_records.revision_id NOT NULL`，指向制品修订 | 可复用：外部证据挂在制品修订上 |
| 查询/JOIN | `list_project_invocations`、`list_run_invocation_states` 经 `JOIN runs ON … JOIN issues` 过滤；`list_project_acceptances` 经 `JOIN artifacts` 取项目 | 前两条只对内部运行成立，外部跟踪项不得复用；后者不依赖 Attempt |
| 计数 | `count_attempts` 只数 `attempts` 表 | 外部记录本就不该进 `attempts`，现有计数语义天然正确，无需改 |
| UI | `apps/workbench` 只有 `connection.ts` / `main.ts` / `connection.test.ts`，无 attempt/run/acceptance 引用；`apps/desktop` 无相关查询 | 没有 UI 在强制「必须来自内部运行」 |
| 发送意图 | `outbox_deliveries.status` 已含 `unknown`，主键 `(event_or_command_id, destination_id)`，以 `queue_key` 关联 `work_queue`（该表无外键） | 可复用登记发送意图；`work_queue` 是通用持久队列，不是内部运行，建一条队列不算造假 |

**结论**：走「增量迁移 + 显式关联表」，不新增外键、不改既有列。
新增迁移只放跟踪项/来源身份/目标关联/草稿四类表，内部引用列全部可空；
制品与证据复用 005 的三张表；发送意图复用 002 的 `outbox_deliveries`。
旧运行可追溯性不受影响：既有表和查询一行未改，回归靠现有 1280+ 用例兜住。

### 步骤

1. ~~盘点（只读）~~：见上（2.1）。
2. 路径冻结：6 个端点进路由表 + 重生成 `verification/openapi.json`（2.2）。
3. 读路径：跟踪项与覆盖结论（可查询、不写入）。
4. 写路径：导入、关联、补证入现有 Company 单写事务；落点为新增表，不复用 `acceptances`。
5. 草稿与发送：保存 → 重审 → 发送（复用 `outbox_deliveries`）→ 对账。

每步独立可回滚；第 2 步之后路径不能再改，实现顺序可以改。

### 3.1 落地时定下的五点

1. **库里不存覆盖结论**。表里只有事实（观察、开关、人群、验收条件），结论在读取时由
   `judge_coverage` 算出。存一份结论就一定会与事实漂移，而漂移后没人知道该信哪个。
2. **制品摘要取「最近一条带摘要的观察」**，不只认部署观察：离线安装回执引用的是同一个包，
   只认部署会让离线安装永久停在待核实——那不是更严格，是把合法交付判死。
3. **不做摘要冲突判定**。「同一版本出现两个摘要」是冲突，「新版本部署」也会换摘要；
   两者要靠来源身份与版本区分（3.2 / 3.5）。当前按时间取最新，并在报告里登记这个缺口，
   不假装已经处理。
4. **读路径先进 CLI（`bod tracking`），不先开 GET**。GET 的契约承诺「按调用者授权目标过滤
   对客户不可见的目标」，而 §34.12 的主体判定未实现；现在开放等于把不该给的客户给出去。
   CLI 是同一台机器上的操作者视图，不涉及跨主体过滤。
5. **新表之间用复合外键**（公司 + 跟踪项 + 目标），只约束本迁移新建的表。2.1 的
   「不新增外键」指的是不得为外部记录新增指向内部运行的外键；表内归属一致性用数据库拦，
   比只在应用层约定强。

### 3.2 落地时定下的六点

1. **迁移脚本必须天然幂等，所以观察与来源修订用关联表**。`SqliteStore::open` 每次打开都会
   重放全部迁移脚本（不是只跑未应用的），16 个既有脚本靠 `CREATE TABLE/INDEX/TRIGGER IF NOT EXISTS`
   保证重放安全。`ALTER TABLE ADD COLUMN` 没有 `IF NOT EXISTS`，给 016 的观察表加列会让
   第二次打开直接报 duplicate column。加列不是不能做，但要先改迁移机制，而机制一改，
   16 个脚本的「重放安全」假设全要重新论证——不划算。`delivery_observation_sources`
   顺带保证了「一条观察最多一条来源修订」。
2. **内容指纹不含观察时间**。指纹 = `(version, digest)`，所以重复上报同一事件命中同一行；
   含时间的话，每次上报都是新指纹，「同一重复事件只确认一次」就不成立。反过来，
   **同一标签两个摘要**指纹不同，两条修订都留着——这正是 §11「可变标签」要求的「不覆盖前一次观察」。
3. **「有稳定 ID 却没给对象类型」报错，不降级成候选**。降级看起来宽容，实际是让漏传字段
   静默停在待确认里，而且不报错。只有「根本没有稳定 ID」和「ID 字段里填的是 URL」才进候选。
4. **对象类型不做白名单，但强制 kebab-case**。连接器种类会持续增加，白名单会让新增连接器
   必须先改代码；但 `PullRequest` 与 `pull-request` 若都能落库，同一对象会变成两个身份。
5. **候选确认自带 `SAVEPOINT`**。它是一次动作两个写入（登记身份 + 改候选状态），
   若「身份写进去、状态没改」却返回失败，调用方很容易照样提交，于是同一 URL 留下两条待办。
   函数自己保证原子性，不依赖调用方记得回滚。
6. **主键仍由调用方给**（与 3.1 一致），ID 生成留给 3.5 的导入路径。理由同 3.1：
   测试要能确定地引用同一行；生成策略与幂等键是否复用同一个 ID，属导入语义。

### 3.3 落地时定下的五点

1. **键的作用域是 `(company, key)`，不含命令**。常见做法是按端点分作用域，那样「一个键用在
   两条命令上」会各建一条回执、各自重放，客户端拿到两个都「正确」的答案。这不是宽容，是替它
   猜意图：同一个键发两条不同命令本身就是缺陷，应当报出来。回执里存命令域，换命令报
   `IDEMPOTENCY_KEY_REUSED_FOR_OTHER_COMMAND`，与「换载荷」分成两档错误——合成一档的话，
   调用方会去改载荷，改完还是冲突。
2. **载荷指纹由内容派生，不含幂等键**。含了键，换键就等于换载荷，「同键异载荷」永远撞不上，
   本模块要拦的事正好被放过去。派生方式：字段按 `BTreeMap` 排序 → `serde_json` 编码 →
   sha256（`Digest::of_bytes`）。不做 trim：`"p1 "` 与 `"p1"` 是两个载荷，静默合并就是把
   一个打错的请求当成另一个的重放。
3. **回执与业务写入同事务**，且整段包在 `SAVEPOINT` 里。先写回执再干活，失败后重试会撞上
   自己伪造的冲突；先干活再写回执却不回滚，重试会重放出一个从未发生的成功。用例
   `failed_import_does_not_poison_the_key` 专门钉这条：缺对象类型失败后，同键重试必须仍是首次执行。
4. **重放返回首次执行的结果，不是今天的状态**。回执存 `result_detail`（首次响应的规范 JSON）：
   跟踪项可能已关闭、来源可能已补了修订，按现状重算会让「重放」变成第二个不同的答案。
   `created_*` 描述首次执行建了什么，`replayed=true` 说明本次没写入——两者不矛盾。
5. **对象去重落在关系表，而不是再加一层身份唯一性**。`delivery_tracking_sources` 主键
   `(company, source_id)`：一个来源身份只承载一条跟踪关系。重复导入返回它（`created_tracking=false`），
   换一条跟踪项挂则报 `SOURCE_ALREADY_LINKED`。不「改挂」：改挂是悄悄挪走一条已经承诺出去的交付。
   若将来要同一个 PR 支撑两个交付承诺，该改的是关系模型（多对多 + 显式意图），不是放宽唯一性——
   放宽之后「返回已有关系」就没有唯一对象可返回。

### 3.4 落地时定下的六点

1. **目标不加新表**。`delivery_targets`（016）的身份唯一索引
   `(company_id, tracking_id, customer_id, environment, deployment_unit)` 本身就是去重键：
   追加目标 = 按身份找，找不到才插入。再加一张「目标关联表」会让「这个客户交付到哪」
   有两个来源，一旦不一致就要两份记录各说一套。
2. **内部工作包单独成表**。`delivery_tracking` 上的 `issue_uid` / `run_uid` / `attempt_id`
   是三根单值列，表达不了「先后补入两个工作包修订」。工作包修订是一串事实，不是跟踪项的属性，
   所以 `delivery_tracking_work_packages` 以 `(company, tracking, revision)` 为主键。
   关联**不原地改写**（trigger 拒绝 UPDATE）：把已挂的修订改成另一个，等于伪造「谁在什么时候
   挂的哪一版」；挂错了应当删掉重挂。
3. **纯重复不推进版本**。关系和目标都已存在时 `appended=false`、`resource_version` 不动。
   若照样 +1，两个客户端会互相把对方的 `expected_version` 判过期，重试变成必冲突——
   「重试不重复建项」就成了空话。只有真的新增（新关系或新目标）才 +1。
   顺带一条：**重放返回首次执行后的版本**，不按今天的版本重算。客户端拿旧版本继续追加会得到
   409 而不是静默覆盖，失败在安全的一侧。
4. **期望版本不一致就什么都不写**。不做事后合并：那次写入是照着另一个状态做的决定，
   合并进去等于替调用方改主意。冲突里带当前版本，客户端不必再读一次。
5. **关系 ID 与目标 ID 由身份派生，不落库**。关系的身份就是（公司, 种类, 跟踪项, 引用），
   目标的是（公司, 跟踪项, 客户, 环境, 单元）。派生而不是字符串拼接：四段里的分隔符
   无法伪造出同一个 ID（分段先按长度前缀编码再求 sha256）。派生还让重试天然落到同一行。
6. **目标身份不 trim，但 `None` 与 `Some("")` 是同一个目标**。前者是因为 `"prod "` 与 `"prod"`
   是两条客户记录，静默合并等于把两条压成一条；后者是同一个事实的两种写法——存储层用空串
   表示「整个环境」（SQLite 唯一索引里 NULL 互不相等），入口不该留两种写法。

另有一条与视图对齐的硬约束：**已关闭的跟踪项不再接受关联**。`allowed_actions` 在关闭时
本来就不给 `link-source`，写入口若还放行，视图与事实就分家了。

**共享来源不合并客户记录**在模型里的答案是**一条跟踪项 + 多个目标**，不是多条跟踪项
（018 的主键决定一个来源身份只承载一条跟踪关系）。所以「不合并」必须落在目标这一层：
客户 A 的部署观察不得改变客户 B 的结论，也不得出现在它的证据里；用例
`shared_source_keeps_each_customer_record_separate` 钉的是这一条。

### 3.5 落地时定下的五点（审计接线）

1. **审计的动作词表与授权的动作词表分开**。`audit_events.action` 一直复用
   `authorization::StageAction`，而阶段动作每个变体都必须能回答「需要什么凭据」
   （`StageRequirement`）。导入与追加关联不属于任何阶段，硬塞进去只有两个结果：
   给它们编一个假的阶段要求，或者这些写入永远进不了审计。所以新增 `AuditAction`
   作为独立闭集，`From<StageAction>` 是唯一方向的映射——审计知道阶段动作，
   阶段判定不知道审计动作。这也正是 ADR-0007「不扩 `StageAction`」的直接后果。
2. **两个构造入口各挡错的那一类动作**。`AuditEvent::from_stage` 只产出阶段动作，
   `AuditEvent::for_write` 只产出业务写入，互相喂错返回
   `AuditRejection::ActionKindMismatch`。合并成一个构造函数的话，库里
   「准入被拒」与「写入成功」会长得一样，`decision=denied` 那条链就失去意义。
3. **`correlation_id` 由命令携带，不拿幂等键顶替**。第一版实现直接用幂等键当关联 ID，
   用例 `import_rolls_back_when_the_audit_row_is_refused` 当场撞出问题：测试用了键名
   `k-secret`，而脱敏闸门的 `SECRET_MARKERS` 含 `secret`，于是整条导入被判成
   「审计含凭据」而失败——键名决定成败，且失败点离病因很远。关联 ID 属于入口层
   （HTTP 请求 ID / CLI 会话 ID），与键的取值无关。
4. **审计与业务写入同事务，且只记真发生的事**。审计行写在同一个 `SAVEPOINT` 里，
   审计写不进去就整条回滚（四张表一起归零）；重放命中回执时**不写**审计，
   `appended=false` 的幂等空操作也**不写**——审计要回答「谁改了什么」，
   多记一条就等于凭空多出一次改动。
5. **拒绝留痕在事务之外，顺序不能反**（2026-11-23 补）。第 4 点的代价是：拒绝会让整条
   回滚，`denied` 行跟着消失——「谁在什么时候被拒绝、因为什么」反而查不到，而 §8
   恰恰要求能查。所以拒绝走另一条路：`AuditEvent::for_rejection` 构造恒为 `denied`
   的事件（稳定码进 `basis`，如 `append-link:LINK_VERSION_CONFLICT`；人可读原因进
   `reason`），`SqliteStore::record_write_rejection` 自己开一段短事务写入。
   **「事务之外」不是靠自觉**：`UnitOfWork` 持有 `&mut Connection`，它活着时拿不到
   `&self`，顺序被借用检查器强制。三条边界各有理由：没有稳定码的故障（IO/SQL/pragma）
   不记 `denied`，那是故障不是拒绝；`allowed` 事件拒收，放行审计必须与业务行同事务，
   事后补写等于为可能没发生的事实作证；留痕失败只加一句告警、不换掉原错误，
   因为拒绝已经发生，改报别的错会误导调用方。
   代价写在明处：一次「证据失效被阻断」会留两行——`block-send`（allowed，记状态变更
   发生了）与 `send-draft`（denied，记这次请求被拒）。不合并：合并会让拒绝率统计失真。

### 3.6 已落地：工作量确实在接线（ADR-0007）

`authorization` 里 `filter_records` / `access_record` / `check_subscription` 早已写好；
当时的缺口是生产零调用、`StageFacts` 只在测试里构造、没有函数把 grants / members /
customer_bindings 从库里读出来。所以 3.6 的工作量在**装配端口**与 `Principal` 传参，
不在重写判定；先做 GET 是关键——写端点先上、过滤后补，等于把「没有过滤」发布成「已过滤」。
B1–B5 现已全部落地，下面是保留下来供复盘的四条装配取舍。

**B1/B2/B6**：`020_stage_facts.sql` 补了四张表（项目成员 / 客户绑定 /
发布操作人 / 撤权修订），`store::facts::StageFactsPort` 负责按主体装配六组事实。
四个决定值得留在设计里：

1. **成员分两层**。`members`(001) 是 Company 级身份，`project_members` 才是「在项目里有立场」。
   把 `project_id` 塞进 `members` 会让「同一个人换项目」变成两行同 uid 的冲突。
2. **一个主体只绑定一个客户**（主键决定）。`customer_of` 只返回一个答案，一对多会让判定
   依赖行序；需要多客户视角时用不同主体——客户是交付目标维度，不是数据所有权边界。
3. **撤权修订单独登记**，不从 `grants.active = 0` 反推：`grants.revision` 是授予时的修订，
   停用不 bump，反推会偏旧，而 `check_subscription` 用 `since < revoked_at` 决定重同步，
   偏旧等于漏一次重同步。写入者现为 `UnitOfWork::revoke_authorization`（主体级）；
   公司级撤权（principal 为空）读侧能处理但仍无写入者，刻意不凭空实现危险操作。
4. **`assignments` 不建表**，从 `issues` 的 owner 三列派生。再建一张表就是第二份会漂移的
   真相，而且没有写入者。

**B3/B4/B5 均已落地**：主体由宿主启动时取本机 OS 账户（`local_principal_id`），
无请求级自报；装配失败映射为 503 `BOD_FACTS_UNAVAILABLE`，不降级为空事实；
GET 路由转 `served` 并有三档拒绝码。`delivery_read_e2e` 用真子进程 + 真 TCP 证明
装配真的接在 `serve` 启动路径上（不带自报头 200、别人的跟踪项 404、
加自报头仍 404、未装配库 401、显式缺失库启动失败且不建库）。
**仍未做**：ADR-0007 签署、公司级撤权写入者、`Work` 需求撤权后仍凭指派放行
（语义变更待产品决定）、写端点转 served。

## 支持范围与已知限制（7.6.3）

这张表回答「**今天这一版**支持什么」，不回答「以后会支持什么」。每一行都必须可机械核对
（有测试或命令输出）；写「支持」而没有证据的项不应出现在这里。

| # | 维度 | 当前实装 | 已知限制（不得省略） | 证据 |
|---|---|---|---|---|
| 1 | 部署边界 | 单宿主、单机、回环监听；非回环地址被 `deployment_boundary` 拒绝 | 远程节点与多宿主高可用不支持（无选主、无一致性后端）；**宿主独占写锁与 running epoch 都未实现**——「单写者」靠约定不靠机制，两个 CLI 进程同时写不会被拒（WAL 只保证不损坏，不保证不打架）。不得把单机锁说成分布式 leader election，也不得声称「已防双开」 | `authorization::deployment_boundary` 单测；宿主锁：全仓搜索 `running_epoch` / `write_lock` 只命中事务级与清单字段 |
| 2 | 主体来源 | 宿主启动时按本机账户名（`USERNAME`/`USER`/`LOGNAME`）定一次，逐字使用。**部署前提：同一台机器上每人使用自己的 OS 账户**（ADR-0007 第 6 条，2026-11-23 确认） | 违反该前提（多人共用同一 OS 账户）时，审计归属会记到该账户上，无法区分张三与李四——这是**部署前提被违反**，不是待实现功能。没有切换主体的入口（刻意如此）。不得写成「支持多用户」 | `host_handshake::local_principal_id`；`delivery_read_e2e` 第 3 条（自报头无效） |
| 3 | 业务库挂载 | `serve --db` 以只读连接 + `query_only` 挂载既有库；缺省只在 `$BOD_HOME/bod.db` 已存在时挂载 | 不建库、**不迁移**：库比代码旧时装配端口报 503（`BOD_FACTS_UNAVAILABLE`），不静默升级；WAL 有未提交帧且缺 `-shm` 时挂载失败（报错，不降级读主文件） | `store_core::readonly_mount_reads_existing_db_and_refuses_to_write_or_create`；`delivery_read_e2e` 第 4/5 条 |
| 4 | 交付域 | 读路径 `GET /api/v1/delivery-tracking/{id}` served（四阶段判定 + 目标粒度过滤）；写入按 ADR-0009 **只走 CLI**，五条写命令 `bod tracking import` / `bod tracking link` / `bod tracking observe` / `bod tracking draft` / `bod tracking send`（另带出站重验 `send-check` 与对账 `send-reconcile`）已落地（2026-11-23） | `POST` 五条保持 `planned`（不是未完成，是决定）；`allowed_actions` 只在「该调用面有入口 + 需求已登记 + 当事人满足需求」四关都过时才列——CLI 面登记 `link-source`、`draft`、`send` 三条入口；`send` 要求 `Release`，但读视图暂不把它列入候选（视图不带草稿可见性），HTTP 面仍为空（观察登记没有契约动作码，不进这个值域）；前四条写命令的写入侧仍**不判项目成员资格**（`project_members` 没有生产写入者，加闸门会让所有写入都失败）；`send` 是唯一真判授权的动作，按 `Release` 判发布操作人，名单空时 fail-closed。没有渠道账号登记表，所以「账号」只核对稳定渠道引用，不核对凭据有效性；跟踪项与 `customer_bindings` / `project_members` / `release_operators` 仍**没有生产写入者**（跟踪项现在只由 `import` 建），客户协作者（`ByTarget`）只能在测试里构造 | `delivery_api::action_rules` 七条用例；`delivery_tracking_cli` 的写入口用例（导入：重放、同键异载荷、`--as` 拒绝；关联追加：推进版本、过期版本拒绝并给出当前版本、重放返回首次版本、引用二选一、按身份补目标；观察：不推进版本、必填业务时间、时间不可读即拒、连接器无来源修订即拒、未挂目标即拒并给 `link` 命令、恰好一个目标、人工补证空备注即拒、同键重放不重复写时间线；草稿：不外发、证据修订由事实派生、无模型规则摘要、内容去重与 revision +1、拒绝路径；发送：受理只登记意图、送达恒 unknown、重放不建第二个意图、Release 闸门、受理前/入队后两条阻断路径、对账不重发；更正：只追加不改写、覆盖恒 partial；委任：无委任拒绝、到期/撤权拒绝、stale/unknown 投影；七场景各一条；拒绝留痕：版本冲突回滚后 `denied` 行仍在）；`INSERT INTO customer_bindings` 仍只出现在测试里 |
| 5 | 平台 | Windows（全量实测）+ WSL Linux（同机全量实测） | 不是发布级矩阵：协议版本 × 客户端 × 执行器组合未登记；双机/跨网络未验证（P6 2.8） | 两平台 `cargo test` 记录 |
| 6 | 模型调用 | 不接任何模型客户端；草稿＝规则摘要 + 人工编辑 | 未做外部模型投影（ADR-008 的 B2 档）；未验本地模型时延与常驻内存 | `adr/0008-model-invocation-boundary.md` |

第 2 行与第 4 行是这一版最容易误导人的两处：前者会让「谁做的」记错人，后者会让
「客户协作者按目标过滤」看起来已支持而实际配置不出来。两者都不设默认开关来掩盖。

第 1 行里那句「未实现」是最容易被跳过的一句：`serve` 挂的是只读连接，所以控制面本身
不是写者；但**两个 CLI 进程之间没有任何锁**。ADR-0009 选定 B（写入只走 CLI）之后这个缺口
更该说清楚——B 缩小了写者面，没有消除并发写。

## Open Questions

- 渠道适配的第一条真实通道选哪个（决定「送达」是否有幂等键）。
- 人工补证的证据等级如何与连接器映射冲突时并列展示（§11 要求保留两者并进待核实）。
- **`acceptance` 已接入判定（2026-11-24 收口）**：`CoverageInput` 新增 `acceptance_known`，
  `judge_coverage` 把它排在第一项——没有验收条件就停在待核实，原因写明缺验收条件。
  此前列注释（「空串表示尚未提供，覆盖结论必然停在待核实」）与实现不一致：判定根本不看这一列，
  通过关联追加的目标没有验收条件却可能被判 `covered`。
  现在两者对齐，`missing_acceptance_keeps_both_entries_pending` 同时钉住两条入口。
  **仍未做**：意图侧不绑定验收条件——目标表没有更新路径（`delivery_targets` 只有 INSERT），
  验收条件一旦写入不可改，也就没有「受理后验收条件变了」这条失效路径。
  等目标获得合法修订路径（改错、补全）时再补 `acceptance` 快照绑定，否则写出的是一条无法触发的守卫。
- **意图绑定目标是表还是一对一列（2026-11-24 已定，含一次自我更正）**：先按
  `ADD COLUMN target_id/project_id` 写，冒烟用例立刻报 `duplicate column name: target_id`
  ——`SqliteStore::open` 每次打开都重放全部迁移脚本，`ALTER TABLE ADD COLUMN` 不幂等。
  这条判据 017 早已写下（`017_delivery_sources.sql` 第 142—145 行：「加列还得靠改迁移机制」），
  我漏读了它。**改成一对一绑定表** `delivery_send_intent_bindings`（`026`），与 017 的
  「观察挂来源修订」同构。三条随之变好：
  1. 「目标属于同一公司同一跟踪项」由**复合外键**保证，不再是触发器那种可被
     `PRAGMA recursive_triggers` 或批量导入绕过的软约束——原计划里的风险 R11 不再成立；
  2. 空目标由 CHECK 拒绝，`send_intent_id` 主键保证一条意图只有一条绑定；
  3. 「没有绑定」变成**真实可达**的状态（旧库恢复、手工改行），出站前给它独立拒绝码
     `SEND_TARGET_UNBOUND`，不必再造一条永远打不响的分支。
  代价如实记下：绑定与意图在同一事务里两次写入，两者不是同一行；因此存在「意图在、绑定缺」
  的组合，由出站前重验阻断，不靠「反正应用层会写」假定它不存在。
  **对账不看目标绑定**（有意的）：`send-reconcile` 登记的是渠道侧结果——「回包丢了」或
  「确认没进渠道」——这两件事与「当初发给哪个客户目标」无关；把绑定检查塞进对账会让
  「查证渠道到底收没收」被一个不相关的缺陷挡住。目标绑定只拦**外发**。
- **验收证如何与目标对齐（2026-11-24 已定：选对齐规则，不新造绑定）**：
  `acceptances.target_environment` 是环境标识，`delivery_targets.environment` 明确
  「客户侧命名，不要求全局唯一」，两者之间没有外键也没有绑定表。三条候选里：
  ① 给 `acceptances` 加 `target_id`——**不可行**（迁移重放 + `ALTER` 不幂等，`026` 已复现；
  重建表被 `migration-check` 禁 `DROP` 挡住）；② 新起验收—目标绑定表——**现在不做**，
  绑定需要「谁有权把验收挂到目标上」，那是 MP04 的目的地授权（p10 Q1—Q3 未批），
  先造表会把没有授权来源的关系写进库；③ **采用**：项目对齐沿用
  `list_project_acceptances` 的既有 JOIN，环境对齐用文本比对，
  同项目同环境只有一个目标时才可唯一恢复，多个目标时报 `ambiguous` 并列候选。
  **由此得到的硬结论**：验收证不满足 §15 的「可唯一恢复」，正式分发不得拿它当目标绑定。
  缺口写进 7.1 映射表，不因为「投影能显示了」就说成已绑定。
- **三证投影为何不并进 `GET /api/v1/delivery-tracking/{id}`（2026-11-24 定）**：那条响应体
  在 2.2 已冻结，加字段等于改契约；且该契约承诺「按调用者授权目标过滤」，§34.12 未落。
  三证的第一读者是本机操作者（`bod tracking evidence`），与 `bod tracking --id` 同源。
  投影**不输出覆盖结论**：覆盖只有一个判定入口（I-72），读模型再算一遍就是第二份会漂移的
  结论；`all_found` 只表示「三组记录都在」，文本里也明说不等于可分发、不等于已覆盖。
- **更正对象与观察委任落在哪个迁移（2026-11-23 已定）**：另起
  `024_delivery_corrections.sql` 与 `025_observation_delegations.sql`。
  不并进 016/017 的理由：迁移脚本每次打开都会重放，往已发布的脚本里追加表会让
  「一个迁移一件事」的登记失去意义，也让旧库与新库执行路径不同；
  编号不与切片顺序严格对应的问题在 021 被 p9 占用时已经存在，024/025 只是延续既有事实，
  不新增一类不一致。两类对象继续放在 `delivery-draft` / `delivery-tracking` 两个 delta 里：
  它们是那两条 requirement 的实现对象，另开 capability 会产生两份会漂移的规格。
- **委任闸门的范围（2026-11-23 实现时定）**：只有显式带 `--delegation` 的观察才过委任闸门。
  一次性补证没有委任也必须能写，否则「补录」这条唯一入口会被永久堵死；规格里的
  「主动持续观察」指的就是有委任的那一类。被撤权主体走既有 `revoke_authorization`：
  它停用成员/绑定/发布操作人，读路径另外在装配事实后显式拒绝，发送沿用 Release 闸门。
  不为委任单独造第三套授权判定。
- **冻结契约的两处新增取值（2026-11-23）**：`CoverageVerdictCode` 增加 `stale` / `unknown`。
  规格 7.3 要求「不以上一次结论充当当前结论」，只在旁边加标记挡不住只看 verdict 的客户端，
  所以必须替换 verdict 本身。这是被规格要求驱动的契约扩展，不是 Decline 的 2.2 冻结被悄悄绕过；
  两个新值不带证据引用，历史证据仍在 `evidence` 数组里。

### D8 归档前置四问与需求级落点表（2026-11-25 核）

本轮先把 4 项未勾全部处置（`adr/0010`）：3.5 / 4.3 / 7.2.2 收窄并勾选、7.7.4 登记并勾选，
tasks 由此 **70 勾 / 0 未勾**。下面做归档前四问。口径与 P9 D28、P11 D10 相同。

#### 一、需求名零重名 —— 通过

17 条需求名（`delivery-tracking` 9 + `delivery-draft` 8）逐个
`grep -rl "### Requirement: .*<名>" openspec/specs/ openspec/changes/`，**只命中本 delta**。
两个 capability 名在 `openspec/specs/` 下均不存在（现有 16 个）。
`coverage-receipt` 是 P4 已有能力，本 Change 只**复用** `judge_coverage` 不改写它的需求
（proposal「Modified Capabilities: 无」），因此归档后是第 **17**、**18** 个 capability。

#### 二、`referenced == 91` 不动

`BINDING_SOURCES` 是显式列表且止于 `p7-tasks`（`verification_registry.rs:57—108`），
P8 不在其中；`openspec archive` 只移目录、同步 spec，不改 `.rs`。
所以归档动作本身改不了 91，本轮不新增、不改断言、不加注释。
若将来人工把 P8 加入绑定来源，`referenced` 会随其 proposal/tasks 里的字面量变化——
那是另一次人工决定，不是归档的副作用。

#### 三、支持矩阵开 §16

0 Supported / 17 Unverified / 0 Planned。不给任何一条 `Supported`，理由与前几段同源但更具体：
P8 的证据全部是仓库内用例与库层约束，**没有一条来自真实客户交付**——
没有真实连接器、没有真实渠道、没有外部客户回执。`Planned` 也不设：
17 条都已实现到可断言的程度，把「实现存在但无真实输入」记成 `Planned` 会把两件事混掉。

#### 四、需求级落点表（17 条）

核对方式：`sed -n` 读两份 delta → 每条需求列出 MUST 子句 → 在
`crates/bod-app/src/{delivery_*,coverage_receipt}.rs`、`store/tests/{delivery,observation,correction}.rs`、
`crates/bod/tests/delivery_tracking_cli.rs` 里按 `#[test]` 取 `fn` 名 → 逐个 `grep -rn "fn <名>"` 确认存在。
**边界（必须说清）**：本表证明「每条需求有落点且落点用名字可查」，
**不证明每条断言都断到字段深度**。场景级字段深度本轮只对 4.3 / 7.2.2 两条重做过
（它们这轮改过正文），其余依赖既有用例 + 6.3 的 7 条 `acceptance_sb0*` 端到端。

| # | 能力 / 需求 | 主要 MUST 落点（真实用例名） | 判定 |
|---|---|---|---|
| 1 | tracking / 跟踪项可无内部运行独立成立 | `tracking_item_stands_without_internal_run`、`import_creates_a_tracked_source_and_replays_on_retry` | 有落点 |
| 2 | tracking / 来源身份由五元组确定 | `sources_list_shows_identity_and_revision_count`、`import_with_a_different_payload_under_the_same_key_is_refused`、`target_identity_key` | 有落点 |
| 3 | tracking / 命令重放与对象重复的语义分开 | `replaying_the_same_key_returns_the_first_result`、`the_same_key_with_a_different_payload_is_refused` | 有落点 |
| 4 | tracking / 两条入口共用覆盖投影 | `delivery_view_derives_coverage_and_writes_nothing`、`acceptance_sb04_same_evidence_same_verdict_with_and_without_internal_anchor` | 有落点 |
| 5 | tracking / 未提供验收条件时不得给出覆盖结论 | `a_target_without_acceptance_criteria_is_never_covered`、`missing_acceptance_keeps_both_entries_pending`、`deployment_without_digest_is_not_covered` | 有落点；**子句缺口**：意图侧不绑定验收条件（目标表无修订路径），见 Open Questions |
| 6 | tracking / 只读副本接入不获得执行与通知权限 | `readonly_mount_reads_existing_db_and_refuses_to_write_or_create`；只读视图 `allowed_actions` 为空（`delivery_tracking_cli.rs:167`） | **本轮改口径后**有落点（`adr/0010` 第二节）；第三方只读凭据不在内 |
| 7 | tracking / 关联与补证在现有单写事务内提交 | `conflicting_digests_on_one_revision_stop_at_pending_verification`、`observation_rolls_back_with_the_company_write_that_failed_after_it`、`import_rolls_back_when_the_audit_row_is_refused`、`a_rejected_link_still_leaves_a_denial_audit` | 有落点；「写命令判成员资格」已移出（`adr/0010` 第一节） |
| 8 | tracking / 主动持续观察须有独立委任 | `delegation_gates_a_continuous_observation_on_the_real_cli`、`expired_delegation_shows_stale_and_refuses_new_observations`、`revoked_delegation_shows_unknown_on_the_cli` | 有落点，三个场景一一对位 |
| 9 | tracking / 三证并列且不可互推 | `latest_verification_record_decides`、`tracking_detail_renders_coverage_with_evidence`、`waived_verification_is_not_passed` | 有落点 |
| 10 | draft / 草稿保存不触发外发 | `draft_saves_without_outbound_and_uses_the_current_evidence_revision` | 有落点（`outbox` 行数前后为 0） |
| 11 | draft / 无模型时结论不变 | `draft_without_text_uses_the_rule_summary`、`verdict_does_not_depend_on_any_drafter`、`acceptance_sb07_rule_summary_without_model_and_legacy_links_stay_readable` | 有落点 |
| 12 | draft / 发送在两个生效点各重验一次 | `send_check_blocks_after_a_post_enqueue_rollback`、`a_blocked_check_is_not_the_same_code_as_a_stale_intent`、`acceptance_sb05_rollback_blocks_both_points_and_corrects_only_a` | 有落点 |
| 13 | draft / 发送意图自行绑定目标 | `a_missing_target_binding_is_not_the_same_as_a_mismatched_target`、`a_target_mismatch_is_not_reported_as_a_channel_problem` | 有落点 |
| 14 | draft / 更正以独立对象追加，不覆盖原答复 | `withdrawal_appends_a_correction_and_preserves_the_original_answer`、`correction_object_refuses_update_and_delete`、`coverage_is_never_declared_by_the_caller`、`withdrawal_reopens_the_verdict_without_rewriting_the_original_decision_page` | **本轮收窄后**有落点（`adr/0010` 第三节）：删「投递失败保留可重试记录」，改「未投递前不得记为已通知」，可由既有 `pending` + 「未尝试投递」行证 |
| 15 | draft / 执行者与起草方式的替换不改变结论 | `verdict_does_not_depend_on_any_drafter`、`acceptance_sb04_*` | 有落点 |
| 16 | draft / 目标事实与各级确认分别记录 | `targets_are_judged_independently`、`latest_verification_record_decides`、`acceptance_sb03_covered_a_and_offline_b_get_distinct_answers` | 有落点 |
| 17 | draft / 发送结果未知先对账 | `reconcile_result_has_no_delivered_value`、`a_rollback_after_an_unknown_dispatch_appends_a_withdraw_correction`、`acceptance_sb06_lost_receipt_then_revocation_never_resends` | 有落点（对账结果不含「已送达」值，语义上就不可撒谎） |

#### 五、归档时必须一并说明的三件事

1. **ADR-0007 仍是 `proposed`**（3.6 的签署另立）。本 Change 的主体/目标判定按其内容实现
   并有真库用例，但 ADR 自身未签署——归档说明里要写「实现已落、签署未落」，不得写成「已批准」。
2. **7.5 的写端点仍是 `planned`**（ADR-0009 选 B）。`allowed_actions` 的 CLI 入口表 `CLI_ENTRIES`
   为空，所以视图不给动作——这是**决定**不是缺口，归档后不要当成「待补」。
3. **支持矩阵 §16 记 0 Supported**，三类「做不到」分别是：没有真实连接器（来源导入只有 CLI 手填）、
   没有真实渠道（送达/通知无回执）、没有真实客户回执（三证都是本地记录）。
