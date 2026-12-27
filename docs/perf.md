# Performance

Measured 2026-12-08 on an Apple-silicon Mac, `cargo test --release -- --ignored --nocapture
perf::tests`, macOS 26.5. Numbers are one sample each; the tests are the repeatable method, so a
future change can be compared like for like.

| Case | Measured | Budget | Verdict |
|---|---|---|---|
| Typing, shipped 6-line sheet (keystroke + repaint) | **0.38 ms** mean, 0.43 ms p95 | < 16 ms (one frame) | pass |
| Typing, 2 000-line stress sheet | **104 ms** mean, 103 ms p95 | < 16 ms aspirational | **over** — see below |
| 1 MB paste (model + rebase) | **1.0 ms** | < 50 ms | pass |
| 1 MB paste (first painted frame) | **2.1 s** | one-off | **over** — see below |
| Cold start, 50-song sidebar, first frame | **27 ms** | < 1 s | pass |
| Idle `poll` | `false`, `wake_deadline() == None` | must be false | pass |
| Scene suite, `RUNE_COMMIT_BUDGET_MS=8` | 20 warnings / 19 scenes (registry now 34) | review | see below |

## What each test does

- `typing_latency_on_the_shipped_four_section_sheet` and
  `typing_latency_on_a_2000_line_sheet`: open the fixture in the real shell, focus `lyrics`, warm the
  glyph cache with five keystrokes, then time 40 `Key::Text("o")` + frame pairs. The stress fixture
  is `fixtures::long_song`: 50 sections × 40 lines = 2 000 lines.
- `one_megabyte_paste_on_a_2000_line_sheet`: insert 1.2 MB at the start of the document through
  `TextEdit::insert` + `sheet::on_edit`, timing the model/rebase separately from the first frame.
- `cold_start_with_a_fifty_song_library`: build the 50-row projection plus the normal song, then time
  `Runtime::new` + the first painted frame. Disk scan time is not included (it is a worker).
- `idle_poll_returns_false_and_arms_no_wake` is a normal test (not ignored): with nothing recording,
  playing or dirty, `save::poll` and `console::app_poll` return `false` and `wake_deadline()` is
  `None`, so the window sleeps instead of spinning.

## The 2 000-line stress fixture

The sheet builds one element per paragraph (`line_widget` gaps), one highlight per chord and the
whole document's text layout every frame. That is fine for real songs (≤ ~80 lines, 0.38 ms per
keystroke and a 36 ms first scene frame) but the 2 000-line fixture takes ~104 ms per keystroke and
~7.2 s for its first view build. `sheet-long` is a benchmark scene for this case.

The 1 MB paste is the same class of limit: the model and chord rebase are ~1 ms, but laying out a
1.2 MB single paragraph once costs ~2.1 s. A paste that large is not a song, and the UI stays
responsive afterwards.

A 2026-12-10 re-run on the current development machine measured **185.65 ms** mean / 189.13 ms p95
for the same 2 000-line fixture (shipped sheet 0.36 ms; 1 MB paste model/rebase 1.44 ms, first frame
3.48 s). The pre-change checkout measured the same ~185 ms here, so the flat-line section model did
not move this number; the earlier 104 ms sample is a faster/quieter run of the same test. The
`typing_latency_on_a_2000_line_sheet` budget remains unmet on this machine and is still the
`virtual_rows` follow-up.

A 2026-12-18 re-run after the #42 chord-lane overlay measured **0.48 ms** mean / 0.54 ms p95 on the
shipped six-line sheet and **96.21 ms** mean / 94.52 ms p95 on the 2 000-line stress sheet: the
overlay did not regress the documented long-sheet baseline.

A 2026-12-27 re-run on the Rune pin that adds wrap-aware `text_caret_geometry` and
`text_range_rects` (#9625) measured **0.49 ms** mean / 0.58 ms p95 on the shipped six-line sheet and
**29.29 ms** mean / 32.66 ms p95 on the 2 000-line stress sheet. The shipped sheet is unchanged; the
long-sheet fixture improved after the text/layout changes in the new Rune revision, and the cached
row geometry does not regress it.

## Commit budget

`RUNE_COMMIT_BUDGET_MS=8 scripts/screens.sh out` (or a manual loop over `--list-scenes`) produced
warnings for first-frame construction of every scene, plus the two expected `sheet-long` outliers:

- `sheet-long`: view 6 231 ms, layout 898 ms, then a 2 093 ms poll commit.
- Every other scene: first commit 30–50 ms (view + text layout), then at rest.
- Steady-state typing on a normal sheet is 0.38 ms, well inside 8 ms.

No `wake_after` loop exists when idle. The one visible perf-warn during the scripted journey is the
debug-only “on_press blocked ~20 ms” notice, caused by the journey deliberately running store writes
inline (no `AppHandle`); the shipped app always injects a handle and writes on a worker.

## Cache bounds

- Waveform peaks: `Peaks` caps at 12 000 buckets (~9 min at 44.1 kHz) and publishes at most 20 Hz;
  finished-take sidecars are decoded in 8 192-frame chunks and keyed by path + size + mtime.
- Theme kits: one cached kit per appearance (and `KitTheme`'s four-environment LRU in the shell).
- Text: Rune's own glyph/layout caches; no app-side text mirror.
