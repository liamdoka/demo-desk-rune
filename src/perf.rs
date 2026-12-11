//! Performance measurements for `docs/perf.md`.
//!
//! The measured tests are `#[ignore]` so the normal suite stays fast and stable; run them with:
//!
//! ```sh
//! cargo test --release -- --ignored --nocapture perf
//! ```
//!
//! The idle test is *not* ignored: "poll returns false and arms no wake when nothing is happening"
//! is a contract (engineering standard 40), not a budget.

#[cfg(test)]
mod tests {
    use std::time::Instant;

    use rune::{AppSpec, Env, Key, KeyEvent, Mods, Runtime};

    use crate::app::{AppState, Selection};
    use crate::store::SongSummary;
    use crate::ui::library::Library;
    use crate::ui::sheet::SheetDoc;

    fn runtime(state: AppState) -> Runtime<AppState> {
        let mut rt = Runtime::new(
            state,
            crate::ui::shell::view,
            (1180.0, 760.0),
            Env {
                system_dark: true,
                scale: 2.0,
            },
        );
        rt.frame(0.0);
        rt
    }

    fn sheet_state() -> AppState {
        let song = crate::domain::fixtures::long_song();
        let mut doc = SheetDoc::default();
        doc.open(song.clone());
        AppState {
            selection: Selection::Song(song.id),
            doc,
            ..AppState::default()
        }
    }

    fn focus_lyrics(rt: &mut Runtime<AppState>) {
        rt.update(|s, tx| {
            s.chords.selected = None;
            tx.focus("lyrics", false);
        });
        rt.frame(0.0);
    }

    fn type_char(rt: &mut Runtime<AppState>, text: &str) {
        rt.key(KeyEvent {
            key: Key::Text(text.to_string()),
            mods: Mods::default(),
        });
        rt.frame(0.001);
    }

    #[test]
    #[ignore = "measurement; run with --release --ignored --nocapture"]
    fn typing_latency_on_a_2000_line_sheet() {
        let mut rt = runtime(sheet_state());
        focus_lyrics(&mut rt);
        rt.update(|s, _| s.doc.edit.set_caret(0));
        rt.frame(0.0);

        // Warm the glyph cache, then time 40 keystroke + repaint pairs.
        for _ in 0..5 {
            type_char(&mut rt, "w");
        }
        let mut samples = Vec::with_capacity(40);
        for _ in 0..40 {
            let start = Instant::now();
            type_char(&mut rt, "o");
            samples.push(start.elapsed().as_secs_f64() * 1000.0);
        }
        samples.sort_by(f64::total_cmp);
        let mean: f64 = samples.iter().sum::<f64>() / samples.len() as f64;
        let p95 = samples[(samples.len() as f64 * 0.95) as usize];
        eprintln!(
            "perf typing 2000 lines: mean {mean:.2} ms, p95 {p95:.2} ms, max {:.2} ms",
            samples.last().copied().unwrap_or_default()
        );
        assert!(mean < 120.0, "typing is far outside budget: {mean:.1} ms");
    }

    #[test]
    #[ignore = "measurement; run with --release --ignored --nocapture"]
    fn typing_latency_on_the_shipped_four_section_sheet() {
        let song = crate::domain::fixtures::small_song();
        let mut doc = SheetDoc::default();
        doc.open(song.clone());
        let mut rt = runtime(AppState {
            selection: Selection::Song(song.id),
            doc,
            ..AppState::default()
        });
        focus_lyrics(&mut rt);
        rt.update(|s, _| s.doc.edit.set_caret(0));
        rt.frame(0.0);
        for _ in 0..5 {
            type_char(&mut rt, "w");
        }
        let mut samples = Vec::with_capacity(40);
        for _ in 0..40 {
            let start = Instant::now();
            type_char(&mut rt, "o");
            samples.push(start.elapsed().as_secs_f64() * 1000.0);
        }
        samples.sort_by(f64::total_cmp);
        let mean: f64 = samples.iter().sum::<f64>() / samples.len() as f64;
        let p95 = samples[(samples.len() as f64 * 0.95) as usize];
        eprintln!("perf typing shipped sheet (6 lines): mean {mean:.2} ms, p95 {p95:.2} ms");
        assert!(
            mean < 40.0,
            "normal-sheet typing is out of budget: {mean:.1} ms"
        );
    }

    #[test]
    #[ignore = "measurement; run with --release --ignored --nocapture"]
    fn one_megabyte_paste_on_a_2000_line_sheet() {
        let mut rt = runtime(sheet_state());
        focus_lyrics(&mut rt);
        let chunk = "paste ".repeat(200_000);
        assert!(chunk.len() >= 1_000_000);

        let start = Instant::now();
        rt.update(|s, tx| {
            s.doc.edit.set_caret(0);
            s.doc.edit.insert(&chunk);
            crate::ui::sheet::on_edit(s, tx);
        });
        let edit = start.elapsed().as_secs_f64() * 1000.0;
        let start = Instant::now();
        rt.frame(0.0);
        let frame = start.elapsed().as_secs_f64() * 1000.0;
        eprintln!(
            "perf 1 MB paste: model + rebase {edit:.2} ms, first frame {frame:.2} ms, bytes {}",
            chunk.len()
        );
        assert!(edit + frame < 5_000.0, "a 1 MB paste must not hang the UI");
    }

    #[test]
    #[ignore = "measurement; run with --release --ignored --nocapture"]
    fn cold_start_with_a_fifty_song_library() {
        let song = crate::domain::fixtures::small_song();
        let rows: Vec<SongSummary> = (0..50)
            .map(|index| SongSummary {
                id: uuid::Uuid::from_u128(0x1500 + index),
                name: format!("Draft {index}"),
                artist: None,
                created_at: "2026-11-01T00:00:00Z".to_string(),
                archived_at: None,
                section_count: 3,
                take_count: 1,
            })
            .collect();
        let mut doc = SheetDoc::default();
        doc.open(song.clone());
        let state = AppState {
            selection: Selection::Song(song.id),
            library: Library {
                songs: rows,
                loaded: true,
                ..Library::default()
            },
            doc,
            ..AppState::default()
        };

        let start = Instant::now();
        let mut rt = runtime(state);
        rt.frame(0.0);
        let elapsed = start.elapsed().as_secs_f64() * 1000.0;
        eprintln!("perf cold start, 50 songs in the sidebar: {elapsed:.2} ms to a painted frame");
        assert!(elapsed < 2_000.0, "cold start is far outside budget");
    }

    #[test]
    fn idle_poll_returns_false_and_arms_no_wake() {
        let spec = AppSpec::<AppState> {
            poll: Some(crate::poll),
            ..AppSpec::new(
                "Demo Desk",
                (1180.0, 760.0),
                AppState::default,
                crate::ui::shell::view,
            )
        };
        let mut rt = rune::App::new(spec).headless_runtime(
            (1180.0, 760.0),
            Env {
                system_dark: true,
                scale: 2.0,
            },
        );
        rt.frame(0.0);

        let mut changed = true;
        rt.update(|s, tx| {
            changed = crate::ui::save::poll(s, tx);
            changed |= crate::ui::console::app_poll(s, 0.0, tx);
        });
        rt.frame(0.0);
        assert!(!changed, "an idle app reports no visible change");
        assert!(
            rt.wake_deadline().is_none(),
            "nothing is waiting, so no wake is armed"
        );
    }
}
