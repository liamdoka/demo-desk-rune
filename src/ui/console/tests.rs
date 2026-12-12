//! The console's acceptance tests: every machine transition (including late results), the
//! document edits (shared-file versions, refcounted trash), trim snapping, record/pause ordering
//! and all five scenes.

#![allow(clippy::unwrap_used, clippy::expect_used)]

use std::path::{Path, PathBuf};
use std::sync::mpsc::{self, Receiver};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use rune::{El, Env, Key, KeyEvent, Live, MicPermission, Mods, Runtime};
use serde_json::Value;
use uuid::Uuid;

use super::machine::app_error;
use super::*;
use crate::app::{AppError, AppState, ErrorKind, Selection};
use crate::audio::capture::{
    Backend, CaptureConfig, CaptureError, CaptureState, ChannelMode, InputDevice,
    PermissionCallback,
};
use crate::audio::playback::{Playback, PlaybackState};
use crate::audio::waveform::Peaks;
use crate::domain::{Song, fixtures};
use crate::store::{Prefs, Store};
use crate::testsupport::TempRoot;

// --- fixtures ---------------------------------------------------------------

fn plan() -> TakePlan {
    TakePlan {
        song: Uuid::nil(),
        section: Some(Uuid::from_u128(7)),
        section_title: "Chorus".to_string(),
        number: 3,
        file: "Takes/Take_3_2026-12-08T10-00-00.m4a".to_string(),
        created_at: "2026-12-08T10:00:00Z".to_string(),
    }
}

fn captured(duration: f64) -> crate::audio::capture::CapturedFile {
    crate::audio::capture::CapturedFile {
        part: PathBuf::from("/tmp/demo-desk-take.m4a"),
        duration,
        peaks: (0..160)
            .map(|index| (index as f32 / 160.0 * 0.8).clamp(0.08, 1.0))
            .collect(),
    }
}

fn started(attempt: u64) -> Capture {
    let mut capture = Capture::Armed;
    let _ = machine::step(
        &mut capture,
        Event::RecordPressed {
            attempt,
            plan: plan(),
        },
    );
    let _ = machine::step(
        &mut capture,
        Event::Permission {
            attempt,
            permission: MicPermission::Granted,
            countdown: false,
        },
    );
    let _ = machine::step(&mut capture, Event::Started { attempt });
    capture
}

fn review() -> Capture {
    let mut capture = started(1);
    let _ = machine::step(&mut capture, Event::StopPressed);
    let _ = machine::step(
        &mut capture,
        Event::Stopped {
            attempt: 1,
            take_id: Uuid::from_u128(11),
            captured: captured(12.0),
        },
    );
    capture
}

fn song_with_takes() -> Song {
    fixtures::small_song()
}

fn song_in(_root: &TempRoot) -> Song {
    fixtures::small_song()
}

fn app_with(song: Song, root: &TempRoot) -> AppState {
    AppState {
        selection: Selection::Song(song.id),
        doc: crate::ui::sheet::SheetDoc {
            song: Some(song),
            ..Default::default()
        },
        console: Console {
            store: Some(Store::with_root(root.path())),
            ..Default::default()
        },
        ..Default::default()
    }
}

// --- the state machine ------------------------------------------------------

#[test]
fn machine_never_skips_from_armed_to_review() {
    let mut capture = Capture::Armed;
    let mut effects = machine::step(
        &mut capture,
        Event::RecordPressed {
            attempt: 1,
            plan: plan(),
        },
    );
    assert!(
        matches!(capture, Capture::Starting { .. }),
        "record arms the recorder, got {capture:?}"
    );
    assert!(
        effects
            .iter()
            .any(|effect| effect == &Effect::PausePlayback)
    );
    assert!(
        effects
            .iter()
            .any(|effect| matches!(effect, Effect::CheckPermission { .. }))
    );

    // A `Stopped` without a recording/finish is impossible and ignored.
    effects = machine::step(
        &mut capture,
        Event::Stopped {
            attempt: 1,
            take_id: Uuid::nil(),
            captured: captured(1.0),
        },
    );
    assert!(effects.is_empty());
    assert!(matches!(capture, Capture::Starting { .. }));

    // Every event from Armed that is not the record key leaves the state alone.
    for event in [
        Event::StopPressed,
        Event::Permission {
            attempt: 1,
            permission: MicPermission::Granted,
            countdown: false,
        },
        Event::Started { attempt: 1 },
        Event::TrimChanged {
            start: 1.0,
            end: 2.0,
        },
        Event::SaveVersion {
            new_id: Uuid::nil(),
        },
        Event::Revert,
        Event::CloseReview,
        Event::CancelPressed,
        Event::DismissFailed,
    ] {
        let mut armed = Capture::Armed;
        assert!(machine::step(&mut armed, event).is_empty());
        assert_eq!(armed, Capture::Armed);
    }
}

#[test]
fn every_transition_and_late_result_is_fenced() {
    // Armed → Starting → Recording → Finishing → Review.
    let mut capture = Capture::Armed;
    let _ = machine::step(
        &mut capture,
        Event::RecordPressed {
            attempt: 1,
            plan: plan(),
        },
    );
    assert!(matches!(capture, Capture::Starting { attempt: 1, .. }));

    // A superseded attempt is ignored at every gate.
    assert!(machine::step(&mut capture, Event::Started { attempt: 99 }).is_empty());
    let effects = machine::step(
        &mut capture,
        Event::Permission {
            attempt: 99,
            permission: MicPermission::Granted,
            countdown: false,
        },
    );
    assert!(effects.is_empty());
    assert!(matches!(capture, Capture::Starting { attempt: 1, .. }));

    let effects = machine::step(
        &mut capture,
        Event::Permission {
            attempt: 1,
            permission: MicPermission::Granted,
            countdown: false,
        },
    );
    assert_eq!(effects, vec![Effect::StartCapture { attempt: 1 }]);
    // A repeated answer cannot start twice.
    assert!(
        machine::step(
            &mut capture,
            Event::Permission {
                attempt: 1,
                permission: MicPermission::Granted,
                countdown: false,
            }
        )
        .is_empty()
    );

    let _ = machine::step(&mut capture, Event::Started { attempt: 1 });
    assert!(matches!(capture, Capture::Recording { attempt: 1, .. }));

    let effects = machine::step(&mut capture, Event::StopPressed);
    assert_eq!(effects, vec![Effect::StopCapture { attempt: 1 }]);
    assert!(matches!(capture, Capture::Finishing { attempt: 1, .. }));

    // A stop from the previous attempt cannot finish this one.
    assert!(
        machine::step(
            &mut capture,
            Event::Stopped {
                attempt: 2,
                take_id: Uuid::nil(),
                captured: captured(4.0),
            }
        )
        .is_empty()
    );
    assert!(matches!(capture, Capture::Finishing { attempt: 1, .. }));

    let id = Uuid::from_u128(42);
    let effects = machine::step(
        &mut capture,
        Event::Stopped {
            attempt: 1,
            take_id: id,
            captured: captured(4.0),
        },
    );
    assert!(
        matches!(&capture, Capture::Review(review) if review.take_id == id && review.fresh),
        "a stopped recording opens a fresh review, got {capture:?}"
    );
    assert!(
        effects
            .iter()
            .any(|effect| matches!(effect, Effect::InsertTake { take_id, .. } if *take_id == id))
    );

    // A late failure after Review is ignored.
    assert!(
        machine::step(
            &mut capture,
            Event::Failed {
                attempt: 1,
                error: AppError {
                    kind: ErrorKind::MicInUse,
                    detail: "late".to_string(),
                },
                interrupted: false,
            }
        )
        .is_empty()
    );
    assert!(matches!(capture, Capture::Review(_)));
}

#[test]
fn denied_permission_fails_without_a_take() {
    let mut capture = Capture::Armed;
    let _ = machine::step(
        &mut capture,
        Event::RecordPressed {
            attempt: 1,
            plan: plan(),
        },
    );
    let effects = machine::step(
        &mut capture,
        Event::Permission {
            attempt: 1,
            permission: MicPermission::Denied,
            countdown: true,
        },
    );
    assert!(matches!(
        &capture,
        Capture::Failed { error, interrupted: false } if error.kind == ErrorKind::MicDenied
    ));
    assert!(effects.contains(&Effect::CancelCapture));
    assert!(
        !effects
            .iter()
            .any(|effect| matches!(effect, Effect::InsertTake { .. }))
    );
}

#[test]
fn cancel_from_every_live_state_discards_and_arms() {
    for mut capture in [
        {
            let mut c = Capture::Armed;
            let _ = machine::step(
                &mut c,
                Event::RecordPressed {
                    attempt: 1,
                    plan: plan(),
                },
            );
            c
        },
        started(1),
        {
            let mut c = started(1);
            let _ = machine::step(&mut c, Event::StopPressed);
            c
        },
    ] {
        let effects = machine::step(&mut capture, Event::CancelPressed);
        assert_eq!(capture, Capture::Armed);
        assert!(effects.contains(&Effect::CancelCapture));
        assert!(effects.contains(&Effect::SelectTake(None)));
    }
}

#[test]
fn trimmed_review_duplicates_shares_the_file_and_keeps_the_main_take() {
    let mut song = song_with_takes();
    let source = song.takes[1].clone();
    let main_before = song.main_take;
    let new_id = Uuid::from_u128(900);
    let saved = save_version(
        &mut song,
        source.id,
        new_id,
        3.0,
        40.0,
        "2026-12-08T12:00:00Z".to_string(),
    );
    assert_eq!(saved, Some(new_id));
    assert_eq!(song.takes.len(), 3, "the original row stays");
    let copy = song.takes.iter().find(|take| take.id == new_id).unwrap();
    assert_eq!(copy.file, source.file, "versions share one audio file");
    assert_eq!(copy.number, 3, "max + 1, never a gap");
    assert_eq!(copy.trim_start, 3.0);
    assert_eq!(copy.trim_end, 40.0);
    assert_eq!(copy.section, source.section);
    assert_eq!(song.main_take, main_before, "the main take is untouched");
}

#[test]
fn trash_only_deletes_the_last_reference() {
    let mut song = song_with_takes();
    let shared = song.takes[0].file.clone();
    let first = song.takes[0].id;
    let second = song.takes[1].id;
    song.takes[1].file = shared.clone();

    assert_eq!(
        trash_take(&mut song, first),
        None,
        "the second row still owns the audio"
    );
    assert_eq!(song.takes.len(), 1);
    assert_eq!(
        trash_take(&mut song, second),
        Some(shared),
        "the last reference releases the file"
    );
    assert!(song.takes.is_empty());

    // A row with its own file releases it immediately, and a main take falls back.
    let mut song = song_with_takes();
    let first = song.takes[0].id;
    song.main_take = Some(first);
    assert!(trash_take(&mut song, first).is_some());
    assert_eq!(song.main_take, None, "the fallback picks the earliest row");
}

#[test]
fn trim_drag_snaps_and_enforces_the_minimum() {
    let mut capture = review();
    let duration = match &capture {
        Capture::Review(review) => review.duration,
        _ => panic!("review expected"),
    };
    assert!((duration - 12.0).abs() < 1e-9);

    // 0.05 s snapping.
    let _ = machine::step(
        &mut capture,
        Event::TrimChanged {
            start: 1.234,
            end: 9.871,
        },
    );
    let Capture::Review(review) = &capture else {
        panic!("review expected")
    };
    assert!(
        (review.draft_start - 1.25).abs() < 1e-9,
        "{:?}",
        review.draft_start
    );
    assert!(
        (review.draft_end - 9.85).abs() < 1e-9,
        "{:?}",
        review.draft_end
    );
    assert!(review.changed());

    // Dragging the start onto the end backs the start off to keep 0.1 s.
    let _ = machine::step(
        &mut capture,
        Event::TrimChanged {
            start: 9.86,
            end: 9.85,
        },
    );
    let Capture::Review(review) = &capture else {
        panic!("review expected")
    };
    assert!(
        (review.draft_end - review.draft_start - crate::domain::MIN_TRIM_DURATION).abs() < 1e-9,
        "{:?}..{:?}",
        review.draft_start,
        review.draft_end
    );

    // Revert restores the row's trim, and an unchanged draft has no effects. Revert belongs to
    // an existing-take review (a fresh one only gets Try again / Done), so clear the marker.
    if let Capture::Review(review) = &mut capture {
        review.fresh = false;
    }
    let _ = machine::step(&mut capture, Event::Revert);
    let Capture::Review(review) = &capture else {
        panic!("review expected")
    };
    assert!(!review.changed());
    assert!((review.draft_start).abs() < 1e-9);
    assert!((review.draft_end - 12.0).abs() < 1e-9);
    assert!(
        machine::step(
            &mut capture,
            Event::SaveVersion {
                new_id: Uuid::nil()
            }
        )
        .is_empty()
    );
}

#[test]
fn save_version_moves_review_onto_the_copy() {
    let mut capture = review();
    // Save as Take belongs to an existing-take review; a fresh recording's Done commits the
    // draft to its own row instead (see `fresh_done_commits_the_draft_trim`).
    if let Capture::Review(review) = &mut capture {
        review.fresh = false;
    }
    let original = match &capture {
        Capture::Review(review) => review.take_id,
        _ => panic!("review expected"),
    };
    let _ = machine::step(
        &mut capture,
        Event::TrimChanged {
            start: 1.0,
            end: 5.0,
        },
    );
    let new_id = Uuid::from_u128(77);
    let effects = machine::step(&mut capture, Event::SaveVersion { new_id });
    let Capture::Review(review) = &capture else {
        panic!("review expected")
    };
    assert_eq!(review.take_id, new_id, "the copy is selected");
    assert!(review.saved_version);
    assert!(!review.changed(), "the draft is now the copy's trim");
    assert!(effects.iter().any(|effect| matches!(
        effect,
        Effect::SaveVersion { from, new_id: id, start, end }
            if *from == original && *id == new_id && (*start - 1.0).abs() < 1e-9 && (*end - 5.0).abs() < 1e-9
    )));
}

// --- handlers and guards ----------------------------------------------------

struct TestState {
    part: PathBuf,
    target: PathBuf,
    started: bool,
    canceled: bool,
    failure: Option<CaptureState>,
}

struct TestBackend {
    shared: Arc<Mutex<TestState>>,
    level: Live<f32>,
    peaks: Peaks,
    permission: MicPermission,
    /// Stand in for the native bridge (#50): honour every channel mode, not just the
    /// Recorder backend's Stereo/Mix.
    supports_all_channel_modes: bool,
    start_gate: Option<Receiver<()>>,
    stop_gate: Option<Receiver<()>>,
}

impl TestBackend {
    fn new(part: PathBuf, target: PathBuf) -> (Self, Arc<Mutex<TestState>>) {
        let shared = Arc::new(Mutex::new(TestState {
            part: part.clone(),
            target,
            started: false,
            canceled: false,
            failure: None,
        }));
        (
            Self {
                shared: shared.clone(),
                level: Live::new(0.4),
                peaks: Peaks::default(),
                permission: MicPermission::Granted,
                supports_all_channel_modes: false,
                start_gate: None,
                stop_gate: None,
            },
            shared,
        )
    }
}

impl Backend for TestBackend {
    fn supports_channel_mode(&self, mode: ChannelMode) -> bool {
        self.supports_all_channel_modes || mode.recorder_channels().is_some()
    }

    fn devices(&self) -> Vec<InputDevice> {
        Vec::new()
    }

    fn permission(&self) -> MicPermission {
        self.permission
    }

    fn request_permission(&self, callback: PermissionCallback) {
        callback(self.permission);
    }

    fn start(&mut self, _config: &CaptureConfig) -> Result<(), CaptureError> {
        if let Some(gate) = self.start_gate.take() {
            gate.recv_timeout(Duration::from_secs(2))
                .expect("test releases start");
        }
        let mut shared = self.shared.lock().unwrap();
        if let Some(parent) = shared.part.parent() {
            let _ = std::fs::create_dir_all(parent);
        }
        std::fs::write(&shared.part, b"partial")
            .map_err(|error| CaptureError::Io(error.to_string()))?;
        shared.started = true;
        Ok(())
    }

    fn stop(&mut self) -> Result<crate::audio::capture::CapturedFile, CaptureError> {
        if let Some(gate) = self.stop_gate.take() {
            gate.recv_timeout(Duration::from_secs(2))
                .expect("test releases stop");
        }
        let mut shared = self.shared.lock().unwrap();
        if let Some(parent) = shared.target.parent() {
            let _ = std::fs::create_dir_all(parent);
        }
        std::fs::rename(&shared.part, &shared.target)
            .map_err(|error| CaptureError::Io(error.to_string()))?;
        shared.started = false;
        Ok(crate::audio::capture::CapturedFile {
            part: shared.target.clone(),
            ..captured(2.0)
        })
    }

    fn cancel(&mut self) {
        let mut shared = self.shared.lock().unwrap();
        let _ = std::fs::remove_file(&shared.part);
        shared.started = false;
        shared.canceled = true;
    }

    fn state(&self) -> CaptureState {
        let shared = self.shared.lock().unwrap();
        if let Some(state) = &shared.failure {
            return state.clone();
        }
        if shared.started {
            CaptureState::Recording
        } else {
            CaptureState::Idle
        }
    }

    fn elapsed(&self) -> f64 {
        0.0
    }

    fn level(&self) -> Live<f32> {
        self.level.clone()
    }

    fn peaks(&self) -> &Peaks {
        &self.peaks
    }
}

#[test]
fn record_countdown_holds_the_microphone_until_zero_and_can_be_canceled() {
    let root = TempRoot::new("record-countdown");
    let mut state = app_with(song_in(&root), &root);
    state.console.record_countdown = true;
    let part = root.path().join("take.part");
    let (backend, shared) = TestBackend::new(part.clone(), root.path().join("take.m4a"));
    state.audio.capture.set_backend(Box::new(backend));
    let mut rt = render(state);
    let tick = |rt: &mut Runtime<AppState>, now| {
        rt.update(|s, tx| {
            app_poll(s, now, tx);
        });
        rt.frame(now);
    };

    rt.click("record-key");
    for (now, seconds) in [(0.0, 3), (1.0, 2), (2.0, 1)] {
        tick(&mut rt, now);
        assert_eq!(rt.state.console.capture.countdown_seconds(), Some(seconds));
        assert!(rt.find("recording-countdown-seconds").is_some());
        assert!(!part.exists(), "no audio is captured during the countdown");
    }
    rt.click("record-key");
    tick(&mut rt, 3.1);
    assert_eq!(rt.state.console.capture, Capture::Armed);
    assert!(
        !shared.lock().unwrap().canceled,
        "the backend had not been started"
    );

    rt.click("record-key");
    tick(&mut rt, 4.0);
    tick(&mut rt, 6.99);
    assert!(!part.exists());
    assert_eq!(rt.state.console.capture.countdown_seconds(), Some(1));
    tick(&mut rt, 7.0);
    assert!(rt.state.console.capture.is_recording());
    assert!(part.exists());
    assert!(rt.find("recording-countdown").is_none());
    cancel_recording(&mut rt.state);
}

#[test]
fn real_record_key_paints_starting_while_backend_start_is_blocked() {
    let root = TempRoot::new("capture-slow-start");
    let song = song_in(&root);
    let mut state = app_with(song, &root);
    let (release, gate) = mpsc::channel();
    let (mut backend, _) =
        TestBackend::new(root.path().join("take.part"), root.path().join("take.m4a"));
    backend.start_gate = Some(gate);
    state.audio.capture.set_backend(Box::new(backend));
    state.console.capture_jobs.async_in_test = true;
    let mut rt = render(state);

    let started_start = Instant::now();
    rt.click("record-key");
    rt.frame(0.0);
    assert!(
        started_start.elapsed() < Duration::from_millis(250),
        "the Start frame waited for the backend"
    );
    assert!(
        rt.find("console-starting").is_some(),
        "Starting paints before the worker returns"
    );
    assert!(matches!(rt.state.console.capture, Capture::Starting { .. }));

    release.send(()).unwrap();
    wait_for_capture(&mut rt, |s| s.console.capture.is_recording());
    cancel_recording(&mut rt.state);
    wait_for_capture(&mut rt, |s| s.audio.capture.available());
    assert_eq!(rt.state.console.capture, Capture::Armed);
}

#[test]
fn quick_capture_records_into_the_section_picked_in_its_menu() {
    let root = TempRoot::new("quick-capture-destination");
    let song = song_in(&root);
    let target = song
        .sections()
        .into_iter()
        .nth(1)
        .expect("second section")
        .id;
    let mut state = app_with(song, &root);
    let (backend, _) =
        TestBackend::new(root.path().join("take.part"), root.path().join("take.m4a"));
    state.audio.capture.set_backend(Box::new(backend));
    let mut rt = render(state);
    rt.click("record-destination-trigger");
    rt.frame(0.0);
    rt.click(&format!("record-destination-{target}"));
    rt.frame(0.0);
    // The picker stores its choice in `record_target` only: the sidebar/sheet selection is
    // untouched, and the plan anchors to the section the user explicitly picked.
    assert_eq!(rt.state.console.record_target, Some(target));
    assert!(
        matches!(rt.state.selection, Selection::Song(id) if id == rt.state.doc.song.as_ref().expect("song").id),
        "picking a record destination must not change the selection"
    );
    rt.click("record-key");
    rt.frame(0.0);
    assert!(
        matches!(&rt.state.console.capture, Capture::Recording { plan, .. } if plan.section == Some(target))
    );
}

#[test]
fn recording_defaults_to_entire_song_without_a_picker_choice() {
    let root = TempRoot::new("record-entire-default");
    let mut state = app_with(song_in(&root), &root);
    assert_eq!(state.console.record_target, None);
    assert_eq!(Console::default().record_target, None);
    let (backend, _shared) =
        TestBackend::new(root.path().join("take.part"), root.path().join("take.m4a"));
    state.audio.capture.set_backend(Box::new(backend));

    assert!(start_recording(&mut state));
    assert!(
        matches!(
            &state.console.capture,
            Capture::Recording { plan, target: None, .. }
                if plan.section.is_none()
                    && plan.section_title == crate::domain::ENTIRE_SONG
        ),
        "a fresh console records the entire song, got {:?}",
        state.console.capture
    );

    // The finished row stores the `None` anchor and the Entire song snapshot.
    assert!(stop_recording(&mut state));
    let song = state.doc.song.as_ref().expect("song");
    let take = song.takes.last().expect("inserted take");
    assert_eq!(take.section, None);
    assert_eq!(take.section_snapshot, crate::domain::ENTIRE_SONG);
    assert!(take.tags.is_empty());
}

#[test]
fn a_selected_sidebar_section_still_records_entire_song_by_default() {
    let root = TempRoot::new("record-entire-selection");
    let mut state = app_with(song_in(&root), &root);
    let (song_id, section) = {
        let song = state.doc.song.as_ref().expect("song");
        (song.id, song.sections()[2].id)
    };
    state.selection = Selection::Section {
        song: song_id,
        section,
    };
    let (backend, _shared) =
        TestBackend::new(root.path().join("take.part"), root.path().join("take.m4a"));
    state.audio.capture.set_backend(Box::new(backend));

    assert!(start_recording(&mut state));
    assert!(
        matches!(
            &state.console.capture,
            Capture::Recording { plan, target: None, .. }
                if plan.section.is_none()
                    && plan.section_title == crate::domain::ENTIRE_SONG
        ),
        "the sidebar selection must not become the record destination"
    );
    // And the armed scene, which selects the Chorus, keeps the same default.
    let mut scene = AppState::default();
    scene_armed(&mut scene);
    assert!(matches!(scene.selection, Selection::Section { .. }));
    assert_eq!(scene.console.record_target, None);
}

#[test]
fn picker_can_choose_a_section_then_entire_song_again() {
    let root = TempRoot::new("picker-entire-again");
    let song = song_in(&root);
    let target = song.sections()[1].id;
    let mut state = app_with(song, &root);
    let (backend, _shared) =
        TestBackend::new(root.path().join("take.part"), root.path().join("take.m4a"));
    state.audio.capture.set_backend(Box::new(backend));
    let selection_before = state.selection;
    let mut rt = render(state);

    rt.click("record-destination-trigger");
    rt.frame(0.0);
    rt.click(&format!("record-destination-{target}"));
    rt.frame(0.0);
    assert_eq!(rt.state.console.record_target, Some(target));
    assert_eq!(rt.state.selection, selection_before);

    rt.click("record-destination-trigger");
    rt.frame(0.0);
    rt.click("record-destination-entire-song");
    rt.frame(0.0);
    assert_eq!(rt.state.console.record_target, None);
    assert_eq!(rt.state.selection, selection_before);

    rt.click("record-key");
    rt.frame(0.0);
    assert!(
        matches!(
            &rt.state.console.capture,
            Capture::Recording { plan, target: None, .. }
                if plan.section.is_none()
                    && plan.section_title == crate::domain::ENTIRE_SONG
        ),
        "choosing Entire song again records song-wide"
    );
}

#[test]
fn assign_take_section_and_tags_change_the_row_and_queue_a_save() {
    let root = TempRoot::new("assign-take-metadata");
    let mut state = app_with(song_in(&root), &root);
    let (take_id, verse) = {
        let song = state.doc.song.as_ref().expect("song");
        (song.takes[0].id, song.sections()[0].id)
    };
    assert!(!state.console.pending_save);

    // Section: re-anchor to the Verse, then back to the entire song.
    assert!(assign_take_section(&mut state, take_id, Some(verse)));
    assert!(state.console.pending_save);
    {
        let take = &state.doc.song.as_ref().expect("song").takes[0];
        assert_eq!(take.section, Some(verse));
        assert_eq!(take.section_snapshot, "Verse 1");
    }
    state.console.pending_save = false;
    assert!(
        !assign_take_section(&mut state, take_id, Some(verse)),
        "re-assigning the current anchor changes nothing"
    );
    assert!(!state.console.pending_save);

    assert!(assign_take_section(&mut state, take_id, None));
    assert!(state.console.pending_save);
    {
        let take = &state.doc.song.as_ref().expect("song").takes[0];
        assert_eq!(take.section, None);
        assert_eq!(take.section_snapshot, crate::domain::ENTIRE_SONG);
    }
    state.console.pending_save = false;
    assert!(!assign_take_section(
        &mut state,
        take_id,
        Some(Uuid::from_u128(999))
    ));
    assert!(!assign_take_section(&mut state, Uuid::from_u128(999), None));
    assert!(!state.console.pending_save);

    // Tags: stored normalized, and only an actual change queues a save.
    assert!(assign_take_tags(
        &mut state,
        take_id,
        vec![
            " #Solo ".to_string(),
            "LIVE".to_string(),
            "solo".to_string(),
            String::new(),
        ]
    ));
    assert!(state.console.pending_save);
    assert_eq!(
        state.doc.song.as_ref().expect("song").takes[0].tags,
        vec!["solo".to_string(), "live".to_string()]
    );
    state.console.pending_save = false;
    assert!(!assign_take_tags(
        &mut state,
        take_id,
        vec!["solo".to_string(), "Live".to_string()]
    ));
    assert!(!state.console.pending_save);
    assert!(!assign_take_tags(
        &mut state,
        Uuid::from_u128(999),
        vec!["x".to_string()]
    ));
    assert!(!state.console.pending_save);
}

#[test]
fn take_info_opens_from_the_row_menu_in_the_root_layer() {
    let root = TempRoot::new("take-info-open");
    let state = app_with(song_in(&root), &root);
    let (first, pinned) = take_ids(&state);
    let mut rt = shell_render(state);

    // The fixture's pinned take already carries `#solo`, shown on its card's row.
    let pinned_tag = rt
        .elements()
        .into_iter()
        .find(|element| element.key.as_deref() == Some(format!("take-tag-{pinned}-solo").as_str()))
        .expect("the pinned take row shows its stored tag");
    assert!(
        pinned_tag.path.contains("pinned-take-card"),
        "the tag chip is in the pinned card: {}",
        pinned_tag.path
    );

    rt.click(&format!("take-menu-{first}"));
    rt.frame(0.0);
    rt.click(&format!("take-info-{first}"));
    rt.frame(0.0);

    assert!(rt.state.console.menu_take.is_none(), "the row menu closed");
    assert!(rt.state.console.take_context.is_none());
    let (take, section, tags_text) = {
        let info = rt
            .state
            .console
            .take_info
            .as_ref()
            .expect("the editor is open");
        (info.take, info.section, info.tags.text.clone())
    };
    assert_eq!(take, first);
    assert_eq!(
        section,
        rt.state.doc.song.as_ref().expect("song").takes[0].section,
        "the staged section starts as the take's stored anchor"
    );
    assert_eq!(tags_text, "", "the first fixture take has no tags to seed");

    for key in [
        "take-info-popover-content",
        "take-info-body",
        "take-info-name",
        "take-info-name-help",
        "take-info-section",
        "take-info-tags",
        "take-info-cancel",
        "take-info-save",
    ] {
        assert!(rt.find(key).is_some(), "take info misses {key}");
    }
    let popover = rt
        .elements()
        .into_iter()
        .find(|element| element.key.as_deref() == Some("take-info-popover-content"))
        .expect("the take-info popover is mounted");
    assert!(
        !popover.path.split('/').any(|segment| segment == "console"),
        "the popover is not a console descendant: {}",
        popover.path
    );
}

#[test]
fn take_info_save_stores_normalised_tags_and_queues_a_save() {
    let root = TempRoot::new("take-info-tags-save");
    let state = app_with(song_in(&root), &root);
    let (first, _) = take_ids(&state);
    let mut rt = shell_render(state);

    rt.update(|s, _| open_take_info(s, first));
    rt.frame(0.0);
    rt.update(|s, _| {
        if let Some(info) = s.console.take_info.as_mut() {
            info.name.text = "  Winter   chorus ".to_string();
            info.tags.text = "#Vocals, solo #vocals".to_string();
        }
    });
    rt.frame(0.0);

    // The preview normalises live, before anything is saved.
    assert!(rt.find("take-info-tag-vocals").is_some(), "preview #vocals");
    assert!(rt.find("take-info-tag-solo").is_some(), "preview #solo");
    assert!(
        rt.state.doc.song.as_ref().expect("song").takes[0]
            .tags
            .is_empty(),
        "nothing is stored yet"
    );

    rt.click("take-info-save");
    rt.frame(0.0);

    assert!(
        rt.state.console.take_info.is_none(),
        "save closes the editor"
    );
    assert_eq!(
        rt.state.doc.song.as_ref().expect("song").takes[0].tags,
        vec!["vocals".to_string(), "solo".to_string()]
    );
    assert_eq!(
        rt.state.doc.song.as_ref().expect("song").takes[0].name,
        Some("Winter chorus".to_string()),
        "the staged name is normalized and saved"
    );
    assert!(rt.find(&format!("take-tag-{first}-vocals")).is_some());
    assert!(rt.find(&format!("take-tag-{first}-solo")).is_some());
    assert!(
        matches!(
            rt.state.save,
            crate::ui::save::SaveMachine::Dirty { attempt: 1, .. }
        ),
        "the save is queued: {:?}",
        rt.state.save
    );
}

#[test]
fn take_info_stages_a_section_until_save_and_can_return_to_entire_song() {
    let root = TempRoot::new("take-info-section-save");
    let state = app_with(song_in(&root), &root);
    let (first, _) = take_ids(&state);
    let verse = state.doc.song.as_ref().expect("song").sections()[0].id;
    let mut rt = shell_render(state);

    rt.update(|s, _| open_take_info(s, first));
    rt.frame(0.0);
    assert_eq!(take_info_section_title(&rt.state), "Chorus");

    rt.click("take-info-section");
    rt.frame(0.0);
    assert!(rt.find("take-info-section-entire").is_some());
    assert!(
        rt.find(&format!("take-info-section-{verse}")).is_some(),
        "every song section is offered"
    );

    rt.click(&format!("take-info-section-{verse}"));
    rt.frame(0.0);
    assert_eq!(
        rt.state.console.take_info.as_ref().expect("open").section,
        Some(verse),
        "the pick is staged"
    );
    assert!(
        !rt.state
            .console
            .take_info
            .as_ref()
            .expect("open")
            .section_open
    );
    assert_eq!(take_info_section_title(&rt.state), "Verse 1");
    assert!(rt.find(&format!("take-info-section-{verse}")).is_none());
    {
        let take = &rt.state.doc.song.as_ref().expect("song").takes[0];
        assert_ne!(take.section, Some(verse), "not saved yet");
        assert_eq!(take.section_snapshot, "Chorus");
    }

    rt.click("take-info-save");
    rt.frame(0.0);
    {
        let take = &rt.state.doc.song.as_ref().expect("song").takes[0];
        assert_eq!(take.section, Some(verse));
        assert_eq!(take.section_snapshot, "Verse 1");
    }

    // Reopen (staged from the stored anchor) and go back to Entire song.
    rt.update(|s, _| open_take_info(s, first));
    rt.frame(0.0);
    assert_eq!(take_info_section_title(&rt.state), "Verse 1");
    rt.click("take-info-section");
    rt.frame(0.0);
    rt.click("take-info-section-entire");
    rt.frame(0.0);
    assert_eq!(
        take_info_section_title(&rt.state),
        crate::domain::ENTIRE_SONG
    );
    rt.click("take-info-save");
    rt.frame(0.0);
    let take = &rt.state.doc.song.as_ref().expect("song").takes[0];
    assert_eq!(take.section, None);
    assert_eq!(take.section_snapshot, crate::domain::ENTIRE_SONG);
}

#[test]
fn take_info_cancel_and_escape_discard_staged_edits() {
    let root = TempRoot::new("take-info-discard");
    let state = app_with(song_in(&root), &root);
    let (first, _) = take_ids(&state);
    let (section, tags) = {
        let take = &state.doc.song.as_ref().expect("song").takes[0];
        (take.section, take.tags.clone())
    };
    let mut rt = shell_render(state);

    // Cancel discards both the tags text and the staged section.
    rt.update(|s, _| open_take_info(s, first));
    rt.frame(0.0);
    rt.update(|s, _| {
        if let Some(info) = s.console.take_info.as_mut() {
            info.tags.text = "junk".to_string();
            info.section = None;
        }
    });
    rt.frame(0.0);
    rt.click("take-info-cancel");
    rt.frame(0.0);
    assert!(rt.state.console.take_info.is_none(), "cancel closes");
    {
        let take = &rt.state.doc.song.as_ref().expect("song").takes[0];
        assert_eq!(take.section, section);
        assert_eq!(take.tags, tags);
    }

    // Escape discards too, and returns focus to the take's row.
    rt.update(|s, _| open_take_info(s, first));
    rt.frame(0.0);
    rt.update(|s, _| {
        if let Some(info) = s.console.take_info.as_mut() {
            info.tags.text = "junk".to_string();
        }
    });
    rt.frame(0.0);
    rt.key(KeyEvent {
        key: Key::Escape,
        mods: Mods::default(),
    });
    rt.frame(0.0);
    assert!(rt.state.console.take_info.is_none(), "Escape closes");
    for _ in 0..60 {
        rt.frame(1.0 / 60.0);
    }
    // Focus returns into the row: the kit's anchor return lands on the row's first
    // enabled control (the play key is disabled for the fixture's missing file, so
    // the ellipsis menu button takes it).
    let focused = rt.presented_focus_key();
    assert!(
        matches!(focused, Some(key) if key == format!("take-{first}") || key == format!("take-menu-{first}")),
        "focus returns to the row/menu, got {focused:?}"
    );
    {
        let take = &rt.state.doc.song.as_ref().expect("song").takes[0];
        assert_eq!(take.section, section);
        assert_eq!(take.tags, tags);
    }
}

#[test]
fn take_row_shows_at_most_four_tags_then_a_plus_count() {
    let root = TempRoot::new("take-row-tags-overflow");
    let mut state = app_with(song_in(&root), &root);
    let id = state.doc.song.as_ref().expect("song").takes[0].id;
    state.doc.song.as_mut().expect("song").takes[0].tags =
        (1..=6).map(|n| format!("tag{n}")).collect();

    let rt = render(state);
    for n in 1..=4 {
        assert!(
            rt.find(&format!("take-tag-{id}-tag{n}")).is_some(),
            "tag{n} chip is shown"
        );
    }
    assert!(rt.find(&format!("take-tag-{id}-tag5")).is_none());
    assert!(rt.find(&format!("take-tag-{id}-more")).is_some());
    let texts: Vec<String> = rt
        .elements()
        .into_iter()
        .filter_map(|element| element.text)
        .collect();
    assert!(texts.iter().any(|text| text == "+2"), "{texts:?}");
}

#[test]
fn pinned_take_sits_above_the_armed_record_controls() {
    let root = TempRoot::new("pinned-layout");
    let state = app_with(song_in(&root), &root);
    assert!(state.doc.song.as_ref().and_then(Song::main_take).is_some());
    let rt = render(state);

    let ([_, card_y, _, card_h], _) = rt
        .presented("pinned-take-card")
        .expect("the pinned take card is mounted");
    let card_bottom = card_y + card_h;
    for key in ["record-destination-trigger", "record-key"] {
        let ([_, y, _, _], _) = rt
            .presented(key)
            .unwrap_or_else(|| panic!("{key} is mounted in the armed console"));
        assert!(
            y > card_bottom,
            "{key} starts at {y}, below the pinned take card ending at {card_bottom}"
        );
    }
}

#[test]
fn record_controls_live_in_the_footer_sheets_or_nowhere_by_state() {
    let root = TempRoot::new("footer-record-controls");

    let mut armed = AppState::default();
    armed.console.store = Some(Store::with_root(root.path()));
    scene_armed(&mut armed);

    let mut failed = app_with(song_in(&root), &root);
    failed.console.capture = Capture::Failed {
        error: AppError {
            kind: ErrorKind::MicDenied,
            detail: String::new(),
        },
        interrupted: false,
    };

    let mut recording = AppState::default();
    recording.console.store = Some(Store::with_root(root.path()));
    scene_recording(&mut recording);

    let mut review = AppState::default();
    review.console.store = Some(Store::with_root(root.path()));
    scene_review(&mut review);

    let mut fresh = AppState::default();
    fresh.console.store = Some(Store::with_root(root.path()));
    scene_review_fresh(&mut fresh);

    // (scene, state, the record destination is shown only while Armed/Failed)
    let cases = [
        ("armed", armed, true),
        ("failed", failed, true),
        ("recording", recording, false),
        ("review", review, false),
        ("fresh-review", fresh, false),
    ];
    for (scene, state, expect_destination) in cases {
        let rt = render(state);
        let in_footer = |key: &str| {
            rt.elements()
                .into_iter()
                .find(|element| element.key.as_deref() == Some(key))
                .is_some_and(|element| {
                    element
                        .path
                        .split('/')
                        .any(|segment| segment == "console-footer")
                })
        };
        let in_recording_sheet = |key: &str| {
            rt.elements()
                .into_iter()
                .find(|element| element.key.as_deref() == Some(key))
                .is_some_and(|element| {
                    element
                        .path
                        .split('/')
                        .any(|segment| segment == "recording-sheet")
                })
        };

        // Exactly one record/stop key outside review, and none in it: the footer owns it while
        // Armed/Failed, the recording sheet owns Stop while recording, and a review sheet is
        // the bottom surface with no footer (no record key, no chips) under it.
        let review_state = matches!(scene, "review" | "fresh-review");
        let record_keys: Vec<_> = rt
            .elements()
            .into_iter()
            .filter(|element| element.key.as_deref() == Some("record-key"))
            .collect();
        assert_eq!(
            record_keys.len(),
            if review_state { 0 } else { 1 },
            "{scene} mounts one record key outside review and none inside it"
        );
        if scene == "recording" {
            assert!(
                rt.find("recording-sheet").is_some(),
                "{scene} mounts the recording sheet"
            );
            assert!(
                in_recording_sheet("record-key"),
                "{scene} Stop key is a recording-sheet descendant: {}",
                record_keys[0].path
            );
            assert!(
                !in_footer("record-key"),
                "{scene} Stop key is not in the footer below the sheet"
            );
        } else if !review_state {
            assert!(
                in_footer("record-key"),
                "{scene} record key is a console-footer descendant: {}",
                record_keys[0].path
            );
        }
        if review_state {
            assert!(
                rt.find("review-sheet").is_some(),
                "{scene} mounts the review sheet"
            );
            assert!(
                rt.find("console-footer").is_none(),
                "{scene} mounts no footer under the review sheet"
            );
            for key in ["console-input", "console-metronome"] {
                assert!(rt.find(key).is_none(), "{scene} shows no {key} in review");
            }
            assert!(
                rt.find("pinned-take-card").is_some(),
                "{scene} keeps the pinned take visible above the review sheet"
            );
        } else {
            assert!(in_footer("console-footer"), "{scene} footer is mounted");
            // The footer still carries the Input & Mix and Metronome chips.
            for key in ["console-input", "console-metronome"] {
                assert!(in_footer(key), "{scene} {key} is in the console footer");
            }
        }
        if scene == "recording" {
            assert!(
                rt.find("pinned-take-card").is_some(),
                "{scene} keeps the pinned take visible above the recording sheet"
            );
        }

        // Below the take list (and the pinned card, when one is shown), above the chip row.
        let ([_, list_y, _, list_h], _) = rt
            .presented("take-list")
            .unwrap_or_else(|| panic!("{scene} take list is mounted"));
        if let Some(([_, record_y, _, record_h], _)) = rt.presented("record-key") {
            let record_bottom = record_y + record_h;
            assert!(
                record_y > list_y + list_h,
                "{scene} record key at {record_y} sits below the take list ending at {}",
                list_y + list_h
            );
            if let Some(([_, pinned_y, _, pinned_h], _)) = rt.presented("pinned-take-card") {
                assert!(
                    record_y > pinned_y + pinned_h,
                    "{scene} record key sits below the pinned take card"
                );
            }

            // Above the chip row.
            for key in ["console-input", "console-metronome"] {
                let ([_, chip_y, _, _], _) = rt
                    .presented(key)
                    .unwrap_or_else(|| panic!("{scene} {key} is mounted"));
                assert!(
                    record_bottom <= chip_y + 1.0,
                    "{scene} record key ({record_y}..{record_bottom}) sits above {key} at {chip_y}"
                );
            }
        }

        // The destination rides in the footer (Armed/Failed only), above the record key.
        if expect_destination {
            let ([_, record_y, _, _], _) = rt
                .presented("record-key")
                .expect("the record key is presented where a destination shows");
            assert!(
                in_footer("record-destination-trigger"),
                "{scene} record destination is a console-footer descendant"
            );
            let key_el = rt
                .elements()
                .into_iter()
                .find(|element| element.key.as_deref() == Some("record-destination-trigger"))
                .expect("the record destination is mounted");
            assert!(
                key_el
                    .path
                    .split('/')
                    .any(|segment| segment == "console-footer"),
                "{scene} destination path is under the footer: {}",
                key_el.path
            );
            let ([_, dest_y, _, dest_h], _) = rt
                .presented("record-destination-trigger")
                .expect("the record destination is presented");
            assert!(
                dest_y > list_y + list_h,
                "{scene} destination at {dest_y} sits below the take list"
            );
            assert!(
                dest_y + dest_h <= record_y + 1.0,
                "{scene} destination ({}..{}) sits above the record key at {record_y}",
                dest_y,
                dest_y + dest_h
            );
            if let Some(([_, pinned_y, _, pinned_h], _)) = rt.presented("pinned-take-card") {
                assert!(
                    dest_y > pinned_y + pinned_h,
                    "{scene} destination sits below the pinned take card"
                );
            }
        } else {
            assert!(
                rt.find("record-destination-trigger").is_none(),
                "{scene} shows no record destination outside Armed/Failed"
            );
        }
    }
}

#[test]
fn footer_keeps_bottom_clearance_under_the_record_section() {
    let root = TempRoot::new("footer-bottom-clearance");
    let state = app_with(song_in(&root), &root);
    let rt = render(state);
    let ([_, console_y, _, console_h], _) = rt.presented("console").expect("the console mounts");
    let ([_, chip_y, _, chip_h], _) = rt
        .presented("console-input")
        .expect("the footer chips mount");
    assert_eq!(
        console_y + console_h - (chip_y + chip_h),
        crate::theme::space::S3,
        "the footer pads its bottom edge, not the record button"
    );
}

#[test]
fn console_header_names_only_the_takes_inspector() {
    let root = TempRoot::new("console-header");
    let state = app_with(song_in(&root), &root);
    let song_name = state.doc.song.as_ref().expect("fixture song").name.clone();
    let rt = render(state);

    let header = rt
        .elements()
        .into_iter()
        .find(|element| element.key.as_deref() == Some("console-header"))
        .expect("the console header is mounted");
    let prefix = format!("{}/", header.path);
    let texts: Vec<String> = rt
        .elements()
        .into_iter()
        .filter(|element| element.path.starts_with(&prefix))
        .filter_map(|element| element.text)
        .collect();
    assert_eq!(
        texts,
        vec!["Takes".to_string()],
        "the header shows only the Takes title"
    );
    assert!(
        !texts.iter().any(|text| text.contains(&song_name)),
        "the header must not repeat the song name: {texts:?}"
    );
}

#[test]
fn real_record_key_paints_finishing_while_finalization_is_blocked() {
    for cancel in [false, true] {
        let root = TempRoot::new("capture-slow-stop");
        let song = song_in(&root);
        let owner = song.id;
        let mut state = app_with(song, &root);
        let target = root.path().join("take.m4a");
        let (release, gate) = mpsc::channel();
        let (mut backend, _) = TestBackend::new(root.path().join("take.part"), target.clone());
        backend.stop_gate = Some(gate);
        state.audio.capture.set_backend(Box::new(backend));
        state.console.capture_jobs.async_in_test = true;
        let mut rt = render(state);

        rt.click("record-key");
        wait_for_capture(&mut rt, |s| s.console.capture.is_recording());
        rt.frame(0.0);
        let started_stop = Instant::now();
        rt.click("record-key");
        rt.frame(0.0);
        // The gated backend needs the full two seconds. A frame budget is 17 ms; 250 ms leaves
        // room for a cold debug render while still proving the frame never waits for finalise.
        assert!(
            started_stop.elapsed() < Duration::from_millis(250),
            "the Stop frame waited for the backend"
        );
        assert!(
            rt.find("console-finishing").is_some(),
            "Finishing paints before the worker returns"
        );
        assert!(
            matches!(&rt.state.console.capture, Capture::Finishing { plan, .. } if plan.song == owner)
        );

        if cancel {
            // The footer's record key reads "Cancel recording" while Finishing; it is
            // the one cancel path now that the busy card carries no key of its own.
            rt.click("record-key");
            assert_eq!(rt.state.console.capture, Capture::Armed);
            // Retrying before the same backend is back must not reuse the output path.
            rt.click("record-key");
            assert_eq!(rt.state.console.capture, Capture::Armed);
        }
        release.send(()).unwrap();
        wait_for_capture(&mut rt, |s| s.audio.capture.available());
        let take_count = rt.state.doc.song.as_ref().unwrap().takes.len();
        if cancel {
            assert_eq!(take_count, 2);
            assert_eq!(rt.state.console.capture, Capture::Armed);
            assert!(!target.exists(), "a late canceled take must be removed");
        } else {
            assert_eq!(take_count, 3);
            assert!(rt.state.console.reviewing().is_some());
            assert!(target.is_file());
        }
    }
}

fn wait_for_capture(rt: &mut Runtime<AppState>, ready: impl Fn(&AppState) -> bool) {
    let deadline = Instant::now() + Duration::from_secs(2);
    while !ready(&rt.state) {
        rt.update_if(|s, tx| super::app_poll(s, 0.0, tx));
        rt.frame(0.0);
        assert!(Instant::now() < deadline, "capture task did not finish");
        std::thread::yield_now();
    }
}

#[test]
fn recording_view_binds_the_installed_backends_live_trace() {
    let root = TempRoot::new("live-trace");
    let song = song_in(&root);
    let mut state = app_with(song, &root);
    state.console.capture = started(1);

    // Install a backend the way the app does, then publish to its trace as capture would.
    let (backend, _shared) = TestBackend::new(
        root.path().join("part"),
        root.path().join("Takes").join("Take_3.m4a"),
    );
    state.audio.capture.set_backend(Box::new(backend));
    state.audio.capture.peaks().push_samples(
        &[0.6; crate::audio::waveform::BUCKET_FRAMES],
        1,
        crate::audio::capture::DEFAULT_RATE,
    );

    let bound = super::view::live_peaks(&state);
    assert_eq!(
        bound.snapshot(),
        state.audio.capture.peaks().snapshot(),
        "the recording view must read the installed backend's trace"
    );
    assert_eq!(
        bound.revision().get(),
        state.audio.capture.peaks().revision().get(),
        "the view must repaint on the backend's live revisions"
    );
    assert!(
        !bound.is_empty(),
        "the installed backend's bars reach the view"
    );

    let rt = render(state);
    assert!(
        rt.find("live-waveform").is_some(),
        "the recording view mounts the waveform it binds"
    );
}

#[test]
fn cancel_discards_the_partial_and_keeps_prior_takes() {
    let root = TempRoot::new("cancel");
    let song = song_in(&root);
    let mut state = app_with(song, &root);
    let part = root.path().join("part").join("recording.part");
    let target = root.path().join("Takes").join("Take_3.m4a");
    let (backend, shared) = TestBackend::new(part.clone(), target);
    state.audio.capture.set_backend(Box::new(backend));

    // A take from earlier must survive the cancelled one.
    let prior = root.path().join("Takes").join("Take_1.m4a");
    std::fs::create_dir_all(prior.parent().unwrap()).unwrap();
    std::fs::write(&prior, b"prior audio").unwrap();

    start_recording(&mut state);
    assert!(
        state.console.capture.is_recording(),
        "the fake backend started"
    );
    assert!(part.is_file(), "the in-flight file exists");

    cancel_recording(&mut state);
    assert_eq!(state.console.capture, Capture::Armed);
    assert!(shared.lock().unwrap().canceled, "the backend was cancelled");
    assert!(!part.exists(), "the partial is discarded");
    assert!(prior.is_file(), "the prior take is untouched");
    assert_eq!(std::fs::read(&prior).unwrap(), b"prior audio".to_vec());
    assert!(
        state
            .doc
            .song
            .as_ref()
            .is_some_and(|song| song.takes.len() == 2),
        "no row was added for the cancelled take"
    );
}

#[test]
fn failed_start_keeps_prior_takes_and_shows_the_inline_error() {
    let root = TempRoot::new("failed");
    let song = song_in(&root);
    let mut state = app_with(song, &root);
    let (mut backend, _shared) = TestBackend::new(root.path().join("p"), root.path().join("T"));
    backend.permission = MicPermission::Denied;
    state.audio.capture.set_backend(Box::new(backend));

    start_recording(&mut state);
    assert!(matches!(
        &state.console.capture,
        Capture::Failed { error, interrupted: false } if error.kind == ErrorKind::MicDenied
    ));
    assert_eq!(
        state.doc.song.as_ref().map(|song| song.takes.len()),
        Some(2),
        "prior takes are untouched"
    );
}

#[test]
fn poll_ticks_the_timecode_and_catches_an_interruption() {
    let root = TempRoot::new("poll");
    let song = song_in(&root);
    let mut state = app_with(song, &root);
    let (backend, shared) = TestBackend::new(root.path().join("part"), root.path().join("take"));
    state.audio.capture.set_backend(Box::new(backend));
    state.console.capture = started(1);
    shared.lock().unwrap().started = true;

    assert!(!poll(&mut state, 0.0), "a timecode tick is live-only");
    assert_eq!(&*state.console.elapsed_text.get(), "0:00");

    shared.lock().unwrap().failure = Some(CaptureState::Interrupted("device lost".to_string()));
    assert!(poll(&mut state, 0.0), "an interruption must repaint");
    assert!(matches!(
        &state.console.capture,
        Capture::Failed {
            interrupted: true,
            ..
        }
    ));
}

#[test]
fn recording_pauses_playback() {
    // The effect order is the contract: pause before the permission gate can start capture.
    let effects = machine::step(
        &mut Capture::Armed,
        Event::RecordPressed {
            attempt: 1,
            plan: plan(),
        },
    );
    assert_eq!(effects.first(), Some(&Effect::PausePlayback));
    assert!(matches!(
        effects.get(1),
        Some(Effect::CheckPermission { .. })
    ));

    // And through a real playback handle where the test host can open one.
    let root = TempRoot::new("pause");
    let wav = root.path().join("take.wav");
    if write_wav(&wav, 0.2).is_ok() {
        let mut playback = Playback::new();
        if playback.audition(&wav, (0.0, 0.0)).is_ok() {
            assert_eq!(playback.state(), PlaybackState::Playing);
            playback.pause();
            assert_eq!(playback.state(), PlaybackState::Paused);
        }
    }
}

// --- playback wiring (issue #22) -------------------------------------------

/// A song whose two fixture takes both point at decodable WAVs under the temp store.
fn state_with_wavs(root: &TempRoot) -> AppState {
    let mut state = app_with(song_in(root), root);
    let store = state.console.store().expect("temp store");
    let song_id = state.doc.song.as_ref().expect("song").id;
    let takes = &mut state.doc.song.as_mut().expect("song").takes;
    for (index, take) in takes.iter_mut().enumerate() {
        let file = format!("Takes/Take_{}.wav", index + 1);
        take.file = file.clone();
        take.trim_start = 0.0;
        take.trim_end = 0.0;
        let path = store.take_path(song_id, &file);
        std::fs::create_dir_all(path.parent().expect("take folder")).expect("take folder");
        write_wav(&path, 2.0).expect("wav fixture");
    }
    state
}

fn take_ids(state: &AppState) -> (crate::domain::TakeId, crate::domain::TakeId) {
    let song = state.doc.song.as_ref().expect("song");
    (song.takes[0].id, song.takes[1].id)
}

#[test]
fn play_take_selects_the_row_it_starts() {
    let root = TempRoot::new("play-select");
    let mut state = state_with_wavs(&root);
    let (first, _) = take_ids(&state);
    assert_eq!(state.console.selected_take, None);

    play_take(&mut state, first);
    assert_eq!(state.console.selected_take, Some(first));
    assert_eq!(state.audio.playback.state(), PlaybackState::Playing);
    state.audio.playback.stop();
}

#[test]
fn toggle_transport_falls_back_selected_then_main_then_earliest() {
    let root = TempRoot::new("play-fallback");
    let mut state = state_with_wavs(&root);
    let (first, main) = take_ids(&state);
    assert_eq!(
        state.doc.song.as_ref().and_then(|song| song.main_take),
        Some(main)
    );

    // No selection: the song's main take.
    crate::actions::toggle_transport(&mut state);
    assert_eq!(state.console.selected_take, Some(main));
    assert_eq!(state.audio.playback.state(), PlaybackState::Playing);
    state.audio.playback.stop();

    // A real selection wins over the main take.
    state.console.selected_take = Some(first);
    crate::actions::toggle_transport(&mut state);
    assert_eq!(state.console.selected_take, Some(first));
    assert_eq!(state.audio.playback.state(), PlaybackState::Playing);
    state.audio.playback.stop();

    // A stale selection and no main take leave the earliest row.
    state.console.selected_take = Some(Uuid::nil());
    state.doc.song.as_mut().expect("song").main_take = None;
    crate::actions::toggle_transport(&mut state);
    assert_eq!(state.console.selected_take, Some(first));
    assert_eq!(state.audio.playback.state(), PlaybackState::Playing);
    state.audio.playback.stop();
}

#[test]
fn playback_errors_map_to_distinct_kinds() {
    use crate::audio::playback::PlaybackError;

    assert_eq!(
        super::actions::playback_error_kind(&PlaybackError::Missing(PathBuf::from("gone.m4a"))),
        ErrorKind::MissingFile
    );
    assert_eq!(
        super::actions::playback_error_kind(&PlaybackError::Decode("bad data".into())),
        ErrorKind::DecodeFailed
    );
    assert_eq!(
        super::actions::playback_error_kind(&PlaybackError::Open("no device".into())),
        ErrorKind::AudioOpen
    );
    assert_eq!(
        super::actions::playback_error_kind(&PlaybackError::Bounds("inverted".into())),
        ErrorKind::PlaybackBounds
    );
}

#[test]
fn menu_play_selects_the_take_it_starts() {
    let root = TempRoot::new("menu-play");
    let state = state_with_wavs(&root);
    let (first, _) = take_ids(&state);
    let mut rt = render(state);

    rt.click(&format!("take-menu-{first}"));
    rt.frame(0.0);
    rt.click(&format!("take-play-{first}"));
    rt.frame(0.0);
    assert_eq!(rt.state.console.selected_take, Some(first));
    assert_eq!(rt.state.audio.playback.state(), PlaybackState::Playing);
}

#[test]
fn a_failed_audition_is_rendered_in_the_console() {
    let mut state = AppState::default();
    let err = state
        .audio
        .playback
        .audition(Path::new("/nonexistent-take.m4a"), (0.0, 0.0))
        .expect_err("missing audio must fail");
    assert_eq!(
        super::actions::playback_error_kind(&err),
        ErrorKind::MissingFile
    );
    assert!(matches!(
        state.audio.playback.state(),
        PlaybackState::Failed(_)
    ));

    let rt = render(state);
    assert!(
        rt.find("playback-failure").is_some(),
        "the failure is shown"
    );
}

#[test]
fn app_poll_arms_a_wake_while_playing_and_clears_it_when_idle() {
    let root = TempRoot::new("play-wake");
    let mut state = state_with_wavs(&root);
    let (first, _) = take_ids(&state);
    play_take(&mut state, first);
    assert_eq!(state.audio.playback.state(), PlaybackState::Playing);

    let mut rt = render(state);
    rt.update(|s, tx| {
        super::app_poll(s, 0.0, tx);
    });
    rt.frame(0.0);
    assert!(
        rt.wake_deadline().is_some(),
        "a playing take keeps a 250 ms tick armed"
    );

    rt.update(|s, tx| {
        s.audio.playback.stop();
        super::app_poll(s, 0.0, tx);
    });
    rt.frame(0.0);
    assert!(
        rt.wake_deadline().is_none(),
        "an idle transport must let the loop rest"
    );
}

#[test]
fn app_errors_map_to_the_shipped_callouts() {
    let (denied, interrupted) = app_error(&CaptureError::Denied);
    assert_eq!(denied.kind, ErrorKind::MicDenied);
    assert!(!interrupted);
    let (interrupted_error, warning) = app_error(&CaptureError::Interrupted("unplugged".into()));
    assert_eq!(interrupted_error.kind, ErrorKind::MicInUse);
    assert!(warning);
    let (disk, _) = app_error(&CaptureError::Write {
        kind: crate::audio::capture::WriteFailure::DiskFull,
        detail: "OSStatus -34".into(),
    });
    assert_eq!(disk.kind, ErrorKind::DiskFull);
    let (encode, _) = app_error(&CaptureError::Write {
        kind: crate::audio::capture::WriteFailure::Encode,
        detail: "OSStatus -1".into(),
    });
    assert_eq!(encode.kind, ErrorKind::CaptureEncode);
    let (overflow, _) = app_error(&CaptureError::Write {
        kind: crate::audio::capture::WriteFailure::Overflow,
        detail: "buffer full".into(),
    });
    assert_eq!(overflow.kind, ErrorKind::CaptureOverflow);
    let (busy, _) = app_error(&CaptureError::Failed("device is in use".into()));
    assert_eq!(busy.kind, ErrorKind::MicInUse);
}

#[test]
fn bpm_commits_clamped_and_never_reuses_a_bad_draft() {
    let root = TempRoot::new("bpm");
    let song = song_in(&root);
    let mut state = app_with(song, &root);

    state.console.bpm_edit.text = "500".to_string();
    commit_bpm(&mut state);
    assert_eq!(state.doc.song.as_ref().and_then(|song| song.bpm), Some(240));
    assert_eq!(state.console.bpm_edit.text, "240");

    state.console.bpm_edit.text = "20".to_string();
    commit_bpm(&mut state);
    assert_eq!(state.doc.song.as_ref().and_then(|song| song.bpm), Some(40));

    state.console.bpm_edit.text = "tempo".to_string();
    commit_bpm(&mut state);
    assert_eq!(
        state.doc.song.as_ref().and_then(|song| song.bpm),
        Some(40),
        "garbage falls back to the song's tempo instead of a wild value"
    );

    nudge_bpm(&mut state, 1);
    assert_eq!(state.doc.song.as_ref().and_then(|song| song.bpm), Some(41));
}

#[test]
fn take_files_use_the_shipped_whole_second_name() {
    assert_eq!(
        take_file(3, "2026-12-08T10:00:00.123456789Z"),
        "Takes/Take_3_2026-12-08T10-00-00.m4a"
    );
}

#[test]
fn a_row_click_cannot_interrupt_a_recording() {
    let root = TempRoot::new("row-click");
    let song = song_in(&root);
    let take = song.takes[0].id;
    let mut state = app_with(song, &root);
    state.console.capture = started(1);
    open_review(&mut state, take);
    assert!(
        state.console.capture.is_recording(),
        "the recording owns the console"
    );
    assert!(state.console.reviewing().is_none());
}

#[test]
fn record_key_without_a_song_is_disabled_and_explains_why() {
    let mut state = AppState::default();
    assert!(state.doc.song.is_none());
    assert!(
        !start_recording(&mut state),
        "nothing starts without a song"
    );
    assert_eq!(state.console.capture, Capture::Armed);

    // #51: disabled in the a11y tree, with the reason as its description — not inert-but-enabled.
    let mut rt = render(AppState::default());
    let tree = rt.accessibility_json();
    let key = a11y_node(&tree, "record-key").expect("the record key is in the tree");
    assert_eq!(key["role"], "button");
    assert_eq!(key["name"], crate::copy::RECORD_TAKE);
    assert!(
        a11y_states(key).contains(&"disabled"),
        "the a11y tree reports the key disabled"
    );
    assert_eq!(key["description"], crate::copy::RECORD_NO_SONG_HELP);

    rt.click("record-key");
    rt.frame(0.0);
    assert_eq!(
        rt.state.console.capture,
        Capture::Armed,
        "a disabled key cannot start anything"
    );
}

/// The record key's ⌘R hint is two physical keycaps in the button's ink — on Record take
/// and on Stop recording (the danger button) alike — announced as one `⌘ R` group.
#[test]
fn record_key_shows_cmd_r_as_two_keycaps() {
    let root = TempRoot::new("record-keycaps");

    let assert_caps = |state: AppState| {
        let rt = render(state);
        assert!(
            rt.find("record-key-shortcut").is_some(),
            "the ⌘R keycaps mount on the record key"
        );
        let caps: Vec<[f32; 4]> = ["key0", "key1"]
            .map(|key| {
                rt.elements()
                    .into_iter()
                    .find(|e| {
                        e.key.as_deref() == Some(key)
                            && e.path.split('/').any(|s| s == "record-key-shortcut")
                    })
                    .unwrap_or_else(|| panic!("{key} is laid out"))
                    .rect
            })
            .into_iter()
            .collect();
        for cap in &caps {
            assert!((cap[3] - 20.0).abs() < 0.5, "cap height: {cap:?}");
            assert!(cap[2] >= 19.5, "cap width: {cap:?}");
        }
        let gap = caps[1][0] - (caps[0][0] + caps[0][2]);
        assert!((gap - 5.0).abs() < 1.0, "cap gap: {gap}");

        let tree = rt.accessibility_json();
        let mut nodes = Vec::new();
        a11y_walk(&tree, &mut nodes);
        assert!(
            nodes
                .iter()
                .any(|node| node["role"] == "group" && node["name"] == "⌘ R"),
            "the caps are one ⌘ R group for assistive tech"
        );
    };

    // Armed: the near-black Record take button.
    assert_caps(app_with(song_in(&root), &root));
    // Recording: the red Stop recording button carries the same caps.
    let mut recording = app_with(song_in(&root), &root);
    recording.console.capture = started(1);
    assert_caps(recording);
}

#[test]
fn mic_denied_record_key_is_the_single_retry_path() {
    let root = TempRoot::new("mic-retry");
    let song = song_in(&root);
    let mut state = app_with(song, &root);
    // Permission would now be granted (the user fixed it in System Settings); the retry outcome
    // must differ from the original denied attempt.
    let (backend, _shared) = TestBackend::new(root.path().join("p"), root.path().join("T"));
    state.audio.capture.set_backend(Box::new(backend));
    state.console.capture = Capture::Failed {
        error: AppError {
            kind: ErrorKind::MicDenied,
            detail: String::new(),
        },
        interrupted: false,
    };
    let mut rt = render(state);

    // #51: no duplicate "Try again" beside the failure card; the key itself retries, labelled
    // and described as such, and enabled.
    assert!(
        rt.find("record-retry").is_none(),
        "the failure card's duplicate retry is gone"
    );
    assert!(rt.find("mic-open-settings").is_some());
    let tree = rt.accessibility_json();
    let key = a11y_node(&tree, "record-key").expect("the record key is in the tree");
    assert_eq!(key["name"], crate::copy::RECORD_RETRY);
    assert_eq!(key["description"], crate::copy::RECORD_MIC_BLOCKED_HELP);
    assert!(
        !a11y_states(key).contains(&"disabled"),
        "the retry key is enabled"
    );

    rt.click("record-key");
    rt.frame(0.0);
    assert!(
        rt.state.console.capture.is_recording(),
        "the retry starts the take once permission is granted"
    );
}

/// A song open in review, its draft changed iff `changed` (#51 guard tests).
fn review_state(root: &TempRoot, changed: bool) -> AppState {
    let song = song_in(root);
    let mut state = app_with(song.clone(), root);
    let (backend, _shared) = TestBackend::new(root.path().join("p"), root.path().join("T"));
    state.audio.capture.set_backend(Box::new(backend));
    let take = song.takes[0].clone();
    let mut review = Review::new(take.id, 0.0, take.duration, take.duration, vec![0.5; 160]);
    if changed {
        review.draft_start = take.duration / 2.0;
    }
    state.console.capture = Capture::Review(review);
    state
}

#[test]
fn recording_over_an_unsaved_trim_draft_asks_first() {
    let root = TempRoot::new("record-over-draft");
    let mut state = review_state(&root, true);
    let before = state.console.capture.clone();

    // #51: pressing record must not silently discard the draft — it raises the shared confirm.
    assert!(
        !start_recording(&mut state),
        "a changed draft is never discarded silently"
    );
    assert_eq!(state.console.capture, before, "the review is untouched");
    assert!(
        state
            .overlays
            .is_open(crate::ui::overlays::OverlayKey::ConfirmRecordOverDraft),
        "the discard confirm is raised"
    );

    // Cancelling (the shared confirm's Cancel only closes) leaves review and draft untouched.
    state.overlays.close();
    assert_eq!(state.console.capture, before);

    // Accepting discards the draft and starts the take.
    state
        .overlays
        .open(crate::ui::overlays::OverlayKey::ConfirmRecordOverDraft);
    confirm_record_over_draft(&mut state, &mut rune::Tx::default());
    assert!(
        state.console.capture.is_recording(),
        "the accepted confirm starts the take"
    );
}

#[test]
fn cancelling_the_discard_confirm_leaves_the_draft_untouched() {
    let root = TempRoot::new("discard-cancel");
    let state = review_state(&root, true);
    let Capture::Review(before) = state.console.capture.clone() else {
        panic!("fixture opens a review");
    };
    let mut rt = shell_render(state);

    // A review sheet is the bottom surface: no footer record key announces the cost any more,
    // so the guard is exercised through the same verb ⌘R calls (`start_recording`).
    assert!(
        rt.find("record-key").is_none(),
        "review mounts no record key"
    );
    rt.update(|s, _| {
        assert!(
            !start_recording(s),
            "a changed draft is never discarded silently"
        );
    });
    rt.frame(0.0);
    assert!(
        rt.find("confirm-record-over-draft-dialog").is_some(),
        "pressing record asks first"
    );
    assert!(
        matches!(rt.state.console.capture, Capture::Review(_)),
        "still in review while the question is up"
    );

    rt.click("confirm-record-over-draft-cancel");
    rt.frame(0.0);
    assert!(rt.find("confirm-record-over-draft-dialog").is_none());
    assert_eq!(
        rt.state.console.capture,
        Capture::Review(before),
        "cancelling leaves the review and its draft untouched"
    );

    // Asking again and accepting really does start the new take.
    rt.update(|s, _| {
        assert!(!start_recording(s));
    });
    rt.frame(0.0);
    rt.click("confirm-record-over-draft-accept");
    rt.frame(0.0);
    assert!(
        rt.state.console.capture.is_recording(),
        "the accepted confirm starts the take"
    );
}

#[test]
fn recording_from_an_unchanged_review_starts_immediately() {
    let root = TempRoot::new("record-unchanged-review");
    let mut state = review_state(&root, false);
    assert!(
        start_recording(&mut state),
        "an unchanged review has no draft to lose"
    );
    assert!(state.console.capture.is_recording());
    assert_eq!(state.overlays.open, None, "no confirm is raised");
}

// --- fresh review -----------------------------------------------------------

/// A song recorded through the fake backend and stopped into its fresh review, with the song
/// created in the temp store so the delete worker's save has somewhere to land.
fn recorded_fresh_state(root: &TempRoot) -> AppState {
    let mut state = app_with(song_in(root), root);
    let store = state.console.store().expect("temp store");
    store
        .create(state.doc.song.as_ref().expect("song"))
        .expect("seed song");
    let (backend, _shared) =
        TestBackend::new(root.path().join("take.part"), root.path().join("take.m4a"));
    state.audio.capture.set_backend(Box::new(backend));
    assert!(start_recording(&mut state), "the fake take starts");
    assert!(
        stop_recording(&mut state),
        "the fake take stops into review"
    );
    assert!(
        state.console.reviewing().is_some_and(|review| review.fresh),
        "stopping opens a fresh review, got {:?}",
        state.console.capture
    );
    state
}

#[test]
fn fresh_done_commits_the_draft_trim_and_reveals_the_row() {
    let root = TempRoot::new("fresh-done");
    let state = recorded_fresh_state(&root);
    let fresh_id = state.console.reviewing().expect("fresh review").take_id;
    let main_before = state
        .doc
        .song
        .as_ref()
        .and_then(Song::main_take)
        .map(|take| (take.id, take.trim_start, take.trim_end));
    let mut rt = render(state);

    // While the sheet is open the fresh row is hidden, the pinned card stays, and the only
    // decisions are Try again / Done — no Save as Take, Revert or Trash.
    assert!(
        rt.find(&format!("take-{fresh_id}")).is_none(),
        "fresh row hidden"
    );
    assert!(rt.find("pinned-take-card").is_some(), "pinned card stays");
    assert!(rt.find("review-try-again").is_some());
    assert!(rt.find("review-done").is_some());
    for key in ["review-save", "review-revert", "review-trash"] {
        assert!(rt.find(key).is_none(), "fresh review shows no {key}");
    }

    // The fresh title is the take number only (the section tag carries the section), and the
    // two decisions share the row equally.
    let fresh_number = rt
        .state
        .doc
        .song
        .as_ref()
        .and_then(|song| song.takes.iter().find(|take| take.id == fresh_id))
        .map(|take| take.number)
        .expect("the fresh row");
    let texts: Vec<String> = rt
        .elements()
        .into_iter()
        .filter_map(|element| element.text)
        .collect();
    assert!(
        texts
            .iter()
            .any(|text| text == &format!("Take {fresh_number}")),
        "fresh title is Take {fresh_number} without the section: {texts:?}"
    );
    let ([_, _, try_w, _], _) = rt
        .presented("review-try-again")
        .expect("Try again is presented");
    let ([_, _, done_w, _], _) = rt.presented("review-done").expect("Done is presented");
    assert!(
        (try_w - done_w).abs() < 1.0,
        "Try again ({try_w} pt) and Done ({done_w} pt) are equal width"
    );

    // Done is enabled even when the trim changed, and commits the draft to the row itself.
    rt.update(|s, _| change_trim(s, 0.5, 1.5));
    rt.frame(0.0);
    rt.click("review-done");
    rt.frame(0.0);

    assert_eq!(
        rt.state.console.capture,
        Capture::Armed,
        "Done closes the sheet"
    );
    let song = rt.state.doc.song.as_ref().expect("song");
    let take = song
        .takes
        .iter()
        .find(|take| take.id == fresh_id)
        .expect("the fresh row stays");
    assert_eq!(take.trim_start, 0.5, "the draft start is committed");
    assert_eq!(take.trim_end, 1.5, "the draft end is committed");
    assert_eq!(
        song.main_take()
            .map(|take| (take.id, take.trim_start, take.trim_end)),
        main_before,
        "the main/pinned take is unchanged"
    );
    assert!(rt.state.console.pending_save, "the commit queues a save");
    assert!(
        rt.find(&format!("take-{fresh_id}")).is_some(),
        "Done reveals the row in the takes list"
    );
}

#[test]
fn fresh_review_pencil_renames_the_take_and_done_keeps_it() {
    let root = TempRoot::new("fresh-rename");
    let state = recorded_fresh_state(&root);
    let fresh_id = state.console.reviewing().expect("fresh review").take_id;
    let mut rt = render(state);

    rt.click("review-name");
    rt.frame(0.0);
    assert_eq!(rt.state.console.renaming, Some(fresh_id));
    assert!(
        rt.find(&format!("take-rename-field-{fresh_id}")).is_some(),
        "the fresh title becomes an editable field"
    );

    rt.update(|s, _| s.console.take_rename.text = "Winter chorus".to_string());
    rt.key(KeyEvent {
        key: Key::Enter,
        mods: Mods::default(),
    });
    rt.frame(0.0);

    assert_eq!(rt.state.console.renaming, None);
    assert_eq!(
        rt.state
            .doc
            .song
            .as_ref()
            .expect("song")
            .takes
            .iter()
            .find(|take| take.id == fresh_id)
            .and_then(|take| take.name.clone()),
        Some("Winter chorus".to_string()),
        "the name reaches the hidden fresh row"
    );
    assert!(
        rt.elements()
            .into_iter()
            .filter_map(|element| element.text)
            .any(|text| text == "Winter chorus"),
        "the review header shows the new name"
    );

    rt.click("review-done");
    rt.frame(0.0);
    assert!(rt.find(&format!("take-{fresh_id}")).is_some());
    let take = rt
        .state
        .doc
        .song
        .as_ref()
        .expect("song")
        .takes
        .iter()
        .find(|take| take.id == fresh_id)
        .expect("the fresh row");
    assert_eq!(take.name.as_deref(), Some("Winter chorus"));
}

#[test]
fn fresh_try_again_discards_the_take_and_records_again() {
    let root = TempRoot::new("fresh-try-again");
    let state = recorded_fresh_state(&root);
    let fresh = state.console.reviewing().expect("fresh review").take_id;
    let (song_id, file, section) = {
        let song = state.doc.song.as_ref().expect("song");
        let take = song
            .takes
            .iter()
            .find(|take| take.id == fresh)
            .expect("fresh row");
        (song.id, take.file.clone(), take.section)
    };
    // The discarded take's audio sits at its planned path, ready to be trashed.
    let store = state.console.store().expect("temp store");
    let audio = store.take_path(song_id, &file);
    std::fs::create_dir_all(audio.parent().expect("take folder")).expect("take folder");
    std::fs::write(&audio, b"discarded audio").expect("seed audio");

    let mut rt = render(state);
    assert!(
        rt.find(&format!("take-{fresh}")).is_none(),
        "fresh row hidden"
    );
    rt.click("review-try-again");
    rt.frame(0.0);

    assert!(
        rt.state.console.capture.is_recording(),
        "Try again starts a new recording at once, got {:?}",
        rt.state.console.capture
    );
    assert_eq!(
        rt.state.console.reviewing(),
        None,
        "no stale review survives Try again"
    );
    let song = rt.state.doc.song.as_ref().expect("song");
    assert!(
        !song.takes.iter().any(|take| take.id == fresh),
        "the discarded row leaves the list"
    );
    assert_eq!(song.takes.len(), 2, "only the fixture takes remain");
    assert!(!audio.exists(), "the discarded audio is trashed");
    if let Capture::Recording { plan, .. } = &rt.state.console.capture {
        assert_eq!(plan.section, section, "the retry uses the same destination");
    } else {
        panic!("expected a recording plan");
    }
    assert!(rt.find("recording-sheet").is_some());
    assert!(rt.find("pinned-take-card").is_some());

    cancel_recording(&mut rt.state);
}

#[test]
fn fresh_review_transport_plays_pauses_and_stops_the_draft() {
    let root = TempRoot::new("fresh-transport");
    let state = recorded_fresh_state(&root);
    let fresh_id = state.console.reviewing().expect("fresh review").take_id;
    // Decodable audio behind the fresh row's planned path (a WAV under the .m4a name decodes
    // by content, as in the other playback fixtures).
    let (song_id, file) = {
        let song = state.doc.song.as_ref().expect("song");
        let take = song
            .takes
            .iter()
            .find(|take| take.id == fresh_id)
            .expect("fresh row");
        (song.id, take.file.clone())
    };
    let store = state.console.store().expect("temp store");
    let path = store.take_path(song_id, &file);
    std::fs::create_dir_all(path.parent().expect("take folder")).expect("take folder");
    write_wav(&path, 4.0).expect("wav fixture");

    let mut rt = render(state);
    assert!(
        rt.find("strip-play").is_none(),
        "no shared strip while the fresh transport owns playback"
    );
    for key in ["review-play", "review-pause", "review-stop"] {
        assert!(rt.find(key).is_some(), "fresh transport misses {key}");
    }

    rt.click("review-play");
    rt.frame(0.0);
    assert_eq!(
        rt.state.audio.playback.state(),
        PlaybackState::Playing,
        "Play auditions the draft"
    );

    rt.click("review-pause");
    rt.frame(0.0);
    assert_eq!(rt.state.audio.playback.state(), PlaybackState::Paused);

    rt.click("review-play");
    rt.frame(0.0);
    assert_eq!(
        rt.state.audio.playback.state(),
        PlaybackState::Playing,
        "Play resumes the paused draft"
    );

    rt.click("review-stop");
    rt.frame(0.0);
    assert_eq!(rt.state.audio.playback.state(), PlaybackState::Idle);
    assert_eq!(rt.state.console.auditioned_take, None);
}

#[test]
fn first_ever_fresh_take_is_not_shown_as_the_pinned_card_until_done() {
    let root = TempRoot::new("fresh-first-take");
    let mut state = recorded_fresh_state(&root);
    let fresh_id = state.console.reviewing().expect("fresh review").take_id;
    // A song whose only take is the just-recorded one: `main_take()` falls back to it, so
    // without suppression the pinned card would reveal the row fresh review hides.
    if let Some(song) = state.doc.song.as_mut() {
        let fresh = song
            .takes
            .iter()
            .find(|take| take.id == fresh_id)
            .expect("fresh row")
            .clone();
        song.takes = vec![fresh];
        song.main_take = None;
    }
    assert_eq!(
        state
            .doc
            .song
            .as_ref()
            .and_then(Song::main_take)
            .map(|take| take.id),
        Some(fresh_id),
        "the fallback would pin the fresh take"
    );

    let mut rt = render(state);
    assert!(
        rt.find("pinned-take-card").is_none(),
        "the pinned card is suppressed while its take is in fresh review"
    );
    assert!(
        rt.find(&format!("take-{fresh_id}")).is_none(),
        "row hidden too"
    );
    assert!(rt.find("review-sheet").is_some());

    rt.click("review-done");
    rt.frame(0.0);
    assert_eq!(rt.state.console.capture, Capture::Armed);
    assert!(
        rt.find("pinned-take-card").is_some(),
        "after Done the take returns as the pinned card"
    );
}

#[test]
fn space_in_review_toggles_the_draft_not_the_stored_trim() {
    let root = TempRoot::new("review-space");
    let mut state = state_with_wavs(&root);
    let (id, _) = take_ids(&state);
    // An existing review whose draft (0.5..1.5) differs from the stored trim (0..2 s EOF).
    state.console.capture = Capture::Review(Review::new(id, 0.5, 1.5, 2.0, vec![0.5; 160]));

    crate::actions::toggle_transport(&mut state);
    assert_eq!(
        state.audio.playback.state(),
        PlaybackState::Playing,
        "Space plays from a review"
    );
    assert_eq!(
        state.audio.playback.trim(),
        (0.5, 1.5),
        "Space auditions the draft, not the stored trim"
    );

    crate::actions::toggle_transport(&mut state);
    assert_eq!(
        state.audio.playback.state(),
        PlaybackState::Paused,
        "Space pauses while playing"
    );

    crate::actions::toggle_transport(&mut state);
    assert_eq!(
        state.audio.playback.state(),
        PlaybackState::Playing,
        "Space resumes the draft while paused"
    );
    state.audio.playback.stop();
}

// --- scenes -----------------------------------------------------------------

fn console_view(s: &AppState, cx: &mut rune::Cx<AppState>) -> El {
    super::view(
        s,
        crate::ui::shell::kit(crate::schemes::DEFAULT, cx.system_dark()),
    )
}

fn render(state: AppState) -> Runtime<AppState> {
    let mut rt = Runtime::new(
        state,
        console_view,
        (440.0, 760.0),
        Env {
            system_dark: true,
            scale: 2.0,
        },
    );
    rt.frame(0.0);
    rt
}

/// The shell frame, whose root layer mounts the shared confirms (#51 dialog tests).
fn shell_render(state: AppState) -> Runtime<AppState> {
    let mut rt = Runtime::new(
        state,
        crate::ui::shell::view,
        (1180.0, 760.0),
        Env {
            system_dark: true,
            scale: 2.0,
        },
    );
    rt.frame(0.0);
    rt
}

fn a11y_walk<'a>(node: &'a Value, out: &mut Vec<&'a Value>) {
    out.push(node);
    for child in node["children"].as_array().into_iter().flatten() {
        a11y_walk(child, out);
    }
}

fn a11y_node<'a>(tree: &'a Value, key: &str) -> Option<&'a Value> {
    let mut found = Vec::new();
    a11y_walk(tree, &mut found);
    found
        .into_iter()
        .find(|node| node["key"] == Value::String(key.to_string()))
}

fn a11y_states(node: &Value) -> Vec<&str> {
    node["states"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(Value::as_str)
        .collect()
}

#[test]
fn scenes_render() {
    let root = TempRoot::new("scenes");

    let mut state = AppState::default();
    state.console.store = Some(Store::with_root(root.path()));
    scene_armed(&mut state);
    let rt = render(state);
    for key in [
        "record-key",
        "take-list",
        "console-input",
        "console-metronome",
    ] {
        assert!(rt.find(key).is_some(), "console-armed misses {key}");
    }

    let mut state = AppState::default();
    state.console.store = Some(Store::with_root(root.path()));
    scene_recording(&mut state);
    let rt = render(state);
    for key in [
        "console-recording",
        "recording-sheet",
        "record-key",
        "level-meter",
        "live-waveform",
        "pinned-take-card",
    ] {
        assert!(rt.find(key).is_some(), "console-recording misses {key}");
    }
    assert!(
        rt.find("record-destination-trigger").is_none(),
        "console-recording shows no record destination (the sheet's tag carries it)"
    );

    let mut state = AppState::default();
    state.console.store = Some(Store::with_root(root.path()));
    scene_review(&mut state);
    let rt = render(state);
    for key in [
        "console-review",
        "review-sheet",
        "trim-canvas",
        "review-save",
        "review-revert",
        "review-trash",
        "review-play",
        "review-pause",
        "review-stop",
        "pinned-take-card",
    ] {
        assert!(rt.find(key).is_some(), "console-review misses {key}");
    }
    assert!(
        rt.find("strip-play").is_none(),
        "no shared strip above an existing review: its transport lives in the sheet"
    );
    assert!(
        rt.find("record-key").is_none(),
        "console-review mounts no footer record key under its sheet"
    );
    assert!(
        rt.find("review-try-again").is_none(),
        "an existing-take review has no Try again"
    );
    assert!(
        rt.find("review-trim-readout").is_none(),
        "the transport does not repeat the trim card's start–end readout"
    );

    // The fresh-review scene: the just-recorded row is hidden from the list, the sheet carries
    // the transport and exactly Try again / Done, and the pinned take stays above it.
    let mut state = AppState::default();
    state.console.store = Some(Store::with_root(root.path()));
    scene_review_fresh(&mut state);
    let fresh_id = state
        .console
        .reviewing()
        .map(|review| review.take_id)
        .unwrap_or_default();
    let rt = render(state);
    for key in [
        "console-review",
        "review-sheet",
        "trim-canvas",
        "review-try-again",
        "review-done",
        "review-play",
        "review-pause",
        "review-stop",
        "pinned-take-card",
        "take-list",
    ] {
        assert!(rt.find(key).is_some(), "console-review-fresh misses {key}");
    }
    for key in [
        "review-save",
        "review-revert",
        "review-trash",
        "record-key",
        "review-trim-readout",
    ] {
        assert!(
            rt.find(key).is_none(),
            "console-review-fresh shows no {key}"
        );
    }
    assert!(
        rt.find(&format!("take-{fresh_id}")).is_none(),
        "the fresh take's row is hidden until Done"
    );

    let mut state = AppState::default();
    scene_error_mic(&mut state);
    let rt = render(state);
    assert!(rt.find("console-failure").is_some());
    assert!(rt.find("mic-open-settings").is_some());
    assert!(
        rt.find("record-retry").is_none(),
        "the failure card's duplicate retry is gone (#51)"
    );
    assert!(
        rt.find("record-key").is_some(),
        "the record key is the single retry path"
    );

    let mut state = AppState::default();
    state.console.store = Some(Store::with_root(root.path()));
    scene_error_missing(&mut state);
    let missing = state
        .doc
        .song
        .as_ref()
        .and_then(|song| song.takes.first())
        .map(|take| take.id)
        .unwrap_or_default();
    let rt = render(state);
    assert!(
        rt.find(&format!("take-missing-{missing}")).is_some(),
        "the missing file is badged on its row"
    );
    assert!(rt.find("record-key").is_some());
}

#[test]
fn scene_recording_shows_the_live_clock_and_meter() {
    let mut state = AppState::default();
    scene_recording(&mut state);
    assert!((state.audio.capture.elapsed() - 42.0).abs() < 1e-9);
    assert!(state.console.capture.is_recording());
    let rt = render(state);
    assert!(rt.find("level-meter-fill").is_some());
    assert!(rt.find("live-waveform").is_some());
    let texts: Vec<String> = rt
        .elements()
        .into_iter()
        .filter_map(|element| element.text)
        .collect();
    assert!(
        texts.iter().any(|text| text == crate::domain::ENTIRE_SONG),
        "an entire-song recording is tagged Entire song, not Verse/Untitled: {texts:?}"
    );
}

#[test]
fn review_scene_shows_an_enabled_save_when_the_draft_moved() {
    let mut state = AppState::default();
    scene_review(&mut state);
    let rt = render(state);
    assert!(rt.find("review-save").is_some());
    assert!(rt.find("review-revert").is_some());
}

#[test]
fn input_popover_lists_devices_and_disables_left_right_on_the_recorder_backend() {
    let mut state = AppState::default();
    scene_armed(&mut state);
    state.console.devices = vec![InputDevice {
        id: "built-in".to_string(),
        name: "Built-in Microphone".to_string(),
        is_default: true,
        channels: 2,
        sample_rate: 48_000,
    }];
    state.console.input_open = true;
    let mut rt = shell_render(state);
    for key in [
        "input-mix-content",
        "input-mix-body",
        "input-device-default",
        "input-device-built-in",
        "channel-modes",
        "channel-modes/segment0",
        "channel-modes/segment1",
        "channel-modes/segment2",
        "channel-modes/segment3",
        "channel-mode-note",
    ] {
        assert!(rt.find(key).is_some(), "input popover misses {key}");
    }
    // #50: with the Recorder backend (the test default) Left/Right are shown disabled
    // with the shared note, and picking one changes nothing.
    assert_eq!(rt.state.console.channels, ChannelMode::Stereo);
    rt.click("channel-modes/segment2");
    rt.frame(0.0);
    assert_eq!(
        rt.state.console.channels,
        ChannelMode::Stereo,
        "an unavailable mode is refused, not taken"
    );
    // An available mode still picks.
    rt.click("channel-modes/segment1");
    rt.frame(0.0);
    assert_eq!(rt.state.console.channels, ChannelMode::Mix);
}

#[test]
fn input_popover_enables_left_right_when_the_backend_supports_them() {
    let root = TempRoot::new("all-modes");
    let mut state = AppState::default();
    scene_armed(&mut state);
    state.console.store = Some(Store::with_root(root.path()));
    let (mut backend, _shared) = TestBackend::new(
        root.path().join("part"),
        root.path().join("Takes").join("Take_3.m4a"),
    );
    backend.supports_all_channel_modes = true;
    state.audio.capture.set_backend(Box::new(backend));
    state.console.input_open = true;
    let mut rt = shell_render(state);
    assert!(rt.find("channel-modes/segment2").is_some());
    assert!(rt.find("channel-modes/segment3").is_some());
    assert!(
        rt.find("channel-mode-note").is_none(),
        "no unavailable modes, so no note"
    );
    rt.click("channel-modes/segment2");
    rt.frame(0.0);
    assert_eq!(rt.state.console.channels, ChannelMode::Left);
    rt.click("channel-modes/segment3");
    rt.frame(0.0);
    assert_eq!(rt.state.console.channels, ChannelMode::Right);
}

/// The input popover used to be a child of the console pane, so the sheet painted over it.
/// It now mounts in the shell's root layer, outside the pane.
#[test]
fn input_popover_mounts_above_the_console_pane() {
    let mut state = AppState::default();
    scene_armed(&mut state);
    state.console.input_open = true;
    let rt = shell_render(state);

    let popover = rt
        .elements()
        .into_iter()
        .find(|element| element.key.as_deref() == Some("input-mix-content"))
        .expect("the input popover is mounted");
    assert!(
        !popover.path.contains("/console/"),
        "the popover is outside the console pane: {}",
        popover.path
    );
    assert!(
        !popover.path.split('/').any(|segment| segment == "console"),
        "the popover is not a console descendant: {}",
        popover.path
    );
}

#[test]
fn metronome_popover_holds_the_tempo_and_click_settings() {
    let mut state = AppState::default();
    scene_armed(&mut state);
    let mut rt = shell_render(state);
    assert!(
        rt.find("click-switch").is_none(),
        "the footer no longer carries the click switch"
    );
    assert_eq!(
        rt.state.doc.song.as_ref().and_then(|song| song.bpm),
        Some(88)
    );

    rt.click("console-metronome");
    rt.frame(0.0);
    assert!(rt.state.console.metronome_open);
    for key in [
        "metronome-popover-content",
        "metronome-body",
        "metronome",
        "bpm-input",
        "bpm-down",
        "bpm-up",
        "click-switch",
    ] {
        assert!(rt.find(key).is_some(), "metronome popover misses {key}");
    }
    let popover = rt
        .elements()
        .into_iter()
        .find(|element| element.key.as_deref() == Some("metronome-popover-content"))
        .expect("the metronome popover is mounted");
    assert!(
        !popover.path.contains("/console/"),
        "the metronome popover paints above the sheet: {}",
        popover.path
    );

    // The relocated stepper still drives the song tempo.
    rt.click("bpm-up");
    rt.frame(0.0);
    assert_eq!(
        rt.state.doc.song.as_ref().and_then(|song| song.bpm),
        Some(89),
        "the popover's plus button writes the song tempo"
    );
}

#[test]
fn the_two_console_popovers_close_each_other() {
    let mut state = AppState::default();
    toggle_metronome_popover(&mut state);
    assert!(state.console.metronome_open);
    toggle_input_popover(&mut state);
    assert!(state.console.input_open);
    assert!(
        !state.console.metronome_open,
        "opening Input & Mix closes the Metronome popover"
    );
    toggle_metronome_popover(&mut state);
    assert!(state.console.metronome_open);
    assert!(
        !state.console.input_open,
        "opening the Metronome popover closes Input & Mix"
    );
}

// --- the Click preference, shared by both surfaces (#46) ----------------------

#[test]
fn set_click_starts_stops_and_persists_the_metronome() {
    let root = TempRoot::new("click-persist");
    let prefs_path = root.path().join("prefs.json");
    let mut state = app_with(song_in(&root), &root);
    state.console.prefs_path = Some(prefs_path.clone());

    assert!(set_click(&mut state, true), "the click starts");
    assert!(state.console.click);
    assert!(state.console.metronome_running(), "the stream is sounding");
    assert_eq!(state.console.metronome_error, None);
    assert!(
        Prefs::at(&prefs_path).click_enabled(),
        "the on choice is persisted for the next launch"
    );

    assert!(!set_click(&mut state, false));
    assert!(!state.console.click);
    assert!(
        !state.console.metronome_running(),
        "the stream stops at once"
    );
    assert!(
        !Prefs::at(&prefs_path).click_enabled(),
        "the off choice is persisted for the next launch"
    );
}

#[test]
fn a_failed_click_start_rolls_the_switch_off_and_reports_inline() {
    let root = TempRoot::new("click-failure");
    let prefs_path = root.path().join("prefs.json");
    let mut state = app_with(song_in(&root), &root);
    state.console.prefs_path = Some(prefs_path.clone());
    state.console.metronome.fail_starts_with("no output device");

    assert!(
        !set_click(&mut state, true),
        "a click that cannot start is not taken"
    );
    assert!(!state.console.click, "the switch rolls back off");
    assert!(!state.console.metronome_running());
    assert_eq!(
        state.console.metronome_error.as_deref(),
        Some("no output device"),
        "the failure is reported inline"
    );
    assert!(
        !Prefs::at(&prefs_path).click_enabled(),
        "the failed on choice is not persisted"
    );

    let rt = render(state);
    assert!(
        rt.find("metronome-error").is_some(),
        "the console shows the inline error"
    );
}

// --- stored channel modes are kept, never rewritten (#50) ---------------------

#[test]
fn launch_keeps_a_stored_unsupported_channel_mode() {
    let root = TempRoot::new("sync-modes");
    let prefs_path = root.path().join("prefs.json");
    {
        let mut prefs = Prefs::at(&prefs_path);
        prefs.set_channel_mode("left").unwrap();
    }
    let mut state = app_with(song_in(&root), &root);
    state.console.prefs_path = Some(prefs_path.clone());
    assert_eq!(state.console.channels, ChannelMode::Stereo);

    restore_preferences(&mut state, &Prefs::at(&prefs_path));
    assert_eq!(
        state.console.channels,
        ChannelMode::Left,
        "the stored Left survives launch"
    );
    assert_eq!(
        Prefs::at(&prefs_path).channel_mode().as_deref(),
        Some("left"),
        "the stored preference itself is untouched"
    );
    let note = channel_mode_note(&state).expect("an unavailable stored choice is explained");
    assert!(note.contains("Left"), "{note}");
    assert!(note.contains("unavailable"), "{note}");
    assert!(note.contains("kept"), "{note}");
}

#[test]
fn an_unsupported_channel_pick_is_refused_and_explained() {
    let root = TempRoot::new("channel-refusal");
    let prefs_path = root.path().join("prefs.json");
    let mut state = app_with(song_in(&root), &root);
    state.console.prefs_path = Some(prefs_path.clone());
    assert_eq!(
        supported_channel_modes(&state),
        vec![ChannelMode::Stereo, ChannelMode::Mix],
        "the Recorder backend offers Stereo and Mix"
    );

    assert!(
        !set_channel_mode(&mut state, ChannelMode::Right),
        "Right is refused on this backend"
    );
    assert_eq!(
        state.console.channels,
        ChannelMode::Stereo,
        "choice unchanged"
    );
    assert_eq!(
        Prefs::at(&prefs_path).channel_mode(),
        None,
        "a refused pick persists nothing"
    );
    let error = state
        .console
        .channel_mode_error
        .clone()
        .expect("the refusal explains itself");
    assert!(error.contains("Right"), "{error}");
    assert!(error.contains("unavailable"), "{error}");

    assert!(
        set_channel_mode(&mut state, ChannelMode::Mix),
        "Mix is taken"
    );
    assert_eq!(state.console.channels, ChannelMode::Mix);
    assert_eq!(
        Prefs::at(&prefs_path).channel_mode().as_deref(),
        Some("mix"),
        "an accepted pick persists"
    );
    assert_eq!(state.console.channel_mode_error, None, "the refusal clears");
    let note = channel_mode_note(&state).expect("Left/Right remain unavailable");
    assert!(note.contains("Left") && note.contains("Right"), "{note}");
}

#[test]
fn take_menu_offers_the_six_row_actions() {
    let mut state = AppState::default();
    scene_armed(&mut state);
    let id = state
        .doc
        .song
        .as_ref()
        .and_then(|song| song.takes.first())
        .map(|take| take.id)
        .unwrap_or_default();
    let mut rt = render(state);
    rt.click(&format!("take-menu-{id}"));
    rt.frame(0.0);
    assert_eq!(
        rt.state.console.capture,
        Capture::Armed,
        "the row's press handler is not also opening review"
    );
    for key in [
        format!("take-edit-{id}"),
        format!("take-rename-{id}"),
        format!("take-play-{id}"),
        format!("take-main-{id}"),
        format!("take-reveal-{id}"),
        format!("take-delete-{id}"),
    ] {
        assert!(rt.find(&key).is_some(), "take menu misses {key}");
    }
}

// --- helpers ----------------------------------------------------------------

#[test]
fn console_store_fallback_is_inert_in_tests() {
    let state = AppState::default();
    assert_eq!(
        state.console.store(),
        None,
        "a test without a TempRoot store must not reach the real container"
    );
}

/// Mono 16-bit WAV; `AudioClip` decodes it without a codec feature.
fn write_wav(path: &Path, seconds: f64) -> std::io::Result<()> {
    const RATE: u32 = 8_000;
    let frames = (seconds * f64::from(RATE)).round() as u32;
    let data_len = frames * 2;
    let mut bytes = Vec::with_capacity(44 + data_len as usize);
    bytes.extend_from_slice(b"RIFF");
    bytes.extend_from_slice(&(36 + data_len).to_le_bytes());
    bytes.extend_from_slice(b"WAVEfmt ");
    bytes.extend_from_slice(&16u32.to_le_bytes());
    bytes.extend_from_slice(&1u16.to_le_bytes());
    bytes.extend_from_slice(&1u16.to_le_bytes());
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
    std::fs::write(path, bytes)
}
