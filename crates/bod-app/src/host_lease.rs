//! 写宿主锁文件与 running epoch（切片 1 / ADR-0011，design D1）。
//!
//! 同一 Company 库在打开可写连接之前必须取得独占写锁。锁是操作系统句柄：
//! 进程退出内核即释放。世代落在 `host_runtime`，禁止回退。
//!
//! 僵死接管（任务 1.3）：OS 锁到手之后读锁文件里的旧身份，存活判定是
//! **pid 仍在且启动时间吻合**。PID 被复用时启动时间对不上，按僵死接管并推进 epoch。
//!
//! 活进程持锁由 OS 锁挡住。同进程二次 `try_lock` 另有进程内登记表，理由**不是**
//! 「Unix `flock` 会放行第二把锁」——Linux/BSD 按 open file description 互斥，
//! 第二个 `open` 再 `flock` 会被拒。理由是平台不一致：NFS 与 Solaris 把 `flock`
//! 模拟成 per-process 记录锁，同一进程第二把会成功。登记表把这一半差异吃掉，
//! 于是调用方无论挂在什么文件系统上都只看到 `BOD_HOST_ALREADY_RUNNING`，
//! 重复打开也挡在 `open` 之前。

use crate::config::BodConfig;
use crate::store::host::HostRuntimeRow;
use crate::store::{SqliteStore, StoreError};
use std::collections::HashSet;
use std::fs::File;
use std::io::{self, Read, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};
use std::sync::{Mutex, OnceLock};
use std::time::{SystemTime, UNIX_EPOCH};

pub use crate::store::host::HostRuntimeRow as HostRuntime;

/// 锁文件正文的首行，缺它或版本对不上视为不可信，不补默认值。
const LOCK_HEADER: &str = "# bod write lock v1";

/// 业务写入找不到写宿主、或第二写者被拒时的稳定码。
pub const ALREADY_RUNNING: &str = "BOD_HOST_ALREADY_RUNNING";

#[derive(Debug)]
pub enum HostLeaseError {
    /// 锁已被另一活进程持有。
    AlreadyRunning,
    /// 公司 ID 为空：一文件一公司，认领必须指名。
    CompanyRequired,
    /// 锁路径是符号链接，或库路径推不出文件名。
    PathEscape {
        path: String,
    },
    /// 锁文件在，但字段缺、类型错或含换行。
    InvalidLockFile {
        path: String,
    },
    Io(io::Error),
    Store(StoreError),
}

impl HostLeaseError {
    pub fn as_code(&self) -> &'static str {
        match self {
            Self::AlreadyRunning => ALREADY_RUNNING,
            Self::CompanyRequired => "BOD_HOST_COMPANY_REQUIRED",
            Self::PathEscape { .. } => "BOD_HOST_LOCK_PATH_ESCAPE",
            Self::InvalidLockFile { .. } => "BOD_HOST_LOCK_INVALID",
            Self::Io(_) => "BOD_HOST_LOCK_IO",
            Self::Store(_) => "BOD_HOST_RUNTIME_STORE",
        }
    }
}

impl std::fmt::Display for HostLeaseError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::AlreadyRunning => write!(f, "写宿主已在运行"),
            Self::CompanyRequired => write!(f, "认领写宿主需要非空的 company_id"),
            Self::PathEscape { path } => write!(f, "写锁路径不合法: {path}"),
            Self::InvalidLockFile { path } => write!(f, "写锁文件不可信: {path}"),
            Self::Io(err) => write!(f, "写锁 IO 失败: {err}"),
            Self::Store(err) => write!(f, "写宿主世代登记失败: {err}"),
        }
    }
}

impl std::error::Error for HostLeaseError {}

impl From<io::Error> for HostLeaseError {
    fn from(value: io::Error) -> Self {
        if is_busy(&value) {
            Self::AlreadyRunning
        } else {
            Self::Io(value)
        }
    }
}

impl From<StoreError> for HostLeaseError {
    fn from(value: StoreError) -> Self {
        Self::Store(value)
    }
}

/// 锁文件里的持有者身份。四个字段缺一即不可信。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LockIdentity {
    pub pid: u32,
    pub instance_id: String,
    pub acquired_at_ms: i64,
    pub started_at_ms: i64,
}

impl LockIdentity {
    fn for_this_process(acquired_at_ms: i64) -> Self {
        let pid = std::process::id();
        let started_at_ms = process_started_at_ms(pid).unwrap_or(acquired_at_ms);
        Self {
            pid,
            instance_id: new_instance_id(pid, acquired_at_ms, started_at_ms),
            acquired_at_ms,
            started_at_ms,
        }
    }

    fn render(&self) -> String {
        format!(
            "{LOCK_HEADER}\npid={}\ninstance_id={}\nacquired_at_ms={}\nstarted_at_ms={}\n",
            self.pid, self.instance_id, self.acquired_at_ms, self.started_at_ms
        )
    }

    fn parse(text: &str) -> Option<Self> {
        let mut lines = text.lines();
        let header = lines.next()?.trim();
        if header != LOCK_HEADER {
            return None;
        }
        let mut pid = None;
        let mut instance_id = None;
        let mut acquired_at_ms = None;
        let mut started_at_ms = None;
        for line in lines {
            let line = line.trim();
            if line.is_empty() || line.starts_with('#') {
                continue;
            }
            let (key, value) = line.split_once('=')?;
            let value = value.trim();
            if value.is_empty() || value.contains('\n') {
                return None;
            }
            match key.trim() {
                "pid" => pid = value.parse::<u32>().ok().filter(|id| *id != 0),
                "instance_id" => instance_id = Some(value.to_string()),
                "acquired_at_ms" => acquired_at_ms = value.parse::<i64>().ok(),
                "started_at_ms" => started_at_ms = value.parse::<i64>().ok(),
                _ => {}
            }
        }
        Some(Self {
            pid: pid?,
            instance_id: instance_id?,
            acquired_at_ms: acquired_at_ms?,
            started_at_ms: started_at_ms?,
        })
    }
}

/// 独占写锁。Drop（或进程退出）时内核释放。
#[derive(Debug)]
pub struct WriteLock {
    /// 持有期内保持打开：关掉句柄即释放 OS 锁。
    #[allow(dead_code)]
    file: File,
    path: PathBuf,
}

impl WriteLock {
    pub fn path(&self) -> &Path {
        &self.path
    }

    fn write_identity(&mut self, identity: &LockIdentity) -> io::Result<()> {
        self.file.seek(SeekFrom::Start(0))?;
        self.file.set_len(0)?;
        self.file.write_all(identity.render().as_bytes())?;
        self.file.sync_all()?;
        Ok(())
    }

    fn read_identity(&mut self) -> Result<LockIdentity, HostLeaseError> {
        self.file.seek(SeekFrom::Start(0))?;
        let mut text = String::new();
        self.file.read_to_string(&mut text)?;
        LockIdentity::parse(&text).ok_or_else(|| HostLeaseError::InvalidLockFile {
            path: self.path.display().to_string(),
        })
    }

    /// 空文件或写到一半的正文都不当活持有者，避免崩溃留下的半截锁挡住接管。
    fn read_leftover(&mut self) -> Result<Option<LockIdentity>, HostLeaseError> {
        self.file.seek(SeekFrom::Start(0))?;
        let mut text = String::new();
        self.file.read_to_string(&mut text)?;
        if text.trim().is_empty() {
            return Ok(None);
        }
        Ok(LockIdentity::parse(&text))
    }
}

impl Drop for WriteLock {
    fn drop(&mut self) {
        unregister_held_lock(&self.path);
    }
}

/// 已取得写锁并完成世代登记的宿主。
///
/// 字段声明顺序约束 Drop：先关 `store`（可写连接），再放 `lock`。
/// `runtime` 是纯数据，放最后最先析构，无副作用。
pub struct WriteHost {
    lock: WriteLock,
    pub store: SqliteStore,
    pub runtime: HostRuntimeRow,
    identity: LockIdentity,
}

impl std::fmt::Debug for WriteHost {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("WriteHost")
            .field("lock", &self.lock.path)
            .field("runtime", &self.runtime)
            .field("identity", &self.identity)
            .finish_non_exhaustive()
    }
}

impl WriteHost {
    pub fn lock_path(&self) -> &Path {
        self.lock.path()
    }

    pub fn identity(&self) -> &LockIdentity {
        &self.identity
    }

    /// 从已持有的锁句柄重读正文。Windows 独占共享模式下不能再打开同一路径。
    pub fn identity_from_lock_file(&mut self) -> Result<LockIdentity, HostLeaseError> {
        self.lock.read_identity()
    }

    /// 把锁与可写库分开交给调用方。`bod serve` 必须继续持有 `lock` 直到进程退出。
    pub fn into_parts(self) -> WriteHostParts {
        WriteHostParts {
            lock: self.lock,
            store: self.store,
            runtime: self.runtime,
            identity: self.identity,
        }
    }

    /// 经本写宿主登记或停用项目成员（切片 1 / 2.1）。
    /// HTTP 路由在 3.x，CLI 在 5.3；这里是写进程上的生产调用点。
    pub fn apply_project_membership(
        &mut self,
        command: crate::membership::MembershipCommand<'_>,
    ) -> Result<crate::membership::MembershipOutcome, crate::store::StoreError> {
        crate::membership::apply(&mut self.store, command)
    }

    /// 经本写宿主登记或停用发布操作人（切片 1 / 2.2）。
    /// HTTP 路由在 3.x，CLI 在 5.3；这里是写进程上的生产调用点。
    pub fn apply_release_operator(
        &mut self,
        command: crate::release_operator::ReleaseOperatorCommand<'_>,
    ) -> Result<crate::release_operator::ReleaseOperatorOutcome, crate::store::StoreError> {
        crate::release_operator::apply(&mut self.store, command)
    }

    /// 经本写宿主导入来源（切片 1 / 2.3）。先 `access_record(Submit)`。
    pub fn import_delivery_source(
        &mut self,
        actor: &crate::authorization::Principal,
        command: &crate::delivery_source::ImportSourceCommand,
        now_ms: i64,
    ) -> Result<crate::delivery_source::ImportOutcome, crate::store::StoreError> {
        crate::delivery_write::import_source(&mut self.store, actor, command, now_ms)
    }

    /// 经本写宿主追加关联（切片 1 / 2.3）。不可见与不存在同为 `BOD_NOT_FOUND`。
    pub fn append_delivery_link(
        &mut self,
        actor: &crate::authorization::Principal,
        command: &crate::delivery_link::AppendLinkCommand,
        now_ms: i64,
    ) -> Result<crate::delivery_link::LinkOutcome, crate::store::StoreError> {
        crate::delivery_write::append_link(&mut self.store, actor, command, now_ms)
    }

    /// 经本写宿主登记观察（切片 1 / 2.3）。
    pub fn record_delivery_observation(
        &mut self,
        actor: &crate::authorization::Principal,
        command: &crate::delivery_observation::RecordObservationCommand,
        now_ms: i64,
    ) -> Result<crate::delivery_observation::RecordObservationOutcome, crate::store::StoreError>
    {
        crate::delivery_write::record_observation(&mut self.store, actor, command, now_ms)
    }

    /// 经本写宿主保存草稿（切片 1 / 2.3）。不外发。
    pub fn create_delivery_draft(
        &mut self,
        actor: &crate::authorization::Principal,
        command: &crate::delivery_draft::CreateDraftCommand,
        now_ms: i64,
    ) -> Result<crate::delivery_draft::CreateDraftOutcome, crate::store::StoreError> {
        crate::delivery_write::create_draft(&mut self.store, actor, command, now_ms)
    }

    /// 经本写宿主受理发送意图（切片 1 / 3.1）。不调用渠道。
    pub fn send_delivery_draft(
        &mut self,
        actor: &crate::authorization::Principal,
        command: &crate::delivery_send::SendDraftCommand,
        now_ms: i64,
    ) -> Result<crate::delivery_send::SendDraftOutcome, crate::store::StoreError> {
        crate::delivery_write::send_draft(&mut self.store, actor, command, now_ms)
    }

    /// 经本写宿主追加更正（切片 1 / 3.5）。不改写原答复。
    pub fn create_delivery_correction(
        &mut self,
        actor: &crate::authorization::Principal,
        command: &crate::delivery_correction::CreateCorrectionCommand,
        now_ms: i64,
    ) -> Result<crate::delivery_correction::CreateCorrectionOutcome, crate::store::StoreError> {
        crate::delivery_write::create_correction(&mut self.store, actor, command, now_ms)
    }
}

/// `WriteHost` 拆开后的部件。调用方负责：先关 `store`，再放 `lock`。
pub struct WriteHostParts {
    pub lock: WriteLock,
    pub store: SqliteStore,
    pub runtime: HostRuntimeRow,
    pub identity: LockIdentity,
}

/// 与业务库同目录的写锁路径：`<stem>.bod-write.lock`。
pub fn lock_path_for(db_path: &Path) -> Result<PathBuf, HostLeaseError> {
    let stem = db_path
        .file_stem()
        .ok_or_else(|| HostLeaseError::PathEscape {
            path: db_path.display().to_string(),
        })?;
    if stem.is_empty() {
        return Err(HostLeaseError::PathEscape {
            path: db_path.display().to_string(),
        });
    }
    let mut file_name = stem.to_os_string();
    file_name.push(".bod-write.lock");
    Ok(db_path.with_file_name(file_name))
}

/// 非阻塞独占锁。已被持有则 `AlreadyRunning`。
pub fn try_lock(db_path: &Path) -> Result<WriteLock, HostLeaseError> {
    let path = lock_path_for(db_path)?;
    if path
        .symlink_metadata()
        .map(|meta| meta.file_type().is_symlink())
        .unwrap_or(false)
    {
        return Err(HostLeaseError::PathEscape {
            path: path.display().to_string(),
        });
    }
    if let Some(parent) = db_path.parent() {
        std::fs::create_dir_all(parent)?;
    }
    let mut held = held_lock_paths();
    if held.contains(&path) {
        return Err(HostLeaseError::AlreadyRunning);
    }
    let file = sys::try_lock_file(&path)?;
    held.insert(path.clone());
    Ok(WriteLock { file, path })
}

/// 先取写锁，再打开可写库，再登记 epoch。不改 `SqliteStore::open` 本身。
///
/// OS 锁到手之后才读旧身份：活着的原写者（pid **且** 启动时间吻合）拒绝接管，
/// 不打开库、不推进 epoch。进程已死或 PID 复用则重写身份并 epoch+1。
pub fn claim_write_host(
    db_path: &Path,
    company_id: &str,
    config: &BodConfig,
) -> Result<WriteHost, HostLeaseError> {
    if company_id.trim().is_empty() {
        return Err(HostLeaseError::CompanyRequired);
    }
    let mut lock = try_lock(db_path)?;
    if leftover_blocks_takeover(&mut lock)? {
        return Err(HostLeaseError::AlreadyRunning);
    }
    let identity = LockIdentity::for_this_process(now_ms());
    lock.write_identity(&identity)?;
    let mut store = SqliteStore::open(db_path, config)?;
    let runtime = {
        let uow = store.transaction()?;
        let row =
            uow.claim_host_runtime(company_id, &identity.instance_id, identity.acquired_at_ms)?;
        uow.commit()?;
        row
    };
    Ok(WriteHost {
        lock,
        store,
        runtime,
        identity,
    })
}

fn held_lock_paths() -> std::sync::MutexGuard<'static, HashSet<PathBuf>> {
    static HELD: OnceLock<Mutex<HashSet<PathBuf>>> = OnceLock::new();
    HELD.get_or_init(|| Mutex::new(HashSet::new()))
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
}

fn unregister_held_lock(path: &Path) {
    held_lock_paths().remove(path);
}

/// 锁文件指向仍在运行的**另一**进程时挡住接管。
///
/// 本进程的 pid 出现在旧身份里，只可能是释放后又认领：登记表已在 `try_lock`
/// 里挡住「还持着第一把锁」的同进程二次打开，这里放行回收。
fn leftover_blocks_takeover(lock: &mut WriteLock) -> Result<bool, HostLeaseError> {
    let Some(old) = lock.read_leftover()? else {
        return Ok(false);
    };
    if !holder_is_live(&old) {
        return Ok(false);
    }
    Ok(old.pid != std::process::id())
}

/// 原写者仍在：pid 活着，且启动时间与锁文件逐字相同。缺任一项都不是原写者。
fn holder_is_live(identity: &LockIdentity) -> bool {
    if !pid_alive(identity.pid) {
        return false;
    }
    match process_started_at_ms(identity.pid) {
        Some(observed) => observed == identity.started_at_ms,
        // 读不到启动时间就不能证明是原写者。pid 号现在有人用，可能是复用。
        None => false,
    }
}

fn is_busy(err: &io::Error) -> bool {
    matches!(
        err.kind(),
        io::ErrorKind::WouldBlock | io::ErrorKind::ResourceBusy
    ) || matches!(err.raw_os_error(), Some(11 | 16 | 32 | 33 | 35))
}

fn now_ms() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|duration| duration.as_millis() as i64)
        .unwrap_or(0)
}

fn new_instance_id(pid: u32, acquired_at_ms: i64, started_at_ms: i64) -> String {
    use std::collections::hash_map::RandomState;
    use std::hash::{BuildHasher, Hasher};
    let mut hasher = RandomState::new().build_hasher();
    hasher.write(b"host-lease");
    hasher.write_u32(pid);
    hasher.write_i64(acquired_at_ms);
    hasher.write_i64(started_at_ms);
    hasher.write_u128(
        SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|value| value.as_nanos())
            .unwrap_or(0),
    );
    format!("host-{:016x}", hasher.finish())
}

#[cfg(windows)]
mod sys {
    use std::fs::{File, OpenOptions};
    use std::io;
    use std::os::windows::fs::OpenOptionsExt;
    use std::path::Path;

    pub fn try_lock_file(path: &Path) -> io::Result<File> {
        OpenOptions::new()
            .read(true)
            .write(true)
            .create(true)
            .truncate(false)
            .share_mode(0)
            .open(path)
    }
}

#[cfg(unix)]
mod sys {
    use std::fs::{File, OpenOptions};
    use std::io;
    use std::os::unix::io::AsRawFd;
    use std::path::Path;

    const LOCK_EX: i32 = 2;
    const LOCK_NB: i32 = 4;

    pub fn try_lock_file(path: &Path) -> io::Result<File> {
        let file = OpenOptions::new()
            .read(true)
            .write(true)
            .create(true)
            .truncate(false)
            .open(path)?;
        // SAFETY: `file` owns the fd for the whole call; flock does not retain it.
        let rc = unsafe { flock(file.as_raw_fd(), LOCK_EX | LOCK_NB) };
        if rc != 0 {
            return Err(io::Error::last_os_error());
        }
        Ok(file)
    }

    unsafe extern "C" {
        fn flock(fd: i32, operation: i32) -> i32;
    }
}

#[cfg(not(any(unix, windows)))]
compile_error!("host write lock requires unix or windows");

#[cfg(windows)]
fn process_started_at_ms(pid: u32) -> Option<i64> {
    use windows_sys::Win32::Foundation::{CloseHandle, FILETIME, HANDLE};
    use windows_sys::Win32::System::Threading::{
        GetCurrentProcess, GetProcessTimes, OpenProcess, PROCESS_QUERY_LIMITED_INFORMATION,
    };

    // SAFETY: OpenProcess/GetCurrentProcess 返回的句柄只在本函数内使用；
    // 当前进程的伪句柄不关闭。GetProcessTimes 的四个 FILETIME 都指向已初始化缓冲。
    unsafe {
        let current = std::process::id();
        let handle: HANDLE = if pid == current {
            GetCurrentProcess()
        } else {
            OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid)
        };
        if handle.is_null() {
            return None;
        }
        let mut creation = FILETIME {
            dwLowDateTime: 0,
            dwHighDateTime: 0,
        };
        let mut exit = creation;
        let mut kernel = creation;
        let mut user = creation;
        let ok = GetProcessTimes(handle, &mut creation, &mut exit, &mut kernel, &mut user);
        if pid != current {
            CloseHandle(handle);
        }
        if ok == 0 {
            return None;
        }
        filetime_to_unix_ms(creation)
    }
}

#[cfg(windows)]
fn filetime_to_unix_ms(ft: windows_sys::Win32::Foundation::FILETIME) -> Option<i64> {
    let ticks = (u64::from(ft.dwHighDateTime) << 32) | u64::from(ft.dwLowDateTime);
    const EPOCH_DIFF: u64 = 116444736000000000;
    let unix_100ns = ticks.checked_sub(EPOCH_DIFF)?;
    Some((unix_100ns / 10_000) as i64)
}

#[cfg(target_os = "linux")]
fn process_started_at_ms(pid: u32) -> Option<i64> {
    let stat = std::fs::read_to_string(format!("/proc/{pid}/stat")).ok()?;
    let rest = stat.rsplit_once(')')?.1;
    let start_ticks: i64 = rest.split_whitespace().nth(19)?.parse().ok()?;
    let btime = linux_btime_seconds()?;
    let hz = clock_ticks_per_second();
    Some(
        btime
            .saturating_mul(1000)
            .saturating_add(start_ticks.saturating_mul(1000) / hz),
    )
}

#[cfg(target_os = "linux")]
fn linux_btime_seconds() -> Option<i64> {
    let stat = std::fs::read_to_string("/proc/stat").ok()?;
    for line in stat.lines() {
        if let Some(rest) = line.strip_prefix("btime ") {
            return rest.trim().parse().ok();
        }
    }
    None
}

#[cfg(target_os = "linux")]
fn clock_ticks_per_second() -> i64 {
    // SAFETY: sysconf(_SC_CLK_TCK) 无前置条件；失败时回落到 Linux 常见值 100。
    let hz = unsafe { sysconf(2) };
    if hz > 0 { hz } else { 100 }
}

#[cfg(target_os = "linux")]
unsafe extern "C" {
    fn sysconf(name: i32) -> i64;
}

#[cfg(all(unix, not(target_os = "linux")))]
fn process_started_at_ms(_pid: u32) -> Option<i64> {
    None
}

/// 与 `durable_process` 同一套口径：Linux 看 `/proc/<pid>/stat` 的状态位
/// （Z/X/x 为死，僵尸不算活着）；Windows 用 `OpenProcess` + `GetExitCodeProcess`。
/// 宿主锁不能依赖执行端适配器，所以算法在此复述，两边改存活判定时必须一起看。
#[cfg(windows)]
fn pid_alive(pid: u32) -> bool {
    use windows_sys::Win32::Foundation::{CloseHandle, HANDLE};
    use windows_sys::Win32::System::Threading::{
        GetExitCodeProcess, OpenProcess, PROCESS_QUERY_LIMITED_INFORMATION,
    };

    if pid == 0 {
        return false;
    }
    if pid == std::process::id() {
        return true;
    }
    const STILL_ACTIVE: u32 = 259;
    // SAFETY: OpenProcess 返回的句柄只在本函数内使用，随后 CloseHandle。
    // GetExitCodeProcess 写入已初始化的 u32。
    unsafe {
        let handle: HANDLE = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid);
        if handle.is_null() {
            return false;
        }
        let mut code = 0u32;
        let ok = GetExitCodeProcess(handle, &mut code);
        CloseHandle(handle);
        ok != 0 && code == STILL_ACTIVE
    }
}

/// `/proc/<pid>/stat` 的 `comm` 可含空格与括号，取最后一个 `)` 之后的状态位。
#[cfg_attr(not(target_os = "linux"), allow(dead_code))]
fn proc_stat_reports_dead(stat: &str) -> Option<bool> {
    let rest = stat.rsplit_once(')')?.1;
    let state = rest.trim_start().chars().next()?;
    Some(matches!(state, 'Z' | 'X' | 'x'))
}

#[cfg(unix)]
fn kill_zero(pid: u32) -> bool {
    if pid == 0 {
        return false;
    }
    // SAFETY: kill(pid, 0) 只探测，不投递信号；pid 已排除 0。
    unsafe { kill(pid as i32, 0) == 0 }
}

#[cfg(unix)]
unsafe extern "C" {
    fn kill(pid: i32, sig: i32) -> i32;
}

#[cfg(target_os = "linux")]
fn pid_alive(pid: u32) -> bool {
    if pid == 0 {
        return false;
    }
    match std::fs::read_to_string(format!("/proc/{pid}/stat")) {
        Ok(stat) => match proc_stat_reports_dead(&stat) {
            Some(dead) => !dead,
            None => kill_zero(pid),
        },
        Err(error) if error.kind() == io::ErrorKind::NotFound => false,
        Err(_) => kill_zero(pid),
    }
}

#[cfg(all(unix, not(target_os = "linux")))]
fn pid_alive(pid: u32) -> bool {
    kill_zero(pid)
}

#[cfg(not(any(windows, unix)))]
fn pid_alive(_pid: u32) -> bool {
    false
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::BodConfig;

    struct TempRoot(PathBuf);

    impl TempRoot {
        fn create(tag: &str) -> Self {
            let seq = SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .map(|value| value.as_nanos())
                .unwrap_or(0);
            let path = std::env::temp_dir()
                .join(format!("bod-host-lease-{tag}-{}-{seq}", std::process::id()));
            std::fs::create_dir_all(&path).unwrap();
            Self(path)
        }

        fn db(&self) -> PathBuf {
            self.0.join("bod.sqlite")
        }
    }

    impl Drop for TempRoot {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    fn config() -> BodConfig {
        BodConfig::default()
    }

    #[test]
    fn opening_an_existing_database_claims_epoch_one() {
        let root = TempRoot::create("epoch-one");
        let db = root.db();
        drop(SqliteStore::open(&db, &config()).unwrap());
        assert!(
            SqliteStore::open(&db, &config())
                .unwrap()
                .load_host_runtime("company-default")
                .unwrap()
                .is_none(),
            "仅打开旧库不得自行认领写宿主"
        );

        let host = claim_write_host(&db, "company-default", &config()).unwrap();
        assert_eq!(host.runtime.epoch, 1);
        assert_eq!(host.runtime.company_id, "company-default");
        let lock_path = lock_path_for(&db).unwrap();
        assert_eq!(lock_path, root.0.join("bod.bod-write.lock"));
        assert!(lock_path.is_file(), "认领后锁文件必须存在");
        let identity = host.identity().clone();
        assert_eq!(identity.instance_id, host.runtime.instance_id);
        assert_eq!(identity.pid, std::process::id());
        let mut host = host;
        let from_file = host.identity_from_lock_file().unwrap();
        assert_eq!(from_file, identity);
        let loaded = host
            .store
            .load_host_runtime("company-default")
            .unwrap()
            .expect("host_runtime 应有一行");
        assert_eq!(loaded, host.runtime);
    }

    #[test]
    fn migration_057_is_replayable() {
        let sql = include_str!("../migrations/057_host_runtime.sql");
        let conn = rusqlite::Connection::open_in_memory().unwrap();
        conn.execute_batch(sql).expect("第一次应用 057");
        conn.execute_batch(sql).expect("第二次应用 057 必须成功");
        let store = SqliteStore::in_memory(&config()).unwrap();
        store
            .execute_batch_for_test(sql)
            .expect("已随 open 应用过的库再跑 057 必须成功");
    }

    #[test]
    fn epoch_decrease_is_rejected_and_row_unchanged() {
        let store = SqliteStore::in_memory(&config()).unwrap();
        store
            .execute_batch_for_test(
                "INSERT INTO host_runtime (company_id, epoch, instance_id, acquired_at_ms)
                 VALUES ('company-default', 1, 'host-first', 10)",
            )
            .unwrap();

        let decreased = store
            .execute_batch_for_test(
                "UPDATE host_runtime SET epoch = 0 WHERE company_id = 'company-default'",
            )
            .unwrap_err()
            .to_string();
        assert!(
            decreased.contains("host runtime epoch cannot decrease"),
            "回退应被 trigger 拒绝，实际 {decreased}"
        );

        let same = store
            .execute_batch_for_test(
                "UPDATE host_runtime SET epoch = 1 WHERE company_id = 'company-default'",
            )
            .unwrap_err()
            .to_string();
        assert!(
            same.contains("host runtime epoch cannot decrease"),
            "等值 UPDATE 也是回退，实际 {same}"
        );

        let skipped = store
            .execute_batch_for_test(
                "INSERT INTO host_runtime (company_id, epoch, instance_id, acquired_at_ms)
                 VALUES ('other', 2, 'host-skip', 10)",
            )
            .unwrap_err()
            .to_string();
        assert!(
            skipped.contains("host runtime first epoch must be 1"),
            "首次插入必须是 1，实际 {skipped}"
        );

        let deleted = store
            .execute_batch_for_test("DELETE FROM host_runtime WHERE company_id = 'company-default'")
            .unwrap_err()
            .to_string();
        assert!(
            deleted.contains("host runtime row cannot be deleted"),
            "删行应被拒绝，实际 {deleted}"
        );

        let row = store
            .load_host_runtime("company-default")
            .unwrap()
            .expect("原行仍在");
        assert_eq!(row.epoch, 1);
        assert_eq!(row.instance_id, "host-first");
        assert_eq!(row.acquired_at_ms, 10);
    }

    #[test]
    fn second_exclusive_lock_is_busy() {
        let root = TempRoot::create("busy");
        let db = root.db();
        let held = try_lock(&db).unwrap();
        let err = try_lock(&db).unwrap_err();
        assert_eq!(err.as_code(), ALREADY_RUNNING);
        drop(held);
        try_lock(&db).unwrap();
    }

    #[test]
    fn releasing_the_lock_advances_epoch_on_the_next_claim() {
        let root = TempRoot::create("epoch-two");
        let db = root.db();
        drop(SqliteStore::open(&db, &config()).unwrap());
        {
            let host = claim_write_host(&db, "company-default", &config()).unwrap();
            assert_eq!(host.runtime.epoch, 1);
        }
        let host = claim_write_host(&db, "company-default", &config()).unwrap();
        assert_eq!(host.runtime.epoch, 2);
        assert_eq!(
            host.store
                .load_host_runtime("company-default")
                .unwrap()
                .unwrap()
                .epoch,
            2
        );
    }

    #[test]
    fn empty_company_is_refused_before_any_lock() {
        let root = TempRoot::create("no-company");
        let db = root.db();
        let err = claim_write_host(&db, "  ", &config()).unwrap_err();
        assert_eq!(err.as_code(), "BOD_HOST_COMPANY_REQUIRED");
        assert!(!lock_path_for(&db).unwrap().exists());
    }

    #[test]
    fn live_holder_in_this_process_is_refused_and_epoch_stays() {
        let root = TempRoot::create("live-self");
        let db = root.db();
        drop(SqliteStore::open(&db, &config()).unwrap());
        let host = claim_write_host(&db, "company-default", &config()).unwrap();
        assert_eq!(host.runtime.epoch, 1);
        let err = claim_write_host(&db, "company-default", &config()).unwrap_err();
        assert_eq!(err.as_code(), ALREADY_RUNNING);
        let loaded = host
            .store
            .load_host_runtime("company-default")
            .unwrap()
            .expect("原写者行仍在");
        assert_eq!(loaded.epoch, 1);
        assert_eq!(loaded.instance_id, host.runtime.instance_id);
    }

    #[test]
    fn dead_holder_identity_is_taken_over() {
        let root = TempRoot::create("dead-pid");
        let db = root.db();
        drop(SqliteStore::open(&db, &config()).unwrap());
        let first = claim_write_host(&db, "company-default", &config()).unwrap();
        assert_eq!(first.runtime.epoch, 1);
        let lock_path = first.lock_path().to_path_buf();
        drop(first);

        let dead_pid = spawn_and_reap();
        assert!(!pid_alive(dead_pid), "夹具进程必须已经退出");
        let leftover = LockIdentity {
            pid: dead_pid,
            instance_id: "host-dead".to_string(),
            acquired_at_ms: 1,
            started_at_ms: 1,
        };
        std::fs::write(&lock_path, leftover.render()).unwrap();

        let host = claim_write_host(&db, "company-default", &config()).unwrap();
        assert_eq!(host.runtime.epoch, 2);
        assert_ne!(host.identity().instance_id, leftover.instance_id);
        assert_eq!(host.identity().pid, std::process::id());
    }

    #[test]
    fn pid_reuse_with_mismatched_start_time_is_stale() {
        let root = TempRoot::create("pid-reuse");
        let db = root.db();
        drop(SqliteStore::open(&db, &config()).unwrap());
        let first = claim_write_host(&db, "company-default", &config()).unwrap();
        assert_eq!(first.runtime.epoch, 1);
        let lock_path = first.lock_path().to_path_buf();
        let our_pid = first.identity().pid;
        drop(first);

        let leftover = LockIdentity {
            pid: our_pid,
            instance_id: "host-reused-pid".to_string(),
            acquired_at_ms: 1,
            started_at_ms: 1,
        };
        assert!(pid_alive(our_pid), "本进程还活着：只靠 pid 会误判为原写者");
        assert!(
            leftover.started_at_ms
                != process_started_at_ms(our_pid).unwrap_or(leftover.started_at_ms + 1),
            "夹具的启动时间必须与本进程对不上"
        );
        assert!(!holder_is_live(&leftover), "启动时间不合则不是原写者");
        std::fs::write(&lock_path, leftover.render()).unwrap();

        let host = claim_write_host(&db, "company-default", &config()).unwrap();
        assert_eq!(host.runtime.epoch, 2);
        assert_ne!(host.identity().instance_id, leftover.instance_id);
    }

    #[test]
    #[cfg(any(windows, target_os = "linux"))]
    fn live_foreign_pid_with_matching_start_blocks_takeover() {
        let root = TempRoot::create("live-foreign");
        let db = root.db();
        drop(SqliteStore::open(&db, &config()).unwrap());
        let first = claim_write_host(&db, "company-default", &config()).unwrap();
        assert_eq!(first.runtime.epoch, 1);
        let first_instance = first.runtime.instance_id.clone();
        let lock_path = first.lock_path().to_path_buf();
        drop(first);

        let child = spawn_live_child();
        let pid = child.0.id();
        let started = process_started_at_ms(pid).expect("Windows/Linux 必须能读子进程启动时间");
        assert!(pid_alive(pid), "夹具进程必须仍在运行");
        let leftover = LockIdentity {
            pid,
            instance_id: "host-foreign-live".to_string(),
            acquired_at_ms: started,
            started_at_ms: started,
        };
        assert!(
            holder_is_live(&leftover),
            "pid 与启动时间都吻合才是活着的原写者"
        );
        std::fs::write(&lock_path, leftover.render()).unwrap();

        let err = claim_write_host(&db, "company-default", &config()).unwrap_err();
        assert_eq!(err.as_code(), ALREADY_RUNNING);
        let loaded = SqliteStore::open_existing_readonly(&db, &config())
            .unwrap()
            .load_host_runtime("company-default")
            .unwrap()
            .expect("epoch 不得被未成功的接管改写");
        assert_eq!(loaded.epoch, 1);
        assert_eq!(loaded.instance_id, first_instance);
        let parsed = LockIdentity::parse(&std::fs::read_to_string(&lock_path).unwrap())
            .expect("接管被拒不得重写锁文件");
        assert_eq!(parsed, leftover);
    }

    fn spawn_and_reap() -> u32 {
        let mut child = spawn_quick_exit();
        let pid = child.id();
        let _ = child.wait();
        pid
    }

    fn spawn_quick_exit() -> std::process::Child {
        #[cfg(windows)]
        {
            std::process::Command::new("cmd")
                .args(["/C", "exit", "0"])
                .stdin(std::process::Stdio::null())
                .stdout(std::process::Stdio::null())
                .stderr(std::process::Stdio::null())
                .spawn()
                .expect("应能启动立刻退出的夹具进程")
        }
        #[cfg(unix)]
        {
            std::process::Command::new("true")
                .stdin(std::process::Stdio::null())
                .stdout(std::process::Stdio::null())
                .stderr(std::process::Stdio::null())
                .spawn()
                .expect("应能启动立刻退出的夹具进程")
        }
    }

    #[cfg(any(windows, target_os = "linux"))]
    struct LiveChild(std::process::Child);

    #[cfg(any(windows, target_os = "linux"))]
    impl Drop for LiveChild {
        fn drop(&mut self) {
            let _ = self.0.kill();
            let _ = self.0.wait();
        }
    }

    #[cfg(any(windows, target_os = "linux"))]
    fn spawn_live_child() -> LiveChild {
        #[cfg(windows)]
        let child = std::process::Command::new("cmd")
            .args(["/C", "ping", "-n", "60", "127.0.0.1"])
            .stdin(std::process::Stdio::null())
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .spawn()
            .expect("应能启动仍在运行的夹具进程");
        #[cfg(unix)]
        let child = std::process::Command::new("sleep")
            .arg("60")
            .stdin(std::process::Stdio::null())
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .spawn()
            .expect("应能启动仍在运行的夹具进程");
        LiveChild(child)
    }

    /// 空白不算通过：Unix / Windows 具名用例必须写在源码里，
    /// 本机编不过它们也不能从源码里消失。
    #[test]
    fn platform_lock_path_tests_are_present_in_source() {
        let source = include_str!(concat!(env!("CARGO_MANIFEST_DIR"), "/src/host_lease.rs"));
        for parts in [
            [
                "    #[test]\n    #[cfg(windows)]\n    fn windows_share_mode_zero",
                "_rejects_second_open_in_the_same_process()",
            ],
            [
                "    #[test]\n    #[cfg(windows)]\n    fn windows_lock_identity_is_read",
                "_through_the_held_handle()",
            ],
            [
                "    #[test]\n    #[cfg(windows)]\n    fn windows_reads_start_time",
                "_from_process_times()",
            ],
            [
                "    #[test]\n    #[cfg(windows)]\n    fn windows_filetime_unix_epoch",
                "_is_zero_ms()",
            ],
            [
                "    #[test]\n    #[cfg(unix)]\n    fn unix_second_try_lock",
                "_in_the_same_process_is_already_running()",
            ],
            [
                "    #[test]\n    #[cfg(unix)]\n    fn unix_kill_zero_sees",
                "_this_process()",
            ],
            [
                "    #[test]\n    #[cfg(target_os = \"linux\")]\n    fn linux_reads_start_time",
                "_from_proc()",
            ],
            [
                "    #[test]\n    #[cfg(all(unix, not(target_os = \"linux\")))]\n    fn non_linux_unix_does_not",
                "_invent_a_start_time()",
            ],
        ] {
            let needle = parts.concat();
            assert!(source.contains(&needle), "源码必须含平台用例，缺：{needle}");
        }
    }

    #[test]
    fn busy_os_codes_map_to_already_running() {
        for code in [11, 16, 32, 33, 35] {
            let err = io::Error::from_raw_os_error(code);
            assert!(is_busy(&err), "OS 码 {code} 必须算忙");
            assert_eq!(HostLeaseError::from(err).as_code(), ALREADY_RUNNING);
        }
        let would = io::Error::new(io::ErrorKind::WouldBlock, "would block");
        assert!(is_busy(&would));
        let busy = io::Error::new(io::ErrorKind::ResourceBusy, "busy");
        assert!(is_busy(&busy));
        let other = io::Error::new(io::ErrorKind::PermissionDenied, "no");
        assert!(!is_busy(&other));
        assert_eq!(HostLeaseError::from(other).as_code(), "BOD_HOST_LOCK_IO");
    }

    #[test]
    fn proc_stat_zombie_is_reported_dead() {
        assert_eq!(
            proc_stat_reports_dead("42 (bod) Z 1 42 42 0 0 0 0 0 0 0 0 0 0 0 0 0 0 0 1 0"),
            Some(true)
        );
        assert_eq!(proc_stat_reports_dead("42 (bod) X 1 42"), Some(true));
        assert_eq!(proc_stat_reports_dead("42 (bod) x 1 42"), Some(true));
        assert_eq!(
            proc_stat_reports_dead("42 (bod) R 1 42 42 0 0 0 0 0 0 0 0 0 0 0 0 0 0 0 1 0"),
            Some(false)
        );
        assert_eq!(
            proc_stat_reports_dead("42 (name with) parens) S 1"),
            Some(false),
            "comm 含括号时必须取最后一个 ) 之后的状态位"
        );
        assert_eq!(proc_stat_reports_dead("no-paren"), None);
        assert_eq!(proc_stat_reports_dead("1 (empty)"), None);
    }

    /// 跨进程才测得到真正的 OS 锁。同进程二次 `try_lock` 先撞登记表；
    /// 底层 `flock` 对第二 fd 是拒还是放行随文件系统变，见
    /// `unix_second_try_lock_in_the_same_process_is_already_running`。
    #[test]
    fn os_lock_blocks_a_second_process() {
        const ENV_DB: &str = "BOD_HOST_LEASE_PEER_DB";
        if let Ok(db) = std::env::var(ENV_DB) {
            let err = try_lock(Path::new(&db)).expect_err("第二进程必须撞上 OS 锁");
            assert_eq!(err.as_code(), ALREADY_RUNNING);
            return;
        }

        let root = TempRoot::create("os-peer");
        let db = root.db();
        let held = try_lock(&db).unwrap();
        let output = std::process::Command::new(std::env::current_exe().unwrap())
            .args([
                "--exact",
                "host_lease::tests::os_lock_blocks_a_second_process",
                "--nocapture",
            ])
            .env(ENV_DB, &db)
            .output()
            .expect("应能启动锁探测子进程");
        drop(held);
        assert!(
            output.status.success(),
            "第二进程应因 OS 锁失败并作为测试通过\nstatus={:?}\nstdout={}\nstderr={}",
            output.status,
            String::from_utf8_lossy(&output.stdout),
            String::from_utf8_lossy(&output.stderr)
        );
        try_lock(&db).expect("父进程释放后应能再取锁");
    }

    #[test]
    #[cfg(windows)]
    fn windows_share_mode_zero_rejects_second_open_in_the_same_process() {
        let root = TempRoot::create("win-share");
        let path = lock_path_for(&root.db()).unwrap();
        let first = sys::try_lock_file(&path).expect("第一把 Windows 独占打开");
        let err = sys::try_lock_file(&path).expect_err("同进程第二把必须被 share_mode(0) 拒绝");
        assert_eq!(err.raw_os_error(), Some(32));
        assert!(is_busy(&err));
        drop(first);
        sys::try_lock_file(&path).expect("释放后应能再打开");
    }

    #[test]
    #[cfg(windows)]
    fn windows_lock_identity_is_read_through_the_held_handle() {
        let root = TempRoot::create("win-handle");
        let db = root.db();
        let mut held = try_lock(&db).unwrap();
        let identity = LockIdentity::for_this_process(now_ms());
        held.write_identity(&identity).unwrap();
        let via_path = std::fs::read_to_string(held.path()).unwrap_err();
        assert_eq!(
            via_path.raw_os_error(),
            Some(32),
            "独占共享必须挡住第二打开"
        );
        assert!(is_busy(&via_path));
        let via_handle = held.read_identity().unwrap();
        assert_eq!(via_handle, identity);
    }

    #[test]
    #[cfg(windows)]
    fn windows_reads_start_time_from_process_times() {
        let pid = std::process::id();
        let started = process_started_at_ms(pid).expect("Windows 必须能读本进程启动时间");
        let now = now_ms();
        assert!(started > 0, "启动时间应在 Unix 纪元之后");
        assert!(started <= now, "启动时间不得在将来: {started} > {now}");
        assert!(pid_alive(pid));
    }

    #[test]
    #[cfg(windows)]
    fn windows_filetime_unix_epoch_is_zero_ms() {
        let epoch = windows_sys::Win32::Foundation::FILETIME {
            dwLowDateTime: 0xD53E8000,
            dwHighDateTime: 0x019DB1DE,
        };
        assert_eq!(filetime_to_unix_ms(epoch), Some(0));
        let before = windows_sys::Win32::Foundation::FILETIME {
            dwLowDateTime: 0,
            dwHighDateTime: 0,
        };
        assert_eq!(filetime_to_unix_ms(before), None);
    }

    /// 同进程第二次 `try_lock` **必须**得到 `AlreadyRunning`，不管底层 `flock`
    /// 在这个文件系统上是哪种语义。
    ///
    /// 底层事实是**不稳定**的：Linux 本地盘按 open file description 互斥，第二个 `open`
    /// 拿到的描述符再 `flock` 会被拒（`EWOULDBLOCK`）；而 NFS 与 Solaris 上是把 `flock`
    /// 模拟成 per-process 记录锁，同一进程第二把会「成功」。押注其中任何一种都会在另一种
    /// 挂载上翻车——2026-12-01 这条用例在 WSL 上就是因此红的（原断言写的是「第二把会成功」）。
    /// 所以这里测的是**上层承诺**：登记表把平台差异吃掉，调用方看到的只有一个错误码。
    #[test]
    #[cfg(unix)]
    fn unix_second_try_lock_in_the_same_process_is_already_running() {
        let root = TempRoot::create("unix-flock");
        let db = root.db();
        let first = try_lock(&db).expect("第一把锁");
        let err = try_lock(&db).expect_err("同进程第二把锁必须被拒");
        assert_eq!(err.as_code(), ALREADY_RUNNING);
        drop(first);
        // 释放后必须能再取：否则一次失败尝试就会让下次启动永远起不来。
        let again = try_lock(&db).expect("释放后必须能再锁");
        drop(again);
    }

    #[test]
    #[cfg(unix)]
    fn unix_kill_zero_sees_this_process() {
        assert!(
            kill_zero(std::process::id()),
            "本进程 kill(pid, 0) 必须成功"
        );
        assert!(!kill_zero(0), "pid 0 不是可探测的持有者");
        let dead = spawn_and_reap();
        assert!(!kill_zero(dead), "已退出进程不得判存活");
    }

    #[test]
    #[cfg(target_os = "linux")]
    fn linux_reads_start_time_from_proc() {
        let pid = std::process::id();
        let started = process_started_at_ms(pid).expect("Linux 必须能读 /proc/<pid>/stat");
        let now = now_ms();
        assert!(started > 0);
        assert!(started <= now, "启动时间不得在将来: {started} > {now}");
        assert!(pid_alive(pid));
        let stat = std::fs::read_to_string(format!("/proc/{pid}/stat")).unwrap();
        assert_eq!(proc_stat_reports_dead(&stat), Some(false));
    }

    #[test]
    #[cfg(all(unix, not(target_os = "linux")))]
    fn non_linux_unix_does_not_invent_a_start_time() {
        assert_eq!(
            process_started_at_ms(std::process::id()),
            None,
            "非 Linux 的 Unix 不得编造启动时间"
        );
    }
}
