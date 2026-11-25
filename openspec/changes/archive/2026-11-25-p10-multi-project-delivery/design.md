# Design: P10 多项目交付（授权模型部分）

本文件只承载**阶段 0 的三问批复**与被否方案。MP04 的对象与库层约束在
`specs/delivery-dispatch/spec.md` 与 `tasks.md` 阶段 1，不在这里重复。

## 前置事实（2026-11-24 核过代码，不是引用提案）

| 事实 | 位置 | 后果 |
|---|---|---|
| `Permission` 只有 `Dispatch / ManageBudget / Accept / ManageScope` | `bod-core/src/model.rs:81-86` | 权限体系里没有「读」；要撤的读权在数据上不存在 |
| `grants.permission` 是自由 `TEXT`，**无 CHECK** | `001_initial.sql:88` | 新增权限枚举**不需要迁移** |
| `project_members` 只有 `kind / revision / active`，**没有 role 列** | `020_stage_facts.sql:25-39` | 「负责人」无落点 |
| `authorization_revocations` 只有 `principal_id`，且被当作**全撤水位** | `020:70-79`；`store/facts.rs:281-303`；`authorization.rs:693` | 局部撤权若并进这张表，会放大成全局拒绝 |
| 迁移每次打开都重放，`ALTER TABLE ADD COLUMN` 不幂等；`migration-check` 禁 `DROP` | `017:142-145`；`026` 的实测失败 | **任何「加列」方案都不可行**，只能新建表 |

## D1 读权：新增 `Permission::Read`

- **决定**：新增 `Permission::Read`；可见性 = **成员资格 ∪ `Read` 授予**。
- **代价**：每条读路径都要接判定；漏接的表现是「看不见」而不是「看得见全部」——
  方向选对了，但要在实现时给漏接留兜底（读侧默认拒绝，而不是默认放行）。
- **被否：读权隐含于任一写权**。零改动，但「只读成员」在数据上不存在，
  撤读权就等于撤掉全部写权，MP-T5 的用例会退化成「撤了写权就看不见」——没测到读权。
- **落地时机**：与 MP02 工作台（阶段 5）同批。现在只加枚举，**不加读端点**：
  仓里唯一的读入口是本机 CLI 操作者视图，它刻意不做主体过滤（§34.12 未落），
  往那里接 Read 等于用假过滤冒充真过滤。

## D2 撤权粒度：`027` 新表 `scope_revocations`，粒度 `(scope_key, permission)`

- **决定**：新建 `scope_revocations(company_id, principal_id, scope_key, permission,
  revoked_at_ms, reason)`；空串表示该维度不限定（与 `016` 的 `deployment_unit` 同一理由：
  SQLite 里 NULL 在唯一索引中互不相等，空串才能真的唯一）。**不改 `020`**。
- **更正一条我先写错的代价（2026-11-24）**：原稿写「与 020 按 revision 合并」——**不对**。
  `authorization_revocations` 的角色是**全撤水位**：`revoked_at_revision` 一旦有值，
  该主体整体被拒（`authorization.rs:693` 的重同步判定也按它算）。把 scope 级撤权并进水位，
  「撤掉项目乙的读权」会变成「撤掉该主体的全部权限」。
  真实形状是**两条独立查询路径**，且必须守住一条不变量：
  **局部撤权不得推高全局水位**。
- **表达力边界**：`scope_revocations` **不能**表达「全撤」，那是 020 的职责；两张表不互相替代。
- **被否：改 `020` 加列**。迁移重放 + `ALTER` 不幂等（`026` 已踩过一次 `duplicate column`），
  重建表又被 `migration-check` 的禁 `DROP` 挡住——技术上不可行，不是偏好。
- **被否：撤权仍只到主体级**。省一张表与一条不变量，但 MP-T5「只撤项目乙的读权」用例必须删掉，
  以后想加回要再动一次模型。
- **落地时机**：与 MP-T5 用例同批，**不在本 Change 内**（`tasks.md` 的「未纳入本 Change」已列）。
  理由同 D1：现在建表没有判定点，等于造一条永远打不响的守卫——这正是本项目反复拒绝的模式。
  另需分清：本 Change 的 3.2「只撤销其中一个目标」要的是**逐目标授权**（目标级授予表，属 1.3），
  不是 scope 级撤权；两件事不要混成一张表。

## D3 负责人：`027` 新表 `project_owners`

- **决定**：新建 `project_owners(company_id, project_id, principal_id, revision, active,
  updated_at_ms)`，**可多名**，`revision` 记录授权依据，`active` 表示当前是否有效；
  不给 `project_members` 加列。
- **约束**：负责人必须先是项目成员。用**复合外键**指向
  `project_members(company_id, project_id, principal_id)`，而不是靠应用层记得校验——
  应用层校验会在某条新命令上漏掉，外键不会。
- **被否：给 `project_members` 加 `role ∈ (owner, member)`**。同样是「加列不可行」；
  且 role 会把「成员身份」与「确认权」压进一行：一个人既是成员又不是确认人这种状态
  就再也表达不了，撤销确认权只能删成员。
- **被否：沿用 `delivery_tracking.owner_id`（自由文本）**。它不在成员表、无权限含义、
  空串表示未指派；拿它当「有权负责人」，等于让任何人写自己的名字就能确认。
- **落地时机**：与 MP01 确认记录同批（阶段 4）。**订单**：先有确认命令，
  负责人才有判定点；先建表后建命令 = 一张没人读的表。

## D4 首发通道：部署

- **决定**：本 Change 只声明「部署」一种分发通道。
- **理由**：这是三种通道里**唯一能被独立证伪**的一种——`delivery_observations` 已能记录
  `deployment` / `rollback`，所以「已送达」与「已生效」可以分开留证；上传只能靠对方回执，
  文件发送连收件人都不可验证。规范要求「外发结果不能反向证明目标覆盖」，
  选一个能观察生效的通道，才谈得上验证这条。
- **证据形态**：送达 = `outbox_deliveries.status = confirmed`；
  生效 = `delivery_observations` 的 `deployment` 观察（人工补证算「声称已装」，不算连接器观察）。
  **`confirmed` 不等于已生效**，这是本 Change 里最容易被写错的一条。
- **单向门**：`1.2` 的通道 CHECK 用 `ALTER TABLE` 改不了（迁移重放 + 不能改 CHECK），
  将来加通道只能新建表搬数据。所以这条必须先批再动表，不能「先随便写一个再改」。

## 三问的落地顺序（含理由）

批复已下，但**代码不按批复顺序落**，按「谁先有判定点」落：

| 顺序 | 内容 | 判定点 | 是否在本 Change |
|---|---|---|---|
| 1 | 首发通道定案（0.4） | MP04 分发意图表的每通道 CHECK | 是（1.2） |
| 2 | `project_owners`（D3）+ 通道策略 / 目标授权（1.3） | MP04 的「有权审批者」就是它：`dispatch` 校验审批人 | 是 |
| 3 | `Permission::Read`（D1） | MP02 工作台的读过滤 | 否（阶段 5） |
| 4 | `scope_revocations`（D2） | MP-T5 的「只撤项目乙读权」 | 否（MP-T5） |

顺序 3、4 的推迟不是遗忘：`tasks.md` 的「未纳入本 Change」已经写明它们的归属，
本文件只确保**将来落地时不必重新论证**。
**D3 之所以排在 1.3 里而不是「等 MP01」**：MP04 原文要求「具体目标和目的地须由有权审批者授权」，
这句话的「有权审批者」在数据上就是 `project_owners`；没有它，1.3 只能写「谁批准」一个自由文本。

## D7 分发意图表（1.2，2026-11-25）

- **表** `delivery_dispatches`，迁移 `031`。不改 023，不加列。
- **通道 CHECK** `channel = 'deploy'`，具名 `delivery_dispatches_channel_is_declared`。
  未声明通道（`upload` / `file` / 空串）由库拒绝。
- **目的地按列**：`dest_environment` + `dest_identity`。部署通道的 CHECK
  `delivery_dispatches_deploy_destination` 要求两列都非空。无 JSON 载荷列。
- **六项绑定**：company / project / target（经 tracking 复合外键）/ artifact_revision /
  verdict + verdict_evidence_revision / channel + 目的地。ID 由这些字段派生，操作者不进。
- **027**：1.3 已占用，见 D8。

## D8 分发授权四表（1.3，2026-11-25）

- **迁移** `027_dispatch_authorization.sql`，插在 026 与 028 之间。不 FK 031：
  批准对象是目标授予，不是分发意图；027 若引用 031，新库会在建意图表之前执行 027。
- **四张表，各一件事**（规格要求三处授予分表，负责人数上是「谁维护 / 谁授予 / 谁批准」的主体）：
  1. `project_owners` — 有权审批者，也是策略维护人。复合 FK 指向
     `project_members(company_id, project_id, principal_id)`。可多名，带 `revision`/`active`。
  2. `project_channel_policies` — 项目允许哪些通道、是否要逐次批准。
     `requires_approval` 默认 1（缺批准不得当成已放行）。**不含维护人列**。
  3. `dispatch_target_grants` — 哪个目标 + 目的地被授予。`granted_by` FK 到 owners。
     通道 CHECK 与 031 同一单向门（只允许 `deploy`）。ID 不含授予人。
  4. `dispatch_approvals` — 每一次批准。追加式（UPDATE/DELETE trigger 拒绝）。
     对象是 `grant_id`，`approver` FK 到 owners。
- **核验顺序**：策略 → 授予 →（若 `requires_approval`）批准。三项给出三个稳定码
  （`DISPATCH_POLICY_MISSING` / `DISPATCH_TARGET_UNAUTHORIZED` / `DISPATCH_APPROVAL_REQUIRED`）。
  关闭的策略即使授予和批准都在也报 `DISPATCH_POLICY_DISABLED`。
- **不接线** `insert_delivery_dispatch`（那是 2.1）。本切片只提供 `inspect_dispatch_authorization`。
- **scope_revocations 仍不在本 Change**（D2，归 MP-T5）。

## D9 旧行回填判据（1.4，2026-11-25）

- **不新建表，不 INSERT 猜测。** 026 从草稿回填发送绑定，是 T04 的「不可变引用」；
  跟踪项下恰好一个目标、或目标的 `environment` 列，都不是不可变引用，
  拿去填分发意图或目的地授予就是猜测。
- **三类旧行，三种出路**：
  1. 发送意图只有跟踪项 / 绑定目标已不在 → `BlockPendingReview`，解除 = 作废后显式重受理。
  2. 发送意图已唯一绑定 → 仍是 T04 文本外发，**不是**分发；解除 = 负责人授予目的地后再显式受理分发。
  3. 已外发或 `reconciling` → `ReconcileFirst`，保留历史，不对原行改目标。
  旧目标没有目的地授予 → 阻断；解除 = 1.3 的授予。已落库且目标仍在的分发 → 进入 2.2 重验。
- **入口** `SqliteStore::inspect_legacy_dispatch`：只读、幂等。
  `recovered_target_id()` 在阻断路径恒为 `None`。
- **不接线** 出站重验写 `pending-review`（2.2）。2.1 CLI 已接。

## D10 分发受理点（2.1，2026-11-25）

- **命令** `bod tracking dispatch`。HTTP 写端点保持 planned（ADR-0009-B）。
- **受理点核六项**：项目（与跟踪项一致）/ 目标 / 已接受制品版本 /
  当前有效覆盖判定（`judge_coverage` → `covered`）及证据修订 / 获准通道 / 实际目的地。
  任一缺失即拒，事务回滚，`delivery_dispatches` 与 `outbox_deliveries` 仍为 0。
- **入口** `UnitOfWork::accept_delivery_dispatch`。低层 `insert_delivery_dispatch` 仍只做落行，
  给 1.2 用例与受理点内部使用。
- **不写 outbox**。送达状态对外恒为 `unknown`。同一组绑定重放返回首次行。
- **审计** `AuditAction::CreateDispatch`（业务写入，不是阶段动作 `Dispatch`）。
  拒绝走 `commit_or_rollback` + `trace_write_rejection`。

## D11 出站前重验（2.2，2026-11-25）

- **不能给 031 加 status 列**（重放 + `ALTER` 不幂等）。032 归 P11。状态表 **033**
  `delivery_dispatch_reviews`：`prepared` / `pending-review`。
- **语义对齐 SEND_BLOCKED**：失效时改状态 + 写 `block-dispatch`（allowed）审计，
  再返回 `DISPATCH_BLOCKED`。CLI **不再**补 denied。零写入拒绝（意图不存在 /
  已是 pending-review）才补 denied。
- **按原绑定重装**：目标当前判定必须仍是 `covered` 且证据修订未变；
  通道策略与目的地授予再走 1.3 `inspect_dispatch_authorization`。
- **不写 outbox**。命令 `bod tracking dispatch-check --dispatch <id>`。
- 旧 031 行由 033 的 `INSERT ... WHERE NOT EXISTS` 回填为 prepared。

## D12 目标级版本投影（2.3，2026-11-25）

- **不新增结论表。** 读时从 `acceptances` / `delivery_dispatches` / `delivery_observations` 投影。
- 三组是「哪一版」，与 P8 `bod tracking evidence` 的发送三证分开：
  发送意图不算分发版本。
- 验收仍只到环境：同一环境多个目标报 `ambiguous`，不挑一个。
- 分发按目标外键唯一归属。生效只认带制品修订的部署/补证；回滚不点亮。
- 某一组在不能替另一组补上。不算覆盖、不说已送达。
- 命令 `bod tracking versions --id --target`。

## D13 拒绝留痕（2.4，2026-11-25）

- 写命令两套出口，不能合成：
  - **受理拒绝**（`dispatch`）：`commit_or_rollback` 丢掉业务行，事务外补
    `denied` + `create-dispatch`。
  - **出站阻断**（`dispatch-check` 的 `DISPATCH_BLOCKED`）：状态与
    `block-dispatch`（allowed）已在同一提交里，CLI **不再**补 denied。
  - **零写入拒绝**（意图不存在 / 已是 pending-review）：补 `denied` +
    `block-dispatch`。
- `bod tracking versions` 只读，不走这两套。
- 证据在 `delivery_tracking_cli`：目的地未授权的 denied 行、阻断后二次 check 的
  IntentState denied、缺意图的 denied。

## D14 归档前置核对（2026-11-25）

四问：能力名是否冲突 / 验证索引要不要动 / 支持矩阵要不要开段 / 场景有没有落点。
前三件被 `openspec archive` 直接影响，第四件是「归档即永久」后要不要带进历史。

### 一、需求名与能力

- 4 条 Requirement（`spec.md:14/40/53/66`）与已归档 78 条、与其余活动 change 的 delta 逐一比对：
  **零重名**（四条标题 `grep -rn` 到 `openspec/specs` + `openspec/changes`，排除本目录后全空）。
- 能力名 `delivery-dispatch` 在 `openspec/specs/` 下**不存在**（现行 13 个 capability 无此项）
  ⇒ 归档是**新增能力**，不是往已有文件里合需求，没有覆盖风险。

### 二、验证索引口径

- `BINDING_SOURCES` 是 16 项＝P0—P7 各 proposal/tasks 两份，**P8 / P9 / P10 都不在**；
  `coverage_counts_cover_all_active_change_sources` 冻结 `referenced == 91`
  （`crates/bod-app/src/verification_registry.rs:562`）。
- P10 文档里只有两处 I/G 字面量：`I-72`（`proposal.md:109`，当作「单一判定来源」的理由引用）、
  `G-50`（`tasks.md:219`，门禁读数列）。**`I-72` 早已是 `implemented`**
  （`verification/gates.yaml:210`，P8 的 `delivery_coverage` 落的），不是本 Change 新绑定的。
- ⇒ **归档不动 91**：目录改名不影响 `include_str!`（没有 p10 条目）；覆盖检查也没把 P10 当来源。
  若要补覆盖，需显式加两条并把路径写成 `archive/2026-11-25-p10-...`，届时 `referenced` 91→93
  ——那是**另一次决定**，不能混在归档里顺手做（静默改断言等于粉饰）。

### 三、支持矩阵

- 矩阵在 `docs/spec-notes/p0-support-matrix.md`，段落到 **§12（P6）** 为止；P7 只在
  `docs/reports/p7-decision.md:132` 注明「未扩大支持矩阵」，P8 / P9 / P10 无段。
- **两条惯例并存**：P3 **未归档**却开了 §9（「任务完成、支持等级未升级」）；P7—P10 已出口却不开段。
  没有写明哪个作数，这是口径不一致，不是本 Change 造成的。
- 本 Change 的实际等级：**0 行可称 Supported**——没有渠道适配器，`prepared` 变不成 `dispatched`，
  开段只能写 Planned / Unverified。
- ⇒ **不阻塞归档**（这份文档没有代码校验，`grep p0-support-matrix --include=*.rs` 零命中），
  但归档前要定「P10 要不要 §13」；不定的话，下一个读矩阵的人会以为 P10 从未评过。

### 四、场景 ↔ 落点（10 条场景）

| 场景 | 承载 | 判 |
| --- | --- | --- |
| R1-S1 换执行端重放同一意图 | 无执行端取件路径（`dispatch` 不写 `outbox`，`dispatch_accepts_without_an_outbound_effect` 断言零外发） | **真空**：前件在本切片不成立 |
| R1-S2 只凭跟踪项无法确定目标 | `inspect_legacy_does_not_guess_a_target_or_write_grants` | 有 |
| R1-S3 跟踪项下只有一个目标也不得猜 | `two_targets_on_one_tracking_item_do_not_become_a_guess` | 有 |
| R1-S4 已发或结果未知的旧意图先对账 | `an_outbound_or_unknown_send_intent_is_reconciled_first`、`a_bound_send_intent_is_not_backfilled_into_a_dispatch` | 有（对象是 P8 发送意图） |
| R2-S1 连接器可用但目标未授权 | `mp_t4_a_usable_channel_without_a_target_grant_blocks_with_no_new_outbound` | 有（「连接器可用」以「通道已声明 + 策略 enabled + 授予停用」替代） |
| R2-S2 未声明通道 | `an_undeclared_channel_is_rejected_by_the_named_check` 等四条 | 有 |
| R3-S1 制品已接受但目标判定失效 | `mp_t4_an_accepted_artifact_with_a_lapsed_verdict_blocks_with_no_new_outbound` | 有 |
| R3-S2 已发出但无法确认生效 | 分发意图只有 `prepared` / `pending-review` 两态（`033` 的 CHECK），无 `dispatched` / `unknown`，也没有为分发开对账案的路径 | **无落点**：前件在本切片不成立 |
| R4-S1 两个目标各自独立 | `c12_revoking_one_target_leaves_the_other_running_on_its_own_grant` | 有 |
| R4-S2 依赖缺边 | 库里没有目标/制品依赖图（`artifact_dependencies` 是**制品**级，目标之间无表） | **无落点**：前件在本切片不成立 |

处置：R3 / R4 各加一段「**范围**」（前件不成立、场景留给有渠道适配器与依赖图的切片），
**不删场景文本、不改 MUST**——场景本身是对的，只是不归这个切片。

### 五、另一处只记录不改的事

`dispatched_versions`（`store/dispatch.rs:1044`）读的是**意图行**（`LEFT JOIN` 复核表，
`COALESCE(status, 'prepared')`），所以「分发过哪版」这一腿在「只有意图、从未外发」时也不为空。
`detail` 里带 `status=prepared` 可区分，但腿的标签与事实有半步距离。本轮**不改**——
改标签会动 2.3 的输出格式与既有断言，属于另一个决定；记在这里，免得下一个人以为这一腿等于「已发出」。

## 风险

- **R1**：三条决定都指向「新表」，迁移数量持续增长（已到 027）。缓解：每表一件事，
  不为省编号合并；`migration-check` 的必需表清单同步登记。
- **R2**：`Permission::Read` 一旦进入枚举，任何按权限穷尽匹配的代码都会编译失败——这是好事
  （迫使逐个复查），但会让「只加枚举、不加端点」的那一版看起来像半成品。已在 D1 写明时机。
- **R3**：`project_owners` 与 `project_members` 并存，「负责人必须先是成员」靠复合外键，
  而 `project_members` 至今**没有生产写入者**——外键能挡住「非成员当负责人」，
  但挡不住「整个项目一个负责人都没有」。这条要落到确认命令的错误文案里，
  不能让人误以为是权限不足。
