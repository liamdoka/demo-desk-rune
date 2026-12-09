//! A library row is removed only after the document queue commits its archived snapshot.

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use rune::Tx;
use time::OffsetDateTime;

use super::{can_open_song, selected_song};
use crate::app::{AppState, ErrorKind, Selection};
use crate::domain::{SongId, format_timestamp};
use crate::store::StoreError;
use crate::ui::{save, sheet};

/// The worker records success before it hands the result back to the UI. Saves queued behind
/// the archive use this receipt even if the archive's UI callback has not run yet.
pub(crate) struct ArchiveWrite {
    pub(super) id: SongId,
    pub(super) committed: Arc<AtomicBool>,
}

/// Archives the latest live snapshot in one atomic write, then updates the library and sheet.
pub(super) fn archive_song(s: &mut AppState, tx: &mut Tx, id: SongId) {
    if s.library.archive_write.is_some() || !s.library.songs.iter().any(|row| row.id == id) {
        return;
    }
    let live = s.doc.song_id() == Some(id);
    if (live || selected_song(s) == Some(id)) && !can_open_song(s, tx) {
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
                song.archived_at = Some(at);
                store.save(&song)
            }
            None => store.archive(id, at),
        };
        committed.store(outcome.is_ok(), Ordering::Release);
        outcome
    };
    let Some(handle) = s.handle.clone() else {
        land_archive(s, tx, id, write());
        return;
    };
    if s.doc
        .enqueue(move || {
            let outcome = write();
            handle.update_if(move |s, tx| land_archive(s, tx, id, outcome));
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
    // The archived snapshot carries the same text a failed autosave could not write, so a
    // successful retry supersedes that error the way a later successful save does.
    if s.error
        .as_ref()
        .is_some_and(|error| error.kind == ErrorKind::Store)
    {
        s.error = None;
    }
    s.library.songs.retain(|row| row.id != id);
    s.library.archived += 1;
    if s.library.renaming == Some(id) {
        super::cancel_rename(s, tx);
    }
    if s.doc.pending_song == Some(id) {
        s.doc.pending_song = None;
    }
    if selected_song(s) == Some(id) {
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
