//! Physical keycaps for shortcut hints: one raised cap per key.
//!
//! The caps are drawn as given — callers pass display strings (`Shortcut::menu_keycaps`,
//! the bare-key table, or `["⌘", "R"]`), which already carry their final case. Two tones:
//!
//! - [`keycaps`] sits on a plain surface: the face is the kit's `layer_02` token (one layer
//!   above the `layer_01` cards in Settings), the 2 pt bottom base is `border_base`, and the
//!   label is `text_muted`.
//! - [`keycaps_on_ink`] sits on a coloured button: the caller passes the button's ink and
//!   the face and base are alpha levels of it, with the label in the ink itself, so the caps
//!   follow near-black and red buttons alike.
//!
//! Assistive technology hears one group labelled with the caps joined by a space (e.g.
//! `⌘ R`); the individual caps are hidden. Cap children keep the stable `key0`, `key1`, …
//! keys the kit's `Keybind` used, so scene trees and tests address them the same way.

use rune::{Color, Direction, El, TextStyle, row, text};
use rune_kit::Kit;

/// Cap height and minimum width, in points.
const CAP_H: f32 = 20.0;
const CAP_MIN_W: f32 = 20.0;
/// Horizontal padding inside a cap.
const CAP_PAD_X: f32 = 5.0;
/// Corner radius of a cap.
const CAP_RADIUS: f32 = 6.0;
/// Gap between neighbouring caps.
const CAP_GAP: f32 = 5.0;
/// The raised key's bottom base edge.
const BASE_H: f32 = 2.0;
/// The label set on a cap: 10.5 pt medium.
const LABEL: TextStyle = TextStyle::new(10.5, 500.0).lh(14.0);
/// On-ink face and base alpha levels, as fractions of the button ink.
const ON_FACE_ALPHA: f32 = 0.18;
const ON_BASE_ALPHA: f32 = 0.38;

/// A cap's three colours: face, bottom base, and label ink.
#[derive(Clone, Copy, Debug, PartialEq)]
struct Tone {
    face: Color,
    base: Color,
    ink: Color,
}

/// The plain-surface tone, from the kit's layer, border and muted-text tokens.
fn surface_tone(k: &Kit) -> Tone {
    Tone {
        face: k.c.layer_02,
        base: k.c.border_base,
        ink: k.c.text_muted,
    }
}

/// The on-button tone derived from a button's ink: translucent face and base of the ink,
/// label in the ink at full strength.
fn on_ink_tone(ink: Color) -> Tone {
    Tone {
        face: ink.alpha(ON_FACE_ALPHA),
        base: ink.alpha(ON_BASE_ALPHA),
        ink,
    }
}

/// The keycaps for `caps` on a plain (uncoloured) surface, in the kit's tokens.
pub fn keycaps<S: AsRef<str>>(k: &Kit, caps: &[S]) -> El {
    group(caps, surface_tone(k))
}

/// The keycaps for `caps` on a coloured button, adapted to the button's `ink`.
pub fn keycaps_on_ink<S: AsRef<str>>(caps: &[S], ink: Color) -> El {
    group(caps, on_ink_tone(ink))
}

fn group<S: AsRef<str>>(caps: &[S], tone: Tone) -> El {
    let label = caps
        .iter()
        .map(|cap| cap.as_ref())
        .collect::<Vec<_>>()
        .join(" ");
    row()
        .role("group")
        .label(label)
        .dir(Direction::Ltr)
        .gap(CAP_GAP)
        .center_y()
        .children(
            caps.iter()
                .enumerate()
                .map(|(index, cap)| cap_el(index, cap.as_ref(), tone)),
        )
}

fn cap_el(index: usize, cap: &str, tone: Tone) -> El {
    row()
        .key(format!("key{index}"))
        .min_w(CAP_MIN_W)
        .h(CAP_H)
        .px(CAP_PAD_X)
        .center()
        .radius(CAP_RADIUS)
        .fill(tone.face)
        // The 2 pt bottom edge is the key's base: drawn inside the cap, it reads as the
        // darker plinth a raised key stands on without adding layout height.
        .border_sides([0.0, 0.0, BASE_H, 0.0], tone.base)
        .child(text(cap.to_owned()).font(LABEL).color(tone.ink))
        .a11y_hidden()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::app::AppState;
    use rune::{Cx, Env, Runtime, col};

    /// Both tones side by side, each under its own group key.
    fn probe(s: &AppState, cx: &mut Cx<AppState>) -> El {
        let k = crate::theme::kit(crate::schemes::DEFAULT, crate::ui::dark(s, cx));
        col()
            .key("probe")
            .child(keycaps(k, &["⌘", "R"]).key("caps-surface"))
            .child(keycaps_on_ink(&["Space"], Color::WHITE.alpha(0.9)).key("caps-on-ink"))
    }

    fn runtime() -> Runtime<AppState> {
        let env = Env {
            system_dark: true,
            scale: 2.0,
        };
        let mut rt = Runtime::new(AppState::default(), probe, (400.0, 200.0), env);
        rt.frame(0.0);
        rt
    }

    /// The laid-out rect of cap `index` inside the group keyed `group`.
    fn cap_rect(rt: &Runtime<AppState>, group: &str, index: usize) -> [f32; 4] {
        let key = format!("key{index}");
        rt.elements()
            .into_iter()
            .find(|e| {
                e.key.as_deref() == Some(key.as_str())
                    && e.path.split('/').any(|segment| segment == group)
            })
            .unwrap_or_else(|| panic!("{group}/{key} is laid out"))
            .rect
    }

    fn a11y_walk<'a>(node: &'a serde_json::Value, out: &mut Vec<&'a serde_json::Value>) {
        out.push(node);
        for child in node["children"].as_array().into_iter().flatten() {
            a11y_walk(child, out);
        }
    }

    #[test]
    fn the_surface_tone_comes_from_the_kit_tokens() {
        for dark in [false, true] {
            let k = crate::theme::kit(crate::schemes::DEFAULT, dark);
            let tone = surface_tone(k);
            assert_eq!(
                tone.face, k.c.layer_02,
                "face is the light layer, dark={dark}"
            );
            assert_eq!(tone.base, k.c.border_base, "base is the border token");
            assert_eq!(tone.ink, k.c.text_muted, "label is the muted text token");
        }
    }

    #[test]
    fn the_on_ink_tone_derives_face_and_base_from_the_ink() {
        for ink in [Color::WHITE, crate::theme::record_red(false)] {
            let tone = on_ink_tone(ink);
            assert_eq!(tone.ink, ink, "the label is the ink itself");
            assert_eq!(tone.face, ink.alpha(ON_FACE_ALPHA));
            assert_eq!(tone.base, ink.alpha(ON_BASE_ALPHA));
            assert!(
                tone.base.a > tone.face.a && tone.face.a > 0.0,
                "the base reads stronger than the face: {tone:?}"
            );
            // The tone follows the ink's hue, not a fixed grey.
            assert_eq!(
                (tone.face.r, tone.face.g, tone.face.b),
                (ink.r, ink.g, ink.b),
                "face keeps the ink's colour"
            );
        }
    }

    #[test]
    fn caps_render_at_the_physical_key_size_with_the_group_label() {
        let rt = runtime();

        // Two 20 pt caps, at least 20 pt wide, 5 pt apart, as drawn for ⌘R.
        let cmd = cap_rect(&rt, "caps-surface", 0);
        let r = cap_rect(&rt, "caps-surface", 1);
        assert!((cmd[3] - CAP_H).abs() < 0.5, "cap height: {cmd:?}");
        assert!(cmd[2] >= CAP_MIN_W - 0.5, "cap width: {cmd:?}");
        assert!(r[2] >= CAP_MIN_W - 0.5, "cap width: {r:?}");
        let gap = r[0] - (cmd[0] + cmd[2]);
        assert!((gap - CAP_GAP).abs() < 1.0, "cap gap: {gap}");

        // A longer label widens its cap beyond the minimum (padding, not stretching).
        let space = cap_rect(&rt, "caps-on-ink", 0);
        assert!(space[2] > CAP_MIN_W, "Space cap widens: {space:?}");
        assert!((space[3] - CAP_H).abs() < 0.5, "cap height: {space:?}");

        // Assistive technology hears the group once — "⌘ R" — and never the caps alone.
        let tree = rt.accessibility_json();
        let mut nodes = Vec::new();
        a11y_walk(&tree, &mut nodes);
        let groups: Vec<_> = nodes
            .iter()
            .filter(|node| node["role"] == "group")
            .collect();
        assert_eq!(
            groups.iter().filter(|node| node["name"] == "⌘ R").count(),
            1,
            "one group carries the joined label"
        );
        assert!(
            nodes
                .iter()
                .any(|node| node["name"] == "Space" && node["role"] == "group"),
            "the on-ink group is labelled too"
        );
        for hidden in ["⌘", "R"] {
            assert!(
                !nodes.iter().any(|node| node["name"] == hidden),
                "{hidden} alone is hidden from assistive tech"
            );
        }
        assert!(
            !nodes
                .iter()
                .any(|node| node["key"] == "key0" || node["key"] == "key1"),
            "individual caps stay out of the accessibility tree"
        );
    }
}
