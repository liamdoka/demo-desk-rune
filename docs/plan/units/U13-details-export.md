# U13 — Details, notes, export

**Size** S/M · **Depends** U02, U07, U08 · **Owns** `src/ui/details.rs`

The small surfaces around the sheet: song facts, the notes scratchpad, the section editor, and `Export Lyrics…`.

## Song Details popover (360 wide, pad 20)

- Name field; KEY / TEMPO / CAPO / TIME in a 150 px grid.
- Keys: `C C# D Eb E F F# G Ab A Bb B`. Meters: `4/4 3/4 6/8 12/8 2/4`. BPM 40–240. Capo 0–12.
- Notes editor 96 high, plain, 11 pt, transparent, no corrections or spellcheck.
- Done = default action; closing with a blank name writes "Untitled Song".
- Saving is immediate on change (facts), except notes which use the sheet's save machine.

## Section editor (440 wide, pad 20)

- Title pre-filled with `domain::next_section_title(kind)` and **auto-updates as the type changes until the user
  edits the title**.
- Type grid (min cell 132, 28 pt buttons, selected tinted + 1.5 px border).
- Add / Save disabled for a blank title; Delete only when editing and only when > 1 section.
- On save: rewrite take `section_snapshot`s (U02), keep the editor's undo intact, select the section.

## Export Lyrics…

- `Tx::save_file(FileDialogOptions{ title, file_name: "<Song>.txt", filters: [("Text", ["txt"])] })`.
- Content: `domain::plain_text(&song, include_notes = true)` (the shipped app always includes notes).
- Write on a worker; cancelled = no-op; error → inline `Callout`.
- Requires the `native-file-dialog` feature (already enabled in U00).

## Acceptance

- Scenes `details`, `section-editor`, `export`.
- `bpm_clamps_to_40_240`, `capo_clamps_to_0_12`, `blank_name_becomes_untitled_song`.
- `section_editor_autonames_until_title_is_edited` (the Swift behaviour).
- `deleting_a_section_rewrites_take_snapshots` (delegates to U02, verifies wiring).
- Scripted export: `{"type":"file-dialog","path":"/tmp/lyrics.txt"}` → file exists, starts with `[Verse 1]`, ends
  with `Notes`.
- Tree: details popover has labelled fields and a labelled notes box.

## Notes

- Do not add a second palette for section colours; read `theme::section_color`.
- Notes are song-level only (section notes were rejected in M9).
