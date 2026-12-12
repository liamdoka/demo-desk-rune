//! Application state shared by the workspace, Settings and audio controls.

use crate::audio::AudioState;
use crate::shortcuts::Shortcuts;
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

impl Selection {
    pub fn song_id(self) -> Option<uuid::Uuid> {
        match self {
            Self::Song(id) | Self::Section { song: id, .. } => Some(id),
            Self::None => None,
        }
    }
}

/// The window's top-level screen. Settings is a screen of its own (⌘,), not a popover, so the
/// sheet and the console keep their state and come back exactly as they were.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Screen {
    #[default]
    Workspace,
    Settings,
    ThemeSwatches,
}

/// The Settings rail. Each pane is a group of app-wide preferences.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum SettingsTab {
    #[default]
    Appearance,
    Lyrics,
    Recording,
    Shortcuts,
    RecentlyDeleted,
    About,
}

impl SettingsTab {
    #[cfg(test)]
    pub const ALL: [Self; 6] = [
        Self::Appearance,
        Self::Lyrics,
        Self::Recording,
        Self::Shortcuts,
        Self::RecentlyDeleted,
        Self::About,
    ];

    pub const PREFERENCES: [SettingsTab; 4] = [
        SettingsTab::Appearance,
        SettingsTab::Lyrics,
        SettingsTab::Recording,
        SettingsTab::Shortcuts,
    ];

    pub fn title(self) -> &'static str {
        match self {
            SettingsTab::Appearance => "Appearance",
            SettingsTab::Lyrics => "Lyrics",
            SettingsTab::Recording => "Recording",
            SettingsTab::Shortcuts => "Shortcuts",
            SettingsTab::RecentlyDeleted => "Recently Deleted",
            SettingsTab::About => "About",
        }
    }

    /// Element-key suffix: `settings-tab-appearance`.
    pub fn key(self) -> &'static str {
        match self {
            SettingsTab::Appearance => "appearance",
            SettingsTab::Lyrics => "lyrics",
            SettingsTab::Recording => "recording",
            SettingsTab::Shortcuts => "shortcuts",
            SettingsTab::RecentlyDeleted => "recently-deleted",
            SettingsTab::About => "about",
        }
    }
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
    CaptureEncode,
    CaptureOverflow,
    MissingFile,
    /// A take exists but its audio could not be decoded.
    DecodeFailed,
    /// The output device could not be opened.
    AudioOpen,
    /// The take's trim window is not a valid frame range.
    PlaybackBounds,
    /// The transport was pressed with nothing playable.
    NothingToPlay,
    /// The transport was pressed while a take owned the output.
    CaptureBusy,
    Store,
}

pub struct AppState {
    /// UI-thread handle for background work that must land state (`update_if`).
    /// Injected once in `main`; `None` in tests and scenes.
    pub handle: Option<rune::AppHandle<AppState>>,
    pub library: Library,
    pub selection: Selection,
    pub doc: SheetDoc,
    pub import: crate::ui::import::Import,
    pub import_window: Option<rune::WindowHandle>,
    pub workspace_placement: Option<rune::WindowPlacement>,
    pub chords: ChordUi,
    pub console: Console,
    pub details: DetailsUi,
    pub audio: AudioState,
    pub overlays: Overlays,
    pub save: SaveMachine,
    pub focus_mode: bool,
    /// Which top-level screen the window shows: the three-pane workspace or Settings.
    pub screen: Screen,
    /// The Settings rail's selected pane.
    pub settings_tab: SettingsTab,
    /// Appearance override; `System` follows macOS.
    pub appearance: rune::ColorScheme,
    /// The colour scheme (index into [`crate::schemes::SCHEMES`]); persisted by id.
    pub theme: usize,
    /// Monospace lyric sheet (default on; chords are character-anchored).
    pub mono_lyrics: bool,
    pub wrap_lyrics: bool,
    /// The lyrics text scale (0.8–1.3 from Settings #84); also scales the window chrome.
    pub text_scale: f32,
    /// The chord-chip text scale (0.8–1.3 from Settings #84); chips only, never the lyrics.
    pub chord_scale: f32,
    pub lyric_edit_policy: crate::domain::LyricEditPolicy,
    /// User overrides of the menu shortcuts and their Settings recorders.
    pub shortcuts: Shortcuts,
    pub error: Option<AppError>,
}

impl Default for AppState {
    fn default() -> Self {
        Self {
            handle: None,
            library: Library::default(),
            selection: Selection::None,
            doc: SheetDoc::default(),
            import: Default::default(),
            import_window: None,
            workspace_placement: None,
            chords: ChordUi::default(),
            console: Console::default(),
            details: DetailsUi::default(),
            audio: AudioState::default(),
            overlays: Overlays::default(),
            save: SaveMachine::default(),
            focus_mode: false,
            screen: Screen::Workspace,
            settings_tab: SettingsTab::default(),
            appearance: rune::ColorScheme::System,
            theme: crate::schemes::DEFAULT,
            mono_lyrics: true,
            wrap_lyrics: true,
            text_scale: 1.0,
            chord_scale: 1.0,
            lyric_edit_policy: crate::domain::LyricEditPolicy::default(),
            shortcuts: Shortcuts::default(),
            error: None,
        }
    }
}
