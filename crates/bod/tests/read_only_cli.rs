//! 只读子命令的库契约（切片 1 / 5.2）。
//!
//! 这一族的共同承诺只有两句：**读一个已存在的库，什么都不写**。两句都要能被
//! 失败，否则「只读」就只是 help 里的一个形容词：
//!
//! 1. **缺库当场失败，不建库。** 用 0 退出等于告诉调用方「查过了，没有」，
//!    而路径写错是这族命令最常见的输入错误——那会把「你参数错了」伪装成「数据是空的」。
//! 2. **不跑迁移。** `SqliteStore::open` 每次打开都会把全部迁移执行一遍，
//!    于是一次读取会悄悄把旧库升到新 schema。只读挂载下这一步必须失败而不是发生。
//!
//! 第三条断言把 help 与行为钉在一起：help 里说「只读」的命令，正好是这里验过的那七条。
//! 少了这条，新加一条读命令时可以不写「只读」，或者反过来给写命令挂上「只读」二字，
//! 两种漂移都不会有人发现。
//!
//! 为什么跑真二进制：参数解析顺序也是契约的一部分——`--db` 缺失、必填项缺失、
//! 缺库，三者要在正确的阶段报各自的错；用库 API 直接调会把这一层整个跳过。

use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::atomic::{AtomicUsize, Ordering};

static COUNTER: AtomicUsize = AtomicUsize::new(0);

fn db_path() -> PathBuf {
    let n = COUNTER.fetch_add(1, Ordering::Relaxed);
    std::env::temp_dir().join(format!(
        "bod-readonly-cli-{}-{n}.sqlite",
        std::process::id()
    ))
}

fn run(args: &[&str]) -> (i32, String, String) {
    let output = Command::new(env!("CARGO_BIN_EXE_bod"))
        .args(args)
        .output()
        .expect("应能启动 bod 二进制");
    (
        output.status.code().unwrap_or(-1),
        String::from_utf8_lossy(&output.stdout).to_string(),
        String::from_utf8_lossy(&output.stderr).to_string(),
    )
}

/// 只读命令族：`(help 里的命令路径, 除 `--db` 之外必须补齐的参数)`。
///
/// 后半列不是装饰：必填项缺失时命令在**解析阶段**就退出，根本走不到开库那一步，
/// 于是「缺库不建库」这条会被测成「缺参数不建库」——看着绿，其实没验到。
const READ_ONLY: &[(&str, &[&str])] = &[
    ("observe", &[]),
    ("tracking", &[]),
    ("tracking evidence", &["--id", "dt-1", "--target", "t-1"]),
    ("tracking versions", &["--id", "dt-1", "--target", "t-1"]),
    ("sources", &[]),
    ("coordination gaps", &["--package", "wp-1"]),
    ("coordination resume", &["--project", "project-1"]),
];

/// 把 USAGE 切成「命令路径 → 该命令所有条目的文本」。
///
/// 同一个命令会有多条用法（`observe` 三条、`serve` 七条），所以按命令路径聚合，
/// 不能用「找到第一条就算」。命令路径 = 首行里第一个以 `-` 开头的词之前的部分，
/// 这样 `bod tracking --db` 与 `bod tracking evidence --db` 不会互相吞并。
fn help_by_command(help: &str) -> std::collections::BTreeMap<String, String> {
    let mut map: std::collections::BTreeMap<String, String> = std::collections::BTreeMap::new();
    let mut current: Option<String> = None;
    for line in help.lines() {
        if let Some(rest) = line.strip_prefix("  bod ") {
            let key: Vec<&str> = rest
                .split_whitespace()
                .take_while(|token| !token.starts_with('-'))
                .collect();
            let key = key.join(" ");
            current = Some(key.clone());
            map.entry(key).or_default().push_str(&format!("{line}\n"));
        } else if let Some(key) = current.as_ref() {
            // 续行属于上一条；段与段之间的空行不是任何命令的一部分。
            if !line.trim().is_empty() {
                map.entry(key.clone())
                    .or_default()
                    .push_str(&format!("{line}\n"));
            }
        }
    }
    map
}

/// 缺库：非 0 退出、stdout 空、报错带路径、文件没被创建。
#[test]
fn read_only_commands_refuse_a_missing_db_and_do_not_create_it() {
    for (command, extra) in READ_ONLY {
        let path = db_path();
        assert!(!path.exists(), "{command}: 前置应为不存在的路径");
        let db = path.to_string_lossy().to_string();
        let mut args: Vec<&str> = command.split(' ').collect();
        args.extend(["--db", db.as_str()]);
        args.extend(extra.iter().copied());

        let (code, stdout, stderr) = run(&args);
        assert_ne!(code, 0, "{command} 缺库必须失败，实际 stdout：{stdout}");
        assert!(
            stdout.is_empty(),
            "{command} 失败不该往 stdout 写半份结果：{stdout}"
        );
        assert!(
            stderr.contains("不存在"),
            "{command} 的报错要说清「文件不存在」，而不是笼统的读取失败：{stderr}"
        );
        assert!(
            stderr.contains(&db),
            "{command} 的报错要带路径，否则不知道该改哪个参数：{stderr}"
        );
        assert!(!path.exists(), "{command} 不得创建库");
    }
}

/// 库存在但从未初始化（0 字节文件）：失败，且**一个字都不写进去**。
///
/// 「没建库」其实有两条路径都能过：真只读，或者「先建库、迁移、再发现查不到东西」。
/// 后者在缺库用例里看不出来——文件确实被创建了，只是断言「不存在」把它一起挡了。
/// 这里换成一个已存在的 0 字节文件：迁移一旦跑过，它立刻变成几十 KB 的正常库，
/// 所以「文件仍是 0 字节」是「没跑迁移」的硬证据，不是推断。
#[test]
fn read_only_commands_do_not_migrate_a_database_that_was_never_initialised() {
    for (command, extra) in READ_ONLY {
        let path = db_path();
        std::fs::write(&path, b"").expect("应能建空文件");
        let before = std::fs::metadata(&path).expect("stat").len();
        assert_eq!(before, 0, "{command}: 前置应为 0 字节");

        let db = path.to_string_lossy().to_string();
        let mut args: Vec<&str> = command.split(' ').collect();
        args.extend(["--db", db.as_str()]);
        args.extend(extra.iter().copied());

        let (code, stdout, stderr) = run(&args);
        assert_ne!(
            code, 0,
            "{command} 空 schema 必须失败，实际 stdout：{stdout}"
        );
        assert!(stdout.is_empty(), "{command}: {stdout}");
        assert!(
            !stderr.trim().is_empty(),
            "{command} 失败要说明「读不出来」的原因，不能只给退出码：{stderr}"
        );
        let after = std::fs::metadata(&path).expect("stat").len();
        assert_eq!(
            after, before,
            "{command} 在读命令里跑了迁移：文件从 {before} 字节变成 {after} 字节。\
             迁移必须由写路径（`bod serve --db` 或任意写命令）负责，读命令不替业务库决定 schema 版本"
        );
        let _ = std::fs::remove_file(&path);
    }
}

/// help 的「只读」字样与上面两张表必须一一对应。
///
/// 期望集合 = 七条读命令 + `serve`。`serve` 是**显式例外**：`--readonly` 说的是挂载方式
/// （不取写锁、不改 epoch），写宿主照样写库，那不是「这条命令不写库」的承诺。
/// 把它列进期望集合而不是过滤掉，是为了让「为什么它可以有这个字」写在代码里，
/// 而不是靠一个 `if key != "serve"` 把反例藏起来。
#[test]
fn help_text_marks_exactly_the_read_only_commands() {
    let (code, help, stderr) = run(&["--help"]);
    assert_eq!(code, 0, "stderr: {stderr}");
    assert!(!help.is_empty(), "help 应输出到 stdout");

    let by_command = help_by_command(&help);
    for (command, _) in READ_ONLY {
        let text = by_command
            .get(*command)
            .unwrap_or_else(|| panic!("help 里找不到 `bod {command}`：命令被删了还是改了名？"));
        assert!(
            text.contains("只读"),
            "`bod {command}` 读的是既有库、不写一个字节，help 就该写明「只读」：\n{text}"
        );
    }

    let mut expected: Vec<&str> = READ_ONLY.iter().map(|(command, _)| *command).collect();
    expected.push("serve");
    expected.sort_unstable();

    let mut marked: Vec<&str> = by_command
        .iter()
        .filter(|(_, text)| text.contains("只读"))
        .map(|(key, _)| key.as_str())
        .collect();
    marked.sort_unstable();

    assert_eq!(
        marked, expected,
        "help 里写「只读」的命令与实际的只读族不一致：\
         多出来的要么是写命令挂了「只读」二字（会误导人），\
         要么是新读命令没进 READ_ONLY 表（于是它不会被上面两条用例验到）"
    );
}

/// 缺库时不得顺手把父目录也建出来。
///
/// `SqliteStore::open` 会 `create_dir_all`：一次读命令能在错误的位置留下一个目录，
/// 之后 `bod serve --db` 看到目录存在就更敢往下走。只读挂载只 `is_file()` 判定，
/// 不该有任何副作用——这条把「副作用为零」从推断变成断言。
#[test]
fn a_missing_db_does_not_leave_a_parent_directory_behind() {
    let root = db_path().with_extension("dir");
    assert!(!root.exists(), "前置应为不存在的目录");
    let path = root.join("nested").join("bod.sqlite");
    assert!(!path.exists());

    let (code, _stdout, stderr) = run(&["tracking", "--db", &path.to_string_lossy()]);
    assert_ne!(code, 0, "缺库必须失败");
    assert!(stderr.contains("不存在"), "{stderr}");
    assert!(
        !root.exists(),
        "读命令不得创建目录：{} 被建出来了",
        root.display()
    );
}

/// `--db` 指向**目录**而不是文件时，也按缺库处理，且报错里带上这条路径。
///
/// `is_file()` 对目录为假，所以这条路走的是同一条 `MissingDatabase`；
/// 但两者给用户的下一步不一样（一个是路径没建库，一个是路径写成了目录），
/// 所以至少要让人在报错里看到自己给的是什么。
#[test]
fn a_directory_instead_of_a_db_file_is_refused_with_the_path_in_the_message() {
    let dir = db_path().with_extension("as-dir");
    std::fs::create_dir_all(&dir).expect("建目录");
    let text = dir.to_string_lossy().to_string();

    let (code, _stdout, stderr) = run(&["sources", "--db", &text]);
    assert_ne!(code, 0, "目录不是库，必须失败");
    assert!(stderr.contains(&text), "{stderr}");
    let _ = std::fs::remove_dir_all(Path::new(&dir));
}
