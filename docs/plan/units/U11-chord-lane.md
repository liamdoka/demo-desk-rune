# U11 — Chord lane & chord editing

**Size** XL · **Depends** U01 (verdict A/B) + U10 · **Owns** `src/ui/chords/**`

The hardest unit and the one that carries the product's feel. Do not start without U01's verdict.

## Rendering

| Piece | Mechanism |
|---|---|
| Chord chip above a lyric character | keyed `TextHighlight` over the char (bg, ring, radius 3, pad) + a pill `El` in the lane, positioned at `Cx::layout("chord-{row}-{i}")[0]` |
| Lane strip | `El::line_widget(anchor_byte, LANE_H, row_of_pills)` anchored at the **last byte of the previous line**; line 0 uses field top padding |
| Section rule | One full-width 1 px rule at the section's start offset, colour from `theme::section_color` at 55% (the shipped 28 pt stub read as a stray mark) |
| Rail through chips | 1 px `Shape` at chip centre when the line is hovered or a chip is selected; opacity 0 at rest, 0.45 active |
| Hover insertion marker | 8 pt circle, 1.5 stroke, section colour |
| Drag ghost | absolute chip following the pointer; invalid target gets a 1 px red outline |
| Take flag (right margin) | absolute `El` built from `Tx::text_line(byte)`; 164×38, trailing 174, hidden when the sheet is < 600 wide; main take wins, else earliest in that section; badge `MAIN`, name 10.5, duration 8.5 mono |

Metrics come from `theme::metrics` (`CHIP_H`, `LANE_OFFSET`, `RULE_OFFSET`, `TAKE_FLAG*`), not literals.

## Interaction

```
chord-{row}-{i}.on_press   -> select chip
              .on_double_press -> open inline editor
              .on_drag   -> drag ghost; on drop snap to nearest free column
selected chip keys:
  ← / →      nudge one character within the line if the target is free
  Return     inline edit
  Delete     clear (also Backspace)
  printable  inline edit pre-filled with that character
  Esc        deselect
context menu -> "Edit Chord…", "Clear Chord"
```

**Free-slot rule** (port verbatim): a slot is free when the chip fits inside the line and its bounds expanded by
2 pt do not intersect another chip; the candidate is the nearest free character by chip centre X; the pointer must be
within the line fragment's used rect expanded by 6 pt horizontally and 34 pt vertically.

**Inline editor**: absolute `text_input` over the chip, mono 11 semibold, width `max(chip+16, 78)`, height 22, 3 pt
up. Live validation (invalid name → red text); Return commits, Esc cancels; a collision beeps and keeps focus; an
empty commit clears an existing chord.

**Add Chord (⌘K)**: `Popover` at `cx.caret("lyrics")` or the selected chip; text field 110 wide, Set / Clear; below it
"CHIPS IN THIS SONG" listing unique names (case-insensitive, insertion order), click to apply. Set snaps to the
nearest free slot near the caret.

## State

```rust
pub struct ChordUi {
    pub selected: Option<(usize /*line*/, usize /*index*/)>,
    pub drag: Option<DragState>,
    pub editing: Option<EditState>,       // draft name + rect
    pub popover: Option<PopoverState>,
    pub undo: Vec<ChordDelta>,            // app-level; TextEdit's history cannot see these
    pub last_op: OpKind,                  // Text | Chord, for ⌘Z ordering
}
```

**Undo**: chord mutations are app state, not text attributes, so they are outside `TextEdit`'s history. Keep a small
`ChordDelta` log (`Set`, `Clear`, `Move`), and route ⌘Z to it when `last_op == Chord` (or a chip is selected),
otherwise to the field. Document the ordering rule; test both directions.

## Acceptance

- Scenes `chords`, `chords-drag`, `chords-inline`, `chords-popover`, `chords-take-flags`.
- `chip_x_matches_the_character` (the U01 harness, now in-tree, tolerance 1 pt).
- `set_chord_snaps_to_nearest_free_slot`; `clear_chord_finds_the_chord_under_the_caret`.
- `deleting_the_character_deletes_the_chord` (via U02 rebase, wired here).
- `nudge_stops_at_line_end_and_at_an_occupied_slot`.
- `drag_to_occupied_column_is_rejected` (red ghost, no mutation).
- `inline_collision_keeps_the_editor_open`.
- `take_flag_hidden_below_600`.
- `undo_after_chord_move_restores_the_previous_column`.
- Drag-selection across a lane boundary still works (the U01 secondary check, kept as a regression test).

## Notes

- **Measure in the lyric style, not `type_::BODY`.** `chip_x`/`column_at` take a `TextStyle` and callers
  pass `lane::lyric_style(s)` (`theme::body_style(s.text_scale, s.mono_lyrics)`). With a hard-coded
  proportional 15 pt measure, the hover marker and the click target stopped about three-quarters of the way
  along a mono line. A standalone `Runtime` builds an isolated text system (`system_fonts: false`), so
  `Family::Mono` falls back to sans there: chord tests run with `mono_lyrics = false` and cover the mono
  arithmetic through `lyric_geometry_follows_the_mono_setting_and_the_text_size`.
- If U01 returned **C**, replace chip x with `measure_lines`/`ascii_metrics` column arithmetic and constrain the lane
  to a monospace column space. Keep the interaction and state identical.
- If U01 returned **D**, do not improvise: stop and escalate. Inline `Mark::Pill` chips are the documented fallback
  and need a product decision.
- Reference: `02-text-and-chord-editor.md`; `07-swift-app-inventory.md` §5–6 and the `ChordLaneStyle` constants.
