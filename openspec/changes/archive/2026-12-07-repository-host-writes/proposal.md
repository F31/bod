## Why

`crates/bod/src/repository_commands.rs` 是 G-1g 最后一条业务写例外：它用 `SqliteStore::open` 打开可写业务库，直接执行仓库登记/撤销、合并队列、绑定转换与计划写入。这违反 ADR-0011「控制面是唯一业务写者」，也让后续事实源补齐可能继续沿 CLI 直写扩散。本 Change 只迁移**写路径**到宿主 API，不改合并/队列/授权的业务语义。

## What Changes

- **BREAKING**：`bod repository ...` 的写命令不再接受 `--db`、`--company`、`--as`；改用 `--descriptor` 定位宿主，公司由宿主会话/令牌决定。`--path` 仍由 CLI 传入，但仓库观察改由宿主采集，客户端不得自报观察结果。
- 迁移全部 17 个操作到宿主：
  - 仓库：`register`、`revoke`
  - 合并队列：`enqueue`、`claim`
  - 检查/绑定转换：`inspect`、`tree-check`、`host-check`、`record-verification`、`record-acceptance`、`redeem`、`update-ref`、`accept`、`consume`、`rebuild`、`retire-unbound`
  - 计划：`record-plan`、`enqueue-plan`
- 用一条 `POST /api/v1/repository-commands` 按 `operation` 分派（与 `file-channels` 同形）；宿主按操作校验必填字段。`inspect`/`tree-check`/`host-check` 也落不可变检查行，因此同样必须经宿主，不能留本地只读路径。
- `record-verification` 的 CAS 根由宿主提供，不再从 `--db` 父目录推导；CLI 不再接触 CAS 路径。
- 新增一条命令路由，声明 `auth`、`note`、`contract.status`；请求体是单对象，避免 `workbench-dto` 不支持的多类型联合。
- CLI 只做参数解析、文件读取、调用宿主与展示；业务判定、观察采集、CAS 写入与幂等仍留在宿主。
- 输出契约保持字段级兼容（`status` / `request_id` / `correlation_id` / `accepted` 等）；宿主拒绝码稳定，CLI 不预判。
- 迁移完成后删除 `xtask/src/cli_write_guard.rs` 的 `repository_commands.rs` 例外，G-1g 只剩 `smoke.rs`。

## Capabilities

### New Capabilities
<!-- 无 -->

### Modified Capabilities
- `host-singleton`: 新增「repository 命令也必须经宿主」的可测试要求；不再保留本地仓库命令直连。

## Impact

- CLI：`crates/bod/src/repository_commands.rs`（拆分写命令为宿主客户端；只读命令改只读打开）、`main.rs` 的参数/USAGE。
- 宿主：`crates/bod-app/src/delivery_api.rs`（路由与 handler）、`store/repository.rs` / `store/merge_queue.rs` / `store/merge_binding.rs`（如需只读方法）、`host_handshake`/`HostServer`（观察采集与 CAS 根）。
- 契约：`verification/openapi.json` 与 `apps/workbench/src/generated/api.ts` 重新生成；新增请求/响应组件。
- 测试：repository CLI 用例改宿主 e2e；宿主路由鉴权/幂等/拒绝码用例；CLI 无可写打开的 G-1g 用例。
- 依赖：不新增默认依赖；不引入 Tokio/Axum；不改 `authorization::access_record` 与合并队列语义。
- 非目标：前端入口、远程/移动端调用、仓库协议变更、Git 行为变更、把检查改成纯只读（它会落不可变检查行）。