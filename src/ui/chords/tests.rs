//! Headless chord geometry and interaction tests.

use rune::text::measure;
use rune::{Cx, El, Env, Ime, Key, KeyEvent, Mods, Runtime, TextEdit, Tx, col, text_input};

use crate::app::AppState;
use crate::domain::{Chord, ChordDisplay, Line, fixtures};
use crate::theme;
use crate::ui::chords::{self, DragState, lane};

fn view(s: &AppState, cx: &mut Cx<AppState>) -> El {
    let mut field = text_input(&s.doc.edit, theme::body_style(s.text_scale, false))
        .key("lyrics")
        .label("Song lyrics and chords")
        .w(680.0)
        .color(theme::kit(crate::schemes::DEFAULT, true).c.text_base)
        .on_edit(|s: &mut AppState| &mut s.doc.edit);
    for (at, gap) in crate::ui::sheet::paragraph_gaps(s) {
        field = field.line_widget(at, gap, col().a11y_hidden());
    }
    let body = col()
        .key("sheet-body")
        .w_full()
        .px(theme::metrics::TEXT_INSET.0)
        .py(theme::metrics::TEXT_INSET.1)
        .child(chords::decorate(s, cx, field));
    rune_kit::root(body, chords::layer(s, cx))
}

fn runtime(state: AppState) -> Runtime<AppState> {
    runtime_in(state, true)
}

fn runtime_in(mut state: AppState, dark: bool) -> Runtime<AppState> {
    // A standalone `Runtime` builds an isolated text system (`system_fonts: false`), so
    // `Family::Mono` falls back to the sans slot: mono lyrics cannot be laid out here. Every
    // chord test therefore runs the proportional body, which is the other shipped setting.
    // `chip_x` is still style-driven — see `mono_lyrics_measure_wider`.
    state.mono_lyrics = false;
    let env = Env {
        system_dark: dark,
        scale: 1.0,
    };
    let mut rt = Runtime::new(state, view, (760.0, 900.0), env);
    for _ in 0..4 {
        rt.frame(0.0);
    }
    rt
}

/// The product path into the popover, as ⌘K leaves it.
fn popover_state() -> AppState {
    let mut s = AppState::default();
    chords::scene_chords_popover(&mut s);
    s
}

fn popover_runtime() -> Runtime<AppState> {
    let mut rt = runtime(popover_state());
    rt.update(|_, tx| tx.focus("add-chord-field", true));
    rt.frame(0.0);
    rt.frame(0.0);
    rt
}

fn fixture() -> AppState {
    let mut s = AppState::default();
    s.doc.open(fixtures::small_song());
    s
}

fn chord_offsets(s: &AppState, paragraph: usize) -> Vec<(usize, Chord)> {
    let slot = match lane::slot_for(s, paragraph) {
        Some(slot) => slot,
        None => panic!("paragraph {paragraph} exists"),
    };
    let line = match s
        .doc
        .song
        .as_ref()
        .and_then(|song| song.lines.get(slot.line))
    {
        Some(line) => line,
        None => panic!("line exists"),
    };
    line.chords.iter().cloned().enumerate().collect()
}

#[test]
fn transpose_displays_and_stores_chords_in_the_written_key() {
    let mut s = fixture();
    let song = s.doc.song.as_mut().expect("fixture");
    song.key = Some("C".to_owned());
    song.transpose = 2;

    assert!(
        chords::chord_names(&s).iter().any(|name| name == "F#/C#"),
        "the palette reads the displayed spelling"
    );

    let mut tx = Tx::default();
    chords::begin_edit(&mut s, 0, 0, None, &mut tx);
    assert_eq!(
        s.chords.editing.as_ref().expect("editor").edit.text,
        "F#/C#",
        "the editor starts from the displayed name"
    );

    s.chords.editing.as_mut().expect("editor").edit = TextEdit::new("G/B");
    assert!(chords::commit_edit(&mut s, &mut tx));
    assert_eq!(
        s.doc.song.as_ref().expect("song").lines[0].chords[0].name,
        "F/A",
        "typed display names are converted back to the written key"
    );
}

/// The lyrics and laid-out line rect for one paragraph.
fn line_at(rt: &Runtime<AppState>, paragraph: usize) -> (String, [f32; 4]) {
    let text = rt.state.doc.edit.text.clone();
    let slot = lane::slot_for(&rt.state, paragraph).expect("the paragraph exists");
    let lyrics = lane::line_text(&text, &slot).to_string();
    let line = rt
        .text_line("lyrics", slot.lyrics_start)
        .expect("the sheet field is laid out");
    (lyrics, line.rect)
}

/// Window point at character `rel` of the paragraph's lane. `dy` 0 is the line's top.
fn lane_point(lyrics: &str, rect: [f32; 4], rel: usize, dy: f32) -> (f32, f32) {
    (
        rect[0] + lane::chip_x(lyrics, rel, lyric_style()) + 2.0,
        rect[1] + dy,
    )
}

/// The style the test runtime lays its lyrics out in (see `runtime_in`).
fn lyric_style() -> rune::TextStyle {
    crate::theme::body_style(1.0, false)
}

fn click(rt: &mut Runtime<AppState>, x: f32, y: f32) {
    rt.pointer_down(x, y);
    rt.pointer_up(x, y);
    // The press resolves its byte in a pick read, then the editor mounts and focuses a frame
    // later, exactly as it does across the app's continuous frames.
    rt.frame(0.0);
    rt.frame(0.0);
}

fn key(rt: &mut Runtime<AppState>, key: Key) {
    rt.key(KeyEvent {
        key,
        mods: Mods::default(),
    });
    rt.frame(0.0);
}

#[test]
fn drag_moves_the_chip_to_the_target_byte() {
    let mut rt = runtime(fixture());
    let (lyrics, rect) = line_at(&rt, 0);
    let (from_x, from_y) = match rt.find("chord-pill-0-1") {
        Some(point) => point,
        None => panic!("the Amaj7 pill is mounted"),
    };
    let target_rel = 7;
    let (to_x, to_y) = lane_point(&lyrics, rect, target_rel, -8.0);

    rt.pointer_down(from_x, from_y);
    rt.frame(0.0);
    for step in 1..=6 {
        let t = step as f32 / 6.0;
        rt.pointer_move(from_x + (to_x - from_x) * t, from_y + (to_y - from_y) * t);
        rt.frame(0.0);
    }
    assert!(
        rt.find("chord-pill-0-1").is_some(),
        "the dragged pill stays mounted for the whole gesture"
    );
    assert!(
        rt.find("chord-drop-target-0").is_some(),
        "the snapped target character is marked in the rail"
    );
    assert!(
        rt.find("chord-marker-0").is_none(),
        "the hover dot is hidden while a chip is held"
    );
    rt.pointer_up(to_x, to_y);
    rt.frame(0.0);

    assert!(
        rt.find("chord-drop-target-0").is_none(),
        "the target marker disappears when the drag ends"
    );
    assert!(
        chord_offsets(&rt.state, 0)
            .iter()
            .any(|(_, chord)| chord.name == "Amaj7" && chord.at as usize == target_rel),
        "the chip landed at byte {target_rel}: {:?}",
        chord_offsets(&rt.state, 0)
    );
}

#[test]
fn drag_to_occupied_column_does_not_mutate() {
    let mut s = AppState::default();
    let mut song = fixtures::empty_song();
    song.lines[0].lyrics = "abc".to_string();
    song.lines.push(Line::new("x"));
    // Every character on the first line already carries a chip.
    song.lines[0].chords = vec![Chord::new(0, "E"), Chord::new(1, "A"), Chord::new(2, "B")];
    song.lines[1].chords = vec![Chord::new(0, "C")];
    s.doc.open(song);
    let mut rt = runtime(s);
    let before = chord_offsets(&rt.state, 0);
    let (from_x, from_y) = match rt.find("chord-pill-1-0") {
        Some(point) => point,
        None => panic!("the C pill is mounted"),
    };
    let (_, rect) = line_at(&rt, 0);
    let (to_x, to_y) = (rect[0] + 4.0, rect[1] - 8.0);

    rt.pointer_down(from_x, from_y);
    rt.frame(0.0);
    for step in 1..=4 {
        let t = step as f32 / 4.0;
        rt.pointer_move(from_x + (to_x - from_x) * t, from_y + (to_y - from_y) * t);
        rt.frame(0.0);
    }
    assert!(
        rt.state
            .chords
            .drag
            .as_ref()
            .is_some_and(|drag| drag.target.is_none()),
        "a fully occupied line offers no drop target"
    );
    rt.pointer_up(to_x, to_y);
    rt.frame(0.0);

    assert_eq!(
        chord_offsets(&rt.state, 0),
        before,
        "the target line did not change"
    );
    assert!(
        chord_offsets(&rt.state, 1)
            .iter()
            .any(|(_, chord)| chord.name == "C" && chord.at == 0),
        "the source chip stayed put"
    );
}

#[test]
fn click_marker_inserts_a_chord() {
    let mut rt = runtime(fixture());
    let caret_before = rt.state.doc.edit.focus;
    let (lyrics, rect) = line_at(&rt, 0);
    let target_rel = 5;
    let (x, y) = lane_point(&lyrics, rect, target_rel, -8.0);

    rt.pointer_move(x, y);
    rt.frame(0.0);
    assert!(
        rt.find("chord-marker-0").is_some(),
        "hovering the lane shows the insertion marker"
    );

    click(&mut rt, x, y);
    assert!(rt.state.chords.editing.is_some(), "the empty editor opened");
    assert_eq!(
        rt.state.doc.edit.focus, caret_before,
        "a press in the lane does not move the lyric caret"
    );

    key(&mut rt, Key::Text("G".to_string()));
    key(&mut rt, Key::Enter);

    assert!(
        chord_offsets(&rt.state, 0)
            .iter()
            .any(|(_, chord)| chord.name == "G" && chord.at as usize == target_rel),
        "the committed chip is at byte {target_rel}: {:?}",
        chord_offsets(&rt.state, 0)
    );
}

#[test]
fn click_on_empty_line_lane_inserts() {
    let mut rt = runtime(fixture());
    // The fixture's second verse line has lyrics but no chips.
    let (lyrics, rect) = line_at(&rt, 1);
    assert!(chord_offsets(&rt.state, 1).is_empty());
    let target_rel = 4;
    let (x, y) = lane_point(&lyrics, rect, target_rel, -8.0);

    rt.pointer_move(x, y);
    rt.frame(0.0);
    assert!(
        rt.find("chord-marker-1").is_some(),
        "an empty line's lane still shows the marker"
    );

    click(&mut rt, x, y);
    key(&mut rt, Key::Text("D".to_string()));
    key(&mut rt, Key::Enter);

    assert!(
        chord_offsets(&rt.state, 1)
            .iter()
            .any(|(_, chord)| chord.name == "D" && chord.at as usize == target_rel),
        "a chord lands on the previously empty line: {:?}",
        chord_offsets(&rt.state, 1)
    );
}

#[test]
fn space_with_a_chip_selected_opens_no_editor() {
    // Space used to open the rename editor with a blank draft, and Enter on it deleted
    // the chip. Whitespace never opens the editor now.
    let mut rt = runtime(fixture());
    rt.click("chord-pill-0-0");
    key(&mut rt, Key::Text(" ".to_string()));
    assert!(
        rt.state.chords.editing.is_none(),
        "Space does not open the rename editor over a selected chip"
    );
    assert!(
        chord_offsets(&rt.state, 0)
            .iter()
            .any(|(_, chord)| chord.name == "E/B" && chord.at == 0),
        "the chip is untouched: {:?}",
        chord_offsets(&rt.state, 0)
    );
}

#[test]
fn typing_over_a_selected_chip_cancels_on_click_away_but_commits_on_enter() {
    // A stray lyric keystroke after clicking a chip opens a rename draft; clicking away
    // cancels it instead of silently renaming the chord. Enter still commits.
    let mut rt = runtime(fixture());
    rt.click("chord-pill-0-0");
    key(&mut rt, Key::Text("x".to_string()));
    assert!(rt.state.chords.editing.is_some(), "typing opens the draft");
    click(&mut rt, 100.0, 200.0);
    assert!(
        rt.state.chords.editing.is_none(),
        "clicking away dismisses the draft"
    );
    assert!(
        chord_offsets(&rt.state, 0)
            .iter()
            .any(|(_, chord)| chord.name == "E/B" && chord.at == 0),
        "the typed draft did not rename the chip: {:?}",
        chord_offsets(&rt.state, 0)
    );

    let mut rt = runtime(fixture());
    rt.click("chord-pill-0-0");
    key(&mut rt, Key::Text("x".to_string()));
    key(&mut rt, Key::Enter);
    assert!(
        chord_offsets(&rt.state, 0)
            .iter()
            .any(|(_, chord)| chord.name == "x" && chord.at == 0),
        "Enter commits the typed draft: {:?}",
        chord_offsets(&rt.state, 0)
    );
}

#[test]
fn lyrics_focused_keys_belong_to_the_field() {
    // With the lyrics field focused, arrows/typing are the caret's, even if a chip
    // selection is still recorded: the chip shortcuts act from the pill's own focus.
    let mut rt = runtime(fixture());
    rt.click("chord-pill-0-0");
    rt.update(|_s, tx| tx.focus("lyrics", false));
    let before = rt.state.doc.edit.text.clone();

    key(&mut rt, Key::Text("z".to_string()));
    assert!(
        rt.state.chords.editing.is_none(),
        "no rename editor hijacks the keystroke"
    );
    assert_ne!(
        rt.state.doc.edit.text, before,
        "the character lands in the lyrics"
    );
    assert!(
        chord_offsets(&rt.state, 0)
            .iter()
            .any(|(_, chord)| chord.name == "E/B"),
        "the chip is not renamed by lyric typing"
    );
}

#[test]
fn right_click_chip_opens_the_menu() {
    let mut rt = runtime(fixture());
    let (x, y) = match rt.find("chord-pill-0-0") {
        Some(point) => point,
        None => panic!("the E/B pill is mounted"),
    };
    rt.secondary_down(x, y);
    rt.secondary_up(x, y);
    rt.frame(0.0);
    rt.frame(0.0);

    assert_eq!(
        rt.state.chords.selected,
        Some((0, 0)),
        "the right-clicked chip is selected"
    );
    assert!(
        rt.state.chords.context.is_some(),
        "the chip context menu state is armed"
    );
    assert!(
        rt.find("chord-context-edit").is_some() && rt.find("chord-context-clear").is_some(),
        "both Edit Chord… and Clear Chord are mounted in the overlay layer"
    );
}

#[test]
fn escape_closes_the_chip_menu_without_clearing_the_selection() {
    let mut rt = runtime(fixture());
    let (x, y) = match rt.find("chord-pill-0-0") {
        Some(point) => point,
        None => panic!("the E/B pill is mounted"),
    };
    rt.secondary_down(x, y);
    rt.secondary_up(x, y);
    rt.frame(0.0);
    let selected = rt.state.chords.selected;
    assert!(rt.state.chords.context.is_some(), "the menu opened");

    let escape = KeyEvent {
        key: Key::Escape,
        mods: Mods::default(),
    };
    let mut consumed = false;
    rt.update(|s, tx| {
        consumed = chords::on_key(s, &escape, tx);
    });
    rt.frame(0.0);

    assert!(consumed, "Escape is consumed by the open chip menu");
    assert!(rt.state.chords.context.is_none(), "the menu state closed");
    assert_eq!(
        rt.state.chords.selected, selected,
        "the chip stays selected"
    );
    assert!(
        rt.find("chord-context-edit").is_none(),
        "the menu surface unmounted"
    );
}

#[test]
fn chip_x_matches_the_character() {
    let state = fixture();
    let text = state.doc.edit.text.clone();
    let slots = lane::line_slots(&state);
    let mut checked = 0;
    let rt = runtime(state);

    for slot in &slots {
        let Some(line) = rt
            .state
            .doc
            .song
            .as_ref()
            .and_then(|song| song.lines.get(slot.line))
        else {
            continue;
        };
        for (index, chord) in line.chords.iter().enumerate() {
            let Some(abs) = lane::chord_abs(&text, slot, chord) else {
                continue;
            };
            let Some(text_line) = rt.text_line("lyrics", abs) else {
                panic!("the sheet field is laid out");
            };
            let prefix = text
                .get(slot.lyrics_start..abs)
                .unwrap_or_else(|| panic!("the chord's prefix is a valid range"));
            let prefix_width = if prefix.is_empty() {
                0.0
            } else {
                measure(prefix, &[], lyric_style(), None).0
            };
            let predicted = text_line.rect[0] + prefix_width;
            let key = format!("chord-{}-{index}", slot.paragraph);
            let (centre, _) = match rt.find(&key) {
                Some(presented) => presented,
                None => panic!("{key} is laid out"),
            };
            let width = text
                .get(abs..)
                .and_then(|tail| tail.chars().next())
                .map(|ch| measure(&ch.to_string(), &[], lyric_style(), None).0)
                .unwrap_or(0.0);
            let predicted_centre = predicted + width * 0.5;
            let delta = (centre - predicted_centre).abs();
            assert!(
                delta <= 1.0,
                "{key}: highlight centre {centre} vs predicted {predicted_centre} (Δ {delta})"
            );
            checked += 1;
        }
    }
    assert!(checked >= 7, "the fixture exercises every chip: {checked}");
}

#[test]
fn set_chord_snaps_to_nearest_free_slot() {
    let mut s = fixture();
    assert!(
        chords::set_near(&mut s, 0, "C").is_some(),
        "a chord lands even with the caret on an occupied character"
    );
    let offsets = chord_offsets(&s, 0);
    assert!(
        offsets
            .iter()
            .any(|(_, chord)| chord.name == "C" && chord.at != 0),
        "the collision at byte 0 snapped to a free neighbour: {offsets:?}"
    );
    let (placed_index, placed) = offsets
        .iter()
        .find(|(_, chord)| chord.name == "C")
        .map(|(index, chord)| (*index, chord.at))
        .unwrap_or((usize::MAX, 0));
    assert!(
        lane::is_placement_free(&s, 0, placed, "C", placed_index as isize),
        "the landing slot is free"
    );
}

#[test]
fn clear_finds_the_chord_under_the_caret() {
    let mut s = fixture();
    // Byte 1 is inside "Did"; the E/B chip rides byte 0.
    assert_eq!(chords::clear_under_caret(&mut s, 1), Some(0));
    assert!(
        !chord_offsets(&s, 0)
            .iter()
            .any(|(_, chord)| chord.name == "E/B"),
        "clicking anywhere in the word clears its chip"
    );
}

#[test]
fn nudge_stops_at_line_end() {
    let mut s = fixture();
    let mut tx = rune::Tx::default();
    let paragraph = 2; // "Half light, half light —"
    let mut index = 0;
    for _ in 0..200 {
        if !chords::nudge(&mut s, paragraph, index, 1, &mut tx) {
            break;
        }
        index = s.chords.selected.map(|(_, index)| index).unwrap_or(index);
    }
    let slot = match lane::slot_for(&s, paragraph) {
        Some(slot) => slot,
        None => panic!("the line exists"),
    };
    let text = s.doc.edit.text.clone();
    let line = lane::line_text(&text, &slot);
    let chord = chord_offsets(&s, paragraph)
        .into_iter()
        .next()
        .map(|(_, chord)| chord)
        .unwrap_or_else(|| panic!("the chord survives"));
    let len = line
        .get(chord.at as usize..)
        .and_then(|tail| tail.chars().next());
    assert!(len.is_some(), "the chord still rides a character");
    assert!(
        !chords::nudge(&mut s, paragraph, index, 1, &mut tx),
        "a chord cannot nudge past the last character"
    );
    assert!(chord.at as usize + len.map(char::len_utf8).unwrap_or(0) <= line.len());
}

#[test]
fn drag_to_occupied_column_is_rejected() {
    let mut s = AppState::default();
    let mut song = fixtures::empty_song();
    song.lines[0].lyrics = "abc".to_string();
    song.lines.push(Line::new("x"));
    song.lines[0].chords = vec![Chord::new(0, "E"), Chord::new(1, "A"), Chord::new(2, "B")];
    song.lines[1].chords = vec![Chord::new(0, "C")];
    s.doc.open(song);
    s.chords.drag = Some(DragState {
        line: 1,
        index: 0,
        name: "C".to_string(),
        start: [0.0, 0.0],
        point: [0.0, 0.0],
        target: Some((1, 0)),
        moved: true,
    });
    // Byte 1 is on the fully occupied first line, at x 4 (inside its first character).
    chords::editor::resolve_drag(
        &mut s,
        Some(1),
        4.0,
        lane::FieldGeometry {
            window_x: 0.0,
            field_width: 0.0,
            wrap_width: None,
        },
        None,
    );
    let drag = match s.chords.drag.as_ref() {
        Some(drag) => drag,
        None => panic!("the drag is armed"),
    };
    assert!(
        drag.target.is_none(),
        "no free column on an occupied line: the ghost stays invalid"
    );
}

// --- Empty-line chips (#52) --------------------------------------------------

/// An empty section line keeps one chord slot at byte 0. `set_near` (the Add Chord path) places
/// a chord there on purpose; the pill must paint at lane x 0 so the chord can be seen, selected,
/// edited and cleared again.
#[test]
fn empty_line_chord_is_seen_selected_edited_and_cleared() {
    let mut s = AppState::default();
    s.doc.open(fixtures::empty_song());
    let caret = s.doc.edit.focus;
    assert!(
        chords::set_near(&mut s, caret, "Em").is_some(),
        "the Add Chord path places a chord on an empty line"
    );
    assert_eq!(offsets_of(&s, 0), vec![("Em".to_string(), 0)]);
    let mut rt = runtime(s);

    let field = rect(&rt, "lyrics");
    let pill = rect(&rt, "chord-pill-0-0");
    assert!(
        (pill[0] - field[0]).abs() <= 1.0,
        "the empty line's pill paints at lane x 0: pill {pill:?}, field {field:?}"
    );
    assert!(
        pill[1] < field[1],
        "the pill sits in the lane above the empty line: pill {pill:?}, field {field:?}"
    );

    // Select the pill by clicking it, as a user would.
    rt.update(|s, _| s.chords.selected = None);
    rt.frame(0.0);
    rt.click("chord-pill-0-0");
    assert_eq!(
        rt.state.chords.selected,
        Some((0, 0)),
        "clicking the empty-line pill selects it"
    );
    assert!(rt.find("inline-chord-field").is_none());

    // Enter opens the inline editor over the pill; type and commit a new name.
    key(&mut rt, Key::Enter);
    assert!(
        rt.state.chords.editing.is_some(),
        "Enter edits the selected empty-line chip"
    );
    assert!(
        rt.find("inline-chord-field").is_some(),
        "the inline editor is anchored over the empty line"
    );
    rt.frame(0.0);
    key(&mut rt, Key::Text("7".to_string()));
    key(&mut rt, Key::Enter);
    assert_eq!(
        offsets_of(&rt.state, 0),
        vec![("7".to_string(), 0)],
        "the edited chord keeps its empty-line slot"
    );
    assert!(
        rt.find("chord-pill-0-0").is_some(),
        "the renamed pill is still mounted"
    );

    // The commit leaves the renamed chip selected. Delete goes through the app key map, which
    // owns the selected chip even while the lyrics field holds focus.
    assert_eq!(
        rt.state.chords.selected,
        Some((0, 0)),
        "the renamed chip is still selected"
    );
    let delete = KeyEvent {
        key: Key::Delete,
        mods: Mods::default(),
    };
    rt.update(|s, tx| {
        assert!(
            crate::keys::on_key_capture(s, &delete, tx),
            "the app key map consumes Delete for the selected chip"
        );
    });
    rt.frame(0.0);
    assert!(
        offsets_of(&rt.state, 0).is_empty(),
        "Delete clears the empty-line chord"
    );
    assert!(
        rt.find("chord-pill-0-0").is_none(),
        "the pill unmounts after clearing"
    );
}

#[test]
fn empty_section_line_lane_marker_resolves_byte_zero() {
    let mut s = AppState::default();
    s.doc.open(fixtures::empty_song());
    let mut rt = runtime(s);
    let (lyrics, rect) = line_at(&rt, 0);
    assert!(lyrics.is_empty(), "the section's only line is empty");
    // The lane marker sits at lane x 0, the empty line's one chord slot.
    rt.pointer_move(rect[0] + 2.0, rect[1] - 8.0);
    rt.frame(0.0);
    assert!(
        rt.find("chord-marker-0").is_some(),
        "an empty line's lane offers the insertion marker at byte 0"
    );

    click(&mut rt, rect[0] + 2.0, rect[1] - 8.0);
    assert!(
        rt.state.chords.editing.is_some(),
        "the empty line's marker opens the inline editor"
    );
    key(&mut rt, Key::Text("D".to_string()));
    key(&mut rt, Key::Enter);
    assert_eq!(
        offsets_of(&rt.state, 0),
        vec![("D".to_string(), 0)],
        "a chord added from the empty-line marker lands at byte 0"
    );
}

#[test]
fn blank_line_chord_is_seen_and_editable() {
    // A blank line inside a section has no materialised anchor character: its paragraph is
    // exactly empty in the sheet text, and its pill lives on a `line_widget` lane.
    let mut s = AppState::default();
    let mut song = fixtures::empty_song();
    song.lines[0].lyrics = "first".to_string();
    song.lines.push(Line::new(""));
    s.doc.open(song);
    let caret = s.doc.edit.text.len();
    assert!(
        chords::set_near(&mut s, caret, "G").is_some(),
        "the Add Chord path places a chord on the blank line"
    );
    assert_eq!(offsets_of(&s, 1), vec![("G".to_string(), 0)]);
    let mut rt = runtime(s);

    let field = rect(&rt, "lyrics");
    let pill = rect(&rt, "chord-pill-1-0");
    assert!(
        (pill[0] - field[0]).abs() <= 1.0,
        "the blank line's pill paints at lane x 0: pill {pill:?}, field {field:?}"
    );

    rt.update(|s, _| s.chords.selected = None);
    rt.frame(0.0);
    rt.click("chord-pill-1-0");
    assert_eq!(
        rt.state.chords.selected,
        Some((1, 0)),
        "clicking the blank line's pill selects it"
    );
    key(&mut rt, Key::Enter);
    assert!(
        rt.find("inline-chord-field").is_some(),
        "the inline editor is anchored on the blank line"
    );
}

// --- Themed drag target (#53) ------------------------------------------------

#[test]
fn drop_target_tint_uses_the_theme_accent() {
    let tokyonight = crate::schemes::index("tokyonight");
    assert_ne!(tokyonight, crate::schemes::DEFAULT);
    for dark in [true, false] {
        let accent = theme::accent(tokyonight, dark);
        let tint = lane::drop_tint(tokyonight, dark);
        assert_eq!(
            tint,
            accent.alpha(0.18),
            "the target tint is the theme accent's 18% wash (dark={dark})"
        );
        assert_ne!(
            accent.hex(),
            theme::accent(crate::schemes::DEFAULT, dark).hex(),
            "Tokyonight's accent differs from the built-in system accent (dark={dark})"
        );
    }
}

#[test]
fn chips_hide_while_composing() {
    let mut rt = runtime(fixture());
    // The composition belongs to the focused field; setting it on an unfocused editor is
    // discarded on the next input pass.
    rt.update(|s, tx| {
        s.doc
            .edit
            .ime(&Ime::Preedit("かな".to_string(), None, Vec::new()));
        tx.focus("lyrics", true);
    });
    rt.frame(0.0);
    rt.frame(0.0);
    assert!(rt.state.doc.edit.is_composing());
    assert!(
        rt.find("chord-0-0").is_none(),
        "a keyed highlight is not drawn while composing"
    );
    assert!(
        rt.find("chord-pill-0-0").is_none(),
        "its lane pill is not drawn either"
    );
    assert!(
        rt.text_line("lyrics", 0).is_some(),
        "the field still lays out; only the chips are omitted"
    );
}

// --- Drag targeting (#26) ---------------------------------------------------

/// The window point at the centre of character `rel` on a laid-out line, `dy` from the line top.
/// Aiming at the centre keeps a drop unambiguous about which character it is over.
fn char_centre(lyrics: &str, rect: [f32; 4], rel: usize, dy: f32) -> (f32, f32) {
    let width = lyrics
        .get(rel..)
        .and_then(|tail| tail.chars().next())
        .map(|ch| measure(&ch.to_string(), &[], lyric_style(), None).0)
        .unwrap_or(0.0);
    (
        rect[0] + lane::chip_x(lyrics, rel, lyric_style()) + width * 0.5,
        rect[1] + dy,
    )
}

/// One lyric line with a single chip at `at`, so every other column is free and a drop's byte is
/// the character it landed on.
fn one_chip_song(lyrics: &str, at: usize) -> AppState {
    let mut s = AppState::default();
    let mut song = fixtures::empty_song();
    song.lines[0].lyrics = lyrics.to_string();
    song.lines.push(Line::new("second line"));
    song.lines[0].chords = vec![Chord::new(at as u32, "C")];
    s.doc.open(song);
    s
}

/// Pointer drag from `from` to `to` with a frame per step, as a real gesture arrives.
fn drag(rt: &mut Runtime<AppState>, from: (f32, f32), to: (f32, f32)) {
    rt.pointer_down(from.0, from.1);
    rt.frame(0.0);
    for step in 1..=6 {
        let t = step as f32 / 6.0;
        rt.pointer_move(from.0 + (to.0 - from.0) * t, from.1 + (to.1 - from.1) * t);
        rt.frame(0.0);
    }
    rt.pointer_up(to.0, to.1);
    rt.frame(0.0);
}

fn offsets_of(s: &AppState, paragraph: usize) -> Vec<(String, u32)> {
    chord_offsets(s, paragraph)
        .into_iter()
        .map(|(_, chord)| (chord.name, chord.at))
        .collect()
}

fn wrap_runtime(lyrics: &str, chords: &[Chord]) -> Runtime<AppState> {
    let mut state = AppState {
        mono_lyrics: false,
        ..AppState::default()
    };
    let mut song = fixtures::empty_song();
    song.lines[0].lyrics = lyrics.into();
    song.lines[0].chords = chords.to_vec();
    song.lines.push(Line::new("A deliberate line break"));
    state.doc.open(song);
    let mut rt = Runtime::new(
        state,
        |s, cx| rune_kit::root(crate::ui::sheet::standalone(s, cx), chords::layer(s, cx)),
        (310.0, 500.0),
        Env::new(true, 2.0),
    );
    for _ in 0..4 {
        rt.frame(0.0);
    }
    rt
}

const LONG_LYRIC: &str =
    "By the café window we watched the evening sky turn violet and the last lantern flicker";

#[test]
fn continuation_rails_follow_real_lyric_rows_without_changing_the_song() {
    let mut rt = wrap_runtime(
        LONG_LYRIC,
        &[Chord::new(0, "C"), Chord::new(LONG_LYRIC.len() as u32, "G")],
    );
    let song = rt.state.doc.song.clone();
    let hard_break = LONG_LYRIC.len() + 1;
    let cached: Vec<_> = rt
        .state
        .chords
        .row_geometry
        .cached_rows()
        .into_iter()
        .filter(|(paragraph, _, _)| *paragraph == 0)
        .map(|(_, start, end)| (start, end))
        .collect();
    let mut expected = Vec::new();
    let mut cursor = Some(0usize);
    while let Some(at) = cursor.filter(|&at| at < hard_break) {
        let line = rt
            .text_line("lyrics", at)
            .unwrap_or_else(|| panic!("row at byte {at} is laid out"));
        let end = line
            .next
            .filter(|&next| next < hard_break)
            .unwrap_or(LONG_LYRIC.len());
        expected.push((line.start, end));
        cursor = line.next;
    }
    assert_eq!(
        cached, expected,
        "the lane uses Rune's shaped row byte ranges, not a re-measured partition"
    );
    let mut row = rt.text_line("lyrics", 0).unwrap();
    let first = row;
    let mut continuations = 0;
    let pitch = theme::SheetMetrics::new(1.0).line_h + theme::SheetMetrics::new(1.0).para_gap;
    while let Some(next) = row.next.filter(|&next| next < hard_break) {
        let rail = rt.find(&format!("chord-strip-0-wrap-{next}")).unwrap();
        let previous_y = row.rect[1];
        row = rt.text_line("lyrics", next).unwrap();
        assert!(
            (row.rect[1] - previous_y - pitch).abs() <= 0.75,
            "a wrapped continuation row keeps the {pitch} pt ordinary pitch: {} -> {}",
            previous_y,
            row.rect[1]
        );
        assert!((rail.1 - (row.rect[1] - theme::metrics::LANE_OFFSET / 2.0)).abs() < 1.0);
        continuations += 1;
    }
    assert!(continuations >= 2);
    let append = rt.find("chord-pill-0-1").unwrap();
    assert!((append.1 - (row.rect[1] - theme::metrics::LANE_OFFSET / 2.0)).abs() < 1.0);
    assert_eq!(row.next, Some(hard_break));
    assert!(rt.find("section-rule-1").is_none());
    assert!(row.rect[1] > first.rect[1]);

    rt.set_viewport((900.0, 500.0), 2.0);
    for _ in 0..4 {
        rt.frame(0.0);
    }
    assert_eq!(rt.text_line("lyrics", 0).unwrap().next, Some(hard_break));
    let refreshed: Vec<_> = rt
        .state
        .chords
        .row_geometry
        .cached_rows()
        .into_iter()
        .filter(|(paragraph, _, _)| *paragraph == 0)
        .map(|(_, start, end)| (start, end))
        .collect();
    assert_eq!(
        refreshed,
        vec![(0, LONG_LYRIC.len())],
        "the cached rows follow the widened field"
    );
    assert!(
        (rt.find("chord-pill-0-0").unwrap().1 - rt.find("chord-pill-0-1").unwrap().1).abs() < 1.0
    );
    assert_eq!(rt.state.doc.song, song, "reflow is never a document edit");
}

#[test]
fn wrapped_rows_and_lanes_scale_with_the_lyrics_text_size() {
    let mut rt = wrap_runtime(
        LONG_LYRIC,
        &[Chord::new(0, "C"), Chord::new(LONG_LYRIC.len() as u32, "G")],
    );
    rt.update(|s, _| s.text_scale = 1.1);
    for _ in 0..4 {
        rt.frame(0.0);
    }
    let m = theme::SheetMetrics::new(1.1);
    let first = rt.text_line("lyrics", 0).expect("first row");
    let next = first.next.expect("the long lyric wraps");
    let second = rt.text_line("lyrics", next).expect("continuation row");
    let pitch = second.rect[1] - first.rect[1];
    assert!(
        (pitch - (m.line_h + m.para_gap)).abs() <= 0.75,
        "at 1.1x the wrapped pitch is {} + {}: {pitch}",
        m.line_h,
        m.para_gap
    );
    let strip = rt
        .find(&format!("chord-strip-0-wrap-{next}"))
        .expect("the continuation strip");
    assert!(
        (strip.1 - (second.rect[1] - m.lane_offset * 0.5)).abs() <= 1.0,
        "the scaled continuation strip sits above its row: {strip:?}, row {:?}",
        second.rect
    );
    let pill = rect(&rt, "chord-pill-0-0");
    assert!(
        (pill[3] - m.chip_h).abs() <= 0.5,
        "the wrapped line's pill scales with the text size: {pill:?}"
    );
}

#[test]
fn continuation_chords_can_be_dragged_and_edited_then_scrolled_horizontally() {
    let mut rt = wrap_runtime(LONG_LYRIC, &[Chord::new(0, "C")]);
    let first = rt.text_line("lyrics", 0).unwrap();
    let start = first.next.unwrap();
    let row = rt.text_line("lyrics", start).unwrap();
    let lyrics = &LONG_LYRIC[start..row.next.unwrap()];
    let (local, _) = lyrics.char_indices().nth(4).unwrap();
    let target = char_centre(lyrics, row.rect, local, -8.0);
    let pill = rt.find("chord-pill-0-0").unwrap();
    drag(&mut rt, pill, target);
    assert_eq!(
        offsets_of(&rt.state, 0),
        vec![("C".into(), (start + local) as u32)]
    );

    let (add_at, _) = lyrics.char_indices().nth(13).unwrap();
    let (x, y) = char_centre(lyrics, row.rect, add_at, -8.0);
    click(&mut rt, x, y);
    assert!(rt.find("inline-chord-field").is_some());
    key(&mut rt, Key::Text("Am".into()));
    key(&mut rt, Key::Enter);
    assert_eq!(
        offsets_of(&rt.state, 0),
        vec![
            ("C".into(), (start + local) as u32),
            ("Am".into(), (start + add_at) as u32)
        ]
    );

    let song = rt.state.doc.song.clone();
    rt.update(|s, _| s.wrap_lyrics = false);
    for _ in 0..4 {
        rt.frame(0.0);
    }
    assert_eq!(
        rt.text_line("lyrics", 0).unwrap().next,
        Some(LONG_LYRIC.len() + 1)
    );
    assert!(rt.find(&format!("chord-strip-0-wrap-{start}")).is_none());
    let hard_line = rt.text_line("lyrics", LONG_LYRIC.len() + 1).unwrap();
    let rail = rt.find("chord-strip-1").unwrap();
    assert!((rail.1 - (hard_line.rect[1] - theme::metrics::LANE_OFFSET / 2.0)).abs() < 1.0);
    let before = rt.text_line("lyrics", 0).unwrap();
    rt.update(|_, tx| tx.scroll_to_instant("sheet-scroll-horizontal", 140.0, 0.0));
    rt.frame(0.0);
    let after = rt.text_line("lyrics", 0).unwrap();
    assert!(
        after.rect[0] < before.rect[0] - 100.0,
        "the whole field scrolls"
    );
    let chord = rt.find("chord-pill-0-0").unwrap();
    let expected_x = after.rect[0] + lane::chip_x(LONG_LYRIC, start + local, lyric_style());
    let width = lane::chip_width("C", theme::chord_style(1.0));
    assert!((chord.0 - width * 0.5 - expected_x).abs() < 1.0);
    rt.update(|s, _| s.wrap_lyrics = true);
    for _ in 0..4 {
        rt.frame(0.0);
    }
    let wrapped_again = rt.text_line("lyrics", 0).unwrap();
    assert!((wrapped_again.rect[0] - first.rect[0]).abs() < 1.0);
    assert_eq!(wrapped_again.next, Some(start));
    assert_eq!(
        rt.state.doc.song, song,
        "switching modes and scrolling never edit the song"
    );
}

/// Equal-x chips on different wrapped rows keep separate lanes and hit-test their own row:
/// hover, click-to-add, drag and edit all resolve the row under the pointer (#42).
#[test]
fn equal_x_chips_on_different_wrapped_rows_hit_their_own_row() {
    let probe = wrap_runtime(LONG_LYRIC, &[]);
    let first_row = probe.text_line("lyrics", 0).unwrap();
    let second_start = first_row.next.expect("the long lyric wraps");
    let second_row = probe.text_line("lyrics", second_start).unwrap();
    let third_start = second_row.next.expect("the long lyric wraps twice");
    assert!(third_start > second_start);

    let state = {
        let mut s = AppState {
            mono_lyrics: false,
            ..AppState::default()
        };
        let mut song = fixtures::empty_song();
        song.lines[0].lyrics = LONG_LYRIC.into();
        song.lines[0].chords = vec![Chord::new(0, "C"), Chord::new(second_start as u32, "G")];
        song.lines.push(Line::new("A deliberate line break"));
        s.doc.open(song);
        s
    };
    let mut rt = Runtime::new(
        state,
        |s, cx| rune_kit::root(crate::ui::sheet::standalone(s, cx), chords::layer(s, cx)),
        (310.0, 500.0),
        Env::new(true, 2.0),
    );
    for _ in 0..4 {
        rt.frame(0.0);
    }

    let first_pill = rect(&rt, "chord-pill-0-0");
    let second_pill = rect(&rt, "chord-pill-0-1");
    assert!(
        (first_pill[0] - second_pill[0]).abs() <= 0.5,
        "the two chips share an x column: {first_pill:?} vs {second_pill:?}"
    );
    assert!(
        second_pill[1] > first_pill[1] + 20.0,
        "the chips paint on different wrapped rows: {first_pill:?} vs {second_pill:?}"
    );
    let row1 = rt.text_line("lyrics", 0).unwrap();
    let row2 = rt.text_line("lyrics", second_start).unwrap();

    // Hover the second row's lane at a free column; the marker belongs to row 2.
    let row2_lyrics = &LONG_LYRIC[second_start..second_row.next.unwrap()];
    let (add_local, _) = row2_lyrics.char_indices().nth(4).unwrap();
    let (x, y) = char_centre(row2_lyrics, row2.rect, add_local, -8.0);
    rt.pointer_move(x, y);
    rt.frame(0.0);
    assert!(
        rt.find("chord-marker-0").is_some(),
        "the second wrapped row shows the insertion marker"
    );
    let marker = rect(&rt, "chord-marker-0");
    assert!(
        marker[1] > row1.rect[1] + 20.0 && marker[1] < row2.rect[1],
        "the marker anchors to row 2's lane, not row 1: marker {marker:?}, row2 {row2:?}"
    );
    click(&mut rt, x, y);
    assert!(
        rt.state
            .chords
            .editing
            .as_ref()
            .is_some_and(|edit| edit.line == 0),
        "clicking row 2's lane opens the editor on the wrapped line"
    );
    key(&mut rt, Key::Text("Am".to_string()));
    key(&mut rt, Key::Enter);
    assert!(
        offsets_of(&rt.state, 0)
            .iter()
            .any(|(name, at)| name == "Am" && *at == (second_start + add_local) as u32),
        "the new chord lands at row 2's byte {}: {:?}",
        second_start + add_local,
        offsets_of(&rt.state, 0)
    );

    // Edit the second row's chip by double-clicking its pill; its editor anchors on row 2.
    rt.click("chord-pill-0-1");
    key(&mut rt, Key::Enter);
    let editor = rect(&rt, "inline-chord-field");
    assert!(
        editor[1] > row1.rect[1] + 10.0,
        "the inline editor opens over row 2's lane: editor {editor:?}, row2 {row2:?}"
    );
    key(&mut rt, Key::Escape);

    // Drag the first row's chip within row 1 without disturbing the second row's chord.
    let (drag_local, _) = LONG_LYRIC[..first_row.next.unwrap()]
        .char_indices()
        .nth(7)
        .unwrap();
    let from = (
        first_pill[0] + first_pill[2] * 0.5,
        first_pill[1] + first_pill[3] * 0.5,
    );
    let target = char_centre(
        &LONG_LYRIC[..first_row.next.unwrap()],
        row1.rect,
        drag_local,
        -8.0,
    );
    drag(&mut rt, from, target);
    assert!(
        offsets_of(&rt.state, 0)
            .iter()
            .any(|(name, at)| name == "C" && *at == drag_local as u32),
        "the first row's chip drags to row 1's column: {:?}",
        offsets_of(&rt.state, 0)
    );
    assert!(
        offsets_of(&rt.state, 0)
            .iter()
            .any(|(name, at)| name == "G" && *at == second_start as u32),
        "the second row's chip stays put: {:?}",
        offsets_of(&rt.state, 0)
    );
}

/// At 1.1× text scale the lane, chip box, paragraph gaps and inline editor scale with the
/// lyrics line height; the chip stays in its lane and the editor keeps the same clearance (#42).
#[test]
fn lane_and_editor_metrics_scale_with_the_lyrics_text_size() {
    let mut s = fixture();
    s.text_scale = 1.1;
    let m = theme::SheetMetrics::new(1.1);
    let mut rt = runtime(s);

    let row = rt.text_line("lyrics", 0).expect("first line laid out").rect;
    let strip = rect(&rt, "chord-strip-0");
    let pill = rect(&rt, "chord-pill-0-1");
    assert!(
        (strip[3] - m.lane_offset).abs() <= 0.5,
        "lane scales: {strip:?}"
    );
    assert!(
        (strip[1] + strip[3] - row[1]).abs() <= 0.5,
        "lane sits above row: {strip:?}, row {row:?}"
    );
    assert!(
        (pill[3] - m.chip_h).abs() <= 0.5,
        "chip height scales: {pill:?}"
    );
    assert!(
        pill[1] + pill[3] <= row[1] + 0.5,
        "the chip clears the lyric row: pill {pill:?}, row {row:?}"
    );

    rt.update(|s, tx| chords::begin_edit(s, 0, 1, None, tx));
    for _ in 0..3 {
        rt.frame(0.0);
    }
    let editor = rect(&rt, "inline-chord-field");
    assert!(
        (editor[3] - m.editor_h).abs() <= 0.5,
        "the inline editor height scales to {}: {editor:?}",
        m.editor_h
    );
    let expected_top = pill[1] - m.editor_lift;
    assert!(
        (editor[1] - expected_top).abs() <= 1.0,
        "the editor keeps its scaled lift above the chip: {editor:?} vs {expected_top}"
    );
    assert!(
        editor[1] + editor[3] < row[1] + m.line_h * 0.25,
        "the scaled editor clears the lyric glyphs: editor {editor:?}, row {row:?}"
    );
}

#[test]
fn drag_targets_the_character_under_the_pointer() {
    let lyrics = "abcdefghijkl";
    // Left, middle and right of one line: each drop lands on the byte under the pointer, not one
    // column to its right as a raw caret boundary would.
    for target in [2usize, 5, 9] {
        let mut rt = runtime(one_chip_song(lyrics, 0));
        let (line, rect) = line_at(&rt, 0);
        assert_eq!(line, lyrics);
        let from = match rt.find("chord-pill-0-0") {
            Some(point) => point,
            None => panic!("the C pill is mounted"),
        };
        drag(&mut rt, from, char_centre(lyrics, rect, target, -8.0));
        assert_eq!(
            offsets_of(&rt.state, 0),
            vec![("C".to_string(), target as u32)],
            "a drop on character {target} lands there"
        );
    }

    // Past the last character: the append slot, not the previous character.
    let mut rt = runtime(one_chip_song(lyrics, 0));
    let (_, rect) = line_at(&rt, 0);
    let from = match rt.find("chord-pill-0-0") {
        Some(point) => point,
        None => panic!("the C pill is mounted"),
    };
    let past = (
        rect[0] + lane::chip_x(lyrics, lyrics.len(), lyric_style()) + 12.0,
        rect[1] - 8.0,
    );
    drag(&mut rt, from, past);
    assert_eq!(
        offsets_of(&rt.state, 0),
        vec![("C".to_string(), lyrics.len() as u32)],
        "a drop past the line end appends after the last character"
    );
}

#[test]
fn drag_back_from_the_end_to_the_start() {
    let lyrics = "abcdefghij";
    let mut rt = runtime(one_chip_song(lyrics, lyrics.len()));
    let (_, rect) = line_at(&rt, 0);
    assert_eq!(offsets_of(&rt.state, 0), vec![("C".to_string(), 10)]);
    let from = match rt.find("chord-pill-0-0") {
        Some(point) => point,
        None => panic!("the end chip's pill is mounted"),
    };

    drag(&mut rt, from, char_centre(lyrics, rect, 0, -8.0));
    assert_eq!(
        offsets_of(&rt.state, 0),
        vec![("C".to_string(), 0)],
        "a chip in the append slot drags back to the start of the line"
    );
}

#[test]
fn drag_columns_are_field_relative_on_the_top_and_line_widget_lanes() {
    // The fixture's field is inset from the window's left edge: paragraph 0's lane is the
    // absolutely positioned top lane, later lines use `line_widget` lanes. Both resolve through
    // the field's own origin.
    let mut rt = runtime(fixture());
    let (first, first_rect) = line_at(&rt, 0);
    let (third, third_rect) = line_at(&rt, 2);
    assert!(
        first_rect[0] > 10.0 && third_rect[0] > 10.0,
        "the field has a non-zero origin: {first_rect:?}"
    );

    // Top lane: the Amaj7 chip (byte 11) onto a free column of the same line.
    let from = match rt.find("chord-pill-0-1") {
        Some(point) => point,
        None => panic!("the Amaj7 pill is mounted"),
    };
    drag(&mut rt, from, char_centre(&first, first_rect, 20, -8.0));
    assert!(
        offsets_of(&rt.state, 0)
            .iter()
            .any(|(name, at)| name == "Amaj7" && *at == 20),
        "the top lane resolves the drop in field space: {:?}",
        offsets_of(&rt.state, 0)
    );

    // `line_widget` lane: C#m7 (byte 0) on paragraph 2 to a free column.
    let from = match rt.find("chord-pill-2-0") {
        Some(point) => point,
        None => panic!("the C#m7 pill is mounted"),
    };
    drag(&mut rt, from, char_centre(&third, third_rect, 18, -8.0));
    assert!(
        offsets_of(&rt.state, 2)
            .iter()
            .any(|(name, at)| name == "C#m7" && *at == 18),
        "a line_widget lane resolves the drop in field space: {:?}",
        offsets_of(&rt.state, 2)
    );
}

#[test]
fn column_at_converts_window_points_with_the_field_origin() {
    let line = "Did you know";
    let field_x = 36.0;
    for rel in [0usize, 3, 6] {
        let local = lane::chip_x(line, rel, lyric_style()) + 1.0;
        assert_eq!(
            lane::column_at(line, local, rel, lyric_style()),
            rel,
            "field-space x on character {rel}"
        );
        assert_eq!(
            lane::column_at(line, field_x + local, rel, lyric_style()),
            rel,
            "the same point in window space, converted with field_x = {field_x}"
        );
    }
    // Past the last character the result is the text length in both spaces.
    let past = lane::chip_x(line, line.len(), lyric_style()) + 8.0;
    assert_eq!(
        lane::column_at(line, past, line.len(), lyric_style()),
        line.len()
    );
    assert_eq!(
        lane::column_at(line, field_x + past, line.len(), lyric_style()),
        line.len()
    );
}

#[test]
fn click_marker_inserts_at_the_clicked_column_on_a_line_widget_lane() {
    let mut rt = runtime(fixture());
    let caret_before = rt.state.doc.edit.focus;
    // Paragraph 2's lane is a `line_widget` inside the text flow, above its line.
    let (lyrics, rect) = line_at(&rt, 2);
    assert!(rect[0] > 10.0, "the field has a non-zero origin");
    let target = 12;
    let (x, y) = char_centre(&lyrics, rect, target, -8.0);

    rt.pointer_move(x, y);
    rt.frame(0.0);
    assert!(
        rt.find("chord-marker-2").is_some(),
        "hovering the lower lane shows its marker"
    );

    click(&mut rt, x, y);
    assert!(rt.state.chords.editing.is_some(), "the empty editor opened");
    assert_eq!(
        rt.state.doc.edit.focus, caret_before,
        "a press in the lane does not move the lyric caret"
    );

    key(&mut rt, Key::Text("G".to_string()));
    key(&mut rt, Key::Enter);
    assert!(
        offsets_of(&rt.state, 2)
            .iter()
            .any(|(name, at)| name == "G" && *at == target as u32),
        "the committed chip is at the clicked column {target}: {:?}",
        offsets_of(&rt.state, 2)
    );
}

// --- Same-offset clusters (#83) ----------------------------------------------

/// Three distinct chords at offset 0 on a wide-glyph line (wide advances keep a far column
/// clearly beyond the cluster's painted extent in every test font).
fn cluster_state(lyrics: &str) -> AppState {
    let mut s = AppState::default();
    let mut song = fixtures::empty_song();
    song.lines[0].lyrics = lyrics.to_string();
    song.lines[0].chords = vec![Chord::new(0, "C"), Chord::new(0, "G"), Chord::new(0, "Am")];
    song.lines.push(Line::new("second line"));
    s.doc.open(song);
    s
}

const WIDE_LINE: &str = "WWWWWWWWWWWWWWWW";

#[test]
fn same_offset_pills_mount_at_three_non_overlapping_rects() {
    let rt = runtime(cluster_state(WIDE_LINE));
    let rects = [
        rect(&rt, "chord-pill-0-0"),
        rect(&rt, "chord-pill-0-1"),
        rect(&rt, "chord-pill-0-2"),
    ];
    for (window, name) in rects.iter().zip(["C", "G", "Am"]) {
        assert!(
            (window[2] - lane::chip_width(name, lane::chord_style(&rt.state))).abs() <= 0.5,
            "pill for {name} keeps its shipped width: {window:?}"
        );
    }
    assert!(
        rects[0][1] == rects[1][1] && rects[1][1] == rects[2][1],
        "all three pills share the lane row: {rects:?}"
    );
    for pair in rects.windows(2) {
        let gap = pair[1][0] - (pair[0][0] + pair[0][2]);
        assert!(
            (gap - lane::CLUSTER_GAP).abs() <= 0.5,
            "adjacent cluster pills fan with the {0} pt gap, not on top of each other: {rects:?}",
            lane::CLUSTER_GAP
        );
    }
    // The measured painted rects fan the same way the pills mount.
    let state = cluster_state(WIDE_LINE);
    let lyrics = lane::line_text(
        &state.doc.edit.text,
        &lane::slot_for(&state, 0).expect("paragraph 0"),
    )
    .to_string();
    let chords = &state.doc.song.as_ref().expect("open").lines[0].chords;
    let painted = lane::painted_rects(&lyrics, chords, lyric_style(), lane::chord_style(&state));
    assert_eq!(painted.len(), 3);
    assert_eq!(painted[0].0, 0.0, "the first pill sits at the anchor x");
    assert!(
        (painted[1].0 - (painted[0].1 + lane::CLUSTER_GAP)).abs() <= 0.01
            && (painted[2].0 - (painted[1].1 + lane::CLUSTER_GAP)).abs() <= 0.01,
        "painted rects fan right by width + gap: {painted:?}"
    );
}

#[test]
fn resolve_collisions_shifts_a_touching_chord_forward() {
    // Chords on neighbouring glyphs paint overlapping pills (14 pt pill, one-glyph advance):
    // resolution advances the later chord to the first boundary whose pill clears the
    // earlier one by the collision pad, never moving the earlier chord.
    let state = AppState::default();
    let lyrics = "abcdefghij";
    let mut chords = vec![Chord::new(0, "C"), Chord::new(1, "J")];
    lane::resolve_collisions_with(
        lyrics,
        &mut chords,
        lyric_style(),
        lane::chord_style(&state),
        ChordDisplay::identity(),
    );
    assert_eq!(chords[0], Chord::new(0, "C"), "the earlier chord stays put");
    assert!(
        chords[1].at > 1,
        "the touching chord shifted forward: {chords:?}"
    );
    let rects = lane::painted_rects(lyrics, &chords, lyric_style(), lane::chord_style(&state));
    assert!(
        rects[1].0 >= rects[0].1 + lane::COLLISION_PAD - 0.01,
        "the resolved pills clear each other by the collision pad: {rects:?}"
    );

    // A same-offset cluster already fans clear of itself: resolution leaves it untouched.
    let mut cluster = vec![Chord::new(0, "C"), Chord::new(0, "G"), Chord::new(0, "Am")];
    lane::resolve_collisions_with(
        lyrics,
        &mut cluster,
        lyric_style(),
        lane::chord_style(&state),
        ChordDisplay::identity(),
    );
    assert_eq!(
        cluster,
        vec![Chord::new(0, "C"), Chord::new(0, "G"), Chord::new(0, "Am")],
        "fanned clusters are not collision-shifted"
    );

    // A single chord paints exactly where it always did.
    let mut single = vec![Chord::new(4, "C")];
    lane::resolve_collisions_with(
        lyrics,
        &mut single,
        lyric_style(),
        lane::chord_style(&state),
        ChordDisplay::identity(),
    );
    assert_eq!(single, vec![Chord::new(4, "C")]);
}

#[test]
fn empty_line_cluster_paints_from_the_line_start() {
    let mut s = AppState::default();
    let mut song = fixtures::empty_song();
    song.lines[0].chords = vec![Chord::new(0, "C"), Chord::new(0, "G"), Chord::new(0, "Am")];
    s.doc.open(song);
    let rt = runtime(s);

    let field = rect(&rt, "lyrics");
    let first = rect(&rt, "chord-pill-0-0");
    assert!(
        (first[0] - field[0]).abs() <= 1.0,
        "an empty line's cluster starts at its line start: pill {first:?}, field {field:?}"
    );
    let second = rect(&rt, "chord-pill-0-1");
    let third = rect(&rt, "chord-pill-0-2");
    assert!(
        second[0] >= first[0] + first[2] - 0.5 && third[0] >= second[0] + second[2] - 0.5,
        "the empty-line pills fan without overlap: {first:?} {second:?} {third:?}"
    );
}

#[test]
fn editing_one_cluster_chip_leaves_the_other_two() {
    let mut rt = runtime(cluster_state(WIDE_LINE));
    rt.click("chord-pill-0-1");
    assert_eq!(
        rt.state.chords.selected,
        Some((0, 1)),
        "the middle fanned pill is separately hit-testable"
    );

    key(&mut rt, Key::Enter);
    assert!(
        rt.state.chords.editing.is_some(),
        "Enter edits the middle chip"
    );
    rt.frame(0.0);
    let editor = rect(&rt, "inline-chord-field");
    let middle = rect(&rt, "chord-pill-0-1");
    assert!(
        editor[0] >= middle[0] - 0.5 && editor[0] < middle[0] + middle[2],
        "the editor anchors over the addressed (fanned) pill, not the cluster anchor: \
         editor {editor:?}, pill {middle:?}"
    );
    key(&mut rt, Key::Text("D".to_string()));
    key(&mut rt, Key::Enter);

    assert_eq!(
        offsets_of(&rt.state, 0),
        vec![
            ("C".to_string(), 0),
            ("D".to_string(), 0),
            ("Am".to_string(), 0)
        ],
        "only the addressed chip was renamed"
    );
    assert_eq!(rt.state.chords.selected, Some((0, 1)));
}

#[test]
fn delete_key_removes_only_the_selected_cluster_chip() {
    let mut rt = runtime(cluster_state(WIDE_LINE));
    rt.click("chord-pill-0-0");
    assert_eq!(rt.state.chords.selected, Some((0, 0)));

    let delete = KeyEvent {
        key: Key::Delete,
        mods: Mods::default(),
    };
    rt.update(|s, tx| {
        assert!(crate::keys::on_key_capture(s, &delete, tx));
    });
    rt.frame(0.0);

    assert_eq!(
        offsets_of(&rt.state, 0),
        vec![("G".to_string(), 0), ("Am".to_string(), 0)],
        "only the first cluster chip was deleted"
    );
    assert!(
        rt.find("chord-pill-0-2").is_none(),
        "two pills remain, re-keyed by index"
    );
}

#[test]
fn context_menu_clear_removes_only_that_cluster_chip() {
    let mut rt = runtime(cluster_state(WIDE_LINE));
    let (x, y) = match rt.find("chord-pill-0-1") {
        Some(point) => point,
        None => panic!("the middle cluster pill is mounted"),
    };
    rt.secondary_down(x, y);
    rt.secondary_up(x, y);
    rt.frame(0.0);
    rt.frame(0.0);
    assert_eq!(
        rt.state
            .chords
            .context
            .map(|context| (context.line, context.index)),
        Some((0, 1)),
        "the context menu is armed on the middle chip"
    );

    let (x, y) = match rt.find("chord-context-clear") {
        Some(point) => point,
        None => panic!("Clear Chord is mounted"),
    };
    click(&mut rt, x, y);

    assert_eq!(
        offsets_of(&rt.state, 0),
        vec![("C".to_string(), 0), ("Am".to_string(), 0)],
        "only the right-clicked chip was cleared"
    );
    assert!(rt.state.chords.context.is_none());
}

#[test]
fn popover_clear_removes_only_the_target_cluster_chip() {
    let mut s = cluster_state(WIDE_LINE);
    s.chords.selected = Some((0, 1));
    chords::add_chord(&mut s, &mut rune::Tx::default());
    let mut rt = runtime(s);
    assert_eq!(
        rt.state.chords.popover.as_ref().and_then(|p| p.target),
        Some((0, 1)),
        "setup: the popover targets the middle chip"
    );

    let (x, y) = match rt.find("add-chord-clear") {
        Some(point) => point,
        None => panic!("Clear is mounted"),
    };
    click(&mut rt, x, y);

    assert!(rt.state.chords.popover.is_none(), "the popover closed");
    assert_eq!(
        offsets_of(&rt.state, 0),
        vec![("C".to_string(), 0), ("Am".to_string(), 0)],
        "only the popover's target chip was cleared"
    );
}

#[test]
fn placement_free_accounts_for_fanned_cluster_extents() {
    let s = cluster_state(WIDE_LINE);
    assert!(
        !lane::is_placement_free(&s, 0, 0, "D", -1),
        "a new occupant may not join an occupied anchor"
    );
    assert!(
        !lane::is_placement_free(&s, 0, 1, "D", -1),
        "byte 1 sits under the cluster's painted extent"
    );
    assert!(
        !lane::is_placement_free(&s, 0, 5, "D", -1),
        "byte 5 sits under the last fanned pill, invisible to anchor-only geometry"
    );
    assert!(
        lane::is_placement_free(&s, 0, 14, "D", -1),
        "a column clear of the cluster's extent is free"
    );
    assert!(
        lane::is_placement_free(&s, 0, 0, "D", 1),
        "renaming a cluster member in place does not collide with its siblings"
    );
}

#[test]
fn nudge_moves_only_the_addressed_chip_next_to_a_cluster() {
    let mut s = AppState::default();
    let mut song = fixtures::empty_song();
    song.lines[0].lyrics = WIDE_LINE.to_string();
    song.lines[0].chords = vec![
        Chord::new(0, "C"),
        Chord::new(0, "G"),
        Chord::new(0, "Am"),
        Chord::new(14, "D"),
    ];
    song.lines.push(Line::new("second line"));
    s.doc.open(song);
    let mut tx = rune::Tx::default();

    // One character from the cluster is under its siblings' painted extent, but a
    // departing member is judged canonically: the nudge lands it on the next glyph and
    // only that chip changes.
    assert!(
        chords::nudge(&mut s, 0, 1, 1, &mut tx),
        "a cluster member nudges off its anchor to the next glyph"
    );
    assert_eq!(
        offsets_of(&s, 0),
        vec![
            ("C".to_string(), 0),
            ("Am".to_string(), 0),
            ("G".to_string(), 1),
            ("D".to_string(), 14)
        ]
    );

    // The far chip nudges by index; the cluster is untouched.
    assert!(chords::nudge(&mut s, 0, 3, 1, &mut tx), "D nudges right");
    assert_eq!(
        offsets_of(&s, 0),
        vec![
            ("C".to_string(), 0),
            ("Am".to_string(), 0),
            ("G".to_string(), 1),
            ("D".to_string(), 15)
        ]
    );
    assert_eq!(s.chords.selected, Some((0, 3)));
    assert!(chords::nudge(&mut s, 0, 3, -1, &mut tx), "D nudges back");
    assert_eq!(
        offsets_of(&s, 0).last().map(|(_, at)| *at),
        Some(14),
        "only D moved"
    );
}

#[test]
fn drag_moves_only_the_addressed_cluster_chip() {
    let mut rt = runtime(cluster_state(WIDE_LINE));
    let (lyrics, rect) = line_at(&rt, 0);
    assert_eq!(lyrics, WIDE_LINE);
    let from = match rt.find("chord-pill-0-1") {
        Some(point) => point,
        None => panic!("the middle cluster pill is mounted"),
    };
    // Cluster drags aim directly: the cursor over character 14 lands the chip there.
    drag(&mut rt, from, char_centre(&lyrics, rect, 14, -8.0));

    assert_eq!(
        offsets_of(&rt.state, 0),
        vec![
            ("C".to_string(), 0),
            ("Am".to_string(), 0),
            ("G".to_string(), 14)
        ],
        "only the dragged middle chip moved; its siblings kept offset 0 and order"
    );
}

/// Six chords bunched at offset 0 on a retyped line, as clearing a line and retyping it
/// leaves them (the reported screenshot shape).
fn bunched_state() -> AppState {
    let mut s = AppState::default();
    let mut song = fixtures::empty_song();
    song.lines[0].lyrics = "try to gently ever on the lee".to_string();
    song.lines[0].chords = ["A", "C#m", "E", "G#m7", "F#m", "Fm7"]
        .iter()
        .map(|name| Chord::new(0, *name))
        .collect();
    song.lines.push(Line::new("second line"));
    s.doc.open(song);
    s
}

#[test]
fn dragging_a_bunched_chip_aims_at_the_glyph_under_the_cursor() {
    // A bunched chip's pill paints fanned right of its glyph, but the drag aims where the
    // cursor is: the drop indicator (lane underline at the snapped target) sits directly
    // under the cursor, and the drop lands on that glyph — not shifted left by the chip's
    // fan offset, and not teleported past the cluster's painted extent (the departing
    // placement exemption is what allows the nearby glyph).
    let mut rt = runtime(bunched_state());
    let (lyrics, line_rect) = line_at(&rt, 0);
    let from = match rt.find("chord-pill-0-2") {
        Some(point) => point,
        None => panic!("the third bunched pill is mounted"),
    };
    let centre = char_centre(&lyrics, line_rect, 14, -8.0);

    rt.pointer_down(from.0, from.1);
    rt.frame(0.0);
    for step in 1..=6 {
        let t = step as f32 / 6.0;
        rt.pointer_move(
            from.0 + (centre.0 - from.0) * t,
            from.1 + (centre.1 - from.1) * t,
        );
        rt.frame(0.0);
    }
    assert_eq!(
        rt.state.chords.drag.as_ref().and_then(|drag| drag.target),
        Some((0, 14)),
        "the snapped target is the glyph under the cursor"
    );
    let indicator = rect(&rt, "chord-drop-target-0");
    let indicator_centre = indicator[0] + indicator[2] * 0.5;
    assert!(
        (indicator_centre - centre.0).abs() <= 4.0,
        "the drop indicator sits under the cursor: indicator centre {indicator_centre}, \
         cursor x {}, indicator rect {indicator:?}",
        centre.0
    );

    rt.pointer_up(centre.0, centre.1);
    rt.frame(0.0);
    assert_eq!(
        offsets_of(&rt.state, 0),
        vec![
            ("A".to_string(), 0),
            ("C#m".to_string(), 0),
            ("G#m7".to_string(), 0),
            ("F#m".to_string(), 0),
            ("Fm7".to_string(), 0),
            ("E".to_string(), 14),
        ],
        "only the dragged chip moved, onto the glyph under the cursor"
    );
}

#[test]
fn a_bunched_chip_can_leave_the_cluster_to_a_nearby_glyph() {
    // Placement for a *departing* cluster member is canonical: a glyph under the fan is
    // free for it (its siblings repack), even though a brand-new chord may not land there.
    let s = bunched_state();
    assert!(
        !lane::is_placement_free(&s, 0, 8, "New", -1),
        "a new occupant still may not land under the fan"
    );
    assert!(
        lane::is_placement_free(&s, 0, 8, "E", 2),
        "the addressed bunched chip may depart to a nearby free glyph"
    );

    let mut s = bunched_state();
    let mut tx = rune::Tx::default();
    assert!(
        chords::nudge(&mut s, 0, 2, 1, &mut tx),
        "a bunched chip nudges off its anchor once text occupies it"
    );
    assert_eq!(
        offsets_of(&s, 0),
        vec![
            ("A".to_string(), 0),
            ("C#m".to_string(), 0),
            ("G#m7".to_string(), 0),
            ("F#m".to_string(), 0),
            ("Fm7".to_string(), 0),
            ("E".to_string(), 1),
        ],
        "only the nudged chip moved, one glyph right"
    );
}

#[test]
fn set_near_on_an_empty_line_adds_instead_of_renaming() {
    // ⌘K with no target on an empty line that already carries a bunched chord adds the
    // new chord beside it; it must not rename the first chord at offset 0.
    let mut s = AppState::default();
    let mut song = fixtures::empty_song();
    song.lines[0].chords = vec![Chord::new(0, "C")];
    s.doc.open(song);

    assert!(chords::set_near(&mut s, 0, "G").is_some());
    assert_eq!(
        offsets_of(&s, 0),
        vec![("C".to_string(), 0), ("G".to_string(), 0)]
    );
}

#[test]
fn pressing_another_pill_commits_the_open_editor() {
    // Clicking a far pill while the inline editor is open dismisses it the usual
    // click-away way (a valid draft commits) instead of silently dropping the draft.
    let mut rt = runtime(cluster_state(WIDE_LINE));
    rt.click("chord-pill-0-0");
    key(&mut rt, Key::Enter);
    rt.frame(0.0);
    key(&mut rt, Key::Text("Z".to_string()));
    assert!(rt.state.chords.editing.is_some(), "the draft is open");

    rt.click("chord-pill-0-2");
    assert!(rt.state.chords.editing.is_none(), "the editor dismissed");
    assert_eq!(rt.state.chords.selected, Some((0, 2)));
    assert_eq!(
        offsets_of(&rt.state, 0),
        vec![
            ("Z".to_string(), 0),
            ("G".to_string(), 0),
            ("Am".to_string(), 0)
        ],
        "the draft committed before the press selected the other pill"
    );
}

#[test]
fn cluster_undo_restores_only_the_addressed_chip() {
    let mut s = cluster_state(WIDE_LINE);
    let mut tx = rune::Tx::default();

    assert!(chords::set_chord_at_index(&mut s, 0, 1, "D"));
    assert_eq!(
        offsets_of(&s, 0),
        vec![
            ("C".to_string(), 0),
            ("D".to_string(), 0),
            ("Am".to_string(), 0)
        ]
    );
    assert!(chords::undo(&mut s, &mut tx), "rename undoes");
    assert_eq!(
        offsets_of(&s, 0),
        vec![
            ("C".to_string(), 0),
            ("G".to_string(), 0),
            ("Am".to_string(), 0)
        ]
    );

    assert!(chords::clear_chord_at_index(&mut s, 0, 1));
    assert_eq!(
        offsets_of(&s, 0),
        vec![("C".to_string(), 0), ("Am".to_string(), 0)]
    );
    assert!(chords::undo(&mut s, &mut tx), "clear undoes");
    assert_eq!(
        offsets_of(&s, 0),
        vec![
            ("C".to_string(), 0),
            ("G".to_string(), 0),
            ("Am".to_string(), 0)
        ],
        "the cleared chip returns at its recorded index inside the cluster"
    );

    assert!(chords::move_chord_at_index(&mut s, 0, 1, 0, 14, &mut tx));
    assert!(chords::undo(&mut s, &mut tx), "move undoes");
    assert_eq!(
        offsets_of(&s, 0),
        vec![
            ("C".to_string(), 0),
            ("G".to_string(), 0),
            ("Am".to_string(), 0)
        ],
        "the moved chip returns to its recorded index; siblings never changed"
    );
}

// --- Add Chord popover (#24) -------------------------------------------------

fn rect(rt: &Runtime<AppState>, key: &str) -> [f32; 4] {
    match rt
        .elements()
        .into_iter()
        .find(|e| e.key.as_deref() == Some(key) && !e.exiting)
    {
        Some(element) => element.rect,
        None => panic!("{key} is laid out"),
    }
}

#[test]
fn add_chord_popover_is_300_wide_with_16pt_padding() {
    let rt = runtime(popover_state());
    let surface = rect(&rt, "add-chord-content");
    assert!(
        (surface[2] - 300.0).abs() <= 0.5,
        "the surface is 300 pt wide: {surface:?}"
    );

    // The body root sits inside the 16 pt inset, so it is the content box.
    let body = rect(&rt, "add-chord-body");
    assert!(
        (body[0] - (surface[0] + 16.0)).abs() <= 0.5
            && (body[2] - (surface[2] - 32.0)).abs() <= 0.5,
        "16 pt padding on both sides: body {body:?}, surface {surface:?}"
    );
    let body_right = body[0] + body[2];

    let field = rect(&rt, "add-chord-field");
    assert!(
        field[0] >= body[0] && field[0] + field[2] <= body_right,
        "the field stays inside the content box: {field:?}"
    );
    assert!(
        field[3] >= 24.0,
        "the field is a box, not a bare 14 pt line"
    );

    let set = rect(&rt, "add-chord-set");
    let clear = rect(&rt, "add-chord-clear");
    assert!(
        set[0] >= field[0] + field[2] - 0.5,
        "Set sits to the right of the field: field right {}, Set x {}",
        field[0] + field[2],
        set[0]
    );
    assert!(
        (clear[0] + clear[2] - body_right).abs() <= 0.5,
        "Set / Clear are aligned to the content box's right edge: {clear:?} vs {body_right}"
    );

    // One headline only: the Popover's own title row is gone, and the body carries the single
    // "Add a chord" label.
    let elements = rt.elements();
    assert_eq!(
        elements
            .iter()
            .filter(|e| e.key.as_deref() == Some("add-chord-title"))
            .count(),
        1,
        "exactly one headline"
    );
    assert!(
        elements
            .iter()
            .all(|e| !e.path.starts_with("kit-root/add-chord-content/header")),
        "the duplicated popover title header is gone"
    );

    for index in 0..chords::chord_names(&rt.state).len() {
        let row = rect(&rt, &format!("add-chord-chip-{index}"));
        assert!(
            row[0] >= body[0] && row[0] + row[2] <= body_right,
            "palette row {index} stays inside the content box: {row:?}"
        );
    }
}

#[test]
fn add_chord_palette_rows_are_left_aligned_at_24pt_pitch() {
    let rt = runtime(popover_state());
    let names = chords::chord_names(&rt.state);
    assert!(names.len() >= 7, "the fixture exercises the palette");
    let body = rect(&rt, "add-chord-body");
    let mut label_left: Option<f32> = None;
    let mut previous_y: Option<f32> = None;

    for index in 0..names.len() {
        let row = rect(&rt, &format!("add-chord-chip-{index}"));
        let label = rect(&rt, &format!("add-chord-chip-label-{index}"));
        if let Some(previous_y) = previous_y {
            let pitch = row[1] - previous_y;
            assert!(
                (pitch - 24.0).abs() <= 0.5,
                "row {index} is on a 24 pt pitch: {pitch}"
            );
        }
        previous_y = Some(row[1]);

        assert!(
            label[0] - row[0] <= 16.0,
            "row {index}'s label starts at the row's left edge, not centred: row {row:?}, label {label:?}"
        );
        assert!(
            label[0] < row[0] + row[2] * 0.5,
            "row {index}'s label is left of the row's centre"
        );
        assert!(
            label[0] >= body[0],
            "row {index}'s label stays inside the content box"
        );
        match label_left {
            Some(left) => assert!(
                (label[0] - left).abs() <= 0.5,
                "every palette label shares one left edge: {left} vs {}",
                label[0]
            ),
            None => label_left = Some(label[0]),
        }
        assert!(
            rt.find(&format!("add-chord-chip-{index}/icon")).is_none(),
            "palette rows have no chevron"
        );
    }
}

#[test]
fn add_chord_popover_fill_is_the_raised_surface_token() {
    for dark in [true, false] {
        let rt = runtime_in(popover_state(), dark);
        let surface = rt
            .elements()
            .into_iter()
            .find(|e| e.key.as_deref() == Some("add-chord-content") && e.role == "dialog")
            .unwrap_or_else(|| panic!("the popover surface is drawn (dark={dark})"));
        let raised = theme::surface::raised(crate::schemes::DEFAULT, dark);
        assert_eq!(
            surface.fill.hex(),
            raised.hex(),
            "the popover paints the raised-surface token (dark={dark})"
        );

        let k = theme::kit(crate::schemes::DEFAULT, dark);
        assert!(
            !k.elevation.md.is_empty(),
            "the popover carries elevation.md (dark={dark})"
        );
        if dark {
            assert_ne!(
                raised.hex(),
                k.c.bg_base.hex(),
                "dark: the raised fill is a step above the sheet"
            );
        } else {
            // The light card is already white (the top of the ramp), so the md shadow and the
            // surface border carry the separation instead of a lighter fill.
            assert_eq!(raised.hex(), k.c.surface_raised.hex());
            assert!(
                surface.border_color.is_some(),
                "light: the surface border separates the popover from the sheet"
            );
        }
    }
}

#[test]
fn add_chord_popover_reports_an_empty_song() {
    let mut s = AppState::default();
    s.doc.open(fixtures::empty_song());
    chords::add_chord(&mut s, &mut rune::Tx::default());
    let rt = runtime(s);
    assert!(chords::chord_names(&rt.state).is_empty());
    assert!(
        rt.find("add-chord-empty").is_some(),
        "an empty song gets a quiet empty state"
    );
    assert!(
        rt.find("add-chord-chip-0").is_none() && rt.find("add-chord-chip-list").is_none(),
        "no palette rows are drawn"
    );
}

#[test]
fn popover_set_commits_at_the_selected_chip() {
    let mut rt = popover_runtime();
    key(&mut rt, Key::Text("G".to_string()));
    assert_eq!(
        rt.state
            .chords
            .popover
            .as_ref()
            .map(|popover| popover.edit.text.as_str()),
        Some("G")
    );

    let (x, y) = match rt.find("add-chord-set") {
        Some(point) => point,
        None => panic!("Set is mounted"),
    };
    click(&mut rt, x, y);

    assert!(rt.state.chords.popover.is_none(), "the popover closed");
    assert!(
        chord_offsets(&rt.state, 0)
            .iter()
            .any(|(_, chord)| chord.name == "G" && chord.at == 11),
        "the selected chip was renamed in place: {:?}",
        chord_offsets(&rt.state, 0)
    );
}

#[test]
fn popover_clear_clears_the_selected_chip() {
    let mut rt = popover_runtime();
    let (x, y) = match rt.find("add-chord-clear") {
        Some(point) => point,
        None => panic!("Clear is mounted"),
    };
    click(&mut rt, x, y);

    assert!(rt.state.chords.popover.is_none(), "the popover closed");
    assert!(
        !chord_offsets(&rt.state, 0)
            .iter()
            .any(|(_, chord)| chord.at == 11),
        "the selected chip was cleared: {:?}",
        chord_offsets(&rt.state, 0)
    );
}

#[test]
fn popover_escape_closes_without_committing() {
    let mut rt = popover_runtime();
    let before = chord_offsets(&rt.state, 0);
    key(&mut rt, Key::Escape);
    rt.frame(0.0);

    assert!(
        rt.state.chords.popover.is_none(),
        "Escape closed the popover"
    );
    assert!(
        rt.find("add-chord-content").is_none(),
        "the popover surface unmounted"
    );
    assert_eq!(chord_offsets(&rt.state, 0), before, "no chord changed");
}

#[test]
fn chords_after_an_ordinary_join_hit_the_following_section_line() {
    // Regression (#75): joining the Verse's two lines shifts every later paragraph up one.
    // A chord set on the Pre-Chorus line afterwards must land on that flat line (its mark
    // intact), not on whichever line a stale section/local mapping names.
    let mut s = fixture();
    let joined = s.doc.edit.text.replacen(
        "Did you know when you came out,\ncovered in silver,",
        "Did you know when you came out,covered in silver,",
        1,
    );
    s.doc.edit.amend_text(joined);
    assert!(
        crate::ui::sheet::refresh(&mut s),
        "the join reconciles into the song"
    );
    let song = s.doc.song.as_ref().expect("fixture song");
    assert_eq!(song.lines.len(), 5);
    assert_eq!(song.lines[1].lyrics, "Half light, half light —");
    assert_eq!(
        song.lines[1].section.as_ref().expect("mark").kind,
        crate::domain::SectionKind::PreChorus
    );
    let slot = lane::slot_for(&s, 1).expect("pre-chorus paragraph");
    assert_eq!((slot.line, slot.section), (1, 1));

    assert!(
        chords::set_chord(&mut s, 1, 0, "F#m"),
        "set on the joined sheet"
    );
    let song = s.doc.song.as_ref().expect("fixture song");
    assert!(
        song.lines[1].chords.contains(&Chord::new(0, "F#m")),
        "the chord landed on the Pre-Chorus line: {:?}",
        song.lines[1].chords
    );
    assert_eq!(
        song.lines[2].chords,
        vec![Chord::new(4, "A"), Chord::new(24, "E")],
        "the Chorus line is untouched"
    );
    assert_eq!(
        s.doc
            .song
            .as_ref()
            .expect("fixture")
            .section_at(2)
            .map(|v| v.title),
        Some("Chorus"),
        "section colour/rule ownership follows the marks after the join"
    );
}

#[test]
fn lyric_geometry_follows_the_mono_setting_and_the_text_size() {
    // Regression: the lane measured every line with the fixed proportional font, so
    // with monospace lyrics on (the default) the hover marker and the click target sat at the
    // proportional width — about three-quarters of the way along a long line — while the glyphs
    // ran to the real end.
    let mut s = AppState::default();
    s.doc.open(fixtures::small_song());
    assert_eq!(
        lane::lyric_style(&s),
        theme::body_style(1.0, true),
        "the default state measures in the mono style"
    );

    let line = "I know we never had much time";
    let mono = lane::chip_x(line, line.len(), lane::lyric_style(&s));
    s.mono_lyrics = false;
    let prop = lane::chip_x(line, line.len(), lane::lyric_style(&s));
    assert!(
        mono > prop + 10.0,
        "mono advances further than the proportional body: {mono} vs {prop}"
    );

    s.text_scale = 1.1;
    let large = lane::chip_x(line, line.len(), lane::lyric_style(&s));
    assert!(
        large > prop + 10.0,
        "the Settings text size scales the measurement too: {large} vs {prop}"
    );
}

/// #84: chip geometry follows the chord size alone. The lyric column (`chip_x` on the lyric
/// style) never moves with it, and at the 1.3 maximum the pill keeps its 16 pt height and lane
/// position — only its width (and the glyphs inside) grow, so hit targets cannot drift.
#[test]
fn chord_geometry_follows_only_the_chord_size() {
    let mut s = fixture();
    let base = lane::chip_width("Amaj7", lane::chord_style(&s));
    s.chord_scale = 1.3;
    let big = lane::chip_width("Amaj7", lane::chord_style(&s));
    assert!(
        big > base + 4.0,
        "the chip widens at 130% chord size: {base} -> {big}"
    );
    assert_eq!(lane::chord_style(&s), theme::chord_style(1.3));

    // The lyrics size moves the column measurement, never the chip width.
    s.text_scale = 0.8;
    assert_eq!(
        lane::chip_width("Amaj7", lane::chord_style(&s)),
        big,
        "the lyrics size does not resize the chip"
    );
    assert_eq!(
        lane::lyric_style(&s),
        theme::body_style(0.8, s.mono_lyrics),
        "the lyric column stays on the lyric style"
    );

    let small_state = fixture();
    let rt_small = runtime(small_state);
    let pill_small = rect(&rt_small, "chord-pill-0-1");

    let mut big_state = fixture();
    big_state.chord_scale = 1.3;
    let rt_big = runtime(big_state);
    let pill_big = rect(&rt_big, "chord-pill-0-1");

    assert!(
        pill_big[2] > pill_small[2] + 4.0,
        "the laid-out pill widens at 130%: {pill_small:?} -> {pill_big:?}"
    );
    assert!(
        (pill_big[1] - pill_small[1]).abs() < 0.5 && (pill_big[0] - pill_small[0]).abs() < 0.5,
        "the pill's lane position does not drift: {pill_small:?} -> {pill_big:?}"
    );
    assert!(
        (pill_big[3] - theme::metrics::CHIP_H).abs() < 0.5,
        "the pill keeps the fixed chip height at 130%: {pill_big:?}"
    );
}

// --- Inline editor dismissal (#74) -------------------------------------------

/// Open the empty inline editor for a new chord on line 0 at a free column, through the same
/// `begin_add` the lane marker calls. Returns the column (byte offset into the line's lyrics).
fn open_new_chord_editor(rt: &mut Runtime<AppState>) -> usize {
    let rel = 5;
    let slot = match lane::slot_for(&rt.state, 0) {
        Some(slot) => slot,
        None => panic!("paragraph 0 exists"),
    };
    let abs = slot.lyrics_start + rel;
    rt.update(|s, tx| chords::begin_add(s, 0, abs, tx));
    rt.frame(0.0);
    rt.frame(0.0);
    rt.frame(0.0);
    assert!(
        rt.state.chords.editing.is_some(),
        "setup: the empty editor opened"
    );
    assert!(
        rt.find("inline-chord-field").is_some(),
        "setup: the inline field is mounted"
    );
    rel
}

#[test]
fn clicking_off_a_new_chord_closes_the_empty_editor() {
    let mut rt = runtime(fixture());
    open_new_chord_editor(&mut rt);
    assert_eq!(
        rt.presented_focus_key(),
        Some("inline-chord-field"),
        "setup: the inline field holds focus"
    );
    let before = offsets_of(&rt.state, 0);

    rt.click("lyrics");
    rt.frame(0.0);
    rt.frame(0.0);

    assert!(
        rt.state.chords.editing.is_none(),
        "clicking the lyrics dismisses the empty editor"
    );
    assert!(
        rt.find("inline-chord-field").is_none(),
        "the inline field unmounted after clicking off"
    );
    assert_ne!(
        rt.presented_focus_key(),
        Some("inline-chord-field"),
        "focus left the inline field"
    );
    assert_eq!(
        offsets_of(&rt.state, 0),
        before,
        "an empty new slot adds no chip"
    );
}

#[test]
fn clicking_off_a_typed_new_chord_commits_it() {
    let mut rt = runtime(fixture());
    let rel = open_new_chord_editor(&mut rt);

    key(&mut rt, Key::Text("G".to_string()));
    assert_eq!(
        rt.state
            .chords
            .editing
            .as_ref()
            .map(|edit| edit.edit.text.as_str()),
        Some("G"),
        "setup: the draft reached the field"
    );
    assert!(
        rt.state
            .chords
            .editing
            .as_ref()
            .is_some_and(|edit| edit.valid),
        "setup: G at byte {rel} is a free placement"
    );

    rt.click("lyrics");
    rt.frame(0.0);
    rt.frame(0.0);

    assert!(rt.state.chords.editing.is_none(), "the editor closed");
    assert!(
        rt.find("inline-chord-field").is_none(),
        "the inline field unmounted after clicking off"
    );
    assert!(
        offsets_of(&rt.state, 0)
            .iter()
            .any(|(name, at)| name == "G" && *at == rel as u32),
        "the typed chord was committed at byte {rel}: {:?}",
        offsets_of(&rt.state, 0)
    );
}

#[test]
fn clicking_off_an_invalid_new_chord_discards_it() {
    let mut rt = runtime(fixture());
    open_new_chord_editor(&mut rt);

    // A long name at byte 5 runs into the Amaj7 chip at byte 11, so it cannot be placed.
    for ch in "Gmaj7xxxxxxxxxx".chars() {
        key(&mut rt, Key::Text(ch.to_string()));
    }
    assert!(
        rt.state
            .chords
            .editing
            .as_ref()
            .is_some_and(|edit| !edit.valid),
        "setup: the long draft is invalid at its slot"
    );
    // Enter still keeps an invalid draft open; only leaving the field discards it.
    key(&mut rt, Key::Enter);
    assert!(
        rt.state.chords.editing.is_some(),
        "setup: Enter keeps an invalid draft open"
    );
    let before = offsets_of(&rt.state, 0);

    rt.click("lyrics");
    rt.frame(0.0);
    rt.frame(0.0);

    assert!(
        rt.state.chords.editing.is_none(),
        "clicking off dismisses an invalid draft instead of leaving it open"
    );
    assert!(
        rt.find("inline-chord-field").is_none(),
        "the inline field unmounted after clicking off"
    );
    assert_eq!(
        offsets_of(&rt.state, 0),
        before,
        "the invalid name was discarded, not committed"
    );
}

#[test]
fn clicking_inside_the_inline_field_keeps_it_open() {
    let mut rt = runtime(fixture());
    open_new_chord_editor(&mut rt);
    let (x, y) = match rt.find("inline-chord-field") {
        Some(point) => point,
        None => panic!("setup: the inline field is mounted"),
    };

    rt.pointer_down(x, y);
    rt.pointer_up(x, y);
    rt.frame(0.0);
    rt.frame(0.0);

    assert!(
        rt.state.chords.editing.is_some(),
        "a press inside the field keeps the editor open"
    );
    assert!(
        rt.find("inline-chord-field").is_some(),
        "the inline field stays mounted"
    );
    assert_eq!(
        rt.presented_focus_key(),
        Some("inline-chord-field"),
        "the inline field keeps focus"
    );
}

#[test]
fn losing_focus_commits_a_valid_new_chord_and_clears_hover() {
    let mut rt = runtime(fixture());
    let rel = open_new_chord_editor(&mut rt);
    key(&mut rt, Key::Text("G".to_string()));
    assert!(
        rt.state.chords.hover_line.is_some(),
        "setup: the lane hover is armed while editing"
    );

    // A focus move that is not a pointer press (Tab, programmatic focus): the field's
    // focus-change observer must dismiss the editor the same way clicking off does.
    rt.update(|_, tx| tx.focus("lyrics", false));
    rt.frame(0.0);
    rt.frame(0.0);
    rt.frame(0.0);

    assert!(rt.state.chords.editing.is_none(), "the editor closed");
    assert!(
        offsets_of(&rt.state, 0)
            .iter()
            .any(|(name, at)| name == "G" && *at == rel as u32),
        "the valid draft was committed on focus loss: {:?}",
        offsets_of(&rt.state, 0)
    );
    assert!(
        rt.state.chords.hover_line.is_none() && rt.state.chords.hover_marker.is_none(),
        "dismissal cleared the lane hover state"
    );
    assert_ne!(
        rt.presented_focus_key(),
        Some("inline-chord-field"),
        "focus left the inline field"
    );
}

// --- Inline chord field sizing (#82) --------------------------------------------

/// The inline field is content-sized from the `C` placeholder while empty, grows with every
/// keystroke and shrinks on Backspace, anchored at its left edge throughout.
#[test]
fn inline_chord_field_grows_and_shrinks_with_the_draft() {
    let mut rt = runtime(fixture());
    open_new_chord_editor(&mut rt);

    let empty = rect(&rt, "inline-chord-field");
    let style = lane::chord_style(&rt.state);
    let placeholder_width = lane::chip_width("C", style) + 16.0;
    assert!(
        empty[2] < 40.0,
        "the empty field is minimal, not the old 78 pt wide: {empty:?}"
    );
    assert!(
        (empty[2] - placeholder_width).abs() <= 1.0,
        "empty width {} is the C placeholder plus padding ({placeholder_width})",
        empty[2]
    );

    for ch in "Gmaj7".chars() {
        key(&mut rt, Key::Text(ch.to_string()));
    }
    rt.frame(0.0);
    assert_eq!(
        rt.state
            .chords
            .editing
            .as_ref()
            .map(|edit| edit.edit.text.as_str()),
        Some("Gmaj7"),
        "setup: the draft reached the field"
    );
    let grown = rect(&rt, "inline-chord-field");
    assert!(
        grown[2] > empty[2],
        "typing Gmaj7 grew the field: {} -> {}",
        empty[2],
        grown[2]
    );
    // No clipping: the field covers the text measured in its own style, plus its horizontal
    // padding (6 pt a side) and border (1 pt a side), and the chip-based sizing.
    let field_text = measure("Gmaj7", &[], style, None).0;
    assert!(
        grown[2] + 1.0 >= field_text + 14.0,
        "Gmaj7 field {} fits its text ({field_text}) plus padding",
        grown[2]
    );
    assert!(
        grown[2] + 1.0 >= lane::chip_width("Gmaj7", style) + 16.0,
        "Gmaj7 field {} fits the measured chip width plus padding ({})",
        grown[2],
        lane::chip_width("Gmaj7", style) + 16.0
    );
    assert!(
        (grown[0] - empty[0]).abs() <= 1.0,
        "the left anchor stayed put while growing: empty {empty:?}, grown {grown:?}"
    );

    for _ in 0..4 {
        key(&mut rt, Key::Backspace);
    }
    rt.frame(0.0);
    assert_eq!(
        rt.state
            .chords
            .editing
            .as_ref()
            .map(|edit| edit.edit.text.as_str()),
        Some("G"),
        "setup: Backspace trimmed the draft to G"
    );
    let shrunk = rect(&rt, "inline-chord-field");
    assert!(
        shrunk[2] < grown[2],
        "backspacing to G shrank the field: {} -> {}",
        grown[2],
        shrunk[2]
    );
    assert!(
        (shrunk[2] - (lane::chip_width("G", style) + 16.0)).abs() <= 1.0,
        "shrunk width {} is the G chip width plus padding ({})",
        shrunk[2],
        lane::chip_width("G", style) + 16.0
    );
    assert!(
        (shrunk[0] - empty[0]).abs() <= 1.0,
        "the left anchor stayed put while shrinking: empty {empty:?}, shrunk {shrunk:?}"
    );
}
