# 02 — Requirements matrix

Every shipped behaviour, the Rune mechanism that carries it, the verdict, and the unit that owns it.
Verdicts: **Direct** (named API, wire it up) · **Build** (app code on top of primitives) · **Gated** (blocked
until a spike or platform unit lands) · **Deviation** (deliberately different; document it).

## Library and song identity

| Behaviour | Rune mechanism | Verdict | Unit |
|---|---|---|---|
| Library list, newest first, name-only search | `Sidebar` + `SidebarRow`; filter in the view (cheap) or `Latest` if the scan is disk-backed | Direct | U09 |
| Create song → "Untitled Song", `Verse 1`, bpm 88, 4/4 | `actions::new_song` + domain defaults | Direct | U09 |
| Rename (toolbar sheet or inline) | `SidebarRow::renaming(&TextEdit, ..)` (Return commits, Esc cancels) | Direct | U09 |
| Archive (soft delete) + confirm | `Dialog` / `MessageDialog`; `archived_at` in `song.json` | Direct | U09 |
| "Archived N" footer, display only | `Sidebar::footer` | Direct | U09 |
| Relative created date ("3 days ago") | domain formatting helper | Direct | U02 |
| Restore / 30-day purge | not shipped; do not build | Out | — |

## Section outline

| Behaviour | Rune mechanism | Verdict | Unit |
|---|---|---|---|
| Ordered outline with colour tick + selected card | `SidebarRow::new().leading(color_bar).selected(..)` | Direct | U09 |
| Add / edit section (type grid, auto title until edited) | `Dialog` + `SegmentedControl`/grid of type buttons | Build | U13 |
| Per-type naming `count(type)+1` | `domain::naming` | Direct | U02 |
| Rename rewrites every take's `section_snapshot` | domain mutation in `Song` | Direct | U02 |
| Delete refused for the last section; take anchors nulled | domain rule + confirm | Direct | U02 |
| Section colour palette, single source | `theme::section_color` | Direct | U07 |
| Drag reorder of sections / blocks | **retired** | Out | — |

## Sheet, text and chords

| Behaviour | Rune mechanism | Verdict | Unit |
|---|---|---|---|
| One continuous lyric sheet, wrapped, system body size | `TextEdit` + `text_input` | Direct | U10 |
| Thin section rule + coloured segment at section starts | `LineFill` per section range | Build | U11 |
| Chords anchored to a lyric character | `Chord{at: u32}` per line + `rebase` on every edit | Build | U02/U10 |
| Chord chips above the line | keyed `TextHighlight` + `line_widget` lane + absolute pills | **Gated** (U01) | U11 |
| Chip select / nudge ←→ / Return edit / Delete clear / Esc | lane state in `ChordUi` + `App::on_key_capture` | Build | U11 |
| Drag a chip to a new column | `El::on_drag` + `Tx::text_offset_at` + nearest-free-column rule | Build | U11 |
| Add Chord popover (⌘K) with in-song palette | `Popover` anchored at `cx.caret` / `cx.layout(chip)` | Build | U11 |
| Inline chord rename with validation + collision beep | absolute `text_input` over the chip rect | Build | U11 |
| Deleting the character deletes its chord | `rebase` drops marks inside the change | Direct | U02 |
| Take flags painted in the right margin | absolute element from `Tx::text_line`; hidden below 600 pt | Build | U11 |
| Unlimited paste | `TextEdit` has no paste cap by default | Direct | U10 |
| Plain-text paste only (no injected fonts/colours) | keep `Mark` usage off; plain paste path | Direct | U10 |
| Blank lyric lines | **Deviation**: preserved (today they are dropped on save) | Deviation | U10 |
| Per-field undo, coalesced typing runs | `TextEdit` history (128 steps / 1 MB) | Direct | U10 |
| ⌘Z routing: field first, model ops second | standard Edit menu routes into the field; `has_history()` fallback | Build | U14 |
| Huge documents | per-paragraph incremental shaping; memo per section | Direct | U10 |

## Song facts, notes, export

| Behaviour | Rune mechanism | Verdict | Unit |
|---|---|---|---|
| Song details popover (name, key, tempo, capo, time) | `Popover` + `TextInput` + `Select` + number field | Build | U13 |
| Inline validation (BPM 40–240, capo 0–12) | domain clamps on commit | Direct | U02 |
| Blank name → "Untitled Song" on close | domain rule | Direct | U02 |
| Song-level notes scratchpad | `TextArea::plain()` | Direct | U13 |
| Export Lyrics… → `.txt` via save panel | `Tx::save_file` + pure `plain_text()` | Direct | U13 |

## Capture console

| Behaviour | Rune mechanism | Verdict | Unit |
|---|---|---|---|
| Armed / Recording / Review states | `enum Capture` + `step()` + `Attempt` | Build | U12 |
| Big record key, pulsing while recording | `el().radius(h/2)` + repeating `Sequence` | Direct | U12 |
| Record to `.part`, sweep orphans at launch | `Recorder::to_file` + `store::sweep` | Build | U04/U03 |
| Mic permission + denied copy | `Recorder::{permission,request_permission,state}` → `Callout` | Direct | U04 |
| Input device + channel-mode popover | `AudioInputStream` per device + `SegmentedControl` (U05, mandatory) | Build | U04/U05 |
| Channel modes Stereo / Left / Right / Mix | `U05` native bridge: channel extraction + AAC writer | Build | U05 |
| Level meter, pre-mix, 30 ms ballistics | `Recorder::live_level() -> Live<f32>` + `live_w_frac` | Direct | U12 |
| Live waveform, 2 048-frame buckets, 12 000 cap, rising scale, red live edge | peaks accumulator + `canvas_with`/`LiveShape` | Build | U04/U12 |
| Elapsed timecode | `poll` at 4 Hz or `LiveText` | Direct | U12 |
| Metronome click, BPM 40–240, honours time signature | generated click buffer + `AudioOutput`; beats from `time_signature` | Build | U12 |
| Review: trim handles, 0.05 s snap, 0.1 s minimum | `El::on_drag` + `Cursor::ResizeEw` + `domain::trim` | Build | U12 |
| "Save as Take N" shares one file, no re-encode | second `Take` with same `file`, new trim | Direct | U02/U12 |
| Trash & retry; delete file only when last reference | refcount + `trash` crate | Build | U03/U12 |
| Take list with MAIN/EDIT badges, menu (play, set main, reveal, delete) | `SidebarRow`/`SortableList` or plain rows + `context_menu` | Direct | U12 |
| Take numbering `max+1`, display name `"<snapshot> (take N)"` | `domain::naming` | Direct | U02 |
| Main take fallback to earliest | domain rule | Direct | U02 |
| Missing file → badge + skip | `Take.missing` computed at load | Direct | U06 |
| Duration measured from the file | decode after finalise | Direct | U04 |

## Playback

| Behaviour | Rune mechanism | Verdict | Unit |
|---|---|---|---|
| Play/pause the reviewed or main take, trim-aware | `AudioClip` + `AudioLoopBounds` | Direct | U06 |
| Progress at 4 Hz without view churn | `Live<f32>` + `wake_at(250 ms)` while playing | Direct | U06 |
| Pause on record start, sleep and output route change | `on_power`, `AudioEvent::DeviceChanged`, capture state | Build | U06 |
| Esc stops playback (guarded) | `on_key_capture` + `text_focused()` | Direct | U14 |
| Play-through queue | **retired** | Out | — |

## Platform and shell

| Behaviour | Rune mechanism | Verdict | Unit |
|---|---|---|---|
| 232 / flexible / 440 shell, min 1140×640 | `SplitView` + `PaneState::range` + window min size | Direct | U08 |
| Focus Mode hides both rails, refused while recording | pane collapse (`PaneMotion`) + guard | Direct | U08 |
| Native title bar band + toolbar actions | `Toolbar` + `titlebar_inset(cx.titlebar_inset())` | Direct | U08 |
| Light/dark follows the system, explicit override in prefs | `cx.system_dark()` + `KitTheme` | Direct | U07 |
| App-level text size | `Kit::with_text_scale` (macOS reports 1.0) | Deviation | U07 |
| Menus: ⌘N ⌘S ⌘E ⌘R ⇧⌘F ⌘K ⌘F | `MenuItem::key_equivalent` | Direct | U14 |
| Bare keys Space/Esc/arrows/Return, inert while typing | `App::on_key_capture` + `tx.text_focused()` | Direct | U14 |
| Reveal take in Finder | `Tx::reveal_path` | Direct | U06 |
| Native alert for archive / destructive confirm | `Dialog` or `MessageDialog` | Direct | U09 |
| Inline error banners | `Callout` (`Danger`/`Warning`) | Direct | U12 |
| Toast for secondary confirmations | `Toast`/`ToastRegion` | Direct | U12 |
| VoiceOver labels, roles, live regions, keyboard nav | AccessKit via `role/label/checked/range_value/announce` | Build | U15 |

## Data, build, release

| Behaviour | Rune mechanism | Verdict | Unit |
|---|---|---|---|
| Library scan + document load | `AppDirs` + worker + `AppHandle::update_if` | Build | U03 |
| Atomic per-song writes, 1 s debounce, flush points | `Latest` + `poll` + temp/fsync/rename | Build | U03/U10 |
| Migrate the SwiftData store in place | `rusqlite` read-only + `Uuid::from_bytes` + Core Data epoch + UTF-16→UTF-8 | Build | U03 |
| Existing `.m4a` files keep working | same container path, same `Takes/` layout | Direct | U03 |
| Signed, sandboxed, notarized universal `.app` with mic | hand-rolled script (Rune has no release bundler) | Build | U15 |
| Headless scene screenshots + scripted interaction in CI | `--snap/--tree/--script/--strip` + `headless_runtime` | Direct | U00/U15 |
| Pixel-baseline diff | ours (~80 lines) | Build | U15 |
| Pre-release pin discipline | one rev + `[patch.crates-io]` + pin check in CI | Direct | U00 |

## Summary

- **Direct**: 47 behaviours. Mostly wiring named APIs.
- **Build**: 23 behaviours. Small app-side logic: rebase, lane, capture machine, store, migration, theme, a11y.
- **Gated**: 1 row (chord chips behind spike U01; its fallback path is documented). Device picker and channel
  modes are now **Build**, because the native bridge is mandatory (decision D1).
- **Deviation**: 2. Text size preference; blank lines preserved (decision D2).
- **Out**: the retired v1 features (block reorder, play-through queue, active-take radio, archive purge UI, take
  rename).

The only behaviour with a real chance of costing weeks beyond the estimate is the chord lane. Everything else is
days, and most of it is days of *wiring*, not invention.
