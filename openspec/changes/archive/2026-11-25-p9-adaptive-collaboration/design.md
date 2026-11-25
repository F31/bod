# Design: P9 组织代次与缺口驱动的改组

## Context

动机见 `proposal.md`。约束来自四处，设计不得绕过：

- **v1.3.4 规范 §二之一**（2026-11-24 起为现行）：把「自适应协调」拆成**任务研判 / 组织调整规划 /
  项目协调**三项可观察职责，并写明「现任适格且可沿当前工作包继续时，直接处理或局部重验；
  只有能力、权限、独立性、容量或依赖导致现分工不能满足执行条件时，才进入组织调整规划」
  「无实质职责差量保持组织代次」「规划候选须经当前修订、权限、预算与认领复核，才可转为权威状态」。
- **v1.3.4 架构 §4.1**：三项职责的**归属**被写死——研判与规划是 `bod-core` 内的纯模块
  （返回纯判定/纯规划，模型建议只能作为候选输入），项目协调是 `bod-app` 应用模块
  （在宿主事务内统一提交项目状态、职责、认领、预算预留与派发意图）。
  「研判与规划在事务外运行；提交以期望业务修订、证据修订、组织代次与当前授权定位适用范围」。
- **v1.3.4 架构 §16**：协调组件的**放行门槛**——复用 A-T1/A-T2，必须记录「触发证据修订、
  研判分支、**规划调用次数**、提交结果、认领、前后组织代次」；A-T1 要证明现任适格时
  「规划调用为零且组织代次不变」；再复用 C02/D06/MP-T2 的撤权与旧修订注入，
  证明**过期建议未写入权威状态且未产生受控外部动作**。
- v1.0 附篇 §4 D4：每次认领包含 fencing token，旧持有者不能推进当前状态；改组须提交差量，
  标出继续、暂停、移交和新增的职责；重复触发且无有效变更时**保留原组织代次**。
- 仓库现状：`work_package_states` 已有 `version` 条件更新与租约；`audit_events` 已是追加式；
  `collaboration_plan` 有执行图准入但是 orphan；`impact_revalidation` 已能算「受影响区域」
  且「推测边不参与确定受影响」；迁移 001—026 已应用，**任何已应用迁移不得原地改写**（`ChecksumDrift`）。

## Goals / Non-Goals

- 目标：缺口成为可去重、可追溯、可关闭的一等对象，且**关闭必须绑定解决它的证据修订**。
- 目标：组织代次单调递增（组级为权威，见 D7），认领与写入按代次隔离；无有效差量不产生新代次。
- 目标：**v1.3.4 §4.1 三项职责可观察且可放行**——一次协调运行必须留下 §16 的六项记录（D8）；
  研判与规划是 `bod-core` 纯函数，项目协调在 `bod-app` 事务内提交（D9）。
- 目标：G0–G3 / L1–L3 可记录、可复核、可收缩，且不改变授权与预算的独立裁决。
- 目标：`collaboration_plan` 从 orphan 变为生产可达（被命令层引用），且**它是组织调整规划的载体，
  不是另写一个 planner**（D10）。
- 非目标：共源计数、影响重验的持久化索引、观测器暂停、离线核验、策略校准（见 `proposal.md` Non-Goals）。
  注：**A-T1/A-T2 是本 Change 的放行门禁，不在非目标之列**。

## Decisions

### D1 缺口的身份用逻辑键，不用随机 ID

去重键：`(company_id, subject_kind, subject_id, rule_revision, trigger_source, window_key)`。
同一键重复触发**同一条**缺口，只前进 `last_seen_revision`，不新建行。

否决「用 uuid 主键 + 每次插入」：v1.0 要求「对同一目标、规则、触发源及观察窗口去重」，
并要求「暂停决定仅一次」。随机主键会让每次触发都生成新行，于是「仅一次」只能靠应用层再去重——
那就等于把唯一性约束降级成一段可能漏写的代码。

否决「缺口不落表，只在读取时计算」：缺口的价值是**触发改组**，而改组必须能说明
「哪条缺口、哪一版证据触发」。纯计算没有身份，事后无法把代次绑回触发源。

### D2 缺口是待办，不是事实；两者不合并

`delivery_observations` 记录「发生了什么」，`delivery_gaps` 记录「还缺什么才能下结论」。
一条观测可能解决一条缺口；但缺口不能在观测写入时被**自动**关闭——
关闭是一次判定，必须由判定层给出所依据的证据修订。

五态与允许的转换：
`待补证 → 待授权 | 待外部事实 | 已解决 | 被取代`；`待授权/待外部事实 → 已解决 | 被取代`。
**不允许** `已解决 → 待补证`（那是新缺口，用新行 + `supersedes` 指向旧行）。
「已解决」行必须同时写入 `resolved_by_revision`，否则回放时无法说明它为何关闭。

### D3 代次是单调列 + 事件，不是第二张「分工表」

> **更正（2026-11-24）**：本条初版写「`work_package_states` 增 `generation`（默认 1）」「所有
> 推进型写入带 `AND generation = ?`」，两处都作废——加列不可行（D11），且包上不该有第二个
> 代次来源（D7）。落地形态：组级 `organization_generations` + 包侧独立表 `work_package_tiers`，
> 守卫方式见 D5（事务内先读后比对，不是列条件）。

- 代次权威行在组级 `organization_generations`，包侧 `work_package_tiers` 是 fencing 用的冗余引用。
- 认领时把代次与本条缺口一并记录（`coordination_runs.claim_id` 与 `generation_before/after`）；
  推进型写入的守卫按 D5 读后比对，不等即 `StaleGeneration`。
- 每次**有效**改组在 `organization_generations` 追加一行：触发缺口、候选与排除理由、
  旧/新职责、业务修订、授权与预算复核结果。

否决「新建 `assignments` 表表示当前分工」：`issues.owner_id / owner_kind /
assignment_grant_revision` 已是写路径唯一维护的指派事实，再建一张表就是第二份会漂移的真相
（与 P8 3.6 的否决理由同源）。

否决「代次只放内存」：v1.0 D06 要求「旧代次结果不能写入当前有效结果」，
这条在重启后仍须成立，因此代次必须与认领一起持久化。

### D4 档位不落独立轨迹表，复用审计

> **更正（2026-11-24）**：本条初版写「当前档位是 `work_package_states` 上的三列
> （`compute_tier` / `autonomy_level` / `risk_class`）」——**这三列不存在**（`005_artifacts.sql:115`
> 只有 `required` / `accepted_revision` / `running` / `blockers`）。档位三列落在
> `work_package_tiers`（D11），与代次同表不同列；本条的「不建 tier_transitions、复用审计」
> 结论不变。

- 当前档位是 `work_package_tiers` 上的三列：`compute_tier`（G0–G3）、
  `autonomy_level`（L1–L3）、`risk_class`。
- 档位变化写 `audit_events`，动作 `ChangeComputeTier`，`basis` 记录触发事实与观察窗口，
  `reason` 记录退出条件。

否决「新建 `tier_transitions` 表」：档位变化是「谁在什么依据下改了什么」，
与审计的字段完全同构；为它单开一张表只会让「查一次档位历史」变成两次查询。

否决「档位做成纯配置」：v1.0 要求 G 由任务事实决定、L 由治理授权决定、风险单独记录。
配置只能提供**上限**（例如「本租户最高 G2」），实际档位必须按当前事实判定，
否则「简单输入直通」永远无法成立。

### D5 迟到隔离复用条件更新，不引入新锁

旧代次的回报走「事务内先读 `work_package_tiers` 的当前代次 → 比对 → 再更新
`work_package_states`」这一条路径。不匹配时返回 `StaleGeneration`，由调用方决定
「记为历史事实」还是「进对账」。不新增锁、不新增队列——P0 的 `BEGIN IMMEDIATE` 单写事务
已经保证「读到的代次」在本次提交前不会被别人改，所以读后比对与 `AND generation = ?` 等价。

**为什么不是 `AND generation = ?` 的列条件（2026-11-24 更正）**：`generation` 加不到
`work_package_states` 上（见 D11）。原写法在 D7 定下组级代次后也站不住——包上不该有
第二个代次来源。等价性由单写事务保证，不靠列条件。

### D6 `collaboration_plan` 接线的入口只有一个

`collaboration_plan` 保持纯值（不写库）；新增的 `store::generations` 负责把它的
`PlanRevision` 差量落库。**只有命令层可以调用这一对**，读取路径不得触发代次变化。
这样「组织代次只因有效差量而变」在结构上只有一处可能违反。

### D7 组织代次的主体是「工作组」，不是「工作包」（2026-11-24 定，修正原 D3 的措辞）

- **权威行在组级**：`organization_generations(company_id, project_id, generation, ...)`，
  一次**有效**改组只前进一个号，并把该号盖到本次受影响的所有工作包。
- **包侧的代次在独立表 `work_package_tiers(issue_uid, revision_id, generation, ...)` 里**
  （不是 `work_package_states` 的新列——加列不可行，见 D11）。它是 fencing 用的冗余引用，
  必须恒等于该包所属组的当前代次；写入条件见 D5。
- **改组的组级行**记录：触发缺口、候选与排除理由、旧/新职责差量、业务修订、
  证据修订、授权与预算复核结果、前一代次。

否决「每个工作包各自计代次」（这是原 D3 与 spec delta 的写法）：A-T1 的场景是「两客户之一回滚、
甲进入局部重验、乙保持有效、**组织代次不变**」；若按包计代次，一旦改组同时盖到多个包，
每个包的前后值就不再是同一个数，§16 要求的「前后组织代次」变成**非单值**，A-T1 与 A-T2
都无法用一条断言写完。而 v1.0 D4 原文的主语本来就是「有效工作组记录……组织代次」。

否决「只存包上的计数，不建组级行」：改组是**组**的动作，包只是被盖号。没有组级行，
就无法回答「这次改组由哪条缺口、哪一版证据触发、排除了哪些候选」——而那正是 D4 要求提交的差量。

**代价（如实记）**：包侧行与组级行存在冗余，两者可能不一致。因此不提供任何「只改包侧行」的
写入路径：包侧的代次只能由 D6 的单一入口（`store::generations`）在写组级行的同一事务里一并更新；
读取侧以组级行为准。

### D8 「一次协调运行」必须落表，否则 §16 六项记录无处可写

新增 `coordination_runs`，一次协调运行一行，字段与 §16 六项一一对应：
`run_id`、`company_id`、`project_id`、`trigger_kind`、`trigger_revision`（触发证据修订）、
`branch`（研判分支，枚举）、`planning_calls`（**整数，不允许 NULL**）、
`commit_outcome`（提交结果，枚举）、`claim_id`（认领，可空——无认领的路径必须能表达）、
`generation_before`、`generation_after`、`created_at_ms`。

否决「用 `audit_events` 代替运行记录」：§16 要的是**同一次运行内**的六项互证
（`branch = direct-revalidate` 必须与 `planning_calls = 0` 同时成立）。审计是按动作追加的散点，
拼不出「这次运行调了几次规划」；更糟的是「`planning_calls = 0`」与「压根没写审计」在审计表里
**不可区分**——那正是这类门槛最容易出假绿的地方。

否决「只写日志/内存」：§16 是放行证据，要求关库重开后仍可核对。

**这条也是「当前有没有真的接上」的唯一判据**：A-T1 必须同时断言「`coordination_runs` 有一行」
且「该行 `planning_calls = 0`」；只断言后者，一个根本没接上的实现也能通过。

### D9 事实快照的类型放 `bod-core`，装配放 `bod-app`（2026-11-24 定）

- `bod-core::coordination` 定义 `CoordinationSnapshot`——**纯值**，只含标识、修订、状态枚举，
  不含 SQL、不含连接句柄、不含 `SqliteStore`。
- `bod-app` 负责把散在 8 处以上的事实装配成该快照（权限 `StageFacts`、预算
  `budget_admission`、容量、能力声明 `adapter_capabilities`、认领、影响评估、交付跟踪、三证）。
- `TaskAssessment::assess(&snapshot) -> Assessment`、`ReorgPlan::plan(&assessment, &graph, &candidates)`
  都是纯函数，签名上就**拿不到连接**——「事务外运行」由类型保证，不靠注释。

否决「快照与研判都放 `bod-app`」：`bod-app` 已有 101 个模块，把纯判定与事务提交放在同一 crate，
「事务外运行」就只剩一句约定；而且与 §4.1 的字面归属不符，会欠一条偏离说明。

否决「为保持 `bod-core` 干净，研判也不放 core」：`core` 现在有 `budget`/`queue` 这类领域判定，
再加一个协作域不破坏边界（依赖方向不变、仍不依赖 DB/Web）。**代价如实记**：`core` 从此认识
「交付目标的标识与修订」，但**不认识表**；这是新增一个域，不是把 `bod-app` 的代码搬过去。

### D10 组织调整规划复用 `collaboration_plan`，不另写 planner（2026-11-24 定）

`collaboration_plan`（1279 行，当前 orphan）已经具备规划器的大半：
`PlanInputs::digest()` 的快照摘要、`admit()` 的图准入（环、需求映射、未指派）、
`PlanChange` 的四种差量、`apply_change()` 的「有在途 Run 一律拒就地改图」。
另写一个 planner 的后果是可预期的：它继续当孤岛，而新模块成为下一个孤岛。

**输入映射（必须逐字段写死，否则 v1.0 语义会漏进来）**：

| `PlanInputs` 字段 | 处置 | 依据 |
|---|---|---|
| `spec_commit` | **替换**为 `assessment_digest` | 规划的立足点从「规格版本」改为「这次研判的结论与依据」 |
| `task_map_digest` | **替换**为 `evidence_revision` + `generation` | §4.1 要求提交以证据修订与组织代次定位适用范围 |
| `work_package_revisions` | 保留 | 差量的比较基准不变 |
| `edges` | 保留 | 依赖不变；推测边仍不参与（复用 `impact_revalidation` 的既有口径） |
| `deliverables` | 保留，来源改为交付目标 | 交付域的产物就是「要交出什么」 |
| `risks` | 保留 | 风险变化必须进摘要，这条原设计已经写明 |

**输出映射（V1.3.4 五差量 → `PlanChange`）**：

| V1.3.4 差量 | 落法 |
|---|---|
| 继续（无实质差量） | **不产生 `PlanChange`**；返回 `Continue`，且**不写** `organization_generations` |
| 增援 | `NewWorkPackageRevision`（新包）+ 需要隔离在途时叠加 `NewRun` |
| 移交 | `NewWorkPackageRevision`（职责变更必须产生新修订，不改历史约定） |
| 释放 | **需新增 `PlanChange::Release` 变体**：释放的同时撤销临时授权；现有四变体无对应 |
| 待决 | **不产生 `PlanChange`**；返回 `Blocked`，与「继续」的区别是必须有阻塞原因 |

「继续」与「待决」都不产生差量，但**不能合并成一个返回值**：前者是「不需要改」，
后者是「改不了」。合并会让「无可行调整时报告阻塞」这条要求失去落点。

**落地（2026-11-24，B3）**：映射写在 `collaboration_plan.rs` 末尾（就地扩展，不新开模块）。

| 研判结论 | 规划结论 | 差量 |
|---|---|---|
| 直接处理 / 局部重验 | `ReorgOutcome::Continue` | **无**（调用方不得前进代次） |
| 待决 / 未接线分支 | `ReorgOutcome::Blocked` | 无，且必须给原因 |
| 请求调整（能力/授权/独立性/依赖/无现任） | `ReorgOutcome::Changes(Transfer)` | `NewWorkPackageRevision` |
| 请求调整（容量） | `ReorgOutcome::Changes(Reinforcement)` | `NewWorkPackageRevision`（新包）+ 在途时叠 `NewRun` |
| 请求调整（预算） | `ReorgOutcome::Blocked` | 无（防御性：预算不足不是分工问题） |
| 无人可接且 `allow_release` | `ReorgOutcome::Changes(Release)` | `PlanChange::Release`（含撤销临时授权） |

四条实现纪律：

1. **选择规则是字典序，不是打分。** 现阶段没有任何可信权重来源，写一个看起来聪明的评分
   等于把不可解释的选择藏进代码；候选集合由装配方按事实给出，规则保持可复述。
2. **`allow_release` 默认 false。** 一次失权自动变成「放弃交付」，会让交付悄悄消失；
   只有人工决定过才允许为真。释放本身还要过 `apply_change`：有在途 Run 一律拒。
3. **移交必须产生新修订。** `next_revision == current_revision` 直接 `Blocked`——
   号没变就是空差量，代次不该白走一号（对应「无实质差量不加代次」）。
4. **不提供「不适用」这一档事实。** 快照只有 `Known / Missing / Unknown`；再加一档
   「该项目不适用」会被用来把判定绕过成「永远适格」。真的没有容量约束时，
   应由事实来源给出正面事实（如 `Known(Available)`），而不是由装配方替它宣布不适用。

**落地边界：输入侧的六个字段只有两项能真填（2026-11-24 核实，对应 tasks 3.1b）**

> 2026-11-24 晚补：tasks 3.1 已拆成 **3.1a（本文上半两张映射表，已交付）** 与
> **3.1b（`admit()` 接线，本段就是它做不了的证据）**。拆的理由：原条目把「写映射表」与
> 「接图准入」压成一个勾，两者一个是文档、一个是代码且缺四类事实源，共用一个勾会让
> 「表已写完」和「接线做不了」都说谎。

3.1 原写「`ReorgInput` 目前不构造 `PlanInputs`，等 B4 装配时一并落」。B4（第 4 组）已落完，
逐项核实时发现**不是没接线，是数据不存在**。六字段的来源盘点：

| `PlanInputs` 字段 | 映射目标 | 库内来源（核实结果） | 能否填 |
|---|---|---|---|
| `spec_commit` | `assessment_digest` | 由 `PlanInputs::digest()` 自己算，无外部来源 | ✅ 可算 |
| `task_map_digest` | `evidence_revision` + `generation` | `CoordinationSnapshot.evidence_revision` / `.generation`；库层已由 `coordination_runs.trigger_revision` + `generation_before` 两列共同承载 | ✅ 有 |
| `work_package_revisions` | 保留 | `work_package_revisions` 表（001） | ✅ 有 |
| `edges` | 保留（包间 `(下游包, 上游包)`） | **无。** `artifact_dependencies` 是**制品**级依赖，`impact_revalidation::DependencyEdge` 是调用方传入的，都不是包间边 | ❌ 无 |
| `deliverables` | 保留，来源改为交付目标 | `delivery_targets` 表（016） | ✅ 有 |
| `risks` | 保留 | **无表。** `risk` 只作为预算 `reservations.state` 的枚举值出现，不是风险评估 | ❌ 无 |

更关键的是 `admit()` 能不能跑。它有四项检查，其中三项依赖上面缺的数据：

| 检查 | 依赖 | 现状 |
|---|---|---|
| `NotAnOwner` | `Actor.role` | 语义不匹配：改组是研判驱动的自动调整，**没有提案人**，要求 Owner 会把每次自动改组都判成非法 |
| 环检测 `find_cycle(&inputs.edges)` | **包间 `edges`** | 无数据。传空表会让它**恒返回 None**（假绿） |
| 需求映射（双向覆盖） | `PlanItem.requirements` 与 `Admission.known_requirements` | **schema 里没有 requirements 这张表，也没有列** |
| 共享资源冲突 | `PlanItem.claims` | 语义不匹配：`leases` 是**运行期租约**，不是计划内的共享资源声明 |

**结论：3.1 不能靠写代码落成「真的跑图准入」。** 把 4 个字段填空表能让编译过、让用例绿，
但那正是本条纪律 4 与 ①「不得为绿灯放宽断言」禁止的假绿——`find_cycle(∅)` 恒通过、
`known_requirements(∅)` 让需求映射恒通过，等于什么都没检查却留下「已准入」的印象。
缺的是**数据**（包间依赖、需求键、共享资源声明、风险），属于新事实源的活，与 1.11
（B 类守卫缺「调用方声明的代次」）同一性质。

**留了哪条路（将来做时按这条走）**：`admit()` 的第 2—5 项是**纯图检查**、不依赖 actor，
可以抽成 `check_graph(items, inputs, admission)`，让 `admit` = Owner 检查 + `check_graph`
（不改变 `admit` 语义与既有用例），改组侧只调 `check_graph`。前提仍是补上三类事实源。
本轮**只记边界、不写构造器**：写一个「填两项真值 + 四项空串」的 `plan_inputs()`，
就是让 v1.0 语义原样漏进来。

### D11 本仓库在机制上无法给已有表加列，一切新状态走新表（2026-11-24 定，修正原 Migration Plan）

`SqliteStore::open` 是 `for migration in MIGRATIONS { conn.execute_batch(migration)?; }`
（`store.rs:455-457`）——**每次打开无条件重放全部脚本**。`CREATE TABLE IF NOT EXISTS` 幂等，
`ALTER TABLE ADD COLUMN` **不幂等**：第二次打开就报 `duplicate column name`。
`migration_registry` 只由维护命令写入、`open` 不查它，所以没有「跳过已应用」这条路。
`migration-check` 又禁 `DROP`，重建表也不通。

因此：

- 原 Migration Plan 里的「`work_package_states` 增四列」**作废**，改为独立表
  `work_package_tiers(issue_uid, revision_id, generation, compute_tier, autonomy_level, risk_class)`。
- 回填从「`ALTER ... DEFAULT`」改为「`INSERT ... SELECT ... WHERE NOT EXISTS`」
  （`026` 已用同一写法回填 `delivery_send_intent_bindings`，幂等性有用例钉住）。
- 这是**第二次**同一类判断出错（`026` 已踩过一次 `duplicate column`，
  `017:142—145` 早就写下结论）。故本条写成硬约束，不再按「这次也许可以」处理。

**可选的长期解法（本轮不做，只登记）**：让 `open` 按 `migration_registry` 跳过已应用脚本。
代价是既有库的登记表为空，首次升级需要「判定为旧库并整体标记已应用」的一次性逻辑，
风险高于收益；`tasks.md` 里只登记为待评估项。

**编号规则（同一条依据）**：新脚本只能用**大于当前最大号**的编号。原计划写的 `021` 已作废——
`MIGRATIONS` 是硬编码升序数组（`store.rs:98`），022—026 已占用，027 由 p10 认领，
新写低编号脚本会在既有库上乱序应用，而 `migration-check` 不查顺序、拦不住。故 P9 从 `028` 起。

### D12 研判的契约：三态事实、固定判定顺序、以及「已判定 ≠ 可执行」（2026-11-24 定）

落点：`crates/bod-core/src/coordination.rs`（17 条用例，`cargo test -p bod-core coordination` 全绿）。

**（一）字段清单与 §4.1 输入项的逐条对应**

| 快照字段 | 类型 | 装配来源（`bod-app`） | §4.1 输入项 |
|---|---|---|---|
| `company_id` / `project_id` / `work_group_id` / `work_package` | 标识 | 工作包与工作组行 | 适用范围 |
| `trigger` | `TriggerReason` | 调用方声明 | 触发原因（回声，**不参与判定**） |
| `evidence_revision` | `Fact<u64>` | **调用方给出**（见下方更正 ①） | 触发证据修订（§16） |
| `last_assessed_revision` | `Fact<u64>` | 上一次研判记录 | 证据差量基准 |
| `generation` | `Fact<u64>` | 组级代次（D7） | 组织代次（§16 前后值） |
| `incumbent.claim` | `Fact<Claim>` | 认领（`claim_concurrency`） | 认领 |
| `incumbent.capability` | `Fact<Capability>` | 能力声明（`adapter_capabilities`） | 能力 |
| `incumbent.authorization` | `Fact<AuthorizationStanding>` | 授权（`authorization` / `grants`） | 权限 |
| `incumbent.budget` | `Fact<BudgetStanding>` | `budget_admission` | 预算 |
| `incumbent.capacity` | `Fact<CapacityStanding>` | 容量评估 | 容量 |
| `incumbent.dependency` | `Fact<DependencyStanding>` | 影响评估（`impact_revalidation`） | 依赖 |
| `incumbent.independence` | `Fact<IndependenceStanding>` | 验收/复核主体比对 | 独立性 |
| `impact.affected` | `Vec<WorkPackageRef>` | **调用方给出**（见下方更正 ①） | 影响覆盖面 |

**更正 ①（2026-11-24，4.1d 落地后回填）**：上表 `evidence_revision` 与 `impact.affected` 两行
原先写的「装配来源」是 2.1 时的设想——「交付跟踪 / 三证的最新证据修订」「影响评估 + 交付面」。
**这两项没有被装配，也不打算由装配给**，实际是调用方传入（`CoordinationFactsRequest` 的同名字段，
`coordination_facts.rs:121—127` 的注释直接引用了 4.1d）。原因不是偷懒：跨域「事实修订」口径
未统一（`docs/reports/v134-spec-review-and-plan.md:49` 记为「部分」），交付跟踪的观察修订、
验收记录、验证记录各自有版本号但**没有一张表能说「这个包此刻的证据修订是几」**；
装配侧硬凑就得选一个来源，选哪个都是替调用方做判断，而 §16 的「触发证据修订」正是要能追到
「哪一版证据触发的」。所以定成**显式传入**：传 `Fact::Missing` 就进待决，不猜。
由此还有一句必须说清的：`交付跟踪` 与 `三证` **在快照里没有独立字段**，
它们只经由调用方给的 `evidence_revision` 进入判定（独立性那格用的是 `acceptances` 的行，
不是「三证」的抽象）。把「八组事实」读成「快照里有八个对应字段」会数不上——这是本节要防的误读。

`Fact<T>` 三态（`Known` / `Missing` / `Unknown`）而不是 `Option<T>`：`None` 把「查过没有记录」
与「压根没查」混成一件事，而前者能落到「待决并指名缺项」，后者只能说明装配有缺陷。
**空的影响面不是「只影响当前包」**，是「覆盖范围未知」，同样进待决——用默认值替装配方补判断，
是这一层最容易出的假绿。

**（二）判定顺序（固定，不随字段书写顺序变化）**

① 任一必填事实缺失 → `pending`，并列出全部缺项（顺序：证据修订 → 认领 → 能力 → 授权 →
预算 → 独立性 → 容量 → 依赖 → 影响面）；② 认领已释放 → `request-adjustment`（`incumbent-lost`）；
③ 能力 → 授权 → 独立性 → 容量 → 依赖 → 预算，命中第一项即停，**依据只记到命中那一格**；
④ 全适格时按证据修订是否变化：没变 → `direct-handle`，变了或**没有历史基线** → `local-revalidate`。
「没有基线」不等于「没有变化」，所以首次研判必然重验。

`trigger` 只声明来源、不参与判定：来源说「能力过期」而事实说「能力满足」时，结论按事实走。
这条是刻意的——来源由调用方写，事实由装配方查，让来源能推翻事实等于让日志推翻数据。

**（三）预算不构成改组理由（本次新定的判定）**

规格把「可请求调整」限定为能力、权限、独立性、容量、依赖五类；预算不在其中，且规格明写
「移交只改分工，不改预算归属」。所以 `budget = exhausted` **不得**变成 `request-adjustment`：
改组改不好预算问题。处置是 `pending`（需要人来决定加预算还是缩范围），
`UnmetCondition::justifies_regroup()` 用一个函数表达这张表，而不是散在分支里的 `matches!`。

**（四）对 `tasks.md` 2.2 与 2.3/2.4 冲突的裁决（自我更正）**

2.2 原写「先只落三分支（直接处理 / 局部重验 / 待决）」，2.3 却要求「能力过期 → 请求调整」，
规格 REQUIREMENT 也写「只有能力/权限/独立性/容量/依赖导致现分工不满足执行条件时才可请求调整，
**且 MUST 给出是哪一类**」，A-T2 更是要靠这条放行。三者按字面不能同时成立。

裁决：**「分支未落」指的是下游未接线，不是研判说不出结论。** 于是按三档 `ActionWiring` 记：
- `Wired`：直接处理 / 局部重验 / 待决——结论与下游都可用；
- `DownstreamUnwired`：「请求调整」的判定成立（规格要求说得出来），但规划（第 3 组）与
  项目协调提交（第 4 组）未接线，结论**不得**被读成「已经改组」；
- `JudgmentUnwired`：补证 / 暂停连判定条件都没定，`assess` **永不返回**它们（用例穷举输入面钉住，
  见 `assess_never_returns_branches_whose_judgment_is_unwired`），只能由调用方显式构造。

这样既不造假分支（没有一条永远打不响的守卫），也不让「该改组的说不出口」。

**（五）由此产生的一条硬边界（必须记）**

在 B3/B4 接线之前，`coordination_runs` **无法合法记录 `request-adjustment` 运行**：
`028` 的 CHECK 要求该分支 `planning_calls >= 1`，而规划尚未接线、调用次数只能为 0。
这不是缺陷，是 §16 的正确表现——**不能一边说请求了调整、一边写「没调用过规划」**。
在接线完成前，这类运行只能停在「研判结论」这一侧，不许落一条自相矛盾的记录。

### D13 装配面盘点：七项事实都有来源（2026-11-24 更正版）

> **更正声明（同日，第二轮核对）**：本条初版判「容量与工作包级依赖**无来源**」，并据此排了
> 「先补两条事实源、再做 B4」的顺序。这个判断是**错的**，原因是初版只按表名搜
> `capacity` / `dependency`，没去看**已有表里的同义字段**。更正后的事实如下表；
> 「补两条事实源、各起一条迁移」的计划**作废**，`029`/`030` 仍按原计划留给缺口与代次表。

做 B4（装配 → 选分支 → 提交前 CAS）之前逐项核了「每项事实从哪来」：

| 事实 | 现有来源（读路径） | 判定 |
|---|---|---|
| 认领 | `work_queue`（`state='running'`、`lease_owner`、`lease_token`、`claimed_generation`）——写入口 `claim_in`；初版写的 `leases` 表实际几乎没有写入路径 | 可装配 |
| 能力 | `adapter_capabilities`（`level` + `expires_at_ms`，过期即视为不足） | 可装配 |
| 授权 | `grants` + `authorization_revocations`（后者是全撤水位） | 可装配 |
| 预算 | `budget_limits` + `reservations`（`usage_for_scope` 已实现 C/R/U 聚合） | 可装配 |
| 独立性 | `acceptances.actor_id` 与承担者比对 | 可派生 |
| **容量** | **上限**：`budget_limits(dimension='concurrency', scope_kind='agent'/'work_package')`，读路径 `UnitOfWork::get_budget_limit` 已存在；**占用**：`COUNT(work_queue WHERE lease_owner=? AND state='running')`，写入口 `claim_in`/`complete_in` | 可装配（上限缺行 → `Missing`） |
| **依赖（工作包级）** | `work_package_states.blockers`（`apply_verification_failure` 写入 `验证失败：…`） | 可装配（无行 → `Missing`） |

两条附带口径，写实现时必须照做，否则会把「有来源」变成「假绿」：

- **容量的上限缺行不等于「不限」**：`budget_limits` 无 concurrency 行时判 `Missing`
  （`RecordMissing`），不得按 `u32::MAX` 处理——那是把「没配」当成「随便跑」。
- **`blockers` 不专指上游依赖**：它装的是「这个包当前被什么挡着」（含验证失败）。研判输出
  `dependency` 阻塞时必须**原样带出 blocker 文本**，不得改写成「依赖未完成」；
  这条与 D10 纪律 4（不设「不适用」档）是同一条理由的两次应用：不许把未知改写成已知。

因此：

- 七项事实**全部可装配**，B4 不再被「缺两条来源」挡住；A-T1 能不能过取决于真实库有没有
  这些行，而不是取决于代码缺不缺读取路径——这是可验证的差别，用例要覆盖「有行」与「缺行」两侧。
- 「先按默认值装配容量 Available、依赖 Clear」的否决仍然有效（原文见初版，理由不变）：
  缺行必须报缺，不得默认适格。
- 顺序修正：不再是「补两条事实源 → B4」，而是 1.1 写入点清单 → 1.2/1.3 冻结口径 →
  1.5 缺口表（`029`）→ 1.8 代次表（`030`，含 B 类四条守卫）→ B4 装配。

### D14 缺口表的列与五态冻结（tasks 1.2）

`029_coordination_gaps.sql` 在本条冻结后才有唯一写法。表名定为 **`coordination_gaps`**：
D2 原文写的是 `delivery_gaps`，但缺口的主体不止交付（工作包、规则、项目），
叫 `delivery_*` 会让后来的人以为它只服务 P8。

**逻辑键即主键**（去重不靠应用层）：

```
PRIMARY KEY (company_id, subject_kind, subject_id, rule_revision, trigger_source, window_key)
```

| 列 | 类型与约束 | 用途 |
|---|---|---|
| `subject_kind` | `CHECK IN ('work_package','issue','project')` | 缺口挂在哪类主体上；只列已确定会用的三类，不预留 |
| `subject_id` | `TEXT NOT NULL` | 主体标识 |
| `rule_revision` | `TEXT NOT NULL` | 判定所依据的规则修订（规则换了就是另一条缺口） |
| `trigger_source` | `TEXT NOT NULL` + `CHECK IN (…)`，**10 个取值与 `TriggerReason::as_str` 逐字一致** | 触发源；与研判的枚举同源，不另造词表 |
| `window_key` | `TEXT NOT NULL` | 观察窗口标识，**由调用方给出**（见下） |
| `state` | `CHECK IN ('needs-evidence','needs-authorization','needs-external-fact','resolved','superseded')` | 五态 |
| `first_seen_revision` / `last_seen_revision` | `INTEGER NOT NULL` | 同键重复触发只前进后者 |
| `resolved_by_revision` | `INTEGER` | 已解决必填（具名 CHECK） |
| `superseded_by` | `TEXT` | 被取代指向新行（具名 CHECK） |

四条**具名** CHECK（与 `028` 同一做法：应用层被绕过时报错能指认是哪条破了）：

```
coordination_gaps_resolved_needs_revision : state <> 'resolved'   OR resolved_by_revision IS NOT NULL
coordination_gaps_superseded_needs_pointer: state <> 'superseded' OR superseded_by IS NOT NULL
coordination_gaps_last_seen_monotonic     : last_seen_revision >= first_seen_revision
coordination_gaps_window_key_not_blank    : length(trim(window_key)) > 0
```

**五态转换（闭集，超集一律拒）**：

| 从 \ 到 | needs-authorization | needs-external-fact | resolved | superseded |
|---|---|---|---|---|
| `needs-evidence` | ✅ | ✅ | ✅（须带证据修订） | ✅ |
| `needs-authorization` | — | — | ✅（须带证据修订） | ✅ |
| `needs-external-fact` | — | — | ✅（须带证据修订） | ✅ |
| `resolved` | ❌（新缺口走新行） | ❌ | — | ❌（**2026-11-24 改**，见下） |
| `superseded` | ❌ | ❌ | ❌ | — |

- 「`needs-evidence` → `needs-authorization`」是允许的：补证过程中查明「缺的是授权」，
  是同一缺口换了性质，不是新缺口。反过来（授权/外部事实 → 待补证）不允许，
  因为那等于把「已经知道缺什么」退回「不知道」，会掩盖一次失败的推进。
- `resolved → needs-*` 一律拒：规格要求「重新出现时新建一条并保留旧的已解决记录」。
  新建行的 `window_key` 必不同（否则会命中主键），这正是 §2 场景一与场景二的差别所在。
- **`resolved → superseded` 也拒（2026-11-24 裁决，原矩阵写 ✅ 是错的）**：规格里
  「换观察窗口 → 旧缺口变为被取代」与「结论再次不足 → 保留旧的已解决记录、不改写其关闭
  依据」在「旧行已解决」这一交叉情形上给出相反结果。裁决是**后者优先**——它是专门针对
  已解决情形写的，前者没考虑这一情形。落地：`supersede_gap` 改成「非 `needs-*` 一律拒」
  （`store/gaps.rs`），`029` 补具名触发器 `coordination_gaps_resolved_is_not_superseded`，
  用例 `a_resolved_gap_cannot_be_superseded` 同时钉应用层与库层。**代价**：一条已解决的
  缺口不会再被标成「被新行取代」，但新行自带新窗口、旧行的 `resolved_by_revision` 仍在，
  「为什么关掉」与「后来又在哪个窗口重现」两件事都读得出来。
- **`window_key` 语义冻结**：同一观察窗口内重复触发用同一个 `window_key`（复用原行、只前进
  `last_seen_revision`）；进入新窗口必须换值（新建行；旧行**尚未关闭**时置 `superseded`，
  已解决时保持 `resolved`）。
  「同窗口」的判据由调用方按观测批次给出，库层不做时间推断——库没有时钟。

`store/gaps.rs` 的四个方法对这张表的写法固定下来（1.5 直接照做）：
`open_or_touch`（`INSERT ... ON CONFLICT DO UPDATE SET last_seen_revision = max(...)`）、
`resolve`（先读 state，非 `needs-*` 直接拒；必须带 `resolved_by_revision`）、
`supersede`（只在 `needs-*` 上成功——已解决与被取代一律拒；写 `superseded_by`，
且不覆盖 `resolved_by_revision`）、
`list_open`（只列 `needs-*` 三态）。

### D15 档位三轴与五条转换冻结（tasks 1.3）

**三轴互不推导**（这是 §4.1「各自独立」的落地口径）：

| 轴 | 取值 | 由什么决定 | 配置能做什么 |
|---|---|---|---|
| `compute_tier` | G0–G3 | **任务事实**：输入确定性、证据有效性、必需检查路径是否具备 | 只能给**上限**（如本租户最高 G2），不能写死实际值 |
| `autonomy_level` | L1–L3 | **治理授权**：委任、授权范围、授权纪元 | 不能提升；撤权即时生效，与档位无关 |
| `risk_class` | 独立记录 | 影响面与不可逆性 | 只影响「是否需要额外验收」，**不参与**自动升档推理 |

否决「把三轴合成一个分值」：G 高不等于风险低、L 高不等于责任轻；合并后任何一次
「简单输入直通」都会顺手把风险等级也带低。

**五条转换为闭集**（枚举名即 5.1 的实现名，`TierConversion`）：

| 枚举 | 触发事实 | 允许的档位动作 | 退出边界（必须同事务写清） |
|---|---|---|---|
| `FastPath` | 确定输入、证据有效、具备必需检查路径 | G0 直通或维持现行路径 | 记录快速路径依据；需要更高强度的必要检查仍占预算 |
| `LocalRevalidate` | 新反证或证据缺口，且现责任人适格 | 局部重验，按需调整 G | 按受影响工作包登记重验与预算；职责无差量；**组织代次保持** |
| `Regroup` | 缺能力、缺许可，或主动请求移交 | 预筛选后发有限候选请求，条件提交新代次 | 同事务更新职责、认领、预算与待派发意图；**无合格者保留明确的未决责任** |
| `Descope` | 新证据有效且额外检查的价值下降 | 缩减范围、降档或释放闲置资源 | 保留仍需履行的检查、已有接受与历史证据；收回到期临时授权 |
| `StopOrEscalate` | 达到窗口/额度/轮次上限且仍缺必需证据 | 停止新增投入，暂停或升级 | 按任务+观察窗口+策略版本去重；状态待决，写明恢复条件与责任人 |

三条判定纪律：

1. **谓词由锁定的领域策略计算，宿主在提交时以当前事实复核**；过期建议以新快照重算，
   不得把「研判时的成立」当成「提交时的成立」。
2. **重复触发且无有效差量时复用原决定**（= 不改档、不推进代次），这与 D09 同一条理由：
   重复不等于变化。
3. 「配置只能给上限」是可验证的：用例要覆盖「配置上限 G2、事实要求 G1 → 结果 G1」
   与「配置上限 G2、事实要求 G3 → 停在 G2 并标记被上限截断」，而不是只测「配置生效」。

**落地批次**：`ComputeTier` / `AutonomyLevel` / `RiskClass` / `TierConversion` 的 Rust 枚举
属 5.1（`bod-app::compute_tier`），必须与 5.2（写 `work_package_tiers` + 审计）**同批**落地——
新模块没有生产调用点会被 `reach --check` 判「新增不可达」退 1（B3/B4 已踩过一次）。
故本轮 1.3 只冻结语义与枚举名，不新建模块。

**落地（2026-11-24，5.1 / 5.2 / 5.3 同批完成）**

三处与上面冻结稿的**差异**，都是实现时才发现原文说不通，逐条写清：

1. **落点从 `bod-app::compute_tier` 改到 `bod-core::compute_tier`。**
   5.1 原文写 `bod-app::compute_tier`，与它自己的要求「纯函数，不读写库、不读配置」矛盾，
   也与本节标题「`bod-core` 纯判定 + 库侧记录」矛盾。放进 `bod-app` 的后果是：
   一个不碰连接、不碰时钟的判定模块呆在应用层，下一个人就会顺手往里加一次查库。
   所以判定放 `bod-core/src/compute_tier.rs`，写入放 `crates/bod-app/src/store/tiers.rs`——
   两边各自只有一个职责，`bod-app` 侧只做「读当前档位 → 调判定 → 三列一起写 + 审计」。
2. **`TierDisposition` 是五档，不是四档。** 原文写「允许 / 维持 / 降档 / 待决」，
   但 5.3 要求「新反证 → **升档**且记录触发」，升档这一格必须有，否则那条用例无处落。
   五个值是 `Allow / Maintain / Raise / Lower / Pending`。其中 `current = None`（库里还没有
   档位行）时记 `Raise` 而不是另开 `Initialize`：对该包而言「从无到有」就是提升，
   另开一格会让 5.3 的升档用例在首次判定时找不到对应值。
3. **档位不由本模块从任务事实反推。** `TierInput.required`（任务事实要求的**最低**档位）
   由装配方给出，`decide` 只做**三方判定**：不低于要求、不高于配置上限、不因档位变化去改授权。
   理由是可解释性：spec 只冻结了两处——`G0` 的条件（输入确定 + 必需检查具备 + 无证据缺口）、
   「新反证导致升档」；`G1` 与 `G2` 的边界既不在 spec 里也没有可信权重来源。
   在这里反推就必须为 `G1/G2` 编一套边界，那正是本条纪律 1 批评的「把不可解释的判断藏进代码」。

**判定顺序（换了结论就会变，所以写死在 `decide` 的注释里）**：

1. **上限优先**：已到窗口/额度/轮次上限且证据不成立 → `StopOrEscalate`。
   没额度时先换人，只会把消耗记到新人头上。
2. **换人优先于重验**：缺能力/缺许可/请求移交 → `Regroup`。让做不到的人重验没有意义。
3. **重验优先于缩范围**：有反证且责任人适格 → `LocalRevalidate`。先验清楚再谈缩范围，
   否则等于用缩范围掩盖反证。
4. **缩范围优先于直通**：价值已下降却走直通，等于明知可省还全额投入。
5. 三项确定 → `FastPath`（G0）；其余 → `Pending` 且不写库。

**写入侧（`store/tiers.rs`）五条**：

- **三列一起写**：`compute_tier` / `autonomy_level` / `risk_class` 是同一次判定的三条轴，
  分三次写会留下「G 变了而 L 还是旧的」半截状态。`Fact::Missing` 的轴写成 NULL，
  不补默认值——补一个 `L1` 会被读成「已确认最低授权」，那是最危险的方向。
- **审计与档位同事务**：`AuditAction::ChangeComputeTier`，`basis` 由 `AuditEvent::for_write`
  拼成 `change-compute-tier:{conversion;from;to;fired;required;window;policy;keeps;updates}`。
  `from` / `to` 是**轨迹**不是依据：档位表只有当前值，历史只在审计里，少了这两格
  「档位轨迹可查」（D08）就查不出来——库里没有档位时记 `from=none`，不猜成 `G0`。
  写入前校验**三段**（规范 §二之一把这三项写成 MUST）：
  `fired=` 非空 → `TIER_BASIS_MISSING_FACTS`；`window=` 非空 → `TIER_BASIS_MISSING_WINDOW`；
  `keeps=[` 与 `updates=[` 两段都在 → 否则 `TIER_BASIS_MISSING_EXIT`。
  **第三段的判法与前面两段不同**：只查「这一段写了」，不查「它非空」——
  换人重排时 `keeps=[]` 是正当结论（什么都不保留），照前两段那样解析出值再判空，
  会把一次合法的判定判成「没写退出条件」。这条差别有专门用例钉住
  （`an_empty_exit_boundary_is_still_a_statement`）。
- **`Pending` 不写**：待决没有结论，写一行会让人以为已经有结论了。
- **`risk_class` 没有库层 CHECK**（030 只约束了 `compute_tier` 与 `autonomy_level`），
  所以读侧必须自己把「NULL」与「表外值」分开：`Option::and_then(parse)` 会把两者都变成
  `None`，于是「列里存着 G9」看起来像「这个包还没定档」。`parse_optional` 就是为了分开这两种。

**命令层（`bod tier decide`）三条**：

- **`--current` 默认从库读**。让调用方手填是最容易错的一格：填旧了把「维持」判成「升档」，
  填新了把「升档」判成「维持」。默认读库之后，「重复触发且无新证据 → 维持」自然成立。
  代价是 `--dry-run` 也要开库（它同样要知道当前档位）。
- **主体从 `USERNAME` / `USER` / `LOGNAME` 认，不提供 `--as`**：与 `cli_principal()` 同一条理由，
  命令行能改写主体就等于把审计归属交给调用方。
- **13 个事实名必须校验**：拼错一个名字会被当成「没观察到」，结论从「缺能力」悄悄变成「快路径」，
  而命令不报错。三个开关的分工：`--trigger` 成立 / `--missing` 查过没记录 / `--unknown`
  记录在但判不了；**都没提到的按 `Known(false)`**——这个默认只会让结论更保守。

**一处实现细节，记下来免得下次重踩**：不能在 `impl UnitOfWork` 上加一个与
`SqliteStore::append_audit_event` 同名的方法。`store/delivery.rs` 里有十几处
`self.append_audit_event(..)`，加上之后全部报 `E0034 multiple applicable items`，
连带 `E0592 duplicate definitions`。解法是把 INSERT 抽成 `pub(super) fn insert_audit_event`，
两个持有者共用一条 SQL——顺带解决了「两处各写一份 SQL、字段顺序迟早漂」的问题。



### D16 代次表的形态与「复核在提交前」的位置（tasks 1.7/1.8/1.9，2026-11-24 落地）

**（一）包侧为什么是「一包一行」而不是「一修订一行」**

D7 初稿写的键是 `work_package_tiers(issue_uid, revision_id, ...)`。落地时改了：按修订分行会让
守卫先得回答「哪一行算当前行」——那把代次判定变成了一个查询次序问题，而 1.7 的必测项要求
「`work_package_tiers` 对每个已存在的工作包**恰好一行**」。最终形态：

| 表 | 键 | 语义 |
|---|---|---|
| `organization_generations` | `(company_id, project_id, generation)` | 组级权威行，一次有效改组一行，追加式 |
| `work_package_tiers` | `issue_uid`（**一包一行**） | fencing 冗余引用：`generation` + 当前业务修订指针 `revision_id` |

`revision_id` 可空，表示「本包还没有被改组过」。空值不是缺失数据，是**事实**：还没发生过改写它的改组。

**（二）初始代次 1 不落组级行**

代次行是「发生过一次有效改组」的证据。给新库补一行 `generation = 1` 等于伪造一次不存在的改组。
因此组级行一律 `generation >= 2`，且具名 CHECK `previous_generation = generation - 1`
把「每次只进一号」写进库里，而不是只写在代码里。

**（三）组级行到缺口的复合外键**

`organization_generations` 的五个 `gap_*` 列对 `coordination_gaps` 的六段主键建复合外键。
意义：**代次必须由一条真实缺口触发**，不能让调用方在参数里自称「我被某条缺口触发了」。
配套一条：同一缺口 + **不同**差量被拒（`GapAlreadyCommitted`）——那不是重放，是覆盖
「那一代是怎么来的」。重放判据是「同缺口 + 同差量摘要」，摘要对差量的**规范化文本**取哈希
（不用 `Debug`：改一次结构体就会让所有历史摘要失去可比性）。

**（四）复核列只允许 `'ok'`**

`authorization_recheck` / `budget_recheck` 两列带具名 CHECK，只接受 `'ok'`。看起来像常数列，
但它是可查的事实：**复核没过的改组不会有这一行**（它在提交前就回滚了）。留列是为了让
「这一代是复核通过后落的」不依赖代码约定。

**（五）复核放在写入之后、提交之前（对照 1.9 的用例）**

顺序：校验（项目 / 包 / 代次 / 重放）→ 关闭触发缺口 → 写组级行 → 写包侧行 → 复核 → 返回。
把复核放在写之前，失败时事务里本来就没东西可回滚，1.9 那条「整条回滚」只能证明「什么都没写」。
放在提交前，失败时组级行、包侧行、缺口关闭都已写过，回滚才真的被验证（用例断言的是行数，
不是错误类型）。对调用方不可区分：失败即未提交。

**（六）`commit_regroup` 返回四值，而不是 1.8 写的 `None`**

`Continuing` / `Blocked` / `Advanced` / `Replayed`。`None` 会把「不需要改」与「改不了」合并成
一个值，而 D10 明令两者不得合并（后者必须给原因）。前两个**不写任何行**，`Replayed` 也是。
另加一条防御：枚举是 `Changes` 但 `changes` 为空的，按 `Continuing` 处理——不能因为枚举名
就叫代次白走一号。

**（七）B 类四条守卫只落地一条，另外三条缺的不是代码而是数据**

清单（`write-points-inventory.md` §3）里那四条要「写前读 tiers 比对」，落地时发现只有
`upsert_work_package_state` 能诚实做到：它的入参本来就带 `revision`，而
`work_package_tiers.revision_id` 正是「该包当前的业务修订」，改组必然产生新修订（D10 纪律 3），
所以「写旧修订的推进状态」等价于「旧代次的写入」（`StaleRevision`）。

另外三条（`artifacts.accepted_revision` 两支、`acceptances.superseded_by`）不带修订，也**没有**
调用方声明的代次可传——认领（`leases`）里没有代次列，加列不可行（D11）。硬加一个
「调用方自己读当前代次再传回来」的参数是恒真的比对，等于把守卫做成装饰。
故这三条**不接**，如实登记为待办：需要一张「认领时的代次快照」表（`031`），让写者带着
它认领时看到的代次来写。**不接**比接一个假的更好——后者会让 `reach`/用例都绿，
而旧代次照样能写。

**（八）诚实读数**

`commit_regroup` 的调用方目前只有用例：命令层的装配（B4）还没做。所以「代次机制已落地」
只能说到「表、单入口、围栏与回滚都有用例钉住」，**不能说「改组已经会被记录」**。
`work_package_tiers` 的新行由 `030` 的 `AFTER INSERT ON issues` 触发器播种，
旧库由 `INSERT ... SELECT ... WHERE NOT EXISTS` 回填（幂等），两条路径都有用例。

### D17 事实装配的口径冻结（tasks 4.1a，2026-11-24 落地）

**（一）端口放在库侧、持 `&Connection`**

`store/coordination_facts.rs::CoordinationFactsPort`。与 `store::facts`（§8.1 授权事实装配）
同一形态：拿的是不可变连接引用，**类型上就写不进去**。4.1 要求「只读、不写库、不产生审计」，
用一句注释守住它比用类型守住弱得多——注释不会拦住下一个人加一个 `INSERT`。

不放在 `bod-core`：那里一旦能读库，「同一快照两次调用结果相同」这条就不再是结构保证。

**（二）现任主体 = 认领者，否则被指派者**

`issues.owner_id` 与 `work_queue.lease_owner` 是两条不同的事实：前者是「指派给谁」，
后者是「现在谁握着租约」。装配按「认领者优先、无认领时退到被指派者」定位主体。
退到被指派者不是补默认值：「指派了还没人认领」是常见状态，它的授权与并发占用**应当**
按被指派者来算。两类记录都没有时才是 `Unknown`（判不了）。

**（三）认领的身份是「队列键 + 租约令牌」**

`work_queue` 的主键是 `(company_id, queue_key)`，同一队列可以被反复认领——只靠队列键
无法区分「同一次认领」与「后来的另一次」。令牌由 `claim_in` 在 CAS 成功时递增，
所以 `claim_id = "{queue_key}#{token}"`。队列键的约定是 `issue:{工作包}`，
取自 `control_api` 的派工路径（生产代码，不是夹具）。

**（四）`Claim.claimed_generation` 取的是组装时刻的包侧代次——这是一条已登记的债**

`coordination.rs` 把该字段注释为「认领时代的工作包代次」，而库里没有留存认领瞬间的包代次
（这正是 1.11 登记的那条数据缺口：`work_queue` 的 `claimed_generation` 是**队列代次**，
即认领次数，同名字不同义）。装配取 `work_package_tiers.generation`（组装时刻值）并在此
写明时点。研判不读这个字段；读它的人必须知道它不是「认领那一刻的值」。
**不用队列代次冒充**：那会把「第几次认领」写成「第几代组织」。

**（五）组织代次读组级最大值，无行即 1**

`MAX(generation)`；没有组级行 → `Known(1)`。这是 `030` 定义过的初始状态
（初始代次 1 不落行），不是替缺失行补一个默认值——两者的差别在用例里：
「没有行」与「有行但读到 0」走的是不同分支，后者报 `UnknownValue`。

**（六）授权只认 `Dispatch`，撤权是水位**

研判问的是「能不能继续把活交给它」，库里与这件事对应的权限只有派工
（`Accept` 是验收、`ManageScope` 是改范围、`ManageBudget` 是管钱）。这条选择写进注释，
因为换成别的权限等于换了判定含义而不会报错。

`authorization_revocations` 是**水位**（主键是修订号，`principal_id` 为空表示公司级）：
`revoked_revision >= grant.revision` 即视为已撤。按 `grants.active = 0` 反推撤权是错的
——`020` 的头部已写明：停用只改 `active` 不 bump revision，拿它当撤权修订会**偏旧**。

有授权但都不覆盖本项目 → `OutOfScope`；一条授权都没有 → `Missing`。两者不可合并：
前者是「授权在、范围不对」，后者是「没有记录」。

**（七）预算维度由调用方给，上限缺行即 `Missing`**

`budget_limits` 的六种维度单位不可比（§11.1），装配方自己挑一个等于替调用方决定
「这个包受哪一维约束」——挑错了不报错，只会给出一个看起来合理的结论。
上限缺行 → `Missing`（没配 ≠ 不限），不会按 `u64::MAX` 或「无限」处理。

用量口径与 `UnitOfWork::usage_for_scope` 一致（不按 `state` 过滤：取消的预留写 0，
而 `risk` 行正是「结果未知」的占用，滤掉它会把待对账额度当可用）。

**（八）容量两级，占用口径不同，缺行即 `Missing`**

上限读 `budget_limits(dimension='concurrency')`：先主体级（`scope_kind='agent'`），
退到工作包级（`scope_kind='work_package'`）。两级都缺 → `Missing`。
占用分别数：主体级数「该主体在跑几个队列」，包级数「该包在跑几个队列」——
这两件事不能共用一个计数，否则包级上限会按整个主体的负载判饱和。
上限为 0 时零占用也算饱和：那是「不许跑」，不是「随便跑」。

**（九）依赖 blocker 原样带出**

`work_package_states.blockers` 装的是「这个包当前被什么挡着」（含「验证失败：…」），
不只上游依赖。装配原样带出（多条用「；」连接），不改写成「依赖未完成」——
与 D13 的两条附带口径、`UnmetCondition::justifies_regroup` 是同一条纪律的第三次应用：
**不许把未知改写成已知**。

**（十）诚实读数：4.1a 之后仍然过不去 A-T1**

> **同日更正（4.1b）**：本段写的「能力与独立性都返回 `Fact::Unknown`」只对 4.1a 那一刻成立。
> 独立性已在 4.1b 装出来（D18 一），能力仍装不出来且原因被核清为三条（D18 二）。
> 下面的推理与结论（A-T1 过不去）不变，缺项从两项收敛到一项。

四项事实（认领 / 授权 / 预算 / 容量）+ 依赖 + 代次 + 项目归属已可装配并有 14 条用例；
**能力与独立性返回 `Fact::Unknown`，它们不是「没写」而是「做不了」**：
`RequiredGuarantees`（这个包需要哪些执行保证）由 `capability_dispatch` 的调用方传入，
库里没有登记处；独立性要经「包 → 成果 → 接受」两跳，关联口径未定。

后果要说清：`resolve` 把这两项当必填，所以**当前任何真实快照都只会得到 `Pending`**，
A-T1/A-T2 仍然过不去，原因已从「没有装配代码」变成「两项事实没有库内口径」。
这条不是缺陷登记，是判定纪律的正常表现——拿默认值把这两项填成「够格」，
才会得到一条看起来绿的放行。

### D18 独立性口径冻结 + 能力事实的三条硬阻塞（tasks 4.1b / 4.1c，2026-11-24）

**（一）独立性：原计划的「两跳」是一跳，而且冲突只认一种形态**

D13 写的是「经 包 → 成果 → 接受 两跳」。逐表核对后发现两处要修正：

1. **一跳就够，两跳反而是错的。** `acceptances.work_package_revision` 存的就是
   `work_package_revisions.revision_id`，而那张表**直接带 `issue_uid`**。
   反过来经 `artifacts` 找包走不通：成果表（`artifacts`）只有 `project_id` / `kind` / `owner_id`，
   没有指向工作包的列——经成果找包只能拿标题或项目去猜，那不是关联，是编。
2. **冲突只认「自产自验」**（`actor_id = produced_by = 现任`），不认「现任评审过同伴的成果」。
   后者是委派给执行者的复核角色，把它算成冲突会让每个做过评审的人都不能继续执行本包，
   一次误判就是一次不该发生的移交。这条还有事实依据：`decide_acceptance` 的 I-51 守卫
   已经拦掉 agent 自批，所以库里能留下的「自己批自己」只有两类——**人类主体**写的，
   以及**绕过应用直接写库**留下的。本查询正是去发现它们（用例按第二种形态构造）。

配套三条边界：

- 范围取本包**全部修订**，不只当前修订。只看当前修订等于「换个修订号就把它洗白」。
- 一条当前验收（`superseded_by IS NULL`）都没有 → `Missing`。
  判据是「比对验收主体与承担者」，没有验收主体就没有可比对的对象——与依赖事实
  「没有状态行 → `Missing`」同一条纪律。**后果照实说：首次验收之前本事实判不了**，
  研判只能停在待决。若将来要区分「无记录」与「无冲突」，得给 `IndependenceStanding` 加变体，
  那会动 17 条既有用例的输入面，登记为待定项，**不在本轮改**。
- 批准者点得到、产出者点不到（`artifact_revisions` 缺行，该表没有删除路径）→ `Unknown`。
  报 `Independent` 就是把「查不到」写成「查过了没有」。

**（二）能力：不是「还没写」，是本库装不出来（三条独立阻塞）**

D13 把能力判成「可装配」，依据只有 `adapter_capabilities` 有 `level` 与 `expires_at_ms`。
那条判断只核了**声明**这一侧，没核三个问题，逐条核完全部答不了：

| # | 问题 | 库里的实情 |
|---|---|---|
| 1 | 这份声明是关于**现任**的吗？ | `adapter_capabilities` 的键是 `(adapter_id, adapter_version, capability)`；现任来自 `work_queue.lease_owner`，是 `claim_in` 的调用方给的**主体字符串**，既不指向 `members` 也不指向 `adapter_id`。`invocations.adapter_id` 只说明「这个包最近由哪个适配器执行」，那是执行环境，不是现任 |
| 2 | 本包**需要哪些**执行保证？ | `capability_dispatch::RequiredGuarantees` 由调用方传入，库里无登记处。`handoff_snapshots.level` 是「最近一次交接达到了几级」，不是「本包要求几级」——拿它当需求等于把历史当规定 |
| 3 | 判的是**哪一版**声明？ | `adapter_capabilities` 只有 `observed_at_ms` / `expires_at_ms`，且是 `ON CONFLICT ... DO UPDATE` 覆盖，没有任何「第几版」的痕迹。而 `Capability` 的三个变体**都带 `declaration_revision`**。拿 `observed_at_ms` 填它，与把 `work_queue.claimed_generation`（认领次数）当组织代次是同一类错误：同名字不同义 |

因此返回 `Fact::Unknown`（判不了），**不返回 `Missing`**：后者会让人以为「库里少一行、补上就好」。
两条可行路线，各自要动什么写在这里，**由人裁决**，装配层不自选：

- **路线 A：补口径（加表）**。新增「适配器能力声明修订」追加式表（`(adapter_id, adapter_version,
  capability, declaration_revision)`，现表退化为当前投影），再补「工作包所需保证」的登记处
  （或明确由某个上游在派工时写入）。代价：一条新迁移 + 两处写入路径；收益：
  `declaration_revision` 有真来源，能力可以像授权一样按修订比对。
- **路线 B：改类型**。承认库内没有声明修订，把 `Capability` 的变体改成携带库内确实有的
  观测时点与证据等级（`evidence_level`），由审计侧改为引用「判定所依据的观测时刻」。
  代价：改 `bod-core` 三个变体 + 17 条用例的构造成本；收益：不新增表，且不会再出现
  「带一个恒真/伪造的修订号」。
- 不选「按调用方传入的声明修订走」（那等于让调用方替读者宣布结论），也不选
  「所需保证为空即视作覆盖」（空集合恒真，正是本轮反复拒绝的那种假事实）。

> **同日裁决并落地**：选**路线 B + 换提问对象**，而且**不需要新增表**（D19）。
> 上面估的「两条迁移」是错的——缺的不是表，是把问题问对。

**（三）A-T1 的现状：仍然过不去，但原因收敛到一项**

4.1b 之后，认领 / 授权 / 预算 / 容量 / 依赖 / 独立性 / 代次 / 归属都可装配（20 + 1 条用例），
`assess` 的缺项**恰好只剩 `capability`**——这条由用例逐字断言钉住（多一项少一项都会红）。
所以在路线 A 或 B 落地之前，任何「研判跑通了」「A-T1 可以放行」的说法都不成立。

### D19 能力事实改形：不再假装有「声明修订」（tasks 4.1c，2026-11-24 裁决并落地）

D18 二留的两条路线，选了**路线 B + 换提问对象**，并且**没有新增任何表**——原先估的
「两条迁移」是错的：`handoff_snapshots.level` 与 `invocations.adapter_id` 都是已有写入路径的
真实记录，缺的不是表，是把问题问对。

**（一）类型改形（`bod-core::coordination::Capability`）**

```text
Sufficient  { adapter, observed_at_ms }   // 所需保证全部 supported 且未过期
Expired     { adapter, slot }             // 某槽声明已过期（expires_at_ms <= 判定时刻）
Insufficient{ adapter, missing_capability } // 声明在、未过期，但明确声明不支持
```

- **加 `adapter`**：能力不是主体的属性，是执行环境的属性。同一主体换执行环境重跑，
  旧结论不该继续成立；没有它，「够格」这句话说不清是关于谁的。
- **删 `declaration_revision`**：`adapter_capabilities` 是 upsert 覆盖，本库从来没有留过
  「第几版声明」。留着这个字段只能被填成 `observed_at_ms` 之类的假值——
  与把 `work_queue.claimed_generation`（认领次数）当组织代次是同一类错误。
  审计改引用 `observed_at_ms`：**一组依据都成立时取最旧那份的观测时刻**，
  因为结论的可信度受最旧一条限制。

**（二）三个问句，各自的答案从哪来**

| 问句 | 答案来源 | 缺了怎么办 |
|---|---|---|
| 现任在哪个执行环境里跑 | `invocations` 里该包修订最近一条的 `(adapter_id, adapter_version)` | 没有调用记录 → `Missing`（从没执行过，「它的执行环境」无从谈起） |
| 本包要求几级 | `handoff_snapshots` 里该包修订最近一条快照的 `level` → `RequiredGuarantees::for_handoff` | 没有交接快照 → `Missing`（现任不是任何一次交接的接续者，准入要求由派工方定、库里没记） |
| 声明是否覆盖 | `adapter_capabilities` 逐槽查，顺序照抄 `capability_dispatch::filter_reasons`（缺槽 → 判不了；过期先于等级；再看不支持/未知） | 缺槽或 `unknown` → `Unknown` |

两条硬边界：

- **不把「没有交接」当 L1。** L1 是「资料交接」这个**发生过**的形态，要求为空是它的定义；
  而「从未交接」是另一件事。把两者合并，等于用默认值把「没有依据」写成「不需要保证」——
  恰好会在「能力声明过期」触发的研判里给出最不该给的结论。
- **按 `slot().as_str()` 查槽，不是 `guarantee.as_str()`。** `Guarantee::SessionRecovery`
  的槽名是 `recovery`，它自己的名字是 `session_recovery`（`CapabilitySlot::as_str` vs
  `Guarantee::as_str`）。查错名字不报错，只会每次都「查不到声明」→ 每个 L3 包都装不出能力，
  而且看上去像数据没配。这条是 4.1c 写用例时实际撞到的，写在方法文档里。

**（三）影响面与读数**

- `Capability` 三个变体改了 `coordination.rs` 里 4 处构造（17 条用例中的 3 条断言面），
  改完 `cargo test -p bod-core coordination` **17/17**。
- 装配侧 `store/coordination_facts.rs`：新增 `capability()`；请求新增 `now_ms`
  （**装配不读系统时钟**：过期判据必须与调用方看到的时刻一致，否则同一次运行里的两份结论
  会互相矛盾且无从解释）。
- 用例 **28/28**（20 + 8 条能力用例），其中 `known_rows_produce_known_facts` 现在断言
  **缺项为空**且分支为 `local-revalidate`——装配端口第一次能装出全 `Known` 的快照。
- **诚实边界**：这只是「用例里能构造出全 Known」。真实库上能否如此取决于有没有
  `invocations` 与交接快照行；**没有交接记录的包，能力永远判不了**（`Missing`），
  于是研判只能停 `Pending`。A-T1 能否过仍要 6.4 在真实夹具上验证，本轮不声称。

### D20 提交层的四道围栏与「同事务留痕」的位置（tasks 4.2—4.4，2026-11-24 落地）

**（一）四道围栏，各自的事实来源**

| 围栏 | 比对什么 | 当前值从哪来 |
|---|---|---|
| 组织代次 | `expected_generation` | `latest_generation()`（D16 已定） |
| 证据修订 | `evidence_revision` 不得**早于**触发缺口的 `last_seen_revision` | 缺口行本来就记着「最后一次看到它是哪一版」——不需要新表 |
| 业务修订 | `PackageAssignment::expected_revision` | `work_package_tiers.revision_id`（与 `ensure_current_revision` 同一列同一语义） |
| 当前授权 | 提交者此刻的派工权 | `CoordinationFactsPort::dispatch_standing`（研判那边的同一口径开一个窄口） |

两处**明确不选**的做法：

- **不把授权围栏交给调用方的复核闭包。** 闭包可以写成 `|_| Ok(())`，那样「重验」只是一句话，
  A02 的「撤权即时生效」就没有落点。闭包仍然保留（它承担预算与业务侧的自定义复核），
  但授权这一条由库层自己读。
- **不在 `generations` 里另写一条查 `grants` 的 SQL。** 两处对同一件事给出不同结论才是真缺陷；
  所以只把 `authorization()` 的口径对外开一个窄口（`dispatch_standing`），不复制判定。

围栏只作用于**要写**的路径：重放（`Replayed`）与无差量（`Continuing` / `Blocked`）不写任何行，
对它们要求「证据要新、授权要有效」会把「这件事已经办过」答成「你不能办」。

**（二）修订围栏的作用域，以及它守不住的那一段**

`work_package_tiers.revision_id` 由**上一次改组**写入，从未改组过的包读出来是 `NULL`。
因此：库侧指针为空 → 放行（没有可被改旧的指针，拒绝它会让第一次改组永远提交不了）；
指针非空且与声明值不等 → `GENERATION_REVISION_DRIFTED`。

它守得住的是「另一次改组已经推进过这个包」，守不住的是「有人新增了一份工作包修订、
但没有走改组」——那种过期要等跨域「事实修订」口径统一（4.1c 记的那笔债）才判得了。
这条限制写在这里，免得把「有围栏」读成「所有过期都能拦」。

**（三）为什么要有 `commit_regroup_with_run`，而不是「先 commit 再 record」**

被拒时两个方向相反的要求同时成立：权威状态**一行不写**，运行记录**必须有**。
只有保存点能同时做到——`ROLLBACK TO` 丢掉业务写入，事务本身继续活着写记录。

记录写在**保存点内**（成功路径）。若写在 `RELEASE` 之后，记录失败时业务写入已经出了保存点，
就只剩「请调用方记得出错别 commit」这条靠自觉的约束——而那正是 4.4 要堵的东西。
于是：成功路径上「业务写了但记录没写成」不可能留下来；被拒路径上则相反，
业务回滚、记录留下。

**（四）哪些失败算「被拒」，哪些不算**

`is_rejection` 只认 `StoreError::Generation(_)`：它的每个变体都在说「这份差量现在不能写」，
处置是「重读事实后重规划」。IO / SQL / 事实装配是故障，处置是「修环境」。
两者混成一档的后果很具体——之后读证据的人会把「库坏了」读成「建议过期」，
而没有任何一行能纠正这个误判。所以故障**不留** `rejected` 记录，用例
`infrastructure_failures_are_not_recorded_as_rejections` 把这条钉住。

`RunError`（分支与规划次数矛盾、`run_id` 重复）会让**整条事务失败**，包括已经写好的业务行。
理由：「业务写了但没有合规的记录」正是 4.4 禁止的状态；宁可整条重来。

`TriggerReason`（十种「为什么现在要研判」）与 `TriggerKind`（五种「运行来源」）仍然分开给，
不互相映射（D12 三）。4.4 的做法是：`RunContext.trigger_kind` 取后者，前者的取值只进研判结论。

**（五）读数与边界**

`store::tests::generations` **21/21**（12 既有 + 9 新增）；全量 **1691/0**（55 个测试二进制）；
`migration-check` 28 脚本 / 76 表；`reach --check` 新增不可达 0 / 退化 0；`openspec` 22 passed；
G-50 PASS；fmt / clippy `-D warnings` clean。**没有新增迁移**（四道围栏用的都是已有的列）。

边界：提交层有了唯一入口，但**它的调用方只有用例**。CLI/控制面入口未接（4.5），
所以「改组已经会被记录」这句话现在仍然不能说；`reach` 里 `collaboration_plan` 的「已接线」
依旧是类型引用造成的口径假象，基线未更新。

### D21 规划候选的来源，以及「判不了」必须能说出口（tasks 4.5a，2026-11-24 定）

**（一）为什么这一条要先定**

`ReorgPlan::plan` 要一份 `ReorgCandidate` 列表。列表从哪来，库里原本没有口径；
不定就接命令层，接上的是一个只能靠调用方手填候选的入口——那种入口在真实库上
永远走不到「移交」，而它的测试会一直绿。这一节把来源与各项事实的口径冻结下来，
4.5b（命令层入口）才有东西可接。

**（二）枚举源：`project_members`（`active = 1`），不是 `members`，也不是 `grants`**

- 不是 `members`：那是**公司级身份**。「在公司里」不等于「能接这个项目的工作」，
  拿它枚举会把整个公司的人都算成本项目的候选。
- 不是 `grants`：许可是**过滤项**。从许可见枚举，会把「派工许可还在、项目成员资格已撤」
  的主体算成候选——而撤销路径（`store::revoke`）正是先后撤两者，中间那一瞬就是这个状态。
- `project_members` 是库里唯一「某主体在某项目里」的表达，撤销有 `active` 与修订号可查，
  与研判侧 `StageFactsPort::members` 读的是同一张表、同一个条件。

**（三）四类事实：三项复用研判口径，一项没有来源**

| 事实 | 口径 | 缺依据时 |
|---|---|---|
| 授权 | `CoordinationFactsPort::authorization`（`Dispatch` + 撤权水位） | 一条授权记录都没有 → `Missing`；越界/撤权 → 明确不合格 |
| 容量 | 同 `capacity`（agent 上限优先，退回工作包上限；两个分支分别数占用） | 没有并发上限行 → `Missing` |
| 独立性 | 同 `independence`（自产自验一跳，取本包全部修订） | 一条当前验收都没有 → `Missing` |
| 能力 | **没有库内来源** | 恒 `Missing` |

能力那一行是本节的结论，不是遗漏：`invocations` 有 `adapter_id` 却**没有主体列**，
`agent_org_metadata` 只有汇报线，`adapter_capabilities` 没有主体维度。能凑出来的只有
「这个人在别的包上用过哪个适配器」——那是推断不是事实，与「不拿 `adapter_capabilities`
反推适配器」（D18 二）是同一条纪律。因此装配侧不写这条查询，直接报 `Missing`。

**（四）`ReorgCandidate` 的字段改三态：`bool`／`Vec` 说不出「判不了」**

原结构是四个两态字段，折叠方向只有两个，而两个都会说出假话：

- 折成「不满足」⇒ 结论是「没有满足能力/授权/容量/独立性的候选」。真相是**判不了**，
  处置是补依据而不是放弃交付；这句话还会让人去查一个不存在的问题（「谁不合格？」）。
- 折成「满足」⇒ 把没核过的人选上去。一次未经核验的移交比一次阻塞贵得多：
  它已经写下了新修订、走了组织代次。

所以每一项改成 `Fact`，`meets` 改成三态结论 `Eligible / Ineligible{reason} / Undetermined{fact}`，
选择规则（`choose`）随之变成三条：有 `Eligible` 就按字典序取第一个（判不了的人不参与竞争，
不改写选择规则）；一个 `Eligible` 都没有但有人判不了 ⇒ `Blocked` 并在原因里点名
「谁缺哪一项」；全都明确不合格 ⇒ 才说「N 个候选都明确不合格」。

**（五）删掉 `assigned_elsewhere`**

原字段「已在别处满载」与容量是同一件事的强弱两种说法。装配侧唯一可用的口径是
`budget_limits` 的并发上限（`capacity`），另给一个「有没有在别处跑」的布尔值，
只会让两个判断在边界上互相打架（有上限行说「还有余量」、无上限行说「已在别处」）。
两个布尔值一旦同源，第二个就只是第一个的复述。

**（六）代价，照实写**

1. **能力缺口驱动的移交在装配侧恒为 `Blocked`**：要求非空 ⇒ 候选能力 `Missing` ⇒ 判不了。
   这不影响另外三类（授权/独立性/无现任）驱动的移交——那里 `required_capabilities` 为空，
   能力不参与判定。空要求不是「已覆盖」，是「本次没有能力要求要核」，两者在
   `eligibility` 里是两条不同的分支，用例各钉一条。
2. **`project_members` 只有撤销方，没有授予方**：全仓 `INSERT INTO project_members`
   只出现在用例夹具里，生产路径只有 `store::revoke` 的 `SET active = 0`。
   所以在纯 CLI 操作出来的库上，候选列表恒为空 ⇒ `Blocked{候选列表为空}`。
   这是真话，不是缺陷掩盖：要让移交真实发生，先得有「授予成员资格」的写入路径（B3 的范围）。
3. **无授权记录 = `Missing`，不是「明确没权限」**：这是研判侧既有口径，这里照抄。
   后果是「授权授予路径没接上」的库上，候选人人是「判不了」而不是「都不合格」。
   两者都要人工补数据，但补的东西不同（前者补授权行，后者补另一个候选人）。

**（七）读数**

`store::tests::coordination_facts` **36/36**（28 条既有 + 7 条新增：枚举源与顺序、能力恒 `Missing`、
授权四种投影、容量按主体自身占用、独立性缺验收与自产自验两侧、未知包报错；
另把只读边界用例从 7 张表扩到 8 张，并在同一循环里调候选装配——它是既有用例，不另计数）；
`collaboration_plan` **32/32**（27 条既有 + 5 条新增：判不了不被说成不合格、判不了不参与竞争、
无能力要求时不看能力、有要求且判不了则阻塞、全都明确不合格才那样说）。
全量 **1703/0**（55 个测试二进制），比上轮多 12 条（7 + 5）。

### D22 命令层入口：什么由库给、什么必须由调用方给（tasks 4.5b，2026-11-24 落地）

**（一）入口形状：一个命令跑完四步**

`bod coordination regroup`：装配 → 研判 → 规划 → 提交。前一步用只读连接，提交在**一个**
事务里（保存点保证业务写入与运行记录同生共死，D20 三）。

为什么必须是一个命令：研判定在事务外，提交要在事务内做复核。拆成三个命令，就会有人把
「研判时说的」当成「提交时的」，中间隔着的证据修订与授权变化没有任何地方能发现。
另有一条现实理由：`ActionWiring` 说「下游有没有可执行入口」，没有入口时它只能一直标
`DownstreamUnwired`，而那格诚实了三年也仍然是一句「做不到」。

**（二）七项必须由调用方给，且每一项都有「为什么不能替它挑」**

| 参数 | 为什么必须由调用方给 |
|---|---|
| `--package` / `--revision` | 研判针对**某一版**工作包，不是「这个包」；`WorkPackageRef` 就是这个意思 |
| `--next-revision` | 规划不生成标识（「生成标识就不纯了」），提交要把它落到包侧指针 |
| `--evidence-revision` | 运行记录与证据围栏读的都是它；早于缺口 `last_seen_revision` 会被拒 |
| `--budget` | 六种库存维度单位不可比（§11.1），替它挑一维等于替它决定「受哪一维约束」；挑错不报错，只给一个看起来合理的结论 |
| `--trigger` | 十种「为什么现在要研判」，只进结论的回声（D9 纪律 2） |
| `--run-trigger` | 五种「这次运行谁发起」，与上一项**值域不同、不互相映射**（D20 四） |
| `--gap` | 组级代次行的复合外键；缺口不存在就没有代次可写 |
| `--in-flight-runs` | 决定释放与拆包能不能做；库里没有这件事的单一权威口径（`runs` 与 `invocations` 的终态集合不同），**不默认成 0**——默认 0 是「假设没有在途」，正是不安全的那个方向 |

`--gap` 用五段冒号写法（`主体类:主体:规则修订:触发来源:窗口`），另开
`bod coordination gaps` 只读列出该包还开着的缺口并给出可直接粘贴的写法。段内不得含冒号：
允许的话「五段」会变成四段或六段，而错误会拖到写库那一刻才暴露。

**（三）由库给的，不另写 SQL**

- 现状与七项事实：`CoordinationFactsPort::assemble` + `TaskAssessment::assess`；
- 候选与范围键：`planning_candidates` → `PlanningCandidates{project_id, candidates}`，
  `ReorgInput::scope` **必须**取其中的 `project_id`（D21 二）；
- 能力要求：研判说「能力不满足」时，失败的那个槽名（`Capability::{Insufficient, Expired}`）
  就是 `required_capabilities`；别的缺口给空列表——空不是「已覆盖」，是「本次没有要求要核」；
- 现任：`snapshot.incumbent.claim` → `Fact<String>`；判不了就不移交（D22 六）；
- 代次 CAS 值：默认 `snapshot.generation`（与 `latest_generation` 同一条 SQL 的口径）；
  调用方可用 `--expected-generation` 声明「我规划时看到的是哪一代」，见（九）。

为此把 `read_connection` 之外开了一个窄口 `SqliteStore::coordination_facts()`：
命令层拿不到 `&Connection`，只能拿到「类型上写不进去」的端口。否则命令层自己写 SQL，
研判与提交就会看两套口径。

**（四）`planning_calls` 必须真的是调用次数**

新增 `ReorgPlan::settle_without_planning`：不需要规划的分支（直接处理 / 局部重验 / 待决 /
补证 / 暂停）先定结论，`planning_calls = 0`；只有请求调整才进 `plan`，记 1。
不做这一步，命令层只有两个选择——一律调规划后记 0（假话）或记 1（被库层 CHECK 拒，
`request-adjustment` ⇔ `planning_calls >= 1`），两条都不行。

**（五）退出码与「失败路径也有记录」**

命令退出 0 表示「这次运行跑完并留下了记录」，**不表示改组成功**。三种结论都写
`coordination_runs`：`not-committed`（不调整 / 改不了）、`rejected`（围栏拒）、
`committed`（落成新一代）。要不要做下一步看输出里的「结论」与 `commit_outcome`。
真正的命令失败（库打不开、包不存在、缺口键格式错）才是非零退出。

**（六）`current_assignee` 改成 `Fact<String>`**

原来是一个 `String`。命令层拿不到现任时只能填空串或占位符，而那句占位符一旦真的走到
移交，就成了「把职责从 `""` 移交出去」——组织代次行会记下它，后来者只会读到「某人被换掉了」。
改成 `Fact` 之后：拿不到 ⇒ `transfer` 直接 `Blocked`（「不知道换掉的是谁，就说不清把职责交给谁」），
增援路径仍可继续（它不动现任），但说明里写「现任不变（库里既没有认领也没有指派记录，说不出是谁）」。
这也是 `transfer` / `release` 的入参从 `input` 里各自推导改为由 `transfer` 判一次的原因。

**（七）首条真人路径真的落成一次改组**

`crates/bod/tests/coordination_cli.rs::a_confirmed_candidate_produces_a_real_transfer` 跑真实
二进制：候选有派工授权、容量未饱和、独立性可判（本包有一次**别人**批的验收）⇒ 移交提交成功——
组级行第 2 代（`delta_kind=transfer`、`candidates=agent-beta`）、包侧代次 2、包侧修订
`issue-1-r2`、缺口 `resolved`、运行记录 `committed` 且代次 `1→2`。

**前提照实写**：夹具里七项事实都有行（`invocations`、交接快照、两项能力声明、验收、
并发上限、无阻塞、预算上限）。真实库缺任何一项时，另外两条用例才是常态：
依据不足（`pending`）与候选判不了（`request-adjustment` + 阻塞）。同一条命令在
两种数据状态下给出不同结论，**都是对的**——所以「改组现在能不能成」这个问题，
答案在数据里，不在「入口接没接」上。

**（八）`ActionWiring` 随之翻档：`RequestAdjustment → Wired`**

边界写在枚举的文档里：「可执行」不等于「一定成功」。请求调整的下游现在有入口，
但候选判不了 / 候选为空会让它给出阻塞结论——那是数据缺口，不是接线缺口。
改判依据是运行记录里的 `commit_outcome`，不是这一格。

**（九）代次 CAS 值可以是「调用方声明」（tasks 6.1，2026-11-24 补）**

（三）里原写「CAS 值取 `snapshot.generation`」。这在只跑一次时没问题，但它把两件不同的事
压成了一个值：

- **研判**要看**现状**——拿过期事实去研判，分支本身就会判错；
- **CAS** 比的是**规划者做判断时看到的那一版**——那是只有调用方才知道的事。

压在一起之后，「我按第 1 代规划，期间别人改组了」在命令层无法表达：命令总是拿刚读到的
当前代次去提交，于是提交必然通过，D06 的「旧代次结果不能写入当前有效结果」只能退回库层测
（`commit_regroup` 传旧值），那不算端到端。

因此加 `--expected-generation <n>`：给了就把它当 CAS 值交给库层那道围栏
（`expected != current` → `StaleGeneration`），不给则维持 `snapshot.generation`。
四条约束：

1. **只增加拒绝**。围栏本身一行未改；声明值小于当前值被拒，**大于当前值同样被拒**
   （`!=` 而不是 `<`），所以它不是「抢先把代次调高」的入口。
2. **`0` 在参数解析阶段就拒**。代次从第 1 代起（`latest_generation` 无行时按 1 解释），
   声明 0 必然判 stale，而报错会写成「规划时是第 0 代，当前是第 1 代」——
   把参数错误说成「代次变了」。宽度不对的错误比不说还坏。
3. **输出里单独一行**「代次声明：第 n 代（调用方给的 CAS 值；库层提交前读到的是第 m 代）」，
   JSON 加 `generation_declared`。不给这一行，「提交被拒」与「代次没动」在终端上长得一样。
4. **不提供 `--as` 那类改写主体的参数**（仍按本机账户认人）：代次可以声明，因为它只是
   「我看到的是哪一版」，事后可被库层用真实代次否掉；主体声明一旦放开就无法被任何东西否掉。

**（十）待决分支也必须给依据，否则「返回缺口」只是句空话（tasks 6.3，2026-11-24 补）**

（八）之后，文本输出有「缺口类别：{unmet}」，但那一行只在 `RequestAdjustment` 分支存在。
待决（`pending`）压根不是「哪一项不合格」，而是「判不了」，于是它的回话只有一句
「研判待决：依据不足或需人决定，不在缺依据时编差量」——**读的人无法知道卡在额度、
能力还是依赖**。P01 要求「候选不足与超出委任额度**返回缺口**」，一个说不出缺在哪的回话
不算返回了缺口（证据：同一屏上「额度耗尽」与「能力判不了」逐字相同）。

因此加一条纯增输出：文本多一行「研判依据：claim=…；capability=…；authorization=…；
independence=…；capacity=…；dependency=…；budget=…」，JSON 多一个 `basis` 数组。

三条取舍：

1. **不打分了再打**：只输出 `Assessment.basis`，不在命令层重算。重算会得到第二份会漂的结论。
2. **给全量而不是只给不合格那一项**：读的人需要看到「前面几项是查过的」，
   否则「依据里只有 budget」会被读成「其他项没查」。
3. **不改变任何判定与写入**：这是输出，不是新的判据；`basis` 本来就在 `Assessment` 里，
   只是此前只被库层用例读过。

**（十一）`RevalidationScope` 必须有出口（tasks 6.4，2026-11-24 补）**

`Assessment.next` 的 `LocalRevalidate { scope }` 里带着 `package` / `group`，
但命令层此前一个字节都没输出它。后果不是「少一行提示」，而是 A-T1 要断言的
「直接重验**受影响目标**」与「依赖覆盖不足则**扩大复核**」在输出上完全同形——
两条处置不同的结论，读数一模一样。

补法同上一条：文本一行「重验范围：package（只碰这个包）/ group（依赖覆盖不足，要扩大复核）」，
JSON 一个 `revalidation_scope`（非这一支时为 `null`）。**只在局部重验那一支出值**，
不给其他分支补默认值：给 `direct-handle` 编一个 scope 就是把不存在的判定写成事实。

### D23 验收 / 认领命令层不属本 Change——它是切片 1 欠的前提（2026-11-24 判）

**问题**：`tasks.md` 1.11 与 6.4 第三项都卡在同一件事上——没有「成果验收的命令入口」。
上一轮我在两处把它写成「**B4 的另一半**」，这句**是错的**，先更正：B4（v134 报告 §六 阶段 B
的「项目协调（app）」）指「装配快照 → 选分支 → 提交前 CAS」，正是本周期的第 4 组、已落完
（4.1a—4.6）。B4 从来没有包含验收命令。**准确的说法是：缺的是切片 1（p1 单执行者交付）
欠下的执行生命周期命令层**。

**核实过的事实**（都跑了命令，不是印象）：

| 事实 | 命令 / 读数 |
|---|---|
| `bod` CLI 没有认领 / 派发 / 验收命令 | `crates/bod/src/main.rs:300—477` 的分发只有 `config`、`smoke`、`fault-matrix`、`verify-index`、`perf`、`observe`、`coordination`、`tier`、`tracking`、`sources`、`adapter`、`conformance`、`handoff` 十三类，无 `claim` / `dispatch` / `accept` |
| `accept()` 的命令层零命中 | `grep -rn "AcceptRequest" crates/bod/src crates/bod/tests` → **0**；全仓 16 处引用全在 `bod-app` |
| 唯一「先鉴权再验收」的组合**没有任何外部调用方** | `ControlApi::accept_revision` 是 `authorize(Permission::Accept)` → `artifact_acceptance::accept` 的完整路径；`grep -rn accept_revision --include=*.rs crates apps` → **只在 `control_api.rs` 出现 2 次**（定义 + 自身用例），无外部调用方。`control_api` 模块整体被 `crates/bod/src/smoke.rs` 与 `bod-app::fault_matrix` 引用，但这两处调的是别的流程（派发 / 预算门），**都不调 `accept_revision`** |
| p1 自己只做到库层 | 归档切片 `2026-11-20-p1-single-executor-delivery/tasks.md:47` 的证据是 `cargo test -p bod-app delivery_verification`：「`accept_delivery` 复用 P0 `artifact_acceptance::accept`」——是**库函数被另一个库函数复用**，没有任何一条任务要求命令入口 |
| proposal 把命令层当成了既存前提 | `proposal.md` 的 Impact：「本 Change **不新增 HTTP 路由**（切片 2 的入口在切片 1 的命令层之上）」——它假设切片 1 的命令层已经存在，而这个假设不成立 |

**判定：不做，登记为上游依赖。** 三条理由，每条都能被反过来检验：

1. **主题无关**。P9 是「组织代次与缺口驱动的改组」，验收是「一次交付的收尾动作」。
   把验收命令塞进来，等于在一个讲代次的 Change 里顺手开一条执行生命周期的主干——
   P10 起每个切片都要依赖它，它的参数面（谁批、按什么策略批、binding 五项谁来给）
   会被 P9 的上下文钉死，后面很难改。
2. **它自己就带三个未决决策**，不是「加一个子命令」那么轻：
   ① `AcceptancePolicy` 从哪来——它在 `control_api` 里是**入参**，全仓没有「策略从配置读」的
   路径，任何入口都得先定这件事（读 `config_revisions`？按项目给？）；
   ② 主体授权口径——`Permission::Accept` 与「不得自批」（`SelfApprovalDenied`）怎么在
   CLI 的参数面上表达成「不接受调用方声明的身份」；
   ③ binding 五项（工作包修订 / 输入基线 / 制品修订 / 验证规则 / 目标环境）由谁给、
   能否从库里推——推错就是把验收绑到错的东西上。
3. **做了它就是为勾条目造入口**。1.11 与 6.4 会因此变绿，但那两条绿的含义是
   「我们为了让自己能勾，先造了一个玩具入口」。这正是 3.1 那条教训（把缺事实源说成
   「成本最小的下一步」）的同类错误，只是换了个方向。

**代价如实记**：1.11 与 6.4 第三项在可见的将来都勾不上。1.11 的三条 B 类守卫
（`artifacts.accepted_revision` 两支、`acceptances.superseded_by`）仍然只有写者没有读者，
`031` 仍然不建。这意味着「旧代次的迟到验收不能推进当前状态」这条不变量在**命令层**没有证据，
只有库层的 `StaleRevision`（1.9 覆盖）与 `upsert_work_package_state` 的修订比对。

**下次谁来做，从这里接**：先建「认领 → 派发 → 验收」三个命令（或一个 `bod work` 子命令族），
把 `AcceptancePolicy` 的来源定成配置项并在 `config schema` 里可见；然后再回来做 1.11——
那时 `031` 的「认领时看到的代次」才有写者（认领命令）与读者（验收命令），两条都在。

### D24 3.4 判定：不建「移交意图」表，采纳侧已落、意图侧无提交方（2026-11-24 定）

**规格原文**（`docs/bod智能体协作与可验证交付技术架构规格-v1.3.4.md:317`）：
「执行者提交移交意图，字段包括工作包、当前代次、预期修订、缺口、已完成事项、证据引用、
未决副作用、建议能力与幂等键。宿主记录待评估状态；若无合格接手者则保留未决责任并显示
阻塞原因……采纳时在同一事务更新职责、租约、预算预留与派发意图；已发生费用留在原账目。
处理旧请求或迟到回调必须检查代次。」

**我上一版的判断要修正**：上一轮我在这条任务里写「倾向判合并」，理由是九字段有六项已被
`RegroupRequest` 覆盖。深查后**这条对一半**：**采纳侧**确实已经落地（见下表），
但**意图侧不能合并**——规格的第一个词是「**执行者提交**」，而本库没有任何执行者侧入口
（D23），且九字段里的「已完成事项 / 未决副作用 / 建议能力」只有执行者自己知道，
宿主代填就是编。把意图压进一次提交的参数里，等于把「谁提的」这件事从系统里删掉。

**库里已有「意图」的正确形态先例**：`takeover_intents`（`009_takeover.sql`，P2 的持久交接意图）
就是**独立持久对象** + **幂等键**（`takeover_key`：同键同内容复用、同键不同内容拒绝）
+ **阶段枚举** + **乐观版本**。它证明这个库对「意图」的既有答案是「一张带幂等键的表」，
而不是「一次提交的参数」。所以 3.4 的正确形态不是「不建表」，而是「**现在建不了**」：
缺的是提交方，不是表结构。

**（一）九字段逐项对照**（对着 `store/generations.rs` 核过）

| §3.1 字段 | 现状落点 | 判定 |
|---|---|---|
| 工作包 | `RegroupRequest.packages[].issue_uid` | 覆盖 |
| 当前代次 | `RegroupRequest.expected_generation`（同时是唯一的代次 CAS 围栏） | 覆盖 |
| 预期修订 | `RegroupRequest.packages[].expected_revision`（修订围栏） | 覆盖 |
| 缺口 | `RegroupRequest.gap: GapKey`（组级行复合外键，必须真实存在） | 覆盖 |
| 证据引用 | `evidence_revision` + `RegroupRecord.delta_digest`（差量摘要，正文不进库） | 覆盖 |
| 已完成事项 | 无 | **不覆盖**：`attempts` / `invocations` 记的是「跑了什么」，不是「做完了哪几项」的自述；宿主从执行记录反推就是替执行者总结 |
| 未决副作用 | 无 | **不覆盖**：`effect_reconciliation` 在 6.7 里判为孤岛、入口未接 |
| 建议能力 | 无 | **不覆盖**：4.5a 已确认候选能力无库内来源，恒 `Missing` |
| 幂等键 | 无显式键；同缺口重复提交 → `CommitResult::Replayed` 复用原代次（D09） | **语义等价、机制不同**：幂等性来自缺口键 + 代次不动，不是来自一张带唯一键的意图表 |

**（二）四态对照**

| §3.1 状态 | 现状 |
|---|---|
| 待评估 | `assess` 给出 `pending` / `request-adjustment`；**没有落成状态列**，只在 `coordination_runs.branch` 留下这一轮的结论 |
| 已采纳 | `commit_outcome = committed` + `organization_generations` 一行 + `work_package_tiers` 包侧行 |
| 待决（无合格接手者） | `CommitResult::Blocked` → `commit_outcome = not-committed`，缺口保持 `needs-*`（不静默丢弃） |
| 已驳回 | **无对位**：`commit_outcome = rejected` 只写运行行，不进任何业务表 |

**（三）判定：不建 `031`，三条理由各自可反驳**

1. **建表只有宿主编造的写者**。没有执行者入口，表里的行只能由宿主代填；那与 4.1c
   「定不出库内口径就如实记装配不了，不硬装」是同一条纪律，只是从读侧换到写侧。
2. **三项字段填不进真值**（上一张表已逐项说明）。存一列永远为空的「已完成事项」，
   比不存更糟：它让后来的读者以为「这个字段没人填」是操作疏忽，而实际是**没有来源**。
3. **「采纳时更新预算预留」与 A01 冲突**。`raising_the_tier_does_not_add_budget`（5.3）
   与 P01 两条用例钉的都是「改组只改分工，不改预算归属」；照 §3.1 字面做会推翻它们。
   另两件副作用（租约、派发意图）在本库**没有写入路径**——`commit_regroup` 全文件不碰
   `leases`、不写 `outbox_deliveries`（P01 断言以 `outbox_deliveries = 0` 为据）。
   这不是「没做完」，是「按现在的结论不该做」；要改结论得先改 A01。

**（四）3.5 因此只到 3/4**

- ① 无合格接手者 → 待决且保留未决责任：`p01_a_candidate_shortage_returns_the_gap_and_expands_nothing`
  与 `p01_an_exhausted_quota_is_pending_and_never_raises_it` 覆盖。
- ② **费用留在原账目**：2026-11-24 补在成功路径上——`a_confirmed_candidate_produces_a_real_transfer`
  现在断言额度行数、项目额度值、`reservations` 行数、`ledger_entries` 行数四项在移交前后不变。
  **为什么必须补**：P01 两条只钉阻塞/待决一支，改组没发生，账目当然不动；那种断言对一个
  「移交成功就重置预算」的实现同样成立，是恒真证据。
- ③ 旧代次迟到**回报**只作历史：`d06_a_stale_generation_cannot_write_after_a_transfer`
  只覆盖「迟到**提交**被拒」，没有覆盖「迟到**回报**」（回报要先有回报入口——同 D23）。
  **2026-11-24 复核更正**：这条早先记成「只缺入口」，不准确。库层的迟到守卫在
  `upsert_work_package_state` 的第一行 `ensure_current_revision`（`store/generations.rs:347—367`
  只读 `work_package_tiers`），**在写任何行之前就返回 `StaleRevision`**——所以迟到回报是被
  **丢弃**，不是「留存为历史事实」。规格 R3-S1 的后半句因此**无载体**，即使补出回报入口
  也仍然缺一张留存的表。详见 D25 缺口 ①。
  **2026-11-24 裁决（丙）**：不加留存表，规格已收窄为「拒绝即止、不宣称留存」，
  本条第三项随之由「欠账」变**范围外**（`tasks.md` 6.4 与 `proposal.md` Non-Goals 同步）。
- ④ 同一缺口同差量重放不产生第二次代次：`the_same_input_triggered_twice_adds_no_generation`（D09）
  与 `replaying_the_same_gap_reuses_the_generation_instead_of_advancing`（1.9）覆盖。
  **2026-11-24 更正口径**：原文写「同一**意图**重放」——没有意图对象可重放，R8 已据此收窄
  （D25 缺口 ③），规格改称「同一缺口在同一差量上重复提交」。

**（五）1.11 / 3.4 / 6.4-第三项是同一件事的三个面**

三条未勾项的上游原因一致：**本库没有执行者侧入口**（无认领、无派发、无验收、无回报）。
以后不要分头修：先做那条命令层（D23 末尾给了起点）。
**但 6.4 第三项不止缺入口**——D25 查出即使有入口也留不住那条回报（见 D25 缺口 ①），
所以它比 1.11 / 3.4 多欠一件事：回报的留存载体。

**（六）对 delta 的后果：R8 已据此收窄（2026-11-24，D25 裁决乙）**

D24 的三条理由直接决定了 delta 不能主张「主动移交意图」。落法是：`spec.md` 的 Requirement
从「主动移交只改分工不改预算归属」改名为「组织调整只改分工不改预算归属」，移出「接受执行者
提交的移交意图」「租约 / 预算预留 / 派发意图」「同一**意图**重放」三处，保留三条有落点的 MUST；
`proposal.md` Non-Goals 新增一条登记理由与代价。**3.4 因此从「未完成的条目」变成「明确不在
本 Change 的条目」**——它仍然不勾，但性质变了：不再是欠账，是范围外。

### D25 规格 delta ↔ 任务 ↔ 证据对照：归档前必须先看清的七件事（2026-11-24 核）

**为什么要在归档前做**：`openspec archive` 会把 `specs/adaptive-collaboration/spec.md` 的
ADDED Requirements 同步进 `openspec/specs/`。这份 delta 写的是**能力要求**，而 tasks 里有 7 项
未勾——如果某条 MUST 根本没有落点，同步进去就等于把未实现的要求写成现行规格，之后谁读
`openspec/specs/` 都会以为它成立。所以逐条对一遍：**8 条 Requirement / 18 个 Scenario /
逐子句的 MUST**，落点只认真实用例名（`cargo test` 里的 `fn` 名）与库层约束，不认任务勾选。

**怎么核的**：`sed -n` 读 spec 全文 → 每条 Requirement 拆出 MUST 子句与 Scenario →
在 `crates/bod-app/src/store/tests/*`、`crates/bod-app/src/collaboration_plan.rs`、
`crates/bod-core/src/{coordination,compute_tier}.rs`、`crates/bod/tests/{coordination_cli,
coordination_e2e,d08_tier_trail,tier_cli}.rs` 里按 `#[test]` 取 `fn` 名 →
对不上就再读实现确认「是真的没有，还是名字对不上」。

**表 A：8 条 Requirement 的落点**

| # | Requirement | 主要 MUST | 落点 | 判定 |
|---|---|---|---|---|
| 1 | 缺口按逻辑键去重且有五态 | 六元组逻辑键 / 同键复用只前进 / 五态 | `GapKey` + `029` 主键与 CHECK；五态枚举 `store/gaps.rs:54`；`same_key_twice_keeps_one_row_and_only_advances_last_seen`、`new_window_creates_a_second_row_and_supersedes_the_old_one` | 全覆盖（S1、S2 各一条） |
| 2 | 缺口关闭必须绑定证据修订 | 只在有证据修订时置已解决 / 持久化引用 / 缺依据拒 / 已解决不得回待补证 / 已解决不得被取代 | `resolve_without_evidence_revision_is_rejected_and_leaves_state_untouched`、`resolved_gap_cannot_go_back_to_needs_evidence`（应用层 + `029:58` 触发器双层）、`a_resolved_gap_cannot_be_superseded`（2026-11-24 补，双层） | 全覆盖（S1、S2 各一条；S2 的落点是本轮裁决后补的，见缺口 ②） |
| 3 | 组织代次以工作组为主体、单调且隔离迟到结果 | 只前进一号 / 盖到所有包 / 代次不符拒且不推进现状、不改代次 / 被拒回报不宣称留存 | `delta_advances_by_one_and_all_packages_share_the_same_number`、`stale_generation_is_rejected_without_writing_anything`、`old_revision_writes_are_rejected_after_a_regroup`、`generation_rows_are_append_only`、`hand_written_generation_rows_are_stopped_by_the_database`、`d06_a_stale_generation_cannot_write_after_a_transfer` | 全覆盖（2026-11-24 收窄：「保留为历史事实」已移出 delta，见缺口 ①） |
| 4 | 每次协调运行必须留下六项记录 | 六项齐全 / `planning_calls` 是整数不许默认 0 / 「没调规划」与「没接上」可区分 | `028` 六列 + 四条具名 CHECK（branch↔calls、rejected 不前移、committed 不倒退、rejected 必带 note）；`a_settled_commit_records_the_run_in_the_same_transaction`、`a_continued_run_is_recorded_as_not_committed`、`missing_in_flight_count_is_refused_instead_of_defaulting_to_zero`、`a_complete_package_settles_without_planning`（S1 三项一次读全）、`an_undetermined_candidate_is_reported_as_undetermined_and_blocks`（calls=1）、`a_revocation_that_lands_before_the_commit_wins` / `a_revoked_dispatcher_cannot_land_the_transfer`（S3） | 全覆盖；**S2 无单条用例同时断言三项**（缺口 ⑤，低风险） |
| 5 | 研判只在现分工不满足执行条件时才请求调整 | 纯判定 / 只给一个动作 / 现任适格不请求调整 / 指明哪类条件不含 / 依据不足报待决并指缺项 | `bod-core::coordination` 17 条，含 `eligible_incumbent_only_revalidates_locally`、`capability_expired_requests_adjustment_naming_the_condition`、`missing_claim_record_is_pending_and_names_the_field`、`assess_never_returns_branches_whose_judgment_is_unwired`；纯判定由 crate 边界保证（`grep rusqlite crates/bod-core/src/coordination.rs` 为空） | 全覆盖（S1/S2/S3 各有对位） |
| 6 | 无有效差量不产生新代次 | 差量为空复用原代次、不追加记录 | `no_delta_keeps_generation_and_writes_nothing`、`empty_delta_content_is_not_a_delta`、`replaying_the_same_gap_reuses_the_generation_instead_of_advancing`、`the_same_input_triggered_twice_adds_no_generation` | 代次部分全覆盖；**「也不重复通知」无对象**（缺口 ⑦，已于归档前预检删除该子句） |
| 7 | 计算档位与治理级分别记录且不放大权限 | 三轴分记 / 档位变化记触发与窗口与退出条件 / 升档不扩额不扩权 / 降档不取消检查 / 撤权独立于档位 | `a_deterministic_input_goes_straight_to_g0` + `a_deterministic_input_writes_g0_and_touches_no_model_path`、`a_new_counter_evidence_raises_the_tier_and_names_the_trigger`、`raising_the_tier_does_not_add_budget`、`revoking_authority_takes_effect_without_touching_the_tier`、`the_basis_records_the_exit_boundary_too`、`declining_check_value_descopes_by_one_step_and_stops_at_g0`、`every_conversion_keeps_what_it_must_not_drop`、`autonomy_and_risk_are_echoed_but_never_derived` | 全覆盖（S1/S2 各有对位） |
| 8 | 组织调整只改分工不改预算归属（2026-11-24 由「主动移交」收窄，见缺口 ③④） | 职责与包侧代次同事务更新 / 不动预算额度·占用·账目 / 无接手者保留未决责任与原因 / 同一缺口同差量不追加第二次代次 | `a_confirmed_candidate_produces_a_real_transfer`（含额度行数、额度值、`reservations`、`ledger_entries` 四项不变）、`p01_a_candidate_shortage_returns_the_gap_and_expands_nothing`、`p01_an_exhausted_quota_is_pending_and_never_raises_it`、`incumbent_alone_is_not_a_transfer`、`release_happens_only_when_explicitly_allowed`、`replaying_the_same_gap_reuses_the_generation_instead_of_advancing` | 收窄后全覆盖（原「接受意图」与「租约 / 预算预留 / 派发意图」已移出 delta，见缺口 ③④） |

**表 B：七条缺口（每条都附了查法，不用信这张表就把命令重跑一遍；①—④ 已于 2026-11-24 逐条裁决并落地，⑦ 在归档前预检里收窄，⑤⑥ 属说明级与上游依赖、不改实现）**

**① R3-S1「旧代次的结果只可作限域历史事实」无载体 → 2026-11-24 已裁决并收窄。** 迟到守卫在
`upsert_work_package_state` 的第一行就返回 `StaleRevision`（`store/generations.rs:347—367`
只 `SELECT revision_id`，没有任何 `INSERT`），所以那次回报**一行也不留**；
`old_revision_writes_are_rejected_after_a_regroup` 只断言「拒 + 现状不变」，没有、也不可能
断言「留了历史」——库里没有可留的表。**裁决**：不加留存表，把 delta 里「保留为历史事实」
移出，`spec.md` 改成「拒绝并返回稳定错误、不推进现状、不改代次、被拒回报不留存」，
理由与代价登记进 `proposal.md` Non-Goals。查法（仍然有效，下次谁要推翻这条从这里接）：
`grep -n "fn ensure_current_revision" -A 20 store/generations.rs`。

**② R2-S2 与 R1-S2 在「旧行已 resolved」上要求相反——已裁决并落地（2026-11-24）。**
R1-S2 要求换窗口后「旧缺口状态变为已被新修订取代」；R2-S2 要求已解决的缺口重现时「保留旧的
已解决记录，不改写其关闭依据」。`supersede_gap`（原 `store/gaps.rs:315`）当时只拦
`Superseded` 终态与自指，**不拦 `Resolved`**；`029` 两个触发器也没有
`resolved → superseded` 的守卫，D14 的转换矩阵还把它写成 ✅——三处一致地允许改写。
**裁决：R2-S2 优先**（它是专门针对已解决情形写的，R1-S2 没考虑这一情形），落地为：
`supersede_gap` 改为「非 `needs-*` 一律拒」、`029` 补触发器
`coordination_gaps_resolved_is_not_superseded`、用例 `a_resolved_gap_cannot_be_superseded`
双层钉住，`spec.md` R1 与 D14 矩阵同步改。生产上这一步**没有行为变化**（`supersede_gap`
只被用例调用），改的是契约：以后谁接上换窗口的写者，都会被这道守卫挡住。

**③ R8 的第一条 MUST 无落点——已由裁决乙移出 delta（2026-11-24）。**
原文「接受执行者提交的移交意图并记录待评估状态」要求一个只有执行者能提交的对象
（「已完成事项 / 未决副作用 / 建议能力」三项只有他知道），而本库无执行者侧入口，
宿主代填就是编造。**处置**：整条移出，`spec.md` 的对应 Requirement 从「主动移交」改名为
「组织调整只改分工不改预算归属」，并在 `proposal.md` Non-Goals 登记理由与代价。
连带后果：第 ⑤ 条（重放）的口径从「同一**意图**重放」改成「同一**缺口**在同一差量上
重复提交」——这才是有落点的那一句（`replaying_the_same_gap_reuses_the_generation_instead_of_advancing`）。

**④ R8 的第三条 MUST 只落四分之一——已由裁决乙收窄（2026-11-24）。**
`commit_regroup` 更新了职责（新修订 + 包侧代次），但**不碰 `leases`、不写 `outbox_deliveries`**
（`grep -n "leases\|outbox" store/generations.rs` 为空），预算预留则与 A01 冲突、已判不做
（D24 三）。所以「同事务更新职责、租约、预算预留与派发意图」里三项没有实现。
**处置**：delta 里只保留「更新职责与包侧代次 + 不动预算额度·占用·账目」，其余三项移出并
登记为 Non-Goal；不是「先记着以后补」，而是**这一版就不主张**。

**⑤ R4-S2「规划次数 > 0 + 提交成功 + 代次前进一号」没有单条用例同时断言。**
`a_confirmed_candidate_produces_a_real_transfer` 断言 `committed` 与 `1→2`，不查 `planning_calls`；
查 `planning_calls = 1` 的是 `an_undetermined_candidate_...`，而它那一支是 `not-committed`。
两者加上 `028` 的 branch↔calls CHECK 可以联合推出，但「一条运行记录同时显示三项」缺一个直接读数。
这是**低风险**，补一行断言即可，不改语义。

**⑥ R1-S2 在生产上没有写者。** `open_or_touch_gap` 与 `supersede_gap` 的调用点只有用例；
生产路径里缺口的唯一写操作是 `resolve_gap`（`store/generations.rs:564`，改组提交时关闭缺口）。
缺口的**开启与跨窗口取代**属于观察器那片工作，本 Change 没接（与 3.1b 同类：库层契约成立、
生产无写者）。这不是缺陷，但归档说明里要写清，免得把「有 store 函数」当成「这条规则在跑」。

**⑦ R6 的「也不重复通知」没有对象 → 2026-11-24 归档前预检时移出。** 本库没有通知子系统，
`store/generations.rs:131` 只有一句注释「调用方据此决定要不要写运行记录或通知」。这条子句
在本 Change 范围内**不可测**；原判「记不适用」，但 delta 一旦归档，这句会被写进现行规格，
成为一条永远无法验证的 THEN。所以直接删掉该子句，场景只留「复用原代次、不追加代次记录」。
真要做通知，属另一个 Change（要同时有通知子系统与幂等键），不是在这里补半句。

**归档前要裁的三件事**

1. ~~**R2-S2 ↔ R1-S2 的交叉情形**（缺口 ②）~~ **已于 2026-11-24 裁决并落地**：判「已解决的
   行不得被 supersede」，守卫 + 触发器 + 用例三件已加，`spec.md` 与 D14 矩阵同步收窄。
   剩下的两句：R2-S2 的措辞**不需要再改**（它本来就是裁决所采纳的那一侧）。
2. ~~**R8 收窄**（缺口 ③④）~~ **已于 2026-11-24 裁决并落地**：`spec.md` 的 Requirement 改名
   「组织调整只改分工不改预算归属」，移出「接受执行者提交的移交意图」「租约 / 预算预留 /
   派发意图」「同一**意图**重放」三处，保留四条有落点的 MUST；`proposal.md` Non-Goals 记下
   理由（无执行者侧入口 / 无写入路径 / 与 A01 冲突）与代价（迟到回报在命令层仍无证据）。
   这一条不是「为绿灯放宽断言」而是「delta 只主张能兑现的」——主张兑现不了却是真问题，
   那就记进 Non-Goals 等下一个 Change，而不是留一句做不到的 MUST 在现行规格里。
3. ~~**R3-S1 的「保留为历史事实」**（缺口 ①）~~ **已于 2026-11-24 裁决并落地**：判「不加留存表，
   收窄成拒绝即止」。`spec.md` 的 R3 正文改为「拒绝并返回稳定错误、MUST NOT 推进现状、
   MUST NOT 改代次、被拒回报不留存」，场景 S1 去掉「保留该回报为历史事实」，
   `proposal.md` Non-Goals 记下理由（无回报留存表 / 无回报入口 / 守卫在写任何行前返回）与代价
   （「被取代者的回报只作历史」在命令层与库层都无证据，需要时由后续 Change 连同回报入口一起做）。

**这张表的边界**：它证明的是「每条 MUST 有没有落点」，**不证明用例的断言强度**——
所以缺口 ⑤ 那种「联合可推出但无单条读数」的情形照实列出来，不当成覆盖。
另外它不处理 `proposal.md` 的 Why/What Changes 与 delta 的一致性，那属归档流程里的另一关。

### D26 本能力不进 `verification/gates.yaml`：按章节绑定，不编号

**先更正我自己的判断。** 6.9 预检末尾和当轮建议都写了「给 8 条需求补 §39 口径的验证绑定，
让 G-50 的 N/M/K 把 `adaptive-collaboration` 算进去」。**这个说法不成立**，原因是编号来源：

| 查法 | 读数 |
|---|---|
| 权威编号表在哪 | `docs/bod-V2.9.8-...方案.md` §39.11 / §39.12：不变量到 **I-78**、门禁到 **G-52** |
| 表里有本能力的条目吗 | 逐行看过：I-68..I-78 讲唤醒/ACK/缓存/迁移/Tauri/产品对照，G-44..G-52 同理，**没有一条**讲缺口对象、组织代次或计算档位 |
| §39.14「全部门禁的执行入口计划」有对应模块吗 | `grep -n "coordination_facts\|compute_tier\|store::gaps\|generations\|tier"` 在 V2.9.8 里**只有 1 处**命中，是第 859 行的 `trust_tier`（信任分级，与本能力无关）；§39.14 该表登记到 `bod-app::workspace_safety` / `budget_admission` 等 P2—P7 模块为止 |
| 本能力的编号体系是什么 | v1.3.4 用 **D01—D09 / A01—A06 / A-T1—A-T4 / P01—P03**，`grep -oE "\b[IG]-[0-9]+"` 在 v1.3.4 里**零命中** |
| `gates.yaml` 头部规则 | 「requirement 用 V2.9.6 §39.13 / §39.12 / §39.14 的原文语义，**不改写成任务口径**」 |

**判定：不登记。** 要给本能力加条目，只能自己编 `G-53` / `I-79` 这类编号，而它们在
权威文档里不存在——那就是「为凑数造条目」，与 3.1b「不做填空表换假绿」同一条纪律。
config 的 §8 对规格的要求本来是「绑定 I/G/RM/MD/AZ/SB 编号**或方案文档章节**」，后半句
才是本能力的合法路径。

**所以验证绑定按这个形态落地**：`spec.md` 的 8 条 Requirement 各加一行 `> **绑定**`，
指向 v1.3.4 的具体章节（§0.4 证据缺口行 / §2 D4 / §3 第 2 步 / §4.1 三处 / §16），
并附承载断言的真实用例名（`store::tests::*`、`bod-core::coordination`、`tests/coordination_*`、
`tests/tier_cli`、`tests/d08_tier_trail`）。**这与 D25 表 A 是同一份证据链的两种摆法**：
表 A 按 MUST 逐条问「有没有落点」，绑定行按需求答「依据在哪、证据叫什么」。

**归档时要盯的一件事（本轮新发现）**：`verification_registry::BINDING_SOURCES` 只含
P0—P7 归档后的 proposal/tasks，`coverage_counts_cover_all_active_change_sources` 把
`report.referenced` 冻结在 **91**。而 p9 的文档引用了三个 P0—P7 从未引用过的编号：

```
for id in I-51 I-72 G-4 G-1 G-50 G-51; do
  echo "$id → $(grep -rho "\b$id\b" openspec/changes/archive/*/{proposal,tasks}.md | wc -l)"
done
# 实测：I-51 → 0   I-72 → 0   G-4 → 0   G-1 → 2   G-50 → 5   G-51 → 4
```

一旦归档后把 p9 的 proposal/tasks 加进 `BINDING_SOURCES`，`referenced` 会从 91 变成 **94**
（三条新编号），那条 `assert_eq!(report.referenced, 91)` 随即失败。这三个 ID 在
`gates.yaml` 里都已登记（无 `gaps`），所以不是缺条目，是**计数口径要人工决定并更新**：
要么把 91 改成 94 并在用例注释里写明增量来自 p9，要么判定 p9 不加入绑定来源并记下理由。
**不做这一步就归档，G-50 会在归档后第一次跑测试时红**，而不是在归档当时。

**还有一个更细的坑（本轮真的踩到过）**：`references_in` 是**字面提取**——任何「字母-数字」
记号都算一条绑定声明，不区分「我实现了它」还是「我举例说它不存在」。所以一开始把
「不变量到 78 号、门禁到 52 号」写成编号字面量再补一句「这种编号不该自编」，结果
`grep -oE "\b[IG]-[0-9]+\b" tasks.md` 把反例也扫了出来：真按归档流程加进
`BINDING_SOURCES` 的那一秒，这些反例就变成三条假的「缺失引用」。
**改法**：编号字面量只写在不进绑定来源的 `design.md`（本文件），`tasks.md` / `proposal.md`
里一律写「XX 号」。这不是回避可读性，而是同一段文字「作为解释正确、作为被扫描文档就变成假声明」。

### D27 归档前置清单：未勾六项逐条定性，并更正 6.4 的定性（2026-11-24）

6.9 的结论是「现在不能归档」，并要求先做两件事；6.10 做完了第二件（验证绑定）。本条目做第一件：
把未勾的六项逐条定性。**判据不是「还剩几项」，而是三问**：

1. proposal / spec 有没有承诺它？承诺过而未做 ⇒ **欠账**。归档等于把未兑现的承诺写进历史。
2. 卡点在本 Change 内还是外？在外 ⇒ **等上游**，不阻塞归档，但必须写清「等谁、等到什么」。
3. 是否已被裁决收窄？已收窄 ⇒ **范围外**，条目留作下一个 Change 的交接单。

| # | 项 | 定性 | 阻塞归档 | 关键读数（本轮实测） |
|---|---|---|---|---|
| 1 | 0.7 | 判据未触发（可选重构） | 否 | `028/029/030` 零 `ALTER TABLE`；28 脚本 / 76 表 |
| 2 | 1.11 | 等上游切片（认领 / 验收命令层） | 否 | `AcceptRequest` 在 `crates/bod` **0 命中**；`leases` 无 `generation` 列 |
| 3 | 3.1b | **范围外**（2026-11-25 按 (b) 收窄 proposal） | **否** | `collaboration_plan::admit` 零生产调用方；四类事实源表 0 命中；见 6.12 |
| 4 | 3.4 | 范围外（裁决乙） | 否 | `spec.md` R8 已收窄并带「范围」段；`proposal.md` Non-Goals 已登记 |
| 5 | 4.1 | 口径已被 4.1a—d 替代（等跨域口径） | 否 | `assemble` 的 `evidence_revision` / `impact` 取自 `request`（`coordination_facts.rs:113—131`、`:241`、`:246`） |
| 6 | 6.4 | **本轮可勾**（定性更正，见「六」） | 否 | `cargo test -p bod --test coordination_cli` → **13 passed** |

#### 一、0.7 判据未触发，不是欠账

判据写在条目里：「若 P9 之后仍需给同一张表加第二列，再回来做」。本轮重跑
`grep -nE '^\s*ALTER TABLE' crates/bod-app/migrations/0{28,29,30}*.sql` → **0 行**
（`030` 里那处 `ALTER TABLE` 只在注释里解释「为什么不用它」）。触发条件一次都没出现，
现在动 `open` 是**没有诉求支撑的重构**，而它要动的是每个库的启动路径。定性为「判据未触发」，
不进归档前置清单的要求项。

#### 二、1.11 仍在等上游；3.4 已被裁决乙移出；6.4 见「六」

三条曾被写在「同一件事的三个面」：都卡在执行者侧入口（D23）。裁决乙把 3.4 移出 delta，
裁决丙把 6.4 的第三项移出 delta，所以这条「三面」现在只剩一面——**1.11**。

1.11 的卡点具名可查：`grep -rn "AcceptRequest" crates/bod/src crates/bod/tests` → **0 命中**；
`grep -A14 "CREATE TABLE IF NOT EXISTS leases" .../migrations/*.sql | grep -c generation` → **0**。
即「写者带着认领时看到的代次来写」这句话在当前 API 上无处可传，`031` 建出来会是
「只有写者、没有读者」。**不建表不是省事，是不造打不响的守卫**。解锁前提：认领与派发有命令层
（D23 末尾给的起点）。不阻塞归档，因为 spec 里没有任何一条要求「认领时的代次快照」。

#### 三、3.1b 曾是唯一阻塞项，2026-11-25 已按 (b) 收窄

原判定：proposal 承诺「执行图准入接到真实缺口与代次」，`admit()` 零生产调用方，四类事实源缺席。
处置二选一：(a) 补事实源（超范围）；(b) 收窄 proposal。
**已选 (b)**（tasks 6.12）：与裁决乙/丙同法，承诺从 What Changes 移入 Non-Goals。
接线留给拥有包间边 / 需求键 / 共享资源声明 / 风险对象的 Change。本项不再阻塞归档。

它同时满足三问里最坏的一支：**proposal 承诺了、卡点在本 Change 之外、且没有被收窄**。

- 承诺在哪：`proposal.md:33`「把 `collaboration_plan` 的执行图准入**接到真实缺口与代次**上，
  使其从 orphan 变为生产可达」。后半句已由 3.3 兑现（`store/generations` 引用
  `DeltaKind` / `PlanChange` / `ReorgDelta` / `ReorgOutcome`），**前半句没有**：
  `grep -rn "admit(" crates/bod-app/src/store/generations.rs crates/bod-app/src/store/coordination.rs crates/bod/src/main.rs`
  → **0 命中**；引用 `collaboration_plan` 的七个文件全是取差量类型，无一调用 `admit`。
- 卡点在哪：**四类事实源在库里都没有表**——`PlanInputs` 缺「包间边」与「风险」两个字段，
  `admit` 的检查又缺「需求键」与「共享资源声明」两项输入：
  `grep -hoE 'CREATE TABLE (IF NOT EXISTS )?[a-z_]+' .../migrations/*.sql | sort -u | grep -E "depend|edge|shared|risk|requirement"`
  → 只有 `artifact_dependencies`（**制品**级）与 `ledger_entries`，四类**零命中**。
- 为什么不能靠写代码收口：`find_cycle(∅)` 恒返回 None、`known_requirements(∅)` 让需求映射恒通过
  ——编译能过、用例能绿，但那是假绿（与 3.1b 条目自身的判据一致）。

**处置二选一，本轮未执行**（这是范围决定，不是实现细节）：

- (a) 做：新建四类事实源（至少两张表 + 包间边口径），并抽出 `check_graph` 供改组侧调用。
  代价不只是几张表：每类都要有**真实写者**，否则就是「只有表、没有行」的空壳——
  与 1.11 不建 `031`、裁决甲给 `029` 补触发器所依据的是同一条判据（没有写入路径的表打不响）。
  这已远超本 Change 剩余范围。
- (b) 收窄 `proposal.md:33` 前半句：改为「使 `collaboration_plan` 从 orphan 变为生产可达
  （差量类型被 `store` 引用）」，把「执行图准入接线」写进 Non-Goals 并注明四类事实源缺席、
  `admit` 零调用。这与裁决乙对 3.4、裁决丙对 R3 的做法一致。

**(b) 更符合已有裁决的口径**，但它改的是 proposal 的 What Changes，留给下一轮明确批准后再动。

#### 四、4.1 的目标句其实已被 4.1a—d 拆解，剩下一组跨域口径

`assemble`（`coordination_facts.rs:192`）的入参 `CoordinationFactsRequest` 把
`evidence_revision`（`:123`）与 `impact`（`:131`）定为**调用方给**，装配侧直接回填
（`:241`、`:246`）。所以「八组都装进快照」这句话现在的实际状态是：

| 原文括注的八组 | 现状 |
|---|---|
| 权限 / 预算 / 容量 / 能力声明 / 认领 | 五组**已装配**（另加依赖、独立性、代次三组） |
| 影响评估 | 落 `impact.affected`，但**由调用方给**（4.1d） |
| 交付跟踪 / 三证 | **没有快照字段**——只经由调用方的 `evidence_revision` 进判定 |

定性：**不是欠账，是口径已被替代**。4.1d 的「跨域事实修订口径未统一」写进了
`docs/reports/v134-spec-review-and-plan.md:49`（记为「部分」），属跨域决策，不在本 Change 内。
不阻塞归档：spec 的 R5 只要求「研判以显式事实快照为输入」，这一点成立（快照是纯值，
`bod-core` 不依赖 `rusqlite`）。**但 4.1 的目标句如果要随归档留在历史里，最好按上表改写**
——否则「八组齐全」会被后来的人当成已完成。这一条是文档准确性，不影响归档可行性。

#### 五、结论

归档前只剩**一件阻塞**与**两件人的决定**：

1. **3.1b**：按 (a) 做，或按 (b) 收窄 proposal 第 33 行。不做这一步就归档，等于把
   「执行图准入已接到真实缺口与代次上」这句未兑现的话写进归档记录。
2. **G-50 计数口径**：p9 文档引用了三个 P0—P7 从未用过的编号，归档后若进 `BINDING_SOURCES`，
   `referenced` 从 **91** 变 **94**（D26 末段）。要么改断言并注明增量来自 p9，要么判定不入。
3. **4.1 目标句**（可选）：按「四」的表改写，纯文档准确性。

其余三项（0.7 / 1.11 / 3.4）与 6.4 都不阻塞。

#### 六、更正：6.4 上轮被判「等上游切片」是错的

上轮 6.4 末尾写「条目本身仍不勾——原因换了：A-T2 只差『命令层造不出旧修订写入』这一层」。
**那句是裁决丙之前的旧话**：它描述的正是第三项「被取代者的回报只作历史」，而裁决丙已把这一句
整条移出 delta（R3 改为「拒绝即止」）。移出之后，A-T2 在收窄后的口径下只剩两项：
**只提交一个有效移交、代次前进一号**。

这两项由 `d06_a_stale_generation_cannot_write_after_a_transfer` 在**同一次流程**里钉住：
改组成立后 `SELECT COUNT(*) FROM organization_generations` = **1**（只提交一个有效移交）、
`MAX(generation)` = **2** 且运行记录 `committed|1→2`（代次前进一号）、随后带旧代次的提交
记 `rejected` 且 `2→2`、缺口仍 `needs-evidence`。A-T1 由
`coordination_e2e::a_t1_...` 五项断言整条落地。**所以 6.4 的阻塞已消失，本轮勾选。**

**A-T2 没有同名用例，这一点照实说**：承载它的是 `d06_...`，不是 `a_t2_*`。不新建一条只为改名的
重复用例——那会让同一批断言两处维护。归档后若要按 case ID 追 A-T2，映射就是这一行。

## Migration Plan

1. `028_coordination_runs.sql`：**只建 `coordination_runs`**，一条库层 CHECK 把 §16 的互证写死
   （`request-adjustment` ⇔ `planning_calls >= 1`；`rejected` ⇒ 代次不前移）。
   `planning_calls` 必须 `NOT NULL`——§16 的证据不能有「不知道」这一档。
2. 缺口 / 代次 / 档位三张表**不随 028 一次建**，分别随 `store/gaps`、`store/generations`、
   档位写入路径落地时各起 `029` / `030` / `031`。理由：没有写入路径的表就是「打不响的守卫」，
   而 028 一旦发布就不能再改（checksum 漂移）。这是本 Change 的既有判断（p10 也照此办）。
   表名与列已在 D14 / D11 / D16 冻结：`029_coordination_gaps`、`030` 含
   `organization_generations` + `work_package_tiers`（同一事务内成对写入，故同一脚本）。
   已落地：028（1 表）、029（1 表）、030（2 表）。`031` 留给「认领时的代次快照」
   （D16 七：三条未接守卫的数据前提）。
3. 不改 001—027 任何字节。表数断言按当前值 **76** 递进更新。
4. 旧库验证：用当前状态（029 之后）的库连开两次，确认第二次不报错、既有行可读、
   `organization_generations` / `coordination_runs` / `coordination_gaps` 为空，
   而 `work_package_tiers` 对每个已存在的工作包**恰好一行**。**「连开两次」是必测项**：
   `026` 就是漏了这条才让 `duplicate column` 逃到全量测试里。复现命令：
   `cargo test -p bod-app --lib store::tests::generations`。

## Risks

- **回填档位是假设，不是事实。** 旧工作包没有档位记录，回填 G1/L1/medium 只是让行非空。
  风险：有人把回填值当历史结论。缓解：迁移注释 + `tasks.md` 明确「回填值不得作为验收证据」。
- **代次校验可能被绕过。** 代次在独立表里（D11），若某条既有代码的推进型写入只校验 `version`、
  不读 `work_package_tiers`，旧代次仍能写入。缓解：`tasks` 要求全仓审计所有推进型 UPDATE，
  产出「只用 version 的写入点」清单；清单不为空则不算改完。
- **组级代次与包侧代次会漂。** 一次改组要同时写组级行与 N 个包侧行；只写一半就出现
  「组说第 2 代、包说第 1 代」。缓解：两者必须在同一事务内写，且**不提供只改包侧的入口**（D7）；
  用例要断言「改组失败时组级行与包侧行都不变」。
- **`planning_calls = 0` 可能是「没接上」而不是「没调用」。** 缓解：A-T1 必须同时断言
  `coordination_runs` 有一行、`branch = local-revalidate`、`planning_calls = 0`；
  另加一条反例，构造成本更高的输入时该字段必须 > 0（见 `tasks.md` 6.x）。
  注意 `branch` 的合法值是 `local-revalidate`（`028` 的 CHECK），旧稿写的 `direct-revalidate`
  不是合法值，会直接被库拒——按 CHECK 为准。
- **缺口去重键选错会导致「该合并的没合并」。** 缓解：`window_key` 由调用方给出并在用例中
  覆盖「同窗口重复触发」与「换窗口应新建」两侧。
- **研判模块现在只有用例在调用，仍是孤岛。** `bod-core::coordination` 已通过 17 条用例，
  但生产代码里还没有调用点（B4 装配才接）。缓解：不把它算作「已接线」；B4 落地前，
  任何「研判已生效」的说法都不成立——`cargo run -p xtask -- reach --crate bod-core`
  的读数才能判定，用例通过只证明判定逻辑对，不证明它被用上。

### D28 归档前置四问：三条「有落点但断在别处」，并补 R4-S2 的单条读数（2026-11-25 核）

D25 已经逐条核过「8 条 Requirement / 18 个 Scenario 有没有落点」，D27 把 5 项未勾逐条定性为
不阻塞。本轮做归档前置的四问，并只做一件代码改动。**四问的口径与 P10 D14、P11 D10 相同**，
因为归档动作本身的后果也相同：`openspec archive` 一执行，delta 就变现行规格。

#### 一、需求名零重名 —— 通过

8 条需求名逐个 `grep -rl "### Requirement: .*<名>" openspec/specs/ openspec/changes/`，
**每条只命中本 delta 一个文件**；capability 名 `adaptive-collaboration` 在 `openspec/specs/`
下不存在（现有 15 个：P0 9 + P1 4 + P10 `delivery-dispatch` + P11 `recoverable-delivery`）。
归档后是第 **16** 个 capability。

#### 二、`referenced == 91` 不动 —— 且这条比 P10/P11 更强

`BINDING_SOURCES` 是**显式列表**，读的是 `openspec/changes/p8-...` 为止的 proposal / tasks
（`verification_registry.rs:57—108`，最后一项 `p7-tasks`）。归档**不会**自动把 p9 加进去——
`openspec archive` 只移动目录、同步 spec，不改 Rust 源码。所以 91 在本轮不可能被归档动作改变。

反过来，**一旦人工把 p9 加进去，91 会变成 94 并当场红**：D26 已实测过（`I-51` / `I-72` / `G-4`
在 P0—P7 归档文档里各 0 命中）。这三个编号在 `gates.yaml` 里都已登记、无 `gaps`，
所以不是缺条目，是计数口径要人工决定。**本轮决定：不加、不改 91、不新增注释**，
理由与 D26 同一条——本能力按 v1.3.4 章节绑定，不按 V2.9.6 的 I/G 编号绑定；
加进去只会让一条计数断言依赖「文档里出现了几个形如字母-数字的记号」。

`verification_registry.rs` 本轮**零改动**，`xtask verify --stage P0` 的 G-50 读数应与归档前一致。

#### 三、支持矩阵开 §15 —— 0 Supported / 8 Unverified / 0 Planned

不与 §13 / §14 并段，理由是同一段里混了三种「做不到」，读者分不清。三段的差别：
§13 缺**渠道**（`prepared` 无法前进）、§14 缺**演练对象与回执**、§15 缺**真实输入**
（观察器未接、执行者侧无入口、档位只由用例驱动）。三种缺口的回访条件完全不同，
并成一段就没法照单回访。

8 条需求**没有一条**升 `Supported`：P9 的证据全部是仓库内用例与库层约束，
没有真实观察轮、没有跨任务分布的档位样本、没有真实并发改组。`Planned` 也不设——
delta 里 8 条都是已实现的要求，把「实现存在但无生产输入」记成 `Planned` 会把两件事混掉。

#### 四、18 个场景 ↔ 落点：都有落点，但**三处断在别处**

D25 表 A 的结论是「全覆盖（含收窄后的）」。本轮按 P11 D10 的教训再问一层：
**断言到了哪个字段**。三处有问题，一处改代码、两处如实写进 §15 的 `仍缺`。

| 处 | 现象 | 为什么算缺口 | 处置 |
|---|---|---|---|
| R4-S2「现任失格需调整」 | `a_confirmed_candidate_produces_a_real_transfer` 分别查 `commit_outcome` 与 `generation_before→generation_after`，`planning_calls` 在另一条用例里查 | 场景原文是「**一条记录**同时显示三项」。三条各自成立，不能证明出自**同一次**运行——一个「committed 但规划调用记 0」的实现同样能过这三条断言的前两条 | **已改**：三列拼成一条读数，断言 `1`、`committed`、`1→2` 同出一行（下文「五」） |
| R3-S1「旧代次晚报」 | 只断言「拒 + 现状不变 + 代次不变」 | 场景已收窄为「拒绝即止」，所以这不算欠账；但「被拒回报不留存」只能证明**一行也没写**，不能证明「本应留存而没存」 | 写入 §15 `仍缺`，不改断言（改不了：要证明「本应留存」，得先有留存表） |
| R3-S2「并发改组」 | 用两笔事务在单线程里先后提交同一旧代次 | 没有真实并发样本；结论是「事务语义下推得」，不是「并发下测到」 | 写入 §15 `仍缺`，并在回访条件里点名「出现真实并发改组样本时重跑」 |

另外两处**不是缺口但要说清**：R1-S2（换观察窗口）与 R2-S2（已解决重现）在生产上没有写者
（D25 缺口 ⑥），§15 第一行如实写了；R6 的「也不重复通知」已从 delta 删除（D25 缺口 ⑦），
所以现在的 18 个场景里没有一条是真空的。

#### 五、R4-S2 的补法（本轮唯一代码改动）

```rust
// 改前：两条断言各查一列
assert_eq!(text(&path, "SELECT commit_outcome FROM coordination_runs"), "committed");
assert_eq!(text(&path, "SELECT generation_before || '→' || generation_after FROM coordination_runs"), "1→2");

// 改后：一条断言查同一行三列
assert_eq!(
    text(&path, "SELECT planning_calls || '|' || commit_outcome || '|' || generation_before || '→' || generation_after FROM coordination_runs"),
    "1|committed|1→2",
    "R4-S2 的三项必须是同一条运行记录的读数"
);
```

不改夹具、不新增用例、不改语义：判据变成「同一次运行同时满足三项」，正是场景原文。
`cargo test -p bod --test coordination_cli` → **14 passed / 0 failed**（改后实跑）。

**教训（与 P11 D10 同源，值得再记一次）**：D25 的边界自己写明了「不证明用例的断言强度」，
但表 A 的判定列仍写着「全覆盖」——**「有落点」与「断到了」是两件事**，
而前者会让人以为后者也成立了。归档前该问的是「这条断言失败时，什么样的错误实现还能过它」。

#### 六、归档后必须核的两件事

1. `openspec validate --all --strict`：spec 数 15 → 16，change 数 8 → 7。
2. `xtask verify --stage P0` 的 `referenced` 仍是 **91**——若变了，说明有人往
   `BINDING_SOURCES` 里加了 p9，与本节第二问的裁决冲突，要立刻回退。
