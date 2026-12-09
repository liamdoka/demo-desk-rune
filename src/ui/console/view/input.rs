//! Input & mix popover: device list, channel mode and the honest note about unavailable modes.
//!
//! The channel segments are every mode in [`ChannelMode::ALL`] order, with the ones the
//! installed capture backend cannot honour disabled — the same list, the same disabling
//! and the same note Settings shows, both read from the backend's one capability answer
//! (#50). A stored-but-unavailable choice stays selected and is explained, never
//! silently rewritten.

use rune::{El, Tx, col, el, icon, row, text};
use rune_kit::{Kit, Popover, SegmentedControl, State, glyphs};

use crate::app::AppState;
use crate::audio::capture::ChannelMode;
use crate::theme::{space, type_};

use super::super::{
    channel_mode_display_note, set_channel_mode, set_device, supported_channel_modes,
};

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
    let labels: Vec<&str> = ChannelMode::ALL.iter().map(|mode| mode.label()).collect();
    let supported = supported_channel_modes(s);
    let selected = ChannelMode::ALL
        .iter()
        .position(|mode| mode == &s.console.channels);
    let mut channels = SegmentedControl::new(&labels, selected)
        .label("Channels")
        .fit()
        .on_pick(|s: &mut AppState, index: usize, _tx: &mut Tx| {
            let _ = set_channel_mode(s, ChannelMode::ALL[index.min(3)]);
        });
    for (index, mode) in ChannelMode::ALL.iter().enumerate() {
        if !supported.contains(mode) {
            channels = channels.segment_state(index, State::Disabled);
        }
    }
    body = body
        .child(
            text("CHANNELS")
                .font(type_::SECTION)
                .color(k.c.text_faint)
                .mt(space::S1),
        )
        .child(channels.build(k).key("channel-modes"));
    if let Some(note) = channel_mode_display_note(s) {
        let refused = s.console.channel_mode_error.is_some();
        body = body.child(
            text(note)
                .key("channel-mode-note")
                .font(type_::META)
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
