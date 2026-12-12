//! Console actions: the user-facing verbs the view and row menus call.
//!
//! Everything here runs in a handler. The parts that touch the document keep the rule the whole
//! console follows: no `SheetDoc::revision` bump, so the lyric editor never rebuilds because a
//! take was recorded, trimmed or deleted.

use std::sync::{Arc, OnceLock};
use std::time::Duration;

use rune::{TextEdit, Tx, WakeKey};
use uuid::Uuid;

use crate::app::{AppError, AppState, ErrorKind};
use crate::audio::capture::{CaptureError, CaptureState, ChannelMode};
use crate::audio::playback::{PROGRESS_CADENCE, Playback, PlaybackError, PlaybackState};
use crate::audio::waveform::PeaksFile;
use crate::domain::{
    ENTIRE_SONG, SectionId, SectionView, SongId, Take, TakeId, format_timestamp, next_take_number,
    normalize_take_name, normalize_take_tags, take_default_title,
};
use crate::store::{Store, StoreError};

use super::document::{take_file, trash_take};
use super::machine::{COUNTDOWN_SECONDS, Capture, Event, StartStage, TakePlan};
use super::{MiniWaveform, PinnedWaveform, TakeInfo, handle, metronome};

/// The wake that keeps `poll` running while a take plays. Keyed so stopping playback can
/// cancel the last deadline instead of letting one stale tick fire.
pub(super) const PLAYBACK_WAKE: WakeKey = WakeKey::new(0x4445_4D4F_504C_4159);
const CAPTURE_WAKE: WakeKey = WakeKey::new(0x4445_4D4F_5245_4321);
const COUNTDOWN_WAKE: WakeKey = WakeKey::new(0x4445_4D4F_434F_554E);

/// Per-frame work the console owns: poll capture (which advances the live trace and returns the
/// elapsed clock), catch a backend interruption, and poll the one player.
///
/// The shell's `poll` calls this every frame. It returns `true` only for a visible transition
/// (backend failure, playback ended); the timecode and waveform update through `Live` handles and
/// deliberately do not rebuild the view.
pub fn poll(s: &mut AppState, _now: f64) -> bool {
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

/// Poll capture and playback, then queue pending saves.
pub fn app_poll(s: &mut AppState, now: f64, tx: &mut Tx) -> bool {
    let changed = poll_countdown(s, now, tx) | poll(s, now);
    refresh_pinned_waveform(s);
    refresh_take_waveforms(s);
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

fn poll_countdown(s: &mut AppState, now: f64, tx: &mut Tx) -> bool {
    let Capture::Starting {
        attempt,
        stage: StartStage::Countdown { deadline, seconds },
        ..
    } = &mut s.console.capture
    else {
        tx.cancel_wake(COUNTDOWN_WAKE);
        return false;
    };
    let first_tick = deadline.is_none();
    let remaining = *deadline.get_or_insert(now + f64::from(COUNTDOWN_SECONDS)) - now;
    if remaining <= 0.0 {
        let attempt = *attempt;
        tx.cancel_wake(COUNTDOWN_WAKE);
        let changed = handle(s, Event::CountdownElapsed { attempt });
        if changed {
            announce_capture(s, tx);
        }
        return changed;
    }
    let next = remaining.ceil() as u8;
    let changed = next != *seconds;
    *seconds = next;
    if first_tick || changed {
        let announcement = if first_tick {
            format!("Recording starts in {next} seconds")
        } else {
            next.to_string()
        };
        tx.announce(announcement, rune::LiveRegion::Polite);
    }
    tx.wake_after_key(
        COUNTDOWN_WAKE,
        Duration::from_secs_f64(remaining - f64::from(next - 1)),
    );
    changed
}

/// Load only the pinned take, off the UI thread. A later pinned selection or audio restore can
/// replace the request before it finishes.
fn refresh_pinned_waveform(s: &mut AppState) {
    // The pinned card is mounted in every capture state now (above the recording and review
    // sheets), so its preview loads the same way while a take is live or being reviewed.
    if !s.overlays.console_pane.is_open() {
        return;
    }
    let Some((song, take)) = s
        .doc
        .song
        .as_ref()
        .and_then(|song| Some((song, song.main_take()?)))
    else {
        s.console.pinned_waveform = None;
        return;
    };
    if s.console
        .pinned_waveform
        .as_ref()
        .is_some_and(|preview| preview.take == take.id)
    {
        return;
    }
    let (Some(handle), Some(store)) = (s.handle.clone(), s.console.store()) else {
        return;
    };
    let path = store.take_path(song.id, &take.file);
    let (start, end) = (take.trim_start, take.playback_end());
    let bars = Arc::new(OnceLock::new());
    s.console.pinned_waveform = Some(PinnedWaveform {
        take: take.id,
        bars: bars.clone(),
    });
    let pending = bars.clone();
    if rune::task::spawn("pinned-take-waveform", move || {
        // The capture worker already writes sidecars. Read old takes without racing a review's
        // sidecar write if both surfaces need the same uncached file.
        let values = PeaksFile::read_sidecar(&path)
            .or_else(|| PeaksFile::from_file(&path).ok())
            .map(|peaks| peaks.trimmed_bars(start, end, 56))
            .unwrap_or_default();
        handle.update_if(move |s, _| {
            if !s
                .console
                .pinned_waveform
                .as_ref()
                .is_some_and(|preview| Arc::ptr_eq(&preview.bars, &pending))
            {
                return false;
            }
            pending.set(values).is_ok()
        });
    })
    .is_err()
    {
        let _ = bars.set(Vec::new());
    }
}

/// Load a mini waveform for every take still missing one, off the UI thread. Entries for
/// takes that left the song are dropped; a superseded decode is fenced by `Arc::ptr_eq`,
/// exactly like the pinned preview.
fn refresh_take_waveforms(s: &mut AppState) {
    if !s.overlays.console_pane.is_open() {
        return;
    }
    let Some(song) = s.doc.song.as_ref() else {
        return;
    };
    let song_id = song.id;
    let live: Vec<TakeId> = song.takes.iter().map(|take| take.id).collect();
    s.console
        .take_waveforms
        .retain(|take, _| live.contains(take));

    let (Some(handle), Some(store)) = (s.handle.clone(), s.console.store()) else {
        return;
    };
    let missing: Vec<(TakeId, std::path::PathBuf, f64, f64)> = song
        .takes
        .iter()
        .filter(|take| !s.console.take_waveforms.contains_key(&take.id))
        .map(|take| {
            (
                take.id,
                store.take_path(song_id, &take.file),
                take.trim_start,
                take.playback_end(),
            )
        })
        .collect();

    for (take_id, path, start, end) in missing {
        let bars = Arc::new(OnceLock::new());
        s.console.take_waveforms.insert(
            take_id,
            MiniWaveform {
                take: take_id,
                bars: bars.clone(),
            },
        );
        let pending = bars.clone();
        let handle = handle.clone();
        if rune::task::spawn("take-waveform", move || {
            let values = PeaksFile::read_sidecar(&path)
                .or_else(|| PeaksFile::from_file(&path).ok())
                .map(|peaks| peaks.trimmed_bars(start, end, 28))
                .unwrap_or_default();
            handle.update_if(move |s, _| {
                if !s
                    .console
                    .take_waveforms
                    .get(&take_id)
                    .is_some_and(|waveform| Arc::ptr_eq(&waveform.bars, &pending))
                {
                    return false;
                }
                pending.set(values).is_ok()
            });
        })
        .is_err()
        {
            let _ = bars.set(Vec::new());
        }
    }
}

/// Schedule the newest take edit through autosave.
pub fn flush_pending(s: &mut AppState, tx: &mut Tx) {
    if !s.console.pending_save {
        return;
    }
    s.console.pending_save = false;
    crate::ui::save::mark_dirty(s, tx);
}

// --- user actions -----------------------------------------------------------

/// The record key in `Armed`, `Review` and `Failed`: build a plan from the song and start.
/// Returns whether a take actually started or stopped, so the key's handler announces only a
/// press that acted.
///
/// In Review with an unsaved trim draft this asks first (the shared confirm, #51): starting a
/// new take discards the draft, and that must never be silent. Cancelling leaves the review and
/// draft untouched; accepting discards the draft via [`confirm_record_over_draft`]. Every route
/// to recording — the key, ⌘R, a retry — comes through here, so the guard cannot be bypassed.
pub fn start_recording(s: &mut AppState) -> bool {
    s.console.record_target_open = false;
    match &s.console.capture {
        Capture::Recording { .. } => return stop_recording(s),
        Capture::Starting { .. } | Capture::Finishing { .. } => return false,
        _ => {}
    }
    if s.console.reviewing().is_some_and(|review| review.changed()) {
        s.overlays
            .open(crate::ui::overlays::OverlayKey::ConfirmRecordOverDraft);
        return false;
    }
    begin_recording(s)
}

/// The discard-confirm's accepted arm (#51): the draft the dialog asked about is discarded and
/// the take starts. Re-checks the draft, so a stale dialog can never discard silently.
pub fn confirm_record_over_draft(s: &mut AppState, tx: &mut Tx) {
    if !s.console.reviewing().is_some_and(|review| review.changed()) {
        return;
    }
    if begin_recording(s) {
        announce_capture(s, tx);
    }
}

/// Build the plan and feed `RecordPressed`. Returns whether the machine transitioned.
fn begin_recording(s: &mut AppState) -> bool {
    // While a switch is pending, the sheet still holds the outgoing song.
    if s.doc.pending_song.is_some()
        || s.library.archive_write.is_some()
        || !s.audio.capture.available()
    {
        return false;
    }
    let Some(plan) = recording_plan(s, None) else {
        return false;
    };
    sync_bpm(s);
    s.console.attempt = s.console.attempt.wrapping_add(1);
    let attempt = s.console.attempt;
    handle(s, Event::RecordPressed { attempt, plan })
}

/// The plan for the next take at the current record destination. `number` defaults to the
/// song-wide `max + 1`; Try again passes the number computed *before* the discarded row leaves,
/// so the retry never reuses its file name while the old audio is still to be trashed.
fn recording_plan(s: &AppState, number: Option<u16>) -> Option<TakePlan> {
    let now = format_timestamp(time::OffsetDateTime::now_utc());
    let song = s.doc.song.as_ref()?;
    let destination = record_destination(s);
    let number = number.unwrap_or_else(|| next_take_number(song));
    Some(TakePlan {
        song: song.id,
        section: destination.section_id(),
        section_title: destination.title(),
        number,
        file: take_file(number, &now),
        created_at: now,
    })
}

/// Where the next take will be anchored: the whole song, or one explicit section.
///
/// `EntireSong` is the default and the fallback for a stale explicit choice (its section was
/// deleted, or belongs to another song); it is never derived from the sidebar selection or
/// from the song's first section.
pub(super) enum RecordDestination<'a> {
    EntireSong,
    Section(SectionView<'a>),
}

impl RecordDestination<'_> {
    /// The section the take anchors to, or `None` for an entire-song take.
    pub(super) fn section_id(&self) -> Option<SectionId> {
        match self {
            Self::EntireSong => None,
            Self::Section(section) => Some(section.id),
        }
    }

    /// The title the destination shows (and the plan snapshots): [`ENTIRE_SONG`], the section
    /// title, or `Untitled` for a section with a blank title.
    pub(super) fn title(&self) -> String {
        match self {
            Self::EntireSong => ENTIRE_SONG.to_string(),
            Self::Section(section) => {
                if section.title.trim().is_empty() {
                    crate::copy::UNTITLED_SECTION.to_string()
                } else {
                    section.title.to_string()
                }
            }
        }
    }

    pub(super) fn is_entire_song(&self) -> bool {
        matches!(self, Self::EntireSong)
    }
}

/// Both the selector and the capture plan resolve the destination through this one place.
pub(super) fn record_destination(s: &AppState) -> RecordDestination<'_> {
    let Some(song) = s.doc.song.as_ref() else {
        return RecordDestination::EntireSong;
    };
    match s.console.record_target {
        Some(section) => song
            .section(section)
            .map_or(RecordDestination::EntireSong, RecordDestination::Section),
        None => RecordDestination::EntireSong,
    }
}

/// The destination's display title: [`ENTIRE_SONG`] or the chosen section's title.
pub(super) fn record_destination_title(s: &AppState) -> String {
    record_destination(s).title()
}

/// Store the picker's choice. `None` chooses the entire song again. This only records the
/// pre-record choice in `Console::record_target`; it never moves the sidebar/sheet selection.
pub(super) fn select_record_destination(
    s: &mut AppState,
    song: SongId,
    section: Option<SectionId>,
) {
    s.console.record_target_open = false;
    if take_actions_blocked(s) {
        return;
    }
    let Some(doc) = s.doc.song.as_ref() else {
        return;
    };
    if doc.id != song {
        return;
    }
    if let Some(section) = section
        && doc.section(section).is_none()
    {
        return;
    }
    s.console.record_target = section;
}

/// Anchor an existing take to a section — or back to the entire song with `None` — through the
/// domain rule. Queues the edited document for autosave and returns whether anything actually
/// changed (a missing take/section, or re-assigning the current anchor, changes nothing).
pub fn assign_take_section(s: &mut AppState, take: TakeId, section: Option<SectionId>) -> bool {
    let Some(song) = s.doc.song.as_mut() else {
        return false;
    };
    let before = song
        .takes
        .iter()
        .find(|candidate| candidate.id == take)
        .map(|existing| (existing.section, existing.section_snapshot.clone()));
    let Some((before_section, before_snapshot)) = before else {
        return false;
    };
    if !song.set_take_section(take, section) {
        return false;
    }
    let changed = song
        .takes
        .iter()
        .find(|candidate| candidate.id == take)
        .is_some_and(|existing| {
            existing.section != before_section || existing.section_snapshot != before_snapshot
        });
    if changed {
        s.console.pending_save = true;
    }
    changed
}

/// Replace a take's tags with their normalized form through the domain rule. Queues the edited
/// document for autosave and returns whether the stored tags actually changed.
pub fn assign_take_tags(s: &mut AppState, take: TakeId, tags: Vec<String>) -> bool {
    let Some(song) = s.doc.song.as_mut() else {
        return false;
    };
    let before = song
        .takes
        .iter()
        .find(|candidate| candidate.id == take)
        .map(|existing| existing.tags.clone());
    let Some(before) = before else {
        return false;
    };
    if !song.set_take_tags(take, tags) {
        return false;
    }
    let changed = song
        .takes
        .iter()
        .find(|candidate| candidate.id == take)
        .is_some_and(|existing| existing.tags != before);
    if changed {
        s.console.pending_save = true;
    }
    changed
}

/// Replace a take's optional custom name through the domain rule. A blank name clears the
/// override (the row falls back to `Take N`). Queues the edited document for autosave and
/// returns whether the stored name actually changed.
pub fn assign_take_name(s: &mut AppState, take: TakeId, name: Option<String>) -> bool {
    let Some(song) = s.doc.song.as_mut() else {
        return false;
    };
    let before = song
        .takes
        .iter()
        .find(|candidate| candidate.id == take)
        .and_then(|existing| existing.name.clone());
    if !song.set_take_name(take, name) {
        return false;
    }
    let changed = song
        .takes
        .iter()
        .find(|candidate| candidate.id == take)
        .is_some_and(|existing| existing.name != before);
    if changed {
        s.console.pending_save = true;
    }
    changed
}

/// Parse the tags field: values separated by spaces or commas, then normalized by the one
/// domain rule (trimmed, one leading `#` stripped, lowercased, de-duplicated).
fn parse_take_info_tags(text: &str) -> Vec<String> {
    normalize_take_tags(text.split(|c: char| c == ',' || c.is_whitespace()))
}

/// The editor's normalised tags as they currently stand — the live preview's chips.
pub(super) fn staged_take_info_tags(s: &AppState) -> Vec<String> {
    s.console
        .take_info
        .as_ref()
        .map(|info| parse_take_info_tags(&info.tags.text))
        .unwrap_or_default()
}

/// Open the take-info editor for one take: close the take menus, the record-destination
/// menu and the Input & Mix / Metronome popovers, then stage the custom name, the stored
/// tags (`#tag` joined by spaces) and the current section. Nothing is saved until Save.
pub fn open_take_info(s: &mut AppState, take_id: TakeId) {
    s.console.menu_take = None;
    s.console.take_context = None;
    s.console.record_target_open = false;
    s.console.input_open = false;
    s.console.metronome_open = false;
    let Some(take) = s
        .doc
        .song
        .as_ref()
        .and_then(|song| song.takes.iter().find(|take| take.id == take_id))
    else {
        return;
    };
    let name = take.name.clone().unwrap_or_default();
    let tags = take
        .tags
        .iter()
        .map(|tag| format!("#{tag}"))
        .collect::<Vec<_>>()
        .join(" ");
    let section = take.section;
    s.console.take_info = Some(TakeInfo {
        take: take_id,
        name: TextEdit::new(name),
        tags: TextEdit::new(tags),
        section,
        section_open: false,
    });
}

/// Close the take-info editor, discarding its staged edits.
pub fn close_take_info(s: &mut AppState) {
    s.console.take_info = None;
}

/// Toggle the editor's section menu.
pub fn toggle_take_info_section(s: &mut AppState) {
    if let Some(info) = s.console.take_info.as_mut() {
        info.section_open = !info.section_open;
    }
}

/// Stage a section pick (`None` = Entire song) and close the section menu. The pick is
/// only staged — the take keeps its stored anchor until Save. A pick naming a section
/// the open song does not have is refused, like the record destination's.
pub fn select_take_info_section(s: &mut AppState, section: Option<SectionId>) {
    if let Some(section_id) = section
        && s.doc
            .song
            .as_ref()
            .is_none_or(|song| song.section(section_id).is_none())
    {
        return;
    }
    if let Some(info) = s.console.take_info.as_mut() {
        info.section = section;
        info.section_open = false;
    }
}

/// The staged section's display title: [`ENTIRE_SONG`] for the whole song, otherwise the
/// section's current title (or `Untitled` for a blank one), falling back to
/// [`ENTIRE_SONG`] for a stale staged id.
pub fn take_info_section_title(s: &AppState) -> String {
    let Some(info) = s.console.take_info.as_ref() else {
        return ENTIRE_SONG.to_string();
    };
    match info.section {
        None => ENTIRE_SONG.to_string(),
        Some(section_id) => s
            .doc
            .song
            .as_ref()
            .and_then(|song| song.section(section_id))
            .map(|section| {
                if section.title.trim().is_empty() {
                    crate::copy::UNTITLED_SECTION.to_string()
                } else {
                    section.title.to_string()
                }
            })
            .unwrap_or_else(|| ENTIRE_SONG.to_string()),
    }
}

/// Save the take-info editor: parse the tags field, assign tags and the staged section
/// through the domain rules, flush the pending save, then close. A save that changes
/// nothing (same tags, same anchor) just closes.
pub fn save_take_info(s: &mut AppState, tx: &mut Tx) {
    let Some(info) = s.console.take_info.take() else {
        return;
    };
    let tags = parse_take_info_tags(&info.tags.text);
    assign_take_name(s, info.take, Some(info.name.text.clone()));
    assign_take_tags(s, info.take, tags);
    assign_take_section(s, info.take, info.section);
    flush_pending(s, tx);
}

// --- inline take rename ------------------------------------------------------

/// Focus the take's title for in-place rename, seeded with its effective name and fully
/// selected. One rename at a time, like the library row; menus close first.
pub fn begin_take_rename(s: &mut AppState, take_id: TakeId) {
    if s.console.renaming.is_some() {
        return;
    }
    let Some(take) = s
        .doc
        .song
        .as_ref()
        .and_then(|song| song.takes.iter().find(|take| take.id == take_id))
    else {
        return;
    };
    let text = crate::domain::take_title(take);
    s.console.take_rename = TextEdit::new(text.clone());
    s.console.take_rename.focused = true;
    s.console.take_rename.set_selection(0, text.len());
    s.console.renaming = Some(take_id);
    s.console.menu_take = None;
    s.console.take_context = None;
}

/// Return in the inline field: store the name, then return focus to the surface that owns
/// the title (the row, or the fresh review's Done key where the row is hidden).
pub fn commit_take_rename(s: &mut AppState, tx: &mut Tx) {
    let Some(id) = apply_take_rename(s) else {
        return;
    };
    let anchor = if fresh_review_owns(s, id) {
        "review-done".to_string()
    } else {
        format!("take-{id}")
    };
    tx.focus(anchor, false);
}

/// Focus lost from the inline field commits, Finder-style, without pulling focus back.
pub(super) fn commit_take_rename_on_blur(s: &mut AppState, _tx: &mut Tx) {
    let _ = apply_take_rename(s);
}

/// Escape in the inline field: nothing reaches the document, and focus returns to the title's
/// owning surface.
pub fn cancel_take_rename(s: &mut AppState, tx: &mut Tx) {
    let Some(id) = s.console.renaming.take() else {
        return;
    };
    s.console.take_rename.focused = false;
    let anchor = if fresh_review_owns(s, id) {
        "review-name".to_string()
    } else {
        format!("take-{id}")
    };
    tx.focus(anchor, false);
}

/// Commit a name still being edited without moving focus; used when the review closes under
/// the field. Returns the take that was renamed, if one was open.
fn apply_take_rename(s: &mut AppState) -> Option<TakeId> {
    let id = s.console.renaming.take()?;
    let text = s.console.take_rename.text.clone();
    s.console.take_rename.focused = false;
    s.console.renaming = None;
    let name = s
        .doc
        .song
        .as_ref()
        .and_then(|song| song.takes.iter().find(|take| take.id == id))
        .map(|take| {
            let default = take_default_title(take);
            normalize_take_name(&text).filter(|name| *name != default)
        });
    if let Some(name) = name {
        assign_take_name(s, id, name);
    }
    Some(id)
}

fn fresh_review_owns(s: &AppState, id: TakeId) -> bool {
    s.console
        .reviewing()
        .is_some_and(|review| review.fresh && review.take_id == id)
}

/// The record key in `Recording`: stop and finalise. Returns whether it transitioned.
pub fn stop_recording(s: &mut AppState) -> bool {
    handle(s, Event::StopPressed)
}

/// Tell assistive technology what the record key just did, if anything. Called by the key's own
/// press handler (only when the press acted, #51) and by the discard confirm's accepted arm, so
/// each route announces once.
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

/// The small cancel on a starting/finishing take. Returns whether it transitioned.
pub fn cancel_recording(s: &mut AppState) -> bool {
    handle(s, Event::CancelPressed)
}

pub fn cancel_countdown(s: &mut AppState, tx: &mut Tx) -> bool {
    if s.console.capture.countdown_seconds().is_none() {
        return false;
    }
    tx.cancel_wake(COUNTDOWN_WAKE);
    cancel_recording(s)
}

/// Open a take row in review. Peaks are decoded on a worker when the app has a handle.
///
/// A row whose audio file is gone opens the recovery surface instead of a full trim review:
/// there is nothing to decode and, more importantly, nothing a "Save as Take" could version.
pub fn open_review(s: &mut AppState, take_id: TakeId) {
    if take_actions_blocked(s) {
        // A row click cannot interrupt a take or an archive; the console owns the window.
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
    if missing {
        let _ = handle(
            s,
            Event::OpenReview {
                take_id,
                start,
                end,
                duration,
                peaks: Vec::new(),
                missing: true,
            },
        );
        return;
    }
    if let Some(app) = s.handle.clone() {
        std::thread::spawn(move || {
            let peaks = PeaksFile::for_take(&path)
                .map(|peaks| peaks.bars(160))
                .unwrap_or_default();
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
                        missing: false,
                    },
                )
            });
        });
    } else {
        let peaks = PeaksFile::for_take(&path)
            .map(|peaks| peaks.bars(160))
            .unwrap_or_default();
        let _ = handle(
            s,
            Event::OpenReview {
                take_id,
                start,
                end,
                duration,
                peaks,
                missing: false,
            },
        );
    }
}

/// Audition one take (menu Play and the strip). Stops on the first failure and reports it with a
/// user-facing kind; a started take also becomes the console's selection so the strip's transport
/// keeps playing it.
pub fn play_take(s: &mut AppState, take_id: TakeId) {
    let Some(trim) = s
        .doc
        .song
        .as_ref()
        .and_then(|song| song.takes.iter().find(|take| take.id == take_id))
        .map(|take| (take.trim_start, take.playback_end()))
    else {
        return;
    };
    audition_take(s, take_id, trim, trim);
}

/// Audition `take_id` over an explicit trim window (a review draft, say) instead of its
/// stored trim. The stored trim is still the fence a late decode checks against.
fn audition_take(s: &mut AppState, take_id: TakeId, trim: (f64, f64), stored: (f64, f64)) {
    if s.doc.pending_song.is_some()
        || s.library.archive_write.is_some()
        || s.console.capture.attempt().is_some()
    {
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
                                && (take.trim_start, take.playback_end()) == stored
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
            s.console.auditioned_take = Some(take_id);
            s.console
                .elapsed_text
                .set(super::view::clock(s.audio.playback.elapsed()));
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

pub(super) fn is_auditioning(s: &AppState, take: TakeId) -> bool {
    s.console.auditioned_take == Some(take) && s.audio.playback.is_active()
}

pub(super) fn toggle_take_playback(s: &mut AppState, take: TakeId) {
    if take_actions_blocked(s) {
        return;
    }
    if is_auditioning(s, take) {
        s.audio.playback.toggle();
    } else {
        play_take(s, take);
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

/// Ask to delete a take row. Nothing reaches the disk here: the shared confirm owns the question,
/// and the accepted arm removes the row from the document and persists it before any audio moves.
///
/// Deleting the reviewed row leaves review and arms the recorder (Trash & retry); deleting any
/// other row only removes that row.
pub fn delete_take(s: &mut AppState, take_id: TakeId) {
    if take_actions_blocked(s) || s.console.delete_in_flight {
        return;
    }
    if !s
        .doc
        .song
        .as_ref()
        .is_some_and(|song| song.takes.iter().any(|take| take.id == take_id))
    {
        return;
    }
    s.console.pending_delete_take = Some(take_id);
    s.overlays
        .open(crate::ui::overlays::OverlayKey::ConfirmDeleteTake);
}

/// The confirm dialog's accepted arm. The row leaves the projection immediately, but the snapshot
/// is written on the document worker first; only a successful save releases the audio to the
/// Trash. A failed save puts the row back and leaves the file where it is.
pub fn confirm_delete_take(s: &mut AppState, _tx: &mut Tx) {
    let Some(take_id) = s.console.pending_delete_take.take() else {
        return;
    };
    if take_actions_blocked(s) || s.console.delete_in_flight {
        return;
    }
    remove_take_now(s, take_id);
}

/// Remove one row and hand its snapshot to the document worker. Shared by the confirm's accepted
/// arm and the capture machine's Trash & retry effect.
pub(super) fn remove_take_now(s: &mut AppState, take_id: TakeId) {
    if take_actions_blocked(s) || s.console.delete_in_flight {
        return;
    }
    let Some((backup, file)) = s.doc.song.as_mut().and_then(|song| {
        let index = song.takes.iter().position(|take| take.id == take_id)?;
        let backup = RemovedTake {
            song: song.id,
            take: song.takes[index].clone(),
            index,
            main_before: song.main_take,
        };
        let file = trash_take(song, take_id);
        Some((backup, file))
    }) else {
        return;
    };

    if s.console.reviewing().map(|review| review.take_id) == Some(take_id) {
        s.console.capture = Capture::Armed;
    }
    if s.console.selected_take == Some(take_id) {
        s.console.selected_take = None;
    }
    if s.console.renaming == Some(take_id) {
        s.console.renaming = None;
        s.console.take_rename.focused = false;
    }
    if s.console.auditioned_take == Some(take_id) {
        // The row is gone now, so its audio must not keep playing (or paint progress)
        // behind the take that replaces it as main.
        forget_playback(s);
    }
    s.console.delete_in_flight = true;
    persist_take_removal(s, backup, file);
}

/// One row removed from the projection, kept only so a failed save can put it back.
#[derive(Clone, Debug)]
struct RemovedTake {
    song: SongId,
    take: Take,
    index: usize,
    main_before: Option<TakeId>,
}

enum DeleteOutcome {
    Saved,
    SaveFailed(StoreError),
    /// The row persisted but its audio could not be moved (or the path was unsafe). The take stays
    /// deleted; the file stays on disk and the failure is surfaced.
    TrashFailed(StoreError),
}

fn persist_take_removal(s: &mut AppState, backup: RemovedTake, file: Option<String>) {
    let Some(store) = s.console.store() else {
        land_delete(
            s,
            Some(backup),
            DeleteOutcome::SaveFailed(StoreError::NoDataDir),
        );
        return;
    };
    let Some(snapshot) = s.doc.song.clone() else {
        s.console.delete_in_flight = false;
        return;
    };
    let work = move || remove_take_on_disk(store, snapshot, file);
    if let Some(handle) = s.handle.clone() {
        let job = move || {
            let outcome = work();
            handle.update_if(move |s, _tx| land_delete(s, Some(backup), outcome));
        };
        if let Err(job) = s.doc.enqueue(job) {
            job();
        }
    } else {
        let outcome = work();
        land_delete(s, Some(backup), outcome);
    }
}

/// Worker side: save the row-removed snapshot, then refcount and trash. The order is the fix: a
/// save that never reached the disk cannot move the audio first.
fn remove_take_on_disk(
    store: Store,
    snapshot: crate::domain::Song,
    file: Option<String>,
) -> DeleteOutcome {
    if let Err(error) = store.save(&snapshot) {
        return DeleteOutcome::SaveFailed(error);
    }
    if let Some(file) = file
        && let Err(error) = store.delete_take_file_if_unreferenced(&snapshot, &file)
    {
        return DeleteOutcome::TrashFailed(error);
    }
    DeleteOutcome::Saved
}

fn land_delete(s: &mut AppState, backup: Option<RemovedTake>, outcome: DeleteOutcome) -> bool {
    s.console.delete_in_flight = false;
    match outcome {
        DeleteOutcome::Saved => {
            s.doc.writes = s.doc.writes.wrapping_add(1);
            if s.error
                .as_ref()
                .is_some_and(|error| error.kind == ErrorKind::Store)
            {
                s.error = None;
            }
        }
        DeleteOutcome::SaveFailed(error) => {
            restore_removed_take(s, backup);
            crate::ui::save::report_failure(s, error, None);
        }
        DeleteOutcome::TrashFailed(error) => {
            // The document no longer names the file, so do not resurrect the row: that would make
            // the projection disagree with disk. Keep the file and report the failed move.
            s.error = Some(AppError {
                kind: ErrorKind::Store,
                detail: error.to_string(),
            });
        }
    }
    true
}

fn restore_removed_take(s: &mut AppState, backup: Option<RemovedTake>) {
    let Some(backup) = backup else {
        return;
    };
    let Some(song) = s.doc.song.as_mut().filter(|song| song.id == backup.song) else {
        // The user moved to another song while the failed write was in flight; the row is still
        // in that song's on-disk document, so reloading it is the safe outcome.
        return;
    };
    if !song.takes.iter().any(|take| take.id == backup.take.id) {
        let index = backup.index.min(song.takes.len());
        song.takes.insert(index, backup.take.clone());
        // A save captured while the row was out may already be queued behind the failed one;
        // writing the restored projection again keeps it and the disk in agreement.
        s.console.pending_save = true;
    }
    if song.main_take.is_none() && backup.main_before == Some(backup.take.id) {
        song.main_take = backup.main_before;
    }
}

/// Locate a missing take file through the open panel, import it into the song folder on a worker,
/// then reopen the normal review. The stored relative path is kept, so every version sharing the
/// file is repaired at once.
pub fn locate_take(s: &mut AppState, take_id: TakeId, tx: &mut Tx) {
    if take_actions_blocked(s) {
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
    let Some(store) = s.console.store() else {
        return;
    };
    let options = rune::FileDialogOptions {
        title: crate::copy::LOCATE_AUDIO.to_owned(),
        ..Default::default()
    }
    .filter("Audio", &["m4a", "wav", "aiff", "aif", "caf", "mp3"]);
    tx.open_file(
        options,
        move |s: &mut AppState, result: rune::FileDialogResult, _tx| match result {
            Ok(Some(source)) => {
                import_located_take(s, store.clone(), song_id, take_id, file, source)
            }
            Ok(None) => {}
            Err(error) => {
                s.error = Some(AppError {
                    kind: ErrorKind::Store,
                    detail: error.to_string(),
                });
            }
        },
    );
}

fn import_located_take(
    s: &mut AppState,
    store: Store,
    song_id: SongId,
    take_id: TakeId,
    file: String,
    source: std::path::PathBuf,
) {
    let work = move || store.restore_take_file(song_id, &file, &source);
    if let Some(handle) = s.handle.clone() {
        let job = move || {
            let outcome = work();
            handle.update_if(move |s, _tx| land_locate(s, song_id, take_id, outcome));
        };
        if let Err(job) = s.doc.enqueue(job) {
            job();
        }
    } else {
        let outcome = work();
        land_locate(s, song_id, take_id, outcome);
    }
}

fn land_locate(
    s: &mut AppState,
    song_id: SongId,
    take_id: TakeId,
    outcome: Result<(), StoreError>,
) -> bool {
    if s.doc.song.as_ref().map(|song| song.id) != Some(song_id) {
        return false;
    }
    match outcome {
        Ok(()) => {
            s.console.pinned_waveform = None;
            s.console.take_waveforms.remove(&take_id);
            if s.error
                .as_ref()
                .is_some_and(|error| error.kind == ErrorKind::Store)
            {
                s.error = None;
            }
            if s.doc
                .song
                .as_ref()
                .is_some_and(|song| song.takes.iter().any(|take| take.id == take_id))
            {
                open_review(s, take_id);
            }
            true
        }
        Err(error) => {
            s.error = Some(AppError {
                kind: ErrorKind::Store,
                detail: error.to_string(),
            });
            true
        }
    }
}

/// Actions on a take row share one gate: a live capture, an archive write, or a song switch in
/// flight all own the document and must not be raced by a row edit.
fn take_actions_blocked(s: &AppState) -> bool {
    s.library.archive_write.is_some()
        || s.doc.pending_song.is_some()
        || s.console.capture.attempt().is_some()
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

/// Save the review draft as a new take version. Disabled by the view when unchanged, and
/// inert for a fresh recording (Done commits the draft to its own row) or a missing file.
pub fn save_review_version(s: &mut AppState, tx: &mut Tx) {
    if s.console
        .reviewing()
        .is_some_and(|review| review.missing || review.fresh)
    {
        return;
    }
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

// --- review transport ---------------------------------------------------------

/// Space while a review is open routes through the review transport: playing pauses, and
/// paused/idle plays the review *draft* — never the stored full trim the generic transport
/// would audition. A missing-file review has nothing to play, so it falls through. Returns
/// whether Space was consumed by the review.
pub fn toggle_review_playback(s: &mut AppState) -> bool {
    if !s.console.reviewing().is_some_and(|review| !review.missing) {
        return false;
    }
    if s.audio.playback.state() == PlaybackState::Playing {
        pause_review(s);
    } else {
        play_review(s);
    }
    true
}

/// Play the review's draft trim (the transport inside the review sheet). A take already
/// loaded at this draft resumes in place; anything else (re)auditions from the draft start, so
/// dragging a handle and pressing Play again hears the new window. Play/pause/stop refine
/// later; the keys land on the one player here.
pub fn play_review(s: &mut AppState) {
    let Some(review) = s.console.reviewing().cloned() else {
        return;
    };
    if review.missing {
        return;
    }
    let draft = (review.draft_start, review.draft_end);
    if s.console.auditioned_take == Some(review.take_id)
        && s.audio.playback.trim() == draft
        && s.audio.playback.state() == PlaybackState::Paused
    {
        s.audio.playback.toggle();
        s.console
            .elapsed_text
            .set(super::view::clock(s.audio.playback.elapsed()));
        return;
    }
    if s.console.auditioned_take == Some(review.take_id)
        && s.audio.playback.trim() == draft
        && s.audio.playback.state() == PlaybackState::Playing
    {
        return;
    }
    let stored = s
        .doc
        .song
        .as_ref()
        .and_then(|song| song.takes.iter().find(|take| take.id == review.take_id))
        .map(|take| (take.trim_start, take.playback_end()))
        .unwrap_or(draft);
    audition_take(s, review.take_id, draft, stored);
}

/// Pause whatever the review transport started.
pub fn pause_review(s: &mut AppState) {
    s.audio.playback.pause();
}

/// Stop the review transport and forget the auditioned take (its slot stays loaded for replay,
/// exactly like the strip's Stop).
pub fn stop_review(s: &mut AppState) {
    s.audio.playback.stop();
    if s.console
        .reviewing()
        .is_some_and(|review| s.console.auditioned_take == Some(review.take_id))
    {
        s.console.auditioned_take = None;
    }
    s.console.elapsed_text.set("0:00");
}

/// Forget the loaded audition entirely, because the song it belongs to is leaving the screen:
/// unload the player and drop the console's auditioned/selected take with it, so no duration,
/// clock or playhead from the outgoing song can linger on the strip of the song that replaces
/// it (a song with no takes mounts that strip unconditionally). The sheet calls this when a
/// load lands a different song and when it clears the document.
pub fn forget_playback(s: &mut AppState) {
    s.audio.playback.unload();
    s.console.auditioned_take = None;
    s.console.selected_take = None;
    s.console.renaming = None;
    s.console.take_rename.focused = false;
    s.console.elapsed_text.set("0:00");
}

/// Fresh Done: stop the review transport, then close the review — the machine commits the
/// draft trim to the just-recorded row and the takes list reveals it. Forks from the existing
/// review's Done, which stays disabled while its draft is unsaved.
pub fn finish_fresh_review(s: &mut AppState) -> bool {
    let Some(review) = s
        .console
        .reviewing()
        .filter(|review| review.fresh && !review.missing)
        .cloned()
    else {
        return false;
    };
    // A name still in the field commits with Done, before the row is revealed.
    if s.console.renaming == Some(review.take_id) {
        let _ = apply_take_rename(s);
    }
    stop_review(s);
    if handle(s, Event::CloseReview) {
        s.console.review_attempt = s.console.review_attempt.wrapping_add(1);
        true
    } else {
        false
    }
}

/// Fresh Try again: discard the just-recorded take (row removed now, audio trashed by the
/// document worker once the row-removed snapshot is saved — the same ordered path as Delete),
/// then immediately start a new recording into the same destination. The plan's number is
/// taken while the discarded row is still present, so the retry never reuses its file name
/// while that audio is in flight to the Trash. Returns whether a new take started; the caller
/// announces through `announce_capture` exactly like the record key.
pub fn try_again_recording(s: &mut AppState) -> bool {
    let Some(review) = s.console.reviewing().cloned() else {
        return false;
    };
    if !review.fresh || review.missing || s.console.delete_in_flight {
        return false;
    }
    // Validate before discarding anything: a retry that cannot start keeps the take.
    if s.doc.pending_song.is_some()
        || s.library.archive_write.is_some()
        || !s.audio.capture.available()
    {
        return false;
    }
    let Some(take) = s
        .doc
        .song
        .as_ref()
        .and_then(|song| song.takes.iter().find(|take| take.id == review.take_id))
        .cloned()
    else {
        return false;
    };
    // Same destination the discarded take was recorded into.
    s.console.record_target = take.section;
    let Some(plan) = recording_plan(s, None) else {
        return false;
    };
    stop_review(s);
    remove_take_now(s, take.id);
    if s.console.reviewing().is_some() {
        // The removal was refused (a delete or switch got in first): keep the review.
        return false;
    }
    s.console.review_attempt = s.console.review_attempt.wrapping_add(1);
    sync_bpm(s);
    s.console.attempt = s.console.attempt.wrapping_add(1);
    let attempt = s.console.attempt;
    handle(s, Event::RecordPressed { attempt, plan })
}

// --- tempo and click --------------------------------------------------------

/// The one Click path, called by both switches (the console's and Settings' "Click on
/// record", #46). The state is the console's `click` preference, the running metronome
/// follows it immediately, and the choice persists through the same prefs both surfaces
/// read at launch — so toggling either surface updates the other and survives a relaunch.
///
/// A failed start rolls the switch back off and reports inline (`metronome_error`, shown
/// by both surfaces); a failed save likewise stops the click and rolls back, so the
/// switch never claims a state that is not sounding and saved. Returns whether the click
/// is now on.
pub fn set_click(s: &mut AppState, on: bool) -> bool {
    if !on {
        s.console.metronome.stop();
        s.console.click = false;
        s.console.metronome_error = None;
        if let Err(error) = persist_click(s, false) {
            s.console.metronome_error =
                Some(format!("Could not save the click preference: {error}"));
        }
        return false;
    }
    sync_bpm(s);
    if start_click(s).is_err() {
        // `start_click` already recorded the reason inline; keep the switch off and do
        // not save an on-choice that never sounded.
        s.console.click = false;
        let _ = persist_click(s, false);
        return false;
    }
    s.console.click = true;
    if let Err(error) = persist_click(s, true) {
        s.console.metronome.stop();
        s.console.click = false;
        s.console.metronome_error = Some(format!("Could not save the click preference: {error}"));
        return false;
    }
    true
}

fn persist_click(s: &AppState, on: bool) -> Result<(), crate::store::StoreError> {
    s.console.prefs().set_click_enabled(on)
}

pub(super) fn start_click(s: &mut AppState) -> Result<(), String> {
    let bpm = song_bpm(s).clamp(40, 240);
    let beats = metronome::beats_per_bar(
        s.doc
            .song
            .as_ref()
            .and_then(|song| song.time_signature.as_deref()),
    );
    match s.console.metronome.start(bpm, beats) {
        Ok(()) => {
            s.console.metronome_error = None;
            Ok(())
        }
        Err(error) => {
            s.console.metronome_error = Some(error.clone());
            Err(error)
        }
    }
}

/// Commit the BPM field: clamp to 40…240, write the song, restart a running click.
pub fn commit_bpm(s: &mut AppState) {
    set_bpm(s, edited_bpm(s));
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
    if s.console.metronome.is_running() && start_click(s).is_err() {
        // The restart is a fresh start: a click that cannot sound at the new tempo
        // takes the switch off (reported inline by `start_click`) rather than leaving
        // it claiming a silent metronome is on.
        s.console.click = false;
        let _ = persist_click(s, false);
    }
}

/// The stepper's plus/minus: one BPM, clamped.
pub fn nudge_bpm(s: &mut AppState, delta: i16) {
    let current = i32::from(edited_bpm(s));
    set_bpm(s, (current + i32::from(delta)).clamp(40, 240) as u16);
}

fn edited_bpm(s: &AppState) -> u16 {
    s.console
        .bpm_edit
        .text
        .trim()
        .parse::<u16>()
        .map(|bpm| bpm.clamp(40, 240))
        .unwrap_or_else(|_| song_bpm(s))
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

/// Restore recording choices on launch. The picker reports modes unavailable on this backend.
pub fn restore_preferences(s: &mut AppState, prefs: &crate::store::Prefs) {
    s.console.click = prefs.click_enabled();
    s.console.record_countdown = prefs.record_countdown();
    if let Some(mode) = prefs
        .channel_mode()
        .and_then(|value| ChannelMode::from_pref(&value))
    {
        s.console.channels = mode;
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
/// Only one console popover is up at a time, so opening this one closes the metronome.
pub fn toggle_input_popover(s: &mut AppState) {
    s.console.input_open = !s.console.input_open;
    if s.console.input_open {
        s.console.metronome_open = false;
        s.console.take_info = None;
        s.console.devices = s.audio.capture.devices();
    }
}

/// Open/close the Metronome popover. Opening it closes Input & Mix and syncs the BPM field
/// from the song, so the popover always starts from the tempo the metronome will use.
pub fn toggle_metronome_popover(s: &mut AppState) {
    s.console.metronome_open = !s.console.metronome_open;
    if s.console.metronome_open {
        s.console.input_open = false;
        s.console.take_info = None;
        sync_bpm(s);
    }
}

pub fn set_device(s: &mut AppState, device: Option<String>) {
    s.console.device = device;
}

/// Pick a channel mode: the one path both pickers (Settings and Input & Mix) take
/// (#50). A mode the installed backend cannot honour is refused — the current and
/// stored choices stay put and `channel_mode_error` explains why, inline on both
/// surfaces — never silently replaced by another mode. An accepted pick persists
/// through the console's prefs; a failed save rolls the in-memory choice back and
/// reports it the same way. Returns whether the pick was accepted.
pub fn set_channel_mode(s: &mut AppState, mode: ChannelMode) -> bool {
    if !s.audio.capture.supports_channel_mode(mode) {
        s.console.channel_mode_error = Some(format!(
            "{} is unavailable with this capture backend.",
            mode.label()
        ));
        return false;
    }
    let previous = s.console.channels;
    s.console.channels = mode;
    s.console.channel_mode_error = None;
    if let Err(error) = s.console.prefs().set_channel_mode(mode.as_pref()) {
        s.console.channels = previous;
        s.console.channel_mode_error = Some(format!("Could not save the channel mode: {error}"));
        return false;
    }
    true
}

/// The modes the installed capture backend can honour, in picker order — the one list
/// both pickers disable segments from, so the surfaces always agree (#50).
pub fn supported_channel_modes(s: &AppState) -> Vec<ChannelMode> {
    s.audio.capture.supported_channel_modes()
}

/// The inline note both pickers show about modes this backend cannot honour: `None`
/// when every mode is available. When the stored choice itself is unavailable the note
/// says it is kept; otherwise it simply names what is unavailable.
pub fn channel_mode_note(s: &AppState) -> Option<String> {
    let unsupported = s.audio.capture.unsupported_channel_modes();
    if unsupported.is_empty() {
        return None;
    }
    let current = s.console.channels;
    if unsupported.contains(&current) {
        return Some(format!(
            "{} is unavailable with this capture backend. \
             Your stored choice is kept — pick an available mode to change it.",
            current.label()
        ));
    }
    let labels: Vec<&str> = unsupported.iter().map(|mode| mode.label()).collect();
    let joined = match labels.as_slice() {
        [only] => only.to_string(),
        [first, rest @ ..] => {
            let mut joined = first.to_string();
            for label in rest {
                joined.push_str(" and ");
                joined.push_str(label);
            }
            joined
        }
        [] => return None,
    };
    let verb = if unsupported.len() == 1 { "is" } else { "are" };
    Some(format!(
        "{joined} {verb} unavailable with this capture backend."
    ))
}

/// The channel-mode explanation a picker shows: a refused pick's reason while one is
/// showing, otherwise the standing [`channel_mode_note`].
pub fn channel_mode_display_note(s: &AppState) -> Option<String> {
    s.console
        .channel_mode_error
        .clone()
        .or_else(|| channel_mode_note(s))
}
