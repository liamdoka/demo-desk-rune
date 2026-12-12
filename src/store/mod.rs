//! Document persistence, library scanning, housekeeping and SwiftData import.
//!
//! Blocking filesystem work runs on workers. A [`Store`] holds the songs root and can be cloned
//! into a worker job.

pub mod paths;
pub mod session;

mod migrate;
mod scan;
mod sweep;
mod write;

#[cfg(test)]
mod tests;

use std::collections::BTreeMap;
use std::fmt;
use std::io;
use std::path::{Path, PathBuf};

use serde::Serialize;
use time::OffsetDateTime;
use uuid::Uuid;

use crate::domain::{SectionId, Song, SongId, Timestamp};

pub use migrate::MigrationReport;
pub use scan::{ScanProblem, ScanReport, SongSummary};
pub use sweep::SweepReport;
pub use write::{ExportWrite, write_export};

/// What emptying Recently Deleted removed, and what it could not.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct PurgeReport {
    pub deleted: Vec<SongId>,
    pub problems: Vec<String>,
}

/// Everything that can go wrong talking to the store, with the path that caused it.
#[derive(Debug)]
pub enum StoreError {
    /// No home folder, so no Application Support folder to put documents in.
    NoDataDir,
    Io {
        path: PathBuf,
        source: io::Error,
    },
    Json {
        path: PathBuf,
        source: serde_json::Error,
    },
    /// A document written by a newer build. Reading it would silently discard the semantics that
    /// version added, so every load and scan path refuses it and leaves the bytes untouched.
    FutureSchema {
        path: PathBuf,
        found: u32,
        supported: u32,
    },
    /// A document or take path that is malformed, not a transport failure.
    Corrupt {
        path: PathBuf,
        reason: String,
    },
    /// The SwiftData import could not proceed. The source and backup are untouched.
    Migration {
        path: PathBuf,
        reason: String,
    },
    /// A preference could not be saved. Documents are never kept in prefs.
    Settings {
        reason: String,
    },
}

impl StoreError {
    pub(crate) fn io(path: impl Into<PathBuf>, source: io::Error) -> Self {
        Self::Io {
            path: path.into(),
            source,
        }
    }

    pub(crate) fn json(path: impl Into<PathBuf>, source: serde_json::Error) -> Self {
        Self::Json {
            path: path.into(),
            source,
        }
    }

    /// Whether the failure is simply "the file isn't there" (an orphan folder, a fresh install).
    pub fn is_not_found(&self) -> bool {
        matches!(
            self,
            Self::Io { source, .. } if source.kind() == io::ErrorKind::NotFound
        )
    }
}

impl fmt::Display for StoreError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::NoDataDir => write!(formatter, "no application support folder"),
            Self::Io { path, source } => write!(formatter, "{}: {source}", path.display()),
            Self::Json { path, source } => {
                write!(formatter, "{}: invalid document ({source})", path.display())
            }
            Self::FutureSchema {
                path,
                found,
                supported,
            } => write!(
                formatter,
                "{}: document schema {found} is newer than this build supports ({supported}); \
                 it was written by a newer version of Demo Desk",
                path.display()
            ),
            Self::Corrupt { path, reason } => write!(formatter, "{}: {reason}", path.display()),
            Self::Migration { path, reason } => {
                write!(formatter, "migration from {}: {reason}", path.display())
            }
            Self::Settings { reason } => write!(formatter, "preferences: {reason}"),
        }
    }
}

impl std::error::Error for StoreError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::Io { source, .. } => Some(source),
            Self::Json { source, .. } => Some(source),
            _ => None,
        }
    }
}

/// Per-song store rooted at the songs directory (`<AppDirs::data>/Songs`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Store {
    root: PathBuf,
}

impl Store {
    /// A fixture store outside the actual library. Script runners supply a separate data root;
    /// interactive scenes without one use a private scratch directory.
    pub fn for_scene(name: &str) -> Self {
        let base = rune::dirs::AppDirs::new(paths::APP_ID)
            .filter(|dirs| !cfg!(test) && dirs.is_rooted())
            .map_or_else(
                || std::env::temp_dir().join(format!("demo-desk-scene-{}", Uuid::new_v4())),
                |dirs| dirs.data().join("Scenes"),
            );
        Self::with_root(base.join(name).join(paths::SONGS_DIR))
    }

    /// The production store: `<AppDirs::data("liamdoka.demo-desk")>/Songs`.
    ///
    /// Resolves through `RUNE_DIRS_ROOT`, so a headless run or a test script is isolated without
    /// any global state.
    ///
    /// Under `cfg(test)` it is deliberately unavailable: every test must inject a [`Store`]
    /// rooted in its own temp directory, so a forgotten injection can never fall through to the
    /// developer's real song library. Test builds therefore report [`StoreError::NoDataDir`].
    pub fn open() -> Result<Self, StoreError> {
        #[cfg(test)]
        {
            Err(StoreError::NoDataDir)
        }
        #[cfg(not(test))]
        {
            Ok(Self {
                root: paths::songs_root()?,
            })
        }
    }

    /// A store at `root` (the songs folder, not its parent) for tests and scenes.
    ///
    /// A root named `Songs` keeps the migration marker and backups beside it, mirroring
    /// production (`<data>/Songs` beside `<data>/migrated-v2.json` and `<data>/Backup/`); any
    /// other root is treated as the data folder, so a bare temp directory stays isolated.
    pub fn with_root(root: impl Into<PathBuf>) -> Self {
        Self { root: root.into() }
    }

    /// The songs folder.
    pub fn root(&self) -> &Path {
        &self.root
    }

    /// The app data folder that holds `Songs/`, the marker and `Backup/`.
    #[cfg(test)]
    pub fn data_dir(&self) -> &Path {
        paths::data_dir(&self.root)
    }

    pub fn song_dir(&self, id: SongId) -> PathBuf {
        paths::song_dir(&self.root, id)
    }

    pub fn song_file(&self, id: SongId) -> PathBuf {
        paths::song_file(&self.root, id)
    }

    #[cfg(test)]
    pub fn takes_dir(&self, id: SongId) -> PathBuf {
        paths::takes_dir(&self.root, id)
    }

    /// Absolute path for a take file stored relative to the song folder.
    pub fn take_path(&self, id: SongId, file: &str) -> PathBuf {
        paths::take_path(&self.root, id, file)
    }

    /// The fixed in-flight recording file (`Songs/<id>/.part/recording.part`).
    #[cfg(test)]
    pub fn part_path(&self, id: SongId) -> PathBuf {
        paths::part_path(&self.root, id)
    }

    /// The in-flight recording folder (`Songs/<id>/.part/`).
    pub fn part_dir(&self, id: SongId) -> PathBuf {
        paths::part_dir(&self.root, id)
    }

    /// Ready the in-flight recording path for the recorder: create `.part/`, delete a stale
    /// recording from a crash, and return the file to record into.
    ///
    /// Call on the capture worker just before `Recorder::start`; the UI thread must not touch
    /// the disk.
    pub fn prepare_part(&self, id: SongId) -> Result<PathBuf, StoreError> {
        let dir = paths::part_dir(&self.root, id);
        write::ensure_dir(&dir)?;
        let path = dir.join(paths::PART_FILE);
        write::remove_file(&path)?;
        Ok(path)
    }

    /// Reserve a unique recovery destination outside any song folder so launch cleanup,
    /// archive expiry and a retry cannot remove audio retained after a writer failure.
    #[cfg(all(feature = "native-capture", target_os = "macos"))]
    pub fn prepare_capture_recovery(&self, id: SongId) -> Result<PathBuf, StoreError> {
        let dir = self.root.join("_recovery");
        write::ensure_dir(&dir)?;
        Ok(dir.join(format!("{id}-{}.m4a", uuid::Uuid::new_v4())))
    }

    // --- read -------------------------------------------------------------

    /// Sidebar rows only: read-only, tolerant, newest first. Blocking; run it on a worker.
    #[cfg(test)]
    pub fn scan(&self) -> Result<Vec<SongSummary>, StoreError> {
        scan::scan(&self.root)
    }

    /// The scan plus the folders that were skipped and why.
    pub fn scan_report(&self) -> Result<ScanReport, StoreError> {
        scan::scan_report(&self.root)
    }

    /// Load one document. A document with no marked line gets the `Verse 1` invariant section
    /// (in memory only; the file is not rewritten).
    pub fn load(&self, id: SongId) -> Result<Song, StoreError> {
        let path = paths::song_file(&self.root, id);
        let mut song: Song = write::read_song(&path)?;
        if song.id != id {
            return Err(StoreError::Corrupt {
                path,
                reason: format!("document id {} does not match {id}", song.id),
            });
        }
        if song.lines.is_empty() || song.sections().is_empty() {
            song.ensure_one_section();
        }
        Ok(song)
    }

    // --- write ------------------------------------------------------------

    /// Write one document atomically (temp → fsync → rename → fsync dir). Creates the folder.
    pub fn save(&self, song: &Song) -> Result<(), StoreError> {
        write::write_json_atomic(&paths::song_file(&self.root, song.id), song)
    }

    /// Create a song folder with its `Takes/` folder and write the document.
    ///
    /// Idempotent for an existing folder because imported songs may already have one and
    /// the import writes into it.
    pub fn create(&self, song: &Song) -> Result<(), StoreError> {
        write::ensure_dir(&paths::takes_dir(&self.root, song.id))?;
        self.save(song)
    }

    /// Soft-delete: stamp `archived_at`. The audio and the document stay on disk until the
    /// 30-day sweep.
    pub fn archive(&self, id: SongId, at: Timestamp) -> Result<(), StoreError> {
        let mut song = self.load(id)?;
        song.archived_at = Some(at);
        self.save(&song)
    }

    /// Restore a song from Recently Deleted by clearing its deletion stamp.
    pub fn restore(&self, id: SongId) -> Result<SongSummary, StoreError> {
        let mut song = self.load(id)?;
        if song.archived_at.take().is_some() {
            self.save(&song)?;
        }
        Ok(SongSummary::from_song(&song))
    }

    /// Permanently remove every song in Recently Deleted, one folder at a time.
    ///
    /// A failure leaves that song in place and the rest still go, so the caller can keep the
    /// failed rows visible instead of losing track of them.
    pub fn empty_recently_deleted(&self) -> Result<PurgeReport, StoreError> {
        let scan = self.scan_report()?;
        let mut report = PurgeReport::default();
        for song in scan.songs.iter().filter(|song| song.is_archived()) {
            match write::trash(&self.song_dir(song.id)) {
                Ok(()) => report.deleted.push(song.id),
                Err(error) => report.problems.push(format!("{}: {error}", song.name)),
            }
        }
        Ok(report)
    }

    /// Trash a take's audio file **only** when no remaining take in `song` references it.
    ///
    /// Call this after removing the version row from the projection: versions share one file, so
    /// the check is "does any take still point at this path". A missing file is not an error.
    pub fn delete_take_file_if_unreferenced(
        &self,
        song: &Song,
        file: &str,
    ) -> Result<(), StoreError> {
        if file.is_empty() {
            return Ok(());
        }
        if song.takes.iter().any(|take| take.file == file) {
            return Ok(());
        }
        let relative = paths::relative_file(file)?;
        let path = self.song_dir(song.id).join(relative);
        if path.exists() {
            write::trash(&path)?;
        }
        Ok(())
    }

    /// Put a located file back at the row's stored relative path.
    ///
    /// The row keeps its `file` string, so every version that shares the recording is repaired by
    /// one locate. Call on a worker; this copies the audio but never rewrites `song.json`.
    pub fn restore_take_file(
        &self,
        id: SongId,
        file: &str,
        source: &Path,
    ) -> Result<(), StoreError> {
        let relative = paths::relative_file(file)?;
        let destination = self.song_dir(id).join(relative);
        write::copy_file_atomic(source, &destination)
    }

    /// Drop takes whose audio file is missing **from this projection only**.
    ///
    /// The sweep calls nothing like this on disk: a missing file is usually an unmounted volume,
    /// so the document is left alone until the user edits and saves it. Returns how many rows
    /// were dropped.
    #[cfg(test)]
    pub fn prune_missing_takes(&self, song: &mut Song) -> usize {
        let dir = self.song_dir(song.id);
        let before = song.takes.len();
        song.takes.retain(|take| {
            paths::relative_file(&take.file)
                .map(|relative| dir.join(relative).is_file())
                .unwrap_or(false)
        });
        before - song.takes.len()
    }

    // --- housekeeping -----------------------------------------------------

    /// Launch sweep: `.part` files, crashed temp files, orphan folders, 30-day Recently Deleted
    /// expiry.
    /// Blocking and best-effort; see [`SweepReport`].
    pub fn sweep(&self) -> SweepReport {
        self.sweep_at(OffsetDateTime::now_utc())
    }

    /// [`Store::sweep`] with the clock injected, so archive expiry is testable.
    pub fn sweep_at(&self, now: OffsetDateTime) -> SweepReport {
        sweep::sweep(&self.root, now)
    }

    /// Run the one-time SwiftData import (no-op when already done or when there is no store).
    pub fn migrate(&self) -> Result<MigrationReport, StoreError> {
        migrate::run(self)
    }
}

// --- preferences ------------------------------------------------------------

const KEY_LAST_SONG: &str = "last_song";
const KEY_LAST_SECTION: &str = "last_section";
const KEY_CHANNEL_MODE: &str = "channel_mode";
const KEY_TEXT_SIZE: &str = "text_size";
const KEY_LYRICS_TEXT_SIZE: &str = "lyrics_text_size";
const KEY_CHORD_TEXT_SIZE: &str = "chord_text_size";
const KEY_FOCUS_MODE: &str = "focus_mode";
const KEY_MONO_LYRICS: &str = "mono_lyrics";
const KEY_WRAP_LYRICS: &str = "wrap_lyrics";
const KEY_LYRIC_EDIT_POLICY: &str = "lyric_edit_policy";
const KEY_CLICK: &str = "click_enabled";
const KEY_RECORD_COUNTDOWN: &str = "record_countdown";
const KEY_APPEARANCE: &str = "appearance";
const KEY_THEME: &str = "theme";
const KEY_SIDEBAR_WIDTH: &str = "sidebar_width";
const KEY_CONSOLE_WIDTH: &str = "console_width";
const KEY_SHORTCUTS: &str = "shortcuts";

/// The app's small settings, via [`rune::prefs::Prefs`].
///
/// Documents never live here — only the last selection and the display choices the shell
/// restores at launch. Values that do not parse (an older build) read as `None`.
pub struct Prefs {
    inner: rune::prefs::Prefs,
}

impl Prefs {
    /// Preferences for `liamdoka.demo-desk` in the platform config folder
    /// (`RUNE_DIRS_ROOT`/`RUNE_PREFS_DIR` aware).
    pub fn open() -> Self {
        // Tests must never write the developer's real preferences. Persistence itself is covered
        // by `Prefs::at(temp)`; UI tests only need the in-memory store.
        #[cfg(test)]
        {
            Self {
                inner: rune::prefs::Prefs::memory(),
            }
        }
        #[cfg(not(test))]
        {
            Self {
                inner: rune::prefs::Prefs::open(paths::APP_ID),
            }
        }
    }

    /// Preferences backed by one JSON file, for tests.
    pub fn at(path: impl Into<PathBuf>) -> Self {
        Self {
            inner: rune::prefs::Prefs::at(path),
        }
    }

    /// Preferences that never touch the disk.
    #[cfg(test)]
    pub fn memory() -> Self {
        Self {
            inner: rune::prefs::Prefs::memory(),
        }
    }

    /// The song selected at last quit, if it still parses as an id.
    pub fn last_song(&self) -> Option<SongId> {
        uuid_key(&self.inner, KEY_LAST_SONG)
    }

    pub fn set_last_song(&mut self, id: Option<SongId>) -> Result<(), StoreError> {
        set_uuid_key(&mut self.inner, KEY_LAST_SONG, id)
    }

    /// The section selected at last quit.
    pub fn last_section(&self) -> Option<SectionId> {
        uuid_key(&self.inner, KEY_LAST_SECTION)
    }

    pub fn set_last_section(&mut self, id: Option<SectionId>) -> Result<(), StoreError> {
        set_uuid_key(&mut self.inner, KEY_LAST_SECTION, id)
    }

    /// Input channel mode: `"stereo"`, `"mix"`, `"left"`, `"right"`. Stored as text so the store
    /// does not depend on the audio module's enum.
    pub fn channel_mode(&self) -> Option<String> {
        self.inner.get(KEY_CHANNEL_MODE)
    }

    pub fn set_channel_mode(&mut self, mode: &str) -> Result<(), StoreError> {
        self.set(KEY_CHANNEL_MODE, &mode)
    }

    /// The legacy single text size scale (`1.0` = default), written before lyrics and chords
    /// got independent sizes (#84). Still read as the seed for [`Self::lyrics_text_size`].
    pub fn text_size(&self) -> Option<f32> {
        self.inner.get(KEY_TEXT_SIZE)
    }

    #[cfg(test)]
    pub fn set_text_size(&mut self, scale: f32) -> Result<(), StoreError> {
        self.set(KEY_TEXT_SIZE, &scale)
    }

    /// The lyrics text size scale: the `lyrics_text_size` pref when present, otherwise a
    /// pre-existing legacy `text_size` value seeds it (#84 migration). The new key always wins;
    /// once the lyrics size is written explicitly the legacy key is removed, so a stale value
    /// can never resurface as the lyrics size again.
    pub fn lyrics_text_size(&self) -> Option<f32> {
        self.inner
            .get(KEY_LYRICS_TEXT_SIZE)
            .or_else(|| self.text_size())
    }

    pub fn set_lyrics_text_size(&mut self, scale: f32) -> Result<(), StoreError> {
        self.set(KEY_LYRICS_TEXT_SIZE, &scale)?;
        self.inner.remove(KEY_TEXT_SIZE).map_err(settings_error)
    }

    /// The chord text size scale, independent of the lyrics size (#84). Absent means the
    /// caller defaults to 1.0 — a legacy `text_size` never seeds the chords.
    pub fn chord_text_size(&self) -> Option<f32> {
        self.inner.get(KEY_CHORD_TEXT_SIZE)
    }

    pub fn set_chord_text_size(&mut self, scale: f32) -> Result<(), StoreError> {
        self.set(KEY_CHORD_TEXT_SIZE, &scale)
    }

    pub fn focus_mode(&self) -> bool {
        self.inner.get(KEY_FOCUS_MODE).unwrap_or(false)
    }

    pub fn set_focus_mode(&mut self, on: bool) -> Result<(), StoreError> {
        self.set(KEY_FOCUS_MODE, &on)
    }

    /// Whether the lyric sheet uses a monospace face (default on: chords are character-anchored).
    pub fn mono_lyrics(&self) -> bool {
        self.inner.get(KEY_MONO_LYRICS).unwrap_or(true)
    }

    pub fn set_mono_lyrics(&mut self, on: bool) -> Result<(), StoreError> {
        self.set(KEY_MONO_LYRICS, &on)
    }

    pub fn wrap_lyrics(&self) -> bool {
        self.inner.get(KEY_WRAP_LYRICS).unwrap_or(true)
    }

    pub fn set_wrap_lyrics(&mut self, on: bool) -> Result<(), StoreError> {
        self.set(KEY_WRAP_LYRICS, &on)
    }

    pub fn lyric_edit_policy(&self) -> crate::domain::LyricEditPolicy {
        self.inner.get(KEY_LYRIC_EDIT_POLICY).unwrap_or_default()
    }

    pub fn set_lyric_edit_policy(
        &mut self,
        policy: crate::domain::LyricEditPolicy,
    ) -> Result<(), StoreError> {
        self.set(KEY_LYRIC_EDIT_POLICY, &policy)
    }

    /// Whether the metronome click is on by default for a new take.
    pub fn click_enabled(&self) -> bool {
        self.inner.get(KEY_CLICK).unwrap_or(false)
    }

    pub fn set_click_enabled(&mut self, on: bool) -> Result<(), StoreError> {
        self.set(KEY_CLICK, &on)
    }

    pub fn record_countdown(&self) -> bool {
        self.inner.get(KEY_RECORD_COUNTDOWN).unwrap_or(false)
    }

    pub fn set_record_countdown(&mut self, on: bool) -> Result<(), StoreError> {
        self.set(KEY_RECORD_COUNTDOWN, &on)
    }

    /// Appearance override: `"system"`, `"light"` or `"dark"`. Text, like the channel mode, so
    /// the store does not depend on the platform's enum.
    pub fn appearance(&self) -> Option<String> {
        self.inner.get(KEY_APPEARANCE)
    }

    pub fn set_appearance(&mut self, scheme: &str) -> Result<(), StoreError> {
        self.set(KEY_APPEARANCE, &scheme)
    }

    /// The colour scheme id (`"default"`, `"tokyonight"`, …). Unknown ids read as the default.
    pub fn theme(&self) -> Option<String> {
        self.inner.get(KEY_THEME)
    }

    pub fn set_theme(&mut self, id: &str) -> Result<(), StoreError> {
        self.set(KEY_THEME, &id)
    }

    /// The library pane's last width in points. Absent means the shell default.
    pub fn sidebar_width(&self) -> Option<f32> {
        self.inner.get(KEY_SIDEBAR_WIDTH)
    }

    pub fn set_sidebar_width(&mut self, width: f32) -> Result<(), StoreError> {
        self.set(KEY_SIDEBAR_WIDTH, &width)
    }

    /// The Takes inspector's last width in points. Absent means the shell default.
    pub fn console_width(&self) -> Option<f32> {
        self.inner.get(KEY_CONSOLE_WIDTH)
    }

    pub fn set_console_width(&mut self, width: f32) -> Result<(), StoreError> {
        self.set(KEY_CONSOLE_WIDTH, &width)
    }

    /// Menu-command shortcut overrides, keyed by command id. `"none"` means unbound; an
    /// absent command uses its shipped shortcut.
    pub fn shortcuts(&self) -> BTreeMap<String, String> {
        self.inner.get(KEY_SHORTCUTS).unwrap_or_default()
    }

    pub fn set_shortcuts(
        &mut self,
        shortcuts: &BTreeMap<String, String>,
    ) -> Result<(), StoreError> {
        if shortcuts.is_empty() {
            self.inner.remove(KEY_SHORTCUTS).map_err(settings_error)
        } else {
            self.set(KEY_SHORTCUTS, shortcuts)
        }
    }

    fn set<T: Serialize + ?Sized>(&mut self, key: &str, value: &T) -> Result<(), StoreError> {
        self.inner.set(key, value).map_err(settings_error)
    }
}

fn uuid_key(prefs: &rune::prefs::Prefs, key: &str) -> Option<Uuid> {
    prefs
        .get::<String>(key)
        .and_then(|text| Uuid::parse_str(&text).ok())
}

fn set_uuid_key(
    prefs: &mut rune::prefs::Prefs,
    key: &str,
    id: Option<Uuid>,
) -> Result<(), StoreError> {
    match id {
        Some(id) => prefs.set(key, &id.to_string()).map_err(settings_error),
        None => prefs.remove(key).map_err(settings_error),
    }
}

fn settings_error(error: rune::prefs::PrefsError) -> StoreError {
    StoreError::Settings {
        reason: error.to_string(),
    }
}
