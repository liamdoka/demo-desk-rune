//! App-wide Settings (⌘,): the preferences that are not per-song.
//!
//! Per-song facts (key, tempo, capo, notes) stay in Song Details; this panel owns the lyric
//! typography, the default input channels and the click. Every change writes through
//! [`crate::store::Prefs`] so it survives a relaunch.

use crate::theme::type_;
use rune::{Cx, El, Tx, col, row, text};
use rune_kit::{Button, ButtonVariant, ControlSize, Kit, Switch};

use crate::app::AppState;
use crate::audio::capture::ChannelMode;

pub fn open(s: &mut AppState) {
    s.overlays.open(crate::ui::overlays::OverlayKey::Settings);
}

pub fn body(s: &AppState, k: &Kit) -> El {
    col()
        .key("settings-body")
        .w_full()
        .gap(18.0)
        .child(group(
            k,
            "LYRICS",
            col()
                .w_full()
                .gap(8.0)
                .child(toggle_row(
                    s,
                    k,
                    "Monospace lyrics",
                    "details-mono-toggle-settings",
                    s.mono_lyrics,
                    |s: &mut AppState| {
                        s.mono_lyrics = !s.mono_lyrics;
                        let mut prefs = crate::store::Prefs::open();
                        let _ = prefs.set_mono_lyrics(s.mono_lyrics);
                    },
                ))
                .child(text_size_row(s, k)),
        ))
        .child(group(
            k,
            "RECORDING",
            col()
                .w_full()
                .gap(8.0)
                .child(channels_row(s, k))
                .child(toggle_row(
                    s,
                    k,
                    "Click on record",
                    "settings-click-toggle",
                    s.console.click,
                    |s: &mut AppState| {
                        s.console.click = !s.console.click;
                        let mut prefs = crate::store::Prefs::open();
                        let _ = prefs.set_click_enabled(s.console.click);
                    },
                )),
        ))
        .child(
            text("Demo Desk 1.0.0")
                .key("settings-version")
                .font(type_::META)
                .color(k.c.text_faint),
        )
}

pub fn footer(s: &AppState, k: &Kit) -> El {
    let _ = s;
    row().w_full().justify_end().child(
        Button::new("Done")
            .variant(ButtonVariant::Submit)
            .control_size(ControlSize::Small)
            .on_press_tx(|s: &mut AppState, tx: &mut Tx| {
                s.overlays.close();
                tx.instant();
            })
            .build(k)
            .default_button()
            .key("settings-done"),
    )
}

fn group(k: &Kit, heading: &'static str, body: El) -> El {
    col()
        .w_full()
        .gap(6.0)
        .child(text(heading).font(type_::SECTION).color(k.c.text_muted))
        .child(body)
}

fn toggle_row(
    s: &AppState,
    k: &Kit,
    label: &'static str,
    key: &'static str,
    on: bool,
    toggle: fn(&mut AppState),
) -> El {
    let _ = s;
    row()
        .w_full()
        .justify_between()
        .center_y()
        .child(text(label).font(type_::LABEL).color(k.c.text_base))
        .child(
            Switch::new(on)
                .on_toggle(move |s: &mut AppState| toggle(s))
                .build(k)
                .label(label)
                .key(key),
        )
}

fn text_size_row(s: &AppState, k: &Kit) -> El {
    let mut row = row().w_full().gap(6.0).child(
        text("Text size")
            .font(type_::LABEL)
            .color(k.c.text_base)
            .grow(1.0),
    );
    for (label, scale) in [("Small", 0.9_f32), ("Default", 1.0), ("Large", 1.1)] {
        let active = (s.text_scale - scale).abs() < 0.01;
        row = row.child(
            Button::new(label)
                .variant(if active {
                    ButtonVariant::Contrast
                } else {
                    ButtonVariant::Outline
                })
                .control_size(ControlSize::Small)
                .on_press_tx(move |s: &mut AppState, tx: &mut Tx| {
                    s.text_scale = scale;
                    let mut prefs = crate::store::Prefs::open();
                    let _ = prefs.set_text_size(scale);
                    tx.instant();
                })
                .build(k)
                .key(format!("settings-size-{}", label.to_ascii_lowercase())),
        );
    }
    row
}

fn channels_row(s: &AppState, k: &Kit) -> El {
    let mut row = row().w_full().gap(6.0).child(
        text("Input channels")
            .font(type_::LABEL)
            .color(k.c.text_base)
            .grow(1.0),
    );
    for (label, mode) in [
        ("Stereo", ChannelMode::Stereo),
        ("Mix", ChannelMode::Mix),
        ("Left", ChannelMode::Left),
        ("Right", ChannelMode::Right),
    ] {
        let active = s.console.channels == mode;
        row = row.child(
            Button::new(label)
                .variant(if active {
                    ButtonVariant::Contrast
                } else {
                    ButtonVariant::Outline
                })
                .control_size(ControlSize::Small)
                .on_press_tx(move |s: &mut AppState, tx: &mut Tx| {
                    crate::ui::console::set_channel_mode(s, mode);
                    tx.instant();
                })
                .build(k)
                .key(format!("settings-channels-{}", mode.as_pref())),
        );
    }
    row
}

/// The settings body as a plain view, for tests.
pub fn standalone(s: &AppState, cx: &mut Cx<AppState>) -> El {
    let k = crate::ui::shell::kit_scaled(cx.system_dark(), s.text_scale);
    body(s, k)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::audio::capture::ChannelMode;
    use crate::ui::overlays::OverlayKey;
    use rune::{Env, Runtime};

    fn runtime() -> Runtime<AppState> {
        let env = Env {
            system_dark: true,
            scale: 2.0,
        };
        let mut rt = Runtime::new(AppState::default(), crate::ui::view, (1180.0, 760.0), env);
        rt.frame(0.0);
        rt
    }

    #[test]
    fn settings_opens_and_changes_lyrics_size_and_channels() {
        let mut rt = runtime();
        rt.update(crate::actions::open_settings);
        rt.frame(0.0);
        assert_eq!(rt.state.overlays.open, Some(OverlayKey::Settings));

        let mono = rt.state.mono_lyrics;
        rt.click("details-mono-toggle-settings");
        rt.frame(0.0);
        assert_ne!(rt.state.mono_lyrics, mono, "the mono switch flips");

        rt.click("settings-size-large");
        rt.frame(0.0);
        assert!((rt.state.text_scale - 1.1).abs() < 0.01, "large text");

        rt.click("settings-channels-mix");
        rt.frame(0.0);
        assert_eq!(rt.state.console.channels, ChannelMode::Mix);

        rt.click("settings-click-toggle");
        rt.frame(0.0);
        assert!(rt.state.console.click, "click turns on");

        rt.click("settings-done");
        rt.frame(0.0);
        assert_eq!(rt.state.overlays.open, None, "Done closes the dialog");
    }
}
