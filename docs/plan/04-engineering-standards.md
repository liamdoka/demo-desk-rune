# 04 — Engineering standards

Rune's own house rules, adapted. Every unit is reviewed against this list; a deviation needs a one-line comment
and an entry in `docs/parity-deviations.md` if it is user-visible.

## Layout

1. One binary crate. Depend on `rune`; it re-exports the stack. No workspace, no sub-crates.
2. `#![forbid(unsafe_code)]` at the crate root. The one exception is `src/audio/native/**` (U05), which must wrap
   its FFI in a `#![allow(unsafe_code)]` module with a safety comment per block.
3. State, `AppSpec`, scenes and menus in `main.rs`; all views under `src/ui/**` so `rune dev` hot-patches them.
4. One module per visible surface. Files under 800 lines, 1,500 hard cap; tests under 1,000.
5. Tests live beside their module (`src/domain/tests.rs`), never in a shared file.
6. A feature owns its state, keys and scene, so it plugs in with one line in `main.rs`.

## State and handlers

7. Plain owned struct, no `Rc<RefCell>`, no signals, no globals (except `OnceLock` for theme caches).
8. State is not `Clone`. Clone handles only (`AppHandle`, `Player`, `Recorder`, `Image`).
9. Selection lives in **one** place and is an enum, so list, sheet and console cannot disagree.
10. Row handlers capture **ids**, never indices.
11. Sub-views are free functions returning `El`; never methods on `AppState`.
12. Pass a small `Copy` `Paint`/`&Kit`, not six arguments.
13. Modal or timed behaviour is `enum` + `step(&mut State, Event) -> Effects` fenced by `Attempt`. No boolean
    clusters, no `Option<Instant>` bags. Applies to capture, autosave and any future job.
14. Background results land through `AppHandle::update_if` with a generation fence; a late result never clobbers
    newer state.
15. Debounced work uses `Latest<T>` (latest-wins) or a keyed `WakeKey`; never a bare sleep loop.
16. Timers are events: store the due time, arm `wake_at`, handle it in `poll`.

## Elements and interaction

17. Key every list row and everything a script or test must reach: `song-{id}`, `section-{id}`, `take-{id}`,
    `chord-{line}-{i}`, `record-key`, `lyrics`.
18. Conditional children: `.children(cond.then(|| el))`. There is no `child_if`.
19. Loops reassign the builder variable; never build a `Vec<El>` you then discard.
20. Never mutate an `El` after handing it to a parent.
21. `memo(id, version, ..)` around the sheet and long lists; version = `(doc_id, edit_counter)`, never the text.
22. Above ~200 rows use `virtual_rows` inside `.growth(..)` + `.scroll(..)`; never `virtualize` pre-built rows.
23. Bound every scroll ancestor's height; `.min_h(0.0)` on intermediate flex columns.
24. Hover is a style, not state.
25. Text is owned by `TextEdit`; never mirror it into a separate `String` for rendering.
26. Field-local keys belong on the field (`on_input_key`, `on_submit`).
27. App-level bare keys go through `App::on_key_capture` and start with
    `if tx.text_focused() { return false; }`.
28. ⌘-combos live in the native menu with `key_equivalent`; bare Space/Delete/Return never do.
29. Drags call `tx.instant()` while following the pointer; no per-move view commits beyond the model change.

## Theme and motion

30. Every colour, size, radius, font and duration comes from `theme.rs`. Views name tokens, never hex or magic
    numbers. The Swift metric constants (232, 440, 92, 132, 17, 22, …) live in `theme::metrics`.
31. Start from `Kit::neutral(dark)`; patch accent/focus; do not use `from_palette`.
32. `dark` = explicit preference else `cx.system_dark()`; never infer from the wallpaper or a cached bool.
33. Cache `Kit` per `(dark, contrast, text_scale)` in `OnceLock`.
34. Section colours come only from `theme::section_color`; no second palette (carry over the M10 rule).
35. Animation is declared on the element (`motion`/`transition`/`frame_motion`), never stepped in `poll`.
36. Use motion tokens (`SNAPPY`, `DEFAULT`, `POP`, `LEAD`); one-off curves need a named helper.
37. Reduced motion is honoured explicitly; travel/scale snap, opacity fades.
38. 60–120 Hz values go through `Live<T>`/`LiveText`/`LiveShape`; `poll` returns `false` on those frames.

## Performance

39. No filesystem, decode, `Command` or network work in `view`, `init`, handlers or `poll`. Workers only.
40. `poll` is cheap: drain a channel, compare a generation, return `true` only on a visible change.
41. `Tx::live_only()` in scroll/zoom/drag/layout handlers that only move `Live` values.
42. Read sizes with `Cx::layout_size`, not whole rects; `window_layout` re-runs on scroll.
43. Caches are bounded in entries and bytes, keyed by path + size + mtime.
44. Check the perf budgets in [`perf.md`](../perf.md) before review;
    `RUNE_COMMIT_BUDGET_MS=8` during development.

## Domain purity

45. `src/domain/**` has no `std::fs`, no `SystemTime::now`, no `rune` UI types. Time is injected.
46. Every rule that existed in Swift is ported with a test that names the original behaviour:
    `next_title_is_count_based`, `take_number_never_reuses_a_gap`, `trim_backs_off_start_first`,
    `main_take_falls_back_to_earliest`, `export_appends_notes_once`.
47. Chord offsets are **UTF-8 bytes** in Rust. Conversion from UTF-16 happens once, in the migration, with a
    property test over emoji and combining marks.
48. `rebase` has golden tests: insert before/after, delete the chorded character, paste over a range, replace the
    whole line, undo (rebase is deterministic, so undo is just the previous document).
49. Naming uses the *count* of that type (`count+1`); take numbers use `max+1`. Both are deliberately different.

## Persistence

50. Only `src/store/**` may call `std::fs` for documents. Audio modules use `store::paths` helpers.
51. Writes are temp → `flush` → `sync_all` → `rename` → directory `sync`. Never write in place.
52. Every document carries `schema: u32`; a schema bump needs a converter and a fixture.
53. The migration never modifies or deletes the SwiftData store. It backs up `store{,-wal,-shm}` first and writes
    a marker only after every song has been written atomically.
54. `RUNE_DIRS_ROOT` is the only way tests touch the filesystem; no test writes to the real container.
55. No test relies on global mutable roots; each test gets its own temp dir (replace the old
    `TestStore.withTempRoot` lock).

## Verification

56. Every unit registers at least one scene in `SCENES`, and the scene reproduces the real state, not a toy.
57. Every unit ships a `--tree` assertion or headless interaction test for its primary flow.
58. `cargo test`, `cargo clippy --all-targets -- -D warnings`, and `cargo fmt --check` must be clean.
59. A unit that changes a metric updates the golden screenshot crop in the same PR.
60. No `unwrap()`/`expect()` on user input or IO; return `Result<_, AppError>` and surface it as state.

## Copy and parity

61. User-facing strings are copied verbatim from the Swift app (`Microphone blocked — Enable in System Settings >
    Privacy to record.`). They live in one `copy.rs` so a copy audit is possible.
62. Any visible difference from the Swift app is recorded in `docs/parity-deviations.md` with: what changed, why,
    and which unit.
63. Retired features are not resurrected "because the spec says so". `docs/spec.md` is history.
64. Menu item titles, shortcut glyphs and dialog wording match the shipped app.

## Review checklist (paste into every PR)

- [ ] Only owned paths touched, or outside changes reported to the orchestrator.
- [ ] Handlers capture ids; keys present on rows.
- [ ] No `std::fs`/decode in `view`/`poll`/handlers.
- [ ] New visual state has a scene + `--snap` + `--tree` check.
- [ ] Pure rules have tests named after the behaviour.
- [ ] Theme tokens only; no raw colours or magic numbers.
- [ ] Keyboard path added for every new action, and it is inert while typing.
- [ ] A11y: role + label on every new interactive element; decorative art hidden.
- [ ] Parity deviation logged if user-visible.
