# Design: 切片 1 零 Agent 工作台

## Context

动机与范围见 `proposal.md`。本 Change 在 ADR-0011/0012/0013 **签署之后**实施。签署前代码路径保持 ADR-0009-B 与零框架工作台。

硬约束（实施不得绕过）：

- 覆盖结论只由 `coverage_receipt::judge_coverage` 给出，表里放事实、结论读时算。
- 授权只走 `authorization::access_record`；读与写同一套 StageFacts。
- 每个 Company 库同一时刻只有一个写宿主（ADR-0011）。
- 传输保持同步 HTTP（ADR-0001 + ADR-0013），不引入 Tokio/Axum。
- 契约从 `ROUTES` 投影（ADR-0004）；`planned` 必须 501，`served` 不得声明 501。
- 新增 HTTP 路径进路由表，Host/Origin 校验不得绕过；静态路径优先于参数路由。

已有可复用入口：CLI 交付写入、Git 来源、本地目录上传渠道、`GET /delivery-tracking/{id}`、`GET /projects/{id}/resume`、`workbench_projection` 四问（信息架构不同，见 D8）。

## Goals / Non-Goals

- 目标：控制面成为唯一业务写者；五条交付 `POST` 与列表读在生产装配下可用。
- 目标：桌面三个一级入口经宿主 API 跑通零 Agent 主路径（V01 / T04 / T05 / C03）。
- 目标：写路径判定成员资格；`send` 判定发布操作人。
- 非目标：见 `proposal.md`。本设计不把移动 App、插件、H-T1、Axum、场景包启用、部署环境生效放进切片任务。

## Decisions

### D1 写锁是锁文件，epoch 落库

同一 Company 库的互斥用**锁文件**，世代用**库内 epoch**。

| 件 | 位置 | 内容 |
|---|---|---|
| 锁文件 | 与业务库同目录，名 `<stem>.bod-write.lock` | `pid`、`instance_id`、`acquired_at_ms`、进程启动时间 |
| `host_runtime` | 迁移 `057_host_runtime.sql` | `(company_id)` 一行：`epoch`、`instance_id`、`acquired_at_ms` |

`bod serve --db` 在打开可写连接之前：

1. 以独占方式创建或打开锁文件（Unix `flock`；Windows 已有 `windows-sys` 的独占共享模式，不新增文件锁 crate）。
2. 锁已被活进程持有 → 退出，稳定码 `BOD_HOST_ALREADY_RUNNING`。
3. 锁文件在、进程已死 → 接管：打开可写库，`epoch = 旧值 + 1`，重写锁文件与 `host_runtime`。
4. 只读副本（显式只读挂载）**不取**写锁，不改 epoch。

`epoch` 单调递增，禁止 UPDATE 回退（trigger）。Attempt 级 fencing 仍用既有 token；宿主 epoch 回答「当前写者是哪一代」，给双开与接管用例，不替代认领令牌。

否决：只靠 SQLite WAL（两个写进程都能打开）；epoch 只放锁文件（锁被删会回到 1）；先开 `POST` 后补锁（ADR-0009 已禁止）。

代价：Windows/Unix 两套锁实现，改完跑 `xtask cross`。僵死判定用「进程存活 + 启动时间」，降低 PID 复用误杀。

### D2 `serve` 默认可写；只读是显式副本

`bod serve --db` 改为 `SqliteStore::open`（可写，跑迁移）。只读副本用既有 `open_existing_readonly`，须带明确开关（名称实施期定，帮助文本禁止再写「serve 只读挂载业务库」而不提开关）。

`HostServer` 生产装配可写 `SqliteStore` + 当前会话主体。未装配主体的请求一律 `BOD_API_DENIED`，对任何 id 同答。

否决：保持 serve 只读、界面调 CLI 子进程（移动/插件没有本机 CLI）。

### D3 成员与发布操作人经宿主写入

`project_members` 与 `release_operators` 增加生产命令，经同一写宿主、同一套授权。

| 动作 | 要求 | 效果 |
|---|---|---|
| 登记/停用项目成员 | 调用者对该项目有管理资格（现有 `ManageScope`） | 写 `project_members`；停用置 `active=0` 并追加撤权修订（沿用 `store/revoke.rs`） |
| 登记/停用发布操作人 | 同上，范围是 Company | 写 `release_operators` |

入口：HTTP（桌面管理区后续用）+ CLI 调宿主。本 Change 桌面三入口不做「成员管理屏幕」，但 V01 夹具与写闸门必须走这条命令，禁止测试 SQL 冒充生产写入者。

写交付路由时：

- `link` / `draft` / `observe` / `imports`：`StageRequirement::Membership`，非成员 `BOD_SCOPE_DENIED`。
- `send` / 触发 upload：`Release`，名单空 fail-closed。
- 对象不可见：`BOD_NOT_FOUND`（与 GET 同口径）。
- 事实装配失败：`503 BOD_FACTS_UNAVAILABLE`。

这是 ADR-0010 第一节的回访，仅适用于**经宿主 API** 的写入。`customer_bindings` 生产写入本 Change 不做；客户协作者视图仍靠测试夹具或后续 Change。桌面首期主体是项目成员与发布操作人。

否决：写路由先放行、成员命令后补（会把本机会话密钥变成全权写）。

### D4 五条 POST 复用现有写函数，只换入口

handler 调用 CLI 已经在用的 `UnitOfWork` 入口（`import_delivery_source`、`append_delivery_link`、`record_delivery_observation`、草稿保存、`send`）。不复制第二套幂等/审计逻辑。

落地时同时改：`status = Served`、删 501 响应、`handler` 从 `not_implemented` 换成真函数、重生成 `verification/openapi.json`。

请求携带：会话 Bearer、幂等键、`expected_version`（写已有跟踪项时）、主体由会话解析而不是请求体自报。`correlation_id` 用请求 ID，禁止用幂等键顶替（P8 D 审计纪律）。

`allowed_actions` 的 HTTP 面在路由 `served` 且需求登记后，对满足资格的主体列出 `link-source` / `draft`；`send` 仍仅在「该目标确有可发草稿」时列出，避免宣称「有草稿可发」。

### D5 本地渠道外调走宿主，不经 HTTP 传文件体

零 Agent 的「一种获准通道」是已有本地目录上传。桌面分发确认之后：

1. `POST .../drafts/{id}/send` 只登记意图（T04 第一时点）。
2. `POST /api/v1/delivery-send-intents/{id}/dispatch`（新，`served`）在宿主进程内调用现有 `upload_file`（T04 第二时点）。请求体是意图 ID + 项目 + 渠道 ID，**不含文件字节**。正文仍由宿主按草稿写出到已登记目录。

CLI `bod tracking upload` 改为打这条路由。目的地目录仍只在渠道登记时绑定。

更正：`POST /api/v1/delivery-tracking/{id}/corrections` 复用 `bod tracking correct` 的追加对象语义。

否决：浏览器选文件后把字节 POST 给宿主再写目录（本渠道的权威在宿主本地路径）；桌面直接写目的地目录（绕过第二时点重验）。

### D6 工作台三条列表是新前缀，不挂在跟踪项参数路由下

| 方法 | 路径 | 投影 |
|---|---|---|
| GET | `/api/v1/workbench/assignments` | 交办：当前主体可见的跟踪项/草稿/待确认导入，按项目过滤 |
| GET | `/api/v1/workbench/decisions` | 待我决定：该主体有权处理的待决 |
| GET | `/api/v1/workbench/deliverables` | 交付物：按项目与目标的制品、验收、分发、回执 |

`total` 等于过滤后的可见条数。一条都不可见时列表仍 200 + 空数组（列表不是存在性枚举）；详情 404 与不可见同答。查询参数含 `project_id`；缺项目时返回该主体全部可见项目的汇总（客户端设计 §2）。

前缀 `/api/v1/workbench/` 与 `/api/v1/delivery-tracking/{id}` 无静态段冲突。

### D7 待决投影组合已有事实，不另建决定引擎

`workbench_projection::DecisionCard` 回答 P1 四问里的「待用户决定」，来源是对账案件与 Question。切片 1 的「待我决定」还要包括交付域：覆盖待核实、发送被拦、回执未知、待更正。

实现：新增只读装配函数，输入 = StageFacts + 跟踪项列表 + 发送意图 + 对账案件 + Question；输出统一 `PendingDecision`（项目、目标、阻塞摘要、责任人、所需决定、可采取动作、适用修订）。P1 的 `HomeView` 保留给既有控制 API，工作台三入口不复用四问布局。

可采取动作只列出本 Change 已 `served` 的命令。未知外部动作显示「待对账」，文案不得写成已停止。

决定提交：`POST /api/v1/workbench/decisions/{id}`，体含预期修订与幂等键。冲突刷新。权限变化后重装 StageFacts。具体动作分派到已有写入口（观察补证、send、correct、reconcile），本路由不直接改覆盖结论。

### D8 交办首期只开放「已有成果导入」

客户端 §3.1 的类型有需求、问题单、设计/测试材料、已有成果导入。本 Change 的零 Agent 验收是 V01，生产路径是导入已有制品。

表单类型选择：`import-artifact` 走 `POST imports`（及已有 `import-git` 的宿主封装）。其余类型返回稳定「本切片未开放」，零写入。场景包控件展示标识/版本/不可用原因，启用按钮隐藏（K01–K03 不在本 Change）。

负责人确认指定修订：复用跟踪项上已有的目标验收事实；不新造「确认」表。退回/拒绝若无现成写入口，本 Change 只在列表里展示状态，动作留待后续——以 tasks 标明，避免做一半入口。

### D9 屏幕在 served 之后做；Vue 3 锁进工作台包

顺序：写路由与列表 `served` → 生成 DTO → Vue 屏幕。违反顺序即 ADR-0012 的禁止项。

| 依赖 | 选择 | 理由 |
|---|---|---|
| Vue | 3.5.x（MIT） | ADR-0012；3.4 已结束主动维护窗口时取 3.5 当前稳定 |
| Vite | 6.x（MIT） | 与 Vue 3.5 官方脚手架一致 |
| openapi-typescript | 安装时选与 TypeScript 5.9 **peer 相容**的版本 | ADR-0004；config.yaml 已记录 7.x 与 TS 5 的历史冲突，以能 `tsc` 通过的组合锁定 |
| 测试 | Vitest 或保留可跑的组件测试 | `node --test` 不再覆盖 `.vue`；选型写入 `toolchain.md` |

精确补丁版本在真实 `npm install` 后写入 `package-lock.json` 与 `docs/compat/toolchain.md`，禁止浮动 latest。`bod-core` / `bod-app` 不出现前端依赖。Tauri 原生命令白名单见 ADR-0012，业务写入只走宿主 HTTP。

现有 `connection.ts` 连接态保留为壳层模块，页面状态用 Vue 持有。切换项目时丢弃未完成的列表请求（generation 计数），防止旧响应覆盖。

否决：在 `planned` 契约上先搭组件；bod-app 链 Vue。

### D10 CLI 写走宿主，读可只读挂载

交付写子命令（import / import-git / link / observe / draft / send / upload / correct / 成员登记）通过握手描述文件定位本机宿主（现有 `probe`），带会话令牌打 HTTP。描述文件缺失或宿主不可达 → 拒绝写入，码 `BOD_HOST_UNAVAILABLE`，不回退打开 SQLite 可写连接。

只读查询（`bod tracking --id`、`observe` 报表、`sources`）可继续 `open_existing_readonly`。帮助文本与行为一致。

否决：CLI 与 HTTP 两套都写库（第二写者）；CLI 自己取写锁（两把锁、两套 epoch）。

### D11 冷启动管理权只在本机启动参数上

D3 让成员与发布操作人经宿主写入，但两者都先判 `ManageScope`；`grants` 在应用里没有生产写入者。于是「第一个管理者怎么来」只剩手写 SQL——没有审计，也没有「只做一次」的约束。补一条冷启动入口：

| 项 | 结论 |
|---|---|
| 入口 | `bod serve --db <库> --bootstrap-admin`，布尔开关，**不提供 HTTP 路由** |
| 授权对象 | 本机账户（`host_handshake::local_principal_id`），命令行不接受主体参数 |
| 权限与范围 | `ManageScope`，公司范围（`project_id IS NULL`），修订按 `(主体, 公司, 权限)` 取 `MAX + 1` |
| 一次性 | 该公司已有**生效**的公司范围 `ManageScope` 即拒绝，码 `BOD_BOOTSTRAP_ALREADY_INITIALIZED`，宿主不启动 |
| 审计 | `bootstrap-company-admin`，与授权行同一 SAVEPOINT；审计被拒则授权一并回滚 |
| 恢复 | 公司级管理权全被撤销（`active=0`）后允许再引导一次；执行者仍须持有库文件与写锁 |

为什么不在 HTTP 上做「首次认领」：宿主默认只监听回环挡不住同机其他进程，认领令牌又要多一套存储、过期与「谁先抢到」的语义。启动参数的前提是「已经持有这个库与写锁」，那本来就是最高权限，不需要再发明一种凭据。

为什么拒绝而不是静默跳过：`--bootstrap-admin` 是一句断言「这个库还没有管理者，授权给我」。断言不成立时悄悄继续，会让人以为自己成了管理者，随后在 `bod member add` 上收到 403——失败要出现在**授权那一刻**。

否决：`--bootstrap-admin <主体>`（把「谁是管理者」交给启动者，ADR-0007 第 6 条）；HTTP 认领端点；已有管理者时静默 no-op；把引导合并进 `bod member add`（成员登记会再一次变成「第一个管理者」的隐式入口）。

## 事务、并发与对账

| 事件 | 行为 |
|---|---|
| 写命令 | `BEGIN IMMEDIATE`；幂等回执与业务行同事务；失败整段回滚 |
| 回包丢失 | 客户端用同一幂等键重放，返回首次结果 |
| 宿主崩溃 | WAL 恢复；锁过期后新进程 epoch+1；在途 HTTP 无回执，客户端重放 |
| 磁盘满 | 停止新写，持锁不释放给第二进程；错误如实返回，不写假成功 |
| 撤权 | 下一请求重装 StageFacts；已入队 send 在外调前第二时点阻断 |
| Unknown 外发 | `send-reconcile` 路径，禁止盲重发 |
| 备份恢复 | 锁文件不随库当「仍持有」；新宿主取锁并推进 epoch；描述文件重建 |
| 规格变更 | 业务修订冲突 → 409，客户端刷新 |

预算：本 Change 的零 Agent 导入不创建 Reservation。send/upload 沿用既有出站意图，不改 C/R/U 账本语义。Unknown 不清空风险预留（既有纪律）。

## 失败与恢复（验收要注入）

1. 第二写宿主启动 → 被拒，库未被第二进程写入。
2. 写到一半杀进程 → 无半截跟踪项；重放同一键得到完整首次结果或首次未提交可重做。
3. send 入队后撤发布权再 dispatch → 外部文件零写入。
4. 目录已有不同内容 → `failed`，不覆盖；未知（写出未读回）拒绝重发。
5. 非成员打 POST → `BOD_SCOPE_DENIED`，表行数为零。
6. 列表越权项目 → 不出现在 `items` 与 `total`。

## Migration Plan

- `057_host_runtime.sql`：`host_runtime(company_id PRIMARY KEY, epoch INTEGER NOT NULL, instance_id TEXT NOT NULL, acquired_at_ms INTEGER NOT NULL)`；禁止 epoch 回退与删行的 trigger；脚本 `CREATE TABLE IF NOT EXISTS`，可重放。
- 成员/发布操作人表已存在（020 / 既有），不 `ALTER` 加列除非盘点证明缺字段。
- `xtask migration-check` 登记 057。真实旧库打开后 epoch 从 0 起由首次 `serve` 写入 1。
- 回滚：停新版 `serve`、用旧二进制只读打开；锁文件可删；`host_runtime` 行保留无害。
- 风险：旧 CLI 脚本假设 `--db` 可写。本 Change 明确不兼容该假设，帮助与退出码说明须同时发布。

## 层次与依赖方向

| 模块 | 层 | 调用者 |
|---|---|---|
| `bod-app::host_lease` | 应用 | `bod serve`、接管 |
| `bod-app::membership`（名称实施期定） | 应用 / store 子模块 | 宿主写路由、CLI 客户端 |
| `bod-app::workbench_ia` | 应用只读投影 | `delivery_api` 列表 handler |
| `apps/workbench` Vue | 交互 | 只 HTTP + Tauri 白名单 |
| `bod-core` | 领域 | 不改；不依赖 HTTP/Vue |

新模块必须有生产调用者（serve 或路由），否则 `reach --check` 相对基线会红。Vue 不进 Rust workspace 依赖。G-3/G-4 不因本 Change 引入第三方适配器。

## 复杂度准入（Vue / Vite）

真实场景：切片 1 屏幕含交办表单、决定页、分发确认、更正时间线与客户端路由，ADR-0002 触发条件已成立。现有不足：原生 DOM 无路由、无表单校验链、无法与后续移动复用。代价：构建链、lockfile、CI 增加 Vite。撤除路径：ADR-0012 撤销条件 1（三入口退回仅 CLI）时删除 Vue 依赖、屏幕改回不受理。

## Open Questions

1. 交办「退回/拒绝」是否在本 Change 接写入口，还是只读展示。默认只读展示，tasks 6.x 若发现 V01 桌面路径不需要这两键则保持。
2. `host_runtime.company_id` 在当前默认单库单公司下等于打开该文件的公司；一文件多公司不在范围内。
3. Vue 组件测试跑在 Node 还是需 WebView：默认 Vitest + 契约夹具，真窗口关窗仍用既有 Tauri e2e；页面 DOM 断言列入出口报告的已知限制，直到有浏览器/WebView 用例。
