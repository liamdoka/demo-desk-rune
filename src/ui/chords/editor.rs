//! The floating chord surfaces: the drag ghost, the inline rename field, the Add Chord popover and
//! the chip context menu.
//!
//! Everything here lives in the overlay layer (window coordinates), so it escapes the sheet's
//! clipping panes. The inline field and popover are anchored from `Cx::window_layout` /
//! `Cx::caret`, which include the sheet's scroll offset.

use rune::{Cx, El, Key, col, el, row, text, text_input};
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
            tx.text_offset_at(
                "lyrics",
                point[0],
                point[1],
                |s: &mut AppState, offset, _| {
                    if let Some(offset) = offset {
                        resolve_drag(s, offset);
                    }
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
            let Some((to_line, to_at)) = drag.target else {
                return;
            };
            let Some(from_at) = source_at(s, drag.line, drag.index) else {
                return;
            };
            if crate::ui::chords::move_chord(s, drag.line, from_at, to_line, to_at) {
                crate::ui::save::mark_dirty(s, tx);
            }
        }
    }
}

fn source_at(s: &AppState, line: usize, index: usize) -> Option<u32> {
    let slot = lane::slot_for(s, line)?;
    s.doc
        .song
        .as_ref()?
        .sections
        .get(slot.section)?
        .lines
        .get(slot.local)?
        .chords
        .get(index)
        .map(|chord| chord.at)
}

/// Snap the drag to the nearest free column on the paragraph under the pointer.
pub(super) fn resolve_drag(s: &mut AppState, offset: usize) {
    let text = s.doc.edit.text.clone();
    let line = lane::paragraph_of_byte(&text, offset);
    let Some(slot) = lane::slot_for(s, line) else {
        if let Some(drag) = s.chords.drag.as_mut() {
            drag.target = None;
        }
        return;
    };
    let lyrics = lane::line_text(&text, &slot).to_string();
    if lyrics.is_empty() {
        if let Some(drag) = s.chords.drag.as_mut() {
            drag.target = None;
        }
        return;
    }
    let Some(drag) = s.chords.drag.as_ref() else {
        return;
    };
    let name = drag.name.clone();
    let source = drag.line;
    let source_index = drag.index;
    let mut rel = offset
        .saturating_sub(slot.lyrics_start)
        .min(lyrics.len().saturating_sub(1));
    while rel > 0 && !lyrics.is_char_boundary(rel) {
        rel -= 1;
    }
    let exclude = if source == line {
        source_index as isize
    } else {
        -1
    };
    let target = lane::nearest_free(s, line, &lyrics, rel, &name, exclude, f32::INFINITY);
    if let Some(drag) = s.chords.drag.as_mut() {
        drag.target = target.map(|abs| (line, abs as u32));
    }
}

/// Build the overlay layer for U11's floating surfaces.
pub(super) fn layer(s: &AppState, cx: &mut Cx<AppState>) -> Vec<El> {
    let dark = cx.system_dark();
    let mut layer = Vec::new();
    if let Some(ghost) = lane::ghost(s, dark) {
        layer.push(ghost);
    }
    if let Some(editor) = inline_editor(s, cx, dark) {
        layer.push(editor);
    }
    add_chord_popover(s, cx, dark, &mut layer);
    context_menu(s, dark, &mut layer);
    layer
}

fn inline_editor(s: &AppState, cx: &mut Cx<AppState>, dark: bool) -> Option<El> {
    let edit = s.chords.editing.as_ref()?;
    // The anchor comes from the chord's byte (`Tx::text_line` + `lane::chip_x`), so it also works
    // for an empty slot that has no chip highlight to read. The keyed anchor highlight is the
    // fallback for an editor restored without a handler (the dev scenes).
    let [x, y] = edit.anchor.or_else(|| {
        cx.window_layout("chord-editor-anchor").map(|rect| {
            [
                rect[0] - metrics::CHIP_INSET,
                rect[1] - metrics::LANE_OFFSET + (metrics::LANE_OFFSET - metrics::CHIP_H) * 0.5
                    - 3.0,
            ]
        })
    })?;
    let label = if edit.edit.text.trim().is_empty() {
        "C"
    } else {
        edit.edit.text.trim()
    };
    let width = (lane::chip_width(label) + 16.0).max(78.0);
    let kit = theme::kit(dark);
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
    let mut field = text_input(&edit.edit, theme::type_::mono(11.0, 600.0))
        .key("inline-chord-field")
        .absolute(x, y)
        .w(width)
        .h(22.0)
        .px(6.0)
        .fill(kit.c.bg_base)
        .color(ink)
        .radius(metrics::CHIP_RADIUS + 1.0)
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
        .on_submit(|s: &mut AppState, tx| {
            super::commit_edit(s, tx);
        })
        .on_input_key(|s: &mut AppState, ev, tx| {
            if ev.key == Key::Escape {
                super::cancel_edit(s, tx);
                true
            } else {
                false
            }
        });
    // Keep the field's name readable in screen readers; the chip itself is paint-only.
    field = field.label("Edit chord");
    Some(field)
}

fn add_chord_popover(s: &AppState, cx: &mut Cx<AppState>, dark: bool, layer: &mut Vec<El>) {
    let Some(popover) = s.chords.popover.as_ref() else {
        return;
    };
    let kit = crate::ui::shell::kit(dark);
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

    let mut body = col().key("add-chord-content").w(300.0).gap(10.0).child(
        text("Add a chord")
            .font(theme::type_::TITLE)
            .color(kit.c.text_base),
    );

    let field = text_input(&popover.edit, theme::type_::MONO_CHIP)
        .key("add-chord-field")
        .label("Chord name")
        .w(110.0)
        .autofocus()
        .on_edit(|s: &mut AppState| match s.chords.popover.as_mut() {
            Some(popover) => &mut popover.edit,
            None => &mut s.chords.scratch,
        })
        .on_submit(|s: &mut AppState, tx| {
            super::apply_popover(s, tx);
        });
    let set = Button::new("Set")
        .variant(ButtonVariant::Neutral)
        .control_size(ControlSize::Small)
        .on_press_tx(|s: &mut AppState, tx| {
            super::apply_popover(s, tx);
        })
        .build(kit);
    let clear = Button::new("Clear")
        .variant(ButtonVariant::Ghost)
        .control_size(ControlSize::Small)
        .on_press_tx(|s: &mut AppState, tx| {
            super::clear_popover(s, tx);
        })
        .build(kit);
    body = body.child(
        row()
            .gap(6.0)
            .items_center()
            .child(field)
            .child(set)
            .child(clear),
    );

    let names = super::chord_names(s);
    if !names.is_empty() {
        body = body.child(
            text("CHIPS IN THIS SONG")
                .font(theme::type_::SECTION)
                .color(kit.c.text_muted),
        );
        let mut rows = col().gap(6.0).w_full();
        for name in names {
            let label = name.clone();
            rows = rows.child(
                Button::new(name)
                    .variant(ButtonVariant::Ghost)
                    .control_size(ControlSize::Small)
                    .on_press_tx(move |s: &mut AppState, tx| {
                        super::apply_popover_name(s, &label, tx);
                    })
                    .build(kit),
            );
        }
        body = body.child(rows);
    }

    Popover::new("add-chord")
        .at(anchor.0, anchor.1)
        .title("Add Chord")
        .open(true)
        .min_width(300.0)
        .on_close_tx(|s: &mut AppState, tx| {
            s.chords.popover = None;
            tx.focus("lyrics", false);
        })
        .child(body)
        .build_overlay(kit, layer);
}

fn context_menu(s: &AppState, dark: bool, layer: &mut Vec<El>) {
    let Some(context) = s.chords.context else {
        return;
    };
    let kit = crate::ui::shell::kit(dark);
    let Some(at) = s
        .doc
        .song
        .as_ref()
        .and_then(|song| {
            song.sections
                .get(lane::section_of_paragraph(s, context.line)?)
        })
        .and_then(|section| {
            section
                .lines
                .get(lane::local_of_paragraph(s, context.line)?)
        })
        .and_then(|line| line.chords.get(context.index))
        .map(|chord| chord.at)
    else {
        return;
    };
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
                .on_select_tx(move |s: &mut AppState, tx| {
                    s.chords.context = None;
                    super::begin_edit(s, line, index, None, tx);
                }),
        )
        .item(
            MenuItem::new("Clear Chord")
                .key("chord-context-clear")
                .danger(true)
                .on_select_tx(move |s: &mut AppState, tx| {
                    s.chords.context = None;
                    if super::clear_chord(s, line, at) {
                        crate::ui::save::mark_dirty(s, tx);
                    }
                }),
        )
        .on_close(|s: &mut AppState| {
            s.chords.context = None;
        });
    menu.build_overlay(kit, layer);
}
