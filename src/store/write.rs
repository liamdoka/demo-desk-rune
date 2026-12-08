//! Crash-safe writes: temp in the same directory, sync the file, rename, sync the directory.
//!
//! The previous `song.json` is never truncated or written in place. A failure before the rename
//! leaves the old file untouched and removes the temp; `sweep` deletes any temp a crash left.

use std::fs::{self, File};
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

use serde::Serialize;
use serde::de::DeserializeOwned;

use super::StoreError;

static NEXT_TEMP: AtomicU64 = AtomicU64::new(0);

/// Create `dir` (and its parents). Idempotent.
pub fn ensure_dir(dir: &Path) -> Result<(), StoreError> {
    match fs::create_dir_all(dir) {
        Ok(()) => Ok(()),
        Err(source) => Err(StoreError::io(dir, source)),
    }
}

/// Read and decode one JSON file. A missing file is an [`StoreError::Io`] with `NotFound`.
pub fn read_json<T: DeserializeOwned>(path: &Path) -> Result<T, StoreError> {
    let bytes = match fs::read(path) {
        Ok(bytes) => bytes,
        Err(source) => return Err(StoreError::io(path, source)),
    };
    serde_json::from_slice(&bytes).map_err(|source| StoreError::json(path, source))
}

/// Encode `value` and write it atomically to `path`.
pub fn write_json_atomic<T: Serialize + ?Sized>(path: &Path, value: &T) -> Result<(), StoreError> {
    let bytes = serde_json::to_vec(value).map_err(|source| StoreError::json(path, source))?;
    write_bytes_atomic(path, &bytes)
}

/// Write `bytes` atomically to `path` (temp beside it → flush → `sync_all` → rename → sync dir).
pub fn write_bytes_atomic(path: &Path, bytes: &[u8]) -> Result<(), StoreError> {
    let dir = match path.parent().filter(|p| !p.as_os_str().is_empty()) {
        Some(dir) => dir,
        None => Path::new("."),
    };
    ensure_dir(dir)?;

    let temp = temp_path(path);
    let result = (|| -> io::Result<()> {
        let mut file = File::create(&temp)?;
        file.write_all(bytes)?;
        file.flush()?;
        // The bytes must reach the disk before the rename, or a crash can leave a named but
        // empty file, which is worse than the old one.
        file.sync_all()?;
        drop(file);
        fs::rename(&temp, path)?;
        sync_dir(dir)
    })();
    match result {
        Ok(()) => Ok(()),
        Err(source) => {
            let _ = fs::remove_file(&temp);
            Err(StoreError::io(path, source))
        }
    }
}

/// Remove a file, tolerating "already gone".
pub fn remove_file(path: &Path) -> Result<(), StoreError> {
    match fs::remove_file(path) {
        Ok(()) => Ok(()),
        Err(source) if source.kind() == io::ErrorKind::NotFound => Ok(()),
        Err(source) => Err(StoreError::io(path, source)),
    }
}

/// Move a file or folder into the system Trash, falling back to deleting it when the Trash is
/// unavailable (a headless test host, a locked volume).
///
/// `NSFileManager.trashItemAtURL` is used rather than the crate's default Finder/AppleScript
/// path: no automation prompt, no sound, and it works outside a bundled `.app`.
pub fn trash(path: &Path) -> Result<(), StoreError> {
    let mut context = trash::TrashContext::new();
    #[cfg(target_os = "macos")]
    {
        use trash::macos::{DeleteMethod, TrashContextExtMacos};
        context.set_delete_method(DeleteMethod::NsFileManager);
    }
    match context.delete(path) {
        Ok(()) => Ok(()),
        Err(_) => delete_path(path),
    }
}

/// Permanently remove a file or directory. Used as the fallback when trashing fails.
pub fn delete_path(path: &Path) -> Result<(), StoreError> {
    let result = if path.is_dir() {
        fs::remove_dir_all(path)
    } else {
        fs::remove_file(path)
    };
    match result {
        Ok(()) => Ok(()),
        Err(source) if source.kind() == io::ErrorKind::NotFound => Ok(()),
        Err(source) => Err(StoreError::io(path, source)),
    }
}

/// Whether a name is an atomic-write temp (`…​.tmp`) or a leftover recording (`….part`).
pub fn is_temp(path: &Path) -> bool {
    path.extension().is_some_and(|ext| ext == "tmp")
}

pub fn is_part(path: &Path) -> bool {
    path.extension().is_some_and(|ext| ext == "part")
}

/// Temp names sit in the destination directory, hidden, and unique per process and call.
fn temp_path(path: &Path) -> PathBuf {
    let seq = NEXT_TEMP.fetch_add(1, Ordering::Relaxed);
    let name = path
        .file_name()
        .map(|name| name.to_string_lossy().into_owned())
        .unwrap_or_else(|| "store".to_string());
    path.with_file_name(format!(".{name}.{}.{seq}.tmp", std::process::id()))
}

#[cfg(unix)]
fn sync_dir(dir: &Path) -> io::Result<()> {
    File::open(dir)?.sync_all()
}

#[cfg(not(unix))]
fn sync_dir(_dir: &Path) -> io::Result<()> {
    Ok(())
}
