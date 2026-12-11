# impact-preview Specification

## Purpose
定义只读影响预览的候选目标、未知项与项目成员访问边界；没有依赖边时不得声称范围完整，也不得把未知写成不受影响。
## Requirements
### Requirement: 影响预览只按已有事实给候选面

系统 SHALL 按工作包修订、同 issue 的其他修订与交付跟踪关联列出候选影响目标。
没有依赖边时 MUST 在未知项里明确写「范围可能不完整」，MUST NOT 把未知写成
「不受影响」。成本依据没有事实源时 MUST 输出 `unknown` 与原因。

#### Scenario: 工作包有交付关联
- **WHEN** 项目成员按一个存在且已关联跟踪项的工作包修订读取预览
- **THEN** 返回关联目标，并在未知项里写明没有依赖边、范围可能不完整

#### Scenario: 工作包修订不存在
- **WHEN** 请求的修订不存在或不属于该公司
- **THEN** 返回空候选面并说明无法判断影响，而不是返回「没有影响」

### Requirement: 影响预览按项目成员放行

预览 SHALL 只对项目成员返回内容。非成员 MUST 得到 404，与项目不存在同答；
预览 MUST NOT 写库、派发或触发外部调用。

#### Scenario: 非项目成员
- **WHEN** 非成员读取某项目的影响预览
- **THEN** 返回 404，响应中没有项目内容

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

### Requirement: 交办页展示影响预览与未知项

交办页 SHALL 允许按项目与工作包修订读取只读影响预览，并展示候选目标、状态、成本依据
与全部未知项。候选为空时 MUST 明确写「不等于没有影响」；没有新旧差异事实源时 MUST
明确写缺口，MUST NOT 伪造差异结论。预览失败 MUST NOT 触发任何写入。

#### Scenario: 有候选目标
- **WHEN** 用户读取到一份包含候选目标与未知项的预览
- **THEN** 页面逐条显示目标与状态，并原样显示未知项

#### Scenario: 候选为空
- **WHEN** 预览没有列出目标
- **THEN** 页面写「没有列出任何目标；这不等于没有影响」，并保留成本与差异缺口说明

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

