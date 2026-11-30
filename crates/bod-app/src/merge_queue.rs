//! P3 任务 3.1—3.5：多工作区协作与受控合并（`multi-agent-workspace`）。
//!
//! 三件事分开做，因为它们的失败后果不同：
//! 1. **隔离**（3.1）：每个 Attempt 一个 worktree/分支。worktree 只能叫"协作隔离"，
//!    不是安全沙箱——这层要说清楚，否则会有人拿它隔离不可信代码。
//! 2. **合并队列**（3.2—3.4）：串行、按最新目标重建、证据与实际 ref 绑定。
//!    单分支绿灯不算证据；"我测过了"也不算，`MergeRecord` 对不上就不接受。
//! 3. **契约冲突门**（3.2）：同一公共 schema 被两个包改，先到先得，后来者被拦住，
//!    必须责任者协调后重新排队。
//!
//! 内存队列不执行合并或更新 ref。持久队列的 expected-old 更新走
//! `update_ref_expected_old`。摘要组合仅供模型验证。Git 票据的自报通过
//! 仍走 `finish_verification` 并拒绝；树与 `merge-tree --write-tree` 一致后
//! 由 `finish_git_verification` 核销。

use crate::domain::artifact::sha256_hex;
use crate::workspace_safety::{SharedClaim, SharedConflict};
use std::collections::VecDeque;
use std::fmt;

/// 物理 Git 公共目录比较，仅供诊断，不构成仓库授权或持久身份。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RepositoryComparison {
    SameCommonDirectory,
    DifferentCommonDirectories,
    Unavailable,
}

pub(crate) fn scoped_git(repo: &std::path::Path) -> std::process::Command {
    let mut cmd = std::process::Command::new("git");
    cmd.current_dir(repo).env("GIT_TERMINAL_PROMPT", "0");
    clear_git_repository_environment(&mut cmd);
    cmd
}

pub(crate) fn read_only_git(repo: &std::path::Path) -> std::process::Command {
    let mut cmd = scoped_git(repo);
    cmd.env("GIT_OPTIONAL_LOCKS", "0")
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .env("GIT_NO_LAZY_FETCH", "1");
    cmd
}

/// 只读查询对象是否为仓库内已有的 commit。缺对象与非提交分开；
/// 显式禁止 lazy fetch 与 replace，不更新 ref。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum CommitObjectLookup {
    Commit,
    Missing,
    NotCommit,
}

pub(crate) fn lookup_commit_object(
    repo: &std::path::Path,
    object_id: &str,
) -> std::io::Result<CommitObjectLookup> {
    let output = read_only_git(repo)
        .args([
            "--no-lazy-fetch",
            "--no-replace-objects",
            "cat-file",
            "-t",
            object_id,
        ])
        .output()?;
    if !output.status.success() {
        return Ok(CommitObjectLookup::Missing);
    }
    let kind = std::str::from_utf8(&output.stdout).unwrap_or("").trim();
    Ok(if kind == "commit" {
        CommitObjectLookup::Commit
    } else {
        CommitObjectLookup::NotCommit
    })
}

/// 只读解析合并提交的有序双亲。不证明树内容、测试结果或仓库身份。
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum MergeParentInspection {
    Parents { first: String, second: String },
    Missing,
    NotCommit,
    TooLarge,
    NotTwoParents,
}

pub(crate) fn inspect_merge_parents(
    repo: &std::path::Path,
    merge_commit: &str,
) -> std::io::Result<MergeParentInspection> {
    let cat = |option: &str| {
        read_only_git(repo)
            .args([
                "--no-lazy-fetch",
                "--no-replace-objects",
                "cat-file",
                option,
                merge_commit,
            ])
            .output()
    };
    let typed = cat("-t")?;
    if !typed.status.success() {
        return Ok(MergeParentInspection::Missing);
    }
    if typed.stdout.as_slice() != b"commit\n" {
        return Ok(MergeParentInspection::NotCommit);
    }
    let size = cat("-s")?;
    if !size.status.success() {
        return Ok(MergeParentInspection::Missing);
    }
    let size = std::str::from_utf8(&size.stdout)
        .ok()
        .and_then(|s| s.trim().parse::<usize>().ok());
    if size.is_none_or(|n| n > 1_048_576) {
        return Ok(MergeParentInspection::TooLarge);
    }
    // cat-file 读取对象原始头部，不受 replace refs、grafts 或浅克隆父链改写。
    let commit = cat("-p")?;
    if !commit.status.success() {
        return Ok(MergeParentInspection::Missing);
    }
    let parents: Vec<String> = commit
        .stdout
        .split(|b| *b == b'\n')
        .take_while(|line| !line.is_empty())
        .filter_map(|line| line.strip_prefix(b"parent "))
        .map(|oid| {
            String::from_utf8_lossy(oid)
                .trim_end_matches('\r')
                .to_string()
        })
        .collect();
    Ok(match parents.as_slice() {
        [first, second] => MergeParentInspection::Parents {
            first: first.clone(),
            second: second.clone(),
        },
        _ => MergeParentInspection::NotTwoParents,
    })
}

/// 把合并提交的树与 `merge-tree --write-tree` 对有序双亲的结果比较。
/// 写出的是对象库里的 tree，不更新 ref，也不证明编译、测试或接受。
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum MergeTreeCheck {
    Matched {
        merge_tree: String,
        computed_tree: String,
    },
    Mismatch {
        merge_tree: String,
        computed_tree: String,
    },
    Conflict,
    Missing,
    NotCommit,
    TooLarge,
    NotTwoParents,
    Invalid,
}

pub(crate) fn check_merge_tree(
    repo: &std::path::Path,
    merge_commit: &str,
) -> std::io::Result<MergeTreeCheck> {
    let parents = match inspect_merge_parents(repo, merge_commit)? {
        MergeParentInspection::Parents { first, second } => (first, second),
        MergeParentInspection::Missing => return Ok(MergeTreeCheck::Missing),
        MergeParentInspection::NotCommit => return Ok(MergeTreeCheck::NotCommit),
        MergeParentInspection::TooLarge => return Ok(MergeTreeCheck::TooLarge),
        MergeParentInspection::NotTwoParents => return Ok(MergeTreeCheck::NotTwoParents),
    };
    let Some(merge_tree) = read_commit_tree(repo, merge_commit)? else {
        return Ok(MergeTreeCheck::Invalid);
    };
    let output = scoped_git(repo)
        .args([
            "--no-lazy-fetch",
            "--no-replace-objects",
            "merge-tree",
            "--write-tree",
            &parents.0,
            &parents.1,
        ])
        .output()?;
    if !output.status.success() {
        return Ok(MergeTreeCheck::Conflict);
    }
    let computed = std::str::from_utf8(&output.stdout)
        .unwrap_or("")
        .lines()
        .next()
        .unwrap_or("")
        .trim_end_matches('\r')
        .to_string();
    if !oid_hex(&computed) {
        return Ok(MergeTreeCheck::Invalid);
    }
    Ok(if computed == merge_tree {
        MergeTreeCheck::Matched {
            merge_tree,
            computed_tree: computed,
        }
    } else {
        MergeTreeCheck::Mismatch {
            merge_tree,
            computed_tree: computed,
        }
    })
}

/// 在新目标上构造双亲合并提交：`merge-tree --write-tree` 再 `commit-tree`，不更新 ref。
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum RebuildMergeConstruction {
    Commit { merge_commit: String },
    Conflict,
    ObjectMissing,
    NotCommit,
    Invalid,
}

pub(crate) fn construct_rebuild_merge(
    repo: &std::path::Path,
    new_base: &str,
    candidate: &str,
) -> std::io::Result<RebuildMergeConstruction> {
    for id in [new_base, candidate] {
        match lookup_commit_object(repo, id)? {
            CommitObjectLookup::Commit => {}
            CommitObjectLookup::Missing => return Ok(RebuildMergeConstruction::ObjectMissing),
            CommitObjectLookup::NotCommit => return Ok(RebuildMergeConstruction::NotCommit),
        }
    }
    let tree = scoped_git(repo)
        .args([
            "--no-lazy-fetch",
            "--no-replace-objects",
            "merge-tree",
            "--write-tree",
            new_base,
            candidate,
        ])
        .output()?;
    if !tree.status.success() {
        return Ok(RebuildMergeConstruction::Conflict);
    }
    let computed = std::str::from_utf8(&tree.stdout)
        .unwrap_or("")
        .lines()
        .next()
        .unwrap_or("")
        .trim_end_matches('\r')
        .to_string();
    if !oid_hex(&computed) {
        return Ok(RebuildMergeConstruction::Invalid);
    }
    let commit = scoped_git(repo)
        .env("GIT_AUTHOR_NAME", "bod-rebuild")
        .env("GIT_AUTHOR_EMAIL", "bod-rebuild@bod.invalid")
        .env("GIT_COMMITTER_NAME", "bod-rebuild")
        .env("GIT_COMMITTER_EMAIL", "bod-rebuild@bod.invalid")
        .args([
            "-c",
            "user.name=bod-rebuild",
            "-c",
            "user.email=bod-rebuild@bod.invalid",
            "--no-lazy-fetch",
            "--no-replace-objects",
            "commit-tree",
            &computed,
            "-p",
            new_base,
            "-p",
            candidate,
            "-m",
            "bod-rebuild",
        ])
        .output()?;
    if !commit.status.success() {
        return Ok(RebuildMergeConstruction::Invalid);
    }
    let merge_commit = std::str::from_utf8(&commit.stdout)
        .unwrap_or("")
        .lines()
        .next()
        .unwrap_or("")
        .trim_end_matches('\r')
        .to_string();
    Ok(if oid_hex(&merge_commit) {
        RebuildMergeConstruction::Commit { merge_commit }
    } else {
        RebuildMergeConstruction::Invalid
    })
}

fn read_commit_tree(repo: &std::path::Path, merge_commit: &str) -> std::io::Result<Option<String>> {
    let commit = read_only_git(repo)
        .args([
            "--no-lazy-fetch",
            "--no-replace-objects",
            "cat-file",
            "-p",
            merge_commit,
        ])
        .output()?;
    if !commit.status.success() {
        return Ok(None);
    }
    let line = commit.stdout.split(|b| *b == b'\n').next().unwrap_or(&[]);
    Ok(line.strip_prefix(b"tree ").and_then(|oid| {
        let text = String::from_utf8_lossy(oid)
            .trim_end_matches('\r')
            .to_string();
        oid_hex(&text).then_some(text)
    }))
}

fn oid_hex(value: &str) -> bool {
    matches!(value.len(), 40 | 64)
        && value
            .bytes()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
}

/// 防止宿主继承的 Git 仓库与索引变量重定向子进程；不限制子进程主动修改环境。
pub(crate) fn clear_git_repository_environment(cmd: &mut std::process::Command) {
    for key in [
        "GIT_DIR",
        "GIT_WORK_TREE",
        "GIT_COMMON_DIR",
        "GIT_INDEX_FILE",
        "GIT_SHALLOW_FILE",
        "GIT_GRAFT_FILE",
        "GIT_REPLACE_REF_BASE",
        "GIT_OBJECT_DIRECTORY",
        "GIT_ALTERNATE_OBJECT_DIRECTORIES",
        "GIT_CONFIG_COUNT",
        "GIT_CONFIG_PARAMETERS",
        "GIT_NAMESPACE",
        "GIT_CEILING_DIRECTORIES",
        "GIT_DISCOVERY_ACROSS_FILESYSTEM",
    ] {
        cmd.env_remove(key);
    }
}

/// 比较两个路径当前解析到的 Git 公共目录；不能证明持久仓库身份，
/// 独立 clone 即使来自同一远端也会返回 DifferentCommonDirectories。
pub fn compare_git_common_directories(
    left: &std::path::Path,
    right: &std::path::Path,
) -> RepositoryComparison {
    use crate::repository_identity::RepositoryObservation;
    match (
        RepositoryObservation::capture(left),
        RepositoryObservation::capture(right),
    ) {
        (Ok(a), Ok(b)) if a.same_directory_as(&b) => RepositoryComparison::SameCommonDirectory,
        (Ok(_), Ok(_)) => RepositoryComparison::DifferentCommonDirectories,
        _ => RepositoryComparison::Unavailable,
    }
}

pub(crate) fn git_common_directory(path: &std::path::Path) -> Option<std::path::PathBuf> {
    let output = read_only_git(path)
        .args(["rev-parse", "--path-format=absolute", "--git-common-dir"])
        .output()
        .ok()?;
    if !output.status.success() {
        return None;
    }
    let text = std::str::from_utf8(&output.stdout)
        .ok()?
        .trim_end_matches(['\r', '\n']);
    let dir = std::path::Path::new(text);
    if !dir.is_absolute() {
        return None;
    }
    std::fs::canonicalize(dir).ok()
}

/// 仅作诊断：仓库路径尚未与队列中的仓库身份认证绑定。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RecoveryRefObservation {
    NotVerifying,
    MissingClaimedTarget,
    InvalidTargetRef,
    SymbolicTargetRef,
    RefUnavailable,
    Matches { observed: String },
    Differs { claimed: String, observed: String },
}

/// 读取调用方给出的本地仓库中的目标 ref。此结果不授予重试、更新或接受权限，
/// 也不证明该路径是队列所记录的仓库，且只是读取时刻的快照。
pub fn inspect_recovery_ref(
    repo: &std::path::Path,
    item: &crate::store::merge_queue::MergeQueueItem,
) -> RecoveryRefObservation {
    if item.state != "verifying" {
        return RecoveryRefObservation::NotVerifying;
    }
    let Some(claimed) = &item.claimed_target else {
        return RecoveryRefObservation::MissingClaimedTarget;
    };
    let target = &item.input.target_ref;
    if !target.starts_with("refs/heads/") || target.bytes().any(|b| b.is_ascii_control()) {
        return RecoveryRefObservation::InvalidTargetRef;
    }
    // show-ref 会解引用符号引用，不能把间接目标误认作可用于恢复的普通分支。
    // 这两次检查均为只读快照，不构成锁，也不能排除检查之间的并发替换。
    let check_direct = || {
        let status = read_only_git(repo)
            .args(["symbolic-ref", "-q", "--no-recurse", target])
            .output()
            .ok()?
            .status;
        match status.code() {
            Some(0) => Some(false),
            Some(1) => Some(true),
            _ => None,
        }
    };
    match check_direct() {
        Some(true) => {}
        Some(false) => return RecoveryRefObservation::SymbolicTargetRef,
        None => return RecoveryRefObservation::RefUnavailable,
    }
    let mut cmd = read_only_git(repo);
    let Ok(output) = cmd
        .args([
            "--no-replace-objects",
            "show-ref",
            "--verify",
            "--hash",
            target,
        ])
        .output()
    else {
        return RecoveryRefObservation::RefUnavailable;
    };
    if !output.status.success() {
        return RecoveryRefObservation::RefUnavailable;
    }
    match check_direct() {
        Some(true) => {}
        Some(false) => return RecoveryRefObservation::SymbolicTargetRef,
        None => return RecoveryRefObservation::RefUnavailable,
    }
    let Ok(raw) = std::str::from_utf8(&output.stdout) else {
        return RecoveryRefObservation::RefUnavailable;
    };
    let observed = raw.trim();
    if !matches!(observed.len(), 40 | 64)
        || !observed
            .bytes()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
    {
        return RecoveryRefObservation::RefUnavailable;
    }
    if observed == claimed {
        RecoveryRefObservation::Matches {
            observed: observed.into(),
        }
    } else {
        RecoveryRefObservation::Differs {
            claimed: claimed.clone(),
            observed: observed.into(),
        }
    }
}

/// 直接读取分支 ref，不解引用符号引用。
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum DirectRefObservation {
    Symbolic,
    Unavailable,
    Value(String),
}

pub(crate) fn observe_direct_ref(repo: &std::path::Path, target: &str) -> DirectRefObservation {
    if !target.starts_with("refs/heads/")
        || target.len() <= "refs/heads/".len()
        || target.bytes().any(|b| b.is_ascii_control())
    {
        return DirectRefObservation::Unavailable;
    }
    let check_direct = || {
        let status = read_only_git(repo)
            .args(["symbolic-ref", "-q", "--no-recurse", target])
            .output()
            .ok()?
            .status;
        match status.code() {
            Some(0) => Some(false),
            Some(1) => Some(true),
            _ => None,
        }
    };
    match check_direct() {
        Some(true) => {}
        Some(false) => return DirectRefObservation::Symbolic,
        None => return DirectRefObservation::Unavailable,
    }
    let Ok(output) = read_only_git(repo)
        .args([
            "--no-replace-objects",
            "show-ref",
            "--verify",
            "--hash",
            target,
        ])
        .output()
    else {
        return DirectRefObservation::Unavailable;
    };
    if !output.status.success() {
        return DirectRefObservation::Unavailable;
    }
    match check_direct() {
        Some(true) => {}
        Some(false) => return DirectRefObservation::Symbolic,
        None => return DirectRefObservation::Unavailable,
    }
    let Ok(raw) = std::str::from_utf8(&output.stdout) else {
        return DirectRefObservation::Unavailable;
    };
    let observed = raw.trim();
    if !matches!(observed.len(), 40 | 64)
        || !observed
            .bytes()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
    {
        return DirectRefObservation::Unavailable;
    }
    DirectRefObservation::Value(observed.into())
}

/// `git update-ref --no-deref <ref> <new> <old>` 的结果。不接受成果。
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum ExpectedOldUpdate {
    Updated,
    AlreadyAtNew,
    TargetMoved { observed: String },
    Symbolic,
    Unavailable,
}

pub(crate) fn update_ref_expected_old(
    repo: &std::path::Path,
    target_ref: &str,
    new_commit: &str,
    expected_old: &str,
) -> std::io::Result<ExpectedOldUpdate> {
    match observe_direct_ref(repo, target_ref) {
        DirectRefObservation::Symbolic => return Ok(ExpectedOldUpdate::Symbolic),
        DirectRefObservation::Unavailable => return Ok(ExpectedOldUpdate::Unavailable),
        DirectRefObservation::Value(value) if value == new_commit => {
            return Ok(ExpectedOldUpdate::AlreadyAtNew);
        }
        DirectRefObservation::Value(value) if value != expected_old => {
            return Ok(ExpectedOldUpdate::TargetMoved { observed: value });
        }
        DirectRefObservation::Value(_) => {}
    }
    let output = scoped_git(repo)
        .args([
            "update-ref",
            "--no-deref",
            target_ref,
            new_commit,
            expected_old,
        ])
        .output()?;
    if output.status.success() {
        return Ok(ExpectedOldUpdate::Updated);
    }
    Ok(match observe_direct_ref(repo, target_ref) {
        DirectRefObservation::Value(value) if value == new_commit => {
            ExpectedOldUpdate::AlreadyAtNew
        }
        DirectRefObservation::Value(observed) => ExpectedOldUpdate::TargetMoved { observed },
        DirectRefObservation::Symbolic => ExpectedOldUpdate::Symbolic,
        DirectRefObservation::Unavailable => ExpectedOldUpdate::Unavailable,
    })
}

// ---------------------------------------------------------------------------
// 隔离声明
// ---------------------------------------------------------------------------

/// 隔离提供方：谁在提供隔离，决定它能被称作什么。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum IsolationProvider {
    /// 同一仓的 git worktree：分支与索引独立，但共用文件系统与进程权限。
    Worktree,
    /// 独立 clone：磁盘与索引独立，仍共用宿主环境。
    Clone,
    /// 容器：文件系统、网络、凭据都可受限。
    Container,
    /// 远程工作区：最强，代价最高。
    RemoteWorkspace,
}

impl IsolationProvider {
    pub fn as_str(&self) -> &'static str {
        match self {
            Self::Worktree => "worktree",
            Self::Clone => "clone",
            Self::Container => "container",
            Self::RemoteWorkspace => "remote",
        }
    }
}

/// 隔离等级。`Strong` 才能承接"不可信执行"一类要求。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum IsolationLevel {
    /// 协作隔离：防止互相踩文件，不防恶意代码。
    Collaborative,
    /// 安全沙箱：限制写路径、软链接穿越、Git 管理目录访问与凭据。
    Strong,
}

impl IsolationLevel {
    pub fn as_str(&self) -> &'static str {
        match self {
            Self::Collaborative => "collaborative",
            Self::Strong => "strong",
        }
    }
}

/// 适配器自报的隔离能力 + 实际提供方。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct IsolationDeclaration {
    pub adapter: String,
    pub declared: IsolationLevel,
    pub provider: IsolationProvider,
}

/// 判定结果。被降级时 `note` 必填，且会进入报告——不能悄悄降级。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct IsolationVerdict {
    pub effective: IsolationLevel,
    pub note: Option<String>,
}

/// 按**实际提供方**判定隔离等级，适配器声明不能越级。
///
/// 这条规则是 G-29 的核心：worktree 与 clone 共用宿主文件系统与进程权限，
/// 只有容器/远程工作区才可能构成安全边界。声明与事实不符时降级并留痕。
pub fn resolve_isolation(declaration: &IsolationDeclaration) -> IsolationVerdict {
    let capability = match declaration.provider {
        IsolationProvider::Worktree | IsolationProvider::Clone => IsolationLevel::Collaborative,
        IsolationProvider::Container | IsolationProvider::RemoteWorkspace => IsolationLevel::Strong,
    };
    if capability == IsolationLevel::Strong {
        // 强隔离还需 runner 真正限制写路径/软链接/Git 目录；这里只承接"提供方具备"，
        // 具体限制由 runner 能力另测（见 `DEFAULT_WRITE_LIMITS`）。
        return IsolationVerdict {
            effective: IsolationLevel::Strong,
            note: None,
        };
    }
    if declaration.declared == IsolationLevel::Strong {
        return IsolationVerdict {
            effective: IsolationLevel::Collaborative,
            note: Some(format!(
                "适配器 {} 声明 sandboxed，但实际提供方为 {}：worktree/clone 共用宿主文件系统与进程权限，\
                 只能算协作隔离（G-29）",
                declaration.adapter,
                declaration.provider.as_str()
            )),
        };
    }
    IsolationVerdict {
        effective: IsolationLevel::Collaborative,
        note: None,
    }
}

/// runner 必须施加的写限制。worktree 提供方即使做不到也不许自称沙箱。
pub const DEFAULT_WRITE_LIMITS: &[&str] = &[
    "write_paths",
    "symlink_traversal",
    "git_admin_dir",
    "credential_scope",
];

// ---------------------------------------------------------------------------
// 合并队列
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum MergeError {
    UnknownRequest(String),
    /// 队列为空。
    EmptyQueue,
    /// 校验期间主干前进：必须重建候选并重新验证（3.3）。
    TargetMoved {
        ticket_target: String,
        current_target: String,
    },
    /// 证据里的目标与实际更新的 ref 不一致（3.4）。
    EvidenceMismatch {
        expected: String,
        actual: String,
    },
    /// 不是队首：不许插队。
    NotAtHead {
        request_id: String,
        head: Option<String>,
    },
    /// 验证本身失败。
    VerificationFailed {
        reason: String,
    },
    /// Git 对象不存在、不是双亲提交或不对应目标与候选。
    InvalidGitCombination {
        reason: String,
    },
    /// 双亲匹配或自报通过不证明合并树；`finish_git_verification` 在树匹配前也走此拒绝。
    GitTreeVerificationUnavailable,
}

impl fmt::Display for MergeError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::UnknownRequest(id) => write!(f, "未知合并请求 {id}"),
            Self::EmptyQueue => write!(f, "合并队列为空"),
            Self::TargetMoved {
                ticket_target,
                current_target,
            } => write!(
                f,
                "校验期间主干前进了（{ticket_target} → {current_target}）：旧结果不能用于接受，须重建候选重验"
            ),
            Self::EvidenceMismatch { expected, actual } => write!(
                f,
                "合并证据绑定 {expected}，实际更新 {actual}：拒绝接受并要求重新验证"
            ),
            Self::NotAtHead { request_id, head } => {
                write!(f, "{request_id} 不是队首（队首是 {head:?}），合并必须串行")
            }
            Self::VerificationFailed { reason } => {
                write!(f, "候选验证未通过：{reason}")
            }
            Self::InvalidGitCombination { reason } => write!(f, "Git 合并组合无效：{reason}"),
            Self::GitTreeVerificationUnavailable => {
                write!(f, "尚无可信的合并树及验证证据，不能接受 Git 提交")
            }
        }
    }
}

impl std::error::Error for MergeError {}

/// 一次候选合并的输入。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MergeCandidate {
    pub candidate_id: String,
    pub branch: String,
    /// 候选分支的提交。
    pub head_commit: String,
    /// 候选是基于哪个目标提交构造的。
    pub base_target: String,
    /// 该候选修改的共享资源。
    pub claims: Vec<SharedClaim>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MergeRequest {
    pub request_id: String,
    pub candidate: MergeCandidate,
    pub target_ref: String,
}

/// 队列条目状态。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum VerificationSource {
    Model,
    GitParentsOnly,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum EntryState {
    Queued,
    /// 正在 `onto` + 候选组合上验证。
    Verifying {
        onto: String,
        combination: String,
        source: VerificationSource,
    },
    Rejected {
        reason: String,
    },
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct QueueEntry {
    pub request: MergeRequest,
    pub state: EntryState,
    /// 已重建次数：报告里要能看出"这个候选被重建过几次"。
    pub rebuilds: u32,
}

/// 验证命令与结果，进证据。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct VerifyCommand {
    pub command: String,
    pub passed: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum VerifyOutcome {
    Passed { commands: Vec<VerifyCommand> },
    Failed { reason: String },
}

/// 合并证据：必须对应真实组合，且期望目标与实际更新 ref 一致。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MergeRecord {
    pub request_id: String,
    pub candidate_id: String,
    pub branch: String,
    pub candidate_head: String,
    pub target_ref: String,
    /// 验证时所在的目标提交。
    pub verified_on: String,
    /// 校验通过的组合标识（`target + candidate`）。
    pub combination: String,
    /// 实际被更新的 ref 值。
    pub actual_ref: String,
    pub commands: Vec<VerifyCommand>,
    pub conflict_resolution: Option<String>,
    pub rebuilds: u32,
    pub accepted_at_ms: i64,
}

impl MergeRecord {
    /// 证据是否与实际组合绑定。false 时不得作为接受依据。
    pub fn is_bound(&self) -> bool {
        self.combination == self.actual_ref
    }
}

/// 校验票据。由 `begin_verification` 发出，`finish_verification` 核销。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct VerificationTicket {
    pub request_id: String,
    pub target_head: String,
    pub combination: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum EnqueueOutcome {
    Queued {
        position: usize,
    },
    /// 契约冲突：被拦住，需责任者协调后重新提交。
    Blocked {
        conflicts: Vec<SharedConflict>,
    },
}

/// 串行合并队列。
#[derive(Debug, Default)]
pub struct MergeQueue {
    target_ref: String,
    entries: VecDeque<QueueEntry>,
    /// 已接受候选占用的共享资源。
    accepted_claims: Vec<SharedClaim>,
    records: Vec<MergeRecord>,
    blocked: Vec<(String, Vec<SharedConflict>)>,
    /// 被拒绝的候选（含原因）。记录保留：报告要能看出"谁被拒、为什么"。
    rejected: Vec<(String, String)>,
}

impl MergeQueue {
    pub fn new(target_ref: &str) -> Self {
        Self {
            target_ref: target_ref.to_string(),
            ..Self::default()
        }
    }

    pub fn target_ref(&self) -> &str {
        &self.target_ref
    }

    pub fn len(&self) -> usize {
        self.entries.len()
    }

    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }

    pub fn head(&self) -> Option<&QueueEntry> {
        self.entries.front()
    }

    pub fn entries(&self) -> impl Iterator<Item = &QueueEntry> {
        self.entries.iter()
    }

    pub fn records(&self) -> &[MergeRecord] {
        &self.records
    }

    /// 被契约冲突拦下的请求（保留记录，供报告点名）。
    pub fn blocked(&self) -> &[(String, Vec<SharedConflict>)] {
        &self.blocked
    }

    /// 被拒绝的候选：`(request_id, 原因)`。
    pub fn rejected(&self) -> &[(String, String)] {
        &self.rejected
    }

    /// 入队。与已接受或已在队列中的候选共享资源重叠时**直接拦下**。
    ///
    /// 为什么不是"排到后面等"：两个包改同一份公共 schema，先后合并会得到一个
    /// 谁也没验证过的组合；正确做法是责任者先协调成一份改动，再重新提交。
    pub fn enqueue(&mut self, request: MergeRequest) -> EnqueueOutcome {
        let mut conflicts = Vec::new();
        let mut probe = ClaimIndex::default();
        for claim in &self.accepted_claims {
            probe.add(claim, "已接受");
        }
        for entry in &self.entries {
            for claim in &entry.request.candidate.claims {
                probe.add(claim, &entry.request.request_id);
            }
        }
        for claim in &request.candidate.claims {
            if let Some(holders) = probe.holders(claim) {
                conflicts.push(SharedConflict {
                    kind: claim.kind,
                    value: claim.value.clone(),
                    holders,
                    message: format!(
                        "共享资源 {} `{}` 已被占用，需责任者协调后重新提交",
                        claim.kind, claim.value
                    ),
                });
            }
        }
        if !conflicts.is_empty() {
            self.blocked
                .push((request.request_id.clone(), conflicts.clone()));
            return EnqueueOutcome::Blocked { conflicts };
        }
        let position = self.entries.len();
        self.entries.push_back(QueueEntry {
            request,
            state: EntryState::Queued,
            rebuilds: 0,
        });
        EnqueueOutcome::Queued { position }
    }

    /// 开始校验队首候选。
    ///
    /// `target_head` 是**当前**目标提交。若与候选 `base_target` 不同，说明候选需要在
    /// 新目标上重建——状态进 `Rebuilding`，`rebuilds` 加一，组合标识按新目标重算。
    pub fn begin_verification(
        &mut self,
        target_head: &str,
    ) -> Result<VerificationTicket, MergeError> {
        let Some(entry) = self.entries.front() else {
            return Err(MergeError::EmptyQueue);
        };
        let combination = combination_id(
            target_head,
            &entry.request.candidate.branch,
            &entry.request.candidate.head_commit,
        );
        self.begin_with_combination(target_head, &combination, VerificationSource::Model)
    }

    /// 只读取 Git 提交的真实双亲，绑定实际提交 ID；不执行合并、测试或更新 ref。
    /// 双亲匹配不能证明树内容正确或验证通过，仍须独立验证该提交。
    pub fn begin_git_verification(
        &mut self,
        repo: &std::path::Path,
        target_head: &str,
        merge_commit: &str,
    ) -> Result<VerificationTicket, MergeError> {
        let candidate = &self
            .entries
            .front()
            .ok_or(MergeError::EmptyQueue)?
            .request
            .candidate
            .head_commit;
        if ![target_head, candidate.as_str(), merge_commit]
            .iter()
            .all(|value| {
                matches!(value.len(), 40 | 64)
                    && value
                        .bytes()
                        .all(|b| b.is_ascii_hexdigit() && !b.is_ascii_uppercase())
            })
        {
            return Err(MergeError::InvalidGitCombination {
                reason: "必须提供完整小写 Git 对象 ID".into(),
            });
        }
        let git_err = |err: std::io::Error| MergeError::InvalidGitCombination {
            reason: format!("无法运行 git：{err}"),
        };
        let parents = match inspect_merge_parents(repo, merge_commit).map_err(git_err)? {
            MergeParentInspection::Parents { first, second } => (first, second),
            MergeParentInspection::Missing => {
                return Err(MergeError::InvalidGitCombination {
                    reason: "无法读取 Git 对象".into(),
                });
            }
            MergeParentInspection::NotCommit => {
                return Err(MergeError::InvalidGitCombination {
                    reason: "对象不是提交".into(),
                });
            }
            MergeParentInspection::TooLarge => {
                return Err(MergeError::InvalidGitCombination {
                    reason: "提交对象大小不可读或超过上限".into(),
                });
            }
            MergeParentInspection::NotTwoParents => {
                return Err(MergeError::InvalidGitCombination {
                    reason: "提交必须恰好以目标、候选为有序双亲".into(),
                });
            }
        };
        if parents.0 != target_head || parents.1 != *candidate {
            return Err(MergeError::InvalidGitCombination {
                reason: "提交必须恰好以目标、候选为有序双亲".into(),
            });
        }
        for parent in [target_head, candidate.as_str()] {
            match lookup_commit_object(repo, parent).map_err(git_err)? {
                CommitObjectLookup::Commit => {}
                CommitObjectLookup::Missing => {
                    return Err(MergeError::InvalidGitCombination {
                        reason: "无法读取 Git 对象".into(),
                    });
                }
                CommitObjectLookup::NotCommit => {
                    return Err(MergeError::InvalidGitCombination {
                        reason: "父对象不是提交".into(),
                    });
                }
            }
        }
        self.begin_with_combination(
            target_head,
            merge_commit,
            VerificationSource::GitParentsOnly,
        )
    }

    fn begin_with_combination(
        &mut self,
        target_head: &str,
        combination: &str,
        source: VerificationSource,
    ) -> Result<VerificationTicket, MergeError> {
        let entry = self.entries.front_mut().ok_or(MergeError::EmptyQueue)?;
        if entry.request.candidate.base_target != target_head {
            entry.rebuilds += 1;
        }
        entry.state = EntryState::Verifying {
            onto: target_head.to_string(),
            combination: combination.to_string(),
            source,
        };
        Ok(VerificationTicket {
            request_id: entry.request.request_id.clone(),
            target_head: target_head.to_string(),
            combination: combination.to_string(),
        })
    }

    /// 结束校验并决定是否接受。
    ///
    /// 三道门，顺序固定：
    /// 1. 票据必须属于队首（串行）；
    /// 2. 目标在验证期间不能动（动了就重建重验）；
    /// 3. 实际更新的 ref 必须等于验证组合（否则证据与事实不符）。
    ///
    /// Git 票据的自报通过仍拒绝；树匹配后的核销走 `finish_git_verification`。
    pub fn finish_verification(
        &mut self,
        ticket: &VerificationTicket,
        outcome: VerifyOutcome,
        actual_ref: &str,
        current_target: &str,
        now_ms: i64,
    ) -> Result<MergeRecord, MergeError> {
        let source = self.verifying_source(ticket)?;
        self.ensure_target_unmoved(ticket, current_target)?;
        if let VerifyOutcome::Failed { reason } = &outcome {
            return Err(self.reject_failed(reason.clone()));
        }
        // 只检查过双亲的 Git 票据不能凭自报通过而接受；明确失败仍可出队。
        if source == VerificationSource::GitParentsOnly {
            return Err(MergeError::GitTreeVerificationUnavailable);
        }
        self.accept_passed(ticket, outcome, actual_ref, now_ms)
    }

    /// 核销 Git 票据：合并树必须与 `merge-tree --write-tree` 一致。
    /// 双亲正确但树只含目标内容仍拒绝，且不因树不匹配而出队。
    pub fn finish_git_verification(
        &mut self,
        ticket: &VerificationTicket,
        repo: &std::path::Path,
        outcome: VerifyOutcome,
        actual_ref: &str,
        current_target: &str,
        now_ms: i64,
    ) -> Result<MergeRecord, MergeError> {
        let source = self.verifying_source(ticket)?;
        self.ensure_target_unmoved(ticket, current_target)?;
        if let VerifyOutcome::Failed { reason } = &outcome {
            return Err(self.reject_failed(reason.clone()));
        }
        if source != VerificationSource::GitParentsOnly {
            return Err(MergeError::NotAtHead {
                request_id: ticket.request_id.clone(),
                head: Some("状态不是可核销的 Git 验证中".into()),
            });
        }
        match check_merge_tree(repo, &ticket.combination) {
            Ok(MergeTreeCheck::Matched { .. }) => {}
            Ok(_) => return Err(MergeError::GitTreeVerificationUnavailable),
            Err(err) => {
                return Err(MergeError::InvalidGitCombination {
                    reason: format!("无法运行 git：{err}"),
                });
            }
        }
        self.accept_passed(ticket, outcome, actual_ref, now_ms)
    }

    fn verifying_source(
        &self,
        ticket: &VerificationTicket,
    ) -> Result<VerificationSource, MergeError> {
        let Some(entry) = self.entries.front() else {
            return Err(MergeError::EmptyQueue);
        };
        if entry.request.request_id != ticket.request_id {
            return Err(MergeError::NotAtHead {
                request_id: ticket.request_id.clone(),
                head: Some(entry.request.request_id.clone()),
            });
        }
        match &entry.state {
            EntryState::Verifying {
                onto,
                combination,
                source,
            } if *combination == ticket.combination && *onto == ticket.target_head => Ok(*source),
            other => Err(MergeError::NotAtHead {
                request_id: ticket.request_id.clone(),
                head: Some(format!("状态不是可核销的验证中：{other:?}")),
            }),
        }
    }

    fn ensure_target_unmoved(
        &mut self,
        ticket: &VerificationTicket,
        current_target: &str,
    ) -> Result<(), MergeError> {
        if current_target == ticket.target_head {
            return Ok(());
        }
        let entry = self
            .entries
            .front_mut()
            .expect("verifying_source 已确认队首");
        entry.state = EntryState::Queued;
        Err(MergeError::TargetMoved {
            ticket_target: ticket.target_head.clone(),
            current_target: current_target.to_string(),
        })
    }

    fn reject_failed(&mut self, reason: String) -> MergeError {
        let entry = self
            .entries
            .front_mut()
            .expect("verifying_source 已确认队首");
        entry.state = EntryState::Rejected {
            reason: reason.clone(),
        };
        let rejected = self.entries.pop_front().expect("上面已确认队首存在");
        self.rejected
            .push((rejected.request.request_id.clone(), reason.clone()));
        MergeError::VerificationFailed { reason }
    }

    fn accept_passed(
        &mut self,
        ticket: &VerificationTicket,
        outcome: VerifyOutcome,
        actual_ref: &str,
        now_ms: i64,
    ) -> Result<MergeRecord, MergeError> {
        let commands = match outcome {
            VerifyOutcome::Passed { commands } => commands,
            VerifyOutcome::Failed { .. } => unreachable!("失败分支已处理"),
        };
        if commands.is_empty()
            || commands
                .iter()
                .any(|item| item.command.trim().is_empty() || !item.passed)
        {
            let reason = "验证命令为空、未记录命令或存在失败项".to_string();
            let rejected = self.entries.pop_front().expect("上面已确认队首存在");
            self.rejected
                .push((rejected.request.request_id, reason.clone()));
            return Err(MergeError::VerificationFailed { reason });
        }
        if actual_ref != ticket.combination {
            let why = "实际更新 ref 与验证组合不一致".to_string();
            let entry = self
                .entries
                .front_mut()
                .expect("verifying_source 已确认队首");
            entry.state = EntryState::Rejected {
                reason: why.clone(),
            };
            let rejected = self.entries.pop_front().expect("上面已确认队首存在");
            self.rejected
                .push((rejected.request.request_id.clone(), why));
            return Err(MergeError::EvidenceMismatch {
                expected: ticket.combination.clone(),
                actual: actual_ref.to_string(),
            });
        }
        let accepted = self.entries.pop_front().expect("上面已确认队首存在");
        let record = MergeRecord {
            request_id: accepted.request.request_id.clone(),
            candidate_id: accepted.request.candidate.candidate_id.clone(),
            branch: accepted.request.candidate.branch.clone(),
            candidate_head: accepted.request.candidate.head_commit.clone(),
            target_ref: self.target_ref.clone(),
            verified_on: ticket.target_head.clone(),
            combination: ticket.combination.clone(),
            actual_ref: actual_ref.to_string(),
            commands,
            conflict_resolution: None,
            rebuilds: accepted.rebuilds,
            accepted_at_ms: now_ms,
        };
        for claim in &accepted.request.candidate.claims {
            self.accepted_claims.push(claim.clone());
        }
        self.records.push(record.clone());
        Ok(record)
    }

    /// 队列里是否还有需要重建的候选（目标前进后）。
    pub fn needs_rebuild(&self, target_head: &str) -> bool {
        self.entries
            .front()
            .is_some_and(|entry| entry.request.candidate.base_target != target_head)
    }
}

/// 内部用的占用索引：同一 (kind, value) 允许多个持有者，用于报冲突。
#[derive(Default)]
struct ClaimIndex {
    holders: Vec<(String, String, Vec<String>)>,
}

impl ClaimIndex {
    fn add(&mut self, claim: &SharedClaim, holder: &str) {
        if let Some(entry) = self
            .holders
            .iter_mut()
            .find(|(kind, value, _)| kind == claim.kind.as_str() && value == &claim.value)
        {
            if !entry.2.iter().any(|item| item == holder) {
                entry.2.push(holder.to_string());
            }
            return;
        }
        self.holders.push((
            claim.kind.as_str().to_string(),
            claim.value.clone(),
            vec![holder.to_string()],
        ));
    }

    fn holders(&self, claim: &SharedClaim) -> Option<Vec<String>> {
        self.holders
            .iter()
            .find(|(kind, value, _)| kind == claim.kind.as_str() && value == &claim.value)
            .map(|(_, _, holders)| {
                let mut sorted = holders.clone();
                sorted.sort();
                sorted
            })
    }
}

/// 组合标识：目标 + 分支 + 候选提交。三者任一变化都必须重验。
fn combination_id(target_head: &str, branch: &str, candidate_head: &str) -> String {
    let material = format!("{target_head}|{branch}|{candidate_head}");
    format!("merge-{}", &sha256_hex(material.as_bytes())[..16])
}

// ---------------------------------------------------------------------------
// 测试
// ---------------------------------------------------------------------------

#[cfg(test)]
mod tests {
    use super::*;
    use crate::workspace_safety::{SharedKind, WorkspaceManager};
    use std::fs;
    use std::path::{Path, PathBuf};
    use std::process::Command;
    use std::sync::atomic::{AtomicU32, Ordering};

    static SEQ: AtomicU32 = AtomicU32::new(0);

    struct TempRoot {
        path: PathBuf,
    }

    impl TempRoot {
        fn new(tag: &str) -> Self {
            let seq = SEQ.fetch_add(1, Ordering::SeqCst);
            let path =
                std::env::temp_dir().join(format!("bod-merge-{tag}-{}-{seq}", std::process::id()));
            let _ = fs::remove_dir_all(&path);
            fs::create_dir_all(&path).expect("建临时目录");
            Self { path }
        }
    }

    impl Drop for TempRoot {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.path);
        }
    }

    fn git(dir: &Path, args: &[&str]) -> String {
        let output = Command::new("git")
            .args(args)
            .current_dir(dir)
            .output()
            .unwrap_or_else(|err| panic!("git {args:?} 无法执行: {err}"));
        assert!(
            output.status.success(),
            "git {args:?} 失败: {}",
            String::from_utf8_lossy(&output.stderr)
        );
        String::from_utf8_lossy(&output.stdout).trim().to_string()
    }

    fn init_repo(repo: &Path) -> String {
        fs::create_dir_all(repo).expect("建仓库目录");
        git(repo, &["init", "-q", "-b", "main"]);
        git(repo, &["config", "user.email", "dev@bod.local"]);
        git(repo, &["config", "user.name", "bod-test"]);
        fs::write(repo.join("README.md"), "base\n").expect("写基线文件");
        git(repo, &["add", "."]);
        git(repo, &["commit", "-q", "-m", "base"]);
        git(repo, &["rev-parse", "HEAD"])
    }

    fn candidate(id: &str, base: &str, claims: Vec<SharedClaim>) -> MergeCandidate {
        MergeCandidate {
            candidate_id: id.to_string(),
            branch: format!("bod/{id}"),
            head_commit: format!("head-{id}"),
            base_target: base.to_string(),
            claims,
        }
    }

    fn request(id: &str, base: &str, claims: Vec<SharedClaim>) -> MergeRequest {
        MergeRequest {
            request_id: format!("req-{id}"),
            candidate: candidate(id, base, claims),
            target_ref: "refs/heads/main".to_string(),
        }
    }

    #[test]
    fn common_directory_diagnostic_distinguishes_worktrees_and_clones() {
        let root = TempRoot::new("repo-identity");
        let repo = root.path.join("repo");
        let base = init_repo(&repo);
        let worktree = root.path.join("worktree");
        git(
            &repo,
            &[
                "worktree",
                "add",
                "-q",
                "-b",
                "identity-test",
                worktree.to_str().unwrap(),
            ],
        );
        let clone = root.path.join("clone");
        git(
            &root.path,
            &[
                "clone",
                "-q",
                repo.to_str().unwrap(),
                clone.to_str().unwrap(),
            ],
        );
        assert_eq!(
            compare_git_common_directories(&repo, &worktree),
            RepositoryComparison::SameCommonDirectory
        );
        assert_eq!(
            compare_git_common_directories(&repo, &clone),
            RepositoryComparison::DifferentCommonDirectories
        );
        assert_eq!(
            compare_git_common_directories(&repo, &root.path.join("missing")),
            RepositoryComparison::Unavailable
        );
        assert_eq!(git(&repo, &["rev-parse", "HEAD"]), base);
    }

    #[test]
    fn recovery_diagnostic_reads_real_ref_without_updating_queue_or_repo() {
        use crate::config::BodConfig;
        use crate::store::SqliteStore;
        use crate::store::merge_queue::MergeQueueInput;
        let root = TempRoot::new("recovery-ref");
        let repo = root.path.join("repo");
        let base = init_repo(&repo);
        let path = root.path.join("queue.db");
        let input = MergeQueueInput {
            company_id: "c".into(),
            repository_id: "unverified-repo-id".into(),
            target_ref: "refs/heads/main".into(),
            request_id: "a".into(),
            candidate_head: "candidate".into(),
            base_target: base.clone(),
        };
        let mut store = SqliteStore::open(&path, &BodConfig::default()).unwrap();
        let mut tx = store.transaction().unwrap();
        tx.enqueue_merge_item(&input, &[]).unwrap();
        assert!(tx.claim_merge_item("c", "a", 1, &base).unwrap());
        tx.commit().unwrap();
        drop(store);
        let store = SqliteStore::open(&path, &BodConfig::default()).unwrap();
        let item = store.merge_queue_item("c", "a").unwrap().unwrap();
        assert_eq!(
            inspect_recovery_ref(&repo, &item),
            RecoveryRefObservation::Matches {
                observed: base.clone()
            }
        );
        fs::write(repo.join("README.md"), "advanced\n").unwrap();
        git(&repo, &["add", "README.md"]);
        git(&repo, &["commit", "-q", "-m", "advance"]);
        let next = git(&repo, &["rev-parse", "HEAD"]);
        assert_eq!(
            inspect_recovery_ref(&repo, &item),
            RecoveryRefObservation::Differs {
                claimed: base,
                observed: next.clone()
            }
        );
        assert_eq!(store.merge_queue_item("c", "a").unwrap().unwrap(), item);
        assert_eq!(git(&repo, &["rev-parse", "HEAD"]), next);
        let mut absent = item.clone();
        absent.claimed_target = None;
        assert_eq!(
            inspect_recovery_ref(&repo, &absent),
            RecoveryRefObservation::MissingClaimedTarget
        );
        absent.claimed_target = item.claimed_target.clone();
        absent.input.target_ref = "--help".into();
        assert_eq!(
            inspect_recovery_ref(&repo, &absent),
            RecoveryRefObservation::InvalidTargetRef
        );
        absent.input.target_ref = "refs/heads/missing".into();
        assert_eq!(
            inspect_recovery_ref(&repo, &absent),
            RecoveryRefObservation::RefUnavailable
        );
        git(
            &repo,
            &["symbolic-ref", "refs/heads/alias", "refs/heads/main"],
        );
        absent.input.target_ref = "refs/heads/alias".into();
        absent.claimed_target = Some(next.clone());
        assert_eq!(
            inspect_recovery_ref(&repo, &absent),
            RecoveryRefObservation::SymbolicTargetRef
        );
        assert_eq!(store.merge_queue_item("c", "a").unwrap().unwrap(), item);
        assert_eq!(git(&repo, &["rev-parse", "HEAD"]), next);
    }

    #[test]
    fn expected_old_update_moves_direct_ref_and_rejects_cas_and_symbolic() {
        let root = TempRoot::new("expected-old");
        let repo = root.path.join("repo");
        let old = init_repo(&repo);
        fs::write(repo.join("next.txt"), "next\n").unwrap();
        git(&repo, &["add", "next.txt"]);
        git(&repo, &["commit", "-q", "-m", "next"]);
        let new = git(&repo, &["rev-parse", "HEAD"]);
        git(&repo, &["update-ref", "refs/heads/main", &old, &new]);
        assert_eq!(git(&repo, &["rev-parse", "refs/heads/main"]), old);
        assert_eq!(
            update_ref_expected_old(&repo, "refs/heads/main", &new, &old).unwrap(),
            ExpectedOldUpdate::Updated
        );
        assert_eq!(git(&repo, &["rev-parse", "refs/heads/main"]), new);
        assert_eq!(
            update_ref_expected_old(&repo, "refs/heads/main", &new, &old).unwrap(),
            ExpectedOldUpdate::AlreadyAtNew
        );
        assert_eq!(git(&repo, &["rev-parse", "refs/heads/main"]), new);
        fs::write(repo.join("moved.txt"), "moved\n").unwrap();
        git(&repo, &["add", "moved.txt"]);
        git(&repo, &["commit", "-q", "-m", "moved"]);
        let moved = git(&repo, &["rev-parse", "HEAD"]);
        assert_eq!(
            update_ref_expected_old(&repo, "refs/heads/main", &new, &old).unwrap(),
            ExpectedOldUpdate::TargetMoved {
                observed: moved.clone()
            }
        );
        assert_eq!(git(&repo, &["rev-parse", "refs/heads/main"]), moved);
        git(&repo, &["checkout", "-q", "--detach"]);
        git(
            &repo,
            &["symbolic-ref", "refs/heads/alias", "refs/heads/main"],
        );
        assert_eq!(
            update_ref_expected_old(&repo, "refs/heads/alias", &new, &old).unwrap(),
            ExpectedOldUpdate::Symbolic
        );
        assert_eq!(git(&repo, &["rev-parse", "refs/heads/main"]), moved);
    }

    /// 3.1：两个候选互不读取对方未提交内容，主干 ref 不被分支提交推动。
    #[test]
    fn candidates_cannot_see_uncommitted_work_and_main_only_moves_through_the_entry() {
        let root = TempRoot::new("iso");
        let repo = root.path.join("repo");
        let base = init_repo(&repo);
        let manager = WorkspaceManager::new(&repo, root.path.join("wt"));

        let a = manager.create("attempt-a", "bod/attempt-a", &base).unwrap();
        let b = manager.create("attempt-b", "bod/attempt-b", &base).unwrap();
        assert_ne!(a.path, b.path, "每个 Attempt 必须有独立 worktree");

        // A 写一个未提交文件
        fs::write(a.path.join("only-in-a.txt"), "a\n").unwrap();
        assert_eq!(
            manager.changed_paths(&a).unwrap(),
            vec!["only-in-a.txt".to_string()]
        );
        assert!(
            manager.changed_paths(&b).unwrap().is_empty(),
            "B 不应看到 A 的未提交内容"
        );
        assert!(!b.path.join("only-in-a.txt").exists());

        // A 提交：只推动自己的分支，主干不动
        git(&a.path, &["add", "."]);
        git(&a.path, &["commit", "-q", "-m", "candidate a"]);
        let head_a = git(&a.path, &["rev-parse", "HEAD"]);
        assert_eq!(
            git(&repo, &["rev-parse", "main"]),
            base,
            "分支提交不得推动主干 ref（I-20）"
        );
        assert_eq!(git(&repo, &["rev-parse", "bod/attempt-a"]), head_a);
    }

    #[test]
    fn real_git_merge_commit_binds_ordered_parents_and_rejects_stale_target() {
        let root = TempRoot::new("git-combination");
        let repo = root.path.join("repo");
        let base = init_repo(&repo);
        git(&repo, &["checkout", "-q", "-b", "feature"]);
        fs::write(repo.join("feature.txt"), "candidate\n").unwrap();
        git(&repo, &["add", "feature.txt"]);
        git(&repo, &["commit", "-q", "-m", "candidate"]);
        let candidate = git(&repo, &["rev-parse", "HEAD"]);
        git(&repo, &["checkout", "-q", "main"]);
        fs::write(repo.join("main.txt"), "target\n").unwrap();
        git(&repo, &["add", "main.txt"]);
        git(&repo, &["commit", "-q", "-m", "target"]);
        let target = git(&repo, &["rev-parse", "HEAD"]);
        git(&repo, &["merge", "-q", "--no-ff", "-m", "merge", "feature"]);
        let merged = git(&repo, &["rev-parse", "HEAD"]);
        let mut queue = MergeQueue::new("refs/heads/main");
        let mut req = request("a", &base, vec![]);
        req.candidate.head_commit = candidate.clone();
        queue.enqueue(req);

        assert!(matches!(
            queue.begin_git_verification(&repo, &base, &merged),
            Err(MergeError::InvalidGitCombination { .. })
        ));
        assert!(matches!(
            queue.begin_git_verification(&repo, &target, &candidate),
            Err(MergeError::InvalidGitCombination { .. })
        ));
        assert!(matches!(
            queue.begin_git_verification(&repo, &target, "HEAD"),
            Err(MergeError::InvalidGitCombination { .. })
        ));
        let ticket = queue
            .begin_git_verification(&repo, &target, &merged)
            .unwrap();
        assert_eq!(ticket.combination, merged, "票据绑定实际 Git commit");
        let outcome = VerifyOutcome::Passed {
            commands: vec![VerifyCommand {
                command: "fixture-check".into(),
                passed: true,
            }],
        };
        let observed = git(&repo, &["rev-parse", "refs/heads/main"]);
        assert!(matches!(
            queue.finish_verification(&ticket, outcome, &merged, &observed, 1),
            Err(MergeError::TargetMoved { .. })
        ));
        assert!(queue.records().is_empty(), "目标前进时不得形成合并记录");
        // 仅在测试仓库恢复目标；证据缺失时不得形成合并记录。
        git(&repo, &["update-ref", "refs/heads/main", &target, &merged]);
        let ticket = queue
            .begin_git_verification(&repo, &target, &merged)
            .unwrap();
        assert!(matches!(
            queue.finish_verification(
                &ticket,
                VerifyOutcome::Passed {
                    commands: vec![VerifyCommand {
                        command: "git cat-file -e <merge>^{commit}".into(),
                        passed: true,
                    }],
                },
                &merged,
                &target,
                2,
            ),
            Err(MergeError::GitTreeVerificationUnavailable)
        ));
        assert!(queue.records().is_empty());
        assert_eq!(git(&repo, &["rev-parse", "refs/heads/main"]), target);

        // 双亲正确也能伪造只含目标内容的树，不能仅凭双亲和自报通过接受。
        let tree = git(&repo, &["rev-parse", &format!("{target}^{{tree}}")]);
        let forged = git(
            &repo,
            &[
                "commit-tree",
                &tree,
                "-p",
                &target,
                "-p",
                &candidate,
                "-m",
                "forged",
            ],
        );
        let forged_ticket = queue
            .begin_git_verification(&repo, &target, &forged)
            .unwrap();
        assert!(matches!(
            queue.finish_verification(
                &forged_ticket,
                VerifyOutcome::Passed {
                    commands: vec![VerifyCommand {
                        command: "fixture-check".into(),
                        passed: true
                    }]
                },
                &forged,
                &target,
                3
            ),
            Err(MergeError::GitTreeVerificationUnavailable)
        ));
        assert!(queue.records().is_empty());
        assert_eq!(git(&repo, &["rev-parse", "refs/heads/main"]), target);

        // 失败只拒绝队首，不因缺少接受证据而永久阻塞后续请求。
        queue.enqueue(request("next", &base, vec![]));
        assert!(matches!(
            queue.finish_verification(
                &forged_ticket,
                VerifyOutcome::Failed {
                    reason: "tree mismatch".into()
                },
                &target,
                &target,
                4,
            ),
            Err(MergeError::VerificationFailed { .. })
        ));
        assert_eq!(
            queue.rejected(),
            &[("req-a".into(), "tree mismatch".into())]
        );
        assert_eq!(queue.head().unwrap().request.request_id, "req-next");
        assert!(queue.records().is_empty());
        assert_eq!(git(&repo, &["rev-parse", "refs/heads/main"]), target);
    }

    #[test]
    fn git_ticket_redeems_when_merge_tree_matches_and_keeps_forged_tree_blocked() {
        let root = TempRoot::new("git-redeem");
        let repo = root.path.join("repo");
        let _base = init_repo(&repo);
        git(&repo, &["checkout", "-q", "-b", "feature"]);
        fs::write(repo.join("feature.txt"), "candidate\n").unwrap();
        git(&repo, &["add", "feature.txt"]);
        git(&repo, &["commit", "-q", "-m", "candidate"]);
        let candidate = git(&repo, &["rev-parse", "HEAD"]);
        git(&repo, &["checkout", "-q", "main"]);
        fs::write(repo.join("main.txt"), "target\n").unwrap();
        git(&repo, &["add", "main.txt"]);
        git(&repo, &["commit", "-q", "-m", "target"]);
        let target = git(&repo, &["rev-parse", "HEAD"]);
        git(&repo, &["merge", "-q", "--no-ff", "-m", "merge", "feature"]);
        let merged = git(&repo, &["rev-parse", "HEAD"]);
        git(&repo, &["update-ref", "refs/heads/main", &target, &merged]);
        let claim = SharedClaim::new(SharedKind::ApiSchema, "quota.v2", "attempt-a");
        let mut queue = MergeQueue::new("refs/heads/main");
        let mut req = request("a", &target, vec![claim.clone()]);
        req.candidate.head_commit = candidate.clone();
        queue.enqueue(req);
        let ticket = queue
            .begin_git_verification(&repo, &target, &merged)
            .unwrap();
        let passed = VerifyOutcome::Passed {
            commands: vec![VerifyCommand {
                command: "git cat-file -e HEAD:feature.txt".into(),
                passed: true,
            }],
        };
        assert!(matches!(
            queue.finish_verification(&ticket, passed.clone(), &merged, &target, 1),
            Err(MergeError::GitTreeVerificationUnavailable)
        ));
        assert!(queue.records().is_empty());
        let record = queue
            .finish_git_verification(&ticket, &repo, passed, &merged, &target, 2)
            .unwrap();
        assert!(record.is_bound());
        assert_eq!(record.combination, merged);
        assert_eq!(record.actual_ref, merged);
        assert_eq!(record.verified_on, target);
        assert!(queue.is_empty());
        assert!(matches!(
            queue.enqueue(request("later", &target, vec![claim])),
            EnqueueOutcome::Blocked { .. }
        ));

        let tree = git(&repo, &["rev-parse", &format!("{target}^{{tree}}")]);
        let forged = git(
            &repo,
            &[
                "commit-tree",
                &tree,
                "-p",
                &target,
                "-p",
                &candidate,
                "-m",
                "forged",
            ],
        );
        let mut forged_queue = MergeQueue::new("refs/heads/main");
        let mut forged_req = request("forged", &target, vec![]);
        forged_req.candidate.head_commit = candidate;
        forged_queue.enqueue(forged_req);
        let forged_ticket = forged_queue
            .begin_git_verification(&repo, &target, &forged)
            .unwrap();
        assert!(matches!(
            forged_queue.finish_git_verification(
                &forged_ticket,
                &repo,
                VerifyOutcome::Passed {
                    commands: vec![VerifyCommand {
                        command: "fixture-check".into(),
                        passed: true,
                    }],
                },
                &forged,
                &target,
                3,
            ),
            Err(MergeError::GitTreeVerificationUnavailable)
        ));
        assert!(forged_queue.records().is_empty());
        assert_eq!(
            forged_queue.head().unwrap().request.request_id,
            "req-forged"
        );
        assert!(matches!(
            forged_queue.finish_verification(
                &forged_ticket,
                VerifyOutcome::Failed {
                    reason: "tree mismatch".into()
                },
                &forged,
                &target,
                4,
            ),
            Err(MergeError::VerificationFailed { .. })
        ));
        assert!(forged_queue.is_empty());
    }

    #[test]
    fn git_combination_rejects_a_missing_parent_object() {
        use std::io::Write;
        use std::process::Stdio;
        let root = TempRoot::new("missing-parent");
        let repo = root.path.join("repo");
        let target = init_repo(&repo);
        let tree = git(&repo, &["rev-parse", "HEAD^{tree}"]);
        let missing = "1".repeat(target.len());
        let body = format!(
            "tree {tree}\nparent {target}\nparent {missing}\nauthor Test <test@bod.local> 1 +0000\ncommitter Test <test@bod.local> 1 +0000\n\nfixture\n"
        );
        let mut process = Command::new("git")
            .args(["hash-object", "-t", "commit", "-w", "--stdin"])
            .current_dir(&repo)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .spawn()
            .unwrap();
        process
            .stdin
            .take()
            .unwrap()
            .write_all(body.as_bytes())
            .unwrap();
        let output = process.wait_with_output().unwrap();
        assert!(output.status.success());
        let merged = String::from_utf8(output.stdout).unwrap().trim().to_string();
        let mut req = request("missing", &target, vec![]);
        req.candidate.head_commit = missing;
        let mut queue = MergeQueue::new("refs/heads/main");
        queue.enqueue(req);
        assert!(matches!(
            queue.begin_git_verification(&repo, &target, &merged),
            Err(MergeError::InvalidGitCombination { .. })
        ));
        assert!(queue.records().is_empty());
    }

    #[test]
    fn git_combination_does_not_fetch_missing_parent_from_promisor() {
        let root = TempRoot::new("promisor-parent");
        let repo = root.path.join("repo");
        let target = init_repo(&repo);
        git(&repo, &["checkout", "-q", "-b", "candidate"]);
        fs::write(repo.join("candidate.txt"), "candidate\n").unwrap();
        git(&repo, &["add", "candidate.txt"]);
        git(&repo, &["commit", "-q", "-m", "candidate"]);
        let candidate = git(&repo, &["rev-parse", "HEAD"]);
        let backup = root.path.join("promisor");
        git(
            &root.path,
            &[
                "clone",
                "-q",
                repo.to_str().unwrap(),
                backup.to_str().unwrap(),
            ],
        );
        let tree = git(&repo, &["rev-parse", "HEAD^{tree}"]);
        let merged = git(
            &repo,
            &[
                "commit-tree",
                &tree,
                "-p",
                &target,
                "-p",
                &candidate,
                "-m",
                "merge",
            ],
        );
        git(
            &repo,
            &["config", "remote.origin.url", backup.to_str().unwrap()],
        );
        git(&repo, &["config", "remote.origin.promisor", "true"]);
        git(&repo, &["config", "extensions.partialClone", "origin"]);
        let object = repo
            .join(".git/objects")
            .join(&candidate[..2])
            .join(&candidate[2..]);
        fs::remove_file(&object).expect("删除测试仓库中的候选对象");
        let mut req = request("promisor", &target, vec![]);
        req.candidate.head_commit = candidate.clone();
        let mut queue = MergeQueue::new("refs/heads/main");
        queue.enqueue(req);
        assert!(matches!(
            queue.begin_git_verification(&repo, &target, &merged),
            Err(MergeError::InvalidGitCombination { .. })
        ));
        assert!(!object.exists(), "只读检查不得补取缺失对象");
        assert!(queue.records().is_empty());
        // 证实备用仓库确实能提供该对象；此显式测试调用允许 Git 按需获取。
        assert_eq!(
            git(
                &repo,
                &[
                    "-c",
                    "protocol.file.allow=always",
                    "cat-file",
                    "-t",
                    &candidate
                ]
            ),
            "commit"
        );
    }

    #[test]
    fn merge_tree_check_distinguishes_clean_forged_and_conflict() {
        let root = TempRoot::new("merge-tree");
        let repo = root.path.join("repo");
        init_repo(&repo);
        git(&repo, &["checkout", "-q", "-b", "feature"]);
        fs::write(repo.join("candidate.txt"), "candidate\n").unwrap();
        git(&repo, &["add", "candidate.txt"]);
        git(&repo, &["commit", "-q", "-m", "candidate"]);
        let candidate = git(&repo, &["rev-parse", "HEAD"]);
        git(&repo, &["checkout", "-q", "main"]);
        fs::write(repo.join("target.txt"), "target\n").unwrap();
        git(&repo, &["add", "target.txt"]);
        git(&repo, &["commit", "-q", "-m", "target"]);
        let target = git(&repo, &["rev-parse", "HEAD"]);
        git(&repo, &["merge", "-q", "--no-ff", "-m", "merge", "feature"]);
        let merged = git(&repo, &["rev-parse", "HEAD"]);
        assert!(matches!(
            check_merge_tree(&repo, &merged).unwrap(),
            MergeTreeCheck::Matched { .. }
        ));
        let tree = git(&repo, &["rev-parse", &format!("{target}^{{tree}}")]);
        let forged = git(
            &repo,
            &[
                "commit-tree",
                &tree,
                "-p",
                &target,
                "-p",
                &candidate,
                "-m",
                "forged",
            ],
        );
        assert!(matches!(
            check_merge_tree(&repo, &forged).unwrap(),
            MergeTreeCheck::Mismatch { .. }
        ));
        git(&repo, &["checkout", "-q", "-b", "conflict"]);
        fs::write(repo.join("both.txt"), "candidate\n").unwrap();
        git(&repo, &["add", "both.txt"]);
        git(&repo, &["commit", "-q", "-m", "conflict-candidate"]);
        let conflict_candidate = git(&repo, &["rev-parse", "HEAD"]);
        git(&repo, &["checkout", "-q", "main"]);
        fs::write(repo.join("both.txt"), "target\n").unwrap();
        git(&repo, &["add", "both.txt"]);
        git(&repo, &["commit", "-q", "-m", "conflict-target"]);
        let conflict_target = git(&repo, &["rev-parse", "HEAD"]);
        let conflict_tree = git(
            &repo,
            &["rev-parse", &format!("{conflict_target}^{{tree}}")],
        );
        let conflicted = git(
            &repo,
            &[
                "commit-tree",
                &conflict_tree,
                "-p",
                &conflict_target,
                "-p",
                &conflict_candidate,
                "-m",
                "conflict",
            ],
        );
        assert!(matches!(
            check_merge_tree(&repo, &conflicted).unwrap(),
            MergeTreeCheck::Conflict
        ));
        assert_eq!(git(&repo, &["rev-parse", "HEAD"]), conflict_target);
    }

    /// 3.2：两个包改同一公共 schema → 后到的被契约冲突门拦下。
    #[test]
    fn second_writer_of_the_same_schema_is_blocked() {
        let mut queue = MergeQueue::new("refs/heads/main");
        let base = "c0";
        let claim = |attempt: &str| SharedClaim::new(SharedKind::ApiSchema, "quota.v2", attempt);
        assert!(matches!(
            queue.enqueue(request("a", base, vec![claim("attempt-a")])),
            EnqueueOutcome::Queued { .. }
        ));
        match queue.enqueue(request("b", base, vec![claim("attempt-b")])) {
            EnqueueOutcome::Blocked { conflicts } => {
                assert_eq!(conflicts.len(), 1);
                assert_eq!(conflicts[0].kind, SharedKind::ApiSchema);
                assert_eq!(conflicts[0].value, "quota.v2");
                assert!(conflicts[0].holders.contains(&"req-a".to_string()));
                assert!(conflicts[0].message.contains("责任者协调"));
            }
            other => panic!("应被拦下，实际 {other:?}"),
        }
        assert_eq!(queue.len(), 1, "被拦下的请求不进队列");
        assert_eq!(queue.blocked().len(), 1, "拦下要留记录，报告要点名");
    }

    /// 3.3：校验期间主干前进 → 旧结果作废，必须重建重验。
    #[test]
    fn target_moving_during_verification_invalidates_the_result() {
        let mut queue = MergeQueue::new("refs/heads/main");
        queue.enqueue(request("a", "c0", vec![]));
        let ticket = queue.begin_verification("c0").unwrap();
        assert_eq!(ticket.target_head, "c0");

        let err = queue
            .finish_verification(
                &ticket,
                VerifyOutcome::Passed {
                    commands: vec![VerifyCommand {
                        command: "cargo test".to_string(),
                        passed: true,
                    }],
                },
                &ticket.combination,
                "c1",
                10,
            )
            .unwrap_err();
        match err {
            MergeError::TargetMoved {
                ticket_target,
                current_target,
            } => {
                assert_eq!(ticket_target, "c0");
                assert_eq!(current_target, "c1");
            }
            other => panic!("应为目标前进，实际 {other:?}"),
        }
        assert!(queue.records().is_empty(), "旧组合不得留下接受记录");
        assert_eq!(queue.head().unwrap().state, EntryState::Queued);
        assert!(queue.needs_rebuild("c1"));

        // 在 c1 上重建：组合标识必须变，rebuilds 记 1。
        let rebuilt = queue.begin_verification("c1").unwrap();
        assert_ne!(rebuilt.combination, ticket.combination);
        assert_eq!(queue.head().unwrap().rebuilds, 1);
        let record = queue
            .finish_verification(
                &rebuilt,
                VerifyOutcome::Passed {
                    commands: vec![VerifyCommand {
                        command: "cargo test".to_string(),
                        passed: true,
                    }],
                },
                &rebuilt.combination,
                "c1",
                11,
            )
            .unwrap();
        assert!(record.is_bound());
        assert_eq!(record.verified_on, "c1");
        assert_eq!(record.rebuilds, 1);
    }

    /// 3.4：证据与实际更新的 ref 不一致 → 拒绝接受。
    #[test]
    fn evidence_must_match_the_ref_that_was_actually_updated() {
        let mut queue = MergeQueue::new("refs/heads/main");
        queue.enqueue(request("a", "c0", vec![]));
        let ticket = queue.begin_verification("c0").unwrap();
        let err = queue
            .finish_verification(
                &ticket,
                VerifyOutcome::Passed {
                    commands: vec![VerifyCommand {
                        command: "cargo test".to_string(),
                        passed: true,
                    }],
                },
                "merge-someone-else",
                "c0",
                12,
            )
            .unwrap_err();
        assert!(
            matches!(err, MergeError::EvidenceMismatch { .. }),
            "实际 {err:?}"
        );
        assert!(queue.records().is_empty(), "证据不符不得写入接受记录");
        assert!(queue.is_empty(), "被拒候选应移出队列");
        assert_eq!(queue.rejected().len(), 1);
        assert!(queue.rejected()[0].1.contains("不一致"));
    }

    /// 验证失败 → 拒绝，且共享资源不被占用。
    #[test]
    fn failed_verification_rejects_and_does_not_occupy_the_schema() {
        let mut queue = MergeQueue::new("refs/heads/main");
        let claim = SharedClaim::new(SharedKind::ApiSchema, "quota.v2", "attempt-a");
        queue.enqueue(request("a", "c0", vec![claim.clone()]));
        let ticket = queue.begin_verification("c0").unwrap();
        let err = queue
            .finish_verification(
                &ticket,
                VerifyOutcome::Failed {
                    reason: "contract test failed".to_string(),
                },
                "whatever",
                "c0",
                13,
            )
            .unwrap_err();
        assert!(matches!(err, MergeError::VerificationFailed { .. }));
        assert!(queue.is_empty());
        // 后来者可以正常占用，因为失败的候选没有转成"已接受占用"。
        assert!(matches!(
            queue.enqueue(request("b", "c0", vec![claim])),
            EnqueueOutcome::Queued { .. }
        ));
    }

    /// 3.1/3.3：串行——不许插队核销别人的票据。
    #[test]
    fn queue_is_strictly_serial() {
        let mut queue = MergeQueue::new("refs/heads/main");
        queue.enqueue(request("a", "c0", vec![]));
        queue.enqueue(request("b", "c0", vec![]));
        let ticket_a = queue.begin_verification("c0").unwrap();

        // 先用 a 的票据把 a 核销掉，再核销 b。
        queue
            .finish_verification(
                &ticket_a,
                VerifyOutcome::Passed {
                    commands: vec![VerifyCommand {
                        command: "check".into(),
                        passed: true,
                    }],
                },
                &ticket_a.combination,
                "c0",
                14,
            )
            .unwrap();
        assert_eq!(queue.head().unwrap().request.request_id, "req-b");

        // 拿旧票据再核销 (a) 会失败：a 已不在队列。
        let err = queue
            .finish_verification(
                &ticket_a,
                VerifyOutcome::Passed { commands: vec![] },
                &ticket_a.combination,
                "c0",
                15,
            )
            .unwrap_err();
        assert!(matches!(err, MergeError::NotAtHead { .. }), "实际 {err:?}");
    }

    #[test]
    fn declared_pass_cannot_hide_missing_or_failed_verification() {
        for commands in [
            vec![],
            vec![VerifyCommand {
                command: " ".into(),
                passed: true,
            }],
            vec![VerifyCommand {
                command: "test".into(),
                passed: false,
            }],
        ] {
            let mut queue = MergeQueue::new("refs/heads/main");
            queue.enqueue(request("bad", "c0", vec![]));
            let ticket = queue.begin_verification("c0").unwrap();
            let result = queue.finish_verification(
                &ticket,
                VerifyOutcome::Passed { commands },
                &ticket.combination,
                "c0",
                1,
            );
            assert!(matches!(result, Err(MergeError::VerificationFailed { .. })));
            assert!(queue.records().is_empty());
            assert_eq!(queue.rejected().len(), 1);
        }
    }

    /// G-29：worktree/clone 只能算协作隔离，声明成 sandboxed 要降级并留痕。
    #[test]
    fn worktree_is_collaborative_isolation_even_if_declared_sandboxed() {
        let declaration = IsolationDeclaration {
            adapter: "local-process".to_string(),
            declared: IsolationLevel::Strong,
            provider: IsolationProvider::Worktree,
        };
        let verdict = resolve_isolation(&declaration);
        assert_eq!(verdict.effective, IsolationLevel::Collaborative);
        let note = verdict.note.expect("降级必须留痕");
        assert!(note.contains("G-29"), "实际 {note}");
        assert!(note.contains("协作隔离"));

        // 容器提供方才配得上 Strong。
        let container = IsolationDeclaration {
            adapter: "runner-container".to_string(),
            declared: IsolationLevel::Strong,
            provider: IsolationProvider::Container,
        };
        let verdict = resolve_isolation(&container);
        assert_eq!(verdict.effective, IsolationLevel::Strong);
        assert!(verdict.note.is_none());

        // 老老实实声明协作隔离的，不算降级，不写 note。
        let honest = IsolationDeclaration {
            adapter: "worktree-adapter".to_string(),
            declared: IsolationLevel::Collaborative,
            provider: IsolationProvider::Worktree,
        };
        assert!(resolve_isolation(&honest).note.is_none());
        assert_eq!(DEFAULT_WRITE_LIMITS.len(), 4);
    }
}
