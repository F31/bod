## Why

调度器需要回答「上次跑到哪里、删了几项、跳了几项」。现在只有屏幕输出，cron 日志会被
轮转或丢失；计划摘要也没有落到运行记录里。

## What Changes

- `bod retention sweep --record <path>`：每次 dry-run / apply 追加一行 JSONL，
  包含时间、计划摘要、是否执行、删除/跳过计数与逐项结果。
- 写记录失败不改写已经发生的删除；在输出里明确警告。
- 记录只是本地运行日志，不是业务台账；业务删除仍记账本与审计。

## Capabilities

### Modified Capabilities
- `material-disposal`: 增加到期清理运行记录。

## Impact

- 只改 CLI 与规格；无迁移、无新路由、无新依赖。
- 非目标：常驻调度器、自动重试、远端日志聚合。
