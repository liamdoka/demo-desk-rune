//! Capture console: armed / recording / review. U12 owns this module.
//!
//! Scaffold: the state machine and its scenes. U12 fills the machine, the record key, the meter,
//! the live waveform, trim review and the take list.

use crate::app::AppState;

#[derive(Default)]
pub enum Capture {
    #[default]
    Armed,
    Recording,
    Review,
    Failed(String),
}

#[derive(Default)]
pub struct Console {
    pub capture: Capture,
}

pub fn scene_armed(_s: &mut AppState) {}

pub fn scene_recording(_s: &mut AppState) {}

pub fn scene_review(_s: &mut AppState) {}

pub fn scene_error_mic(_s: &mut AppState) {}

pub fn scene_error_missing(_s: &mut AppState) {}
