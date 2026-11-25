# 任务

- [x] 1.1 接续公司级视图对一致的持久发送绑定展示项目与目标；缺失或不一致明确未归属，未知动作不丢弃。`store::tests::send::resume_identifies_only_consistently_bound_unknown_send_actions` 真实受理 + 目的地不匹配用例通过。
- [x] 1.2 接通项目级主体身份与当前授权复核；已绑定动作仅向有权项目内部成员返回，未归属动作保留在本机公司级接续视图。`project_resume_filters_unknown_actions_and_denies_other_scopes`、`project_resume_rejects_revoked_subject_even_with_membership` 与真实 TCP `project_resume_rechecks_membership_and_hides_unbound_unknown_actions` 验证跨项目、客户边界、未归属与运行中撤权。公司级 CLI 仍依赖本机部署边界，不是多主体接口。
- [x] 1.3 为适用的其他 outbox 写入路径建立可审计、不可歧义的持久归属；历史无法证明的记录保持未归属。
  - 预算准入路径接 `budget_outbox_scopes`，同事务绑定工作包、预留与不可变 Reserve 分录；清理路径接 `cleanup_outbox_scopes`，从同公司目标核实项目。真实数据库用例覆盖四类清理目标、重开、幂等、回滚、目标缺失和既有出站动作。通用 Effect Gate 不接收项目身份；其当前生产调用者为清理，其他无来源通用动作仍留未归属，不能推断全部 outbox 都有项目。
- [ ] 2.1 接入一个真实来源，验证身份五元组、幂等、权限与撤销。
  - 首个候选为本地 Git 提交：先实现可撤销的项目级连接登记，再在外部读取前及入库事务中复核权限；设计和失败场景见 `design.md`。现有 CLI 导入不判成员资格，不能直接宣称授权闭环。
- [ ] 2.2 接入一个真实文件发送或上传渠道；受理与外调前分别复核授权及证据，持久记录回执、失败和 unknown 对账，未知不得盲重发。
- [ ] 2.3 在同一链路验证目标独立、更正重试与宿主进程中断恢复，记录外部调用次数及真实证据，覆盖适用 C11–C13、T01–T06、LR-T1、MP-T6。
- [ ] 3.1 接通真实观察输入及执行者移交，验证代次 fencing、撤权与并发；另以独立 Change 完成离线核验及校准。
