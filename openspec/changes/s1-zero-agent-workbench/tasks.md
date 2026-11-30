# Tasks: 切片 1 零 Agent 工作台

> 规格来源：本 Change 的 `specs/*/spec.md`；产品/架构 v1.5.3；客户端设计切片 1 · v0.3。
> ADR-0011 / 0012 / 0013 已于 2026-11-29 `accepted`。0.2 已完成：`AGENTS.md` 与 `openspec/config.yaml` 允许 Vue 与宿主写 API，禁止 Tokio/Axum（ADR-0013）。写路由与 `serve` 可写仍按 tasks 1.x–3.x 顺序落地；Vue 屏幕排在 3.x/4.x `served` 之后（ADR-0012）。
> 门禁绑定初始 planned。计划路径与 schema 入库不算通过。

## 0. 治理与规格

- [x] 0.1 ADR-0011/0012/0013 签署为 `accepted`；0009 改为 `superseded by 0011`，0002 改为 `superseded by 0012`；0001 文末撤销条件换成 0013 的表且状态保持 `accepted`。验证：`adr/README.md` 状态与三份 ADR 首段一致。
- [x] 0.2 修订 `openspec/config.yaml` 与 `AGENTS.md`：现行规格 v1.5.3；当前切片为本 Change；允许 Vue 与宿主写 API；禁止 Tokio/Axum（引用 ADR-0013）。验证：全文检索不再把「0002 未撤销前不得引入 Vue」「写入只走 CLI」当作有效约束。
- [x] 0.3 起草 spec delta：`host-singleton`（ADDED）、`workbench-client`（ADDED）、`delivery-tracking` / `delivery-draft`（MODIFIED，写入口与成员资格）。每条 Requirement 含 SHALL 与至少一个 Given/When/Then。验证：人工对照 `proposal.md` 的 Capabilities 无漏项、无把 V05/H-T1 写进本 Change。
      对照：`host-singleton` 5 条覆盖写锁 / epoch / 双开 / 僵死接管 / CLI 缺宿主；`workbench-client` 6 条覆盖三入口列表、待决、决定、交办类型闸门、只调宿主 API、按目标交付物；`delivery-tracking` 改只读副本并补写入口与成员/发布人生产写入（列表落在 `workbench-client`）；`delivery-draft` 改 T04 第二时点为写宿主，并补 HTTP 同源、文件渠道外调、更正隔离。四份 delta 均无 V05 / H-T1 / 屏幕 3.5 / 证据包导出。

## 1. 宿主单实例（`host-singleton`）

- [x] 1.1 实现锁文件与 `host_runtime`（迁移 `057_host_runtime.sql`，`xtask migration-check` 登记）。验证：真实旧库打开后写入 epoch=1；脚本可重放；epoch 回退被 trigger 拒绝。
      生产调用方由 1.2 `bod serve --db` 接线。
- [x] 1.2 `bod serve --db` 默认可写并取锁。验证：第二次对同一库 `serve` 失败，退出码为稳定 `BOD_HOST_ALREADY_RUNNING`，第二进程零写入。
- [x] 1.3 僵死接管：锁文件 pid 已死时新进程取锁且 epoch+1。验证：杀写宿主后新 `serve` 成功，`host_runtime.epoch` 严格大于旧值；活进程持锁时接管失败。
      `claim_write_host` 在 OS 锁到手后读旧身份；存活 = pid 活着 **且** 启动时间吻合。PID 复用（活 pid、启动时间不合）按僵死接管。`host_lease` 用例覆盖死 pid / PID 复用 / 活的外部 pid；`host_singleton_e2e` 真杀 `bod serve`。
- [x] 1.4 显式只读副本不取写锁、不改 epoch。验证：只读 `serve` 与写 `serve` 并存时写者仍唯一；只读进程 POST 被拒。
      `--readonly` 走 `open_existing_readonly`（`query_only`）；产品 `POST`/`PATCH`/`DELETE` 在分发前返回 `BOD_HOST_READ_ONLY`。`mount_for_serve` 与 `host_singleton_e2e` 覆盖并存、epoch 不变、POST 拒绝。
- [x] 1.5 故障：写事务中途杀进程。验证：无半截跟踪项；同一幂等键重放得到首次提交结果或可重做的未提交状态。
      HTTP 导入仍 planned，走 CLI 同源的 `import_delivery_source`。`host_crash_recovery` 真杀持有 `BEGIN IMMEDIATE` 的子进程：提交前恢复后跟踪/来源/回执/审计为 0，同键按首次执行；提交后被杀同键返回首次结果。
- [x] 1.6 `event_stream` 暴露并发 SSE 订阅计数（ADR-0013 条件 A）。验证：测试可读该计数；本切片不引入 tokio/axum（`Cargo.toml` 检索为零）。
      `SubscriberGauge::live` 是条件 A 的输入（阈值 50）；鉴权失败的 401 不计数。`HostServer` 在写出 SSE 头后 `enter()`，连接结束或线程展开归还。工作区生产 `Cargo.toml` 无 tokio/axum。
- [x] 1.7 Windows 与 Unix 锁路径均有用例。验证：`xtask cross` 对本切片 diff 给出结论；`cfg(unix)`/`cfg(windows)` 分支都有对应平台测试，空白不算通过。
      `xtask cross --worktree --explain` 判定必须跨平台（退出码 1）；`host_lease.rs` 23 处。Windows 本机 `host_lease` 18 条全过（`share_mode(0)` 同进程第二打开、句柄读身份、FILETIME、跨进程 OS 锁）。Unix flock / `kill(0)` / Linux `/proc` 用例写在源码并由 `platform_lock_path_tests_are_present_in_source` 守住；本机未跑，空白不算通过。

## 2. 成员与发布操作人

- [x] 2.0 冷启动管理权：没有它，2.1/2.2 在真机上等不到第一个管理者（`grants` 此前只有测试夹具在写）。验证：空库引导一次后同一主体能登记成员；第二次引导被拒且不写行；恢复路径可用。
      `bod serve --db <库> --bootstrap-admin` 是唯一入口（布尔开关，不收主体参数，无 HTTP 路由）。授权对象取 `local_principal_id`，权限 `ManageScope`、范围 `project_id IS NULL`，修订按 `(主体, 公司, 权限)` 取 `MAX+1`（主键含修订，撤权后再引导沿用 1 会撞主键）。已有生效的公司级管理权即拒绝 `BOD_BOOTSTRAP_ALREADY_INITIALIZED`，宿主不启动；公司级管理权全被撤销后允许再引导一次（恢复路径）。审计动作 `bootstrap-company-admin` 与授权行同一 SAVEPOINT，审计拒收则整段回滚。生产写入者 `store/bootstrap.rs`；`finish_savepoint` 从 `membership` / `release_operator` 两处重复实现提到 `store.rs`。
      反证：把授权对象改成非本机主体 → `bootstrap_admin_unblocks_the_first_member_registration` 红（授权行不在本机账户上，left 0 / right 1）；去掉一次性检查 → `a_second_bootstrap_is_refused_and_writes_nothing` 红（`Granted { revision: 2 }`）。本机 `bootstrap` 8 / `project_admin_cli` 12 全过。
- [x] 2.1 生产写入：登记/停用 `project_members`（`ManageScope`，经宿主）。验证：非管理者被拒；停用后 `StageFacts` 下一请求无该成员；无测试 SQL 作为唯一写入者。
      命令层 `membership::apply` 先 `authorize_stage(ManageScope)`，非管理者 `BOD_SCOPE_DENIED` 且零行。库侧 `store/membership.rs` 是生产写入者（INSERT / `active=0` + 追加 `authorization_revocations`，不走公司级 `revoke_authorization`）。生产调用点 `WriteHost::apply_project_membership`；入口已接：`POST|DELETE /api/v1/projects/{id}/members[/{principal}]` 与 `bod member add|remove`（5.3）。夹具种管理者 Grant（等价于「2.0 已经跑过」），被测主体只经 `apply()`；冷启动本身由 2.0 的用例单独验。本机 `membership` 12 / `audit_log` 18 全过。
- [x] 2.2 生产写入：登记/停用 `release_operators`。验证：名单空时后续 `send` fail-closed 且 outbox 为 0；停用立即生效。
      命令层 `release_operator::apply` 先 `authorize_stage(ManageScope)`，范围是 Company（`project_id: None`）；项目范围批准权不得登记。库侧 `store/release_operator.rs` 是生产写入者（INSERT / `active=0` + 追加 `authorization_revocations`）。生产调用点 `WriteHost::apply_release_operator`；入口已接：`/api/v1/release-operators` 与 `bod operator add|remove`（5.3）。空名单与停用后下一轮 `send` 均 `SEND_NOT_RELEASE_OPERATOR` 且 outbox=0。本机 `release_operator` 12 / `audit_log` 18 全过。
- [x] 2.3 交付写路径接 `access_record`。验证：非成员 `POST imports/links/drafts/observations` 返回 `BOD_SCOPE_DENIED` 且表行数为 0；不可见对象与不存在同为 `BOD_NOT_FOUND`。
      生产入口 `delivery_write`（`Submit` → `access_record` + `classify_access`）。导入点名项目，Invisible 收成 `BOD_SCOPE_DENIED`（规格「非成员导入」）；关联/观察/草稿查已有跟踪项，不可见与缺失同为 `BOD_NOT_FOUND`。客户协作者可见本目标但缺成员资格 → `BOD_SCOPE_DENIED`。停用后原负责人追加关联立即 `BOD_SCOPE_DENIED`。底层 `UnitOfWork` 未改（既有夹具不经宿主）。生产调用点 `WriteHost::{import_delivery_source,append_delivery_link,record_delivery_observation,create_delivery_draft}`；HTTP 3.x / CLI 5.x 未接。本机 `delivery_write` 9 条全过。
- [x] 2.4 审计与业务同事务，只记真发生的事。验证：成员登记失败整段回滚；幂等重放不追加第二行审计。
      成员写入与审计同 SAVEPOINT：`correlation_id` 撞脱敏闸门时 `register_rolls_back_when_the_audit_row_is_refused` 看到成员/审计/撤权均为 0，回滚后下一笔可再开事务。已在职重放（同关联与新关联）均为 `Unchanged`，`audit_events` 合计仍是 1。Denied 仍在开事务前返回、不落拒绝审计（拒绝留痕另起事务，本切片未做）。入口见 5.3（登记/停用已有 HTTP 与 CLI）。本机 `membership` 13 条全过。

## 3. 交付写路由 `served`

- [x] 3.1 五条 POST（imports / links / observations / drafts / send）改 `served`，handler 复用现有 `delivery_*` 写函数，删 501。验证：`openapi_contract` 双向断言；`BOD_BLESS_OPENAPI=1` 后入库文档与生成一致；planned 写操作在本范围内为零。
      handler 走 `TrackingWrite` → `delivery_write`（send 走 `send_draft`，证据失效仍提交）。未装配写端口与只读 `with_delivery` 同答 401 `BOD_API_DENIED`；只读副本仍在分发前 403 `BOD_HOST_READ_ONLY`。生产 `serve` 装配留给 3.2；`send` 不进 `ACTIONS`（3.6）。本机 `delivery_api` 22 / `host_handshake` 13 / `openapi_contract` 11 全过；入库 `verification/openapi.json` 五条 POST 为 `served`、无 501。
- [x] 3.2 生产装配可写 store 与会话主体。验证：已签署会话打 GET/POST 不再因未装配而 401；未装配对任何 id 同答 401。
      `delivery_wiring` 把同一把 `StoreTrackingRead` 锁同时交给读/写端口；写 `serve --db` 走 `with_writable_delivery`，只读副本仍 `with_readonly_delivery`（不交写端口）。未装配（无 `--db` 且默认库不存在）GET 换 id、POST imports / `{id}/links` 一律 401 `BOD_API_DENIED`，且不建默认库。已签署会话对成员项目 `POST /api/v1/delivery-tracking/imports` 为 200 并可 GET 读回。主体仍来自 `USERNAME`/`USER`，请求头改不动归属。本机 `delivery_read_e2e` 5 / `host_singleton_e2e` 3（只读副本 POST 仍 403 `BOD_HOST_READ_ONLY`）全过。
- [x] 3.3 HTTP 幂等与 CLI 同源。验证：同键重放返回首次跟踪项；同键异载荷 409；`expected_version` 冲突什么都不写。
      handler 仍走 3.1 的 `delivery_write` / `import_delivery_source`，不另写去重。HTTP 同键重放 `created=false` 且跟踪项仍 1 行；同键换 `object_id` 回 409 `IDEMPOTENCY_KEY_REUSED_WITH_OTHER_PAYLOAD`；关联过期 `expected_version` 回 409 `LINK_VERSION_CONFLICT`，工作包/版本/回执保持拒绝前状态。CLI 的 `UnitOfWork::import_delivery_source`（及写宿主退出后的 `bod tracking import`）命中 HTTP 回执，`replayed=true`、同一跟踪项。本机 `delivery_api` 26 / `delivery_read_e2e` 6 全过。
- [x] 3.4 `POST /api/v1/delivery-send-intents/{id}/dispatch` 在宿主内调用既有文件上传（D5），请求不含文件字节。验证：T04 第二时点——入队后撤权或证据变化则目的地文件零写入；已有回执重放不二写。
      写宿主按 `file_upload_channels.dest_dir` 调用 `upload_file`，请求体只有 `project_id` + `channel_id`（`deny_unknown_fields`，带 `path`/`bytes` 回 422）。入队后停用发布操作人 → 403 `FILE_UPLOAD_UNAUTHORIZED` 且目的地零文件、意图仍 `prepared`；入队后追加回滚观察 → 409 `SEND_BLOCKED`、草稿/意图 `pending-review`、零文件；已有回执重放 `replayed=true`、`outbound_calls` 不增加。未知/对账拒绝重发。`send` 仍不进 `ACTIONS`（3.6）。CLI `bod tracking upload` 仍走 `--path`（5.1）。本机 `delivery_api` 33 / `file_upload` 17 / `host_handshake` 13 / `openapi_contract` 11 全过；入库文档含 dispatch、`served`、无 501。
- [x] 3.5 `POST /api/v1/delivery-tracking/{id}/corrections` 追加更正对象。验证：原答复逐字保留；甲更正不改乙结论（T05 / V01）。
      handler 走 `delivery_write::create_correction` → `UnitOfWork::create_delivery_correction`，与 CLI 同源追加，不改写原草稿/意图。请求无 `coverage`、无文件字节（`deny_unknown_fields`）。两客户均已发送后只撤回甲：甲原文逐字保留、意图仍 `prepared`，乙 GET 结论与更正前逐字段相同；覆盖恒 `partial`、状态恒 `open`；同键重放不二写；自报 coverage 422；未装配 401。`send` 仍不进 `ACTIONS`（3.6）。CLI `bod tracking correct` 仍直开 SQLite（5.x）。本机 `delivery_api` 36 / `delivery_write` 9 / `host_handshake` 13 / `openapi_contract` 11 全过；入库文档含 corrections、`served`、无 501。
- [x] 3.6 `allowed_actions` HTTP 面列出已接线动作。验证：成员可见 `link-source`/`draft`；无草稿时不列 `send`；只读副本为空。
      `send` 进 `ACTIONS`（路由已 served）；候选靠 `TrackingView.has_sendable_draft`（`delivery_drafts.status = 'draft'`，`pending-review` 不算）。`evaluate_read` 按 `accepts_product_writes()` 切 HTTP 入口，只读副本入口为空。已覆盖夹具上成员 GET 为 `[link-source, draft]`；无草稿 / 仅待重审不列 `send`；发布操作人 + 可发草稿才列；成员有草稿仍无 `send`；`with_readonly_delivery` GET 结论仍 covered、`allowed_actions` 为空。`correction` 不进 `ACTIONS`。本机 `delivery_api` 41 / `delivery_tracking` 18 全过。
- [x] 3.7 Host/Origin 与静态路径纪律。验证：新 POST 走路由表；`GET .../imports` 不得被 `{id}` 吃掉；无 Origin 的非白名单请求仍拒。
      七条 served POST 在真实 `delivery_api::ROUTES` 上 `match_route` 命中；`GET /delivery-tracking/imports` 为 `MethodMismatch`（不是 id=imports）；写专用路径上 GET 一律方法不符。活宿主：七条 POST 未装配 401 `BOD_API_DENIED`、无 501/404；GET imports 对外 404 且无 `tracking_id`。无 Origin + 非白名单 Host → 403 `BOD_HOST_NOT_ALLOWED`；`Origin: null` → 403 `BOD_ORIGIN_NOT_ALLOWED`；合法 Host 无 Origin 过校验再走装配。`handle` 源码不含产品路径字面量。本机 `delivery_api` 44 / `host_handshake` 15 / `host_guard` 16 / `http_router` 22 全过。

## 4. 列表读与待决投影（`workbench-client`）

- [x] 4.1 `GET /api/v1/workbench/assignments|decisions|deliverables` 进路由表并 `served`。验证：OpenAPI 黄金比对；`total` 等于可见条数；越权项目不出现。
      `bod-app::workbench_ia` 只读投影：交办只列容器整体可见的跟踪项，交付物按目标放行（客户协作者只见本客户），待决信封已 served、条目留给 4.2。`total` 等于过滤后 `items` 条数；`?project_id=` 限定项目，无权项目 200 空列表且不出现名称/计数。生产调用点 `delivery_api` 三条 GET；入库 `verification/openapi.json` 含 assignments/decisions/deliverables、`served`、无 501。本机 `workbench_ia` 4 / `delivery_api` 48 / `host_handshake` 15 / `openapi_contract` 11 全过。
- [x] 4.2 待决装配（D7）：覆盖待核实、发送被拦、回执未知、Question、对账案件。验证：重复事件更新同一事项；Unknown 文案不是「已停止」；`allowed_actions` 只含已 served 命令。
      `workbench_ia::project_decisions` 按稳定 `id` 去重（覆盖按 tracking+target，发送按意图）。未知外发/对账摘要固定「待对账」，文案含「已停止」则替换；不列 `confirm_stop`。可采取动作经 `is_served_decision_action`（observe/draft/send/link-source/correct 对照 ROUTES served）；未开放码为空。Question 无持久表，读端口默认空。本机 `workbench_ia` 7 / `delivery_api` 48 / `openapi_contract` 11 全过；入库 OpenAPI 含 DecisionItem.kind。
- [x] 4.3 `POST /api/v1/workbench/decisions/{id}` 带预期修订与幂等键，分派到既有写入口。验证：冲突 409 且原决定不变；撤权后提交被拒。
      先按当前授权重装待决再派发；`expected_revision` 对跟踪项 `resource_version`（观察不推进版本，同键可重放）。过期 409 `DECISION_REVISION_CONFLICT`、观察行与待决摘要不变。撤权后 404 `BOD_NOT_FOUND`、零写入。同幂等键重放 `replayed=true`、观察不二写。`observe` 走 `record_observation`；其余动作 422 `DECISION_ACTION_UNSUPPORTED`。投影不改覆盖结论。本机 `delivery_api` 51 / `workbench_ia` 7 / `host_handshake` 15 / `openapi_contract` 11 全过；入库文档含 POST decisions/{id}、`served`、409。
- [x] 4.4 交办类型闸门（D8）：仅 `import-artifact`（及 git 封装）写入；其他类型稳定拒绝、零行。验证：对应 HTTP 用例。
      `POST /api/v1/workbench/assignments` served。闸门 `assignment_write_open`：只放行 `import-artifact` / `import-git`。`requirement` / `issue` / `design` / `test` / `scene-pack` 在写端口之后、业务写入之前 422 `ASSIGNMENT_TYPE_NOT_OPEN`，跟踪项/草稿/outbox 行数不变。`import-artifact` 复用 `import_artifact` → 既有导入，返回 tracking_id 与 version，交办列表可见。`import-git` 经 `TrackingWrite::import_git_commit` 封装既有 `import_git_commit`。本机 `workbench_ia` 8 / `delivery_api` 53 / `host_handshake` 15 / `openapi_contract` 11 全过；入库文档含 POST assignments、`served`、422。

## 5. CLI 改宿主客户端

- [ ] 5.1 交付写子命令经描述文件 `probe` 打本机宿主。验证：无宿主时 `BOD_HOST_UNAVAILABLE` 且 SQLite 不被可写打开（可用只读查询对照）。
      进展（2026-11-30，**部分完成，仍不勾**）：`bod tracking observe` 已整条改走宿主 —— 读描述文件（默认 `$BOD_HOME/host.endpoint.json`，`--descriptor` 可指定）→ 换会话密钥 → `POST /api/v1/delivery-observations`，本命令**不再有一行** `SqliteStore::open`。`--db` 与 `--company` 被明确拒绝并说明替代动作（库由宿主决定、公司由宿主的本机主体解析）。
      验收判据已有用例：`observe_without_a_host_refuses_and_creates_nothing` —— 无宿主时退出码非 0、stderr 带 `BOD_HOST_UNAVAILABLE` 与「起宿主」的下一步、且库文件**没有被创建**（只断言退出码挡不住「先建库再抱怨没有宿主」）。
      顺带补的缺口：拒绝留痕（P8 3.5）原先只在 CLI 直连路径（`main.rs::trace_write_rejection`），宿主化会让它凭空消失。现在写端口多一个 `record_rejection`，观察端点拒绝时在事务之外落 `denied` 审计，语境沿用命令自己的 `correlation_id` / `decided_at`；`a_rejected_observation_leaves_a_denial_audit_in_the_host` 钉住「业务行 0 行 + 审计一行 + 沿用关联 ID」。留痕失败不改状态码，改为在错误体 `reason` 里说明（`RouteError::with_reason`）。
      仍未做（2026-11-30 二次回落，见下）：`upload` 无 HTTP 端点，`import-git` / `send-check` / `send-reconcile` / `dispatch` / `dispatch-check` / `deploy-correct` / `delegate` / `delegate-revoke` 八条仍直开可写库。CR-003 的 MUST 仍成立。
      进展（2026-11-30 晚，**五条写命令宿主化**，仍不勾）：`import` / `link` / `draft` / `send` / `correct` 搬到新模块 `crates/bod/src/tracking_writes.rs`（约 1100 行），`main.rs` 删掉旧实现 1122 行。本模块入口只用 `host_client`：读描述文件 → 换会话密钥 → `POST` 契约端点，**没有一行** `SqliteStore::open`；`--db` / `--company` / `--as` 三个旧开关各自一句带替代动作的拒绝（「库由宿主决定」「公司由宿主的本机主体解析」「主体不接受请求自报」）。
      契约要为「命令行的真实输入」开口子（`verification/openapi.json` 已重生成，+592/−13）：`DeliveryImportRequest` 增 `locator`/`title`/`owner_id`/`correlation_id`/`decided_at` 且 `object_id` 可缺（只有定位时进候选路径，候选路径不读目标，`tracking_id` 为空就不返回 `targets`/`gaps`）；`DeliveryLinkRequest` 增 `source_id`（命令行手上是来源 ID，不是身份四元组）与 `correlation_id`/`decided_at`；五个请求体的 `correlation_id`/`decided_at` 一律「缺省由宿主取当下」。回执侧 `DeliveryImportResponse` 增 `source_id`/`candidate_id`/`created_*`/`replayed`、`DeliveryLinkResponse` 与 `DraftResponse`/`DraftSendResponse` 增 `replayed`/`created_targets`/版本等字段 —— `replayed` 进契约是**必须**的：「全新提交但关系本来就在」（`appended=false`）与「同键重放」在结果上长得一样，没有它调用方只能猜。`delivery_link::tests::outcome_projects_onto_the_frozen_contract` 同步改并写明「改这个列表等于改已冻结的响应形状，必须同时重生成 openapi.json」。
      `link` 的 409 提示按 `LINK_VERSION_CONFLICT` 重建：拒绝之后**再读一次**当前版本，写「当前版本是 N（这是拒绝之后读到的）…… 带 --expected-version N 重试」；读不到就退化成「先自己读 version」。绝不自动填期望版本——那样读与写之间别人的写入会被静默吞进本次决定。
      顺带补的缺口（宿主化的连带债）：拒绝留痕。旧 CLI 每条写命令都在拒绝时补一行 `denied` 审计（`main.rs::trace_write_rejection`，14 个调用点），写搬到宿主后它会凭空消失。现在 `delivery_api::reject_after_trace` 统一出口，`import`（`Some(project_id)`，项目是点名给的）/ `link` / `draft` / `send` / `correct`（`project_id=None`，只知道跟踪项就如实留空）五条路由都接上。**反证做过**：把 `link` 这处摘掉，`a_rejected_link_still_leaves_a_denial_audit` 立刻红（`一次拒绝留一行审计 left: 0 right: 1`），恢复后转绿。
      `recipients` 的「缺省」与「显式空」必须分开：`DraftCreateRequest.recipients` 改为 `Option<Vec<String>>`。字段缺省 = 沿用连接器路径旧行为（取目标客户 ID）；显式给空数组 = 调用方在说「不通知任何人」，由存储层 `DRAFT_RECIPIENT_REQUIRED` 拒绝。命令行永远走后者（没写 `--recipient` 就是空列表）——否则「省略」会替人悄悄决定通知谁，而 11 条既有 HTTP 夹具（dispatch / correction / readonly）都是不带这个字段的，合并两种语义就会把它们一起打红。
      无宿主判据扩到五条：`write_commands_without_a_host_refuse_and_create_nothing` 逐条跑 import/link/draft/send/correct，断言退出码非 0、stdout 空、stderr 带 `BOD_HOST_UNAVAILABLE` 与 `bod serve` 下一步、**库文件与描述文件都不被创建**。
      用例侧的连带改造（都是「宿主化」的真代价，不是顺手改）：`delivery_tracking_cli` 五个 helper 从 `--db <路径>` 改为 `--descriptor <宿主>`，30 处用例补 `let host = start_host(&path)`；`Host::stop()` 用于「直接写库造状态」的步骤（宿主握着写锁）；`seed_project_member(&path, CLI_USER, "project-1")` 逐条补上——**这是本轮 33 条失败的真根因**：`admit_existing_tracking` 走 `access_record`（§34.12 `Submit`），没有 `project_members` 行时「可见但缺权」按规格答 `NotFound`，于是 CLI 看到的是「跟踪项不存在」，而库里的行明明在。我一开始怀疑是 `stage_facts`/`admit_submit` 组装错了，结论是错的，公开更正：`stage_facts` 与 SQL 都没问题，缺的是前置事实。`delivery_read_e2e`/`file_upload_cli`/`host_crash_recovery` 三处同因（后者还要在崩溃恢复后起宿主）。
      读数：`delivery_tracking_cli` 78 / `bod-app` lib 1694 / `delivery_read_e2e` 6 / `file_upload_cli` 4 / `host_crash_recovery` 2 / `openapi_contract` 11；`cargo test --workspace` 2219 passed 0 failed；fmt / clippy `-D warnings` / migration-check（56 脚本 112 表）/ reach --check（五项全 0、结论「基线与代码一致」）/ openspec validate --all --strict（26）/ `bod verify-index`（G-50）全 PASS。
      顺带整治 reach 基线（**不是本轮功能，是门禁自身的债**）：`verification/reach-baseline.tsv` 记 `modules=102 / 125860 行`，实际 116 模块 / 163578 行。成因可查：11-25 `caadf8e` 最后一次全量重写（102 条，首行自洽）；11-30 `7fe81df` 手工只补了 `host_client` 一行，而那次提交实际带进 14 个新模块，首行也没动 —— 条目 103 而首行仍写 102，失配就从这里开始；22 个既有模块的行数从此是冻结值（`store` 21866→39329、`delivery_api` 1432→6128）。门禁没红是因为四条机制叠加：`parse_baseline` 跳过 `#` 行（首行元数据根本不进内存）、`compare` 只比 `reach` 三值（`BaselineEntry.lines` 解析后零读取）、新增模块只在不可达时报警、`baseline_text` 按行数降序（行数一变就整体重排，一次重写刷出 59 行 diff，真变化埋进噪音里，越不敢用越漂）。
      整治三项：① 基线升 v2，**只存 `name` + `reach` 两列**，删掉行数列与首行 `modules=/lines=` 汇总（两处都是死数据）；`parse_baseline` 缺版本头、v1 旧格式、字段数不对、状态未知一律报错，v1 的错误信息直接给 `--write-baseline` 迁移动作。② `baseline_text` 排序改按模块名（报表 `render` 仍按行数降序，人看要按规模），diff 从此只反映增删与状态变化。③ `is_clean` 扩到五项：`unrecorded`（未录但可达）、`fixed`（基线记不可达、现已可达）、`vanished`（模块被删）也算不同步 —— 后两条不是洁癖：基线停在 `orphan` 不刷新，等它再变回孤岛，`compare` 拿 `orphan` 比 `orphan`，一个本该被拦的退化会被静默放过。代价是新增模块必须在同一次提交里补一行，而补一行现在只要 `name<TAB>live`。
      实跑读数：旧 v1 基线喂给新 `--check` → rc=2、报「基线是 v1 格式…用 `reach --write-baseline` 重生成」（不会被当成两列硬解）；重写后 116 条；`--check` rc=0、五项全 0；连跑两次 `--write-baseline` 第二次 diff 为空（幂等）；`cargo test -p xtask` 65 passed（新增 `baseline_is_two_columns_sorted_by_name`、`unrecorded_live_module_breaks_the_gate`、`stale_orphan_entry_breaks_the_gate`）；fmt 0、`clippy -p xtask -D warnings` 0。基线语义 diff：补录 13 个模块（`host_client` 上一轮已录，故不是 14）、3 个状态更新（`merge_queue` / `openspec_integration` orphan→live、`delivery_verification` test_only→live）、0 个消失。
      **未做且有意不做**：CI 自动重写基线并要求 diff 为空（会把任何行数变动变成必改项，违背「只读数、不判好坏」的定位）；v1 三列格式兼容（留兼容分支才是新增死代码）。`docs/reports/` 下两份历史报告仍写着旧口径（「新增不可达或退化退 1」），那是当时的事实，不回改。
      发现的**产品前置**（不是实现细节）：宿主写路径要过 `delivery_write::admit_existing_tracking`（§34.12 `Submit` 准入），所以 CLI 写命令现在要求主体有 `project_members` 行；而成员的生产写入者（2.1 `membership::apply`）还没接到 HTTP/CLI（那是 3.x / 5.3）。用例里用 `seed_project_member` 造事实；真机上「第一个成员怎么来」仍是 SQL，这条必须在 5.3 之前解决，否则宿主化之后没人能写。**（2026-11-30 回落：5.3 已落地 `bod member add` / `bod operator add`，成员缺口关闭；「第一个管理者怎么来」已由 2.0 `bod serve --bootstrap-admin` 接上，管理权不再只能靠 `grants` 直写。）
- [ ] 5.2 只读子命令保持 `open_existing_readonly`。验证：缺库报错不建库；帮助文本与行为一致。
- [x] 5.3 成员/发布操作人 CLI 同样走宿主。验证：与 2.1/2.2 同一拒绝码。
      `bod member add|remove`、`bod operator add|remove` 经 `host_client` 打宿主：本命令组没有一行 `SqliteStore::open`，`--db` / `--company` / `--as` 明确拒绝并给替代动作。宿主侧新增四条 `served` 路由：`POST|DELETE /api/v1/projects/{id}/members[/{principal}]`、`POST|DELETE /api/v1/release-operators[/{principal}]`；写端口新增 `apply_project_membership` / `apply_release_operator`，准入仍是 2.1/2.2 的 `membership::apply` / `release_operator::apply`——**同一份判定，不是第二套**。
      拒绝码同源：管理权不足 `BOD_SCOPE_DENIED`（403）。这一档刻意不进 `write_failed` 的兜底（那里是 422）：这份权限说的是「你是谁」，改请求改不出来；落成 422 会让人以为参数写错了。
      审计语境（`correlation_id` / `decided_at`）由宿主取当下，**请求里没有这两个字段**：让调用方给判定时刻，等于让它把授权时间点回拨到失效之前，而这条路径正是管理权限的入口。停用不带请求体，主体只从路径取（两处都能指定主体时，写错一处会被另一处盖住）。
      用例：`project_admin_cli` 12 条（无管理权零行零审计、登记后重放 `unchanged` 且审计仍 1 行、停用使 `active=1` 归零、项目范围授权不足以登记发布操作人、公司范围授权可登记并停用、**撤权后连停用也被拒**、无宿主 `BOD_HOST_UNAVAILABLE` 且库不被创建、`--db` 被拒且不建库）；`delivery_api::tests` 4 条（403 与零行、登记/重放/审计、停用后 StageFacts 装配看不到成员、发布操作人名单生效与停用）。本机 `project_admin_cli` 12 / `delivery_api` 51 / `openapi_contract` 11 全过。

## 6. 桌面 Vue 工作台

- [ ] 6.1 在 3.x/4.x `served` 之后引入 Vue 3.5 + Vite 6，锁定 `package-lock.json`，回填 `docs/compat/toolchain.md`（版本、许可证 MIT、peer、Node 实测）。验证：`apps/workbench` 构建与类型检查通过；Rust crate 不出现 vue/vite。
- [ ] 6.2 从 `verification/openapi.json` 生成 DTO，页面禁止手抄业务字段。验证：改契约字段名后生成类型编译失败或漂移检查失败。
- [ ] 6.3 屏幕 3.1 交办：导入已有制品、草稿未提交、成功回执含宿主引用与修订。验证：保存草稿后 outbox 为 0；提交走 HTTP 幂等键。
- [ ] 6.4 屏幕 3.2 待决：列表行含项目/目标/阻塞/责任人；提交前展示决定与影响；冲突后刷新。验证：与 4.2/4.3 同一夹具。
- [ ] 6.5 屏幕 3.3–3.4：目标详情（制品、验收、分发、待对账）与更正时间线（历史版本保留）。验证：两客户目标独立呈现；C03 三态分列（执行完成 / 测试通过 / 现场未生效）。
- [ ] 6.6 切换项目丢弃过期响应；原生桥接仅白名单。验证：慢请求返回时当前项目视图不被覆盖；业务写不经过 Tauri invoke 打 SQLite。
- [ ] 6.7 前端测试：组件/投影用例覆盖 6.3–6.6 主路径与空列表。验证：CI workbench 脚本绿；真窗口 DOM 未覆盖则写入出口报告已知限制，不标 Supported。

## 7. 贯通与出口

- [ ] 7.1 HTTP 夹具跑 V01：两客户共享制品，甲更正乙保持，桌面 API 与 CLI 经同一宿主结论一致。验证：外部副作用计数、构建版本、预期/实际写入报告。
- [ ] 7.2 T04：受理点与 dispatch 点分别注入失效，目的地零文件。验证：两处失败码可区分。
- [ ] 7.3 T05 / C03：更正追加；执行完成、测试通过、现场旧版分列，无「客户已使用」回执。验证：具名用例。
- [ ] 7.4 `reach --check verification/reach-baseline.tsv`：本 Change 新增模块有生产调用者，且基线同一次提交里补齐。验证：`reach --check` 五项全 0、结论「基线与代码一致」。口径已改——旧口径只在「未录且不可达」时报警，新增的可达模块不录入也静默通过，于是基线漂到 `modules=102` 而实际 116 个模块仍一路绿。现在漏录、状态变了没更新、模块被删都算不同步，必须重写基线后才能继续当门禁（2026-11-30 基线升 v2：只存 `name` + `reach`，不再存行数）。
- [ ] 7.5 支持矩阵补切片 1 行：相关能力 Unverified，0 Supported；写明写入经宿主、防双开在 1.2/1.3 通过后仍须独立评审才能升格。验证：报告与矩阵一致。
- [ ] 7.6 出口证据 `docs/reports/s1-zero-agent-workbench.md`：六条 proposal 出口逐条有命令与读数。验证：把结论改成 ready/Supported 的漂移检查会失败（在未满足时）。

## 后续（不在本 Change 勾选）

- 屏幕 3.5 与 H-T1、插件领任务。
- 移动可安装 App（PM-T1/PM-T4）。
- 场景包启用（K01–K03）。
- P3 归档、P2–P7 人工/真机缺口。
