//! Keyboard map. U14 owns this.
//!
//! Bare keys (Space, Esc, arrows, Return) are capture-guarded: typing always wins. Command
//! combinations live in the native menu instead.

use rune::{KeyEvent, Tx};

use crate::app::AppState;

pub fn on_key(_s: &mut AppState, _ev: &KeyEvent, _tx: &mut Tx) -> bool {
    false
}
