//! The continuous lyric sheet. U10 owns this.
//!
//! Scaffold: the document handle plus the edit/save entry points. The real `TextEdit`, section
//! rules and chord rebasing land in U10.

use rune::Tx;

use crate::app::AppState;

/// The loaded song and its editor. U10 adds `TextEdit`, section anchors and the edit counter.
#[derive(Default)]
pub struct SheetDoc {
    pub revision: u64,
}

/// Reload the sheet for a song (worker load, applied through `update_if`).
pub fn load(_s: &mut AppState, _id: uuid::Uuid) {}

/// Called from the editor's change handler: rebase chords, mark dirty, arm the debounce.
pub fn on_edit(_s: &mut AppState, _tx: &mut Tx) {}

pub fn scene_sheet(_s: &mut AppState) {}

pub fn scene_sheet_empty(_s: &mut AppState) {}
