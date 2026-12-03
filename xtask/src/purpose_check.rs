//! 用途清单校验与随版本报告的生成（V1.6.1 切片 1 / PRIV-T1 的出口件之一）。
//!
//! 三条规则：
//!
//! 1. **清单成立才通过**：九列缺一、六归属缺一、产品统计默认不为关闭，都退 1。
//!    这里不做「尽力渲染」——渲染成功不代表清单成立，报告长得完整最容易骗过人。
//! 2. **输出确定**：版本、目标平台、清单正文与边界说明全部来自编译期常量或
//!    代码里的清单，不写生成时间。时间戳会让 `--check` 每跑必红，最后被当成噪音跳过。
//! 3. **声明不冒充证据**：边界段逐条写明哪些读数没取得。把「清单里写了关闭」
//!    说成「观测到零发送」，是这个任务最贵的一种错。
//!
//! 报告位置：`verification/reports/privacy-purposes-<version>.md`。

use std::fmt::Write as _;
use std::fs;
use std::path::{Path, PathBuf};

/// 报告目录（相对仓库根）。
pub const REPORT_DIR: &str = "verification/reports";

/// 报告文件名前缀；版本由 workspace 统一版本决定。
pub const REPORT_PREFIX: &str = "privacy-purposes-";

/// `xtask purpose-check [--check]`。
pub fn run(root: &Path, args: &[String]) -> bool {
    match args {
        [] => write_report(root),
        [flag] if flag == "--check" => check(root),
        _ => {
            println!("用法：cargo xtask purpose-check [--check]");
            false
        }
    }
}

/// 报告路径：`verification/reports/privacy-purposes-<version>-<os>-<arch>.md`。
///
/// 文件名带平台，是因为报告里有一段是**本次构建的环境**（OS / 架构）。两个平台
/// 共用一个文件名会互相覆盖，`--check` 也会在非生成平台上必然失败——那会把门禁
/// 变成「只有某台机器说得算」，最后被人跳过。
pub fn report_path(root: &Path) -> PathBuf {
    root.join(REPORT_DIR).join(format!(
        "{REPORT_PREFIX}{}-{}-{}.md",
        env!("CARGO_PKG_VERSION"),
        std::env::consts::OS,
        std::env::consts::ARCH
    ))
}

fn write_report(root: &Path) -> bool {
    if let Err(errors) = bod_app::purpose_manifest::validate() {
        // 逐条打印而不用 `{:?}`：这份清单的用途之一就是让审阅者看懂哪里缺了。
        println!("[purpose-check] FAIL 清单不成立（{} 条）", errors.len());
        for error in errors {
            println!("  - {error}");
        }
        return false;
    }

    let path = report_path(root);
    if let Some(parent) = path.parent()
        && let Err(err) = fs::create_dir_all(parent)
    {
        println!("[purpose-check] FAIL 创建目录 {}：{err}", parent.display());
        return false;
    }

    let text = render();
    match fs::write(&path, &text) {
        Ok(()) => {
            println!(
                "[purpose-check] PASS 已生成 {}（{} 行 / {} 个归属）",
                path.strip_prefix(root).unwrap_or(&path).display(),
                bod_app::purpose_manifest::PURPOSES.len(),
                bod_app::purpose_manifest::Component::all().len()
            );
            println!(
                "[purpose-check] 注意：本报告是声明，不是发布包级外联观测；\
                 PRIV-T1 仍须以包级读数交叉核对"
            );
            true
        }
        Err(err) => {
            println!("[purpose-check] FAIL 写入 {}：{err}", path.display());
            false
        }
    }
}

fn check(root: &Path) -> bool {
    if let Err(errors) = bod_app::purpose_manifest::validate() {
        println!("[purpose-check] FAIL 清单不成立（{} 条）", errors.len());
        for error in errors {
            println!("  - {error}");
        }
        return false;
    }

    let path = report_path(root);
    let disk = match fs::read_to_string(&path) {
        Ok(text) => text,
        Err(err) => {
            println!(
                "[purpose-check] FAIL 读不到 {}：{err}（先跑 `cargo xtask purpose-check` 生成）",
                path.display()
            );
            return false;
        }
    };

    match compare(&disk, &render()) {
        Ok(()) => {
            println!(
                "[purpose-check] PASS 报告与清单一致（{}）",
                path.strip_prefix(root).unwrap_or(&path).display()
            );
            true
        }
        Err(reason) => {
            println!(
                "[purpose-check] FAIL 报告与清单不一致：{}（{}）",
                reason,
                path.strip_prefix(root).unwrap_or(&path).display()
            );
            false
        }
    }
}

/// 漂移比对抽成纯函数：报告是生成物，磁盘上那份必须逐字等于「现在重新生成」的结果。
fn compare(disk: &str, expected: &str) -> Result<(), String> {
    if disk == expected {
        return Ok(());
    }
    // 只报第一处差异，避免整份表格刷屏；调用方关心的是「不一致」这件事。
    let disk_lines: Vec<&str> = disk.lines().collect();
    let expected_lines: Vec<&str> = expected.lines().collect();
    for (index, expected_line) in expected_lines.iter().enumerate() {
        match disk_lines.get(index) {
            Some(disk_line) if disk_line == expected_line => {}
            Some(disk_line) => {
                return Err(format!(
                    "第 {} 行应为 {expected_line:?}，实际 {disk_line:?}",
                    index + 1
                ));
            }
            None => return Err(format!("第 {} 行缺失（报告被截断）", index + 1)),
        }
    }
    Err(format!(
        "报告多出 {} 行（应为 {} 行，实际 {} 行）",
        disk_lines.len() - expected_lines.len(),
        expected_lines.len(),
        disk_lines.len()
    ))
}

/// 渲染报告正文。全部输入都是确定性的：版本、平台来自编译期，清单来自常量。
fn render() -> String {
    let manifest = bod_app::purpose_manifest::render_markdown();
    // `render_markdown` 的首行是它自己的 H1；嵌进报告时降一级，保证整份只有一个 H1。
    let manifest = manifest.replacen("# 用途清单（随版本发布）", "## 清单明细", 1);

    let mut out = String::new();
    let _ = writeln!(out, "# 数据用途清单（随版本发布）");
    let _ = writeln!(out);
    let _ = writeln!(
        out,
        "> 本文件由 `cargo xtask purpose-check` 生成，生成物请勿手改；\
         改清单请改 `crates/bod-app/src/purpose_manifest.rs` 再重跑。"
    );
    let _ = writeln!(out);

    let _ = writeln!(out, "## 构建摘要");
    let _ = writeln!(out);
    let _ = writeln!(
        out,
        "- 版本：{}（workspace 统一版本）",
        env!("CARGO_PKG_VERSION")
    );
    let _ = writeln!(
        out,
        "- 目标平台：{} / {}（本次构建的编译期常量；文件名已含平台，其他平台请各自重跑生成自己那份）",
        std::env::consts::OS,
        std::env::consts::ARCH
    );
    let _ = writeln!(
        out,
        "- 清单来源：`crates/bod-app/src/purpose_manifest.rs` 的 `PURPOSES` 常量"
    );
    let _ = writeln!(
        out,
        "- 覆盖：{} 行 / {} 个归属（宿主、桌面壳、Web 资源、更新器、诊断 SDK、子进程）",
        bod_app::purpose_manifest::PURPOSES.len(),
        bod_app::purpose_manifest::Component::all().len()
    );
    let _ = writeln!(
        out,
        "- 校验结论：通过（九列完整、六归属齐全、产品统计默认关闭且不含身份字段）"
    );
    let _ = writeln!(out);

    out.push_str(&manifest);
    let _ = writeln!(out);

    let _ = writeln!(out, "## 观测边界");
    let _ = writeln!(out);
    let _ = writeln!(
        out,
        "- 本清单由代码内常量生成，不依赖运行期抓包；清单与发行包实际外联是否一致，\
         是另一件事，本文件不回答。"
    );
    let _ = writeln!(
        out,
        "- **未取得发布包级外联目的地观测**：「零发送」当前只由「发行包无外联统计代码」\
         这一代码事实支持，不是包级读数。"
    );
    let _ = writeln!(
        out,
        "- 更新器标注为未启用；其「无外联」同样只由依赖清单与代码路径支持，未抓包。"
    );
    let _ = writeln!(
        out,
        "- WebView 内核、系统组件的第三方外联不在本观测范围内，产品界面已单独标注。"
    );
    let _ = writeln!(out);

    let _ = writeln!(out, "## 未知项");
    let _ = writeln!(out);
    let _ = writeln!(out, "| 项 | 现状 | 对出口的影响 |");
    let _ = writeln!(out, "|---|---|---|");
    let _ = writeln!(
        out,
        "| 发布包级外联抓包 | 未做 | PRIV-T1 不能凭本清单结案 |"
    );
    let _ = writeln!(
        out,
        "| 桌面壳打包后行为（macOS / Linux） | 未测 | 「桌面壳」行的路径与文件声明只有本机读数 |"
    );
    let _ = writeln!(
        out,
        "| 产品统计真实发送路径 | 未实现 | 「关闭时零发送」目前是库层计数，不是包级观测 |"
    );

    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn report_declares_that_it_is_not_evidence() {
        let text = render();
        assert!(text.contains("不是观测证据"));
        assert!(text.contains("未取得发布包级外联目的地观测"));
    }

    #[test]
    fn report_has_exactly_one_h1() {
        let text = render();
        let h1 = text.lines().filter(|line| line.starts_with("# ")).count();
        assert_eq!(h1, 1, "报告只应有一个一级标题，实际 {h1}");
        assert!(text.starts_with("# 数据用途清单（随版本发布）\n"));
    }

    #[test]
    fn report_lists_every_row_destination() {
        let text = render();
        for row in bod_app::purpose_manifest::PURPOSES {
            assert!(
                text.contains(row.destination),
                "报告缺少目的地 {:?}",
                row.destination
            );
        }
    }

    #[test]
    fn render_is_deterministic() {
        // 报告里没有时间戳：两次渲染必须逐字相等，否则 `--check` 每跑必红。
        assert_eq!(render(), render());
    }

    #[test]
    fn report_path_carries_version_and_platform() {
        let name = report_path(Path::new("repo"))
            .file_name()
            .unwrap()
            .to_string_lossy()
            .to_string();
        assert!(
            name.starts_with(&format!("privacy-purposes-{}-", env!("CARGO_PKG_VERSION"))),
            "文件名应带版本：{name}"
        );
        assert!(name.contains(std::env::consts::OS), "文件名应带 OS：{name}");
        assert!(
            name.contains(std::env::consts::ARCH),
            "文件名应带架构：{name}"
        );
    }

    #[test]
    fn compare_accepts_identical_text() {
        assert!(compare("a\nb\n", "a\nb\n").is_ok());
    }

    #[test]
    fn compare_names_the_first_differing_line() {
        let err = compare("a\nX\n", "a\nb\n").unwrap_err();
        assert!(err.contains("第 2 行"), "{err}");
    }

    #[test]
    fn compare_detects_a_truncated_report() {
        let err = compare("a\n", "a\nb\n").unwrap_err();
        assert!(err.contains("缺失"), "{err}");
    }
}
