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
      写宿主按 `file_upload_channels.dest_dir` 调用 `upload_file`，请求体只有 `project_id` + `channel_id`（`deny_unknown_fields`，带 `path`/`bytes` 回 422；5.1 又加了 `correlation_id` / `decided_at` 两项可选审计语境）。入队后停用发布操作人 → 403 `FILE_UPLOAD_UNAUTHORIZED` 且目的地零文件、意图仍 `prepared`；入队后追加回滚观察 → 409 `SEND_BLOCKED`、草稿/意图 `pending-review`、零文件；已有回执重放 `replayed=true`、`outbound_calls` 不增加。未知/对账拒绝重发。`send` 仍不进 `ACTIONS`（3.6）。（5.1 之后 CLI `bod tracking upload` 打的就是这条，且不再接受 `--path`。）本机 `delivery_api` 33 / `file_upload` 17 / `host_handshake` 13 / `openapi_contract` 11 全过；入库文档含 dispatch、`served`、无 501。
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

- [x] 5.1 交付写子命令经描述文件 `probe` 打本机宿主。验证：无宿主时 `BOD_HOST_UNAVAILABLE` 且 SQLite 不被可写打开（可用只读查询对照）。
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
      进展（2026-11-30 第六批，`import-git` 迁完，仍不勾）：`tracking import-git` 迁进 `tracking_writes::import_git`，走 `POST /api/v1/workbench/assignments`（`kind=import-git`）—— 与桌面工作台「导入已有成果 → Git」是**同一条写路由、同一份判定**，不是另开端点。本命令没有一行 `SqliteStore::open`，`--db` / `--company` / `--as` 三条照旧拒绝并给替代动作。
      契约要为命令行开口子（`verification/openapi.json` 已重生成）：`WorkbenchAssignmentRequest` 增 `title` / `requirement` / `owner_id` / `correlation_id` / `decided_at`；`requirement` **未给时回落 `acceptance`**，这样表单只有一个输入框的既有 11 条 HTTP 夹具不必跟着改。响应 `WorkbenchAssignmentResponse` 增 `git: Option<GitCommitImportView>` —— 不并进顶层：`object_id` / `content_sha256` 只在「宿主真的读了一次提交」时才有意义，塞进通用交办回执会让 `import-artifact` 长出四个永远为空的字段。
      `--json` 把提交事实**摊到顶层**（`git` 段被去掉）：既有消费者按 `object_id` / `content_sha256` 取名，套一层会让它们全部静默读空值，而这种破坏不会报错。用例里补了 `body.get("git").is_none()` 钉住这一点。
      连带债（第二次遇到同一笔，这次先补）：`POST /workbench/assignments` 原先**没有拒绝留痕**，`import-git` 搬过来就会像五条写命令那样把 `denied` 丢掉。ImportGit 分支接上 `reject_after_trace`（`Some(project_id)`，项目是点名给的），**反证做过**：摘掉那处 → `import_git_refuses_when_the_operator_is_not_a_member` 的审计断言立刻红（`一次拒绝留一行审计 left: 0 right: 1`），恢复后转绿。ImportArtifact 分支不用补：`import_artifact` 内部早已接。
      夹具的真根因值得记：宿主**没有** `--company`（ADR-0011），它按本机账户解析出的公司固定是 `company-default`。夹具原先把成员种在 `c` 下（因为旧 CLI 传 `--company c`），宿主化后一律判成「不是成员」并答 `GIT_SOURCE_UNAUTHORIZED`。改种子到 `company-default` 才通——**这不是 bug，是用例在描述一个已经不存在的入口**。
      另一个语义坑：重放时 `created_source` / `created_tracking` 返回的是**存档值**（「那条命令当时做了什么」），只有 `replayed` 是此刻的事实。第一版用例断言 `created_source == false` 是错的，已改并写清原因——否则以后有人照它去「修」实现。
      新增 3 条用例：`import_git_replays_under_the_same_key`（同键重放不增来源行）、`import_git_refuses_the_legacy_db_flag`（`--db` 的拒绝必须给 `bod serve` 下一步）、审计留痕断言并入「非成员」那条。无宿主判据扩到六条：`write_commands_without_a_host_refuse_and_create_nothing` 逐条跑 import/link/draft/send/correct/**import-git**。
      读数：`git_commit_source_cli` **5**（原 3 + 新 2）、`write_commands_without_a_host_refuse_and_create_nothing` **6 条全过**、`openapi_contract` 11。仍有八条直开可写库：`send-check` / `send-reconcile` / `dispatch` / `dispatch-check` / `deploy-correct` / `delegate` / `delegate-revoke` 七条照模子迁，`upload` 卡在无 HTTP 端点、放最后。**5.1 仍不勾。**
      进展（2026-11-30 第七批，`delegate` / `delegate-revoke` 成对迁完，仍不勾）：这两条**没有**现成 HTTP 端点，所以先补宿主侧：`POST /api/v1/delivery-tracking/{id}/delegations` 与 `POST /api/v1/delivery-delegations/{id}/revoke`，两条 `served` 路由 + 四份契约 DTO。写端口 `TrackingWrite::create_delegation` / `revoke_delegation`，实现落 `delivery_write`，准入仍是 `admit_existing_tracking`（`StageAction::Submit`）——**与观察、关联同一道门**，不是委任自己的一套。
      撤销命令只带委任 ID，得先知道它属于哪条跟踪项与哪个目标才能过准入，所以 `SqliteStore` 新增 `delegation_snapshot`（复用既有 `delegation_snapshot_by_id`，不写第二份快照口径）。「委任不存在」与「存在但看不到」最后同答 `NotFound`，先读快照不会用返回码枚举存在性。
      契约踩到一个已有规则：`rejection_codes_come_from_the_route_itself` 明确「404 由框架自动生成，不得在 responses 里重复声明」。第一版给 revoke 写了 404，十条契约用例一起红——是规则生效，不是规则缺失。
      留痕两条路由都接 `reject_after_trace`（`project_id=None`：命令只知道跟踪项）。**反证做过**：摘掉 `create_delegation` 那处 → 新用例 `a_refused_delegation_leaves_a_denial_audit` 立刻红（`一次拒绝留一行审计 left: 0 right: 1`），恢复后转绿。
      用例：三条既有委任用例（含 `--delegation` 的观察门、过期、撤销后 unknown）从 `--db` 改 `--descriptor`；新增一条同时钉住「委任被拒」与「撤销被拒」各留一行 `denied`，并断言 `basis = create-delegation:BOD_NOT_FOUND`；无宿主判据扩到**八条**（加 delegate / delegate-revoke）。
      读数：`delivery_tracking_cli` **79**（原 78 + 新增 1）、`openapi_contract` 11。剩六条直开可写库：`send-check` / `send-reconcile` / `dispatch` / `dispatch-check` / `deploy-correct` 五条，加 `upload`（需先补端点）。**5.1 仍不勾。**
      进展（2026-11-30 第八批，`send-check` / `send-reconcile` 成对迁完，仍不勾）：宿主侧原本也没有这两条端点，先补 `POST /api/v1/delivery-send-intents/{id}/check` 与 `.../reconcile`（均 `served`）+ 四份契约 DTO；写端口 `TrackingWrite::check_send_intent` / `reconcile_send_intent`，实现落 `delivery_write`。`main.rs` 删旧实现 251 行，新实现在 `tracking_writes::send_check` / `send_reconcile`。
      命令结构只带意图 ID，**不带** `actor_id`：主体由写层从会话主体取，不接受自报。草稿、修订、证据、通道全由库读——让命令行声明「我认为发的是第几版」正是双点重验要挡的事。
      两处事务语义**相反**，不能合并：重验的阻断路径在同一段事务里已把意图与草稿转待重审、并写了 `block-send`，所以**必须提交**（回滚会让「为什么不能发」这条事实消失）；对账被拒时一行都没写，必须**回滚**，留痕只能在事务之外补。
      `IntentNotFound` 的映射刻意不走 `deny(NotFound)`：那会答通用 `BOD_NOT_FOUND`，把「哪个东西没找到」这条可操作信息丢掉，CLI 的下一步提示也就落空。现在答 **404 + `SEND_INTENT_NOT_FOUND`**——状态码是「不存在」，码保留对象前缀。「不存在」与「存在但当前主体看不到」仍同答一个码，不枚举存在性。
      `SendReconcileRequest.result` 保持**字符串**而不是枚举：非法取值要答 `SEND_RECONCILE_RESULT_INVALID`（与 CLI 同一个码），serde 在解析阶段就把它变成 `BOD_INVALID_ARGUMENT`，会丢掉「你写错了哪个词」。CLI 侧同一取值域**先本地挡一次**（`--result delivered` 不连宿主）：这条拒绝不归属任何业务对象，没有事务可回滚，拿它写 `denied` 只能填猜测——与 `a_refused_reconcile_leaves_a_denial_audit` 头注里的分界一致。
      留痕不重复计：重验的 `SEND_BLOCKED` 已在事务内写过 `block-send`，handler 直接返回、不再补 `denied`（否则一次阻断记成两条）；只有零写入的拒绝才走 `reject_after_trace`。对账被拒一律补一条（`reconcile-send`）。**两条都做了反证**：分别摘掉 → `a_refused_reconcile_leaves_a_denial_audit` 与 `a_refused_send_check_leaves_a_denial_audit_and_no_state_change` 各自红在 `一次零写入的拒绝留一行审计 left: 0 right: 1`，恢复后转绿。
      用例改造（都是宿主化的真代价）：五条既有 `send-check`/`send-reconcile` 用例从 `--db` 改 `--descriptor`；`acceptance_sb05` 在「停宿主 → 直接改库造失效证据」之后**再起一个宿主**（写命令不再自己开库），`acceptance_sb06` 与 `a_rollback_after_an_unknown_dispatch_...` 同批转换；无宿主判据扩到**十条**（加 send-check / send-reconcile）。
      读数：`delivery_tracking_cli` **79**、`openapi_contract` 11。剩四条直开可写库：`dispatch` / `dispatch-check` / `deploy-correct` 三条照模子迁，`upload` 需先补端点、放最后。**5.1 仍不勾。**
      进展（2026-11-30 第九批，`dispatch` / `dispatch-check` 成对迁完，仍不勾）：先纠正一处易混：宿主已有的 `POST /api/v1/delivery-send-intents/{id}/dispatch` 走的是 `file_upload_channel::dispatch_registered_upload`（**真的写出文件**），与这里要迁的 P10「制品分发意图」不是一回事，不能复用。新增 `POST /api/v1/delivery-tracking/{id}/dispatches` 与 `POST /api/v1/delivery-dispatches/{id}/check`（均 `served`）+ 四份契约 DTO（`DispatchAccept/Check Request`+`Response`）；写端口 `TrackingWrite::accept_dispatch_intent` / `recheck_dispatch_intent`，实现落 `delivery_write`，底层仍是 `accept_delivery_dispatch` / `recheck_delivery_dispatch`。`main.rs` 删旧实现 336 行。
      命名刻意避开 `dispatch` 前缀单用：写层叫 `accept_dispatch_intent` / `recheck_dispatch_intent`，与外发那条 `dispatch_send_intent` 并列时不至于读错。`actor_id` 由装配方从会话主体填（`--as` 照旧拒绝：对外动作的归属不接受自报）。
      事务语义又是相反的（与 send 一对同形）：`accept` 被拒时一行都没写，业务事务**必须回滚**，留痕在事务外补（`create-dispatch`，`Some(project_id)`，项目是请求点名给的，即便与跟踪项不符，审计记的也是调用方声称的那个）；`recheck` 的阻断路径已在事务里把意图转待复核并写了 `block-dispatch`，**必须提交**，且 `DISPATCH_BLOCKED` 不再补 `denied`（否则一次阻断记成两条）。
      `write_failed` 给 Dispatch 补了显式映射：`IntentNotFound` 与 `TrackingNotFound` → **404 + 原码**（`DISPATCH_INTENT_NOT_FOUND` / `DISPATCH_TRACKING_NOT_FOUND` 指向不同的下一步：抄错 ID 还是跟踪项已删），其余仍落兜底 422。与「不存在/不可见同答一码」不冲突——两者都不枚举存在性。
      **两次反证都做过**：分别摘掉两处 `reject_after_trace` → `dispatch_rejects_leave_a_denial_audit_and_no_intent`（`一次拒绝留一行审计 left: 0 right: 1`）与 `a_refused_dispatch_check_leaves_a_denial_audit_and_no_state_change`（`left: 0 right: 1`）各自红，恢复后转绿。
      用例改造里有两处必须让宿主**先退场**再直连：`tracking_versions_shows_accepted_and_dispatched_revisions` 读的是 `tracking versions`（只读直连，5.2 才迁），`accept_one_dispatch` 辅助的调用方是 `deploy-correct`（直连写，5.1 最后一条）——写路径不共用同一个写连接。（第十批更正：纠正也走宿主之后这条理由消失，该辅助已改为在调用方已起好的宿主上跑。）无宿主判据扩到**十二条**（加 dispatch / dispatch-check）。
      读数：`delivery_tracking_cli` **79**、`openapi_contract` 11。剩两条直开可写库：`deploy-correct`，加 `upload`（需先补端点）。**5.1 仍不勾。**
      进展（2026-11-30 第十批，`deploy-correct` 迁完，**5.1 仍不勾，只剩 `upload`**）：宿主侧原本没有纠正端点，先补 `POST /api/v1/delivery-dispatches/{id}/corrections`（`served`）+ 两份契约 DTO（`DeployCorrectionRequest` / `DeployCorrectionResponse`）；写端口 `TrackingWrite::accept_deploy_correction`，实现落 `delivery_write::accept_deploy_correction`（受理点被拒时一行未写 → **回滚**，留痕在事务外补）。`main.rs` 删旧实现 215 行（1680–1894），新实现在 `tracking_writes::deploy_correct`。
      请求刻意只有四项 + 两项审计语境：**没有** `project_id` / `target_id` / `dest_environment` / `dest_identity`。这四项由原动作继承（store 从 `delivery_dispatches` 读出来写进行里）——MP-T6 要防的正是「纠正时把东西投到另一个地方」，给调用方一个填写的机会就多一类这种失败。CLI 侧 `--target` / `--dest-environment` / `--dest-identity` 三个开关**明确拒绝并说明为什么**（不是「不支持」，是语义上不该存在）。
      `write_failed` 给 `DeployCorrectionError::OriginalNotFound` 补 404 + 原码 `DEPLOY_CORRECTION_ORIGINAL_NOT_FOUND`（与 P10 两条 404 同形：不枚举存在性，但保留「哪个东西没找到」这条可操作信息）；其余纠正错误仍落兜底 422（验收未过、授予不生效、逐次批准缺失或不属该授予、幂等键复用、原动作结果未知）。
      留痕用 `reject_after_trace(..., None)`：本端点不接受调用方自报项目，拒绝时连原分发行都可能不存在，填一个「从请求里捡来的项目」比留空更糟。**反证做过**：摘掉这处 → `deploy_correct_reports_a_missing_original_dispatch` 红在 `宿主侧的零写入拒绝也要在事务外留一行 denied left: 0 right: 1`，恢复后转绿。（过程中用整行批删清反证残留，误伤了同文件的 `accept_tracking_dispatch`——两处注释首句相同；`cargo check` 的 `unclosed delimiter` 暴露后已按原文复原并重跑门禁。）
      准入刻意**不加**成员闸门，与 P10 受理同形：命令只带原动作 ID，判定全部读库里已登记的事实（验收、通道策略、授予、逐次批准），`requested_by` 由装配方从会话主体填。加一道 `admit_existing_tracking` 会造出 CLI 直连时没有的拒绝类（「非成员纠正被拒」），那是行为变更而不是宿主化的必然结果，故未擅动——与 `reconcile_send_intent` 缺少 `StageRequirement::Release` 那条一并上报待定。
      用例：四条既有 `deploy-correct` 用例从 `--db` 改 `--descriptor`；`accept_one_dispatch` 改成「在调用方已起好的宿主上跑一次分发」（写路径现在共用同一个写连接，第九批「先停宿主」的理由消失）。「结果未知」与「停用授予」两条仍需停宿主直写库造事实，随后**再起一个宿主**。新增 `deploy_correct_reports_a_missing_original_dispatch`（404 码 + 拒绝留痕 + 业务零行）；「不得另指定目标」那条不再造库，改成断言**库文件根本没被创建**。无宿主判据扩到**十三条**（加 deploy-correct）。
      读数：`delivery_tracking_cli` **80**（79 + 新增 1）、`openapi_contract` 11；`cargo test --workspace` **2226 passed / 0 failed（65 套件）**；fmt / clippy `-D warnings` / migration-check（56 脚本 112 表）/ reach --check（五项全 0、结论「基线与代码一致」）/ openspec validate --all --strict（26）/ `bod verify-index`（G-50 PASS）全过。**5.1 只剩 `upload`**（卡在无 HTTP 端点，放最后）。
      进展（2026-11-30 第十一批，`upload` 迁完，**5.1 勾选**）：先定性再动手——`POST /api/v1/delivery-send-intents/{id}/dispatch` 早就存在且就是把 `dispatch_registered_upload` 接到 `upload_file`（真写文件），所以 `upload` 不是「没有端点」，是「CLI 还在自己开库」。迁移因此只改客户端：`tracking_writes::upload` 走这条路由，`main.rs` 删旧实现 155 行 + `RejectionTrace` / `trace_write_rejection` 71 行（留痕责任整体搬到宿主，不再留两套）。
      **`--path` 从「必填」改为「明确拒绝」**：设计（`design.md` 第 96 行）写的是「目的地目录仍只在渠道登记时绑定」，而 `admit_channel` 本来就用登记身份校验调用方给的路径——命令行再写一次目录，收益为零，风险是把「投到另一个地方」降级成一次参数手误。所以拒绝文案说清「不是不支持，是语义上不该存在」并给出替代动作（`--digest` / `--commit` 的拒绝保留原样）。**（更正，5.2 发现）原文这里指的是 `bod channel list --json`——那条命令不存在，`channel` 只有 register / revoke。文案已改成 `bod channel revoke` → 按新目录 `bod channel register --path` 重登记，用例 `upload_refuses_a_path_argument` 现在断言这条撤销命令必须在提示里。**
      契约加两项可选审计语境：`DispatchSendRequest` 增 `correlation_id` / `decided_at`（缺省仍由宿主取当下）。不加这两个字段，CLI 的 `--correlation` / `--decided-at` 就会变成「收下了但不生效」——那比拒绝更糟。
      **留痕缺口补上并反证**：`admit_file_upload` 的拒绝（未登记、非发布操作人、结果未知、意图不存在）在存储层零写入，旧 CLI 靠 `trace_write_rejection` 补一行 `denied`，宿主化后它会凭空消失。现在 `dispatch_tracking_send` 接 `reject_after_trace(..., Some(project_id))`，唯独 `SEND_BLOCKED` 不补——证据失效那一步已在同一事务提交了「为什么不能发」，再补就是两行。**反证做过**：摘掉这处 → `a_rejected_upload_leaves_a_denial_audit_in_the_host` 红在 `left: [] right: ["denied|upload-file:FILE_UPLOAD_UNAUTHORIZED|corr-upload-rejected"]`，恢复后转绿。
      `write_failed` 顺手把 `FileUploadError::IntentNotFound` 从 `deny(NotFound)`（通用 `BOD_NOT_FOUND`）改成 404 + 原码 `FILE_UPLOAD_INTENT_NOT_FOUND`，与 `Send` / `Dispatch` / `DeployCorrection` 三处同形：不枚举存在性，但不丢「哪个东西没找到」。
      用例：`file_upload_cli` 四条从 `--db` 改 `--descriptor`，夹具改成「登记渠道（直连）→ 起宿主 → 之后全程宿主」，`stop_host()` + 再取描述文件用来测「写出后宿主退出、重开按相同摘要补记回执」；新增 `upload_refuses_a_path_argument`（断言拒绝理由 + 目的地零文件 + 回执零行，防止「悄悄忽略参数」）。无宿主判据扩到**十四条**（加 upload），表已覆盖全部写子命令。
      读数：`delivery_tracking_cli` **80**、`file_upload_cli` **5**（4 + 新增 1）、`bod-app` lib `delivery_api` **61**（60 + 新增 1）、`openapi_contract` 11；`cargo test --workspace` **2228 passed / 0 failed（65 套件）**；fmt / clippy `-D warnings` / migration-check（56 脚本 112 表）/ reach --check（五项全 0、结论「基线与代码一致」）/ openspec validate --all --strict（26）/ `bod verify-index`（G-50 PASS）全过。
- [x] 5.2 只读子命令保持 `open_existing_readonly`。验证：缺库报错不建库；帮助文本与行为一致。
      读命令族共七条：`observe` / `tracking` / `tracking evidence` / `tracking versions` / `sources` /
      `coordination gaps` / `coordination resume`，全部已走 `open_readonly_for` → `open_existing_readonly`，
      所以本轮**没有实现改动**——要补的是「这句话还成不成立」的判据。原先只有
      `delivery_tracking_cli` 里跑 `tracking` 与 `sources` 两条，另外五条一条都没验过。
      新 `crates/bod/tests/read_only_cli.rs`（5 条）把七条命令放进一张表，验四件事：
      ① 缺库：非 0 退出、stdout 空、报错带路径、文件没被创建；② **0 字节文件（从未初始化）**：
      失败且文件仍是 0 字节——迁移一旦跑过它立刻变几十 KB，所以「文件大小不变」是「不跑迁移」的硬证据，
      不是推断；③ help 里写「只读」的命令集合 **恰好等于** 七条读命令 + `serve`；④ 缺库不顺手
      `create_dir_all` 出父目录，`--db` 指到目录时也按缺库拒并带上路径。
      第 ③ 条当场抓到一个真缺口：**`observe` 实现是只读的，help 却没写「只读」**（原句只有「读现有表算 §9
      观测读数」）。已补，并把这个「一张表就是名单」的关系写进 `open_readonly_for` 的文档注释。
      `serve` 是**显式例外**：`--readonly` 说的是挂载方式（不取写锁、不改 epoch），写宿主照样写库，
      所以它进期望集合而不是被 `if key != "serve"` 过滤掉——例外要写在代码里，不能靠过滤藏起来。
      三次反证都做过：① 把 `open_readonly_for` 临时换回 `SqliteStore::open` → 三条红
      （`observe 缺库必须失败 left: 0`／空 schema 库被迁移后照常返回读数／父目录被建出来）；
      ② 摘掉 `observe` help 里的「只读」→ help 断言红在「`bod observe` 读的是既有库…help 就该写明「只读」」；
      ③ 给写命令 `tier decide` 挂上「只读」→ 集合比对红在 `left` 多出 `"tier decide"`。三次都复原后转绿。
      旧的两命令用例从 `delivery_tracking_cli` 撤掉（80 → 79）并留一行指路注释：一个判据两份用例，
      迟早只改一份。
      读数：`read_only_cli` **5**、`delivery_tracking_cli` **79**、`cargo test --workspace`
      **2232 passed / 0 failed（66 套件）**；fmt / clippy `-D warnings` / migration-check（56 脚本 112 表）/
      reach --check（五项全 0、结论「基线与代码一致」）/ openspec validate --all --strict（26）/
      `bod verify-index`（G-50 PASS）全过。
- [x] 5.3 成员/发布操作人 CLI 同样走宿主。验证：与 2.1/2.2 同一拒绝码。
      `bod member add|remove`、`bod operator add|remove` 经 `host_client` 打宿主：本命令组没有一行 `SqliteStore::open`，`--db` / `--company` / `--as` 明确拒绝并给替代动作。宿主侧新增四条 `served` 路由：`POST|DELETE /api/v1/projects/{id}/members[/{principal}]`、`POST|DELETE /api/v1/release-operators[/{principal}]`；写端口新增 `apply_project_membership` / `apply_release_operator`，准入仍是 2.1/2.2 的 `membership::apply` / `release_operator::apply`——**同一份判定，不是第二套**。
      拒绝码同源：管理权不足 `BOD_SCOPE_DENIED`（403）。这一档刻意不进 `write_failed` 的兜底（那里是 422）：这份权限说的是「你是谁」，改请求改不出来；落成 422 会让人以为参数写错了。
      审计语境（`correlation_id` / `decided_at`）由宿主取当下，**请求里没有这两个字段**：让调用方给判定时刻，等于让它把授权时间点回拨到失效之前，而这条路径正是管理权限的入口。停用不带请求体，主体只从路径取（两处都能指定主体时，写错一处会被另一处盖住）。
      用例：`project_admin_cli` 12 条（无管理权零行零审计、登记后重放 `unchanged` 且审计仍 1 行、停用使 `active=1` 归零、项目范围授权不足以登记发布操作人、公司范围授权可登记并停用、**撤权后连停用也被拒**、无宿主 `BOD_HOST_UNAVAILABLE` 且库不被创建、`--db` 被拒且不建库）；`delivery_api::tests` 4 条（403 与零行、登记/重放/审计、停用后 StageFacts 装配看不到成员、发布操作人名单生效与停用）。本机 `project_admin_cli` 12 / `delivery_api` 51 / `openapi_contract` 11 全过。

## 6. 桌面 Vue 工作台

- [x] 6.1 在 3.x/4.x `served` 之后引入 Vue 3.5 + Vite 6，锁定 `package-lock.json`，回填 `docs/compat/toolchain.md`（版本、许可证 MIT、peer、Node 实测）。验证：`apps/workbench` 构建与类型检查通过；Rust crate 不出现 vue/vite。
  - 落地（2026-12-01）：`vue@3.5.46`、`vite@6.4.6`、`@vitejs/plugin-vue@6.0.11`、`vue-tsc@3.3.14`
    全部**精确版本**（无 `^`、无 `latest`），`package-lock.json` 入库；许可证均 MIT（`typescript` 为 Apache-2.0，
    版本 5.9.3 沿用声明 `^5.9.2`）。本机 Node `v22.22.2` / npm `10.9.7` 实测，`vite@6` 与 `plugin-vue@6`
    的 engines 在 22 上满足（后者要求 `>=22.12.0`）。
  - 构建链改为 `typecheck`（`vue-tsc --noEmit`，覆盖 `src` 与 `vite.config.ts`）→ `test`
    （`tsc -p tsconfig.test.json` 只编 `connection.ts` 与其用例，再 `node --test`）→ `build`
    （`vue-tsc` + `vite build` → `dist/`）。原生 DOM 版 `main.ts` 按 ADR-0012 §5 改为 Vue 组件
    （`App.vue`），判读逻辑仍全部来自 `connection.ts`，不双轨；`tsconfig.build.json` 与
    `scripts/copy-static.mjs` 随之删除。
  - 「Rust crate 不出现 vue/vite」做成守卫而非一次 grep：`xtask verify --stage P0` 新增
    `[G-1b]`，扫 `crates/*`、`xtask`、根清单与 Tauri 壳。**第一版只认内联 `vue = "3"`，
    反证时 `[dependencies.vue]` 仍报 PASS**——已改为同时识别表形式与 `[target.'cfg(..)'.dependencies.x]`，
    并补 `frontend_dependency_in_table_form_is_a_violation` 用例。反证：注入表形式后
    `[G-1b] FAIL ... dependencies.vue`、`verify` 退出码 1，复原后 PASS。
  - 读数（实跑）：`npm ci` rc=0；`npm run typecheck` rc=0；`npm test` **8 tests / 8 pass / 0 fail**；
    `npm run build` rc=0，产物 `dist/index.html` + `assets/index-*.css|js`（67.15 kB，gzip 26.96）；
    `cargo test -p xtask` **68 passed / 0 failed**（含 3 条前端依赖守卫用例）；`--self-test` PASS。
- [x] 6.2 从 `verification/openapi.json` 生成 DTO，页面禁止手抄业务字段。验证：改契约字段名后生成类型编译失败或漂移检查失败。
  - 落地（2026-12-01）：生成器放在 `xtask/src/workbench_dto.rs`（`cargo xtask workbench-dto`），
    **不引入 npm 生成器**——`openapi-typescript` 要多拉一条依赖链，而本机 npm 元数据曾慢到 22 秒/次；
    xtask 已有 `serde_json`，生成器模块 600 余行（含 6 条单测）。产物 `apps/workbench/src/generated/api.ts`
    （601 行、**70 个组件**：58 个对象 + 12 个枚举），组件名与字段名都按字母排序、LF、末尾单换行，
    否则两次运行顺序不同就会让漂移检查变成噪音。npm 侧入口按 ADR-0012「写进构建脚本」：
    `npm run gen:api` / `npm run api:drift`（要 `cargo` 在 PATH 上；`build`/`test` 不依赖它们，
    生成物已入库，缺 cargo 时前端照常可构建）。
  - 覆盖的 schema 构造：`$ref`（含组件内引用）、`enum`（字符串字面量联合）、
    `anyOf`/`oneOf`（`[T, {"type":"null"}]` → `T | null`）、`type: ["x","null"]` → `x | null`、
    `array`+`items` → `Array<T>`、`string`/`integer`/`number`/`boolean`、内联对象。
    **未实现的构造一律报错，不回落 `any`**：`additionalProperties` 映射表、多类型联合、
    内联空对象、指向不存在组件的 `$ref`。回落 `any` 等于把「字段名写错也能编译」放回来。
  - 字段名保持契约的 `snake_case`，前端不做驼峰转换——少一层映射就少一处漂移点；
    代价是页面里出现 `view.tracking_id` 这种写法，这是有意的。整数统一 `number`：
    超过 2^53 的 `uint64` 会丢精度，生成物头部写明了这条限制。
  - 两条守卫进 `xtask verify --stage P0`：**`[G-1c]`** 生成物与「按当前契约重新生成」逐字相等，
    不一致时打印第一处不同行（左=磁盘、右=契约生成）并提示重生成；**`[G-1d]`** `apps/workbench/src`
    下除 `generated/` 外不得 `interface X` / `type X =` 声明与契约组件同名的类型。
    `[G-1d]` 只查**类型名**：字段级复制在 TS 里不可靠区分（`{ pid, address }` 既可能是桥接形状
    也可能是契约子集），字段级防线是反向验证本身。
  - 反证三条（都实跑过，复原后转绿）：
    ① 改契约：把 `DeliveryTrackingView.tracking_id` 改成 `tracking_ref`（连 `required` 一起改）、
    不重生成 → `workbench-dto --check` 与 `verify` 均 **rc=1**，
    报文 `第 258 行，磁盘上 tracking_id: string; 契约生成 tracking_ref: string;`；
    ② 手抄：往 `src/` 放一个 `export interface DeliveryStatus {}` → `[G-1d] FAIL …:2 手写了契约类型 DeliveryStatus`，rc=1；
    ③ 编译：用一次性探针 `src/__reverse_probe.ts`（`return view.tracking_id`）——契约改名前 `vue-tsc` 通过，
    按改过的契约重新生成后报 **`TS2339: Property 'tracking_id' does not exist on type 'DeliveryTrackingView'`**。
    三条反证文件均已删除，契约已 `git checkout` 复原。
  - 边界（如实记录，不算已消灭）：① `tsc` 级「编译失败」这次靠一次性探针证明，**页面此刻还没有 HTTP 调用**
    （6.3 才落），所以「页面禁止手抄」当前是空真 + 由 `[G-1d]` 守着，真正的使用点证明要等 6.3；
    ② Tauri 命令面不在 OpenAPI 契约里——`apps/desktop/shell` 的 `connection_status` →
    `App.vue` 里的 `RawConnectionStatus` 仍是手写形状，`[G-1d]` 按契约组件名匹配，所以不会误报它，
    它归 6.6「原生桥接仅白名单」收口；    ③ `verification/openapi.json` 的描述文本变化不会引起
    `[G-1c]` 失败（生成物只含结构，不含 `description`），字段名/必填/类型/枚举值变化才会。
  - 读数（实跑）：`workbench-dto` 生成 70 组件、`--check` rc=0；`verify --stage P0`
    G-1/G-1b/G-1c/G-1d/AGENTS/G-50 全 PASS；`--self-test` PASS；`cargo test -p xtask` **75**
    （68 + 7 条生成器用例）；`cargo test --workspace` **2242 passed / 0 failed（66 套件）**；
    migration **56 脚本 / 112 表**；`reach --check` **五项 0**，结论「基线与代码一致」；
    `bod verify-index` **G-50 PASS**；openspec **26 passed**；fmt / clippy `-D warnings` rc=0；
    npm `typecheck` rc=0、`test` **8/8**、`build` rc=0（产物 67.15 kB / gzip 26.96，与 6.1 一致——
    生成物是纯类型，`vue-tsc` 检查它但不进包体）。另用 Python 独立交叉核对生成物与契约：
    58 接口 + 12 枚举的字段集合、可选性、枚举取值**问题 0**。
- [x] 6.3 屏幕 3.1 交办：导入已有制品、草稿未提交、成功回执含宿主引用与修订。验证：保存草稿后 outbox 为 0；提交走 HTTP 幂等键。
  - 落地（2026-12-01）：三处改动，缺一处屏幕都跑不起来。
    ① **宿主对白名单 Origin 回 CORS 头**（`host_guard::cors_origin` +
    `host_handshake::respond_preflight`）。这是必要前提而不是顺手扩权：ADR-0012 要求
    「屏幕只调用宿主 API」，而浏览器跨源读响应必须要 `Access-Control-Allow-Origin`；
    `host_guard` 原文档写着「不发 CORS 头，因为工作台不经 WebView fetch」——那个前提正是
    被 6.3 推翻的，所以改的是前提，不是绕过它。范围写死：只在**恰好一个** Origin 且
    规范化后命中白名单时精确回显（回显请求里的原值，浏览器按字节比较来源），并带
    `Vary: Origin`；**不发 `*`**、不发 `Access-Control-Allow-Credentials`；`OPTIONS` 预检
    在过完 Host/Origin 后立即短路，不进路由、不触发任何写，允许头为
    `Content-Type, Authorization`（产品接口一律 Bearer）。非白名单来源连预检都是 403
    且响应里没有任何 CORS 头。
    ② **`host_session` 命令**：地址与密钥分两条命令取。`connection_status` 继续只回
    可公开事实（地址/pid/实例/归属/关窗动作），`host_session` 回地址与会话密钥；
    前端把它直接闭进 `createClient` 的闭包，不存 ref、不进 DOM、不进错误文案。
    ③ **屏幕 3.1**：`src/api.ts`（客户端：Bearer 只进请求头、`credentials: "omit"`、
    非 JSON 不冒充业务码、错误文本脱敏）、`src/screen31.ts`（纯逻辑：类型闸门、请求体装配、
    回执文案）、`src/screens/AssignmentScreen.vue`（导入 → 草稿 → 提交三段链，前置没完成
    就禁用后段）、`App.vue` 改成工作台壳（连接页降为顶部状态条，一级入口三枚，
    后两枚如实标「后续任务」）。闸门名单与 `workbench_ia::assignment_write_open` 同源：
    未开放的五类留在列表里并写明原因，隐藏会让人以为缺功能。
  - 判据一（保存草稿后 outbox 为 0）：`http_draft_save_leaves_outbox_and_intents_empty`
    ——保存后 `delivery_drafts` 恰好 +1，而 `delivery_send_intents` 与 `outbox_deliveries`
    仍是 0。只断言 outbox 不够：草稿若顺手登记了意图，outbox 为 0 也可能只是还没派发。
  - 判据二（提交走 HTTP 幂等键）：`http_draft_send_replays_on_the_same_idempotency_key`
    ——同键第二次提交 `replayed=true`、`send_intent_id` 与首次相同，两张表都不增行；
    `http_assignment_replays_on_the_same_idempotency_key` 覆盖导入侧：同键重放
    `created=false`、引用与版本不变、跟踪项行数不变。
  - 反证三条（都实跑过，复原后转绿）：
    ① 把 `if method == "OPTIONS"` 改成 `if false && …` → `preflight_is_answered_before_routing`
    红，报文 `{"error":"BOD_NOT_FOUND"}`（预检落进路由变 404，浏览器据此判预检失败）；
    ② 把 `cors_headers` 的 `None` 分支改成发 `Access-Control-Allow-Origin: *` →
    `product_response_echoes_only_the_listed_origin` 红（无 Origin 的 CLI 请求也拿到了头）；
    ③ **真实使用点**（补 6.2 边界①：当时页面还没有 HTTP 调用，只能靠一次性探针证明）：
    把 `DraftResponse.revision` 改成 `revision_no`（连 `required`）→ 不重生成时 `[G-1c]` rc=1，
    报文精确到第 375 行「磁盘上 `revision: number;`、契约生成 `revision_no: number;`」；
    重生成后 `vue-tsc` 在**四处真实使用点**报错：`screen31.ts:284` / `screen31.ts:303`
    （`TS2339: Property 'revision' does not exist on type 'DraftResponse'`）、
    `screen31.test.ts:42`（`TS2353`）、`AssignmentScreen.vue:324`。复原方向也验了：
    契约 `git checkout` 回原、生成物留新 → `--check` rc=1（第 375 行 `revision_no` vs `revision`），
    重生成后 `typecheck` 回到 rc=0。
  - 边界（如实记录，不算已消灭）：① 事件流的 401 分支仍不带 CORS 头——`stream_events`
    在线程里拿不到本连接的回显，屏幕 3.1 不用事件流，留给 6.4/6.6 把 `cors` 带进线程；
    ② `tauri.conf.json` 的 `csp` 仍是 `null`，WebView 内注入脚本能拿到密钥，6.6「原生桥接
    仅白名单」收口；③ 前端 DOM 未断言（归 6.7），本轮前端证据是 `node --test` 的纯逻辑
    用例与构建读数，不是页面渲染证据。
  - 读数（实跑）：`cargo test --workspace` **2252 passed / 0 failed（66 套件）**；
    `cargo test -p bod-app --lib` **1705 passed / 0 failed / 2 ignored**（含新增 10 条：
    CORS 3 + `cors_origin` 4 + 6.3 判据 3）；`cargo test -p xtask` 75（不变）；
    migration **56 脚本 / 112 表**；`reach --check` **五项 0**，结论「基线与代码一致」；
    `verify --stage P0` G-1 / G-1b / G-1c / G-1d / AGENTS / G-50 全 PASS；`--self-test` PASS；
    `bod verify-index` **G-50 PASS**；openspec **26 passed**；fmt / clippy `-D warnings` rc=0；
    `apps/desktop/shell` 独立 workspace `cargo check --offline` **rc=0**（新增命令编译通过）；
    npm `typecheck` rc=0、`test` **24/24**（8 + 6 客户端 + 10 屏幕逻辑）、`build` rc=0
    （`dist` 86.33 kB / gzip 33.88，比 6.1 的 67.15 kB 大在 Vue 运行时与三段表单）。
- [x] 6.4 屏幕 3.2 待决：列表行含项目/目标/阻塞/责任人；提交前展示决定与影响；冲突后刷新。验证：与 4.2/4.3 同一夹具。
  - 落地（2026-12-01）：`src/screen32.ts`（纯逻辑：动作闸门、影响文案、请求体装配、回执文案）、
    `src/screens/DecisionScreen.vue`（列表 → 选中 → 决定与影响 → 提交）、`src/result.ts`
    （`Built<T>` 从 `screen31.ts` 抽出，两屏共用同一种「要么给出值要么给出原因」）、
    `App.vue` 把「待我决定」从占位换成真屏。列表行按契约字段直接渲染：`project_id` /
    `customer_id`+`environment`（无目标时退回 `subject`）/ `summary` / `blocking_actor`
    （宿主哨兵 `unassigned` 显示为「未指派」，不写成一个人名）/ `required_decision` /
    `available_actions`。
  - **一处必须写在最前面的宿主事实**：`POST /workbench/decisions/{id}` 只派发 `observe`
    （`submit_workbench_decision` 的 match 只有这一支），而 `available_actions` 是「宿主
    有入口」的投影——`draft` / `send` / `link-source` 各有自己的已实现路由，却从这个入口
    提交会得到 422 `DECISION_ACTION_UNSUPPORTED`。所以界面把四个码都渲染出来、只让
    `observe` 可提交，其余写清去交办页做。**没有**为了「按钮可点」在决策入口里加一支
    绕过既有写入口的分支：那是 ADR-0011「宿主唯一写者」明令禁止的形状。
  - 判据（与 4.2/4.3 同一夹具，且**两边共用一个文件**）：
    `apps/workbench/testdata/screen32-observe.json` 是屏幕真实装配出的请求体
    （`coverage:trk-a:t-a`、`expected_revision = "1"`、`customer-a/prod`，即
    `store_with_two_projects` 的值）。前端 `screen32.test.ts` 断言装配结果与这份文件
    **深相等**；宿主侧 `workbench_decision_accepts_the_workbench_request_body` 用
    `include_str!` 把同一份文件喂给 `submit_workbench_decision`，断言 200、`dispatched=true`、
    观察行 +1，且备注与观察时刻原样落库
    （`复验：现场版本 3.5.2，界面已修复|2026-12-01T10:00:00Z`）。
    两边共用一个文件，所以字段改名不会「各测各的绿」。
  - 冲突后刷新：界面把 409 `DECISION_REVISION_CONFLICT` 与其它错误分开——清键、清回执、
    刷新列表、提示按新摘要重新决定，不当成「保存失败请重试」。判据侧复用 4.3 的
    `workbench_decision_stale_revision_writes_nothing`（过期修订回 409 且观察与待决都不变）
    与 `workbench_decision_after_revoke_is_rejected`（撤权后 404、零写入）。
  - 反证三条（都实跑过，复原后转绿）：
    ① 把 `screen32-observe.json` 里的 `expected_revision` 改成 `expectedRevision` →
    前端 `# fail 1`（「与本屏装配结果不一致」），宿主侧同一轮
    `cargo test … workbench_decision_accepts_the_workbench_request_body` 红，报文
    `RouteError { status: 422, code: "BOD_INVALID_ARGUMENT" }`（`deny_unknown_fields`
    在解请求体时就拒了）。这条同时证明「共用文件」不是摆设：只改一边，两边都红。
    ② 把 `ACTION_OPTIONS` 里 `draft` 的 `here` 改成 `true` → `not ok 29`（「本屏只受理
    observe」）与 `not ok 39`（影响文案不再提 422）同时红。
    ③ 空修订这条守住「澄清问题/对账案件不在本屏提交」：这两类条目 `available_actions`
    为空、`expected_revision` 为空串。**更正一处初稿说法**：最初注释写成「空串送到宿主会
    让冲突检查形同虚设」，核对后不成立——`decision_revision` 确实退回 `expected_revision`，
    但这类条目的动作闸门先以 422 `DECISION_ACTION_NOT_ALLOWED` 拒绝，所以它是一道
    用户体验闸门（提前说清），不是安全闸门。注释已按事实改写。
  - 边界（如实记录）：① 界面不区分「刚好 200 条」与「被 `LIST_BOUND` 截断」——
    `DecisionList.total` 是截断后条数，宿主没有 `truncated` 标志，这一条要改契约才能说清；
    ② 409 的刷新路径只有组件逻辑，没有 DOM/组件级断言（未装 `@vue/test-utils`），
    归 6.7；本轮前端证据是纯逻辑用例与构建读数。
  - 读数（实跑）：`cargo test --workspace` **2253 passed / 0 failed（66 套件）**；
    `cargo test -p bod-app --lib` 新增 1 条共用夹具用例；migration **56 脚本 / 112 表**；
    `reach --check` 五项 0（基线一致）；`verify --stage P0` G-1 / G-1b / G-1c / G-1d /
    AGENTS / G-50 全 PASS；`--self-test` PASS；`bod verify-index` **G-50 PASS**；
    openspec **26 passed**；fmt / clippy `-D warnings` rc=0；
    npm `typecheck` rc=0、`test` **42/42**（8 + 6 客户端 + 10 屏幕 3.1 + 18 屏幕 3.2）、
    `build` rc=0（`dist` 96.43 kB / gzip 37.40，比 6.3 的 86.33 kB 大在待决屏）。
- [x] 6.5 屏幕 3.3–3.4：目标详情（制品、验收、分发、待对账）与更正时间线（历史版本保留）。验证：两客户目标独立呈现；C03 三态分列（执行完成 / 测试通过 / 现场未生效）。
  - **先补的是宿主缺口，不是界面**：列表端点只回「一个可见目标一行 + 结论码」，
    `GET /delivery-tracking/{id}` 的目标项只有 `verdict` / `reason` / `evidence_revision` /
    `observed_at`——制品、分发、验证、现场、更正五件事一件都装不下。所以本任务先加一个只读端点
    `GET /api/v1/workbench/deliverables/{id}` → `DeliverableDetail`（13 个新组件，契约 bless 后
    工作台 DTO 从 70 涨到 83）。**没有**把这些字段塞进已冻结的 `DeliveryTrackingView`。
  - 落地：`crates/bod-app/src/deliverable_detail.rs`（行类型 + DTO + 投影）、
    `store/delivery.rs::delivery_detail_rows`（视图 1 组 + 观察 / 验证 / 分发 / 意图 / 更正各 1，
    不按目标数增长）、`delivery_tracking::target_facts`（把「最新观察」规则从判定里抽出来共用）、
    `TrackingRead::deliverable_detail`（默认 `None`，测试替身不必实现）。
    前端 `src/screen33.ts`（三态分列、时间线、空态文案）+ `src/screens/DeliverableScreen.vue`。
  - **三态为什么不能合成**：`分发受理` / `测试通过` / `现场观察` 任意一件都能独立成立。
    规格里那个场景——外部执行完成且测试通过、现场仍是旧版——任何单一状态码都会说谎。
    三行恒定输出：没有分发时写「尚未受理任何分发；这一项没有事实，不是「不需要」」，
    而不是省掉这一行（省掉会被读成「不需要分发」）。
  - **不提供「客户已使用」**：本仓没有客户验收回执的存储，所以响应里没有该字段。
    给一个恒 `false` 的字段比不给更糟——它会被读成「查过了，没有」。界面改为一句
    `claimNote`：现场已观察时也只能说「已部署到现场」，不能说「客户已验收使用」。
  - 更正时间线：`applicability` 由「是否存在更晚的更正动过同一批目标」判定（同一判定时刻按
    `correction_id` 排，不猜时间）；「当时版本」取**被更正的发送意图**的 `text_revision` /
    `evidence_revision`，不是跟踪项今天的 `resource_version`；意图不在快照里时给 0 / 空串，
    界面照实写「当时版本未知」。`affected_json` 解析失败不跳过——新增
    `DeliveryError::UnreadableCorrection`（码 `DELIVERY_UNREADABLE_CORRECTION`），
    静默跳过会让用户看到一份少一条的历史还以为那是全部。
  - 授权：容器可见性 `read_container` + 目标粒度 `target_visible`，与 `evaluate_read` 同一处；
    一条目标都不可见时 404，不回 200 空 `targets`（那等于承认「存在，但你没份」）。
    分发阻塞按 `target_id` 收窄，别的客户的分发卡住不能说出去。
  - 判据三条（`delivery_api` 的 `detail_` 用例，夹具 `store_with_detail` 让甲乙共享同一制品
    `rev-1`）：① `detail_keeps_distribution_verification_and_field_separate_per_target`
    ——甲有分发 / 乙没有，两边的 `field.observed_at` 各自是 `2026-11-20` 与 `2026-11-18`；
    ② `detail_timeline_keeps_the_version_each_correction_replaced`——两条更正
    `superseded` / `current`，`previous_text_revision = 2`、`previous_evidence_revision = "rev-1"`；
    ③ `detail_hides_other_customers_targets_and_says_not_found_when_none_remain`
    ——绑定甲的客户只见 1 个目标，绑定不相关客户的主体得 404 `BOD_NOT_FOUND`。
    另有 5 条纯逻辑用例在 `deliverable_detail::tests`（时间线适用性、不可见目标不入线、
    对账只列要人动手的、RFC 3339 换算含闰日）。
  - 反证三条（都实跑，复原后转绿）：
    ① 前端把「现场」那一行在验证通过时省掉（三态合成最常见的写法）→ `not ok 43`（三态分列）、
    `not ok 44`（共享制品不互相借用）、`not ok 47`（回滚文案）同时红；
    ② 时间线文案追加一句「（跟踪项当前 v999）」→ `not ok 49` 红。这条顺带**修了一处弱断言**：
    初版用 `assert.match(/文本 v2 · 证据 rev-1/)`，追加一句仍能匹配，改成逐字相等才拦得住
    「拿今天的版本冒充当时」；
    ③ 宿主侧把 `project()` 里 `container == ByTarget` 的目标过滤短路掉 → 客户主体看到 2 个目标
    （报文里 `customer-b` 的 `rev-b` 直接泄漏），`detail_hides…` 红。
  - 读数（实跑）：`cargo test --workspace` **2261 passed / 0 failed（66 套件）**；
    `cargo test -p bod-app --lib` **1714 passed / 0 failed / 2 ignored**（+8）；
    `cargo test -p xtask` 75；`workbench-dto` 组件数 70 → **83**，`[G-1c]` PASS；
    reach 基线补 `deliverable_detail live` 后五项 0；migration 56 脚本/112 表；
    `verify --stage P0` 全 PASS；`--self-test` PASS；`bod verify-index` G-50 PASS；openspec 26；
    fmt/clippy 0；npm `typecheck` 0 / `test` **54/54** / `build` 0（105.26 kB / gzip 40.20）。
  - 边界（未消灭）：① 详情响应没有 `truncated` 之类标志，列表仍是 `LIST_BOUND = 200` 截断
    （与 6.4 同一条契约缺口）；② 分发表的 `verdict` / `verdict_evidence_revision` 已落库但
    详情未输出——受理时的判定与今天的判定并列展示需要先决定用哪种口径，留给后续；
    ③ DOM 级断言仍归 6.7。
- [x] 6.6 切换项目丢弃过期响应；原生桥接仅白名单。验证：慢请求返回时当前项目视图不被覆盖；业务写不经过 Tauri invoke 打 SQLite。
  - **两件事都是「同一份判据，不能三处各写」**：过期响应的判据只有一条（发出顺序与落回
    顺序不一致时，早发的必须在落地前被判定作废），桥接的判据只有一条（只允许白名单命令）。
    屏幕 3.2/3.3 各写一遍 `if (token !== current)` 必然出现三种略有差别的实现，
    而差别只在竞态下暴露；桥接允许 `invoke` 散落在组件里，则「业务写绕开宿主」从代码上
    再也查不出。所以两处都先收成单一实体：`src/latest.ts` 与 `src/bridge.ts`。
  - 过期丢弃：`createLatest()` 发号，`run(task)` 返回 `fresh` / `failed` / `stale`，
    `cancel()` 供卸载时作废。**`stale` 不是失败**，调用方连 `loading = false` 都不许写
    ——那会把新请求的「读取中」提前关掉。三屏只用了两屏：3.1 交办页不适用，
    写请求的结果是**回执不是视图**，用户改了表单也不能把「已经发生的事」丢掉。
  - 项目有了明确所指：`committedProject` 只在点「刷新列表」时提交，界面显示
    「当前视图：<committed>」；输入框改了没点刷新时如实写「输入已改成「x」，点刷新才切换」。
    不这么做的话，「框里写 b、列表是 a」看起来是对的，比报错更难发现。
    3.3 的详情另有一个作废器：换项目时 `cancel()` + 清选中 + 清 `detailLoading`
    （否则 stale 分支会让「正在读取详情」永久卡住）。
  - 提交后的刷新也分三种说法：`await load()` 返回 `stale` 时不再拿旧列表推「该条已离开列表」，
    改写成「期间列表被另一次刷新取代，本条去向以下次列表为准」；409 的「列表已刷新」
    同样按 `fresh` 才敢说。
  - 桥接白名单：`BRIDGE_COMMANDS` 两项（`connection_status` / `host_session`），
    `assertBridgeCommand` 是白名单的执行点，`connectBridge()` 找不到原生宿主回 `null`
    （不退回模拟数据），**不导出裸 `invoke`**。静态守卫在 `bridge.test.ts`：业务文件里
    出现 `invoke` / `__TAURI_INTERNALS__` 即红，报错给出文件与命中词。
  - 跨语言一致性：`[G-1e]` 在 `xtask/src/bridge_guard.rs` 解析壳侧 `generate_handler![...]`
    与前端 `BRIDGE_COMMANDS`，要求**集合相等**且都落在硬编码的 `ALLOWED` 里；
    另拦窗口层出现 `rusqlite` / `Connection::open` / `sqlite3_open`。
    放 xtask 而不是 shell 单测的原因很硬：`apps/desktop/shell` 是**独立 workspace**
    （tauri 依赖图约 427 个包），`cargo test --workspace` 根本不编译它，没有这条守卫，
    壳侧改动在本仓没有任何门禁会看。解析器只认裸标识符，带路径的写法会因不在白名单报错
    ——宁可误报，也不做模糊匹配放过「换了一种写法的新命令」。
  - CSP 顺带收口（第 34 条的已知边界）：`csp: null` → `script-src 'self'` +
    `connect-src 'self' ipc: http://ipc.localhost http://127.0.0.1:* http://localhost:*`
    + `object-src 'none'` / `base-uri 'none'` / `frame-ancestors 'none'`。
    `style-src` 保留 `'unsafe-inline'`（Vue 会写内联 style 属性），`script-src` 不许带
    `unsafe`——这条也进了 `[G-1e]`：CSP 退回 `null`、缺 `script-src`、或 `script-src` 出现
    `unsafe` 都 FAIL。构建产物 `dist/index.html` 只有一个外部 module script，无内联脚本。
  - 判据与反证（八条都实跑，除 CSP 只到构建外，其余复原后转绿）：
    ① `latest` 成功分支去掉序号比较 → `not ok 21/24/26` 三条红；
    ② 失败分支去掉序号比较 → `not ok 22` 红（过期错误会写成当前错误）；
    ③ `DeliverableScreen.vue` 里塞一句 `__TAURI_INTERNALS__.invoke("history_list")` →
    静态扫描红并报出 `screens/DeliverableScreen.vue` + 命中词；
    ④ `BRIDGE_COMMANDS` 加第三项 → `not ok 8/9/11` 红；
    ⑤ 壳 `generate_handler!` 加 `sql_query` → `[G-1e] FAIL 壳注册了白名单外的命令`，rc=1；
    ⑥ 前端白名单加 `history_list` → `[G-1e] FAIL 前端白名单含壳未批准的命令`，rc=1；
    ⑦ `csp` 改回 `null` → `[G-1e] FAIL …任何注入脚本都能拿到会话密钥`，rc=1；
    ⑧ `script-src 'self' 'unsafe-inline'` → `[G-1e] FAIL script-src 含 unsafe`，rc=1。
  - 读数（实跑）：`cargo test --workspace` **2269 passed / 0 failed（66 套件）**（6.5 是 2261，+8）·
    `cargo test -p bod-app --lib` **1714 / 0 / 2 ignored**（本轮未动宿主）·
    `cargo test -p xtask` **83**（75 → 83）· 前端 `npm test` **66 / 66**（54 → 66，+12）·
    `workbench-dto` 83 组件、`[G-1c]` PASS · `[G-1e]` PASS（新增）· reach 五项 0 ·
    migration 56 脚本/112 表 · `verify --stage P0` 全 PASS（G-1/G-1b/G-1c/G-1d/G-1e/AGENTS/G-50）·
    `--self-test` PASS · openspec 26 · fmt 0 · clippy 0 · npm `typecheck` 0 / `test` 66/66 /
    `build` 0（107.13 kB / gzip 40.88）· 壳构建 `cargo build --manifest-path
    apps/desktop/shell/Cargo.toml` 首次 2m43s、改 CSP 后 15.75s 通过。
  - 边界（未消灭）：① CSP 只做到「配置被接受 + 构建通过」，**真窗口未验证**，仍列已知限制；
    ② 过期丢弃是「最后一次胜出」，不是「取消传输」：慢请求仍在网络上跑完，只是结果被丢，
    真取消要 `AbortController`，会改 `api.ts` 的 fetch 签名，本轮没做；③ **屏幕内 `load()`
    的三态分流没有自动化用例**——`.vue` 不进 `node --test`，仓里也没有 `@vue/test-utils`，
    `latest.ts` 只覆盖纯逻辑；现在靠 typecheck 与 6.7 的真窗口断言；④ 3.1 交办页仍是
    单请求单回执，没有并发写保护（有幂等键兜底）；⑤ 列表 `LIST_BOUND = 200` 截断
    （与 6.4/6.5 同一条契约缺口）；⑥ 事件流 401 分支仍无 CORS（第 33 件边界③未变）。
- [x] 6.7 前端测试：组件/投影用例覆盖 6.3–6.6 主路径与空列表。验证：CI workbench 脚本绿；真窗口 DOM 未覆盖则写入出口报告已知限制，不标 Supported。
  - **没有装 `@vue/test-utils`，也没有做 DOM 断言**——这是本轮的第一个决定，理由不是省事：
    装它要连带引 jsdom/happy-dom 并把 `.vue` 编进 `node --test`，等于换掉测试运行器；
    而真正无覆盖的东西不是「DOM 长什么样」，是「三态怎么落」。所以把组件里最后一层判断
    搬进纯函数，让「组件用例」变成「组件决策用例」，DOM 那半如实记为未覆盖。
  - 新增 `src/listview.ts`：`decideListLoad()` 回答三个互斥问题——丢不丢（`write: "none"`）、
    报不报错（`write: "error"`）、提交什么（`items` / `total` / `committedProject` /
    `projectChanged` / `selectionGone`）。组件里只剩机械赋值，`if` 链没了。
    两个屏幕的重复 `type LoadOutcome` 也一并收进这里。
  - 顺带修两处投影缺口：① 3.2 的空列表文案原来**硬编码在模板里**，加不加项目过滤说同一句话
    ——抽成 `screen32::emptyDecisions(hasProjectFilter)`，两种说法都必须写明「不等于没有风险」；
    ② 3.3 在「选中项已不在列表」时只清 `detail` 不清 `detailError`，界面会留一张
    「读不到详情」的卡片，而那一行已经没人选中了——现在两者一起清。
  - 判据：`listview.test.ts` 8 条（过期整份丢弃且不带可写内容、失败不携 commit、
    同项目刷新不清选中、换项目作废选中、换项目但同 id 时两个判断不互相冒充、
    未选中不报「没了」、空列表是正常提交、清除过滤也算换视图）+ `screen32.test.ts`
    1 条（空列表两种说法）。
  - 反证四条（都实跑，复原后转绿）：① 把 `stale` 并进 `failed` 分支（类型合法的错法）
    → `not ok 27` 红；② `selectionGone` 去掉 `selection !== null` → `not ok 32` 红
    （刷新会顺手清掉用户正看的东西）；③ `emptyDecisions` 忽略参数恒说一句 → `not ok 63` 红；
    ④ `projectChanged` 恒假 → `not ok 30/31/34` 三条红。
    另记一条**不算判据**的观察：第一次尝试把 `stale` 写成 `{write:"error", outcome:"stale"}`
    时编译就不过——`ListDecision` 的判别联合要求 `write:"error"` 必带 `outcome:"failed"`，
    所以「过期伪装成失败」得显式伪造 outcome 才写得出来。类型层多一道，但它不是用例，
    不能当覆盖率。
  - **跨平台验证顺带抓出一处事实错误（不在 6.x 范围，但不修则门禁红）**：
    `xtask cross --worktree` 判定「必须跨平台」（43 个改动文件里 `host_handshake.rs` 有 2 处
    条件编译、`Cargo.lock` 是构建配置），于是补跑 WSL Ubuntu 24.04 全量（target 放 WSL 本地，
    不用 `/mnt/e` 的 9p）。首轮 1 条失败：`host_lease::tests::unix_flock_allows_a_second_
    descriptor_in_the_same_process` 断言「同一进程第二个 fd 的 flock 会成功」，Linux 上实际是
    `EWOULDBLOCK`。用 12 行 C 程序取证（WSL ext4）：第一把成功、第二把
    `Resource temporarily unavailable`、`close` 第一把后第二把能拿到——**flock 按 open file
    description 互斥，不是 per-process**。断言押错了事实，模块文档（「避免 Unix flock
    对同一进程放行第二把锁」）跟着错。
    改法**不是**把断言反过来（那样在 NFS / Solaris 上又会红：那两类把 `flock` 模拟成
    per-process 记录锁，第二把真会成功），而是改测**上层承诺**：
    `unix_second_try_lock_in_the_same_process_is_already_running` 断言第二次 `try_lock`
    得到 `BOD_HOST_ALREADY_RUNNING`、且释放后能再锁——这条在任何挂载上都成立，
    也正好是登记表存在的真实理由（吃掉平台差异，不是补 `flock` 的漏）。
    实现零改动；同步改模块文档与两处注释，以及
    `platform_lock_path_tests_are_present_in_source` 里的源码签名片段（那条守卫防的是
    「删掉平台用例让 CI 变绿」，改名必须同步，否则它自己就红）。
  - **同一轮还暴露一处未定因的并发缺陷（未修，如实登记）**：Linux 上 `cargo test --workspace`
    （默认 24 线程）下 `archive_coordination::commit` 每次有 1–3 条随机失败（每次换用例），
    错误都是 `stage()` / `commit()` 里的 `try_lock` 返回 `Busy`。加诊断打印后看到失败路径
    **各不相同**（`/tmp/bod-archive-stage-<pid>-1` 与 `-6`），而 `TestWorkspace::with`
    用 `pid + AtomicU64` 生成路径，唯一性成立——所以不是「两条测试共用一把锁」这么简单。
    三条边界事实：① 只跑该模块（50 条，并发）**全过**；② `--test-threads=1` 全量 **全过**；
    ③ Windows 全量（并发）**全过**。于是「实现逻辑在两种平台上都对」有证据，
    而「并发 + Linux」这一组合下的测试隔离问题是独立的。该模块本 Change 一行未改。
    **不猜原因、不顺手改 3.x 的测试设施**：登记为独立缺陷，等有 `strace` 级证据再动。
    因此跨平台证据的口径是 `--test-threads=1` 的全量读数，报告里写明与默认口径的差别。
  - 出口报告已建：`docs/reports/s1-zero-agent-workbench.md`（在 `.gitignore` 的 `docs/` 内，
    与既有 p1/p2/p3 报告同一惯例）。第一节写覆盖矩阵与**未覆盖**三条，第二节留给 7.6。
    相关能力维持 **Unverified、0 Supported**。
  - 读数（实跑）：`npm test` **75 / 75**（66 → 75）· `npm run typecheck` 0 ·
    `npm run build` 0（107.89 kB / gzip 41.14）· CI 的 workbench job 就是这三条命令
    （`.github/workflows/ci.yml:149`，typecheck / test / build），未在本机跑 CI 本身。
    Rust 侧因修 `host_lease` 的那条断言而复跑：Windows `cargo test --workspace`
    **2269 / 0（66 套件）**；Linux（WSL，串行）**2270 / 0（66 套件）**；
    `cargo test -p xtask` 83；`verify --stage P0` 全 PASS（G-1e 仍 PASS）、`--self-test` PASS、
    G-50 PASS、openspec 26、migration 56/112、reach 五项 0、fmt/clippy 0。
  - 边界（未消灭）：① 真窗口 DOM 无断言，`load()` 的接线只靠类型检查与人工阅读；
    后续若要在本仓做 DOM 断言，先决定「装依赖换运行器」还是「真窗口自动化」，
    不得在 6.7 的结论上偷偷升级支持等级；② CSP 未真窗验证；③ 列表 200 截断未加
    `truncated`；④ 事件流 401 无 CORS；⑤ 3.1 无并发写保护。

## 7. 贯通与出口

- [x] 7.1 HTTP 夹具跑 V01：两客户共享制品，甲更正乙保持，桌面 API 与 CLI 经同一宿主结论一致。验证：外部副作用计数、构建版本、预期/实际写入报告。
  - 落地（两条用例，一条走产品入口，一条走真进程）：
    ① `v01_two_customers_share_one_artifact_and_withdrawal_leaves_customer_b_intact`
    （`crates/bod-app/src/delivery_api.rs`）——夹具里只有成员/发布操作人/管理权，
    业务数据全部由 HTTP 写出来：导入 → 挂两个目标 → 两条部署观察 → 逐目标判定 →
    两条草稿/发送/分发 → 回执 → 甲撤回更正。
    ② `cli_and_http_agree_on_the_same_tracking_conclusion`
    （`crates/bod/tests/delivery_read_e2e.rs`）——真子进程宿主 + 真 `bod` 二进制，
    比对 HTTP 响应体与 `bod tracking --json` 输出**整份 JSON 相等**，不是几个字段。
  - 外部副作用计数（实跑断言）：分发前目的地 **0 文件**（受理不是外调）；两次分发后
    **恰好 2 个文件**，文件名 `{intent}.txt`，正文逐字等于各自草稿；两条回执各
    `outbound_calls = 1`、`delivery_status = confirmed`、`replayed = false`；
    甲撤回后目的地仍是 **2 个**（更正不收回已写出的文件）。
  - 构建版本：`art-v01`（共享制品）在两个目标的观察里各记一次，视图 `evidence_revision`
    两侧同为**同一个来源修订 ID**（`dsr-…`，由导入登记；本轮之前是摘要 `sha256:v01`），
    交付物详情 `artifact.revision = art-v01`。
  - 预期/实际写入：`delivery_send_intents` **2**、`delivery_corrections` **1**、
    `affected_json = ["<target-a>"]`；两份草稿正文逐字不变；两条意图状态在更正前后不变。
  - 一处按实测改了措辞：原本写「甲更正后结论转待重评」，实测**更正不影响覆盖判定**
    （`delivery_coverage` 根本不读更正）。V01 的可见差异是「更正时间线 + 受影响目标」，
    所以断言改成「甲的结论也不变」——把一件没发生的事写成断言，比少写一条更糟。
  - 反证（实跑，均 rc=101，复原后转绿）：① `evidence_reference` 退回观察 ID →
    「共享制品：两个客户依据同一版来源」红；② 更正把跟踪项下所有目标都算作受影响 →
    「只影响甲」红（`affected_count = 2`）；③ CLI 读命令默认公司改成 `company-other` →
    e2e 在「CLI 读应成功」处红。
  - 边界：① **HTTP 导入曾不写来源修订**（已修，报告 §五）——`import_delivery_source` 现在
    在同一事务内追加一行：修订 ID 是 `(公司, 来源, 内容指纹)` 的派生值（`dsr-…`，**不是摘要**；
    观察端点改按「来源 + 摘要」回查）、版本留空（导入不知道版本）。V01 原先直写那行的夹具已删除，
    改由导入自己写；V01 的 `evidence_revision` 断言随之改成「等于导入登记的那条修订 ID」。
    ② 更正改的是答复历史，
    不改覆盖判定，所以 V01 无法用「结论翻转」当证据，只能靠时间线与受影响目标；
    ③ CLI 的**读**命令仍直接打开库（`--db`），只有写命令经宿主，所以 ②条 e2e 证明的是
    「同一份事实 → 同一份结论」，不是「读也走了 HTTP」。
- [x] 7.2 T04：受理点与 dispatch 点分别注入失效，目的地零文件。验证：两处失败码可区分。
  - 落地：把 `draft_only` / `send_draft_json` 从 `draft_then_send` 里拆出来，受理点用例与 dispatch 点用例
    走**同一个**发送函数——复制一份发送请求就成了第二条路径，测的就不是同一条链。
  - 受理点（`send_after_revoke_creates_no_intent_and_writes_no_dest_file`）：草稿已在、意图未建时撤
    `release_operators` → 403 `SEND_NOT_RELEASE_OPERATOR`；目的地零文件、`delivery_send_intents` **0 行**；
    恢复权限后用**同一个幂等键**重放 `replayed=false`（说明被拒那次没留下幂等记录），随后外调写出恰好一个文件。
  - 外调点（`http_dispatch_after_revoke_writes_no_dest_file`）：入队后撤权 → 403
    `FILE_UPLOAD_UNAUTHORIZED`，目的地零文件，意图仍 `prepared`。
  - 两处码不同的理由：受理点的拒绝由 `StageRequirement::Release` 给出，外调点的拒绝由已登记渠道的发布
    操作人名单给出。合成一个码，事后翻审计就分不清「根本没受理」和「受理了但没发出去」。
  - 读数：`cargo test -p bod-app --lib delivery_api::tests` **62 passed / 0 failed**；`--lib after_revoke`
    3 passed（含 workbench 那条同名旧用例）。全量 `cargo test --workspace` **2278 / 0（66 套件）**。
  - 反证（实跑，均 rc=101，复原后转绿）：① 去掉 `send_delivery_draft` 里的 Release 闸门 →
    「撤权后不得受理发送」处红（发送直接成功）；② 把 `SendError::NotReleaseOperator` 映射成
    `FILE_UPLOAD_UNAUTHORIZED` → `left: "FILE_UPLOAD_UNAUTHORIZED" / right: "SEND_NOT_RELEASE_OPERATOR"`。
- [x] 7.3 T05 / C03：更正追加；执行完成、测试通过、现场旧版分列，无「客户已使用」回执。验证：具名用例。
  - 落地：`c03_external_completion_test_pass_and_stale_field_stay_three_separate_cells`。同一条目标上三格
    同时成立——分发 `disp-c03`（art-v02）、验证 `passed`（按制品修订归属）、现场 `rolled-back` 到 `art-old`；
    覆盖结论 `pending-verification`。要点是「曾分发 + 曾验证」不等于「现场生效」。
  - 时序全走产品入口：导入 → 挂一个目标 → 部署观察（art-v02）→ 草稿/发送（已交通道）→ 回滚观察
    （art-old，不带 `artifact` 所以制品那格仍取 art-v02）→ 撤回更正 → 读详情。两行事实直写并写明理由：
    `verification_records`（CI 写验证记录不在切片 1 的 HTTP 入口内）、`delivery_dispatches`（受理分发要
    接受记录 + 通道策略 + 目的地授权三套夹具，那是 P10 自己的用例）。
  - 「无客户已使用」改成扫全树：递归收集所有对象键名，任一键含 `used` / `acceptance` 即红；另加序列化
    文本不含「客户已使用」「客户已用上」。只看第一层会漏掉嵌在目标里的那一格。
  - T05 更正：时间线 1 条，`withdraw` / `current`；`previous_text_revision` 等于**意图行**当前值（不是跟踪项
    今天的版本），`previous_evidence_revision = sha256:v02`。
  - 读数：`cargo test -p bod-app --lib c03_` **1 passed / 0 failed**；`delivery_api::tests` 62；
    `deliverable_detail` 5。
  - 反证（实跑，均 rc=101，复原后转绿）：① 投影把 `rolled-back` 并进 `observed` →
    `left: "observed" / right: "rolled-back"`；② 给 `TargetField` 加一个恒 `false` 的 `customer_used`
    → 「不得凭空输出验收/使用回执字段 `customer_used`」红（含该字段的整份 JSON 被打印出来）。
  - 边界（本次实测新增，**已收口**）：`links` 建出来的目标是 `acceptance=''` / `switch_state='unknown'` /
    `population_known=0`（`store/delivery.rs` 的插入语句写死），判定因此停在第 3 道闸门；实测补上
    acceptance 之后又停在「受影响人群未知」。**已修**：新增 `POST /api/v1/delivery-tracking/{id}/target-facts`
    （`record_target_facts`）核对这两项。走改写而不是追加观察，依据是 `016` 迁移的列注释
    「功能开关与人群是当前事实，不是观察」；两项都必填（缺一项 422，不静默清成默认值），
    目标必须已存在（404，不顺手建目标），同值核对推进 `updated_at_ms` 但 `changed=false` 且不记审计。
    读数（实跑）：`store::tests::target_facts` **4 / 0**、`openapi_contract` **11 / 0**、
    `verification/openapi.json` +166 行、`api.ts` +20/−1；动作码 `target-facts` 进 HTTP 面
    （`available_on(Http)`），**CLI 面未登记**——没有对应子命令就不进 `CLI_ENTRIES`，
    视图如实不列，而不是先宣布再做。
- [x] 7.4 `reach --check verification/reach-baseline.tsv`：本 Change 新增模块有生产调用者，且基线同一次提交里补齐。验证：`reach --check` 五项全 0、结论「基线与代码一致」。口径已改——旧口径只在「未录且不可达」时报警，新增的可达模块不录入也静默通过，于是基线漂到 `modules=102` 而实际 116 个模块仍一路绿。现在漏录、状态变了没更新、模块被删都算不同步，必须重写基线后才能继续当门禁（2026-11-30 基线升 v2：只存 `name` + `reach`，不再存行数）。
  - 落地：`reach --check verification/reach-baseline.tsv` **rc=0**，`118 模块（100 可达 / 7 仅测试 / 11 孤岛）`，
    五项全 0（新增不可达 0 / 未录 0 / 退化 0 / 状态待更新 0 / 消失 0），结论「基线与代码一致」。
    「新增不可达 0」即本 Change 新增模块都有生产调用者；11 个孤岛全部是既有模块（`staff_continuation`、
    `catalog_upgrade`、`history_continuity` 等），未因本 Change 新增任何一个。「未录 0 / 消失 0」说明基线
    与工作区实际模块集合逐一对应，新增模块已随同一次提交补进基线，没有漂移。
  - 读数再核对（7.3 新增 `delivery_target_facts` 之后）：基线原 117 行（99 可达）不含该模块，
    `--check` 因此报「未录 1」；补进基线后为 118 行（100 可达），仍是新增不可达 0 / 退化 0 / 消失 0，
    不是回归而是基线滞后——所以这次也把读数从 117/99 改成 118/100。
- [x] 7.5 支持矩阵补切片 1 行：相关能力 Unverified，0 Supported；写明写入经宿主、防双开在 1.2/1.3 通过后仍须独立评审才能升格。验证：报告与矩阵一致。
  - 落地：`docs/spec-notes/p0-support-matrix.md` 新增 §17（六行：写宿主唯一 / 僵死接管 / 交付写入经宿主 /
    空名单 fail-closed / 三屏只调宿主 API / 详情三态分列），全部 `Unverified`，状态词不用 §7 的 `Target`。
  - 写明两条：① 1.2/1.3 通过的是**锁与进程身份**，不是「桌面壳真的只经 HTTP 写」；
    ② 防双开同理，真窗口与打包后的样本才是升级门槛。两处都写了「升格要独立评审」。
  - 读数（实跑）：§17.1 计数 `Supported 0 / Unverified 6 / Planned 0`；`[G-1f]` 核出
    「矩阵 §17 0 Supported / 6 Unverified」且与报告同源。
- [x] 7.6 出口证据 `docs/reports/s1-zero-agent-workbench.md`：六条 proposal 出口逐条有命令与读数。验证：把结论改成 ready/Supported 的漂移检查会失败（在未满足时）。
  - 已在位：`[G-1f]`（`xtask/src/exit_guard.rs`）把结论钉在三层上——结论词只有 `met`/`unmet`；
    判 `met` 要求依赖任务在 `tasks.md` 已勾选；证据 token 必须在仓库里解析得开；矩阵 §17 不许有
    `Supported` 行且计数块与表格相等；报告必须写出矩阵当前读数（两份文件同源）。
  - 现状：六条出口**全部 `met`**（出口 5 在本轮补上「登记补证」入口后改判：真窗口里
    「导入 → 补证 → 草稿 → 提交」拿到 `accepted`）。`[G-1f]` 自核读数与报告一致；
    矩阵 §17 仍是 **0 Supported / 6 Unverified**——出口达标与能力被独立验证是两件事。
  - 反证（实跑，均 rc=1，复原后转绿）：① 结论改成 `ready` → 报「不在词表」；
    ② 出口 3 改成 `met`（7.1 未勾）→ 报「依赖任务 7.1 还没勾选」；
    ③ 矩阵某行改 `Supported` → 三条同时报（Supported 行 / 计数不符 / 报告读数不同源）；
    ④ 计数块 6→7 → 报「计数块与表格不符」；⑤ 删出口 5 整行 → 报「缺少出口 5」；
    ⑥ 证据名改成 `membership_alone_can_send` → 报「在仓库里找不到」。
- [x] 7.7 真窗口冒烟：开一个真 Tauri 窗口，由宿主侧驱动 DOM，覆盖三屏渲染与交办真写。验证：用例实跑通过；完整提交链被产品缺口挡住时如实标红并挂起。
  - 落地：`apps/desktop/shell/src/smoke.rs`（驱动；只有设了 `BOD_SMOKE_REPORT` 才装载）+
    `apps/desktop/shell/tests/window_smoke.rs`（用例与夹具）。为什么放在壳的独立 workspace：这条需要真 WebView2
    与交互式桌面会话，无显示环境会挂，**刻意不进 `cargo test --workspace`、也不做 CI 门禁**。
  - 夹具与 e2e 同法：`SqliteStore::open` 建库 → `bod serve --db … --bootstrap-admin` → `member add` /
    `operator add`（HTTP）→ `channel register --db`（宿主运行期仍可写，见报告第八节）→ 用产品写入口
    预置一条「跟踪项 + 目标」（导入 + 挂目标，不直写库）。
  - 驱动只做两件事：注入脚本（填输入框、点按钮、读 DOM）与判定超时。**结论在 Rust 侧**，页面不参与
    「算不算通过」；会话密钥也在 Rust 侧比对——交给页面去查等于为了查泄漏再泄漏一次。
  - 读数（实跑）：`real_window_renders_three_screens_and_imports_an_assignment` **1 passed / 0 failed（3.61s，8 步）**——
    连接就绪（附着外部宿主）、三入口、交办导入（宿主发回 `dt-25997d04…`，并建出 `acme`/`prod` 目标行）、
    待我决定列表加载完成、交付物 **1 行**且点开有「目标详情」、内联脚本被 CSP 拦住、DOM（3623 字节）里没有会话密钥。
  - 一处取证口径改过：宿主注入的脚本与页面**不在同一个 world**（注入侧 `eval` / `Function` 一律放行，
    注入侧写的全局变量页面也读不到）→ 判据改成「内联 `<script>` 能不能改到 DOM 属性」。第一版用 `eval`
    探针，得出的是「CSP 没生效」的错误结论，已更正。
  - 一轮后补（本轮落地）：报告第七节第一道缺口已修——`ImportSourceCommand` 增 `targets` 并进载荷指纹，
    `store::import_identity` 在确定落到哪条跟踪项后归一目标、逐行 `ensure_delivery_target`（验收条件写入），
    复用已有跟踪项且新增目标时推进版本；`DeliveryImportResponse` 增 `created_targets`（契约 +7 行、
    前端 DTO +1 行）；CLI `tracking import --target` 补齐，`mounted_host_idempotency_matches_cli` 才有意义。
    读数：`store::tests::import` **18 passed**（6 条新）、`cargo test --workspace` **2285 passed / 0 failed / 4 ignored**、
    `delivery_api::tests` **62 passed**、`delivery_read_e2e` **7 passed**、`openapi_contract` **11 passed**。
    V01 / C03 两条旧断言（「导入不指定目标」）按新口径重写而非放宽。
  - 第二轮补（本轮落地，第二道缺口已闭）：「交办」屏在导入与草稿之间加了第 2 张卡「登记补证」，
    走 `POST /api/v1/delivery-observations`、`kind = manual-evidence`、`source_kind = manual`。
    **不是**连接器部署观察：那条要来源修订行（报告 §五：导入带 `digest` 才有），补证不需要它。
    前端 `buildObservation` / `describeObservation` + 3 条新单测；宿主驱动加 `assign_observe` 一步。
    读数：`npm test` **78 passed**（75 → 78）、typecheck 0、build 0（110.61 kB）；
    真窗口 `window_smoke` **2 passed / 0 failed（3.90s）**，**两条都不带 `#[ignore]`**（view 8 步 / full 10 步）。
    full 档实测：`assign_import` → `assign_observe`（`obs-96695bcc…`，结论已按新证据重算）→
    `assign_draft`（`draft-427fa4c0…`）→ `assign_submit` **`accepted`**（意图 `send-cad1a50d…`，送达 unknown）。
  - full 用例的判据是 `outcome == "accepted"`，不是 `report.ok`：`rejected` 也会让报告 `ok=true`，
    不钉 outcome 就会把「界面如实报错」记成「做成了」。
  - 反证（实跑，均 rc=101，复原后转绿）：① `csp` 改回 `null` → 「CSP 没有挡住页面里的内联脚本」；
    ② 泄漏比对的针换成页面上必然存在的「bod 工作台」→「会话密钥出现在 DOM 里（DOM 长 3414 字节）」；
    ③ 跳过「登记补证」一步 → `完整提交链未通过："界面显示错误：DRAFT_NO_EVIDENCE"`——补证是链上必需的一环。
    另一条反证**没成立**，如实记：目标通道换成未登记值仍 `accepted`（送达 `unknown`）——受理只登记
    意图、不校验渠道存在，是既定语义。
  - 出口 5 因此改判 `met`（`[G-1f]` 自核读数同步为 6 met / 0 unmet）。边界不随之扩大：目标的人群与开关
    仍无写入入口，判定停在 `population-unknown`，P10 分发受理在切片 1 仍不可达；矩阵保持
    **0 Supported / 6 Unverified**（出口达标 ≠ 能力被独立验证）。
  - 边界：只在 Windows + WebView2 + 交互式会话可跑；覆盖到「渲染与接线」为止，不含 CSS 布局、像素与
    可访问性。宿主二进制取 `BOD_BIN` 或 `CARGO_TARGET_DIR`，
    都没有时回落到仓库根 `target/debug/bod.exe`——**那个文件可能是很久以前编的**，症状是「宿主 30 秒没写
    描述文件」，看着像夹具坏了；跑之前先 `cargo build -p bod` 或显式给 `BOD_BIN`。

## 后续（不在本 Change 勾选）

- 屏幕 3.5 与 H-T1、插件领任务。
- 移动可安装 App（PM-T1/PM-T4）。
- 场景包启用（K01–K03）。
- P3 归档、P2–P7 人工/真机缺口。
