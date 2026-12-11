//! G-1f：出口结论的漂移守卫（7.6）。
//!
//! 出口报告与支持矩阵都是**结论**，而结论是整份仓里最容易在没人看的时候被改一个词的东西：
//! 把「出口 4 = unmet」改成「ready」、把矩阵某行从 `Unverified` 改成 `Supported`，
//! 都不会让任何测试变红——它们只是少了一个字母。
//!
//! 所以这里不检查「措辞好不好」，只检查结论有没有**超出证据**：
//!
//! 1. **结论词**只能是 `met` / `unmet`。`ready` / `Supported` / `done` / `verified` 不在词表，
//!    写进去即 FAIL。这一条就是 7.6 要的「把结论改成 ready/Supported 会失败」。
//! 2. 判 `met` 时，`tasks.md` 里列的依赖任务必须**已勾选**。出口不是靠宣布实现的，
//!    是靠产出它的任务实现的；任务没勾却写 `met`，会红。
//! 3. 每个证据 token 必须能在仓库里解析：源码中的 `fn` / `mod` 名，或真实存在的相对路径。
//!    引用不存在的用例名会红——`unmet` 行同样要能解析，引错了也是撒谎。
//! 4. 支持矩阵 §17 的 `Supported` 行数必须为 0（proposal 出口条款），且计数块与表格行数相等。
//!
//! 为什么放在 xtask：这三份文件不在任何 crate 的测试范围内，`cargo test --workspace`
//! 读不到它们。没有这条守卫，「结论」这一层在本仓没有任何门禁。

use std::collections::BTreeSet;
use std::fs;
use std::path::Path;

/// 出口报告的路径（相对仓库根）。
pub const REPORT: &str = "docs/reports/s1-zero-agent-workbench.md";

/// 支持矩阵的路径（相对仓库根）。
pub const MATRIX: &str = "docs/spec-notes/p0-support-matrix.md";

/// 本 Change 的 tasks.md。
pub const TASKS: &str = "openspec/changes/archive/2026-12-07-s1-zero-agent-workbench/tasks.md";

/// 结论词表。**只有这两个**——想表达「已就绪」「已支持」请去改支持矩阵，而不是改这里。
pub const VOCABULARY: &[&str] = &["met", "unmet"];

/// proposal 出口是六条，少一条就是删行逃逸。
pub const EXIT_COUNT: u8 = 6;

const CLAIM_BEGIN: &str = "<!-- exit-claims:begin -->";
const CLAIM_END: &str = "<!-- exit-claims:end -->";

/// 支持矩阵里本切片的章节号前缀。
const MATRIX_SECTION: &str = "## 17.";

/// 一条出口结论。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ExitClaim {
    pub id: u8,
    pub conclusion: String,
    pub tasks: Vec<String>,
    pub evidence: Vec<String>,
}

/// 判定所需的上下文。做成显式结构体而不是全局读盘，是为了让自测能喂合成数据。
pub struct ClaimContext<'a> {
    pub identifiers: &'a BTreeSet<String>,
    pub checked_tasks: &'a BTreeSet<String>,
    pub root: &'a Path,
}

/// 把 `a, b、c` 这类单元格拆成 token 列表（半角/全角逗号与顿号都认）。
fn split_list(cell: &str) -> Vec<String> {
    cell.split([',', '，', '、'])
        .map(str::trim)
        .filter(|item| !item.is_empty())
        .map(str::to_string)
        .collect()
}

/// 解析出口报告里的结论表。
///
/// 只认标记块之间的内容：正文里还有别的表格（覆盖矩阵），靠 `|` 判定会串味。
pub fn parse_claims(text: &str) -> Result<Vec<ExitClaim>, String> {
    let start = text
        .find(CLAIM_BEGIN)
        .ok_or("出口报告缺少 exit-claims 标记块：结论必须可被机器读")?;
    let rest = &text[start + CLAIM_BEGIN.len()..];
    let end = rest
        .find(CLAIM_END)
        .ok_or("exit-claims 标记块没有结束标记")?;
    let body = &rest[..end];

    let mut claims = Vec::new();
    for line in body.lines() {
        let line = line.trim();
        if !line.starts_with('|') {
            continue;
        }
        let cells: Vec<&str> = line.trim_matches('|').split('|').map(str::trim).collect();
        if cells.len() != 4 {
            return Err(format!(
                "结论表每行必须四列（编号/结论/任务/证据），这行是：{line}"
            ));
        }
        // 表头与分隔行。
        if cells[0] == "#" || cells[0].starts_with("---") {
            continue;
        }
        let id: u8 = cells[0]
            .parse()
            .map_err(|_| format!("出口编号不是数字：`{}`", cells[0]))?;
        claims.push(ExitClaim {
            id,
            conclusion: cells[1].to_string(),
            tasks: split_list(cells[2]),
            evidence: split_list(cells[3]),
        });
    }
    if claims.is_empty() {
        return Err("结论块里一行都没有".to_string());
    }
    Ok(claims)
}

/// 证据 token 是否能在仓库里解析。
///
/// 两条路：源码标识（`fn` / `mod` 名，由 `collect_identifiers` 收集），或仓库相对路径。
/// 不认识的写法一律判 False——宁可笑它「找不到」，也不做模糊匹配把错的名字放过。
fn resolves(token: &str, ctx: &ClaimContext<'_>) -> bool {
    if ctx.identifiers.contains(token) {
        return true;
    }
    let looks_like_path = token.contains('/')
        || token
            .rsplit('.')
            .next()
            .is_some_and(|ext| matches!(ext, "rs" | "ts" | "vue" | "json" | "md" | "yaml" | "tsv"));
    looks_like_path && ctx.root.join(token).is_file()
}

/// 逐条判出口结论，返回所有问题。
pub fn claims_problems(claims: &[ExitClaim], ctx: &ClaimContext<'_>) -> Vec<String> {
    let mut problems = Vec::new();

    let ids: BTreeSet<u8> = claims.iter().map(|claim| claim.id).collect();
    for expected in 1..=EXIT_COUNT {
        if !ids.contains(&expected) {
            problems.push(format!(
                "缺少出口 {expected} 这一行：删行不能算通过（proposal 是六条）"
            ));
        }
    }
    if ids.len() != claims.len() {
        problems.push("出口编号重复".to_string());
    }

    for claim in claims {
        if !VOCABULARY.contains(&claim.conclusion.as_str()) {
            problems.push(format!(
                "出口 {} 的结论词 `{}` 不在词表 {:?}：结论只能由证据决定，不能自己改名",
                claim.id, claim.conclusion, VOCABULARY
            ));
            continue;
        }
        for token in &claim.evidence {
            if !resolves(token, ctx) {
                problems.push(format!(
                    "出口 {} 引用的证据 `{token}` 在仓库里找不到（源码标识或路径都没有）",
                    claim.id
                ));
            }
        }
        if claim.conclusion == "met" {
            if claim.tasks.is_empty() {
                problems.push(format!("出口 {} 判 met，但没写依赖任务", claim.id));
            }
            for task in &claim.tasks {
                if !ctx.checked_tasks.contains(task) {
                    problems.push(format!(
                        "出口 {} 判 met，但依赖任务 {task} 在 tasks.md 里还没勾选",
                        claim.id
                    ));
                }
            }
        }
    }
    problems
}

/// 从 tasks.md 取出已勾选的任务号（`- [x] 1.2 ...` → `1.2`）。
pub fn checked_tasks(text: &str) -> BTreeSet<String> {
    let mut out = BTreeSet::new();
    for line in text.lines() {
        let trimmed = line.trim_start();
        let Some(rest) = trimmed
            .strip_prefix("- [x] ")
            .or_else(|| trimmed.strip_prefix("- [X] "))
        else {
            continue;
        };
        let id: String = rest
            .chars()
            .take_while(|c| c.is_ascii_digit() || *c == '.')
            .collect();
        let id = id.trim_end_matches('.').to_string();
        if !id.is_empty() {
            out.insert(id);
        }
    }
    out
}

/// 矩阵里本切片那一节的正文（到下一个 `## ` 标题为止）。
pub fn matrix_section(text: &str) -> Option<&str> {
    let start = text.find(MATRIX_SECTION)?;
    let rest = &text[start..];
    // 跳过本节标题行本身，避免把标题当成下一个节。
    let body_start = rest.find('\n').map(|i| i + 1)?;
    let body = &rest[body_start..];
    let end = body.find("\n## ").unwrap_or(body.len());
    Some(&body[..end])
}

/// 表格里的状态计数。除了这三档以外的词单独收集，避免用别的词绕过计数。
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub struct Counts {
    pub supported: usize,
    pub unverified: usize,
    pub planned: usize,
}

impl Counts {
    pub fn total(&self) -> usize {
        self.supported + self.unverified + self.planned
    }
}

/// 数 §17 表格里各状态的行数。
pub fn table_counts(section: &str) -> (Counts, Vec<String>) {
    let mut counts = Counts::default();
    let mut unknown = Vec::new();
    let mut rows_seen = 0usize;
    for line in section.lines() {
        let line = line.trim();
        if !line.starts_with('|') {
            continue;
        }
        let cells: Vec<&str> = line.trim_matches('|').split('|').map(str::trim).collect();
        if cells.len() < 2 {
            continue;
        }
        // 前两行是表头与分隔行。
        rows_seen += 1;
        if rows_seen <= 2 {
            continue;
        }
        let status = cells[1].trim_matches('*').trim();
        if status.starts_with("Supported") {
            counts.supported += 1;
        } else if status.starts_with("Unverified") {
            counts.unverified += 1;
        } else if status.starts_with("Planned") {
            counts.planned += 1;
        } else {
            unknown.push(status.to_string());
        }
    }
    (counts, unknown)
}

/// 解析计数块 `- Supported：**0** 条`。
pub fn declared_counts(section: &str) -> Option<Counts> {
    fn number(line: &str) -> Option<usize> {
        let digits: String = line.chars().filter(|c| c.is_ascii_digit()).collect();
        digits.parse().ok()
    }
    let mut counts = Counts::default();
    let mut found = 0;
    for line in section.lines() {
        let line = line.trim();
        if let Some(rest) = line.strip_prefix("- Supported") {
            counts.supported = number(rest)?;
            found += 1;
        } else if let Some(rest) = line.strip_prefix("- Unverified") {
            counts.unverified = number(rest)?;
            found += 1;
        } else if let Some(rest) = line.strip_prefix("- Planned") {
            counts.planned = number(rest)?;
            found += 1;
        }
    }
    (found == 3).then_some(counts)
}

/// 判 §17：不许有 Supported 行，计数块必须与表格相等，状态词必须在词表里。
pub fn matrix_problems(section: &str) -> Vec<String> {
    let mut problems = Vec::new();
    let (counts, unknown) = table_counts(section);
    if counts.total() == 0 {
        problems.push("§17 表格里一行能力都没有：空表也能「0 Supported」，那是假绿".to_string());
    }
    if counts.supported > 0 {
        problems.push(format!(
            "§17 有 {} 条 Supported：proposal 出口条款不允许本 Change 出现 Supported 行",
            counts.supported
        ));
    }
    for status in &unknown {
        problems.push(format!(
            "§17 出现未登记状态词 `{status}`：只用 Unverified / Planned，换词不能换等级"
        ));
    }
    match declared_counts(section) {
        None => problems
            .push("§17 缺少计数块（- Supported / - Unverified / - Planned 三行）".to_string()),
        Some(declared) => {
            if declared != counts {
                problems.push(format!(
                    "§17 计数块与表格不符：声明 {declared:?}，实际 {counts:?}"
                ));
            }
        }
    }
    problems
}

pub fn check(root: &Path) -> bool {
    let report_text = match fs::read_to_string(root.join(REPORT)) {
        Ok(text) => text,
        Err(err) => {
            println!("[G-1f] FAIL 读不到出口报告 {REPORT}：{err}");
            return false;
        }
    };
    let matrix_text = match fs::read_to_string(root.join(MATRIX)) {
        Ok(text) => text,
        Err(err) => {
            println!("[G-1f] FAIL 读不到支持矩阵 {MATRIX}：{err}");
            return false;
        }
    };
    let tasks_text = match fs::read_to_string(root.join(TASKS)) {
        Ok(text) => text,
        Err(err) => {
            println!("[G-1f] FAIL 读不到 {TASKS}：{err}");
            return false;
        }
    };

    let mut problems = Vec::new();

    let claims = match parse_claims(&report_text) {
        Ok(claims) => claims,
        Err(err) => {
            println!("[G-1f] FAIL {err}");
            return false;
        }
    };
    // 标识在 crate 根上收集一次，六条结论共用。
    let identifiers = crate::collect_identifiers(root);
    let checked = checked_tasks(&tasks_text);
    let ctx = ClaimContext {
        identifiers: &identifiers,
        checked_tasks: &checked,
        root,
    };
    problems.extend(claims_problems(&claims, &ctx));

    let section = match matrix_section(&matrix_text) {
        Some(section) => section,
        None => {
            println!("[G-1f] FAIL 支持矩阵缺少 `{MATRIX_SECTION}` 一节");
            return false;
        }
    };
    problems.extend(matrix_problems(section));

    // 两份文件必须说同一个数：改了矩阵行数却忘了改报告，也算漂移。
    let (counts, _) = table_counts(section);
    let expected = format!(
        "{} Supported / {} Unverified",
        counts.supported, counts.unverified
    );
    if !report_text.contains(&expected) {
        problems.push(format!(
            "出口报告没有写出矩阵的当前读数 `{expected}`：两份文件必须同源"
        ));
    }

    let met = claims.iter().filter(|c| c.conclusion == "met").count();
    let summary = format!(
        "出口 {} 条（{met} met / {} unmet），矩阵 §17 {} Supported / {} Unverified",
        claims.len(),
        claims.len() - met,
        counts.supported,
        counts.unverified
    );

    if problems.is_empty() {
        println!("[G-1f] PASS 出口结论未超出证据，矩阵无 Supported 行：{summary}");
        true
    } else {
        println!("[G-1f] FAIL 出口结论与证据不同向（{summary}）：");
        for problem in &problems {
            println!("  - {problem}");
        }
        false
    }
}

/// 自测：用合成文本验证「合规通过、四类漂移都红」。
pub fn self_test() -> bool {
    let identifiers: BTreeSet<String> = ["t1", "t2", "t3"]
        .iter()
        .map(|name| (*name).to_string())
        .collect();
    let checked: BTreeSet<String> = ["1.1", "1.2"].iter().map(|id| (*id).to_string()).collect();
    let root = Path::new(".");
    let ctx = ClaimContext {
        identifiers: &identifiers,
        checked_tasks: &checked,
        root,
    };

    let claim = |id: u8, conclusion: &str, tasks: &[&str], evidence: &[&str]| ExitClaim {
        id,
        conclusion: conclusion.to_string(),
        tasks: tasks.iter().map(|t| (*t).to_string()).collect(),
        evidence: evidence.iter().map(|e| (*e).to_string()).collect(),
    };

    let clean: Vec<ExitClaim> = (1..=EXIT_COUNT)
        .map(|id| claim(id, "met", &["1.1"], &["t1", "t2"]))
        .collect();

    let cases: [(&str, bool); 6] = [
        ("合规样例通过", claims_problems(&clean, &ctx).is_empty()),
        (
            "结论改成 ready 被发现",
            !claims_problems(
                &[claim(1, "ready", &["1.1"], &["t1"])]
                    .into_iter()
                    .chain(clean.iter().skip(1).cloned())
                    .collect::<Vec<_>>(),
                &ctx,
            )
            .is_empty(),
        ),
        (
            "结论改成 Supported 被发现",
            !claims_problems(
                &[claim(1, "Supported", &["1.1"], &["t1"])]
                    .into_iter()
                    .chain(clean.iter().skip(1).cloned())
                    .collect::<Vec<_>>(),
                &ctx,
            )
            .is_empty(),
        ),
        (
            "判 met 但依赖任务未勾选被发现",
            !claims_problems(
                &[claim(1, "met", &["7.1"], &["t1"])]
                    .into_iter()
                    .chain(clean.iter().skip(1).cloned())
                    .collect::<Vec<_>>(),
                &ctx,
            )
            .is_empty(),
        ),
        (
            "证据引用了不存在的用例被发现",
            !claims_problems(
                &[claim(1, "unmet", &[], &["no_such_test"])]
                    .into_iter()
                    .chain(clean.iter().skip(1).cloned())
                    .collect::<Vec<_>>(),
                &ctx,
            )
            .is_empty(),
        ),
        (
            "少一条出口被发现",
            !claims_problems(&clean[..5], &ctx).is_empty(),
        ),
    ];

    let good_matrix = "\
| 能力 | 状态 | 证据 | 说明 |
| --- | --- | --- | --- |
| 甲 | Unverified | t1 | x |
| 乙 | Planned | — | y |

### 17.1 计数

- Supported：**0** 条
- Unverified：1 条
- Planned：1 条
";
    let supported_matrix = good_matrix.replace("| 甲 | Unverified |", "| 甲 | Supported |");
    let miscount_matrix = good_matrix.replace("- Unverified：1 条", "- Unverified：2 条");
    let matrix_cases: [(&str, bool); 4] = [
        ("矩阵合规样例通过", matrix_problems(good_matrix).is_empty()),
        (
            "矩阵出现 Supported 行被发现",
            !matrix_problems(&supported_matrix).is_empty(),
        ),
        (
            "矩阵计数与表格不符被发现",
            !matrix_problems(&miscount_matrix).is_empty(),
        ),
        (
            "矩阵空表被发现",
            !matrix_problems("| 能力 | 状态 | 证据 | 说明 |\n| --- | --- | --- | --- |\n\n- Supported：**0** 条\n- Unverified：0 条\n- Planned：0 条\n").is_empty(),
        ),
    ];

    let mut failed: Vec<&str> = Vec::new();
    for (name, ok) in cases.iter().chain(matrix_cases.iter()) {
        if !ok {
            failed.push(name);
        }
    }

    if failed.is_empty() {
        println!(
            "[self-test] PASS 出口守卫能区分合规与六类漂移（结论词/未勾任务/悬空证据/删行/Supported 行/计数不符）"
        );
        true
    } else {
        println!("[self-test] FAIL 出口守卫未拦住：{failed:?}");
        false
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn claims_block_is_parsed_with_chinese_separators() {
        let text = "\
<!-- exit-claims:begin -->
| # | 结论 | 依赖任务 | 证据 |
| --- | --- | --- | --- |
| 1 | met | 1.2、1.3 | a, b |
<!-- exit-claims:end -->
";
        let claims = parse_claims(text).expect("应能解析");
        assert_eq!(claims.len(), 1);
        assert_eq!(claims[0].tasks, vec!["1.2", "1.3"]);
        assert_eq!(claims[0].evidence, vec!["a", "b"]);
    }

    #[test]
    fn missing_block_is_an_error_not_an_empty_pass() {
        assert!(parse_claims("# 只有正文").is_err());
    }

    #[test]
    fn checked_tasks_reads_only_ticked_lines() {
        let text = "- [x] 1.1 甲\n- [ ] 7.1 乙\n- [x] 6.3 丙\n";
        let ids = checked_tasks(text);
        assert!(ids.contains("1.1"));
        assert!(ids.contains("6.3"));
        assert!(!ids.contains("7.1"));
    }

    #[test]
    fn empty_table_cannot_be_green() {
        let section = "\
| 能力 | 状态 | 证据 | 说明 |
| --- | --- | --- | --- |

- Supported：**0** 条
- Unverified：0 条
- Planned：0 条
";
        assert!(!matrix_problems(section).is_empty());
    }

    #[test]
    fn matrix_section_stops_at_next_heading() {
        let text = "## 17. 甲\n\n| a | Unverified |\n\n## 18. 乙\n\n| b | Supported |\n";
        let section = matrix_section(text).expect("应有 §17");
        assert!(section.contains("甲") || section.contains("| a |"));
        assert!(!section.contains("18."));
    }
}
