## Why

交办前的 PM02 影响预览目前没有宿主事实源；前端只能凭表单猜。已有事实里，
「工作包修订 → 交付跟踪项 → 目标」这条关联是真实存在的，可以先给出**候选影响面**，
并明确写出「没有依赖边，范围可能不完整」。本 Change 只做这条只读投影。

## What Changes

- 新增只读 `GET /api/v1/workbench/impact-previews`：按项目与工作包修订列出关联的
  交付目标，并分列候选影响面、待复核目标、成本依据与未知项。
- 归属按项目成员判定；非成员返回 404，不暴露项目是否存在。
- 没有依赖边时 MUST 写「范围可能不完整」，不得把未知说成「不受影响」。
- 成本依据固定 `unknown`，本切片没有按改动的成本事实源。
- CLI `bod impact preview` 只连宿主读取，不打开可写库。

## Capabilities

### New Capabilities
- `impact-preview`: 只读候选影响面、未知项与访问边界。

### Modified Capabilities
无。

## Impact

- 无迁移；只新增读模型、路由、CLI 与 DTO。
- 非目标：依赖边登记、按边扩散、新旧修订差异、成本估算、交办页 UI 接线。
- 依赖：无新增依赖；不引入 Tokio/Axum。
