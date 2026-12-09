//! One-time import of the SwiftData library (`DemoDeskV2.store`).
//!
//! Read-only, idempotent and all-or-nothing at the document level:
//!
//! 1. If `migrated-v2.json` exists, do nothing.
//! 2. Find the store (next to `Songs/`, per the shipped Swift app). Absent = silent skip.
//! 3. Copy `store{,-wal,-shm}` into `Backup/DemoDeskV2.store.<unix>` **before** reading. The
//!    original is never opened, so it can never be modified.
//! 4. Read the backup and convert every row into a [`Song`] in memory — UUID blobs, Core Data
//!    dates (seconds since 2001-01-01 UTC), the `ZDOCUMENTDATA` JSON and UTF-16 chord offsets.
//! 5. Write each `song.json` atomically (audio files are left exactly where they are), then write
//!    the marker last. An error before step 5 writes nothing; an error during it leaves the
//!    source and the backup intact and the marker absent, so the next launch retries.
//!
//! Verified against the live store on this machine (`ZSONGRECORD` 11 columns, `ZTAKERECORD` 14
//! columns, 16-byte UUID blobs, `ZDOCUMENTDATA` as UTF-8 JSON with Swift's `type` key, take paths
//! already `Takes/Take_5_….m4a`).

use std::fs;
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

use rusqlite::{Connection, OpenFlags};
use serde::{Deserialize, Serialize};
use time::{Duration, OffsetDateTime};
use uuid::Uuid;

use crate::domain::{
    Chord, Line, SCHEMA, SectionId, SectionKind, SectionMark, Song, Take, Timestamp,
    format_timestamp, normalize_chords, utf16_to_byte_offset,
};

use super::{Store, StoreError, paths, write};

/// Seconds between the Unix epoch and Core Data's reference date (2001-01-01T00:00:00Z).
pub const CORE_DATA_EPOCH: i64 = 978_307_200;

/// Bumped only if the marker's meaning changes.
const MARKER_SCHEMA: u32 = 2;

const SONG_COLUMNS: &[&str] = &[
    "Z_PK",
    "ZNAME",
    "ZCREATEDAT",
    "ZDELETEDAT",
    "ZKEYSIGNATURE",
    "ZCAPO",
    "ZBPM",
    "ZTIMESIGNATURE",
    "ZID",
    "ZMAINTAKEID",
    "ZDOCUMENTDATA",
];

const TAKE_COLUMNS: &[&str] = &[
    "Z_PK",
    "ZNUMBER",
    "ZSONG",
    "ZCREATEDAT",
    "ZDURATION",
    "ZTRIMSTART",
    "ZTRIMEND",
    "ZRELATIVEPATH",
    "ZSTARTSECTIONSNAPSHOT",
    "ZID",
    "ZSTARTSECTIONID",
];

/// What the import did. `source`/`backup` are `None` when there was nothing to import or the
/// marker was already present.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct MigrationReport {
    pub source: Option<PathBuf>,
    pub backup: Option<PathBuf>,
    pub songs_imported: usize,
    pub takes_imported: usize,
    /// Songs already present on disk. A retry after a partial import skips them, so an existing
    /// `song.json` (including one edited since the first attempt) is never overwritten.
    pub songs_skipped: usize,
    pub already_migrated: bool,
}

impl MigrationReport {
    /// True when there was no SwiftData store to import (a clean install).
    pub fn skipped(&self) -> bool {
        !self.already_migrated && self.source.is_none()
    }

    /// True when this run wrote documents.
    pub fn imported(&self) -> bool {
        self.songs_imported > 0 || self.takes_imported > 0
    }
}

/// Run the one-time import into `store`. See the module docs for the guarantees.
pub fn run(store: &Store) -> Result<MigrationReport, StoreError> {
    let root = store.root();
    let marker = paths::marker_path(root);
    let mut report = MigrationReport::default();

    if marker.is_file() {
        report.already_migrated = true;
        return Ok(report);
    }

    let Some(source) = locate(root) else {
        return Ok(report);
    };
    report.source = Some(source.clone());

    let backup = backup_store(root, &source)?;
    report.backup = Some(backup.clone());

    // Read a disposable copy so the backup stays byte-identical: SQLite may have to replay the
    // copied WAL, which a read-only connection cannot do on some filesystems.
    let scratch = scratch_copy(&backup)?;
    let songs = read_all(&scratch);
    if let Some(dir) = scratch.parent() {
        let _ = fs::remove_dir_all(dir);
    }
    // Convert the whole store before writing anything: a bad row must not leave a partial import.
    let songs = songs?;
    let takes: usize = songs.iter().map(|song| song.takes.len()).sum();

    let mut imported = 0;
    let mut imported_takes = 0;
    let mut skipped = 0;
    for song in &songs {
        // The marker is written last, so a failed run can leave a complete or partial library
        // behind. A retry must not repeat that work or overwrite anything the user has since
        // edited (or a newer build has written).
        if store.song_file(song.id).is_file() {
            skipped += 1;
            continue;
        }
        store.create(song)?;
        imported += 1;
        imported_takes += song.takes.len();
    }

    let marker_body = Marker {
        schema: MARKER_SCHEMA,
        imported_at: format_timestamp(OffsetDateTime::now_utc()),
        songs: songs.len(),
        takes,
        source: source.display().to_string(),
        backup: backup.display().to_string(),
    };
    // Marker last: its presence is the only claim that the import finished.
    write::write_json_atomic(&marker, &marker_body)?;

    report.songs_imported = imported;
    report.takes_imported = imported_takes;
    report.songs_skipped = skipped;
    Ok(report)
}

#[derive(Serialize)]
struct Marker {
    schema: u32,
    imported_at: Timestamp,
    songs: usize,
    takes: usize,
    source: String,
    backup: String,
}

/// First existing `DemoDeskV2.store` among [`paths::source_candidates`].
pub fn locate(root: &Path) -> Option<PathBuf> {
    paths::source_candidates(root)
        .into_iter()
        .find(|candidate| candidate.is_file())
}

/// Copy the store (and its WAL sidecars) into `Backup/`, returning the copy's base path.
fn backup_store(root: &Path, source: &Path) -> Result<PathBuf, StoreError> {
    let dir = paths::backup_dir(root);
    write::ensure_dir(&dir)?;

    let stamp = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|elapsed| elapsed.as_secs())
        .unwrap_or_default();
    let mut destination = dir.join(format!("{}.{stamp}", paths::SOURCE_STORE));
    let mut attempt = 2;
    while destination.exists() {
        destination = dir.join(format!("{}.{stamp}-{attempt}", paths::SOURCE_STORE));
        attempt += 1;
    }

    copy_file(source, &destination)?;
    for suffix in ["-wal", "-shm"] {
        let from = with_suffix(source, suffix);
        if from.is_file() {
            copy_file(&from, &with_suffix(&destination, suffix))?;
        }
    }
    Ok(destination)
}

fn copy_file(from: &Path, to: &Path) -> Result<(), StoreError> {
    fs::copy(from, to)
        .map(|_| ())
        .map_err(|source| StoreError::Io {
            path: to.to_path_buf(),
            source,
        })
}

fn with_suffix(path: &Path, suffix: &str) -> PathBuf {
    let mut name = path.as_os_str().to_owned();
    name.push(suffix);
    PathBuf::from(name)
}

/// Copy the backup (with sidecars) into a scratch folder used only for reading.
fn scratch_copy(backup: &Path) -> Result<PathBuf, StoreError> {
    let dir = backup.with_file_name(format!(
        ".read-{}-{}",
        std::process::id(),
        SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|elapsed| elapsed.as_nanos())
            .unwrap_or_default()
    ));
    write::ensure_dir(&dir)?;
    let destination = dir.join(paths::SOURCE_STORE);
    let copied = (|| -> Result<(), StoreError> {
        copy_file(backup, &destination)?;
        for suffix in ["-wal", "-shm"] {
            let from = with_suffix(backup, suffix);
            if from.is_file() {
                copy_file(&from, &with_suffix(&destination, suffix))?;
            }
        }
        Ok(())
    })();
    match copied {
        Ok(()) => Ok(destination),
        Err(err) => {
            let _ = fs::remove_dir_all(&dir);
            Err(err)
        }
    }
}

/// The backup is ours to modify: open it read-only when SQLite can (it may need to recover a
/// copied WAL, which read-only mode cannot), else read-write. The original is never opened.
fn open_store(path: &Path) -> Result<Connection, StoreError> {
    Connection::open_with_flags(path, OpenFlags::SQLITE_OPEN_READ_ONLY)
        .or_else(|_| Connection::open(path))
        .map_err(|source| StoreError::Migration {
            path: path.to_path_buf(),
            reason: format!("cannot open the SwiftData copy: {source}"),
        })
}

fn read_all(store: &Path) -> Result<Vec<Song>, StoreError> {
    let conn = open_store(store)?;
    verify_schema(&conn, store, "ZSONGRECORD", SONG_COLUMNS)?;
    verify_schema(&conn, store, "ZTAKERECORD", TAKE_COLUMNS)?;

    let mut songs = Vec::new();
    let mut statement = conn
        .prepare(
            "SELECT Z_PK, ZNAME, ZCREATEDAT, ZDELETEDAT, ZKEYSIGNATURE, ZCAPO, ZBPM, \
                    ZTIMESIGNATURE, ZID, ZMAINTAKEID, ZDOCUMENTDATA \
             FROM ZSONGRECORD ORDER BY ZCREATEDAT, Z_PK",
        )
        .map_err(|source| migration_error(store, format!("prepare ZSONGRECORD: {source}")))?;

    let rows = statement
        .query_map([], |row| {
            Ok(LegacySong {
                pk: row.get(0)?,
                name: row.get(1)?,
                created_at: row.get(2)?,
                deleted_at: row.get(3)?,
                key: row.get(4)?,
                capo: row.get(5)?,
                bpm: row.get(6)?,
                time_signature: row.get(7)?,
                id: row.get(8)?,
                main_take: row.get(9)?,
                document: row.get(10)?,
            })
        })
        .map_err(|source| migration_error(store, format!("read ZSONGRECORD: {source}")))?;

    for row in rows {
        let legacy = row.map_err(|source| migration_error(store, format!("row: {source}")))?;
        let takes = read_takes(&conn, store, legacy.pk)?;
        songs.push(convert_song(legacy, takes, store)?);
    }
    Ok(songs)
}

fn read_takes(conn: &Connection, store: &Path, pk: i64) -> Result<Vec<Take>, StoreError> {
    let mut statement = conn
        .prepare(
            "SELECT ZNUMBER, ZCREATEDAT, ZDURATION, ZTRIMSTART, ZTRIMEND, ZRELATIVEPATH, \
                    ZSTARTSECTIONSNAPSHOT, ZID, ZSTARTSECTIONID \
             FROM ZTAKERECORD WHERE ZSONG = ?1 ORDER BY ZCREATEDAT, ZNUMBER, Z_PK",
        )
        .map_err(|source| migration_error(store, format!("prepare ZTAKERECORD: {source}")))?;

    let rows = statement
        .query_map([pk], |row| {
            Ok(LegacyTake {
                number: row.get(0)?,
                created_at: row.get(1)?,
                duration: row.get(2)?,
                trim_start: row.get(3)?,
                trim_end: row.get(4)?,
                file: row.get(5)?,
                snapshot: row.get(6)?,
                id: row.get(7)?,
                section: row.get(8)?,
            })
        })
        .map_err(|source| migration_error(store, format!("read ZTAKERECORD: {source}")))?;

    let mut takes = Vec::new();
    for row in rows {
        let legacy = row.map_err(|source| migration_error(store, format!("row: {source}")))?;
        takes.push(convert_take(legacy, store)?);
    }
    Ok(takes)
}

fn verify_schema(
    conn: &Connection,
    store: &Path,
    table: &str,
    required: &[&str],
) -> Result<(), StoreError> {
    let mut statement = conn
        .prepare(&format!("PRAGMA table_info({table})"))
        .map_err(|source| migration_error(store, format!("inspect {table}: {source}")))?;
    let columns: Vec<String> = statement
        .query_map([], |row| row.get::<_, String>(1))
        .and_then(|rows| rows.collect::<Result<Vec<String>, _>>())
        .map_err(|source| migration_error(store, format!("inspect {table}: {source}")))?;
    let missing: Vec<&str> = required
        .iter()
        .copied()
        .filter(|required| !columns.iter().any(|column| column == required))
        .collect();
    if missing.is_empty() {
        Ok(())
    } else {
        Err(migration_error(
            store,
            format!("{table} is missing {missing:?} (not a DemoDesk V2 store)"),
        ))
    }
}

fn migration_error(path: &Path, reason: impl Into<String>) -> StoreError {
    StoreError::Migration {
        path: path.to_path_buf(),
        reason: reason.into(),
    }
}

struct LegacySong {
    pk: i64,
    name: Option<String>,
    created_at: Option<f64>,
    deleted_at: Option<f64>,
    key: Option<String>,
    capo: Option<i64>,
    bpm: Option<i64>,
    time_signature: Option<String>,
    id: Option<Vec<u8>>,
    main_take: Option<Vec<u8>>,
    document: Option<Vec<u8>>,
}

struct LegacyTake {
    number: Option<i64>,
    created_at: Option<f64>,
    duration: Option<f64>,
    trim_start: Option<f64>,
    trim_end: Option<f64>,
    file: Option<String>,
    snapshot: Option<String>,
    id: Option<Vec<u8>>,
    section: Option<Vec<u8>>,
}

fn convert_song(legacy: LegacySong, takes: Vec<Take>, store: &Path) -> Result<Song, StoreError> {
    let id = required_uuid(legacy.id.as_deref(), "ZSONGRECORD.ZID", store)?;
    let created_at = core_data_timestamp(legacy.created_at, "ZCREATEDAT", store)?;
    let archived_at = legacy
        .deleted_at
        .map(|seconds| core_data_timestamp(Some(seconds), "ZDELETEDAT", store))
        .transpose()?;
    let main_take = optional_uuid(legacy.main_take.as_deref(), "ZMAINTAKEID", store)?;
    let document = decode_document(legacy.document.as_deref(), store)?;

    let mut song = Song {
        schema: SCHEMA,
        id,
        name: legacy.name.unwrap_or_default(),
        created_at,
        archived_at,
        bpm: legacy.bpm.and_then(bpm),
        key: non_empty(legacy.key),
        capo: legacy.capo.and_then(capo),
        time_signature: non_empty(legacy.time_signature),
        notes: document.notes,
        main_take,
        lines: document.lines,
        takes,
    };
    song.ensure_one_section_with(Uuid::new_v4());
    // `ensure_one_section_with` mints its fallback line with the nil id (domain purity); the
    // migration is the store boundary, so give any such line a fresh stable id.
    for line in &mut song.lines {
        if line.id.is_nil() {
            line.id = Uuid::new_v4();
        }
    }
    song.normalize();
    Ok(song)
}

fn convert_take(legacy: LegacyTake, store: &Path) -> Result<Take, StoreError> {
    Ok(Take {
        id: required_uuid(legacy.id.as_deref(), "ZTAKERECORD.ZID", store)?,
        section: optional_uuid(legacy.section.as_deref(), "ZSTARTSECTIONID", store)?,
        section_snapshot: legacy.snapshot.unwrap_or_default(),
        number: u16::try_from(legacy.number.unwrap_or(0).max(0)).unwrap_or(u16::MAX),
        created_at: core_data_timestamp(legacy.created_at, "ZTAKERECORD.ZCREATEDAT", store)?,
        // Written through unchanged; the audio files are not moved.
        file: legacy.file.unwrap_or_default(),
        duration: legacy.duration.unwrap_or(0.0),
        trim_start: legacy.trim_start.unwrap_or(0.0),
        trim_end: legacy.trim_end.unwrap_or(0.0),
    })
}

// --- value conversions ------------------------------------------------------

fn required_uuid(bytes: Option<&[u8]>, column: &str, store: &Path) -> Result<Uuid, StoreError> {
    let bytes = bytes.ok_or_else(|| migration_error(store, format!("{column} is null")))?;
    // `Uuid::from_slice` accepts binary 16-byte blobs as well as 32/36/45-character text, so a
    // TEXT-affinity copy of the store still imports.
    Uuid::from_slice(bytes).map_err(|source| {
        migration_error(
            store,
            format!("{column} is not a UUID ({} bytes): {source}", bytes.len()),
        )
    })
}

fn optional_uuid(
    bytes: Option<&[u8]>,
    column: &str,
    store: &Path,
) -> Result<Option<Uuid>, StoreError> {
    match bytes {
        None | Some([]) => Ok(None),
        Some(bytes) => required_uuid(Some(bytes), column, store).map(Some),
    }
}

/// Core Data stores seconds relative to 2001-01-01T00:00:00Z; the document stores RFC3339.
fn core_data_timestamp(
    seconds: Option<f64>,
    column: &str,
    store: &Path,
) -> Result<Timestamp, StoreError> {
    let seconds = seconds.ok_or_else(|| migration_error(store, format!("{column} is null")))?;
    if !seconds.is_finite() {
        return Err(migration_error(
            store,
            format!("{column} is not a finite date: {seconds}"),
        ));
    }
    let unix = seconds + CORE_DATA_EPOCH as f64;
    let at = OffsetDateTime::UNIX_EPOCH + Duration::seconds_f64(unix);
    Ok(format_timestamp(at))
}

/// Swift clamps BPM to 40…=240 in its UI; anything outside that never came from the UI.
fn bpm(value: i64) -> Option<u16> {
    u16::try_from(value)
        .ok()
        .filter(|value| (40..=240).contains(value))
}

/// Capo is 0…=12. Zero is "no capo" and is kept as written.
fn capo(value: i64) -> Option<u8> {
    u8::try_from(value).ok().filter(|value| *value <= 12)
}

fn non_empty(value: Option<String>) -> Option<String> {
    value.filter(|text| !text.trim().is_empty())
}

// --- document JSON ----------------------------------------------------------

/// Swift's `SongDocument` as written into `ZDOCUMENTDATA` (keys `sections`, `notes`, `type`,
/// `offset`). Kotlin-free and tolerant: unknown section types become `Custom`.
#[derive(Deserialize)]
struct LegacyDocument {
    #[serde(default)]
    notes: String,
    #[serde(default)]
    sections: Vec<LegacySection>,
}

#[derive(Deserialize)]
struct LegacySection {
    #[serde(default)]
    id: Option<SectionId>,
    #[serde(rename = "type", default)]
    kind: String,
    #[serde(default)]
    title: String,
    #[serde(default)]
    lines: Vec<LegacyLine>,
}

#[derive(Deserialize)]
struct LegacyLine {
    #[serde(default)]
    lyrics: String,
    #[serde(default)]
    chords: Vec<LegacyChord>,
}

#[derive(Deserialize)]
struct LegacyChord {
    #[serde(default)]
    offset: i64,
    #[serde(default)]
    name: String,
}

/// Decoded flat lines, ready for [`convert_song`].
struct DecodedDocument {
    notes: String,
    lines: Vec<Line>,
}

fn decode_document(bytes: Option<&[u8]>, store: &Path) -> Result<DecodedDocument, StoreError> {
    // Swift's `SongRecord.encode` writes `Data()` when encoding fails; treat that as empty,
    // but never silently drop bytes that claim to be JSON.
    let Some(bytes) = bytes.filter(|bytes| !bytes.is_empty()) else {
        return Ok(DecodedDocument {
            notes: String::new(),
            lines: Vec::new(),
        });
    };
    let document: LegacyDocument = serde_json::from_slice(bytes).map_err(|source| {
        migration_error(store, format!("ZDOCUMENTDATA is not a document: {source}"))
    })?;
    Ok(DecodedDocument {
        notes: document.notes,
        lines: document
            .sections
            .into_iter()
            .flat_map(convert_section)
            .collect(),
    })
}

fn convert_section(legacy: LegacySection) -> Vec<Line> {
    let mark = SectionMark {
        id: legacy.id.unwrap_or_else(Uuid::new_v4),
        kind: section_kind(&legacy.kind),
        title: legacy.title,
    };
    let mut lines: Vec<Line> = legacy.lines.into_iter().map(convert_line).collect();
    if lines.is_empty() {
        lines.push(Line {
            id: Uuid::new_v4(),
            lyrics: String::new(),
            chords: Vec::new(),
            section: Some(mark),
        });
    } else {
        lines[0].section = Some(mark);
    }
    lines
}

fn section_kind(raw: &str) -> SectionKind {
    match raw.trim() {
        "Intro" => SectionKind::Intro,
        "Verse" => SectionKind::Verse,
        "Pre-Chorus" | "PreChorus" => SectionKind::PreChorus,
        "Chorus" => SectionKind::Chorus,
        "Bridge" => SectionKind::Bridge,
        "Outro" => SectionKind::Outro,
        _ => SectionKind::Custom,
    }
}

fn convert_line(legacy: LegacyLine) -> Line {
    let lyrics = legacy.lyrics;
    let mut chords = Vec::with_capacity(legacy.chords.len());
    for chord in legacy.chords {
        let name = chord.name.trim();
        if name.is_empty() {
            continue;
        }
        // Swift offsets are UTF-16 code units; the document is UTF-8 bytes.
        let utf16 = u32::try_from(chord.offset.max(0)).unwrap_or(u32::MAX);
        chords.push(Chord {
            at: utf16_to_byte_offset(&lyrics, utf16),
            name: name.to_string(),
        });
    }
    let mut line = Line {
        id: Uuid::new_v4(),
        lyrics,
        chords,
        section: None,
    };
    // Clamp, sort, drop duplicates and blanks — the same rule the editor applies.
    normalize_chords(&mut line);
    line
}
