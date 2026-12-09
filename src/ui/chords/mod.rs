//! Chord lane and chord editing. U11 owns this module.
//!
//! The sheet's chords are `Chord { at: UTF-8 byte, name }` values beside the text (ADR-3). This
//! module paints them as keyed `TextHighlight`s over their character, puts an interactive pill in
//! the lane above the line, and owns the app-side chord undo log. It deliberately keeps all state
//! in [`ChordUi`]: `AppState` is a Phase-0 file and its field list is fixed (ADR-5).
//!
//! **Verdict B (U01).** Keyed highlight rects are exact on a proportional, wrapped field. While
//! an IME composes they are not, so the chips and lane pills are omitted while
//! [`TextEdit::is_composing`]; overlines, section rules and the lane gaps stay (Rune remaps
//! those). A take flag anchored to a keyed highlight is omitted too: it would move under the
//! composition just as the chip does.
//!
//! **Undo.** Chord mutations are app state, not text attributes, so `TextEdit`'s history cannot
//! see them. [`undo`] reverses chord edits from the current sheet text generation. A later text edit
//! can rebase or remove chords, so earlier deltas stay unavailable even if the lyrics return to
//! the same text.

mod editor;
mod lane;
#[cfg(test)]
mod tests;

use rune::{Key, KeyEvent, Mods, PointerPress, TextEdit, Tx};

use crate::app::AppState;
use crate::domain::Chord;
use crate::theme::metrics;

/// One chord mutation, newest last. Enough to reverse a set, a clear or a move; the log is capped
/// so a long editing session cannot grow it without bound.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ChordDelta {
    Set {
        line: usize,
        at: u32,
        before: Option<String>,
        after: String,
    },
    Clear {
        line: usize,
        at: u32,
        before: String,
    },
    Move {
        from_line: usize,
        from_at: u32,
        to_line: usize,
        to_at: u32,
        name: String,
    },
}

/// Which history ⌘Z should see first.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum OpKind {
    #[default]
    Text,
    Chord,
}

/// The chip currently being dragged. `point` is in window points for the ghost.
pub struct DragState {
    pub line: usize,
    pub index: usize,
    pub name: String,
    pub start: [f32; 2],
    pub point: [f32; 2],
    /// The snapped drop target: `(paragraph, byte relative to the line's lyrics)`, the same
    /// space `Chord::at` and `move_chord` use.
    pub target: Option<(usize, u32)>,
    pub moved: bool,
}

/// The inline chord editor over one chip, or over an empty slot while adding a chip.
///
/// `index == NEW_CHIP` means the editor is adding a chord that does not exist yet: the chip is
/// created only on a non-empty commit.
pub struct EditState {
    pub line: usize,
    pub index: usize,
    pub at: u32,
    pub edit: TextEdit,
    pub valid: bool,
    /// The editor's window point `[x, y]`, read from the line's own byte anchor
    /// (`Tx::text_line` + [`lane::chip_x`]) rather than from a chip's keyed highlight.
    pub anchor: Option<[f32; 2]>,
}

/// `EditState::index` for an editor adding a chord that is not in the document yet.
pub(super) const NEW_CHIP: usize = usize::MAX;

/// The Add Chord popover's draft. `target` is the chip that was selected when it opened, if any.
pub struct PopoverState {
    pub edit: TextEdit,
    pub target: Option<(usize, usize)>,
}

/// A context menu opened on a chip.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ContextState {
    pub line: usize,
    pub index: usize,
    pub point: PointerPress,
}

/// U11's state. `scratch` backs a `text_input` builder's `on_edit` after the editor it belonged
/// to closed in the same frame (the builder needs a stable `&mut TextEdit`).
pub struct ChordUi {
    /// `(paragraph, index into that line's chords)` of the selected chip.
    pub selected: Option<(usize, usize)>,
    pub drag: Option<DragState>,
    pub editing: Option<EditState>,
    pub popover: Option<PopoverState>,
    /// Chord-only history; the field keeps its own text history.
    pub undo: Vec<ChordDelta>,
    pub last_op: OpKind,
    /// Window point of a secondary press on a chip, for the context menu.
    pub context: Option<ContextState>,
    /// The line whose lane the pointer is resting in, for the rail.
    pub hover_line: Option<usize>,
    /// The insertion marker's slot: `(paragraph, absolute byte)` chosen by the hovered lane.
    pub hover_marker: Option<(usize, u32)>,
    /// The sheet text generation shared by all deltas in this log.
    text_generation: u64,
    pub(crate) scratch: TextEdit,
}

impl Default for ChordUi {
    fn default() -> Self {
        Self {
            selected: None,
            drag: None,
            editing: None,
            popover: None,
            undo: Vec::new(),
            last_op: OpKind::Text,
            context: None,
            hover_line: None,
            hover_marker: None,
            text_generation: 0,
            scratch: TextEdit::default(),
        }
    }
}

const UNDO_LIMIT: usize = 64;

/// Rebase a chord offset to a scalar boundary inside `line`. `line.len()` is kept: it is the
/// append slot past the last character, which a drop to the right of the line targets.
fn clamp_rel(line: &str, at: u32) -> Option<usize> {
    // An empty paragraph still has one slot: offset 0, where the first typed character lands.
    if line.is_empty() {
        return Some(0);
    }
    let mut at = (at as usize).min(line.len());
    while at > 0 && !line.is_char_boundary(at) {
        at -= 1;
    }
    Some(at)
}

fn next_boundary(line: &str, at: usize) -> Option<usize> {
    let ch = line.get(at..)?.chars().next()?;
    let next = at + ch.len_utf8();
    (next < line.len()).then_some(next)
}

fn previous_boundary(line: &str, at: usize) -> Option<usize> {
    line.get(..at)?
        .char_indices()
        .last()
        .map(|(index, _)| index)
}

fn record(s: &mut AppState, delta: ChordDelta) {
    if s.chords.last_op == OpKind::Text || s.chords.text_generation != s.doc.text_generation {
        s.chords.undo.clear();
        s.chords.text_generation = s.doc.text_generation;
    }
    if s.chords.undo.len() >= UNDO_LIMIT {
        s.chords.undo.remove(0);
    }
    s.chords.undo.push(delta);
    s.chords.last_op = OpKind::Chord;
    s.doc.revision = s.doc.revision.wrapping_add(1);
}

// --- mutations --------------------------------------------------------------

/// Set a chord at `at` in `line`, replacing one already there. `at` is relative to
/// `Line::lyrics`. Returns whether anything changed.
pub fn set_chord(s: &mut AppState, line: usize, at: u32, name: &str) -> bool {
    let name = name.trim();
    if name.is_empty() {
        return false;
    }
    let Some(slot) = lane::slot_for(s, line) else {
        return false;
    };
    let text = s.doc.edit.text.clone();
    let lyrics = lane::line_text(&text, &slot).to_string();
    let Some(rel) = clamp_rel(&lyrics, at) else {
        return false;
    };
    let Some(section) = s
        .doc
        .song
        .as_mut()
        .and_then(|song| song.sections.get_mut(slot.section))
    else {
        return false;
    };
    let Some(target) = section.lines.get_mut(slot.local) else {
        return false;
    };
    let before = target
        .chords
        .iter()
        .find(|chord| chord.at as usize == rel)
        .map(|chord| chord.name.clone());
    if before.as_deref() == Some(name) {
        return false;
    }
    target.chords.retain(|chord| chord.at as usize != rel);
    target.chords.push(Chord::new(rel as u32, name));
    target.chords.sort_by_key(|chord| chord.at);
    let index = target
        .chords
        .iter()
        .position(|chord| chord.at as usize == rel)
        .unwrap_or(0);
    record(
        s,
        ChordDelta::Set {
            line,
            at: rel as u32,
            before,
            after: name.to_string(),
        },
    );
    s.chords.selected = Some((line, index));
    s.chords.hover_line = Some(line);
    true
}

/// Remove the chord exactly at `at` (relative to the line). Returns whether one was removed.
pub fn clear_chord(s: &mut AppState, line: usize, at: u32) -> bool {
    let Some(slot) = lane::slot_for(s, line) else {
        return false;
    };
    let text = s.doc.edit.text.clone();
    let lyrics = lane::line_text(&text, &slot).to_string();
    let Some(rel) = clamp_rel(&lyrics, at) else {
        return false;
    };
    let Some(section) = s
        .doc
        .song
        .as_mut()
        .and_then(|song| song.sections.get_mut(slot.section))
    else {
        return false;
    };
    let Some(target) = section.lines.get_mut(slot.local) else {
        return false;
    };
    let Some(position) = target
        .chords
        .iter()
        .position(|chord| chord.at as usize == rel)
    else {
        return false;
    };
    let removed = target.chords.remove(position);
    record(
        s,
        ChordDelta::Clear {
            line,
            at: rel as u32,
            before: removed.name,
        },
    );
    s.chords.selected = None;
    true
}

/// Clear the chord on the word around `caret` (an absolute byte). Clicking anywhere in a word's
/// lyrics removes the chip anchored to it, as the shipped controller did.
pub fn clear_under_caret(s: &mut AppState, caret: usize) -> Option<usize> {
    let line = lane::paragraph_of_byte(&s.doc.edit.text, caret);
    let slot = lane::slot_for(s, line)?;
    let text = s.doc.edit.text.clone();
    let lyrics = lane::line_text(&text, &slot);
    if lyrics.is_empty() {
        return None;
    }
    let mut rel = caret
        .saturating_sub(slot.lyrics_start)
        .min(lyrics.len().saturating_sub(1));
    while rel > 0 && !lyrics.is_char_boundary(rel) {
        rel -= 1;
    }
    let section = s
        .doc
        .song
        .as_ref()
        .and_then(|song| song.sections.get(slot.section))?;
    let target = section.lines.get(slot.local)?;
    if target.chords.iter().any(|chord| chord.at as usize == rel) {
        return clear_chord(s, line, rel as u32).then_some(line);
    }

    let whitespace = |at: usize| {
        lyrics
            .get(at..)
            .and_then(|tail| tail.chars().next())
            .is_some_and(char::is_whitespace)
    };
    while rel > 0 && whitespace(rel) {
        rel -= 1;
    }
    if whitespace(rel) {
        return None;
    }
    let mut start = rel;
    while start > 0 && !whitespace(start.saturating_sub(1)) {
        start -= 1;
    }
    let mut end = rel;
    while end + 1 < lyrics.len() && !whitespace(end + 1) {
        end += 1;
    }
    let found = target
        .chords
        .iter()
        .find(|chord| (chord.at as usize) >= start && (chord.at as usize) <= end)
        .map(|chord| chord.at)?;
    clear_chord(s, line, found).then_some(line)
}

/// Move a chord from one line/byte to another, refusing occupied targets. A successful move
/// records undo and arms autosave.
pub fn move_chord(
    s: &mut AppState,
    from_line: usize,
    from_at: u32,
    to_line: usize,
    to_at: u32,
    tx: &mut Tx,
) -> bool {
    if from_line == to_line && from_at == to_at {
        return false;
    }
    let Some(from_slot) = lane::slot_for(s, from_line) else {
        return false;
    };
    let Some(to_slot) = lane::slot_for(s, to_line) else {
        return false;
    };
    let text = s.doc.edit.text.clone();
    let from_text = lane::line_text(&text, &from_slot).to_string();
    let to_text = lane::line_text(&text, &to_slot).to_string();
    let Some(from_rel) = clamp_rel(&from_text, from_at) else {
        return false;
    };
    let Some(to_rel) = clamp_rel(&to_text, to_at) else {
        return false;
    };
    let source = s
        .doc
        .song
        .as_ref()
        .and_then(|song| song.sections.get(from_slot.section))
        .and_then(|section| section.lines.get(from_slot.local))
        .and_then(|line| {
            line.chords
                .iter()
                .position(|chord| chord.at as usize == from_rel)
        });
    let Some(source_index) = source else {
        return false;
    };
    let name = s
        .doc
        .song
        .as_ref()
        .and_then(|song| song.sections.get(from_slot.section))
        .and_then(|section| section.lines.get(from_slot.local))
        .and_then(|line| line.chords.get(source_index))
        .map(|chord| chord.name.clone());
    let Some(name) = name else {
        return false;
    };
    let exclude = if from_line == to_line {
        source_index as isize
    } else {
        -1
    };
    if !lane::is_placement_free(s, to_line, to_rel as u32, &name, exclude) {
        return false;
    }

    if from_line == to_line {
        if let Some(section) = s
            .doc
            .song
            .as_mut()
            .and_then(|song| song.sections.get_mut(from_slot.section))
            && let Some(line) = section.lines.get_mut(from_slot.local)
        {
            line.chords.remove(source_index);
            line.chords.push(Chord::new(to_rel as u32, name.clone()));
            line.chords.sort_by_key(|chord| chord.at);
        }
    } else {
        let mut removed = None;
        if let Some(section) = s
            .doc
            .song
            .as_mut()
            .and_then(|song| song.sections.get_mut(from_slot.section))
            && let Some(line) = section.lines.get_mut(from_slot.local)
            && source_index < line.chords.len()
        {
            removed = Some(line.chords.remove(source_index));
        }
        if let Some(chord) = removed
            && let Some(section) = s
                .doc
                .song
                .as_mut()
                .and_then(|song| song.sections.get_mut(to_slot.section))
            && let Some(line) = section.lines.get_mut(to_slot.local)
        {
            line.chords.push(Chord::new(to_rel as u32, chord.name));
            line.chords.sort_by_key(|chord| chord.at);
        } else {
            return false;
        }
    }

    record(
        s,
        ChordDelta::Move {
            from_line,
            from_at: from_rel as u32,
            to_line,
            to_at: to_rel as u32,
            name: name.clone(),
        },
    );
    let index = s
        .doc
        .song
        .as_ref()
        .and_then(|song| song.sections.get(to_slot.section))
        .and_then(|section| section.lines.get(to_slot.local))
        .and_then(|line| {
            line.chords
                .iter()
                .position(|chord| chord.at as usize == to_rel)
        })
        .unwrap_or(0);
    s.chords.selected = Some((to_line, index));
    s.chords.hover_line = Some(to_line);
    crate::ui::save::mark_dirty(s, tx);
    true
}

/// Nudge the selected chord `delta` characters (`-1` or `1`) inside its line. Stops at the line
/// edge and refuses an occupied slot.
pub fn nudge(s: &mut AppState, line: usize, index: usize, delta: isize, tx: &mut Tx) -> bool {
    if delta == 0 {
        return false;
    }
    let Some(slot) = lane::slot_for(s, line) else {
        return false;
    };
    let text = s.doc.edit.text.clone();
    let lyrics = lane::line_text(&text, &slot).to_string();
    let Some(chord) = s
        .doc
        .song
        .as_ref()
        .and_then(|song| song.sections.get(slot.section))
        .and_then(|section| section.lines.get(slot.local))
        .and_then(|line| line.chords.get(index))
        .map(|chord| chord.at)
    else {
        return false;
    };
    let current = chord as usize;
    let target = if delta < 0 {
        previous_boundary(&lyrics, current)
    } else {
        next_boundary(&lyrics, current)
    };
    let Some(target) = target else {
        return false;
    };
    move_chord(s, line, chord, line, target as u32, tx)
}

/// Set a chord near `caret`: the caret's own character if free, else the nearest free character on
/// that line by chip centre X. Returns the paragraph that received the chord.
pub fn set_near(s: &mut AppState, caret: usize, name: &str) -> Option<usize> {
    let name = name.trim();
    if name.is_empty() {
        return None;
    }
    let text = s.doc.edit.text.clone();
    let line = lane::paragraph_of_byte(&text, caret);
    let slot = lane::slot_for(s, line)?;
    let lyrics = lane::line_text(&text, &slot).to_string();
    if lyrics.is_empty() {
        // A fresh section has no text yet; a chord at offset 0 is still meaningful and keeps
        // ⌘K / Add Chord working right after "Add section".
        return set_chord(s, line, 0, name).then_some(slot.lyrics_start);
    }
    let mut rel = caret
        .saturating_sub(slot.lyrics_start)
        .min(lyrics.len().saturating_sub(1));
    while rel > 0 && !lyrics.is_char_boundary(rel) {
        rel -= 1;
    }
    let target = if lane::is_placement_free(s, line, rel as u32, name, -1) {
        Some(rel)
    } else {
        lane::nearest_free(s, line, &lyrics, rel, name, -1)
            .map(|abs| abs.saturating_sub(slot.lyrics_start))
    }?;
    set_chord(s, line, target as u32, name).then_some(line)
}

/// Reverse the newest chord mutation. Returns whether one was reversed.
fn undo_last(s: &mut AppState) -> bool {
    if s.chords.last_op != OpKind::Chord {
        return false;
    }
    if s.chords.text_generation != s.doc.text_generation {
        s.chords.last_op = OpKind::Text;
        return false;
    }
    let Some(delta) = s.chords.undo.pop() else {
        return false;
    };
    let changed = match delta.clone() {
        ChordDelta::Set {
            line,
            at,
            before,
            after: _,
        } => match before {
            Some(name) => set_without_log(s, line, at, &name),
            None => remove_without_log(s, line, at).is_some(),
        },
        ChordDelta::Clear { line, at, before } => set_without_log(s, line, at, &before),
        ChordDelta::Move {
            from_line,
            from_at,
            to_line,
            to_at,
            name,
        } => move_without_log(s, to_line, to_at, from_line, from_at, &name),
    };
    if changed {
        s.doc.revision = s.doc.revision.wrapping_add(1);
        s.chords.selected = None;
        if s.chords.undo.is_empty() {
            s.chords.last_op = OpKind::Text;
        }
    } else {
        // The delta no longer matches the document. Yield to text history instead of retrying
        // the same entry on every ⌘Z.
        s.chords.undo.push(delta);
        s.chords.last_op = OpKind::Text;
    }
    changed
}

/// ⌘Z route. Returns false so the caller can hand the key to the field.
pub fn undo(s: &mut AppState, tx: &mut Tx) -> bool {
    if !undo_last(s) {
        return false;
    }
    crate::ui::save::mark_dirty(s, tx);
    true
}

fn set_without_log(s: &mut AppState, line: usize, at: u32, name: &str) -> bool {
    let Some(slot) = lane::slot_for(s, line) else {
        return false;
    };
    let Some(section) = s
        .doc
        .song
        .as_mut()
        .and_then(|song| song.sections.get_mut(slot.section))
    else {
        return false;
    };
    let Some(target) = section.lines.get_mut(slot.local) else {
        return false;
    };
    target.chords.retain(|chord| chord.at != at);
    target.chords.push(Chord::new(at, name));
    target.chords.sort_by_key(|chord| chord.at);
    true
}

fn remove_without_log(s: &mut AppState, line: usize, at: u32) -> Option<String> {
    let slot = lane::slot_for(s, line)?;
    let section = s.doc.song.as_mut()?.sections.get_mut(slot.section)?;
    let target = section.lines.get_mut(slot.local)?;
    let index = target.chords.iter().position(|chord| chord.at == at)?;
    Some(target.chords.remove(index).name)
}

fn move_without_log(
    s: &mut AppState,
    from_line: usize,
    from_at: u32,
    to_line: usize,
    to_at: u32,
    name: &str,
) -> bool {
    let Some(from_slot) = lane::slot_for(s, from_line) else {
        return false;
    };
    let Some(to_slot) = lane::slot_for(s, to_line) else {
        return false;
    };
    let removed = s
        .doc
        .song
        .as_mut()
        .and_then(|song| song.sections.get_mut(from_slot.section))
        .and_then(|section| section.lines.get_mut(from_slot.local))
        .and_then(|line| {
            let index = line.chords.iter().position(|chord| chord.at == from_at)?;
            Some(line.chords.remove(index))
        });
    if removed.is_none() {
        return false;
    }
    if let Some(section) = s
        .doc
        .song
        .as_mut()
        .and_then(|song| song.sections.get_mut(to_slot.section))
        && let Some(line) = section.lines.get_mut(to_slot.local)
    {
        line.chords.retain(|chord| chord.at != to_at);
        line.chords.push(Chord::new(to_at, name));
        line.chords.sort_by_key(|chord| chord.at);
        true
    } else {
        false
    }
}

// --- editing ----------------------------------------------------------------

/// Anchor the editor from the chord's byte: the line's window rect plus [`lane::chip_x`]. The
/// chip's keyed highlight cannot anchor a chip that does not exist yet, and the byte anchor is
/// the shipped geometry (`chipRect` + the 3 pt editor offset).
fn anchor_edit(s: &AppState, line: usize, at: u32, tx: &mut Tx) {
    let Some(slot) = lane::slot_for(s, line) else {
        return;
    };
    let text = s.doc.edit.text.as_str();
    let lyrics = lane::line_text(text, &slot);
    let mut rel = (at as usize).min(lyrics.len());
    while rel > 0 && !lyrics.is_char_boundary(rel) {
        rel -= 1;
    }
    let x = lane::chip_x(lyrics, rel, lane::lyric_style(s));
    let abs = slot.lyrics_start + rel;
    let y_in_lane = (metrics::LANE_OFFSET - metrics::CHIP_H) * 0.5;
    tx.text_line("lyrics", abs, move |s: &mut AppState, line_rect, _| {
        let Some(rect) = line_rect else {
            return;
        };
        let Some(edit) = s.chords.editing.as_mut() else {
            return;
        };
        if edit.line != line || edit.at != at {
            return;
        }
        edit.anchor = Some([
            rect.rect[0] + x,
            rect.rect[1] - metrics::LANE_OFFSET + y_in_lane - 3.0,
        ]);
    });
}

/// Open the inline editor over the selected chip, optionally pre-filled with a typed character.
pub fn begin_edit(s: &mut AppState, line: usize, index: usize, initial: Option<&str>, tx: &mut Tx) {
    let Some(chord) = s
        .doc
        .song
        .as_ref()
        .and_then(|song| song.sections.get(lane::section_of_paragraph(s, line)?))
        .and_then(|section| section.lines.get(lane::local_of_paragraph(s, line)?))
        .and_then(|line| line.chords.get(index))
    else {
        return;
    };
    let text = initial.unwrap_or(&chord.name);
    let mut edit = TextEdit::new(text);
    let end = edit.text.len();
    edit.set_caret(end);
    s.chords.selected = Some((line, index));
    s.chords.popover = None;
    s.chords.context = None;
    s.chords.drag = None;
    s.chords.hover_marker = None;
    s.chords.editing = Some(EditState {
        line,
        index,
        at: chord.at,
        valid: true,
        edit,
        anchor: None,
    });
    anchor_edit(s, line, chord.at, tx);
    tx.focus_when_shown("inline-chord-field", true);
}

/// Open an empty inline editor at an absolute byte, before any chip exists. The chip is created
/// only if the editor commits a non-empty name.
pub(super) fn begin_add(s: &mut AppState, line: usize, abs: usize, tx: &mut Tx) {
    if s.doc.edit.is_composing() {
        return;
    }
    let Some(slot) = lane::slot_for(s, line) else {
        return;
    };
    let lyrics = lane::line_text(&s.doc.edit.text, &slot).to_string();
    if abs < slot.lyrics_start || abs > slot.end {
        return;
    }
    let mut rel = abs - slot.lyrics_start;
    if lyrics.is_empty() {
        // The empty line's only character slot is byte 0, where the first typed glyph lands.
        rel = 0;
    } else {
        if rel >= lyrics.len() {
            return;
        }
        while rel > 0 && !lyrics.is_char_boundary(rel) {
            rel -= 1;
        }
    }
    let at = rel as u32;
    s.chords.selected = None;
    s.chords.popover = None;
    s.chords.context = None;
    s.chords.drag = None;
    s.chords.hover_marker = None;
    s.chords.hover_line = Some(line);
    s.chords.editing = Some(EditState {
        line,
        index: NEW_CHIP,
        at,
        valid: true,
        edit: TextEdit::new(""),
        anchor: None,
    });
    anchor_edit(s, line, at, tx);
    tx.focus_when_shown("inline-chord-field", true);
}

fn validate_edit(s: &mut AppState) -> bool {
    let Some(edit) = s.chords.editing.as_ref() else {
        return false;
    };
    let name = edit.edit.text.trim().to_string();
    let valid = if name.is_empty() {
        true
    } else {
        let exclude = if edit.index == NEW_CHIP {
            -1
        } else {
            edit.index as isize
        };
        lane::is_placement_free(s, edit.line, edit.at, &name, exclude)
    };
    if let Some(edit) = s.chords.editing.as_mut() {
        edit.valid = valid;
    }
    valid
}

/// Commit the inline editor. An empty value clears an existing chord and adds nothing to an empty
/// slot; an invalid name keeps the editor open.
pub(super) fn commit_edit(s: &mut AppState, tx: &mut Tx) -> bool {
    let Some((line, index, at, name)) = s.chords.editing.as_ref().map(|edit| {
        (
            edit.line,
            edit.index,
            edit.at,
            edit.edit.text.trim().to_string(),
        )
    }) else {
        return false;
    };
    if name.is_empty() {
        s.chords.editing = None;
        s.chords.selected = None;
        if index != NEW_CHIP && clear_chord(s, line, at) {
            crate::ui::save::mark_dirty(s, tx);
        }
        tx.focus("lyrics", false);
        return true;
    }
    if !validate_edit(s) {
        return false;
    }
    if !set_chord(s, line, at, &name) {
        // The name was already this (or the line changed under the editor): close without a
        // write, as the shipped field did.
        s.chords.editing = None;
        tx.focus("lyrics", false);
        return true;
    }
    s.chords.editing = None;
    crate::ui::save::mark_dirty(s, tx);
    tx.focus("lyrics", false);
    true
}

pub(super) fn cancel_edit(s: &mut AppState, tx: &mut Tx) {
    s.chords.editing = None;
    tx.focus("lyrics", false);
}

/// Dismiss the inline editor because the user left it (a press outside the field, or the field
/// losing focus). A valid, non-empty draft commits; an empty or invalid draft is cancelled, so
/// an empty slot adds no chip and an invalid name is discarded rather than left open. Unlike
/// Enter, which keeps an invalid draft open for fixing. Idempotent: the focus change that
/// `commit_edit`/`cancel_edit` cause re-enters here with `editing` already `None` and no-ops.
pub(super) fn dismiss_edit(s: &mut AppState, tx: &mut Tx) {
    let Some(edit) = s.chords.editing.as_ref() else {
        return;
    };
    let name = edit.edit.text.trim().to_string();
    let valid = !name.is_empty() && validate_edit(s);
    let committed = valid && commit_edit(s, tx);
    if !committed {
        cancel_edit(s, tx);
    }
    // Clear hover after the commit/cancel: `set_chord` re-arms `hover_line` on a commit.
    s.chords.hover_line = None;
    s.chords.hover_marker = None;
}

/// Open (or close) the Add Chord popover. Wired to ⌘K by the menu unit.
pub fn add_chord(s: &mut AppState, tx: &mut Tx) {
    if s.chords.popover.is_some() {
        s.chords.popover = None;
        return;
    }
    s.chords.editing = None;
    s.chords.drag = None;
    s.chords.context = None;
    s.chords.popover = Some(PopoverState {
        edit: TextEdit::new(""),
        target: s.chords.selected,
    });
    tx.focus_when_shown("add-chord-field", true);
}

/// Apply the popover's name at its target chip, or snap it near the caret.
pub(super) fn apply_popover(s: &mut AppState, tx: &mut Tx) -> bool {
    let Some(popover) = s.chords.popover.as_ref() else {
        return false;
    };
    let name = popover.edit.text.trim().to_string();
    if name.is_empty() {
        return false;
    }
    let target = popover.target;
    let applied = match target {
        Some((line, index)) => s
            .doc
            .song
            .as_ref()
            .and_then(|song| song.sections.get(lane::section_of_paragraph(s, line)?))
            .and_then(|section| section.lines.get(lane::local_of_paragraph(s, line)?))
            .and_then(|line| line.chords.get(index))
            .map(|chord| chord.at)
            .is_some_and(|at| set_chord(s, line, at, &name)),
        None => set_near(s, s.doc.edit.focus, &name).is_some(),
    };
    if applied {
        s.chords.popover = None;
        crate::ui::save::mark_dirty(s, tx);
        tx.focus("lyrics", false);
    }
    applied
}

pub(super) fn apply_popover_name(s: &mut AppState, name: &str, tx: &mut Tx) {
    if let Some(popover) = s.chords.popover.as_mut() {
        popover.edit = TextEdit::new(name);
    }
    apply_popover(s, tx);
}

pub(super) fn clear_popover(s: &mut AppState, tx: &mut Tx) {
    let target = s.chords.popover.as_ref().and_then(|popover| popover.target);
    let cleared = match target {
        Some((line, index)) => s
            .doc
            .song
            .as_ref()
            .and_then(|song| song.sections.get(lane::section_of_paragraph(s, line)?))
            .and_then(|section| section.lines.get(lane::local_of_paragraph(s, line)?))
            .and_then(|line| line.chords.get(index))
            .map(|chord| chord.at)
            .is_some_and(|at| clear_chord(s, line, at)),
        None => clear_under_caret(s, s.doc.edit.focus).is_some(),
    };
    s.chords.popover = None;
    if cleared {
        crate::ui::save::mark_dirty(s, tx);
    }
    tx.focus("lyrics", false);
}

/// Every distinct chord name in the song, case-insensitively, in first-seen order.
pub fn chord_names(s: &AppState) -> Vec<String> {
    let mut names: Vec<String> = Vec::new();
    let Some(song) = s.doc.song.as_ref() else {
        return names;
    };
    for section in &song.sections {
        for line in &section.lines {
            for chord in &line.chords {
                if !names
                    .iter()
                    .any(|name| name.eq_ignore_ascii_case(&chord.name))
                {
                    names.push(chord.name.clone());
                }
            }
        }
    }
    names
}

/// Close the chip context menu. Returns whether one was open, so a key router can consume the
/// Escape that dismissed it.
pub fn close_context(s: &mut AppState) -> bool {
    s.chords.context.take().is_some()
}

/// The keyboard map for a selected chip. Bare keys only; Command combinations stay in the menu.
pub fn on_key(s: &mut AppState, ev: &KeyEvent, tx: &mut Tx) -> bool {
    // Chips are a workspace surface and are unmounted on Settings. A leftover selection must not
    // consume the screen's keys: Escape belongs to Done, not to an invisible deselect.
    if s.screen == crate::app::Screen::Settings {
        return false;
    }
    if s.chords.editing.is_some() || s.chords.popover.is_some() {
        return false;
    }
    // The chip menu is an overlay; Escape closes it before deselecting the chip.
    if ev.mods == Mods::default() && matches!(&ev.key, Key::Escape) && close_context(s) {
        return true;
    }
    let Some((line, index)) = s.chords.selected else {
        return false;
    };
    if ev.mods != Mods::default() {
        s.chords.selected = None;
        return false;
    }
    match &ev.key {
        Key::Escape => {
            s.chords.selected = None;
            tx.focus("lyrics", false);
            true
        }
        Key::Left => nudge(s, line, index, -1, tx),
        Key::Right => nudge(s, line, index, 1, tx),
        Key::Enter => {
            begin_edit(s, line, index, None, tx);
            true
        }
        Key::Delete | Key::Backspace => {
            let at = s
                .doc
                .song
                .as_ref()
                .and_then(|song| song.sections.get(lane::section_of_paragraph(s, line)?))
                .and_then(|section| section.lines.get(lane::local_of_paragraph(s, line)?))
                .and_then(|line| line.chords.get(index))
                .map(|chord| chord.at);
            let Some(at) = at else {
                s.chords.selected = None;
                return true;
            };
            clear_chord(s, line, at);
            crate::ui::save::mark_dirty(s, tx);
            tx.focus("lyrics", false);
            true
        }
        Key::Text(text) if !text.is_empty() && text.chars().all(|ch| !ch.is_control()) => {
            begin_edit(s, line, index, Some(text), tx);
            true
        }
        _ => false,
    }
}

// --- view -------------------------------------------------------------------

/// Add chips, section rules, lane pills and take flags to the sheet's field.
pub fn decorate(s: &AppState, cx: &mut rune::Cx<AppState>, field: rune::El) -> rune::El {
    lane::decorate(s, cx, field)
}

/// The overlay layer for the inline editor, Add Chord popover, drag ghost and context menu.
pub fn layer(s: &AppState, cx: &mut rune::Cx<AppState>) -> Vec<rune::El> {
    editor::layer(s, cx)
}

// --- scenes -----------------------------------------------------------------

fn scene_store() -> crate::store::Store {
    crate::store::Store::for_scene("chords")
}

fn scene_open(s: &mut AppState, song: crate::domain::Song) {
    use crate::app::Selection;
    s.selection = Selection::Song(song.id);
    s.doc.store = Some(scene_store());
    s.doc.open(song);
}

/// `chords`: the shipped four-section fixture, the first line's second chip selected.
pub fn scene_chords(s: &mut AppState) {
    scene_open(s, crate::domain::fixtures::small_song());
    s.chords.selected = Some((0, 1));
    s.chords.hover_line = Some(0);
}

/// `chords-drag`: a chip mid-drag over its line.
pub fn scene_chords_drag(s: &mut AppState) {
    scene_open(s, crate::domain::fixtures::small_song());
    let line = 0;
    let index = 1;
    let name = s
        .doc
        .song
        .as_ref()
        .and_then(|song| song.sections.first())
        .and_then(|section| section.lines.first())
        .and_then(|line| line.chords.get(index))
        .map(|chord| chord.name.clone())
        .unwrap_or_else(|| "Amaj7".to_string());
    s.chords.selected = Some((line, index));
    s.chords.drag = Some(DragState {
        line,
        index,
        name,
        start: [320.0, 120.0],
        point: [368.0, 118.0],
        target: Some((line, 22)),
        moved: true,
    });
}

/// `chords-inline`: the inline editor open over the first chip.
pub fn scene_chords_inline(s: &mut AppState) {
    scene_open(s, crate::domain::fixtures::small_song());
    let line = 0;
    let index = 0;
    let at = 0;
    let mut edit = TextEdit::new("E/B");
    edit.set_caret(3);
    s.chords.selected = Some((line, index));
    s.chords.editing = Some(EditState {
        line,
        index,
        at,
        edit,
        valid: true,
        anchor: None,
    });
}

/// `chords-popover`: Add Chord open over the selected chip, through the product path so the
/// field is focused (and ringed) exactly as ⌘K leaves it.
pub fn scene_chords_popover(s: &mut AppState) {
    scene_open(s, crate::domain::fixtures::small_song());
    s.chords.selected = Some((0, 1));
    add_chord(s, &mut Tx::default());
    rune::scene_focus("add-chord-field", true);
}

/// `chords-take-flags`: the fixture with both takes and the main take in the margin.
pub fn scene_chords_take_flags(s: &mut AppState) {
    scene_open(s, crate::domain::fixtures::small_song());
    s.chords.selected = Some((0, 0));
    // The flags need the sheet's 600 pt margin; Focus Mode is the shipped way to widen it.
    let _ = crate::ui::shell::set_focus_mode(s, true);
}
