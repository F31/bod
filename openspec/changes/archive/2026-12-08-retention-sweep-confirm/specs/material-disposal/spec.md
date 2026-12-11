## ADDED Requirements

### Requirement: 到期清理需确认计划摘要

到期清理 SHALL 在 dry-run 输出计划摘要。`--apply` MUST 携带与当前计划一致的摘要；
缺少摘要、摘要不匹配或计划在确认后变化时 MUST 拒绝删除，MUST NOT 部分执行。
摘要 MUST 只覆盖材料删除计划，副本与备份不在范围内。

#### Scenario: 摘要缺失
- **WHEN** 操作者只给 `--apply` 不给 `--confirm`
- **THEN** 拒绝并提示先取计划摘要，材料状态不变

#### Scenario: 计划已变化
- **WHEN** dry-run 后到期集合变化，再用旧摘要 apply
- **THEN** 摘要不匹配并拒绝删除
