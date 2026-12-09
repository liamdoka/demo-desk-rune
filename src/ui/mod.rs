//! Views. One module per visible surface; all of them are free functions returning `El`.
//!
//! `ui::view` is the single root the runtime calls. It dispatches to `shell`, which owns the
//! three-pane frame.

pub mod chords;
pub mod chrome;
pub mod console;
pub mod details;
pub mod library;
pub mod overlays;
pub mod save;
pub mod settings;
pub mod sheet;
pub mod shell;

#[cfg(test)]
mod a11y_tests;

use rune::{Cx, El};

use crate::app::AppState;

pub fn view(s: &AppState, cx: &mut Cx<AppState>) -> El {
    // The swatch page is a scene-only view; it short-circuits the shell when the scene sets it.
    if let Some(page) = chrome::swatches(s, cx) {
        return page;
    }
    shell::view(s, cx)
}

/// The active colour scheme: an index into [`crate::schemes::SCHEMES`].
pub fn scheme(s: &AppState) -> usize {
    s.theme
}

/// Whether the app paints dark: the system appearance, or the Settings override.
///
/// Every view resolves its kit through this rather than `cx.system_dark()`, so Appearance ›
/// Light/Dark takes effect on the next frame instead of waiting for the native window.
pub fn dark(s: &AppState, cx: &Cx<AppState>) -> bool {
    match s.appearance {
        rune::ColorScheme::Light => false,
        rune::ColorScheme::Dark => true,
        rune::ColorScheme::System => cx.system_dark(),
    }
}
