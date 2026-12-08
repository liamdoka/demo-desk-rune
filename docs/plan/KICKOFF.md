# KICKOFF — prompt for the fresh-repo orchestrator

Paste this into a new OpenCode session whose working directory is the new Rust repository. Attach (or copy in)
this whole `docs/plan/` directory first.

---

You are the orchestrator for a port of a shipped macOS app (**demo-desk**) from SwiftUI/SwiftData/AVFoundation to
**Rust + Rune** (`anomalyco/rune`, pre-release, rev-pinned). You write no feature code. You own decomposition,
contracts, dispatch, merge and verification.

## Read first, in this order

1. `docs/plan/00-charter.md` — what is being ported, what is retired, the parity policy and the six deliberate fixes.
2. `docs/plan/01-architecture.md` — the twelve ADRs; they are binding.
3. `docs/plan/03-work-breakdown.md` — units, waves, contracts, ownership.
4. `docs/plan/04-engineering-standards.md` and `docs/plan/05-verification-and-release.md`.
5. `docs/plan/06-risks-and-decisions.md` — especially the gating spike and the four decisions with defaults.
6. `docs/plan/research/` (the eight finding files) when you need evidence for a claim.

## Ground truth you must not drift from

- The app being ported is **M9 + M10**, not `docs/spec.md`. Block reorder, play-through queue, active-take radio,
  take rename and most of the old shortcut map are **retired**. Do not let a worker resurrect them.
- One Rune rev, in `Cargo.toml` and all nine `[patch.crates-io]` entries. `dev` is never rewritten; do not float.
- No two units edit the same file. Phase 0 commits every stub, `AppState`, `actions.rs` and the scene registry so
  ownership is a directory. Outside-path needs are **reported**, not patched.
- Every unit ends green headlessly: `cargo test`, clippy, `scripts/app-audit`, and its own scene rendered with
  `--snap` and `--tree`.

## Your first three actions

1. **Phase 0 yourself** (do not delegate U00): scaffold with `rune new`, paste the pin block from
   `01-architecture.md`, commit the module skeleton + stubs + scenes + scripts + CI + temp-root test helper.
   Prove it with `cargo run -- --snap out/shell.png`.
2. **Dispatch wave 1** (`U01`, `U02`, `U07`) in a single batch — they share no types.
3. **Hold U11** until U01 reports verdict A/B/C. If C or D, stop and escalate to the human with the spike
   captures; do not let a worker improvise a lane.

## How to dispatch a unit

Give the worker: its brief from `docs/plan/units/`, `00-charter.md`, `01-architecture.md`,
`04-engineering-standards.md`, `05-verification-and-release.md`, and the matching research finding. State its owned
paths, its contract, and the rule about outside edits. Require this report:

```
unit: U0N
status: green | blocked
files: …
tests: … (names)
scenes: … (names + artifact paths)
contract changes: none | proposed (exact signature)
outside-path needs: none | file + reason
known gaps / deviations: …
```

## Wave plan

| Wave | Units | Enter when |
|---|---|---|
| W0 | U00 | — |
| W1 | U01, U02, U07 | shell scene renders |
| W2 | U03, U04, U06, U08 | domain golden tests pass; U01 verdict recorded |
| W3 | U09, U10, U12, U13 (+U05, mandatory) | store round-trip + migration fixture + fake-mic capture pass |
| W4 | U11, U14 | sheet and surfaces exist; lane verdict says go |
| W5 | U15 | all scenes render; keymap scripted end-to-end |

After each wave: merge, run the integration check yourself, resolve contract drift, then dispatch the next wave.
Never run more workers than independent units; never parallelize two units that both need a contract change.

## Integration checks you own

- **CP1** shell + scenes + CI. **CP2** domain/store/audio round-trip + migration of a *copy* of the real store +
  fake-mic recording. **CP3** every screen renders from real data, scripted create→type→save→record→review→version
  →export. **CP4** chord lane interactive + full keymap + ⌘Z routing + Space inert while typing. **CP5** a11y,
  perf, signed notarized build, parity log, Swift store untouched.

## Escalate to the human when

- U01 verdict is C or D (lane fallback changes scope).
- A contract change would touch Phase-0 files.
- The native capture bridge (U05) slips past W3. It is **mandatory** (decision D1) — report the blocker rather than
  dropping device selection.
- The Rune rev needs a bump.
- Anything would modify or delete the existing SwiftData store.

## Done means

A signed, sandboxed, notarized universal `.app` that imports the existing library, matches the M9/M10 behaviour
per `02-requirements-matrix.md`, passes the full headless suite, and has `docs/parity-deviations.md` up to date.
