## ADDED Requirements

### Requirement: 证据内容语义独立于来源渠道

观察证据 SHALL 同时记录来源渠道与内容语义两个维度。内容语义取值限定为
`execution-report` / `test-result` / `customer-environment-observation` / `customer-signoff`；
未提供时 MUST 读为 `unclassified`，读侧 MUST NOT 从 `source_kind` 推断内容类别。
受限证据 MUST NOT 向无权主体投影内容语义。

#### Scenario: 连接器观察标注执行端报告

- **WHEN** 一条观察的 `source_kind=connector` 且 `content_kind=execution-report`
- **THEN** 证据投影同时给出渠道 `connector` 与内容 `execution-report`，二者互不替代

#### Scenario: 缺省内容语义不被推断

- **WHEN** 一条观察没有提供 `content_kind`
- **THEN** 读侧给出 `unclassified`，不因来源是连接器或人工就推断成四类中的某一类

#### Scenario: 受限证据不泄露内容语义

- **WHEN** 客户协作者读取一条受限证据
- **THEN** 渠道与时间按现有规则裁剪，内容语义同样不出现，不返回一个可反推的类别
