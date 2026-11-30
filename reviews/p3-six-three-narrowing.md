# P3 6.3 收窄勾选（2026-11-29）

本文件是 6.3 的现行结论。不调用 OpenSpec CLI，不加迁移 057，不升 G-7，不勾选 6.4，不把多 Agent 并行、跨语言或强隔离写成 Supported。

## 结论

6.3 按**原文**勾选。生产入口 `bod repository` 已接通真实合并队列与目标 ref 更新，并覆盖共享契约冲突、目标前进后重建、实际组合证据与拒绝路径。曾绑在本项上的三条 G-7 剩余缺口按 D27 三问拆开，不再阻塞 6.3。

## 原文是否已兑现

6.3 原文：「接通真实合并队列与目标 ref 更新，验证共享契约冲突、目标前进后重建候选、实际组合证据及拒绝路径；P3 5.2 的顺序提交重验报告不能代替本项。」

| 原文子句 | 生产入口 | 命名证据 |
| --- | --- | --- |
| 真实合并队列 | `bod repository enqueue/claim` 及后续命令 | 持久绑定 + FIFO |
| 目标 ref 更新 | `bod repository update-ref` | expected-old，`claimed_target` 不得自报 |
| 共享契约冲突 | 入队 `BOD_MERGE_SHARED_CONFLICT` | `two_attempts_close_the_repository_loop_with_conflict_rebuild_and_combination` |
| 目标前进后重建 | `bod repository rebuild` | 后到者 `NeedsRebuild`，新双亲为新主干 + 原候选 |
| 实际组合证据 | `record-verification` 写 D5 + `merge_combination` | 绑定真实有序双亲 |
| 拒绝路径 | 缺对象 / 树不符 / 符号引用 / 自报通过 | 各命令稳定拒绝码 |
| 5.2 不能代替 | 真实 Git 候选走合并入口 | 与 `xtask revalidate` 顺序提交分开 |

`multi-agent-workspace` 的五条需求（独立 worktree、共享资源协调、串行队列与最新基线、合并证据、协作隔离）由上述入口与 G-29 覆盖。规格没有要求 HTTP 写路由、跨宿主身份或两个 Agent 执行进程。

## 三条缺口的三问

| 缺口 | spec / proposal 是否承诺 | 卡点在哪 | 定性 | 是否阻塞 6.3 |
| --- | --- | --- | --- | --- |
| HTTP 写入口 | 无。ADR-0009 已接受 B：写入走 CLI，HTTP 只读 | 改 ADR 并做宿主写锁，不在 P3 | 范围外 | 否。6.3 写入口是 `bod repository` |
| 跨宿主身份 | 无。本机身份是卷号/文件号；强隔离在 G-29 指向独立 clone/容器/远程 | P6 远程与双机 | 等上游 P6 | 否。`Matched` 仍只是本机观察 |
| 两个 Agent 执行进程 | 规格写的是两个工作包候选，不是两个执行进程。G-7「多 Agent 仓库闭环」才要进程级并发 | G-7 证据门槛 | G-7 欠账 | 否。留在 G-7 planned |

## 不得升格

- G-7 保持 `planned`。双 Attempt 仓库闭环不是两个 Agent 执行进程。
- 支持矩阵 §9 保持 0 行 Supported。
- 多 Agent 并行、跨语言、强隔离不得因 6.3 勾选升格。
- 6.4 终评另做。本刀只勾 6.3。
