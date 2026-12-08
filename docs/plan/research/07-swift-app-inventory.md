# Swift app inventory — demo-desk (port scope baseline)

Source: unit U7, from the working tree at 2026-12-08. Paths relative to `demo-desk/demo-desk/` unless noted.

> **Critical framing:** the app on disk is **M9 + M10**, not `docs/spec.md`. The spec and
> `docs/release-notes.md` describe the retired v1 (block list, 3-column, play-through queue, active-take
> radio, drag reorder, 20+ shortcuts). The M9/M10 plans and the code are the current truth. **Port the app,
> not the spec.** Retired: block reorder, play-through queue, missing-file `Skipped` badges, active-take
> radio, take rename, `↑/↓` list nav, Return-rename, ⌘D, ⌥⌘↑/↓, N/P, R, ⌘]/[, model-level undo.
> Q-IDs (Q1–Q40) survive only as rationale.

## 1. Size and layers

| Layer | Files | LOC | Port class |
|---|---:|---:|---|
| `Domain/` | 5 | 263 | **Pure — port verbatim** |
| `Data/` | 14 | 1,806 | SwiftData/AVFoundation/AppKit boundaries |
| `UI/` | 32 | 4,456 | SwiftUI + TextKit; the rewrite surface |
| `App/` | 1 | 71 | composition root + menus |
| **Total** | **52** | **6,596** | (+1,712 test LOC, 71 tests) |

Highest-value read order for a porter: `Domain/Document/SongDocument.swift` (158),
`UI/Document/ChordTextView+Geometry.swift` (346), `UI/Recording/RecordingConsoleView.swift` (396),
`Data/Audio/AudioRecorder.swift` (400), `UI/Workspace/SongWorkspaceView.swift` (483).

## 2. Domain model (port verbatim)

```
SongDocument { sections: [SongSection], notes: String }
SongSection  { id: UUID, type: SectionType, title: String, lines: [SongLine] }
SongLine     { lyrics: String, chords: [ChordMark] }
ChordMark    { offset: Int /* UTF-16 */, name: String }
SectionType  = Intro | Verse | Pre-Chorus | Chorus | Bridge | Outro | Custom   // rawValue == display name
```

Invariants:
1. **Always ≥ 1 section** at the store boundary; empty doc → `Verse 1` (`SongDocument.swift:40-47`).
2. `isEmpty` = no line has lyrics and notes blank after trim (`:34-37`).
3. Chord offsets are **UTF-16** (TextKit ranges), clamped to `0...utf16.count`; **last mark at an offset
   wins**; sorted ascending; names trimmed, empties dropped (`:136-150`). A chord decorates exactly one
   character and dies with it.
4. Section titles are not deduped. Only chord marks are.
5. Take names are **derived**: `"<sectionSnapshot> (take <n>)"` (`M9Models.swift:131-134`). Renaming a
   section rewrites every take snapshot (`M9Store.swift:123-125`).
6. Main take = `mainTakeID` if it matches, else earliest `createdAt` — never index-based (`M9Models.swift:57-62`).
7. `trimEnd <= 0` means EOF; `effectiveDuration = max(0, playbackEnd - trimStart)`.

Algorithms to port literally:
- **Section name**: `count(sections where type == t) + 1` (count-based, so deleting `Verse 2` makes the next
  Verse `Verse 2` again).
- **Take number**: `max(existing) + 1` (gaps never reused).
- **Take file**: `Take_<n>_yyyy-MM-dd'T'HH-mm-ss.m4a`, POSIX locale, dashes not colons.
- **Collision**: `stem 2.ext`, `stem 3.ext`.
- **Trim clamp** (`TrimRules.swift:5-24`): clamp both, `end<=0 → duration`, enforce `≥ 0.1 s` by backing
  `start` off first, then extending `end`.
- **Export** (`SongDocument.swift:74-90`): `[Title]\n<lyrics>\n` per section, blank line between, `Notes\n…`
  appended once at the end (the app always passes `includeNotes: true`).

## 3. Persistence (as-is) and what it means for the port

- One `DemoDeskV2.store` SwiftData file at `Application Support/DemoDeskV2.store`. `SongRecord.documentData`
  is a **JSON blob** — the only stored copy of lyrics/chords. `TakeRecord` rows hold `relativePath`,
  `number`, `createdAt`, `duration`, `trimStart/trimEnd`, `startSectionID/Snapshot`, `mainTakeID`.
- No `VersionedSchema`, no migration; open failure is `fatalError`; one-time `LegacyReset` wipes the v1 store.
- Files: `Application Support/<bundle-id>/Songs/<songID>/Takes/Take_N_<ts>.m4a`, temp `recording.part`;
  launch sweeps `*.part` only (no orphan `.m4a` sweep).
- **Song delete is a soft delete** (`deletedAt`), confirmation-gated; the "Archived N" footer is display-only.
  No restore UI, no 30-day purge — both are spec fiction.
- Autosave: `SongDraftStore` decodes at schedule time, cancels prior task, sleeps **0.8 s**, writes + saves.
  `saveNow` on ⌘S / popover-close / structural change. Structural change bumps `revision`, and
  `SongSheet.id = "<songID>-<revision>"` **rebuilds the text view and discards in-field undo**.
  Notes bypass this: written per keystroke.
- **Port implication:** the JSON document format is already portable — decode it directly and the domain layer
  survives intact. No SwiftData migration burden; there is a clean-break precedent.

## 4. Audio pipeline (the exact behavior to reproduce)

- **Capture**: `AVCaptureSession` + `AVCaptureAudioFileOutput` + `AVCaptureAudioDataOutput`; device by UID or
  system default; writes fixed `recording.part`; `startRunning()` blocks ~0.2 s; errors mapped to
  `.denied/.restricted/.noInput/.inputUnavailable/.setupFailed/.writeFailed/.interrupted` with exact copy.
- **Finish**: `ChannelMixdown.finalize` (byte-identical move for `.stereo`; otherwise decode→float32 planar
  → mono AAC 64 kbps at source SR), then **duration = wall clock** (a bug: includes encode time — fix).
- **Bug to fix**: `RecordingSession` stores the **pre-uniquified** filename, so a collision can point a row at
  another take's file.
- **Meter**: RMS → `20log10`, −60…0 dB → 0…1, attack `0.3·old+0.7·new`, release `0.9·old+0.1·new`,
  analysis throttled to **30 ms**, publish ≤ **20 Hz**.
- **Live waveform**: 2048-frame buckets, **12 000** peak cap (≈9–10 min), scale **0.08** and only ever rises
  (never breathes), last **8** bars red.
- **Finished waveform**: 8192-frame chunks capped at `input.length`, max-per-bucket, 28 bars (rows) /
  160 (review), floor 0.08, cache keyed `path#size#mtime`, 200 entries.
- **Metronome**: `AVAudioEngine`, 44.1 kHz mono, one bar looped; 35 ms click, `exp(-9x)` envelope; accent
  1760 Hz @0.85, others 1180 Hz @0.55; **beatsPerBar is hard 4** — `timeSignature` is ignored (bug to fix).
- **Playback**: a single player; audition with trim window, progress poll 0.25 s; pauses on record start,
  system sleep, and default-output change; stale finish callbacks guarded by `isPlaying`.
- **Missing files**: no badge, no verification — empty waveform + silent failed init. Spec fiction.

## 5. UI shell and metrics

- Sidebar **232** + 1 pt divider + sheet + console **440**. Sheet padding 24/20/18. Window min **1140×640**
  (**760×640** in Focus Mode). Focus Mode hides both rails (0.2 s) and is refused while recording.
- Console: pad 20, card radius 10, record key **92**, waveform card **132**, playback strip **52**.
- Sidebar: header 9 pt tracked; search 26 pt tall / r6; song row 44 / r7; section row 40 with 3×14 color
  tick; Add Section 30 pt dashed; "Archived N" footer.
- Chord lane metrics (`ChordLaneStyle.swift`, all 79 lines are constants): base font 15, line height 22,
  paragraph spacing 16 / section 28, text inset 36×44, chip mono-bold 10 / h16 / inset 4 / r3 / lane −17,
  section rule at −30 with a 28×2 colored segment, rail 1 pt at 0 rest / 0.45 hover, hover marker 8 dia,
  focus ring 1.5 inset 2, snap padding 6 h / 34 v, drag threshold 3, take flag 164×38 at trailing 174
  hidden below 600 width.
- Section palette (single source, M10 rule): Intro/Outro grey, Verse blue, Pre-Chorus amber, Chorus red,
  Bridge purple, Custom green — `SectionPalette.swift`.

## 6. Chord editor architecture (the XL risk)

`ChordTextEditor` (NSViewRepresentable) → `ChordSpikeFactory` → `ChordTextView` (NSTextView subclass) +
custom `ChordLayoutManager` + one width-tracking `NSTextContainer`. `ChordSpikeController` owns mutations and
native undo. Geometry/drawing/interaction/inline-editor live in four `ChordTextView+*` extensions.

- Section identity and chord marks are **text attributes**; section attrs sit on the first character of the
  first line; a blank first line is materialized as U+200B so it can carry attrs.
- Chips are painted (not laid out) from `NSLayoutManager` glyph fragments: x from glyph, y = `minY − 17`.
  Drag/drop snaps to the nearest free character; a 2 pt collision pad; 3 pt drag threshold.
- Take flags are painted in the right margin by the layout manager (not characters), so chord editing can
  never select them.
- Typing attributes are re-asserted on every change/selection change so typing after a chip cannot inherit
  chip/section attrs. Return at a section start is overridden. Duplicate section anchors are collapsed.
- Undo is native `NSTextView` undo only (`"Set Chord"`, `"Clear Chord"`, `"Move Chord"`).
- Codec drops **blank lyric lines** on save (observable); missing anchors reuse identity by index, else
  `Untitled`/`Custom`, and deleted-anchor lyrics are preserved.
- `lineSpacing` must stay 0 (a test enforces caret ≤ 24 pt).

## 7. Menus and keys as shipped

| Shortcut | Action | Guard |
|---|---|---|
| ⌘N / ⌘S / ⌘E | New Song / flush save / Export Lyrics… | notification → workspace |
| ⌘R | Record toggle | works in Focus Mode |
| ⇧⌘F | Focus Mode | refused while recording |
| ⌘K | Add Chord popover | — |
| Space | toggle console playback | not `NSText` **and** not Focus Mode |
| Esc | stop audition | not `NSText`, playback active |
| ⌘Z / ⇧⌘Z | text + chord-attribute undo | text view focused |
| Return / Esc | commit / cancel inline chord or BPM field | field focused |
| ←/→/Return/Delete/printable/Esc | nudge / edit / clear / prefill / deselect a selected chip | chip selected |

Menus post `Notification`s; **no menu reads the environment** (a required `@Environment` traps, and
`modelContext` silently degrades to an empty store). Menu `.keyboardShortcut` inside context menus is
display-only. Bare Space/Delete/Return must never be menu shortcuts.

## 8. Tests to recreate (71 cases → Rust)

Prioritize, in order: `SongDocumentTests` (15: round-trip, chord normalize, UTF-16, naming, export),
`M9PersistenceTests` (14: one-section invariant, take numbering/main, snapshot rewrite, refcounted delete),
`MeterDSPTests` (6: interleaved vs planar float/int16 RMS identical, buckets, silence),
`LiveWaveformTests` (4: rising scale, cap, reset), `TakeWaveformTests` (4: decimation, missing file),
`M9AudioRulesTests` (2: trim incl. inverted, metronome timing), `RecordingSessionTests` (5: no-target no-ops),
`TakeReviewModelTests` (4: draft sync, 0.01 tolerance, version-save selects copy, end==duration→0),
`TakeNamingTests` (1), `M7SmokeTests` (mixer modes + optional AAC round-trip). The TextKit geometry tests are
not portable as written; port the *rules* (free-slot, nudge, palette precedence, anchor hygiene) as pure tests.

## 9. Ranked port risk

1. **Chord lane geometry + text-editing feel (XL).** Attributes on characters, glyph-rect-driven chips,
   wrapping, drag-snap, free-slot math, and Mac-native editing semantics. No Rust equivalent of
   `NSLayoutManager`; this is a custom text surface. The M9 plan itself called this "the project risk".
2. **Native editing semantics (XL).** Undo coalescing, typing-attribute isolation, Return-at-section-start,
   plain-text copy, paste sanitization (not implemented — rich paste can inject fonts), caret height.
3. **Capture semantics (L).** UID-based device choice, permission taxonomy, m4a output, unplug handling,
   device sample rate, 0.2 s start latency, sandbox entitlement + usage string.
4. **Autosave ↔ structural reload (M/L).** Decode-at-schedule, 0.8 s debounce, revision rebuild, save before
   structural change, flush on disappear — easy to lose or resurrect sections.
5. **Waveform perf + decimation (M).** 12k peaks at 20 Hz, 28/160-bar downsample, mtime-keyed cache.
6. **Playback interruption (M).** Route change / sleep / record pause, stale callbacks, 4 Hz progress.
7. **Chip drag + inline editor (M).** Hit testing, threshold, nearest-free-slot, invalid ghost, collision beep.
8. **Persistence replacement (M).** JSON goal is portable; the work is a real store with ordering + uniqueness.
9. **Menu/command indirection (S).** The lesson transfers: commands are events, views own model work.
10. **Retired features (S).** Do not rebuild block reorder or the play-through queue from the old spec.

## 10. Scope table

| Feature | Today | LOC | Port |
|---|---|---:|---|
| Library + search (newest-first, name contains) | `@Query` + soft delete | 120 | S |
| Song create/rename/archive | "Untitled Song", Verse 1, bpm 88, 4/4 | 55 | S |
| Section outline | rows, tick, card, archived footer | 120 | S |
| Section add/edit/delete | sheet + type grid + snapshot rewrite | 190 | S |
| Continuous sheet editing | one NSTextView + custom layout manager | 260 | **XL** |
| Chords (lane, rails, rules, flags) | text attributes + painted chips | 1,000 | **XL** |
| Chord entry/edit (popover, palette, inline, drag, nudge) | ⌘K + controller | 330 | L |
| Take flags in margin | layout-manager painting | 120 | M |
| Song facts + notes popover | key/BPM/capo/time/notes | 245 | S |
| Autosave/flush | 0.8 s + revision | 72 | M |
| Recorder | AVCaptureSession + `.part` | 400 | L |
| Input + channel picker (4 modes, next take only) | menu + UserDefaults | 90 | S/M |
| Level meter (pre-mix) | RMS/dB ballistics | 30 | S |
| Live waveform (red edge, rising scale) | 20 Hz publish | 180 | M |
| Metronome | AVAudioEngine click | 96 | M |
| Take model/main | max+1, snapshot names, refcount | 200 | S |
| Trim + versions | 0.1 s min, 0.05 snap, share file | 180 | S |
| Take review UI | handles, readout, save/revert/trash | 180 | M |
| Take list | MAIN/EDIT badges, menu | 90 | S |
| Playback strip | single player, trim-aware | 230 | M |
| Console chrome/shell | 232+440, 1140 min, focus | 150 | S |
| Menus/commands | 5 notifications, guarded keys | 80 | S |
| Store + file layout | SwiftData V2, JSON blob | 360 | M |
| Waveform cache | 28/160 bars, 200 entries | 60 | S |
| Tests | 71 cases | 1,712 | M |

## 11. Bugs to fix rather than preserve

- Recorded `duration` is wall clock and includes AAC re-encode time.
- `relativePath` ignores the uniquified URL → collision can mispoint a take.
- Metronome ignores `timeSignature` (hard-coded 4).
- Space is disabled in Focus Mode though the console's player is the only player.
- No missing-file badge/verification (M9 regression).
- Paste sanitization missing (rich paste injects attributes).
- No orphan `.m4a` sweep; archived songs keep files forever with no restore.

## 12. Constants (verbatim, condensed)

Section types: Intro, Verse, Pre-Chorus, Chorus, Bridge, Outro, Custom · chord offsets UTF-16 · trim min
0.1 s · trim UI snap 0.05 s · trim change tolerance 0.01 s · BPM clamp 40–240 · metronome floor 20 ·
metronome 44 100 Hz / 4 beats · click 35 ms `exp(-9x)` · accent 1760 Hz/0.85, normal 1180 Hz/0.55 ·
capture SR follows device · temp `recording.part` · meter throttle 0.03 s · meter bucket 2048 ·
buffer cap 32 · dB range −60…0, rms floor 1e-4 · attack 0.7 / release 0.1 · publish 0.05 s ·
elapsed 0.25 s · peaks cap 12 000 · waveform floor 0.08 · live bar 2 pt / gap 1.5 pt / min h 2 / span h−10 /
edge 8 · take bars 28 / review 160 · take chunk 8192 · cache 200 · downmix chunk 4096 ·
AAC mono 64 kbps high, source SR · downmix yield every 8 · playback poll 0.25 s · console 440 · sidebar 232 ·
window 1140×640 (760 focused) · autosave 0.8 s.
