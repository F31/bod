## Why

持续观察委任已经按到期、预算、撤权与观测中断判当前状态，但没有绑定管理权限的
`authority_epoch`。管理作用域换代后，旧委任仍可能继续写入观察——「谁允许看」在换人后
没有失效。本 Change 只补委任与 epoch 的绑定；管理任命的产品入口、移动提交的 epoch
校验仍是非目标。

## What Changes

- 迁移 068 `observation_delegation_authority`：每份委任记录登记时的项目作用域与
  `authority_epoch`；追加式，UPDATE/DELETE 由 trigger 拒绝。
- 登记委任时读取 `management_scope_heads` 的 `project:<project>` 当前 epoch（无头指针记 0）。
- 写观察前复核当前 epoch；大于委任登记时的 epoch 即拒绝，不新增观察、不消耗预算。
- 无管理头指针时保持原行为：epoch 0，不因「还没有管理任命」误伤一次性补证。

## Capabilities

### New Capabilities
无。

### Modified Capabilities
- `delivery-tracking`: 新增「委任与 authority_epoch 绑定」要求。

## Impact

- 迁移：`068_observation_delegation_authority.sql`。
- 应用层：`delivery_delegation`、`store/delivery`。
- 契约：无新增 HTTP 路由；错误码 `DELEGATION_AUTHORITY_EPOCH_CHANGED`。
- 非目标：管理任命的 served 入口、移动决策提交的 epoch 字段、跨主体转交。
