# 01 — Rune runtime, app model, state architecture, event and input model

Scope: `crates/rune-core`, `crates/rune/src/{app,runtime,el}`, `README.md`/`ARCHITECTURE.md`/`AGENTS.md`,
plus `examples/{todo,fetch,live-values,settings}` and the two `rune-kit` pieces an app of this shape
reuses (`shell::SplitView`, `sortable::SortableList`). Text-edit internals, audio, styling,
persistence and tooling are U2–U6; referenced only where the state model touches them.
All citations relative to `/private/var/folders/m1/vtmlmm6d4nnfg207mp1z0dr00000gn/T/opencode/rune-research/rune`.

## Bottom line

1. **One state struct, one view fn, no observation graph.** `fn view(&S, &mut Cx<S>) -> El` re-runs
   top-to-bottom on a commit; `S` is retained, the `El` tree is rebuilt each run
   (`crates/rune/README.md:101`, `ARCHITECTURE.md:88`). Split `S` for borrows, not for update
   granularity; granularity comes from `memo`/`region`/`virtual_rows`.
2. **`view` runs only when state or a layout read changed.** Animation frames, scroll, hover/press
   and `Live` publications redraw without `view` (`ARCHITECTURE.md:64`,
   `runtime/frame.rs:429-475`, `runtime/commit/relayout.rs:99-132`). This is the lever for autosave,
   the 10 Hz clock and the 60–120 Hz meter.
3. **Identity is the key path, not the struct.** `NodeId`s live per path in `tree.path_ids` and
   persist across commits (`runtime/commit/path.rs:71-83`, `runtime/commit/measure.rs:156,183-190`).
   Keyed rows keep id, springs, focus, scroll and hover across reorder; unkeyed children are `#index`
   and lose them. So: stable ids, `key(id)`, handlers capture ids not indices.
4. **All mutation is `&mut S` in a handler.** Handlers are queued and run at the top of a frame,
   before its commit (`el/handlers.rs:1`, `runtime/frame.rs:336-349`). `view` only gets `&S`.
5. **`Cx` = environment + declarations; `Tx` = per-event effects; `AppHandle` = cross-thread door.**
   `AppHandle::update/update_if` run on the UI thread in call order (`app/handle.rs:145-161`).
6. **A global bare key that is inert while typing exists** — the analogue of demo-desk's
   `firstResponder is NSText`: `App::on_key_capture` (or `AppSpec::on_key`) + `tx.text_focused()`
   (`crates/rune/README.md:224-253`, `app/options.rs:298-325`, `el/tx/keys.rs:158-170`).
   Capture is the only hook that sees a key *before* the field, so it is the one that *needs* the guard.
7. **Native menus carry typed actions over `S`**, dispatched through `AppHandle::update`
   (`native_menu/mod.rs:621-633`) — demo-desk's "menus must not read the environment" rule holds by
   construction. Bare-key equivalents still steal typing unless `.keys_first()` (`:285-292`).
8. **Timers are `poll` + `wake_at`/`wake_after`; no element timer API (MISSING).** Debounce by keeping
   the latest due time in state (`el/tx.rs:257-273,384-395`, `AGENTS.md:50-51`).
9. **Background work:** `Latest<T>` (debounced latest-wins, waker wakes `poll`) or
   `AppHandle::update_if` from your thread / `task::spawn` (`rune-core/src/latest.rs:16-35`,
   `task.rs:149-178`, `examples/fetch/src/lib.rs:78-91,119-148`). No file I/O on the UI thread
   (`AGENTS.md:64`).

## API inventory

### State & view

| Capability | API | Citation | Stability |
|---|---|---|---|
| Entry | `rune::run(AppSpec<S>)`, `App::run/try_run` | `tooling.rs:426-430`, `app/run.rs:43-70` | dev-stable |
| Spec | `AppSpec { title,size,init,view,scenes,fonts,families,setup,poll,on_key }` | `tooling.rs:17-51` | literal-built → new fields break apps (`AGENTS.md:46`) |
| Init state | `AppSpec::init: fn() -> S`; `App::init(impl FnOnce() -> S)` (capture a handle) | `tooling.rs:22`, `app/run.rs:6-11` | dev |
| Poll | `poll: fn(&mut S, f64 /*secs*/, &mut Tx) -> bool` | `tooling.rs:37-46` | stable |
| Invalidate | `Runtime::invalidate`, `AppHandle::update/update_if`, `Tx::request_poll` | `runtime/frame.rs:111-114`, `app/handle.rs:147-161`, `el/tx.rs:275-304` | dev |
| Memo | `memo(id, version, build)` | `memo.rs:430-442`, `:1-51` | dev |
| Region + tracked | `region(id, build)`, `region_with(id, inputs, b)`, `Tracked<T>` | `memo/region.rs:29-41`, `rune-core/src/tracked.rs:52-99` | new (top of CHANGELOG; `CHANGELOG.md:3442`) |
| Derived | `Derived<T>::get / get_or_compute(key, …)` | `rune-core/src/derived.rs:36-82` | dev |
| Virtual list | `El::virtual_rows(count, est, key, build)` | `el/virtual_rows.rs:104-113` | dev |
| Tests | `Runtime::new(state, view, size, Env)`, `rt.frame/update/key/pointer_*/find/state`, `App::headless_runtime` | `playground/testing.rs:26-108` | dev |

### `Cx` (needed by this app)

`system_dark`/`env` (`runtime/cx.rs:342,8-20`), `window_size` (`runtime/cx/window.rs:54`), `locale`
(`cx.rs:727`), `safe_area`/`keyboard_inset` (`:567,576`), `is_maximized`/`is_full_screen`
(`cx/window.rs:198`, `cx.rs:209`), `system_text_scale`/`system_increased_contrast`/`is_reduced_motion`
(`:626,606,743`), `scroll_bars` (`:733`), `a11y_active` (`:347`), `caret(key)` (`:789`),
`layout`/`layout_size` (`runtime/layout_read.rs`).
`Cx` also declares per-commit view defaults: `foreground`, `focus_ring`, `press_cursor`,
`press_on_return`, `keyboard_focus_only`, `web_focus`, `option_tab`, `tab_into_view`,
`focus_into_popovers`, `no_focus_rescue`, `zoom`, `time_scale` (`runtime/cx.rs:352-761`); they are
snapshotted after `view` returns (`ViewDefaults`, `cx.rs:22-53`).

### `Tx`

Input: `focused()`, `focused_path()`, `focus_within(k)`, `text_focused()` (`el/tx/keys.rs:132-199`);
`mods()`, `key_base()`, `physical_key()`, `key_repeat()`, `key_inferred()`, `key_fallback()`
(`:11-107`); `drag_*`, `press_point`, `button` (`el/tx.rs:108-128`).
Clock/timers: `clock()`, `scale()` (`:349-373`), `wake_after`, `wake_at`, keyed variants + `cancel_wake`
(`:257-273,384-395`, `el/tx/wake.rs:87-120`).
Focus: `focus(k, ring)`, `focus_when_shown`, `return_focus`, `blur` (`el/tx/focus.rs:39-79`).
Scroll: `scroll_into_view`, `scroll_into_view_in`, `scroll_center` (`el/tx/scroll.rs:112-136`).
Motion: `instant`, `animated`, `settle`, `motion`, `motion_curve` (`el/tx.rs:473-531`).
Commit suppression: `live_only`, `local_only` (`:397-454`). Scheduling: `request_poll`,
`request_urgent_frame`, `hold_frame` (`:300-347`).
Window: `window_key`, `window_maximized`, `set_title`, `minimize`, `toggle_maximized`, `quit`,
`close_window`, `set_represented_file`, `set_document_edited`, `announce`
(`el/tx/window.rs:76-545`). Key synthesis: `send_key(KeyEvent)` (`:162-168`). Haptics: `haptic`
(`haptics.rs:308`). `Tx` is `Clone + Default` and allocates only when a rare request is used
(`el/tx.rs:55-57,169-190`).

### Handlers

| Event | Signature | Timing | Citation |
|---|---|---|---|
| `on_press` / `on_press_tx` | `Fn(&mut S)` / `Fn(&mut S,&mut Tx)` | queued, pre-commit | `el/handlers.rs:22-38` |
| `on_double_press` | `Fn(&mut S)` | 2nd press in slop; 1st still fires | `:105-116` |
| `on_background_press` | `Fn(&mut S)` | pane/scrim; no button/focus | `:92-104` |
| `on_key` | `Fn(&mut S,&KeyEvent,&mut Tx)->bool` | bubbles innermost-first; **skipped while a field has focus** | `el/focus.rs:147-159` |
| `on_key_any` | `Fn(&KeyEvent,&mut Tx)->bool` | same, stateless | `:199-202` |
| `on_key_preview` | `Fn(&mut S,&KeyEvent,&mut Tx)->bool` | capture, outermost-first, **includes focused fields** | `:203-230` |
| `on_key_up` | as `on_key` | releases | `:250-267` |
| `on_drag` | `Fn(&mut S,&mut Drag,&mut Tx)` | Down/Move/Up; Move instant unless `tx.animated()`; check `cancelled()` | `el/handlers.rs:127-134` |
| `on_drag_start/end` | | drag-out sessions | `:292-299` |
| `on_layout(_tx)` | `Fn(&mut S,[f32;4])` (+Tx) | after layout | `el/layout_watch.rs:77-99` |
| `on_visible` | `Fn(&mut S,bool,&mut Tx)` | viewport visibility | `:247-270` |
| `on_mount` | `Fn(&mut S,&mut Tx)` | same-frame mount | `:296` |
| `on_focus_change` | `Fn(&mut S,bool,&mut Tx)` | focus/blur (closest to `on_blur`) | `el/focus.rs:542-576` |
| `on_focus_within_change` | same | `:focus-within` | `:596-630` |
| `on_hover_change` | `Fn(&mut S,bool,&mut Tx)` | | `el/layout/pointer.rs:235-243` |
| `on_escape` | `Fn(&mut S,&mut Tx)` | topmost surface, before a field's blur | `el/focus.rs:874` |

Text-field handlers (`on_edit`, `on_submit`, `on_input_change`, `on_input_key`, `on_input_selection`,
`on_paste`) are the state boundary for lyrics/chords: `el/text/selection.rs:588-603`,
`el/input.rs:617-729` (internals = U2).

### Focus

`focusable(true)` (`el/focus.rs:270-277`); Tab-only reach with `keyboard_focus_only`
(`:297-300`, `Cx::keyboard_focus_only` `runtime/cx.rs:522-561`); order = document order +
`tab_index(i32)` positive-first, `-1` skips (`:308-314`); macOS Tab policy
`App::tab_visits_controls` / `El::tab_always` (`app/options.rs:289-296`, `el/focus.rs:315-347`);
roving `focus_group`/`focus_follows`/`directional_focus` (`:382-418`); programmatic `tx.focus`/
`tx.focus_when_shown` (`el/tx/focus.rs:43-59`); trap `El::modal`/`modal_trap`/`modal_scope`
(`el/focus.rs:839-880,980`); restore `focus_return`/`tx.return_focus` (`:707-714`,
`el/tx/focus.rs:62-125`); initial `autofocus` (`:742-748`); default button
(`:641`, guarded by `focused_input().is_some()`, `runtime/input/focus/keys.rs:132-139`);
`press_on_return` (`:666`); query `tx.focused/focused_path/focus_within`.
There is no responder chain and no first-responder object: one window has one keyboard-focus *path*
(`kbd.focus`), addressed by key path (`ARCHITECTURE.md:102`, `runtime/input/keys.rs:14-58`).

### Async / live / lifecycle / menus

`task::{spawn, spawn_after, serve, sleep}` (`rune-core/src/task.rs:149-244`); `Waker = Arc<dyn Fn() +
Send + Sync>` (`rune-core/src/lib.rs:64-65`); `Latest<T>` (`latest.rs:244-433`); `Live<T>`
(`live.rs:307-393`), `LiveText` (`:69-101`), `LiveShape`/`LiveRev` (`:121-252`), bindings
`El::live_*` (`el.rs:599-697`).
Hooks: `setup` (`tooling.rs:33-36`), `on_ready` (`app/hooks.rs:625-642`), `on_close_request`
(`:252-255`), `on_close` (`:265-272`), `on_quit_request` (`app/quit_request.rs:25-34,70-110`),
`on_quit` (`:274-289`), `on_rest` (`:156-165`), `on_frame_drawn` (`app/observability.rs:76-79`),
`on_key_capture` (`app/options.rs:298-325`).
Windows: `WindowSpec::new(key, AppSpec)`, `run_windows`, `App::shared_window`
(`window/spec.rs:71-92`, `tooling.rs:432-437`, `app.rs:393-415`).
Menus: `App::menu_item`, `AppHandle::set_menu(items)` + `take_menu_errors`
(`native_menu/mod.rs:505-535`), `MenuItem::{new,with_action,submenu,separator,about}` (`:170-255`),
`menu/dock/after` (`:256-266`), `key_equivalent/keys_first/alternate` (`:267,285-299`),
`enabled/checked` (`:293-294`); OS-wide `App::global_shortcut` (`shortcuts/mod.rs:321-388`);
`Chord`/`Keybind` parse+match+label (`input/chord.rs:96-99,148-155,267-330`).

## How it works

### 1. The view cycle

One frame (`runtime/frame.rs:205-616`): advance clock (`:246-268`) → due wakes, `poll`, then queued
pointer/key/IME actions (`:274-349`) → **if** a commit is wanted, `commit` (`:436-475`,
`runtime/commit.rs:693-762`) → `step_motion` → build instances (`:573`, `ARCHITECTURE.md:81`).

```rust
// runtime/frame.rs:436-439
let besides = self.commit.dirty || self.commit.relayout || settling || (shifted && !defer_shift);
let other = ran || besides;                       // `ran` = a handler/poll changed state
if other || ran_layout || read_moved { ... commit_for(app, &tx, why) ... }
```

`commit_kind_with_blocker` (`runtime/commit/relayout.rs:99-132`) picks `Rebuild` (run view),
`Relayout` (viewport only: **view does not run**, `:155-171`) or `Remount` (virtual window only:
**view does not run**, `:173-179`). Its `unchanged` test (`:114-121`) is the exact "when does view
re-run" answer: state unchanged, no landing `Tx`, no layout read moved, same scale/window size/sRGB,
no a11y change, no hot patch, no panic, no exiting nodes. **Animation time, hover/press progress,
scroll offsets and `Live` values are deliberately not in that list** — they are retained scene tracks
stepped in `step_motion` (`ARCHITECTURE.md:64`). `Tx::live_only()` asserts this for a handler;
debug builds re-run the view a quarter second later and warn if its output differs
(`el/tx.rs:397-434`).

| Thing | Lifetime |
|---|---|
| `S` | window/app, survives close+reopen (`app.rs:5-8`) |
| `El` tree | one measurement (fresh each rebuild) |
| flattened `Vec<Node>` | replaced per commit; `memo` spans retained |
| `NodeId` | per path, kept in `tree.path_ids` (`measure.rs:156,183-190`) |
| scene tracks / springs / scroll / growth | keyed by `NodeId`, survive commits |
| focus, hover, press, selection | keyed by path (`measure.rs:170`) |
| `memo`/`region` | `El` + nodes + layout, invalidated by version/tracked reads (`memo.rs:9-51`) |
| `Live`/`LiveText` | outlive views and windows (`live.rs:1,307-312`) |

### 2. Keys, identity, diffing

Paths are `/`-joined segments; keyed child keeps its key, unkeyed is `#<index>`
(`commit/path.rs:1-7,71-83`). `measure.rs` resolves path→`NodeId` from the persistent table before
flattening (`flatten.rs:451-454`), so **reordering keyed siblings keeps node ids and therefore springs,
focus, scroll and hover**. Unkeyed siblings are matched positionally; Rune detects that and warns
(`commit/apply.rs:181-190`). Duplicate sibling keys are renamed `key#dup1…` and named once in debug
(`measure.rs:192-200`, `el.rs:705-713`). Keys may repeat across parents (paths differ) — hence
`scroll_into_view_in(scope, key)` (`el/tx/scroll.rs:115-120`).
Long lists: `virtual_rows` builds only the mounted window; the key closure is index→stable key and
handlers must capture ids (`el/virtual_rows.rs:49-80`). `memo(id, version, …)` caches a subtree, with
the explicit warning that handlers capture ids not indices, and anything else captured must be in
`version` (`memo.rs:9-22`).
There is no diff of `S`: the runtime infers change from the handler/poll return and from `Tracked`
reads inside regions. Plain fields are not observable; the whole view simply re-runs on a commit.

### 3. Handler timing / deferred mutation

Handlers are queued actions run inside the frame before the commit (`el/handlers.rs:1`,
`runtime/frame.rs:336-349`). Consequences: a handler sees earlier handlers' mutations in input order;
`tx.focus`/`tx.scroll_into_view` are **post-commit** (`el/tx/focus.rs:43-50`,
`el/tx/scroll.rs:112-114`); `wake_after` schedules a *frame*, not a commit (`el/tx.rs:257-263`);
`KeyboardDispatch::Immediate` applies key state on receipt but still presents next paced frame
(default `Batched`, `window/keyboard_dispatch.rs:3-63`).
Text editing is the exception: the focused editor mutates the `TextEdit` behind `on_edit` during
routing, then `on_input_change`/`on_input_selection` run "in the same turn before the view rebuilds"
(`el/input.rs:614-632`) — typing never lags. Pointer `on_drag` moves commit **instant** unless
`tx.animated()` (`el/handlers.rs:127-134`); `SortableList` asks for `tx.animated()` on commit
(`rune-kit/src/sortable/handlers.rs:137,307`).

### 4. `Cx` vs `Tx` vs `AppHandle`

`Cx<S>` is per measurement (`CxCore`, `runtime/cx.rs:96-147`) and holds `PhantomData<fn(&S)>`, so it
can never hand out `&mut S`; `Cx::retype::<T>()`/`absorb` compose a sub-view over another state type
(`:307-323`). `Tx` exists for one handler/poll/update and carries event context, commit effects and
deferred shell requests (`el/tx.rs:55-57`). `AppHandle<S>` is `Clone + Send` over `Arc<Shared<S>>`
and is the only supported way to touch `S`/the window from another thread; `update`/`update_if` queue
onto the UI thread and wake the loop (`app/handle.rs:9-27,145-161`); `App::handle()` works before
`run` (`app.rs:471-476`).

### 5. Key routing and the text-field guard

Ladder (full list `crates/rune/README.md:224-253`, code `runtime/input/keys.rs:14-171`):
IME preedit → **`App::on_key_capture`** (`:33-36`) → `El::key_layer` (`:37-41`) →
`El::on_key_preview` outermost-first (`:42`) → `El::on_key` innermost-first, **skipped while a field
has focus** (`:43`) → default button (guarded by `focused_input().is_some()`,
`runtime/input/focus/keys.rs:132-139`) → field `on_input_key` (`:51-53`) → `El::on_escape` (`:57`) →
unfocused `App::on_key` (`:58`) → focus navigation, where **Space presses the focused control** and
Return presses rows/links (`focus/keys.rs:449-467`) → focused `TextEdit` typing → focused
`App::on_key` fallback (`:154-157`).

**Answer to Q3 (global key inert while typing): implemented.**
`Tx::text_focused()` = "whether a text field that takes typing has focus", same lifecycle point as
`Tx::focused()`, including inside `on_key_capture` (`el/tx/keys.rs:158-170`); `AppSpec::on_key`'s
contract points at it (`tooling.rs:47-50`, `app/options.rs:298-305`); `on_key_capture` exists for
exactly this and documents the guard (`app/options.rs:298-325`, `CHANGELOG.md:345-351`).
Caveats: Space is `Key::Text(" ")`, not a named variant (`rune-edit/src/keys.rs:252-299`,
`focus/keys.rs:451`), though `"space"` parses as a `Chord` (`input/chord.rs:437-450`).
`El::on_key`/`AppSpec::on_key` never see a Space that a focused button consumed, so a Space that must
win over a focused control has to live in `on_key_capture` — which then also preempts
Space-activates-button, so bind button activation to Return (`El::press_on_return`).

### 6. Async, timers, throttling

**Debounced autosave (1 s).** `Latest` is the debounce; no separate timer to cancel.

```rust
// init: Latest::default().debounce(Duration::from_secs(1))
// setup(|s, waker| s.save.arm(waker))
// every edit:
s.save.latest.request(song.snapshot(), |snap| store.write_song(&snap)); // worker thread
// poll:
match s.save.latest.take() {
    Some(outcome) => { s.save.in_flight = false; s.save.apply(outcome); true } // badge/error is view state
    None => false,
}
```

`Latest` restarts the debounce per request and drops stale answers (`latest.rs:16-35,290-295,310-322`);
`take()` returns once (`:410-417`). Cancel/flush on close (`:32-35`).

**10 Hz recording clock, no view churn.** Start time in state + `LiveText` + `poll`:

```rust
fn poll(s: &mut State, t: f64, tx: &mut Tx) -> bool {
    if let Some(rec) = s.capture.is_recording() {
        s.clock.set(format_elapsed(t - rec.started_at));   // LiveText
        tx.wake_after(Duration::from_millis(100));
        tx.live_only();      // draw, don't commit
        return false;
    }
    ...take save outcome...
}
```

`LiveText` is text for a fixed layout box; equal strings don't wake (`live.rs:69-101`);
`live_only` keeps the frame drawing without a commit (`el/tx.rs:397-434`).

**60–120 Hz meter.** No poll: the capture thread owns `Live<f32>`; `Live::set` is lock-free,
coalesces wakes, ignores NaN, equal values don't wake (`live.rs:307-346`). Bind bottom-up:

```rust
el().key("meter").size(6.0, 120.0).radius(3.0).origin(0.5, 1.0)
  .fill(accent).live_h_frac(&s.meter)   // HeightFrac, bottom-up; hit testing follows
```

`live_h_frac` is documented for "bottom-up VU meters" (`el.rs:640-655`); `live_scale` needs a clipping
parent (`:609-624`); `Live::smooth(spring)` for a less jittery meter (`live.rs:384-392`).

**Background work → state.** Canonical: `examples/fetch` (native `Latest` + `setup` waker + `poll`
take, `examples/fetch/src/lib.rs:78-91,119-148`; web `wasm_bindgen_futures::spawn_local` + sequence
guard + `AppHandle::update_if`, `:60-76`). For app-owned threads:

```rust
let handle = app.handle();
rune::task::spawn("capture-finish", move || {
    let outcome = run_capture();                       // blocking, off-thread
    handle.update_if(move |s, tx| {
        if s.capture.token != token { return false; }  // stale
        s.capture.finish(outcome); tx.instant(); true
    });
});
```

`update_if(false)` skips view and redraw but still runs `Tx` effects (`app/handle.rs:151-161`).

### 7. Lifecycle / scenes / tests

`rune::run(spec) == App::new(spec).run()` (`tooling.rs:426-430`). `AppSpec::scenes` is
`&'static [(&'static str, fn(&mut S))]` for headless `--scene` (`tooling.rs:25-26`). Tests use the
same state: `Runtime::new(state, view, size, Env::new(true, 2.0))`, `rt.frame(dt)`,
`rt.update(|s, tx| …)`, `rt.find(key)`, `rt.pointer_down/up`, `rt.key(KeyEvent{..})`.
`App::headless_runtime` drives the real app (close/quit hooks, shared windows) with `on_ready`
skipped unless `headless_runtime_with_on_ready` (`playground/testing.rs:26-108`). CLI `--script`
accepts keys/pointer/`FocusKey`/`CloseRequest`/`QuitRequest`/`Shortcut`/IME/paste
(`tooling/headless_run.rs:108-158`).

## Mapping to demo-desk

| Requirement | Verdict | Mechanism / gap |
|---|---|---|
| Library + search + rename + delete | **direct** | `Vec<Song>` + `virtual_rows`/`SortableList`, keys by `SongId`; search via `Derived` or `Latest` |
| Song → Blocks (lyrics/chords/notes) | **direct, needs state design** | nested keyed `col()`; `TextEdit` per field + `on_edit` lens (U2 for editor shape) |
| Drag reorder, single select | **direct (kit)** | `rune_kit::sortable::SortableList::on_move` → `SortableMove{ item_id, from_index, to_index }`; keyboard reorder + ARIA built in (`sortable/list.rs:299-331`, `types.rs:22-42`) |
| 1 s autosave | **direct** | `Latest::debounce(1s)`, see §6 |
| Per-field undo | **U2** | `TextEdit` bounded undo (`crates/rune/README.md:214-220`) |
| Takes per block, one active | **needs state design** | `active: Option<TakeId>` with one mutation point; keys by `TakeId` |
| Rename/delete/reveal | **direct** | keys stay id-based so rename doesn't remount; `Tx::reveal_path` (U5) |
| Capture console | **direct** | `rune::machine` enum + `step` + `Attempt` (`machine.rs:1-48`, `AGENTS.md:50-51`) |
| Elapsed clock / level meter | **direct** | `LiveText`+poll+wake / `Live<f32>`+`live_h_frac`, §6 |
| Play-through snapshot | **direct** | `Vec<(BlockId, TakeId)>` captured at press; advance in `poll` (playback = U3) |
| Keyboard map w/ text guards | **needs a decision** | bare keys in `on_key_capture` + `text_focused`; ⌘ chords as menu equivalents or `on_key` |
| Native menus | **direct** | `App::menu_item` / `AppHandle::set_menu`, §7 below |
| Light/dark, a11y | **direct** | `cx.system_dark()`, `El::label/role`, `focus_group`, `announce` (U4) |
| Persistence source of truth | **U5** | not a Rune concern |

## Recommended design

```
src/main.rs        AppSpec, App::init/on_ready/hooks, menu wiring
src/state/{mod,song,capture,save,transport}.rs
src/view/{mod,library,detail,block,rail,menu}.rs
src/keys.rs        on_key_capture + Chord/Keybind table
src/bridge.rs      thread → AppHandle::update_if adapters
```

One `AppState`, one `view`. Sub-modules take `&AppState` and return `El`; handlers are closures that
capture **ids**. Selection is one enum (not three `Option`s) so the list highlight, detail pane, rail
and keyboard handler cannot disagree:

```rust
pub enum Selection { None, Song(SongId), Block { song: SongId, block: BlockId } }
```

It is view state (scroll target, "Delete Song" subject, restore-on-relaunch is optional); the document
is `songs`.

Keys: each entity stores a precomputed `key: String` (`"song:42"`, `"block:42:7"`, `"take:42:7:3"`)
built on load; `El::key` takes `impl Into<String>` so it clones per commit (`el.rs:705-713`) — fine for
hundreds of rows, and `virtual_rows` avoids it with `Cow::Borrowed` (`el/virtual_rows.rs:104-113`).
Never key by title; never let a key change on rename.

Global keys: one `fn on_key_capture(s, ev, tx)` that returns early on `tx.text_focused()` and
`tx.key_repeat()`, then matches `Key::Text(" ")`/`"n"`/`"p"`, `Escape`, `Delete`, `Enter`. ⌘ chords go
in a `Chord`/`Keybind` const table so menu labels, tooltips and a future remap share one source
(`input/chord.rs:267-330`). Menu items that duplicate a chord must be its only owner (AppKit runs the
equivalent first); rebuild with `AppHandle::set_menu` when items/checked/enabled depend on state.
A menu action that must behave like a key calls `tx.send_key` (`el/tx/window.rs:162-168`).

Autosave: one `SaveQueue` per open song; a `generation: u64` bumped by every mutating handler; the
snapshot is plain `Send` data (no `Rc`, no `Live`); outcomes only flip a badge so `poll` returns true
rarely. Flush synchronously in `on_quit` — the documented "save what must survive" place
(`app/hooks.rs:274-289`) — and `Defer` close/quit while `in_flight`.

`AppSpec`/`WindowSpec` are literal-built (`AGENTS.md:46`): use builders, not new fields.

## State sketch (appendix)

```rust
use std::time::Duration;
use rune::{App, AppHandle, AppSpec, CloseResponse, Cx, El, Key, KeyEvent, Latest, Live, LiveText,
           MenuItem, QuitResponse, TextEdit, TextStyle, Tracked, Tx, Waker,
           col, el, row, text, text_input};
use rune::machine::{Attempt, Effects, Seq};
use rune_kit::shell::{PaneState, SplitView};

macro_rules! id_type { ($n:ident) => {
    #[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)] pub struct $n(pub u64);
}; }
id_type!(SongId); id_type!(BlockId); id_type!(TakeId);
fn song_key(id: SongId) -> String { format!("song:{}", id.0) }      // stable, never a title
fn block_key(id: BlockId) -> String { format!("block:{}", id.0) }
fn take_key(id: TakeId) -> String { format!("take:{}", id.0) }

pub struct Ids { next: u64 }
impl Ids { fn take(&mut self) -> u64 { self.next += 1; self.next } }

#[derive(Clone, Copy, PartialEq, Eq)] pub enum BlockKind { Intro, Verse, PreChorus, Chorus, Bridge, Outro, Custom }

pub struct Take {
    pub id: TakeId, pub key: String, pub name: String, pub version: u32,
    pub file: std::path::PathBuf,      // may be shared by two Takes ("Save as Take N")
    pub trim_end: Option<f64>, pub duration: f64,
}
pub struct Block {
    pub id: BlockId, pub key: String, pub kind: BlockKind, pub custom_name: String,
    pub lyrics: TextEdit, pub chords: TextEdit, pub notes: TextEdit,
    pub takes: Vec<Take>, pub active: Option<TakeId>,     // invariant: Some iff !takes.is_empty()
}
impl Block {
    fn set_active(&mut self, id: TakeId) { self.active = Some(id); }
    fn delete_take(&mut self, id: TakeId) {
        self.takes.retain(|t| t.id != id);
        if self.active == Some(id) { self.active = self.takes.first().map(|t| t.id); }
    }
    fn snapshot(&self, order: &[BlockId]) -> BlockSnapshot {
        BlockSnapshot { id: self.id, kind: self.kind, lyrics: self.lyrics.text.clone(),
            chords: self.chords.text.clone(), notes: self.notes.text.clone(), order: order.to_vec() }
    }
}
pub struct Song {
    pub id: SongId, pub key: String, pub title: String, pub blocks: Vec<Block>,
    pub created_at: i64, pub archived_at: Option<i64>, pub generation: u64,
}
impl Song {
    fn block_mut(&mut self, id: BlockId) -> Option<&mut Block> { self.blocks.iter_mut().find(|b| b.id == id) }
    fn move_block(&mut self, from: usize, to: usize) {
        if from == to || from >= self.blocks.len() { return; }
        let b = self.blocks.remove(from);
        self.blocks.insert(to.min(self.blocks.len()), b);
        self.generation += 1;
    }
    fn snapshot(&self) -> SongSnapshot {
        let order: Vec<BlockId> = self.blocks.iter().map(|b| b.id).collect();
        SongSnapshot { id: self.id, title: self.title.clone(),
            blocks: self.blocks.iter().map(|b| b.snapshot(&order)).collect() }
    }
}
#[derive(Clone)] pub struct BlockSnapshot { pub id: BlockId, pub kind: BlockKind, pub lyrics: String,
    pub chords: String, pub notes: String, pub order: Vec<BlockId> }
#[derive(Clone)] pub struct SongSnapshot { pub id: SongId, pub title: String, pub blocks: Vec<BlockSnapshot> }

#[derive(Clone, Copy, Default)] pub enum Selection { #[default] None, Song(SongId), Block { song: SongId, block: BlockId } }
impl Selection {
    fn song(self) -> Option<SongId> { match self { Self::Song(s) | Self::Block { song: s, .. } => Some(s), _ => None } }
    fn block(self) -> Option<BlockId> { if let Self::Block { block, .. } = self { Some(block) } else { None } }
}
pub struct Panes { pub sidebar: PaneState, pub inspector: PaneState }

// recording console: data valid per phase, effects instead of side effects (AGENTS.md:50)
pub struct Recording { pub block: BlockId, pub started_at: f64, pub attempt: Attempt }
pub enum Capture { Idle, Armed { block: BlockId }, Recording(Recording),
                   Review { block: BlockId, take: TakeId }, Failed { block: BlockId, message: String } }
pub enum CaptureEvent { Arm { block: BlockId }, Press { now: f64 }, Stop, Cancel, DeviceLost,
    Finished { attempt: Attempt, take: Option<TakeId>, error: Option<String> } }
pub enum CaptureEffect { Start { block: BlockId }, Stop, DiscardPartial }
pub struct CaptureUi { pub seq: Seq, pub state: Capture, pub meter: Live<f32> }
impl CaptureUi {
    pub fn step(&mut self, ev: CaptureEvent) -> Effects<CaptureEffect> {
        use Capture::*; use CaptureEffect::*;
        match (&self.state, ev) {
            (Idle, CaptureEvent::Arm { block }) => { self.state = Armed { block }; Effects::none() }
            (Armed { block }, CaptureEvent::Press { now }) => {
                let attempt = self.seq.next();
                self.state = Recording(Recording { block: *block, started_at: now, attempt });
                Effects::one(Start { block: *block })
            }
            (Recording(r), CaptureEvent::Finished { attempt, take, error }) if attempt == r.attempt =>
                match (take, error) {
                    (_, Some(message)) => { self.state = Failed { block: r.block, message }; Effects::none() }
                    (Some(t), None) => { self.state = Review { block: r.block, take: t }; Effects::none() }
                    (None, None) => { self.state = Idle; Effects::none() }
                },
            (Recording(_), CaptureEvent::Stop) => { self.state = Idle; Effects::one(Stop) }
            (Recording(_), CaptureEvent::Cancel | CaptureEvent::DeviceLost) => { self.state = Idle; Effects::one(DiscardPartial) }
            _ => Effects::none(),                    // stale attempt / illegal event
        }
    }
    pub fn is_recording(&self) -> Option<&Recording> {
        if let Capture::Recording(r) = &self.state { Some(r) } else { None }
    }
}

pub struct SaveOutcome { pub song: SongId, pub generation: u64, pub result: Result<(), String> }
pub struct SaveQueue { latest: Latest<SaveOutcome>, pub in_flight: bool, pub error: Option<String> }
impl SaveQueue {
    fn arm(&mut self, waker: Waker) { self.latest.set_waker(waker); }
    fn touch(&mut self, snap: SongSnapshot) {                 // from every mutating handler
        self.in_flight = true;
        let generation = snap.id.0;                           // caller can pass the real generation
        self.latest.request(snap, move |s| SaveOutcome { song: s.id, generation, result: Ok(()) });
    }
}

pub struct Transport { pub queue: Vec<(BlockId, TakeId)>, pub index: usize, pub playing: bool }

pub struct AppState {
    pub ids: Ids,
    pub songs: Tracked<Vec<Song>>,        // Tracked only because `library` is a `region`
    pub selection: Selection,
    pub renaming: Option<(SongId, TextEdit)>,
    pub search: TextEdit,
    pub panes: Panes,
    pub capture: CaptureUi,
    pub save: SaveQueue,
    pub transport: Transport,
    pub clock: LiveText,
    pub handle: Option<AppHandle<AppState>>,
}
impl AppState {
    fn select_song(&mut self, id: SongId) { self.selection = Selection::Song(id); self.transport.playing = false; }
    fn move_selection(&mut self, down: bool) -> Option<String> {       // returns the key to reveal
        let ids: Vec<SongId> = self.songs.iter().filter(|s| s.archived_at.is_none()).map(|s| s.id).collect();
        let pos = self.selection.song().and_then(|c| ids.iter().position(|&i| i == c));
        let next = match (pos, down) { (Some(i), true) => (i + 1).min(ids.len().saturating_sub(1)),
                                       (Some(i), false) => i.saturating_sub(1), (None, _) => 0 };
        let id = *ids.get(next)?; self.select_song(id); Some(song_key(id))
    }
    fn begin_rename(&mut self, tx: &mut Tx) {
        if let Some(id) = self.selection.song()
            && let Some(song) = self.songs.iter().find(|s| s.id == id) {
            self.renaming = Some((id, TextEdit::new(song.title.clone())));
            tx.focus(song_key(id), true);       // lands after this commit
        }
    }
}

fn view(s: &AppState, cx: &mut Cx<AppState>) -> El {
    cx.keyboard_focus_only();                         // panes own clicks; fields still focus on click
    let mut list = col().key("library").gap(1.0);
    for song in s.songs.iter().filter(|x| x.archived_at.is_none()) {
        let id = song.id;
        list = list.child(row().key(song.key.clone())      // identity survives rename & reorder
            .focusable(true)
            .fill(if s.selection.song() == Some(id) { /* selected */ } else { /* card */ })
            .on_press(move |s: &mut AppState| s.select_song(id))
            .child(text(song.title.clone())));
    }
    let sidebar = col().key("library-pane").w_full().h_full().gap(8.0)
        .child(text_input(&s.search, TextStyle::new(13.0, 400.0))
            .key("search").on_edit(|s: &mut AppState| &mut s.search))
        .child(list.scroll(Default::default()).grow(1.0).min_h(0.0));
    SplitView::new(detail(s))
        .sidebar(&s.panes.sidebar, |s: &mut AppState| &mut s.panes.sidebar, sidebar)
        .inspector(&s.panes.inspector, |s: &mut AppState| &mut s.panes.inspector, rail(s))
        .build(&rune_kit::Kit::default())
}

fn setup(s: &mut AppState, waker: Waker) { s.save.arm(waker); }

fn poll(s: &mut AppState, t: f64, tx: &mut Tx) -> bool {
    if let Some(rec) = s.capture.is_recording() {
        s.clock.set(format_elapsed(t - rec.started_at));
        tx.wake_after(Duration::from_millis(100));
        tx.live_only();
    }
    match s.save.latest.take() {
        Some(outcome) => { s.save.in_flight = false;
            if let Err(e) = outcome.result { s.save.error = Some(e); } true }
        None => false,
    }
}

fn on_key_capture(s: &mut AppState, ev: &KeyEvent, tx: &mut Tx) -> bool {
    if tx.text_focused() || tx.key_repeat() { return false; }
    match &ev.key {
        Key::Text(t) if t == " " => { s.toggle_play(); true }
        Key::Text(t) if t == "n" => { if let Some(k) = s.move_selection(true) { tx.scroll_into_view(k); } true }
        Key::Text(t) if t == "p" => { if let Some(k) = s.move_selection(false) { tx.scroll_into_view(k); } true }
        Key::Escape => { s.cancel_recording_or_close_rail(tx); true }
        _ => false,
    }
}

pub fn run() {
    let spec = AppSpec::<AppState> {
        scenes: &[("empty", |s| { s.songs.clear(); })],
        setup: Some(setup), poll: Some(poll),
        ..AppSpec::new("Rough Draft", (1180.0, 760.0), unreachable!(), view)
    };
    let app = App::new(spec);
    let handle = app.handle();
    app.init(move || AppState::load_or_seed(handle))
        .on_key_capture(on_key_capture)
        .on_ready(|_| { /* .part sweep, open store (U5) */ })
        .on_close_request(|s, _| if s.save.in_flight { CloseResponse::Defer } else { CloseResponse::Close })
        .on_quit_request(|s, _| if s.save.in_flight { QuitResponse::Defer } else { QuitResponse::Quit })
        .on_quit(|s, _| s.save.flush_blocking())
        .menu_item(MenuItem::new("Export Lyrics…", |s: &mut AppState, _| s.export_lyrics()))
        .run();
}
```

Invariants the sketch relies on: `El::key` is identity among siblings (`el.rs:705-713`,
`path.rs:71-83`); row handlers capture ids, never indices (`memo.rs:9-22`, `virtual_rows.rs:77-80`);
`TextEdit` in state is the edit target, snapshot to `String` before crossing threads; `Latest` *is*
the debounce; `Selection` is view state and `archived_at` is the soft delete.

## Gaps + risks

| Gap | Impact | Fallback / cost |
|---|---|---|
| No element timer (`El::on_timer` MISSING) | per-block/per-field timers must be modelled in `poll` | one due-time map in state + `tx.wake_at`; one poll per deadline, no threads |
| No `spawn_local` in Rune | web needs `wasm_bindgen_futures::spawn_local` | as `examples/fetch`; native `task::spawn`/`Latest` |
| No state diff / observation | a commit rebuilds the whole view unless memoised | start plain; add `region`/`memo`/`virtual_rows` when profiling says so. `Tracked` is opt-in and only seen inside `region`/`Derived` (`tracked.rs:1-28`) |
| `Tracked` `DerefMut` bumps on any `&mut`, even a read | over-invalidation | keep `Tracked` at region granularity; `Tracked::touch` for interior mutability (`tracked.rs:65-78`) |
| `El::key` allocates | many keyed rows allocate per commit | `virtual_rows` + `Cow::Borrowed` (`virtual_rows.rs:105-113`) |
| `on_key_capture` is a bare `fn` | no captures; state must be reached via `&mut S` | keep the keymap in state-reachable code |
| Menu equivalents beat the view | ⌘ chords fire in fields/modals | `.keys_first()` per item (`native_menu/mod.rs:285-292`) |
| `live_only` is a promise | a wrong call leaves the screen stale | debug builds warn and re-check (`el/tx.rs:423-434`) |
| Headless `on_ready` skipped | tests relying on startup I/O see nothing | `headless_runtime_with_on_ready` (`playground/testing.rs:63-65`) |
| `Latest` drops in-flight answers on drop | close during autosave loses the write | cancel/flush in `on_close`/`on_quit` (`latest.rs:32-35`) |
| No file I/O in the frame loop (rule) | fsync/rename on UI thread violates it (Windows AV filters) | do it in the `Latest`/`task::spawn` worker (`AGENTS.md:64`) |
| `rune::machine` is convention only | handlers can still poke the enum | funnel every event through `step`; keep `Attempt` in state |

Newness: `on_key_capture` + `text_focused` (`CHANGELOG.md:345`), `Tracked`/`region` (`:3442`),
`Latest` (`:4891`), `keys_first` (`:4915`) are all current `dev`. Rune has **no releases**; apps pin a
`dev` rev (`crates/rune/README.md:20-23`), so every API here is movable.

## Open questions

1. In a focused multi-line editor, does `Escape` always reach the `TextEdit` (blur) before the focused
   `App::on_key` fallback? Order implies yes (`runtime/input/keys.rs:51-157`); `text_focused()` makes
   it moot for capture handlers, but `on_key`-only handlers depend on it (U2's `key_in`).
2. Does `MenuItem::keys_first()` defer to `on_key_capture` and `on_input_key`, or only to "the focused
   element, modals, then `on_key`" as documented (`native_menu/mod.rs:285-292`)? Only a build answers.
3. `Tracked<Vec<Song>>` + `region("library")` on a reorder: region rebuilds (DerefMut) but rows keep
   identity by path — confirm no extra churn/layout work with `--tree`/`--trace`.
4. What does `Tx::window_key()` report inside a menu action on macOS (process-wide menu bar;
   `dispatch_typed` builds a fresh `Tx`, `native_menu/mod.rs:621-633`)?
5. `Latest::cancel()` racing an in-flight answer: fencing says no landing (`latest.rs:211-226`), but an
   autosave flush test should prove it.
