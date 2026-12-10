//! Native capture with per-device PCM, channel extraction and AAC encoding.
//!
//! The input callback hands PCM to a bounded ring. A worker drains it into the encoder.
//! CoreAudio device notifications interrupt the active take when the input may have changed.

#![allow(unsafe_code)]

#[cfg(any(test, all(feature = "native-capture", target_os = "macos")))]
mod channels;

#[cfg(all(feature = "native-capture", target_os = "macos"))]
pub mod backend;
#[cfg(all(feature = "native-capture", target_os = "macos"))]
pub mod hotplug;
#[cfg(all(feature = "native-capture", target_os = "macos"))]
mod pipeline;
#[cfg(all(feature = "native-capture", target_os = "macos"))]
pub mod writer;

#[cfg(all(feature = "native-capture", target_os = "macos"))]
pub use backend::NativeBackend;
