# Design: P3 变更与有效协作

## Context

动机见 `proposal.md`；P1 提供单执行者与隔离工作区，P2 提供接续与负责人切换。P3 只解决「同一规格变化下多个工作包如何共享基线并有效集成」（§26—27、§21.11—12）。

## Goals / Non-Goals

- 目标：一个共享接口变化能定位受影响组件与任务、生成有限重验，并在真实提交组合上完成集成接受。
- 目标：共享 Agent 不串会话，默认扁平协作不强制管理层，计划由宿主确定性校验后形成不可变图修订。
- 非目标：第二运行时接续之外的能力扩张、CI 制品/环境发布、团队权限与 Catalog、远程与移动、容量引擎迁移。
- 非目标：完整静态/语义分析全仓库；初期优先接口、迁移、公共配置与明确规格关系。

## P3 仓库登记基础的复杂度准入（2026-11-28）

仓库字符串 ID 不作为物理身份。`RepositoryObservation::capture` 在写事务外运行已有只读 Git 配置解析公共目录，然后打开目录并保留句柄。Windows 使用卷序列号与文件索引；Unix 使用 dev/ino。公共目录诊断复用此身份比较，真实 worktree 归一、clone 分离；同路径换目录会改变观察身份。拒绝仅凭远端 URL、路径字符串或 Agent 填写 UUID 确认仓库。

Windows 定向依赖 `windows-sys = 0.61.2`（仅 `Win32_Storage_FileSystem`，包含其必需的 Foundation feature；MSRV 1.71，MIT OR Apache-2.0，无 peer 依赖），由 bod-app 持有，bod-core 仍零外部依赖。该版本及 windows-link 已存在 Cargo.lock，本轮只增加直接依赖关系；未新增运行时。原因：std 的 Windows 卷号/文件号接口尚未稳定，目录句柄查询需 Win32 API；否决路径比较与自写 ABI 结构体。沿用已有版本避免无关升级，兼容状态由 Windows/Linux 实测确定，不扩展平台支持承诺。

迁移 042 只追加两表与不可变 trigger，不改历史脚本。登记绑定 company/project/repository ID、原公共目录及本机文件系统身份；同物理身份在同库中不能重新注册为另一 ID，撤销后也不能自动复用。登记与撤销均在 BEGIN IMMEDIATE 内读当前 StageFacts，复用 `access_record(ManageScope)` 检查项目可见性及范围授权，业务事实与脱敏审计同事务提交；重放仍重读权限。登记不是 Grant，不派生执行或接受权限。主体来自未来宿主认证上下文，本存储方法不认证调用者。审计失败整事务回滚；拒绝结果只保留审计。存储/授权装配失败传播错误，不伪造业务成功。

旧队列不回填：未登记 ID 核查为 NotRegistered。登记与撤销只追加，崩溃前未提交则无记录，提交后重启读回原绑定/撤销；恢复旧备份不得据此自动恢复生产权限。当前没有自动重新绑定、解除撤销或跨宿主搬迁接口，恢复需未来独立复核。

限制与接线归属：本机卷号/文件号可在删除后重用，跨宿主也可能碰撞；保留观察句柄只覆盖该观察的生命周期。登记前观察至提交之间、登记核查至后续 Git 操作之间均有外部修改窗口；路径/junction/symlink 变化、文件系统不保证稳定文件号、备份恢复或重建宿主均不得据此推断永久可信身份。因此 `Matched` 仅为本次观察结果，生产 merge 仍保持拒绝；队列与登记的不可变关联、生产认证入口、出站授权与撤销复核、Git 生效时身份保护、actual-tree 验证和 expected-old 更新统一由任务 6.3 继续闭环。此基础不改变原始合并队列存储接口的调用方信任边界，不把旧队列认领升级为生产执行。

## Decisions

1. **规格以 Git 文件为准。** OpenSpec 文档按 Change 组织，bod 保存确定修订与映射；tasks.md 勾选是进度投影，不是验收证据（§26.2、§26.6）。
2. **稳定任务 ID。** task-map 保存稳定 ID、来源路径、锚点、指纹与匹配状态；无法唯一匹配进入 Unresolved 并人工确认，不按行号自动绑定（§26.3）。
3. **工作包按可验证输出划分。** 先按契约/模块/验证边界拆包，再按能力和 Profile 建议分配；不按 Agent 数量或 tasks.md 行数机械平均（§26.4）。
4. **PlanProposal 与 PlanRevision 分离。** 顾问只交提案，已委任负责人在 Grant 内提交安排；宿主校验无环、需求/场景映射、共享资源冲突与权限后形成不可变图修订（§26.9）。
5. **依赖边分确定性。** requires/implements/verifies/built_from/deployed_to 等显式边与 Agent 推测边分别记录来源和置信；「未找到依赖」不表示无影响（§21.11）。
6. **选择性重验有界。** 先按确定边计算候选，再按需分析语义；经授权策略或人工接受后创建有限重验工作，去重键关联变更与评估修订，限制循环（§21.12）。
7. **合并队列串行化共享生效点。** 工作包在独立 worktree 生成候选，契约工作包先行；合并前在最新目标上重建候选并重新验证，带 expected target commit 更新 ref（§27.3、§25.12 计划）。
8. **默认扁平。** 按依赖通信而非组织汇报关系；普通答疑按职责路由，改变需求/权限/验收的答案走各自修订流程（§7、§26.8）。

## 队列与仓库登记绑定（2026-11-28）

迁移 043 追加 `merge_repository_bindings`，以 (company, request) 唯一关联既有不可变仓库登记，保存 project、提交主体 ID/类别和绑定时间。不额外建立仓库版本表：042 的登记不能改写或重用，撤销只追加，原登记主键就是确定绑定；未来若引入重新登记或迁移宿主，必须另立显式修订流程。无新增依赖、运行时或 crate，复杂度限于同一 SQLite 的关联表及两个命令方法。

`enqueue_registered_merge` / `claim_registered_merge` 只供已认证宿主上下文调用。新请求要求 project 范围的当前 Dispatch 授权，并复用 `access_record`，不从 ManageScope、仓库登记或 Profile 推导分派权。认领还重读原提交主体的当前分派授权，不能由仍有权限的认领者绕过提交者撤权；此处的分派仅指排队验证，绝不授权更新 Git ref 或接受成果。

写入边界为 BEGIN IMMEDIATE：授权事实、登记/撤销、观察身份匹配、原请求内容/提交主体和版本条件均在同一事务核对。队列、共享声明、绑定与成功审计同时提交；绑定或审计错误全部回滚。业务拒绝只追加脱敏审计，不推进队列，不写目标观察。排队内容重放仍复核当前授权与登记，不能用新主体接管旧请求 ID。旧队列无绑定时不接受补绑，也不能通过该认领入口消费；原底层存储认领仅处理无绑定行，以防绕过新入口消费已绑定行，但它仍是模型/基础存取 API，不是生产执行入口。

绑定后禁止修改队列身份列和原共享声明；数据库还在 INSERT 前阻止 REPLACE 覆盖绑定、已绑定队列、登记或撤销记录。原因是 SQLite REPLACE 并非 UPDATE，其隐式 DELETE 在默认递归触发配置下也不能靠已有删除 trigger 兜住。保护在新迁移追加，不改写历史迁移校验和。共享声明被冻结不表示声明已完整覆盖真实 diff；这一点仍由实际候选构建与契约分析补齐。

入队/认领在写事务外对登记公共目录做 `cat-file -t`（`--no-lazy-fetch --no-replace-objects`）：候选、基线目标与认领时的 `target_head` 必须是仓库内已有的 commit。缺对象与 blob/tree/tag 分开拒绝，不把形状合法的 SHA 写入队列。Git 读取失败（无法启动进程）按存储错误传播，不伪装成业务拒绝。对象存在仍不是合并树、测试证据或 ref 更新。授权、登记身份与旧无绑定治理优先于对象核验，避免用缺对象掩盖撤权或身份不匹配。

认领时 `target_head` 必须等于该请求登记的 `base_target`。不等则 `NeedsRebuild`：不进入 verifying、不写目标观察、不推进版本。043 禁止改写已绑定行的 `candidate_head`/`base_target`，036 的状态也只有 queued/verifying/rejected；把旧组合标成 verifying 就是沿用旧组合。重建后的候选须作为新请求入队。此拒绝不自动跳过队首，也不自动把旧请求标 rejected。

`inspect_claimed_merge` 把内存队列的 `begin_git_verification` 接到已认领持久项：Git 读取仍在写事务外对登记公共目录做 `--no-lazy-fetch --no-replace-objects cat-file`，解析合并提交有序双亲；事务内复核 Dispatch、登记身份、绑定、提交者授权，且仅接受 `state=verifying`、版本一致、`claimed_target == base_target == parent[0]` 且 `candidate_head == parent[1]` 的组合。通过则按 `(company, request, queue_version)` 落不可变检查行，同 merge commit 重放，不同 merge commit 冲突。未认领不得检查。双亲匹配只是观察，票据不能核销，不写验证记录或接受，不更新 ref。`xtask merge-inspect` 仍只用内存队列。

`check_claimed_merge_tree` 在已检查双亲的认领项上核对可信合并树：写事务外对同一公共目录跑 `git merge-tree --write-tree <target> <candidate>`（写出 tree 对象，不更新 ref），与 `merge^{tree}` 比较。未检查双亲 `NeedInspection`，内容冲突 `TreeConflict` 且不落行，双亲正确但树只含目标内容 `TreeMismatch`。通过则按 `(company, request, queue_version)` 落不可变核对行，同 merge commit 重放，不同 merge commit `TreeCheckConflict`。库约束要求已有 inspection、verifying 绑定，且 `merge_tree = computed_tree`。树匹配仍不是验证通过或接受；内存队列 `finish_verification` 对 GitParentsOnly 票据继续 `GitTreeVerificationUnavailable`。

`verify_claimed_merge_host` 在已核对树的认领项上执行宿主命令。第一段写事务只复核 Dispatch、登记身份、绑定、提交者授权、`verifying` 版本与 tree-check 行：未核对树 `NeedTreeCheck`，同 merge+命令摘要重放且不创建 worktree，不同命令摘要 `HostCheckConflict`。Ready 才在事务外对公共目录 `worktree add --detach` 到合并提交，用 `delivery_verification::run_check` 在该目录执行命令（清 GIT_DIR，不走 `execute_verification` / `verification_records` / CAS）。任一条非 0 或超时 `HostCheckFailed` 且不落行。通过则按 `(company, request, queue_version)` 落不可变 `command_digest`/`result_digest`。库约束要求已有 tree-check、verifying 绑定且 merge_commit 相同。命令通过仍不是验证通过或接受。

`update_claimed_merge_ref` 在已核对宿主命令的认领项上做 expected-old 更新。第一段写事务复核 Dispatch、登记身份、绑定、提交者授权、`verifying` 版本与 host-check 行，并从队列读 `target_ref` 与 `claimed_target`（须等于 `base_target`）：未核对宿主命令 `NeedHostCheck`，同 merge+expected_old 重放且不再执行 `update-ref`，不同 merge `HostCheckConflict`。Ready 才在事务外对公共目录 `git update-ref --no-deref <ref> <merge> <expected_old>`。符号引用 `SymbolicTargetRef`，当前值既不是 expected-old 也不是 merge `TargetMoved`，均不落行。当前已是 merge 视为崩溃后补记（AlreadyAtNew）并落行。通过则按 `(company, request, queue_version)` 落不可变 `expected_old`/`new_commit`。库约束要求已有 host-check、verifying 绑定、`claimed_target = base_target = expected_old` 且 `new_commit` 与 host-check 的 merge 相同。JSON `git_updated=true`，`verified=false`/`accepted=false`。不改队列状态。

`accept_claimed_merge` 在已按 expected-old 更新目标 ref 的认领项上做独立接受。授权走 `access_record(Accept)`，Dispatch 不能接受。第一段写事务复核 Accept、登记身份、绑定、`verifying` 版本与 ref-update 行：未更新 ref `NeedRefUpdate`，同 merge 重放且不再读 Git，不同 merge `AcceptConflict`。Ready 才在事务外只读观察目标 ref，当前值必须等于已落证的 `new_commit`，否则 `TargetMoved`/`SymbolicTargetRef` 且不落行。通过则按 `(company, request, queue_version)` 落不可变 `expected_old`/`new_commit`/`merge_commit`。库约束要求已有 ref-update、verifying 绑定，且 `merge_commit = new_commit`。JSON `accepted=true`，`verified=false`/`git_updated=false`。不改队列状态、不写 `verification_records` 或 D5 `acceptances`。

`consume_claimed_merge` 在已独立接受的认领项上做生产队列消费。授权同样走 `access_record(Accept)`，Dispatch 不能消费。036 CHECK 只有 queued/verifying/rejected，UNIQUE `merge_queue_one_verifying` 在 verifying 时占住队首，不能 ALTER CHECK 或 DROP INDEX。消费先按 `(company, request, queue_version)` 落不可变 `merge_queue_consumptions`（须已有 acceptance、verifying 绑定，且 merge 一致），再把队列标 `rejected` + `rejection_reason='consumed'` 以释放 FIFO。该哨兵不是验证失败：成功事实在消费表，CLI 投影 `state=consumed`。已接受声明继续占用（对应内存队列 `accepted_claims`）。未接受 `NeedAcceptance`，同 merge 重放，不同 merge `ConsumeConflict`。Ready 才只读核对当前目标 ref 仍等于已落证 `new_commit`。JSON `consumed=true`/`accepted=true`，`verified=false`/`git_updated=false`。不写 `verification_records` 或 D5 `acceptances`，不核销内存队列票据。

`rebuild_stale_merge` 在目标已前进的绑定项上显式重建。授权走 `access_record(Dispatch)`。036 不能新增 `rebuilding` 状态，043 不能改写绑定行的 `candidate_head`/`base_target`，故重建必须新请求入队。第一段写事务复核 Dispatch、登记身份、绑定、提交者授权、queued|verifying 版本：未前进的判定留到 Git 观察，已接受 `AlreadyAccepted`，同新请求同 merge 重放，不同新请求 `RebuildConflict`。Ready 才在事务外观察目标 ref，当前值等于登记基线则 `NotStale` 且不落行；否则 `merge-tree --write-tree <new_base> <candidate>`，冲突 `TreeConflict` 且保留旧项，清洁则 `commit-tree -p new_base -p candidate`（`user.name=bod-rebuild`），不更新 ref。通过则按 `(company, source_request, source_version)` 落不可变 `merge_queue_rebuilds`，将旧项标 `rejected` + `rejection_reason='rebuilt'` 以释放 FIFO 与共享声明（与 consumed 不同），再入队新请求并复制声明、绑定与计划来源。JSON `rebuilt=true`，`verified=false`/`accepted=false`/`git_updated=false`。不自动认领、检查、接受或消费。

`record_claimed_merge_verification` 在已核对宿主命令且有计划来源的认领项上写入 D5 验证记录。授权走 `access_record(Dispatch)`。第一段写事务复核 Dispatch、登记身份、绑定、提交者授权、`verifying` 版本、计划来源与 host-check 行：SHA 入队 `UnplannedRequest`，未核对宿主命令 `NeedHostCheck`，同 merge+command_digest 重放且不创建 worktree，不同命令摘要 `HostCheckConflict`。Ready 才在事务外对公共目录 `worktree add --detach` 到合并提交，用 `execute_verification` 在该目录执行命令并落 CAS。任一条非 0、超时、commit 不符或回执范围不符 `VerificationFailed` 且不落行。通过则登记 `git-{merge_commit}` 外部修订（locator `git:{common}#{merge}`，digest `sha256(git-commit:{merge})`，produced_by 取计划候选），复制 039 的工作包/规则/环境并写入 merge_combination，推进 `Pending→Verifying→Verified/NeedsRevision`，再按 `(company, request, queue_version)` 落不可变指针（record_id/revision_id/report_digest/cas_digest；结论读 `verification_records.state`，表内不存 verified 布尔）。库约束要求已有 host-check、verifying 绑定、计划来源，且指针对应的验证记录存在。独立验证（报告主体 ≠ produced_by）才 Verified，否则 NeedsRevision 仍落行。JSON `verified` 仅 Verified 为真。不改队列、不写 D5 `acceptances`、不更新 ref。

`record_claimed_merge_acceptance` 在已 D5 验证通过的认领项上写入 D5 `acceptances`。授权走 `access_record(Accept)`，Dispatch 不能接受。单写事务复核 Accept、登记身份、绑定、提交者 Dispatch、`verifying` 版本与 054 行：缺 054 `NeedVerification`，054 merge/revision 不符 `ArtifactAcceptConflict`，`verification_records.state` 不是 verified `NeedVerified`，同 merge+revision 重放。不执行 Git、不打开 CAS。Ready 才内联 `decide_acceptance`（默认高风险策略）、`insert_acceptance` 与 `cas_accepted_revision`；不调用自开事务的 `artifact_acceptance::accept`。acceptance_id 为 `acc-{revision_id}`。User 显式接受为 `Accepted`；Agent 高风险 `RequiresHuman` 且零写入；Agent 等于 produced_by 为 `SelfApproval`。已有同 revision 的 D5 接受则复用并在指针已指向该修订时跳过 CAS。再按 `(company, request, queue_version)` 落不可变指针（merge/revision/acceptance_id；结论读 `acceptances.decision`，表内不存 accepted 布尔）。库约束要求已有 054、verifying 绑定、计划来源，且 `acceptances.decision` 为 accepted/auto_accepted。JSON `accepted=true`/`verified=true`/`git_updated=false`，队列仍 verifying。不写 `merge_queue_acceptances`、不消费、不更新 ref、不核销内存队列票据。

`redeem_claimed_merge_ticket` 在已 D5 接受的认领项上核销内存队列 Git 票据。授权走 `access_record(Accept)`，Dispatch 不能核销。第一段写事务复核 Accept、登记身份、绑定、提交者 Dispatch、`verifying` 版本与 055 行：缺 055 `NeedArtifactAcceptance`，不同 merge `TicketRedeemConflict`，同 merge 重放且不再跑 Git。Ready 才在事务外核对双亲、`merge-tree --write-tree` 与当前目标 ref（须仍等于认领时 `claimed_target`），再重建过程内 `MergeQueue`：`begin_git_verification` + `finish_git_verification`，命令取自 047 `command_digest`，不是调用方自报 Passed。主干已前进 `TargetMoved`，伪造目标树 `TreeMismatch`，均不落行。通过则按 `(company, request, queue_version)` 落不可变 `merge_queue_ticket_redemptions`（merge/command_digest/combination；combination 必须等于 merge）。库约束要求已有 055、host-check、verifying 绑定。JSON `status=ticket_redeemed` 且 `redeemed=true`/`verified=true`/`accepted=true`/`git_updated=false`，队列仍 verifying。`finish_verification` 对 GitParentsOnly 的自报通过继续 `GitTreeVerificationUnavailable`。不写 `merge_queue_acceptances`、不消费、不更新 ref。`xtask merge-inspect` 仍只用内存队列。

内部拒绝结果也不得未经对象可见性处理直接暴露为网络接口。目录观察和目标 commit 在事务外取得，只用于当前核查，不证明后续现场不变。操作生效点的目录替换窗口、备份恢复/跨宿主复核均由 6.3 后续完成。内存队列 Git 票据核销已接到 055 之后的 `redeem` 入口。G-7 双 Attempt 闭环已用现有生产入口串起来：同一公共 schema 后到冲突、FIFO 不得插队、D5 `merge_combination` 绑定真实双亲、核销后再 expected-old 更新、消费后声明继续占用、主干前进须重建；`two_attempts_close_the_repository_loop_with_conflict_rebuild_and_combination` 与 `bod repository` CLI 对两份真实候选走同一路径。这不是两个 Agent 执行进程，也不是 HTTP 写入口或跨宿主身份，门禁保持 planned。外部操作结果未知时仍须对账，不允许靠队列认领状态宣告交付完成。

`retire_unbound_merge` 显式撤回仍占 FIFO 或共享声明的历史无绑定项。授权走 `access_record(ManageScope)`，Dispatch 不能撤回，已绑定项 `HasBinding`。仓库若已登记则必须属于当前项目，未登记的自由文本仓库标识仍可撤回同 ID 占用。同 merge 版本同原因重放且不再改队列，不同原因 `WithdrawalConflict`。旧存储接口已标 rejected 且无治理行则 `AlreadyRejected`，不回填。通过则按 `(company, request, queue_version)` 落不可变 `prior_state`/`reason`，并将队列标 `rejected`、版本 +1，从而释放队首与声明占用。JSON `retired=true`，`verified=false`/`accepted=false`/`git_updated=false`。不补绑、不写 Git、不写 `verification_records` 或 D5 `acceptances`。不能为了新请求可认领而猜测旧请求已失效。

`record_plan_revision` 把已形成的 `PlanRevision` 作为事实落入 `plan_revisions` / `plan_revision_items` / `plan_revision_claims`。授权走 `access_record(ManageScope)`。不调用 `revise()`，不重跑图准入，不持久化需求或边。`accepted_by` 取自宿主认证主体。同 `revision_id` 同摘要/项/声明重放，不同内容 `PlanConflict`。Dispatch 不能登记计划。

`enqueue_planned_merge` 从计划项取 claims、从候选修订 `artifact_revisions.storage_ref` 按 `git:` 前缀与 `#commit` 后缀派生 `candidate_head`，并要求 039 绑定的 `work_package_revision` 等于计划项。`target_ref` / `base_target` 仍是观察值。缺计划 `NeedPlan`，缺候选 `NeedCandidate`，定位符无法解析为 git commit `CandidateMismatch`，工作包不符 `PackageMismatch`。调用方 SHA 入队不得升级为计划来源（`UnplannedRequest`）。同请求不同计划/包/候选 `PlanSourceConflict`。旧 `enqueue` 保留。claim/inspect/host-check/accept/consume 仍不要求计划来源；D5 验证记录要求计划来源。

## Risks / Trade-offs

CLI 登记/撤销已按 ADR-0009-B 接入 `bod repository register/revoke`。必填显式库、公司、项目、仓库 ID，register 额外必填现场路径，revoke 不依赖现场存在。沿用本机账户主体，不接受自报主体，成员和 ManageScope 仍由当前库检查；不存在库不自动创建，已有库沿用宿主迁移机制。成功 JSON 的 `git_updated=false` 明确表达这只是登记/撤销。此入口不创建执行或授权，也不代表多用户认证。队列入队/认领 CLI 和 Git 操作仍属于后续待接线项；真实二进制证据见 `reviews/p3-repository-cli-review.md`。

- [映射维护超过重验收益] → 初期只映射明确规格/接口/配置关系，用实际漏项与返工数据校准支持格式（§1.6）。
- [推测边被当事实] → 推测关系带依据与置信，不能直接改变接受状态；显示 unknown 不自动清空。
- [集成组合不一致] → 合并前重建候选验证，使用实际 commit 组合证据，不沿用候选分支绿灯（§21.9）。
- [共享 Agent 串会话] → 资源键含 Company/Project/委任身份，Agent 全局并发另行约束（§9.10）。

## Migration Plan

追加 spec_bindings、task_mappings、impact_assessments、merge_requests/merge_evidence 与 revalidation_plans 表和事件。历史 Change 无稳定映射时标 Unresolved，由规格负责人确认后再绑定；不自动按文本行号猜测。回滚保留已有 P0—P2 数据与工作区，合并队列停止新合并但不清空候选。

## Open Questions

- 首批接入的真实项目接口样本由试点确定；不影响依赖边分类与重验门禁。
- 协作建议的呈现方式可在工作台调整，但提案/安排权限边界与任务映射身份属于规格，不在本层变动。

## 归档评审整改：入口与失败边界（2026-11-25）

`xtask archive-plan` 只从工作区 delta 解析共享需求和串行顺序；不检查集成接受、不写入、不执行归档。它不能满足 1.5 / 6.2 的实际协调入口要求。

实际入口的最小契约：接收已持久登记的集成接受与一致性检查引用，并绑定当前 Change、规格和目标基线摘要；执行前再次核对，过期或缺失即拒绝，不能接收 CLI 自报的 `passed`。所有归档执行者共享跨进程互斥；竞争失败返回稳定忙状态，不按过期时间自动窃取活锁。同步过程须先在隔离暂存区计算并校验完整结果，提交阶段记录可恢复日志和前后摘要；中断后只允许按日志完成或恢复，遇到现场与预期不符则阻塞人工核查，不能覆盖并发编辑。多个共享 requirement 的 Change 必须串行重新基于前一结果计算；直接使用 Git 文本无冲突不算通过。路径和软链接必须限制在声明的规格及归档根目录内。

验收需在真实文件系统注入两个进程竞争、修改相同 requirement、目标中途变化、提交中断和重启恢复，核对现行规格、归档目录与恢复日志；失败时不得宣布原子成功。当前缺少可信入口、锁、事务日志及真实执行验证，因此保持 6.2 未完成；现有归档流程不因预览命令自动受保护。

### 6.2 第一刀（2026-11-29）：准入落盘，不执行归档

最小契约里「已持久登记的集成接受与一致性检查引用 + 绑定 Change/规格/基线摘要 + 执行前再核 + 拒绝 CLI 自报 passed」这一段先落地；锁、暂存、日志和规格写入仍归后续刀，不勾选 6.2。

- 生产入口：`xtask archive-admit CHANGE --evidence PATH --consistency PATH`。先把两份证据字节拷进 `openspec/changes/<name>/archive-facts/`，再 `admit`。无 `--passed`。
- 事实形状：`integration.json` 为 `{change_id, spec_digest, baseline_digest, evidence_digest}`；`consistency.json` 同形，末字段为 `report_digest`。`#[serde(deny_unknown_fields)]`，夹带 `passed` 即拒。证据文件是副本，摘要对副本重算，不解析为通过结论。
- `spec_digest` 是 Change `specs/` 树（排序路径 + 内容、长度前缀）的 sha256；`baseline_digest` 是仓库 `openspec/specs/` 同样算法。准入时按活树重算，与登记不一致则 `Stale`，不写 `admission.json`。
- `admission.json` 只绑定上述摘要，不含 `admitted`/`executed`/`passed`。API 上 `executed` 恒为 false；本刀不写现行规格。
- 证据在工作区文件，不加 057，不进公司 SQLite。路径：Change 名仅 `[a-z0-9-]+`，canonicalize 后父目录必须是 `openspec/changes`。软链接逃逸用例若要跨平台特权则留到锁/写入刀。
- 同证据重放返回原登记，不同内容拒绝覆盖。`plan_archive` 仍接受调用方自报布尔，那是 1.5 的洞，生产入口不走它。

### 6.2 第二刀（2026-11-29）：跨进程互斥 + 隔离暂存，不提交

「所有归档执行者共享跨进程互斥；竞争失败返回稳定忙状态，不按过期时间自动窃取活锁」与「先在隔离暂存区计算并校验完整结果」落地。提交日志、写入现行规格、崩溃恢复仍归后续刀，不勾选 6.2。

- 锁：`openspec/.archive.lock` 上的操作系统句柄锁。Windows 以 `share_mode(0)` 独占打开；Unix 对同一文件 `flock(LOCK_EX|LOCK_NB)`。句柄关闭或进程退出由内核释放。`ArchiveLock` 没有过期字段，没有 steal/recover 入口，等待一段时间不得夺走活锁。竞争返回 `BOD_ARCHIVE_BUSY`。
- 不得复制 `claim_concurrency` 的租约过期恢复：那是队列处理权，不是归档生效点。
- 生产入口：`xtask archive-stage CHANGE`。持锁后再次 `admit`（活树与证据副本再核），把 `openspec/specs` 拷进 `openspec/.archive-staging/<name>/result/`，再把 Change 中尚未出现在基线的规格文件加入候选树。结果摘要写入 `staging.json`（无 `passed`/`executed`/`committed`）。
- 现行 `openspec/specs` 字节不变。基线已有同路径文件时拒绝 `BOD_ARCHIVE_TARGET_EXISTS`，本刀不把 OpenSpec MODIFIED delta 当成完整规格覆盖上去。
- 同摘要重放返回原暂存；不同内容拒绝覆盖。锁在命令结束时释放，暂存树留在磁盘供提交刀使用，提交仍必须重新取锁并再核 `before_digest`。

### 6.2 第三刀（2026-11-29）：可恢复日志 + 写入现行规格，不迁 Change

「提交阶段记录可恢复日志和前后摘要；中断后只允许按日志完成或恢复，遇到现场与预期不符则阻塞人工核查，不能覆盖并发编辑」与「多个共享 requirement 的 Change 必须串行重新基于前一结果计算」落地到不重叠 ADDED。Change 目录迁入 `changes/archive/`、OpenSpec MODIFIED 覆盖合并、双进程换名中途注入仍归后续刀，不勾选 6.2。

- 生产入口：`xtask archive-commit CHANGE`。无 `--passed`。持锁后先收口 `.archive-commit.json` 里的在途提交（含其他 Change 已 `prepared`/`swapping` 的项），再 `admit` 并核对暂存 `before_digest` 与活树。
- 日志：`openspec/.archive-commit.json` 为 `{change_id, spec_digest, before_digest, after_digest, staged_digest, phase}`，`phase` 为 `prepared` / `swapping` / `committed`，`deny_unknown_fields`。先把暂存结果写成完整 `specs.next` 并核对摘要，再记 `prepared`；换名前记 `swapping`；`specs→specs.prev`、`specs.next→specs` 成功且活树等于 `after_digest` 才记 `committed`。
- 恢复：活树等于 `after` 则补记完成并清理 `specs.prev`/`specs.next`；等于 `before` 则按暂存重写 `specs.next` 再换名；`specs` 缺失且 `prev==before` 且 `next==after` 则补上后一次换名。两者都不等于则 `BOD_ARCHIVE_SITE_MISMATCH`，不改写现场。无日志却有孤立 `specs.next`、或 `specs` 缺失且不能从 `prev` 还原，同样人工阻塞。
- 串行：两份不重叠 ADDED 可先后对同一基线暂存；第一份提交后第二份因 `before_digest` 过期 `Stale`。同一证据字节在 Change 规格树未变、仅基线前进时重绑 `baseline_digest`，过期暂存丢弃后按新活树重算。同路径仍是 `BOD_ARCHIVE_TARGET_EXISTS`。
- 成功类型 `CommitRecord` 的 `executed`/`committed` 恒为 true；准入与暂存记录仍恒为 false。不调用 OpenSpec CLI，不加 057。Change 仍留在 `openspec/changes/<name>/`。

### 6.2 第四刀（2026-11-29）：同锁同日志迁入 archive/，不合并 MODIFIED

规格写入之后把 Change 目录迁入 `openspec/changes/archive/<name>/`。OpenSpec MODIFIED 覆盖合并、双进程换名中途注入仍归后续刀，不勾选 6.2。

- 仍走 `xtask archive-commit CHANGE`。无 `--passed`。目的地是 `changes/archive/<name>`，日志增加 `archived_as`（本刀等于 `change_id`），不按墙上时钟加日期前缀，恢复才能按日志找到目录。
- 相位：`prepared → swapping → moving → committed`。`moving` 表示现行规格已是 `after_digest`，Change 尚未（或正在）换名。源目录换到目的地之后才写 `committed`。`executed`/`committed` 仍只在成功类型上为真。
- 换规格之前若目的地已存在，返回 `BOD_ARCHIVE_TARGET_EXISTS`，现行规格与源目录都不动。恢复时源在目的不在则补迁；目的在源不在则视为已迁；两边都在或两边都不在则 `BOD_ARCHIVE_SITE_MISMATCH`。
- 名称 `archive` 是归档根，`resolve_change` 直接 `PathEscape`，避免把 `changes/archive` 当成一份 Change 整树搬走。
- 不调用 OpenSpec CLI，不加 057，同路径仍是 `BOD_ARCHIVE_TARGET_EXISTS`。

### 6.2 第五刀（2026-11-29）：同路径按需求块合成完整规格再暂存

OpenSpec 归档是按 `### Requirement:` 标题做整块追加、替换或删除，不是用 delta 文件覆盖现行 `spec.md`。双进程换名中途注入仍归后续刀，不勾选 6.2。

- 仍走 `xtask archive-stage CHANGE`。无 `--passed`。持锁、重核准入、把基线拷进隔离结果这些不变。
- 同路径且 delta 含 `## ADDED|MODIFIED|REMOVED Requirements` 时，在暂存结果上合成完整规格，次序为 REMOVED → MODIFIED → ADDED。标题键与 `openspec_integration` 的 `requirement_id` 同算法（小写、空白折叠）。现行规格无该标题则 `BOD_ARCHIVE_REQUIREMENT_MISSING`；ADDED 撞名则 `BOD_ARCHIVE_REQUIREMENT_EXISTS`。
- 同路径但没有任何增量段落：仍 `BOD_ARCHIVE_TARGET_EXISTS`，避免把无节文件当完整规格盖上去。
- 新能力（基线无该路径）且没有 MODIFIED/REMOVED 标题：写成 `# <capability> Specification` + 可选 Purpose + `## Requirements` + ADDED 需求块。
- `## RENAMED Requirements` 本刀不实现，返回 `BOD_ARCHIVE_UNSUPPORTED_DELTA`。共享需求的两个 Change 仍串行：先提交者前进基线，后者 `Stale` 后重绑。
- 不调用 OpenSpec CLI，不加 057。`executed`/`committed` 在暂存记录上仍恒假。

### 6.2 第六刀（2026-11-29）：双进程换名中途注入

归档锁只串行化归档执行者，不锁 `openspec/specs` 目录本身。`specs→specs.prev` 与 `specs.next→specs` 之间若第二进程写入第三份规格树，换名不得覆盖、不得宣布原子成功。本刀勾选 6.2；6.4 出口评审仍开。

- 生产路径：`apply_swap` 第一次换名之后若 `specs` 已存在，或第二次换名因目标存在而失败，返回 `BOD_ARCHIVE_SITE_MISMATCH`。不删注入树，不把 `specs.next` 盖上去，Change 不迁入 archive。日志停在 `swapping`。
- 验收用 cargo 测试二进制再入（与锁用例同一模式），不调用 OpenSpec CLI。进程 A 停在第一次换名之后仍持锁：进程 B 的 `commit` 为 `BOD_ARCHIVE_BUSY`；进程 B 写入第三份 `specs` 后 A 恢复则 `SITE_MISMATCH`，现场是注入内容。无注入时 A 恢复后完成换名与迁入。
- 不按过期窃取活锁，不加 057。

### 6.4 出口中期评审（2026-11-29）

6.4 是再评审，不是新功能切片。本刀记录中期结论，不勾选 6.4。

- 6.2 已接通（准入、锁、暂存、需求块合成、可恢复换名、Change 迁入、双进程换名中途注入）。
- 6.3 仍开：G-7 缺两个 Agent 执行进程、HTTP 写入口、跨宿主身份。生产 CLI 与双 Attempt 仓库闭环不是勾选 6.3 的充分条件。
- 「两条生产入口及证据到位」因此不成立，6.4 保持未勾。
- 第二条禁令当场冻结：多 Agent 并行、跨语言、强隔离不得因归档或 6.2 完成升为 Supported。G-7 保持 planned。支持矩阵 §9 保持 0 行 Supported。G-29 implemented 仍只覆盖协作隔离。
- G-7 剩余缺口不再包含 6.2。不调用 OpenSpec CLI，不加 057，不勾选 6.3。
- 现行结论见 `reviews/p3-six-four-rereview.md`。终评等 6.3 诚实完成后进行。

### 6.3 收窄勾选（2026-11-29）

6.3 原文已由 `bod repository` 生产入口兑现。三条曾绑在本项上的 G-7 剩余缺口按 D27 三问拆开，本刀勾选 6.3。

- HTTP 写入口：规格未承诺。ADR-0009-B 裁定写入走 CLI、HTTP 只读。6.3 的写入口是 `bod repository`，不是 `POST`。
- 跨宿主身份：规格未承诺。本机身份是卷号/文件号，`Matched` 只是观察。跨宿主归 P6。
- 两个 Agent 执行进程：规格要求两个工作包候选，已由双 Attempt 真实 Git 闭环覆盖。进程级并发是 G-7 的证据门槛，留在 G-7 planned。
- 不升 G-7，不勾 6.4，支持矩阵 §9 保持 0 行 Supported。不调用 OpenSpec CLI，不加 057。
- 现行结论见 `reviews/p3-six-three-narrowing.md`。

### 6.4 出口终评（2026-11-29）

6.4 是再评审。两条生产入口均已诚实到位，本刀勾选 6.4。

- 6.2 归档协调：`xtask archive-admit` / `archive-stage` / `archive-commit`。
- 6.3 合并队列：`bod repository`，经 D27 收窄勾选。
- 第二条当场再锁：多 Agent 并行、跨语言、强隔离不得因本项勾选或后续归档升为 Supported。
- G-7 保持 planned。支持矩阵 §9 保持 0 行 Supported。不调用 OpenSpec CLI，不加 057。本 Change 仍未归档。
- 现行结论见 `reviews/p3-six-four-final.md`。中期快照仍见 `reviews/p3-six-four-rereview.md`。

合并队列原有 `combination_id` 是 `merge-` 加短摘要，不是实际 Git 对象 ID。现新增 `begin_git_verification`：从 Git 原始 commit 头核对目标和候选两个有序父提交，票据绑定完整合并 commit；`xtask merge-inspect` 只读调用此路径。此检查不证明树内容或测试结果正确，也不更新 ref 或接受成果；旧内部摘要路径仍存在，只能用于模型验证。后续必须在可信执行路径验证实际合并树及测试，使用 Git expected-old 原子更新，并持久记录结果。顶层 `Passed` 已要求非空、逐条通过的命令记录，但不能只凭调用方自述认定命令真实执行；实际 Git 执行、持久队列和独立验收仍未接通。

读取合并提交和父对象复用只读 Git 启动配置，同时显式传入 `--no-lazy-fetch`；缺失对象直接拒绝，不因部分克隆的 promisor 触发隐式获取。不支持该选项的 Git 会拒绝检查，不能静默降级；Git 2.53 已实测，其他版本按实际能力验证。此保护不证明仓库身份、对象来源或验证结果可信。

在上述证据链接通前，`finish_verification` 对仅检查双亲的 Git 票据的通过声明返回 `GitTreeVerificationUnavailable`，不生成合并记录。测试包含双亲正确但树只包含目标内容的伪造提交。此保护不执行或阻止外部 Git ref 更新，因此生产更新入口仍必须在更新前完成可信校验及原子检查。

内存队列在验证状态中区分模型组合与仅完成双亲检查的 Git 组合，不根据字符串形状推断来源。Git 组合的通过声明仍被拒绝；显式失败则记录拒绝并移出队首，使后续请求可继续。此失败原因由调用方提供，不构成可信验证证据，也不代表已实现合并树检查。

迁移 036 / 037 另提供持久队列基础：同一公司、仓库标识及目标 ref 下 FIFO，写事务按版本认领，验证失败可保留拒绝原因，重启可列出验证中状态供后续对账，两个子进程争取同一版本只允许一个认领。入队时同事务登记共享声明，并拒绝与待处理项重复的类型和值；拒绝项不再占用声明。声明由调用方提供，空声明不证明不存在共享修改，也没有已接受资源的持久占用。该基础尚未接入内存队列或生产入口；仓库身份由调用方提供，未解决别名或跨公司指向同一 Git 仓库的串行问题，也未绑定验证证据或执行恢复对账。验证中状态重启后不会自动重新派发或更新 ref。

持久入队以公司和请求 ID 为幂等键：输入及声明内容完全一致时返回当前状态和版本，声明顺序不影响比较；同键不同内容返回冲突，不写入或覆盖原记录。重放返回的是当前队列状态，不是验证或接受凭证。

共享声明按同公司、同仓库标识跨目标 ref 检查：不同分支修改同一共享契约时保守阻塞，而 FIFO 仍按目标 ref 排序。升级前已入队的跨 ref 冲突在认领时再次检查，任一冲突均不能认领；存储层可只读列出冲突资源、对方请求和目标 ref，也提供按版本条件撤回排队项的操作以保留原因。调用者必须先完成读取或写入授权及必要审计，目前没有生产协调入口。声明仍由调用方提供，仓库标识也尚未认证；漏报声明、仓库别名、跨公司同一物理仓库和已接受资源占用仍不能靠此解决。

迁移 038 将认领时调用方提供的完整 Git 对象 ID 与队列版本同事务保存，写入失败时回滚认领；旧版验证中记录没有该值时保持缺失。此值只是声明，不证明 ref 曾指向该提交，必须由后续可信 Git 读取和仓库身份校验核对；不因此开放自动重试、接受或 ref 更新。

`inspect_recovery_ref` 只读检查调用方提供的本地仓库中目标分支当前值，并与认领声明比较；缺快照、非验证状态、非分支 ref 和读取失败均不输出匹配结论。仓库路径尚未与持久仓库身份认证绑定，匹配仅为观察时刻的诊断，不证明验证成功、更新结果或仓库身份，不能触发重试或接受。

恢复诊断在读取前后检查目标是否为符号引用，发现时返回 `SymbolicTargetRef`，避免 `show-ref` 解引用后把间接目标误报为普通分支匹配。两次只读检查不是原子快照，期间仍可能发生替换；它不提供仓库身份认证、排他锁或更新许可。

`compare_git_common_directories` 只读解析并规范化两个路径的 Git 公共目录：同一仓库的 worktree 可识别为共享目录，独立 clone 即使来自同一远端也会判为不同目录；解析失败保持不可用。此目录观察现用于进程内候选与执行回执的匹配，但不建立受信任的持久仓库登记，也不能单独作为授权、排他锁或恢复凭据；目录被替换或迁移的情况仍需生产身份方案处理。

生产仓库登记的后续验收边界：由已认证的宿主主体在当前项目授权下登记和撤销，不从路径或调用方传入的仓库 ID 推断授权；登记与撤销需可审计，授权在实际操作前和提交事务中复核。真实仓库身份须区分同一公共目录的多个 worktree、同源独立 clone、目录替换和路径别名，并对无法稳定识别的平台或文件系统拒绝生产准入。跨公司指向同一实际仓库时必须共享生效点的串行保护且不泄漏其他公司的记录。身份观察、授权与锁的有效性必须覆盖操作生效点；操作前后两次比对不能单独消除并发替换。历史队列中的自由文本标识不自动升级为可信登记；恢复时无法证明归属则保持待核查。以上为待实施验收，不赋予现有代码新的权限或支持状态。

为复用现有授权而核对到范围缺陷：阶段判定曾只比较主体与权限，可能将项目 A 的授权用于项目 B；领域范围包含逻辑也曾允许窄范围覆盖缺少项目或 Issue 的更宽请求。现改为按目标公司、项目和 Issue 检查授权覆盖；记录与动作目标范围不一致时显式拒绝。预算和接受的辅助判定要求传入范围，真实 SQLite 事实装配用例覆盖跨项目拒绝、正确授权及撤销后重查。此修复不自动将其他未接线接口变为生产授权入口。

候选 HEAD 解析、工作区状态检查和验证命令启动统一清除宿主继承的 Git 仓库、工作树、索引和对象目录等定位变量，避免外部环境把目标仓库检查重定向到另一仓库。工作区状态检查保留实际 Git 系统配置：Windows 实测关闭系统 `core.autocrlf` 会把按该配置检出的干净 worktree 误判为修改。隔离不限制验证命令主动设置环境变量或访问其他目录，不能替代执行隔离及受信任仓库登记。

复用 P1 本地验证执行器前，增加每条命令结束后对 HEAD 的复核；若提交改变则不生成报告。另在执行前及每条命令后检查 Git 可见的跟踪文件、未忽略文件与子模块状态；检查点脏时报告不标通过，正文 v3 记录检查结果，检查失败则拒绝生成报告。这些检查不能发现被忽略文件、命令期间的临时改动或切换后恢复，也不代表 P3 的可信合并树验证和隔离执行已接通。

验证命令的 stdout、stderr 各限制为 1 MiB；任一输出超限或读取线程失败即拒绝生成报告，不把截断或部分读取当作完整摘要。输出管道等待受命令超时加一秒缓冲限制，后代持有管道时返回 `OutputDrainTimeout` 而不生成报告；最多允许 64 组输出读取任务仍在运行，耗尽时拒绝启动新验证，管道最终关闭后归还名额。超时仍只终止直接子进程，后代可能继续运行、写工作区或关闭管道后继续运行；这不是进程树终止或强隔离保证，可信执行仍需解决。

证据反查对无效 CAS 摘要显式拒绝，并核对报告摘要、候选、验证记录及正文中的规则和环境。`validate_report_content` 在写验证记录前检查 CAS 内容；首次使用和通用 `record_local_verification` 均要求预检，缺正文或内容不符时不写 Verified。内容一致不证明命令确实执行，因此 P3 的可信生产验证与全部接受入口仍未闭环。

正文校验按固定顺序解析 v2 / v3，检查项数量与正文必须对应；v3 通过报告要求 `clean-checkpoints:true`，未知版本、额外字段和无效 UTF-8 均拒绝。v2 是兼容的历史格式，没有 v3 的工作区检查点保证。

通过报告的每项检查还须有非空命令、零退出码、未超时和有效输出摘要；顶层通过标记不能遮盖正文中已记录的失败或超时。这仍是对报告内部一致性的检查，不是可信执行来源证明。

首次使用入口及通用 `record_local_verification` 要求 `execute_verification` 返回的进程内不透明回执，回执绑定报告、CAS 摘要、执行时提供的公司与项目标识及观察到的 Git 公共目录；即使报告和 CAS 内容完全相符，缺少回执或公司/项目/公共目录不一致也不能写 Verified。通用接受入口反查已记录的证据，但不要求仍持有回执。公司和项目标识由调用方提供，匹配不构成主体授权；公共目录只是在执行和候选登记时的本机观察，不能防目录替换或代表受信任持久身份。回执不持久化，也不证明验证命令受授权或隔离。重启后不能用它重新登记验证或继续首次使用接受。生产可信执行来源仍未闭环。

成果 ID 已存在时，`ensure_artifact` 在写事务中核对公司和项目，不允许跨作用域复用；交付候选同时保留登记时公司，通用验证及接受入口拒绝与候选不同公司的请求。此检查不代替主体授权，历史记录也不会自动修复。

底层外部/CAS 修订登记、验证状态推进和成果接受在各自写事务内核对成果与修订的公司归属；跨公司请求拒绝。验证状态读取、状态机推进与追加在同一写事务内完成，本地验证的开始与结束成对提交；最新状态及相关工作台、交付投影按数据库追加顺序判定，观察时间保留为事实而不决定状态先后。该作用域检查不代替主体授权。

迁移 040 为验证记录增加不可变的显式追加序号，最新状态及投影使用该序号，不依赖 `rowid` 或观察时间。历史记录按升级时数据库可见的 `rowid` 顺序一次性登记，无法证明更早数据库重建前的真实历史顺序；对异常历史仍需独立核查，不能视为自动修复。

迁移 041 在已登记修订的验证记录插入时检查修订、成果与公司一致；未登记的外部修订仍按既有路径处理。安全敏感状态读取按公司过滤，工作台及交付投影排除与已登记修订公司不一致的记录；历史异常保留供核查，不自动删除。此措施不代替调用方主体认证与授权。

`run_doctor` 增加按公司统计的历史验证作用域异常检查；异常时 Warn 且不关闭无关派发。宿主存储提供最多 500 条/页的只读明细和序号游标，调用前仍需完成公司授权；当前没有接入独立 CLI 或工作台页面，也不自动开案或修复。

交付验证与接受入口重新读取成果及不可变修订，核对公司、项目、生产者、修订归属、提交摘要与外部引用，并与候选构造时的绑定快照比较；首次使用入口也执行同样的候选检查。迁移 039 将新登记候选的原始绑定持久化并禁止修改或删除；成果、修订、绑定及初始 Pending 记录在同一事务登记，失败整体回滚。历史修订不会被猜测回填，缺记录时拒绝继续。绑定初始值仍由调用方提供；权威入队另经 `enqueue-plan` 核对该快照与已登记计划项，不把 039 单独当作计划授权。旧数据处理与候选重建仍未闭环。

验证记录要求报告署名与验证者一致并重新计算摘要；通用接受入口要求使用当前验证记录所引用的同一份报告、规则和环境，防止同提交的另一份报告借用 Verified 状态，并在接受前读取 CAS 反查正文。首次使用入口在记录前预检、记录后反查。内容一致不证明命令真实执行；可信执行来源及生产链路仍未接通。
