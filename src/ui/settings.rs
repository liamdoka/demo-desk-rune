//! App-wide Settings (⌘,): a screen of its own, reached from the application menu.
//!
//! Per-song facts (key, tempo, capo, notes) stay in Song Details; this screen owns the
//! preferences that are not per-song. Every change writes through [`crate::store::Prefs`] and
//! takes effect on the next frame, so the sheet behind it is already updated when Done is pressed.
//!
//! The layout follows OpenCode Desktop's settings screen: a rail of grouped, iconed pages, a
//! sticky page header (title + one-line description), and one card per section whose rows are
//! copy on the left and the control on the right, separated by hairlines. A page that is a list
//! of facts (Shortcuts, About) uses the same grammar so the screen reads as one surface.

use rune::{Align, Color, Cx, El, Icon, ScrollSpec, col, el, icon, row, text};
use rune_kit::shell::{SplitView, Toolbar};
use rune_kit::{Button, ButtonVariant, ControlSize, Keybind, Kit, SegmentedControl, Switch};

use crate::app::{AppState, Screen, SettingsTab};
use crate::audio::capture::ChannelMode;
use crate::theme::{self, space, type_};
use crate::ui::{chrome, dark};

/// The rail's width, and the content column's readable width (OpenCode uses 256 / 728).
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
fn clear_workspace_transients(s: &mut AppState) {
    s.overlays.close();
    s.overlays.more = false;
    s.library.menu = None;
    s.console.input_open = false;
    s.console.menu_take = None;
    s.console.take_context = None;
    s.chords.selected = None;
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
            .font(type_::SECTION)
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
        // One spacer, so About sits on the rail's baseline instead of floating under the pages.
        .child(el().grow(1.0))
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
        .on_press(move |s: &mut AppState| s.settings_tab = tab)
        .child(
            icon(tab_icon(tab), 14.0)
                .color(if selected {
                    k.c.icon_base
                } else {
                    k.c.icon_muted
                })
                .a11y_hidden(),
        )
        .child(text(tab.title()).font(type_::LABEL).color(if selected {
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
        SettingsTab::About => &chrome::icons::INFO,
    }
}

// --- page --------------------------------------------------------------------

/// The sticky page header: title and one-line description, on the page fill so the body scrolls
/// under it. The screen is short today, but a page that grows (Shortcuts) keeps its heading.
///
/// About has none: its centred block is the page, as OpenCode's About is.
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
                .font(type_::HEADING)
                .color(k.c.text_base),
        )
        .child(
            text(description(s.settings_tab))
                .font(type_::LABEL)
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
            "Every menu command and its key, plus the bare keys the window handles."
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
        SettingsTab::Shortcuts => page = page.child(shortcuts(k)),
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
/// shows what picking it does, not just its accent. OpenCode's picker uses the same five slots.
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
                        .font(type_::LABEL)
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
                    Switch::new(s.mono_lyrics)
                        .on_toggle(|s: &mut AppState| {
                            s.mono_lyrics = !s.mono_lyrics;
                            let mut prefs = crate::store::Prefs::open();
                            let _ = prefs.set_mono_lyrics(s.mono_lyrics);
                        })
                        .build(k)
                        .label("Monospace lyrics")
                        .key("settings-mono"),
                    false,
                ),
                setting_row(
                    k,
                    "Text size",
                    "Small, Default or Large: scales the sheet and the window chrome.",
                    segmented(
                        k,
                        &["Small", "Default", "Large"],
                        84.0,
                        text_size_index(s.text_scale),
                        "settings-size",
                        |s: &mut AppState, index, _tx| {
                            let scale = [0.9_f32, 1.0, 1.1][index.min(2)];
                            s.text_scale = scale;
                            let mut prefs = crate::store::Prefs::open();
                            let _ = prefs.set_text_size(scale);
                        },
                    ),
                    true,
                ),
            ],
        ))
        .child(section(k, "Preview", vec![preview(s, k)]))
}

/// A live sample of the sheet in the chosen face and size: two lyric lines with a section rule
/// between them, exactly as the sheet paints them.
fn preview(s: &AppState, k: &Kit) -> El {
    let style = theme::body_style(s.text_scale, s.mono_lyrics);
    let rule = theme::section_color(crate::domain::SectionKind::Chorus, k.dark);
    col()
        .key("settings-preview")
        .w_full()
        .py(space::S2)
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
    section(
        k,
        "Input",
        vec![
            setting_row(
                k,
                "Input channels",
                "Stereo keeps both sides; Mix folds them; Left or Right takes one side.",
                segmented(
                    k,
                    &["Stereo", "Mix", "Left", "Right"],
                    76.0,
                    selected,
                    "settings-channels",
                    |s: &mut AppState, index, _tx| {
                        let mode = [
                            ChannelMode::Stereo,
                            ChannelMode::Mix,
                            ChannelMode::Left,
                            ChannelMode::Right,
                        ][index.min(3)];
                        crate::ui::console::set_channel_mode(s, mode);
                    },
                ),
                false,
            ),
            setting_row(
                k,
                "Click on record",
                "Start the metronome with every take.",
                Switch::new(s.console.click)
                    .on_toggle(|s: &mut AppState| {
                        s.console.click = !s.console.click;
                        let mut prefs = crate::store::Prefs::open();
                        let _ = prefs.set_click_enabled(s.console.click);
                    })
                    .build(k)
                    .label("Click on record")
                    .key("settings-click"),
                true,
            ),
        ],
    )
}

/// The shortcut page is the menu map, not a copy of it: groups and rows are generated from
/// [`crate::menus::COMMANDS`] so a new menu item appears here automatically. Bare keys never
/// live in the menu, so they get a section of their own from [`crate::keys::BARE_KEYS`].
fn shortcuts(k: &Kit) -> El {
    let mut page = col().key("settings-shortcuts").w_full().gap(28.0);
    for (heading, commands) in shortcut_groups() {
        page = page.child(section(k, heading, shortcut_rows(k, &commands)));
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

fn shortcut_rows(k: &Kit, commands: &[&crate::menus::Command]) -> Vec<El> {
    let last = commands.len().saturating_sub(1);
    commands
        .iter()
        .enumerate()
        .map(|(index, command)| {
            let caps = shortcut_caps(command.shortcut);
            shortcut_row(k, command.title, &caps, index == last)
        })
        .collect()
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
        .child(text(label).font(type_::ROW_TITLE).color(k.c.text_base))
        .child(Keybind::new(caps).build(k))
}

/// About: the centred block OpenCode's About page uses — mark, name, version, one line of
/// provenance — rather than a settings row.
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
                .font(type_::HEADING)
                .color(k.c.text_base),
        )
        .child(
            text("Version 1.0.0")
                .key("settings-version")
                .font(type_::LABEL)
                .color(k.c.text_muted),
        )
        .child(
            text("Lyrics, chords and takes stay on this Mac.")
                .font(type_::LABEL)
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
        .child(text(heading).font(type_::TITLE).color(k.c.text_base))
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
                .child(text(title).font(type_::ROW_TITLE).color(k.c.text_base))
                .child(
                    text(help)
                        .font(type_::LABEL)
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
    let k = crate::ui::shell::kit_scaled(crate::ui::scheme(s), dark(s, cx), s.text_scale);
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
            target: uuid::Uuid::nil(),
            plan: crate::ui::console::TakePlan {
                song: uuid::Uuid::nil(),
                section: uuid::Uuid::nil(),
                section_title: "Verse".to_owned(),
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
            "the radiogroup is one Tab stop, not five"
        );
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
        let mut names = Vec::new();
        walk(&rt.accessibility_json(), &mut names);
        for command in crate::menus::COMMANDS {
            assert!(
                names.iter().any(|name| name == command.title),
                "{} is labelled on the page",
                command.title
            );
            let caps = shortcut_caps(command.shortcut);
            assert!(
                names.iter().any(|name| *name == caps.join(" ")),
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
