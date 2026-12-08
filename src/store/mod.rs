//! The only module that reads or writes document files.
//!
//! Scaffold stage: the API surface only. U03 fills in paths, atomic writes, the launch scan, the
//! `.part` sweep and the one-time SwiftData migration. Nothing else may touch `std::fs` for
//! documents.

use std::path::PathBuf;

/// Per-song store rooted at the app's data directory.
pub struct Store {
    root: PathBuf,
}

impl Store {
    /// Root at `<AppDirs::data>/Songs`. Tests and scenes use [`Store::with_root`] instead.
    pub fn with_root(root: impl Into<PathBuf>) -> Self {
        Self { root: root.into() }
    }

    pub fn root(&self) -> &std::path::Path {
        &self.root
    }
}
