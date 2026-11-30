# P3 仓库登记基础复核（2026-11-28）

## 本轮落点

- `repository_identity` 从真实 Git 公共目录和打开目录句柄取得本机身份；公共目录诊断已调用此实现。Windows 卷号/文件号、Unix dev/ino，保留句柄至观察释放。worktree 共用公共目录，clone 独立；同路径替换目录不能沿用原观察身份。
- 迁移 042 追加登记、撤销两表及不可变 trigger。原绑定不改写，撤销不回退，不自动回填既有队列；相同物理身份在同库中不能分配另一个 ID。
- `SqliteStore::register_repository` / `revoke_repository` 在同一写事务中重读当前授权，复用 `authorization::access_record(ManageScope)`，检查项目可见性和授予范围；当前授权失效时重放也拒绝。变更与审计同时提交，审计失败全部回滚；正常业务拒绝仍留拒绝审计。
- 审计使用独立登记/撤销动作词，保留范围、主体、结果、关联 ID 及仓库 ID 摘要，不抄录本地路径或调用方自由理由。
- `check_repository_observation` 仅供已授权宿主读当前身份匹配结果；未登记、撤销、范围错误和身份不一致各自可辨。Matched 不产生派发、验证或接受凭据。

## 验证与证据

定向测试位于 `store::repository::tests`，6 项覆盖真实 Git worktree/clone/目录替换、持久库重开、登记/撤销重放、跨项目/公司拒绝、授权撤销后复核、不可变 trigger、双连接竞争同一物理身份、审计失败回滚。6 项已在 Windows 和 WSL Linux 运行通过。

OpenSpec 1.15.0：`validate --all --strict`，25 passed / 0 failed。

首次同时运行 Windows 全量、Windows Clippy 与 Linux 全量时，Windows rustc 报 `memory allocation of 2097152 bytes failed` 并退出；Clippy 同期出现标准库 metadata 加载错误。两轮均记失败，不作为实现证据。改为串行、降低构建并发复验，不通过修改测试断言绕过。

Linux 首轮全量发现迁移库存断言仍预期 90 张表（实际 92），已同步断言和清单。其余 1464 项通过、2 项忽略；首轮不记整体通过。

Linux 修正后应用层为 1465 passed / 0 failed / 2 ignored，但桌面进程测试因相对 CARGO_TARGET_DIR 路径找不到宿主失败，不能记为全工作区通过。最终复验先执行 `cargo build -p bod -p xtask --offline -j1`，为测试显式设置绝对 `CARGO_TARGET_DIR=/mnt/e/projects/bod/target/linux-cleanup` 和 `BOD_BIN=/mnt/e/projects/bod/target/linux-cleanup/debug/bod`，保留真实子进程测试断言。

Linux 最终：上述宿主构建和绝对路径前置条件下，`cargo test --workspace --offline -j1` 全工作区通过（bod-app：1465 passed / 0 failed / 2 ignored），两个桌面 detach 真实进程用例均通过，退出码 0。日志 `target/linux-p3-registry-confirmed.log`；WSL 的文件系统/网络虚拟化证据不代替真实 Linux 服务器或 P6 双机验收。

Windows 最终：`cargo test --workspace --no-fail-fast --offline -j1 -- --test-threads=4` 全工作区通过（bod-app：1463 passed / 0 failed / 2 ignored）；`cargo clippy --workspace --all-targets --offline -j1 -- -D warnings` 通过。日志分别为 `target/p3-registry-windows-rerun.log`、`target/p3-registry-clippy-final.log`，是本机证据，不随仓库分发。

当前版本 xtask：migration-check 为 41 脚本 / 92 表，无破坏性 DDL；G-1 / G-50 通过，N/M/K 91/92/68，planned 24，缺引用和结构问题均 0。reach 基线检查新增不可达 0、退化 0；全仓 106 模块，可达 88、仅测试 7、孤岛 11（孤岛 10.4% 模块 / 9.1% 行数）。这是静态引用口径，不能代替实际入口验收。cross --worktree 返回 1，要求 Linux 全量，不表示失败可豁免。

## 未闭环与后续顺序

1. **队列与登记不可变绑定**：基础已由迁移 043 和 `store::merge_binding` 承接，含入队/认领同事务复核与审计；见 [本轮复核](p3-merge-repository-binding-review.md)。可信宿主认证接线、实际 Git 生效点及生产消费仍未闭环，不能按字符串 ID 自动背书。
2. **操作生效点复核**：在受控 Git 操作边界复核当前授权、撤销与真实目录身份，明确外部进程修改、路径替换、备份恢复和宿主迁移的阻断策略。
3. **真实候选与验证**：基于最新目标构造实际合并树，持久保存可信命令执行证据，使用 expected-old 更新目标 ref，失败和崩溃按日志对账。
4. **独立接受与评审**：实际组合的证据绑定、共享资源冲突、目标推进及故障恢复通过后，重新评估 P3 6.3 / 6.4；6.2 实际归档协调入口另行闭环。

这些存储方法尚无认证路由或 CLI 入口，属于 P3 6.3 待接线基础，不宣称用户能力交付。原始队列存储 API 不因新增登记而自动受保护。目录句柄只在观察期间保留，文件号可能重用、跨宿主可能碰撞、观察至 Git 操作间也存在外部修改窗口；生产合并仍保持拒绝。离线核验/校准及外部环境验收不在本轮完成。

## 依赖与迁移边界

Windows 定向直接引用锁文件已有 `windows-sys =0.61.2`，feature `Win32_Storage_FileSystem`，MSRV 1.71、MIT OR Apache-2.0；仅 bod-app 依赖此 OS API，bod-core 仍零外部依赖。未引入服务、Tokio/Axum 或前端框架。准入依据和否决替代见 P3 design「仓库登记基础的复杂度准入」。迁移只追加；无需、也未改写历史脚本。
