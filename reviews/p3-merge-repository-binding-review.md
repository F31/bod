# P3 队列与仓库登记绑定复核（2026-11-28）

## 本轮实现

新增迁移 043 及 `store::merge_binding`。新请求在同一 BEGIN IMMEDIATE 事务中写队列、共享声明、仓库绑定和审计；绑定通过外键指向迁移 042 的不可变登记，固定 company/project/repository、提交主体及请求原内容。没有新增依赖、crate 或服务。

`enqueue_registered_merge` 和 `claim_registered_merge` 复用 `authorization::access_record(Dispatch)`，每次读取当前授权事实、登记撤销与目录观察。认领还复核原提交者的当前授权；提交者撤权不能被另一个仍有权限的认领者绕过。入队重放不能改变原主体、候选或共享声明。绑定/审计故障整事务回滚，正常拒绝只留脱敏审计，不推进状态或追加目标观察。

新入口拒绝历史无绑定队列的补绑与认领；原存储认领接口拒绝已绑定请求，避免调用者绕过新入口。历史队首及声明仍保守占位，不能自动跳过，后续需显式治理。原底层无绑定队列接口继续作为模型/存取基础保留，不是生产执行入口。

## 发现并修复的真实缺陷

原迁移 042 的 UPDATE/DELETE trigger 不能完整阻止 SQLite `INSERT OR REPLACE`：REPLACE 不执行 UPDATE，隐式 DELETE 也不保证触发既有删除 trigger。迁移 043 在 INSERT 前阻止覆盖登记与撤销，并同时保护新绑定、已绑定队列及共享声明。历史迁移保持原校验和。

## 验证

7 个 `store::merge_binding::tests` 用例已在 Linux 定向运行通过：

- 重启、重放、内容冲突、提交主体不可替换及原始认领入口拒绝。
- 历史无绑定请求保持原状，不自动背书。
- 提交者/认领者撤权、登记撤销均阻止推进。
- 跨范围、未知登记和同路径目录替换拒绝。
- 绑定写入失败与审计失败全部回滚。
- UPDATE/DELETE/REPLACE 无法改变绑定、队列原内容和共享声明，冲突请求不留半条记录。
- 两个数据库连接竞争同一版本，只有一个认领成功，双方结果均有审计。

目录使用真实 Git 仓库和文件系统；提交 ID 为固定夹具，本轮不验证实际提交组合。不能把这些用例当成合并树或真实 Git 更新证据。

Windows 全工作区 Clippy `-D warnings` 通过（`target/p3-binding-clippy.log`）；OpenSpec 严格校验 25 passed / 0 failed。格式和 diff 检查通过。

当前 Linux 构建的 xtask：migration-check 为 42 脚本 / 93 表，无破坏性 DDL；G-1 / G-50 通过，N/M/K 91/92/68，planned 24，缺引用和结构问题均 0。reach 检查新增不可达 0、退化 0；106 模块中可达 88、仅测试 7、孤岛 11（10.4% 模块 / 9.0% 行数）。静态引用可达不代表真实用户入口已接通。日志 `target/p3-binding-gates.log`。

**Windows 首轮运行验证受阻（后续补验见下文）**：首次在旧构建目录链接时 LNK1104，测试未执行；新构建目录以单编译进程、无调试信息构建时，serde rmeta 无法 mmap（E0786）。读取系统资源时，可用物理内存约 1 GiB、可用虚拟内存不足 1 GiB。进一步使用单代码生成单元的紧凑构建，连 proc-macro2 编译也因 `memory allocation of 1048576 bytes failed` 退出。日志分别为 `target/p3-binding-windows-build.log`、`target/p3-binding-compact-build.log`。这些失败不记作通过，原始失败日志保留。

Linux 全工作区 `cargo test --workspace --offline -j1` 已通过，退出码 0（bod-app：1472 passed / 0 failed / 2 ignored）。先构建当前宿主并使用绝对 `CARGO_TARGET_DIR`、`BOD_BIN`，两个桌面 detach 真实进程用例也通过；日志 `target/linux-p3-binding-full.log`。WSL 证据不替代真实 Linux 服务器或双机验收。

Windows 补验（2026-11-28）：可用虚拟内存恢复到约 27 GiB 后，同一业务代码先执行宿主/xtask 构建，再执行 `cargo test --workspace --no-fail-fast --offline -j1 -- --test-threads=4`，全工作区通过、退出码 0（bod-app：1470 passed / 0 failed / 2 ignored）。7 项绑定测试与两个桌面 detach 真实进程用例均通过。使用独立 target、禁用调试信息和增量编译；未删减测试或放宽断言。日志 `target/p3-binding-windows-recovery-build.log`、`target/p3-binding-windows-recovery-full.log`。Windows 当前 xtask 的 migration-check、G-1/G-50 与 reach 基线检查也通过（`target/p3-binding-windows-recovery-gates.log`）。

cross --worktree 返回 1 所要求的两平台全量验证已补齐：Windows 与 WSL Linux 均通过。本次只闭环基础代码的验证缺口，不提升 P3 产品支持等级。

## 未闭环与下一步

本轮只有供已认证宿主使用的命令方法，尚无认证路由或 CLI 接线；内部拒绝码不能未经对象可见性处理直接作为网络接口返回。认领仅将队列转入 verifying，不生成验证凭据、Git 更新授权或接受结论。

1. 明确可信宿主认证入口与原请求授权来源，建立生产消费边界和历史无绑定队列治理。
2. 在实际 Git 操作生效点保护目录身份、符号引用与当前授权；事务外观察不消除目录替换、删除后文件号复用、备份恢复或宿主迁移风险。
3. 基于真实最新目标构造合并树，取得可信命令执行证据，用 expected-old 更新 ref；未知结果与崩溃按持久记录对账。
4. 独立接受和多 Agent 冲突场景验收后复核 P3 6.3 / 6.4；实际归档协调仍归 6.2。

P3 6.3 与 G-7 保持未完成 / planned，无新增 Supported 承诺。

## 下一切片的入口约束核对

ADR-0009 已接受选项 B：业务写入走 CLI，HTTP 只读。因此后续先接 P3 CLI，而不是为队列开放 HTTP 写路由。主体复用 `crates/bod/src/main.rs::cli_principal` 与现行本机账户来源；禁止新增自报执行主体的 `--as` 参数，不默认创建成员或授予 ManageScope/Dispatch。此来源仅适用于既有本机 OS 账户信任边界，不代表多用户身份认证，也不能将本机会话 Bearer 当作项目授权。

入口实现顺序：先接登记/撤销，再接入队/认领；目录观察在事务外取得，当前授权与撤销在既有命令方法事务内重读。真实 CLI 验收应覆盖未登记/缺授权、撤权后认领、重复请求、原内容冲突、旧队列拒绝补绑及跨项目对象不可见。结果须区分排队/认领与验证/接受，不增加暗含 Git ref 更新的动作。

实际 Git 生效点保护另作后续切片：须定义目录替换及符号引用保护、真实目标读取、受控执行与持久意图、expected-old 更新和未知结果对账。入口接通本身不能替代这些条件。以上为待实施任务，没有新增 CLI 或 HTTP 支持承诺。
