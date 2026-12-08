# Components, layout, shell, interaction, theming, a11y, motion

Scope: can demo-desk's UI be built from Rune's kit; that which must be custom. Clone root =
`/private/var/folders/m1/vtmlmm6d4nnfg207mp1z0dr00000gn/T/opencode/rune-research/rune`; all paths below
are relative to it. Product: `/Users/LOK/personal/projects/demo-desk` (`docs/spec.md`,
`plans/M10-recording-console.md`, `demo-desk/demo-desk/UI/**`). Labels: **VERIFIED** (read the source),
**INFERRED**, **MISSING**.

## Bottom line

- **~80 % of this app is named kit components.** Three-column shell, source-list sidebar with search /
  inline rename / drag reorder / keyboard nav, radio take list, segmented channel mode, error callouts,
  dialogs, popovers, menus, toasts, progress, number field, multi-line text are all first-party
  (`crates/rune-kit/src/**`). Nothing in the app requires AppKit-only widgets.
- **Shell:** `SplitView` with sidebar = library+blocks, main = lyric sheet, inspector = 440 pt console,
  `.flat_main(true)`, `Toolbar` in the title band, `titlebar_inset(cx.titlebar_inset())`. `PaneState`
  ranges give "232-ish / flexible / 440" and both panes collapse together on one spring — that *is*
  Focus Mode (`shell/split.rs:149-166,229-232,269-285`, `shell/pane.rs:74-91`).
- **Reorder:** `SidebarRow::reorder` for a source list (uniform rows, spring gap, Escape cancels,
  keyboard via the list's focus group) or the general `SortableList` (arbitrary/mixed-height rows,
  virtualised, announcements, auto-scroll). Both are single-item drags; nesting/multi-select are opt-in.
  **⌥⌘↑/↓ is app-owned** in both (`SortableKeyboardMode` only offers Alt+Arrow or lift-move-drop).
- **Text is Rune's own editor (`rune-edit::TextEdit`), not NSTextView** — unlimited paste by default,
  per-field undo, marks/pills. The chord lane (chips *above* lyric characters) is the one genuinely
  custom piece and it is **XL**; the cheap faithful-enough fallback is inline `Mark::Pill` chips.
- **Custom-drawn** pieces are tractable: waveform = `canvas_with` + one `Shape` envelope memoised by
  peak revision; level meter = `live_w_frac`; record key = `el().radius(h/2)` + a repeating `Sequence`;
  trim handles = `El::on_drag` + `Cursor::ResizeEw`; take flags/chord chips = absolute `El`s or `Shape`.
- **Theming** follows the OS if wired as data: `KitTheme::new(|env| ...)` feeds `dark`,
  `increased_contrast`, `accent`, `text_scale` from `Cx` (`tokens/theme.rs:21-60,113-178`). Start from
  `Kit::neutral(dark)` — it already splits `bg_deep` (window) from `bg_base` (card) — then set
  `bg_accent`/`text_accent`/`border_active` to `cx.accent()` and `border_focus` to `cx.focus_color()`.
  `Kit::from_palette*` derives an OKLab palette but collapses `page`/`bg_base`/`bg_deep` to one colour,
  so re-set the two surfaces if you use it. **macOS reports `system_text_scale() == 1.0`** — an
  app-level text-size preference is required.
- **Motion** is restrained by default (`Spring::SNAPPY` 0.5 s bounce 0, exits 10–25 % shorter) and
  reduced-motion is automatic: travel/scale snap, opacity fades 0.18 s (`rune-motion/README.md`,
  `rune/src/runtime/elements.rs:539`). Press/hover, panel transitions, list reorder and toast all have
  first-class hooks.
- **A11y is AccessKit-backed and complete for our needs:** roles, names, descriptions, checked/selected,
  pos-in-set, range values (live), custom actions, live regions. Custom drawings get a role + label; never
  leave them unlabelled.
- **Native vs drawn caveat:** no `NSSwitch`/`NSButton`/`NSTextView`. Controls are drawn but *measured to
  AppKit* (switch 54×24, button 16/20/24/28/36, row 28) so the fix is tokens/metrics, not widgets. Real
  AppKit materials are available only as surfaces (`SystemMaterial::{Sidebar,Popover,Glass}`,
  `El::system_material`, `El::backdrop_blur`).
- **Real gaps:** chord-lane overlay; macOS text scaling; `Sidebar`'s internal viewport has no scroll-bar
  hook; no `EmptyState` component; `SplitView` region labels are fixed English; no doc-level undo stack
  (only per-`TextEdit`).

## API inventory

### Shell & layout — all `pub`, all in `crates/rune-kit`, exercised by `examples/shell.rs`

| Capability | API | Citation | Stability |
|---|---|---|---|
| 3-pane window | `SplitView::new(main).sidebar(&state, access, el).inspector(..).toolbar(..).titlebar_inset(..).flat_main(true)` | `shell/split.rs:149-336,337-504` | VERIFIED, story `examples/shell.rs` |
| Pane width + open state | `PaneState::new(w).range(min,max).collapsed()`, `set_width`, `toggle`, `reset_width`, `drag_to` | `shell/pane.rs:73-211` | VERIFIED |
| Collapse motion | `PaneMotion::new().spring(..).scale_with_width(480,0.15,0.3).fade_tail(0.15)` | `shell/pane.rs:261-323` | VERIFIED |
| Closed-sidebar hover peek | `SidebarPeek::new().edge(16,ms(40)).toggle_delay(..).below(56).hold(15,ms(100))` | `shell/pane.rs:366-443` | VERIFIED |
| Toolbar band (48 pt, drag region) | `Toolbar::new().leading/center/title/trailing/material` | `shell/toolbar.rs:9,21-100` | VERIFIED |
| Arbitrary nested split | `SplitPane::new(SplitAxis::Horizontal, ratio, a, b).min_sizes(px,px).on_change(..)` | `shell/split_pane.rs:267-297`, `:59-74` | VERIFIED, CHANGELOG:488 |
| Full-window page w/ same chrome | `Page::new(el).title/toolbar/leading/trailing` | `shell/split/page.rs:13-114` | VERIFIED |
| Flush panes | `frame_inset(0)` / `flat_main(true)` (1 pt hairlines only on shared edges) | `shell/split.rs:245-268,469-481` | VERIFIED |
| Layout primitives | `col()/row()/el()`, `.w/.h/.size/.w_full/.h_full/.w_fit/.h_fit/.grow/.shrink/.gap/.padding/.px/.py/.min_w/.max_w/.min_h/.max_h/.center/.items_*/.justify_*/.absolute/.pin/.grid_*` | `el/layout/spacing.rs:16-467`, `el/layout/place.rs:189-208`, `rune/src/el.rs:499-512` | VERIFIED (Taffy below) |

### Lists, reorder, scrolling

| Capability | API | Citation | Stability |
|---|---|---|---|
| Source list (roles, focus, type-ahead, virtual) | `Sidebar::new().label/inset/header/footer/section/row_gap/row_height/virtual_rows` | `shell/sidebar.rs:29-158` | VERIFIED, story `--virtual` 5 000 rows |
| Row | `SidebarRow::new(label).icon/avatar/subtitle/detail/badge/trailing/status/on_close/selected/depth/on_select/on_double_click/height` | `shell/sidebar.rs:322-706` | VERIFIED |
| Inline rename | `SidebarRow::renaming(&edit, access, commit, cancel)` (Return commits, Esc cancels) | `shell/sidebar.rs:540-559,625-639` | VERIFIED |
| Drag reorder (uniform rows) | `SidebarRow::reorder(&Reorder, i, count, access, drop)` / `reorder_tx` | `shell/sidebar.rs:469-540` | VERIFIED |
| Reorder state | `Reorder::new().gap(4).landing(HalfRow).cancel_outside_x(80)`; `dragging/target/offset/pitch/shift` | `shell/reorder.rs:32-219` | VERIFIED |
| General sortable list | `SortableList::new(key).items/group(s)/gap/scroll/keyboard_mode/drag_presentation/on_move/on_move_tx/labels/state` | `sortable/list.rs:52-359` | VERIFIED source + unit tests; **no example/story** |
| Sortable item | `SortableItem::new(id,label,el).selected/draggable/on_press/on_double_press/position_in_set` | `sortable/items.rs:107-233` | VERIFIED |
| Keyboard reorder modes | `SortableKeyboardMode::{Standard,AltArrowsOnly,Disabled}` | `sortable/types.rs:6-20` | VERIFIED |
| Drag presentation | `SortableDragPresentation::{Lift,Ghost,Indicator}` | `sortable/items.rs:27-73` | VERIFIED |
| Tab strip with drag/tear-out (not needed) | `TabStrip`, `TabDragState`, `TabGroup` | `shell/tab_strip.rs:597-728` | VERIFIED |
| Swipe rows (not needed on macOS) | `SwipeRow`, `swipe_context_menu` | `swipe_row.rs` | VERIFIED |
| Scroll viewport | `El::scroll(ScrollSpec{stick_bottom})`, `scroll_x`, `scroll_xy`, `scroll_edge_fade(16)`, `scroll_anchor()`, `no_scroll_anchor()` | `el/scroll.rs:16-30,225-262,505-526` | VERIFIED |
| Virtual rows | `El::virtual_rows(count, est_h, key, build)`; `virtual_rows_version`, `virtual_rows_append_only`, `on_visible_rows` | `el/virtual_rows.rs:41-229` | VERIFIED |
| Scroll bars | `k.scroll_bar(viewport)` / `ScrollBarStyle::from_kit(&k)`, follows the system "Show scroll bars" pref | `tokens/kit.rs:684-686`, `scroll_bar/style.rs:1-30` | VERIFIED |
| List keyboard helper | `NavPolicy::list/search_list`, `NavStep::target`, `type_select` | `rune-headless/src/list_nav.rs:11-200` | VERIFIED |
| Roving group | `RovingFocus` / `RadioGroup` (headless) | `rune-headless/src/roving.rs`, `radio.rs` | VERIFIED |

### Controls, text, overlays

| Capability | API | Citation |
|---|---|---|
| Buttons | `Button::new(t).variant(Neutral\|Danger\|Warning\|Outline\|Contrast\|Submit\|Ghost\|GhostMuted\|GhostFaint\|Loading).control_size(..).icon/shortcut/help/on_press` | `controls/actions.rs:181-384` |
| Icon button | `IconButton::new(&ICON).variant(Neutral\|Danger\|GhostDanger\|Contrast\|Submit\|Ghost\|GhostMuted).label/help/shortcut/expanded/pressed` | `controls/actions.rs:507-635` |
| Switch / Checkbox | `Switch::new(on).label/standard/flat/on_toggle`; `Checkbox::new(on).indeterminate` | `controls/switch.rs:8-92`, `checkbox.rs:7-62` |
| Segmented (ARIA radiogroup by default) | `SegmentedControl::new(&labels, Some(i)).icon/trailing/help/.as_tabs().on_pick` | `controls/segmented.rs:84-533`, `rune-headless/src/segmented.rs:206-271` |
| Radio group | `RadioGroup::new().label/item(RadioItem)…`; headless `RadioGroup::{render_item,selected_id,axis,wrap}` | `controls/radio.rs:142-216`, `rune-headless/src/radio.rs:340-520` |
| Slider / RangeSlider | `Slider::new(key, v).range(..).step(..).knobless().on_change` | `controls/slider.rs:76-286` |
| Number field (BPM) | `NumberField::new(&state).range(40.0..=240.0).step(1.0).integer().stepper(true).scrub(true)` | `controls/number_field/mod.rs:1-60` |
| Field label/help/error | `Field` + `TextInput/TextArea` `.label/.description/.error` | `controls/field.rs`, `rune-kit/README.md:46-56` |
| Badge / Divider / Card / Callout | `Badge::new(t).variant(..)`; `Divider::horizontal()`; `Card`; `Callout::{danger,warning,info,success,neutral}().title/description/action/role` | `containers/{badge,callout,card}.rs` |
| Progress / Spinner / Skeleton | `Progress::new(Some(v)).label/value_text`; `ProgressCircle`; `Spinner`; `Skeleton` | `feedback.rs:20-439` |
| Single-line / multi-line text | `TextInput::new(&edit).placeholder/label/plain/leading/trailing/clear_button/on_change/on_submit`; `TextArea::new(&edit).rows/auto_grow(min,max)/max_height/plain/scroll_bar/on_key_preview` | `controls/text_input/input.rs:18-325`, `area.rs:19-460` |
| Rich text / pills | `Mark::{Bold,Code,Pill(id),Link,Color}`; `TextArea ... .pill_style/.pill_colors/.pill_icon` | `rune-edit/src/model.rs:13-32`, `text_input/mod.rs:120-207` |
| Code/mono editor (optional) | `CodeEditor::new(&edit).language(..).wrap(false).line_numbers(..)` | `code_editor/mod.rs:1-60` |
| Popover | `Popover::new(key).trigger(el).child(el).open(bool).placement(..).backdrop_blur(..).on_close(..).build(&k,&mut layer)` | `overlays/popover_widget.rs:43-414` |
| Dialog | `Dialog::new(key,title).open(bool).modal(bool).width/footer/footer_fill/body_scrollable/close_button/on_close.build(&k,&mut layer)` | `overlays/dialog.rs:86-560` |
| Menu / context menu | `Menu::new(key).trigger(..).item(MenuItem::new(t).shortcut(..).checked(..).danger(..).on_select(..)).separator().open(bool).on_close(..)`; `context_menu(key, trigger, point)` | `overlays/menu/mod.rs:35-656`, `menu/item.rs:45-237` |
| Select | `Select::new(key,&opts).current(Some(..)).open(bool).on_toggle/on_close/on_choose.details(..).grouped(..)` | `overlays/select.rs:105-596` |
| Tooltip / HoverCard | `El::help(text)` + `help_keys`; `HoverCard` 12 placements | `el/help.rs:287-297`, `overlays/hover_card.rs:13-175` |
| Toast | `Toast::new(key,title).description/action/progress/closable`; `ToastStack` (timers, pause on hover, 3 visible) | `overlays/toast/mod.rs:23-347`, `rune-headless/src/toast.rs:1-40` |
| Tree / Table / Combobox (inventory) | `Tree`, `FileTree`, `Table`+`TableState`, `Combobox`/`PopupList` | `tree.rs`, `containers/table.rs`, `overlays/combobox.rs` |

### Theming, motion, a11y, pointer, icons

| Capability | API | Citation |
|---|---|---|
| Semantic token schema | `Kit{c, elevation, glyph, ty, radius, motion, metrics, roles}`; `Palette` ~70 fields; `Type` 12 styles; `Radius` 5; `Elevation` 10 shadow sets | `tokens/kit.rs:1-200,307-345,372-500` |
| Derive a kit from 3 colours (OKLab) | `Kit::from_palette(PaletteSeed{bg,fg,accent})`, `from_palette_focus(seed, PaletteFocus::{Blue,Accent,Ink,Custom})` | `tokens/palette.rs:12-166` |
| Follow the window | `KitEnv{Product dark, blend, contrast, accent, text_scale}`, `KitEnv::of(cx)`, `KitTheme::new(|env| …)`, `KitCx::kit/with_kit`, `KitTheme::with_text_scale` | `tokens/theme.rs:21-178` |
| Text scale | `Kit::with_text_scale(s)` (0.5–3.0) scales type + control metrics but not padding/radii | `tokens/text_scale.rs:7-160` |
| Theme JSON | `rune::Theme::from_json(src, dark)` → token map (`Theme::color/num/alpha`) | `rune-core/src/theme.rs:109-190` |
| System appearance | `Cx::system_dark`, `Cx::system_increased_contrast`, `Cx::accent`, `Cx::focus_color`, `Cx::system_text_scale`, `Cx::is_reduced_motion` | `rune/src/runtime/cx.rs:352,606,626,743`, `runtime/cx/window.rs:362,368` |
| System accent (live) | `SystemAccent` reads `NSColor.controlAccentColor` / `keyboardFocusIndicatorColor` and follows `NSSystemColorsDidChangeNotification` | `rune/src/platform/accent.rs:1-46,81` |
| Motion tokens | `motion::{INSTANT,SNAP,SETTLE,REFLOW,GLIDE,MORPH,POP,DRIFT}` (+ `_EXIT`), `Spring::{SMOOTH,SNAPPY,BOUNCY,NONE,DEFAULT}` | `rune-motion/src/tokens.rs:12-41`, `spring.rs:141-152` |
| Element motion | `El::motion(spring)`, `offset_motion`, `frame_motion`, `transition(Transition)`, `transition_motion(in,out)`, `press_motion`, `hover_motion`, `sequence(Sequence)`, `looping(LoopSpec)`, `matched` | `el/motion.rs:95-110,128-190,247-292,404-419` |
| Presence transitions | `Transition::{opacity,scale,offset,move_edge,push,blur_replace,asymmetric,springs,fade_last}` | `rune-motion/src/transition.rs:204-352` |
| Keyframes / loops | `Sequence::new(&[Beat]).repeating()`, `Beat::{opacity,scale,translate,rotate}`, `Cycle` | `rune-motion/src/sequence.rs:57-130`, `cycle.rs:1-40` |
| A11y attributes | `El::role/label/label_static/description/role_description/a11y_value/checked/checked_mixed/disabled/expanded/level/position_in_set/current/controls/owns/labelled_by/described_by/read_only/invalid/busy/sorted` | `rune/src/el/a11y.rs:295-794` |
| A11y values & live | `range_value(v,min,max)`, `range_step`, `live_range_value(&Live)`, `live_region(Polite/Assertive)`, `a11y_hidden()` | `el/a11y.rs:438-500,671-700` |
| A11y actions | `El::a11y_action(id,label,handler)`, `on_a11y_action` (composite containers), `El::shortcut_hint` | `el/a11y/actions.rs:1-70` |
| Announcements | `Tx::announce(text, LiveRegion)` | `el/tx/window.rs:300` |
| Role table (~75 roles) | `"list" "listitem" "radiogroup" "radio" "progressbar" "switch" "tablist" "treeitem" "gridcell" "separator" "dialog" "alertdialog" "status" "alert" "toolbar" "region" "img" "canvas" …` | `rune/src/a11y/roles.rs:120-200` |
| Pointer | `El::{on_press,on_double_press,on_secondary_press(_local),on_any_press,pointer_lock,on_drag,on_hover_change,hover_delays,hit,cursor}`; `Drag{phase,x,y,w,h,dx,dy,clicks,cancelled(),escaped()}`; `Phase::{Down,Move,Up}` | `el/handlers.rs:337-395,639-800`, `input/cursor.rs:28-70` |
| Icons | `Icon{name,view,body}` SVG subset; `icon(&I,size)`, `El::color` tints `currentColor` | `rune-text/src/icon.rs:1-50`, `rune/src/el.rs:553-559` |
| Bitmap images | `Pixels`, `El::pixels/pixels_fit/pixels_tint/pixels_wrap`, `ImageCache::{load,svg,app_icon}` | `rune/src/el/visuals/image.rs:11-181`, `rune-image/src/cache.rs:120-311` |
| App icon | `set_app_icon(bytes)`, `set_app_icon_choice(AppIcon::{Bundle,Image,Pair})` | `rune/src/platform/app_icon.rs:1-80` |
| Drawing | `canvas(Shape)`, `canvas_with(|[w,h],scale| Shape)`, `Shape::{rect,rounded_rect,fill,stroke,fill_svg,stroke_svg,fill_path}`, `Path::from_svg`, `El::shape_with`, `el.cutout_circles` | `rune/src/el.rs:561-576`, `rune-core/src/shape.rs:130-420,649-727` |
| Surfaces | `El::system_material(SystemMaterial::{Sidebar,Popover,Glass})`, `system_material_with(MaterialParams)`, `El::backdrop_blur(sigma)`, `El::effect(mark)`/`effect_data`/`effect_bleed` | `el/backdrop.rs:93-160`, `el/effect.rs:69-158` |
| Window options | `AppSpec::new(title,size,init,view).min_size`, `WindowOptions{min_size,max_size,resizable,…}`, `MacWindowOptions::{accepts_first_mouse,document_edited,show_title,represented_file,corner_radius}` | `window/spec/options.rs:7-40,203-330`, `rune/src/tooling.rs:17-76` |
| Custom titlebar | `App::titlebar(Titlebar::new(48.0).traffic_lights(16,17).controls(true))`, `Cx::titlebar_inset`, `Cx::chrome_insets`, `El::window_drag` | `window/titlebar.rs:50-140`, `app/options.rs:143-152`, `runtime/cx/window.rs:55-90` |
| Native menus | `MenuItem::new(title, fn).menu("Song").key_equivalent(Shortcut).enabled/checked/keys_first`, `MenuItem::submenu` | `native_menu/mod.rs:159-300` |

## How it works (mechanisms that matter to us)

**Shell geometry.** `SplitView::build` lays `row[sidebar | col(toolbar?, card(main))]` on `c.bg_deep`;
the sidebar and inspector are flush panes, the main pane is a card unless `flat_main`. The sidebar's
title-bar band clears `inset + toggle + gap` and is a `.window_drag()` region
(`shell/split.rs:425-445`). Panes animate width on `PaneMotion`'s spring, contents fade per
`fade_tail`, and under reduced motion widths snap and contents fade
(`shell/split.rs:647-704`). Grips are `role("separator")` with `range_value(width,min,max)` so
VoiceOver can resize (line 740-750).

**Source-list keyboard model.** The list is one Tab stop: `col().role("list").focus_group()
.focus_follows()` (`shell/sidebar.rs:133`); rows carry `role("listitem")`, `.focusable`,
`.focus_selected(selected)`, `position_in_set(i+1,n)` and `.label("Name, subtitle")` +
`.description("detail, badge, status")` (lines 589-611, 693-705). Up/Down/Home/End/type-ahead come from
the focus group, so *selection follows focus*, exactly Finder.

**Reorder (uniform rows).** `Reorder` turns a press past 4 pt into a drag, computes
`to = round(dy/pitch)` (`Nearest`) or `trunc` (`HalfRow`), and `shift(i)` returns `0` for unaffected
rows, `±pitch` for displaced rows, and `dy` for the lifted row (`shell/reorder.rs:5,159-218`). The
lifted row is re-raised on `c.pressed` over `c.bg_deep` with `elevation.raised` and follows the pointer
at `Anim::INSTANT`, neighbours spring (`shell/sidebar.rs:693-702`). Escape/window blur cancels via
`Drag::cancelled()` (`el/handlers.rs:375-389`).

**General sortable.** `SortableState` is an explicit machine (`Idle → Pressed → PointerDragging |
KeyboardLifted`) emitting `SortableEffect::{Commit,ScrollTo,ScrollIntoView,Focus,Announce}`
(`sortable/types.rs:142-241`). `Standard` keyboard mode = Space/Enter lift, arrows move target,
Enter/Space drop, Esc cancel, Alt+Arrow direct moves, plus AccessKit "Move up/down" actions
(`sortable/types.rs:9-20`). Commits arrive as `SortableMove{item_id, from_index, to_index}` documented
for `let x = from.remove(i); to.insert(j, x);` (`sortable/types.rs:22-42`).

**Text measurement (the chord-lane key).** `rune::text::measure(text, spans, style, Some(max_w))` and
`measure_lines(text, style, max_w)` return exact laid-out sizes and per-line byte ranges + baselines
(`rune-text/src/measure.rs:450-500`). That is enough to place a chip at `x = measure(line[..offset])`
above a line without TextKit.

**Theme as data.** `KitEnv::of(cx)` snapshots dark/blend/contrast/accent/text-scale; `KitTheme::new`
builds + caches one `Kit` per env (LRU 4) inside `theme::with_blend`
(`tokens/theme.rs:21-60,113-178`). Reading `cx.kit()` inside `with_kit` is the scoped accessor.

**Reduced motion.** Kit springs are springs, and the runtime substitutes reduced behaviour when
`cx.is_reduced_motion()`: presented frames take the source frame and flatten clips
(`runtime/elements.rs:539-540`), and `rune-motion` snaps travel/scale/shape/blur while easing opacity
and presence over `REDUCED_FADE` 0.18 s (`rune-motion/README.md`).

## Mapping to demo-desk

### Component map (screen element | SwiftUI today | Rune component/API | custom? | effort)

| Screen element | SwiftUI today | Rune | Custom | Effort |
|---|---|---|---|---|
| Window shell 232 · sheet · 440 | `HStack` + `.frame(width:)` (`SongWorkspaceView.swift:95-158`) | `SplitView` + `PaneState::new(232).range(220,320)` / `.new(440).range(400,460)` + `flat_main(true)` | no | M |
| Native toolbar band + title | `WindowGroup` + `.toolbar` principal item | `App::titlebar(Titlebar::new(48))` + `SplitView.toolbar(Toolbar::new().title(..).trailing(..)).titlebar_inset(cx.titlebar_inset())` | no | S |
| Songs list | `ScrollView` + `ForEach` + `Button` rows | `Sidebar` + `SidebarHeader("Songs")` + `SidebarRow` | no | S |
| Songs search | `TextField` in pill (`WorkspaceSidebar.swift:143-169`) | `TextInput` (`InputMode::Search`, leading magnifier, `clear_button`) in `Sidebar::header`; `FindBar` if match counts wanted | no | S |
| Song rename | `.alert` + TextField | `SidebarRow::renaming(&edit, ..)` (Return commits, Esc cancels) | no | S |
| Song context menu / Archive | `.contextMenu`, confirm dialog | `.on_secondary_press` → `context_menu(key, row, point)`; `Dialog` for archive confirm | no | S |
| Blocks list + type colour + drag | `List` w/ `.onMove`-style reorder | `SidebarRow::avatar(colored 16 pt icon)` + `.reorder(&Reorder::new().gap(2).landing(HalfRow), i, n, ..)` | no | M |
| Section headers in sheet | TextKit attributes | `SidebarHeader`-like heading + `text(section.title).font(..)` + 2 pt rule `el()` | no | S |
| Lyric sheet editor | `NSTextView` (TextKit) | one `TextArea` per section (`plain()`, `auto_grow`) + `col` of sections | partial | M |
| Chord lane (chips above chars) | `NSLayoutManager` override | **custom**: absolute overlay El + `rune::text::measure_lines/measure`; or inline `Mark::Pill` | **yes** | XL (pill fallback M) |
| Take flags in margin | drawn in TextKit | absolute `El`s in the sheet row, `role("img")` + label | yes | M |
| Takes list + radio + badges | `List` + rows + `Text` badges | headless `RadioGroup::render_item` + `Badge` + per-row `Menu` | small | M |
| Console armed/recording/review | `VStack` + state | `col` + `Transition::opacity/offset` + `transition_motion` | no | M |
| Big record key | `.borderedProminent` circle | `el().size(92,92).radius(46).fill(red)` + `sequence(PULSE.repeating())` + `on_press` | yes | S |
| Timecode | `Text` | `text` updated by `poll` (10 Hz) with `tx.live_only()` for the meter | no | S |
| Level meter | `ProgressView` + tint | `el` track + fill `w_frac` from `Live` + `role("progressbar")` + `live_range_value` | small | S |
| Input & mix popover | `.popover` + `Menu`/`Picker` | `Popover` + `Select` (devices) + `SegmentedControl` (channel mode) + meter + `Select` for levels | no | M |
| Metronome / BPM | `TextField` + `Stepper` + toggle | `NumberField::new(..).range(40.0..=240.0).stepper(true).scrub(true)` + `Switch` or pressed `IconButton` | no | S |
| Review waveform + trim handles | `Canvas` + DragGesture | `memo(..)` + `canvas_with(Shape envelope)`; handles `el().cursor(ResizeEw).on_drag(..)` | yes | L |
| Save / Discard / Trash | buttons | `Button` `Contrast` / `Ghost` / `Danger` | no | S |
| Transport strip (52 pt) | `HStack` + `ProgressView` | `row().h(52)` + `IconButton` play/pause + `text` clocks + `Progress`/custom bar | no | S |
| Song details popover | `.popover` form | `Popover` + `TextInput` + `NumberField` + `Select` + `TextArea` + `Field` | no | M |
| Add-chord popover | `.popover` + grid | `Popover` + `TextInput` + wrap `row` of chip buttons (`Mark::Pill` look) | no | S |
| Section editor sheet | `.sheet` | `Dialog::new(..).fit().footer(..)` + type chip grid | no | S |
| Empty states | `ContentUnavailableView` | compose `icon(..)` + `text` + `Button` in `col().center()` | **MISSING component** | S |
| Inline error banner | `Text`/`HStack` | `Callout::danger().title(..).description(..).action(open_settings).role("alert")` | no | S |
| Confirm dialog | `confirmationDialog` | `Dialog` + footer `Button`s + `.default_button()` on the destructive one | no | S |
| Toast | none yet | `Toast` + `ToastStack` (`status` live region) | no | S |

### Per requirement

| Requirement | Verdict |
|---|---|
| 1. Library create/rename/search/delete/archive | **direct** with `Sidebar`+`SidebarRow`+`TextInput`+`Dialog`/`Menu`; soft-delete is model-side |
| 2. Blocks reorder-only/single-select | **direct** (`SidebarRow::reorder`, `Reorder::HalfRow`); ⌥⌘ moves app-owned |
| 3. Lyrics/chords/notes autosave + undo | **needs work**: `TextArea` gives per-field undo/huge paste; debounce goes in `poll`; chord lane custom |
| 4. Takes radio + badges + versions | **direct** (`RadioGroup` render_item + `Badge`) |
| 5. Capture console 3 states + big key | **direct** (layout/transitions) + **custom** record key/waveform handles |
| 6. Input/mix popover + meter | **direct** (`Popover`/`SegmentedControl`/`Select`) + small custom meter |
| 7. Keyboard map + native menus | **direct** (`App::on_key_capture`, `El::on_key`, `MenuItem::key_equivalent`) |
| 8. VoiceOver everywhere | **direct** if custom drawings get roles/labels; composites exist |
| 9. Light/dark follow system | **direct** (`KitTheme` + `Cx::system_dark`) |
| 10. System text size | **missing on macOS**: `system_text_scale()` is `1.0`; need an app preference + `with_text_scale` |

## Recommended design

```text
src/
  main.rs            AppSpec{min_size:(1140,640)} .titlebar(Titlebar::new(48.0)) .standard_menus()
                     .on_key_capture(shell::keys::capture)     // Space / Esc / Return guards
  theme.rs           KitTheme::new(|env| {
                       let mut k = Kit::neutral(env.dark);          // bg_deep != bg_base already
                       k.c.bg_accent = env.accent;                  // system accent, live
                       k.c.text_accent = env.accent;
                       k.c.icon_accent = env.accent;
                       k.c.border_active = env.accent;
                       k.c.border_focus = focus_for(env.dark);      // Cx::focus_color()
                       k = k.with_text_scale(app_text_scale);   // AppSpec::families = System Font + ui-monospace
                       k.radius = Radius{xs:2.0, sm:4.0, md:6.0, lg:10.0, xl:12.0};
                       k.metrics.popup_backdrop = Some(PopupBackdrop::frosted(24.0, 0.85));
                       if env.increased_contrast { k = k.increased_contrast(); }
                       k
                     })
  shell/mod.rs       SplitView::new(sheet)
                       .sidebar(&s.library_pane, |s| &mut s.library_pane, library(s,&k))
                       .inspector(&s.console_pane, |s| &mut s.console_pane, console(s,&k))
                       .toolbar(toolbar(s,&cx,cx.titlebar_inset()))
                       .flat_main(true)
                       .pane_motion(PaneMotion::new().spring(Spring::new(0.3,0.0)).fade_tail(0.15))
                       .reduced_motion(cx.is_reduced_motion())
  ui/library.rs      Sidebar + search TextInput + songs section + blocks section
  ui/console/        header (record key, timecode, meter pill), takes, review, strip
  ui/sheet/          sections + per-section TextArea + optional chord overlay lane
  ui/overlays.rs     fn overlays(s,&k) -> Vec<El>  // popovers, menus, dialog, toasts
```

Rules to keep:

- **One overlay vector per view, mounted with `rune_kit::root(body, layer)`** so popovers/menus/dialogs
  escape clipping (`rune-kit/README.md:26-40`, `rune-headless/src/lib.rs:414-421`).
- **`Kit` is read per build from `cx.kit()`** (or a local `KitTheme`), never cached in `#[derive(Clone)]`
  state: the theme follows live OS changes (`tokens/theme.rs:160-178`).
- **Selection lives in `App`** (`selected_song`, `selected_block`, `selected_take`), never in widgets,
  matching the app's Q29 central-state rule.
- **Custom drawings get a role, a name and a value** on the *outer* element; decorative children
  `.a11y_hidden()`.
- **All perf-sensitive motion goes through `Live`/`live_*`** (meter, playback progress) so audio frames
  never commit the view (`el/tx/window.rs:300`, `el/a11y.rs:463`).

## Theme token sheet (implementable)

Rune colour values are linear-sRGB `Color`s; the neutral theme authors them in OKLCH
(`rune-core/src/tok.rs:171-225`). `k.c.<token>.hex()` prints the resolved sRGB for design review.

| Token (Kit field) | Value to set | Source |
|---|---|---|
| `c.page`, `c.bg_deep` | keep `Kit::neutral`'s value = `tok::theme(dark).bg` — L `oklch(0.958 .004 265)`, D `oklch(0.185 .004 265)` | `tok.rs:174,193` |
| `c.bg_base` (sheet / cards) | `tok::theme(dark).card` — L white, D `oklch(0.232 .005 265)` | `tok.rs:175,194` |
| `c.layer_01..04` | `bg` / `control_track` / `control_off` / `indicator` | `tokens/neutral.rs:32-35` |
| `c.text_base` | `tok.text` — L `oklch(.225 .006 265)`, D `oklch(.955 .003 265)` | `tok.rs:177,196` |
| `c.text_muted` | `tok.text_secondary` (4.5:1 floor) | `tok.rs:178,197`, `palette.rs:38-60` |
| `c.text_faint` | `text_secondary @ 0.8` (3:1 floor) | `neutral.rs:47` |
| `c.icon_base/muted/faint` | mirror text trio (icons at 16 pt) | `neutral.rs:51-53` |
| `c.border_muted` | `tok.separator` — L black 13 %, D white 5.5 % | `tok.rs:179,198` |
| `c.border_base` | `tok.card_border` — L black 10 %, D white 5 % | `tok.rs:176,195` |
| `c.border_strong` | `tok.separator` (hairline between panes) | `neutral.rs:59` |
| `c.border_focus` | `cx.focus_color()` → `PaletteFocus::Custom` | `palette.rs:14-20`, `platform/accent.rs:39-50` |
| `c.bg_accent` | `cx.accent()` (system accent, live) | `tokens/theme.rs:52`, `palette.rs:123-166` |
| `c.hover`, `c.pressed` | `tok.hover` (L 7 %, D 1.6 %), `tok.press` (L 12 %, D 3 %) | `tok.rs:184-185,203-204` |
| `c.danger/warning/success/info` | `oklcha/oklch` state builder — hues 25 / 80 / 150 / 256 | `neutral.rs:20-25,72-75` |
| `c.knob`, `c.knob_on` | `tok.knob` | `neutral.rs:70-71` |
| `c.scrim` | black @ 30 % | `neutral.rs:65` |
| `radius.xs..xl` | 2 / 4 / 6 / 10 / 12 (rows 6, cards 10, chips 4) | `neutral.rs:131` vs `ConsoleStyle.corner = 10` |
| `ty.ui` | `TextStyle::new(13.0, 400).lh(20.0).family(Named("System Font"))` | `neutral.rs:111`, `fonts/system_fonts/apple_names.rs:9-44` |
| `ty.ui_compact` | 13 / 16 (inputs, menu rows) | `neutral.rs:120` |
| `ty.small`, `ty.small_medium` | 11 / 12 | `neutral.rs:121-122` |
| `ty.mono` | 12 / 18, `Family::SystemMono` (SF Mono → Menlo) | `neutral.rs:129`, `tok.rs:24-39` |
| `motion.control` | `tok::motion::SNAPPY` (Spring 0.5, bounce 0) | `neutral.rs:133` |
| `motion.overlay` | `SNAPPY` | `neutral.rs:134` |
| `motion.disclosure` | `SETTLE` (0.3, 0) | `neutral.rs:135` |
| `motion.hover / press` | `None` (runtime: instant enter, 0.1 s exit; instant down, SNAPPY up) | `tokens/kit.rs:307-345` |
| `metrics.button` | 16/20/24/28/36 tall; pad 8/10/12/14/18 | `tokens/metrics.rs:52-70` |
| `metrics.switch` | `NS_SWITCH` 36×16 … 80×36 | `tokens/metrics.rs:122-136` |
| `metrics.popup_backdrop` | `PopupBackdrop::frosted(24.0, 0.85)` (native-feeling menus/popovers) | `tokens/metrics/overlays.rs:167-198` |
| `elevation.raised/floating/overlay` | 1/2, 4/8, 8/16 pt + ring `border_base` | `neutral.rs:98-110` |
| `system_material` (sidebar) | `SystemMaterial::Sidebar` (NSVisualEffectView `.sidebar`), popovers `Popover`, 26+ `Glass` | `rune/src/system_material/mod.rs:47-59` |

App-owned tokens (keep in a `SectionPalette` module, **not** `Kit` — they are product, not chrome):

| Token | Value (sRGB, from Swift) | Source |
|---|---|---|
| `section.intro/outro` | `#8F8F94` (0.56,0.56,0.58) | `UI/Workspace/SectionPalette.swift:13-24` |
| `section.verse` | `#4D7DFF` (0.30,0.49,1.00) | same |
| `section.pre_chorus` | `#E8992B` (0.91,0.60,0.17) | same |
| `section.chorus` | `#F04F6E` (0.94,0.31,0.43) | same |
| `section.bridge` | `#9963E8` (0.60,0.39,0.91) | same |
| `section.custom` | `#33C759` (0.20,0.78,0.35) | same |
| `record.red` | system red (light `#FF3B30` / dark `#FF453A`) | `CaptureHeader.swift:19,91`, `ChordLaneDrawing.swift:104-106` |
| `chip.bg` | dark `rgb(0.20,0.23,0.19)`, light `rgb(0.93,0.94,0.90)` | `ChordLaneDrawing.swift:34-37` |
| `trim.handle` | system accent | `M10` §3.9 |
| `takeflag.main_bg` | record red @ 6 % | `ChordLaneStyle.swift:75` |

## Interaction recipes (answers to the product questions)

**Focus + keyboard.**

- ↑/↓ list navigation: `Sidebar` gives it free (`focus_group + focus_follows`). For a custom list
  (takes are a radio group, so arrows already rove), use `NavPolicy::list(false)` +
  `NavStep::target` and `tx.focus(row_key, false)` (helper at `rune-headless/src/list_nav.rs:11-140`).
- Return-to-rename, silent inside text: attach `El::on_key` to the built row; Rune's routing skips
  `on_key` entirely while a text field has focus (`crates/rune/README.md:236-237`), and
  `SidebarRow::renaming` focuses the field + `focus_return("sidebar-list")`.
- Escape: `El::on_escape` for surfaces; `Drag::cancelled()/escaped()` in reorder; playback stop is an
  app decision in `on_key_capture`.
- ⌘F: native menu item `MenuItem::new("Find…", …).key_equivalent(Shortcut::cmd('f'))` whose action calls
  `tx.focus("song-search", true)`; `TextInput::autofocus()` for the fresh-open case.
- Space / Delete / Return guards: `App::on_key_capture` with `tx.text_focused()` and
  `tx.focused_path()` (`app/options.rs:322`, `el/tx/keys.rs:132-172`) — do **not** put these on menu
  items. If one must be a menu item, `.keys_first()` hands the chord to the view first
  (`native_menu/mod.rs:296-300`).

**Radio for the active take.** `rune_headless::RadioGroup::new("takes").label("Takes")
.selected_id(song.main_take_id).render_item(|st| take_row(st, ..)).on_select(|s,i,id| s.set_main(id))`.
`render_item` receives `RadioItemState{index,id,label,description,checked,disabled}`
(`rune-headless/src/radio.rs:128-146`) and you draw the whole row — radio dot, name, `MAIN`/`EDIT`
badges, duration, play button, "…" `Menu`. Semantics: outer `radiogroup` (name "Takes"), each row
`role("radio")` + `aria-checked` + roving focus; per row add `.description("0:42, main take")` and
`.position_in_set(i+1,n)`. Arrow keys move *and* select (WAI-ARIA), which is exactly the product's
"radio = active take".

**Segmented channel mode.** `SegmentedControl::new(&["Stereo","Left","Right","Mix"], Some(i))
.on_pick(|s,i,_| s.channel = ChannelMode::ALL[i])`. It is already a `radiogroup`/`radio` (or `tablist`
with `.as_tabs()`), so VoiceOver announces "Mix-to-mono, radio button, selected, 1 of 4"
(`controls/segmented.rs:66-68`, `rune-headless/src/segmented.rs:206-220`).

**Window.** Single window (default). `AppSpec::new("Demo Desk",(1440,900),..).min_size(Some((1140,640)))`;
`WindowOptions{min_size:Some((1140,640)),resizable:true,..}`. `App::titlebar(Titlebar::new(48.0))` gives
macOS a full-size content view with the traffic lights over your band; pass
`SplitView::titlebar_inset(cx.titlebar_inset())`. `MacWindowOptions` that matter:
`accepts_first_mouse(true)` (default) so a click on an inactive window activates *and* acts;
`document_edited` is not needed (autosave); `represented_file`/`show_title` only if you keep a native
title; `corner_radius` is borderless-only. A `⌘F` search field is an in-view `TextInput`, not a
toolbar search field.

**A11y for custom drawings.** Give the wrapper `role("img"|"progressbar"|"canvas")`:
- waveform: `.role("img").label("Waveform, Chorus take 3").description("0:42, 12 peaks per second")`;
- live level: `.role("progressbar").label("Input level").range_value(level,0,1)
  .live_range_value(&meter)` (no commits per audio buffer);
- trim handles: `.role("slider").label("Trim start").range_value(t,0,dur).on_step(..).on_set_value(..)`;
- take row: radio (above) + `.a11y_value("main")` or description;
- playhead/progress: `.role("progressbar").range_value(..)` and `tx.announce("Playing Chorus")` on
  auto-advance.

## Gaps + risks

| Gap | Evidence | Impact | Fallback / cost |
|---|---|---|---|
| Chord chips **above** lyric characters | no overlay/ruby API; `TextArea` owns its text layout | the product's signature editor is not a component | custom lane: outer scroll + `TextArea` + absolute chips from `measure_lines/measure` (L–XL). Cheap v1: inline `Mark::Pill` chips (M, visible design change) |
| macOS system text size | `system_text_scale` doc: "`1.0` on macOS" (`platform/text_scale.rs:1-7`) | spec's "follow system text size" unmet | app preference (Small … XXXL) → `KitTheme::with_text_scale` / `Kit::with_text_scale` (S) |
| `Sidebar` internal viewport has no scroll-bar hook | build wraps `col().scroll(..)` itself (`sidebar.rs:143-152`); `Kit::scroll_bar` takes a viewport you own | long lists show no bar even with "Always" scroll bars | put the blocks list in `SortableList` (own viewport + `decorate_scroll_viewport`) or a hand-built `col().scroll(..)` list (M) |
| `SplitView` pane region labels fixed "Sidebar"/"Inspector" | `split.rs:714` | VoiceOver says English names in other locales | small upstream patch, or wrap content in your own `role("region").label(..)` and `a11y_hidden` the split slot (M, unreachable) |
| No `EmptyState` component | grep: no `EmptyState` in `rune-kit` | songs/blocks/takes empties | compose `col().center()` + `icon` + `text` + `Button` (S) |
| `SortableList` has no example or gallery story | `grep -rn SortableList examples demo` → none; tests only | higher integration risk | spike first; the machine is unit-tested (`sortable/*_tests.rs`) |
| Pre-release churn | `CHANGELOG.md:1-6`, no releases, pin a rev | API drift | pin one dev rev; keep shell/overlays behind thin wrappers |
| Native vs drawn | kit draws every control (`controls/switch.rs:1-2,138`) | must match AppKit metrics by tokens | use `Metrics`/`Type`/`Radius`; verify with `--snap`/`--tree` against screenshots |
| Chord offsets are UTF-16 in the model, bytes in Rust | `SongDocument.swift:5-8,151-156` | corrupted marks on non-ASCII lyrics | store byte offsets in Rust (or convert at the boundary with a helper + tests) (S) |
| Doc-level undo for model ops (add/move/delete block) | Rune undoes per `TextEdit` only | spec's undoable reorder/delete | app-owned undo stack in the document model (M) |
| `SplitView` main pane is the only card | `split.rs:456-481` | console/sheet both want flat surfaces | `flat_main(true)`; style the console with `bg_base` yourself (S) |
| No "scroll without a bar" system-feel check | — | macOS "When scrolling" default may hide bars entirely | acceptable on macOS; add `Kit::scroll_bar` where you own the viewport |

## Open questions (need a build or maintainer)

1. Does `AppSpec::families = ("System Font", "ui-monospace")` actually resolve SF Pro and SF Mono on
   macOS, and how does it interact with `TextStyle::family(Named("System Font"))`? (Source supports
   `SystemFace::Ui`; the app-level family string path is unread — spike with `--snap`.)
2. `TextArea` inside an outer scroll: does `auto_grow(min, 10_000)` avoid its internal viewport, and
   does the caret stay visible when the outer view scrolls (`Tx::scroll_into_view`)?
3. For the chord overlay, do `measure_lines` baselines equal the `TextArea`'s drawn baselines at the
   same `TextStyle` and width (including `trak` tracking)?
4. `SplitView` + `Dialog` + `Menu` + `Popover` all mount through the same `layer` vector — is ordering
   with `SidebarPeek` and the 440 inspector stable when a dialog opens over a peeking sidebar?
5. `SortableList` in a `Sidebar`-sized 232 pt column with a drag image that must cross into the sheet:
   is `El::raise()` inside a clipped pane enough (the shell does it for peeks), or does the ghost need
   `build_layered`?
