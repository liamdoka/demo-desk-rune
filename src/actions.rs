//! The surface menus, keys and buttons call.
//!
//! One function per behaviour so the native menu, the toolbar and the keyboard map cannot drift.

use rune::Tx;

use crate::app::{AppError, AppState, ErrorKind};
use crate::copy;
use crate::domain::Song;
use crate::store::{self, ExportWrite};
use crate::ui::overlays::ExportNotice;

/// A command that acts on the workspace leaves Settings first, so the sheet, the console and the
/// anchors its popovers use are mounted when it runs.
fn to_workspace(s: &mut AppState) {
    if s.screen == crate::app::Screen::Settings {
        crate::ui::settings::close(s);
    }
}

pub fn new_song(s: &mut AppState, tx: &mut Tx) {
    to_workspace(s);
    crate::ui::library::create_song(s, tx);
}

pub fn save_now(s: &mut AppState, tx: &mut Tx) {
    crate::ui::save::flush(s, tx);
}

pub fn export_lyrics(s: &mut AppState, tx: &mut Tx) {
    to_workspace(s);
    let Some(song) = s.doc.song.as_ref() else {
        s.overlays.begin_export();
        s.overlays.export_notice = Some(ExportNotice::Failure(copy::EXPORT_NO_SONG.to_owned()));
        return;
    };
    let content = song.plain_text(true);
    let options = rune::FileDialogOptions {
        title: copy::EXPORT_TITLE.to_owned(),
        file_name: Some(export_file_name(song)),
        ..Default::default()
    }
    .filter("Text", &["txt"]);

    tx.save_file(
        options,
        move |s: &mut AppState, result: rune::FileDialogResult, _tx| match result {
            Ok(Some(path)) => write_export(s, path, content),
            Ok(None) => {}
            Err(error) => {
                s.overlays.begin_export();
                s.overlays.export_notice = Some(ExportNotice::Failure(error.to_string()));
            }
        },
    );
}

pub(crate) fn export_file_name(song: &Song) -> String {
    let base = crate::ui::details::normalized_name(&song.name).replace(['/', ':', '\\'], "-");
    format!("{base}.txt")
}

fn write_export(s: &mut AppState, path: std::path::PathBuf, content: String) {
    let attempt = s.overlays.begin_export();
    let handle = s.handle.clone();
    let queued = s.overlays.enqueue_export(move || {
        let result = store::write_export(&path, &content);
        if let Some(handle) = handle {
            handle.update_if(move |s, _tx| {
                if s.overlays.export_attempt != attempt {
                    return false;
                }
                match result {
                    Ok(ExportWrite::Saved) => {
                        s.overlays.toast(copy::EXPORT_SAVED);
                    }
                    Ok(ExportWrite::DirectorySyncFailed(error)) => {
                        s.overlays.export_notice =
                            Some(ExportNotice::SyncWarning(error.to_string()));
                    }
                    Err(error) => {
                        s.overlays.export_notice = Some(ExportNotice::Failure(error.to_string()));
                    }
                }
                true
            });
        }
    });
    if !queued {
        s.overlays.export_notice =
            Some(ExportNotice::Failure(copy::EXPORT_START_FAILED.to_owned()));
    }
}

pub fn toggle_record(s: &mut AppState, tx: &mut Tx) {
    to_workspace(s);
    if crate::ui::console::cancel_countdown(s, tx) {
        return;
    }
    if s.console.capture.is_busy() {
        crate::ui::console::stop_recording(s);
    } else {
        crate::ui::console::start_recording(s);
    }
}

pub fn toggle_focus_mode(s: &mut AppState, tx: &mut Tx) {
    crate::ui::shell::toggle_focus_mode(s, tx);
}

/// Space and the strip's transport. While a take is loaded this pauses/resumes; otherwise it
/// picks what to play: the console's selection, else the song's main take, else the earliest one.
/// With nothing playable it leaves a short inline hint instead of doing nothing silently.
pub fn toggle_playback(s: &mut AppState, _tx: &mut Tx) {
    toggle_transport(s);
}

/// [`toggle_playback`] without a `Tx`, for the key map and tests.
pub(crate) fn toggle_transport(s: &mut AppState) {
    // A take owns the output: never start or resume a second audio path underneath it. The
    // guard covers Starting as well as Recording/Finishing, so a pending permission prompt
    // cannot be overtaken by an audition either.
    if s.console.capture.attempt().is_some() {
        hint_capture_in_progress(s);
        return;
    }
    // Space in an open review is the review transport's play/pause over the draft trim, not
    // the generic transport over the stored trim.
    if crate::ui::console::toggle_review_playback(s) {
        return;
    }
    if s.audio.playback.is_active() {
        s.audio.playback.toggle();
        return;
    }
    let Some(song) = s.doc.song.as_ref() else {
        hint_nothing_to_play(s);
        return;
    };
    let exists = |id: &crate::domain::TakeId| song.takes.iter().any(|take| take.id == *id);
    let target = s
        .console
        .selected_take
        .filter(|id| exists(id))
        .or_else(|| song.main_take.filter(|id| exists(id)))
        .or_else(|| song.takes.first().map(|take| take.id));
    match target {
        Some(id) => crate::ui::console::play_take(s, id),
        None => hint_nothing_to_play(s),
    }
}

fn hint_nothing_to_play(s: &mut AppState) {
    s.error = Some(AppError {
        kind: ErrorKind::NothingToPlay,
        detail: "Add or select a take, then press play.".to_string(),
    });
}

/// The inline hint for Space/Play while a take is in flight. Refusing silently looked like a
/// broken transport; the hint names the state that has to finish first.
fn hint_capture_in_progress(s: &mut AppState) {
    s.error = Some(AppError {
        kind: ErrorKind::CaptureBusy,
        detail: "Finish or cancel the take before playing.".to_string(),
    });
}

pub fn stop_playback(s: &mut AppState, _tx: &mut Tx) {
    s.audio.playback.stop();
}

pub fn add_chord(s: &mut AppState, tx: &mut Tx) {
    if s.library.archive_write.is_some() {
        return;
    }
    to_workspace(s);
    crate::ui::chords::add_chord(s, tx);
}

pub fn open_settings(s: &mut AppState, tx: &mut Tx) {
    crate::ui::settings::open(s, tx);
}

pub fn song_details(s: &mut AppState, _tx: &mut Tx) {
    if s.library.archive_write.is_some() {
        return;
    }
    to_workspace(s);
    crate::ui::details::open(s);
}

pub fn find_in_library(s: &mut AppState, tx: &mut Tx) {
    to_workspace(s);
    crate::ui::library::focus_search(tx);
}

#[cfg(test)]
mod tests {
    use std::fs;
    use std::path::Path;
    use std::sync::mpsc;
    use std::time::Duration;

    use rune::{App, AppSpec, Env, Runtime};

    use super::*;
    use crate::testsupport::TempRoot;

    fn confirm_export(rt: &mut Runtime<AppState>, path: &Path, notes: &str) {
        let command = crate::menus::command("Export Lyrics…").expect("File menu command");
        rt.update(|s, tx| {
            s.doc.song.as_mut().expect("open song").notes = notes.to_owned();
            (command.action)(s, tx);
        });
        rt.frame(0.0);
        rt.resolve_file_dialog(Some(path.to_path_buf()))
            .expect("save dialog");
        rt.frame(0.0);
    }

    #[test]
    fn confirmed_exports_to_one_file_write_in_order_and_only_the_latest_toasts() {
        let root = TempRoot::new("ordered-exports");
        let path = root.path().join("lyrics.txt");
        let timeout = Duration::from_secs(5);
        let app = App::new(AppSpec::new(
            "Demo Desk",
            (1180.0, 760.0),
            AppState::default,
            crate::ui::view,
        ));
        let handle = app.handle();
        let mut rt = app
            .init(move || {
                let mut s = AppState {
                    handle: Some(handle),
                    ..AppState::default()
                };
                crate::ui::sheet::scene_sheet(&mut s);
                s
            })
            .headless_runtime(
                (1180.0, 760.0),
                Env {
                    system_dark: true,
                    scale: 1.0,
                },
            );
        rt.frame(0.0);

        // Hold the worker so both dialogs are confirmed before either write can run.
        let (start_first, first_gate) = mpsc::channel::<()>();
        assert!(rt.state.overlays.enqueue_export(move || {
            let _ = first_gate.recv();
        }));
        confirm_export(&mut rt, &path, "First export notes");

        let (read_first, first_result) = mpsc::channel();
        let (start_second, second_gate) = mpsc::channel::<()>();
        let first_path = path.clone();
        assert!(rt.state.overlays.enqueue_export(move || {
            let _ = read_first.send(fs::read_to_string(first_path));
            let _ = second_gate.recv();
        }));
        confirm_export(&mut rt, &path, "Second export notes");

        let (finished, second_result) = mpsc::channel();
        let second_path = path.clone();
        assert!(rt.state.overlays.enqueue_export(move || {
            let _ = finished.send(fs::read_to_string(second_path));
        }));

        assert!(!path.exists(), "confirmed exports wait for the worker");
        start_first.send(()).expect("release first write");
        let first = first_result
            .recv_timeout(timeout)
            .expect("first write finished")
            .expect("read first export");
        assert!(first.ends_with("\nNotes\nFirst export notes"), "{first:?}");
        rt.frame(0.0);
        assert!(
            rt.state.overlays.toasts.is_empty(),
            "stale result is fenced"
        );

        start_second.send(()).expect("release second write");
        let second = second_result
            .recv_timeout(timeout)
            .expect("second write finished")
            .expect("read second export");
        assert!(
            second.ends_with("\nNotes\nSecond export notes"),
            "{second:?}"
        );
        rt.frame(0.0);
        assert!(rt.find("toast-0").is_some(), "the newer write toasts");
        assert_eq!(rt.state.overlays.toasts.len(), 1);
    }
}
