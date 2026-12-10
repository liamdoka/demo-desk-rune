//! Input & mix popover: device list, channel mode and the honest note about unavailable modes.
//!
//! The channel segments are every mode in [`ChannelMode::ALL`] order, with the ones the
//! installed capture backend cannot honour disabled — the same list, the same disabling
//! and the same note Settings shows, both read from the backend's one capability answer
//! (#50). A stored-but-unavailable choice stays selected and is explained, never
//! silently rewritten.

use rune::{El, col, el, icon, row, text};
use rune_kit::{Kit, Popover, glyphs};

use crate::app::AppState;
use crate::theme::{space, type_};

use super::super::{channel_mode_display_note, set_device};

// --- input & mix popover ----------------------------------------------------

pub(super) fn overlay(s: &AppState, k: &Kit, layer: &mut Vec<El>) {
    if !s.console.input_open {
        return;
    }
    Popover::new("input-mix")
        .anchor_key("console-input")
        .title("Input & Mix")
        .open(true)
        .min_width(260.0)
        .on_close(|s: &mut AppState| s.console.input_open = false)
        .child(input_body(s, k))
        .build_overlay(k, layer);
}

pub(super) fn input_body(s: &AppState, k: &Kit) -> El {
    let mut body = col()
        .key("input-mix-body")
        .w_full()
        .gap(space::S2)
        .child(text("INPUT").font(type_::section(k)).color(k.c.text_faint))
        .child(device_row(
            k,
            None,
            "System Default",
            s.console.device.is_none(),
        ));
    for device in &s.console.devices {
        body = body.child(device_row(
            k,
            Some(device.id.clone()),
            &device.name,
            s.console.device.as_deref() == Some(device.id.as_str()),
        ));
    }
    body = body
        .child(
            text("CHANNELS")
                .font(type_::section(k))
                .color(k.c.text_faint)
                .mt(space::S1),
        )
        .child(crate::ui::recording_controls::channel_picker(
            s,
            k,
            "channel-modes",
            None,
        ));
    if let Some(note) = channel_mode_display_note(s) {
        let refused = s.console.channel_mode_error.is_some();
        body = body.child(
            text(note)
                .key("channel-mode-note")
                .font(type_::meta(k))
                .color(if refused {
                    k.c.danger.fg
                } else {
                    k.c.text_faint
                })
                .wrap(),
        );
    }
    body = body.child(
        text("Channel mode applies to the next take.")
            .font(type_::meta(k))
            .color(k.c.text_faint),
    );
    body
}

fn device_row(k: &Kit, id: Option<String>, name: &str, selected: bool) -> El {
    let key = match &id {
        Some(id) => format!("input-device-{id}"),
        None => "input-device-default".to_string(),
    };
    row()
        .key(key)
        .w_full()
        .h(28.0)
        .px(space::S1)
        .radius(k.radius.sm)
        .center_y()
        .justify_between()
        .fill(if selected {
            k.c.surface_raised_base
        } else {
            k.c.bg_base
        })
        .role("button")
        .label(name.to_string())
        .checked(selected)
        .on_press(move |s: &mut AppState| set_device(s, id.clone()))
        .child(
            text(name.to_string())
                .font(type_::label(k))
                .color(k.c.text_base)
                .truncate(),
        )
        .child(if selected {
            icon(&glyphs::CHECK, 12.0)
                .color(k.c.text_accent)
                .a11y_hidden()
        } else {
            el().size(12.0, 12.0).a11y_hidden()
        })
}
