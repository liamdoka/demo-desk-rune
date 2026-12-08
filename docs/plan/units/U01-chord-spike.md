# U01 — Chord-geometry spike (gating)

**Size** S · **Depends** U00 · **Owns** `spike/chords/**`, `docs/spike-chord-geometry.md`

**No other unit may start `U11` until this reports a verdict.** This is the only unknown that can double the port.

## Question

On a real `text_input` (proportional, wrapped, scrolled), are `TextHighlight` rects — resolved through
`Cx::layout("chord-N")` — accurate enough to place a chord pill at its character, under: (a) plain text, (b) after
scrolling, (c) on a soft-wrapped line, (d) during IME composition, (e) with a selection?

## Method

Throwaway crate in `spike/chords/` (not part of the app build):

1. Fixture: 200 lines of lyrics, one chord every ~12 characters, one section rule every 8 lines.
2. For each chord: a keyed `TextHighlight` (`.key("chord-N")`) + `El::overline` over the same range.
3. A debug overlay drawing a 1 px marker at `cx.layout("chord-N")[0]` and a second marker at the x predicted from
   `Tx::text_line(byte)` + `rune::text::measure_lines`. Divergence is visible in one screenshot.
4. Captures: `--snap` at three scroll offsets; a `--script` that types, selects, and enters a preedit; a
   `--tree` dump recording the rects numerically.
5. Also verify: a pill inside an `El::line_widget` gap is hit-testable and does not break drag-selection across
   the lane boundary.

## Verdicts

| Verdict | Finding | Consequence for U11 |
|---|---|---|
| **A** | Within 1 pt everywhere | Build ADR-4 as designed |
| **B** | Accurate except while composing | Hide pills during `is_composing()`; no design change |
| **C** | Wrong under wrap/scroll | Monospace-constrained lane measured from `ascii_metrics`/`measure_lines` |
| **D** | Unusable | Inline `Mark::Pill` chips; drop the lane; **escalate to the human** |

## Deliverable

`docs/spike-chord-geometry.md`: the five captures (or links), the numeric rect comparison, the verdict, and the
exact API limitations found (with `path:line` in the Rune clone). Report the verdict in the wave checkpoint.

## Notes

- Use a bundled mono and the real body font; font substitution changes metrics.
- If verdict is B or better, also record the recommended lane height and chip padding from the Swift constants
  (`ChordLaneStyle.swift`: lane offset 17, chip h 16, radius 3, inset 4, hit pad 3, collision pad 2).
- Do not keep the spike crate in the app build.
