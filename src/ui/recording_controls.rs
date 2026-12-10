use rune::El;
use rune_kit::{Kit, SegmentedControl, State, Switch};

use crate::app::AppState;
use crate::audio::capture::ChannelMode;
use crate::ui::console;

pub(super) fn channel_picker(
    s: &AppState,
    k: &Kit,
    key: &'static str,
    segment_width: Option<f32>,
) -> El {
    let labels = ChannelMode::ALL.map(ChannelMode::label);
    let supported = console::supported_channel_modes(s);
    let selected = ChannelMode::ALL
        .iter()
        .position(|mode| *mode == s.console.channels);
    let mut picker =
        SegmentedControl::new(&labels, selected).on_pick(|s: &mut AppState, index, _| {
            if let Some(&mode) = ChannelMode::ALL.get(index) {
                console::set_channel_mode(s, mode);
            }
        });

    picker = match segment_width {
        Some(width) => picker.segment_size(width, 28.0),
        None => picker.fit().label("Channels"),
    };
    for (index, mode) in ChannelMode::ALL.iter().enumerate() {
        if segment_width.is_some() {
            picker = picker.help(index, labels[index]);
        }
        if !supported.contains(mode) {
            picker = picker.segment_state(index, State::Disabled);
        }
    }
    picker.build(k).key(key)
}

pub(super) fn click_switch(s: &AppState) -> Switch {
    Switch::new(s.console.click).on_toggle(|s: &mut AppState| {
        console::set_click(s, !s.console.click);
    })
}
