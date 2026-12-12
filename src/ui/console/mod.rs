//! Capture console, take review and playback.
//!
//! The pane is the only place a take is recorded, auditioned and versioned. The composition is:
//!
//! * [`machine`] — the pure `Capture` state machine and its effects.
//! * [`metronome`] — the click generator and its audio thread.
//! * [`view`] — the Takes inspector: record key, metronome, meter, live waveform, trim review,
//!   take list and the input/mix and metronome popovers.
//! * [`actions`] — user verbs, playback/host hooks and [`poll`]; [`document`] — pure take edits;
//!   [`scenes`] — the scene fixtures.
//! * this module — state (`Console`) and effect application.
//!
//! Capture lifecycle jobs, review peaks and audition decoding run on workers.
//!
//! The console reads the open song through `s.doc.song` and never writes `SheetDoc::revision`,
//! so a take edit cannot rebuild the chord editor (M10 hard-won rule).

mod actions;
mod document;
mod jobs;
pub mod machine;
pub mod metronome;
mod scenes;
mod view;

use std::path::PathBuf;

use rune::{LiveText, MicPermission, PointerPress, TextEdit};

use crate::app::{AppError, AppState, ErrorKind};
use crate::audio::capture::{CaptureConfig, ChannelMode, InputDevice};
use crate::domain::{SectionId, SongId, Take, TakeId, format_timestamp};
use crate::store::{Prefs, Store, StoreError};

use actions::start_click;

pub use machine::{Capture, Effect, Event, Review, TakePlan};

pub use view::view;

/// A context menu opened by a secondary press on a take row.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct TakeContext {
    pub take: TakeId,
    pub point: PointerPress,
}

/// The take-info editor's staged state: nothing here reaches the document until Save.
pub struct TakeInfo {
    pub take: TakeId,
    /// The custom-name field; blank means the derived name.
    pub name: TextEdit,
    /// The tags field, initialised as `#tag` joined by spaces (e.g. `#vocals #solo`).
    pub tags: TextEdit,
    /// The staged section choice; `None` is "Entire song".
    pub section: Option<SectionId>,
    /// Whether the section picker's menu is open.
    pub section_open: bool,
}

/// The take row's context menu, for the shell's root overlay layer.
pub fn take_menu_layer(s: &AppState, k: &rune_kit::Kit) -> Vec<rune::El> {
    view::take_menu_layer(s, k)
}

/// The console's popovers (Input & Mix, Metronome), for the shell's root overlay layer so they
/// paint above the sheet rather than under it.
pub fn popover_layer(s: &AppState, k: &rune_kit::Kit) -> Vec<rune::El> {
    view::popover_layer(s, k)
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
    /// The take loaded in the player, independent of the row selected for review.
    pub(super) auditioned_take: Option<TakeId>,
    /// The pinned take's waveform preview, decoded off the UI thread.
    pinned_waveform: Option<PinnedWaveform>,
    /// Per-take mini waveforms for the non-pinned rows, decoded off the UI thread.
    take_waveforms: std::collections::HashMap<TakeId, MiniWaveform>,
    /// The user's explicit pre-record destination: a section, or `None` for the entire song.
    /// This is only ever what the record-destination picker stored — never the sidebar
    /// selection, and never a fallback to the first section.
    pub record_target: Option<crate::domain::SectionId>,
    record_target_open: bool,
    /// Metronome switch. The click is a user preference, so it survives a take.
    pub click: bool,
    pub record_countdown: bool,
    /// Persisted channel mode (`stereo` / `mix` / `left` / `right`); loudness edits affect
    /// the **next** take. A stored mode the installed backend cannot honour is kept as-is
    /// and explained by `channel_mode_note`, never silently rewritten (#50).
    pub channels: ChannelMode,
    /// Why a newly picked channel mode was refused, shown inline by both pickers. Cleared
    /// by the next accepted pick.
    pub channel_mode_error: Option<String>,
    /// Picked input UID; `None` is the system default.
    pub device: Option<String>,
    /// Device list, refreshed when the input popover opens (never enumerated in `view`).
    pub devices: Vec<InputDevice>,
    /// The BPM field's text. Synced from the song on load and on non-field events.
    pub bpm_edit: TextEdit,
    /// Input & mix popover.
    pub input_open: bool,
    /// Metronome (tempo and click) popover. Opening one popover closes the other.
    pub metronome_open: bool,
    /// The take whose ellipsis menu is open.
    pub menu_take: Option<TakeId>,
    /// The take a confirm dialog will delete when accepted.
    pub pending_delete_take: Option<TakeId>,
    /// A row removal is being saved (its audio is not trashed until that save lands).
    pub delete_in_flight: bool,
    /// The take row whose right-click menu is open (never the ellipsis popover: that one is
    /// anchored to its button, this one to the pointer).
    pub take_context: Option<TakeContext>,
    /// The take-info editor, open for one take; its edits are staged until Save.
    pub take_info: Option<TakeInfo>,
    /// The take whose title is being edited in place (list row or fresh review).
    pub renaming: Option<TakeId>,
    /// The live inline-rename field; `renaming` says which title it replaces.
    pub take_rename: TextEdit,
    /// Binding fallback for the tags field if it ever edits while the editor is closed
    /// (it only mounts while open, so this is unreachable in practice, like the chord
    /// editor's scratch field).
    take_info_scratch: TextEdit,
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
    /// Prefs-file override for tests and scenes; production resolves [`Prefs::open`].
    /// `Prefs::open` is an anonymous memory store under `cfg(test)`, so a test that must
    /// prove a choice survives (the click and channel preferences, #46/#50) points this
    /// at its temp file and reads it back with [`Prefs::at`].
    pub prefs_path: Option<PathBuf>,
    /// A take edit is waiting to enter the save queue.
    pub pending_save: bool,
    metronome: metronome::Metronome,
    capture_jobs: jobs::Jobs,
}

impl Default for Console {
    fn default() -> Self {
        Self {
            capture: Capture::Armed,
            attempt: 0,
            selected_take: None,
            auditioned_take: None,
            pinned_waveform: None,
            take_waveforms: std::collections::HashMap::new(),
            record_target: None,
            record_target_open: false,
            click: false,
            record_countdown: false,
            channels: ChannelMode::default(),
            channel_mode_error: None,
            device: None,
            devices: Vec::new(),
            bpm_edit: TextEdit::new("88"),
            input_open: false,
            metronome_open: false,
            menu_take: None,
            pending_delete_take: None,
            delete_in_flight: false,
            take_context: None,
            take_info: None,
            renaming: None,
            take_rename: TextEdit::default(),
            take_info_scratch: TextEdit::default(),
            trim_handle: TrimHandle::Start,
            review_attempt: 0,
            elapsed_text: LiveText::new("0:00"),
            metronome_error: None,
            store: None,
            prefs_path: None,
            pending_save: false,
            metronome: metronome::Metronome::default(),
            capture_jobs: jobs::Jobs::default(),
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

    /// The preferences the console's click and channel choices persist through: the
    /// injected file in tests and scenes, the app's real prefs in production. Both the
    /// console pickers and Settings go through this one store (#46/#50).
    pub fn prefs(&self) -> Prefs {
        match &self.prefs_path {
            Some(path) => Prefs::at(path.clone()),
            None => Prefs::open(),
        }
    }

    /// Whether the metronome stream is actually sounding. The switch (`click`) is the
    /// preference; this is the running reality the preference must match.
    #[cfg(test)]
    pub fn metronome_running(&self) -> bool {
        self.metronome.is_running()
    }

    /// The take currently open in review, if any.
    pub fn reviewing(&self) -> Option<&Review> {
        self.capture.review()
    }

    /// The cached mini-waveform bars for one take row, when they have landed.
    pub(super) fn mini_waveform_bars(&self, take: TakeId) -> Option<Vec<f32>> {
        self.take_waveforms
            .get(&take)
            .filter(|waveform| waveform.take == take)
            .and_then(|waveform| waveform.bars.get())
            .filter(|bars| !bars.is_empty())
            .cloned()
    }

    /// Seed a mini waveform without a decode worker, so row tests are deterministic.
    #[cfg(test)]
    pub(super) fn seed_mini_waveform(&mut self, take: TakeId, bars: Vec<f32>) {
        self.take_waveforms.insert(
            take,
            MiniWaveform {
                take,
                bars: std::sync::Arc::new(std::sync::OnceLock::from(bars)),
            },
        );
    }
}

/// The pinned take's decoded waveform, shared with its background decode.
struct PinnedWaveform {
    take: TakeId,
    bars: std::sync::Arc<std::sync::OnceLock<Vec<f32>>>,
}

/// One non-pinned take's decoded mini waveform, shared with its background decode.
struct MiniWaveform {
    take: TakeId,
    bars: std::sync::Arc<std::sync::OnceLock<Vec<f32>>>,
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
        }

        Effect::CheckPermission { attempt } => check_permission(s, attempt),

        Effect::ShowCountdown => {
            s.overlays.console_pane.set_open(true);
            s.focus_mode = false;
            s.console.input_open = false;
            s.console.metronome_open = false;
        }

        Effect::StartCapture { attempt } => start_capture(s, attempt),

        Effect::StopCapture { attempt } => {
            s.console.metronome.stop();
            jobs::submit(s, jobs::Job::Stop(attempt));
        }

        Effect::RecoverCapture { attempt } => {
            s.console.metronome.stop();
            jobs::submit(s, jobs::Job::Recover(attempt));
        }

        Effect::CancelCapture => {
            jobs::submit(s, jobs::Job::Cancel(None));
            if s.console.click && !s.console.metronome.is_running() {
                let _ = start_click(s);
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
                section: plan.section,
                section_snapshot: plan.section_title,
                name: None,
                number: plan.number,
                created_at: plan.created_at,
                file: plan.file,
                duration: captured.duration,
                trim_start: 0.0,
                trim_end: 0.0,
                tags: Vec::new(),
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

        Effect::CommitTrim {
            take_id,
            start,
            end,
        } => {
            // Fresh Done: the draft becomes the just-recorded row's own trim. The row has been
            // hidden from the list while its review was open; closing the review reveals it.
            let committed = match s.doc.song.as_mut() {
                Some(song) => document::commit_trim(song, take_id, start, end),
                None => false,
            };
            if committed {
                s.console.pending_save = true;
                s.console.selected_take = Some(take_id);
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
    let persist = move || {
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
        if queued.is_err() {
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
                    countdown: s.console.record_countdown,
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
                                countdown: s.console.record_countdown,
                            },
                        );
                    });
                });
            } else {
                // Headless unit tests and scenes have no prompt to answer; starting anyway would
                // continue recording silence.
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
    if s.console.click && !s.console.metronome.is_running() {
        let _ = start_click(s);
    }
    let mut config = CaptureConfig::new(plan.song, plan.file.clone());
    config.device = s.console.device.clone();
    config.channels = s.console.channels;
    jobs::submit(s, jobs::Job::Start(attempt, config));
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
mod regression_tests;
#[cfg(test)]
mod tests;
