//! App-wide Settings (⌘,): a screen of its own, reached from the application menu.
//!
//! Per-song facts (key, tempo, capo, notes) stay in Song Details; this screen owns the
//! preferences that are not per-song. Every change writes through [`crate::store::Prefs`] and
//! takes effect on the next frame, so the sheet behind it is already updated when Done is pressed.
//!
//! The rail's panes are [`SettingsTab`]s. A pane is a list of groups, each a card of rows: the
//! same shapes the rest of the app uses, so the screen reads as part of it.

use rune::{Color, Cx, El, ScrollSpec, col, el, row, text};
use rune_kit::shell::{SplitView, Toolbar};
use rune_kit::{Button, ButtonVariant, ControlSize, Keybind, Kit, SegmentedControl, Switch};

use crate::app::{AppState, Screen, SettingsTab};
use crate::audio::capture::ChannelMode;
use crate::theme::{self, space, type_};
use crate::ui::{chrome, dark};

/// The rail's width, and the content column's readable width.
const RAIL_W: f32 = 208.0;
const CONTENT_W: f32 = 560.0;

/// Open Settings (⌘,). The sheet and the console keep their state; the screen replaces the
/// workspace until Done.
pub fn open(s: &mut AppState) {
    s.screen = Screen::Settings;
    s.overlays.close();
}

pub fn close(s: &mut AppState) {
    s.screen = Screen::Workspace;
}

/// Done (and Escape): back to the workspace, with the caret returned to the sheet.
///
/// The sheet unmounts while Settings is up, so the runtime's focus is gone with it; asking for
/// the field again waits for it to show on the next build, so the caret lands where it was.
pub fn done(s: &mut AppState, tx: &mut rune::Tx) {
    close(s);
    tx.focus_when_shown("lyrics", false);
}

/// The whole screen: the settings toolbar over a rail and the selected pane.
pub fn screen(s: &AppState, cx: &mut Cx<AppState>, k: &Kit) -> El {
    SplitView::new(body(s, cx, k))
        .toolbar(toolbar(k))
        .titlebar_inset(cx.titlebar_inset())
        .flat_main(true)
        .build(k)
}

fn toolbar(k: &Kit) -> Toolbar {
    Toolbar::new()
        .center(
            text("Settings")
                .key("settings-title")
                .font(type_::TITLE)
                .color(k.c.text_base),
        )
        .trailing(
            Button::new("Done")
                .variant(ButtonVariant::Submit)
                .control_size(ControlSize::Small)
                .on_press_tx(done)
                .build(k)
                .key("settings-done")
                .default_button(),
        )
}

fn body(s: &AppState, cx: &mut Cx<AppState>, k: &Kit) -> El {
    let scale = cx.env().scale;
    row()
        .key("settings-screen")
        .w_full()
        .h_full()
        .fill(k.c.bg_base)
        .child(rail(s, k))
        .child(chrome::vline(k, scale))
        .child(
            col()
                .key("settings-scroll")
                .grow(1.0)
                .min_w(0.0)
                .items_center()
                .scroll(ScrollSpec::default())
                .child(
                    col()
                        .key("settings-content")
                        .w_full()
                        .max_w(CONTENT_W)
                        .px(space::S6)
                        .py(28.0)
                        .gap(22.0)
                        .child(pane(s, k)),
                ),
        )
}

/// The category rail: left-aligned rows, the selected one on the kit's pressed fill.
///
/// Hand-rolled rather than `Button` rows because a rail reads as a list, not a row of centred
/// buttons; the hover and press fills are the kit's own tokens, so it still behaves like one.
fn rail(s: &AppState, k: &Kit) -> El {
    let mut rail = col()
        .key("settings-rail")
        .w(RAIL_W)
        .h_full()
        .fill(k.c.bg_deep)
        .px(space::S2)
        .py(space::S2)
        .gap(2.0);
    for tab in SettingsTab::ALL {
        let selected = s.settings_tab == tab;
        rail = rail.child(
            row()
                .key(format!("settings-tab-{}", tab.key()))
                .w_full()
                .h(28.0)
                .px(space::S2)
                .radius(k.radius.sm)
                .center_y()
                .fill(if selected {
                    k.c.pressed
                } else {
                    Color::TRANSPARENT
                })
                .hover_fill(k.c.hover)
                .press_fill(k.c.pressed)
                .role("button")
                .label(tab.title())
                .focusable(true)
                .press_on_return()
                .focus_ring(2.0, 0.0, k.c.border_focus)
                .on_press(move |s: &mut AppState| s.settings_tab = tab)
                .child(text(tab.title()).font(type_::LABEL).color(if selected {
                    k.c.text_base
                } else {
                    k.c.text_muted
                })),
        );
    }
    rail
}

fn pane(s: &AppState, k: &Kit) -> El {
    let (title, description) = match s.settings_tab {
        SettingsTab::Appearance => (
            "Appearance",
            "How Demo Desk looks. System follows the Mac's light or dark setting.",
        ),
        SettingsTab::Lyrics => (
            "Lyrics",
            "The lyric sheet's type. Chords are character-anchored, so a monospace face keeps \
             every chip over its letter.",
        ),
        SettingsTab::Recording => (
            "Recording",
            "Defaults for the next take. The input device lives in the console's Input & Mix.",
        ),
        SettingsTab::About => ("About", "Version and keyboard shortcuts."),
    };

    let mut pane = col()
        .key(format!("settings-pane-{}", s.settings_tab.key()))
        .w_full()
        .gap(20.0)
        .child(
            col()
                .w_full()
                .gap(4.0)
                .child(text(title).font(type_::HEADING).color(k.c.text_base))
                .child(
                    text(description)
                        .font(type_::LABEL)
                        .color(k.c.text_muted)
                        .wrap()
                        .w_full(),
                ),
        );

    match s.settings_tab {
        SettingsTab::Appearance => pane = pane.child(appearance(s, k)),
        SettingsTab::Lyrics => pane = pane.child(lyrics(s, k)),
        SettingsTab::Recording => pane = pane.child(recording(s, k)),
        SettingsTab::About => pane = pane.child(about(s, k)),
    }
    pane
}

// --- panes -------------------------------------------------------------------

fn appearance(s: &AppState, k: &Kit) -> El {
    let selected = match s.appearance {
        rune::ColorScheme::System => 0,
        rune::ColorScheme::Light => 1,
        rune::ColorScheme::Dark => 2,
    };
    group(
        k,
        "THEME",
        col().w_full().child(segmented(
            k,
            &["System", "Light", "Dark"],
            96.0,
            selected,
            "settings-theme",
            |s: &mut AppState, index, _tx| {
                let scheme = match index {
                    1 => rune::ColorScheme::Light,
                    2 => rune::ColorScheme::Dark,
                    _ => rune::ColorScheme::System,
                };
                set_appearance(s, scheme);
            },
        )),
    )
}

fn lyrics(s: &AppState, k: &Kit) -> El {
    let selected = text_size_index(s.text_scale);
    col()
        .w_full()
        .gap(20.0)
        .child(group(
            k,
            "TYPE",
            col()
                .w_full()
                .gap(14.0)
                .child(switch_row(
                    k,
                    "Monospace lyrics",
                    "Every letter takes the same width, so a chord sits exactly over its character.",
                    s.mono_lyrics,
                    "settings-mono",
                    |s: &mut AppState| {
                        s.mono_lyrics = !s.mono_lyrics;
                        let mut prefs = crate::store::Prefs::open();
                        let _ = prefs.set_mono_lyrics(s.mono_lyrics);
                    },
                ))
                .child(segmented_row(
                    k,
                    ChoiceRow {
                        label: "Text size",
                        help: "Small, Default or Large: scales the sheet and the window chrome.",
                        labels: &["Small", "Default", "Large"],
                        segment_w: 96.0,
                        prefix: "settings-size",
                    },
                    selected,
                    |s: &mut AppState, index, _tx| {
                        let scale = [0.9_f32, 1.0, 1.1][index.min(2)];
                        s.text_scale = scale;
                        let mut prefs = crate::store::Prefs::open();
                        let _ = prefs.set_text_size(scale);
                    },
                )),
        ))
        .child(group(k, "PREVIEW", preview(s, k)))
}

/// A live sample of the sheet in the chosen face and size: two lyric lines with a section rule
/// between them, exactly as the sheet paints them.
fn preview(s: &AppState, k: &Kit) -> El {
    let style = theme::body_style(s.text_scale, s.mono_lyrics);
    let rule = theme::section_color(crate::domain::SectionKind::Chorus, k.dark);
    col()
        .key("settings-preview")
        .w_full()
        .gap(6.0)
        .child(
            text("Over life's fate")
                .key("settings-preview-line-1")
                .font(style)
                .color(k.c.text_base),
        )
        .child(el().w_full().h(1.0).fill(rule.alpha(0.55)).a11y_hidden())
        .child(
            text("I know we never had much time")
                .key("settings-preview-line-2")
                .font(style)
                .color(k.c.text_base),
        )
}

fn recording(s: &AppState, k: &Kit) -> El {
    let selected = match s.console.channels {
        ChannelMode::Stereo => 0,
        ChannelMode::Mix => 1,
        ChannelMode::Left => 2,
        ChannelMode::Right => 3,
    };
    col().w_full().gap(20.0).child(group(
        k,
        "INPUT",
        col()
            .w_full()
            .gap(14.0)
            .child(segmented_row(
                k,
                ChoiceRow {
                    label: "Input channels",
                    help: "Stereo keeps both sides; Mix folds them; Left or Right takes one side.",
                    labels: &["Stereo", "Mix", "Left", "Right"],
                    segment_w: 84.0,
                    prefix: "settings-channels",
                },
                selected,
                |s: &mut AppState, index, _tx| {
                    let mode = [
                        ChannelMode::Stereo,
                        ChannelMode::Mix,
                        ChannelMode::Left,
                        ChannelMode::Right,
                    ][index.min(3)];
                    crate::ui::console::set_channel_mode(s, mode);
                },
            ))
            .child(switch_row(
                k,
                "Click on record",
                "Start the metronome with every take.",
                s.console.click,
                "settings-click",
                |s: &mut AppState| {
                    s.console.click = !s.console.click;
                    let mut prefs = crate::store::Prefs::open();
                    let _ = prefs.set_click_enabled(s.console.click);
                },
            )),
    ))
}

fn about(_s: &AppState, k: &Kit) -> El {
    let shortcuts = [
        ("New song", &["⌘", "N"] as &[&str]),
        ("Save", &["⌘", "S"]),
        ("Export lyrics", &["⌘", "E"]),
        ("Add chord", &["⌘", "K"]),
        ("Song details", &["⌘", "I"]),
        ("Record", &["⌘", "R"]),
        ("Search songs", &["⌘", "F"]),
        ("Focus mode", &["⇧", "⌘", "F"]),
        ("Settings", &["⌘", ","]),
    ];
    let mut keys = col().w_full().gap(0.0);
    for (label, caps) in shortcuts {
        keys = keys.child(
            row()
                .w_full()
                .h(26.0)
                .justify_between()
                .center_y()
                .child(text(label).font(type_::LABEL).color(k.c.text_muted))
                .child(Keybind::new(caps).build(k)),
        );
    }

    col()
        .w_full()
        .gap(20.0)
        .child(group(
            k,
            "VERSION",
            col()
                .w_full()
                .gap(4.0)
                .child(
                    text("Demo Desk 1.0.0")
                        .key("settings-version")
                        .font(type_::LABEL)
                        .color(k.c.text_base),
                )
                .child(
                    text("Built with Rune")
                        .font(type_::META)
                        .color(k.c.text_faint),
                ),
        ))
        .child(group(k, "SHORTCUTS", keys))
}

// --- rows --------------------------------------------------------------------

/// A card: an uppercase heading over a raised, ringed surface (the console's card shape).
fn group(k: &Kit, heading: &'static str, body: El) -> El {
    col()
        .w_full()
        .gap(6.0)
        .child(text(heading).font(type_::SECTION).color(k.c.text_muted))
        .child(chrome::card_surface(k, body))
}

fn switch_row(
    k: &Kit,
    label: &'static str,
    help: &'static str,
    on: bool,
    key: &'static str,
    toggle: fn(&mut AppState),
) -> El {
    row()
        .w_full()
        .gap(space::S6)
        .center_y()
        .child(
            col()
                .grow(1.0)
                .min_w(0.0)
                .gap(2.0)
                .child(text(label).font(type_::LABEL).color(k.c.text_base))
                .child(
                    text(help)
                        .font(type_::META)
                        .color(k.c.text_muted)
                        .wrap()
                        .w_full(),
                ),
        )
        .child(
            Switch::new(on)
                .on_toggle(move |s: &mut AppState| toggle(s))
                .build(k)
                .label(label)
                .key(key),
        )
}

/// A row of mutually exclusive choices: label, explanation, then the segmented control.
struct ChoiceRow {
    label: &'static str,
    help: &'static str,
    labels: &'static [&'static str],
    segment_w: f32,
    /// Element-key prefix; the control is `{prefix}-control`, its segments
    /// `{prefix}-control/segment{i}`.
    prefix: &'static str,
}

fn segmented_row(
    k: &Kit,
    row: ChoiceRow,
    selected: usize,
    pick: fn(&mut AppState, usize, &mut rune::Tx),
) -> El {
    // Stacked rather than label-left/control-right: four channel segments beside a long help
    // line do not fit, and a control squeezed by the row truncates its own labels ("Ste…").
    col()
        .w_full()
        .gap(8.0)
        .child(
            col()
                .w_full()
                .gap(2.0)
                .child(text(row.label).font(type_::LABEL).color(k.c.text_base))
                .child(
                    text(row.help)
                        .font(type_::META)
                        .color(k.c.text_muted)
                        .wrap()
                        .w_full(),
                ),
        )
        .child(segmented(
            k,
            row.labels,
            row.segment_w,
            selected,
            row.prefix,
            pick,
        ))
}

fn segmented(
    k: &Kit,
    labels: &[&str],
    segment_w: f32,
    selected: usize,
    prefix: &'static str,
    pick: fn(&mut AppState, usize, &mut rune::Tx),
) -> El {
    let mut control = SegmentedControl::new(labels, Some(selected))
        .segment_size(segment_w, 28.0)
        .on_pick(pick);
    for (index, label) in labels.iter().enumerate() {
        control = control.help(index, *label);
    }
    // The kit keys the segments `segment{index}` inside this control, so a test addresses one as
    // `{prefix}-control/segment{index}`.
    // Explicit per-segment widths, not `w_full`/`width`: those resolve to `Points`, where the
    // kit sizes the indicator from the labels' natural widths, so the pill sits left of its
    // label. `Segment` puts the indicator in the selected grid cell.
    control.build(k).key(format!("{prefix}-control"))
}

/// Writes the appearance, applies it to the native chrome, and persists it.
pub fn set_appearance(s: &mut AppState, scheme: rune::ColorScheme) {
    s.appearance = scheme;
    if let Some(handle) = &s.handle {
        handle.set_color_scheme(scheme);
    }
    let mut prefs = crate::store::Prefs::open();
    let _ = prefs.set_appearance(match scheme {
        rune::ColorScheme::System => "system",
        rune::ColorScheme::Light => "light",
        rune::ColorScheme::Dark => "dark",
    });
}

/// The stored appearance text as a scheme; anything unrecognised follows the system.
pub fn appearance_from_pref(text: &str) -> rune::ColorScheme {
    match text {
        "light" => rune::ColorScheme::Light,
        "dark" => rune::ColorScheme::Dark,
        _ => rune::ColorScheme::System,
    }
}

/// The text-size step index for a scale (0 small, 1 default, 2 large).
pub fn text_size_index(scale: f32) -> usize {
    if scale < 0.95 {
        0
    } else if scale > 1.05 {
        2
    } else {
        1
    }
}

/// The settings body as a plain view, for tests and scenes.
pub fn standalone(s: &AppState, cx: &mut Cx<AppState>) -> El {
    let k = crate::ui::shell::kit_scaled(dark(s, cx), s.text_scale);
    body(s, cx, k)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::app::{Screen, SettingsTab};
    use crate::ui::overlays::OverlayKey;
    use rune::{Env, Runtime};

    fn runtime(state: AppState) -> Runtime<AppState> {
        let env = Env {
            system_dark: true,
            scale: 2.0,
        };
        let mut rt = Runtime::new(state, crate::ui::view, (1180.0, 760.0), env);
        rt.frame(0.0);
        rt
    }

    /// A view that reports the resolved appearance, so `ui::dark` can be asserted from outside.
    fn dark_probe(s: &AppState, cx: &mut Cx<AppState>) -> El {
        if crate::ui::dark(s, cx) {
            el().key("resolved-dark")
        } else {
            el().key("resolved-light")
        }
    }

    #[test]
    fn settings_is_a_screen_and_done_returns_to_the_workspace() {
        let mut rt = runtime(AppState::default());
        rt.update(crate::actions::open_settings);
        rt.frame(0.0);

        assert_eq!(rt.state.screen, Screen::Settings);
        assert!(rt.find("settings-screen").is_some(), "the screen mounts");
        assert!(
            rt.find("workspace").is_none(),
            "the workspace is not built behind it"
        );
        assert!(rt.find("settings-rail").is_some());
        assert!(rt.find("settings-content").is_some());

        rt.click("settings-done");
        rt.frame(0.0);
        assert_eq!(rt.state.screen, Screen::Workspace);
        assert!(
            rt.find("workspace").is_some(),
            "Done restores the workspace"
        );
        assert!(rt.find("settings-screen").is_none());
    }

    #[test]
    fn a_workspace_command_leaves_settings_first() {
        let mut rt = runtime(AppState::default());
        rt.update(crate::actions::open_settings);
        rt.frame(0.0);
        assert_eq!(rt.state.screen, Screen::Settings);

        // ⌘I from the Song menu: the popover needs the toolbar button it anchors to, so the
        // command returns to the workspace before opening it.
        rt.update(crate::actions::song_details);
        rt.frame(0.0);
        assert_eq!(rt.state.screen, Screen::Workspace);
        assert_eq!(rt.state.overlays.open, Some(OverlayKey::SongDetails));
        assert!(
            rt.find("song-details-content").is_some(),
            "the popover is anchored to the mounted toolbar"
        );
    }

    #[test]
    fn the_rail_switches_panes() {
        let mut rt = runtime(AppState::default());
        rt.update(crate::actions::open_settings);
        rt.frame(0.0);
        assert!(rt.find("settings-pane-appearance").is_some());

        for tab in SettingsTab::ALL {
            rt.click(&format!("settings-tab-{}", tab.key()));
            rt.frame(0.0);
            assert_eq!(rt.state.settings_tab, tab);
            assert!(
                rt.find(&format!("settings-pane-{}", tab.key())).is_some(),
                "{} pane mounts",
                tab.title()
            );
        }
    }

    #[test]
    fn the_panes_change_the_preferences_they_own() {
        let mut rt = runtime(AppState::default());
        rt.update(crate::actions::open_settings);
        rt.frame(0.0);

        // Appearance: a light override wins over the dark system appearance.
        rt.click("settings-theme-control/segment1");
        rt.frame(0.0);
        assert_eq!(rt.state.appearance, rune::ColorScheme::Light);
        let env = Env {
            system_dark: true,
            scale: 2.0,
        };
        let mut probe = Runtime::new(
            AppState {
                appearance: rune::ColorScheme::Light,
                ..AppState::default()
            },
            dark_probe,
            (200.0, 100.0),
            env,
        );
        probe.frame(0.0);
        assert!(
            probe.find("resolved-light").is_some(),
            "Light wins over the system"
        );

        // Lyrics: size and the monospace switch.
        rt.click("settings-tab-lyrics");
        rt.frame(0.0);
        rt.click("settings-size-control/segment2");
        rt.frame(0.0);
        assert!((rt.state.text_scale - 1.1).abs() < 0.01, "large text");
        let mono = rt.state.mono_lyrics;
        rt.click("settings-mono");
        rt.frame(0.0);
        assert_ne!(rt.state.mono_lyrics, mono, "the mono switch flips");

        // Recording: channels and the click.
        rt.click("settings-tab-recording");
        rt.frame(0.0);
        rt.click("settings-channels-control/segment1");
        rt.frame(0.0);
        assert_eq!(rt.state.console.channels, ChannelMode::Mix);
        rt.click("settings-click");
        rt.frame(0.0);
        assert!(rt.state.console.click, "the click turns on");
    }

    #[test]
    fn the_preview_follows_the_text_size() {
        let mut rt = runtime(AppState::default());
        rt.update(crate::actions::open_settings);
        rt.frame(0.0);
        rt.click("settings-tab-lyrics");
        rt.frame(0.0);

        let small = rt
            .find("settings-preview-line-2")
            .expect("the preview line");
        rt.click("settings-size-control/segment2");
        rt.frame(0.0);
        let large = rt
            .find("settings-preview-line-2")
            .expect("the preview line");
        assert!(large.1 > small.1, "the sample grows with the text size");
    }
}
