# 开发基线与工作区整理（2026-11-25）

工作区在本轮之前已有大量未提交修改、P8–P11 的新文件与归档迁移。未重置、清理或提交。提交准备应按以下边界核对，而非直接提交全部：

1. P8–P11 的实现、迁移、验证索引与对应归档目录和 specs 是相互依赖的业务基线；原 change 删除与 archive 新目录需一起审阅。
2. `reviews/v1.5.1-implementation-review.md` 与接续范围标记来自上一轮审视；`reviews/p3-p7-archive-review.md`、本文件及 `resume-scope-and-delivery` Change 来自本轮。
3. `project-engineering-file.md`、`tmp_update_audit.tsv`、`tmp_update_full.txt` 是既有未跟踪文件，内容和归属未判定，不能当作生成垃圾删除或随意提交。
4. 提交前以 `git status --short --untracked-files=all` 重取清单，检查跨切片依赖、实际 diff 与测试，不以默认状态的折叠目录数当文件数。

验证：修改本轮代码之前，`cargo test --workspace -j 2` 在允许本地 TCP 的环境通过。沙箱内同一测试因本地套接字被拒（Windows 10013）失败；第一次全量构建曾遇到链接器无法打开输出文件。新增代码后须单独验证，不把先前通过的结果当新修订的全量结果。P3/P7 历史评审证据及未验证项见 `p3-p7-archive-review.md`。
