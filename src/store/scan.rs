//! The launch scan: build the library projection from `Songs/*/song.json`.
//!
//! Read-only and tolerant. One unreadable document loses one song, never the library: corrupt
//! files and folders without a document are reported in [`ScanReport::skipped`] and the rest
//! still load. Only folders whose name is a UUID are songs — `Backup/`, `_orphaned/` and the
//! marker file are not.

use std::fs;
use std::io;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use crate::domain::{Song, SongId, Timestamp, parse_timestamp};

use super::{StoreError, paths, write};

/// One sidebar row. Everything the library needs, without loading documents.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct SongSummary {
    pub id: SongId,
    pub name: String,
    /// Present only when the document carries one.
    pub artist: Option<String>,
    pub created_at: Timestamp,
    pub archived_at: Option<Timestamp>,
    pub section_count: usize,
    pub take_count: usize,
}

impl SongSummary {
    pub fn from_song(song: &Song) -> Self {
        Self {
            id: song.id,
            name: song.name.clone(),
            artist: song.artist.clone(),
            created_at: song.created_at.clone(),
            archived_at: song.archived_at.clone(),
            section_count: song.sections().len(),
            take_count: song.takes.len(),
        }
    }

    /// Soft-deleted songs stay in the projection; Settings lists them under Recently Deleted.
    pub fn is_archived(&self) -> bool {
        self.archived_at.is_some()
    }
}

/// A folder that could not become a row, with a reason suitable for a log line or a banner.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ScanProblem {
    pub path: PathBuf,
    pub reason: String,
}

/// The full result of a scan: rows plus what was skipped.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ScanReport {
    pub songs: Vec<SongSummary>,
    pub skipped: Vec<ScanProblem>,
}

/// Return the rows without the scan diagnostics.
#[cfg(test)]
pub fn scan(root: &Path) -> Result<Vec<SongSummary>, StoreError> {
    Ok(scan_report(root)?.songs)
}

/// Scan with the skipped list attached.
///
/// Newest first (the shipped sidebar order), unparseable dates last, id as the tie-break so the
/// order is stable across launches.
pub fn scan_report(root: &Path) -> Result<ScanReport, StoreError> {
    let mut report = ScanReport::default();

    let entries = match fs::read_dir(root) {
        Ok(entries) => entries,
        Err(source) if source.kind() == io::ErrorKind::NotFound => return Ok(report),
        Err(source) => return Err(StoreError::io(root, source)),
    };

    for entry in entries {
        let entry = entry.map_err(|source| StoreError::io(root, source))?;
        let file_type = entry
            .file_type()
            .map_err(|source| StoreError::io(entry.path(), source))?;
        if !file_type.is_dir() {
            continue;
        }
        let Some(id) = paths::dir_id(&entry.file_name()) else {
            continue;
        };
        let path = entry.path().join(paths::SONG_FILE);
        match write::read_song(&path) {
            Ok(song) if song.id == id => report.songs.push(SongSummary::from_song(&song)),
            Ok(song) => report.skipped.push(ScanProblem {
                path,
                reason: format!("document id {} does not match folder {id}", song.id),
            }),
            Err(err) if err.is_not_found() => report.skipped.push(ScanProblem {
                path,
                reason: "no song.json (orphan folder)".to_string(),
            }),
            Err(err) => report.skipped.push(ScanProblem {
                path,
                reason: err.to_string(),
            }),
        }
    }

    report.songs.sort_by(|left, right| {
        sort_key(right)
            .cmp(&sort_key(left))
            .then_with(|| left.id.cmp(&right.id))
    });
    Ok(report)
}

fn sort_key(summary: &SongSummary) -> i128 {
    parse_timestamp(&summary.created_at)
        .map(|at| at.unix_timestamp_nanos())
        .unwrap_or(i128::MIN)
}
