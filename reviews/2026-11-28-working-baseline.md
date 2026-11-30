# 工作区基线核查（2026-11-28）

- 基准提交为 `1413f07`；核查针对其上的未提交工作区，不代表该提交或其他环境已经验证。
- `cargo test --workspace -j 2` 在允许本地 TCP 的环境、独立构建目录通过；其中 `bod-app --lib` 为 1448 项通过。运行日志位于本机 `target/baseline-review-test-isolated.log`，`target/` 不随仓库分发。
- 最初在沙箱中运行时，三个 TCP 用例因 Windows 10013 无法连接而失败；沙箱外首次全量运行中，接管测试在固定子进程存活窗口结束后观察到 `Unknown`。测试改为文件信号协调后全量重跑通过；这次结果不证明所有负载下不存在其他时序问题。
- `cargo fmt --all -- --check`、`git diff --check`、迁移检查通过；迁移检查为 40 脚本、90 张必需表、无破坏性 DDL。可达性相对既有基线新增不可达 0、退化 0；该统计不证明生产调用链已闭环。
- 更新验证索引后重新构建并运行 `xtask verify --stage P0`：G-1 和 G-50 通过，N/M/K 为 91/92/68，planned 24，缺失引用和结构问题均为 0。I-13 仍为 planned。
- 当前环境未发现 `openspec` 命令，未重跑 `openspec validate --all --strict`。此前的历史通过结果不能替代本次检查。
- `docs/` 被 `.gitignore` 明确设为本机专用，两份 v1.5.1 原始规格和其中的报告均不随仓库检出；本次未改动该约定。跨机器复核需要取得同版本文档并核对内容。
- P3 6.2—6.4 与 P7 5.1—5.3 保持未完成；现有未提交代码、迁移和评审材料尚需按依赖审阅和纳入版本管理。本核查不改变支持等级。

## 后续重跑：Git 环境隔离

- 在本机 npm 执行缓存中找到 CI 指定的 OpenSpec 1.15.0；`validate --all --strict` 实跑 25 项通过、0 失败，不再沿用上方当时未找到命令的状态。
- 最新工作区在独立构建目录、允许本地 TCP 和真实 Git 的环境中运行 `cargo test --workspace -j 2` 通过；`bod-app --lib` 为 1454 通过、2 个夹具忽略。日志为本机 `target/baseline-git-scope-fixed.log`，不会随仓库分发。
- 前一次全量运行暴露后代管道夹具的启动时间不足；后续测试加大启动窗口后通过，仍不能仅凭一次通过认定没有时序风险。另一次运行发现禁用 Git 系统配置会使 Windows `core.autocrlf` worktree 被误判为脏；已拆分环境清理与禁用系统配置，并在真实 linked worktree 复验通过。
- 新增跨仓库环境注入测试，验证目标 HEAD、工作区状态和验证命令不被继承的 `GIT_DIR`、`GIT_WORK_TREE`、`GIT_INDEX_FILE` 重定向。此措施不约束验证命令主动修改环境或访问外部目录。
- G-1、G-50、迁移、格式和可达性基线通过；P3 生产入口、可信仓库身份、执行隔离及归档协调仍未闭环。

## 本次版本管理核查

- 工作区改动涉及 P3 合并队列与验证证据、迁移 036—041、P7 评审、v1.5.1 配置修正及其测试；这些修改相互存在依赖，不能仅按文件数量或日期机械拆分。
- `project-engineering-file.md`、`tmp_update_audit.tsv`、`tmp_update_full.txt` 为未跟踪文件；其来源与用途未确认，保留原样，不自动纳入提交或删除。
- 仓库忽略 `docs/`，两份现行规格不在 Git 中；在形成可复现交付前应确认权威来源、版本与摘要，但本轮不擅自改变既有忽略策略。
- Windows CI 同款 `cargo clippy --workspace --all-targets -- -D warnings` 已重跑并通过；此前的首次运行失败项已修复，不能把失败前的检查误记为本次通过。
- 对修复后的同一源码，Windows 与 WSL Linux 的 `cargo test --workspace -j 2` 均通过（Linux 使用 `--offline`）；Windows bod-app 1455 通过、Linux 1457 通过，两个平台均有 2 项故障夹具忽略。两平台 CI 同款 Clippy 均通过。日志分别为本机 `target/baseline-clippy-fixed.log`、`target/linux-baseline-clippy-fixed.log`、`target/p3-baseline-clippy.log` 和 `target/linux-baseline-clippy.log`。
- 规格校验在补充仓库身份验收边界后重跑，OpenSpec 1.15.0 严格校验 25 项通过；G-1、G-50、迁移与格式检查通过。此记录对应未提交工作区，不代表提交或生产放行。
