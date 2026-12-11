## Why

材料处置预览一直把「已导出副本」写成不明：仓内没有副本登记表，0 条登记无法证明没有副本。
本 Change 补一张追加式副本登记事实源，让预览至少能说「有几份、去了哪儿、保留到何时」。

## What Changes

- 迁移 070 `material_exported_copies`：材料、去向、客户、导出时间、可选保留期；
  同一身份重复登记幂等，UPDATE/DELETE 由 trigger 拒绝。
- `POST /api/v1/privacy/materials/{id}/exported-copies`：内部项目成员登记；
  不声称删除外部副本。
- 材料处置预览：没有登记仍写不明；有登记且都有保留期写 `PendingWindow`，
  否则写 `Uncontrolled` 并给数量。

## Capabilities

### Modified Capabilities
- `material-disposal`: 增加已导出副本登记与预览结论。

## Impact

- 迁移：`070_material_exported_copies.sql`。
- 应用层：`material_disposal`、`store/material_disposal`、`material_disposal_api`。
- 非目标：备份保留期登记、到期自动复核、实际删除外部副本。
