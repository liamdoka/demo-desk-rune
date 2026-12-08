//! Chord lane and chord editing. U11 owns this module.
//!
//! Scaffold: the selection model. U11 adds the lane, keyed highlight anchoring, drag/nudge and
//! the inline editor — gated on U01's geometry verdict.

use crate::app::AppState;

#[derive(Default)]
pub struct ChordUi {
    /// `(line, index)` of the selected chip.
    pub selected: Option<(usize, usize)>,
}

pub fn scene_chords(_s: &mut AppState) {}
