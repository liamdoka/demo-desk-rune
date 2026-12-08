//! U01 — chord-geometry spike (throwaway).
//!
//! One wrapping `text_input` with a keyed `TextHighlight` + `overline` per chord. The view reads
//! each highlight's rect through `Cx::layout` / `Cx::window_layout` and draws a cyan marker there
//! plus a red one at the x predicted from `Tx::text_line` + `rune::text::measure`; every `--tree`
//! dump carries the numeric comparison under `chord_geometry`.
//!
//! ```text
//! cd spike/chords
//! cargo run -- --scene plain      --snap ../../docs/spike/plain.png  --tree ../../docs/spike/plain.tree.json --settle
//! cargo run -- --scene scrolled-a --snap ../../docs/spike/scrolled-a.png --tree ../../docs/spike/scrolled-a.tree.json --settle
//! ```
//!
//! Scenes: plain, scrolled-a, scrolled-b, wrapped, selection, ime, ime-hidden, lane, mono.

#![forbid(unsafe_code)]

mod fixture;
mod probe;
mod view;

#[cfg(test)]
mod tests;

use rune::AppSpec;

const MONO: &[u8] = include_bytes!("../assets/IBMPlexMono-Regular.ttf");

fn main() {
    if std::env::args().any(|a| a == "--info") {
        let fx = fixture::Fixture::build();
        println!(
            "lines={} chords={} wrap_chord={} (line {}) lane_line={} ime_chord={} (line {}) sel={}..{}",
            fx.lines.len(),
            fx.chords.len(),
            fx.wrap_chord,
            fx.chords[fx.wrap_chord].line,
            fx.lane_line,
            fx.ime_chord,
            fx.chords[fx.ime_chord].line,
            fx.sel_start,
            fx.sel_end,
        );
        return;
    }
    // Register the bundled mono in the process-wide text system too, so the view's
    // `rune::text::measure` / `ascii_metrics` predict with the same face the field shapes with.
    let _ = rune::text::add_font(MONO);
    probe::install_tree_hook();
    rune::set_app_id("dev.demodesk.chordspike");
    rune::run(AppSpec {
        scenes: SCENES,
        min_size: Some(view::WINDOW),
        fonts: &[MONO],
        families: ("Inter", "IBM Plex Mono"),
        poll: Some(view::poll),
        ..AppSpec::new(
            "U01 chord geometry",
            view::WINDOW,
            view::State::default,
            view::view,
        )
    });
}

/// A scene per case the brief asks for, plus the lane and the mono fallback.
type Scene = (&'static str, fn(&mut view::State));

const SCENES: &[Scene] = &[
    ("plain", view::scene_plain),
    ("scrolled-a", view::scene_scrolled_a),
    ("scrolled-b", view::scene_scrolled_b),
    ("wrapped", view::scene_wrapped),
    ("selection", view::scene_selection),
    ("ime", view::scene_ime),
    ("ime-hidden", view::scene_ime_hidden),
    ("lane", view::scene_lane),
    ("mono", view::scene_mono),
];
