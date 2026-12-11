## ADDED Requirements

### Requirement: 新旧修订标识差异

影响预览 SHALL 接受可选的旧工作包修订，并返回旧/新 `spec_revision` 与
`acceptance_revision` 标识及是否变化。差异说明 MUST 写明只比较修订标识、不比较内容。
当前或对比修订不存在时 MUST 返回不可比较的原因，MUST NOT 用当前值冒充旧值。

#### Scenario: 标识变化
- **WHEN** 当前修订与对比修订的 spec 标识不同
- **THEN** `revision_diff.spec_changed=true`，并显示旧/新标识

#### Scenario: 对比修订不存在
- **WHEN** 请求的 `compare_to` 不存在
- **THEN** 返回不可比较原因，差异字段为空，不编造旧标识
