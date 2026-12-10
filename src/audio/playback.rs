//! Trim-aware playback of one take at a time.
//!
//! A zero trim end means end of file. Playback applies the trim as decoded frame bounds.
//! Progress updates live values, while transport state changes request a new view frame.
//! Record start, system sleep and output-device changes pause playback.

use std::fmt;
use std::ops::Range;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use rune::{
    AudioClip, AudioClipPlayer, AudioEvent, AudioLoopBounds, AudioOutputState, Live, LiveRev, Waker,
};

/// How often `poll` may publish a new progress value while a take plays.
pub const PROGRESS_CADENCE: Duration = Duration::from_millis(250);

/// Smallest progress change worth waking the paint pass for.
const PROGRESS_EPSILON: f32 = 0.001;

/// Audition lifecycle exposed to the console.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub enum PlaybackState {
    /// No take loaded, or the last one stopped cleanly.
    #[default]
    Idle,
    /// Audio is being written to the output.
    Playing,
    /// A take is loaded at its current position but not advancing.
    Paused,
    /// Loading or the output device failed; the payload is user-facing text.
    Failed(String),
}

/// Why [`Playback::audition`] could not start.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum PlaybackError {
    /// The take's file is gone. No player was opened.
    Missing(PathBuf),
    /// The file exists but could not be decoded into a clip.
    Decode(String),
    /// The output device could not be opened.
    Open(String),
    /// The trim window could not be expressed as a frame range.
    Bounds(String),
}

impl fmt::Display for PlaybackError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Missing(path) => write!(f, "audio file is missing: {}", path.display()),
            Self::Decode(msg) => write!(f, "couldn't decode take: {msg}"),
            Self::Open(msg) => write!(f, "couldn't open audio output: {msg}"),
            Self::Bounds(msg) => write!(f, "invalid trim range: {msg}"),
        }
    }
}

impl std::error::Error for PlaybackError {}

/// One open player plus the generation that owns its callbacks.
struct Slot {
    generation: u64,
    player: AudioClipPlayer,
}

/// Decoded and opened off-thread, paused until the request is accepted by the console.
pub struct PreparedAudition {
    player: AudioClipPlayer,
    range: Range<u64>,
    duration: f64,
}

/// The console's only player: one take, trimmed, with stale-callback fencing.
pub struct Playback {
    slot: Option<Slot>,
    /// Bumped on every `audition`; events tagged with an older value are ignored.
    generation: u64,
    loading: bool,
    state: PlaybackState,
    progress: Live<f32>,
    progress_revision: LiveRev,
    /// Last value handed to `progress`, kept to suppress duplicate publications.
    published: f32,
    /// Audible part of the take in decoded PCM frames.
    range: Range<u64>,
    /// Audible length in seconds (`range` ÷ clip rate).
    duration: f64,
    /// Requested trim in seconds, kept verbatim (`end == 0.0` means EOF).
    trim: (f64, f64),
    /// Open the silent clock-paced sink instead of hardware; headless runs and tests.
    silent: bool,
    waker: Option<Waker>,
    /// When `progress` was last published, to cap the producer at [`PROGRESS_CADENCE`].
    last_publish: Option<Instant>,
}

impl Default for Playback {
    fn default() -> Self {
        Self::new()
    }
}

impl Playback {
    /// A playback handle using the real output device, or the silent sink when the process is
    /// running headless (`rune::is_headless`).
    pub fn new() -> Self {
        Self {
            slot: None,
            generation: 0,
            loading: false,
            state: PlaybackState::Idle,
            progress: Live::new(0.0),
            progress_revision: LiveRev::new(),
            published: 0.0,
            range: 0..0,
            duration: 0.0,
            trim: (0.0, 0.0),
            silent: rune::is_headless(),
            waker: None,
            last_publish: None,
        }
    }

    /// A playback handle that never opens hardware; used by unit tests.
    #[cfg(test)]
    fn silent() -> Self {
        Self {
            silent: true,
            ..Self::new()
        }
    }

    /// Whether `path` cannot back a take. The console badges the row instead of auditioning it.
    pub fn missing(path: &Path) -> bool {
        !path.is_file()
    }

    /// Load `path`, crop it to `trim` (seconds; `end == 0.0` means EOF) and start playing.
    ///
    /// A missing file fails before any player is opened. A successful call replaces whatever was
    /// playing and invalidates every earlier callback generation.
    #[cfg(test)]
    pub fn audition(&mut self, path: &Path, trim: (f64, f64)) -> Result<(), PlaybackError> {
        let (request, silent, old_player) = self.begin_audition(trim);
        drop(old_player);
        self.finish_audition(request, Self::prepare(path, trim, silent))
    }

    /// Reset the transport first; the retired player can be dropped on the decode task.
    pub fn begin_audition(&mut self, trim: (f64, f64)) -> (u64, bool, Option<AudioClipPlayer>) {
        self.generation = self.generation.wrapping_add(1);
        self.loading = true;
        let old_player = self.slot.take().map(|slot| {
            slot.player.stop();
            slot.player
        });
        self.state = PlaybackState::Idle;
        self.trim = trim;
        self.range = 0..0;
        self.duration = 0.0;
        self.last_publish = None;
        self.set_progress(0.0);
        (self.generation, self.silent, old_player)
    }

    pub fn prepare(
        path: &Path,
        trim: (f64, f64),
        silent: bool,
    ) -> Result<PreparedAudition, PlaybackError> {
        if Self::missing(path) {
            return Err(PlaybackError::Missing(path.to_path_buf()));
        }

        let clip =
            AudioClip::from_file(path).map_err(|error| PlaybackError::Decode(error.to_string()))?;

        let rate = clip.sample_rate().max(1);
        let total = clip.total_frames();
        if total == 0 {
            return Err(PlaybackError::Decode("clip decoded to zero frames".into()));
        }
        let start = seconds_to_frames(trim.0, rate).min(total - 1);
        let requested_end = if trim.1 > 0.0 {
            seconds_to_frames(trim.1, rate)
        } else {
            total
        };
        // An inverted or sub-frame window still has to address at least one frame.
        let end = requested_end.clamp(start + 1, total);

        let player = Self::open(clip, silent)?;
        let bounds = AudioLoopBounds::new().with_playable_range(start..end);
        player
            .set_bounds(bounds)
            .map_err(|error| PlaybackError::Bounds(error.to_string()))?;
        player.seek_frame(start);
        Ok(PreparedAudition {
            player,
            range: start..end,
            duration: (end - start) as f64 / f64::from(rate),
        })
    }

    pub fn is_loading(&self, request: u64) -> bool {
        self.loading && self.generation == request
    }

    pub fn finish_audition(
        &mut self,
        request: u64,
        prepared: Result<PreparedAudition, PlaybackError>,
    ) -> Result<(), PlaybackError> {
        debug_assert!(self.is_loading(request));
        self.loading = false;
        let PreparedAudition {
            player,
            range,
            duration,
        } = prepared.map_err(|error| self.fail_with(error))?;
        if let Some(waker) = &self.waker {
            player.set_waker(waker.clone());
        }
        player.play();

        self.range = range;
        self.duration = duration;
        self.slot = Some(Slot {
            generation: self.generation,
            player,
        });
        self.state = PlaybackState::Playing;
        Ok(())
    }

    /// Pause at the current position. Hook this to record start and system sleep.
    pub fn pause(&mut self) {
        self.loading = false;
        if let Some(slot) = &self.slot {
            slot.player.pause();
        }
        if matches!(self.state, PlaybackState::Playing) {
            self.state = PlaybackState::Paused;
        }
    }

    /// Space-bar transport: pause while playing, resume while paused (or replay an ended take
    /// from its trim start). A failed or empty take is left alone.
    pub fn toggle(&mut self) {
        match self.state {
            PlaybackState::Playing => self.pause(),
            PlaybackState::Paused | PlaybackState::Idle => {
                let Some(slot) = &self.slot else { return };
                // `play()` after `Ended` restarts at `playable_start`; after `pause` it resumes.
                slot.player.play();
                self.state = PlaybackState::Playing;
                self.last_publish = None;
            }
            PlaybackState::Failed(_) => {}
        }
    }

    /// Stop, rewind to the trim start and zero progress. The decoded clip stays loaded so Space
    /// can replay it without another decode.
    pub fn stop(&mut self) {
        self.loading = false;
        if let Some(slot) = &self.slot {
            slot.player.stop();
        }
        self.state = PlaybackState::Idle;
        self.last_publish = None;
        self.set_progress(0.0);
    }

    /// Forget the loaded take entirely: stop and drop the player, and clear the trim, duration
    /// and progress. Unlike [`stop`](Self::stop), nothing stays loaded for replay — this is the
    /// transport reset for when the loaded take's song leaves the screen, so its progress cannot
    /// outlive the song it belongs to and paint onto the next one.
    pub fn unload(&mut self) {
        // Bump the generation so any callback from the dropped player is stale on arrival.
        self.generation = self.generation.wrapping_add(1);
        self.loading = false;
        if let Some(slot) = self.slot.take() {
            slot.player.stop();
        }
        self.state = PlaybackState::Idle;
        self.range = 0..0;
        self.duration = 0.0;
        self.trim = (0.0, 0.0);
        self.last_publish = None;
        self.set_progress(0.0);
    }

    /// A take is loaded and mid-audition (playing or paused).
    pub fn is_active(&self) -> bool {
        matches!(self.state, PlaybackState::Playing | PlaybackState::Paused)
    }

    /// Live playhead 0..1 within the trimmed window. Bind it with `live_w_frac`; it never
    /// requires a view commit.
    pub fn progress(&self) -> Live<f32> {
        self.progress.clone()
    }

    /// Invalidate canvases that draw the same playhead inside their waveform.
    pub(crate) fn progress_revision(&self) -> &LiveRev {
        &self.progress_revision
    }

    /// Seconds heard inside the trimmed window (0..[`Self::duration`]).
    pub fn elapsed(&self) -> f64 {
        let Some(slot) = &self.slot else { return 0.0 };
        let rate = f64::from(slot.player.sample_rate());
        if rate <= 0.0 {
            return 0.0;
        }
        let frames = slot
            .player
            .frame_position()
            .saturating_sub(self.range.start);
        (frames as f64 / rate).clamp(0.0, self.duration)
    }

    /// Audible length of the loaded take in seconds.
    pub fn duration(&self) -> f64 {
        self.duration
    }

    /// Seek to `fraction` (0..1) of the **trim window**, not of the whole file.
    ///
    /// The player keeps its transport state: a paused take stays paused at the new position and
    /// a playing one keeps playing. Progress is published immediately (no wait for the next
    /// [`PROGRESS_CADENCE`] tick) so the scrubber follows the pointer. A missing or empty take is
    /// left alone.
    pub fn seek_fraction(&mut self, fraction: f32) {
        if !fraction.is_finite() {
            return;
        }
        let Some(slot) = self.slot.as_ref() else {
            return;
        };
        let span = self.range.end.saturating_sub(self.range.start);
        if span == 0 {
            return;
        }
        let fraction = fraction.clamp(0.0, 1.0);
        let offset = (f64::from(fraction) * span as f64).round() as u64;
        let frame = (self.range.start + offset).min(self.range.end.saturating_sub(1));
        slot.player.seek_frame(frame);
        self.last_publish = None;
        self.published = fraction;
        if self.progress.set(fraction) {
            self.progress_revision.bump();
        }
    }

    /// Seek to `seconds` **inside the trim window** (0..[`Self::duration`]), clamped to it.
    ///
    /// The slider's ←/→ steps and assistive technology's `SetValue` call this with an absolute
    /// timecode; the mapping is still the trim window the take was auditioned with.
    pub fn seek_seconds(&mut self, seconds: f64) {
        if !seconds.is_finite() || self.duration <= 0.0 {
            return;
        }
        let fraction = (seconds.max(0.0) / self.duration).clamp(0.0, 1.0);
        self.seek_fraction(fraction as f32);
    }

    /// Current lifecycle state.
    pub fn state(&self) -> PlaybackState {
        self.state.clone()
    }

    /// Install the wake sink used by new players (device changes and `Ended` fire outside `poll`).
    pub fn set_waker(&mut self, waker: Waker) {
        if let Some(slot) = &self.slot {
            slot.player.set_waker(waker.clone());
        }
        self.waker = Some(waker);
    }

    /// Drain player events and publish progress. Returns `true` only when the console must
    /// rebuild for a visible change; `false` while a take is merely playing.
    pub fn poll(&mut self) -> bool {
        let Some(slot) = &self.slot else { return false };
        let generation = slot.generation;
        let events = slot.player.take_events();
        let output_state = slot.player.state();
        let mut commit = false;
        for event in events {
            commit |= self.dispatch_event(generation, event);
        }
        // Reconcile the terminal state even if the event was already drained elsewhere.
        if self.state == PlaybackState::Playing {
            match output_state {
                AudioOutputState::Ended => commit |= self.finish(generation),
                AudioOutputState::DeviceLost(message) => {
                    commit |= self.fail(generation, message);
                }
                _ => {}
            }
        }
        if self.state == PlaybackState::Playing {
            self.publish_progress(Instant::now());
        }
        commit
    }

    /// Apply one player event, ignoring events owned by a superseded generation.
    fn dispatch_event(&mut self, generation: u64, event: AudioEvent) -> bool {
        if generation != self.generation {
            return false;
        }
        match event {
            AudioEvent::Ended => self.finish(generation),
            AudioEvent::DeviceChanged { .. } => {
                // The stream rebound to the new default output; the user asked to stop instead
                // of continuing on an unexpected device.
                let was_playing = self.state == PlaybackState::Playing;
                if was_playing {
                    self.pause();
                }
                was_playing
            }
            AudioEvent::DeviceLost(message) => self.fail(generation, message),
            // `Underrun` recovers on its own; future variants are not ours to act on.
            _ => false,
        }
    }

    /// Terminal `Ended`: idle at the end of the trim, progress pinned to 1.
    fn finish(&mut self, generation: u64) -> bool {
        if generation != self.generation || self.state != PlaybackState::Playing {
            return false;
        }
        self.state = PlaybackState::Idle;
        self.last_publish = None;
        self.set_progress(1.0);
        true
    }

    /// Terminal failure: drop the unusable player and surface the message.
    fn fail(&mut self, generation: u64, message: String) -> bool {
        if generation != self.generation {
            return false;
        }
        if let Some(slot) = self.slot.take() {
            slot.player.stop();
        }
        self.state = PlaybackState::Failed(message);
        self.last_publish = None;
        true
    }

    fn fail_with(&mut self, error: PlaybackError) -> PlaybackError {
        self.state = PlaybackState::Failed(error.to_string());
        error
    }

    /// Open a player for `clip`; hardware unless headless or under test.
    fn open(clip: AudioClip, silent: bool) -> Result<AudioClipPlayer, PlaybackError> {
        let opened = if silent {
            AudioClipPlayer::open_silent(clip)
        } else {
            // Issue #27: Rune's macOS sink is silent at its default 10 ms pull latency (160-frame
            // AudioQueue buffers). 20 ms selects 320-frame buffers, which are audible. Remove
            // once rune-media floors the buffer size in `audio/macos.rs`.
            let spec = rune::AudioOutputSpec::new(
                rune::SampleFormat::F32,
                clip.sample_rate(),
                clip.channels(),
            )
            .target_latency(Duration::from_millis(20));
            AudioClipPlayer::open_with_spec(clip, spec)
        };
        opened.map_err(|err| PlaybackError::Open(err.to_string()))
    }

    /// Publish the playhead, at most once per [`PROGRESS_CADENCE`].
    fn publish_progress(&mut self, now: Instant) {
        if let Some(last) = self.last_publish
            && now.duration_since(last) < PROGRESS_CADENCE
        {
            return;
        }
        self.last_publish = Some(now);
        let Some(slot) = &self.slot else { return };
        let rate = f64::from(slot.player.sample_rate());
        if rate <= 0.0 || self.duration <= 0.0 {
            return;
        }
        let frames = slot
            .player
            .frame_position()
            .saturating_sub(self.range.start);
        let seconds = frames as f64 / rate;
        self.set_progress((seconds / self.duration) as f32);
    }

    /// Latest-wins `Live` publication; equal values do not wake the paint pass.
    fn set_progress(&mut self, value: f32) {
        let value = value.clamp(0.0, 1.0);
        let changed = (value - self.published).abs() >= PROGRESS_EPSILON;
        self.published = value;
        if changed && self.progress.set(value) {
            self.progress_revision.bump();
        }
    }

    /// The trim the loaded take was auditioned with, in seconds.
    pub fn trim(&self) -> (f64, f64) {
        self.trim
    }

    /// The player, for frame-level assertions in unit tests.
    #[cfg(test)]
    fn clip_player(&self) -> Option<&AudioClipPlayer> {
        self.slot.as_ref().map(|slot| &slot.player)
    }
}

/// Seconds → decoded frames, rounding to the nearest frame.
fn seconds_to_frames(seconds: f64, rate: u32) -> u64 {
    if !seconds.is_finite() || seconds <= 0.0 {
        return 0;
    }
    (seconds * f64::from(rate)).round() as u64
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testsupport::TempRoot;
    use std::error::Error;
    use std::fs;

    const RATE: u32 = 8_000;

    /// Write a mono 16-bit WAV fixture; `AudioClip` decodes WAV without a codec feature.
    fn write_wav(path: &Path, seconds: f64) -> std::io::Result<()> {
        let frames = (seconds * f64::from(RATE)).round() as u32;
        let data_len = frames * 2;
        let mut bytes = Vec::with_capacity(44 + data_len as usize);
        bytes.extend_from_slice(b"RIFF");
        bytes.extend_from_slice(&(36 + data_len).to_le_bytes());
        bytes.extend_from_slice(b"WAVEfmt ");
        bytes.extend_from_slice(&16u32.to_le_bytes());
        bytes.extend_from_slice(&1u16.to_le_bytes()); // PCM
        bytes.extend_from_slice(&1u16.to_le_bytes()); // mono
        bytes.extend_from_slice(&RATE.to_le_bytes());
        bytes.extend_from_slice(&(RATE * 2).to_le_bytes());
        bytes.extend_from_slice(&2u16.to_le_bytes());
        bytes.extend_from_slice(&16u16.to_le_bytes());
        bytes.extend_from_slice(b"data");
        bytes.extend_from_slice(&data_len.to_le_bytes());
        for frame in 0..frames {
            let sample = ((frame as f32 * 0.05).sin() * 0.2 * f32::from(i16::MAX)) as i16;
            bytes.extend_from_slice(&sample.to_le_bytes());
        }
        fs::write(path, bytes)
    }

    fn fixture(tag: &str, seconds: f64) -> Result<(TempRoot, PathBuf), Box<dyn Error>> {
        let root = TempRoot::new(tag);
        let path = root.path().join("Take_1.wav");
        write_wav(&path, seconds)?;
        Ok((root, path))
    }

    #[test]
    fn trim_bounds_play_only_the_trimmed_range() -> Result<(), Box<dyn Error>> {
        let (_root, path) = fixture("playback-trim", 1.0)?;
        let mut playback = Playback::silent();
        playback.audition(&path, (0.25, 0.5))?;

        let player = playback.clip_player().ok_or("player should be open")?;
        assert_eq!(player.playable_range(), Some(2_000..4_000));
        assert_eq!(player.effective_playable_range(), 2_000..4_000);
        assert_eq!(player.total_frames(), 8_000);
        assert!((playback.duration() - 0.25).abs() < 1e-9);
        // `silent()` still opens the real output, so the audio thread can have advanced a buffer
        // between `audition` and this read. The assertion is that playback starts at the trim
        // start, not that no frame has played yet.
        assert!(
            playback.elapsed() < 0.1,
            "playback starts at the trim start: {}",
            playback.elapsed()
        );
        assert_eq!(playback.state(), PlaybackState::Playing);
        Ok(())
    }

    #[test]
    fn trim_end_zero_means_eof() -> Result<(), Box<dyn Error>> {
        let (_root, path) = fixture("playback-eof", 0.5)?;
        let mut playback = Playback::silent();
        playback.audition(&path, (0.1, 0.0))?;

        let player = playback.clip_player().ok_or("player should be open")?;
        assert_eq!(player.playable_range(), Some(800..4_000));
        assert_eq!(player.effective_playable_range().end, player.total_frames());
        assert!((playback.duration() - 0.4).abs() < 1e-9);
        Ok(())
    }

    #[test]
    fn progress_is_live_only() -> Result<(), Box<dyn Error>> {
        // Long enough that the 250 ms publication cadence lands well before the end.
        let (_root, path) = fixture("playback-progress", 10.0)?;
        let mut playback = Playback::silent();
        playback.audition(&path, (0.0, 0.0))?;
        let progress = playback.progress();
        assert_eq!(progress.get(), 0.0);

        assert!(
            !playback.poll(),
            "poll must not commit while a take is playing"
        );
        std::thread::sleep(Duration::from_millis(300));
        assert!(!playback.poll(), "progress ticks are live-only");

        let value = progress.get();
        assert!(
            value > 0.0,
            "progress should advance while playing, got {value}"
        );
        assert!(
            value < 1.0,
            "a 10 s take cannot finish within 300 ms, got {value}"
        );
        assert!(playback.elapsed() > 0.0);
        assert_eq!(playback.state(), PlaybackState::Playing);

        playback.stop();
        assert_eq!(progress.get(), 0.0);
        assert_eq!(playback.state(), PlaybackState::Idle);
        assert!(!playback.is_active());
        assert!(!playback.poll(), "an idle player needs no wake");
        Ok(())
    }

    #[test]
    fn unload_forgets_the_loaded_take() -> Result<(), Box<dyn Error>> {
        let (_root, path) = fixture("playback-unload", 2.0)?;
        let mut playback = Playback::silent();
        playback.audition(&path, (0.4, 1.2))?;
        playback.pause();
        playback.seek_fraction(0.5);
        assert_eq!(playback.state(), PlaybackState::Paused);
        assert_eq!(playback.progress().get(), 0.5);

        playback.unload();
        assert_eq!(playback.state(), PlaybackState::Idle);
        assert!(!playback.is_active());
        assert!(playback.clip_player().is_none(), "no player stays loaded");
        assert_eq!(playback.duration(), 0.0);
        assert_eq!(playback.elapsed(), 0.0);
        assert_eq!(playback.progress().get(), 0.0);
        assert_eq!(playback.trim(), (0.0, 0.0));

        // Nothing is loaded to replay, unlike after `stop`.
        playback.toggle();
        assert_eq!(playback.state(), PlaybackState::Idle);
        Ok(())
    }

    #[test]
    fn late_ended_callback_is_ignored() -> Result<(), Box<dyn Error>> {
        let (_root, path) = fixture("playback-generation", 0.5)?;
        let mut playback = Playback::silent();
        playback.audition(&path, (0.0, 0.0))?;
        let stale = playback.generation;
        playback.audition(&path, (0.1, 0.0))?;

        assert!(!playback.dispatch_event(stale, AudioEvent::Ended));
        assert_eq!(playback.state(), PlaybackState::Playing);
        assert!(playback.is_active());

        let current = playback.generation;
        assert!(playback.dispatch_event(current, AudioEvent::Ended));
        assert_eq!(playback.state(), PlaybackState::Idle);
        assert_eq!(playback.progress().get(), 1.0);
        Ok(())
    }

    #[test]
    fn missing_file_never_calls_the_player() -> Result<(), Box<dyn Error>> {
        let root = TempRoot::new("playback-missing");
        let path = root.path().join("gone.m4a");
        assert!(Playback::missing(&path));

        let mut playback = Playback::silent();
        let Err(error) = playback.audition(&path, (0.0, 0.0)) else {
            panic!("a missing take must not audition");
        };
        assert_eq!(error, PlaybackError::Missing(path.clone()));
        assert!(playback.clip_player().is_none(), "no player may be opened");
        assert!(!playback.is_active());
        assert!(
            matches!(playback.state(), PlaybackState::Failed(message) if message.contains("missing"))
        );
        Ok(())
    }

    #[test]
    fn seek_while_paused_stays_paused() -> Result<(), Box<dyn Error>> {
        let (_root, path) = fixture("playback-seek-paused", 2.0)?;
        let mut playback = Playback::silent();
        playback.audition(&path, (0.4, 1.2))?;
        playback.pause();
        assert_eq!(playback.state(), PlaybackState::Paused);

        playback.seek_fraction(0.5);
        assert_eq!(
            playback.state(),
            PlaybackState::Paused,
            "pause is preserved"
        );
        assert!(
            (playback.elapsed() - 0.4).abs() < 1e-6,
            "{:?}",
            playback.elapsed()
        );
        assert!((playback.progress().get() - 0.5).abs() < 1e-6);
        Ok(())
    }

    #[test]
    fn seek_while_playing_keeps_playing() -> Result<(), Box<dyn Error>> {
        let (_root, path) = fixture("playback-seek-playing", 2.0)?;
        let mut playback = Playback::silent();
        playback.audition(&path, (0.4, 1.2))?;

        playback.seek_fraction(0.5);
        assert_eq!(playback.state(), PlaybackState::Playing);
        assert!(
            (playback.elapsed() - 0.4).abs() < 1e-6,
            "{:?}",
            playback.elapsed()
        );
        assert!((playback.progress().get() - 0.5).abs() < 1e-6);
        Ok(())
    }

    #[test]
    fn seek_clamps_to_trim() -> Result<(), Box<dyn Error>> {
        let (_root, path) = fixture("playback-seek-clamp", 2.0)?;
        let mut playback = Playback::silent();
        playback.audition(&path, (0.4, 1.2))?;
        let duration = playback.duration();
        assert!((duration - 0.8).abs() < 1e-9);

        playback.seek_fraction(-1.0);
        assert!(playback.elapsed().abs() < 1e-6);
        assert_eq!(playback.progress().get(), 0.0);

        playback.seek_fraction(2.0);
        assert!((playback.elapsed() - duration).abs() < 1e-3);
        assert_eq!(playback.progress().get(), 1.0);

        playback.seek_seconds(-10.0);
        assert!(playback.elapsed().abs() < 1e-6);
        playback.seek_seconds(60.0);
        assert!((playback.elapsed() - duration).abs() < 1e-3);
        Ok(())
    }

    #[test]
    fn route_change_pauses_and_toggle_resumes() -> Result<(), Box<dyn Error>> {
        let (_root, path) = fixture("playback-route", 1.0)?;
        let mut playback = Playback::silent();
        playback.audition(&path, (0.0, 0.0))?;

        let generation = playback.generation;
        let changed = AudioEvent::DeviceChanged {
            sample_rate: 48_000,
            channels: 2,
        };
        assert!(playback.dispatch_event(generation, changed));
        assert_eq!(playback.state(), PlaybackState::Paused);
        assert!(playback.is_active());

        playback.toggle();
        assert_eq!(playback.state(), PlaybackState::Playing);
        playback.toggle();
        assert_eq!(playback.state(), PlaybackState::Paused);

        playback.stop();
        assert_eq!(playback.state(), PlaybackState::Idle);
        assert!((playback.duration() - 1.0).abs() < 1e-9);
        assert_eq!(playback.trim(), (0.0, 0.0));
        Ok(())
    }
}
