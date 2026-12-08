//! The surface menus, keys and buttons call.
//!
//! One function per behaviour so the native menu, the toolbar and the keyboard map cannot drift.
//! Each body delegates to the unit that owns the behaviour.

use rune::Tx;

use crate::app::AppState;

pub fn new_song(s: &mut AppState, tx: &mut Tx) {
    crate::ui::library::create_song(s, tx);
}

pub fn save_now(s: &mut AppState, tx: &mut Tx) {
    crate::ui::save::flush(s, tx);
}

pub fn export_lyrics(s: &mut AppState, tx: &mut Tx) {
    crate::ui::details::export_lyrics(s, tx);
}

pub fn toggle_record(s: &mut AppState, _tx: &mut Tx) {
    if s.console.capture.is_busy() {
        crate::ui::console::stop_recording(s);
    } else {
        crate::ui::console::start_recording(s);
    }
}

pub fn toggle_focus_mode(s: &mut AppState, tx: &mut Tx) {
    crate::ui::shell::toggle_focus_mode(s, tx);
}

pub fn toggle_playback(s: &mut AppState, _tx: &mut Tx) {
    if s.audio.playback.is_active() {
        s.audio.playback.toggle();
    } else if let Some(id) = s.console.selected_take {
        crate::ui::console::play_take(s, id);
    }
}

pub fn stop_playback(s: &mut AppState, _tx: &mut Tx) {
    s.audio.playback.stop();
}

pub fn add_chord(_s: &mut AppState, _tx: &mut Tx) {
    // U11 opens the Add Chord popover.
}

pub fn find_in_library(_s: &mut AppState, tx: &mut Tx) {
    crate::ui::library::focus_search(tx);
}
