//! Document value model — `Song` → `Section` → `Line` → `Chord`, plus `Take`.
//!
//! This is the M9 shape from the Swift app (`Domain/Document/SongDocument.swift`) with one
//! representation change: chord offsets are **UTF-8 byte** offsets into `Line::lyrics`, not
//! UTF-16 code units. Conversions happen once, in the store migration (see [`super::chords`]).
//!
//! Pure values only: no filesystem, no clock, no Rune types. Every derived rule lives in a
//! sibling module (`naming`, `trim`, `export`, `chords`) so each rule plus its test reads as one
//! unit.

use serde::{Deserialize, Serialize};
use uuid::Uuid;

pub type SongId = Uuid;
pub type SectionId = Uuid;
pub type TakeId = Uuid;

/// RFC3339 timestamp. Time is data here; the clock is injected by the caller.
pub type Timestamp = String;

/// Document schema version, written on every [`Song`]. A bump needs a converter and a fixture.
pub const SCHEMA: u32 = 1;

const fn default_schema() -> u32 {
    SCHEMA
}

/// Section taxonomy. The Swift `SectionType` raw value is the display name, including the
/// hyphenated `Pre-Chorus`.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum SectionKind {
    Intro,
    #[default]
    Verse,
    #[serde(
        rename = "Pre-Chorus",
        alias = "PreChorus",
        alias = "pre-chorus",
        alias = "pre_chorus"
    )]
    PreChorus,
    Chorus,
    Bridge,
    Outro,
    Custom,
}

impl SectionKind {
    pub const ALL: [SectionKind; 7] = [
        SectionKind::Intro,
        SectionKind::Verse,
        SectionKind::PreChorus,
        SectionKind::Chorus,
        SectionKind::Bridge,
        SectionKind::Outro,
        SectionKind::Custom,
    ];

    /// Display name, matching the Swift raw value.
    pub fn display_name(self) -> &'static str {
        match self {
            SectionKind::Intro => "Intro",
            SectionKind::Verse => "Verse",
            SectionKind::PreChorus => "Pre-Chorus",
            SectionKind::Chorus => "Chorus",
            SectionKind::Bridge => "Bridge",
            SectionKind::Outro => "Outro",
            SectionKind::Custom => "Custom",
        }
    }
}

/// One song document. The store writes exactly one of these per song as `song.json`.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Song {
    #[serde(default = "default_schema")]
    pub schema: u32,
    pub id: SongId,
    #[serde(default)]
    pub name: String,
    #[serde(default)]
    pub created_at: Timestamp,
    #[serde(default)]
    pub archived_at: Option<Timestamp>,
    /// 40..=240 when present.
    #[serde(default)]
    pub bpm: Option<u16>,
    /// `"C"`, `"Eb"`, …
    #[serde(default)]
    pub key: Option<String>,
    /// 0..=12.
    #[serde(default)]
    pub capo: Option<u8>,
    /// `"4/4"`, `"3/4"`, `"6/8"`, `"12/8"`, `"2/4"`.
    #[serde(default)]
    pub time_signature: Option<String>,
    /// Song-level scratchpad. Notes are never part of the lyric flow.
    #[serde(default)]
    pub notes: String,
    #[serde(default)]
    pub main_take: Option<TakeId>,
    #[serde(default)]
    pub sections: Vec<Section>,
    #[serde(default)]
    pub takes: Vec<Take>,
}

impl Song {
    /// A new song with the shipped defaults (blank name aside) and one `Verse 1` section.
    ///
    /// The id and timestamp are passed in: the domain never generates ids or reads the clock.
    pub fn new(id: SongId, name: impl Into<String>, created_at: Timestamp) -> Self {
        let mut song = Self {
            schema: SCHEMA,
            id,
            name: name.into(),
            created_at,
            archived_at: None,
            bpm: Some(88),
            key: None,
            capo: None,
            time_signature: Some("4/4".to_string()),
            notes: String::new(),
            main_take: None,
            sections: Vec::new(),
            takes: Vec::new(),
        };
        song.ensure_one_section();
        song
    }

    /// Invariant: a document always has at least one section. Empty → `Verse 1`.
    ///
    /// The synthesized section uses the nil id because the domain does not own randomness; call
    /// [`Song::ensure_one_section_with`] when the caller can supply a stable id.
    pub fn ensure_one_section(&mut self) {
        self.ensure_one_section_with(SectionId::nil());
    }

    pub fn ensure_one_section_with(&mut self, id: SectionId) {
        if self.sections.is_empty() {
            self.sections.push(Section {
                id,
                kind: SectionKind::Verse,
                title: "Verse 1".to_string(),
                lines: Vec::new(),
            });
        }
    }

    pub fn section(&self, id: SectionId) -> Option<&Section> {
        self.sections.iter().find(|section| section.id == id)
    }

    pub fn section_mut(&mut self, id: SectionId) -> Option<&mut Section> {
        self.sections.iter_mut().find(|section| section.id == id)
    }

    /// True when no line has lyrics and the notes are blank after trimming.
    pub fn is_empty(&self) -> bool {
        self.sections
            .iter()
            .all(|section| section.lines.iter().all(|line| line.lyrics.is_empty()))
            && self.notes.trim().is_empty()
    }

    /// Rename a section and rewrite the snapshot on every take that starts there.
    ///
    /// The title is trimmed; a blank title is refused, matching `M9Store.updateSection`.
    /// Returns whether the section existed.
    pub fn rename_section(&mut self, id: SectionId, title: &str) -> bool {
        let clean = title.trim();
        if clean.is_empty() {
            return false;
        }
        let Some(section) = self.section_mut(id) else {
            return false;
        };
        section.title = clean.to_string();
        for take in &mut self.takes {
            if take.section == Some(id) {
                take.section_snapshot = clean.to_string();
            }
        }
        true
    }

    /// Delete a section. The last section is refused; takes anchored there lose their anchor but
    /// keep their snapshot, so the derived name survives (`M9Store.deleteSection`).
    pub fn delete_section(&mut self, id: SectionId) -> bool {
        if self.sections.len() <= 1 {
            return false;
        }
        let before = self.sections.len();
        self.sections.retain(|section| section.id != id);
        if self.sections.len() == before {
            return false;
        }
        for take in &mut self.takes {
            if take.section == Some(id) {
                take.section = None;
            }
        }
        true
    }

    /// Normalize every line's chords. Editors run this before persisting.
    pub fn normalize(&mut self) {
        for section in &mut self.sections {
            section.normalize();
        }
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Section {
    pub id: SectionId,
    #[serde(default)]
    pub kind: SectionKind,
    #[serde(default)]
    pub title: String,
    #[serde(default)]
    pub lines: Vec<Line>,
}

impl Section {
    pub fn new(id: SectionId, kind: SectionKind, title: impl Into<String>) -> Self {
        Self {
            id,
            kind,
            title: title.into(),
            lines: Vec::new(),
        }
    }

    pub fn normalize(&mut self) {
        for line in &mut self.lines {
            line.normalize_chords();
        }
    }
}

/// One lyric line with its chord anchors.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Line {
    #[serde(default)]
    pub lyrics: String,
    #[serde(default)]
    pub chords: Vec<Chord>,
}

impl Line {
    pub fn new(lyrics: impl Into<String>) -> Self {
        Self {
            lyrics: lyrics.into(),
            chords: Vec::new(),
        }
    }
}

/// A chord riding one lyric character.
#[derive(Clone, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct Chord {
    /// UTF-8 **byte** offset into the owning line's lyrics. Clamped to `0..=len`.
    #[serde(default)]
    pub at: u32,
    /// Chord symbol as typed, e.g. `"E/B"` or `"Amaj7"`.
    #[serde(default)]
    pub name: String,
}

impl Chord {
    pub fn new(at: u32, name: impl Into<String>) -> Self {
        Self {
            at,
            name: name.into(),
        }
    }
}

/// A recorded take. `section` is the anchor (nullable after a section delete); the display name
/// is derived from `section_snapshot` + `number`, never stored.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Take {
    pub id: TakeId,
    #[serde(default)]
    pub section: Option<SectionId>,
    #[serde(default)]
    pub section_snapshot: String,
    /// Song-wide recording order: `max + 1`, gaps are never reused.
    #[serde(default)]
    pub number: u16,
    #[serde(default)]
    pub created_at: Timestamp,
    /// Path relative to the song directory, e.g. `Takes/Take_5_2026-11-30T12-16-07.m4a`.
    #[serde(default)]
    pub file: String,
    /// Measured from the finished audio file.
    #[serde(default)]
    pub duration: f64,
    #[serde(default)]
    pub trim_start: f64,
    /// Absolute seconds in the file. Zero or less means "end of file".
    #[serde(default)]
    pub trim_end: f64,
}
