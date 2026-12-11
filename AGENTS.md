# AGENTS.md — bod 仓库协作边界

> 给 Coding Agent 的硬边界声明。现行规格：产品/架构 v1.6.5
> （`docs/智能体协作与可验证交付规范-v1.6.5.md`、`docs/bod智能体协作与可验证交付技术架构规格-v1.6.5.md`），
> 客户端设计切片 1 · v0.9；V2.9.9 是承接基线。技术规格要求复用 `authorization::access_record`
> 与 `coverage_receipt::judge_coverage`。节点控制面契约（r2：并发能力声明）的机器可读产物在
> `docs/contracts/bod-execution-v1/`。逐项历史见 `openspec/changes/archive/`、`docs/spec-notes/`、
> `docs/reports/`。修改本声明需同步现行规格。

## 现行规格与切片

- **能力规格库存**：`openspec/specs/` 含已归档切片 **45 capability / 268 需求 / 386 场景**；
  P6–P7 与 `resume-scope-and-delivery` 未归档，需求在各自 `changes/*/specs/` delta 里。
  查「条款 → 实现」必须同时看 `specs/` 与 `changes/*/specs/`，只看前者会误判「大部分能力不存在」。
- **现行 ADR**：0001 同步传输栈（不引 Tokio/Axum；撤销条件见 0013 条件 A/B）、0003 依赖方向守卫、
  0004 OpenAPI 单源、0005 分层判据（零外部依赖）、0006 日志/审计分工、0011 控制面唯一写者、
  0012 Vue 3 工作台、0013 切片 1 仍用同步传输、0014 宿主签发主体凭据、
  0015 执行节点（独立项目、契约归属宿主、首版无 Tokio、不是第二写者）。
  0016 节点接入监听与 Host 策略（提议，待确认）。0002 由 0012 取代、
  0009 由 0011 取代。架构图的 Tokio/Axum 是拟实施，条件未满足前不得引入。
- **节点控制面契约**：bod-execution/v1 的权威设计在架构 §4.13，机器可读验收依据在
  `docs/contracts/bod-execution-v1/`（schema + fixtures + compatibility.md）。散文是设计说明，
  schema 与 fixtures 才是实现验收依据；`[contract]` 守卫在 `xtask verify --stage P0`。
  执行端钉版本消费、不反向演化，禁止手写第二份消息定义。
- **已归档切片**：P0/P1/P3/P8/P9/P10/P11、v16-slice1-alignment、s1-zero-agent-workbench、
  multi-subject-session、delivery-evidence-sources、delivery-attachments、
  delegation-authority-binding、impact-*（4）、retention-*（9）、p2-work-continuation、
  p4-runtime-delivery、p5-team-reuse。逐项状态、任务勾选与出口证据见 archive 与
  `docs/reports/*-exit-evidence.md`。
- **未归档并行 Change**：`p6-open-extension`（28/54；2.8 需真实宿主 + 节点、4.6 需真实
  iOS/Android，出口 `blocked`；契约修订号 2 已定稿、待提交；宿主接入 2.10—2.16 已落地首版：
  独立节点监听、配对/批准、注册、Claim、租约重签、签名事件、意图待决、上下文包、制品票/上传、
  Result、Cancel/Revoke；2.10.3 双机网络与 Windows/WSL TLS 代理仍未实测）、`p7` 容量评估（多项 `Unverified`，
  未冻结）、`resume-scope-and-delivery`（1.1–2.3 已接线，3.1 观察器/移交未写）。
- **支持矩阵**：0 Supported / 6 Unverified。归档、出口 `ready` 或门禁 implemented 都不自动升格；
  `Supported` 需独立评审。

## 当前切片

- 主线无进行中 Change；上述 P6/P7/resume 为并行未归档。下一批按归档报告 §43 的重评触发条件另立 Change。
- **写入口收口**：`repository` 全族、`channel`、`tier decide`、`coordination regroup` 已迁到宿主
  （ADR-0011）；`G-1g` 例外只剩 `smoke`。
- **已知缺口**（未实现不得沉默）：节点已接入单进程、同项目多 Assignment 并行（r2
  `max_concurrent_runs`；宿主持久端口已落地）；跨项目并行、ADR-0004 的共享 spool writer/公平调度与
  Windows/WSL TLS 代理验证未完成；2.8/4.6、2.10.3 未完成；影响预览的推测边落库与成本估算；
  内容级 revision diff 无事实源；
  附件场景包元数据/下载/保留期；管理任命 served 入口与移动提交 epoch 字段；后台常驻清理调度器；
  AI 起草；P7 的 `agent_slot_occupancy`、多机写入、桌面/移动包体积等。
- **已落地能力（按域，细节见模块与 `docs/spec-notes/`）**：

| 域 | 关键模块 / 入口 |
|---|---|
| 核心 | `bod-core` 领域对象/权限交集/资源状态机；SQLite WAL + `BEGIN IMMEDIATE` 单写 UnitOfWork |
| 队列/预算 | `wake_receipts`/`work_queue`/`outbox` 持久化、fencing、重启对账；`budget_admission` 五层准入与不可变账本 |
| 执行 | `bod-execution/v1`、invocation 去重、Unknown 不新建 Attempt；`local_process`/`durable_process`、conformance |
| 成果 | SHA-256 CAS、不可变修订 trigger、验证状态机、接受五元组/指针 CAS；`bod smoke` |
| 恢复 | 迁移与 checksum、`VACUUM INTO` 备份、`doctor`、清理门禁、`fault-matrix`/`perf` |
| 控制面 | `bod serve`、握手/健康/停止、`host_guard`、`http_router`、`openapi` 投影、`event_stream`（SSE） |
| 交付 | `delivery_tracking`、来源五元组、幂等/关联、证据冲突、`coverage_receipt`、附件、观察内容、客户签收 |
| 权限 | `authorization` 六阶段十动作、撤权、`store::facts` 按主体装配、客户可见性 |
| 协作 | `handoff_*` L1–L3、接管/切换/隔离/重建/续接、影响预览、合并队列、规格修订 |
| 发布 | `runtime_verification`、`stage_manifest`、`release_governance`、`maintenance`、`coverage_receipt` |
| 复用 | `catalog_upgrade`、`feedback_knowledge`、`notification_channel` |
| 扩展 | `extension_sdk`、`remote_delegation`/`remote_partition`、`readonly_api`、`mobile_control` |
| 前台 | Vue 3 工作台五屏（交办/待决/交付物/执行节点/设置）、`cargo xtask workbench-dto` 生成 `src/generated/api.ts`、桥接白名单 |
| 容量 | `capacity_evaluation`、`perf_probe`、`bottleneck`、`freeze` |

- **已知限制**：桌面壳未打安装包、图标占位、未断言页面渲染；Tauri 只覆盖关窗/进程退出，不覆盖
  系统关机/崩溃；WebView 脚本仍能读到主体令牌（CSP 已收紧但不消灭该边界）；WSL 的 `/mnt/e`
  文件系统与网络是虚拟化的，不能当真实 Linux 服务器或双机证据。详见
  `docs/spec-notes/p0-desktop.md` §2.4、`p0-support-matrix.md`。

## 禁止行为

以下为硬禁止，代码审查与 `xtask verify` 均需拦截。

1. **禁止自研模型工具推理循环 / mini harness**：智能任务由外部 Agent 执行端完成，宿主只做控制面。
2. **禁止内存-only 可靠队列**：派发意图与 outbox 必须持久化；进程内通知只能加速。
3. **禁止默认外部 MQ / DB 硬依赖**：默认单宿主 + SQLite + 文件存储；外部服务按需启用。
4. **禁止第二业务写入者**：业务状态只由控制面（`bod serve` 持写锁）经单一 UnitOfWork 写入（ADR-0011）。
   CLI/工作台是客户端，不得另开可写 SQLite；执行端反馈不能写 Attempt/Accept。
5. **禁止全权管理 Token**：权限按当前 scope/epoch 复核，不因 Profile/Skill/反馈扩权。
6. **禁止假测试报告**：planned ≠ 通过；Unknown、跳过、过期如实记录，不把设计当证据。
7. **禁止破坏依赖方向（G-1）**：`bod-core` 不依赖 DB/Web/Tauri/Agent SDK 或上层 crate；
   `bod-app` 不反向依赖 CLI/桌面壳。
8. **禁止无证据引入重依赖**：新增默认依赖/一级对象须记录复杂度准入理由（§2.4）并锁版本。
   现有依赖：`serde`/`toml`、`rusqlite`(bundled)、`serde_json`、`schemars`、
   `tracing`/`tracing-subscriber`（不用 `env-filter`）；理由见 `docs/spec-notes/p0-d0-config.md`、
   `p0-execution-protocol.md`、`adr/0004`、`adr/0006`、`docs/compat/toolchain.md`。
   `bod-core` 保持零外部依赖。
9. **禁止把 Fake Executor 当生产能力**：只用于故障 conformance，不写入支持矩阵 Supported。
10. **禁止以单平台绿灯代替跨平台通过**：`#[cfg(unix)]`/`#[cfg(windows)]` 分支及只在其下编译的
    测试，在另一平台是空白而非通过。是否必须跑第二平台由 `cargo run -p xtask -- cross` 机械判定，
    不得目测、凭印象或为省事放宽。
11. **禁止手写 JSON 字符串转义**：一律 `bod_app::json_text::json_string`（RFC 8259 §7 要求转义
    全部 U+0000—U+001F）；`crates/bod-app/tests/json_literal_guard.rs` 拦第四份。唯一例外
    `canonical_json.rs`（字节级规范编码，理由见模块文档注释）。
12. **禁止控制面请求绕过 Host/Origin 校验**：`HostServer::handle` 在路由与鉴权前统一校验
    （`crates/bod-app/src/host_guard.rs`），新增路由不得另开入口或跳过。Host 必须恰一个回环名 +
    实际监听端口；Origin 若存在必须命中白名单（Tauri 两种来源，dev 需显式 `allow_origin`），
    `null` 一律拒。`POST /_bod/handshake` 走描述文件令牌，Host 校验是那条路径上唯一的网络层
    防线（DNS rebinding）。
13. **禁止在 `handle` 里直接按路径分支**：新增端点一律进路由表并声明 `auth`、`note`、
    `contract.status`（`crates/bod-app/src/http_router.rs`）。两张表按前缀分流，不逐条判断：
    控制面 `/_bod/*` → `host_handshake::ROUTES`；产品 `/api/v1/*` → `delivery_api::routes`。
    `auth`/`status` 无 Default，漏写编译不过；`note` 为空则测试不过。拒绝码按端点稳定
    （`BOD_SHUTDOWN_DENIED` ≠ `BOD_UNAUTHORIZED`），改码等于改契约。
14. **禁止参数路由吃掉已被静态路径占用的路径**：`match_route` 判定顺序「路径归属优先于方法」——
    静态模式匹配后方法不符即报 `MethodMismatch`，不再试参数模式。新增端点须检查同名静态子资源
    竞争；`static_path_owned_by_another_method_is_not_captured_by_parameter_route` 锁行为。
15. **禁止新增零引用模块而不登记**：新模块要么有生产调用方，要么在支持矩阵显式登记
    `integration: planned`（写明目标切片）。断言模块已在 `lib.rs` 注册不算调用方。检查：
    `cargo run -p xtask -- reach --check verification/reach-baseline.tsv`（只对相对基线新增的
    不可达报警）。
16. **禁止手写 OpenAPI 文档或第二份路径表**：契约从路由表投影（`crates/bod-app/src/openapi.rs`，
    `document_many` 合并两张表），新增端点必须写 `contract`（summary/status/request/query/
    responses），漏写编译不过。绝不手写：**401**（只来自 `Auth::Bearer`/`Auth::InHandler`）、
    **404**（分发层统一添加）、**组件**（`register_body` 自动提升 `$defs`，勿加
    `#[schemars(inline)]`）。`contract.status`：`planned` 必须声明 501 且 handler 只能是
    `not_implemented`，`served` 不得声明 501；实现落地同时改状态、删 501。改 DTO/路由后重生成
    `verification/openapi.json`（`BOD_BLESS_OPENAPI=1 cargo test -p bod-app --test openapi_contract`）
    并一起提交。
17. **禁止把凭据写进日志或审计**：控制面日志字段固定 `correlation_id`/method/path/status/
    outcome/耗时，请求头/体/查询串一律不进日志。审计 `basis`/`reason` 由 `AuditEvent::validate`
    拦凭据形态；库层只兜「决策与原因不一致」，拦不住令牌文本。新增字段先问「会不会带令牌」。
18. **禁止在观测报表里把「算不出来」写成 0**：`observability::snapshot` 的 `not_measured` 必须
    如实列出缺数据项与原因；0 会被读成「测到了且为零」。新增指标须以已落库事实为数据源。
19. **禁止另立覆盖判定，或把覆盖结论存进库**：两条入口只把事实规范化成 `CoverageInput`，交
    `coverage_receipt::judge_coverage`（`delivery_tracking.rs` 只做规范化与投影）。表里放事实，
    结论读时算。`delivery_observations` 追加式：回滚是新观察，UPDATE/DELETE 由 trigger 拒绝；
    人工补证缺授权范围/复验依据（`note` 空）不得入库。`allowed_actions` 只列已实现端点
    （`delivery_api::is_served_action`），不许承诺会回 501 的动作。
20. **禁止用 URL 或「看起来像 ID」的字符串充当来源身份**：身份只能是五元组（Company + Project +
    连接实例 + 对象类型 + 提供方稳定对象 ID，`delivery_source.rs`）。定位走候选，负责人确认后
    才成为身份；确认一次动作两个写入，必须 `SAVEPOINT`（`UnitOfWork::confirm_source_candidate`）。
    来源修订按 `(version, digest)` 幂等，**指纹不得含观察时间**；同一标签两个摘要留两条。
    迁移脚本必须天然幂等（`open` 每次重放），`ALTER TABLE ADD COLUMN` 不幂等。
21. **禁止把「命令重放」与「对象重复」合成一个键**（`delivery_idempotency.rs`）：幂等键作用域
    `(company_id, idempotency_key)`，**不含命令**；载荷指纹由内容派生，同键异载荷拒绝。回执只写
    一次（trigger）且必须与业务写入同事务，失败不得留下「已执行」。对象去重走五元组 +
    `delivery_tracking_sources`，重复导入返回已有关系，不建第二个跟踪项。
22. **追加关联必须带 `expected_version`，且纯重复不得推进版本**（`delivery_link.rs`）：追加成功
    才 `resource_version + 1`；期望版本不一致什么都不写，不事后合并。关系/目标 ID 由身份派生
    （长度前缀编码后 sha256），不落库、不字符串拼接。目标身份不 trim（`"prod "` 是另一条记录），
    `None` 与 `Some("")` 都是「整个环境」。已关闭跟踪项不再接受关联。
23. **禁止把新领域塞进 `store.rs` 主文件**（`crates/bod-app/src/store.rs` + `src/store/*.rs`）：
    主文件只放跨领域内容（迁移表、连接/事务生命周期、`StoreError`、行结构、共用编码辅助）。
    领域读写进同名子模块（`delivery`/`audit`/`queue`/`budget`/`execution`/`artifact`/`project`/
    `governance`/`maintenance`/`rows`），用 `impl SqliteStore`/`impl UnitOfWork` 扩展，文件头写清
    所负责的不变量。主文件超过 600 行即须拆分；新增领域 = 新文件 + `mod.rs` 注册 + 按需 `pub use`。
    子模块不需单独可达性登记。
24. **禁止在证据冲突时自行选一份**（`delivery_tracking.rs`）：同一目标、同一 `revision` 出现两个
    不同非空 `digest`，结论必须停在 `PendingVerification` 并说明冲突版本，不得按时间取最新。
    判据必须带版本；两份观察原样留在 `evidence_stamps`，不合并、不标「被取代」。
25. **审计动作词表与授权动作词表是两个闭集**（`audit_log.rs` 的 `AuditAction` vs
    `authorization::StageAction`）：阶段动作回答「需要什么凭据」，审计还记准入之外的持久写入
    （`import-source`/`append-link`）。映射只有 `From<StageAction>` 一个方向；阶段判定走
    `AuditEvent::from_stage`，业务写入走 `AuditEvent::for_write`，互喂错返回 `ActionKindMismatch`。
    `correlation_id` 不得拿幂等键顶替（键名可能撞脱敏闸门）。审计与业务写入同事务，写不进整条
    回滚。只有真新增才记审计（`appended=false` 的空操作不写）。
26. **未实现能力不得出现在矩阵已实现项，也不能沉默**（`docs/spec-notes/p0-support-matrix.md` +
    V2.9.9 技术规格 §12）：未实现须显式写一行「未实现」，不可留白。判定结论只由
    `coverage_receipt::judge_coverage` 给出，草稿器只影响措辞（回归用例
    `verdict_does_not_depend_on_any_drafter`）。`StageFacts` 装配失败必须报「取不到事实」，
    不得降级为全可见/全不可见。
27. **判定输入与措辞输入必须机械分开，阶段拆分必须可分别归因**：① 哨兵用穷尽解构挡住新增字段
    （写 `..` 会把将来的 `drafted_summary` 吸收掉，用例仍绿）；② 同一档对外码只有一个来源
    （`delivery_api::DENIED_CODE` 由 `RecordRejection::ApiDenied.as_code()` 派生）；③ 可见性与
    目标粒度分开写（`visibility_and_target_granularity_fail_for_different_reasons`），否则无法
    判断放宽了哪条。`target_visible` 对无客户维度记录返回 `true` 是刻意（由阶段二挡下）。
28. **授权事实只能按主体装配，取不到就报错，不许降级**（`store/facts.rs`）：① 按主体投影
    （`WHERE principal_id = ?`），不装公司全量；② 空事实 ≠ 空判定：缺表/锁超时/表外取值返回
    `StageFactsError`（`BOD_FACTS_UNAVAILABLE`/503），不得返回空 `StageFacts`；③ 枚举拼写两种：
    `members.kind`/`project_members.kind` 小写，`issues.owner_kind` 首字母大写，跨表不得按文本比；
    ④ 撤权修订只认 `authorization_revocations`（追加式），不从 `grants.active = 0` 反推。
    `assignments` 从 `issues.owner_id/owner_kind/assignment_grant_revision` 派生，不新建表。
29. **读没有动作；容器可见性三档；装配缺失不许回退成匿名**（`delivery_api.rs`、
    `authorization::ContainerRead`、`store/read_port`）：① 别为读扩 `StageAction`；读走
    `read_container`，只判立场与目标粒度、不查 grants，`ScopeDenied` 与 `NotFound` 同答；
    ② 容器三档，跟踪项对客户协作者 `ByTarget`（按目标放行），一条不剩回 `NotFound` 而非 200 空；
    ③ `HostServer::delivery` 是 `Option<(Arc<dyn TrackingRead>, DeliveryActor)>`，未装配一律 401
    且对任何 id 同答，禁止硬编码 `local-user`；④ 契约 `served` ≠ 线上能读，差距须写进 tasks.md
    与报告。
30. **撤权 = 置 0 + 追加修订 + 同事务审计**（`store/revoke.rs`、`authorization::revoke_member`）：
    ① 判据是「有没有生效授权」而非「有没有撤权记录」；无生效授权时撤权是 no-op；② 修订号事务内
    现算 `MAX(revision)+1`；③ 停用不删除，不改 `issues.owner_id`（`Work` 只看 assignee，撤权后
    仍放行）；④ 审计 `basis` 只剥掉「本事件动作名 + 冒号」再查正文，防止 `authorization:` 误伤
    或冒充前缀。
31. **存储层用例按域分文件**（`store/tests/`）：新用例加到所属域（`audit`/`delivery`/`source`/
    `import`/`link`/`store_core`），不往 `mod.rs` 加；夹具单域留本域，多域才进 `mod.rs`。拆文件
    时一行业务断言都不许改，判据是测试名集合逐字相同（缺 0 多 0）且总数不变。
32. **禁止在 ADR-0013 撤销条件成立前引入 Tokio/Axum**：生产 `Cargo.toml` 不得出现 `tokio`/`axum`；
    业务 handler 不得写 `async fn`。Vue 3 仅进 `apps/workbench`，排在写路由 `served` 之后；
    Rust crate 不得出现 vue/vite（`[G-1b]`）。
33. **禁止在客户端手抄契约字段**：`apps/workbench` 业务类型只能来自 `src/generated/api.ts`
    （`cargo xtask workbench-dto` 从 `verification/openapi.json` 生成，字段保持 snake_case）。
    `[G-1c]` 生成物与契约逐字一致；`[G-1d]` 生成物之外不得声明同名类型。生成物是产物，改契约
    才是改法。生成器遇未实现 schema 构造必须报错，不许回落 `any`。Tauri 命令面无 HTTP 契约，
    按 6.6 桥接白名单收口。
34. **浏览器直连宿主只对白名单来源开 CORS**：`host_guard::cors_origin` 仅在恰好一个 Origin 且
    命中 `HostPolicy` 白名单时回显 `Access-Control-Allow-Origin` + `Vary: Origin`；**绝不用 `*`**，
    不发 `Access-Control-Allow-Credentials`。`OPTIONS` 在 `host_handshake::handle` 过完
    Host/Origin 校验后短路，不进路由、不触发写；非白名单连预检也 403。会话密钥只经 `host_session`
    进 WebView 内存，不进 DOM/日志/错误文案。`[G-1e]` 守 `tauri.conf.json` 的 `script-src 'self'`
    + `connect-src` 白名单（退回 `null`、缺 `script-src`、带 `unsafe` 均 FAIL）。
35. **待决动作码要分清「宿主有入口」与「本入口能派发」**：`POST /workbench/decisions/{id}` 只派发
    `observe`；`draft`/`send`/`link-source` 各有路由，但从决策入口提交回 422
    `DECISION_ACTION_UNSUPPORTED`。`DecisionItem.available_actions` 是前者投影，不是后者。界面按
    `screen32.ts` 的 `here` 分离：四个码都展示，只有 `observe` 可提交，其余写去交办页；不得加
    绕过既有写入口的分支，也不得只说「暂不可用」。
36. **详情读投影不合成状态码，也不输出没有来源的字段**：`GET /api/v1/workbench/deliverables/{id}`
    按目标分列**分发受理 / 验证结论 / 现场观察**三件事，可独立成立，合成一个状态码必然说谎。
    「制品/分发/验证/现场」最新事实只在 `delivery_tracking::target_facts` 算一次，与覆盖判定共用
    `latest`/`rollback_wins`。本仓没有客户验收回执存储，故无「客户已使用」字段。更正时间线的
    「当时版本」取自被更正的发送意图（`text_revision`/`evidence_revision`），缺失输出 0/空串并
    由界面写「当时版本未知」。可见性只有 `read_container` + `target_visible`，一条目标不可见回 404。
37. **原生桥接只许白名单，列表只认最后一次请求**：前端只有 `src/bridge.ts` 碰
    `__TAURI_INTERNALS__`，业务文件出现 `invoke`/`__TAURI_INTERNALS__` 即红（`bridge.test.ts`
    静态扫描）。壳侧 `generate_handler![...]` 与前端 `BRIDGE_COMMANDS` 必须集合相等且都落在
    `xtask/src/bridge_guard.rs` 的 `ALLOWED`（`[G-1e]`）；`apps/desktop/shell` 是独立 workspace，
    `cargo test --workspace` 不编译它。业务写一律走宿主 HTTP API；加命令等于扩权，须同步改
    `ALLOWED` 并写理由；`[G-1e]` 也拦窗口层出现 `rusqlite`/`Connection::open`。列表/详情只认最后
    一次请求（`src/latest.ts`），后到旧响应判 `stale` 整份丢弃；「当前视图」指已提交项目
    （`committedProject`），输入与视图不一致须如实显示。
38. **出口结论不能超出证据，矩阵不许自己升格**：`[G-1f]`（`xtask/src/exit_guard.rs`）把
    `docs/reports/s1-zero-agent-workbench.md` 与 `p0-support-matrix.md` §17 钉在证据上：
    ① 结论词只有 `met`/`unmet`，`ready`/`Supported`/`done`/`verified` 写入即 FAIL；
    ② 判 `met` 必须有已勾选的任务；③ 证据 token 必须解析为源码 `fn`/`mod` 名或真实路径；
    ④ 矩阵 §17 不许出现 `Supported` 行，状态只用 `Unverified`/`Planned`，计数须与行数相等，
    空表也红；⑤ 报告必须写出矩阵当前 `N Supported / M Unverified`。这些文件不在任何 crate 测试
    范围内，无此守卫则「结论」层无门禁。

## 验证与完成规则

- 每个切片自带实现、测试与验证索引；不把测试路径存在当作测试通过。
- 依赖方向：`cargo run -p xtask -- verify --stage P0`（`--self-test` 可证明守卫有效）。
- 编译：`cargo check --workspace --all-targets`；测试：`cargo test --workspace`。
- 契约产物：改 `docs/contracts/bod-execution-v1/` 的 schema 必须同步 fixtures 与
  `compatibility.md`，并过 `verify --stage P0` 的 `[contract]` 检查；实现端钉版本消费。
- 里程碑出口：相关 I/G 门禁有真实证据后才勾选 `tasks.md`；出口证据齐全后归档 Change；不回溯
  修改已归档阶段的历史约定。
- 工具链调用前先 `export PATH="$CARGO_HOME/bin:$PATH"`（见 `docs/compat/toolchain.md`）。
- **架构决策必须落地**：与现行 v1.6.5 或有效 ADR 不一致时先核对裁决；要改约束须在 `adr/` 记录
  理由、代价与可机械判断的撤销条件，并同步规格。`docs/` 整体被 gitignore，决策记录不得放那里；
  例外是 `docs/contracts/`（机器可读契约产物是验收依据，已从忽略规则中显式放行）。
- **跨平台验证**：`cargo run -p xtask -- cross`（默认 `HEAD~1..HEAD`，提交前用 `--worktree`/
  `--staged`）。退出码 `0` 可单平台、`1` 必须跨平台、`2` 无法判定按必须跨平台处理。判据扫描
  `cfg(unix)`/`cfg(windows)`/`cfg(target_os...)` 与构建配置、增删文件；不改 `verify --stage P0`
  结论。WSL 内核语义可信，`/mnt/e` 的文件系统/网络不可当真实 Linux 或双机证据。
- **模块可达性**：`cargo run -p xtask -- reach` 输出可达/仅测试/孤岛三态，口径是全工作区代码
  引用；它是读数不是门禁，`--check verification/reach-baseline.tsv` 才在新增不可达/原可达退化时
  退 1。
- **新增判定层必须同时给出生产调用点**：只被 `#[cfg(test)]` 引用不算能力交付；要么同 Change 接
  路由/CLI/命令层，要么写进 `tasks.md` 待接线清单并说明由哪个切片接。出口变更时
  `reach --check` 不得新增不可达项。
- **不可达比例是架构指标**：每次切片出口报告该比例；上升须说明为何不影响本轮交付，不得只报
  测试总数。
- **名字相似不等于已实现**：登记「已有落点」前必须指出生产入口（路由/CLI/命令）。反例：
  `evidence_publication` 不是 V05；`resource_state` 只是 `domain::rules` 的 re-export 壳。
  给不出入口按未实现处理。
