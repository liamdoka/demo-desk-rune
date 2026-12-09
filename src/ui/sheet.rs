//! The continuous lyric sheet. U10 owns this.
//!
//! One [`TextEdit`] holds the whole song: every section is a run of paragraphs, separated by
//! paragraph gaps (16 pt, 28 pt before a section). Chords live beside the text as byte offsets on
//! [`Line::chords`]; they are rebased line-by-line on every edit (ADR-3). Section rules and chord
//! chips are U11's; this module publishes the [`SectionAnchor`]s they paint against.
//!
//! The document lifecycle: [`load`] (worker `Store::load`, landed with `update_if`), [`on_edit`]
//! (rebase the edited lines, mark dirty), [`flush`] (write now), and [`view`].
//!
//! **Anchors.** A section with no lines, or an empty first line, materialises a `U+200B` before
//! its text exactly as the Swift codec did, so the paragraph can carry a section anchor. The
//! character is display-only: [`lyric`] strips it when the text goes back into the [`Song`].
//!
//! **Blank lines** are preserved (decision D2): an empty paragraph is an empty [`Line`], not a
//! gap that collapses on save.
//!
//! **Scale.** Edits diff the paragraph list, then touch only the changed lines; the whole document
//! is rebuilt only when a change crosses a section boundary (a huge paste or a cross-section
//! delete), which is the one case where the text alone cannot say which section owns a line.

use std::ops::ControlFlow;

use rune::{Cx, El, ScrollSpec, TextEdit, Tx, col, el, task, text_input};
use rune_kit::Kit;

use crate::app::{AppError, AppState, ErrorKind, Selection};
use crate::copy;
use crate::domain::{Chord, Line, Section, SectionId, SectionKind, Song, SongId, rebase_chords};
use crate::store::{Store, StoreError};
use crate::theme::{self, metrics};
use crate::ui::{chrome, save};

/// The invisible anchor character: materialised at the start of an empty section's first line.
pub const ANCHOR: char = '\u{200B}';

/// Where a section starts, for U11's rule and chip geometry.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SectionAnchor {
    pub id: SectionId,
    /// Paragraph (0-based `\n`-delimited line) the section starts on.
    pub line: usize,
    /// Paragraphs the section owns. Zero is possible after the user deletes every line.
    pub lines: usize,
    /// Byte offset of the section's first paragraph in [`SheetDoc::edit`].
    pub start: usize,
    /// The section's kind, so a rule can be coloured without a second lookup.
    pub kind: SectionKind,
}

/// The loaded song and its editor.
#[derive(Default)]
pub struct SheetDoc {
    /// The open document; `None` shows the empty state.
    pub song: Option<Song>,
    /// The whole-song editor. Undo, IME, paste and selection live here.
    pub edit: TextEdit,
    /// Bumped on load and on every accepted edit, for `memo` versions.
    pub revision: u64,
    /// Bumped when lyrics change or the editor is replaced. Chord deltas only address this
    /// generation's lines and byte offsets.
    pub(crate) text_generation: u64,
    /// Section start offsets into [`Self::edit`], rebuilt when paragraph counts change.
    pub anchors: Vec<SectionAnchor>,
    /// The text [`Self::song`] was last synchronised with (the diff's left side).
    pub text: String,
    /// Where the document came from. In production `None` resolves `Store::open()`; tests and
    /// scenes must set it (`Store::open` is unavailable in test builds).
    pub store: Option<Store>,
    /// Completed writes (diagnostics and tests).
    pub writes: u64,
    /// The newest edit generation handed to the save machine.
    pub(crate) next_attempt: u64,
    /// The newest load request; a late answer with an older value is dropped.
    pub(crate) load_attempt: u64,
    /// The requested document that has yet to replace the one on screen.
    pub(crate) pending_song: Option<SongId>,
    /// Orders a switch's save before any subsequent read or document mutation.
    pub(crate) worker: Option<task::Queue<DocumentWork>>,
}

pub(crate) type DocumentWork = Box<dyn FnOnce() + Send>;

impl SheetDoc {
    /// Install `song` as the open document: normalise its paragraphs, build the text and the
    /// section anchors, and put the caret after the first section's anchor character.
    pub fn open(&mut self, mut song: Song) {
        song.ensure_one_section();
        for section in &mut song.sections {
            // An empty section needs a paragraph, or it could not carry an anchor.
            if section.lines.is_empty() {
                section.lines.push(Line::new(""));
            }
        }
        let (text, anchors) = build_text(&song);
        let caret = anchors
            .first()
            .map(|anchor| anchor.start + anchor_width(&text, anchor.start))
            .unwrap_or(0);
        let mut edit = TextEdit::new(text.clone());
        edit.set_caret(caret.min(text.len()));
        self.song = Some(song);
        self.edit = edit;
        self.text = text;
        self.anchors = anchors;
        self.revision = self.revision.wrapping_add(1);
        self.text_generation = self.text_generation.wrapping_add(1);
    }

    /// The id of the open song, if any.
    pub fn song_id(&self) -> Option<SongId> {
        self.song.as_ref().map(|song| song.id)
    }

    pub(crate) fn enqueue(
        &mut self,
        work: impl FnOnce() + Send + 'static,
    ) -> Result<(), DocumentWork> {
        let worker = self.worker.get_or_insert_with(|| {
            task::queue("demo-desk-document", |work: DocumentWork| {
                work();
                ControlFlow::Continue(())
            })
        });
        worker.send(Box::new(work)).map_err(|error| error.0)
    }
}

/// The store a document writes through: the injected one (tests, scenes) or the production store.
///
/// `Store::open` is deliberately unavailable under `cfg(test)`, so a test that forgets to inject a
/// [`TempRoot`](crate::testsupport::TempRoot) store gets `None` instead of the real library.
pub(crate) fn store(s: &AppState) -> Option<Store> {
    s.doc.store.clone().or_else(|| Store::open().ok())
}

/// Load `id` into the sheet. Flushes the previous document first, then reads on a worker and
/// lands through `AppHandle::update_if`.
///
/// Called by the library when a song row is chosen (U09).
pub fn load(s: &mut AppState, tx: &mut Tx, id: SongId) {
    load_document(s, tx, id, move |store| store.load(id));
}

/// Persist a new song before installing it, under the same load fence as a row selection.
pub fn create(s: &mut AppState, tx: &mut Tx, song: Song) {
    load_document(s, tx, song.id, move |store| {
        store.create(&song)?;
        Ok(song)
    });
}

/// Remove a document whose final snapshot has already been handed to the queue.
pub(crate) fn clear(s: &mut AppState, tx: &mut Tx) {
    tx.cancel_wake(save::WAKE);
    s.doc.song = None;
    s.doc.edit = TextEdit::default();
    s.doc.text.clear();
    s.doc.anchors.clear();
    s.doc.revision = s.doc.revision.wrapping_add(1);
    s.save = save::SaveMachine::Idle;
}

fn load_document(
    s: &mut AppState,
    tx: &mut Tx,
    id: SongId,
    read: impl FnOnce(&Store) -> Result<Song, StoreError> + Send + 'static,
) {
    save::flush(s, tx);

    s.doc.load_attempt = s.doc.load_attempt.wrapping_add(1);
    let attempt = s.doc.load_attempt;
    let edit_attempt = s.doc.next_attempt;
    let Some(store) = store(s) else {
        s.doc.pending_song = None;
        s.error = Some(AppError {
            kind: ErrorKind::Store,
            detail: "no application support folder".to_string(),
        });
        return;
    };
    s.doc.store = Some(store.clone());
    s.doc.pending_song = Some(id);

    let Some(handle) = s.handle.clone() else {
        // No worker queue (unit tests and scenes): the same read, inline.
        land_load(s, tx, attempt, id, edit_attempt, read(&store));
        return;
    };
    if let Err(work) = s.doc.enqueue(move || {
        let outcome = read(&store);
        handle.update_if(move |s, tx| land_load(s, tx, attempt, id, edit_attempt, outcome));
    }) {
        work();
    }
}

/// Applies a finished load. A newer load request makes this answer stale.
fn land_load(
    s: &mut AppState,
    tx: &mut Tx,
    attempt: u64,
    id: SongId,
    edit_attempt: u64,
    outcome: Result<Song, StoreError>,
) -> bool {
    if s.doc.load_attempt != attempt || s.doc.pending_song != Some(id) {
        return false;
    }
    s.doc.pending_song = None;
    match outcome {
        Ok(song) if song.id == id => {
            // The outgoing editor stayed live while the read was queued. Save anything added
            // since the switch began before replacing it, and keep the live document on a reload
            // if that read might predate one of its edits.
            save::flush(s, tx);
            if s.doc.song_id() == Some(id) && s.doc.next_attempt != edit_attempt {
                return true;
            }
            s.doc.open(song);
            s.save = save::SaveMachine::Idle;
            true
        }
        Ok(song) => {
            s.error = Some(AppError {
                kind: ErrorKind::Store,
                detail: format!("document id {} does not match {id}", song.id),
            });
            true
        }
        Err(error) => {
            s.error = Some(AppError {
                kind: ErrorKind::Store,
                detail: error.to_string(),
            });
            true
        }
    }
}

/// Called from the editor's `on_input_change`: rebase the lines that changed, mark the document
/// dirty, arm the debounce. Never parses the whole document (see the module docs).
pub fn on_edit(s: &mut AppState, tx: &mut Tx) {
    if !refresh(s) {
        return;
    }
    s.doc.revision = s.doc.revision.wrapping_add(1);
    save::mark_dirty(s, tx);
}

/// Brings text and document back in step, in both directions.
///
/// 1. If the editor's text moved ahead of the song, rebase the lines that changed into the song.
/// 2. If the song's structure moved ahead of the text (a section added, deleted or renamed by
///    U13/U11), rebuild the text and anchors from the song. A *title* rename leaves the structure
///    alone, so the editor and its undo history are untouched.
///
/// Returns whether the view changed. [`save::flush`] calls it before every write, so a change
/// that never reached `on_input_change` still lands.
pub fn refresh(s: &mut AppState) -> bool {
    let text_changed = sync_text(s);
    let structure_changed = sync_structure(s);
    text_changed || structure_changed
}

/// Rebuild the editor after a **structural** change (a section added or deleted).
///
/// Structure-only on purpose: [`refresh`] syncs text *into* the song first, which would overwrite
/// a just-added section with the old editor text. Callers must flush pending edits before mutating
/// the structure, then call this.
pub fn refresh_structure(s: &mut AppState) -> bool {
    sync_structure(s)
}

/// The text → document direction: rebase the changed lines into the song.
fn sync_text(s: &mut AppState) -> bool {
    let SheetDoc {
        song,
        edit,
        anchors,
        text,
        text_generation,
        ..
    } = &mut s.doc;
    let Some(song) = song.as_mut() else {
        return false;
    };
    if edit.text == *text {
        return false;
    }
    let next = edit.text.clone();
    song.ensure_one_section();
    apply_text(song, anchors, text, &next);
    // A Return before a materialised anchor leaves it at the start of the *next* paragraph,
    // where it is no longer display-only: the editor would keep it while `lyric` strips it, so
    // the next keystroke would embed U+200B. Strip every stray one before the editor and the
    // model diverge. `amend_text` keeps undo and remaps the caret.
    let next = sanitize_anchors(&next, &anchors_for(song, &next));
    if next != edit.text {
        edit.amend_text(next.clone());
    }
    *anchors = anchors_for(song, &next);
    *text = next;
    *text_generation = text_generation.wrapping_add(1);
    true
}

/// The document → text direction: rebuild the editor when the section structure moved.
fn sync_structure(s: &mut AppState) -> bool {
    let SheetDoc {
        song,
        edit,
        anchors,
        text,
        revision,
        text_generation,
        ..
    } = &mut s.doc;
    let Some(song) = song.as_mut() else {
        return false;
    };
    song.ensure_one_section();

    let mut materialised = false;
    for section in &mut song.sections {
        // A new section needs a paragraph, or it could not carry an anchor.
        if section.lines.is_empty() {
            section.lines.push(Line::new(""));
            materialised = true;
        }
    }

    if !materialised && structure_matches(song, anchors) {
        // Only a kind change can reach here: recolour the rule without rebuilding the editor.
        let mut changed = false;
        for (section, anchor) in song.sections.iter().zip(anchors.iter_mut()) {
            if anchor.kind != section.kind {
                anchor.kind = section.kind;
                changed = true;
            }
        }
        return changed;
    }

    let (next, next_anchors) = build_text(song);
    let caret = edit.focus.min(next.len());
    let mut rebuilt = TextEdit::new(next.clone());
    rebuilt.set_caret(caret);
    *edit = rebuilt;
    *text = next;
    *anchors = next_anchors;
    *revision = (*revision).wrapping_add(1);
    *text_generation = text_generation.wrapping_add(1);
    true
}

/// Whether the anchors still describe the song's sections, in order.
fn structure_matches(song: &Song, anchors: &[SectionAnchor]) -> bool {
    song.sections.len() == anchors.len()
        && song
            .sections
            .iter()
            .zip(anchors)
            .all(|(section, anchor)| section.id == anchor.id && section.lines.len() == anchor.lines)
}

// --- text ⇄ document --------------------------------------------------------

/// The sheet text for `song`, plus where each section starts.
fn build_text(song: &Song) -> (String, Vec<SectionAnchor>) {
    let mut text = String::new();
    let mut anchors = Vec::with_capacity(song.sections.len());
    let mut line = 0usize;
    for section in &song.sections {
        anchors.push(SectionAnchor {
            id: section.id,
            line,
            lines: section.lines.len(),
            start: text.len(),
            kind: section.kind,
        });
        for index in 0..section.lines.len() {
            let lyrics = &section.lines[index].lyrics;
            if index == 0 && lyrics.is_empty() {
                text.push(ANCHOR);
            }
            text.push_str(lyrics);
            text.push('\n');
        }
        line += section.lines.len();
    }
    // The last paragraph has no separator after it.
    text.pop();
    (text, anchors)
}

/// Byte offset of every paragraph start in `text`.
fn paragraph_starts(text: &str) -> Vec<usize> {
    let mut starts = Vec::new();
    let mut at = 0usize;
    for line in text.split('\n') {
        starts.push(at);
        at += line.len() + 1;
    }
    starts
}

/// Section anchors derived from the song's line counts and the current text.
fn anchors_for(song: &Song, text: &str) -> Vec<SectionAnchor> {
    let starts = paragraph_starts(text);
    let mut line = 0usize;
    song.sections
        .iter()
        .map(|section| {
            let anchor = SectionAnchor {
                id: section.id,
                line,
                lines: section.lines.len(),
                start: starts.get(line).copied().unwrap_or(text.len()),
                kind: section.kind,
            };
            line += section.lines.len();
            anchor
        })
        .collect()
}

/// The width of the anchor character at `start`, so the caret lands after it.
fn anchor_width(text: &str, start: usize) -> usize {
    if text
        .get(start..)
        .is_some_and(|tail| tail.starts_with(ANCHOR))
    {
        ANCHOR.len_utf8()
    } else {
        0
    }
}

/// The lyric text for one paragraph: a display-only anchor never reaches the document.
///
/// Every `U+200B` goes, not just a leading one: the character only exists so a paragraph can
/// carry a section anchor on screen, and an anchor left mid-line (a Return that moved it) would
/// otherwise be embedded by the next keystroke.
fn lyric(text: &str) -> String {
    if text.contains(ANCHOR) {
        text.replace(ANCHOR, "")
    } else {
        text.to_string()
    }
}

/// The sheet text with every anchor that is not a section's first character removed.
///
/// `anchors` are the section starts in `text`; a section whose first paragraph is empty keeps its
/// anchor, so the paragraph can still carry the rule. Any other `U+200B` is the leftover of a
/// Return typed before an anchor and is dropped.
fn sanitize_anchors(text: &str, anchors: &[SectionAnchor]) -> String {
    if !text.contains(ANCHOR) {
        return text.to_string();
    }
    let mut clean = String::with_capacity(text.len());
    for (at, ch) in text.char_indices() {
        if ch == ANCHOR && !anchors.iter().any(|anchor| anchor.start == at) {
            continue;
        }
        clean.push(ch);
    }
    clean
}

/// The section anchor owning paragraph `line`, if that paragraph exists.
fn locate(anchors: &[SectionAnchor], line: usize) -> Option<&SectionAnchor> {
    let index = anchors
        .partition_point(|anchor| anchor.line <= line)
        .checked_sub(1)?;
    let anchor = anchors.get(index)?;
    (line < anchor.line + anchor.lines).then_some(anchor)
}

/// The index in `song.sections` of the section an anchor names (ids survive reordering).
fn section_index(song: &Song, id: SectionId) -> Option<usize> {
    song.sections.iter().position(|section| section.id == id)
}

/// Length of the common line prefix.
fn common_prefix(old: &[&str], next: &[&str]) -> usize {
    old.iter()
        .zip(next)
        .take_while(|(left, right)| left == right)
        .count()
}

/// Length of the common line suffix, not overlapping the prefix.
fn common_suffix(old: &[&str], next: &[&str], prefix: usize) -> usize {
    let limit = old.len().min(next.len()).saturating_sub(prefix);
    old.iter()
        .rev()
        .zip(next.iter().rev())
        .take(limit)
        .take_while(|(left, right)| left == right)
        .count()
}

/// Rebase the changed lines of `song` onto `next`, keeping the untouched ones.
fn apply_text(song: &mut Song, anchors: &[SectionAnchor], old: &str, next: &str) {
    let old_lines: Vec<&str> = old.split('\n').collect();
    let next_lines: Vec<&str> = next.split('\n').collect();
    let prefix = common_prefix(&old_lines, &next_lines);
    let suffix = common_suffix(&old_lines, &next_lines, prefix);
    let old_end = old_lines.len() - suffix;
    let next_end = next_lines.len() - suffix;

    if old_lines.len() == next_lines.len() {
        // Same paragraph count: rebase each changed line against its own previous text.
        for index in prefix..old_end {
            let Some(anchor) = locate(anchors, index) else {
                continue;
            };
            let Some(section) = section_index(song, anchor.id) else {
                continue;
            };
            let Some(line) = song.sections[section].lines.get_mut(index - anchor.line) else {
                continue;
            };
            line.chords = rebase_chords(old_lines[index], next_lines[index], &line.chords);
            line.lyrics = lyric(next_lines[index]);
        }
        return;
    }

    // Line count changed. When the whole change sits inside one section, splice that section
    // only; otherwise the text can no longer say which section owns a line, so rebuild.
    let owner = locate(anchors, prefix.min(old_lines.len().saturating_sub(1)));
    if let Some(anchor) = owner
        && prefix >= anchor.line
        && old_end <= anchor.line + anchor.lines
        && let Some(section) = section_index(song, anchor.id)
    {
        let local_start = prefix - anchor.line;
        let local_end = old_end - anchor.line;
        let merged = merge_window(
            &song.sections[section],
            local_start,
            local_end,
            &old_lines[prefix..old_end],
            &next_lines[prefix..next_end],
        );
        song.sections[section]
            .lines
            .splice(local_start..local_end, merged);
        return;
    }
    rebuild(song, &next_lines);
}

/// The replacement lines for `old_window` → `next_window` inside one section.
///
/// Paired lines rebase their chords; chords in the part of the window with no counterpart are
/// dropped (ADR-3: chords inside the changed span die with their characters). A line split by a
/// Return keeps the chords to the right of the caret: they ride the character that moved down.
fn merge_window(
    section: &Section,
    local_start: usize,
    local_end: usize,
    old_window: &[&str],
    next_window: &[&str],
) -> Vec<Line> {
    let old = section.lines.get(local_start..local_end).unwrap_or(&[]);
    let mut merged = Vec::with_capacity(next_window.len().max(1));
    let mut old_index = 0usize;
    let mut next_index = 0usize;
    while next_index < next_window.len() {
        let text = next_window[next_index];
        let Some(line) = old.get(old_index) else {
            merged.push(Line::new(lyric(text)));
            next_index += 1;
            continue;
        };
        let previous = old_window.get(old_index).copied().unwrap_or("");
        // A mid-line Return: this new paragraph is the old line's head and the next one its tail,
        // so the split sits at the head's byte length. (A Return at either end of the line never
        // reaches the window: the common prefix/suffix trims it to an inserted empty paragraph.)
        if let Some(tail) = next_window.get(next_index + 1)
            && text.len() < previous.len()
            && previous.starts_with(text)
            && &previous[text.len()..] == *tail
        {
            let (head, moved) = split_line(line, text, tail);
            merged.push(head);
            merged.push(moved);
            old_index += 1;
            next_index += 2;
            continue;
        }
        let mut line = line.clone();
        line.chords = rebase_chords(previous, text, &line.chords);
        line.lyrics = lyric(text);
        merged.push(line);
        old_index += 1;
        next_index += 1;
    }
    if merged.is_empty() {
        merged.push(Line::new(""));
    }
    merged
}

/// Split one line at the head paragraph `head`, keeping the chords before the caret on the head
/// and moving the chords at or after it onto the tail, rebased into the tail's lyrics.
///
/// The caret is the head's length in *lyrics* bytes: the display-only anchor counts for the
/// editor but never for a chord offset. Both halves are re-normalised, so the one-chord-per-
/// character rule (and its last-wins tie-break) holds across the move.
fn split_line(line: &Line, head: &str, tail: &str) -> (Line, Line) {
    let caret = head.len().saturating_sub(anchor_width(head, 0));
    let mut first = line.clone();
    first.lyrics = lyric(head);
    let mut moved = Line::new(lyric(tail));
    let (before, after): (Vec<Chord>, Vec<Chord>) = line
        .chords
        .iter()
        .cloned()
        .partition(|chord| (chord.at as usize) < caret);
    first.chords = before;
    moved.chords = after
        .into_iter()
        .map(|chord| Chord::new(chord.at.saturating_sub(caret as u32), chord.name))
        .collect();
    first.normalize_chords();
    moved.normalize_chords();
    (first, moved)
}

/// Rebuild every section's lines from the text, keeping each section's old line count (the last
/// section absorbs the remainder). Chords survive by position where the line still exists.
fn rebuild(song: &mut Song, next_lines: &[&str]) {
    let mut at = 0usize;
    let last = song.sections.len().saturating_sub(1);
    for (index, section) in song.sections.iter_mut().enumerate() {
        let old = std::mem::take(&mut section.lines);
        let remaining = next_lines.len().saturating_sub(at);
        let count = if index == last {
            remaining
        } else {
            old.len().min(remaining)
        };
        let mut lines = Vec::with_capacity(count.max(1));
        for offset in 0..count {
            let text = next_lines[at + offset];
            let mut line = old.get(offset).cloned().unwrap_or_default();
            line.chords = rebase_chords(
                old.get(offset)
                    .map(|line| line.lyrics.as_str())
                    .unwrap_or(""),
                text,
                &line.chords,
            );
            line.lyrics = lyric(text);
            lines.push(line);
        }
        if lines.is_empty() {
            lines.push(Line::new(""));
        }
        section.lines = lines;
        at += count;
    }
}

// --- view -------------------------------------------------------------------

/// The main pane: the lyric sheet in a vertical scroll.
///
/// The shell calls this where its `sheet_pane` placeholder is; [`standalone`] is the same view as
/// a `fn(&AppState, &mut Cx<AppState>) -> El` for tests.
pub fn view(s: &AppState, cx: &mut Cx<AppState>, k: &Kit) -> El {
    // The flat-main hairlines sit on the pane's shared edges (1 pt each), so the sheet insets past
    // them exactly as the shell's placeholder does.
    let pane = col()
        .key("sheet")
        .w_full()
        .h_full()
        .fill(k.c.bg_base)
        .ml(metrics::HAIRLINE)
        .mr(metrics::HAIRLINE);

    if s.doc.song.is_none() {
        return pane.child(chrome::empty_state(
            k,
            chrome::EmptyState {
                key: "sheet-empty",
                icon: None,
                title: copy::UNTITLED_SONG,
                hint: copy::EMPTY_LIBRARY_HINT,
                action: None,
            },
        ));
    }

    // Body 15 / line height 22 comes from the theme; vertical rhythm comes from paragraph gaps,
    // never from line spacing (a taller line inflates the caret).
    let mut field = text_input(&s.doc.edit, theme::body_style(s.text_scale, s.mono_lyrics))
        .key("lyrics")
        .label("Lyrics")
        .disabled(s.library.archive_write.is_some())
        .w_full()
        .color(k.c.text_base)
        .reveal_caret_on_focus(true)
        // Document, not chat: Return breaks the paragraph. The override is per frame because
        // `sync_structure` rebuilds the `TextEdit`; a model flag alone would be lost. ⌘Return
        // still submits (and Shift/Option+Return break too).
        .return_inserts_newline(true)
        .on_edit(|s: &mut AppState| &mut s.doc.edit)
        .on_input_change(on_edit)
        .on_focus_change(|s: &mut AppState, focused: bool, tx: &mut Tx| {
            if !focused {
                save::flush(s, tx);
            }
        });

    for (at, gap) in paragraph_gaps(s) {
        // The gap belongs to the sheet: a press there keeps the field focused and puts the caret
        // at the end of the paragraph above, as a text view's paragraph spacing does. Rune routes
        // presses in a `line_widget` to the widget, never to the enclosing field.
        field = field.line_widget(
            at,
            gap,
            el().a11y_hidden()
                .on_press_tx(move |s: &mut AppState, tx: &mut Tx| {
                    s.doc.edit.set_caret(at);
                    tx.focus("lyrics", false);
                }),
        );
    }

    let field = crate::ui::chords::decorate(s, cx, field);

    let body = col()
        .key("sheet-body")
        .w_full()
        .px(metrics::TEXT_INSET.0)
        .py(metrics::TEXT_INSET.1)
        .child(field);

    pane.child(
        col()
            .key("sheet-scroll")
            .grow(1.0)
            .min_h(0.0)
            .scroll(ScrollSpec::default())
            .child(body),
    )
}

/// The same view as a plain view function, for `Runtime`/headless tests.
pub fn standalone(s: &AppState, cx: &mut Cx<AppState>) -> El {
    let k = crate::ui::shell::kit(crate::ui::scheme(s), crate::ui::dark(s, cx));
    view(s, cx, k)
}

/// `(newline byte, gap height)` for every paragraph break: 16 pt, 28 pt before a section.
///
/// Rune has no paragraph-spacing property, so the rhythm is a `line_widget` gap below each
/// paragraph's last visual line — the same mechanism the chord lane uses.
fn paragraph_gaps(s: &AppState) -> Vec<(usize, f32)> {
    let starts = paragraph_starts(&s.doc.edit.text);
    let mut anchors = s.doc.anchors.iter().peekable();
    let mut gaps = Vec::with_capacity(starts.len().saturating_sub(1));
    for (index, start) in starts.iter().enumerate().skip(1) {
        while anchors.peek().is_some_and(|anchor| anchor.line < index) {
            anchors.next();
        }
        let gap = if anchors.peek().is_some_and(|anchor| anchor.line == index) {
            metrics::PARA_GAP_SECTION
        } else {
            metrics::PARA_GAP
        };
        gaps.push((start.saturating_sub(1), gap));
    }
    gaps
}

// --- scenes -----------------------------------------------------------------

/// A scratch store for scenes. A dev typing into `--scene sheet` must never write a fixture over
/// a real song, and quitting a scene must not flush one into the library.
fn scene_store() -> Store {
    Store::for_scene("sheet")
}

/// `sheet`: the shipped four-section fixture, chords and all.
pub fn scene_sheet(s: &mut AppState) {
    let song = crate::domain::fixtures::small_song();
    s.selection = Selection::Song(song.id);
    s.doc.store = Some(scene_store());
    s.doc.open(song);
}

/// `sheet-empty`: a fresh song — one `Verse 1` with its single empty anchor line.
pub fn scene_sheet_empty(s: &mut AppState) {
    let song = crate::domain::fixtures::empty_song();
    s.selection = Selection::Song(song.id);
    s.doc.store = Some(scene_store());
    s.doc.open(song);
}

/// `sheet-long`: fifty sections × forty lines, for the typing/paste benchmark (U15 registers it).
pub fn scene_sheet_long(s: &mut AppState) {
    let song = crate::domain::fixtures::long_song();
    s.selection = Selection::Song(song.id);
    s.doc.store = Some(scene_store());
    s.doc.open(song);
}

#[cfg(test)]
mod tests {
    //! The document lifecycle, driven through a real headless app: `load`, typing, the one-second
    //! autosave on the virtual clock, blur, song switch and close.
    //!
    //! Every test writes into its own [`TempRoot`]; nothing touches the real container.

    use std::path::PathBuf;
    use std::time::{Duration, Instant};

    use rune::{App, AppSpec, Env, Key, KeyEvent, Mods, Runtime, Tx};

    use super::*;
    use crate::domain::{Chord, Line, Section, SectionKind, fixtures};
    use crate::testsupport::TempRoot;
    use crate::ui::save::{self, SaveMachine};

    // --- harness ------------------------------------------------------------

    fn songs_root(root: &TempRoot) -> Store {
        Store::with_root(root.path().join("Songs"))
    }

    fn ok<T>(result: Result<T, StoreError>) -> T {
        match result {
            Ok(value) => value,
            Err(error) => panic!("store error: {error}"),
        }
    }

    fn read_song(store: &Store, id: SongId) -> Song {
        let path = store.song_file(id);
        let bytes = match std::fs::read(&path) {
            Ok(bytes) => bytes,
            Err(error) => panic!("read {}: {error}", path.display()),
        };
        match serde_json::from_slice(&bytes) {
            Ok(song) => song,
            Err(error) => panic!("decode {}: {error}", path.display()),
        }
    }

    /// A headless app with Rune's poll, the save hooks and an `AppHandle`, exactly as `main` wires
    /// them but without a window.
    fn headless(root: &TempRoot, seed: Option<Song>) -> Runtime<AppState> {
        let songs: PathBuf = root.path().join("Songs");
        let spec = AppSpec::<AppState> {
            poll: Some(save::app_poll),
            ..AppSpec::new("Demo Desk", (900.0, 700.0), AppState::default, standalone)
        };
        let app = App::new(spec);
        let handle = app.handle();
        let mut rt = app
            .init(move || {
                let mut doc = SheetDoc {
                    store: Some(Store::with_root(songs.clone())),
                    ..SheetDoc::default()
                };
                if let Some(song) = seed.clone() {
                    doc.open(song);
                }
                AppState {
                    handle: Some(handle.clone()),
                    doc,
                    ..AppState::default()
                }
            })
            .on_close(save::on_close)
            .headless_runtime(
                (900.0, 700.0),
                Env {
                    system_dark: true,
                    scale: 2.0,
                },
            );
        rt.frame(0.0);
        rt
    }

    /// Runs `f` on the UI thread with a `Tx`, the way a handler does.
    fn with_tx(
        rt: &mut Runtime<AppState>,
        f: impl FnOnce(&mut AppState, &mut Tx) + Send + 'static,
    ) {
        let handle = match rt.state.handle.clone() {
            Some(handle) => handle,
            None => panic!("the headless app has a handle"),
        };
        handle.update(f);
        rt.frame(0.0);
    }

    /// Frames until `done`, so a worker's landing is observed without a fixed sleep.
    fn wait_for(
        rt: &mut Runtime<AppState>,
        what: &str,
        mut done: impl FnMut(&AppState) -> bool,
    ) -> bool {
        let deadline = Instant::now() + Duration::from_secs(10);
        loop {
            if done(&rt.state) {
                return true;
            }
            if Instant::now() > deadline {
                panic!("timed out waiting for {what}");
            }
            std::thread::sleep(Duration::from_millis(2));
            rt.frame(1.0 / 60.0);
        }
    }

    fn load_and_wait(rt: &mut Runtime<AppState>, id: SongId) {
        with_tx(rt, move |s, tx| load(s, tx, id));
        wait_for(rt, "the document to load", |s| s.doc.song_id() == Some(id));
    }

    /// Focus the sheet and put the caret at `at`, so the next key lands there.
    fn caret_at(rt: &mut Runtime<AppState>, at: usize) {
        let line = match rt.text_line("lyrics", 0) {
            Some(line) => line,
            None => panic!("the sheet field is laid out"),
        };
        let (x, y) = (line.rect[0] + 4.0, line.rect[1] + line.rect[3] * 0.5);
        rt.pointer_down(x, y);
        rt.pointer_up(x, y);
        rt.frame(0.0);
        rt.state.doc.edit.set_caret(at);
        rt.invalidate();
        rt.frame(0.0);
    }

    fn type_text(rt: &mut Runtime<AppState>, text: &str) {
        rt.key(KeyEvent {
            key: Key::Text(text.to_string()),
            mods: Mods::default(),
        });
        rt.frame(0.0);
    }

    /// Press one non-text key through the real input routing, not by injecting text.
    fn press(rt: &mut Runtime<AppState>, key: Key, mods: Mods) {
        rt.key(KeyEvent { key, mods });
        rt.frame(0.0);
    }

    // --- acceptance ---------------------------------------------------------

    #[test]
    fn the_test_store_fallback_is_inert() {
        // A default state has no injected store. Under `cfg(test)` that must stay `None`; the
        // production `Store::open()` fallback would write these fixtures into the real library.
        let s = AppState::default();
        assert_eq!(
            store(&s),
            None,
            "a test without a TempRoot store must not reach the real container"
        );

        let root = TempRoot::new("sheet-store-injected");
        let injected = Store::with_root(root.path().join("Songs"));
        let mut s = AppState::default();
        s.doc.store = Some(injected.clone());
        assert_eq!(
            store(&s),
            Some(injected),
            "the store a test injects is the one it writes through"
        );
    }

    #[test]
    fn loads_and_persists() {
        let root = TempRoot::new("sheet-load");
        let store = songs_root(&root);
        let song = fixtures::small_song();
        let id = song.id;
        ok(store.create(&song));

        let mut rt = headless(&root, None);
        load_and_wait(&mut rt, id);
        let text = rt.state.doc.edit.text.clone();
        assert!(
            text.starts_with("Did you know when you came out,\ncovered in silver,"),
            "the sheet is one document over every section: {text:?}"
        );
        assert_eq!(
            rt.state.doc.anchors.len(),
            4,
            "one anchor per section (Intro…Bridge)"
        );
        caret_at(&mut rt, text.len());
        type_text(&mut rt, "!");
        assert!(rt.state.doc.edit.text.ends_with('!'));

        with_tx(&mut rt, save::flush);
        assert!(
            wait_for(&mut rt, "the write", |s| s.doc.writes >= 1),
            "the flush ran the write on a worker"
        );

        let saved = read_song(&store, id);
        let last = saved.sections.last().and_then(|s| s.lines.last());
        assert!(
            last.is_some_and(|line| line.lyrics.ends_with('!')),
            "the edit round-trips through the store: {last:?}"
        );
    }

    #[test]
    fn edits_rebase_chords_exactly() {
        let root = TempRoot::new("sheet-rebase");
        let mut rt = headless(&root, Some(fixtures::small_song()));

        // "Did |you know…": four bytes before the second chord's offset (11).
        caret_at(&mut rt, 4);
        type_text(&mut rt, "you ");

        let song = match rt.state.doc.song.as_ref() {
            Some(song) => song,
            None => panic!("the fixture is open"),
        };
        let line = &song.sections[0].lines[0];
        assert_eq!(line.lyrics, "Did you you know when you came out,");
        assert_eq!(
            line.chords,
            vec![Chord::new(0, "E/B"), Chord::new(15, "Amaj7")],
            "the chord before the edit stays, the one after shifts by the byte delta"
        );
        // Every other line is untouched (the handler rebases only the changed line).
        assert_eq!(
            song.sections[2].lines[1].chords,
            vec![Chord::new(9, "Bm"), Chord::new(10, "E")]
        );
    }

    #[test]
    fn return_inserts_a_newline() {
        let root = TempRoot::new("sheet-return");
        let store = songs_root(&root);
        let song = fixtures::small_song();
        let id = song.id;
        ok(store.create(&song));

        let mut rt = headless(&root, None);
        load_and_wait(&mut rt, id);
        let anchors = rt.state.doc.anchors.len();
        let before = rt.state.doc.writes;

        caret_at(&mut rt, 4);
        press(&mut rt, Key::Enter, Mods::default());

        let sheet = &rt.state.doc;
        assert!(
            sheet.edit.text[4..].starts_with('\n'),
            "Return breaks the paragraph: {:?}",
            sheet.edit.text
        );
        assert_eq!(sheet.edit.focus, 5, "the caret follows the break");
        assert_eq!(
            sheet.anchors.len(),
            anchors,
            "a paragraph break never adds or drops a section"
        );
        assert!(
            matches!(rt.state.save, SaveMachine::Dirty { .. }),
            "the break marks the document dirty"
        );

        rt.frame(1.2);
        assert!(
            wait_for(&mut rt, "the autosave after Return", |s| {
                s.doc.writes == before + 1
            }),
            "the break is written once"
        );
        rt.frame(3.0);
        assert_eq!(
            rt.state.doc.writes,
            before + 1,
            "still one write per quiet period"
        );
        let saved = read_song(&store, id);
        assert_eq!(
            saved.sections[0].lines[0].lyrics, "Did ",
            "the store keeps the split"
        );
        assert_eq!(
            saved.sections[0].lines[1].lyrics,
            "you know when you came out,"
        );
    }

    #[test]
    fn shift_return_inserts_a_newline_and_does_not_submit() {
        let root = TempRoot::new("sheet-shift-return");
        let mut rt = headless(&root, Some(fixtures::small_song()));
        let before = rt.state.doc.edit.text.clone();

        caret_at(&mut rt, 4);
        press(
            &mut rt,
            Key::Enter,
            Mods {
                shift: true,
                ..Mods::default()
            },
        );

        let text = rt.state.doc.edit.text.clone();
        assert!(
            text[4..].starts_with('\n'),
            "Shift+Return breaks the paragraph: {text:?}"
        );
        assert_eq!(rt.state.doc.edit.focus, 5);
        assert_ne!(text, before, "nothing was submitted instead of inserted");
        let section = &rt.state.doc.song.as_ref().expect("open").sections[0];
        assert_eq!(section.lines[0].lyrics, "Did ");
        assert_eq!(section.lines[1].lyrics, "you know when you came out,");

        // Option+Return is the other document-style break (the acceptance scope names it).
        press(
            &mut rt,
            Key::Enter,
            Mods {
                alt: true,
                ..Mods::default()
            },
        );
        let section = &rt.state.doc.song.as_ref().expect("open").sections[0];
        assert_eq!(section.lines[1].lyrics, "", "Option+Return broke the line");
        assert_eq!(section.lines[2].lyrics, "you know when you came out,");
    }

    #[test]
    fn cmd_return_does_not_insert() {
        let root = TempRoot::new("sheet-cmd-return");
        let mut rt = headless(&root, Some(fixtures::small_song()));
        let before = rt.state.doc.edit.text.clone();

        caret_at(&mut rt, 4);
        press(
            &mut rt,
            Key::Enter,
            Mods {
                cmd: true,
                ..Mods::default()
            },
        );

        assert_eq!(
            rt.state.doc.edit.text, before,
            "⌘Return is the submit chord, not a paragraph break"
        );
        assert_eq!(rt.state.doc.edit.focus, 4, "the caret never moved");
        let section = &rt.state.doc.song.as_ref().expect("open").sections[0];
        assert_eq!(section.lines.len(), 2, "the document is untouched");
    }

    #[test]
    fn return_mid_line_keeps_the_chords_after_the_caret() {
        let root = TempRoot::new("sheet-return-chords");
        let mut song = fixtures::empty_song();
        song.sections[0].lines = vec![Line {
            lyrics: "abcdefgh".to_string(),
            chords: vec![Chord::new(0, "C"), Chord::new(2, "G"), Chord::new(6, "Am")],
        }];
        let mut rt = headless(&root, Some(song));

        // "abcd | efgh": the two chords before the caret stay, the one after rides the tail.
        caret_at(&mut rt, 4);
        press(&mut rt, Key::Enter, Mods::default());

        let section = &rt.state.doc.song.as_ref().expect("open").sections[0];
        assert_eq!(section.lines[0].lyrics, "abcd");
        assert_eq!(
            section.lines[0].chords,
            vec![Chord::new(0, "C"), Chord::new(2, "G")],
            "chords left of the caret stay on the first line"
        );
        assert_eq!(section.lines[1].lyrics, "efgh");
        assert_eq!(
            section.lines[1].chords,
            vec![Chord::new(2, "Am")],
            "the chord right of the caret moves down, rebased by the caret byte"
        );
        assert_eq!(rt.state.doc.anchors.len(), 1);
    }

    #[test]
    fn a_chord_exactly_on_the_caret_rides_the_tail() {
        let line = Line {
            lyrics: "abcd".to_string(),
            chords: vec![Chord::new(0, "C"), Chord::new(4, "Am")],
        };
        let (head, tail) = split_line(&line, "abcd", "");
        assert_eq!(head.lyrics, "abcd");
        assert_eq!(head.chords, vec![Chord::new(0, "C")]);
        assert_eq!(tail.lyrics, "");
        assert_eq!(
            tail.chords,
            vec![Chord::new(0, "Am")],
            "a chord exactly at the caret belongs to the character that moved"
        );
    }

    #[test]
    fn return_before_a_section_anchor_leaves_no_zero_width_space_in_the_model() {
        let root = TempRoot::new("sheet-return-anchor");
        let mut song = fixtures::empty_song();
        song.sections[0].lines = vec![Line::new("first")];
        let mut second = Section::new(uuid::Uuid::from_u128(0xd1), SectionKind::Verse, "Verse 2");
        second.lines = vec![Line::new("")];
        song.sections.push(second);
        let mut rt = headless(&root, Some(song));
        assert!(
            rt.state.doc.edit.text.ends_with(&format!("\n{ANCHOR}")),
            "the empty section materialises its anchor: {:?}",
            rt.state.doc.edit.text
        );

        // Start of the anchor line: a new blank paragraph lands above the section.
        caret_at(&mut rt, 6);
        press(&mut rt, Key::Enter, Mods::default());

        let sheet = &rt.state.doc;
        assert!(
            !sheet.edit.text.contains(ANCHOR),
            "no zero-width space survives in the editor: {:?}",
            sheet.edit.text
        );
        assert!(
            !sheet.text.contains(ANCHOR),
            "nor in the synced text: {:?}",
            sheet.text
        );
        let section = &sheet.song.as_ref().expect("open").sections[1];
        assert_eq!(section.lines.len(), 2, "the section gained the blank line");
        assert!(
            section.lines.iter().all(|line| line.lyrics.is_empty()),
            "the anchor never reached the model: {:?}",
            section.lines
        );
        assert_eq!(
            sheet.edit.text, "first\n\n",
            "the stray anchor is gone; the blank paragraph above the section is kept"
        );
    }

    #[test]
    fn paragraph_gaps_and_take_flags_follow_the_new_line() {
        let root = TempRoot::new("sheet-return-gaps");
        let mut rt = headless(&root, Some(fixtures::small_song()));
        let (_, flag_y) = rt
            .find("take-flag-2")
            .expect("the chorus take flag is drawn");
        let chorus = paragraph_starts(&rt.state.doc.edit.text)[4];
        let chorus_y = rt
            .text_line("lyrics", chorus)
            .expect("the chorus line is laid out")
            .rect[1];

        caret_at(&mut rt, 4);
        press(&mut rt, Key::Enter, Mods::default());

        let section_start = rt.state.doc.anchors[1].start;
        assert_eq!(
            rt.state.doc.anchors[1].line, 3,
            "the section below the break moved down one paragraph"
        );
        let gaps = paragraph_gaps(&rt.state);
        assert!(
            gaps.iter()
                .any(|&(at, gap)| at == 4 && gap == metrics::PARA_GAP),
            "the new break is an ordinary 16 pt gap: {gaps:?}"
        );
        assert!(
            gaps.iter()
                .any(|&(at, gap)| at == section_start - 1 && gap == metrics::PARA_GAP_SECTION),
            "the section gap follows its anchor: {gaps:?}"
        );

        // The take flag is placed from the section's keyed anchor, so it moves with the line.
        let (_, moved_flag) = rt
            .find("take-flag-2")
            .expect("the chorus take flag is still drawn");
        let moved_chorus = paragraph_starts(&rt.state.doc.edit.text)[5];
        let moved_y = rt
            .text_line("lyrics", moved_chorus)
            .expect("the chorus line is still laid out")
            .rect[1];
        assert!(
            moved_y > chorus_y,
            "the chorus line moved down the sheet ({chorus_y} -> {moved_y})"
        );
        assert!(
            (moved_flag - flag_y - (moved_y - chorus_y)).abs() < 0.5,
            "the take flag follows its section line ({flag_y} -> {moved_flag})"
        );
    }

    #[test]
    fn autosave_fires_once_after_one_second_of_quiet() {
        let root = TempRoot::new("sheet-autosave");
        let store = songs_root(&root);
        let song = fixtures::small_song();
        let id = song.id;
        ok(store.create(&song));

        let mut rt = headless(&root, None);
        load_and_wait(&mut rt, id);
        let before = rt.state.doc.writes;

        let end = rt.state.doc.edit.text.len();
        caret_at(&mut rt, end);
        type_text(&mut rt, "z");
        assert!(
            matches!(rt.state.save, SaveMachine::Dirty { .. }),
            "an edit marks the document dirty"
        );

        // 0.9 s of quiet: the debounce has not fired (virtual clock).
        rt.frame(0.9);
        assert_eq!(rt.state.doc.writes, before, "nothing is written before 1 s");
        assert!(matches!(rt.state.save, SaveMachine::Dirty { .. }));

        // Crossing the deadline writes exactly once.
        rt.frame(0.2);
        assert!(
            wait_for(&mut rt, "the first write", |s| s.doc.writes == before + 1),
            "the debounce writes once"
        );
        assert_eq!(rt.state.save, SaveMachine::Idle);
        let saved = read_song(&store, id);
        assert!(
            saved
                .sections
                .last()
                .and_then(|s| s.lines.last())
                .is_some_and(|line| line.lyrics.ends_with('z')),
            "the newest text reached the store"
        );

        // Still quiet: no second write, no repeated polls.
        rt.frame(3.0);
        assert_eq!(
            rt.state.doc.writes,
            before + 1,
            "one write per quiet period, not one per frame"
        );
    }

    #[test]
    fn flush_on_blur_and_quit() {
        let root = TempRoot::new("sheet-flush");
        let store = songs_root(&root);
        let song = fixtures::small_song();
        let id = song.id;
        ok(store.create(&song));

        let mut rt = headless(&root, None);
        load_and_wait(&mut rt, id);
        let before = rt.state.doc.writes;

        // Blur: press the empty part of the pane below the text.
        let end = rt.state.doc.edit.text.len();
        caret_at(&mut rt, end);
        type_text(&mut rt, "b");
        let (x, y) = match rt.find("sheet") {
            Some(point) => point,
            None => panic!("the sheet is mounted"),
        };
        rt.pointer_down(x, y + 200.0);
        rt.pointer_up(x, y + 200.0);
        rt.frame(0.0);
        assert!(
            wait_for(&mut rt, "the blur flush", |s| s.doc.writes == before + 1),
            "blur writes the draft"
        );

        // Close/quit: the blocking hook writes before the window goes away.
        let end = rt.state.doc.edit.text.len();
        caret_at(&mut rt, end);
        type_text(&mut rt, "q");
        let _ = rt.request_close();
        let saved = read_song(&store, id);
        assert!(
            saved
                .sections
                .last()
                .and_then(|s| s.lines.last())
                .is_some_and(|line| line.lyrics.ends_with("bq")),
            "the close hook flushed the newest edit: {:?}",
            saved.sections.last().and_then(|s| s.lines.last())
        );
    }

    #[test]
    fn switching_song_flushes_the_previous_one() {
        let root = TempRoot::new("sheet-switch");
        let store = songs_root(&root);
        let first = fixtures::small_song();
        let second = fixtures::empty_song();
        ok(store.create(&first));
        ok(store.create(&second));

        let mut rt = headless(&root, None);
        load_and_wait(&mut rt, first.id);
        let end = rt.state.doc.edit.text.len();
        caret_at(&mut rt, end);
        type_text(&mut rt, "w");

        load_and_wait(&mut rt, second.id);
        assert!(
            wait_for(&mut rt, "the previous song's write", |_| {
                read_song(&store, first.id)
                    .sections
                    .last()
                    .and_then(|s| s.lines.last())
                    .is_some_and(|line| line.lyrics.ends_with('w'))
            }),
            "switching songs flushes the one being left"
        );
    }

    #[test]
    fn blank_lines_survive_round_trip() {
        use crate::domain::{Line, Section};

        let root = TempRoot::new("sheet-blanks");
        let store = songs_root(&root);
        let mut song = fixtures::empty_song();
        let id = song.id;
        song.sections[0].lines = vec![
            Line::new("first"),
            Line::new(""),
            Line::new(""),
            Line::new("last"),
        ];
        song.sections.push(Section::new(
            uuid::Uuid::from_u128(0xb1),
            crate::domain::SectionKind::Chorus,
            "Chorus",
        ));
        song.sections[1].lines = vec![Line::new("")];
        ok(store.create(&song));

        let mut rt = headless(&root, None);
        load_and_wait(&mut rt, id);
        let text = rt.state.doc.edit.text.clone();
        assert_eq!(
            text, "first\n\n\nlast\n\u{200B}",
            "blank lines are paragraphs; an empty section's first line carries the anchor"
        );

        let handle = match rt.state.handle.clone() {
            Some(handle) => handle,
            None => panic!("the headless app has a handle"),
        };
        handle.update(|s, _tx| save::flush_blocking(s));
        rt.frame(0.0);
        assert_eq!(rt.state.doc.writes, 1, "the round-trip write completed");

        let saved = read_song(&store, id);
        assert_eq!(
            saved.sections[0].lines,
            vec![
                Line::new("first"),
                Line::new(""),
                Line::new(""),
                Line::new("last")
            ],
            "empty lines are preserved (D2), not dropped like the Swift codec"
        );
        assert_eq!(saved.sections[1].lines, vec![Line::new("")]);

        // Reopening the same document reproduces the same text.
        let mut again = headless(&root, None);
        load_and_wait(&mut again, id);
        assert_eq!(again.state.doc.edit.text, text);
    }

    #[test]
    fn empty_section_lands_the_caret_after_its_anchor() {
        let mut doc = SheetDoc::default();
        doc.open(fixtures::empty_song());
        assert_eq!(
            doc.edit.text, "\u{200B}",
            "the section materialises an anchor line"
        );
        assert_eq!(
            doc.edit.focus, 3,
            "the caret sits after the invisible anchor"
        );
        assert_eq!(doc.anchors.len(), 1);
        assert_eq!(doc.anchors[0].start, 0);
    }

    #[test]
    fn adding_a_section_materialises_its_anchor_line() {
        let mut s = AppState::default();
        s.doc.open(fixtures::small_song());
        let before = s.doc.edit.text.clone();
        let revision = s.doc.revision;

        match s.doc.song.as_mut() {
            Some(song) => song.sections.push(Section::new(
                uuid::Uuid::from_u128(0xc1),
                crate::domain::SectionKind::Custom,
                "Custom",
            )),
            None => panic!("the fixture is open"),
        }
        assert!(refresh(&mut s), "a structural change rebuilds the text");
        assert!(
            s.doc.edit.text.ends_with("\n\u{200B}"),
            "the new section gets one anchor line: {:?}",
            s.doc.edit.text
        );
        assert!(
            s.doc.edit.text.starts_with(&before),
            "existing text is kept"
        );
        assert_eq!(s.doc.anchors.len(), 5);
        assert!(s.doc.revision > revision);
        assert!(!refresh(&mut s), "refresh is idempotent");
    }

    #[test]
    fn an_empty_section_draws_its_rule() {
        // A section added from Song Details starts with no lines; `sync_structure` gives it one
        // empty paragraph. That paragraph holds only the zero-width anchor, which shapes to no
        // glyph, so the keyed section highlight has no rect — the rule and flag fall back to the
        // paragraph's lane strip instead of vanishing.
        let root = TempRoot::new("sheet-empty-section-rule");
        let mut song = fixtures::small_song();
        song.sections.push(Section::new(
            uuid::Uuid::from_u128(0xc2),
            crate::domain::SectionKind::Custom,
            "Custom",
        ));
        let mut rt = headless(&root, Some(song));
        rt.frame(0.0);

        let rule = rt
            .find("section-rule-4")
            .expect("an empty section still draws its rule");
        let previous = rt
            .find("section-rule-3")
            .expect("the section above draws its rule");
        assert!(rule.1 > previous.1, "the new rule sits below the last one");

        let anchor = rt.state.doc.anchors.last().expect("the new anchor").clone();
        let line = rt
            .text_line("lyrics", anchor.start)
            .expect("the anchor line is laid out");
        assert!(
            (rule.1 - (line.rect[1] - metrics::RULE_OFFSET + 0.5)).abs() < 1.0,
            "the rule sits {} above the section's first line: {} vs {}",
            metrics::RULE_OFFSET,
            rule.1,
            line.rect[1]
        );
    }

    #[test]
    fn section_rename_keeps_the_editor_and_its_undo() {
        let mut s = AppState::default();
        s.doc.open(fixtures::small_song());
        let text = s.doc.edit.text.clone();
        let revision = s.doc.revision;
        let id = s.doc.anchors[0].id;

        let renamed = s
            .doc
            .song
            .as_mut()
            .is_some_and(|song| song.rename_section(id, "Verse 1 (slow)"));
        assert!(renamed);
        assert!(
            !refresh(&mut s),
            "a title rename is not a structural change"
        );
        assert_eq!(s.doc.edit.text, text, "the editor is not rebuilt");
        assert_eq!(s.doc.revision, revision);
    }

    #[test]
    fn deleting_a_section_drops_its_paragraphs() {
        let mut s = AppState::default();
        s.doc.open(fixtures::small_song());
        let removed = s.doc.anchors[2].id;
        let paragraphs = s.doc.edit.text.split('\n').count();
        let dropped = s
            .doc
            .song
            .as_ref()
            .and_then(|song| song.section(removed))
            .map_or(0, |section| section.lines.len());

        assert!(
            s.doc
                .song
                .as_mut()
                .is_some_and(|song| song.delete_section(removed))
        );
        assert!(refresh(&mut s));
        assert_eq!(s.doc.anchors.len(), 3);
        assert_eq!(
            s.doc.edit.text.split('\n').count(),
            paragraphs - dropped,
            "the deleted section's lines leave the sheet"
        );
        assert!(!s.doc.anchors.iter().any(|anchor| anchor.id == removed));
    }

    #[test]
    fn caret_height_is_line_height() {
        let root = TempRoot::new("sheet-caret");
        let rt = headless(&root, Some(fixtures::small_song()));
        let line = match rt.text_line("lyrics", 0) {
            Some(line) => line,
            None => panic!("the sheet field is laid out"),
        };
        let height = line.rect[3];
        assert!(
            height <= 24.0,
            "the caret cannot exceed 24 pt at a 22 pt line height, got {height}"
        );
        assert!(
            (height - metrics::LINE_H).abs() < 0.5,
            "the line box is the theme's {0} pt, got {height}",
            metrics::LINE_H
        );
    }
}
