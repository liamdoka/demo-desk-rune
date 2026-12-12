//! The console's five scenes and the fixture backend that lets them show live values without a
//! microphone or a real take on disk.

use rune::{Live, MicPermission};

use crate::app::{AppError, AppState, ErrorKind, Selection};
use crate::audio::capture::{
    Backend, CaptureConfig, CaptureError, CaptureState, ChannelMode, InputDevice,
    PermissionCallback,
};
use crate::audio::waveform::Peaks;
use crate::domain::{Song, next_take_number};
use crate::store::Store;

use super::document::take_file;
use super::machine::{COUNTDOWN_SECONDS, Capture, Review, StartStage, TakePlan};

// --- scene backend ----------------------------------------------------------

/// A backend that reports a ready-made recording state, for scenes (never production).
struct SceneBackend {
    state: CaptureState,
    elapsed: f64,
    level: Live<f32>,
    peaks: Peaks,
}

impl SceneBackend {
    fn recording(level: f32, elapsed: f64) -> Self {
        let peaks = Peaks::default();
        // 20 Hz buckets of a musical envelope, so the card shows a real-looking trace.
        for index in 0..600 {
            let value = 0.18
                + 0.42 * ((index as f32 * 0.13).sin().abs() * (index as f32 * 0.021).cos().abs());
            peaks.push_samples(&[value; 2_048], 1, 44_100);
        }
        Self {
            state: CaptureState::Recording,
            elapsed,
            level: Live::new(level),
            peaks,
        }
    }

    fn idle() -> Self {
        Self {
            state: CaptureState::Idle,
            elapsed: 0.0,
            level: Live::new(0.0),
            peaks: Peaks::default(),
        }
    }
}

impl Backend for SceneBackend {
    /// Scenes stand in for the production (native) backend, which honours every mode.
    fn supports_channel_mode(&self, _mode: ChannelMode) -> bool {
        true
    }

    fn devices(&self) -> Vec<InputDevice> {
        vec![
            InputDevice {
                id: "scene-built-in".to_string(),
                name: "MacBook Pro Microphone".to_string(),
                is_default: true,
                channels: 2,
                sample_rate: 48_000,
            },
            InputDevice {
                id: "scene-interface".to_string(),
                name: "Scarlett 2i2 USB".to_string(),
                is_default: false,
                channels: 2,
                sample_rate: 44_100,
            },
        ]
    }

    fn permission(&self) -> MicPermission {
        MicPermission::Granted
    }

    fn request_permission(&self, callback: PermissionCallback) {
        callback(MicPermission::Granted);
    }

    fn start(&mut self, _config: &CaptureConfig) -> Result<(), CaptureError> {
        Ok(())
    }

    fn stop(&mut self) -> Result<crate::audio::capture::CapturedFile, CaptureError> {
        Err(CaptureError::NotRecording)
    }

    fn cancel(&mut self) {}

    fn state(&self) -> CaptureState {
        self.state.clone()
    }

    fn elapsed(&self) -> f64 {
        self.elapsed
    }

    fn level(&self) -> Live<f32> {
        self.level.clone()
    }

    fn peaks(&self) -> &Peaks {
        &self.peaks
    }
}

// --- scenes -----------------------------------------------------------------

fn scene_song(s: &mut AppState) -> Song {
    let song = crate::domain::fixtures::small_song();
    s.selection = Selection::Song(song.id);
    s.doc.open(song.clone());
    s.console.bpm_edit.text = song.bpm.unwrap_or(88).to_string();
    let store = s.console.store.get_or_insert_with(scene_store).clone();
    // A real scene has audio behind every row except the missing-file scene.
    for take in &song.takes {
        let path = store.take_path(song.id, &take.file);
        if let Some(parent) = path.parent() {
            let _ = std::fs::create_dir_all(parent);
        }
        let _ = std::fs::write(&path, b"scene audio");
    }
    // Headless scenes have no `AppHandle` for the waveform loader, so seed every take's
    // mini waveform from the review fixture instead (28 bars, rotated per take so rows
    // differ). Scene data only: the pinned card keeps its own seeded preview, and the
    // real loader stays authoritative in the app.
    let peaks = crate::audio::waveform::downsample(&review_peaks(), 28);
    for (index, take) in song.takes.iter().enumerate() {
        let mut bars = peaks.clone();
        if !bars.is_empty() {
            let shift = index * 3 % bars.len();
            bars.rotate_left(shift);
        }
        s.console.take_waveforms.insert(
            take.id,
            super::MiniWaveform {
                take: take.id,
                bars: std::sync::Arc::new(std::sync::OnceLock::from(bars)),
            },
        );
    }
    s.library.songs = vec![crate::store::SongSummary {
        id: song.id,
        name: song.name.clone(),
        artist: song.artist.clone(),
        created_at: song.created_at.clone(),
        archived_at: None,
        section_count: song.sections().len(),
        take_count: song.takes.len(),
    }];
    s.library.loaded = true;
    s.library.now = crate::domain::parse_timestamp(&song.created_at)
        .unwrap_or_else(time::OffsetDateTime::now_utc);
    song
}

fn scene_store() -> Store {
    Store::for_scene("console")
}

/// A 160-bar fixture trace for the review scene.
fn review_peaks() -> Vec<f32> {
    (0..160)
        .map(|index| {
            let envelope = (index as f32 / 160.0 * std::f32::consts::PI).sin().abs();
            (0.12 + 0.82 * envelope * (index as f32 * 0.41).sin().abs()).clamp(0.08, 1.0)
        })
        .collect()
}

/// Seed the pinned card's waveform preview, as the armed scene does, so every console scene
/// shows the pinned take's trace without a decode worker.
fn seed_pinned_waveform(s: &mut AppState, song: &Song) {
    if let Some(take) = song.main_take() {
        s.console.pinned_waveform = Some(super::PinnedWaveform {
            take: take.id,
            bars: std::sync::Arc::new(std::sync::OnceLock::from(review_peaks())),
        });
    }
}

/// Scene `console-armed`: record destination and the pinned take in Quick Capture.
pub fn scene_armed(s: &mut AppState) {
    let song = scene_song(s);
    if let Some(section) = song
        .sections()
        .into_iter()
        .find(|section| section.kind == crate::domain::SectionKind::Chorus)
    {
        s.selection = Selection::Section {
            song: song.id,
            section: section.id,
        };
    }
    seed_pinned_waveform(s, &song);
    // The scene selects the Chorus in the sidebar, yet recording still defaults to the entire
    // song: only an explicit picker choice in `record_target` anchors a take to a section.
    s.console.record_target = None;
    s.console.capture = Capture::Armed;
    s.console.click = false;
}

fn scene_plan(song: &Song) -> TakePlan {
    // The default recording is song-wide: no section anchor, `Entire song` snapshot.
    TakePlan {
        song: song.id,
        section: None,
        section_title: crate::domain::ENTIRE_SONG.to_string(),
        number: next_take_number(song),
        file: take_file(next_take_number(song), "2026-12-08T16-30-00"),
        created_at: "2026-12-08T16:30:00Z".to_string(),
    }
}

/// Scene `console-countdown`: the countdown before audio capture.
pub fn scene_countdown(s: &mut AppState) {
    let song = scene_song(s);
    seed_pinned_waveform(s, &song);
    s.console.record_countdown = true;
    s.console.capture = Capture::Starting {
        attempt: 1,
        plan: scene_plan(&song),
        stage: StartStage::Countdown {
            deadline: None,
            seconds: COUNTDOWN_SECONDS,
        },
    };
}

/// Scene `console-rename`: a take title open in place in the list.
pub fn scene_rename(s: &mut AppState) {
    scene_armed(s);
    let Some(id) = s
        .doc
        .song
        .as_ref()
        .and_then(|song| song.takes.first().map(|take| take.id))
    else {
        return;
    };
    super::begin_take_rename(s, id);
    s.console.take_rename.text = "Chorus — doubled".to_string();
    s.console
        .take_rename
        .set_selection(0, "Chorus — doubled".len());
}

/// Scene `console-recording`: a live take with meter and waveform (fake backend, no disk).
pub fn scene_recording(s: &mut AppState) {
    let song = scene_song(s);
    let plan = scene_plan(&song);
    s.console.capture = Capture::Recording {
        attempt: 1,
        started: 0.0,
        take_number: plan.number,
        target: None,
        plan,
    };
    seed_pinned_waveform(s, &song);
    s.console.elapsed_text.set("0:42");
    s.console.click = true;
    s.audio
        .capture
        .set_backend(Box::new(SceneBackend::recording(0.62, 42.0)));
}

/// Scene `console-review`: a fixture take open with a draft trim.
pub fn scene_review(s: &mut AppState) {
    let song = scene_song(s);
    let Some(take) = song.takes.get(1).or_else(|| song.takes.first()).cloned() else {
        return;
    };
    s.console.selected_take = Some(take.id);
    s.console.capture = Capture::Review(Review::new(
        take.id,
        take.trim_start,
        take.playback_end(),
        take.duration,
        review_peaks(),
    ));
    // Nudge one handle so the scene shows an enabled Save/Revert pair.
    if let Capture::Review(review) = &mut s.console.capture {
        review.draft_start = 8.0;
        review.draft_end = 40.0;
    }
    seed_pinned_waveform(s, &song);
    s.audio.capture.set_backend(Box::new(SceneBackend::idle()));
}

/// Scene `console-review-fresh`: a take that has just been recorded, open in fresh review.
/// The fresh row is hidden from the takes list until Done; the pinned main take stays above.
pub fn scene_review_fresh(s: &mut AppState) {
    let song = scene_song(s);
    seed_pinned_waveform(s, &song);
    // A third take stands in for the recording that just stopped: a Chorus take with its own
    // scene file, appended after the fixture rows so the list still shows the other takes.
    let Some(mut fresh) = song.takes.first().cloned() else {
        return;
    };
    fresh.id = uuid::Uuid::from_u128(0xf12e5);
    fresh.number = next_take_number(&song);
    fresh.section_snapshot = "Chorus".to_string();
    fresh.file = take_file(fresh.number, "2026-12-08T16-30-00");
    fresh.duration = 48.0;
    fresh.trim_start = 0.0;
    fresh.trim_end = 0.0;
    if let Some(store) = s.console.store() {
        let path = store.take_path(song.id, &fresh.file);
        if let Some(parent) = path.parent() {
            let _ = std::fs::create_dir_all(parent);
        }
        let _ = std::fs::write(&path, b"scene audio");
    }
    let fresh_id = fresh.id;
    if let Some(doc) = s.doc.song.as_mut() {
        doc.takes.push(fresh);
    }
    s.console.selected_take = Some(fresh_id);
    s.console.capture = Capture::Review(Review::fresh(fresh_id, 0.0, 48.0, 48.0, review_peaks()));
    // Nudge one handle so the scene shows the trim handles off their ends.
    if let Capture::Review(review) = &mut s.console.capture {
        review.draft_start = 6.0;
        review.draft_end = 42.0;
    }
    s.audio.capture.set_backend(Box::new(SceneBackend::idle()));
}

/// Scene `error-mic-denied`: the inline danger callout with Open Settings.
pub fn scene_error_mic(s: &mut AppState) {
    scene_song(s);
    s.console.capture = Capture::Failed {
        error: AppError {
            kind: ErrorKind::MicDenied,
            detail: String::new(),
        },
        interrupted: false,
    };
}

/// Scene `error-missing-file`: a take row whose audio is gone (Playback::missing badges it).
pub fn scene_error_missing(s: &mut AppState) {
    let mut song = scene_song(s);
    let mut missing = None;
    if let Some(take) = song.takes.first_mut() {
        take.file = "Takes/Take_1_missing.m4a".to_string();
        missing = Some(take.id);
    }
    s.doc.song = Some(song);
    // A missing file decodes to no bars in the app, so drop its seeded mini waveform and
    // let the row draw the faint baseline; its sibling keeps real bars.
    if let Some(id) = missing {
        s.console.take_waveforms.remove(&id);
    }
    s.console.capture = Capture::Armed;
}

/// Scene `console-missing`: the recovery surface opened for a row whose file is gone.
pub fn scene_missing_review(s: &mut AppState) {
    scene_error_missing(s);
    let Some(take) = s
        .doc
        .song
        .as_ref()
        .and_then(|song| song.takes.first())
        .cloned()
    else {
        return;
    };
    if let Some(song) = s.doc.song.as_ref().cloned() {
        seed_pinned_waveform(s, &song);
    }
    s.console.selected_take = Some(take.id);
    s.console.capture = Capture::Review(Review::missing(
        take.id,
        take.trim_start,
        take.playback_end(),
        take.duration.max(crate::domain::MIN_TRIM_DURATION),
    ));
}
