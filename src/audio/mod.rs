//! Capture, playback and waveforms.

pub mod capture;
pub mod native;
pub mod playback;
pub mod waveform;

/// Handles and live values the UI reads. Not `Clone`; the UI never owns audio objects.
///
/// The console reads the live waveform through `capture.peaks()`, so the trace always belongs to
/// whichever backend is installed; there is no second alias to keep in sync. The `Recorder`
/// backend publishes its own `Live` from `capture.level()`.
#[derive(Default)]
pub struct AudioState {
    pub capture: capture::Capture,
    pub playback: playback::Playback,
}
