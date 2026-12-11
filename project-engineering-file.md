# 项目工程档案：bod（智能体协作与可验证交付工作台）

> 本档案是**导航与决策索引**，不是第二个事实源。任务状态、门禁与规格以
> `openspec/changes/*/tasks.md` + `openspec/specs/` 为准；读数以本仓库提交后的实际运行为准。
> 阶段定位：**③ 模块实现**（P8 双入口交付、P9 自适应协作、P10 多项目交付与 P11 可恢复交付均已归档，2026-11-25；剩余 P6—P7 待评审或卡外部输入）。
> 现行主线是**切片 1「零代理工作台」**：27 / 42（2026-11-30），屏幕排在写路由 served 之后。

## 1. 项目概况

一句话目标：以单宿主、单库、可验证的方式把外部客户交付事实接入工作台，
让「谁做的、依据哪一版、结论是什么、答复发给谁」可被逐项核对。
当前阶段：③ 模块实现；**P8 双入口交付已归档**（2026-11-25，70 / 70 勾；三条做不出的要求按 `adr/0010` 收窄进 Non-Goals，
17 条需求 / 32 个场景进 `openspec/specs/{delivery-tracking,delivery-draft}/`，支持矩阵 §16 记 0 Supported——
没有真实连接器、渠道与客户回执）；
**P10 多项目交付已归档**（2026-11-25，15 / 15 全勾；MP04 分发：对象与库层 1.1—1.4、写入与投影 2.1—2.4、
用例与门禁 3.1—3.3；4 条需求 / 10 个场景进 `openspec/specs/delivery-dispatch/`，支持矩阵 §13 记
0 Supported / 4 Unverified / 1 Planned，0 Supported 的原因是**没有渠道适配器**）；
**P9 自适应协作已归档**（2026-11-25，48 / 53 勾；5 项未勾按 design D27 逐条定性不阻塞；
8 条需求 / 18 个场景进 `openspec/specs/adaptive-collaboration/`，归档前置四问见 design D28，
支持矩阵 §15 记 0 Supported / 8 Unverified，0 Supported 的原因是**观察器与执行者侧入口未接**）；
P11 可恢复交付 **已归档（2026-11-25，10 / 10 全勾）**——1.x 接续投影；2.1 迁移 032 部署纠正意图表；
2.2 `bod tracking deploy-correct`（「结果未知」查 outbox 而非 033，见 design D8）；2.3 MP-T6 五分支
**三条真用例、两条如实记不可达**（D9）；3 条需求 / 5 个场景进 `openspec/specs/recoverable-delivery/`，
归档前置四问见 design D10，支持矩阵 §14 记 0 Supported；
现行规格为 **v1.5.3**（V2.9.9 是承接基线；v1.0—v1.5.1 是演进记录）。
**切片 1「零代理工作台」在进行中**（2026-11-30，27 / 42 勾）：宿主单实例、成员与发布操作人、
交付写路由、列表读入口四段已完成；CLI 侧五条写命令与成员/操作人命令已改宿主客户端（5.3 全勾、
5.1 仍在进行）；桌面 Vue 工作台与出口验收未起步。已提交 `d3b79e8` / `5516942` 并推送 `origin/main`。
最后更新：2026-12-01。

## 2. 技术栈与版本（只记已核实项）

| 项 | 版本/事实 | 核实方式 |
|---|---|---|
| 语言 | Rust，toolchain `1.96.0-x86_64-pc-windows-msvc` | 本机 toolchain bin 目录 |
| 工作区 | `bod` CLI / `bod-app` 领域层 / `bod-core` / `xtask` / `apps/desktop/src-tauri` | 根 `Cargo.toml` |
| 存储 | SQLite，`rusqlite 0.43.0`（bundled）；`crates/bod-app/migrations` 下 56 个脚本 / 迁移后 112 张表；**不可新写低于 026 的编号**（会乱序应用，门禁不查顺序） | `crates/bod-app/Cargo.toml`、`xtask migration-check` 实读 |
| 序列化 | `serde 1.0.229` / `serde_json 1.0.154` | `crates/bod-app/Cargo.toml` |
| Edition | 2024 | 根 `Cargo.toml [workspace.package]` |
| 配置解析 | `toml 1.2.1` | `crates/bod-app/Cargo.toml` |
| 日志 | `tracing 0.1.44`，`telemetry` 输出 JSON 诊断日志 | 同上 |
| 前端 | TypeScript `^5.9.2`；`apps/workbench` 目前只有 194 行连接骨架，**无 Vue / 无 Vite**（6.x 才起） | `apps/workbench/package.json` |
| 桌面壳 | Tauri 2（版本以桌面 crate 的 Cargo.toml 为准） | ADR-0002 记载 |
| 验证 | `cargo test --workspace -j 2`、`clippy --all-targets -D warnings`、`cargo fmt`、`openspec validate --all --strict`、`xtask migration-check`、`bod verify-index` | 本轮实跑 |
| 构建环境 | `CARGO_TARGET_DIR=C:/Users/32791/AppData/Local/Temp/bod-target`、`CARGO_INCREMENTAL=0`、toolchain bin 前置 PATH | 本机约定；链接抖动需按既有判据重试 |

## 3. 架构决策记录（ADR，只增不删）

| ADR | 状态 | 决策与代价 |
|---|---|---|
| 0001 同步传输栈 | accepted | 同步调用优先；撤销条件经 0013 修订为 A/B 表；未满足前不引入 Tokio/Axum |
| 0002 暂不引入前端框架 | superseded by 0012 | 工作台采用 Vue 3；屏幕排在写路由 served 之后 |
| 0003 依赖方向守卫 | accepted | 依赖单向，CI 强制 |
| 0004 OpenAPI 单源 | accepted | `ROUTES` 即契约表 + 黄金比对 |
| 0005 分层与依赖方向 | accepted | 不为假想查询建表；共享表只有一个写者 |
| 0006 结构化日志 | accepted | 审计与 tracing 底座 |
| 0007 主体与目标授权 | **proposed** | 主体由宿主按本地身份装配，禁止自报；内容与代码已落（7.6），**待项目负责人签署** |
| 0008 模型调用边界 | accepted | 不接模型客户端；模型不得改变覆盖判定 |
| 0009 业务库写者归属 | superseded by 0011 | 原选 B（CLI 写、HTTP 只读）；已被 0011 取代 |
| 0011 控制面唯一写者 | accepted（2026-11-29） | 业务写入经 `bod serve`；CLI 与工作台是客户端；写锁 + running epoch |
| 0012 Vue 3 工作台 | accepted（2026-11-29） | 桌面三入口采用 Vue 3 + Vite；DTO 仍从 OpenAPI 生成 |
| 0013 切片 1 同步传输 | accepted（2026-11-29） | 修订 0001 撤销条件；切片 1 不引入 Axum |
| —（旧档重号 ADR-004）事实分开记录 | accepted | 执行 / 验收 / 部署 / 客户响应各记各的状态，`Attempt.Completed ≠ Accepted`；代价是查询要 join 多张事实表、界面自己组合。旧档把它与「OpenAPI 单源」都编成 004，这里按内容单列，正式编号待建档时分配 |

新增决策（本轮实现中的取舍，已写进代码注释与 tasks，待需要时升为 ADR）：
- 草稿 ID 用「锚点」（公司/跟踪项/目标身份/用途/证据修订）派生，正文变动走同一草稿的
  revision +1；否则 `send` 无法回传「已审那一版」。
- 草稿的证据修订与缺口不接受命令行自报，必须从当前事实派生。
- 发送动作码 `send` 的需求是 `StageRequirement::Release`（发布操作人），不沿用 `draft`
  的 `Membership`；`release_operators` 无生产写入者，因此默认无人能发（fail-closed）。
- 受理登记与出站重验是两个生效点：受理前失效拒绝且不留 outbox；入队后失效阻断并转
  待重审，outbox 行保留可查。没有渠道调用点，重验通过也不声称已外发。
- 草稿的「编辑」就是重复保存同一锚点草稿：`draft_id` 由 (公司/跟踪项/目标身份/用途/证据修订)
  派生、**不含正文**，正文改了仍落同一个 `draft_id`，存储层把 `revision` 加一。因此「旧审签」
  在新内容上必然过期，发送端要求 `text_revision` 与 `evidence_revision` **同时**对上当前版本；
  两个码分开（`SEND_REVISION_MISMATCH` / `SEND_EVIDENCE_MISMATCH`），因为「正文被改」与
  「证据被换」的下一步不同（前者重读正文，后者重取证）。

## 4. 模块清单与进度

| 模块 | 状态 | 说明 |
|---|---|---|
| **切片 1 零代理工作台** | **进行中（27 / 42，2026-11-30）** | 0 治理 3/3；1 宿主单实例 7/7；2 成员与发布操作人 5/5（含 2.0 `bod serve --bootstrap-admin` 冷启动，`store/bootstrap.rs` 是生产写入者）；3 交付写路由 served 7/7；4 列表读与待决投影 4/4；5 CLI 改宿主客户端 1/3（5.3 全勾；5.1 五条已迁，余九条仍直连库）；6 桌面 Vue 0/7；7 出口 0/6 |
| P8 3.x 跟踪项/来源/关联/主体 | 已完成 | 只读端点 served；写命令 `import` / `link` / `observe` / `draft` / `send` |
| P8 3.5 拒绝路径留痕 | 已完成（十条写命令） | `for_rejection` + `record_write_rejection` 在事务之外补 `denied`；`send-check`/`send-reconcile` 已接线，并拆出 `SendError::Blocked`（`SEND_BLOCKED`）区分「本次阻断」与「零写入拒绝」；P8 归档时写端点按当时 ADR-0009-B 不开放。现行写入口见 ADR-0011 与 `s1-zero-agent-workbench` |
| P8 5.1 / 5.2 草稿装配 | 已完成（CLI 面） | 不外发、规则摘要、revision +1；HTTP `POST drafts` 仍 planned |
| P8 5.3 / 5.4 双点重验与对账 | 已完成（CLI 面，带限制） | `send` / `send-check` / `send-reconcile`；Release 闸门、两条阻断路径、回包未知先对账；无渠道适配器与账号登记表 |
| P8 4.1 / 4.2 跨入口同结论 | 已完成（纯函数级） | `delivery_coverage` 两条入口归一，I-72 已 implemented；4.3 只读凭据边界改口径为「只读副本接入」（`adr/0010` 二） |
| P8 7.2.1 更正对象 | 已完成 | 迁移 024、CLI `tracking correct`；覆盖恒 partial，原答复不改写 |
| P8 7.3 持续观察委任 | 已完成（CLI 面） | 迁移 025、CLI `delegate` / `delegate-revoke`、observe 闸门；stale/unknown 替换旧 verdict |
| P8 6.1 / 6.2 观察入站与回滚自动关联 | 已完成（CLI 面） | 三类观察同一条 `observe`，乱序按 `observed_at_ms` 取决定性证据（晚到旧回滚不翻结论）；回滚时同事务追加 `withdraw` 更正（只认 outbox `dispatched`/`confirmed`/`unknown`，`cor-` ID 去重）；P8 归档时 `POST /delivery-observations` 保持 planned。现行写入口见 ADR-0011 与 `s1-zero-agent-workbench` |
| P8 6.3 §39.25 七场景端到端 | 已完成 | 7 条真二进制 + 真库用例逐条映射 spec Scenario；补了「后来补入内部工作包」Scenario；不是执行器/部署模式全矩阵 |
| P8 7.4 C12/C13 用例 | 已完成 | C12 两条独立失效用例既有；C13 新增换起草人真库用例 |
| P9 组织代次与缺口 | **已归档（2026-11-25，48 / 53）** | 1.x 缺口七态键 + 五态（029 触发器）、代次表与 `commit_regroup`（030）、协调运行六项记录（028 三条具名 CHECK）、4.x 事实装配与四道围栏、2.x 研判 17 条纯判定、3.2/3.3 差量与 `Release`、档位三轴（`compute_tier` 16 条）；3 处做不到的 MUST 归档前收窄进 Non-Goals（D25 ①③④⑦），5 项未勾按 D27 定性不阻塞；支持矩阵 §15 记 0 Supported（观察器 / 执行者入口 / 真实并发样本均未到） |
| **P10 MP04 分发** | **已归档（2026-11-25，15 / 15）** | 迁移 031（意图，通道具名 CHECK 只允许 deploy）/ 027（四张授权表）/ 033（prepared→pending-review）。`bod tracking dispatch` 受理点核六项、`dispatch-check` 按原绑定重装事实、`versions` 三组证据并列；拒绝留痕走 `commit_or_rollback` + `trace_write_rejection`（阻断与零写入拒绝分开）。用例：MP-T4 三组阻断各断言「外部效果为零」（基线 1 行不变，非恒真的 `==0`）、C12 第一组双目标独立。需求进 `openspec/specs/delivery-dispatch/`，支持矩阵 §13 记 0 Supported。归档时 HTTP 写端点按当时 ADR-0009-B 保持 planned（已被 ADR-0011 取代）。本仓没有渠道调用点，`prepared` 不等于已送达 |
| p2 / p4 / p5 / p6 剩余项 | 未开始 | 均为真实环境对照/出口证据类 |
| p3 / p7 | 任务全勾、未归档 | 6 个 capability 尚未进主线 `openspec/specs` |

## 5. 接口约定（已冻结，实现不得擅自偏离）

- **CLI 写命令的通则（2026-11-30 起）**：已宿主化的 `import` / `link` / `observe` / `draft` /
  `send` / `correct` 与 `member` / `operator` 两组一律 `[--descriptor <描述文件>]`（缺省
  `$BOD_HOME/host.endpoint.json`），**不接受** `--db` / `--company` / `--as`——库由宿主决定、
  公司由宿主的本机主体解析、主体不接受请求自报。没有宿主时回 `BOD_HOST_UNAVAILABLE`，
  且**不创建库、不写描述文件**。仍未宿主化、照旧写 `--db` 的九条：`upload`（无 HTTP 端点）、
  `import-git`、`send-check`、`send-reconcile`、`dispatch`、`dispatch-check`、`deploy-correct`、
  `delegate`、`delegate-revoke`。
- `bod tracking draft --id <跟踪项> --key <幂等键> --purpose <用途> [--descriptor]`
  `--target <客户>:<环境>[:<部署单元>]`（恰好一个）
  `--recipient <收件人>`（可重复；**字段缺省**取目标客户 ID，**显式空列表**由存储层
  `DRAFT_RECIPIENT_REQUIRED` 拒绝——命令行的「没写 `--recipient`」就是后者）
  `--reference` / `--gap`（可重复）
  `--text <正文>`（缺省用规则摘要）`--correlation` / `--decided-at` / `--json`。
  错误码：`DRAFT_PURPOSE_REQUIRED` / `DRAFT_RECIPIENT_REQUIRED` / `DRAFT_EMPTY_ENTRY` /
  `DRAFT_NO_EVIDENCE` / `DRAFT_TRACKING_CLOSED` / `DELIVERY_TARGET_NOT_IN_TRACKING`。
  幂等：同键同载荷重放返回首次结果；同键异载荷拒绝；同内容不同键只留一行。
  副作用：只写 `delivery_drafts` + 审计 + 回执；`outbox_deliveries` 行数不变。
- `link` 的 `--target` 是「确保存在」；`observe` / `draft` 的 `--target` 是「事实发生在哪」，
  目标不存在报错并给 `link` 命令——不凭一条观察或草稿建客户记录。
- `link` 必须有 `--expected-version`（读-改-写闸门）；`observe` / `draft` 没有（只追加）。
- `authorized` 恒 0，不提供 CLI 开关；主体不提供 `--as` 覆盖。
- `bod tracking send --id <跟踪项> --draft <草稿 ID> --key <幂等键> [--descriptor]`
  `--text-revision <已审修订> --evidence-revision <已审证据修订> --target-channel <渠道标识>`
  `[--correlation] [--decided-at] [--json]`。只登记意图，无渠道调用；`delivery_status`
  恒 `unknown`。重验点 `send-check --intent <意图>`；对账 `send-reconcile --intent <意图>
  --result unknown|not-dispatched`，不接受 `delivered`。
- `send` 的稳定码：`SEND_DRAFT_NOT_FOUND` / `SEND_REVISION_MISMATCH` /
  `SEND_DRAFT_PENDING_REVIEW` / `SEND_EVIDENCE_MISMATCH` / `SEND_EVIDENCE_CHANGED` /
  `SEND_NOT_RELEASE_OPERATOR` / `SEND_CHANNEL_REQUIRED` / `SEND_TRACKING_CLOSED` /
  `SEND_INTENT_NOT_FOUND` / `SEND_INTENT_STATE` / `SEND_BLOCKED` / `SEND_RECONCILE_RESULT_INVALID`。
  `SEND_BLOCKED` 专指「出站前重验不通过、本次已改状态并写了 `block-send`」；
  它不进拒绝留痕，因为同一次阻断记两条会让读的人以为被拒了两次。
- 拒绝路径先提交状态变更再返回错误：否则「转待重审」会被 UnitOfWork 析构回滚。
- HTTP 五条写端点（imports / links / drafts / observations + corrections）已 `served`（3.x，ADR-0011）；
  CLI 动作码值域 `link-source` / `draft` / `send`，`send` 要求 Release；`observe` 无契约动作码，不造新码。
- 回执里的 `replayed` 是契约字段，不能省：「全新提交但关系本来就在」（`appended=false`）与
  「同键重放」在结果上长得一样，没有它调用方只能猜。
- `bod member add|remove --project <项目> --principal <主体> [--kind user|agent]`、
  `bod operator add|remove --principal <主体>`，均 `[--descriptor]`。管理权不足是 **403
  `BOD_SCOPE_DENIED`**（不进 `write_failed` 的 422 兜底：这一档说的是「你是谁」，改请求改不出来）；
  审计语境（`correlation_id` / `decided_at`）由宿主取当下，**请求里没有这两个字段**；
  停用不带请求体，主体只从路径取。
- 冷启动：`bod serve --db <库> --bootstrap-admin`，布尔开关、不收主体参数、**无 HTTP 路由**；
  公司范围 `ManageScope` 授给本机账户，已有生效的公司级管理权即拒
  `BOD_BOOTSTRAP_ALREADY_INITIALIZED` 且宿主不启动；审计与授权同一 SAVEPOINT。

### 宿主控制面端点（仅本机回环，Bearer 会话密钥）

从旧档（`docs/project-engineering-file.md`，2026-11-22）并回来的一节：新档改写时漏了它，
而这几条是真实契约，不该随旧档一起丢。

| 端点 | 契约 |
|---|---|
| `GET /_bod/health` | 宿主就绪状态；无鉴权（仅本机） |
| `GET /_bod/events` | SSE；游标优先级 `Last-Event-ID > ?cursor= > 已持久游标 > 从头`；事件名白名单净化；`resync` + `retry`；查询串带令牌直接 401 |
| `GET /api/v1/delivery-tracking/{id}` | served：Bearer + 宿主装配主体；四阶段判定（主体 → 立场 → 目标粒度 → 投影）；主体未装配 401 `BOD_API_DENIED`；不可见与不存在同答 404 `BOD_NOT_FOUND` |
| `/api/v1/delivery-tracking`（含 `imports` / `links` / `drafts` 等子路径）、`/api/v1/delivery-observations`、`/api/v1/delivery-send-intents` | 切片 1 起 served（ADR-0011）；主体由宿主装配，**请求不得自报** |
| `POST|DELETE /api/v1/projects/{id}/members[/{principal}]`、`POST|DELETE /api/v1/release-operators[/{principal}]` | served（5.3）；管理权不足 403 `BOD_SCOPE_DENIED`，零行零审计 |
| `/api/v1/workbench`、`/api/v1/feedback-receipts` | 列表读与待决投影已 served（切片 1 / 4.x）；feedback 一族仍按 P8 的 Non-Goals 排期 |

具体子路径与字段以 `ROUTES` 为准，`verification/openapi.json` 是它的黄金快照——
契约改动必须同时重生成并过 `openapi_contract`。

## 6. 已知风险

- ~~前四条写命令都不判项目成员资格；`release_operators` 无生产写入者，默认无人能发~~
  **已闭环（2026-11-30）**：宿主写路径统一过 `delivery_write::admit_existing_tracking` →
  `access_record`（§34.12 `Submit`），缺成员资格答 `BOD_NOT_FOUND`（可见但缺权按规格不枚举存在性）、
  非成员导入答 `BOD_SCOPE_DENIED`；成员与发布操作人已有生产写入者
  （`bod member` / `bod operator`，5.3），第一个管理者由 `bod serve --bootstrap-admin` 一次性授权（2.0）。
- 无渠道账号登记表与真实渠道调用点：「账号」只核对稳定渠道引用，不重验凭据有效性；
  发送状态与渠道送达之间没有可查证桥梁。
- ~~无单实例写锁 / running epoch~~ **已闭环（切片 1 / 1.x）**：`bod serve` 取写租约 + running epoch，
  同一库第二份写宿主被拒，宿主僵死后可接管；CLI 写命令只经宿主，不再直开可写库。
  **剩下的风险换了位置**：宿主本身是单点——它没起，所有写命令只能等（这是 ADR-0011 的代价，不是缺陷）。
- `acceptance` 已接入判定（2026-11-24，`acceptance_known`）；**意图侧仍不绑定验收条件**：
  `delivery_targets` 只有 INSERT、没有更新路径，写出来是无法触发的守卫。
- 迁移号：021 **作废**（022—026 已占，新写会乱序应用）、022 草稿、023 发送意图、024 更正、
  025 委任、026 意图目标绑定、027 归 p10、**028 归 p9**（缺口/代次/协调运行/档位四张表）；
  不改已发布的 016/017/020/023（checksum 漂移会把旧库判成损坏）。
- **加列不幂等**：`open` 每次重放全部脚本，`ALTER TABLE ADD COLUMN` 第二次打开即报
  `duplicate column`。需要加列时只能另建一对一表（017/026 都是这个形状），不要试图改列。
- 意图与绑定分两行写（026）：存在「意图在、绑定缺」的组合，出站前按 `SEND_TARGET_UNBOUND`
  阻断；对账不看绑定（登记的是渠道侧结果，与发给谁无关）。
- 7.10.9 handoff 抖动判据、7.10.11 `host_guard_e2e` 10061 根因均未闭环。
- 迁移检查只验「登记的表在不在」，不验「多建了未登记的表」。
- CI 红灯成因曾为浅克隆与 `docs/` 移出仓库；本机链接器 LNK1104/LNK1201 属抖动，
  判据是「同代码一绿一红」+ 目标文件不存在，按单调重试处理，不 clean。

## 7. 待办

**当前主线（切片 1）**：① 5.1 余两条宿主化（`deploy-correct` 照 `tracking_writes.rs` 的模子迁；
`upload` 要先补 HTTP 端点，留末位）；
② 5.2 只读子命令改 `open_existing_readonly`（缺库报错不建库）；③ 6.x 桌面 Vue
（动手前先修 CR-004/005：缺读端点、`DecisionItem` 缺字段）；④ 7.x 出口验收
（V01 双客户夹具、T04 两处注入失效、T05/C03 更正三态、支持矩阵补切片 1 行、出口报告）。

**P8 时代的存量待办**（未因切片 1 失效，但排在主线之后）：

1. `4.3` 只读接入权限边界：先定「只读凭据」的主体模型，再谈登记来源/禁止部署通知。
2. `7.2.2` 更正通知与失败重试（先有渠道适配器）。`6.1 / 6.2` 已收口（CLI 面）：
   观察乱序按业务时间取决定性证据、回滚同事务追加 withdraw 更正且 `cor-` ID 去重；
   P8 当时把 HTTP 写入口按 ADR-0009-B 留 planned；该决定已被 ADR-0011 取代，落地见 `s1-zero-agent-workbench`。
   `7.2.3` 已补真库用例（当前结论待重评 + 原签署不改写 + 下游 pending），并如实记下
   「已外发」只能表示为已受理意图 + outbox 行。`6.3` 七场景端到端已勾选，
   其中场景 2 的 spec Scenario 缺口已补进 delta——不能靠「近似对应」凑数。
   `3.5` 的拒绝留痕已落地（`for_rejection` + 事务外补写 + 八条写命令接线），
   但总项**仍不勾**：`POST /delivery-tracking/imports` 等仍是 planned，§34.12 主体判定未做。
3. 渠道适配层与账号登记表：补齐后 `send-check` 才能从「重验点」变成真正的出站点。
4. 出 `exit-evidence.md`、支持矩阵起评、归档 p3 / p7 / p8。
5. ADR-0007 签署（人工决定，不代签）；签署后再收紧写入侧成员闸门。
   3.6 的 B1–B5 已全部落地并勾选，**不再列为待办**：主体来源由宿主取本机 OS 账户，
   `delivery_read_e2e` 用真 TCP 证明了装配、目标过滤与自报头无效。

📦 下次工程卡
- 本次已交付：P8 4.1 / 4.2 —— `delivery_coverage` 两条入口规范化层、5 条用例、
  I-72 从 planned 转 implemented；4.3 因缺「只读凭据」主体模型未做；
  随后补 C12/C13 用例并勾选 7.4.1/7.4.2；再落 7.2.1 更正对象（迁移 024）；
  随后收口 7.5.3 总项（五条 CLI 入口齐）；再落 7.3 观察委任（迁移 025，
  `delegate` / `delegate-revoke` / `observe --delegation`，stale/unknown 对外投影）。
  随后补 7.2.3 唯一来源撤回用例与 3.5 跨域同事务回滚用例（原答复/签署不改写、
  当前结论待重评、下游 pending；跨域失败时观察/审计/回执一起归零）。
  随后核实 3.6 的 B1–B5 已全部落地（旧记录误写「没有生产入口调用 with_delivery」），
  据实勾选并纠正 tasks.md / design.md 的过期表述；ADR-0007 签署仍独立挂着。
  随后补 6.3 的 §39.25 七场景端到端用例（真实二进制 + 真库，逐条映射 spec Scenario；
  场景 2 原先无对应 Scenario，已补进 `delivery-tracking` delta）。
  再补 3.5 的拒绝路径留痕：`AuditEvent::for_rejection` + `SqliteStore::record_write_rejection`
  在业务事务之外补 `denied`，CLI 抽 `commit_or_rollback` 壳 + `trace_write_rejection`，
  接线八条写命令；无稳定码的故障不记拒绝，`allowed` 事件拒收，留痕失败只告警。
  本轮（2026-11-23 晚）两件：① `send-check` / `send-reconcile` 接线，并把「阻断」从
  「拒绝」里拆出来（`SEND_BLOCKED`）——两件事共用一个码时，补与不补 `denied` 都会错；
  ② 6.2 回滚自动追加更正：只对 outbox 已出站（`dispatched`/`confirmed`/`unknown`）的
  最新答复追加 `withdraw`，`prepared` 不追加（出站前重验先挡），原因固定文本 + `cor-` ID 去重，
  原答复/证据/意图逐字未改，`correction_id` 出现在 CLI 输出里。
  任务 59 勾 / 4 未勾（3.5 / 4.3 / 7.2.2 / 7.7.4）。工作区未提交。
  **2026-11-24 第三件**：7.5.3.6 意图绑定目标（迁移 026 一对一绑定表 + 幂等回填 +
  `SEND_TARGET_UNBOUND` / `SEND_TARGET_MISMATCH`）。**先按 ADD COLUMN 写被冒烟用例挡下**
  ——`duplicate column name`，017 早已写下这条判据；改成关联表后复合外键替代触发器，
  原风险 R11 作废。新增 4 条 `store::tests::send` + 2 条 `delivery_send` 单测，
  冒烟由红转绿；全量 **1584/0**（55 二进制），migration-check 25 脚本 / 72 表。
  任务计数不变（7.5.3.6 是新插入的子项，不改变总项勾选状态）。
  **2026-11-24 第四件**：阶段 3 的读侧——三证并列投影 `delivery_evidence` +
  `SqliteStore::delivery_evidence_view` + `bod tracking evidence`。先把待决项
  （验收证与目标怎么对齐）定下来：给 `acceptances` 加列不可行（迁移重放 + `ALTER` 不幂等），
  新建绑定表需要 MP04 的目的地授权（未批），故采用「项目 + 环境」对齐规则，
  同项目同环境多目标时报 `ambiguous` 并列候选、不挑一个。由此得到硬结论：
  验收证不满足 §15 的「可唯一恢复」，正式分发不得拿它当目标绑定（缺口留在 7.1 映射表）。
  送达证经「意图 → 026 绑定表 → 出站台账」两跳唯一恢复；只有回滚观察时部署证判 `absent`。
  新增 12 条用例（模块 4 / store 5 / send 1 / CLI 2），全量 **1596/0**（55 二进制）。
  **2026-11-24 第五件（无代码改动，只有实测与批复）**：① 量清 7.7.4「双开」的真实后果——
  8 路同键并发只追加 1 条观察、4 路 CAS 只有一胜、不同键 8 路全落无 BUSY，
  结论是**数据一致性已成立**，缺的是写者归属与 epoch（风险描述据此改写，判定不改）；
  ② p10 阶段 0 四问全部批复（Read / 027 新表与 `(scope_key, permission)` / `project_owners` /
  通道=部署），写进新建的 `openspec/changes/p10-multi-project-delivery/design.md`（D1–D4 + 落地顺序）；
  ③ **更正自己写错的一条**：scope 级撤权不是「与 020 按 revision 合并」，
  020 是全撤水位，合并会把局部撤权放大成全局拒绝。
- 下次回来做什么：**V1.3.4 已审视并出规划（`docs/reports/v134-spec-review-and-plan.md`）**。
  两条线可并行，**但 p9 侧必须先定案再动代码**：
  **p9 线（V1.3.4 §4.1 + §16）的定案四件**：① 迁移号 `021` 作废改 `028`
  （`MIGRATIONS` 是硬编码升序数组，022–026 已占；`migration-check` 不查顺序，拦不住）；
  ② A-T1/A-T2 归位到 p9（现 p9 proposal 说留 p10、p10 没接、p9 tasks 6.4 又自列，三处矛盾）；
  ③ 定「组织代次」主体粒度（建议团队级，`work_package_states` 是包×修订，按它算 A-T1 说不清）
  + `coordination_runs` 字段（§16 六项记录全挂在它上面，规范与架构都没定义这个对象）
  + `Snapshot` 字段清单与归属（类型放 core、装配放 app；core 现在完全不认识交付域，属新增而非搬移）；
  ④ p9 `tasks.md` 按 §4.1 三组件重排（现 6 组按 v1.0 能力切，规格来源还标着 v1.0）。
  之后才是 B1 `coordination_runs` → B2 研判三分支 → B3 复用 `collaboration_plan` → B4 协调 CAS → B5 §16 三条用例。
  **2026-11-24 进展：阶段 A 四件 + B1 已完成**（A1 改号 028、A2 A-T1 归位、A3 定 D7–D11、
  A4 tasks 按三组件重排；B1 = 迁移 028 + `coordination_run` 模块 + 读写层）。
  下一次从这里接：**B2 任务研判**（`bod-core::coordination` 快照 + `assess` 三分支），
  或先做 1.5 `store/gaps`（缺口表 029）——两者都不依赖对方，但 1.8 代次提交要等 1.1 的
  「推进型写入点清单」。
  **p10 线（已批复，不被 p9 卡）**：阶段 1 的迁移三件——**顺序不能颠倒**：
  ① `027` 的 `project_owners`（复合外键指向 `project_members`，保证「负责人先是成员」）；
  ② `1.3` 通道策略 + 目标/目的地授权记录（审批人 FK 到 owner，这是 MP04「有权审批者」的落点）；
  ③ `1.2` 分发意图表，通道 CHECK 只含「部署」（单向门：ALTER 改不了 CHECK）；
  ④ `1.4` 旧目标/旧意图的回填判据（哪些阻断、怎么解除）。
  之后才是阶段 2 的 `dispatch` 写命令。
  其余挂着的：`3.5` 总项不勾（差写端点与 §34.12）；`4.3` 只读凭据主体模型；`7.2.2` 渠道适配器
  （需账号登记表）；`7.7.4` 双 CLI 锁（**实测已证明数据一致性成立，只是写者归属与接管缺**，
  优先级下调，见 tasks.md 7.7.4 的三条实测）。
  **回访触发条件**：出现真实渠道适配器、或任一写端点从 planned 转 served 时，
  回来重跑七场景映射并更新支持矩阵第 4 行。
- 需带来的材料：当前代码、`project-engineering-file.md`；本轮读数 `audit_log` 18/18、
  `store::tests::audit` 7/7、`delivery_tracking_cli` **62/62**、`store::tests::send` **14/14**、
  `store::tests::evidence` **5/5**、`delivery_evidence` 模块 4/4；
  全量 **1606/0**（55 二进制，+10），fmt/clippy clean，migration-check **26 脚本 / 73 表**，
  reach 新增不可达 0，openspec 22 passed，verify-index G-50 PASS。
  **2026-11-24 第七件（V1.3.4 阶段 A + B1）**：① 四项定案写进 p9 `design.md`（D7 代次主体=工作组、
  D8 `coordination_runs`、D9 快照归属 core、D10 复用 `collaboration_plan`、D11 无法加列）；
  ② **发现并纠正一处会直接失败的旧计划**：原打算给 `work_package_states` 加四列，但
  `open` 每次重放全部脚本、`ALTER ADD COLUMN` 不幂等（`026` 已踩过），改为独立表；
  ③ 迁移 028 只建 `coordination_runs`，四条**具名** CHECK 把 §16 的互证写进库层
  （请求调整 ⇔ 规划调用≥1；被拒⇒代次不前移；提交⇒代次不倒退；被拒必有原因）；
  ④ 模块 `coordination_run` 9 条用例，含「绕过应用层直接打 SQL 仍被具名 CHECK 拦住」。
  **2026-11-24 三件**：① 出站重验补「通道绑定」——意图记的通道必须在出站台账上有对应条目
  （新稳定码 `SEND_CHANNEL_UNBOUND`；对账路径也从「意图不存在」改判为它）；
  ② `acceptance` 接入判定（`CoverageInput.acceptance_known` 排在首位），
  修掉「列注释说空串必然待核实、实现根本不看」的不一致；
  ③ 7.5.3.6 意图绑定目标（026 一对一绑定表，`SEND_TARGET_UNBOUND` / `SEND_TARGET_MISMATCH`）。
  **2026-11-24 第六件（V1.3.4 审视，无代码改动）**：① §16 要求的六项记录，代码现状是
  **2 有 / 2 部分 / 2 无**——有认领；部分有触发证据修订（仅交付域）与提交结果（无协调级聚合）；
  **无**研判分支（六分支中英文零命中）、规划调用次数（无「一次协调运行」对象）、
  组织代次（库里的 `generation` 是工作项/队列代次，不是组织代次）；
  ② 三个「重构而非新建」的机会：`collaboration_plan`（1279 行**孤岛**）已有 `PlanInputs::digest`
  / `admit` / `PlanChange` 四差量 / 「有在途 Run 拒就地改」，是组织调整规划的大半；
  `impact_revalidation`（1308 行，可达）已有 `ChangeTrigger→ImpactAssessment→RegionStatus`
  与「推测边不参与确定受影响」，是局部重验的大半；
  ③ 孤岛读数：bod-app **101 模块 / 79 可达 / 8 仅测试 / 14 孤岛（16275 行，13.9%）**，
  其中 `staff_continuation`(2297) `history_continuity`(1849) `continuation_card`(1439)
  `scope_boundary`(1278) 四个就在「换人/接管/接续」域，与「项目协调→接管」重叠
  （`xtask reach --crate bod-app`）。
  **2026-11-24 第八件（V1.3.4 阶段 B2：任务研判）**：① 新增 `bod-core::coordination`
  （1278 行，含 17 条用例）：`CoordinationSnapshot` 纯值 + `TaskAssessment::assess`，
  `Fact<T>` 三态（Known/Missing/Unknown）把「查过没有」与「没查」分开；判定顺序固定
  （缺事实→待决；无现任→移交；能力→授权→独立性→容量→依赖→预算命中即停；全适格时按证据差量
  选直接处理或局部重验）；② **裁决一处任务文本矛盾**：tasks 2.2 原写「只落三分支」，
  与 2.3／规格 REQUIREMENT／A-T2 冲突，按 `ActionWiring` 三档改为「判定成立 ≠ 下游可执行」，
  并把分歧写进 design D12（四）；③ **新定一条判定**：预算耗尽不得变成请求调整（改组不改预算归属），
  走待决；④ 记一条硬边界：B3/B4 接线前 `coordination_runs` 无法合法记录 `request-adjustment`
  运行（`028` 要求该分支 `planning_calls >= 1`），不写自相矛盾记录；
  ⑤ **发现 B3 与 B4 无法分开发布**：新增 app 模块若只被用例引用会成为「新增不可达」，
  `reach --check` 直接退 1，故 `ReorgPlan` 要么就地扩 `collaboration_plan`（保持其 orphan 状态），
  要么与 B4 装配同批接线——推荐后者。
  读数：`cargo test -p bod-core coordination` **17/17**；`-p bod-core` **88/88**；
  全量 **1623/0**（56 二进制，+17）；fmt/clippy clean；migration-check **26 脚本 / 73 表**；
  reach（bod-app）新增不可达 0、退化 0；`reach --crate bod-core` → 可达 6 / 孤岛 1（`coordination`，
  1278 行，18.6%）；openspec **22 passed**；G-50 PASS。
  **2026-11-24 第十六件（P9 4.5a：规划候选来源与「判不了」三态）**：① 候选枚举源定
  `project_members`（active=1、本项目）——不取 `members`（公司级身份≠能接本项目工作），
  不取 `grants`（许可是过滤项，`store::revoke` 先后撤两者，中间那一瞬正好是「许可还在、
  成员资格已撤」）；② **四类事实里能力没有库内来源**（`invocations` 带 adapter 却没有主体列，
  `agent_org_metadata` 只有汇报线，`adapter_capabilities` 无主体维度），如实报 `Missing`，
  不拿「别的包用过哪个适配器」推；③ **两态字段说不出「判不了」**：折 false ⇒ 假话
  「没有合格候选」，折 true ⇒ 选出没核过的人（已写新修订、已走代次），故四项改 `Fact`、
  `meets` → `Eligibility{Eligible/Ineligible/Undetermined}`，有 Eligible 时判不了的人不参与竞争；
  ④ 删 `assigned_elsewhere`（与容量同源，两个布尔值只会互相打架）；⑤ `PlanningCandidates`
  带出 `project_id`，`ReorgInput.scope` 必须取它——按包键比 `contains` 恒假，不报错只让
  所有候选恒不合格。
  读数：`coordination_facts` **36/36**（28+7，另把只读边界用例从 7 张表扩到 8 张并在同一循环里
  调候选装配）；`collaboration_plan` **32/32**（27+5）；全量 **1703/0**（55 二进制，+12）；
  migration-check **28 脚本 / 76 表**（无新增迁移）；reach 新增不可达 0 / 退化 0
  （「改善 1：collaboration_plan」仍是类型引用造成的假象，基线未更新）；openspec **22 passed**；
  G-50 PASS；fmt/clippy `-D warnings` clean。
  **三条代价，照实写**：能力缺口驱动的移交在装配侧恒 `Blocked`；`project_members` 全仓
  **只有撤销方没有授予方**（生产写入仅 `store::revoke` 的 `SET active = 0`），纯 CLI 库上候选恒空；
  无授权记录是 `Missing` 而非「明确没权限」。任务 **27/46**（4.5 拆 a/b）；**未提交**。
  **2026-11-24 第十五件（P9 4.2—4.4：四道围栏与同事务留痕）**：① **四道围栏一道都不需要新表**——
  证据围栏用 `coordination_gaps.last_seen_revision`（缺口行本就记着最后一次看到时是哪一版），
  业务修订围栏用 `work_package_tiers.revision_id`（与 `ensure_current_revision` 同列同义），
  授权围栏用 `CoordinationFactsPort::dispatch_standing`（研判口径开窄口，不复制判定）。
  ② **否掉「闭包里写 Ok(())」的授权复核**：`recheck` 闭包可被写成空实现，「提交前重验」就只是口号。
  ③ **保存点**：被拒时「权威状态一行不写 + 运行记录必须写」只有保存点能同时满足；成功路径的记录
  必须在**保存点内**，第一版写在 `RELEASE` 之后被用例当场抓出（组级行留下了）。
  ④ 三条口径：围栏只管「要写」的路径；只有 `StoreError::Generation` 算「被拒」（故障记成 rejected
  会让后来者把「库坏了」读成「建议过期」）；`RunError` 让整条事务失败。
  ⑤ 顺带把运行记录的 generation 从 u32 改为 u64（与 `latest_generation` 对齐）。
  读数：`store::tests::generations` **21/21**（12+9）；全量 **1691/0**（55 二进制）；
  migration-check **28 脚本 / 76 表**；reach 新增不可达 0 / 退化 0（「改善 1」仍是假象，基线未更新）；
  openspec **22 passed**；G-50 PASS；fmt/clippy `-D warnings` clean；**无新增迁移**。
  **边界**：提交层有唯一入口 `commit_regroup_with_run`，但调用方只有用例——CLI 入口未接（新增 4.5，
  卡在「规划候选从哪来」没有库内口径），所以「改组已经会被记录」仍不能说。
  （4.5 的候选来源已由第十六件解决，拆为 4.5a/4.5b；入口本身仍未接。）
  **2026-11-24 第十四件（P9 4.1c：能力事实，路线 B）**：① **修正上一件自己的估计**——
  估「两条迁移」，实际**一条都不需要**：`handoff_snapshots.level`（写入点 `handoff_snapshot.rs:697`）
  与 `invocations.adapter_id` 都是已有生产路径的真实记录，缺的不是表而是把问题问对
  （问「现任是哪个适配器」无人能答，问「现任在哪个执行环境里跑」有记录）。② `Capability`
  改形为 `Sufficient{adapter, observed_at_ms}` / `Expired{adapter, slot}` /
  `Insufficient{adapter, missing_capability}`，**删掉 `declaration_revision`**——
  `adapter_capabilities` 是 upsert 覆盖，从没记过「第几版」，留着只能填假值。
  ③ 三条阻塞的回应：执行环境←`invocations` 最近一条（无 → `Missing`）；所需保证←
  交接等级→`RequiredGuarantees::for_handoff`（无快照 → `Missing`，**不许当 L1**）；
  修订号→不假装有（审计改引用 `observed_at_ms`，取最旧一份依据）。④ **实测踩坑**：
  `Guarantee::SessionRecovery` 的**槽名**是 `recovery`、它自己的名字才是 `session_recovery`，
  按后者查永远查不到声明，每个 L3 包会静默判成 `Unknown`（不报错，像数据没配）。
  ⑤ 请求新增 `now_ms`：装配不读系统时钟，过期判据必须与调用方同刻。
  读数：coordination_facts **28/28**（+8）、`-p bod-core coordination` **17/17**、
  全量 **1682/0**（55 二进制）；fmt/clippy clean；迁移 28/76；reach 新增不可达 0 / 退化 0；
  openspec 22 passed；G-50 PASS；任务 **23 / 44**。
  **边界**：用例里能装出全 `Known` 快照，真实库取决于有没有调用与交接记录——
  **没有交接记录的包能力永远 `Missing`，研判只能 `Pending`**；A-T1 仍须 6.4 在真实夹具验证。
  **2026-11-24 第十三件（P9 4.1a/4.1b：事实装配端口与独立性口径）**：① 新建
  `crates/bod-app/src/store/coordination_facts.rs`（`CoordinationFactsPort`，只持 `&Connection`，
  类型上写不进去）：4.1a 装项目归属 / 组织代次 / 认领 / 授权 / 预算 / 容量 + 依赖，
  4.1b 补独立性。② 4.1a 四条新口径：现任主体=认领者否则被指派者；`claim_id`=`issue:{包}#{租约令牌}`；
  授权只认 `Dispatch` 且撤权按水位（不从 `active=0` 反推，`020` 已写明会偏旧）；
  容量两级（agent 优先退 work_package）且两级占用分别数，缺行 `Missing`、上限 0 即饱和。
  ③ 4.1b 查出 D13 的「包→成果→接受两跳」是错的：`acceptances.work_package_revision` 就是
  `work_package_revisions.revision_id`，该表直接带 `issue_uid`（一跳）；反之经 `artifacts`
  找包走不通（成果表无工作包列）。冲突只认自产自验（`actor_id = produced_by = 现任`），
  现任评审同伴不算冲突（I-51 已拦 agent 自批，库里能留下的只有人类自批与绕过应用的写入）。
  **能力判为「本库装不出来」**（三条：现任与 `adapter_id` 无映射、本包所需保证无登记处、
  声明无修订号而 `Capability` 三变体都带 `declaration_revision`），返回 `Unknown` 而非 `Missing`；
  两条解法（加声明修订表 / 改类型）待裁决，写在 design D18 二。④ 1.11（`031` 认领代次快照）
  复核后改期：`accept()` 签名里没有租约，`031` 现在只有写者没有读者。
  读数：coordination_facts **20/20** + 模块内 1 = **21**；全量 **1674/0**（55 二进制）；
  fmt/clippy `-D warnings` clean；migration-check 28 脚本 / 76 表；reach 新增不可达 0 / 退化 0
  （「改善 1：collaboration_plan」仍是口径假象，基线未更新）；openspec 22 passed；G-50 PASS。
  任务 **22 / 44** 勾选；**A-T1/A-T2 仍过不去**，但 `assess` 缺项已收敛到「恰好只剩 capability」
  （用例逐字断言，多一项少一项都红）。
  **2026-11-24 第十二件（P9 1.7/1.8/1.9：组织代次）**：① 迁移
  `030_organization_generations.sql`：`organization_generations`（键 `(公司,项目,代次)`，
  追加式两触发器，`generation >= 2` 且 `previous_generation = generation - 1` 具名 CHECK，
  五个 `gap_*` 列对 `coordination_gaps` 建**复合外键**——代次必须由真实缺口触发）+
  `work_package_tiers`（**一包一行**，PK `issue_uid`；`revision_id` 是当前业务修订指针，
  可空 = 从未改组）+ `AFTER INSERT ON issues` 播种触发器 + `INSERT ... WHERE NOT EXISTS` 幂等回填。
  ② `store/generations.rs`：六型 + 六方法，`commit_regroup` 是**唯一**能前进代次的入口；
  顺序「校验 → 关缺口 → 写组级行 → 写包侧行 → 提交前复核」，复核失败整条回滚。
  ③ **一处不照字面做**：1.8 写「无差量返回 `None`」，实际是四值枚举
  `Continuing/Blocked/Advanced/Replayed`——`None` 会把「不需要改」与「改不了」合并（D10 禁止）。
  ④ **B 类四条守卫只落一条**：`upsert_work_package_state` 按修订比对（`StaleRevision`）；
  另外三条缺的是「调用方声明的代次」这份数据（`leases` 无代次列、加列不可行），
  登记为 1.11 待办 + `031`。不接比接一个恒真比对的假守卫更好。
  ⑤ **reach 报「改善 1：collaboration_plan 已接线」——这是口径假象**：`store/generations.rs`
  引用了它的类型，而该模块自身只有用例调用。基线**未更新**，避免把假象写成已接线。
  读数：`store::tests::generations` **12/12**；全量 **1653/0**（+12）；fmt/clippy clean；
  migration-check **28 脚本 / 76 表**；reach 新增不可达 0 / 退化 0；openspec **22 passed**；G-50 PASS。
  **2026-11-24 第十一件（P9 1.5/1.6：缺口表与读写）**：① 迁移
  `029_coordination_gaps.sql`：按 design D14 建表（逻辑键即主键）+ 5 条具名 CHECK
  + 索引 + **两条具名触发器**（`coordination_gaps_no_reopen`：已关闭不得回到 `needs-*`；
  `coordination_gaps_superseded_is_terminal`：`superseded` 是终态）。触发器不是为了好看：
  用例里有一条**绕过 store 直接打 SQL**，证明库层也拦得住。
  ② `store/gaps.rs`：六个类型 + 五个方法，写入全在 `UnitOfWork` 上；三处取舍写进模块头
  （写入必须与触发它的提交同事务；`resolve_gap` 的证据修订用 `Option<i64>`，否则
  「没有依据」无法表达、规格要求的拒绝路径测不到；终态倒退交给库层）。
  ③ `open_or_touch_gap` 的语义定死：同键只前进 `last_seen_revision`（取 `max`，迟到不回退），
  **不改状态**；已关闭的缺口被再次触发返回原行（`inserted=false`）而不是重开——
  规格要求的「重新出现新建一条」必须由调用方换 `window_key` 来做，库里不猜。
  ④ 登记：`store.rs`（模块 + `MIGRATIONS` + `MIGRATION_NAMES`）、
  `StoreError::Gap` 四处同步（枚举 / `as_code` / `rejection_reason` / `Display`）、
  `xtask` 的 `MIGRATION_TABLES`、表数断言 73 → 74、复开用例扩到 029 且断言新表为空。
  读数：`store::tests::gaps` **6/6**；`store_core` 9/9；全量 **1641/0**（56 二进制，+6）；
  fmt / clippy `-D warnings` clean；migration-check **27 脚本 / 74 表**；
  reach 新增不可达 0 / 退化 0；openspec **22 passed**；G-50 PASS。
  本机 `LNK1104` 这次命中 6 轮且每次不同 target，**改为逐目标串行链接**
  （`cargo test -p bod-app --test <name> --no-run -j 1`，48 个目标零失败）后一次跑绿——
  这条比「无脑重试」更省时间，已写进记忆。
  **2026-11-24 第十件（P9 1.1 写入点清单 + 1.2 缺口键冻结 + D13 更正）**：
  ① **自我更正 D13**：上一轮判「容量与工作包级依赖**无来源**」是错的——只按表名搜了
  `capacity`/`dependency`，没查同义字段。真来源是 `budget_limits(dimension='concurrency',
  scope_kind='agent'|'work_package')` 给上限（`get_budget_limit` 已有）+ `work_queue` 的
  `state='running' AND lease_owner=?` 给占用；依赖是 `work_package_states.blockers`
  （`apply_verification_failure` 写入 `验证失败：…`）。**「补两条事实源、各起一条迁移」的计划作废**，
  029/030 仍留给缺口与代次。两条口径：上限缺行判 `Missing`（不得按 `u32::MAX`）、
  `blockers` 不专指上游依赖（输出须原样带出 blocker 文本）。
  ② 新建 `openspec/changes/p9-adaptive-collaboration/write-points-inventory.md`：生产代码
  **38 条** `UPDATE`（A 写 tiers **0** / B 读 tiers 守卫 **4** / C 不适用 **34**，逐行理由），
  用例内 27 条单列并说明为何排除；三条口径（`issues.generation` 是规格代数、`work_queue.*_generation`
  是队列代数、交付域只认 `resource_version`）；三条发现（`put_queue` 无 CAS 靠 `BEGIN IMMEDIATE`
  成立且前提必须写下来、交付草稿四条无守卫状态直改、B 类四条是唯一的旧代次入口）。
  ③ design **D14** 冻结缺口表：名 `coordination_gaps`（原 `delivery_gaps` 名不副实）、
  逻辑键即主键、五态 ASCII 取值、四条具名 CHECK、五态转换闭集、`window_key` 语义（库不做时间推断）；
  `trigger_source` 的 10 个值与 `TriggerReason::as_str` 逐字一致。
  ④ design **D15** 冻结档位三轴与 `TierConversion` 五枚举（语义层，代码属 5.1/5.2 同批）；
  顺带修掉 D3「`work_package_states` 增 generation」与 D4「档位是 `work_package_states` 三列」
  两处已失效表述（后者的三列**根本不存在**）。
  读数：`openspec validate --all --strict` **22 passed**；本项为纯文档改动，未跑全量测试
  （无代码变更）。任务 **15 / 40** 勾选。
  **2026-11-24 第九件（V1.3.4 阶段 B3：组织调整规划）**：① 就地扩 `collaboration_plan`
  （不新开模块——新模块只被用例引用会被 `reach --check` 判「新增不可达」退 1），
  新增 `PlanChange::Release{package_id, revoked_grants}`（在途 Run 一律拒，与 `InPlace` 同理由）、
  `ReorgOutcome::{Continue, Blocked, Changes}`、`DeltaKind::{Reinforcement, Transfer, Release}`，
  五差量映射写死（design D10「落地」表）；② 四条纪律：选人字典序不引入打分、
  `allow_release` 默认 false（失权不能悄悄变成放弃交付）、修订号没变即空差量、
  **不设「不适用」事实档**（会被用来绕过判定成「永远适格」）；③ **B4 开工前盘点查出一条阻塞**：
  七项事实里**容量与依赖没有来源**（容量上限无表、`artifact_dependencies` 是工件级边），
  故真实库研判必然 `pending` 且 **A-T1 现在过不去**；否决「按默认值装配容量 Available/依赖 Clear」。
  读数：`cargo test -p bod-app --lib collaboration_plan` **27/27**（+12）；全量 **1635/0**
  （56 二进制，+12）；fmt/clippy clean；26 脚本/73 表；reach 新增不可达 0、bod-app
  102 模块 / 80 可达 / 14 孤岛；openspec 22 passed；G-50 PASS。
- 回访触发条件：`host_guard_e2e` 的 10061 再次出现时带 stderr 回来判读；
  写端点转 served 或出现渠道适配器时重跑七场景映射；或用户明确要求提交。

### 2026-11-25 P10 阶段 3：MP-T4 三组阻断、C12 第一组、全量门禁

- **3.1 MP-T4（三类阻断 + 外部效果为零）**：三条用例落在 `store::tests::dispatch`，
  **未改生产代码**——三条路径本来就在（受理期授权链、重验期判定/授权重装、目的地按原绑定比对），
  缺的是可复核的「外部效果为零」。
  `mp_t4_a_usable_channel_without_a_target_grant_blocks_with_no_new_outbound`、
  `mp_t4_an_accepted_artifact_with_a_lapsed_verdict_blocks_with_no_new_outbound`、
  `mp_t4_a_moved_destination_blocks_and_never_rewrites_the_intent`。
  **写法上的关键决定**：夹具里 `outbox_deliveries` 本来是 0 时，`count == 0` 对「正确拒绝」
  和「根本没接线」同时成立，是恒真断言；所以三条都先塞一行基线外发行，再断言**还是 1 行**。
  组三新增的是「目的地被挪走」（`cluster-a` 停授、`cluster-b` 另授）这一支，
  并断言意图上的 `dest_identity` 仍是 `cluster-a`——阻断不得把意图改写成新目的地。
  **「连接器可用」没有独立事实源**：本仓没有渠道调用点，可判定的等价物是
  「通道已声明 + 项目策略 enabled、目的地授予被停用」，用例注释写明这层替换，不声称探测过连接器。
- **3.2 C12 第一组**：`c12_revoking_one_target_leaves_the_other_running_on_its_own_grant`。
  两个目标各有一份部署观察与验证记录（不共用证据——共用时「另一个继续」可能只是被前一个带过去），
  只撤 `t-1` 的授予：`t-1` 被拒且不留意图，`t-2` 照常受理并落它自己的 `cluster-b`，基线外发不变。
- **3.3 全量门禁**（脚本 `tmp/p10-gates.sh`，串行执行）：

  | 门禁 | 读数 |
  |---|---|
  | `cargo fmt --all -- --check` | rc=0 |
  | `cargo clippy --workspace --all-targets -D warnings` | rc=0 |
  | `cargo test --workspace` | **59 二进制 / 1817 passed / 0 failed** |
  | `xtask migration-check` | **31 脚本 / 82 张必需表**，无破坏性 DDL |
  | `xtask reach --check verification/reach-baseline.tsv` | 新增不可达 0 / 退化 0 / 改善 0 / 消失 0；104 模块 / 可达 83 / 仅测试 8 / 孤岛 13（12.5%） |
  | `openspec validate --all --strict` | **23 passed** |
  | `bod verify-index` | **G-50 PASS**（91/92/68，缺失引用 0） |

- **两条踩坑照记**：① `reach --check` **必须带基线路径**，裸写返回 rc=2（`--check 缺少路径`）——
  tasks 3.3 原文只写了命令名，照抄会得到一次假失败；② `cargo test --workspace` 首次链接
  必失败一次（`LNK1104`，本机已知环境问题），用 `--no-run -j 1` 重试 2 轮收敛后再跑，
  测试本身 0 失败，不要误判成回归。
- 计数：**P10 15 / 15**（本 Change 任务全勾；归档尚未做）。工作区未提交。

📦 下次工程卡
- 本次已交付：P10 阶段 3 三项（MP-T4 三组阻断用例、C12 第一组、七项门禁读数），P10 任务全勾。
- 下次回来做什么：P10 归档前置（`openspec archive` 前先核 `openspec/specs/` 与验证索引一致性、
  支持矩阵是否随归档更新）；或按用户决定开 P11 的 032 纠正表。
- 需带来的材料：本档案 + `openspec/changes/p10-multi-project-delivery/tasks.md`；
  若要归档，先确认「本 Change 不进 `gates.yaml`」的口径与 P9 D26 一致。
- 回访触发条件：出现第一个真实渠道适配器（`prepared` 能变成 `dispatched`）时回来重跑 MP-T4；
  或有人开始声明「分发可用」时，用本节的 `outbox` 基线写法核对证据。

### 2026-11-25 P10 归档前置核对（design D14）

**四问结论：能归档，但有两件事要人定。** 全过程未改任何 `.rs`。

| 核对项 | 读数 | 判 |
|---|---|---|
| 需求名冲突 | 4 条 Requirement 在 `openspec/specs`（78 条）+ 其余 change delta 里**零重名**；能力 `delivery-dispatch` 在 13 个已归档能力中**不存在** | 通过（新增能力，非合并） |
| 验证索引 | `BINDING_SOURCES` 16 项＝P0—P7，**P8/P9/P10 都不在**；`referenced == 91` 冻结（`verification_registry.rs:562`）；P10 只有 `I-72`（已是 `implemented`，P8 落的）与 `G-50` 两处字面量 | 归档**不动** 91 |
| 支持矩阵 | `docs/spec-notes/p0-support-matrix.md` 段落到 **§12（P6）**；P3 **未归档**却开了 §9，P7—P10 已出口却不开段 | 口径矛盾，**待定是否开 §13** |
| 场景 ↔ 落点 | 10 条场景：7 条有命名用例，1 条真空（R1-S1 无执行端取件路径），**2 条前件不成立**（R3-S2 无外发/无 unknown 态、R4-S2 无目标依赖图） | 已加「范围」段，未删场景、未改 MUST |

- **为什么不改 91 是对的**：`I-72` 在 P8 就已 `implemented`，P10 引用它只是讲理由；
  真要补覆盖是另一件事（91→93，且路径要写成 `archive/2026-11-25-p10-...`），
  混进归档里做就等于静默改断言。
- **支持矩阵那处矛盾不是本 Change 造成的**：P3 未归档开了段、P7 起不开段，两条惯例并存。
  本 Change 的实际等级是 **0 Supported**（没有渠道适配器，`prepared` 变不成 `dispatched`），
  开段只能写 Planned / Unverified。这份文档没有代码校验，所以不阻塞归档，但得人定。
- **两处「范围」段的依据**：R3-S2 的前件（已外发）在本切片不可能成立——`delivery_dispatches`
  无状态列，`033` 的 CHECK 只有 `prepared` / `pending-review`，也没有为分发开对账案的路径；
  R4-S2 的前件（可查依赖边）没有事实源——`artifact_dependencies` 是制品级。
  场景文本保留：行为要求本身是对的，只是不归这个切片。
- **只记录不改的一处**：`dispatched_versions`（`store/dispatch.rs:1044`）读的是**意图行**
  （`COALESCE(status,'prepared')`），所以「分发过哪版」在只有意图、从未外发时也不为空；
  `detail` 带 `status=` 可区分，但腿的标签与事实有半步距离。改标签会动 2.3 的输出与既有断言，
  是另一个决定。
- 读数：`openspec validate p10 --strict` valid；`--all --strict` **23 passed**。

📦 下次工程卡
- 本次已交付：P10 归档前置四问核对（design D14）+ 两处「范围」段；归档条件已摸清。
- 下次回来做什么：等两个决定——① 支持矩阵开不开 §13；② 现在跑不跑 `openspec archive`。
  定了就能一次归档；不定就停在 15/15 全勾、未归档。
- 需带来的材料：本档案 + `openspec/changes/p10-multi-project-delivery/design.md` D14。
- 回访触发条件：有人要给 P10 补验证索引覆盖时，先读 D14 二（91→93 的来由）。

### 2026-11-25 P10 归档（支持矩阵 §13 + `openspec archive`）

按「先开 §13，再归档」执行，两步都完成。本轮仍**未改任何 `.rs`**。

**第一步：支持矩阵 §13。**

- 新增 `## 13. P10 多项目交付 MP04 分发（2026-11-25 归档）`，五列风格与 §9—§12 一致，
  计数用列表（与 §12.1 同口径，避开「整段不得出现 Supported 行」的检查）。
- 五条能力：**0 Supported / 4 Unverified / 1 Planned**。Planned 那条是「依赖缺边时保守扩大复核」——
  没有目标依赖图，没有事实源，不是没做，是无处可做。
- 段首写明「0 Supported 不是没做而是没有渠道」：`delivery_dispatches` 无外发状态，
  `prepared` 变不成 `dispatched`，送达与生效两腿永远缺样本。
- 同时记下 P7—P9 仍无独立段落（P7 只在 `p7-decision.md:132` 注明未扩大矩阵），本段只覆盖 P10。

**第二步：归档。**

```
openspec archive p10-multi-project-delivery -y
→ Proposal warnings: Why section should not exceed 1000 characters（非阻塞）
→ Task status: ✓ Complete
→ delivery-dispatch: create，+ 4 added
→ Change archived as '2026-11-25-p10-multi-project-delivery'
```

| 核对项 | 归档前 | 归档后 |
|---|---|---|
| 能力数 `openspec/specs/` | 13 | **14**（新增 `delivery-dispatch`） |
| 需求 / 场景 | 78 / 87 | **82 / 97** |
| `openspec validate --all --strict` | 23 passed | **23 passed** |
| `xtask verify --stage P0` | G-1 PASS、G-50 91/92/68 | **G-1 PASS、G-50 91/92/68 PASS**（不变） |
| 代码引用 p10 路径 | — | `grep -rn "p10" --include=*.rs` **零命中**，目录改名不影响编译 |

- **91 没变，与 D14 二的预判一致**：`BINDING_SOURCES` 不含 P8/P9/P10，归档不碰它。
  顺带看到一条非失败提示「索引中未被规格引用的条目 I-72」——`I-72` 由 P8 登记、
  而 P8 不在绑定来源里，所以它一直是「登记了但没被来源引用」，不是本轮引入的。
- 归档时 p10 的 `Why` 段触发一条非阻塞告警（超 1000 字）。没改：那是提案原文，
  归档后属于历史记录，为消警告去压缩它会改变当时的论证密度。
- **路径提示**：本档案 437 / 473 两处旧工程卡写的 `openspec/changes/p10-multi-project-delivery/`
  已随归档失效，正确路径是 `openspec/changes/archive/2026-11-25-p10-multi-project-delivery/`。
  旧条目保留原样（它们是当时的记录），以此处为准。

📦 下次工程卡
- 本次已交付：支持矩阵 §13（0 Supported / 4 Unverified / 1 Planned）+ P10 归档（14 能力 / 82 需求 / 97 场景）。
- 下次回来做什么：P11 的 032 部署纠正表（P10 归档后 032 编号可用，且 `delivery_dispatch` 的
  纠正路径还没定对象与幂等键）；或补 P7—P9 的支持矩阵段落（口径要先统一）。
- 需带来的材料：本档案 + `openspec/specs/delivery-dispatch/spec.md`（现行规格，不再是 delta）。
- 回访触发条件：出现第一个真实渠道适配器时，改 §13 对应行并重跑 MP-T4 / C12；
  或要动 `BINDING_SOURCES` 时先读 D14 二。

### 2026-11-25 P11 2.1：迁移 032 部署纠正意图表（T05 / MP-T6）

先纠正上一轮的一句错话：我说「能否复用 024 是第一个要判的点」——**那条早就判过了**
（tasks 0.2 已勾、design D3 写明「部署纠正是新动作，不是改写原动作」）。本轮实际做的是把
D3 的决定落到库层，并把「库层能拦什么、拦不了什么」写清楚。

**表 `delivery_deploy_corrections`（032）**：五项绑定——原动作 `original_dispatch_id`、
项目/跟踪项/目标、获准版本 `approved_revision`、独立授权 `grant_id` + `approval_id`、幂等键
`idempotency_key`。复合外键指向 `delivery_dispatches` / `delivery_targets` /
`dispatch_target_grants` / `dispatch_approvals`，唯一索引 `(company_id, idempotency_key)`。

| 规则 | 手段 | 能响 |
|---|---|---|
| 原动作存在且同公司 | 复合 FK | ✅ |
| 项目/跟踪项/目标与原动作一致 | 触发器 `matches_original` | ✅ |
| 授予当前有效且项目/目标/目的地匹配 | 触发器 `grant_is_live` | ✅（停用后仍挂得住＝假授权） |
| 逐次批准须属所引用的授予 | 触发器 `approval_fits_grant` | ✅（借别处的批准＝绕过审批） |
| 同一幂等键不得二次 | 唯一索引 | ✅ |
| 登记后不可改删 | `no_update` / `no_delete` | ✅ |

**明确不建的守卫**：「原动作结果未知则先对账」。分发意图没有 unknown 态——031 无状态列、
033 的 CHECK 只有 `prepared` / `pending-review`、P10 不写 `outbox`。在库里写一条永远不响的
触发器等于把「我们查过了」写进代码；这条判定留 2.2，届时若无事实源就按 D3 同法收窄。

**踩坑（值钱的那条）**：SQLite 的 BEFORE INSERT 触发器**不保证顺序**，实测按创建顺序倒序。
「换目标」用例第一版只把目标二建出来、没给它配授予，结果先撞上 `grant_is_live`（报的是授予的错），
测不到 `matches_original`。改法是把其他规则全部满足、只让一条违反，并为此加了
`seed_second_target_with_its_own_grant`。**断言要对着规则本身，不能对着「反正报错了」。**

**另一处如实改而非放宽**：`store_core::migration_creates_all_d1_tables` 的表数断言 82→83，
并在注释链里加「1 张部署纠正表（032）」。这不是放宽——表确实多了一张。

读数：`xtask migration-check` **32 脚本 / 83 表 PASS**；
`cargo test -p bod-app --lib store::tests::dispatch` **50 passed**（新增 8 条）；
`cargo test -p bod-app --lib` **1391 passed / 0 failed**；
`cargo clippy -p bod-app --all-targets -D warnings` clean；`openspec validate --all --strict` **23 passed**。
P11 计数 **8 / 10**。未提交。

📦 下次工程卡
- 本次已交付：迁移 032 + 8 条库层用例 + design D7（含「不建的守卫」与触发器顺序的踩坑）。
- 下次回来做什么：2.2 `bod tracking deploy-correct` 入口（受理点独立授权；**要先答「原结果未知」
  的事实源**，否则五分支里的第一条还是无处落地），再 2.3 五分支用例。
- 需带来的材料：本档案 + `openspec/changes/p11-recoverable-delivery/design.md` D3 / D7。
- 回访触发条件：若先接上真实渠道适配器（`prepared` 能前进），回来重看 D7 的「不建的守卫」是否该补。

### 2026-11-25 P11 2.2：`bod tracking deploy-correct`（T05 / MP-T6）

上一轮把 2.2 卡在「MP-T6 第一条分支没有事实源」，摆了两条路：给 033 加 `unknown`，
或让分发接 outbox。实测后**两条都不走**，走第三条（design D8 记了完整比较）：

- **给 033 加取值不成立**：没人会写那个值；而且 `store/dispatch.rs` 的重验消费是
  `if status != "prepared"` → `IntentState`，`unknown` 在那里表现为「不可再验」而不是「先对账」。
  033 的语义是**出站前重验结论**，把出站结果塞进去是两条时间轴共用一列。
- **让分发接 outbox 方向对、代价不对**：要翻转 P10 已归档切片的一条断言（得走 `MODIFIED` delta）、
  让分发进 Effect Gate 派发扫描（没适配器就永远 prepared）、再补一条 deploy 对账入口
  （P8 的 `reconcile_send_intent` 绑 `delivery_send_intents`，对 deploy 没有对位）。
- **采用的做法**：受理点直接查 `outbox_deliveries` 的 `status IN ('dispatched','unknown')`。
  这套判定在仓里早就存在——接续视图的 `unknown_actions`、`resume_dispatch` 的
  `ReconcileFirst`、`outbound_recorded` 都按 outbox 判，缺的只是让其为真的那行数据。
  **本切片生产上不可达**（P10 分发不写 outbox），用例直插一行出站记录证明它真会拒；
  接上第一个渠道适配器后自动变可达。`dispatched` 也算未知（发出无回执），
  `prepared` / `confirmed` / `failed` 不算。

受理顺序（每一环的处置都不同，合成一档排障就看不出该做什么）：
原动作存在 → 结果未知 → 获准修订已验收 → 通道策略 → 授予有效且匹配 → 批准属于该授予 → 幂等。

**三个刻意收窄的设计**：

1. **命令只收四项**（原动作 / 获准修订 / 授予 / 幂等键）。目标与目的地从原动作继承；
   `--target` / `--dest-environment` / `--dest-identity` 直接报错。032 的 `matches_original`
   触发器因此是兜底而不是主判据——不给抄错的机会，比事后报「不一致」更省。
2. **获准修订必须已验收**（`DEPLOY_CORRECTION_REVISION_NOT_ACCEPTED`），与 P10 分发同口径；
   否则纠正就是绕过验收往环境里塞版本的通道。
3. **同幂等键分「重放」与「复用键」**：库里那行的 `correction_id` 与本次算出的一致才算重放，
   否则报冲突并指出已存在哪一条。重放不写第二条审计。

读数：`cargo test -p bod-app --lib store::tests::dispatch` **57 passed**（新增 7 条）；
`cargo test -p bod-app --lib` **1398 passed / 0 failed**；
`cargo test -p bod --test delivery_tracking_cli` **76 passed**（新增 4 条）；
`cargo clippy -p bod-app -p bod --all-targets -D warnings` clean；
`xtask migration-check` **32 脚本 / 83 表 PASS**（未新增迁移）；
`xtask verify --stage P0` **G-1 PASS、G-50 91/92/68 PASS**；`openspec validate --all --strict` **23 passed**。
P11 计数 **9 / 10**。未提交。

📦 下次工程卡
- 本次已交付：2.2 命令入口（`delivery_deploy_correction` 九个稳定码 + `store/deploy_correction`
  受理 + CLI + 11 条用例）、design D8、审计动作 `create-deploy-correction`。
- 下次回来做什么：**2.3 MP-T6 五分支用例**——未知先对账（已有库层与 CLI 两条，需按「五分支」
  补齐未授权零外效 / 入队后撤权阻断 / 获准纠正新标识 / 请求回执≠生效）；其中
  「入队后撤权」要造「纠正已登记之后授予被停用」的时序，注意 032 的 `no_update` 不允许回头改行。
- 需带来的材料：本档案 + `openspec/changes/p11-recoverable-delivery/design.md` D3 / D7 / D8。
- 回访触发条件：出现第一个真实渠道适配器（`prepared` 能前进、outbox 真有 `dispatched`/`unknown`）时，
  回来把 2.2 那条「本切片不可达」的说明改成实测路径，并重跑 MP-T6 第一条分支。

### 2026-11-25 P11 2.3：MP-T6 五分支（三条真用例、两条如实记不可达）

**先更正上一轮的一句错话。** 2.2 收尾时我写「『入队后撤权』要造『纠正已登记之后授予被停用』的时序，
注意 032 的 `no_update` 不允许回头改行」——**这句是错的**。撤权改的是 027 的
`dispatch_target_grants.active`，032 的 `no_update` / `no_delete` 只护 `delivery_deploy_corrections`
自己；027 里只有 `dispatch_approvals` 禁改禁删，授予表没有。所以时序一直造得出来，现有用例
`a_correction_cannot_use_a_grant_that_was_turned_off`（`dispatch.rs:1693`）早就在用那条 UPDATE，
只是写在登记之前。**核实方式**：读整个 `027_dispatch_authorization.sql`（117 行，只有
`dispatch_approvals_no_update` / `no_delete` 两个触发器）+ 读 `032` 的两个触发器作用域。

**真正的障碍不是时序，是「阻断」没有消费点。** 纠正登记后，全仓没有代码读它去推进或外发；
`delivery_deploy_corrections` 只有三处读者：受理时 INSERT、重放时按键查 id、`load_deploy_correction`
读回。T04 那句「入队后、实际外调前按原绑定重装当前事实；失效时阻断并记录待复核」在这个仓里
**已经实现，但只在分发通道**：`recheck_delivery_dispatch`（`store/dispatch.rs:260`）+ 033
`pending-review` + `BlockDispatch` 审计，P10 的 `mp_t4_a_moved_destination_blocks_and_never_rewrites_the_intent`
就是它的证。纠正通道没有对应物，因为纠正没有外发路径。

**五分支的处置：**

| 分支 | 处置 |
| --- | --- |
| 原结果未知 → 先对账 | 2.2 已落（库层遍历 `unknown`/`dispatched` + CLI 一条） |
| 缺少纠正授权 → 零外效 | 2.2 已落（四种拒绝各自独立 + 零行 + 零外发） |
| 入队后撤权 → 阻断 | 新增用例，**只钉到第一层**：授权检查排在幂等之前，撤权后同键重放撞 `GrantNotLive` 而非 `replayed`；配纠正行可读回 + 基线外发行不变 |
| 获准纠正 → 新标识 + 关联 | 新增用例：`dcr-` 前缀、标识 ≠ 原动作、原行三列未动、两条动作并存 |
| 只收到请求回执 → ≠ 生效 | **不做用例**（无渠道回执、无环境观测、032 无生效列，写了只会断言恒真） |

**两条「明确不建」写进 design D9**，理由与 D7 同一条：建了就是永远不会响的守卫——
① 纠正的「外调前重验」函数/表（没调用者，且要连带一张与 033 同形的状态表，032 加列不幂等）；
② 「纠正生效」列（没有写入者，加列等于把「我们记了」写在库里）。回访条件：第一个真实部署渠道适配器。

读数：`cargo test -p bod-app --lib store::tests::dispatch` **59 passed / 0 failed**（原 57 + 新增 2）；
`cargo test -p bod-app --lib` **1400 passed / 0 failed**（原 1398 + 2）；
`cargo fmt --all -- --check` clean；`cargo clippy -p bod-app -p bod --all-targets -- -D warnings` clean；
`openspec validate --all --strict` **23 passed**。P11 计数 **10 / 10**。未提交。

📦 下次工程卡
- 本次已交付：2.3 两条新用例（`a_recorded_correction_stops_passing_once_its_grant_is_revoked`、
  `an_approved_correction_is_a_new_action_that_points_back_at_the_original`）、design D9、
  tasks 2.3 勾选与「明确不做」第三条、AGENTS.md / 本档案计数 9→10。
- 下次回来做什么：**P11 归档前置四问**（P10 那套口径）：① 需求名是否与 `openspec/specs/` 零重名；
  ② `verification_registry` 的 `referenced == 91` 要不要动（P11 只有 `I-72` / `G-50` 字面量）；
  ③ 支持矩阵要不要开 §14（§13 是 P10，口径「一个 Change 一个段」）；
  ④ 10 个场景↔落点核对（尤其「请求回执≠生效」这条的场景文本要不要加范围段）。
- 需带来的材料：本档案 + `openspec/changes/p11-recoverable-delivery/design.md` D7 / D8 / D9。
- 回访触发条件：出现第一个真实部署渠道适配器时，回来重做 D8 的裁决与 D9 的两样，并重跑 MP-T6 全五条。

### 2026-11-25 P11 归档：前置四问 + 三处断言缺口（本轮最实质的发现）

**先更正上一轮工程卡里的一个数字**：我写「④ 10 个场景↔落点核对」，P11 实际是 **3 需求 / 5 场景**
（10 个场景是 P10 的）。核对按 5 条做，D10 记的是 5 条。

**四问结论（design D10 全文）：**

1. **需求名零重名** ✓ —— 3 条需求名在 `openspec/specs/` 与全部 `changes/*/specs/` 里只出现在本 delta；
   capability `recoverable-delivery` 不与现有 14 个重名，归档后第 15 个。
2. **`referenced == 91` 不动** ✓ —— `BINDING_SOURCES` 到 P7 结束，P8/P9/P10 均未纳入；P11 全目录
   只有 tasks 一处出现 `G-1`/`G-50`/`I-72`，是读数不是绑定意图。纳入要改断言与注释，而两项都已登记
   （`gaps` 不变），换不来一条新证据。`I-72 未被规格引用`是既有状态，P11 归档不让它消失也不让它变坏。
3. **开 §14** ✓ —— 0 Supported / 3 Unverified / 0 Planned，两类原因分开写（LR01 缺进程级中断演练；
   部署纠正缺渠道回执）。
4. **5 条场景全部有落点，但核对时发现三处「用例在、断言只断了一半」**：

| 缺口 | 原状 | 补法 |
| --- | --- | --- |
| 「结果未知单独列出」缺目的地 | 只断言 `event_or_command_id`，没读 `destination_id` | 补 `(id, destination)` 元组断言 + `attempts` |
| 「不得伪造一代改组记录」缺表断言 | 只断言 `generation == 1`，分不出「真没有行」与「凭空补一行」 | 补 `organization_generations` 零行 |
| 需求 2 的「修订指针 / 当前责任人」从未被真实数据走过 | 夹具 `assignment: None`、tier 全是自动种的代次 1 ⇒ 两个字段永远 `None` | 加 `sample_assigned_issue` + 把 tier 改到 `generation 2 / rev-7`，补两个否定句 |

**这条教训值得留在档案里**：场景↔落点核对不能只问「有没有一条用例提到这件事」，要问
**用例断言到了哪个字段**。这三处都不是笔误，是「用例存在但只断一半」，比没有用例更难发现——
因为门禁全绿。补完后 `resume_inspect` 仍是 2 条用例，断言从 ~12 条涨到 ~20 条。

**归档读数**：`openspec archive p11-recoverable-delivery -y` → `recoverable-delivery: create`、
`+3 added`、archived as `2026-11-25-p11-recoverable-delivery`；
`openspec validate --all --strict` **23 passed**（15 spec + 8 change）；
`cargo test -p bod-app --lib` **1400 passed / 0 failed**；fmt clean；clippy（bod-app+bod all-targets）clean；
`xtask verify --stage P0` **G-1 PASS、G-50 91/92/68 PASS**（91 未变，与四问二一致）。
规格库存：14 → **15** capability、82 → **85** 需求、97 → **102** 场景。未提交。

📦 下次工程卡
- 本次已交付：四问核对（design D10）、支持矩阵 §14、`resume_inspect` 三处断言补强、P11 归档、
  AGENTS.md / 本档案计数（15 / 85 / 102）。
- 下次回来做什么：**P8 收尾**（66 勾 / 4 未勾：3.5 / 4.3 / 7.2.2 / 7.7.4，均需产品决定或适配器）
  或 **P9 归档**（47 / 52，D27 已定性剩余 5 项不阻塞）。两者都要先做一轮「剩下这几项到底卡在谁身上」的判定。
- 需带来的材料：本档案 + `openspec/changes/p8-delivery-tracking/design.md`、`p9-adaptive-collaboration/design.md` D27。
- 回访触发条件（两条，互不替代）：① 做进程级中断演练时，重跑 LR01 两条并改 §14 第一行；
  ② 出现第一个真实部署渠道适配器时，重做 D8 / D9 并重跑 MP-T6 全五条。

---

### 2026-11-25 第十七件：P9 归档（四问 + 一处断言补强），规格库存 16 / 93 / 120

**为什么先做 P9 而不是 P8**：P8 剩的 4 项（3.5 / 4.3 / 7.2.2 / 7.7.4）卡在产品决定与渠道适配器上，
本机推不动；P9 剩的 5 项已被 D27 逐条定性为不阻塞，D25 / D26 也早把「delta ↔ 任务 ↔ 证据」
与「不进 `gates.yaml`」核完了。**能推的推完，才轮到等外部输入的。**

**四问结论（design D28）**：
1. **需求名零重名**——8 条逐个 `grep -rl`，只命中本 delta；`adaptive-collaboration` 是第 16 个 capability。
2. **`referenced == 91` 不动**——这次比 P10/P11 更强：`BINDING_SOURCES` 是显式列表且止于 `p7-tasks`
   （`verification_registry.rs:57—108`），`openspec archive` 只移目录、不改 `.rs`，所以归档动作本身
   改不了 91；反过来人工把 p9 加进去会 **91 → 94** 并当场红（D26 实测 `I-51` / `I-72` / `G-4` 在
   P0—P7 各 0 命中）。裁决：**不加**。
3. **支持矩阵开 §15**——0 Supported / 8 Unverified / 0 Planned。与 §13（缺渠道）、§14（缺回执）
   分开写，因为这里的缺口是**缺真实输入**：观察器没接、执行者侧无入口、档位只由用例驱动。
4. **18 个场景都有落点，但三处断在别处**——R4-S2 缺「同一条运行记录」、R3-S1 只能证「一行也没写」、
   R3-S2 无真实并发样本。第一条**改断言**，后两条写进 §15 的 `仍缺`。

**唯一一处代码改动（R4-S2）**：`a_confirmed_candidate_produces_a_real_transfer` 原先把
`commit_outcome` 与 `generation_before→after` 分两条查、`planning_calls` 在另一条用例里查；
场景原文要的是「**一条记录**同时显示三项」。改成读同一行拼接
（`planning_calls || '|' || commit_outcome || '|' || generation_before || '→' || generation_after`），
断言 **`1|committed|1→2`**。判据从「三项各自成立」变成「同一次运行同时满足三项」——
后者才排得掉「committed 但规划调用记 0」这种实现。

**教训（与 P11 D10 同源，值得再记）**：D25 自己写明了边界「不证明用例的断言强度」，
但表 A 的判定列仍写「全覆盖」。**「有落点」与「断到了」是两件事**，而前者会让人以为后者也成立。
归档前该问的是：**这条断言失败时，什么样的错误实现还能过它。**

**读数（本轮实跑）**：
`cargo test --workspace` **rc=0**（含 `coordination_cli` 14 passed、`bod-app --lib` 1400 passed、
`bod-core --lib` 105 passed、`xtask` 53 passed）；`cargo fmt --all -- --check` clean；
`cargo clippy -p bod-app -p bod --all-targets -- -D warnings` clean；
`xtask migration-check` **32 脚本 / 83 表 PASS**（零新迁移）；
`xtask reach --check verification/reach-baseline.tsv` **新增 0 / 退化 0 / 改善 0 / 消失 0**；
`xtask verify --stage P0` **G-1 PASS**、**G-50 91/92/68 PASS**（91 未变，与四问二预判一致）；
`bod verify-index` **G-50 PASS**；`openspec validate --all --strict` **23 passed**（16 spec + 7 change）。
归档：`openspec archive p9-adaptive-collaboration -y` → `adaptive-collaboration: create`、`+8 added`、
archived as `2026-11-25-p9-adaptive-collaboration`。**规格库存 15 → 16 capability、85 → 93 需求、
102 → 120 场景。** 工作区未提交。

📦 下次工程卡
- 本次已交付：design D28（四问 + ⑤ 补法）、支持矩阵 §15（0 / 8 / 0）与 §13 尾行口径、R4-S2 单条读数、
  P9 归档、AGENTS.md 与档案计数（16 / 93 / 120）。
- 下次回来做什么（按「卡在谁身上」排）：
  ① **P8 收尾**——3.5 / 4.3 / 7.2.2 / 7.7.4 都要产品决定或真实渠道，先判「谁给决定」，
     没有决定就不要动它；
  ② **P3 / P7 归档待评审**——两项任务全勾（P3 26/0、P7 18/0）但未归档，P7 的 tasks 尾部写着
     「评审通过后归档」，即**排队而非遗漏**；要推就问一句「这两份规格谁来评审」，不要自行归档；
  ③ **P6 / P7 剩余项**——多为真实环境对照 / 出口证据类，同样卡外部；P2/P4 已于 2026-12-08 归档。
- 需带来的材料：本档案 + `openspec/changes/archive/2026-11-25-p9-adaptive-collaboration/design.md` D25 / D26 / D27 / D28。
- 回访触发条件（三条，对应 §15 的三类「仍缺」）：① 第一个真实观察器接入缺口开启 / 跨窗口取代时，
  重跑 R1 两条；② 认领与派发的命令层出现时，回头做 1.11 的代次快照表与 R8 的租约三项；
  ③ 出现真实并发改组样本时，重跑「并发改组」并把结论从「事务下推得」改为实测。

---

### 2026-11-25 第十八件：P8 四项出口收窄（`adr/0010`）+ 归档，库存 18 / 110 / 152

**这一件先是一次裁决，再才是归档。**四项未勾按 P9 D27 的三问往下拆，发现性质完全不同：

| 项 | 卡在哪 | 处置 |
|---|---|---|
| 3.5 | 被卡的不是 delta 的 MUST，是方案文档 §34.12「写命令判成员资格」；`authorized` 必须系统判、命令行不准自报，而系统要判就得先有资格登记命令，`project_members` / `customer_bindings` / `release_operators` 全仓无生产写入者 | **收窄**：按已落部分勾选，§34.12 判定进 Non-Goal，等 P5 命令层 |
| 4.3 | delta **有** MUST，但没有「接入凭据」主体模型（`Auth::Bearer` 只证明同机会话） | **改口径**：主语从「只读接入**凭据**」改为「只读**副本**接入」（`serve --db` 只读挂载，写入在 SQLite 层被拒），两层证据钉住 |
| 7.2.2 | delta **有** MUST（投递失败保留可重试记录），但没有 transport——「投递失败」这个事实造不出来 | **收窄**：删失败子句，改「未投递前 MUST 记为未投递、MUST NOT 记为已通知」，场景改「更正尚未投递」 |
| 7.7.4 | 纯登记；且原文「已写进支持矩阵第 1 行」**指错地方**（第 1 行是执行端） | **登记**：矩阵 §5 补第 7 条（含三次并发实测读数、不得声称已防双开），tasks 指路改准 |

判据是一句话：**这条要求现在能造出一个会失败的用例吗？** 造不出就不是「还没做」，是「这一版不该主张」。
三条收窄改的都是**主张**不是**检查**——留下的每条仍由用例钉住，删掉的每条都在 proposal 非目标里写了理由与代价。

**顺手修了一个真缺陷**：全量并行跑时 `artifact_acceptance::tests::g_9::waiver_is_recorded_but_never_accepts`
偶发失败（单跑必绿）。根因是 `Fixture::new()` 只用 `SystemTime` 纳秒拼临时目录——Windows 时钟粒度粗，
并行下两次夹具拿到同一 `seq`，第二个撞上第一个的主键。改成进程内 `AtomicU64` 计数（与 `cas.rs` 同法）。
这不是本轮改动引入的，但门禁不修就不可信。

**四问（design D8）**：① 17 条需求名零重名；② `referenced == 91` **不动**（`BINDING_SOURCES` 止于 `p7-tasks`，
archive 不改 `.rs`）；③ 支持矩阵开 **§16**（0 Supported / 17 Unverified / 0 Planned，三类缺真实输入分开写）；
④ 需求级落点表 17 行全部有真实用例名可查；**边界照实写**：本表证明「有落点」，不证明「每条断言都断到字段深度」，
场景级字段深度本轮只对 4.3 / 7.2.2 重做（它们这轮改过正文）。

**读数（本轮实跑）**：`cargo test --workspace` 无失败（`bod-app --lib` **1400 passed** 含修复后复跑）；
fmt clean；clippy（bod-app + bod all-targets）clean；`migration-check` **32 脚本 / 83 表 PASS**（零新迁移）；
`reach --check` **新增 0 / 退化 0 / 改善 0 / 消失 0**；`verify --stage P0` **G-1 PASS、G-50 91/92/68 PASS**（归档前后一致）；
`openspec validate --all --strict` **24 passed**（18 spec + 6 change）。
归档：`openspec archive p8-delivery-tracking -y` → `delivery-draft: create`（+8）、`delivery-tracking: create`（+9），
archived as `2026-11-25-p8-delivery-tracking`。**库存 16 → 18 capability、93 → 110 需求、120 → 152 场景。** 工作区未提交。

📦 下次工程卡
- 本次已交付：`adr/0010`（三项收窄 + 一项登记）、delta 两处正文改写与范围段、proposal 非目标三条、
  矩阵 §5 第 7 条与 §16、design D8、夹具并发缺陷修复、P8 归档、AGENTS.md 与档案计数（18 / 110 / 152）。
- 下次回来做什么（按「卡在谁身上」排）：
  ① **P3 / P7 待评审**——任务全勾（26/0、18/0），P7 tasks 尾写「评审通过后归档」；要推就先问「谁来评审」，
     不要自行归档；
  ② **P6 / P7 剩余项**——多为真实环境对照 / 出口证据类；
  ③ **ADR-0007 仍是 `proposed`**——P8 已归档但该 ADR 未签署，下一次涉及主体/目标判定的改动前应先签。
- 需带来的材料：本档案 + `adr/0010` + `openspec/changes/archive/2026-11-25-p8-delivery-tracking/design.md` D8。
- 回访触发条件（三条，对应 §16 的三类「仍缺」）：① 第一个真实连接器 → 重跑来源身份与导入两条；
  ② 第一个真实通知渠道 → 恢复 `adr/0010` 第三节并重跑更正三条；③ 真实客户回执 → 三证那行重新评审。

---

### 2026-11-30 第十九件：切片 1（s1-zero-agent-workbench）中期评审 —— 25/41，三处必须先修

**阶段**：③ 模块实现（切片 1 零 Agent 工作台，v1.5.3 + 客户端设计 v0.3）。ADR-0011/0012/0013 已签署。

**核销方式**：不以任务勾选代替实现。实跑读数：`cargo test -p bod-app --lib delivery_api` **53 passed**；
`cargo test -p bod --test host_singleton_e2e` **3 passed**（真杀进程接管、双开拒绝、只读并存）；
`xtask migration-check` **56 脚本 / 112 表 PASS**；`openspec validate --all --strict` **26 passed**。
工作区 **127 项未提交**（HEAD 仍是 2026-11-25 的 `1413f07`），改动含 036—057 共 22 份新迁移。

**评审结论：CR-001…CR-008（详见本轮对话）。三条必修：**
1. **CR-001 🔴** 决策路径把 `digest` 写进「部署修订」`revision`（`delivery_api.rs:684`），
   使 `digest_conflict`（`delivery_tracking.rs:549`）在 HTTP 观察上永不触发——同版本双摘要的安全规则
   被静默关掉，还写了一条会被展示的假事实。请求结构里根本没有 `revision` 字段。
2. **CR-002 🟠** 待决 `SendBlocked` 广告 `["observe","draft"]`（`workbench_ia.rs:438`），
   但 `submit_workbench_decision` 只实现 observe，draft 回 422 `DECISION_ACTION_UNSUPPORTED`——
   视图比真能做更宽，正是 `evaluate_read` 注释里声称要避免的那件事。
3. **CR-003 🟠** 规格 MUST「无写宿主时 MUST NOT 回退为直接打开可写库」被现状违反：
   `crates/bod/src/main.rs` 仍有 **17 处** `SqliteStore::open`（可写）。ADR-0011 撤销条件 1
   在事实上已成立（宿主 + CLI 双写者）。5.1 未做之前不得写「唯一业务写者/已防双开」。

其余：CR-004 屏幕 3.3/3.4 无读端点（无 corrections / dispatches GET）；CR-005 `DecisionItem`
缺「已知影响」「最近变化」；CR-006 交办 `acceptance` 被当 `requirement` 用；CR-007 列表 200 截断
无标记；CR-008 文件渠道无「当前版本」指针。

**好的地方**（不是客套，是可复用的模式）：git 导入必须过仓库登记 + 目录身份 + 范围 + 成员四关，
路径不能自报（`store/git_source.rs:45`）；Host/Origin 三层判定做成独立纯函数并自带 DNS rebinding 用例；
锁先于开库、存活判定 = pid 且启动时间、Unix 描述文件 0600 + 原子 rename + fsync。

📦 下次工程卡
- 本次已交付：切片 1 中期评审（8 条问题分级 + 3 条必修 + 两版推进方案），未改任何源码。
- 下次回来做什么：① 修 CR-001（约 30 分钟，3 行 + 1 条用例）；② 做 5.1 关闭「唯一写者」MUST；
  ③ 再开 6.x 前补 CR-004/005；④ 全程不要再加未提交改动——先把 127 项落盘。
- 需带来的材料：本档案 + 本轮评审 + `openspec/changes/s1-zero-agent-workbench/tasks.md`。
- 回访触发条件：6.2 从 OpenAPI 生成 DTO 时，回头核 CR-004/005 是否已补，否则 6.4/6.5 只能靠手抄字段。

---

### 2026-11-30 第二十件：CR-001 两处修完（含反证）+ 5.1 只做到地基

**阶段**：④ 评审修复。承接第十九件的三处必修，按方案 A 顺序开工。

**一、CR-001 修了两处，不是一处。** 第十九件只点了决策路径（`delivery_api.rs:684`）。
动手时发现**观察端点有同一个毛病**（`record_observation` 原第 1144 行）：
`revision` 取 `source.object_id`、没有再退到 `source.digest`。对象 ID 是「哪个对象」，
摘要是「内容什么样」，两者都不是「哪个版本」——所以那两个兜底值把同一条判据
（`digest_conflict`：同一版本两个摘要）也废掉了。这是原评审的漏项，此处更正。

两处现在的取法：
- 决策端点：请求新增 `revision`（缺省空串 = 诚实放弃「同一版本」判据）；
- 观察端点：优先显式 `revision`，否则取 `artifact.artifact_revision`，都没有留空。
两处都**不再**拿摘要或对象 ID 顶替版本。

**反证（不是「跑绿了就算」）**：把实现改回旧写法，两条用例各自变红，红的正是那条断言：
- 决策路径：`left: "sha256:workbench|sha256:workbench"` vs `right: "rev-a|sha256:workbench"`；
  放开存储断言后，第二处红在 `原因应指名冲突的版本与摘要，实际：验证结论为 unknown`。
- 观察端点：`left: ["PR_kw318|sha256:manual", "PR_kw318|sha256:source"]`
  vs `right: ["art-7|sha256:manual", "|sha256:source"]`。
恢复实现后两条均绿。

**二、5.1 只做到地基，没到「CLI 走宿主」。** 已落地：
- `bod-app::host_client`：读描述文件 → 探活 → 换会话密钥 → 带 Bearer 发请求；
  描述缺失与描述过期（进程不在）两种情形都归 `BOD_HOST_UNAVAILABLE`，2 条用例。
- `POST /api/v1/delivery-observations` 承接 CLI 语义：`tracking_id` 直指（给了就不按来源反查）、
  `revision` 透传、`source_kind` 显式声明（未知值 422，不静默回退）。
- `verification/openapi.json` 重生成（含切片 1 早先未 bless 的 14 条路由，diff 1801 行）。

没做的部分写在 tasks 5.1 的进展里，**没有勾**：CLI 的 17 处 `SqliteStore::open` 一处未动，
CR-003 的 MUST 仍违反；`upload` 没有 HTTP 端点；`delivery_tracking_cli.rs` 3856 行写命令用例
全部按 `--db` 直连构造，宿主化是整批改造。

**三、顺手关掉两处既有红（都不是本轮引入的）**：
- `workbench_ia.rs:723` 的 `&[first.clone()]` 触发 `clippy::cloned-ref-to-slice-refs`，
  门禁 `-D warnings` 直接红。改 `std::slice::from_ref(&first)`。
- `store_core.rs:257` 表计数仍写 111（057 `host_runtime` 落地后实际 112）。
  这是切片 1 加表没同步断言的遗留，改成 112 并补上 057 的说明。

**读数**：`delivery_api::tests` **46 passed**；`host_client` **2 passed**；
`openapi_contract` **11 passed**；`cargo clippy -p bod-app --all-targets -D warnings` **RC=0**；`cargo fmt --check` 干净。

**四、全量门禁实测（2026-11-30）**：`cargo test --workspace` 首轮 **1 failed**（`p3_exit_evidence::g7_stays…`），
`clippy --workspace` 首轮 **2 errors**（`host_singleton_e2e` 的 `zombie_processes`）。两处都是切片 1 遗留、
非本轮引入，已在本轮一并处理：
- `p3_exit_evidence.rs:127` 断言 G-7 note 含 `ADR-0009-B`，而 gates.yaml 已改写成现行 `ADR-0011` → 断言随规格改；
- `host_singleton_e2e` 两处 `spawn` 后子进程由 `try_wait`（已回收）或 `kill+wait` 回收，clippy 只认字面 `wait`
  → 补 `wait()` 后仍报，改为在两条用例上显式 `#[allow(clippy::zombie_processes)]` 并写明回收路径。
- `reach --check` 新增孤岛 `host_client`（5.1 地基，CLI 尚未接线）→ 按既有口径登记进基线 `orphan`，
  结论回到「新增不可达 0 / 退化 0」。**注意**：这是登记，不是接线；矩阵里不得写成「已接线」。

最终：`cargo test --workspace` 首轮唯一失败项已修并单独重跑通过（`p3_exit_evidence` 9 passed、
`host_singleton_e2e` 3 passed、`bod-app --lib` 1681 passed）、`clippy --workspace --all-targets -D warnings` **RC=0**、
`xtask migration-check` **56 脚本 / 112 表 PASS**、`reach --check` **新增 0 / 退化 0**、
`openspec validate --all --strict` **26 passed**、`bod verify-index` **G-50 PASS**。
（修复后重跑 `cargo test --workspace` 全绿，末尾无 failures 段；`p3_exit_evidence` 9 / `host_singleton_e2e` 3 / `bod-app --lib` 1681 各自单独复跑也过。）

📦 下次工程卡
- 本次已交付：CR-001 两处修复 + 两条带反证的用例；`host_client` + 观察端点三字段扩展；两处既有红。
- 下次回来做什么：① 先落盘工作区（129 项，含 036—057 与本次改动）；② 5.1 真改造
  ——`bod tracking observe` 起，配 `start_host` 测试夹具（起 `bod serve` + 临时 `BOD_HOME`），
  再逐个迁移 link/draft/send/correct/import；③ `upload` 补端点或明确留待下一 Change。
- 需带来的材料：本档案 + `openspec/changes/s1-zero-agent-workbench/tasks.md` 5.1 进展段。
- 回访触发条件：若先做 6.x（Vue 屏幕），必须先修 CR-004/005（无读端点、`DecisionItem` 缺字段），
  否则 6.4/6.5 只能手抄字段。

---

### 2026-11-30 第二十一件：5.1 从 observe 起——CLI 终于不自己开库了

**阶段**：④ 评审修复 → ⑤ 切片 1 落地。按方案 A 的第二段走（CR-001 已在第二十件收尾）。

**一、`bod tracking observe` 整条改走宿主。**
读描述文件（默认 `$BOD_HOME/host.endpoint.json`，`--descriptor` 可指定）→ 换会话密钥 →
`POST /api/v1/delivery-observations`。本命令**不再有一行** `SqliteStore::open`。
`--db` 与 `--company` 被**明确拒绝**并说明替代动作：库由宿主决定，公司由宿主的本机主体解析。
留着「接受但不使用」是最坏的选择——参数还在，人就会以为它有效。

**二、拒绝留痕必须先在宿主侧存在，否则宿主化等于静默丢一条 MUST。**
原实现里 `trace_write_rejection` 只在 `main.rs`（CLI 直连），HTTP 路径一条审计都不写。
先补：写端口加 `record_rejection`，观察端点拒绝时在业务事务之外落一行 `denied`，
语境沿用命令自己的 `correlation_id` / `decided_at`；留痕失败**不改状态码**，
改为在错误体 `reason` 里说明（`RouteError::with_reason`，保持 `Copy` 用 `&'static str`）。
用例 `a_rejected_observation_leaves_a_denial_audit_in_the_host`：业务行 0、审计一行
（`denied|record-observation|record-observation:DELIVERY_TARGET_NOT_IN_TRACKING|corr-obs-rejected`）。

**三、接口层补的是「命令语义」，不是给 CLI 开后门。**
请求新增 `source_ref` / `source_revision` / `delegation_id` / `correlation_id` / `decided_at`
（此前 `delegation_id` 被 handler 硬编码成 `None`，`--delegation` 的检查会在宿主化后**静默失效**）。
回执新增 `target_id` / `recorded` / `replayed` / `authorized` / `version` / `correction_id`：
CLI 要打印「版本没推进」「本次是重放」，宿主化之后这些只能从响应拿——
再读一次库拿到的是**另一个时刻**的版本。

**四、发现的真前置（产品问题，不是实现细节）。**
宿主写路径要过 `delivery_write::admit_existing_tracking`（§34.12 `Submit` 准入），
CLI 直连原来绕过了它。宿主化之后，CLI 写命令要求主体有 `project_members` 行；
而成员的生产写入者（2.1 `membership::apply`）**还没接到 HTTP/CLI**（3.x / 5.3）。
用例里用 `seed_project_member` 造事实能过；真机上「第一个成员怎么来」仍是 SQL。
这条必须排在 5.3 之前解决，否则宿主化之后**没有人能写第一条观察**。

**五、顺手记一个文档与实现不符（不修，登记）。**
`DeliveryObservationRequest.source_sequence` 的注释写「重复序号回 409」，
handler 从头到尾没读过这个字段（`grep source_sequence` 在 delivery_api 只有定义与用例）。
下一个改这条路径的人会以为去重已经存在。记为 CR-009。

**读数**（全部实跑）：`delivery_tracking_cli` **77 passed**（含 9 条 observe、1 条新验收
`observe_without_a_host_refuses_and_creates_nothing`）· `delivery_api::tests` **47 passed**
（新增拒绝留痕 1 条）· `bod-app --lib` **1682 passed / 2 ignored** · `cargo test --workspace`
**全绿**（无 FAILED/panicked）· `clippy --workspace --all-targets -D warnings` **RC=0** ·
`fmt --check` 干净 · `openapi_contract` **11 passed**（文档已重生成）·
`migration-check` **56 脚本 / 112 表 PASS** · `reach --check` **新增 0 / 退化 0**，
`host_client` 由 `orphan` 改登记 `live`（这次是真接线，不是登记）· `openspec validate --all --strict`
**26 passed** · `verify-index` **G-50 PASS**。

📦 下次工程卡
- 本次已交付：observe 宿主化（含无宿主验收）、宿主侧拒绝留痕、请求/回执字段补齐、9+1 条用例。
- 下次回来做什么：① 余下五条写子命令（link / draft / send / correct / import）逐条迁移，
  注意 `link` 的 409 冲突提示现在来自 `LINK_VERSION_CONFLICT`，需要重建 CLI 侧提示；
  ② **先解决成员入口**（5.3 或 3.x 把 `membership::apply` 接出来），否则真机第一条写不进去；
  ③ `upload` 仍无 HTTP 端点。
- 需带来的材料：本档案 + `openspec/changes/s1-zero-agent-workbench/tasks.md` 5.1 进展段。
- 回访触发条件：若先做 6.x（Vue 屏幕），必须先修 CR-004/005。

---

### 2026-11-30 第二十二件：先落盘两批，再做 5.3 成员/发布人入口

**阶段**：⑤ 切片 1 落地。按方案 A 的剩余顺序：先清 130 项未提交，再补「没人能写第一条」的前置。

**一、落盘为什么只切两批（不是偷懒，是约束）。**
`7fe81df` 代码（101 文件，迁移 036—057、P3 合并队列与仓库登记、切片 1 宿主与交付写路由），
`1479d97` 文档（36 文件，ADR-0011/0012/0013、切片 1 规格、P3/P7 审查材料）。
想按「P3 / 宿主 / 切片 1」切三批，切不动：`crates/bod-app/src/lib.rs` 一次性声明了三个批次
新增的全部模块，任何子集都编译不过；而 `git add -p` 是非交互禁区。**一个能编译的大 commit
优于三个编译不过的小 commit**——后者的「可回滚」是假的。`tmp_*` 与工程档案仍未提交。

**二、5.3 做了什么。**
- 接口层四条 `served` 路由：`POST|DELETE /api/v1/projects/{id}/members[/{principal}]`、
  `POST|DELETE /api/v1/release-operators[/{principal}]`；写端口加
  `apply_project_membership` / `apply_release_operator`（同一份命令层判定，不是第二套）。
- CLI：`bod member add|remove`、`bod operator add|remove`，经 `host_client`，**没有一行
  `SqliteStore::open`**；`--db` / `--company` / `--as` 明确拒绝并给替代动作。
- 用例：`project_admin_cli` 8 条；`delivery_api::tests` 新增 4 条（共 51）。

**三、三处设计取舍，都是「宁可少一点自动，也不要一个悄悄生效的假设」。**
1. **管理权被拒是 403，不进 `write_failed` 的兜底 422。** 兜底是「参数不成立」，而
   `BOD_SCOPE_DENIED` 说的是「你是谁」——改请求改不出来。混进 422，排障时会把
   「没有管理权」读成「参数写错了」。
2. **审计语境由宿主取当下，请求里没有 `correlation_id` / `decided_at`。** 让调用方给
   「判定时刻」，等于让它把授权时间点回拨到失效之前——而这条路径正是管理权限的入口。
   回执里**回**一个 `correlation_id`：没写审计行（`unchanged`）时也要让人知道受理过了。
3. **停用不带请求体，主体只从路径取。** 路径与体都能指定主体时，写错一处会被另一处盖住，
   而这里盖掉的是权限。主体 ID 含 `/` `?` `#` `%` 或空白直接拒（不猜一个百分号编码）。

**四、发现的真缺口（比 5.3 本身更该记住）。**
`grants` 表**没有生产写入者**（`grep "INSERT INTO grants"` 只命中测试夹具）。也就是说
5.3 之后：**已有管理者可以登记成员，但「第一个管理者怎么来」仍是 SQL。**
`bod member add` 自己也要 ManageScope——冷启动时没有任何命令能造出第一份管理权。
这不是实现细节，是 bootstrap 的产品问题，必须排在「继续迁 link/draft/send/correct/import」
之前想清楚（候选：首次启动的 owner 认领、或 `bod serve --bootstrap-admin <主体>` 这类
一次性、可审计、且只能成功一次的入口）。已写进 tasks 5.1 的回落注记与 5.3 进展段。

**读数**（全部实跑）：`project_admin_cli` **8 passed** · `delivery_api::tests` **51** ·
`bod-app --lib` **1686 passed / 2 ignored** · `delivery_tracking_cli` **77** ·
`cargo test --workspace` **全绿**（无 FAILED/panicked）· `clippy --workspace --all-targets
-D warnings` **RC=0** · `fmt --check` 干净 · `openapi_contract` **11**（文档重生成，+359 行）·
`migration-check` **56 脚本 / 112 表 PASS** · `reach --check` **新增 0 / 退化 0 / 改善 3**
（`merge_queue`、`delivery_verification`、`openspec_integration` 转 live）·
`openspec validate --all --strict` **26 passed** · `verify-index` **G-50 PASS**。

📦 下次工程卡
- 本次已交付：两批提交；5.3（四条路由 + 两个命令组 + 12 条用例）。
- 下次回来做什么：① **先定 bootstrap 管理者入口**（否则成员入口只对已有管理者有用）；
  ② 余下五条写子命令（link/draft/send/correct/import）逐条宿主化，`link` 的冲突提示要按
  `LINK_VERSION_CONFLICT` 重建；③ `upload` 仍无 HTTP 端点。
- 需带来的材料：本档案 + `openspec/changes/s1-zero-agent-workbench/tasks.md` 5.1/5.3。
- 回访触发条件：若先做 6.x（Vue 屏幕），必须先修 CR-004/005（无读端点、`DecisionItem` 缺字段）。

### 2026-11-30 第二十三件：五条写命令宿主化、reach 基线升 v2，全部落盘并推送

**阶段**：⑤ 切片 1 落地。入口在写路由 served 之后——CLI 的写命令不再自己开库。

**一、五条写命令搬进宿主客户端。**
`import` / `link` / `draft` / `send` / `correct` 迁到新模块 `crates/bod/src/tracking_writes.rs`，
`main.rs` 删掉旧实现 1122 行。新模块**没有一行** `SqliteStore::open`；`--db` / `--company` /
`--as` 各给一句带替代动作的拒绝。契约要为「命令行的真实输入」开口子：import 增
`locator`/`title`/`owner_id` 与「只有定位进候选」路径（候选路径不读目标，`tracking_id` 为空就不返回
`targets`/`gaps`）、link 增 `source_id`（命令行手上是来源 ID，不是身份四元组）、`recipients` 改
`Option<Vec<String>>`。回执侧补 `replayed` —— 「全新提交但关系本来就在」（`appended=false`）与
「同键重放」在结果上长得一样，没有它调用方只能猜；`delivery_link` 的冻结契约用例同步改并写明
「改这个列表等于改已冻结的响应形状，必须同时重生成 `openapi.json`」。

**二、宿主化的两笔连带债，都不是顺手改。**
1. **拒绝留痕会凭空消失。** 旧 CLI 有 14 个 `trace_write_rejection` 调用点，写搬进宿主后没人写
   `denied` 审计。新增 `delivery_api::reject_after_trace` 统一出口，五条写路由接上
   （import 带 `Some(project_id)`——项目是点名给的；其余 `None`——只知道跟踪项就如实留空）。
   **反证做过**：把 link 那处摘掉 → `a_rejected_link_still_leaves_a_denial_audit` 立刻红
   （`一次拒绝留一行审计 left: 0 right: 1`），恢复后转绿。
2. **`recipients` 的「缺省」与「显式空」必须分开。** 字段缺省沿用连接器路径旧行为（取目标客户 ID，
   11 条既有 HTTP 夹具依赖它）；显式空数组由存储层 `DRAFT_RECIPIENT_REQUIRED` 拒绝。命令行永远走
   后者——否则「没写 `--recipient`」会替人悄悄决定通知谁。

**三、一次判断错误，公开更正。**
用例改造后有 33 条红，报「跟踪项不存在」而库里的行明明在。我先怀疑 `stage_facts` / `admit_submit`
装配错了，**这个判断是错的**：SQL 与装配都没问题，缺的是前置事实——`admit_existing_tracking` 走
`access_record`（§34.12 `Submit`），没有 `project_members` 行时「可见但缺权」按规格答 `NotFound`，
于是 CLI 看到的是「跟踪项不存在」。补 `seed_project_member` 后 33 条里 27 条立刻转绿。
教训：**返回码说的是「按规格该怎么答」，不是「库里有什么」**——排障先查准入事实，再怀疑装配。

**四、reach 基线升 v2（工具债，不是功能）。**
成因可查：11-25 最后一次全量重写 102 条（首行自洽）；11-30 `7fe81df` 只手工补 `host_client` 一行，
而那次提交带进 14 个新模块，首行也没动；22 个既有模块的行数从此是冻结值。门禁一直绿是四条机制叠加：
`parse_baseline` 跳过 `#` 行（首行元数据不进内存）、`compare` 只比 reach 三值（`BaselineEntry.lines`
解析后零读取）、新增模块只在不可达时报警、`baseline_text` 按行数降序（一次重写刷出 59 行 diff，
真变化埋进噪音里）。整治三项：格式 v2 只存 `name` + `reach`；排序改按模块名；`is_clean` 扩到五项
（`unrecorded` / `fixed` / `vanished` 也算不同步——基线停在 `orphan` 不刷新，等它再变回孤岛就会拿
`orphan` 比 `orphan`，一个本该被拦的退化被静默放过）。**代价已写进 tasks 7.4**：新增模块必须在
同一次提交补一行，而补一行现在只要 `name<TAB>live`。

**五、落盘。**
两批提交：`d3b79e8`（代码 21 文件，+5205 / −1817）、`5516942`（reach 与 tasks，3 文件，+350 / −165），
推送 `58c8781..5516942` 到 `origin/main`，并用 `api.github.com` 核到远端 sha 一致。
**想切三批切不动**：`main.rs` 里 `mod member_commands;` 与 `mod tracking_writes;` 落在同一 hunk，
`tasks.md` 5.1 段也把写命令宿主化与 reach 整治写在一起；硬拆会产生编译不过的中间提交。
顺手更正上一条的读数：`project_admin_cli` 记成 8 条，**实际 12 条**（`cargo test -p bod --test
project_admin_cli` 复核），tasks 5.3 已改。

**读数**（全部实跑）：`delivery_tracking_cli` **78** · `project_admin_cli` **12** ·
`openapi_contract` **11** · `delivery_read_e2e` **6** · `file_upload_cli` **4** ·
`host_crash_recovery` **2** · `cargo test --workspace` **2222 passed / 0 failed（62 套件）** ·
`fmt --check` RC=0 · `clippy --workspace --all-targets -D warnings` RC=0 ·
`migration-check` **56 脚本 / 112 表 PASS** · `reach --check` **五项全 0，结论「基线与代码一致」**
（116 模块 / 163578 行；补录 13、状态更新 3、消失 0）· `openspec validate --all --strict` **26 passed** ·
`verify-index` **G-50 PASS**。

📦 下次工程卡
- 本次已交付：五条写命令与成员/操作人全部改宿主客户端（5.3 全勾、5.1 五条已迁）、
  冷启动管理权、拒绝留痕搬进宿主、reach 基线 v2；两批提交并推送。
- 下次回来做什么：**5.1 余九条逐条宿主化**，从 `import-git` 起（它只差把 `--db` 换成
  `--descriptor`，最容易先跑通）；`upload` 要先补 HTTP 端点，放到最后。
- 需带来的材料：本档案 + `openspec/changes/s1-zero-agent-workbench/tasks.md` 的 5.1 段 +
  `crates/bod/src/tracking_writes.rs`（照它的形状复制即可）。
- 回访触发条件：九条迁完、5.1 可以勾选时回来；或先做 6.x 的话，必须先修 CR-004/005。

### 2026-11-30 第二十四件：`import-git` 迁完（5.1 第六条），顺手补上第二处「留痕会消失」

**阶段**：⑤ 切片 1 落地，5.1 逐条宿主化的第一条。选它开头是因为它已经被宿主侧的
`POST /api/v1/workbench/assignments`（`kind=import-git`）接住了——桌面工作台「导入已有成果 →
Git」早就在用这条路由，CLI 只是最后一个还没改的调用方。

**一、不新开端点，用已有那条。**
`WorkbenchAssignmentRequest` 里 `path` / `git_ref` / `connection_id` 三个字段本来就是给
`import-git` 留的，注释都写着「仅 import-git」。再开一条 `/delivery-tracking/git-imports`
就是同一件事两个入口，而两者的判定迟早会分叉。迁完之后 CLI 与桌面走**同一份判定**。

**二、契约要为「命令行的真实输入」开口子（第二次，手法相同）。**
请求体补 `title` / `requirement` / `owner_id` / `correlation_id` / `decided_at`。两处细节：
- `requirement` **未给时回落 `acceptance`**。工作台表单只有一个验收输入框，`import-git`
  在库里落的却是需求说明；不回落就得让 11 条既有 HTTP 夹具全部改字段名。
- 响应补 `git: Option<GitCommitImportView>`，**不并进顶层**。`object_id` / `content_sha256`
  只在「宿主真的读了一次提交」时才存在，塞进通用交办回执会让 `import-artifact` 长出四个
  永远为空的字段。用 `skip_serializing_if` 让其他 kind 的回执逐字不变。

**三、`--json` 必须摊平，否则是静默破坏。**
既有脚本按 `body["object_id"]` / `body["content_sha256"]` 取值。若直接输出
`{"git": {...}}`，它们读到的是 `null`——不报错、不告警，只是悄悄没了。所以 CLI 序列化后
把 `git` 段删掉、字段摊到顶层，用例里补 `body.get("git").is_none()` 钉死这个决定。

**四、第二次遇到「留痕凭空消失」，这次先补。**
`POST /workbench/assignments` 原先**没有** `reject_after_trace`——它此前只服务桌面表单，
而桌面表单没有 CLI 那种「拒绝要留一行 denied」的契约。`import-git` 搬过来就会像五条写命令
那样把审计丢掉（旧 CLI 里有一个 `AuditAction::ImportSource` 的 `trace_write_rejection`）。
ImportGit 分支接上 `reject_after_trace`（`Some(project_id)`，项目是点名给的；这点与 `link`
不同，`link` 只知道跟踪项所以留空）。**反证做过**：摘掉那处 →
`import_git_refuses_when_the_operator_is_not_a_member` 的审计断言立刻红
（`一次拒绝留一行审计 left: 0 right: 1`），恢复后转绿。ImportArtifact 分支不用补，
`import_artifact` 内部早就接了。

**五、两个坑，都不是 bug 而是用例在描述一个不存在的入口。**
1. **宿主没有 `--company`**（ADR-0011），它按本机账户解析出的公司固定是 `company-default`。
   夹具原先把成员种在 `c` 下（因为旧 CLI 传 `--company c`），宿主化后一律判
   `GIT_SOURCE_UNAUTHORIZED`，表现像「授权逻辑坏了」。改种子到 `company-default` 才通。
   教训与上次 33 条 `BOD_NOT_FOUND` 同构：**先查准入事实对不对，再怀疑判定**。
2. **重放时 `created_source` / `created_tracking` 返回存档值**。`ImportOutcome::replayed_from`
   恢复的是「那条命令当时做了什么」，只把 `replayed` 改成此刻的事实。第一版用例断言
   `created_source == false`，是错的——照它去改实现，会让重放回执说谎。

**六、读数**（全部实跑）：`git_commit_source_cli` **5**（原 3 + 新增重放 / legacy `--db` 两条）·
`write_commands_without_a_host_refuse_and_create_nothing` 扩到 **6 条**（加 `import-git`）·
`openapi_contract` **11** · `cargo test --workspace` **2224 passed / 0 failed（65 套件）** ·
`fmt --check` RC=0 · `clippy --workspace --all-targets -D warnings` RC=0 ·
`migration-check` **56 脚本 / 112 表 PASS** · `reach --check` **五项全 0，结论「基线与代码一致」** ·
`openspec validate --all --strict` **26 passed** · `verify-index` **G-50 PASS**。

**想一次迁完七条，做不到的地方**：`upload` 卡在没有 HTTP 端点，得先补端点再谈迁；
其余七条（`send-check` / `send-reconcile` / `dispatch` / `dispatch-check` / `deploy-correct` /
`delegate` / `delegate-revoke`）形状各不相同，但都照 `tracking_writes.rs` 复制即可。

📦 下次工程卡
- 本次已交付：`import-git` 整条迁到宿主（5.1 第六条）、契约扩五个可选请求字段 + `git` 回执段、
  留痕补上并做反证、无宿主判据扩到六条。**5.1 仍不勾**（余八条）。
- 下次回来做什么：接着迁 `send-check`（它已有宿主侧判定，缺的只是 CLI 换入口）或
  `delegate` / `delegate-revoke`（两条成对，一起迁省一次夹具改造）。`upload` 留最后。
- 需带来的材料：本档案 + `tasks.md` 的 5.1 段 + `tracking_writes.rs`（`import_git` 是现成模板，
  含「摊平 `--json`」与「`map_err` 里 `reject_after_trace`」两个可复制的写法）。
- 回访触发条件：余八条迁完、5.1 可以勾选时回来；或先做 6.x 的话，必须先修 CR-004/005。

### 2026-11-30 第二十五件：`delegate` / `delegate-revoke` 成对迁完（5.1 第七、八条）

**阶段**：⑤ 切片 1 落地。这两条与前六条不同：**宿主侧根本没有端点**，所以这次不是「换个入口」，
是把「写端口 → 契约 → 路由 → 留痕 → CLI」整条链补出来。

**一、写端口先落，准入不另起一套。**
`TrackingWrite` 加 `create_delegation` / `revoke_delegation`，实现落 `delivery_write`，
准入统一走 `admit_existing_tracking`（`StageAction::Submit`）。委任是「允许持续看哪个目标」，
与观察、关联是同一类主体动作——它不该有自己的一套成员判定。

**二、撤销命令的准入要一个额外查询。**
`RevokeDelegationCommand` 只带委任 ID，过准入需要「它属于哪条跟踪项、哪个目标」。
所以在 `SqliteStore` 上开 `delegation_snapshot`，复用既有的 `delegation_snapshot_by_id`——
不新写一条 SQL，否则快照口径会有第二份，日后必分叉。
先读快照不会泄露存在性：「委任不存在」与「存在但当前主体看不到」最后同答 `NotFound`。

**三、契约踩到一条已有规则，值得记下来。**
第一版给 revoke 写了 404 响应，`rejection_codes_come_from_the_route_itself` 直接报
「404 由框架自动生成，不得在 responses 里重复声明」，十条契约用例一起红。**规则是有效的**，
不是规则缺失——这正是这类门禁该有的样子。删掉 404 后一次 bless 通过。

**四、留痕第三次补。**
两条路由都接 `reject_after_trace`，`project_id=None`（命令只知道跟踪项，如实留空）。
**反证做过**：摘掉 `create_delegation` 那处 → 新用例 `a_refused_delegation_leaves_a_denial_audit`
立刻红（`一次拒绝留一行审计 left: 0 right: 1`），恢复后转绿。同一个用例也钉住撤销被拒留痕。

**五、用例改造（都是「宿主化」的真代价）。**
三条既有委任用例（`--delegation` 的观察门、过期转 stale、撤销后 unknown）从 `--db` 改
`--descriptor`；`delegate_args` 的形参从 `db` 改成 `descriptor`。无宿主判据扩到**八条**
（加 delegate / delegate-revoke），继续钉「没有宿主时八条写命令都不建库」。

**六、读数**（全部实跑）：`delivery_tracking_cli` **79**（原 78 + 新增 1）·
`openapi_contract` **11** · `cargo test --workspace` **2225 passed / 0 failed（65 套件）** ·
`fmt --check` RC=0 · `clippy --workspace --all-targets -D warnings` RC=0 ·
`migration-check` **56 脚本 / 112 表 PASS** · `reach --check` **五项全 0，结论「基线与代码一致」** ·
`openspec validate --all --strict` **26 passed** · `verify-index` **G-50 PASS**。
（全量测试前两轮各因 `LNK1104` 失败，第三轮完整通过——已知的外部瞬时文件锁，不是代码问题。）

📦 下次工程卡
- 本次已交付：`delegate` / `delegate-revoke` 整条宿主化（5.1 第七、八条），含两条新 served 路由、
  四份契约 DTO、`SqliteStore::delegation_snapshot`、两处留痕 + 反证。**5.1 仍不勾**（余六条）。
- 下次回来做什么：迁 `send-check` / `send-reconcile`（两条成对，都是「重验点」，共用一套夹具），
  再迁 `dispatch` / `dispatch-check`（也是成对），最后 `deploy-correct`；`upload` 要先补端点，留末位。
- 需带来的材料：本档案 + `tasks.md` 的 5.1 段 + `tracking_writes.rs`（`import_git` 与
  `delegate` 两个现成模板）；`delivery_api.rs` 的委任段可照抄成 dispatch 的骨架。
- 回访触发条件：余六条迁完、5.1 可以勾选时回来；或先做 6.x 的话，必须先修 CR-004/005。

### 2026-11-30 第二十六件：`send-check` / `send-reconcile` 成对迁完（5.1 第九、十条）

**一、宿主侧原本也没有这两条端点。** 补 `POST /api/v1/delivery-send-intents/{id}/check`
与 `.../reconcile`（均 served）+ 四份契约 DTO；写端口 `TrackingWrite::check_send_intent` /
`reconcile_send_intent`，实现落 `delivery_write`。`main.rs` 删旧实现 251 行，
新实现在 `tracking_writes::send_check` / `send_reconcile`。

**二、命令结构不带 `actor_id`。** 主体由写层从会话主体取，不接受自报；草稿、修订、证据、
通道全由库读——让命令行声明「我认为发的是第几版」正是双点重验要挡的事。

**三、两处事务语义相反，不能合并。**
- 重验：阻断路径在同一段事务里已把意图与草稿转待重审、并写了 `block-send`，所以**必须提交**。
  回滚会让「为什么不能发」这条事实一起消失。
- 对账：被拒时一行都没写，必须**回滚**，留痕只能在事务之外补。

**四、`IntentNotFound` 不走 `deny(NotFound)`。** 那会答通用 `BOD_NOT_FOUND`，把「哪个东西
没找到」这条可操作信息丢掉，CLI 的下一步提示也跟着落空。现在答 **404 + `SEND_INTENT_NOT_FOUND`**：
状态码表示「不存在」，码保留对象前缀。「不存在」与「存在但当前主体看不到」仍同答一个码，
不枚举存在性。

**五、`result` 在 DTO 里保持字符串。** 改成枚举会在 serde 解析阶段变成 `BOD_INVALID_ARGUMENT`，
把 `SEND_RECONCILE_RESULT_INVALID`（CLI 与库层同一个码）里「你写错了哪个词」丢掉。CLI 侧
同一取值域**先本地挡一次**（`--result delivered` 不连宿主）：这条拒绝不归属任何业务对象，
没有事务可回滚，拿它写 `denied` 只能填猜测。

**六、留痕不重复计。** 重验的 `SEND_BLOCKED` 已在事务内写过 `block-send`，handler 直接返回；
只有零写入的拒绝才走 `reject_after_trace`。对账被拒一律补一条（`reconcile-send`）。
**两条都反证过**：分别摘掉 → `a_refused_reconcile_leaves_a_denial_audit` 与
`a_refused_send_check_leaves_a_denial_audit_and_no_state_change` 各自红在
`一次零写入的拒绝留一行审计 left: 0 right: 1`，恢复后转绿。

**七、用例改造（宿主化的真代价）。** 五条既有用例 `--db` → `--descriptor`；
`acceptance_sb05` 在「停宿主 → 直接改库造失效证据」之后**再起一个宿主**（写命令不再自己开库）；
`sb06` 与 `a_rollback_after_an_unknown_dispatch_...` 同批转换；无宿主判据扩到**十条**。

**八、读数**（全部实跑）：`delivery_tracking_cli` **79** · `openapi_contract` **11** ·
`cargo test --workspace` **2225 passed / 0 failed（65 套件）** · `fmt --check` RC=0 ·
`clippy --workspace --all-targets -D warnings` RC=0 · `migration-check` **56 脚本 / 112 表 PASS** ·
`reach --check` **五项全 0，结论「基线与代码一致」** · `openspec validate --all --strict`
**26 passed** · `verify-index` **G-50 PASS**。

📦 下次工程卡
- 本次已交付：`send-check` / `send-reconcile` 整条宿主化（5.1 第九、十条），两条新 served 路由、
  四份契约 DTO、两处留痕 + 两次反证。**5.1 仍不勾**（余四条）。
- 下次回来做什么：迁 `dispatch` / `dispatch-check`（成对，`dispatch` 已有 served 端点
  `POST /api/v1/delivery-send-intents/{id}/dispatch`，可直接复用），再 `deploy-correct`；
  `upload` 要先补端点，留末位。
- 需带来的材料：本档案 + `tasks.md` 5.1 段 + `tracking_writes.rs`（`send_check` 是最接近的模板：
  「一个路径参数 + 可选审计语境 + 拒绝码翻下一步」）。
- 回访触发条件：余四条迁完、5.1 可以勾选时回来；或先做 6.x 的话，必须先修 CR-004/005。

### 2026-11-30 第二十七件：`dispatch` / `dispatch-check` 成对迁完（5.1 第十一、十二条）

**一、先纠正一处会误导人的同名。** 宿主已有 `POST /api/v1/delivery-send-intents/{id}/dispatch`，
但它走的是 `file_upload_channel::dispatch_registered_upload`——**真的写出文件**。这次要迁的是
P10 的「制品分发意图」（`accept_delivery_dispatch`），只登记「哪一版制品、经哪条获准通道、
发往哪个目的地」，`delivery_status` 恒 `unknown`。两条路径同叫 dispatch，判定与副作用全不同，
不能复用。新增 `POST /api/v1/delivery-tracking/{id}/dispatches` 与
`POST /api/v1/delivery-dispatches/{id}/check`（均 served）+ 四份契约 DTO。
`main.rs` 删旧实现 **336 行**。

**二、写层命名刻意避开单用 `dispatch`。** 叫 `accept_dispatch_intent` / `recheck_dispatch_intent`：
与外发那条 `dispatch_send_intent` 并列时不至于读错。`actor_id` 由装配方从会话主体填
（`--as` 照旧拒绝：对外动作的归属不接受自报）——与 `NewDispatch.actor_id` 是同一位置。

**三、事务语义又是相反的（与 send 一对同形，但别类推）。**
- `accept` 被拒时一行都没写，业务事务**必须回滚**，留痕在事务外补。审计记的项目是
  **请求点名给的那个**，即便它与跟踪项不符——记「调用方声称什么」比记「事后推断它想说什么」诚实。
- `recheck` 的阻断路径已在事务里把意图转待复核并写了 `block-dispatch`，**必须提交**；
  且 `DISPATCH_BLOCKED` 不再补 `denied`，否则一次阻断会被记成两条。

**四、`write_failed` 给 Dispatch 补了显式映射。** `IntentNotFound` 与 `TrackingNotFound` →
**404 + 原码**：`DISPATCH_INTENT_NOT_FOUND`（抄错 ID）与 `DISPATCH_TRACKING_NOT_FOUND`
（跟踪项被删）指向不同的下一步，合成一个码就丢了这条信息。其余仍落兜底 422。
与「不存在 / 不可见同答一码」不冲突：两者都不枚举存在性。

**五、两次反证都做过。** 分别摘掉两处 `reject_after_trace`：`dispatch_rejects_leave_a_denial_audit_and_no_intent`
红在 `一次拒绝留一行审计 left: 0 right: 1`；`a_refused_dispatch_check_leaves_a_denial_audit_and_no_state_change`
红在 `left: 0 right: 1`。恢复后各自转绿。

**六、用例里有两处必须让宿主先退场。** `tracking_versions_shows_accepted_and_dispatched_revisions`
读的是 `tracking versions`（只读直连，5.2 才迁）；`accept_one_dispatch` 辅助的调用方是
`deploy-correct`（直连写，5.1 最后一条）。写路径不共用同一个写连接，所以「起宿主受理 → 停宿主 → 直连」。
（第二十八件更正：纠正也走宿主之后这条理由消失，该辅助已改为在调用方已起好的宿主上跑。）
无宿主判据扩到**十二条**（加 dispatch / dispatch-check）。

**七、读数**（全部实跑）：`delivery_tracking_cli` **79** · `openapi_contract` **11** ·
`cargo test --workspace` **2225 passed / 0 failed（65 套件）** · `fmt --check` RC=0 ·
`clippy --workspace --all-targets -D warnings` RC=0 · `migration-check` **56 脚本 / 112 表 PASS** ·
`reach --check` **五项全 0，结论「基线与代码一致」** · `openspec validate --all --strict`
**26 passed** · `verify-index` **G-50 PASS**。

📦 下次工程卡
- 本次已交付：`dispatch` / `dispatch-check` 整条宿主化（5.1 第十一、十二条），两条新 served 路由、
  四份契约 DTO、两处留痕 + 两次反证。**5.1 仍不勾**（余两条）。
- 下次回来做什么：迁 `deploy-correct`（照 `tracking_writes.rs` 的模子，宿主侧要先补
  `POST /api/v1/delivery-dispatches/{id}/corrections` 或同形的纠正端点）；最后 `upload`——
  它卡在没有 HTTP 端点，得先补端点再谈迁，所以放末位。
- 需带来的材料：本档案 + `tasks.md` 5.1 段 + `tracking_writes.rs`（`dispatch` / `dispatch_check`
  是最接近的模板：路径参数 + 六项绑定 + 拒绝码翻下一步）。
- 回访触发条件：两条迁完、5.1 可以勾选时回来；或先做 6.x 的话，必须先修 CR-004/005。

### 2026-11-30 第二十八件：`deploy-correct` 迁完，5.1 只剩 `upload`（5.1 第十三条）

**一、宿主侧先补端点。** `POST /api/v1/delivery-dispatches/{id}/corrections`（`served`）+ 两份契约
DTO（`DeployCorrectionRequest` / `DeployCorrectionResponse`）；写端口
`TrackingWrite::accept_deploy_correction`，实现落 `delivery_write::accept_deploy_correction`
（事务：受理点被拒时一行未写，**回滚**，留痕在事务外补）。`main.rs` 删旧实现 **215 行**
（1680–1894），新实现在 `tracking_writes::deploy_correct`。

**二、请求刻意只有四项 + 两项审计语境。** **没有** `project_id` / `target_id` /
`dest_environment` / `dest_identity`：这四项由原动作继承（store 从 `delivery_dispatches` 读出来
写进行里）。MP-T6 要防的正是「纠正时把东西投到另一个地方」，给调用方一个填写的机会就多一类
这种失败。CLI 侧 `--target` / `--dest-environment` / `--dest-identity` 三个开关**明确拒绝并说明
为什么**——不是「不支持」，是语义上不该存在。

**三、`write_failed` 补一条 404。** `DeployCorrectionError::OriginalNotFound` → **404 + 原码**
`DEPLOY_CORRECTION_ORIGINAL_NOT_FOUND`（与 P10 两条 404 同形：不枚举存在性，但保留「哪个东西
没找到」这条可操作信息）；其余纠正错误仍落兜底 422（验收未过、授予不生效、逐次批准缺失或不属
该授予、幂等键复用、原动作结果未知——最后这条是 MP-T6 的核心判定，要人先对账）。

**四、留痕项目范围如实留空，并做了反证。** 本端点不接受调用方自报项目，拒绝时连原分发行都
可能不存在，填一个「从请求里捡来的项目」比留空更糟，所以是 `reject_after_trace(..., None)`。
摘掉这处 → `deploy_correct_reports_a_missing_original_dispatch` 红在
`宿主侧的零写入拒绝也要在事务外留一行 denied left: 0 right: 1`，恢复后转绿。

**五、准入刻意不加成员闸门（**上报待定**，不是遗漏）。** 与 P10 受理同形：命令只带原动作 ID，
判定全部读库里已登记的事实（验收、通道策略、授予、逐次批准），`requested_by` 由装配方从会话
主体填。加一道 `admit_existing_tracking` 会造出 CLI 直连时没有的拒绝类（「非成员纠正被拒」），
那是**行为变更**而不是宿主化的必然结果，故未擅动——与 `reconcile_send_intent` 缺少
`StageRequirement::Release` 那条一并交用户定夺。

**六、一次自己造成的事故，照记。** 清反证残留时用整行批删，误伤了同文件的
`accept_tracking_dispatch`——两处注释首句相同（「受理点的拒绝回滚了业务事务」），脚本按首个匹配
删掉了半段。`cargo check` 报 `unclosed delimiter` 才暴露；已按原文复原，并重跑该函数相关用例
（`dispatch_rejects_leave_a_denial_audit_and_no_intent` 等）与全量门禁确认。教训：**批删只按
唯一上下文或行号，且改完立刻编译**；`delivery_api.rs` 里同构注释极多，不能靠首句定位。

**七、用例改造。** 四条既有用例 `--db` → `--descriptor`；`accept_one_dispatch` 改成「在调用方
已起好的宿主上跑一次分发」——写路径现在共用同一个写连接，上一批「先停宿主」的理由消失。
「结果未知」与「停用授予」两条仍需停宿主直写库造事实，随后**再起一个宿主**。新增
`deploy_correct_reports_a_missing_original_dispatch`（404 码 + 拒绝留痕 + 业务零行）。
「不得另指定目标」那条不再造库，改成断言**库文件根本没被创建**（比「零行」更强）。
无宿主判据扩到**十三条**（加 deploy-correct）。

**八、读数**（全部实跑）：`delivery_tracking_cli` **80**（79 + 新增 1）· `openapi_contract` **11** ·
`cargo test --workspace` **2226 passed / 0 failed（65 套件）** · `fmt --check` RC=0 ·
`clippy --workspace --all-targets -D warnings` RC=0 · `migration-check` **56 脚本 / 112 表 PASS** ·
`reach --check` **五项全 0，结论「基线与代码一致」** · `openspec validate --all --strict`
**26 passed** · `verify-index` **G-50 PASS**。工作区未提交：12 文件 **+5153 / −1877**。

📦 下次工程卡
- 本次已交付：`deploy-correct` 整条宿主化（5.1 第十三条），一条新 served 路由、两份契约 DTO、
  一处 404 映射、一处留痕 + 一次反证。**5.1 仍不勾**（余一条 `upload`）。
- 下次回来做什么：① `upload` 是 5.1 最后一条，但它卡在**没有 HTTP 端点**——要先决定是把
  「写入已登记本地目录」做成 `POST /api/v1/delivery-send-intents/{id}/upload`（然后 CLI 只是换
  入口），还是承认它属于渠道适配器、不宿主化（那就要在 tasks.md 里改判据，不能含糊过去）；
  ② 未定夺的两条准入口径（本批的 deploy 纠正、上一批的 `reconcile_send_intent`）需要用户先定
  行为，再动代码。
- 需带来的材料：本档案 + `tasks.md` 5.1 段 + `tracking_writes.rs`（`deploy_correct` 与
  `dispatch` 是最接近的两个模板）+ `file_upload_channel.rs`（`upload` 的实际写出点）。
- 回访触发条件：`upload` 定性之后、5.1 可以勾选时回来；或先做 6.x 的话，必须先修 CR-004/005。

### 2026-11-30 第二十九件：`upload` 迁完，**5.1 勾选**（5.1 第十四条）

**一、上一张卡的定性是错的，先更正。** 卡上写「`upload` 卡在**没有 HTTP 端点**」——不对。
`POST /api/v1/delivery-send-intents/{id}/dispatch`（3.4 就入库、`served`）的实现就是
`dispatch_registered_upload` → `upload_file`，真的是它写出站文件。上一批我给 `dispatch` 新开路由时
写下「那条真写文件」，那时就已经有答案了，却把「P10 制品分发意图」和「文件外传」两件事混在一张卡上。
所以 `upload` 不是「先补端点再谈迁」，而是「CLI 还在自己开库」。这批只改客户端。

**二、CLI 侧改动。** 新 `tracking_writes::upload`（`--descriptor` / `--intent` / `--project` /
`--connection` / `--correlation` / `--decided-at` / `--json`），`main.rs` 删旧实现 **155 行**，并删掉
`RejectionTrace` + `trace_write_rejection` **71 行**——留痕责任整体搬到宿主后，这两样在 `main.rs` 里
已无调用点，留着就是第二套答案。

**三、`--path` 从「必填」改为「明确拒绝」。** 设计写的是「目的地目录仍只在渠道登记时绑定」
（`s1-zero-agent-workbench/design.md` 第 96 行），而 `admit_channel` 本来就用登记身份校验调用方给的
路径。命令行再写一次目录收益为零，风险是把「投到另一个地方」降级成一次参数手误。拒绝文案说清
**不是不支持，是语义上不该存在**，并给替代动作。（**更正，5.2 发现**：这里原先写的是「`bod channel list --json` 核对」——那条命令不存在，`channel` 只有 register / revoke；已改成 `bod channel revoke` → 按新目录重登记。）
`--digest` / `--commit` 的拒绝原样保留。

**四、契约加两项可选审计语境。** `DispatchSendRequest` 增 `correlation_id` / `decided_at`
（缺省仍由宿主取当下）。不加这两个字段，CLI 的 `--correlation` / `--decided-at` 会变成「收下了但
不生效」——那比拒绝更糟。`path` / `bytes` 仍是未知字段、仍回 422，3.4 的用例没动。

**五、留痕缺口补上并反证。** `admit_file_upload` 的拒绝（未登记、非发布操作人、结果未知、意图
不存在）在存储层零写入，旧 CLI 靠 `trace_write_rejection` 补一行 `denied`，宿主化后它会凭空消失。
现在 `dispatch_tracking_send` 接 `reject_after_trace(..., Some(project_id))`；**唯独 `SEND_BLOCKED`
不补**——证据失效那一步已在同一事务提交「为什么不能发」，再补就是一次阻断记两条。
摘掉这处 → `a_rejected_upload_leaves_a_denial_audit_in_the_host` 红在
`left: [] right: ["denied|upload-file:FILE_UPLOAD_UNAUTHORIZED|corr-upload-rejected"]`，恢复后转绿。

**六、`write_failed` 顺手修一条。** `FileUploadError::IntentNotFound` 原本走 `deny(NotFound)`，回通用
`BOD_NOT_FOUND`；改成 **404 + 原码** `FILE_UPLOAD_INTENT_NOT_FOUND`，与 `Send` / `Dispatch` /
`DeployCorrection` 三处同形：不枚举存在性，但不丢「哪个东西没找到」。

**七、用例改造。** `file_upload_cli` 四条 `--db` → `--descriptor`，夹具改成「登记渠道（直连，
5.1 只覆盖 `bod tracking` 这一族）→ 起宿主 → 之后全程宿主」；新增 `stop_host()` + 再取描述文件，
用来测「写出后宿主退出、重开按相同摘要补记回执」——这条原本的意义（2.3 的关开补记）因此还在。
新增 `upload_refuses_a_path_argument`：断言拒绝理由 + 目的地零文件 + 回执零行，防「悄悄忽略参数」。
无宿主判据扩到**十四条**（加 upload），表至此覆盖全部写子命令。

**八、读数**（全部实跑）：`delivery_tracking_cli` **80** · `file_upload_cli` **5**（4 + 新增 1）·
`bod-app` lib `delivery_api` **61**（60 + 新增 1）· `openapi_contract` **11** ·
`cargo test --workspace` **2228 passed / 0 failed（65 套件）** · `fmt --check` RC=0 ·
`clippy --workspace --all-targets -D warnings` RC=0 · `migration-check` **56 脚本 / 112 表 PASS** ·
`reach --check` **五项全 0，结论「基线与代码一致」** · `openspec validate --all --strict`
**26 passed** · `verify-index` **G-50 PASS**。工作区未提交。

📦 下次工程卡
- 本次已交付：`upload` 宿主化（5.1 第十四条），**5.1 勾选**。契约 +2 可选字段、一处 404 映射、
  一处留痕 + 一次反证、`--path` 改为拒绝。五批累积仍未提交（12 文件，等用户说「提交」）。
- 下次回来做什么：① **5.2**——只读子命令改 `open_existing_readonly`，验证「缺库报错不建库」。
  现在是 5.1 已闭合、5.2 还没动的状态，趁 CLI 侧记忆热的时候做最省。② 再往后是 6.x 桌面 Vue，
  **动手前先修 CR-004 / CR-005**（档案里挂着）。
- 需带来的材料：本档案 + `tasks.md` 5.2 段 + `crates/bod/src/main.rs` 的只读命令族
  （**更正：`channel list` 不存在**，`channel` 只有 register / revoke 且都是写命令；
  只读族实际是 `observe` / `tracking` / `tracking evidence` / `tracking versions` /
  `sources` / `coordination gaps` / `coordination resume` 七条）。
- 仍待用户定夺（两处，别自行改判）：`reconcile_send_intent` 存储层没有 `StageRequirement::Release`；
  `accept_deploy_correction` 与 P10 受理一样没加成员闸门。补任一处都是**行为变更**。
- 回访触发条件：5.2 做完，或用户要提交这五批改动时回来。

### 2026-12-01 第三十件：5.2 只读子命令的库契约，**§5 全部勾完**

**一、先核实现状，别照着卡片改代码。** 卡上写的是「只读子命令**保持** `open_existing_readonly`」——
把七条读命令逐个看过，它们**全部**已经走 `open_readonly_for` → `open_existing_readonly`
（`observe` / `tracking` / `tracking evidence` / `tracking versions` / `sources` /
`coordination gaps` / `coordination resume`）。所以 5.2 不是待改实现，是**待补判据**：
原先只有 `tracking` 与 `sources` 两条被验过，另外五条一条都没验——「实现是对的」
和「有人能发现它变错」是两件事，这一轮补的是后者。

**二、新用例文件 `crates/bod/tests/read_only_cli.rs`（5 条）。** 七条命令放进一张表，
每条带上除 `--db` 之外的必填参数——这一列不是装饰：必填项缺失时命令在**解析阶段**就退出，
根本走不到开库那一步，于是「缺库不建库」会被测成「缺参数不建库」，看着绿，其实没验到。

**三、0 字节库才是「不跑迁移」的硬证据。** 只验「缺库不建库」有一条漏网路径：
「先建库、跑迁移、再发现查不到东西」——文件确实被创建了，只是断言「不存在」把它一起挡了。
改成预先放一个 0 字节文件：迁移一旦跑过它立刻变成几十 KB，所以「文件大小不变」
是「没跑迁移」的硬证据，不是推断。反证时这条最先红（`SqliteStore::open` 版本下
`observe` 甚至开始返回一份正常读数）。

**四、help 断言当场抓到一个真缺口：`observe` 的实现是只读的，help 却没写「只读」。**
原句只有「读现有表算 §9 观测读数」。已补，并把「这张表就是名单」写进 `open_readonly_for`
的文档注释——原先那句「三个读命令的 help 一直写着『只读』」本身就是错的（`observe` 从未写过），
一并改掉。help 的判据是**集合相等**：写「只读」的命令集合 = 七条读命令 + `serve`。
`serve` 是**显式例外**：`--readonly` 说的是挂载方式（不取写锁、不改 epoch），写宿主照样写库。
把它列进期望集合而不是用 `if key != "serve"` 过滤掉，是为了让「为什么它可以有这两个字」
写在代码里——过滤掉例外，等于把例外藏起来。

**五、顺手修两条指向不存在命令的提示（5.1 遗留的真缺陷）。** `tracking upload` 拒绝 `--path`
时让人「用 `bod channel list --json` 核对这条渠道登记的目录」——**`channel` 只有 register /
revoke，没有 list**（`channel_commands::run` 对其它子命令直接报「仅支持 register/revoke」）。
照做的人只会拿到另一条错误。已改成「要换目录，先 `bod channel revoke` 撤销旧登记，再按新目录
`bod channel register --path` 重新登记」；`FILE_UPLOAD_IDENTITY_MISMATCH` 那条同样改。
用例加一句断言：提示里必须出现**可执行的撤销命令**（上一版只说「先撤销登记」四个字，没有命令名）。
反证做过：把 `bod channel revoke` 从提示里删掉 → `upload_refuses_a_path_argument` 红在
`换目录的下一步要给出可执行的撤销命令`。

**六、三次反证**（全部复原后转绿）：
① `open_readonly_for` 临时换回 `SqliteStore::open` → 三条红（`observe` 缺库 exit 0 且库被创建；
0 字节库被迁移后照常返回读数；父目录被 `create_dir_all` 建出来）；
② 摘掉 `observe` help 里的「只读」→ help 断言红；
③ 给写命令 `tier decide` 挂上「只读」→ 集合比对红在 `left` 多出 `"tier decide"`。

**七、用例迁移。** 旧的两命令循环（`read_commands_refuse_missing_db_instead_of_creating_it`）
从 `delivery_tracking_cli` 撤掉（80 → 79），原地留一行指路注释：一个判据两份用例，迟早只改一份。

**八、读数**（全部实跑）：`read_only_cli` **5**（新套件）· `delivery_tracking_cli` **79** ·
`file_upload_cli` **5** · `openapi_contract` **11** · `cargo test --workspace`
**2232 passed / 0 failed（66 套件）** · `fmt --check` RC=0 · `clippy --workspace --all-targets
-D warnings` RC=0 · `migration-check` **56 脚本 / 112 表 PASS** · `reach --check`
**五项全 0，结论「基线与代码一致」** · `openspec validate --all --strict` **26 passed** ·
`verify-index` **G-50 PASS**。工作区未提交。

📦 下次工程卡
- 本次已交付：**5.2 勾选**，§5（CLI 改宿主客户端）三条全部闭合；顺带修掉两条指向不存在命令的
  错误提示。累积**六批 + 本轮**仍未提交（14 文件，其中 `read_only_cli.rs` 是新文件）。
- 下次回来做什么：① **提交**。六批改动压在一个工作区里，越堆越难拆——建议按
  `import-git` / `delegate` / `send-check+reconcile` / `dispatch+check` / `deploy-correct` /
  `upload` / `5.2 只读契约` 拆七个提交，每个都自带读数。② 提交之后进 **6.x 桌面 Vue**，
  **动手前先修 CR-004 / CR-005**（档案里挂着，属于「实现前必须先解决」的那一类）。
- 需带来的材料：本档案 + `tasks.md` §6 段 + CR-004 / CR-005 的原始记录 + `crates/bod-desktop/`
  当前状态（6.x 是 0/7）。
- 仍待用户定夺（两处，别自行改判）：`reconcile_send_intent` 存储层没有 `StageRequirement::Release`
  （同组 `send-check` 有）；`accept_deploy_correction` 与 P10 受理一样没加成员闸门。
  补任一处都是**行为变更**，不是宿主化的必然结果。
- 回访触发条件：准备提交时回来（那时需要把七批拆开并逐批跑门禁）；或进 6.x 之前回来修 CR-004/005。


**九、提交落点（2026-12-01）。** 上一张卡建议"拆七个提交"，**这条建议当场被自己否掉了**：
七个批次在 `delivery_api.rs` / `tracking_writes.rs` / `main.rs` 里是**逐 hunk 交错**的
（例：`TrackingWrite` trait 里委任、对账、分发三段新增挨着写），按批切必须对同一文件做
hunk 手术；而这类中间态我**不会去跑门禁**——那等于交六个"没人见过它绿"的提交，
其中几个还会因为 trait 方法有了、impl 没跟上而编译不过。拆分的意义是"每个提交都能被单独
验证"，做不到这一点时，拆得越细越假。故改为**两个可按路径切分、各自可验证**的提交：

- `e3c48c8` feat: 切片 1 §5 闭合——九条写命令与七条读命令全部走本机宿主（12 文件，
  +5500/−2109；含 `verification/openapi.json` 重生成与新增 `tests/read_only_cli.rs`）。
  提交前在同一棵树上实跑：workspace **2232/0（66 套件）**、fmt 0、clippy 0。
- `fea4258` docs: 5.1 / 5.2 收尾记录、三处更正与两处待定事项（2 文件，+472/−4）。
  提交后跑 openspec **26 passed**、`verify-index` **G-50 PASS**。

已推 `34154f2..fea4258` 到 `origin/main`（`ssh://git@140.82.113.36:443`，`HostKeyAlias=github.com`），
`api.github.com/repos/F31/bod/commits/main` 核到远端 sha 与本地一致，`refs/remotes/origin/main`
已随手动更新（推到 URL 不会自动更新跟踪引用）。
### 2026-12-01 第三十一件：6.1 落地 Vue 3.5 + Vite 6，并把「Rust 侧无前端依赖」做成守卫

**一、先更正上一张卡，这次错在我。** 卡上连写两轮「进 6.x 之前必须**先修 CR-004 / CR-005**」。
核过之后：CR-004 在 ADR-0004 `accepted` 时已完成（契约从 `ROUTES` 投影、`verification/openapi.json`
入库、漂移检查在 CI）；CR-005 的 `store.rs` 拆分 2026-11-22 已提交（现 908 行主文件 + 32 个子模块）。
两条都不是 6.x 的前置。6.1 真正的排序前提写在它自己那行——「在 3.x/4.x `served` 之后」，
而 3.1–3.7、4.1–4.4 **全部已勾**。把早已完成的事当成阻碍，等于用一句过期结论拖住整条线。

**二、版本与锁定。** `vue@3.5.46`、`vite@6.4.6`、`@vitejs/plugin-vue@6.0.11`、`vue-tsc@3.3.14`，
**全部精确版本**（不写 `^`、不写 `latest`，ADR-0012 的「禁止浮动 latest」）；`package-lock.json` 入库，
CI 走 `npm ci`（本次按这条路径重装复跑）。许可证均 MIT；`typescript` 为 Apache-2.0，沿用 `^5.9.2`（实测 5.9.3）。
本机 Node `v22.22.2` / npm `10.9.7`；`plugin-vue@6` 要求 Node `>=22.12.0`，22.22.2 满足，
与目标 26.13.1 的差距仍是一次未做的决策，不顺手升级。

**三、构建链换成 Vite，删掉第二套。** `typecheck` 改 `vue-tsc --noEmit`（覆盖 `src` 与 `vite.config.ts`）
→ `test`（`tsc -p tsconfig.test.json` 只编 `connection.ts` 与其用例，再 `node --test`，**8/8**）→
`build`（`vue-tsc` + `vite build` → `dist/`）。`tsconfig.build.json` 与 `scripts/copy-static.mjs` 删除：
Vite 接管入口与资源后，留着「tsc 编 main.ts + 复制 html」就是两套构建各说各话。

**四、原生 DOM 页按 ADR-0012 §5 收掉。** `main.ts` 从「查 DOM 节点写文本」改为 `createApp(App)`；
新 `App.vue` 只负责把结论画出来，判读仍然全在 `connection.ts`（`describe` / `closeOutcome` /
`redact` / `parseCloseAction`），所以 8 条纯逻辑用例一行没改就继续有效。保留 `#state` / `#action`
两个 id，headless 夹具与人工核对脚本不受影响。

**五、「Rust crate 不出现 vue/vite」做成守卫，而不是我这次 grep 一下。** `xtask verify --stage P0`
新增 `[G-1b]`，扫 `crates/*`、`xtask`、根清单与 Tauri 壳，识别内联 `vue = "3"` 与表形式
`[dependencies.vue]`（含 `[target.'cfg(..)'.dev-dependencies.vite]`）。
**第一版只认内联写法**，反证时把 `[dependencies.vue]` 塞进 `xtask/Cargo.toml`，`[G-1b]` 照样 PASS——
这不是「守卫通过」，是**守卫有洞**。改成按段解析后重新反证：`[G-1b] FAIL … dependencies.vue`、
`verify` 退出码 1，复原后 PASS。补了 3 条用例（内联 / 表形式 / 前缀同名不误报）。

**六、一条策略事实，必须写在明面上。** `docs/` 是**整目录** gitignore（`.gitignore:54`，
注释写「文档与规格手册只保留在本机，不进入版本库」），`git ls-files docs` 为 0。所以 6.1 要求的
「回填 `docs/compat/toolchain.md`」我只能落在本机：§6 记了版本、许可证、peer、engines、Node 实测与
构建链；`docs/spec-notes/p0-desktop.md` 里过时的 `copy-static.mjs` 表述就地标注「6.1 已取代」。
入库的等价证据是 `tasks.md` 6.1 的读数、`AGENTS.md` 第 32 条的边界说明与 `[G-1b]` 本身。
不把这条说清楚，后人会以为文档在库里、或者以为我没做。

**七、读数**（全部实跑）：`npm ci` rc=0 · `npm run typecheck` rc=0 · `npm test` **8 tests / 8 pass / 0 fail**
· `npm run build` rc=0（`dist/index.html` + `assets/index-*.css|js`，67.15 kB / gzip 26.96）·
`cargo test --workspace` **2235 passed / 0 failed（66 套件）** · `cargo test -p xtask` **68** ·
`--self-test` PASS · `migration-check` **56 脚本 / 112 表** · `reach --check` **五项全 0，结论「基线与代码一致」**
· `openspec validate --all --strict` **26 passed** · `verify-index` **G-50 PASS** · fmt / clippy `-D warnings` RC=0。

📦 下次工程卡
- 本次已交付：6.1（**勾选**），Vue 3.5 + Vite 6 入库锁定，`[G-1b]` 守卫上线，一次反证抓到并修掉守卫的洞。
- 下次回来做什么：**6.2**——从 `verification/openapi.json` 生成 DTO，页面禁止手抄业务字段。
  验证是反向的：改契约里一个字段名，生成类型必须编译失败或漂移检查失败。
- 需带来的材料：本档案 + `tasks.md` 6.2 + ADR-0004 + `apps/workbench/src/connection.ts` 里手写的
  `interface`（CR-004 的遗留物，正是 6.2 要消灭的对象）+ `verification/openapi.json` 的 `components.schemas`。
- 两个已知坑：① 本机 npm 元数据请求曾慢到 22 秒/次，生成器优先复用 devDependency 里已有的工具
  或直接由 xtask 生成，不要为「标准做法」再拉一串包；② `docs/` 不入库，凡是要留证据的说明，
  写进 `tasks.md` / 档案 / 代码注释，别只写进 docs。
- 仍待用户定夺（两处，别自行改判）：`reconcile_send_intent` 存储层缺 `StageRequirement::Release`；
  `accept_deploy_correction` 与 P10 受理一样缺成员闸门。补任一处都是行为变更。
- 回访触发条件：6.2 做完（那时可顺带看 6.3 的屏幕是否已经可以直接落）或用户要提交时回来。

### 2026-12-01 第三十二件：6.2 从契约生成工作台 DTO，并把「手抄」做成两条守卫

**一、先核一件事：卡上说的「CR-004 的遗留物」并不准确。** 上一张卡写
「`apps/workbench/src/connection.ts` 里手写的 `interface`（CR-004 的遗留物，正是 6.2 要消灭的对象）」。
读过之后：`connection.ts` 里的 `ConnectionState` / `CloseOutcome` 是**界面状态**（驼峰、`stop`/`reason`
这类展示用字段），不是契约 DTO 的手抄。真正手写形状的是 `App.vue` 的 `RawConnectionStatus`
（`instance_id` / `spawned_by_desktop` / `close_action`），而它对应的是 Tauri 命令 `connection_status`，
**根本不在 OpenAPI 契约里**（`apps/desktop/shell/src/main.rs:88`，`serde::Serialize` 的私有结构）。
所以 6.2 能消灭的是「HTTP 契约字段的手抄」，桥接形状要么另立契约、要么归桥接白名单——
后者是 6.6 的范围，不在这一刀里硬塞。

**二、生成器放 xtask，不引 npm 生成器。** 上张卡自己记的坑：本机 npm 元数据曾慢到 22 秒/次，
不必为「标准做法」再拉 `openapi-typescript` 一整条链。xtask 已有 `serde_json`，
`xtask/src/workbench_dto.rs` 六百余行（含 7 条单测）就够：读 `verification/openapi.json`，
写 `apps/workbench/src/generated/api.ts`（**601 行 / 70 个组件 = 58 对象 + 12 枚举**）。
npm 侧只留入口（ADR-0012「生成 DTO 的入口写进构建脚本」）：`npm run gen:api` / `npm run api:drift`。

**三、生成器不猜，宁可报错。** 已覆盖 `$ref`、`enum`、`anyOf`/`oneOf`（`[T, {"type":"null"}]` →
`T | null`）、`type: ["x","null"]`、`array`+`items`、四种标量、内联对象；
**没覆盖的一律 `Err`**：`additionalProperties` 映射表、多类型联合、内联空对象、空枚举、
指向不存在组件的 `$ref`。理由不是洁癖——回落 `any` 等于把「字段名写错也能编译」放回来，
那正是 6.2 要消灭的东西。字段名保持 `snake_case`、不生成 `description`、
组件与字段都排序、LF + 末尾单换行，否则两次运行顺序不同就让漂移检查变成噪音。

**四、两条守卫，不是一次 grep。** `xtask verify --stage P0` 新增：
`[G-1c]` 生成物与「按当前契约重新生成」逐字相等，不一致时打印**第一处不同行**（左磁盘、右契约）；
`[G-1d]` `apps/workbench/src` 下除 `generated/` 外不得声明与契约组件同名的 `interface`/`type`。
`[G-1d]` 只查类型名是有意的：字段级复制在 TS 里不可靠区分（`{ pid, address }` 既可能是桥接形状
也可能是契约子集），字段级防线是反向验证本身，写成「按字段名黑名单扫源码」只会制造误报然后被关掉。

**五、三次反证（都实跑，复原后转绿）。**
① 改契约：`DeliveryTrackingView.tracking_id` → `tracking_ref`（连 `required` 一起改）不重生成 →
`workbench-dto --check` 与 `verify` 均 rc=1，报文精确到
`第 258 行，磁盘上 tracking_id: string; 契约生成 tracking_ref: string;`；
② 手抄：往 `src/` 放 `export interface DeliveryStatus {}` → `[G-1d] FAIL …:2 手写了契约类型 DeliveryStatus`，rc=1；
③ 编译：一次性探针 `src/__reverse_probe.ts` 写 `return view.tracking_id`——契约改名前 `vue-tsc` 通过，
按改过的契约重新生成后报 `TS2339: Property 'tracking_id' does not exist on type 'DeliveryTrackingView'`。
探针与改动均已删除，契约 `git checkout` 复原。

**六、生成物再独立交叉核对一遍。** 不信「生成器自己说对」，用 Python 独立读契约与生成物比
字段集合、可选性、枚举取值：58 个接口 + 12 个枚举，**问题 0**（多/少字段、可选性反转、枚举差集全查）。

**七、边界，写在明面上，免得下一个人误读成「已完全消灭手抄」。**
① 页面此刻**还没有任何 HTTP 调用**（6.3 才落第一屏），所以「页面禁止手抄」当前是空真 +
`[G-1d]` 守着；TS 级「编译失败」这次靠一次性探针证明，真正使用点的证明要等 6.3；
② `App.vue` 的 `RawConnectionStatus` 仍是手写桥接形状，`[G-1d]` 按契约组件名匹配所以不误报它，
归 6.6；
③ 契约 `description` 变化**不会**触发 `[G-1c]`（生成物只含结构），字段名/必填/类型/枚举值变化才会；
④ 整数统一 `number`，超 2^53 的 `uint64` 会丢精度，生成物头部已写明。

**八、读数**（全部实跑）：`cargo xtask workbench-dto` 70 组件 · `--check` rc=0 ·
`verify --stage P0` G-1/G-1b/G-1c/G-1d/AGENTS/G-50 全 PASS · fmt 0 · clippy 0 ·
`cargo test -p xtask` **75** · migration 56 脚本/112 表 · reach 五项 0（结论「基线与代码一致」）·
workspace ⟨WS⟩ · npm `typecheck` / `test` 8/8 / `build` 全 0。

📦 下次工程卡
- 本次已交付：6.2（**勾选**）——契约 → TS 的生成器、`[G-1c]` 漂移、`[G-1d]` 手抄，三条反证。
- 下次回来做什么：**6.3 屏幕 3.1 交办**（导入已有制品、草稿未提交、回执含宿主引用与修订）。
  它是第一个真正消费 `generated/api.ts` 的页面，也是把「禁止手抄」从空真变成有使用点的时刻。
- 需带来的材料：本档案 + `tasks.md` 6.3 + `openspec/changes/s1-zero-agent-workbench/specs/workbench-client/spec.md`
  + `verification/openapi.json` 里 `WorkbenchAssignmentRequest` / `WorkbenchAssignmentResponse`
  （已生成好，别手抄）+ 宿主侧 `POST /api/v1/workbench/assignments` 的幂等键与 outbox 语义。
- 两个已知坑：① 6.2 的生成器只认 `additionalProperties: false`；一旦契约里出现映射表，
  `workbench-dto` 会直接报错——那时要补生成规则，不要图省事改成 `Record<string, any>`；
  ② `[G-1d]` 只认 `interface`/`type` 声明行，写在 `.vue` 的 `<script setup>` 里也认，
  但**不认** `as X` 断言出来的匿名形状——别把守卫当成静态类型检查。
- 仍待用户定夺（两处，别自行改判）：`reconcile_send_intent` 存储层缺 `StageRequirement::Release`；
  `accept_deploy_correction` 与 P10 受理一样缺成员闸门。补任一处都是行为变更。
- 回访触发条件：6.3 做完（那时可以核「页面真实调用点 + 字段改名 → 编译失败」能不能直接演示），
  或用户要提交时回来。

### 2026-12-01 第三十三件：6.3 屏幕 3.1 —— 先把「WebView 直连」的前提补上，再谈界面

**一、卡上写「屏幕 3.1 交办」，实际第一件事是 CORS。** ADR-0012 与 workbench-client
都要求「屏幕只调用宿主 HTTP API」，但 `host_guard` 的模块文档原本写着
**「不发 CORS 头……当前工作台不经 WebView fetch 直连控制面，没有这个需求」**。
6.3 正是把那个「没有需求」变成「有需求」的那一步：WebView 跨源读响应必须拿到
`Access-Control-Allow-Origin`，否则请求发出去了、响应读不到，页面会表现为「永远失败」。
所以改的是**被推翻的前提**，不是绕过它——这点写进 `host_guard` 文档与 `AGENTS.md` 第 34 条，
免得下一个人只看到「加了 CORS」就以为安全边界松了。
范围写死：只在**恰好一个** Origin 且规范化后命中白名单时**精确回显请求原值**
（浏览器按字节比较来源，回显白名单里的小写写法反而会不匹配）；带 `Vary: Origin`；
**不发 `*`**、**不发 `Access-Control-Allow-Credentials`**；预检允许
`Content-Type, Authorization`（产品接口一律 `Bearer`）。非白名单来源连预检都是 403 且无头。

**二、预检必须在路由之前短路。** `handle` 里过完 Host/Origin 校验立刻处理 `OPTIONS`，
不进路由、不触发任何写。否则会走到路由表拿 404，浏览器据此判定预检失败——
而 404 这个结论会让人误以为是「端点写错了」，真实原因在传输层，排错会绕一大圈。

**三、地址与密钥分两条命令。** `connection_status` 继续只回可公开事实（地址/pid/实例/归属/
关窗动作），新增 `host_session` 只回地址与会话密钥。合成一条的代价不是多一个字段，
而是「展示」与「凭据」再也分不开——分不开之后第一个事故就是把密钥渲染到界面上。
前端把 `session_key` 直接闭进 `createClient` 的闭包：不存 `ref`、不进 DOM、不进错误文案。

**四、屏幕 3.1 是三段链，不是一张大表单。** 导入 → 草稿 → 提交：草稿挂在跟踪项上
（没有 `tracking_id` 就没有草稿），提交挂在已保存的草稿上（没有修订号就没有可审的版本）。
界面用禁用状态表达这条链，而不是让人点了再被 422 拒。判断全在 `screen31.ts`
（类型闸门、请求体装配、回执文案），组件只做状态与画法，`node --test` 能直接覆盖。
闸门名单与 `workbench_ia::assignment_write_open` 同源；未开放的五类**留在列表里并写明原因**，
隐藏会让人以为是缺功能，写清楚才会得到「等切片」的正确预期。
`App.vue` 从连接页改成工作台壳（连接页降为顶部状态条），ADR-0012 §5 的「不双轨」在这一次兑现。

**五、两条判据都补成 HTTP 级用例，而不是靠界面文案。**
① `http_draft_save_leaves_outbox_and_intents_empty`：保存草稿后 `delivery_drafts` 恰好 +1，
`delivery_send_intents` 与 `outbox_deliveries` 仍为 0。只断言 outbox 不够——草稿若顺手登记了
意图，outbox 为 0 也可能只是还没派发，所以两张表一起断言。
② `http_draft_send_replays_on_the_same_idempotency_key`：同键第二次提交 `replayed=true`、
`send_intent_id` 与首次相同，两张表都不增行；另补
`http_assignment_replays_on_the_same_idempotency_key` 覆盖导入侧（`created=false`、
引用与版本不变、跟踪项行数不变）。

**六、三条反证（都实跑，复原后转绿）。**
① 把 `if method == "OPTIONS"` 改成 `if false && …` → `preflight_is_answered_before_routing` 红，
报文 `{"error":"BOD_NOT_FOUND"}`——正好是「预检落进路由」的实际后果；
② 把 `cors_headers` 的 `None` 分支改成发 `Access-Control-Allow-Origin: *` →
`product_response_echoes_only_the_listed_origin` 红（无 Origin 的 CLI 请求也拿到了头）；
③ **真实使用点**（补上一张卡第三十二件的边界①：6.2 时页面还没有 HTTP 调用，
「字段改名 → 编译失败」只能靠一次性探针证明）：把 `DraftResponse.revision` 改成 `revision_no`
（连 `required`）→ 不重生成时 `[G-1c]` rc=1、报文精确到第 375 行；重生成后 `vue-tsc` 在
**四处真实使用点**报错（`screen31.ts:284`、`screen31.ts:303` 的 `TS2339`，
`screen31.test.ts:42` 的 `TS2353`，`AssignmentScreen.vue:324`）。复原方向也验了：
契约回原、生成物留新 → `--check` rc=1，重生成后 `typecheck` 回到 rc=0。

**七、前端也补了 16 条纯逻辑用例，但不冒充 DOM 证据。** `api.ts` 6 条（scheme 归一、
幂等键唯一、Bearer 只进请求头不进 URL、GET 不声明 JSON、非 JSON 不冒充业务码、错误脱敏）、
`screen31.ts` 10 条（闸门名单、未开放类型在装配层被拒、目标行定位到第几行、来源必填、
无幂等键拒绝装配、Git 三项必填、收件人「缺省 vs 空数组」、提交回传两个修订、回执文案）。
页面 DOM 仍未断言，归 6.7。

**八、边界（未消灭，不写成已解决）。**
① 事件流 401 分支仍不带 CORS 头：`stream_events` 在独立线程里拿不到本连接的回显，
屏幕 3.1 不用事件流，留给 6.4/6.6 把 `cors` 带进线程；
② `tauri.conf.json` 的 `csp` 仍是 `null`，WebView 内任何注入脚本都能拿到密钥——
桥接白名单与 CSP 一起归 6.6；
③ 前端证据是纯逻辑用例 + 构建读数，不是页面渲染证据（6.7 补组件/DOM 用例）。

**九、读数。** `cargo test --workspace` **2252 passed / 0 failed（66 套件）** ·
`cargo test -p bod-app --lib` **1705 passed / 0 failed / 2 ignored**（新增 10 条）·
`cargo test -p xtask` 75 · migration 56 脚本/112 表 · reach 五项 0 ·
`verify --stage P0` G-1/G-1b/G-1c/G-1d/AGENTS/G-50 全 PASS · `--self-test` PASS ·
`bod verify-index` **G-50 PASS** · openspec 26 · fmt 0 · clippy 0 ·
`apps/desktop/shell` 独立 workspace `cargo check --offline` **rc=0** ·
npm `typecheck` rc=0 / `test` **24/24** / `build` rc=0（86.33 kB / gzip 33.88）。

📦 下次工程卡
- 本次已交付：6.3（**勾选**）——CORS 与预检、`host_session`、屏幕 3.1 三段链、两条判据 + 两条反证。
- 下次回来做什么：**6.4 屏幕 3.2 待决**（列表行含项目/目标/阻塞/责任人；提交前展示决定与影响；
  冲突后刷新）。端点已 served：`GET /api/v1/workbench/decisions`、
  `POST /api/v1/workbench/decisions/{id}`；`DecisionItem` 给 `expected_revision`、
  `available_actions`、`subject`、`summary`、`blocking_actor`，`WorkbenchDecisionRequest`
  要 `action` + `expected_revision` + `idempotency_key`，响应带 `replayed` / `dispatched`。
- 需带来的材料：本档案 + `tasks.md` 6.4 + workbench-client spec「决定提交携带预期修订与幂等键」
  （修订冲突 / 撤权后提交 / 幂等重放三个场景）+ 4.2/4.3 的既有 HTTP 夹具（6.4 要求和它们同一份）。
- 三个已知坑：① `available_actions` **只列已 served 的入口**，界面不得自己补动作；
  ② 修订冲突是 409，界面要刷新列表重取 `expected_revision`，**不许**拿旧修订重试同一条；
  ③ 事件流尚未带 CORS，别在 6.4 用 `EventSource` 做实时刷新，先手动/轮询。
- 仍待用户定夺（两处，别自行改判）：`reconcile_send_intent` 存储层缺 `StageRequirement::Release`；
  `accept_deploy_correction` 与 P10 受理一样缺成员闸门。补任一处都是行为变更。
- 回访触发条件：6.4 做完，或用户要提交时回来（工作区当前未提交，6.2 与 6.3 的改动都在里面）。

### 2026-12-01 第三十四件：6.4 屏幕 3.2 —— 先把「这个入口不派发那些动作」说清，再谈提交

**一、卡上写「屏幕 3.2 待决」，第一件事实却是宿主只派发一个动作码。**
`POST /api/v1/workbench/decisions/{id}` 的 `match` 只有 `observe` 一支；`draft` / `send` /
`link-source` 虽然**各有自己的已实现路由**，从决策入口提交一律 422
`DECISION_ACTION_UNSUPPORTED`。而 `DecisionItem.available_actions` 由投影按
「这个码在 HTTP 面上有 served 入口」生成——它回答的是「宿主有没有这个能力」，
不是「本入口能不能派发」。两者混为一谈，界面就会渲染出一个点了必然失败的按钮。
处理方式：四个码全部展示（藏起来会让人以为宿主没这个能力），只让 `observe` 可提交，
其余在选项旁写明去交办页做、并注明硬提交会得到哪个码。**没有**为了「按钮可点」在决策
入口里加一支绕过既有写入口的分支——那正是 ADR-0011「宿主唯一写者」禁止的形状。
这条落成 `AGENTS.md` 第 35 条，免得下一个人只看到「待决提交」就去补 dispatch 分支。

**二、判据用「两边共用一个文件」来钉，而不是各写一份常量。**
`apps/workbench/testdata/screen32-observe.json` 是屏幕**真实装配出来**的请求体：
`coverage:trk-a:t-a`、`expected_revision = "1"`、`customer-a/prod`——正是 4.2/4.3 那个
`store_with_two_projects` 夹具的值。前端 `screen32.test.ts` 断言装配结果与这份文件深相等；
宿主侧 `workbench_decision_accepts_the_workbench_request_body` 用 `include_str!` 把同一份
文件喂给 `submit_workbench_decision`，断言 200、`dispatched=true`、观察行 +1，且**备注与
观察时刻原样落库**（`复验：现场版本 3.5.2，界面已修复|2026-12-01T10:00:00Z`）。
好处是字段改名不会「各测各的绿」——反证①就是只改文件里的一个字段名，两边同时红。

**三、「影响」必须写在按钮旁边，而不是提交后的提示里。**
`observe` 不推进跟踪项版本（`decision_revision` 的注释写明这一点），所以提交成功后
这条待决**可能仍以新摘要留在列表**。不先讲清楚，用户会把「还在」读成「没成功」，
于是重复提交——而重复提交靠幂等键兜住，代价是两次困惑。影响文案因此固定三句：
用哪个写入口、重算哪个目标、版本不变所以可能仍在列表。

**四、冲突不当成失败。** 409 `DECISION_REVISION_CONFLICT` 单独一条分支：清键、清回执、
刷新列表、提示按新摘要重新决定。拿旧修订硬重试是错的——冲突的含义是「这条在你打开之后
被改过」，不是「网络抖了」。撤权（404）仍走普通错误路径，因为它不是「重来一次就好」的事。

**五、一条自我更正。** 初稿把「`expected_revision` 为空串」的守卫写成安全闸门，注释说
「空串送到宿主会让冲突检查形同虚设」。核对后不成立：`decision_revision` 确实退回
`expected_revision`，但这类条目（澄清问题、对账案件）的 `available_actions` 本来就为空，
动作闸门先以 422 `DECISION_ACTION_NOT_ALLOWED` 拒绝。所以它是一道**体验闸门**
（提前说清，别让人填完一屏再吃 422），不是安全闸门。注释与用例名都已按事实改写。

**六、反证三条（都实跑，复原后转绿）。**
① 把 `screen32-observe.json` 里的 `expected_revision` 改成 `expectedRevision` →
前端 `# fail 1`（「与本屏装配结果不一致」）；宿主侧同一轮红，报文
`RouteError { status: 422, code: "BOD_INVALID_ARGUMENT" }`（`deny_unknown_fields`
在解请求体时就拒了）。一条反证同时证明「共用文件」不是摆设；
② 把 `ACTION_OPTIONS` 里 `draft` 的 `here` 改成 `true` → `not ok 29` 与 `not ok 39` 同时红；
③ 空修订守卫（见五）——结论是它只影响文案，所以没写成「拦住了一次写入」。

**七、边界（未消灭）。**
① 列表上限 `LIST_BOUND = 200`，`DecisionList.total` 是**截断后**条数，界面无法区分
「刚好 200」与「被截断」；要说清得改契约（加 `truncated` 或总数），不在 6.4 里偷偷改；
② 409 的刷新路径只有组件逻辑，没有 DOM/组件级断言（未装 `@vue/test-utils`），归 6.7；
③ 事件流仍不带 CORS（第三十三件边界①未变），所以这一屏是手动刷新，没有用 `EventSource`。

**八、读数。** `cargo test --workspace` **2253 passed / 0 failed（66 套件）** ·
`cargo test -p bod-app --lib` 新增 1 条（共用夹具） · migration 56 脚本/112 表 ·
reach 五项 0（基线一致） · `verify --stage P0` G-1/G-1b/G-1c/G-1d/AGENTS/G-50 全 PASS ·
`--self-test` PASS · `bod verify-index` **G-50 PASS** · openspec 26 · fmt 0 · clippy 0 ·
npm `typecheck` rc=0 / `test` **42/42** / `build` rc=0（96.38 kB / gzip 37.38）。

📦 下次工程卡
- 本次已交付：6.4（**勾选**）——屏幕 3.2、与宿主共用的请求体夹具、三条反证，以及
  `AGENTS.md` 第 35 条「动作码要分清宿主有入口与本入口能派发」。
- 下次回来做什么：**6.5 屏幕 3.3–3.4**（目标详情：制品、验收、分发、待对账；更正时间线保留
  历史版本）。验证要求：两客户目标独立呈现；C03 三态分列（执行完成 / 测试通过 / 现场未生效）。
- 需带来的材料：本档案 + `tasks.md` 6.5 + workbench-client spec + `DeliverableList` /
  `DeliverableItem` / `TrackingView` 的契约（都由 `workbench-dto` 生成好了，别手抄）+
  时间线的真实来源：`GET /api/v1/delivery-tracking/{id}` 返回的 `evidence`（`EvidenceStamp`
  按修订列出，历史版本就在里面），更正入口是 `POST /api/v1/delivery-tracking/{id}/corrections`。
- 三个已知坑：① 交付物列表是「一个可见目标一行」（`project_deliverables` 按 target 展开），
  不是「一个跟踪项一行」，别按跟踪项聚合；② C03 三态是**三种证据各说各的**，
  不是一条状态机——把它们排成递进关系就错了；③ 更正时间线要保留历史版本，
  `TrackingView.evidence` 本来就是全量修订列表，界面不能只取 `.at(-1)` 再补一句「历史已保留」。
- 仍待用户定夺（两处，别自行改判）：`reconcile_send_intent` 存储层缺 `StageRequirement::Release`；
  `accept_deploy_correction` 与 P10 受理一样缺成员闸门。补任一处都是行为变更。
- 回访触发条件：6.5 做完，或用户要提交时回来（工作区当前未提交，6.2 / 6.3 / 6.4 三轮改动都在里面）。

### 2026-12-01 第三十五件：6.5 交付物详情 —— 先补宿主缺的读投影，再谈「三态分列」

**一、卡上写「屏幕 3.3–3.4」，可用的读取端点装不下它要的五件事。**
列表端点只回「一个可见目标一行 + 结论码」；`GET /api/v1/delivery-tracking/{id}` 的目标项只有
`verdict` / `reason` / `evidence_revision` / `observed_at`。制品、分发、验证、现场、更正——
一件都装不下。于是本任务第一件事是加一个**只读**端点
`GET /api/v1/workbench/deliverables/{id}` → `DeliverableDetail`（13 个新组件，契约 bless 后
工作台 DTO 70 → 83），而不是把这些字段塞进 2.2 已冻结的 `DeliveryTrackingView`。
这一条和 6.3 补 CORS 是同一类：界面的要求先把宿主的前提顶出来，绕过它就等于让页面撒谎。

**二、三态不能合成一个状态码。** 「分发受理 / 测试通过 / 现场观察」任意一件都能独立成立。
规格里那个场景——外部执行完成且测试通过、目标现场仍是旧版——任何单一状态码都会说谎。
所以每个目标固定三行，而且**没有分发时也要有那一行**，写「尚未受理任何分发；这一项没有事实，
不是「不需要」」：省掉会被读成「不需要分发」。
三行的最新事实只在 `delivery_tracking::target_facts` 里算一次，与覆盖判定共用
`latest` / `rollback_wins`——详情页自己再取一次最新，迟早出现「页面说已生效、判定说未观察」。

**三、没有来源的字段一个都不给。** 本仓没有客户验收回执的存储，所以详情响应里没有
「客户已使用」这类字段。给一个恒 `false` 的字段比不给更糟：它会被读成「查过了，没有」。
界面改成一句 `claimNote`：现场已观察时也只能说「已部署到现场」，不能说「客户已验收使用」；
现场未观察时明确写「不得给出客户已使用」。这是规格那句「现场未生效时 MUST NOT 给出
客户已使用的验收回执」最省事、也最不容易被误读的落实方式。

**四、更正时间线的「当时版本」取自被更正的发送意图。**
`delivery_corrections` 里没有「当时跟踪项版本」这一列，但有 `previous_send_intent_id`，
而 `delivery_send_intents` 存着受理当时的 `text_revision` 与 `evidence_revision`——那才是
「这条更正针对的是哪一版」。**更正上一张卡的推测**：第三十四件的工程卡写「时间线的真实来源是
`TrackingView.evidence`（EvidenceStamp 按修订列出）」，那只是证据修订列表，不含更正操作、
原因与适用性；真正的来源是 `delivery_corrections` + 被更正意图的两个修订号。
另有一条处置：`affected_json` 解析失败不跳过，新增
`DeliveryError::UnreadableCorrection`（`DELIVERY_UNREADABLE_CORRECTION`）——静默跳过会让
用户看到一份少一条的历史，还以为那就是全部。

**五、可见性判定复用，不新增第二套。** 容器 `read_container` + 目标 `target_visible`，
与 `evaluate_read` 同一处；一条目标都不可见时 404，不回 200 空 `targets`（那等于承认
「存在，但你没份」）。分发阻塞按 `target_id` 收窄：别的客户那边卡住，也不能说出去。

**六、判据三条 + 反证三条（都实跑，复原后转绿）。**
夹具 `store_with_detail` 让甲乙**共享同一制品** `rev-1`——共享才测得出结论没被对方传染：
甲有分发、乙没有；甲的现场是 `2026-11-20`，乙是 `2026-11-18`。三条用例分别钉
三态分列、时间线的当时版本与适用性、客户绑定只见本客户（另一主体得 404）。
反证：① 前端把「现场」那行在验证通过时省掉 → 三条用例同时红；② 时间线文案追加
「（跟踪项当前 v999）」→ 红，并**顺带修了一处弱断言**：初版用 `match(/文本 v2 · 证据 rev-1/)`，
追加一句仍能匹配，改成逐字相等才拦得住「拿今天的版本冒充当时」；③ 宿主侧短路目标过滤 →
客户主体看到 2 个目标、`rev-b` 直接泄漏。

**七、边界（未消灭）。** ① 详情没有 `truncated` 标志，列表仍是 `LIST_BOUND = 200` 截断
（与 6.4 同一条契约缺口）；② 分发表的 `verdict` / `verdict_evidence_revision` 已落库但详情未输出
——「受理时的判定」与「今天的判定」并列展示要先决定口径；③ DOM 级断言仍归 6.7。

**八、读数。** `cargo test --workspace` **2261 passed / 0 failed（66 套件）** ·
`cargo test -p bod-app --lib` **1714/0/2 ignored**（+8）· `cargo test -p xtask` 75 ·
`workbench-dto` 组件 70 → 83、`[G-1c]` PASS · reach 基线补 `deliverable_detail live` 后五项 0 ·
migration 56 脚本/112 表 · `verify --stage P0` 全 PASS · `--self-test` PASS ·
`bod verify-index` **G-50 PASS** · openspec 26 · fmt 0 · clippy 0 ·
npm `typecheck` 0 / `test` **54/54** / `build` 0（105.26 kB / gzip 40.20）。

📦 下次工程卡
- 本次已交付：6.5（**勾选**）—— 只读详情端点 `GET /workbench/deliverables/{id}`、三态分列、
  更正时间线（当时版本 + 适用性）、屏幕 3.3–3.4，以及 `AGENTS.md` 第 36 条。
- 下次回来做什么：**6.6 切换项目丢弃过期响应；原生桥接仅白名单**。两条验证都要能实跑：
  慢请求返回时当前项目视图不被覆盖；业务写不经过 Tauri `invoke` 打 SQLite。
- 需带来的材料：本档案 + `tasks.md` 6.6 + ADR-0012 §5（不双轨维护界面状态）+
  `apps/desktop/shell/src/main.rs` 的 `connection_status` / `host_session` 两条命令 +
  `tasks.md` 6.3 记下的 `tauri.conf.json` `csp: null` 边界。
- 三个已知坑：① 三屏各自的 `load()` 都还没有「丢弃过期响应」的守卫——6.6 要在**共有**
  的客户端或壳上做，别在三个组件里各写一份 `if (token !== current)`；
  ② 桥接白名单不是「删掉 invoke」就能证明的，要给一条能失败的判据（例如扫描前端源码里
  除白名单命令外的 `invoke(` 调用，或让 Rust 侧命令表与前端调用表逐项比对）；
  ③ 事件流仍不带 CORS（第三十三件边界①未变），6.6 若要用 SSE 必须先把回显做进 `stream_events`。
- 仍待用户定夺（两处，别自行改判）：`reconcile_send_intent` 存储层缺 `StageRequirement::Release`；
  `accept_deploy_correction` 与 P10 受理一样缺成员闸门。补任一处都是行为变更。
- 回访触发条件：6.6 做完，或用户要提交时回来（工作区当前未提交，6.2–6.5 四轮改动都在里面）。

### 2026-12-01 第三十六件：6.6 一条判据只能有一份 —— 过期响应与桥接白名单

**一、两件事看着无关，卡在同一句话上：「同一份判据不许写三遍」。**

过期响应的判据只有一条——**发出顺序与落回顺序不一致时，早发的必须在落地前被判作废**。
桥接的判据也只有一条——**只允许白名单里的命令**。前者若在三个屏幕各写一遍
`if (token !== current)`，必然出现三种略有差别的实现（有的忘了比错误分支、有的比错了
序号），而差别只在竞态下暴露；后者若允许 `invoke` 散落在组件里，则「业务写绕开宿主」
从代码上再也查不出——它不会报错，只会静默写进第二个库。所以两处都先收成单一实体：
`src/latest.ts` 与 `src/bridge.ts`，再让屏幕去用。

**二、`stale` 不是失败，所以它连 `loading` 都不许写。**

`createLatest()` 发号，`run(task)` 落回时比号，返回 `fresh` / `failed` / `stale`。
关键的一行是 `stale` 分支：**整份丢弃**——列表、总数、错误、`loading` 一个都不动。
初版最容易漏的就是 `loading = false`：那属于「清理动作」，看起来无害，实际会把新请求的
「读取中」提前关掉。反证②专门打这个：把失败分支的比号去掉，「过期的失败不写成错误」
立刻红——过期请求的失败被当成当前错误显示，用户会去查一个已经切走的项目。
`cancel()` 供卸载时作废在途请求；实现上推高一号而不是置布尔开关，开关复位时会把
「取消之后新发的请求」一起误杀（反证①的红点里就有这条）。

**三、「当前项目」必须有明确所指，否则丢弃了也说不清在丢什么。**

原来输入框的文字**就是**查询参数，于是「当前视图是什么」根本没有定义。现在
`committedProject` 只在点「刷新列表」时提交，界面写「当前视图：<committed>」；
输入框改了没点刷新时，追加一句「输入已改成「x」，点刷新才切换」。不这么做的话，
「框里写 b、列表是 a」看起来是**对的**——这比报错更难发现。3.3 的详情另有一个作废器：
换项目时 `cancel()` + 清选中 + 清 `detailLoading`，否则 `stale` 分支会让
「正在读取详情」永久卡住（这正是「丢弃」和「清理」必须一起想的地方）。

**四、3.1 交办页不适用，理由是它写的不是视图。**

写请求的结果是**回执**，不是可以随时作废的视图。用户改了表单也不能把「已经发生的事」
丢掉——丢回执等于假装没发生，而宿主那边真的受理了。所以过的期只适用于读。
连带地，3.2 提交后的 `await load()` 也要分三种说法：刷新被取代时不能再拿旧列表推
「该条已离开列表」，改写成「期间列表被另一次刷新取代，本条去向以下次列表为准」；
409 那句「列表已刷新」同样只在 `fresh` 时才敢说。

**五、桥接白名单的门禁只能放 xtask，因为壳不在 workspace 里。**

`apps/desktop/shell` 有 `[workspace]`，独立成 workspace（tauri 依赖图约 427 个包）。
这意味着 `cargo test --workspace` **根本不编译它**——壳侧的任何改动在本仓没有任何门禁。
所以 `[G-1e]` 放 `xtask/src/bridge_guard.rs`：解析壳的 `generate_handler![...]` 与前端的
`BRIDGE_COMMANDS`，要求**集合相等**且都 ⊆ 硬编码的 `ALLOWED`；只改一边也算漂移
（加了命令前端不知道、或前端白名单写了壳没有的命令），两侧各给一条能看懂的报错。
解析器只认裸标识符，带路径的写法会因不在白名单而报错——宁可误报，不做模糊匹配放过
「换了一种写法的新命令」。另拦窗口层出现 `rusqlite` / `Connection::open`：窗口层开库
就是第二个写者，ADR-0011 直接破。前端那一侧另有静态扫描：业务文件里出现 `invoke` 或
`__TAURI_INTERNALS__` 即红，报错给出文件与命中词（不只看「有没有调用」，还看「在哪调」）。

**六、CSP 从 `null` 变成白名单，因为白名单挡不住会执行任意脚本的人。**

第 34 条留下的边界是「`csp: null`，注入脚本能拿到密钥」。这条不收，前面那两条只读命令
白名单就只是「我们没写别的调用」——注入脚本自己会写。改为
`script-src 'self'` + `connect-src 'self' ipc: http://ipc.localhost http://127.0.0.1:* http://localhost:*`
+ `object-src 'none'` / `base-uri 'none'` / `frame-ancestors 'none'`；
`style-src` 保留 `'unsafe-inline'`（Vue 会写内联 style 属性），`script-src` 不许带 `unsafe`。
这条也进 `[G-1e]`：退回 `null`、缺 `script-src`、或 `script-src` 出现 `unsafe` 都 FAIL，
反证⑦⑧各证一次。构建产物 `dist/index.html` 只有一个外部 module script，没有内联脚本，
所以 `script-src 'self'` 不会误伤自己。**但真窗口没跑过**——本轮只到「配置被接受且能构建」
（`cargo build --manifest-path apps/desktop/shell/Cargo.toml` 2m43s → 改 CSP 后 15.75s 通过），
所以这条仍在已知限制里，等 6.7 的真窗口断言。

**七、判据八条 + 反证八条（都实跑）。** 判据：前端 12 条新用例（`latest` 6 + `bridge` 6），
xtask 8 条单测（含 3 条 CSP）+ `--self-test` 扩到「合规 + 三类漂移 + 两个解析器」。
反证：① 成功分支去比号 → 21/24/26 三条红；② 失败分支去比号 → 22 红；
③ 屏幕里直调 `invoke` → 静态扫描红并报出文件与命中词；④ 白名单加第三项 → 8/9/11 红；
⑤ 壳加 `sql_query` → `[G-1e] FAIL 壳注册了白名单外的命令`；⑥ 前端加 `history_list` →
`[G-1e] FAIL 前端白名单含壳未批准的命令`；⑦ `csp: null` → FAIL；⑧ `script-src … 'unsafe-inline'` → FAIL。
五到八都是 `rc=1`，复原后转绿。

**八、读数。** `cargo test --workspace` **2269 passed / 0 failed（66 套件）**（6.5 是 2261，+8）·
`cargo test -p bod-app --lib` **1714 / 0 / 2 ignored**（本轮未动宿主）· `cargo test -p xtask` **83**
（75 → 83）· 前端 `npm test` **66 / 66**（54 → 66，+12）· `workbench-dto` 83 组件、`[G-1c]` PASS ·
`[G-1e]` PASS（新增）· reach 五项 0 · migration 56 脚本/112 表 · `verify --stage P0` 全 PASS ·
`--self-test` PASS · `bod verify-index` G-50 PASS · openspec 26 · fmt 0 · clippy 0 ·
npm `typecheck` 0 / `test` 66/66 / `build` 0（107.13 kB / gzip 40.88）·
壳构建首次 2m43s、改 CSP 后 15.75s 通过。

**九、边界（未消灭）。** ① CSP 未真窗口验证（只有构建证据）；② 过期丢弃是「最后一次胜出」，
不是「取消传输」：慢请求仍在网络上跑完，只是结果被丢；真取消要 `AbortController`，
会改 `api.ts` 的 fetch 签名，本轮没做；③ **屏幕内 `load()` 的三态分流没有自动化用例**——
`.vue` 不进 `node --test`，仓里也没有 `@vue/test-utils`，`latest.ts` 只覆盖纯逻辑，
三屏的实际接线靠 typecheck 与 6.7 的真窗口断言；④ 3.1 交办页没有并发写保护（靠幂等键兜底）；
⑤ 列表 `LIST_BOUND = 200` 截断未加 `truncated`（第三十三/三十五件同一条契约缺口）；
⑥ 事件流 401 分支仍无 CORS（第三十三件边界③未变）。

📦 下次工程卡
- 本次已交付：6.6（**勾选**）—— `src/latest.ts`（只认最后一次请求）、`src/bridge.ts`
  （白名单 + 单点桥接）、项目视图 `committedProject`、`[G-1e]` 跨语言白名单守卫、
  CSP 从 `null` 收紧，以及 `AGENTS.md` 第 37 条。
- 下次回来做什么：**6.7 前端测试**——组件/投影用例覆盖 6.3–6.6 主路径与空列表。
  判据要求「CI workbench 脚本绿」；真窗口 DOM 未覆盖就写进出口报告已知限制，
  **不标 Supported**。
- 需带来的材料：本档案 + `tasks.md` 6.7 + 现有 66 条前端用例
  （`node --test` 跑 `.test-build/`，不是 vitest）+ 三屏的 DOM 结构。
- 三个已知坑：① 项目没有 `@vue/test-utils`，组件级断言要么装依赖、要么用真窗口；
  两条路代价不同，先决定再动手；② 6.6 的两个作废器在 DOM 层没有断言（`latest.ts` 有纯逻辑
  用例，但「慢请求落回时界面不变」只在真实渲染里看得出来），这是 6.7 的主要活；
  ③ `#committed-project` 这个 id 是给 DOM 断言留的锚点，两个屏幕共用（同一时刻只渲染一个），
  改文案时别把 id 一起去掉。
- 仍待用户定夺（两处，别自行改判）：`reconcile_send_intent` 存储层缺 `StageRequirement::Release`；
  `accept_deploy_correction` 与 P10 受理一样缺成员闸门。补任一处都是行为变更。
- 回访触发条件：6.7 做完，或用户要提交时回来（工作区当前未提交，6.2–6.6 五轮改动都在里面）。

### 2026-12-01 第三十七件：6.7 前端测试 —— 不装依赖，改把判断搬出来

**一、第一个决定是「不装 `@vue/test-utils`」，理由不是省事。**

判据原文写着「组件/投影用例」，而仓里的测试链路是 `tsc` 编 `.ts` → `node --test` 跑。
要测组件得引 jsdom/happy-dom、把 `.vue` 编进这条链路，等于换掉测试运行器。
但再想一层：**真正没有覆盖的不是「DOM 长什么样」，是「三态怎么落」**——那部分判断
留在组件里，所以测不到。于是把判断搬出来，让「组件用例」变成「组件决策用例」，
DOM 那半如实记成未覆盖。这不是把没做的事说成做了，是把能做的事做扎实。

**二、`listview.ts`：三个互斥问题，一个回答。**

`decideListLoad()` 只回答三件事：丢不丢（`write: "none"`）、报不报错（`write: "error"`）、
提交什么（`items` / `total` / `committedProject` / `projectChanged` / `selectionGone`）。
两个屏幕里 `if (outcome.state === "stale")` 那串链全没了，只剩机械赋值。
重复定义的 `type LoadOutcome` 也从两处收进这里——同一句话写在两个文件里，
下一次改一处就会漂。

**三、`selectionGone` 那个 `!== null` 是这一屏最容易写错的一行。**

没有选中时传 `null`，若判定写成「列表里找不到它 → 没了」，刷新就会顺手清掉
用户正在看的东西。反证②专打这条。同理 `projectChanged` 与 `selectionGone` 必须独立：
换了项目但旧选中的 id 恰好还在新列表里，也不能算「没了」——用例 31 钉的就是这两个判断
不许互相冒充。

**四、顺手修的两处，都是「说同一句话」的毛病。**

① 3.2 的空列表文案原来**硬编码在模板里**，加不加项目过滤都说「当前没有可见的待决」。
过滤后的空列表会被读成「整个系统都干净」，而它只说明「这个项目下没问题」。
抽成 `emptyDecisions(hasProjectFilter)`，两种说法都必须写明「不等于没有风险」。
② 3.3 在「选中项已不在列表」时只清 `detail` 不清 `detailError`：界面会留一张
「读不到详情」的卡片，而那一行已经没人选中了——卡片指向一个不存在的选择。

**五、反证四条，另有一条不算判据的观察。**

① 把 `stale` 并进 `failed` 分支（类型合法的错法）→ 27 红；② `selectionGone` 去掉
`selection !== null` → 32 红；③ `emptyDecisions` 忽略参数恒说一句 → 63 红；
④ `projectChanged` 恒假 → 30/31/34 三条红。
观察：第一次尝试把 `stale` 写成 `{write:"error", outcome:"stale"}`，**编译就不过**——
`ListDecision` 是判别联合，`write:"error"` 必带 `outcome:"failed"`。所以「过期伪装成失败」
得显式伪造 outcome 才写得出来。类型层多一道，但它不是用例，不能当覆盖率报。

**六、`cross` 判定「必须跨平台」，补跑一次抓出两件事。**

`xtask cross --worktree` 报：43 个改动文件，其中 `host_handshake.rs` 有 2 处条件编译、
`Cargo.lock` 是构建配置 → 不得只跑 Windows。这条不是 6.7 引入的，是 6.3–6.6 累积的
（`host_handshake.rs` 被改过多轮）。环境：WSL Ubuntu 24.04、rustc 1.96.0、24 核，
target 放 `$HOME/bod-target-linux`（ext4），不碰 `/mnt/e` 的 9p——文件锁与权限在 9p 上
不可信；但「跑一遍测试」看的是内核语义（`kill`、权限、symlink），这一层 WSL 可信。

**第一件（已修）：一条断言押错了平台事实。** 首轮失败是
`unix_flock_allows_a_second_descriptor_in_the_same_process`，断言「同进程第二个 fd 的
flock 会成功」，实际 `EWOULDBLOCK`。用 12 行 C 程序在 WSL ext4 上取证：第一把成功、
第二把 `Resource temporarily unavailable`、`close` 第一把后第二把能拿到
——**flock 按 open file description 互斥，不是 per-process**。模块文档「避免 Unix flock
对同一进程放行第二把锁」跟着错。修法**不是**把断言反过来（那样在 NFS / Solaris 上会红：
那两类把 flock 模拟成 per-process 记录锁，第二把真会成功），而是改测**上层承诺**：
第二次 `try_lock` 得 `BOD_HOST_ALREADY_RUNNING`、释放后能再锁——这条在任何挂载上都成立，
也正好是登记表存在的真实理由（吃掉平台差异，不是补 flock 的漏）。实现零改动；
同步改文档、两处注释，以及那条「平台用例不许消失」守卫里的源码签名片段。

**第二件（未定因，未修，已登记）：Linux 并发下 `archive_coordination` 随机 Busy。**
默认 24 线程跑全量，每次有 1–3 条 `archive_coordination::commit` 失败（每次换用例），
错误是 `stage()` / `commit()` 里的 `try_lock` 返回 `Busy`。加诊断打印后看到失败路径
**各不相同**（`/tmp/bod-archive-stage-<pid>-1` 与 `-6`），而 `TestWorkspace::with` 用
`pid + AtomicU64` 生成路径，唯一性成立——不是「两条测试共用一把锁」这么直白。
三条边界事实：只跑该模块（50 条，并发）全过；`--test-threads=1` 全量全过；
Windows 全量（并发）全过。所以「实现在两种平台上都对」有证据，问题在「并发 + Linux」。
该模块本 Change 一行未改，**不猜原因、不顺手改 3.x 的测试设施**：登记为独立缺陷，
等有 `strace` 级证据再动。跨平台证据因此用串行口径，报告里写明与默认口径的差别。

**七、读数。** 前端 `npm test` **75 / 75**（66 → 75，+9）· `npm run typecheck` 0 ·
`npm run build` 0（107.89 kB / gzip 41.14）· Windows `cargo test --workspace`
**2269 / 0（66 套件）** · Linux（WSL，串行）**2270 / 0（66 套件）** ·
Linux 默认 24 线程：1–3 条 `archive_coordination::commit` 随机失败（已登记，非本节依据）·
`cargo test -p xtask` **83** · `verify --stage P0` 全 PASS（G-1e 仍 PASS）· `--self-test` PASS ·
`bod verify-index` G-50 PASS · openspec 26 · migration 56 脚本/112 表 · reach 五项 0 ·
fmt 0 · clippy 0。

**八、边界（未消灭）。** ① 真窗口 DOM 无断言，三屏 `load()` 的接线只由 `vue-tsc` 与
人工阅读保证；后续要做，先决定「装依赖换运行器」还是「真窗口自动化」，不许在 6.7 的
结论上偷偷升级支持等级；② CSP 未真窗验证；③ 列表 200 截断未加 `truncated`；
④ 事件流 401 无 CORS；⑤ 3.1 无并发写保护。

📦 下次工程卡
- 本次已交付：6.7（**勾选**）—— `src/listview.ts`（列表加载决策层）、
  `emptyDecisions`、3.3 的 `detailError` 修正、`listview.test.ts` 8 条 + `screen32.test.ts` 1 条、
  出口报告 `docs/reports/s1-zero-agent-workbench.md` 起建（含未覆盖三条）。
- 下次回来做什么：**7 贯通与出口**。7.1 HTTP 夹具跑 V01（两客户共享制品、甲更正乙保持、
  API 与 CLI 经同一宿主结论一致）；7.2 T04 两处注入失效目的地零文件；7.3 T05/C03 具名用例；
  7.4 `reach --check` 基线补齐；7.5 支持矩阵补切片 1（Unverified、0 Supported）；
  7.6 出口证据六条逐条命令与读数。
- 需带来的材料：本档案 + `tasks.md` 第 7 章 + `docs/reports/s1-zero-agent-workbench.md`
  （第一节已写好覆盖矩阵与未覆盖，第二节留给 7.6）+ `verification/reach-baseline.tsv`。
- 三个已知坑：① 7.6 要「把结论改成 ready/Supported 的漂移检查会失败」——现在还没有这条
  检查，得先写它；② `reach` 只统计 `crates/*` 与 `apps/*`，`xtask/src/bridge_guard.rs`
  这类新模块不进报表，别误以为基线漏录；③ 支持矩阵的 Unverified 不是「待办」，
  是「没有证据」——6.7 的结论不许被拿来当证据。
- 仍待用户定夺（两处，别自行改判）：`reconcile_send_intent` 存储层缺 `StageRequirement::Release`；
  `accept_deploy_correction` 与 P10 受理一样缺成员闸门。补任一处都是行为变更。
- 回访触发条件：7.1 做完，或用户要提交时回来（工作区当前未提交，6.2–6.7 六轮改动都在里面）。


### 2026-12-01 第三十八件：给「结论」装一条门禁 —— 7.5 支持矩阵与 7.6 的漂移检查

**一、这一件做的不是功能，是「不许自己给自己发奖状」。**

7.6 的判据只有一句但要害：**把结论改成 ready/Supported 的漂移检查会失败（在未满足时）**。
出口报告与支持矩阵里写的是结论，而结论是整份仓里最容易在没人看的时候被改一个词的东西——
`unmet` → `ready` 少改三个字母，`Unverified` → `Supported` 少打八个字母，任何测试都不会红。
先例不远：7.4 那条 `reach` 口径坏掉时，基线漂到 `modules=102` 而实际 116 个模块仍一路绿，
原因是「没录入」被当成「没问题」。同一个病：**结论层没有可失败的检查**。

**二、三层证据链，缺一层就红。**

`[G-1f]`（`xtask/src/exit_guard.rs`）不检查措辞，只检查结论有没有超出证据：

1. **结论词只有 `met` / `unmet`。** `ready` / `Supported` / `done` / `verified` 不在词表，
   写进去直接 FAIL。上面那句判据就是靠这一条落实——不是「记得别写」，是写不进。
2. **判 `met` 必须有产出它的任务。** 结论块里列的依赖任务（如 `7.1`）必须在 `tasks.md`
   已勾选。出口不是靠宣布实现的；7.1 没做就写「出口 3 = met」，会红。
3. **证据 token 必须解析得开。** 要么是源码里的 `fn` / `mod` 名（复用 `collect_identifiers`，
   与 G-50 同一套），要么是真实存在的仓库相对路径。`unmet` 行同样要能解析——
   引用一个不存在的用例名，和声称通过一样是撒谎。
4. **矩阵 §17 不许有 `Supported` 行**（proposal 出口条款），计数块必须与表格行数相等，
   状态词只认 `Unverified` / `Planned`；**空表也红**——空表同样是「0 Supported」，那是假绿。
5. **两份文件同源**：报告必须写出矩阵当前的 `N Supported / M Unverified` 读数，
   改了矩阵忘了改报告也算漂移。

**三、为什么要写在 xtask 而不是某个 crate 的单测里。**

三份文件（报告、矩阵、`tasks.md`）不在任何 crate 的测试范围内——`cargo test --workspace`
根本读不到 `.md`。没有这条守卫，「结论」这一层在本仓没有任何门禁。同一理由此前已经用过两次：
`[G-1e]` 因为 `apps/desktop/shell` 是独立 workspace 而必须放 xtask；`[G-1c]/[G-1d]`
因为生成物与手抄类型跨语言而必须放 xtask。

**四、判 met 的三条，判据是我逐条去核过用例名的，不是猜的。**

- 出口 1（双开拒绝 + epoch 前进）：`host_lease` **18/18**，关键是
  `os_lock_blocks_a_second_process` 起**真子进程**（`current_exe` 带环境变量重入）撞 OS 锁。
  同进程第二把锁由登记表挡，测不到 OS 语义——所以这一条必须是跨进程。
- 出口 2（非成员写入被拒 / 空名单 fail-closed）：`delivery_write` **9/9**、
  `store::tests::send` **17/17**；`membership_alone_cannot_send` 断言 `outbox_deliveries` 与
  `delivery_send_intents` 都为 0。
- 出口 6（契约一致 + planned 归零）：`served_write_posts_match_the_route_table` **1/1**；
  `verification/openapi.json` 统计 **planned=0 / served=30**。

**五、三条没判 met 的，写清「为什么现在不能判」。**

出口 3 欠 7.1、出口 4 欠 7.2、出口 5 欠 7.1 + 真窗口 DOM。它们都有**单点**证据
（`http_correction_withdraws_a_without_changing_b`、`http_dispatch_after_revoke_writes_no_dest_file`、
`cli_import_replays_the_http_receipt`），但单点拼不出「同一条路径」。**把单点说成路径，是本件最想
防的那种夸大**——所以这三行的证据列写的是「已有什么」，不是「够不够」。

**六、读数（实跑）。**

`cargo test --workspace` **2274 passed / 0 failed（66 套件）**（2269 → 2274）·
`cargo test -p xtask` **88 passed / 0 failed**（83 → 88，新增 5 条）· `[G-1f]` PASS
（`出口 6 条（3 met / 3 unmet），矩阵 §17 0 Supported / 6 Unverified`）· `--self-test` PASS
（含出口守卫的六类漂移）· P0 全 PASS · `reach --check` 五项 0（`基线与代码一致`）·
fmt 0 · clippy 0 · 出口相关：`host_lease` 18/18（3.22s）、`delivery_write` 9/9、`send` 17/17、
`served_write_posts_match` 1/1、openapi `planned=0 / served=30`。

**七、反证六条（都实跑，rc=1，复原后转绿）。**

① 出口 3 结论改 `ready` → 「不在词表」；② 出口 3 改 `met`（7.1 未勾）→ 「依赖任务 7.1 还没勾选」；
③ 矩阵某行改 `Supported` → 三条同时报（Supported 行 / 计数不符 / 报告读数不同源）；
④ 计数块 `6 → 7` → 「计数块与表格不符」；⑤ 删掉出口 5 整行 → 「缺少出口 5」；
⑥ 证据名改成 `membership_alone_can_send` → 「在仓库里找不到」。第 ③ 条一次报三条，
说明这五个判据不是同一条的变体。

**八、边界（未消灭）。**

① 判 `met` 的第三层是「依赖任务已勾选」，而**勾选本身仍是人做的**——守卫能防「没做就宣称
met」，防不了「做了但勾错」，这一层最后还要 review；② 证据解析只认 `fn` / `mod` 名与路径，
**不认 crate 内的测试模块路径前缀**（`bod-app::x::tests::y` 这种写法会解析失败），
所以结论块里只写裸名；③ 矩阵 §17 的六行是人工归纳，**不与 `openspec/specs/` 的 requirement
逐条对应**——没有「漏了哪条能力」的机械检查；④ `unmet` 不要求登记「差什么」，只要求证据能解析，
所以「差什么」目前靠正文散文，不靠字段。

📦 下次工程卡
- 本次已交付：7.5（矩阵 §17，6 行全 `Unverified`、0 `Supported`）、7.6 的**门禁部分**
  （`[G-1f]`）、出口报告第三节（六条逐条，3 met / 3 unmet）、`AGENTS.md` 第 38 条。
  **7.6 本身未勾**——3 条 unmet 的出口没有命令可给，现在写读数就是编。
- 下次回来做什么：**7.1 HTTP 夹具跑 V01**（两客户共享制品 → 逐目标判定 → 已登记文件渠道分发 →
  回执 → 甲更正乙保持），要外部副作用计数与构建版本；随后 7.2（受理点与 dispatch 点分别注入、
  两处失败码可区分）、7.3（T05/C03 具名用例）。三条都落地后回填 7.6 的读数并逐条改判。
- 需带来的材料：本档案 + `tasks.md` 第 7 章 + `docs/reports/s1-zero-agent-workbench.md`
  第三节（结论块在 `<!-- exit-claims -->` 标记之间，改判要连任务勾选一起改）+
  `crates/bod-app/src/delivery_api.rs` 的 HTTP 夹具段（`writable_mount` / `dest_names` /
  `draft_then_send` 已现成）。
- 三个已知坑：① **改判 `met` 前先勾任务**，否则 `[G-1f]` 会红——这是设计如此，不是 bug；
  ② 结论块每行必须四列、单元格里不能出现 `|`，证据用半角逗号或顿号分隔；
  ③ 矩阵计数块与表格必须同步改，报告里那句 `N Supported / M Unverified` 也要跟着改，
  三处同源由 `[G-1f]` 强制。
- **本轮另外发现一条既有缺陷（未修，已登记）**：`crates/bod/tests/coordination_cli.rs` 的
  `db_path()` 用 `pid + 计数器` 命名而夹具从不清理，Windows 复用 PID 后会用上上一轮留下的库
  → `UNIQUE constraint failed: issues.uid`。本次全量第一次跑就撞上，残留 53 个文件为证。
  处置是把残留**移动**到 `%TEMP%/bod-fixture-leftovers/`（不删）后复跑转绿，**代码未改**。
- 仍待用户定夺（三处，别自行改判）：① `reconcile_send_intent` 存储层缺 `StageRequirement::Release`；
  ② `accept_deploy_correction` 与 P10 受理一样缺成员闸门；③ 上面那条夹具命名——拟改法是
  「路径加时间戳/随机后缀」或「open 前删同名文件」，选哪种要连「夹具是否自己收尸」一起定。
  前两处补任一处都是行为变更，第三处是测试设施变更，都需要单独评审。
- 回访触发条件：7.2 做完，或用户要提交时回来（工作区当前未提交，6.2–6.7 + 7.1/7.5/7.6 门禁共九轮改动都在里面）。

### 2026-12-01 第三十九件：把 V01 真的走一遍 —— 7.1 的整条路径与它撞到的一处口径缺口

**一、这一件不是加断言，是把一条路径从头走到底。**

7.1 的判据写着四件事：两客户共享制品、甲更正乙保持、桌面 API 与 CLI 经同一宿主结论一致、
附外部副作用计数与构建版本。前三件此前只有**单点**证据（一条更正用例、一条导入重放用例），
拼不出「同一条路径」。所以这次把夹具清空——库里只留成员、发布操作人、管理权——让跟踪项、
目标、观察、草稿、意图**全部由 HTTP 写出来**，再逐条数副作用。

**二、八步，每步都留可数的痕迹。**

导入（响应不带 `targets`，导入不替人点目标）→ 关联两个目标（`created_targets` 长度 2）→
两条部署观察（同一构建 `art-v01` 到两个现场）→ 读视图（两行目标、`evidence_revision` 同为
`sha256:v01`）→ 两条草稿 + 两次发送（此时目的地 **0 文件**：受理不是外调）→ 两次分发
（目的地**恰好 2 个文件**，正文逐字等于各自草稿，回执 `outbound_calls=1`、`confirmed`）→
甲撤回更正（`affected_count=1`，乙的目标视图**逐字不变**，目的地仍 2 个文件）→ 桌面详情
（时间线 1 条、`affected` 只含甲、`artifact.revision=art-v01`、两份草稿与两条意图状态不变）。

**三、一处按实测改掉的措辞（这是本件最该记下来的地方）。**

原本打算断言「甲更正后结论转待重评」。写下去才发现：`delivery_coverage` 根本不读更正，
当时两侧本来就都是 `pending-verification`——那条断言**会通过但什么都不证明**。
改成「甲的目标视图也不变」，把真正发生过的事写成断言：**更正改的是答复历史，不是覆盖结论**。
（部署事实没变，答案就不能变；这也解释了为什么 T05 那条老用例里「甲转待重评」其实一直是空的。）

**四、e2e 补的是「同一份事实 → 同一份结论」。**

`cli_and_http_agree_on_the_same_tracking_conclusion`：真子进程宿主 + 真 `bod` 二进制，
比对 HTTP 响应体与 `bod tracking --id --json` 的**整份 JSON 相等**，再钉一次「不是空壳」
（`tracking_id` 对、`targets` 两条）。边界写进用例注释：CLI 的**写**命令经宿主，
**读**命令仍直接打开库（`--db`），所以它证明的不是「读也走了 HTTP」。

**五、撞到一处口径缺口（未修，已登记，待用户定夺）。**

按最自然的顺序走——HTTP 导入建来源，紧接着一条连接器部署观察——第二步稳定 422
`SOURCE_REVISION_NOT_FOUND`。原因是观察的 `source_revision_id` 取 `source.digest`，
而 `delivery_source_revisions` 只有 **git 导入**会写；HTTP 导入与关联都不写，
于是「导入一个 PR、连接器报一条部署」这条路缺的那一行没有任何 HTTP 入口能补。
夹具用公开原语补上并注明，**产品代码一行未改**。两条候选解（导入顺带写修订 / 观察按身份现取）
都动既有语义，所以留给你定。

**六、读数（实跑）。**

`cargo test --workspace` **2276 passed / 0 failed（66 套件）**（2274 → 2276，新增 2 条）·
V01 单跑 `-p bod-app --lib v01_two_customers` **1/0**（0.08s）· e2e `--test delivery_read_e2e
cli_and_http_agree` **1/0**（1.88s）· `[G-1f]` PASS「出口 6 条（**4 met / 2 unmet**），
矩阵 §17 0 Supported / 6 Unverified」· P0 8 项 PASS（G-1c 83 组件 / G-1e / G-1f）·
`--self-test` PASS · migration 56/112 · reach 五项 0（基线与代码一致）· openspec 26 ·
fmt 0 · clippy 0 · 本轮**未动前端**，前端读数沿用 6.7（75/75、typecheck 0、build 0）。

**七、反证三条（实跑 rc=101，复原后转绿）。**

① `evidence_reference` 退回观察 ID → 「共享制品：两个客户依据同一版来源」红；
② 更正把跟踪项下所有目标都算作受影响 → 「只影响甲」红（`affected_count=2`）；
③ CLI 读命令默认公司改成 `company-other` → e2e 在「CLI 读应成功」处红。
第 ③ 条特意改的是**读**侧，因为这条 e2e 的价值全在「两个读者对同一份事实给出同一份结论」。

**八、边界（未消灭）。**

① 更正不影响覆盖判定，所以 V01 只能靠时间线与受影响目标当差异证据，无法用「结论翻转」；
② CLI 读仍 `--db` 直连（写才经宿主）；③ HTTP 导入不写来源修订（上面第五条，待定夺）；
④ `LIST_BOUND = 200` 截断、事件流 401 无 CORS、3.1 无并发写保护三条老边界未动；
⑤ 真窗口 DOM 仍无断言——出口 5 因此维持 `unmet`，「CLI 那一半」已可执行。

📦 下次工程卡
- 本次已交付：7.1（V01 整条路径 + CLI/HTTP 一致性 e2e）、出口 3 改判 `met`（4 met / 2 unmet）、
  报告第五节（口径缺口）、`tasks.md` 7.1 勾选。
- 下次回来做什么：**7.2 T04**——受理点与 dispatch 点**分别**注入失效，两处失败码可区分、
  目的地零文件。现有 `http_dispatch_after_revoke_writes_no_dest_file` 只覆盖 dispatch 点；
  受理点一侧要造「入队时就该拒」的夹具，并把两处码并列断言（拒绝理由不同，不能同码）。
- 需带来的材料：本档案 + `tasks.md` 第 7 章 + 报告第三节（结论块在 `<!-- exit-claims -->` 之间）
  + `crates/bod-app/src/delivery_api.rs` 的 `v01_mount` / `register_local_channel` /
  `draft_then_send_on`（三件都已抽成可复用件，7.2 直接用）。
- 三个已知坑：① 改判前先勾任务，否则 `[G-1f]` 红；② 分发要求意图上的 `target_channel`
  与已登记渠道**完全一致**，否则 `FILE_UPLOAD_CHANNEL_MISMATCH`；③ 连接器观察必须先有来源修订行
  （HTTP 导入不写，见第五条），否则 422 `SOURCE_REVISION_NOT_FOUND`。
- 回访触发条件：7.2 做完，或用户要提交时回来（工作区当前未提交，9 轮改动都在里面）。

### 2026-12-01 第四十件：两处闸门分别咬人，三个状态各占一格 —— 7.2 T04 与 7.3 C03

**一、7.2 的第一件事不是写断言，是把「发送」这一步拆出来。**
原来的 `draft_then_send` 一口气走完草稿 + 发送，受理点取证要在「草稿已在、意图未建」的中间态
撤权——中间态在旧夹具里根本不存在。拆成 `draft_only` 与 `send_draft_json` 两个函数，受理点用例
与 dispatch 点用例走**同一个** `send_draft_json`：复制一份发送请求，测的就不是同一条链了。

**二、两处码不同才是重点，不是「都拒了」。**

| 时点 | 注入 | 码 | 副作用 |
| --- | --- | --- | --- |
| 受理点（发草稿 → 建意图） | 撤 `release_operators` | 403 `SEND_NOT_RELEASE_OPERATOR` | 目的地 0 文件、意图 0 行 |
| 外调点（意图 → 写目的地） | 入队后撤权 | 403 `FILE_UPLOAD_UNAUTHORIZED` | 目的地 0 文件、意图仍 `prepared` |

受理点读 `StageRequirement::Release`，外调点读已登记渠道的发布操作人名单——两条不同的判据。
合成一个码，事后翻审计就分不清「根本没受理」和「受理了没发出去」，而这两件事的下一步完全不同。

**三、受理点那条多钉了一件事：被拒那次不能留下幂等记录。**
恢复权限后**用同一个幂等键**重放，断言 `replayed=false`——若被拒那次写过幂等行，这里会是 `true`
或者干脆报重放。随后外调写出**恰好一个**文件。这样「零写入」就不只是「没写文件」。

**四、7.3 的 C03 是「三格并存」，不是「三格各测一次」。**
同一条目标上：分发 `disp-c03`（art-v02）、验证 `passed`、现场 `rolled-back` 到 `art-old`，
覆盖结论 `pending-verification`。三件事同时为真时任何单一状态码都会说谎——这正是 C03 要的。
时序走产品入口（导入 → 挂目标 → 部署观察 → 草稿/发送 → 回滚观察 → 撤回更正），
只有 `verification_records` 与 `delivery_dispatches` 两行直写，理由写在用例文档里
（CI 写验证、P10 受理分发都不在切片 1 的 HTTP 入口内）。

**五、「没有客户已使用」改成扫全树。**
原来只查 `body["customer_used_receipt"]` 与 `a["customer_used"]` 两个键名——那是「我记得它会出现在哪」。
现在递归收集所有键名，任一键含 `used` / `acceptance` 即红，另加序列化文本不含「客户已使用」。
反证时给 `TargetField` 加一个恒 `false` 的 `customer_used`，立刻被这条抓到。

**六、撞到一处比任务本身更重要的缺口（未修）。**
`links` 建出来的目标是 `acceptance=''` / `switch_state='unknown'` / `population_known=0`
（`store/delivery.rs` 插入语句写死），判定因此永远停在第 0 道闸门；实测补上 acceptance 之后
又停在「受影响人群未知」。推论：**切片 1 的 HTTP 路径造不出 `covered` 目标**，而 P10 受理分发
要求 `covered`——分发受理在切片 1 里不可达，「外部执行完成」只能靠 `delivery_dispatches` 直写呈现。
三条候选解（links 接受三项 / 导入的 acceptance 落到目标上 / 明确写「由 P10 流程写入」）
都改产品口径，不自行拍板，记在报告第六节。

**七、读数（实跑）。**

`cargo test --workspace` **2278 passed / 0 failed（66 套件）**（2276 → 2278，新增 2 条）·
`-p bod-app --lib delivery_api::tests` **62/0** · `--lib c03_` **1/0** · `--lib after_revoke` **3/0** ·
`--lib deliverable_detail` **5/0** · `[G-1f]` PASS「出口 6 条（**5 met / 1 unmet**），矩阵 §17
0 Supported / 6 Unverified」· P0 8 项 PASS · `--self-test` PASS · migration 56/112 ·
reach 五项 0（基线与代码一致）· openspec 26 · fmt 0 · clippy 0 ·
前端（未改，按门禁照跑）：75/75、typecheck 0、build 0（107.89 kB / gzip 41.14）。

**八、反证四条（实跑 rc=101，复原后转绿）。**

① 去掉 `send_delivery_draft` 的 Release 闸门 → 「撤权后不得受理发送」红；
② `SendError::NotReleaseOperator` 映射成 `FILE_UPLOAD_UNAUTHORIZED` → `left/right` 两码不等，红；
③ 投影把 `rolled-back` 并进 `observed` → `left: "observed" / right: "rolled-back"`；
④ `TargetField` 加恒 `false` 的 `customer_used` → 「不得凭空输出验收/使用回执字段」红。

**九、边界（未消灭）。**

① 出口 5 仍 `unmet`（真窗口 DOM 无断言）；② 上述 links → covered 缺口未修；
③ HTTP 导入不写来源修订（第三十九件第五条）仍未定夺；④ `.vue` 不进测试链路、CSP 只到构建通过；
⑤ Linux 默认并发下 `archive_coordination::commit` 仍随机 Busy（未定因，跨平台口径用串行全量）。

📦 下次工程卡
- 本次已交付：7.2（受理点 + 外调点分别注入，两码可辨）、7.3（C03 三态分列 + T05 更正追加）、
  出口 4 改判 `met`（5 met / 1 unmet）、7.6 勾选、报告第六节（links → covered 缺口）、
  档案第四十件。
- 下次回来做什么：7.x 只剩出口 5 的真窗口那一半。三条路：① 引入 `@vue/test-utils` + jsdom 做
  组件级 DOM 断言（改测试链路，需你点头）；② 起真 Tauri 窗口做冒烟（重，且 CI 上不稳）；
  ③ 维持 `unmet` 并在 proposal 里把出口 5 降级说明。**这一步要你先定方向**，不自行选。
- 若先不碰前端：`5.1` 余两条宿主化（`deploy-correct`、`upload`）与 `5.2` 只读子命令
  （`open_existing_readonly`）是主线里能立刻推进的部分。
- 需带来的材料：本档案 + `tasks.md` 第 7 章 + 报告第三/六节 + `docs/spec-notes/p0-support-matrix.md` §17。
- 四个已知坑：① 改判前先勾任务，否则 `[G-1f]` 红；② 分发要求意图上的 `target_channel` 与已登记
  渠道完全一致，否则 `FILE_UPLOAD_CHANNEL_MISMATCH`；③ 连接器观察必须先有来源修订行，否则 422
  `SOURCE_REVISION_NOT_FOUND`；④ 目标判定停在第 0 道闸门时别急着改断言——先看是不是 links 建的目标。
- 回访触发条件：出口 5 的方向定了，或用户要提交时回来（工作区未提交，十轮改动都在树里）。

### 2026-12-01 第四十一件：真窗口冒烟开起来了，它做的第一件事是证明「提交」走不通

**一、选了最重的那条路，就得先把「谁说了算」分清。**
页面只回答「现在 DOM 长什么样」，**算不算通过由 Rust 侧判**。所以驱动里没有一句 `assert`，
只有注入脚本、读回话、判超时；会话密钥的泄漏比对也在 Rust 侧做——把它交回页面去查，
等于为了查泄漏再泄漏一次。这条分界决定了后面两处取证错误能被自己发现。

**二、取证面错了两次，第一次错得很像真的。**
第一版用 `eval` / `Function` 探针测 CSP，结果是「放行」。若照此写结论，就会宣布
「CSP 在真窗口里没生效」——而实际上是**宿主注入的脚本与页面不在同一个 world**：
注入侧 `eval` 一律放行，注入侧写的全局变量页面也读不到。第一版内联脚本探针用了跨 world
的标记变量，于是把「读不到标记」误判成「脚本被拦」。
改成「内联 `<script>` 能不能改到 DOM 属性」之后，两个方向才都对得上：原配置 `blocked`、
`csp=null` 时 `allowed`。

**三、夹具不手抠库，全部经产品入口。**
`SqliteStore::open` 只做一件宿主不肯做的事（替不存在的库建 schema，与其它 e2e 同一个入口），
其余全部真走：`bod serve --db … --bootstrap-admin` → `member add` / `operator add`（HTTP）→
`channel register --db` → 用「导入 + `links`」预置一条带目标的跟踪项。第二次撞到 `401 BOD_API_DENIED`，
原因是拿描述文件里的 `handshake_token` 当 Bearer——业务接口只认握手下发的 `session_key`，
而这两个码长得一样，所以这一格必须握手，不能猜。

**四、view 档 8 步全绿（实跑）。** `real_window_renders_three_screens_and_imports_an_assignment`
**1 passed / 0 failed（5.28s）**：连接就绪（`spawned_by_desktop=false`，附着外部宿主）、三入口文案、
交办导入（宿主发回 `dt-25997d04…`）、待我决定列表加载完成、交付物 **1 行**且点开有「目标详情」、
内联脚本被 CSP 拦住、DOM（3415 字节）里没有会话密钥。

**五、full 档当场红，红出来的是一处产品缺口。**
`界面显示错误：DELIVERY_TARGET_NOT_IN_TRACKING`。同一份库里两行跟踪项对照——
夹具用 `links` 建的那条有 1 行目标，**真窗口点「导入」建出的那条 0 行**。
读代码即知：`submit_workbench_assignment` 把 `targets` 放进 `DeliveryImportRequest`，
而 `import_artifact` 在装配命令时**根本没有 targets 这一项**，全函数不出现 `body.targets`。
于是交办表单里填的「客户目标」在库里不存在，第 2 步必 422，第 3 步恒不可达。

**六、出口 5 的判词变了，结论没变。**
欠项从「没有 DOM 断言」变成「产品缺口」。`met` 只认做成了，不认点得开，所以仍是 `unmet`，
仍是 **5 met / 1 unmet**。`full_submit_chain_from_the_window` 用 `#[ignore]` 挂着并写明原因——
缺口一修就能立刻拿到「完整链跑通」的读数；删掉才是真丢证据。

| 判断 | 上一版 | 这一版 |
| --- | --- | --- |
| 出口 5 欠什么 | 真窗口 DOM 断言 | 产品缺口：导入不写目标行 |
| CSP | 只到「配置被接受」 | 真窗口实测拦截内联脚本 |
| 会话密钥不进 DOM | 代码阅读 | 真窗口 3415 字节 DOM 实测未见 |

**七、反证两条（实跑，均 rc=101，复原后转绿）。**
① `csp` 改回 `null` → 「CSP 没有挡住页面里的内联脚本」；② 泄漏比对的针换成页面上必然存在的
「bod 工作台」→ 「会话密钥出现在 DOM 里（DOM 长 3414 字节）」。顺带记一坑：给 `script-src` 加
`'unsafe-inline'` **不会**让探针通过——Tauri 注入的 CSP 带 nonce，带 nonce 时 `unsafe-inline` 按规范失效。

**八、读数（实跑）。**
`cargo test --workspace` **2278 passed / 0 failed（66 套件）**（主工作区未改，与上一轮同数）·
`window_smoke` view 档 **1/0（5.28s，8 步）** · 壳 `cargo clippy --all-targets -D warnings` **0**、
`cargo fmt --check` clean · `verify --stage P0` 8 项 PASS（`[G-1e]` 桥接与 CSP、
`[G-1f]` 出口 6 条 5 met / 1 unmet）· openspec **26**。

**九、边界（未消灭）。**
① 冒烟只在 Windows + WebView2 + 交互式会话可跑，**不进 CI**，覆盖到「渲染与接线」为止，
不含 CSS 布局与像素；② `full` 档要 `--ignored` 才跑，且现在是红的（缺口未修）；
③ 渠道登记只有 `--db` 一条路，且在宿主运行期也能写——与 ADR-0011「宿主唯一写者」的关系待定（报告第八节）；
④ 导出那次后台全量曾挂 28 分钟无输出，改「写日志文件」后才推进——**输出捕获本身会卡**，不是编译卡。

📦 下次工程卡
- 本次已交付：7.7（真窗口冒烟：驱动 + 夹具 + view 档 8 步）、出口 5 判词更新（欠项=产品缺口）、
  报告第一/三/七/八节、任务 7.7 勾选、档案第四十一件。
- 下次回来做什么：先定**导入不建目标**修哪一档（① `import_artifact` 收到 targets 就建目标 /
  ② 受理后自动走一次挂目标 / ③ 工作台补「挂目标」入口）。定了之后启用
  `full_submit_chain_from_the_window`，出口 5 才可能改判。
- 另三处旧的待定夺：`reconcile_send_intent` 缺 `StageRequirement::Release`、`accept_deploy_correction`
  缺成员闸门、HTTP 导入不写来源修订（第三十九件第五条）。
- 需带来的材料：本档案 + `tasks.md` 第 7 章 + 报告第一/七/八节 + `apps/desktop/shell/tests/window_smoke.rs`。
- 四个已知坑：① 冒烟必须 `BOD_BIN` 指向真宿主二进制，否则夹具起不来；② 业务接口要 `session_key`
  （握手拿），`handshake_token` 只用于握手；③ 宿主不替不存在的库建 schema；④ 后台跑全量别用命令替换
  捕获输出，写文件再看。
- 回访触发条件：导入建目标的修法定了，或用户要提交时回来（工作区未提交，十一轮改动在树里）。

---

### 2026-12-05 追加：五节点时间线的终止事实边界（ADR 性质决策，只增不删）

**场景**：规格 `decision-continuity` §35 要求「拒绝/撤销/被新修订取代 MUST 记录终止原因并停止旧答复投递」。
第一刀只做了 `TimelineTerminal` 的纯逻辑，宿主装配 `attach_timeline` 从未给 `input.terminal` 赋值。

**决策**：从 `delivery_corrections` 接终止事实，但**只接 send 类待决**（`send-blocked:*` /
`send-unknown:*`），按 `previous_send_intent_id` 精确匹配；coverage 缺口与同跟踪项的其它答复不接。

**理由**：更正改的是「那份答复」，不是覆盖缺口。把 coverage 缺口标成已终止，等于说「不用补了」，
而事实只是那份答复作废。精确匹配避免撤回一份答复连坐同跟踪项的另一份。

**代价**：`DecisionSources` 多一个字段，`TrackingRead` 多一个方法（默认空），14 个构造点补字段；
「人工拒绝」这一类终止仍无宿主事实源，暂不宣称覆盖。

**状态**：accepted（本轮实现，三层读数；红得对已验）。

---

### 2026-12-05 追加：真窗口断言不能查否定句子串（只增不删）

**场景**：2.3 第三刀把时间线逐格断言从 SSR 提升到真 WebView2。首版写「节点文案不含『已核验』子串」，
真窗口立刻红在 `execution-resumed` 格——它的证明范围是「不证明结果已核验」，是诚实的否定句。

**决策**：真窗口 DOM 断言改为「文案状态标签必须等于 `data-node-state` 属性」，不用自然语言子串做肯定/否定判断。

**理由**：诚实文案里必然包含它否定的词（「不证明结果已核验」「不把受理写成送达」）。子串匹配分不清
「已核验」与「不证明结果已核验」，会把真话判成假话；结构性属性（state + 标签映射）才能钉住行为。

**代价**：断言多一层标签映射，且要在真窗口里点开展开按钮才能采到节点；换来的是断言既更强又不误判。

**状态**：accepted（本轮实现，两次红得对已验）。

---

### 2026-12-05 追加：真并发压力的可测边界（ADR 性质决策，只增不删）

**场景**：2.3 规格「双端并发办理」要求「先受理的有效决定进历史，另一端保留未发文字、
展示最新修订及差异并要求重新选择，同一决定在时间线上只保留一条」。账本 ① 缺口写的是
「两进程同时提交的压力复现」。

**诊断**：ADR-0011 单宿主写者 + `host_lease` 使「两个宿主进程写同一库」在产品上不允许；
「两端」是两个客户端收敛到同一宿主的同一把 `Mutex<SqliteStore>`。工作台决策写端点当前只接
`observe`（补证不推进修订），所以「另一端被要求重新选择」依赖的「决定受理推进修订」没有
产品路径——这一半无法靠压力测试补出。

**决策**：真并发读数只测「同一决定（同一把幂等键）并发提交不双写」——两个 OS 线程 +
`Barrier` 真同时进入 handler，断言两端都 200、恰好一端首次写入一端重放、观察与回执各只 +1。
不同幂等键的并发各写一条，如实记为当前真实现为，不写成已覆盖「另一端重新选择」。

**理由**：压力测试该证明的是去重闸门在真并发下成立，而不是替缺失的产品动作造一个假读数。
把「不同键也只留一条」写成断言会逼产品改语义，超出本切片授权。

**代价**：规格「双端并发办理」的后半条（另一端重选）仍无读数，2.3 不能因此勾选；
新增用例只锁住写入端去重这一半。

**状态**：accepted（本轮实现，反证：关掉幂等重放判定后并发第二请求 500、用例红，还原后绿）。

### 2026-12-05 追加：测试夹具不得用直接改库造状态推进（ADR 性质决策，只增不删）

**场景**：跨端 409 核心证据 `v16_t1_mobile_reply_survives_desktop_revision_change` 要复现
「一端改了跟踪项修订、另一端拿旧修订提交被拒」。第四轮的实现是
`UPDATE delivery_tracking SET resource_version = resource_version + 1`——场景真、手段假。

**诊断**：产品里有带乐观锁的真推进原语 `bump_delivery_version`，其调用点之一
`append_delivery_link` 对应已 served 的 `link-source`（`POST /delivery-tracking/{id}/links`）。
夹具 trk-a 属 project-1、user-dev 是成员，具备真实写入权限。用直接改库推进属于本仓明令禁止的
「库里手抠」：它证明不了产品路径能把修订推进，读数只证明「测试会改库」。

**决策**：将该用例的状态推进改为真实 `link-source` 动作（挂工作包 wp-desktop-change，
版本 1→2），后续 409、跨端夹具比对全部成立。凡测试要造「别人改了状态」的时序，优先找已 served
的产品写动作，而不是 `execute_batch_for_test` 直接 UPDATE；只有产品确实没有该动作时，才允许
直接改库，并在注释/报告里如实写明「这一步无产品路径」。

**理由**：门的读数是给「产品能不能走通」用的，不是给「测试能不能摆好初态」用的。用真实动作
推进，红得对才有意义——把推进逻辑摘掉，用例真的红。

**代价**：用例多一次 link 写入与权限前置；换来跨端链路全走产品路径，且反证直接落在
`bump_delivery_version` 上。`link-source` 仍非「决定受理」专用动作，规格后半条不因此勾选。

**状态**：accepted（本轮实现，反证：摘掉 `bump_delivery_version` 后用例红在列表修订未变，还原后绿）。

### 2026-12-05 追加：方案 A 收敛为「两端接力用例」而非新建 accept 端点（ADR 性质决策，只增不删）

**场景**：用户定夺选择「补宿主受理动作」以闭合 2.3① 后半条（规格：先受理的有效决定进历史，
另一端保留未发文字、展示最新修订及差异要求重新选择）。初始设想是新建专用 accept 端点 +
修订栅栏。

**诊断（推翻初始设想）**：深入代码后有三条硬事实——① 规格只写「受理的有效决定进历史」，
**未定义**专用 accept 端点的副作用，凭空造一个「决定受理」证据类型属造假；② 幂等回执表
`result_kind IN ('tracking','candidate')`，新增受理类型要改 schema + 迁移，代价远超判据本身；
③ **既有动作 `draft`/`send`/`link-source` 就是决定受理的真实载体，已会推进修订**（第六刀已证
`link-source` 经 `bump_delivery_version` 推进），前端 `screen32` 的 409→刷新→重新选择回路也已存在
（`submit.ts::describeRevisionConflict` 明说「刚才填的内容还留着」）。缺的不是产品能力，是一条把
「另一端 decide → 409 → refresh → re-decide 成功且只留一条」串成可核对业务结果的用例：现有
第四轮用例直接用 409 体的 `current` 重提，**跳过了「刷新列表拿到新修订」这一步**。

**决策**：不新建端点、不改 schema；收敛为一条真用例，钉住完整链路的每一步读数，尤其补上
「重提用的修订必须等于刷新后列表里的值」这一环，并配红得对。

**理由**：架构服务于业务、简单优先。能靠既有产品路径把判据读数补齐，就不引入新的产品概念
和迁移。这也符合防幻觉红线——不编造规格里不存在的 API/证据类型。

**代价**：没有「决定受理」这个表面上的专用端点，2.3① 的措辞仍需如实写「用既有 link-source 受理
决定」而非「accept 端点」。换来的判据读数是真的、可复现的。

**状态**：accepted（本轮实现，诊断阶段主动推翻自己上一轮给用户的初始方案，符合 A6 认错修正）。

### 2026-12-05 追加：时间线「已送达」必须按意图精确匹配，不按跟踪项模糊匹配（ADR 性质决策，只增不删）

**背景**：追查 2.3 最后一格「已送达」的真实事实源时发现：`attach_timeline` 点亮这一格用的是
`intents.iter().find(|i| i.tracking_id == view.tracking.tracking_id)`——按跟踪项找**第一份**意图。
但同一跟踪项下可以有多份答复意图（V01 用例已证：甲/乙两个意图同一 tracking；撤回后重发也是）。
于是一份 `confirmed` 回执会把同一跟踪项下另一份 `reconciling/unknown` 答复的待决时间线也点亮成
「已送达」——把别人的送达回执算到本份答复上，正是「UI 必须诚实反映实际行为」明令禁止的。

**决策**：把送达回执的匹配键从 `tracking_id` 改为 `send_intent_id`，从 `item.id`
（`send-blocked:`/`send-unknown:` 前缀）解析出本待决对应的意图 ID 精确匹配——与 2.3 第二刀
终止结局早已采用的精确匹配口径一致。用例：同一跟踪项下两份意图，一份 confirmed、一份 unknown，
只给 unknown 那份建待决，断言它的「已送达」格停在待确认。红得对：改回按 tracking_id 模糊匹配应红。

**理由**：一条判据只认一个事实源；同一跟踪项多答复是本仓真实场景，模糊匹配会跨答复串味。
精确匹配不引入新产品概念、不改 schema，只是把已有 ID 用对。

**代价**：若某待决的意图 ID 与 sources 里的意图对不上（数据不齐），「已送达」格会如实停在待确认，
而不是借相邻意图的回执点亮——这正是要的诚实失败。

**状态**：accepted（本轮实现，待红得对与全量门禁确认）。

### 2026-12-05 追加：人工拒绝用独立追加表，不改既有更正表的 CHECK（ADR 性质决策，只增不删）

**背景**：规格 v1.6.1 §2 与客户端设计 §3.2 明确要求三种终止结局「人工拒绝 / 目标撤销 / 被新修订取代」
各有独立结局并记录终止原因。实现里 `delivery_corrections.operation` 的 CHECK 只有 `withdraw`/`supersede`
两值——人工拒绝无宿主事实源，是 2.3 任务范围内唯一能靠真实产品路径闭合的缺口（已送达正例已证伪：
`prepared+confirmed` 不生成待决，恒待确认是如实的）。

**决策**：用户授权后，用**新迁移 062 建独立追加表 `delivery_rejections`** 承载人工拒绝，走既有
`correct` 写端点按 `operation=reject` 分流写入；读侧 `list_corrections` 把两张表 UNION 成
`CorrectionRecord`（`operation="reject"` 保持原样），`attach_timeline` 按 operation 分支写
「答复已被人工拒绝：…」。**不改 `delivery_corrections` 的 CHECK、不重建表、不迁移既有数据**。

**理由**：① 本仓迁移史从无重建表先例，策略是「只追加、不改既有表」；改 CHECK 要重建带 4 个索引、
2 个触发器、2 个外键的 `delivery_corrections`，是不可逆的高风险操作，为一个枚举值不值得。
② 人工拒绝在领域上就是「一类终止更正」，与 withdraw/supersede 同属 `delivery_correction` 家族，
读侧 UNION 后上层看到的是统一的更正流，接线口径一致。③ 走既有 served 端点 + 既有幂等/审计/授权路径，
不造新端点、不造假数据——与上一轮被否决的「凭空造 accept 端点」有本质区别（那次规格未定义副作用）。

**代价**：两个表存同类事实，读侧需 UNION 并各自排序后归并；`deliverable_detail` 详情页的更正列表
需要决定要不要也含人工拒绝（本轮范围只到时间线终止接线，详情页保持只见 withdraw/supersede，如实记录）。

**状态**：accepted（用户明确授权，本轮实现）。

### 2026-12-05 追加：缺产品事实源的 MUST 应收窄进非目标，不用例硬凑（ADR 性质决策，只增不删）

**背景**：2.3 推进九刀后，把剩余缺口与 1.1 / 1.2 / 1.3 / 2.5 / 2.6 / 1.11 ① 逐条实测，全部确认
**没有可用的产品事实源**。判据统一为「这个缺口能不能用真实端点或真实写原语造出来」：
`outbox=confirmed` 只由真 dispatch 写出且该意图不生成待决（2.3 ③）；发行包无外联统计代码
（1.1/1.2/1.3）；`ObservationKind` 仅三值、`parse_source_kind` 只认 `connector/manual/internal`、
无客户签收回执表（2.6）；无 `attachments` 表、`references` 只是草稿字符串列表（2.5）；
`admit_submit` 不读委任、`authority_epoch` 未接 served 端点（1.11 ①）。详见
`docs/reports/v16-slice1-alignment.md` §34.2。

**决策**：按 P8/P9 归档先例，把五项显式收窄进 `proposal.md` §非目标「本切片实测断点」，
逐项写明关闭条件；`tasks.md` 导言加收窄索引指向。不再把这五项当作「待补的用例」推进。

**理由**：缺口是「事实源不存在」，不是「用例没写」。继续用测试夹具造近似读数（例如给
「已送达」格塞一条构造的 confirmed 快照）会让报告显示覆盖、而界面实际无此能力，直接违反
「UI 必须诚实反映实际行为」；也会让后来的读者误判该能力已具备。

**代价**：五项在本 change 内不会变成 Supported，需在引入外发通道／发布包抓包／客户签收录入／
附件登记／委任与 epoch 校验后重新评估。**换来的是**：任务账本与报告不再把「缺事实源」读成
「缺用例」，归档前置四问能给出确定答案。

**状态**：accepted（本轮执行，五项各自附实测查证位置）。

### 2026-12-06 追加：证明范围读「最后一条已证实节点」，不往前回落（ADR 性质决策，只增不删）

**背景**：`apps/workbench/src/card.ts` 的证据段曾写死
`证明范围未知（列表未给出，需到目标详情核对）`，理由是「列表 DTO 里没有证明范围」。
核对后发现这句是假话——`DecisionItem.timeline[].scope` 就在列表 DTO 里，每一格都带
「这一格能证明什么、不能证明什么」。界面把「宿主给了、界面没读」报成「宿主没给」。

**决策**：新增 `proofScope(timeline)`，取**最后一条 `state == "confirmed"` 节点**的 `scope`：

1. 从后往前找，命中即返回，**不往前回落**。更早那一格的范围描述的是更早那一步，
   拿它当当前范围等于把旧结论读成新结论（1.7 的分发版本回退、1.8 的验证结论回落是同型错）。
2. `terminated` 不算已证实。
3. 最后一格 `scope` 为空时明写「「X」未给出范围」，不拿上一格顶替。
4. 一格都没证实（`proofScope` 返回 `null`）写「时间线里没有已证实的节点」，
   并明确不写成「列表没给」。

**理由**：这一格的价值在于告诉用户「现有证据只证明到这里」。回落会让界面在证据不足时
显示一条更强的证明范围，正是本仓明令禁止的「把缺失当成结论」。

**反证**：把扫描方向反过来（等价于回落），`card.test.ts` 两条正例立刻红，还原后 157 全绿。

**配套**：`decisions_timeline_expanded` 探针加采证据段三行，`window_smoke` 断言第三行
是结论（`data-unknown` 缺省）且不含「列表未给出」——真 WebView2 读数 2 passed。

**同时收窄**：「有效期」无事实源（`DecisionItem` 无到期字段；`expires_at` 只属于管理委任与
客户回执；待决无委任关联路径），按前一条决策收进 `proposal.md` 非目标表第 6 项。

**状态**：accepted（2026-12-06 执行，读数见报告 §36）。

### 2026-12-06 追加：上下文引用与安全判定字段分开存，读不懂的版本回退只读（ADR 性质决策，只增不删）

**背景**：P2 任务 3.1 要在「待决 / 接续」上落五个可选字段（`decision_ref` /
`mandate_ref` / `session_ref` / `source_event_id` / `milestone`），并明确要求与既有
`authority_epoch` / `expires_at` / `policy_version` **不混写**。

**决策一：单独一张 `delivery_context_refs`，不给待决加列。**
待决是纯投影（`project_decisions` 从覆盖缺口、发送意图、对账案件、澄清问题现算），
没有表可加列。即便将来落表，这五个也是**上下文引用**（引自哪儿）而不是**业务事实**。

**决策二：与安全判定字段物理分开。**
`authority_epoch`（谁有权）、`expires_at`（何时失效）、`policy_version`（按哪版策略）是
安全判定输入；五个引用字段不参与任何判定。混在一处，读的人会把「引用了某份委任」
读成「持有该委任的授权」——一次读错就是一次越权。分开存是让这个误读在结构上不可能。

**决策三：`schema_version` 落库，读不懂就回退只读。**
读到高于本版本能解释的版本时（`ContextRefState::Unsupported`），宿主把该条待决的
`available_actions` 清空，只留摘要、处置与修订（事实不因读不懂而变，只有「能不能动手」变）。
**不把读不懂的扩展当「没有」**：新版本可能带本版本不理解的约束，忽略它等于让约束静默消失。
这条是「保守失败」而不是「保守拒绝」——不阻塞读取，只阻塞动作。

**决策四：接续面的主体标识是「事件 + 目的地」。**
一条未知动作是「某次外发发往某个目的地」，单用 `event_or_command_id` 会让同一次答复的
两个渠道共享同一份引用（实跑撞出：为一条登记引用，另一条被顺带点亮）。
`resume_action_subject_id` 是这条规则的唯一出处。

**代价**：这一版 `context_refs` 只透传不消费，写入没有产品路径（只有库层原语），
接续面还没有界面消费它。**换来的是**：切片 3 接委任时不必再改表、再改 DTO、再补一次迁移，
而且「读不懂怎么办」已经有一个可测的答案。

**状态**：accepted（2026-12-06 执行，读数见报告 §37）。3.1 勾选不代表启用。

### 2026-12-06 追加：材料处置 HTTP 面的三条授权/契约决策（只增不删）

**背景**：1.4/1.5 的判定与库层写入早在 12-03 就有读数，唯独没有产品入口。
本轮补四条端点与设置页入口，未改判定、未改库层门禁。

**决策 1 — 共用材料的客户可见范围按「引用涉及的客户」算，不按 `materials.customer_id` 单列算。**
共用材料的归属列为空（甲、乙各挂一个目标）；按那一列判客户协作者会把两个客户都挡在门外。
`material_scope` 返回 `customer_ids: Vec<String>`，由材料归属加 `material_references` 的
DISTINCT 客户合并。用例先红在 404 才逼出这条规则，不是先写规则再补用例。

**决策 2 — 恢复的水位只决定能不能开读，不决定重放范围。**
水位不可确认时仍全量重放台账（少放一条就是让撤销的读权悄悄复活），
但 `reads_open=false` 是全局闸门：未受本次处置影响的目标也一律关门。
前端水位留空传 `null` 不传 0：0 是已知水位，传 0 等于把「不知道」写成「知道」。

**决策 3 — 契约组件名不能与 `$defs` 提升出的类型名撞。**
`MaterialDisposalResponse` 内嵌 `ReceiptView` 会被提升成同名组件，
读回端点再注册 `ReceiptView` 即冲突。组件名用 `MaterialReceiptView`
（与 Rust 类型名刻意不同）。这类冲突在生成文档时才发现，不在类型检查阶段。

**状态**：accepted（2026-12-06 执行，读数见报告 §38）。1.4/1.5 仍不勾选：
真备份恢复、已导出副本登记、到期自动复核三条产品路径仍缺。

### 2026-12-06 追加：真恢复的撤销来自快照，重放只是幂等加固（只增不删）

**背景**：1.4①「恢复备份前后读数」/ 1.5①「PRIV-T2 恢复路径测试」此前只有库层模拟恢复
（`UPDATE active=1` 手抠）。本轮用 `create_backup`(VACUUM INTO) → `restore_to_new_host` →
`replay_material_disposals` 串成两条真用例（读数见报告 §39）。

**决策 1 — 真整库快照恢复时，撤销来自快照本身，不来自重放。**
`restore_to_new_host` 复制整库，处置台账表随库回到备份点。备份在处置后做 → 快照已含
撤销 → 恢复后甲仍不可读；重放那 1 条是幂等加固，不改变读面。不能把用例绿读成
「重放救回了撤销」——这是两件不同的事。

**决策 2 — 备份点之后的处置，真恢复救不回，如实记为边界。**
整库快照把状态与台账一起回退，备份后的处置连台账都没进快照，重放 0 条、甲重新可读。
规格「先重放撤销再开读」的语义在真整库快照下由**水位闸门**守住（水位不可确认时全局
`reads_open=false`），不是靠重放追平备份后的处置。要救回备份后处置需要独立于快照的台账日志，
本仓没有，记为缺口不硬凑。

**决策 3 — 互为反证优于临时关代码。**
两条用例唯一变量是备份与处置的先后，结果相反（甲不可读 vs 重新可读），直接证明断言非恒真，
无需注入开关再还原，反证本身可复跑。

**状态**：accepted（2026-12-06 执行）。1.4/1.5 仍不勾选：备份影响项无保留期列、
已导出副本无登记表、到期自动复核无产品路径；真恢复边界如实记录。

### 2026-12-06 追加：2.4/2.6 收窄为非目标——渠道维度不等于内容语义维度（只增不删）

**背景**：对 19 项未勾任务逐项核实事实源后，确认没有「有真实产品路径且未做」的实现任务。
2.4/2.6 两项空白任务同样缺事实源，按既定 ADR 收窄进 proposal 非目标第 7/8 项（读数见报告 §40）。

**决策 1 — 不能把「观察渠道」读成「证据内容语义」。**
`EvidenceStamp.source` 只有 `connector`/`manual`/`internal` 三值，说的是这条证据怎么来的；
规格四类「执行端报告/测试结果/客户环境观测/客户签收」说的是这条证据证明什么。
两者正交：前端 `evidence.ts` 读了字段不等于能推出四类——强推就是把渠道当内容，界面说假话。
同类错误已在 2.1「证明范围写列表未给出」、1.7「分发版本回退」被判过，这里第三次守线。

**决策 2 — 别的 Change 的纯逻辑不能当本切片的 B 端事实源。**
`impact_revalidation`（P3 impact-analysis）有完整的 `ImpactAssessment`，
但无库层表、无写入者、未 served，拿它当切片 1 2.4 的 DTO 是冒充事实源。
判据「与 B 端 DTO 一致的修订读数」没有 DTO 就如实收窄，不造组件夹具凑数。

**决策 3 — 收窄不是「没时间做」，要逐文件实测 + 写具体关闭条件。**
第 7/8 项各附源码命中（`delivery_api.rs` 三处全是材料处置 / `screen31.ts:326` 写死 `[]` /
`parse_source_kind` 三值）与关闭条件（依赖边采集路径 + 影响评估端点 / 四类来源语义录入 + 修订上下文事实源）。

**状态**：accepted（2026-12-06 执行）。本轮零代码改动，门禁沿用 §39 读数；
`openspec validate` 本机仍不可用，收窄改动未在严格校验下复核——记为缺口。

### 2026-12-06 更正：PATH 没装不等于工具不可用——openspec 用 npx + CI 锁定版本跑（只增不删）

**背景**：多轮报告记「openspec validate 本机 command not found、未取得读数」，第五轮因此把
收窄改动标为「未经严格校验」。本轮实测更正（报告 §41）。

**决策 1 — 「command not found」只说明 PATH 没装，不说明工具不可跑。**
权威用法在 `.github/workflows/ci.yml:135-147`：
`npm i -g @fission-ai/openspec@1.15.0` → `openspec validate --all --strict`。
本机 `npx -y -p @fission-ai/openspec@1.15.0 openspec validate --all --strict` 即跑出
**27 passed / 0 failed**，单 change 校验亦 valid。以后遇到同类「本机不可用」判断，先查 CI 安装方式。

**决策 2 — 版本必须锁 CI 的 1.15.0，不用 latest。**
registry 上 `openspec` 是 0.0.0 占位包，`@fission-ai/openspec` latest 已到 2.3.0；
CI 注释明写「版本与本地一致，避免漂移」。用 latest 会把 CI 绿 / 本地红（或反之）误判成产品问题。

**决策 3 — 更正公开、历史不改。**
此前记录保留原样，作为环境变迁痕迹；新读数写进 §41 并声明「以本节为准」。
判断错了公开更正并改文档，不静默覆盖历史（与「只增不删」一致）。

**状态**：accepted（2026-12-06 执行）。第五轮「收窄改动未经严格校验」缺口已闭合。

### 2026-12-06 追加：收窄要分清"判据要求的诚实"与"超出判据的额外能力"（只增不删）

**背景**：1.4 / 1.5 判据读数与出口件（四端点 + 真备份恢复）全齐，但三条残留缺口悬着未收窄也未做。
本轮核对其判据原文后收窄并勾选（读数见报告 §42）。

**决策 1 — 收窄前先重读判据：规格要的是"不明保持不明"，不是"消除不明"。**
1.4 判据「不明保持不明，不写成确定清除」、1.5 判据「进度未明保留待核对」——
现有实现因无保留期列/无副本追踪/无调度器而如实给出"不明 / 待核对"，**这正是判据成立的方式**。
三条残留缺口要的是"把不明升级为确定的额外能力"，超出判据。收窄它们不收回任何已承诺行为，
所以 1.4/1.5 可勾选——这与"降低断言换绿灯"是两回事，判据一个字没放宽。

**决策 2 — 账本状态要真实：既没做也没收窄是最差状态。**
1.4①③/1.5③ 此前不属于"待补用例"（已核实无事实源），也不在非目标索引里，
导致账本长期显示"未勾但无下一步"。给它们明确归宿（收窄 + 关闭条件）比悬着更诚实。

**决策 3 — 勾选 ≠ 能力升格。**
1.4/1.5 勾选只表示本 Change 内判据与出口件闭合；能力矩阵仍 0 Supported / 6 Unverified，
升格属 4.3 独立评审，不因勾选自动发生。

**状态**：accepted（2026-12-06 执行）。openspec 27/27；账本 3/22 → 5/22。

### 2026-12-06 追加：闭环资格复核穷尽——不勾空勾是纪律（只增不删）

**背景**：继续用「判据 + 出口已齐才勾」的尺子复核剩余 20 项，确认最后三组候选都不能勾。

**决策 1 — 元任务「每个里程碑」不能在里程碑未完时提前勾。**
4.1 门禁读数虽齐（§39.5 + §41），但它承诺的是「每个里程碑」，此刻还有 20 项未勾，
勾它等于提前宣称全部跑过。归档前统一勾。

**决策 2 — 登记任务要有登记产物，不是判据行文字就够。**
3.2/3.3/3.4 判据在 tasks.md 有登记，但归档先例（P9 2.4 `ActionWiring::prerequisites()` +
断言、P10 1.4 纯函数 + 只读检查）证明「如实登记」能勾是因为有产物与断言。
本仓三项零代码落地，勾了就是「登记断言不等于实现」要防的空勾。不勾。

**决策 3 — 账本到边界时，交付「重评触发清单」而非制造勾选。**
报告 §43 汇总 11 项非目标的关闭条件 + 当前事实源状态 + 触发后动作，让「何时回来重评哪项」
一目了然。这是真实治理交付，不制造假进展。账本停在 5/22 是诚实边界。

**状态**：accepted（2026-12-06 执行）。本轮零代码、零勾选改动；openspec 沿用 §41 的 27/27。

### 2026-12-06 追加：提交闭环——授权才写、push 前修正、sha 三方核对（只增不删）

**背景**：用户显式「提交」授权后执行 4.2（读数见报告 §44），五轮累积改动一次 commit+push。

**决策 1 — 未授权不写，授权后一次闭环。** 前八轮 HEAD 始终 `bbf5470`，本轮授权后
`git add -A` → commit → push，不拆分、不遗留。commit `dc43891`（36 文件 / 5062 insertions）。

**决策 2 — message 错误在 push 前修正，不把错标题推上去。** bash 的 `-m @'...'` 是 PowerShell
here-string 语法，字面 `@` 混入标题；未 push 时 `git commit --amend` 修正，远端只见正确标题。
amend 只用于「未共享的提交修正」，已 push 的提交不 amend。

**决策 3 — 远端核对要核同一事实，工具限流就换等价路径。** `api.github.com` 匿名限流时返回
http 200 + rate-limit JSON（不能把 `sha=?` 当成真值），改用同 SSH 链路 `git ls-remote` 核
`refs/heads/main`，与本地 HEAD、`origin/main` 三方一致。推到 URL 不自动更新跟踪引用，
显式 `git update-ref` 同步。

**决策 4 — 提交 ≠ 能力升格。** 4.2 勾选（账本 6/22）只表示提交闭环；4.1「每个里程碑」门禁
元任务归档前勾，4.3 升格需独立评审，能力矩阵仍 0 Supported / 6 Unverified。

**状态**：accepted（2026-12-06 执行）。openspec 勾选后复验 27/27；本批文档不再提交（授权仅一次）。

### 2026-12-06 追加：v16-slice1-alignment 归档——未勾项随归档保留（只增不删）

**背景**：用户显式「归档」授权。执行 4.1 归档前全量门禁 + `openspec archive`（读数见报告 §45）。

**决策 1 — 未勾项不阻塞归档，按 P9/P8 先例如实随归档保留。**
P9 归档时勾48/未勾5，本 Change 归档时 7/25（未勾 18）——归档是 Change 生命周期终点，
不是「所有任务完成」的声明。15 项分四类（非目标11/真实缺口8/登记3/4.3），
以「已知缺口 + 重评触发条件」形态随归档保存，report §43 是重评索引。
勾 4.1 只表示「归档前门禁全跑过」，不表示未勾项完成。

**决策 2 — 归档必须跑最后一次全量门禁，且真窗口要重跑。**
4.1 承诺「每个里程碑一次全量门禁」，归档是最后里程碑：2413 passed / 前端 165 / G-1c 105 /
G-50 PASS / openspec 27/27 / 真窗口 2 passed（带 --no-sandbox 绕开本机注入）全绿才勾。
单独重跑 xtask 因 `reach::repository_scan_is_self_consistent` 单条 212s 超时被 SIGTERM——
全量已含其 96 passed，不误判为失败。

**决策 3 — archive 的库存变化要同步 AGENTS.md，历史计数不追溯改写。**
archive 把 5 个 spec delta create 入 main specs：capability 18→23、需求 110→128、场景 152→182。
AGENTS.md 三处口径同步；工程档案里 P8 的「18/110/152」是当时真实读数，保留。
归档后 openspec 校验 27→31 passed（5 新 capability 入库）、verify P0 G-50 引用数不变——
证明归档只加规格、不破坏既有引用。

**状态**：accepted（2026-12-06 执行）。归档为 `2026-12-06-v16-slice1-alignment`；
未 commit/push（用户只授权归档，归档产生的文件变动留工作区待授权）。

### 2026-12-06 追加：归档产物已提交，并更正分母与三项推进决策（只增不删）

**决策 1 — 归档产物提交是独立动作，上一条「未 commit/push」已被后续提交取代。**
`4effa47`（chore(v16): 归档 v16-slice1-alignment 并同步规格库存（7/25））把归档目录、
5 个新 capability 与账本同步一次性提交并推送；`git status -sb` 干净（仅本地工具链目录）。
上一条「留工作区待授权」是当时事实，不删，按本条目更正。

**决策 2 — 账本总数是 25，不是 22。**
本档早前条目里的「3/22 → 5/22」「6/22」是分母笔误，分子（已勾数）正确；权威更正见
`docs/reports/v16-slice1-alignment.md` §45.0。历史行保留原样，引用时以 25 项为准。

**决策 3 — 后续三项按用户确认推进。**
① 多主体会话立独立 Change，先出 ADR 说明宿主签发的主体凭据与保管方式（修订 ADR-0007 §6 的现行边界）；
② CLI 直写收口：先迁 `channel` / `tier` / `coordination` 三族并加机械守卫，`repository` 全族另立 Change；
③ 4.3 按独立评审记录收口：评审记录进 `reviews/`，归档 tasks 追加链接后勾选，能力矩阵保持 0/6。

**决策 4 — 第一批先做账本对齐、`channel` 宿主化与矩阵第 1/2 行证据。**
取证纪律不变：跑不出真实读数的项如实记未取得，不用设计或静态扫描冒充运行时证据。

**状态**：accepted（2026-12-06 执行）。第一批实施读数见报告 §46。

### 2026-12-07 追加：第二、三批落地（tier + coordination 宿主化、G-1g 收口）

**决策 1 — 三族写命令全部改为宿主客户端，CLI 不再打开可写业务库。**
`channel register/revoke` → `POST /api/v1/file-channels`；`tier decide` →
`POST /api/v1/tier-decisions`；`coordination regroup` → `POST /api/v1/coordination/regroup`。
宿主编排只在 `bod-app`（`file_upload_channel` / `tier_command` / `coordination_command`），
公司与主体由宿主装配时定，请求体没有这两项。`coordination_command` 把
「装配 → 研判 → 规划 → 提交」整条链搬进宿主：前两步只读、提交在唯一写事务里，
结论从同一次事务写下的运行记录回读，不在命令侧再解释一遍。

**决策 2 — G-1g 从「按文件登记例外」收紧到只剩两处。**
例外现为 `smoke.rs`（2 次，一次性冒烟库）与 `repository_commands.rs`（1 次，待独立 Change）；
`main.rs` 例外随 coordination 迁移删除。本地校验仍留在 CLI（`validate_command` 共享同一份解析），
但只挡拼写错误，不产生第二套业务判定。

**决策 3 — 契约与生成物同步。**
OpenAPI 重新 bless：组件 112 → 117（新增 `RegroupCommand` / `RegroupReport` /
`RegroupErrorResponse` / `BasisObservation` / `CandidateView`）；`workbench-dto` 生成
`apps/workbench/src/generated/api.ts`，漂移读数同步为 117。`reach-baseline.tsv` 写入
`tier_command` 与 `coordination_command`（两者都有生产路由，属可达）。

**决策 4 — 本批读数（全部实跑）。**
全工作区 `cargo test --workspace --test-threads=1` 2417 passed；`coordination_cli` 14、
`coordination_e2e` 3、`tier_cli` 8、`d08_tier_trail` 1、`openapi_contract` 11、
`workbench_dto` 7；`xtask verify --stage P0` 全 PASS（G-1g 例外 2 个文件）；
`migration-check` 62 脚本 / 124 表；`openspec validate --all --strict` 31 passed；
`cross --worktree` 判定可只跑单平台。以上均未 commit/push。

**决策 5 — 已知抖动，不当新缺陷。**
`archive_coordination::commit::tests::second_change_restages_on_prior_result_then_commits`
在并行负载下偶发 `Busy`（本次 `--test-threads=2` 撞到一次，单跑与串行全量均过）；
该模块本批零改动，属既有文件锁竞争的测试抖动。全量门禁以串行 2417 passed 为准，
并行抖动单列观察，不通过放宽断言或删除用例来「修」。

**状态**：accepted（2026-12-07 执行）。未 commit/push，等用户授权。

### 2026-12-07 追加：ADR-0014 v1 落地（宿主签发主体凭据 + 短期令牌）

**决策 1 — 两层凭据，宿主只存摘要。**
长期凭据 `bodsub_<id>.<secret>` 只在签发响应出现一次；宿主存 SHA-256 摘要。
`POST /api/v1/sessions` 用长期凭据换 10 分钟 HMAC-SHA256 令牌 `bodst_<payload>.<mac>`，
令牌绑定公司、宿主实例与到期；业务接口只认令牌。

**决策 2 — 管理入口只认宿主会话密钥。**
签发/撤销/列表走 `Auth::LocalAdmin`：主体令牌不能自我签发、扩权或撤销别人。
凭据存在后普通 Bearer 拒绝纯会话密钥（机械开关按有效凭据计数），本地管理仍可用，
避免把自己锁死。v1 不实现凭据级 scopes，权限仍只由 `access_record` 判定。

**决策 3 — 撤销无第二张表。**
令牌无状态；每请求按 `credential_id` 读凭据行并复核 `revoked_at_ms`/到期。
撤销置一次时间戳，旧令牌下一次请求即 401。签名密钥只在进程内存，重启即失效。

**决策 4 — 契约与读数。**
OpenAPI 组件 117 → 124（IssueCommand / IssuedCredential / CredentialView /
CredentialListResponse / RevokeCommand / SessionResponse / CredentialErrorResponse）；
`workbench-dto` 同步 124。`register` 对「仅差 title」的同一类型不再误报
（schemars 只在独立形态写 title），这是契约自洽检查的必要修正。

**证据（实跑）**：`subject_session_e2e` 1 passed（两名主体同宿主、审计按令牌主体、
有凭据后会话密钥 401、撤销即时失效、篡改令牌被拒、列表无摘要/明文）；
`http_router` 27 passed（含 LocalAdmin 与回退开关）；`subject_credential` 3 passed
（含 RFC 4231 HMAC 向量）；`tier_cli` 8 / `coordination_cli` 14 / `coordination_e2e` 3 /
`d08_tier_trail` 1 均未受影响。全量门禁见本轮末尾读数。

**状态**：ADR-0014 仍为 `proposed`，等用户签署；代码按 v1 已落地，未 commit/push。

**本轮读数（2026-12-07）**：全量 `cargo test --workspace --test-threads=1` **2424 passed**；
`verify --stage P0` 全 PASS（G-1c 124 组件、G-1g 例外 2 文件）；`migration-check` 63/125；
`reach --check` 一致；`openspec validate --all --strict` 31；`cross --worktree` 判定
「必须跨平台」且 **Linux 全量已跑**（满足该判定的 Linux 一侧；Windows 由 CI 覆盖）。
并行定向跑时 `host_handshake::correlation_ids_are_unique_and_carry_instance_prefix`
因全局序号的测试间竞争偶发失败，单跑与串行全量均过；不是本批引入的行为变化。

### 2026-12-07 追加：主体令牌接到桌面壳（桥接白名单 2 → 3）

**决策 1 — 长期凭据不过桥。**
壳侧 `subject_session` 自己读 `BOD_SUBJECT_CREDENTIAL` 或描述文件旁 `subjects/` 下唯一的
`bodsub_...` 文件，调用 `/api/v1/sessions` 换 10 分钟令牌；前端只拿到短期令牌。
没有凭据返回 `None`（单用户继续用会话密钥）；配置了却换不到则报错，不静默退回宿主账户。

**决策 2 — 令牌只进内存，按到期重换。**
`api.ts` 的 `createClient` 增加可选的 `subjectToken` 提供方；`App.vue` 在闭包里缓存
`{token, expires_at_ms}` 并提前 30 秒重换。令牌不进 ref、DOM、localStorage 或错误文案。
`bridge_guard::ALLOWED` 增加 `subject_session`（只读：换令牌不写业务库），G-1e 通过。

**决策 3 — 补齐构建前提。**
`apps/desktop/shell/icons/icon.png` 在干净检出里缺失会让 `generate_context!` 直接失败；
补一个 32×32 RGBA 占位图标（仍是占位，不改变 bundle/图标质量声明），壳在本机 `cargo check` 通过。

**读数**：前端 `node --test` 166 passed；`vue-tsc` 通过；壳 `cargo check` 通过；
`verify --stage P0` 的 G-1e 通过（3 条命令）。`vite build` 在本机因
`@rollup/rollup-linux-x64-gnu` 缺失失败（npm 可选依赖的已知问题，非代码问题；CI 新装依赖）。
未 commit/push。

### 2026-12-07 追加：ADR-0014 签署 + 真窗口断言

**决策 1 — ADR-0014 由项目负责人签署为 `accepted`。**
`adr/0014-host-issued-subject-credentials.md`、`adr/README.md` 与 AGENTS 当前推进 ③ 同步；
落地记录中的「待签署」改为「2026-12-07 签署」。ADR-0007 §6 的修订指针保留。

**决策 2 — 真窗口断言 3 条全过（不是 SSR / mock 运行时）。**
`cargo test --manifest-path apps/desktop/shell/Cargo.toml --test window_smoke -- --test-threads=1`：

| 用例 | 读数 |
|---|---|
| `real_window_renders_three_screens_and_imports_an_assignment` | 通过；`subject_tokens_checked=0`（单用户走会话密钥） |
| `full_submit_chain_from_the_window` | 通过；导入 → 补证 → 草稿 → 提交意图全链 |
| `real_window_uses_subject_token_and_keeps_it_out_of_dom` | 通过；`subject_tokens_checked=1`、`subject_token_present=false`，审计 `import-source` 的 actor 为 `window-subject` |

第三条用真库、真宿主、真 CLI 签发凭据；壳从 `BOD_SUBJECT_CREDENTIAL` 读长期凭据换令牌，
前端用令牌提交，Rust 侧把令牌与 DOM 比对，审计再证明身份不是宿主账户。

**决策 3 — 前端构建在本机恢复。**
`vite build` 此前因 `@rollup/rollup-linux-x64-gnu` 缺失失败（npm 可选依赖问题）；
用 `npm install --no-save --package-lock=false @rollup/rollup-linux-x64-gnu@4.69.1`
补齐 `node_modules`（锁文件未改），`dist` 重新生成（gitignored）。壳现在加载的是含
`subject_session` 的构建产物——这也是第三条真窗口用例能过的前提。

**读数**：窗口 3 passed；前端 `node --test` 166 passed、`vue-tsc` 与 `vite build` 通过；
壳 `cargo check` 通过；`xtask` 96 passed；workspace clippy 干净；`verify --stage P0` 全 PASS
（G-1e 3 条命令）；Rust 全量仍为上一轮 2424 passed（本步未改 `crates/*` 生产代码）。
未 commit/push。

### 2026-12-07 追加：s1 与 multi-subject 归档

**归档 1 — `s1-zero-agent-workbench`。** 任务 43/43，出口报告 6 met / 0 unmet。
`openspec archive` 同步 4 个 delta：`delivery-draft` +3 / ~1、`delivery-tracking` +3 / ~1，
新建 `host-singleton`（5 需求 / 9 场景）与 `workbench-client`（6 需求 / 16 场景）。

**归档 2 — `multi-subject-session`。** ADR-0014 v1 的规格载体，21/21 勾；
`subject-session` 8 需求 / 17 场景进 `openspec/specs/`。本 Change 不新增运行时行为，
只把已落地的凭据/令牌/回退关闭/撤销/审计/真窗口证据写成可测试规格，
并明确移动端与插件为 Non-Goals。

**读数**：`openspec/specs/` 现为 **26 capability / 153 需求 / 241 场景**；
`openspec validate --all --strict` 33 passed；真窗口 3 passed；前端 166 passed；
`xtask` 96；workspace clippy 与 `verify --stage P0` 干净。改动仍未 commit。

### 2026-12-07 追加：`repository-host-writes` 立项

最后一个 G-1g 写例外已拆成可执行 Change（`openspec/changes/repository-host-writes`，未实现）：

- 14 个写操作迁宿主：register/revoke、enqueue/claim、record-verification/record-acceptance/
  redeem/update-ref/accept/consume、rebuild/retire-unbound、record-plan/enqueue-plan。
- 3 个只读留 CLI：inspect/tree-check/host-check，改 `open_existing_readonly`，证明零写。
- 关键决定：宿主采集仓库观察、宿主拥有 CAS 根、CLI 新增 `--descriptor` 并拒绝
  `--db/--company/--as`（**BREAKING**）；路由按状态转换分组，不做多类型联合请求体。
- 出口：删除 `cli_write_guard.rs` 的 `repository_commands.rs` 例外，G-1g 只剩 `smoke.rs`。

归档 s1 后，`[G-1f]` 的 tasks 路径已从 `openspec/changes/s1-zero-agent-workbench` 改到
`openspec/changes/archive/2026-12-07-s1-zero-agent-workbench`；`verify --stage P0` 已复绿。
`openspec validate --all --strict` 现为 34 passed（26 spec + 8 change/spec 条目）。

### 2026-12-07 追加：repository 全族宿主化并归档

`repository-host-writes` 已归档（25/25）。最后一个 G-1g 写例外消失：

- 17 个操作全走 `POST /api/v1/repository-commands`：register/revoke、enqueue/claim、
  inspect/tree-check/host-check、record-verification/record-acceptance/redeem/update-ref/
  accept/consume、rebuild/retire-unbound、record-plan/enqueue-plan。
- 检查命令也会落不可变检查行，所以没有“只读留 CLI”这一档；全部由宿主执行。
- 宿主采集 `RepositoryObservation`，宿主拥有 CAS；CLI 新增 `--descriptor`，
  拒绝 `--db/--company/--as`，只解析参数并打印 `{output}`。
- 单条命令端点 + `operation` 分派，避免 17 条路由与 `oneOf`（`workbench-dto` 不支持联合）。
- G-1g 例外只剩 `smoke.rs`；`repository_commands.rs` 不再出现 `SqliteStore::open`。

读数：全量 workspace 串行测试通过；`bod-app --lib` 1850 passed / 2 ignored；
`repository_cli` 36 passed、`git_commit_source_cli` 5 passed；`xtask` 96 passed；
clippy 干净；`verify --stage P0` 全 PASS（G-1c 131 组件、G-1g 1 文件）；
`openspec validate --all --strict` 33 passed；`migration-check` 63/125；
`reach --check` 一致（基础线已重写）；前端 typecheck 与 node --test 通过。
`openspec/specs/` 现为 **26 capability / 154 需求 / 245 场景**。改动仍未 commit。

### 2026-12-07 追加：`delivery-evidence-sources` 开工（观察内容语义）

按 v16 归档报告 §40.3 的第一刀落地「渠道 ≠ 内容」：

- 迁移 `065_delivery_observation_semantics.sql`：按 `observation_id` 一对一的内容语义侧表，
  追加式 trigger；不改 `delivery_observations` 主表（`ALTER TABLE` 在重放迁移下不幂等）。
- `ContentKind` 四值（execution-report / test-result / customer-environment-observation /
  customer-signoff）；`RecordObservationCommand` 可选字段并进载荷指纹；缺省不写行，读侧
  为 `unclassified`，绝不从 `source_kind` 推断。
- `ObservationRow` / `EvidenceStamp` 增加 `content_kind`；受限证据连内容语义一起裁掉。
- CLI `bod tracking observe --content-kind`；OpenAPI / 生成 DTO 同步（132 组件）。
- 前端 `evidence.ts` 显示「来源 / 内容」两列；缺省写未分类，受限时不泄露内容。

读数：`bod-app --lib` 1852 passed / 2 ignored；`delivery_tracking_cli` 80 passed；
前端 167 passed；`xtask` 96；clippy、fmt、`verify --stage P0`、`reach --check`、
`openspec validate --strict` 干净；`migration-check` 64 / 126。
**未做**：客户签收回执（066）、附件、委任/epoch、影响预览、保留期/副本/到期复核；
Change 未归档，未 commit。

### 2026-12-07 追加：`delivery-evidence-sources` 归档

v16 归档报告 §40.3 的两项事实源已落地并归档（15/15）：

- 观察内容语义：迁移 065 侧表 + `ContentKind` 四值；缺省 unclassified，不从渠道推断；
  `EvidenceStamp` 并列渠道/内容；受限证据连内容一起裁掉；CLI `--content-kind`；前端两列显示。
- 客户签收：迁移 066 `delivery_acceptance_receipts`，追加式、按 `(company_id, idempotency_key)`
  幂等；`POST /api/v1/delivery-acceptance-receipts` 与 `bod tracking accept`；
  绑定跟踪项/目标/制品修订/摘要/签署人；不写内部接受、不单独改变覆盖；详情按目标列出。
- 与 `resume-scope-and-delivery` 3.1 的边界：本 Change 只给既有观察补内容语义，
  不建观察器/移交，也不新增第二套观察模型。

读数：`bod-app --lib` 1855 passed / 2 ignored；`delivery_tracking_cli` 81 passed；
前端 168 passed；`xtask` 96；clippy、fmt、`verify --stage P0`、`reach --check`、
`openspec validate --strict` 干净；`migration-check` 65 脚本 / 127 表。
`openspec/specs/` 现为 **27 capability / 159 需求 / 256 场景**。
**未做**：附件、委任/epoch、影响预览、保留期/副本/到期复核；未 commit。

### 2026-12-07 追加：`delivery-attachments` 归档

v16 归档报告 §43.3 第 4 项「附件引用登记」已补事实源并归档（10/10）：

- 迁移 067 `material_attachments`：材料一对一展示元数据 + 幂等键；UPDATE/DELETE 由 trigger 拒绝。
- `POST /api/v1/delivery-attachments`：宿主先 `CasStore::stage` 得到摘要/字节数，再在同一事务登记
  `materials` / `material_references` / 附件元数据 / 审计；CAS 未装配或失败 503，业务零写入；
  8 MiB 上限，超限 413；同键异载荷 409；同材料换键登记 409 指回原键。
- `bod tracking attach`：读本地文件、十六进制载荷、经宿主登记。
- 交付物详情按目标返回 `attachments`；空数组就是没有附件，不拿观察或外发替代。
- 前端详情显示附件元数据；不提供下载按钮（本仓无下载端点）。

读数：`bod-app --lib` 1857 passed / 2 ignored；`delivery_tracking_cli` 82；前端 169；`xtask` 96；
`openapi_contract` 11；clippy/fmt/verify/reach/migration-check（66 脚本 / 128 表）/openspec strict 干净。
`openspec/specs/` 现为 **28 capability / 162 需求 / 263 场景**；OpenAPI **138 组件**。

**未做 / 非目标**：场景包真实标识与版本、附件下载/预览、保留期/副本/到期复核；
无 CAS 未装配的 HTTP 用例（只有代码路径与 CLI 正例）；未 commit。

### 2026-12-07 追加：`delegation-authority-binding` 归档

v16 1.11① 的委任侧缺口已补并归档（5/5）：

- 迁移 068 `observation_delegation_authority`：每份委任登记时的 `project:<id>` 作用域与
  `authority_epoch` 快照；既有委任回填（无头指针记 0）；UPDATE/DELETE 由 trigger 拒绝。
- 登记委任时读 `management_scope_heads`；观察闸门在「当前 epoch > 登记 epoch」时拒绝
  `DELEGATION_AUTHORITY_EPOCH_CHANGED`，不写观察、不建委任关联、不消耗预算。
- 无管理头指针不误伤；历史观察与委任原行保留。

读数：`bod-app --lib` 1858 passed / 2 ignored；`delivery_tracking_cli` 82；clippy/fmt 干净；
`migration-check` 67 脚本 / 129 表；`openspec validate --strict` 35 passed。
`openspec/specs/` 现为 **28 capability / 163 需求 / 265 场景**。

**未做**：管理任命的 served 入口、移动决策提交携带/比较 epoch、跨主体转交、影响预览、
保留期/副本/到期复核；未 commit。

### 2026-12-07 追加：`p3-change-collaboration` 归档

P3 30/30 已归档（`archive/2026-12-07-p3-change-collaboration`），四份 delta 同步：
`openspec-integration` 5 需求、`impact-analysis` 5、`multi-agent-workspace` 5、
`collaboration-planning` 6；共 21 需求 / 21 场景。

支持等级不变：G-7（多 Agent 并行合并）仍 planned，P3 段 0 Supported；
真实多 Agent 并发、跨语言与团队使用仍缺证据。归档只冻结规格与任务事实，不升格。
`openspec/specs/` 现为 **32 capability / 184 需求 / 286 场景**。
**未 commit**。

### 2026-12-07 追加：`impact-preview-projection` 归档

PM02 影响预览先做只读候选面（5/5）：

- `GET /api/v1/workbench/impact-previews?project_id=&work_package_revision=`
  按工作包修订（同 issue 的其他修订）→ 交付跟踪项 → 目标列出候选影响面；
  没有依赖边时固定写「范围可能不完整」，成本依据固定 `unknown`。
- 项目成员才可见；非成员与项目不存在同答 404；不写库、不派发。
- CLI `bod impact preview` 只连宿主读取，不打开可写库。

读数：`bod-app --lib` 1861 passed / 2 ignored；`delivery_tracking_cli` 83；前端 169；
`openapi_contract` 11；OpenAPI 140 组件；clippy/fmt 干净；`openspec validate --strict` 39。
`openspec/specs/` 现为 **33 capability / 186 需求 / 289 场景**。

**未做**：依赖边登记与按边扩散、新旧修订差异展示、成本估算、交办页 UI 接线；
支持矩阵仍 0 Supported；未 commit。

### 2026-12-07 追加：`impact-edge-registry` 归档

PM02 显式依赖边与按边扩散已归档（6/6）：

- 迁移 069 `impact_dependency_edges`：方向固定 `from` 依赖 `to`；追加式；
  同 `(company, project, from, to, kind)` 幂等；推测边不落库。
- `POST /api/v1/impact-edges` + `bod impact edge`：项目成员才可写。
- 预览有边时调用 `impact_revalidation::assess` 反向扩散，输出 `changed/certain/possible`
  与 `via`；扩散到没有目标关联的修订进未知项，不省略。
- 无边时保留原候选面与「范围可能不完整」文案。

读数：`bod-app --lib` 1863 passed / 2 ignored；`delivery_tracking_cli` 83；前端 169；
`openapi_contract` 11；OpenAPI 143 组件；`migration-check` 68 脚本 / 130 表；
clippy/fmt 干净；`openspec validate --strict` 39。
`openspec/specs/` 现为 **33 capability / 188 需求 / 293 场景**。

**未做**：推测边落库、新旧修订差异展示、成本估算、交办页 UI 接线、撤边事件；
支持矩阵仍 0 Supported；未 commit。

### 2026-12-07 追加：`impact-preview-ui` 归档

交办页只读影响预览已归档（3/3）：

- `screen31` 增加 `impactPreviewPath` / `describeImpactPreview`；项目与修订做 URL 编码。
- 交办页新增「影响预览（只读）」卡：候选目标、状态、成本依据、全部未知项。
- 候选为空写「没有列出任何目标；这不等于没有影响」；明确写「本切片没有差异事实源」。
- 预览失败只显示错误，不消费幂等键、不提交写入。

读数：前端 typecheck 0；`node --test` **170 passed**；`vite build` 0；
`openspec validate --strict` 39；`openspec/specs/` **33 capability / 189 需求 / 295 场景**。
**未做**：新旧修订内容差异、成本估算、推测边落库、依赖边 UI 编辑；未 commit。

### 2026-12-07 追加：`impact-revision-diff` 归档

影响预览新增新旧修订**标识**差异（3/3）：

- `compare_to` 可选；返回旧/新 `spec_revision` 与 `acceptance_revision`、是否变化、
  以及「只比较修订标识，不比较内容」。
- 当前或对比修订不存在时返回不可比较原因，不用当前值冒充旧值。
- CLI `--compare-to`；交办页「对比旧修订」输入；纯逻辑与构建用例通过。

读数：前端 **170 passed**；`vite build` 0；OpenAPI **144 组件**；
`openspec/specs/` **33 capability / 190 需求 / 297 场景**。
**未做**：内容级差异、成本估算、推测边落库、保留期/副本/到期复核；未 commit。

### 2026-12-07 追加：`material-exported-copies` 归档

材料处置的已导出副本事实源已补并归档（4/4）：

- 迁移 070 `material_exported_copies`：去向/客户/导出时间/可选保留期；身份幂等；
  追加式 trigger。副本离开本系统，登记不声称已删除。
- `POST /api/v1/privacy/materials/{id}/exported-copies`：内部项目成员登记。
- 材料处置预览：没有登记仍不明；全部有保留期给 `PendingWindow` 最早时刻；
  否则 `Uncontrolled` 并给数量。

读数：OpenAPI **146 组件**；`openspec/specs/` **33 capability / 191 需求 / 300 场景**；
`migration-check` 69 脚本 / 131 表；`bod-app --lib` **1865 passed / 2 ignored**。
**未做**：备份保留期登记、到期自动复核、实际删除外部副本；未 commit。

### 2026-12-07 追加：`retention-review` 归档

到期复核只读清单已归档（3/3）：

- `GET /api/v1/privacy/retention-review` + `bod retention review`。
- 按项目成员列出保留期已到的材料与已导出副本；非成员看不到项目内到期项。
- 不删除、不写复核回执；备份保留期没有事实源时进未知项。
- 读取即复核：保留期到点后下一次查询就出现。

读数：OpenAPI **149 组件**；`openspec/specs/` **33 capability / 192 需求 / 302 场景**；
CLI 未新增写路径；`material_disposal` 用例含到期复核。
**未做**：备份保留期登记、自动删除、定时调度器；未 commit。

### 2026-12-07 追加：`backup-retention` 归档

备份保留期事实源已补并归档（4/4）：

- 迁移 071 `backup_retention`：每份已核验备份一条保留期；只写一次，同值重放，
  不同值 409 拒绝改期；备份本身不改写。
- `POST /api/v1/privacy/backups/{id}/retention`：公司范围 `ManageScope` 才能登记。
- 材料处置预览读取备份保留期；到期复核新增 `due_backups`；未登记保留期的备份进未知项。

读数：OpenAPI **152 组件**；`openspec/specs/` **33 capability / 193 需求 / 305 场景**；
`migration-check` 70 脚本 / 132 表；`bod-app --lib` **1867 passed / 2 ignored**。
**未做**：改期流程、自动删除、定时调度器、推测边落库；未 commit。

### 2026-12-08 追加：`retention-sweep` 归档

到期材料确认删除已归档（3/3）：

- `bod retention sweep` 默认 dry-run，只列计划；`--apply` 才执行。
- 逐项读处置预览，有阻断就跳过；删除仍走既有 `delete-material` 门禁。
- 台账主键 `auto-<material>-<retain_until>` 稳定，重复运行不追加第二条。
- 到期副本与备份不能按材料删除，输出明确未处理；不新增后台定时器。

读数：`delivery_tracking_cli` **84 passed**（含 dry-run / apply 用例）；
`openspec/specs/` **33 capability / 194 需求 / 307 场景**。
**未做**：后台常驻调度器、自动批准、删除外部副本/备份；未 commit。

### 2026-12-08 追加：`retention-sweep-confirm` 归档

到期清理计划摘要门禁已归档（3/3）：

- dry-run 输出 `plan_digest`（材料/项目/保留期稳定排序摘要）。
- `--apply` 必须 `--confirm <plan_digest>`；缺摘要、错摘要、确认后计划变化一律拒绝删除。
- 摘要只覆盖材料删除计划；每项仍先读处置预览并走 delete-material 门禁。
- 用例覆盖 dry-run、缺摘要、错摘要、正确删除。

读数：`delivery_tracking_cli` **84 passed**；`openspec/specs/` **33 capability / 195 需求 / 309 场景**。
**未做**：后台常驻调度器、自动批准、删除副本/备份；未 commit。

### 2026-12-08 追加：`retention-sweep-record` 归档

到期清理运行记录已归档（3/3）：

- `--record <path>` 追加 JSONL：时间、计划摘要、是否执行、删除/跳过计数、逐项结果。
- dry-run 与 apply 各一行；记录写失败只警告，不把已删除说成失败。
- 记录不替代业务台账与审计；删除仍由 disposal 台账证明。

读数：`delivery_tracking_cli` **84 passed**；`openspec/specs/` **33 capability / 196 需求 / 311 场景**。
**未做**：常驻调度器、自动重试、远端日志聚合；未 commit。

### 2026-12-08 追加：`retention-sweep-runs` 归档

运行记录查询与异常告警已归档（3/3）：

- `bod retention runs --record <path>`：读取本地 JSONL，列出最近运行。
- 坏行、缺 64 位摘要、`applied=true` 且 `skipped>0` 记为异常。
- `--fail-on-anomaly` 有异常即非零退出，便于 cron 告警；默认只报告。
- 不连宿主、不写库、不改记录。

读数：`delivery_tracking_cli` **85 passed**；`openspec/specs/` **33 capability / 197 需求 / 313 场景**。
**未做**：常驻调度器、自动重试、远端日志聚合；未 commit。

### 2026-12-08 追加：`retention-sweep-rotate` 归档

运行记录轮转已归档（3/3）：

- `bod retention rotate --record <path> --keep N`：最近 N 行保留，旧行写 `<path>.1`。
- 已有 `.1` 拒绝覆盖；写临时文件后改名，避免半截记录。
- 不连宿主、不写库。

读数：`delivery_tracking_cli` **86 passed**；`openspec/specs/` **33 capability / 198 需求 / 315 场景**。
**未做**：压缩、远端归档、自动清理旧归档；未 commit。

### 2026-12-08 追加：P2 交接证据改为执行者无关口径（B）

背景：平台是用户提需求/审批、Agent 自动完成；旧 P2 4.4/5.2 把“人工耗时/手工交接”写成
必须人类实现，与产品定位冲突。

决策：
- 接管耗时 = 旧执行者最后一次有效动作 → 新执行者第一次正确有效动作；执行者可为 Agent。
- 人类只做需求、审批与验收；操作者介入单独计数，不混入接管耗时。
- 5.2 基线改为“裸交接 vs bod 交接”，同任务类型/难度、同模型或运行时、交替顺序，
  每臂至少 3 个样本；不预设提升比例。
- `HumanTime`/`--human-minutes`/`handoff drill --arm manual` 保留为历史名称；新报告读作
  接管耗时 / 裸交接。`--drill` 仍只认动作发生时的时间戳。

未做：合格对照样本、负责人切换真实演练；4.4/5.2 仍未勾选，出口结论仍 blocked。

### 2026-12-08 追加：双 Agent 交接试点（非证据）

opencode（eson）→ hermes（jinfeng）各做一次：
- 裸交接：14s / 0 中断 / 0 重复 / 1.13 min；
- bod 交接：72s / 0 中断 / 0 重复 / 3.1 min。

记录在 `/tmp/bod-p2-agent-bod-2026-12-08`，未入库。两任务难度不同且各 1 样本，
只证明流程可跑通，不满足 5.2 的 3 样本匹配要求，不改出口结论。

### 2026-12-08 追加：P2 3+3 试点（未验收）

opencode→hermes，同一任务、交替顺序、每臂 3 样本：
- 裸交接：102/60/64s，均值 75.3s；总用时 3.6/2.8/1.9 min；
- bod 交接：58/68/70s，均值 65.3s；总用时 2.85/3.4/2.67 min；
- 测试全部通过（14—16 passed）。

发现：
- `manual-minutes` 记的是总用时，不是独立上下文重建；
- 原始 drill 可被接手方追加记录：bod-3 作废，bod-3b 改用只读副本；
- bare-1 交接后有一次 fmt 清理。

结论：5.2 仍未勾选，4.4 仍缺负责人切换，出口仍 blocked。
报告：`docs/reports/p2-agent-handoff-benchmark.md`。

### 2026-12-08 追加：只读交接导出与上下文调用

- `bod handoff drill export --root <d> --out <dir>`：生成只读 `handoff.md` + `handoff.sha256`；
  原始 `drill.timeline` 不被接手方改写。单测验证源时间线不变、非空目录拒绝覆盖。
- `bod handoff drill arm --context-calls <n>`：记录上下文工具调用数；报告增加该列。
- 只读导出后 bod 臂重跑 3 次：接管 98/79/88s，调用 45/35/53，测试 13/14/16 passed；
  均值 88.3s / 44.3 calls，未优于裸交接（75.3s / 30.7）。
- 5.2 仍未勾选：样本 3 个且两臂未严格交替；4.4 仍缺负责人切换。

### 2026-12-08 追加：P2 5.2 严格交替 3+3 完成

顺序：裸 → bod → 裸 → bod → 裸 → bod，同一任务、同一 hermes 模型；bod 材料用只读导出。

- 裸交接：66.0/61.3/51.4s，均值 59.6s；上下文调用 31.3；总用时 2.80 min。
- bod 交接：66.1/63.9/90.4s，均值 73.5s；调用 30.3；总用时 3.26 min。
- 两臂 0 中断、0 重复，测试全部通过。

结论：bod 这组没有更快，不写提升比例。5.2 **已勾选**；4.4 仍缺负责人切换，
5.3 不勾选，出口仍 blocked。


### 2026-12-08 追加：P2 负责人切换产品入口

- 新增 `bod management appoint/revoke/status`，经宿主 `/api/v1/management-appointments`。
- 本机真实宿主实跑：A(epoch 1) → 撤任 → B(epoch 3)；旧票 `StaleAppointment`。
- 新增迁移外无表变化；OpenAPI 组件 152 → 156。
- 4.4 仍未勾选：缺双运行配置切换与同一真实项目的员工任务；5.3 仍 blocked。

### 2026-12-08 追加：负责人切换真实项目样本

- 新增 `crates/bod-app/tests/p2_manager_switch_sample.rs`（真实 SQLite 文件）。
- 两条员工 Issue：运行中 run-1 + 已接受 art-done@rev-accepted。
- A(epoch 1) → 撤任 → B(epoch 3)；旧票 `StaleAppointment`；员工 `Continue`、已接受 `Preserve`。
- 真实 Python/Node 子进程切换前后均 Running；4.4 已勾选。
- G-28/G-38—G-42 已登记 implemented；5.3 已勾选，P2 任务 25/25、出口 ready。
- P2 已于 2026-12-08 归档；4 份 delta 同步 `openspec/specs/`（4 capability / 24 需求 / 25 场景）。
- P4 5.2/5.3 已取得本机真实样本：danmaku@4164977 构建/测试（85 passed），制品
  `d4dfc3c7…0f4edec3`；三类基线见 `docs/reports/p4-baselines.md`。
- G-24/G-32/G-33/G-35 已登记；P4 出口 ready，仍不升 Supported。
- P4 已于 2026-12-08 归档；4 份 delta 同步 `openspec/specs/`（4 capability / 24 需求 / 24 场景）。
- P5 5.2 已取得本机多主体 AZ01—AZ06 样本（本地文件连接器计数 0/1）；P5 任务 28/28，
  G-13/G-21/G-22/G-25 已登记，出口 ready；仍不升 Supported。
- P5 已于 2026-12-08 归档；4 份 delta 同步 `openspec/specs/`（4 capability / 22 需求 / 22 场景）。
- 支持矩阵仍 0 Supported。
