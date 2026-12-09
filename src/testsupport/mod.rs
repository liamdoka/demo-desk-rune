//! Test helpers: an isolated data root per test.
//!
//! Replaces the Swift app's global `FileStore.baseOverride` lock. Units pass the root explicitly
//! (`Store::with_root(root.path())`); no global environment is mutated, so tests stay parallel.

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{SystemTime, UNIX_EPOCH};

/// Distinguishes roots created in the same clock tick: `SystemTime` is not guaranteed to advance
/// between two calls, and tests run in parallel in one process.
static NEXT_ROOT: AtomicU64 = AtomicU64::new(0);

/// A temporary directory removed on drop.
pub struct TempRoot {
    path: PathBuf,
}

impl TempRoot {
    pub fn new(tag: &str) -> Self {
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or(0);
        let seq = NEXT_ROOT.fetch_add(1, Ordering::Relaxed);
        let path = std::env::temp_dir().join(format!(
            "demo-desk-{tag}-{}-{nanos}-{seq}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&path);
        if let Err(err) = std::fs::create_dir_all(&path) {
            eprintln!("temp root {}: {err}", path.display());
        }
        Self { path }
    }

    pub fn path(&self) -> &Path {
        &self.path
    }
}

impl Drop for TempRoot {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.path);
    }
}

#[cfg(test)]
mod tests {
    use super::TempRoot;

    #[test]
    fn temp_root_is_created_and_removed() {
        let path;
        {
            let root = TempRoot::new("unit");
            path = root.path().to_path_buf();
            assert!(path.is_dir());
        }
        assert!(!path.exists());
    }
}
