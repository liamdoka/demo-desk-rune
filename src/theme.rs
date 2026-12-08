//! Tokens: colour, type, metrics, motion.
//!
//! Scaffold stage re-exports Rune's `tok` theme. U07 replaces the body with the app's Kit, the
//! section palette and the metric constants; every other module must read tokens from here and
//! never name a hex value or a magic number.

// The single token surface views import from. Some entries are unused until later units land.
#[allow(unused_imports)]
pub use rune::tok::{self, motion, radius, space, type_};

/// The window and surface metrics, taken from the shipped Swift app.
pub mod metrics {
    pub const SIDEBAR_W: f32 = 232.0;
    pub const CONSOLE_W: f32 = 440.0;
    pub const WINDOW_MIN: (f32, f32) = (1140.0, 640.0);
    pub const WINDOW_MIN_FOCUS: (f32, f32) = (760.0, 640.0);
    pub const CONSOLE_PAD: f32 = 20.0;
    pub const CARD_RADIUS: f32 = 10.0;
    pub const RECORD_KEY: f32 = 92.0;
    pub const WAVE_CARD_H: f32 = 132.0;
    pub const STRIP_H: f32 = 52.0;
    pub const SHEET_PAD_H: f32 = 24.0;
    pub const SHEET_PAD_TOP: f32 = 18.0;
    pub const ROW_H_SONG: f32 = 44.0;
    pub const ROW_H_SECTION: f32 = 40.0;
}

/// Theme for the current appearance. U07 swaps this for the cached `Kit`.
pub fn theme(dark: bool) -> tok::Theme {
    tok::theme(dark)
}

/// Section colour. Single source; ported from `SectionPalette.swift`.
fn c(r: f32, g: f32, b: f32) -> rune::Color {
    rune::Color { r, g, b, a: 1.0 }
}

pub fn section_color(kind: crate::domain::SectionKind, dark: bool) -> rune::Color {
    let _ = dark;
    match kind {
        crate::domain::SectionKind::Intro | crate::domain::SectionKind::Outro => {
            c(0.56, 0.56, 0.58)
        }
        crate::domain::SectionKind::Verse => c(0.30, 0.49, 1.00),
        crate::domain::SectionKind::PreChorus => c(0.91, 0.60, 0.17),
        crate::domain::SectionKind::Chorus => c(0.94, 0.31, 0.43),
        crate::domain::SectionKind::Bridge => c(0.60, 0.39, 0.91),
        crate::domain::SectionKind::Custom => c(0.20, 0.78, 0.35),
    }
}
