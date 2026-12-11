## Why

v1.6.1 切片 1 归档时把两项证据事实源收窄成非目标：`EvidenceStamp.source` 只有 `connector` / `manual` / `internal` 三个**渠道**值，而规格要的是「执行端报告 / 测试结果 / 客户环境观测 / 客户签收」四个**内容语义**；同时仓里没有客户签收回执表，客户签收只是一句不可落库的标签。渠道不能当内容读——把 `connector` 说成「执行端报告」是编造。本 Change 先补内容语义与客户签收事实源，后续再补附件、委任/epoch、影响预览与保留期。

## What Changes

- 观察录入新增独立的 `content_kind`：`execution-report` / `test-result` / `customer-environment-observation` / `customer-signoff`；缺省为 `unclassified`，读侧**不得**从 `source_kind` 推断内容。
- 新增侧表 `delivery_observation_semantics`（按 `observation_id` 一对一、追加式），避免对 `delivery_observations` 做不可幂等的 `ALTER TABLE`。
- `ObservationRow` / `EvidenceStamp` 增加 `content_kind`；`GET /delivery-tracking/{id}` 与交付物详情原样投影，客户视图按现有规则裁剪。
- CLI `bod tracking observe` 增加 `--content-kind`；省略时写 `unclassified`，不猜。
- 新增 `customer-acceptance` 能力：`delivery_acceptance_receipts` 追加表与 `POST /api/v1/delivery-acceptance-receipts`，绑定跟踪项、目标、制品修订与摘要、签署人、签署时间与备注；回执不等于内部验收、不等于覆盖结论。
- 交付物详情按目标列出客户签收回执；缺失就是缺失，不用观察或外部发送替代。
- 前端交付物详情显示「渠道 / 内容」两列与客户签收区；`unclassified` 显示为未分类，不做四类映射。

## Capabilities

### New Capabilities
- `customer-acceptance`: 客户签收回执的录入、读取与边界（独立于内部验收和覆盖判定）。

### Modified Capabilities
- `delivery-tracking`: 观察证据增加独立的内容语义，读侧不得由渠道推断内容。

## Impact

- 迁移：`065_delivery_observation_semantics.sql`（观察语义侧表）与后续 `066_delivery_acceptance_receipts.sql`（客户签收回执），均追加式。
- 应用层：`delivery_tracking`、`delivery_observation`、`store/delivery`、`delivery_api`、`deliverable_detail`。
- CLI：`bod tracking observe --content-kind`；新增 `bod tracking accept`（或等价客户端）只在实现客户签收时落地。
- 契约：`EvidenceStamp` / 观察请求 / 交付物详情新增字段；OpenAPI 与生成 DTO 同步。
- 前端：`screen33.ts` / `evidence.ts` 显示两列与签收区；`unclassified` 不映射成四类。
- 非目标：附件引用、委任/epoch、影响预览、保留期/副本/到期复核、观察器/移交（`resume-scope-and-delivery` 3.1）、外部 IdP。客户签收不改变 `artifact_acceptance`、不直接点亮覆盖 `Fixed`，除非 `judge_coverage` 的既有规则明确使用它。
- 依赖：无新增默认依赖；不引入 Tokio/Axum。