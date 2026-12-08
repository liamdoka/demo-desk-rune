//! Numeric probe published from the view and injected into Rune's `--tree` dump.
//!
//! The view is the only place a highlight rect is readable through `Cx::layout`; it records one
//! row per chord every frame, and the tree hook writes the last frame's rows as `chord_geometry`
//! so a capture carries its own numbers.

use std::sync::Mutex;

use serde_json::{Value, json};

#[derive(Clone, Debug, Default)]
pub struct Row {
    pub key: String,
    pub chord: usize,
    pub byte: usize,
    /// Model byte the visual line starts at, from `Tx::text_line`.
    pub line_start: Option<usize>,
    /// Display byte the line starts at (differs under IME preedit).
    pub line_start_display: Option<usize>,
    /// `Cx::layout("chord-N")` — every viewport scrolled to the top-left.
    pub layout: Option<[f32; 4]>,
    /// `Cx::window_layout("chord-N")` — after scrolling.
    pub window: Option<[f32; 4]>,
    /// `Tx::text_line`'s line box.
    pub line: Option<[f32; 4]>,
    /// Where the glyph is drawn: line x + the display prefix's measured advance.
    pub pred: Option<f32>,
    /// Where the model prefix alone would put it (ignores IME preedit).
    pub pred_model: Option<f32>,
    /// The same prefix in the bundled mono, from `ascii_metrics`.
    pub mono: Option<f32>,
    /// The highlight's painted chip starts `pad` points left of this.
    pub chip_pad: f32,
}

impl Row {
    pub fn delta(&self) -> Option<f32> {
        match (self.window, self.pred) {
            (Some(r), Some(p)) => Some(r[0] - p),
            _ => None,
        }
    }

    pub fn delta_layout(&self) -> Option<f32> {
        match (self.layout, self.pred) {
            (Some(r), Some(p)) => Some(r[0] - p),
            _ => None,
        }
    }

    pub fn delta_model(&self) -> Option<f32> {
        match (self.window, self.pred_model) {
            (Some(r), Some(p)) => Some(r[0] - p),
            _ => None,
        }
    }

    pub fn delta_mono(&self) -> Option<f32> {
        match (self.window.or(self.layout), self.mono) {
            (Some(r), Some(p)) => Some(r[0] - p),
            _ => None,
        }
    }
}

#[derive(Clone, Debug, Default)]
pub struct Meta {
    pub composing: bool,
    pub field_layout: Option<[f32; 4]>,
    pub field_window: Option<[f32; 4]>,
    /// `Tx::text_line`'s x for the first line: the field's text origin.
    pub text_origin_x: Option<f32>,
    pub content_width: Option<f32>,
    pub text_bytes: usize,
    pub display_bytes: usize,
    pub rows: usize,
}

#[derive(Clone, Debug, Default)]
pub struct Snapshot {
    pub meta: Meta,
    pub rows: Vec<Row>,
}

static SNAPSHOT: Mutex<Option<Snapshot>> = Mutex::new(None);

pub fn publish(meta: Meta, rows: Vec<Row>) {
    *SNAPSHOT.lock().unwrap_or_else(|e| e.into_inner()) = Some(Snapshot { meta, rows });
}

pub fn snapshot() -> Option<Snapshot> {
    SNAPSHOT.lock().unwrap_or_else(|e| e.into_inner()).clone()
}

fn r3(x: f32) -> Value {
    json!((x * 1000.0).round() / 1000.0)
}

fn rect(r: Option<[f32; 4]>) -> Value {
    match r {
        Some([x, y, w, h]) => json!([r3(x), r3(y), r3(w), r3(h)]),
        None => Value::Null,
    }
}

fn num(x: Option<f32>) -> Value {
    x.map_or(Value::Null, r3)
}

impl Snapshot {
    pub fn to_json(&self) -> Value {
        let deltas: Vec<f32> = self.rows.iter().filter_map(|r| r.delta()).collect();
        let model: Vec<f32> = self.rows.iter().filter_map(|r| r.delta_model()).collect();
        let mono: Vec<f32> = self.rows.iter().filter_map(|r| r.delta_mono()).collect();
        let max_abs = |v: &[f32]| v.iter().fold(0.0f32, |m, &d| m.max(d.abs()));
        let over = |v: &[f32], t: f32| v.iter().filter(|&&d| d.abs() > t).count();

        let rows: Vec<Value> = self
            .rows
            .iter()
            .map(|r| {
                json!({
                    "key": r.key,
                    "chord": r.chord,
                    "byte": r.byte,
                    "line_start": r.line_start,
                    "line_start_display": r.line_start_display,
                    "layout": rect(r.layout),
                    "window": rect(r.window),
                    "line": rect(r.line),
                    "predicted_x": num(r.pred),
                    "predicted_model_x": num(r.pred_model),
                    "mono_x": num(r.mono),
                    "chip_x": r.window.map(|w| r3(w[0] - r.chip_pad)),
                    "delta_x": num(r.delta()),
                    "delta_layout_x": num(r.delta_layout()),
                    "delta_model_x": num(r.delta_model()),
                    "delta_mono_x": num(r.delta_mono()),
                })
            })
            .collect();

        json!({
            "question": "Cx::layout(\"chord-N\") vs Tx::text_line + measure — U01",
            "meta": {
                "composing": self.meta.composing,
                "field_layout": rect(self.meta.field_layout),
                "field_window": rect(self.meta.field_window),
                "text_origin_x": num(self.meta.text_origin_x),
                "content_width": num(self.meta.content_width),
                "text_bytes": self.meta.text_bytes,
                "display_bytes": self.meta.display_bytes,
                "rows": self.meta.rows,
            },
            "summary": {
                "compared": deltas.len(),
                "max_abs_delta_x": r3(max_abs(&deltas)),
                "over_half_pt": over(&deltas, 0.5),
                "over_one_pt": over(&deltas, 1.0),
                "model_max_abs_delta_x": r3(max_abs(&model)),
                "mono_max_abs_delta_x": r3(max_abs(&mono)),
                "mono_compared": mono.len(),
                "mono_over_one_pt": over(&mono, 1.0),
            },
            "rows": rows,
        })
    }
}

/// Writes the last published probe into every `--tree` dump as `chord_geometry`.
pub fn install_tree_hook() {
    rune::tooling::set_tree_hook(|tree| {
        if let Some(snapshot) = snapshot() {
            tree["chord_geometry"] = snapshot.to_json();
        }
    });
}
