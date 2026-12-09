//! Console actions: the user-facing verbs the view and row menus call.
//!
//! Everything here runs in a handler. The parts that touch the document keep the rule the whole
//! console follows: no `SheetDoc::revision` bump, so the lyric editor never rebuilds because a
//! take was recorded, trimmed or deleted.

use rune::{Tx, WakeKey};
use uuid::Uuid;

use crate::app::{AppError, AppState, ErrorKind, Selection};
use crate::audio::capture::{CaptureError, CaptureState, ChannelMode};
use crate::audio::playback::{PROGRESS_CADENCE, Playback, PlaybackError, PlaybackState};
use crate::audio::waveform::PeaksFile;
use crate::domain::{TakeId, format_timestamp, next_take_number};
use crate::store::Prefs;

use super::document::take_file;
use super::machine::{Capture, Effect, Event, TakePlan};
use super::{apply, handle, metronome};

/// The wake that keeps `poll` running while a take plays. Keyed so stopping playback can
/// cancel the last deadline instead of letting one stale tick fire.
pub(super) const PLAYBACK_WAKE: WakeKey = WakeKey::new(0x4445_4D4F_504C_4159);
const CAPTURE_WAKE: WakeKey = WakeKey::new(0x4445_4D4F_5245_4321);

/// Per-frame work the console owns: poll capture (which advances the live trace and returns the
/// elapsed clock), catch a backend interruption, and poll the one player.
///
/// The shell's `poll` calls this every frame. It returns `true` only for a visible transition
/// (backend failure, playback ended); the timecode and waveform update through `Live` handles and
/// deliberately do not rebuild the view.
pub fn poll(s: &mut AppState, _now: f64) -> bool {
    #[allow(unused_mut)]
    let mut changed = false;
    #[cfg(test)]
    {
        changed |= super::jobs::poll(s);
    }
    let recording = matches!(s.console.capture, Capture::Recording { .. });

    // The player is independent of capture; poll it unless a live take owns the console clock.
    if !recording && s.audio.playback.is_active() {
        changed |= s.audio.playback.poll();
        s.console
            .elapsed_text
            .set(super::view::clock(s.audio.playback.elapsed()));
    }

    let Some(attempt) = (match &s.console.capture {
        Capture::Recording { attempt, .. } => Some(*attempt),
        _ => None,
    }) else {
        return changed;
    };

    match s.audio.capture.state() {
        CaptureState::Interrupted(message) => {
            let (error, _) = super::machine::app_error(&CaptureError::Interrupted(message));
            return changed
                | handle(
                    s,
                    Event::Failed {
                        attempt,
                        error,
                        interrupted: true,
                    },
                );
        }
        CaptureState::Failed(failure) => {
            let (error, interrupted) = super::machine::app_error(&failure);
            return changed
                | handle(
                    s,
                    if matches!(failure, CaptureError::Write { .. }) {
                        Event::WriterFailed { attempt, error }
                    } else {
                        Event::Failed {
                            attempt,
                            error,
                            interrupted,
                        }
                    },
                );
        }
        _ => {}
    }

    let elapsed = s.audio.capture.poll();
    s.console.elapsed_text.set(super::view::clock(elapsed));
    changed
}

/// [`poll`] plus [`flush_pending`], shaped for `AppSpec::poll` (`main.rs` combines this with
/// U10's `ui::save::app_poll` in one frame callback).
pub fn app_poll(s: &mut AppState, now: f64, tx: &mut Tx) -> bool {
    let changed = poll(s, now);
    if s.console.capture.is_recording() {
        // Writer faults may arrive when no input or animation is requesting frames.
        tx.wake_after_key(CAPTURE_WAKE, std::time::Duration::from_millis(50));
    } else {
        tx.cancel_wake(CAPTURE_WAKE);
    }
    // Keep one 250 ms tick armed only while a take is actually advancing. Polling observes
    // `Ended`/`DeviceLost` and advances the live playhead; paused or idle playback needs no
    // tick, so the last deadline is cancelled and the loop can rest.
    if s.audio.playback.state() == PlaybackState::Playing {
        tx.wake_after_key(PLAYBACK_WAKE, PROGRESS_CADENCE);
    } else {
        tx.cancel_wake(PLAYBACK_WAKE);
    }
    flush_pending(s, tx);
    changed
}

/// Hand a take edit to U10's autosave machine. The shell's `poll` calls this each frame; the
/// debounce, worker and stale-write fence stay entirely in [`crate::ui::save`].
pub fn flush_pending(s: &mut AppState, tx: &mut Tx) {
    if !s.console.pending_save {
        return;
    }
    s.console.pending_save = false;
    crate::ui::save::mark_dirty(s, tx);
}

// --- user actions -----------------------------------------------------------

/// The record key in `Armed`, `Review` and `Failed`: build a plan from the song and start.
pub fn start_recording(s: &mut AppState) {
    match &s.console.capture {
        Capture::Recording { .. } => {
            stop_recording(s);
            return;
        }
        Capture::Starting { .. } | Capture::Finishing { .. } => return,
        _ => {}
    }
    // While a switch is pending, the sheet still holds the outgoing song.
    if s.doc.pending_song.is_some()
        || s.library.archive_write.is_some()
        || !s.audio.capture.available()
    {
        return;
    }
    let now = format_timestamp(time::OffsetDateTime::now_utc());
    let Some(song) = s.doc.song.as_ref() else {
        return;
    };
    let section = match s.selection {
        Selection::Section { song: id, section } if id == song.id => section,
        _ => song
            .sections
            .first()
            .map(|section| section.id)
            .unwrap_or_default(),
    };
    let number = next_take_number(song);
    let plan = TakePlan {
        song: song.id,
        section,
        section_title: song
            .section(section)
            .map(|section| section.title.clone())
            .filter(|title| !title.trim().is_empty())
            .unwrap_or_else(|| crate::copy::UNTITLED_SECTION.to_string()),
        number,
        file: take_file(number, &now),
        created_at: now,
    };
    sync_bpm(s);
    s.console.attempt = s.console.attempt.wrapping_add(1);
    let attempt = s.console.attempt;
    let _ = handle(s, Event::RecordPressed { attempt, plan });
}

/// The record key in `Recording`: stop and finalise.
pub fn stop_recording(s: &mut AppState) {
    let _ = handle(s, Event::StopPressed);
}

/// Tell assistive technology what the record key just did, if anything. Called by the key's own
/// press handler and by ⌘R, so both routes announce once.
pub fn announce_capture(s: &AppState, tx: &mut Tx) {
    if s.doc.pending_song.is_some() || (s.handle.is_some() && !rune::is_headless()) {
        return;
    }
    if s.console.capture.is_recording() {
        tx.announce(
            crate::copy::ANNOUNCE_RECORDING_STARTED,
            rune::LiveRegion::Polite,
        );
    } else if matches!(s.console.capture, Capture::Review(_)) {
        tx.announce(
            crate::copy::ANNOUNCE_RECORDING_STOPPED,
            rune::LiveRegion::Polite,
        );
    }
}

/// The small cancel on a starting/finishing take.
pub fn cancel_recording(s: &mut AppState) {
    let _ = handle(s, Event::CancelPressed);
}

/// Open a take row in review. Peaks are decoded on a worker when the app has a handle.
pub fn open_review(s: &mut AppState, take_id: TakeId) {
    if s.console.capture.is_busy() {
        // A row click cannot interrupt a take; the recording owns the console.
        return;
    }
    let Some(song) = s.doc.song.as_ref() else {
        return;
    };
    let Some(take) = song.takes.iter().find(|take| take.id == take_id).cloned() else {
        return;
    };
    let Some(store) = s.console.store() else {
        return;
    };
    let path = store.take_path(song.id, &take.file);
    let missing = Playback::missing(&path);
    let start = take.trim_start;
    let end = take.playback_end();
    let duration = take.duration.max(crate::domain::MIN_TRIM_DURATION);

    s.console.review_attempt = s.console.review_attempt.wrapping_add(1);
    let attempt = s.console.review_attempt;
    if let Some(app) = s.handle.clone() {
        std::thread::spawn(move || {
            let peaks = if missing {
                Vec::new()
            } else {
                PeaksFile::for_take(&path)
                    .map(|peaks| peaks.bars(160))
                    .unwrap_or_default()
            };
            app.update_if(move |s, _| {
                if s.console.review_attempt != attempt {
                    return false;
                }
                handle(
                    s,
                    Event::OpenReview {
                        take_id,
                        start,
                        end,
                        duration,
                        peaks,
                    },
                )
            });
        });
    } else {
        let peaks = if missing {
            Vec::new()
        } else {
            PeaksFile::for_take(&path)
                .map(|peaks| peaks.bars(160))
                .unwrap_or_default()
        };
        let _ = handle(
            s,
            Event::OpenReview {
                take_id,
                start,
                end,
                duration,
                peaks,
            },
        );
    }
}

/// Audition one take (menu Play and the strip). Stops on the first failure and reports it with a
/// user-facing kind; a started take also becomes the console's selection so the strip's transport
/// keeps playing it.
pub fn play_take(s: &mut AppState, take_id: TakeId) {
    if s.doc.pending_song.is_some() || s.console.capture.attempt().is_some() {
        return;
    }
    let Some(song) = s.doc.song.as_ref() else {
        return;
    };
    let Some(take) = song.takes.iter().find(|take| take.id == take_id) else {
        return;
    };
    let song_id = song.id;
    let file = take.file.clone();
    let trim = (take.trim_start, take.playback_end());
    let load_attempt = s.doc.load_attempt;
    let Some(store) = s.console.store() else {
        return;
    };
    let path = store.take_path(song_id, &file);

    let Some(app) = s.handle.clone() else {
        #[cfg(test)]
        {
            let result = s.audio.playback.audition(&path, trim);
            report_audition(s, take_id, result);
        }
        return;
    };
    let (request, silent, old_player) = s.audio.playback.begin_audition(trim);
    let spawned = rune::task::spawn("audition", move || {
        drop(old_player);
        let prepared = Playback::prepare(&path, trim, silent);
        app.update_if(move |s, _| {
            if !s.audio.playback.is_loading(request)
                || s.doc.load_attempt != load_attempt
                || !s.doc.song.as_ref().is_some_and(|song| {
                    song.id == song_id
                        && song.takes.iter().any(|take| {
                            take.id == take_id
                                && take.file == file
                                && (take.trim_start, take.playback_end()) == trim
                        })
                })
            {
                // A paused, unclaimed output can still need native teardown.
                if let Ok(player) = prepared {
                    let _ = rune::task::spawn("discard-audition", move || drop(player));
                }
                return false;
            }
            s.audio.playback.set_waker(std::sync::Arc::new({
                let app = s.handle.clone();
                move || {
                    if let Some(app) = &app {
                        app.wake();
                    }
                }
            }));
            let result = s.audio.playback.finish_audition(request, prepared);
            report_audition(s, take_id, result);
            true
        });
    });
    if let Err(error) = spawned {
        let result = s
            .audio
            .playback
            .finish_audition(request, Err(PlaybackError::Open(error.to_string())));
        report_audition(s, take_id, result);
    }
}

fn report_audition(s: &mut AppState, take_id: TakeId, result: Result<(), PlaybackError>) {
    match result {
        Ok(()) => {
            s.console.selected_take = Some(take_id);
            if matches!(&s.error, Some(error) if error.kind == ErrorKind::NothingToPlay) {
                s.error = None;
            }
        }
        Err(error) => {
            s.error = Some(AppError {
                kind: playback_error_kind(&error),
                detail: error.to_string(),
            });
        }
    }
}

/// Seek to a fraction of the loaded take's trim window. The strip's pointer scrub calls this;
/// the player keeps its pause/play state and the live playhead moves immediately.
pub fn seek_fraction(s: &mut AppState, fraction: f32) {
    s.audio.playback.seek_fraction(fraction);
    s.console
        .elapsed_text
        .set(super::view::clock(s.audio.playback.elapsed()));
}

/// Seek to an absolute time inside the trim window, clamped. The slider's ←/→ steps and
/// assistive technology's `SetValue` use this.
pub fn seek_seconds(s: &mut AppState, seconds: f64) {
    s.audio.playback.seek_seconds(seconds);
    s.console
        .elapsed_text
        .set(super::view::clock(s.audio.playback.elapsed()));
}

/// Why an audition failed, for the inline error banner.
pub(super) fn playback_error_kind(error: &PlaybackError) -> ErrorKind {
    match error {
        PlaybackError::Missing(_) => ErrorKind::MissingFile,
        PlaybackError::Decode(_) => ErrorKind::DecodeFailed,
        PlaybackError::Open(_) => ErrorKind::AudioOpen,
        PlaybackError::Bounds(_) => ErrorKind::PlaybackBounds,
    }
}

/// Make a take the song's main take.
pub fn set_main_take(s: &mut AppState, take_id: TakeId) {
    if let Some(song) = s.doc.song.as_mut()
        && song.main_take != Some(take_id)
        && song.takes.iter().any(|take| take.id == take_id)
    {
        song.main_take = Some(take_id);
        s.console.pending_save = true;
    }
}

/// Show the take's audio in Finder.
pub fn reveal_take(s: &mut AppState, take_id: TakeId, tx: &mut Tx) {
    let Some((path, _)) = take_path_and_trim(s, take_id) else {
        return;
    };
    if Playback::missing(&path) {
        s.error = Some(AppError {
            kind: ErrorKind::MissingFile,
            detail: path.display().to_string(),
        });
        return;
    }
    let _ = tx.reveal_path(path.display().to_string());
}

/// Delete a take row; the file goes only when it was the last reference.
///
/// Deleting the reviewed row leaves review and arms the recorder (Trash & retry); deleting any
/// other row only removes that row.
pub fn delete_take(s: &mut AppState, take_id: TakeId) {
    if s.console.reviewing().map(|review| review.take_id) == Some(take_id) {
        let _ = handle(s, Event::TrashRetry);
    } else {
        apply(s, vec![Effect::RemoveTake { take_id }]);
    }
}

fn take_path_and_trim(s: &AppState, take_id: TakeId) -> Option<(std::path::PathBuf, (f64, f64))> {
    let song = s.doc.song.as_ref()?;
    let take = song.takes.iter().find(|take| take.id == take_id)?;
    let store = s.console.store()?;
    Some((
        store.take_path(song.id, &take.file),
        (take.trim_start, take.playback_end()),
    ))
}

/// Save the review draft as a new take version. Disabled by the view when unchanged.
pub fn save_review_version(s: &mut AppState, tx: &mut Tx) {
    let new_id = Uuid::new_v4();
    let _ = handle(s, Event::SaveVersion { new_id });
    if s.console.selected_take == Some(new_id) {
        tx.announce(crate::copy::ANNOUNCE_TAKE_SAVED, rune::LiveRegion::Polite);
    }
}

pub fn revert_review(s: &mut AppState) {
    let _ = handle(s, Event::Revert);
}

pub fn change_trim(s: &mut AppState, start: f64, end: f64) {
    let _ = handle(s, Event::TrimChanged { start, end });
}

pub fn dismiss_failure(s: &mut AppState) {
    let _ = handle(s, Event::DismissFailed);
}

// --- tempo and click --------------------------------------------------------

/// Start/stop the metronome from the Click switch.
pub fn set_click(s: &mut AppState, on: bool) {
    s.console.click = on;
    if on {
        sync_bpm(s);
        start_click(s);
    } else {
        s.console.metronome.stop();
        s.console.metronome_error = None;
    }
}

pub(super) fn start_click(s: &mut AppState) {
    let bpm = song_bpm(s).clamp(40, 240);
    let beats = metronome::beats_per_bar(
        s.doc
            .song
            .as_ref()
            .and_then(|song| song.time_signature.as_deref()),
    );
    match s.console.metronome.start(bpm, beats) {
        Ok(()) => s.console.metronome_error = None,
        Err(error) => s.console.metronome_error = Some(error),
    }
}

/// Commit the BPM field: clamp to 40…240, write the song, restart a running click.
pub fn commit_bpm(s: &mut AppState) {
    let raw = s.console.bpm_edit.text.trim().to_string();
    let parsed = raw.parse::<u16>().ok().map(|bpm| bpm.clamp(40, 240));
    let bpm = parsed.unwrap_or_else(|| song_bpm(s));
    set_bpm(s, bpm);
}

/// Set the tempo directly (stepper, commit, tests).
pub fn set_bpm(s: &mut AppState, bpm: u16) {
    let bpm = bpm.clamp(40, 240);
    if let Some(song) = s.doc.song.as_mut()
        && song.bpm != Some(bpm)
    {
        song.bpm = Some(bpm);
        s.console.pending_save = true;
    }
    s.console.bpm_edit.text = bpm.to_string();
    if s.console.metronome.is_running() {
        start_click(s);
    }
}

/// The stepper's plus/minus: one BPM, clamped.
pub fn nudge_bpm(s: &mut AppState, delta: i16) {
    let current = i32::from(
        s.console
            .bpm_edit
            .text
            .trim()
            .parse::<u16>()
            .map(|bpm| bpm.clamp(40, 240))
            .unwrap_or_else(|_| song_bpm(s)),
    );
    set_bpm(s, (current + i32::from(delta)).clamp(40, 240) as u16);
}

/// Copy the song's tempo into the field unless the user is editing it.
pub fn sync_bpm(s: &mut AppState) {
    if s.console.bpm_edit.focused {
        return;
    }
    let Some(bpm) = s.doc.song.as_ref().and_then(|song| song.bpm) else {
        return;
    };
    let bpm = bpm.clamp(40, 240);
    if s.console.bpm_edit.text.trim().parse::<u16>() != Ok(bpm) {
        s.console.bpm_edit.text = bpm.to_string();
    }
}

/// Called once after a song loads: copy its tempo into the field and restore the channel mode.
/// Not a per-frame call (it reads `Prefs`).
pub fn sync(s: &mut AppState) {
    sync_bpm(s);
    if s.console.channels == ChannelMode::default()
        && let Some(mode) = Prefs::open()
            .channel_mode()
            .and_then(|value| ChannelMode::from_pref(&value))
    {
        s.console.channels = mode;
    }
    // Left/Right are U05-only. A preference written by a newer build must not make the current
    // backend fail every take; fall back to Stereo and correct the stored value.
    if matches!(s.console.channels, ChannelMode::Left | ChannelMode::Right) {
        s.console.channels = ChannelMode::Stereo;
        let _ = Prefs::open().set_channel_mode(ChannelMode::Stereo.as_pref());
    }
}

pub(super) fn song_bpm(s: &AppState) -> u16 {
    s.doc
        .song
        .as_ref()
        .and_then(|song| song.bpm)
        .unwrap_or(88)
        .clamp(40, 240)
}

// --- input & mix ------------------------------------------------------------

/// Open/close the input popover and refresh the device list (enumeration is a handler job).
pub fn toggle_input_popover(s: &mut AppState) {
    s.console.input_open = !s.console.input_open;
    if s.console.input_open {
        s.console.devices = s.audio.capture.devices();
    }
}

pub fn set_device(s: &mut AppState, device: Option<String>) {
    s.console.device = device;
}

pub fn set_channel_mode(s: &mut AppState, mode: ChannelMode) {
    s.console.channels = mode;
    let _ = Prefs::open().set_channel_mode(mode.as_pref());
}
