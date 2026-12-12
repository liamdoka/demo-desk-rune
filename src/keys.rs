//! Window key bindings and focus precedence.
//!
//! Focused fields handle typing. An active chord edit can consume Undo before the lyric field.
//! Escape dismisses the active surface before reaching playback.

use rune::{Key, KeyEvent, Mods, Tx};

use crate::actions;
use crate::app::{AppState, Selection};
use crate::ui::overlays::OverlayKey;

/// A bare-key row for Settings › Shortcuts.
///
/// Bare keys live outside [`crate::menus::COMMANDS`] because they are capture-guarded and must
/// never be menu equivalents. This table is the single source the page renders, so a new bare
/// binding is listed as soon as it is added here.
pub struct BareKey {
    /// Keycaps as the keycap component draws them.
    pub keys: &'static [&'static str],
    /// What the binding does, in the page's words.
    pub action: &'static str,
}

/// Every bare key `on_key_capture` handles, in the order the page lists them.
pub const BARE_KEYS: &[BareKey] = &[
    BareKey {
        keys: &["Space"],
        action: "Play / pause",
    },
    BareKey {
        keys: &["Esc"],
        action: "Close or stop",
    },
    BareKey {
        keys: &["Return"],
        action: "Rename selection",
    },
    BareKey {
        keys: &["F2"],
        action: "Rename take",
    },
    BareKey {
        keys: &["Delete"],
        action: "Delete selection",
    },
];

/// `AppSpec::on_key`: the unfocused window map (and the focused field's fallback).
///
/// Undo a chord when no field has focus. Redo is owned by the text editor.
pub fn on_key(s: &mut AppState, ev: &KeyEvent, tx: &mut Tx) -> bool {
    !crate::ui::import::owns_input(s, tx)
        && is_undo(ev)
        && !tx.text_focused()
        && crate::ui::chords::undo(s, tx)
}

fn is_undo(ev: &KeyEvent) -> bool {
    ev.is_command('z') && !ev.mods.shift
}

/// `App::on_key_capture`: sheet chord undo and bare keys, before anything with focus sees them.
pub fn on_key_capture(s: &mut AppState, ev: &KeyEvent, tx: &mut Tx) -> bool {
    if crate::ui::import::owns_input(s, tx) {
        return crate::ui::import::on_key(s, ev, tx);
    }
    if s.library.archive_write.is_some() {
        return true;
    }
    // A focused ShortcutRecorder owns every key until it finishes: its physical-input handler
    // sees Escape, Backspace, Tab and Cmd chords before this bare-key map or AppKit's menu.
    if s.shortcuts.recording() {
        if s.screen == crate::app::Screen::Settings
            && s.settings_tab == crate::app::SettingsTab::Shortcuts
        {
            return false;
        }
        s.shortcuts.cancel_recording();
    }
    if ev.key == Key::Escape
        && ev.mods == Mods::default()
        && !s.doc.edit.is_composing()
        && crate::ui::console::cancel_countdown(s, tx)
    {
        return true;
    }
    // ⌘Return is Done from anywhere in Song Details, including inside a focused field.
    // Checked before the typing guard below, which would otherwise hand it to the field.
    if s.overlays.open == Some(OverlayKey::SongDetails)
        && ev.key == Key::Enter
        && ev.mods.cmd
        && !ev.mods.ctrl
        && !ev.mods.alt
    {
        crate::ui::details::done(s, tx);
        return true;
    }
    // Other text fields own their own history, and ⌘Z cancels a composition before undoing.
    if is_undo(ev)
        && tx.focused() == Some("lyrics")
        && !s.doc.edit.is_composing()
        && crate::ui::chords::undo(s, tx)
    {
        return true;
    }
    // A selected chord chip owns its keys even while the sheet has focus (nudge, edit, clear).
    if crate::ui::chords::on_key(s, ev, tx) {
        return true;
    }
    // Typing always wins. This is the whole reason the map is a capture hook: without it a Space
    // typed into the lyric sheet would also start playback.
    if tx.text_focused() {
        return false;
    }
    // A held Space must not toggle the transport at the repeat rate, and a held Delete must not
    // delete a row per frame.
    if tx.key_repeat() {
        return false;
    }
    // Bare keys only: the other ⌘/⌃/⌥ chords belong to the menu or the focused field.
    if ev.mods != Mods::default() {
        return false;
    }

    match &ev.key {
        // Deliberate fix #4: Space works in Focus Mode. The panes are collapsed, but the
        // workspace still owns the take; the console strip's own view is not required.
        Key::Text(text) if text == " " => {
            actions::toggle_playback(s, tx);
            true
        }
        Key::Escape => {
            escape(s, tx);
            true
        }
        // Finder-style rename. The selected take's own row wins; otherwise the key keeps its
        // sidebar meaning (no focus, or focus in the sidebar list).
        Key::Enter if take_row_focused(s, tx) => rename_take(s),
        Key::Enter if returns_to_list(tx) => rename_selection(s, tx),
        // Portable rename shortcut for Windows/Linux muscle memory (macOS keeps Return).
        Key::Function(2) if take_rename_available(s, tx) => rename_take(s),
        // Never while typing (guarded above); the confirm rules live in the owning modules.
        Key::Delete => delete_selection(s, tx),
        _ => false,
    }
}

/// Esc, first matching: a row menu, the topmost overlay, then Settings' Done, then the
/// workspace-only transients, then playback.
fn escape(s: &mut AppState, tx: &mut Tx) {
    // Sidebar and take row menus live in the root overlay layer but not behind `overlays.open`,
    // so they are dismissed explicitly before the shared popover/confirm branch.
    if crate::ui::library::dismiss_menu(s) {
        return;
    }
    if crate::ui::console::dismiss_take_menu(s) {
        return;
    }
    // The toolbar's More menu is a kit menu, not `overlays.open`; its open flag is ours.
    if s.overlays.more {
        s.overlays.more = false;
        return;
    }
    // The overlay layer (`rune_kit::root`) is above every pane: a popover, a confirm dialog.
    if s.overlays.open.is_some() {
        s.overlays.close();
        return;
    }
    // Settings is a screen, not a dialog: Escape is its Done. It comes before the workspace-only
    // transients below because those surfaces are unmounted here; without this order a stale
    // selected chip or take menu would swallow the first Esc (#48).
    if s.screen == crate::app::Screen::Settings {
        crate::ui::settings::done(s, tx);
        return;
    }
    // Take Info comes before the other console popovers: it is the topmost editor, and
    // its staged edits are discarded (never saved) by this close. Focus returns to the
    // take's row, the anchor the popover was opened from.
    if s.console.take_info.is_some() {
        let take = s.console.take_info.as_ref().map(|info| info.take);
        crate::ui::console::close_take_info(s);
        if let Some(take) = take {
            tx.focus(format!("take-{take}"), false);
        }
        return;
    }
    if s.console.input_open {
        s.console.input_open = false;
        return;
    }
    if s.console.metronome_open {
        s.console.metronome_open = false;
        return;
    }
    if s.console.menu_take.take().is_some() {
        return;
    }
    if s.chords.selected.take().is_some() {
        return;
    }
    actions::stop_playback(s, tx);
}

/// Return on the selected row: the method the two owning modules already expose.
fn rename_selection(s: &mut AppState, tx: &mut Tx) -> bool {
    match s.selection {
        Selection::Song(id) => {
            crate::ui::library::begin_rename(s, tx, id);
            true
        }
        Selection::Section { song, section } => {
            // The section outline belongs to the loaded document; a stale id is a no-op.
            if !s.doc.song.as_ref().is_some_and(|doc| doc.id == song) {
                return false;
            }
            crate::ui::details::edit_section(s, section);
            // The editor is the row's rename field, Finder-style: it opens focused.
            tx.focus("section-title", true);
            true
        }
        Selection::None => false,
    }
}

/// Delete the visible subject, through the owning module's verb and its confirm rule.
///
/// Precedence: the take open in review (the console is showing it), then the selected section
/// (a confirm dialog; the domain refuses the last one), then the console's selected take.
fn delete_selection(s: &mut AppState, _tx: &mut Tx) -> bool {
    if let Some(review) = s.console.capture.review() {
        let take = review.take_id;
        crate::ui::console::delete_take(s, take);
        return true;
    }

    // `stage_section` stages the section in the editor draft `request_delete_section` acts on
    // and raises its confirm; a refusal (the last section, or a stale id) falls through.
    if let Selection::Section { song, section } = s.selection
        && crate::ui::library::stage_section(s, song, section)
    {
        return true;
    }

    if let Some(take) = s.console.selected_take {
        crate::ui::console::delete_take(s, take);
        return true;
    }

    false
}

/// Whether Return should be a rename rather than a press on the focused control.
///
/// The sidebar list (and nothing focused) is the source list; a focused button keeps Return for
/// its own activation (`El::press_on_return`).
fn returns_to_list(tx: &Tx) -> bool {
    tx.focused().is_none() || tx.focus_within("sidebar-list")
}

/// Whether focus is on the selected take's own row. Return from a child control (play, menu)
/// stays that control's press.
fn take_row_focused(s: &AppState, tx: &Tx) -> bool {
    let Some(id) = s.console.selected_take else {
        return false;
    };
    let row = format!("take-{id}");
    tx.focused().is_some_and(|focused| focused == row)
}

/// F2 renames the selected take from anywhere in the console, including the fresh review
/// where the row itself is hidden until Done.
fn take_rename_available(s: &AppState, tx: &Tx) -> bool {
    s.console.selected_take.is_some()
        && s.console.renaming.is_none()
        && (tx.focused().is_none() || tx.focus_within("console"))
}

fn rename_take(s: &mut AppState) -> bool {
    let Some(id) = s.console.selected_take else {
        return false;
    };
    if s.console.renaming.is_some() {
        return false;
    }
    crate::ui::console::begin_take_rename(s, id);
    true
}

#[cfg(test)]
mod tests {
    use std::path::Path;

    use rune::{App, AppSpec, Env, Key, KeyEvent, Mods, Runtime};

    use super::*;
    use crate::app::ErrorKind;
    use crate::audio::playback::PlaybackState;
    use crate::store::Store;
    use crate::testsupport::TempRoot;
    use crate::ui::console::Capture;
    use crate::ui::overlays::OverlayKey;
    use crate::ui::save::SaveMachine;

    type Harness = Runtime<AppState>;

    /// A headless app with this file's two hooks, the real shell and no poll (so nothing writes).
    pub(super) fn runtime(state: AppState) -> Harness {
        let spec = AppSpec::<AppState> {
            on_key: Some(on_key),
            ..AppSpec::new(
                "Demo Desk",
                (1180.0, 760.0),
                AppState::default,
                crate::ui::shell::view,
            )
        };
        let mut rt = App::new(spec)
            .init(move || state)
            .on_key_capture(on_key_capture)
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

    /// The shipped library scene with `small_song` loaded, a temp store (never the real one) and
    /// its first take selected, so transport keys have a subject.
    pub(super) fn song_state(root: &TempRoot) -> AppState {
        let mut s = AppState::default();
        crate::ui::library::scene_library(&mut s);
        s.console.store = Some(Store::with_root(root.path()));
        s.console.selected_take = s
            .doc
            .song
            .as_ref()
            .and_then(|song| song.takes.first().map(|take| take.id));
        s
    }

    fn space() -> KeyEvent {
        KeyEvent {
            key: Key::Text(" ".into()),
            mods: Mods::default(),
        }
    }

    pub(super) fn escape() -> KeyEvent {
        KeyEvent {
            key: Key::Escape,
            mods: Mods::default(),
        }
    }

    /// Fires a menu item's action, the headless stand-in for pressing its native equivalent
    /// (AppKit keys cannot be injected in a test; the item and the action are the same pair).
    pub(super) fn fire(rt: &mut Harness, title: &str) {
        let action = crate::menus::command(title)
            .unwrap_or_else(|| panic!("{title} is a menu item"))
            .action;
        rt.update(action);
        rt.frame(0.0);
    }

    fn focus_within(rt: &mut Harness, key: &str) -> bool {
        let mut inside = false;
        rt.update(|_, tx| inside = tx.focus_within(key));
        inside
    }

    fn press(rt: &mut Harness, key: Key, mods: Mods) {
        rt.key(KeyEvent { key, mods });
        rt.frame(0.0);
    }

    fn undo_key(rt: &mut Harness) {
        press(
            rt,
            Key::Command('z'),
            Mods {
                cmd: true,
                ..Mods::default()
            },
        );
    }

    fn first_chord(rt: &Harness) -> &crate::domain::Chord {
        &rt.state.doc.song.as_ref().expect("fixture").lines[0].chords[0]
    }

    fn focus_lyrics_end(rt: &mut Harness) {
        rt.update(|s, tx| {
            s.doc.edit.set_caret(s.doc.edit.text.len());
            tx.focus("lyrics", false);
        });
        rt.frame(0.0);
    }

    #[test]
    fn cmd_z_undoes_inline_chord_rename_before_older_lyrics() {
        let root = TempRoot::new("keys-chord-rename-undo");
        let mut rt = runtime(song_state(&root));
        focus_lyrics_end(&mut rt);
        let before = rt.state.doc.edit.text.clone();
        press(&mut rt, Key::Text("x".into()), Mods::default());
        let edited = rt.state.doc.edit.text.clone();
        assert_ne!(edited, before);

        rt.click("chord-pill-0-0");
        rt.frame(0.0);
        press(&mut rt, Key::Enter, Mods::default());
        rt.frame(0.0);
        assert!(focus_within(&mut rt, "inline-chord-field"));
        press(&mut rt, Key::Text("D".into()), Mods::default());
        press(&mut rt, Key::Enter, Mods::default());
        assert!(focus_within(&mut rt, "lyrics"));
        assert_eq!(first_chord(&rt).name, "D");

        undo_key(&mut rt);
        assert_eq!(first_chord(&rt).name, "E/B");
        assert_eq!(rt.state.doc.edit.text, edited);
        undo_key(&mut rt);
        assert_eq!(rt.state.doc.edit.text, before);
    }

    #[test]
    fn arrow_nudge_arms_autosave_and_cmd_z_undoes_it_from_the_sheet() {
        let root = TempRoot::new("keys-chord-nudge-save");
        let mut rt = runtime(song_state(&root));
        rt.click("chord-pill-0-0");
        rt.frame(0.0);
        assert_eq!(first_chord(&rt).at, 0);

        press(&mut rt, Key::Left, Mods::default());
        assert_eq!(first_chord(&rt).at, 0);
        assert_eq!(
            rt.state.save,
            SaveMachine::Idle,
            "an edge nudge changes nothing"
        );
        press(&mut rt, Key::Right, Mods::default());
        assert_eq!(first_chord(&rt).at, 1);
        assert!(matches!(
            rt.state.save,
            SaveMachine::Dirty { attempt: 1, .. }
        ));

        focus_lyrics_end(&mut rt);
        assert!(focus_within(&mut rt, "lyrics"));
        undo_key(&mut rt);
        assert_eq!(first_chord(&rt).at, 0);
        assert!(matches!(
            rt.state.save,
            SaveMachine::Dirty { attempt: 2, .. }
        ));
    }

    #[test]
    fn cmd_z_prefers_newer_lyric_history_even_when_the_text_matches() {
        let root = TempRoot::new("keys-chord-undo-generation");
        let mut rt = runtime(song_state(&root));
        rt.click("chord-pill-0-0");
        rt.frame(0.0);
        press(&mut rt, Key::Right, Mods::default());
        press(&mut rt, Key::Escape, Mods::default());
        assert_eq!(first_chord(&rt).at, 1);

        focus_lyrics_end(&mut rt);
        let before = rt.state.doc.edit.text.clone();
        press(&mut rt, Key::Text("x".into()), Mods::default());
        press(&mut rt, Key::Backspace, Mods::default());
        assert_eq!(rt.state.doc.edit.text, before);

        undo_key(&mut rt);
        assert_eq!(rt.state.doc.edit.text, before + "x");
        assert_eq!(first_chord(&rt).at, 1);
    }

    #[test]
    fn cmd_z_does_not_retry_a_failed_chord_reversal() {
        let root = TempRoot::new("keys-chord-undo-failure");
        let mut rt = runtime(song_state(&root));
        rt.click("chord-pill-0-0");
        rt.frame(0.0);
        press(&mut rt, Key::Right, Mods::default());
        assert_eq!(first_chord(&rt).at, 1);
        focus_lyrics_end(&mut rt);

        // Simulate an invalid move delta: its moved chip is gone without a sheet edit.
        let moved = first_chord(&rt).clone();
        rt.update(|s, _| {
            s.doc.song.as_mut().expect("fixture").lines[0]
                .chords
                .remove(0);
        });
        undo_key(&mut rt);
        assert_eq!(rt.state.save.attempt(), Some(1));
        rt.update(move |s, _| {
            s.doc.song.as_mut().expect("fixture").lines[0]
                .chords
                .insert(0, moved);
        });
        undo_key(&mut rt);
        assert_eq!(first_chord(&rt).at, 1, "the same delta was not retried");
        assert_eq!(rt.state.save.attempt(), Some(1));
    }

    #[test]
    fn space_is_inert_while_typing() {
        let root = TempRoot::new("keys-space");
        let mut rt = runtime(song_state(&root));

        // Focus the sheet directly: a click at the field's centre can land on a chord chip,
        // which deliberately takes the next printable key as an edit prefill.
        rt.update(|s, tx| {
            s.chords.selected = None;
            tx.focus("lyrics", false);
        });
        rt.frame(0.0);
        let before = rt.state.doc.edit.text.clone();

        rt.key(space());
        rt.frame(0.0);

        assert_eq!(
            rt.state.doc.edit.text.len(),
            before.len() + 1,
            "the space went into the lyrics"
        );
        assert_eq!(
            rt.state.audio.playback.state(),
            PlaybackState::Idle,
            "playback never started"
        );
        assert!(
            rt.state.error.is_none(),
            "and nothing was auditioned behind the field"
        );

        // The same key with no field focused is the console's transport. The fixture take's file
        // does not exist under the temp store, so the audition reports it instead of playing.
        let mut rt = runtime(song_state(&root));
        rt.key(space());
        rt.frame(0.0);
        assert!(
            matches!(&rt.state.error, Some(error) if error.kind == ErrorKind::MissingFile),
            "Space reached the transport"
        );
    }

    #[test]
    fn space_and_the_strip_play_are_inert_during_a_take() {
        let root = TempRoot::new("keys-space-recording");
        let mut s = song_state(&root);
        s.console.capture = Capture::recording_for_test();
        let mut rt = runtime(s);

        rt.key(space());
        rt.frame(0.0);
        assert!(
            rt.state.console.capture.is_recording(),
            "Space did not touch the live take"
        );
        assert_eq!(
            rt.state.audio.playback.state(),
            PlaybackState::Idle,
            "Space started no second audio path"
        );
        assert!(
            matches!(&rt.state.error, Some(error) if error.kind == ErrorKind::CaptureBusy),
            "the refused transport leaves an inline hint instead of a silent no-op: {:?}",
            rt.state.error
        );

        // No strip competes with the recording sheet while a take is live.
        assert!(
            rt.find("strip-play").is_none(),
            "no shared transport during a take"
        );
        assert_eq!(rt.state.audio.playback.state(), PlaybackState::Idle);
        assert!(rt.state.console.capture.is_recording());
    }

    /// Mono 16-bit WAV; `AudioClip` decodes it without a codec feature.
    fn write_wav(path: &Path, seconds: f64) {
        const RATE: u32 = 8_000;
        let frames = (seconds * f64::from(RATE)).round() as u32;
        let data_len = frames * 2;
        let mut bytes = Vec::with_capacity(44 + data_len as usize);
        bytes.extend_from_slice(b"RIFF");
        bytes.extend_from_slice(&(36 + data_len).to_le_bytes());
        bytes.extend_from_slice(b"WAVEfmt ");
        bytes.extend_from_slice(&16u32.to_le_bytes());
        bytes.extend_from_slice(&1u16.to_le_bytes()); // PCM
        bytes.extend_from_slice(&1u16.to_le_bytes()); // mono
        bytes.extend_from_slice(&RATE.to_le_bytes());
        bytes.extend_from_slice(&(RATE * 2).to_le_bytes());
        bytes.extend_from_slice(&2u16.to_le_bytes());
        bytes.extend_from_slice(&16u16.to_le_bytes()); // bits per sample
        bytes.extend_from_slice(b"data");
        bytes.extend_from_slice(&data_len.to_le_bytes());
        for frame in 0..frames {
            let sample = ((frame as f32 * 0.05).sin() * 0.2 * f32::from(i16::MAX)) as i16;
            bytes.extend_from_slice(&sample.to_le_bytes());
        }
        std::fs::create_dir_all(path.parent().expect("take folder")).expect("take folder");
        std::fs::write(path, bytes).expect("wav fixture");
    }

    #[test]
    fn space_in_review_plays_and_pauses_the_draft() {
        let root = TempRoot::new("keys-space-review");
        let mut s = song_state(&root);
        let (song_id, file, id) = {
            let song = s.doc.song.as_ref().expect("song");
            let take = &song.takes[0];
            (song.id, take.file.clone(), take.id)
        };
        let store = s.console.store().expect("temp store");
        write_wav(&store.take_path(song_id, &file), 2.0);
        // An existing review whose draft differs from the stored full trim.
        s.console.capture = Capture::Review(crate::ui::console::Review::new(
            id,
            0.5,
            1.5,
            2.0,
            vec![0.5; 160],
        ));
        let mut rt = runtime(s);
        assert!(rt.find("strip-play").is_none(), "no shared strip in review");
        assert!(
            rt.find("review-play").is_some(),
            "the sheet transport mounts"
        );

        rt.key(space());
        rt.frame(0.0);
        assert_eq!(
            rt.state.audio.playback.state(),
            PlaybackState::Playing,
            "Space plays from a review"
        );
        assert_eq!(
            rt.state.audio.playback.trim(),
            (0.5, 1.5),
            "Space auditions the draft, not the stored trim"
        );

        rt.key(space());
        rt.frame(0.0);
        assert_eq!(
            rt.state.audio.playback.state(),
            PlaybackState::Paused,
            "Space pauses while the draft plays"
        );

        rt.key(space());
        rt.frame(0.0);
        assert_eq!(
            rt.state.audio.playback.state(),
            PlaybackState::Playing,
            "Space resumes the paused draft"
        );
    }

    #[test]
    fn esc_closes_popover_before_stopping_playback() {
        let root = TempRoot::new("keys-esc");
        let mut rt = runtime(song_state(&root));

        // A failed audition is the observable "playback is loaded": `stop()` returns it to Idle.
        rt.update(|s, _| {
            let missing = Path::new("/nonexistent-take.m4a");
            assert!(s.audio.playback.audition(missing, (0.0, 0.0)).is_err());
        });
        rt.frame(0.0);
        assert!(matches!(
            rt.state.audio.playback.state(),
            PlaybackState::Failed(_)
        ));

        rt.update(|s, _| s.overlays.open(OverlayKey::SongDetails));
        rt.frame(0.0);
        rt.key(escape());
        rt.frame(0.0);
        assert_eq!(
            rt.state.overlays.open, None,
            "Esc closes the topmost overlay"
        );
        assert!(
            matches!(rt.state.audio.playback.state(), PlaybackState::Failed(_)),
            "and leaves playback alone"
        );

        rt.key(escape());
        rt.frame(0.0);
        assert_eq!(
            rt.state.audio.playback.state(),
            PlaybackState::Idle,
            "the next Esc stops playback"
        );
    }

    #[test]
    fn cmd_return_is_done_from_inside_a_details_field() {
        let root = TempRoot::new("keys-details-done");
        let mut state = song_state(&root);
        // A real store, so Done's flush can prove the commit reached disk.
        state.doc.store = Some(Store::with_root(root.path().join("Songs")));
        let mut rt = runtime(state);
        rt.update(|s, _| crate::ui::details::open(s));
        rt.frame(0.0);
        rt.update(|s, _| {
            s.details.artist = rune::TextEdit::new("Low Tide");
            s.details.artist.set_caret(0);
        });
        rt.update(|_, tx| tx.focus("details-artist", true));
        rt.frame(0.0);

        rt.key(KeyEvent {
            key: Key::Enter,
            mods: Mods {
                cmd: true,
                ..Mods::default()
            },
        });
        rt.frame(0.0);

        assert_eq!(rt.state.overlays.open, None, "⌘Return closes the popover");
        assert_eq!(
            rt.state
                .doc
                .song
                .as_ref()
                .and_then(|song| song.artist.clone()),
            Some("Low Tide".to_owned()),
            "the focused field is committed first"
        );
        assert!(
            rt.state.doc.writes >= 1,
            "Done flushes the committed edit before closing"
        );
        assert!(
            !matches!(rt.state.save, SaveMachine::Dirty { .. }),
            "nothing is left waiting behind the closed popover"
        );

        // Plain Return still submits only its own field and leaves the popover open.
        rt.update(|s, _| crate::ui::details::open(s));
        rt.frame(0.0);
        rt.update(|_, tx| tx.focus("details-artist", true));
        rt.frame(0.0);
        rt.key(KeyEvent {
            key: Key::Enter,
            mods: Mods::default(),
        });
        rt.frame(0.0);
        assert_eq!(
            rt.state.overlays.open,
            Some(OverlayKey::SongDetails),
            "Return does not close details"
        );
    }

    /// A row menu opened with a real secondary click is dismissed by Escape, which must not fall
    /// through to the transport. The second Escape still stops playback.
    #[test]
    fn esc_closes_a_take_row_menu_without_stopping_playback() {
        let root = TempRoot::new("keys-esc-take-menu");
        let mut rt = runtime(song_state(&root));
        let take = rt.state.doc.song.as_ref().expect("fixture").takes[0].id;
        let (x, y) = rt
            .find(&format!("take-{take}"))
            .unwrap_or_else(|| panic!("the take row is mounted"));
        rt.secondary_down(x, y);
        rt.secondary_up(x, y);
        rt.frame(0.0);
        rt.frame(0.0);
        assert!(
            rt.state.console.take_context.is_some(),
            "the take menu opened"
        );

        // A failed audition is the observable "playback is loaded": `stop()` returns it to Idle.
        rt.update(|s, _| {
            let missing = Path::new("/nonexistent-take.m4a");
            assert!(s.audio.playback.audition(missing, (0.0, 0.0)).is_err());
        });
        rt.frame(0.0);

        rt.key(escape());
        rt.frame(0.0);
        assert!(
            rt.state.console.take_context.is_none(),
            "Esc closed the row menu"
        );
        assert!(
            matches!(rt.state.audio.playback.state(), PlaybackState::Failed(_)),
            "and left playback alone"
        );

        rt.key(escape());
        rt.frame(0.0);
        assert_eq!(
            rt.state.audio.playback.state(),
            PlaybackState::Idle,
            "the next Esc stops playback"
        );
    }

    /// Take Info is the topmost console editor: one Esc discards it (focus back on the
    /// take's row) before the Input & Mix / Metronome popovers underneath are touched.
    #[test]
    fn esc_closes_take_info_before_the_other_console_popovers() {
        let root = TempRoot::new("keys-esc-take-info");
        let mut rt = runtime(song_state(&root));
        let take = rt.state.doc.song.as_ref().expect("fixture").takes[0].id;
        rt.update(|s, _| {
            crate::ui::console::open_take_info(s, take);
            s.console.input_open = true;
            s.console.metronome_open = true;
        });
        rt.frame(0.0);
        assert!(rt.state.console.take_info.is_some(), "the editor is open");

        rt.key(escape());
        rt.frame(0.0);

        assert!(rt.state.console.take_info.is_none(), "Esc closed Take Info");
        assert!(rt.state.console.input_open, "Input & Mix is untouched");
        assert!(rt.state.console.metronome_open, "Metronome is untouched");
        // Focus returns into the row (its menu button here: the play key is disabled
        // for the fixture's missing file, so the anchor return lands on the next
        // enabled control in the row).
        let focused = rt.presented_focus_key();
        assert!(
            matches!(focused, Some(key) if key == format!("take-{take}") || key == format!("take-menu-{take}")),
            "focus returns to the row/menu, got {focused:?}"
        );
    }

    /// Return on the selected take's own row is Finder-style rename; the field mounts focused.
    #[test]
    fn return_on_the_selected_take_row_opens_inline_rename() {
        let root = TempRoot::new("keys-take-rename-return");
        let mut rt = runtime(song_state(&root));
        let take = rt.state.doc.song.as_ref().expect("fixture").takes[0].id;
        rt.click(&format!("take-{take}"));
        rt.frame(0.0);
        assert!(rt.state.console.reviewing().is_none());

        rt.key(KeyEvent {
            key: Key::Enter,
            mods: Mods::default(),
        });
        rt.frame(0.0);

        assert_eq!(rt.state.console.renaming, Some(take));
        assert!(
            rt.find(&format!("take-rename-field-{take}")).is_some(),
            "the title became an editable field"
        );
    }

    /// While a Settings shortcut recorder is active, the window map leaves every key to the
    /// focused recorder. Escape must not become Settings' Done, and Cmd chords must not be
    /// swallowed here.
    #[test]
    fn shortcut_recording_owns_the_key_map() {
        let root = TempRoot::new("keys-shortcut-recording");
        let mut rt = runtime(song_state(&root));
        rt.update(|s, _| {
            s.screen = crate::app::Screen::Settings;
            s.settings_tab = crate::app::SettingsTab::Shortcuts;
            s.shortcuts.recorder_mut("file.save").begin();
        });
        rt.frame(0.0);

        rt.key(escape());
        rt.frame(0.0);
        assert_eq!(
            rt.state.screen,
            crate::app::Screen::Settings,
            "Escape was left to the recorder, not handled as Settings' Done"
        );
        assert!(
            rt.state.shortcuts.recording(),
            "the recorder still owns the next key"
        );
    }

    /// In the real app hook order, a focused Settings recorder sees Escape before the bare-key
    /// map (which would otherwise close Settings): the first Esc cancels capture, the next closes.
    #[test]
    fn escape_cancels_settings_shortcut_capture_before_closing_settings() {
        let root = TempRoot::new("keys-shortcut-escape");
        let mut rt = runtime(song_state(&root));
        rt.update(crate::actions::open_settings);
        rt.frame(0.0);
        rt.click("settings-tab-shortcuts");
        rt.frame(0.0);
        rt.click("settings-shortcut-record-file.save");
        rt.frame(0.0);
        assert!(rt.state.shortcuts.recording());

        rt.key_with(escape(), rune::PhysicalKeyCode::Escape, None);
        rt.frame(0.0);
        assert_eq!(
            rt.state.screen,
            crate::app::Screen::Settings,
            "the first Esc went to the recorder, not Settings"
        );
        assert!(
            !rt.state.shortcuts.recording(),
            "the recorder cancelled its capture"
        );
        // Release the cancelling key so the recorder stops swallowing its repeats.
        rt.physical_input(rune::PhysicalInput::Key {
            key: rune::PhysicalKeyCode::Escape,
            mods: Mods::default(),
            pressed: false,
            repeat: false,
            text: None,
            consumed_mods: Mods::default(),
        });
        rt.frame(0.0);

        rt.key_with(escape(), rune::PhysicalKeyCode::Escape, None);
        rt.frame(0.0);
        assert_eq!(
            rt.state.screen,
            crate::app::Screen::Workspace,
            "the next Esc is Settings' Done"
        );
    }

    /// F2 is the portable take-rename shortcut, even with no focus.
    #[test]
    fn f2_renames_the_selected_take() {
        let root = TempRoot::new("keys-take-rename-f2");
        let mut rt = runtime(song_state(&root));
        let take = rt.state.doc.song.as_ref().expect("fixture").takes[0].id;

        rt.key(KeyEvent {
            key: Key::Function(2),
            mods: Mods::default(),
        });
        rt.frame(0.0);

        assert_eq!(rt.state.console.renaming, Some(take));
        assert!(rt.find(&format!("take-rename-field-{take}")).is_some());
    }

    #[test]
    fn esc_closes_the_library_row_menu() {
        let root = TempRoot::new("keys-esc-library-menu");
        let mut rt = runtime(song_state(&root));
        let song = rt.state.library.songs[0].id;
        let (x, y) = rt
            .find(&format!("song-{song}"))
            .unwrap_or_else(|| panic!("the song row is mounted"));
        rt.secondary_down(x, y);
        rt.secondary_up(x, y);
        rt.frame(0.0);
        rt.frame(0.0);
        assert!(
            matches!(rt.state.selection, Selection::Song(id) if id == song),
            "the right-click selected the row"
        );
        assert!(rt.state.library.menu.is_some(), "the song menu opened");

        rt.key(escape());
        rt.frame(0.0);
        assert!(rt.state.library.menu.is_none(), "Esc closed the row menu");
        assert!(
            matches!(rt.state.selection, Selection::Song(id) if id == song),
            "and kept the row selection"
        );
    }

    #[test]
    fn cmd_r_records_in_focus_mode() {
        let root = TempRoot::new("keys-record");
        let mut s = song_state(&root);
        assert!(crate::ui::shell::set_focus_mode(&mut s, true));
        let mut rt = runtime(s);

        fire(&mut rt, "Record");

        assert!(rt.state.focus_mode, "Record does not leave Focus Mode");
        assert_eq!(rt.state.console.attempt, 1, "the workspace started a take");
        assert!(
            !matches!(rt.state.console.capture, Capture::Armed),
            "the console pane is collapsed, but the recorder is not idle"
        );
    }

    #[test]
    fn cmd_f_focuses_search() {
        let root = TempRoot::new("keys-find");
        let mut rt = runtime(song_state(&root));

        // From the sheet, with the lyric field focused: ⌘F still wins.
        rt.click("lyrics");
        rt.frame(0.0);
        assert!(!focus_within(&mut rt, "song-search"));
        fire(&mut rt, "Search Songs");
        assert!(
            focus_within(&mut rt, "song-search"),
            "⌘F puts the caret in the library search"
        );

        // From Focus Mode the sidebar (and the field) is unmounted: ⌘F brings it back, then
        // focuses it.
        rt.update(crate::actions::toggle_focus_mode);
        rt.frame(0.0);
        assert!(rt.state.focus_mode);
        assert!(
            !focus_within(&mut rt, "song-search"),
            "the sidebar is collapsed"
        );
        fire(&mut rt, "Search Songs");
        assert!(!rt.state.focus_mode, "Search leaves Focus Mode");
        assert!(focus_within(&mut rt, "song-search"));
    }
}

#[cfg(test)]
mod settings_screen_keys {
    use super::tests::{escape, fire, runtime, song_state};
    use crate::app::Screen;
    use crate::testsupport::TempRoot;
    use crate::ui::console::Capture;

    #[test]
    fn escape_is_done_on_the_settings_screen() {
        let root = TempRoot::new("keys-settings-escape");
        let mut rt = runtime(song_state(&root));

        fire(&mut rt, "Settings…");
        assert_eq!(rt.state.screen, Screen::Settings, "⌘, opens the screen");

        rt.key(escape());
        rt.frame(0.0);
        assert_eq!(rt.state.screen, Screen::Workspace, "Esc is Done");

        // A second Esc is the transport's again.
        rt.key(escape());
        rt.frame(0.0);
        assert_eq!(rt.state.screen, Screen::Workspace);
    }

    /// #47: a live take's only stop control lives in the console, so Settings must not replace
    /// it. ⌘, leaves both the screen and the capture state untouched.
    #[test]
    fn settings_is_refused_during_a_take() {
        let root = TempRoot::new("keys-settings-take");
        let mut rt = runtime(song_state(&root));
        rt.update(|s, _| s.console.capture = Capture::recording_for_test());
        rt.frame(0.0);

        fire(&mut rt, "Settings…");
        assert_eq!(
            rt.state.screen,
            Screen::Workspace,
            "⌘, is refused while a take is live"
        );
        assert!(
            rt.state.console.capture.is_recording(),
            "the capture state is unchanged"
        );
        assert!(rt.find("workspace").is_some(), "the console stays visible");
        assert!(rt.find("settings-screen").is_none());
    }

    /// #48: a chip selected before ⌘, is a workspace transient. Opening Settings clears it, and
    /// Done is still one Esc away.
    #[test]
    fn chip_then_settings_then_escape_returns_in_one_press() {
        let root = TempRoot::new("keys-settings-chip");
        let mut rt = runtime(song_state(&root));

        rt.click("chord-pill-0-0");
        rt.frame(0.0);
        assert!(rt.state.chords.selected.is_some(), "a chip is selected");

        fire(&mut rt, "Settings…");
        assert_eq!(rt.state.screen, Screen::Settings);
        assert_eq!(
            rt.state.chords.selected, None,
            "Settings clears the hidden workspace selection on open"
        );

        rt.key(escape());
        rt.frame(0.0);
        assert_eq!(
            rt.state.screen,
            Screen::Workspace,
            "the first Esc is Done, not an invisible deselect"
        );
    }

    /// The ordering itself: even a workspace transient that somehow survives on the screen must
    /// not steal Esc from Settings.
    #[test]
    fn escape_checks_settings_before_workspace_transients() {
        let root = TempRoot::new("keys-settings-order");
        let mut rt = runtime(song_state(&root));

        fire(&mut rt, "Settings…");
        assert_eq!(rt.state.screen, Screen::Settings);
        rt.update(|s, _| {
            s.chords.selected = Some((0, 0));
            s.console.input_open = true;
            s.console.menu_take = s.console.selected_take;
        });
        rt.frame(0.0);

        rt.key(escape());
        rt.frame(0.0);
        assert_eq!(
            rt.state.screen,
            Screen::Workspace,
            "Settings' Done runs before the workspace-only branches"
        );
    }

    /// Take Info anchors to a workspace row, so opening Settings clears it (like the
    /// other workspace transients) and the first Esc there is still Done.
    #[test]
    fn settings_clears_an_open_take_info_editor() {
        let root = TempRoot::new("keys-settings-take-info");
        let mut rt = runtime(song_state(&root));
        let take = rt.state.doc.song.as_ref().expect("fixture").takes[0].id;
        rt.update(|s, _| crate::ui::console::open_take_info(s, take));
        rt.frame(0.0);
        assert!(rt.state.console.take_info.is_some(), "the editor is open");

        fire(&mut rt, "Settings…");
        assert_eq!(rt.state.screen, Screen::Settings);
        assert!(
            rt.state.console.take_info.is_none(),
            "Settings clears the editor on open"
        );

        rt.key(escape());
        rt.frame(0.0);
        assert_eq!(
            rt.state.screen,
            Screen::Workspace,
            "the first Esc is Done, not an invisible editor close"
        );
    }

    #[test]
    fn escape_closes_the_toolbar_more_menu_first() {
        let root = TempRoot::new("keys-more-escape");
        let mut rt = runtime(song_state(&root));

        rt.click("toolbar-more");
        rt.frame(0.0);
        assert!(rt.state.overlays.more, "the More menu opened");

        rt.key(escape());
        rt.frame(0.0);
        assert!(!rt.state.overlays.more, "Esc closed the menu");
        assert_eq!(
            rt.state.screen,
            Screen::Workspace,
            "and did not leave the workspace"
        );
    }
}
