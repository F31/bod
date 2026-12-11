## Why

运行记录已能追加，但没有读取入口；cron 只能把日志倒进文件，没人回答「上次有没有跳过、
有没有坏行」。需要一个只读查询与异常退出码。

## What Changes

- `bod retention runs --record <path>`：读取本地 JSONL，列出最近运行。
- 异常：坏行、缺 64 位计划摘要、`applied=true` 但 `skipped>0`。
- `--fail-on-anomaly` 让 cron 在异常时非零退出；默认只报告。
- 不连宿主、不写库、不改运行记录。

## Capabilities

### Modified Capabilities
- `material-disposal`: 增加运行记录查询与异常告警。

## Impact

- 只改 CLI 与规格；无迁移、无新路由、无新依赖。
- 非目标：远端日志、自动重试、告警渠道集成。
