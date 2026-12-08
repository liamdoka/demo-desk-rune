# U02 — Domain

**Size** M · **Depends** U00 · **Owns** `src/domain/**`, `src/domain/fixtures.rs`

Pure Rust. No `std::fs`, no `SystemTime::now`, no `rune` UI types, no `uuid` v4 generation except through an
injected id source. Time is passed in. Everything here is directly testable and is the correctness core of the port.

## Types

`Song`, `Section`, `Line`, `Chord{at: u32 /* UTF-8 bytes */, name}`, `Take`, `SectionKind` — exactly ADR-2, plus
`#[serde(deny_unknown_fields)]` off (forward compatibility) and `schema: u32`.

## Rules to port, each with a test named after it

| Function | Rule | Swift origin |
|---|---|---|
| `Song::ensure_one_section` | A document always has ≥ 1 section; empty → `Verse 1` | `SongDocument.swift:40-47` |
| `next_section_title(kind)` | `count(sections of kind) + 1` — count-based, not max | `:61-64` |
| `next_take_number()` | `max(number) + 1`; gaps never reused | `M9Models.swift:64-66` |
| `take_display_name(take)` | `"{section_snapshot} (take {number})"` | `:131-134` |
| `main_take()` | `main_take` if it matches a row, else earliest `created_at` | `:57-62` |
| `effective_duration(take)` | `max(0, playback_end - trim_start)`, `playback_end = trim_end>0 ? trim_end : duration` | `:114-129` |
| `clamp_trim(start,end,duration)` | clamp both; `end<=0 → duration`; enforce ≥ 0.1 s by backing `start` off first | `TrimRules.swift:5-24` |
| `plain_text(&Song, include_notes)` | `[Title]` + lyrics per section, blank line between, `Notes` once at end | `SongDocument.swift:74-90` |
| `normalize_chords(&mut Line)` | trim names, drop empties, clamp to line length, sort, last-at-offset wins | `:136-150` |
| `rebase_chords(prev, next, chords)` | prefix/suffix diff; before unchanged, inside dropped, after shifted | new (ADR-3) |
| `rename_section` | rewrites every take's `section_snapshot` | `M9Store.swift:123-125` |
| `delete_section` | refuses last; nulls matching take anchors, keeps snapshots | `:129-140` |
| `format_duration(secs)` | round to seconds, `m:ss` / `mm:ss` | `TakeDisplay.swift` |
| `relative_date(now, then)` | "Created 3 days ago" wording, copied verbatim | sidebar meta |

## Rebase specifics (spend the time here)

- Operates on **bytes**, but must not split a UTF-8 scalar. Compute the diff boundary on `char_indices()`.
- Deleting the character a chord sits on **removes** the chord.
- Typing at the chord's character keeps the chord at that offset (offset is relative to the start of the text).
- A paste spanning a chord drops it; a paste entirely after it shifts it.
- Idempotent: `rebase(t, t, c) == c`.
- Property tests with `proptest`: offsets stay in range, order stays sorted, no duplicates, count never grows.

## Fixtures

`fixtures.rs`: three songs used by scenes and tests — `empty_song()` (Verse 1, no text), `small_song()` (4
sections, chords, 2 takes), `long_song()` (2 000 lines, used by the paste benchmark). Timestamps fixed, ids fixed.

## Acceptance

- Every rule above has a test whose name states the behaviour.
- Golden JSON fixture round-trips (`serde_json` → `Song` → JSON → identical).
- A UTF-16→UTF-8 conversion helper with tests over emoji, combining marks and surrogate pairs (used by U03).
- No dependency on `rune` (compile check: `cargo tree -p demo-desk` shows domain does not pull UI, trivially true in
  one crate — enforce by module review instead: no `use crate::ui` anywhere in `src/domain`).
- `cargo test domain` green.

## References

Finding `07-swift-app-inventory.md` §2 for rules and the constants table; `02-text-and-chord-editor.md` §"rebase".
