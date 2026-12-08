//! Smoke layout: the real three-pane proportions, so `--snap` proves the toolchain, fonts, scenes
//! and layout before any surface is implemented.
//!
//! Temporary. U08 deletes this file when the real shell lands.

use rune::tok::type_;
use rune::{Cx, El, col, el, row, text};

use crate::app::AppState;
use crate::copy;
use crate::theme::{self, metrics};

pub fn view(_s: &AppState, cx: &mut Cx<AppState>) -> El {
    let dark = cx.system_dark();
    let t = theme::theme(dark);
    let hair = t.separator;

    let sidebar = col()
        .key("sidebar")
        .w(metrics::SIDEBAR_W)
        .h_full()
        .fill(t.card)
        .padding(16.0)
        .gap(10.0)
        .child(
            text(copy::SONGS_HEADER)
                .font(type_::SECTION)
                .color(t.text_secondary),
        )
        .child(
            text(copy::EMPTY_LIBRARY_TITLE)
                .font(type_::BODY)
                .color(t.text),
        );

    let sheet = col()
        .key("sheet")
        .grow(1.0)
        .h_full()
        .fill(t.bg)
        .padding(metrics::SHEET_PAD_H)
        .gap(14.0)
        .child(text("Verse 1").font(type_::TITLE).color(t.text_secondary))
        .child(
            text("A blank page for the next draft.")
                .font(type_::BODY)
                .color(t.text),
        );

    let console = col()
        .key("console")
        .w(metrics::CONSOLE_W)
        .h_full()
        .fill(t.card)
        .padding(metrics::CONSOLE_PAD)
        .gap(12.0)
        .child(text(copy::RECORD_TAKE).font(type_::LABEL).color(t.text))
        .child(
            text("0:00")
                .font(type_::MONO_CAPTION)
                .color(t.text_secondary),
        );

    let strip = row()
        .key("strip")
        .w_full()
        .h(metrics::STRIP_H)
        .fill(t.card)
        .padding(16.0)
        .child(text("Player").font(type_::LABEL).color(t.text_secondary));

    col()
        .w_full()
        .h_full()
        .fill(t.bg)
        .child(
            row()
                .w_full()
                .grow(1.0)
                .child(sidebar)
                .child(el().w(1.0).h_full().fill(hair))
                .child(sheet)
                .child(el().w(1.0).h_full().fill(hair))
                .child(console),
        )
        .child(el().w_full().h(1.0).fill(hair))
        .child(strip)
}
