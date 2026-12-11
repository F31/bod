## ADDED Requirements

### Requirement: 到期材料确认删除

系统 SHALL 提供到期材料删除入口。默认 MUST 只打印计划；只有显式 `--apply` 才执行删除。
每项 MUST 先读处置预览，存在阻断时 MUST 跳过并说明原因。删除 MUST 继续走既有
`delete-material` 门禁；台账主键 MUST 稳定，重复运行 MUST NOT 追加第二条台账。
到期副本与备份 MUST 明确列为未处理。

#### Scenario: 默认只打印
- **WHEN** 操作者不加 `--apply` 运行到期清理
- **THEN** 列出计划删除的材料，材料状态不变

#### Scenario: 有阻断时跳过
- **WHEN** 到期材料仍有生效引用
- **THEN** 该材料被跳过并写明阻断原因，其他无阻断项照常处理
