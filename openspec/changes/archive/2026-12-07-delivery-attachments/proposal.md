## Why

`v16-slice1-alignment` 把「附件引用登记」列为无事实源：宿主只有草稿里的字符串
`references`，没有「字节已上传 → 登记引用」的链路。材料处置表能记录引用与读权，
但没有附件文件名、类型、大小或内容摘要，也无法把一次上传的字节固定下来。
本 Change 只补附件事实源；场景包元数据、附件下载端点和保留期仍是非目标。

## What Changes

- 新增迁移 `067_material_attachments.sql`：附件元数据侧表，按材料一对一；内容摘要、
  文件名、类型、字节数与上传时间只写一次，UPDATE/DELETE 由 trigger 拒绝。
- 新增 `POST /api/v1/delivery-attachments`：宿主先把字节写入 CAS，再在同一事务里
  登记材料、目标引用、幂等回执与审计；CAS 未装配或不可用时不写任何业务行。
- 附件材料复用 `materials` / `material_references`，与材料处置共用读权；不另建
  第二套读权判定，也不把附件写成覆盖或内部接受证据。
- `TargetDetail` 按目标列出附件元数据；没有附件就是空数组，不用观察或外发替代。
- CLI 新增 `bod tracking attach`：读本地文件、计算十六进制载荷、交给宿主登记；
  重试同键不重复写，同键异内容拒绝。
- 前端交付物详情显示附件元数据；不提供下载按钮（本仓没有附件下载端点）。

## Capabilities

### New Capabilities
- `delivery-attachments`: 附件字节入 CAS、元数据与目标引用登记、幂等、读取与边界。

### Modified Capabilities
- 无。`delivery-tracking` 的覆盖判定与证据语义不变。

## Impact

- 迁移：`067_material_attachments.sql`，追加式侧表。
- 应用层：`delivery_attachment`、`store/attachment`、`delivery_api`、`deliverable_detail`。
- CLI：`bod tracking attach`；不新增写库路径。
- 契约：新增附件请求/响应与详情字段；OpenAPI 与生成 DTO 同步。
- 非目标：场景包标识/版本/适用范围、附件下载、预览/缩略图、保留期/副本/到期复核、
  外部对象存储、真实浏览器上传控件。
- 依赖：无新增默认依赖；不引入 Tokio/Axum；载荷用十六进制，不手写 JSON 转义。
