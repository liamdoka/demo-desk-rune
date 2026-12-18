# AGENTS.md

## Runtime and layout

- macOS-only Rust app (edition 2024, toolchain pinned in `rust-toolchain.toml` to 1.99.1). The crate is **binary-only** (`demo-desk`), with no library target.
- Built on a pinned pre-release Rune. The `rune`/`rune-kit` dependencies and all five `[patch.crates-io]` entries in `Cargo.toml` must use the same URL and `rev`. Do not bump the pin unless the task is explicitly a reviewed Rune update; `scripts/check-pins.sh Cargo.toml` enforces it.
- `src/main.rs` is the entrypoint: `AppSpec`, the `SCENES` registry, per-frame `poll`, lifecycle hooks and the single-instance songs-directory lock. `src/ui` is all Rune views; `ui::view` dispatches to `shell::view`.
- The old `docs/plan` ADR/unit briefs were removed. Code comments still cite ADR/U numbers; the live docs are `README.md`, `docs/roadmap.md`, `docs/running.md`, `docs/data-format.md`, `docs/lyric-editing.md`, `docs/perf.md`.

## Working agreements

- Small adjustments — under 200 changed lines — may be committed, raised as a PR, and merged without asking first. Larger changes still get a PR, but wait for an explicit go-ahead before merging. Include the verification actually run (fmt/clippy/test/screens) in the PR body.

## Commands

```sh
cargo fmt --check
cargo clippy --all-targets --locked -- -D warnings
cargo test --locked
cargo run --locked                         # windowed app
cargo run -- --snap out/smoke.png          # headless smoke capture
```

- Single test: `cargo test --bin demo-desk <filter> -- --nocapture`. There is no `--lib`.
- CI order is pins → fmt → clippy → test → build; `ci/ci.yml` is a template, not an active workflow. Copy it to `.github/workflows/ci.yml` only when the repo token has `workflow` scope.
- `scripts/screens.sh out` renders every registered scene to PNG + element tree, in both appearances. It respects `BIN`; prefer `--tree` assertions over pixel comparisons.
- `scripts/journey.sh out` runs the headless end-to-end journey with the fake microphone. It builds `--no-default-features` and **hardcodes `target/debug/demo-desk`**, ignoring `CARGO_TARGET_DIR` and `BIN`; run it with the default target or make a symlink if using a private target.
- Performance checks are opt-in: `cargo test --release -- --ignored --nocapture perf::tests`. The 2,000-line stress sheet and 1 MB paste are deliberately expensive; normal sheets are the real target.
- Release: `VERSION=… BUILD=… scripts/release-mac.sh --dry-run` needs no credentials. `--local` builds a signed sandboxed app with microphone access; a bare `cargo run` binary has no bundle, usage string, or microphone.

## Isolation and persistence

- Never touch the real library or SwiftData store. Tests use `TempRoot` plus an injected `Store` (usually `Store::with_root`); no test may call the default production store.
- For headless runs, set a private `RUNE_DIRS_ROOT`. The app locks `<songs>/.demo-desk.lock`; use a different root for every side-by-side instance or parallel script run. `scripts/screens.sh` creates its own temporary roots.
- All document filesystem work belongs in `src/store`; do not read/write `song.json` or take files from view code. Writes are atomic (temp → fsync → rename → directory sync).
- Autosave is real: edits mark the document dirty and a 1-second quiet debounce writes a snapshot through the serial document worker. New document mutations must go through `ui::sheet::on_edit` or `ui::save::mark_dirty`/`flush`; close, quit, sleep and blur already flush. Keep blocking disk work off the UI thread.
- The SwiftData source is read-only. Migration copies a backup first and never modifies or deletes the source; do not add code that rewrites it.

## Data/sheet invariants

- `song.json` schema is 2. `Song.lines` is a flat list; `Line.section: Option<SectionMark>` marks the line that starts a section. The first line must carry a mark; an empty section is one marked empty line. v1 container documents convert in memory on read; future schemas are refused.
- `Chord.at` is a **UTF-8 byte** offset into `Line.lyrics`. Multiple distinct chords may share an offset and must stay in stable order; only exact (offset, case-insensitive name) duplicates are normalized away. Do not reintroduce offset-keyed `BTreeMap` last-wins storage.
- Take `section: None` means the take covers the entire song. Take tags and shared audio paths are normalized in `src/domain`; never recompute a stored take path.
- Lints are part of the contract: `unsafe_code = "deny"`; Clippy `unwrap_used`/`expect_used` are warnings and CI promotes all warnings to errors. Production code must not add `unwrap`/`expect`; tests have a `cfg(test)` allowance.

## UI conventions

- Views are pure `fn(&AppState, &mut Cx) -> El` functions; state changes belong in handlers/actions, not during view construction.
- Resolve appearance through `ui::dark(s, cx)` and colors through `theme` kits/tokens. Calling `cx.system_dark()` directly bypasses the app's Light/Dark override.
- Keep interactive/view elements keyed with stable `.key(...)` values: headless tests, scene trees and accessibility tests address elements by key. New visual states also need an entry in `SCENES` in `src/main.rs`.
- `rune.toml` hot-patches only `src/ui/**/*.rs`, `src/theme.rs` and `src/main.rs`; keep view code in those paths if `rune dev` reload matters.
- The chord lane is character-anchored geometry. If you change chord placement/layout, favor existing helpers (`chip_x`, `painted_rects`, `cluster_offset`, `is_placement_free`) and preserve single-chord geometry.

## Testing and visual QA

- `cargo test --locked` runs module tests, the headless journey (`src/journey.rs`) and release-script tests (`tests/release_script.rs`); it ignores the perf measurements and the real-store migration test.
- Prefer real headless entrypoints (`Runtime`, key/pointer events, `Store` fixtures) over calling private helpers. `TempRoot` keeps tests isolated and deletes its directory on drop.
- After UI changes, run `scripts/screens.sh` (or at least the affected scenes) and inspect the generated element tree. `--settle` finishes springs; `--at 2.0` handles timed states. Scene captures go to ignored `out/`.
- Do not commit `target/`, `out/`, `dist/`, or `.part` artifacts; they are intentionally ignored.
