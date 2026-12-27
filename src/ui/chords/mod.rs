//! Chord events, display state and undo.
//!
//! Chord offsets are UTF-8 bytes in their lyric line. Chips are hidden during input method
//! composition because keyed highlights can move temporarily.
//! Chord undo is scoped to the current lyric edit generation.

mod editor;
mod lane;
pub(super) use lane::{content_width, painted_rects};
#[cfg(test)]
mod tests;

use rune::{Key, KeyEvent, Mods, PointerPress, TextEdit, TextStyle, Tx};

use crate::app::AppState;
use crate::domain::Chord;

/// One chord mutation, newest last. Enough to reverse a set, a clear or a move; the log is capped
/// so a long editing session cannot grow it without bound.
///
/// Every variant carries the affected chip's index (#83), because several distinct chords may
/// share one offset: undo must rename, remove or restore *that* chip, never its whole cluster.
/// Indices are positions in the line's `chords` vec at the moment of the mutation; undo runs
/// newest-first within one text generation, so each delta is reversed against exactly the state
/// its own mutation produced.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ChordDelta {
    Set {
        line: usize,
        index: usize,
        at: u32,
        before: Option<String>,
        after: String,
    },
    Clear {
        line: usize,
        index: usize,
        at: u32,
        before: String,
    },
    Move {
        from_line: usize,
        from_index: usize,
        from_at: u32,
        to_line: usize,
        to_index: usize,
        to_at: u32,
        name: String,
    },
    Paste {
        before: Vec<(usize, Vec<Chord>)>,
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
    /// space `Chord::at` and `move_chord_at_index` use.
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
    /// Opened by typing a character over the selected chip (not by Enter/double-click):
    /// clicking away cancels such a draft instead of committing it, so a stray keystroke
    /// aimed at the lyrics cannot silently rename the chord. Enter still commits.
    pub from_typing: bool,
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

/// `scratch` backs a `text_input` builder's `on_edit` after the editor it belonged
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
    /// Rune-derived visual rows for the current lyric field layout.
    pub(super) row_geometry: lane::RowGeometry,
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
            row_geometry: lane::RowGeometry::default(),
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
    update_history(s, &delta);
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

fn update_history(s: &mut AppState, delta: &ChordDelta) {
    let line = match *delta {
        ChordDelta::Set { line, .. } | ChordDelta::Clear { line, .. } => line,
        ChordDelta::Move {
            from_line, to_line, ..
        } => {
            s.doc.update_chord_history(from_line);
            to_line
        }
        ChordDelta::Paste { ref before } => {
            for (line, _) in before {
                s.doc.update_chord_history(*line);
            }
            return;
        }
    };
    s.doc.update_chord_history(line);
}

pub(super) fn record_paste(s: &mut AppState, before: Vec<(usize, Vec<Chord>)>) {
    record(s, ChordDelta::Paste { before });
}

// --- mutations --------------------------------------------------------------

/// The `(lyric, chord)` styles collision resolution measures with: the sheet's own styles, so
/// a resolved offset is free at the size the user actually sees.
pub(crate) fn line_styles(s: &AppState) -> (TextStyle, TextStyle) {
    (lane::lyric_style(s), lane::chord_style(s))
}

/// The song's stored-to-displayed chord transform.
fn chord_display(s: &AppState) -> crate::domain::ChordDisplay {
    s.doc
        .song
        .as_ref()
        .map(crate::domain::ChordDisplay::for_song)
        .unwrap_or_else(crate::domain::ChordDisplay::identity)
}

/// Shift `line`'s chords forward so no pill touches its neighbour (see
/// `lane::resolve_collisions`). For the sheet layer's non-interactive entry points — text
/// sync, chord paste, load — whose chords never passed `is_placement_free`. Callers normalise
/// first (sorted, deduped); styles come from [`line_styles`].
pub(crate) fn resolve_chords_in_line(
    lyrics: &str,
    chords: &mut [Chord],
    style: TextStyle,
    chord_style: TextStyle,
    display: crate::domain::ChordDisplay,
) {
    lane::resolve_collisions_with(lyrics, chords, style, chord_style, display);
}

/// Re-space every chord at the current display transpose. Changing transpose can change pill
/// widths, so the stored offsets must be re-checked for collisions before the next frame.
pub(crate) fn realign_for_display(s: &mut AppState) {
    if !s.lyric_edit_policy.space_chords {
        return;
    }
    crate::ui::sheet::refresh(s);
    let (lyric_style, chord_style) = line_styles(s);
    let Some(song) = s.doc.song.as_mut() else {
        return;
    };
    let display = crate::domain::ChordDisplay::for_song(song);
    for line in &mut song.lines {
        line.normalize_chords();
        resolve_chords_in_line(
            &line.lyrics,
            &mut line.chords,
            lyric_style,
            chord_style,
            display,
        );
    }
}

/// Where a new chord at `at` joins a sorted chord list: after every chord at or before it, so
/// a chip added to an existing cluster lands last in its offset group (insertion order, #83).
fn insertion_index(chords: &[Chord], at: u32) -> usize {
    chords
        .iter()
        .position(|chord| chord.at > at)
        .unwrap_or(chords.len())
}

/// Set a chord at `at` in `line`. `at` is relative to `Line::lyrics`. Returns whether anything
/// changed.
///
/// This is the offset-addressed form, for callers that hold no chip index (`set_near`, the
/// empty-line Add Chord path): with no chord at `rel` it inserts a new one; with chords there
/// it renames only the *first* of them, leaving any same-offset siblings untouched (#83).
/// Callers that do hold an index must use [`set_chord_at_index`] so the addressed chip — not
/// the first of its cluster — is the one that changes.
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
    let Some(target) = s
        .doc
        .song
        .as_mut()
        .and_then(|song| song.lines.get_mut(slot.line))
    else {
        return false;
    };
    let first = target
        .chords
        .iter()
        .position(|chord| chord.at as usize == rel);
    let (index, before) = match first {
        Some(index) => {
            let before = target.chords[index].name.clone();
            if before == name {
                return false;
            }
            // Renaming the first chip onto a sibling's name would mint an exact duplicate.
            let sibling_named = target.chords.iter().enumerate().any(|(other, chord)| {
                other != index && chord.at as usize == rel && chord.name.eq_ignore_ascii_case(name)
            });
            if sibling_named {
                return false;
            }
            (index, Some(before))
        }
        None => (insertion_index(&target.chords, rel as u32), None),
    };
    match &before {
        Some(_) => target.chords[index].name = name.to_string(),
        None => target.chords.insert(index, Chord::new(rel as u32, name)),
    }
    record(
        s,
        ChordDelta::Set {
            line,
            index,
            at: rel as u32,
            before,
            after: name.to_string(),
        },
    );
    s.chords.selected = Some((line, index));
    s.chords.hover_line = Some(line);
    true
}

/// Rename the chord at `index` in `line` to `name`, leaving every other chord — including
/// same-offset siblings — untouched (#83). Returns whether anything changed.
pub fn set_chord_at_index(s: &mut AppState, line: usize, index: usize, name: &str) -> bool {
    let name = name.trim();
    if name.is_empty() {
        return false;
    }
    let Some(slot) = lane::slot_for(s, line) else {
        return false;
    };
    let Some(target) = s
        .doc
        .song
        .as_mut()
        .and_then(|song| song.lines.get_mut(slot.line))
    else {
        return false;
    };
    let Some(chord) = target.chords.get(index) else {
        return false;
    };
    if chord.name == name {
        return false;
    }
    let at = chord.at;
    let sibling_named = target.chords.iter().enumerate().any(|(other, sibling)| {
        other != index && sibling.at == at && sibling.name.eq_ignore_ascii_case(name)
    });
    if sibling_named {
        return false;
    }
    let before = target.chords[index].name.clone();
    target.chords[index].name = name.to_string();
    record(
        s,
        ChordDelta::Set {
            line,
            index,
            at,
            before: Some(before),
            after: name.to_string(),
        },
    );
    s.chords.selected = Some((line, index));
    s.chords.hover_line = Some(line);
    true
}

/// Add a brand-new chord at `at` in `line` without disturbing any chord already there (#83):
/// the new chip joins the end of its offset group. An exact duplicate (same offset,
/// case-insensitive name) is refused. Returns whether a chord was added.
pub(super) fn add_new_chord(s: &mut AppState, line: usize, at: u32, name: &str) -> bool {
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
    let Some(target) = s
        .doc
        .song
        .as_mut()
        .and_then(|song| song.lines.get_mut(slot.line))
    else {
        return false;
    };
    let duplicate = target
        .chords
        .iter()
        .any(|chord| chord.at as usize == rel && chord.name.eq_ignore_ascii_case(name));
    if duplicate {
        return false;
    }
    let index = insertion_index(&target.chords, rel as u32);
    target.chords.insert(index, Chord::new(rel as u32, name));
    record(
        s,
        ChordDelta::Set {
            line,
            index,
            at: rel as u32,
            before: None,
            after: name.to_string(),
        },
    );
    s.chords.selected = Some((line, index));
    s.chords.hover_line = Some(line);
    true
}

/// Remove the chord at `index` in `line` only (#83). Returns whether one was removed.
pub fn clear_chord_at_index(s: &mut AppState, line: usize, index: usize) -> bool {
    let Some(slot) = lane::slot_for(s, line) else {
        return false;
    };
    let Some(target) = s
        .doc
        .song
        .as_mut()
        .and_then(|song| song.lines.get_mut(slot.line))
    else {
        return false;
    };
    if index >= target.chords.len() {
        return false;
    }
    let removed = target.chords.remove(index);
    record(
        s,
        ChordDelta::Clear {
            line,
            index,
            at: removed.at,
            before: removed.name,
        },
    );
    s.chords.selected = None;
    true
}

/// Clear the chord anchored to the word containing the caret byte.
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
    let target = s
        .doc
        .song
        .as_ref()
        .and_then(|song| song.lines.get(slot.line))?;
    // The caret holds no chip index, so the first chip on its character is the one cleared;
    // same-offset siblings stay (#83). The word search below resolves an index directly.
    if let Some(index) = target
        .chords
        .iter()
        .position(|chord| chord.at as usize == rel)
    {
        return clear_chord_at_index(s, line, index).then_some(line);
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
        .position(|chord| (chord.at as usize) >= start && (chord.at as usize) <= end)?;
    clear_chord_at_index(s, line, found).then_some(line)
}

/// Move the chord at `from_index` in `from_line` to `to_at` in `to_line`, refusing occupied
/// targets (cluster-aware, via [`lane::is_placement_free`]). Only that chip moves; its
/// same-offset siblings stay put and repack (#83). A successful move records index-addressed
/// undo and arms autosave.
pub fn move_chord_at_index(
    s: &mut AppState,
    from_line: usize,
    from_index: usize,
    to_line: usize,
    to_at: u32,
    tx: &mut Tx,
) -> bool {
    let Some(from_slot) = lane::slot_for(s, from_line) else {
        return false;
    };
    let Some(to_slot) = lane::slot_for(s, to_line) else {
        return false;
    };
    let text = s.doc.edit.text.clone();
    let from_text = lane::line_text(&text, &from_slot).to_string();
    let to_text = lane::line_text(&text, &to_slot).to_string();
    let Some(source) = s
        .doc
        .song
        .as_ref()
        .and_then(|song| song.lines.get(from_slot.line))
        .and_then(|line| line.chords.get(from_index))
        .map(|chord| (chord.at, chord.name.clone()))
    else {
        return false;
    };
    let (from_at, name) = source;
    let Some(from_rel) = clamp_rel(&from_text, from_at) else {
        return false;
    };
    let Some(to_rel) = clamp_rel(&to_text, to_at) else {
        return false;
    };
    let same_line = from_slot.line == to_slot.line;
    if same_line && from_rel == to_rel {
        return false;
    }
    let exclude = if same_line { from_index as isize } else { -1 };
    if !lane::is_placement_free(s, to_line, to_rel as u32, &name, exclude) {
        return false;
    }

    let to_index = if same_line {
        let Some(line) = s
            .doc
            .song
            .as_mut()
            .and_then(|song| song.lines.get_mut(from_slot.line))
        else {
            return false;
        };
        if from_index >= line.chords.len() {
            return false;
        }
        line.chords.remove(from_index);
        let at = insertion_index(&line.chords, to_rel as u32);
        line.chords
            .insert(at, Chord::new(to_rel as u32, name.clone()));
        at
    } else {
        let removed = s
            .doc
            .song
            .as_mut()
            .and_then(|song| song.lines.get_mut(from_slot.line))
            .filter(|line| from_index < line.chords.len())
            .map(|line| line.chords.remove(from_index));
        let Some(removed) = removed else {
            return false;
        };
        let inserted = s
            .doc
            .song
            .as_mut()
            .and_then(|song| song.lines.get_mut(to_slot.line))
            .map(|line| {
                let at = insertion_index(&line.chords, to_rel as u32);
                line.chords
                    .insert(at, Chord::new(to_rel as u32, name.clone()));
                at
            });
        match inserted {
            Some(at) => at,
            None => {
                // Put the chip back where it was rather than losing it to a vanished target.
                if let Some(line) = s
                    .doc
                    .song
                    .as_mut()
                    .and_then(|song| song.lines.get_mut(from_slot.line))
                {
                    let at = from_index.min(line.chords.len());
                    line.chords.insert(at, removed);
                }
                return false;
            }
        }
    };

    record(
        s,
        ChordDelta::Move {
            from_line,
            from_index,
            from_at: from_rel as u32,
            to_line,
            to_index,
            to_at: to_rel as u32,
            name,
        },
    );
    s.chords.selected = Some((to_line, to_index));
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
        .and_then(|song| song.lines.get(slot.line))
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
    move_chord_at_index(s, line, index, line, target as u32, tx)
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
        // ⌘K / Add Chord working right after "Add section". Add (joining any bunch already
        // there) rather than renaming the first chord at 0.
        return add_new_chord(s, line, 0, name).then_some(line);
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
        lane::nearest_free(
            s,
            &lyrics,
            lane::VisualRow::whole(line, &lyrics),
            rel,
            name,
            -1,
        )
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
            index,
            at,
            before,
            after,
        } => match before {
            Some(name) => rename_without_log(s, line, index, at, &after, &name),
            None => remove_without_log(s, line, index, at, &after).is_some(),
        },
        ChordDelta::Clear {
            line,
            index,
            at,
            before,
        } => insert_without_log(s, line, index, at, &before),
        ChordDelta::Move {
            from_line,
            from_index,
            from_at,
            to_line,
            to_index,
            to_at,
            name,
        } => move_without_log(
            s,
            (to_line, to_index, to_at),
            (from_line, from_index, from_at),
            &name,
        ),
        ChordDelta::Paste { before } => {
            if let Some(song) = s.doc.song.as_mut() {
                for (index, chords) in before {
                    if let Some(line) = song.lines.get_mut(index) {
                        line.chords = chords;
                    }
                }
                true
            } else {
                false
            }
        }
    };
    if changed {
        update_history(s, &delta);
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

/// Undo is generation-scoped and targets the recorded occurrence. A different
/// occurrence can have the same symbol and anchor, so never search by name.
fn addressed_position(chords: &[Chord], index: usize, at: u32, name: &str) -> Option<usize> {
    chords
        .get(index)
        .filter(|chord| chord.at == at && chord.name == name)
        .map(|_| index)
}

/// Insert `chord` at its recorded index when that slot keeps the list sorted by offset —
/// restoring a cleared chip's exact place inside its cluster — else at the sorted insertion
/// point. Returns the position used.
fn insert_at_recorded(chords: &mut Vec<Chord>, index: usize, chord: Chord) -> usize {
    let at = chord.at;
    let recorded_fits = index <= chords.len()
        && (index == 0 || chords[index - 1].at <= at)
        && (index == chords.len() || chords[index].at >= at);
    let position = if recorded_fits {
        index
    } else {
        insertion_index(chords, at)
    };
    chords.insert(position, chord);
    crate::domain::mark_repeated(chords);
    position
}

/// Undo-side rename of the one addressed chip (#83). `current` is the name the mutation left
/// behind; it must still sit at the recorded index/offset.
fn rename_without_log(
    s: &mut AppState,
    line: usize,
    index: usize,
    at: u32,
    current: &str,
    name: &str,
) -> bool {
    let Some(slot) = lane::slot_for(s, line) else {
        return false;
    };
    let Some(target) = s
        .doc
        .song
        .as_mut()
        .and_then(|song| song.lines.get_mut(slot.line))
    else {
        return false;
    };
    let Some(position) = addressed_position(&target.chords, index, at, current) else {
        return false;
    };
    target.chords[position].name = name.to_string();
    crate::domain::mark_repeated(&mut target.chords);
    true
}

/// Undo-side removal of the one addressed chip (#83).
fn remove_without_log(
    s: &mut AppState,
    line: usize,
    index: usize,
    at: u32,
    name: &str,
) -> Option<String> {
    let slot = lane::slot_for(s, line)?;
    let target = s.doc.song.as_mut()?.lines.get_mut(slot.line)?;
    let position = addressed_position(&target.chords, index, at, name)?;
    Some(target.chords.remove(position).name)
}

/// Restore a cleared occurrence at its recorded index, even in a repeated cluster.
fn insert_without_log(s: &mut AppState, line: usize, index: usize, at: u32, name: &str) -> bool {
    let Some(slot) = lane::slot_for(s, line) else {
        return false;
    };
    let Some(target) = s
        .doc
        .song
        .as_mut()
        .and_then(|song| song.lines.get_mut(slot.line))
    else {
        return false;
    };
    insert_at_recorded(&mut target.chords, index, Chord::new(at, name));
    true
}

/// Undo-side move of the one addressed chip back to its recorded index and offset (#83).
/// Same-offset siblings in both lines are left exactly as they are. Endpoints are
/// `(paragraph, chord index, offset)` triples, mirroring [`ChordDelta::Move`].
fn move_without_log(
    s: &mut AppState,
    from: (usize, usize, u32),
    to: (usize, usize, u32),
    name: &str,
) -> bool {
    let (from_line, from_index, from_at) = from;
    let (to_line, to_index, to_at) = to;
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
        .and_then(|song| song.lines.get_mut(from_slot.line))
        .and_then(|line| {
            let position = addressed_position(&line.chords, from_index, from_at, name)?;
            Some((position, line.chords.remove(position)))
        });
    let Some((from_position, removed)) = removed else {
        return false;
    };
    let restore = |s: &mut AppState| {
        if let Some(line) = s
            .doc
            .song
            .as_mut()
            .and_then(|song| song.lines.get_mut(from_slot.line))
        {
            insert_at_recorded(&mut line.chords, from_position, removed);
        }
    };
    let Some(target) = s
        .doc
        .song
        .as_mut()
        .and_then(|song| song.lines.get_mut(to_slot.line))
    else {
        restore(s);
        return false;
    };
    insert_at_recorded(&mut target.chords, to_index, Chord::new(to_at, name));
    true
}

// --- editing ----------------------------------------------------------------

/// Anchor the editor from the chord's byte with Rune's wrap-aware caret geometry. The chip's
/// keyed highlight cannot anchor a chip that does not exist yet; the byte query also works
/// before a chip exists and stays on the right wrapped row and scroll offset. Editing a pill
/// inside a same-offset cluster adds that pill's fan offset (#83), so the editor opens over the
/// addressed chip rather than its first sibling; a new chip anchors at its free offset.
fn anchor_edit(s: &AppState, line: usize, index: Option<usize>, at: u32, tx: &mut Tx) {
    let Some(slot) = lane::slot_for(s, line) else {
        return;
    };
    let text = s.doc.edit.text.as_str();
    let lyrics = lane::line_text(text, &slot);
    let mut rel = (at as usize).min(lyrics.len());
    while rel > 0 && !lyrics.is_char_boundary(rel) {
        rel -= 1;
    }
    let fan = match index {
        Some(index) => s
            .doc
            .song
            .as_ref()
            .and_then(|song| song.lines.get(slot.line))
            .map_or(0.0, |chord_line| {
                lane::cluster_offset_with(
                    lyrics,
                    &chord_line.chords,
                    index,
                    lane::chord_style(s),
                    s.doc
                        .song
                        .as_ref()
                        .map(crate::domain::ChordDisplay::for_song)
                        .unwrap_or_else(crate::domain::ChordDisplay::identity),
                )
            }),
        None => 0.0,
    };
    let m = crate::theme::SheetMetrics::new(s.text_scale);
    let expected_index = index.unwrap_or(NEW_CHIP);
    let abs = slot.lyrics_start + rel;
    let y_in_lane = (m.lane_offset - m.chip_h) * 0.5;
    tx.text_caret_geometry(
        "lyrics",
        abs,
        rune::text::Affinity::Downstream,
        move |s: &mut AppState, geometry, _| {
            let Some(geometry) = geometry else {
                return;
            };
            let Some(edit) = s.chords.editing.as_mut() else {
                return;
            };
            if edit.line != line || edit.at != at || edit.index != expected_index {
                return;
            }
            edit.anchor = Some([
                geometry.rect[0] + fan,
                geometry.rect[1] - m.lane_offset + y_in_lane - m.editor_lift,
            ]);
        },
    );
}

/// Open the inline editor over the selected chip, optionally pre-filled with a typed character.
pub fn begin_edit(s: &mut AppState, line: usize, index: usize, initial: Option<&str>, tx: &mut Tx) {
    let Some(chord) = s
        .doc
        .song
        .as_ref()
        .and_then(|song| song.lines.get(line))
        .and_then(|line| line.chords.get(index))
    else {
        return;
    };
    let text = initial
        .map(str::to_owned)
        .unwrap_or_else(|| chord_display(s).name(&chord.name));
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
        from_typing: initial.is_some(),
        edit,
        anchor: None,
    });
    anchor_edit(s, line, Some(index), chord.at, tx);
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
        from_typing: false,
        edit: TextEdit::new(""),
        anchor: None,
    });
    anchor_edit(s, line, None, at, tx);
    tx.focus_when_shown("inline-chord-field", true);
}

fn validate_edit(s: &mut AppState) -> bool {
    let Some(edit) = s.chords.editing.as_ref() else {
        return false;
    };
    let name = chord_display(s).input(edit.edit.text.trim());
    let valid = if name.is_empty() {
        true
    } else {
        let exclude = if edit.index == NEW_CHIP {
            -1
        } else {
            edit.index as isize
        };
        // Validate against the addressed chip's own offset (#83): its siblings at the same
        // offset are cluster mates, not obstacles, but renaming onto a sibling's exact name
        // would mint a duplicate, so that draft is invalid too.
        let (at, sibling_named) = match lane::slot_for(s, edit.line) {
            Some(slot) => {
                let target = s
                    .doc
                    .song
                    .as_ref()
                    .and_then(|song| song.lines.get(slot.line));
                let at = target
                    .and_then(|line| line.chords.get(edit.index))
                    .map(|chord| chord.at)
                    .unwrap_or(edit.at);
                let sibling_named = target.is_some_and(|line| {
                    line.chords.iter().enumerate().any(|(other, chord)| {
                        other != edit.index
                            && chord.at == at
                            && chord.name.eq_ignore_ascii_case(&name)
                    })
                });
                (at, sibling_named)
            }
            None => (edit.at, false),
        };
        !sibling_named && lane::is_placement_free(s, edit.line, at, &name, exclude)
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
        // Clearing the draft clears only the addressed chip (#83), never its cluster.
        if index != NEW_CHIP && clear_chord_at_index(s, line, index) {
            crate::ui::save::mark_dirty(s, tx);
        }
        tx.focus("lyrics", false);
        return true;
    }
    if !validate_edit(s) {
        return false;
    }
    let name = chord_display(s).input(&name);
    // An existing chip is renamed by index; a new chip is added without disturbing any chord
    // already at the offset (#83).
    let applied = if index == NEW_CHIP {
        add_new_chord(s, line, at, &name)
    } else {
        set_chord_at_index(s, line, index, &name)
    };
    if !applied {
        // The name was already this (or the line changed under the editor): close without a
        // write.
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
/// Enter, which keeps an invalid draft open for fixing. A draft opened by typing over the
/// selected chip also cancels here (see [`EditState::from_typing`]) — Enter is the commit.
/// Idempotent: the focus change that `commit_edit`/`cancel_edit` cause re-enters here with
/// `editing` already `None` and no-ops.
pub(super) fn dismiss_edit(s: &mut AppState, tx: &mut Tx) {
    let Some(edit) = s.chords.editing.as_ref() else {
        return;
    };
    let from_typing = edit.from_typing;
    let name = edit.edit.text.trim().to_string();
    let valid = !name.is_empty() && validate_edit(s);
    let committed = !from_typing && valid && commit_edit(s, tx);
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
    let name = chord_display(s).input(&name);
    let target = popover.target;
    let applied = match target {
        // The popover target is one chip: rename that index only (#83).
        Some((line, index)) => set_chord_at_index(s, line, index, &name),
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
        // Clear only the targeted chip (#83).
        Some((line, index)) => clear_chord_at_index(s, line, index),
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
    let display = crate::domain::ChordDisplay::for_song(song);
    for line in &song.lines {
        for chord in &line.chords {
            let name = display.name(&chord.name);
            if !names.iter().any(|known| known.eq_ignore_ascii_case(&name)) {
                names.push(name);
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
    // An IME composition in the lyrics owns its keystrokes until it commits.
    if s.doc.edit.is_composing() {
        return false;
    }
    // The chip menu is an overlay; Escape closes it before deselecting the chip.
    if ev.mods == Mods::default() && matches!(&ev.key, Key::Escape) && close_context(s) {
        return true;
    }
    // While the lyrics field is focused, typing and caret keys belong to the field:
    // arrows move the caret, typing types, Enter breaks the line — a chip selection left
    // over from a click must not hijack them into nudge/rename. Delete/Backspace still
    // clear the selected chip while the field is focused (the post-rename flow returns
    // focus to the lyrics with the chip selected).
    if tx.focused() == Some("lyrics")
        && matches!(ev.key, Key::Left | Key::Right | Key::Enter | Key::Text(_))
    {
        return false;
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
            // Delete the selected chip by index (#83): same-offset siblings stay selected-safe.
            if !clear_chord_at_index(s, line, index) {
                s.chords.selected = None;
                return true;
            }
            crate::ui::save::mark_dirty(s, tx);
            tx.focus("lyrics", false);
            true
        }
        // Whitespace never opens the rename editor (a Space typed at a selected chip is
        // just a space; Enter on that draft would have cleared the chord).
        Key::Text(text) if !text.trim().is_empty() && text.chars().all(|ch| !ch.is_control()) => {
            begin_edit(s, line, index, Some(text), tx);
            true
        }
        _ => false,
    }
}

// --- view -------------------------------------------------------------------

/// Add chips, section rules and lane pills to the sheet's field.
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

/// `chords`: the four-section fixture, the first line's second chip selected.
pub fn scene_chords(s: &mut AppState) {
    scene_open(s, crate::domain::fixtures::small_song());
    s.chords.selected = Some((0, 1));
    s.chords.hover_line = Some(0);
}

/// `chords-transpose`: the fixture displayed two semitones above its written key.
pub fn scene_chords_transpose(s: &mut AppState) {
    scene_chords(s);
    if let Some(song) = s.doc.song.as_mut() {
        song.key = Some("C".to_owned());
        song.transpose = 2;
    }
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
        .and_then(|song| song.lines.first())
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
        from_typing: false,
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
