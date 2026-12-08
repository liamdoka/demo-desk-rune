# U08 — Shell & chrome

**Size** M · **Depends** U07 · **Owns** `src/ui/shell.rs`, `src/ui/chrome.rs`, `src/ui/overlays.rs` (and deletes
`src/ui/scaffold.rs`)

The window frame everything else mounts into. Replaces the U00 scaffold with the real shell.

## Layout

```
SplitView::new(sheet_area)
  .sidebar(PaneState::new(232.0).range(220.0, 320.0), library)
  .inspector(PaneState::new(440.0).range(400.0, 460.0), console)
  .toolbar(toolbar)
  .titlebar_inset(cx.titlebar_inset())
  .flat_main(true)
```

- Window minimum **1140×640** (760×640 when Focus Mode is on). Use `WindowSpec` min size, not a runtime clamp.
- `Toolbar` in the title band: principal song title (13 semibold, 140–360, middle truncation) + Song details,
  Focus Mode, Export, Add Chord, More.
- Hairlines between panes, 1 physical px (`1.0 / scale`).

## Focus Mode

One toggle collapses **both** panes on a single spring (`PaneMotion`), sets the window min to 760, and is refused
while `console.capture` is `Recording` or `Finishing`. Persist the setting in `Prefs`.

## Overlays

`Overlays` owns a `Vec<El>` layer passed to `rune_kit::root(body, layer)`. Provides typed push/pop helpers:
`popover(key, anchor, el)`, `dialog(key, el)`, `confirm(...)`, `toast(text)`. Only one popover at a time; a dialog
blocks input. Escape and click-outside close via the component's `on_close`.

## Chrome pieces

- Empty library and empty song states (Rune has no `EmptyState` component; build a small one here:
  icon + title + hint + primary button).
- Inline error banner region (`Callout`) that any unit can fill through `AppState.error`.
- Toast region.
- The bottom player strip skeleton (52 pt, belongs to U06/U12 content, mounted here).
- Divider, card surface, section tag helpers used by the console and details.

## Acceptance

- Scene `shell-empty` renders 232/440 exactly (tree rects asserted), hairlines at 1 px on 1× and 2×.
- Focus Mode scene: both panes collapsed, window min 760; a scripted ⌘R still records while collapsed.
- Toolbar scene: title truncated in the middle at 140.
- Overlay scene: popover anchored, dialog modal, Escape closes both.
- `ui/scaffold.rs` deleted; no references remain.

## Notes

- `SplitView` region labels are fixed English; if they surface in a11y, override with our own labels (carry-over
  requirement: every control is labelled).
- `SplitPane` is ratio-based — do not use it for the fixed 232/440 columns.
- Reference: finding `04-ui-kit-interaction.md` §shell.
