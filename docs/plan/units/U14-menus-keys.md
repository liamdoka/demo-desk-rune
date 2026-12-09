# U14 — Menus, keymap, commands

**Size** M · **Depends** U08–U13 interfaces · **Owns** `src/menus.rs`, `src/keys.rs`

Ties every surface to the shipped shortcut map. No feature logic here — every item calls an `actions::*` function.

## Menus (exact titles and shortcuts)

| Menu item | Shortcut | Action |
|---|---|---|
| App › Settings… | ⌘, | `actions::open_settings` (the Settings screen, U08) |
| File › New Song | ⌘N | `actions::new_song` |
| File › Save | ⌘S | `actions::save_now` |
| File › Export Lyrics… | ⌘E | `actions::export_lyrics` |
| Edit › Undo / Redo | ⌘Z / ⇧⌘Z | routed: chord log or field (`U11`/`U10`) |
| View › Focus Mode | ⇧⌘F | `actions::toggle_focus_mode` |
| View › Search Songs | ⌘F | `actions::find_in_library` → `tx.focus("song-search", true)` |
| Song › Song Details… | ⌘I | `actions::song_details` |
| Song › Add Chord… | ⌘K | `actions::add_chord` |
| Song › Record | ⌘R | `actions::toggle_record` |

- A row whose `menu` is `None` is an **application-menu** item: Rune places it right after About,
  where macOS puts Settings…, never in File.
- ⌘Z/⇧⌘Z come from Rune's standard Edit menu; verify they reach the focused field first, then the app.
- Any item that must defer to a focused text field opts into `.keys_first()`.
- Menu closures receive `&mut AppState`; still call one action fn so buttons and menus cannot drift.

## Bare keys — `App::on_key_capture`

Every binding starts with:

```rust
if tx.text_focused() { return false; }   // typing always wins
```

| Key | Action | Extra guard |
|---|---|---|
| Space | play/pause the console strip | **works in Focus Mode** (deliberate fix #4) |
| Esc | stop playback; close popover; deselect chip | first matching |
| ↑ / ↓ | move selection in the focused list | only when a list has focus |
| Return | rename selected song/section (Finder-style) | only when no field focused |
| Delete | delete selected take/section per rule | never while typing |

Never bind Space, Delete or Return as menu key equivalents.

## Focus behaviour

- ⌘R records even in Focus Mode: the workspace owns the recorder, not the console view.
- Focus Mode is refused while recording.
- Esc closes the topmost overlay before it stops playback.
- ⌘F from anywhere focuses the search field and selects its text.

## Acceptance

- `space_plays_and_is_inert_while_typing` (headless: focus lyrics, send Space, text gains a space, playback state
  unchanged).
- `cmd_r_records_in_focus_mode`.
- `esc_closes_popover_before_stopping_playback`.
- `cmd_f_focuses_search_from_the_sheet`.
- `undo_routes_to_chord_then_text` (both orders).
- Scripted end-to-end: the integration script in `05-verification-and-release.md` passes with menus only (no direct
  key injection) for ⌘-combos.
- A11y: every menu item has a title, no item is an unlabelled icon.

## Notes

- Menu dispatch runs on the UI thread with `&mut AppState`; there is no environment to read, so the Swift
  "notifications only" workaround is not needed — but keep one action fn per behaviour.
- Do not add shortcuts not in the table; the retired map is retired.
