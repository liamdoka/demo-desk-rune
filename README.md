# Demo Desk — Rune

Rust port of **demo-desk**, a native macOS music rough-draft app for singer-songwriters. One window: song library,
one continuous lyric/chord sheet, and a capture console that records takes, trims them non-destructively, and keeps
versions sharing a single audio file.

The port targets [Rune](https://github.com/anomalyco/rune) (Anomaly's GPU-rendered Rust UI framework) and replaces a
SwiftUI + SwiftData + AVFoundation app of ~6.6k lines.

> **Status: feature-complete for v1.0.0-rune.** Library, sheet, chord lane, console, details,
> native capture, menus/keys, accessibility and performance are landed; release packaging is
> implemented and dry-run clean, with signing/notarization pending credentials.
> `cargo test`: 378 passed (plus 5 ignored: four release-only perf measurements and the real-store
> migration check). `--list-scenes` reports 35 scenes.
> Follow-up audit tracker: [#63](https://github.com/liamdoka/demo-desk-rune/issues/63).
>
> Start with [`docs/running.md`](docs/running.md); the data contract is
> [`docs/data-format.md`](docs/data-format.md); measured budgets are in
> [`docs/perf.md`](docs/perf.md).

![app](docs/artifacts/app.png)

## Start here

1. Read [`docs/plan/README.md`](docs/plan/README.md) — the package index and the thesis.
2. Read [`docs/plan/00-charter.md`](docs/plan/00-charter.md) — what is being ported, what is deliberately retired,
   and the parity policy. **The old `spec.md` is not the target; the shipped M9/M10 app is.**
3. Read [`docs/plan/01-architecture.md`](docs/plan/01-architecture.md) — twelve binding ADRs.
4. Pick your issue. Each issue inlines its full unit brief; `docs/plan/units/` is the same content.

## Prerequisites

```sh
rustup toolchain install          # 1.99.1, per rust-toolchain.toml
xcode-select --install
```

Rune is pre-release and pinned by revision. One `rev` in `Cargo.toml` **and** all nine `[patch.crates-io]` entries at
the same rev — Cargo does not inherit patches from a dependency. The exact block is in
[`docs/plan/01-architecture.md`](docs/plan/01-architecture.md) ADR-12 and U00's brief.

## Repository map

```
docs/plan/        the porting package: charter, architecture, work breakdown, standards, risks
docs/plan/units/  one self-contained brief per unit (16)
docs/plan/research/  evidence base: seven research findings + the native capture bridge study
```

Application code lands in `src/` as units are completed. `scripts/` and `.github/workflows/` are created by U00.

## How work is organized

Sixteen units in six waves (`docs/plan/03-work-breakdown.md`). Each unit:

- owns a directory and never edits another unit's files;
- ends green headlessly — `cargo test`, `cargo clippy`, plus a `--snap` screenshot and a `--tree` dump of its scene;
- logs any visible difference from the Swift app in `docs/parity-deviations.md`.

Phase 0 commits every module stub, `AppState`, `actions.rs` and the scene registry, so parallel workers never collide.

## Decisions already locked

- Full input picker and all four channel modes — the native capture bridge (U05) is **mandatory**.
- Blank lyric lines are preserved (the Swift codec dropped them).
- Minimum macOS **14.0**, App Sandbox kept.

## Non-negotiables

- Port the shipped app, not the retired spec. No block reorder, no play-through queue, no active-take radio.
- Keep the SwiftData store untouched: the migration reads a copy and never deletes the original.
- One pinned Rune rev; upgrades are their own reviewed task.
