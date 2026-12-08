# U01 — chord geometry on a real `text_input` (spike result)

**Verdict: B.** Keyed `TextHighlight` rects are exact on a proportional, wrapped, scrolled,
selected field — max |Δx| **0.008 pt** across all **349** chords in every such scene. During an
IME composition they are wrong: **348 / 349** chords are more than 1 pt off, up to **640.6 pt**, and
a chord that starts a visual line slides onto the *previous* line. Omit the chord chips and lane
pills while `edit.is_composing()` (the keyed highlights *are* the chip paint) and re-read on commit;
ADR-4 otherwise stands.

## Question

Are the rects behind `Cx::layout("chord-N")` accurate enough to place a chord pill at its character
under (a) plain proportional text, (b) scrolling, (c) a soft-wrapped line, (d) an IME preedit, and
(e) an active selection — and does a pill inside an `El::line_widget` gap hit-test without breaking
drag selection across the lane?

## Method

Throwaway crate `spike/chords/` pinned to the app's Rune rev (`2db19d8…`) with the same
`[patch.crates-io]` block. One `text_input` (no `nowrap`), 16 pt Inter, 680 pt wide, inside a
vertical `scroll` viewport. Fixture: 200 paragraphs, a header every 8 lines, two long lyric lines
that wrap; **349 chords**, one per word start at ~12-byte intervals.

Per chord: `TextHighlight::new(byte..byte+1, bg).ring(…).pad(4).radius(3).vpad(2.5).key("chord-N")`
plus `El::overline(byte, end, …)` and a section `LineFill` on each header. Two debug markers per
chord (cyan 3 pt, red 1 pt): cyan = `Cx::window_layout("chord-N")` (its x is `Cx::layout`'s x; see
limit 2), red = `text_line.rect[0] + measure(display prefix)`. The view publishes every row, and a
`rune::tooling::set_tree_hook` writes it into each `--tree` dump under `chord_geometry`, so a capture
carries its own numbers (`summary.max_abs_delta_x`, `over_one_pt`, `rows[]`).

`Δx = window_layout.x − (text_line.rect[0] + measure(display[line_start_display..byte_display]))`.
The predicted x is where the glyph is drawn; `pad`/`ring`/`vpad` are paint-only and are not part of
the rect (limit 3). The mono scene repeats the same measurement with the field itself set in bundled
IBM Plex Mono, predicting from `ascii_metrics`.

The IME case is captured twice: scene `ime` sets `TextEdit::ime(&Ime::Preedit(…))` directly, and
`docs/spike/ime.script.json` does it through the real script grammar
(`{"type":"ime","preedit":"かな","cursor":[6,6]}`) after a tap on `chord-1`. Both agree.

## Numbers

| scene | scroll (pt) | chords | max abs Δx (pt) | over 1 pt | mono: n / max Δx |
|---|---|---|---|---|---|
| `plain` | 0 | 349 | 0.008 | 0 | 0 / – |
| `scrolled-a` | 520 | 349 | 0.008 | 0 | 0 / – |
| `scrolled-b` | 1480 | 349 | 0.008 | 0 | 0 / – |
| `wrapped` (keyed scroll) | 650 | 349 | 0.008 | 0 | 0 / – |
| `selection` | 0 | 349 | 0.008 | 0 | 0 / – |
| `ime` (TextEdit preedit) | 0 | 349 | **640.609** | **348** | 0 / – |
| `ime-script` (`--script`) | 0 | 349 | **640.609** | **348** | 0 / – |
| `lane` (line widgets on) | 0 | 349 | 0.008 | 0 | 0 / – |
| `mono` (mono field) | 0 | 349 | 0.000 | 0 | 349 / 0.000 |

Representative rows (from the runs):

| chord | scene | highlight `(x, y)` | predicted x | Δx |
|---|---|---|---|---|
| 0 | plain | 257.453, 88 | 257.453 | 0.000 |
| 2 | plain | 255.867, 108 | 255.875 | −0.008 |
| 65 (wrap row) | wrapped | 282.766, 178 | 282.766 | 0.000 |
| 2 | ime | 214.211, 108 | 255.875 | **−41.664** |
| 64 | ime | 790.609, **808** | 150.000 at line y **828** | **+640.609** |

The largest IME error is the line-crossing case: the chip for a chord at a visual line start is at
the *tail of the previous line* (x 790.6, y 808) while the glyph is at the line start
(x 150, y 828). Every chord after the insertion is drawn six display bytes earlier than its model
offset, so the error is the width of those six bytes — 32 pt at the caret, up to ~55 pt on these
fixture lines — because `TextHighlight` offsets are model bytes used as display bytes.

Lane and drag checks (`cargo test`, 4 tests): a pill is hit-testable at its centre and at 1 pt inside
the 3 pt hit pad above the painted chip; a drag from line *n* through the lane into line *n+1*
selects across the boundary (`9..44` in the fixture). Adding 175 lanes (7 015 pt field height) does
not change any highlight rect beyond 0.008 pt.

## Verdict

**B — accurate except while composing.** Not A (IME is catastrophic), not C (proportional geometry is
exact; monospace is unnecessary), not D (the lane works and is hit-testable). Consequence for U11:
while `edit.is_composing()`, **omit the keyed `TextHighlight`s as well as the lane pills** (the
highlights *are* the chip paint), keep `overline`/`LineFill`/`line_widget` (they are remapped), and
re-read `chord-N` on commit. During composition `cx.layout("chord-N")` is absent, so a popover that
anchors to a chord falls back to the caret or waits. If a pill must be visible while composing,
place it from the remapped `overline`/display prefix, never from a model-offset highlight.

## Exact API limits found

Paths are in the read-only clone.

1. **`TextHighlight` is not remapped through the IME display map.** `El::text_highlight` pushes the
   model range straight onto the text spec (`crates/rune/src/el/text/spans.rs:394-402`), while
   `sync_input_rich` remaps `overline` (`crates/rune/src/el/text/pills.rs:387-393`), `LineFill`
   (`:404-417`), `line_widget` (`:420-433`) and line layouts — but never `cold.highlights`
   (`:332-433`). The box lookup only accounts for elision, not composition
   (`crates/rune/src/runtime/selection/links.rs:24-26, 279-284`). This is G1, confirmed.
2. **`Cx::layout` reads unscrolled layout by design** (`crates/rune/src/runtime/layout_read.rs:298-301`,
   `layout_of` at `:548-562`). Its **x** is unchanged by vertical scrolling (ADR-4's lane use is
   fine); its **y** is not. Use `Cx::window_layout` for anything placed in window coordinates, or
   for a horizontally scrolled field (`runtime/layout_read.rs:352-364`).
3. **The highlight rect is the glyph range box, not the painted chip.** `pad`, `ring`, `vpad` and
   `radius` are paint-only expansions (`crates/rune-text/src/layout/span.rs:619-687`); the rect
   comes from `flow.range_boxes` without them (`crates/rune/src/runtime/selection/links.rs:271-285`).
   Place a chip at `rect[0] - pad`, width `rect[2] + 2*pad`. For the Swift 4 pt inset that is
   `x − 4`, `w + 8`, and it matches the blue overline origin (which is the raw glyph origin).
4. **`TextLine.start` is a model byte, not a display byte** (`crates/rune/src/runtime/selection/field_lines.rs:10-20, 48-89`).
   Under composition, map it with `model_to_display` before slicing the display text (limit 5).
   The line rect itself does not lie: in the IME capture the stale chip was at y 808 (the previous
   visual row) while the chord's line box was y 828. The failure is entirely in the highlight.
5. **Insertion-boundary mapping is biased before the preedit.** `model_to_display` maps a model byte
   at a zero-width insertion to *before* it; use `model_to_display_end` for a glyph drawn after the
   preedit (`crates/rune-edit/src/display_map/mod.rs:241-250`). Without it the chord exactly at the
   caret is predicted 32 pt to the left (the chip is there, the glyph is not).
6. **`measure` matches the field to 0.008 pt** at 16 pt Inter (`crates/rune-text/src/measure.rs:460`)
   including word-start prefixes that end in a space. No extra padding/kerning correction was needed.
7. **`ascii_metrics` is only a predictor for a fixed-pitch face.** It returns
   `(advances, widest, fixed_pitch)` (`crates/rune-text/src/measure.rs:34`); gate on `fixed_pitch`.
   On the mono field it is exact (349/349, 0.000). On the proportional field it is unavailable, so
   verdict C means making the *lyrics* monospace — a product change, not a lane tweak.
8. **`line_widget` is an ordinary in-flow child** (full width, fixed height:
   `crates/rune/src/el/pills.rs:345-380`), remapped like other decorations
   (`crates/rune/src/el/text/pills.rs:420-433`). It hit-tests normally and does not intercept drags
   in the lyric rows around it.
9. **Reading many keyed highlights re-runs the view as they move.** Reading all 349 each frame in the
   IME script run cost ~77 ms p95. For U11, read only the chords inside the viewport
   (`window_layout` bounds), or use the batched `Tx::read_highlights_after_layout`
   (`crates/rune/src/el/tx/rects.rs:101-190`).
10. **Highlights are first-class script/element targets**: `Runtime::find` falls back to
    `find_highlight` (`crates/rune/src/runtime/elements/queries.rs:88-92`), so `--script` can tap
    `chord-N` directly. `Cx::layout` also resolves a highlight across a keyed subtree.

## Recommended lane metrics (verdict B)

Swift `ChordLaneStyle` constants (lane offset 17, chip h 16, r 3, inset 4, hit pad 3, collision pad 2)
fit, with one caveat:

- **Lane 17 / chip 16** — 0.5 pt above and below the chip; looks right in `lane.png`.
- **Chip x** — `window_layout("chord-N")[0] − 4` inside the field (or `layout`, same x, cheaper);
  chip width `measure(chord, mono 12 pt) + 8`. Do not use the rect's width as the chip width: the
  painted chip is 8 pt wider than the glyph box.
- **Hit pad 3** — a 16 pt chip cannot contain it inside 17 pt. Use a **22 pt press target**
  (16 + 2×3) centred on the chip; it reaches 2.5 pt into the rows above and below the lane. That
  still hit-tests and does not break drag selection (verified). If overlap is unacceptable, raise
  the lane to **22**; `17 + hit pad` is not a valid fit.
- **Collision pad 2** — the fixture's ~12-byte spacing never collides. Two chips on adjacent
  characters *will* overlap (each is ~char + 8 pt), so U11 still needs the last-wins/merge rule.
- **Composition** — omit the keyed `TextHighlight`s (and lane pills) while `is_composing()`;
  `overline`, `LineFill` and `line_widget` stay correct because they are remapped. `ime-hidden.png`
  is that mitigation on the same composition.

## Captures and reproduction

Captures in `docs/spike/`. `plain.tree.json` is the kept numeric dump; every other capture was
produced with the same `--tree …` flag (commands below), and its summary is the table above.

- [`plain.png`](spike/plain.png) + [`plain.tree.json`](spike/plain.tree.json)
- [`scrolled-a.png`](spike/scrolled-a.png) · [`scrolled-b.png`](spike/scrolled-b.png)
- [`wrapped.png`](spike/wrapped.png) · [`selection.png`](spike/selection.png)
- [`ime.png`](spike/ime.png) · [`ime-script.png`](spike/ime-script.png) + [`ime.script.json`](spike/ime.script.json)
- [`ime-hidden.png`](spike/ime-hidden.png) — verdict-B mitigation (chips suppressed while composing;
  overlines and the red predicted markers stay on the glyphs)
- [`lane.png`](spike/lane.png) · [`mono.png`](spike/mono.png)

```bash
cd spike/chords
cargo run -- --scene plain --snap ../../docs/spike/plain.png \
  --tree ../../docs/spike/plain.tree.json --at 0.35 --settle
cargo run -- --scene ime --snap ../../docs/spike/ime.png \
  --tree /tmp/ime.tree.json --at 0.35 --settle
cargo run -- --scene ime-hidden --snap ../../docs/spike/ime-hidden.png \
  --at 0.35 --settle
cargo run -- --scene plain --script ../../docs/spike/ime.script.json \
  --at mark:ime --snap ../../docs/spike/ime-script.png \
  --tree /tmp/ime-script.tree.json
cargo run -- --scene lane --snap ../../docs/spike/lane.png --at 0.35 --settle
cargo test                  # pill hit test + drag across the lane
cargo run -- --info         # fixture anchors (wrap_chord 65, ime_chord 1, …)
```

Notes for whoever repeats this:

- `--settle` alone renders one frame and misses the queued scene scroll; use `--at 0.35` (the
  scroll request is applied on the frame after `poll`).
- The field must sit in a scroll viewport with `items_start`; a stretched field is exactly viewport
  height and never scrolls.
- The IME scenes print `ICU4X data error: No segmentation model for complex script:
  Chinese/Japanese` once per shaping pass. It is benign here: the preedit still shapes and draws
  (only CJK word segmentation is unavailable), and it does not affect the geometry.
- No bundled mono exists in either repo, so `IBMPlexMono-Regular.ttf` was copied from the Rune
  clone (`crates/rune/assets/`, SIL OFL) into `spike/chords/assets/` and registered both in the
  process-wide text system and `AppSpec::fonts`. The body is Rune's built-in Inter, which is the
  app's default sans. Font substitution shifts metrics, which is why both are pinned.

## Decision on the chord press target

The lane offset (17 pt) and chip height (16 pt) fit, but the shipped 3 pt hit pad needs a 22 pt press
target, which overlaps the neighbouring row by ~2.5 pt.

**Decision: keep the shipped geometry.** Preserve 17 / 16 / 3 and accept the overlap, because the
shipped app already resolved ambiguity this way: hit testing picks the nearest free character by chip
centre X inside the line fragment's used rect expanded by 6 pt horizontally and 34 pt vertically, so
the vertical overlap is bounded by the lane itself and a press between two chips resolves to the
nearer column. Changing the lane to 22 pt would alter the sheet's vertical rhythm for no product gain
and diverge from the reference build. U11 implements nearest-X selection exactly as `ChordTextView+
Geometry.swift` did.

The mono fallback in this document is **not** needed: verdict B keeps keyed highlights, so the sheet
keeps its proportional body font. The mono scene exists only to bound the risk if highlights had
failed.
