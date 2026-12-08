//! The window frame: `SplitView` (232 / sheet / 440), the toolbar band, the 52 pt player strip,
//! Focus Mode and the overlay layer. U08 owns this file.
//!
//! Geometry is the shipped Swift app's: sidebar 232 (220–320), console 440 (400–460), one hairline
//! between panes, one above the 52 pt strip. `SplitView::flat_main(true)` draws those hairlines on
//! the shared edges; the strip's rule is ours (one physical pixel, see [`chrome::hairline`]).
//!
//! The pane bodies below are shell-owned placeholders: U09 replaces the library body, U10 the
//! sheet, U12 the console and U06/U12 the strip contents. The frame, keys and geometry are final.

use std::sync::OnceLock;

use rune::{Cx, El, LiveRegion, Spring, Tx, col, el, row, text};
use rune_kit::shell::{PaneMotion, SplitView, Toolbar};
use rune_kit::{Button, ButtonVariant, ControlSize, IconButton, IconButtonVariant, Kit};

use crate::actions;
use crate::app::AppState;
use crate::copy;
use crate::theme::{self, metrics, space};
use crate::ui::overlays::OverlayKey;
use crate::ui::{chrome, console, library, overlays, sheet};

/// The principal title's width band, from the Swift toolbar's principal item.
const TITLE_MIN_W: f32 = 140.0;
const TITLE_MAX_W: f32 = 360.0;

/// The panes' collapse/expand motion: 0.2 s, no bounce, contents fading over the last 15 %
/// (`SongWorkspaceView`, Focus Mode). `SplitView` gives both panes this one spring.
const PANE_SPRING: Spring = Spring::new(0.2, 0.0);

// Toolbar copy. TODO: move into `copy.rs` (a Phase-0 file) with the rest of the audit.
const SONG_DETAILS_LABEL: &str = "Song details";
const FOCUS_MODE_LABEL: &str = "Focus Mode";
const EXPORT_LABEL: &str = "Export";
const ADD_CHORD_LABEL: &str = "Add Chord";
const MORE_LABEL: &str = "More";
const PLAY_LABEL: &str = "Play";
const PAUSE_LABEL: &str = "Pause";

/// The root view: the shell, then the overlay layer above it.
pub fn view(s: &AppState, cx: &mut Cx<AppState>) -> El {
    let k = kit(cx.system_dark());
    let scale = cx.env().scale;

    let split = SplitView::new(sheet::view(s, cx, k))
        .sidebar(
            &s.overlays.sidebar_pane,
            |s: &mut AppState| &mut s.overlays.sidebar_pane,
            pane("sidebar", library::view(s, cx, k)),
        )
        .inspector(
            &s.overlays.console_pane,
            |s: &mut AppState| &mut s.overlays.console_pane,
            console::view(s, k),
        )
        .toolbar(toolbar(s, k))
        .titlebar_inset(cx.titlebar_inset())
        .pane_motion(PaneMotion::new().spring(PANE_SPRING).fade_tail(0.15))
        .reduced_motion(cx.is_reduced_motion())
        .flat_main(true)
        .build(k);

    let body = col()
        .key("workspace")
        .w_full()
        .h_full()
        .fill(k.c.bg_deep)
        .child(row().key("main").w_full().grow(1.0).min_h(0.0).child(split))
        .children(chrome::error_banner(s, k))
        .child(chrome::hairline(k, scale).key("strip-rule"))
        .child(strip(s, k));

    let mut layer = overlays::layer(s, k);
    layer.extend(crate::ui::chords::layer(s, cx));
    rune_kit::root(body, layer)
}

/// The app kit plus the shell's overlay behaviours.
///
/// `theme::kit` caches one kit per appearance, but the neutral kit leaves `popover_escape` off,
/// and a popover must close on Escape (the components own the dismissal). `theme.rs` is a Phase-0
/// file, so the shell keeps its own cached pair: the same tokens with that one flag set.
pub fn kit(dark: bool) -> &'static Kit {
    static LIGHT: OnceLock<Kit> = OnceLock::new();
    static DARK: OnceLock<Kit> = OnceLock::new();
    let cell = if dark { &DARK } else { &LIGHT };
    cell.get_or_init(|| {
        let mut k = theme::kit(dark).clone();
        k.popover_escape = true;
        k
    })
}

/// Focus Mode: collapse both panes on one spring, leaving the sheet (and the strip) full width.
///
/// It is refused while a take is recording: the console holds the only visible record state, so
/// hiding it would hide a live recording. `focus_mode` mirrors the pane states — a pane reopened
/// from `SplitView`'s own toggle makes the next call collapse both again rather than reopen them.
///
/// TODO(U15): persist `focus_mode` in `Prefs` and switch the window's minimum to
/// `metrics::WINDOW_MIN_FOCUS`; both need `main.rs`/`AppSpec`, which this unit does not own.
pub fn toggle_focus_mode(s: &mut AppState, tx: &mut Tx) {
    if set_focus_mode(s, !focus_mode_active(s)) {
        tx.announce(FOCUS_MODE_LABEL, LiveRegion::Polite);
    }
}

/// Whether the window is in Focus Mode, read from the pane states — the source of truth, since
/// `SplitView`'s own toggle can reopen a pane without going through [`set_focus_mode`].
pub fn focus_mode_active(s: &AppState) -> bool {
    !s.overlays.sidebar_pane.is_open() && !s.overlays.console_pane.is_open()
}

/// Applies Focus Mode and returns whether it took effect.
///
/// Leaving is always allowed; entering is refused while a take is recording. A refused call
/// leaves `focus_mode` and both panes exactly as they were.
pub fn set_focus_mode(s: &mut AppState, on: bool) -> bool {
    if on && !focus_mode_allowed(s) {
        return false;
    }
    s.focus_mode = on;
    s.overlays.sidebar_pane.set_open(!on);
    s.overlays.console_pane.set_open(!on);
    true
}

/// Whether Focus Mode may collapse the panes right now.
///
/// `Capture::Finishing` joins `Recording` here when U12 lands the real machine: both states own the
/// window and must not be hidden.
pub fn focus_mode_allowed(s: &AppState) -> bool {
    !s.console.capture.is_busy()
}

/// The toolbar band: the principal song title in the centre, song details leading, transport-ish
/// actions trailing.
fn toolbar(s: &AppState, k: &Kit) -> Toolbar {
    let recording = !focus_mode_allowed(s);
    Toolbar::new()
        .center(
            row()
                .key("toolbar-principal")
                .gap(space::S2)
                .center_y()
                .child(
                    text(chrome::song_title(s))
                        .key("toolbar-title")
                        .font(theme::type_::TITLE)
                        .color(k.c.text_base)
                        .truncate_middle()
                        .min_w(TITLE_MIN_W)
                        .max_w(TITLE_MAX_W),
                ),
        )
        .leading(
            Button::new(SONG_DETAILS_LABEL)
                .variant(ButtonVariant::Ghost)
                .control_size(ControlSize::Small)
                .on_press(|s: &mut AppState| s.overlays.open(OverlayKey::SongDetails))
                .build(k)
                .key("toolbar-details"),
        )
        .trailing(
            IconButton::new(&chrome::icons::FOCUS)
                .variant(IconButtonVariant::GhostMuted)
                .control_size(ControlSize::Small)
                .label(FOCUS_MODE_LABEL)
                .help(FOCUS_MODE_LABEL)
                .shortcut("⇧⌘F")
                .pressed(s.focus_mode)
                .disabled(recording)
                .on_press_tx(toggle_focus_mode)
                .build(k)
                .key("toolbar-focus"),
        )
        .trailing(
            Button::new(EXPORT_LABEL)
                .variant(ButtonVariant::Ghost)
                .control_size(ControlSize::Small)
                .on_press_tx(actions::export_lyrics)
                .build(k)
                .key("toolbar-export"),
        )
        .trailing(
            Button::new(ADD_CHORD_LABEL)
                .control_size(ControlSize::Small)
                .on_press_tx(actions::add_chord)
                .build(k)
                .key("toolbar-add-chord"),
        )
        .trailing(
            IconButton::new(&chrome::icons::MORE)
                .variant(IconButtonVariant::GhostMuted)
                .control_size(ControlSize::Small)
                .label(MORE_LABEL)
                .help(MORE_LABEL)
                .on_press(|s: &mut AppState| s.overlays.open(OverlayKey::More))
                .build(k)
                .key("toolbar-more"),
        )
}

/// A stable layout key around a pane body. The library view keys its own root `library`; the
/// shell's geometry tests (and the plan) address the column as `sidebar`.
fn pane(key: &'static str, body: El) -> El {
    el().key(key).w_full().h_full().child(body)
}

/// The left pane. TODO(U09): `library::view` replaces the body (search, songs, sections).
fn sidebar_pane(s: &AppState, k: &Kit) -> El {
    let mut pane = col()
        .key("sidebar")
        .w_full()
        .h_full()
        .px(space::S2)
        .py(space::S1)
        .gap(space::S1);

    if s.library.songs.is_empty() {
        return pane.child(chrome::empty_state(
            k,
            chrome::EmptyState {
                key: "library-empty",
                icon: Some(&chrome::icons::SONG),
                title: copy::EMPTY_LIBRARY_TITLE,
                hint: copy::EMPTY_LIBRARY_HINT,
                action: Some(
                    Button::new(copy::NEW_SONG)
                        .control_size(ControlSize::Small)
                        .on_press_tx(actions::new_song)
                        .build(k)
                        .key("library-new-song"),
                ),
            },
        ));
    }

    pane = pane.child(
        text(copy::SONGS_HEADER)
            .font(theme::type_::SECTION)
            .color(k.c.text_faint)
            .px(space::S2),
    );
    for song in &s.library.songs {
        pane = pane.child(
            row()
                .key(format!("song-{}", song.id))
                .w_full()
                .h(metrics::ROW_H_SONG)
                .px(space::S2)
                .radius(metrics::ROW_RADIUS_SONG)
                .center_y()
                .child(
                    text(song.name.clone())
                        .font(k.ty.ui)
                        .color(k.c.text_base)
                        .truncate(),
                ),
        );
    }
    pane
}

/// The main pane: the continuous lyric sheet. TODO(U10): the real `TextArea` and section rules.
fn sheet_pane(k: &Kit) -> El {
    // Inset past the flat-main hairlines `SplitView` draws on the card's shared edges (1 pt each),
    // so sheet content never sits under a separator: 232 + 1 | 506 | 1 + 440 at 1180 pt.
    col()
        .key("sheet")
        .h_full()
        .ml(metrics::HAIRLINE)
        .mr(metrics::HAIRLINE)
        .fill(k.c.bg_base)
        .child(chrome::empty_state(
            k,
            chrome::EmptyState {
                key: "sheet-empty",
                icon: None,
                title: copy::UNTITLED_SONG,
                hint: copy::EMPTY_LIBRARY_HINT,
                action: None,
            },
        ))
}

/// The right rail. TODO(U12): record key, meter, takes, review, input popover.
fn console_pane(_s: &AppState, k: &Kit) -> El {
    col()
        .key("console")
        .w_full()
        .h_full()
        .padding(metrics::CONSOLE_PAD)
        .gap(space::S2)
        .child(
            row()
                .w_full()
                .justify_between()
                .center_y()
                .child(
                    text(copy::RECORD_TAKE)
                        .font(k.ty.ui_medium)
                        .color(k.c.text_base),
                )
                .child(
                    text("0:00")
                        .font(theme::type_::MONO_CAPTION)
                        .color(k.c.text_muted),
                ),
        )
}

/// The 52 pt player strip mounted below the panes. TODO(U06/U12): transport, clocks, progress.
fn strip(_s: &AppState, k: &Kit) -> El {
    let playing = false;
    let transport: &'static rune::Icon = if playing {
        &chrome::icons::PAUSE
    } else {
        &chrome::icons::PLAY
    };
    row()
        .key("strip")
        .w_full()
        .h(metrics::STRIP_H)
        .fill(k.c.bg_deep)
        .px(metrics::CONSOLE_PAD)
        .gap(space::S2)
        .center_y()
        .child(
            IconButton::new(transport)
                .variant(IconButtonVariant::GhostMuted)
                .control_size(ControlSize::Small)
                .label(if playing { PAUSE_LABEL } else { PLAY_LABEL })
                .on_press_tx(actions::toggle_playback)
                .build(k)
                .key("strip-play"),
        )
        .child(
            text("0:00")
                .font(theme::type_::MONO_CAPTION)
                .color(k.c.text_muted),
        )
        .child(el().grow(1.0).a11y_hidden())
}

#[cfg(test)]
mod tests {
    use super::*;
    use rune::{Env, Runtime};

    /// The shell view directly, not `ui::view`: the swatch scene's process-global flag is
    /// toggled by another suite and would swap the shell out under these tests.
    fn runtime(state: AppState) -> Runtime<AppState> {
        let env = Env {
            system_dark: true,
            scale: 2.0,
        };
        let mut rt = Runtime::new(state, view, (1180.0, 760.0), env);
        rt.frame(0.0);
        rt
    }

    /// Renders the shell at a given size and scale, for the width-band and hairline assertions.
    fn sized_at(state: AppState, scale: f32, width: f32, height: f32) -> Runtime<AppState> {
        let env = Env {
            system_dark: true,
            scale,
        };
        let mut rt = Runtime::new(state, view, (width, height), env);
        rt.frame(0.0);
        rt
    }

    #[test]
    fn strip_rule_is_one_device_pixel_at_one_and_two_x() {
        for (scale, want) in [(1.0, 1.0), (2.0, 0.5)] {
            let rt = sized_at(AppState::default(), scale, 1180.0, 760.0);
            let height = rt.presented("strip-rule").map(|([_, _, _, h], _)| h);
            assert!(
                height.is_some_and(|h| (h - want).abs() < 1e-3),
                "at {scale}× the rule is {height:?}, want {want}"
            );
        }
    }

    #[test]
    fn focus_mode_collapses_both_panes_and_restores_them() {
        let mut rt = runtime(AppState::default());
        assert!(rt.state.overlays.sidebar_pane.is_open());
        assert!(rt.state.overlays.console_pane.is_open());

        rt.click("toolbar-focus");
        rt.frame(0.0);
        assert!(rt.state.focus_mode, "focus mode is recorded in state");
        assert!(
            !rt.state.overlays.sidebar_pane.is_open(),
            "sidebar collapsed"
        );
        assert!(
            !rt.state.overlays.console_pane.is_open(),
            "console collapsed"
        );

        // With both rails gone the sheet starts at the window's leading edge.
        let sheet_x = match rt.find("sheet") {
            Some((x, _)) => x,
            None => panic!("the sheet is always mounted"),
        };
        assert!(sheet_x < 700.0, "sheet centre moved left: {sheet_x}");

        rt.click("toolbar-focus");
        rt.frame(0.0);
        assert!(!rt.state.focus_mode);
        assert!(rt.state.overlays.sidebar_pane.is_open());
        assert!(rt.state.overlays.console_pane.is_open());
    }

    #[test]
    fn focus_mode_is_refused_while_recording() {
        let mut s = AppState::default();
        s.console.capture = crate::ui::console::Capture::recording_for_test();
        assert!(!focus_mode_allowed(&s), "a recording owns the window");
        assert!(!set_focus_mode(&mut s, true), "entering is refused");
        assert!(!s.focus_mode);
        assert!(s.overlays.sidebar_pane.is_open());
        assert!(s.overlays.console_pane.is_open());
        assert!(set_focus_mode(&mut s, false), "leaving is never refused");

        // The same refusal through the window: the toolbar toggle is disabled.
        let mut s = AppState::default();
        s.console.capture = crate::ui::console::Capture::recording_for_test();
        let mut rt = runtime(s);
        rt.click("toolbar-focus");
        rt.frame(0.0);
        assert!(!rt.state.focus_mode, "the toggle is refused");
        assert!(rt.state.overlays.sidebar_pane.is_open());
        assert!(rt.state.overlays.console_pane.is_open());
    }

    #[test]
    fn shell_mounts_every_piece_and_the_pane_ranges_are_the_shipped_ones() {
        let rt = runtime(AppState::default());
        for key in [
            "sidebar",
            "sheet",
            "console",
            "strip",
            "toolbar",
            "toolbar-title",
            "toolbar-details",
            "toolbar-focus",
            "toolbar-export",
            "toolbar-add-chord",
            "toolbar-more",
            "strip-play",
            "library-empty",
        ] {
            assert!(rt.find(key).is_some(), "{key} is not mounted");
        }
        assert_eq!(rt.state.overlays.sidebar_pane.min_width(), 220.0);
        assert_eq!(rt.state.overlays.sidebar_pane.max_width(), 320.0);
        assert_eq!(rt.state.overlays.console_pane.min_width(), 400.0);
        assert_eq!(rt.state.overlays.console_pane.max_width(), 460.0);
    }

    #[test]
    fn toolbar_title_is_middle_truncated_inside_its_band() {
        let mut s = AppState::default();
        let id = uuid::Uuid::new_v4();
        s.selection = crate::app::Selection::Song(id);
        s.library.songs.push(crate::store::SongSummary {
            id,
            name: "A Chorus Line That Is Far Too Long For Any Toolbar".to_owned(),
            created_at: "2026-01-01T00:00:00Z".to_owned(),
            archived_at: None,
            section_count: 3,
            take_count: 0,
        });
        let rt = sized_at(s, 2.0, 900.0, 640.0);
        assert!(rt.find("toolbar-title").is_some(), "title is mounted");
        // Layout is width-clamped to the 140–360 band; the text el never exceeds its max.
        let size = rt.presented("toolbar-title").map(|([_, _, w, _], _)| w);
        assert!(
            size.is_some_and(|w| (140.0..=360.5).contains(&w)),
            "title width {size:?} escapes the 140–360 band"
        );
    }

    #[test]
    fn error_banner_is_fed_by_state() {
        let s = AppState {
            error: Some(crate::app::AppError {
                kind: crate::app::ErrorKind::MicDenied,
                detail: String::new(),
            }),
            ..AppState::default()
        };
        let rt = runtime(s);
        assert!(rt.find("error-banner").is_some());
    }

    /// The kit the shell renders with keeps the theme's tokens and only flips the Escape flag.
    #[test]
    fn shell_kit_is_the_theme_kit_plus_popover_escape() {
        let shell = kit(true);
        let theme_kit = theme::kit(true);
        assert!(shell.popover_escape);
        assert!(!theme_kit.popover_escape);
        assert_eq!(shell.c.bg_base.hex(), theme_kit.c.bg_base.hex());
        assert!(
            std::ptr::eq(kit(true), kit(true)),
            "the shell kit is cached"
        );
    }
}
