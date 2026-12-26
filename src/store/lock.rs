use anyhow::{Context, Result, bail};
use std::path::{Path, PathBuf};

#[cfg(unix)]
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

        // Hidden sibling (`.tk-001-x.lock`) so lock files stay out of Obsidian and `ls`.
        let lock_path = Self::lock_path_for(path);

        for _ in 0..64 {
            let file = std::fs::OpenOptions::new()
                .read(true)
                .write(true)
                .create(true)
                .truncate(false)
                .open(&lock_path)
                .with_context(|| format!("Failed to open lock file {:?}", lock_path))?;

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

            unsafe { flock(file.as_raw_fd(), LOCK_UN) };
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

    pub fn acquire_exclusive(path: &Path) -> Result<Self> {
        // Hidden sibling (`.tk-001-x.lock`) so lock files stay out of Obsidian and `ls`.
        let lock_path = Self::lock_path_for(path);

        for _ in 0..64 {
            let file = std::fs::OpenOptions::new()
                .read(true)
                .write(true)
                .create(true)
                .truncate(false)
                .open(&lock_path)
                .with_context(|| format!("Failed to open lock file {:?}", lock_path))?;

            file.lock()
                .with_context(|| format!("Failed to acquire exclusive lock on {:?}", lock_path))?;

            // Verify the locked handle still matches the path on disk (a prior holder
            // deletes `lock_path` while still holding the lock, right before unlocking --
            // see Drop below). The Unix lock checks this with a `dev`/`ino` comparison.
            //
            // Two things ruled out first: `file_index`/`volume_serial_number`, the direct
            // Windows analogue of `dev`/`ino`, are nightly-only
            // (`windows_by_handle`, rust-lang/rust#63010). And comparing *content* (stamping
            // a token, then reading it back via a second, independent handle) doesn't work
            // either: an exclusive `LockFileEx` on Windows denies *other handles* both read
            // and write access to the locked byte range (confirmed against
            // learn.microsoft.com/windows/win32/fileio/locking-and-unlocking-byte-ranges-in-files,
            // and against this exact failure on windows-latest CI), so a second handle's read
            // of the path fails outright while we hold the lock through the first handle --
            // unlike Unix's `flock`, which is purely advisory and never blocks a `stat`/`read`
            // from an uninvolved fd.
            //
            // `creation_time()` (stable since Rust 1.1.0) is metadata, not a byte-range read,
            // so it isn't subject to that same block: a file's creation time doesn't change
            // for its lifetime, and a delete-then-recreate always produces a different one.
            use std::os::windows::fs::MetadataExt;
            if let (Ok(held), Ok(fresh)) = (file.metadata(), std::fs::metadata(&lock_path))
                && held.creation_time() == fresh.creation_time()
            {
                return Ok(Self { file, lock_path });
            }

            let _ = file.unlock();
        }

        bail!("Failed to stabilize exclusive lock on {:?}", lock_path)
    }
}

#[cfg(not(unix))]
impl Drop for CardLock {
    fn drop(&mut self) {
        // Unlink while still holding the lock so 0-byte `.lock` files never accumulate in
        // `tasks/`, matching the Unix lock's behaviour. Same check as `acquire_exclusive`:
        // `creation_time()` is metadata, so reading it via a fresh, independent lookup of the
        // path is not blocked by the exclusive lock we're still holding through `self.file`.
        use std::os::windows::fs::MetadataExt;
        if let (Ok(held), Ok(fresh)) = (self.file.metadata(), std::fs::metadata(&self.lock_path))
            && held.creation_time() == fresh.creation_time()
        {
            let _ = std::fs::remove_file(&self.lock_path);
        }

        let _ = self.file.unlock();
    }
}
