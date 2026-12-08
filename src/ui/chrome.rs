//! Chrome helpers: empty states, banners, cards, section tags, the theme swatch scene.
//! U08 owns the shell pieces; U07 owns the swatches.

use std::sync::atomic::{AtomicBool, Ordering};

use rune::{Cx, El, col, el, row, text};
use rune_kit::Kit;

use crate::app::AppState;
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
pub fn swatch_view(_s: &AppState, cx: &mut Cx<AppState>) -> El {
    let dark = cx.system_dark();
    let k = theme::kit(dark);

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
            theme::focus_ring(dark),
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
}
