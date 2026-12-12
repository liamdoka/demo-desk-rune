//! Focused regressions for #35 (delete ordering) and #62 (missing-audio review).

#![allow(clippy::unwrap_used, clippy::expect_used)]

use rune::{Env, Runtime, Tx};

use super::*;
use crate::app::{AppState, ErrorKind, Selection};
use crate::domain::fixtures;
use crate::store::Store;
use crate::testsupport::TempRoot;

fn state(root: &TempRoot) -> AppState {
    let song = fixtures::small_song();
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
        ..AppState::default()
    }
}

fn seeded(root: &TempRoot) -> AppState {
    let state = state(root);
    let song = state.doc.song.as_ref().expect("fixture");
    let store = state.console.store().expect("temp store");
    store.create(song).expect("seed song");
    state
}

fn audio(root: &TempRoot, take: &crate::domain::Take) -> std::path::PathBuf {
    let song = fixtures::small_song();
    let store = Store::with_root(root.path());
    let path = store.take_path(song.id, &take.file);
    std::fs::create_dir_all(path.parent().expect("takes folder")).expect("takes folder");
    std::fs::write(&path, b"take audio").expect("seed audio");
    path
}

/// Mono 16-bit WAV; `AudioClip` decodes it without a codec feature.
fn write_wav(path: &std::path::Path, seconds: f64) {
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
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent).expect("takes folder");
    }
    std::fs::write(path, bytes).expect("wav fixture");
}

fn runtime(state: AppState) -> Runtime<AppState> {
    let env = Env {
        system_dark: true,
        scale: 2.0,
    };
    let mut rt = Runtime::new(state, crate::ui::shell::view, (1180.0, 760.0), env);
    rt.frame(0.0);
    rt
}

#[test]
fn failed_save_puts_the_row_back_and_keeps_the_audio() {
    let root = TempRoot::new("delete-save-failure");
    let mut state = seeded(&root);
    let store = state.console.store().expect("temp store");
    let take = state.doc.song.as_ref().expect("song").takes[0].clone();
    let path = audio(&root, &take);

    delete_take(&mut state, take.id);
    assert_eq!(state.console.pending_delete_take, Some(take.id));
    assert_eq!(
        state.doc.song.as_ref().expect("song").takes.len(),
        2,
        "the confirm has not removed anything yet"
    );

    // Fail the save exactly where a read-only or bad destination would.
    let song_file = store.song_file(fixtures::small_song().id);
    let backup = song_file.with_extension("blocked");
    std::fs::rename(&song_file, &backup).expect("back up song fixture");
    std::fs::create_dir(&song_file).expect("block replacement of song.json");

    confirm_delete_take(&mut state, &mut Tx::default());

    assert!(!state.console.delete_in_flight);
    assert_eq!(
        state.doc.song.as_ref().expect("song").takes.len(),
        2,
        "a failed save puts the removed row back"
    );
    assert!(
        state
            .doc
            .song
            .as_ref()
            .expect("song")
            .takes
            .iter()
            .any(|row| row.id == take.id),
        "the row is kept"
    );
    assert!(path.is_file(), "the audio is never trashed before the save");
    assert_eq!(
        state.error.as_ref().map(|error| error.kind),
        Some(ErrorKind::Store)
    );
}

#[test]
fn delete_confirms_then_persists_before_moving_the_audio() {
    let root = TempRoot::new("delete-confirm-order");
    let state = seeded(&root);
    let store = state.console.store().expect("temp store");
    let take = state.doc.song.as_ref().expect("song").takes[0].clone();
    let path = audio(&root, &take);
    let id = take.id;
    let mut rt = runtime(state);

    rt.click(&format!("take-menu-{id}"));
    rt.frame(0.0);
    rt.click(&format!("take-delete-{id}"));
    rt.frame(0.0);
    assert!(
        rt.find("confirm-delete-take-dialog").is_some(),
        "Delete raises the shared confirm"
    );
    assert_eq!(
        rt.state.doc.song.as_ref().expect("song").takes.len(),
        2,
        "nothing is removed before the confirm is accepted"
    );
    assert!(path.is_file(), "nothing is trashed before the confirm");

    rt.click("confirm-delete-take-accept");
    rt.frame(0.0);

    assert_eq!(
        rt.state.doc.song.as_ref().expect("song").takes.len(),
        1,
        "the accepted confirm removes the row"
    );
    assert!(
        !path.exists(),
        "the worker trashes the file only after the row-removed snapshot is saved"
    );
    let saved = store.load(fixtures::small_song().id).expect("saved song");
    assert!(
        !saved.takes.iter().any(|row| row.id == id),
        "the row removal is already on disk"
    );
}

#[test]
fn deleting_the_auditioning_take_forgets_its_playback() {
    let root = TempRoot::new("delete-auditioning-take");
    let mut state = seeded(&root);
    let store = state.console.store().expect("temp store");
    let take_id = {
        let song = state.doc.song.as_mut().expect("song");
        song.takes[0].file = "Takes/Take_1.wav".to_string();
        song.takes[0].trim_start = 0.0;
        song.takes[0].trim_end = 0.0;
        song.takes[0].id
    };
    let song_id = state.doc.song.as_ref().expect("song").id;
    write_wav(&store.take_path(song_id, "Takes/Take_1.wav"), 4.0);

    play_take(&mut state, take_id);
    seek_fraction(&mut state, 0.5);
    assert_eq!(
        state.audio.playback.state(),
        crate::audio::playback::PlaybackState::Playing,
        "the take auditions before the delete"
    );

    delete_take(&mut state, take_id);
    confirm_delete_take(&mut state, &mut Tx::default());

    assert!(
        !state
            .doc
            .song
            .as_ref()
            .expect("song")
            .takes
            .iter()
            .any(|row| row.id == take_id),
        "the row is removed"
    );
    assert_eq!(
        state.audio.playback.state(),
        crate::audio::playback::PlaybackState::Idle,
        "the deleted take's audio does not keep playing"
    );
    assert_eq!(state.audio.playback.duration(), 0.0);
    assert_eq!(state.audio.playback.progress().get(), 0.0);
    assert_eq!(state.console.auditioned_take, None);
    assert_eq!(&*state.console.elapsed_text.get(), "0:00");
}

#[test]
fn missing_take_opens_recovery_and_never_offers_save_as_take() {
    let root = TempRoot::new("missing-review-surface");
    let state = seeded(&root);
    let take = state.doc.song.as_ref().expect("song").takes[0].clone();
    let id = take.id;
    let mut rt = runtime(state);

    rt.click(&format!("take-menu-{id}"));
    rt.frame(0.0);
    rt.click(&format!("take-edit-{id}"));
    rt.frame(0.0);

    assert!(
        rt.state
            .console
            .reviewing()
            .is_some_and(|review| review.missing),
        "the missing row opens the recovery state, not a full review"
    );
    for key in [
        "console-missing",
        "review-missing",
        "review-locate",
        "review-delete",
    ] {
        assert!(rt.find(key).is_some(), "recovery surface misses {key}");
    }
    assert!(
        rt.find("review-save").is_none(),
        "Save as Take cannot version a file that is not there"
    );
    assert!(rt.find("trim-canvas").is_none(), "no trim review");

    let before = rt.state.doc.song.as_ref().expect("song").takes.len();
    save_review_version(&mut rt.state, &mut Tx::default());
    assert_eq!(
        rt.state.doc.song.as_ref().expect("song").takes.len(),
        before,
        "the Save as Take verb is inert for a missing file"
    );

    let review = rt.state.console.reviewing().expect("recovery review");
    let (start, end) = (review.draft_start, review.draft_end);
    change_trim(&mut rt.state, start + 5.0, end);
    let review = rt.state.console.reviewing().expect("recovery review");
    assert_eq!(
        (review.draft_start, review.draft_end),
        (start, end),
        "a missing file cannot be trimmed either"
    );
}

#[test]
fn missing_review_delete_removes_the_row_after_confirm() {
    let root = TempRoot::new("missing-review-delete");
    let state = seeded(&root);
    let store = state.console.store().expect("temp store");
    let take = state.doc.song.as_ref().expect("song").takes[0].clone();
    let id = take.id;
    let mut rt = runtime(state);

    rt.click(&format!("take-menu-{id}"));
    rt.frame(0.0);
    rt.click(&format!("take-edit-{id}"));
    rt.frame(0.0);
    rt.click("review-delete");
    rt.frame(0.0);
    assert!(rt.find("confirm-delete-take-dialog").is_some());
    rt.click("confirm-delete-take-accept");
    rt.frame(0.0);

    assert!(
        !rt.state
            .doc
            .song
            .as_ref()
            .expect("song")
            .takes
            .iter()
            .any(|row| row.id == id),
        "Delete removes the missing row"
    );
    let saved = store.load(fixtures::small_song().id).expect("saved song");
    assert!(!saved.takes.iter().any(|row| row.id == id));
}

#[test]
fn locate_imports_the_chosen_file_and_reopens_the_real_review() {
    let root = TempRoot::new("missing-review-locate");
    let state = seeded(&root);
    let store = state.console.store().expect("temp store");
    let take = state.doc.song.as_ref().expect("song").takes[0].clone();
    let id = take.id;
    let destination = store.take_path(fixtures::small_song().id, &take.file);
    assert!(!destination.exists(), "the fixture take starts missing");

    let source = root.path().join("found-take.wav");
    std::fs::write(&source, b"recovered audio").expect("replacement file");

    let mut rt = runtime(state);
    rt.click(&format!("take-menu-{id}"));
    rt.frame(0.0);
    rt.click(&format!("take-edit-{id}"));
    rt.frame(0.0);
    rt.click("review-locate");
    rt.frame(0.0);
    rt.resolve_file_dialog(Some(source.clone()))
        .expect("locate panel resolves");
    rt.frame(0.0);

    assert!(destination.is_file(), "Locate puts the audio back");
    assert_eq!(
        std::fs::read(&destination).expect("located audio"),
        std::fs::read(&source).expect("source audio")
    );
    assert!(
        rt.state
            .console
            .reviewing()
            .is_some_and(|review| !review.missing),
        "the repaired row opens the normal trim review"
    );
    assert!(rt.find("trim-canvas").is_some());
    assert!(rt.find("console-missing").is_none());
    assert!(rt.find("review-save").is_some());
}
