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
/// `peaks` is the **same** live trace as `capture.peaks()` (a shared handle), so the console can
/// bind one field for the recording waveform. `meter` is the fallback ballistics path; the
/// `Recorder` backend publishes its own `Live` from `capture.level()`. If a different backend is
/// installed with [`capture::Capture::set_backend`], re-alias with
/// `peaks = capture.peaks().clone()`.
pub struct AudioState {
    pub capture: capture::Capture,
    pub playback: playback::Playback,
    pub meter: meter::Meter,
    pub peaks: waveform::Peaks,
}

impl Default for AudioState {
    fn default() -> Self {
        let capture = capture::Capture::default();
        let peaks = capture.peaks().clone();
        Self {
            capture,
            playback: playback::Playback::default(),
            meter: meter::Meter::default(),
            peaks,
        }
    }
}
