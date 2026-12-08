# Rune port — orchestration package

Everything needed to port **demo-desk** (SwiftUI + SwiftData + AVFoundation, macOS) to **Rust + Rune**
(`anomalyco/rune`, pre-release, rev-pinned). Written to be handed to a fresh orchestration agent in a new
repository.

Research was done against Rune rev **`2db19d802aff21b57d92cd106f1931ff0ba22b4d`** (`dev`), with the full clone
read locally. Seven research units covered runtime/state, text, audio, kit/interaction, platform/persistence,
house conventions and the existing app.

---

## Read in this order

| Doc | What it settles |
|---|---|
| [`00-charter.md`](00-charter.md) | What "port" means here, what ships, what deliberately changes. **Read first.** |
| [`01-architecture.md`](01-architecture.md) | Crate layout, state model, data model, and the ADRs behind them. |
| [`02-requirements-matrix.md`](02-requirements-matrix.md) | Every shipped behaviour → Rune mechanism → verdict → owning unit. |
| [`03-work-breakdown.md`](03-work-breakdown.md) | Phases, dependency graph, file ownership, dispatch batches. |
| [`04-engineering-standards.md`](04-engineering-standards.md) | The rules every unit is reviewed against. |
| [`05-verification-and-release.md`](05-verification-and-release.md) | Scenes, headless checks, CI, signing/notarization, definition of done. |
| [`06-risks-and-decisions.md`](06-risks-and-decisions.md) | Risk register, the gating spike, fallbacks, pre-release policy. |
| [`units/`](units/) | One self-contained brief per unit. |
| [`KICKOFF.md`](KICKOFF.md) | The prompt to give the fresh-repo orchestrator. |

Deep research notes (one file per unit, with citations) are included in [`research/`](research/) — eight files,
~200 KB. Copy them into the new repo as `docs/research/`; they are the evidence base for every claim here.
Re-clone the Rune repo at the pinned rev when you need to check a `path:line` citation.

---

## The thesis in one paragraph

The port is not a UI rewrite in the scary sense. Rune's `rune-kit` already provides the window shell, source
list with inline rename and drag reorder, dialogs, popovers, radio groups, segmented controls, callouts, toasts
and a real text editor with undo and IME; `rune-media` already provides microphone capture to `.m4a`, device
enumeration, level metering, clip playback and non-destructive trim bounds. Roughly **80 % of this app maps to
named Rune components**. The genuinely custom work is concentrated in three places: (1) the **chord lane** —
chips anchored to lyric characters above a continuous sheet, (2) the **capture console state machine** with its
live waveform and trim review, and (3) **persistence** — Rune ships paths and a settings file, nothing else, so
we own the document store, crash safety and SwiftData migration. The plan is shaped so those three are isolated
units with contracts, not spread across the codebase.

---

## Prerequisites (do these before spawning workers)

1. **Toolchain.** This machine has `rustup` but **no installed toolchain**. `rustup toolchain install` (the
   repo's `rust-toolchain.toml` pins **1.99.1**), plus Xcode Command Line Tools for linking. No Xcode or Metal
   compiler is needed — Rune embeds its shader libraries.
2. **Pin Rune once.** One `rev` in `Cargo.toml` *and* all nine `[patch.crates-io]` entries at the same rev and
   URL. Cargo does not inherit patches from a dependency. Verify with `rune check --pins-only` or
   `scripts/check_rune_pins.py`.
3. **iCloud/backup of the current app's data** before any migration test. Migration reads
   `~/Library/Containers/liamdoka.demo-desk/Data/Library/Application Support/DemoDeskV2.store`; it must never
   delete or rewrite it.
4. **Decisions are locked** —
   [`06-risks-and-decisions.md`](06-risks-and-decisions.md#3-locked-decisions-2026-12-08): build the native capture
   bridge, preserve blank lines, macOS 14.0 floor, keep sandbox. Nothing blocks.

---

## First three actions

```sh
# 1. Scaffold (install the CLI once: cargo install --git https://github.com/anomalyco/rune --rev <pin> rune-cli)
rune new demo-desk-rune && cd demo-desk-rune
# 2. Paste the pin block from 01-architecture.md, then prove the toolchain
cargo run -- --snap out/shell.png        # a static three-pane shell must render headlessly
# 3. Run the gating spike (units/U01) before scheduling the chord lane
```

`out/shell.png` is the first real milestone: if the shell renders headlessly, the toolchain, pin, fonts and
scenes are all correct and every later unit can verify itself the same way.

---

## Non-negotiables for whoever orchestrates

- **Port the app on disk, not `docs/spec.md`.** The spec describes a retired v1. Block drag reorder,
  play-through queue, active-take radio and most of the old shortcut map no longer exist.
- **No two units edit the same file.** Phase 0 commits the full module skeleton, `AppState` and every scene
  stub, so ownership is a directory. If a unit needs a change outside its directory, it reports it to the
  orchestrator instead of editing.
- **Every unit ends green headlessly**: `cargo test`, `cargo clippy`, and its own scene rendered via `--snap` /
  `--tree`. A unit that only compiles is not done.
- **Never upgrade the Rune rev mid-phase.** Bumps are their own task with a screen-diff review.
- **Pre-release reality**: Rune has no releases, ~2 weeks of churn on the audio input path, and no notarizable
  bundler. Budget for patch work; keep the Swift app shippable until the port reaches feature parity.
