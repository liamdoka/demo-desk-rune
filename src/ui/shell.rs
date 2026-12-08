//! The window frame. U08 owns this file.
//!
//! Scaffold stage delegates to `scaffold` so the crate renders something real on day one; U08
//! replaces this with `SplitView` (232 / flexible / 440), the toolbar band and Focus Mode, then
//! deletes `scaffold.rs`.

use rune::{Cx, El};

use crate::app::AppState;

pub fn view(s: &AppState, cx: &mut Cx<AppState>) -> El {
    super::scaffold::view(s, cx)
}
