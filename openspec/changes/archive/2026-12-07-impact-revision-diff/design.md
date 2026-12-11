## Decisions

### D1 只比较标识

`work_package_revisions` 只有 spec/acceptance 修订标识，没有内容快照。把它包装成
「内容差异」会误导人；DTO 写明 `note`，界面也原样显示。

### D2 缺失不猜

当前或对比修订不存在时，`revision_diff` 仍返回结构，但字段为空并给出原因；
不拿空串或当前值冒充旧值。
