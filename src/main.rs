//! Demo Desk — a music rough-draft assistant for singer-songwriters.
#![deny(unsafe_code)]
#![cfg_attr(test, allow(clippy::unwrap_used, clippy::expect_used))]

mod actions;
mod app;
mod audio;
mod copy;
mod domain;
mod import;
mod keys;
mod menus;
mod schemes;
mod shortcuts;
mod store;
#[cfg(test)]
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
const SCENES: &[Scene] = &[
    ("empty", ui::library::scene_empty),
    ("import-review", ui::import::scene),
    ("import-edit", ui::import::scene_edit),
    ("import-append", ui::import::scene_append),
    ("import-preparing", ui::import::scene_preparing),
    ("import-reading", ui::import::scene_reading),
    ("import-formatting", ui::import::scene_formatting),
    ("import-error", ui::import::scene_error),
    ("library", ui::library::scene_library),
    ("section-menu", ui::library::scene_section_menu),
    ("confirm-archive", ui::overlays::scene_confirm_archive),
    (
        "library-launch-error",
        ui::library::scene_library_launch_error,
    ),
    ("sheet", ui::sheet::scene_sheet),
    ("sheet-empty", ui::sheet::scene_sheet_empty),
    ("sheet-long", ui::sheet::scene_sheet_long),
    ("sheet-wrapped", ui::sheet::scene_sheet_wrapped),
    ("sheet-horizontal", |s| {
        ui::sheet::scene_sheet_wrapped(s);
        s.wrap_lyrics = false;
    }),
    ("chords", ui::chords::scene_chords),
    ("chords-transpose", ui::chords::scene_chords_transpose),
    ("chords-drag", ui::chords::scene_chords_drag),
    ("chords-inline", ui::chords::scene_chords_inline),
    ("chords-popover", ui::chords::scene_chords_popover),
    ("console-armed", ui::console::scene_armed),
    ("console-rename", ui::console::scene_rename),
    ("console-countdown", ui::console::scene_countdown),
    ("console-recording", ui::console::scene_recording),
    ("console-review", ui::console::scene_review),
    ("console-review-fresh", ui::console::scene_review_fresh),
    ("console-missing", ui::console::scene_missing_review),
    ("details", ui::details::scene_details),
    ("details-transpose", ui::details::scene_details_transpose),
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
    ("settings-shortcuts-recording", |s| {
        let _ = crate::ui::settings::open(s, &mut rune::Tx::default());
        s.settings_tab = crate::app::SettingsTab::Shortcuts;
        s.shortcuts.recorder_mut("file.save").begin();
    }),
    (
        "settings-recently-deleted",
        ui::settings::scene_recently_deleted,
    ),
    (
        "settings-recently-deleted-empty",
        ui::settings::scene_recently_deleted_empty,
    ),
    ("settings-about", |s| {
        let _ = crate::ui::settings::open(s, &mut rune::Tx::default());
        s.settings_tab = crate::app::SettingsTab::About;
    }),
    ("error-mic-denied", ui::console::scene_error_mic),
    ("error-missing-file", ui::console::scene_error_missing),
    (
        "error-nothing-to-play",
        ui::chrome::scene_error_nothing_to_play,
    ),
    ("error-export", ui::overlays::scene_export_error),
    ("export-saved", ui::overlays::scene_export_saved),
    ("theme-swatches", ui::chrome::scene_theme_swatches),
];

/// Per-frame work: library scan kickoff, autosave debounce and console polling.
fn poll(s: &mut AppState, now: f64, tx: &mut Tx) -> bool {
    crate::shortcuts::sync_menu(s);
    let mut changed = crate::ui::library::ensure_loaded(s, tx);
    changed |= crate::ui::save::app_poll(s, now, tx);
    changed |= crate::ui::console::app_poll(s, now, tx);
    changed |= crate::ui::overlays::toast_poll(s, tx);
    crate::ui::shell::persist_pane_widths(s);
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
        min_size: Some(theme::metrics::WINDOW_MIN),
        on_key: Some(keys::on_key),
        poll: Some(poll),
        ..AppSpec::new("Demo Desk", (1180.0, 760.0), AppState::default, ui::view)
    };

    // The handle lets background work (scan, save, migration) land state on the UI thread.
    let app = rune::App::new(spec);
    let handle = app.handle();
    let app = menus::items().into_iter().fold(app, rune::App::menu_item);
    app.init(move || {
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
        state.shortcuts = crate::shortcuts::Shortcuts::load(&prefs);
        state.mono_lyrics = prefs.mono_lyrics();
        state.wrap_lyrics = prefs.wrap_lyrics();
        state.lyric_edit_policy = prefs.lyric_edit_policy();
        // The legacy `text_size` pref seeds the lyrics size; both sizes snap onto their grid.
        state.text_scale = crate::theme::snap_text_scale(prefs.lyrics_text_size().unwrap_or(1.0));
        state.chord_scale = crate::theme::snap_text_scale(prefs.chord_text_size().unwrap_or(1.0));
        ui::console::restore_preferences(&mut state, &prefs);
        ui::shell::restore_pane_widths(&mut state, &prefs);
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
    .on_placement(|s, placement, _| {
        s.workspace_placement = Some(placement);
        false
    })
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
    use crate::theme;
    use crate::ui;
    use std::collections::HashSet;

    #[test]
    fn scene_names_are_unique_and_stable() {
        let names: HashSet<&str> = SCENES.iter().map(|(name, _)| *name).collect();
        assert_eq!(names.len(), SCENES.len(), "duplicate scene name");
        assert!(names.contains("console-review"));
        assert!(names.contains("console-review-fresh"));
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

    fn rect(rt: &rune::Runtime<AppState>, key: &str) -> [f32; 4] {
        rt.elements()
            .into_iter()
            .find(|element| element.key.as_deref() == Some(key))
            .unwrap_or_else(|| panic!("{key} is not mounted"))
            .rect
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

        let empty_sheet = rect(&empty, "sheet");
        let focus_sheet = rect(&focus, "sheet");
        let side_widths = theme::metrics::SIDEBAR_W + theme::metrics::CONSOLE_W;
        assert!(focus_sheet[2] >= empty_sheet[2] + side_widths - 2.0);
    }

    #[test]
    fn shell_uses_the_configured_pane_widths() {
        let rt = scene_runtime("empty");
        let sidebar = rect(&rt, "sidebar");
        let sheet = rect(&rt, "sheet");
        let console = rect(&rt, "console");
        let footer = rect(&rt, "console-footer");

        assert!((sidebar[2] - theme::metrics::SIDEBAR_W).abs() < 1.0);
        assert!((console[2] - theme::metrics::CONSOLE_W).abs() < 1.0);
        assert!((sheet[0] - (sidebar[0] + sidebar[2])).abs() <= 1.0);
        assert!((console[0] - (sheet[0] + sheet[2])).abs() <= 1.0);
        assert!(footer[1] + footer[3] <= console[1] + console[3]);
    }
}
