//! Tokens: colour, type, metrics, motion and the cached Rune [`Kit`](rune_kit::Kit).
//!
//! This is the single source for every colour, size, radius, font and duration in the app
//! (engineering standard 30). Views name tokens; they never carry a hex value or a magic number.
//!
//! Two colour systems coexist by design and must not be mixed (U07 note):
//!
//! - [`tok`]/[`theme`] — Rune's core [`tok::Theme`] for hand-built chrome. Its alphas are authored
//!   for **linear** blending.
//! - [`kit`] — a [`rune_kit::Kit`] built from `Kit::neutral(dark)`, for kit components. Its alphas
//!   are authored for sRGB and re-solved. Never feed a `tok` colour into a `Kit` tree.
//!
//! App-owned values that are product, not chrome (the section palette, the chord chip, the record
//! key red) live here too, so `docs/plan/units/U07-theme.md`'s "one palette" rule holds.

use std::sync::OnceLock;

use rune::Color;
use rune_kit::{Kit, KitEnv, Radius};

/// Rune's core semantic tokens, re-exported so every view has one import root.
#[allow(unused_imports)] // `radius`/`space` are used by units that have not landed yet.
pub use rune::tok::{radius, space};

/// The window, console, sheet and chord-lane metrics, taken verbatim from the shipped Swift app
/// (`SongWorkspaceView.swift`, `ConsoleStyle`, `ChordLaneStyle.swift`). Points at 1×.
pub mod metrics {
    // Window and panes.
    pub const SIDEBAR_W: f32 = 232.0;
    pub const CONSOLE_W: f32 = 440.0;
    pub const WINDOW_MIN: (f32, f32) = (1140.0, 640.0);
    pub const WINDOW_MIN_FOCUS: (f32, f32) = (760.0, 640.0);
    /// 1 point at 1×; U08 draws hairline dividers at `1.0 / scale`.
    pub const HAIRLINE: f32 = 1.0;

    // Console.
    pub const CONSOLE_PAD: f32 = 20.0;
    pub const CARD_RADIUS: f32 = 10.0;
    pub const RECORD_KEY: f32 = 92.0;
    pub const WAVE_CARD_H: f32 = 132.0;
    pub const STRIP_H: f32 = 52.0;

    // Sheet. The Swift `padding(.horizontal: 24, .bottom: 20, .top: 18)`.
    pub const SHEET_PAD_H: f32 = 24.0;
    pub const SHEET_PAD_BOTTOM: f32 = 20.0;
    pub const SHEET_PAD_TOP: f32 = 18.0;
    /// `(horizontal, bottom, top)`.
    pub const SHEET_PAD: (f32, f32, f32) = (SHEET_PAD_H, SHEET_PAD_BOTTOM, SHEET_PAD_TOP);

    // Sidebar.
    pub const SEARCH_H: f32 = 26.0;
    pub const SEARCH_RADIUS: f32 = 6.0;
    pub const ROW_H_SONG: f32 = 44.0;
    pub const ROW_H_SECTION: f32 = 40.0;
    pub const ROW_RADIUS_SONG: f32 = 7.0;
    /// The section row's colour tick (`3 × 14`).
    pub const SECTION_TICK_W: f32 = 3.0;
    pub const SECTION_TICK_H: f32 = 14.0;

    // Lyric sheet / chord lane (`ChordLaneStyle.swift`).
    pub const LINE_H: f32 = 22.0;
    pub const PARA_GAP: f32 = 16.0;
    pub const PARA_GAP_SECTION: f32 = 28.0;
    /// The text container's inset: `(horizontal, vertical)`.
    pub const TEXT_INSET: (f32, f32) = (36.0, 44.0);
    /// Chip height; the mono chip type is [`super::type_::MONO_CHIP`].
    pub const CHIP_H: f32 = 16.0;
    pub const CHIP_RADIUS: f32 = 3.0;
    /// Horizontal padding inside a chip.
    pub const CHIP_INSET: f32 = 4.0;
    /// Chips sit this far above the glyph's top.
    pub const LANE_OFFSET: f32 = 17.0;
    /// The section rule sits this far above the line.
    pub const RULE_OFFSET: f32 = 30.0;
    pub const RULE_W: f32 = 28.0;
    pub const RULE_H: f32 = 2.0;
    /// The insertion marker's diameter.
    pub const HOVER_MARKER: f32 = 8.0;
    /// Rail opacity while a line is hovered (invisible at rest).
    pub const RAIL_HOVER: f32 = 0.45;
    /// Selection ring: width and inset.
    pub const FOCUS_RING: f32 = 1.5;
    pub const FOCUS_RING_INSET: f32 = 2.0;
    /// A press must travel this far before it becomes a chip drag.
    pub const DRAG_THRESHOLD: f32 = 3.0;

    // Take flags in the sheet's trailing margin.
    pub const TAKE_FLAG: (f32, f32) = (164.0, 38.0);
    pub const TAKE_FLAG_TRAILING: f32 = 174.0;
    pub const TAKE_FLAG_RADIUS: f32 = 4.0;
    pub const TAKE_FLAG_ACCENT_W: f32 = 2.0;
    /// Below this container width the flags are not drawn.
    pub const TAKE_FLAG_MIN_W: f32 = 600.0;

    // Theme swatch scene layout (dev-only; no product surface uses these).
    pub const SWATCH_ROW_H: f32 = 24.0;
    pub const SWATCH_LABEL_W: f32 = 132.0;
    pub const SWATCH_CHIP_W: f32 = 88.0;
    pub const SWATCH_CHIP_H: f32 = 20.0;
}

/// Motion aliases. Rune substitutes reduced-motion behaviour itself (travel/scale snap, opacity
/// fades over `REDUCED_FADE`), so honour the system setting by *not* overriding it.
///
/// Named springs for this app. Rune's tokens are already restrained (bounce 0); prefer these
/// aliases over bare `Spring::new` so a future tuning pass has one place to change. The glob also
/// carries `REDUCED_FADE` (the 0.18 s opacity fade used under Reduce Motion).
pub mod motion {
    pub use rune::tok::motion::*;

    use rune::Spring;

    /// Popovers, menus and the input/mix panel.
    pub const POPOVER: Spring = SNAPPY;
    /// Row selection, list reorder neighbours, segmented changes.
    pub const ROW: Spring = DEFAULT;
}

/// The app's type scale, in points. chrome uses the system sans; mono is Rune's `SystemMono`.
///
/// Sized for the sheet, not for kit chrome: body 15 is the Swift lyric base font.
///
/// **Mono baseline risk:** ADR-9 asks for a bundled mono (baseline stability across macOS
/// versions). No licensed face is vendored yet, so chords/timecodes use `Family::SystemMono`
/// (SF Mono → Menlo). Screen baselines can drift with the OS; swap the family here — and only
/// here — when a bundled face lands, and re-run the `theme-swatches` / `chords` snapshots.
pub mod type_ {
    pub use rune::tok::{Family, TextStyle};

    /// The lyrics base: 15 pt, line height [`super::metrics::LINE_H`].
    pub const BODY: TextStyle = TextStyle::new(15.0, 400.0).lh(super::metrics::LINE_H);
    /// Section titles, toolbar principal title: 13 semibold.
    pub const TITLE: TextStyle = TextStyle::new(13.0, 600.0).lh(18.0);
    /// A screen's own title (Settings): 20 semibold.
    pub const HEADING: TextStyle = TextStyle::new(20.0, 600.0).lh(26.0);
    /// A settings row's title: 13 medium.
    pub const ROW_TITLE: TextStyle = TextStyle::new(13.0, 500.0).lh(18.0);
    /// Form labels and control text: 12.
    pub const LABEL: TextStyle = TextStyle::new(12.0, 400.0).lh(16.0);
    /// The sidebar's tracked uppercase header: 9 semibold, tracking 1.2.
    pub const SECTION: TextStyle = TextStyle::new(9.0, 600.0).lh(11.0).tracking(1.2);
    /// Secondary metadata (counts, durations): 9.5.
    pub const META: TextStyle = TextStyle::new(9.5, 400.0).lh(13.0);
    /// A take's name in the console list: 12 medium.
    pub const TAKE_NAME: TextStyle = TextStyle::new(12.0, 500.0).lh(16.0);
    /// Timecodes and hairline captions: 10 mono.
    pub const MONO_CAPTION: TextStyle = mono(10.0, 400.0);
    /// Chord chips: 10 mono bold.
    pub const MONO_CHIP: TextStyle = mono(10.0, 700.0);

    /// A mono style at `size`/`weight`, line height 1.4 × size.
    pub const fn mono(size: f32, weight: f32) -> TextStyle {
        TextStyle::new(size, weight)
            .lh(size * 1.4)
            .family(Family::SystemMono)
    }
}

/// Elevated-surface tokens (#23, shared with the Add Chord fix, #24).
///
/// A popover is a different surface from the sheet. `Kit::neutral` maps `surface_raised` onto
/// `bg_base` — the sheet's own fill — so a popover and the page behind it share a tone and the
/// only separation is the kit's half-strength border. These tokens put raised surfaces on the
/// elevation ramp instead:
///
/// - [`raised`] is the popover fill. Opaque by contract (the shell's `inspector-grip` must never
///   read through a popover), never darker than `bg_base`, and a step lighter than the card in
///   the dark appearance. In the light appearance the neutral card is already white — the top of
///   the ramp — so there the md shadow and border carry the separation instead of a lighter fill.
/// - [`elevation`] is `elevation.md`, the 4/8 soft drop popovers, menus and hover cards share.
/// - [`popup_backdrop`] is the kit's tint hook for menus/selects/comboboxes, filled with
///   [`raised`] and no blur: a backdrop blur behind an opaque fill would never paint.
///
/// Values only; surfaces opt in (`Popover::surface_fill`, `Kit::metrics.popup_backdrop`), so no
/// component's behaviour changes here.
pub mod surface {
    use rune::{Color, Shadow};
    use rune_kit::{Kit, PopupBackdrop};

    /// How far the dark appearance's card climbs the OKLab lightness ramp for a raised popover.
    pub const DARK_LIFT: f32 = 0.05;

    /// The opaque, slightly lifted fill of an elevated popover surface.
    pub fn raised(dark: bool) -> Color {
        let base = super::kit(dark).c.surface_raised;
        if dark {
            // OKLab, so the step matches the eye's: one card's worth of lift, not a linear-light
            // jump that would read as a grey panel instead of a raised one.
            let [l, a, b, alpha] = base.to_oklab();
            Color::from_oklab([l + DARK_LIFT, a, b, alpha])
        } else {
            base
        }
    }

    /// The popover shadow: the kit's medium elevation (`elevation.md`).
    pub fn elevation(k: &Kit) -> &[Shadow] {
        &k.elevation.md
    }

    /// The kit's popup tint (`Metrics::popup_backdrop`) for raised overlays.
    pub fn popup_backdrop(dark: bool) -> PopupBackdrop {
        PopupBackdrop::tinted(0.0, raised(dark))
    }
}

/// The system accent for this appearance (macOS `controlAccentColor`; headless runs report the
/// platform default blue).
pub fn accent(dark: bool) -> Color {
    rune::system_accent().accent(dark)
}

/// The keyboard focus-ring colour for this appearance (macOS `keyboardFocusIndicatorColor`).
pub fn focus_ring(dark: bool) -> Color {
    rune::system_accent().focus(dark)
}

static KIT_LIGHT: OnceLock<Kit> = OnceLock::new();
static KIT_DARK: OnceLock<Kit> = OnceLock::new();

/// The app's kit, cached per appearance (standard 33).
///
/// Built from `Kit::neutral(dark)` — **not** `Kit::from_palette`, which collapses `page`,
/// `bg_base` and `bg_deep` into one colour — then the system accent is patched into
/// `c.bg_accent`, `c.text_accent`, `c.icon_accent` and `c.border_active`, and
/// `c.border_focus` takes the system focus ring.
///
/// The cache key is the appearance only, so a live accent change does not rebuild it. A caller
/// that must follow the OS live (U08's shell) uses `KitTheme::new(|env| theme::kit_for(env))`
/// instead, whose own LRU caches per environment.
/// The sheet's body style at a text scale, optionally monospaced.
///
/// `TextStyle` has no size setter, so the scale is applied when the style is built.
pub fn body_style(scale: f32, mono: bool) -> rune::TextStyle {
    let scale = scale.clamp(0.8, 1.3);
    let mut style = rune::TextStyle::new(15.0 * scale, 400.0).lh(22.0 * scale);
    if mono {
        style = style.mono();
    }
    style
}

pub fn kit(dark: bool) -> &'static Kit {
    let cell = if dark { &KIT_DARK } else { &KIT_LIGHT };
    cell.get_or_init(|| {
        let accent = accent(dark);
        build(dark, accent, focus_ring(dark), false, 1.0)
    })
}

/// An uncached kit for a full environment snapshot: what `KitTheme::new(|env| …)` in U08's shell
/// calls. `KitTheme` keeps its own cache (four environments), so this never caches.
pub fn kit_for(env: &KitEnv) -> Kit {
    build(
        env.dark,
        env.accent,
        focus_ring(env.dark),
        env.increased_contrast,
        env.text_scale,
    )
}

/// The app's radii: 2 / 4 / 6 / 10 / 12 (rows 6, chips 4, cards 10).
const APP_RADIUS: Radius = Radius {
    xs: 2.0,
    sm: 4.0,
    md: 6.0,
    lg: metrics::CARD_RADIUS,
    xl: 12.0,
};

fn build(
    dark: bool,
    accent: Color,
    focus: Color,
    increased_contrast: bool,
    text_scale: f32,
) -> Kit {
    let mut k = Kit::neutral(dark);
    k.c.bg_accent = accent;
    k.c.text_accent = accent;
    k.c.icon_accent = accent;
    k.c.border_active = accent;
    k.c.border_focus = focus;
    k.radius = APP_RADIUS;
    if increased_contrast {
        k = k.increased_contrast();
    }
    if text_scale != 1.0 {
        k = k.with_text_scale(text_scale);
    }
    k
}

/// Scale type and control metrics for the app's Text Size preference.
///
/// macOS reports `system_text_scale() == 1.0` — there is no system text size to follow — so the
/// preference in `Prefs` (and `RUNE_TEXT_SCALE` in captures) is the only source. Rune clamps the
/// factor to 0.5–3.0 and scales type + control metrics, never padding or radii.
pub fn with_text_scale(kit: &Kit, scale: f32) -> Kit {
    kit.with_text_scale(scale)
}

/// Section colour. Single source; ported verbatim from `SectionPalette.swift`.
///
/// The arguments are the shipped **sRGB** channels, exactly as authored in Swift (`UIColor` /
/// `Color(red:green:blue:)` are sRGB). Rune's [`Color`] fields are linear, so [`srgb`] decodes
/// them once — do not store these numbers raw in a `Color` literal, or the palette washes out.
/// The palette does not change with appearance (the Swift app uses one set); `dark` is kept so
/// callers never branch.
pub fn section_color(kind: crate::domain::SectionKind, dark: bool) -> Color {
    let _ = dark;
    match kind {
        crate::domain::SectionKind::Intro | crate::domain::SectionKind::Outro => {
            srgb(0.56, 0.56, 0.58)
        }
        crate::domain::SectionKind::Verse => srgb(0.30, 0.49, 1.00),
        crate::domain::SectionKind::PreChorus => srgb(0.91, 0.60, 0.17),
        crate::domain::SectionKind::Chorus => srgb(0.94, 0.31, 0.43),
        crate::domain::SectionKind::Bridge => srgb(0.60, 0.39, 0.91),
        crate::domain::SectionKind::Custom => srgb(0.20, 0.78, 0.35),
    }
}

/// The chord chip's background (`ChordLaneDrawing.swift:34-37`, authored `srgbRed:green:blue:`).
pub fn chip_bg(dark: bool) -> Color {
    if dark {
        srgb(0.20, 0.23, 0.19)
    } else {
        srgb(0.93, 0.94, 0.90)
    }
}

/// The record key, live waveform edge and main-take flag red: AppKit `systemRed`
/// (`#FF3B30` light / `#FF453A` dark).
pub fn record_red(dark: bool) -> Color {
    if dark {
        srgb(1.0, 0.271, 0.227)
    } else {
        srgb(1.0, 0.231, 0.188)
    }
}

/// An sRGB-authored colour, stored in Rune's linear [`Color`].
pub fn srgb(r: f32, g: f32, b: f32) -> Color {
    Color {
        r: rune::color::srgb_decode(r),
        g: rune::color::srgb_decode(g),
        b: rune::color::srgb_decode(b),
        a: 1.0,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::domain::SectionKind;

    #[test]
    fn section_colors_match_the_shipped_palette() {
        // The shipped Swift palette, resolved back to sRGB hex (`SectionPalette.swift`).
        let cases = [
            (SectionKind::Intro, "#8f8f94"),
            (SectionKind::Outro, "#8f8f94"),
            (SectionKind::Verse, "#4d7dff"),
            (SectionKind::PreChorus, "#e8992b"),
            (SectionKind::Chorus, "#f04f6e"),
            (SectionKind::Bridge, "#9963e8"),
            (SectionKind::Custom, "#33c759"),
        ];
        for dark in [false, true] {
            for (kind, hex) in cases {
                assert_eq!(
                    section_color(kind, dark).hex(),
                    format!("{hex}ff"),
                    "{} in dark={dark}",
                    kind.display_name()
                );
            }
        }
    }

    #[test]
    fn app_owned_swatch_colors_match_the_shipped_values() {
        assert_eq!(chip_bg(true).hex(), "#333b30ff");
        assert_eq!(chip_bg(false).hex(), "#edf0e6ff");
        assert_eq!(record_red(false).hex(), "#ff3b30ff");
        assert_eq!(record_red(true).hex(), "#ff453aff");
    }

    #[test]
    fn kit_is_cached_per_environment() {
        assert!(std::ptr::eq(kit(true), kit(true)));
        assert!(std::ptr::eq(kit(false), kit(false)));
        assert!(!std::ptr::eq(kit(true), kit(false)));
        assert!(kit(true).dark);
        assert!(!kit(false).dark);
    }

    #[test]
    fn kit_keeps_the_neutral_surfaces_apart() {
        let light = kit(false);
        assert_ne!(light.c.page.hex(), light.c.bg_base.hex());
        assert_ne!(light.c.bg_deep.hex(), light.c.bg_base.hex());
    }

    #[test]
    fn text_scale_leaves_padding_and_radii_alone() {
        let base = kit(true);
        let scaled = with_text_scale(base, 1.5);
        assert!(scaled.ty.body.size > base.ty.body.size);
        assert_eq!(scaled.radius.lg, base.radius.lg);
    }

    /// Rec. 709 relative luminance of a linear-light `Color`.
    fn luminance(color: Color) -> f32 {
        0.2126 * color.r + 0.7152 * color.g + 0.0722 * color.b
    }

    #[test]
    fn raised_surface_is_opaque_and_above_the_page_in_both_appearances() {
        for dark in [false, true] {
            let k = kit(dark);
            let raised = surface::raised(dark);
            assert_eq!(raised.a, 1.0, "a popover is opaque in dark={dark}");
            assert!(
                luminance(raised) > luminance(k.c.bg_deep),
                "the raised surface sits above bg_deep in dark={dark}"
            );
            assert!(
                luminance(raised) >= luminance(k.c.bg_base),
                "the raised surface is never below bg_base in dark={dark}"
            );
            assert!(
                !surface::elevation(k).is_empty(),
                "a popover carries elevation.md in dark={dark}"
            );
        }
        // The dark card can climb the ramp; the light card is already white, so there the md
        // shadow and border are what separate a popover from the sheet.
        assert!(
            luminance(surface::raised(true)) > luminance(kit(true).c.bg_base),
            "the dark raised surface is a step lighter than the card"
        );
        assert_ne!(
            surface::raised(true).hex(),
            kit(true).c.bg_deep.hex(),
            "the dark raised surface is its own tone"
        );
    }

    #[test]
    fn popup_surface_tokens_are_the_medium_elevation_and_an_opaque_tint() {
        let k = kit(true);
        assert_eq!(surface::elevation(k).len(), k.elevation.md.len());
        assert!(
            !surface::elevation(k).is_empty(),
            "popovers cast elevation.md"
        );

        for dark in [false, true] {
            let backdrop = surface::popup_backdrop(dark);
            assert_eq!(
                backdrop.fill,
                Some(surface::raised(dark)),
                "the tint matches the raised fill"
            );
            assert_eq!(backdrop.fill_alpha, 1.0);
            assert_eq!(
                backdrop.sigma, 0.0,
                "an opaque fill would never show a blur pass"
            );
        }
    }
}
