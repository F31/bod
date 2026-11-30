# 切片 1 零 Agent 工作台

配套阅读：产品规范 v1.5.3、技术架构 v1.5.3、《bod 客户端设计》切片 1 · v0.3。

前置 ADR（2026-11-29 `accepted`）：

- `adr/0011-host-unique-writer.md` — 控制面唯一写者（0009 → `superseded by 0011`）
- `adr/0012-vue-workbench.md` — Vue 3 工作台（0002 → `superseded by 0012`）
- `adr/0013-slice1-synchronous-transport.md` — 切片 1 仍用同步 HTTP（0001 撤销条件已改写）

下一刀：任务 0.2（`config.yaml` / `AGENTS.md`）→ 0.3 spec delta 对照勾选 → 按 `tasks.md` 1.x 实现。写路由与 Vue 仍等 0.2 把 AGENTS 约束改完再动。

- `proposal.md` — 范围、非目标、出口
- `design.md` — D1–D10（锁与 epoch、写路由、列表、Vue、CLI）
- `tasks.md` — 0 治理 → 7 出口；1.1 前不得改代码路径
- `specs/host-singleton/spec.md` — ADDED
- `specs/workbench-client/spec.md` — ADDED
- `specs/delivery-tracking/spec.md` — MODIFIED 只读副本 + ADDED 写宿主/成员资格
- `specs/delivery-draft/spec.md` — ADDED HTTP 同源、宿主内外调、更正隔离
