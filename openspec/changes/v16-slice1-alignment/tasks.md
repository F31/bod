# Tasks: V1.6.1 切片 1 对齐

> 规格来源：《bod 客户端设计》切片 1 · v0.6（2026-12-02）、技术架构规格 v1.6.1 §4.8/§4.9、协作规范 v1.6.1 §二之五/§二之六。全部用例与门禁初始 `planned`，未取得真实运行读数前不得勾选；设计完成、schema 入库、测试文件存在都不是出口。能力矩阵保持 `0 Supported / 6 Unverified` 直到独立评审。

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

- [ ] 1.4 实现材料处置三分开：从目标移除引用、撤销访问、删除源材料；确认前预览对其他目标、共享引用、缓存、索引、备份和已导出副本的影响，其他客户信息按权限裁剪。
  - 判据：甲引用移除后失去预览 / 搜索 / 下载，乙仍可核验；删除仅在无有效引用且满足保留条件时执行；预览中「不明」保持不明，不写成确定清除。
  - 出口：PRIV-T2（两客户夹具 + 恢复备份前后读数）。
  - 落地进度（2026-12-03，未勾选）：迁移 `059_material_disposal.sql` 建四表——`materials`（本体与保留期）、`material_references`（目标引用，UNIQUE(公司,目标,材料)）、`material_access_grants`（主体级共享访问）、`material_disposals`（处置台账，追加式）；引用与访问禁止 DELETE（只停用），台账禁止 UPDATE/DELETE。
  - 判定层 `bod-app::material_disposal`：`read_verdict` 的判定顺序本身就是三分开的实现——**先判共享访问、再判引用移除**，所以「移除引用」不会顺手达到「撤销访问」的效果；三种读面（预览 / 搜索 / 下载）共用同一组事实，不各判一套。`ImpactClearance` 四态（已清理 / 待到期 / 无法控制 / 不明），`preview()` 按动作给三份不同的影响清单，`summary()` 分开计数，`is_only_cleared()` 用来证明部分清理没有被写成全量完成。
  - 库层 `store::material_disposal`：装配时按查看者裁剪（内部成员看全部，客户协作者只看绑定客户，无权客户的名称连预览结构都不进）；「其他目标」在装配阶段就排除本次处置对象。三个写入各用一个 SAVEPOINT：no-op（已是目标状态）不写台账不写审计；**删除被门禁拒绝时写 `outcome = refused` 台账 + `decision = denied` 审计**——「试着删过但没删掉」与「从来没试过」必须能分开。删除门禁在事务内重算，不信预览。新增三个审计动作 `remove-material-reference` / `revoke-material-access` / `delete-material`。
  - 实测：`cargo test -p bod-app --lib material_disposal` → **16 passed / 0 failed**（纯逻辑 9 条 + 库层 7 条）；全量库回归 `cargo test -p bod-app --lib -- --test-threads=4` → **1763 passed / 0 failed / 2 ignored**（948.05s）；全量工作区 66 目标 → **2334 passed / 1 failed**，唯一失败是 `bod --test git_commit_source_cli` 的宿主连接抖动（2 例，与本次改动无关的既有问题，读数见报告 §10.5）。其中两客户夹具（甲 `customer-a` / 乙 `customer-b` 共用一份材料）覆盖：甲移除引用后三种读面全部关门、乙仍可核验、源材料因仍有生效引用而删除被拒；共享访问撤销与引用移除各留一条台账、互不覆盖；保留期内删除被拒、到点才执行、删除后所有路径都读不到；无权客户目标名不出现但给出条数；台账与引用改写/删除被 trigger 拒绝；缺字段与不存在的引用在动库前报错。
  - **未闭环**：① 出口要求的「恢复备份前后读数」依赖恢复路径（任务 1.5 先重放撤销/删除记录再开放读取），本条只做到备份影响项的如实标注（`backups` 表没有保留期列，库层装配出的窗口恒为未定 ⇒ 真实路径只会出「无法控制」，`PendingWindow` 目前只在纯逻辑层可达，这一点不能当成已覆盖）；② 没有 HTTP 端点与设置页入口，处置只能从库层 API 发起；③ 已导出副本仍无登记表，预览按「不明」处理而非「没有副本」。判据三条已有真实读数，但出口件缺一项，不勾选。

- [ ] 1.5 实现处置回执与恢复顺序：逐项列出已清理 / 待清理 / 到期处理 / 无法撤回；恢复流程先重放撤销与删除记录再开放读取，水位不可确认时限制对外读取。
  - 判据：回执四态与观测一致；恢复后撤销记录先生效，甲仍不可读、乙仍可核验；进度未明的条目保留待核对。
  - 出口：PRIV-T2 恢复路径测试 + `cargo test -p bod-app` 命名用例；审计日志只留主体、决定、时间与受控引用。
  - 落地进度（2026-12-03，未勾选）：迁移 `060_material_disposal_receipt.sql` 建三表——`material_disposal_receipts`（一次处置一条回执，`disposal_id` UNIQUE）、`material_receipt_items`（逐项：`area` / `state` / `due_at_ms` / `detail` / `redacted` / `position`）、`material_recovery_runs`（水位、重放到的位置、`reads_state`）；三表都禁 UPDATE/DELETE。
  - 回执在**处置写入时冻结**，不做事后重算：重算会随环境漂移（备份到期、缓存被清），同一次处置前后能读出两种结果，而规格要的是「重连后读回与首次一致」。`receipt_id` 由 `disposal_id` 派生，重放与重试都写不出第二条。
  - 五态映射：`Cleared`（已清理）/ `Pending`（待清理，被拒绝的处置整份停在这一态）/ `Scheduled{due_at_ms}`（到期处理，来自 `PendingWindow`）/ `Irreversible`（无法撤回，来自 `Uncontrolled`，即「知道有、管不到」）/ `Unconfirmed`（待核对，来自 `Unknown`，进度未明时保持）。观测优先于预览推导：预览说「会清掉」而实际只排了队，回执记排队。
  - 恢复：`replay_material_disposals` 在同一个 SAVEPOINT 里**全量重放**台账（幂等），再按水位决定 `reads_state`。重放不看水位——少放一条就是让撤销的读权悄悄复活；水位只决定能不能开读。水位判定保守：备份报不出水位、或台账最早一条晚于备份点，都算不可信 ⇒ `restricted`。
  - 受限是全局闸门：`ReadFacts.reads_open = false` 时三读面对所有人一律 `Denied(RecoveryUnverified)`，先于「已删除 / 引用已移除」这些个体判据——否则读者会以为恢复已完成、只是这份没了。`reads_open` 只认最近一次恢复批，旧批次的 `open` 不能覆盖后来一次水位不明的恢复。
  - 实测：`cargo test -p bod-app --lib material_disposal` → **27 passed / 0 failed**（纯逻辑 14 条 + 库层 13 条，本轮新增 11 条）；全量库 `cargo test -p bod-app --lib -- --test-threads=4` → **1774 passed / 0 failed / 2 ignored**（925.43s）。
  - **未闭环**：① 出口要求的「PRIV-T2 恢复路径测试」目前是**库层模拟恢复**（用一条 SQL 把引用写回 `active = 1` 代表备份回滚），不是真备份/真恢复流程；② 仍无 HTTP 端点与设置页入口，回执与恢复只能从库层 API 发起；③ 「到期处理」的到期时刻来自预览推导，系统没有到期后的自动复核，`scheduled` 不会自己变成 `cleared`。判据三条有读数，出口件不满足，不勾选。

- [ ] 1.6 固化 V16-T1 命名出口用例：手机答复窗口开放时桌面并发修改目标修订。
  - 判据：回执绑定旧问题；出现新旧差异提示；发布动作数为零；旧批准不能随草稿自动提交。
  - 出口：`cargo test` 按 `v16_t1` 可检索的用例 + 报告读数；反证（旧修订答复被拒）必须入账。
  - 落地进度（2026-12-04，未勾选）：先补出口缺的那半截——`409` 原先只回一个码，客户端拿不到「哪一版过期了」，所以「新旧差异提示」当时没有可断言的字段。现在 `DECISION_REVISION_CONFLICT` 带响应体 `{error, decision_id, expected_revision, current_revision}`（`DecisionRevisionConflict`）；不带摘要、客户名、材料标识。因为 `RouteError` 是 `Copy` + 全静态字段，改走 `Reply::Json` + 新增 `json_status` 助手，传输层仍按状态码记 `failed`。契约与生成物同步：`verification/openapi.json` 重生成并声明 409 体，`apps/workbench/src/generated/api.ts` 重生成（87 个组件）。
  - 用例 `v16_t1_mobile_reply_survives_desktop_revision_change`：手机记住修订 → 桌面推进 `delivery_tracking.resource_version` → 手机按旧修订提交。四条判据分别断言：`decision_id` 绑回原待决；`expected_revision` / `current_revision` 同时在场且不等；`delivery_observations` / `delivery_send_intents` / `delivery_drafts` / `delivery_command_receipts` 四表计数不变；待决 `id` 与 `summary` 未变、同一把幂等键未被占用（刷新后同键提交受理、`replayed=false`、时间线只多一条）。反证即第三组断言：旧修订 409 且零写入。
  - 实测：`cargo test -p bod-app --lib v16_t1` → **1 passed**；`--lib workbench_decision` → **5 passed**（含改造后的 4.3，原来只看 `err.code`，现在必须读响应体）；`--test openapi_contract` 11 passed；`workbench-dto --check` PASS（87）；前端 typecheck 0 / `npm test` 81 passed。门禁 fmt / clippy / self-test / verify P0 / migration-check / reach / verify-index 全 0，openspec 27 passed。
  - **未闭环**：①「发布动作数为零」的边界是四张表，不含真实外发通道计数（本切片不发外网）；②「旧批准不随草稿自动提交」是间接表达，没跑「旧批准塞进草稿再 `send`」的端到端路径（`send` 侧另有 `text_revision` / `evidence_revision` 校验，但不能拿它当本条读数）；③「并发」是顺序模拟，未做两进程同时提交的压力复现；前端尚未读取该 409 体（属 1.9 / 1.11）。

- [ ] 1.7 固化 V16-T4 命名出口用例：执行器完成、CI 通过、客户 A 仍运行旧版。
  - 判据：三条事实分别呈现且互不推导；客户目标保持未满足；没有客户已使用的验收回执；部署命令专项仅对声明该能力者适用（本切片为不适用）。
  - 出口：按 `v16_t4` 可检索的用例 + 三事实读数；复用 `target-facts` 的「当前事实 vs 观察」口径。
  - 落地进度（2026-12-04，未勾选）：三条用例同前缀可检索——`delivery_api::tests::v16_t4_executor_done_ci_passed_customer_still_on_old_version`（三格读数 + 结论 + 回执缺席 + 无 deploy 动作）、`v16_t4_facts_do_not_derive_from_each_other`（反例：只动现场 → `covered`；只动验证 → `pending-verification`；另一格逐字不变）、`coverage_receipt::tests::v16_t4_executor_and_ci_do_not_word_a_fixed_claim`（纯逻辑：制品已提供 + 现场回滚 ⇒ `ProvidedPendingVerification`，现场观察到也只是 `AwaitingCustomer`，缺客户验收回执就不出 `Fixed`）。
  - 「客户仍运行旧版」的落库形态：本仓观察只有 `deployment` / `rollback` / `manual-evidence` 三种，没有「制品已产出但客户没装」这一种，所以这一格写成**回滚观察**（`rev-old`），结论 `pending-verification`、原因含「回滚」。夹具 `store_v16_t4(rollback, verification_state)` 一个函数摆出三组事实：分发 `disp-t4`（执行器完成，`rev-1`）、验证记录（CI，按制品修订归属）、部署/回滚观察（现场）。
  - 部署命令专项：本切片的动作码只有 `link-source` / `draft` / `send` / `observe` / `target-facts` / `correct`，没有 `deploy-*`；CLI 的 `deploy-correct` 需部署授予（另一个主体）。用例读**跟踪项视图**的 `allowed_actions`（详情视图没有该字段）断言无 `deploy` 前缀，把「不适用」变成可断言的读数。
  - 实测：`cargo test -p bod-app --lib v16_t4` → **3 passed**；库全量 `cargo test -p bod-app --lib -- --test-threads=4` → **1780 passed / 0 failed / 2 ignored**（391.28s，比上一轮 1776 多 4 条，正好是 1.6 一条 + 本条三条）；全量工作区 `cargo test --workspace --no-fail-fast` → **2352 passed / 0 failed / 4 ignored**（66 套件，13m52s）；`cargo test -p xtask workbench_dto` 7 passed（顺带修掉组件数 86→87 的漏项）。
  - **未闭环**：① 覆盖判定**不比较**部署观察的制品修订与交付修订——同一目标只要有一条 `deployment` 观察就视为现场生效，若「仍运行旧版」被记成一条旧版部署观察，会判成 `covered`；修它要把分发的 `artifact_revision` 带进 `coverage_input` 的输入面，属独立变更；② 客户从未装过时判定停在「缺少制品对应关系」，不是「未观察到部署」，两者对读者的含义不同；③ 客户验收回执只有纯逻辑投影（`CoverageReply`），HTTP 面不输出该来源。判据四条有读数，缺口①②与规格「现场仍运行旧版」直接相关，故不勾选。

- [ ] 1.8 固化 V16-T5 命名出口用例：零 Agent 人工作业，移动 Web 补证签署后更正一个目标。
  - 判据：无会话依赖；签署绑定修订与历史；仅受影响目标待重验，另一目标判定与回执不变。
  - 出口：按 `v16_t5` 可检索的用例 + 两目标对照读数；不硬编码判定词，从读路径取 verdict 与证据版本。
  - 落地进度（2026-12-04，未勾选）：先纠正一处口径——`delivery_corrections` **不参与** `judge_coverage`（只进时间线与详情页的更正列表），拿 `withdraw` 演「制品更正」是错的；能驱动判定的只有「新制品的观察 + 该制品没有验证结论」。判定侧结论来自 `verification_records.revision_id = observations.artifact_revision`。
  - 用例 `delivery_api::tests::v16_t5_mobile_signoff_survives_a_later_artifact_correction`：夹具 `v16_t5_mount` 给甲、乙各补一条带 `artifact_revision` 的部署观察与验证记录（既有夹具没有这一列，结论恒 `Unknown`，两目标先到 `covered`）；手机用 `DeviceSignature` 绑甲那份制品的摘要与跟踪项修订号，经 `accept_from_device`（配对 → 移动通道 → 交办权 → 验签）拿到回执 `rcpt-t5-a`；随后只给甲追加 `rev-a2` / `sha256:aaa2` 的部署观察且不给验证记录；最后**换一个宿主实例**读回（同一份 store、新的 bind、不带上一实例的会话状态）。
  - 三条判据的读数：换实例后甲 `pending-verification`、原因「验证结论为 unknown」、决定性证据指向 `obs-t5-a2`；乙 `target` 整格与 `send_intent` 状态（`prepared`）逐字未变；旧签名对 `{sha256:aaa2, 同一修订号}` 返回 `RejectedDigestChanged`，旧回执仍是 `sha256:aaa`，重新签署才生成 `rcpt-t5-a2`。
  - 用例先红，红得对：第一版实跑甲仍是 `covered`（新观察被选成决定性证据，结论却沿用了旧制品的验证）。根因在 `store::delivery::delivery_verification_conclusions` 的「JOIN 后按时间取第一条」——最新制品没有验证记录时整行被过滤，退回到更早制品的 `verified`。第一版改成「按 target 取最新观察」，全量库立刻红两条（C03 的 `passed → unknown`；撤回用例原因从「回滚」变「验证未知」）：回滚观察不带 `artifact_revision`，它说的是「现场退回哪一版」，不声称「这次交付哪份制品」。最终规则：在 `artifact_revision` 非空的观察里取最近一条，再 `LEFT JOIN` 该制品的验证，没有就是 `Unknown`，不往更早回落。
  - 顺带修 `recheck_prompt`：原来只看修订号，制品更正不推进修订号时会回「无需重新核对」，而验签结论是拒绝；改成摘要与修订号任一变都要重新核对并区分两种文案（`const fn` 降为 `fn`）。新增 `mobile_control::tests::v16_t5_recheck_prompt_notices_a_changed_digest`，同一条用例里同时断言「两样都没变」仍回「无需重新核对」。
  - 实测：`cargo test -p bod-app --lib v16_t5` → **2 passed**；库全量 → **1782 passed / 0 failed / 2 ignored**（222.47s，比上轮 1780 多 2 条）；全量工作区 → **2354 passed / 0 failed / 4 ignored**（66 套件，12m52s，比上轮 2352 多 2 条）；fmt / clippy / openspec（27 passed）全 0。
  - **未闭环**：① 签署没有落库——`mobile_control` 是纯值判断，回执只在内存，`delivery_manifests.signature_ref` 没被写入，「签署绑定历史」只做到回执对象带修订与摘要，HTTP 面与库表都查不到这次签署；② 制品更正靠「追加观察」模拟，真实路径应由新分发（`delivery_dispatches.artifact_revision`）驱动，但分发不进判定输入；③ 没有真正的「重验」动作，`pending-verification` 是「缺结论」而非「已排入重验队列」；④「无会话依赖」只证到同进程内换宿主实例，不是跨进程/跨设备，HTTP 面也没有移动端签署端点；⑤ `reach` 基线把 `mobile_control` 从 `test_only` 改成 `live`，是 `delivery_api.rs` 内联测试模块引用造成的（工具不区分 `#[cfg(test)]`），生产路径仍未接线。判据三条有读数，出口件与判据①的「历史」部分不满足，不勾选。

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
  - **未闭环**：① 有效期与证明范围在列表 DTO 里根本没有，展开后这两格只有「未知」——判据允许，但这两格是空的；② 「需要当前用户输入」用的是「有没有可提交动作」，不是「这条是不是派给我的」：前端拿不到当前用户身份，`blocking_actor == 我` 这个判断做不了；③ 展开是组件本地状态，列表刷新后退回收起；④ DOM 断言是 SSR 字符串，不是真浏览器交互——「点开展开」在测试里是构造初值，真窗口那条只读不做点击。判据三条都有读数、出口两项都成立，但①③④是实打实的缺口，故不勾选。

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
  - **真窗口本轮无读数**：`window_smoke` 两条都在 240 秒超时。诊断见报告 §20.5：壳已连上宿主、WebView2 子进程已创建，但 `App::build` 不返回（`setup` 钩子不执行）；换空页面、换干净 user data 目录、改成可见窗口都一样，所以与本轮改动无关，是构造窗口阶段的阻塞。这一项属于仓库门禁，如实记为缺项，不冒充通过。
  - 同日复测三次（报告 §20.5.1）：① 隐藏窗口 + `setup` 挂点、新 target 目录全量重编 10m17s → 两条超时；② 把这两处改动**全部撤回**成「可见窗口 + `on_page_load`」（当天早上通过过的形态）、重编 39.75s → 单条仍超时；③ 机器无 `LogonUI`、`explorer` 在 session 1（没锁屏），全机 27 个 `msedgewebview2` 没有一个的 `user-data-dir` 指向 `dev.bod.desktop`。第②组把「是不是我自己改坏的」这个疑点排除了——**阻塞与本轮改动无关**。工作区取第②组形态（唯一通过过的形态），第①组那两处未验证的改动不留；`window_smoke.rs` 保留首行断言与「壳已退出就早失败」，它们只让失败更快更清楚，不改变通过条件。
  - **未闭环**：① `auto-decided` / `auto-evidence` 无宿主产出点，四格里两格「能渲染、产不出」；② 受限来源只覆盖「按目标放行的客户协作者」一种无权形态，委任到期、撤权、跨主体转移都没覆盖；③ 页面的证据区只有 SSR/纯函数级断言，没有真浏览器 DOM 断言（SFC 在 `node --test` 里没有编译器）；④ 真窗口门禁本轮阻塞，`window_smoke` 零读数；⑤ 「禁止重发」挡在界面与提交体装配处，宿主侧没有 disposition 级的 `send` 拒绝（宿主当下本来也不从决策入口派发 `send`，属另一层）。判据三条与出口两项在非真窗口范围内都有读数，但④是门禁缺项、①是事实缺口，故不勾选。

- [ ] 2.3 实现五节点时间线（问题已登记 → 答复已裁定 → 已送达 → 执行已接续 → 结果已核验），节点附时间、来源与证明范围；缺节点显示待确认；拒绝、撤销、被新修订取代有独立结局。
  - 判据：只读端显示「已答复，接续待确认」；宿主回执不冒充执行接续；并发答复只保留一条有效决定，另一端保留未发文字并提示差异。
  - 出口：按 `v16_t1` 回归的时间线断言 + 双端并发夹具读数。

- [ ] 2.4 实现交办 PM02 变更影响预览：受影响目标、待重验项、成本估计依据与未知项；以当前有效修订展示，范围不明时如实提示；审批以页面引用修订提交，由宿主在线裁决。
  - 判据：影响范围不明时界面不显示确定结论；新旧修订差异与影响依据可展开；补交保留历史。
  - 出口：前端组件测试 + 与 B 端 DTO 一致的修订读数。

- [ ] 2.5 实现场景包真实元数据与附件引用登记：展示标识、版本、适用范围与不可选原因；附件上传完成后登记引用，失败项单独重试；替换写死的 `references: []`。
  - 判据：不可用原因可披露且不越权；引用登记与上传状态一致；失败重试不产生重复引用。
  - 出口：组件测试 + `references` 非空夹具的读回断言。

- [ ] 2.6 实现目标详情修订上下文栏与四类证据来源标注，实际读取 `EvidenceStamp.source`（执行端报告 / 测试结果 / 客户环境观测 / 客户签收）；制品、验收、分发、未知异常分区按 §3.3 显示。
  - 判据：R17 测试通过、甲现场 R16、乙签收 R17 三例分别显示；缺失或撤回标出；客户只见获准目标。
  - 出口：按 `v16_t4` 回归的前端断言 + DTO 来源字段读取证据（不得只在 DTO 存在而前端零读取）。

## 3. P2 — v1.6.1 新增能力（按声明启用，本 Change 只登记判据与前置）

- [ ] 3.1 登记并实现待决/接续可选字段的前置存储与 DTO 透传：`decision_ref`、`mandate_ref`、`session_ref`、`source_event_id`、`milestone`，与既有 `authority_epoch`、`expires_at`、`policy_version` 不混写。
  - 判据：停用扩展时仍可交换基础工作包、证据与人工裁定；未知扩展影响安全判定时回退只读或待决；旧记录缺字段显示未知。
  - 出口：迁移回放 + 读回断言；本任务完成不代表声明启用。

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

- [ ] 4.1 每个里程碑完成一次全量门禁并留读数：fmt、clippy `--workspace --all-targets -D warnings`、`cargo test --workspace`、`verify --stage P0`、`self-test`、`migration-check`、`reach --check`、`bod verify-index`、`openspec validate --all --strict`、前端 typecheck / test / build、`workbench-dto --check`、`purpose-check --check`；涉及桌面壳时重跑 `window_smoke`。
  - 判据：全部 rc=0 或明确的全绿读数；本机 LNK1104 用 `--no-run -j 1` 预链接收敛，抢锁 `os error 5` 单跑复验，不放宽断言。
  - 出口：报告写入 `docs/reports/`，README / tasks 同步实测读数；`docs/` 按仓库约定不入库。

- [ ] 4.2 每个里程碑一次 commit + push，并用 `api.github.com` 核对远端 sha；未明确授权提交时不执行 git 写操作。
  - 判据：远端 sha 与本地一致，提交标题 UTF-8 原始字节核验通过，`git status -sb` 干净。
  - 出口：提交哈希与推送记录写入当日日志。

- [ ] 4.3 能力矩阵独立评审：依据出口证据逐项决定是否从 `Unverified` 升格；代码合入、测试通过、窗口冒烟均不自动升格。
  - 判据：矩阵仍为 `0 Supported / 6 Unverified` 或附独立评审记录后的逐项状态；不把「测试通过」写成「能力被独立验证」。
  - 出口：`docs/spec-notes/p0-support-matrix.md` §17 的更新与评审链接。
