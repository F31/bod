# host-singleton Specification

## Purpose
定义同一业务库单写宿主的锁、epoch、接管与崩溃恢复，以及客户端写入口必须经宿主、只读查询不得写库的边界。
## Requirements
### Requirement: 同一业务库同时只有一个写宿主

系统 SHALL 在打开 Company 库的可写连接之前取得该库的独占写锁。第二个针对同一库的写宿主
MUST 在产生任何业务写入之前失败，并返回稳定拒绝码。两个写进程 MUST NOT 同时持有可写连接。

#### Scenario: 第二次启动写宿主
- **WHEN** 一个写宿主已对某业务库持锁，第二个进程以可写方式打开同一库
- **THEN** 第二进程失败，拒绝码稳定，该库没有来自第二进程的写入

#### Scenario: 写宿主与显式只读副本并存
- **WHEN** 写宿主已持锁，另一进程以显式只读方式打开同一库
- **THEN** 只读进程可查询，写锁与 epoch 不变，只读进程的写入在存储层被拒

### Requirement: 写锁与 running epoch 一同取得

取得写锁时系统 SHALL 把 running epoch 与实例标识持久登记到该业务库。epoch SHALL 从 1 起单调递增。
系统 MUST NOT 把 epoch 回退到更小的值。锁的持有者身份 MUST 可与 epoch 对照，以便区分当前写者与已退出的写者。

#### Scenario: 首次取得写锁
- **WHEN** 业务库尚无写者记录，进程成功成为写宿主
- **THEN** 锁文件存在，库内 epoch 为 1，实例标识与锁文件一致

#### Scenario: 禁止 epoch 回退
- **WHEN** 任何写入试图把已登记 epoch 改为更小的值
- **THEN** 该写入被拒绝，原 epoch 与实例标识保持不变

### Requirement: 僵死写宿主可被接管

写锁持有进程已经退出时，新进程 SHALL 允许接管：取得写锁并把 epoch 加一。
持有锁的进程仍在运行时，接管 MUST 失败且 MUST NOT 改变 epoch。
判定进程存活时 MUST 同时核对应的进程标识与启动时间，避免把复用后的 PID 当成原写者。

#### Scenario: 写宿主退出后接管
- **WHEN** 写宿主进程已结束，锁文件仍在，新进程对同一库启动写宿主
- **THEN** 新进程取得写锁，epoch 严格大于接管前的值，业务库可继续写入

#### Scenario: 活进程持锁时拒绝接管
- **WHEN** 写宿主进程仍在运行，另一进程尝试接管同一库
- **THEN** 接管失败，epoch 不变，原写者的后续写入仍然成功

### Requirement: 崩溃后的未提交写入不留下半截业务行

写宿主在事务提交前退出时，系统 SHALL 在下次打开时按既有 WAL 恢复。
未提交的业务行 MUST NOT 出现在恢复后的库中。调用方使用同一幂等键重放时，
MUST 得到首次成功提交的结果，或可以重新执行尚未提交的命令。

#### Scenario: 事务中途崩溃后重放
- **WHEN** 导入命令在事务提交前宿主进程退出，调用方用同一幂等键再次提交
- **THEN** 库中没有半截跟踪项；重放结果是首次提交的完整结果，或作为首次执行完成

### Requirement: 无写宿主时拒绝业务写入

客户端在本机没有可联系的写宿主时，业务写入 SHALL 失败并返回稳定拒绝码，
MUST NOT 回退为直接打开业务库的可写连接。只读查询 MAY 以只读方式打开既有库；
缺库时 MUST 报错且 MUST NOT 创建库文件。

#### Scenario: 写命令找不到宿主
- **WHEN** 描述文件缺失或写宿主不可达，客户端发出导入或发送
- **THEN** 命令失败，拒绝码稳定，业务库没有新的可写连接，也没有新行

#### Scenario: 只读查询缺库
- **WHEN** 只读查询指向不存在的库文件
- **THEN** 命令报错，该路径上不出现新建的库文件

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

