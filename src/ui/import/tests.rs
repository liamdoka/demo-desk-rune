use super::*;
use crate::{store::Store, testsupport::TempRoot};
use rune::{Env, Runtime};

fn runtime(root: &TempRoot) -> Runtime<AppState> {
    let mut s = AppState::default();
    scene(&mut s);
    s.doc.store = Some(Store::with_root(root.path().join("Songs")));
    let mut rt = Runtime::new(
        s,
        crate::ui::view,
        (1180.0, 760.0),
        Env {
            system_dark: false,
            scale: 1.0,
        },
    );
    rt.frame(0.0);
    rt
}

#[test]
fn correct_preview_create_and_reopen() {
    let root = TempRoot::new("import-review");
    let mut rt = runtime(&root);
    let store = sheet::store(&rt.state).unwrap();
    assert!(rt.find("import-image").is_some());
    rt.click("import-toggle");
    rt.frame(0.0);
    rt.update(|s, tx| {
        tx.focus("import-markup", false);
        let edit = &mut s.import.markup;
        edit.set_selection(0, edit.text.len());
    });
    rt.frame(0.0);
    rt.key(KeyEvent {
        key: Key::Text("{Intro}\n[G][C][G]\n{Chorus}\nCafé [D/F#]lights".into()),
        mods: Mods::default(),
    });
    rt.frame(0.0);
    rt.click("import-toggle");
    rt.frame(0.0);
    assert!(rt.find("import-section-1").is_some());
    assert!(rt.find("import-chord-1-0").is_some());
    assert!(!store.root().exists());
    rt.click("import-create");
    rt.frame(0.0);
    assert!(rt.find("lyrics").is_some());
    let id = rt.state.selection.song_id().unwrap();
    let saved = store.load(id).unwrap();
    assert_eq!(saved.name, "Hall Light");
    assert_eq!(saved.lines.len(), 2);
    assert_eq!(saved.lines[0].chords.len(), 3);
    assert!(saved.lines[0].chords[2].repeated);
    assert_eq!(saved.lines[1].chords[0].at, 6);
    assert_eq!(saved.lines[1].lyrics, "Café lights");
    assert!(saved.lines.iter().all(|line| !line.id.is_nil()));
    assert_eq!(rt.state.library.songs.len(), 1);
}

#[test]
fn cancelled_recognition_cannot_replace_an_open_song() {
    let root = TempRoot::new("import-cancel");
    let mut rt = runtime(&root);
    let song = crate::domain::fixtures::small_song();
    rt.state.doc.open(song.clone());
    rt.state.import.phase = Phase::Reading(Uuid::nil());
    let lifetime = Arc::downgrade(&rt.state.import.lifetime);
    rt.invalidate();
    rt.frame(0.0);
    rt.click("import-cancel");
    rt.frame(0.0);
    assert!(lifetime.upgrade().is_none());
    assert!(!rt.state.import.update(Uuid::nil(), Update::Progress(0.9)));
    rt.update(|s, tx| assert!(!land(s, tx, Uuid::nil(), String::new(), Err("late".into()))));
    assert_eq!(rt.state.doc.song.as_ref(), Some(&song));
    assert!(!rt.state.import.active());
    assert!(!sheet::store(&rt.state).unwrap().root().exists());
}

#[test]
fn progress_is_scoped_to_the_current_recognition_request() {
    let mut s = AppState::default();
    scene_preparing(&mut s);
    let id = Uuid::nil();
    let draft = &mut s.import;
    assert!(!draft.update(Uuid::new_v4(), Update::Image(import::scene_image())));
    assert!(draft.stage == Stage::Preparing);
    assert!(draft.update(id, Update::Image(import::scene_image())));
    assert!(!draft.update(id, Update::Progress(0.0)));
    assert!(draft.stage == Stage::Recognizing(None));
    assert!(draft.update(id, Update::Progress(0.58)));
    for value in [f32::NAN, 0.3, 1.25] {
        assert!(!draft.update(id, Update::Progress(value)));
    }
    assert!(draft.stage == Stage::Recognizing(Some(0.58)));
    assert!(draft.update(id, Update::Formatting));
    assert!(!draft.update(id, Update::Progress(1.0)));
    assert!(draft.stage == Stage::Formatting);
}

#[test]
fn new_selection_wins_over_an_in_flight_import() {
    let root = TempRoot::new("import-navigation");
    let mut rt = runtime(&root);
    let imported = crate::domain::fixtures::small_song();
    let next = Uuid::new_v4();
    rt.update(|s, tx| {
        s.import.phase = Phase::Saving(imported.id);
        s.selection = Selection::Song(next);
        s.doc.pending_song = Some(next);
        assert!(finish_create(s, tx, imported.id, &Ok(imported.clone())));
    });
    assert_eq!(rt.state.selection.song_id(), Some(next));
    assert_eq!(rt.state.doc.pending_song, Some(next));
    assert_eq!(rt.state.library.songs[0].id, imported.id);
    assert!(!rt.state.import.active());
}

#[test]
fn failed_create_keeps_review_and_no_phantom_row() {
    let root = TempRoot::new("import-failure");
    let mut rt = runtime(&root);
    std::fs::write(root.path().join("Songs"), b"not a directory").unwrap();
    rt.click("import-create");
    rt.frame(0.0);
    assert!(rt.find("import-validation").is_some());
    assert!(rt.state.library.songs.is_empty());
    assert!(rt.state.import.active());
    assert!(!rt.state.import.lines.is_empty());
}

#[test]
fn appends_screenshots_to_the_open_song_without_renaming_it() {
    let root = TempRoot::new("import-append");
    let mut rt = runtime(&root);
    let store = sheet::store(&rt.state).unwrap();
    let original = crate::domain::fixtures::small_song();
    let line_ids: std::collections::HashSet<_> =
        original.lines.iter().map(|line| line.id).collect();
    rt.update(|s, _| {
        s.doc.store = Some(store.clone());
        s.selection = Selection::Song(original.id);
        s.doc.open(original.clone());
        // An unsaved edit in the live sheet must reach the document before the append rebuild.
        let edited =
            s.doc
                .edit
                .text
                .replacen("covered in silver,", "covered in silver and gold,", 1);
        s.doc.edit.replace_text(edited);
        s.import.markup = TextEdit::new("[G]A page that starts mid-verse\n[C]and keeps going");
        s.import.target = Target::Current;
        s.import.validate();
    });
    rt.frame(0.0);
    assert!(rt.find("import-target/segment1").is_some());
    assert!(rt.find("import-append").is_some());
    rt.click("import-append");
    rt.frame(0.0);

    assert!(!rt.state.import.active());
    let saved = store.load(original.id).unwrap();
    assert_eq!(saved.name, original.name);
    assert_eq!(saved.capo, original.capo);
    assert_eq!(saved.lines[1].lyrics, "covered in silver and gold,");
    assert_eq!(saved.lines.len(), original.lines.len() + 2);
    assert_eq!(
        saved.sections().len(),
        original.sections().len(),
        "an unmarked page continues the last section"
    );
    let appended = &saved.lines[original.lines.len()..];
    assert!(appended.iter().all(|line| line.section.is_none()));
    assert_eq!(appended[0].lyrics, "A page that starts mid-verse");
    assert_eq!(appended[0].chords[0].name, "G");
    assert_eq!(appended[1].lyrics, "and keeps going");
    assert_eq!(appended[1].chords[0].name, "C");
    assert!(
        appended
            .iter()
            .all(|line| !line.id.is_nil() && !line_ids.contains(&line.id)),
        "appended lines get fresh ids"
    );

    // A second screenshot can start a new section on the same song.
    rt.update(|s, _| {
        s.import = Import {
            phase: Phase::Review,
            markup: TextEdit::new("{Outro}\n[E]One more page"),
            target: Target::Current,
            ..Default::default()
        };
        s.import.validate();
    });
    rt.frame(0.0);
    rt.click("import-append");
    rt.frame(0.0);

    let saved = store.load(original.id).unwrap();
    assert_eq!(saved.lines.len(), original.lines.len() + 3);
    assert_eq!(saved.sections().len(), original.sections().len() + 1);
    assert_eq!(saved.name, original.name);
    let outro = saved.lines.last().unwrap();
    assert_eq!(outro.lyrics, "One more page");
    assert_eq!(outro.section.as_ref().unwrap().title, "Outro");
    assert_eq!(
        outro.section.as_ref().unwrap().kind,
        crate::domain::SectionKind::Outro
    );
}

#[test]
fn append_is_refused_without_an_open_song() {
    let root = TempRoot::new("import-append-missing");
    let mut rt = runtime(&root);
    rt.update(|s, _| {
        s.import.target = Target::Current;
        s.import.validate();
    });
    rt.frame(0.0);
    assert!(rt.find("import-append").is_some());
    assert!(rt.find("import-target/segment1").is_some());
    rt.click("import-append");
    rt.frame(0.0);
    assert!(rt.state.import.active());
    assert!(
        rt.state.import.error.is_none(),
        "the disabled action never ran"
    );
}
