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
- `Toolbar` in the title band, grouped by what the control does:
  - **centre**: the song title as a button (13 semibold, middle truncation, 140–360 band on the
    button) with a chevron — clicking it opens Song Details, as a document window's title popup
    does;
  - **trailing**: Focus Mode (icon, ⇧⌘F), Add Chord (the one primary action, `#` icon), More (the
    overflow menu: Export Lyrics… ⌘E, Song Details… ⌘I, Settings… ⌘,).
  - Export is a File command, not an editing verb, so it does not sit beside Add Chord.
- Hairlines between panes, 1 physical px (`1.0 / scale`).

## Settings screen

`⌘,` (application menu) switches `AppState::screen` to `Screen::Settings`; `shell::view` builds
`settings::screen` instead of the workspace. It is a screen, not a dialog: the sheet's text, the
console's selection and the pane widths are untouched and return with Done or Escape. Commands that
act on the workspace (New Song, Export, Record, Add Chord, Song Details, Search) leave the screen
first, so their popovers have anchors and the console is visible.

The layout follows OpenCode Desktop's settings screen (packages/app/src/settings):

- **Rail** (224): the preference pages under one small tracked "Preferences" heading, each a 28 pt
  row of a 14 pt icon and its label; About sits on the rail's baseline below a flexible spacer, with
  no heading of its own (it would only repeat the row). The selected row takes the kit's pressed
  fill.
- **Page header**: title (20 semibold) and a one-line description, sticky at the top of the
  scrolling content column (720 max width, 40 pt page inset).
- **Sections**: a 13/600 heading over one card (`layer_01`, 8 pt radius, 0.5 pt ring, 20 pt inline
  padding). Rows are copy on the left (13/500 title, 12 muted description) and the control on the
  right, separated by 0.5 pt bottom borders that snap to one device pixel. A control is a `Switch`
  or a `SegmentedControl` sized per segment (`segment_size`, never `w_full`: the kit places a
  fixed-width indicator from the labels' natural widths).
- **Pages**: Appearance (colour scheme), Lyrics (monospace, text size, live preview), Recording
  (channels, click), Shortcuts (the shipped map as rows of action + keycaps, grouped Song/View),
  About (a centred mark, name, version and provenance, with no page header).

Appearance resolves through `ui::dark(s, cx)` (System / Light / Dark), which every view uses in
place of `cx.system_dark()`; `settings::set_appearance` also applies `AppHandle::set_color_scheme`
so the native chrome follows.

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
