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
fn missing_take_opens_recovery_and_never_offers_save_as_take() {
    let root = TempRoot::new("missing-review-surface");
    let state = seeded(&root);
    let take = state.doc.song.as_ref().expect("song").takes[0].clone();
    let id = take.id;
    let mut rt = runtime(state);

    rt.click(&format!("take-{id}"));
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

    rt.click(&format!("take-{id}"));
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
    rt.click(&format!("take-{id}"));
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
