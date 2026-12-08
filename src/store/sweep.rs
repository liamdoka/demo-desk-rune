//! Launch housekeeping: `.part` leftovers, crash temp files, orphan folders and archive expiry.
//!
//! Everything here is best-effort: a problem is recorded, never fatal, because the library must
//! still open. Nothing rewrites a `song.json` — takes whose file is missing are only counted
//! (and dropped from the in-memory projection by [`super::Store::prune_missing_takes`]) until the
//! user edits the song, exactly as the brief requires.

use std::fs;
use std::io;
use std::path::{Path, PathBuf};

use time::{Duration, OffsetDateTime};

use crate::domain::{Song, parse_timestamp};

use super::{paths, write};

/// What one sweep changed, for logging and for tests.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct SweepReport {
    /// Song folders visited (documents that parsed).
    pub songs_scanned: usize,
    /// `*.part` files removed (in-flight recordings from a crash or a quit mid-record).
    pub parts_deleted: usize,
    /// `*.tmp` files removed (a crashed atomic write).
    pub temp_files_deleted: usize,
    /// Folders without `song.json` moved into `Songs/_orphaned/`.
    pub orphans_quarantined: usize,
    /// Archived songs older than 30 days moved to the Trash (or deleted).
    pub archived_expired: usize,
    /// Takes whose audio file is gone. Counted, never rewritten.
    pub missing_takes: usize,
    /// Human-readable failures; the sweep kept going.
    pub problems: Vec<String>,
}

impl SweepReport {
    /// Whether anything actually changed on disk.
    pub fn is_clean(&self) -> bool {
        self.parts_deleted == 0
            && self.temp_files_deleted == 0
            && self.orphans_quarantined == 0
            && self.archived_expired == 0
    }
}

/// Sweep the songs root at `now` (injected, so archive expiry is testable).
pub fn sweep(root: &Path, now: OffsetDateTime) -> SweepReport {
    let mut report = SweepReport::default();

    let entries = match fs::read_dir(root) {
        Ok(entries) => entries,
        Err(source) if source.kind() == io::ErrorKind::NotFound => return report,
        Err(source) => {
            report
                .problems
                .push(format!("read {}: {source}", root.display()));
            return report;
        }
    };

    let mut song_dirs = Vec::new();
    for entry in entries {
        let entry = match entry {
            Ok(entry) => entry,
            Err(source) => {
                report
                    .problems
                    .push(format!("read {}: {source}", root.display()));
                continue;
            }
        };
        match entry.file_type() {
            Ok(file_type) if file_type.is_dir() => {}
            Ok(_) => continue,
            Err(source) => {
                report
                    .problems
                    .push(format!("stat {}: {source}", entry.path().display()));
                continue;
            }
        }
        // Only UUID folders are songs; `_orphaned/`, `Backup/` and friends are left alone.
        if paths::dir_id(&entry.file_name()).is_some() {
            song_dirs.push(entry.path());
        }
    }

    for dir in song_dirs {
        if !dir.join(paths::SONG_FILE).is_file() {
            quarantine(root, &dir, &mut report);
            continue;
        }
        sweep_files(&dir, &mut report);
        let song = match write::read_json::<Song>(&dir.join(paths::SONG_FILE)) {
            Ok(song) => song,
            Err(err) => {
                report.problems.push(format!(
                    "skip {}: {err} (left untouched)",
                    dir.join(paths::SONG_FILE).display()
                ));
                continue;
            }
        };
        report.songs_scanned += 1;

        for take in &song.takes {
            let exists = paths::relative_file(&take.file)
                .map(|relative| dir.join(relative).is_file())
                .unwrap_or(false);
            if !exists {
                report.missing_takes += 1;
            }
        }

        if is_expired(&song, now) {
            match write::trash(&dir) {
                Ok(()) => report.archived_expired += 1,
                Err(err) => report
                    .problems
                    .push(format!("expire {}: {err}", dir.display())),
            }
        }
    }

    report
}

/// True when the song is archived and `now` is more than [`paths::ARCHIVE_TTL_DAYS`] later.
///
/// An unparseable `archived_at` keeps the folder: never destroy data on a date we cannot read.
pub fn is_expired(song: &Song, now: OffsetDateTime) -> bool {
    let Some(archived_at) = song.archived_at.as_deref() else {
        return false;
    };
    match parse_timestamp(archived_at) {
        Some(at) => now - at > Duration::days(paths::ARCHIVE_TTL_DAYS),
        None => false,
    }
}

/// Delete `*.part` and `*.tmp` under one song folder, then drop an empty `.part/` directory.
fn sweep_files(dir: &Path, report: &mut SweepReport) {
    let mut stack = vec![dir.to_path_buf()];
    while let Some(current) = stack.pop() {
        let entries = match fs::read_dir(&current) {
            Ok(entries) => entries,
            Err(source) => {
                report
                    .problems
                    .push(format!("read {}: {source}", current.display()));
                continue;
            }
        };
        for entry in entries {
            let entry = match entry {
                Ok(entry) => entry,
                Err(source) => {
                    report
                        .problems
                        .push(format!("read {}: {source}", current.display()));
                    continue;
                }
            };
            let path = entry.path();
            let file_type = match entry.file_type() {
                Ok(file_type) => file_type,
                Err(source) => {
                    report
                        .problems
                        .push(format!("stat {}: {source}", path.display()));
                    continue;
                }
            };
            if file_type.is_dir() {
                stack.push(path);
                continue;
            }
            let is_part = write::is_part(&path);
            if is_part || write::is_temp(&path) {
                match fs::remove_file(&path) {
                    Ok(()) if is_part => report.parts_deleted += 1,
                    Ok(()) => report.temp_files_deleted += 1,
                    Err(source) => report
                        .problems
                        .push(format!("remove {}: {source}", path.display())),
                }
            }
        }
    }

    // A `.part/` folder with nothing left in it is noise; a non-empty one is kept (the files in
    // it are not ours to judge).
    let part = dir.join(paths::PART_DIR);
    if part.is_dir() {
        let _ = fs::remove_dir(&part);
    }
}

/// Move a folder without `song.json` into `Songs/_orphaned/`, name-collision safe.
fn quarantine(root: &Path, dir: &Path, report: &mut SweepReport) {
    let orphans = paths::orphan_dir(root);
    if let Err(err) = write::ensure_dir(&orphans) {
        report
            .problems
            .push(format!("create {}: {err}", orphans.display()));
        return;
    }
    let Some(name) = dir.file_name() else {
        return;
    };
    let mut destination = orphans.join(name);
    let mut attempt = 2;
    while destination.exists() {
        destination = orphans.join(format!("{}-{attempt}", name.to_string_lossy()));
        attempt += 1;
    }
    match fs::rename(dir, &destination) {
        Ok(()) => report.orphans_quarantined += 1,
        Err(source) => report.problems.push(format!(
            "quarantine {} -> {}: {source}",
            dir.display(),
            destination.display()
        )),
    }
}

/// Paths of all `*.part` files under `root`; used by tests and by the recorder guard.
pub fn part_files(root: &Path) -> Vec<PathBuf> {
    let mut found = Vec::new();
    let mut stack = vec![root.to_path_buf()];
    while let Some(current) = stack.pop() {
        let Ok(entries) = fs::read_dir(&current) else {
            continue;
        };
        for entry in entries.flatten() {
            let path = entry.path();
            match entry.file_type() {
                Ok(file_type) if file_type.is_dir() => stack.push(path),
                Ok(_) if write::is_part(&path) => found.push(path),
                _ => {}
            }
        }
    }
    found.sort();
    found
}
