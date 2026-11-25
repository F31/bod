# Spec Delta: recoverable-delivery

## Purpose

定义长程任务中断后如何从持久记录接续，以及已生效错误部署如何以独立授权纠正。
不替代 P8 的答复更正，不替代 P9 的改组提交。

## ADDED Requirements

### Requirement: 接续视图从持久记录装配且不写库

声明长程接续时，宿主 SHALL 从已落库的工作包、组织代次、开放缺口与外部动作状态装配接续视图。
装配 MUST NOT 写入权威状态、MUST NOT 派发、MUST NOT 把结果未知折成已确认。
缺项目时 MUST 返回空快照而不是猜测包列表。

> **绑定** 规范 v1.5.1 §一之三 LR01 / LR-T1；架构 §7。证据：`resume_inspect`、`bod coordination resume`。

#### Scenario: 空项目仍可接续
- **WHEN** 指定的公司与项目在库中没有工作包
- **THEN** 视图给出初始代次 1、空包列表、空缺口、空未知动作，且库行数不变

#### Scenario: 结果未知单独列出
- **WHEN** 该公司存在 `unknown` 的 outbox 行
- **THEN** 视图列出这些行的稳定标识与目的地，MUST NOT 把它们标为已确认或已失败

### Requirement: 接续按当前代次与责任重读

接续视图 SHALL 报告项目当前组织代次、每个工作包的包侧代次、业务修订指针与当前责任人。
旧代次的运行记录可出现在历史字段，MUST NOT 被标成当前责任。

> **绑定** 规范 v1.5.1 LR01；架构 §7「运行绑定更新时旧运行回报只作限域历史」。证据：`resume_inspect`。

#### Scenario: 未改组的项目代次为 1
- **WHEN** `organization_generations` 没有该项目的行
- **THEN** 当前代次报告为 1，MUST NOT 伪造一代改组记录

### Requirement: 部署纠正是独立授权的新动作

对已生效的错误部署，宿主 SHALL 保留原动作与现场观察，需要回滚或重部署时建立关联原动作的新纠正意图。
该意图 MUST 通过独立授权与 T04 双点核验。请求回执 MUST NOT 充当环境生效证据。

> **绑定** 规范 v1.5.1 T05、MP-T6；架构 §14。证据待 2.x。

#### Scenario: 未授权的纠正外部效果为零
- **WHEN** 操作者没有纠正所需授权
- **THEN** 不产生可外调意图，原部署行保持不变

#### Scenario: 原结果未知时先对账
- **WHEN** 原部署动作仍为结果未知
- **THEN** 纠正被拒绝并提示对账，MUST NOT 另起一次盲重发
