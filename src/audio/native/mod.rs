//! Native capture bridge: `AudioInputStream` + channel extraction + `ExtAudioFile` AAC.
//! U05 owns this; it is the only module allowed `unsafe`.
//!
//! Rune's `Recorder` refuses non-default devices on macOS and clamps channels to `1..=2`
//! (`research/03-audio.md`), which is why the shipped Swift app used `AVCaptureSession`. The layer
//! below `Recorder` — [`rune::AudioInputStream`] — already binds a chosen device by UID and vends
//! packed interleaved `f32`, so this unit is **channel extraction + AAC writing + hotplug**, not a
//! second capture stack:
//!
//! * [`channels`] — the four product modes over native-channel PCM (pure, unit-tested).
//! * [`writer`] — `M4aWriter`, `ExtAudioFile` PCM → AAC `.m4a`.
//! * [`hotplug`] — a HAL device-change flag, so an unplug interrupts instead of recording silence.
//! * [`backend`] — [`backend::NativeBackend`], the [`crate::audio::capture::Backend`] the console
//!   talks to: native channels, ring + worker, `.part` → final rename, duration from the file.
//!
//! `unsafe` is confined to `writer` (AudioToolbox: create, client format, converter bitrate,
//! write, dispose) and `hotplug` (CoreAudio listener registration). Each block carries a `SAFETY`
//! comment explaining the pointer invariant it relies on.
//!
//! Wiring: the app selects this backend with
//! `Capture::set_backend(Box::new(NativeBackend::default()))` under the `native-capture` feature;
//! the console reads the waveform through `capture.peaks()`, so the installed backend owns it.
//!
//! # Manual verification (needs hardware, run once per release)
//!
//! The unit tests cover channel extraction, the ring, the writer's structure, the abort path, the
//! bitrate hint and the drain worker. They cannot cover a real microphone, so check by hand:
//!
//! 1. Pick a **non-default** input and record: the take plays back and the level meter moves.
//! 2. `Left` and `Right` on a stereo device: each take is audibly one channel only (tap the desk on
//!    the left of the mic, confirm the right-only take is silent there).
//! 3. Unplug the input mid-take: the take is discarded, prior takes are untouched, and the console
//!    reports the interruption (not silence).
//! 4. Record from a 44.1 kHz device: the file is playable and its duration matches the take.
//! 5. Plug a second device in mid-take: the take interrupts (see `hotplug`'s trade-off note).
//! 6. A sandboxed, signed build prompts for the microphone exactly once.

#![allow(unsafe_code)]

pub mod channels;

#[cfg(all(feature = "native-capture", target_os = "macos"))]
pub mod backend;
#[cfg(all(feature = "native-capture", target_os = "macos"))]
pub mod hotplug;
#[cfg(all(feature = "native-capture", target_os = "macos"))]
mod pipeline;
#[cfg(all(feature = "native-capture", target_os = "macos"))]
pub mod writer;

// Re-exported for the app's backend selection (`Capture::set_backend`). Unused inside the crate
// until that wiring lands, which is why the imports are allowed rather than deleted.
#[cfg(all(feature = "native-capture", target_os = "macos"))]
#[allow(unused_imports)]
pub use backend::{NativeBackend, plan_layout};
#[allow(unused_imports)]
pub use channels::{LayoutError, extract_into, out_channels, validate};
#[cfg(all(feature = "native-capture", target_os = "macos"))]
#[allow(unused_imports)]
pub use writer::{AudioError, M4aWriter};
