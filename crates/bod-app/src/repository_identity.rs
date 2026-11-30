//! 当前宿主上的 Git 公共目录身份。目录句柄保留到观察值释放。
//! 文件号可在删除后重用，不是永久仓库 UUID，也不提供 Git ref 的原子操作保护。
use std::fs::File;
use std::io;
use std::path::{Path, PathBuf};

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct DirectoryIdentity {
    pub platform: &'static str,
    pub volume: String,
    pub file: String,
}

/// 任意现存目录的文件系统身份。路径是定位，身份是打开句柄读到的 volume/file。
/// 调用方不能自报身份。
#[derive(Debug)]
pub struct DirectoryObservation {
    pub(crate) path: PathBuf,
    pub(crate) identity: DirectoryIdentity,
    _directory: File,
}

impl DirectoryObservation {
    /// 在写事务外打开目录。失败不回退为路径字符串比较。
    pub fn capture(path: &Path) -> io::Result<Self> {
        let path = if path.is_absolute() {
            path.to_path_buf()
        } else {
            std::path::absolute(path)?
        };
        let directory = open_directory(&path)?;
        let identity = directory_identity(&directory)?;
        Ok(Self {
            path,
            identity,
            _directory: directory,
        })
    }

    pub fn path(&self) -> &Path {
        &self.path
    }
}

/// 只能通过真实 Git 和打开目录句柄构造，调用方不能填写文件系统身份。
#[derive(Debug)]
pub struct RepositoryObservation {
    pub(crate) common_dir: PathBuf,
    pub(crate) identity: DirectoryIdentity,
    _directory: File,
}

impl RepositoryObservation {
    /// 在写事务外执行 Git/文件系统 IO；失败不回退为路径字符串比较。
    pub fn capture(repository: &Path) -> io::Result<Self> {
        let common_dir = crate::merge_queue::git_common_directory(repository)
            .ok_or_else(|| io::Error::other("Git common directory unavailable"))?;
        let directory = open_directory(&common_dir)?;
        let identity = directory_identity(&directory)?;
        Ok(Self {
            common_dir,
            identity,
            _directory: directory,
        })
    }

    pub fn common_directory(&self) -> &Path {
        &self.common_dir
    }

    pub fn same_directory_as(&self, other: &Self) -> bool {
        self.identity == other.identity
    }
}

#[cfg(unix)]
fn open_directory(path: &Path) -> io::Result<File> {
    File::open(path)
}

#[cfg(windows)]
fn open_directory(path: &Path) -> io::Result<File> {
    use std::os::windows::fs::OpenOptionsExt;
    use windows_sys::Win32::Storage::FileSystem::FILE_FLAG_BACKUP_SEMANTICS;
    std::fs::OpenOptions::new()
        .read(true)
        .custom_flags(FILE_FLAG_BACKUP_SEMANTICS)
        .open(path)
}

#[cfg(unix)]
fn directory_identity(directory: &File) -> io::Result<DirectoryIdentity> {
    use std::os::unix::fs::MetadataExt;
    let metadata = directory.metadata()?;
    if !metadata.is_dir() {
        return Err(io::Error::other("Not a directory"));
    }
    Ok(DirectoryIdentity {
        platform: "unix-dev-ino-v1",
        volume: metadata.dev().to_string(),
        file: metadata.ino().to_string(),
    })
}

#[cfg(windows)]
fn directory_identity(directory: &File) -> io::Result<DirectoryIdentity> {
    use std::os::windows::io::AsRawHandle;
    use windows_sys::Win32::Storage::FileSystem::{
        BY_HANDLE_FILE_INFORMATION, FILE_ATTRIBUTE_DIRECTORY, GetFileInformationByHandle,
    };
    let mut info = std::mem::MaybeUninit::<BY_HANDLE_FILE_INFORMATION>::uninit();
    // SAFETY: directory owns a live handle throughout the call; info points to a
    // suitably sized writable buffer. Read the output only after API success.
    if unsafe { GetFileInformationByHandle(directory.as_raw_handle(), info.as_mut_ptr()) } == 0 {
        return Err(io::Error::last_os_error());
    }
    // SAFETY: successful GetFileInformationByHandle initialized the entire record.
    let info = unsafe { info.assume_init() };
    if info.dwFileAttributes & FILE_ATTRIBUTE_DIRECTORY == 0 {
        return Err(io::Error::other("Not a directory"));
    }
    let index = (u64::from(info.nFileIndexHigh) << 32) | u64::from(info.nFileIndexLow);
    Ok(DirectoryIdentity {
        platform: "windows-volume-file-v1",
        volume: info.dwVolumeSerialNumber.to_string(),
        file: index.to_string(),
    })
}

#[cfg(not(any(unix, windows)))]
fn open_directory(_: &Path) -> io::Result<File> {
    Err(io::Error::other("Unsupported filesystem identity"))
}
#[cfg(not(any(unix, windows)))]
fn directory_identity(_: &File) -> io::Result<DirectoryIdentity> {
    Err(io::Error::other("Unsupported filesystem identity"))
}
