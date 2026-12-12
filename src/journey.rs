//! The scripted end-to-end journey, run headlessly by `cargo test`.
//!
//! One temp root, one app: create a song → type lyrics → add a section → add a chord → record two
//! seconds from the fake microphone → trim → save a version → rename → export `.txt` → delete.
//! Every write goes to the temp root; the real container is never touched.
//!
//! `tests/scripts/journey.json` is the same flow expressed for Rune's `--script` runner (through
//! the keyed UI); it stops at the export because a delete button's key carries the new song's
//! UUID, which a static script cannot know.

#[cfg(test)]
mod tests {
    use std::path::PathBuf;
    use std::time::{Duration, Instant};

    use rune::{App, AppSpec, Env, Key, KeyEvent, Mods, Runtime, Tx};

    use crate::app::{AppState, Selection};
    use crate::audio::capture::RecorderBackend;
    use crate::store::Store;
    use crate::testsupport::TempRoot;
    use crate::ui::console::{Capture, TakePlan};
    use crate::ui::library::Library;
    use crate::ui::sheet::SheetDoc;

    fn poll(s: &mut AppState, now: f64, tx: &mut Tx) -> bool {
        let mut changed = crate::ui::save::app_poll(s, now, tx);
        changed |= crate::ui::console::app_poll(s, now, tx);
        changed
    }

    fn headless(songs: PathBuf, with_workers: bool) -> Runtime<AppState> {
        let mut console = crate::ui::console::Console::default();
        console.store = Some(Store::with_root(songs.clone()));
        let mut audio = crate::audio::AudioState::default();
        audio
            .capture
            .set_backend(Box::new(RecorderBackend::new(Store::with_root(
                songs.clone(),
            ))));
        let spec = AppSpec::<AppState> {
            poll: Some(poll),
            ..AppSpec::new(
                "Demo Desk",
                (1180.0, 760.0),
                AppState::default,
                crate::ui::shell::view,
            )
        };
        let app = App::new(spec);
        let handle = with_workers.then(|| app.handle());
        let mut rt = app
            .init(move || AppState {
                library: Library {
                    loaded: true,
                    ..Library::default()
                },
                doc: SheetDoc {
                    store: Some(Store::with_root(songs.clone())),
                    ..SheetDoc::default()
                },
                console,
                audio,
                handle,
                ..AppState::default()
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

    #[test]
    fn switching_songs_during_capture_keeps_the_take_in_its_planned_song() {
        let root = TempRoot::new("capture-song-switch");
        let songs = root.path().join("Songs");
        let store = Store::with_root(songs.clone());
        let mut rt = headless(songs, true);

        rt.click("library-new-song");
        wait_for(&mut rt, "first song", |s| s.doc.song_id().is_some());
        let other = rt.state.doc.song_id().expect("first song");
        rt.click("library-new-song");
        wait_for(&mut rt, "second song", |s| s.doc.song_id() != Some(other));
        let owner = rt.state.doc.song_id().expect("second song");
        assert_ne!(other, owner);

        rt.click("record-key");
        // Starting runs on the capture worker so the frame paints immediately.
        wait_for(&mut rt, "recording after start", |s| {
            s.console.capture.is_recording()
        });
        let Capture::Recording { plan, .. } = &rt.state.console.capture else {
            panic!("expected recording, got {:?}", rt.state.console.capture);
        };
        assert_eq!(plan.song, owner);
        let file = plan.file.clone();
        for _ in 0..40 {
            rt.frame(0.05);
        }

        rt.click(&format!("song-{other}"));
        rt.frame(0.0);
        assert_eq!(rt.state.selection, Selection::Song(owner));
        assert_eq!(rt.state.doc.song_id(), Some(owner));
        rt.click(&format!("song-{other}-menu"));
        rt.frame(0.0);
        assert!(rt.state.library.menu.is_none());
        rt.click("library-new-song");
        rt.frame(0.0);
        assert_eq!(rt.state.library.songs.len(), 2);
        assert!(
            rt.state.console.capture.is_recording(),
            "expected capture to continue, got {:?}",
            rt.state.console.capture
        );

        rt.click("record-key");
        // Finalise runs on the capture worker; wait for it so the take row exists before the
        // one-second debounce can save it.
        wait_for(&mut rt, "review after stopping", |s| {
            matches!(s.console.capture, Capture::Review(_))
        });
        // Navigate before the one-second debounce can write the newly finished row.
        let (release_read, wait) = std::sync::mpsc::channel::<()>();
        assert!(
            rt.state
                .doc
                .enqueue(move || {
                    let _ = wait.recv_timeout(Duration::from_secs(5));
                })
                .is_ok()
        );
        rt.click(&format!("song-{other}"));
        // The UI thread has requested the next song, but its load has not yet landed. The
        // fresh review sheet mounts no record key; the record verb itself stays refused.
        assert!(rt.find("record-key").is_none());
        rt.update(|s, _| {
            assert!(!crate::ui::console::start_recording(s));
        });
        assert!(matches!(rt.state.console.capture, Capture::Review(_)));
        drop(release_read);
        wait_for(&mut rt, "switch to the other song", |s| {
            s.doc.song_id() == Some(other)
        });
        rt.click(&format!("song-{owner}"));
        wait_for(&mut rt, "reopen the recording song", |s| {
            s.doc.song_id() == Some(owner)
        });
        assert_eq!(
            rt.state
                .doc
                .song
                .as_ref()
                .expect("recording song")
                .takes
                .len(),
            1
        );
        assert!(
            store.take_path(owner, &file).is_file(),
            "the audio belongs to the plan"
        );
        assert!(
            store.load(other).expect("other song").takes.is_empty(),
            "the other song must not get a row for that audio"
        );
        let saved = store.load(owner).expect("recording song");
        assert_eq!(saved.takes.len(), 1);
        assert_eq!(saved.takes[0].file, file);
    }

    #[test]
    fn record_key_does_not_start_a_take_while_a_song_load_is_pending() {
        let root = TempRoot::new("capture-pending-song");
        let mut rt = headless(root.path().join("Songs"), false);
        rt.click("library-new-song");
        rt.frame(0.0);
        assert!(rt.state.doc.song_id().is_some());

        // Hold the outgoing song open with a pending load that cannot land between clicks.
        rt.update(|s, _| s.doc.pending_song = s.doc.song_id());
        rt.click("record-key");
        assert_eq!(
            rt.state.console.capture,
            Capture::Armed,
            "the record key must leave capture armed while a song load is pending"
        );
    }

    #[test]
    fn finishing_with_another_document_open_saves_to_the_planned_song() {
        let root = TempRoot::new("capture-detached-song");
        let songs = root.path().join("Songs");
        let store = Store::with_root(songs.clone());
        let mut rt = headless(songs, true);
        rt.click("library-new-song");
        wait_for(&mut rt, "open song", |s| s.doc.song_id().is_some());
        let other = rt.state.doc.song_id().expect("open song");
        let mut owner = crate::domain::fixtures::empty_song();
        owner.id = uuid::Uuid::new_v4();
        store.create(&owner).expect("create recording song");
        let plan = TakePlan {
            song: owner.id,
            section: Some(owner.sections()[0].id),
            section_title: owner.sections()[0].title.to_string(),
            number: 1,
            file: "Takes/finished.m4a".to_string(),
            created_at: owner.created_at.clone(),
        };
        let file = store.take_path(owner.id, &plan.file);
        std::fs::write(&file, b"finalised audio").expect("write test audio");
        let take_id = uuid::Uuid::new_v4();
        rt.update(move |s, _| {
            s.console.capture = Capture::Finishing { attempt: 1, plan };
            crate::ui::console::handle(
                s,
                crate::ui::console::Event::Stopped {
                    attempt: 1,
                    take_id,
                    captured: crate::audio::capture::CapturedFile {
                        part: file,
                        duration: 2.0,
                        peaks: Vec::new(),
                    },
                },
            );
        });
        assert!(!rt.state.console.pending_save);
        assert_eq!(rt.state.console.selected_take, None);
        assert_eq!(rt.state.console.capture, Capture::Armed);
        assert_eq!(rt.state.doc.song_id(), Some(other));
        assert!(
            rt.state
                .doc
                .song
                .as_ref()
                .expect("open song")
                .takes
                .is_empty()
        );
        assert!(store.load(other).expect("other song").takes.is_empty());
        wait_for(&mut rt, "recovered take", |_| {
            store
                .load(owner.id)
                .is_ok_and(|song| !song.takes.is_empty())
        });
        let saved = store.load(owner.id).expect("recording song");
        assert_eq!(saved.takes.len(), 1);
        assert_eq!(saved.takes[0].id, take_id);
        assert!(store.take_path(owner.id, &saved.takes[0].file).is_file());
    }

    fn type_text(rt: &mut Runtime<AppState>, text: &str) {
        rt.key(KeyEvent {
            key: Key::Text(text.to_string()),
            mods: Mods::default(),
        });
        rt.frame(0.0);
    }

    fn wait_for(rt: &mut Runtime<AppState>, what: &str, done: impl Fn(&AppState) -> bool) {
        let deadline = Instant::now() + Duration::from_secs(10);
        while !done(&rt.state) {
            assert!(Instant::now() < deadline, "timed out waiting for {what}");
            std::thread::sleep(Duration::from_millis(5));
            rt.frame(1.0 / 60.0);
        }
    }

    #[test]
    fn create_record_review_save_export_delete() {
        let root = TempRoot::new("journey");
        let songs = root.path().join("Songs");
        let store = Store::with_root(songs.clone());
        let mut rt = headless(songs.clone(), false);

        // 1. Create a song from the empty library.
        rt.click("library-new-song");
        rt.frame(0.0);
        let id = match rt.state.doc.song.as_ref().map(|song| song.id) {
            Some(id) => id,
            None => panic!("the new song is loaded"),
        };
        assert_eq!(rt.state.library.songs.len(), 1);
        assert_eq!(rt.state.selection, Selection::Song(id));
        assert!(
            store.song_file(id).is_file(),
            "the new song reached the store"
        );

        // 2. Type two lyric lines.
        rt.update(|s, tx| {
            s.library.renaming = None;
            s.library.rename.focused = false;
            s.doc.edit.set_caret(s.doc.edit.text.len());
            tx.focus("lyrics", false);
        });
        rt.frame(0.0);
        type_text(&mut rt, "Half light, half gone");
        type_text(&mut rt, "\n");
        type_text(&mut rt, "the room keeps its own time");
        assert!(
            rt.state.doc.edit.text.contains("Half light, half gone"),
            "the lyrics landed in the editor"
        );

        // 3. Add a section through the section editor.
        rt.click("library-add-section");
        rt.frame(0.0);
        rt.click("section-save");
        rt.frame(0.0);
        assert_eq!(
            rt.state.doc.song.as_ref().map(|song| song.sections().len()),
            Some(2),
            "the section editor added a second section"
        );

        // 4. Add a chord at the caret through the Add Chord popover.
        rt.click("toolbar-add-chord");
        rt.frame(0.0);
        type_text(&mut rt, "Am");
        rt.key(KeyEvent {
            key: Key::Enter,
            mods: Mods::default(),
        });
        rt.frame(0.0);
        let chords = rt
            .state
            .doc
            .song
            .as_ref()
            .map(|song| {
                song.lines
                    .iter()
                    .map(|line| line.chords.len())
                    .sum::<usize>()
            })
            .unwrap_or_default();
        assert_eq!(
            chords,
            1,
            "one chip was set (focus={}, selected={:?}, popover={}, text={:?})",
            rt.state.doc.edit.focus,
            rt.state.chords.selected,
            rt.state.chords.popover.is_some(),
            rt.state.doc.edit.text
        );

        // 5. Record ~2 s from the fake microphone, then stop into review.
        rt.click("record-key");
        rt.frame(0.0);
        assert!(
            rt.state.console.capture.is_recording(),
            "the fake microphone started"
        );
        for _ in 0..40 {
            rt.frame(0.05);
        }
        rt.click("record-key");
        rt.frame(0.0);
        assert!(
            matches!(rt.state.console.capture, Capture::Review(_)),
            "stopping opens review, got {:?}",
            rt.state.console.capture
        );
        assert_eq!(
            rt.state.doc.song.as_ref().map(|song| song.takes.len()),
            Some(1)
        );

        // 6. Trim the start by a second in the fresh review; Done commits the draft to the
        // just-recorded take itself (no Save as Take in fresh mode).
        rt.update(|_, tx| tx.focus("trim-start", true));
        rt.frame(0.0);
        for _ in 0..2 {
            rt.key(KeyEvent {
                key: Key::Right,
                mods: Mods::default(),
            });
            rt.frame(0.0);
        }
        assert!(
            rt.find("review-save").is_none(),
            "a fresh review offers no Save as Take"
        );
        assert!(rt.find("review-try-again").is_some());
        rt.click("review-done");
        rt.frame(0.0);
        assert_eq!(
            rt.state.doc.song.as_ref().map(|song| song.takes.len()),
            Some(1),
            "Done kept the single just-recorded take"
        );
        let recorded = rt
            .state
            .doc
            .song
            .as_ref()
            .and_then(|song| song.takes.first())
            .map(|take| take.id)
            .expect("the recorded take");
        assert_eq!(
            rt.state
                .doc
                .song
                .as_ref()
                .and_then(|song| song.takes.first())
                .map(|take| take.trim_start),
            Some(1.0),
            "Done committed the trimmed start"
        );

        // Reopen it as an existing review, trim once more, and save a version.
        rt.click(&format!("take-menu-{recorded}"));
        rt.frame(0.0);
        rt.click(&format!("take-edit-{recorded}"));
        rt.frame(0.0);
        assert!(
            rt.state
                .console
                .reviewing()
                .is_some_and(|review| !review.fresh),
            "a reopened take reviews as an existing take"
        );
        rt.update(|_, tx| tx.focus("trim-start", true));
        rt.frame(0.0);
        rt.key(KeyEvent {
            key: Key::Right,
            mods: Mods::default(),
        });
        rt.frame(0.0);
        rt.click("review-save");
        rt.frame(0.0);
        assert_eq!(
            rt.state.doc.song.as_ref().map(|song| song.takes.len()),
            Some(2),
            "Save as Take created a version row"
        );

        // 7. Rename inline, then export to a temp path and check the text.
        rt.update(|s, tx| {
            crate::ui::library::begin_rename(s, tx, id);
            s.library.rename = rune::TextEdit::new("Half Light");
        });
        rt.update(crate::ui::library::commit_rename);
        rt.frame(0.0);
        assert_eq!(
            rt.state.library.songs.first().map(|row| row.name.as_str()),
            Some("Half Light")
        );
        let renamed = store.load(id).expect("renamed song");
        assert_eq!(renamed.name, "Half Light", "the rename reached the store");
        assert_eq!(renamed.takes.len(), 2, "the rename kept both take rows");

        let export = root.path().join("Half Light.txt");
        // Export is a File command in the toolbar's overflow, not a button beside Add Chord.
        rt.click("toolbar-more");
        rt.frame(0.0);
        rt.click("more-export");
        rt.frame(0.0);
        assert!(rt.file_dialog().is_some(), "the save panel is pending");
        rt.resolve_file_dialog(Some(export.clone()))
            .unwrap_or_else(|error| panic!("resolve export dialog: {error}"));
        rt.frame(0.0);
        wait_for(&mut rt, "the exported file", |_| export.is_file());
        let written = std::fs::read_to_string(&export).unwrap_or_default();
        assert!(
            written.starts_with("[Verse 1]"),
            "section header: {written:?}"
        );
        assert!(written.contains("Half light, half gone"));
        assert!(written.contains("[Verse 2]"), "the added section exports");
        assert!(
            written == rt.state.doc.song.as_ref().expect("song").plain_text(true),
            "the file is exactly the plain-text projection"
        );

        // 8. Delete the song through the row's overflow menu: the row leaves the library and
        // waits in Recently Deleted on disk with `archived_at`.
        rt.click(&format!("song-{id}-menu"));
        rt.frame(0.0);
        assert!(
            rt.find("song-context-archive").is_some(),
            "the overflow button opens the row menu"
        );
        rt.click("song-context-archive");
        rt.frame(0.0);
        assert!(rt.find("confirm-archive-dialog").is_some());
        rt.click("confirm-archive-accept");
        rt.frame(0.0);
        assert_eq!(rt.state.library.songs.len(), 0, "the row was deleted");
        assert_eq!(
            rt.state.library.recently_deleted.len(),
            1,
            "the row waits in Recently Deleted"
        );
        assert_eq!(rt.state.selection, Selection::None);
        let archived = store
            .load(id)
            .unwrap_or_else(|error| panic!("the deleted document is still readable: {error}"));
        assert!(
            archived.archived_at.is_some(),
            "delete stamps `archived_at`"
        );
        assert!(
            store.song_file(id).is_file(),
            "delete never removes the file"
        );
    }
}
