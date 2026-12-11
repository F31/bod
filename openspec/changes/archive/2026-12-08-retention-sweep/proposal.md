## Why

到期复核只列出到期项，删除仍要人工逐项操作。需要一个可交给 cron 的入口，但删除本身
必须继续走既有门禁，不能因为「到期」就跳过引用与保留期检查。

## What Changes

- `bod retention sweep`：默认只打印计划；`--apply` 才逐项执行删除。
- 每项先读处置预览；有阻断就跳过并写明原因。
- 删除调用既有 `POST /api/v1/privacy/materials/{id}/disposals`，台账主键由材料与保留期派生，
  重跑不产生第二条台账。
- 到期副本与备份不能按材料删除，明确不处理；不新增后台定时器，调度交给操作系统。

## Capabilities

### Modified Capabilities
- `material-disposal`: 增加到期材料的确认删除入口。

## Impact

- 只改 CLI 与规格；无迁移、无新路由、无新依赖。
- 非目标：自动批准、后台常驻调度、删除外部副本/备份。
