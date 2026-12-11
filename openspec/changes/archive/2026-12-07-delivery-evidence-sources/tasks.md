## 1. 观察内容语义

- [x] 1.1 迁移 `065_delivery_observation_semantics.sql`：观察语义侧表（一对一、追加式）；无 `ALTER TABLE`
- [x] 1.2 `ContentKind` 四值解析/序列化；`RecordObservationCommand` 增加可选 `content_kind`，缺省 unclassified；进载荷指纹
- [x] 1.3 写观察时写侧表；`ObservationRow`/`EvidenceStamp` 带 `content_kind`；读侧 LEFT JOIN，绝不从 source_kind 推断
- [x] 1.4 CLI `bod tracking observe --content-kind` 与宿主请求 DTO/OpenAPI 同步；受限证据不投影内容
- [x] 1.5 用例：connector + execution-report 并列、缺省 unclassified、未知值拒绝、客户视图不显示内容语义

## 2. 客户签收回执

- [x] 2.1 `delivery_acceptance_receipts` 表与追加式 trigger；幂等键 `(company_id, idempotency_key)`
- [x] 2.2 命令/存储/路由：绑定 tracking、target、artifact_revision、digest、signer、accepted_at；不写内部接受
- [x] 2.3 同键异载荷冲突、目标不存在、撤权后拒绝三条稳定码用例
- [x] 2.4 交付物详情按目标列出回执；缺失显示无签收，不用其他证据补齐

## 3. 前端

- [x] 3.1 `screen33.ts` / `evidence.ts` 显示「渠道 / 内容」两列；unclassified 显示未分类
- [x] 3.2 签收区显示签署人、时间、修订与摘要；缺回执明确写没有
- [x] 3.3 组件测试实际读取新字段，DTO 存在不算读数

## 4. 出口

- [x] 4.1 跑 Rust/前端测试、clippy、`verify --stage P0`、`reach --check`、`migration-check`、`openspec validate --strict`
- [x] 4.2 记录未实现项：附件、委任/epoch、影响预览、保留期/副本/到期；签收不升 Supported
- [x] 4.3 归档并同步 `delivery-tracking` / `customer-acceptance` 规格
