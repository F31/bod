# Proposal: 切片 1 零 Agent 工作台（宿主写面 + 桌面三入口）

## Why

产品与架构已改为 **v1.5.3**（2026-11-29）。切片 1 的冻结基线是 C/T/MP/LR 核心交付契约：
先登记零 Agent 交付（导入、逐目标验收、一种获准通道分发、回执、单目标更正），再接入一个执行端。
配套《bod 客户端设计》切片 1 · v0.3 把用户入口定为 **交办 / 待我决定 / 交付物**，并要求所有端复用同一宿主 API。

现行实现已经具备这条路径的**内核**，入口仍停在 CLI 与只读 HTTP：

- CLI：`bod tracking import` / `import-git` / `link` / `observe` / `draft` / `send` / `upload` / `correct` / `evidence`；
  本地目录渠道 `bod channel register` + `bod tracking upload`（`resume-scope-and-delivery` 2.1–2.3）。
- HTTP：`GET /api/v1/delivery-tracking/{id}` 与 `GET /api/v1/projects/{id}/resume` 为 `served`；
  五条交付 `POST` 为 `planned`，回 501。
- 工作台：`apps/workbench` 只渲染连接状态；ADR-0002 零框架，ADR-0009-B 规定写入不经 HTTP。
- `project_members` 无生产写入者，ADR-0010 把「写命令判成员资格」收窄为 Non-Goal。

桌面 WebView 要提交草稿与发送，0009 的切换条件已经成立。继续按 B 实现，切片 1 的屏幕没有生产调用者。

本 Change 把权威入口改到宿主 API，并在契约 `served` 之后做出桌面三个一级入口。不考虑对 ADR-0009-B
与零框架工作台的向前兼容。

## What Changes

前置决策（本 Change 开工前签署，草案见 `adr/`）：

- **ADR-0011** 取代 0009：控制面是唯一业务写者；写锁 + running epoch 与写路由同一提交。
- **ADR-0012** 取代 0002：工作台采用 Vue 3；屏幕排在写路由 `served` 之后。
- **ADR-0013** 修订 0001 撤销条件：切片 1 仍用同步 HTTP，不引入 Tokio/Axum。

实施范围：

1. **治理**：`AGENTS.md` 与 `openspec/config.yaml` 的现行规格改为 v1.5.3；当前切片改为切片 1；
   删除「0002 未撤销前不得引入 Vue」「0009-B 写入只走 CLI」；保留「0001+0013 未撤销前不得引入 Tokio/Axum」。
2. **宿主单实例**：Company 库的写锁与 running epoch；第二次写宿主启动失败；僵死可接管。
3. **成员与发布操作人的生产写入**：回访 ADR-0010 第一节，写路径按 `authorization::access_record` 判定成员资格；
   `send` 继续要求 `Release`，名单空则 fail-closed。
4. **交付写路由 `served`**：imports / links / observations / drafts / send 复用现有 `delivery_*` 函数；
   删 501；重生成 `verification/openapi.json`。生产装配 `TrackingRead` 与写端口，已认证主体不再因未装配而 401。
5. **列表读**：交办队列、待我决定、交付物三条授权过滤列表；`total` 等于可见条数；不可见与不存在同答。
6. **CLI**：交付写入改为调用本机宿主；缺宿主拒绝写。查询可只读挂载。
7. **桌面 Vue 工作台**：屏幕 3.1–3.4（交办表单与确认、待决与决定、目标详情与分发、更正时间线）。
   原生桥接按 ADR-0012 白名单。切换项目时重新装配上下文。

复用：`coverage_receipt::judge_coverage`、`authorization::access_record`、已有文件上传渠道与 Git 来源、
P8 幂等/关联/草稿/双时点发送。覆盖结论仍读时计算，不入库。

## 非目标

- 引入 Tokio / Axum / `async fn` 业务 handler（ADR-0013）。
- 可安装移动 App、插件领任务、IM 通道（客户端设计 §6；移动与插件为切片 1 后续 Change）。
- 执行端连接页 3.5 与 H-T1（零 Agent 桌面路径通过后再立 Change）。
- 场景包启用与 K01–K03（界面可展示不可用原因；启用留在后续管理区）。
- V05 证据包导出、V06 策略校准（架构切片 3、4）。
- 部署通道的环境生效（MP-T6）；本 Change 的「一种获准通道」是已有本地目录上传。
- 双局域网、独立接入点、NET05 容量。
- 第三方只读凭据模型（ADR-0010 第二节仍有效）。
- 将 G-7、多 Agent、跨语言、强隔离升为 Supported。
- 归档或收口 P2–P7 未完成的人工/真机/容量项。
- 升支持矩阵 Supported；本 Change 出口最多把相关行标 Unverified 并附 HTTP/UI 证据。

## Capabilities

### New Capabilities

- `host-singleton`：同一 Company 库仅一个写宿主；写锁、running epoch、双开拒绝、僵死接管。
- `workbench-client`：交办 / 待我决定 / 交付物的授权列表与桌面屏幕契约；客户端只调宿主 API。

### Modified Capabilities

- `delivery-tracking`：写路由转为生产入口；补授权过滤列表；写路径判定成员资格（收回 ADR-0010 第一节对该 Change 的 Non-Goal，仅限经宿主 API 的写入）。
- `delivery-draft`：草稿保存与发送的 HTTP 入口与 CLI 同源；T04 双时点仍在受理与外调前各查一次。

不改写 `coverage-receipt` 的判定需求。`identity-access` 仅被写路径调用，本 Change 不改其 requirement 文本，除非实施时发现缺口再单列 MODIFIED。

## Impact

- 代码：`crates/bod-app` 宿主锁、成员写入、`delivery_api` 写 handler 与列表投影；
  `crates/bod` CLI 改宿主客户端；`apps/workbench` 改为 Vue 3。
- 数据：锁与 epoch 的持久位置（文件或表，由 design 定）；成员/发布操作人的生产行；
  不新建第二业务库。迁移须在真实旧库上可重放。
- 契约：五条 `POST` 去 501；新增列表 GET。路径归属仍遵守「静态路径优先于参数路由」。
- 验证：V01（两客户独立结论、甲更正乙保持）、T04（双时点失效零外发）、T05（单目标更正）、
  C03（执行完成 / 测试通过 / 现场未生效分列）。门禁绑定保持 planned，至出口报告再评。
- 依赖：P8 跟踪与草稿、P10 分发意图、`resume-scope-and-delivery` 2.1–2.2 的 Git 来源与文件渠道、
  ADR-0004/0007。ADR-0011/0012/0013 签署后才能改 `config.yaml` 与写路由状态。
- 兼容：不考虑 ADR-0009-B 与原生 DOM 工作台的向前兼容。同步 HTTP、单写事务、覆盖判定单入口保持。

## 出口证据

本 Change 完成的判据是**桌面经宿主 API 跑通零 Agent 主路径**，附构建版本、夹具、预期与实际结果、
外部副作用计数：

1. 第二次写宿主启动被拒；epoch 在接管后前进。
2. 非成员写入被拒；发布操作人名单为空时 `send` 被拒且 outbox 为零。
3. 两客户夹具：导入已有制品 → 逐目标判定 → 经已登记文件渠道分发 → 回执 → 甲更正、乙结论与历史保留。
4. 入队后撤权或证据失效时，外调前重验阻断，外部副作用为零。
5. 桌面三个入口可完成上述路径中负责人侧的提交与查看；CLI 走同一宿主，结论一致。
6. `verification/openapi.json` 与路由表一致；planned 写操作剩余为零（本 Change 范围内）。

工件完成、schema 入库、设计数量不算出口。支持矩阵不因本 Change 出现 Supported 行。

## 切片 1 后续（本 Change 之外）

| 后续 Change | 范围 |
|---|---|
| 执行端接入 | 屏幕 3.5、H-T1、插件领任务 |
| 移动受理 | Tauri 2 + Vue 可安装 App，PM-T1/PM-T4/PM-T2/MP-T5 |
| 在线协作 | 架构切片 2：主动移交、组织代次、局部重验 |

P3 归档是规格账本动作，可与本 Change 并行，不作为本 Change 依赖。
