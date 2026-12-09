//! The surface menus, keys and buttons call.
//!
//! One function per behaviour so the native menu, the toolbar and the keyboard map cannot drift.
//! Each body delegates to the unit that owns the behaviour.

use rune::Tx;

use crate::app::{AppError, AppState, ErrorKind};

/// A command that acts on the workspace leaves Settings first, so the sheet, the console and the
/// anchors its popovers use are mounted when it runs.
fn to_workspace(s: &mut AppState) {
    if s.screen == crate::app::Screen::Settings {
        crate::ui::settings::close(s);
    }
}

pub fn new_song(s: &mut AppState, tx: &mut Tx) {
    to_workspace(s);
    crate::ui::library::create_song(s, tx);
}

pub fn save_now(s: &mut AppState, tx: &mut Tx) {
    crate::ui::save::flush(s, tx);
}

pub fn export_lyrics(s: &mut AppState, tx: &mut Tx) {
    to_workspace(s);
    crate::ui::details::export_lyrics(s, tx);
}

pub fn toggle_record(s: &mut AppState, _tx: &mut Tx) {
    to_workspace(s);
    if s.console.capture.is_busy() {
        crate::ui::console::stop_recording(s);
    } else {
        crate::ui::console::start_recording(s);
    }
}

pub fn toggle_focus_mode(s: &mut AppState, tx: &mut Tx) {
    crate::ui::shell::toggle_focus_mode(s, tx);
}

/// Space and the strip's transport. While a take is loaded this pauses/resumes; otherwise it
/// picks what to play: the console's selection, else the song's main take, else the earliest one.
/// With nothing playable it leaves a short inline hint instead of doing nothing silently.
pub fn toggle_playback(s: &mut AppState, _tx: &mut Tx) {
    toggle_transport(s);
}

/// [`toggle_playback`] without a `Tx`, for the key map and tests.
pub(crate) fn toggle_transport(s: &mut AppState) {
    if s.audio.playback.is_active() {
        s.audio.playback.toggle();
        return;
    }
    let Some(song) = s.doc.song.as_ref() else {
        hint_nothing_to_play(s);
        return;
    };
    let exists = |id: &crate::domain::TakeId| song.takes.iter().any(|take| take.id == *id);
    let target = s
        .console
        .selected_take
        .filter(|id| exists(id))
        .or_else(|| song.main_take.filter(|id| exists(id)))
        .or_else(|| song.takes.first().map(|take| take.id));
    match target {
        Some(id) => crate::ui::console::play_take(s, id),
        None => hint_nothing_to_play(s),
    }
}

fn hint_nothing_to_play(s: &mut AppState) {
    s.error = Some(AppError {
        kind: ErrorKind::NothingToPlay,
        detail: "Add or select a take, then press play.".to_string(),
    });
}

pub fn stop_playback(s: &mut AppState, _tx: &mut Tx) {
    s.audio.playback.stop();
}

pub fn add_chord(s: &mut AppState, tx: &mut Tx) {
    to_workspace(s);
    crate::ui::chords::add_chord(s, tx);
}

pub fn open_settings(s: &mut AppState, _tx: &mut Tx) {
    crate::ui::settings::open(s);
}

pub fn song_details(s: &mut AppState, _tx: &mut Tx) {
    to_workspace(s);
    crate::ui::details::open(s);
}

pub fn find_in_library(s: &mut AppState, tx: &mut Tx) {
    to_workspace(s);
    crate::ui::library::focus_search(tx);
}
