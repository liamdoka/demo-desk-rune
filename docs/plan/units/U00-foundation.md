# U00 — Foundation & contracts

**Size** M · **Depends** — · **Owns** `Cargo.toml`, `rune.toml`, `rust-toolchain.toml`, `.cargo/config.toml`,
`src/main.rs`, `src/app.rs`, `src/actions.rs`, `src/ui/mod.rs`, `src/ui/scaffold.rs`, `src/copy.rs`,
`scripts/**`, `.github/workflows/**`, `testsupport/**`, `docs/parity-deviations.md`, `docs/research/**`

This unit is **done by the orchestrator**, not delegated. Everything after it assumes these files exist.

## Objective

A repo that compiles, renders a static three-pane shell headlessly, and defines every type and function signature
the later units will fill. Nothing here is feature work.

## Deliverables

1. **Pin.** `rune = { git = "https://github.com/anomalyco/rune", rev = "2db19d802aff21b57d92cd106f1931ff0ba22b4d",
   features = ["tooling", "native-file-dialog"] }`, plus all nine `[patch.crates-io]` entries at the same rev/URL
   (`winit`, `sctk-adwaita`, `parley_engine`, `wgpu-hal`, `naga`, `accesskit_windows`, `accesskit_macos`,
   `accesskit_atspi_common`, `accesskit_unix`). `rust-toolchain.toml` pins 1.99.1.
2. **Deps** for later units, declared now: `serde`, `serde_json`, `uuid` (v4+serde), `time` (serde, RFC3339),
   `rusqlite` (bundled, migration only), `trash`.
3. **Module skeleton.** Every file under `src/` listed in `01-architecture.md` exists with its public types,
   `Default`, and `pub fn view(..) -> El` returning an empty `col()`. `#![forbid(unsafe_code)]` at the root.
4. **`AppState`** exactly as in ADR-5, built from each module's `Default`.
5. **`actions.rs`** with the eight action functions from `03-work-breakdown.md`, bodies delegating to module
   functions that exist as stubs.
6. **`SCENES`** registry with the twelve scenes from `05-verification-and-release.md`; each builder is a stub in
   its owning module.
7. **`ui/scaffold.rs`** — the smoke scene: 232 / flexible / 440 panes with labels, a 52 pt bottom strip, correct
   background and hairline colours, so `--snap` proves layout, fonts and scenes before any real UI exists.
8. **`copy.rs`** — every user-facing string copied verbatim from the Swift app, one `const` each.
9. **`testsupport`** — `TempRoot` guard that sets `RUNE_DIRS_ROOT` per test, plus a fixture song loader.
10. **Scripts**: `scripts/screens.sh` (all scenes → PNG + tree, isolated dirs), `scripts/check-pins.sh`,
    `scripts/pixel_diff.py`, placeholder `scripts/release-mac.sh`.
11. **CI**: pin check, `cargo test --locked`, clippy `-D warnings`, fmt, screens + artifact upload.
12. **Docs**: `docs/parity-deviations.md` seeded with the six deliberate fixes and the two platform deviations
    (text scale, no native controls).

## Acceptance

- `cargo run -- --snap out/shell.png` produces a three-pane image.
- `--list-scenes` lists all twelve; every stub scene renders without panic.
- `cargo test`, `cargo clippy --all-targets -- -D warnings`, `cargo fmt --check` green.
- `scripts/check-pins.sh` passes and fails correctly when one rev is changed.
- No `unsafe_code` anywhere.

## Notes

- Do not write `theme.rs` beyond a stub; U07 owns it.
- Do not implement any action body; stubs must compile and no-op.
- The scaffold scene is temporary. U08 replaces it with the real shell and deletes `ui/scaffold.rs` in its own PR.
- Reference: finding `05-platform-persistence-build.md` for the pin block, `06-patterns-and-conventions.md` for the
  scaffold shape.
