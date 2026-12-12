//! Fixed fixtures for tests, scenes and the paste benchmark.
//!
//! Ids and timestamps are constants: nothing here reads the clock or generates randomness, so
//! golden tests and screen captures are stable across runs.

use uuid::Uuid;

use super::document::{Chord, Line, SCHEMA, SectionKind, SectionMark, Song, SongId, Take, TakeId};

fn id(value: u128) -> Uuid {
    Uuid::from_u128(value)
}

const EMPTY_CREATED: &str = "2026-01-02T03:04:05Z";
const SMALL_CREATED: &str = "2026-11-30T12:16:07Z";

fn mark(section: u128, kind: SectionKind, title: &str) -> SectionMark {
    SectionMark {
        id: id(section),
        kind,
        title: title.to_string(),
    }
}

fn line(line_id: u128, lyrics: &str, chords: Vec<Chord>, section: Option<SectionMark>) -> Line {
    Line {
        id: id(line_id),
        lyrics: lyrics.to_string(),
        chords,
        section,
    }
}

/// One `Verse 1` section, no lyrics, no takes: a single marked empty line.
pub fn empty_song() -> Song {
    Song {
        schema: SCHEMA,
        id: id(0x0000_0000_0000_00e0),
        name: "Untitled Song".to_string(),
        artist: None,
        created_at: EMPTY_CREATED.to_string(),
        archived_at: None,
        bpm: Some(88),
        key: None,
        capo: None,
        transpose: 0,
        time_signature: Some("4/4".to_string()),
        notes: String::new(),
        main_take: None,
        lines: vec![line(
            0x0000_0000_0000_00e2,
            "",
            Vec::new(),
            Some(mark(0x0000_0000_0000_00e1, SectionKind::Verse, "Verse 1")),
        )],
        takes: Vec::new(),
    }
}

/// Four sections, chords (including emoji and a combining mark), two takes, one main take.
pub fn small_song() -> Song {
    let song_id: SongId = id(0x0000_0000_0000_00a0);
    let verse = id(0x0000_0000_0000_00a1);
    let pre_chorus = id(0x0000_0000_0000_00a2);
    let chorus = id(0x0000_0000_0000_00a3);
    let bridge = id(0x0000_0000_0000_00a4);
    let take_one: TakeId = id(0x0000_0000_0000_00b1);
    let take_two: TakeId = id(0x0000_0000_0000_00b2);

    Song {
        schema: SCHEMA,
        id: song_id,
        name: "Half Light".to_string(),
        artist: Some("The Lantern Choir".to_string()),
        created_at: SMALL_CREATED.to_string(),
        archived_at: None,
        bpm: Some(88),
        key: Some("E".to_string()),
        capo: Some(3),
        transpose: 0,
        time_signature: Some("4/4".to_string()),
        notes: "Capo 3. Let the last line hang.".to_string(),
        main_take: Some(take_two),
        lines: vec![
            line(
                0x0000_0000_0000_00a5,
                "Did you know when you came out,",
                vec![Chord::new(0, "E/B"), Chord::new(11, "Amaj7")],
                Some(SectionMark {
                    id: verse,
                    kind: SectionKind::Verse,
                    title: "Verse 1".to_string(),
                }),
            ),
            line(
                0x0000_0000_0000_00a6,
                "covered in silver,",
                Vec::new(),
                None,
            ),
            line(
                0x0000_0000_0000_00a7,
                "Half light, half light —",
                vec![Chord::new(0, "C#m7")],
                Some(SectionMark {
                    id: pre_chorus,
                    kind: SectionKind::PreChorus,
                    title: "Pre-Chorus".to_string(),
                }),
            ),
            line(
                0x0000_0000_0000_00a8,
                "And the room keeps its own time.",
                vec![Chord::new(4, "A"), Chord::new(24, "E")],
                Some(SectionMark {
                    id: chorus,
                    kind: SectionKind::Chorus,
                    title: "Chorus".to_string(),
                }),
            ),
            line(
                0x0000_0000_0000_00a9,
                // "Hold " (5 bytes) + 👋 (4 bytes) + " on".
                "Hold 👋 on",
                vec![Chord::new(9, "Bm"), Chord::new(10, "E")],
                None,
            ),
            line(
                0x0000_0000_0000_00aa,
                // "e" + combining acute (2 bytes) + "very line".
                "e\u{301}very line",
                vec![Chord::new(3, "Em")],
                Some(SectionMark {
                    id: bridge,
                    kind: SectionKind::Bridge,
                    title: "Bridge".to_string(),
                }),
            ),
        ],
        takes: vec![
            Take {
                id: take_one,
                section: Some(chorus),
                section_snapshot: "Chorus".to_string(),
                name: None,
                number: 1,
                created_at: "2026-11-30T12:20:00Z".to_string(),
                file: "Takes/Take_1_2026-11-30T12-20-00.m4a".to_string(),
                duration: 184.2,
                trim_start: 0.0,
                trim_end: 0.0,
                tags: Vec::new(),
            },
            Take {
                id: take_two,
                section: Some(verse),
                section_snapshot: "Verse 1".to_string(),
                name: None,
                number: 2,
                created_at: "2026-11-30T12:26:00Z".to_string(),
                file: "Takes/Take_2_2026-11-30T12-26-00.m4a".to_string(),
                duration: 192.0,
                trim_start: 3.5,
                trim_end: 180.0,
                tags: vec!["solo".to_string()],
            },
        ],
    }
}

/// Fifty sections × forty lines = 2 000 lines, used by the paste/typing benchmark.
pub fn long_song() -> Song {
    const SECTION_COUNT: usize = 50;
    const LINES_PER_SECTION: usize = 40;

    let mut lines = Vec::with_capacity(SECTION_COUNT * LINES_PER_SECTION);
    for section_index in 0..SECTION_COUNT {
        let kind = if section_index % 4 == 2 {
            SectionKind::Chorus
        } else {
            SectionKind::Verse
        };
        let title = if kind == SectionKind::Chorus {
            format!("Chorus {}", section_index / 4 + 1)
        } else {
            format!("Verse {}", section_index / 4 + 1)
        };
        let section_mark = SectionMark {
            id: id(0x0000_0000_0001_0000 + section_index as u128),
            kind,
            title,
        };
        for line_index in 0..LINES_PER_SECTION {
            let number = section_index * LINES_PER_SECTION + line_index;
            let mut flat = Line {
                id: id(0x0000_0000_0002_0000 + number as u128),
                lyrics: format!("Line {number} — hold the low end, let the chorus breathe"),
                chords: Vec::new(),
                section: if line_index == 0 {
                    Some(section_mark.clone())
                } else {
                    None
                },
            };
            if number.is_multiple_of(7) {
                flat.chords.push(Chord::new(0, "Em"));
            }
            lines.push(flat);
        }
    }

    Song {
        schema: SCHEMA,
        id: id(0x0000_0000_0001_00a0),
        name: "Long Draft".to_string(),
        artist: None,
        created_at: "2026-06-01T09:00:00Z".to_string(),
        archived_at: None,
        bpm: Some(96),
        key: Some("G".to_string()),
        capo: None,
        transpose: 0,
        time_signature: Some("6/8".to_string()),
        notes: String::new(),
        main_take: None,
        lines,
        takes: Vec::new(),
    }
}
