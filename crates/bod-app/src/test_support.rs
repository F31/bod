//! 测试夹具的临时目录：**独占创建**，绝不复用已存在的目录。
//!
//! 为什么不能只写 `create_dir_all(temp/bod-<tag>-<pid>-<seq>)`：
//!
//! 1. `create_dir_all` 对已存在的目录静默成功，于是夹具会打开上一次运行留下的库 /
//!    仓库，第二次插入同一个业务主键就撞 `UNIQUE`。
//! 2. Windows 会回收 PID。昨天某个进程用过的 `bod-accept-12345-0`，今天被复用成
//!    同一个名字完全可能——2026-12-03 的全量跑就是这么挂掉 60 条的（`artifact_revisions`
//!    / `decisions` 主键冲突），单跑那些模块却全绿。
//!
//! 这里的做法：`create_dir` 独占成功才算拿到，撞名就换下一个序号。这样即使
//! `%TEMP%` 里堆满陈旧目录也不会串场——只是多试几次。
//!
//! 目录仍然不主动删除：Windows 上夹具结束时常有句柄未释放（sqlite -wal、git 索引），
//! 删不掉会变成噪声。留着无害，独占创建保证它们不会被复用。

use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};

static SEQUENCE: AtomicU64 = AtomicU64::new(0);

/// 新建一个空目录，返回它的路径。
pub(crate) fn fresh_dir(tag: &str) -> PathBuf {
    for _ in 0..1_000 {
        let seq = SEQUENCE.fetch_add(1, Ordering::Relaxed);
        let candidate =
            std::env::temp_dir().join(format!("bod-{tag}-{}-{seq}", std::process::id()));
        match std::fs::create_dir(&candidate) {
            Ok(()) => return candidate,
            Err(err) if err.kind() == std::io::ErrorKind::AlreadyExists => continue,
            Err(err) => panic!("无法创建夹具目录 {}：{err}", candidate.display()),
        }
    }
    panic!("连续 1000 次都没拿到新的夹具目录（tag={tag}）");
}

/// 新建一个夹具目录，并给出其中**必然不存在**的库路径。
pub(crate) fn fresh_db(tag: &str) -> PathBuf {
    fresh_dir(tag).join("fixture.sqlite")
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 同一个 tag 连续取两次必须是两个不同的、都为空的位置。
    #[test]
    fn fresh_paths_never_reuse_an_existing_one() {
        let first = fresh_dir("selftest");
        let second = fresh_dir("selftest");
        assert_ne!(first, second);
        assert_eq!(
            std::fs::read_dir(&first)
                .expect("刚创建的目录应可读")
                .count(),
            0,
            "新夹具目录必须是空的"
        );
        // 陈旧同名目录不该被复用：先手工占一个名字，再由 helper 拿下一个。
        let stale = fresh_dir("selftest-stale");
        assert!(stale.exists());
        let next = fresh_dir("selftest-stale");
        assert_ne!(stale, next, "撞名时必须换一个序号，而不是复用旧目录");
    }

    #[test]
    fn fresh_db_points_into_a_new_directory() {
        let db = fresh_db("selftest-db");
        assert!(!db.exists(), "库文件必须不存在，才会走完整迁移");
        assert!(db.parent().expect("有父目录").exists());
    }
}
