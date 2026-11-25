# Proposal: P10 多项目交付（MP）

## Why

规范 v1.3.3 把主线定为**项目交办 → 负责人确认 → 协调、执行与取证 → 逐目标判定 →
获准分发 → 回执核实 → 必要时更正**，并新增 MP01–MP05 与 MP-T1–T5。

P8 已经把 T 侧做出来了（逐目标事实、共用覆盖判定、草稿、双点外发核验、观察入站、
追加式更正、观察委任），但 MP 侧几乎为零。以下三条不是「还没排期」，而是**开工前必须
先定的数据模型缺口**——先写代码再定模型，等于把返工写进计划。

1. **「负责人」不是主体，也不是角色。** MP01 要求「有权负责人确认」，MP05 要求
   「负责人接管」，但 `project_members` 只有 `kind ∈ (user, agent)`，没有 role 或
   is_owner（`020_stage_facts.sql:25-39`）；`delivery_tracking.owner_id` 是自由文本，
   空串表示未指派，不在成员表、无权限含义（`016_delivery_tracking.sql:20-21`）。
   **谁在确认，现在没有可判定的来源。**

2. **权限体系里没有「读」。** MP-T5 要求「分别撤销读权与仅操作权」，而
   `Permission` 只有 `Dispatch / ManageBudget / Accept / ManageScope`
   （`bod-core/src/model.rs:81-86`），F03 列的五个动作权限里也没有「读」；
   `authorization_revocations` 只有 `principal_id`，连「只撤项目乙」都表达不了
   （`020_stage_facts.sql:70-79`）。**要撤的读权在数据上不存在。**

3. **分发三件套没有载体。** MP04 要求「项目、目标、已接受制品版本、支持该目标的
   当前有效判定、获准通道及实际目的地」。`delivery_send_intents` 原先只有自由文本
   `target_channel`（`023:14`）；`026` 已补上「意图 → 目标 + 项目」的一对一绑定
   （`delivery_send_intent_bindings`，复合外键 + CHECK），这是 T04 目标绑定的那一半，
   **仍缺**：制品修订、目的地身份、通道策略表、以及「谁批准这个通道」的记录。
   v1.3.3 架构 §15 已把这条写成放行门槛：「若实现缺少等价绑定，将其作为已有 T04 缺陷
   **先于**新增 MP 能力处理」。

三处的共同点：它们都是**授权与绑定模型**，而不是功能。MP01/MP02/MP04/MP05 全部挂在
这三根柱子上，任何一条缺着开工，后续每条都要回头改表。

## What Changes

### 首个交付范围：只声明 MP04

v1.3.3 §一写明「T 可独立用于项目内的交付跟踪」「声明 MP 分发能力时须满足对应 T 契约」，
§17 又写「按实测声明」。据此**首发只声明 MP04（逐目标交付）**，不声明 MP02/MP03/MP05。

理由：MP04 是唯一一个「T 侧已有八成、只差绑定」的能力；MP02 依赖读权与确认记录，
MP03 依赖双 CLI 锁（P8 的 7.7.4 明确不在范围内），MP05 要改目标状态机（影响所有
`state != Open` 的读点）。

### 对象与字段（在批准三问后细化）

- **分发意图**：不复用 `delivery_send_intents`（它是「发一封信」的语义，57 条 CLI 用例
  依赖它）。按 v1.3.2 §14 / v1.3.3 §17「按通道独立放行」，新增表的字段**按通道分列 +
  每通道一条 CHECK**，不用 JSON 载荷——MP-T4 的「错投外部效果为零」需要库层能拒绝，
  JSON 会让错误目的地只能靠应用层记得校验。
- **项目通道策略**：v1.3.3 架构 §4.6 已定「工作台由有权管理者维护项目通道策略，
  由目标权限持有者授予适用动作；策略需要逐次批准时记录该批准」。三个授予点必须分开存。
- **确认记录**：v1.3.3 术语表把它与「执行授权」并列，且要求「确认记录与运行授权分别保存」。
  因此**不复用** `management_appointments`（那是宿主→Agent 的执行授权）。

### 三个待决项（本提案的核心产出）

| # | 问题 | 建议答案 | 不定的后果 |
|---|---|---|---|
| Q1 | 读权与操作权怎么分开 | 新增 `Permission::Read`；可见性 = 成员资格 ∪ `Read` 授予 | MP-T5 无法写用例；MP02 的「查询与计数先应用授权」只能按成员资格粗判，撤读权后旧会话仍可见 |
| Q2 | 撤权粒度 | `authorization_revocations` 增 `(scope_key, permission)`，NULL 表示该维度不限定 | 「只撤项目乙的读权」无法表达，撤权只能主体级全撤——比不撤更粗暴 |
| Q3 | 负责人怎么判定 | `project_members` 增 `role ∈ (owner, member)`；只有 `owner` 能写确认记录 | MP01 的确认记录无主体可填；MP05 的接管无身份可比 |

Q2 落哪张迁移要单独定：改 `020` 会让已发布脚本语义变化，新起 `027` 则会与
`authorization_revocations` 的「单表即真相」冲突。**这个问题必须在动手前答**。

### 实现形状（2026-11-24 核过代码，其中两条的**字面答案实现不了**）

- **Q1 无迁移成本**：`grants.permission` 是自由 `TEXT`、没有 CHECK（`001_initial.sql:88`），
  所以加 `Permission::Read` 只改 `bod-core/src/model.rs:81-86` 的枚举与解析映射，
  **不需要任何迁移**。Q1 因此是纯产品决定，也是三问里最便宜的一问。
- **Q2 / Q3 的字面写法都落不了地**：`020` 是已发布脚本，迁移每次打开都重放，
  `ALTER TABLE ADD COLUMN` 不幂等（`026` 已踩过一次 `duplicate column`），
  `migration-check` 又禁 `DROP` 重建。所以「给 `project_members` 加 `role`」
  「给 `authorization_revocations` 加 `(scope_key, permission)`」只能落成 **`027` 的新表**：
  - `scope_revocations(company_id, principal_id, scope_key, permission, revoked_at_ms, reason)`，
    空串表示该维度不限定（与 `016` 的 `deployment_unit` 同一理由：NULL 在唯一索引里互不相等）。
  - `project_owners(company_id, project_id, principal_id, revision, active, updated_at_ms)` 或等价表；
    不给 `project_members` 加列。
- **更正（2026-11-24，原文写错）**：上一版把代价写成「两张表按 revision 合并」——**不对**。
  核过 `store/facts.rs:281-303` 与 `authorization.rs:693` 后，`authorization_revocations` 的角色是
  **全撤的 watermark**：`revoked_at_revision` 一旦有值，该主体整体被拒（连离线重同步也按它算）。
  把 scope 级撤权并进这个 watermark，会让「撤掉项目乙的读权」变成「撤掉该主体的全部权限」。
  所以真实的形状是**两条不同的查询路径**，而不是一次合并：
  ① 主体级/公司级撤权继续只看 020（全量拒绝 + 重同步水位）；
  ② `(scope_key, permission)` 级撤权在**具体判定的那一点**查，
     且**不得**影响 watermark——否则一次局部撤权就会被放大成全局拒绝。
  代价因此比上一版小，但多了一条必须守住的不变量：**局部撤权不得推高全局水位**。
  另有一条表达力边界要写明：scope 表**不能**表达「全撤」，那是 020 的职责，两张表不互相替代。

### 非目标（本 Change 明确不做）

- MP02 多项目工作台、MP03 共享执行端、MP05 结局与接管。
- 跨 Company 汇总（v1.3.3 已限定「同一 Company 内」，跨公司是隔离与交换的另一件事）。
- MP-T5 撤权用例（缺 Q1/Q2，且仓里没有授权缓存层，用例会退化成「我们本来没缓存」的自证）。
- 三种分发通道全做（§14 允许只声明一种；建议首发「部署」——生效可被环境观测证伪）。
- `acceptance` 快照绑定到意图（目标表只有 INSERT，没有失效路径，现在写就是打不响的守卫）。

## Impact

- **规格**：新增 `specs/delivery-dispatch/spec.md`（MP04 的 requirement + MP-T4 用例）；
  `specs/delivery-tracking/spec.md` 增授权相关 requirement（依赖 Q1/Q2 批复）。
- **迁移**：新表 2–3 张（分发意图、通道策略、确认记录）+ 授权模型变更（Q1/Q2/Q3 定形后）。
  编号从 027 起。**不复用 021**：021 早已低于已应用的 022—026，新写会乱序应用
  （`store.rs:98` 是硬编码升序数组，`migration-check` 不查顺序）；P9 已据此改号到 028。
- **写入口**：按 ADR-0009 裁定 B 只走 CLI，HTTP 写端点保持 `planned`。
- **读入口**：MP04 的证据（验收 / 外发 / 送达 / 生效）以只读投影合成，
  不落第二份结论（I-72 要求单一判定来源）。
- **不受影响**：P8 的 57 条 CLI 用例、`judge_coverage` 的既有输入、`openapi.json` 的现有路径。

## 验收

1. 一个目标上「制品已验收但目标判定失效」被阻断，且外部效果为零（MP-T4）。
2. 同一目标只撤一侧授权时，另一侧按自己的授权继续（C12 的第一组注入）。
3. 未声明通道的分发请求被库层拒绝，不是应用层记得拒绝。
4. 三个待决项有批复记录，且实现与批复一致（批复本身进 design.md）。
