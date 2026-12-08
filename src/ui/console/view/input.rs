//! Input & mix popover: device list, channel mode and the honest note about Left/Right.

use rune::{El, Tx, col, el, icon, row, text};
use rune_kit::{Kit, Popover, SegmentedControl, glyphs};

use crate::app::AppState;
use crate::audio::capture::ChannelMode;
use crate::theme::{space, type_};

use super::super::{set_channel_mode, set_device};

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
        .child(text("INPUT").font(type_::SECTION).color(k.c.text_faint))
        .child(device_row(
            s,
            k,
            None,
            "System Default",
            s.console.device.is_none(),
        ));
    for device in &s.console.devices {
        body = body.child(device_row(
            s,
            k,
            Some(device.id.clone()),
            &device.name,
            s.console.device.as_deref() == Some(device.id.as_str()),
        ));
    }
    let channels = match s.console.channels {
        ChannelMode::Stereo | ChannelMode::Left | ChannelMode::Right => 0,
        ChannelMode::Mix => 1,
    };
    body = body
        .child(
            text("CHANNELS")
                .font(type_::SECTION)
                .color(k.c.text_faint)
                .mt(space::S1),
        )
        .child(
            SegmentedControl::new(&["Stereo", "Mix to mono"], Some(channels))
                .label("Channels")
                .fit()
                .on_pick(|s: &mut AppState, index: usize, _tx: &mut Tx| {
                    set_channel_mode(
                        s,
                        if index == 0 {
                            ChannelMode::Stereo
                        } else {
                            ChannelMode::Mix
                        },
                    );
                })
                .build(k)
                .key("channel-modes"),
        )
        .child(
            text(
                "Left and Right need the alternative capture backend, so they are hidden for now.",
            )
            .font(type_::META)
            .color(k.c.text_faint)
            .wrap(),
        )
        .child(
            text("Channel mode applies to the next take.")
                .font(type_::META)
                .color(k.c.text_faint),
        );
    body
}

fn device_row(_s: &AppState, k: &Kit, id: Option<String>, name: &str, selected: bool) -> El {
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
                .font(type_::LABEL)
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
