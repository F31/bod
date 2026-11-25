# Tasks: P9 组织代次与缺口驱动的改组

> 规格来源：**v1.3.4**（规范 §二之一「研判、组织调整与项目协调」；架构 §4.1 组件与写入边界、
> §16 协调组件放行），承接 v1.0 附篇 §4（D4/A01）、§二之四（F01–F04）与技术 §3、§3.1。
> **分组口径**：按 v1.3.4 §4.1 的三项职责切（研判 / 规划 / 协调），**不按 v1.0 的能力编号切**。
> 全部条目**未开始**，除已勾的：第 0 组 6 项定案（0.1—0.6）、1.1（写入点清单）、
> 1.2（缺口键与五态冻结）、1.4（迁移 028）、1.5（`store/gaps` + 迁移 029）、
> 1.6（缺口用例 7 条）、1.7（旧库验证）、1.8（`store/generations` + 迁移 030）、
> 1.9（代次用例 12 条）、1.10（协调运行记录的读写）、第 2 组任务研判（2.1—2.4）、
> 3.2（输出映射与 `Release`）、3.3（`collaboration_plan` 转生产可达，回填）、
> 4.1a（事实装配端口）、4.1b（独立性口径）、
> 4.1c（能力口径）、4.2（四道围栏）、4.3（过期建议不落权威状态）、
> 4.4（运行记录同事务）、4.5a（候选来源与三态）、4.5b（命令层入口）、4.6（基线重写）、
> 6.7（孤岛处置表）、1.3（档位三轴冻结）、第 5 组计算档位（5.1—5.3）、
> 6.2（D08 档位轨迹）、6.1（D01 / D06 / D09 端到端）、6.5（§16 放行之二：过期注入）、
> 6.3（P01 / P03）、6.4（A-T1 / A-T2 放行门槛）、6.6（读数汇总）、3.1a（输入映射表）、
> 6.8（规格 ↔ 落点对照）、
> 3.5（组织调整用例，第 ③ 条随裁决丙移出）、6.9（归档前预检）、6.10（8 条需求的章节绑定）、
> 6.12（3.1b 收窄为 Non-Goal）
> ——共 **47 / 52**
> （新增 4.5，拆成 4.5a 候选来源 / 4.5b 命令层入口；新增 4.6 基线重写，见 ①）
> （4.1 拆成 4.1a—4.1d：一次装配八组事实会让「哪一组没做」藏在一个总勾里；1.11 为新增一项；
> 3.1 拆成 3.1a 映射表 / 3.1b 图准入接线：前者已交付文档、后者缺四类事实源，
> 压在一条里会让「已写完的表」与「做不了的接线」共用一个勾；6.8 为新增一项——归档前的
> 规格双向核对，它不改代码、只把「哪条 MUST 没有落点」列清楚；6.9 亦为新增一项——
> 归档前预检，只读不归档，结论是「现在不能归档」及四条理由；6.10 为新增加尾项——
> 8 条需求的验证绑定，顺带判定本能力不进 `gates.yaml` 并更正 6.9 的预判。）
> 门禁：D01、D06、D08、D09、P01、P03、A-T1、A-T2，以及 §16 的三条放行
> （A-T1 / A-T2 / 过期注入）。计划路径不得当作证据；勾选必须附「跑了什么命令、得到什么读数」。
> **七条不能含糊的现状**：① 4.5b 之后**命令层接上了**：`bod coordination regroup` 把
> 「装配 → 研判 → 规划 → 提交」串成一个入口，端到端用例里有一次**真的落成新一代**的移交。
> 所以 `collaboration_plan` 在 reach 里那条「已接线」**现在是真的**（命令层的 `use` + 调用，
> 不再是类型引用）。**基线已在 4.6 重写并逐行核对**：模块 94→102、行数 109351→125474
> （差额 16123 = 模块 16114 + `lib.rs` 9，每一项都有归属，见 4.6 的表）。
> 覆盖后 `--check` 全 0，不再报「改善 1」；13 个孤岛已在 6.7 逐个判定（4 复用 / 8 保留 / 1 删除），
> 但**判定不等于接线**——`transfer` 现在仍不问那四个模块。
> 同时纠一处措辞：上轮写的「`store` **引用** 10538→21491」是错的，那是**行数**，
> `store` 的档位一直是 `live`；
> ② 装配端口 4.1a / 4.1b / 4.1c 已落，**七项事实都有库内口径**，但「装得出来」≠「真实库有行」：
> 每项缺依据时都报 `Missing` / `Unknown`，不补默认值。用例里已能构造出全 `Known` 快照
> （缺项为空、分支 `local-revalidate`），**但真实库上能否如此取决于有没有 `invocations`
> 与交接快照行**——没有交接记录的包，能力永远 `Missing`，研判只能 `Pending`。
> 所以 **A-T1/A-T2 仍不能声称通过**，要等 6.4 在真实夹具上验证；
> （**2026-11-24 更正**：这一步已经走完——A-T1 由 6.4 在指定的双客户夹具上通过，
> A-T2 的前两项（只提交一个有效移交、代次前进一号）也已通过，第三项随裁决丙移出 delta，
> 6.4 于同日勾选——A-T2 由 `d06_...` 承载，无同名用例，见 design D27 六。
> 上面那句「要等 6.4」在此保留为当时的判断，不再代表现状。）
> ③ 提交层有唯一入口 `UnitOfWork::commit_regroup_with_run`（保存点保证「业务写入与运行记录
> 同生共死」），**命令层 4.5b 已接**，四个端到端用例覆盖三条结论：待决（不写权威、留记录）、
> 候选判不了（阻塞、留记录）、有确认候选（移交提交成功、代次 1→2）。所以
> **「跑过这个命令就会留下记录」现在可以说**；**「改组会被记录」还不能推广成「改组会发生」**——
> 真实库上更常见的是阻塞结论，原因见下一条；
> ④ 4.5a/4.5b 之后要连着说的三句**没有变**：**能力缺口驱动的移交在装配侧恒为「判不了」**
> （库里没有「主体 → 执行环境」的记录）；**`project_members` 只有撤销方没有授予方**
> （生产写入只有 `store::revoke` 的 `SET active = 0`），纯 CLI 操作出来的库上候选恒空；
> **无授权记录是 `Missing` 而非「明确没权限」**（研判既有口径）。
> 还有一条只在夹具里成立的：移交能落成，前提是七项事实都有行（含一次**别人**批的验收）——
> 真实库少了任一项，输出就是「阻塞」或「待决」，那**是结论，不是缺陷**；
> ⑤ B 类四条守卫只落地一条（`upsert_work_package_state` 按修订比对）；另外三条缺的是
> 「调用方声明的代次」这份**数据**，不是代码，见 1.11 与 design D16 七
> （1.11 已复核：`accept()` 拿不到租约，`031` 现在建出来只有写者没有读者）；
> ⑥ `coordination_runs` 与 `TriggerReason` 的值域**故意不同**：前者只收五种「运行来源」，
> 后者有十种「为什么现在要研判」。4.4 落库时**不许**把后者映射成前者（映射必然失真），
> 两者各自单独给（design D12 三、D20 四）。4.4 的落地方式是把两者**分开给**：
> `RunContext.trigger_kind` 取前者，研判侧的 `TriggerReason` 只进结论、不进这张表。
> 4.5b 把它做成了两个必须分开给的命令行参数（`--trigger` / `--run-trigger`）。
> ⑦ 计算档位（1.3 / 5.1—5.3）已落地，但**档位不是程序从任务事实推出来的**：
> `TierInput.required`（任务事实要求的**最低**档位）由装配方给出，`decide` 只做
> 「不低于要求 / 不高于上限 / 不因档位变化改授权」的三方判定。原因是 spec 只冻结了
> G0 的条件与「新反证会升档」，**G1/G2 的边界既不在 spec 里也没有权重来源**——
> 在这里反推就得编一套边界（design D15「落地」第 3 条）。所以看到 `compute_tier`
> 给不出「为什么是 G2 不是 G1」时，那是设计而非缺陷：答案在装配方给 `--required` 的依据里。
> 另：`bod tier decide` 是唯一入口，`--current` 默认从库读；主体按本机账户认，
> **不提供 `--as`**（能改写主体就等于把审计归属交给调用方）。

## 原→新映射（重排不丢条）

| 原编号 | 新编号 | 变化 |
|---|---|---|
| 1.1 | 1.1 | 保留；清单口径不变，但「是否需要加列」改为「是否需要写 `work_package_tiers`」 |
| 1.2 | 1.2 | 保留 |
| 1.3 | 1.3 | 保留 |
| 2.1 | 1.4 | **改**：迁移号 021 → 028；**只建 `coordination_runs`**，其余三表随各自的写入路径另起 029–031（design D11） |
| 2.2 | 1.5 | 保留 |
| 2.3 | 1.6 | 保留 |
| 2.4 | 1.7 | **改**：从「用一个 020 状态的库跑迁移」改为「连开两次不报错」 |
| 3.1 | 1.1 + 1.8 | **拆**：加列改为独立表（D11），盘点并入 1.1，写入并入 1.8 |
| 3.2 | 1.8 | 保留；追加「同事务写组级行 + 包侧行」 |
| 3.3 | 1.9 | 保留；追加「改组失败两侧都不变」 |
| 4.1 | 5.1 | 编号后移（档位不是 §4.1 三组件之一，按内容归到第 5 组） |
| 4.2 | 5.2 | **改**：三列改为 `work_package_tiers` 行 + 审计 |
| 4.3 | 5.3 | 保留 |
| 5.1 | 3.3 | 前移（属于组织调整规划） |
| 5.2 | 3.4 | 前移 |
| 5.3 | 3.5 | 前移 |
| 6.1 | 6.1 | 保留 |
| 6.2 | 6.2 | 保留 |
| 6.3 | 6.3 | 保留 |
| 6.4 | 6.4 | **扩**：按 §16 六项记录写断言 |
| 6.5 | 6.6 | 编号后移（腾出 6.5 给 §16 过期注入） |
| — | 0.1—0.7、1.10、2.1—2.4、3.1—3.2、4.1—4.6、6.5、6.7 | **新增**（源自 v1.3.4 §4.1 / §16 与仓库实测；4.5 拆 a/b，4.6 为基线重写） |

## 0. 定案与改号（不动代码）

- [x] 0.1 **迁移号 021 → 028**。理由：`MIGRATIONS` 是硬编码升序数组（`store.rs:98`），
      022—026 已占用，027 由 p10 认领；新写低编号脚本会在既有库上乱序应用，
      而 `migration-check` 只查「必需表覆盖 + 无破坏性 DDL」，**不查编号顺序，拦不住这个错**。
      读数：`openspec validate p9-adaptive-collaboration --strict` → valid。
- [x] 0.2 **A-T1/A-T2 归位**：§16 把两者定为协调组件放行门槛，故留在本 Change（第 6 组），
      并从 `proposal.md` Non-Goals 里把它们移出，只保留「影响重验的持久化索引」推迟。
      读数：同上（validate 通过）。
- [x] 0.3 **代次主体 = 工作组**（design D7）。否决「按工作包各自计代次」：A-T1 的
      「甲重验、乙不动、代次不变」会得出多个前后值，§16 的「前后组织代次」不再单值。
- [x] 0.4 **`coordination_runs` 落表**（design D8）：§16 六项记录必须有载体，
      且 `planning_calls` 必须 NOT NULL——否则「等于 0」与「不知道」不可区分。
- [x] 0.5 **快照类型放 `bod-core`、装配放 `bod-app`**（design D9）。
- [x] 0.6 **不给已有表加列**（design D11）：`open` 每次重放全部脚本，`ALTER TABLE ADD COLUMN`
      不幂等（`017:142—145` 已写下结论，`026` 又踩过一次 `duplicate column`）。
      四列改为 `work_package_tiers` 独立表。
- [ ] 0.7 **待评估（不阻塞）**：让 `open` 按 `migration_registry` 跳过已应用脚本。
      代价：既有库登记表为空，首次升级要「判定旧库并整体标记已应用」的一次性逻辑。
      判据：若 P9 之后仍需给同一张表加第二列，再回来做。
      **2026-11-24 复核：判据未触发，故仍未做**。查了 P9 落地的三个脚本——
      `grep -nE '^\s*ALTER TABLE' crates/bod-app/migrations/0{28,29,30}*.sql` **零命中**
      （`030` 里出现的「`ALTER TABLE`」只在注释里解释为什么不用它，不是语句本身）；
      四列档位字段按 D11 走成独立表 `work_package_tiers`（`030` 两条 `CREATE TABLE`）。
      也就是说「要给同一张表加第二列」这个触发条件到 P9 收尾一次都没出现，现在动 `open`
      是纯重构、没有诉求支撑。**迁移现状**：28 个脚本 / 76 张表，编号 022—026、028—030
      （027 仍留给 p10）。
      **同日顺带查明（与裁决甲改 `029` 有关）**：登记表 `migration_registry`（`006_recovery.sql`）
      虽然有读（`store/maintenance.rs:40`）与写（同文件 `:244`）两个封装，但
      `register_shipped_migrations`（写入方）与 `verify_registry`（校验方，含
      `MigrationIssue::ChecksumDrift`）在全仓**非测试代码零调用**（`grep -rn` 只命中
      `migration_safety.rs` 自身用例）⇒ 表恒空、checksum 漂移这道守卫**当前打不响**。
      所以裁决甲原地改 `029` 不会被任何门禁判为「脚本被改写」——不是因为它合规，是因为
      守卫没接线；`029` 本身是未跟踪的新文件，改动属同一次未提交交付，这一点成立。
      这也解释了 0.7 里「既有库登记表为空」的成因：从来没有人登记过。

## 1. 库层基座（缺口 / 代次 / 协调运行 / 档位）

- [x] 1.1 盘点**所有推进型写入点**：全仓 `UPDATE ... WHERE` 中，哪些只校验 `version`、
      哪些已带租约；逐行标注「需要写 `work_package_tiers` / 不适用（原因）」，**不允许遗留空项**。
      清单若含跨域写入（如 `store/delivery.rs` 的版本推进），必须一并给出口径。
      读数：`write-points-inventory.md`，生产代码 **38 条**（A 写 tiers **0** / B 读 tiers 守卫 **4** /
      C 不适用 **34**，逐行给理由），用例内 27 条单列并说明排除理由；
      三条口径（`issues.generation` 非组织代次、`work_queue.*_generation` 是队列代数、
      交付域用 `resource_version`）；三条顺带发现（`put_queue` 无 CAS 靠 `BEGIN IMMEDIATE` 成立、
      交付草稿四条无守卫状态直改、七项事实来源已全部落地）。**B 类守卫代码属 1.8**，
      `work_package_tiers` 建好前无法写，故本项只交清单与判据。
- [x] 1.2 冻结缺口去重键与五态：把 `(company, subject_kind, subject_id, rule_revision,
      trigger_source, window_key)` 写进 `design.md` 的实现注记，并逐条对应 D4「按触发源与观察窗口去重」。
      同时冻结「已解决必须有 `resolved_by_revision`」。
      读数：design **D14**——表名 `coordination_gaps`（D2 原写 `delivery_gaps`，主体不止交付故改名）、
      逻辑键即主键、五态取值 `needs-evidence` / `needs-authorization` / `needs-external-fact` /
      `resolved` / `superseded`、四条具名 CHECK、五态转换闭集表（含「`needs-evidence` →
      `needs-authorization` 允许」与「`resolved` 不得回 `needs-*`」两侧理由）、
      `window_key` 语义（库不做时间推断）。`trigger_source` 的 10 个值与
      `bod-core::TriggerReason::as_str` **逐字一致**，不另造词表。
- [x] 1.3 冻结档位语义三轴：G 由任务事实、L 由治理授权、风险独立记录；配置只能给上限。
      把技术 §4.1 的五条转换逐条抄成枚举，作为 5.1 的输入（不是自由文本）。
      **已随 5.1 / 5.2 同批落地**（2026-11-24）。语义冻结在 design **D15**（三轴互不推导表、
      `TierConversion` 五个枚举名 `FastPath` / `LocalRevalidate` / `Regroup` / `Descope` /
      `StopOrEscalate`、各自的触发事实与退出边界、三条判定纪律、上限截断的可验证判据）；
      枚举本身落成 `bod-core/src/compute_tier.rs` 里的五个 Rust 类型。
      **更正一处落点**：原文（以及 5.1）写 `bod-app::compute_tier`，实现改落
      `bod-core::compute_tier` —— 与「纯函数、不读写库」同源，放进应用层会有人顺手加一次查库
      （design D15「落地」第 1 条）。读数：`cargo test -p bod-core --lib compute_tier` **16/16**；
      `reach --check` 新增不可达 0 / 退化 0（新模块在 `bod-core`，不改变 `bod-app` 的模块表）。
- [x] 1.4 迁移 `028_coordination_runs.sql`：**只建 `coordination_runs`**
      （`planning_calls INTEGER NOT NULL`、`branch` / `commit_outcome` / `trigger_kind` 三个枚举 CHECK、
      `claim_id` 可空、`generation_before/after`、追加式 trigger 拒 UPDATE/DELETE）。
      四条**具名** CHECK 把 §16 的互证写死：`coordination_runs_planning_calls_match_branch`
      （`request-adjustment` ⇔ `planning_calls >= 1`）、`..._rejected_keeps_generation`、
      `..._committed_not_backwards`、`..._rejected_needs_note`。具名是为了「应用层被绕过时
      报错能指认是哪条互证破了」，用例按名断言。
      **不一次建四张表**：缺口 / 代次 / 档位三张表分别随 1.5 / 1.8 / 5.2 的写入路径落地，
      各起 `029` / `030` / `031`——没有写入路径的表就是「打不响的守卫」，
      而且 028 一旦发布就不能再改（checksum 漂移）。
      读数：`xtask migration-check` → PASS **26 脚本 / 73 表**；表数断言 72 → 73；
      `store::tests::store_core::reopening_the_database_replays_028_without_error` 通过
      （连开两次、表数不变、新表为空）。
- [x] 1.5 `store/gaps.rs`：`open_or_touch`（同键只前进 `last_seen_revision`，不新建行）、
      `resolve`（写 `resolved_by_revision`，只在允许的转换上成功）、`supersede`、
      `list_open(company, subject)`。所有写入走 `UnitOfWork`，不另起事务。
      读数：`029_coordination_gaps.sql`（表 + 索引 + **两条具名触发器**）+ `store/gaps.rs`
      （`SubjectKind` / `GapState` / `GapKey` / `NewGap` / `GapRow` / `GapError` 六型 +
      `get_gap` / `open_or_touch_gap` / `resolve_gap` / `supersede_gap` / `list_open_gaps` 五方法）。
      三处取舍写进模块头：写入只在 `UnitOfWork` 上（缺口必须与触发它的提交同事务）；
      `resolve_gap` 的证据修订用 `Option<i64>`（用 `i64` 会让「没有依据」无法表达、更无法被拒，
      规格要求的拒绝路径就测不到）；终态倒退由库层触发器拦（绕过 store 直接改库也拦得住）。
      迁移读数：`xtask migration-check` → PASS **27 脚本 / 74 张必需表**；表数断言 73 → 74。
- [x] 1.6 缺口用例 5 条：同键重复触发只一行；换 `window_key` 新建一行；非法转换（`已解决 → 待补证`）
      被拒；`resolve` 缺证据修订被拒；`supersede` 后旧行不可再 `resolve`。
      读数：`store::tests::gaps` **7/7**（多一条「创建即已关闭被拒」；2026-11-24 又加一条
      `a_resolved_gap_cannot_be_superseded`，见 6.8 裁决甲）。五条各自还钉了反例：
      旧 revision 迟到不得把水位拽回；被取代的行不进 `list_open`；对已解决行再 `resolve` 报
      `IllegalTransition`；同键再触发返回 `resolved` 且 `inserted=false`（不重开）；
      缺依据的关闭不改状态、不写时间戳；绕过 store 的 `UPDATE ... SET state='needs-evidence'`
      被触发器拒且报错**指认规则**；直接插一条无依据的 `resolved` 被具名 CHECK 拒。
- [x] 1.7 旧库验证（**必测两项**）：① 连开两次不报错、既有行可读；② `work_package_tiers`
      对每个已存在的工作包恰好一行（回填幂等，`INSERT ... SELECT ... WHERE NOT EXISTS`），
      另外三张新表为空。产出一条可复现命令写进本文件。
      **复现命令**：`cargo test -p bod-app --lib store::tests::generations`
      （用例 `old_database_backfills_one_tier_row_per_package_and_reopens_cleanly`）。
      读数：该用例删掉包侧行模拟旧库 → 重开回填 2 行（2 个工作包）→
      `organization_generations` / `coordination_runs` / `coordination_gaps` 均 0 行 →
      第三次重开仍 2 行（回填幂等）。另：`store_core` 的「连开两次」用例 9/9 通过，
      表数断言 74 → **76**。
- [x] 1.8 `store/generations.rs`：`commit_regroup` 在**单事务**内写「组级代次行 → 缺口 →
      候选与排除理由 → 职责差量 → 授权与预算复核 → 包侧 `work_package_tiers` 行」。
      **无有效差量时不加代次**（返回 `None`，不写任何行）；**不提供只改包侧行的入口**。
      读数：迁移 `030_organization_generations.sql`（`organization_generations` +
      `work_package_tiers` + 2 条追加式触发器 + `issues` 播种触发器 + 幂等回填）与
      `store/generations.rs`（`RegroupRequest` / `PackageAssignment` / `RegroupRecord` /
      `CommitResult` / `GenerationError` + `latest_generation` / `package_generation` /
      `ensure_current_revision` / `load_generation` / `list_generations` / `commit_regroup`）。
      **一处不照字面做并写明理由**：返回值不是 `None`，而是四值
      `Continuing` / `Blocked` / `Advanced` / `Replayed`——`None` 会把「不需要改」与「改不了」
      合并，D10 明令不许（design D16 六）。前两值不写任何行。
      另加防御：枚举为 `Changes` 但 `changes` 为空 → 按 `Continuing` 处理，代次不白走一号。
- [x] 1.9 代次用例 5 条：无差量不改代次且不写行；有差量则代次 +1 且差量可读回，且同次改组的
      多个包读到同一个号；旧代次回报被拒并返回 `StaleGeneration`；同缺口重复提交复用原代次（D09）；
      事务内授权复核失败整条回滚（组级行与包侧行都不变）。
      读数：`store::tests::generations` **12/12**（五条要求 + 7 条补强：空差量不前进、
      同缺口不同差量被拒、跨项目盖号被拒、旧修订推进被拒（`StaleRevision`）、
      组级行追加式、旧库回填幂等、**手写行被库层拒**（缺口不存在 → 复合外键；
      跳号 → 具名 CHECK，报错指认 `organization_generations_step_is_one`））。
      回滚那条断言的是**行数**而不是错误类型：组级 0 行、包侧仍 1 代、修订指针仍空、
      缺口仍 `needs-evidence`。
- [ ] 1.11 补三条 B 类守卫的数据前提（D16 七）：`artifacts.accepted_revision`（两支）与
      `acceptances.superseded_by` 不带修订、调用方也不携带代次，硬加参数只能是恒真比对。
      需要一张「认领时的代次快照」表（`031`）+ 写者带着它认领时看到的代次来写。
      **未做**：`leases` 无代次列、加列不可行（D11），且本项要动 12 个调用点；不接守卫
      比接一个假的更好。
      **2026-11-24 复核（上轮的判断，已被下条二次更正）**：查了三条守卫的真实写入点，`031`
      现在建出来会是**只有写者、没有读者**的表——`artifact_acceptance::accept` 的入参是
      `(store, company_id, artifact_id, AcceptRequest, actor, policy, now_ms)`，**根本拿不到租约**
      （`supersede_acceptances` 与 `cas_accepted_revision` 都在它的事务里）。也就是说
      「写者带着认领时看到的代次来写」这句话，在当前 API 上无处传。要让快照表有读者，
      必须先有一个**产生认领并派发工作**的入口。
      **2026-11-24 二次更正（原文写「先做 B4」，这个说法是错的）**：B4 指 v134 报告 §六
      的「项目协调（app）」＝装配 → 选分支 → 提交前 CAS，正是本 Change 第 4 组、已落完；
      B4 **从来不含**验收或认领命令。准确说法：缺的是**切片 1（p1 单执行者交付）欠下的
      执行生命周期命令层**，判据与代价见 design **D23**（已登记进 `proposal.md` Non-Goals）。
      所以本项不是「等本 Change 的某一步」，而是**等上游切片**：B4 落完之后它依然勾不上。
      `031` 不提前建（与 029/030「没有写入路径的表就是打不响的守卫」同一条理由，
      这里反过来：没有读取路径）。**归档定性见 design D27 二**：等上游命令层，不阻塞归档
      （spec 没有任何一条要求「认领时的代次快照」），解锁前提是 D23 那条命令层。
- [x] 1.10 `store/coordination.rs`：`record`（一次协调运行一行，六项必填）+ `load` + `list`。
      `planning_calls` 不接受「未知」；`claim_id` 可空但必须有显式枚举说明为何无认领。
      三条设计取舍：① `run_id` 由调用方给出（两次内容相同的运行是两次运行，不是同一次的重复）；
      ② 重复 `run_id` 直接 `RUN_DUPLICATE`，不静默忽略；③ **没有 update/delete 方法**——
      表是追加式，不是忘了写。
      读数：`coordination_run` 模块 **9/9** 通过（六项读回一致；请求调整无规划被拒；
      不该调规划的分支记了次数被拒；被拒无原因被拒；被拒前移代次被拒；提交倒退代次被拒；
      重复 `run_id` 被拒且不产生第二条；UPDATE/DELETE 被触发器拒；
      **绕过应用层直接打 SQL 时库层具名 CHECK 仍拦得住**）。

## 2. 任务研判（`bod-core` 纯模块）

- [x] 2.1 `bod-core::coordination`：定义 `CoordinationSnapshot`——纯值，只含标识、修订、
      状态枚举与现任资格，**不含 SQL、连接句柄、`SqliteStore`**。
      字段清单按 design D9 与 §4.1 输入项逐条对应，缺项要能表达为「缺失」而不是默认值。
      **落地口径**：`Fact<T>` 三态（`Known`/`Missing`/`Unknown`），逐字段对应表见 design D12（一）。
      两项刻意不列为必填：`last_assessed_revision`（无基线即可重验）、`generation`
      （只进运行记录，不改变分支——把它列成必填等于拿不参与判定的字段去拦判定）。
      空的影响面按「范围未知」进待决，**不许**当「只影响当前包」。
      读数：`cargo test -p bod-core coordination` → **17 passed**；`cargo clippy -p bod-core
      --all-targets -- -D warnings` → clean；`cargo fmt -p bod-core -- --check` → clean。
- [x] 2.2 `TaskAssessment::assess(&snapshot) -> Assessment`：输出触发原因、影响覆盖面、
      现任资格、**一个**下一个可行动作。
      **原措辞更正**：原写「先只落三分支」，与 2.3 和规格 REQUIREMENT 冲突（见 design D12 四）。
      改为「三分支**接线完整**，另三分支按下游接线状态如实标注」：`ActionWiring::Wired`
      （直接处理 / 局部重验 / 待决）、`DownstreamUnwired`（请求调整：判定成立、规划与提交未接线）、
      `JudgmentUnwired`（补证 / 暂停：连判定条件都没落，`assess` 永不返回）。
      判定顺序固定：缺事实 → 待决；无现任 → 请求移交；能力→授权→独立性→容量→依赖→预算
      命中即停；全适格时按证据修订差量选直接处理或局部重验。
- [x] 2.3 研判用例：现任适格 → `LocalRevalidate`（不请求调整、无差量）；能力声明过期 → 请求调整
      且指明「能力不满足」；缺认领记录 → `Pending` 并指明缺哪项事实；同一快照两次调用结果相同。
      读数：上述四条分别由 `eligible_incumbent_only_revalidates_locally`、
      `capability_expired_requests_adjustment_naming_the_condition`、
      `missing_claim_record_is_pending_and_names_the_field`、
      `same_snapshot_always_yields_the_same_assessment` 钉住（共 17 条，全绿）。
      另加四条边界用例，防止拿默认值冒充结论：认领**已释放** ≠ 认领记录**缺失**（前者请求移交、
      后者待决）；证据修订没变 → 直接处理；无历史基线 → 局部重验；预算耗尽 → 待决而非改组。
- [x] 2.4 **三未落分支如实登记**：`补证` / `暂停` / `请求调整` 只作为枚举值存在，
      调用即返回「未实现并说明前置」——不得用 `Pending` 冒充，
      也不得写一条永远打不响的分支假装已实现。
      **落地**：`ActionWiring::prerequisites()` 为三条分支各给出具体前置（规划接线 / 提交接线 /
      缺口表 / 恢复条件），非空由 `unwired_branches_must_say_what_they_are_waiting_for` 断言；
      `assess_never_returns_branches_whose_judgment_is_unwired` 穷举十个输入变异，
      断言 `gather-evidence` / `pause` 一条都出现不了，同时断言其余四分支都能出现。
      **由此产生的硬边界**（design D12 五）：B3/B4 接线前，`coordination_runs` 无法合法记录
      `request-adjustment` 运行（`028` 要求该分支 `planning_calls >= 1`）。不写自相矛盾的记录。

## 3. 组织调整规划（复用 `collaboration_plan`，不另写 planner）

- [x] 3.1a **输入映射表（文档）**：`spec_commit → assessment_digest`、
      `task_map_digest → evidence_revision + generation`，其余四字段保留并注明来源；
      逐字段写「保留 / 替换 / 弃用」，确保 v1.0 语义不残留。
      **已落（design D10 的两张表，2026-11-24）**：输入映射表（六字段逐个处置）+「落地边界」
      六字段来源盘点（4 项可填、`edges` / `risks` 无来源）+ `admit()` 四项检查的现状表。
      原文三条要求逐条对上：① 前两项的替换写了；② 后四字段的处置与来源写了；
      ③ 「确保 v1.0 语义不残留」的落法是把**填不了的字段**也写进同一份表——
      只写能填的，等于让人以为六个字段都有来源，那才是让 v1.0 语义漏进来的方式。
      **边界（这句必须留着）**：这是**文档交付物，不产生代码**。`PlanInputs` 的构造器、
      `check_graph` 的抽取、`admit()` 的接线**都还没有**，见 3.1b。
      勾这一条**不等于**「规划输入已能装配」，也不等于「准入已生效」。
      **为什么把它拆出来**：原 3.1 把「写映射表」与「接图准入」压成一条，结果两条都被判成
      「不能做」——而前者其实已经做完了，只是做完的东西在 design 里而不在代码里。
      与 4.1 拆 a—d 同一条理由：一次交付混两种性质（文档 / 代码），勾与不勾都会说谎。
- [ ] 3.1b **把 `admit()` 接到真实缺口与代次上（代码）**：**范围外**（2026-11-25，
      与 3.4 同法）。proposal 原句已收窄进 Non-Goals；接线留到四类图事实源存在的 Change。
      **已核实，结论是「不能靠写代码落」，不勾**（详见 design D10 末「落地边界」）。
      原「未勾原因」写「等 B4 装配时一并落」——B4（第 4 组 4.1—4.6）已落完，逐项核实发现
      **不是没接线，是数据不存在**：
      六字段里 4 项有库内来源（`task_map_digest` ← 快照的 `evidence_revision` +
      `generation`，库层已由 `coordination_runs.trigger_revision` 与 `generation_before`
      两列共同承载；`work_package_revisions` ← 同名表；`deliverables` ← `delivery_targets`；
      `spec_commit` ← 由 `digest()` 自算），**2 项没有**：`edges`（包间 `(下游包, 上游包)`）
      在库里无来源——`artifact_dependencies` 是**制品**级、`impact_revalidation::DependencyEdge`
      是调用方传入，都不是包间边；`risks` **无表**（`risk` 只是预算 `reservations.state`
      的枚举值）。
      更硬的是 `admit()` 跑不起来：四项检查里 `NotAnOwner` 对改组**语义不匹配**（改组是研判
      驱动的自动调整，没有提案人），环检测缺包间 `edges`，需求映射缺 `requirements`
      （**schema 里既无表也无列**），共享资源冲突缺 `claims`（`leases` 是运行期租约，
      不是计划内的共享资源声明）。
      **为什么不用「填空表让它绿」过关**：`find_cycle(∅)` 恒返回 None、
      `known_requirements(∅)` 让需求映射恒通过——编译能过、用例能绿，但那是**假绿**，
      等于什么都没检查却留下「已准入」的印象，正是 D10 纪律 4 与「不得为绿灯放宽断言」禁止的。
      **所以本轮只写边界、不写构造器**：写一个「填两项真值 + 四项空串」的 `plan_inputs()`
      就是让 v1.0 语义原样漏进来。
      **将来怎么做**（已写进 design D10）：`admit()` 的第 2—5 项是纯图检查、不依赖 actor，
      抽成 `check_graph(items, inputs, admission)`（`admit` = Owner 检查 + `check_graph`，
      不改既有语义与用例），改组侧只调 `check_graph`；**前提是先补包间依赖 / 需求键 /
      共享资源声明 / 风险这四类事实源**，与 1.11 缺「调用方声明的代次」同一性质。
      **更正自己上轮的判断**：我上轮把它排成「成本最小、能让第 3 组收口」的第一顺位，
      那个判断是错的——它的成本不在代码，在造事实源。
      **2026-11-24 复核（结论不变，四类事实源一个都没多出来）**：把全库 76 张表名逐一列过
      （`grep -hoE 'CREATE TABLE (IF NOT EXISTS )?[a-z_]+'` 去重排序），**没有** `risks`、
      **没有** `requirements`、**没有**包间边表（`artifact_dependencies` 仍是制品级）。
      同名命中全是列名而非表：`006_recovery` 有 `risks TEXT` 列（`waivers` 侧的自由文本）、
      `016_delivery_tracking` 有 `requirement TEXT` 列（交付目标的要求描述）、
      `030` 有 `risk_class TEXT` 列（档位三轴之一）。三者都不能当「需求键」「风险清单」
      「共享资源声明」用——列里存的是**一句话**，`admit()` 要比对的是**可判定的图结构**。
      **顺带核实、并更正我上一轮的建议（2026-11-24）**：我上轮说「核对 G-4 等门禁是否正因 3.1
      保持 planned」——**这个说法是错的**。`grep -n "p9-\|输入映射\|collaboration_plan"
      verification/gates.yaml` → **0 命中**，即门禁索引里**没有任何 P9 条目**，
      3.1b 未完成不会让任何门禁保持 planned。G-4 的 note 原文是「P2 出口 4.5 的能力缺失三处
      一致已有支撑用例，但 5.2/5.3 未完成，门禁保持 planned」，module 是
      `bod-app::adapter_conformance`——讲的是 P2 的能力与隔离 conformance，与本条无因果关系。
      **P9 至今没有登记门禁条目**，这本身是个缺口；但补登记要按 §39 的模块/用例对应关系逐条来，
      不能为了「有门禁」顺手加一条，所以不在本轮做，也不假装它不存在。
      **归档定性见 design D27 三 + 6.12**：2026-11-25 已按 (b) 收窄 proposal，本项不再阻塞归档。
      原判定是**唯一阻塞归档的欠账**——`proposal.md` 曾写着
      「把执行图准入接到真实缺口与代次上」，而 `collaboration_plan::admit`（`:331`）零生产调用方。
      两条路：(a) 补四类事实源（超出本 Change）；(b) 收窄 proposal 那一句并登记 Non-Goal。
      两条都未执行，等明确批准——不处置就归档，等于把未兑现的承诺写进归档记录。
- [x] 3.2 输出映射：新增 `PlanChange::Release`（释放 + 撤销临时授权），
      并把「继续」「待决」做成**不产生差量但返回值不同**的两种结果（不得合并）。
      **落地**：`PlanChange::Release { package_id, revoked_grants }` + `apply_change` 的
      「有在途 Run 一律拒」（与 `InPlace` 同一条理由）；`ReorgOutcome::{Continue, Blocked, Changes}`，
      `DeltaKind::{Reinforcement, Transfer, Release}`；五差量映射表见 design D10「落地」。
      读数：`cargo test -p bod-app --lib collaboration_plan` → **27 passed**（新增 12 条：
      无差量不加代次、待决不编差量、未接线分支不编差量、能力不足按字典序移交、
      只剩现任不算移交、释放需显式允许、在途 Run 拒释放、容量拆包叠 `NewRun`、
      无余量不拆包、修订号没变不算差量、预算不产生差量、两次调用结果相同）。
- [x] 3.3 `collaboration_plan` 从 orphan 转为生产可达：`store::generations` 引用它的差量类型，
      命令层是唯一入口；读取路径不得触发代次变化。
      完成判据：`xtask reach --crate bod-app` 里 `collaboration_plan` 不再是孤岛。
      **已达成**（4.5b + 1.8 落地后回填）。四项逐条核对：
      ① `reach` 读数 `collaboration_plan` = **live**（原 orphan），见 4.6 基线；四条硬证据是
      `generations.rs:40` 的 `use crate::collaboration_plan::{DeltaKind, PlanChange, ReorgDelta,
      ReorgOutcome}`，且 `apply_change` 的五个分支 `InPlace / PauseThenChange / NewRun /
      NewWorkPackageRevision / Release` 在 `generations.rs:266—290` 被逐个匹配；
      ② 命令层唯一入口成立：全仓 `commit_regroup_with_run` 的生产调用只有
      `crates/bod/src/main.rs:4538` 一处，其余全在 `store/tests/generations.rs` 里；
      ③ 读取路径零写入：`generations.rs` 全文件的 `INSERT`/`UPDATE` 共 3 处，
      **全在 `commit_regroup` 内**（576—620 行）；`latest_generation` / `package_generation` /
      `load_generation` / `list_generations` / `ensure_current_revision` 都只有 SELECT
      （最后一个是纯校验，只比较修订号后返回 `StaleRevision`，不写库）；
      ④ 代次只由改组推进：`organization_generations` 的写入点仅 `commit_regroup`。
      **更正一处上轮自己写错的措辞**：原文说「引用它的 `PlanRevision` 差量」——不对。
      `PlanRevision`（`revision_id` / `inputs_digest` / `items` / `accepted_by` /
      `accepted_at_ms`，`collaboration_plan.rs:162`）是**旧的提案—接受链**（`submit` /
      `PlanItem` / Ready 队列）的产物，`generations.rs` **根本没引用它**；改组这边引用的是
      `ReorgDelta`（`kind` / `assignee` / `previous_assignee` / `changes` / `note`，
      同文件 860 行）。两者是两套结构，写混了会让人去 `generations` 里找不存在的东西。
      **原「未勾原因」也已过时**：当时写「`store::generations` 属 1.8 未落地」，
      而 1.8 早已勾选（`store/generations.rs` + 迁移 030 + 12 条代次用例），
      所以这条不是新工作，是**回填**。**B3 故意就地扩进该文件而不是新开模块**这条设计
      理由仍然成立，且已被结果验证：没有新模块，`reach --check` 也就没有「新增不可达」要处理。
- [ ] 3.4 移交意图入库：字段按技术 §3.1（工作包、当前代次、预期修订、缺口、已完成事项、
      证据引用、未决副作用、建议能力、幂等键）；状态 `待评估 / 已采纳 / 已驳回 / 待决`；
      采纳时同事务更新职责、租约、预算预留与派发意图。
      **三条事实核对（2026-11-24，作为 D24 的输入；三条仍然成立）**：原文写「被 design D13 的两条缺失事实源卡住
      ——没有容量与依赖事实」，这句在 4.1a 之后**已经不成立**：容量（两级占用、上限饱和）
      与依赖（`work_package_states.blockers` 原样带出）都能装了。真正卡住的是另外三条，
      逐条对着 `RegroupRequest` / `CommitResult`（`store/generations.rs:68`、`:119`）核过：
      ① **九个字段缺三个**：工作包（`packages[].issue_uid`）、当前代次（`expected_generation`，
      且它同时是围栏）、预期修订（`packages[].expected_revision`）、缺口（`gap: GapKey`）、
      证据引用（`evidence_revision` + `RegroupRecord.delta_digest`）五项有；
      **已完成事项 / 未决副作用 / 建议能力三项没有**。后两项不是漏写：未决副作用的对账模块
      `effect_reconciliation` 在 6.7 里判为「保留孤立、入口未接」，建议能力在 4.5a 已确认
      「候选能力没有库内来源，恒 `Missing`」——所以这两个字段**即使加了表也填不进真值**。
      ② **采纳的三件副作用只落了一件**：职责有（组级行 + `work_package_tiers` 包侧行）；
      租约与派发意图**没有任何写入路径**（`commit_regroup` 全文件不碰 `leases`、不写
      `outbox_deliveries`，6.3 的 P01 用例正是以「`outbox_deliveries` 0」为据）；
      预算预留**是明确不该落的**——A01 与 5.3 的 `raising_the_tier_does_not_add_budget`
      钉的就是「改组/档位变化不增加额度」。这一条不是缺实现，是**与本 Change 已定的结论冲突**：
      「移交时要不要动预算归属」得先定，3.4 的原文（「同事务更新预算预留」）现在照做会推翻 A01。
      ③ **状态四态与已有四值对不上**：`待评估 / 已采纳 / 已驳回 / 待决` vs
      `Continuing / Blocked / Advanced / Replayed`。`Blocked` 与 `待决` 相近、`Advanced` 与
      `已采纳` 相近、`Replayed` 是幂等命中（D09），但**没有 `已驳回` 的对位**——被拒的提交
      只留 `coordination_runs.commit_outcome = Rejected` 一行，不进任何业务表。
      所以「幂等键」这一项在现有实现里由「同缺口重复提交 → `Replayed` 复用原代次」承担，
      不是靠一张带唯一键的意图表。
      **判定（design D24，2026-11-24 已定，不是「再想想」）**：**不建 `031`，本项也不勾**，
      但原因不是「差一次决策」了——决策已经做了，结论写在这里：
      ① **采纳侧已经落地**，九字段里五项有真实落点（工作包 / 当前代次 / 预期修订 / 缺口 / 证据引用，
      逐项对照表见 D24 一），四态里三态有对位（待评估 → `assess` 的 `pending`；
      已采纳 → `committed` + 代次行；待决 → `Blocked` + 缺口保留）；
      ② **意图侧建不了**：规格第一个词是「**执行者提交**」，而本库没有执行者侧入口（D23），
      九字段里的「已完成事项 / 未决副作用 / 建议能力」只有执行者知道，宿主代填就是编；
      库里对「意图」的既有形态是 `takeover_intents`（幂等键 `takeover_key` + 阶段 + 乐观版本），
      说明正确形态确实是独立表——但**现在没有真实的提交方**；
      ③ **「采纳时更新预算预留」按 A01 不该做**：照 §3.1 字面做会推翻
      `raising_the_tier_does_not_add_budget`；租约与派发意图在本库无写入路径
      （`commit_regroup` 不碰 `leases`、不写 `outbox_deliveries`）。
      **可以勾的条件**：执行者侧入口存在（D23 末尾给的起点）之后，按 `takeover_intents` 的形态
      建表（幂等键 + 阶段 + 版本），并先定「移交是否改预算归属」——若判「要改」，
      则 A01 与 5.3 的结论同步改，不能只改一边。
      **与 1.11 / 6.4-第三项是同一件事的三个面**（D24 五）：三条都卡在「没有执行者侧入口」，
      不分头修，先做那条命令层，三条会一起松开。
      **更正我上一轮的「倾向合并」**：那句话对一半——采纳侧合并成立、意图侧不成立，
      把意图压进提交参数等于把「谁提的」从系统里删掉。
      **2026-11-24 性质变更（裁决乙，D25 缺口 ③④）**：`spec.md` 的 R8 已收窄为
      「组织调整只改分工不改预算归属」，不再主张「接受执行者提交的移交意图」。
      所以本条**仍不勾，但不再是欠账而是范围外**：条目与三条理由保留在这里，
      是给下一个 Change 接手用的，不是本 Change 待办。
- [x] 3.5 组织调整用例 4 条（原写「移交」，2026-11-24 随 R8 收窄改名；
      **第 ③ 条又随裁决丙移出 delta，实做 3 条**）：
      无合格接手者 → `待决` 且保留未决责任（不静默丢弃）；
      采纳时费用留在原账目（预算不重置）；~~旧代次迟到回报只作历史（D06）~~〔已移出〕；
      同一缺口同差量重放不产生第二次代次（幂等）。
      **已覆盖 3/4（2026-11-24 由 1/4 更正上来，逐条给证据）**：
      ① 无合格接手者 → `Blocked` 且缺口保留：`collaboration_plan::tests::incumbent_alone_is_not_a_transfer`
      与 `release_happens_only_when_explicitly_allowed`；
      ② 采纳时费用留在原账目：**本轮补在成功路径上**——
      `coordination_cli::a_confirmed_candidate_produces_a_real_transfer` 现断言移交前后
      `budget_limits` 行数、项目额度值、`reservations` 行数、`ledger_entries` 行数四项不变
      （`cargo test -p bod --test coordination_cli` → **13/13**）。
      为什么必须补：P01 两条只钉阻塞/待决一支，改组没发生、账目当然不动，那种断言对
      「移交成功就重置预算」的实现同样成立，是恒真证据；
      ③ ~~旧代次迟到**回报**只作历史~~：**随裁决丙（2026-11-24）移出本条**——
      `spec.md` 的 R3 已收窄为「拒绝并返回稳定错误、不推进现状、不改代次、被拒回报不留存」，
      「只作历史」不再是被主张的要求，因此不再需要一条用例去证明它。收窄后的残留命题
      （代次/修订不符的写入被拒且不留痕）由 `stale_generation_is_rejected_without_writing_anything`、
      `old_revision_writes_are_rejected_after_a_regroup`、`d06_a_stale_generation_cannot_write_after_a_transfer`
      三条钉住（都是既有用例，不是新写的）。
      ④ 同一缺口同差量重放不产生第二次代次：`coordination_e2e::the_same_input_triggered_twice_adds_no_generation`
      （D09，`Replayed` 复用原代次）与 `replaying_the_same_gap_reuses_the_generation_instead_of_advancing`（1.9）。
      （原文写「同一**移交意图**重放」——没有意图对象可重放，随 R8 收窄改成「缺口同差量重放」。）
      **故勾这条**：实做 3 条各有一组具名用例，第 ④ 条原位保留。
      **这不是「新写了测试」而是「少了一条主张」**——若日后有人按原文四条去核，会看到第 ③ 条
      被划掉并注明去向，而不是被悄悄补齐。3.4 随裁决乙归为范围外，第 ③ 条随裁决丙归为范围外。

## 4. 项目协调（`bod-app`，装配与提交）

- [ ] 4.1 装配：把散在 8 处以上的事实装配成 `CoordinationSnapshot`
      （权限 `StageFacts` / 预算 / 容量 / 能力声明 / 认领 / 影响评估 / 交付跟踪 / 三证），
      **只读、不写库、不产生审计**。
      **拆成三步**（原为一条，2026-11-24 拆）：一次装配八组事实会让「哪一组没做」藏在一个
      总勾里。七项事实的库内来源已按 D13 核过，但**来源明确 ≠ 口径明确**：能力的
      「所需能力」在库里没有登记处（`capability_dispatch` 的 `RequiredGuarantees` 由调用方传入），
      独立性的「包→成果」链要经 `artifacts`/`acceptances` 两跳。这三组的口径一旦靠猜，
      装出来的就是「看起来有值」的假事实。故：
      - 4.1a **有明确库内口径的六项**：项目归属、组织代次、认领、授权、预算、容量、依赖
        （依赖按 `work_package_states.blockers` 原样带出）。
      - 4.1b **独立性**：包与验收的关联先定口径再写查询（results：一跳即可，见 D18）。
      - 4.1c **能力**：所需能力从哪来、现任与适配器怎么对应、判的是哪一版声明，
        三个问题库里都答不了 —— 定不出就如实记「装配不了」，不硬装。
      - 4.1d 影响覆盖面与证据修订：跨域「事实修订」口径未统一
        （`docs/reports/v134-spec-review-and-plan.md` 第 49 行已记为「部分」），
        在口径定下来之前由调用方显式给出，不由装配猜。
      **4.1a / 4.1b / 4.1c 已落**：`store/coordination_facts.rs`（`CoordinationFactsPort`，只持 `&Connection`）。
      读数见本条之后的 `[x] 4.1a` / `[x] 4.1b` / `[x] 4.1c`。
      **本条为什么仍不勾（2026-11-24 逐项对过字段）**：原文括注的八组，
      按 `CoordinationSnapshot`（`bod-core/src/coordination.rs:328`）的字段逐个数——
      权限（`incumbent.authorization`）/ 预算 / 容量 / 能力声明 / 认领 五组**有字段且有装配**
      （另有依赖 `incumbent.dependency`、独立性 `incumbent.independence`、代次 `generation`
      三组也在，虽然不在这八组原文里）；
      **影响评估**落到 `impact.affected`，但**由调用方给**（4.1d）；
      **交付跟踪 / 三证没有字段**——它们只经由调用方传入的 `evidence_revision` 进入判定
      （独立性那格读的是 `acceptances` 行，不是「三证」这个抽象）。
      所以「八组都装进快照」这句话现在**数不上**：五组装了、一组是调用方给的、两组根本没有落点。
      勾了它就等于说「八组齐全」，那是把 4.1d 的决策说成已完成、把两个没有口径的组说成已覆盖。
      **可以勾的条件**（写在前面，免得下次又从头判一遍）：跨域「事实修订」口径统一之后，
      `evidence_revision` 与 `impact.affected` 改由装配给出（4.1d 从「决策」变成「实现」），
      **且**明确「交付跟踪 / 三证」是进快照的字段还是不进的结论——两者任一落定，本条即可勾。
      口径统一是跨域决策（`docs/reports/v134-spec-review-and-plan.md:49` 记为「部分」），
      不在本 Change 范围内，所以本轮不做，也不假装做了。
      **归档定性见 design D27 四**：不阻塞归档——`assemble` 的 `evidence_revision` /
      `impact` 本就由调用方给（`coordination_facts.rs:123`、`:131`），spec 的 R5 只要求
      「以显式事实快照为输入」，这一点成立；「八组齐全」的目标句应随归档按实际口径改写。
- [x] 4.1a 事实装配端口（有明确库内口径的六项）：项目归属 / 组织代次 / 认领 / 授权 / 预算 /
      容量 + 依赖。**只读**（持 `&Connection`，类型上写不进去）。
      九条口径按 design D17 冻结，其中四条是本次才定下的：① 现任主体 = 认领者，否则被指派者
      （「指派了没人认领」是常见状态，它的授权与占用仍应按被指派者算）；② `claim_id` =
      `issue:{包}#{租约令牌}`（队列键 + 令牌，队列键约定取自 `control_api` 的派工路径）；
      ③ 授权只认 `Dispatch`，撤权按**水位**判（`revoked >= grant.revision`，
      不从 `active=0` 反推——`020` 头部已写明那样会偏旧）；④ 容量两级（主体级优先、退到包级），
      两级占用分别数，缺行即 `Missing`、上限 0 即饱和。
      读数：`cargo test -p bod-app --lib store::tests::coordination_facts` → **14 passed**
      （有行一侧 5 条：六项事实读回一致 / blocker 原样带出且不含「依赖未完成」/
      容量在自己那条 running 行计入后于上限处饱和、别人的 running 行不计 /
      预算按 C+R 用尽（只有 C 时仍够）/ 代次取最新一行；
      缺行一侧 4 条：五项全报 `Missing` 且 `assess` 的待决结论**逐项指名** /
      认领「已释放」≠「缺失」/ 队列行在但认不出承担者 → `Unknown` / 无 owner 仍能装出项目；
      授权口径 2 条：撤权水位等于授权修订即已撤、早于则不影响 / 别项目的授权 → `OutOfScope`；
      错误 2 条：包不存在 → `PackageNotFound`（404）、项目为空 → `PackageWithoutProject`，都不返回空快照；
      只读 1 条：连装 3 次后 7 张表行数不变，**含 `audit_events`**）。
      附注两条，防误读：① `saturate` 的边界另有 1 条模块内用例（上限 0 → 饱和），
      合计 15；② 本项**不包含**能力与独立性，二者当时固定 `Fact::Unknown`，
      因此那一刻 `assess` 只会给 `Pending`——A-T1 当时过不去（design D17 十）。
      **2026-11-24 更正**：这条附注已过期。4.1b 让独立性可装、4.1c 让能力可装之后，
      七项事实齐全的夹具上 `assess` 给出的是 `local-revalidate`（本轮 `coordination_e2e`
      实跑确认，见 6.1 的读数），所以 A-T1 的**研判段**已经通了；
      它现在缺的不是装配，而是「旧代次回报」没有命令入口可表达（见 6.1）。
- [x] 4.1b 独立性事实（`acceptances` 与承担者比对）。口径按 design D18 冻结：
      ① **一跳即可**：`acceptances.work_package_revision` 就是
      `work_package_revisions.revision_id`，该表直接带 `issue_uid`；原计划的「包 → 成果 → 接受」
      两跳是多余的——`artifacts` 没有指向工作包的列，经它找包只能靠标题猜；
      ② **冲突只认自产自验**（`actor_id = produced_by = 现任`）。现任评审**同伴**的成果不算冲突：
      评审本就是可委派给执行者的复核角色，算成冲突会让每个做过评审的人都不能继续做本包；
      ③ 范围取本包**全部修订**（只看当前修订等于「换个修订号就洗白」）；
      ④ 一条当前验收都没有 → `Missing`（判据是「比对验收主体与承担者」，没有主体就没有可比对的对象）；
      ⑤ 批准者点得到、产出者点不到（`artifact_revisions` 缺行）→ `Unknown`，不降级成「独立」。
      读数：`cargo test -p bod-app --lib store::tests::coordination_facts` → **20 passed**
      （新增 6 条：自产自验=冲突 / 现任评审同伴≠冲突 / 被取代的旧验收不算数 /
      旧修订上的自验仍算冲突 / 无验收= `Missing` / 成果修订缺行= `Unknown`；
      另改 2 条既有断言：`seed_complete` 补一条「别人验收」的记录后，
      独立性不再进缺项，且 `assess` 的缺项**恰好只剩 `capability` 一项**——
      这条断言多一项少一项都会红，用来钉住「装配还差什么」）；
      模块内边界用例 1 条，合计 **21**。
      **诚实读数**：本项让「依赖/授权/容量/独立性」都能装了，但能力仍是 `Unknown`，
      所以 `assess` 依然只给 `Pending` —— **A-T1 仍过不去，且原因已收敛到一项**。
      （这句只对 4.1b 那一刻成立；4.1c 之后能力也可装配，见下条。）
- [x] 4.1c 能力事实：D18 二的三条阻塞逐条回应（design D19），**没有新增表**——
      缺的不是表，是把问题问对：① 现任的执行环境取 `invocations` 里该包修订最近一条
      `(adapter_id, adapter_version)`，没有调用记录 → `Missing`；② 本包要求几级取
      `handoff_snapshots` 最近一条快照的 `level`，经 `RequiredGuarantees::for_handoff`
      转成所需保证，没有交接快照 → `Missing`（**不按 L1 处理**：L1 是「资料交接」这个
      发生过的形态，「从未交接」是另一件事，合并就等于用默认值把「没有依据」写成
      「不需要保证」）；③ 声明无修订号这件事不再假装有：`Capability` 三个变体改为带
      `adapter` 与 `observed_at_ms`（一组依据取最旧一份的观测时刻），删掉 `declaration_revision`。
      判定顺序照抄 `capability_dispatch::filter_reasons`（缺槽 → 判不了；过期先于等级；
      再看不支持/未知），两处结论不一致才是真缺陷。
      读数：`cargo test -p bod-app --lib store::tests::coordination_facts` → **28 passed**
      （+8：三项齐备且锚定最旧依据 / 过期先于 supported / 不支持要指名槽 /
      缺槽= `Unknown` / 无交接快照= `Missing` / 无调用记录= `Missing` /
      等级值域由 schema 的 CHECK 守住 / L2 只要求可靠观察（槽来自等级，不是写死））；
      `cargo test -p bod-core coordination` → **17/17**（类型改形后 3 条用例的构造同步改）。
      **一处实测踩坑写进方法文档**：`Guarantee::SessionRecovery` 的**槽名**是 `recovery`，
      它自己的名字才是 `session_recovery`；按后者查永远查不到声明，每个 L3 包都会静默判成
      `Unknown`（不报错，看着像数据没配）。
      **诚实边界**：`known_rows_produce_known_facts` 现在断言缺项为空、分支为
      `local-revalidate`，但那是**用例里构造出来的全 Known**；真实库上取决于有没有
      `invocations` 与交接快照行——**没有交接记录的包，能力永远 `Missing`**，研判仍只能 `Pending`。
- [x] 4.2 提交以 CAS 定位：期望业务修订、证据修订、组织代次与当前授权任一不符即拒绝，
      返回稳定码；复用 `recheck_send_intent` 已有的「提交前重验」模式，不另发明。
      **四道围栏全在库层判**（design D20 一）：
      ① 组织代次 = `expected_generation` 与 `latest_generation`（原本已有）；
      ② 证据修订 = `request.evidence_revision` **不得早于触发缺口的 `last_seen_revision`**
      （缺口行本来就记着「最后一次看到它是哪一版」，不需要新表）→ `GENERATION_STALE_EVIDENCE`；
      ③ 业务修订 = `PackageAssignment.expected_revision` 与包侧指针
      `work_package_tiers.revision_id` 比对 → `GENERATION_REVISION_DRIFTED`；
      ④ 当前授权 = 提交这一刻用 `CoordinationFactsPort::dispatch_standing` 重读派工权
      → `GENERATION_ACTOR_NOT_AUTHORIZED`。
      **两处不选的做法**：撤销权交给调用方的复核闭包，因为闭包可以写成 `|_| Ok(())`，
      「重验」就只是一句话；也没有另写一条查 `grants` 的 SQL，而是把研判那边的同一口径
      开一个窄口（两处对同一件事给出不同结论才是真缺陷）。
      围栏只作用于「要写」的路径：重放与无差量不写行，对它们要求「证据要新、授权要有效」
      会把「这件事已经办过」答成「你不能办」。
      读数：`cargo test -p bod-app --lib store::tests::generations` → **21 passed**
      （12 条既有 + 9 条新增，其中围栏 4 条：旧证据被拒 / 指针漂移被拒 / 无派工权被拒 /
      规划后被撤权被拒；每条都断言「组级行没多写」）。
- [x] 4.3 过期建议：规划已产出、提交前授权或修订变化 → 建议 MUST NOT 写入权威状态，
      MUST NOT 产生受控外部动作，运行记录如实记为「未提交（原因）」。
      落地方式：保存点。业务写入与记录共用一个保存点，被拒时
      `ROLLBACK TO ... ; RELEASE` 丢掉业务写入，再在保存点之外写记录——两个方向相反的要求
      （「一行不写」与「留一条记录」）只有保存点能同时满足。
      读数：用例 `a_rejected_commit_writes_no_authority_but_records_the_reason` 断言
      组级行只有别人那一代、包侧指针仍为 `NULL`、缺口仍是 `needs-evidence`、
      `outbox_deliveries` 计数为 **0**（受控外部动作一个没发），
      而 `coordination_runs` 里有且只有一条 `rejected`、`commit_note` 带具体原因、
      前后代次相等。
- [x] 4.4 接线：每次协调运行在提交同事务内写一条 `coordination_runs`；
      失败路径也必须留记录（`commit_outcome = Rejected`），不允许「失败就没记录」。
      **落的是唯一入口** `UnitOfWork::commit_regroup_with_run`（design D20 三）：
      记录写在**保存点内**，因此「业务写了、记录没写成」不可能留下来——若写在
      `RELEASE` 之后，记录失败时业务写入已经出了保存点，就只能靠调用方记得「出错别 commit」，
      而那正是本项要堵的那类靠自觉的约束。
      两条边界：**只有 `Generation` 这一档算「被拒」**（`is_rejection`），IO/SQL/事实装配
      是故障，记成 `rejected` 会让之后读证据的人把「库坏了」读成「建议过期」；
      `RunError`（分支与规划次数矛盾、`run_id` 重复）会让整条事务失败，
      因为「业务写了但没有合规的记录」正是本项禁止的状态。
      读数：`cargo test -p bod-app --lib store::tests::generations` → 21 passed，其中
      4.3/4.4 相关 5 条：被拒留记录且不写权威 / 提交成功记 `committed` 且前后代次 1→2 /
      无差量记 `not-committed` 且不写权威 / `run_id` 重复时业务写入跟着回滚 /
      复核返回故障类错误时**不留** `rejected` 记录。
      **诚实边界**：本项让「同事务留痕」成为结构保证，但**没有生产调用方**——
      CLI/控制面入口未接（4.5b），所以真实操作里还走不到这条路。
- [x] 4.5a 规划候选的来源与「判不了」三态（design D21）。原 4.5 拆成 a/b 两条：
      候选来源是入口的**数据前提**，混在一个勾里会让「入口接上了但候选靠手填」看不出来。
      落地：① 枚举源定 `project_members`（`active = 1`，本项目），不取 `members`（公司级身份
      不等于能接本项目）也不取 `grants`（许可是过滤项，会把「许可还在、成员资格已撤」的人算进来）；
      ② 授权/容量/独立性复用研判的同三个方法，不另写 SQL；③ 能力**没有库内来源**
      （`invocations` 带适配器但没有主体列），如实报 `Missing`，不拿「别的包用过哪个适配器」推；
      ④ `ReorgCandidate` 四个两态字段改 `Fact`，`meets` 改 `Eligibility{Eligible/Ineligible/
      Undetermined}`，`choose` 的行为随之分成三条（有合格就取字典序第一个、只有判不了就点名阻塞、
      全都明确不合格才那样说）；⑤ 删 `assigned_elsewhere`（与容量同源，两个布尔值只会互相打架）。
      读数：`cargo test -p bod-app --lib coordination_facts` **36/36**（28 条既有 + 7 条新增：
      `planning_candidates_are_active_project_members_in_id_order`、
      `candidate_capability_is_missing_even_when_the_package_has_invocations`、
      `candidate_scopes_reuse_the_assessment_authorization_projection`、
      `candidate_capacity_counts_that_principal_own_running_leases`、
      `candidate_independence_is_missing_before_any_acceptance`、
      `candidate_independence_flags_self_verification_and_only_for_the_same_principal`、
      `planning_candidates_refuse_an_unknown_package`；另把既有的只读边界用例从 7 张表
      扩到 8 张并在同一循环里调候选装配——那是既有用例，不另计数）；
      `cargo test -p bod-app --lib collaboration_plan` **32/32**（+5：
      `an_undetermined_candidate_is_not_reported_as_ineligible`、
      `a_confirmed_candidate_is_chosen_even_when_others_are_undetermined`、
      `capability_is_not_checked_when_nothing_is_required`、
      `capability_requirement_without_a_source_blocks_instead_of_guessing`、
      `a_candidate_that_is_plainly_ineligible_is_still_reported_as_such`）。
      门禁读数：`cargo test --workspace -j 2` **1703/0**（55 二进制，比上轮多 12 条）；
      `cargo fmt --all -- --check` 干净；`cargo clippy --workspace --all-targets -- -D warnings`
      干净；`xtask migration-check` PASS（28 脚本 / 76 表，**本轮无新增迁移**）；
      `xtask reach --check` 新增不可达 0 / 退化 0（当时「改善 1：collaboration_plan」还是
      类型引用造成的口径假象，基线未更新；4.5b 接了命令层之后这一条变成真的，见 4.5b 与 4.6）；
      `openspec validate --all --strict` 22 passed；
      `bod verify-index` G-50 PASS。
      **三条不能含糊的代价**：① 能力缺口驱动的移交在装配侧**恒 `Blocked`**
      （要求非空 ⇒ 候选能力 `Missing`），另外三类不受影响（无能力要求时不看能力）；
      ② `project_members` 全仓**只有撤销方没有授予方**（生产写入仅 `store::revoke` 的
      `SET active = 0`），所以纯 CLI 操作出来的库上候选恒空 ⇒ `Blocked{候选列表为空}`；
      ③ 无授权记录是 `Missing`（研判既有口径），不是「明确没权限」。
- [x] 4.5b 命令层入口（design D22）。落地为 `bod coordination regroup`：一个命令跑完
      装配 → 研判 → 规划 → 提交；另加只读的 `bod coordination gaps`（列开放缺口并给出
      可直接粘贴的 `--gap`，否则调用方只能自己读库凑那五段键）。
      ① 七项必须由调用方给：`--package` / `--revision` / `--next-revision` /
      `--evidence-revision` / `--budget` / `--trigger` / `--run-trigger` / `--gap` /
      `--in-flight-runs`（**不默认成 0**：默认 0 是「假设没有在途」，正是不安全的方向）；
      ② 其余全部由库给，不另写 SQL：七项事实走 `assemble`、候选走 `planning_candidates`
      （`scope` 取它的 `project_id`）、能力要求取研判失败的那个槽名、现任取
      `snapshot.incumbent.claim`、CAS 值取 `snapshot.generation`；为此新增窄口
      `SqliteStore::coordination_facts()`（命令层拿不到 `&Connection`）；
      ③ `planning_calls` 必须是真的：新增 `ReorgPlan::settle_without_planning`，
      不需要规划的分支先定结论记 0，只有请求调整进 `plan` 记 1；
      ④ `ReorgInput::current_assignee` 改 `Fact<String>`：拿不到现任就不移交，
      增援仍可继续但说明里写「说不出是谁」；
      ⑤ `ActionWiring` 随之翻档：`RequestAdjustment → Wired`，边界写进枚举文档——
      「可执行」不等于「一定成功」，改判依据是运行记录里的 `commit_outcome`。
      读数：`cargo test -p bod --test coordination_cli` **4/4**（待决：不写权威但留记录；
      候选判不了：点明「缺 authorization」且不凑移交；有确认候选：移交提交成功，
      组级行第 2 代 / 包侧代次 2 / 包侧修订 `issue-1-r2` / 缺口 `resolved` /
      运行记录 `committed` 且 `1→2`；缺 `--in-flight-runs` 退出码 2）；
      `cargo test -p bod-core` **88/88**（两条接线断言随翻档改写）；
      `cargo test -p bod-app --lib collaboration_plan` **34/34**（+2：
      `an_unknown_incumbent_blocks_instead_of_transferring_from_nobody`、
      `only_request_adjustment_needs_planning`）；
      全量 **1709/0**（56 二进制，比上轮多 6 条）；fmt / clippy `-D warnings` clean；
      `migration-check` PASS（28 脚本 / 76 表，**无新增迁移**）；
      `openspec validate --all --strict` 22 passed；G-50 PASS。
      **边界**：移交能落成的前提是夹具里七项事实都有行；真实库更常见的是前两条结论
      （阻塞 / 待决），那是数据缺口不是接线缺口。`reach` 里「改善 1」现在是真的，
      基线已在 4.6 重写归档（`--check` 现为全 0）。
- [x] 4.6 可达性基线重写（独立一步，不与接线混在一起）。**已重写并逐行核对完毕**。
      先纠一处上轮自己写错的措辞：原文说「`store` **引用** 10538→21491」，基线 TSV 的
      第二列是 `lines`（行数）、第三列才是 `reach`（档位），**`store` 的档位从头到尾是
      `live`，没变过**；翻倍的是**行数**。按「引用数翻倍」去理解会怀疑引用统计口径变了，
      实际口径没动。核对的结论如下。
      **口径先钉死**（`xtask/src/reach.rs`）：`total_lines` = `crates/bod-app/src` 下全部
      `.rs` 的行数之和（含根文件 `lib.rs`）；`rows` 按 `src/` 之后第一段归并，所以
      `store.rs` + `store/**` 全算 `store`、`store/tests/*.rs` 也算 `store`。实测
      `find crates/bod-app/src -name '*.rs' -print0 | xargs -0 cat | wc -l` = **125474**，
      与报表 header 完全一致。（顺带记一个自己踩的坑：`find | xargs wc -l | tail -1`
      会因 `xargs` 分批只取到**最后一批**的 total，读出 34803 这种假数，不能用。）
      **总账对齐**：旧 109232（模块和）+ 119（`lib.rs`）= **109351**；
      新 125346（模块和）+ 128（`lib.rs`）= **125474**。差额 16123 = 模块 16114 + `lib.rs` 9。
      **逐模块拆解（差额全部有归属，无一项未解释）**：
      | 变化 | 行数 | 归属 |
      |---|---|---|
      | `store` | +10953 | 见下方分解 |
      | `collaboration_plan` | +873（orphan→live） | p9 第 4 组；对 `da24ddf` 的 diff 是**纯追加**（4 个 hunk、0 删除行），596 行后 +499、1780 行后 +373 |
      | `coordination_run` | +638（新增） | p9 4.4 运行记录 |
      | `delivery_observation` / `_delegation` / `_coverage` / `_send` / `_evidence` / `_draft` / `_correction` | +3181（新增，七个） | p8 未提交改动 |
      | `audit_log` +191 / `handoff_sample` +123 / `delivery_api` +66 / `coverage_receipt` +43 / `delivery_tracking` +35 / `canonical_json` +9 / `authorization` +2 | +469 | p8 未提交改动（`audit_log` 的新增行是 `Correction/Delegation/Draft/Observation` 主题，已核对） |
      | `lib.rs` | +9 | 模块注册 |
      **`store` 那 +10953 的分解**（这是本轮点名的疑点，答案是「真的写了代码」，不是口径变化）：
      新增 14 个文件 **+8161** —— `coordination_facts.rs` 973、`generations.rs` 847、
      `gaps.rs` 390、`coordination.rs` 155，加 `tests/` 下 9 个（`coordination_facts` 1367、
      `generations` 1089、`send` 854、`correction` 619、`observation` 522、`delegation` 487、
      `draft` 372、`gaps` 286、`evidence` 200）；
      既有文件增长 **+2792** —— `delivery.rs` 1620→3936（**+2316，一家占掉八成**）、
      `store.rs` 521→708、`tests/audit.rs` +139、`audit.rs` +73、`tests/store_core.rs` +62、
      `tests/mod.rs` +9、`artifact.rs` +6。合计 8161+2792 = **10953**，与报表一字不差。
      **档位核对：零退化。** 全表只有两档变化——7 个模块 `live → live`（行数增长，
      档位不动）与 `collaboration_plan` 的 `orphan → live`（即上轮报的「改善 1」，
      命令层 `use` + 调用是真的）。没有一条 `live → orphan` 或 `live → test_only`。
      另核过一个容易漏的口径：`compare` 对**基线里没有**的模块走 `None` 分支，
      非 `Live` 即记「新增不可达」，所以新增的 8 个模块也**在检查范围内**（它们全是
      `live`，故未报）。
      **为什么这次可以覆盖**（上轮不敢覆盖的理由已被核对消掉）：上轮的理由是「一次重写会
      把多轮未提交改动一并记成新基线，事后看不出哪一条属于哪次接线」。现在的处理是先把
      归属逐项拆清（上表），再覆盖——事后可查的载体就是这张表，不是基线的 diff。
      覆盖后**立即复检**为 `新增不可达 0 / 退化 0 / 改善 0 / 消失 0`，基线自洽。
      读数：`reach --check` 全 0；`fmt --all -- --check` OK；`clippy --workspace
      --all-targets -- -D warnings` clean；`cargo test --workspace -j 2` **1709 passed /
      0 failed**（56 个测试二进制，本轮未改代码故与上轮同数）；`xtask migration-check`
      **PASS 28 脚本 / 76 表**（零迁移）；`openspec validate --all --strict`
      **22 passed / 0 failed**；`bod verify-index` **G-50: PASS**。
      仍要说清边界：**基线只记「有没有人引用」，不记「引用得对不对」**——`store` 行数再大
      也不代表它的写入路径都被产品入口用到；孤岛仍是 13 个（`staff_continuation` 等），
      本轮未处置，那是 6.7 的事。

## 5. 计算档位（`bod-core` 纯判定 + 库侧记录）

- [x] 5.1 `bod-core::compute_tier`（原文写 `bod-app`，改落 core，理由见 1.3 与 design D15）：
      `ComputeTier{G0..G3}`、`AutonomyLevel{L1..L3}`、`RiskClass`；
      `decide(&TierInput) -> TierDecision`，按 §4.1 五条转换给出动作 + 退出边界。
      纯函数，不读写库、不读配置（签名里没有连接、时钟与随机数）。
      **两处对原文的补充**：① 动作是**五**档不是四档——原文「允许/维持/降档/待决」漏了升档，
      而 5.3 要「新反证 → 升档」，故加 `Raise`（`current = None` 时也记它，见 design D15）；
      ② `TierInput.required`（任务事实要求的**最低**档位）由装配方给，`decide` 只做
      「不低于要求 / 不高于上限 / 不因档位变化改授权」的三方判定——spec 只冻结了 G0 条件与
      「新反证升档」，G1/G2 的边界没有依据，反推就是编规则。
      判定顺序固定并在注释里逐条给了理由：上限 → 换人 → 重验 → 缩范围 → 直通 → 待决。
      读数：`cargo test -p bod-core --lib compute_tier` **16/16**（含上限截断两向、
      三轴互不推导、Pending 不带档位、五条转换各自的退出边界、
      依据里三段齐全——`the_basis_records_the_exit_boundary_too`；
      轨迹两格 `from` / `to`——`the_basis_records_where_the_tier_moved_from_and_to`，
      该条随 6.2 补入）。
- [x] 5.2 档位落 `work_package_tiers` 三列（**不是** `work_package_states` 的新列，见 D11），
      档位变化写 `audit_events`（`ChangeComputeTier`）。审计 `basis` 必须含触发事实、观察窗口
      与退出条件**三项**；缺任一项在写入前拒绝。
      **更正本文措辞**：本条原来只写了「触发事实与观察窗口」两项，漏了退出条件——
      规范 §二之一原文是三项 MUST（`specs/adaptive-collaboration/spec.md:117`），
      按原文实现会让第三项没人管。收尾时补上（详见下面的落地第 ④ 条）。
      **落地**：新增 `crates/bod-app/src/store/tiers.rs`（`record_tier_change` 在 `UnitOfWork` 上、
      `latest_tier` 在 `SqliteStore` 上）+ `AuditAction::ChangeComputeTier`。
      **零迁移**：`work_package_tiers` 与三列在 `030` 已建好（`compute_tier` / `autonomy_level`
      都有 CHECK，`risk_class` **没有**——所以读侧自己把「NULL」与「表外值」分开，
      否则列里存着 G9 会看起来像「还没定档」）。
      四条实现要点：① 三列一起写（分三次写会留下「G 变了而 L 还是旧的」半截状态）；
      ② `Fact::Missing` 的轴写 NULL，不补默认值（补 `L1` 会被读成「已确认最低授权」）；
      ③ 待决不写（`TIER_PENDING_NOT_A_CONCLUSION`）；④ 依据三段分别拒
      （`TIER_BASIS_MISSING_FACTS` / `TIER_BASIS_MISSING_WINDOW` / `TIER_BASIS_MISSING_EXIT`）。
      **第三段是收尾时补的**：规范 §二之一要求记录「触发事实、观察窗口**与退出条件**」三项，
      而原先写入侧只拦了前两项——第三项没人管，MUST 就成了「看调用方自觉」。
      判法与另两段不同：只查 `keeps=[` / `updates=[` **两段写了**，不查非空
      （换人重排时 `keeps=[]` 是正当结论），故加了专门的用例钉住这条差别。
      **一处踩坑记在 design D15**：不能在 `impl UnitOfWork` 上加与 `SqliteStore` 同名的
      `append_audit_event`，`delivery.rs` 十几处调用会一起报 `E0034`/`E0592`；
      解法是抽出 `pub(super) fn insert_audit_event` 共用一条 SQL。
      **命令入口**（5.1 的调用点，同时让 `compute_tier` 不是孤岛）：`bod tier decide`。
      三处与仓库惯例对齐的细节：`--current` 默认**从库读**（手填最容易把「维持」判成「升档」）；
      主体按 `USERNAME`/`USER`/`LOGNAME` 认、**不提供 `--as`**；13 个事实名逐个校验
      （拼错会被当成「没观察到」，结论悄悄变成另一条路）。
      读数：`cargo test -p bod --test tier_cli` **8/8**；`store::tiers` 校验用例 **4/4**
      （完整三段放行、缺退出边界拒、空边界仍算写明、缺事实/缺窗口拒）；
      `reach --check` 全 0（基线已重写：总行数 125793→125860，`store` 21799→21866，
      +67 全部是第三段校验与它的用例；档位状态无变化，`audit_log` 这次不变）。
- [x] 5.3 档位用例 5 条：简单确定性输入 → G0 且零模型路径；新反证 → 升档且记录触发；
      无新证据重复触发 → 不改档（复用原决定）；升档不增加预算额度（A01）；
      撤权即时生效且不受档位影响（A02 的「计算停止不构成接受」）。
      **五条全部落地**，跑真实二进制（`crates/bod/tests/tier_cli.rs`，不是库 API）：
      `a_deterministic_input_writes_g0_and_touches_no_model_path`（G0 + `fast_path_basis` + 1 条审计）、
      `a_new_counter_evidence_raises_the_tier_and_the_audit_names_the_trigger`
      （`G0 → G3`，三列 `G3|L2|high`，basis 含 `counter-evidence` 与 `window-2`）、
      `the_same_trigger_without_new_evidence_keeps_the_tier`
      （`maintain`、`G2 → G2`、代次仍 1、审计 +1，因为没有新证据仍算一次判定）、
      `raising_the_tier_does_not_add_budget`
      （预算行数与 `limit_value` 逐项不变——「额度没变但多了一行」同样是扩额）、
      `revoking_authority_takes_effect_without_touching_the_tier`
      （撤权后 `active = 1` 归零，而档位仍 `G2`：撤权不是降档，档位也不是撤权的替代）。
      **另加三条边界**，因为它们是「会静默出错」的那类：待决不写库也不留档位审计、
      拼错事实名被拒、`--resume-condition` 与 `--resume-owner` 只给一半被拒。
      读数：`tier_cli` **8/8**；全量 **1738/0**（58 个测试二进制；当时的树；随后 6.1 加了 2 条，
      现为 **1740/0 / 59**；比上轮记的 1731 多 7 条 =
      `compute_tier` 第 15 条 + `store::tiers` 4 条 + 6.2 的 `compute_tier` 轨迹用例 1 条 +
      `d08_tier_trail` 1 条 —— 上轮那个 1731 是 basis 加退出边界之前、`store::tiers`
      校验用例还没写时的数）；fmt / clippy `-D warnings` clean；
      `migration-check` PASS（28 脚本 / 76 表，**零新增迁移**）；
      `openspec validate --all --strict` 22 passed；`reach --check` 全 0；G-50 PASS。
      **边界**：A01 用的是「预算行与额度不变」，A02 用的是「撤权后档位行不变」——
      这两条证明的是**两者互不牵连**；撤权流程本身由 3.6 的用例覆盖，这里不重复测。

## 6. 门禁与放行

- [x] 6.1 D01 / D06 / D09 端到端各一条：三条都必须同时断言「代次」「缺口状态」「迟到隔离」，
      缺任一项不算覆盖。
      **已落（2026-11-24）**。先落的两条在 `crates/bod/tests/coordination_e2e.rs`
      （用 SQL 种出「七项事实都有行」的包，与 `store/tests/coordination_facts.rs` 的
      `seed_complete` 同一组表、同一口径），后两条在 `crates/bod/tests/coordination_cli.rs`
      （复用现成的 `seed_base` / `seed_capability_ready`）：
      ① `a_complete_package_settles_without_planning` —— 现任适格、证据修订变了 ⇒
      `branch=local-revalidate` / `planning_calls=0` / `generation 1|1` /
      `commit_outcome=not-committed` / `wiring=wired` / 缺口仍 `needs-evidence`；
      ② `the_same_input_triggered_twice_adds_no_generation`（**D09**）—— 同一触发跑两遍，
      两次运行都记 `1|1`、`organization_generations` 0 行、缺口仍是一行且状态不变；
      ③ `d01_a_site_gap_transfer_keeps_the_ci_conclusion`（**D01**）—— 撤掉现任的现场派工许可
      ⇒ `request-adjustment` → `transfer` 落成第 2 代；差量记 `delta_kind=transfer` 与接手者；
      缺口 `resolved`；组级与包侧代次都前进一号、运行记录 `committed|1→2`；
      **已验收的那一行一项都没被改写**（`accepted|art-rev-1|env-1`，且没有行被标成被取代）；
      ④ `d06_a_stale_generation_cannot_write_after_a_transfer`（**D06**）—— 移交落成第 2 代后，
      旧成员带 `--expected-generation 1` 再提交 ⇒ `提交：rejected` +
      「组织代次已变：规划时是第 1 代，当前是第 2 代」；`organization_generations` 仍 1 行、
      `MAX=2`、包侧代次与修订都不回退、新缺口没被关掉；`coordination_runs` 第二行
      `rejected` + `2→2`，拒绝原因写进 `commit_note`（拒绝同样留痕，§16 不在成功路径上打折）。
      **为此补的命令层入口**：`coordination regroup --expected-generation <n>`。
      原先 `expected_generation` 只从库里的新鲜快照读，调用方无法表达「我规划时看到的是第 1 代」
      ⇒ D06 的「旧代次结果不能写入」在命令层造不出来，只能在库层传旧值（不算端到端）。
      现在：传了就作为 CAS 值交给库层唯一那道代次围栏（`expected != current` → `StaleGeneration`），
      不传行为逐字不变。**它只增加拒绝**——声明值大于当前值同样被拒，不构成放行路径。
      `0` 在参数解析阶段就拒（代次从第 1 代起，否则报错会变成「规划时是第 0 代」，
      把参数错误说成代次变了），用例 `a_zero_generation_declaration_is_refused_before_assembly`。
      **三处必须说清的边界，别把这条当比实际更强**：
      (a) D01 的「具备该环境**读取权**」在本库里落成 `grants.permission`（派工许可）——
      库里没有「某主体能读某个现场环境」这张表。所以③覆盖的是「按授权选人 + 差量记录 + 结论保留」，
      **不是**「按适配器能力选人」：候选的 `capabilities` 在 `planning_candidates` 里仍恒为
      `Fact::Missing`（该函数只装授权/容量/独立性），能力缺口驱动的那一类移交依旧选不出接手者。
      缺的不是表，是「候选能力声明从哪来」——那是新决策（新表 or 明确不覆盖），本轮不擅自定。
      (b) D06 只覆盖它前两句（新派发复核授权 / 旧代次结果不能写入）；第三句
      「未知外部副作用进入对账」属 `effect_reconciliation`，6.7 已判定为「保留孤立、入口未接」，
      本条不声称覆盖。
      (c) **D09 的「迟到隔离」不适用**，这是对条目要求的一处反驳而不是放宽：D09 证明的命题是
      「同一输入不重复盖号」，其成立标志恰是**代次不动**；要断言迟到隔离就得先让代次前进，
      与命题互斥。硬塞一条 `--expected-generation` 旧值进去，测的是 D06 的围栏而不是 D09 的。
      D09 的隔离含义由「第二遍仍写 `1|1`、`organization_generations` 0 行」承担。
      读数：`cargo test -p bod --test coordination_e2e` **2/2**；
      `cargo test -p bod --test coordination_cli` **7/7**（原 4 条 + D01 + D06 + 0 代拒绝）；
      全量 **1743/0**（59 个二进制，当时的树；随后 6.5 加 2 条、6.3 加 4 条、6.4 加 1 条，
      现为 **1750/0**）。
- [x] 6.2 D08：同一目标分别以确定性输入与冲突新输入提交，前者 G0、后者升档并可收缩；
      档位轨迹从审计读回。
      **已落（2026-11-24）**：`crates/bod/tests/d08_tier_trail.rs` 一条用例走完四步——
      确定性输入 → 快路径 `首次写定 G0`；冲突新输入（反证 + 现任适格 + 要求 G3）→
      `local-revalidate` `G0 → G3`，三列 `G3|L2|high`；补证后重验 → 仍是 `local-revalidate`
      且 `G3 → G3`（补证不等于降档）；价值下降 + 证据有效 → `descope` `G3 → G2`。
      轨迹从审计读回并**逐段连得上**：`none→G0 / G0→G3 / G3→G3 / G3→G2`，
      后一行起点 = 前一行终点；四次都记了主体与业务时间；预算行数与额度全程不变；
      组织代次仍是 1（档位判定不碰代次）。
      **为此补的一处真实缺口**：原先 `basis` 只记 conversion / 触发事实 / 窗口 / 退出边界，
      **没有「从哪档到哪档」**——档位表只有当前值，历史只在审计里，于是「轨迹可查」其实查不出来。
      已给 `basis` 加 `from=` / `to=`（`compute_tier::basis`），并加用例
      `the_basis_records_where_the_tier_moved_from_and_to`；库里无档位时记 `from=none`
      而不是猜成 `G0`。
      **两处边界要写清，别把这条当「全链路已接」**：① 提交入口是 `bod tier decide`，
      `compute_tier::decide` 目前只有这一个调用点，**协调提交链（`coordination regroup`）不调它**
      ——D08 覆盖的是「档位判定 + 轨迹可查」，不是「协调提交时自动定档」；
      ② 这一层的「成本」只有预算额度可查（`budget_limits`），`planning_calls` 属协调运行，
      由 6.4 的 A-T1 断言。
      读数：`cargo test -p bod --test d08_tier_trail` **1/1**；`compute_tier` **16/16**；
      全量 **1738/0**（58 二进制，当时的树；随后 6.1 加 5 条、6.5 加 2 条，现为 **1745/0 / 59**）；
      fmt / clippy clean。
- [x] 6.3 P01 / P03：候选不足与超出委任额度返回缺口且拒绝扩权扩额（不广播）；
      自审被排除、共享组织根的独立检查者按实际权限判定。
      四条命令层用例（`crates/bod/tests/coordination_cli.rs`，现 **13** 条）：
      ① `p01_a_candidate_shortage_returns_the_gap_and_expands_nothing` —— 现任被撤权、
      项目里没有任何活跃成员 ⇒ 候选 0 人；断言缺口仍 `needs-evidence`、
      `organization_generations` 0 行、`grants` 行数与额度值都没变、
      `budget_limits` 行数与额度值都没变、`outbox_deliveries` 0、
      `project_members` 与 `work_queue` 行数不变，未提交原因进 `commit_note`；
      ② `p01_an_exhausted_quota_is_pending_and_never_raises_it` —— 项目 `calls` 额度已被
      预留满（`reservations` 10/10）⇒ 分支 `pending`、`planning_calls=0`、
      额度行数 / 额度值 / 占用行数全不变；
      ③ `p03_a_self_reviewing_author_is_excluded` —— **追加**一条由产出者本人批准的验收
      （`acceptances` 是追加式表，库层触发器直接拒 `UPDATE`，不能改原行）⇒
      缺口类别 `independence`，移交落第 2 代、接手人 `agent-beta`；
      ④ `p03_a_checker_under_the_same_grant_root_is_not_a_conflict` —— 验收人与产出者
      同属一个 Company / 项目（同一条授权根）但不是同一主体 ⇒ 分支 `local-revalidate`、
      无独立性缺口、代次 1→1。
      **为此补了一处输出**（先补后测，不是为让断言变绿）：待决分支原先只打印
      「研判待决：依据不足或需人决定」，既没有 `unmet` 也没有依据 ⇒ 要求「返回缺口」，
      却说不清缺在哪。现在文本输出多一行「研判依据：field=observed；…」，
      JSON 多一个 `basis` 数组；纯增输出，不改任何判定与写入。
      三处边界，防止把这条读得比实际强：
      (a) 库里**没有父子委派**（`parent_issue_uid` 是工作包层级，不是委派层级；
      管理委派、专项委任、观察委派都是平铺的），所以「子委派额度超限」落成
      「项目级额度耗尽」——证明的是「改组不改预算归属」，**不是**父子额度比对；
      (b) 「无全域广播」以 `outbox_deliveries=0` + 成员表 / 队列表行数不变为据：
      本库没有广播通道，能证明的是「没有产生任何对外投递与派工」；
      (c) 「共享组织根」在本库落成「同一 Company 下的授权根」，库层没有「组织根」这一列，
      所以断言的是「独立性判定不看授权根，只看产出者与批准者是否同一主体」；
      「共享可写上下文」这一项库里还没有标识（无会话 / 上下文键），未覆盖。
      读数：`cargo test -p bod --test coordination_cli` **13/13**。
- [x] 6.4 **A-T1 / A-T2（§16 放行之一）**：复用两客户回滚夹具
      （`crates/bod/tests/delivery_tracking_cli.rs:2352 seed_two_customers`）。
      A-T1 必须**同时**断言：`coordination_runs` 有一行、`branch = local-revalidate`、
      `planning_calls = 0`、`generation_before = generation_after`、另一目标结论仍有效。
      A-T2 必须断言：现任失格时只提交**一个**有效移交、代次前进一号、被取代者的回报只作历史。
      **只断言 `planning_calls = 0` 不算通过**——一个根本没接上的实现也能满足它。
      **更正一处笔误**：本条原写 `branch = direct-revalidate`，实际枚举值是
      `local-revalidate`（`Branch::LocalRevalidate.as_str()`，`coordination_run.rs`）；
      按原写法去断言永远不可能通过。
      **A-T1 的研判段已实测通过**（2026-11-24，`coordination_e2e` 的两条用例）：
      七项事实齐全 + 证据修订变了 ⇒ `branch=local-revalidate`、`planning_calls=0`、
      `generation 1|1`、缺口仍 `needs-evidence`。
      **A-T2 的前两项也已具备**（2026-11-24）：`d01_a_site_gap_transfer_keeps_the_ci_conclusion`
      与 `d06_a_stale_generation_cannot_write_after_a_transfer` 都断言了
      「`organization_generations` 只有 1 行 = 只提交一个有效移交」与「代次前进一号（1→2）」。
      **剩下的第三项「被取代者的回报只作历史」仍未做**，卡点已从 6.1 更新为独立的一条：
      它要的是**旧修订**的推进型写入被拒（`StaleRevision`：包已不是当前修订），
      与 D06 的**旧代次**（`StaleGeneration`）不是同一道围栏。改组入口自己就在写新修订，
      造不出「对旧修订的推进」，需要另一条写路径（交付跟踪里的回报 /
      `delivery` 系列命令）才成立——本轮未做。
      **A-T1 已整条落地**（2026-11-24，`crates/bod/tests/coordination_e2e.rs` 的
      `a_t1_one_rollback_revalidates_locally_and_reuses_the_other_conclusion`）：
      夹具换成本条指定的形状——一个跟踪项 `dt-1`（`issue_uid` 直接挂 `issue-1`）、
      两个客户目标 `t-1`/`t-2` 各有部署观察、验证记录 `verified`，**回滚只发生在 t-1**。
      五项逐条断言：① `coordination_runs` 一行且 `branch=local-revalidate`、
      `planning_calls=0`；② `revalidation_scope=package`（只碰这个包，不是 `group`）；
      ③ `organization_generations` **0 行**（没有提交任何改组，也就没有组织调整建议）；
      ④ 代次 1→1（运行记录与包侧两处都查）；⑤ 另一目标 t-2 的结论**逐字未变**
      （改组前后 `bod tracking --id dt-1 --json` 完全一致），且 `delivery_observations`
      与 `verification_records` 行数不变、`vr-1` 仍 `verified`——「复用另一目标有效结论」
      不能只数行数：行数不变而结论被改成「待核实」同样是失效。
      **为此补了一格输出**：`Assessment.next` 里的 `RevalidationScope` 原先没有任何出口，
      「局部」与「扩大复核」在输出上无法区分（这正是 A-T1 要断言的那一格）。
      现在文本多一行「重验范围：package（只碰这个包）/ group（依赖覆盖不足，要扩大复核）」，
      JSON 多一个 `revalidation_scope`。纯增输出，不改判定。
      **A-T1 的边界（不勾这条的原因之一）**：`local-revalidate` 在本库是**结论**，
      没有重验执行器——证明的是「判成局部重验且没有顺手改写交付侧事实」，
      不是「重验真的执行完了」；「依赖覆盖不足时扩大复核」同理只有判定、没有执行。
      **A-T2 仍卡第三项**：`upsert_work_package_state`（唯一带 `StaleRevision` 围栏的写点）
      只有 `artifact_acceptance::accept` 一个调用方，而**没有任何 CLI 命令到达 `accept()`**
      （全仓 `AcceptRequest` 在 `crates/bod` 下零命中）。所以「迟到旧报告不能推进当前状态」
      在命令层造不出来，只能在库层用旧修订调 `upsert_work_package_state`（1.9 已覆盖，
      但那不是端到端）。要解开它得先有成果验收的命令入口——**更正**：原文写「那是 B4 的另一半」
      是术语错误，B4 是本 Change 第 4 组（装配 → 选分支 → 提交前 CAS）、已落完，不含验收；
      准确说法是**切片 1 欠下的执行生命周期命令层**，范围判断与代价见 design **D23**，
      已作为 Non-Goal 登记。因此本项与 1.11 同命运：**等上游切片，不靠本 Change 内部推进**。
      **2026-11-24 复核（卡点未变）**：`grep -rn "AcceptRequest" crates/bod/src crates/bod/tests`
      → **0 命中**；全仓 16 处引用全在 `bod-app`（`artifact_acceptance` 4 / `handoff_event` 5 /
      `control_api` 3 / `coding_integration` 2 / `first_use` 2）。也就是说 `accept()` 有五个
      应用层调用方、**零个命令入口**，与上轮结论一致。
      读数：`cargo test -p bod --test coordination_e2e` **3/3**。
      **2026-11-24 规格核对又挖深一层（design D25 缺口 ①）**：第三项缺的不只是入口。
      迟到守卫在 `upsert_work_package_state` 第一行的 `ensure_current_revision`
      （`store/generations.rs:347—367` 只 `SELECT`、不写）就返回 `StaleRevision`，
      **那一行回报一行也留不下**。所以「被取代者的回报只作历史」要成立，除入口外还得有
      **留存载体**（一张回报表）；现在规格里有这句话、库里没有这张表。本项因此比 1.11 / 3.4
      多欠一件事，不再与它们完全同因。
      **2026-11-24 裁决丙（D25 缺口 ①，最后一条裁决）**：判「不加留存表，收窄 delta」。
      `spec.md` 的 R3 改为「代次不匹配的写入 MUST 被拒绝并返回稳定错误，MUST NOT 推进现状，
      MUST NOT 改动代次；被拒回报的正文不被留存」，场景 S1 去掉「保留该回报为历史事实」。
      所以本项第三项**由「欠账」变「范围外」**：A-T2 的验收口径现在是前两项（只提交一个有效
      移交 + 代次前进一号，已有 `d01_...` / `d06_...` 钉住），第三项不再作为未勾理由。
      ~~条目本身仍不勾——原因换了：A-T2 只差「命令层造不出旧修订写入」这一层（1.9 库层已覆盖），
      与 1.11 同一上游；而「留作历史」这句已不存在于 delta，不许再拿它当理由。~~
      **2026-11-24 第三次更新（本条由此勾选）**：上面划掉的那句是**裁决丙之前的旧话**，自相矛盾
      ——它把「第三项」当成未勾理由，而裁决丙刚把第三项整条移出 delta。移出之后 A-T2 只剩两项，
      且两项由 `d06_a_stale_generation_cannot_write_after_a_transfer` 在**同一次流程**里钉住：
      改组成立后 `organization_generations` 计数 **1**（只提交一个有效移交）、`MAX(generation)`
      = **2** 且运行记录 `committed|1→2`（代次前进一号）、随后带旧代次的提交记 `rejected` 且
      `2→2`、被拒不改缺口（仍 `needs-evidence`）。A-T1 由
      `coordination_e2e::a_t1_one_rollback_revalidates_locally_and_reuses_the_other_conclusion`
      五项断言整条落地。**A-T2 没有同名用例，照实说**：承载它的是 `d06_...`，不是 `a_t2_*`；
      不为改名新建重复用例，归档后按 case ID 追 A-T2 的映射就是这一行。定性依据见 design D27 六。
      读数：`cargo test -p bod --test coordination_cli` → **13 passed; 0 failed**（本轮实跑）。
- [x] 6.5 **§16 放行之二：过期注入**。复用 C02/D06/MP-T2 的撤权与旧修订注入：
      在规划之后、提交之前改变授权或目标修订，确认建议未写入权威状态、未产生受控外部动作、
      `coordination_runs` 记为 `Rejected`（含原因）。
      **已落（2026-11-24）**，两条命令层用例（`crates/bod/tests/coordination_cli.rs`）：
      ① `a_revoked_dispatcher_cannot_land_the_transfer`（**撤权注入**）——
      撤的是**跑这条命令的主体**（`cli-actor`，撤权修订 4 > 它的派工授权修订 2），
      不是现任。研判照旧走 `request-adjustment`（它不知道也不该知道谁在跑命令），
      提交时库层重读 `dispatch_standing` ⇒ `GENERATION_ACTOR_NOT_AUTHORIZED`
      （「撤权即时生效，规划时的授权结论不能用」）；`organization_generations` 0 行、
      包侧指针仍 `null`、缺口仍 `needs-evidence`、`outbox_deliveries` **0**（受控外部动作零新增）、
      运行记录 1 行 `rejected|1→1` 且 `commit_note` 写明失的是派工权。
      ② `a_drifted_revision_cannot_land_the_transfer`（**旧修订注入**）—— 先让别人的改组
      把指针推到 r2，再拿按 r1 算的差量提交 ⇒ `GENERATION_REVISION_DRIFTED`
      （「业务修订在规划后被改为 r2（规划时是 r1）」）；代次仍 2、指针没被盖回、
      新缺口没被关掉、`outbox_deliveries` 0、运行记录 `rejected|2→2`。
      **这条与 D06 不是同一道围栏**：D06 撞的是旧**代次**（`StaleGeneration`，代次变了），
      这里代次没变，撞的是**修订指针被改**（`RevisionDrifted`）。
      **一处方法论要写清**：这套命令是「装配 → 研判 → 规划 → 提交」一次跑完（design D22 一），
      没有「重跑一次提交」的入口，所以注入方式是**先改库、再跑命令**，
      而不是「命令跑一半停下来改库」。这决定了能注入什么：
      授权与修订都是**提交这一刻**由库层重读的，因此都能端到端证明；
      而「研判时的快照 vs 提交时的库」之间的时间窗本身无法在单进程里制造——
      真要制造只能拆命令，那会引入 D22 一要避免的「把研判时说的当成提交时的」。
      读数：`cargo test -p bod --test coordination_cli` **9/9**；全量 **1745/0**（59 二进制）。
- [x] 6.6 读数：`cargo test -j 2`（含 `-p xtask` 单跑）、clippy、fmt、`verify --stage P0`、
      `openspec validate --all --strict`、`reach --check`；跨平台由 `xtask cross` 判定后如实记录。
      **已跑（2026-11-24，当前工作区 = 6.1—6.4 全部改动之后，未提交）**。环境：
      `PATH` 前置 `~/.rustup/toolchains/1.96.0-x86_64-pc-windows-msvc/bin`，
      `CARGO_TARGET_DIR=C:/Users/32791/AppData/Local/Temp/bod-target`。逐条读数：
      | 门禁 | 命令 | 读数 |
      |---|---|---|
      | 全量测试 | `cargo test --workspace -j 2` | **1750 passed / 0 failed**，退出 0；**59** 个 `test result` 段 = 56 个测试目标（51 个 `tests/*.rs` 集成 + 5 个 `unittests`）+ 3 个 doc-test 段（全 0 条） |
      | xtask 单跑 | `cargo test -p xtask -j 2` | **53/53**，退出 0，71.40 s（`reach::tests::repository_scan_is_self_consistent` 单条 >60 s，是耗时来源） |
      | clippy | `cargo clippy --workspace --all-targets -- -D warnings` | **clean**，`Finished` 无 warning（缓存命中，1.38 s） |
      | fmt | `cargo fmt --all -- --check` | **clean**，退出 0 |
      | 验证索引 | `cargo run -p xtask -- verify --stage P0` | **PASS**，退出 0；`[G-50] N/M/K = 91/92/68`——规格引用 91 项、登记绑定 92 条、implemented **68**、planned **24**、unverified **0**，缺失引用 0、结构问题 0；提示 1 条（索引中未被规格引用的 `I-72`，既有状态，非本轮引入） |
      | G-50 | `cargo run -p bod -- verify-index` | **G-50: PASS**，退出 0 |
      | 规格 | `openspec validate --all --strict` | **22 passed / 0 failed**（22 items） |
      | 可达性 | `cargo run -p xtask -- reach --check verification/reach-baseline.tsv` | **新增不可达 0 / 退化 0 / 改善 0 / 消失 0**，退出 0；结论「没有新增不可达模块，也没有退化」 |
      | 迁移 | `cargo run -p xtask -- migration-check` | **PASS 28 个迁移脚本 / 76 张必需表**，无破坏性 DDL（零新增迁移，与 5.2 之后的读数一致） |
      | 跨平台 | `cargo run -p xtask -- cross --worktree --explain` | **退出 0**，判定「可以只跑单平台」：改动 **73** 个文件，覆盖 208 个 `.rs` 的条件编译扫描里**未触及平台分叉与构建配置**（扫描基数 4 个分叉文件 / 10 处条件编译）；输出原话「本次改动只需 Windows 全量；push 后 CI 仍会跑 Linux 全量」 |
      **跨平台这条要说清它证了什么、没证什么**：`xtask cross` 是**静态分叉扫描**（看 diff 有没有碰
      `cfg(unix)`/`cfg(windows)` 一类分支与构建配置），不是「已在 Linux 上跑过」。
      所以本轮的诚实表述是「**不需要**在 Linux 上重跑」，而**不是**「Linux 上已通过」——
      真实 Linux 全量仍由 push 后的 CI 承担，本机没有第二平台读数。这与 6.6 原文
      「由 `xtask cross` 判定后如实记录」一致：判定的产出就是「要不要跑」。
      **这组读数的适用范围**：全部来自**当前工作区**（未提交，含 p8/p9 多轮改动），
      不是某个 commit 的快照；一旦再改代码（例如解开 6.4 的第三项或动 3.4），
      表里每一行都要重跑，不能引用到那时。**这组读数也不改变任何未勾项的状态**：
      0.7 / 1.11 / 3.1b / 3.4 / 3.5 / 4.1 / 6.4 仍然未完成，原因各自写在各条里，
      与「门禁全绿」不矛盾——门禁测的是**已写的代码有没有坏**，不是**没写的有没有写**。
      **2026-11-24 20:50 复跑（当轮在 `coordination_cli` 里加了四条断言，属代码改动，必须重跑）**：
      `cargo test --workspace -j 2` → **1750 / 0**、**59** 个 `test result` 段——与上表**逐个数字相同**
      （只加断言、没加用例，故计数不变，这也反过来证明新增断言落在既有用例里）；
      `cargo test -p bod --test coordination_cli` → **13/13**；clippy `-D warnings` clean（42 s 全量重编）；
      fmt clean；`verify --stage P0` 仍是 `91/92/68` + `[G-50] PASS`；`reach --check` 仍 **0/0/0/0**；
      `migration-check` 仍 **PASS 28/76**；`cross --worktree` 仍「改动 73 个文件、未触及平台分叉 →
      可以只跑单平台」。**上表因此仍然有效**，但它的计时（71.40 s / 1.38 s）属于复跑前那一轮。
      **2026-11-24 21:55 再复跑（6.8 裁决甲动了 `store/gaps.rs`、`029` 迁移、`store/tests/gaps.rs`）**：
      `cargo test --workspace -j 2` → **1751 / 0**、**59** 个 `test result` 段、**56** 个测试目标
      （比上表 +1 条，正是新增的 `a_resolved_gap_cannot_be_superseded`；段数与目标数不变，
      说明是加在既有测试目标里）；`cargo test -p xtask -j 2` → **53/53**（31.31 s）；
      clippy `-D warnings` clean（13.90 s）；fmt clean；`verify --stage P0` → `[G-1] PASS`、
      `[AGENTS] PASS`、`[G-50] N/M/K = 91/92/68` + PASS（与上表逐个数字相同）；
      `bod verify-index` → **G-50: PASS**；`reach --check` → **0/0/0/0**；
      `migration-check` → **PASS 28/76**（加触发器不算破坏性 DDL，脚本数与表数都没变）；
      `cross --worktree` → 改动 **73** 个文件、未触及平台分叉 ⇒ 仍「可以只跑单平台」；
      openspec **22 passed**。**一个构建故障照实记**：首轮 `cargo test` 报
      `couldn't read .../build/libsqlite3-sys-*/out/bindgen.rs (os error 2)`——
      是上一次中断留下的半个 OUT_DIR，删掉 `debug/build/libsqlite3-sys-*` 后重编即恢复；
      与 `LNK1104` 不同源，不是链接拦截。
- [x] 6.7 **孤岛处置表**：给 `xtask reach --crate bod-app` 列出的孤岛逐个判定
      「复用 / 保留孤立（写明理由）/ 删除」，不留空项。
      **读数是 13 个孤岛 / 14996 行**（`reach --crate bod-app --all`），与原条目的
      「14 个 / 16275 行」精确对上——差额正是 `collaboration_plan`（1279 行）在 4.5b 后转
      `live`：`16275 − 1279 = 14996`，`14 − 1 = 13`。**判据「孤岛行数不得高于 16275」满足。**
      判定依据一律取自各模块头写明的边界（不是猜测），逐行如下：

      | 模块 | 行数 | 判定 | 依据 |
      |---|---|---|---|
      | `scope_boundary` | 1278 | **复用** | P2 3.5，回答「这条命令指向的对象归谁」，自称「只按 `Active` 状态归属、不改 issues」。**改组盲区一（越界）**：`transfer` 现在只按 `granted_scopes` 判范围，不看专项委任边界 ⇒ 移交前应问它 |
      | `staff_continuation` | 2297 | **复用** | P2 3.2，换人时「现有执行与历史记录的处置投影」，`Directive` 里**没有** `Cancel`/`Restart`/`Redo`。**盲区二（员工继续性）**：`transfer` 不产出「哪些执行不被停止、哪些反馈不失效」 |
      | `history_continuity` | 1849 | **复用** | P2 3.4，换人前后逐字段比对，把「已发生的改写」变成可核对差异。**盲区三（历史不变）**：`commit_regroup` 写代次行，但不比对 issues/acceptances/账本是否被动过 |
      | `continuation_card` | 1439 | **复用** | P2 2.5，接续可见性（可接续等级 / 已保留成果 / 仍缺内容 / 旧执行是否停止），只读投影。**盲区四（接续可见）**：移交后没有任何输出告诉人「还剩什么没接上」 |
      | `openspec_integration` | 1703 | 保留孤立 | P3 1.1—1.6，规格↔任务↔工作包映射，只回答四个问题、不写库。**它孤立的根因是 v1.0 的两个槽位被 D10 替换掉了**：`spec_commit` 的来源本是「Change 目录的确定修订」、`task_map_digest` 的来源本是「tasks.md 每行的稳定 ID」，两个都被换成 `assessment_digest` 与 `evidence_revision + generation` ⇒ P9 不再消费它。未来「规格驱动生成工作包」才需要 |
      | `catalog_upgrade` | 1911 | 保留孤立 | P5 1.1—1.5，协作配置包的安装/升级/卸载边界。属目录安装域，入口是安装命令，P9 不涉及；模块有完整四段设计，不是死码 |
      | `effect_reconciliation` | 1151 | 保留孤立 | P2 2.3，Unknown 效果的 `effect_id` 对账与不可信 hint 过滤。属执行效果对账域，入口在「Unknown 效果查询」路径，尚未接 |
      | `merge_queue` | 880 | 保留孤立 | P3 3.1—3.5，多工作区隔离与受控合并，自称「不执行 git 命令，产出 ticket 由宿主交给真实 git」。需要真实 git 执行器接入，属多工作区域 |
      | `desktop_lifecycle` | 810 | 保留孤立 | G-51 桌面生命周期判定，消费者是 `apps/desktop` 的 Tauri 壳（feature `tauri-shell`），本仓无该生产入口 |
      | `remote_partition` | 571 | 保留孤立 | P6 2.3/2.4，远程分区与恢复核对，属容灾域 |
      | `maintenance` | 477 | 保留孤立 | P4 3.6，维护提案（去重/有界/不装健康），需调度触发，属发布治理域 |
      | `backoff` | 349 | 保留孤立 | P0 D2 3.5，把 `bod-core::queue::evaluate_retry` 落到队列状态。主体逻辑在 `bod-core`，本模块是编排薄层，入口在队列 worker |
      | `resource_state` | 281 | **删除** | P0 D1 2.4—2.5，**全文只有一个 `pub use` 加一段 tests**，没有自己的逻辑。它是 re-export 壳，无人引用（孤岛即证据），消费方直接 `use crate::domain::*` 即可。本轮**只判定不执行**：删它要同时改 `lib.rs` 的 `pub mod` 并确认无跨 crate 使用者，且它不是 P9 引入的，不属本 Change 改动范围 |

      **这张表怎么用**：四个「复用」不是装饰——它们一一对应改组的四个盲区（越界 / 员工继续性 /
      历史不变 / 接续可见）。接线属于新工作，按 `admit` 那类「复用先抽纯函数」的思路做：
      这四个模块都是**只读投影**（模块头均写明不写库），所以复用方式是「改组前问它、改组后读它」，
      不需要改它们的写路径。**本轮只出判定，不动代码**：6.7 的判据是「孤岛行数不超 16275」，
      已满足（14996）；把四个复用真接上会让孤岛减少，那是额外的收益，不是这条的完成条件。
      仍然要说清：**判定表不等于接线**，`transfer` 现在依旧不问这四个模块。
- [x] 6.8 **规格 delta ↔ 任务 ↔ 证据的双向核对**（归档前置，新增于 2026-11-24）：
      逐条确认 `specs/adaptive-collaboration/spec.md` 的 MUST 有没有落点，避免
      `openspec archive` 把未实现的要求同步进 `openspec/specs/`。
      **做法**：8 条 Requirement / 18 个 Scenario / 逐子句的 MUST，落点只认 `#[test]` 的
      `fn` 名与库层约束（不认任务勾选），对不上再读实现确认「真没有」还是「名字不同」。
      **结果全在 design D25**（表 A 逐条落点、表 B 七条缺口、三次裁决），此处只记结论：
      ① R3-S1「旧代次结果只作历史」**无载体**——迟到守卫在写任何行之前就返回，回报被丢弃；
      ② R2-S2 与 R1-S2 在「旧行已 resolved」上**要求相反**，`supersede_gap` 与 `029`
      都不拦 `resolved → superseded`，生产暂无调用方，属潜在冲突；
      ③ R8 第一条 MUST（接受执行者提交的移交意图）**无落点**，③ 只落职责一项
      （`commit_regroup` 不碰 `leases`/`outbox_deliveries`）；
      ④ R1-S2 在生产无写者（`open_or_touch_gap`/`supersede_gap` 仅用例调用，生产只 `resolve_gap`）；
      ⑤ R6「不重复通知」无对象（本库无通知子系统）；
      ⑥ R4-S2 三项无单条用例同时断言（branch↔calls 的 CHECK 使其联合可推，低风险）。
      **这条只报告，不替三次裁决做主**：R2-S2 ↔ R1-S2 的取舍、R8 的收窄、R3-S1 的
      「要不要留存表」都写在 D25 末尾，动它们就是改规格主张，得单独决定。

      **裁决甲已执行（同日，裁决即 D25 缺口 ②）**：判「已解决的缺口不得被取代」——
      规格里「换窗口 → 旧行变被取代」与「结论再次不足 → 保留旧的已解决记录」冲突，
      后者是专门为已解决情形写的，故优先。三处改动：
      ① `store/gaps.rs::supersede_gap` 的守卫从 `== Superseded` 改为 `!state.is_open()`，
      `Resolved` 现在报 `IllegalTransition { from: Resolved, to: Superseded }`；
      ② `029_coordination_gaps.sql` 新增具名触发器 `coordination_gaps_resolved_is_not_superseded`
      （绕过 store 直接 `UPDATE ... SET state='superseded'` 也拦，报错「已解决的缺口不得被取代」）；
      ③ 新用例 `a_resolved_gap_cannot_be_superseded` 同时钉应用层与库层，并断言
      `resolved_by_revision` 仍为 9、`superseded_by` 仍为 NULL（**失败的写入不得留痕**）。
      同时把 `spec.md` 的 R1 写清（换窗口「旧缺口尚未关闭时」才变被取代）与 design D14
      的转换矩阵（`resolved → superseded` 由 ✅ 改为 ❌，原写法与 R2-S2 冲突）。
      **代价照实记**：已解决的旧行不再显示「被新行取代」，但新行自带新窗口、
      旧行的关闭依据仍在列里 —— 「为什么关掉」与「后来在哪个窗口重现」两件事都读得出来。
      读数：`cargo test -p bod-app --lib gaps` **14 passed / 0 failed**（其中
      `store::tests::gaps` **7/7**，新增一条）；本项此后**改了 `.rs` 与 `029`**，
      故 6.6 那组读数的「未改代码」前提失效，门禁需重跑，结果记在下一段。
      `openspec validate p9-adaptive-collaboration --strict` valid、`--all --strict` 22 passed。

      **裁决乙已执行（同日，裁决即 D25 缺口 ③④）**：判「R8 收窄」——delta 只主张能兑现的。
      具体：`spec.md` 的 Requirement 由「**主动**移交只改分工不改预算归属」改名为
      「**组织调整**只改分工不改预算归属」，正文改成四条有落点的 MUST（职责与包侧代次同事务
      更新 / 不动预算额度·占用·账目 / 无接手者保留未决责任与原因 / 同一缺口同差量不追加第二次
      代次），并加一段「范围」说明；移出的三处：「接受执行者提交的移交意图」「租约 / 预算预留 /
      派发意图」「同一**意图**重放」。场景同步改词（「执行者请求移交」→「研判因现任失格请求调整」，
      「移交被采纳」→「调整被采纳」）。
      `proposal.md` Non-Goals 新增一条，把三条硬理由（无执行者侧入口 / 租约与派发意图无写入路径 /
      预算预留与 A01 及 5.3 冲突）与代价（迟到回报在命令层仍无证据）写全。
      连带：3.4 **性质变更为「范围外」**（仍不勾，但不再是欠账），3.5 标题与第 ④ 条口径同步改。
      **这一步只动文档、没动代码**，故 6.6 的门禁读数不受影响；`openspec validate` 复跑见下。
      读数：`openspec validate p9-adaptive-collaboration --strict` valid、
      `--all --strict` **22 passed**；勾选计数仍 **42 / 49**。
      **裁决丙已执行（同日，裁决即 D25 缺口 ①，三条裁决的最后一条）**：判「不加留存表，
      收窄 delta」——`spec.md` 的 R3 正文改为「代次不匹配的写入 MUST 被拒绝并返回稳定错误，
      MUST NOT 推进现状，MUST NOT 改动代次；被拒回报的正文不被留存」，加一段「范围」说明；
      场景「旧代次晚报」的 THEN 去掉「保留该回报为历史事实」，改为「拒绝并返回稳定错误，
      状态与代次均不变」。
      `proposal.md` Non-Goals 新增一条（三条理由：无回报留存表 / 无回报入口 / 守卫在写任何行前
      返回 `StaleRevision` 且事务回滚）+ 代价（事后只能看到「状态没变」，看不到「谁试过一次
      旧代次的回报」）。
      连带：6.4 第三项**由「欠账」变「范围外」**（A-T2 验收口径只剩前两项，已由 `d01_...` /
      `d06_...` 钉住）；3.5 第 ③ 条划掉，该条**由 4 条中 3 条覆盖改为实做 3 条并勾选**——
      要说明清楚：这不是新写用例，是少了一条主张，残留命题由三条既有用例覆盖；
      计数 **42 / 49 → 43 / 49**（3.5 勾了，条目总数不变）。
      读数：`openspec validate p9-adaptive-collaboration --strict` valid、
      `--all --strict` 见下方复跑；**本轮未改任何 `.rs`**，6.6 门禁读数仍有效。

- [x] 6.9 **归档前预检（只读，不归档）**：核对「现在能不能归档」。结论是**不能**，
      四条理由与三条顺带更正如下。
      **前提**：`openspec` 1.15.0 的 `archive` 只有 `-y / --skip-specs / --no-validate /
      --json / --store`，**没有 `--dry-run`**（`openspec archive --help` 实测），
      所以本轮**没有实跑归档、也没有用 `--yes` 试跑**——那会移动 `openspec/changes/` 下的目录。
      **① 归档前置不满足**：`openspec/config.yaml` 的 `archive.guidance` 第一条是「仅当该阶段
      退出证据齐全且 `openspec validate --strict` 通过后归档」。`validate` 过了
      （`p9` valid、`--all --strict` **22 passed**），但**退出证据不齐**——6 项未勾。
      这一条是硬前置，不是风格问题。
      **② 验证索引里零登记（新发现，比 ① 更实）**：
      `grep -rn "组织代次\|缺口按逻辑键\|adaptive-collaboration" verification/` → **空**。
      `verify --stage P0` 的 `G-50` 报 `N/M/K = 91/92/68`（implemented 68 / planned 24 /
      unverified 0），**不含**本 capability 的任何一条。归档后 `openspec/specs/` 会多出 8 条
      需求、`verification/` 里一条绑定都没有 ⇒ 直接违反 config 的「由单一归档入口把 capability
      增量同步到 `openspec/specs/`，随后核对现行规格与验证索引一致」。
      ~~补登记要按 §39 逐条给「模块 + 用例 + 证据」，不能为凑数加条目（同 3.1a 的教训）。~~
      **这条预判已在 6.10 被更正**：§39 里没有本能力的编号（不变量表到 78 号、门禁表到 52 号，
      逐行看过没有缺口/代次/档位；§39.14 的执行入口计划也没有对应模块），所以「按 §39 补登记」
      做不到——真要做只能自编 53 号以后的门禁编号。改按 config §8 的后半句「或方案文档章节」绑定，见 D26。
      （**写法说明**：这里刻意不写编号字面量。`verification_registry::references_in` 是**字面提取**，
      任何形如「字母-数字」的记号都会被当成「本 Change 声称要登记的绑定」；归档后若把本文件的
      proposal/tasks 加进 `BINDING_SOURCES`，这些反例就会变成假的「缺失引用」。见 D26 末段。）
      **③ Requirement 名无冲突（可以放心用 ADDED）**：8 条需求名逐一在 13 个现行规格里查
      （`缺口按逻辑键去重` / `缺口关闭必须绑定证据修订` / `组织代次` / `每次协调运行` /
      `研判只在现分工` / `无有效差量` / `计算档位与治理级` / `组织调整只改分工`）→ **全部零命中**；
      `openspec/specs/adaptive-collaboration/` 目前不存在。所以归档会新建一个 capability 目录，
      不会覆盖既有条目，也不需要 MODIFIED/REMOVED。
      **顺带更正一：`proposal.md` 的 Impact 四处与实现不符**（本轮已改）——原写「新增 2 张表 +
      `work_package_states` 或认领表增加代次列」，实际是 **3 个脚本 / 4 张表 / 零 `ALTER`**
      （`028`→`coordination_runs`、`029`→`coordination_gaps`、`030`→`organization_generations`
      + `work_package_tiers`，`grep -cE "^\s*CREATE TABLE"` 逐个核过）；原写「入口在切片 1 的
      命令层之上」这个前提不成立（D23）；原写「新增条款映射登记到 v3 报告 §7.2」**未兑现**
      ——§7.2 是范围定义，只有验收 ID、没有条款映射表。
      **顺带更正二：R6 场景 THEN 的「也不重复通知」已删除**。本库没有通知子系统
      （`store/generations.rs:131` 只有注释），这句归档后会成为一条**永远无法验证**的 THEN。
      原判「记不适用」不够——归档就是把 delta 变成现行规格，所以直接删掉该子句。
      **顺带更正三：上游文档仍写旧口径，本轮不动**。`docs/bod...v1.3.4` 与
      `docs/reports/v3-spec-review-and-refactor-plan.md` §7.2 里仍写「主动移交接线」
      「迟到回报只作历史」；那是历史规格与当时的计划，**不做回溯改写**，
      差异由 design D24 / D25 解释。
      **结论**：现在归档会把「8 条需求零验证绑定」和「6 项未完成的退出证据」一起落进主线规格。
      要归档得先做两件事：把 6 项未勾逐条定性（4.1 / 1.11 / 6.4 / 3.1b 属欠账，3.4 属范围外，
      0.7 属判据未触发），以及给 8 条需求补 §39 口径的验证绑定。本项只做预检，两件事都未做。
      **第二件已由 6.10 完成**（改按章节绑定、不进 `gates.yaml`；判据见 D26）。
      **第一件已由 design D27 完成**（2026-11-24）：六项逐条定性。
      **3.1b 已于 2026-11-25 按 (b) 收窄**（6.12）：不再阻塞归档。
      0.7 / 1.11 / 3.4 不阻塞（判据未触发 / 等上游命令层 / 已裁决收窄），4.1 已被 4.1a—d 替代，
      6.4 已勾选。归档只剩「91 这个计数改不改」一件人的决定。
      读数：`openspec archive --help`（无 `--dry-run`）、`grep` 三条、`verify --stage P0` 的
      `G-50 91/92/68`；**本轮未改任何 `.rs`**。
- [x] 6.10 **8 条需求的验证绑定（按章节，不编号）**：给 `spec.md` 每条 Requirement 加一行
      `> **绑定**`，指向 v1.3.4 的具体章节并附承载断言的真实用例名；同时判定**本能力不进
      `verification/gates.yaml`**。判据与更正见 design D26。
      **为什么不是「按 §39 登记门禁」**（更正 6.9 的预判）：权威编号表 `V2.9.8` §39.11 / §39.12
      只到不变量 78 号、门禁 52 号，逐行看过没有缺口对象、组织代次、计算档位任何一条；§39.14 的
      「执行入口计划」也没有本能力的模块行（`grep "coordination_facts\|compute_tier\|store::gaps\|generations\|tier"`
      在 V2.9.8 里**只有 1 处**命中，是第 859 行的 `trust_tier`，与本能力无关）。v1.3.4 自己用 D01—D09 / A01—A06 / A-T1—A-T4 / P01—P03，
      `grep -oE "\b[IG]-[0-9]+"` **零命中**。所以「按 §39 补登记」只能靠自编 53 号以后的编号，
      属造条目；config §8 允许的另一条路是「绑定方案文档章节」。
      **8 条各绑到哪**：① 缺口五态 → §0.4「状态、数据与契约」证据缺口行；② 关闭绑证据 →
      §0.4 同表 + §2 D5 写入不变量；③ 代次 → §2 D4 写入不变量 + §4.1「无实质差量保持代次」；
      ④ 六项记录 → §16（该段逐字列出六项）；⑤ 研判条件 → §4.1「任务研判」行与流程图；
      ⑥ 无差量不产生新代次 → §3 第 2 步 + §4.1；⑦ 档位 / 治理级 → §4.1 档位转换表与三条轴独立；
      ⑧ 组织调整 → §4.1 转换表第三行 + §0.4「改组决定」行。每条都附了真实用例名
      （`store::tests::{gaps,generations,tiers}`、`bod-core::coordination` 17 条、
      `store::tests::coordination_facts`、`tests/coordination_{cli,e2e}`、`tests/tier_cli`、
      `tests/d08_tier_trail`）。
      **顺带发现（归档后会让 G-50 变红，不是现在）**：p9 文档引用了 `I-51` / `I-72` / `G-4`，
      而 P0—P7 的 proposal/tasks **从未引用过它们**（`grep -rho` 计数 0 / 0 / 0；
      G-1 → 2、G-50 → 5、G-51 → 4）。一旦归档后把 p9 加进 `BINDING_SOURCES`，
      `report.referenced` 会 **91 → 94**，`coverage_counts_cover_all_active_change_sources`
      的 `assert_eq!(report.referenced, 91)` 随即失败。这三个 ID 在 `gates.yaml` 都已登记
      （`gaps` 为空），所以要改的只是计数口径——由人决定并留注释，不静默改断言。
      读数：`grep -c "> \*\*绑定\*\*" spec.md` = **8**（8 条 Requirement 各一行）；
      `openspec validate p9-adaptive-collaboration --strict` **valid**、`--all --strict` **22 passed**；
      `verify --stage P0` 的 `G-50` 仍 **91/92/68 PASS**（本轮未动 `gates.yaml`，也未改 `.rs`）。
      **踩坑照记**：第一版绑定写成三到六行的说明，`--strict` 立刻把 p9 判为 invalid——
      `> **绑定**` 属需求正文，5 条因此超过 500 字上限（`ADDED "..." Requirement text is very long`）。
      压成单行后恢复 valid。所以绑定行必须短：论据放 `design.md`，`spec.md` 只留锚点与证据名。
- [x] 6.12 **3.1b 收窄为 Non-Goal**（2026-11-25 接管裁决，走 D27 的 (b)）：
      proposal What Changes 删掉「把 `admit()` 接到真实缺口与代次」；Non-Goals 新增一条，
      理由与 3.4 相同——卡点是事实源不存在，填空表假绿。3.1b 条目改为范围外、仍不勾。
      归档阻塞项从「3.1b + 91 计数」变为只剩「91 计数」（归档时人工决定 p9 是否进
      `BINDING_SOURCES`）。**本项只动 .md。**
- [x] 6.13 **归档前置四问 + R4-S2 单条读数**（2026-11-25，见 design D28）：
      ① 8 条需求名逐个 `grep -rl` → **每条只命中本 delta 一个文件**，零重名；
      ② `referenced == 91` **不动**——`BINDING_SOURCES` 是显式列表且止于 `p7-tasks`
      （`verification_registry.rs:57—108`），归档只移目录不改 `.rs`；人工加入才会 91→94
      （D26 实测 `I-51` / `I-72` / `G-4` 在 P0—P7 各 0 命中），裁决为**不加**；
      ③ 支持矩阵开 **§15**，0 Supported / 8 Unverified / 0 Planned，与 §13 缺渠道、§14 缺回执分开写；
      ④ 18 个场景都有落点，但三处断在别处：R4-S2 缺「同一条运行记录」、R3-S1 只能证「一行也没写」、
      R3-S2 无真实并发样本——第一条**改断言**，后两条写进 §15 的 `仍缺`。
      R4-S2 的补法：把三条各查一列的断言合成一条
      `SELECT planning_calls || '|' || commit_outcome || '|' || generation_before || '→' || generation_after`
      → **`1|committed|1→2`**，判据从「三项各自成立」变成「同一次运行同时满足三项」。
      读数：`cargo test -p bod --test coordination_cli` **14 passed / 0 failed**（改后实跑）。
      **本条只改一条断言与三处文档（含 `docs/spec-notes/p0-support-matrix.md` §15、§13 尾行）。**
