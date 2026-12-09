//! Application state and the error type every layer reports through.
//!
//! One owned struct, no interior mutability. Selection lives in exactly one place so the
//! sidebar, the sheet and the console cannot disagree. See ADR-5.

use crate::audio::AudioState;
use crate::ui::chords::ChordUi;
use crate::ui::console::Console;
use crate::ui::details::DetailsUi;
use crate::ui::library::Library;
use crate::ui::overlays::Overlays;
use crate::ui::save::SaveMachine;
use crate::ui::sheet::SheetDoc;

/// What the window is showing. One enum, because every surface reads it.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Selection {
    #[default]
    None,
    Song(uuid::Uuid),
    Section {
        song: uuid::Uuid,
        section: uuid::Uuid,
    },
}

/// A user-facing failure. Rendered as a `Callout`, never a panic.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AppError {
    pub kind: ErrorKind,
    pub detail: String,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ErrorKind {
    MicDenied,
    MicInUse,
    DiskFull,
    MissingFile,
    /// A take exists but its audio could not be decoded.
    DecodeFailed,
    /// The output device could not be opened.
    AudioOpen,
    /// The take's trim window is not a valid frame range.
    PlaybackBounds,
    /// The transport was pressed with nothing playable.
    NothingToPlay,
    Store,
    Export,
}

pub struct AppState {
    /// UI-thread handle for background work that must land state (`update_if`).
    /// Injected once in `main`; `None` in tests and scenes.
    pub handle: Option<rune::AppHandle<AppState>>,
    pub library: Library,
    pub selection: Selection,
    pub doc: SheetDoc,
    pub chords: ChordUi,
    pub console: Console,
    pub details: DetailsUi,
    pub audio: AudioState,
    pub overlays: Overlays,
    pub save: SaveMachine,
    pub focus_mode: bool,
    /// Monospace lyric sheet (default on; chords are character-anchored).
    pub mono_lyrics: bool,
    /// App-wide text scale (0.9 / 1.0 / 1.1 from Settings).
    pub text_scale: f32,
    pub error: Option<AppError>,
}

impl Default for AppState {
    fn default() -> Self {
        Self {
            handle: None,
            library: Library::default(),
            selection: Selection::None,
            doc: SheetDoc::default(),
            chords: ChordUi::default(),
            console: Console::default(),
            details: DetailsUi::default(),
            audio: AudioState::default(),
            overlays: Overlays::default(),
            save: SaveMachine::default(),
            focus_mode: false,
            mono_lyrics: true,
            text_scale: 1.0,
            error: None,
        }
    }
}
