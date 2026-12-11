# 任务

- [x] 1.1 新增迁移 `067_material_attachments.sql`：附件元数据侧表与不可改写 trigger，登记到迁移检查。
- [x] 2.1 新增 `delivery_attachment` 类型与 `store/attachment`：材料、引用、幂等回执与审计同事务；同键异载荷冲突。
- [x] 2.2 新增 `POST /api/v1/delivery-attachments`：CAS 先落字节，再登记；无 CAS 返回 503 且零业务写入；走 `access_record`。
- [x] 2.3 `TargetDetail` 按目标返回附件元数据；无附件为空数组。
- [x] 2.4 CLI `bod tracking attach`：读文件、十六进制载荷、稳定拒绝文案。
- [x] 2.5 前端交付物详情显示附件元数据；不显示下载动作。
- [x] 3.1 用例：CAS 写入/摘要、幂等/冲突、跨目标独立、越权零写入、无 CAS 零写入、详情读回。
- [x] 3.2 OpenAPI 与生成 DTO 同步；组件数守卫更新。
- [x] 3.3 跑 fmt/clippy/测试/verify/reach/migration-check/openspec，更新账本并归档。
