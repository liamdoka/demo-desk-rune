//! Launch pipeline through the real app entry points: the poll worker, the sidebar callout, Retry.

use std::time::{Duration, Instant};

use rune::{App, AppSpec, Env, Runtime, Tx};

use crate::app::AppState;
use crate::domain::{SCHEMA, fixtures};
use crate::store::{Store, paths};
use crate::testsupport::TempRoot;
use time::OffsetDateTime;

const TIMEOUT: Duration = Duration::from_secs(5);

fn launch_runtime(store: Store) -> Runtime<AppState> {
    fn poll(s: &mut AppState, _now: f64, tx: &mut Tx) -> bool {
        crate::ui::library::ensure_loaded(s, tx)
    }
    let app = App::new(AppSpec {
        poll: Some(poll),
        ..AppSpec::new(
            "Demo Desk",
            (1180.0, 760.0),
            AppState::default,
            crate::ui::shell::view,
        )
    });
    let handle = app.handle();
    let mut rt = app
        .init(move || {
            let mut s = AppState {
                handle: Some(handle.clone()),
                ..AppState::default()
            };
            s.doc.store = Some(store.clone());
            s
        })
        .headless_runtime(
            (1180.0, 760.0),
            Env {
                system_dark: true,
                scale: 2.0,
            },
        );
    rt.frame(0.0);
    rt
}

fn wait_for(rt: &mut Runtime<AppState>, ready: impl Fn(&AppState) -> bool) {
    let deadline = Instant::now() + TIMEOUT;
    while !ready(&rt.state) {
        assert!(Instant::now() < deadline, "launch work did not land");
        std::thread::sleep(Duration::from_millis(2));
        rt.frame(1.0 / 60.0);
    }
}

fn launch_failed(s: &AppState) -> bool {
    s.library.loaded
        && s.library.launch.error.is_none()
        && s.library.launch.migration_error.is_some()
}

#[test]
fn launch_keeps_deleted_songs_out_of_the_sidebar_and_in_recently_deleted() {
    let root = TempRoot::new("library-launch-recently-deleted");
    let store = Store::with_root(root.path().join("Songs"));
    let active = fixtures::small_song();
    let mut deleted = fixtures::empty_song();
    deleted.name = "Deleted".to_owned();
    deleted.archived_at = Some(crate::domain::format_timestamp(OffsetDateTime::now_utc()));
    store.create(&active).expect("seed active song");
    store.create(&deleted).expect("seed deleted song");
    let mut rt = launch_runtime(store);

    wait_for(&mut rt, |s| s.library.loaded);

    assert!(
        rt.state.library.songs.iter().any(|row| row.id == active.id),
        "the active song is in the sidebar projection"
    );
    assert!(
        !rt.state
            .library
            .songs
            .iter()
            .any(|row| row.id == deleted.id),
        "the deleted song is not"
    );
    assert!(
        rt.state
            .library
            .recently_deleted
            .iter()
            .any(|row| row.id == deleted.id),
        "it waits in Recently Deleted"
    );
}

#[test]
fn launch_lands_the_migration_and_sweep_reports_in_state() {
    let root = TempRoot::new("library-launch-reports");
    let store = Store::with_root(root.path().join("Songs"));
    let song = fixtures::small_song();
    store.create(&song).expect("seed a song");
    let mut rt = launch_runtime(store);

    wait_for(&mut rt, |s| s.library.loaded);

    assert!(
        rt.state.library.launch.migration.is_some(),
        "the import report lands"
    );
    assert!(
        rt.state.library.launch.sweep.is_some(),
        "the sweep report lands"
    );
    assert!(rt.state.library.launch.error.is_none());
    assert!(
        rt.state.library.songs.iter().any(|row| row.id == song.id),
        "the scan fills the library"
    );
    assert!(
        rt.find("library-launch-callout").is_none(),
        "a clean launch shows no callout"
    );
}

#[test]
fn failed_migration_shows_a_sidebar_callout_and_retry_reruns_the_scan() {
    let root = TempRoot::new("library-launch-retry");
    let store = Store::with_root(root.path().join("Songs"));
    let song = fixtures::small_song();
    store.create(&song).expect("seed a song");
    let document = store.song_file(song.id);
    let before = std::fs::read(&document).expect("read seeded document");
    // A file that is not a SwiftData store makes the one-time import fail while the ordinary
    // library scan still succeeds.
    let source = store.data_dir().join(paths::SOURCE_STORE);
    std::fs::write(&source, b"not a SwiftData store").expect("write a broken source");

    let mut rt = launch_runtime(store.clone());
    wait_for(&mut rt, launch_failed);

    assert!(
        rt.state.library.songs.iter().any(|row| row.id == song.id),
        "existing songs stay visible when the import fails"
    );
    assert!(
        rt.find("library-launch-callout").is_some(),
        "the sidebar shows the launch failure"
    );
    let detail = rt
        .state
        .library
        .launch
        .migration_error
        .as_deref()
        .expect("migration error detail");
    assert!(
        detail.contains("migration") || detail.contains("SwiftData"),
        "{detail}"
    );
    assert!(
        rt.find("library-retry").is_some(),
        "the callout offers a retry"
    );

    // Leave the retry nothing to import; it must scan, not rewrite the document.
    std::fs::remove_file(&source).expect("remove the broken source");
    rt.click("library-retry");
    wait_for(&mut rt, |s| {
        s.library.loaded
            && s.library.launch.migration_error.is_none()
            && s.library.launch.error.is_none()
    });

    assert_eq!(
        std::fs::read(&document).expect("read after retry"),
        before,
        "a retry must never overwrite an existing song.json"
    );
    assert!(rt.state.library.launch.migration.is_some());
    assert!(rt.state.library.launch.sweep.is_some());
    assert!(
        rt.find("library-launch-callout").is_none(),
        "a successful retry clears the callout"
    );
}

#[test]
fn a_store_that_cannot_be_read_surfaces_a_retry_that_can_recover() {
    let root = TempRoot::new("library-launch-store-failure");
    let songs = root.path().join("Songs");
    // A file where the songs directory should be makes both the sweep and the scan fail.
    std::fs::write(&songs, b"not a directory").expect("block the songs root");
    let mut rt = launch_runtime(Store::with_root(&songs));
    wait_for(&mut rt, |s| {
        s.library.loaded && s.library.launch.error.is_some()
    });

    assert!(
        rt.find("library-launch-callout").is_some(),
        "the empty library still shows the failure"
    );
    assert!(
        rt.state.library.launch.sweep.is_some(),
        "the sweep report still lands"
    );
    assert!(rt.find("library-retry").is_some());

    std::fs::remove_file(&songs).expect("unblock the songs root");
    std::fs::create_dir_all(&songs).expect("create the songs root");
    rt.click("library-retry");
    wait_for(&mut rt, |s| {
        s.library.loaded && s.library.launch.error.is_none()
    });

    assert!(
        rt.find("library-launch-callout").is_none(),
        "the retry clears the callout"
    );
    assert!(rt.state.library.songs.is_empty());
}

#[test]
fn a_future_schema_document_is_a_skipped_problem_not_a_song() {
    let root = TempRoot::new("library-launch-future-schema");
    let store = Store::with_root(root.path().join("Songs"));
    let mut future = fixtures::small_song();
    future.schema = SCHEMA + 1;
    let path = store.song_file(future.id);
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent).expect("create the song folder");
    }
    let bytes = serde_json::to_vec(&future).expect("encode the future document");
    std::fs::write(&path, &bytes).expect("write the future document");
    let mut rt = launch_runtime(store);

    wait_for(&mut rt, |s| {
        s.library.loaded && !s.library.launch.skipped.is_empty()
    });

    assert!(
        rt.state.library.songs.is_empty(),
        "a future document is not projected"
    );
    assert!(rt.find("library-launch-callout").is_some());
    assert!(rt.find("library-retry").is_some());
    assert_eq!(
        std::fs::read(&path).expect("read the future document"),
        bytes,
        "the launch never rewrites a refused document"
    );
}
