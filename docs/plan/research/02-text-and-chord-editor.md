# Text editing and the chord lane (findings)

Source: unit U2. Highest-risk area of the port. Citations inside the Rune clone (`rune-edit`, `rune-text`,
`crates/rune/src/el/*`) and the app (`UI/Document/*.swift`).

## Bottom line

1. **The app is not three plain-text fields.** M9 made it **one continuous document**: section headers are
   paragraphs and chords are annotations on a lyric character (`SongLine { lyrics, chords: [ChordMark{offset:
   UTF-16, name}] }`). **This decision gates everything below.**
2. **The editing model is strong and reusable.** `rune::TextEdit` owns text, anchor/focus selection,
   multi-caret, IME composition, marks, per-line blocks, soft breaks, display transforms, and a **built-in
   undo history** (128 steps / 1 MB, coalesced typing runs). Public from `rune` (`lib.rs:165`).
3. **Do not use `rune_kit::TextArea` for chords** — no `nowrap`, no highlights, no per-line layouts; it wraps.
   Use `rune::text_input(&edit, style)` directly. `TextArea`/`TextInput` are fine for lyrics/notes chrome.
4. **Never `El::nowrap()` on the chords field.** It sets `spec.wrap=false`, which silently disables
   per-paragraph incremental layout and costs a full-document reshape per keystroke. Use
   `.line_layouts(vec![LineLayout{nowrap:true,..}; n])` inside `.scroll_xy()`: columns stay stable, each line
   overflows sideways, and paragraph layout stays incremental.
5. **Rune has no app-defined text attributes.** `Mark` is a closed 7-kind enum; `Span`/`TextHighlight`/
   `LineFill`/`overline` are recomputed from app state each frame. So chord anchors must be **rebased by the
   app on every edit** (line/offset diff). Biggest new work item vs. TextKit attributes (~80 lines + tests).
6. **No inline editable chips inside a field**: `El::inline` is a documented no-op on `text_input`;
   `span_line_height_mode`/`span_style` are ignored on fields. Chips must be **paint-only `TextHighlight`**
   (bg/ring/pad/radius/vpad) — it never reshapes text.
7. **A keyed `TextHighlight` is a first-class layout target**: `Cx::layout("chord-42")`, `window_layout`,
   `Tx::scroll_into_view`, `Tx::scroll_center` all resolve it via `layout_of`'s highlight fallback. This is the
   keystone: pills, spikes, popovers and drag ghosts anchor to a chord with **zero custom painting**.
8. **The lane is an API**: `El::line_widget(at, height, child)` reserves a full-width gap below the visual line
   containing `at`, reflows/scrolls with the text, hit-tests children, and Up/Down skip it. Anchor at the last
   byte of line *n−1* to open a lane above line *n* (line 0 needs a special case).
9. **Autosave**: `on_input_change` (runs with `&mut S` before the view rebuilds) marks dirty;
   `AppSpec::poll` + `Tx::wake_after_key(WakeKey, 1s)` (documented as the debounce tool) flushes. Never parse
   or write in the handler.
10. **⌘Z routes correctly for free**: Rune's standard Edit menu sends ⌘Z into the runtime, the focused field's
    `TextEdit::undo` wins, and `App::on_key` receives it when nothing is focused. `has_history()` allows an
    explicit contextual fallback.
11. **Perf**: per-paragraph incremental shaping keeps a keystroke in a 2,000-line draft at ~280 µs; a
    2,000-line mixed-direction frame is 10–12 ms. Long pastes defer ASCII paragraphs (`LAZY_MIN=64`,
    `RUN_LINES=512`). Layout-affecting spans force eager shaping — **colour-only spans, `TextHighlight`,
    `LineFill` and `overline` do not**.
12. **Effort**: chords-as-own-text field + chips + popover = **S–M** (2–3 d). Unified document with a chord
    lane, drag, inline edit, take flags and section rules = **L–XL** (2–4 wk). The doubling unknown is G1.

## API inventory

| Capability | API | Citation |
|---|---|---|
| Document value | `TextEdit { text, anchor, focus, focused, … }` | `rune-edit/src/lib.rs:128-186` |
| Construct | `new`, `from_parts`, `from_html` | `lib.rs:325,376,469` |
| Selection | `range()`, `set_selection`, `set_caret`, `selected()` | `lib.rs:721-754,504` |
| Multi-caret | `secondary: Vec<SecondaryCaret>` | `lib.rs:105,134` |
| Lines | `line_of_byte`, `line_range`, `paragraphs()`, `blocks()`, `soft_breaks()` | `lib.rs:765-788` |
| Keys/IME/paste | `key(&KeyEvent, Option<&Layout>) -> EditOutcome`, `preedit`, `is_composing` | `input.rs:97-104,549` |
| Undo | `undo`, `redo`, `undo_group`, `break_history_group`, `has_history` | `history.rs:522,495,345` |
| Marks (closed) | `Mark::{Bold,Italic,Underline,Strike,Code,Link,Color,Pill}` | `model.rs:13-32` |
| Display transforms | `conceal`, `replace_range`, `display()` | `spans.rs:47,80` |
| Nowrap per line | `LineLayout { nowrap: true }` via `El::line_layouts` | `text/wrap.rs:35`; `indent.rs:68-107` |
| Element `nowrap` (avoid) | `El::nowrap()` disables by-paragraph layout | `el/text_spec.rs:503` |
| Paint chips | `TextHighlight::new(range,bg).ring().pad().radius().vpad().key(..)` | `span.rs:619-694` |
| Line band / bar | `LineFill::new(a,b).bg().left_bar().radius().outset()` | `text_spec/decorations.rs:74-160` |
| Rules above text | `El::overline(a,b,Option<Color>)` | `spans.rs:245-376` |
| Reserved lane | `El::line_widget(at, height, child)` | `el/pills.rs:345` |
| Inline child (static text only) | `El::inline(at, InlineBox, child)` | `el/pills.rs:236` |
| Keyed highlight rect | `layout_of` → `highlight_target_with` | `layout_read.rs:546-563` |
| Point→byte | `Tx::text_offset_at(key,x,y,f)`, `InputPress::glyph_offset()` | `el/tx/pick.rs:215` |
| Visual line rect | `Tx::text_line(key,byte) -> TextLine{rect,start,prev,next}` | `elements/queries.rs:141-164` |
| Caret rect | `Cx::caret(key)` (focused only) | `cx.rs:789` |
| Selection rects | `Cx::field_selection_rects(key)` | `selection/rects.rs:96-121` |
| Mono metrics | `ascii_metrics(style) -> Option<([f32;95], f32, bool)>` | `measure.rs:34` |
| Fonts | `Family::{Sans,Mono,Named,SystemMono}`, `installed_families()` | `tok.rs:26-110` |
| Field callbacks | `on_input_change`, `on_input_selection`, `on_input_press`, `on_input_paste`, `on_input_copy`, `on_submit`, `on_blur`, `field_menu`, `spellcheck` | `el/input.rs:580-680` |

## How it works

- **A field is a value the app owns.** `text_input()` clones the `TextEdit` and projects it to `display()` text
  + an input spec; handlers mutate the app's `TextEdit` via `on_edit`. Nothing is "rebuilt from a string".
  Each build copies the text twice (clone + display), so memoize per block and mount only the selected block.
- **Scale comes from paragraph keys**: one Parley layout per `\n` paragraph, unchanged paragraphs reused.
  `nowrap`/`truncate`/`max_lines`/`live` disable that; layout-affecting spans force eager shaping.
- **Undo lives in the value** (`Arc<History>`), so cloning for a view shares it and undo survives remounts.
  Groups end on non-typing keys, pointer selection and focus change; `undo_group` makes compound edits one step.
- **Clipboard/IME/spellcheck/context menu are built in.** `field_menu(build, on_pick)` exposes
  `FieldMenuContext::{point, hit_offset, caret, selection}` — `hit_offset` is how "Add Chord here" gets its
  column. Plain paste has no cap; HTML/RTF cap at 4 MB.
- **Reusable macros**: floating bar over selection (`cx.field_selection_rects` + `absolute`); line decorations
  from text (`markdown_line_fills` → `El::line_fills`); a gutter beside an editor is `row(gutter, nowrap field)`
  inside `scroll_x` (`rune-kit/src/code_editor/view.rs:283-338`).

## Mapping to the app

| Requirement | Verdict | Path |
|---|---|---|
| Lyrics/notes plain fields, placeholder, label | **Direct** | `text_input` / `TextArea::plain()` |
| Chords mono, spaces preserved, no soft wrap | **Direct** | `text_input(style.mono())` + per-line `nowrap` in `scroll_xy` |
| Chord chips anchored to columns | **S–M** | `TextHighlight` + `overline`, keyed |
| Chord lane above the line | **L** | keyed highlights + `line_widget` + absolute pills |
| Add-Chord popover / palette | **S** | `absolute` at `cx.caret` or `cx.layout("chord-N")`; insert via `undo_group` |
| Inline chord rename | **S–M** | absolute field over `cx.layout(chip_key)` |
| Chord drag between columns | **M** | `on_input_press` + `text_offset_at` + `undo_group` |
| Per-field undo | **Direct** | built in |
| Global ⌘Z for model ops | **Direct** | standard menu routing + `has_history()` fallback |
| Autosave debounce / flush | **Direct** | `on_input_change` + `wake_after_key` + `poll` |
| Huge pastes | **Direct** | no cap, lazy ASCII paragraphs, memo per block |
| Take flags at a start character | **M** | keyed highlight + `line_fills`/`overline` + badge `line_widget` |
| Chords surviving lyric edits | **Build it** | app-side rebase (no attributes) |
| UTF-16 → UTF-8 offsets | **S** | one conversion point + property tests |

## The two models (decision required)

**Model A — three fields per section; chords are their own monospace text.**
Columns are inherent in the text: no attribute rebasing, no byte→point API, no lane geometry, no display-transform
risk. Chips are `TextHighlight` over the chord tokens, with `overline` for the spike. Cost: chords are not
attached to lyric words; they survive lyric edits only by column. Effort S–M.

**Model B — the shipped M9 document: one field, chords as `ChordMark{byte_offset}` per line, lane above.**
Parity with the product's identity. Requires rebasing on every edit, keyed-highlight geometry, `line_widget`
lanes, and drag/inline editing. Effort L–XL, plus G1.

**Recommendation:** Model B for parity, but only after a **spike** settles G1 (below). If G1 fails, fall back to
a monospace-by-construction lane inside Model B (chords stay attached to lyrics; x comes from
`ascii_metrics`) — not to Model A, which loses word attachment.

### Rebase algorithm (Model B, the only genuinely new pure algorithm)

```
fn rebase(prev: &str, next: &str, marks: &[(usize, String)]) -> Vec<(usize, String)>
// common prefix/suffix diff of the whole text;
// marks before the change stand, marks inside the changed span are dropped
// (matching Swift: deleting the character deletes its chord),
// marks after the change shift by the byte delta; clamp, sort, dedupe last-wins.
```

### Lane sketch

```rust
for (li, line) in lines.iter().enumerate().filter(|(_, l)| !l.chords.is_empty()) {
    let anchor = line_start(li).saturating_sub(1);          // byte before this line
    let mut lane = row().h(LANE_H).absolute_lane();
    for (ci, m) in line.chords.iter().enumerate() {
        let key = format!("chord-{li}-{ci}");
        let x = cx.layout(&key).map(|r| r[0]).unwrap_or(0.0); // exact, wrap-aware
        lane = lane.child(pill(&m.name).key(&key).absolute(x, 0.0));
    }
    field = field.line_widget(anchor, LANE_H, lane);
}
```

Commit paths: pill press → inline field at `cx.layout(&key)`; drag → `text_offset_at("lyrics", x, y + LANE_H)` →
snap to nearest free column → move the mark inside one `undo_group`.

## Gaps + risks

- **G1 (decides L vs XL): are keyed `TextHighlight` rects accurate on a `text_input`** under paragraph layout,
  IME preedit and `conceal`/`replace_range`? `TextHighlight` is **not** remapped through the display map the way
  strikes/overlines are. Must be proven by a headless spike (`rt.frame(0.0)`, compare `cx.layout("chord-1")`
  against `Tx::text_line` + `ascii_metrics`). Mitigation: skip highlights while `edit.is_composing()`; use
  monospace arithmetic.
- **G2: no general byte→point API.** For proportional lyrics only the line box and point→byte exist. Per-chord
  x is MISSING; keyed highlights are the only route. If G1 fails, the lane must be monospace-by-construction.
- **G3: no per-line height in a field** → the lane is `line_widget` (only where inserted) or a uniform `lh`.
- **G4: no app attributes** → rebasing is mandatory in Model B.
- **G5: `El::nowrap()` kills incremental layout** — the easiest way to reintroduce a 300 ms/frame cliff.
- **G6: two text copies per field build** (~0.2 ms at 1 MB) → memo per block, mount one block's editors.
- **G7: `TextArea` cannot express the chords field** (no nowrap/highlights/per-line layouts; `auto_grow` springs
  layout per line).
- **G8: a focused field consumes ⌘Z even with empty history**, so model undo won't fire while typing — match
  macOS, or check `has_history()` in `on_key_capture`.
- **G9: UTF-16 → UTF-8** conversion for every `ChordMark.offset`.
- **G10: `line_widget` is a gap below the visual line**; above-the-line lanes use the previous-line anchor, and
  line 0 needs field top padding.
- **G11: spellcheck flags `Amaj7`/`E/B`** → off for chords, on for lyrics/notes, one app-level setting.

## Open questions

Keep the unified document or restore the 3-field model? Is a lane above the text mandatory, or is an in-text chip
treatment acceptable (removes ~80% of the risk)? What is "huge" in bytes for lyrics? Does the product need both
spikes and chips, or one mark?
