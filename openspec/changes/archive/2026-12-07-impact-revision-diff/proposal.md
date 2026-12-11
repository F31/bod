## Why

影响预览已有候选目标与依赖边，但没有新旧修订差异。工作包修订的 `spec_revision` /
`acceptance_revision` 是已落库的事实，可以先回答「两个修订的标识是否变了」，
并明确不冒充内容差异。

## What Changes

- 预览接受可选 `compare_to`；返回 `revision_diff`：旧/新 spec 与 acceptance 修订标识、
  是否变化、以及「只比较修订标识，不比较内容」的说明。
- CLI `bod impact preview --compare-to` 与交办页「对比旧修订」输入。
- 对比修订不存在时返回差异不可用，不猜内容。

## Capabilities

### Modified Capabilities
- `impact-preview`: 增加新旧修订标识差异。

## Impact

- 无迁移；只扩只读 DTO、CLI、前端纯逻辑与组件。
- 非目标：内容级 diff、成本估算、推测边。
