//! [`NativeBackend`]: the `Backend` implementation over `AudioInputStream` + [`M4aWriter`].
//!
//! Shape of a take:
//!
//! ```text
//! AudioQueue ──on_samples──► ring (bounded, drop-oldest) ──worker──► channel extract ──► AAC
//! ```
//!
//! The device is opened at its **native channel count** so Left/Right are real selections, not an
//! opaque AudioQueue downmix (`research/08-native-capture-bridge.md` §1.1). The real-time callback
//! never touches the file: it does one bounded push (and one pre-mix peak append), and a worker
//! thread drains the ring into the encoder. That is why no `ExtAudioFileWriteAsync` priming is
//! needed — every write happens off the audio thread.
//!
//! Finalise is fixed: `stream.stop` → drain ring → `writer.finish` → rename `.part` → duration from
//! the finished file → peaks sidecar. An interruption (HAL change, `DeviceLost`, encode error)
//! discards the `.part` and never touches an earlier take.

use std::collections::VecDeque;
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::mpsc::{self, Receiver};
use std::sync::{Arc, Condvar, Mutex, PoisonError};
use std::thread::JoinHandle;

use rune::{AudioInputConfig, AudioInputState, AudioInputStream, Live, MicPermission, Recorder};

use crate::audio::capture::{
    Backend, CaptureConfig, CaptureError, CaptureState, CapturedFile, ChannelMode, InputDevice,
    PermissionCallback,
};
use crate::audio::native::channels::{self, LayoutError};
use crate::audio::native::hotplug::{self, Watcher};
use crate::audio::native::writer::M4aWriter;
use crate::audio::waveform::{Peaks, PeaksFile};
use crate::copy;
use crate::store::{Store, paths};

/// How much captured PCM the ring may hold before the oldest samples are dropped. Two seconds is
/// far more than the writer needs to keep up with 48 kHz audio, and small enough that a stalled
/// encoder cannot grow the process.
const RING_SECONDS: f64 = 2.0;
/// AAC bitrate hints: 128 kbps for a stereo take, 64 kbps for mono (the measured mono setting).
const STEREO_KBPS: u32 = 128;
const MONO_KBPS: u32 = 64;

// --- the ring --------------------------------------------------------------

/// A bounded, drop-oldest `f32` ring between the capture callback and the writer worker.
///
/// The callback pushes whole frames and drops the oldest on overflow, so a slow disk truncates the
/// take instead of blocking the audio thread. Pushing after `close` is a no-op, which makes
/// teardown race-free.
struct Ring {
    capacity: usize,
    inner: Mutex<RingState>,
    ready: Condvar,
}

struct RingState {
    samples: VecDeque<f32>,
    closed: bool,
}

impl Ring {
    fn new(capacity: usize) -> Self {
        Self {
            capacity: capacity.max(1),
            inner: Mutex::new(RingState {
                samples: VecDeque::new(),
                closed: false,
            }),
            ready: Condvar::new(),
        }
    }

    /// Called from the capture callback. Never blocks on the writer.
    fn push(&self, samples: &[f32]) {
        if samples.is_empty() {
            return;
        }
        let mut state = self.inner.lock().unwrap_or_else(PoisonError::into_inner);
        if state.closed {
            return;
        }
        let overflow = (state.samples.len() + samples.len()).saturating_sub(self.capacity);
        if overflow > 0 {
            let drop_count = overflow.min(state.samples.len());
            state.samples.drain(..drop_count);
        }
        state.samples.extend(samples.iter().copied());
        drop(state);
        self.ready.notify_one();
    }

    /// Called by the worker: blocks until samples arrive, or returns `None` once the ring is
    /// closed **and** empty.
    fn take(&self) -> Option<Vec<f32>> {
        let mut state = self.inner.lock().unwrap_or_else(PoisonError::into_inner);
        loop {
            if !state.samples.is_empty() {
                return Some(state.samples.drain(..).collect());
            }
            if state.closed {
                return None;
            }
            state = self
                .ready
                .wait(state)
                .unwrap_or_else(PoisonError::into_inner);
        }
    }

    /// Stop accepting samples and let the worker finish what is buffered.
    fn close(&self) {
        let mut state = self.inner.lock().unwrap_or_else(PoisonError::into_inner);
        state.closed = true;
        drop(state);
        self.ready.notify_all();
    }
}

// --- the worker ------------------------------------------------------------

/// The capture→encode stage of one take. Dropping it aborts: the worker exits and the file is
/// deleted (a `.part` without a `moov` box is unplayable).
struct Pipeline {
    ring: Arc<Ring>,
    frames: Arc<AtomicU64>,
    error: Arc<Mutex<Option<String>>>,
    writer_back: Option<Receiver<M4aWriter>>,
    worker: Option<JoinHandle<()>>,
}

impl Pipeline {
    /// Start the drain worker. Returns the pipeline and the shared frame counter the backend reads
    /// for `elapsed()`.
    fn start(
        ring: Arc<Ring>,
        mode: ChannelMode,
        device_channels: u16,
        writer: M4aWriter,
    ) -> std::io::Result<(Self, Arc<AtomicU64>)> {
        let frames = Arc::new(AtomicU64::new(0));
        let error = Arc::new(Mutex::new(None));
        let (sender, receiver) = mpsc::channel();
        let worker = {
            let ring = Arc::clone(&ring);
            let frames = Arc::clone(&frames);
            let error = Arc::clone(&error);
            std::thread::Builder::new()
                .name("native-capture-writer".to_string())
                .spawn(move || {
                    let mut writer = writer;
                    let mut extracted = Vec::new();
                    while let Some(chunk) = ring.take() {
                        let whole_frames = chunk.len() / usize::from(device_channels);
                        if whole_frames == 0 {
                            continue;
                        }
                        if let Err(layout) =
                            channels::extract_into(mode, &chunk, device_channels, &mut extracted)
                        {
                            record_error(&error, layout.to_string());
                            break;
                        }
                        if extracted.is_empty() {
                            continue;
                        }
                        match writer.write(&extracted) {
                            Ok(()) => {
                                frames.fetch_add(whole_frames as u64, Ordering::Release);
                            }
                            Err(failure) => {
                                record_error(&error, failure.to_string());
                                break;
                            }
                        }
                    }
                    // Hand the writer back so `stop` can finish it; a failed send means the
                    // backend already gave up and dropping the writer aborts the file.
                    let _ = sender.send(writer);
                })?
        };
        Ok((
            Self {
                ring,
                frames: Arc::clone(&frames),
                error,
                writer_back: Some(receiver),
                worker: Some(worker),
            },
            frames,
        ))
    }

    /// Drain, stop the worker, and return the writer for `finish`.
    fn shutdown(mut self) -> Result<M4aWriter, CaptureError> {
        self.ring.close();
        if let Some(worker) = self.worker.take() {
            let _ = worker.join();
        }
        let Some(receiver) = self.writer_back.take() else {
            return Err(CaptureError::Io(
                "the capture writer was already collected".to_string(),
            ));
        };
        let writer = receiver.recv().map_err(|_| {
            CaptureError::Io("the capture writer thread stopped unexpectedly".to_string())
        })?;
        if let Some(message) = self
            .error
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .take()
        {
            // Dropping the writer deletes the partial: an encode error is a failed take.
            drop(writer);
            return Err(CaptureError::Failed(message));
        }
        Ok(writer)
    }
}

impl Drop for Pipeline {
    fn drop(&mut self) {
        self.ring.close();
        if let Some(worker) = self.worker.take() {
            let _ = worker.join();
        }
        // `writer_back` drops here. A writer still queued inside it deletes its `.part` on drop,
        // which is exactly the abort path.
    }
}

fn record_error(slot: &Mutex<Option<String>>, message: String) {
    let mut slot = slot.lock().unwrap_or_else(PoisonError::into_inner);
    if slot.is_none() {
        *slot = Some(message);
    }
}

// --- the backend -----------------------------------------------------------

/// Per-device capture with Rune's `AudioInputStream`, channel selection, and an AAC writer.
pub struct NativeBackend {
    /// `None` means "resolve the production store at start".
    store: Option<Store>,
    stream: Option<AudioInputStream>,
    pipeline: Option<Pipeline>,
    watcher: Option<Watcher>,
    target: Option<PathBuf>,
    part_dir: Option<PathBuf>,
    /// Terminal states this backend sets itself (`Finishing`, `Failed`, `Interrupted`).
    state: CaptureState,
    /// Why the take was interrupted, published by any state read (the console polls at ~20 Hz).
    interrupted: Mutex<Option<String>>,
    /// Audio frames handed to the encoder; `elapsed` is this over the sample rate.
    frames: Arc<AtomicU64>,
    sample_rate: u32,
    level: Live<f32>,
    peaks: Peaks,
}

impl Default for NativeBackend {
    fn default() -> Self {
        Self {
            store: None,
            stream: None,
            pipeline: None,
            watcher: None,
            target: None,
            part_dir: None,
            state: CaptureState::Idle,
            interrupted: Mutex::new(None),
            frames: Arc::new(AtomicU64::new(0)),
            sample_rate: crate::audio::capture::DEFAULT_RATE,
            level: Live::new(0.0),
            peaks: Peaks::default(),
        }
    }
}

impl NativeBackend {
    /// A backend rooted at an explicit store (tests and scenes).
    pub fn new(store: Store) -> Self {
        Self {
            store: Some(store),
            ..Self::default()
        }
    }

    fn store(&self) -> Result<Store, CaptureError> {
        match &self.store {
            Some(store) => Ok(store.clone()),
            None => Store::open().map_err(|error| CaptureError::Store(error.to_string())),
        }
    }

    /// Detect an interruption from any UI poll: the HAL listener, or Rune's own `DeviceLost`.
    ///
    /// This only stops the stream and closes the ring — the writer lives on the worker thread, so
    /// actually discarding the take happens in `stop`/`cancel`, both of which hold `&mut self`.
    fn poll_interruption(&self) {
        if self.pipeline.is_none() {
            return;
        }
        if self
            .interrupted
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .is_some()
        {
            return;
        }

        let mut reason = match &self.stream {
            Some(stream) => match stream.state() {
                AudioInputState::DeviceLost(reason) => Some(reason),
                _ => None,
            },
            None => None,
        };
        if reason.is_none() && self.watcher.as_ref().is_some_and(Watcher::take_change) {
            reason = Some("The audio input changed while recording.".to_string());
        }
        let Some(reason) = reason else {
            return;
        };

        {
            let mut slot = self
                .interrupted
                .lock()
                .unwrap_or_else(PoisonError::into_inner);
            if slot.is_some() {
                return;
            }
            *slot = Some(reason);
        }
        // Stop producing samples now; the worker drains and exits on its own.
        if let Some(stream) = &self.stream {
            stream.stop();
        }
        if let Some(pipeline) = &self.pipeline {
            pipeline.ring.close();
        }
        if let Some(stream) = &self.stream {
            self.level.set(stream.level().meter());
        }
    }

    fn take_interruption(&self) -> Option<String> {
        self.interrupted
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clone()
    }

    fn discard_part(&mut self) {
        let Some(dir) = self.part_dir.clone() else {
            return;
        };
        remove_files_in(&dir);
        self.part_dir = None;
        self.target = None;
    }

    /// Terminal failure: stop everything, discard the partial, report `state`.
    fn fail(&mut self, state: CaptureState, error: CaptureError) -> CaptureError {
        self.cancel();
        self.state = state;
        error
    }

    fn cleanup_after_take(&mut self) {
        self.stream = None;
        self.watcher = None;
        *self
            .interrupted
            .lock()
            .unwrap_or_else(PoisonError::into_inner) = None;
        // The meter must fall to zero once the device is released; the take's frame count is
        // deliberately left alone so the timecode shows the finished length until the next start.
        self.level.set(0.0);
        hotplug::clear();
    }

    fn rate(&self) -> u32 {
        self.sample_rate.max(1)
    }

    fn target_for(&self, store: &Store, config: &CaptureConfig) -> Result<PathBuf, CaptureError> {
        paths::relative_file(&config.file)
            .map_err(|error| CaptureError::Store(error.to_string()))?;
        Ok(store.take_path(config.song, &config.file))
    }

    /// Resolve the configured device, or the system default. Fails loudly rather than recording
    /// from whatever happens to be plugged in.
    fn resolve_device(&self, config: &CaptureConfig) -> Result<InputDevice, CaptureError> {
        let devices = list_devices();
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
            None => {
                let default = devices.iter().find(|device| device.is_default).cloned();
                default
                    .or_else(|| devices.into_iter().next())
                    .ok_or_else(|| {
                        CaptureError::Failed("No audio input device is available.".to_string())
                    })
            }
        }
    }
}

impl Backend for NativeBackend {
    fn devices(&self) -> Vec<InputDevice> {
        list_devices()
    }

    fn permission(&self) -> MicPermission {
        Recorder::permission()
    }

    fn request_permission(&self, callback: PermissionCallback) {
        Recorder::request_permission(callback);
    }

    fn start(&mut self, config: &CaptureConfig) -> Result<(), CaptureError> {
        // A new attempt supersedes anything in flight; never leave a stale take behind.
        if self.pipeline.is_some() || self.stream.is_some() {
            self.cancel();
        }
        self.state = CaptureState::Idle;
        hotplug::clear();

        // 1. The device, and whether this mode can be honoured on it. Both are pure lookups, so
        //    they come before permission: a vanished device is the more useful message.
        let device = self.resolve_device(config)?;
        let device_channels = device.channels.max(1);
        if let Err(layout) = channels::validate(config.channels, device_channels) {
            return Err(self.fail(
                CaptureState::Failed(layout.to_string()),
                CaptureError::Failed(layout.to_string()),
            ));
        }
        let out_channels = channels::out_channels(config.channels);

        // 2. Permission. `AudioInputStream::open` performs no TCC check on macOS, so without this
        //    gate a denied app records silence with no error.
        match Recorder::permission() {
            MicPermission::Denied => {
                return Err(self.fail(
                    CaptureState::Failed(copy::MIC_DENIED.to_string()),
                    CaptureError::Denied,
                ));
            }
            MicPermission::Restricted => {
                return Err(self.fail(
                    CaptureState::Failed(CaptureError::Restricted.to_string()),
                    CaptureError::Restricted,
                ));
            }
            MicPermission::Granted | MicPermission::Undetermined => {}
        }

        // 3. Paths: `.part/` is readied and the final take path validated before anything opens.
        let store = self.store()?;
        let target = self.target_for(&store, config)?;
        let part = store
            .prepare_part(config.song)
            .map_err(|error| CaptureError::Store(error.to_string()))?;
        let part_dir = store.part_dir(config.song);
        let rate = device.sample_rate.max(8_000);

        // 4. The writer, before the stream: a refused file must not start a microphone.
        let kbps = if out_channels == 2 {
            STEREO_KBPS
        } else {
            MONO_KBPS
        };
        let writer = match M4aWriter::new(&part, f64::from(rate), out_channels, kbps) {
            Ok(writer) => writer,
            Err(error) => {
                let message = error.to_string();
                self.part_dir = Some(part_dir);
                return Err(self.fail(
                    CaptureState::Failed(message.clone()),
                    CaptureError::Io(message),
                ));
            }
        };

        // 5. Open at the device's native channel count. `channels` is validated as 1..=8 by Rune
        //    and by `AudioInputDevice`, so this is the closest honest request to "all channels".
        //    The take's start clears the trace before the first samples can land.
        self.peaks.reset();
        let ring = Arc::new(Ring::new(
            (f64::from(rate) * f64::from(device_channels) * RING_SECONDS) as usize,
        ));
        let peaks = self.peaks.clone();
        let callback_ring = Arc::clone(&ring);
        let mut audio_config = AudioInputConfig::new(rate, device_channels)
            // The samples come through the callback; Rune's own ring is only a fallback, so keep
            // it small instead of letting it memmove 96 KB on every callback.
            .buffer_capacity_samples(usize::from(device_channels) * 512)
            .on_samples(move |samples| {
                // Pre-mix peaks (the product's meter rule) plus the writer's queue.
                peaks.push_samples(samples, device_channels, rate);
                callback_ring.push(samples);
            });
        if !device.id.is_empty() {
            audio_config = audio_config.device_id(device.id.clone());
        }
        let stream = match AudioInputStream::open(audio_config) {
            Ok(stream) => stream,
            Err(error) => {
                // Dropping the writer deletes the `.part` it created.
                drop(writer);
                let message = error.to_string();
                self.part_dir = Some(part_dir);
                return Err(self.fail(
                    CaptureState::Failed(message.clone()),
                    CaptureError::Failed(message),
                ));
            }
        };

        // 6. The drain worker, then the listener. Order matters: if the worker cannot start, the
        //    stream must be stopped before we report.
        let (pipeline, frames) =
            match Pipeline::start(Arc::clone(&ring), config.channels, device_channels, writer) {
                Ok(started) => started,
                Err(error) => {
                    stream.stop();
                    let message = format!("couldn't start the capture writer: {error}");
                    self.part_dir = Some(part_dir);
                    return Err(self.fail(
                        CaptureState::Failed(message.clone()),
                        CaptureError::Io(message),
                    ));
                }
            };

        self.sample_rate = rate;
        self.frames = frames;
        self.stream = Some(stream);
        self.pipeline = Some(pipeline);
        self.watcher = Some(Watcher::start());
        self.target = Some(target);
        self.part_dir = Some(part_dir);
        self.state = CaptureState::Idle;
        Ok(())
    }

    fn stop(&mut self) -> Result<CapturedFile, CaptureError> {
        self.poll_interruption();
        if let Some(reason) = self.take_interruption() {
            return Err(self.fail(
                CaptureState::Interrupted(reason.clone()),
                CaptureError::Interrupted(reason),
            ));
        }
        let Some(pipeline) = self.pipeline.take() else {
            return Err(CaptureError::NotRecording);
        };
        self.state = CaptureState::Finishing;

        // 1. Stop capture first: AudioQueue teardown joins the callback, so no sample arrives
        //    after this point.
        if let Some(stream) = self.stream.take() {
            stream.stop();
        }
        // 2. Drain what is buffered into the encoder and take the file back.
        let writer = match pipeline.shutdown() {
            Ok(writer) => writer,
            Err(error) => {
                self.cleanup_after_take();
                self.discard_part();
                self.state = CaptureState::Failed(error.to_string());
                return Err(error);
            }
        };
        let part = writer.path().to_path_buf();
        let Some(target) = self.target.clone() else {
            drop(writer);
            let error = CaptureError::Io("the take had no destination".to_string());
            self.cleanup_after_take();
            self.discard_part();
            self.state = CaptureState::Failed(error.to_string());
            return Err(error);
        };

        // 3. Dispose the file **before** it is exposed at its final path: only dispose writes the
        //    `moov` index, and a take without one is unplayable.
        if let Err(error) = writer.finish() {
            let message = error.to_string();
            let _ = std::fs::remove_file(&part);
            self.cleanup_after_take();
            self.discard_part();
            self.state = CaptureState::Failed(message.clone());
            return Err(CaptureError::Io(message));
        }

        // 4. Rename `.part` → the store's take path.
        if let Some(parent) = target.parent()
            && let Err(error) = std::fs::create_dir_all(parent)
        {
            let message = format!("{}: {error}", parent.display());
            let _ = std::fs::remove_file(&part);
            self.cleanup_after_take();
            self.discard_part();
            self.state = CaptureState::Failed(message.clone());
            return Err(CaptureError::Io(message));
        }
        if part != target
            && let Err(error) = std::fs::rename(&part, &target)
        {
            let message = format!("{}: {error}", target.display());
            let _ = std::fs::remove_file(&part);
            self.cleanup_after_take();
            self.discard_part();
            self.state = CaptureState::Failed(message.clone());
            return Err(CaptureError::Io(message));
        }

        // 5. Duration and peaks come from the finished file — never from a wall clock.
        let measured = match PeaksFile::from_file(&target) {
            Ok(measured) => measured,
            Err(error) => {
                let _ = std::fs::remove_file(&target);
                let message = error.to_string();
                self.cleanup_after_take();
                self.discard_part();
                self.state = CaptureState::Failed(message.clone());
                return Err(CaptureError::Io(message));
            }
        };
        // The sidecar is a derived cache: a write failure must not throw away good audio.
        let _ = measured.write_sidecar(&target);

        let duration = measured.duration;
        let peaks = measured.bars(160);
        self.cleanup_after_take();
        self.discard_part();
        self.state = CaptureState::Idle;
        Ok(CapturedFile {
            part: target,
            duration,
            peaks,
        })
    }

    fn cancel(&mut self) {
        if let Some(stream) = self.stream.take() {
            stream.stop();
        }
        // Dropping the pipeline closes the ring, joins the worker, and deletes the `.part`.
        self.pipeline = None;
        self.cleanup_after_take();
        self.frames.store(0, Ordering::Release);
        self.discard_part();
        self.state = CaptureState::Idle;
    }

    fn state(&self) -> CaptureState {
        self.poll_interruption();
        if let Some(reason) = self.take_interruption() {
            return CaptureState::Interrupted(reason);
        }
        match &self.state {
            CaptureState::Finishing | CaptureState::Failed(_) | CaptureState::Interrupted(_) => {
                self.state.clone()
            }
            _ if self.pipeline.is_some() => CaptureState::Recording,
            _ => CaptureState::Idle,
        }
    }

    fn elapsed(&self) -> f64 {
        self.poll_interruption();
        self.frames.load(Ordering::Acquire) as f64 / f64::from(self.rate())
    }

    fn level(&self) -> Live<f32> {
        self.poll_interruption();
        if let Some(stream) = &self.stream {
            self.level.set(stream.level().meter());
        }
        self.level.clone()
    }

    fn peaks(&self) -> &Peaks {
        self.poll_interruption();
        &self.peaks
    }
}

fn list_devices() -> Vec<InputDevice> {
    rune::list_audio_input_devices()
        .into_iter()
        .map(InputDevice::from)
        .collect()
}

/// Remove the files inside `dir`, never recursing. Used only for the song's `.part/` folder.
fn remove_files_in(dir: &std::path::Path) {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        if path.is_file() {
            let _ = std::fs::remove_file(path);
        }
    }
}

/// The layout decision for a take, exposed for tests and for the console's pre-flight.
pub fn plan_layout(mode: ChannelMode, device_channels: u16) -> Result<(u16, u16), LayoutError> {
    channels::validate(mode, device_channels)?;
    Ok((device_channels, channels::out_channels(mode)))
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use super::{NativeBackend, Ring, plan_layout};
    use crate::audio::capture::{Backend, CaptureConfig, CaptureError, CaptureState, ChannelMode};
    use crate::store::Store;
    use crate::testsupport::TempRoot;

    fn backend(root: &TempRoot) -> NativeBackend {
        NativeBackend::new(Store::with_root(root.path()))
    }

    #[test]
    fn ring_drops_the_oldest_samples_and_drains_on_close() {
        let ring = Arc::new(Ring::new(4));
        ring.push(&[1.0, 2.0, 3.0]);
        ring.push(&[4.0, 5.0]);
        // Capacity is four samples, so 1.0 was pushed out.
        assert_eq!(ring.take(), Some(vec![2.0, 3.0, 4.0, 5.0]));
        ring.push(&[6.0]);
        ring.close();
        assert_eq!(ring.take(), Some(vec![6.0]), "close drains, never discards");
        assert_eq!(ring.take(), None);
        ring.push(&[7.0]);
        assert_eq!(ring.take(), None, "a closed ring accepts nothing");
    }

    #[test]
    fn layout_is_validated_before_any_file_exists() {
        assert!(plan_layout(ChannelMode::Left, 1).is_err());
        assert_eq!(plan_layout(ChannelMode::Left, 2), Ok((2, 1)));
        assert_eq!(plan_layout(ChannelMode::Stereo, 6), Ok((6, 2)));
        assert_eq!(plan_layout(ChannelMode::Mix, 1), Ok((1, 1)));
    }

    #[test]
    fn an_unknown_device_is_refused_without_starting() {
        let root = TempRoot::new("u05-backend");
        let mut capture = backend(&root);
        let song = uuid::Uuid::new_v4();
        let mut config = CaptureConfig::new(song, "Takes/Take 1.m4a");
        config.device = Some("no-such-device-uid".to_string());

        let error = capture.start(&config);
        assert!(
            matches!(error, Err(CaptureError::Failed(_))),
            "a vanished device is a failure, got {error:?}"
        );
        assert_eq!(capture.elapsed(), 0.0);
        assert_eq!(capture.state(), CaptureState::Idle);
        let part_dir = Store::with_root(root.path()).part_dir(song);
        assert!(!part_dir.exists(), "no in-flight folder was created");
    }

    #[test]
    fn stop_without_a_take_is_not_recording() {
        let root = TempRoot::new("u05-not-recording");
        let mut capture = backend(&root);
        assert!(matches!(capture.stop(), Err(CaptureError::NotRecording)));
    }

    /// The whole off-hardware chain: ring → worker → channel extraction → AAC → `moov`.
    #[test]
    fn worker_drains_the_ring_into_a_playable_file() {
        use super::Pipeline;
        use crate::audio::native::writer::M4aWriter;

        let root = TempRoot::new("u05-pipeline");
        let path = root.path().join("pipeline.part");
        let mut writer = match M4aWriter::new(&path, 48_000.0, 1, 64) {
            Ok(writer) => writer,
            Err(error) => panic!("create failed: {error}"),
        };
        // A stereo device, mixed down: two seconds of a hot left channel and a silent right one.
        let ring = Arc::new(Ring::new(48_000 * 2 * 2));
        let mut pcm = Vec::new();
        for frame in 0..96_000 {
            let phase = std::f64::consts::TAU * 440.0 * (frame as f64 / 48_000.0);
            pcm.push((phase.sin() as f32) * 0.35);
            pcm.push(0.0);
        }
        let (pipeline, frames) =
            match Pipeline::start(Arc::clone(&ring), ChannelMode::Mix, 2, writer) {
                Ok(started) => started,
                Err(error) => panic!("worker failed to start: {error}"),
            };
        for chunk in pcm.chunks(4_096) {
            ring.push(chunk);
        }
        writer = match pipeline.shutdown() {
            Ok(writer) => writer,
            Err(error) => panic!("shutdown failed: {error:?}"),
        };
        assert_eq!(
            frames.load(std::sync::atomic::Ordering::Acquire),
            96_000,
            "every input frame reached the encoder"
        );
        if let Err(error) = writer.finish() {
            panic!("finish failed: {error}");
        }

        let bytes = std::fs::read(&path).unwrap_or_default();
        assert_eq!(&bytes[4..8], b"ftyp");
        assert!(bytes.windows(4).any(|window| window == b"moov"));
        assert!(bytes.len() > 1_000, "the take has audio in it");
    }
}
