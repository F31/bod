## ADDED Requirements

### Requirement: 委任与 authority_epoch 绑定

持续观察委任 SHALL 记录登记时项目作用域的 `authority_epoch`。写观察前 MUST 复核
当前 epoch；当前值大于登记值时 MUST 拒绝新增观察，且不写观察、不建委任关联、
不消耗预算。无管理头指针时 epoch 记为 0；后来出现更高 epoch 时旧委任同样失效。
历史观察 SHALL 保留，不得因 epoch 变化删除或改写。

#### Scenario: 管理换代后旧委任不能继续写观察
- **WHEN** 委任登记时的 epoch 为 1，项目作用域头推进到 2 后再写观察
- **THEN** 拒绝并返回 `DELEGATION_AUTHORITY_EPOCH_CHANGED`，观察与关联均为零行

#### Scenario: 同一 epoch 仍可观察
- **WHEN** 作用域头没有推进，委任仍在有效期且未耗尽
- **THEN** 观察按原规则写入并计入委任预算
