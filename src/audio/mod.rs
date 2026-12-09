//! Capture, playback, metering and waveform peaks.
//!
//! `AudioState` is the one audio value `AppState` owns. U04 fills the capture half (`capture`,
//! `meter`, `waveform`); U05 replaces the capture backend behind the same [`capture::Backend`]
//! trait and U06 fills playback. The console drives capture through the trait and never learns
//! which implementation wrote the file.

pub mod capture;
pub mod meter;
pub mod native;
pub mod playback;
pub mod waveform;

/// Handles and live values the UI reads. Not `Clone`; the UI never owns audio objects.
///
/// The console reads the live waveform through `capture.peaks()`, so the trace always belongs to
/// whichever backend is installed; there is no second alias to keep in sync. `meter` is the
/// fallback ballistics path; the `Recorder` backend publishes its own `Live` from
/// `capture.level()`.
#[derive(Default)]
pub struct AudioState {
    pub capture: capture::Capture,
    pub playback: playback::Playback,
    pub meter: meter::Meter,
}
