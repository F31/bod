# Tasks: P3 变更与有效协作

> 规格来源：本 Change 的 `specs/*/spec.md`。依赖 P1 工作区与 P2 接续；不实现 CI/环境发布、团队 Catalog、远程或移动。所有 I/G 绑定初始为 planned。

## 1. OpenSpec 集成与任务映射

- [x] 1.1 实现 Change 目录到项目 Change 的映射与 SpecRevision/RequirementRef/ScenarioRef 记录，验证 `invariant_i_10`：工作包引用确定 spec_commit，文件后续改动不静默改变输入。
- [x] 1.2 实现 task-map 稳定 ID、锚点、指纹与匹配状态，验证任务重排保持 ID、语义变化进入 Unresolved 且不按行号绑定（`invariant_i_13`）。
- [x] 1.3 实现工作包拆分提案与覆盖/循环/共享冲突/大小检查，验证机械按 Agent 数量均分被拒绝。
- [x] 1.4 实现 tasks.md 勾选为进度投影与手工勾选导入为观察，验证 `invariant_i_13`：勾选不把工作包标为 Accepted。
- [x] 1.5 实现单一归档协调入口与同 requirement 多 Change 串行协调，验证两 Change 文本无冲突时仍串行同步规格。
- [x] 1.6 编写 P3 规格映射与归档说明到 `docs/spec-notes/p3-openspec.md`，验证每个映射字段可追溯到本 Change requirement。

## 2. 影响评估与选择性重验

- [x] 2.1 实现 Revision 依赖边类型与来源/置信记录，验证 `invariant_i_53`：推测边不自动升级为确定事实。
- [x] 2.2 实现 ImpactAssessment 四类区域与评估快照（基线/关系/规则/触发/时间），验证缺少依赖的区域标 unknown 而不是不受影响。
- [x] 2.3 实现选择性重验提案与授权策略/人工接受门槛，验证接口变化只生成相关组件重验且无关报告不进入候选。
- [x] 2.4 实现重验幂等键、预算、范围与循环限制，验证 `invariant_i_54`：短时重复变化只生成一个提案且不无限派发。
- [x] 2.5 实现维护提案与 unknown/stale 观测，验证断网或依赖变化时生成待核实提案、不自动升级或发布。
- [x] 2.6 以真实接口变化样本运行 G-31，验证报告列出确定/可能/未知区域、重验依据与未执行项。
  - 实现（2026-11-21）：新增 `xtask impact --from/--to/--out`，从真实 git 提交与真实模块图
    驱动 `impact_revalidation::assess`。区域按 `crates/<crate>/{src,tests}` 映射，边只认
    `use crate::` / `mod x;` / 跨 crate 全路径引用；**不生成推测边**，因此"可能受影响"
    为空是设计结果而非漏算。
  - 真实样本两份（均本仓库已推送提交）：`a9c80d5`（P7 口径加固，接口变化 3 处、确定 61、
    候选占已知区域 5.3%）、`157298b`（SSE 基线传输，接口变化 1 处、确定 9）。报告
    `docs/reports/p3-interface-impact.md` 逐项列出确定/可能/未知、直接依赖边、重验依据与
    未执行项，**不含通过/失败结论**。
  - 口径与已知局限：`docs/spec-notes/p3-impact-sample.md`。**如实记录会漏**：`use super::`、
    `use crate::{a, b}` 的多导入、`pub use` 重导出当前都不建边，宏与动态派发不可见，
    非 Rust 消费者不在图中——报告只能说"图上确实受影响的"与"图上确实看不到的"。
  - 防止工具退化成空图：`xtask::impact_sample` 5 条用例，含真实仓库图非空（区域 >50、
    边 >50、`impact_revalidation` 有入边）与真实提交的选择性断言（候选 < 全量、三类区域
    加变化点等于已知区域总数）。

## 3. 多工作区与受控合并

- [x] 3.1 实现每 Attempt 独立 worktree/分支与主干受控更新，验证两候选互不读取未提交内容且主干 ref 只由合并入口更新（`invariant_i_20`）。
- [x] 3.2 实现共享资源责任者与契约冲突门禁，验证两个工作包修改同一公共 schema 时合并被阻止。
- [x] 3.3 实现合并队列串行化与最新基线重建，验证主干在候选验证期间更新后重新构造候选并重新验证。
- [x] 3.4 实现合并证据与实际组合绑定，验证 `invariant_i_10`：证据中的 target commit 与更新 ref 不一致时拒绝接受。
- [x] 3.5 实现写路径/软链接/Git 管理目录限制，验证 worktree 只能声明为协作隔离，不能通过适配声明标为 sandboxed（G-29）。
- [x] 3.6 编写 P3 合并流程与冲突处理说明到 `docs/spec-notes/p3-merge.md`，验证流程中每个门禁对应 scenario 与测试用例。

## 4. 协作计划与扁平规则

- [x] 4.1 实现 PlanProposal/PlanRevision 分离与顾问/负责人权限边界，验证顾问派发命令被拒、负责人只能在 Grant 内安排。
- [x] 4.2 实现执行图准入校验（循环、需求/场景映射、共享资源、权限），验证循环依赖图被拒且不创建 Ready 项。
- [x] 4.3 实现在途 Run 保护与计划修订迁移/新 Run，验证运行中修改计划不影响在途 Run。
- [x] 4.4 实现共享 Agent 会话隔离与资源键扩展，验证同一 Agent 跨项目使用不同会话/工作区/ContextBundle 且并发上限分别计算。
- [x] 4.5 实现协作建议的依据记录与未知关系展示，验证无依据的并行建议不被自动接受为执行图。

## 5. P3 验证与出口

- [x] 5.1 运行 `bod-app::coding_integration`、`bod-app::impact_revalidation`、`bod-app::workspace_safety` 的 P3 用例，验证 G-7、G-31、G-29 有命名 case 与真实断言。
- [x] 5.2 在真实项目上演示一次共享接口变化从发现到再次接受的完整过程，验证记录漏项、无效重验、协调与集成失败数据（`invariant_i_53`、`invariant_i_54`）。
  - 入口：`xtask revalidate --from REV --to REV`；样本 `a9c80d5`（P7 口径加固）与 `157298b`（SSE 传输），两平台各跑一次。
  - 漏项：rustc 真值（`cargo check` 的 `fresh == false`）与静态图对比，两样本均漏 `bod-desktop`、`xtask`（包级重编传播，静态模块图不追踪）。
  - 无效重验：退出码 0 但零用例即判 `no-tests-executed`；第一版提案用 `--lib`/`--bins` 当"全量"，实测发现 `bod` 的 `sse_stream_e2e` 从未被覆盖，已改为不带 target 参数的全量。
  - 协调与集成失败：两样本为顺序提交、改动文件集无交集，**实际为 0**；未编造冲突填充该栏。
  - 口径与限制见 `docs/spec-notes/p3-revalidation.md`（本地）。
- [x] 5.3 汇总 P3 出口证据与支持矩阵，验证「接口变化跨前后端/测试跟进」「共享 Agent 不串会话」「无强制管理层」三项有可核对报告，未测组合保持 Planned。

## 6. 归档评审发现的闭环任务

- [x] 6.1 建立只读 Change 依赖预览 `xtask archive-plan CHANGE...`：从真实 delta 提取需求，显示共享项与顺序；不判断验收、不写规格、不归档。`archive_plan::tests::shared_requirement_is_serial_and_preview_changes_no_files` 验证共享需求、路径边界、不支持的操作和只读性。
- [x] 6.2 接通实际归档协调入口：以可信集成接受与一致性检查结果准入，跨进程串行保护共享生效点，处理失败恢复；验证并发 Change 修改同一需求、崩溃及不会留下半套规格。6.1 的预览不满足本项。
  - 第一刀（2026-11-29）只接通准入：`bod-app::archive_coordination` + `xtask archive-admit CHANGE --evidence PATH --consistency PATH`。集成接受与一致性检查以落在 `archive-facts/` 的证据副本及摘要为准，绑定当前 Change 规格树与 `openspec/specs` 基线摘要；准入前重算，过期或缺失即拒。CLI 无 `--passed`，事实 JSON 无 `passed` 字段（`deny_unknown_fields`）。不写 `openspec/specs`、不调用 `openspec archive`、不加 057 迁移。`executed` 在类型上恒为 false。
  - 第二刀（2026-11-29）接通互斥与隔离暂存：`try_lock` 用操作系统句柄锁（Windows `share_mode(0)` / Unix `flock LOCK_EX|LOCK_NB`），活锁无 TTL、无窃取入口；竞争为 `BOD_ARCHIVE_BUSY`。`xtask archive-stage CHANGE` 在锁内重核准入，把完整候选树算进 `openspec/.archive-staging/<name>/result/`，不改 `openspec/specs`。现行规格已有同路径文件则 `BOD_ARCHIVE_TARGET_EXISTS`（本刀不做 delta 合并）。`executed`/`committed` 恒为 false。
  - 第三刀（2026-11-29）接通可恢复提交日志与现行规格写入：`xtask archive-commit CHANGE` 持锁后先按日志完成或恢复在途提交，再重核准入与暂存 `before_digest`；完整候选写入 `openspec/specs.next`，日志相位 `prepared → swapping → committed`，换名 `specs→specs.prev`、`specs.next→specs`。现场摘要等于 before 或 after 才自动收口；对不上则 `BOD_ARCHIVE_SITE_MISMATCH`，不覆盖并发编辑。第二份不重叠 ADDED 在前一份落地后 `Stale`，同一证据重绑基线、重准入、丢弃过期暂存后再提交。`executed`/`committed` 仅在换名完成后为真。不调用 `openspec archive`、不加 057、不迁 Change 目录、不做 MODIFIED delta 合并。本刀仍不勾选 6.2。
  - 第四刀（2026-11-29）同一把锁、同一份日志把 Change 迁入 `openspec/changes/archive/<name>/`：规格换名成功后记 `moving`，`changes/<name>` 换到 `changes/archive/<name>` 之后才记 `committed`。目的地已有不同内容则 `BOD_ARCHIVE_TARGET_EXISTS` 且不改现行规格。中断时源目录还在则补迁，两边都在或两边都不在则 `BOD_ARCHIVE_SITE_MISMATCH`。目的地按 Change 名而不是墙上时钟，恢复不依赖日期前缀。`archive` 保留为归档根，不得当 Change 名。不调用 OpenSpec CLI、不加 057、不做 MODIFIED delta 合并。本刀仍不勾选 6.2。
  - 第五刀（2026-11-29）同路径按需求块合成完整规格再暂存：识别 `## ADDED|MODIFIED|REMOVED Requirements`，在隔离结果上合成完整 `spec.md`。ADDED 追加（标题已存在则 `BOD_ARCHIVE_REQUIREMENT_EXISTS`），MODIFIED 按标题整块替换（缺标题 `BOD_ARCHIVE_REQUIREMENT_MISSING`），REMOVED 按标题删除；`## RENAMED Requirements` 与其它未知 `Requirements` 段落为 `BOD_ARCHIVE_UNSUPPORTED_DELTA`。无增量段落的同路径仍 `BOD_ARCHIVE_TARGET_EXISTS`。新能力仅 ADDED 时写成 `# <capability> Specification` + `## Requirements`。标题匹配忽略大小写与多余空白。暂存期间现行 `openspec/specs` 不变。不调用 OpenSpec CLI、不加 057、不实现 RENAMED、不并行合并两个 Change 的同一需求（仍走 Stale+重绑）。本刀仍不勾选 6.2。
  - 第六刀（2026-11-29）双进程换名中途注入：`apply_swap` 在 `specs→specs.prev` 之后若空槽已被占用则 `BOD_ARCHIVE_SITE_MISMATCH`，不把 `specs.next` 盖到注入树上。真实子进程停在该窗口时，另一进程 `commit` 为 `BOD_ARCHIVE_BUSY`；另一进程写入第三份 `specs` 后换名进程不得宣布成功，现场保留注入内容，候选能力不落地，Change 不迁入 archive。无注入时换名进程恢复后仍可完成。不调用 OpenSpec CLI、不加 057。本刀勾选 6.2。`plan_archive` 的自报布尔仍只服务 1.5 内存规划。
- [x] 6.3 接通真实合并队列与目标 ref 更新，验证共享契约冲突、目标前进后重建候选、实际组合证据及拒绝路径；P3 5.2 的顺序提交重验报告不能代替本项。`begin_git_verification` / `xtask merge-inspect` 已可只读核对真实合并提交的有序双亲；`bod repository tree-check` 已可对已认领且已检查双亲的持久项核对 `merge-tree --write-tree`；`bod repository host-check` 已可对已核对树的持久项在独立 worktree 上执行宿主命令并落不可变证据；`bod repository record-verification` 已可对已核对宿主命令且有计划来源的项写入 D5 `verification_records` + CAS；`bod repository record-acceptance` 已可对已 D5 验证通过的项写入 D5 `acceptances`；`bod repository update-ref` 已可对已核对宿主命令的持久项按 claimed_target 做 expected-old 更新；`bod repository accept` 已可对已更新目标 ref 的持久项按 Accept 做独立接受；`bod repository consume` 已可对已接受项释放 FIFO 并保留已接受声明占用；`bod repository rebuild` 已可在目标前进后构造新双亲提交并作为新请求入队，旧项标 `rebuilt` 释放 FIFO 与共享声明。`bod repository redeem` 已可对已 D5 接受的项核销内存队列 Git 票据（树匹配后 `finish_git_verification`）；自报通过与双亲正确但树错误仍拒绝。G-7 双 Attempt 闭环已用生产入口串起来（共享契约冲突、FIFO、D5 组合、核销后再更新 ref、消费后占用、主干前进重建）；门禁保持 planned（缺两个 Agent 执行进程真实并发；HTTP 写按 ADR-0009-B 走 CLI，跨宿主身份归 P6，二者不阻塞本项）。旧摘要路径不得当实际 Git 证据。
  - 迁移 036 / 037 提供未接入生产路径的持久队列基础，覆盖重启读回、FIFO、版本条件更新、同库双连接和双进程同版本认领及待处理项共享声明冲突；声明完整性、已接受资源、仓库身份归一、生产链路及实际恢复对账仍未完成，不能以此勾选本项。
  - 持久队列对同公司同仓库标识的共享声明增加跨目标 ref 冲突检查，认领时也阻止升级前遗留冲突；存储层可查询冲突明细，版本条件撤回可保留排队项的拒绝原因。存储方法本身不负责主体授权或审计，真实仓库身份、共享声明完整性和生产协调入口仍缺失。
  - 仓库登记前置授权审查修复了范围包含和阶段授权的跨范围缺陷：较窄授权不得覆盖更宽范围，阶段、预算、接受判定要求目标范围；记录范围与动作目标不一致时拒绝。此修复仍不构成仓库登记或生产合并入口。
  - 迁移 042 与 `store::repository` 提供本机仓库登记/撤销基础：真实 Git 公共目录经目录句柄取得 Windows 卷号/文件号或 Unix dev/ino，绑定项目且禁止同物理目录重复登记；范围管理授权由 `access_record` 按当前库复核，变更与脱敏审计同事务。原始绑定和撤销只追加，旧队列未自动回填，未知 ID 核查为 `NotRegistered`。待接线（本项 6.3）：可信宿主认证入口、队列请求与登记的不可变绑定、出站前授权/撤销复核、实际 Git 写入时目录身份及 expected-old 保护、独立接受；`Matched` 只是观察匹配，不是准入票据。本项仍未完成。
  - 6.3 继续推进：迁移 043 和 `store::merge_binding` 新增请求与登记的不可变绑定，以及同事务入队/认领/审计入口；认领重读双方 Dispatch 授权、登记撤销与目录观察。旧无绑定队列不自动补绑，原存储认领不能消费已绑定行。追加 INSERT 保护，防 REPLACE 绕过登记、撤销及绑定不可变约束。待接线仍归 6.3：认证入口、实际 Git 生效点保护、真实候选/验证、expected-old 更新及独立接受，不因此勾选 6.3 或 6.4。
  - 本轮验证：Linux 全工作区通过（bod-app 1472 passed / 2 ignored），Windows 全目标 Clippy、规格/迁移/依赖/验证索引/可达性检查通过；Windows 首轮因链接及内存分配失败受阻，资源恢复后全工作区补验通过（bod-app 1470 passed / 2 ignored，退出码 0）。证据和 CLI 优先的后续入口约束见 `reviews/p3-merge-repository-binding-review.md`；G-7 继续 planned。
  - 收窄勾选（2026-11-29）：见 `reviews/p3-six-three-narrowing.md`。原文五项已由 `bod repository` 与双 Attempt 闭环覆盖。HTTP 写入口（ADR-0009-B）与跨宿主身份（P6）不阻塞本项；两个 Agent 执行进程留在 G-7 planned。本刀勾选 6.3，不升 G-7，不勾 6.4。
- [x] 6.4 两条生产入口及证据到位后重新评审；P3 现有未测多 Agent 并行、跨语言与强隔离仍不得因归档升为 Supported。
  - 中期评审（2026-11-29）：见 `reviews/p3-six-four-rereview.md`。当时 6.2 已接通、6.3 仍开。第二条已机械冻结——G-7 保持 planned，支持矩阵 §9 保持 0 行 Supported，多 Agent 并行 / 跨语言 / 强隔离不得因归档或 6.2 完成升格。
  - 6.3 收窄勾选之后：6.2 与 6.3 均已勾，第一条「两条生产入口到位」已成立。本项仍开，等终评。不升 G-7，不升 Supported。
  - 终评（2026-11-29）：见 `reviews/p3-six-four-final.md`。6.2 与 6.3 均已勾。三项不得升 Supported。G-7 保持 planned。本 Change 仍未归档。本刀勾选 6.4。

### 6.3 CLI 入口接线进度

- 登记/撤销入口：`bod repository register/revoke` 复用本机 `cli_principal`，要求显式公司/项目/仓库 ID 与已存在宿主库；不自动创建成员或授权，不开放 HTTP 写入。登记读取真实公共目录；撤销无需原目录存在。拒绝重复参数、自报主体和未知参数，稳定错误码、JSON 结果与脱敏审计可查。
- 验证：4 项真实 CLI 用例在 Windows / WSL Linux 均通过，两平台全工作区回归、Clippy、OpenSpec 严格校验与 G-1/G-50/reach 检查通过；证据见 `reviews/p3-repository-cli-review.md`。未补造多 Agent 合并或实际 ref 更新证据。
- 入队/认领入口：`bod repository enqueue/claim` 复用同事务授权/绑定检查，要求真实目录观察及显式请求参数；共享声明须提供有界 JSON 文件，无声明显式用 []。CLI 不更新 Git、不生成验证或接受证据，目标/候选输入仍非权威计划或真实组合证据。验收与限制见 `reviews/p3-queue-cli-review.md`。
- 入队/认领验收：真实 CLI 共 7 项用例在两平台通过；Windows/WSL Linux 全工作区通过（bod-app 分别 1470/1472 passed，均 2 ignored），Clippy、严格规格校验、G-1/G-50、迁移与 reach 检查通过。仅完成队列命令接线，不提升 G-7。
- 待接线：无。6.1–6.4 均已勾选。G-7 保持 planned（仍缺两个 Agent 执行进程真实并发）。HTTP 写按 ADR-0009-B 不是 P3 缺口。跨宿主身份归 P6。P3 仍未归档，不调用 OpenSpec CLI。终评见 `reviews/p3-six-four-final.md`。
- 入队/认领在写事务外对登记公共目录 `cat-file -t --no-lazy-fetch --no-replace-objects`：缺对象 `ObjectMissing`、非 commit `NotCommit`；形状合法但不存在的 SHA 不再入队或认领。授权/身份/旧无绑定行仍优先于对象核验。仍不更新 ref、不产生验证或接受证据，不勾选 6.3。
- 认领比较 `target_head` 与请求登记的 `base_target`：不等则 `NeedsRebuild`，保持 queued、不写目标观察、不推进版本。绑定行不能改写基线，进入 verifying 会把旧组合当成可验证；重建须新请求入队。本切片不新增 `rebuilding` 状态，不勾选 6.3。
- 已认领项的双亲检查：`bod repository inspect --merge` 只对 `verifying` 绑定行读取合并提交有序双亲，与 `claimed_target`/`base_target`/`candidate_head` 核对后落不可变 `merge_queue_git_inspections` 行。未认领 `NotVerifying`，双亲不符 `ParentMismatch`，不同 merge commit `InspectionConflict`。检查时复核目录身份。JSON 固定 `parents_matched` 且 `verified=false`/`accepted=false`/`git_updated=false`。不核销、不写 `verification_records`/`acceptances`、不更新 ref，不勾选 6.3。
- 已检查双亲的合并树核对：`bod repository tree-check --merge` 要求 inspection 行存在且 merge commit 一致，写事务外 `merge-tree --write-tree` 与提交树比较。未检查 `NeedInspection`，伪造目标树 `TreeMismatch`，内容冲突 `TreeConflict`，不同 merge commit `TreeCheckConflict`。通过则落不可变 `merge_queue_tree_checks`，JSON 固定 `tree_matched` 且 `verified=false`/`accepted=false`/`git_updated=false`。不核销、不写验证或接受、不更新 ref，不勾选 6.3。
- 已核对树的宿主命令证据：`bod repository host-check --merge --checks` 要求 tree-check 行存在且 merge commit 一致。第一段事务内拒绝不创建 worktree：未核对树 `NeedTreeCheck`，同 merge+命令摘要重放且不重跑，不同命令摘要 `HostCheckConflict`。Ready 才 `worktree add --detach` 到合并提交并执行命令，失败 `HostCheckFailed` 且不落行。通过则落不可变 `merge_queue_host_checks`，JSON 固定 `commands_passed` 且 `verified=false`/`accepted=false`/`git_updated=false`。不走 `execute_verification` / `verification_records` / CAS，不核销、不接受、不更新 ref，不勾选 6.3。
- 已核对宿主命令的 expected-old 更新：`bod repository update-ref --merge` 要求 host-check 行存在且 merge commit 一致；expected-old 取自认领时 `claimed_target`（须等于 `base_target`），调用方不得自报。第一段事务内拒绝不写 ref：未核对宿主命令 `NeedHostCheck`，同 merge+expected_old 重放且不再执行 `update-ref`。Ready 才 `update-ref --no-deref`。符号引用 `SymbolicTargetRef`，主干已前进 `TargetMoved`，均不落行。当前已是 merge 则补记。通过则落不可变 `merge_queue_ref_updates`，JSON 固定 `expected_old_matched` 且 `git_updated=true`/`verified=false`/`accepted=false`。不改队列状态、不写验证或接受，不勾选 6.3。
- 已更新目标 ref 的独立接受：`bod repository accept --merge` 要求 ref-update 行存在且 merge commit 一致；授权走 `Accept`，仅有 Dispatch 则 `Denied`。第一段事务内拒绝不读 Git：未更新 ref `NeedRefUpdate`，同 merge 重放且不再观察 ref。Ready 才只读核对当前目标 ref 等于已落证 `new_commit`。主干已前进 `TargetMoved`，均不落行。通过则落不可变 `merge_queue_acceptances`，JSON 固定 `accepted=true` 且 `verified=false`/`git_updated=false`。不改队列状态、不写 `verification_records` 或 D5 `acceptances`，不勾选 6.3。
- 历史无绑定队列治理：`bod repository retire-unbound` 要求 ManageScope，Dispatch 不能撤回，已绑定项 `HasBinding`。同版本同原因重放，不同原因 `WithdrawalConflict`，旧存储拒绝且无治理行 `AlreadyRejected`。通过则落不可变 `merge_queue_legacy_withdrawals` 并将队列标 rejected，从而释放 FIFO 与共享声明。JSON 固定 `retired=true` 且 `verified=false`/`accepted=false`/`git_updated=false`。不补绑、不写 Git、不写验证或接受，不勾选 6.3。
- 权威计划/候选来源：`bod repository record-plan` 把已形成的 `PlanRevision` 事实落入不可变 `plan_revisions`/`items`/`claims`，授权走 ManageScope，不调用 `revise()`。`bod repository enqueue-plan` 从计划项取 claims、从 `artifact_revisions.storage_ref` 的 `git:…#commit` 派生 candidate_head，要求 039 候选绑定的工作包与计划项一致。调用方 SHA 入队仍保留，不得升级为计划来源（`UnplannedRequest`）。JSON 固定派生 `candidate_head` 且 `verified=false`/`accepted=false`/`git_updated=false`。不消费 FIFO，不勾选 6.3。
- 已接受项的生产队列消费：`bod repository consume --merge` 要求 acceptance 行存在且 merge 一致；授权走 Accept，仅有 Dispatch 则 `Denied`。第一段事务内拒绝不读 Git：未接受 `NeedAcceptance`，同 merge 重放且不再观察 ref。Ready 才只读核对当前目标 ref 等于已落证 `new_commit`。主干已前进 `TargetMoved`，均不落行。通过则落不可变 `merge_queue_consumptions`，并将队列标 `rejected`/`consumed` 以释放 FIFO；已接受声明继续占用。JSON 固定 `consumed=true`/`accepted=true` 且 `verified=false`/`git_updated=false`，`state` 投影为 `consumed`。不写 `verification_records` 或 D5 `acceptances`，不勾选 6.3。
- 目标前进后的显式重建：`bod repository rebuild --request --version --new-request` 要求绑定项仍为 queued 或 verifying，当前目标 ref 不等于登记 `base_target`；授权走 Dispatch。未前进 `NotStale`，内容冲突 `TreeConflict` 且保留旧项，已接受 `AlreadyAccepted`，同新请求同 merge 重放，不同新请求 `RebuildConflict`。Ready 才在写事务外 `merge-tree --write-tree` + `commit-tree` 构造双亲提交，不更新 ref。通过则落不可变 `merge_queue_rebuilds`，将旧项标 `rejected`/`rebuilt` 以释放 FIFO 与共享声明，并入队新请求（复制声明、绑定，若有则复制计划来源）。JSON 固定 `rebuilt=true` 且 `verified=false`/`accepted=false`/`git_updated=false`。不自动认领/检查/接受/消费，不写 `verification_records` 或 D5 `acceptances`，不勾选 6.3。
- 已核对宿主命令且有计划来源的 D5 验证记录：`bod repository record-verification --merge --checks` 要求 host-check 行存在且 merge+command_digest 一致；授权走 Dispatch。SHA 入队 `UnplannedRequest`，不得发明规则/环境。第一段事务内拒绝不创建 worktree：未核对宿主命令 `NeedHostCheck`，同 merge+命令摘要重放且不重跑，不同命令摘要 `HostCheckConflict`。Ready 才 `worktree add --detach` 并走 `execute_verification` 落 CAS。命令失败 `VerificationFailed` 且不落行。通过则登记 `git-{merge}` 修订（039 带 merge_combination，规则/环境从计划候选复制），推进 `Pending→Verifying→Verified/NeedsRevision`，并落不可变 `merge_queue_verifications` 指针（不存 verified 布尔；结论读 `verification_records.state`）。JSON `verified` 只在最新记录为 Verified 时为真，`accepted=false`/`git_updated=false`。实现者自验为 NeedsRevision。不改队列状态、不写 D5 `acceptances`、不更新 ref，不勾选 6.3。
- 已 D5 验证通过的接受记录：`bod repository record-acceptance --merge` 要求 054 行存在且 merge+revision 一致，且 `verification_records.state='verified'`；授权走 Accept，仅有 Dispatch 则 `Denied`。缺 054 或 SHA 入队 `NeedVerification`，NeedsRevision `NeedVerified`，不同 merge `ArtifactAcceptConflict`。单事务内联 `decide_acceptance` + `insert_acceptance` + `cas_accepted_revision`，不调用自开事务的 `artifact_acceptance::accept`。acceptance_id 为 `acc-git-{merge}`，复制 039 绑定。User + 默认高风险策略 → `Accepted`；Agent 高风险 `RequiresHuman` 且不写；Agent 自批 `SelfApproval`。落不可变 `merge_queue_artifact_acceptances` 指针（不存 accepted 布尔；结论读 `acceptances.decision`）。JSON `status=acceptance_recorded` 且 `accepted=true`/`verified=true`/`git_updated=false`，队列仍 `verifying`。同 merge+revision 重放。不改现有 `accept`/`consume`、不写 049、不更新 ref、不核销票据，不勾选 6.3。
- 已 D5 接受的内存队列核销：`bod repository redeem --merge` 要求 055 行存在且 merge 一致；授权走 Accept，仅有 Dispatch 则 `Denied`。缺 055 或 SHA 入队 `NeedArtifactAcceptance`，不同 merge `TicketRedeemConflict`。第一段事务内拒绝不跑 Git：未接受 `NeedArtifactAcceptance`，同 merge 重放。Ready 才核对双亲与 `merge-tree --write-tree`，当前目标 ref 须仍为认领基线。主干已前进 `TargetMoved`，伪造目标树 `TreeMismatch`。重建过程内 `MergeQueue` 走 `finish_git_verification`，命令取自 host-check 摘要。落不可变 `merge_queue_ticket_redemptions`。JSON `status=ticket_redeemed` 且 `redeemed=true`/`verified=true`/`accepted=true`/`git_updated=false`，队列仍 `verifying`。`finish_verification` 对 GitParentsOnly 自报通过仍 `GitTreeVerificationUnavailable`。不改现有 `accept`/`consume`/`record-acceptance`、不写 049、不更新 ref，不勾选 6.3。
- G-7 双 Attempt 仓库闭环证据：`two_attempts_close_the_repository_loop_with_conflict_rebuild_and_combination` 与 `bod repository` CLI `queue_cli_two_attempts_share_contract_then_serial_rebuild` 用两份真实 Git 候选走现有生产入口。同一 `api-schema` 后到 `BOD_MERGE_SHARED_CONFLICT`；FIFO 在队首 verifying 时后到 `StateConflict`；先到者走树核对、D5 组合（`merge_combination` 绑定真实双亲）、核销、expected-old 更新、独立接受与消费；消费后声明继续占用；主干已前进的后到者 `NeedsRebuild`，重建后新请求可认领且双亲为「新主干 + 原候选」。不是两个 Agent 执行进程，不升 G-7 implemented，不勾选 6.3。

## Workflow follow-up

- 评审通过后归档本 Change，把 4 份 delta 同步到 `openspec/specs/`；归档前不把影响分析或多 Agent 合并标为 Supported。
- P4—P7 以新 Change 承接，不修改本 Change 的历史约定。
