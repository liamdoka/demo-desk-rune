//! Every path the store and its neighbours use, in one place.
//!
//! Layout (ADR-6), with `root` = `<AppDirs::data>/Songs`:
//!
//! ```text
//! <data>/                            # beside a root named `Songs`: marker + backups
//!   Songs/                           # root
//!     <SONG-UUID>/song.json
//!     <SONG-UUID>/Takes/*.m4a
//!     <SONG-UUID>/Takes/*.peaks.json
//!     <SONG-UUID>/.part/recording.part
//!     _orphaned/<SONG-UUID>/         # quarantined by `sweep`
//!   Backup/DemoDeskV2.store.<unix>   # pre-migration copy, never deleted
//!   migrated-v2.json                 # migration marker, written last
//! ```
//!
//! Song folders are named with the **uppercase** hyphenated UUID because that is what the shipped
//! Swift app wrote (`UUID().uuidString`), so the import lands `song.json` in the existing audio
//! folder instead of beside it.

use std::ffi::OsStr;
use std::path::{Component, Path, PathBuf};

use uuid::Uuid;

use super::StoreError;

/// Bundle identifier: the same one the Swift app used, so both find the same Application Support
/// folder (inside the sandbox container when sandboxed, without naming `Containers`).
pub const APP_ID: &str = "liamdoka.demo-desk";

pub const SONGS_DIR: &str = "Songs";
pub const SONG_FILE: &str = "song.json";
pub const TAKES_DIR: &str = "Takes";
pub const PART_DIR: &str = ".part";
/// Fixed in-flight recording name inside [`PART_DIR`] (Swift wrote `recording.part` too).
pub const PART_FILE: &str = "recording.part";
pub const ORPHAN_DIR: &str = "_orphaned";
pub const BACKUP_DIR: &str = "Backup";
pub const MIGRATION_MARKER: &str = "migrated-v2.json";
/// The SwiftData store the one-time import reads (never writes).
pub const SOURCE_STORE: &str = "DemoDeskV2.store";
/// Archived songs are purged this many days after `archived_at`.
pub const ARCHIVE_TTL_DAYS: i64 = 30;

/// `<AppDirs::data>` for the app, from the process environment.
pub fn app_data_dir() -> Result<PathBuf, StoreError> {
    rune::dirs::AppDirs::new(APP_ID)
        .map(|dirs| dirs.data().to_path_buf())
        .ok_or(StoreError::NoDataDir)
}

/// The production songs root: `<AppDirs::data>/Songs`.
pub fn songs_root() -> Result<PathBuf, StoreError> {
    Ok(app_data_dir()?.join(SONGS_DIR))
}

/// Where the migration marker and the backups go.
///
/// A root that is itself called `Songs` (production, and every test root built the same way) keeps
/// them beside it; any other root is treated as the data folder, so passing a bare temp directory
/// never writes outside it.
pub fn data_dir(root: &Path) -> &Path {
    if root.file_name() != Some(OsStr::new(SONGS_DIR)) {
        return root;
    }
    root.parent()
        .filter(|parent| !parent.as_os_str().is_empty())
        .unwrap_or(root)
}

/// Folder name for a song id: uppercase, like `UUID().uuidString`.
pub fn song_name(id: Uuid) -> String {
    id.hyphenated().to_string().to_uppercase()
}

/// The id in a song folder name, if the name is a UUID.
pub fn dir_id(name: &OsStr) -> Option<Uuid> {
    Uuid::parse_str(name.to_str()?).ok()
}

pub fn song_dir(root: &Path, id: Uuid) -> PathBuf {
    root.join(song_name(id))
}

pub fn song_file(root: &Path, id: Uuid) -> PathBuf {
    song_dir(root, id).join(SONG_FILE)
}

pub fn takes_dir(root: &Path, id: Uuid) -> PathBuf {
    song_dir(root, id).join(TAKES_DIR)
}

/// Absolute path of a take file stored relative to the song folder (`Takes/Take_5_….m4a`).
///
/// The string is persisted verbatim and never recomputed; this only joins it. Use
/// [`relative_file`] when the value comes from outside (delete, reveal) to reject traversal.
pub fn take_path(root: &Path, id: Uuid, file: &str) -> PathBuf {
    song_dir(root, id).join(file)
}

/// Check a stored relative file path before touching the disk: no absolute paths, no `..`.
pub fn relative_file(file: &str) -> Result<&Path, StoreError> {
    let path = Path::new(file);
    if file.is_empty()
        || path.is_absolute()
        || !path
            .components()
            .all(|part| matches!(part, Component::Normal(_)))
    {
        return Err(StoreError::Corrupt {
            path: PathBuf::from(file),
            reason: "take file is not a relative path inside the song folder".to_string(),
        });
    }
    Ok(path)
}

/// The in-flight recording folder for a song (`Songs/<uuid>/.part/`).
pub fn part_dir(root: &Path, id: Uuid) -> PathBuf {
    song_dir(root, id).join(PART_DIR)
}

/// The fixed in-flight recording file: pass this to the recorder, then rename it to a take path.
pub fn part_path(root: &Path, id: Uuid) -> PathBuf {
    part_dir(root, id).join(PART_FILE)
}

pub fn orphan_dir(root: &Path) -> PathBuf {
    root.join(ORPHAN_DIR)
}

pub fn backup_dir(root: &Path) -> PathBuf {
    data_dir(root).join(BACKUP_DIR)
}

pub fn marker_path(root: &Path) -> PathBuf {
    data_dir(root).join(MIGRATION_MARKER)
}

/// Where the SwiftData store may be, in preference order.
///
/// The research finding placed it at `data()/DemoDeskV2.store`; the shipped Swift app actually
/// used `FileManager…applicationSupportDirectory/DemoDeskV2.store`, i.e. the bundle-id folder's
/// **parent** (verified on this machine: `…/Application Support/DemoDeskV2.store`, with the audio
/// under `…/Application Support/liamdoka.demo-desk/Songs/`). Both are checked, in-bundle first.
pub fn source_candidates(root: &Path) -> Vec<PathBuf> {
    let data = data_dir(root);
    let mut candidates = vec![data.join(SOURCE_STORE)];
    // Only the real app folder gets the parent lookup: a temp test root must never pick up a
    // store that happens to sit beside it.
    if data.file_name() == Some(OsStr::new(APP_ID))
        && let Some(parent) = data.parent()
    {
        let sibling = parent.join(SOURCE_STORE);
        if sibling != candidates[0] {
            candidates.push(sibling);
        }
    }
    candidates
}

#[cfg(test)]
mod tests {
    use std::path::Path;

    use super::{
        dir_id, part_path, relative_file, song_dir, song_name, source_candidates, take_path,
    };

    #[test]
    fn song_folders_are_uppercase_and_round_trip() {
        let id = uuid::Uuid::parse_str("ce7715b4-5100-4a05-b5a0-de57fa4bd554").unwrap_or_default();
        assert_eq!(song_name(id), "CE7715B4-5100-4A05-B5A0-DE57FA4BD554");
        assert_eq!(dir_id(std::ffi::OsStr::new(&song_name(id))), Some(id));
        assert_eq!(dir_id(std::ffi::OsStr::new("Songs")), None);
    }

    #[test]
    fn take_and_part_paths_sit_under_the_song_folder() {
        let root = Path::new("/tmp/root");
        let id = uuid::Uuid::nil();
        assert_eq!(
            take_path(root, id, "Takes/a.m4a"),
            song_dir(root, id).join("Takes/a.m4a")
        );
        assert_eq!(
            part_path(root, id),
            song_dir(root, id).join(".part").join("recording.part")
        );
    }

    #[test]
    fn relative_files_reject_traversal() {
        assert!(relative_file("Takes/a.m4a").is_ok());
        assert!(relative_file("../song.json").is_err());
        assert!(relative_file("/etc/passwd").is_err());
        assert!(relative_file("").is_err());
    }

    #[test]
    fn source_store_is_beside_the_songs_root_and_in_it() {
        let candidates = source_candidates(Path::new("/data/liamdoka.demo-desk/Songs"));
        assert_eq!(
            candidates[0],
            Path::new("/data/liamdoka.demo-desk/DemoDeskV2.store")
        );
        assert_eq!(candidates[1], Path::new("/data/DemoDeskV2.store"));
    }
}
