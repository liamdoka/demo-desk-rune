//! Capture, playback, metering and waveform peaks.
//!
//! Scaffold stage: `AudioState` plus the module split. U04 (capture), U05 (native bridge) and U06
//! (playback) fill the bodies; the console drives them through `capture::Backend`.

pub mod capture;
pub mod meter;
pub mod native;
pub mod playback;
pub mod waveform;

/// Handles and live values the UI reads. Not `Clone`; the UI never owns audio objects.
#[derive(Default)]
pub struct AudioState {}
