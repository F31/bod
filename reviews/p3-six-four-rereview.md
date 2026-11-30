# P3 6.4 出口中期评审（2026-11-29）

本文件是 6.4 的中期评审快照（6.3 勾选前）。后续 6.3 已按原文勾选，见 `reviews/p3-six-three-narrowing.md`。终评见 `reviews/p3-six-four-final.md`。`docs/` 被 gitignore，决策以评审与 `verification/gates.yaml` 为准。不调用 OpenSpec CLI，不加迁移 057。

## 结论

6.4 保持未勾。第一条「两条生产入口及证据到位」尚未成立：6.2 已接通，6.3 仍开。第二条已冻结：P3 现有未测多 Agent 并行、跨语言与强隔离仍不得因归档升为 Supported。支持矩阵 §9 保持 0 行 Supported。G-7 保持 planned。

## 两条生产入口

| 入口 | 任务 | 状态 | 现行证据 |
| --- | --- | --- | --- |
| 归档协调 | 6.2 | 已勾选 | `xtask archive-admit` / `archive-stage` / `archive-commit`；跨进程句柄锁、需求块合成、可恢复换名、Change 迁入、双进程换名中途注入。`plan_archive` 仍只服务 1.5 内存规划。 |
| 合并队列与目标 ref | 6.3 | 未勾选 | `bod repository` 已从登记走到核销与重建；`two_attempts_close_the_repository_loop_with_conflict_rebuild_and_combination` 与 CLI `queue_cli_two_attempts_share_contract_then_serial_rebuild` 用两份真实 Git 候选走生产入口。G-7 仍缺两个 Agent 执行进程、HTTP 写入口、跨宿主身份。 |

6.4 的勾选条件是两条入口都诚实完成后再终评。6.3 未勾，故 6.4 不得勾选。本评审只记录中期事实，不把「评审已写」当成「两条入口到位」。

## 不得升格

| 能力 | 现行状态 | 不得升格的原因 |
| --- | --- | --- |
| 多 Agent 并行 | G-7 planned；矩阵「共享 Agent 不串会话」Planned | 现有证据是双 Attempt 仓库闭环，不是两个 Agent 执行进程真实并发。 |
| 跨语言 | 矩阵「共享接口变化跨前后端/测试跟进」Unverified | 5.2 两例都是 Rust crate 之间的共享接口，没有前后端跨语言样本。 |
| 强隔离 | G-29 implemented 仅协作隔离 | G-29 note 写明 worktree 只算协作隔离，强隔离不在本门禁内（§20.10）。 |

归档、6.2 完成、双 Attempt 生产路径均不得把上表三项写成 Supported。

## 过时口径

G-7 note 曾把「6.2 归档协调」列进剩余缺口。6.2 已于第六刀勾选，该缺口不成立。现行剩余缺口只剩：两个 Agent 执行进程、HTTP 写入口、跨宿主身份。5.3 出口报告（2026-11-21）仍是 1.x–5.x 的历史快照，不覆盖 6.x；以本评审为准。

## 终评条件

1. 6.3 按其原文诚实勾选（含 G-7 剩余缺口关闭或经项目决议收窄）。
2. 再评 6.4：核对两条生产入口与证据，仍不得把多 Agent 并行、跨语言、强隔离升为 Supported。
3. 支持矩阵 §9 在终评前保持 0 行 Supported。
