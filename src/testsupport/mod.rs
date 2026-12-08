//! Test helpers: an isolated data root per test.
//!
//! Replaces the Swift app's global `FileStore.baseOverride` lock. Units pass the root explicitly
//! (`Store::with_root(root.path())`); no global environment is mutated, so tests stay parallel.

use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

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
        let path =
            std::env::temp_dir().join(format!("demo-desk-{tag}-{}-{nanos}", std::process::id()));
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
