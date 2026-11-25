# 推进型写入点清单（p9 tasks 1.1）

> 采集日期：2026-11-24。对象：`crates/bod-app/src`（生产代码）。用例内 SQL 单列在 §5，
> 不计入判定——它们的语义是「绕过应用层证明库层拦得住」，不是写入路径。
>
> 可复现采集（两条都要跑，第二条独立于脚本的正则差异）：

```bash
# 全量计数：文件内 `#[cfg(test)]` 之后的不算生产
python - <<'PY'
import io, os, re
from collections import Counter
prod, test = Counter(), Counter()
for d, _, fs in os.walk('crates'):
    for f in fs:
        if not f.endswith('.rs'): continue
        p = os.path.join(d, f).replace('\\','/')
        t = io.open(p, encoding='utf-8').read()
        c = t.rfind('#[cfg(test)]')
        for m in re.finditer(r'\bUPDATE\s+[A-Za-z_]', t):
            (test if '/tests/' in p or (c != -1 and m.start() > c) else prod)[p] += 1
print('prod', sum(prod.values()), 'test', sum(test.values()))
PY
# 读数：prod 38 / test 27
```

## 1. 判定准则（先定口径，再逐行）

任务的问法是「哪些只需写 `work_package_tiers`、哪些不适用」。这个问法默认了「每条推进型
写入都要碰代次」，但仓库现状不是这样，所以先把三种判定分开，否则清单会变成一堆含糊的
「视情况」：

| 判定 | 含义 | 本次条数 |
|---|---|---|
| **A 写 tiers** | 该写入本身改变组织代次 | **0** |
| **B 读 tiers 守卫** | 不改代次，但写的是**工作包推进状态**；旧代次的写者必须先读 `work_package_tiers` 比对，不等即拒 | **4** |
| **C 不适用** | 不改变「谁负责、做到哪、算不算完成」 | **34** |

A 为 0 不是漏项：`work_package_tiers` 还没建（`030`，1.8 才落），且按 D6/D7 只有
`store::generations::commit_regroup` 一个入口能改代次。现存写入点里没有任何一条**应该**改代次；
真要把某条判成 A，等于允许它在 `commit_regroup` 之外推进代次，正好是 D7 禁止的事。

B 的四条是本次盘点的实质产出（§3）。

## 2. 口径三条（跨域写入必须写清，否则数字对不上）

**① `issues.generation` 不是组织代次。** `store/project.rs:530` 是全仓唯一写 `generation` 列的
语句，但它的 `generation` 是**规格代数**（`resource_version` 做 CAS，`observed_generation` 做
对账），与 p9 的「有效改组前进一个号」同名字不同义。两者不得互相赋值：把组级代次写进
`issues.generation` 会让 issue 的规格对账逻辑误判为「有未观察到的规格变化」。

**② `work_queue` 的三个 `*_generation` 是队列代数。** `wanted/claimed/completed_generation`
表达「这次唤醒要处理到第几版」，与组织代次无关。研判的 `Claim.claimed_generation` 取
`claimed_generation` 是**同名字段**，语义是「认领时队列停在哪一代」，不参与组织代次比较。

**③ 交付域（`store/delivery.rs`）用 `resource_version` 而非代次。** 交付跟踪的推进与组织改组
是两条正交的线（改派不改变「已送达什么」），所以 `delivery_tracking` 的 CAS 只认
`resource_version`。判据：**一次改组不得让任何交付证据失效**——若哪天要动交付行，必须给出
「为什么这次改组使该证据失效」的理由，不能只因为「顺手一起改」。

## 3. B 类四条：需要读 tiers 守卫（1.8 落地后补）

这四条都写「工作包推进状态」，且**都不校验任何代次**。旧代次的执行者只要事务能提交，就能
把状态改回去——正是 design D7 Risks 里写的那条「只校验 version、不读 tiers，旧代次仍能写入」。

| 位置 | 表.字段 | 现有守卫 | 为什么属于 B |
|---|---|---|---|
| `store/artifact.rs:418` | `artifacts.accepted_revision` | `accepted_revision = ?3`（以当前接受指针做 CAS） | 推进「该产物已接受的修订」。旧代次重放会推进一份已被改派作废的产物 |
| `store/artifact.rs:423` | `artifacts.accepted_revision` | `accepted_revision IS NULL` | 同上，首接受一支；「IS NULL」只防重复，不防代次 |
| `store/artifact.rs:679` | `acceptances.superseded_by` | `superseded_by IS NULL AND acceptance_id <> ?1` | 推进「该包当前验收指针」。旧代次再次验收会把指针翻回旧修订 |
| `store/artifact.rs:762` | `work_package_states`（upsert） | **无**：`ON CONFLICT(issue_uid, revision_id) DO UPDATE` 覆盖 `required/accepted_revision/running/blockers` | 工作包推进状态的唯一写入口；`apply_verification_failure` 与 `mark_work_package_accepted` 都走它，两者都不读代次 |

补法（1.8 的完成判据之一）：这四个入口在写之前读 `work_package_tiers(issue_uid, revision_id)`，
与调用方声明的代次比对，不等返回 `StaleGeneration` 且不写。**不在本清单里改成写 tiers**——
它们不改代次，让它们写就多出四个能改代次的入口。

**落地结果（2026-11-24，1.8）**：四条里只落了第 4 条，另外三条**不接**，
理由是「缺的不是代码而是数据」：

| 位置 | 状态 | 原因 |
|---|---|---|
| `work_package_states` upsert（原 `762`） | **已接** `ensure_current_revision` | 入参本来带 `revision`，而 `work_package_tiers.revision_id` 就是该包当前业务修订；改组必然产生新修订，故「写旧修订的推进状态」≡「旧代次写入」，报 `StaleRevision` |
| `artifacts.accepted_revision` ×2 | **未接** | 入参是 `artifact_id`，不带修订，调用方也没有代次可传 |
| `acceptances.superseded_by` | **未接** | 同上 |

未接的那三条要一张「认领时的代次快照」表（`031`）才能诚实落地：让写者带着它认领时看到的
代次来写。硬加一个「自己读当前代次再传回来」的参数是恒真比对，等于把守卫做成装饰——
green 但旧代次照样能写，比没有更糟。见 design D16 七、`tasks.md` 1.11。

## 4. C 类三十四条（逐行给理由）

### store/artifact.rs（已在 §3 列 4 条）

无其余。

### store/budget.rs

| 位置 | 语句 | 理由 |
|---|---|---|
| `138` | `budget_limits` upsert（`version` 由调用方给） | 限额是配置事实，不是交付推进；且 D06 要求「费用留在原账目」，改组不得改限额归属 |
| `313` | `reservations` 金额与 C/R/U 状态 | 同上。预算的守卫是 C/R/U 互斥（I-71），与代次无关 |

### store/delivery.rs（跨域，口径见 §2③）

| 位置 | 语句 | 理由 |
|---|---|---|
| `1334` | `delivery_source_candidates.state` pending→confirmed | 候选归因，不改交付事实；CAS 在 `state='pending'` |
| `2459` | `delivery_drafts` 覆盖全字段（**无 CAS**） | 草稿是拟稿态，未产生外部效果；风险记在 §6 |
| `2609` | `delivery_tracking.resource_version + 1`，CAS `resource_version` | 交付推进的正确做法样本：只推进自己的版本，不碰代次 |
| `2737` | `delivery_drafts.status = 'pending-review'`（**无 CAS**） | 状态回退到待复核，幂等；风险记在 §6 |
| `2743` | `delivery_send_intents.status/block_reason`（**无 CAS**） | 意图被拦，幂等写；风险记在 §6 |
| `3296` | `delivery_send_intents.status/reconcile_note`（**无 CAS**） | 对账结论，幂等写；风险记在 §6 |
| `3303` | `delivery_drafts.status`（**无 CAS**） | 与 `2737` 同义的第二处（两条代码路径），风险同记 §6 |

### store/execution.rs

| 位置 | 语句 | 理由 |
|---|---|---|
| `240` | `invocations.execution_id`，CAS `execution_id IS NULL` | 执行归属，不改交付 |
| `256` | `invocations.state` | 执行态 |
| `358` | `observation_cursors` upsert | 观测水位 |
| `412` | `observations.processed = 1`，CAS `processed = 0` | 幂等标记 |
| `433` | `adapter_capabilities` upsert | 能力声明；**它是研判「能力」事实的来源**，故口径单列：过期只按 `observed_at_ms`/`expires_at_ms` 判，不按代次 |
| `464` | `probe_results` upsert | 探测结果，同上按 TTL 判过期 |

### store/governance.rs

| 位置 | 语句 | 理由 |
|---|---|---|
| `289` | `history_disputes.state`，CAS `state='under_review'` | 争议态，不改交付 |
| `425` | `agent_org_metadata` upsert | 组织元数据（`reports_to`），改组时由治理命令写，与包推进正交 |
| `722` | `takeover_intents` 全字段，CAS `version` | 接管意图自身版本，不是组织代次 |
| `828` | `management_appointments`，CAS `version` | 治理委任；其代次是 `authority_epoch`（§2①同理） |
| `906` | `management_scope_heads`，CAS `version` | 同上 |

### store/maintenance.rs

| 位置 | 语句 | 理由 |
|---|---|---|
| `301` | `reconciliation_cases` upsert | 对账案卷态 |
| `356` | `cleanup_requests.state/blockers` | 清理请求态 |
| `403` | `issues.deletion_requested_at`，CAS `IS NULL` | 删除标记，不改分工与完成度 |
| `418` | 同上（按 `uid`） | 同 |

### store/project.rs

| 位置 | 语句 | 理由 |
|---|---|---|
| `530` | `issues` 全字段含 `generation/observed_generation/phase`，CAS `resource_version` | 规格推进。口径见 §2①：**此 `generation` 非组织代次**，不得互写 |

### store/queue.rs

| 位置 | 语句 | 理由 |
|---|---|---|
| `126` | `work_queue` upsert，**无 CAS**（覆盖 `state/lease_owner/lease_token/*_generation`） | 队列推进。安全前提见 §6①：调用方必须在同一 `BEGIN IMMEDIATE` 事务内完成「读→改→写」 |
| `278` | `outbox_deliveries.status/attempts` | 出站投递态 |
| `306` | `work_queue` 认领，CAS `lease_token` + `state='pending'` + 到期 | 认领写；**它是研判「认领」事实的来源** |
| `340` | `work_queue` 完成，CAS `lease_owner` + `lease_token` + `state='running'` | fencing 正确样本 |
| `368` | `work_queue` 过期回收，CAS `state='running'` + 到期 | 只恢复处理权 |

### store/revoke.rs

| 位置 | 语句 | 理由 |
|---|---|---|
| `131` | `grants.active = 0` | 全撤（020 水位），撤销语义；**它改变研判的授权事实**，故研判必须现读而非缓存 |
| `136` | `project_members.active = 0` | 同 |
| `141` | `customer_bindings.active = 0` | 同 |
| `146` | `release_operators.active = 0` | 同 |

## 5. 排除项：用例内 SQL 27 条

`history_continuity.rs` 14、`store/tests/*` 7、`store/queue.rs` 0（其用例走 `put_queue` 而非裸 SQL）、
`coordination_run.rs` 1、`budget_admission.rs` 1、`cleanup_recovery.rs` 1、`scope_boundary.rs` 1、
`store/facts.rs` 1、`store/revoke.rs` 1。

排除理由：它们是**负向用例**，直接打 SQL 证明库层触发器/CHECK 拦得住（如
`UPDATE acceptances SET reason = ...` 被不可变触发器拒）。统计它们会得出「有 27 条无守卫的
推进型写入」这种与实际相反的结论。

## 6. 三条发现（本次盘点顺带查出，不属于 1.1 的勾选条件，但必须记）

**① `put_queue` 无 CAS，靠事务隔离成立，不靠语句。**
`BEGIN IMMEDIATE`（`store.rs:523`）在事务一开始就取写锁，因此 `wakeup::accept_in` 的
「读队列 → `apply_accepted_wake` → 写回」不会被别的写者插入。**前提是读与写在同一事务内**：
若将来出现「事务 A 读、事务 B 改、事务 A 再写」的写法，这条 upsert 会静默把 `lease_token`
与 `state` 退回旧值。清单按「现状安全、前提要写下来」记录，不判为待修。

**② 交付草稿有四条无守卫的状态直改**（`2459/2737/2743/3296/3303`，其中 2459 覆盖全字段）。
它们的共同点是「幂等重写同一状态」，所以暂时无害；但它们与 `2609` 的 CAS 写法并存，
说明交付域内部就不统一。建议在 p10 的分发意图写命令里统一成 CAS，**本轮不改**——
不在没有失败用例的情况下改交付写路径。

**③ 研判的七项事实来源已全部落地，无须新表。**
`capacity` 的上限来自 `budget_limits(dimension='concurrency', scope_kind='agent'|'work_package')`
（读路径 `UnitOfWork::get_budget_limit` 已存在），占用来自
`work_queue(state='running' AND lease_owner = ?)`；`dependency` 来自
`work_package_states.blockers`（`apply_verification_failure` 会写入 `验证失败：…`）。
**上一轮 design D13 判「两项无来源」是错的**，已在 D13 追加更正段。附带一条语义提醒：
`blockers` 装的是「这个包当前被什么挡着」，不专指上游依赖，研判输出 `dependency` 阻塞时
必须原样带出 blocker 文本，不得改写成「依赖未完成」。

## 7. 结论

- 生产代码 `UPDATE` **38 条**，其中 **A（写 tiers）0 / B（读 tiers 守卫）4 / C（不适用）34**，
  无遗留空项。
- 1.1 的完成判据「不允许遗留空项」按上表满足；**B 类的四条守卫代码属于 1.8**，
  在 `work_package_tiers` 建好之前无法写，故 1.1 只交清单与判据，不改代码。
- 下一步顺序不变：1.2/1.3 冻结口径 → 1.5 缺口表（`029`）→ 1.8 代次表（`030`）+ B 类四条守卫
  → 之后才谈 B4 装配（七项事实已有来源，不再需要「补两条事实源」这一步）。
