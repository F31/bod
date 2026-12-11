## ADDED Requirements

### Requirement: repository 命令也必须经宿主

所有 repository 命令——仓库登记/撤销、合并队列、检查、绑定转换与计划写入——MUST 通过宿主 API 执行；
CLI MUST NOT 打开可写业务库，也不得用 `--db`、`--company` 或 `--as` 绕过宿主。
`inspect` / `tree-check` / `host-check` 会落不可变检查行，因此同样 MUST 经宿主，不得在 CLI 本地直连。
宿主 MUST 采集仓库观察并拥有验证报告 CAS，不得接受客户端自报的观察或 CAS 路径。

#### Scenario: 无宿主时仓库命令被拒
- **WHEN** 描述文件缺失或宿主不可达，客户端执行 `bod repository` 的任一操作
- **THEN** 命令返回稳定拒绝码，业务库没有新的可写连接，也没有新行

#### Scenario: 有宿主时仓库写入归属宿主主体
- **WHEN** 客户端带描述文件执行仓库登记、合并入队、检查或接受转换
- **THEN** 宿主在写事务中完成观察采集与写入，审计 actor 为宿主解析出的当前主体，
  CLI 侧没有打开可写业务库

#### Scenario: 检查命令也不留本地可写路径
- **WHEN** 客户端执行 `inspect`、`tree-check` 或 `host-check`
- **THEN** 检查行由宿主写入，CLI 不打开可写业务库，也不自报检查结果

#### Scenario: G-1g 例外删除
- **WHEN** 迁移完成并运行 `xtask verify --stage P0`
- **THEN** `repository_commands.rs` 没有可写打开，G-1g 例外只剩 `smoke.rs`；
  新增回退直写会被守卫拒绝