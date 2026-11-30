//! Cross-process mutex for the archive effect point.
//!
//! The lock is an OS handle: the kernel releases it when the process dies.
//! There is no TTL and no steal/recover entry. Waiting must not take a live lock.

use super::ArchiveError;
use std::fs::File;
use std::io;
use std::path::{Path, PathBuf};

/// Held exclusive lock. Dropping the guard (or the process) releases it.
#[derive(Debug)]
pub struct ArchiveLock {
    /// Held for its lifetime: closing the handle releases the OS lock.
    #[allow(dead_code)]
    file: File,
    path: PathBuf,
}

impl ArchiveLock {
    pub fn path(&self) -> &Path {
        &self.path
    }
}

/// Non-blocking exclusive lock on `openspec/.archive.lock`.
pub fn try_lock(root: &Path) -> Result<ArchiveLock, ArchiveError> {
    let openspec = super::resolve_openspec(root)?;
    let path = openspec.join(".archive.lock");
    if path
        .symlink_metadata()
        .map(|meta| meta.file_type().is_symlink())
        .unwrap_or(false)
    {
        return Err(ArchiveError::PathEscape {
            name: ".archive.lock".into(),
        });
    }
    let file = sys::try_lock_file(&path).map_err(map_lock_error)?;
    if path.parent() != Some(openspec.as_path()) {
        return Err(ArchiveError::PathEscape {
            name: ".archive.lock".into(),
        });
    }
    Ok(ArchiveLock { file, path })
}

fn map_lock_error(err: io::Error) -> ArchiveError {
    if is_busy(&err) {
        ArchiveError::Busy
    } else {
        ArchiveError::Io(err.to_string())
    }
}

fn is_busy(err: &io::Error) -> bool {
    matches!(
        err.kind(),
        io::ErrorKind::WouldBlock | io::ErrorKind::ResourceBusy
    ) || matches!(err.raw_os_error(), Some(11 | 16 | 32 | 33 | 35))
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

#[cfg(not(any(unix, windows)))]
compile_error!("archive lock requires unix or windows");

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

#[cfg(test)]
mod tests {
    use super::*;
    use crate::archive_coordination::TestWorkspace;
    use std::path::Path;
    use std::process::Command;
    use std::time::{Duration, Instant};

    #[test]
    fn lock_can_be_acquired_after_release() {
        let root = TestWorkspace::openspec_only();
        {
            let held = try_lock(root.path()).unwrap();
            assert_eq!(
                try_lock(root.path()).unwrap_err().as_code(),
                "BOD_ARCHIVE_BUSY"
            );
            drop(held);
        }
        try_lock(root.path()).unwrap();
    }

    #[test]
    fn live_lock_is_not_stolen_by_waiting() {
        let root = TestWorkspace::openspec_only();
        let held = try_lock(root.path()).unwrap();
        std::thread::sleep(Duration::from_millis(800));
        assert_eq!(
            try_lock(root.path()).unwrap_err().as_code(),
            "BOD_ARCHIVE_BUSY"
        );
        let ArchiveLock { file: _, path: _ } = held;
    }

    #[test]
    fn concurrent_threads_one_busy() {
        let root = TestWorkspace::openspec_only();
        let held = try_lock(root.path()).unwrap();
        let other = root.path().to_path_buf();
        let code = std::thread::spawn(move || try_lock(&other).unwrap_err().as_code().to_string())
            .join()
            .unwrap();
        assert_eq!(code, "BOD_ARCHIVE_BUSY");
        drop(held);
    }

    #[test]
    fn concurrent_processes_second_gets_busy() {
        const ENV_ROOT: &str = "BOD_ARCHIVE_LOCK_HOLD";
        const ENV_RELEASE: &str = "BOD_ARCHIVE_LOCK_RELEASE";
        if let Ok(root) = std::env::var(ENV_ROOT) {
            let _lock = try_lock(Path::new(&root)).expect("worker lock");
            println!("P3_ARCHIVE_LOCK=held");
            let release = PathBuf::from(std::env::var(ENV_RELEASE).unwrap());
            let start = Instant::now();
            while !release.exists() {
                assert!(
                    start.elapsed() < Duration::from_secs(30),
                    "worker wait timed out"
                );
                std::thread::sleep(Duration::from_millis(20));
            }
            return;
        }

        let root = TestWorkspace::openspec_only();
        let release = root.path().join("release-lock");
        let child = Command::new(std::env::current_exe().unwrap())
            .args([
                "--exact",
                "archive_coordination::lock::tests::concurrent_processes_second_gets_busy",
                "--nocapture",
            ])
            .env(ENV_ROOT, root.path())
            .env(ENV_RELEASE, &release)
            .stdout(std::process::Stdio::piped())
            .spawn()
            .unwrap();

        let start = Instant::now();
        loop {
            match try_lock(root.path()) {
                Err(error) if error.as_code() == "BOD_ARCHIVE_BUSY" => break,
                Ok(stolen) => drop(stolen),
                Err(_) => {}
            }
            assert!(
                start.elapsed() < Duration::from_secs(30),
                "child never acquired the lock"
            );
            std::thread::sleep(Duration::from_millis(20));
        }

        assert_eq!(
            try_lock(root.path()).unwrap_err().as_code(),
            "BOD_ARCHIVE_BUSY"
        );
        std::fs::write(&release, b"ok").unwrap();
        let output = child.wait_with_output().unwrap();
        assert!(output.status.success(), "{output:?}");
        assert!(
            String::from_utf8_lossy(&output.stdout).contains("P3_ARCHIVE_LOCK=held"),
            "{}",
            String::from_utf8_lossy(&output.stdout)
        );
        try_lock(root.path()).unwrap();
    }
}
