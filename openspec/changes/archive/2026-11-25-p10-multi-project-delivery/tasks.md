# Tasks: P10 多项目交付（MP）

> 首发只声明 MP04。前 3 项是**门**：没有批复不动代码。
> 勾选标准：每项有可复核的产物（迁移 + 用例 + 门禁读数），不是「写完了」。

## 阶段 0：定案（无批复不动手）

- [x] 0.1 Q1 读权模型定案：`Permission::Read` 是否新增；可见性按「成员 ∪ Read」还是按角色。
      产出：决定写进 `design.md`，含被否方案与否决理由。
      **已定（2026-11-24，用户批复）**：新增 `Permission::Read`，可见性 = 成员资格 ∪ `Read` 授予。
      被否「读权隐含于任一写权」。`grants.permission` 是自由 TEXT 无 CHECK（`001:88`），
      加枚举值**不需要迁移**。落地时机与 MP02 同批，本 Change 不建读端点（理由见 design.md D1）。
- [x] 0.2 Q2 撤权粒度定案：`(scope_key, permission)` 落 020 还是新起 027；
      NULL 语义（不限定 / 全体）写清。产出：同上。
      **已定（2026-11-24，用户批复）**：新起 `027`，粒度 `(scope_key, permission)`，
      空串表示该维度不限定（NULL 在唯一索引里互不相等，同 `016` 的 `deployment_unit`）。
      **并更正了一处我先写错的话**：不是「与 020 按 revision 合并」，而是**两条独立查询路径**；
      `authorization_revocations` 是全撤水位，局部撤权并进它会放大成全局拒绝（design.md D2）。
- [x] 0.3 Q3 负责人定案：`project_members.role` 是否新增；`owner` 的唯一性由什么保证
      （部分唯一索引还是应用层）。产出：同上。
      **已定（2026-11-24，用户批复）**：新起 `027` 的 `project_owners`，可多名，带 `revision`/`active`；
      「负责人必须先是成员」由**复合外键**指向 `project_members` 保证，不靠应用层。
      被否：给 `project_members` 加 `role`（加列不可行，且会把成员身份与确认权压进一行）；
      被否：沿用 `delivery_tracking.owner_id` 自由文本。
      **落地在本 Change 的 1.3 里**：MP04 的「有权审批者」在数据上就是它。
- [x] 0.4 首发通道定案：部署 / 上传 / 文件发送三选一（建议部署），
      并写明该通道的「送达」证据形态。产出：`design.md` 一行。
      **已定（2026-11-24，用户批复）**：**部署**。
      送达证据 = 渠道回执（`outbox_deliveries.status = confirmed`）；
      生效证据 = `delivery_observations` 的 `deployment` 观察（或授权补证）。
      两者**分开留证**，`confirmed` 不得被当成「已生效」。
      另记一条单向门：`1.2` 的通道 CHECK 用 `ALTER` 改不了，后续加通道只能新建表搬数据，
      所以这一问必须先批再动表。

## 阶段 1：MP04 对象与库层约束

- [x] 1.1 先写 `specs/delivery-dispatch/spec.md`：MP04 的 requirement + MP-T4 三类拒绝注入；
      确认与 v1.3.3 原文逐句对齐（绑定项目、目标、已接受制品版本、当前有效判定、获准通道、
      实际目的地），不自行加宽。
      **已落（2026-11-24）**：四条 requirement ——「意图持久绑定六个对象」「通道须先验证再被策略允许」
      「验收/外发/送达/生效分别留证不可互推」「一项失败只影响有事实或依赖关系的范围」，
      共 8 个 Scenario。全部转写自 v1.3.3 MP04 与 §15 放行项，未新增未被规范写明的判据。
      本 delta 不含授权数据模型（Q1/Q2/Q3 未批），相关句子停在「由有权审批者授权」这一层。
- [x] 1.2 迁移：分发意图表。字段按通道分列，每通道一条 CHECK；不用 JSON 载荷。
      断言：未声明通道的请求被库拒绝（用例，不是注释）。
      **已落（2026-11-25）**：`031_delivery_dispatches.sql`。
      通道具名 CHECK `delivery_dispatches_channel_is_declared` 只允许 `deploy`；
      部署目的地具名 CHECK `delivery_dispatches_deploy_destination` 要求
      `dest_environment` + `dest_identity` 非空。无 JSON/payload 列。
      不复用 023。027 仍留给 1.3 的 `project_owners`。
      模块 `delivery_dispatch` + `store::dispatch`：ID 由六项绑定派生，操作者不进 ID。
      用例：`store::tests::dispatch` 6/6（含绕过 Rust 直接 INSERT `upload`/`file`，
      断言错误信息带具名 CHECK `delivery_dispatches_channel_is_declared`，
      且 `delivery_dispatches` 与 `outbox_deliveries` 仍为 0）
      + `delivery_dispatch` 模块 2/2。表数 76 → 77。
      读数：fmt clean；clippy `-p bod-app --all-targets -D warnings` clean；
      `migration-check` PASS **29 脚本 / 77 表**；`reach --check` 0/0/0/0
      （104 模块，`delivery_dispatch` 经 `store::dispatch` 可达）；
      `openspec validate --all --strict` 23 passed。全量 workspace 本轮未复跑。
- [x] 1.3 迁移：项目通道策略表 + 目标/目的地授权记录。三处授予分表存：
      谁维护策略、谁授予目标、每次批准如何留痕。
      **已落（2026-11-25）**：`027_dispatch_authorization.sql`，插在 026 与 028 之间。
      四张表（三处授予 + 审批主体）：
      `project_owners`（复合 FK → `project_members`）、
      `project_channel_policies`（无维护人列，`requires_approval` 默认 1，
      具名 CHECK `project_channel_policies_channel_is_declared` 只允许 `deploy`）、
      `dispatch_target_grants`（`granted_by` FK → owners，通道 CHECK 同 031）、
      `dispatch_approvals`（追加式，对象是 `grant_id`，不 FK 031）。
      核验 `inspect_dispatch_authorization`：策略 → 授予 →（若需要）批准，
      三项三个稳定码；关闭策略即使授予和批准都在也报 `DISPATCH_POLICY_DISABLED`。
      未接线 `insert_delivery_dispatch`（2.1）。
      用例：`store::tests::dispatch` 16/16（1.2 的 6 条 + 1.3 的 10 条：
      非成员外键、三表分立、策略/授予 CHECK、缺策略/授予/批准分失败、
      关闭策略、不要求批准、跨项目不借用、仅负责人可写、批准追加、重开 027）
      + `delivery_dispatch` 模块 3/3。表数 77 → 81。
      读数：fmt clean；clippy `-p bod-app --all-targets -D warnings` clean；
      `migration-check` PASS **30 脚本 / 81 表**；`reach --check` 0/0/0/0
      （104 模块）；`openspec validate --all --strict` 23 passed。
      全量 workspace 本轮未复跑。
- [x] 1.4 旧目标与旧意图的回填判据：按 v1.3.3 §15「无法恢复目标的待发意图阻断并进入待复核，
      不能自动猜测或替换目标」，写明哪些行会被阻断、阻断后怎么解除。
      **已落（2026-11-25）**：无新表。纯函数 `resume_send_intent` / `resume_target` /
      `resume_dispatch` + 只读 `SqliteStore::inspect_legacy_dispatch`。
      阻断与解除：
      只有跟踪项 / 绑定目标已不在 → `DISPATCH_RESUME_TRACKING_ONLY` /
      `DISPATCH_RESUME_TARGET_GONE`，解除 = 作废后显式重受理；
      已唯一绑定的发送意图 → `DISPATCH_RESUME_SEND_IS_NOT_DISPATCH`（不得回填成分发），
      解除 = 负责人授予目的地后再显式受理分发；
      已外发或 `reconciling` → `DISPATCH_RESUME_RECONCILE_FIRST`，保留历史先对账；
      旧目标无授予 → `DISPATCH_RESUME_TARGET_UNAUTHORIZED`，解除 = 1.3 授予。
      `recovered_target_id()` 在阻断路径恒为 `None`（跟踪项下 1 个目标也不得选用）。
      分类幂等、零写入（绑定/授予/分发行数不变）。
      用例：`delivery_dispatch` 模块 10/10（+7）、`store::tests::dispatch` 21/21（+5）。
      读数：fmt clean；clippy `-p bod-app --all-targets -D warnings` clean；
      `migration-check` PASS **30 脚本 / 81 表**；`reach --check` 0/0/0/0
      （104 模块）；`openspec validate --all --strict` 23 passed。
      全量 workspace 本轮未复跑。未接线 2.1 CLI / 2.2 出站重验写状态。

## 阶段 2：写入与读投影

- [x] 2.1 `dispatch` 写命令（CLI）：受理点校验 项目/目标/制品版本/当前判定/通道/目的地六项；
      任一缺失即拒，且不留可外调意图。
      **已落（2026-11-25）**：`bod tracking dispatch`。HTTP 写端点保持 planned。
      受理点 `UnitOfWork::accept_delivery_dispatch` 按顺序核：
      跟踪项存在且未关闭 → 项目与跟踪项一致 → 目标存在 →
      当前覆盖判定为 `covered` 且与回传判定/证据修订一致 →
      该制品版本有未取代的接受记录 → 通道策略 + 目的地授予（1.3）。
      缺一即拒，事务回滚；`delivery_dispatches` 与 `outbox_deliveries` 仍为 0。
      不写 outbox。同一组绑定重放返回首次行。
      审计动作 `create-dispatch`（业务写入，与阶段动作 `dispatch` 分开）。
      CLI 走 `commit_or_rollback` + `trace_write_rejection`。
      用例：`store::tests::dispatch` 26/26（+5：受理、重放、缺接受、判定无效、
      项目不一致/未授权）+ `delivery_tracking_cli` 中 dispatch 3/3
      （受理零外发、缺参数、未授权零出站）。
      读数：fmt clean；clippy `-p bod-app --all-targets` 与 `-p bod --all-targets`
      `-D warnings` clean；`migration-check` PASS **30 脚本 / 81 表**；
      `reach --check` 0/0/0/0（104 模块）；`openspec validate --all --strict` 23 passed。
      全量 workspace 本轮未复跑。
- [x] 2.2 出站前重验：按原绑定重装当前事实；通道策略或判定失效即阻断并转待复核。
      复用 P8 的 `SEND_BLOCKED` 语义（已改状态 + 已写审计）。
      **已落（2026-11-25）**：不能给 031 加列，033 `delivery_dispatch_reviews`
      （prepared / pending-review）。`recheck_delivery_dispatch` 按意图上的原绑定
      重装当前覆盖判定与 1.3 授权。失效：改 pending-review + `block-dispatch` 审计
      （allowed）+ 返回 `DISPATCH_BLOCKED`。CLI 对 BLOCKED 不再补 denied。
      已是 pending-review → `DISPATCH_INTENT_STATE`（零写入）；意图不存在 →
      `DISPATCH_INTENT_NOT_FOUND` 并补 denied。不写 outbox。
      命令 `bod tracking dispatch-check --dispatch <id>`。
      旧 031 行重开库回填 prepared。
      用例：`store::tests::dispatch` 32/32（+6：放行零出站、关通道阻断、回滚判定阻断
      且二次 IntentState、缺意图、033 重开、回填）+ CLI 3
      （放行未外发、关通道 DISPATCH_BLOCKED、缺意图 denied）。
      读数：fmt clean；clippy `-p bod-app` / `-p bod` `-D warnings` clean；
      `migration-check` PASS **31 脚本 / 82 表**；`reach --check` 0/0/0/0；
      `openspec validate --all --strict` 23 passed。全量 workspace 本轮未复跑。
- [x] 2.3 只读投影：目标级「验收过哪版 / 分发过哪版 / 生效哪版」三组证据分别列出，
      各带不可得原因。不新增结论表。
      **已落（2026-11-25）**：`SqliteStore::dispatch_version_view` +
      `bod tracking versions`。无新表。三组各查各的：
      验收（`acceptances`，环境对齐，多目标 `ambiguous`）、
      分发（`delivery_dispatches`，目标外键；发送意图不算）、
      生效（带制品修订的部署/补证；回滚不点亮）。
      不算覆盖、不说已送达。目标不存在返回 None，不给空壳。
      用例：`delivery_dispatch` 11/11（+1 render）、`store::tests::dispatch` 37/37
      （+5：三组并列、发送不算分发、验收歧义、回滚不生效、未知目标）+
      CLI `tracking_versions` 3/3。
      读数：fmt clean；clippy `-p bod-app` / `-p bod` `-D warnings` clean；
      `migration-check` PASS **31 脚本 / 82 表**；`reach --check` 0/0/0/0；
      `openspec validate --all --strict` 23 passed。全量 workspace 本轮未复跑。
- [x] 2.4 拒绝留痕接线：新命令纳入 `commit_or_rollback` + `trace_write_rejection`。
      **已落（2026-11-25）**：`dispatch` 走 `commit_or_rollback` + 事务外
      `trace_write_rejection(CreateDispatch)`；`dispatch-check` 对
      `DISPATCH_BLOCKED` 不补 denied（状态与 `block-dispatch` allowed 已同提交），
      零写入拒绝（缺意图 / 已 pending-review）补 `denied`。
      `versions` 只读，不走这两套。
      用例：`dispatch_rejects_leave_a_denial_audit_and_no_intent`
      （denied + `create-dispatch:DISPATCH_TARGET_UNAUTHORIZED`，随后仍能受理）；
      `dispatch_check_blocks_when_the_channel_policy_is_disabled` 二次 check
      （IntentState + denied，阻断 allowed 仍 1 条）；
      `a_refused_dispatch_check_leaves_a_denial_audit_and_no_state_change`。
      读数：fmt clean；clippy `-p bod --all-targets -D warnings` clean；
      全量 workspace 本轮未复跑。无新表。

## 阶段 3：用例与门禁

- [x] 3.1 MP-T4：连接器可用但目标未授权 → 阻断；制品已接受但判定失效 → 阻断；
      通道或目的地变化 → 阻断。三组各自断言「外部效果为零」（outbox 无新行）。
      **已落（2026-11-25）**：三条用例在 `store::tests::dispatch`，**未改生产代码**——
      三条路径本来就都在，缺的是可复核的「外部效果为零」。
      `mp_t4_a_usable_channel_without_a_target_grant_blocks_with_no_new_outbound`（组一，受理）、
      `mp_t4_an_accepted_artifact_with_a_lapsed_verdict_blocks_with_no_new_outbound`（组二，重验）、
      `mp_t4_a_moved_destination_blocks_and_never_rewrites_the_intent`（组三，重验）。
      **「外部效果为零」的写法**：夹具里 `outbox_deliveries` 本来是 0 时，`count == 0` 对
      「正确拒绝」与「根本没接线」同时成立，是恒真断言。所以三条用例都先塞一行基线外发行
      （`seed_outbox_baseline`，直接 INSERT，仅证明该表在本库可写），再断言**还是 1 行**；
      组二另加一句：受理本身也不把 1 变成 2（「受理成功 ≠ 已送达」的库层形态）。
      **「连接器可用」没有独立事实源**：本仓没有渠道调用点（`recheck` 的输出原话是
      「本仓没有渠道调用点，本次未外发」），拿「连接器在线」当断言对象就是编。
      可判定的等价物是「通道已声明 + 项目策略 enabled，而目的地授予被停用」，
      用例注释里写明了这一层替换，不声称探测过连接器。
      **三组的补位关系**：组一在库层与 CLI（`dispatch_rejects_an_unauthorized_destination_with_zero_outbound`）
      各有一条；组三的「通道」那一半由 `recheck_blocks_when_the_channel_policy_is_disabled`
      与 CLI `dispatch_check_blocks_when_the_channel_policy_is_disabled` 覆盖，
      本轮补的是另一半——**目的地被挪走**（`cluster-a` 停授、`cluster-b` 另授），
      并断言意图行上的 `dest_identity` 仍是受理时的 `cluster-a`：阻断不得把意图改写成新目的地，
      否则「按原绑定重装事实」就成了「跟着新目的地走」。
      组二与目的地变化只在库层钉住：命令层对 `Blocked` 的映射与审计已由策略关闭那条 CLI 用例证明，
      不另造一条只为复述同一映射的用例。
      读数：`cargo test -p bod-app --lib store::tests::dispatch` → **40 passed; 0 failed**
      （37 + 本轮 3）；`cargo fmt --all -- --check` clean；
      `cargo clippy -p bod-app --all-targets -D warnings` clean；无新表、无迁移变化。
- [x] 3.2 C12 第一组补全：同一跟踪项两个目标，仅撤销其中一个 → 另一个按自己的授权继续。
      前置：阶段 0 的 Q1/Q2。
      **已落（2026-11-25）**：`c12_revoking_one_target_leaves_the_other_running_on_its_own_grant`
      （`store::tests::dispatch`）。前置 Q1/Q2 已于 0.1 / 0.2 批复，不再阻塞。
      三句断言：① 停授 `t-1` 后对它的分发被拒（`DISPATCH_TARGET_UNAUTHORIZED`，不留意图）；
      ② `t-2` 照常受理，落的是**它自己的**目的地 `cluster-b`、判定 `covered`；
      ③ 外部效果零——一拒一受，`outbox_deliveries` 基线行数不变。
      **夹具刻意不共用证据**：两个目标各有一份部署观察（`o-1`/`o-2`）与验证记录（`vr-1`/`vr-2`）。
      共用一份时「另一个继续」可能只是被前一个的结论带过去，证不到「按自己的证据继续」。
      **命令层不重复造**：单目标未授权已有 CLI 用例
      （`dispatch_rejects_an_unauthorized_destination_with_zero_outbound`），
      双目标的差异在库层就能钉住（授权查询按 `(tracking, target, channel, env, identity)` 逐行匹配），
      再写一条 CLI 只是把同一断言搬到另一个进程里。
      读数：`cargo test -p bod-app --lib store::tests::dispatch` → **41 passed; 0 failed**
      （37 + MP-T4 三条 + 本条）；`cargo fmt --all -- --check` clean；无新表。
- [x] 3.3 门禁：fmt / clippy `-D warnings` / `cargo test --workspace` /
      `xtask migration-check` / `reach --check` / `openspec validate --all --strict` /
      `bod verify-index`。读数写进 `project-engineering-file.md`。
      **已跑（2026-11-25）**，七项逐条读数如下（脚本 `tmp/p10-gates.sh`，串行执行避免并发抢 target）：

      | 门禁 | 读数 |
      |---|---|
      | `cargo fmt --all -- --check` | rc=0（clean） |
      | `cargo clippy --workspace --all-targets -D warnings` | rc=0（clean） |
      | `cargo test --workspace` | **59 个二进制 / 1817 passed / 0 failed** |
      | `xtask migration-check` | **PASS 31 个迁移脚本 / 82 张必需表**，无破坏性 DDL |
      | `xtask reach --check verification/reach-baseline.tsv` | **新增不可达 0 / 退化 0 / 改善 0 / 消失 0**；104 模块 / 可达 83 / 仅测试 8 / 孤岛 13（12.5%） |
      | `openspec validate --all --strict` | **23 passed, 0 failed** |
      | `bod verify-index` | **G-50 PASS**（91/92/68，缺失引用 0，结构问题 0） |

      **踩坑照记**：`reach --check` **必须带基线路径**，裸写 `reach --check` 返回 rc=2
      （`[reach] FAIL --check 缺少路径`）。本条原文只写了命令名，照抄会得到一次假失败；
      正确写法是 `reach --check verification/reach-baseline.tsv`。
      **另一件照记**：`cargo test --workspace` 首次链接必失败一次（`LNK1104`，本机已知环境问题），
      用 `cargo test --workspace --no-run -j 1` 重试 2 轮收敛后再跑，测试本身 0 失败——
      这与代码无关，不要误判成回归。

## 未纳入本 Change

- MP02 多项目工作台（前置：0.1 + 确认记录 + 跨项目汇总口径）。
- MP03 共享执行端（前置：P8 7.7.4 双 CLI 锁——目前两个 CLI 进程之间无锁）。
- MP05 结局与接管（前置：0.3 + 目标状态机从二态扩到五态）。
- MP-T5 撤权用例（前置：0.1 + 0.2；且需先有一条授权缓存路径才能证明「撤权即时生效」）。
