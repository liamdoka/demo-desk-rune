//! Document value model — `Song` → flat `Line`s carrying optional section marks → `Chord`, plus
//! `Take`.
//!
//! Schema v2 replaced the v1 container tree (`Section { lines }`) with flat lines: every line has
//! exactly one owner, and the line that starts a section carries a [`SectionMark`]. The text
//! buffer can therefore be authoritative — joining or splitting paragraphs inside a section never
//! shifts a later section's lines, because there are no per-section line counts to rebuild.
//! Schema v3 adds [`Song::transpose`]; chord names remain stored in the written key.
//!
//! Chord offsets are **UTF-8 byte** offsets into `Line::lyrics`, not UTF-16 code units.
//! Conversions happen once, in the store migration (see [`super::chords`]).
//!
//! Pure values only: no filesystem, no clock, no Rune types. Every derived rule lives in a
//! sibling module (`naming`, `trim`, `export`, `chords`) so each rule plus its test reads as one
//! unit.

use serde::{Deserialize, Serialize};
use uuid::Uuid;

pub type SongId = Uuid;
pub type SectionId = Uuid;
pub type LineId = Uuid;
pub type TakeId = Uuid;

/// RFC3339 timestamp. Time is data here; the clock is injected by the caller.
pub type Timestamp = String;

/// Document schema version, written on every [`Song`]. A bump needs a converter and a fixture.
pub const SCHEMA: u32 = 3;

/// Snapshot written on a take recorded for (or reassigned to) the whole song rather than one
/// section. A `None` section anchor means "Entire song".
pub const ENTIRE_SONG: &str = "Entire song";

const fn default_schema() -> u32 {
    SCHEMA
}

/// Section kinds written to song documents.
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

    /// Human-readable section type.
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

/// Where a section starts: carried on exactly the line that opens the section.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct SectionMark {
    pub id: SectionId,
    #[serde(default)]
    pub kind: SectionKind,
    #[serde(default)]
    pub title: String,
}

impl SectionMark {
    #[cfg(test)]
    pub fn new(id: SectionId, kind: SectionKind, title: impl Into<String>) -> Self {
        Self {
            id,
            kind,
            title: title.into(),
        }
    }
}

/// One lyric line with its chord anchors and, on a section's first line, its section mark.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Line {
    #[serde(default)]
    pub id: LineId,
    #[serde(default)]
    pub lyrics: String,
    #[serde(default)]
    pub chords: Vec<Chord>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub section: Option<SectionMark>,
}

impl Default for Line {
    fn default() -> Self {
        Self {
            id: LineId::nil(),
            lyrics: String::new(),
            chords: Vec::new(),
            section: None,
        }
    }
}

impl Line {
    /// An unmarked line with the nil id: the domain owns no randomness, so callers that need a
    /// stable id assign `LineId::new_v4()` at the edit/store boundary.
    #[cfg(test)]
    pub fn new(lyrics: impl Into<String>) -> Self {
        Self {
            id: LineId::nil(),
            lyrics: lyrics.into(),
            chords: Vec::new(),
            section: None,
        }
    }

    /// A line carrying `mark` (and therefore starting a section).
    pub fn marked(lyrics: impl Into<String>, mark: SectionMark) -> Self {
        Self {
            id: LineId::nil(),
            lyrics: lyrics.into(),
            chords: Vec::new(),
            section: Some(mark),
        }
    }
}

/// A read-only view of one section: the range from its marked line to the line before the next
/// mark. Views are derived, never serialized as the document.
#[derive(Debug, PartialEq)]
pub struct SectionView<'a> {
    pub id: SectionId,
    pub kind: SectionKind,
    pub title: &'a str,
    /// Index of the marked (first) line.
    pub start: usize,
    /// One past the section's last line.
    pub end: usize,
    pub lines: &'a [Line],
}

/// One song document. The store writes exactly one of these per song as `song.json`.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Song {
    #[serde(default = "default_schema")]
    pub schema: u32,
    pub id: SongId,
    #[serde(default)]
    pub name: String,
    /// Performing artist, when the user recorded one.
    #[serde(default)]
    pub artist: Option<String>,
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
    /// Semitones the chart is displayed above its written key. Stored chords stay in that
    /// written key; this is applied at the view and input boundary.
    #[serde(default)]
    pub transpose: i8,
    /// `"4/4"`, `"3/4"`, `"6/8"`, `"12/8"`, `"2/4"`.
    #[serde(default)]
    pub time_signature: Option<String>,
    /// Song-level scratchpad. Notes are never part of the lyric flow.
    #[serde(default)]
    pub notes: String,
    #[serde(default)]
    pub main_take: Option<TakeId>,
    /// Flat lyric lines in document order. At least one line, and the first carries a mark.
    #[serde(default)]
    pub lines: Vec<Line>,
    #[serde(default)]
    pub takes: Vec<Take>,
}

impl Song {
    /// A new song with one `Verse 1` section.
    ///
    /// The id and timestamp are passed in: the domain never generates ids or reads the clock.
    pub fn new(id: SongId, name: impl Into<String>, created_at: Timestamp) -> Self {
        let mut song = Self {
            schema: SCHEMA,
            id,
            name: name.into(),
            artist: None,
            created_at,
            archived_at: None,
            bpm: Some(88),
            key: None,
            capo: None,
            transpose: 0,
            time_signature: Some("4/4".to_string()),
            notes: String::new(),
            main_take: None,
            lines: Vec::new(),
            takes: Vec::new(),
        };
        song.ensure_one_section();
        song
    }

    /// Invariant: a document always has at least one line, and its first line carries a section
    /// mark. Empty → one marked empty `Verse 1` line.
    ///
    /// The synthesized section uses the nil id because the domain does not own randomness; call
    /// [`Song::ensure_one_section_with`] when the caller can supply a stable id.
    pub fn ensure_one_section(&mut self) {
        self.ensure_one_section_with(SectionId::nil());
    }

    pub fn ensure_one_section_with(&mut self, id: SectionId) {
        if self.lines.is_empty() {
            self.lines.push(Line::marked(
                "",
                SectionMark {
                    id,
                    kind: SectionKind::Verse,
                    title: "Verse 1".to_string(),
                },
            ));
            return;
        }
        if self.lines[0].section.is_some() {
            return;
        }
        // The first line is unmarked. If a later line carries the earliest mark, move that mark
        // to line 0 (the orphan prefix joins that section) rather than inventing a `Verse 1`
        // above it; otherwise mark line 0 with the supplied id.
        if let Some((later, _)) = self
            .lines
            .iter()
            .enumerate()
            .skip(1)
            .find(|(_, line)| line.section.is_some())
        {
            let mark = self.lines[later].section.take();
            self.lines[0].section = mark;
        } else {
            self.lines[0].section = Some(SectionMark {
                id,
                kind: SectionKind::Verse,
                title: "Verse 1".to_string(),
            });
        }
    }

    /// Every section, in document order, as a range view over [`Song::lines`].
    pub fn sections(&self) -> Vec<SectionView<'_>> {
        let starts: Vec<usize> = self
            .lines
            .iter()
            .enumerate()
            .filter(|(_, line)| line.section.is_some())
            .map(|(index, _)| index)
            .collect();
        starts
            .iter()
            .enumerate()
            .filter_map(|(index, &start)| {
                let end = starts.get(index + 1).copied().unwrap_or(self.lines.len());
                let mark = self.lines[start].section.as_ref()?;
                Some(SectionView {
                    id: mark.id,
                    kind: mark.kind,
                    title: &mark.title,
                    start,
                    end,
                    lines: &self.lines[start..end],
                })
            })
            .collect()
    }

    /// The section with `id`, as a range view.
    pub fn section(&self, id: SectionId) -> Option<SectionView<'_>> {
        self.sections().into_iter().find(|view| view.id == id)
    }

    /// The section owning `line` (a flat line index), if that line belongs to one.
    #[cfg(test)]
    pub fn section_at(&self, line: usize) -> Option<SectionView<'_>> {
        let start = self
            .lines
            .iter()
            .enumerate()
            .take(line + 1)
            .filter(|(_, candidate)| candidate.section.is_some())
            .map(|(index, _)| index)
            .next_back()?;
        let end = self
            .lines
            .iter()
            .enumerate()
            .skip(start + 1)
            .find(|(_, candidate)| candidate.section.is_some())
            .map(|(index, _)| index)
            .unwrap_or(self.lines.len());
        if line >= end {
            return None;
        }
        let mark = self.lines[start].section.as_ref()?;
        Some(SectionView {
            id: mark.id,
            kind: mark.kind,
            title: &mark.title,
            start,
            end,
            lines: &self.lines[start..end],
        })
    }

    /// The id of the section owning `line`, if any.
    #[cfg(test)]
    pub fn section_of_line(&self, line: usize) -> Option<SectionId> {
        self.section_at(line).map(|view| view.id)
    }

    fn section_mark_mut(&mut self, id: SectionId) -> Option<&mut SectionMark> {
        self.lines
            .iter_mut()
            .filter_map(|line| line.section.as_mut())
            .find(|mark| mark.id == id)
    }

    /// Append a new section: a marked empty line at the end of the document. `line_id` is minted
    /// by the caller (the domain owns no randomness). Returns the new line's index.
    pub fn add_section(&mut self, mark: SectionMark, line_id: LineId) -> usize {
        self.lines.push(Line {
            id: line_id,
            lyrics: String::new(),
            chords: Vec::new(),
            section: Some(mark),
        });
        self.lines.len() - 1
    }

    /// Insert a new section at the end of section `after`: a marked empty line just before the
    /// next section (or at the end). Returns the new line's index.
    #[cfg(test)]
    pub fn add_section_after(
        &mut self,
        after: SectionId,
        mark: SectionMark,
        line_id: LineId,
    ) -> Option<usize> {
        let view = self.section(after)?;
        let at = view.end;
        self.lines.insert(
            at,
            Line {
                id: line_id,
                lyrics: String::new(),
                chords: Vec::new(),
                section: Some(mark),
            },
        );
        Some(at)
    }

    /// Duplicate section `id` immediately after itself. The caller supplies the new mark (with
    /// its new section id and title) and a source of fresh line ids. Takes are intentionally not
    /// copied: they belong to the original performance, not the duplicated text.
    pub fn duplicate_section(
        &mut self,
        id: SectionId,
        mark: SectionMark,
        mut line_id: impl FnMut() -> LineId,
    ) -> Option<SectionId> {
        let (start, end) = {
            let view = self.section(id)?;
            (view.start, view.end)
        };
        let mut block = self.lines[start..end].to_vec();
        for line in &mut block {
            line.id = line_id();
            line.section = None;
        }
        let first = block.first_mut()?;
        let new_id = mark.id;
        first.section = Some(mark);
        self.lines.splice(end..end, block);
        Some(new_id)
    }

    /// Move section `id` to final zero-based index `to` in the section order, carrying its whole
    /// line block, marks and chord anchors with it. Returns whether anything moved.
    pub fn move_section(&mut self, id: SectionId, to: usize) -> bool {
        let views: Vec<(SectionId, usize, usize)> = self
            .sections()
            .into_iter()
            .map(|view| (view.id, view.start, view.end))
            .collect();
        let Some(from) = views.iter().position(|(section, _, _)| *section == id) else {
            return false;
        };
        let to = to.min(views.len().saturating_sub(1));
        if from == to {
            return false;
        }
        let (_, start, end) = views[from];
        let block: Vec<Line> = self.lines.drain(start..end).collect();
        let at = self
            .sections()
            .into_iter()
            .nth(to)
            .map(|view| view.start)
            .unwrap_or(self.lines.len());
        self.lines.splice(at..at, block);
        true
    }

    /// True when no line has lyrics and the notes are blank after trimming.
    #[cfg(test)]
    pub fn is_empty(&self) -> bool {
        self.lines.iter().all(|line| line.lyrics.is_empty()) && self.notes.trim().is_empty()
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
        let Some(mark) = self.section_mark_mut(id) else {
            return false;
        };
        mark.title = clean.to_string();
        for take in &mut self.takes {
            if take.section == Some(id) {
                take.section_snapshot = clean.to_string();
            }
        }
        true
    }

    /// Change a section's kind. Metadata only: takes keep their snapshots, as the shipped kind
    /// picker renamed nothing.
    pub fn set_section_kind(&mut self, id: SectionId, kind: SectionKind) -> bool {
        let Some(mark) = self.section_mark_mut(id) else {
            return false;
        };
        mark.kind = kind;
        true
    }

    /// Delete a section: its marked line and every line the section owns. The last section is
    /// refused; takes anchored there lose their anchor but keep their snapshot, so the derived
    /// name survives (`M9Store.deleteSection`). When the first section goes, the next marked
    /// line becomes line 0 already carrying its own mark.
    pub fn delete_section(&mut self, id: SectionId) -> bool {
        let view = self.section(id);
        let Some(view) = view else {
            return false;
        };
        if self.sections().len() <= 1 {
            return false;
        }
        self.lines.drain(view.start..view.end);
        for take in &mut self.takes {
            if take.section == Some(id) {
                take.section = None;
            }
        }
        true
    }

    /// Anchor a take to a section, or clear the anchor back to "Entire song".
    ///
    /// `Some(id)` copies that section's *current* title into the take's snapshot; `None` clears
    /// the anchor and snapshots [`ENTIRE_SONG`]. Returns `false` — changing nothing — when the
    /// take does not exist, or when `Some(id)` names a section this song does not have.
    pub fn set_take_section(&mut self, take: TakeId, section: Option<SectionId>) -> bool {
        let snapshot = match section {
            Some(id) => {
                let Some(view) = self.section(id) else {
                    return false;
                };
                view.title.to_string()
            }
            None => ENTIRE_SONG.to_string(),
        };
        let Some(take) = self.takes.iter_mut().find(|candidate| candidate.id == take) else {
            return false;
        };
        take.section = section;
        take.section_snapshot = snapshot;
        true
    }

    /// Replace a take's tags with their normalized form (see `normalize_take_tags` in
    /// [`super::naming`]). Returns `false` when the take does not exist.
    pub fn set_take_tags(&mut self, take: TakeId, tags: Vec<String>) -> bool {
        let normalized = super::normalize_take_tags(tags);
        let Some(take) = self.takes.iter_mut().find(|candidate| candidate.id == take) else {
            return false;
        };
        take.tags = normalized;
        true
    }

    /// Set a take's optional custom name, normalized by [`super::normalize_take_name`]. A
    /// blank name clears the override and restores the derived display name. Returns `false`
    /// when the take does not exist.
    pub fn set_take_name(&mut self, take: TakeId, name: Option<String>) -> bool {
        let normalized = name.and_then(|name| super::normalize_take_name(&name));
        let Some(take) = self.takes.iter_mut().find(|candidate| candidate.id == take) else {
            return false;
        };
        take.name = normalized;
        true
    }

    /// Normalize every line's chords. Editors run this before persisting.
    pub fn normalize(&mut self) {
        for line in &mut self.lines {
            line.normalize_chords();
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
    /// An additional occurrence of the same symbol at a shared anchor. Older documents
    /// omit this; unmarked duplicates are treated as redundant during normalization.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub(crate) repeated: bool,
}

impl Chord {
    pub fn new(at: u32, name: impl Into<String>) -> Self {
        Self {
            at,
            name: name.into(),
            repeated: false,
        }
    }

    pub(crate) fn with_offset(mut self, at: u32) -> Self {
        self.at = at;
        self
    }
}

/// A recorded take. `section` is the anchor (`None` means "Entire song", or a deleted section
/// whose snapshot was kept); an optional custom `name` overrides the derived
/// `section_snapshot` + `number` display name.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Take {
    pub id: TakeId,
    #[serde(default)]
    pub section: Option<SectionId>,
    #[serde(default)]
    pub section_snapshot: String,
    /// Optional custom display name. `None` keeps the derived `"<section> (take N)"` name;
    /// `set_take_name` normalizes and clears blanks. Documents written before names existed
    /// deserialize with `None`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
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
    /// Free-form labels for the take, normalized by `normalize_take_tags` (trimmed, one leading
    /// `#` stripped, lowercased, de-duplicated; at most 12 tags of at most 24 chars). Documents
    /// written before tags existed deserialize with an empty list.
    #[serde(default)]
    pub tags: Vec<String>,
}
