//! Store behaviour, one test per promise.
//!
//! Every test writes into its own [`TempRoot`]; nothing touches the real Application Support
//! folder, the real Trash is only reached through the deliberate deletion tests, and the
//! SwiftData fixture is built with `rusqlite` from the schema verified against the live store.

use std::collections::hash_map::DefaultHasher;
use std::fs;
use std::hash::{Hash, Hasher};
use std::path::{Path, PathBuf};

use rusqlite::{Connection, params};
use time::{Duration, OffsetDateTime};
use uuid::Uuid;

use crate::domain::{
    Chord, SCHEMA, SectionKind, Song, SongId, Take, TakeId, format_timestamp, parse_timestamp,
};
use crate::testsupport::TempRoot;

use super::migrate::CORE_DATA_EPOCH;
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
    // The Swift library already has the folder and the audio before the import runs.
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
    write_file(&leftover, br#"{"schema":1,"id":"3"#);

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
fn v1_song_json_converts_to_flat_lines_on_read_without_rewriting() {
    let temp = TempRoot::new("store-v1-conversion");
    let store = store_for(&temp);
    let id = uid(77);
    let verse = uid(78);
    let chorus = uid(79);
    let pre_chorus = uid(80);
    let take_id = uid(81);
    let v1 = format!(
        r#"{{"schema":1,"id":"{id}","name":"Legacy","created_at":"2026-01-02T03:04:05Z","archived_at":null,"bpm":88,"key":"C","capo":null,"time_signature":"4/4","notes":"","main_take":null,"sections":[{{"id":"{verse}","kind":"Verse","title":"Verse 1","lines":[{{"lyrics":"Hi 👋","chords":[{{"at":3,"name":"C"}}]}},{{"lyrics":"second","chords":[]}}]}},{{"id":"{chorus}","kind":"Chorus","title":"Chorus","lines":[]}},{{"id":"{pre_chorus}","kind":"Pre-Chorus","title":"Pre-Chorus","lines":[{{"lyrics":"every line","chords":[{{"at":0,"name":"Em"}}]}}]}}],"takes":[{{"id":"{take_id}","section":"{chorus}","section_snapshot":"Chorus","number":1,"created_at":"2026-01-02T03:05:05Z","file":"Takes/Take_1_x.m4a","duration":10.0,"trim_start":0.0,"trim_end":0.0}}]}}"#
    );
    let path = store.song_file(id);
    write_file(&path, v1.as_bytes());

    let song = ok(store.load(id));
    assert_eq!(song.schema, 3, "v1 converts in memory to schema 3");
    assert_eq!(
        read_file(&path),
        v1.as_bytes(),
        "reading never rewrites the file"
    );

    assert_eq!(
        song.lines.len(),
        4,
        "lines flatten in order; the empty section adds one"
    );
    let lyrics: Vec<&str> = song.lines.iter().map(|line| line.lyrics.as_str()).collect();
    assert_eq!(lyrics, ["Hi 👋", "second", "", "every line"]);
    assert_eq!(song.lines[0].chords, vec![Chord::new(3, "C")]);
    assert_eq!(song.lines[3].chords, vec![Chord::new(0, "Em")]);

    let sections = song.sections();
    assert_eq!(sections.len(), 3);
    assert_eq!(sections[0].id, verse);
    assert_eq!(sections[0].kind, SectionKind::Verse);
    assert_eq!(sections[0].title, "Verse 1");
    assert_eq!((sections[0].start, sections[0].end), (0, 2));
    assert_eq!(sections[1].id, chorus);
    assert_eq!(
        (sections[1].start, sections[1].end),
        (2, 3),
        "empty section = marked empty line"
    );
    assert_eq!(sections[1].lines[0].lyrics, "");
    assert_eq!(sections[2].id, pre_chorus);
    assert_eq!(sections[2].kind, SectionKind::PreChorus);
    assert_eq!((sections[2].start, sections[2].end), (3, 4));

    let marked: Vec<usize> = song
        .lines
        .iter()
        .enumerate()
        .filter(|(_, line)| line.section.is_some())
        .map(|(index, _)| index)
        .collect();
    assert_eq!(marked, [0, 2, 3], "marks sit on each section's first line");
    let line_ids: std::collections::HashSet<_> = song.lines.iter().map(|line| line.id).collect();
    assert_eq!(line_ids.len(), 4, "conversion mints a fresh id per line");
    assert!(song.lines.iter().all(|line| !line.id.is_nil()));

    assert_eq!(song.takes.len(), 1);
    assert_eq!(song.takes[0].id, take_id);
    assert_eq!(song.takes[0].section, Some(chorus));
    assert_eq!(song.takes[0].section_snapshot, "Chorus");

    let rows = ok(store.scan());
    assert_eq!(rows.len(), 1);
    assert_eq!(
        rows[0].section_count, 3,
        "the scan counts marks, not containers"
    );
    assert_eq!(
        read_file(&path),
        v1.as_bytes(),
        "scanning never rewrites either"
    );

    // The next save writes v2, and the conversion round-trips from there.
    ok(store.save(&song));
    let raw = String::from_utf8_lossy(&read_file(&path)).into_owned();
    assert!(raw.contains("\"schema\":3"), "{raw}");
    assert!(raw.contains("\"lines\""), "{raw}");
    assert!(!raw.contains("\"sections\""), "{raw}");
    assert_eq!(ok(store.load(id)), song);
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
fn schema_two_without_transpose_loads_at_zero_without_rewriting() {
    let temp = TempRoot::new("store-schema-two");
    let store = store_for(&temp);
    let id = uid(94);
    let song = sample_song(id, "Old document", at(1_700_000_000));
    let mut value = serde_json::to_value(&song).expect("encode old document");
    let object = value.as_object_mut().expect("song object");
    object.insert("schema".to_owned(), serde_json::Value::from(2));
    object.remove("transpose");
    let bytes = serde_json::to_vec(&value).expect("encode schema-two document");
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
        br#"{"schema":1"#,
    );

    // Audio with no document.
    write_file(&store.take_path(uid(42), "Takes/keep.m4a"), b"orphan audio");
    // Not songs: the backup folder and the marker are left alone.
    let backup = temp.path().join("Backup");
    write_file(&backup.join("DemoDeskV2.store.1"), b"backup");
    write_file(&temp.path().join("migrated-v2.json"), b"{}");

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
    assert_eq!(read_file(&backup.join("DemoDeskV2.store.1")), b"backup");
    assert!(temp.path().join("migrated-v2.json").is_file());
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

/// #84 migration: a pre-existing single `text_size` pref seeds the lyrics size only; the chord
/// size reads as unset (the app defaults it to 1.0), and an explicit lyrics write supersedes
/// and removes the legacy key so it can never resurface.
#[test]
fn a_legacy_text_size_seeds_the_lyrics_size_only() {
    let temp = TempRoot::new("store-prefs-legacy-text-size");
    let path = temp.path().join("prefs.json");
    {
        let mut prefs = Prefs::at(&path);
        ok(prefs.set_text_size(1.15));
    }

    let prefs = Prefs::at(&path);
    assert!(
        (prefs.lyrics_text_size().unwrap_or_default() - 1.15).abs() < 1e-6,
        "the old text_size loads as the lyrics size"
    );
    assert_eq!(
        prefs.chord_text_size(),
        None,
        "the legacy value never seeds the chord size"
    );

    // The new key wins over the legacy one while both are present.
    let mut prefs = Prefs::at(&path);
    ok(prefs.set_lyrics_text_size(0.85));
    ok(prefs.set_text_size(1.2));
    let prefs = Prefs::at(&path);
    assert!(
        (prefs.lyrics_text_size().unwrap_or_default() - 0.85).abs() < 1e-6,
        "lyrics_text_size takes precedence over text_size"
    );

    // Writing the lyrics size removes the legacy key for good.
    let mut prefs = Prefs::at(&path);
    ok(prefs.set_lyrics_text_size(1.05));
    let prefs = Prefs::at(&path);
    assert_eq!(prefs.text_size(), None, "the legacy key is gone");
    assert!(
        (prefs.lyrics_text_size().unwrap_or_default() - 1.05).abs() < 1e-6,
        "the explicit lyrics size round-trips on its own"
    );

    // The in-memory store migrates the same way.
    let mut memory = Prefs::memory();
    ok(memory.set_text_size(0.95));
    assert!((memory.lyrics_text_size().unwrap_or_default() - 0.95).abs() < 1e-6);
    assert_eq!(Prefs::memory().lyrics_text_size(), None);
    assert_eq!(Prefs::memory().chord_text_size(), None);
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

// --- migration fixture ------------------------------------------------------

const SONG_A: &str = "AB7EA3C8-297D-4AA4-833E-C9F1916CDCED";
const SONG_B: &str = "945B74E8-04C8-43C9-9379-F91E21685FF9";
const SECTION_A: &str = "2283C0FB-1767-4593-B0B6-DC5259DFDF14";
const TAKE_A1: &str = "3C18A5B7-86CE-4D25-AA69-A8647A085B78";
const TAKE_A2: &str = "11CF55E5-9F71-4060-BBC0-C4A9954D6984";
const TAKE_B1: &str = "F9D2323B-2ABA-4C81-BA0D-E2486430D560";
const TAKE_A_FILE: &str = "Takes/Take_5_2026-11-30T12-16-07.m4a";

fn uuid_of(text: &str) -> Uuid {
    Uuid::parse_str(text).unwrap_or_default()
}

fn song_a_id() -> Uuid {
    uuid_of(SONG_A)
}

fn song_b_id() -> Uuid {
    uuid_of(SONG_B)
}

fn core(unix: i64) -> f64 {
    (unix - CORE_DATA_EPOCH) as f64
}

const FIXTURE_SCHEMA: &str = "
CREATE TABLE ZSONGRECORD ( Z_PK INTEGER PRIMARY KEY, Z_ENT INTEGER, Z_OPT INTEGER, ZBPM INTEGER,
    ZCAPO INTEGER, ZCREATEDAT TIMESTAMP, ZDELETEDAT TIMESTAMP, ZKEYSIGNATURE VARCHAR, ZNAME VARCHAR,
    ZTIMESIGNATURE VARCHAR, ZID BLOB, ZMAINTAKEID BLOB, ZDOCUMENTDATA BLOB );
CREATE TABLE ZTAKERECORD ( Z_PK INTEGER PRIMARY KEY, Z_ENT INTEGER, Z_OPT INTEGER, ZNUMBER INTEGER,
    ZSTARTCHAROFFSET INTEGER, ZSONG INTEGER, ZCREATEDAT TIMESTAMP, ZDURATION FLOAT, ZTRIMEND FLOAT,
    ZTRIMSTART FLOAT, ZRELATIVEPATH VARCHAR, ZSTARTSECTIONSNAPSHOT VARCHAR, ZID BLOB,
    ZSTARTSECTIONID BLOB );
";

/// Song A: emoji lyrics with a chord *after* the emoji (UTF-16 offset 3 → byte 5), two takes
/// sharing one file, a section id and a main take.
fn document_a() -> String {
    format!(
        r#"{{"notes":"Capo 3 · half-time","sections":[{{"lines":[{{"lyrics":"🎸 la","chords":[{{"offset":0,"name":"C"}},{{"offset":3,"name":"E/B"}}]}},{{"lyrics":"oh","chords":[]}}],"type":"Pre-Chorus","title":"Chorus 1","id":"{SECTION_A}"}}]}}"#
    )
}

/// Song B: archived, one empty-customs document with a single Verse.
fn document_b() -> String {
    r#"{"notes":"","sections":[{"lines":[{"lyrics":"Hello","chords":[]}],"type":"Verse","title":"Verse 1","id":"7E392615-A4AA-4BC4-8155-4C9F03EF59F7"}]}"#.to_string()
}

fn seed(conn: &Connection) {
    conn.execute_batch(FIXTURE_SCHEMA)
        .unwrap_or_else(|err| panic!("fixture schema: {err}"));

    let take_a1 = uuid_of(TAKE_A1);
    conn.execute(
        "INSERT INTO ZSONGRECORD (Z_PK, Z_ENT, Z_OPT, ZBPM, ZCAPO, ZCREATEDAT, ZDELETEDAT, \
             ZKEYSIGNATURE, ZNAME, ZTIMESIGNATURE, ZID, ZMAINTAKEID, ZDOCUMENTDATA) \
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13)",
        params![
            1,
            1,
            1,
            88,
            3,
            core(1_794_000_000),
            None::<f64>,
            "G",
            "Emoji Song",
            "4/4",
            song_a_id().as_bytes().to_vec(),
            take_a1.as_bytes().to_vec(),
            document_a().into_bytes(),
        ],
    )
    .unwrap_or_else(|err| panic!("fixture song A: {err}"));

    conn.execute(
        "INSERT INTO ZSONGRECORD (Z_PK, Z_ENT, Z_OPT, ZBPM, ZCAPO, ZCREATEDAT, ZDELETEDAT, \
             ZKEYSIGNATURE, ZNAME, ZTIMESIGNATURE, ZID, ZMAINTAKEID, ZDOCUMENTDATA) \
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13)",
        params![
            2,
            1,
            1,
            Option::<i64>::None,
            Option::<i64>::None,
            core(1_796_000_000),
            core(1_790_000_000),
            Option::<String>::None,
            "Archived Song",
            "4/4",
            song_b_id().as_bytes().to_vec(),
            Option::<Vec<u8>>::None,
            document_b().into_bytes(),
        ],
    )
    .unwrap_or_else(|err| panic!("fixture song B: {err}"));

    let section_a = uuid_of(SECTION_A);
    let takes = [
        (
            15,
            5,
            1,
            1_796_000_000,
            12.5,
            1.0,
            11.0,
            TAKE_A_FILE,
            "Chorus 1",
            TAKE_A1,
            Some(section_a),
        ),
        (
            16,
            6,
            1,
            1_796_100_000,
            12.5,
            2.0,
            0.0,
            TAKE_A_FILE,
            "Chorus 1",
            TAKE_A2,
            Some(section_a),
        ),
        (
            20,
            1,
            2,
            1_796_200_000,
            80.0,
            0.0,
            0.0,
            "Takes/Take_1_2026-11-30T11-39-56.m4a",
            "Verse 1",
            TAKE_B1,
            None,
        ),
    ];
    for (pk, number, song, created, duration, trim_start, trim_end, file, snapshot, id, section) in
        takes
    {
        conn.execute(
            "INSERT INTO ZTAKERECORD (Z_PK, Z_ENT, Z_OPT, ZNUMBER, ZSTARTCHAROFFSET, ZSONG, \
                 ZCREATEDAT, ZDURATION, ZTRIMEND, ZTRIMSTART, ZRELATIVEPATH, \
                 ZSTARTSECTIONSNAPSHOT, ZID, ZSTARTSECTIONID) \
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14)",
            params![
                pk,
                1,
                1,
                number,
                Some(7_i64),
                song,
                core(created),
                duration,
                trim_end,
                trim_start,
                file,
                snapshot,
                uuid_of(id).as_bytes().to_vec(),
                section.map(|id| id.as_bytes().to_vec()),
            ],
        )
        .unwrap_or_else(|err| panic!("fixture take {pk}: {err}"));
    }
}

/// Write `DemoDeskV2.store` where the research says it lives (`<data>/DemoDeskV2.store`).
fn build_fixture(store: &Store) -> PathBuf {
    let path = store.data_dir().join(paths::SOURCE_STORE);
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent).unwrap_or_else(|err| panic!("mkdir: {err}"));
    }
    let conn = Connection::open(&path).unwrap_or_else(|err| panic!("fixture db: {err}"));
    seed(&conn);
    drop(conn);
    path
}

/// Same fixture, but the committed rows live in a `-wal` sidecar (the shipped app's journal
/// mode), copied while the writing connection is still open.
fn build_fixture_with_wal(store: &Store) -> PathBuf {
    let scratch = store.data_dir().join("_wal-build");
    fs::create_dir_all(&scratch).unwrap_or_else(|err| panic!("mkdir: {err}"));
    let live = scratch.join(paths::SOURCE_STORE);
    let conn = Connection::open(&live).unwrap_or_else(|err| panic!("fixture db: {err}"));
    conn.pragma_update(None, "journal_mode", "WAL")
        .unwrap_or_else(|err| panic!("wal: {err}"));
    conn.pragma_update(None, "wal_autocheckpoint", 0)
        .unwrap_or_else(|err| panic!("autocheckpoint: {err}"));
    seed(&conn);

    let fixture = store.data_dir().join(paths::SOURCE_STORE);
    for suffix in ["", "-wal", "-shm"] {
        let from = with_suffix(&live, suffix);
        if from.is_file() {
            fs::copy(&from, with_suffix(&fixture, suffix))
                .unwrap_or_else(|err| panic!("copy {suffix}: {err}"));
        }
    }
    drop(conn);
    fixture
}

fn with_suffix(path: &Path, suffix: &str) -> PathBuf {
    let mut name = path.as_os_str().to_owned();
    name.push(suffix);
    PathBuf::from(name)
}

fn checksum(path: &Path) -> u64 {
    let mut hasher = DefaultHasher::new();
    fs::read(path).unwrap_or_default().hash(&mut hasher);
    path.is_file().hash(&mut hasher);
    hasher.finish()
}

fn store_checksums(source: &Path) -> Vec<(PathBuf, u64)> {
    ["", "-wal", "-shm"]
        .into_iter()
        .map(|suffix| {
            let path = with_suffix(source, suffix);
            (path.clone(), checksum(&path))
        })
        .collect()
}

// --- migration --------------------------------------------------------------

#[test]
fn migrate_imports_fixture_store() {
    let temp = TempRoot::new("store-migrate");
    let store = store_for(&temp);
    let source = build_fixture(&store);
    // Audio already on disk, like the shipped library: the import must not move it.
    write_file(&store.take_path(song_a_id(), TAKE_A_FILE), b"audio");

    let report = ok(store.migrate());

    assert!(!report.already_migrated);
    assert!(!report.skipped());
    assert_eq!(report.source.as_deref(), Some(source.as_path()));
    assert_eq!(report.songs_imported, 2, "{report:?}");
    assert_eq!(report.takes_imported, 3, "{report:?}");
    let backup = report.backup.clone().unwrap_or_default();
    assert!(backup.is_file(), "{}", backup.display());
    assert!(temp.path().join(paths::MIGRATION_MARKER).is_file());
    assert!(store.song_dir(song_a_id()).join("song.json").is_file());
    assert_eq!(
        read_file(&store.take_path(song_a_id(), TAKE_A_FILE)),
        b"audio"
    );

    let song = ok(store.load(song_a_id()));
    assert_eq!(song.name, "Emoji Song");
    assert_eq!(song.notes, "Capo 3 · half-time");
    assert_eq!(song.bpm, Some(88));
    assert_eq!(song.capo, Some(3));
    assert_eq!(song.key.as_deref(), Some("G"));
    assert_eq!(song.time_signature.as_deref(), Some("4/4"));
    assert_eq!(song.archived_at, None);
    assert_eq!(song.main_take, Some(uuid_of(TAKE_A1)));
    assert_eq!(
        parse_timestamp(&song.created_at).map(|at| at.unix_timestamp()),
        Some(1_794_000_000)
    );

    assert_eq!(song.schema, SCHEMA, "the migration writes v3 documents");
    assert_eq!(song.sections().len(), 1);
    let sections = song.sections();
    let section = &sections[0];
    assert_eq!(section.id, uuid_of(SECTION_A));
    assert_eq!(section.kind, SectionKind::PreChorus);
    assert_eq!(section.title, "Chorus 1");
    assert_eq!(section.lines.len(), 2);
    assert_eq!(section.lines[0].lyrics, "🎸 la");
    // UTF-16 offset 3 is after the emoji + space; UTF-8 byte 5 (4-byte emoji + space).
    assert_eq!(
        section.lines[0].chords,
        vec![Chord::new(0, "C"), Chord::new(5, "E/B")]
    );
    assert_eq!(section.lines[1].lyrics, "oh");
    assert!(
        song.lines[0].section.is_some(),
        "the Swift section became a mark"
    );
    assert!(song.lines[1].section.is_none());
    let raw = String::from_utf8_lossy(&read_file(&store.song_file(song.id))).into_owned();
    assert!(
        raw.contains("\"schema\":3"),
        "song.json on disk is schema 3: {raw}"
    );
    assert!(
        !raw.contains("\"sections\""),
        "v3 documents have no sections container"
    );

    assert_eq!(song.takes.len(), 2);
    let take = &song.takes[0];
    assert_eq!(take.id, uuid_of(TAKE_A1));
    assert_eq!(take.number, 5);
    assert_eq!(take.section, Some(uuid_of(SECTION_A)));
    assert_eq!(take.section_snapshot, "Chorus 1");
    assert_eq!(take.file, TAKE_A_FILE);
    assert_eq!(take.duration, 12.5);
    assert_eq!(take.trim_start, 1.0);
    assert_eq!(take.trim_end, 11.0);
    assert_eq!(
        parse_timestamp(&take.created_at).map(|at| at.unix_timestamp()),
        Some(1_796_000_000)
    );
    // Version rows share the file; the second keeps trim_end 0 = end of file.
    assert_eq!(song.takes[1].file, TAKE_A_FILE);
    assert_eq!(song.takes[1].trim_end, 0.0);

    let archived = ok(store.load(song_b_id()));
    assert_eq!(archived.name, "Archived Song");
    assert_eq!(
        archived
            .archived_at
            .as_deref()
            .and_then(parse_timestamp)
            .map(|at| at.unix_timestamp()),
        Some(1_790_000_000)
    );
    assert_eq!(archived.bpm, None);
    assert_eq!(archived.capo, None);
    assert_eq!(archived.key, None);
    assert_eq!(archived.takes.len(), 1);
    assert_eq!(archived.takes[0].section, None);
    assert_eq!(archived.takes[0].section_snapshot, "Verse 1");

    let rows = ok(store.scan());
    assert_eq!(rows.len(), 2);
    assert_eq!(rows.iter().filter(|row| row.is_archived()).count(), 1);
}

#[test]
fn migrate_is_idempotent() {
    let temp = TempRoot::new("store-migrate-twice");
    let store = store_for(&temp);
    build_fixture(&store);

    let first = ok(store.migrate());
    assert!(first.imported());
    let document = store.song_file(song_a_id());
    let document_bytes = read_file(&document);
    let marker = temp.path().join(paths::MIGRATION_MARKER);
    let marker_bytes = read_file(&marker);

    let second = ok(store.migrate());
    assert!(second.already_migrated, "{second:?}");
    assert_eq!(second.songs_imported, 0);
    assert!(second.source.is_none());
    assert!(second.backup.is_none());
    assert_eq!(read_file(&document), document_bytes);
    assert_eq!(read_file(&marker), marker_bytes);

    // No second backup: only the first run copies anything.
    let backups = fs::read_dir(temp.path().join(paths::BACKUP_DIR))
        .map(|entries| {
            entries
                .flatten()
                .filter(|entry| {
                    entry
                        .file_name()
                        .to_string_lossy()
                        .starts_with(paths::SOURCE_STORE)
                })
                .count()
        })
        .unwrap_or_default();
    assert_eq!(backups, 1);
}

#[test]
fn migrate_retry_skips_existing_documents_and_finishes_a_partial_import() {
    let temp = TempRoot::new("store-migrate-retry");
    let store = store_for(&temp);
    build_fixture(&store);

    let first = ok(store.migrate());
    assert_eq!(first.songs_imported, 2, "{first:?}");
    let marker = temp.path().join(paths::MIGRATION_MARKER);
    assert!(marker.is_file());

    // A crash after writing documents but before the marker leaves them behind. One song is
    // edited after the first attempt; one was never written and must still be imported.
    fs::remove_file(&marker).expect("remove marker to simulate a partial import");
    fs::remove_dir_all(store.song_dir(song_b_id())).expect("drop the unfinished song");
    let mut edited = ok(store.load(song_a_id()));
    edited.name = "Edited before retry".to_string();
    ok(store.save(&edited));
    let document = store.song_file(song_a_id());
    let before = read_file(&document);

    let second = ok(store.migrate());

    assert_eq!(second.songs_skipped, 1, "{second:?}");
    assert_eq!(second.songs_imported, 1, "{second:?}");
    assert_eq!(second.takes_imported, 1, "{second:?}");
    assert_eq!(
        read_file(&document),
        before,
        "a retry must not overwrite an existing song.json"
    );
    assert_eq!(ok(store.load(song_a_id())).name, "Edited before retry");
    assert!(
        store.song_file(song_b_id()).is_file(),
        "the missing song imports"
    );
    assert!(
        marker.is_file(),
        "the marker is written after the retry finishes"
    );
}

#[test]
fn migrate_never_touches_the_source() {
    let temp = TempRoot::new("store-migrate-checksum");
    let store = store_for(&temp);
    let source = build_fixture(&store);
    let before = store_checksums(&source);

    let report = ok(store.migrate());
    assert!(report.imported(), "{report:?}");

    assert_eq!(store_checksums(&source), before, "source bytes changed");
    let backup = report.backup.clone().unwrap_or_default();
    assert_eq!(read_file(&backup), read_file(&source));
    assert!(
        store.song_file(song_a_id()).is_file(),
        "the library still imports"
    );
}

#[test]
fn migrate_reads_the_wal_sidecar_of_a_running_store() {
    let temp = TempRoot::new("store-migrate-wal");
    let store = store_for(&temp);
    let source = build_fixture_with_wal(&store);
    assert!(with_suffix(&source, "-wal").is_file(), "fixture has a WAL");

    let before = store_checksums(&source);
    let report = ok(store.migrate());

    assert_eq!(report.songs_imported, 2, "{report:?}");
    assert_eq!(store_checksums(&source), before);
    assert_eq!(ok(store.load(song_a_id())).name, "Emoji Song");
}

#[test]
fn migrate_without_a_source_store_is_a_silent_no_op() {
    let temp = TempRoot::new("store-migrate-none");
    let store = store_for(&temp);
    let report = ok(store.migrate());
    assert!(report.skipped());
    assert_eq!(report.songs_imported, 0);
    assert!(!temp.path().join(paths::MIGRATION_MARKER).exists());
    assert!(ok(store.scan()).is_empty());
}

// --- manual check against the real library ----------------------------------

/// Reads this machine's real SwiftData store (if present) into a temp root, so the schema,
/// epoch and sidecar handling are verified against actual data — never only against the fixture.
///
/// Ignored by default: it depends on a developer's home folder. The original is only read; its
/// checksum is asserted unchanged.
#[test]
#[ignore = "reads the developer's real DemoDesk store"]
fn migrate_the_real_store_when_it_is_present() {
    let Some(home) = std::env::var_os("HOME").map(PathBuf::from) else {
        return;
    };
    let candidates = [
        home.join("Library/Containers/liamdoka.demo-desk/Data/Library/Application Support")
            .join(paths::SOURCE_STORE),
        home.join("Library/Application Support")
            .join(paths::SOURCE_STORE),
    ];
    let Some(source) = candidates.into_iter().find(|path| path.is_file()) else {
        println!("no real store on this machine; nothing to verify");
        return;
    };

    let temp = TempRoot::new("store-migrate-real");
    let store = store_for(&temp);
    for suffix in ["", "-wal", "-shm"] {
        let from = with_suffix(&source, suffix);
        if from.is_file() {
            fs::copy(
                &from,
                with_suffix(&temp.path().join(paths::SOURCE_STORE), suffix),
            )
            .unwrap_or_else(|err| panic!("copy {suffix}: {err}"));
        }
    }
    let before = store_checksums(&source);
    let report = ok(store.migrate());
    assert_eq!(store_checksums(&source), before, "the real store changed");

    let rows = ok(store.scan());
    println!(
        "imported {} songs / {} takes from {} ({} rows scanned)",
        report.songs_imported,
        report.takes_imported,
        source.display(),
        rows.len()
    );
    assert!(report.songs_imported > 0, "{report:?}");
    for row in rows {
        let song = ok(store.load(row.id));
        assert!(!song.sections().is_empty(), "{} has no section", song.name);
        for take in &song.takes {
            assert!(
                take.file.starts_with("Takes/"),
                "{}: take path {:?} was rewritten",
                song.name,
                take.file
            );
        }
    }
}
