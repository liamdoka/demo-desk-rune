//! Store behaviour, one test per promise.
//!
//! Every test writes into its own [`TempRoot`]; nothing touches the real Application Support
//! folder, and the real Trash is only reached through the deliberate deletion tests.

use std::fs;
use std::path::Path;

use time::{Duration, OffsetDateTime};
use uuid::Uuid;

use crate::domain::{Chord, SCHEMA, Song, SongId, Take, TakeId, format_timestamp};
use crate::testsupport::TempRoot;

use super::{Prefs, Store, StoreError, paths};

// --- helpers ----------------------------------------------------------------

fn ok<T>(result: Result<T, StoreError>) -> T {
    match result {
        Ok(value) => value,
        Err(err) => panic!("store error: {err}"),
    }
}

fn at(unix: i64) -> OffsetDateTime {
    OffsetDateTime::from_unix_timestamp(unix).unwrap_or(OffsetDateTime::UNIX_EPOCH)
}

fn uid(value: u128) -> Uuid {
    Uuid::from_u128(value)
}

fn store_for(temp: &TempRoot) -> Store {
    Store::with_root(temp.path().join("Songs"))
}

#[test]
fn open_is_unavailable_in_tests() {
    assert!(
        matches!(Store::open(), Err(StoreError::NoDataDir)),
        "tests must inject a TempRoot store; opening the real container is unavailable"
    );
}

fn write_file(path: &Path, bytes: &[u8]) {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent)
            .unwrap_or_else(|err| panic!("mkdir {}: {err}", parent.display()));
    }
    fs::write(path, bytes).unwrap_or_else(|err| panic!("write {}: {err}", path.display()));
}

fn read_file(path: &Path) -> Vec<u8> {
    fs::read(path).unwrap_or_else(|err| panic!("read {}: {err}", path.display()))
}

fn sample_song(id: SongId, name: &str, created: OffsetDateTime) -> Song {
    let mut song = Song::new(id, name, format_timestamp(created));
    if let Some(line) = song.lines.first_mut() {
        line.lyrics = "one two".to_string();
        line.chords = vec![Chord::new(4, "G")];
    }
    song
}

fn sample_take(id: TakeId, number: u16, file: &str) -> Take {
    Take {
        id,
        section: None,
        section_snapshot: "Verse 1".to_string(),
        name: None,
        number,
        created_at: format_timestamp(at(1_800_000_000)),
        file: file.to_string(),
        duration: 42.5,
        trim_start: 0.0,
        trim_end: 0.0,
        tags: Vec::new(),
    }
}

// --- documents --------------------------------------------------------------

#[test]
fn save_load_round_trip() {
    let temp = TempRoot::new("store-roundtrip");
    let store = store_for(&temp);
    let mut song = sample_song(uid(1), "Half Light", at(1_700_000_000));
    let take = sample_take(uid(900), 1, "Takes/Take_1_2026-11-30T12-16-07.m4a");
    song.takes.push(take);
    song.main_take = Some(uid(900));

    ok(store.create(&song));
    assert!(store.song_file(song.id).is_file());
    assert!(store.takes_dir(song.id).is_dir());

    let loaded = ok(store.load(song.id));
    assert_eq!(loaded, song);
    assert_eq!(loaded.lines[0].chords, vec![Chord::new(4, "G")]);
}

#[test]
fn create_is_idempotent_over_an_existing_audio_folder() {
    let temp = TempRoot::new("store-create");
    let store = store_for(&temp);
    let song = sample_song(uid(2), "Existing", at(1_700_000_000));
    // A folder may already hold audio before its document is written.
    write_file(&store.take_path(song.id, "Takes/Take_1.m4a"), b"audio");

    ok(store.create(&song));
    ok(store.create(&song));

    assert!(store.take_path(song.id, "Takes/Take_1.m4a").is_file());
    assert_eq!(ok(store.load(song.id)), song);
}

#[test]
fn write_atomic_survives_partial_write() {
    let temp = TempRoot::new("store-atomic");
    let store = store_for(&temp);
    let song = sample_song(uid(3), "Before", at(1_700_000_000));
    ok(store.create(&song));
    let path = store.song_file(song.id);
    let before = read_file(&path);

    // A crash between create and rename leaves a half-written temp beside the document.
    let leftover = path.with_file_name(format!(".song.json.{}.99.tmp", std::process::id()));
    write_file(&leftover, br#"{"schema":3,"id":"3"#);

    // The old document still wins, for load and for the scan.
    assert_eq!(ok(store.load(song.id)), song);
    assert_eq!(read_file(&path), before);
    assert_eq!(ok(store.scan()).len(), 1);

    // A real save replaces it atomically and leaves no temp of its own behind.
    let mut edited = song.clone();
    edited.name = "After".to_string();
    ok(store.save(&edited));
    assert_eq!(ok(store.load(song.id)).name, "After");

    let docs = fs::read_dir(store.song_dir(song.id))
        .map(|entries| {
            entries
                .flatten()
                .map(|entry| entry.file_name().to_string_lossy().into_owned())
                .collect::<Vec<_>>()
        })
        .unwrap_or_default();
    assert_eq!(docs.iter().filter(|name| name.contains(".tmp")).count(), 1);
    assert!(leftover.exists(), "sweep, not save, removes a foreign temp");
}

#[test]
fn scan_is_tolerant_of_a_corrupt_file() {
    let temp = TempRoot::new("store-scan");
    let store = store_for(&temp);
    ok(store.create(&sample_song(uid(11), "Older", at(1_700_000_000))));
    ok(store.create(&sample_song(uid(12), "Newer", at(1_760_000_000))));

    let corrupt = store.song_dir(uid(13));
    write_file(&corrupt.join(paths::SONG_FILE), b"{ this is not json");
    // A folder with audio but no document is an orphan; the sweep quarantines it.
    write_file(&store.take_path(uid(14), "Takes/orphan.m4a"), b"audio");
    // Not a song folder.
    write_file(&store.root().join("Backup").join("keep"), b"keep");

    let report = ok(store.scan_report());
    assert_eq!(report.songs.len(), 2);
    assert_eq!(report.songs[0].name, "Newer");
    assert_eq!(report.songs[1].name, "Older");
    assert_eq!(report.songs[0].section_count, 1);
    assert_eq!(report.skipped.len(), 2);
    assert!(
        report
            .skipped
            .iter()
            .any(|problem| problem.reason.contains("invalid document")),
        "{:?}",
        report.skipped
    );
    assert!(
        report
            .skipped
            .iter()
            .any(|problem| problem.reason.contains("orphan")),
        "{:?}",
        report.skipped
    );
    assert_eq!(ok(store.scan()).len(), 2);
}

#[test]
fn scan_of_a_missing_root_is_empty_not_an_error() {
    let temp = TempRoot::new("store-scan-missing");
    let store = store_for(&temp);
    assert!(ok(store.scan()).is_empty());
    assert_eq!(ok(store.scan_report()).skipped, Vec::new());
}

#[test]
fn future_schema_is_rejected_by_load_scan_and_sweep_without_rewriting() {
    let temp = TempRoot::new("store-future-schema");
    let store = store_for(&temp);
    let id = uid(15);
    let mut future = sample_song(id, "From the future", at(1_700_000_000));
    future.schema = SCHEMA + 1;
    let path = store.song_file(id);
    let bytes = serde_json::to_vec(&future).expect("encode future document");
    write_file(&path, &bytes);

    let error = store.load(id).expect_err("a future document must not load");
    assert!(
        matches!(
            error,
            StoreError::FutureSchema { found, supported, .. }
                if found == SCHEMA + 1 && supported == SCHEMA
        ),
        "{error:?}"
    );
    assert_eq!(read_file(&path), bytes, "load never rewrites the document");

    let report = ok(store.scan_report());
    assert!(report.songs.is_empty(), "{:?}", report.songs);
    assert!(
        report
            .skipped
            .iter()
            .any(|problem| problem.reason.contains("newer version of Demo Desk")),
        "{:?}",
        report.skipped
    );
    assert_eq!(read_file(&path), bytes, "scan never rewrites the document");

    let sweep = store.sweep_at(at(1_800_000_000));
    assert_eq!(sweep.songs_scanned, 0);
    assert!(
        sweep
            .problems
            .iter()
            .any(|problem| problem.contains("newer version of Demo Desk")),
        "{:?}",
        sweep.problems
    );
    assert_eq!(read_file(&path), bytes, "sweep never rewrites the document");
}

#[test]
fn v3_document_round_trips_through_the_store() {
    let temp = TempRoot::new("store-v2-roundtrip");
    let store = store_for(&temp);
    let mut song = sample_song(uid(91), "Current", at(1_700_000_000));
    song.artist = Some("The Lantern Choir".to_owned());
    song.transpose = -2;
    ok(store.create(&song));

    let raw: serde_json::Value =
        serde_json::from_slice(&read_file(&store.song_file(song.id))).expect("v3 json");
    assert_eq!(raw["schema"], 3);
    assert_eq!(raw["artist"], "The Lantern Choir");
    assert_eq!(raw["transpose"], -2);
    let lines = raw["lines"].as_array().expect("flat lines array");
    assert_eq!(lines.len(), 1);
    assert_eq!(lines[0]["section"]["kind"], "Verse");
    assert_eq!(lines[0]["lyrics"], "one two");
    assert_eq!(ok(store.load(song.id)), song);
    let scan = ok(store.scan_report());
    assert_eq!(
        scan.songs[0].artist.as_deref(),
        Some("The Lantern Choir"),
        "the library projection carries the credit"
    );
}

#[test]
fn schema_three_loads_a_transpose_offset_without_rewriting() {
    let temp = TempRoot::new("store-schema-three");
    let store = store_for(&temp);
    let id = uid(93);
    let mut song = sample_song(id, "Transposed", at(1_700_000_000));
    song.transpose = -2;
    let path = store.song_file(id);
    let bytes = serde_json::to_vec(&song).expect("encode schema-three document");
    write_file(&path, &bytes);

    let loaded = ok(store.load(id));
    assert_eq!(loaded.schema, SCHEMA);
    assert_eq!(loaded.transpose, -2);
    assert_eq!(
        read_file(&path),
        bytes,
        "reading never rewrites the document"
    );
}

#[test]
fn document_without_transpose_loads_at_zero_without_rewriting() {
    let temp = TempRoot::new("store-without-transpose");
    let store = store_for(&temp);
    let id = uid(94);
    let song = sample_song(id, "Hand-edited", at(1_700_000_000));
    let mut value = serde_json::to_value(&song).expect("encode document");
    let object = value.as_object_mut().expect("song object");
    object.remove("transpose");
    let bytes = serde_json::to_vec(&value).expect("encode document without transpose");
    let path = store.song_file(id);
    write_file(&path, &bytes);

    let loaded = ok(store.load(id));
    assert_eq!(loaded.schema, SCHEMA);
    assert_eq!(loaded.transpose, 0);
    assert_eq!(
        read_file(&path),
        bytes,
        "reading never rewrites the document"
    );
}

#[test]
fn document_without_lines_is_reported_corrupt_and_left_untouched() {
    let temp = TempRoot::new("store-no-lines");
    let store = store_for(&temp);
    let id = uid(95);
    let path = store.song_file(id);
    let bytes = br#"{"schema":3,"id":"00000000-0000-0000-0000-00000000005F","name":"No lines"}"#;
    write_file(&path, bytes);

    let error = store
        .load(id)
        .expect_err("a document without lines must not load");
    assert!(matches!(error, StoreError::Corrupt { .. }), "{error:?}");
    assert!(error.to_string().contains("lines"));
    assert_eq!(
        read_file(&path),
        bytes,
        "reading never rewrites the document"
    );
}

#[test]
fn archive_sets_the_timestamp_without_touching_audio() {
    let temp = TempRoot::new("store-archive");
    let store = store_for(&temp);
    let song = sample_song(uid(21), "Archive me", at(1_700_000_000));
    ok(store.create(&song));
    write_file(&store.take_path(song.id, "Takes/Take_1.m4a"), b"audio");

    let stamp = format_timestamp(at(1_800_000_000));
    ok(store.archive(song.id, stamp.clone()));

    let loaded = ok(store.load(song.id));
    assert_eq!(loaded.archived_at, Some(stamp));
    assert!(store.take_path(song.id, "Takes/Take_1.m4a").is_file());
}

#[test]
fn restore_clears_the_deleted_stamp_without_touching_audio() {
    let temp = TempRoot::new("store-restore");
    let store = store_for(&temp);
    let song = sample_song(uid(22), "Restore me", at(1_700_000_000));
    ok(store.create(&song));
    write_file(&store.take_path(song.id, "Takes/Take_1.m4a"), b"audio");
    ok(store.archive(song.id, format_timestamp(at(1_800_000_000))));

    let restored = ok(store.restore(song.id));

    assert_eq!(restored.archived_at, None);
    assert_eq!(ok(store.load(song.id)).archived_at, None);
    assert!(store.take_path(song.id, "Takes/Take_1.m4a").is_file());
}

#[test]
fn empty_recently_deleted_trashes_only_deleted_songs() {
    let temp = TempRoot::new("store-empty-recently-deleted");
    let store = store_for(&temp);
    let active = sample_song(uid(23), "Keep me", at(1_700_000_000));
    let deleted = sample_song(uid(24), "Delete me", at(1_700_000_000));
    ok(store.create(&active));
    ok(store.create(&deleted));
    write_file(&store.take_path(deleted.id, "Takes/Take_1.m4a"), b"audio");
    ok(store.archive(deleted.id, format_timestamp(at(1_800_000_000))));

    let report = ok(store.empty_recently_deleted());

    assert_eq!(report.deleted, vec![deleted.id]);
    assert!(report.problems.is_empty(), "{report:?}");
    assert!(!store.song_dir(deleted.id).exists());
    assert!(store.song_dir(active.id).is_dir());
    assert!(ok(store.load(active.id)).archived_at.is_none());
}

#[test]
fn prepare_part_makes_the_folder_and_clears_a_stale_recording() {
    let temp = TempRoot::new("store-part");
    let store = store_for(&temp);
    let song = sample_song(uid(33), "Record", at(1_700_000_000));
    ok(store.create(&song));
    write_file(&store.part_path(song.id), b"stale");

    let path = ok(store.prepare_part(song.id));

    assert_eq!(path, store.part_path(song.id));
    assert!(store.part_dir(song.id).is_dir());
    assert!(!path.exists(), "a stale part is removed before recording");
}

#[test]
fn prune_missing_takes_changes_the_projection_only() {
    let temp = TempRoot::new("store-prune");
    let store = store_for(&temp);
    let mut song = sample_song(uid(31), "Prune", at(1_700_000_000));
    song.takes.push(sample_take(uid(311), 1, "Takes/here.m4a"));
    song.takes.push(sample_take(uid(312), 2, "Takes/gone.m4a"));
    ok(store.create(&song));
    write_file(&store.take_path(song.id, "Takes/here.m4a"), b"audio");

    let mut projection = ok(store.load(song.id));
    assert_eq!(store.prune_missing_takes(&mut projection), 1);
    assert_eq!(projection.takes.len(), 1);
    // Nothing rewritten: the document still has both rows.
    assert_eq!(ok(store.load(song.id)).takes.len(), 2);
}

// --- housekeeping -----------------------------------------------------------

#[test]
fn sweep_removes_part_and_quarantines_orphans() {
    let temp = TempRoot::new("store-sweep");
    let store = store_for(&temp);
    let now = at(1_800_000_000);

    let mut song = sample_song(uid(41), "Sweep", now - Duration::days(1));
    song.takes.push(sample_take(uid(411), 1, "Takes/here.m4a"));
    song.takes
        .push(sample_take(uid(412), 2, "Takes/missing.m4a"));
    ok(store.create(&song));
    write_file(&store.take_path(song.id, "Takes/here.m4a"), b"audio");
    let document_before = read_file(&store.song_file(song.id));

    // Crash leftovers: a recording and a half-written document temp.
    write_file(&store.part_path(song.id), b"partial recording");
    write_file(
        &store
            .song_file(song.id)
            .with_file_name(format!(".song.json.{}.7.tmp", std::process::id())),
        br#"{"schema":3"#,
    );

    // Audio with no document.
    write_file(&store.take_path(uid(42), "Takes/keep.m4a"), b"orphan audio");
    // Not songs: non-UUID folders and files in the songs root are left alone.
    let notes = store.root().join("Notes");
    write_file(&notes.join("keep.txt"), b"notes");

    let report = store.sweep_at(now);

    assert_eq!(report.parts_deleted, 1, "{report:?}");
    assert_eq!(report.temp_files_deleted, 1, "{report:?}");
    assert_eq!(report.orphans_quarantined, 1, "{report:?}");
    assert_eq!(report.songs_scanned, 1);
    assert_eq!(report.missing_takes, 1);
    assert!(report.problems.is_empty(), "{:?}", report.problems);
    assert_eq!(report.archived_expired, 0);

    assert!(!store.part_path(song.id).exists());
    assert!(!store.part_dir(song.id).exists());
    assert_eq!(read_file(&store.song_file(song.id)), document_before);
    assert!(store.take_path(song.id, "Takes/here.m4a").is_file());

    assert!(!store.song_dir(uid(42)).exists());
    assert!(
        store
            .root()
            .join(paths::ORPHAN_DIR)
            .join(paths::song_name(uid(42)))
            .join("Takes/keep.m4a")
            .is_file()
    );
    assert_eq!(read_file(&notes.join("keep.txt")), b"notes");
}

#[test]
fn archive_expires_after_30_days() {
    let temp = TempRoot::new("store-expiry");
    let store = store_for(&temp);
    let now = at(1_800_000_000);

    let mut expired = sample_song(uid(51), "Expired", now - Duration::days(90));
    expired.archived_at = Some(format_timestamp(now - Duration::days(31)));
    let mut fresh = sample_song(uid(52), "Fresh", now - Duration::days(40));
    fresh.archived_at = Some(format_timestamp(now - Duration::days(29)));
    let active = sample_song(uid(53), "Active", now - Duration::days(80));
    for song in [&expired, &fresh, &active] {
        ok(store.create(song));
    }

    let report = store.sweep_at(now);

    assert_eq!(report.archived_expired, 1, "{report:?}");
    assert!(!store.song_dir(expired.id).exists());
    assert!(store.song_file(fresh.id).is_file());
    assert!(store.song_file(active.id).is_file());

    let rows = ok(store.scan());
    assert_eq!(rows.len(), 2);
    assert!(rows.iter().all(|row| row.id != expired.id));
}

#[test]
fn delete_take_file_respects_refcount() {
    let temp = TempRoot::new("store-refcount");
    let store = store_for(&temp);
    let mut song = sample_song(uid(61), "Versions", at(1_700_000_000));
    let file = "Takes/Take_1_2026-11-30T12-16-07.m4a";
    song.takes.push(sample_take(uid(611), 1, file));
    song.takes.push(sample_take(uid(612), 2, file));
    ok(store.create(&song));
    let path = store.take_path(song.id, file);
    write_file(&path, b"audio");

    // Deleting one version keeps the shared file.
    song.takes.retain(|take| take.id != uid(611));
    ok(store.delete_take_file_if_unreferenced(&song, file));
    assert!(path.is_file());

    // The last reference trashes it.
    song.takes.clear();
    ok(store.delete_take_file_if_unreferenced(&song, file));
    assert!(!path.exists());
}

#[test]
fn delete_take_file_refuses_to_escape_the_song_folder() {
    let temp = TempRoot::new("store-refcount-escape");
    let store = store_for(&temp);
    let song = sample_song(uid(62), "Escape", at(1_700_000_000));
    ok(store.create(&song));
    let err = store
        .delete_take_file_if_unreferenced(&song, "../song.json")
        .err();
    assert!(matches!(err, Some(StoreError::Corrupt { .. })), "{err:?}");
    assert!(store.song_file(song.id).is_file());
}

// --- prefs ------------------------------------------------------------------

#[test]
fn prefs_round_trip_the_last_selection_and_display_choices() {
    let temp = TempRoot::new("store-prefs");
    let path = temp.path().join("prefs.json");
    let policy = crate::domain::LyricEditPolicy {
        keep_replaced: false,
        paste_chords: false,
        ..Default::default()
    };
    {
        let mut prefs = Prefs::at(&path);
        assert_eq!(prefs.lyric_edit_policy(), Default::default());
        ok(prefs.set_lyric_edit_policy(policy));
        ok(prefs.set_last_song(Some(uid(71))));
        ok(prefs.set_last_section(Some(uid(72))));
        ok(prefs.set_channel_mode("mix"));
        ok(prefs.set_lyrics_text_size(1.25));
        ok(prefs.set_chord_text_size(0.9));
        ok(prefs.set_focus_mode(true));
        ok(prefs.set_mono_lyrics(false));
        assert!(
            prefs.wrap_lyrics(),
            "word wrap is the default for existing preferences"
        );
        ok(prefs.set_wrap_lyrics(false));
        ok(prefs.set_click_enabled(true));
        ok(prefs.set_record_countdown(true));
        ok(prefs.set_appearance("dark"));
        ok(prefs.set_theme("tokyonight"));
        ok(prefs.set_sidebar_width(268.0));
        ok(prefs.set_console_width(404.0));
        ok(prefs.set_shortcuts(&std::collections::BTreeMap::from([(
            "file.save".to_owned(),
            "shift+mod+s".to_owned(),
        )])));
    }

    let prefs = Prefs::at(&path);
    assert_eq!(prefs.lyric_edit_policy(), policy);
    assert!(!prefs.mono_lyrics(), "mono lyrics round-trips");
    assert!(!prefs.wrap_lyrics(), "horizontal scrolling round-trips");
    assert!(prefs.click_enabled(), "click round-trips");
    assert!(prefs.record_countdown(), "countdown round-trips");
    assert_eq!(
        prefs.appearance().as_deref(),
        Some("dark"),
        "appearance round-trips"
    );
    assert_eq!(prefs.last_song(), Some(uid(71)));
    assert_eq!(prefs.last_section(), Some(uid(72)));
    assert_eq!(prefs.channel_mode().as_deref(), Some("mix"));
    assert!((prefs.lyrics_text_size().unwrap_or_default() - 1.25).abs() < 1e-6);
    assert!((prefs.chord_text_size().unwrap_or_default() - 0.9).abs() < 1e-6);
    assert!(prefs.focus_mode());
    assert_eq!(prefs.sidebar_width(), Some(268.0));
    assert_eq!(prefs.console_width(), Some(404.0));
    assert_eq!(
        prefs.shortcuts().get("file.save").map(String::as_str),
        Some("shift+mod+s"),
        "shortcut overrides round-trip"
    );

    let mut prefs = Prefs::at(&path);
    ok(prefs.set_shortcuts(&std::collections::BTreeMap::new()));
    assert!(
        Prefs::at(&path).shortcuts().is_empty(),
        "clearing the map removes the pref key"
    );
    ok(prefs.set_last_song(None));
    assert_eq!(Prefs::at(&path).last_song(), None);
    assert!(Prefs::memory().last_song().is_none());
}

#[test]
fn unreadable_prefs_are_quarantined_whole_not_treated_as_missing_values() {
    let temp = TempRoot::new("store-prefs-corrupt");
    let path = temp.path().join("prefs.json");
    let bad = temp.path().join("prefs.json.bad");
    write_file(&path, br#"{"last_song":"#);

    let prefs = Prefs::at(&path);
    assert_eq!(prefs.last_song(), None, "the store starts empty");
    assert!(!path.exists(), "the unreadable file is moved aside");
    assert_eq!(
        read_file(&bad),
        br#"{"last_song":"#,
        "the quarantined bytes are kept"
    );
}
