use anyhow::{Context, Result, bail};
use std::path::{Path, PathBuf};

#[cfg(unix)]
// SAFETY: Matches the POSIX/BSD/Linux `int flock(int fd, int operation)` libc signature.
unsafe extern "C" {
    fn flock(fd: i32, operation: i32) -> i32;
}

#[must_use = "dropping CardLock releases the lock immediately"]
pub struct CardLock {
    file: std::fs::File,
    lock_path: PathBuf,
}

impl CardLock {
    pub fn lock_path_for(path: &Path) -> PathBuf {
        if path.is_file() || path.extension().is_some() {
            let stem = path.file_stem().and_then(|s| s.to_str()).unwrap_or("card");
            path.with_file_name(format!(".{}.lock", stem))
        } else {
            path.join(".lock")
        }
    }
}

#[cfg(unix)]
impl CardLock {
    pub fn acquire_exclusive(path: &Path) -> Result<Self> {
        use std::os::unix::fs::MetadataExt;
        use std::os::unix::io::AsRawFd;
        const LOCK_EX: i32 = 2;
        const LOCK_UN: i32 = 8;
        const MAX_RETRIES: usize = 1024;

        let lock_path = Self::lock_path_for(path);

        for attempt in 0..MAX_RETRIES {
            let file = std::fs::OpenOptions::new()
                .read(true)
                .write(true)
                .create(true)
                .truncate(false)
                .open(&lock_path)
                .with_context(|| format!("Failed to open lock file {:?}", lock_path))?;

            // SAFETY: `file` is a live, owned `File` whose descriptor stays open for this call.
            let rc = unsafe { flock(file.as_raw_fd(), LOCK_EX) };
            if rc != 0 {
                bail!("Failed to acquire exclusive lock on {:?}", lock_path);
            }

            if let (Ok(fd_meta), Ok(path_meta)) = (file.metadata(), std::fs::metadata(&lock_path))
                && fd_meta.dev() == path_meta.dev()
                && fd_meta.ino() == path_meta.ino()
            {
                return Ok(Self { file, lock_path });
            }

            // SAFETY: `file` is a live, owned `File` whose descriptor stays open for this call.
            unsafe { flock(file.as_raw_fd(), LOCK_UN) };
            if attempt >= 8 {
                std::thread::sleep(std::time::Duration::from_millis(1));
            } else {
                std::thread::yield_now();
            }
        }

        bail!("Failed to stabilize exclusive lock on {:?}", lock_path)
    }
}

#[cfg(unix)]
impl Drop for CardLock {
    fn drop(&mut self) {
        use std::os::unix::fs::MetadataExt;
        use std::os::unix::io::AsRawFd;
        const LOCK_UN: i32 = 8;

        if let (Ok(fd_meta), Ok(path_meta)) =
            (self.file.metadata(), std::fs::metadata(&self.lock_path))
            && fd_meta.dev() == path_meta.dev()
            && fd_meta.ino() == path_meta.ino()
        {
            let _ = std::fs::remove_file(&self.lock_path);
        }

        // SAFETY: `self.file` is still live and open during `drop()` before field drops run.
        unsafe { flock(self.file.as_raw_fd(), LOCK_UN) };
    }
}

#[cfg(not(unix))]
impl CardLock {
    pub fn acquire_exclusive(path: &Path) -> Result<Self> {
        let lock_path = Self::lock_path_for(path);
        let mut perm_denied_retries = 0usize;

        for _ in 0..10_000 {
            match std::fs::OpenOptions::new()
                .read(true)
                .write(true)
                .create_new(true)
                .open(&lock_path)
            {
                Ok(file) => {
                    file.lock().with_context(|| {
                        format!("Failed to acquire exclusive lock on {:?}", lock_path)
                    })?;
                    return Ok(Self { file, lock_path });
                }
                Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => {
                    perm_denied_retries = 0;
                    if let Ok(existing) = std::fs::OpenOptions::new()
                        .read(true)
                        .write(true)
                        .open(&lock_path)
                    {
                        let _ = existing.lock();
                        let _ = existing.unlock();
                    }
                }
                Err(e)
                    if e.kind() == std::io::ErrorKind::PermissionDenied
                        && perm_denied_retries < 200 =>
                {
                    // Windows leaves recently unlinked lock files briefly delete-pending (PermissionDenied).
                    perm_denied_retries += 1;
                    std::thread::sleep(std::time::Duration::from_millis(1));
                }
                Err(e) => {
                    return Err(e)
                        .with_context(|| format!("Failed to open lock file {:?}", lock_path));
                }
            }
        }

        bail!("Failed to stabilize exclusive lock on {:?}", lock_path)
    }
}

#[cfg(not(unix))]
impl Drop for CardLock {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.lock_path);
        let _ = self.file.unlock();
    }
}
