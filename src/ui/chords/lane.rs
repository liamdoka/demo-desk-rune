//! Chord chips and section rules.
//!
//! Rune's shaped visual rows position the lane and anchor interactions; placement and dragging
//! measure the glyph prefix within a row to find the nearest character.

use std::cell::RefCell;
use std::rc::Rc;

use rune::text::{Affinity, RichLayoutOptions, measure, measure_lines_with};
use rune::{Color, Cx, El, TextHighlight, TextStyle, col, el, row, text};

use crate::app::AppState;
use crate::domain::ChordDisplay;
use crate::theme::{self, SheetMetrics, metrics};

use super::DragState;
use crate::ui::sheet::{ANCHOR, paragraph_starts};

/// Padding between adjacent chord chips.
pub(super) const COLLISION_PAD: f32 = 2.0;
/// Horizontal gap between pills fanned from one chord offset (#83), in points.
pub(super) const CLUSTER_GAP: f32 = 4.0;

/// One paragraph and the line it belongs to. Paragraph indices are global (`\n`-delimited),
/// while chord offsets are relative to the line's lyrics. `line` is the flat `Song::lines`
/// index (the same number as `paragraph` while the sheet is in sync) and is the source of
/// truth for addressing a line; `section` identifies the owning mark for colouring.
#[derive(Clone, Copy, Debug)]
pub(super) struct LineSlot {
    pub paragraph: usize,
    pub line: usize,
    pub section: usize,
    pub start: usize,
    pub end: usize,
    pub lyrics_start: usize,
}

pub(super) fn line_slots(s: &AppState) -> Vec<LineSlot> {
    let Some(song) = s.doc.song.as_ref() else {
        return Vec::new();
    };
    let text = &s.doc.edit.text;
    let starts = paragraph_starts(text);
    let mut slots = Vec::new();
    let mut section_index: Option<usize> = None;
    for (line, lyric_line) in song.lines.iter().enumerate() {
        if lyric_line.section.is_some() {
            section_index = Some(section_index.map_or(0, |index| index + 1));
        }
        let Some(&start) = starts.get(line) else {
            return slots;
        };
        let end = starts
            .get(line + 1)
            .map(|next| next.saturating_sub(1))
            .unwrap_or(text.len())
            .min(text.len())
            .max(start);
        let lyrics_start = if text
            .get(start..end)
            .is_some_and(|paragraph_text| paragraph_text.starts_with(ANCHOR))
        {
            start + ANCHOR.len_utf8()
        } else {
            start
        };
        slots.push(LineSlot {
            paragraph: line,
            line,
            section: section_index.unwrap_or(0),
            start,
            end,
            lyrics_start,
        });
    }
    slots
}

pub(super) fn slot_for(s: &AppState, paragraph: usize) -> Option<LineSlot> {
    line_slots(s)
        .into_iter()
        .find(|slot| slot.paragraph == paragraph)
}

pub(super) fn line_text<'a>(text: &'a str, slot: &LineSlot) -> &'a str {
    text.get(slot.lyrics_start..slot.end).unwrap_or("")
}

/// One displayed part of a saved line. The range uses lyric-relative bytes; only the last
/// row owns the saved line's append slot.
#[derive(Clone, Copy, Debug)]
pub(super) struct VisualRow {
    pub paragraph: usize,
    pub start: usize,
    pub end: usize,
}

#[derive(Clone, Copy)]
pub(super) struct FieldGeometry {
    pub window_x: f32,
    pub field_width: f32,
    pub wrap_width: Option<f32>,
}

/// One visual row from Rune's shaped text layout, positioned relative to the field's top-left.
#[derive(Clone, Copy, Debug, PartialEq)]
struct CachedRow {
    paragraph: usize,
    start: usize,
    end: usize,
    y: f32,
}

/// The view-side inputs that determine Rune's visual row geometry for the lyric field.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct RowSignals {
    text_generation: u64,
    text_scale: u32,
    mono: bool,
    wrap: bool,
}

/// The layout the cached rows were queried for, including the field width.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct RowKey {
    signals: RowSignals,
    width: u32,
}

/// Rune-derived visual rows for the current field layout. The view uses these once the query
/// lands, instead of relying on its own re-measured wrap partition for placement.
#[derive(Default)]
pub(crate) struct RowGeometry {
    key: Option<RowKey>,
    generation: u64,
    rows: Vec<CachedRow>,
}

impl RowGeometry {
    fn matches(&self, key: RowKey) -> bool {
        self.key == Some(key) && !self.rows.is_empty()
    }

    #[cfg(test)]
    pub(super) fn cached_rows(&self) -> Vec<(usize, usize, usize)> {
        self.rows
            .iter()
            .map(|row| (row.paragraph, row.start, row.end))
            .collect()
    }
}

fn row_signals(s: &AppState) -> RowSignals {
    RowSignals {
        text_generation: s.doc.text_generation,
        text_scale: s.text_scale.max(0.0).to_bits(),
        mono: s.mono_lyrics,
        wrap: s.wrap_lyrics,
    }
}

fn row_key(s: &AppState, width: f32) -> RowKey {
    RowKey {
        signals: row_signals(s),
        width: width.max(0.0).to_bits(),
    }
}

/// The Rune-derived visual row containing lyric-relative byte `rel`, when the cached layout
/// still matches this field.
pub(super) fn cached_row(
    s: &AppState,
    geometry: FieldGeometry,
    paragraph: usize,
    rel: usize,
    line_len: usize,
) -> Option<VisualRow> {
    if !s
        .chords
        .row_geometry
        .matches(row_key(s, geometry.field_width))
    {
        return None;
    }
    s.chords.row_geometry.rows.iter().find_map(|row| {
        if row.paragraph != paragraph {
            return None;
        }
        let visual = VisualRow {
            paragraph,
            start: row.start,
            end: row.end,
        };
        visual.contains(rel, line_len).then_some(visual)
    })
}

#[derive(Clone, Copy)]
struct RowSlot {
    paragraph: usize,
    lyrics_start: usize,
    lyrics_len: usize,
}

struct PendingPart {
    rects: Vec<[f32; 4]>,
    starts: Vec<Option<usize>>,
    slot: RowSlot,
    remaining: usize,
}

struct GeometryBuild {
    generation: u64,
    total: usize,
    finished: usize,
    origin_y: f32,
    done: Vec<Vec<CachedRow>>,
    pending: Vec<Option<PendingPart>>,
}

impl GeometryBuild {
    fn complete_part(&mut self, index: usize) {
        let Some(part) = self.pending[index].take() else {
            return;
        };
        let len = part.slot.lyrics_len;
        let mut starts: Vec<usize> = part
            .starts
            .iter()
            .enumerate()
            .map(|(row, start)| {
                if row == 0 {
                    0
                } else {
                    start.unwrap_or(0).min(len)
                }
            })
            .collect();
        for row in 1..starts.len() {
            starts[row] = starts[row].max(starts[row - 1]);
        }
        let mut rows = Vec::with_capacity(part.rects.len());
        for (row, rect) in part.rects.iter().enumerate() {
            let end = starts.get(row + 1).copied().unwrap_or(len).min(len);
            rows.push(CachedRow {
                paragraph: part.slot.paragraph,
                start: starts[row],
                end: end.max(starts[row]),
                y: rect[1] - self.origin_y,
            });
        }
        self.done[index] = rows;
        self.finished += 1;
    }

    fn take_rows_if_complete(&mut self) -> Option<Vec<CachedRow>> {
        if self.finished != self.total {
            return None;
        }
        Some(
            std::mem::take(&mut self.done)
                .into_iter()
                .flatten()
                .collect(),
        )
    }
}

fn commit_geometry(s: &mut AppState, generation: u64, build: &Rc<RefCell<GeometryBuild>>) -> bool {
    if s.chords.row_geometry.generation != generation {
        return false;
    }
    let rows = {
        let mut inner = build.borrow_mut();
        if inner.generation != generation {
            return false;
        }
        let Some(rows) = inner.take_rows_if_complete() else {
            return false;
        };
        rows
    };
    s.chords.row_geometry.rows = rows;
    true
}

fn on_empty_row(
    s: &mut AppState,
    generation: u64,
    build: Rc<RefCell<GeometryBuild>>,
    index: usize,
    slot: RowSlot,
    rect: Option<[f32; 4]>,
) {
    if s.chords.row_geometry.generation != generation {
        return;
    }
    let Some(rect) = rect else {
        return;
    };
    {
        let mut inner = build.borrow_mut();
        if inner.generation != generation {
            return;
        }
        inner.done[index] = vec![CachedRow {
            paragraph: slot.paragraph,
            start: 0,
            end: 0,
            y: rect[1] - inner.origin_y,
        }];
        inner.finished += 1;
    }
    commit_geometry(s, generation, &build);
}

fn on_row_start(
    s: &mut AppState,
    generation: u64,
    build: Rc<RefCell<GeometryBuild>>,
    index: usize,
    row: usize,
    offset: Option<usize>,
    slot: RowSlot,
) {
    if s.chords.row_geometry.generation != generation {
        return;
    }
    let Some(offset) = offset else {
        return;
    };
    {
        let mut inner = build.borrow_mut();
        if inner.generation != generation {
            return;
        }
        let Some(part) = inner.pending[index].as_mut() else {
            return;
        };
        let relative = offset
            .saturating_sub(slot.lyrics_start)
            .min(slot.lyrics_len);
        if row < part.starts.len() {
            part.starts[row] = Some(relative);
        }
        part.remaining = part.remaining.saturating_sub(1);
        if part.remaining == 0 {
            inner.complete_part(index);
        }
    }
    commit_geometry(s, generation, &build);
}

fn on_range_rects(
    s: &mut AppState,
    generation: u64,
    build: Rc<RefCell<GeometryBuild>>,
    index: usize,
    slot: RowSlot,
    rects: Vec<[f32; 4]>,
    tx: &mut rune::Tx,
) {
    if s.chords.row_geometry.generation != generation {
        return;
    }
    if rects.is_empty() {
        let byte = slot.lyrics_start.min(s.doc.edit.text.len());
        let fallback = Rc::clone(&build);
        tx.text_caret_geometry(
            "lyrics",
            byte,
            Affinity::Downstream,
            move |s: &mut AppState, geometry, _tx| {
                on_empty_row(
                    s,
                    generation,
                    Rc::clone(&fallback),
                    index,
                    slot,
                    geometry.map(|g| g.rect),
                );
            },
        );
        return;
    }
    if rects.len() == 1 {
        {
            let mut inner = build.borrow_mut();
            if inner.generation != generation {
                return;
            }
            inner.done[index] = vec![CachedRow {
                paragraph: slot.paragraph,
                start: 0,
                end: slot.lyrics_len,
                y: rects[0][1] - inner.origin_y,
            }];
            inner.finished += 1;
        }
        commit_geometry(s, generation, &build);
        return;
    }
    let mut starts = vec![None; rects.len()];
    starts[0] = Some(0);
    let remaining = rects.len().saturating_sub(1);
    {
        let mut inner = build.borrow_mut();
        if inner.generation != generation {
            return;
        }
        inner.pending[index] = Some(PendingPart {
            rects: rects.clone(),
            starts,
            slot,
            remaining,
        });
    }
    for (row, rect) in rects.iter().enumerate().skip(1) {
        let x = rect[0];
        let y = rect[1] + rect[3] * 0.5;
        let offset_build = Rc::clone(&build);
        tx.text_offset_at("lyrics", x, y, move |s: &mut AppState, offset, _tx| {
            on_row_start(
                s,
                generation,
                Rc::clone(&offset_build),
                index,
                row,
                offset,
                slot,
            );
        });
    }
}

/// Ask Rune for the field's real shaped visual rows when the text, style or width changes.
/// `signals` comes from the view that produced this layout, not the handler-time state.
fn request_row_geometry(
    s: &mut AppState,
    tx: &mut rune::Tx,
    rect: [f32; 4],
    signals: RowSignals,
    wanted: bool,
) {
    let width = rect[2];
    if !wanted || !(width.is_finite() && width > 0.0) {
        tx.live_only();
        return;
    }
    let key = RowKey {
        signals,
        width: width.to_bits(),
    };
    if s.chords.row_geometry.key == Some(key) {
        tx.live_only();
        return;
    }
    let generation = s.chords.row_geometry.generation.wrapping_add(1);
    s.chords.row_geometry.generation = generation;
    s.chords.row_geometry.key = Some(key);
    s.chords.row_geometry.rows.clear();
    let slots = line_slots(s);
    if slots.is_empty() {
        return;
    }
    let build = Rc::new(RefCell::new(GeometryBuild {
        generation,
        total: slots.len(),
        finished: 0,
        origin_y: rect[1],
        done: vec![Vec::new(); slots.len()],
        pending: (0..slots.len()).map(|_| None).collect(),
    }));
    for (index, slot) in slots.into_iter().enumerate() {
        let lyrics_len = slot.end.saturating_sub(slot.lyrics_start);
        let row_slot = RowSlot {
            paragraph: slot.paragraph,
            lyrics_start: slot.lyrics_start,
            lyrics_len,
        };
        if lyrics_len == 0 {
            let empty_build = Rc::clone(&build);
            tx.text_caret_geometry(
                "lyrics",
                slot.start,
                Affinity::Downstream,
                move |s: &mut AppState, geometry, _tx| {
                    on_empty_row(
                        s,
                        generation,
                        Rc::clone(&empty_build),
                        index,
                        row_slot,
                        geometry.map(|g| g.rect),
                    );
                },
            );
        } else {
            let range_build = Rc::clone(&build);
            let range = slot.lyrics_start..slot.end;
            tx.text_range_rects("lyrics", range, move |s: &mut AppState, rects, tx| {
                on_range_rects(
                    s,
                    generation,
                    Rc::clone(&range_build),
                    index,
                    row_slot,
                    rects,
                    tx,
                );
            });
        }
    }
}

impl VisualRow {
    pub fn whole(paragraph: usize, lyrics: &str) -> Self {
        Self {
            paragraph,
            start: 0,
            end: lyrics.len(),
        }
    }

    pub fn contains(self, at: usize, line_len: usize) -> bool {
        self.start <= at && (at < self.end || at == self.end && self.end == line_len)
    }

    pub fn text(self, lyrics: &str) -> &str {
        &lyrics[self.start..self.end]
    }

    /// The rail has no glyphs to hit-test. Find the character under its pointer in the
    /// corresponding slice of lyrics, using the same advances as the marker and drop underline.
    pub fn column(self, lyrics: &str, x: f32, style: TextStyle) -> usize {
        let text = self.text(lyrics);
        let columns: Vec<_> = text
            .char_indices()
            .map(|(at, _)| at)
            .chain([text.len()])
            .collect();
        let index = columns.partition_point(|&at| chip_x(text, at, style) <= x);
        self.start + columns[index.saturating_sub(1)]
    }
}

pub(super) fn visual_rows(
    paragraph: usize,
    lyrics: &str,
    wrap_width: Option<f32>,
    style: TextStyle,
) -> impl Iterator<Item = VisualRow> {
    let shaped = wrap_width.map_or_else(Vec::new, |width| {
        measure_lines_with(
            lyrics,
            style,
            Some(width),
            RichLayoutOptions::new().wrap_anywhere(),
        )
    });
    let mut start = 0;
    shaped
        .into_iter()
        .map(|(range, _)| range.start)
        .filter(|&at| at > 0 && at < lyrics.len())
        .chain([lyrics.len()])
        .map(move |end| VisualRow {
            paragraph,
            start: std::mem::replace(&mut start, end),
            end,
        })
}

pub(super) fn paragraph_of_byte(text: &str, byte: usize) -> usize {
    let byte = byte.min(text.len());
    text[..byte].bytes().filter(|b| *b == b'\n').count()
}

fn char_at(text: &str, at: usize) -> Option<(usize, usize)> {
    let ch = text.get(at..)?.chars().next()?;
    Some((at, ch.len_utf8()))
}

/// Absolute byte of `chord`'s character in the sheet text. A chord at (or past) the end rides the
/// last character.
#[cfg(test)]
pub(super) fn chord_abs(
    text: &str,
    slot: &LineSlot,
    chord: &crate::domain::Chord,
) -> Option<usize> {
    let line = line_text(text, slot);
    if line.is_empty() {
        return None;
    }
    let mut rel = (chord.at as usize).min(line.len().saturating_sub(1));
    while rel > 0 && !line.is_char_boundary(rel) {
        rel -= 1;
    }
    let _ = char_at(line, rel)?;
    Some(slot.lyrics_start + rel)
}

/// Byte range of the chord's character in the sheet text. `None` for the append slot past the
/// last character, which has no glyph: its pill is placed from [`chip_x`] instead.
pub(super) fn chord_range(
    text: &str,
    slot: &LineSlot,
    chord: &crate::domain::Chord,
) -> Option<std::ops::Range<usize>> {
    let line = line_text(text, slot);
    if line.is_empty() || chord.at as usize >= line.len() {
        return None;
    }
    let mut rel = (chord.at as usize).min(line.len().saturating_sub(1));
    while rel > 0 && !line.is_char_boundary(rel) {
        rel -= 1;
    }
    let (_, len) = char_at(line, rel)?;
    let start = slot.lyrics_start + rel;
    Some(start..start + len)
}

/// The style the chord chips paint in: the Settings chord size (#84), independent of the
/// lyrics size. Every chip measurement, pill, ghost and editor field uses this one style.
pub(super) fn chord_style(s: &AppState) -> TextStyle {
    theme::chord_style(s.chord_scale)
}

/// Painted chip width: the label in `style` plus the shipped 4 pt inset on each side.
pub(super) fn chip_width(name: &str, style: TextStyle) -> f32 {
    measure(name, &[], style, None).0 + metrics::CHIP_INSET * 2.0
}

/// The style the sheet's lyrics actually paint in.
///
/// Geometry follows the same font as the lyric field: monospace
/// and the Settings text size both change the character advance. Measuring mono lyrics with the
/// proportional 15 pt body put the hover marker and the click target short of the caret (about
/// three-quarters of the way along a 28-character line).
pub(super) fn lyric_style(s: &AppState) -> TextStyle {
    theme::body_style(s.text_scale, s.mono_lyrics)
}

/// X of a chip whose character starts at byte `rel` of `line`, in field points, in `style`.
pub(super) fn chip_x(line: &str, rel: usize, style: TextStyle) -> f32 {
    let at = rel.min(line.len());
    let at = if line.is_char_boundary(at) {
        at
    } else {
        let mut at = at;
        while at > 0 && !line.is_char_boundary(at) {
            at -= 1;
        }
        at
    };
    let prefix = &line[..at];
    if prefix.is_empty() {
        // Rune's measurer reports a minimum run for the empty string; a line start is x 0.
        0.0
    } else {
        measure(prefix, &[], style, None).0
    }
}

fn rect(chip_x: f32, name: &str, chord: TextStyle) -> (f32, f32) {
    let width = chip_width(name, chord);
    (chip_x, chip_x + width)
}

/// The clamped, scalar-boundary relative byte a chord paints from: its cluster group key.
/// An end-of-line chord has no glyph but still owns the append slot's x, and an empty line's
/// only slot is 0.
pub(super) fn bounded_rel(lyrics: &str, at: usize) -> usize {
    let mut rel = at.min(lyrics.len());
    while rel > 0 && !lyrics.is_char_boundary(rel) {
        rel -= 1;
    }
    rel
}

/// The painted `(left, right)` of every chord on a line, in `chords` order (#83).
///
/// Chords sharing one bounded offset fan to the right from that offset's anchor x: the first
/// sits at the anchor, each next one after its predecessor plus [`CLUSTER_GAP`]. A single chord
/// therefore paints exactly where it always did. An empty line's cluster starts at x 0.
pub(in crate::ui) fn painted_rects(
    lyrics: &str,
    chords: &[crate::domain::Chord],
    style: TextStyle,
    chord_style: TextStyle,
) -> Vec<(f32, f32)> {
    painted_rects_with(lyrics, chords, style, chord_style, ChordDisplay::identity())
}

/// [`painted_rects`] with the song's displayed chord spellings.
fn painted_rects_with(
    lyrics: &str,
    chords: &[crate::domain::Chord],
    style: TextStyle,
    chord_style: TextStyle,
    display: ChordDisplay,
) -> Vec<(f32, f32)> {
    let mut rects = Vec::with_capacity(chords.len());
    // One fan cursor per offset group, so interleaved (unnormalized) input still fans by
    // offset rather than restarting at the anchor.
    let mut cursors: std::collections::BTreeMap<usize, f32> = std::collections::BTreeMap::new();
    for chord in chords {
        let bound = bounded_rel(lyrics, chord.at as usize);
        let cursor = cursors
            .entry(bound)
            .or_insert_with(|| chip_x(lyrics, bound, style));
        let name = display.name(&chord.name);
        let (left, right) = rect(*cursor, &name, chord_style);
        rects.push((left, right));
        *cursor = right + CLUSTER_GAP;
    }
    rects
}

/// How far right of its anchor the chord at `index` paints, from the widths of the earlier
/// chords sharing its offset. Zero for a single chord (and for a cluster's first pill).
pub(super) fn cluster_offset_with(
    lyrics: &str,
    chords: &[crate::domain::Chord],
    index: usize,
    chord_style: TextStyle,
    display: ChordDisplay,
) -> f32 {
    let Some(target) = chords.get(index) else {
        return 0.0;
    };
    let bound = bounded_rel(lyrics, target.at as usize);
    let mut offset = 0.0;
    for chord in &chords[..index] {
        if bounded_rel(lyrics, chord.at as usize) == bound {
            let name = display.name(&chord.name);
            offset += chip_width(&name, chord_style) + CLUSTER_GAP;
        }
    }
    offset
}

/// Resolve a sorted line in anchor order. A cluster moves as one group to the first
/// character (or append slot) that clears the previous pill by the collision pad.
/// If none fits, join the preceding fan: this keeps the pills separate and in order
/// even when the remaining lyrics are too short to fit another anchor.
pub(super) fn resolve_collisions_with(
    lyrics: &str,
    chords: &mut [crate::domain::Chord],
    style: TextStyle,
    chord_style: TextStyle,
    display: ChordDisplay,
) {
    if chords.len() < 2 {
        return;
    }
    let mut previous_source = None;
    let mut anchor = 0;
    let mut right = -COLLISION_PAD;
    for chord in chords.iter_mut() {
        let source = bounded_rel(lyrics, chord.at as usize);
        let mut left = right + CLUSTER_GAP;
        if previous_source != Some(source) {
            let start = source.max(anchor);
            let boundaries = lyrics[start..]
                .char_indices()
                .map(|(relative, _)| start + relative)
                .chain(std::iter::once(lyrics.len()));
            if let Some((at, x)) = boundaries
                .map(|at| (at, chip_x(lyrics, at, style)))
                .find(|&(_, x)| x >= right + COLLISION_PAD)
            {
                anchor = at;
                left = x;
            }
        }
        chord.at = anchor as u32;
        let name = display.name(&chord.name);
        right = rect(left, &name, chord_style).1;
        previous_source = Some(source);
    }
    crate::domain::mark_repeated(chords);
}

/// Chord pills are absolute children. Include their right edge in the horizontal scroll
/// extent, even if they fan out past the last letter.
pub(in crate::ui) fn content_width(s: &AppState) -> f32 {
    let Some(song) = &s.doc.song else {
        return 0.0;
    };
    let style = lyric_style(s);
    let cstyle = chord_style(s);
    let display = s
        .doc
        .song
        .as_ref()
        .map(ChordDisplay::for_song)
        .unwrap_or_else(ChordDisplay::identity);
    song.lines
        .iter()
        .flat_map(|line| painted_rects_with(&line.lyrics, &line.chords, style, cstyle, display))
        .map(|(_, right)| right)
        .fold(0.0, f32::max)
}

/// A candidate slot is free when the candidate's painted extent, expanded by the 2 pt collision
/// pad against every other chip, does not intersect a chip anchored elsewhere. `exclude` is the
/// chord's own index during a move or a rename.
///
/// Cluster-aware (#83): the scene tested is the *post-operation* one — the excluded chip removed
/// (its former cluster repacks left) or renamed in place, every other chip at its fanned painted
/// rect — so a cluster never creates invisible overlap with the candidate or with the next
/// anchor. A brand-new occupant (`exclude` naming no chip at this offset) may not join an
/// anchor that already carries a chord: clusters arise from data edits (clamping, paste, whole-
/// line replacement), and renames of a member stay free because the member remains in place.
///
/// One exemption: a cluster member *departing* to a nearby free glyph (the bunched chords a
/// cleared-and-retyped line leaves at offset 0) is judged canonically against its siblings —
/// the fan they still paint is presentation, not occupancy, and refusing every glyph under
/// it snaps the drop to just past the fan instead of where the user aimed. Collision with
/// non-sibling chips is still tested at their painted rects.
pub(super) fn is_placement_free(
    s: &AppState,
    line: usize,
    at: u32,
    name: &str,
    exclude: isize,
) -> bool {
    let Some(slot) = slot_for(s, line) else {
        return false;
    };
    let text = &s.doc.edit.text;
    let lyrics = line_text(text, &slot);
    let rel = at as usize;
    // `rel == lyrics.len()` is the append slot past the last character: no glyph to sit on, but a
    // measured x (the line's width) and the same collision rules. An empty line has that same
    // single slot at 0; `set_near` deliberately puts a chord there right after Add section.
    if rel > lyrics.len() || !lyrics.is_char_boundary(rel) {
        return false;
    }
    if rel < lyrics.len() && char_at(lyrics, rel).is_none() {
        return false;
    }
    let style = lyric_style(s);
    let chord = chord_style(s);
    let display = s
        .doc
        .song
        .as_ref()
        .map(ChordDisplay::for_song)
        .unwrap_or_else(ChordDisplay::identity);
    let Some(target) = s
        .doc
        .song
        .as_ref()
        .and_then(|song| song.lines.get(slot.line))
    else {
        return false;
    };
    let chords = &target.chords;
    let source_rel = if exclude >= 0 {
        chords
            .get(exclude as usize)
            .map(|chord| bounded_rel(lyrics, chord.at as usize))
    } else {
        None
    };
    // A departing cluster member: the excluded chip shares its anchor with siblings.
    let departing_cluster = source_rel.is_some_and(|source| {
        chords
            .iter()
            .filter(|chord| bounded_rel(lyrics, chord.at as usize) == source)
            .count()
            > 1
    });
    let is_rename = source_rel == Some(rel);
    if !is_rename
        && chords
            .iter()
            .any(|chord| bounded_rel(lyrics, chord.at as usize) == rel)
    {
        return false;
    }
    // The hypothetical post-operation line, in painted order.
    let mut hypo: Vec<crate::domain::Chord> = Vec::with_capacity(chords.len() + 1);
    let mut candidate = 0usize;
    for (index, other) in chords.iter().enumerate() {
        if index as isize == exclude {
            if is_rename {
                candidate = hypo.len();
                hypo.push(crate::domain::Chord::new(at, name));
            }
            // Otherwise the excluded chip is moving away: its old cluster repacks without it.
        } else {
            hypo.push(other.clone());
        }
    }
    if !is_rename {
        candidate = hypo
            .iter()
            .position(|chord| bounded_rel(lyrics, chord.at as usize) > rel)
            .unwrap_or(hypo.len());
        hypo.insert(candidate, crate::domain::Chord::new(at, name));
    }
    let rects = painted_rects_with(lyrics, &hypo, style, chord, display);
    // The candidate group's painted extent: for a rename inside a cluster, a wider name also
    // pushes the following pills right, so the whole repacked group is what must stay clear.
    let (mut group_left, mut group_right) = rects[candidate];
    for (index, chord) in hypo.iter().enumerate() {
        if bounded_rel(lyrics, chord.at as usize) == rel {
            group_left = group_left.min(rects[index].0);
            group_right = group_right.max(rects[index].1);
        }
    }
    for (index, other) in hypo.iter().enumerate() {
        if bounded_rel(lyrics, other.at as usize) == rel {
            continue;
        }
        // A departing member may land under its siblings' fan: against them the test is
        // canonical occupancy (already passed above), not painted extent.
        if departing_cluster && Some(bounded_rel(lyrics, other.at as usize)) == source_rel {
            continue;
        }
        let other_left = rects[index].0 - COLLISION_PAD;
        let other_right = rects[index].1 + COLLISION_PAD;
        if group_left < other_right && other_left < group_right {
            return false;
        }
    }
    true
}

/// The nearest free character by chip centre X on the given visual row. Collisions are checked
/// on the saved line, so a placement still fits when the row rejoins its neighbours. A pointer
/// past the last character on the final row may also consider the saved line's append slot.
pub(super) fn nearest_free(
    s: &AppState,
    lyrics: &str,
    row: VisualRow,
    pointer_rel: usize,
    name: &str,
    exclude: isize,
) -> Option<usize> {
    let slot = slot_for(s, row.paragraph)?;
    if row.contains(pointer_rel, lyrics.len())
        && is_placement_free(s, row.paragraph, pointer_rel as u32, name, exclude)
    {
        return Some(slot.lyrics_start + pointer_rel);
    }
    let style = lyric_style(s);
    let text = row.text(lyrics);
    let pointer = chip_x(text, pointer_rel.saturating_sub(row.start), style);
    let mut best: Option<(f32, usize)> = None;
    let mut consider = |at: usize| {
        if !is_placement_free(s, row.paragraph, (row.start + at) as u32, name, exclude) {
            return;
        }
        let distance = (chip_x(text, at, style) - pointer).abs();
        if best.is_none_or(|(best_distance, _)| distance < best_distance) {
            best = Some((distance, row.start + at));
        }
    };
    for (at, _) in text.char_indices() {
        consider(at);
    }
    if row.end == lyrics.len() && pointer_rel >= row.end {
        consider(text.len());
    }
    best.map(|(_, rel)| slot.lyrics_start + rel)
}

/// The byte of the character under a pointer in unwrapped text.
///
/// `Tx::text_offset_at` answers with the nearest caret *boundary*: in a glyph's trailing half that
/// is the next character's start, so anchoring a chip on it lands every drop one column to the
/// right. Compare the field-relative x with the boundary's x to keep the anchor on the glyph.
/// Past the line end the result stays `line.len()`, the append slot.
pub(super) fn column_at(line: &str, x: f32, caret: usize, style: TextStyle) -> usize {
    if line.is_empty() {
        return 0;
    }
    let mut at = caret.min(line.len());
    while at > 0 && !line.is_char_boundary(at) {
        at -= 1;
    }
    // A pointer left of the nearest boundary's own x is over the character before that boundary.
    if at > 0 && x < chip_x(line, at, style) {
        line.get(..at)
            .and_then(|head| head.char_indices().last())
            .map_or(0, |(previous, _)| previous)
    } else {
        at
    }
}

// --- painting ---------------------------------------------------------------

/// The paragraph gap that precedes `paragraph`: a section gap at a section start, otherwise
/// the ordinary gap. Both scale with [`SheetMetrics`].
fn gap_before_paragraph(s: &AppState, paragraph: usize, m: SheetMetrics) -> f32 {
    if s.doc.anchors.iter().any(|anchor| anchor.line == paragraph) {
        m.para_gap_section
    } else {
        m.para_gap
    }
}

pub(super) fn decorate(s: &AppState, cx: &mut Cx<AppState>, mut field: El) -> El {
    if s.doc.song.is_none() {
        return field;
    }
    let dark = crate::ui::dark(s, cx);
    let scheme = crate::ui::scheme(s);
    let composing = s.doc.edit.is_composing();
    let m = SheetMetrics::new(s.text_scale);
    let field_rect = cx.layout("lyrics");
    let field_x = field_rect.map(|rect| rect[0]).unwrap_or(0.0);
    let field_width = field_rect.map(|rect| rect[2]).unwrap_or(0.0);
    let field_window_x = cx
        .window_layout_with("lyrics", |rect| rect[0])
        .unwrap_or(field_x);
    let geometry = FieldGeometry {
        window_x: field_window_x,
        field_width,
        wrap_width: (s.wrap_lyrics && field_width > 0.0).then_some(field_width),
    };
    let slots = line_slots(s);
    let text = s.doc.edit.text.as_str();
    let style = lyric_style(s);
    let cstyle = chord_style(s);

    // A press in the text clears the chip selection. Selection changes cover clicks and caret
    // moves without overriding the field's own press handling. A single-paragraph selection
    // that swallowed its trailing newline is first shrunk to the visible lyric text, so
    // typing over a whole line replaces it in place instead of merging the line below (#80).
    field = field.on_input_selection(|s: &mut AppState, _tx| {
        crate::ui::sheet::normalize_line_selection(s);
        crate::ui::sheet::remember_selection(s);
        s.chords.selected = None;
        s.chords.hover_line = None;
    });

    // Chip paint (the keyed highlights) and the transparent section anchors.
    if !composing {
        for slot in &slots {
            let Some(line) = s
                .doc
                .song
                .as_ref()
                .and_then(|song| song.lines.get(slot.line))
            else {
                continue;
            };
            for (index, chord) in line.chords.iter().enumerate() {
                let Some(range) = chord_range(text, slot, chord) else {
                    continue;
                };
                // The pill in the lane is the chip. The text highlight supplies the glyph
                // geometry and the caret and selection rectangles.
                //
                // A dragged chip keeps its highlight: its x is where the pill sits, and Rune
                // cancels a held drag the moment the pressed element unmounts.
                let highlight = TextHighlight::new(range, Color::TRANSPARENT)
                    .pad(metrics::CHIP_INSET)
                    .radius(m.chip_radius)
                    .vpad(m.chip_vpad)
                    .key(format!("chord-{}-{index}", slot.paragraph));
                field = field.text_highlight(highlight);
            }
            // While dragging, tint the character the chip will land on. The lane underline below
            // repeats it in the rail so the target reads at a glance.
            if let Some(drag) = &s.chords.drag
                && let Some((target_line, target_rel)) = drag.target
                && target_line == slot.paragraph
                && let Some(len) = text
                    .get(slot.lyrics_start + target_rel as usize..slot.end)
                    .and_then(|tail| tail.chars().next())
                    .map(char::len_utf8)
            {
                let start = slot.lyrics_start + target_rel as usize;
                field = field.text_highlight(
                    TextHighlight::new(start..start + len, drop_tint(scheme, dark))
                        .pad(0.0)
                        .radius(2.0)
                        .vpad(0.0)
                        .key("chord-drop-target"),
                );
            }
        }
        // The inline editor's byte anchor: a transparent highlight that gives the editor a
        // window rect even when it is adding a chip that has no keyed highlight of its own.
        if let Some(edit) = s.chords.editing.as_ref()
            && let Some(slot) = slots.iter().find(|slot| slot.paragraph == edit.line)
            && (edit.at as usize) < slot.end.saturating_sub(slot.lyrics_start)
            && let Some(len) = text
                .get(slot.lyrics_start + edit.at as usize..slot.end)
                .and_then(|tail| tail.chars().next())
                .map(char::len_utf8)
        {
            let start = slot.lyrics_start + edit.at as usize;
            field = field.text_highlight(
                TextHighlight::new(start..start + len, Color::TRANSPARENT)
                    .pad(0.0)
                    .radius(0.0)
                    .vpad(0.0)
                    .key("chord-editor-anchor"),
            );
        }
        for (anchor_index, anchor) in s.doc.anchors.iter().enumerate() {
            let Some(slot) = slots.iter().find(|slot| slot.paragraph == anchor.line) else {
                continue;
            };
            if slot.start >= slot.end {
                continue;
            }
            let len = text
                .get(slot.start..slot.end)
                .and_then(|line| line.chars().next())
                .map(char::len_utf8)
                .unwrap_or(1);
            field = field.text_highlight(
                TextHighlight::new(slot.start..slot.start + len, Color::TRANSPARENT)
                    .pad(0.0)
                    .radius(0.0)
                    .vpad(0.0)
                    .key(format!("section-{anchor_index}")),
            );
        }
    }

    let measured_rows: Vec<(LineSlot, VisualRow)> = slots
        .iter()
        .flat_map(|slot| {
            visual_rows(
                slot.paragraph,
                line_text(text, slot),
                geometry.wrap_width,
                style,
            )
            .map(move |visual| (*slot, visual))
        })
        .collect();
    // Rune's row-geometry cache is most valuable where rows actually wrap. Skip queueing one
    // query per paragraph on huge unwrapped stress sheets; the measured fallback is exact there.
    let has_wrap = measured_rows
        .iter()
        .any(|(slot, visual)| visual.end < line_text(text, slot).len());
    let wanted = has_wrap || slots.len() <= 256;

    // The field's own layout report covers width/style changes. A zero-height absolute probe
    // whose width changes with the text generation catches same-height rewrites that change wrap
    // breaks without moving the field's outer rect.
    let field_width_for_probe = field_width;
    let signals = row_signals(s);
    let probe = el()
        .key("chord-geometry-probe")
        .absolute(0.0, 0.0)
        .w(1.0 + (s.doc.text_generation % 64) as f32)
        .h(0.0)
        .inert()
        .a11y_hidden()
        .on_layout_tx(move |s: &mut AppState, rect, tx| {
            request_row_geometry(
                s,
                tx,
                [rect[0], rect[1], field_width_for_probe, 0.0],
                signals,
                wanted,
            );
        });
    field = field.on_layout_tx(move |s: &mut AppState, rect, tx| {
        request_row_geometry(s, tx, rect, signals, wanted);
    });

    // Paint a strip above every visual row, including empty rows, as an absolute overlay in the
    // sheet content. The lane no longer reserves a line widget on top of the paragraph gap, so
    // the shipped 38/50 pt row pitch survives (#42). Each soft-wrapped continuation row gets the
    // ordinary 16 pt gap as a line widget after it, leaving the same room for its lane.
    let mut overlay = col().key("chord-decor").w_full().child(probe);
    let strip_width = if field_width > 0.0 { field_width } else { 1.0 };
    let mut strips: Vec<(El, f32, VisualRow)> = Vec::new();
    // Owning-section kinds by mark ordinal, resolved once for the whole lane.
    let section_kinds: Vec<crate::domain::SectionKind> = s
        .doc
        .song
        .as_ref()
        .map(|song| song.sections().iter().map(|view| view.kind).collect())
        .unwrap_or_default();

    let cached_rows = s.chords.row_geometry.matches(row_key(s, field_width));
    let mut drawn_rows: Vec<(LineSlot, VisualRow, f32)> = Vec::new();
    if cached_rows {
        for row in &s.chords.row_geometry.rows {
            let Some(slot) = slots.iter().find(|slot| slot.paragraph == row.paragraph) else {
                continue;
            };
            drawn_rows.push((
                *slot,
                VisualRow {
                    paragraph: row.paragraph,
                    start: row.start,
                    end: row.end,
                },
                row.y,
            ));
        }
    } else {
        let mut row_top = 0.0_f32;
        let mut previous_paragraph: Option<usize> = None;
        for (slot, visual) in &measured_rows {
            let paragraph = slot.paragraph;
            if previous_paragraph != Some(paragraph) {
                if previous_paragraph.is_some() {
                    row_top += gap_before_paragraph(s, paragraph, m);
                }
                previous_paragraph = Some(paragraph);
            }
            let row_y = row_top;
            row_top += m.line_h;
            if visual.end < line_text(text, slot).len() {
                row_top += m.para_gap;
            }
            drawn_rows.push((*slot, *visual, row_y));
        }
    }
    // Continuation gaps still need a byte anchor for `line_widget`. Use Rune's cached row starts
    // once available; the measured rows are the first-frame/stale fallback.
    for (slot, visual, _) in &drawn_rows {
        let paragraph = slot.paragraph;
        let lyrics = line_text(text, slot);
        if visual.end < lyrics.len() {
            // A soft-wrapped continuation: reserve the ordinary gap below this row so its lane
            // has the same clearance as a paragraph row, and keep presses in the gap inside the
            // field instead of dropping them.
            let at = slot.lyrics_start + visual.start;
            let caret_at = slot.lyrics_start + visual.end;
            field = field.line_widget(
                at,
                m.para_gap,
                el().key(format!("chord-wrap-gap-{paragraph}-{}", visual.start))
                    .a11y_hidden()
                    .on_press(move |s: &mut AppState, tx: &mut rune::Tx| {
                        s.doc.edit.set_caret(caret_at);
                        tx.focus("lyrics", false);
                    }),
            );
        }
    }
    let display = s
        .doc
        .song
        .as_ref()
        .map(ChordDisplay::for_song)
        .unwrap_or_else(ChordDisplay::identity);
    let mut paragraph_tops = vec![None; slots.len()];
    for (slot, visual, row_y) in drawn_rows {
        let Some(song) = s.doc.song.as_ref() else {
            continue;
        };
        let Some(line) = song.lines.get(slot.line) else {
            continue;
        };
        let paragraph = slot.paragraph;
        let lyrics = line_text(text, &slot);
        let row_text = visual.text(lyrics);
        if visual.start == 0 && paragraph_tops.get(paragraph).is_some() {
            paragraph_tops[paragraph] = Some(row_y);
        }
        let Some(kind) = section_kinds.get(slot.section).copied() else {
            continue;
        };
        let color = theme::section_color(kind, dark);
        let key = if visual.start == 0 {
            format!("chord-strip-{paragraph}")
        } else {
            format!("chord-strip-{paragraph}-wrap-{}", visual.start)
        };
        let mut strip = row().key(key).data(visual).w_full().h(m.lane_offset);
        let mut run: Option<(f32, f32)> = None;
        let mut pills = Vec::new();
        for (index, chord) in line.chords.iter().enumerate() {
            let at = bounded_rel(lyrics, chord.at as usize);
            if composing || !visual.contains(at, lyrics.len()) {
                continue;
            }
            // The row's real byte range comes from Rune's shaped layout; measure only the
            // glyph prefix within that row so the pill stays on its own wrapped row. A chord at
            // the append slot measures the row end (x 0 on an empty row).
            let local = at.saturating_sub(visual.start).min(row_text.len());
            let local = if row_text.is_char_boundary(local) {
                local
            } else {
                row_text.floor_char_boundary(local)
            };
            let anchor_x = chip_x(row_text, local, style);
            // Same-offset chords fan right from the anchor (#83): the first pill is byte-identical
            // to the single-chord geometry, each next pill clears its predecessor by the gap.
            // Every cluster member's highlight covers the same glyph, so their layout x agrees
            // and the fan offset alone separates them into hit-testable pills.
            let x = anchor_x + cluster_offset_with(lyrics, &line.chords, index, cstyle, display);
            let name = display.name(&chord.name);
            let right = x + chip_width(&name, cstyle);
            run = Some(match run {
                Some((left, old_right)) => (left.min(x), old_right.max(right)),
                None => (x, right),
            });
            let y = (m.lane_offset - m.chip_h) * 0.5;
            let selected = s.chords.selected == Some((paragraph, index));
            let hidden = hide_dragged(s, paragraph, index);
            let paint = ChipPaint {
                selected,
                hidden,
                style: cstyle,
            };
            pills.push(pill(
                paragraph,
                index,
                chord,
                &name,
                [x, y],
                geometry,
                paint,
                LanePaint { scheme, dark },
                m,
            ));
        }
        let selected_here = s.chords.selected.is_some_and(|(selected, index)| {
            selected == paragraph
                && line.chords.get(index).is_some_and(|chord| {
                    visual.contains(bounded_rel(lyrics, chord.at as usize), lyrics.len())
                })
        });
        if (selected_here || s.chords.hover_line == Some(paragraph))
            && let Some((run_left, run_right)) = run
            && run_right > run_left
        {
            let rail_y = (m.chip_h - 1.0) * 0.5;
            strip = strip.child(
                el().absolute(run_left, rail_y)
                    .w(run_right - run_left)
                    .h(1.0)
                    .fill(color.alpha(metrics::RAIL_HOVER))
                    .a11y_hidden(),
            );
        }
        strip = strip.children(pills);
        // The hover dot is an idle affordance only. While a chip is held, the drop target's
        // underline and character tint already say where it will land; two markers compete.
        if !composing
            && s.chords.drag.is_none()
            && let Some((marker_line, abs)) = s.chords.hover_marker
            && marker_line == paragraph
            && let Some(rel) = (abs as usize).checked_sub(slot.lyrics_start)
            && visual.contains(rel, lyrics.len())
        {
            strip = strip.child(marker(
                paragraph,
                row_text,
                rel - visual.start,
                color,
                style,
                m,
            ));
        }
        if let Some(drag) = &s.chords.drag
            && let Some((target_line, target_rel)) = drag.target
            && target_line == paragraph
            && visual.contains(target_rel as usize, lyrics.len())
        {
            strip = strip.child(drop_target(
                paragraph,
                row_text,
                target_rel as usize - visual.start,
                color,
                style,
                m,
            ));
        }
        strip = strip
            .on_pointer_move_local(move |s: &mut AppState, p, tx| {
                hover_lane(s, visual, p.x);
                // The marker is a slot indicator, not a moving object.
                tx.instant();
            })
            .on_press(move |s: &mut AppState, tx: &mut rune::Tx| {
                let Some(point) = tx.press_point() else {
                    return;
                };
                if !press_lane(s, visual, [point.x, point.y], m, tx) {
                    // The lane overlay covers the lyric gap, so a press away from the insertion
                    // marker must still reach the field instead of swallowing the click.
                    tx.focus("lyrics", false);
                }
            })
            .on_hover_change(move |s: &mut AppState, inside: bool, _tx| {
                if inside {
                    s.chords.hover_line = Some(paragraph);
                } else {
                    clear_lane_hover(s, paragraph);
                }
            });
        strips.push((strip, row_y - m.lane_offset, visual));
    }

    // Each absolutely positioned row strip lives in a frame keyed by the row's extent and
    // laid-out geometry: when a wrap or text-size change moves or reflows a row, its frame (and
    // the handlers that close over that row's byte range) remounts instead of keeping stale
    // absolute geometry. The inner strip keeps the stable key tests and drag picking address.
    let mut lane_layer = el().key("chord-lanes").absolute(0.0, 0.0).w_full().h(0.0);
    for (strip, y, visual) in strips {
        let frame_key = format!(
            "chord-strip-frame-{}-{}-{}-{:x}-{:x}-{:x}",
            visual.paragraph,
            visual.start,
            visual.end,
            m.scale.to_bits(),
            strip_width.to_bits(),
            y.to_bits(),
        );
        lane_layer = lane_layer.child(
            el().key(frame_key)
                .absolute(0.0, y)
                .w(strip_width)
                .h(m.lane_offset)
                .child(strip.w_full().h(m.lane_offset)),
        );
    }
    overlay = overlay.child(field).child(lane_layer);

    // Section rules are absolute in the sheet content, from the keyed anchor's
    // unscrolled layout. The wrapper shares the field's origin, so subtracting the field origin
    // gives the absolute child's local point.
    // Each section rule is a one-point line positioned from its section anchor.
    if !composing && field_width > 0.0 {
        for (anchor_index, anchor) in s.doc.anchors.iter().enumerate() {
            let Some(&Some(top)) = paragraph_tops.get(anchor.line) else {
                continue;
            };
            let y = top - m.rule_offset;
            let color = theme::section_color(anchor.kind, dark);
            let frame_key = format!(
                "section-rule-frame-{anchor_index}-{:x}-{:x}",
                field_width.to_bits(),
                y.to_bits()
            );
            overlay = overlay.child(
                el().key(frame_key)
                    .absolute(0.0, y)
                    .w(field_width)
                    .h(1.0)
                    .child(
                        el().key(format!("section-rule-{anchor_index}"))
                            .w_full()
                            .h(1.0)
                            .fill(color.alpha(0.55))
                            .a11y_hidden(),
                    ),
            );
        }
    }

    overlay
}

fn hide_dragged(s: &AppState, line: usize, index: usize) -> bool {
    s.chords
        .drag
        .as_ref()
        .is_some_and(|drag| drag.moved && drag.line == line && drag.index == index)
}

/// The insertion marker's absolute byte. Only a drop can target the append slot on a
/// non-empty line; an empty line can still accept a chord at byte zero.
fn marker_at(s: &AppState, visual: VisualRow, lyrics: &str, x: f32) -> Option<u32> {
    lyrics.get(visual.start..visual.end)?;
    let at = visual.column(lyrics, x, lyric_style(s));
    let last = lyrics.floor_char_boundary(visual.end.saturating_sub(1));
    nearest_free(s, lyrics, visual, at.min(last), "C", -1).map(|abs| abs as u32)
}

/// Track the pointer over a lane: move the hover rail and the insertion marker. `x` is the
/// pointer in the field's own points (`window_x - field_x`).
fn hover_lane(s: &mut AppState, visual: VisualRow, x: f32) {
    let paragraph = visual.paragraph;
    let marker = slot_for(s, paragraph)
        .and_then(|slot| marker_at(s, visual, line_text(&s.doc.edit.text, &slot), x));
    s.chords.hover_line = Some(paragraph);
    let next = marker.map(|abs| (paragraph, abs));
    if s.chords.hover_marker != next {
        s.chords.hover_marker = next;
    }
}

fn clear_lane_hover(s: &mut AppState, paragraph: usize) {
    if s.chords.hover_line == Some(paragraph) {
        s.chords.hover_line = None;
    }
    if s.chords
        .hover_marker
        .is_some_and(|(line, _)| line == paragraph)
    {
        s.chords.hover_marker = None;
    }
}

/// Pressing the insertion marker or its hit padding opens an empty chord editor. The marker
/// hit test uses the pointer in the strip's own points (`[x, y]`, field-relative x). Returns
/// whether the press opened the chord editor; otherwise the caller keeps the lyric field
/// focused.
fn press_lane(
    s: &mut AppState,
    visual: VisualRow,
    [x, y]: [f32; 2],
    m: SheetMetrics,
    tx: &mut rune::Tx,
) -> bool {
    if s.chords.editing.is_some() {
        return false;
    }
    let Some(slot) = slot_for(s, visual.paragraph) else {
        return false;
    };
    let lyrics = line_text(&s.doc.edit.text, &slot);
    let Some(abs) = marker_at(s, visual, lyrics, x) else {
        return false;
    };
    let rel = abs as usize - slot.lyrics_start - visual.start;
    let centre_x = chip_x(visual.text(lyrics), rel, lyric_style(s)) + m.hover_marker * 0.5;
    let centre_y = m.lane_offset * 0.5;
    if (x - centre_x).hypot(y - centre_y) > m.hover_marker * 0.5 + m.marker_hit_pad {
        return false;
    }
    super::begin_add(s, visual.paragraph, abs as usize, tx);
    true
}

/// The hover insertion marker: an 8 pt (at 1.0×) outline in the section colour at the slot the
/// chip would occupy.
fn marker(
    paragraph: usize,
    lyrics: &str,
    rel: usize,
    color: Color,
    style: TextStyle,
    m: SheetMetrics,
) -> El {
    let x = chip_x(lyrics, rel, style);
    el().key(format!("chord-marker-{paragraph}"))
        .absolute(x, (m.lane_offset - m.hover_marker) * 0.5)
        .size(m.hover_marker, m.hover_marker)
        .radius(m.hover_marker * 0.5)
        .border(1.5, color)
        .a11y_hidden()
}

/// A short underline in the rail at the drag's snapped target character.
fn drop_target(
    paragraph: usize,
    lyrics: &str,
    rel: usize,
    color: Color,
    style: TextStyle,
    m: SheetMetrics,
) -> El {
    let x = chip_x(lyrics, rel, style);
    el().key(format!("chord-drop-target-{paragraph}"))
        .absolute(x, m.chip_h - 3.0 * m.scale)
        .w(12.0 * m.scale)
        .h(2.0 * m.scale)
        .radius(m.scale)
        .fill(color)
        .a11y_hidden()
}

/// The character tint under a drag's snapped target: the theme accent at 18% opacity.
/// It follows the same scheme as the chip outline and hover rail, so a non-default theme does
/// not leave a macOS-blue tint under a themed chip.
pub(super) fn drop_tint(scheme: usize, dark: bool) -> Color {
    theme::accent(scheme, dark).alpha(0.18)
}

/// Chord chip appearance during selection and dragging.
#[derive(Clone, Copy)]
struct ChipPaint {
    selected: bool,
    hidden: bool,
    style: TextStyle,
}

/// The theme a lane paints in: the scheme index and the resolved appearance.
#[derive(Clone, Copy)]
struct LanePaint {
    scheme: usize,
    dark: bool,
}

#[allow(clippy::too_many_arguments)]
fn pill(
    line: usize,
    index: usize,
    chord: &crate::domain::Chord,
    display_name: &str,
    at: [f32; 2],
    geometry: FieldGeometry,
    paint: ChipPaint,
    theme: LanePaint,
    m: SheetMetrics,
) -> El {
    let LanePaint { scheme, dark } = theme;
    let ChipPaint {
        selected,
        hidden,
        style,
    } = paint;
    let [x, y] = at;
    let width = chip_width(display_name, style);
    let accent = theme::accent(scheme, dark);
    let mut chip = row()
        .key(format!("chord-pill-{line}-{index}"))
        .absolute(x, y)
        .w(width)
        .h(m.chip_h)
        .items_center()
        .justify_center()
        .radius(m.chip_radius)
        .fill(theme::chip_bg(dark))
        .cursor(rune::Cursor::Grab)
        .role("button")
        .label(format!("Chord {display_name}, line {}", line + 1))
        .checked(selected)
        .focusable(true);
    if hidden {
        // A dragged chip stays mounted, so Rune keeps the held gesture alive; the ghost in the
        // overlay layer is what the pointer sees.
        chip = chip.opacity(0.0);
    }
    if selected {
        // The focus ring sits outside the chip.
        chip = chip.outline(metrics::FOCUS_RING, metrics::FOCUS_RING_INSET, accent);
    }
    chip = chip
        .on_press(move |s: &mut AppState, tx: &mut rune::Tx| {
            // Pressing another pill dismisses an open editor the usual click-away way
            // (a valid draft commits) instead of silently dropping it.
            super::dismiss_edit(s, tx);
            s.chords.selected = Some((line, index));
            s.chords.hover_line = Some(line);
        })
        .on_double_press(move |s: &mut AppState, tx: &mut rune::Tx| {
            super::begin_edit(s, line, index, None, tx);
        })
        .on_drag({
            let drag_name = chord.name.clone();
            move |s: &mut AppState, drag: &mut rune::Drag, tx: &mut rune::Tx| {
                super::editor::drag_chip(s, line, index, &drag_name, geometry, drag, tx);
            }
        })
        .on_secondary_press(move |s: &mut AppState, point, tx| {
            super::dismiss_edit(s, tx);
            s.chords.selected = Some((line, index));
            s.chords.context = Some(super::ContextState { line, index, point });
        })
        .on_hover_change(move |s: &mut AppState, inside: bool, _tx| {
            if inside {
                s.chords.hover_line = Some(line);
                s.chords.hover_marker = None;
            } else if s.chords.hover_line == Some(line) {
                s.chords.hover_line = None;
            }
        })
        .on_key(move |s: &mut AppState, ev, tx| super::on_key(s, ev, tx))
        .child(
            text(display_name)
                .font(style)
                .color(theme::kit(scheme, dark).c.text_base),
        );
    chip
}

/// A drag ghost's absolute rect for the overlay layer.
pub(super) fn ghost(s: &AppState, dark: bool) -> Option<El> {
    let drag: &DragState = s.chords.drag.as_ref()?;
    if !drag.moved {
        return None;
    }
    let m = SheetMetrics::new(s.text_scale);
    let style = chord_style(s);
    let display = s
        .doc
        .song
        .as_ref()
        .map(ChordDisplay::for_song)
        .unwrap_or_else(ChordDisplay::identity);
    let name = display.name(&drag.name);
    let width = chip_width(&name, style);
    let invalid = drag.target.is_none();
    let scheme = crate::ui::scheme(s);
    let outline = if invalid {
        theme::record_red(dark)
    } else {
        theme::accent(scheme, dark)
    };
    Some(
        row()
            .key("chord-drag-ghost")
            .absolute(drag.point[0] - width * 0.5, drag.point[1] - m.chip_h * 0.5)
            .w(width)
            .h(m.chip_h)
            .items_center()
            .justify_center()
            .radius(m.chip_radius)
            .fill(theme::chip_bg(dark).alpha(0.9))
            .border(1.0, outline)
            .a11y_hidden()
            .child(
                text(name)
                    .font(style)
                    .color(theme::kit(scheme, dark).c.text_base),
            ),
    )
}
