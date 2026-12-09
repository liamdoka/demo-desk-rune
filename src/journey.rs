//! The scripted end-to-end journey (U15), run headlessly by `cargo test`.
//!
//! One temp root, one app: create a song → type lyrics → add a section → add a chord → record two
//! seconds from the fake microphone → trim → save a version → rename → export `.txt` → archive.
//! Every write goes to the temp root; the real container is never touched.
//!
//! `tests/scripts/journey.json` is the same flow expressed for Rune's `--script` runner (through
//! the keyed UI); it stops at the export because an archive button's key carries the new song's
//! UUID, which a static script cannot know.

#[cfg(test)]
mod tests {
    use std::path::PathBuf;
    use std::time::{Duration, Instant};

    use rune::{App, AppSpec, Env, Key, KeyEvent, Mods, Runtime, Tx};

    use crate::app::{AppState, Selection};
    use crate::domain::plain_text;
    use crate::store::Store;
    use crate::testsupport::TempRoot;
    use crate::ui::console::Capture;
    use crate::ui::library::Library;
    use crate::ui::sheet::SheetDoc;

    fn poll(s: &mut AppState, now: f64, tx: &mut Tx) -> bool {
        let mut changed = crate::ui::save::app_poll(s, now, tx);
        changed |= crate::ui::console::app_poll(s, now, tx);
        changed
    }

    fn headless(songs: PathBuf) -> Runtime<AppState> {
        let mut console = crate::ui::console::Console::default();
        console.store = Some(Store::with_root(songs.clone()));
        let spec = AppSpec::<AppState> {
            poll: Some(poll),
            ..AppSpec::new(
                "Demo Desk",
                (1180.0, 760.0),
                AppState::default,
                crate::ui::shell::view,
            )
        };
        let mut rt = App::new(spec)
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

    fn type_text(rt: &mut Runtime<AppState>, text: &str) {
        rt.key(KeyEvent {
            key: Key::Text(text.to_string()),
            mods: Mods::default(),
        });
        rt.frame(0.0);
    }

    fn wait_for(rt: &mut Runtime<AppState>, what: &str, done: impl Fn() -> bool) {
        let deadline = Instant::now() + Duration::from_secs(10);
        while !done() {
            assert!(Instant::now() < deadline, "timed out waiting for {what}");
            std::thread::sleep(Duration::from_millis(5));
            rt.frame(1.0 / 60.0);
        }
    }

    #[test]
    fn create_record_review_save_export_archive() {
        let root = TempRoot::new("u15-journey");
        let songs = root.path().join("Songs");
        let store = Store::with_root(songs.clone());
        let mut rt = headless(songs.clone());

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
            rt.state.doc.song.as_ref().map(|song| song.sections.len()),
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
                song.sections
                    .iter()
                    .flat_map(|section| section.lines.iter())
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

        // 6. Trim the start by a second and save the version.
        rt.update(|_, tx| tx.focus("trim-start", true));
        rt.frame(0.0);
        for _ in 0..2 {
            rt.key(KeyEvent {
                key: Key::Right,
                mods: Mods::default(),
            });
            rt.frame(0.0);
        }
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
        assert_eq!(
            store.load(id).ok().map(|song| song.name),
            Some("Half Light".to_string()),
            "the rename reached the store"
        );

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
        wait_for(&mut rt, "the exported file", || export.is_file());
        let written = std::fs::read_to_string(&export).unwrap_or_default();
        assert!(
            written.starts_with("[Verse 1]"),
            "section header: {written:?}"
        );
        assert!(written.contains("Half light, half gone"));
        assert!(written.contains("[Verse 2]"), "the added section exports");
        assert!(
            written == plain_text(rt.state.doc.song.as_ref().expect("song"), true),
            "the file is exactly the plain-text projection"
        );

        // 8. Archive the song through the row's overflow menu: the row leaves the library, stays
        // on disk with `archived_at`.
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
        assert!(rt.state.library.songs.is_empty(), "the row was archived");
        assert_eq!(rt.state.library.archived, 1);
        assert_eq!(rt.state.selection, Selection::None);
        let archived = store
            .load(id)
            .unwrap_or_else(|error| panic!("the archived document is still readable: {error}"));
        assert!(
            archived.archived_at.is_some(),
            "archive stamps the document"
        );
        assert!(
            store.song_file(id).is_file(),
            "archive never deletes the file"
        );
    }
}
