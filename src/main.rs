//! Demo Desk — a music rough-draft assistant for singer-songwriters.
//!
//! Rune port of the macOS SwiftUI app. This crate is organized as one unit per surface; see
//! `docs/plan/03-work-breakdown.md`. Phase 0 (U00) commits the module skeleton, `AppState`,
//! `actions`, the scene registry and the scripts; later units fill the bodies.
// `deny`, not `forbid`: U05's native capture bridge is the one module allowed to declare its
// AudioToolbox/CoreAudio FFI, and it opts in with `#![allow(unsafe_code)]` at `src/audio/native`.
// Everywhere else `deny` is identical to `forbid` (see also `[lints.rust]` in Cargo.toml).
#![deny(unsafe_code)]
// Tests may unwrap; production code may not (see `[lints.clippy]` in Cargo.toml).
#![cfg_attr(test, allow(clippy::unwrap_used, clippy::expect_used))]
// The U00 scaffold stubs are gone as of U15. What remains under this allow is module API whose
// only caller is that module's own tests (and a few verbs another unit's tests exercise), so the
// binary target would otherwise flag it. Every entry was checked: none is unreachable product
// code.
#![allow(dead_code)]

mod actions;
mod app;
mod audio;
mod copy;
mod domain;
mod keys;
mod menus;
mod schemes;
mod store;
mod testsupport;
mod theme;
mod ui;

#[cfg(test)]
mod journey;
#[cfg(test)]
mod perf;

use rune::{AppSpec, Tx};

use app::AppState;

type Scene = (&'static str, fn(&mut AppState));

/// Every visual state, addressable with `--scene NAME`.
///
/// Units add their own scenes by implementing the builder in their module; the registry itself is
/// owned by Phase 0 so two units never edit this file.
const SCENES: &[Scene] = &[
    ("empty", ui::library::scene_empty),
    ("library", ui::library::scene_library),
    ("library-archived", ui::library::scene_library_archived),
    (
        "library-launch-error",
        ui::library::scene_library_launch_error,
    ),
    ("sheet", ui::sheet::scene_sheet),
    ("sheet-empty", ui::sheet::scene_sheet_empty),
    ("sheet-long", ui::sheet::scene_sheet_long),
    ("chords", ui::chords::scene_chords),
    ("chords-drag", ui::chords::scene_chords_drag),
    ("chords-inline", ui::chords::scene_chords_inline),
    ("chords-popover", ui::chords::scene_chords_popover),
    ("chords-take-flags", ui::chords::scene_chords_take_flags),
    ("console-armed", ui::console::scene_armed),
    ("console-recording", ui::console::scene_recording),
    ("console-review", ui::console::scene_review),
    ("console-missing", ui::console::scene_missing_review),
    ("details", ui::details::scene_details),
    ("focus", |s| {
        ui::library::scene_empty(s);
        ui::shell::set_focus_mode(s, true);
    }),
    ("light", |s| {
        ui::library::scene_library(s);
        s.appearance = rune::ColorScheme::Light;
    }),
    ("settings-light", |s| {
        let _ = crate::ui::settings::open(s, &mut rune::Tx::default());
        s.appearance = rune::ColorScheme::Light;
        s.settings_tab = crate::app::SettingsTab::Lyrics;
    }),
    ("theme-tokyonight", |s| {
        ui::sheet::scene_sheet(s);
        s.theme = crate::schemes::index("tokyonight");
    }),
    ("theme-gruvbox", |s| {
        ui::sheet::scene_sheet(s);
        s.theme = crate::schemes::index("gruvbox");
    }),
    ("theme-solarized", |s| {
        ui::sheet::scene_sheet(s);
        s.theme = crate::schemes::index("solarized");
        s.appearance = rune::ColorScheme::Light;
    }),
    ("settings-tokyonight", |s| {
        let _ = crate::ui::settings::open(s, &mut rune::Tx::default());
        s.theme = crate::schemes::index("tokyonight");
    }),
    ("more-menu", |s| {
        ui::sheet::scene_sheet(s);
        s.overlays.more = true;
    }),
    ("settings", |s| {
        let _ = crate::ui::settings::open(s, &mut rune::Tx::default());
    }),
    ("settings-lyrics", |s| {
        let _ = crate::ui::settings::open(s, &mut rune::Tx::default());
        s.settings_tab = crate::app::SettingsTab::Lyrics;
        // #84: the two sizes off their defaults in opposite directions, so the capture shows
        // the independent sliders and the preview chip at its own size.
        s.text_scale = 1.15;
        s.chord_scale = 0.85;
    }),
    ("settings-recording", |s| {
        let _ = crate::ui::settings::open(s, &mut rune::Tx::default());
        s.settings_tab = crate::app::SettingsTab::Recording;
    }),
    ("settings-shortcuts", |s| {
        let _ = crate::ui::settings::open(s, &mut rune::Tx::default());
        s.settings_tab = crate::app::SettingsTab::Shortcuts;
    }),
    ("settings-about", |s| {
        let _ = crate::ui::settings::open(s, &mut rune::Tx::default());
        s.settings_tab = crate::app::SettingsTab::About;
    }),
    ("error-mic-denied", ui::console::scene_error_mic),
    ("error-missing-file", ui::console::scene_error_missing),
    ("error-export", ui::overlays::scene_export_error),
    ("export-saved", ui::overlays::scene_export_saved),
    ("theme-swatches", ui::chrome::scene_theme_swatches),
];

/// Per-frame work: library scan kickoff, autosave debounce and console polling.
fn poll(s: &mut AppState, now: f64, tx: &mut Tx) -> bool {
    let mut changed = crate::ui::library::ensure_loaded(s, tx);
    changed |= crate::ui::save::app_poll(s, now, tx);
    changed |= crate::ui::console::app_poll(s, now, tx);
    changed
}

fn main() -> std::process::ExitCode {
    use std::process::ExitCode;
    use store::session::{self, Claim};

    rune::set_app_id(store::paths::APP_ID);
    let headless = rune::is_headless();
    // Claim the actual songs directory before Rune initializes the app or starts the launch sweep.
    // This also covers a forced new bundle instance and never takes over from a hung process.
    let _songs_lock = match session::claim() {
        Ok(Claim::Acquired(lock)) => lock,
        Ok(Claim::Occupied(pid)) if !headless => {
            #[cfg(target_os = "macos")]
            if let Some(pid) = pid {
                session::activate_owner(pid);
            }
            return ExitCode::SUCCESS;
        }
        Ok(Claim::Occupied(_)) => {
            eprintln!("Demo Desk: the songs directory is in use; choose a separate RUNE_DIRS_ROOT");
            return ExitCode::FAILURE;
        }
        Err(error) => {
            eprintln!("Demo Desk: could not lock the songs directory: {error}");
            return ExitCode::FAILURE;
        }
    };
    let spec = AppSpec::<AppState> {
        scenes: SCENES,
        min_size: Some((1140.0, 640.0)),
        on_key: Some(keys::on_key),
        poll: Some(poll),
        ..AppSpec::new("Demo Desk", (1180.0, 760.0), AppState::default, ui::view)
    };

    // The handle lets background work (scan, save, migration) land state on the UI thread.
    let app = rune::App::new(spec);
    let handle = app.handle();
    let app = menus::items().into_iter().fold(app, rune::App::menu_item);
    app.init(move || {
        #[allow(unused_mut)] // mutating the capture backend is feature-gated below
        let mut state = AppState {
            handle: Some(handle.clone()),
            ..AppState::default()
        };
        let prefs = crate::store::Prefs::open();
        state.appearance = prefs
            .appearance()
            .map(|text| crate::ui::settings::appearance_from_pref(&text))
            .unwrap_or(rune::ColorScheme::System);
        if state.appearance != rune::ColorScheme::System {
            // The native chrome (title bar, menus, panels) follows the stored override before
            // the first frame; every app surface resolves it through `ui::dark`.
            handle.set_color_scheme(state.appearance);
        }
        state.theme = prefs
            .theme()
            .map(|id| crate::schemes::index(&id))
            .unwrap_or(crate::schemes::DEFAULT);
        state.mono_lyrics = prefs.mono_lyrics();
        // #84: the legacy `text_size` pref seeds the lyrics size (see `Prefs::lyrics_text_size`);
        // the chord size defaults to 1.0. Both snap onto the sliders' 5% grid.
        state.text_scale = crate::theme::snap_text_scale(prefs.lyrics_text_size().unwrap_or(1.0));
        state.chord_scale = crate::theme::snap_text_scale(prefs.chord_text_size().unwrap_or(1.0));
        state.console.click = prefs.click_enabled();
        if let Some(mode) = prefs
            .channel_mode()
            .and_then(|m| crate::audio::capture::ChannelMode::from_pref(&m))
        {
            state.console.channels = mode;
        }
        // U05: per-device capture with channel selection and the ExtAudioFile AAC writer.
        #[cfg(feature = "native-capture")]
        state
            .audio
            .capture
            .set_backend(Box::new(crate::audio::native::NativeBackend::default()));
        state
    })
    // Required: our custom items replace the default bar, so the standard Edit menu (Undo,
    // Redo, Cut, Copy, Paste) must be installed explicitly for field-level editing.
    .standard_menus()
    .on_key_capture(keys::on_key_capture)
    .on_close(crate::ui::save::on_close)
    .on_quit(crate::ui::save::on_quit)
    .on_close_request(crate::ui::save::on_close_request)
    .on_power(crate::ui::save::on_power)
    .run();
    // Leave release to the OS so even a worker still winding down cannot outlive the lock.
    std::process::exit(0);
}

#[cfg(test)]
mod tests {
    use super::SCENES;
    use crate::app::AppState;
    use crate::ui;
    use std::collections::HashSet;

    #[test]
    fn scene_names_are_unique_and_stable() {
        let names: HashSet<&str> = SCENES.iter().map(|(name, _)| *name).collect();
        assert_eq!(names.len(), SCENES.len(), "duplicate scene name");
        assert!(names.contains("console-review"));
        assert!(names.contains("chords"));
    }

    fn scene_runtime(name: &str) -> rune::Runtime<AppState> {
        let (_, build) = SCENES
            .iter()
            .find(|(scene, _)| *scene == name)
            .unwrap_or_else(|| panic!("{name} is not registered"));
        let mut state = AppState::default();
        build(&mut state);
        let env = rune::Env {
            system_dark: true,
            scale: 2.0,
        };
        let mut rt = rune::Runtime::new(state, ui::view, (1180.0, 760.0), env);
        rt.frame(0.0);
        rt
    }

    #[test]
    fn focus_scene_collapses_panes_instead_of_only_setting_a_flag() {
        let empty = scene_runtime("empty");
        let focus = scene_runtime("focus");

        assert!(empty.state.overlays.sidebar_pane.is_open());
        assert!(empty.state.overlays.console_pane.is_open());
        assert!(focus.state.focus_mode);
        assert!(!focus.state.overlays.sidebar_pane.is_open());
        assert!(!focus.state.overlays.console_pane.is_open());

        let (empty_sheet_x, _) = empty.find("sheet").unwrap_or((0.0, 0.0));
        let (focus_sheet_x, _) = focus.find("sheet").unwrap_or((0.0, 0.0));
        assert!(
            focus_sheet_x > empty_sheet_x + 80.0,
            "the sheet takes the collapsed space: empty {empty_sheet_x}, focus {focus_sheet_x}"
        );
    }

    #[test]
    fn shell_keeps_the_shipped_pane_widths() {
        let env = rune::Env {
            system_dark: true,
            scale: 2.0,
        };
        let mut rt = rune::Runtime::new(AppState::default(), ui::view, (1180.0, 760.0), env);
        rt.frame(0.0);

        let centre = |key: &str| {
            let Some((x, y)) = rt.find(key) else {
                panic!("{key} is not mounted");
            };
            (x, y)
        };

        let (sidebar_x, _) = centre("sidebar");
        let (sheet_x, _) = centre("sheet");
        let (console_x, _) = centre("console");
        let (_, strip_y) = centre("strip");

        // 232 | 1 | flexible | 1 | 440 at 1180 wide; the strip is 52 tall at the bottom.
        assert!(
            (sidebar_x - 116.0).abs() < 1.0,
            "sidebar centre {sidebar_x}"
        );
        assert!((sheet_x - 486.5).abs() < 1.0, "sheet centre {sheet_x}");
        assert!(
            (console_x - 960.0).abs() < 1.0,
            "console centre {console_x}"
        );
        assert!((strip_y - 734.0).abs() < 1.0, "strip centre {strip_y}");
    }
}
