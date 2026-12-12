use std::sync::mpsc;
use std::time::{Duration, Instant};

use rune::{App, AppSpec, Env, Key, KeyEvent, Mods, QuitReason, Runtime};

use super::*;
use crate::domain::{Song, fixtures};
use crate::testsupport::TempRoot;
use crate::ui::save;

const TIMEOUT: Duration = Duration::from_secs(5);

fn setup(queued: bool) -> (TempRoot, Store, SongId, SongId, Runtime<AppState>) {
    let root = TempRoot::new("library-documents");
    let store = Store::with_root(root.path().join("Songs"));
    let first = fixtures::small_song();
    let second = fixtures::empty_song();
    store.create(&first).expect("seed outgoing song");
    store.create(&second).expect("seed incoming song");
    let (a, b) = (first.id, second.id);
    let app = App::new(AppSpec {
        poll: Some(save::app_poll),
        ..AppSpec::new(
            "Demo Desk",
            (1180.0, 760.0),
            AppState::default,
            crate::ui::shell::view,
        )
    });
    let handle = queued.then(|| app.handle());
    let songs = store.clone();
    let mut rt = app
        .init(move || {
            let mut s = AppState {
                handle: handle.clone(),
                selection: Selection::Song(a),
                ..AppState::default()
            };
            s.doc.store = Some(songs.clone());
            s.library.songs = vec![
                SongSummary::from_song(&first),
                SongSummary::from_song(&second),
            ];
            s.doc.open(first.clone());
            s
        })
        .on_key_capture(crate::keys::on_key_capture)
        .on_quit(save::on_quit)
        .headless_runtime(
            (1180.0, 760.0),
            Env {
                system_dark: true,
                scale: 2.0,
            },
        );
    rt.frame(0.0);
    (root, store, a, b, rt)
}

fn run(rt: &mut Runtime<AppState>, f: impl FnOnce(&mut AppState, &mut Tx) + Send + 'static) {
    rt.state.handle.as_ref().expect("app handle").update(f);
    rt.frame(0.0);
}

fn wait_for(rt: &mut Runtime<AppState>, ready: impl Fn(&AppState) -> bool) {
    let deadline = Instant::now() + TIMEOUT;
    while !ready(&rt.state) {
        assert!(Instant::now() < deadline, "document work did not land");
        std::thread::sleep(Duration::from_millis(2));
        rt.frame(1.0 / 60.0);
    }
}

fn type_lyric(rt: &mut Runtime<AppState>, text: &str) {
    rt.click("lyrics");
    let end = rt.state.doc.edit.text.len();
    rt.state.doc.edit.set_caret(end);
    rt.key(KeyEvent {
        key: Key::Text(text.to_owned()),
        mods: Mods::default(),
    });
    rt.frame(0.0);
}

fn last_lyric(song: &Song) -> &str {
    &song.lines.last().expect("line").lyrics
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
        std::fs::create_dir_all(parent).expect("wav folder");
    }
    std::fs::write(path, bytes).expect("wav fixture");
}

fn gate(s: &mut AppState) -> mpsc::Sender<()> {
    let (release, wait) = mpsc::channel();
    assert!(
        s.doc
            .enqueue(move || {
                let _ = wait.recv_timeout(TIMEOUT);
            })
            .is_ok()
    );
    release
}

#[test]
fn open_song_rename_survives_typing_autosave_and_reload() {
    let (_root, store, a, _, mut rt) = setup(true);
    run(&mut rt, move |s, tx| {
        begin_rename(s, tx, a);
        s.library.rename.text = "  New title  ".to_owned();
        commit_rename(s, tx);
    });
    type_lyric(&mut rt, "!");
    assert!(rt.state.save.is_busy());
    rt.frame(1.1);
    wait_for(&mut rt, |s| !s.save.is_busy());
    rt.click(&format!("song-{a}"));
    wait_for(&mut rt, |s| s.doc.pending_song.is_none());

    let saved = store.load(a).expect("read autosave");
    assert_eq!(saved.name, "New title");
    assert!(last_lyric(&saved).ends_with('!'));
    assert_eq!(
        rt.state.doc.song.as_ref().expect("reopened").name,
        "New title"
    );
}

#[test]
fn switch_then_quit_preserves_outgoing_edit_without_worker() {
    let (_root, store, a, b, mut rt) = setup(false);
    type_lyric(&mut rt, "!");
    rt.click(&format!("song-{b}"));
    assert_eq!(rt.state.doc.song_id(), Some(b));
    rt.request_quit(QuitReason::User);
    assert!(rt.state.doc.worker.is_none());

    let mut relaunched = AppState::default();
    relaunched.doc.store = Some(store);
    assert!(select_song(&mut relaunched, &mut Tx::default(), a));
    assert!(relaunched.doc.edit.text.ends_with('!'));
}

#[test]
fn quit_waits_for_the_queued_outgoing_write() {
    let (_root, store, a, b, mut rt) = setup(true);
    type_lyric(&mut rt, "!");
    let release = gate(&mut rt.state);
    rt.click(&format!("song-{b}"));
    let (checked, queued_result) = mpsc::channel();
    assert!(
        rt.state
            .doc
            .enqueue(move || {
                let saved = store.load(a).expect("read outgoing song");
                let _ = checked.send(last_lyric(&saved).ends_with('!'));
            })
            .is_ok()
    );
    // Release after quit returns or after a short grace period if quit is waiting on the queue.
    let (finished, quit) = mpsc::channel();
    let releaser = std::thread::spawn(move || {
        let _ = quit.recv_timeout(Duration::from_millis(200));
        drop(release);
    });
    rt.request_quit(QuitReason::User);
    let written_before_quit_returned = queued_result.try_recv();
    let _ = finished.send(());
    releaser.join().expect("release document worker");
    assert_eq!(written_before_quit_returned, Ok(true));
}

#[test]
fn later_song_autosave_does_not_cancel_outgoing_write() {
    let (_root, store, a, b, mut rt) = setup(true);
    let (send, receive) = mpsc::channel();
    run(&mut rt, move |s, tx| {
        assert!(select_song(s, tx, b));
        send.send(gate(s)).expect("hold outgoing write behind read");
        s.doc.edit.text.push('!');
        sheet::on_edit(s, tx);
        save::flush(s, tx);
    });
    let release = receive.recv_timeout(TIMEOUT).expect("worker gate");
    wait_for(&mut rt, |s| s.doc.song_id() == Some(b));
    type_lyric(&mut rt, "?");
    rt.frame(1.1);
    drop(release);
    wait_for(&mut rt, |s| !s.save.is_busy());
    assert!(last_lyric(&store.load(a).expect("outgoing song")).ends_with('!'));
    assert!(last_lyric(&store.load(b).expect("incoming song")).ends_with('?'));
}

#[test]
fn typing_while_load_is_pending_survives_the_switch() {
    let (_root, store, a, b, mut rt) = setup(true);
    let release = gate(&mut rt.state);
    rt.click(&format!("song-{b}"));
    assert_eq!(rt.state.doc.pending_song, Some(b));
    type_lyric(&mut rt, "!");
    drop(release);
    wait_for(&mut rt, |s| s.doc.song_id() == Some(b));
    rt.request_quit(QuitReason::User);
    assert!(last_lyric(&store.load(a).expect("outgoing song")).ends_with('!'));
}

#[test]
fn a_same_song_reload_keeps_edits_newer_than_its_queued_read() {
    let (_root, store, a, _, mut rt) = setup(true);
    let release = gate(&mut rt.state);
    rt.click(&format!("song-{a}"));
    assert_eq!(rt.state.doc.pending_song, Some(a));
    type_lyric(&mut rt, "!");
    rt.frame(1.1);
    drop(release);

    wait_for(&mut rt, |s| {
        s.doc.pending_song.is_none() && !s.save.is_busy()
    });
    assert!(rt.state.doc.edit.text.ends_with('!'));
    assert!(last_lyric(&store.load(a).expect("reloaded song")).ends_with('!'));
}

#[test]
fn rename_committed_during_create_is_visible_to_the_queued_load() {
    let (_root, store, _, _, mut rt) = setup(true);
    let release = gate(&mut rt.state);
    run(&mut rt, |s, tx| {
        create_song(s, tx);
        s.library.rename.text = "New draft".to_owned();
        commit_rename(s, tx);
    });
    let id = rt.state.selection.song_id().expect("created song selected");
    drop(release);
    wait_for(&mut rt, |s| s.doc.song_id() == Some(id));

    type_lyric(&mut rt, "!");
    rt.frame(1.1);
    wait_for(&mut rt, |s| !s.save.is_busy());
    let saved = store.load(id).expect("created song");
    assert_eq!(saved.name, "New draft");
    assert_eq!(last_lyric(&saved), "!");
}

#[test]
fn switching_song_forgets_the_outgoing_playback() {
    let (_root, store, a, b, mut rt) = setup(false);
    let path = store.take_path(a, "Takes/Take_1.wav");
    write_wav(&path, 4.0);
    let console_store = store.clone();
    rt.update(move |s, _tx| {
        s.console.store = Some(console_store);
        let song = s.doc.song.as_mut().expect("outgoing song");
        song.takes[0].file = "Takes/Take_1.wav".to_string();
        song.takes[0].trim_start = 0.0;
        song.takes[0].trim_end = 0.0;
        let take = song.takes[0].id;
        crate::ui::console::play_take(s, take);
        s.audio.playback.pause();
        crate::ui::console::seek_fraction(s, 0.25);
    });
    rt.frame(0.0);
    assert_eq!(
        rt.state.audio.playback.state(),
        crate::audio::playback::PlaybackState::Paused,
        "the outgoing take is loaded and paused mid-playback"
    );
    assert!(
        rt.presented("strip-progress-fill")
            .map(|([_, _, width, _], _)| width)
            .unwrap_or(0.0)
            > 1.0,
        "the strip shows the outgoing take's progress before the switch"
    );

    rt.click(&format!("song-{b}"));
    rt.frame(0.0);
    assert_eq!(rt.state.doc.song_id(), Some(b), "the incoming song is open");
    assert_eq!(
        rt.state.audio.playback.state(),
        crate::audio::playback::PlaybackState::Idle,
        "the outgoing take is unloaded, not left paused or playing"
    );
    assert_eq!(rt.state.audio.playback.duration(), 0.0);
    assert_eq!(rt.state.audio.playback.elapsed(), 0.0);
    assert_eq!(rt.state.audio.playback.progress().get(), 0.0);
    assert_eq!(rt.state.console.auditioned_take, None);
    assert_eq!(&*rt.state.console.elapsed_text.get(), "0:00");
    assert!(
        rt.presented("strip-progress-fill")
            .map(|([_, _, width, _], _)| width)
            .unwrap_or(0.0)
            < 1.0,
        "no play progress from the outgoing song survives on the strip"
    );
}

#[test]
fn archive_flushes_and_clears_the_open_song() {
    let (_root, store, a, _, mut rt) = setup(true);
    type_lyric(&mut rt, "!");
    run(&mut rt, move |s, _tx| request_archive(s, a));
    rt.click("confirm-archive-accept");
    wait_for(&mut rt, |s| s.doc.song_id().is_none());
    assert_eq!(rt.state.selection, Selection::None);
    assert!(rt.find("sheet-empty").is_some());
    assert!(!rt.state.save.is_busy());
    let (done, drained) = mpsc::channel();
    assert!(
        rt.state
            .doc
            .enqueue(move || {
                let _ = done.send(());
            })
            .is_ok()
    );
    drained.recv_timeout(TIMEOUT).expect("archive drained");
    rt.frame(0.0);
    let writes = rt.state.doc.writes;
    let path = store.song_file(a);
    let before = std::fs::read(&path).expect("read archived bytes");

    rt.frame(1.1);
    rt.request_quit(QuitReason::User);
    let archived = store.load(a).expect("archived song");
    assert!(archived.archived_at.is_some());
    assert!(last_lyric(&archived).ends_with('!'));
    assert_eq!(std::fs::read(path).expect("read archived bytes"), before);
    assert_eq!(rt.state.doc.writes, writes, "no later save landed");
}

#[test]
fn failed_archive_keeps_the_row_and_unsaved_editor_and_can_be_retried() {
    let (_root, store, a, _, mut rt) = setup(true);
    let path = store.song_file(a);
    let backup = path.with_extension("original");
    let release = gate(&mut rt.state);
    type_lyric(&mut rt, "!");
    // A directory at the JSON destination makes the worker's atomic replacement fail.
    std::fs::rename(&path, &backup).expect("back up song fixture");
    std::fs::create_dir(&path).expect("block replacement of song.json");
    run(&mut rt, move |s, _tx| request_archive(s, a));
    rt.click("confirm-archive-accept");
    assert!(rt.find("archive-progress-dialog").is_some());
    assert!(rt.find(&format!("song-{a}")).is_some());
    rt.key(KeyEvent {
        key: Key::Escape,
        mods: Mods::default(),
    });
    type_lyric(&mut rt, "?");
    assert!(rt.find("archive-progress-dialog").is_some());
    assert!(rt.state.doc.edit.text.ends_with('!'));
    drop(release);
    wait_for(&mut rt, |s| {
        s.library.archive_write.is_none()
            && s.error
                .as_ref()
                .is_some_and(|err| err.kind == ErrorKind::Store)
    });

    assert_eq!(rt.state.doc.song_id(), Some(a));
    assert_eq!(rt.state.selection, Selection::Song(a));
    assert_eq!(rt.state.library.recently_deleted.len(), 0);
    assert!(rt.find(&format!("song-{a}")).is_some());
    assert!(rt.state.doc.edit.text.ends_with('!'));
    assert!(matches!(rt.state.save, save::SaveMachine::Dirty { .. }));

    std::fs::remove_dir(&path).expect("allow saves again");
    std::fs::rename(&backup, &path).expect("restore original song");
    run(&mut rt, move |s, _tx| request_archive(s, a));
    rt.click("confirm-archive-accept");
    wait_for(&mut rt, |s| s.doc.song_id().is_none());
    let archived = store.load(a).expect("archived retry");
    assert!(archived.archived_at.is_some());
    assert!(last_lyric(&archived).ends_with('!'));
}

#[test]
fn archive_after_a_failed_autosave_keeps_the_unsaved_text() {
    let (_root, store, a, _, mut rt) = setup(true);
    let path = store.song_file(a);
    let backup = path.with_extension("blocked");
    type_lyric(&mut rt, "!");

    // Fail the autosave exactly where a bad or read-only destination would.
    std::fs::rename(&path, &backup).expect("back up song fixture");
    std::fs::create_dir(&path).expect("block replacement of song.json");
    rt.frame(1.1);
    wait_for(&mut rt, |s| {
        !s.save.is_busy()
            && s.error
                .as_ref()
                .is_some_and(|err| err.kind == ErrorKind::Store)
    });
    assert!(rt.state.doc.edit.text.ends_with('!'));
    assert!(
        rt.find(&format!("song-{a}")).is_some(),
        "a failed save leaves the row in the library"
    );

    // Archiving is one write of the editor's snapshot, so it succeeds once the path is writable.
    std::fs::remove_dir(&path).expect("allow saves again");
    std::fs::rename(&backup, &path).expect("restore original song");
    run(&mut rt, move |s, _tx| request_archive(s, a));
    rt.click("confirm-archive-accept");
    wait_for(&mut rt, |s| s.doc.song_id().is_none());

    let archived = store.load(a).expect("archived song");
    assert!(archived.archived_at.is_some());
    assert!(last_lyric(&archived).ends_with('!'));
    assert!(
        rt.state.error.is_none(),
        "a successful retry clears the stale store error"
    );
}

#[test]
fn archiving_a_pending_selection_cannot_reopen_it() {
    let (_root, store, a, b, mut rt) = setup(true);
    let release = gate(&mut rt.state);
    rt.click(&format!("song-{b}"));
    assert_eq!(rt.state.doc.pending_song, Some(b));
    type_lyric(&mut rt, "!");
    run(&mut rt, move |s, _tx| request_archive(s, b));
    rt.click("confirm-archive-accept");
    drop(release);
    wait_for(&mut rt, |s| s.library.archive_write.is_none());
    // The outgoing song's last write can be behind the archive callback.
    rt.request_quit(QuitReason::User);
    rt.frame(0.0);

    assert!(rt.state.doc.song_id().is_none());
    assert!(rt.find("sheet-empty").is_some());
    assert!(store.load(b).expect("archived song").archived_at.is_some());
    assert!(last_lyric(&store.load(a).expect("outgoing song")).ends_with('!'));
}

#[test]
fn quit_during_archive_preserves_the_stamp_and_the_newer_selection() {
    let (_root, store, a, b, mut rt) = setup(true);
    type_lyric(&mut rt, "!");
    let release = gate(&mut rt.state);
    run(&mut rt, move |s, _tx| request_archive(s, a));
    rt.click("confirm-archive-accept");
    run(&mut rt, move |s, tx| {
        assert!(select_song(s, tx, b));
    });
    assert_eq!(rt.state.doc.song_id(), Some(a));
    assert_eq!(rt.state.selection, Selection::Song(b));

    // This quit runs before the archive callback can clear the old editor.
    drop(release);
    rt.request_quit(QuitReason::User);
    let archived = store.load(a).expect("archived song when quit returned");
    assert!(archived.archived_at.is_some());
    assert!(last_lyric(&archived).ends_with('!'));
    wait_for(&mut rt, |s| s.doc.song_id() == Some(b));
    assert_eq!(rt.state.selection, Selection::Song(b));
    assert_eq!(rt.state.library.recently_deleted.len(), 1);
}
