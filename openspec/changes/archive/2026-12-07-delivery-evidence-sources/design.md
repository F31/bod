## Context

v16 归档报告 §40.3 把「四类证据来源」判为语义错配：`EvidenceStamp.source` 是渠道（连接器/人工/内部），规格要的是内容（执行端报告/测试结果/客户环境观测/客户签收）；客户签收没有回执表（§40）。本 Change 只补这两项事实源，不碰附件、委任/epoch、影响预览或保留期。

约束：`delivery_observations` 与 `delivery_observation_sources` 已存在；`open` 会重放全部迁移，`ALTER TABLE ADD COLUMN` 不幂等（AGENTS 第 20 条），所以新增语义走侧表。控制面仍是唯一写者（ADR-0011）；`authorization::access_record` 仍是唯一授权入口。

## Goals / Non-Goals

**Goals:**
- 观察记录带独立 `content_kind`；旧记录缺省为 `unclassified`，不猜测。
- 客户签收成为可落库、可回读、可幂等的回执，且与内部验收/覆盖结论分开。
- 交付物详情按目标给出渠道、内容与签收事实；缺就显示缺。
- 前端实际读取新字段，而不是只在 DTO 存在。

**Non-Goals:**
- 附件引用登记（2.5）、委任到期/epoch（1.11①）、影响预览（2.4）、备份保留期/副本/到期复核（1.4/1.5）。
- 观察器/移交与代次 fencing（`resume-scope-and-delivery` 3.1）；本 Change 只扩既有观察事实，不新建观察模型。
- 外部 IdP、远程管理入口、移动端/插件签收。
- 让客户签收自动等于内部接受或 `covered`。

## Decisions

### 1. 内容语义放侧表，不改主表

新增 `delivery_observation_semantics(observation_id PK, company_id, content_kind, recorded_at_ms)`，`content_kind CHECK IN ('execution-report','test-result','customer-environment-observation','customer-signoff')`。主表不动；读侧 `LEFT JOIN`，没有行就是 `unclassified`。

**理由**：迁移会重放，`ALTER TABLE ADD COLUMN` 不幂等；侧表也能让「旧观察没有语义」与「新观察明确 unclassified」在读写上同形。侧表追加式，UPDATE/DELETE 由 trigger 拒绝。

**替代**：重建 `delivery_observations`（本仓无重建先例，且会动历史）；把内容塞进 `source_kind`（正是本次要修的错）。

### 2. 观察请求带可选 `content_kind`

`RecordObservationCommand` 增加 `content_kind: Option<ContentKind>`；入口把 `None` 视为 `unclassified` 并写入侧表（或省略行，读侧同值）。`payload_fields` 必须包含它，否则同键异内容会被误判为重放。CLI `--content-kind` 可选，省略时明确写 unclassified。

**理由**：既有 CLI/测试不必一次性全改；但读侧绝不从渠道推断。**代价**：旧调用产生 unclassified，前端要如实显示。

### 3. 渠道与内容并列投影

`EvidenceStamp` 增加 `content_kind: Option<String>`，保留 `source` 作为渠道。交付物详情与跟踪项视图同时给两者；客户视图继续按现有规则裁剪（`restricted` 时 source/observed_at 裁掉，content_kind 一并不显示内容语义，避免从受限证据推断）。

**替代**：把 `source` 改成四类内容（会丢掉渠道；且既有调用与客户裁剪全部要改语义）。

### 4. 客户签收是独立回执

新增 `delivery_acceptance_receipts`：

- 主键 `receipt_id`；`(company_id, idempotency_key)` 唯一（回执重放）。
- 绑定 `tracking_id`、`target_id`、`artifact_revision`、`digest`、`accepted_at_ms`、`accepted_at`、`signer`、`signer_role`、`note`、`correlation_id`、`recorded_at_ms`。
- 追加式：UPDATE/DELETE 由 trigger 拒绝；同一目标可有多条（历史签收），读侧按时间列出。
- 不写 `artifact_acceptance`、不改覆盖判定；`judge_coverage` 只在未来规格明确要求时读取它。

写入入口 `POST /api/v1/delivery-acceptance-receipts`：主体从宿主会话/令牌来；跟踪项/目标必须属于该公司；`artifact_revision` 与 `digest` 必须与目标当前或历史事实匹配（不匹配拒绝）。回执是**客户签收**，不是内部接受。

**替代**：把签收塞进 `delivery_observations`（会与部署/回滚混成同一时间线，且缺少签署人/回执幂等）；复用 `delivery_signoffs`（那是设备签署，不是客户签收）。

### 5. 详情与前端

`GET /workbench/deliverables/{id}` 每目标增加 `acceptance_receipts` 列表与证据的 `content_kind`。前端 `screen33.ts` 显示「渠道：… / 内容：…」，`unclassified` 显示未分类；客户签收区显示签署人、时间、制品修订与摘要；没有就是「没有回执」，不用部署观察补。`evidence.ts` 不再从 source 推四类。

### 6. 与 `resume-scope` 3.1 的边界

`resume-scope` 3.1 是观察器/移交与代次 fencing；本 Change 不实现观察器、不新增观察来源，只给既有 `delivery_observations` 补内容语义。两处共用 `ObservationRow`/`EvidenceStamp`，不建第二套观察模型。若 3.1 需要新的观察输入，它应复用本 Change 的 `content_kind` 与签收表。

## Risks / Trade-offs

- [旧观察没有语义] → 读侧 `unclassified`，前端明说未分类；不批量回填、不猜。
- [客户签收被误读成验收/覆盖] → 独立表与独立 DTO；测试断言签收后 `artifact_acceptance` 与 `judge_coverage` 不变。
- [同键异载荷] → 幂等键作用域 `(company_id, idempotency_key)`，指纹含跟踪项/目标/修订/摘要/签署人，冲突拒绝。
- [客户视图泄露] → 受限证据不投影 content_kind；签收按目标放行，跨客户不可见。
- [迁移重放] → 侧表/回执表均 `CREATE TABLE IF NOT EXISTS`，trigger 同样幂等；不改主表。
- [前端只在 DTO 有字段] → 组件测试实际读 `content_kind` 与 `acceptance_receipts`，缺字段时显示未分类/无回执。

## Migration Plan

1. 迁移 065：观察语义侧表 + 追加式 trigger；不写历史数据。
2. 观察入口开始写 content_kind；旧记录读为 unclassified。迁移 066 再建客户签收回执表。
3. 客户签收入口上线后再让前端显示签收区；在此之前详情字段为空数组。
4. 回滚：停止写新表即可；旧代码忽略侧表/回执表。已写回执保留，不删除历史。

## Open Questions

- 客户签收是否需要客户侧身份（客户协作者令牌）还是由发布操作人代录；本 Change 先要求宿主主体，并记录 `signer_role`，不伪造客户认证。
- 签收是否应进入 `CoverageInput` 的 `CustomerResponse`；当前规格未要求，先不接线，留独立事实。