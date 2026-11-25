# Tasks: P11 可恢复交付

> 规格来源：规范 v1.5.1 §一之三 LR01、T05、MP-T6；架构 §7、§14。
> 1.x 零新表。2.x 依赖 P10 1.2 分发意图表。勾选必须附命令与读数。

## 0. 定案

- [x] 0.1 确认栈约束：不引 Tokio/Axum/Vue（ADR-0001/0002）。写进 design D6。
- [x] 0.2 确认纠正对象不复用 `delivery_corrections`。写进 design D3。
- [x] 0.3 迁移号：纠正表 032；027 归 P10；031 仍预留。写进 design D4。
- [x] 0.4 `Permission::Read` 枚举与 `as_str`/`parse`（无迁移，不改 `is_visible`）。
      验证：`bod-core` `permission_read_round_trips_and_unknown_text_is_rejected`。

## 1. LR01 接续投影（本切片）

- [x] 1.1 `bod-app::resume_inspect`：从 `issues` / `work_package_tiers` /
      `organization_generations` / `coordination_gaps` / `outbox_deliveries` 装配
      `ResumeSnapshot`。未知动作单独列出。缺项目返回空快照。零写入。
      验证：`cargo test -p bod-app --lib resume_inspect` **2/2**
      （空项目代次 1 且不写库 / 有包 + 本公司 unknown 列出、外公司与 confirmed 排除）。
- [x] 1.2 CLI `bod coordination resume --db --project [--company] [--json]`。
      只读挂载。生产调用 `SqliteStore::inspect_resume`。
      验证：`cargo test -p bod --test coordination_cli resume_lists` **1/1**。
- [x] 1.3 门禁（本切片定向，未复跑全量 1751）：fmt clean；clippy `-p bod-core -p bod-app -p bod
      --all-targets -D warnings` clean；`reach --check` **0/0/0/0**（模块 103 / 126192 行，
      `resume_inspect` 经 `store::coordination` 可达）；`openspec validate --all --strict`
      **23 passed**（新增 p11）。全量 workspace 本轮未复跑。

## 2. T05 / MP-T6 部署纠正（P10 1.2 之后）

- [x] 2.1 迁移 032：纠正意图表（原动作标识、目标、获准版本、独立授权引用、幂等键）。
      只建表/索引/trigger。断言：未授权请求库层或入口层拒绝且 outbox 零新行。
      **落法见 design D7**。表 `delivery_deploy_corrections`：五项绑定 + 复合 FK
      （`delivery_dispatches` / `delivery_targets` / `dispatch_target_grants` / `dispatch_approvals`）
      + 唯一索引 `(company_id, idempotency_key)` + 五个触发器（目标与原动作一致、授予当前有效、
      批准须属该授予、禁止 UPDATE / DELETE）。
      **明确不建**「原动作结果未知则先对账」的触发器：分发意图无 unknown 态（031 无状态列、
      033 的 CHECK 只有 prepared / pending-review、P10 不写 outbox），建了也不会响——判定留 2.2。
      验证：`xtask migration-check` **32 脚本 / 83 表 PASS**（表计数用例同步 82→83，不是放宽断言）；
      `cargo test -p bod-app --lib store::tests::dispatch` **50 passed**（新增 8 条：
      五项绑定落库 / 换目标被拒 / 停用授予被拒 / 换目的地被拒 / 借别处批准被拒 / 同幂等键不得二次 /
      登记后不可改删 / 登记不产生外发 + 032 重放）；`cargo test -p bod-app --lib` **1391 passed**；
      `cargo clippy -p bod-app --all-targets -D warnings` clean。
      **踩坑照记**：SQLite 的 BEFORE INSERT 触发器不保证顺序（实测按创建顺序倒序），
      「换目标」用例若不把目标二的授予/批准配齐，会先撞授予规则，测不到目标一致性。
- [x] 2.2 CLI `bod tracking deploy-correct`：受理点独立授权；原动作 unknown 则拒并对账。
      **事实源见 design D8**：「结果未知」查 `outbox_deliveries` 的
      `status IN ('dispatched','unknown')`，不给 033 加取值、也不在本切片把分发接上 outbox。
      **本切片这条分支生产上不可达**（P10 的分发路径不写 outbox），用例直插一行出站记录证明它
      真会拒；接上第一个真实渠道适配器后自动变可达。
      命令只收四项（原动作 / 获准修订 / 授予 / 幂等键）：目标与目的地从原动作继承，
      `--target`、`--dest-environment`、`--dest-identity` 一律报错——不给「纠正时投到别处」留口子。
      实现：`delivery_deploy_correction`（域类型与九个稳定码）+ `store/deploy_correction`
      （受理顺序：原动作 → 结果未知 → 获准修订已验收 → 通道策略 → 授予 → 批准 → 幂等）；
      新增审计动作 `create-deploy-correction`；拒绝走 `commit_or_rollback` + `trace_write_rejection`。
      验证：`cargo test -p bod-app --lib store::tests::dispatch` **57 passed**（新增 7 条：
      未知/已发出两态各拒、继承目标与目的地且原行不被改写、同键重放、同键异内容冲突、
      未验收修订被拒、授予·批准·策略停用四种拒绝、原动作不存在）；
      `cargo test -p bod --test delivery_tracking_cli deploy_correct` **4 passed**
      （受理不写台账且原行仍是 `art-rev-1`、unknown 被拒并提示对账且留 denied、停用授予被拒且零行、
      `--target` 在参数层被拒——纠正不得另指定目标或目的地）。
- [x] 2.3 MP-T6 五分支：未知先对账 / 未授权零外效 / 入队后撤权阻断 / 获准纠正新标识 /
      请求回执≠生效。**三条真用例、两条如实记不可达**（判据见 design D9）：
      ① 未知先对账——2.2 已落（`a_correction_is_refused_while_the_original_outcome_is_unknown`
      遍历 `unknown` / `dispatched` 两态 + CLI 一条）；
      ② 未授权零外效——2.2 已落（`a_correction_needs_a_live_grant_a_live_policy_and_its_own_approval`
      四种拒绝各自独立，配零行与零外发）；
      ③ 入队后撤权——新增 `a_recorded_correction_stops_passing_once_its_grant_is_revoked`：
      受理后真做 `UPDATE dispatch_target_grants SET active = 0`，同键重放撞 `GrantNotLive`
      而非 `replayed`（授权检查排在幂等之前，这是「撤权即时生效优先于幂等放行」的库层形态），
      纠正行仍读回 `art-rev-2`，基线外发行仍是 1、登记审计仍是 1；
      ④ 获准纠正新标识——新增 `an_approved_correction_is_a_new_action_that_points_back_at_the_original`：
      `dcr-` 前缀、标识 ≠ 原动作、原行版本/目标/目的地三列未动、两条动作并存；
      ⑤ 请求回执≠生效——**不做用例**：无渠道回执、无部署环境观测、032 无生效列，
      写成用例只会断言恒真。判据与回访条件见 design D9。
      **先更正一句错话**：2.1 之后我说「入队后撤权的时序造不出来」是错的——撤权改的是 027 的
      授予表，032 的 `no_update` 只护纠正行自己。真正的障碍是「阻断」没有消费点（纠正不外发），
      不是时序；D9 开篇已记。
      验证：`cargo test -p bod-app --lib store::tests::dispatch` **59 passed / 0 failed**
      （原 57 + 新增 2）；`cargo test -p bod-app --lib` **1400 passed / 0 failed**（原 1398 + 2）；
      `cargo fmt --all -- --check` clean；`cargo clippy -p bod-app -p bod --all-targets -- -D warnings` clean；
      `xtask migration-check` **32 脚本 / 83 表 PASS**（零新增迁移）；`xtask verify --stage P0`
      **G-1 PASS、G-50 91/92/68 PASS**（`I-72 未被规格引用`是既有状态，非本轮引入）；
      `openspec validate --all --strict` **23 passed**。

## 3. 明确不做（本 Change）

- LR03 / LR04 / V05 / MP02–MP03 / MP05。
- 改 `is_visible` 接 `Permission::Read`（P10 D1：与 MP02 同批）。
- 纠正的「外调前重验」函数/表与「纠正生效」列（D9：无调用者、无写入者，建了就是永远不会响的守卫；
  随第一个真实部署渠道适配器一起做，并重跑 MP-T6 全五条）。
