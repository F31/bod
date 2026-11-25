# Design: P11 可恢复交付

## D1 接续是投影，不是第二份状态

LR01 要的是「从持久记录恢复」。库里已经有：工作包（`issues`）、包侧代次与修订指针
（`work_package_tiers`）、组级代次（`organization_generations`）、开放缺口
（`coordination_gaps`）、结果未知的外部动作（`outbox_deliveries.status = unknown`）。

再建一张 `resume_state` 会与这些表漂移。接续视图在读时装配，结论不落库。

被否：把 P0 `doctor` 输出当 LR01。doctor 回答「库能不能开」，不回答「这个项目从哪接」。

## D2 unknown 不得写成成功

装配时 `outbox_deliveries` 的 `unknown` 必须原样列出。把 unknown 折成 0 条或
`confirmed` 等于宣称外部动作已结束。缺项目时返回空快照（generation = 1，包列表空），
不是错误——空项目也要能接续。

## D3 部署纠正是新动作，不是改写原动作

T05 / MP-T6：原部署行追加式保留；纠正是新的意图，带独立授权、关联原动作标识，
走 T04 双点核验。请求回执只证明受理。

P8 `delivery_correction` 绑的是发送意图与替代草稿，值域是 withdraw/supersede。
P8 6.2 在观察写入同事务自动插更正，没有独立授权。两者都留下，MP-T6 另起对象。

被否：给 `delivery_corrections` 加 `kind=deploy` 列。加列不幂等（D11）。

## D4 迁移号

027 归 P10 1.3（`project_owners` + 通道策略 + 目标授予 + 逐次批准四表）。P10 1.2 分发意图占用 **031**（P9 1.11 租约代次快照
没有读取路径、已改期，编号收回）。P10 2.2 重验状态占用 **033**。本 Change 纠正表用 **032**。1.x 零迁移。

## D5 读权枚举先于读端点

P10 D1 已批 `Permission::Read`，可见性 = 成员 ∪ Read 授予。本 Change 只把枚举和
`as_str`/`parse` 落地，**不改 `is_visible`**——仓里唯一读入口是本机 CLI 操作者视图，
往那里接 Read 等于用假过滤冒充真过滤。接线留给 P10 与 MP02 同批。

## D6 栈约束

架构 v1.5.1 §0.2 画了 Tokio/Axum/Vue。ADR-0001（同步栈）与 ADR-0002（工作台不引框架）
未撤销。本 Change 不引入这三项。撤销条件仍写在那两份 ADR 里。

## D7 032 只放库层真能拦的东西（2.1，2026-11-25）

`delivery_deploy_corrections` 绑五项（原动作 / 项目·跟踪项·目标 / 获准版本 / 独立授权引用 /
幂等键），外键指向 `delivery_dispatches` 与 027 的授予、批准两表。库层实际拦住的是：

| 规则 | 手段 | 能不能响 |
| --- | --- | --- |
| 原动作必须存在且同公司 | 复合 FK `(company_id, original_dispatch_id)` | 能（031 有该列的唯一索引） |
| 项目/跟踪项/目标必须与原动作一致 | 触发器 `matches_original` | 能（值抄错就报） |
| 授予必须当前有效且项目/目标/目的地匹配 | 触发器 `grant_is_live` | 能（停用后仍挂得住＝假授权） |
| 逐次批准必须属于所引用的授予 | 触发器 `approval_fits_grant` | 能（借别处的批准＝绕过审批） |
| 同一幂等键不得落第二行 | 唯一索引 `(company_id, idempotency_key)` | 能 |
| 登记后不得改写或删除 | `no_update` / `no_delete` | 能 |

**明确不建的守卫**：「原动作结果未知则先对账」。分发意图没有 unknown 态——031 无状态列，
033 的 CHECK 只有 `prepared` / `pending-review`，而 P10 的分发路径不写 `outbox`
（`dispatch_accepts_without_an_outbound_effect` 已断言零外发）。在库里写一条
`NOT EXISTS (... status = 'unknown')` 的触发器，会是一条**永远不会响**的守卫，等于把
「我们查过了」写在代码里。这条判定放 2.2，届时若仍无事实源，就按 D3 之前的口径处理
（收窄或明确依赖上游），不在这里假装。

「策略是否要求逐次批准」同理：`requires_approval` 在 027 的策略表，跨表判定留 2.2；
库里只在**填了**批准时校验它属于该授予。

**踩坑（写进用例时踩到的）**：SQLite 的 BEFORE INSERT 触发器**不保证顺序**，实测按创建顺序
倒序执行。所以「换目标」场景若目标二没有自己的有效授予，会先撞上 `grant_is_live` 而报授予的错，
测不到 `matches_original`。用例的写法是**把其他规则全部满足，只让一条违反**——
`seed_second_target_with_its_own_grant` 就是为这个准备的。

## D8 「结果未知」的事实源是 outbox，不是 033（2.2，2026-11-25）

D7 留的开口是：MP-T6 第一条分支「原动作结果未知则先对账」没有事实源。当时摆了两条路
（给 033 加 `unknown` 取值 / 让分发接 outbox），实测后**两条都不走**，走第三条。

**判据一：这个仓里的「结果未知」已经锚在 outbox 上。**

| 位置 | 已经在做的事 |
| --- | --- |
| `store/coordination.rs`（`unknown_actions`） | 接续视图查 `outbox_deliveries WHERE status = 'unknown'`——R1-S2 的落点 |
| `delivery_dispatch.rs` `resume_dispatch` | 该分发**有** outbox 行 → `ReconcileFirst / AlreadyOutbound` |
| `store/dispatch.rs` `outbound_recorded` | `EXISTS(SELECT 1 FROM outbox_deliveries WHERE event_or_command_id = d.dispatch_id)` |

也就是说判定代码 1.x 就写好了，缺的只是让判定为真的那行数据。

**判据二：给 033 加取值不能让分支响，而且会被误读成阻断。** 没人会写那个值；
`store/dispatch.rs` 的重验消费是 `if status != "prepared"` → `IntentState`，
`unknown` 在那里表现为「不可再验」，不是「先对账」。另外 033 的语义是**出站前重验结论**，
不是出站结果——两条时间轴共用一列，之后谁都说不清这一行到底在说什么。

**判据三：让分发接 outbox 是对的，但不是现在。** 它要连带三件事：
① 翻转已归档切片的一条断言（`dispatch_accepts_without_an_outbound_effect` 断言 outbox 为 0），
按 openspec 口径这得是 `MODIFIED` 而不是代码里偷改；② 分发意图会进 Effect Gate 派发扫描
（`classify_recovery`：Prepared 到期 → Dispatch），等于真的声明「有东西要发」，没有适配器就
永远停在 prepared；③ unknown 仍然造不出来，还得给 deploy 一条对账入口（P8 只有
`reconcile_send_intent`，绑 `delivery_send_intents`）。三件合起来不是 2.2 的量级。

**所以 2.2 的做法是「判定接线，事实源留空」**：受理点直接查 outbox 里
`status IN ('dispatched', 'unknown')` 的那一行。本切片生产路径造不出该状态
（P10 不写 outbox），因此：

- 用例用**直插的出站记录**证明这条分支真会拒（outbox 到 `delivery_dispatches` 没有外键）；
- tasks 写明「本切片不可达」，不声称已经能遇到；
- 接上第一个真实渠道适配器时，它自动从「不可达但可用」变成「可达」。

`dispatched` 也算未知：已经发出但没有回执，同样不知道落没落地。`prepared` 不算（还没发），
`confirmed` / `failed` 不算（已有定论）。

**2.2 顺手定下的三件事：**

1. **目标与目的地由原动作决定，调用方不能填。** 命令只收「原动作 / 获准修订 / 授予 / 幂等键」，
   CLI 对 `--target` / `--dest-environment` / `--dest-identity` 直接报错。032 的
   `matches_original` 触发器因此变成兜底而不是主判据——不给抄错的机会比事后报错更省。
2. **获准修订必须真通过验收**（`DEPLOY_CORRECTION_REVISION_NOT_ACCEPTED`）。与 P10 分发同一口径；
   否则纠正就是绕过验收往环境里塞版本的通道。
3. **纠正不受「跟踪项已关闭」限制**，与分发受理不同。交付的东西出了问题，关闭不是拒绝回滚的理由。
   这条**没有**另写用例（本切片造不出「关闭后纠正」的差异结论），照实记在这里。

## D9 纠正的两处核验只落地第一处，第二处与「生效」明确留空（2.3，2026-11-25）

MP-T6 五分支在 2.3 逐条对照后，**三条能真响、两条如实记为不可达**。先说清不可达的那部分，
因为它们是这一节存在的理由。

**先纠正 2.1 的一个错判。** D7 之后我曾判断「入队后撤权」的时序造不出来，理由是 032 的
`no_update` 不允许回头改行。**这句是错的**：撤权改的是 027 的 `dispatch_target_grants.active`，
032 的两个触发器只护 `delivery_deploy_corrections` 自己；027 里只有 `dispatch_approvals`
禁改禁删，授予表没有。所以「受理 → 撤权」的时序一直造得出来，`a_correction_cannot_use_a_grant_
that_was_turned_off` 早就在用那条 UPDATE，只是写在登记之前。

**真正的障碍是「阻断」没有消费点，不是时序。** 纠正登记后，全仓没有代码读它去推进或外发；
`delivery_deploy_corrections` 只有三处读者：受理时 INSERT、重放时按键查 id、`load_deploy_correction`
读回。T04 的「入队后、实际外调前按原绑定重装当前事实；失效时阻断并记录待复核」在这个仓里
**已经实现，但只在分发通道**：`recheck_delivery_dispatch` + 033 `pending-review` +
`BlockDispatch` 审计，P10 的 `mp_t4_a_moved_destination_blocks_and_never_rewrites_the_intent`
就是它的证。纠正通道没有对应物，因为纠正没有外发路径。

| MP-T6 分支 | 2.3 的处置 |
| --- | --- |
| 原结果未知 → 先对账 | 真用例（2.2 已落，库层两条 + CLI 一条） |
| 缺少纠正授权 → 零外效 | 真用例（2.2 已落，四种拒绝各自独立） |
| 入队后撤权 → 阻断 | **真用例，但只钉到第一层**：授权检查排在幂等之前，撤权后同一句话再提交撞 `GrantNotLive` 而不是 `replayed`；配基线外发行不变 + 纠正行可读回 |
| 获准纠正 → 新标识 + 关联原动作 | 真用例：`dcr-` 前缀、标识 ≠ 原动作、原行三列未动 |
| 只收到请求回执 → ≠ 生效 | **不可达**，见下 |

**明确不建的两样，与 D7 同一条理由（建了就是永远不会响的守卫）：**

1. **纠正的「外调前重验」函数或表**。没有调用者——纠正不走外发。要建就得连带一张与 033 同形的
   状态表（032 加 `status` 列不可行，ADD COLUMN 不幂等，D11），而这张表在第一个渠道适配器出现前
   永远是 `prepared`。分发侧那张 033 之所以该建，是因为它真被 `dispatch-check` 调用。
2. **「纠正生效」这一列**。规范说「目标环境匹配获准修订后记录纠正生效」——生效要来自信任的环境
   观测。本仓的观测只有 `delivery_observations`（绑跟踪项目标），没有「部署环境实况」这一路；
   加一列「生效」而没有写入者，等于把「我们记了」写在库里。

**所以 2.3 的最后一条分支不做假用例**：用例要能红，红了才有信息。这里没有可观测对象，
写成用例只会是「断言一个恒真的事实」。这条的判据与回访条件写在这里：

- 需要三样：渠道回执（谁发的、回了什么）、部署环境观测（目标环境实报的版本）、
  一条把「回执 + 观测比对通过」记下来的追加对象。
- 回访触发条件：**出现第一个真实部署渠道适配器**（与 D8 的 `dispatched` / `unknown` 同一条）。
  届时把 2.2 的「本切片不可达」、D8 的裁决、D9 的这两样一起重做，并重跑 MP-T6 全五条。
- 那之前，支持矩阵对应的 P11 段（§14，D10 定）维持 **0 Supported**——MP-T6 的第一句是
  「声明部署通道的实现」，没有实现就没有声明，也就没有可报告的通过证据。

## D10 归档前置四问（2026-11-25）

与 P10 的 D14 同一套口径，四问逐条给结论与依据。

### 一、需求名是否零重名：零重名

3 条需求名在 `openspec/specs/` 与全部 `changes/*/specs/` 里搜过，只出现在本 delta：
「接续视图从持久记录装配且不写库」「接续按当前代次与责任重读」「部署纠正是独立授权的新动作」。
capability 名 `recoverable-delivery` 也不与现有 14 个重名，归档后是第 15 个。
口径与 P10 一致：`delivery-dispatch` 是 P10 新建，`recoverable-delivery` 是 P11 新建——
「接续」与「部署纠正」在现有 capability 里都没有可挂的宿主
（`direct-delivery` 是发送与答复，`coordination-loop` 是研判与改组）。

### 二、`referenced == 91` 动不动：不动

- `BINDING_SOURCES`（`verification_registry.rs:36-108`）到 **P7 结束**，P8 / P9 / P10 均未纳入。
- P11 全目录只有 `tasks.md` 一处出现 `G-1` / `G-50` / `I-72`，且是**读数引用**
  （「G-50 91/92/68 PASS」），不是绑定意图。
- 若纳入：`coverage_counts_cover_all_active_change_sources` 的 `assert_eq!(report.referenced, 91)`
  与注释「P0—P7」都要改，而 P11 引用的两项都已登记（`gaps` 仍为空），**没有任何新增覆盖**——
  改断言换不来一条新证据，只是把数字从 91 挪到 92。
- `I-72 未被规格引用` 这条 G-50 提示是既有状态（P8 登记、P8 不在来源里）。
  **P11 归档不会让它消失，也不会让它变坏**；要消它得把 P8 纳入来源，那是另一件事。

### 三、支持矩阵要不要开段：开 §14

口径「一个 Change 一个段」。§13 是 P10，P11 另开 §14（`p0-support-matrix.md`）。
结论 **0 Supported / 3 Unverified / 0 Planned**，两条不同原因：

- LR01 两条：做到的是「视图装配」，LR-T1 要的「宿主中断后重启」「离线回放副作用为零」
  没有演练对象——`resume` 是只读投影，重跑命令不等于进程恢复。
- 部署纠正一条：与 §13 同因（无渠道适配器），且更靠前一步——连「回执」都造不出来。

沿用 §13 的说明：P7—P9 仍无独立段落，补它们是另一件事，本段只覆盖 P11。

### 四、场景 ↔ 落点核对：5 条全部有落点，**核对时发现并补了三处断言缺口**

| 场景 | 落点 | 核对结果 |
| --- | --- | --- |
| 空项目仍可接续 | `an_empty_project_resumes_at_generation_one_without_writing` | 代次 1、四个空列表、`issues` / `outbox_deliveries` 行数不变；**补**：`organization_generations` 零行 |
| 结果未知单独列出 | `packages_and_unknown_actions_are_listed_and_foreign_company_is_excluded` | 本公司 `unknown` 列出、外公司与 `confirmed` 排除；**补**：`destination_id` 与 `attempts`（原文只断言标识，没断言目的地） |
| 未改组的项目代次为 1 | 同上两条 | 「返回 1」分不出「真的没有改组记录」与「凭空补了一行」，**补**：表零行断言 |
| 未授权的纠正外部效果为零 | 2.2 四种拒绝 + 2.3 撤权用例 | 已有，零行 + 零外发 / 基线外发不变 |
| 原结果未知时先对账 | `a_correction_is_refused_while_the_original_outcome_is_unknown` | 已有，`unknown` / `dispatched` 两态各一条 |

另有一处**需求比场景宽**，不在上表五条里但同样影响了 §14 的判定：
需求 2 写「报告…包侧代次、业务修订指针与当前责任人」，而原夹具的包 `assignment: None`、
tier 全是自动种的代次 1——**责任人一格永远 `None`、修订指针永远 `None`**，等于三个字段里
两个没被真实数据走过。补法是 `sample_assigned_issue`（带指派）+ 把 tier 改到
`generation = 2 / revision_id = 'rev-7'`，再补两个否定句（未指派不猜责任人、未改组无修订指针）。

**教训（与 D7 的「踩坑」同一条）**：核对场景↔落点不能只看「有没有一条用例提到这件事」，
要看**用例断言到了哪个字段**。这三处缺口都不是笔误，是「用例存在但只断了一半」——
比没有用例更难发现，因为门禁全绿。

### 归档后要同步的数字

14 → **15** capability；82 → **85** 需求；97 → **102** 场景（本 delta 3 需求 / 5 场景）。
`AGENTS.md` 的切片表与规格库存口径、`project-engineering-file.md` §1 / §2 随归档更新。
