//! Per-device [`Backend`] over Rune's input stream and AudioToolbox's AAC encoder.
//!
//! The device opens at its native channel count. Rune's serial AudioQueue callback only copies
//! into [`Ring`]; the drain worker handles pre-mix peaks, channel extraction and AAC writes.
//! On stop, the console's capture task stops the stream, drains the worker, closes the container
//! and measures the finished file. On encoder failure or overflow it preserves the captured
//! prefix without inserting a take row. Device interruptions still discard the partial.

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::Ordering;

use rune::{AudioInputConfig, AudioInputState, AudioInputStream, Live, MicPermission, Recorder};

use crate::audio::capture::{
    Backend, CaptureConfig, CaptureError, CaptureState, CapturedFile, ChannelMode, InputDevice,
    PermissionCallback,
};
use crate::audio::waveform::{Peaks, PeaksFile};
use crate::copy;
use crate::store::{Store, paths};

use super::channels::{self, LayoutError};
use super::hotplug::{self, Watcher};
use super::pipeline::{Pipeline, Ring, write_error};
use super::writer::M4aWriter;

const RING_SECONDS: usize = 2;
const STEREO_KBPS: u32 = 128;
const MONO_KBPS: u32 = 64;

struct Take {
    stream: AudioInputStream,
    watcher: Option<Watcher>,
    pipeline: Pipeline,
    rate: u32,
    target: PathBuf,
    recovery: PathBuf,
}

impl Take {
    fn interruption(&self) -> Option<String> {
        match self.stream.state() {
            AudioInputState::DeviceLost(reason) => Some(reason),
            _ if self.watcher.as_ref().is_some_and(Watcher::take_change) => {
                Some("The audio input changed while recording.".into())
            }
            _ => None,
        }
    }
}

pub struct NativeBackend {
    /// `None` means resolve the production store at start.
    store: Option<Store>,
    take: Option<Take>,
    level: Live<f32>,
    peaks: Peaks,
}

impl Default for NativeBackend {
    fn default() -> Self {
        Self {
            store: None,
            take: None,
            level: Live::new(0.0),
            peaks: Peaks::default(),
        }
    }
}

impl NativeBackend {
    #[cfg(test)]
    pub fn new(store: Store) -> Self {
        Self {
            store: Some(store),
            ..Self::default()
        }
    }

    fn store(&self) -> Result<Store, CaptureError> {
        self.store
            .clone()
            .map_or_else(Store::open, Ok)
            .map_err(|error| CaptureError::Store(error.to_string()))
    }

    fn resolve_device(&self, config: &CaptureConfig) -> Result<InputDevice, CaptureError> {
        let devices = self.devices();
        match config
            .device
            .as_deref()
            .map(str::trim)
            .filter(|id| !id.is_empty())
        {
            Some(id) => devices
                .into_iter()
                .find(|device| device.id == id)
                .ok_or_else(|| {
                    CaptureError::Failed(format!(
                        "The input device '{id}' is no longer available; pick another microphone."
                    ))
                }),
            None => devices
                .iter()
                .find(|device| device.is_default)
                .cloned()
                .or_else(|| devices.into_iter().next())
                .ok_or_else(|| CaptureError::Failed("No audio input device is available.".into())),
        }
    }
}

impl Backend for NativeBackend {
    /// The native bridge records the device's native layout and extracts any channel in
    /// Rust, so every mode is honourable here (#50) — subject only to the device having
    /// the channels the mode names, which `plan_layout` validates at start.
    fn supports_channel_mode(&self, _mode: ChannelMode) -> bool {
        true
    }

    fn devices(&self) -> Vec<InputDevice> {
        rune::list_audio_input_devices()
            .into_iter()
            .map(InputDevice::from)
            .collect()
    }

    fn permission(&self) -> MicPermission {
        Recorder::permission()
    }

    fn request_permission(&self, callback: PermissionCallback) {
        Recorder::request_permission(callback);
    }

    fn start(&mut self, config: &CaptureConfig) -> Result<(), CaptureError> {
        self.cancel();
        hotplug::clear();
        let device = self.resolve_device(config)?;
        let device_channels = device.channels.max(1);
        let (_, out_channels) = plan_layout(config.channels, device_channels)
            .map_err(|error| CaptureError::Failed(error.to_string()))?;
        match self.permission() {
            MicPermission::Denied => return Err(CaptureError::Denied),
            MicPermission::Restricted => return Err(CaptureError::Restricted),
            MicPermission::Granted | MicPermission::Undetermined => {}
        }

        let store = self.store()?;
        paths::relative_file(&config.file)
            .map_err(|error| CaptureError::Store(error.to_string()))?;
        let target = store.take_path(config.song, &config.file);
        let part = store
            .prepare_part(config.song)
            .map_err(|error| CaptureError::Store(error.to_string()))?;
        let recovery = store
            .prepare_capture_recovery(config.song)
            .map_err(|error| CaptureError::Store(error.to_string()))?;
        let rate = device.sample_rate.max(8_000);
        let kbps = if out_channels == 2 {
            STEREO_KBPS
        } else {
            MONO_KBPS
        };
        let writer =
            M4aWriter::new(&part, f64::from(rate), out_channels, kbps).map_err(write_error)?;

        self.peaks.reset();
        let ring = Arc::new(Ring::new(
            rate as usize * usize::from(device_channels) * RING_SECONDS,
        ));
        let callback_ring = ring.clone();
        let mut audio_config = AudioInputConfig::new(rate, device_channels)
            // Rune's own queue is unused by this backend.
            .buffer_capacity_samples(usize::from(device_channels) * 512)
            .on_samples(move |samples| callback_ring.push(samples));
        if !device.id.is_empty() {
            audio_config = audio_config.device_id(device.id);
        }
        let pipeline = Pipeline::start(
            ring,
            config.channels,
            device_channels,
            rate,
            self.peaks.clone(),
            writer,
            M4aWriter::write,
        )
        .map_err(|error| CaptureError::Io(format!("couldn't start the capture writer: {error}")))?;
        let watcher = Some(Watcher::start());
        let stream = AudioInputStream::open(audio_config)
            .map_err(|error| CaptureError::Failed(error.to_string()))?;
        self.take = Some(Take {
            stream,
            watcher,
            pipeline,
            rate,
            target,
            recovery,
        });
        Ok(())
    }

    fn stop(&mut self) -> Result<CapturedFile, CaptureError> {
        let Some(take) = self.take.take() else {
            return Err(CaptureError::NotRecording);
        };
        let interruption = take.interruption();
        take.stream.stop();
        self.level.set(0.0);
        let (writer, failure) = take.pipeline.shutdown()?;
        let part = writer.path().to_path_buf();
        if let Some(error) = failure {
            let closed = writer.finish_retaining().map_err(write_error);
            return Err(recover(&part, &take.recovery, error, closed.err()));
        }
        if let Some(reason) = interruption {
            return Err(CaptureError::Interrupted(reason));
        }
        if let Err(error) = writer.finish_retaining() {
            return Err(recover(&part, &take.recovery, write_error(error), None));
        }

        let target = take.target;
        if let Err(error) = move_to_take(&part, &target) {
            return Err(recover(&part, &take.recovery, error, None));
        }
        let measured = PeaksFile::from_file(&target).map_err(|error| {
            recover(
                &target,
                &take.recovery,
                CaptureError::Io(error.to_string()),
                None,
            )
        })?;
        // The sidecar is a derived cache; failure to write one must not cost the audio.
        let _ = measured.write_sidecar(&target);
        Ok(CapturedFile {
            part: target,
            duration: measured.duration,
            peaks: measured.bars(160),
        })
    }

    fn cancel(&mut self) {
        if let Some(take) = self.take.take() {
            take.stream.stop();
            // A write fault racing with Cancel still preserves the accepted prefix.
            if let Ok((writer, Some(error))) = take.pipeline.shutdown() {
                let part = writer.path().to_path_buf();
                let closed = writer.finish_retaining().map_err(write_error);
                let _ = recover(&part, &take.recovery, error, closed.err());
            }
        }
        self.level.set(0.0);
    }

    fn state(&self) -> CaptureState {
        let Some(take) = &self.take else {
            return CaptureState::Idle;
        };
        if let Some(error) = take.pipeline.failure() {
            return CaptureState::Failed(error);
        }
        take.interruption()
            .map_or(CaptureState::Recording, CaptureState::Interrupted)
    }

    fn elapsed(&self) -> f64 {
        self.take.as_ref().map_or(0.0, |take| {
            take.pipeline.frames.load(Ordering::Acquire) as f64 / f64::from(take.rate)
        })
    }

    fn level(&self) -> Live<f32> {
        if let Some(take) = &self.take {
            self.level.set(take.stream.level().meter());
        }
        self.level.clone()
    }

    fn peaks(&self) -> &Peaks {
        &self.peaks
    }
}

fn move_to_take(part: &Path, target: &Path) -> Result<(), CaptureError> {
    if let Some(parent) = target.parent() {
        std::fs::create_dir_all(parent).map_err(|error| file_error(parent, error))?;
    }
    std::fs::rename(part, target).map_err(|error| file_error(target, error))
}

fn file_error(path: &Path, error: std::io::Error) -> CaptureError {
    let detail = format!("{}: {error}", path.display());
    if error.kind() == std::io::ErrorKind::StorageFull {
        CaptureError::Write {
            kind: crate::audio::capture::WriteFailure::DiskFull,
            detail,
        }
    } else {
        CaptureError::Io(detail)
    }
}

fn recover(
    part: &Path,
    recovery: &Path,
    error: CaptureError,
    close_error: Option<CaptureError>,
) -> CaptureError {
    // Preserve bytes even if AudioToolbox could not close the container. Never promise a playable
    // file in that case, or give a path the launch sweep removes.
    let mut detail = error.to_string();
    if let Some(close_error) = close_error {
        detail.push_str(&format!("\n{close_error}"));
    }
    match std::fs::rename(part, recovery) {
        Ok(()) => detail.push_str(&format!(
            "\n{} {}",
            copy::CAPTURE_RECOVERY_DETAIL,
            recovery.display()
        )),
        Err(error) => detail.push_str(&format!("\n{} {error}", copy::CAPTURE_RECOVERY_FAILED)),
    }
    match error {
        CaptureError::Write { kind, .. } => CaptureError::Write { kind, detail },
        _ => CaptureError::Io(detail),
    }
}

/// The layout decision for a take, exposed for tests and for the console's pre-flight.
pub fn plan_layout(mode: ChannelMode, device_channels: u16) -> Result<(u16, u16), LayoutError> {
    channels::validate(mode, device_channels)?;
    Ok((device_channels, channels::out_channels(mode)))
}

#[cfg(test)]
mod tests;
