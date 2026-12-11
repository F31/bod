## Why

`retention sweep --apply` 已走门禁，但 cron 调用仍可能把“当前到期集合”当成批准瞬间：
两次运行之间新增的到期材料会自动进入删除。先给出计划摘要，再要求确认摘要匹配。

## What Changes

- dry-run 输出 `plan_digest`（材料/项目/保留期的稳定摘要）。
- `--apply` 必须带 `--confirm <plan_digest>`；缺失、错值或计划已变化一律拒绝删除。
- 摘要只覆盖材料删除计划；副本/备份不在删除范围。
- 不新增后台调度器。

## Capabilities

### Modified Capabilities
- `material-disposal`: 增加确认摘要门禁。

## Impact

- 只改 CLI 与规格；无迁移、无新路由、无新依赖。
