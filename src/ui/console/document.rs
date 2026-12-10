//! Pure take-document edits: file naming, version duplication and refcounted row removal.
//!
//! These take a `Song` and nothing else, so the console's hard-won rules — versions share one
//! file, numbers are `max + 1`, the main take never moves on save — are tested without an app.

use crate::domain::{Song, Take, TakeId, next_take_number};

// --- pure document edits (tested without AppState) --------------------------

/// The take file name convention: `Takes/Take_<n>_<yyyy-MM-dd'T'HH-mm-ss>.m4a`.
pub fn take_file(number: u16, timestamp: &str) -> String {
    // Use whole seconds and hyphens in the time portion. A fractional
    // second from `OffsetDateTime::now_utc()` is dropped rather than folded into the name.
    let stamp = timestamp.trim_end_matches('Z');
    let stamp = stamp.split('.').next().unwrap_or(stamp).replace(':', "-");
    format!("Takes/Take_{number}_{stamp}.m4a")
}

/// Duplicate `from` with the draft trim and the next song-wide number. Returns the new row's id,
/// or `None` when `from` is gone. The copy shares the audio file, section and duration; the main
/// take is never moved.
pub fn save_version(
    song: &mut Song,
    from: TakeId,
    new_id: TakeId,
    start: f64,
    end: f64,
    created_at: String,
) -> Option<TakeId> {
    let source = song.takes.iter().find(|take| take.id == from)?.clone();
    let number = next_take_number(song);
    let trim_end = if end >= source.duration {
        0.0
    } else {
        end.max(start + crate::domain::MIN_TRIM_DURATION)
    };
    let copy = Take {
        id: new_id,
        number,
        created_at,
        trim_start: start.max(0.0),
        trim_end,
        ..source
    };
    song.takes.push(copy);
    Some(new_id)
}

/// Write a fresh review's draft trim onto the just-recorded row itself. A draft end at (or
/// past) the measured duration stores the `0.0` end-of-file convention, exactly as a saved
/// version does. The main take is never moved. Returns whether the row was found.
pub fn commit_trim(song: &mut Song, take_id: TakeId, start: f64, end: f64) -> bool {
    let Some(take) = song.takes.iter_mut().find(|take| take.id == take_id) else {
        return false;
    };
    take.trim_end = if end >= take.duration {
        0.0
    } else {
        end.max(start + crate::domain::MIN_TRIM_DURATION)
    };
    take.trim_start = start.max(0.0);
    true
}

/// Remove a take row. Returns its file when no remaining row references it, which is the only
/// case in which the caller may trash the audio.
pub fn trash_take(song: &mut Song, take_id: TakeId) -> Option<String> {
    let index = song.takes.iter().position(|take| take.id == take_id)?;
    let removed = song.takes.remove(index);
    if song.main_take == Some(take_id) {
        song.main_take = None;
    }
    if song.takes.iter().any(|take| take.file == removed.file) {
        None
    } else {
        Some(removed.file)
    }
}
