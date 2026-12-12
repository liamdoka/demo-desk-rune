//! Crash-safe writes: temp in the same directory, sync the file, rename, sync the directory.
//!
//! The previous `song.json` is never truncated or written in place. A failure before the rename
//! leaves the old file untouched and removes the temp; `sweep` deletes any temp a crash left.

use std::fs::{self, File};
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

use serde::{Deserialize, Serialize};
use uuid::Uuid;

use crate::domain::{Chord, Line, SCHEMA, SectionId, SectionKind, SectionMark, Song, Take};

use super::StoreError;

static NEXT_TEMP: AtomicU64 = AtomicU64::new(0);

/// Create `dir` (and its parents). Idempotent.
pub fn ensure_dir(dir: &Path) -> Result<(), StoreError> {
    match fs::create_dir_all(dir) {
        Ok(()) => Ok(()),
        Err(source) => Err(StoreError::io(dir, source)),
    }
}

/// Read one `song.json`, enforcing the schema floor.
///
/// Every document read goes through here: [`super::Store::load`], the launch scan and the sweep.
/// A future schema is a typed error, never a partial read, and the file is never rewritten.
///
/// Schema v1 documents (the `sections` container tree) convert in memory to the current flat-line
/// model: each section's lines flatten in order, the first line of each section carries its
/// [`SectionMark`], an empty section becomes one marked empty line, and chord byte offsets and
/// take ids/snapshots are preserved. Schema 2 documents default the schema 3 `transpose` field to
/// zero. The file on disk is left untouched until the next save, which writes the current schema.
pub fn read_song(path: &Path) -> Result<Song, StoreError> {
    let bytes = match fs::read(path) {
        Ok(bytes) => bytes,
        Err(source) => return Err(StoreError::io(path, source)),
    };
    let value: serde_json::Value =
        serde_json::from_slice(&bytes).map_err(|source| StoreError::json(path, source))?;
    let schema = value
        .get("schema")
        .and_then(serde_json::Value::as_u64)
        .unwrap_or(1);
    if schema > u64::from(SCHEMA) {
        return Err(StoreError::FutureSchema {
            path: path.to_path_buf(),
            found: u32::try_from(schema).unwrap_or(u32::MAX),
            supported: SCHEMA,
        });
    }
    let has_lines = value.get("lines").is_some();
    let song = if has_lines {
        let mut song = serde_json::from_value::<Song>(value)
            .map_err(|source| StoreError::json(path, source))?;
        // The flat shape is schema 2+ even when a hand-edited file omitted the version; saving
        // must always write the current schema.
        song.schema = SCHEMA;
        song
    } else {
        let legacy: SongV1 =
            serde_json::from_value(value).map_err(|source| StoreError::json(path, source))?;
        song_v1_to_v2(legacy)
    };
    Ok(song)
}

/// The v1 (`sections` containers) document shape, read only so it can convert in memory.
#[derive(Deserialize)]
struct SongV1 {
    #[serde(default)]
    id: crate::domain::SongId,
    #[serde(default)]
    name: String,
    #[serde(default)]
    created_at: String,
    #[serde(default)]
    archived_at: Option<String>,
    #[serde(default)]
    bpm: Option<u16>,
    #[serde(default)]
    key: Option<String>,
    #[serde(default)]
    capo: Option<u8>,
    #[serde(default)]
    time_signature: Option<String>,
    #[serde(default)]
    notes: String,
    #[serde(default)]
    main_take: Option<crate::domain::TakeId>,
    #[serde(default)]
    sections: Vec<SectionV1>,
    #[serde(default)]
    takes: Vec<Take>,
}

#[derive(Deserialize)]
struct SectionV1 {
    #[serde(default)]
    id: SectionId,
    #[serde(default)]
    kind: SectionKind,
    #[serde(default)]
    title: String,
    #[serde(default)]
    lines: Vec<LineV1>,
}

#[derive(Deserialize)]
struct LineV1 {
    #[serde(default)]
    lyrics: String,
    #[serde(default)]
    chords: Vec<Chord>,
}

fn song_v1_to_v2(legacy: SongV1) -> Song {
    let mut lines: Vec<Line> = Vec::new();
    for section in legacy.sections {
        let mark = SectionMark {
            id: section.id,
            kind: section.kind,
            title: section.title,
        };
        if section.lines.is_empty() {
            lines.push(Line {
                id: Uuid::new_v4(),
                lyrics: String::new(),
                chords: Vec::new(),
                section: Some(mark),
            });
            continue;
        }
        for (index, line) in section.lines.into_iter().enumerate() {
            lines.push(Line {
                id: Uuid::new_v4(),
                lyrics: line.lyrics,
                chords: line.chords,
                section: (index == 0).then(|| mark.clone()),
            });
        }
    }
    if lines.is_empty() {
        lines.push(Line {
            id: Uuid::new_v4(),
            lyrics: String::new(),
            chords: Vec::new(),
            section: Some(SectionMark {
                id: Uuid::new_v4(),
                kind: SectionKind::Verse,
                title: "Verse 1".to_string(),
            }),
        });
    }
    Song {
        schema: SCHEMA,
        id: legacy.id,
        name: legacy.name,
        artist: None,
        created_at: legacy.created_at,
        archived_at: legacy.archived_at,
        bpm: legacy.bpm,
        key: legacy.key,
        capo: legacy.capo,
        transpose: 0,
        time_signature: legacy.time_signature,
        notes: legacy.notes,
        main_take: legacy.main_take,
        lines,
        takes: legacy.takes,
    }
}

/// Encode `value` and write it atomically to `path`.
pub fn write_json_atomic<T: Serialize + ?Sized>(path: &Path, value: &T) -> Result<(), StoreError> {
    let bytes = serde_json::to_vec(value).map_err(|source| StoreError::json(path, source))?;
    write_bytes_atomic(path, &bytes)
}

/// Write `bytes` atomically to `path` (temp beside it → flush → `sync_all` → rename → sync dir).
pub fn write_bytes_atomic(path: &Path, bytes: &[u8]) -> Result<(), StoreError> {
    let dir = parent_dir(path);
    ensure_dir(dir)?;
    replace_file(path, &temp_path(path), bytes).map_err(|source| StoreError::io(path, source))?;
    sync_dir(dir).map_err(|source| StoreError::io(path, source))
}

pub enum ExportWrite {
    Saved,
    DirectorySyncFailed(StoreError),
}

/// Export to the chosen directory. Once the rename commits, a directory sync error is a
/// durability warning: the new file is already in place.
pub fn write_export(path: &Path, text: &str) -> Result<ExportWrite, StoreError> {
    let bytes = text.as_bytes();
    let result = replace_file(path, &temp_path(path), bytes);
    #[cfg(target_os = "macos")]
    let result = match result {
        // NSSavePanel can grant write access to the selected file without granting permission
        // to create a sibling. Foundation provides a staging directory on the destination volume.
        Err(error) if error.kind() == io::ErrorKind::PermissionDenied => {
            replace_from_macos_staging(path, bytes)
        }
        result => result,
    };
    result.map_err(|source| StoreError::io(path, source))?;
    Ok(match sync_dir(parent_dir(path)) {
        Ok(()) => ExportWrite::Saved,
        Err(source) => ExportWrite::DirectorySyncFailed(StoreError::io(path, source)),
    })
}

fn parent_dir(path: &Path) -> &Path {
    path.parent()
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or_else(|| Path::new("."))
}

#[cfg(target_os = "macos")]
fn replace_from_macos_staging(path: &Path, bytes: &[u8]) -> io::Result<()> {
    use objc2_foundation::{NSFileManager, NSSearchPathDirectory, NSSearchPathDomainMask, NSURL};

    let dir = objc2::rc::autoreleasepool(|_| {
        let url = NSURL::from_file_path(path)
            .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidInput, "invalid export path"))?;
        NSFileManager::defaultManager()
            .URLForDirectory_inDomain_appropriateForURL_create_error(
                NSSearchPathDirectory::ItemReplacementDirectory,
                NSSearchPathDomainMask::UserDomainMask,
                Some(&url),
                true,
            )
            .map_err(|error| io::Error::other(error.localizedDescription().to_string()))?
            .to_file_path()
            .ok_or_else(|| io::Error::other("no export staging path"))
    })?;
    let result = replace_file(path, &dir.join("lyrics.tmp"), bytes);
    let _ = fs::remove_dir(dir);
    result
}

fn replace_file(path: &Path, temp: &Path, bytes: &[u8]) -> io::Result<()> {
    // Clean up only files we created ourselves.
    let mut file = File::create_new(temp)?;
    let result = (move || -> io::Result<()> {
        file.write_all(bytes)?;
        file.flush()?;
        // The bytes must reach the disk before the rename, or a crash can leave a named but
        // empty file, which is worse than the old one.
        file.sync_all()?;
        drop(file);
        Ok(())
    })();
    let result = result.and_then(|()| fs::rename(temp, path));
    if result.is_err() {
        let _ = fs::remove_file(temp);
    }
    result
}

/// Copy `source` to `path` through the same temp → flush → sync → rename path as a document.
///
/// Used by Locate Audio to repair a take that points at a missing file. The destination is
/// replaced only after the complete copy has reached the disk.
pub fn copy_file_atomic(source: &Path, path: &Path) -> Result<(), StoreError> {
    let dir = parent_dir(path);
    ensure_dir(dir)?;
    let temp = temp_path(path);
    let result = (|| -> io::Result<()> {
        let mut input = File::open(source)?;
        let mut output = File::create_new(&temp)?;
        io::copy(&mut input, &mut output)?;
        output.flush()?;
        output.sync_all()?;
        drop(output);
        fs::rename(&temp, path)
    })();
    if result.is_err() {
        let _ = fs::remove_file(&temp);
    }
    result.map_err(|source| StoreError::io(path, source))?;
    sync_dir(dir).map_err(|source| StoreError::io(path, source))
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
    parent_dir(path).join(format!(".demo-desk.{}.{seq}.tmp", std::process::id()))
}

#[cfg(unix)]
fn sync_dir(dir: &Path) -> io::Result<()> {
    File::open(dir)?.sync_all()
}

#[cfg(not(unix))]
fn sync_dir(_dir: &Path) -> io::Result<()> {
    Ok(())
}
