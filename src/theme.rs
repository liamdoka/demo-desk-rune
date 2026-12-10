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
use rune_kit::{Kit, PaletteFocus, PaletteSeed, Radius};

/// Rune's core semantic tokens, re-exported so every view has one import root.
#[allow(unused_imports)] // `radius`/`space` are used by units that have not landed yet.
pub use rune::tok::{radius, space};

/// The window, console, sheet and chord-lane metrics, taken verbatim from the shipped Swift app
/// (`SongWorkspaceView.swift`, `ConsoleStyle`, `ChordLaneStyle.swift`). Points at 1×.
pub mod metrics {
    // Window and panes.
    pub const SIDEBAR_W: f32 = 232.0;
    pub const CONSOLE_W: f32 = 320.0;
    pub const CONSOLE_MIN_W: f32 = 300.0;
    pub const CONSOLE_MAX_W: f32 = 460.0;
    pub const WINDOW_MIN: (f32, f32) = (1140.0, 640.0);
    pub const WINDOW_MIN_FOCUS: (f32, f32) = (760.0, 640.0);
    /// 1 point at 1×; U08 draws hairline dividers at `1.0 / scale`.
    pub const HAIRLINE: f32 = 1.0;

    // Console.
    pub const CONSOLE_PAD: f32 = 18.0;
    pub const CARD_RADIUS: f32 = 10.0;
    pub const RECORD_KEY_H: f32 = 43.0;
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
    pub fn raised(scheme: usize, dark: bool) -> Color {
        let base = super::kit(scheme, dark).c.surface_raised;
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
    pub fn popup_backdrop(scheme: usize, dark: bool) -> PopupBackdrop {
        PopupBackdrop::tinted(0.0, raised(scheme, dark))
    }
}

/// A scheme's accent: its `primary` seed, or the system accent for the built-in scheme.
///
/// The chord rail, selection rings and the review playhead draw in this, so a theme carries its
/// character into the content, not just the chrome.
pub fn accent(scheme: usize, dark: bool) -> Color {
    seeds(scheme, dark)
        .and_then(|seed| seed_color(seed.primary))
        .unwrap_or_else(|| rune::system_accent().accent(dark))
}

/// The keyboard focus-ring colour: the scheme's accent, or macOS's focus indicator for the
/// built-in scheme.
pub fn focus_ring(scheme: usize, dark: bool) -> Color {
    match seeds(scheme, dark) {
        Some(_) => accent(scheme, dark),
        None => rune::system_accent().focus(dark),
    }
}

/// The Settings text-size sliders' range and step (#84): 80%…130% in 5% stops.
pub const TEXT_SCALE_MIN: f32 = 0.8;
pub const TEXT_SCALE_MAX: f32 = 1.3;
pub const TEXT_SCALE_STEP: f32 = 0.05;

/// `scale` snapped to the sliders' 5% grid and clamped to their range; non-finite reads as 1.0.
pub fn snap_text_scale(scale: f32) -> f32 {
    if !scale.is_finite() {
        return 1.0;
    }
    ((scale / TEXT_SCALE_STEP).round() * TEXT_SCALE_STEP).clamp(TEXT_SCALE_MIN, TEXT_SCALE_MAX)
}

/// The sheet's body style at a text scale, optionally monospaced.
///
/// `TextStyle` has no size setter, so the scale is applied when the style is built.
pub fn body_style(scale: f32, mono: bool) -> rune::TextStyle {
    let scale = scale.clamp(TEXT_SCALE_MIN, TEXT_SCALE_MAX);
    let mut style = rune::TextStyle::new(15.0 * scale, 400.0).lh(22.0 * scale);
    if mono {
        style = style.mono();
    }
    style
}

/// The chord-chip style at the chord text scale (#84): mono bold 10 pt × scale.
///
/// The line height is a compact 1.2 × size rather than [`type_::mono`]'s 1.4, so at the 1.3
/// maximum the 13 pt chip's 15.6 pt line still fits inside the fixed 16 pt [`metrics::CHIP_H`]
/// pill — the chip height, lane offset and hit targets therefore never change with the scale.
pub fn chord_style(scale: f32) -> rune::TextStyle {
    let scale = scale.clamp(TEXT_SCALE_MIN, TEXT_SCALE_MAX);
    let size = 10.0 * scale;
    type_::mono(size, 700.0).lh(size * 1.2)
}

static KITS: OnceLock<Vec<Kit>> = OnceLock::new();

/// The app's kit for a scheme and appearance, cached per pair (standard 33).
///
/// The built-in scheme is `Kit::neutral(dark)` — **not** `Kit::from_palette`, which collapses
/// `page`, `bg_base` and `bg_deep` into one colour — with the system accent patched into
/// `c.bg_accent`, `c.text_accent`, `c.icon_accent` and `c.border_active`, and `c.border_focus`
/// taking the system focus ring. A seeded scheme is built from its three OpenCode seeds with
/// [`Kit::from_palette_focus`], then the pane ramp is restored (see [`seeded`]).
///
/// Every scheme's two appearances are built on first use (17 × 2 kits, a few hundred KB), so a
/// picker can paint each one's swatch without a per-frame allocation.
pub fn kit(scheme: usize, dark: bool) -> &'static Kit {
    let all = KITS.get_or_init(|| {
        let mut kits = Vec::with_capacity(crate::schemes::SCHEMES.len() * 2);
        for scheme in crate::schemes::SCHEMES {
            kits.push(build_for(scheme, false));
            kits.push(build_for(scheme, true));
        }
        kits
    });
    &all[slot(scheme, dark)]
}

/// The cache slot for a scheme and appearance, clamped to the table.
fn slot(scheme: usize, dark: bool) -> usize {
    let scheme = scheme.min(crate::schemes::SCHEMES.len().saturating_sub(1));
    scheme * 2 + usize::from(dark)
}

fn build_for(scheme: &crate::schemes::Scheme, dark: bool) -> Kit {
    let mut k = match &scheme.seeds {
        crate::schemes::Seeds::Builtin => {
            build(dark, accent(0, dark), focus_ring(0, dark), false, 1.0)
        }
        crate::schemes::Seeds::Seeded { .. } => seeded(scheme, dark),
    };
    k.radius = APP_RADIUS;
    k
}

/// The app's radii: 2 / 4 / 6 / 10 / 12 (rows 6, chips 4, cards 10).
const APP_RADIUS: Radius = Radius {
    xs: 2.0,
    sm: 4.0,
    md: 6.0,
    lg: metrics::CARD_RADIUS,
    xl: 12.0,
};

/// A scheme's seeds for one appearance, or `None` for the built-in scheme.
fn seeds(scheme: usize, dark: bool) -> Option<&'static crate::schemes::Seed> {
    match &crate::schemes::SCHEMES.get(scheme)?.seeds {
        crate::schemes::Seeds::Builtin => None,
        crate::schemes::Seeds::Seeded {
            light,
            dark: dark_seed,
        } => Some(if dark { dark_seed } else { light }),
    }
}

fn seed_color(hex: &str) -> Option<Color> {
    rune::color::hex(hex)
}

/// A colour at a chosen OKLab lightness, keeping its hue and chroma: the pane ramp for a seeded
/// scheme, built the way [`surface::raised`] lifts a popover.
fn at_lightness(c: Color, lightness: f32) -> Color {
    let [_, a, b, alpha] = c.to_oklab();
    Color::from_oklab([lightness.clamp(0.0, 1.0), a, b, alpha])
}

/// A theme kit from its OpenCode seeds.
///
/// `Kit::from_palette_focus` derives the layers, contrast-checked muted/faint text, borders and
/// states from `neutral`/`ink`/`primary`, but it collapses `page`, `bg_base` and `bg_deep` onto
/// the one background colour. The app's panes need the ramp back: the workspace sits on
/// `bg_deep`, the sheet and cards on `bg_base`, a touch lighter in both appearances (and the
/// page a touch darker than a near-white seed, so a white theme still separates).
fn seeded(scheme: &crate::schemes::Scheme, dark: bool) -> Kit {
    let Some(seed) = (match &scheme.seeds {
        crate::schemes::Seeds::Seeded {
            light,
            dark: dark_seed,
        } => Some(if dark { dark_seed } else { light }),
        crate::schemes::Seeds::Builtin => None,
    }) else {
        unreachable!("the built-in scheme does not use seeds")
    };
    let bg = seed_color(seed.neutral).unwrap_or(if dark { Color::BLACK } else { Color::WHITE });
    let fg = seed_color(seed.ink).unwrap_or(if dark { Color::WHITE } else { Color::BLACK });
    let accent = seed_color(seed.primary).unwrap_or(fg);
    let mut k = Kit::from_palette_focus(PaletteSeed { bg, fg, accent }, PaletteFocus::Accent);
    let [l, _, _, _] = bg.to_oklab();
    let deep = if dark {
        bg
    } else {
        at_lightness(bg, l - 0.018)
    };
    // A pure-black theme (AMOLED) needs an absolute floor, not a relative lift: +0.04 OKLab on
    // black still rounds to #000000, and the sheet would have no card tone at all.
    let base = if dark {
        at_lightness(bg, (l + 0.04).max(0.15))
    } else {
        at_lightness(bg, l + 0.03)
    };
    k.c.page = deep;
    k.c.bg_deep = deep;
    k.c.bg_base = base;
    k.dark = dark;
    k
}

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
        assert!(std::ptr::eq(
            kit(crate::schemes::DEFAULT, true),
            kit(crate::schemes::DEFAULT, true)
        ));
        assert!(std::ptr::eq(
            kit(crate::schemes::DEFAULT, false),
            kit(crate::schemes::DEFAULT, false)
        ));
        assert!(!std::ptr::eq(
            kit(crate::schemes::DEFAULT, true),
            kit(crate::schemes::DEFAULT, false)
        ));
        assert!(kit(crate::schemes::DEFAULT, true).dark);
        assert!(!kit(crate::schemes::DEFAULT, false).dark);
    }

    #[test]
    fn kit_keeps_the_neutral_surfaces_apart() {
        let light = kit(crate::schemes::DEFAULT, false);
        assert_ne!(light.c.page.hex(), light.c.bg_base.hex());
        assert_ne!(light.c.bg_deep.hex(), light.c.bg_base.hex());
    }

    #[test]
    fn chord_style_scales_the_chip_type_without_outgrowing_the_chip() {
        let base = chord_style(1.0);
        assert_eq!(base.size, 10.0);
        assert_eq!(base.weight, 700.0);
        assert_eq!(base.family, type_::MONO_CHIP.family);

        let max = chord_style(1.3);
        assert!(
            (max.size - 13.0).abs() < 0.01,
            "13 pt at 130%: {}",
            max.size
        );
        assert!(
            max.line_height <= metrics::CHIP_H,
            "the compact line height {} fits the {} pt chip at the maximum scale",
            max.line_height,
            metrics::CHIP_H
        );
        assert!(
            chord_style(0.8).size < base.size && base.size < max.size,
            "the chip type follows the scale monotonically"
        );
        assert_eq!(
            chord_style(9.0),
            max,
            "the scale clamps to the slider maximum"
        );
        assert_eq!(chord_style(0.1).size, 8.0, "and to its minimum");
    }

    #[test]
    fn text_scale_snapping_lands_on_the_five_percent_grid() {
        for (scale, expected) in [
            (0.8, 0.8),
            (0.83, 0.85),
            (1.0, 1.0),
            (1.27, 1.25),
            (1.3, 1.3),
        ] {
            assert!(
                (snap_text_scale(scale) - expected).abs() < 0.001,
                "{scale} snaps to {expected}"
            );
        }
        assert_eq!(snap_text_scale(4.0), TEXT_SCALE_MAX);
        assert_eq!(snap_text_scale(f32::NAN), 1.0);
    }

    #[test]
    fn text_scale_leaves_padding_and_radii_alone() {
        let base = kit(crate::schemes::DEFAULT, true);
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
            let k = kit(crate::schemes::DEFAULT, dark);
            let raised = surface::raised(crate::schemes::DEFAULT, dark);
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
            luminance(surface::raised(crate::schemes::DEFAULT, true))
                > luminance(kit(crate::schemes::DEFAULT, true).c.bg_base),
            "the dark raised surface is a step lighter than the card"
        );
        assert_ne!(
            surface::raised(crate::schemes::DEFAULT, true).hex(),
            kit(crate::schemes::DEFAULT, true).c.bg_deep.hex(),
            "the dark raised surface is its own tone"
        );
    }

    #[test]
    fn popup_surface_tokens_are_the_medium_elevation_and_an_opaque_tint() {
        let k = kit(crate::schemes::DEFAULT, true);
        assert_eq!(surface::elevation(k).len(), k.elevation.md.len());
        assert!(
            !surface::elevation(k).is_empty(),
            "popovers cast elevation.md"
        );

        for dark in [false, true] {
            let backdrop = surface::popup_backdrop(crate::schemes::DEFAULT, dark);
            assert_eq!(
                backdrop.fill,
                Some(surface::raised(crate::schemes::DEFAULT, dark)),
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

#[cfg(test)]
mod scheme_tests {
    use super::*;

    fn luminance(color: Color) -> f32 {
        0.2126 * color.r + 0.7152 * color.g + 0.0722 * color.b
    }

    #[test]
    fn the_registry_resolves_ids_and_keeps_the_default_first() {
        assert_eq!(crate::schemes::SCHEMES[0].id, "default");
        assert_eq!(crate::schemes::DEFAULT, 0);
        let gruvbox = crate::schemes::index("gruvbox");
        assert_ne!(gruvbox, crate::schemes::DEFAULT);
        assert_eq!(crate::schemes::id_at(gruvbox), "gruvbox");
        assert_eq!(
            crate::schemes::index("no-such-theme"),
            crate::schemes::DEFAULT,
            "an unknown id falls back to the built-in scheme"
        );
    }

    #[test]
    fn every_scheme_builds_a_kit_with_a_pane_ramp_and_readable_text() {
        for (index, scheme) in crate::schemes::SCHEMES.iter().enumerate() {
            for dark in [false, true] {
                let k = kit(index, dark);
                assert_eq!(k.dark, dark, "{} carries the appearance", scheme.id);
                assert_eq!(
                    k.c.page.hex(),
                    k.c.bg_deep.hex(),
                    "{}: the workspace is the page",
                    scheme.id
                );
                assert_ne!(
                    k.c.bg_base.hex(),
                    k.c.bg_deep.hex(),
                    "{} in dark={dark}: the sheet keeps a card tone",
                    scheme.id
                );
                let (text, bg) = (luminance(k.c.text_base), luminance(k.c.bg_base));
                assert!(
                    (text - bg).abs() > 0.05,
                    "{} in dark={dark}: text {text} on {bg}",
                    scheme.id
                );
                assert_ne!(
                    k.c.border_focus.hex(),
                    k.c.border_muted.hex(),
                    "{}: the focus ring stays distinct",
                    scheme.id
                );
            }
        }
    }

    #[test]
    fn a_theme_carries_its_accent_into_the_content() {
        let tokyonight = crate::schemes::index("tokyonight");
        let tokyo_accent = accent(tokyonight, true);
        assert_eq!(tokyo_accent.hex(), "#7aa2f7ff", "the theme's primary");
        assert_eq!(focus_ring(tokyonight, true).hex(), tokyo_accent.hex());
        // The built-in scheme keeps the system accent and focus indicator.
        let system = rune::system_accent().accent(true);
        assert_eq!(accent(crate::schemes::DEFAULT, true).hex(), system.hex());
    }
}
