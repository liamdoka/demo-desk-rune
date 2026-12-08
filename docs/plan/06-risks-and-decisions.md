# 06 — Risks and decisions

## 1. Risk register

| # | Risk | Likelihood | Impact | Mitigation | Owner |
|---|---|---|---|---|---|
| R1 | **Chord lane cannot be anchored accurately** on an editable field (keyed highlight rects wrong under IME/display transforms) | Medium | XL (weeks) | Spike **U01** before scheduling U11; three fallbacks in ADR-4 | U01/U11 |
| R2 | **Rune rev churn breaks the build** (pre-release, audio input path 6 days old) | High | M | One pinned rev; upgrade task with screen diff; keep Swift app shippable | Orchestrator |
| R3 | **Native capture bridge is more work than expected** (device selection + channel extraction + AAC writer) | Medium | L | **Decided: build it.** `U05` is mandatory before v1.0; copy open-source patterns (see `research/08-native-capture-bridge.md`); keep U04's backend behind the trait until it lands | U05 |
| R4 | **AAC encode not testable headlessly** (headless recorder writes WAV) | Certain | S | Thin encode path + one manual Mac check per release | U04 |
| R5 | **Migration corrupts or loses songs** | Low | XL (trust) | Read-only store access, backup first, atomic per-song writes, marker last, idempotency test, never delete original | U03 |
| R6 | **Text feel regressions** (typing latency, undo granularity, paste, IME) | Medium | L | Rune's editor already handles these; benchmark 1 MB paste; don't reimplement editing | U10 |
| R7 | **No release/notarization path in Rune** | Certain | M | Own `scripts/release-mac.sh`; start from Rune's dev script's plist keys | U15 |
| R8 | **Pixel baselines flake** across macOS versions/fonts | High | S | Gate on `--tree`; crop; pin bundled fonts; tolerance | U15 |
| R9 | **Parallel units drift from contracts** | Medium | M | Phase-0 stubs; outside edits reported; wave checkpoint merges | Orchestrator |
| R10 | **Feature creep from the stale spec** | Medium | M | Charter §4; retired list; review rejects resurrected features | Orchestrator |
| R11 | **App-level text size** requirement can't be met by system scaling (Rune reports 1.0) | Certain | S | In-app preference + `Kit::with_text_scale`; document deviation | U07 |
| R12 | **No trash API** → destructive delete could be permanent | Low | M | `trash` crate or `objc2` bridge; refcount before delete; confirm dialog | U03 |
| R13 | **Two apps diverge** during the port (Swift app still shipping) | Medium | M | Feature freeze on the Swift app after CP3; port tracks M9/M10 only | Owner |

## 2. The gating spike (U01)

**Question.** On a `text_input` with a proportional wrapped document, are `TextHighlight` rects — resolved with
`Cx::layout("chord-N")` — accurate enough to place a pill at the chord's character, under (a) plain text,
(b) scrolling, (c) soft-wrapped lines, (d) IME composition, (e) a selected range?

**Method.** A throwaway crate in `spike/chords/`:

1. One `TextEdit` with 200 lines of fixture lyrics, one chord every ~12 characters.
2. A keyed `TextHighlight` per chord, plus an `El::overline` marker.
3. A debug overlay that draws a 1×1 vertical marker at `cx.layout("chord-N")[0]` and at the value predicted by
   `Tx::text_line(byte)` + `rune::text::measure_lines`.
4. Headless captures: `--snap`, `--tree` at 3 scroll positions, an IME scene (`--script` with a `preedit`), and a
   selection scene.

**Verdicts.**

| Verdict | Meaning | Consequence |
|---|---|---|
| **A** | Rect matches the glyph within 1 pt in all five cases | Build the lane as designed (ADR-4). |
| **B** | Accurate except during composition | Skip highlights while `is_composing()`; pills hide during IME. Acceptable — no design change. |
| **C** | Inaccurate under wrap/scroll | Fall back to a **monospace-constrained lane**: measure x from `ascii_metrics`/`measure_lines` for the lyric line, and clamp the sheet to a fixed-pitch font in the lane's column space. Larger U11, still parity-ish. |
| **D** | Unusable | Fallback chain in ADR-4: inline pills (`Mark::Pill`) with the lane dropped; log as a product deviation. Requires a human decision. |

Write `docs/spike-chord-geometry.md` with captures and the verdict. **U11 does not start without it.**

Secondary spike in the same unit (cheap): confirm `line_widget` gaps do not break selection rects at the lane
boundary, and that pills inside the gap are hit-testable.

## 3. Locked decisions (2026-12-08)

All three open calls have been made by the owner. The rest of this package already reflects them; do not re-litigate.

### D1 — Device picker: **build the native bridge**

`U05` is **mandatory**, not optional. Full input picker with Stereo / Left / Right / Mix-to-mono, exactly as the
Swift app shipped it. Rune's `Recorder` cannot do this on macOS (non-default devices are rejected outright), so the
unit implements per-device capture with channel extraction and its own AAC writer behind U04's `Backend` trait.

- Keep U04's `Recorder` backend as the fallback path behind a feature flag until U05 is green on real hardware.
- **Find and copy open-source implementations** rather than inventing FFI: candidate patterns are collected in
  `research/08-native-capture-bridge.md` (device enumeration by UID, AudioQueue/HAL capture, `ExtAudioFile` AAC
  writing, hotplug listeners), with licenses checked.
- Do not ship v1.0 without it; the picker is a locked product decision.
- Extra acceptance: record on a non-default device, and Left/Right must produce audibly single-channel files.

### D2 — Blank lyric lines: **preserve**

Blank lines are kept in the document and in the export. This is a deliberate deviation from the current TextKit
codec (which drops them on save); record it in `docs/parity-deviations.md`, and test that pressing Return twice
survives save → reload → export. Chord offsets are per line, so this has no anchoring cost.

### D3 — Minimum macOS: **14.0**

`LSMinimumSystemVersion=14.0`. Test the universal build on a macOS 14 VM before release; do not promise 13.x. Rune's
dev script writes 13.0 but nobody has verified winit/wgpu/Metal on this stack below 14.

### D4 — Sandbox: **keep**

Keep App Sandbox. The app already ships sandboxed, `AppDirs` is sandbox-correct by construction, and the mic
entitlement (`com.apple.security.device.audio-input`) is well understood. Export needs
`files.user-selected.read-write`.

### Consequence for the plan

- `U05` is a required unit in W2–W3, with real-hardware acceptance.
- `U03`'s migration and `U05`'s writer both need one manual Mac check per release; neither is fully CI-coverable.
- No wave changes: U05 still depends on U04 and slots beside it.


## 4. Pre-release dependency policy

- Pin exactly one `dev` rev; record it in `Cargo.toml`, `README.md` and CI. `dev` is never rewritten.
- A rev bump is a task: grep the changelog for every symbol we use (`Recorder`, `AudioInputStream`, `TextEdit`,
  `TextHighlight`, `line_widget`, `SplitView`, `Sidebar`, `SortableList`, `MenuItem`, `AppDirs`, `Prefs`,
  `save_file`), rebuild, run the full screen suite, review the diff.
- Never bump mid-wave.
- Keep a `rune-compat.md` note of anything we had to work around, with the rev it applied to.
- If Rune removes or breaks something we depend on, prefer a thin app-side shim over forking; forking is a last
  resort and needs an owner.

## 5. Strategic framing

The main risk is not technical. It is committing a shipped, working macOS app to a two-week-old pre-release
framework. Two mitigations make this safe:

1. **The Swift app stays shippable** until CP4 (chord lane + keymap working). No feature freeze before CP3.
2. **The data is the asset.** `song.json` + `.m4a` is a plain, portable format. If the port stalls, the library is
   still readable — by the Swift app (via a small re-import) or by a future native app.

What the move buys: a single-language codebase an agent can drive end-to-end, headless verification on every
screen, cross-platform optionality, and a renderer/text stack we control. What it costs: ownership of the document
store, packaging, and two platform gaps (device capture, text scaling).

## 6. Open questions to resolve during the build

1. Does `Recorder` report a usable per-channel `Level`? If not, the meter must be computed from
   `AudioInputFeeder` samples in `U05`.
2. Does `Player`/`AudioClip` survive output-device unplug, or must we rebuild the player?
3. Do `line_widget` gaps shift `field_selection_rects` in a way that breaks drag selection across a lane?
4. Does `TextEdit`'s hash cost stay acceptable on a 1 MB sheet per frame (measure with `--trace`)?
5. Can menu items show dynamic titles ("Undo Set Chord") without rebuilding the whole menu every edit?
