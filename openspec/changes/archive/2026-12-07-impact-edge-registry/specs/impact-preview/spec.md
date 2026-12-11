## ADDED Requirements

### Requirement: 显式依赖边登记

系统 SHALL 允许项目成员登记显式依赖边，方向固定为 `from` 依赖 `to`。同一
`(company, project, from, to, kind)` 重复登记 MUST 返回原边且不新增记录；边 MUST
是追加式事实，不得原地改写或删除。推测边 MUST NOT 通过此入口落库。

#### Scenario: 登记与重放
- **WHEN** 项目成员登记一条显式边后再次提交同一条边
- **THEN** 第二次返回 `replayed=true`，边表仍只有一行

#### Scenario: 非成员登记
- **WHEN** 非项目成员提交依赖边
- **THEN** 拒绝且边表零写入

### Requirement: 预览按显式边扩散

预览 SHALL 在有显式边时按反向依赖扩散，区分 `changed`、`certain`、`possible` 与未知。
受影响修订没有交付目标关联时必须写入未知项，MUST NOT 得出「没有影响」的结论。

#### Scenario: 依赖方受影响
- **WHEN** `from` 依赖 `to`，且 `from` 关联了交付目标，预览变化 `to`
- **THEN** 该目标以 `certain` 出现并带到达边依据

#### Scenario: 受影响修订没有目标
- **WHEN** 扩散到的修订没有关联任何可见目标
- **THEN** 预览返回未知项说明该修订无法落到目标，而不是省略
