//! Interaction checks the screenshots cannot assert: a line-widget pill hit test and a drag
//! selection that crosses a lane boundary.

use rune::{Env, Runtime};

use crate::view::{self, State, WINDOW};

#[test]
fn ime_display_map_offsets() {
    use rune::{Clause, Ime, TextEdit};
    let mut e = TextEdit::new("aaa\nbbb\nccc");
    e.set_caret(4); // start of "bbb"
    e.ime(&Ime::Preedit(
        "かな".into(),
        Some((6, 6)),
        vec![Clause::new(0..6).target()],
    ));
    let m = e.display_map();
    eprintln!("display {:?}", e.display().0);
    for b in [0usize, 3, 4, 5, 8] {
        eprintln!("model {b} -> display {}", m.model_to_display(b));
    }
    assert_eq!(m.model_to_display(0), 0);
    assert_eq!(m.model_to_display(3), 3);
}

#[test]
fn scroll_moves_the_visual_line() {
    let mut rt = Runtime::new(State::default(), view::view, WINDOW, Env::new(true, 2.0));
    rt.frame(0.0);
    let before = rt.text_line("lyrics", 20).expect("line").rect[1];
    rt.update(|_, tx| tx.scroll_to_instant("sheet", 0.0, 520.0));
    rt.frame(0.0);
    rt.frame(0.0);
    let after = rt.text_line("lyrics", 20).expect("line").rect[1];
    eprintln!("scroll y: before {before} after {after}");
    assert!(
        after < before - 300.0,
        "the scroll request moved the text: {before} -> {after}"
    );
}

#[test]
#[allow(clippy::field_reassign_with_default)]
fn pill_in_a_line_widget_is_hit_testable() {
    let mut state = State::default();
    state.lane = true;
    let mut rt = Runtime::new(state, view::view, WINDOW, Env::new(true, 2.0));
    rt.frame(0.0);
    rt.frame(0.0);
    let line_key = format!("pill-{}-0", rt.state.fx.lane_line);
    rt.update(|_, tx| tx.scroll_key_to(line_key, 200.0));
    rt.frame(0.0);
    rt.frame(0.0);

    let key = format!("pill-{}-0", rt.state.fx.lane_line);
    let (x, y) = rt
        .find(&key)
        .unwrap_or_else(|| panic!("{key} is not mounted"));
    let (rect, _) = rt.presented(&key).expect("presented pill");
    assert!(
        rt.contains(&key, x, y),
        "{key} is not hit-testable at its centre"
    );
    rt.pointer_down(x, y);
    rt.pointer_up(x, y);
    rt.frame(0.0);
    assert_eq!(rt.state.pressed.as_deref(), Some(key.as_str()));

    // The Swift hit pad is 3 pt beyond the 16 pt chip, so a press 1 pt inside the target's top
    // edge is still the pill even though it is above the painted chip.
    let pad_x = rect[0] + rect[2] / 2.0;
    let pad_y = rect[1] + 1.0;
    assert!(
        rt.contains(&key, pad_x, pad_y),
        "{key} hit pad reaches 3 pt above the chip"
    );
    rt.state.pressed = None;
    rt.pointer_down(pad_x, pad_y);
    rt.pointer_up(pad_x, pad_y);
    rt.frame(0.0);
    assert_eq!(
        rt.state.pressed.as_deref(),
        Some(key.as_str()),
        "the 3 pt hit pad is not clickable"
    );
}

#[test]
#[allow(clippy::field_reassign_with_default)]
fn drag_selection_crosses_a_lane_boundary() {
    let mut state = State::default();
    state.lane = true;
    state.edit.focused = true;
    let mut rt = Runtime::new(state, view::view, WINDOW, Env::new(true, 2.0));
    rt.frame(0.0);
    rt.frame(0.0);

    let line = rt.state.fx.lane_line;
    let from = rt.state.fx.lines[line].start;
    let to = rt.state.fx.lines[line + 1].start;
    let a = rt.text_line("lyrics", from).expect("line");
    let b = rt.text_line("lyrics", to).expect("next line");
    let start = (a.rect[0] + 30.0, a.rect[1] + a.rect[3] / 2.0);
    let end = (b.rect[0] + 30.0, b.rect[1] + b.rect[3] / 2.0);

    // The start must be inside the text, not the lane gap.
    rt.pointer_move(start.0, start.1);
    rt.pointer_down(start.0, start.1);
    rt.pointer_move(start.0 + 1.0, start.1 + 1.0);
    for k in 1..=8 {
        let f = k as f32 / 8.0;
        rt.pointer_move(
            start.0 + (end.0 - start.0) * f,
            start.1 + (end.1 - start.1) * f,
        );
        rt.frame(0.0);
    }
    rt.pointer_up(end.0, end.1);
    rt.frame(0.0);

    let (anchor, focus) = (
        rt.state.edit.anchor.min(rt.state.edit.focus),
        rt.state.edit.anchor.max(rt.state.edit.focus),
    );
    eprintln!(
        "drag selection: {anchor}..{focus} across {from}->{to}, lane above line {}",
        line + 1
    );
    assert!(focus > from, "the drag selected text: {anchor}..{focus}");
    assert!(
        focus >= to,
        "the selection crossed the lane into the next line: {anchor}..{focus}, next {to}"
    );
}
