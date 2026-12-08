# U10 — Sheet & autosave

**Size** L · **Depends** U02, U03, U07, U08 · **Owns** `src/ui/sheet.rs`, `src/ui/save.rs`

The continuous lyric sheet: one text editor, section rules, chord anchors maintained on every edit, and the save
machine. Chord *rendering* and editing is U11; this unit owns the text and the document lifecycle.

## Sheet

- One `TextEdit` for the whole song. Sections are separated by paragraph spacing (16 normal, 28 before a section)
  plus a thin rule drawn by U11's `LineFill` from section start offsets.
- Body text 15, line height 22, **`lineSpacing`-equivalent must stay 0** (a taller fragment inflates the caret);
  spacing comes from paragraph gaps. Text inset 36 h / 44 v.
- A section's first line materializes as `"\u{200B}"` when empty so it can carry a section anchor, exactly as the
  Swift codec did.
- Caret after a new song's first section anchor.
- Plain paste only; no marks. Unlimited length (no cap).
- Per-field undo from `TextEdit`; the app does not reimplement it.
- Blank lines are **preserved** (decision D2; deliberate deviation — today they are dropped on save).

## Document lifecycle

```rust
pub struct SheetDoc { pub song: Option<Song>, pub edit: TextEdit, pub revision: u64, pub anchors: Vec<SectionAnchor> }
pub fn load(s: &mut AppState, id: SongId);          // worker load → update_if
pub fn on_edit(s: &mut AppState, tx: &mut Tx);      // rebase chords, mark dirty, arm debounce
pub fn flush(s: &mut AppState, tx: &mut Tx);        // force a write now
```

## Save machine

```rust
pub enum Save { Idle, Dirty { since: f64, attempt: u64 }, Writing { attempt: u64 } }
```

- `on_input_change` → `domain::rebase_chords(prev, next, ..)` per line → `Save::Dirty` → `Latest<SaveRequest>`
  (1 s, latest-wins) → `AppSpec::poll` `take()` → `task::spawn(store.save)` → `AppHandle::update_if(attempt)`.
- Latest-wins drops stale writes naturally; an `Attempt` prevents an old write from clearing a newer dirty flag.
- Flush on: field blur, section add/rename/delete (before the mutation), song switch, ⌘S, `on_close_request`,
  `on_quit_cleanup`, and `on_power(WillSleep)`.
- Structural changes (section add/delete, song switch) reload the document; preserve in-field undo across a
  *section title* rename (do not rebuild the editor) — this is a fix for the Swift `revision`-rebuild behaviour.

## Acceptance

- Scenes `sheet`, `sheet-empty`, `sheet-long` (2 000 lines).
- `edits_rebase_chords_exactly` (delegates to U02 golden tests but verifies wiring on one line).
- `autosave_fires_once_after_one_second_of_quiet` (virtual clock).
- `flush_on_blur_and_on_quit`.
- `switching_song_flushes_the_previous_one`.
- `typing_a_megabyte_stays_under_budget` — inject 1 MB, assert frame time and that the view still renders (record
  the number in the doc; no hard gate until measured).
- `caret_height_is_line_height` — tree rect of the caret ≤ 24 pt.

## Notes

- Never parse the document inside the handler; rebase only the edited line.
- Do not mount editors for unselected songs.
- `El::nowrap()` would disable incremental layout — the sheet wraps, so never use it here.
- Reference: `02-text-and-chord-editor.md`; `07-swift-app-inventory.md` §5–6.
