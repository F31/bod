> 版本库副本：原文写入 `docs/reports/`（该目录 gitignore），本文件逐字保留评审正文，
> 供 4.3 追溯与 `[G-1f]` 之外的评审链接引用。

# v16-slice1-alignment 独立评审记录（4.3）

- 日期：2026-12-06
- 授权：用户指令「安排独立评审」。评审者以只读独立身份执行，未修改源码、账本、矩阵，未执行 git 写操作。
- 评审对象：归档 Change `openspec/changes/archive/2026-12-06-v16-slice1-alignment`；已推送提交 `dc43891f12f6fbe7beaf23214cb1efedc7437c73`；能力矩阵 `docs/spec-notes/p0-support-matrix.md` §17。
- 基线读数：矩阵仍为 **0 Supported / 6 Unverified / 0 Planned**（§17.1）；归档账本 **7/25 已勾、18 项未勾**；4.3「能力矩阵独立评审」**未勾选**。

## 1. 4.3 六行逐项裁定

| §17 能力 | 建议 | 决定性证据 | 反向证据 / 仍缺项 |
|---|---|---|---|
| 同一 Company 库只允许一个写宿主 | 保持 Unverified | `os_lock_blocks_a_second_process`、`second_exclusive_lock_is_busy`、`unix_second_try_lock_in_the_same_process_is_already_running` | 无两个真客户端（壳+CLI、壳+壳）同时启动样本；macOS 未测。本轮 `window_smoke` 是单实例 |
| 僵死接管只在 pid 已死或启动时间不吻合时发生 | 保持 Unverified | `dead_holder_identity_is_taken_over`、`pid_reuse_with_mismatched_start_time_is_stale`、`live_foreign_pid_with_matching_start_blocks_takeover` | 无真实断电/崩溃后的锁文件现场；本 Change 未补证据 |
| 交付写入只经宿主 API，非成员被拒 | 保持 Unverified | `delivery_api.rs:8762-8857` 真发送端点 409 + 零写入；`bridge.ts:20-31`；`bridge_guard.rs:25,29`；`window_smoke.rs:242-253` CSP / 密钥 DOM | `adr/0010` 第二节的第三方只读凭据对象仍不存在；静态白名单不等于运行时旁路观测 |
| 发布操作人名单为空时发送 fail-closed | 保持 Unverified | `membership_alone_cannot_send`、`http_does_not_list_send_to_a_member_without_release` | 无生产外发通道，`prepared` 不会前进；`register_local_channel` 只在测试夹具出现 |
| 工作台三屏只调宿主 API，不碰存储 | 保持 Unverified（原缺口仅部分闭合） | `window_smoke.rs:106-149`（五节点逐格）、`197-239`（证据段四行）、`242-253`；`smoke.rs:338-366/485-506` | 三屏确有真 DOM 读数，但新增 `settings_disposal_entry` 采的是第 4 个 tab「数据与连接」，不证明三屏不碰存储；「不碰存储」仍只由 `bridge_guard.rs` 静态扫描守住，无运行时文件/SQLite 访问轨迹 |
| 交付物详情按目标三态分列且保留时间线 | 保持 Unverified | `deliverable_detail_rows`、`http_correction_withdraws_a_without_changing_b`、`delivery_detail_rows`；2.3 补五节点时间线 | 仍缺真实客户验收回执：`delivery_tracking.rs:246-278` 的 `ObservationKind` 三值、`parse_source_kind` 三值，无签收表。1.5 是系统自出处置回执；3.1 的 `absent/present/unsupported` 是上下文引用三态，与目标三态不是同一件事 |

**结论：6 行全部维持 Unverified。** 非目标收窄没有把「无客户签收回执」等缺口变成事实源。

## 2. 发现清单

**[Major] 归档产物仍在未提交工作区，「已推送即闭环」的说法失真。**
`git status` 显示 8 个删除（原 change 文件移走）、6 个未跟踪（archive 目录 + 5 个新 main specs）、2 个修改（`AGENTS.md`、`project-engineering-file.md`）。提交 `dc43891` 是归档前状态；报告 §45.5 已如实写「未 commit/push」。干净 checkout 看不到归档目录与新 spec，AGENTS.md 的 23/128/182 与归档后 `openspec validate` 31 passed 只在工作区成立。建议：补一次归档产物提交授权，或对外固定表述为「代码已推送、归档未提交」。

**[Minor] 7/25 与提交标题 5/22 的差异是历史分母笔误，不是当前状态不一致。**
报告 §45.0 已更正分母为 25，归档 tasks 登记 7/25；工程档案末尾旧 ADR 仍写「3/22 → 5/22」「6/22」，未挂更正指针。建议加一行历史口径说明；已 push 的提交标题不 amend。

**[Minor] 升格不是改表格：G-1f 是代码级门禁。**
`xtask/src/exit_guard.rs:285-313` 的 `matrix_problems()` 对任何 `Supported` 行直接报错，`:490-499` 的 self-test 守住这条规则。若升格必须同步改 §17 行状态、17.1 计数、17.2 结论、`proposal.md:73`、`tasks.md` 4.3、报告 §43.4/§45 与 `exit_guard.rs` 规则及其 self-test，并重跑 `verify --stage P0`。

**[Minor] 第 5 行原缺口只部分闭合。** 三屏 DOM 读数确实是新增证据，但「不碰存储」仍只靠静态白名单。若将来升这一行，需要运行时写路径证据（WebView2 网络面只到宿主 HTTP、壳进程无 SQLite 句柄等），不要拿静态扫描当运行时读数。

**[Observation] 真窗口 2 passed 的前提已如实记录，未发现安全退化。** 报告 §45.2 与 tasks.md 均写明 `WEBVIEW2_ADDITIONAL_BROWSER_ARGUMENTS=--no-sandbox` 与 `BOD_BIN=bod-target/debug/bod.exe`；桌面壳配置中未检出把 `--no-sandbox` 写进 `tauri.conf.json`。默认调用在本机仍阻塞；该变量只作诊断，不应写进产品配置。

**[Observation] 1.4/1.5、1.6 的关键断言钉在业务结果上。** `store/material_disposal.rs:2045-2196` 两条用例真走 `create_backup` / `restore_to_new_host`，断言甲乙读面与回执逐字一致，并以「备份先后」互为反证；`delivery_api.rs:8762-8857` 走真 `send` 端点，断言 `SEND_REVISION_MISMATCH` / `SEND_EVIDENCE_MISMATCH`、零意图、零幂等回执、目的目录零文件。残留：真恢复用例在 store 层，不经 HTTP `POST .../recovery`。

**[Observation] 11 项非目标抽查未见「把没写的用例包装成非目标」。** 第 3/4/5/6/7/9/10/11 项直接命中代码事实（`delivery_tracking.rs:246-278`、无 `attachments` 表、`delivery_write.rs:50-61` 的 `admit_submit` 不读委任/epoch、`workbench_ia.rs:110-117` 无到期字段、`ImpactPreview` 零命中、`006_recovery.sql:19-36` 的 `backups` 无保留期列、`material_disposal.rs:336` 明写无副本追踪、无调度源）；第 1/2 项属代码缺席型负证。

## 3. 4.3 是否可勾选 / 矩阵是否可改

- **独立评审动作已完成**，但本次**不勾选 4.3、不改矩阵**。勾选前置是把本记录链接与日期写入归档 `tasks.md` 4.3 与报告 §43.4，并确认矩阵仍为 0/6/0、计数块与表格一致——这需要用户另行授权。
- 本次不建议改任何一行状态。若维持 6 行 Unverified，§17 只需追加「独立评审维持」的追溯链接，不改等级、不改计数。
- 触发重评的条件：真实客户签收回执、第二写宿主现场、真实外发渠道/发布包抓包、运行时写路径轨迹。任一出现后再逐行重裁。

## 4. 评审方法与未覆盖范围

实际读取：git 状态/提交记录；矩阵 §17 与 §16 口径；归档 tasks、proposal；报告 §39/§41/§42/§43/§44/§45；`delivery_api.rs`、`store/material_disposal.rs`、`material_disposal.rs`、`delivery_write.rs`、`delivery_tracking.rs`、`workbench_ia.rs`、`context_refs.rs`、`store/context_refs.rs`、`resume_inspect.rs`、`card.ts`、`bridge.ts`、`smoke.rs`、`window_smoke.rs`、`xtask/exit_guard.rs`、`xtask/bridge_guard.rs`；迁移 006/059/063；工程档案与 AGENTS.md。

未验证：**未重跑任何 cargo/npm 测试**（评审者未获得工具链 PATH，且本次只读授权不跑全量门禁）；未跑 `window_smoke`（需 GUI/WebView2 与环境注入绕开）；未测 macOS、真机浏览器与远端 sha；未独立复核报告 §34 的全部包级抓包取证；11 项非目标抽查了 8 项。
