//! U11 acceptance tests. Geometry is the U01 harness in-tree: a real headless field, keyed
//! highlights and `measure` of the display prefix, tolerance 1 pt.

use rune::text::measure;
use rune::{Cx, El, Env, Ime, Runtime, text_input};

use crate::app::AppState;
use crate::domain::{Chord, Line, fixtures};
use crate::theme;
use crate::ui::chords::{self, DragState, lane};

fn view(s: &AppState, cx: &mut Cx<AppState>) -> El {
    let field = text_input(&s.doc.edit, theme::type_::BODY)
        .key("lyrics")
        .label("Song lyrics and chords")
        .w(680.0)
        .color(theme::kit(true).c.text_base)
        .on_edit(|s: &mut AppState| &mut s.doc.edit);
    chords::decorate(s, cx, field)
}

fn runtime(state: AppState) -> Runtime<AppState> {
    let env = Env {
        system_dark: true,
        scale: 1.0,
    };
    let mut rt = Runtime::new(state, view, (760.0, 900.0), env);
    for _ in 0..4 {
        rt.frame(0.0);
    }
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
    let section = match s
        .doc
        .song
        .as_ref()
        .and_then(|song| song.sections.get(slot.section))
    {
        Some(section) => section,
        None => panic!("section exists"),
    };
    let line = match section.lines.get(slot.local) {
        Some(line) => line,
        None => panic!("line exists"),
    };
    line.chords.iter().cloned().enumerate().collect()
}

#[test]
fn chip_x_matches_the_character() {
    let state = fixture();
    let text = state.doc.edit.text.clone();
    let slots = lane::line_slots(&state);
    let mut checked = 0;
    let rt = runtime(state);

    for slot in &slots {
        let Some(section) = rt
            .state
            .doc
            .song
            .as_ref()
            .and_then(|song| song.sections.get(slot.section))
        else {
            continue;
        };
        let Some(line) = section.lines.get(slot.local) else {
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
                measure(prefix, &[], theme::type_::BODY, None).0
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
                .map(|ch| measure(&ch.to_string(), &[], theme::type_::BODY, None).0)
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
        lane::is_placement_free(&s, 0, placed, "C", placed_index as isize, f32::INFINITY),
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
    let paragraph = 2; // "Half light, half light —"
    let mut index = 0;
    for _ in 0..200 {
        if !chords::nudge(&mut s, paragraph, index, 1) {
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
        !chords::nudge(&mut s, paragraph, index, 1),
        "a chord cannot nudge past the last character"
    );
    assert!(chord.at as usize + len.map(char::len_utf8).unwrap_or(0) <= line.len());
}

#[test]
fn drag_to_occupied_column_is_rejected() {
    let mut s = AppState::default();
    let mut song = fixtures::empty_song();
    song.sections[0].lines = vec![Line::new("abc"), Line::new("x")];
    song.sections[0].lines[0].chords =
        vec![Chord::new(0, "E"), Chord::new(1, "A"), Chord::new(2, "B")];
    song.sections[0].lines[1].chords = vec![Chord::new(0, "C")];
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
    // Byte 1 is on the fully occupied first line.
    chords::editor::resolve_drag(&mut s, 1);
    let drag = match s.chords.drag.as_ref() {
        Some(drag) => drag,
        None => panic!("the drag is armed"),
    };
    assert!(
        drag.target.is_none(),
        "no free column on an occupied line: the ghost stays invalid"
    );
}

#[test]
fn take_flag_hidden_below_600() {
    assert!(!lane::take_flag_visible(599.0));
    assert!(lane::take_flag_visible(600.0));
    assert!(lane::take_flag_visible(680.0));
}

#[test]
fn undo_after_move_restores_column() {
    let mut s = fixture();
    assert!(chords::move_chord(&mut s, 0, 0, 0, 1));
    assert!(
        chord_offsets(&s, 0)
            .iter()
            .any(|(_, chord)| chord.name == "E/B" && chord.at == 1),
        "the chip moved one character"
    );
    assert!(chords::undo_last(&mut s), "the move is in the chord log");
    assert!(
        chord_offsets(&s, 0)
            .iter()
            .any(|(_, chord)| chord.name == "E/B" && chord.at == 0),
        "undo restores the previous column"
    );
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
