# Patterns & conventions from Rune's own codebases

Source: unit U6, Rune rev `2db19d80`. Citations are `path:line` inside the Rune clone.
Purpose: the house style our port must follow mechanically.

## Bottom line

- **Copy the scaffold, not the examples.** `rune new` emits the layout the tooling is built around: state +
  `AppSpec` + `main` in `src/main.rs`, all views in `src/view.rs` or `src/ui/**`, and `rune.toml`
  `[dev] patch = ["src/view.rs","src/ui/**/*.rs"]` so `rune dev` hot-patches only views
  (`crates/rune-cli/src/new.rs:221-246`).
- An app is `S` + `fn(&S, &mut Cx<S>) -> El` + queued `&mut S` handlers. `AppSpec` is defined in
  `crates/rune/src/tooling.rs:17-51`.
- File discipline is explicit and script-enforced: **800 soft / 1,500 hard non-test lines**, 1,000-line test
  files, folders 40 soft / 60 hard, `x_*.rs` families fold into `x/` (`AGENTS.md:40-43`;
  `scripts/file-size.sh`, `scripts/folder-shape.sh`).
- State is a plain owned struct. No `Rc<RefCell>`, no signals, no environment, no `@State`, no bindings
  (`PLAN.md:29`; `research/06-reactivity-animation.md:918`). Sub-views are free functions.
- Handlers close over **ids, never indices** — mandatory for virtualized lists
  (`crates/rune/src/el/virtual_rows.rs:77-80`).
- Modal/timed behaviour is an explicit `enum State` + `fn step(&mut State, Event) -> Effects` fenced by
  `Attempt` (`AGENTS.md:50-51`; `crates/rune-core/src/machine.rs:1-22`). Capture and autosave should each be
  one such machine.
- One `tok` module for theme. Small chrome uses `tok::theme(dark)`; kit components use `Kit::neutral(dark)`
  patched at `c.bg_accent`/`c.border_focus`; branded palettes use `Kit::from_palette(PaletteSeed{..})`.
- Motion never runs through views: `El::motion`/`transition`/`frame_motion` + spring tokens. 60–120 Hz data
  goes through `Live<T>`/`LiveText` and `poll` returns `false` (`examples/live-values/src/main.rs:82-90`).
- Perf is policed mechanically: `RUNE_COMMIT_BUDGET_MS=8`, debug runtime warnings, and the measured
  budgets in `docs/perf.md`.
- Headless is the primary loop: `AppSpec::scenes`, `--snap/--tree/--script/--trace`, and
  `Runtime::new(..).frame(dt).find(key).pointer_down/up`.
- **Doc drift to ignore:** `.child_if(..)`, `cx.state`, `ListSource`, `Model` **do not exist**. Use
  `.children(cond.then(|| el))`. `demo/**` is screenshots only — there is no OpenCode app source tree to study.
- Swift habits to unlearn: view-local state, per-frame rebuilds for animation, implicit sub-view diffing,
  environment reads, ambient undo.

## Rules for our codebase (follow in order; deviations need a comment)

### Layout and modules
1. One app crate, not a workspace; depend on `rune` only (`ARCHITECTURE.md:9`).
2. Start the binary with `#![forbid(unsafe_code)]` (`examples/todo/src/main.rs:5`).
3. State + `AppSpec` + `main` in `src/main.rs`; every view in `src/view.rs` or `src/ui/**` (hot-patch paths).
4. Split `ui/` by surface: `library`, `song`, `console`, `review`, `chords`, `chrome`.
5. Non-test files under 800 lines, 1,500 hard cap; move-then-grow (`AGENTS.md:40`).
6. Test files and inline test modules under 1,000 lines.
7. Fold `x_*.rs` families into `x/`; keep a folder under 40 source files.
8. Tests in a sibling `tests.rs` or `*_tests.rs`.
9. A feature owns its state, keys and registrations so it plugs in with one line (`AGENTS.md:44`).
10. Sorted `mod`/`pub use`; builder methods over breaking public struct literals.

### State and handlers
11. Plain struct owned by the runtime; no `Rc<RefCell>`, no signals (`PLAN.md:29`).
12. Provide `Default` or a named `init() -> S` so scenes/tests can build it.
13. Do **not** require `Clone` on state; clone handles only (`AppHandle`, `Player`, `Recorder`, `Image`).
14. Store widget state as explicit fields (`TextEdit`, `HashSet`, `Option<String>` for the open overlay).
15. View signature is exactly `fn(&S, &mut Cx<S>) -> El`.
16. Sub-views are free functions returning `El` — not methods, not traits.
17. Pass a small `Copy` `Paint` struct or `&Kit`, not six arguments.
18. Row handlers capture stable ids; an index is only a build-time position.
19. `.on_press_tx` only when the handler needs `Tx`; otherwise `.on_press`.
20. Reusable controls take accessor fns (`fn(&mut S) -> &mut T`) rather than holding a borrow.
21. Model every modal/timed flow as `enum State` + `step(&mut State, Event) -> Effects` with `Attempt`.
22. Land background results with `AppHandle::update_if` + an `Attempt`/seq fence.
23. `Latest<T>` for debounced latest-wins work; debounce in `init`, waker in `setup`.
24. Store the `Waker` in state for jobs created later.
25. Timers are events: store `Attempt` + due time, turn the effect into `Tx::wake_at`, feed it back in `poll`.

### Elements
26. Key every list row and everything a test/script must reach; scope app keys.
27. Conditional children: `.children(cond.then(|| el))` (no `child_if`).
28. Loops: reassign the builder variable, then `.child(item)`.
29. `format!("row-{id}")` for indexed rows; the domain id for stable rows.
30. Never mutate an `El` after handing it to a parent (builder consumes `self`).
31. Wrap expensive unchanged subtrees in `memo(id, version, ..)`; version = id + edit counter, never a document.
32. Above ~200 rows use `virtual_rows(..)` inside `.growth(..)` + `.scroll(..)`; never `virtualize` built rows.
33. `virtual_rows_version` when keys reorder in place; `_append_only` only for append growth.
34. Bound the scroll ancestor's height; `.min_h(0.0)` on intermediate flex columns.
35. `stick_bottom` only for logs; `.scroll_anchor()` to hold reading position.
36. Hover is a style (`.hover`), never state feeding the view.
37. Own text in `TextEdit`; render via `text_input`/`TextArea`; never mirror it in a `String`.
38. Field navigation/commit keys belong on the field (`on_input_key`, `on_submit`).
39. App keys via `AppSpec::on_key`/`El::on_key`; transport keys via `App::on_key_capture` **guarded by
    `tx.text_focused()`**.
40. `El::on_key_preview` for shortcuts that must win before focused controls.

### Theme and tokens
41. All colour/space/radius/type/motion tokens in one module; views never name hex or magic numbers.
42. Pick one base: `tok::theme(dark)` for hand chrome, `Kit::neutral(dark)` for kit components.
43. `dark` = explicit override else `cx.system_dark()`.
44. Patch accent into the Kit (`k.c.bg_accent`, `k.c.border_focus`) instead of forking components.
45. Cache `Theme`/`Kit` per `(dark, blend)` in `OnceLock`; never build per view.
46. Use shipped scales: `space::{S1,S2,S3,S6}`, `radius::{SM,MD,LG}`, `type_::{BODY,LABEL,SECTION,TITLE,MONO_CAPTION}`.
47. Branded palette: `Kit::from_palette(PaletteSeed{bg,fg,accent})` solves layers/contrast in OKLab.
48. Panic only for programmer errors (missing token), never user input.
49. Scale type with `Kit::with_text_scale`; **macOS system text size is fixed at 1.0** (`platform/text_scale.rs`).

### Motion and live data
50. Declare animation on the element; never step it in `poll`/handlers.
51. Use motion tokens (`SNAPPY`, `DEFAULT`, `POP`, `LEAD`, `REDUCED_FADE`), not raw durations.
52. `tx.instant()` when a change must land now (drag, scrub); `tx.animated()`/`tx.motion(..)` to animate.
53. Apply reduced motion explicitly (`cx.reduced_motion(setting || cx.system_reduced_motion())`).
54. 60–120 Hz values through `Live<T>`/`LiveText` + `live_*` bindings; `poll` returns false on those frames.
55. Smooth meters with `Live::smooth(Spring)` and cap the producer rate.
56. A wake loop must have an end condition; an idle window draws nothing.
57. `tx.time_scale` for speed settings instead of editing tokens.

### Performance
58. Never block the UI thread in `view`, `init`, a handler or `poll`: no fs, big JSON, `Command`, sockets, DB.
59. Autosave and audio sidecars on a worker; land via `update_if`.
60. Read sizes with `Cx::layout_size`/`layout_with`, not whole rects or `window_layout`.
61. `Tx::live_only()` in scroll/zoom/drag/layout handlers that only move `Live` values.
62. Bound every cache in entries and bytes; key image/waveform caches by path + size + mtime.
63. Keep `poll` cheap: drain a channel, compare a generation, return true only on visible change.
64. Run `scripts/screens.sh` with `RUNE_COMMIT_BUDGET_MS=8` before review.
65. Measure with `--profile perf`, paired alternating runs, medians, outliers kept.

### Verification
66. CLI loop: `rune new` → `rune dev` → `rune check` → `rune doctor`; one pinned rev everywhere.
67. Register an `AppSpec::scenes` entry for every visual/test state (`empty`, `error`, `recording`, `reviewing`).
68. Verify headlessly with `--list-scenes`, `--snap`, `--tree`, `--script`, `--trace`; `--at`/`--settle` for motion.
69. Tests: `Runtime::new(state, view, size, Env)`, `rt.frame(dt)`, `rt.find(key)`, `pointer_down/up`, `key(..)`.
70. Assert motion with `rt.presented(key)`, not only the end state.
71. Scripted input lives in `scripts/*.json`.
72. `App::headless_runtime` when the test needs menus, dialogs or clipboard.
73. For motion changes run `scripts/motion-audit` and fix the code, not the allowlist.

### Errors, logging, a11y
74. User-facing failures become state (`Option<ErrorKind>`) rendered as a `Callout` or inline text; never panic.
75. `MessageDialog` for pre-window/shutdown alerts; `Callout` for in-window banners.
76. `Result<_, String>` at boundaries; `eprintln!` for diagnostics.
77. Label every control; `.a11y_hidden()` on decoration; set `role`/`checked`/`range_value` explicitly.
78. Announce live changes with `Tx::announce(text, LiveRegion::..)`.
79. Test a11y through `rt.accessibility_tree()` by `author_id`, role and label.

## SwiftUI → Rune translation (condensed)

| Swift idiom | Rune equivalent | Caveat |
|---|---|---|
| `@State` | field on `S` + `on_press` | no view-local state; whole view re-runs unless memoized |
| `@Observable`/`@Environment` | plain field; pass `&S`/`Cx`/`Paint`/`&Kit` | no dependency graph; `Cx` carries runtime facts only |
| `@Query`/SwiftData | own store in `S` + `Latest`/`task::spawn` + `update_if` | no observation; refresh explicitly after writes |
| `List`/`ForEach`/`.onMove` | `virtual_rows` or `.children(iter.map(..))`; `SortableList` only if reorder returns | rows keyed; reorder retired in M9 |
| `TextField`/`TextEditor` | `TextEdit` + `text_input` / `rune_kit::TextArea` | don't mirror the text in a `String` |
| `.sheet`/`.popover`/`.alert` | `Dialog`/`Popover` pushed into `overlays: Vec<El>`; `MessageDialog` | presentation is a child + state |
| `.onKeyPress`/`.keyboardShortcut` | `on_key`/`on_key_preview`; `on_key_capture` + `text_focused()` | bare Space/Delete/Return must not be menu equivalents |
| `Commands`/`@FocusedValue` | `MenuItem::with_action(..).key_equivalent(..)` | menu closures **can** mutate `S` directly — the Swift trap has no analogue, still keep them one call into a shared action fn |
| `AVAudioPlayer` | `Player::audio` + `set_waker`; trim via `AudioClip` | `Player` has no trim window |
| `@FocusState` | `tx.focus(key, ring)`, `El::autofocus`, `tx.return_focus` | focus is runtime state addressed by key |
| `GeometryReader` | `Cx::layout_size`, `layout_with`, `Tx::read_layout` | never read a rect for one dimension |
| `.animation`/`withAnimation` | `El::motion`/`transition`/`frame_motion`, `tx.instant()` | animation is a property of the element |
| `DragGesture` | `El::on_drag(.. Phase::{Down,Move,Up})` | `tx.instant()` while following the hand |
| `Transferable`/`onDrop` | `El::on_drop_files`, `drag_out`, `DragItem` | payloads are explicit; inbound is paths |
| `@MainActor`/`Task {…}` | UI thread + `task::spawn`/`serve` + `AppHandle` | state is not `Send`; move data, not state |
| `.task`/`onAppear` | `AppSpec::setup`, `App::on_ready`, `El::on_mount` | `setup` re-runs on hot patch |
| `UndoManager` | `TextEdit` bounded undo; model undo is ours | no ambient undo |

## Gaps found by this unit

- **No `NSLayoutManager` equivalent** → chord lane is the XL risk (see U2).
- **macOS system text size fixed at 1.0** → requirement 8 is partial; offer an in-app scale.
- **`Player` has no in/out points** → use `AudioClip`/`AudioClipPlayer` for trimmed playback.
- **Recording duration** is the recorder's; read from the file after finalize.
- **No fs helper** → atomic writes, `.part` sweep, collision-safe names are ours, inside `store/` only.
- **`tok::Theme` vs `Kit` alpha semantics differ** — don't mix `tok` colours into `Kit` components.
- **Pre-release churn**: `MessageDialog`, `VirtualItems`, `DatePicker` are days old; pin and expect work per bump.
- **No test temp-root helper** → port `TestStore.withTempRoot` first and serialize file/audio suites.

## Open questions worth spiking

Per-glyph rects from `TextArea` synchronously? Can `LineFill`/`overline` carry a hit-tested, draggable chip or
only paint? Per-channel levels from `Recorder` (only mixed `Level{peak_db,rms_db}`)? `Player` device-unplug
behaviour? Multi-document store pattern? Dynamic Undo/Redo menu titles? Virtualized reorder with mixed heights?
