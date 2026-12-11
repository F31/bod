## Why

运行记录是本地 JSONL，长期追加会无限增长。需要安全的轮转：保留最近 N 行，旧行归档，
且不覆盖已有归档。

## What Changes

- `bod retention rotate --record <path> --keep N`：超过 N 行时把旧行写入 `<path>.1`，
  新文件保留最近 N 行。
- 已有 `.1` 时拒绝覆盖；写临时文件后改名，避免半截记录。
- 不连宿主、不写库。

## Capabilities

### Modified Capabilities
- `material-disposal`: 增加运行记录轮转。

## Impact

- 只改 CLI 与规格；无迁移、无新路由、无新依赖。
- 非目标：压缩、远端归档、自动清理旧归档。
