//! Debounced saves for the current song.
//!
//! Explicit states, a one-second debounce on the frame clock, and completions fenced by an
//! attempt number. A dirty document is handed to a worker through the sheet's document queue
//! and lands through [`rune::AppHandle::update_if`].
//!
//! ```text
//! edit ──▶ Dirty { since, attempt } ──(poll: clock ≥ since + 1 s)──▶ Writing { attempt }
//!                                                                       │
//!                                       update_if(attempt) ────────────┘
//! ```
//!
//! An edit while a write is queued moves the machine to `Dirty` with a higher attempt. Only the
//! completion of the current attempt can clear the machine, so a late completion cannot clear a
//! newer dirty flag.
//!
//! The document queue writes snapshots in order, including snapshots of songs no longer open.
//! The blocking lifecycle flush waits at the tail of that same queue.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, mpsc};
use std::time::Duration;

use rune::{CloseResponse, Tx, WakeKey};

use crate::app::{AppError, AppState, ErrorKind, Selection};
use crate::domain::Song;
use crate::store::{Prefs, Store, StoreError};
use crate::ui::sheet;

/// A dirty document is written after this much quiet.
pub const DEBOUNCE: Duration = Duration::from_secs(1);

/// The keyed wake that fires the debounce. One autosave per app, so one key.
pub const WAKE: WakeKey = WakeKey::new(0x5154_5341_5645);

/// The autosave state. `since` is [`Tx::clock`] at the newest edit, so the debounce follows the
/// frame clock (virtual time in headless runs and tests).
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub enum SaveMachine {
    /// Nothing to write.
    #[default]
    Idle,
    /// The document changed at `since`; attempt `attempt` is the newest edit generation.
    Dirty { since: f64, attempt: u64 },
    /// Attempt `attempt` is being written by a worker.
    Writing { attempt: u64 },
}

impl SaveMachine {
    /// Whether a document change is waiting or in flight.
    #[cfg(test)]
    pub fn is_busy(&self) -> bool {
        !matches!(self, SaveMachine::Idle)
    }

    /// The newest edit generation, for diagnostics and tests.
    #[cfg(test)]
    pub fn attempt(&self) -> Option<u64> {
        match self {
            SaveMachine::Idle => None,
            SaveMachine::Dirty { attempt, .. } | SaveMachine::Writing { attempt } => Some(*attempt),
        }
    }
}

/// Marks the document dirty and arms the debounce. Called from `on_input_change` (and by [`flush`]
/// when it finds text the song never saw).
pub fn mark_dirty(s: &mut AppState, tx: &mut Tx) {
    s.doc.next_attempt = s.doc.next_attempt.wrapping_add(1);
    s.save = SaveMachine::Dirty {
        since: tx.clock(),
        attempt: s.doc.next_attempt,
    };
    tx.wake_after_key(WAKE, DEBOUNCE);
}

/// The [`AppSpec::poll`](rune::AppSpec) hook. Writes once the newest edit has been quiet for
/// [`DEBOUNCE`]; returns whether state the view reads changed.
///
/// `now` is ignored: [`Tx::clock`] is the same value and keeps the contract's `poll(s, tx)`.
pub fn app_poll(s: &mut AppState, _now: f64, tx: &mut Tx) -> bool {
    poll(s, tx)
}

/// [`app_poll`] without the frame-clock argument.
pub fn poll(s: &mut AppState, tx: &mut Tx) -> bool {
    let SaveMachine::Dirty { since, attempt } = s.save else {
        return false;
    };
    let remaining = since + DEBOUNCE.as_secs_f64() - tx.clock();
    if remaining > 0.0 {
        // Re-arm with the remaining time: every frame replaces this key's deadline rather than
        // stacking one wake per keystroke.
        tx.wake_after_key(WAKE, Duration::from_secs_f64(remaining));
        return false;
    }
    tx.cancel_wake(WAKE);
    start_write(s, attempt, tx);
    true
}

/// Writes any dirty document now. Wire it to: field blur, song switch, section add/rename/delete
/// (before the mutation), ⌘S, and a `Tx`-carrying close request.
pub fn flush(s: &mut AppState, tx: &mut Tx) {
    // A take can have just stopped, before the console's next poll marks the document dirty.
    crate::ui::console::flush_pending(s, tx);
    if sheet::refresh(s) {
        mark_dirty(s, tx);
    }
    let SaveMachine::Dirty { attempt, .. } = s.save else {
        tx.cancel_wake(WAKE);
        return;
    };
    tx.cancel_wake(WAKE);
    start_write(s, attempt, tx);
}

/// Writes the current document synchronously, for lifecycle hooks where the process may exit
/// before a worker lands. Wire it to `App::on_close`/`App::on_quit` (or use [`on_close`] and
/// [`on_quit`], which are those hooks).
///
/// It always writes a loaded song — even one the machine thinks is clean — so quit cannot lose a
/// change that never reached `on_input_change`. With an empty sheet it still drains the queue:
/// there may be an outgoing song's write or archive waiting to reach disk.
pub fn flush_blocking(s: &mut AppState) {
    sheet::refresh(s);
    let snapshot = s.doc.song.clone().map(|song| {
        let archive = s.library.archive_receipt(song.id);
        (sheet::store(s), song, archive)
    });
    let write = move || {
        let (store, song, archive) = snapshot?;
        write_snapshot(store, song, archive)
    };
    let outcome = if s.doc.worker.is_some() {
        let (done, result) = mpsc::sync_channel(1);
        if let Err(work) = s.doc.enqueue(move || {
            let _ = done.send(write());
        }) {
            work();
        }
        match result.recv() {
            Ok(outcome) => outcome,
            Err(error) => {
                s.save = SaveMachine::Idle;
                s.error = Some(AppError {
                    kind: ErrorKind::Store,
                    detail: format!("Document worker stopped before flushing: {error}"),
                });
                return;
            }
        }
    } else {
        write()
    };
    let Some(outcome) = outcome else {
        return;
    };
    s.doc.next_attempt = s.doc.next_attempt.wrapping_add(1);
    let attempt = s.doc.next_attempt;
    s.save = SaveMachine::Writing { attempt };
    land(s, attempt, outcome, None);
}

/// `App::on_close`: every close path flushes before the window goes away.
pub fn on_close(s: &mut AppState, tx: &mut Tx) {
    super::console::cancel_countdown(s, tx);
    remember_selection(s);
    flush_blocking(s);
}

/// `App::on_quit`: the process may end once the hook returns, so this one is synchronous.
pub fn on_quit(s: &mut AppState, tx: &mut Tx) {
    super::console::cancel_countdown(s, tx);
    remember_selection(s);
    flush_blocking(s);
}

/// `App::on_close_request`: flush, then let the window close.
pub fn on_close_request(s: &mut AppState, tx: &mut Tx) -> CloseResponse {
    super::console::cancel_countdown(s, tx);
    remember_selection(s);
    flush_blocking(s);
    CloseResponse::Close
}

/// `App::on_power`: a sleeping machine can be killed, so save before it goes down.
pub fn on_power(s: &mut AppState, event: rune::PowerEvent, tx: &mut Tx) {
    if matches!(event, rune::PowerEvent::WillSleep) {
        super::console::cancel_countdown(s, tx);
        remember_selection(s);
        flush_blocking(s);
    }
}

/// Remember the selection and Focus Mode for the next launch (`Library`'s scan restores them).
///
/// Runs only in a real app (`handle` is injected): a headless test without one must never write
/// the user's preferences file.
fn remember_selection(s: &AppState) {
    if s.handle.is_none() {
        return;
    }
    let mut prefs = Prefs::open();
    match s.selection {
        Selection::Song(id) => {
            let _ = prefs.set_last_song(Some(id));
            let _ = prefs.set_last_section(None);
        }
        Selection::Section { song, section } => {
            let _ = prefs.set_last_song(Some(song));
            let _ = prefs.set_last_section(Some(section));
        }
        Selection::None => {
            let _ = prefs.set_last_song(None);
            let _ = prefs.set_last_section(None);
        }
    }
    let _ = prefs.set_focus_mode(s.focus_mode);
}

/// Hands attempt `attempt` to a worker (or writes it inline when there is no worker queue).
///
/// The production app always has a handle — it is injected in `main` — so handlers never touch
/// the disk. A headless runtime without one (unit tests, scenes) runs the same write inline so the
/// machine still settles.
fn start_write(s: &mut AppState, attempt: u64, tx: &mut Tx) {
    let Some(song) = s.doc.song.clone() else {
        s.save = SaveMachine::Idle;
        return;
    };
    let store = sheet::store(s);
    if store.is_none() {
        s.save = SaveMachine::Idle;
        report_failure(s, StoreError::NoDataDir, Some(tx));
        return;
    }
    s.save = SaveMachine::Writing { attempt };

    let archive = s.library.archive_receipt(song.id);
    let write = move || write_snapshot(store, song, archive);
    let Some(handle) = s.handle.clone() else {
        if let Some(outcome) = write() {
            land(s, attempt, outcome, Some(tx));
        }
        return;
    };

    if let Err(work) = s.doc.enqueue(move || {
        if let Some(outcome) = write() {
            handle.update_if(move |s, tx| land(s, attempt, outcome, Some(tx)));
        }
    }) {
        work();
    }
}

/// A save queued behind an archive is still needed if the archive fails. On success it must
/// never replace the archived snapshot with a draft whose `archived_at` is unset.
fn write_snapshot(
    store: Option<Store>,
    song: Song,
    archive: Option<Arc<AtomicBool>>,
) -> Option<Result<(), StoreError>> {
    if archive.is_some_and(|receipt| receipt.load(Ordering::Acquire)) {
        return None;
    }
    Some(
        store
            .ok_or(StoreError::NoDataDir)
            .and_then(|store| store.save(&song)),
    )
}

/// Lands a finished write. Stale completions can report failures without changing save state.
fn land(
    s: &mut AppState,
    attempt: u64,
    outcome: Result<(), StoreError>,
    tx: Option<&mut Tx>,
) -> bool {
    let current = matches!(s.save, SaveMachine::Writing { attempt: current } if current == attempt);
    if current {
        s.save = SaveMachine::Idle;
    }
    match outcome {
        Ok(()) if current => {
            s.doc.writes = s.doc.writes.wrapping_add(1);
            if s.error
                .as_ref()
                .is_some_and(|error| error.kind == ErrorKind::Store)
            {
                s.error = None;
            }
            true
        }
        Ok(()) => false,
        Err(error) => {
            report_failure(s, error, tx);
            true
        }
    }
}

pub(crate) fn report_failure(s: &mut AppState, error: impl std::fmt::Display, tx: Option<&mut Tx>) {
    s.error = Some(AppError {
        kind: ErrorKind::Store,
        detail: error.to_string(),
    });
    if let Some(tx) = tx {
        tx.announce(
            crate::copy::ANNOUNCE_SAVE_FAILED,
            rune::LiveRegion::Assertive,
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn save_machine_defaults_to_idle_and_reports_its_attempt() {
        let idle = SaveMachine::default();
        assert_eq!(idle, SaveMachine::Idle);
        assert!(!idle.is_busy());
        assert_eq!(idle.attempt(), None);

        let dirty = SaveMachine::Dirty {
            since: 1.5,
            attempt: 4,
        };
        assert!(dirty.is_busy());
        assert_eq!(dirty.attempt(), Some(4));
        assert_eq!(
            SaveMachine::Writing { attempt: 4 }.attempt(),
            Some(4),
            "a write keeps the edit generation it snapshotted"
        );
    }
}
