# U09 — Library & section outline

**Size** M · **Depends** U02, U03, U07, U08 · **Owns** `src/ui/library.rs`

The left column: songs above, the selected song's sections below. This is the app's navigation and its most-used
surface.

## Structure

```
Search field (26 pt, r6)                    "Search songs"
"SONGS" header (9 pt tracked) + count + [+]
song rows (44 pt, r7)  name 12.5, meta 9.5, section count
separator
"SECTIONS" header
section rows (40 pt) 3×14 colour tick, title 12, selected card + leading colour bar
"+ Add section" (30 pt, dashed)
"Archived N" footer (display only)
```

## Behaviours

1. **Newest first**, archived hidden, name-only case-insensitive search. Filter in the view from the scanned
   summaries; no disk access in `view` or `poll`.
2. **Create** → "Untitled Song", one `Verse 1`, bpm 88, 4/4, focused name (inline rename, Finder-style).
3. **Rename** inline via `SidebarRow::renaming(&TextEdit, ..)`: Return commits, Esc cancels, blank reverts.
4. **Archive**: confirmation dialog; sets `archived_at`; removes from the list; footer count updates.
5. **Section select** drives `Selection::Section`; changing song selects its first section and reloads the sheet
   (calls `sheet::load`, owned by U10).
6. **Add section** opens U13's section editor; the new section is selected and the caret lands in it.
7. **Keyboard**: ↑/↓ move selection (`focus_follows`, `focus_selected`), Return renames, ⌘F focuses search, Esc in
   search returns focus to the list. All guarded through U14's keymap, but the row handlers live here.
8. **A11y**: rows are `role("option")` in a `listbox`; labels carry name + section count / type + title.

## Acceptance

- Scenes `library`, `library-archived`, `empty`.
- `create_song_seeds_verse_one_and_selects_it`.
- `search_is_case_insensitive_and_name_only`.
- `archive_removes_from_list_and_updates_footer`.
- `rename_commits_on_return_and_reverts_on_blank`.
- Scripted: `{"menu":"File > New Song"}` → a row appears with `song-{id}` key and is selected.
- Tree assertion: 6 rows, selected row has `selected: true` and the accent card.

## Notes

- Use `Sidebar`/`SidebarRow` rather than hand-building rows; it already gives focus, type-ahead and correct ARIA.
- Do not implement drag reorder — it is retired.
- Reference: `04-ui-kit-interaction.md` §sidebar, `07-swift-app-inventory.md` §5 sidebar metrics.
