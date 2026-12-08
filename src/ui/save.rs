//! Autosave machine. U10 owns this.
//!
//! Explicit states, a one-second debounce on the frame clock, latest-wins writes fenced by an
//! attempt number, and the flush points the orchestrator wires. No filesystem work runs in a
//! handler, `view` or `poll`: a dirty document is handed to a worker through
//! [`rune::task::spawn`] and lands through [`rune::AppHandle::update_if`].
//!
//! ```text
//! edit ──▶ Dirty { since, attempt } ──(poll: clock ≥ since + 1 s)──▶ Writing { attempt }
//!                                                                       │
//!                                       update_if(attempt) ────────────┘
//! ```
//!
//! **Latest wins.** `Writing` gates a second spawn, so at most one write is in flight. An edit
//! while it runs moves the machine to `Dirty` with a higher attempt; the stale write's landing
//! finds `Writing { other }` and changes nothing, so it cannot clear the newer dirty flag. The
//! next `poll` (the landing always triggers one) writes the newer snapshot.
//!
//! **Ordering.** Writes serialise on [`SheetDoc::write_lock`](crate::ui::sheet::SheetDoc), so the
//! blocking flush at close/quit waits out an in-flight write instead of being overtaken by it.

use std::sync::Mutex;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Duration;

use rune::{CloseResponse, Tx, WakeKey, task};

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
    pub fn is_busy(&self) -> bool {
        !matches!(self, SaveMachine::Idle)
    }

    /// The newest edit generation, for diagnostics and tests.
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
    start_write(s, attempt, Some(tx));
    true
}

/// Writes any dirty document now. Wire it to: field blur, song switch, section add/rename/delete
/// (before the mutation), ⌘S, and a `Tx`-carrying close request.
pub fn flush(s: &mut AppState, tx: &mut Tx) {
    if sheet::refresh(s) {
        mark_dirty(s, tx);
    }
    let SaveMachine::Dirty { attempt, .. } = s.save else {
        tx.cancel_wake(WAKE);
        return;
    };
    tx.cancel_wake(WAKE);
    start_write(s, attempt, Some(tx));
}

/// Writes the current document synchronously, for lifecycle hooks where the process may exit
/// before a worker lands. Wire it to `App::on_close`/`App::on_quit` (or use [`on_close`] and
/// [`on_quit`], which are those hooks).
///
/// It always writes a loaded song — even one the machine thinks is clean — so quit cannot lose a
/// change that never reached `on_input_change`. The write serialises on the document's lock, so an
/// in-flight worker finishes first and cannot overwrite this newer snapshot.
pub fn flush_blocking(s: &mut AppState) {
    sheet::refresh(s);
    let Some(song) = s.doc.song.clone() else {
        return;
    };
    let Some(store) = sheet::store(s) else {
        s.error = Some(AppError {
            kind: ErrorKind::Store,
            detail: "no application support folder".to_string(),
        });
        return;
    };
    s.doc.next_attempt = s.doc.next_attempt.wrapping_add(1);
    let attempt = s.doc.next_attempt;
    s.save = SaveMachine::Writing { attempt };
    let lock = s.doc.write_lock.clone();
    let newest = s.doc.newest.clone();
    newest.store(attempt, Ordering::SeqCst);
    let outcome = write(&store, &song, &lock, &newest, attempt);
    land(s, attempt, outcome, None);
}

/// `App::on_close`: every close path flushes before the window goes away.
pub fn on_close(s: &mut AppState, _tx: &mut Tx) {
    remember_selection(s);
    flush_blocking(s);
}

/// `App::on_quit`: the process may end once the hook returns, so this one is synchronous.
pub fn on_quit(s: &mut AppState, _tx: &mut Tx) {
    remember_selection(s);
    flush_blocking(s);
}

/// `App::on_close_request`: flush, then let the window close.
pub fn on_close_request(s: &mut AppState, _tx: &mut Tx) -> CloseResponse {
    remember_selection(s);
    flush_blocking(s);
    CloseResponse::Close
}

/// `App::on_power`: a sleeping machine can be killed, so save before it goes down.
pub fn on_power(s: &mut AppState, event: rune::PowerEvent, _tx: &mut Tx) {
    if matches!(event, rune::PowerEvent::WillSleep) {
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
fn start_write(s: &mut AppState, attempt: u64, tx: Option<&mut Tx>) {
    let Some(song) = s.doc.song.clone() else {
        s.save = SaveMachine::Idle;
        return;
    };
    let Some(store) = sheet::store(s) else {
        s.save = SaveMachine::Idle;
        s.error = Some(AppError {
            kind: ErrorKind::Store,
            detail: "no application support folder".to_string(),
        });
        return;
    };
    let lock = s.doc.write_lock.clone();
    let newest = s.doc.newest.clone();
    newest.store(attempt, Ordering::SeqCst);
    s.save = SaveMachine::Writing { attempt };

    let Some(handle) = s.handle.clone() else {
        let outcome = write(&store, &song, &lock, &newest, attempt);
        land(s, attempt, outcome, tx);
        return;
    };

    // A refused thread is not a lost write: fall back to the same work inline.
    let fallback = (store.clone(), song.clone(), lock.clone(), newest.clone());
    let spawned = task::spawn("demo-desk-save", move || {
        let outcome = write(&store, &song, &lock, &newest, attempt);
        handle.update_if(move |s, tx| land(s, attempt, outcome, Some(tx)));
    });
    if spawned.is_err() {
        let (store, song, lock, newest) = fallback;
        let outcome = write(&store, &song, &lock, &newest, attempt);
        land(s, attempt, outcome, tx);
    }
}

/// One document write, serialised on the document's lock.
///
/// A snapshot older than [`SheetDoc::newest`](crate::ui::sheet::SheetDoc) is skipped, so a blocking
/// flush at quit that got the lock first is never overwritten by a queued worker.
fn write(
    store: &Store,
    song: &Song,
    lock: &Mutex<()>,
    newest: &AtomicU64,
    attempt: u64,
) -> Result<(), StoreError> {
    let _guard = lock.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
    if newest.load(Ordering::SeqCst) != attempt {
        return Ok(());
    }
    store.save(song)
}

/// Lands a finished write. A stale attempt (a newer edit owns the machine) changes nothing.
fn land(
    s: &mut AppState,
    attempt: u64,
    outcome: Result<(), StoreError>,
    tx: Option<&mut Tx>,
) -> bool {
    if !matches!(s.save, SaveMachine::Writing { attempt: current } if current == attempt) {
        return false;
    }
    s.save = SaveMachine::Idle;
    match outcome {
        Ok(()) => {
            s.doc.writes = s.doc.writes.wrapping_add(1);
            if s.error
                .as_ref()
                .is_some_and(|error| error.kind == ErrorKind::Store)
            {
                s.error = None;
            }
            true
        }
        Err(error) => {
            s.error = Some(AppError {
                kind: ErrorKind::Store,
                detail: error.to_string(),
            });
            // The banner is `role="alert"` already; the live region also covers a save that fails
            // while the sheet has focus and the banner is off screen.
            if let Some(tx) = tx {
                tx.announce(
                    crate::copy::ANNOUNCE_SAVE_FAILED,
                    rune::LiveRegion::Assertive,
                );
            }
            true
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::domain::fixtures;
    use crate::testsupport::TempRoot;

    #[test]
    fn a_superseded_snapshot_is_never_written() {
        let root = TempRoot::new("save-skip");
        let store = Store::with_root(root.path().join("Songs"));
        let song = fixtures::empty_song();
        let lock = Mutex::new(());
        let newest = AtomicU64::new(2);

        match write(&store, &song, &lock, &newest, 1) {
            Ok(()) => {}
            Err(error) => panic!("skip should not fail: {error}"),
        }
        assert!(
            !store.song_file(song.id).exists(),
            "an older snapshot must not land after a newer flush"
        );

        match write(&store, &song, &lock, &newest, 2) {
            Ok(()) => {}
            Err(error) => panic!("write: {error}"),
        }
        assert!(
            store.song_file(song.id).exists(),
            "the newest snapshot lands"
        );
    }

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
