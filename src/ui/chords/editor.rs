//! The floating chord surfaces: the drag ghost, the inline rename field, the Add Chord popover and
//! the chip context menu.
//!
//! Everything here lives in the overlay layer (window coordinates), so it escapes the sheet's
//! clipping panes. The inline field and popover are anchored from `Cx::window_layout` /
//! `Cx::caret`, which include the sheet's scroll offset.

use std::{cell::Cell, rc::Rc};

use rune::{Cx, El, Key, Pick, PointerButton, PointerEvent, Tx, col, el, row, text, text_input};
use rune_kit::{Button, ButtonVariant, ControlSize, MenuItem, Popover};

use crate::app::AppState;
use crate::theme::{self, metrics};
use crate::ui::chords::lane;

use super::DragState;

/// The drag gesture on a lane pill. Down arms, Move snaps to the nearest free character, Up
/// commits. Escape/cancel leaves the chord where it was.
pub(super) fn drag_chip(
    s: &mut AppState,
    line: usize,
    index: usize,
    name: &str,
    geometry: lane::FieldGeometry,
    drag: &mut rune::Drag,
    tx: &mut rune::Tx,
) {
    match drag.phase {
        rune::Phase::Down => {
            let point = drag.window_point();
            s.chords.selected = Some((line, index));
            s.chords.drag = Some(DragState {
                line,
                index,
                name: name.to_string(),
                start: point,
                point,
                target: None,
                moved: false,
            });
        }
        rune::Phase::Move => {
            let point = drag.window_point();
            let Some(state) = s.chords.drag.as_mut() else {
                return;
            };
            state.point = point;
            if !state.moved {
                let dx = point[0] - state.start[0];
                let dy = point[1] - state.start[1];
                if dx.hypot(dy) >= metrics::DRAG_THRESHOLD {
                    state.moved = true;
                }
            }
            if !state.moved {
                return;
            }
            let x = point[0] - geometry.window_x;
            // The text hit in a rail's gap can select the row above. Prefer the rail's row.
            let picked_row = Rc::new(Cell::new(None));
            let rail = Rc::clone(&picked_row);
            tx.element_at_in_with(
                "chord-decor",
                point[0],
                point[1],
                Pick::new().interactive(true),
                move |_: &mut AppState, hit, _| {
                    rail.set(hit.and_then(|hit| hit.data::<lane::VisualRow>().copied()));
                },
            );
            // Sample the row at its left edge in wrap mode, where a caret cannot be the
            // shared boundary at the right edge of one row and the start of another.
            let hit_x = geometry.wrap_width.map_or(point[0], |_| geometry.window_x);
            tx.text_offset_at(
                "lyrics",
                hit_x,
                point[1],
                move |s: &mut AppState, offset, _| {
                    resolve_drag(s, offset, x, geometry, picked_row.get());
                },
            );
        }
        rune::Phase::Up => {
            let cancelled = drag.cancelled();
            let Some(drag) = s.chords.drag.take() else {
                return;
            };
            if cancelled || !drag.moved {
                return;
            }
            // `drag.target` is stored the way `Chord::at` addresses a line — a byte relative to
            // its lyrics — so it goes straight to the move; the source chip is addressed by its
            // dragged index (#83), never by the first chord at its offset.
            let Some((to_line, to_at)) = drag.target else {
                return;
            };
            super::move_chord_at_index(s, drag.line, drag.index, to_line, to_at, tx);
        }
    }
}

/// Snap to the row under the pointer. The target remains a byte offset on the saved line.
pub(super) fn resolve_drag(
    s: &mut AppState,
    offset: Option<usize>,
    x: f32,
    geometry: lane::FieldGeometry,
    rail: Option<lane::VisualRow>,
) {
    let target = drag_target(s, offset, x, geometry, rail);
    if let Some(drag) = s.chords.drag.as_mut() {
        drag.target = target;
    }
}

fn drag_target(
    s: &AppState,
    offset: Option<usize>,
    x: f32,
    geometry: lane::FieldGeometry,
    rail: Option<lane::VisualRow>,
) -> Option<(usize, u32)> {
    let drag = s.chords.drag.as_ref()?;
    let text = &s.doc.edit.text;
    let line = rail
        .map(|row| row.paragraph)
        .or_else(|| offset.map(|offset| lane::paragraph_of_byte(text, offset)))?;
    let slot = lane::slot_for(s, line)?;
    let lyrics = lane::line_text(text, &slot);
    if lyrics.is_empty() {
        return None;
    }
    let style = lane::lyric_style(s);
    let caret = offset
        .unwrap_or(slot.lyrics_start)
        .saturating_sub(slot.lyrics_start);
    let row = rail
        .or_else(|| lane::cached_row(s, geometry, line, caret, lyrics.len()))
        .or_else(|| {
            lane::visual_rows(line, lyrics, geometry.wrap_width, style)
                .find(|row| row.contains(caret, lyrics.len()))
        })?;
    lyrics.get(row.start..row.end)?;
    let rel = if rail.is_some() || geometry.wrap_width.is_some() {
        row.column(lyrics, x, style)
    } else {
        row.start + lane::column_at(row.text(lyrics), x, caret - row.start, style)
    };
    let exclude = if drag.line == line {
        drag.index as isize
    } else {
        -1
    };
    lane::nearest_free(s, lyrics, row, rel, &drag.name, exclude)
        .map(|abs| (line, (abs - slot.lyrics_start) as u32))
}

/// Build floating chord editors and menus.
pub(super) fn layer(s: &AppState, cx: &mut Cx<AppState>) -> Vec<El> {
    let dark = crate::ui::dark(s, cx);
    let scheme = crate::ui::scheme(s);
    let mut layer = Vec::new();
    if let Some(ghost) = lane::ghost(s, dark) {
        layer.push(ghost);
    }
    if let Some(editor) = inline_editor(s, cx, scheme, dark) {
        layer.push(editor);
    }
    add_chord_popover(s, cx, scheme, dark, &mut layer);
    context_menu(s, scheme, dark, &mut layer);
    layer
}

fn inline_editor(s: &AppState, cx: &mut Cx<AppState>, scheme: usize, dark: bool) -> Option<El> {
    let edit = s.chords.editing.as_ref()?;
    let m = theme::SheetMetrics::new(s.text_scale);
    // The anchor comes from the chord's byte (`Tx::text_line` + `lane::chip_x`), so it also works
    // for an empty slot that has no chip highlight to read. The keyed anchor highlight is the
    // fallback for an editor restored without a handler (the dev scenes).
    let [x, y] = edit.anchor.or_else(|| {
        cx.window_layout("chord-editor-anchor").map(|rect| {
            [
                rect[0] - metrics::CHIP_INSET,
                rect[1] - m.lane_offset + (m.lane_offset - m.chip_h) * 0.5 - m.editor_lift,
            ]
        })
    })?;
    let label = if edit.edit.text.trim().is_empty() {
        "C"
    } else {
        edit.edit.text.trim()
    };
    // Content-sized from the current draft (the `C` placeholder while empty), recomputed every
    // frame: the left anchor stays put and only the right edge moves. The floor is caret room
    // only — the placeholder width plus padding already clears it, so the empty field stays
    // minimal (#82). The chord text size (#84) supplies the measure and the field's face.
    let style = lane::chord_style(s);
    let width = (lane::chip_width(label, style) + 16.0).max(24.0);
    let kit = theme::kit(scheme, dark);
    let ink = if edit.valid {
        kit.c.text_base
    } else {
        theme::record_red(dark)
    };
    let outline = if edit.valid {
        kit.c.border_focus
    } else {
        theme::record_red(dark)
    };
    let mut field = text_input(&edit.edit, style)
        .key("inline-chord-field")
        .absolute(x, y)
        .w(width)
        .h(m.editor_h)
        .px(6.0)
        .fill(kit.c.bg_base)
        .color(ink)
        .radius(m.chip_radius + 1.0)
        .border(1.0, outline)
        .autofocus()
        .select_all_on_focus(true)
        .on_edit(|s: &mut AppState| match s.chords.editing.as_mut() {
            Some(edit) => &mut edit.edit,
            None => &mut s.chords.scratch,
        })
        .on_input_change(|s: &mut AppState, _tx| {
            super::validate_edit(s);
        })
        .on_submit(|s: &mut AppState, tx: &mut Tx| {
            super::commit_edit(s, tx);
        })
        .on_input_key(|s: &mut AppState, ev, tx| {
            if ev.key == Key::Escape {
                super::cancel_edit(s, tx);
                true
            } else {
                false
            }
        })
        // Passive observers: an outside press dismisses without consuming the press, and a
        // focus loss that is not a press (Tab, programmatic focus) dismisses the same way.
        // `dismiss_edit` no-ops once the editor is gone, so the focus restore inside
        // commit/cancel cannot re-enter.
        .on_any_press(
            |s: &mut AppState, _button: PointerButton, p: PointerEvent, tx: &mut Tx| {
                if p.x < 0.0 || p.y < 0.0 || p.x > p.w || p.y > p.h {
                    super::dismiss_edit(s, tx);
                }
            },
        )
        .on_focus_change(|s: &mut AppState, focused: bool, tx: &mut Tx| {
            if !focused {
                super::dismiss_edit(s, tx);
            }
        });
    // Keep the field's name readable in screen readers; the chip itself is paint-only.
    field = field.label("Edit chord");
    Some(field)
}

fn add_chord_popover(
    s: &AppState,
    cx: &mut Cx<AppState>,
    scheme: usize,
    dark: bool,
    layer: &mut Vec<El>,
) {
    let Some(popover) = s.chords.popover.as_ref() else {
        return;
    };
    let kit = crate::ui::shell::kit(scheme, dark);
    let anchor = popover
        .target
        .and_then(|(line, index)| {
            cx.window_layout(&format!("chord-{line}-{index}"))
                .map(|rect| (rect[0], rect[1] + rect[3]))
        })
        .or_else(|| cx.caret("lyrics").map(|rect| (rect[0], rect[1] + rect[3])))
        .or_else(|| {
            cx.window_layout("lyrics")
                .map(|rect| (rect[0] + rect[2] * 0.5, rect[1] + rect[3] * 0.5))
        })
        .unwrap_or((120.0, 120.0));

    let mut body = col()
        .key("add-chord-body")
        .w_full()
        .min_w(0.0)
        .gap(12.0)
        .child(
            text("Add a chord")
                .key("add-chord-title")
                .font(theme::type_::title(kit))
                .color(kit.c.text_base),
        );

    // A boxed field: the sheet's own card tone inside the raised surface, a hairline border and
    // the system focus ring. The placeholder names the field before anything is typed.
    let field = text_input(&popover.edit, lane::chord_style(s))
        .key("add-chord-field")
        .label("Chord name")
        .single_line()
        .grow(1.0)
        .min_w(0.0)
        .h(26.0)
        .px(8.0)
        .fill(kit.c.surface_raised_base)
        .color(kit.c.text_base)
        .caret(kit.c.text_base, kit.selection())
        .placeholder("Chord name", kit.c.text_faint)
        .radius(kit.radius.sm)
        .border(1.0, kit.c.border_muted)
        .focus_ring(2.0, 2.0, kit.c.border_focus)
        .autofocus()
        .on_edit(|s: &mut AppState| match s.chords.popover.as_mut() {
            Some(popover) => &mut popover.edit,
            None => &mut s.chords.scratch,
        })
        .on_submit(|s: &mut AppState, tx: &mut Tx| {
            super::apply_popover(s, tx);
        });
    let set = Button::new("Set")
        .variant(ButtonVariant::Neutral)
        .control_size(ControlSize::Small)
        .on_press(|s: &mut AppState, tx: &mut Tx| {
            super::apply_popover(s, tx);
        })
        .build(kit)
        .key("add-chord-set");
    let clear = Button::new("Clear")
        .variant(ButtonVariant::Ghost)
        .control_size(ControlSize::Small)
        .on_press(|s: &mut AppState, tx: &mut Tx| {
            super::clear_popover(s, tx);
        })
        .build(kit)
        .key("add-chord-clear");
    body = body.child(
        row()
            .key("add-chord-field-row")
            .w_full()
            .gap(6.0)
            .items_center()
            .child(field)
            .child(set)
            .child(clear),
    );

    // A quiet palette: a tracked caption over left-aligned 24 pt rows, not a stack of buttons.
    let mut section = col().key("add-chord-chips").w_full().gap(6.0).child(
        text("CHIPS IN THIS SONG")
            .key("add-chord-chips-title")
            .font(theme::type_::section(kit))
            .color(kit.c.text_muted),
    );
    let names = super::chord_names(s);
    if names.is_empty() {
        section = section.child(
            text("No chords yet")
                .key("add-chord-empty")
                .font(theme::type_::label(kit))
                .color(kit.c.text_faint),
        );
    } else {
        let mut rows = col().key("add-chord-chip-list").w_full().gap(0.0);
        for (index, name) in names.into_iter().enumerate() {
            let label = name.clone();
            let ink = name.clone();
            rows = rows.child(
                Button::new(name)
                    .variant(ButtonVariant::Ghost)
                    .control_size(ControlSize::Small)
                    .label_with(move |font, color| {
                        row()
                            .key(format!("add-chord-chip-label-{index}"))
                            .w_full()
                            .child(text(ink.clone()).font(font).color(color))
                    })
                    .on_press(move |s: &mut AppState, tx: &mut Tx| {
                        super::apply_popover_name(s, &label, tx);
                    })
                    .build(kit)
                    .key(format!("add-chord-chip-{index}"))
                    .w_full()
                    .h(24.0),
            );
        }
        section = section.child(rows);
    }
    body = body.child(section);

    Popover::new("add-chord")
        .at(anchor.0, anchor.1)
        .label("Add a chord")
        .open(true)
        .width(300.0)
        .padding(16.0)
        .surface_fill(theme::surface::raised(scheme, dark))
        .on_close_tx(|s: &mut AppState, tx: &mut Tx| {
            s.chords.popover = None;
            tx.focus("lyrics", false);
        })
        .child(body)
        .build_overlay(kit, layer);
}

fn context_menu(s: &AppState, scheme: usize, dark: bool, layer: &mut Vec<El>) {
    let Some(context) = s.chords.context else {
        return;
    };
    let kit = crate::ui::shell::kit(scheme, dark);
    let exists = s
        .doc
        .song
        .as_ref()
        .and_then(|song| song.lines.get(context.line))
        .and_then(|line| line.chords.get(context.index))
        .is_some();
    if !exists {
        return;
    }
    let line = context.line;
    let index = context.index;
    let trigger = el()
        .key("chord-context-trigger")
        .absolute(context.point.x, context.point.y)
        .size(0.0, 0.0)
        .a11y_hidden();
    let menu = rune_kit::context_menu("chord-context", trigger, Some(context.point))
        .item(
            MenuItem::new("Edit Chord…")
                .key("chord-context-edit")
                .on_select_tx(move |s: &mut AppState, tx: &mut Tx| {
                    s.chords.context = None;
                    super::begin_edit(s, line, index, None, tx);
                }),
        )
        .item(
            MenuItem::new("Clear Chord")
                .key("chord-context-clear")
                .danger(true)
                .on_select_tx(move |s: &mut AppState, tx: &mut Tx| {
                    s.chords.context = None;
                    // Clear the right-clicked chip by index (#83), not the first at its offset.
                    if super::clear_chord_at_index(s, line, index) {
                        crate::ui::save::mark_dirty(s, tx);
                    }
                }),
        )
        .on_close(|s: &mut AppState| {
            s.chords.context = None;
        });
    menu.build_overlay(kit, layer);
}
