//! Capture console: armed / recording / review. U12 owns this module.
//!
//! The pane is the only place a take is recorded, auditioned and versioned. The composition is:
//!
//! * [`machine`] — the pure `Capture` state machine and its effects.
//! * [`metronome`] — the click generator and its audio thread.
//! * [`view`] — the 440 pt rail: record key, tempo/click, meter, live waveform, trim review,
//!   take list and the input/mix popover.
//! * [`actions`] — user verbs, playback/host hooks and [`poll`]; [`document`] — pure take edits;
//!   [`scenes`] — the five fixtures.
//! * this module — state (`Console`) and effect application.
//!
//! Handlers never decode audio or touch take files: the only CPU-heavy paths (opening a review's
//! peaks) go to a worker through [`rune::AppHandle`], and capture's own stop/finalise is a
//! documented seam (see [`apply_one`]).
//!
//! The console reads the open song through `s.doc.song` and never writes `SheetDoc::revision`,
//! so a take edit cannot rebuild the chord editor (M10 hard-won rule).

mod actions;
mod document;
pub mod machine;
pub mod metronome;
mod scenes;
mod view;

use rune::{LiveText, MicPermission, PointerPress, TextEdit};
use uuid::Uuid;

use crate::app::{AppError, AppState, ErrorKind};
use crate::audio::capture::{CaptureConfig, CaptureError, ChannelMode, InputDevice};
use crate::domain::{SongId, Take, TakeId, format_timestamp};
use crate::store::{Store, StoreError};

use actions::{song_bpm, start_click};

pub use machine::{Capture, Effect, Event, Review, TakePlan};

#[allow(unused_imports)] // Re-exported for the shell; the binary crate has no external users.
pub use view::view;

/// The Input & Mix panel body, for wiring `OverlayKey::InputMix` into the shell's overlay layer.
pub fn input_mix_body(s: &AppState, k: &rune_kit::Kit) -> rune::El {
    view::input_mix_body(s, k)
}

/// A context menu opened by a secondary press on a take row.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct TakeContext {
    pub take: TakeId,
    pub point: PointerPress,
}

/// The take row's context menu, for the shell's root overlay layer.
pub fn take_menu_layer(s: &AppState, k: &rune_kit::Kit) -> Vec<rune::El> {
    view::take_menu_layer(s, k)
}

/// Closes an open take row menu. Returns whether one was open, so the key map consumes the Escape
/// that dismissed it instead of falling through to the transport.
pub fn dismiss_take_menu(s: &mut AppState) -> bool {
    s.console.take_context.take().is_some()
}

/// Which edge of the trim canvas the pointer grabbed.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum TrimHandle {
    #[default]
    Start,
    End,
}

/// The console's owned state. Everything a take needs lives here, so `AppState` stays fixed.
pub struct Console {
    /// The capture machine.
    pub capture: Capture,
    /// Monotonic attempt counter; every result carries the attempt that produced it.
    pub attempt: u64,
    /// The take row selected by review (the console's own selection; `AppState::Selection` is
    /// the sheet/sidebar's and must not be rewritten by a take edit).
    pub selected_take: Option<TakeId>,
    /// Metronome switch. The click is a user preference, so it survives a take.
    pub click: bool,
    /// Persisted channel mode (`stereo` / `mix`); loudness edits affect the **next** take.
    pub channels: ChannelMode,
    /// Picked input UID; `None` is the system default.
    pub device: Option<String>,
    /// Device list, refreshed when the input popover opens (never enumerated in `view`).
    pub devices: Vec<InputDevice>,
    /// The BPM field's text. Synced from the song on load and on non-field events.
    pub bpm_edit: TextEdit,
    /// Input & mix popover.
    pub input_open: bool,
    /// The take whose ellipsis menu is open.
    pub menu_take: Option<TakeId>,
    /// The take row whose right-click menu is open (never the ellipsis popover: that one is
    /// anchored to its button, this one to the pointer).
    pub take_context: Option<TakeContext>,
    /// The trim edge the current canvas drag follows.
    pub trim_handle: TrimHandle,
    /// Fences a worker-decoded review's peaks against a newer row click.
    pub review_attempt: u64,
    /// The recording timecode. Published from [`poll`] so it ticks without rebuilding the pane.
    pub elapsed_text: LiveText,
    /// A metronome start failure, shown inline rather than as a blocking alert.
    pub metronome_error: Option<String>,
    /// Store override for tests and scenes; production resolves [`Store::open`].
    pub store: Option<Store>,
    /// Set by any document edit; U10/U15 flush it through the save machine.
    pub pending_save: bool,
    metronome: metronome::Metronome,
}

impl Default for Console {
    fn default() -> Self {
        Self {
            capture: Capture::Armed,
            attempt: 0,
            selected_take: None,
            click: false,
            channels: ChannelMode::default(),
            device: None,
            devices: Vec::new(),
            bpm_edit: TextEdit::new("88"),
            input_open: false,
            menu_take: None,
            take_context: None,
            trim_handle: TrimHandle::Start,
            review_attempt: 0,
            elapsed_text: LiveText::new("0:00"),
            metronome_error: None,
            store: None,
            pending_save: false,
            metronome: metronome::Metronome::default(),
        }
    }
}

impl Console {
    /// The store a take path resolves under.
    ///
    /// `Store::open` is unavailable under `cfg(test)`, so a test must inject its own temp store and
    /// can never read the developer's real song library.
    pub fn store(&self) -> Option<Store> {
        self.store.clone().or_else(|| Store::open().ok())
    }

    /// The take currently open in review, if any.
    pub fn reviewing(&self) -> Option<&Review> {
        self.capture.review()
    }
}

// --- events and effects -----------------------------------------------------

/// Feed one event to the machine and apply what it asks for. Returns whether anything changed.
pub fn handle(s: &mut AppState, event: Event) -> bool {
    // Any event is a good moment to pick up a song's tempo; the field is left alone while the
    // user is typing in it.
    sync_bpm(s);
    let effects = machine::step(&mut s.console.capture, event);
    if effects.is_empty() {
        return false;
    }
    apply(s, effects);
    true
}

/// Apply effects in order. Public so a future `poll` can drain them.
pub fn apply(s: &mut AppState, effects: Vec<Effect>) {
    for effect in effects {
        apply_one(s, effect);
    }
}

fn apply_one(s: &mut AppState, effect: Effect) {
    match effect {
        Effect::PausePlayback => {
            // Recording owns the output: never audition underneath a live take.
            s.audio.playback.pause();
            s.console.elapsed_text.set("0:00");
            if s.console.click && !s.console.metronome.is_running() {
                start_click(s);
            }
        }

        Effect::CheckPermission { attempt } => check_permission(s, attempt),

        Effect::StartCapture { attempt } => start_capture(s, attempt),

        Effect::StopCapture { attempt } => {
            // TODO(U15): run this on a worker once the capture handle is shareable. `Capture` is
            // owned by `AudioState`, and `stop` finalises + measures the file; today the backend
            // is the only owner that can do it, so this is the one deliberate synchronous I/O
            // seam in the console.
            match s.audio.capture.stop() {
                Ok(captured) => {
                    let take_id = Uuid::new_v4();
                    let _ = handle(
                        s,
                        Event::Stopped {
                            attempt,
                            take_id,
                            captured,
                        },
                    );
                }
                Err(CaptureError::Interrupted(message)) => {
                    let (error, _) = machine::app_error(&CaptureError::Interrupted(message));
                    let _ = handle(
                        s,
                        Event::Failed {
                            attempt,
                            error,
                            interrupted: true,
                        },
                    );
                }
                Err(error) => {
                    let (error, interrupted) = machine::app_error(&error);
                    let _ = handle(
                        s,
                        Event::Failed {
                            attempt,
                            error,
                            interrupted,
                        },
                    );
                }
            }
        }

        Effect::CancelCapture => {
            s.audio.capture.cancel();
            if s.console.click && !s.console.metronome.is_running() {
                start_click(s);
            }
        }

        Effect::InsertTake {
            take_id,
            plan,
            captured,
        } => {
            // The review is a quiet surface; the click stops when the take does.
            s.console.metronome.stop();
            let take = Take {
                id: take_id,
                section: Some(plan.section),
                section_snapshot: plan.section_title,
                number: plan.number,
                created_at: plan.created_at,
                file: plan.file,
                duration: captured.duration,
                trim_start: 0.0,
                trim_end: 0.0,
            };
            if let Some(song) = s.doc.song.as_mut().filter(|song| song.id == plan.song) {
                song.takes.push(take);
                s.console.selected_take = Some(take_id);
                s.console.pending_save = true;
            } else {
                // The machine has prepared a review, but its song isn't open.
                s.console.capture = Capture::Armed;
                s.console.selected_take = None;
                persist_detached_take(s, plan.song, take);
            }
        }

        Effect::SaveVersion {
            from,
            new_id,
            start,
            end,
        } => {
            let saved = match s.doc.song.as_mut() {
                Some(song) => {
                    let now = format_timestamp(time::OffsetDateTime::now_utc());
                    save_version(song, from, new_id, start, end, now).is_some()
                }
                None => false,
            };
            if saved {
                s.console.pending_save = true;
                s.console.selected_take = Some(new_id);
            }
        }

        Effect::RemoveTake { take_id } => {
            let mut file = None;
            if let Some(song) = s.doc.song.as_mut() {
                file = trash_take(song, take_id);
                s.console.pending_save = true;
            }
            if let Some(file) = file
                && let Some(store) = s.console.store()
                && let Some(song) = s.doc.song.as_ref()
            {
                // Refcounted: `None` means another version still owns the audio.
                let _ = store.delete_take_file_if_unreferenced(song, &file);
            }
            if s.console.selected_take == Some(take_id) {
                s.console.selected_take = None;
            }
        }

        Effect::SelectTake(take_id) => s.console.selected_take = take_id,

        Effect::DocumentChanged => s.console.pending_save = true,
    }
}

/// Recover a finished take for a song that is no longer open, without touching the open document.
fn persist_detached_take(s: &mut AppState, id: SongId, take: Take) {
    let Some(store) = crate::ui::sheet::store(s) else {
        report_detached_take_error(s, StoreError::NoDataDir);
        return;
    };
    let lock = s.doc.write_lock.clone();
    let persist = move || {
        let _guard = lock.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
        let mut song = store.load(id)?;
        if song.takes.iter().any(|existing| existing.id == take.id) {
            return Ok(());
        }
        song.takes.push(take);
        store.save(&song)
    };
    if let Some(handle) = s.handle.clone() {
        let queued = s.doc.enqueue(move || {
            if let Err(error) = persist() {
                handle.update(move |s, _| report_detached_take_error(s, error));
            }
        });
        if !queued {
            report_detached_take_error(s, "Could not start the document worker.");
        }
    } else if let Err(error) = persist() {
        report_detached_take_error(s, error);
    }
}

fn report_detached_take_error(s: &mut AppState, error: impl std::fmt::Display) {
    s.error = Some(AppError {
        kind: ErrorKind::Store,
        detail: error.to_string(),
    });
}

fn check_permission(s: &mut AppState, attempt: u64) {
    let permission = s.audio.capture.permission();
    match permission {
        MicPermission::Granted | MicPermission::Denied | MicPermission::Restricted => {
            let _ = handle(
                s,
                Event::Permission {
                    attempt,
                    permission,
                },
            );
        }
        MicPermission::Undetermined => {
            if let Some(app) = s.handle.clone() {
                s.audio.capture.request_permission(move |permission| {
                    app.update(move |s, _| {
                        let _ = handle(
                            s,
                            Event::Permission {
                                attempt,
                                permission,
                            },
                        );
                    });
                });
            } else {
                // Headless unit tests and scenes have no prompt to answer; starting anyway would
                // record silence (the macOS trap U04 documents), so fail honestly.
                let _ = handle(
                    s,
                    Event::Failed {
                        attempt,
                        error: AppError {
                            kind: ErrorKind::MicDenied,
                            detail: "Microphone permission was not granted.".to_string(),
                        },
                        interrupted: false,
                    },
                );
            }
        }
    }
}

fn start_capture(s: &mut AppState, attempt: u64) {
    let Some(plan) = active_plan(&s.console.capture, attempt) else {
        return;
    };
    let mut config = CaptureConfig::new(plan.song, plan.file.clone());
    config.device = s.console.device.clone();
    config.channels = s.console.channels;
    config.bpm_hint = Some(song_bpm(s));
    match s.audio.capture.start(&config) {
        Ok(()) => {
            let _ = handle(s, Event::Started { attempt });
        }
        Err(error) => {
            let (error, interrupted) = machine::app_error(&error);
            let _ = handle(
                s,
                Event::Failed {
                    attempt,
                    error,
                    interrupted,
                },
            );
        }
    }
}

fn active_plan(capture: &Capture, attempt: u64) -> Option<TakePlan> {
    match capture {
        Capture::Starting {
            attempt: current,
            plan,
            ..
        }
        | Capture::Recording {
            attempt: current,
            plan,
            ..
        }
        | Capture::Finishing {
            attempt: current,
            plan,
        } if *current == attempt => Some(plan.clone()),
        _ => None,
    }
}

// --- module wiring ----------------------------------------------------------

pub use actions::*;
pub use document::*;
pub use scenes::*;

// --- tests ------------------------------------------------------------------

#[cfg(test)]
mod tests;
