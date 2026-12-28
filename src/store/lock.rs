use anyhow::{Context, Result, bail};
use std::path::{Path, PathBuf};

#[cfg(unix)]
// SAFETY: Matches the POSIX/BSD/Linux `int flock(int fd, int operation)` libc signature.
unsafe extern "C" {
    fn flock(fd: i32, operation: i32) -> i32;
}

/// Advisory exclusive lock on a card. The lock lives as long as this value: the `File`
/// must stay open, because closing the descriptor releases the `flock`.
#[cfg(unix)]
pub struct CardLock {
    file: std::fs::File,
    lock_path: PathBuf,
}

#[cfg(unix)]
impl CardLock {
    pub fn lock_path_for(path: &Path) -> PathBuf {
        if path.is_file() || path.extension().is_some() {
            let stem = path.file_stem().and_then(|s| s.to_str()).unwrap_or("card");
            path.with_file_name(format!(".{}.lock", stem))
        } else {
            path.join(".lock")
        }
    }

    pub fn acquire_exclusive(path: &Path) -> Result<Self> {
        use std::os::unix::fs::MetadataExt;
        use std::os::unix::io::AsRawFd;
        const LOCK_EX: i32 = 2;
        const LOCK_UN: i32 = 8;
        const MAX_RETRIES: usize = 1024;

        // Hidden sibling (`.tk-001-x.lock`) so lock files stay out of Obsidian and `ls`.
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

            // Verify that the locked descriptor still matches the path on disk
            // (a prior holder unlinks `lock_path` inside `LOCK_EX` right before `LOCK_UN`).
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

        // Unlink while still holding `LOCK_EX` so 0-byte `.lock` files never accumulate in `tasks/`.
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

/// Advisory exclusive lock on non-Unix platforms (Windows), backed by the standard library's
/// own cross-platform file lock (`File::lock` / `File::unlock`, stable since Rust 1.89): it
/// resolves to `LockFileEx` on Windows under the hood, so this needs no extra crate. The lock
/// lives as long as this value, same as the Unix lock above.
#[cfg(not(unix))]
pub struct CardLock {
    file: std::fs::File,
    lock_path: PathBuf,
}

#[cfg(not(unix))]
impl CardLock {
    /// Hidden sibling (`.tk-001-x.lock`), matching the Unix lock's naming so lock files stay
    /// out of Obsidian and `ls` on every platform.
    pub fn lock_path_for(path: &Path) -> PathBuf {
        if path.is_file() || path.extension().is_some() {
            let stem = path.file_stem().and_then(|s| s.to_str()).unwrap_or("card");
            path.with_file_name(format!(".{}.lock", stem))
        } else {
            path.join(".lock")
        }
    }

    /// Unlike the Unix lock, this needs no post-lock identity check (dev/ino there; two
    /// stable-API attempts here -- a content token, then `creation_time()` -- each broke
    /// against a different real Windows constraint, both found on windows-latest CI: an
    /// exclusive `LockFileEx` denies *other handles* read access to the locked range, so a
    /// second handle can't verify by content; and Windows file timestamps don't tick fast
    /// enough to tell two generations created within the same instant apart, which is
    /// exactly what high-contention `add` does to the store-level lock).
    ///
    /// Sidesteps identity entirely: `create_new` is atomic on every platform Rust supports
    /// (`CREATE_NEW` on Windows) -- succeeding means no one else can hold any reference to
    /// *this* file, so there is nothing to verify. Failing (`AlreadyExists`) means a live
    /// generation is held by someone else; open it and `lock()` it purely to block
    /// efficiently until it's released, then retry `create_new` from the top rather than
    /// trusting that (now unlocked, possibly already-deleted) file -- the lock there is a
    /// wake-up signal, never permission to proceed.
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
                    // On Windows, `remove_file` while another waiter still holds the handle open
                    // leaves the path briefly delete-pending, causing `create_new` to fail with
                    // `ERROR_ACCESS_DENIED` (os error 5) instead of `AlreadyExists`. Retry briefly
                    // with a cap so genuine directory permission errors still fail promptly.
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
        // Safe unconditionally, unlike the Unix lock's verify-then-delete: `self.file` came
        // from `create_new` succeeding, so nothing else can hold a reference to this exact
        // generation (see `acquire_exclusive`). Delete while still holding the lock so
        // 0-byte `.lock` files never accumulate in `tasks/`.
        let _ = std::fs::remove_file(&self.lock_path);
        let _ = self.file.unlock();
    }
}
