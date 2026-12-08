# 01 — Architecture

Decisions with rationale. Each ADR names its consequence so units can act without re-litigating.

---

## ADR-1 — One crate, scaffold-shaped layout

One binary crate `demo-desk`, mirroring `rune new` so `rune dev` hot-patching works and the 800/1,500-line file
rules stay enforceable.

```
src/
  main.rs          # forbid(unsafe_code); AppSpec; scenes; menus; on_ready
  app.rs           # AppState + actions (mutations, no UI)
  keys.rs          # keyboard map
  menus.rs         # native menu construction
  theme.rs         # tokens + Kit construction (OnceLock)
  domain/          # pure: no std::fs, no time::now, no UI
    mod.rs document.rs chords.rs naming.rs trim.rs export.rs
  store/           # all filesystem access; the only place that touches PathBuf for persistence
    mod.rs paths.rs write.rs scan.rs sweep.rs migrate.rs
  audio/           # capture, playback, meter, waveform peaks
    mod.rs capture.rs playback.rs meter.rs waveform.rs
  ui/
    mod.rs shell.rs chrome.rs overlays.rs
    library.rs sheet.rs details.rs
    chords/ mod.rs lane.rs editor.rs tokens.rs
    console/ mod.rs machine.rs record.rs review.rs takes.rs input_popover.rs
```

**Consequence.** File ownership is a directory (see [`03`](03-work-breakdown.md)). `main.rs`, `app.rs`,
`theme.rs` and `ui/mod.rs` are owned by Phase 0 and change only by orchestrator-approved patch.

## ADR-2 — Keep the M9 document shape, migrate the JSON

The Swift store already keeps one JSON blob per song containing sections → lines → chords. Port that shape
almost verbatim: it is proven, it migrates without transformation, and it keeps the "chord rides a character"
semantics that give the product its feel.

```rust
pub const SCHEMA: u32 = 1;

pub struct Song {
    pub schema: u32,
    pub id: SongId,                 // Uuid
    pub name: String,
    pub created_at: Timestamp,      // RFC3339 string
    pub archived_at: Option<Timestamp>,
    pub bpm: Option<u16>,           // 40..=240
    pub key: Option<String>,        // "C", "Eb", …
    pub capo: Option<u8>,           // 0..=12
    pub time_signature: Option<String>, // "4/4", "3/4", "6/8", "12/8", "2/4"
    pub notes: String,              // song-level scratchpad
    pub main_take: Option<TakeId>,
    pub sections: Vec<Section>,
    pub takes: Vec<Take>,
}

pub struct Section {
    pub id: SectionId,
    pub kind: SectionKind,          // Intro|Verse|PreChorus|Chorus|Bridge|Outro|Custom
    pub title: String,              // "Chorus 2"
    pub lines: Vec<Line>,
}

pub struct Line { pub lyrics: String, pub chords: Vec<Chord> }

pub struct Chord {
    pub at: u32,        // UTF-8 BYTE offset into Line::lyrics (Rust native; Swift used UTF-16)
    pub name: String,   // "E/B", "Amaj7"
}

pub struct Take {
    pub id: TakeId,
    pub section: Option<SectionId>,
    pub section_snapshot: String,   // denominator of "Chorus (take 5)"
    pub number: u16,                // song-wide, max+1, gaps never reused
    pub created_at: Timestamp,
    pub file: String,               // "Takes/Take_5_2026-11-30T12-16-07.m4a", relative to the song dir
    pub duration: f64,              // measured from the finished file
    pub trim_start: f64,
    pub trim_end: f64,              // 0.0 = end of file
}
```

**Consequence.** The migration is a re-encode of the same data, not a redesign. `Line::chords` staying on the
line (not the section) preserves per-line anchoring.

## ADR-3 — Chords are byte offsets rebased by the app, not text attributes

Rune has no app-defined text attributes: `Mark` is a closed enum, and decorations are recomputed from state each
frame. So the sheet's `TextEdit` holds **plain text**, and chords live beside it as `Vec<Chord>` per line.

On every text change the app runs a pure rebase:

```
rebase(prev_text, next_text, chords) -> Vec<Chord>
  common prefix / suffix diff at byte level
  chords before the change: unchanged
  chords inside the changed span: dropped   (matches Swift: deleting the character deletes its chord)
  chords after the change: shifted by the byte delta
  clamp to line length, sort, dedupe (last at an offset wins)
```

**Consequence.** One pure function with property tests, owned by `U02`. It is the single behavioural risk that
is *not* visual, so it gets a golden-test suite before any UI depends on it.

## ADR-4 — The sheet is one `TextEdit`; the chord lane is keyed highlights plus reserved widgets

- The sheet is `rune::TextEdit` rendered with `text_input`, proportional body text, wrapped, with per-field
  undo, IME, plain paste and unlimited length.
- Chord chips are **paint-only** `TextHighlight`s over the chord's character, each with `.key("chord-{line}-{i}")`.
- A keyed highlight is a first-class layout target, so a pill, popover, drag ghost or inline editor anchors with
  `Cx::layout("chord-3")` — no custom painting, no glyph maths.
- The lane strip above a line is `El::line_widget(anchor_byte, LANE_H, row_of_pills)`, anchored at the last byte
  of the previous line.
- Section rules are `LineFill` (hairline plus coloured segment) driven by section start offsets; take flags are
  an absolute element in the right margin positioned from the line's `Tx::text_line` rect.

**Gated by spike U01.** If keyed highlight rects prove unreliable on an editable field (IME/display transforms),
fall back in this order: (1) skip highlights while composing, (2) compute x from `rune::text::measure_lines` /
`ascii_metrics` for a monospace-constrained chord lane, (3) inline pills only. Do **not** fall back to the
retired three-field model.

**Consequence.** `U10` (sheet/autosave) and `U11` (chords) are separate units with a narrow interface:
`sheet::DocView` publishes line rects and byte↔point helpers; `chords` consumes them.

## ADR-5 — One `AppState`, substructs per module, explicit selection

```rust
pub struct AppState {
    pub library: Library,          // U08
    pub doc: SheetDoc,             // U10: loaded Song + TextEdit + revision
    pub chords: ChordUi,           // U11: lane/selection/drag/inline editor
    pub console: Console,          // U12: capture machine + review + takes
    pub details: DetailsUi,        // U13
    pub save: SaveMachine,         // U10
    pub audio: AudioState,         // U04/U06: recorder handle, player, meter, peaks
    pub overlays: Overlays,        // U07
    pub error: Option<AppError>,
    pub focus: FocusMemory,
}
```

Selection is one enum, because the sidebar highlight, the sheet and the console must agree:

```rust
pub enum Selection { None, Song(SongId), Section { song: SongId, section: SectionId } }
```

State is **not** `Clone`. Handlers capture ids, never indices. Modal/timed flows are explicit machines:

```rust
pub enum Capture { Armed, Starting, Recording { started: Instant }, Finishing, Review(ReviewState), Failed(AppError) }
pub enum Save { Idle, Dirty { since: Instant }, Writing { attempt: Attempt } }
fn step(state: &mut Capture, ev: CaptureEvent) -> Effects;   // pure transition, effects applied by the caller
```

**Consequence.** `app.rs` holds the struct with all fields declared in Phase 0; units fill the fields' types in
their own files. No unit adds a field to `AppState` without the orchestrator.

## ADR-6 — Persistence: one `song.json` per song, atomic, on a worker

- Root: `rune::dirs::AppDirs::new("liamdoka.demo-desk").data()` → `~/Library/Application Support/liamdoka.demo-desk`,
  which under sandbox resolves inside `~/Library/Containers/liamdoka.demo-desk/Data/…` without naming `Containers`
  (satisfies the old Q28 rule).
- Layout: `Songs/<song-id>/song.json` + `Songs/<song-id>/Takes/*.m4a` (existing files stay put) +
  `Songs/<song-id>/.part/` for in-flight recordings + `Songs/<song-id>/Takes/*.peaks.json` (derived cache).
- Write: temp in the same directory → `serde_json` → `flush` → `sync_all` → `rename` → `sync` directory.
- Launch scan builds the library projection from all `song.json` on a worker; no index file to desync.
- Prefs (`last song`, window frame, channel mode, text size) go through `rune::prefs::Prefs`.
- 1 s debounce via `Latest<SaveRequest>` (latest-wins, which also drops stale writes) + `AppSpec::poll`; flush on
  blur, section change, ⌘S, close and quit.

**Consequence.** `U03` owns every `std::fs` path for documents and the migration; `U04`/`U06` own only audio
paths, obtained from `store::paths` helpers. No other module touches the filesystem.

## ADR-7 — Audio: `Recorder` for capture, `AudioClip` for trimmed playback

- Capture: `rune_media::Recorder::to_file(".part path")` with `RecordFormat::Aac`, requested sample rate/channels,
  `permission()/request_permission()`, `start/pause/resume/stop/cancel`, `state()`, `elapsed()`, `level()`.
- Meter: `Recorder::live_level() -> Live<f32>` bound to the meter bar; zero view commits per audio frame.
- Live waveform: accumulate peaks from the recorder's level/samples into a bounded `Vec<f32>` (2 048-frame buckets,
  12 000 cap, rising scale floor 0.08) and publish through a `LiveShape`/canvas at ≤ 20 Hz.
- Finalise: stop → rename `.part` → optional channel processing → measure duration from the file → write peaks
  sidecar → persist the take.
- Playback: `AudioClip`/`AudioClipPlayer` with `AudioLoopBounds` (trim is metadata at render time, never a
  rewrite), progress polled at 4 Hz through a `Live<f32>`, pause on record start and on interruption.

**Consequence.** The `.story` of "versions share one file" survives: a version is a second `Take` row pointing at
the same `file` with different trim; delete is refcounted.

## ADR-8 — Capture: `AudioInputStream` for devices and channels, `ExtAudioFile` for AAC

**Decided (D1): the full picker ships.** Rune's `Recorder` writes `.m4a` but rejects non-default devices on macOS;
`AudioInputStream` — the layer beneath it — already resolves a UID to an `AudioDeviceID` and binds the queue with
`kAudioQueueProperty_CurrentDevice`. So `U05` keeps that transport and adds only what is missing:

- open at the device's **native** channel count (requesting 1 triggers an opaque downmix and kills Left/Right),
- extract channels in Rust (`Stereo` passthrough, `Left`/`Right` slice, `Mix` average) and validate the request
  against the device's channels,
- write AAC with **`ExtAudioFile`** (`kAudioFileM4AType`, packed f32 client format, ~15 lines of FFI) — it handles the
  container, the encoder, SRC and the `iTunSMPB` gapless tag; measured 2112 priming / 320 padding,
- watch device lists via a CoreAudio property listener and rebuild the stream on change.

Downmix is ours (ExtAudioFile silently uses channel 0). `finish()` is mandatory before renaming `.part`, or the file
has no `moov`. Details, measurements and copyable references: `research/08-native-capture-bridge.md`.

**Consequence.** `U04` builds the `Recorder` path and the capture machine (80 % of the console); `U05` swaps the
backend behind `capture::Backend` and is required before v1.0. The console never changes.

## ADR-9 — Theme: `Kit::neutral` patched with the app's palette, tokens in one module

- `KitTheme::new(|env| …)` so `dark`, `increased_contrast`, `accent`, `focus_color` and `text_scale` come from the
  runtime environment rather than being guessed per view.
- Start from `Kit::neutral(dark)` (it already separates `bg_deep`/`bg_base`), then set `k.c.bg_accent`,
  `k.c.border_focus`. Do not use `Kit::from_palette`, which collapses surfaces to one colour.
- Section colours live in `theme::section_color(kind, dark)` from the shipped palette (Verse blue, Pre-Chorus
  amber, Chorus red, Bridge purple, Custom green, Intro/Outro grey). One source, exactly as the M10 "no second
  palette" rule requires.
- Fonts: system sans for chrome, a **bundled** mono for chords (baseline stability across macOS versions; system
  mono drifts).
- Text size: macOS reports `system_text_scale() == 1.0`, so add an app-level Text Size preference
  (`Kit::with_text_scale`) and honour `RUNE_TEXT_SCALE` in captures.

**Consequence.** `U07` owns `theme.rs`; every other unit reads tokens and never names a hex value or a magic
number.

## ADR-10 — Menus mutate state directly; transport keys are capture-guarded

Rune menu closures receive `&mut S` and `Tx` on the UI thread, so the Swift "menus must not read the
environment" trap has no analogue. Still route each menu item through one action function shared with the
toolbar button.

- ⌘-combos (⌘N, ⌘S, ⌘E, ⌘R, ⇧⌘F, ⌘F, ⌘Z/⇧⌘Z, ⌘K) are `MenuItem::key_equivalent`.
- Bare keys (Space, Esc, arrows, Return) must **never** be menu equivalents. Bind them via
  `App::on_key_capture` with `if tx.text_focused() { return false }`, which is the exact replacement for the old
  `firstResponder is NSText` guard.
- Field-local keys (Return to commit, Esc to cancel, ↑/↓ inside a popover list) belong on the field via
  `on_input_key`/`on_submit`.
- Any menu item that must defer to a focused text field opts into `.keys_first()`.

**Consequence.** `U14` owns `keys.rs`/`menus.rs`; it depends on a `actions::*` surface that other units call, so
the keyboard map is testable headlessly with `--script`.

## ADR-11 — Verification is headless-first

Every unit registers `AppSpec::scenes` entries for its states and is accepted only with:

- unit tests for pure logic (`cargo test`, no GPU, no fs outside a temp root),
- at least one scene rendered by `--snap` and dumped with `--tree`,
- `cargo clippy` clean and `scripts/app-audit` free of findings in its files.

Interaction tests use the in-process harness (`App::headless_runtime`, `Runtime::frame/find/presented`), audio
tests use `FakeMicrophone`, filesystem tests set `RUNE_DIRS_ROOT` to a temp dir. There is no baseline-diff tool in
Rune; `scripts/pixel_diff.py` is ours (~80 lines) and gates only on cropped, font-stable regions.

**Consequence.** Scenes and scripts are written *by the unit*, not retrofitted. `U00` ships the scene registry, the
temp-root helper and `scripts/screens.sh` before any feature work starts.

## ADR-12 — Pin one Rune rev; upgrades are their own reviewed task

One rev in `Cargo.toml` and all nine `[patch.crates-io]` entries, checked by `rune check --pins-only` in CI. Rune
is pre-release: no releases, and the audio input path landed six days before this research. Ship the binary with
`features = ["tooling", "native-file-dialog"]` so `--snap`/`--script` survive release builds.

**Consequence.** A rev bump is a unit-sized task with a full screen-diff review and a changelog grep for every
symbol we use. Keep the Swift app shippable until parity.

---

## Key flows

### Load
`App::on_ready` → `task::spawn` scan `Songs/*/song.json` → `AppHandle::update_if` publish `Vec<SongSummary>` →
restore `Prefs.last_song` → load that document on the worker → publish `SheetDoc` → focus the sheet.

### Edit → save
`on_input_change` → `rebase_chords` → mark `Save::Dirty` → `Latest<SaveRequest>` (1 s, latest-wins) → `poll`
`take()` → `task::spawn` write with an `Attempt` fence → `update_if` clear dirty / surface error. Flush on blur,
section switch, ⌘S, `on_close_request`, `on_quit_cleanup`.

### Record → review → version
Record key → `Capture::Starting` → permission → `Recorder::start` (writes `.part`) → `Recording` (elapsed clock at
4 Hz, meter `Live`, peaks `LiveShape`) → stop → `Finishing` (rename, channel step, duration from file, peaks
sidecar) → `Review{draft trim}`. "Save as Take N" clones the take row with the same `file` and new trim; "Trash &
retry" deletes the row and trashes the file only when it is the last reference.

### Playback
Audition → `AudioClip` with `AudioLoopBounds(trim_start, trim_end)` → progress `Live<f32>` updated on a 250 ms
`wake_at` while playing → stop on Esc, on record start, on route change. Missing file → `Take.missing = true`,
badge, skip, no player call.

---

## Threading rules

- UI thread: `view`, handlers, `poll`, `update`. Never block it (no fs, no decode, no `Command`).
- Workers: document writes, launch scan, migration, waveform decode, AAC encode, export.
- `AppHandle` callbacks are `Send`; app state is not. Move **data** across, never state.
- Every worker result carries an `Attempt`/generation so a late result cannot clobber newer state.
