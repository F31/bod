//! G-1g：CLI 不得另开可写业务库（ADR-0011）。
//!
//! 判据是机械的：`crates/bod/src/*.rs` 里出现 `SqliteStore::open(`（可写打开）
//! 就 FAIL。例外按「文件 + 次数 + 理由」登记：
//! - `smoke.rs` 用一次性库做本地冒烟，不是业务宿主库；
//! - 尚未迁移的写命令按文件登记；迁移后次数归零，守卫会要求删掉例外。
//!
//! 只读打开（`open_existing_readonly`）不算；注释与文档里的文字不算；
//! 第一个 `#[cfg(test)]` 之后的测试模块不算。

use std::path::Path;

const ALLOWED: &[(&str, usize, &str)] = &[("smoke.rs", 2, "本地冒烟用一次性库，不是业务宿主库")];

pub fn check(root: &Path) -> bool {
    let dir = root.join("crates/bod/src");
    let entries = match std::fs::read_dir(&dir) {
        Ok(entries) => entries,
        Err(err) => {
            println!("[G-1g] FAIL 读不到 CLI 源码目录 {}：{err}", dir.display());
            return false;
        }
    };
    let mut observed: Vec<(String, Vec<usize>)> = Vec::new();
    for entry in entries.flatten() {
        let path = entry.path();
        if path.extension().and_then(|ext| ext.to_str()) != Some("rs") {
            continue;
        }
        let name = path
            .file_name()
            .map(|name| name.to_string_lossy().to_string())
            .unwrap_or_default();
        match std::fs::read_to_string(&path) {
            Ok(text) => {
                let lines = writable_opens(&text);
                if !lines.is_empty() {
                    observed.push((name, lines));
                }
            }
            Err(err) => {
                println!("[G-1g] FAIL 读不到 {}：{err}", path.display());
                return false;
            }
        }
    }

    let mut ok = true;
    for (name, lines) in &observed {
        match ALLOWED.iter().find(|(file, _, _)| file == name) {
            None => {
                ok = false;
                println!(
                    "[G-1g] FAIL {name} 在未登记例外的情况下打开了可写业务库（行 {}）：\
                     CLI 只能经宿主 API 写（ADR-0011）",
                    join_lines(lines)
                );
            }
            Some((_, expected, reason)) if *expected != lines.len() => {
                ok = false;
                println!(
                    "[G-1g] FAIL {name} 可写打开次数变了：例外写 {expected}，实际 {}（行 {}）；\
                     理由「{reason}」已不准确",
                    lines.len(),
                    join_lines(lines)
                );
            }
            _ => {}
        }
    }
    for (file, _, _) in ALLOWED {
        let count = observed
            .iter()
            .find(|(name, _)| name == file)
            .map(|(_, lines)| lines.len())
            .unwrap_or(0);
        if count == 0 {
            ok = false;
            println!("[G-1g] FAIL 例外已无必要：{file} 已经没有可写打开，删掉 ALLOWED 里的这一条");
        }
    }
    if ok {
        println!(
            "[G-1g] PASS CLI 可写打开仅剩已登记例外（{} 个文件）",
            ALLOWED.len()
        );
    }
    ok
}

fn join_lines(lines: &[usize]) -> String {
    lines
        .iter()
        .map(usize::to_string)
        .collect::<Vec<_>>()
        .join(", ")
}

/// 一行里出现可写打开，且不是注释、不在测试模块里。
fn writable_opens(text: &str) -> Vec<usize> {
    let mut lines = Vec::new();
    for (index, line) in text.lines().enumerate() {
        let trimmed = line.trim_start();
        if trimmed.starts_with("//") {
            continue;
        }
        if line.contains("#[cfg(test)]") {
            break;
        }
        if line.contains("SqliteStore::open(") {
            lines.push(index + 1);
        }
    }
    lines
}

pub fn self_test() -> bool {
    let offending = "fn f() {\n    let s = SqliteStore::open(p, c);\n}\n";
    let read_only = "// SqliteStore::open(p, c)\nfn f() {\n    let s = SqliteStore::open_existing_readonly(p, c);\n}\n";
    let tests_only =
        "fn f() {}\n#[cfg(test)]\nmod tests {\n    fn t() { SqliteStore::open(p, c); }\n}\n";
    writable_opens(offending) == vec![2]
        && writable_opens(read_only).is_empty()
        && writable_opens(tests_only).is_empty()
}
