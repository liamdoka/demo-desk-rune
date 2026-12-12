//! Domain and document format tests.

use time::{Duration, OffsetDateTime};

use super::chords::{
    LyricEditPolicy, LyricSpan, byte_to_utf16_offset, mark_repeated, normalize_chords,
    rebase_chords, rebase_chords_anchored, utf16_to_byte_offset, utf16_to_byte_offsets,
};
use super::document::{Chord, ENTIRE_SONG, Line, SCHEMA, SectionKind, SectionMark, Song, Take};
use super::fixtures::{empty_song, long_song, small_song};
use super::naming::{
    created_label, format_duration, format_timestamp, main_take, next_section_title,
    next_take_number, normalize_take_name, normalize_take_tags, parse_timestamp, relative_date,
    take_display_name, take_title,
};
use super::trim::{clamp_trim, effective_duration};

fn chords(items: &[(u32, &str)]) -> Vec<Chord> {
    items
        .iter()
        .map(|(at, name)| Chord::new(*at, *name))
        .collect()
}

fn byte_boundaries(text: &str) -> Vec<u32> {
    text.char_indices()
        .map(|(at, _)| at as u32)
        .chain(std::iter::once(text.len() as u32))
        .collect()
}

fn fixed_now() -> OffsetDateTime {
    OffsetDateTime::from_unix_timestamp(1_800_000_000).unwrap_or(OffsetDateTime::UNIX_EPOCH)
}

// --- section taxonomy -------------------------------------------------------

#[test]
fn section_kinds_match_the_swift_raw_values() {
    let names: Vec<&str> = SectionKind::ALL.iter().map(|k| k.display_name()).collect();
    assert_eq!(
        names,
        [
            "Intro",
            "Verse",
            "Pre-Chorus",
            "Chorus",
            "Bridge",
            "Outro",
            "Custom"
        ]
    );
}

#[test]
fn section_kind_defaults_to_verse() {
    assert_eq!(SectionKind::default(), SectionKind::Verse);
}

#[test]
fn section_kind_serializes_to_the_swift_raw_value() {
    let Ok(json) = serde_json::to_string(&SectionKind::PreChorus) else {
        panic!("SectionKind must serialize");
    };
    assert_eq!(json, "\"Pre-Chorus\"");

    let Ok(kind) = serde_json::from_str::<SectionKind>("\"PreChorus\"") else {
        panic!("the Swift enum case name must remain readable");
    };
    assert_eq!(kind, SectionKind::PreChorus);
}

// --- document invariants ----------------------------------------------------

#[test]
fn ensure_one_section_seeds_verse_one() {
    let mut song = empty_song();
    song.lines.clear();
    song.ensure_one_section();
    assert_eq!(song.sections().len(), 1);
    assert_eq!(song.lines.len(), 1);
    let mark = song.lines[0].section.as_ref().expect("marked");
    assert_eq!(mark.kind, SectionKind::Verse);
    assert_eq!(mark.title, "Verse 1");
    assert!(song.lines[0].lyrics.is_empty());
}

#[test]
fn ensure_one_section_leaves_an_existing_document_alone() {
    let mut song = empty_song();
    let id = song.sections()[0].id;
    song.ensure_one_section();
    assert_eq!(song.sections().len(), 1);
    assert_eq!(song.sections()[0].id, id);
}

#[test]
fn new_song_starts_with_one_verse_and_the_shipped_defaults() {
    let song = Song::new(
        uuid::Uuid::from_u128(7),
        "Untitled Song",
        "2026-01-02T03:04:05Z".to_string(),
    );
    assert_eq!(song.schema, SCHEMA);
    assert_eq!(song.sections().len(), 1);
    assert_eq!(song.sections()[0].title, "Verse 1");
    assert_eq!(song.bpm, Some(88));
    assert_eq!(song.time_signature.as_deref(), Some("4/4"));
}

// --- naming -----------------------------------------------------------------

#[test]
fn next_section_title_is_count_based() {
    let song = small_song();
    assert_eq!(next_section_title(&song, SectionKind::Verse), "Verse 2");
    assert_eq!(next_section_title(&song, SectionKind::Chorus), "Chorus 2");
    assert_eq!(next_section_title(&song, SectionKind::Bridge), "Bridge 2");
    assert_eq!(next_section_title(&song, SectionKind::Intro), "Intro 1");
}

#[test]
fn next_section_title_reuses_a_number_after_a_delete() {
    let mut song = empty_song();
    song.add_section(
        SectionMark::new(uuid::Uuid::from_u128(8), SectionKind::Verse, "Verse 2"),
        uuid::Uuid::from_u128(9),
    );
    assert_eq!(next_section_title(&song, SectionKind::Verse), "Verse 3");

    let deleted = song.sections()[1].id;
    assert!(song.delete_section(deleted));
    // Count-based, so the next Verse is "Verse 2" again (not max-based "Verse 3").
    assert_eq!(next_section_title(&song, SectionKind::Verse), "Verse 2");
}

#[test]
fn take_number_never_reuses_a_gap() {
    let mut song = small_song();
    song.takes[0].number = 1;
    song.takes[1].number = 5;
    assert_eq!(next_take_number(&song), 6);
}

#[test]
fn take_display_name_uses_snapshot_and_number() {
    let song = small_song();
    assert_eq!(take_display_name(&song.takes[1]), "Verse 1 (take 2)");
    assert_eq!(take_title(&song.takes[1]), "Take 2");
}

#[test]
fn a_custom_take_name_overrides_the_derived_name() {
    let mut song = small_song();
    let custom = normalize_take_name("  Winter   chorus  ");
    assert_eq!(custom.as_deref(), Some("Winter chorus"));
    assert!(song.set_take_name(song.takes[0].id, custom));
    assert_eq!(take_title(&song.takes[0]), "Winter chorus");
    assert_eq!(take_display_name(&song.takes[0]), "Winter chorus");
    let encoded = serde_json::to_string(&song).expect("named take serializes");
    let decoded: Song = serde_json::from_str(&encoded).expect("named take round-trips");
    assert_eq!(decoded.takes[0].name.as_deref(), Some("Winter chorus"));

    // Blank clears the override and restores both derived forms.
    assert!(song.set_take_name(song.takes[0].id, Some("   ".to_string())));
    assert_eq!(song.takes[0].name, None);
    assert_eq!(take_title(&song.takes[0]), "Take 1");
    assert_eq!(take_display_name(&song.takes[0]), "Chorus (take 1)");
}

#[test]
fn take_name_normalization_trims_collapses_and_caps() {
    assert_eq!(
        normalize_take_name("  a\n b\tc  ").as_deref(),
        Some("a b c")
    );
    assert_eq!(normalize_take_name("\u{7f}"), None);
    assert_eq!(normalize_take_name("   "), None);
    let long = "x".repeat(100);
    let capped = normalize_take_name(&long).expect("non-blank");
    assert_eq!(capped.chars().count(), 80);
    assert!(capped.chars().all(|c| c == 'x'));
}

#[test]
fn main_take_uses_the_stored_id_when_it_matches() {
    let song = small_song();
    let main = main_take(&song);
    assert_eq!(main.map(|take| take.id), Some(song.takes[1].id));
    assert_eq!(main.map(|take| take.number), Some(2));
}

#[test]
fn main_take_falls_back_to_earliest_created() {
    let mut song = small_song();
    song.main_take = None;
    assert_eq!(
        main_take(&song).map(|take| take.number),
        Some(1),
        "earliest createdAt wins"
    );
}

#[test]
fn main_take_falls_back_when_the_stored_id_is_stale() {
    let mut song = small_song();
    song.main_take = Some(uuid::Uuid::from_u128(999));
    assert_eq!(main_take(&song).map(|take| take.number), Some(1));
}

#[test]
fn main_take_compares_instants_not_strings() {
    let mut song = small_song();
    song.main_take = None;
    // Lexically ".9Z" < "Z"; chronologically 00.9 is later than 00.0.
    song.takes[0].created_at = "2026-11-30T12:20:00.9Z".to_string();
    song.takes[1].created_at = "2026-11-30T12:20:00Z".to_string();
    assert_eq!(
        main_take(&song).map(|take| take.number),
        Some(2),
        "the earliest instant wins, not the earliest string"
    );
}

// --- take tags & section assignment ------------------------------------------

#[test]
fn normalize_take_tags_trims_strips_one_hash_lowercases_dedupes_and_caps() {
    let tags = normalize_take_tags(vec![
        " Solo ".to_string(),
        "#LIVE".to_string(),
        "solo".to_string(),
        String::new(),
        "   ".to_string(),
        "#".to_string(),
        "##riff".to_string(),
        "a".repeat(30),
        "#  Verse  ".to_string(),
    ]);
    assert_eq!(
        tags,
        vec![
            "solo".to_string(),
            "live".to_string(),
            "#riff".to_string(),
            "a".repeat(24),
            "verse".to_string(),
        ],
        "one `#` stripped, case-insensitive dedupe, empties dropped, 24 chars max"
    );

    let many: Vec<String> = (0..15).map(|index| format!("tag{index}")).collect();
    let capped = normalize_take_tags(many);
    assert_eq!(capped.len(), 12, "at most twelve tags survive");
    assert_eq!(capped.last().map(String::as_str), Some("tag11"));

    assert_eq!(
        normalize_take_tags([" One ", "#Two"]),
        vec!["one".to_string(), "two".to_string()]
    );
}

#[test]
fn take_without_tags_in_old_json_deserializes_with_empty_tags() {
    let Ok(mut value) = serde_json::to_value(small_song()) else {
        panic!("Song must serialize");
    };
    value["takes"][0]
        .as_object_mut()
        .expect("take object")
        .remove("tags");
    let Ok(song) = serde_json::from_value::<Song>(value) else {
        panic!("a document written before tags must still parse");
    };
    assert!(song.takes[0].tags.is_empty());
    assert_eq!(song.takes[1].tags, vec!["solo".to_string()]);
}

#[test]
fn take_without_a_name_in_old_json_deserializes_as_derived() {
    let Ok(mut value) = serde_json::to_value(small_song()) else {
        panic!("Song must serialize");
    };
    value["takes"][0]
        .as_object_mut()
        .expect("take object")
        .remove("name");
    let Ok(song) = serde_json::from_value::<Song>(value) else {
        panic!("a document written before names must still parse");
    };
    assert_eq!(song.takes[0].name, None);
    assert_eq!(take_title(&song.takes[0]), "Take 1");
}

#[test]
fn an_unnamed_take_omits_the_name_field_on_write() {
    let Ok(value) = serde_json::to_value(small_song()) else {
        panic!("Song must serialize");
    };
    assert!(
        value["takes"][0].get("name").is_none(),
        "unnamed takes keep the old byte shape"
    );
}

#[test]
fn set_take_section_assigns_both_ways_and_refuses_unknown_ids() {
    let mut song = small_song();
    let take = song.takes[0].id;
    let verse = song.sections()[0].id;
    let chorus = song.sections()[2].id;

    // The snapshot is the section's *current* title.
    assert!(song.rename_section(chorus, "Chorus One"));
    assert!(song.set_take_section(take, Some(verse)));
    assert_eq!(song.takes[0].section, Some(verse));
    assert_eq!(song.takes[0].section_snapshot, "Verse 1");
    assert!(song.set_take_section(take, Some(chorus)));
    assert_eq!(song.takes[0].section_snapshot, "Chorus One");

    assert!(song.set_take_section(take, None));
    assert_eq!(song.takes[0].section, None);
    assert_eq!(song.takes[0].section_snapshot, ENTIRE_SONG);

    assert!(!song.set_take_section(take, Some(uuid::Uuid::from_u128(999))));
    assert_eq!(
        song.takes[0].section, None,
        "a refused assignment changes nothing"
    );
    assert_eq!(song.takes[0].section_snapshot, ENTIRE_SONG);
    assert!(!song.set_take_section(uuid::Uuid::from_u128(999), None));
}

#[test]
fn set_take_tags_stores_normalized_tags_and_refuses_an_unknown_take() {
    let mut song = small_song();
    let take = song.takes[0].id;
    assert!(song.set_take_tags(
        take,
        vec![
            " #Solo ".to_string(),
            "LIVE".to_string(),
            "solo".to_string(),
            String::new(),
        ],
    ));
    assert_eq!(
        song.takes[0].tags,
        vec!["solo".to_string(), "live".to_string()]
    );
    assert!(!song.set_take_tags(uuid::Uuid::from_u128(999), vec!["x".to_string()]));
}

// --- trim -------------------------------------------------------------------

fn take_with(duration: f64, trim_start: f64, trim_end: f64) -> Take {
    let mut take = small_song().takes[0].clone();
    take.duration = duration;
    take.trim_start = trim_start;
    take.trim_end = trim_end;
    take
}

#[test]
fn effective_duration_stops_at_trim_end() {
    let take = take_with(192.0, 3.5, 180.0);
    assert_eq!(effective_duration(&take), 176.5);
    assert_eq!(take.effective_duration(), 176.5);
    assert_eq!(take.playback_end(), 180.0);
}

#[test]
fn effective_duration_ignores_a_zero_trim_end() {
    let take = take_with(184.2, 0.0, 0.0);
    assert_eq!(effective_duration(&take), 184.2);
}

#[test]
fn effective_duration_never_goes_negative() {
    let take = take_with(100.0, 200.0, 0.0);
    assert_eq!(effective_duration(&take), 0.0);
}

#[test]
fn trim_backs_off_start_first() {
    let (start, end) = clamp_trim(5.0, 5.05, 10.0);
    assert!((start - 4.95).abs() < 1e-9);
    assert!((end - 5.05).abs() < 1e-9);
}

#[test]
fn trim_extends_end_when_start_is_zero() {
    let (start, end) = clamp_trim(0.0, 0.05, 10.0);
    assert_eq!(start, 0.0);
    assert!((end - 0.1).abs() < 1e-9);
}

#[test]
fn trim_clamps_both_edges_to_the_file() {
    let (start, end) = clamp_trim(-1.0, 99.0, 10.0);
    assert_eq!((start, end), (0.0, 10.0));
}

#[test]
fn trim_end_zero_means_the_whole_file() {
    let (start, end) = clamp_trim(2.0, 0.0, 10.0);
    assert_eq!((start, end), (2.0, 10.0));
}

#[test]
fn trim_at_the_file_end_keeps_the_minimum_window() {
    let (start, end) = clamp_trim(10.0, 10.0, 10.0);
    assert!((end - 10.0).abs() < 1e-9);
    assert!((end - start - 0.1).abs() < 1e-9);
}

// --- export -----------------------------------------------------------------

#[test]
fn export_has_section_headers_and_blank_lines_between_sections() {
    let song = empty_song();
    // The marked empty line is a real (blank) lyric line, then the section separator.
    assert_eq!(song.plain_text(false), "[Verse 1]\n\n");

    let song = small_song();
    let text = song.plain_text(false);
    assert!(text.starts_with("[Verse 1]\n"));
    assert!(text.contains("covered in silver,\n\n[Pre-Chorus]\n"));
    assert!(!text.contains("Notes"));
}

#[test]
fn export_of_small_song_is_byte_identical_to_the_v1_container_output() {
    let song = small_song();
    assert_eq!(
        song.plain_text(false),
        "[Verse 1]\n\
         Did you know when you came out,\n\
         covered in silver,\n\
         \n\
         [Pre-Chorus]\n\
         Half light, half light —\n\
         \n\
         [Chorus]\n\
         And the room keeps its own time.\n\
         Hold 👋 on\n\
         \n\
         [Bridge]\n\
         e\u{301}very line\n"
    );
    assert_eq!(
        song.plain_text(true),
        "[Verse 1]\n\
         Did you know when you came out,\n\
         covered in silver,\n\
         \n\
         [Pre-Chorus]\n\
         Half light, half light —\n\
         \n\
         [Chorus]\n\
         And the room keeps its own time.\n\
         Hold 👋 on\n\
         \n\
         [Bridge]\n\
         e\u{301}very line\n\
         \n\
         Notes\n\
         Capo 3. Let the last line hang."
    );
}

#[test]
fn export_appends_notes_once() {
    let song = small_song();
    let text = song.plain_text(true);
    assert_eq!(text.matches("Notes").count(), 1);
    assert!(text.ends_with("Capo 3. Let the last line hang."));
}

#[test]
fn export_omits_blank_notes() {
    let mut song = small_song();
    song.notes = "  \n ".to_string();
    let text = song.plain_text(true);
    assert!(!text.contains("Notes"));
}

#[test]
fn export_preserves_blank_lyric_lines() {
    let mut song = empty_song();
    song.lines[0].lyrics = String::new();
    song.lines.push(Line::new("word"));
    assert_eq!(song.plain_text(false), "[Verse 1]\n\nword\n");
}

#[test]
fn export_ignores_chord_names() {
    let song = small_song();
    let text = song.plain_text(false);
    assert!(!text.contains("Amaj7"));
    assert!(!text.contains("E/B"));
}

// --- chord normalization ----------------------------------------------------

#[test]
fn normalize_chords_trims_clamps_sorts_and_preserves_distinct_at_one_offset() {
    let mut line = Line {
        lyrics: "Hello".to_string(),
        chords: chords(&[(99, " G "), (0, "Am"), (1, "C"), (1, "D"), (2, "   ")]),
        ..Line::default()
    };
    normalize_chords(&mut line);
    // `C` and `D` are distinct chords at offset 1: both survive (#83), in input order.
    assert_eq!(
        line.chords.iter().map(|c| c.at).collect::<Vec<_>>(),
        [0, 1, 1, 5]
    );
    assert_eq!(
        line.chords
            .iter()
            .map(|c| c.name.as_str())
            .collect::<Vec<_>>(),
        ["Am", "C", "D", "G"]
    );
}

#[test]
fn normalize_chords_preserves_three_chords_at_zero_in_insertion_order() {
    let mut line = Line {
        lyrics: "abc".to_string(),
        chords: chords(&[(2, "D"), (0, "Am"), (0, "C"), (2, "E"), (0, "G")]),
        ..Line::default()
    };
    normalize_chords(&mut line);
    // Stable sort by offset: each offset group keeps its original relative order.
    assert_eq!(
        line.chords,
        chords(&[(0, "Am"), (0, "C"), (0, "G"), (2, "D"), (2, "E")])
    );
}

#[test]
fn normalize_chords_dedupes_only_exact_duplicates_case_insensitively() {
    let mut line = Line {
        lyrics: "abc".to_string(),
        chords: chords(&[(0, "C"), (0, "c"), (0, " C "), (1, "C"), (0, "G")]),
        ..Line::default()
    };
    normalize_chords(&mut line);
    // The first `C` at 0 wins over `c` / ` C `; the same name at a different offset is kept.
    assert_eq!(line.chords, chords(&[(0, "C"), (0, "G"), (1, "C")]));
}

#[test]
fn normalize_chords_keeps_offsets_on_utf8_boundaries() {
    let mut line = Line {
        // "Hi 👋" is 7 bytes; offset 4 lands inside the emoji.
        lyrics: "Hi 👋".to_string(),
        chords: chords(&[(4, "C"), (99, "G")]),
        ..Line::default()
    };
    normalize_chords(&mut line);
    assert_eq!(line.chords.iter().map(|c| c.at).collect::<Vec<_>>(), [3, 7]);
    for chord in &line.chords {
        assert!(line.lyrics.is_char_boundary(chord.at as usize));
    }
}

#[test]
fn normalize_chords_allows_the_end_offset() {
    let mut line = Line {
        lyrics: "abc".to_string(),
        chords: chords(&[(3, "C")]),
        ..Line::default()
    };
    normalize_chords(&mut line);
    assert_eq!(line.chords, chords(&[(3, "C")]));
}

#[test]
fn normalize_chords_keeps_same_name_chords_from_distinct_positions_when_clamped_together() {
    // Two `A` chords at different positions clamp onto offset 0 of the emptied line:
    // they are not exact duplicates (different original offsets), so both survive there
    // instead of the second being deduped away.
    let mut line = Line {
        lyrics: String::new(),
        chords: chords(&[(2, "A"), (9, "B"), (25, "A")]),
        ..Line::default()
    };
    normalize_chords(&mut line);
    let mut expected = chords(&[(0, "A"), (0, "B"), (0, "A")]);
    expected[2].repeated = true;
    assert_eq!(
        line.chords, expected,
        "both same-name chords survive the shared clamp spot, in input order"
    );

    // A true input duplicate (same original offset + same name) still drops.
    let mut line = Line {
        lyrics: String::new(),
        chords: chords(&[(2, "A"), (2, "a"), (9, "B")]),
        ..Line::default()
    };
    normalize_chords(&mut line);
    assert_eq!(line.chords, chords(&[(0, "A"), (0, "B")]));
}

#[test]
fn rebase_keeps_same_name_chords_from_distinct_positions_when_clamped_together() {
    // Deleting the whole text clamps every chord to 0; same-name chords from distinct
    // positions both survive there, in input order.
    let rebased = rebase_chords(
        "I hear a songbird's mel-ody",
        "",
        &chords(&[(2, "A"), (21, "B"), (25, "A")]),
    );
    let mut expected = chords(&[(0, "A"), (0, "B"), (0, "A")]);
    expected[2].repeated = true;
    assert_eq!(rebased, expected);
    assert_eq!(rebase_chords("", "x", &rebased), expected);
}

#[test]
fn normalize_chords_stacks_clamped_chords_at_the_clamp_spot_in_input_order() {
    // Chords past the end (a whole-line replacement shrank the line under them) append to
    // the nearest available spot at or after the append slot while chords that kept their
    // offset stay put. With no forward spot free they stack on the append slot in input
    // order — never behind it, where the later chord would leapfrog the earlier one
    // (and the kept chord at 0).
    let mut line = Line {
        lyrics: "ab".to_string(),
        chords: chords(&[(0, "X"), (9, "Y"), (5, "Z")]),
        ..Line::default()
    };
    normalize_chords(&mut line);
    assert_eq!(line.chords, chords(&[(0, "X"), (2, "Y"), (2, "Z")]));

    // With no spot available (empty line) clamped chords keep the shared slot.
    let mut line = Line {
        lyrics: String::new(),
        chords: chords(&[(4, "Y"), (9, "Z")]),
        ..Line::default()
    };
    normalize_chords(&mut line);
    assert_eq!(line.chords, chords(&[(0, "Y"), (0, "Z")]));
}

// --- section edits ----------------------------------------------------------

#[test]
fn rename_section_rewrites_take_snapshots() {
    let mut song = small_song();
    let verse = song.sections()[0].id;
    assert!(song.rename_section(verse, "  Verse One  "));
    assert_eq!(song.sections()[0].title, "Verse One");
    assert_eq!(song.takes[1].section_snapshot, "Verse One");
    assert_eq!(song.takes[0].section_snapshot, "Chorus");
}

#[test]
fn rename_section_refuses_a_blank_title() {
    let mut song = small_song();
    let verse = song.sections()[0].id;
    assert!(!song.rename_section(verse, "   "));
    assert_eq!(song.sections()[0].title, "Verse 1");
    assert_eq!(song.takes[1].section_snapshot, "Verse 1");
}

#[test]
fn delete_section_refuses_the_last_section() {
    let mut song = empty_song();
    let only = song.sections()[0].id;
    assert!(!song.delete_section(only));
    assert_eq!(song.sections().len(), 1);
}

#[test]
fn delete_section_nulls_take_anchors_and_keeps_snapshots() {
    let mut song = small_song();
    let chorus = song.sections()[2].id;
    assert!(song.delete_section(chorus));
    assert_eq!(song.sections().len(), 3);
    assert_eq!(song.takes[0].section, None);
    assert_eq!(song.takes[0].section_snapshot, "Chorus");
    assert_eq!(take_display_name(&song.takes[0]), "Chorus (take 1)");
}

// --- durations and dates ----------------------------------------------------

#[test]
fn format_duration_rounds_to_seconds_and_pads() {
    assert_eq!(format_duration(0.0), "0:00");
    assert_eq!(format_duration(59.4), "0:59");
    assert_eq!(format_duration(59.6), "1:00");
    assert_eq!(format_duration(65.0), "1:05");
    assert_eq!(format_duration(600.0), "10:00");
    assert_eq!(format_duration(-4.0), "0:00");
}

#[test]
fn relative_date_says_created_three_days_ago() {
    let now = fixed_now();
    let created = now - Duration::days(3);
    assert_eq!(created_label(now, created), "Created 3 days ago");
}

#[test]
fn relative_date_says_yesterday() {
    let now = fixed_now();
    assert_eq!(relative_date(now, now - Duration::hours(26)), "yesterday");
    assert_eq!(
        relative_date(now, now - Duration::minutes(5)),
        "5 minutes ago"
    );
    assert_eq!(relative_date(now, now), "now");
}

#[test]
fn timestamp_format_and_parse_round_trip() {
    let now = fixed_now();
    let text = format_timestamp(now);
    assert_eq!(parse_timestamp(&text), Some(now));
    assert_eq!(parse_timestamp("not a timestamp"), None);
}

// --- serde ------------------------------------------------------------------

#[test]
fn golden_json_round_trips_identically() {
    let song = small_song();
    let Ok(first) = serde_json::to_string(&song) else {
        panic!("Song must serialize");
    };
    let Ok(decoded) = serde_json::from_str::<Song>(&first) else {
        panic!("Song must deserialize");
    };
    assert_eq!(decoded, song);
    let Ok(second) = serde_json::to_string(&decoded) else {
        panic!("Song must re-serialize");
    };
    assert_eq!(first, second);
}

/// Written once, read forever: field names and order are part of the on-disk contract.
const GOLDEN_SONG_JSON: &str = r#"{"schema":3,"id":"00000000-0000-0000-0000-00000000e0e0","name":"Golden","artist":null,"created_at":"2026-01-02T03:04:05Z","archived_at":null,"bpm":88,"key":"C","capo":null,"transpose":0,"time_signature":"4/4","notes":"","main_take":null,"lines":[{"id":"00000000-0000-0000-0000-00000000e0e2","lyrics":"Hi 👋","chords":[{"at":3,"name":"C"}],"section":{"id":"00000000-0000-0000-0000-00000000e0e1","kind":"Verse","title":"Verse 1"}}],"takes":[]}"#;

#[test]
fn golden_json_fixture_matches_byte_for_byte() {
    let Ok(song) = serde_json::from_str::<Song>(GOLDEN_SONG_JSON) else {
        panic!("the golden fixture must decode");
    };
    let Ok(encoded) = serde_json::to_string(&song) else {
        panic!("the golden fixture must re-encode");
    };
    assert_eq!(encoded, GOLDEN_SONG_JSON);
}

#[test]
fn song_json_ignores_unknown_fields() {
    let Ok(mut value) = serde_json::to_value(small_song()) else {
        panic!("Song must serialize");
    };
    if let serde_json::Value::Object(map) = &mut value {
        map.insert("future_field".to_string(), serde_json::Value::from(1));
    }
    let Ok(song) = serde_json::from_value::<Song>(value) else {
        panic!("unknown fields must be ignored");
    };
    assert_eq!(song.sections().len(), 4);
    assert_eq!(song.schema, SCHEMA);
}

// --- rebase: golden cases ---------------------------------------------------

#[test]
fn rebase_insert_before_shifts_chords() {
    let rebased = rebase_chords("Hello world", "Oh Hello world", &chords(&[(6, "W")]));
    assert_eq!(rebased, chords(&[(9, "W")]));
}

#[test]
fn rebase_insert_after_keeps_chords() {
    let rebased = rebase_chords("Hello", "Hello!", &chords(&[(1, "E")]));
    assert_eq!(rebased, chords(&[(1, "E")]));
}

#[test]
fn rebase_typing_at_the_chord_keeps_it_at_that_offset() {
    let rebased = rebase_chords("Hello", "HeXllo", &chords(&[(2, "L")]));
    assert_eq!(rebased, chords(&[(2, "L")]));
}

#[test]
fn rebase_deleting_the_chorded_character_clamps_to_the_deletion_point() {
    let rebased = rebase_chords("Hello", "Hllo", &chords(&[(1, "E"), (2, "L")]));
    // A pure deletion keeps its chords: "L" rides its character left to the deletion
    // point, and "E" — whose spot that now occupies — appends to the next available spot.
    assert_eq!(rebased, chords(&[(1, "L"), (2, "E")]));
}

#[test]
fn rebase_paste_over_a_range_drops_and_shifts() {
    // Replace "ello" with "Eo": the chord at the paste's first byte stays anchored there
    // (the replacement inherits it), the second chord is after the span and shifts.
    let rebased = rebase_chords("Hello world", "HEo world", &chords(&[(1, "E"), (6, "W")]));
    assert_eq!(rebased, chords(&[(1, "E"), (4, "W")]));
}

#[test]
fn rebase_replace_a_line_stacks_its_chords_at_the_start() {
    // At the domain layer a full replacement stacks every chord on the first byte of the
    // new text, in input order. (The sheet layer's whole-line rule above this instead
    // keeps every name clamped over the new text — that bypasses the rebase entirely.)
    let rebased = rebase_chords(
        "old words here",
        "brand new text",
        &chords(&[(0, "Am"), (4, "C"), (10, "G")]),
    );
    assert_eq!(rebased, chords(&[(0, "Am"), (0, "C"), (0, "G")]));
}

#[test]
fn rebase_replacement_stacks_mid_span_chords_on_its_first_character() {
    // The follow-up case: G sits strictly inside the replaced selection (not on its first
    // byte), so keeping only the span-start chord still lost it. Inside chords now move
    // to the replacement's first character and stack there in order; chords after the
    // span shift by the delta as before.
    let rebased = rebase_chords(
        "If you turn back now, I might carry you home",
        "If you got good news, I might carry you home",
        &chords(&[(9, "G"), (13, "X"), (24, "Em"), (40, "Am")]),
    );
    assert_eq!(
        rebased,
        chords(&[(7, "G"), (7, "X"), (24, "Em"), (40, "Am")]),
        "mid-span chords stack on the replacement's first byte, in order"
    );
}

#[test]
fn selected_splices_apply_independent_chord_policies() {
    let policy = LyricEditPolicy::default();
    let marks = chords(&[(2, "G"), (4, "C"), (5, "D")]);

    // The replacement starts with the same character as the selection. The
    // observed range still places both selected chords on its first character.
    let replacement = LyricSpan::selected("abcdef", "abczf", 2..5).expect("selection splice");
    assert_eq!(
        replacement.place_chords("abczf", &marks, policy),
        chords(&[(2, "G"), (2, "C"), (4, "D")])
    );
    assert_eq!(
        replacement.place_chords(
            "abczf",
            &marks,
            LyricEditPolicy {
                keep_replaced: false,
                ..policy
            }
        ),
        chords(&[(4, "D")])
    );

    let deletion = LyricSpan::selected("abcdef", "abf", 2..5).expect("deletion splice");
    assert_eq!(
        deletion.place_chords(
            "abf",
            &marks,
            LyricEditPolicy {
                keep_deleted: false,
                ..policy
            }
        ),
        chords(&[(2, "D")])
    );

    let insertion = LyricSpan::between("abcdef", "abécdef", Some(4));
    assert_eq!(
        insertion.place_chords(
            "abécdef",
            &marks,
            LyricEditPolicy {
                stick_at_insertion: false,
                ..policy
            }
        ),
        chords(&[(4, "G"), (6, "C"), (7, "D")])
    );
}

#[test]
fn rebase_replacement_keeps_the_chord_at_its_first_character() {
    // The reported case: selecting "turn back now" (C pinned at its first byte) and typing
    // "got good news" over it silently dropped C, because the replacement's first character
    // differed and the common prefix stopped exactly at the chord. Survival must not depend
    // on that first-character match.
    let marks = chords(&[(7, "C"), (24, "D"), (40, "G")]);
    let rebased = rebase_chords(
        "If you turn back now, I might just turn away",
        "If you got good news, I might just turn away",
        &marks,
    );
    assert_eq!(rebased, chords(&[(7, "C"), (24, "D"), (40, "G")]));

    // Same first character ('t'): the prefix extends past the chord and it rode along
    // before the fix too — both shapes now agree on keeping it (delta +1 shifts the rest).
    let rebased = rebase_chords(
        "If you turn back now, I might just turn away",
        "If you took good news, I might just turn away",
        &marks,
    );
    assert_eq!(rebased, chords(&[(7, "C"), (25, "D"), (41, "G")]));
}

#[test]
fn rebase_deleting_everything_keeps_chords_at_zero() {
    // Deleting the whole text is a pure deletion: every chord survives, bunched at 0.
    let rebased = rebase_chords("abc", "", &chords(&[(0, "C"), (2, "E")]));
    assert_eq!(rebased, chords(&[(0, "C"), (0, "E")]));
}

#[test]
fn rebase_pure_deletion_spreads_clamped_chords_to_available_spots() {
    // Deleting "Mel" clamps all three chords to the deletion point (byte 2); instead of
    // stacking them on one occupied spot, each takes the nearest available spot after it.
    let rebased = rebase_chords(
        "I Melody",
        "I ody",
        &chords(&[(2, "A"), (3, "A"), (4, "B")]),
    );
    assert_eq!(rebased, chords(&[(2, "A"), (3, "A"), (4, "B")]));
}

#[test]
fn rebase_pure_deletion_clamp_avoids_an_occupied_spot() {
    // The clamped chord's spot is taken by a chord that shifted into it: it appends to
    // the next available spot forward, or stacks on the deletion point when the line ends
    // there — never behind it, which would invert the two chords' order (the later chord
    // landing left of, and overlapping, the earlier one).
    let rebased = rebase_chords("Hello", "Hllo", &chords(&[(1, "E"), (2, "L")]));
    assert_eq!(rebased, chords(&[(1, "L"), (2, "E")]));
    let rebased = rebase_chords("Hi 👋", "Hi ", &chords(&[(3, "C"), (7, "G")]));
    assert_eq!(rebased, chords(&[(3, "C"), (3, "G")]));
}

#[test]
fn rebase_pure_deletion_at_line_end_keeps_chord_order() {
    // Deleting from offset 2 to the end of the line: C and D clamp to the deletion point
    // (2), where G already shifted in. They stack there in input order instead of falling
    // backward to 1 and 0 — which inverted them (D first, overlapping C).
    let rebased = rebase_chords(
        "If you got good news, I might hang up the phone",
        "If",
        &chords(&[(7, "C"), (37, "D"), (49, "G")]),
    );
    assert_eq!(rebased, chords(&[(2, "C"), (2, "D"), (2, "G")]));
}

#[test]
fn rebase_anchored_deletion_picks_the_caret_position_among_repeats() {
    let marks = chords(&[(0, "A"), (1, "B"), (2, "C"), (3, "D")]);
    // Backspace the 2nd 'a' (caret 1 afterwards): B's character is the deleted one, so
    // B appends past the shifted C and D — not D teleported to the append slot as the
    // unanchored diff (which attributes the deletion to the last 'a') would leave it.
    assert_eq!(
        rebase_chords_anchored("aaaa", "aaa", &marks, 1),
        chords(&[(0, "A"), (1, "C"), (2, "D"), (3, "B")])
    );
    // Forward-delete the 1st 'a' (caret 0): A is displaced to the append slot.
    assert_eq!(
        rebase_chords_anchored("aaaa", "aaa", &marks, 0),
        chords(&[(0, "B"), (1, "C"), (2, "D"), (3, "A")])
    );
    // Backspace the last 'a' (caret 3): the standard alignment already sits there.
    assert_eq!(
        rebase_chords_anchored("aaaa", "aaa", &marks, 3),
        chords(&[(0, "A"), (1, "B"), (2, "C"), (3, "D")])
    );
    // Typing an 'a' after the 1st character (caret 2): the insertion inherits B's spot
    // per the pure-insertion rule, C shifts right.
    assert_eq!(
        rebase_chords_anchored("aaa", "aaaa", &chords(&[(0, "A"), (1, "B"), (2, "C")]), 2),
        chords(&[(0, "A"), (1, "B"), (3, "C")])
    );
}

#[test]
fn rebase_emoji_never_splits_a_scalar() {
    // "Hi 👋" is 7 bytes (H i space + 4-byte emoji). Deleting the emoji clamps its chord
    // toward the deletion point, which the end anchor takes by shifting left four bytes;
    // the clamped chord stacks on that point behind the anchor (input order preserved)
    // rather than falling to the spot before it.
    let rebased = rebase_chords("Hi 👋", "Hi ", &chords(&[(3, "C"), (7, "G")]));
    assert_eq!(rebased, chords(&[(3, "C"), (3, "G")]));
    for chord in &rebased {
        assert!("Hi ".is_char_boundary(chord.at as usize));
    }
}

#[test]
fn rebase_combining_marks_shift_whole_scalars() {
    let prev = "e\u{301}very line";
    let next = "\u{301}very line"; // the base "e" deleted, the combining mark stays
    let rebased = rebase_chords(prev, next, &chords(&[(0, "Em"), (3, "C")]));
    // The base deletion is pure: its chord clamps to 0 (the combining mark's start) and
    // the following chord shifts a whole scalar left to its boundary.
    assert_eq!(rebased, chords(&[(0, "Em"), (2, "C")]));
    for chord in &rebased {
        assert!(next.is_char_boundary(chord.at as usize));
    }
}

#[test]
fn rebase_is_idempotent() {
    let text = "Hello 👋 e\u{301}very line";
    let marks = chords(&[(0, "C"), (6, "G"), (11, "Em"), (text.len() as u32, "D")]);
    assert_eq!(rebase_chords(text, text, &marks), marks);
}

#[test]
fn rebase_preserves_three_distinct_chords_at_zero() {
    let marks = chords(&[(0, "C"), (0, "G"), (0, "Am")]);
    assert_eq!(rebase_chords("abc", "abc", &marks), marks);
    // An insertion before the cluster shifts all three together.
    assert_eq!(
        rebase_chords("abcde", "abXcde", &chords(&[(4, "C"), (4, "G"), (4, "Am")])),
        chords(&[(5, "C"), (5, "G"), (5, "Am")])
    );
    // Typing exactly at the cluster keeps all three anchored there.
    assert_eq!(
        rebase_chords("abcd", "abXcd", &chords(&[(2, "C"), (2, "G"), (2, "Am")])),
        chords(&[(2, "C"), (2, "G"), (2, "Am")])
    );
}

#[test]
fn rebase_is_stable_and_dedupes_only_exact_duplicates() {
    let rebased = rebase_chords(
        "abc",
        "abc",
        &chords(&[(2, "D"), (0, "C"), (0, "c"), (0, "G"), (2, "Em")]),
    );
    assert_eq!(
        rebased,
        chords(&[(0, "C"), (0, "G"), (2, "D"), (2, "Em")]),
        "stable sort keeps insertion order within an offset; `c` is an exact duplicate of `C`"
    );
}

#[test]
fn rebase_preserves_occurrences_and_scalar_anchors_across_edits() {
    const ALPHABET: [&str; 8] = ["a", "b", "c", " ", "é", "👋", "\u{301}", "x"];
    let mut state = 0x5eed_1234_abcd_0001u64;
    let mut rand = |bound: usize| -> usize {
        state = state
            .wrapping_mul(6_364_136_223_846_793_005)
            .wrapping_add(1_442_695_040_888_963_407);
        if bound == 0 {
            0
        } else {
            ((state >> 33) as usize) % bound
        }
    };

    for _ in 0..200 {
        let mut prev = String::new();
        for _ in 0..rand(12) {
            prev.push_str(ALPHABET[rand(ALPHABET.len())]);
        }
        let mut next = String::new();
        for _ in 0..rand(12) {
            next.push_str(ALPHABET[rand(ALPHABET.len())]);
        }

        let boundaries = byte_boundaries(&prev);
        let count = rand(7);
        let mut marks: Vec<Chord> = (0..count)
            .map(|_| {
                let at = boundaries[rand(boundaries.len())];
                Chord::new(at, ["C", "D", "Em"][rand(3)])
            })
            .collect();
        mark_repeated(&mut marks);

        let rebased = rebase_chords(&prev, &next, &marks);

        assert_eq!(rebased.len(), marks.len(), "no valid occurrence is lost");
        let mut previous: Option<u32> = None;
        for chord in &rebased {
            assert!(
                chord.at as usize <= next.len(),
                "offset {} past line length {}",
                chord.at,
                next.len()
            );
            assert!(
                next.is_char_boundary(chord.at as usize),
                "offset {} splits a scalar",
                chord.at
            );
            if let Some(previous) = previous {
                assert!(
                    chord.at >= previous,
                    "offsets are sorted; distinct names may share one offset (#83)"
                );
            }
            previous = Some(chord.at);
            assert!(!chord.name.is_empty());
        }

        assert_eq!(
            rebase_chords(&next, &next, &rebased),
            rebased,
            "rebase is idempotent"
        );
        assert_eq!(rebase_chords(&next, "next", &rebased).len(), marks.len());
    }
}

// --- UTF-16 → UTF-8 (migration) ---------------------------------------------

#[test]
fn utf16_to_byte_offsets_handle_emoji_and_surrogate_pairs() {
    // "Hi 👋" is 5 UTF-16 units and 7 UTF-8 bytes; the emoji is a surrogate pair.
    let text = "Hi 👋";
    assert_eq!(
        utf16_to_byte_offsets(text, &[0, 1, 2, 3, 4, 5, 99]),
        [0, 1, 2, 3, 3, 7, 7]
    );
    assert_eq!(utf16_to_byte_offset(text, 4), 3, "round down inside a pair");
}

#[test]
fn utf16_to_byte_offsets_handle_combining_marks() {
    let text = "e\u{301}x";
    assert_eq!(utf16_to_byte_offsets(text, &[0, 1, 2, 3]), [0, 1, 3, 4]);
}

#[test]
fn utf16_to_byte_offsets_clamp_past_the_end() {
    assert_eq!(utf16_to_byte_offset("abc", 9), 3);
    assert_eq!(utf16_to_byte_offset("", 4), 0);
}

#[test]
fn byte_to_utf16_offset_inverts_on_char_boundaries() {
    let text = "Hi 👋e\u{301}";
    for at in byte_boundaries(text) {
        assert_eq!(
            utf16_to_byte_offset(text, byte_to_utf16_offset(text, at)),
            at
        );
    }
}

// --- fixtures ---------------------------------------------------------------

#[test]
fn fixtures_have_fixed_ids_and_timestamps() {
    assert_eq!(empty_song(), empty_song());
    assert_eq!(small_song(), small_song());
    assert_eq!(small_song().id, small_song().id);
    assert_eq!(small_song().sections().len(), 4);
    assert_eq!(small_song().takes.len(), 2);
    assert_eq!(
        small_song().takes[1].tags,
        vec!["solo".to_string()],
        "the fixture carries a tagged take for the tags editor"
    );
}

#[test]
fn long_song_has_two_thousand_lines() {
    let song = long_song();
    assert_eq!(song.lines.len(), 2_000);
    assert_eq!(song.sections().len(), 50);
    let marks: Vec<usize> = song
        .lines
        .iter()
        .enumerate()
        .filter(|(_, line)| line.section.is_some())
        .map(|(index, _)| index)
        .collect();
    assert_eq!(marks.len(), 50);
    assert!(marks.iter().enumerate().all(|(n, at)| *at == n * 40));
    let line_ids: std::collections::HashSet<_> = song.lines.iter().map(|line| line.id).collect();
    assert_eq!(line_ids.len(), 2_000, "every line id is unique");
}

// --- flat section marks (schema v2) ------------------------------------------

#[test]
fn section_marks_define_ranges_over_flat_lines() {
    let song = small_song();
    let sections = song.sections();
    assert_eq!(sections.len(), 4);
    let ranges: Vec<(usize, usize)> = sections.iter().map(|s| (s.start, s.end)).collect();
    assert_eq!(ranges, [(0, 2), (2, 3), (3, 5), (5, 6)]);
    assert_eq!(sections[1].kind, SectionKind::PreChorus);
    assert_eq!(sections[1].title, "Pre-Chorus");
    assert_eq!(sections[2].lines.len(), 2);
    // Marks sit on exactly the first line of each section.
    let marked: Vec<usize> = song
        .lines
        .iter()
        .enumerate()
        .filter(|(_, line)| line.section.is_some())
        .map(|(index, _)| index)
        .collect();
    assert_eq!(marked, [0, 2, 3, 5]);
    assert_eq!(song.section_of_line(4), Some(sections[2].id));
    assert_eq!(song.section_at(0).expect("verse").title, "Verse 1");
    assert_eq!(song.section(sections[3].id).expect("bridge").start, 5);
    assert_eq!(song.section_at(99), None);
}

#[test]
fn ensure_one_section_marks_line_zero_when_no_mark_exists() {
    let mut song = empty_song();
    song.lines = vec![Line::new("orphan a"), Line::new("orphan b")];
    let id = uuid::Uuid::from_u128(42);
    song.ensure_one_section_with(id);
    let mark = song.lines[0].section.as_ref().expect("line 0 marked");
    assert_eq!(mark.id, id);
    assert_eq!(mark.title, "Verse 1");
    assert_eq!(song.sections().len(), 1);
    assert_eq!(song.sections()[0].lines.len(), 2);
}

#[test]
fn ensure_one_section_moves_the_earliest_mark_to_line_zero() {
    let mut song = empty_song();
    song.lines = vec![
        Line::new("unmarked head"),
        Line {
            lyrics: "chorus line".to_string(),
            section: Some(SectionMark::new(
                uuid::Uuid::from_u128(43),
                SectionKind::Chorus,
                "Chorus",
            )),
            ..Line::default()
        },
    ];
    song.ensure_one_section();
    assert_eq!(song.sections().len(), 1);
    let mark = song.lines[0].section.as_ref().expect("mark moved");
    assert_eq!(mark.kind, SectionKind::Chorus);
    assert!(song.lines[1].section.is_none());
}

#[test]
fn add_section_appends_a_marked_empty_line() {
    let mut song = empty_song();
    let at = song.add_section(
        SectionMark::new(uuid::Uuid::from_u128(50), SectionKind::Chorus, "Chorus 1"),
        uuid::Uuid::from_u128(51),
    );
    assert_eq!(at, 1);
    assert_eq!(song.sections().len(), 2);
    assert_eq!(song.lines[at].lyrics, "");
    assert_eq!(song.lines[at].id, uuid::Uuid::from_u128(51));
    assert_eq!(song.section_at(at).expect("new").title, "Chorus 1");
}

#[test]
fn add_section_after_inserts_at_the_end_of_the_named_section() {
    let mut song = small_song();
    let verse = song.sections()[0].id;
    let at = song
        .add_section_after(
            verse,
            SectionMark::new(uuid::Uuid::from_u128(60), SectionKind::Bridge, "Bridge 1"),
            uuid::Uuid::from_u128(61),
        )
        .expect("verse exists");
    assert_eq!(at, 2, "inserted after the verse range, before Pre-Chorus");
    assert!(song.lines[at].section.is_some());
    assert_eq!(song.section_at(2).expect("new").title, "Bridge 1");
    assert_eq!(song.section_at(3).expect("pre").title, "Pre-Chorus");
}

#[test]
fn move_section_moves_its_lines_and_keeps_take_anchors() {
    let mut song = small_song();
    let sections = song.sections();
    let chorus = sections[2].id;
    let bridge = sections[3].id;
    let chorus_lines = sections[2].lines.to_vec();

    assert!(song.move_section(chorus, 0));

    let moved = song.sections();
    assert_eq!(moved[0].id, chorus);
    assert_eq!(moved[0].lines, chorus_lines.as_slice());
    assert_eq!(moved[3].id, bridge);
    assert_eq!(
        song.takes[0].section,
        Some(chorus),
        "the take stays anchored to the moved section"
    );
    assert_eq!(song.takes[0].section_snapshot, "Chorus");
}

#[test]
fn duplicate_section_clones_lines_with_new_ids_and_no_takes() {
    let mut song = small_song();
    let source = song.sections()[2].id;
    let source_index = 2;
    let source_lines = song.section(source).expect("source").lines.to_vec();
    let new_id = uuid::Uuid::from_u128(700);
    let mut line_ids =
        (0..source_lines.len()).map(|index| uuid::Uuid::from_u128(701 + index as u128));

    let duplicated = song
        .duplicate_section(
            source,
            SectionMark {
                id: new_id,
                kind: SectionKind::Chorus,
                title: "Chorus copy".to_owned(),
            },
            || line_ids.next().expect("one id per line"),
        )
        .expect("source exists");

    assert_eq!(duplicated, new_id);
    let sections = song.sections();
    let at = sections
        .iter()
        .position(|section| section.id == new_id)
        .expect("duplicate is present");
    assert_eq!(at, source_index + 1, "the copy follows the source");
    assert_eq!(sections[at].title, "Chorus copy");
    assert_eq!(sections[at].lines.len(), source_lines.len());
    for (copy, original) in sections[at].lines.iter().zip(source_lines.iter()) {
        assert_eq!(copy.lyrics, original.lyrics);
        assert_eq!(copy.chords, original.chords);
        assert_ne!(copy.id, original.id);
    }
    assert_eq!(
        sections[at].lines[0].section.as_ref().map(|m| m.id),
        Some(new_id)
    );
    assert!(
        sections[at].lines[1..]
            .iter()
            .all(|line| line.section.is_none())
    );
    assert!(
        song.takes.iter().all(|take| take.section != Some(new_id)),
        "duplicating text does not duplicate takes"
    );
}

#[test]
fn set_section_kind_updates_the_mark_only() {
    let mut song = small_song();
    let verse = song.sections()[0].id;
    assert!(song.set_section_kind(verse, SectionKind::Intro));
    assert_eq!(song.sections()[0].kind, SectionKind::Intro);
    assert_eq!(song.sections()[0].title, "Verse 1");
    assert_eq!(
        song.takes[1].section_snapshot, "Verse 1",
        "kind changes rewrite no take snapshot"
    );
    assert!(!song.set_section_kind(uuid::Uuid::from_u128(999), SectionKind::Intro));
}

#[test]
fn delete_first_section_leaves_the_next_mark_on_line_zero() {
    let mut song = small_song();
    let verse = song.sections()[0].id;
    assert!(song.delete_section(verse));
    assert_eq!(song.lines.len(), 4);
    assert_eq!(song.sections().len(), 3);
    assert_eq!(song.sections()[0].title, "Pre-Chorus");
    assert_eq!(song.lines[0].lyrics, "Half light, half light —");
    assert!(song.lines[0].section.is_some());
    // The take anchored to Verse loses its anchor but keeps its snapshot.
    assert_eq!(song.takes[1].section, None);
    assert_eq!(song.takes[1].section_snapshot, "Verse 1");
}

#[test]
fn is_empty_and_normalize_iterate_flat_lines() {
    assert!(empty_song().is_empty());
    let mut song = small_song();
    assert!(!song.is_empty());
    song.lines[4].chords = vec![Chord::new(999, " G "), Chord::new(0, "Am")];
    song.normalize();
    assert_eq!(
        song.lines[4].chords,
        vec![Chord::new(0, "Am"), Chord::new(12, "G")],
        "chords on later flat lines normalize in place"
    );
}
