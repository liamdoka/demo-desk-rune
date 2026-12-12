//! Application-wide appearance, lyrics, recording and shortcut settings.

use rune::{Align, Color, Cx, El, Icon, ScrollSpec, col, el, icon, row, text};
use rune_kit::shell::{SplitView, Toolbar};
use rune_kit::{
    Button, ButtonVariant, ControlSize, Kit, SegmentedControl, ShortcutRecorder, Slider, Switch,
};
use time::OffsetDateTime;

use crate::app::{AppState, Screen, SettingsTab};
#[cfg(test)]
use crate::audio::capture::ChannelMode;
use crate::domain::{LyricEditPolicy, format_timestamp, parse_timestamp};
use crate::store::SongSummary;
use crate::store::paths::ARCHIVE_TTL_DAYS;
use crate::theme::{self, space, type_};
use crate::ui::chrome;
use crate::ui::keycap;
use crate::ui::overlays::OverlayKey;
use time::Duration;

const RAIL_W: f32 = 224.0;
const CONTENT_W: f32 = 720.0;
/// Horizontal inset of the page inside the content column.
const PAGE_PAD: f32 = 40.0;

/// Open Settings (⌘,). The sheet and the console keep their document state; the screen replaces
/// the workspace until Done.
///
/// A live take owns the console: its only visible stop control and levels are in the workspace,
/// so opening Settings then would hide them. Like Focus Mode, entering is refused while capture
/// is in flight (starting, recording or finishing), announcing why. Returns whether the screen
/// opened.
pub fn open(s: &mut AppState, tx: &mut rune::Tx) -> bool {
    if s.console.capture.attempt().is_some() {
        tx.announce(
            crate::copy::ANNOUNCE_SETTINGS_OPEN_BLOCKED,
            rune::LiveRegion::Polite,
        );
        return false;
    }
    clear_workspace_transients(s);
    s.screen = Screen::Settings;
    true
}

/// Close the workspace's menu/popover/selection transients before its panes unmount.
///
/// These have key handlers of their own (Esc, row menus, chord chips) and are not visible on the
/// Settings screen. Leaving them set made the first Esc in Settings dismiss an invisible surface
/// instead of pressing Done (#48).
pub(super) fn clear_workspace_transients(s: &mut AppState) {
    s.overlays.close();
    s.overlays.more = false;
    s.library.menu = None;
    s.console.input_open = false;
    s.console.metronome_open = false;
    s.console.menu_take = None;
    s.console.take_context = None;
    s.console.take_info = None;
    s.chords.selected = None;
}

pub fn close(s: &mut AppState) {
    s.shortcuts.cancel_recording();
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

/// The whole screen: the settings toolbar over a rail and the selected page.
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
                .font(type_::title(k))
                .color(k.c.text_base),
        )
        .trailing(
            Button::new("Done")
                .variant(ButtonVariant::Submit)
                .control_size(ControlSize::Small)
                .on_press(done)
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
                        .children(header(s, k))
                        .child(page(s, k)),
                ),
        )
}

// --- rail --------------------------------------------------------------------

/// The rail: the preference pages at the top, About pinned to the foot.
///
/// Each page is a row of an icon and its label, on the kit's pressed fill when selected.
/// Hand-rolled rather than `Button` rows because a rail reads as a list, not a row of centred
/// buttons; the fills are the kit's own tokens, so it still behaves like one.
fn rail(s: &AppState, k: &Kit) -> El {
    let mut preferences = col().w_full().gap(2.0).child(
        text("Preferences")
            .font(type_::section(k))
            .color(k.c.text_faint)
            .px(space::S2)
            .h(20.0)
            .align_y(Align::Center),
    );
    for tab in SettingsTab::PREFERENCES {
        preferences = preferences.child(rail_item(s, k, tab));
    }

    col()
        .key("settings-rail")
        .role("radiogroup")
        .label("Settings pages")
        .focus_group()
        .w(RAIL_W)
        .h_full()
        .fill(k.c.bg_deep)
        .px(space::S3)
        .py(space::S3)
        .child(preferences)
        // One spacer, so the library tools and About sit on the rail's baseline.
        .child(el().grow(1.0))
        .child(rail_item(s, k, SettingsTab::RecentlyDeleted))
        .child(rail_item(s, k, SettingsTab::About))
}

fn rail_item(s: &AppState, k: &Kit, tab: SettingsTab) -> El {
    let selected = s.settings_tab == tab;
    row()
        .key(format!("settings-tab-{}", tab.key()))
        .w_full()
        .h(28.0)
        .px(space::S2)
        .gap(space::S2)
        .radius(k.radius.sm)
        .center_y()
        .fill(if selected {
            k.c.pressed
        } else {
            Color::TRANSPARENT
        })
        .hover_fill(k.c.hover)
        .press_fill(k.c.pressed)
        .role("radio")
        .label(tab.title())
        .checked(selected)
        // The group's roving focus enters on the selected page, as a tablist/radiogroup does.
        .focus_selected(selected)
        .focusable(true)
        .press_on_return()
        .focus_ring(2.0, 0.0, k.c.border_focus)
        .on_press(move |s: &mut AppState| {
            s.shortcuts.cancel_recording();
            s.settings_tab = tab;
        })
        .child(
            icon(tab_icon(tab), 14.0)
                .color(if selected {
                    k.c.icon_base
                } else {
                    k.c.icon_muted
                })
                .a11y_hidden(),
        )
        .child(text(tab.title()).font(type_::label(k)).color(if selected {
            k.c.text_base
        } else {
            k.c.text_muted
        }))
}

fn tab_icon(tab: SettingsTab) -> &'static Icon {
    match tab {
        SettingsTab::Appearance => &chrome::icons::APPEARANCE,
        SettingsTab::Lyrics => &chrome::icons::LYRICS,
        SettingsTab::Recording => &chrome::icons::MIC,
        SettingsTab::Shortcuts => &chrome::icons::KEYBOARD,
        SettingsTab::RecentlyDeleted => &chrome::icons::TRASH,
        SettingsTab::About => &chrome::icons::INFO,
    }
}

// --- page --------------------------------------------------------------------

/// The sticky page header: title and one-line description, on the page fill so the body scrolls
/// under it. The screen is short today, but a page that grows (Shortcuts) keeps its heading.
///
/// About uses its own centered header.
fn header(s: &AppState, k: &Kit) -> Option<El> {
    if s.settings_tab == SettingsTab::About {
        return None;
    }
    Some(page_header(s, k))
}

fn page_header(s: &AppState, k: &Kit) -> El {
    col()
        .key("settings-header")
        .w_full()
        .sticky_top(0.0)
        .fill(k.c.bg_base)
        .px(PAGE_PAD)
        .pt(28.0)
        .pb(16.0)
        .gap(4.0)
        .child(
            text(s.settings_tab.title())
                .key("settings-page-title")
                .font(type_::heading(k))
                .color(k.c.text_base),
        )
        .child(
            text(description(s.settings_tab))
                .font(type_::label(k))
                .color(k.c.text_muted)
                .wrap()
                .w_full(),
        )
}

fn description(tab: SettingsTab) -> &'static str {
    match tab {
        SettingsTab::Appearance => {
            "How Demo Desk looks. System follows the Mac's light or dark setting."
        }
        SettingsTab::Lyrics => {
            "The lyric sheet's type. Chords are character-anchored, so a monospace face keeps \
             every chip over its letter."
        }
        SettingsTab::Recording => {
            "Defaults for the next take. The input device lives in the console's Input & Mix."
        }
        SettingsTab::Shortcuts => {
            "Menu commands you can rebind, plus the fixed bare keys the window handles."
        }
        SettingsTab::RecentlyDeleted => {
            "Songs you delete stay here for 30 days, then are permanently removed."
        }
        SettingsTab::About => "Version, build and where your songs live.",
    }
}

fn page(s: &AppState, k: &Kit) -> El {
    let mut page = col()
        .key(format!("settings-pane-{}", s.settings_tab.key()))
        .w_full()
        .px(PAGE_PAD)
        .pb(40.0)
        .gap(28.0);

    match s.settings_tab {
        SettingsTab::Appearance => page = page.child(appearance(s, k)),
        SettingsTab::Lyrics => page = page.child(lyrics(s, k)),
        SettingsTab::Recording => page = page.child(recording(s, k)),
        SettingsTab::Shortcuts => page = page.child(shortcuts(s, k)),
        SettingsTab::RecentlyDeleted => page = page.child(recently_deleted(s, k)),
        SettingsTab::About => page = page.child(about(k)),
    }
    page
}

// --- pages -------------------------------------------------------------------

fn appearance(s: &AppState, k: &Kit) -> El {
    let selected = match s.appearance {
        rune::ColorScheme::System => 0,
        rune::ColorScheme::Light => 1,
        rune::ColorScheme::Dark => 2,
    };
    col()
        .w_full()
        .gap(28.0)
        .child(card_rows(
            k,
            vec![setting_row(
                k,
                "Colour scheme",
                "System follows the Mac. Light and Dark override it for the whole app.",
                segmented(
                    k,
                    &["System", "Light", "Dark"],
                    84.0,
                    selected,
                    "settings-appearance",
                    |s: &mut AppState, index, _tx| {
                        let scheme = match index {
                            1 => rune::ColorScheme::Light,
                            2 => rune::ColorScheme::Dark,
                            _ => rune::ColorScheme::System,
                        };
                        set_appearance(s, scheme);
                    },
                ),
                true,
            )],
        ))
        .child(section_with(k, "Theme", theme_grid(s, k)))
}

/// The colour schemes as swatch cards, three to a row, each previewing the current appearance.
///
/// The strip is the theme's own kit — workspace, card, control, text and accent — so a card
/// previews the background, surface, text and accent colours.
fn theme_grid(s: &AppState, k: &Kit) -> El {
    const COLUMNS: usize = 3;
    let count = crate::schemes::SCHEMES.len();
    let mut grid = col()
        .key("settings-themes")
        .role("radiogroup")
        .label("Theme")
        .focus_group()
        .w_full()
        .py(16.0)
        .gap(10.0);
    let mut start = 0;
    while start < count {
        let end = (start + COLUMNS).min(count);
        let mut line = row().w_full().gap(10.0);
        for index in start..end {
            line = line.child(theme_card(s, k, index));
        }
        // An invisible grower keeps the last row's cards the same width as every other row's.
        for _ in end..start + COLUMNS {
            line = line.child(el().grow(1.0));
        }
        grid = grid.child(line);
        start = end;
    }
    grid
}

fn theme_card(s: &AppState, k: &Kit, index: usize) -> El {
    let scheme = crate::schemes::SCHEMES
        .get(index)
        .unwrap_or(&crate::schemes::SCHEMES[crate::schemes::DEFAULT]);
    let selected = s.theme == index;
    let preview = theme::kit(index, k.dark);
    let strip = [
        preview.c.bg_deep,
        preview.c.bg_base,
        preview.c.layer_02,
        preview.c.text_base,
        preview.c.bg_accent,
    ];
    let mut swatch = row()
        .w_full()
        .h(26.0)
        .radius(4.0)
        .clip_rounded(4.0)
        // A frame keeps a dark theme's first swatches readable on a dark card, and a light
        // theme's last ones readable on a light one.
        .border(0.5, k.c.border_base);
    for color in strip {
        swatch = swatch.child(el().grow(1.0).h(26.0).fill(color).a11y_hidden());
    }

    col()
        .key(format!("settings-theme-{}", scheme.id))
        .grow(1.0)
        .px(6.0)
        .py(6.0)
        .gap(6.0)
        .radius(k.radius.md)
        .fill(if selected { k.c.layer_02 } else { k.c.layer_01 })
        .border(
            if selected { 1.5 } else { 0.5 },
            if selected {
                k.c.border_focus
            } else {
                k.c.border_muted
            },
        )
        .hover_fill(k.c.hover)
        .role("radio")
        .label(format!("{} theme", scheme.name))
        .checked(selected)
        .focus_selected(selected)
        .focusable(true)
        .press_on_return()
        .focus_ring(2.0, 0.0, k.c.border_focus)
        .on_press(move |s: &mut AppState| set_theme(s, index))
        .child(swatch)
        .child(
            row()
                .w_full()
                .h(22.0)
                .px(2.0)
                .justify_between()
                .center_y()
                .child(
                    text(scheme.name)
                        .font(type_::label(k))
                        .color(k.c.text_base)
                        .truncate(),
                )
                .children(selected.then(|| {
                    icon(&rune_kit::glyphs::CHECK, 12.0)
                        .color(k.c.icon_base)
                        .a11y_hidden()
                })),
        )
}

fn lyrics(s: &AppState, k: &Kit) -> El {
    col()
        .w_full()
        .gap(28.0)
        .child(section(
            k,
            "Type",
            vec![
                setting_row(
                    k,
                    "Monospace lyrics",
                    "Every letter takes the same width, so a chord sits exactly over its character.",
                    chrome::monospace_lyrics_switch(s, k, "settings-mono"),
                    false,
                ),
                setting_row(
                    k,
                    "Text size",
                    "Scales the lyric sheet and the window chrome.",
                    size_slider(
                        k,
                        "settings-size-lyrics",
                        "Text size",
                        s.text_scale,
                        set_lyrics_scale,
                    ),
                    false,
                ),
                setting_row(
                    k,
                    "Chord size",
                    "Scales the chord chips above the lyrics.",
                    size_slider(
                        k,
                        "settings-size-chords",
                        "Chord size",
                        s.chord_scale,
                        set_chord_scale,
                    ),
                    false,
                ),
                setting_row(
                    k,
                    "Wrap long lines",
                    "Continue lyrics and chords on the next row. Turn off to scroll sideways.",
                    Switch::new(s.wrap_lyrics)
                        .label("Wrap long lines")
                        .hide_label()
                        .on_toggle(|s: &mut AppState| {
                            s.wrap_lyrics = !s.wrap_lyrics;
                            let _ = crate::store::Prefs::open().set_wrap_lyrics(s.wrap_lyrics);
                        })
                        .build(k)
                        .key("settings-wrap-lyrics"),
                    true,
                ),
            ],
        ))
        .child(section(k, "Preview", vec![preview(s, k)]))
        .child(lyric_editing(s, k))
}

fn lyric_editing(s: &AppState, k: &Kit) -> El {
    let row = |key, title, help, field: fn(&mut LyricEditPolicy) -> &mut bool, last| {
        let mut policy = s.lyric_edit_policy;
        setting_row(
            k,
            title,
            help,
            Switch::new(*field(&mut policy))
                .label(title)
                .hide_label()
                .on_toggle(move |s: &mut AppState| {
                    let value = field(&mut s.lyric_edit_policy);
                    *value = !*value;
                    let _ = crate::store::Prefs::open().set_lyric_edit_policy(s.lyric_edit_policy);
                })
                .build(k)
                .key(key),
            last,
        )
    };
    section(
        k,
        "Chord Editing",
        vec![
            row(
                "settings-keep-replaced-chords",
                "Keep chords when replacing lyrics",
                "Move selected chords to the first new character. Turn off to remove chords with the replaced text.",
                |policy| &mut policy.keep_replaced,
                false,
            ),
            row(
                "settings-keep-line-chord-offsets",
                "Keep positions when replacing a whole line",
                "If replacement keeps chords, try to keep their original columns on a whole-line edit.",
                |policy| &mut policy.keep_whole_line_offsets,
                false,
            ),
            row(
                "settings-keep-deleted-chords",
                "Keep chords when deleting lyrics",
                "Move chords off deleted characters. Turn off to delete those chords as well.",
                |policy| &mut policy.keep_deleted,
                false,
            ),
            row(
                "settings-chords-follow-insertion",
                "Anchor chords to newly typed text",
                "When typing at a chord, put it on the first new character. Turn off to keep it with the existing text.",
                |policy| &mut policy.stick_at_insertion,
                false,
            ),
            row(
                "settings-carry-joined-chords",
                "Carry chords when joining lines",
                "Bring the second line’s chords with its lyrics.",
                |policy| &mut policy.carry_joined,
                false,
            ),
            row(
                "settings-paste-chords",
                "Paste chords with lyrics",
                "Include chords copied from the sheet. Turn off to paste lyrics only.",
                |policy| &mut policy.paste_chords,
                false,
            ),
            row(
                "settings-space-chords",
                "Automatically space chords",
                "Move overlapping chords when editing, pasting or opening a song. Turn off to keep their lyric anchors.",
                |policy| &mut policy.space_chords,
                true,
            ),
        ],
    )
}

/// One text-size control (#84): a Rune slider over the shared 80–130% grid with its percent
/// readout beside it. The slider's own label stays assistive-only (the row title beside it is
/// the visible label); its value text is the same percent, so VoiceOver hears "110%".
fn size_slider(
    k: &Kit,
    key: &'static str,
    label: &'static str,
    value: f32,
    apply: fn(&mut AppState, f32),
) -> El {
    let value = theme::snap_text_scale(value);
    row()
        .gap(space::S2)
        .center_y()
        .child(
            Slider::new(key, value)
                .range(theme::TEXT_SCALE_MIN..=theme::TEXT_SCALE_MAX)
                .step(theme::TEXT_SCALE_STEP)
                .label(label)
                .hide_label()
                .value_text(percent_text(value))
                .on_change(move |s: &mut AppState, next, _done| apply(s, next))
                .build(k),
        )
        .child(
            text(percent_text(value))
                .key(format!("{key}-value"))
                .font(type_::mono_caption(k))
                .color(k.c.text_muted)
                .w(36.0),
        )
}

/// The percent a size slider shows and announces, e.g. `110%`.
fn percent_text(scale: f32) -> String {
    format!(
        "{}%",
        (theme::snap_text_scale(scale) * 100.0).round() as i32
    )
}

/// Move the lyrics size: the sheet body and the window chrome follow it; chord chips do not.
pub fn set_lyrics_scale(s: &mut AppState, value: f32) {
    s.text_scale = theme::snap_text_scale(value);
    let mut prefs = crate::store::Prefs::open();
    let _ = prefs.set_lyrics_text_size(s.text_scale);
}

/// Move the chord size: chord chips (and their editors) follow it; lyrics and chrome do not.
pub fn set_chord_scale(s: &mut AppState, value: f32) {
    s.chord_scale = theme::snap_text_scale(value);
    let mut prefs = crate::store::Prefs::open();
    let _ = prefs.set_chord_text_size(s.chord_scale);
}

/// A live sample of the sheet in the chosen faces and sizes: a chord chip over two lyric lines
/// with a section rule between them, exactly as the sheet paints them. The chip keeps the fixed
/// chip height at every chord size, so the lyric lines only move with the lyrics size.
fn preview(s: &AppState, k: &Kit) -> El {
    let style = theme::body_style(s.text_scale, s.mono_lyrics);
    let chord = theme::chord_style(s.chord_scale);
    let chip_w = rune::text::measure("Am7", &[], chord, None).0 + theme::metrics::CHIP_INSET * 2.0;
    let rule = theme::section_color(crate::domain::SectionKind::Chorus, k.dark);
    col()
        .key("settings-preview")
        .w_full()
        .py(space::S2)
        .gap(6.0)
        .child(
            row()
                .key("settings-preview-chord")
                .w(chip_w)
                .h(theme::metrics::CHIP_H)
                .px(theme::metrics::CHIP_INSET)
                .radius(theme::metrics::CHIP_RADIUS)
                .fill(theme::chip_bg(k.dark))
                .center_y()
                .child(text("Am7").font(chord).color(k.c.text_base)),
        )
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
    let channel_note = crate::ui::console::channel_mode_display_note(s);
    let click_error = s.console.metronome_error.clone();

    let mut rows = vec![setting_row(
        k,
        "Input channels",
        "Stereo keeps both sides; Mix folds them; Left or Right takes one side.",
        super::recording_controls::channel_picker(s, k, "settings-channels-control", Some(96.0)),
        true,
    )];
    if let Some(note) = &channel_note {
        let refused = s.console.channel_mode_error.is_some();
        rows.push(
            row().key("channel-mode-note").w_full().py(space::S2).child(
                text(note.clone())
                    .font(type_::label(k))
                    .color(if refused {
                        k.c.danger.fg
                    } else {
                        k.c.text_muted
                    })
                    .wrap()
                    .w_full(),
            ),
        );
    }
    let mut start = vec![
        setting_row(
            k,
            "Recording countdown",
            "Show a three-second countdown before recording starts.",
            Switch::new(s.console.record_countdown)
                .label("Recording countdown")
                .hide_label()
                .on_toggle(|s: &mut AppState| {
                    let on = !s.console.record_countdown;
                    if s.console.prefs().set_record_countdown(on).is_ok() {
                        s.console.record_countdown = on;
                    }
                })
                .build(k)
                .key("settings-record-countdown"),
            false,
        ),
        setting_row(
            k,
            "Click on record",
            "Start the metronome with every take.",
            super::recording_controls::click_switch(s)
                .build(k)
                .label("Click on record")
                .key("settings-click"),
            click_error.is_none(),
        ),
    ];
    if let Some(error) = &click_error {
        start.push(
            row().key("metronome-error").w_full().py(space::S2).child(
                text(error.clone())
                    .font(type_::label(k))
                    .color(k.c.danger.fg)
                    .wrap()
                    .w_full(),
            ),
        );
    }
    col()
        .w_full()
        .gap(28.0)
        .child(section(k, "Input", rows))
        .child(section(k, "Take Start", start))
}

/// The shortcut page is the menu map, not a copy of it: groups and rows are generated from
/// [`crate::menus::COMMANDS`] so a new menu item appears here automatically. Menu rows record a
/// new chord through [`crate::shortcuts`]; bare context keys never live in the menu, so they stay
/// fixed in a section of their own from [`crate::keys::BARE_KEYS`].
fn shortcuts(s: &AppState, k: &Kit) -> El {
    let reset = Button::new("Reset All")
        .variant(ButtonVariant::Ghost)
        .control_size(ControlSize::Small)
        .disabled(!s.shortcuts.has_overrides())
        .on_press(crate::shortcuts::reset_all)
        .build(k)
        .key("settings-shortcuts-reset-all");
    let mut page = col().key("settings-shortcuts").w_full().gap(28.0).child(
        row()
            .w_full()
            .center_y()
            .gap(space::S2)
            .child(
                text("Click a shortcut, then press the new keys. Esc cancels; Backspace clears.")
                    .font(type_::meta(k))
                    .color(k.c.text_faint)
                    .grow(1.0)
                    .wrap(),
            )
            .child(reset),
    );
    if let Some(error) = s.shortcuts.error() {
        page = page.child(
            text(error.to_owned())
                .key("settings-shortcuts-error")
                .font(type_::meta(k))
                .color(k.c.danger.fg)
                .wrap(),
        );
    }
    for (heading, commands) in shortcut_groups() {
        page = page.child(section(k, heading, shortcut_rows(s, k, &commands)));
    }
    page.child(section(k, "Other keys", bare_key_rows(k)))
}

/// [`crate::menus::COMMANDS`] grouped by the menu each item lives in, in first-appearance order.
/// `None` is the application menu, which the page names "App" (macOS puts Settings… there).
fn shortcut_groups() -> Vec<(&'static str, Vec<&'static crate::menus::Command>)> {
    let mut groups: Vec<(&'static str, Vec<&'static crate::menus::Command>)> = Vec::new();
    for command in crate::menus::COMMANDS {
        let heading = command.menu.unwrap_or("App");
        match groups.iter_mut().find(|(name, _)| *name == heading) {
            Some((_, commands)) => commands.push(command),
            None => groups.push((heading, vec![command])),
        }
    }
    groups
}

fn shortcut_rows(s: &AppState, k: &Kit, commands: &[&crate::menus::Command]) -> Vec<El> {
    let last = commands.len().saturating_sub(1);
    commands
        .iter()
        .enumerate()
        .map(|(index, command)| shortcut_editor_row(s, k, command, index == last))
        .collect()
}

/// One editable menu command: its title, an optional per-row Reset, and the recorder.
fn shortcut_editor_row(s: &AppState, k: &Kit, command: &crate::menus::Command, last: bool) -> El {
    let id = command.id;
    let Some(state) = s.shortcuts.recorder(id) else {
        return shortcut_row::<&str>(k, command.title, &[], last);
    };
    let recorder = ShortcutRecorder::new(
        format!("settings-shortcut-record-{id}"),
        state,
        move |s: &mut AppState| s.shortcuts.recorder_mut(id),
    )
    .label(command.title)
    .width(176.0)
    .on_change(move |s: &mut AppState, next, tx: &mut rune::Tx| {
        crate::shortcuts::change(s, id, next, tx)
    })
    .build(k);
    let reset = s.shortcuts.is_custom(id).then(|| {
        Button::new("Reset")
            .variant(ButtonVariant::Ghost)
            .control_size(ControlSize::Small)
            .on_press(move |s: &mut AppState| crate::shortcuts::reset_one(s, id))
            .build(k)
            .key(format!("settings-shortcut-reset-{id}"))
    });
    row()
        .key(shortcut_key(command.title))
        .w_full()
        .py(12.0)
        .gap(space::S2)
        .justify_between()
        .center_y()
        .border_sides(
            [0.0, 0.0, if last { 0.0 } else { 0.5 }, 0.0],
            k.c.border_base,
        )
        .child(
            text(command.title)
                .font(type_::row_title(k))
                .color(k.c.text_base),
        )
        .child(
            row()
                .center_y()
                .gap(space::S1)
                .children(reset)
                .child(recorder),
        )
}

fn bare_key_rows(k: &Kit) -> Vec<El> {
    let last = crate::keys::BARE_KEYS.len().saturating_sub(1);
    crate::keys::BARE_KEYS
        .iter()
        .enumerate()
        .map(|(index, bare)| shortcut_row(k, bare.action, bare.keys, index == last))
        .collect()
}

/// A menu shortcut as the keycaps a menu shows: ⌘N, ⇧⌘F. `menu_keycaps` keeps the accelerator
/// names rather than translating the physical key through the current layout.
#[cfg(test)]
fn shortcut_caps(spec: &str) -> Vec<String> {
    spec.parse::<rune::Shortcut>()
        .map(|shortcut| shortcut.menu_keycaps())
        .unwrap_or_default()
}

/// The row's element key, derived from its visible label: `settings-shortcut-new-song`.
fn shortcut_key(label: &str) -> String {
    let mut key = String::from("settings-shortcut-");
    for c in label.chars() {
        if c.is_ascii_alphanumeric() {
            key.push(c.to_ascii_lowercase());
        } else if !key.ends_with('-') {
            key.push('-');
        }
    }
    key.trim_end_matches('-').to_owned()
}

fn shortcut_row<S: AsRef<str>>(k: &Kit, label: &str, caps: &[S], last: bool) -> El {
    row()
        .key(shortcut_key(label))
        .w_full()
        .py(12.0)
        .justify_between()
        .center_y()
        .border_sides(
            [0.0, 0.0, if last { 0.0 } else { 0.5 }, 0.0],
            k.c.border_base,
        )
        .child(text(label).font(type_::row_title(k)).color(k.c.text_base))
        .child(keycap::keycaps(k, caps))
}

fn recently_deleted(s: &AppState, k: &Kit) -> El {
    let busy = s.library.recovery_write.is_some();
    let mut page = col().key("settings-recently-deleted").w_full().gap(18.0);
    if s.library.recently_deleted.is_empty() {
        return page.child(recently_deleted_empty(k));
    }
    let last = s.library.recently_deleted.len().saturating_sub(1);
    let rows = s
        .library
        .recently_deleted
        .iter()
        .enumerate()
        .map(|(index, row)| recently_deleted_row(s, k, row, index == last))
        .collect();
    page = page.child(card_rows(k, rows)).child(
        row()
            .w_full()
            .justify_between()
            .center_y()
            .gap(space::S3)
            .child(
                text("Emptying Recently Deleted cannot be undone.")
                    .font(type_::meta(k))
                    .color(k.c.text_muted),
            )
            .child(
                Button::new("Empty Recently Deleted…")
                    .variant(ButtonVariant::Danger)
                    .control_size(ControlSize::Small)
                    .on_press(|s: &mut AppState| {
                        s.overlays.open(OverlayKey::ConfirmEmptyRecentlyDeleted);
                    })
                    .disabled(busy)
                    .build(k)
                    .key("recently-deleted-empty"),
            ),
    );
    page
}

fn recently_deleted_row(s: &AppState, k: &Kit, song: &SongSummary, last: bool) -> El {
    let id = song.id;
    let name = song.name.clone();
    let meta = deleted_meta(s.library.now, song.archived_at.as_deref());
    row()
        .key(format!("recently-deleted-{id}"))
        .role("group")
        .label(format!("Deleted song {name}"))
        .w_full()
        .py(14.0)
        .gap(space::S3)
        .center_y()
        .border_sides(
            [0.0, 0.0, if last { 0.0 } else { 0.5 }, 0.0],
            k.c.border_base,
        )
        .child(
            col()
                .grow(1.0)
                .min_w(0.0)
                .gap(3.0)
                .child(
                    text(song.name.clone())
                        .font(type_::row_title(k))
                        .color(k.c.text_base)
                        .truncate(),
                )
                .child(text(meta).font(type_::meta(k)).color(k.c.text_muted)),
        )
        .child(
            Button::new("Restore")
                .variant(ButtonVariant::Outline)
                .control_size(ControlSize::Small)
                .help(format!("Restore “{name}”"))
                .on_press(move |s: &mut AppState, tx: &mut rune::Tx| {
                    crate::ui::library::restore_deleted(s, tx, id);
                })
                .disabled(s.library.recovery_write.is_some())
                .build(k)
                .key(format!("recently-deleted-restore-{id}")),
        )
}

fn deleted_meta(now: OffsetDateTime, archived_at: Option<&str>) -> String {
    let Some(at) = archived_at.and_then(parse_timestamp) else {
        return "Deleted".to_owned();
    };
    let age = (now - at).whole_days().clamp(0, ARCHIVE_TTL_DAYS);
    let left = (ARCHIVE_TTL_DAYS - age).max(0);
    let when = match age {
        0 => "today".to_owned(),
        1 => "yesterday".to_owned(),
        days => format!("{days} days ago"),
    };
    match left {
        0 => format!("Deleted {when} · permanently deleted today"),
        1 => format!("Deleted {when} · 1 day left"),
        days => format!("Deleted {when} · {days} days left"),
    }
}

fn recently_deleted_empty(k: &Kit) -> El {
    col()
        .key("recently-deleted-empty")
        .w_full()
        .items_center()
        .py(56.0)
        .gap(space::S2)
        .child(
            icon(&chrome::icons::TRASH, 28.0)
                .color(k.c.icon_faint)
                .a11y_hidden(),
        )
        .child(
            text("No deleted songs")
                .font(type_::title(k))
                .color(k.c.text_base),
        )
        .child(
            text("Songs you delete will appear here.")
                .font(type_::label(k))
                .color(k.c.text_muted)
                .align(Align::Center),
        )
}

/// `--scene settings-recently-deleted`: two rows with their remaining retention window.
pub fn scene_recently_deleted(s: &mut AppState) {
    let now = OffsetDateTime::now_utc();
    let mut first = crate::domain::fixtures::small_song();
    first.name = "Half Light".to_owned();
    first.artist = Some("The Lantern Choir".to_owned());
    let mut second = crate::domain::fixtures::empty_song();
    second.name = "Long Way Down".to_owned();
    second.artist = Some("Ada".to_owned());
    let mut first = SongSummary::from_song(&first);
    first.archived_at = Some(format_timestamp(now - Duration::days(2)));
    let mut second = SongSummary::from_song(&second);
    second.archived_at = Some(format_timestamp(now - Duration::days(27)));
    s.library.recently_deleted = vec![first, second];
    s.library.now = now;
    let _ = open(s, &mut rune::Tx::default());
    s.settings_tab = SettingsTab::RecentlyDeleted;
}

/// `--scene settings-recently-deleted-empty`: the page with no deleted songs.
pub fn scene_recently_deleted_empty(s: &mut AppState) {
    let _ = open(s, &mut rune::Tx::default());
    s.settings_tab = SettingsTab::RecentlyDeleted;
}

fn about(k: &Kit) -> El {
    col()
        .key("settings-about")
        .w_full()
        .items_center()
        .pt(88.0)
        .pb(24.0)
        .gap(14.0)
        .child(
            icon(&chrome::icons::SONG, 40.0)
                .color(k.c.icon_muted)
                .a11y_hidden(),
        )
        .child(
            text("Demo Desk")
                .key("settings-about-name")
                .font(type_::heading(k))
                .color(k.c.text_base),
        )
        .child(
            text("Version 1.0.0")
                .key("settings-version")
                .font(type_::label(k))
                .color(k.c.text_muted),
        )
        .child(
            text("Lyrics, chords and takes stay on this Mac.")
                .font(type_::label(k))
                .color(k.c.text_faint)
                .align(Align::Center)
                .wrap()
                .max_w(360.0),
        )
}

// --- rows --------------------------------------------------------------------

/// A section: a heading over one card whose rows are hairline-separated.
fn section(k: &Kit, heading: &'static str, rows: Vec<El>) -> El {
    section_with(k, heading, rows_card(rows))
}

/// A card of rows with no heading: the page's title already says what it is.
fn card_rows(k: &Kit, rows: Vec<El>) -> El {
    col()
        .w_full()
        .radius(k.radius.md)
        .fill(k.c.layer_01)
        .border(0.5, k.c.border_muted)
        .px(20.0)
        .child(rows_card(rows))
}

fn rows_card(rows: Vec<El>) -> El {
    col().w_full().children(rows)
}

/// [`section`] with arbitrary card content (the theme grid) instead of rows.
fn section_with(k: &Kit, heading: &'static str, body: El) -> El {
    col()
        .w_full()
        .gap(10.0)
        .child(text(heading).font(type_::title(k)).color(k.c.text_base))
        .child(
            col()
                .w_full()
                .radius(k.radius.md)
                .fill(k.c.layer_01)
                .border(0.5, k.c.border_muted)
                .px(20.0)
                .child(body),
        )
}

/// One settings row: title and description on the left, the control on the right.
///
/// `last` drops the separator so the card ends cleanly; the separator is a 0.5 pt bottom border,
/// which snaps to one device pixel at any scale.
fn setting_row(k: &Kit, title: &'static str, help: &'static str, control: El, last: bool) -> El {
    row()
        .w_full()
        .py(16.0)
        .gap(space::S6)
        .center_y()
        .border_sides(
            [0.0, 0.0, if last { 0.0 } else { 0.5 }, 0.0],
            k.c.border_base,
        )
        .child(
            col()
                .grow(1.0)
                .min_w(0.0)
                .gap(4.0)
                .child(text(title).font(type_::row_title(k)).color(k.c.text_base))
                .child(
                    text(help)
                        .font(type_::label(k))
                        .color(k.c.text_muted)
                        .wrap()
                        .w_full(),
                ),
        )
        .child(control)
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

/// Writes the colour scheme and persists it by id (indices are not stable across releases).
pub fn set_theme(s: &mut AppState, index: usize) {
    let index = index.min(crate::schemes::SCHEMES.len().saturating_sub(1));
    s.theme = index;
    let mut prefs = crate::store::Prefs::open();
    let _ = prefs.set_theme(crate::schemes::id_at(index));
}

/// The stored appearance text as a scheme; anything unrecognised follows the system.
pub fn appearance_from_pref(text: &str) -> rune::ColorScheme {
    match text {
        "light" => rune::ColorScheme::Light,
        "dark" => rune::ColorScheme::Dark,
        _ => rune::ColorScheme::System,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::app::{Screen, SettingsTab};
    use crate::ui::overlays::OverlayKey;
    use rune::{Env, Key, KeyEvent, Mods, PhysicalKeyCode, Runtime};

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
        assert!(rt.find("settings-header").is_some(), "the page header");
        assert!(rt.find("settings-page-title").is_some());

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
    fn settings_is_refused_while_a_take_is_recording() {
        let capture = crate::ui::console::Capture::Recording {
            attempt: 4,
            started: 0.0,
            take_number: 1,
            target: None,
            plan: crate::ui::console::TakePlan {
                song: uuid::Uuid::nil(),
                section: None,
                section_title: crate::domain::ENTIRE_SONG.to_owned(),
                number: 1,
                file: "Takes/Take_1_recording.m4a".to_owned(),
                created_at: "2026-12-09T12:00:00Z".to_owned(),
            },
        };
        let mut s = AppState::default();
        s.console.capture = capture.clone();
        let mut rt = runtime(s);

        rt.update(crate::actions::open_settings);
        rt.frame(0.0);

        assert_eq!(
            rt.state.screen,
            Screen::Workspace,
            "the console stays visible"
        );
        assert_eq!(
            rt.state.console.capture, capture,
            "the take's state is unchanged"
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

        // About is the centred block, with no page header of its own.
        assert!(rt.find("settings-about").is_some());
        assert!(rt.find("settings-header").is_none());
    }

    /// The rail is one roving radio group: Tab enters on the selected page, arrows move the
    /// selection, and Tab leaves instead of stepping through every page.
    #[test]
    fn the_rail_is_one_tab_stop_and_arrows_change_pages() {
        let mut rt = runtime(AppState::default());
        rt.update(crate::actions::open_settings);
        rt.frame(0.0);

        let mut reached = false;
        for _ in 0..40 {
            rt.key(rune::KeyEvent {
                key: rune::Key::Tab,
                mods: rune::Mods::default(),
            });
            rt.frame(0.0);
            if rt.presented_focus_key() == Some("settings-tab-appearance") {
                reached = true;
                break;
            }
        }
        assert!(reached, "Tab reaches the selected page in the rail");

        rt.key(rune::KeyEvent {
            key: rune::Key::Down,
            mods: rune::Mods::default(),
        });
        rt.frame(0.0);
        assert_eq!(
            rt.state.settings_tab,
            SettingsTab::Lyrics,
            "Down moves the radio"
        );
        assert_eq!(rt.presented_focus_key(), Some("settings-tab-lyrics"));

        rt.key(rune::KeyEvent {
            key: rune::Key::Up,
            mods: rune::Mods::default(),
        });
        rt.frame(0.0);
        assert_eq!(
            rt.state.settings_tab,
            SettingsTab::Appearance,
            "Up moves back"
        );

        rt.key(rune::KeyEvent {
            key: rune::Key::Tab,
            mods: rune::Mods::default(),
        });
        rt.frame(0.0);
        assert_ne!(
            rt.presented_focus_key(),
            Some("settings-tab-lyrics"),
            "the radiogroup is one Tab stop, not one per page"
        );
    }

    #[test]
    fn recently_deleted_rows_restore_to_the_library() {
        let root = crate::testsupport::TempRoot::new("settings-restore-deleted");
        let store = crate::store::Store::with_root(root.path());
        let mut song = crate::domain::fixtures::empty_song();
        song.name = "Half Light".to_owned();
        song.archived_at = Some(crate::domain::format_timestamp(OffsetDateTime::now_utc()));
        store.create(&song).expect("seed deleted song");

        let mut s = AppState::default();
        s.doc.store = Some(store.clone());
        s.library.recently_deleted = vec![SongSummary::from_song(&song)];
        s.library.now = OffsetDateTime::now_utc();
        let mut rt = runtime(s);
        rt.update(crate::actions::open_settings);
        rt.frame(0.0);
        rt.click("settings-tab-recently-deleted");
        rt.frame(0.0);

        let row = format!("recently-deleted-{}", song.id);
        let restore = format!("recently-deleted-restore-{}", song.id);
        assert!(rt.find(&row).is_some(), "the deleted row is listed");
        rt.click(&restore);
        rt.frame(0.0);

        assert!(rt.state.library.recently_deleted.is_empty());
        assert_eq!(rt.state.library.songs.len(), 1, "the row returns");
        assert!(store.load(song.id).expect("restored").archived_at.is_none());
        assert!(
            rt.find("recently-deleted-empty").is_some(),
            "the page shows its empty state"
        );
    }

    #[test]
    fn emptying_recently_deleted_needs_confirmation_and_clears_the_rows() {
        let root = crate::testsupport::TempRoot::new("settings-empty-deleted");
        let store = crate::store::Store::with_root(root.path());
        let mut first = crate::domain::fixtures::empty_song();
        first.name = "First".to_owned();
        first.archived_at = Some(crate::domain::format_timestamp(OffsetDateTime::now_utc()));
        let mut second = crate::domain::fixtures::small_song();
        second.name = "Second".to_owned();
        second.archived_at = Some(crate::domain::format_timestamp(OffsetDateTime::now_utc()));
        store.create(&first).expect("seed first");
        store.create(&second).expect("seed second");

        let mut s = AppState::default();
        s.doc.store = Some(store.clone());
        s.library.recently_deleted = vec![
            SongSummary::from_song(&first),
            SongSummary::from_song(&second),
        ];
        s.library.now = OffsetDateTime::now_utc();
        let mut rt = runtime(s);
        rt.update(crate::actions::open_settings);
        rt.frame(0.0);
        rt.click("settings-tab-recently-deleted");
        rt.frame(0.0);

        rt.click("recently-deleted-empty");
        rt.frame(0.0);
        assert!(rt.find("confirm-empty-recently-deleted-dialog").is_some());
        assert_eq!(
            rt.state.library.recently_deleted.len(),
            2,
            "opening the confirm deletes nothing"
        );

        rt.click("confirm-empty-recently-deleted-accept");
        rt.frame(0.0);
        assert!(rt.state.library.recently_deleted.is_empty());
        assert!(!store.song_dir(first.id).exists());
        assert!(!store.song_dir(second.id).exists());
        assert!(rt.find("recently-deleted-empty").is_some());
    }

    #[test]
    fn the_shortcuts_page_is_generated_from_the_menu_map() {
        let mut rt = runtime(AppState::default());
        rt.update(crate::actions::open_settings);
        rt.frame(0.0);
        rt.click("settings-tab-shortcuts");
        rt.frame(0.0);

        assert!(rt.find("settings-shortcuts").is_some());
        for command in crate::menus::COMMANDS {
            let key = shortcut_key(command.title);
            assert!(
                rt.find(&key).is_some(),
                "{} appears from COMMANDS, not a copy of it",
                command.title
            );
        }
        for bare in crate::keys::BARE_KEYS {
            let key = shortcut_key(bare.action);
            assert!(
                rt.find(&key).is_some(),
                "{} is listed in the bare-key section",
                bare.action
            );
        }

        // The mounted page reads back the map's titles and keycaps, not a stale label.
        fn walk(node: &serde_json::Value, out: &mut Vec<String>) {
            if let Some(name) = node["name"].as_str() {
                out.push(name.to_owned());
            }
            for child in node["children"].as_array().into_iter().flatten() {
                walk(child, out);
            }
        }
        fn node<'a>(tree: &'a serde_json::Value, key: &str) -> Option<&'a serde_json::Value> {
            if tree["key"].as_str() == Some(key) {
                return Some(tree);
            }
            for child in tree["children"].as_array().into_iter().flatten() {
                if let Some(found) = node(child, key) {
                    return Some(found);
                }
            }
            None
        }
        let tree = rt.accessibility_json();
        let mut names = Vec::new();
        walk(&tree, &mut names);
        for command in crate::menus::COMMANDS {
            assert!(
                names.iter().any(|name| name == command.title),
                "{} is labelled on the page",
                command.title
            );
            let caps = shortcut_caps(command.shortcut);
            let recorder = node(&tree, &format!("settings-shortcut-record-{}", command.id))
                .unwrap_or_else(|| panic!("{} recorder is mounted", command.title));
            assert_eq!(
                recorder["value"],
                caps.join(" "),
                "{} shows its menu keycaps ({})",
                command.title,
                caps.join(" ")
            );
        }
        for bare in crate::keys::BARE_KEYS {
            assert!(
                names.iter().any(|name| name == bare.action),
                "{} is labelled on the page",
                bare.action
            );
            assert!(
                names.iter().any(|name| name == &bare.keys.join(" ")),
                "{} shows its keycaps",
                bare.action
            );
        }
    }

    #[test]
    fn a_shortcut_records_in_place_and_reset_restores_the_default() {
        let mut rt = runtime(AppState::default());
        rt.update(crate::actions::open_settings);
        rt.frame(0.0);
        rt.click("settings-tab-shortcuts");
        rt.frame(0.0);

        let save = crate::menus::COMMANDS
            .iter()
            .find(|command| command.id == "file.save")
            .expect("Save is a command");
        let default = save.shortcut.parse::<rune::Shortcut>().expect("default");

        rt.click("settings-shortcut-record-file.save");
        rt.frame(0.0);
        assert!(rt.state.shortcuts.recording(), "the row is recording");

        let mods = Mods {
            cmd: true,
            shift: true,
            ..Mods::default()
        };
        rt.key_with(
            KeyEvent {
                key: Key::Command('s'),
                mods,
            },
            PhysicalKeyCode::KeyS,
            Some('s'),
        );
        rt.frame(0.0);

        assert!(!rt.state.shortcuts.recording());
        assert_eq!(
            rt.state.shortcuts.shortcut(save),
            Some("shift+cmd+s".parse().expect("chord")),
            "the recorded chord is effective"
        );
        assert!(
            rt.find("settings-shortcut-reset-file.save").is_some(),
            "a custom row offers Reset"
        );

        rt.click("settings-shortcut-reset-file.save");
        rt.frame(0.0);
        assert_eq!(rt.state.shortcuts.shortcut(save), Some(default));
        assert!(rt.find("settings-shortcut-reset-file.save").is_none());
    }

    /// The page's groups are the menu map's own groups: every command appears exactly once,
    /// under its menu. Grouping by menu moves an item next to its menu siblings (Settings… after
    /// the File items), so order within a group, not across groups, follows `COMMANDS`.
    #[test]
    fn shortcut_groups_follow_the_menu_map() {
        let groups = shortcut_groups();
        let mut titles: Vec<&str> = groups
            .iter()
            .flat_map(|(_, commands)| commands.iter().map(|command| command.title))
            .collect();
        let mut expected: Vec<&str> = crate::menus::COMMANDS
            .iter()
            .map(|command| command.title)
            .collect();
        titles.sort_unstable();
        expected.sort_unstable();
        assert_eq!(titles, expected, "every command appears exactly once");

        for (heading, commands) in groups {
            assert!(!commands.is_empty(), "no empty menu group");
            for command in commands {
                assert_eq!(
                    command.menu.unwrap_or("App"),
                    heading,
                    "{} is grouped by its menu",
                    command.title
                );
            }
        }
    }

    #[test]
    fn the_panes_change_the_preferences_they_own() {
        let mut rt = runtime(AppState::default());
        rt.update(crate::actions::open_settings);
        rt.frame(0.0);

        // Appearance: a light override wins over the dark system appearance.
        rt.click("settings-appearance-control/segment1");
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

        // Lyrics: the size slider (keyboard stepping by one 5% stop) and the monospace switch.
        rt.click("settings-tab-lyrics");
        rt.frame(0.0);
        rt.update(|_, tx| tx.focus("settings-size-lyrics", true));
        rt.frame(0.0);
        for _ in 0..2 {
            rt.key(rune::KeyEvent {
                key: rune::Key::Right,
                mods: rune::Mods::default(),
            });
            rt.frame(0.0);
        }
        assert!((rt.state.text_scale - 1.1).abs() < 0.01, "large text");
        assert_eq!(
            rt.state.chord_scale, 1.0,
            "the lyrics slider leaves chords alone"
        );
        let mono = rt.state.mono_lyrics;
        rt.click("settings-mono");
        rt.frame(0.0);
        assert_ne!(rt.state.mono_lyrics, mono, "the mono switch flips");
        rt.click("settings-wrap-lyrics");
        rt.frame(0.0);
        assert!(!rt.state.wrap_lyrics, "long lines now scroll sideways");
        rt.click("settings-keep-replaced-chords");
        rt.frame(0.0);
        assert_eq!(
            rt.state.lyric_edit_policy,
            LyricEditPolicy {
                keep_replaced: false,
                ..LyricEditPolicy::default()
            },
            "one switch changes only its own editing rule"
        );

        // Recording: channels and the click.
        rt.click("settings-tab-recording");
        rt.frame(0.0);
        assert!(!rt.state.console.record_countdown);
        rt.click("settings-record-countdown");
        rt.frame(0.0);
        assert!(rt.state.console.record_countdown);
        assert!(
            !rt.state.console.click,
            "the countdown is independent of the click"
        );
        rt.click("settings-channels-control/segment1");
        rt.frame(0.0);
        assert_eq!(rt.state.console.channels, ChannelMode::Mix);
        rt.click("settings-click");
        rt.frame(0.0);
        assert!(rt.state.console.click, "the click turns on");
    }

    /// A backend that honours every channel mode, standing in for the native bridge
    /// (#50): the pickers must offer all four modes when this is installed.
    struct AllModesBackend {
        level: rune::Live<f32>,
        peaks: crate::audio::waveform::Peaks,
    }

    impl crate::audio::capture::Backend for AllModesBackend {
        fn supports_channel_mode(&self, _mode: crate::audio::capture::ChannelMode) -> bool {
            true
        }

        fn devices(&self) -> Vec<crate::audio::capture::InputDevice> {
            Vec::new()
        }

        fn permission(&self) -> rune::MicPermission {
            rune::MicPermission::Granted
        }

        fn request_permission(&self, callback: crate::audio::capture::PermissionCallback) {
            callback(rune::MicPermission::Granted);
        }

        fn start(
            &mut self,
            _config: &crate::audio::capture::CaptureConfig,
        ) -> Result<(), crate::audio::capture::CaptureError> {
            Ok(())
        }

        fn stop(
            &mut self,
        ) -> Result<crate::audio::capture::CapturedFile, crate::audio::capture::CaptureError>
        {
            Err(crate::audio::capture::CaptureError::NotRecording)
        }

        fn cancel(&mut self) {}

        fn state(&self) -> crate::audio::capture::CaptureState {
            crate::audio::capture::CaptureState::Idle
        }

        fn elapsed(&self) -> f64 {
            0.0
        }

        fn level(&self) -> rune::Live<f32> {
            self.level.clone()
        }

        fn peaks(&self) -> &crate::audio::waveform::Peaks {
            &self.peaks
        }
    }

    fn all_modes_backend() -> AllModesBackend {
        AllModesBackend {
            level: rune::Live::new(0.0),
            peaks: crate::audio::waveform::Peaks::default(),
        }
    }

    /// The a11y dump as text, for asserting a note's wording on a mounted surface.
    fn a11y_text(rt: &Runtime<AppState>) -> String {
        rt.accessibility_json().to_string()
    }

    /// #46: the console's Click switch and Settings' "Click on record" are the same
    /// preference. Toggling either one starts/stops the running metronome, is seen by
    /// the other surface, and persists for the next launch.
    #[test]
    fn the_click_switch_is_shared_between_settings_and_the_console() {
        let root = crate::testsupport::TempRoot::new("shared-click");
        let prefs_path = root.path().join("prefs.json");
        let mut state = AppState::default();
        state.console.prefs_path = Some(prefs_path.clone());
        let mut rt = runtime(state);

        // Console on: the click switch lives in the Metronome popover; the metronome sounds
        // and the choice persists.
        rt.click("console-metronome");
        rt.frame(0.0);
        assert!(
            rt.find("click-switch").is_some(),
            "the popover holds the switch"
        );
        rt.click("click-switch");
        rt.frame(0.0);
        assert!(rt.state.console.click, "console switch turns the click on");
        assert!(
            rt.state.console.metronome_running(),
            "the click is sounding"
        );
        assert!(
            crate::store::Prefs::at(&prefs_path).click_enabled(),
            "the console toggle persists"
        );

        // Settings off: the same switch, already showing on, stops the very stream the
        // console started and persists the off choice.
        rt.update(crate::actions::open_settings);
        rt.frame(0.0);
        rt.click("settings-tab-recording");
        rt.frame(0.0);
        assert!(
            rt.find("settings-click").is_some(),
            "the settings switch mounts"
        );
        rt.click("settings-click");
        rt.frame(0.0);
        assert!(
            !rt.state.console.click,
            "settings turns the shared click off"
        );
        assert!(
            !rt.state.console.metronome_running(),
            "settings stops the running metronome"
        );
        assert!(
            !crate::store::Prefs::at(&prefs_path).click_enabled(),
            "the settings toggle persists"
        );
        rt.click("settings-done");
        rt.frame(0.0);
        assert!(
            rt.find("console-metronome").is_some(),
            "the console chip returns with the workspace"
        );
        assert!(
            rt.find("click-switch").is_none(),
            "the switch only mounts inside the Metronome popover"
        );

        // Settings on again, then the console off: every leg drives the one state.
        rt.update(crate::actions::open_settings);
        rt.frame(0.0);
        rt.click("settings-tab-recording");
        rt.frame(0.0);
        rt.click("settings-click");
        rt.frame(0.0);
        assert!(rt.state.console.click, "settings turns the click on");
        assert!(
            rt.state.console.metronome_running(),
            "settings starts the metronome"
        );
        assert!(crate::store::Prefs::at(&prefs_path).click_enabled());
        rt.click("settings-done");
        rt.frame(0.0);
        rt.click("console-metronome");
        rt.frame(0.0);
        rt.click("click-switch");
        rt.frame(0.0);
        assert!(!rt.state.console.click, "the console turns it back off");
        assert!(!rt.state.console.metronome_running());
        assert!(!crate::store::Prefs::at(&prefs_path).click_enabled());
    }

    /// #50: Settings and the console's Input & Mix offer the same modes — the ones the
    /// installed backend declares — with the same inline note, and a stored mode the
    /// backend cannot honour is kept and explained rather than rewritten.
    #[test]
    fn both_channel_surfaces_offer_the_same_modes_with_the_same_note() {
        let root = crate::testsupport::TempRoot::new("shared-channels");
        let prefs_path = root.path().join("prefs.json");
        // A preference written by a build with the native backend.
        crate::store::Prefs::at(&prefs_path)
            .set_channel_mode("left")
            .expect("seed prefs");
        let mut state = AppState::default();
        state.console.prefs_path = Some(prefs_path.clone());
        state.console.channels = ChannelMode::Left;
        let mut rt = runtime(state);

        // Console surface (Recorder backend installed by default): all four segments
        // mount, Left/Right disabled, the shared note naming the unavailable modes and
        // saying the stored Left is kept.
        rt.click("console-input");
        rt.frame(0.0);
        for key in [
            "channel-modes/segment0",
            "channel-modes/segment1",
            "channel-modes/segment2",
            "channel-modes/segment3",
            "channel-mode-note",
        ] {
            assert!(rt.find(key).is_some(), "console popover misses {key}");
        }
        let note =
            crate::ui::console::channel_mode_note(&rt.state).expect("the stored Left is explained");
        assert!(note.contains("Left") && note.contains("kept"), "{note}");
        assert!(
            a11y_text(&rt).contains(&note),
            "the console shows the shared note"
        );
        rt.click("channel-modes/segment3");
        rt.frame(0.0);
        assert_eq!(
            rt.state.console.channels,
            ChannelMode::Left,
            "picking unavailable Right on the console changes nothing"
        );

        // Settings surface: the same segments, the same note, the same refusal.
        rt.update(crate::actions::open_settings);
        rt.frame(0.0);
        rt.click("settings-tab-recording");
        rt.frame(0.0);
        for key in [
            "settings-channels-control/segment0",
            "settings-channels-control/segment1",
            "settings-channels-control/segment2",
            "settings-channels-control/segment3",
            "channel-mode-note",
        ] {
            assert!(rt.find(key).is_some(), "settings pane misses {key}");
        }
        assert!(
            a11y_text(&rt).contains(&note),
            "settings shows the same note, word for word"
        );
        rt.click("settings-channels-control/segment3");
        rt.frame(0.0);
        assert_eq!(
            rt.state.console.channels,
            ChannelMode::Left,
            "picking unavailable Right in Settings changes nothing"
        );
        assert_eq!(
            crate::store::Prefs::at(&prefs_path)
                .channel_mode()
                .as_deref(),
            Some("left"),
            "neither surface rewrote the stored Left"
        );
        // An available pick in Settings is taken, persisted, and seen by the console.
        rt.click("settings-channels-control/segment1");
        rt.frame(0.0);
        assert_eq!(rt.state.console.channels, ChannelMode::Mix);
        assert_eq!(
            crate::store::Prefs::at(&prefs_path)
                .channel_mode()
                .as_deref(),
            Some("mix"),
            "the accepted settings pick persists"
        );
        rt.click("settings-done");
        rt.frame(0.0);

        // With a backend that honours every mode, both surfaces offer Left/Right and
        // the note goes away.
        rt.update(|s, _tx| {
            s.audio.capture.set_backend(Box::new(all_modes_backend()));
        });
        rt.frame(0.0);
        rt.click("console-input");
        rt.frame(0.0);
        assert!(rt.find("channel-modes/segment2").is_some());
        assert!(
            rt.find("channel-mode-note").is_none(),
            "all modes available"
        );
        rt.click("channel-modes/segment2");
        rt.frame(0.0);
        assert_eq!(rt.state.console.channels, ChannelMode::Left);
        assert_eq!(
            crate::store::Prefs::at(&prefs_path)
                .channel_mode()
                .as_deref(),
            Some("left"),
            "the console pick persists through the same prefs"
        );
        rt.update(crate::actions::open_settings);
        rt.frame(0.0);
        rt.click("settings-tab-recording");
        rt.frame(0.0);
        assert!(rt.find("channel-mode-note").is_none());
        rt.click("settings-channels-control/segment3");
        rt.frame(0.0);
        assert_eq!(
            rt.state.console.channels,
            ChannelMode::Right,
            "settings takes Right once the backend honours it"
        );
    }

    /// The laid-out rect of the element keyed `key`.
    fn rect_of(rt: &Runtime<AppState>, key: &str) -> [f32; 4] {
        rt.elements()
            .into_iter()
            .find(|e| e.key.as_deref() == Some(key) && !e.exiting)
            .unwrap_or_else(|| panic!("{key} is laid out"))
            .rect
    }

    fn focus_and_press(rt: &mut Runtime<AppState>, key: &str, press: rune::Key) {
        rt.update(|_, tx| tx.focus(key, true));
        rt.frame(0.0);
        rt.key(rune::KeyEvent {
            key: press,
            mods: rune::Mods::default(),
        });
        // The size change animates (the chrome springs between kits), so settle before
        // measuring the laid-out preview.
        rt.frame(1.0 / 60.0);
        rt.settle_all();
        rt.frame(0.0);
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
        let chord_before = rect_of(&rt, "settings-preview-chord");
        focus_and_press(&mut rt, "settings-size-lyrics", rune::Key::End);
        assert!(
            (rt.state.text_scale - 1.3).abs() < 0.01,
            "End jumps the lyrics slider to its maximum"
        );
        let large = rt
            .find("settings-preview-line-2")
            .expect("the preview line");
        assert!(
            large.1 > small.1,
            "the lyric sample grows with the lyrics size"
        );
        let chord_after = rect_of(&rt, "settings-preview-chord");
        assert!(
            (chord_after[2] - chord_before[2]).abs() < 0.5
                && (chord_after[3] - chord_before[3]).abs() < 0.5,
            "the preview chip does not follow the lyrics size: {chord_before:?} -> {chord_after:?}"
        );
        assert_eq!(rt.state.chord_scale, 1.0, "chords are untouched");
    }

    #[test]
    fn the_preview_chord_follows_only_the_chord_size() {
        let mut rt = runtime(AppState::default());
        rt.update(crate::actions::open_settings);
        rt.frame(0.0);
        rt.click("settings-tab-lyrics");
        rt.frame(0.0);

        let line_before = rt
            .find("settings-preview-line-2")
            .expect("the preview line");
        let chord_before = rect_of(&rt, "settings-preview-chord");
        focus_and_press(&mut rt, "settings-size-chords", rune::Key::End);
        assert!(
            (rt.state.chord_scale - 1.3).abs() < 0.01,
            "End jumps the chord slider to its maximum"
        );
        assert_eq!(rt.state.text_scale, 1.0, "the lyrics size is untouched");
        let chord_after = rect_of(&rt, "settings-preview-chord");
        assert!(
            chord_after[2] > chord_before[2] + 4.0,
            "the preview chip widens with the chord size: {chord_before:?} -> {chord_after:?}"
        );
        assert_eq!(
            chord_after[3],
            theme::metrics::CHIP_H,
            "the chip keeps its fixed height even at 130%"
        );
        let line_after = rt
            .find("settings-preview-line-2")
            .expect("the preview line");
        assert!(
            (line_after.1 - line_before.1).abs() < 0.5,
            "the lyric lines do not move with the chord size"
        );
    }

    #[test]
    fn the_chord_slider_jumps_to_the_pointer() {
        let mut rt = runtime(AppState::default());
        rt.update(crate::actions::open_settings);
        rt.frame(0.0);
        rt.click("settings-tab-lyrics");
        rt.frame(0.0);
        rt.frame(0.0);

        let slider = rect_of(&rt, "settings-size-chords");
        let y = slider[1] + slider[3] * 0.5;
        let x = slider[0] + slider[2] - 9.0;
        rt.pointer_down(x, y);
        rt.frame(0.0);
        assert!(
            rt.state.chord_scale > 1.2,
            "a press near the right end jumps the chord size up: {}",
            rt.state.chord_scale
        );
        rt.pointer_up(x, y);
        rt.frame(0.0);
        assert!(
            rt.state.chord_scale > 1.2,
            "the jump commits on release: {}",
            rt.state.chord_scale
        );
        assert_eq!(rt.state.text_scale, 1.0, "the lyrics size is untouched");
    }
}

#[cfg(test)]
mod theme_tests {
    use super::*;
    use crate::app::{Screen, SettingsTab};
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

    #[test]
    fn a_theme_card_switches_the_scheme() {
        let mut rt = runtime(AppState::default());
        rt.update(crate::actions::open_settings);
        rt.frame(0.0);
        assert_eq!(rt.state.screen, Screen::Settings);
        assert_eq!(rt.state.settings_tab, SettingsTab::Appearance);

        let gruvbox = crate::schemes::index("gruvbox");
        assert_ne!(gruvbox, crate::schemes::DEFAULT, "the registry has it");
        rt.click("settings-theme-gruvbox");
        rt.frame(0.0);
        assert_eq!(rt.state.theme, gruvbox, "the card selects the scheme");

        // The shell now paints with the scheme's kit.
        let painted = crate::theme::kit(crate::ui::scheme(&rt.state), true);
        let shipped = crate::theme::kit(crate::schemes::DEFAULT, true);
        assert_ne!(painted.c.bg_deep.hex(), shipped.c.bg_deep.hex());
        assert_eq!(
            painted.c.bg_deep.hex(),
            crate::theme::kit(gruvbox, true).c.bg_deep.hex()
        );
    }

    #[test]
    fn every_theme_card_is_mounted() {
        let mut rt = runtime(AppState::default());
        rt.update(crate::actions::open_settings);
        rt.frame(0.0);
        for scheme in crate::schemes::SCHEMES {
            assert!(
                rt.find(&format!("settings-theme-{}", scheme.id)).is_some(),
                "{} has a card",
                scheme.id
            );
        }
    }
}
