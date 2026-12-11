## ADDED Requirements

### Requirement: 运行记录轮转

系统 SHALL 支持把本地运行记录保留最近 N 行，其余写入 `<path>.1`。已有 `.1` 时 MUST
拒绝覆盖；替换当前记录 MUST 使用临时文件后改名。轮转 MUST NOT 连宿主或写业务库。

#### Scenario: 超过保留行数
- **WHEN** 记录有 5 行且 `--keep 2`
- **THEN** 当前文件剩 2 行，`.1` 有前 3 行

#### Scenario: 归档已存在
- **WHEN** `.1` 已存在且再次轮转
- **THEN** 拒绝并保留两个文件原样
