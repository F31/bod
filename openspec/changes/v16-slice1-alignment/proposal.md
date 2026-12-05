# Proposal: V1.6.1 切片 1 对齐（隐私处置、待决语义与移动 Web）

## Why

三份权威文档于 2026-12-02 升级：《bod 客户端设计》切片 1 · v0.6、《bod 智能体协作与可验证交付技术架构规格》v1.6.1、《智能体协作与可验证交付规范》v1.6.1。`s1-zero-agent-workbench` 在此之前按旧口径闭环（43/43 勾选、6 条出口 met），其证据只覆盖「桌面 Tauri 三屏 + 零 Agent 主路径」。逐项核对代码后确认，下列差距是升级文档带来的**新增要求**，不是既有实现的回归：

- 切片 1 明列 PRIV-T1/T2 与 V16-T1/T4/T5。当前代码没有随版本发布的用途清单、产品统计默认关闭与关闭即清队列、诊断载荷预览，也没有「移除本目标引用 / 撤销访问 / 删除源材料」三分开的处置与处置回执。能力矩阵仍是 `0 Supported / 6 Unverified`（`docs/spec-notes/p0-support-matrix.md` §17）。
- 待决页只有列表与详情骨架，缺「动词首行卡片 + 为什么需要我 + 四类宿主处置 + 五节点时间线」；缺节点没有「待确认」语义。
- 交办页的场景包元数据与附件引用未真实登记（`references: []`），没有 PM02 变更影响预览；范围不明时没有如实提示。
- 目标详情没有目标修订上下文栏，也没有按「执行端报告 / 测试结果 / 客户环境观测 / 客户签收」标注证据来源——DTO 已有 `EvidenceStamp.source` 但前端没有读取。
- 移动验收口径改为**响应式移动 Web**（拉模式队列、限域链接、回前台先同步），当前只有桌面 Tauri，没有移动 Web 入口与实机留证。
- v1.6.1 新增 `decision_ref` / `mandate_ref` / `session_ref` / `source_event_id` / `milestone`、一次性授权的预留—释放—对账、受控学习最小实现。字段与语义尚未落地；除已有邻近语义（`authority_epoch`、`expires_at`、`milestone`）外，按声明启用，不提前宣称。

本 Change 把这些差距拆成可独立验收的任务与判据。它**只登记规格与实施计划**，不把任何能力升格为 `Supported`。

## What Changes

### 0. 规格账本前置（开工前签署）

- 修订 `openspec/config.yaml`：权威规格从 v1.5.3 改为 v1.6.1 两份规格，客户端设计从 v0.3 改为切片 1 · v0.6；仅调整版本指针与当前切片说明，不改十二原则、切片放行顺序或 ADR 效力。按 config.yaml「与全局架构规范冲突时先提出修订，不在单个 Change 中静默改变阶段约束」执行。
- 不归档 `s1-zero-agent-workbench`：它的六条出口仍是其自身事实；本 Change 的全部任务初始为 `planned`，直到真实证据出现才勾选。

### 1. P0 — 切片 1 已承诺、代码未见（优先）

- **1.1 隐私与材料处置**：随版本发布用途清单九列（组件、触发条件、读取来源、字段、目的地、默认值、关闭入口、保留期限、验证方法）；产品统计默认关闭、关闭即停新事件并清待发队列，与业务 Outbox 分开标记；诊断上传前预览载荷；「移除本目标引用 / 撤销访问 / 删除源材料」三分开，确认前预览对其他目标、缓存、索引、备份和已导出副本的影响，完成后给出如实处置回执；恢复流程先重放撤销与删除记录再开放读取。落 PRIV-T1 / PRIV-T2。
- **1.2 命名出口用例**：把现有语义片段固化为按编号可查的出口用例——V16-T1（手机答复窗口开放并发修订 → 旧问题绑定、差异提示、发布动作零）、V16-T4（执行完成 / CI 通过 / 客户现场旧版三事实独立）、V16-T5（零 Agent 移动 Web 补证签署后更正一个目标，仅受影响目标待重验）。反证必须入账，不能只补正向用例。
- **1.3 移动 Web 基线**：同一 Vue 组件在响应式移动 Web 提供交办、待决、交付物三入口；限域链接路由；拉模式队列（用户主动打开或恢复前台先同步，无后台推送承诺）；草稿不自动批准；旧修订与撤权提交由宿主拒绝。PM-T1 / PM-T4 实机浏览器留证，不破坏桌面三屏。

### 2. P1 — 切片 1 交互语义层（客户端）

- **2.1 待决卡办理语义**：动词首行、展开式「为什么需要我」、自动决定 / 自动补证 / 人工裁定 / 待决对账四象限可区分；五节点时间线（问题已登记 → 答复已裁定 → 已送达 → 执行已接续 → 结果已核验）逐节点带时间、来源与证明范围，缺节点显示待确认而非成功。
- **2.2 交办 PM02 与材料登记**：场景包真实标识 / 版本 / 适用范围与不可选原因；影响预览列出受影响目标、待重验项、成本依据与未知项，范围不明时如实提示；附件上传完成后登记引用，失败项单独重试；替换写死的 `references: []`。
- **2.3 目标详情证据与上下文**：目标修订上下文栏；四类证据来源标注（执行端报告 / 测试结果 / 客户环境观测 / 客户签收）实际读取 `EvidenceStamp.source`；验收、分发与未知异常分区按 §3.3 显示，现场未生效时不得出现客户已使用的验收回执。

### 3. P2 — v1.6.1 新增能力（按声明启用，本 Change 只登记前置与判据）

- **3.1 待决/接续字段与一次性授权**：`decision_ref` / `mandate_ref` / `session_ref` / `source_event_id` / `milestone` 与有效期、使用次数、预算、authority_epoch 成套校验；预留—释放—对账；换接收方重新判定（已有 SB06 语义可复用）。在声明启用前不实现、不宣称。
- **3.2 受控学习最小实现**：`decision_ref` 关联建议、最终选择与后续更正；生成时证据版本快照；影子建议或有界试点；回退条件与批准人。切片 4 启用，V16-T8 留证。
- **3.3 执行端画像四列表**：声明 / 实测 / 当前会话能力 / 当前授权，过期观察回未知，实测失败阻断依赖派发。切片 3 启用，H-T1 / V16-T7 留证。

## Capabilities

### New Capabilities

- `data-purpose-and-privacy`：用途清单九列、产品统计默认关闭与关停清队列、诊断载荷预览、统计与业务 Outbox 标记分离。
- `material-disposal`：移除引用 / 撤销访问 / 删除源材料三分开、影响预览、处置回执、恢复先重放撤销记录。
- `mobile-web-workbench`：响应式移动 Web 三入口、限域链接、拉模式队列、回前台同步与旧修订拒绝。
- `decision-continuity`：待决四处置与五节点时间线、缺节点 Unknown、按权限裁剪的「为什么需要我」。
- `one-shot-authorization`：一次性授权的范围、有效期、次数、预算、预留—释放—对账与换接收方重判。

### Modified Capabilities

无。`openspec/specs/` 现行 18 个 capability 均不含上述语义；本 Change 全部以 ADDED 新增。v1.6.1 的续接字段与受控学习只在 `decision-continuity` / `one-shot-authorization` 中登记可选扩展，不改写 P0/P1/P2 既有规格；待后续切片真正启用且证据齐备时再以独立 Change 归档。

## Impact

- 代码：`crates/bod-app`（用途清单、统计开关、材料处置命令与回执、一次性授权字段）、`crates/bod`（HTTP 路由与 DTO）、`apps/workbench`（设置页、目标详情、待决卡、移动响应式路由）、`xtask`（新命名用例注册与出口证据）。
- 数据：新增用途登记、统计队列标记、材料处置记录与回执、待决/接续字段；沿用 `016_delivery_tracking.sql` 的「当前事实 vs 观察」口径，不把处置回执写成覆盖判定的观察。
- 契约：新增处置与设置相关 HTTP 面；`verification/openapi.json` 与 `apps/workbench/src/generated/api.ts` 同源重生成，`workbench-dto --check` 必须无漂移；路由 `responses` 不重复声明框架生成的 404。
- 验证：PRIV-T1 / PRIV-T2 / PRIV-T3（人工路径）/ PRIV-T4（人工路径）、PM-T1 / PM-T4、V16-T1 / V16-T4 / V16-T5；其余按声明启用。门禁绑定初始 `planned`。
- 兼容：桌面 Tauri 三屏与零 Agent 主路径不得回归；移动 Web 只在响应式断点新增，不改宿主 API 的授权裁决。版本状态为 `Target / Unverified`，不因设计稿写就标 `Locked`。

## 出口证据

每个任务勾选前必须附**实跑读数**；设计完成、schema 入库、测试文件存在均不算出口。

1. PRIV-T1：干净安装、产品统计关闭下完成导入 → 签署 → 退出 → 断网重连；发布包实际目的地逐项命中用途清单，统计发送与补发计数均为零。
2. PRIV-T2：甲乙共用制品，移除甲引用后恢复备份；甲失去预览 / 搜索 / 下载，乙仍可核验，恢复后撤销记录先于查询生效；处置回执逐项列出已清理 / 待到期 / 保留 / 无法控制。
3. V16-T1 / V16-T4 / V16-T5：三条按编号可查的测试与报告；反例（旧修订答复、三事实互不推导、仅受影响目标重验）有读数。
4. PM-T1 / PM-T4：实机浏览器与设备 / 版本记录，草稿零派发、重复提交同一受理、旧修订与撤权被拒；桌面三屏回归通过。
5. 五节点时间线在只读端显示「已答复，接续待确认」，缺节点显示待确认，不以宿主回执冒充执行接续。
6. 全量门禁：fmt、clippy `-D warnings`、`cargo test --workspace`、`verify --stage P0`、`self-test`、`migration-check`、`reach --check`、`bod verify-index`、`openspec validate --all --strict`、前端 typecheck / test / build、`workbench-dto --check`；真窗口 `window_smoke` 在本 Change 涉及桌面壳时重跑。
7. 能力矩阵仍为 `0 Supported / 6 Unverified`，除非独立评审依据本 Change 的证据逐项升格；代码合入不自动改变它。

## 非目标

- 不实现移动 App（Tauri 2 + Vue 可安装版）、后台推送、语音交办、长时间离线；切片 1 移动只做响应式 Web。
- 不实现执行端连接四列表的实际派发控制（3.3 只登记判据，切片 3 启用）、不接真实执行端与终端写入。
- 不实现受控学习的候选发布与跨租户推广（3.2 只登记判据，切片 4 启用）。
- 不实现 IM 通道、证据包导出、经营功能、现场采集与弱网容量指标（设计稿 §6 明确后置）。
- 不改十二原则、切片放行顺序、ADR-0001/0011/0012/0013 效力；不引入 Tokio / Axum 或第二业务库。
- 不归档 `s1-zero-agent-workbench`，不把它的出口读数改写为本 Change 的证据。

### 本切片实测断点（2026-12-05，五项逐条实测确认无产品路径）

以下五项在规格里是 MUST，缺的不是代码而是**产品事实源**：本仓只实现到内网子系统，
没有外发通道、发布包抓包、客户签收存储与附件登记链路。按 P8/P9 归档先例收窄记在此处，
不再在 `tasks.md` 里当作「待补的用例」反复推进。五项均有本轮实测证据
（`docs/reports/v16-slice1-alignment.md` §34）：

| # | 规格要求 | 实测断点 | 关闭条件 |
|---|---|---|---|
| 1 | 真实外发通道的「已送达」回执点亮（2.3 ③） | `outbox_status='confirmed'` 仅由真 `dispatch` 外调写出；而 `prepared+confirmed` 的意图不生成待决（`send_decision` 只对 `pending-review` / `reconciling` / `outbox=unknown` 生成），该格无产品入口可点亮 | 有真实渠道适配器后重新评估 |
| 2 | 发布包级统计／诊断外联目的地抓包（1.1 / 1.2 / 1.3） | 发行包无外联统计代码，「零发送」只由代码路径缺席支持，不是包级读数 | 发行包引入统计 SDK 且可抓包 |
| 3 | 客户验收回执存储与「客户签收」证据来源（2.6） | `ObservationKind` 仅 `deployment` / `rollback` / `manual-evidence` 三值；`parse_source_kind` 只认 `connector` / `manual` / `internal`；本仓无客户签收回执表 | 客户签收成为真实录入对象 |
| 4 | 场景包附件引用登记（2.5） | 无 `attachments` 表；宿主 `references` 只是草稿 `references_json` 的字符串列表，无「上传完成→登记引用」链路 | 引入附件上传与登记事实源 |
| 5 | 委任到期／`authority_epoch` 变更导致提交被拒（1.11 ①） | `admit_submit` 只走 `classify_access(access_record(...))`，**不读委任**；`authority_epoch` 推进在 P2 `manager_transfer`，未接 served 端点 | 提交判定接入委任与 epoch 校验 |

以上五项**不阻塞**本 Change 其余任务，也不因本 Change 归档而升格为 Supported。
第 2 项与 `Dependencies` 的「阻塞」条一致：PRIV-T1 本就依赖发行包可观测外联目的地。

## Dependencies

- 前置：`openspec/config.yaml` 版本指针修订签署；`s1-zero-agent-workbench` 已归档事实（交付写路由、三屏、target-facts 主路径）作为代码基线。
- 复用：`authorization::access_record`、`coverage_receipt::judge_coverage`、`delivery_target_facts` 的「当前事实 vs 观察」口径、P8 幂等与回执、既有 Outbox 与 Effect Gate。
- 阻塞：PRIV-T1 依赖发行包可观测外联目的地；PM-T1/PM-T4 依赖可用的实机浏览器；高影响移动批准的重新认证强度未拍板前，不启用对应确认页（见 design Open Questions）。
