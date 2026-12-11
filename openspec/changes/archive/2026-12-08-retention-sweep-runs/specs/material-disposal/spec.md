## ADDED Requirements

### Requirement: 到期清理运行记录查询

系统 SHALL 提供本地运行记录查询，列出最近运行及其删除/跳过计数。坏行、缺少 64 位
计划摘要、或 `applied=true` 且 `skipped>0` MUST 记为异常。`--fail-on-anomaly` 时
有异常 MUST 非零退出；默认 MUST 只报告。查询 MUST NOT 连宿主、写库或改写记录。

#### Scenario: 执行时有跳过
- **WHEN** 最近一次 apply 记录 `skipped>0`
- **THEN** 查询把它列为异常，并在 `--fail-on-anomaly` 时非零退出

#### Scenario: 坏行
- **WHEN** JSONL 中有一行不是合法 JSON
- **THEN** 查询报告该行异常，不静默跳过
