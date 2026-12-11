## ADDED Requirements

### Requirement: 备份保留期登记

公司范围 `ManageScope` 主体 SHALL 能为已核验备份登记保留期。保留期 MUST 只写一次：
同值重放返回原记录，不同值 MUST 拒绝改期。备份自身 MUST NOT 被改写；没有保留期登记的
已核验备份 MUST 在材料预览与到期复核中保持未知。

#### Scenario: 登记与重放
- **WHEN** 公司管理者登记备份保留期后重复提交同一值
- **THEN** 第二次返回 `replayed=true`，备份保留期仍只有一行

#### Scenario: 改期
- **WHEN** 对同一备份提交不同的保留期
- **THEN** 返回 409，首次保留期保持原样

#### Scenario: 未登记
- **WHEN** 已核验备份没有保留期
- **THEN** 材料预览把备份副本标为无法控制，不写成已清理
