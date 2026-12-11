## Why

影响预览已有候选面，但只按工作包关联，不能表达「A 依赖 B」并沿边扩散。PM02 需要显式
依赖边作为可查事实，否则只有候选列表和一句「可能不完整」。

## What Changes

- 迁移 069 `impact_dependency_edges`：显式边，方向固定 `from` 依赖 `to`；追加式，
  同一 `(company, project, from, to, kind)` 幂等。
- `POST /api/v1/impact-edges` 与 `bod impact edge`：项目成员才能登记；只登记显式边，
  推测边仍不落库。
- 预览改为：有边时调用 `impact_revalidation::assess` 反向扩散，输出 `changed` /
  `certain` / `possible` 与到达依据；受影响修订没有目标关联时进未知项。
- 无边时保持原候选面，并继续明确写「范围可能不完整」。

## Capabilities

### Modified Capabilities
- `impact-preview`: 增加显式依赖边登记与按边扩散。

## Impact

- 迁移：`069_impact_dependency_edges.sql`，追加式表。
- 应用层：`impact_edges`、`store/impact_edge`、`store/impact`、`delivery_api`。
- CLI：`bod impact edge`；`bod impact preview` 增加状态输出。
- 非目标：推测边落库、新旧修订差异、成本估算、交办页 UI 接线。
