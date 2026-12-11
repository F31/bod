# Tasks: V1.6.1 切片 1 对齐

> 规格来源：《bod 客户端设计》切片 1 · v0.6（2026-12-02）、技术架构规格 v1.6.1 §4.8/§4.9、协作规范 v1.6.1 §二之五/§二之六。全部用例与门禁初始 `planned`，未取得真实运行读数前不得勾选；设计完成、schema 入库、测试文件存在都不是出口。能力矩阵保持 `0 Supported / 6 Unverified` 直到独立评审。

> **非目标收窄索引（2026-12-05 五项 + 2026-12-06 第六至十一项）**：以下十一项规格 MUST 经实测确认缺**产品事实源**（不是缺用例），
> 已收窄进 `proposal.md` §非目标「本切片实测断点」，不再作为待补项反复推进——2.3 ③
> 真实外发通道的「已送达」点亮（表第 1 项）、1.1 / 1.2 / 1.3 发布包级外联抓包（第 2 项）、
> 2.6 客户签收证据来源（第 3 项）、2.5 附件引用登记（第 4 项）、1.11 ① 委任到期与
> `authority_epoch` 变更（第 5 项）、2.1 ① 待决到期时间（第 6 项）、2.4 PM02 变更影响预览（第 7 项）、
> 2.6 余项四类证据来源与修订上下文栏（第 8 项）、1.4 ① 备份保留期（第 9 项）、
> 1.4 ③ 已导出副本登记（第 10 项）、1.5 ③ 到期自动复核（第 11 项）。这十一项**不阻塞**其余任务，也不因本 Change 归档而升格
> Supported。前五项实测证据见 `docs/reports/v16-slice1-alignment.md` §34，第六项见 §36，第七/八项见 §40，第九至十一项见 §42。

## 0. 规格账本前置（开工前签署）

- [x] 0.1 修订 `openspec/config.yaml` 的版本指针：权威规格改为 v1.6.1 两份文档，客户端设计改为切片 1 · v0.6；仅改指针与当前切片说明，不动十二原则、放行顺序、ADR 效力。
  - 判据：`openspec validate --all --strict` 通过；配置中不再出现 v1.5.3 / v0.3 作为「现行」口径的说明；`git diff` 显示改动只落在版本指针与切片说明段落。
  - 证据（2026-12-03，实跑）：8 处指针更新、config.yaml 6 行替换（+6/−6），改动只在注释标题、技术基线里的「当前切片」、§7 现行 Change、§8 权威来源、rules.proposal 版本词；十二原则、放行顺序、ADR-0001/0011/0012/0013 段落零改动。`openspec validate --all --strict` rc=0（27 passed）；`verify --stage P0` rc=0；配置内 v1.5.3/v0.3 命中 0。
  - 反证：若实现中发现需要改阶段约束，先停在本任务并单列修订，不在后续任务里静默改配置。

## 1. P0 — 切片 1 已承诺、代码未见

- [ ] 1.1 实现随版本发布的用途清单（九列：组件、触发条件、读取来源、字段、目的地、默认值、关闭入口、保留期限、验证方法），分别归属宿主、桌面壳、Web 资源、更新器、诊断 SDK 与子进程。
  - 判据：配置清单文件随构建版本可查；PRIV-T1 的发布包级目的地观测逐项命中清单条目；分支构建缺省不发送产品统计。
  - 出口：`verification/reports/privacy-purposes-<version>.md`（构建摘要、环境、观测边界、未知项），`xtask` 用途清单校验命令 rc=0。
  - 落地进度（2026-12-03 第二轮，未勾选）：`bod-app::purpose_manifest`，8 行 × 九列覆盖 6 归属；`validate()` 校验列完整、归属齐全、产品统计默认关闭且不含身份字段；`render_markdown()` 导出报告正文；`config::validate_purpose_manifest()` 让清单自洽成为配置生效前置。**本条出口件已补齐**：`xtask purpose-check [--check]` 已接线（`xtask/src/purpose_check.rs`），生成 `verification/reports/privacy-purposes-<version>-<os>-<arch>.md`（构建摘要 / 清单明细 / 观测边界 / 未知项；文件名带平台，避免两个平台互相覆盖或让 `--check` 在非生成平台上必红），`--check` 查报告漂移。报告不写生成时间戳，否则 `--check` 每跑必红。实测：`cargo test -p bod-app --lib purpose_manifest` **6 passed / 0 failed**；`cargo test -p xtask purpose_check` **7 passed / 0 failed**；`purpose-check` rc=0，`purpose-check --check` rc=0。
  - 本轮修正的失真：统计行关闭入口原写作 `privacy.product_analytics.enabled`（三段式，`FIELD_DOCS` 里不存在），已改为真实字段 `privacy.product_analytics_enabled`；新增用例断言关闭入口必须是 `FIELD_DOCS` 中的字段路径——写错键比没有入口更糟，用户照着改会撞上 schema 拒绝，然后以为「这个开关本来就关不掉」。
  - **未闭环**：**发布包级目的地观测未做**——当前发行包没有外联统计代码，"零发送"仅由代码路径缺席支持，不是包级抓包读数；生成的报告自身在「观测边界」「未知项」两段写明这一点，不把声明当观测。判据不满足，不勾选。

- [ ] 1.2 实现产品统计默认关闭、显式开启后可关闭、关闭时停止新事件并清理待发队列；统计队列与业务 Outbox 分开标记；认证信息不用于生成统计身份。
  - 判据：干净安装下统计发送与补发计数均为零；关闭后队列残留为零、业务 Outbox 行数不变；诊断内容入队前按允许字段提取。
  - 出口：PRIV-T1（`cargo test` 命名用例 + 包级外联读数），与业务 Outbox 的对照读数同表列出。
  - 落地进度（2026-12-03，未勾选）：`config.rs` 新增 `[privacy] product_analytics_enabled=false` / `analytics_endpoint=""`；迁移 `058_analytics_privacy.sql` 建 `analytics_settings` + `analytics_queue`（与 `outbox_deliveries` 物理分离，无主体/凭据列）；`store::analytics` 4 条用例：洁净安装全零、关闭期事件不入队、关停清队列且业务 Outbox 行数不变（dropped_count=2、sent/retry=0）、同键幂等。`cargo test -p bod-app --lib store::analytics` → **4 passed / 0 failed**；`config::tests` → **10 passed / 0 failed**。
  - **未闭环**：队列只有入队与关停清队列，**没有实际发送路径，也没有写入开关的 HTTP 设置端点**；1.3 已补只读载荷预览，见下条；"统计发送与补发为零"是库层计数读数，PRIV-T1 要求的发布包外联读数未取得。判据不满足，不勾选。

- [ ] 1.3 实现诊断上传前的载荷预览（目的地、字段、可能包含的用户材料），业务审计单独解释；第三方黑盒外联标注可观测边界。
  - 判据：预览与实际发送字段集合一致；无权字段不出现在预览、接口响应、辅助文本或通知中。
  - 出口：设置页预览截图或 DOM 断言 + 实际请求字段记录；不改判定时不产生外发。
  - 落地进度（2026-12-03，未勾选）：已新增 `bod-app::diagnostic_preview`：`prepare_diagnostic_request` 是唯一请求体组装点（category / component / outcome / duration_ms），`build_preview` 从它读字段名；目的地去掉 userinfo / query / fragment，业务审计解释、黑盒观测边界与「只读不外发」均为固定文案。`HostServer` 装配 `PrivacyConfig`，新增 `GET /api/v1/privacy/diagnostic-preview`（只读、零写入、零外发）；工作台新增「数据与连接」tab 和 SSR DOM 断言；桌面壳 `window_smoke` 的入口断言同步为四项。实测：模块 + API 用例 **5 passed / 0 failed**，前端全量 **81 passed / 0 failed**（新增 3 条），typecheck / build 通过，`window_smoke` **2 passed / 0 failed**。
  - **未闭环**：字段一致性的「实际请求」目前是 `PreparedDiagnosticRequest.body` 的请求字段记录，不是发布包抓包；没有上传按钮与实际发送路径，「不改判定时不产生外发」只由只读路径证明。发布包级外联读数未取得，不勾选。
  - 第二轮修正：`serve` 已不再硬写默认配置——新增 `bod serve --config <path>`，读入 TOML；文件不合法（含未知字段）即**拒绝启动**，不再「照默认跑」。`load_serve_config` 有 3 条用例（配置真正生效 / 未知字段拒绝 / 未给文件时用内置默认）。仍保留的口径：不给 `--config` 时是内置默认，页面上的生效值来自装配值，不宣称来自某个文件。

- [x] 1.4 实现材料处置三分开：从目标移除引用、撤销访问、删除源材料；确认前预览对其他目标、共享引用、缓存、索引、备份和已导出副本的影响，其他客户信息按权限裁剪。
  - 判据：甲引用移除后失去预览 / 搜索 / 下载，乙仍可核验；删除仅在无有效引用且满足保留条件时执行；预览中「不明」保持不明，不写成确定清除。
  - 出口：PRIV-T2（两客户夹具 + 恢复备份前后读数）。
  - 落地进度（2026-12-03，未勾选）：迁移 `059_material_disposal.sql` 建四表——`materials`（本体与保留期）、`material_references`（目标引用，UNIQUE(公司,目标,材料)）、`material_access_grants`（主体级共享访问）、`material_disposals`（处置台账，追加式）；引用与访问禁止 DELETE（只停用），台账禁止 UPDATE/DELETE。
  - 判定层 `bod-app::material_disposal`：`read_verdict` 的判定顺序本身就是三分开的实现——**先判共享访问、再判引用移除**，所以「移除引用」不会顺手达到「撤销访问」的效果；三种读面（预览 / 搜索 / 下载）共用同一组事实，不各判一套。`ImpactClearance` 四态（已清理 / 待到期 / 无法控制 / 不明），`preview()` 按动作给三份不同的影响清单，`summary()` 分开计数，`is_only_cleared()` 用来证明部分清理没有被写成全量完成。
  - 库层 `store::material_disposal`：装配时按查看者裁剪（内部成员看全部，客户协作者只看绑定客户，无权客户的名称连预览结构都不进）；「其他目标」在装配阶段就排除本次处置对象。三个写入各用一个 SAVEPOINT：no-op（已是目标状态）不写台账不写审计；**删除被门禁拒绝时写 `outcome = refused` 台账 + `decision = denied` 审计**——「试着删过但没删掉」与「从来没试过」必须能分开。删除门禁在事务内重算，不信预览。新增三个审计动作 `remove-material-reference` / `revoke-material-access` / `delete-material`。
  - 实测：`cargo test -p bod-app --lib material_disposal` → **16 passed / 0 failed**（纯逻辑 9 条 + 库层 7 条）；全量库回归 `cargo test -p bod-app --lib -- --test-threads=4` → **1763 passed / 0 failed / 2 ignored**（948.05s）；全量工作区 66 目标 → **2334 passed / 1 failed**，唯一失败是 `bod --test git_commit_source_cli` 的宿主连接抖动（2 例，与本次改动无关的既有问题，读数见报告 §10.5）。其中两客户夹具（甲 `customer-a` / 乙 `customer-b` 共用一份材料）覆盖：甲移除引用后三种读面全部关门、乙仍可核验、源材料因仍有生效引用而删除被拒；共享访问撤销与引用移除各留一条台账、互不覆盖；保留期内删除被拒、到点才执行、删除后所有路径都读不到；无权客户目标名不出现但给出条数；台账与引用改写/删除被 trigger 拒绝；缺字段与不存在的引用在动库前报错。
  - **未闭环**：① 出口要求的「恢复备份前后读数」依赖恢复路径（任务 1.5 先重放撤销/删除记录再开放读取），本条只做到备份影响项的如实标注（`backups` 表没有保留期列，库层装配出的窗口恒为未定 ⇒ 真实路径只会出「无法控制」，`PendingWindow` 目前只在纯逻辑层可达，这一点不能当成已覆盖）；③ 已导出副本仍无登记表，预览按「不明」处理而非「没有副本」。判据三条已有真实读数，但出口件缺一项，不勾选。
  - 本轮补线（2026-12-06）：② 已接四条真端点——`GET .../disposal-preview`（只读）、
    `POST .../disposals`（三动作共用一个写入口）、`GET .../disposals/{id}/receipt`、
    `POST .../recovery`；设置页新增「材料处置」区，真 WebView2 采到区、只读预览入口
    与「尚未读取预览」提示。端点用例 4 条 + 两处反证（跨材料回执、客户协作者写拦截）。
    **② 不再缺端点**，但设置页只能按材料 ID / 目标 ID 输入（本仓无材料列表端点）。
  - **本轮补 ① 的真恢复读数（2026-12-06 第四轮）**：`real_backup_restore_preserves_two_customer_boundary`
    走真路径——两客户夹具 → 真处置移除甲引用 → `create_backup`（VACUUM INTO）→
    `restore_to_new_host` 整库复制到新宿主 → 恢复前后甲乙读面对照 + 回执逐字一致 →
    在新宿主上重放台账仍守住分界。出口件「恢复备份前后读数」第一次有真备份/真恢复读数，
    不再只是库层模拟。边界由 `real_backup_restore_cannot_replay_a_disposal_made_after_the_snapshot`
    如实暴露：整库快照把台账与状态一起回退，**备份点之后**的处置无账可重放、甲重新可读——
    恢复守住边界的前提是「备份在处置之后」。    ①③经 2026-12-06 第六轮实测确认无产品事实源（`backups` 无保留期列、系统无副本追踪），
    已收窄进非目标第 9/10 项；且判据本就要求「不明保持不明」，现有实现已如实给出，收窄不收回承诺。
    **本轮勾选**：三条判据各有真读数（两客户夹具覆盖三读面、删除门禁、不明保持不明），
    出口件 PRIV-T2（两客户夹具 + 真备份恢复前后读数）齐，② 四端点已 served。读数见报告 §39 / §42。

- [x] 1.5 实现处置回执与恢复顺序：逐项列出已清理 / 待清理 / 到期处理 / 无法撤回；恢复流程先重放撤销与删除记录再开放读取，水位不可确认时限制对外读取。
  - 判据：回执四态与观测一致；恢复后撤销记录先生效，甲仍不可读、乙仍可核验；进度未明的条目保留待核对。
  - 出口：PRIV-T2 恢复路径测试 + `cargo test -p bod-app` 命名用例；审计日志只留主体、决定、时间与受控引用。
  - 落地进度（2026-12-03，未勾选）：迁移 `060_material_disposal_receipt.sql` 建三表——`material_disposal_receipts`（一次处置一条回执，`disposal_id` UNIQUE）、`material_receipt_items`（逐项：`area` / `state` / `due_at_ms` / `detail` / `redacted` / `position`）、`material_recovery_runs`（水位、重放到的位置、`reads_state`）；三表都禁 UPDATE/DELETE。
  - 回执在**处置写入时冻结**，不做事后重算：重算会随环境漂移（备份到期、缓存被清），同一次处置前后能读出两种结果，而规格要的是「重连后读回与首次一致」。`receipt_id` 由 `disposal_id` 派生，重放与重试都写不出第二条。
  - 五态映射：`Cleared`（已清理）/ `Pending`（待清理，被拒绝的处置整份停在这一态）/ `Scheduled{due_at_ms}`（到期处理，来自 `PendingWindow`）/ `Irreversible`（无法撤回，来自 `Uncontrolled`，即「知道有、管不到」）/ `Unconfirmed`（待核对，来自 `Unknown`，进度未明时保持）。观测优先于预览推导：预览说「会清掉」而实际只排了队，回执记排队。
  - 恢复：`replay_material_disposals` 在同一个 SAVEPOINT 里**全量重放**台账（幂等），再按水位决定 `reads_state`。重放不看水位——少放一条就是让撤销的读权悄悄复活；水位只决定能不能开读。水位判定保守：备份报不出水位、或台账最早一条晚于备份点，都算不可信 ⇒ `restricted`。
  - 受限是全局闸门：`ReadFacts.reads_open = false` 时三读面对所有人一律 `Denied(RecoveryUnverified)`，先于「已删除 / 引用已移除」这些个体判据——否则读者会以为恢复已完成、只是这份没了。`reads_open` 只认最近一次恢复批，旧批次的 `open` 不能覆盖后来一次水位不明的恢复。
  - 实测：`cargo test -p bod-app --lib material_disposal` → **27 passed / 0 failed**（纯逻辑 14 条 + 库层 13 条，本轮新增 11 条）；全量库 `cargo test -p bod-app --lib -- --test-threads=4` → **1774 passed / 0 failed / 2 ignored**（925.43s）。
  - **未闭环**：① 出口要求的「PRIV-T2 恢复路径测试」目前是**库层模拟恢复**（用一条 SQL 把引用写回 `active = 1` 代表备份回滚），不是真备份/真恢复流程；③ 「到期处理」的到期时刻来自预览推导，系统没有到期后的自动复核，`scheduled` 不会自己变成 `cleared`。判据三条有读数，出口件不满足，不勾选。
  - 本轮补线（2026-12-06）：② 已接回执读回端点与恢复重放端点；回执在处置写入时冻结，
    HTTP 重复读回逐字一致；恢复端点按备份水位决定读取闸门，水位不可确认时重放仍全量
    执行但 `reads_open=false`，同批用例实测另一目标也关门。设置页有「重放处置记录」
    入口，水位留空传 `null` 而不是 0（0 是已知水位，会把「不知道」写成「知道」）。
    **② 不再缺端点**。
  - **本轮补 ① 真恢复路径测试（2026-12-06 第四轮）**：新增两条命名用例——
    `real_backup_restore_preserves_two_customer_boundary`（真备份→真恢复→甲乙读面对照→
    回执逐字一致→真宿主重放）与 `real_backup_restore_cannot_replay_a_disposal_made_after_the_snapshot`
    （备份后处置随整库快照回退、无账可放，甲重新可读）。出口件「PRIV-T2 恢复路径测试」
    第一次走真 VACUUM INTO / restore_to_new_host，不再是手抠 `active=1` 的模拟恢复。
    两条互为反证：唯一变量是备份与处置的先后，结果相反（备份在处置后→甲仍不可读；
    备份在处置前→甲重新可读），证明断言非恒真。诚实边界：真整库快照下撤销来自快照本身，
    重放只是幂等加固；「先重放再开读」的语义仍由水位闸门守住（水位不可确认时全局受限）。
    ③经 2026-12-06 第六轮实测确认无调度器事实源，已收窄进非目标第 11 项；判据本就要求
    「进度未明保留待核对」，回执冻结时如实记 `Scheduled` / `Unconfirmed`，收窄不收回承诺。
    **本轮勾选**：三条判据各有真读数（回执五态映射、真恢复后甲乙分界、水位不可信时全局受限），
    出口件 PRIV-T2 恢复路径测试（两条真备份恢复命名用例）+ `cargo test` 命名用例齐，
    审计日志只留主体 / 决定 / 时间 / 受控引用。读数见报告 §39 / §42。

- [x] 1.6 固化 V16-T1 命名出口用例：手机答复窗口开放时桌面并发修改目标修订。
  - 判据：回执绑定旧问题；出现新旧差异提示；发布动作数为零；旧批准不能随草稿自动提交。
  - 出口：`cargo test` 按 `v16_t1` 可检索的用例 + 报告读数；反证（旧修订答复被拒）必须入账。
  - 落地进度（2026-12-04，未勾选）：先补出口缺的那半截——`409` 原先只回一个码，客户端拿不到「哪一版过期了」，所以「新旧差异提示」当时没有可断言的字段。现在 `DECISION_REVISION_CONFLICT` 带响应体 `{error, decision_id, expected_revision, current_revision}`（`DecisionRevisionConflict`）；不带摘要、客户名、材料标识。因为 `RouteError` 是 `Copy` + 全静态字段，改走 `Reply::Json` + 新增 `json_status` 助手，传输层仍按状态码记 `failed`。契约与生成物同步：`verification/openapi.json` 重生成并声明 409 体，`apps/workbench/src/generated/api.ts` 重生成（87 个组件）。
  - 用例 `v16_t1_mobile_reply_survives_desktop_revision_change`：手机记住修订 → 桌面推进 `delivery_tracking.resource_version` → 手机按旧修订提交。四条判据分别断言：`decision_id` 绑回原待决；`expected_revision` / `current_revision` 同时在场且不等；`delivery_observations` / `delivery_send_intents` / `delivery_drafts` / `delivery_command_receipts` 四表计数不变；待决 `id` 与 `summary` 未变、同一把幂等键未被占用（刷新后同键提交受理、`replayed=false`、时间线只多一条）。反证即第三组断言：旧修订 409 且零写入。
  - 实测：`cargo test -p bod-app --lib v16_t1` → **1 passed**；`--lib workbench_decision` → **5 passed**（含改造后的 4.3，原来只看 `err.code`，现在必须读响应体）；`--test openapi_contract` 11 passed；`workbench-dto --check` PASS（87）；前端 typecheck 0 / `npm test` 81 passed。门禁 fmt / clippy / self-test / verify P0 / migration-check / reach / verify-index 全 0，openspec 27 passed。
  - **未闭环（2026-12-04 记录）**：①「发布动作数为零」的边界是四张表，不含真实外发通道计数（本切片不发外网）；②「旧批准不随草稿自动提交」是间接表达，没跑「旧批准塞进草稿再 `send`」的端到端路径（`send` 侧另有 `text_revision` / `evidence_revision` 校验，但不能拿它当本条读数）；③「并发」是顺序模拟，未做两进程同时提交的压力复现；前端尚未读取该 409 体（属 1.9 / 1.11）。
  - **本轮收口（2026-12-06）**：② 由新用例 `v16_t1_stale_approval_cannot_ride_an_edited_draft` 闭合——审签（`draft_only`：修订 1、证据 `obs-a`）→ 另一处真实操作改了正文（重复保存同一 `draft_id`，存储层把修订推到 2；产品没有单独的「编辑草稿」端点，重复保存就是它的编辑方式，所以这条路径不是改库造出来的）→ 三条判定都在**真发送端点**上验：旧正文修订 409 `SEND_REVISION_MISMATCH`；正文已更新但拿另一版证据 409 `SEND_EVIDENCE_MISMATCH`；两个值都对上当前版本才 200（`text_revision=2`）。两次拒绝零意图、零幂等回执、目的地目录零文件。**两处红得对**：① 关掉 `text_revision` 比对，失败体直接打出旧修订被受理（`status=prepared`、`text_revision=1`）；② 关掉草稿证据比对，同一请求落到「现场证据已变」分支（实得 `SEND_EVIDENCE_CHANGED`），证明 `SEND_EVIDENCE_MISMATCH` 只出自那道校验。两处还原后 `git diff` 只剩用例文件。
  - ③ 已由 2.3 第五轮的真线程并发用例给出读数（同幂等键并发只写一条观察与一条回执）；「前端尚未读 409 体」已由 1.11 的 `classifySubmitFailure` / `readRevisionConflict` 与 2.3 第四轮的跨端夹具闭合。① 是本切片的既有边界（本仓没有真实外发通道，见 `proposal.md` §非目标第 1 项），不是本条缺读数。
  - 实测（2026-12-06）：`cargo test -p bod-app --lib v16_t1` → **20 passed / 0 failed**（本轮 +1）；
    全量 `cargo test --workspace` → **2391 passed / 0 failed**（66 套件，上轮 2390）；前端 typecheck 0 /
    **153 passed** / build OK；fmt（根 + 壳）干净、clippy `-D warnings` rc=0；`verify --stage P0` rc=0
    （[G-1c] 93 / [G-1f] 0 Supported / [G-50] PASS）；`--self-test` / `purpose-check --check` /
    `bod verify-index` rc=0；`migration-check` PASS（61 脚本 / 123 表）；`workbench-dto --check` PASS（93）；
    `reach --check` 基线一致（0/0/0/0/0）。真窗口未重跑（零前端与壳改动）。`openspec validate` 本机仍不可用。
  - 勾选依据：四条判据各有真端点读数；出口两项（`v16_t1` 可检索命名用例 + 反证入账）齐；①属非目标、②③已有读数。报告 §35。

- [ ] 1.7 固化 V16-T4 命名出口用例：执行器完成、CI 通过、客户 A 仍运行旧版。
  - 判据：三条事实分别呈现且互不推导；客户目标保持未满足；没有客户已使用的验收回执；部署命令专项仅对声明该能力者适用（本切片为不适用）。
  - 出口：按 `v16_t4` 可检索的用例 + 三事实读数；复用 `target-facts` 的「当前事实 vs 观察」口径。
  - 落地进度（2026-12-04，未勾选）：三条用例同前缀可检索——`delivery_api::tests::v16_t4_executor_done_ci_passed_customer_still_on_old_version`（三格读数 + 结论 + 回执缺席 + 无 deploy 动作）、`v16_t4_facts_do_not_derive_from_each_other`（反例：只动现场 → `covered`；只动验证 → `pending-verification`；另一格逐字不变）、`coverage_receipt::tests::v16_t4_executor_and_ci_do_not_word_a_fixed_claim`（纯逻辑：制品已提供 + 现场回滚 ⇒ `ProvidedPendingVerification`，现场观察到也只是 `AwaitingCustomer`，缺客户验收回执就不出 `Fixed`）。
  - 「客户仍运行旧版」的落库形态：本仓观察只有 `deployment` / `rollback` / `manual-evidence` 三种，没有「制品已产出但客户没装」这一种，所以这一格写成**回滚观察**（`rev-old`），结论 `pending-verification`、原因含「回滚」。夹具 `store_v16_t4(rollback, verification_state)` 一个函数摆出三组事实：分发 `disp-t4`（执行器完成，`rev-1`）、验证记录（CI，按制品修订归属）、部署/回滚观察（现场）。
  - 部署命令专项：本切片的动作码只有 `link-source` / `draft` / `send` / `observe` / `target-facts` / `correct`，没有 `deploy-*`；CLI 的 `deploy-correct` 需部署授予（另一个主体）。用例读**跟踪项视图**的 `allowed_actions`（详情视图没有该字段）断言无 `deploy` 前缀，把「不适用」变成可断言的读数。
  - 实测：`cargo test -p bod-app --lib v16_t4` → **3 passed**；库全量 `cargo test -p bod-app --lib -- --test-threads=4` → **1780 passed / 0 failed / 2 ignored**（391.28s，比上一轮 1776 多 4 条，正好是 1.6 一条 + 本条三条）；全量工作区 `cargo test --workspace --no-fail-fast` → **2352 passed / 0 failed / 4 ignored**（66 套件，13m52s）；`cargo test -p xtask workbench_dto` 7 passed（顺带修掉组件数 86→87 的漏项）。
  - **缺口①已修（2026-12-04）**：覆盖判定原先只问「有没有部署观察」，不问「装的是不是这次交付的那个包」，于是「客户仍运行旧版」只要被记成一条旧版部署观察就判成 `covered`——这是判定说错话。修法是三条：① `CoverageInput` 加 `delivered_revision`（本次交付的制品修订），`DeploymentObservation::Observed` 加 `artifact_revision`（那条部署装的是哪个包）；② 判据只在**两侧都有值且不相等**时才判待核实，任一侧缺值（没有分发记录 / 历史观察没有这一列）不比对——缺列的严格化会把离线安装判成**永久**待核实，那是换了个方向说错话；③ 读路径从 `delivery_dispatches` 按目标取**最近一条**分发的 `artifact_revision`（一个目标发过几版，最新那次才代表「这次交付」），`None` 时判定不比对。缺口清单新增稳定码 `deployed-version-mismatch`，与判定共用同一个比较函数，不另写一套。
  - 用例 5 条：判定层 `coverage_receipt::tests::v16_t4_observed_deployment_of_another_revision_is_not_coverage`（不一致 → 待核实且原因同时写出两个版本号）+ `v16_t4_missing_revision_on_either_side_keeps_the_existing_meaning`（两条反向守卫：无分发记录 / 观察缺列 → 仍 `covered`）；读路径（真 SQL）`delivery_api::tests::v16_t4_deployment_of_an_older_artifact_is_not_coverage`（分发 rev-2、现场 rev-1、验证 passed 三条都成立仍判待核实）+ `v16_t4_matching_artifact_revision_still_counts_as_coverage`；缺口清单 `delivery_tracking::tests::deployed_artifact_from_another_revision_is_a_gap`。
  - **红得对**：把判定临时改回旧行为（只看「有没有部署观察」）后，上述 3 条新增正例**全红**，失败体里能直接读到 `distribution.artifact_revision="rev-2"` / `field.revision="rev-1"` 却给出 `verdict="covered"`；同时 5 条既有 V16-T4 用例仍绿。还原后 8 条全绿。
  - **仍未闭环**：② 客户从未装过时判定停在「缺少制品对应关系」，不是「未观察到部署」，两者对读者的含义不同；③ 客户验收回执只有纯逻辑投影（`CoverageReply`），HTTP 面不输出该来源。另外这条判据只在这一列有值时才生效——`tracking observe` 不带 `--artifact-revision` 时观察没有制品身份，比对自动退化为旧语义（这是刻意的，但意味着「覆盖判得准不准」仍取决于调用方有没有把这一列填上）。判据四条与缺口①都有读数，②③ 与规格「现场仍运行旧版」仍直接相关，故不勾选。

- [ ] 1.8 固化 V16-T5 命名出口用例：零 Agent 人工作业，移动 Web 补证签署后更正一个目标。
  - 判据：无会话依赖；签署绑定修订与历史；仅受影响目标待重验，另一目标判定与回执不变。
  - 出口：按 `v16_t5` 可检索的用例 + 两目标对照读数；不硬编码判定词，从读路径取 verdict 与证据版本。
  - 落地进度（2026-12-04，未勾选）：先纠正一处口径——`delivery_corrections` **不参与** `judge_coverage`（只进时间线与详情页的更正列表），拿 `withdraw` 演「制品更正」是错的；能驱动判定的只有「新制品的观察 + 该制品没有验证结论」。判定侧结论来自 `verification_records.revision_id = observations.artifact_revision`。
  - 用例 `delivery_api::tests::v16_t5_mobile_signoff_survives_a_later_artifact_correction`：夹具 `v16_t5_mount` 给甲、乙各补一条带 `artifact_revision` 的部署观察与验证记录（既有夹具没有这一列，结论恒 `Unknown`，两目标先到 `covered`）；手机用 `DeviceSignature` 绑甲那份制品的摘要与跟踪项修订号，经 `accept_from_device`（配对 → 移动通道 → 交办权 → 验签）拿到回执 `rcpt-t5-a`；随后只给甲追加 `rev-a2` / `sha256:aaa2` 的部署观察且不给验证记录；最后**换一个宿主实例**读回（同一份 store、新的 bind、不带上一实例的会话状态）。
  - 三条判据的读数：换实例后甲 `pending-verification`、原因「验证结论为 unknown」、决定性证据指向 `obs-t5-a2`；乙 `target` 整格与 `send_intent` 状态（`prepared`）逐字未变；旧签名对 `{sha256:aaa2, 同一修订号}` 返回 `RejectedDigestChanged`，旧回执仍是 `sha256:aaa`，重新签署才生成 `rcpt-t5-a2`。
  - 用例先红，红得对：第一版实跑甲仍是 `covered`（新观察被选成决定性证据，结论却沿用了旧制品的验证）。根因在 `store::delivery::delivery_verification_conclusions` 的「JOIN 后按时间取第一条」——最新制品没有验证记录时整行被过滤，退回到更早制品的 `verified`。第一版改成「按 target 取最新观察」，全量库立刻红两条（C03 的 `passed → unknown`；撤回用例原因从「回滚」变「验证未知」）：回滚观察不带 `artifact_revision`，它说的是「现场退回哪一版」，不声称「这次交付哪份制品」。最终规则：在 `artifact_revision` 非空的观察里取最近一条，再 `LEFT JOIN` 该制品的验证，没有就是 `Unknown`，不往更早回落。
  - 顺带修 `recheck_prompt`：原来只看修订号，制品更正不推进修订号时会回「无需重新核对」，而验签结论是拒绝；改成摘要与修订号任一变都要重新核对并区分两种文案（`const fn` 降为 `fn`）。新增 `mobile_control::tests::v16_t5_recheck_prompt_notices_a_changed_digest`，同一条用例里同时断言「两样都没变」仍回「无需重新核对」。
  - 实测：`cargo test -p bod-app --lib v16_t5` → **2 passed**；库全量 → **1782 passed / 0 failed / 2 ignored**（222.47s，比上轮 1780 多 2 条）；全量工作区 → **2354 passed / 0 failed / 4 ignored**（66 套件，12m52s，比上轮 2352 多 2 条）；fmt / clippy / openspec（27 passed）全 0。
  - **本轮补 ①（签署落库，2026-12-04 第三轮）**：新增迁移 `061_delivery_signoffs.sql`（一张 `delivery_signoffs`：`revision` + `artifact_digest` + `device_id`/`key_id` + `receipt_id`，`receipt_id` UNIQUE，两个 trigger 拒绝 UPDATE/DELETE）；库层 `store::signoff`（`record_signoff` / `signoffs_for`，稳定码 `signoff-missing-field` / `signoff-duplicate-id` / `signoff-duplicate-receipt` / `signoff-invalid-revision`，重复回执按 SQLite 扩展码 2067/1555 精确映射，不混进 `StoreError::Sql`）；读面接到交付物详情 `GET /api/v1/workbench/deliverables/{id}`——每个目标多一个 `signoffs` 历史（`receipt_id` / `revision` / `artifact_digest` / `device_id` / `signed_at` / `applicability`），摘要与修订号**都对上此刻这一版**才是 `current`，否则 `superseded`；没有制品事实时一律 `superseded`（「查不到当前是这一版」不能读成「就是这一版」）。
  - **没有写进 `manifests.signature_ref`**（顺带更正旧记录里那张不存在的表名）：`manifests`（005）冻的是正式 Manifest 的一组修订，它的 `signature_ref` 回答「这份清单由谁签署」；T5 签的是某个交付目标此刻这一版制品，两者主体不同，混一张表会把「签收过这份答复」读成「交付清单已签署」。`manifests.signature_ref` 仍为 NULL。
  - 读数：`cargo test -p bod-app --lib store::signoff` **6 passed**（往返、追加、重复回执被拒且不留痕、空字段带码、库层拒绝改写与删除、按公司隔离）；`v16_t5_mobile_signoff_survives_a_later_artifact_correction` 扩成**贯穿落库**——签收后详情读回 1 条（`rcpt-t5-a` / 签署时修订号 / `sha256:aaa` / `applicability=current`）、乙 0 条；制品更正后换实例读回仍 1 条、`applicability` 变 `superseded`、回执与摘要逐字未变；重签后 2 条且新条目 `current`；`-p bod-app --lib v16_t5` **2 passed**。
  - 红得对：把 `delivery_detail_rows` 里的签署读取临时换成空数组，该用例立刻红在「刚落库的签署应能从详情读回」，失败体直接打出 `"signoffs":[]`；还原后 2 passed。
  - 连带修的两处**假回归**（都不是放宽断言）：① `store::tests::store_core::migration_creates_all_d1_tables` 表数 121 → 122；② 4 条 dispatch 库用例 + 3 条 CLI 用例红在「已分发版本与现场不一致」——夹具把观察/验证写成 `rev-1`、把接受/分发写成 `art-rev-1`，等于构造「分发了一版没人验证过的制品」，1.7 ① 的缺口一上线就把它判成待核实（3 条 CLI 里有一条是前两条修好后才暴露的：分发版本回到 `rev-1` 后，那条用例仍拿没有接受记录的 `art-rev-1` 去撞目的地授权，先撞上了 `DISPATCH_ARTIFACT_NOT_ACCEPTED`）。库侧夹具统一为 `art-rev-1`，CLI 侧统一为 `rev-1`；`version_view_lists_the_three_groups_independently` 因此失去「三组各不同」的前提，改为在统一夹具上再受理 `rev-2`、追加 `rev-9` 的现场观察，三组仍各读一张表（接受 `art-rev-1` / 已分发 `rev-2` / 有效 `rev-9`）。
  - 门禁（2026-12-04 第三轮实跑）：`cargo test -p bod-app --lib` **1799 passed / 0 failed / 2 ignored**（260.03s）；`-p bod-app --tests` 41 套件 **1938 passed / 0 failed / 2 ignored**（含 lib）；`-p bod-core -p bod -p bod-desktop` 23 套件 **337 passed / 0 failed / 1 ignored**（连跑两轮，其中一轮 `git_commit_source_cli::import_git_replays_under_the_same_key` 偶发红一次，单跑 3 轮与另一轮全绿，与本轮改动无调用关系）；`-p xtask --bin xtask` **96 passed**（组件数 88 → 89，`SignoffEntry`）；fmt 干净、`clippy --workspace --all-targets -D warnings` 无告警、`migration-check` PASS（60 脚本 122 表）、`verify --stage P0` rc=0（[G-1c] 89 组件、[G-1f] 0 Supported）、`reach --check` 基线与代码一致、`--self-test` PASS、`bod verify-index` G-50 PASS；前端 `typecheck` / `test` **149 passed** / `build` 通过。`window_smoke` **本轮未跑**：前端源码零改动（只重生成 `generated/api.ts` 的类型），而壳在编译期把 `dist` 嵌进去，重跑只能证明上一份资源——记成「未取得」比记成「通过」诚实。`openspec validate --all --strict` **本轮未取得读数**：这台机器上 `openspec` 命令已不在 PATH（`command not found`），属环境问题，不据此判定规格账本通过。
  - **本轮补 ②（写入口，2026-12-05）**：新增 `POST /api/v1/delivery-tracking/{id}/signoffs`。宿主自己算「此刻这一版」（目标事实里的最近一条带摘要的观察 + 跟踪项 `resource_version`），拿它去比设备自报的摘要与修订号；对不上回 409，四类原因分开（`SIGNOFF_DIGEST_CHANGED` / `SIGNOFF_REVISION_CHANGED` / `SIGNOFF_KEY_REVOKED` / `SIGNOFF_BIOMETRIC_CANCELLED`），另有两类拒绝 `SIGNOFF_NO_ARTIFACT_FACTS`（现场还没被观察过，没有可绑对象）与 `SIGNOFF_RECEIPT_CONFLICT`（同回执换内容）。准入走 `requirement_met(…, Membership, project)`：客户协作者看得见目标但 403，与「签署是内部动作」一致；看不见的目标与不存在同答 404。**重放判定放在验签之前**——制品后来被更正时，重试一个早已登记的签署应回 200 + `replayed`，而不是拿「摘要变了」让人以为没签上。
  - 顺带补 `delivery_signoffs.signed_by`：`device_id` / `key_id` / `key_revoked` 都是设备自报值，仓库里没有配对表也没有密钥注册表，把它们当成「谁签的」等于把「哪台机器」读成「谁」。宿主真正验过的是会话主体，落在这一列，详情读面同步多一格 `signed_by`。
  - 读数：`-p bod-app --lib v16_t5` **3 passed**（既有那条改走 HTTP 入口：受理 → 读回 → 更正 → 旧摘要被拒 → 重放 → 同回执换内容被拒 → 重签追加）；新增 `v16_t5_signoff_endpoint_gates_membership_and_device_facts` **1 passed**（六类拒绝逐条断言 + 客户协作者 403 + `delivery_signoffs` 计数仍 0）；`store::signoff` **6 passed**（新增「缺 `signed_by` 也要指名缺哪一格」断言）。
  - 红得对（两次，都还原后复跑）：① 把写端口 `record_signoff` 临时改成空实现，主用例立刻红在「刚落库的签署应能从详情读回」，失败体打出 `"signoffs":[]`；② 把 `AcceptanceTarget.artifact_digest` 临时换成请求体自报的摘要（等于让签名自己当事实），两条用例同时红在「旧摘要不得受理」，说明闸门不是自证。
  - 门禁：`-p bod-app --lib` **1800 passed / 0 failed / 2 ignored**（214.28s，比上轮 1799 多 1 条）；`-p xtask --bin xtask` **96 passed**（组件数 89 → 91：`DeliverySignoffRequest` / `DeliverySignoffResponse`）；fmt 干净、`clippy --workspace --all-targets -D warnings` 无告警、`migration-check` PASS（60 脚本 122 表，061 未新增表）、`verify --stage P0` rc=0（[G-1c] **91 组件**、[G-1f] 0 Supported）、`reach --check` 一致（新增不可达 0）、`--self-test` PASS、`bod verify-index` G-50 PASS；前端 `typecheck` / `test` **149 passed** / `build` 通过。
  - **未闭环**：① 设备身份仍不可证——`device_id` / `key_id` / `key_revoked` 是自报值，本仓没有配对表、密钥注册表与撤销源，端点只验「签的内容是不是此刻这一版」，不验「这台设备是否被授权」。要补这一格得先有配对与密钥生命周期，属另一块（与 1.9 的限域链接同源）；② 制品更正靠「追加观察」模拟，真实路径应由新分发（`delivery_dispatches.artifact_revision`）驱动，但分发不进判定输入；③ 没有真正的「重验」动作，`pending-verification` 是「缺结论」而非「已排入重验队列」；④「无会话依赖」仍只证到同进程内换宿主实例，不是跨进程/跨设备，也没有真实移动 Web 客户端打这个端点；⑤ `reach` 把 `mobile_control` 记成 `live` 现在有了事实依据（写入口在生产代码里调 `issue_receipt`），但工具仍不区分内联测试模块，这一条的读数不能单独当证明。判据三条有读数、出口件齐，「签署可由设备侧发起」成立；**仍不勾选**——判据要的是「移动 Web 补证签署」，而移动 Web 客户端（1.9）与设备授权都还没有。

- [ ] 1.9 建立移动 Web 响应式三入口与限域链接路由（交办 / 待我决定 / 交付物），复用 Vue 组件与宿主 API，按当前授权过滤列表、计数、附件与事件。
  - 判据：切换项目时重新装配上下文，旧异步响应被丢弃；越权列表 / 计数 / 详情 / 附件不泄露；桌面三屏回归通过。
  - 出口：PM-T2 相关断言 + 桌面三屏回归读数；不新增第二套业务契约。
  - 落地进度（2026-12-04，未勾选）：三屏的纯逻辑与作废机制早已齐（`latest.ts` 管「只认最后一次请求」，`listview.ts` 管「作废时什么都不写」），缺的是地址栏——入口是组件里的 `ref`、项目过滤是输入框，刷新即丢，链接只能落到默认页。所以本轮不加业务能力，只补 URL 承载、窄屏布局与「链接不是授权凭证」的可断言形式。
  - 新增 `apps/workbench/src/route.ts`（纯函数，`node --test` 覆盖）：`parseHash`（未知入口回落并提示；**不为项目是否存在点赞**）、`formatHash`（`target` 只在可定向入口写出）、`planRoute`（`remount` 与 `dropSelection` 分开）、`listQuery`（**只**产出 `?project_id=`）、`locateTarget`（只在已取回的可见列表里找）。入口标签只有 `ENTRY_LABELS` 一份，`App.vue` 的入口条由它生成。「可定向」只给 `decisions` / `deliverables`：交办页没有「某一条」，设置页没有业务对象，给它们留 `target` 会造出「链接说定向了、界面其实没选」的假一致。
  - 判据①的读数：`planRoute` 把判断算成返回值，`App.vue` 用 `:key="entry:project"` 整块重建，旧实例卸载走已有的 `onUnmounted → latest.cancel()`。两条对照用例钉住语义——`按计划作废后，旧项目的响应落回也不许写`（旧响应 `{state:"stale"}`、新请求 `{state:"fresh"}`）与反证 `反证：不做这一步，旧项目的响应会被当成当前列表`（同序时不 cancel 就得到 `{state:"fresh", value:"按 project-a 筛出来的列表"}`）。只换 `target` 时 `remount=false`（不发列表请求）、`dropSelection=true`。
  - 判据②的读数分三层。前端：`listQuery` 只产出 `?project_id=`，对 `assign` / `settings` 返回空串；`project-1` / `does-not-exist` / `客户甲的私密项目` 三个值解析出的结构与 notices 完全一致（前端一旦能区分「不存在」与「没权限」就等于泄露后者）；`locateTarget` 未命中时文案含「不在当前可见列表…本页不会为它单独查询」。宿主：`total` = 返回的可见条数（`workbench_ia::list_total`），复跑 `cargo test -p bod-app --lib workbench_ia` → **8 passed**，含 `assignments_omit_projects_the_actor_cannot_see` / `project_filter_does_not_leak_an_unauthorized_project` / `deliverables_hide_sibling_customer_and_foreign_projects`。
  - 响应式：`styles.css` 追加 `@media (max-width: 48rem)`，两条原则——不靠隐藏适配（无一处 `display: none`，六列挤不下就换行堆叠，否则被裁掉的正是「责任人」「可采取动作」）、触控目标 ≥ 2.5rem。入口条横滚、列表六列改「标签＋摘要」首行＋其余整行、三态改上下两行、`.target-row` 单列。
  - 实测：前端 typecheck 0 / `npm test` **99 passed**（上轮 81，新增 18 条 `route` 用例）/ `npm run build` 0；真窗口 `real_window_renders_three_screens_and_imports_an_assignment` **1 passed**（6.67s，含 `three_tabs` 四入口标签、`csp_blocks_inline_script`、`session_key_not_in_dom`）、`full_submit_chain_from_the_window` **1 passed**（2.74s）——两条都是既有用例，能过说明改地址栏与重建键没破坏桌面三屏；self-test / verify P0 / migration-check / reach / verify-index 全 0；openspec 27 passed。本轮零 Rust 改动，未重跑 workspace 全量（上一次 2354 passed 在 `1971978`）。
  - **未闭环**：① 附件与事件在工作台三屏**没有对象**（`grep attachment` 只命中 `readonly_api.rs` 与 `notification_channel.rs`），只读分享面的 `open_attachment` 有「不可见与不存在同答」但属另一条线，这两项记为不适用而非已验证；②「旧异步响应被丢弃」只有逻辑层读数，真浏览器竞态（a 慢 b 快）没留证；③ 移动视口没有真机或截图留证，只有 CSS 断点与静态构建读数（设备/浏览器版本属 1.10 的 PM-T1、PM-T4）；④ 定向命中后仍会请求详情，越权详情被拦是宿主行为，前端只能保证「不在列表里就一个请求都不发」；⑤ PM-T2 只覆盖「入口不越权」这一半，甲补证、重复事件不新增待决、撤权后审批被拒分别在 1.6 / 1.11 与宿主侧。判据①③有读数、②部分有读数，据此不勾选。

- [ ] 1.10 实现拉模式队列：用户主动打开队列或获准链接；回前台先同步；前台可接收事件更新；关闭页面后无后台触达承诺；草稿显示未提交且不自动批准。
  - 判据：关闭页面后新增待决，再打开只出现一次；回前台按当前授权刷新；重复事件更新同一待决；超时回包可查。
  - 出口：PM-T1 / PM-T4 实机浏览器留证（设备、浏览器版本、角色权限、操作前后修订、回执与外调次数）；NET-T3 / LR-T1 相关断言。
  - 落地进度（2026-12-04，未勾选）：四条判据各有落点，但出口只拿到桌面 Edge 的移动视口，不是真机。
  - 判据①「关闭页面后新增待决，再打开只出现一次」：库层 `workbench_ia::tests::reopening_the_queue_shows_each_decision_exactly_once`——第一次读 1 条 → 关页面期间事实里多一条 → 再读 2 条且原标识逐字不变 → 同一输入再读一次读数完全相同（投影没有内部状态，不累加）。实机同一时序：打开 3 条 → 关页 → 经产品接口新增 1 条 → 重开 4 条、`idsUnique=true`、新条目的 `coverage:{新跟踪项}:` 前缀在场。
  - 判据②「回前台按当前授权刷新」：新增 `apps/workbench/src/pull.ts` 的 `planResync(prev, next)`，只有 `hidden → visible` 返回 `reload`；`visible → hidden` 明确返回 `none`（切走时发请求等于在用户看不见时替他把数据取回来，还让「关闭后无后台触达」变可疑）。`pull.test.ts` 四条对照钉住四种转移。组件侧 `DecisionScreen` / `DeliverableScreen` 监听 `visibilitychange`，同步走**同一个** `load()`，于是与手动刷新共用 `latest.ts` 的作废规则。刷新一定重新请求宿主（`api.ts` 的 `cache: "no-store"`，无本地过滤）：撤权与成员变化都发生在宿主侧。实机：切到后台 `whileHidden=0`（不发请求）、回到前台 `onReturn=1`。
  - 判据③「重复事件更新同一待决」：宿主侧既有 `duplicate_pending_coverage_updates_the_same_decision`（同标识、`total` 仍 1、摘要与修订更新为新值）复跑绿；前端 `diffRows` 把它**说清楚**——同标识记进 `updated` 而不是 `added`，直播一条反证用例（直接拼接会得到两行同一条）。同步报告文案为「已同步：更新 N 条」。
  - 判据④「超时回包可查」：既有 `unknown_send_is_pending_reconciliation_not_stopped` 补两条断言——`id == "send-unknown:si-1"`（按意图标识可定位）、`tracking_id == Some("trk-a")`（带着能继续查的把手）。只有「待对账」这句话而没有把手，用户仍不知道该拿什么去问。
  - 「草稿显示未提交且不自动批准」：交办页原来只在回执里写「未提交」，现在补「不会自动批准，也不会自动发出」，并在草稿段说明「要发就得按下面的提交，而提交只登记意图」。`describeDraft` 的既有断言不变。
  - 「关闭后无后台触达」做成可断言：`pull.test.ts` 静态扫描 `src/*.ts`，出现 `setInterval` / `EventSource` / `new WebSocket` / `navigator.serviceWorker` 即红。这条不是行为断言——单元测试跑不出「页面关掉后浏览器还在发请求」，所以只守「代码里没有这个通道」。
  - **实机踩出一个真 bug（本轮最重要的产出）**：待决标识形如 `coverage:{跟踪项}:{目标}`，前端按规范 `encodeURIComponent` 写成 `%3A`，而 `http_router::match_pattern` **不解 percent-encoding**，参数与投影里的标识永远比不相等 → 提交得到 `BOD_NOT_FOUND`：记录明明在列表里，点下去却说找不到。修法是在 `match_pattern` 的 Param 分支解码（`percent_decode`，`+` 不当空格、非法转义原样保留），并补两条用例（`path_parameters_are_percent_decoded` / `path_parameters_keep_unparseable_escapes`）。修后同一时序提交得到「已受理 · observe · 本次记了一笔观察」。
  - 实机留证要浏览器直连宿主，而 `serve` 原来没有开放来源的参数（库层 `HostPolicy::with_origin` 早就写了「本地开发服务器用」，只是没接到 CLI）。补 `bod serve --allow-origin <o>`（可重复，用法里写明发布产物不应使用），实机用它放行 `http://127.0.0.1:<port>`。
  - 出口件：`verification/live/mobile-pull-queue.mjs`（可复跑，读数写 `facts.json`）+ `docs/reports/assets/v16-1-10/` 的 4 张截图与 `facts.json`。设备 LAPTOP-1VCJCB49 / Windows 10.0.26300 x64 / 24 核 / 31GB；浏览器 `Edg/158.0.0.0`（Chrome 158 内核）；视口 390×844、`devicePixelRatio=3`、`zh-CN`；角色为本机主体 `jinfeng105`（`bootstrap-admin` 授的公司范围管理者 + 项目成员 + 发布操作人）；操作前后修订均为 `1`（`observe` 不推进跟踪项版本，与 `describeImpact` 的文案一致）；回执「已受理 · … · observe · 本次记了一笔观察」；外调次数 打开 1 / 切屏往返 +2 / 后台 0 / 回前台 +1 / 提交 1。
  - 实测：前端 typecheck 0 / `npm test` **115 passed**（上轮 99，新增 16 条 `pull` 用例）/ `npm run build` 0；`cargo test -p bod-app --lib` **1785 passed / 0 failed / 2 ignored**（241.74s，比上轮 1782 多 3 条）；真窗口 `real_window_renders_three_screens_and_imports_an_assignment` 1 passed（4.08s）、`full_submit_chain_from_the_window` 1 passed（2.85s）；fmt / clippy / self-test / verify P0 / migration-check / reach / verify-index / `workbench-dto --check`（87 组件）/ `purpose-check --check` 全 0；openspec 27 passed。
  - **未闭环**：① 实机的 `visibilitychange` 是**注入**的（读数标 `visibilityDriven: "injected"`）——Playwright 拉起的 Edge 两个标签页恒为 `visible`，CDP `Page.setWebLifecycleState('frozen')` 不改 `visibilityState`，`connectOverCDP` 接管普通 Edge 实例同样如此，窗口最小化是唯一确定有效的办法但本会话不允许脚本调 Win32；所以实机只证了「组件接线真的会发请求」，判据本身靠逻辑层四条对照；② 没有真机与移动浏览器（Android/iOS），只有桌面 Edge 的 390×844 视口，PM-T1 要求的「移动端」严格说没覆盖；③「关闭后无后台触达」只证到「代码里没有后台通道」，没有抓包证明关闭后确实没有请求；④ 草稿「不自动批准」只有文案与「没有自动发送路径」，没有一条「尝试自动批准被拒」的用例（宿主本来就没有自动批准入口，这一条更接近「不适用」）；⑤ NET-T3 / LR-T1 断言未做（本切片没有跨网络节点与 LR 线路，不适用）；⑥ 一次提交只覆盖一条待决，没有测「多条同时提交」的串行化。

- [ ] 1.11 实现旧修订与撤权下的移动提交拒绝：冲突后刷新并请用户重新选择，权限变化时刷新授权视图，回包丢失先查询原提交。
  - 判据：旧修订与撤权审批被宿主拒绝；重复提交同一受理；零派发在审批前成立。
  - 出口：PM-T4 与 V16-T1 共用夹具的读数；不允许前端自行放行。
  - 落地进度（2026-12-04，未勾选）：宿主一条命名用例 + 前端一套纯逻辑，两边都钉在「不替用户重提」上。
  - 宿主：`delivery_api::tests::pm_t4_stale_revision_and_revoked_authority_reject_the_mobile_submission`，与 `v16_t1` **共用** `writable_list_mount`（同一份事实、同一条待决）。四段读数：① 桌面推进 `resource_version` 后手机按旧修订提交 → 409，体里 `expected_revision=1` / `current_revision=2`，观察 / 发送意图 / 草稿 / 命令回执 / 分发**五张表逐项不变**；② 停用项目成员后同一把键提交 → 404 `BOD_NOT_FOUND`，与「这条看不见」同答，五张表仍不变；③ 恢复成员后按刷新到的新修订提交 → 200、`replayed=false`、`dispatched=true`，只多一条观察与一条回执，**分发仍为 0**（零派发在审批前成立）；④ 同键重发（回包丢失后的查询）→ 200、`replayed=true`、`dispatched=false`，五张表与 ③ 之后逐字相同。
  - 顺带修一处「重放报成新写入」：`WorkbenchDecisionResponse.dispatched` 原样透传 `outcome.recorded`，而重放时 `recorded` 是存档里的 `true`（那次确实写过），于是「查询原提交」会被界面读成「本次又记了一笔」。改为 `recorded && !replayed`，与既有 `applied` 口径一致。**反证入账**：先跑旧写法，用例在 ④ 处 `left: true` 变红（「重放没有写第二笔」），改回真值后 12 条相关用例全绿。
  - 前端：`api.ts` 的 `ApiError` 加 `payload`（拒绝体原文，不参与展示）；新增 `submit.ts` 五个判断——`classifySubmitFailure`（409 冲突 / 401·403·404 授权被拒 / 5xx·非 JSON·非 ApiError 回包丢失 / 其余原样报错）、`readRevisionConflict`（体里读两个修订号，读不出就 `null`，不猜）、`describeRevisionConflict`（两版并列 + 一句「界面不会把新修订填回去替你重提」）、`describeAuthorityLoss`（只说「宿主按当前授权拒绝了」与「刷新后还在不在」，不写「你被撤权」）、`planPendingAttempt` + `attemptSignature`（回包丢失后签名含键：没变才是同键重发，变了必须先放弃）。`DecisionScreen` 按三支接线：冲突 → 清键、刷新、保留草稿并按新摘要请用户重新决定；授权 → 清键、刷新授权视图、按「还在不在」给文案；丢失 → **保留键**，按钮变「查询原提交（同键重发）」，内容改了则禁用提交并要求「放弃原提交，重新填写」。
  - 「撤权审批被拒」的另一半由既有 T04 成对用例复跑给出读数（`send_after_revoke_creates_no_intent_and_writes_no_dest_file` / `http_dispatch_after_revoke_writes_no_dest_file`，**3 passed** 含 pm_t4）：受理点 403 `SEND_NOT_RELEASE_OPERATOR`、零意图零外写文件；外调点 `FILE_UPLOAD_UNAUTHORIZED`；恢复权限后同一把键 `replayed=false`，证明被拒那次什么都没占。两条与 pm_t4 的分工：pm_t4 走决策入口（补证），T04 走发送审批（对外后果），夹具不同、码也不同，不能互相顶替。
  - 实测：`cargo test -p bod-app --lib -- workbench_decision v16_t1 pm_t4 v16_t4 v16_t5` **12 passed**；全量工作区 `cargo test --workspace --no-fail-fast` **2358 passed / 0 failed / 4 ignored**（66 套件，8m42s；上轮 2354 + 1.9/1.10 的三条 + 本轮一条）；`cargo test -p xtask` **96 passed**；前端 typecheck 0 / `npm test` **120 passed**（上轮 115，+5 条 `submit`）/ `npm run build` 0；真窗口两条各 **1 passed**（先漏了强制重编壳，读到的是上一版内嵌 bundle——`touch src/main.rs` 后 `Compiling bod-desktop-shell` 再跑，才是本轮读数）；fmt / clippy / self-test / verify P0 / migration-check / reach（0/0/0/0/0）/ verify-index / `workbench-dto --check`（87）/ `purpose-check --check` 全 0；openspec 27 passed。
  - **未闭环**：① 撤权形态单一——只覆盖「停用项目成员」（决策入口）与「停用发布操作人」（T04），委任到期、`authority_epoch` 变更、跨主体转交都没有用例；② 「回包丢失」是同一进程内再发一次：宿主侧机制（同键重放）是真的，但没有模拟真断网/超时，也没有抓包证明服务端收到过第一次请求；③ 前端只到纯逻辑（5 条 `submit` 用例）与组件状态，没有一条「409 体渲染进 DOM」的真浏览器断言；④ 一次只覆盖一条待决，多待决并发提交的串行化仍未测；⑤ 「零派发」读的是 `delivery_dispatches` 行数，本切片没有真实外发通道，包级外联仍未观测。判据三条与出口两项都有真实读数，缺口②③属证据强度、①④属覆盖面，故不勾选。

## 2. P1 — 切片 1 交互语义层

- [ ] 2.1 实现待决卡的动词首行与「为什么需要我」展开：首行写明动作对象，下方显示等待者、影响目标与修订；展开后展示证据、有效期、其他选项、授权来源与可继续的工作。
  - 判据：首屏只列需要当前用户输入的事项；默认动作与权限匹配；只读用户看到处理人或可披露等待原因。
  - 出口：前端组件测试 + DOM 断言；时间 / 来源 / 证明范围缺失时显示未知而非成功。
  - 落地进度（2026-12-04，未勾选）：判断在 `card.ts`，画法是 `cardview.ts` 的渲染函数组件（不是 SFC——SFC 在 `node --test` 里没有编译器，出口要的 DOM 断言就落不下来），屏幕只按组挂载。
  - 首屏：`splitByNeed` 只把「在本屏有可提交动作」的条目放第一组，其余进第二组并保留处理人。一条动作都没有的条目（`question` / `send-unknown` / `case`）不消失，但不再占首屏；`groupNotes` 给两组各自的说法（「需要你动手（N 条）」/「另有 N 条不在本屏受理」）。
  - 首行：`动词 · 对象`。动词取「能在本屏提交的第一个动作」的标签（`observe` → 补证观察），其次是宿主列出的第一个动作码，都没有才退回按类别的等待语（等待答复 / 等待对账…）；对象是客户/环境，没有目标时用宿主给的 `subject`，两者都空写「（对象未知）」。默认动作因此**必然**来自宿主列出的动作，界面造不出一个。
  - 下方三格：等待者（`unassigned` 显示「未指派」并标未知）、影响目标（只认客户/环境，**不拿 `subject` 冒充**）、提交修订（空则未知）。
  - 展开五段：证据（阻塞摘要 / 证据修订 / 证明范围）、有效期、其他选项（默认动作之外的码 + 在本屏还是别处）、授权来源（动作列表由宿主按当前授权过滤，界面不判定）、可继续的工作（同屏还有几条能动手）。缺事实的行一律 `unknown: true`。
  - 只读：`available_actions` 为空时给「这条不在这里受理：等 X 处理；当前授权内没有可提交的动作（界面不判定权限，以宿主列表为准）」。
  - 实测：前端 `npm test` **135 passed**（上轮 120，+15 条 `card`），其中 5 条把 `DecisionCard` 用 `vue/server-renderer` 渲成 HTML 再断言（首行、三个元信息标签、五段 `data-section`、`data-unknown="true"`、只读那句、收起态没有 `data-role="why"`）；`npm run typecheck` 0 / `npm run build` 0；真窗口 `window_smoke` **2 passed**，`decisions_view` 读数 `rows=2 / first_lines=["补证观察 · acme/prod","补证观察 · acme/prod"] / waiting=0`——这一条读的是真 WebView2 里的 DOM。库全量 **2358 passed / 0 failed / 4 ignored**（66 套件，本轮无 Rust 改动，条数不变）；xtask 96 passed；fmt / clippy / self-test / verify P0 / migration-check（59 脚本 121 表）/ reach（新增 0 未录 0 退化 0 待更新 0 消失 0）/ verify-index / `workbench-dto --check`（87）/ `purpose-check --check` 全 0；openspec 27 passed。
  - **本轮补 ① 的一半（2026-12-06）**：证明范围不是「列表没给」——宿主在时间线每一格都给了 `scope`（这一格能证明什么、不能证明什么），前端此前却写「列表未给出，需到目标详情核对」，是界面说错话。新增 `card.ts` 的 `proofScope(timeline)`：取**最后一条 `confirmed` 节点**的 `scope`，`terminated` 不算已证实；**不往前回落**（更早那一格的范围说的是更早那一步，拿它当当前范围就是把旧结论读成新结论），最后那格范围为空时直接写「未给出范围」，不拿上一格顶上。证据段第三行因此从恒未知变成真结论：`证明范围（至「答复已裁定」）：只证明宿主受理了这条决定，不证明对端已收到或已执行`。
    有效期则是**另一半**：`DecisionItem` 没有到期字段，`expires_at` 只存在于 `manager_transfer::Appointment`（管理委任）与 `coverage_receipt::CoverageReply`（客户回执，纯逻辑投影、HTTP 面不输出），待决是纯投影、无委任关联路径（`mandate_ref` 属 3.1 前置）⇒ 无事实源，已收进 `proposal.md` 非目标表第 6 项，文案改为「宿主没有给出待决到期时间；本切片没有这条事实源」，不再暗示「将来列表会补」。
  - 读数：前端 `npm test` **157 passed / 0 failed**（上轮 153，+4 条 `proofScope`：取最后一条 / 空串不回落 / terminated 不算 / 一格都没证实写未知）；`npm run typecheck` 0 / `npm run build` 0。**红得对**：把 `proofScope` 临时改成从前往后扫（即回落），两条正例立刻红（`not ok 25` / `not ok 26`），还原后 157 全绿。
  - 真窗口读数（本轮新增，不再只是 SSR 字符串）：`decisions_timeline_expanded` 探针加采 `[data-section="evidence"] li`，`window_smoke` 断言每条待决正好三行、第三行以「证明范围」开头、`data-unknown` 缺省（即结论）、且不含「列表未给出」或「时间线里没有已证实的节点」。实跑 `cargo test --test window_smoke -- --nocapture --test-threads=1` → **2 passed**（8.63s），`decisions_view` 读数 `rows=2 / first_lines=["补证观察 · acme/prod","补证观察 · acme/prod"]`。顺带更正上一轮记录里「真窗口那条只读不做点击」的说法：探针会点开每个 `[data-role="why-toggle"]`，展开是真点击，不是构造初值。
  - **未闭环**：① 有效期无事实源（已收窄为非目标）；证明范围已接真读数；② 「需要当前用户输入」用的是「有没有可提交动作」，不是「这条是不是派给我的」：前端拿不到当前用户身份，`blocking_actor == 我` 这个判断做不了；③ 展开是组件本地状态，列表刷新后退回收起；④ 真窗口已能点开并读格，但仍是单条时序、没覆盖「展开后刷新再展开」的回退。判据三条都有读数、出口两项都成立，②③④是实打实的缺口，故不勾选。

- [ ] 2.2 实现四类宿主处置的可区分呈现：自动决定（可展开依据）、自动补证（来源按权限裁剪）、人工裁定（补资料 / 批准动作 / 签署目标分列）、待决对账（隐藏直接重发）。
  - 判据：四象限在卡片与详情上可区分；受限来源对无权者不泄露名称、地址、数量或更新时间；结果未明时禁止直接重发。
  - 出口：四类各一条组件测试；受限来源的页面、接口响应、辅助文本与通知四处均无泄露。
  - 落地进度（2026-12-04，未勾选）：处置类别由**宿主**给，界面不按 `kind` 推。
  - 宿主：`DecisionItem.disposition: Option<DecisionDisposition>`，四值 `auto-decided` / `auto-evidence` / `manual` / `reconcile`（`Option` 是为了让「宿主没给」与「人工裁定」可区分，缺省时前端显示未知）。五个产出点按事实赋值：`coverage` / `send-blocked` / `question` → `manual`，`send-unknown` / `case` → `reconcile`。**`auto-*` 两类没有产出点**：待决队列收的是「要人做」或「要对账」的条目，自动裁决与自动核对在没有委任自动通道时不产生条目——所以四格里两格是「能渲染、产不出」，不用构造值凑满。用例 `dispositions_separate_manual_from_reconcile_and_never_claim_auto` 一次造五类各一条，逐条比对处置，并断言 `all(disposition.is_some())` 且 `none(是 auto-*)`——后一条是防「将来为了四格都有而自报自动处置」。
  - 受限来源：`EvidenceStamp` 加 `restricted: bool`（`false` 不序列化，既有响应形状不变）。`GET /delivery-tracking/{id}` 在「按目标放行」分支里把保留下来的证据改写成 `source="restricted"`、`observed_at=""`、`restricted=true`，`revision` 保留——结论要靠它对上证据，裁掉它等于让人无法核对。用例 `a_customer_collaborator_gets_redacted_evidence_stamps`：客户协作者读到的每条证据都是受限形态且 `revision` 非空；同一跟踪项由项目成员读仍是 `connector` + 真实时间 + `restricted=false`。裁剪留痕是刻意的：空串不写 `restricted` 会被读成「没采到」，那是另一个意思（该去查数据，而不是去要权限）。
  - 前端判断：`disposition.ts` 只认四个字面量，其余（含缺省、未知码）返回 `null`；`visibleActions` 在对账处置下把 `send` / `resend` 从动作集合里**剔掉**——首行动词、默认动作、首屏分组都跟着这个集合走，所以「隐藏直接重发」改的是选项本身，不是加一句劝告。`splitManual` 恒返回三列（补资料 / 批准动作 / 签署目标），空列写「这一条不需要」，不隐藏——隐藏会让人以为这一类不存在。
  - 前端画法：卡片新增第 0 段「怎么处理」（排在证据之前，因为它是用户第一个问题）。`manual` 三列分列；`reconcile` 三条——结果待核对（既不等于没发出去也不等于已送达）、不提供直接重发、可查证/提交具名证据/移交；`auto-decided` 报「已按策略裁定，不需要你在本屏决定」+ 策略与结果未知；`auto-evidence` 报「只需确认来源是否可用」+ 受限来源不展示名称、地址与时间；未知写「处置类别未知（宿主未给，或给的是界面不认识的码）；界面不按待决类型反推」。
  - 硬闸：`screen32.buildDecisionSubmission` 对「`reconcile` + 重发码」直接拒绝（`结果未明时不得直接重发…重发会变成第二次外发`）。界面藏按钮是呈现，闸门在提交体装配处——判据是同一个处置值，不是两套。
  - 四处不泄露：**接口响应**＝上面那条宿主用例；**辅助文本**＝`evidenceSummary`（全受限时不写条数，条数本身也是来源信息）；**通知**＝`evidenceNotice`（同样不写条数、不写类别）；**页面**＝交付物详情新增「证据时间线」区（详情 DTO 不含 evidence，改成取 `/delivery-tracking/{id}`，取不到时写「读不到」而不是「没有证据」）。三条纯函数各有用例，断言受限输出里不出现 `connector`/`manual`/`internal`、不出现任何时间、全受限时不出现数字。
  - 实测：前端 `npm test` **149 passed**（上轮 135，+6 `card` +7 `evidence` +1 `screen32`）；`npm run typecheck` 0 / `npm run build` 0；库全量 `cargo test --workspace --no-fail-fast` **2360 passed / 0 failed / 4 ignored**（66 套件；上轮 2358 + 本轮 2 条）；`cargo test -p xtask` **96 passed**；`cargo test -p bod-app --test openapi_contract` **11 passed**（`BOD_BLESS_OPENAPI=1` 重生成后逐字一致）；fmt（根 + 壳）0 / clippy `-D warnings` 0；`--self-test` / `verify --stage P0` / `migration-check`（59 脚本 121 表）/ `reach --check`（新增 0·未录 0·退化 0·待更新 0·消失 0）/ `verify-index` / `workbench-dto --check`（**88**，+`DecisionDisposition`）/ `purpose-check --check` 全 0；`openspec validate --all --strict` 27 passed。
  - **真窗口起初无读数**：`window_smoke` 两条都在 240 秒超时。诊断见报告 §20.5：壳已连上宿主、WebView2 子进程已创建，但 `App::build` 不返回（`setup` 钩子不执行）；换空页面、换干净 user data 目录、改成可见窗口都一样，所以与本轮改动无关，是构造窗口阶段的阻塞。当时如实记为缺项，不冒充通过；后续已取得读数，见下一条。
  - 同日复测三次（报告 §20.5.1）：① 隐藏窗口 + `setup` 挂点、新 target 目录全量重编 10m17s → 两条超时；② 把这两处改动**全部撤回**成「可见窗口 + `on_page_load`」（当天早上通过过的形态）、重编 39.75s → 单条仍超时；③ 机器无 `LogonUI`、`explorer` 在 session 1（没锁屏），全机 27 个 `msedgewebview2` 没有一个的 `user-data-dir` 指向 `dev.bod.desktop`。第②组把「是不是我自己改坏的」这个疑点排除了——**阻塞与本轮改动无关**。工作区取第②组形态（唯一通过过的形态），第①组那两处未验证的改动不留；`window_smoke.rs` 保留首行断言与「壳已退出就早失败」，它们只让失败更快更清楚，不改变通过条件。§20.5.2 补一组探针读数（跑完已回滚）：`build()` 打印到「context 已生成」后再无输出、`setup` 从不执行、零 `page_load` 事件；同期进程树里 WebView2 浏览器进程与 gpu/utility/crashpad 都在，**但没有 `--type=renderer`**——页面从未渲染，这正是用户看到的空白窗口，也是烟测 240 秒无报告的同一根因。换全新 `WEBVIEW2_USER_DATA_FOLDER` 同样卡在同一处，故排除 profile；运行时版本/注册表/策略均正常。**真因见报告 §20.5.3，推翻了此前「运行时状态坏了」的判断**：浏览器进程被注入了本会话客户端自带的 `tsbx.dll`（`…\WorkBuddy\versions\5.12.3\…\sandbox\5.12.11\tsbx.dll`，与客户端 5.12.3 同为当日 20:50:37 落盘），系统事件日志记 `msedgewebview2.exe` 在 `msedge.dll` 偏移 `0xea7807f` 处 `0xc0000005` 崩溃（两次同偏移）；`AppInit_DLLs` 为空故非系统级注入，注入只发生在从该客户端环境派生的进程上（`powershell` / `bod serve` / 壳都有，`explorer` 与早在跑的其它 webview 都没有）；其 `tsbx_rules.json` 的 `white_process` 含 `msedge.exe` / `chrome.exe` 却**缺 `msedgewebview2.exe`**（`default_action="ask"`）。正对照：只给浏览器进程加 `--no-sandbox`，页面立即渲染，真窗口读到 `state=127.0.0.1:64629 · pid 41776 · 已有宿主（外部）`、`tabs=[交办, 待我决定, 交付物, 数据与连接]`、交办页四个标题、`error=None`；`--disable-gpu`、全新 profile、把窗口改到 `setup` 里建（已回滚）均无效。**不把 `--no-sandbox` 写进 `tauri.conf.json`**：为一台机器的注入故障对全部用户关掉 renderer 沙箱，是拿安全边界换绿灯，需单独决策。
  - **真窗口已取得读数（同日 23:14，报告 §20.5.4）**：加 `WEBVIEW2_ADDITIONAL_BROWSER_ARGUMENTS=--no-sandbox` 绕开客户端注入后，`cargo test --test window_smoke -- --nocapture --test-threads=1` → **`test result: ok. 2 passed; 0 failed`**（4.43s）。不只绿字，业务读数：`assign_submit` 的 `outcome="accepted"`、提示「已受理 · 意图 send-0bd2dc9f… · 送达状态 unknown」；`assign_import` → `dt-2599… · 修订 1 · 新建`；`assign_observe` → 「跟踪项修订 1 · 结论已按新证据重算」；`assign_draft` → 「状态 draft · 未提交（不会自动批准，也不会自动发出）」；`decisions_view` → `rows=2 / first_lines=["补证观察 · acme/prod","补证观察 · acme/prod"] / waiting=0`；`deliverables_view` → `rows=2 / summary="同步列表共 2 行 当前视图：全部可见项目"`；`csp_blocks_inline_script` → `inline_script=blocked`；`session_key_not_in_dom` → `html_len=3951 / key_present=false`。2.1 那条首行断言（`first_lines.len()==rows` 且每条含 `" · "`）因此在真 WebView2 DOM 上成立，不再只是 SSR 字符串。**前提要写清**：这个读数靠环境变量绕开注入才拿到；不带该变量的默认调用在本会话仍阻塞。该变量只为诊断/取读数，不写进 `tauri.conf.json`，也不写进测试夹具——对全部用户关掉 renderer 沙箱不是本轮能决定的事。
  - **未闭环**：① `auto-decided` / `auto-evidence` 无宿主产出点，四格里两格「能渲染、产不出」；② 受限来源只覆盖「按目标放行的客户协作者」一种无权形态，委任到期、撤权、跨主体转移都没覆盖；③ 页面的证据区只有 SSR/纯函数级断言，没有真浏览器 DOM 断言（SFC 在 `node --test` 里没有编译器）。**2026-12-05 复核：这一条当前做不出来，两个前置都没有**——(a) 真窗口的会话主体恒为本机主体（`host_handshake::local_principal_id()` 取 `USERNAME`，握手不接受主体声明），没有「以客户协作者身份登录」的路；(b) `customer_bindings` 只有测试夹具在写，CLI 与 HTTP 都没有绑定入口（`member` / `operator` 是成员与发布操作人，不是客户绑定）。硬做只能靠改库塞一行绑定，那正是本仓明令禁止的「库里手抠」，且造出来的读数证明不了产品路径能给出受限视图。要补得先有客户协作者的登记入口与多主体会话（与 1.9 的限域链接同源）；④ 真窗口门禁起初阻塞、后已取得读数（`2 passed`，含 `outcome=accepted`），但须绕开客户端注入才能跑（见上条），默认调用在本机仍阻塞——属机器环境缺陷，不是仓库缺陷；⑤ 「禁止重发」挡在界面与提交体装配处，宿主侧没有 disposition 级的 `send` 拒绝（宿主当下本来也不从决策入口派发 `send`，属另一层）。判据三条与出口两项现在连真窗口都有读数（不再只是 SSR 字符串），但①是事实缺口（两格能渲染、产不出）、③⑤是证据强度与宿主能力缺口，故仍不勾选。

- [ ] 2.3 实现五节点时间线（问题已登记 → 答复已裁定 → 已送达 → 执行已接续 → 结果已核验），节点附时间、来源与证明范围；缺节点显示待确认；拒绝、撤销、被新修订取代有独立结局。
  - 判据：只读端显示「已答复，接续待确认」；宿主回执不冒充执行接续；并发答复只保留一条有效决定，另一端保留未发文字并提示差异。
  - 出口：按 `v16_t1` 回归的时间线断言 + 双端并发夹具读数。
  - 落地进度（2026-12-05，未勾选）：新增 `bod-app::decision_timeline`——五个节点固定顺序（`issue-registered` / `decision-resolved` / `delivered` / `execution-resumed` / `result-verified`），四类证据是四个独立入参，**在类型上使「拿宿主受理顶替对端送达」做不到**；缺证据的格子停在 `Pending` 并写明缺什么；终止结局截断旧答复的后续格子，不把宿主受理写成执行接续。
  - 装配 `workbench_ia::attach_timeline`：裁定证据取 `manual` 补证观察，送达只认出站状态 `confirmed`（`prepared` / `dispatched` / `unknown` 都不算），接续取 `connector` 观察，核验取目标的 `covered` 结论；受限证据只确认「有一条证据」，类别与时间按权限裁掉，不因进入时间线而重新披露。五个节点进入 `DecisionItem.timeline` 与 `timeline_headline`，前端 `card.ts` 第七段渲染，`cardview.ts` 给每个节点挂 `data-node-id` / `data-node-state`，首屏单独一行显示结论。
  - **红得对**：把 `attach_timeline` 临时改成 `input.delivery = input.resolution.clone()`（受理冒充送达），`v16_t1_timeline_does_not_claim_delivery_from_a_host_receipt` 立刻红在「已送达」格期望 `Pending` 实得 `Confirmed`；还原后 12 条 `v16_t1` 用例全绿。反证只改装配，不放松断言。
  - **④已补（2026-12-05 第二轮，终止事实源接线）**：原先 `attach_timeline` 里 `input.terminal` **从未赋值**——规格 §35「拒绝/撤销/被新修订取代 MUST 记录终止原因并停止旧答复投递」在纯逻辑层有读数，产品装配路径却永远走不到。现从 `delivery_corrections` 接事实：`TrackingRead` 新增 `list_corrections`（默认空，测试替身不必实现），`SqliteStore::list_corrections` 按公司全量读更正，`DecisionSources` 增 `corrections`，`attach_timeline` 只按 `previous_send_intent_id` **精确匹配** send 类待决（`send-blocked:` / `send-unknown:`），撤回写「答复已撤回：」，取代写「答复被新修订取代（草稿号）：」；同跟踪项下另一份答复、以及 coverage 缺口都**不接终止**——更正改的是那份答复，不是缺口，缺口仍需人补证。后三格标 `Terminated`、清掉旧投递时间，结论行写「已终止：旧答复停止投递，后续进度待核对」。
  - 用例：`v16_t1_withdrawn_answer_terminates_only_the_matching_send_timeline`（撤回只截断匹配的那条，另一份答复与 coverage 缺口逐格无 `Terminated`）、`v16_t1_superseded_answer_names_the_replacement_draft`（取代写出替换草稿号）、`v16_t1_withdrawal_reaches_the_decision_list_from_sql`（真 SQL 插草稿/意图/绑定/更正 → `GET /api/v1/workbench/decisions` 读到 `state=terminated` 三格 + 读端口读到 1 条更正）。**红得对**：把终止接线临时关掉，撤回用例红在结论行 `待裁定，接续未开始` vs `已终止…`；还原后 `v16_t1` **15 条全绿**。
  - **⑤已补（2026-12-05 第三轮，真窗口逐格 DOM）**：原先逐格断言只在 SSR 字符串上，真窗口只读到收起态的一句话结论。现真窗口 smoke 新增 `decisions_timeline_expanded` 步骤：在 WebView2 里点开每条待决的「为什么需要我」，采 `[data-section="timeline"] li[data-node-id]` 的 `id` / `state` / `data-unknown` / 文案，`window_smoke` 断言每条待决正好五节点、顺序固定、状态标签与 `data-node-state` 一致、默认夹具下后三格 `pending` 且标未知、送达格写明「不把受理写成送达」、核验格写明「结果核验未知」。**红得对**：临时让采样把缺证据格误报成 `confirmed`，断言红在「已送达」格；还原后真窗口 **2 passed**。此前一条假阳性也如实修正：不许用「不含已核验」子串断言，因为证明范围那句「不证明结果已核验」是诚实的否定句，改判「文案状态标签必须等于 DOM 属性」。
  - **①已补（2026-12-05 第四轮，跨端夹具串接）**：宿主侧 409 带双修订、四表零写入与前端冲突分类此前各有独立用例，但没有共用读数——前端测试手写假 409，宿主用例自说自话。现新增 `apps/workbench/testdata/decision-conflict.json` 存宿主 `v16_t1_mobile_reply_survives_desktop_revision_change` 的真实 409 体（`error` / `decision_id` / `expected_revision="1"` / `current_revision="2"`）：宿主用例逐字段断言真 409 体等于夹具，前端 `submit.test.ts` 读同一份夹具驱动 `classifySubmitFailure` / `readRevisionConflict` / `describeRevisionConflict`，并钉住两版具体读数与 `NO_SELF_RESUBMIT`。**两端红得对**：把夹具 `current_revision` 改成 `9`，宿主用例红在字段比对、前端用例红在具体读数；还原后两端全绿（前端 153 passed）。同一决定在时间线上仍只留一条（宿主用例的幂等键复提断言）。仍未做两进程同时提交的压力复现。
  - **①真并发补（2026-12-05 第五轮，真线程压力）**：此前写入端只有可复现时序的串行 409 与投影层的 `v16_t1_parallel_decisions_keep_exactly_one_timeline`（同一待决两个 view 投影成一条），**没有真并发写读数**。现新增 `delivery_api::tests::v16_t1_two_clients_concurrently_submit_one_decision_keep_one`：两个 OS 线程 + `Barrier` 同时进入 `submit_workbench_decision`，共享同一宿主的写端口（`StoreTrackingRead`/`Mutex<SqliteStore>`）。两端拿**同一把幂等键**（同一决定；回包丢失重试与另一端同时到达）：断言两端都 200、恰好一个 `replayed=false` 一个 `replayed=true`、`delivery_observations` 与 `delivery_command_receipts` 各只 +1、待决总数仍 1。**边界如实记**：两端拿不同幂等键时当前会各写一条——`observe` 不推进修订、真正的「决定受理」动作没接进工作台写端点，这是规格「另一端被要求重新选择」未闭环的根因，本压力用例只覆盖「同一决定不双写」，不冒充它已覆盖。
  - **①红得对**：把 `record_delivery_observation` 的去重闸门临时改成 `classify(None, …)`（关掉幂等重放判定），第二个并发提交因命令回执幂等键冲突回 500 `BOD_WRITE_FAILED`，用例稳定红在「并发提交都应受理」；还原后 `v16_t1` **16 条全绿**。反证只改闸门，不放松断言；`git diff` 确认还原后无残留。
  - **①去库里手抠（2026-12-05 第六轮，真实 link-source 推进修订）**：第四轮的跨端 409 用例 `v16_t1_mobile_reply_survives_desktop_revision_change` 此前用 `UPDATE delivery_tracking SET resource_version = resource_version + 1` **直接改库**造「修订被别人改掉」的时序——复现的是真场景，手段却是测试自己把版本号加一，正好撞在本仓「不库里手抠」的纪律上。现改为桌面端调**真实已 served 写动作** `link-source`（`POST /delivery-tracking/trk-a/links`，`link_body("wp-desktop-change", 1, "k-desktop-change")`）：经 `append_delivery_link` → `bump_delivery_version` 带乐观锁把版本从 1 推进到 2，列表 `expected_revision` 随之变 "2"，手机端仍拿 "1" 提交 → 真 409 双修订 → 跨端夹具逐字段比对。整条链路（桌面真实动作 → 修订推进 → 旧修订被拒 → 差异提示 → 跨端夹具）全走产品路径，夹具读数不变。**红得对**：临时摘掉 `append_delivery_link` 的 `bump_delivery_version`（等价「真实动作不推进修订」），用例红在「列表最新修订必须已变」`left=right="1"`；还原后 `v16_t1` 16 条全绿、`delivery.rs` 仍是会话前既有的 66 行、无反证残留。**边界如实记**：`link-source` 证明的是「另一端真实操作改了修订」，它不是「决定受理」专用动作——工作台决策写端点当前仍只有 `observe`，规格「另一端被要求重新选择」依赖的决定受理推进修订仍无专用产品路径。
  - **①两端接力闭环（2026-12-05 第七轮，方案 A 收敛为用例）**：用户定夺选「补宿主受理动作」，但深入诊断后主动推翻「新建 accept 端点」的初始设想（规格未定义该端点副作用、`result_kind IN ('tracking','candidate')` 改 schema 要迁移、既有 `link-source`/`draft`/`send` 本就是决定受理的真实载体且已推进修订、前端 `screen32` 的 409→刷新回路已存在）——详见工程档案 ADR。缺的不是产品能力，是一条把判据串成可核对业务结果的用例：第四轮直接用 409 体的 `current` 重提，**跳过了「另一端刷新列表拿新修订」这一步**。现新增 `v16_t1_stale_client_refreshes_then_redecides_keeping_its_own_text`：手机打开记下未发文字 → 桌面真实 `link-source` 推进修订 → 手机旧修订 409 双差异 → **手机刷新列表** → 断言 409 体 `current` == 刷新后列表 `expected_revision`（两端读数一致）→ 用刷新值 + 保留文字重提 200 → 观察/回执各只 +1、待决唯一。**红得对**：跳过刷新、用旧修订重提，红在 409 vs 200；还原后 `v16_t1` **17 条全绿**。不造端点、不改 schema、不造假数据。
  - **⑧已补（2026-12-05 第八轮，送达回执跨答复串味 bug 修复）**：追查「已送达」真实事实源时发现 `attach_timeline` 点亮这一格用的是 `intents.iter().find(|i| i.tracking_id == view.tracking.tracking_id)`——按跟踪项模糊取**第一份**意图。但同一跟踪项可有多份答复（V01 甲乙两意图、撤回后重发皆是），一份的 `confirmed` 回执会把同跟踪另一份 `reconciling/unknown` 答复待决的「已送达」格也点亮成 `Confirmed`，证据指向别人的意图 ID——把别人的送达算到本份答复上，违反「UI 诚实反映实际行为」。这与第二刀终止结局早已采用的精确匹配口径**不一致**。现改为从 `item.id`（`send-blocked:`/`send-unknown:` 前缀）解析出本待决的 `send_intent_id` 精确匹配，与终止结局一致。新用例 `v16_t1_delivery_receipt_does_not_leak_across_answers_on_one_tracking`：同跟踪项两份意图（confirmed 在前、unknown 在后），只给 unknown 那份建待决，断言其「已送达」格停在 `Pending`、detail 写明「没有对端送达回执」，且证据不串味。**红得对**：产品代码未改时该用例红在 `left=Confirmed right=Pending`、detail 竟是 `证据：si-confirmed`（缺陷真实复现）；修复后绿，`v16_t1` 18 条全绿。
  - **④已补（2026-12-05 第九轮，人工拒绝走真 correct 端点）**：规格 v1.6.1 §2 与客户端设计 §3.2 要求「人工拒绝 / 目标撤销 / 被新修订取代」三种独立终止结局，但 `delivery_corrections.operation` 的 CHECK 只有 `withdraw`/`supersede` 两值——这是 2.3 任务范围内唯一能靠真实产品路径闭合的缺口。用**新迁移 062 建独立追加表 `delivery_rejections`**（不改 024 的 CHECK、不重建老表、不迁移既有数据——本仓迁移史从无重建先例），走既有 served 的 `correct` 端点按 `operation=reject` 分流写入，读侧 `list_corrections` UNION 两表成统一更正流，`attach_timeline` 按 operation 分支写「答复已被人工拒绝：…」。`correction_id` 与幂等指纹都含 operation，reject 与 withdraw 同键不撞车。新用例 `v16_t1_human_rejection_via_correct_endpoint_reaches_decision_timeline`：前置 SQL 只造「有一份失联答复」状态，终止事实由真 HTTP `correct` 端点写入——断言端点回 200/operation=reject/recorded=true、落库只在 `delivery_rejections`（024 表零行）、决策列表同一待决后三格 terminated 且逐字带终止原因、读端口 UNION 读到 reject、同键重放不写第二条。**两处红得对**：① 关掉接线的 reject 分支，红在 headline「待裁定」vs「已终止」；② 去掉读侧 UNION，红在同样位置（拒绝对读侧不可见）。还原后全绿。契约 `CorrectionOperationCode` / `CorrectionOperation` 均为严格三值联合（无 `| string` 兜底），前端 DTO 重生成、漂移检查 PASS。
  - **未闭环**：①写入端真并发只覆盖「同一决定（同幂等键）不双写」；两端接力已闭合「409→刷新→重选只留一条」，但接受动作靠既有 `link-source`，工作台决策端点本身仍只有 `observe`（不同幂等键并发各写一条是真实现为）；② 只读端「收到答复」用 `manual` 观察模拟，没有真实的对端回执路径；③ 默认夹具里「已送达」恒为待确认（本切片没有真实外发通道），这一格只有纯逻辑正例——第八轮修的是「多答复时不串味」，不是「有真实回执点亮」。④ 本轮已闭合。判据①②仍只有部分读数，故 2.3 整体不勾选。

- [ ] 2.4 实现交办 PM02 变更影响预览：受影响目标、待重验项、成本估计依据与未知项；以当前有效修订展示，范围不明时如实提示；审批以页面引用修订提交，由宿主在线裁决。
  - 判据：影响范围不明时界面不显示确定结论；新旧修订差异与影响依据可展开；补交保留历史。
  - 出口：前端组件测试 + 与 B 端 DTO 一致的修订读数。
  - **本轮核实（2026-12-06，收窄为非目标第 7 项）**：逐文件核对确认本项缺**产品事实源**而非缺用例——
    ① 宿主无 `ImpactPreview` DTO 与端点：全仓「影响预览」三处命中（`delivery_api.rs` 3207 /
    `host_handshake.rs` 367 / `lib.rs` 97）全是材料处置（1.4），与 PM02 无关；
    ② `impact_revalidation`（`DependencyEdge` / `ImpactAssessment` / `assess`）属 P3 另一 Change 的
    纯逻辑，只有 `pub mod` 注册，无库层表、无写入者、未 served，不能拿来当本切片的 B 端 DTO；
    ③ 交办页 `screen31.ts` 的 `references` 写死为 `[]`，没有「上传完成→登记引用」链路（与第 4 项同源）。
    出口要的「与 B 端 DTO 一致的修订读数」没有 DTO 可比；硬做组件测试只能塞造数夹具，违反
    「缺产品事实源的 MUST 收窄进非目标、不用例硬凑」的既定 ADR。关闭条件：有依赖边采集路径与
    宿主影响评估端点后重新评估（与 P3 `impact-analysis` 同源）。读数见报告 §40。本任务不勾选。

- [ ] 2.5 实现场景包真实元数据与附件引用登记：展示标识、版本、适用范围与不可选原因；附件上传完成后登记引用，失败项单独重试；替换写死的 `references: []`。
  - 判据：不可用原因可披露且不越权；引用登记与上传状态一致；失败重试不产生重复引用。
  - 出口：组件测试 + `references` 非空夹具的读回断言。

- [ ] 2.6 实现目标详情修订上下文栏与四类证据来源标注，实际读取 `EvidenceStamp.source`（执行端报告 / 测试结果 / 客户环境观测 / 客户签收）；制品、验收、分发、未知异常分区按 §3.3 显示。
  - 判据：R17 测试通过、甲现场 R16、乙签收 R17 三例分别显示；缺失或撤回标出；客户只见获准目标。
  - 出口：按 `v16_t4` 回归的前端断言 + DTO 来源字段读取证据（不得只在 DTO 存在而前端零读取）。
  - **本轮核实（2026-12-06，收窄为非目标第 8 项）**：「客户签收」部分已由第 3 项覆盖
    （无客户签收回执表）；剩余三类与修订上下文栏同样缺事实源——
    ① `EvidenceStamp.source` 只认 `connector` / `manual` / `internal`，这是**观察渠道**维度；
    规格要的「执行端报告 / 测试结果 / 客户环境观测 / 客户签收」是**内容语义**维度，
    两者不是同一分类：把 `connector` 读成「执行端报告」是把渠道当内容，属造假。前端
    `evidence.ts` 现只显示 source 原文，无法从三值推出四类。
    ② 目标详情 DTO 无修订上下文字段；§3.3 的「验收 / 分发」分区依赖正式签署与获准分发通道，
    均属非目标（无外发通道、无客户签收）。
    关闭条件：观察录入时写入四类来源语义（独立于渠道），且目标详情有修订上下文事实源。
    读数见报告 §40。本任务不勾选。

## 3. P2 — v1.6.1 新增能力（按声明启用，本 Change 只登记判据与前置）

- [x] 3.1 登记并实现待决/接续可选字段的前置存储与 DTO 透传：`decision_ref`、`mandate_ref`、`session_ref`、`source_event_id`、`milestone`，与既有 `authority_epoch`、`expires_at`、`policy_version` 不混写。
  - 判据：停用扩展时仍可交换基础工作包、证据与人工裁定；未知扩展影响安全判定时回退只读或待决；旧记录缺字段显示未知。
  - 出口：迁移回放 + 读回断言；本任务完成不代表声明启用。
  - 落地进度（2026-12-06，已勾选）：迁移 `063_delivery_context_refs.sql` 建 `delivery_context_refs`（追加式：`ref_id` 主键、`UNIQUE(公司, 主体类型, 主体标识, 版本, 写入时刻)`、两个 trigger 拒 UPDATE/DELETE）；值判断在 `bod-app::context_refs`（`ContextRefState` 三态 + `SUPPORTED_SCHEMA_VERSION` + `resume_action_subject_id`），库层在 `store::context_refs`（`record_context_refs` / `load_context_refs`，五个稳定码）。
  - **为什么单独一张表**：待决是**纯投影**（`project_decisions` 从覆盖缺口/发送意图/对账案件/问题四类事实现算，没有自己的表），没有表可加列；而这五个是**上下文引用**（引自哪儿），与 `authority_epoch` / `expires_at` / `policy_version`（谁有权、何时失效、按哪版策略）是两类东西——混在一处，读的人会把「引用了某份委任」读成「持有该委任的授权」。这一条就是判据里「不混写」的落地形态。
  - **判据①读数两半**：① 静态——`context_refs_are_passed_through_and_do_not_change_the_decision` 把写法前后两版待决各自摘掉 `context_refs` 键后**逐字相等**（摘要 / 动作 / 处置 / 修订 / 时间线都不受扩展影响）；② 动态——同一条用例在写入引用后真提交一次 `observe`，返回 200、`replayed=false`、`dispatched=true`，即「装了扩展人工裁定仍可交换」。
  - **判据②读数**：`future_context_schema_is_reported_as_unsupported_on_the_read_face` 写一条 `schema_version = 2` 的引用，读面报 `state=unsupported`、`schema_version=2`、五个字段一概不给，且 `available_actions` 变为 `[]`（**回退只读**）——摘要、处置、预期修订逐字不变（事实不因读不懂扩展而变）。判据给的是「只读**或**待决」，本实现选只读。
  - **判据③读数**：没登记时读面给 `absent`（`state=absent`，不是空结构）——「查过、没有」是已知事实；前端 `contextRefsLine` 据此写「未登记（宿主查过，这条没有）」且**不标未知**。反向守卫：旧宿主不带该键时写「上下文引用未知（宿主未给）」，不写成「没有」（`反证：旧宿主不带 context_refs 键时写未知`）。
  - **接续面**：`ResumeUnknownAction.context_refs` 由 `inspect_resume` 装配时填充。主体标识用 `resume_action_subject_id(事件, 目的地)`——**不能用事件标识单键**：同一事件发往两个目的地是两条动作，单键会让两条共享同一份引用。这条是实跑撞出来的：夹具里 `other-channel` 那条事件的 `event_or_command_id` 与 `channel-acme` 相同，单键读法让「另一条也被点亮」。
  - 写入原语只有库层（`record_context_refs`），**没有产品写入路径**——本任务只做前置，不启用；`mandate_ref` 等真实值要等切片 3 接委任。
  - 实测：`cargo test -p bod-app --lib -- context_refs future_context_schema resume_identifies only_unsupported` → **17 passed / 0 failed**（纯逻辑 5 + 库层 8 + 待决面 2 + 接续面 1 + 复活守卫 1）；前端 `npm test` **159 passed**（上轮 157，+2 条 `contextRefsLine`）/ `typecheck` 0 / `build` 0；真窗口 `window_smoke` **2 passed**（8.24s，证据段四行、第四行「未登记」不标未知）；契约 `openapi_contract` **11 passed**（重 bless，组件 93 → **95**：`ContextRefView` / `ContextRefState`）；`workbench-dto --check` 95 组件。
  - **红得对**：把 `requires_degrade()` 临时改成恒 `false`，`future_context_schema_...` 与 `only_unsupported_requires_degrade` 两条同时红，失败体直接打出 `available_actions:["observe"]` 而期望 `[]`；还原后 17 全绿。
  - **未闭环 / 边界**：① 五个字段本版不参与任何判定，`context_refs` 只透传不消费——「引用某份委任」与「持有该委任的授权」的联动属切片 3；② 写入无产品路径（无 HTTP 端点、无界面入口），只有库层原语，`mandate_ref` 的真实值要等委任接入 served；③ 前端只在待决卡片的证据段读它，接续面（`resume` 视图）尚未有界面消费；④ 本任务完成**不代表声明启用**：`proposal.md` 未把它记入任何 Supported 升级。

- [ ] 3.2 登记一次性授权的范围、有效期、使用次数、预算与 authority_epoch 校验，预留—释放—对账；换接收方重新判定复用 SB06。
  - 判据：未外发且被阻断时释放预留；结果未知保留占用直至对账；并发同范围请求只产生一个有效待决；接收方改变后重新判定。
  - 出口：PRIV-T3 人工路径读数；执行端路径标 `planned`，切片 3 声明后另立 Change。

- [ ] 3.3 登记受控学习最小实现：`decision_ref` 关联建议、最终选择、观测结果与后续更正；生成时证据版本快照；影子建议或有界试点；回退条件与批准人。
  - 判据：历史资料不能推断另一动作结果时标不可评价；结果与采纳分开计；候选未晋级时不影响基线；V16-T8 有可追溯读数。
  - 出口：切片 4 的独立 Change 出口；本 Change 不实现、不宣称。

- [ ] 3.4 登记执行端画像四列表（声明 / 实测 / 当前会话能力 / 当前授权）与 H-T1、V16-T7 判据：过期观察回未知，实测失败阻断依赖派发；只读端显示「已送达，接续待确认」。
  - 判据：有授权但恢复实测失败时派发被宿主阻断；页面四列分别来自不同事实源，不以声明代替实测。
  - 出口：切片 3 的独立 Change 出口；本 Change 不实现、不宣称。

## 4. 出口与门禁（每个里程碑闭环）

- [x] 4.1 每个里程碑完成一次全量门禁并留读数：fmt、clippy `--workspace --all-targets -D warnings`、`cargo test --workspace`、`verify --stage P0`、`self-test`、`migration-check`、`reach --check`、`bod verify-index`、`openspec validate --all --strict`、前端 typecheck / test / build、`workbench-dto --check`、`purpose-check --check`；涉及桌面壳时重跑 `window_smoke`。
  - 判据：全部 rc=0 或明确的全绿读数；本机 LNK1104 用 `--no-run -j 1` 预链接收敛，抢锁 `os error 5` 单跑复验，不放宽断言。
  - 出口：报告写入 `docs/reports/`，README / tasks 同步实测读数；`docs/` 按仓库约定不入库。
  - 归档前全量门禁读数（2026-12-06，报告 §45）：预链接 `-j 1` 一轮收敛（rc=0）；
    fmt 根+壳 0 / clippy `--workspace --all-targets -D warnings` 根+壳 0；
    `cargo test --workspace` **2413 passed / 0 failed / 4 ignored**（66 套件，11m41s；含 xtask 96 passed，
    `reach::repository_scan_is_self_consistent` 单条 212s）；前端 typecheck 0 / test passed / build 0；
    `verify --stage P0` rc=0（G-1c 105 / G-1f 0 Supported · 6 Unverified / G-50 N/M/K=91/92/68 PASS）；
    `migration-check` 62 脚本/124 表；`reach --check` 0/0/0/0/0；`--self-test` 0；`bod verify-index` G-50 PASS；
    `workbench-dto --check` 105；`purpose-check --check` 0；`openspec validate --all --strict` **27 passed / 0 failed**；
    真窗口 `window_smoke` **2 passed**（8.58s，带 `WEBVIEW2_ADDITIONAL_BROWSER_ARGUMENTS=--no-sandbox`
    绕开本机客户端注入，`BOD_BIN` 指向 `bod-target/debug/bod.exe`）。全部门禁 rc=0，无放宽断言。
    出口读数写入 `docs/reports/v16-slice1-alignment.md` §45；本仓无 README.md，tasks 即读数载体。

- [x] 4.2 每个里程碑一次 commit + push，并用 `api.github.com` 核对远端 sha；未明确授权提交时不执行 git 写操作。
  - 判据：远端 sha 与本地一致，提交标题 UTF-8 原始字节核验通过，`git status -sb` 干净。
  - 出口：提交哈希与推送记录写入当日日志。
  - 勾选依据（2026-12-06）：用户显式「提交」授权后执行。commit `dc43891f12f6fbe7beaf23214cb1efedc7437c73`
    （36 文件 / 5062 insertions / 74 deletions），SSH IP 配方 push `bbf5470..dc43891 HEAD -> main` rc=0；
    远端 sha 用同链路 `git ls-remote` 实测 = 本地 HEAD = `origin/main` = `dc43891...`
    （api.github.com 当日触发匿名限流，200 但返回 rate-limit JSON，故改用 ls-remote 核同一事实）。
    提交标题 UTF-8 原始字节核验通过（`utf8_ok=True`，83 字节，中文多字节序列正常）；
    `git status -sb` 为 `## main` 干净。提交哈希与推送记录写入当日日志 §10。
    提交前 message 曾混入字面 `@`（bash 不识别 PowerShell here-string），未 push 时 amend 修正，远端只见修正后标题。

- [x] 4.3 能力矩阵独立评审：依据出口证据逐项决定是否从 `Unverified` 升格；代码合入、测试通过、窗口冒烟均不自动升格。
  - 判据：矩阵仍为 `0 Supported / 6 Unverified` 或附独立评审记录后的逐项状态；不把「测试通过」写成「能力被独立验证」。
  - 出口：`docs/spec-notes/p0-support-matrix.md` §17 的更新与评审链接。
  - 归档状态（2026-12-06）：未勾选——升格需独立评审，不能自评；本 Change 归档时矩阵保持
    `0 Supported / 6 Unverified`，不因代码合入/测试通过/窗口冒烟自动升格。归档后由独立评审决定是否升格，
    触发条件见报告 §43.4。
  - 勾选依据（2026-12-06）：独立评审记录 `reviews/v16-slice1-alignment-independent-review.md`
    （从 `docs/reports/` 副本迁入版本库）逐行复核六行，结论全部维持 `Unverified`；`§17` 已追加
    「独立评审维持」追溯链接，计数块仍为 0 Supported / 6 Unverified。**勾选只表示独立评审已发生且
    结论为不升格，不表示任何能力升格**；升格仍须另一次独立评审并同步改 `[G-1f]` 及 self-test。

---

> **归档登记（2026-12-06）**：本 Change 归档时账本 **7/25 已勾、18 项未勾**
> （此前多轮写的「X/22」分母有误，实际总数为 25 项——archive 输出「7/25 tasks」印证，
> 更正见报告 §45.0）。未勾项按 P9/P8 归档先例如实随归档保留（P9 归档时勾48/未勾5），分四类：
> ① **无产品路径 6 项**（1.1/1.2/1.3/2.4/2.5/2.6，主体已收窄非目标，关闭条件见报告 §43.3）；
> ② **实现有真实缺口 8 项**（1.7/1.8/1.9/1.10/1.11/2.1/2.2/2.3，判据多数有读数，
>    剩语义/证据强度/设备身份缺口，其中 1.11① / 2.1① / 2.3③ 的部分已收窄）；
> ③ **登记任务 3 项**（3.2/3.3/3.4，出口在本 Change 外，无代码落地不空勾）；
> ④ **4.3 治理项**（独立评审未安排）。
> 归档**不**等于这些任务完成或升格——它们以「已知缺口 + 重评触发条件」形态随归档保存，
> 归档后任一非目标的关闭条件被满足时，按报告 §43 重评。全量门禁读数见报告 §45，
> 归档操作与库存变化见 §45.5。

> **2026-12-06 补记（归档后）**：4.3 已按版本库中的独立评审记录
> `reviews/v16-slice1-alignment-independent-review.md` 收口勾选，结论维持
> `0 Supported / 6 Unverified`。归档登记里的「④ 4.3 治理项（独立评审未安排）」是归档当时的事实，
> 以本补记为准；勾选只表示独立评审已发生且结论为不升格，账本因此从归档时的 7/25 变为 8/25。
