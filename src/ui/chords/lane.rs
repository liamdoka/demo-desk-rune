//! Chord geometry and painting: character positions, the lane strip, chips, section rules and
//! take flags.
//!
//! Geometry is the U01 verdict B shape. A chip's painted x comes from the keyed
//! `TextHighlight`'s layout rect; a drag target and a pre-set snap use the same
//! `measure(prefix)` arithmetic the spike validated (worst error 0.008 pt on a proportional
//! field). Nothing here reshapes text: highlights, overlines and line widgets are paint/layout
//! decorations.

use rune::text::measure;
use rune::{Color, Cx, El, TextHighlight, TextStyle, col, el, row, text};

use crate::app::AppState;
use crate::domain::format_duration;
use crate::theme::{self, metrics};

use super::DragState;

/// The display-only anchor character U10 materialises before an empty section line.
const ANCHOR: char = '\u{200b}';
/// Paint-only chip vpad (the highlight leaves room above/below the glyphs).
const CHIP_VPAD: f32 = 2.5;
/// The shipped collision pad, in points.
pub(super) const COLLISION_PAD: f32 = 2.0;
/// Horizontal gap between pills fanned from one chord offset (#83), in points.
pub(super) const CLUSTER_GAP: f32 = 4.0;

/// One paragraph and the line it belongs to. Paragraph indices are global (`\n`-delimited),
/// while chord offsets are relative to the line's lyrics. `line` is the flat `Song::lines`
/// index (the same number as `paragraph` while the sheet is in sync) and is the source of
/// truth for addressing a line; `section`/`local` describe the owning mark for colouring.
#[derive(Clone, Copy, Debug)]
pub(super) struct LineSlot {
    pub paragraph: usize,
    pub line: usize,
    pub section: usize,
    pub local: usize,
    pub start: usize,
    pub end: usize,
    pub lyrics_start: usize,
}

pub(super) fn paragraph_starts(text: &str) -> Vec<usize> {
    let mut starts = Vec::new();
    let mut at = 0usize;
    for line in text.split('\n') {
        starts.push(at);
        at += line.len() + 1;
    }
    starts
}

pub(super) fn line_slots(s: &AppState) -> Vec<LineSlot> {
    let Some(song) = s.doc.song.as_ref() else {
        return Vec::new();
    };
    let text = &s.doc.edit.text;
    let starts = paragraph_starts(text);
    let mut slots = Vec::new();
    let mut section_index: Option<usize> = None;
    let mut section_start = 0usize;
    for (line, lyric_line) in song.lines.iter().enumerate() {
        if lyric_line.section.is_some() {
            section_index = Some(section_index.map_or(0, |index| index + 1));
            section_start = line;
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
            local: line - section_start,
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

pub(super) fn section_of_paragraph(s: &AppState, paragraph: usize) -> Option<usize> {
    slot_for(s, paragraph).map(|slot| slot.section)
}

pub(super) fn local_of_paragraph(s: &AppState, paragraph: usize) -> Option<usize> {
    slot_for(s, paragraph).map(|slot| slot.local)
}

pub(super) fn line_text<'a>(text: &'a str, slot: &LineSlot) -> &'a str {
    text.get(slot.lyrics_start..slot.end).unwrap_or("")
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
/// last character, matching the shipped `min(offset, count - 1)`.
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
/// Geometry that measures a line must use this, never [`theme::type_::BODY`]: the mono setting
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
pub(super) fn painted_rects(
    lyrics: &str,
    chords: &[crate::domain::Chord],
    style: TextStyle,
    chord_style: TextStyle,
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
        let (left, right) = rect(*cursor, &chord.name, chord_style);
        rects.push((left, right));
        *cursor = right + CLUSTER_GAP;
    }
    rects
}

/// How far right of its anchor the chord at `index` paints, from the widths of the earlier
/// chords sharing its offset. Zero for a single chord (and for a cluster's first pill).
pub(super) fn cluster_offset(
    lyrics: &str,
    chords: &[crate::domain::Chord],
    index: usize,
    chord_style: TextStyle,
) -> f32 {
    let Some(target) = chords.get(index) else {
        return 0.0;
    };
    let bound = bounded_rel(lyrics, target.at as usize);
    let mut offset = 0.0;
    for chord in &chords[..index] {
        if bounded_rel(lyrics, chord.at as usize) == bound {
            offset += chip_width(&chord.name, chord_style) + CLUSTER_GAP;
        }
    }
    offset
}

/// The left edge and full width of the chips on one line: the hover rail spans the chip run, not
/// the whole sheet. With clusters the run is measured from the pills' painted (fanned) rects,
/// so the rail covers a cluster's actual extents (#83). An empty line's cluster starts at 0.
fn chip_run(
    chords: &[crate::domain::Chord],
    lyrics: &str,
    style: TextStyle,
    chord_style: TextStyle,
) -> Option<(f32, f32)> {
    let rects = painted_rects(lyrics, chords, style, chord_style);
    let left = rects.iter().map(|rect| rect.0).reduce(f32::min)?;
    let right = rects.iter().map(|rect| rect.1).reduce(f32::max)?;
    Some((left, right - left))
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
    let Some(target) = s
        .doc
        .song
        .as_ref()
        .and_then(|song| song.lines.get(slot.line))
    else {
        return false;
    };
    let chords = &target.chords;
    let is_rename = exclude >= 0
        && chords
            .get(exclude as usize)
            .is_some_and(|chord| bounded_rel(lyrics, chord.at as usize) == rel);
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
    let rects = painted_rects(lyrics, &hypo, style, chord);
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
        let other_left = rects[index].0 - COLLISION_PAD;
        let other_right = rects[index].1 + COLLISION_PAD;
        if group_left < other_right && other_left < group_right {
            return false;
        }
    }
    true
}

/// The nearest free character by chip centre X inside `line`. Returns an absolute byte. A pointer
/// past the last character also considers the append slot (`line.len()`), so a drop in the blank
/// space to the right of the line goes after it instead of clamping back onto the last glyph.
pub(super) fn nearest_free(
    s: &AppState,
    line: usize,
    lyrics: &str,
    pointer_rel: usize,
    name: &str,
    exclude: isize,
) -> Option<usize> {
    let slot = slot_for(s, line)?;
    let style = lyric_style(s);
    let pointer = chip_x(lyrics, pointer_rel, style);
    let mut best: Option<(f32, usize)> = None;
    if lyrics.is_empty() {
        // The only slot on an empty paragraph is its start.
        if is_placement_free(s, line, 0, name, exclude) {
            best = Some((0.0, 0));
        }
        return best.map(|(_, rel)| slot.lyrics_start + rel);
    }
    let consider = |rel: usize, best: &mut Option<(f32, usize)>| {
        if !is_placement_free(s, line, rel as u32, name, exclude) {
            return;
        }
        let distance = (chip_x(lyrics, rel, style) - pointer).abs();
        if best.is_none_or(|(best_distance, _)| distance < best_distance) {
            *best = Some((distance, rel));
        }
    };
    for (rel, _) in lyrics.char_indices() {
        consider(rel, &mut best);
    }
    // The append slot only exists past the line end: dropping inside an occupied line must still
    // reject rather than escape to the end.
    if pointer_rel >= lyrics.len() && !lyrics.is_empty() {
        consider(lyrics.len(), &mut best);
    }
    best.map(|(_, rel)| slot.lyrics_start + rel)
}

/// The byte of the character under a lane pointer, relative to `line`.
///
/// `Tx::text_offset_at` answers with the nearest caret *boundary*: in a glyph's trailing half that
/// is the next character's start, so anchoring a chip on it lands every drop one column to the
/// right, and past the last character `line.len()` is the only boundary left, which used to clamp
/// back onto the previous character. The lane is a separate element from the field, so the handler
/// converts its pointer into the field's own space (`window_x - field_x`, both as drawn, captured
/// from the `lyrics` layout in [`decorate`]) and this compares it with the same [`chip_x`]
/// arithmetic the chips paint with. The top lane sits a lane-height above the field and a
/// `line_widget` lane lives inside the text flow, but both share the field's x, so one conversion
/// covers every lane. Past the line end the result stays `line.len()`, the append slot.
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

pub(super) fn decorate(s: &AppState, cx: &mut Cx<AppState>, mut field: El) -> El {
    if s.doc.song.is_none() {
        return field;
    }
    let dark = crate::ui::dark(s, cx);
    let scheme = crate::ui::scheme(s);
    let composing = s.doc.edit.is_composing();
    let field_rect = cx.layout("lyrics");
    let field_x = field_rect.map(|rect| rect[0]).unwrap_or(0.0);
    let field_y = field_rect.map(|rect| rect[1]).unwrap_or(0.0);
    let field_width = field_rect.map(|rect| rect[2]).unwrap_or(0.0);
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
                // geometry (and the caret/selection rectangles) only, exactly as the shipped
                // text view drew no chip over the character.
                //
                // A dragged chip keeps its highlight: its x is where the pill sits, and Rune
                // cancels a held drag the moment the pressed element unmounts.
                let highlight = TextHighlight::new(range, Color::TRANSPARENT)
                    .pad(metrics::CHIP_INSET)
                    .radius(metrics::CHIP_RADIUS)
                    .vpad(CHIP_VPAD)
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

    // The lane. A pill is a real element with press/drag handlers; its x is the keyed
    // highlight's layout x, so wrapping, scrolling and display transforms are automatically
    // accounted for. Every slot gets a strip, including lines with no chords and line 0: the
    // hover marker and click-to-add live there, not on the chips.
    let mut overlay = col().key("chord-decor").w_full();
    let mut top = el().key("chord-top-lane").w_full().h(0.0);
    // Owning-section kinds by mark ordinal, resolved once for the whole lane.
    let section_kinds: Vec<crate::domain::SectionKind> = s
        .doc
        .song
        .as_ref()
        .map(|song| song.sections().iter().map(|view| view.kind).collect())
        .unwrap_or_default();

    for slot in &slots {
        let Some(song) = s.doc.song.as_ref() else {
            continue;
        };
        let Some(line) = song.lines.get(slot.line) else {
            continue;
        };
        let paragraph = slot.paragraph;
        let Some(kind) = section_kinds.get(slot.section).copied() else {
            continue;
        };
        let color = theme::section_color(kind, dark);
        let lyrics = line_text(text, slot);
        let selected_here = s.chords.selected.is_some_and(|(line, _)| line == paragraph);
        let active = selected_here || s.chords.hover_line == Some(paragraph);

        let mut strip = row()
            .key(format!("chord-strip-{paragraph}"))
            .w_full()
            .h(metrics::LANE_OFFSET);
        if active && let Some((run_x, run_w)) = chip_run(&line.chords, lyrics, style, cstyle) {
            let rail_y = (metrics::CHIP_H - 1.0) * 0.5;
            strip = strip.child(
                el().absolute(run_x, rail_y)
                    .w(run_w.max(1.0))
                    .h(1.0)
                    .fill(color.alpha(metrics::RAIL_HOVER))
                    .a11y_hidden(),
            );
        }
        for (index, chord) in line.chords.iter().enumerate() {
            if composing {
                continue;
            }
            let key = format!("chord-{}-{index}", paragraph);
            let at = chord.at as usize;
            let anchor_x = match cx.layout(&key) {
                Some(rect) => rect[0] - field_x,
                // A chord past the last character has no glyph to key a highlight to; its pill
                // sits at the measured end of the line, the x the drop and collision rules use.
                // An empty line's only slot is byte 0, so its pill paints at lane x 0.
                None if at >= lyrics.len() => chip_x(lyrics, at, style),
                // The first frame has no highlight layout yet; the next sees it.
                None => continue,
            };
            // Same-offset chords fan right from the anchor (#83): the first pill is byte-identical
            // to the single-chord geometry, each next pill clears its predecessor by the gap.
            // Every cluster member's highlight covers the same glyph, so their layout x agrees
            // and the fan offset alone separates them into hit-testable pills.
            let x = anchor_x + cluster_offset(lyrics, &line.chords, index, cstyle);
            let y = (metrics::LANE_OFFSET - metrics::CHIP_H) * 0.5;
            let selected = s.chords.selected == Some((paragraph, index));
            let hidden = hide_dragged(s, paragraph, index);
            let paint = ChipPaint {
                selected,
                hidden,
                style: cstyle,
            };
            strip = strip.child(pill(
                paragraph,
                index,
                chord,
                [x, y],
                field_x,
                paint,
                LanePaint { scheme, dark },
            ));
        }
        // The hover dot is an idle affordance only. While a chip is held, the drop target's
        // underline and character tint already say where it will land; two markers compete.
        if !composing
            && s.chords.drag.is_none()
            && let Some((marker_line, abs)) = s.chords.hover_marker
            && marker_line == paragraph
        {
            let rel = (abs as usize).saturating_sub(slot.lyrics_start);
            strip = strip.child(marker(paragraph, lyrics, rel, color, style));
        }
        if let Some(drag) = &s.chords.drag
            && let Some((target_line, target_rel)) = drag.target
            && target_line == paragraph
        {
            strip = strip.child(drop_target(
                paragraph,
                lyrics,
                target_rel as usize,
                color,
                style,
            ));
        }
        strip = strip
            .on_pointer_move_local(move |_s: &mut AppState, p, tx| {
                // The lane is its own element (an absolute overlay for line 0, a `line_widget`
                // below it), so convert the pointer from window points into the field's space
                // before resolving the column. `text_offset_at` itself still takes window points.
                let x = p.window_x - field_x;
                tx.text_offset_at("lyrics", p.window_x, p.window_y, move |s, offset, tx| {
                    hover_lane(s, paragraph, offset, x);
                    // The marker is a slot indicator, not a moving object: commit instantly so it
                    // snaps between characters instead of gliding.
                    tx.instant();
                });
            })
            .on_press_tx(move |_s: &mut AppState, tx| {
                let Some(point) = tx.press_point() else {
                    return;
                };
                let x = point.window_x - field_x;
                tx.text_offset_at(
                    "lyrics",
                    point.window_x,
                    point.window_y,
                    move |s, offset, tx| press_lane(s, paragraph, offset, x, tx),
                );
            })
            .on_hover_change(move |s: &mut AppState, inside: bool, _tx| {
                if inside {
                    s.chords.hover_line = Some(paragraph);
                } else {
                    clear_lane_hover(s, paragraph);
                }
            });

        if paragraph == 0 {
            // The top lane is a zero-height overlay above the field: its strip paints (and takes
            // presses) in the field's top padding, matching `chipMinY` in the shipped style.
            top = top.child(
                strip
                    .absolute(0.0, -metrics::LANE_OFFSET)
                    .w_full()
                    .h(metrics::LANE_OFFSET),
            );
        } else {
            // A lane opens above the line: anchor at the previous paragraph's newline.
            let at = slot.start.saturating_sub(1);
            field = field.line_widget(at, metrics::LANE_OFFSET, strip);
        }
    }

    overlay = overlay.child(top).child(field);

    // Section rules and take flags are absolute in the sheet content, from the keyed anchor's
    // unscrolled layout. The wrapper shares the field's origin, so subtracting the field origin
    // gives the absolute child's local point.
    // Rune's `LineFill` paints a band the height of the line; the shipped rule is a 1 pt
    // hairline plus a 28×2 segment, so both are absolute shapes placed from the same keyed
    // section anchor the flag uses.
    if !composing && field_width > 0.0 {
        for (anchor_index, anchor) in s.doc.anchors.iter().enumerate() {
            let Some(top) = section_top(cx, anchor_index, anchor.line) else {
                continue;
            };
            let y = top - field_y - metrics::RULE_OFFSET;
            let color = theme::section_color(anchor.kind, dark);
            // One full-width rule in the section colour. The shipped 28 pt stub read as a stray
            // mark at the left of the line; a full rule separates sections instead.
            overlay = overlay.child(
                el().key(format!("section-rule-{anchor_index}"))
                    .absolute(0.0, y)
                    .w(field_width)
                    .h(1.0)
                    .fill(color.alpha(0.55))
                    .a11y_hidden(),
            );
        }
    }

    if take_flag_visible(field_width) {
        let Some(song) = s.doc.song.as_ref() else {
            return overlay;
        };
        for (section_index, flag) in take_flags(s) {
            let sections = song.sections();
            let Some(section) = sections.get(section_index) else {
                continue;
            };
            let Some(anchor_index) = s
                .doc
                .anchors
                .iter()
                .position(|anchor| anchor.id == section.id)
            else {
                continue;
            };
            let Some(top) = s
                .doc
                .anchors
                .get(anchor_index)
                .and_then(|anchor| section_top(cx, anchor_index, anchor.line))
            else {
                continue;
            };
            let x = field_width - metrics::TAKE_FLAG_TRAILING;
            let y = top - field_y - 4.0;
            overlay = overlay.child(take_flag(
                flag,
                section_index,
                x,
                y,
                LanePaint { scheme, dark },
            ));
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

/// The shipped 6 pt pad around the 8 pt insertion marker.
const MARKER_HIT_PAD: f32 = 6.0;

/// The insertion marker's absolute byte for a pointer at `offset` whose field-space x is `x`, or
/// `None` when the slot is not on `paragraph` or has no free character.
fn marker_at(s: &AppState, paragraph: usize, offset: usize, x: f32) -> Option<u32> {
    let text = &s.doc.edit.text;
    if paragraph_of_byte(text, offset) != paragraph {
        return None;
    }
    let slot = slot_for(s, paragraph)?;
    let lyrics = line_text(text, &slot).to_string();
    let rel = column_at(
        &lyrics,
        x,
        offset.saturating_sub(slot.lyrics_start),
        lyric_style(s),
    );
    // The marker only offers character slots: a new chip needs a character to ride, so past the
    // line end the marker stays on the last one. Dragging an existing chip may still target the
    // append slot (see [`nearest_free`]).
    let mut rel = rel.min(lyrics.len().saturating_sub(1));
    while rel > 0 && !lyrics.is_char_boundary(rel) {
        rel -= 1;
    }
    nearest_free(s, paragraph, &lyrics, rel, "C", -1).map(|abs| abs as u32)
}

/// Track the pointer over a lane: move the hover rail and the insertion marker. `x` is the
/// pointer in the field's own points (`window_x - field_x`).
fn hover_lane(s: &mut AppState, paragraph: usize, offset: Option<usize>, x: f32) {
    let marker = offset.and_then(|offset| marker_at(s, paragraph, offset, x));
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

/// A press in a lane: only the insertion marker (plus its 6 pt pad) adds a chord, as the shipped
/// `mouseDown` did. The editor opens empty; the chip is created on a non-empty commit. `x` is the
/// press point in the field's own points (`window_x - field_x`), which is also what the marker's
/// paint geometry uses.
fn press_lane(
    s: &mut AppState,
    paragraph: usize,
    offset: Option<usize>,
    x: f32,
    tx: &mut rune::Tx,
) {
    if s.chords.editing.is_some() {
        return;
    }
    let Some(offset) = offset else {
        return;
    };
    let Some(abs) = marker_at(s, paragraph, offset, x) else {
        return;
    };
    let Some(slot) = slot_for(s, paragraph) else {
        return;
    };
    let lyrics = line_text(&s.doc.edit.text, &slot).to_string();
    let rel = (abs as usize).saturating_sub(slot.lyrics_start);
    let centre = chip_x(&lyrics, rel, lyric_style(s)) + metrics::HOVER_MARKER * 0.5;
    if (x - centre).abs() > metrics::HOVER_MARKER * 0.5 + MARKER_HIT_PAD {
        return;
    }
    super::begin_add(s, paragraph, abs as usize, tx);
}

/// The hover insertion marker: an 8 pt outline in the section colour at the slot the chip would
/// occupy.
fn marker(paragraph: usize, lyrics: &str, rel: usize, color: Color, style: TextStyle) -> El {
    let x = chip_x(lyrics, rel, style);
    el().key(format!("chord-marker-{paragraph}"))
        .absolute(x, (metrics::LANE_OFFSET - metrics::HOVER_MARKER) * 0.5)
        .size(metrics::HOVER_MARKER, metrics::HOVER_MARKER)
        .radius(metrics::HOVER_MARKER * 0.5)
        .border(1.5, color)
        .a11y_hidden()
}

/// A short underline in the rail at the drag's snapped target character.
fn drop_target(paragraph: usize, lyrics: &str, rel: usize, color: Color, style: TextStyle) -> El {
    let x = chip_x(lyrics, rel, style);
    el().key(format!("chord-drop-target-{paragraph}"))
        .absolute(x, metrics::CHIP_H - 3.0)
        .w(12.0)
        .h(2.0)
        .radius(1.0)
        .fill(color)
        .a11y_hidden()
}

/// The character tint under a drag's snapped target: the theme accent at the shipped 18% wash.
/// It follows the same scheme as the chip outline and hover rail, so a non-default theme does
/// not leave a macOS-blue tint under a themed chip.
pub(super) fn drop_tint(scheme: usize, dark: bool) -> Color {
    theme::accent(scheme, dark).alpha(0.18)
}

/// How a lane pill paints: the shipped selection ring, the drag's invisible source, and the
/// chord style its label and width are measured in (#84).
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

fn pill(
    line: usize,
    index: usize,
    chord: &crate::domain::Chord,
    at: [f32; 2],
    field_x: f32,
    paint: ChipPaint,
    theme: LanePaint,
) -> El {
    let LanePaint { scheme, dark } = theme;
    let ChipPaint {
        selected,
        hidden,
        style,
    } = paint;
    let [x, y] = at;
    let name = chord.name.clone();
    let width = chip_width(&name, style);
    let accent = theme::accent(scheme, dark);
    let mut chip = row()
        .key(format!("chord-pill-{line}-{index}"))
        .absolute(x, y)
        .w(width)
        .h(metrics::CHIP_H)
        .items_center()
        .justify_center()
        .radius(metrics::CHIP_RADIUS)
        .fill(theme::chip_bg(dark))
        .cursor(rune::Cursor::Grab)
        .role("button")
        .label(format!("Chord {name}, line {}", line + 1))
        .checked(selected)
        .focusable(true);
    if hidden {
        // A dragged chip stays mounted, so Rune keeps the held gesture alive; the ghost in the
        // overlay layer is what the pointer sees.
        chip = chip.opacity(0.0);
    }
    if selected {
        // The shipped focus ring: outside the chip, same weight and radius as the pill.
        chip = chip.outline(metrics::FOCUS_RING, metrics::FOCUS_RING_INSET, accent);
    }
    chip = chip
        .on_press_tx(move |s: &mut AppState, _tx| {
            s.chords.selected = Some((line, index));
            s.chords.hover_line = Some(line);
            s.chords.editing = None;
        })
        .on_double_press_tx(move |s: &mut AppState, tx| {
            super::begin_edit(s, line, index, None, tx);
        })
        .on_drag({
            let drag_name = name.clone();
            move |s: &mut AppState, drag: &mut rune::Drag, tx: &mut rune::Tx| {
                super::editor::drag_chip(s, line, index, &drag_name, field_x, drag, tx);
            }
        })
        .on_secondary_press(move |s: &mut AppState, point, _tx| {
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
            text(&name)
                .font(style)
                .color(theme::kit(scheme, dark).c.text_base),
        );
    chip
}

/// Whether the take flag fits: below 600 pt the sheet has no right margin to speak of.
pub(super) fn take_flag_visible(width: f32) -> bool {
    width >= metrics::TAKE_FLAG_MIN_W
}

/// The window-space top of a section's first line.
///
/// The keyed `section-{index}` highlight is the anchor: it covers the line's first character.
/// A section that opens with an empty line holds only the zero-width [`ANCHOR`], which shapes to
/// no glyph, so its highlight has no rect — a section added from Song Details would then draw no
/// rule and no take flag. The paragraph's lane strip always exists and sits one lane above the
/// line, so it answers the same y.
fn section_top(cx: &Cx<AppState>, index: usize, line: usize) -> Option<f32> {
    if let Some(rect) = cx.layout(&format!("section-{index}")) {
        return Some(rect[1]);
    }
    cx.layout(&format!("chord-strip-{line}"))
        .map(|rect| rect[1] + metrics::LANE_OFFSET)
}

struct TakeFlag {
    name: String,
    duration: String,
    is_main: bool,
}

/// The flag for each section that has a take: the stored main take if it starts there, else the
/// earliest-created take in that section.
fn take_flags(s: &AppState) -> Vec<(usize, TakeFlag)> {
    let Some(song) = s.doc.song.as_ref() else {
        return Vec::new();
    };
    let mut flags = Vec::new();
    for (index, section) in song.sections().iter().enumerate() {
        let main = song
            .main_take
            .and_then(|id| song.takes.iter().find(|take| take.id == id))
            .filter(|take| take.section == Some(section.id));
        let take = main.or_else(|| {
            song.takes
                .iter()
                .filter(|take| take.section == Some(section.id))
                .min_by(|left, right| {
                    left.created_at
                        .cmp(&right.created_at)
                        .then(left.number.cmp(&right.number))
                        .then(left.id.cmp(&right.id))
                })
        });
        let Some(take) = take else {
            continue;
        };
        flags.push((
            index,
            TakeFlag {
                name: format!("take {}", take.number),
                duration: format_duration(take.effective_duration()),
                is_main: Some(take.id) == song.main_take,
            },
        ));
    }
    flags
}

fn take_flag(flag: TakeFlag, section: usize, x: f32, y: f32, theme: LanePaint) -> El {
    let LanePaint { scheme, dark } = theme;
    let kit = theme::kit(scheme, dark);
    let (width, height) = metrics::TAKE_FLAG;
    let accent = if flag.is_main {
        theme::record_red(dark)
    } else {
        kit.c.text_muted
    };
    let name_style = if flag.is_main {
        TextStyle::new(10.5, 600.0)
    } else {
        TextStyle::new(10.5, 400.0)
    };
    let mut card = row()
        .key(format!("take-flag-{section}"))
        .absolute(x, y)
        .w(width)
        .h(height)
        .radius(metrics::TAKE_FLAG_RADIUS)
        .a11y_hidden()
        .fill(if flag.is_main {
            theme::record_red(dark).alpha(0.06)
        } else {
            Color::TRANSPARENT
        })
        .border(1.0, kit.c.border_muted)
        .child(
            el().w(metrics::TAKE_FLAG_ACCENT_W)
                .h(height)
                .radius(1.0)
                .fill(accent),
        );
    let mut heading = row().gap(4.0).items_center();
    if flag.is_main {
        heading = heading.child(
            text("MAIN")
                .font(TextStyle::new(7.5, 700.0))
                .color(theme::record_red(dark))
                .px(3.0)
                .h(11.0)
                .radius(2.0)
                .fill(theme::record_red(dark).alpha(0.12)),
        );
    }
    heading = heading.child(text(flag.name).font(name_style).color(kit.c.text_base));
    let body = col()
        .grow(1.0)
        .px(8.0)
        .py(4.0)
        .gap(1.0)
        .child(heading)
        .child(
            text(flag.duration)
                .font(theme::type_::mono(8.5, 400.0))
                .color(kit.c.text_muted),
        );
    card = card.child(body);
    card
}

/// A drag ghost's absolute rect for the overlay layer.
pub(super) fn ghost(s: &AppState, dark: bool) -> Option<El> {
    let drag: &DragState = s.chords.drag.as_ref()?;
    if !drag.moved {
        return None;
    }
    let style = chord_style(s);
    let width = chip_width(&drag.name, style);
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
            .absolute(
                drag.point[0] - width * 0.5,
                drag.point[1] - metrics::CHIP_H * 0.5,
            )
            .w(width)
            .h(metrics::CHIP_H)
            .items_center()
            .justify_center()
            .radius(metrics::CHIP_RADIUS)
            .fill(theme::chip_bg(dark).alpha(0.9))
            .border(1.0, outline)
            .a11y_hidden()
            .child(
                text(&drag.name)
                    .font(style)
                    .color(theme::kit(scheme, dark).c.text_base),
            ),
    )
}
