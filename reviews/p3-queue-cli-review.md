# P3 队列入队/认领 CLI 复核（2026-11-28）

新增 `bod repository enqueue/claim`，复用已落地的 `enqueue_registered_merge` / `claim_registered_merge`，未新增依赖、迁移、HTTP 写路由或 Git 更新。主体继续由本机账户归属，不接受自报主体；授权、撤销、目录观察比对、绑定、版本条件与审计沿用既有事务边界。

入队要求公共参数 `--db --company --project --repository-id --path`，以及 `--request --target-ref --candidate --base-target --claims`。claims 文件最多 1 MiB，必须为数组，无声明显式提供 []；对象只接受 kind/value/attempt/note，前三项必填非空字符串，note 可选字符串，未知字段和未知 kind 拒绝。共享声明仍是调用方声明，不能据此证明实际 diff 已完整分析。

认领要求公共参数及 `--request --version --target-head`，版本必须为正整数。目标 commit 是调用方提供的观察值，不是本命令从 Git 读取并证明的权威目标；目标/候选的对象存在性、真实分支、计划来源及合并组合验证均留到后续。不得凭调用方观察更新 ref。

成功 JSON 区分 queued、replay、claimed，并带真实队列 state/version，明确本次操作 git_updated/verified/accepted 均为 false。这些字段表示本命令未执行这些动作，不是对仓库内任意既有成果的全局状态断言。文本输出也明确仅队列操作。拒绝返回非零及 BOD_MERGE_* 前缀，不泄露共享冲突持有者等其他请求明细；内部阻塞类型用于本机 CLI 诊断，不直接作为未来网络接口契约。

真实二进制用例仍位于 `crates/bod/tests/repository_cli.rs`：原有 4 项加新增 3 项，共 7 项。新增用例以真实 Git 提交验证入队/重放/同键不同内容拒绝、仅 ManageScope 不能分派、认领只成功一次、HEAD 不变且无验证/接受记录；另覆盖撤权、登记撤销、历史无绑定请求拒绝、共享声明冲突及未知字段拒绝不留半条队列。Linux 定向 7 项通过；最终全工作区结果待下方补记。

Clippy（bod 全目标，-D warnings）通过。Windows 全工作区回归通过、退出码 0（bod-app 1470 passed / 2 ignored），全部 7 项真实 CLI 用例及既有集成测试通过；日志 `target/p3-queue-cli-win.log`，构建日志 `target/p3-queue-cli-win-build.log`。使用新 target、单构建进程、无调试信息，未删减测试或放宽断言。

Linux 全工作区回归通过、退出码 0（bod-app 1472 passed / 2 ignored），全部 7 项真实 CLI 用例及既有集成测试通过；日志 `target/p3-queue-cli-linux.log`。先构建宿主并指定绝对 BOD_BIN；WSL 证据不替代真实 Linux 服务器或双机验收。两平台未删除测试或放宽断言。

OpenSpec 严格校验 25 项通过；G-1/G-50、reach 基线及迁移检查通过。迁移仍为 42 脚本 / 93 表，无破坏性 DDL；验证索引状态不提升。无新增不可达或退化，详见 `target/p3-queue-cli-gates.log` 与 `target/p3-queue-cli-index-final.log`。cross --worktree 要求的两平台全量已完成；G-7 仍 planned。

下一步：有权限且有审计的历史请求治理 → 绑定权威计划、工作包/候选及完整声明来源 → Git 生效点的目录、权限和符号引用保护 → 最新目标上实际合并树与可信验证 → expected-old 更新、Unknown 对账及独立接受。已有 CLI 接线不代替以上证据，P3 6.3 / 6.4 保持未完成。
