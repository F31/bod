# ADR-0011 控制面是唯一业务写者

- 状态：`accepted`（2026-11-29 由项目负责人签署）
- 日期：2026-11-29
- 决策者：项目负责人（建议人：切片 1 排期）
- 关联：v1.5.3 技术架构 §0.2 / §4.7 / §9；《bod 客户端设计》切片 1 · v0.3 §1；
  `openspec/changes/s1-zero-agent-workbench`；ADR-0009、ADR-0010
- 取代：ADR-0009（方案 B：写入只走 CLI，HTTP 只读）

## 场景

ADR-0009 选 B 的前提是「切片 1 的每个写入动作都有真实调用者（CLI），工作台/执行端现在不存在」。
v1.5.3 与客户端切片 1 · v0.3 改写了这个前提：

| 事实 | 证据 |
|---|---|
| 所有端复用同一宿主 API，由宿主裁决审批、交付和外发 | 客户端设计 v0.3 §1；架构 §4.7「客户端操作复用宿主 API」 |
| 桌面、移动、插件提交导入、草稿、决定、分发 | 客户端设计 §3.1–§3.4、§5 验收表（V01、PM-T1、T04） |
| 写路由已冻结、实现未落地 | `delivery_api::ROUTES` 五条 `POST` 为 `Implementation::Planned`，handler 为 `not_implemented` |
| 写者归属仍是约定 | 无宿主写锁、无 running epoch；CLI 进程之间靠 SQLite WAL 串行化 |
| 成员资格无生产写入者 | `project_members` / `customer_bindings` / `release_operators` 仅测试 SQL 插入；ADR-0010 把「写命令判成员资格」收窄为 Non-Goal |

ADR-0009 写明的切换条件已经成立：

> 出现「非本机进程必须写入」的真实需求——工作台改由 HTTP 提交草稿/发送。

桌面 WebView、移动 App、插件都是独立进程，写入必须经宿主 API。继续把 `POST` 留在 `planned`
会让切片 1 的屏幕没有生产调用者。

## 决策

**控制面（`bod serve`）是唯一业务写者。**

1. `serve --db` 使用可写连接。只读副本仍可另开，须显式 `query_only`，且不得与写宿主共享写锁。
2. 同一提交落下**宿主独占写锁**与 **running epoch**：第二次对同一 Company 库启动写宿主失败，
   退出码稳定、用例可复现。僵死锁可被新进程接管，接管推进 epoch。
3. 五条交付写路由转为 `served`：`POST /api/v1/delivery-tracking/imports`、
   `.../{id}/links`、`POST /api/v1/delivery-observations`、
   `POST /api/v1/feedback-receipts/{id}/drafts`、
   `.../drafts/{draft_id}/send`。handler 复用现有 `delivery_*` 写函数，权限走
   `authorization::access_record`。
4. CLI 的交付写入改为调用本机宿主 API；缺宿主时拒绝写入。CLI 查询可继续只读挂载。
5. 写路径判定成员资格（回访 ADR-0010 第一节）。本 Change 同时给出
   `project_members` / `release_operators` 的生产写入命令；名单为空时 `send` 仍 fail-closed。

P8 proposal 的「不建第二业务写入者」改为：**业务库只有控制面一个写者**。CLI 与界面都是这个写者的客户端。

## 理由

1. 切片 1 的屏幕（交办、待决、交付物）必须提交修订与幂等键；这些提交的权威在宿主事务里。
2. 锁与 epoch 无法与「开写路由」分成两次提交。中间态是无防护双开。
3. GET 跟踪项已经按 §34.12 判定主体与目标。写路由沿用同一入口，避免读严写松。
4. 本地文件渠道与 Git 来源已在 `resume-scope-and-delivery` 2.1–2.2 接通，写路由有真实外发对象，
   不再是「只有测试在写的入口」。

## 代价

- 新增锁文件位置、僵死检测、重启接管与双开退出码；支持矩阵在用例通过前不得写「已防双开」。
- CLI 脚本从「直接打开 SQLite」改为「先有宿主」。无界面部署仍跑 `bod serve`，与架构 §0.2 一致。
- 成员资格 fail-closed 后，未登记主体的本机会话不能再靠「能跑 CLI」写入；这是 ADR-0010 收窄的收回。

## 否决的替代

| 方案 | 否决理由 |
|---|---|
| 维持 B，界面调 CLI 子进程 | 移动端与插件没有本机 CLI；权限与幂等会绕开宿主会话 |
| 混合 C：仅 observations 走 HTTP | 切片 1 的交办/草稿/发送同样是非本机写入，拆路由等于拆锁 |
| 先开 POST、后补锁 | ADR-0009 已禁止；双开窗口不可验收 |

## 选定后同一 Change 内落地

1. 写锁 + epoch + 第二次 `serve` 失败用例。
2. 五条 `POST` 改 `served`，删 501，重生成 `verification/openapi.json`。
3. 成员与发布操作人的生产写入命令；写路由补「非成员被拒」。
4. `allowed_actions` 的 HTTP 面按 `served` 列出已接线动作。
5. CLI 交付子命令改为打本机宿主；帮助文本与「只读挂载」一致。
6. 支持矩阵写明「写入经宿主 API」；防双开在锁用例通过前保持 Unverified。

## 撤销条件

1. 出现第二个对同一 Company 库持有可写连接的生产进程，且没有写锁/epoch 用例挡住 → 本 ADR 失效，须停写路由。
2. 锁实现被证明无法区分僵死与仍在运行的宿主（误杀或拒接管）→ 停新写路由，重开本 ADR。
3. 若恢复「仅本机 CLI 写入、无第二进程」，可另立 ADR 切回 B；切回时写路由改回 `planned`。

## 代码体现（本 Change 落地）

- `crates/bod-app/src/host_lease.rs`（名称实施期确定）：锁文件、epoch、接管。
- `crates/bod-app/src/delivery_api.rs`：五条 `POST` 的 `status` 与 handler。
- `crates/bod/src/main.rs`：交付 CLI 改为宿主客户端。
- `adr/0009-writer-ownership.md`：状态已改为 `superseded by 0011`。

## 2026-12-10 补充：执行节点不是第二写者

v1.6.5 引入执行节点（bod-node，见 ADR-0015）后，节点只保存本地 spool、工作区与制品候选，
经控制面回传事件与制品引用；不打开业务库、不创建 Attempt/Accept、不做预算与验收判定。
业务状态仍只由宿主经单一 UnitOfWork 写入，节点属于客户端/执行端，不是第二写者。
节点侧任何「直接写业务库才可满足」的需求，先改产品边界，不据此放宽本 ADR。
