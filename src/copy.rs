//! User-facing text shared across views and actions.

pub const EMPTY_LIBRARY_TITLE: &str = "No songs yet";
pub const EMPTY_LIBRARY_HINT: &str = "Start a draft and it will appear here.";
pub const EMPTY_TAKES_TITLE: &str = "No takes yet";
pub const EMPTY_TAKES_HINT: &str = "Press ⌘R to capture the first take.";
pub const NEW_SONG: &str = "New Song";

pub const SONGS_HEADER: &str = "SONGS";
pub const SECTIONS_HEADER: &str = "SECTIONS";
pub const ADD_SECTION: &str = "Add section";

pub const RECORD_TAKE: &str = "Record take";
pub const RECORD_NEW_TAKE: &str = "Record a new take";
pub const RECORD_RETRY: &str = "Retry recording";
/// Why the record key is disabled with no song open (#51).
pub const RECORD_NO_SONG_HELP: &str = "Open a song to record a take.";
/// Why the record key reads as a retry after a mic-denied failure (#51).
pub const RECORD_MIC_BLOCKED_HELP: &str =
    "Microphone access is blocked. Allow microphone access in System Settings, then try again.";
/// What pressing record in a changed review does to the draft (#51).
pub const RECORD_DISCARD_TRIM_HELP: &str =
    "Starts a new take and discards the unsaved trim changes.";
pub const STOP_RECORDING: &str = "Stop recording";
pub const REVERT: &str = "Revert";
pub const BPM: &str = "BPM";

pub const MIC_DENIED: &str = "Microphone blocked — Enable in System Settings > Privacy to record.";
pub const OPEN_SETTINGS: &str = "Open Settings";
pub const MISSING_FILE: &str = "Audio file missing";
pub const LOCATE_AUDIO: &str = "Locate Audio…";
pub const MISSING_AUDIO_HINT: &str = "The recording is not where this take expects it. Locate the file to repair the take, or delete the take.";
pub const LIBRARY_LOAD_FAILED: &str = "The library didn't fully load";
pub const RETRY: &str = "Retry";

pub const SECTION_BOUNDARY_HINT: &str = "Sections meet here; add or remove a section instead.";

pub const UNTITLED_SONG: &str = "Untitled Song";
pub const UNTITLED_SECTION: &str = "Untitled";
pub const EXPORT_TITLE: &str = "Export Lyrics";
pub const EXPORT_SAVED: &str = "Lyrics exported";
pub const EXPORT_FAILED: &str = "Couldn't export lyrics";
pub const EXPORT_NO_SONG: &str = "There is no song to export.";
pub const EXPORT_START_FAILED: &str = "Couldn't start the export";
pub const EXPORT_SYNC_WARNING: &str = "Lyrics exported, but the destination could not be synced";

// Accessibility live-region announcements. Short, present tense: VoiceOver reads them after
// the control that caused them, so they repeat no visible label.
pub const ANNOUNCE_RECORDING_STARTED: &str = "Recording started";
pub const ANNOUNCE_RECORDING_STOPPED: &str = "Recording stopped";
pub const ANNOUNCE_SONG_OPEN_BLOCKED: &str = "Finish or cancel the take before opening a song.";
pub const ANNOUNCE_SETTINGS_OPEN_BLOCKED: &str =
    "Finish or cancel the take before opening Settings.";
pub const ANNOUNCE_TAKE_SAVED: &str = "Take saved";
pub const ANNOUNCE_SECTION_MOVED: &str = "Section moved";
pub const ANNOUNCE_SECTION_DUPLICATED: &str = "Section duplicated";
pub const ANNOUNCE_SAVE_FAILED: &str = "Could not save the song";
pub const DELETING_SONG: &str = "Deleting song…";
pub const ANNOUNCE_LIBRARY_EMPTY: &str = "No songs yet. Start a draft and it will appear here.";
pub const CAPTURE_ENCODE_FAILED: &str = "Could not encode the recording";
pub const CAPTURE_OVERFLOW: &str = "Audio writer could not keep up";
#[cfg(all(feature = "native-capture", target_os = "macos"))]
pub const CAPTURE_OVERFLOW_DETAIL: &str = "Recording stopped because the audio buffer filled up.";
#[cfg(all(feature = "native-capture", target_os = "macos"))]
pub const CAPTURE_RECOVERY_DETAIL: &str = "Recording data kept at:";
#[cfg(all(feature = "native-capture", target_os = "macos"))]
pub const CAPTURE_RECOVERY_FAILED: &str = "Could not move the recording to recovery:";
