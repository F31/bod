## ADDED Requirements

### Requirement: 到期清理运行记录

到期清理 SHALL 支持把每次运行追加到本地 JSONL 记录，包含时间、计划摘要、是否执行、
删除/跳过计数与逐项结果。记录写失败 MUST NOT 把已完成的删除说成失败；MUST 在输出中
明确警告。运行记录 MUST NOT 替代业务台账与审计。

#### Scenario: dry-run 与 apply 各留一行
- **WHEN** 同一记录路径先跑 dry-run 再跑 apply
- **THEN** 文件有两行，摘要一致，第二行记录实际删除数

#### Scenario: 记录不可写
- **WHEN** 记录路径没有写权限
- **THEN** 删除结果仍按实际返回，同时输出记录失败警告
