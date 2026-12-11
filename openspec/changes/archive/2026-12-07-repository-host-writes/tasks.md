## 1. 基线与路由

- [x] 1.1 盘点 17 个 repository 操作，确认全部落库（含检查行），列出请求字段、稳定拒绝码与现有输出
- [x] 1.2 登记单条 `POST /api/v1/repository-commands`，声明 `auth`、`note`、`contract.status=served`
- [x] 1.3 定义请求对象与 `claims` / `plan` / `checks` 子类型；避免多类型联合，保证 `workbench-dto` 可生成

## 2. 宿主装配

- [x] 2.1 给 `HostServer`/`serve` 装配宿主拥有的 CAS 根，启动时校验可打开；缺失时 `record-verification` 返回稳定 503
- [x] 2.2 宿主在写事务前采集 `RepositoryObservation::capture(path)`；路径不存在或不是 git 仓库返回稳定码且零写入

## 3. 宿主执行

- [x] 3.1 宿主执行 register / revoke：复用 `RepositoryCommand`，主体来自宿主，公司不由请求体决定
- [x] 3.2 宿主执行 enqueue / claim：保留 `expected_version`、`target_head` 与 claim 租约语义
- [x] 3.3 宿主执行 inspect / tree-check / host-check：检查行由宿主写，CLI 不再直连
- [x] 3.4 宿主执行 record-verification / record-acceptance / redeem / update-ref / accept / consume
- [x] 3.5 宿主执行 rebuild / retire-unbound / record-plan / enqueue-plan：校验字段与计划绑定
- [x] 3.6 统一幂等、`expected_version` 与错误映射；不新增第二套去重，不把 401/403 混成一个码

## 4. CLI 迁移

- [x] 4.1 所有 repository 命令改宿主客户端：新增 `--descriptor`，拒绝 `--db`、`--company`、`--as`
- [x] 4.2 `--path` 只交给宿主采集；CLI 不再计算 CAS 根或自报观察
- [x] 4.3 `--json` 的 `output` 与文本摘要保持旧字段；宿主拒绝码原样打印
- [x] 4.4 USAGE 与迁移示例更新；删除本地 store/observation/CAS/结果函数

## 5. 契约与生成物

- [x] 5.1 重新生成 `verification/openapi.json`，`xtask workbench-dto` 生成 `apps/workbench/src/generated/api.ts`
- [x] 5.2 `[G-1c]` / `[G-1d]` 漂移检查与组件计数同步

## 6. 测试与守卫

- [x] 6.1 宿主命令端点鉴权、项目范围、未知 operation、必填字段、`expected_version` 冲突与幂等重放用例
- [x] 6.2 repository CLI e2e 全部经宿主（register/revoke/enqueue/claim/检查/record/accept/plan），输出字段与旧路径一致
- [x] 6.3 无宿主拒绝用例；CLI 无可写打开；删除 `cli_write_guard.rs` 的 `repository_commands.rs` 例外

## 7. 出口

- [x] 7.1 跑全量 Rust/前端测试、clippy、`verify --stage P0`、`reach --check`、`migration-check`、`openspec validate --strict`
- [x] 7.2 记录 BREAKING 参数迁移、回滚步骤与未覆盖项
- [x] 7.3 归档并同步 `host-singleton` 规格