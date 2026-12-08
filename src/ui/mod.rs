//! Views. One module per visible surface; all of them are free functions returning `El`.
//!
//! `ui::view` is the single root the runtime calls. It dispatches to `shell`, which owns the
//! three-pane frame; U08 replaces the scaffold body.

pub mod chords;
pub mod chrome;
pub mod console;
pub mod details;
pub mod library;
pub mod overlays;
pub mod save;
pub mod scaffold;
pub mod sheet;
pub mod shell;

use rune::{Cx, El};

use crate::app::AppState;

pub fn view(s: &AppState, cx: &mut Cx<AppState>) -> El {
    shell::view(s, cx)
}
