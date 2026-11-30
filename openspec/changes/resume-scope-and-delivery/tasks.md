# 任务

- [x] 1.1 接续公司级视图对一致的持久发送绑定展示项目与目标；缺失或不一致明确未归属，未知动作不丢弃。`store::tests::send::resume_identifies_only_consistently_bound_unknown_send_actions` 真实受理 + 目的地不匹配用例通过。
- [x] 1.2 接通项目级主体身份与当前授权复核；已绑定动作仅向有权项目内部成员返回，未归属动作保留在本机公司级接续视图。`project_resume_filters_unknown_actions_and_denies_other_scopes`、`project_resume_rejects_revoked_subject_even_with_membership` 与真实 TCP `project_resume_rechecks_membership_and_hides_unbound_unknown_actions` 验证跨项目、客户边界、未归属与运行中撤权。公司级 CLI 仍依赖本机部署边界，不是多主体接口。
- [x] 1.3 为适用的其他 outbox 写入路径建立可审计、不可歧义的持久归属；历史无法证明的记录保持未归属。
  - 预算准入路径接 `budget_outbox_scopes`，同事务绑定工作包、预留与不可变 Reserve 分录；清理路径接 `cleanup_outbox_scopes`，从同公司目标核实项目。真实数据库用例覆盖四类清理目标、重开、幂等、回滚、目标缺失和既有出站动作。通用 Effect Gate 不接收项目身份；其当前生产调用者为清理，其他无来源通用动作仍留未归属，不能推断全部 outbox 都有项目。
- [x] 2.1 接入一个真实来源，验证身份五元组、幂等、权限与撤销。
  - 入口：`bod tracking import-git`。连接实例复用 `repository_registrations`。Git 在写事务外只读；入库前与入库事务内复核成员资格、撤销与目录身份。对象格式记在修订 `version`，内容摘要是 Git 对象编码的 SHA-256，不等于对象 ID。
  - 用例：`git_commit_source` 10 项（含重复导入、引用前进、跨仓库隔离、缺失对象、撤权、读取后撤权、非成员、非提交、零外发）；CLI 3 项（真实提交、拒绝 `--commit`、非成员）。现有 `tracking import` 仍不判成员资格，不是本连接器入口。
- [x] 2.2 接入一个真实文件发送或上传渠道；受理与外调前分别复核授权及证据，持久记录回执、失败和 unknown 对账，未知不得盲重发。
  - 渠道登记：`bod channel register/revoke`，表 `file_upload_channels`（迁移 044）。路径是定位，身份是目录句柄。
  - 外调：`bod tracking upload`。受理仍是 `send`；外调前复核 Release、证据与目录身份。正文写入 `{intent}.txt`，回执记内容 SHA-256。未知（`reconciling` / outbox unknown）拒绝重发。
  - 用例：`store::tests::file_upload` 7 项（回执、重放不二写、unknown 不重发、撤权、非发布操作人、目的地冲突、证据变化）；`file_upload_channel` 4 项写盘；CLI 3 项。
- [x] 2.3 在同一链路验证目标独立、更正重试与宿主进程中断恢复，记录外部调用次数及真实证据，覆盖适用 C11–C13、T01–T06、LR-T1、MP-T6。
  - 目标独立：两目标两渠道，单侧回滚只阻断该目标（C11/C12/T01/T03）。
  - 更正重试：failed 清除冲突后重试 `outbound_calls=2`；supersede 新意图新文件、原回执不动（T05）。T04 仍是 send 受理 + upload 外调前 recheck。
  - 中断恢复：写出后无回执，关开同一 SQLite 按 AlreadyPresent 补记，不改文件（LR-T1）。CLI 一条真进程。
  - 适用而不重跑：C13/T06 仍属 P8 覆盖结论与起草验收。MP-T6 文本渠道对应未知不重发/缺权零外效/入队后撤权/更正新标识；部署「环境生效」仍不可达（无部署观测）。

- [ ] 3.1 接通真实观察输入及执行者移交，验证代次 fencing、撤权与并发；另以独立 Change 完成离线核验及校准。
