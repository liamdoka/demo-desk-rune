//! The surface menus, keys and buttons call.
//!
//! One function per behaviour so the native menu, the toolbar and the keyboard map cannot drift.
//! Bodies are filled by the unit that owns the behaviour; signatures are fixed by Phase 0.

use rune::Tx;

use crate::app::AppState;

pub fn new_song(_s: &mut AppState, _tx: &mut Tx) {}

pub fn save_now(_s: &mut AppState, _tx: &mut Tx) {}

pub fn export_lyrics(_s: &mut AppState, _tx: &mut Tx) {}

pub fn toggle_record(_s: &mut AppState, _tx: &mut Tx) {}

pub fn toggle_focus_mode(s: &mut AppState, tx: &mut Tx) {
    crate::ui::shell::toggle_focus_mode(s, tx);
}

pub fn toggle_playback(_s: &mut AppState, _tx: &mut Tx) {}

pub fn stop_playback(_s: &mut AppState, _tx: &mut Tx) {}

pub fn add_chord(_s: &mut AppState, _tx: &mut Tx) {}

pub fn find_in_library(_s: &mut AppState, _tx: &mut Tx) {}
