# Demo Desk

A native macOS app for writing songs and recording rough takes, built in Rust on
[Rune](https://github.com/anomalyco/rune). One window combines a song library, a continuous lyric
and chord sheet, and a capture console. Trim edits create new takes that share the original audio
file, chords are character-anchored and transposable, and menu shortcuts can be rebound in Settings.

![Demo Desk workspace](docs/artifacts/app.png)

## Develop

Requires macOS 14 or newer, the Xcode command-line tools, and the Rust toolchain pinned in
`rust-toolchain.toml` (1.99.1 with rustfmt and clippy).

```sh
xcode-select --install
rustup toolchain install
cargo run --locked
```

`cargo run` is the fast UI loop, but a bare binary has no app bundle, usage string, or microphone.
To build and use the sandboxed app with microphone access:

```sh
scripts/release-mac.sh --local    # signed with your Apple Development identity
open "dist/Demo Desk.app"
```

See the [running guide](docs/running.md) for release signing, dry runs, and manual checks.

## Checks and headless tools

```sh
scripts/check-pins.sh Cargo.toml
cargo fmt --check
cargo clippy --all-targets --locked -- -D warnings
cargo test --locked
```

The crate is binary-only, so run a single test with:

```sh
cargo test --locked --bin demo-desk <filter> -- --nocapture
```

Headless tools for UI work and end-to-end checks:

```sh
cargo run --locked -- --snap out/smoke.png        # headless smoke capture
target/debug/demo-desk --list-scenes              # list registered scenes
scripts/screens.sh out                            # every scene → PNG + element tree (dark + light)
scripts/journey.sh out                            # scripted journey with the fake microphone
cargo test --release --locked -- --ignored --nocapture perf::tests   # opt-in perf checks
```

Scenes render deterministic states (`--scene`, `--theme`, `--scale`, `--size`, `--settle`, `--at`,
`--tree`). Prefer `--tree` assertions over pixel comparisons; add new visual states to `SCENES` in
`src/main.rs`. Headless runs take `RUNE_DIRS_ROOT` to isolate their data folder, and
`scripts/screens.sh` creates its own temporary roots. Never point tests or captures at the real
library.

## Code map

- `src/main.rs` — `AppSpec`, the `SCENES` registry, per-frame `poll`, lifecycle hooks, and the
  single-instance songs-directory lock.
- `src/ui/` — all Rune views (`ui::view` dispatches to `shell::view`): library, sheet, chord lane,
  capture console, settings, and overlays. Views are pure `fn(&AppState, &mut Cx) -> El`.
- `src/theme.rs`, `src/schemes.rs` — appearance resolution, theme kits/tokens, and color schemes.
- `src/domain/` — song documents, chord names and transposition, trim descriptors, export, naming.
- `src/store/` — all document and audio filesystem work (`song.json`, atomic writes, scanning,
  migration, session lock, preferences).
- `src/audio/` — capture, playback, waveform peaks, and the native macOS backend.
- `src/import/` — local Apple Vision screenshot OCR, sheet-markup parsing, and import drafts.
- `src/actions.rs`, `src/keys.rs`, `src/menus.rs`, `src/shortcuts.rs` — actions, key handling,
  native menus, and rebindable shortcuts.
- `src/journey.rs`, `tests/scripts/journey.json`, `tests/` — headless end-to-end journey and release
  script tests.

## Working in the repo

- **Keep the Rune pin consistent.** `rune`, `rune-kit`, and every `[patch.crates-io]` entry in
  `Cargo.toml` must use the same URL and `rev`; `scripts/check-pins.sh Cargo.toml` enforces it. Don't
  bump the pin unless it's a reviewed Rune update.
- **Keep lints clean.** `unsafe_code = "deny"` and Clippy's `unwrap_used`/`expect_used` warnings are
  promoted to errors in CI. Production code must not add `unwrap`/`expect`.
- **Keep I/O in `src/store`.** All document filesystem work lives there; view code never reads or
  writes `song.json` or take files. Writes are atomic (temp → fsync → rename → directory sync).
- **Route edits through autosave.** Edits mark the document dirty and a 1 s quiet debounce writes
  through the serial document worker. New document mutations go through `ui::sheet::on_edit` or
  `ui::save::mark_dirty`/`flush`, and blocking disk work stays off the UI thread.
- **Follow view conventions.** Resolve appearance through `ui::dark` and colors through theme
  kits/tokens, not `cx.system_dark()`. Keep interactive elements keyed with stable `.key(...)`
  values. `rune.toml` hot-patches only `src/ui/**/*.rs`, `src/theme.rs`, and `src/main.rs`.
- **Never modify the SwiftData source.** Migration copies a backup first and leaves the original
  untouched.

## Features

- **Library:** plain-folder songs, search, sections (add, duplicate, reorder), and recently deleted.
- **Sheet and chords:** continuous lyric/chord editing, character-anchored chord lane with inline
  and drag editing, key-aware transpose, capo/key/time/notes details, themes, and text scaling.
- **Capture console:** whole-song or per-section takes, countdown and metronome, non-destructive
  trim versions sharing one audio file, waveform playback, and missing-file handling.
- **Settings:** appearance and color schemes, lyric-edit behavior, recording defaults, rebindable
  shortcuts, recently deleted, and about.
- **Screenshot import:** local Apple Vision OCR with side-by-side review, editable sheet markup,
  and saving as a new song or appending to the current song.

## Docs

- [Running, scenes, and release packaging](docs/running.md)
- [Library and audio data formats](docs/data-format.md)
- [Lyric editing and chord placement](docs/lyric-editing.md)
- [Performance measurements](docs/perf.md)
- [Roadmap](docs/roadmap.md)
