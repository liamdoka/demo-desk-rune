//! Fixed fixtures for tests, scenes and the paste benchmark.
//!
//! Ids and timestamps are constants: nothing here reads the clock or generates randomness, so
//! golden tests and screen captures are stable across runs.

use uuid::Uuid;

use super::document::{Chord, Line, SCHEMA, Section, SectionKind, Song, SongId, Take, TakeId};

fn id(value: u128) -> Uuid {
    Uuid::from_u128(value)
}

const EMPTY_CREATED: &str = "2026-01-02T03:04:05Z";
const SMALL_CREATED: &str = "2026-11-30T12:16:07Z";

/// One `Verse 1` section, no lyrics, no takes.
pub fn empty_song() -> Song {
    Song {
        schema: SCHEMA,
        id: id(0x0000_0000_0000_00e0),
        name: "Untitled Song".to_string(),
        created_at: EMPTY_CREATED.to_string(),
        archived_at: None,
        bpm: Some(88),
        key: None,
        capo: None,
        time_signature: Some("4/4".to_string()),
        notes: String::new(),
        main_take: None,
        sections: vec![Section {
            id: id(0x0000_0000_0000_00e1),
            kind: SectionKind::Verse,
            title: "Verse 1".to_string(),
            lines: Vec::new(),
        }],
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
        created_at: SMALL_CREATED.to_string(),
        archived_at: None,
        bpm: Some(88),
        key: Some("E".to_string()),
        capo: Some(3),
        time_signature: Some("4/4".to_string()),
        notes: "Capo 3. Let the last line hang.".to_string(),
        main_take: Some(take_two),
        sections: vec![
            Section {
                id: verse,
                kind: SectionKind::Verse,
                title: "Verse 1".to_string(),
                lines: vec![
                    Line {
                        lyrics: "Did you know when you came out,".to_string(),
                        chords: vec![Chord::new(0, "E/B"), Chord::new(11, "Amaj7")],
                    },
                    Line::new("covered in silver,"),
                ],
            },
            Section {
                id: pre_chorus,
                kind: SectionKind::PreChorus,
                title: "Pre-Chorus".to_string(),
                lines: vec![Line {
                    lyrics: "Half light, half light —".to_string(),
                    chords: vec![Chord::new(0, "C#m7")],
                }],
            },
            Section {
                id: chorus,
                kind: SectionKind::Chorus,
                title: "Chorus".to_string(),
                lines: vec![
                    Line {
                        lyrics: "And the room keeps its own time.".to_string(),
                        chords: vec![Chord::new(4, "A"), Chord::new(24, "E")],
                    },
                    Line {
                        // "Hold " (5 bytes) + 👋 (4 bytes) + " on".
                        lyrics: "Hold 👋 on".to_string(),
                        chords: vec![Chord::new(9, "Bm"), Chord::new(10, "E")],
                    },
                ],
            },
            Section {
                id: bridge,
                kind: SectionKind::Bridge,
                title: "Bridge".to_string(),
                lines: vec![Line {
                    // "e" + combining acute (2 bytes) + "very line".
                    lyrics: "e\u{301}very line".to_string(),
                    chords: vec![Chord::new(3, "Em")],
                }],
            },
        ],
        takes: vec![
            Take {
                id: take_one,
                section: Some(chorus),
                section_snapshot: "Chorus".to_string(),
                number: 1,
                created_at: "2026-11-30T12:20:00Z".to_string(),
                file: "Takes/Take_1_2026-11-30T12-20-00.m4a".to_string(),
                duration: 184.2,
                trim_start: 0.0,
                trim_end: 0.0,
            },
            Take {
                id: take_two,
                section: Some(verse),
                section_snapshot: "Verse 1".to_string(),
                number: 2,
                created_at: "2026-11-30T12:26:00Z".to_string(),
                file: "Takes/Take_2_2026-11-30T12-26-00.m4a".to_string(),
                duration: 192.0,
                trim_start: 3.5,
                trim_end: 180.0,
            },
        ],
    }
}

/// Fifty sections × forty lines = 2 000 lines, used by the paste/typing benchmark (U10).
pub fn long_song() -> Song {
    const SECTION_COUNT: usize = 50;
    const LINES_PER_SECTION: usize = 40;

    let mut sections = Vec::with_capacity(SECTION_COUNT);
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
        let mut section = Section::new(
            id(0x0000_0000_0001_0000 + section_index as u128),
            kind,
            title,
        );
        section.lines = (0..LINES_PER_SECTION)
            .map(|line_index| {
                let number = section_index * LINES_PER_SECTION + line_index;
                let mut line = Line::new(format!(
                    "Line {number} — hold the low end, let the chorus breathe"
                ));
                if number.is_multiple_of(7) {
                    line.chords.push(Chord::new(0, "Em"));
                }
                line
            })
            .collect();
        sections.push(section);
    }

    Song {
        schema: SCHEMA,
        id: id(0x0000_0000_0001_00a0),
        name: "Long Draft".to_string(),
        created_at: "2026-06-01T09:00:00Z".to_string(),
        archived_at: None,
        bpm: Some(96),
        key: Some("G".to_string()),
        capo: None,
        time_signature: Some("6/8".to_string()),
        notes: String::new(),
        main_take: None,
        sections,
        takes: Vec::new(),
    }
}
