//! The launch worker: one-time import, housekeeping, scan, and their reports.
//!
//! The sidebar becomes useful only after this pipeline finishes, but none of its stages may hide
//! a failure: each result lands in [`Library::launch`] and any failure is surfaced as a sidebar
//! callout with a Retry action. A retry is safe because the import skips documents already on
//! disk and never overwrites an existing `song.json`.

use rune::Tx;
use time::OffsetDateTime;

use crate::app::{AppState, Selection};
use crate::copy;
use crate::domain::{SectionId, SongId, parse_timestamp};
use crate::store::{ScanReport, Store, StoreError};
use crate::ui::sheet;

use super::{LaunchHealth, capture_blocks_navigation};

/// What the last launch attempt found. Reports stay in state after the callout is dismissed so a
/// later retry or diagnostic can see them.
#[derive(Clone, Debug, Default)]
struct LaunchOutcome {
    health: LaunchHealth,
    scan: Option<ScanReport>,
    last_song: Option<SongId>,
    last_section: Option<SectionId>,
    restore_focus: bool,
}

/// Starts the launch scan once: idempotent, worker-only filesystem work, landed through
/// `update_if` behind a generation fence.
///
/// Call it from `AppSpec::poll`; it returns whether it started a scan (so `poll` can report a
/// visible change). No handle (tests, scenes) is a cheap no-op.
pub(super) fn ensure_loaded(s: &mut AppState, _tx: &mut Tx) -> bool {
    if s.library.loaded || s.library.scanning {
        return false;
    }
    let Some(handle) = s.handle.clone() else {
        return false;
    };
    let store = sheet::store(s);

    s.library.scanning = true;
    s.library.generation = s.library.generation.wrapping_add(1);
    let generation = s.library.generation;

    let spawned = rune::task::spawn("library-scan", move || {
        // Preferences are read on the worker with the rest of the launch work; no disk work is
        // allowed in `poll`.
        let prefs = crate::store::Prefs::open();
        let outcome = inspect(
            store,
            prefs.last_song(),
            prefs.last_section(),
            prefs.focus_mode(),
        );
        handle.update_if(move |s: &mut AppState, tx: &mut Tx| land(s, tx, generation, outcome));
    });

    if spawned.is_err() {
        // The thread pool refused the job; retry on a later poll rather than hanging "loading".
        s.library.scanning = false;
        return false;
    }
    true
}

/// Re-runs the launch pipeline after a visible failure. The import is idempotent and skips
/// documents already on disk, so pressing Retry never rewrites an existing song.
pub(super) fn retry_launch(s: &mut AppState, tx: &mut Tx) {
    if s.handle.is_none() {
        return;
    }
    // Clear the callout immediately; the new outcome replaces it when the scan lands. The rows
    // stay visible while the retry runs.
    s.library.launch = LaunchHealth::default();
    s.library.loaded = false;
    s.library.scanning = false;
    ensure_loaded(s, tx);
}

fn inspect(
    store: Option<Store>,
    last_song: Option<SongId>,
    last_section: Option<SectionId>,
    restore_focus: bool,
) -> LaunchOutcome {
    let mut outcome = LaunchOutcome {
        last_song,
        last_section,
        restore_focus,
        ..LaunchOutcome::default()
    };
    let Some(store) = store else {
        outcome.health.error = Some(StoreError::NoDataDir.to_string());
        return outcome;
    };

    // A failed import leaves the source and backup untouched and the marker absent. The scan
    // still runs so songs imported by an earlier attempt stay visible.
    match store.migrate() {
        Ok(report) => outcome.health.migration = Some(report),
        Err(error) => outcome.health.migration_error = Some(error.to_string()),
    }

    // Housekeeping is best-effort; its problems are reported but never stop the library.
    outcome.health.sweep = Some(store.sweep());

    match store.scan_report() {
        Ok(report) => {
            // A document the tolerant scan refused (corrupt, future schema) stays out of the
            // projection and is surfaced with the other launch problems.
            outcome.health.skipped = report.skipped.clone();
            outcome.scan = Some(report);
        }
        Err(error) => outcome.health.error = Some(error.to_string()),
    }
    outcome
}

fn land(s: &mut AppState, tx: &mut Tx, generation: u64, outcome: LaunchOutcome) -> bool {
    // A later scan superseded this one: never clobber newer projection state.
    if s.library.generation != generation || !s.library.scanning {
        return false;
    }
    s.library.scanning = false;
    s.library.loaded = true;
    s.library.launch = outcome.health;

    if let Some(report) = outcome.scan {
        let (mut deleted, active): (Vec<_>, Vec<_>) =
            report.songs.into_iter().partition(|row| row.is_archived());
        deleted.sort_by(|left, right| {
            deleted_key(right)
                .cmp(&deleted_key(left))
                .then_with(|| left.id.cmp(&right.id))
        });
        s.library.recently_deleted = deleted;
        s.library.songs = active;
        s.library.now = OffsetDateTime::now_utc();
        // Relaunch restores the song (and section) selected at quit.
        if s.selection == Selection::None
            && !capture_blocks_navigation(s)
            && let Some(id) = outcome.last_song
            && s.library.songs.iter().any(|row| row.id == id)
        {
            s.selection = match outcome.last_section {
                Some(section) => Selection::Section { song: id, section },
                None => Selection::Song(id),
            };
            sheet::load(s, tx, id);
        }

        if outcome.restore_focus {
            let _ = crate::ui::shell::set_focus_mode(s, true);
        }
    }

    if s.library.songs.is_empty() && failure(&s.library.launch).is_none() {
        tx.announce(copy::ANNOUNCE_LIBRARY_EMPTY, rune::LiveRegion::Polite);
    }
    true
}

/// Recently Deleted reads newest deletion first; an unparseable stamp sorts last, stably by id.
fn deleted_key(row: &crate::store::SongSummary) -> i128 {
    row.archived_at
        .as_deref()
        .and_then(parse_timestamp)
        .map(|at| at.unix_timestamp_nanos())
        .unwrap_or(i128::MIN)
}

/// A user-facing summary of every launch problem, or `None` when the launch was clean.
pub(super) fn failure(health: &LaunchHealth) -> Option<String> {
    let mut parts = Vec::new();
    if let Some(error) = &health.error {
        parts.push(error.clone());
    }
    if let Some(error) = &health.migration_error {
        parts.push(format!("Couldn't import the old library: {error}"));
    }
    if health.error.is_none()
        && let Some(sweep) = &health.sweep
        && !sweep.problems.is_empty()
    {
        for problem in sweep.problems.iter().take(3) {
            parts.push(format!("Launch cleanup: {problem}"));
        }
        if sweep.problems.len() > 3 {
            parts.push(format!(
                "…and {} more cleanup problems.",
                sweep.problems.len() - 3
            ));
        }
    }
    if !health.skipped.is_empty() {
        let mut detail = format!(
            "Couldn't open {} song{}.",
            health.skipped.len(),
            if health.skipped.len() == 1 { "" } else { "s" }
        );
        for problem in health.skipped.iter().take(3) {
            detail.push('\n');
            detail.push_str(&format!("{}: {}", problem.path.display(), problem.reason));
        }
        if health.skipped.len() > 3 {
            detail.push_str(&format!("\n…and {} more.", health.skipped.len() - 3));
        }
        parts.push(detail);
    }
    (!parts.is_empty()).then(|| parts.join("\n"))
}

#[cfg(test)]
#[path = "launch_tests.rs"]
mod tests;
