## Context

`repository_commands.rs` 目前用一个 `SqliteStore::open` 承载 17 个操作：仓库登记/撤销、合并队列、检查、绑定转换、计划写入。ADR-0011 要求业务写入只经 `bod serve`；G-1g 因此把该文件登记为最后一条写例外。本 Change 把 17 个操作全部搬到宿主，CLI 变成纯客户端；合并/队列/授权的业务逻辑不重写，只改变调用边界。

关键事实：`inspect` / `tree-check` / `host-check` 并不是纯读——它们会落不可变检查行（`merge_queue_git_inspections` 等），因此不能留本地只读打开；只有宿主可以写。

约束：`authorization::access_record` 仍是唯一授权入口；`RepositoryCommand` 的 actor 来自宿主会话/令牌；CLI 不打开可写库；G-1e 桥接白名单不放宽；不引入 Tokio/Axum。

## Goals / Non-Goals

**Goals:**
- repository 全族经宿主 API，CLI 不再持有可写业务库。
- 仓库观察由宿主采集，不接受客户端自报的 git 观察结果。
- 验证报告写入宿主拥有的 CAS，不从 `--db` 推导。
- 输出字段与拒绝码稳定，脚本可迁移。
- 删除 G-1g 的 `repository_commands.rs` 例外。

**Non-Goals:**
- 改变合并队列、绑定转换、授权或 Git 语义。
- 把检查改成纯只读；它们仍落不可变检查行，只是改由宿主执行。
- 增加前端入口、远程调用、移动端或插件。
- 新增默认依赖、Tokio/Axum 或第二个业务库。

## Decisions

### 1. 全部 17 个操作走宿主

写/检查清单：`register`、`revoke`、`enqueue`、`claim`、`inspect`、`tree-check`、`host-check`、`record-verification`、`record-acceptance`、`redeem`、`update-ref`、`accept`、`consume`、`rebuild`、`retire-unbound`、`record-plan`、`enqueue-plan`。

`inspect`/`tree-check`/`host-check` 也写检查行，所以没有“只读留 CLI”这一档。CLI 对所有操作都发宿主请求；仓库观察和 CAS 也由宿主处理。

**替代**：只迁 14 个写操作、3 个检查留 CLI（会保留 G-1g 例外，且 CLI 仍开可写库）；全部留 CLI（违反 ADR-0011）。都不选。

### 2. 单条命令端点，按 operation 分派

`POST /api/v1/repository-commands` 接收一个 `RepositoryCommandRequest`：`operation` + 公共字段（`project_id`、`repository_id`）+ 操作相关可选字段（`path`、`request_id`、`expected_version`、`merge_commit`、`checks`、`plan` 等）。宿主按 operation 校验必填字段并执行。

理由：与现有 `POST /api/v1/file-channels` 同形（一个端点两个 operation）；避免 17 条路由与 17 个请求 schema，也避免 `oneOf` 联合（`workbench-dto` 明确不支持多类型联合）。拒绝码仍按 operation 稳定，只是共用一个传输入口。

**替代**：每个状态转换一条路由（路由表与契约膨胀，且多数操作只有 CLI 客户端）；单条自由 JSON（无法生成 schema、拒绝码不稳定）。不选。

### 3. 宿主采集仓库观察

CLI 只传 `path`；宿主在写事务前调用 `RepositoryObservation::capture(path)`。观察失败返回稳定码，不落任何行。宿主仍用 `RepositoryCommand` 的 `scope/repository_id/actor/correlation_id/at` 交给既有 store 方法；业务判定不变。

**理由**：CLI 是客户端，不应把「仓库 HEAD/remote」自报给宿主；宿主采集让观察与写入在同一信任边界。**代价**：宿主必须能访问该路径；路径不存在或不是 git 仓库时拒绝。

### 4. CAS 根由宿主提供

`record-verification` 需要写验证报告。当前 CLI 从 `--db` 父目录拼 `cas`；迁移后宿主用自己的数据目录/CAS 根。`HostServer` 增加 `cas_root: Option<PathBuf>`（由 `serve` 从业务库父目录装配），handler 把它传给写端口。CLI 不接触 CAS；CAS 打不开时返回 503 稳定码，不写半截报告。

**替代**：让 CLI 传 CAS 路径（客户端可指向任意目录，破坏宿主拥有的证据存储）。不选。

### 5. CLI 参数与输出

- 所有 repository 命令新增 `--descriptor`；拒绝 `--db`、`--company`、`--as`（沿用 channel/tier/coordination 的 `refuse_write_flag` 口径）。
- 保留 `--project`、`--repository-id`、`--path`、`--request`、`--version`、`--merge`、`--checks`、`--timeout-ms`、`--correlation` 等业务参数；`--path` 只交给宿主采集。
- CLI 把参数解析成同一个请求对象，POST 到宿主；200 响应是 `{ "output": "<原文本或 JSON>" }`，CLI 原样打印。
- `--json` 时 `output` 是 JSON；文本模式是摘要。拒绝时宿主返回 `{ "error": "<稳定码>", "message": "..." }`，CLI 打印稳定码，不重新判定业务。

**替代**：保留 `--db` 作为「只用来找描述文件」（会诱导用户以为仍在直连；且 `--db` 语义与宿主库不一致）。不选。

### 6. 错误、幂等与并发

- 所有转换带 `expected_version`；冲突由宿主返回稳定 409，CLI 不重试合并。
- `correlation_id` 仍由调用方传入或宿主生成；同一命令重放由既有 store 幂等处理，不新增第二套去重。
- 检查行、验证记录、接受与 ref 更新分别给稳定码；不把 401/403 混成一个。
- 错误只把既有 `BOD_MERGE_*` / `BOD_REPOSITORY_*` 串回传；不新增自由文本判据。

### 7. 迁移与回滚

1. 加宿主模块、请求类型、单条路由与写端口方法；host 执行逻辑从 CLI 的现有 `run` 后段迁移，结果函数随迁。
2. CLI 改为参数解析 + 宿主请求；删除本地 store/observation/CAS 代码。
3. 删除 G-1g 例外，`repository_commands.rs` 不再出现 `SqliteStore::open`。
4. 回滚：恢复 CLI 直写并恢复 G-1g 例外；已由宿主写入的行保留，不回滚数据。路由可保留为未使用，但必须从路由表移除或标 `planned` 才能声称回滚完成。

## Risks / Trade-offs

- [宿主路径访问权限] → 宿主与 CLI 同机；路径不存在/不是 git 仓库时稳定拒绝，不落行。
- [CLI 脚本破坏性变更] → `--db/--company/--as` 移除是 **BREAKING**；在发布说明与 `--help` 中给出 `--descriptor` 迁移示例。
- [CAS 根装配遗漏] → 启动时校验 CAS 可打开；缺配置时 `record-verification` 返回 503，不写报告。
- [单端点请求体字段过多] → 宿主按 operation 校验必填与取值；拒绝未知 operation 与多余组合，不把校验留在 CLI。
- [回滚后旧客户端] → 先停写宿主并恢复 CLI 参数；旧令牌/凭据与 ADR-0014 同口径处理。
- [检查命令执行面] → `host-check` 仍在宿主执行 argv；沿用现有 1 MiB/1..8 条/1..16 argv 与超时上限。

## Open Questions

- `host-check` 是否还需要在 CLI 提供“预览但不落检查行”的模式；当前没有需求，保持“预览”也落检查行，与旧行为一致。
- 是否把 `repository-commands` 的 200 响应拆成带类型的结果对象；当前用 `{output}` 保留旧文本/JSON，后续有前端需求再拆。