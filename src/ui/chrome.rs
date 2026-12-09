//! Chrome helpers: empty states, banners, cards, section tags, the theme swatch scene.
//! U08 owns the shell pieces; U07 owns the swatches.

use std::sync::atomic::{AtomicBool, Ordering};

use rune::{Cx, El, Icon, col, el, icon, row, text};
use rune_kit::{Callout, Kit, ToastRegion};

use crate::app::{AppState, ErrorKind, Selection};
use crate::copy;
use crate::domain::SectionKind;
use crate::theme::{self, metrics, space, type_};

/// Set by [`scene_theme_swatches`], read by [`swatches`].
///
/// The scene registry only hands a builder `&mut AppState`, and `AppState` is a Phase-0 file, so
/// the scene channel is a process-global (the one deliberate exception to standard 7). Scenes run
/// one per process; a later scene cannot clear it, which is fine for `--scene` captures.
static SWATCHES: AtomicBool = AtomicBool::new(false);

/// Scene `theme-swatches`: show the visual contract instead of the workspace.
pub fn scene_theme_swatches(_s: &mut AppState) {
    SWATCHES.store(true, Ordering::Relaxed);
}

/// True while the swatch scene is on. The shell mounts [`swatch_view`] when this is true.
pub fn is_swatches() -> bool {
    SWATCHES.load(Ordering::Relaxed)
}

/// The swatch page when the scene is on, so `ui::view` can dispatch with one call.
pub fn swatches(s: &AppState, cx: &mut Cx<AppState>) -> Option<El> {
    is_swatches().then(|| swatch_view(s, cx))
}

/// The visual contract: section colours, surfaces, the chord chip, record red, focus ring and the
/// hairline. One page, both appearances, no product state.
pub fn swatch_view(s: &AppState, cx: &mut Cx<AppState>) -> El {
    let dark = crate::ui::dark(s, cx);
    let k = theme::kit(crate::ui::scheme(s), dark);

    let mut page = col()
        .key("theme-swatches")
        .role("region")
        .label("Theme tokens")
        .w_full()
        .h_full()
        .fill(k.c.bg_deep)
        .padding(metrics::SHEET_PAD_H)
        .gap(space::S2)
        .child(
            text(format!(
                "Theme tokens — {}",
                if dark { "dark" } else { "light" }
            ))
            .font(type_::TITLE)
            .color(k.c.text_base),
        )
        .child(
            text("Section colours, surfaces, chip, record red, focus ring, hairline.")
                .font(type_::LABEL)
                .color(k.c.text_muted),
        );

    page = page.child(group_title(k, "Section"));

    let mut section_rows = col().gap(space::S1);
    for kind in SectionKind::ALL {
        section_rows = section_rows.child(swatch_row(
            k,
            format!("swatch-section-{}", kind_slug(kind)),
            kind.display_name(),
            theme::section_color(kind, dark),
            false,
        ));
    }
    page = page.child(section_rows);

    page = page
        .child(group_title(k, "Surfaces"))
        .child(surface_row(k, "swatch-surface-page", "Page", k.c.page))
        .child(surface_row(k, "swatch-surface-card", "Card", k.c.bg_base))
        .child(surface_row(
            k,
            "swatch-surface-window",
            "Window",
            k.c.bg_deep,
        ))
        .child(group_title(k, "Chip"))
        .child(swatch_row(
            k,
            "swatch-chip-bg".to_owned(),
            "Chip background",
            theme::chip_bg(dark),
            false,
        ))
        .child(chip_preview(k, dark))
        .child(group_title(k, "Record"))
        .child(swatch_row(
            k,
            "swatch-record".to_owned(),
            "Record red",
            theme::record_red(dark),
            false,
        ))
        .child(group_title(k, "Focus"))
        .child(swatch_row(
            k,
            "swatch-focus".to_owned(),
            "Focus ring",
            theme::focus_ring(crate::ui::scheme(s), dark),
            false,
        ))
        .child(group_title(k, "Hairline"))
        .child(hairline_row(k));

    page
}

fn group_title(k: &Kit, title: &'static str) -> El {
    text(title)
        .font(type_::SECTION)
        .color(k.c.text_faint)
        .mt(space::S3)
}

fn swatch_row(k: &Kit, key: String, label: &str, color: rune::Color, outlined: bool) -> El {
    let mut chip = el()
        .w(metrics::SWATCH_CHIP_W)
        .h(metrics::SWATCH_CHIP_H)
        .radius(k.radius.sm)
        .fill(color);
    if outlined {
        chip = chip.border(metrics::HAIRLINE, k.c.border_base);
    }
    row()
        .key(key)
        .h(metrics::SWATCH_ROW_H)
        .gap(space::S2)
        .center_y()
        .child(
            text(label.to_owned())
                .font(type_::LABEL)
                .w(metrics::SWATCH_LABEL_W)
                .color(k.c.text_muted),
        )
        .child(chip)
        .child(
            text(color.hex())
                .font(type_::MONO_CAPTION)
                .color(k.c.text_faint),
        )
}

fn surface_row(k: &Kit, key: &'static str, label: &'static str, color: rune::Color) -> El {
    swatch_row(k, key.to_owned(), label, color, true)
}

fn chip_preview(k: &Kit, dark: bool) -> El {
    row()
        .key("swatch-chip")
        .h(metrics::SWATCH_ROW_H)
        .gap(space::S2)
        .center_y()
        .child(
            text("Chip, 16 pt")
                .font(type_::LABEL)
                .w(metrics::SWATCH_LABEL_W)
                .color(k.c.text_muted),
        )
        .child(
            row()
                .h(metrics::CHIP_H)
                .px(metrics::CHIP_INSET)
                .radius(metrics::CHIP_RADIUS)
                .fill(theme::chip_bg(dark))
                .center_y()
                .child(text("Am7").font(type_::MONO_CHIP).color(k.c.text_base)),
        )
}

fn hairline_row(k: &Kit) -> El {
    row()
        .key("swatch-hairline")
        .h(metrics::SWATCH_ROW_H)
        .gap(space::S2)
        .center_y()
        .child(
            text("Separator")
                .font(type_::LABEL)
                .w(metrics::SWATCH_LABEL_W)
                .color(k.c.text_muted),
        )
        .child(
            el().w(metrics::SWATCH_CHIP_W)
                .h(metrics::HAIRLINE)
                .fill(k.c.border_muted),
        )
        .child(
            text(k.c.border_muted.hex())
                .font(type_::MONO_CAPTION)
                .color(k.c.text_faint),
        )
}

fn kind_slug(kind: SectionKind) -> &'static str {
    match kind {
        SectionKind::Intro => "intro",
        SectionKind::Verse => "verse",
        SectionKind::PreChorus => "pre-chorus",
        SectionKind::Chorus => "chorus",
        SectionKind::Bridge => "bridge",
        SectionKind::Outro => "outro",
        SectionKind::Custom => "custom",
    }
}

// ---------------------------------------------------------------------------------------------
// Shell chrome (U08)
//
// The parts every surface shares but Rune does not ship: an empty state, the inline error banner,
// the hairline rule, the card surface, the section tag and the toast region. All of them read
// tokens from the app `Kit` and never name a colour or a point size of their own.
// ---------------------------------------------------------------------------------------------

/// Product icons the shell draws. Rune's kit ships chrome glyphs (close, check, search), not
/// product icons, so these are app-owned SVGs in the same shape: 16 pt viewBox,
/// `stroke="currentColor"`, tinted by `El::color`.
pub mod icons {
    use rune::Icon;

    /// A beamed music note, for the empty library.
    pub static SONG: Icon = Icon {
        name: "demo-desk-song",
        view: 16.0,
        body: r#"<path d="M6 11.25V4.5L12.5 3V9" stroke="currentColor" stroke-width="1.2" stroke-linejoin="round" fill="none"/><ellipse cx="4.4" cy="11.4" rx="1.7" ry="1.3" fill="currentColor"/><ellipse cx="10.9" cy="9.2" rx="1.7" ry="1.3" fill="currentColor"/>"#,
    };
    pub static PLAY: Icon = Icon {
        name: "demo-desk-play",
        view: 16.0,
        body: r#"<path d="M5 3.5L12.5 8L5 12.5Z" fill="currentColor"/>"#,
    };
    pub static PAUSE: Icon = Icon {
        name: "demo-desk-pause",
        view: 16.0,
        body: r#"<rect x="4.5" y="3.5" width="2.2" height="9" rx="0.5" fill="currentColor"/><rect x="9.3" y="3.5" width="2.2" height="9" rx="0.5" fill="currentColor"/>"#,
    };
    /// An upward arrow out of a tray, for Export.
    pub static EXPORT: Icon = Icon {
        name: "demo-desk-export",
        view: 16.0,
        body: r#"<path d="M8 10.5V2.5M4.75 5.75L8 2.5L11.25 5.75M3 10.5V13.5H13V10.5" stroke="currentColor" stroke-width="1.2" stroke-linecap="round" stroke-linejoin="round" fill="none"/>"#,
    };
    /// A sharp sign, for Add Chord.
    pub static CHORD: Icon = Icon {
        name: "demo-desk-chord",
        view: 16.0,
        body: r#"<path d="M6.4 2.5L4.9 13.5M11.6 2.5L10.1 13.5M3 6.2H13M2.6 9.8H12.6" stroke="currentColor" stroke-width="1.2" stroke-linecap="round" fill="none"/>"#,
    };
    /// The overflow ellipsis.
    pub static MORE: Icon = Icon {
        name: "demo-desk-more",
        view: 16.0,
        body: r#"<circle cx="3.3" cy="8" r="1.15" fill="currentColor"/><circle cx="8" cy="8" r="1.15" fill="currentColor"/><circle cx="12.7" cy="8" r="1.15" fill="currentColor"/>"#,
    };
    /// Corner brackets: collapse the side rails for Focus Mode.
    pub static FOCUS: Icon = Icon {
        name: "demo-desk-focus",
        view: 16.0,
        body: r#"<path d="M2.75 5.5V2.75H5.5M10.5 2.75H13.25V5.5M13.25 10.5V13.25H10.5M5.5 13.25H2.75V10.5" stroke="currentColor" stroke-width="1.2" stroke-linecap="round" stroke-linejoin="round" fill="none"/>"#,
    };
    /// A half-filled disc, for Appearance (the theme).
    pub static APPEARANCE: Icon = Icon {
        name: "demo-desk-appearance",
        view: 16.0,
        body: r#"<circle cx="8" cy="8" r="5.25" stroke="currentColor" stroke-width="1.2" fill="none"/><path d="M8 2.75a5.25 5.25 0 0 1 0 10.5z" fill="currentColor"/>"#,
    };
    /// Three lyric lines, for the sheet's type.
    pub static LYRICS: Icon = Icon {
        name: "demo-desk-lyrics",
        view: 16.0,
        body: r#"<path d="M2.75 4.25h10.5M2.75 8h8M2.75 11.75h10.5" stroke="currentColor" stroke-width="1.2" stroke-linecap="round" fill="none"/>"#,
    };
    /// A microphone, for Recording.
    pub static MIC: Icon = Icon {
        name: "demo-desk-mic",
        view: 16.0,
        body: r#"<rect x="6" y="2.25" width="4" height="7.25" rx="2" stroke="currentColor" stroke-width="1.2" fill="none"/><path d="M4 7.75a4 4 0 0 0 8 0M8 11.75v2" stroke="currentColor" stroke-width="1.2" stroke-linecap="round" fill="none"/>"#,
    };
    /// A keyboard, for the shortcut reference.
    pub static KEYBOARD: Icon = Icon {
        name: "demo-desk-keyboard",
        view: 16.0,
        body: r#"<rect x="1.75" y="4.25" width="12.5" height="7.5" rx="1.5" stroke="currentColor" stroke-width="1.2" fill="none"/><path d="M4.4 6.9h.01M6.7 6.9h.01M9 6.9h.01M11.3 6.9h.01M4.4 9.4h.01M11.3 9.4h.01M6.5 9.4h3" stroke="currentColor" stroke-width="1.4" stroke-linecap="round" fill="none"/>"#,
    };
    /// An information circle, for About.
    pub static INFO: Icon = Icon {
        name: "demo-desk-info",
        view: 16.0,
        body: r#"<circle cx="8" cy="8" r="5.5" stroke="currentColor" stroke-width="1.2" fill="none"/><path d="M8 7.4v3.3M8 5.3h.01" stroke="currentColor" stroke-width="1.4" stroke-linecap="round" fill="none"/>"#,
    };
}

/// One **physical** pixel in layout points at the window's `scale`.
///
/// Rune lays out in points and paints at `scale`, so `1 / scale` is exactly one device pixel: a
/// true hairline at 2×, and a normal 1 pt rule at 1×.
pub fn physical(scale: f32) -> f32 {
    if scale.is_finite() && scale > 0.0 {
        1.0 / scale
    } else {
        1.0
    }
}

/// A horizontal hairline rule (one physical pixel) in the separator colour.
pub fn hairline(k: &Kit, scale: f32) -> El {
    el().role("separator")
        .w_full()
        .h(physical(scale))
        .fill(k.c.border_muted)
}

/// A vertical hairline rule (one physical pixel) between two panes.
pub fn vline(k: &Kit, scale: f32) -> El {
    el().role("separator")
        .w(physical(scale))
        .h_full()
        .fill(k.c.border_muted)
}

/// The console/details card surface: raised fill, rounded, one hairline ring, the console inset.
pub fn card_surface(k: &Kit, body: El) -> El {
    col()
        .w_full()
        .radius(k.radius.lg)
        .fill(k.c.surface_raised_base)
        .border(metrics::HAIRLINE, k.c.border_base)
        .padding(metrics::CONSOLE_PAD)
        .child(body)
}

/// A section's colour tick and title, as the console and details headers show it.
pub fn section_tag(k: &Kit, dark: bool, kind: SectionKind, title: &str) -> El {
    row()
        .gap(space::S2)
        .center_y()
        .child(
            el().w(metrics::SECTION_TICK_W)
                .h(metrics::SECTION_TICK_H)
                .radius(1.5)
                .fill(theme::section_color(kind, dark))
                .a11y_hidden(),
        )
        .child(
            text(title.to_owned())
                .font(type_::LABEL)
                .color(k.c.text_base),
        )
}

/// What an empty state says and offers.
pub struct EmptyState<'a> {
    /// Element key for the whole state.
    pub key: &'a str,
    /// A 28 pt leading icon (decorative; the title carries the meaning).
    pub icon: Option<&'static Icon>,
    pub title: &'a str,
    pub hint: &'a str,
    /// The primary action, usually a `rune_kit::Button`.
    pub action: Option<El>,
}

/// Rune has no `EmptyState` component; this is the composition the research calls for
/// (`col().center()` + icon + title + hint + button).
pub fn empty_state(k: &Kit, s: EmptyState<'_>) -> El {
    let mut state = col()
        .key(s.key.to_owned())
        .role("group")
        .label(s.title.to_owned())
        .grow(1.0)
        .center()
        .items_center()
        .gap(space::S2)
        .padding(metrics::SHEET_PAD_H);
    if let Some(i) = s.icon {
        state = state.child(icon(i, 28.0).color(k.c.icon_faint).a11y_hidden());
    }
    state = state
        .child(
            text(s.title.to_owned())
                .font(k.ty.body_medium)
                .color(k.c.text_base)
                .align(rune::Align::Center),
        )
        .child(
            text(s.hint.to_owned())
                .font(k.ty.text_small)
                .color(k.c.text_muted)
                .align(rune::Align::Center)
                .wrap()
                .max_w(260.0),
        );
    match s.action {
        Some(action) => state.child(action),
        None => state,
    }
}

/// The inline error banner, fed by [`AppState::error`]. Any unit surfaces a failure by setting the
/// field; the shell renders it above the player strip with `role="alert"`.
pub fn error_banner(s: &AppState, k: &Kit) -> Option<El> {
    let error = s.error.as_ref()?;
    let (title, description) = match error.kind {
        ErrorKind::MicDenied => (copy::MIC_DENIED.to_owned(), error.detail.clone()),
        ErrorKind::MissingFile => (copy::MISSING_FILE.to_owned(), error.detail.clone()),
        ErrorKind::DecodeFailed => ("Couldn't decode take".to_owned(), error.detail.clone()),
        ErrorKind::AudioOpen => (
            "Couldn't open audio output".to_owned(),
            error.detail.clone(),
        ),
        ErrorKind::PlaybackBounds => ("Can't play this trim".to_owned(), error.detail.clone()),
        ErrorKind::NothingToPlay => ("Nothing to play".to_owned(), error.detail.clone()),
        ErrorKind::CaptureBusy => ("Stop the take first".to_owned(), error.detail.clone()),
        ErrorKind::MicInUse
        | ErrorKind::DiskFull
        | ErrorKind::CaptureEncode
        | ErrorKind::CaptureOverflow
        | ErrorKind::Store
        | ErrorKind::Export => (error.detail.clone(), String::new()),
    };
    let mut callout = Callout::danger().title(title).role("alert");
    if !description.is_empty() {
        callout = callout.description(description);
    }
    Some(
        row()
            .key("error-banner")
            .w_full()
            .px(space::S3)
            .py(space::S1)
            .child(callout.build(k).w_full()),
    )
}

/// The toolbar's principal title: the selected song's name, else the untitled placeholder.
///
/// TODO(U09): read the projection's own accessor once the store scan owns `Library`; the id
/// lookup below is the shell's only dependency on the scaffold shape.
pub fn song_title(s: &AppState) -> String {
    let id = match s.selection {
        Selection::Song(id) => Some(id),
        Selection::Section { song, .. } => Some(song),
        Selection::None => None,
    };
    id.and_then(|id| s.library.songs.iter().find(|row| row.id == id))
        .map(|row| row.name.clone())
        .unwrap_or_else(|| copy::UNTITLED_SONG.to_owned())
}

/// The body slot of an overlay whose product panel a later unit fills (U11–U14). Empty rather
/// than placeholder copy, so no surface ships a string outside `copy.rs`.
pub fn overlay_body(_k: &Kit, key: &str) -> El {
    col().key(format!("{key}-body")).w(220.0)
}

/// The toast region: bottom-trailing, one column, mounted as an overlay.
pub fn toast_region(k: &Kit, toasts: impl IntoIterator<Item = El>) -> El {
    let mut region = ToastRegion::new();
    for toast in toasts {
        region = region.toast(toast);
    }
    region.build(k)
}

#[cfg(test)]
mod tests {
    use super::*;
    use rune::{Env, Runtime};

    /// `swatch_view` is the page itself; only `swatches` consults the scene flag. Rendering it
    /// directly keeps these tests off the global.
    fn page_for(s: &AppState, cx: &mut Cx<AppState>) -> El {
        swatch_view(s, cx)
    }

    /// `swatches` gated view, for the flag test.
    fn gated_page(s: &AppState, cx: &mut Cx<AppState>) -> El {
        swatches(s, cx).unwrap_or_else(|| col().key("not-swatches"))
    }

    fn render(dark: bool, scale: f32) -> Runtime<AppState> {
        let env = Env {
            system_dark: dark,
            scale,
        };
        let mut rt = Runtime::new(AppState::default(), page_for, (1180.0, 760.0), env);
        rt.frame(0.0);
        rt
    }

    #[test]
    fn swatches_render_in_both_appearances() {
        for (dark, scale) in [(false, 1.0), (false, 2.0), (true, 1.0), (true, 2.0)] {
            let rt = render(dark, scale);
            for key in [
                "theme-swatches",
                "swatch-section-verse",
                "swatch-section-chorus",
                "swatch-surface-card",
                "swatch-chip-bg",
                "swatch-chip",
                "swatch-record",
                "swatch-focus",
                "swatch-hairline",
            ] {
                assert!(rt.find(key).is_some(), "missing {key} in dark={dark}");
            }
        }
    }

    #[test]
    fn scene_flag_gates_the_page() {
        // Only this test touches the global, so the parallel test runner cannot race it.
        SWATCHES.store(false, Ordering::Relaxed);
        assert!(!is_swatches());
        let env = Env {
            system_dark: true,
            scale: 1.0,
        };

        let mut rt = Runtime::new(AppState::default(), gated_page, (1180.0, 760.0), env);
        rt.frame(0.0);
        assert!(rt.find("theme-swatches").is_none());

        let mut s = AppState::default();
        scene_theme_swatches(&mut s);
        assert!(is_swatches());
        let mut rt = Runtime::new(s, gated_page, (1180.0, 760.0), env);
        rt.frame(0.0);
        assert!(rt.find("theme-swatches").is_some());
        SWATCHES.store(false, Ordering::Relaxed);
    }

    #[test]
    fn hairline_is_one_device_pixel_at_any_scale() {
        assert_eq!(physical(1.0), 1.0);
        assert_eq!(physical(2.0), 0.5);
        assert_eq!(physical(0.0), 1.0, "a zero scale cannot divide");
        assert_eq!(physical(f32::NAN), 1.0);
    }

    #[test]
    fn empty_state_renders_icon_title_hint_and_action() {
        fn view(_s: &AppState, _cx: &mut Cx<AppState>) -> El {
            let k = theme::kit(crate::schemes::DEFAULT, true);
            empty_state(
                k,
                EmptyState {
                    key: "library-empty",
                    icon: Some(&icons::SONG),
                    title: copy::EMPTY_LIBRARY_TITLE,
                    hint: copy::EMPTY_LIBRARY_HINT,
                    action: Some(el().key("library-new-song").size(60.0, 20.0)),
                },
            )
        }
        let env = Env {
            system_dark: true,
            scale: 1.0,
        };
        let mut rt = Runtime::new(AppState::default(), view, (232.0, 500.0), env);
        rt.frame(0.0);
        for key in ["library-empty", "library-new-song"] {
            assert!(rt.find(key).is_some(), "{key} is not mounted");
        }
    }

    #[test]
    fn error_banner_maps_state_to_the_shipped_copy() {
        let k = theme::kit(crate::schemes::DEFAULT, true);
        assert!(
            error_banner(&AppState::default(), k).is_none(),
            "no error, no banner"
        );

        let s = AppState {
            error: Some(crate::app::AppError {
                kind: ErrorKind::MicDenied,
                detail: String::new(),
            }),
            ..AppState::default()
        };
        assert!(error_banner(&s, k).is_some());

        let s = AppState {
            error: Some(crate::app::AppError {
                kind: ErrorKind::Store,
                detail: "Could not write song.json".to_owned(),
            }),
            ..AppState::default()
        };
        assert!(error_banner(&s, k).is_some());
    }
}
