//! A library row moves to Recently Deleted only after the document queue commits its deleted
//! snapshot.

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use rune::Tx;
use time::OffsetDateTime;

use super::{RecoveryWrite, can_open_song};
use crate::app::{AppState, ErrorKind, Selection};
use crate::domain::{SongId, format_timestamp, parse_timestamp};
use crate::store::{PurgeReport, SongSummary, StoreError};
use crate::ui::{save, sheet};

/// The worker records success before it hands the result back to the UI. Saves queued behind
/// the delete use this receipt even if the delete's UI callback has not run yet.
pub(crate) struct ArchiveWrite {
    pub(super) id: SongId,
    pub(super) committed: Arc<AtomicBool>,
}

/// Moves the latest live snapshot into Recently Deleted in one atomic write, then updates the
/// library and sheet.
pub(super) fn archive_song(s: &mut AppState, tx: &mut Tx, id: SongId) {
    if s.library.archive_write.is_some() || !s.library.songs.iter().any(|row| row.id == id) {
        return;
    }
    let live = s.doc.song_id() == Some(id);
    if (live || s.selection.song_id() == Some(id)) && !can_open_song(s, tx) {
        return;
    }
    if live {
        crate::ui::console::flush_pending(s, tx);
        if sheet::refresh(s) {
            save::mark_dirty(s, tx);
        }
    }
    let snapshot = s.doc.song.as_ref().filter(|song| song.id == id).cloned();
    let store = sheet::store(s);
    let at = format_timestamp(OffsetDateTime::now_utc());
    let write_at = at.clone();
    let committed = Arc::new(AtomicBool::new(false));
    s.library.archive_write = Some(ArchiveWrite {
        id,
        committed: committed.clone(),
    });
    tx.blur();
    let write = move || {
        let store = store.ok_or(StoreError::NoDataDir)?;
        let outcome = match snapshot {
            Some(mut song) => {
                song.archived_at = Some(write_at);
                store.save(&song)
            }
            None => store.archive(id, write_at),
        };
        committed.store(outcome.is_ok(), Ordering::Release);
        outcome
    };
    let Some(handle) = s.handle.clone() else {
        land_archive(s, tx, id, at, write());
        return;
    };
    if s.doc
        .enqueue(move || {
            let outcome = write();
            handle.update_if(move |s, tx| land_archive(s, tx, id, at, outcome));
        })
        .is_err()
    {
        s.library.archive_write = None;
        save::report_failure(s, "Could not start the document worker.", Some(tx));
    }
}

fn land_archive(
    s: &mut AppState,
    tx: &mut Tx,
    id: SongId,
    at: String,
    outcome: Result<(), StoreError>,
) -> bool {
    if s.library.archive_write.as_ref().map(|write| write.id) != Some(id) {
        return false;
    }
    s.library.archive_write = None;
    if let Err(error) = outcome {
        if s.doc.song_id() == Some(id) {
            save::mark_dirty(s, tx);
        }
        save::report_failure(s, error, Some(tx));
        return true;
    }
    // The deleted snapshot carries the same text a failed autosave could not write, so a
    // successful retry supersedes that error the way a later successful save does.
    if s.error
        .as_ref()
        .is_some_and(|error| error.kind == ErrorKind::Store)
    {
        s.error = None;
    }
    let deleted = s.library.songs.iter().find(|row| row.id == id).cloned();
    s.library.songs.retain(|row| row.id != id);
    if let Some(mut row) = deleted {
        row.archived_at = Some(at);
        s.library.recently_deleted.insert(0, row);
    }
    if s.library.renaming == Some(id) {
        super::cancel_rename(s, tx);
    }
    if s.doc.pending_song == Some(id) {
        s.doc.pending_song = None;
    }
    if s.selection.song_id() == Some(id) {
        // A pending selection can still be showing its outgoing song.
        if s.doc.song_id() != Some(id) {
            save::flush(s, tx);
        }
        sheet::clear(s, tx);
        s.selection = Selection::None;
    } else if s.doc.song_id() == Some(id) {
        // A newer selection is loading. Retire this editor without disturbing the next one.
        sheet::clear(s, tx);
    }
    true
}

/// Restore one song from Recently Deleted and put its row back in the library.
pub fn restore_deleted(s: &mut AppState, tx: &mut Tx, id: SongId) {
    if s.library.recovery_write.is_some()
        || !s.library.recently_deleted.iter().any(|row| row.id == id)
    {
        return;
    }
    let Some(store) = sheet::store(s) else {
        save::report_failure(s, StoreError::NoDataDir, Some(tx));
        return;
    };
    s.library.recovery_write = Some(RecoveryWrite::Restore(id));
    let work = move || store.restore(id);
    let Some(handle) = s.handle.clone() else {
        let outcome = work();
        land_restore(s, tx, id, outcome);
        return;
    };
    if s.doc
        .enqueue(move || {
            let outcome = work();
            handle.update_if(move |s, tx| land_restore(s, tx, id, outcome));
        })
        .is_err()
    {
        s.library.recovery_write = None;
        save::report_failure(s, "Could not start the document worker.", Some(tx));
    }
}

fn land_restore(
    s: &mut AppState,
    tx: &mut Tx,
    id: SongId,
    outcome: Result<SongSummary, StoreError>,
) -> bool {
    if s.library.recovery_write != Some(RecoveryWrite::Restore(id)) {
        return false;
    }
    s.library.recovery_write = None;
    let mut row = match outcome {
        Ok(row) => row,
        Err(error) => {
            save::report_failure(s, error, Some(tx));
            return true;
        }
    };
    row.archived_at = None;
    s.library.recently_deleted.retain(|row| row.id != id);
    if !s.library.songs.iter().any(|row| row.id == id) {
        let index = s
            .library
            .songs
            .partition_point(|active| active_key(active) >= active_key(&row));
        s.library.songs.insert(index, row.clone());
    }
    if s.error
        .as_ref()
        .is_some_and(|error| error.kind == ErrorKind::Store)
    {
        s.error = None;
    }
    s.overlays.toast(format!("Restored “{}”", row.name));
    true
}

/// Permanently remove every song in Recently Deleted.
pub fn empty_recently_deleted(s: &mut AppState, tx: &mut Tx) {
    if s.library.recovery_write.is_some() || s.library.recently_deleted.is_empty() {
        return;
    }
    let Some(store) = sheet::store(s) else {
        save::report_failure(s, StoreError::NoDataDir, Some(tx));
        return;
    };
    s.library.recovery_write = Some(RecoveryWrite::Empty);
    let work = move || store.empty_recently_deleted();
    let Some(handle) = s.handle.clone() else {
        let outcome = work();
        land_empty(s, tx, outcome);
        return;
    };
    if s.doc
        .enqueue(move || {
            let outcome = work();
            handle.update_if(move |s, tx| land_empty(s, tx, outcome));
        })
        .is_err()
    {
        s.library.recovery_write = None;
        save::report_failure(s, "Could not start the document worker.", Some(tx));
    }
}

fn land_empty(s: &mut AppState, tx: &mut Tx, outcome: Result<PurgeReport, StoreError>) -> bool {
    if s.library.recovery_write != Some(RecoveryWrite::Empty) {
        return false;
    }
    s.library.recovery_write = None;
    let report = match outcome {
        Ok(report) => report,
        Err(error) => {
            save::report_failure(s, error, Some(tx));
            return true;
        }
    };
    for id in &report.deleted {
        s.library.recently_deleted.retain(|row| row.id != *id);
    }
    if report.problems.is_empty() {
        if s.error
            .as_ref()
            .is_some_and(|error| error.kind == ErrorKind::Store)
        {
            s.error = None;
        }
        s.overlays.toast("Recently Deleted emptied");
    } else {
        save::report_failure(s, report.problems.join("; "), Some(tx));
    }
    true
}

fn active_key(row: &SongSummary) -> i128 {
    parse_timestamp(&row.created_at)
        .map(|at| at.unix_timestamp_nanos())
        .unwrap_or(i128::MIN)
}
