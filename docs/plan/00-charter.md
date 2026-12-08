# 00 — Charter

## 1. What is being ported

`demo-desk` is a native macOS "music rough draft assistant" for singer-songwriters. Not a DAW. One window:
a song **library** on the left, a continuous **lyric/chord sheet** in the middle, a **capture console** on the
right.

**Source of truth is the app on disk (M9 + M10), not `docs/spec.md`.** The spec still documents the retired v1
model (block list, three columns, play-through queue, active-take radio, drag reorder, a 20-item shortcut map).
The M9/M10 plans and the code are current.

Retired — **do not rebuild**: block reorder, play-through queue, missing-file `Skipped` badges, active-take
radio, take rename, `↑/↓` list nav, Return-to-rename, ⌘D duplicate, ⌥⌘↑/↓ move, `N`/`P`, `R`, `⌘]`/`[`,
model-level undo for section/take operations, 30-day archive purge UI.

Shipped and in scope: song library (create / rename / search / archive), section outline, one continuous sheet
with chords above lyric characters and take flags in the margin, song details + notes, capture console
(armed / recording / review), takes with main-take fallback, non-destructive trim and "Save as Take N" sharing
one audio file, level meter, live waveform, metronome, playback strip, lyrics export, menus and the keyboard map.

## 2. Goals

1. **Behavioural parity** with the M9/M10 app on macOS, verified by scene screenshots and headless scripted
   interaction rather than by eyeballing.
2. **The same data**, migrated in place: the existing SwiftData store and `.m4a` files are read once, imported,
   and never modified. Users keep their songs.
3. **A codebase an agent can maintain**: one crate, explicit state, one module per surface, every screen
   scriptable headlessly.
4. **No regressions in feel** where feel is the product: chord entry, typing latency, record/review, the
   keyboard map.

## 3. Non-goals

- No Windows/Linux/web support in this port (Rune can, but the product is macOS-only and the audio path is
  macOS-specific). Do not add cross-platform abstractions "for later".
- No new product features. No AI, no multi-track, no mixing, no import from Finder, no audio export.
- No framework contributions to Rune itself (the project does not accept PRs; file issues instead).
- No App Store distribution work.

## 4. Parity policy

Every behaviour falls into exactly one bucket. The bucket decides whether a difference is a bug.

| Bucket | Rule |
|---|---|
| **Preserve exactly** | Domain rules (naming, numbering, main-take fallback, trim math, export shape, chord offset semantics), user-visible copy, the shortcut map, file layout, autosave cadence, meter ballistics, waveform decimation constants. |
| **Preserve intent, not implementation** | Chord lane geometry, type sizes, hover behaviour, focus rings, drag thresholds. Reproduce the *metric* where it exists (the Swift constants are enumerated in the inventory) and accept sub-pixel differences. |
| **Fix deliberately** | Six known bugs (below). Each fix is called out in the PR and in `docs/parity-deviations.md`. |
| **Change because the platform differs** | Native text editing internals, `NSSwitch`/`NSButton` natives (Rune draws and measures to AppKit metrics), `NSLayoutManager`-driven painting, system text scaling (Rune reports 1.0 on macOS), trash semantics. Document each in `docs/parity-deviations.md`. |
| **Out of scope** | Anything listed as retired. |

### The six deliberate fixes

1. Recorded take duration must be **measured from the finished file**, not wall clock (today it includes AAC
   encode time, inflating mono takes).
2. The stored take path must use the **uniquified filename** that was actually written (today a filename
   collision can point a row at another take's audio).
3. The **metronome must honour `timeSignature`** instead of hard-coding 4 beats per bar.
4. **Space must work in Focus Mode.** Today it is disabled there, though the console's player is the only
   player and the transport is supposed to be global.
5. **Missing audio files must be surfaced**: today a missing take is a silent failed player init and an empty
   waveform. Add a badge and skip behaviour back (cheap now that we own the store).
6. **Paste must be sanitised.** Today a rich paste can inject fonts and colours into the sheet; Rune's plain
   paste path makes this the default, so this is mostly a "don't opt into rich paste" rule.

## 5. Definition of success

A user can, with the Swift app uninstalled:

1. Launch the Rune build and see their imported library, newest first, with search working.
2. Open a song, edit lyrics and chords, add a section, and quit — losing at most 1 s of text.
3. Record a take, see the meter and live waveform, stop into review, trim the end, save a version, and hear both
   versions share one file on disk.
4. Rename and archive a song; reveal a take in Finder; export lyrics to `.txt`.
5. Use ⌘N, ⌘S, ⌘E, ⌘R, ⇧⌘F, ⌘K, Space, Esc and ⌘Z exactly as before, with every transport key inert while
   typing.
6. Drive the whole app with VoiceOver and the keyboard.

Verified three ways: `cargo test`, a headless screenshot/tree per scene, and one manual pass on a clean macOS
**14.0** user account in a signed, sandboxed, notarized build with a real microphone (including a non-default input
device and Left/Right channel captures).

## 6. Evidence base

Every architectural claim in this package traces to a finding file:

| Finding | Covers |
|---|---|
| `01-runtime-state.md` | `AppState`, view/commit model, keys, focus, `on_key_capture`, `Latest`, `Live`, menus |
| `02-text-and-chord-editor.md` | `TextEdit`, per-line nowrap, `TextHighlight`, `line_widget`, rebasing, the two document models |
| `03-audio.md` | `Recorder`, input devices, `AudioClip`, trim bounds, meter, `LiveShape`, permissions, headless audio |
| `04-ui-kit-interaction.md` | `SplitView`, `Sidebar`, `SortableList`, dialogs/popovers, theming, motion, a11y |
| `05-platform-persistence-build.md` | `AppDirs`, `Prefs`, save dialog, trash gap, headless harness, packaging, CI |
| `06-patterns-and-conventions.md` | Rune's own house rules (79 of them), SwiftUI→Rune translation |
| `07-swift-app-inventory.md` | The app being ported: files, constants, shortcuts, tests, risks |
| `08-native-capture-bridge.md` | Capture backend + `ExtAudioFile` AAC encoder: measurements, copyable code, licences |
