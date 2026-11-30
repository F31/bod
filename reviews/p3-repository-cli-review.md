# P3 仓库登记/撤销 CLI 复核（2026-11-28）

本轮接通 `bod repository register` 与 `bod repository revoke`，遵守 ADR-0009-B：写入走 CLI，HTTP 保持只读。没有新增依赖、迁移或后台执行器。

公共参数：`--db --company --project --repository-id` 必填，`--correlation` 与 `--json` 可选；register 还要求 `--path`，revoke 不接受也不读取仓库路径。参数必须唯一且非空，未知参数和 `--as` 被拒绝。主体复用现行 `cli_principal` 的 OS 账户归属，不代表多用户认证；既有成员与 ManageScope 授权仍须从库中当场复核。

宿主库必须已存在，解析错误或缺库不会自动建库、创建成员、授予权限或登记仓库。对既有库沿用正常迁移流程；Git 目录观察在写事务前取得，实际登记/撤销与审计由已有事务方法完成。JSON 区分 registered/revoked/replay，并明确 git_updated=false；业务拒绝返回非零退出码和稳定 BOD_REPOSITORY_* 错误，不冒充登记成功。CLI 不执行合并、更新 ref 或接受成果。

真实二进制验收位于 `crates/bod/tests/repository_cli.rs`，覆盖登记重放、原目录移走后撤销、持久重开、撤权后拒绝与审计、另一个项目成员不能继承授权、自报主体/重复参数/缺参数拒绝以及不存在库不创建。最终 4 项在 Windows 与 WSL Linux 全部通过。

Windows 全工作区 Clippy -D warnings 通过。首次全量复用旧 target 时在既有 p4_evidence 测试程序链接处发生 LNK1104，未记通过；改用独立 target 重跑，保留原日志 `target/p3-repository-cli-win.log`。本轮不更改测试断言绕过链接错误。

最终全工作区回归均退出 0：Windows bod-app 1470 passed / 2 ignored，WSL Linux bod-app 1472 passed / 2 ignored，新增 4 项真实 CLI 用例及既有集成测试均通过。日志 `target/p3-repository-cli-fresh-win.log`、`target/p3-repository-cli-linux.log`；Windows 使用独立 target、单构建进程、无调试信息，Linux 先构建宿主并指定绝对 BOD_BIN。WSL 结果不替代真实 Linux 服务器或双机验收。

OpenSpec 严格校验 25 项通过，G-1/G-50 和 reach 基线检查通过，无新增不可达或退化（`target/p3-repository-cli-gates.log`）；cross --worktree 判定需要跨平台，已按要求完成两平台全量。格式、diff 检查通过。没有更改门禁支持等级。

队列入队/认领 CLI 已由后续切片接通，见 `reviews/p3-queue-cli-review.md`。后续顺序：历史请求治理与权威计划/候选绑定 → Git 生效点身份、权限及符号引用保护 → 实际合并树和可信验证 → expected-old 更新、Unknown 对账及独立接受。P3 6.3 与 G-7 保持未完成/planned。
