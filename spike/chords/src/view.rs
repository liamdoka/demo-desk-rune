//! The spike's single view: one wrapping `text_input`, a keyed `TextHighlight` + `overline` per
//! chord, an optional real `line_widget` lane, and the two debug markers.

use rune::{
    Clause, Color, Cx, El, Family, Ime, LineFill, ScrollSpec, TextEdit, TextHighlight, TextLine,
    TextStyle, Tx, col, el, row, text, text_input,
};

use crate::fixture::{Fixture, LineKind};
use crate::probe::{self, Meta, Row};

pub const WINDOW: (f32, f32) = (980.0, 760.0);
pub const FIELD_W: f32 = 680.0;

/// Swift `ChordLaneStyle` constants the spike is asked to evaluate.
pub const LANE_H: f32 = 17.0;
pub const CHIP_H: f32 = 16.0;
pub const CHIP_R: f32 = 3.0;
pub const CHIP_INSET: f32 = 4.0;
pub const CHIP_HIT_PAD: f32 = 3.0;
#[allow(dead_code)] // recorded in the report; the fixture has no colliding chords.
pub const CHIP_COLLISION_PAD: f32 = 2.0;

const FG: Color = Color {
    r: 0.88,
    g: 0.89,
    b: 0.92,
    a: 1.0,
};
const DIM: Color = Color {
    r: 0.58,
    g: 0.60,
    b: 0.66,
    a: 1.0,
};
const BG: Color = Color {
    r: 0.075,
    g: 0.08,
    b: 0.095,
    a: 1.0,
};
const CHIP_BG: Color = Color {
    r: 0.30,
    g: 0.49,
    b: 1.0,
    a: 0.24,
};
const CHIP_RING: Color = Color {
    r: 0.44,
    g: 0.64,
    b: 1.0,
    a: 0.9,
};
const SECTION: Color = Color {
    r: 0.94,
    g: 0.44,
    b: 0.5,
    a: 1.0,
};
/// Marker at `cx.layout` / `window_layout` (the highlight's own glyph box).
const ACTUAL: Color = Color {
    r: 0.15,
    g: 0.9,
    b: 1.0,
    a: 0.95,
};
/// Marker at `Tx::text_line` + measured display prefix (where the glyph is drawn).
const PRED: Color = Color {
    r: 1.0,
    g: 0.2,
    b: 0.35,
    a: 0.95,
};

pub fn body() -> TextStyle {
    TextStyle::new(16.0, 400.0)
}

pub fn mono() -> TextStyle {
    TextStyle::new(12.0, 500.0).family(Family::Named("IBM Plex Mono"))
}

/// The whole-field mono variant that the C fallback would force.
pub fn mono_field() -> TextStyle {
    TextStyle::new(15.0, 400.0).family(Family::Named("IBM Plex Mono"))
}

#[derive(Clone, Debug, PartialEq)]
pub enum Want {
    Y(f32),
    Key(String, f32),
}

pub struct State {
    pub fx: Fixture,
    pub edit: TextEdit,
    pub want: Option<Want>,
    pub frame: u32,
    /// Visual line per chord, read with `Tx::text_line` in `poll`.
    pub lines: Vec<Option<TextLine>>,
    pub lane: bool,
    pub mono_field: bool,
    pub hide_chips: bool,
    pub pressed: Option<String>,
}

impl Default for State {
    fn default() -> Self {
        let fx = Fixture::build();
        let edit = TextEdit::new(&fx.text);
        let lines = vec![None; fx.chords.len()];
        State {
            fx,
            edit,
            want: None,
            frame: 0,
            lines,
            lane: false,
            mono_field: false,
            hide_chips: false,
            pressed: None,
        }
    }
}

// ── Scenes ──────────────────────────────────────────────────────────────────────────────────────

pub fn scene_plain(s: &mut State) {
    s.want = Some(Want::Y(0.0));
}

pub fn scene_scrolled_a(s: &mut State) {
    s.want = Some(Want::Y(520.0));
}

pub fn scene_scrolled_b(s: &mut State) {
    s.want = Some(Want::Y(1480.0));
}

pub fn scene_wrapped(s: &mut State) {
    // Put the continuation row of the long line near the top; the anchor is the highlight
    // itself, so this also exercises keyed highlighter scrolling.
    s.want = Some(Want::Key(format!("chord-{}", s.fx.wrap_chord), 110.0));
}

pub fn scene_selection(s: &mut State) {
    s.edit.focused = true;
    s.edit.set_selection(s.fx.sel_start, s.fx.sel_end);
    s.want = Some(Want::Y(0.0));
}

pub fn scene_ime(s: &mut State) {
    s.edit.focused = true;
    // Compose at the chord's own character: the preedit is inserted *before* it, so a stale
    // highlight offset leaves the chip over the preedit instead of over the character.
    let at = s.fx.chords[s.fx.ime_chord].byte;
    s.edit.set_caret(at);
    s.edit.ime(&Ime::Preedit(
        "かな".to_owned(),
        Some((6, 6)),
        vec![Clause::new(0..6).target()],
    ));
    let key = format!("chord-{}", s.fx.ime_chord);
    s.want = Some(Want::Key(key, 110.0));
}

pub fn scene_lane(s: &mut State) {
    s.lane = true;
    s.edit.focused = true;
    s.want = Some(Want::Y(0.0));
}

/// The verdict-B mitigation: the same composition with the keyed highlight chips suppressed.
pub fn scene_ime_hidden(s: &mut State) {
    scene_ime(s);
    s.hide_chips = true;
}

/// The C fallback on the same fixture: the field itself is monospace, so `ascii_metrics` is the
/// predictor rather than `measure`.
pub fn scene_mono(s: &mut State) {
    s.mono_field = true;
    s.want = Some(Want::Y(0.0));
}

// ── Poll ───────────────────────────────────────────────────────────────────────────────────────

/// Queues the one-shot scroll each scene asks for and reads a visual line for every chord (once,
/// then every 6 frames or while composing) so the prediction is never more than a few frames old.
pub fn poll(s: &mut State, _t: f64, tx: &mut Tx) -> bool {
    s.frame = s.frame.saturating_add(1);
    let mut changed = false;
    if let Some(want) = s.want.take() {
        match want {
            Want::Y(y) => tx.scroll_to_instant("sheet", 0.0, y),
            Want::Key(key, at) => tx.scroll_key_to(key, at),
        }
        changed = true;
    }

    for (i, c) in s.fx.chords.iter().enumerate() {
        let fresh = s.lines[i].is_none();
        if fresh || s.frame.is_multiple_of(6) || s.edit.is_composing() {
            let idx = i;
            tx.text_line("lyrics", c.byte, move |s: &mut State, line, _tx| {
                if s.lines[idx] != line {
                    s.lines[idx] = line;
                }
            });
        }
    }
    changed
}

// ── View ──────────────────────────────────────────────────────────────────────────────────────

pub fn view(s: &State, cx: &mut Cx<State>) -> El {
    let style = if s.mono_field { mono_field() } else { body() };
    let mono = mono();
    let field_layout = cx.layout("lyrics");
    let field_window = cx.window_layout("lyrics");

    let mut highlights: Vec<TextHighlight> = Vec::with_capacity(s.fx.chords.len());
    let mut overlines: Vec<(usize, usize, Option<Color>)> =
        Vec::with_capacity(s.fx.chords.len() + 32);
    let mut fills: Vec<LineFill> = Vec::with_capacity(32);
    for (i, c) in s.fx.chords.iter().enumerate() {
        if !s.hide_chips {
            highlights.push(
                TextHighlight::new(c.byte..c.end, CHIP_BG)
                    .ring(CHIP_RING, 1.0)
                    .pad(CHIP_INSET)
                    .radius(CHIP_R)
                    .vpad(2.5)
                    .key(format!("chord-{i}")),
            );
        }
        overlines.push((c.byte, c.end, Some(CHIP_RING)));
    }
    for line in &s.fx.lines {
        if matches!(line.kind, LineKind::Header(_)) {
            fills.push(
                LineFill::new(line.start, line.end)
                    .bg(Color {
                        r: 0.94,
                        g: 0.44,
                        b: 0.5,
                        a: 0.07,
                    })
                    .left_bar(3.0, SECTION)
                    .radius(2.0)
                    .outset(4.0, 2.0),
            );
            overlines.push((
                line.start,
                line.end,
                Some(Color {
                    r: 0.94,
                    g: 0.44,
                    b: 0.5,
                    a: 0.55,
                }),
            ));
        }
    }

    let mut field = text_input(&s.edit, style)
        .key("lyrics")
        .w_full()
        .color(FG)
        .selection_color(Color {
            r: 0.30,
            g: 0.52,
            b: 1.0,
            a: 0.42,
        })
        .on_edit(|s: &mut State| &mut s.edit)
        .text_highlights(highlights)
        .overlines(overlines)
        .line_fills(fills);

    if s.lane {
        let field_x = field_layout.map_or(0.0, |r| r[0]);
        for (li, line) in s.fx.lines.iter().enumerate() {
            if line.chords.is_empty() {
                continue;
            }
            let mut lane = el().key(format!("lane-{li}")).w_full().h(LANE_H);
            for (ci, &chord) in line.chords.iter().enumerate() {
                let key = format!("chord-{chord}");
                let Some(r) = cx.layout(&key) else { continue };
                let name = s.fx.chords[chord].name;
                let w = rune::text::measure(name, &[], mono, None).0 + 2.0 * CHIP_INSET;
                let x = r[0] - field_x - CHIP_INSET;
                let pill_key = format!("pill-{li}-{ci}");
                let chip = el()
                    .absolute(CHIP_HIT_PAD, CHIP_HIT_PAD)
                    .size(w.max(18.0), CHIP_H)
                    .fill(Color {
                        r: 0.10,
                        g: 0.12,
                        b: 0.17,
                        a: 1.0,
                    })
                    .border(1.0, CHIP_RING)
                    .radius(CHIP_R)
                    .center()
                    .child(text(name).font(mono).color(CHIP_RING));
                let pill = el()
                    .key(pill_key.clone())
                    .absolute(x - CHIP_HIT_PAD, -CHIP_HIT_PAD)
                    .size(
                        w.max(18.0) + 2.0 * CHIP_HIT_PAD,
                        CHIP_H + 2.0 * CHIP_HIT_PAD,
                    )
                    .fill(Color {
                        r: 0.0,
                        g: 0.0,
                        b: 0.0,
                        a: 0.0,
                    })
                    .on_press(move |s: &mut State| s.pressed = Some(pill_key.clone()))
                    .child(chip);
                lane = lane.child(pill);
            }
            let anchor = line.start.saturating_sub(1);
            field = field.line_widget(anchor, LANE_H, lane);
        }
    }

    let sheet = el()
        .key("sheet")
        .w_full()
        .h(620.0)
        .items_start()
        .scroll(ScrollSpec::default())
        .child(field);

    let title = text(format!(
        "U01 · chord geometry — {} lines · {} chords · marker: cyan cx.layout / red Tx::text_line+measure",
        s.fx.lines.len(),
        s.fx.chords.len()
    ))
    .font(TextStyle::new(12.0, 500.0))
    .color(DIM)
    .h(18.0);

    let legend = row()
        .gap(16.0)
        .items_center()
        .h(18.0)
        .child(swatch(ACTUAL, "layout/window_layout(\"chord-N\")"))
        .child(swatch(PRED, "text_line + measure (drawn glyph)"))
        .child(swatch(CHIP_RING, "chip pad 4 · radius 3 · lane 17/16"));

    let content = col()
        .key("content")
        .w(FIELD_W)
        .pt(16.0)
        .gap(8.0)
        .child(title)
        .child(legend)
        .child(sheet);

    // Probe + markers, computed in the view where `Cx::layout` is readable.
    let (display_text, _) = s.edit.display();
    let dmap = s.edit.display_map();
    let composing = s.edit.is_composing();

    let mut rows: Vec<Row> = Vec::new();
    let mut markers: Vec<El> = Vec::new();
    let sheet_top = cx.window_layout("sheet").map_or(-80.0, |r| r[1] - 40.0);
    let sheet_bottom = cx
        .window_layout("sheet")
        .map_or(WINDOW.1 + 80.0, |r| r[1] + r[3] + 40.0);

    for (i, c) in s.fx.chords.iter().enumerate() {
        let key = format!("chord-{i}");
        let layout = cx.layout(&key);
        let window = cx.window_layout(&key);

        let line = s.lines[i];
        let line_start_display =
            line.map(|l| dmap.model_to_display(l.start.min(s.edit.text.len())));
        let mut pred = None;
        let mut pred_model = None;
        let mut mono_x = None;
        if let (Some(l), Some(ds)) = (line, line_start_display) {
            let model = s.edit.text.as_str();
            let Some(model_to) = model.get(l.start..c.byte) else {
                continue;
            };
            pred_model = Some(l.rect[0] + measure(model_to, style));

            let display_to = dmap.model_to_display_end(c.byte);
            if let Some(text) = display_text.get(ds..display_to) {
                pred = Some(l.rect[0] + measure(text, style));
                mono_x = rune::text::ascii_metrics(style).and_then(|(adv, _, fixed_pitch)| {
                    fixed_pitch
                        .then(|| mono_advance(&adv, text))
                        .flatten()
                        .map(|w| l.rect[0] + w)
                });
            }
        }

        let marker_y = window
            .map(|w| (w[1], w[3]))
            .or_else(|| line.map(|l| (l.rect[1], l.rect[3])));
        if let (Some((y, h0)), Some(p)) = (marker_y, pred)
            && y + h0 > sheet_top
            && y < sheet_bottom
        {
            let h = (h0 - 2.0).clamp(6.0, 30.0);
            if let Some(w) = window {
                markers.push(
                    el().key(format!("mark-actual-{i}"))
                        .absolute(w[0] - 1.0, y + 1.0)
                        .size(3.0, h)
                        .fill(ACTUAL),
                );
            }
            markers.push(
                el().key(format!("mark-pred-{i}"))
                    .absolute(p, y + 1.0)
                    .size(1.0, h)
                    .fill(PRED),
            );
        }

        rows.push(Row {
            key,
            chord: i,
            byte: c.byte,
            line_start: line.map(|l| l.start),
            line_start_display,
            layout,
            window,
            line: line.map(|l| l.rect),
            pred,
            pred_model,
            mono: mono_x,
            chip_pad: CHIP_INSET,
        });
    }

    let first_line = rows
        .iter()
        .find_map(|r| r.line)
        .or_else(|| s.lines.iter().flatten().next().map(|l| l.rect));
    let meta = Meta {
        composing,
        field_layout,
        field_window,
        text_origin_x: first_line.map(|r| r[0]),
        content_width: first_line.map(|r| r[2]),
        text_bytes: s.edit.text.len(),
        display_bytes: display_text.len(),
        rows: rows.len(),
    };
    probe::publish(meta, rows);

    col()
        .key("root")
        .w_full()
        .h_full()
        .fill(BG)
        .items_center()
        .child(content)
        .children(markers)
}

fn measure(text: &str, style: TextStyle) -> f32 {
    if text.is_empty() {
        return 0.0;
    }
    rune::text::measure(text, &[], style, None).0
}

fn mono_advance(adv: &[f32; 95], text: &str) -> Option<f32> {
    let mut w = 0.0;
    for b in text.bytes() {
        if !(0x20..0x7f).contains(&b) {
            return None;
        }
        w += adv[(b - 0x20) as usize];
    }
    Some(w)
}

fn swatch(c: Color, label: &str) -> El {
    row()
        .gap(6.0)
        .items_center()
        .child(el().size(9.0, 9.0).fill(c).radius(2.0))
        .child(text(label).font(TextStyle::new(11.0, 400.0)).color(DIM))
}
