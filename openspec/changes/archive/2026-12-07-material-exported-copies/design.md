## Decisions

### D1 登记不等于控制

副本离开本系统后无法按材料粒度删除。登记只回答范围与保留窗口；预览仍写「不在本系统控制内」。
保留期 0 表示未登记，不表示立刻消失。

### D2 追加式与幂等

同一 `(company, material, destination, customer, exported_at)` 只允许一行；重复提交返回原记录。
改写去向或时间会改变「当时导出了什么」，因此 UPDATE/DELETE 直接拒绝。
