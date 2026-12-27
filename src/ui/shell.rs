//! Workspace frame, toolbar and resizable side panes.

use std::sync::OnceLock;

use rune::{Cx, El, LiveRegion, Spring, Tx, col, el, icon, row, text};
use rune_kit::glyphs;
use rune_kit::shell::{PaneMotion, SplitView, Toolbar};
use rune_kit::{Button, ButtonVariant, ControlSize, IconButton, IconButtonVariant, Kit};

use crate::app::{AppState, Screen};
use crate::store::Prefs;
use crate::theme;
use crate::ui::{chrome, console, dark, library, overlays, settings, sheet};

const TITLE_MIN_W: f32 = 140.0;
const TITLE_MAX_W: f32 = 360.0;

/// The panes' collapse/expand motion: 0.2 s, no bounce, contents fading over the last 15 %
/// The same spring drives both panes.
const PANE_SPRING: Spring = Spring::new(0.2, 0.0);

const SONG_DETAILS_LABEL: &str = "Song details";
const FOCUS_MODE_LABEL: &str = "Focus Mode";
const ADD_CHORD_LABEL: &str = "Add Chord";
const MORE_LABEL: &str = "More";

/// The root view: the current screen, then the overlay layer above it.
///
/// Settings is a screen of its own (⌘,), not a dialog: the workspace is not built while it is up,
/// so the sheet's text, the console's selection and the pane widths are all still there when Done
/// returns to it.
pub fn view(s: &AppState, cx: &mut Cx<AppState>) -> El {
    let k = kit_scaled(crate::ui::scheme(s), dark(s, cx), s.text_scale);
    if crate::ui::import::inline(s) {
        return crate::ui::import::screen(s, cx, k);
    }

    let body = if s.screen == Screen::Settings {
        settings::screen(s, cx, k)
    } else {
        workspace(s, cx, k)
    };
    let body = col()
        .w_full()
        .h_full()
        .fill(k.c.bg_deep)
        .child(body.grow(1.0).min_h(0.0))
        .children(overlays::export_callout(s, k));

    let mut layer = overlays::layer(s, k);
    if s.library.archive_write.is_none() {
        layer.extend(library::layer(s, k));
        layer.extend(console::take_menu_layer(s, k));
        layer.extend(crate::ui::chords::layer(s, cx));
        // Console popovers anchor to footer chips inside the pane, but mount in the root layer
        // after the sheet so the sheet can never paint over them.
        layer.extend(console::popover_layer(s, k));
    }
    rune_kit::root(body, layer)
}

/// Restore the pane widths saved at last quit, clamped by each pane's range. The saved values
/// are remembered locally too, so the next frame does not write them straight back.
pub fn restore_pane_widths(s: &mut AppState, prefs: &Prefs) {
    if let Some(width) = prefs.sidebar_width() {
        s.overlays.sidebar_pane = s.overlays.sidebar_pane.with_width(width);
    }
    if let Some(width) = prefs.console_width() {
        s.overlays.console_pane = s.overlays.console_pane.with_width(width);
    }
    s.overlays.sidebar_width_saved = s.overlays.sidebar_pane.width();
    s.overlays.console_width_saved = s.overlays.console_pane.width();
}

/// Save pane widths once a resize settles. A live grip drag is skipped so a drag does not write
/// preferences every frame; the release lands as `is_resizing() == false` and saves the final
/// width. Keyboard resizes and double-click resets save immediately.
pub fn persist_pane_widths(s: &mut AppState) {
    if s.overlays.sidebar_pane.is_resizing() || s.overlays.console_pane.is_resizing() {
        return;
    }
    let sidebar = s.overlays.sidebar_pane.width();
    let console = s.overlays.console_pane.width();
    if (sidebar - s.overlays.sidebar_width_saved).abs() < 0.5
        && (console - s.overlays.console_width_saved).abs() < 0.5
    {
        return;
    }
    let mut prefs = Prefs::open();
    persist_pane_widths_with(s, &mut prefs);
}

/// The write half of [`persist_pane_widths`], with the store injected for tests.
fn persist_pane_widths_with(s: &mut AppState, prefs: &mut Prefs) {
    let sidebar = s.overlays.sidebar_pane.width();
    if (sidebar - s.overlays.sidebar_width_saved).abs() >= 0.5 {
        // A preference write failure must not make the window unusable; remember the value
        // anyway so the next frame does not retry the same failed write forever.
        let _ = prefs.set_sidebar_width(sidebar);
        s.overlays.sidebar_width_saved = sidebar;
    }
    let console = s.overlays.console_pane.width();
    if (console - s.overlays.console_width_saved).abs() >= 0.5 {
        let _ = prefs.set_console_width(console);
        s.overlays.console_width_saved = console;
    }
}

fn workspace(s: &AppState, cx: &mut Cx<AppState>, k: &Kit) -> El {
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

    col()
        .key("workspace")
        .w_full()
        .h_full()
        .fill(k.c.bg_deep)
        .child(row().key("main").w_full().grow(1.0).min_h(0.0).child(split))
        .children(chrome::error_banner(s, k))
}

/// The app kit plus the shell's overlay behaviours.
///
/// The shell caches scaled theme kits with Escape dismissal enabled.
pub fn kit(scheme: usize, dark: bool) -> &'static Kit {
    kit_scaled(scheme, dark, 1.0)
}

/// The shell kit at one of the Settings text sizes (0.8–1.3 in 5% stops, #84), cached per
/// scheme, appearance and step. `theme::kit` is cached per scheme and appearance only;
/// scaling a cached kit per frame would allocate. The chord scale never reaches the chrome.
/// Hand-built chrome type derives its scale from this kit (`theme::type_` accessors), so this
/// one factor scales kit components and app tokens together.
pub fn kit_scaled(scheme: usize, dark: bool, scale: f32) -> &'static Kit {
    static CACHE: OnceLock<Vec<Kit>> = OnceLock::new();
    const STEPS: usize = 11;
    let snapped = theme::snap_text_scale(scale);
    let step = (((snapped - theme::TEXT_SCALE_MIN) / theme::TEXT_SCALE_STEP).round() as usize)
        .min(STEPS - 1);
    let all = CACHE.get_or_init(|| {
        let mut kits = Vec::with_capacity(crate::schemes::SCHEMES.len() * 2 * STEPS);
        for scheme in 0..crate::schemes::SCHEMES.len() {
            for dark in [false, true] {
                for step in 0..STEPS {
                    let scale = theme::TEXT_SCALE_MIN + step as f32 * theme::TEXT_SCALE_STEP;
                    let mut k = theme::kit(scheme, dark).clone();
                    k.popover_escape = true;
                    kits.push(theme::with_text_scale(&k, scale));
                }
            }
        }
        kits
    });
    let scheme = scheme.min(crate::schemes::SCHEMES.len().saturating_sub(1));
    &all[(scheme * 2 + usize::from(dark)) * STEPS + step]
}

/// Focus Mode: collapse both panes on one spring, leaving the sheet (and the strip) full width.
///
/// It is refused while a take is recording: the console holds the only visible record state, so
/// hiding it would hide a live recording. `focus_mode` mirrors the pane states — a pane reopened
/// from `SplitView`'s own toggle makes the next call collapse both again rather than reopen them.
///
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
/// window and must not be hidden.
pub fn focus_mode_allowed(s: &AppState) -> bool {
    !s.console.capture.is_busy()
}

/// The toolbar band: the principal song title in the centre, song details leading, transport-ish
/// actions trailing.
fn toolbar(s: &AppState, k: &Kit) -> Toolbar {
    let recording = !focus_mode_allowed(s);
    Toolbar::new()
        // The principal item is the song itself: clicking the title opens Song Details, as a
        // document window's title popup does. The chevron is what makes it read as a control.
        // A row wrapper keeps the button at its natural width: the toolbar stretches its centre
        // child, and a stretched button would push the label and the chevron to opposite ends.
        .center(
            row()
                .key("toolbar-principal")
                .center_y()
                .justify_center()
                .child(song_title_button(s, k)),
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
                .on_press(toggle_focus_mode)
                .build(k)
                .key("toolbar-focus"),
        )
        // One primary action. Export is a File command (⌘E), not an editing verb: it lives in
        // the overflow with Settings, so Add Chord is not read as its sibling.
        .trailing(
            Button::new(ADD_CHORD_LABEL)
                .icon(&chrome::icons::CHORD)
                .control_size(ControlSize::Small)
                .on_press(crate::actions::add_chord)
                .build(k)
                .key("toolbar-add-chord"),
        )
        .trailing(
            rune_kit::Menu::new(overlays::MORE_MENU)
                .open(s.overlays.more)
                .trigger(
                    IconButton::new(&chrome::icons::MORE)
                        .variant(IconButtonVariant::GhostMuted)
                        .control_size(ControlSize::Small)
                        .label(MORE_LABEL)
                        .help(MORE_LABEL)
                        .expanded(s.overlays.more)
                        .on_press(|s: &mut AppState, _tx: &mut Tx| {
                            // The menu is anchored to this button by its element key, so a
                            // keyboard or VoiceOver press opens it here too (no press point).
                            s.overlays.more = true;
                        })
                        .build(k)
                        .key("toolbar-more")
                        .press_on_return(),
                )
                .build_trigger(k),
        )
}

/// The principal toolbar item: the song title, as a button that opens Song Details.
fn song_title_button(s: &AppState, k: &Kit) -> El {
    let title = chrome::song_title(s);
    // The label closure is `'static`, so resolve the (scaled) title style before moving in.
    let title_style = theme::type_::title(k);
    Button::new(title.clone())
        .variant(ButtonVariant::Ghost)
        .control_size(ControlSize::Small)
        // The chevron is part of the label so it takes the button's ink: a `trailing` child
        // keeps its own colour and vanished against the light appearance.
        .label_with(move |_font, ink| {
            row()
                .gap(6.0)
                .center_y()
                .child(
                    text(title.clone())
                        .key("toolbar-title")
                        .font(title_style)
                        .color(ink)
                        .truncate_middle()
                        .max_w(TITLE_MAX_W),
                )
                .child(icon(&glyphs::CHEVRON_DOWN, 10.0).color(ink).a11y_hidden())
        })
        .help(SONG_DETAILS_LABEL)
        .shortcut("⌘I")
        // Every entry point goes through the action so the fields are seeded from the document
        // before the overlay appears (#30).
        .on_press(crate::actions::song_details)
        .build(k)
        .key("toolbar-details")
        // The band lives on the button, not the label: a minimum on the label would push the
        // chevron away from a short title. The button's row centres label and chevron together.
        .min_w(TITLE_MIN_W + 28.0)
}

/// A stable layout key around a pane body. The library view keys its own root `library`; the
/// shell's geometry tests (and the plan) address the column as `sidebar`.
fn pane(key: &'static str, body: El) -> El {
    el().key(key).w_full().h_full().child(body)
}

#[cfg(test)]
mod tests {
    use super::*;
    use rune::rune_json::Value;
    use rune::{Env, Key, KeyEvent, Mods, Runtime};

    use crate::app::Selection;
    use crate::audio::playback::PlaybackState;
    use crate::store::{Prefs, Store};
    use crate::testsupport::TempRoot;

    const PLAY_LABEL: &str = "Play";

    /// A song whose two fixture takes both point at decodable WAVs under the temp store.
    #[allow(clippy::field_reassign_with_default)] // `Console`'s metronome field is private.
    fn state_with_wavs(root: &TempRoot) -> AppState {
        state_with_wav_seconds(root, 2.0)
    }

    /// [`state_with_wavs`] with a chosen take length, for the 5 s scrub steps.
    #[allow(clippy::field_reassign_with_default)]
    fn state_with_wav_seconds(root: &TempRoot, seconds: f64) -> AppState {
        let mut song = crate::domain::fixtures::small_song();
        let store = Store::with_root(root.path());
        for (index, take) in song.takes.iter_mut().enumerate() {
            let file = format!("Takes/Take_{}.wav", index + 1);
            take.file = file.clone();
            take.trim_start = 0.0;
            take.trim_end = 0.0;
            let path = store.take_path(song.id, &file);
            std::fs::create_dir_all(path.parent().expect("take folder")).expect("take folder");
            write_wav(&path, seconds).expect("wav fixture");
        }
        let mut console = crate::ui::console::Console::default();
        console.store = Some(store);
        AppState {
            selection: Selection::Song(song.id),
            doc: crate::ui::sheet::SheetDoc {
                song: Some(song),
                ..Default::default()
            },
            console,
            ..AppState::default()
        }
    }

    /// A song with takes and a failed player, so the shared strip is mounted without decoding
    /// audio for tests that only need its presence or layout.
    fn state_with_failed_transport() -> AppState {
        let mut state = AppState::default();
        let song = crate::domain::fixtures::small_song();
        state.selection = Selection::Song(song.id);
        state.doc.song = Some(song);
        state
            .audio
            .playback
            .audition(std::path::Path::new("/nonexistent-take.m4a"), (0.0, 0.0))
            .expect_err("missing audio fails");
        state
    }

    /// Mono 16-bit WAV; `AudioClip` decodes it without a codec feature.
    fn write_wav(path: &std::path::Path, seconds: f64) -> std::io::Result<()> {
        const RATE: u32 = 8_000;
        let frames = (seconds * f64::from(RATE)).round() as u32;
        let data_len = frames * 2;
        let mut bytes = Vec::with_capacity(44 + data_len as usize);
        bytes.extend_from_slice(b"RIFF");
        bytes.extend_from_slice(&(36 + data_len).to_le_bytes());
        bytes.extend_from_slice(b"WAVEfmt ");
        bytes.extend_from_slice(&16u32.to_le_bytes());
        bytes.extend_from_slice(&1u16.to_le_bytes());
        bytes.extend_from_slice(&1u16.to_le_bytes());
        bytes.extend_from_slice(&RATE.to_le_bytes());
        bytes.extend_from_slice(&(RATE * 2).to_le_bytes());
        bytes.extend_from_slice(&2u16.to_le_bytes());
        bytes.extend_from_slice(&16u16.to_le_bytes());
        bytes.extend_from_slice(b"data");
        bytes.extend_from_slice(&data_len.to_le_bytes());
        for frame in 0..frames {
            let sample = ((frame as f32 * 0.05).sin() * 0.2 * f32::from(i16::MAX)) as i16;
            bytes.extend_from_slice(&sample.to_le_bytes());
        }
        std::fs::write(path, bytes)
    }

    fn label_of(rt: &Runtime<AppState>, key: &str) -> Option<String> {
        rt.elements()
            .into_iter()
            .find(|element| element.key.as_deref() == Some(key))
            .and_then(|element| element.label)
    }

    fn a11y_node<'a>(node: &'a Value, key: &str) -> Option<&'a Value> {
        if node["key"] == key {
            return Some(node);
        }
        node["children"]
            .as_array()
            .into_iter()
            .flatten()
            .find_map(|child| a11y_node(child, key))
    }

    fn key(rt: &mut Runtime<AppState>, key: Key) {
        rt.key(KeyEvent {
            key,
            mods: Mods::default(),
        });
        rt.frame(0.0);
    }

    /// A paused audition of the first take, with `trim` applied, rendered in the shell.
    fn paused_take(root: &TempRoot, seconds: f64, trim: (f64, f64)) -> Runtime<AppState> {
        let mut state = state_with_wav_seconds(root, seconds);
        let id = state.doc.song.as_ref().expect("song").takes[0].id;
        let take = &mut state.doc.song.as_mut().expect("song").takes[0];
        take.trim_start = trim.0;
        take.trim_end = trim.1;
        crate::ui::console::play_take(&mut state, id);
        state.audio.playback.pause();
        runtime(state)
    }

    fn track(rt: &Runtime<AppState>) -> [f32; 4] {
        rt.presented("strip-progress")
            .map(|(rect, _)| rect)
            .expect("the strip mounts a scrub track")
    }

    /// The whole flow in one go: a decodable take, a menu Edit that opens its review, the
    /// in-sheet transport playing the draft (no shared strip above a review), live progress
    /// on the row tile after one cadence, and pause from the same transport.
    #[test]
    fn review_transport_plays_the_reviewed_take_and_shows_progress() {
        let root = TempRoot::new("shell-strip-play");
        let state = state_with_wavs(&root);
        let id = state.doc.song.as_ref().expect("song").takes[0].id;
        let mut rt = runtime(state);

        rt.click(&format!("take-menu-{id}"));
        rt.frame(0.0);
        rt.click(&format!("take-edit-{id}"));
        rt.frame(0.0);
        assert_eq!(
            rt.state.console.selected_take,
            Some(id),
            "the menu edit leaves a selection"
        );
        assert!(
            rt.find("strip-play").is_none(),
            "no shared strip above a review: the sheet's transport owns playback"
        );
        assert!(
            rt.find("review-play").is_some(),
            "the review transport mounts"
        );

        rt.click("review-play");
        rt.frame(0.0);
        assert_eq!(
            rt.state.audio.playback.state(),
            PlaybackState::Playing,
            "the review transport's play key starts the take"
        );
        assert_eq!(label_of(&rt, "review-play").as_deref(), Some("Play"));

        std::thread::sleep(std::time::Duration::from_millis(320));
        rt.update(|s, tx| {
            crate::ui::console::app_poll(s, 0.0, tx);
        });
        rt.frame(0.0);
        assert!(
            rt.state.audio.playback.progress().get() > 0.0,
            "the playhead advanced"
        );
        let fill = rt
            .presented(&format!("take-progress-fill-{id}"))
            .map(|([_, _, width, _], _)| width)
            .unwrap_or(0.0);
        assert!(
            fill > 1.0,
            "the auditioning row's progress fill is {fill} pt wide"
        );

        rt.click("review-pause");
        rt.frame(0.0);
        assert_eq!(
            rt.state.audio.playback.state(),
            PlaybackState::Paused,
            "the review transport pauses"
        );
    }

    #[test]
    fn quick_capture_plays_the_pinned_take_even_when_another_is_selected() {
        let root = TempRoot::new("quick-capture-pinned");
        let mut state = state_with_wavs(&root);
        let song = state.doc.song.as_ref().expect("song");
        let pinned = song.main_take().expect("pinned take").id;
        let other = song
            .takes
            .iter()
            .find(|take| take.id != pinned)
            .expect("other take")
            .id;
        state.console.selected_take = Some(other);
        let mut rt = runtime(state);
        let pinned_key = format!("take-{pinned}");
        let mut mounted = rt
            .elements()
            .into_iter()
            .filter(|element| element.key.as_deref() == Some(&pinned_key));
        assert!(
            mounted
                .next()
                .is_some_and(|element| element.path.contains("pinned-take-card"))
        );
        assert!(
            mounted.next().is_none(),
            "the pinned take is only shown once"
        );

        rt.click("pinned-take-play");
        rt.frame(0.0);
        assert_eq!(rt.state.console.auditioned_take, Some(pinned));
        assert_eq!(rt.state.audio.playback.state(), PlaybackState::Playing);
        assert_eq!(
            label_of(&rt, "pinned-take-play").as_deref(),
            Some("Pause pinned take")
        );

        rt.click("pinned-take-play");
        rt.frame(0.0);
        assert_eq!(rt.state.audio.playback.state(), PlaybackState::Paused);
        assert_eq!(
            label_of(&rt, "pinned-take-play").as_deref(),
            Some("Resume pinned take")
        );
        rt.click(&format!("take-audition-{other}"));
        rt.frame(0.0);
        assert_eq!(rt.state.console.auditioned_take, Some(other));
        assert!(
            rt.find("strip-play").is_some(),
            "the other take has transport"
        );
    }

    #[test]
    fn strip_renders_a_failed_player_instead_of_silence() {
        let rt = runtime(state_with_failed_transport());
        assert!(rt.find("strip-failure").is_some());
        assert_eq!(label_of(&rt, "strip-play").as_deref(), Some(PLAY_LABEL));
    }

    #[test]
    fn strip_does_not_mount_without_a_take() {
        let mut state = AppState::default();
        let song = crate::domain::fixtures::empty_song();
        state.selection = Selection::Song(song.id);
        state.doc.song = Some(song);
        let rt = runtime(state);
        assert!(rt.find("strip").is_none(), "no transport without a take");
        assert!(rt.find("strip-play").is_none());
        assert!(rt.find("strip-progress").is_none());
    }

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
    fn strip_mounts_above_the_console_footer_inside_its_padding() {
        let rt = runtime(state_with_failed_transport());
        let strips: Vec<_> = rt
            .elements()
            .into_iter()
            .filter(|element| element.key.as_deref() == Some("strip"))
            .collect();
        assert_eq!(strips.len(), 1, "one strip inside the console");
        let strip = &strips[0];
        assert!(
            strip.path.split('/').any(|segment| segment == "console"),
            "the strip is inside the console pane: {}",
            strip.path
        );

        let ([x, _, width, height], _) = rt.presented("strip").expect("the strip is mounted");
        let ([cx, cy, cw, ch], _) = rt.presented("console").expect("the console is mounted");
        assert!(
            (height - crate::theme::metrics::STRIP_H).abs() < 0.5,
            "the strip keeps its 52 pt height: {height}"
        );
        assert!(
            (width - (cw - 2.0 * crate::theme::metrics::CONSOLE_PAD)).abs() < 1.0,
            "the strip is the console's content width: {width} in {cw}"
        );
        assert!(x >= cx, "the strip starts inside the console: {x} vs {cx}");
        assert!(x + width <= cx + cw, "the strip ends inside the console");
        let strip_bottom = rt
            .presented("strip")
            .map(|([_, y, _, h], _)| y + h)
            .unwrap_or(0.0);
        let ([_, footer_y, _, footer_h], _) = rt.presented("console-footer").expect("footer");
        assert!(strip_bottom <= footer_y, "the strip sits above the footer");
        assert!(
            (footer_y + footer_h - (cy + ch)).abs() < 1.0,
            "the footer sits at the bottom"
        );
    }

    /// Policy C audit: the Text Size pref scales the chrome type tokens with the sheet, so at
    /// both grid extremes the workspace and Settings must still mount with everything painted
    /// inside the window (fixed-height rows included). Scrollable content may be taller than
    /// its viewport — its *visible* rect is what must stay in the window.
    #[test]
    fn chrome_type_scales_to_both_grid_extremes_without_leaving_the_window() {
        for scale in [0.8, 1.3] {
            for settings in [false, true] {
                let mut state = if settings {
                    AppState {
                        text_scale: scale,
                        screen: crate::app::Screen::Settings,
                        ..AppState::default()
                    }
                } else {
                    state_with_failed_transport()
                };
                state.text_scale = scale;
                let rt = runtime(state);
                for element in rt.elements() {
                    let [x, y, w, h] = element.visible;
                    assert!(
                        x >= -1.0 && y >= -1.0 && x + w <= 1181.0 && y + h <= 761.0,
                        "scale {scale} settings={settings}: {:?} paints outside the window: {element:?}",
                        element.key,
                    );
                    if !element.path.contains("scroll") {
                        let [x, y, w, h] = element.rect;
                        assert!(
                            x >= -1.0 && y >= -1.0 && x + w <= 1181.0 && y + h <= 761.0,
                            "scale {scale} settings={settings}: {:?} lays out outside the window: {element:?}",
                            element.key,
                        );
                    }
                }
                if !settings {
                    let (_, strip_h) = rt
                        .presented("strip")
                        .map(|(rect, _)| (rect[0], rect[3]))
                        .expect("the strip is mounted");
                    assert!(
                        (strip_h - crate::theme::metrics::STRIP_H).abs() < 0.5,
                        "scale {scale}: the strip keeps its fixed height: {strip_h}"
                    );
                }
            }
        }
    }

    #[test]
    fn clicking_the_track_seeks_to_the_trim_midpoint() {
        let root = TempRoot::new("shell-strip-seek-click");
        let mut rt = paused_take(&root, 2.0, (0.4, 1.2));
        let track = track(&rt);
        let (x, y) = (track[0] + track[2] * 0.5, track[1] + track[3] * 0.5);
        rt.pointer_down(x, y);
        rt.pointer_up(x, y);
        rt.frame(0.0);

        assert_eq!(rt.state.audio.playback.state(), PlaybackState::Paused);
        assert!(
            (rt.state.audio.playback.elapsed() - 0.4).abs() < 0.01,
            "50 % of 0.4..1.2 is 0.4 s in, got {}",
            rt.state.audio.playback.elapsed()
        );
        assert!((rt.state.audio.playback.progress().get() - 0.5).abs() < 0.01);
    }

    #[test]
    fn dragging_the_track_scrubs_and_clamps_to_the_trim_window() {
        let root = TempRoot::new("shell-strip-seek-drag");
        let mut rt = paused_take(&root, 2.0, (0.4, 1.2));
        let track = track(&rt);
        let y = track[1] + track[3] * 0.5;
        let at = |fraction: f32| track[0] + track[2] * fraction;

        rt.pointer_down(at(0.5), y);
        rt.frame(0.0);

        rt.pointer_move(at(0.25), y);
        rt.frame(0.0);
        assert!(
            (rt.state.audio.playback.progress().get() - 0.25).abs() < 0.02,
            "25 % follows the pointer: {}",
            rt.state.audio.playback.progress().get()
        );
        assert!((rt.state.audio.playback.elapsed() - 0.2).abs() < 0.02);

        rt.pointer_move(at(0.75), y);
        rt.frame(0.0);
        assert!(
            (rt.state.audio.playback.progress().get() - 0.75).abs() < 0.02,
            "75 % follows the pointer: {}",
            rt.state.audio.playback.progress().get()
        );
        assert!((rt.state.audio.playback.elapsed() - 0.6).abs() < 0.02);

        rt.pointer_move(at(0.0) - 20.0, y);
        rt.frame(0.0);
        assert_eq!(rt.state.audio.playback.progress().get(), 0.0);
        assert!(rt.state.audio.playback.elapsed().abs() < 1e-6);

        rt.pointer_move(at(1.0) + 20.0, y);
        rt.frame(0.0);
        assert_eq!(rt.state.audio.playback.progress().get(), 1.0);
        assert!((rt.state.audio.playback.elapsed() - 0.8).abs() < 1e-3);

        rt.pointer_up(at(1.0) + 20.0, y);
        rt.frame(0.0);
        assert_eq!(rt.state.audio.playback.state(), PlaybackState::Paused);
    }

    #[test]
    fn strip_track_is_a_labelled_slider_with_five_second_steps() {
        let root = TempRoot::new("shell-strip-a11y");
        let rt = paused_take(&root, 12.0, (0.0, 0.0));
        let tree = rt.accessibility_json();
        let track = a11y_node(&tree, "strip-progress").expect("the track is a slider");
        assert_eq!(track["role"], "slider");
        assert_eq!(track["name"], "Playback position");
        let range = track["range"]
            .as_array()
            .map(|items| items.to_vec())
            .unwrap_or_default();
        assert_eq!(range.len(), 4, "a slider carries value, bounds and step");
        assert_eq!(range[0].as_f64(), Some(0.0));
        assert_eq!(range[1].as_f64(), Some(0.0));
        assert!(
            (range[2].as_f64().unwrap_or(0.0) - 12.0).abs() < 0.01,
            "the range is in seconds: {range:?}"
        );
        assert_eq!(range[3].as_f64(), Some(5.0), "←/→ step in 5 s");
    }

    #[test]
    fn track_arrow_keys_seek_by_five_seconds() {
        let root = TempRoot::new("shell-strip-keys");
        let mut rt = paused_take(&root, 12.0, (0.0, 0.0));
        let track = track(&rt);
        let (x, y) = (track[0] + track[2] * 0.5, track[1] + track[3] * 0.5);
        rt.pointer_down(x, y);
        rt.pointer_up(x, y);
        rt.frame(0.0);
        assert_eq!(rt.presented_focus_key(), Some("strip-progress"));
        assert!((rt.state.audio.playback.elapsed() - 6.0).abs() < 0.05);

        key(&mut rt, Key::Right);
        assert!(
            (rt.state.audio.playback.elapsed() - 11.0).abs() < 0.05,
            "→ adds 5 s, got {}",
            rt.state.audio.playback.elapsed()
        );

        key(&mut rt, Key::Left);
        assert!(
            (rt.state.audio.playback.elapsed() - 6.0).abs() < 0.05,
            "← subtracts 5 s, got {}",
            rt.state.audio.playback.elapsed()
        );
    }

    #[test]
    fn focus_mode_collapses_both_panes_and_restores_them() {
        let mut rt = runtime(state_with_failed_transport());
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
        assert!(
            a11y_node(&rt.accessibility_json(), "strip").is_none(),
            "the strip hides with the console"
        );

        rt.click("toolbar-focus");
        rt.frame(0.0);
        assert!(!rt.state.focus_mode);
        assert!(rt.state.overlays.sidebar_pane.is_open());
        assert!(rt.state.overlays.console_pane.is_open());
        assert!(
            a11y_node(&rt.accessibility_json(), "strip").is_some(),
            "the strip returns with the console"
        );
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
    fn shell_mounts_every_piece_with_resizable_panes() {
        let rt = runtime(state_with_failed_transport());
        for key in [
            "sidebar",
            "sheet",
            "console",
            "strip",
            "toolbar",
            "toolbar-title",
            "toolbar-details",
            "toolbar-title",
            "toolbar-focus",
            "toolbar-add-chord",
            "toolbar-more",
            "strip-play",
            "library-empty",
        ] {
            assert!(rt.find(key).is_some(), "{key} is not mounted");
        }
        assert_eq!(rt.state.overlays.sidebar_pane.min_width(), 220.0);
        assert_eq!(rt.state.overlays.sidebar_pane.max_width(), 320.0);
        assert_eq!(rt.state.overlays.console_pane.min_width(), 300.0);
        assert_eq!(rt.state.overlays.console_pane.max_width(), 460.0);
    }

    #[test]
    fn pane_widths_restore_clamped_and_persist_after_a_resize() {
        let root = TempRoot::new("pane-widths");
        let path = root.path().join("prefs.json");
        {
            let mut prefs = Prefs::at(&path);
            prefs.set_sidebar_width(268.0).expect("seed sidebar");
            prefs.set_console_width(404.0).expect("seed console");
        }

        let mut state = AppState::default();
        restore_pane_widths(&mut state, &Prefs::at(&path));
        assert_eq!(state.overlays.sidebar_pane.width(), 268.0);
        assert_eq!(state.overlays.console_pane.width(), 404.0);
        assert_eq!(state.overlays.sidebar_width_saved, 268.0);
        assert_eq!(state.overlays.console_width_saved, 404.0);

        // A saved width from another window size or an older range is clamped by PaneState.
        let mut out_of_range = Prefs::at(&path);
        out_of_range.set_sidebar_width(999.0).expect("wide sidebar");
        out_of_range.set_console_width(1.0).expect("narrow console");
        restore_pane_widths(&mut state, &out_of_range);
        assert_eq!(state.overlays.sidebar_pane.width(), 320.0);
        assert_eq!(state.overlays.console_pane.width(), 300.0);

        // A settled resize writes both the current pane widths and the local saved values.
        state.overlays.sidebar_pane.set_width(301.0);
        state.overlays.console_pane.set_width(333.0);
        let mut prefs = Prefs::at(&path);
        persist_pane_widths_with(&mut state, &mut prefs);
        let saved = Prefs::at(&path);
        assert_eq!(saved.sidebar_width(), Some(301.0));
        assert_eq!(saved.console_width(), Some(333.0));
        assert_eq!(state.overlays.sidebar_width_saved, 301.0);
        assert_eq!(state.overlays.console_width_saved, 333.0);
    }

    #[test]
    fn toolbar_title_is_middle_truncated_inside_its_band() {
        let mut s = AppState::default();
        let id = uuid::Uuid::new_v4();
        s.selection = crate::app::Selection::Song(id);
        s.library.songs.push(crate::store::SongSummary {
            id,
            name: "A Chorus Line That Is Far Too Long For Any Toolbar".to_owned(),
            artist: None,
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
        let ([x, _, width, _], _) = rt.presented("error-callout").expect("the alert mounts");
        assert!(
            width <= crate::theme::metrics::ERROR_BANNER_MAX_W + 0.5,
            "the banner stays a compact card: {width}"
        );
        assert!(
            (x + width / 2.0 - 590.0).abs() < 0.5,
            "the banner is centred in the 1180 pt window: {x} + {width} / 2"
        );
    }

    /// The kit the shell renders with keeps the theme's tokens and only flips the Escape flag.
    #[test]
    fn shell_kit_is_the_theme_kit_plus_popover_escape() {
        let shell = kit(crate::schemes::DEFAULT, true);
        let theme_kit = theme::kit(crate::schemes::DEFAULT, true);
        assert!(shell.popover_escape);
        assert!(!theme_kit.popover_escape);
        assert_eq!(shell.c.bg_base.hex(), theme_kit.c.bg_base.hex());
        assert!(
            std::ptr::eq(
                kit(crate::schemes::DEFAULT, true),
                kit(crate::schemes::DEFAULT, true),
            ),
            "the shell kit is cached"
        );
    }
}
