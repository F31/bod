## Why

到期复核已能列出材料与已导出副本，但备份没有保留期事实源，只能写未知。备份是公司级事实，
需要公司范围管理者登记保留期，才能让复核与材料预览给出可追溯的到期项。

## What Changes

- 迁移 071 `backup_retention`：每份备份一条保留期；只写一次，同值重放，不同值拒绝改期。
- `POST /api/v1/privacy/backups/{id}/retention`：公司范围 `ManageScope` 才能登记。
- 材料处置预览读取备份保留期；到期复核新增 `due_backups`。
- 没有登记保留期的已核验备份进未知项，不写成「没有备份」。

## Capabilities

### Modified Capabilities
- `material-disposal`: 增加备份保留期登记与预览结论。
- `retention-review`: 复核清单增加到期备份。

## Impact

- 迁移：`071_backup_retention.sql`。
- 应用层：`material_disposal`、`store/material_disposal`、`store/retention`、`material_disposal_api`。
- 非目标：改期流程、自动删除、定时调度器。
