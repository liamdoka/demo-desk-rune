# 03 — Work breakdown (parallelizable)

Sixteen units across six waves. Maximum width is four workers. Every unit owns a directory and never edits
another's files; the Phase-0 scaffold makes that possible by committing all module stubs, `AppState`, the scene
registry and `actions.rs` before any feature work.

Sizes are relative, not calendar promises: **S** ≈ hours, **M** ≈ 1–2 days, **L** ≈ 3–5 days, **XL** ≈ 1–2+
weeks. They assume one competent agent per unit with the research notes available.

---

## Unit table

| Unit | Name | Owns | Depends on | Size |
|---|---|---|---|---|
| **U00** | Foundation & contracts | `Cargo.toml`, `rune.toml`, `rust-toolchain.toml`, `src/main.rs`, `src/app.rs`, `src/actions.rs`, `src/ui/mod.rs`, `scripts/`, `.github/workflows/`, `docs/parity-deviations.md` | — | M |
| **U01** | Chord-geometry spike | `spike/chords/` (throwaway), `docs/spike-chord-geometry.md` | U00 | S |
| **U02** | Domain | `src/domain/**` | U00 | M |
| **U03** | Store & migration | `src/store/**` | U00, U02 | L |
| **U04** | Audio capture | `src/audio/capture.rs`, `meter.rs`, `waveform.rs` | U00, U02, U03 (paths) | L |
| **U05** | Native capture bridge (**mandatory**) | `src/audio/native/**` | U04 | L |
| **U06** | Audio playback & take files | `src/audio/playback.rs` | U00, U02, U03 | M |
| **U07** | Theme & tokens | `src/theme.rs` | U00 | S |
| **U08** | Shell & chrome | `src/ui/shell.rs`, `chrome.rs`, `overlays.rs` | U07 | M |
| **U09** | Library & outline | `src/ui/library.rs` | U02, U03, U07, U08 | M |
| **U10** | Sheet & autosave | `src/ui/sheet.rs`, `src/ui/save.rs` | U02, U03, U07, U08 | L |
| **U11** | Chord lane & editing | `src/ui/chords/**` | U01, U10 | **XL** |
| **U12** | Capture console | `src/ui/console/**` | U04, U06, U07, U08 | **XL** |
| **U13** | Details, notes, export | `src/ui/details.rs` | U02, U07, U08 | S/M |
| **U14** | Menus, keymap, commands | `src/menus.rs`, `src/keys.rs` | U08–U13 contracts | M |
| **U15** | Integration, a11y, perf, release | `scripts/release-mac.sh`, `scripts/pixel_diff.py`, `docs/`, cross-cutting fixes | all | L |

---

## Dependency graph

```
U00 ──┬── U01 ────────────────────────────────┐
      │                                      │
      ├── U02 ──┬── U03 ──┬── U09 ────────┐   │
      │         │         ├── U10 ──┬── U11 ┘
      │         │         ├── U04 ──┤
      │         │         │         ├── U12
      │         │         ├── U06 ──┘
      ├── U07 ──┴── U08 ──┬── U13
      │                   └── U14 (after U08–U13 interfaces exist)
      └── (U05 needs U04; mandatory)
                                  U15 (after all)
```

## Waves and dispatch batches

| Wave | Concurrent units | Gate to enter the next wave |
|---|---|---|
| **W0** | U00 | `cargo run -- --snap out/shell.png` renders; `cargo test` green; scenes registry works |
| **W1** | U01, U02, U07 | U02 golden tests pass; U01 records a verdict (A/B/C); theme scene renders |
| **W2** | U03, U04, U06, U08 | store round-trip + migration fixture pass; FakeMicrophone capture produces a file; shell scene matches metrics |
| **W3** | U09, U10, U12, U13 (**+U05, mandatory**) | library scene, sheet scene, console scene with fake mic, details scene all render and pass tree assertions |
| **W4** | U11, U14 | chord lane renders and is draggable; key map scripted end-to-end |
| **W5** | U15 | full scene suite + release build on a clean account |

**Why these waves.** W1 has no shared types. W2 needs domain types and theme tokens. W3 needs the store, the
audio backend and the shell. W4 needs the sheet (for chord anchors) and every surface (for menus). U05 can slot
into W2 or W3 without touching the console, because it swaps a backend behind `capture::Backend`.

---

## Phase 0 contracts (what makes parallelism safe)

`U00` commits these signatures as stubs. Units fill bodies; **signatures do not change without the orchestrator**.

```rust
// app.rs — the only struct units add fields to via their own types
pub struct AppState {
    pub library: crate::ui::library::Library,
    pub doc: crate::ui::sheet::SheetDoc,
    pub chords: crate::ui::chords::ChordUi,
    pub console: crate::ui::console::Console,
    pub details: crate::ui::details::DetailsUi,
    pub audio: crate::audio::AudioState,
    pub overlays: crate::ui::overlays::Overlays,
    pub save: crate::ui::save::SaveMachine,
    pub error: Option<crate::app::AppError>,
    pub focus: crate::app::FocusMemory,
}
impl Default for AppState { /* each module's Default */ }

// actions.rs — the surface menus, keys and buttons call; bodies delegate to modules
pub fn new_song(s: &mut AppState, tx: &mut Tx);
pub fn save_now(s: &mut AppState, tx: &mut Tx);
pub fn export_lyrics(s: &mut AppState, tx: &mut Tx);
pub fn toggle_record(s: &mut AppState, tx: &mut Tx);
pub fn toggle_focus_mode(s: &mut AppState, tx: &mut Tx);
pub fn toggle_playback(s: &mut AppState, tx: &mut Tx);
pub fn stop_playback(s: &mut AppState, tx: &mut Tx);
pub fn add_chord(s: &mut AppState, tx: &mut Tx);
pub fn find_in_library(s: &mut AppState, tx: &mut Tx);

// main.rs — scenes every unit extends by writing a fn in its own module
pub const SCENES: &[(&str, fn(&mut AppState))] = &[
    ("empty", …), ("library", …), ("sheet", …), ("chords", …),
    ("console-armed", …), ("console-recording", …), ("console-review", …),
    ("details", …), ("chord-lane-spike", …),
];
```

Each module ships `pub fn scene_x(s: &mut AppState)` and its own `Default`. Scene builders may use
`FakeMicrophone` and a fixture song seeded from `src/domain/fixtures.rs` (U02).

### File ownership rules

1. A unit writes only inside its owned paths.
2. A needed change elsewhere → report to the orchestrator with the exact diff; do not edit.
3. `src/app.rs`, `src/main.rs`, `src/actions.rs`, `src/ui/mod.rs` are Phase-0 files. Only the orchestrator edits
   them, in a merge commit.
4. Tests live beside their module (`src/domain/tests.rs`), never in a shared test file.

---

## Integration checkpoints

**CP1 — W0.** Headless shell + scenes + CI skeleton. Artifact: `out/shell.png`, `out/shell.json`.

**CP2 — W2.** Domain + store + audio + shell compile together; `cargo test` green; a fixture song round-trips
through `song.json`; a fake-mic recording produces a `.m4a` (or WAV under headless) and a peaks sidecar; the
migration imports a copy of the real SwiftData store and every song opens.

**CP3 — W3.** Every screen renders with real data from the store. Scripted: create song → type lyrics → add
section → record (fake mic) → review → save version → export. Tree assertions on row counts, labels, badges.

**CP4 — W4.** Chord lane interactive; full key map; menus; ⌘Z contextual routing; Space inert while typing.

**CP5 — W5.** A11y audit, perf budget, release build signed and notarized, parity deviation log complete, Swift
store untouched and backed up.

---

## Dispatch instructions for the orchestrator

1. Give each worker **the unit brief** + `00-charter.md`, `01-architecture.md`, `04-engineering-standards.md`,
   `05-verification-and-release.md`, and the matching research finding file.
2. State the owned paths explicitly and the rule that outside edits are reported, not made.
3. Require the worker to return: files changed, tests added, scene names added, screenshot/tree paths, known
   gaps, and anything it needed outside its paths.
4. After a wave: run the integration check yourself, merge, resolve contract drift, then dispatch the next wave.
5. Never dispatch `U11` before `U01` reports a verdict, and never dispatch `U14` before the surfaces it binds
   exist.
