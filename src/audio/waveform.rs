//! Peak extraction: live buckets while recording, decimation from a finished file.
//!
//! Two producers share one representation — a `Vec<f32>` of absolute sample peaks, one value
//! per bucket — and one display rule, [`downsample`] (max per bar), copied from the shipped
//! Swift `WaveformPeaks`. That keeps the console trace and the take card identical in shape
//! for the same audio.
//!
//! * **Live** ([`Peaks`]): 2 048-frame buckets, capped at 12 000 peaks (≈9 min at 44.1 kHz),
//!   a display gain that starts at [`FLOOR`] and only rises, and a [`LiveRev`] bumped at most
//!   every 50 ms so a painted canvas redraws without committing a view per audio callback.
//! * **Finished** ([`PeaksFile`]): decoded in 8 192-frame chunks, max-per-bucket, cached in
//!   `Takes/<name>.peaks.json` keyed by the audio file's path, size and mtime. [`PeaksFile::bars`]
//!   normalises to the loudest bar with the 0.08 floor; silence reads as uniform floor bars.
//!
//! The recording-time sidecar stores raw (unnormalised) chunk peaks, so the same file serves
//! both the 28-bar take row and the 160-bar trim review.
//!
//! Only the `.peaks.json` cache is written from here. The audio file itself is finalised by
//! [`super::capture`] through paths the store owns.

use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::UNIX_EPOCH;

use rune::{AudioClip, AudioTrim, LiveRev};
use serde::{Deserialize, Serialize};

/// Frames per live peak bucket (~21 peaks a second at 44.1 kHz).
pub const BUCKET_FRAMES: usize = 2_048;
/// A ten-minute take is ~13k buckets; stop growing rather than exhaust memory.
pub const MAX_PEAKS: usize = 12_000;
/// Quiet passages still read as a line, and a silent take looks loaded rather than loading.
pub const FLOOR: f32 = 0.08;
/// Decode chunk for finished takes, as the Swift `TakeWaveform` used.
pub const FINISHED_CHUNK_FRAMES: usize = 8_192;
/// Sidecar schema. Bump when the meaning of a field changes, not when adding one.
pub const SIDECAR_VERSION: u32 = 1;

/// How often a live waveform may publish a new revision (20 Hz).
pub const PUBLISH_SECONDS: f64 = 0.05;

/// Max-bucket downsample to `bars` bars, byte-for-byte the shipped Swift rule.
///
/// Fewer values than bars come back unchanged (a short take draws fewer bars), and no bars
/// yields an empty trace. The console and the take card both call this; keep it pure.
pub fn downsample(values: &[f32], bars: usize) -> Vec<f32> {
    if values.is_empty() || bars == 0 {
        return Vec::new();
    }
    if values.len() <= bars {
        return values.to_vec();
    }
    let bucket = values.len() as f64 / bars as f64;
    (0..bars)
        .map(|index| {
            let start = (index as f64 * bucket) as usize;
            let end = (((index + 1) as f64 * bucket) as usize).min(values.len());
            let end = end.max(start + 1).min(values.len());
            values[start..end].iter().copied().fold(0.0, f32::max)
        })
        .collect()
}

/// The growth rules of the live trace, testable without a microphone.
struct Inner {
    peaks: Vec<f32>,
    /// Display gain: the loudest peak seen since reset, never below [`FLOOR`].
    scale: f32,
    /// Frames represented so far (audio time, not wall clock).
    frames: u64,
    /// Frames folded into the last bucket (0 means the next append opens a new one).
    in_bucket: usize,
    /// Sample rate the frame counter assumes.
    rate: u32,
    last_publish_frames: u64,
    published: bool,
}

impl Default for Inner {
    fn default() -> Self {
        Self {
            peaks: Vec::new(),
            scale: FLOOR,
            frames: 0,
            in_bucket: 0,
            rate: 0,
            last_publish_frames: 0,
            published: false,
        }
    }
}

impl Inner {
    fn reset(&mut self) {
        *self = Self::default();
    }

    fn raise_scale(&mut self, peak: f32) {
        if peak > self.scale {
            self.scale = peak.min(1.0);
        }
    }

    fn append_frame(&mut self, peak: f32) {
        if self.peaks.len() >= MAX_PEAKS && self.in_bucket == 0 {
            return;
        }
        if self.in_bucket == 0 {
            self.peaks.push(peak);
        } else if let Some(last) = self.peaks.last_mut()
            && peak > *last
        {
            *last = peak;
        }
        self.in_bucket += 1;
        if self.in_bucket >= BUCKET_FRAMES {
            self.in_bucket = 0;
        }
        self.raise_scale(peak);
    }

    /// One peak observation placed by audio time, for backends that expose a level but no PCM.
    fn observe(&mut self, peak: f32, elapsed: f64, rate: u32) {
        let rate = rate.max(1) as u64;
        let frames = (elapsed.max(0.0) * rate as f64) as u64;
        self.rate = rate as u32;
        self.frames = self.frames.max(frames);
        let target = (frames / BUCKET_FRAMES as u64) as usize;
        if target >= MAX_PEAKS {
            self.raise_scale(peak);
            return;
        }
        if self.peaks.len() <= target {
            // A poll can skip whole buckets; fill the gap with this observation so a level-derived
            // trace reads continuously instead of alternating with zero bars.
            self.peaks.resize(target + 1, peak);
            self.in_bucket = (frames % BUCKET_FRAMES as u64) as usize;
        }
        if let Some(slot) = self.peaks.get_mut(target)
            && peak > *slot
        {
            *slot = peak;
        }
        self.raise_scale(peak);
    }

    /// Normalised bar heights for the display gain.
    fn bars(&self, bars: usize) -> Vec<f32> {
        let values = downsample(&self.peaks, bars);
        let scale = self.scale.max(FLOOR);
        values
            .into_iter()
            .map(|value| (value.max(0.0) / scale).min(1.0))
            .collect()
    }
}

/// The growing peak history and its publication revision.
///
/// Fed by the capture **drain worker** or a poll; read by the canvas. Every method takes `&self`
/// (shared inner state), so a backend can own one and hand out `&Peaks`, and the console can
/// hold a clone of the same trace. Never call [`Self::push_samples`] from a real-time audio
/// callback: it locks and may grow a `Vec`. The native callback only copies into the SPSC ring;
/// the worker aggregates peaks off the real-time thread.
#[derive(Clone, Default)]
pub struct Peaks {
    inner: Arc<Mutex<Inner>>,
    revision: LiveRev,
}

impl Peaks {
    fn lock(&self) -> std::sync::MutexGuard<'_, Inner> {
        self.inner.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Forget the trace and its gain. Call once per take, before the first append.
    pub fn reset(&self) {
        self.lock().reset();
        self.revision.bump();
    }

    /// Append interleaved `f32` PCM (the native capture drain worker, and tests).
    ///
    /// Peaks are the loudest channel per frame, so planar and interleaved providers produce the
    /// same shape. Buckets fill in frame order; a bucket already written is only raised. This
    /// takes a lock and may grow storage: it is deliberately off the real-time callback.
    pub fn push_samples(&self, samples: &[f32], channels: u16, rate: u32) {
        let channels = usize::from(channels.max(1));
        let frames = samples.len() / channels;
        if frames == 0 {
            return;
        }
        let mut inner = self.lock();
        inner.rate = rate.max(1);
        for frame in 0..frames {
            let mut peak = 0.0_f32;
            for channel in 0..channels {
                if let Some(value) = samples.get(frame * channels + channel) {
                    let value = value.abs().min(1.0);
                    if value > peak {
                        peak = value;
                    }
                }
            }
            inner.append_frame(peak);
        }
        inner.frames = inner.frames.saturating_add(frames as u64);
        self.publish(&mut inner);
    }

    /// Record a smoothed peak amplitude at `elapsed` seconds of audio.
    ///
    /// For the `Recorder` backend, which exposes a meter but no PCM: the trace is level-derived
    /// and therefore an approximation, not a sample-accurate waveform. Authored backends should
    /// use [`Self::push_samples`] instead.
    pub fn observe_peak(&self, peak: f32, elapsed: f64, rate: u32) {
        let mut inner = self.lock();
        inner.observe(peak.clamp(0.0, 1.0), elapsed, rate);
        self.publish(&mut inner);
    }

    fn publish(&self, inner: &mut Inner) {
        let step = (u64::from(inner.rate.max(1)) / 20).max(1);
        let due =
            !inner.published || inner.frames.saturating_sub(inner.last_publish_frames) >= step;
        if due {
            inner.published = true;
            inner.last_publish_frames = inner.frames;
            self.revision.bump();
        }
    }

    /// Raw bucket peaks, oldest first. Cheap enough for a 20 Hz canvas, not every frame.
    pub fn snapshot(&self) -> Vec<f32> {
        self.lock().peaks.clone()
    }

    pub fn len(&self) -> usize {
        self.lock().peaks.len()
    }

    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }

    /// The rising display gain ([`FLOOR`] or louder).
    pub fn scale(&self) -> f32 {
        self.lock().scale
    }

    /// Normalised 0…1 bar heights, for a canvas that knows its capacity.
    pub fn bars(&self, bars: usize) -> Vec<f32> {
        self.lock().bars(bars)
    }

    /// One stored peak as a 0…1 bar height.
    pub fn normalized(&self, value: f32) -> f32 {
        (value.max(0.0) / self.lock().scale.max(FLOOR)).min(1.0)
    }

    /// Bind with `canvas_with_live`/`shape_with_live`; bumped at most 20 times a second.
    pub fn revision(&self) -> LiveRev {
        self.revision.clone()
    }
}

// --- finished takes --------------------------------------------------------

/// A finished take's peak cache: raw chunk peaks plus the file identity they came from.
///
/// Written beside the take as `<name>.peaks.json`; [`Self::read_sidecar`] returns it only while
/// the audio path's size and mtime still match, so a replaced or trimmed file is re-measured.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct PeaksFile {
    pub version: u32,
    pub bucket_frames: u32,
    pub sample_rate: u32,
    pub channels: u16,
    pub duration: f64,
    pub size: u64,
    pub mtime_ns: u64,
    /// Absolute sample peaks, one per [`FINISHED_CHUNK_FRAMES`] chunk.
    pub peaks: Vec<f32>,
}

impl PeaksFile {
    /// Measure a take by decoding it. The whole clip is in memory (`AudioClip`'s 256 MiB cap);
    /// chunked decoding is a documented follow-up for 30+ minute takes.
    pub fn from_file(audio: &Path) -> Result<Self, PeaksError> {
        let meta = std::fs::metadata(audio).map_err(|error| PeaksError::Io {
            path: audio.to_path_buf(),
            message: error.to_string(),
        })?;
        let bytes = std::fs::read(audio).map_err(|error| PeaksError::Io {
            path: audio.to_path_buf(),
            message: error.to_string(),
        })?;
        let hint = sniff_extension(&bytes);
        let clip = AudioClip::decode_with_hint(bytes, hint, AudioTrim::Auto).map_err(|error| {
            PeaksError::Decode {
                path: audio.to_path_buf(),
                message: error.to_string(),
            }
        })?;
        Ok(Self::from_clip(&clip, meta.len(), mtime_ns(&meta)))
    }

    fn from_clip(clip: &AudioClip, size: u64, mtime_ns: u64) -> Self {
        let channels = usize::from(clip.channels().max(1));
        let frames = clip.total_frames() as usize;
        let samples = clip.samples();
        let mut peaks = Vec::with_capacity(frames.div_ceil(FINISHED_CHUNK_FRAMES));
        for start in (0..frames).step_by(FINISHED_CHUNK_FRAMES) {
            let end = (start + FINISHED_CHUNK_FRAMES).min(frames);
            let mut peak = 0.0_f32;
            for frame in start..end {
                for channel in 0..channels {
                    if let Some(value) = samples.get(frame * channels + channel) {
                        let value = value.abs().min(1.0);
                        if value > peak {
                            peak = value;
                        }
                    }
                }
            }
            peaks.push(peak);
        }
        let rate = clip.sample_rate().max(1);
        Self {
            version: SIDECAR_VERSION,
            bucket_frames: FINISHED_CHUNK_FRAMES as u32,
            sample_rate: rate,
            channels: clip.channels(),
            duration: frames as f64 / f64::from(rate),
            size,
            mtime_ns,
            peaks,
        }
    }

    /// 0…1 bars: max-bucket downsampled, scaled to the loudest bar, floored at [`FLOOR`].
    ///
    /// A silent take reads as uniform floor bars so the card looks loaded, exactly as the Swift
    /// `TakeWaveform` did.
    pub fn bars(&self, bars: usize) -> Vec<f32> {
        Self::scaled_bars(&self.peaks, bars)
    }

    /// Bars for the audible range, so the playhead and the preview share the same time scale.
    pub(crate) fn trimmed_bars(&self, start: f64, end: f64, bars: usize) -> Vec<f32> {
        let rate = f64::from(self.sample_rate) / f64::from(self.bucket_frames.max(1));
        let start = ((start * rate).floor() as usize).min(self.peaks.len());
        let end = ((end * rate).ceil() as usize).clamp(start, self.peaks.len());
        Self::scaled_bars(&self.peaks[start..end], bars)
    }

    fn scaled_bars(peaks: &[f32], bars: usize) -> Vec<f32> {
        let down = downsample(peaks, bars);
        let loudest = down.iter().copied().fold(0.0, f32::max);
        if loudest <= 0.0 {
            return vec![FLOOR; down.len().max(1)];
        }
        down.into_iter()
            .map(|value| (value / loudest).clamp(FLOOR, 1.0))
            .collect()
    }

    /// Where this take's cache lives (`Takes/Take_3.m4a` → `Takes/Take_3.peaks.json`).
    pub fn sidecar_path(audio: &Path) -> PathBuf {
        audio.with_extension("peaks.json")
    }

    /// The stored cache, or the freshly measured one (written best-effort).
    pub fn for_take(audio: &Path) -> Result<Self, PeaksError> {
        if let Some(cached) = Self::read_sidecar(audio) {
            return Ok(cached);
        }
        let measured = Self::from_file(audio)?;
        let _ = measured.write_sidecar(audio);
        Ok(measured)
    }

    /// Write the cache beside the take. Derived data: a failure must not discard good audio.
    pub fn write_sidecar(&self, audio: &Path) -> Result<PathBuf, PeaksError> {
        let path = Self::sidecar_path(audio);
        let json = serde_json::to_vec(self).map_err(|error| PeaksError::Io {
            path: path.clone(),
            message: error.to_string(),
        })?;
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent).map_err(|error| PeaksError::Io {
                path: parent.to_path_buf(),
                message: error.to_string(),
            })?;
        }
        std::fs::write(&path, json).map_err(|error| PeaksError::Io {
            path: path.clone(),
            message: error.to_string(),
        })?;
        Ok(path)
    }

    /// The cache, when it exists and still describes this exact file.
    pub fn read_sidecar(audio: &Path) -> Option<Self> {
        let path = Self::sidecar_path(audio);
        let bytes = std::fs::read(path).ok()?;
        let cached: Self = serde_json::from_slice(&bytes).ok()?;
        if cached.version != SIDECAR_VERSION
            || cached.bucket_frames as usize != FINISHED_CHUNK_FRAMES
        {
            return None;
        }
        let meta = std::fs::metadata(audio).ok()?;
        (cached.size == meta.len() && cached.mtime_ns == mtime_ns(&meta)).then_some(cached)
    }
}

fn mtime_ns(meta: &std::fs::Metadata) -> u64 {
    meta.modified()
        .ok()
        .and_then(|time| time.duration_since(UNIX_EPOCH).ok())
        .map(|age| age.as_nanos().min(u128::from(u64::MAX)) as u64)
        .unwrap_or(0)
}

/// A decode hint from the bytes, not the extension: a fake microphone writes WAV into the
/// take's `.m4a` name, and the same file must still measure.
fn sniff_extension(bytes: &[u8]) -> Option<&'static str> {
    if bytes.starts_with(b"RIFF") {
        Some("wav")
    } else if bytes.starts_with(b"OggS") {
        Some("ogg")
    } else if bytes.starts_with(b"fLaC") {
        Some("flac")
    } else if bytes.len() >= 12 && &bytes[4..8] == b"ftyp" {
        Some("m4a")
    } else if bytes.starts_with(b"ID3")
        || (bytes.len() >= 2 && bytes[0] == 0xFF && bytes[1] & 0xE0 == 0xE0)
    {
        Some("mp3")
    } else {
        None
    }
}

/// Why a finished take could not be measured.
#[derive(Debug)]
pub enum PeaksError {
    Io { path: PathBuf, message: String },
    Decode { path: PathBuf, message: String },
}

impl std::fmt::Display for PeaksError {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Io { path, message } => write!(formatter, "{}: {message}", path.display()),
            Self::Decode { path, message } => {
                write!(
                    formatter,
                    "{}: could not read the take ({message})",
                    path.display()
                )
            }
        }
    }
}

impl std::error::Error for PeaksError {}

#[cfg(test)]
mod tests {
    use super::{FINISHED_CHUNK_FRAMES, FLOOR, MAX_PEAKS, Peaks, PeaksFile, downsample};

    #[test]
    fn downsample_matches_golden_bars() {
        // A ramp of 560 values: 28 bars of 20 and 160 bars of 3.5, hand-computed from the
        // shipped rule (max over [floor(i*len/bars), floor((i+1)*len/bars))).
        let ramp: Vec<f32> = (0..560).map(|index| index as f32).collect();

        let bars28 = downsample(&ramp, 28);
        assert_eq!(bars28.len(), 28);
        for (index, value) in bars28.iter().enumerate() {
            assert_eq!(*value, (index * 20 + 19) as f32, "28-bar bucket {index}");
        }

        let bars160 = downsample(&ramp, 160);
        assert_eq!(bars160.len(), 160);
        for (index, value) in bars160.iter().enumerate() {
            let end = (((index + 1) as f64) * 3.5) as usize;
            assert_eq!(*value, (end - 1) as f32, "160-bar bucket {index}");
        }

        // The Swift small case, verbatim: 10 → 4 is [1, 4, 6, 9].
        let ten: Vec<f32> = (0..10).map(|index| index as f32).collect();
        assert_eq!(downsample(&ten, 4), vec![1.0, 4.0, 6.0, 9.0]);

        // Short and empty inputs do not invent bars.
        assert_eq!(downsample(&ten, 40), ten);
        assert!(downsample(&[], 28).is_empty());
        assert!(downsample(&ten, 0).is_empty());
    }

    #[test]
    fn peaks_are_capped_and_never_shrink() {
        let peaks = Peaks::default();
        let mut lengths = Vec::new();
        let mut scales = Vec::new();
        // 60 s of a quiet 0.2 peak then a loud 0.6 one: 2 048-frame buckets at 48 kHz.
        let block = vec![0.2_f32; 2_048];
        let loud = vec![0.6_f32; 2_048];
        for index in 0..13_000 {
            let samples = if index >= 6_000 { &loud } else { &block };
            peaks.push_samples(samples, 1, 48_000);
            if index % 500 == 0 {
                lengths.push(peaks.len());
                scales.push(peaks.scale());
            }
        }
        assert_eq!(peaks.len(), MAX_PEAKS, "the history stops at the cap");
        assert!(
            lengths.windows(2).all(|pair| pair[0] <= pair[1]),
            "length only grows"
        );
        assert!(
            scales.windows(2).all(|pair| pair[0] <= pair[1]),
            "display gain only rises"
        );
        assert!(peaks.scale() >= 0.59 && peaks.scale() <= 1.0);
        assert!(peaks.bars(28).iter().all(|value| *value <= 1.0));
        assert!(peaks.bars(28).iter().all(|value| *value >= 0.0));
    }

    #[test]
    fn a_bucket_is_only_raised_after_it_is_full() {
        let peaks = Peaks::default();
        peaks.push_samples(&[0.2; 10], 1, 48_000);
        assert_eq!(peaks.snapshot(), vec![0.2]);
        peaks.push_samples(&[0.8], 1, 48_000);
        assert_eq!(peaks.snapshot(), vec![0.8], "an open bucket rises");
        peaks.push_samples(&[0.1], 1, 48_000);
        assert_eq!(peaks.snapshot(), vec![0.8], "and never falls");
    }

    #[test]
    fn level_observations_fill_buckets_and_never_lower() {
        let peaks = Peaks::default();
        peaks.observe_peak(0.5, 0.0, 48_000);
        peaks.observe_peak(0.3, 0.1, 48_000);
        // 0.1 s is bucket 2 of 2 048 frames at 48 kHz; the skipped bucket keeps the shape.
        assert_eq!(peaks.snapshot(), vec![0.5, 0.3, 0.3]);
        peaks.observe_peak(0.1, 0.0, 48_000);
        assert_eq!(peaks.snapshot()[0], 0.5, "a bucket never falls");
        assert_eq!(peaks.scale(), 0.5);
    }

    #[test]
    fn clones_share_one_trace() {
        let peaks = Peaks::default();
        let console = peaks.clone();
        peaks.push_samples(&[0.4; 2_048], 1, 48_000);
        assert_eq!(console.len(), 1);
        assert_eq!(console.snapshot(), vec![0.4]);
        let revision = console.revision().get();
        peaks.push_samples(&[0.9; 2_048], 1, 48_000);
        peaks.push_samples(&[0.9; 2_048], 1, 48_000);
        assert!(
            console.revision().get() > revision,
            "a clone hears the publication"
        );
        assert_eq!(console.scale(), 0.9);
    }

    #[test]
    fn finished_peaks_use_chunks_and_floor_silence() {
        let silent = PeaksFile {
            version: super::SIDECAR_VERSION,
            bucket_frames: FINISHED_CHUNK_FRAMES as u32,
            sample_rate: 48_000,
            channels: 1,
            duration: 1.0,
            size: 0,
            mtime_ns: 0,
            peaks: vec![0.0; 5],
        };
        assert_eq!(silent.bars(28), vec![FLOOR; 5]);

        let quiet = PeaksFile {
            peaks: vec![0.1, 0.5, 0.25, 0.02],
            ..silent
        };
        let bars = quiet.bars(4);
        assert_eq!(bars.len(), 4);
        assert!((bars[1] - 1.0).abs() < f32::EPSILON, "the loudest bar is 1");
        assert!(
            (bars[3] - FLOOR).abs() < f32::EPSILON,
            "a very quiet bar floors"
        );
    }
}
