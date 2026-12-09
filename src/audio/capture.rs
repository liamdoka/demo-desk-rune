//! Capture backend boundary. U04 implements the `Recorder` path; U05 adds the native bridge.
//!
//! One take is: permission gate → `Recorder` writing into `Songs/<id>/.part/` → stop → rename to
//! the store-provided take path → measure duration and peaks **from the finished file** → write
//! the `.peaks.json` cache → return. The console drives this through [`Backend`] and never learns
//! which implementation wrote the file.
//!
//! # Channel modes on this backend
//!
//! `Recorder` wraps `AVAudioRecorder`, which records the system input at one or two channels:
//!
//! * [`ChannelMode::Stereo`] asks for two channels and passes the device's interleaved pairs
//!   through unchanged.
//! * [`ChannelMode::Mix`] asks for **mono**, so the system mixes before Rune sees the samples.
//!   The meter and the live peaks are therefore post-mix on this backend — the one place the
//!   product's "meter is pre-mix" rule cannot hold. The native bridge (U05) records the native
//!   channel count and mixes in Rust, restoring the pre-mix meter.
//! * [`ChannelMode::Left`] and [`ChannelMode::Right`] return [`CaptureError::Unsupported`]; they
//!   need U05. The console hides or greys them, with an honest note.
//!
//! # Headless
//!
//! `Recorder` writes 16-bit mono **WAV** whenever a [`FakeMicrophone`](rune::FakeMicrophone) is
//! installed, even when the recorder was configured for AAC; the take is renamed to the requested
//! name, so a headless take's bytes are WAV under an `.m4a` name. Measurement sniffs the bytes,
//! not the extension, so tests are honest. The AAC branch itself needs one manual Mac check per
//! release (see `docs/plan/05-verification-and-release.md`).
//!
//! # Live peaks
//!
//! `Recorder` exposes a meter but no PCM, so the live trace is derived from the smoothed peak
//! level at the poll cadence — an honest approximation, not a sample-accurate waveform. It is
//! replaced by the measured trace when the take is finalised. Backends with samples call
//! [`Peaks::push_samples`](super::waveform::Peaks::push_samples) instead.

use std::path::{Path, PathBuf};
use std::sync::{Mutex, PoisonError};

use rune::{AudioInputDevice, Live, MicPermission, RecordFormat, Recorder, RecorderState};

use crate::copy;
use crate::domain::SongId;
use crate::store::{Store, paths};

use super::waveform::{Peaks, PeaksFile};

/// The default capture rate: what the shipped app recorded, and what `Recorder` uses.
pub const DEFAULT_RATE: u32 = 44_100;
/// How often the live peak trace may publish (20 Hz).
pub const LIVE_PUBLISH_SECONDS: f64 = 0.05;

// --- inputs and modes ------------------------------------------------------

/// A microphone the console can list. Mirrors `AudioInputDevice` without leaking Rune's type.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct InputDevice {
    pub id: String,
    pub name: String,
    pub is_default: bool,
    pub channels: u16,
    pub sample_rate: u32,
}

impl From<AudioInputDevice> for InputDevice {
    fn from(device: AudioInputDevice) -> Self {
        Self {
            id: device.id().to_string(),
            name: device.name().to_string(),
            is_default: device.is_default(),
            channels: device.channels(),
            sample_rate: device.sample_rate(),
        }
    }
}

/// Which channels a take keeps. Persisted as text through `Prefs`.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum ChannelMode {
    #[default]
    Stereo,
    Mix,
    Left,
    Right,
}

impl ChannelMode {
    /// Every mode, in the order both channel pickers offer them.
    pub const ALL: [ChannelMode; 4] = [
        ChannelMode::Stereo,
        ChannelMode::Mix,
        ChannelMode::Left,
        ChannelMode::Right,
    ];

    /// The picker's label for this mode: the shipped app's wording ("Mix to mono"),
    /// shared by both pickers so they name every mode identically (#50).
    pub fn label(self) -> &'static str {
        match self {
            Self::Stereo => "Stereo",
            Self::Mix => "Mix to mono",
            Self::Left => "Left",
            Self::Right => "Right",
        }
    }

    /// The channel count this backend would request, or `None` when only U05 can honour it.
    pub fn recorder_channels(self) -> Option<u16> {
        match self {
            Self::Stereo => Some(2),
            Self::Mix => Some(1),
            Self::Left | Self::Right => None,
        }
    }

    /// `"stereo"`, `"mix"`, `"left"`, `"right"` — the store keeps text so it does not depend on
    /// this enum.
    pub fn as_pref(self) -> &'static str {
        match self {
            Self::Stereo => "stereo",
            Self::Mix => "mix",
            Self::Left => "left",
            Self::Right => "right",
        }
    }

    pub fn from_pref(value: &str) -> Option<Self> {
        match value.trim().to_ascii_lowercase().as_str() {
            "stereo" => Some(Self::Stereo),
            "mix" => Some(Self::Mix),
            "left" => Some(Self::Left),
            "right" => Some(Self::Right),
            _ => None,
        }
    }
}

impl std::fmt::Display for ChannelMode {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str(self.as_pref())
    }
}

/// Everything one take needs: where it goes, from where, and how it is mixed.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CaptureConfig {
    /// `None` is the system default input.
    pub device: Option<String>,
    pub channels: ChannelMode,
    /// The console's tempo, carried for the recorder's future use. U04 does not read it.
    pub bpm_hint: Option<u16>,
    /// The song whose `.part/` folder holds the in-flight file.
    pub song: SongId,
    /// The **final** take file, relative to the song folder (`Takes/Take 3.m4a`), chosen by the
    /// store/console before recording starts.
    pub file: String,
}

impl CaptureConfig {
    pub fn new(song: SongId, file: impl Into<String>) -> Self {
        Self {
            device: None,
            channels: ChannelMode::default(),
            bpm_hint: None,
            song,
            file: file.into(),
        }
    }
}

/// A finished take, ready for the document (field `part` is the finalised path, kept under its
/// brief-mandated name).
#[derive(Clone, Debug, PartialEq)]
pub struct CapturedFile {
    /// The take at its final `Takes/…` path.
    pub part: PathBuf,
    /// Seconds, decoded from the finished file — never read from a wall clock.
    pub duration: f64,
    /// Normalised 160-bar preview for the review card; the same data is in the sidecar.
    pub peaks: Vec<f32>,
}

/// Where capture is, as the console sees it.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub enum CaptureState {
    #[default]
    Idle,
    Recording,
    Finishing,
    Failed(CaptureError),
    Interrupted(String),
}

/// A capture failure with enough shape for the console to choose a callout.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum CaptureError {
    /// TCC says no; only System Settings can change it.
    Denied,
    /// Device management or parental controls say no.
    Restricted,
    /// This backend cannot honour the mode (Left/Right need U05).
    Unsupported(ChannelMode),
    NotRecording,
    /// The input went away; the partial was discarded and prior takes are untouched.
    Interrupted(String),
    /// Any other backend refusal (in use, unwritable path, …), verbatim.
    Failed(String),
    /// The store could not provide or create the take's paths.
    Store(String),
    /// Renaming, removing or reading the take failed.
    Io(String),
    /// Encoding failed or the bounded input queue could no longer keep up.
    Write {
        kind: WriteFailure,
        detail: String,
    },
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum WriteFailure {
    DiskFull,
    Encode,
    Overflow,
}

impl std::fmt::Display for CaptureError {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Denied => formatter.write_str(copy::MIC_DENIED),
            Self::Restricted => {
                formatter.write_str("Microphone access is restricted on this device.")
            }
            Self::Unsupported(mode) => write!(
                formatter,
                "The {mode} channel mode needs the alternative capture backend."
            ),
            Self::NotRecording => formatter.write_str("Not recording."),
            Self::Interrupted(reason) | Self::Failed(reason) => formatter.write_str(reason),
            Self::Store(reason) | Self::Io(reason) => formatter.write_str(reason),
            Self::Write { detail, .. } => formatter.write_str(detail),
        }
    }
}

impl std::error::Error for CaptureError {}

// --- the boundary ----------------------------------------------------------

/// A permission answer delivered later (the system prompt and the fake microphone both answer on
/// their own thread). Boxed so the trait stays object-safe for the console.
pub type PermissionCallback = Box<dyn FnOnce(MicPermission) + Send + 'static>;

/// What the console talks to. U05 swaps the implementation, not the console.
pub trait Backend: Send {
    /// Whether this backend can honour `mode` for a take. The default is the `Recorder`
    /// backend's answer (Stereo and Mix only); the native bridge overrides it because it
    /// extracts any channel from the device's native layout. Both channel pickers ask this
    /// one question, so they can never disagree about what is on offer.
    fn supports_channel_mode(&self, mode: ChannelMode) -> bool {
        mode.recorder_channels().is_some()
    }

    fn devices(&self) -> Vec<InputDevice>;
    fn permission(&self) -> MicPermission;
    fn request_permission(&self, callback: PermissionCallback);
    /// Rune's fake recorder follows the virtual clock of the runtime thread that started it.
    fn uses_runtime_clock(&self) -> bool {
        false
    }
    /// Writes `<song>/.part/`, after the permission and channel-mode gates.
    fn start(&mut self, config: &CaptureConfig) -> Result<(), CaptureError>;
    /// Stops, renames to the configured take path, measures the file, writes its sidecar.
    fn stop(&mut self) -> Result<CapturedFile, CaptureError>;
    /// Discards an in-flight take. Prior takes are never touched.
    fn cancel(&mut self);
    fn state(&self) -> CaptureState;
    /// Seconds of audio recorded, pauses excluded.
    fn elapsed(&self) -> f64;
    /// The smoothed 0…1 level for the meter bar.
    fn level(&self) -> Live<f32>;
    /// The live waveform.
    fn peaks(&self) -> &Peaks;
}

/// The app-facing capture handle: one stable value in `AudioState`, whatever backend is inside.
pub struct Capture {
    backend: Option<Box<dyn Backend>>,
    idle_peaks: Peaks,
    idle_level: Live<f32>,
}

impl Default for Capture {
    fn default() -> Self {
        Self::new(Box::new(RecorderBackend::default()))
    }
}

impl Capture {
    pub fn new(backend: Box<dyn Backend>) -> Self {
        Self {
            backend: Some(backend),
            idle_peaks: Peaks::default(),
            idle_level: Live::new(0.0),
        }
    }

    /// Swap in the native bridge (U05) or a test double.
    pub fn set_backend(&mut self, backend: Box<dyn Backend>) {
        self.backend = Some(backend);
    }

    pub fn take_backend(&mut self) -> Option<Box<dyn Backend>> {
        self.backend.take()
    }

    pub fn available(&self) -> bool {
        self.backend.is_some()
    }

    /// Whether the installed backend can honour `mode`. With no backend installed (a take
    /// owns it on a worker) the `Recorder` backend's answer stands in, so a picker never
    /// offers a mode the take could not start with.
    pub fn supports_channel_mode(&self, mode: ChannelMode) -> bool {
        self.backend.as_ref().map_or_else(
            || mode.recorder_channels().is_some(),
            |backend| backend.supports_channel_mode(mode),
        )
    }

    /// The modes the installed backend can honour, in picker order.
    pub fn supported_channel_modes(&self) -> Vec<ChannelMode> {
        ChannelMode::ALL
            .into_iter()
            .filter(|mode| self.supports_channel_mode(*mode))
            .collect()
    }

    /// The modes the installed backend cannot honour, in picker order.
    pub fn unsupported_channel_modes(&self) -> Vec<ChannelMode> {
        ChannelMode::ALL
            .into_iter()
            .filter(|mode| !self.supports_channel_mode(*mode))
            .collect()
    }

    pub fn devices(&self) -> Vec<InputDevice> {
        self.backend
            .as_ref()
            .map_or_else(list_devices, |backend| backend.devices())
    }

    pub fn permission(&self) -> MicPermission {
        self.backend
            .as_ref()
            .map_or_else(Recorder::permission, |backend| backend.permission())
    }

    /// Ergonomic form of [`Backend::request_permission`] for callers holding a `Capture`.
    pub fn request_permission<F>(&self, callback: F)
    where
        F: FnOnce(MicPermission) + Send + 'static,
    {
        if let Some(backend) = &self.backend {
            backend.request_permission(Box::new(callback));
        }
    }

    pub fn state(&self) -> CaptureState {
        self.backend
            .as_ref()
            .map_or(CaptureState::Finishing, |backend| backend.state())
    }

    pub fn elapsed(&self) -> f64 {
        self.backend
            .as_ref()
            .map_or(0.0, |backend| backend.elapsed())
    }

    pub fn level(&self) -> Live<f32> {
        self.backend
            .as_ref()
            .map_or_else(|| self.idle_level.clone(), |backend| backend.level())
    }

    pub fn peaks(&self) -> &Peaks {
        self.backend
            .as_ref()
            .map_or(&self.idle_peaks, |backend| backend.peaks())
    }

    /// Read the live values once per `poll`: advances the level-derived peak trace and returns
    /// the elapsed seconds for the timecode.
    pub fn poll(&self) -> f64 {
        let _ = self.level();
        self.elapsed()
    }
}

// --- the Recorder backend --------------------------------------------------

/// Rune's `Recorder` behind [`Backend`]: default (or picked-but-default) device, AAC in release,
/// WAV under a fake microphone.
pub struct RecorderBackend {
    /// `None` means "resolve the production store at start".
    store: Option<Store>,
    recorder: Option<Recorder>,
    /// Where the current take will be renamed to.
    target: Option<PathBuf>,
    /// `Songs/<id>/.part/`, for discarding whatever the recorder left.
    part_dir: Option<PathBuf>,
    /// Terminal state our finalise sets (`Finishing`, `Failed`, `Interrupted`).
    state: CaptureState,
    /// The rate requested from the device; also the live peak bucket rate.
    sample_rate: u32,
    /// A stable handle before the first take and after cancel.
    idle_level: Live<f32>,
    peaks: Peaks,
    /// Serialises the peak observation bookkeeping across a poll and a canvas read.
    observing: Mutex<()>,
}

impl Default for RecorderBackend {
    fn default() -> Self {
        Self {
            store: None,
            recorder: None,
            target: None,
            part_dir: None,
            state: CaptureState::Idle,
            sample_rate: DEFAULT_RATE,
            idle_level: Live::new(0.0),
            peaks: Peaks::default(),
            observing: Mutex::new(()),
        }
    }
}

impl RecorderBackend {
    /// A recorder rooted at an explicit store (tests and scenes).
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

    /// Read the recorder's level once and fold its peak into the live trace.
    fn observe(&self) {
        let Some(recorder) = &self.recorder else {
            return;
        };
        // A poisoned lock only costs this one observation.
        let _guard = self
            .observing
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        let level = recorder.level();
        let elapsed = recorder.elapsed();
        let peak = 10.0_f32.powf(level.peak_db() / 20.0);
        self.peaks.observe_peak(peak, elapsed, self.sample_rate);
    }

    /// The take's final path, validated so a malformed document name cannot escape the song
    /// folder.
    fn target_for(&self, store: &Store, config: &CaptureConfig) -> Result<PathBuf, CaptureError> {
        paths::relative_file(&config.file)
            .map_err(|error| CaptureError::Store(error.to_string()))?;
        Ok(store.take_path(config.song, &config.file))
    }

    /// Delete the in-flight file(s). Only `.part/` is touched — prior takes live in `Takes/`.
    fn discard_part(&mut self) {
        let Some(dir) = self.part_dir.clone() else {
            return;
        };
        remove_files_in(&dir);
        self.target = None;
    }

    /// Terminal failure: discard the partial and report the typed cause.
    fn fail(&mut self, error: CaptureError) -> CaptureError {
        if let Some(recorder) = self.recorder.take() {
            recorder.cancel();
        }
        self.discard_part();
        self.state = match &error {
            CaptureError::Interrupted(reason) => CaptureState::Interrupted(reason.clone()),
            _ => CaptureState::Failed(error.clone()),
        };
        error
    }

    /// The rate to ask for: the picked device's native rate when it is known, otherwise the
    /// product default. A fake microphone ignores it and writes at its own rate.
    fn rate_for(config: &CaptureConfig) -> u32 {
        config
            .device
            .as_deref()
            .and_then(|id| list_devices().into_iter().find(|device| device.id == id))
            .map(|device| device.sample_rate)
            .filter(|rate| *rate >= 8_000)
            .unwrap_or(DEFAULT_RATE)
    }

    /// Rune's recorder phases as the console's four states (`Starting` already counts as
    /// recording: the take is underway from the user's point of view).
    fn map_state(state: RecorderState) -> CaptureState {
        match state {
            RecorderState::Idle | RecorderState::Stopped => CaptureState::Idle,
            RecorderState::Starting | RecorderState::Recording | RecorderState::Paused => {
                CaptureState::Recording
            }
            RecorderState::Interrupted(reason) => CaptureState::Interrupted(reason),
            RecorderState::Failed(reason) => CaptureState::Failed(CaptureError::Failed(reason)),
            // Future recorder phases read as idle until U15 reviews this mapping.
            _ => CaptureState::Idle,
        }
    }
}

impl Backend for RecorderBackend {
    fn devices(&self) -> Vec<InputDevice> {
        list_devices()
    }

    fn permission(&self) -> MicPermission {
        Recorder::permission()
    }

    fn request_permission(&self, callback: PermissionCallback) {
        Recorder::request_permission(callback);
    }

    fn uses_runtime_clock(&self) -> bool {
        rune::is_headless()
    }

    fn start(&mut self, config: &CaptureConfig) -> Result<(), CaptureError> {
        // A new attempt supersedes anything in flight; never leave a stale recorder behind.
        if self.recorder.is_some() {
            self.cancel();
        }

        // 1. Permission first: macOS's AudioQueue performs no TCC check, so opening without this
        //    gate records silence with no error.
        match Recorder::permission() {
            MicPermission::Denied => {
                return Err(self.fail(CaptureError::Denied));
            }
            MicPermission::Restricted => {
                return Err(self.fail(CaptureError::Restricted));
            }
            MicPermission::Granted | MicPermission::Undetermined => {}
        }

        // 2. Channel modes this backend cannot honour fail before any file exists.
        let Some(channels) = config.channels.recorder_channels() else {
            return Err(self.fail(CaptureError::Unsupported(config.channels)));
        };

        // 3. Store paths: `.part/` is readied (stale recording removed) and the final take path
        //    validated now, so a bad name never starts a take.
        let store = self.store()?;
        let target = self.target_for(&store, config)?;
        let part = store
            .prepare_part(config.song)
            .map_err(|error| CaptureError::Store(error.to_string()))?;
        let part_dir = store.part_dir(config.song);
        // `Recorder` replaces a non-`.m4a` extension, so clear whatever a crash left beside the
        // fixed part name before starting.
        remove_files_in(&part_dir);

        // 4. Build and start. `format(Aac)` is explicit because the `.part` name does not carry
        //    the format; a fake microphone overrides it with WAV internally.
        let rate = Self::rate_for(config);
        let mut recorder = Recorder::to_file(part.clone())
            .format(RecordFormat::Aac)
            .sample_rate(rate)
            .channels(channels);
        if let Some(device) = config
            .device
            .as_deref()
            .map(str::trim)
            .filter(|device| !device.is_empty())
        {
            recorder = recorder.device_id(device);
        }

        self.sample_rate = rate;
        self.target = Some(target);
        self.part_dir = Some(part_dir);
        self.state = CaptureState::Idle;
        self.peaks.reset();
        recorder.start();
        self.recorder = Some(recorder);

        let Some(recorder) = &self.recorder else {
            return Ok(());
        };
        // Permission can be answered and the device opened inside `start`; a refusal is final.
        match recorder.state() {
            RecorderState::Failed(message) => Err(self.fail(CaptureError::Failed(message))),
            RecorderState::Interrupted(reason) => Err(self.fail(CaptureError::Interrupted(reason))),
            _ => Ok(()),
        }
    }

    fn stop(&mut self) -> Result<CapturedFile, CaptureError> {
        let Some(recorder) = self.recorder.clone() else {
            return Err(CaptureError::NotRecording);
        };

        // An interruption keeps what was captured on disk, but the product discards the partial
        // and leaves the prior takes alone.
        if let RecorderState::Interrupted(reason) = recorder.state() {
            return Err(self.fail(CaptureError::Interrupted(reason)));
        }

        self.state = CaptureState::Finishing;
        let recording = match recorder.stop() {
            Ok(recording) => recording,
            Err(message) => {
                return Err(self.fail(CaptureError::Failed(message)));
            }
        };

        let Some(target) = self.target.clone() else {
            return Err(self.fail(CaptureError::Io("the take had no destination".to_string())));
        };

        // 5. Rename before measuring: `Recorder` may have written `.wav` (fake/headless) or
        //    `.m4a`, and the finished file must never be exposed at a `.part` path.
        if recording.path != target {
            if let Some(parent) = target.parent()
                && let Err(error) = std::fs::create_dir_all(parent)
            {
                let message = format!("{}: {error}", parent.display());
                return Err(self.fail(CaptureError::Io(message)));
            }
            if let Err(error) = std::fs::rename(&recording.path, &target) {
                let message = format!("{}: {error}", target.display());
                return Err(self.fail(CaptureError::Io(message)));
            }
        }

        // 6. Duration and peaks come from the finished file. A wall clock would include encode
        //    time and drift after a pause, so it is never read here.
        let measured = match PeaksFile::from_file(&target) {
            Ok(measured) => measured,
            Err(error) => {
                let _ = std::fs::remove_file(&target);
                let message = error.to_string();
                return Err(self.fail(CaptureError::Io(message)));
            }
        };
        // The sidecar is a derived cache: a write failure must not throw away good audio.
        let _ = measured.write_sidecar(&target);

        let duration = measured.duration;
        let peaks = measured.bars(160);
        self.state = CaptureState::Idle;
        self.recorder = Some(recorder);
        self.target = None;
        Ok(CapturedFile {
            part: target,
            duration,
            peaks,
        })
    }

    fn cancel(&mut self) {
        if let Some(recorder) = self.recorder.take() {
            recorder.cancel();
        }
        self.discard_part();
        self.state = CaptureState::Idle;
        self.peaks.reset();
    }

    fn state(&self) -> CaptureState {
        // A finalise or a terminal failure outranks what the recorder last reported.
        if matches!(
            self.state,
            CaptureState::Finishing | CaptureState::Failed(_) | CaptureState::Interrupted(_)
        ) {
            return self.state.clone();
        }
        match &self.recorder {
            Some(recorder) => Self::map_state(recorder.state()),
            None => CaptureState::Idle,
        }
    }

    fn elapsed(&self) -> f64 {
        match &self.recorder {
            Some(recorder) => {
                self.observe();
                recorder.elapsed()
            }
            None => 0.0,
        }
    }

    fn level(&self) -> Live<f32> {
        match &self.recorder {
            Some(recorder) => {
                self.observe();
                recorder.live_level()
            }
            None => self.idle_level.clone(),
        }
    }

    fn peaks(&self) -> &Peaks {
        self.observe();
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
fn remove_files_in(dir: &Path) {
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

#[cfg(test)]
mod tests {
    use std::path::PathBuf;
    use std::time::Duration;

    use rune::{Env, FakeMicrophone, MicPermission, Runtime};
    use uuid::Uuid;

    use super::{Backend, CaptureConfig, CaptureError, CaptureState, ChannelMode, RecorderBackend};
    use crate::store::Store;
    use crate::testsupport::TempRoot;

    /// A headless runtime, used only to advance the fake microphone's virtual clock (the same
    /// clock a real app frame advances).
    struct Clock(Runtime<()>);

    impl Clock {
        fn new() -> Self {
            let mut runtime = Runtime::new(
                (),
                |_: &(), _| rune::el(),
                (200.0, 120.0),
                Env::new(true, 1.0),
            );
            runtime.frame(0.0);
            Self(runtime)
        }

        fn advance(&mut self, seconds: f64) {
            let steps = ((seconds / 0.05).ceil() as usize).max(1);
            for _ in 0..steps {
                self.0.frame(seconds / steps as f64);
            }
        }
    }

    fn take_path(root: &TempRoot, song: Uuid) -> PathBuf {
        root.path()
            .join(song.to_string().to_uppercase())
            .join("Takes")
    }

    fn backend(root: &TempRoot) -> RecorderBackend {
        RecorderBackend::new(Store::with_root(root.path()))
    }

    #[test]
    fn fake_mic_produces_a_file_and_peaks() {
        let root = TempRoot::new("u04-fake");
        FakeMicrophone::sine(440.0, 0.5).install();
        let song = Uuid::new_v4();
        let mut capture = backend(&root);
        let config = CaptureConfig::new(song, "Takes/Take 1.m4a");

        assert!(capture.start(&config).is_ok());
        assert_eq!(capture.state(), CaptureState::Recording);

        let mut clock = Clock::new();
        clock.advance(0.5);
        // Poll like the console does: the level-derived live trace advances from reads.
        let _ = capture.level();
        assert!(!capture.peaks().snapshot().is_empty(), "live peaks grow");

        let captured = match capture.stop() {
            Ok(captured) => captured,
            Err(error) => panic!("stop failed: {error}"),
        };
        assert!(captured.part.is_file(), "the take exists at its final path");
        assert_eq!(captured.part, take_path(&root, song).join("Take 1.m4a"));
        assert!(
            (captured.duration - 0.5).abs() < 0.03,
            "duration {} should be the virtual 0.5 s",
            captured.duration
        );
        assert!(!captured.peaks.is_empty());
        assert!(
            captured
                .peaks
                .iter()
                .all(|value| (0.0..=1.0).contains(value)),
            "bars are normalised"
        );
        assert_eq!(capture.state(), CaptureState::Idle);

        let sidecar = super::PeaksFile::sidecar_path(&captured.part);
        assert!(
            sidecar.is_file(),
            "the peaks cache is written beside the take"
        );
        let measured = super::PeaksFile::read_sidecar(&captured.part);
        let Some(measured) = measured else {
            panic!("the sidecar should still describe the take");
        };
        assert_eq!(
            measured.bucket_frames as usize,
            super::super::waveform::FINISHED_CHUNK_FRAMES
        );
        assert!(!measured.bars(28).is_empty());
        assert_eq!(measured.bars(160).len(), measured.peaks.len());
    }

    #[test]
    fn denied_permission_never_starts() {
        let root = TempRoot::new("u04-denied");
        FakeMicrophone::silence()
            .permission(MicPermission::Denied)
            .install();
        let song = Uuid::new_v4();
        let mut capture = backend(&root);
        let config = CaptureConfig::new(song, "Takes/Take 1.m4a");

        let error = capture.start(&config);
        assert_eq!(error, Err(CaptureError::Denied));
        assert!(matches!(capture.state(), CaptureState::Failed(_)));
        assert!(
            !take_path(&root, song).join("Take 1.m4a").exists(),
            "no take file is created"
        );
        assert_eq!(capture.elapsed(), 0.0);
    }

    #[test]
    fn unplug_mid_take_interrupts_and_discards() {
        let root = TempRoot::new("u04-unplug");
        FakeMicrophone::sine(440.0, 0.5).unplug_after(0.2).install();
        let song = Uuid::new_v4();

        // A take from earlier must survive the interrupted one.
        let takes = take_path(&root, song);
        if let Err(error) = std::fs::create_dir_all(&takes) {
            panic!("create takes dir: {error}");
        }
        let prior = takes.join("Take 1.m4a");
        if let Err(error) = std::fs::write(&prior, b"prior audio") {
            panic!("write prior take: {error}");
        }

        let mut capture = backend(&root);
        let config = CaptureConfig::new(song, "Takes/Take 2.m4a");
        assert!(capture.start(&config).is_ok());

        let mut clock = Clock::new();
        clock.advance(0.6);
        assert!(
            matches!(capture.state(), CaptureState::Interrupted(_)),
            "the unplug is reported, got {:?}",
            capture.state()
        );

        let result = capture.stop();
        assert!(matches!(result, Err(CaptureError::Interrupted(_))));
        assert!(prior.is_file(), "the prior take is untouched");
        assert_eq!(
            std::fs::read(&prior).unwrap_or_default(),
            b"prior audio".to_vec()
        );
        assert!(
            !takes.join("Take 2.m4a").exists(),
            "the interrupted take is discarded"
        );
        let part_dir = Store::with_root(root.path()).part_dir(song);
        let leftovers = std::fs::read_dir(&part_dir)
            .map(|entries| entries.flatten().count())
            .unwrap_or(0);
        assert_eq!(leftovers, 0, "the in-flight folder is empty");
    }

    #[test]
    fn duration_comes_from_the_file_not_the_clock() {
        let root = TempRoot::new("u04-duration");
        FakeMicrophone::sine(440.0, 0.5).install();
        let song = Uuid::new_v4();
        let mut capture = backend(&root);
        let config = CaptureConfig::new(song, "Takes/Take 1.m4a");

        assert!(capture.start(&config).is_ok());
        let mut clock = Clock::new();
        clock.advance(0.4);
        // Simulate a slow encode/finalise phase: wall time passes, audio time does not.
        std::thread::sleep(Duration::from_millis(200));
        let captured = match capture.stop() {
            Ok(captured) => captured,
            Err(error) => panic!("stop failed: {error}"),
        };
        assert!(
            (captured.duration - 0.4).abs() < 0.02,
            "duration {} must be the file's 0.4 s, not the wall clock",
            captured.duration
        );
    }

    #[test]
    fn left_and_right_are_unsupported_on_this_backend() {
        let root = TempRoot::new("u04-modes");
        FakeMicrophone::silence().install();
        let song = Uuid::new_v4();
        let mut capture = backend(&root);
        for mode in [ChannelMode::Left, ChannelMode::Right] {
            let mut config = CaptureConfig::new(song, format!("Takes/{mode}.m4a"));
            config.channels = mode;
            assert_eq!(
                capture.start(&config),
                Err(CaptureError::Unsupported(mode)),
                "{mode} must be refused honestly"
            );
        }
        assert_eq!(ChannelMode::Stereo.recorder_channels(), Some(2));
        assert_eq!(ChannelMode::Mix.recorder_channels(), Some(1));
    }

    #[test]
    fn the_recorder_backend_declares_stereo_and_mix_only() {
        // The capability the pickers read (#50): the Recorder backend honours Stereo/Mix
        // and must say so before a take is attempted, not after.
        let capture = super::Capture::default();
        assert!(capture.supports_channel_mode(ChannelMode::Stereo));
        assert!(capture.supports_channel_mode(ChannelMode::Mix));
        assert!(!capture.supports_channel_mode(ChannelMode::Left));
        assert!(!capture.supports_channel_mode(ChannelMode::Right));
        assert_eq!(
            capture.supported_channel_modes(),
            vec![ChannelMode::Stereo, ChannelMode::Mix]
        );
        assert_eq!(
            capture.unsupported_channel_modes(),
            vec![ChannelMode::Left, ChannelMode::Right]
        );
        assert_eq!(
            ChannelMode::ALL.map(|mode| mode.label()),
            ["Stereo", "Mix to mono", "Left", "Right"]
        );
    }
}
