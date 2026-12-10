//! Metronome popover: the song's tempo and the click preference, moved off the footer.
//!
//! The popover is built for the shell's root overlay layer (see [`super::popover_layer`]); the
//! footer keeps only the chip that opens it. `set_click` remains the one path for the click
//! preference, so this surface and Settings still drive the same stored choice.

use rune::{El, col, el, icon, row, text, text_input};
use rune_kit::{ControlSize, IconButton, IconButtonVariant, Kit, Popover, glyphs};

use crate::app::AppState;
use crate::copy;
use crate::theme::{space, type_};

use super::super::{commit_bpm, nudge_bpm};

const POPOVER_KEY: &str = "metronome-popover";

pub(super) fn overlay(s: &AppState, k: &Kit, layer: &mut Vec<El>) {
    if !s.console.metronome_open {
        return;
    }
    Popover::new(POPOVER_KEY)
        .anchor_key("console-metronome")
        .title("Metronome")
        .open(true)
        .min_width(260.0)
        .on_close(|s: &mut AppState| s.console.metronome_open = false)
        .child(body(s, k))
        .build_overlay(k, layer);
}

fn body(s: &AppState, k: &Kit) -> El {
    col()
        .key("metronome-body")
        .w_full()
        .gap(space::S2)
        .child(text("TEMPO").font(type_::section(k)).color(k.c.text_faint))
        .child(tempo_row(s, k))
        .child(
            text("CLICK")
                .font(type_::section(k))
                .color(k.c.text_faint)
                .mt(space::S1),
        )
        .child(click_row(s, k))
}

fn tempo_row(s: &AppState, k: &Kit) -> El {
    row()
        .key("metronome")
        .w_full()
        .gap(space::S1)
        .center_y()
        .child(
            icon(&super::CLICK, 14.0)
                .color(k.c.icon_muted)
                .a11y_hidden(),
        )
        .child(
            el().key("bpm-field")
                .w(46.0)
                .h(24.0)
                .radius(k.radius.sm)
                .border(1.0, k.c.border_base)
                .fill(k.c.bg_base)
                .px(4.0)
                .center_y()
                .child(
                    text_input(&s.console.bpm_edit, type_::mono_body(k))
                        .key("bpm-input")
                        .w_full()
                        .single_line()
                        .label("Tempo (BPM)")
                        .color(k.c.text_base)
                        .on_edit(|s: &mut AppState| &mut s.console.bpm_edit)
                        .on_submit(|s: &mut AppState, _| commit_bpm(s))
                        .on_focus_change(|s: &mut AppState, focused, _| {
                            if !focused {
                                commit_bpm(s);
                            }
                        }),
                ),
        )
        .child(text(copy::BPM).font(type_::meta(k)).color(k.c.text_faint))
        .child(
            IconButton::new(&glyphs::MINUS)
                .variant(IconButtonVariant::GhostMuted)
                .control_size(ControlSize::Mini)
                .label("Slower")
                .on_press(|s: &mut AppState| nudge_bpm(s, -1))
                .build(k)
                .key("bpm-down"),
        )
        .child(
            IconButton::new(&glyphs::PLUS)
                .variant(IconButtonVariant::GhostMuted)
                .control_size(ControlSize::Mini)
                .label("Faster")
                .on_press(|s: &mut AppState| nudge_bpm(s, 1))
                .build(k)
                .key("bpm-up"),
        )
}

fn click_row(s: &AppState, k: &Kit) -> El {
    let on = s.console.click;
    row()
        .key("click-row")
        .w_full()
        .gap(space::S2)
        .center_y()
        .child(
            col()
                .grow(1.0)
                .min_w(0.0)
                .gap(2.0)
                .child(
                    text(if on { "Metronome on" } else { "Metronome off" })
                        .font(type_::label(k))
                        .color(k.c.text_base),
                )
                .child(
                    text(if on {
                        "The click starts with every take."
                    } else {
                        "No click will sound with the next take."
                    })
                    .font(type_::meta(k))
                    .color(k.c.text_muted)
                    .wrap(),
                ),
        )
        .child(
            crate::ui::recording_controls::click_switch(s)
                .label("Metronome")
                .hide_label()
                .control_size(ControlSize::Mini)
                .build(k)
                .key("click-switch"),
        )
}
