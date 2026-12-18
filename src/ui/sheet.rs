//! The continuous lyric sheet.
//!
//! One [`TextEdit`] holds the whole song: every section is a run of paragraphs, separated by
//! paragraph gaps (16 pt, 28 pt before a section). Chords live beside the text as byte offsets on
//! [`Line::chords`]. Each edit rebases the offsets in the affected lines. Section rules and chord
//! chips use [`SectionAnchor`]s for placement.
//!
//! The document lifecycle: [`load`] (worker `Store::load`, landed with `update_if`), [`on_edit`]
//! (rebase the edited lines, mark dirty), [`flush`] (write now), and [`view`].
//!
//! **Anchors.** A section with no lines, or an empty first line, materialises a `U+200B` before
//! its text so the paragraph can carry a section anchor. The
//! character is display-only: [`lyric`] strips it when the text goes back into the [`Song`].
//!
//! **Blank lines** are preserved: an empty paragraph is an empty [`Line`], not a
//! gap that collapses on save.
//!
//! **Scale.** Edits diff the paragraph list against the flat `Song::lines`, then touch only the
//! changed lines. A Backspace/Delete that would join across a section boundary is refused
//! ([`guard_section_boundary`]), so a join never has to guess which section owns the merged line.
//! A single-paragraph selection is shrunk to exclude its trailing newline
//! ([`normalize_line_selection`]), a whole-line replacement keeps the line's chords clamped to
//! the new text, and a deliberate two-line join carries the lower line's chords onto the merged
//! line.
//!
//! **Clipboard.** Copy/Cut and Paste ride Rune's `on_input_copy` / `on_input_paste` hooks. The OS
//! clipboard always receives clean plain text (display anchors stripped, never chords), so other
//! apps see ordinary lyrics. Within this app a shadow [`LyricClipboard`] in the document keeps the
//! per-line chord offsets relative to the copied segments, and a paste whose text exactly matches
//! that shadow reattaches the chords after the plain-text paste lands. Cross-app copies therefore
//! cannot carry chords — the system clipboard is plain text by design — and section marks are
//! never carried: a paste only reattaches chords onto the lines its text lands on, leaving the
//! surrounding marks and line ownership untouched.

use std::ops::ControlFlow;

use rune::{
    ClipboardContent, Cx, El, Key, KeyEvent, LiveRegion, ScrollSpec, TextEdit, Tx, col, el, task,
    text_input,
};
use rune_kit::Kit;

use crate::app::{AppError, AppState, ErrorKind, Selection};
use crate::copy;
use crate::domain::{
    Chord, ChordDisplay, Line, LineId, LyricEditPolicy, LyricSpan, SectionId, SectionKind,
    SectionMark, Song, SongId, mark_repeated,
};
use crate::store::{Store, StoreError};
use crate::theme::{self, metrics};
use crate::ui::{chrome, save};

mod history;
use history::{ChordHistory, HistoryChange};

#[derive(Default)]
pub(crate) struct FieldEdit {
    selection: Option<(usize, usize)>,
    fresh: bool,
    cut: Vec<(usize, usize)>,
}

/// The invisible anchor character: materialised at the start of an empty section's first line.
pub const ANCHOR: char = '\u{200B}';

/// Where a section starts, for section rule and chip geometry.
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

/// The in-app shadow of the last lyric copy/cut: the clean plain text the OS clipboard received,
/// plus where each copied segment's chords sat within that segment.
///
/// Offsets are UTF-8 bytes relative to their own pasted line segment, so a paste reattaches them
/// at the segment's landing column (first segment) or verbatim (later segments). There is one
/// entry per `\n`-delimited segment of [`Self::text`]; entries may be empty for chordless lines.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct LyricClipboard {
    /// Clean plain text, exactly what the OS clipboard receives.
    pub text: String,
    /// One entry per pasted line; offsets are relative to that line segment.
    pub lines: Vec<Vec<Chord>>,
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
    /// Input hints captured against the synced text, consumed by the next edit.
    pub(crate) field_edit: FieldEdit,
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
    /// The last lyric copy/cut's shadow (clean text + per-segment chord offsets). Lives on the
    /// document, not `AppState`, beside the editor whose selection produced it. A paste only
    /// honours it when the clipboard text still matches exactly.
    pub clipboard: Option<LyricClipboard>,
    pub(crate) chord_history: ChordHistory,
}

pub(crate) type DocumentWork = Box<dyn FnOnce() + Send>;

impl SheetDoc {
    /// Install `song` as the open document: normalise its paragraphs, build the text and the
    /// section anchors, and put the caret after the first section's anchor character.
    pub fn open(&mut self, mut song: Song) {
        song.ensure_one_section();
        let (text, anchors) = build_text(&song);
        let caret = anchors
            .first()
            .map(|anchor| anchor.start + anchor_width(&text, anchor.start))
            .unwrap_or(0);
        let mut edit = TextEdit::new(text.clone());
        edit.set_caret(caret.min(text.len()));
        self.chord_history
            .reset(text.clone(), &song.lines, edit.history_len());
        self.song = Some(song);
        self.edit = edit;
        self.text = text;
        self.field_edit = FieldEdit::default();
        self.anchors = anchors;
        self.revision = self.revision.wrapping_add(1);
        self.text_generation = self.text_generation.wrapping_add(1);
    }

    /// The id of the open song, if any.
    pub fn song_id(&self) -> Option<SongId> {
        self.song.as_ref().map(|song| song.id)
    }

    pub(super) fn update_chord_history(&mut self, index: usize) {
        if let Some(line) = self
            .song
            .as_mut()
            .and_then(|song| song.lines.get_mut(index))
        {
            mark_repeated(&mut line.chords);
            self.chord_history
                .update_line(&self.text, index, &line.chords);
        }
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
/// Called by the library when a song row is chosen.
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
    // The cleared song's audition goes with it; see `land_load`.
    crate::ui::console::forget_playback(s);
    s.doc.song = None;
    s.doc.edit = TextEdit::default();
    s.doc.chord_history = ChordHistory::default();
    s.doc.text.clear();
    s.doc.field_edit = FieldEdit::default();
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
    // Navigation can supersede a load while the separate import window is saving.
    // Still publish a successful creation without replacing the newer selection.
    let handled = crate::ui::import::finish_create(s, tx, id, &outcome);
    if s.doc.load_attempt != attempt || s.doc.pending_song != Some(id) {
        return handled;
    }
    s.doc.pending_song = None;
    if handled {
        return true;
    }
    match outcome {
        Ok(song) if song.id == id => {
            // The outgoing editor stayed live while the read was queued. Save anything added
            // since the switch began before replacing it, and keep the live document on a reload
            // if that read might predate one of its edits.
            save::flush(s, tx);
            if s.doc.song_id() == Some(id) && s.doc.next_attempt != edit_attempt {
                return true;
            }
            // A loaded (or migrated) song may carry chords on neighbouring glyphs whose
            // pills touch — interactive placement forbids that state, so shift them to the
            // nearest free spot once, before the document (and its chord history) seeds.
            let (lyric_style, chord_style) = crate::ui::chords::line_styles(s);
            let mut song = song;
            let display = ChordDisplay::for_song(&song);
            for line in &mut song.lines {
                line.normalize_chords();
                if s.lyric_edit_policy.space_chords {
                    crate::ui::chords::resolve_chords_in_line(
                        &line.lyrics,
                        &mut line.chords,
                        lyric_style,
                        chord_style,
                        display,
                    );
                }
            }
            let previous = s.doc.song_id();
            s.doc.open(song);
            if previous != Some(id) {
                // A different song now owns the screen: its takes pane must not inherit the
                // outgoing song's loaded player, progress or selection.
                crate::ui::console::forget_playback(s);
            }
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
    if refresh(s) {
        commit_edit(s, tx);
    }
}

fn commit_edit(s: &mut AppState, tx: &mut Tx) {
    s.doc.revision = s.doc.revision.wrapping_add(1);
    save::mark_dirty(s, tx);
}

/// Brings text and document back in step, in both directions.
///
/// 1. If the editor's text moved ahead of the song, rebase the lines that changed into the song.
/// 2. If the song's structure moved ahead of the text (a section added, deleted or renamed by
///    the editor), rebuild the text and anchors from the song. A *title* rename leaves the structure
///    alone, so the editor and its undo history are untouched.
///
/// Returns whether the view changed. [`save::flush`] calls it before every write, so a change
/// that never reached `on_input_change` still lands.
pub fn refresh(s: &mut AppState) -> bool {
    let text_changed = sync_text(s, None);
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
fn sync_text(s: &mut AppState, paste: Option<ChordPaste<'_>>) -> bool {
    // Measured before the document borrow below: collision resolution runs on the lines
    // this edit rebuilt, at the styles they paint in.
    let (lyric_style, chord_style) = crate::ui::chords::line_styles(s);
    let policy = s.lyric_edit_policy;
    let SheetDoc {
        song,
        edit,
        anchors,
        text,
        field_edit,
        clipboard,
        text_generation,
        chord_history,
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
    // The post-edit caret (paragraph + lyric-relative byte in `next`) anchors the diff
    // where the text alone is ambiguous (repeated characters/lines): a deletion leaves
    // the caret at its start, typed text at its end.
    let starts = paragraph_starts(&next);
    let caret_para = paragraph_at(&starts, edit.focus);
    let caret_rel = edit
        .focus
        .saturating_sub(starts[caret_para] + anchor_width(&next, starts[caret_para]));
    let FieldEdit {
        selection,
        fresh,
        cut,
    } = std::mem::take(field_edit);
    if !cut.is_empty()
        && let Some((lo, hi)) = selection
        && next.len() == text.len() - (hi - lo)
        && next.starts_with(&text[..lo])
        && next.ends_with(&text[hi..])
        && let Some(clipboard) = clipboard
    {
        remove_cut_chords(song, clipboard, &cut);
    }
    let selected = selection.and_then(|(lo, hi)| {
        let start = text.get(..lo)?.rfind('\n').map_or(0, |at| at + 1);
        let lyrics_start = start + anchor_width(text, start);
        let selection = text.get(lo..hi)?;
        let old_start = starts.get(caret_para).copied()?;
        (lo < hi && !selection.contains('\n') && start == old_start)
            .then_some(lo.saturating_sub(lyrics_start)..hi.saturating_sub(lyrics_start))
    });
    let changed = apply_text(
        song,
        text,
        &next,
        TextChange {
            caret: Some((caret_para, caret_rel)),
            selected,
            policy,
        },
    );
    // A Return before a materialised anchor leaves it at the start of the *next* paragraph,
    // where it is no longer display-only: the editor would keep it while `lyric` strips it, so
    // the next keystroke would embed U+200B. Strip every stray one before the editor and the
    // model diverge. `amend_text` keeps undo and remaps the caret.
    let next = sanitize_anchors(&next, &anchors_for(song, &next));
    if next != edit.text {
        edit.amend_text(next.clone());
    }
    *anchors = anchors_for(song, &next);
    let history = chord_history.restore(&next, &mut song.lines, edit.history_len(), fresh);
    if !matches!(history, HistoryChange::Restored) {
        let display = ChordDisplay::for_song(song);
        let pasted = paste.map_or_else(Vec::new, |paste| paste.attach(song, None));
        if policy.space_chords {
            let also_pasted = pasted
                .into_iter()
                .map(|(index, _)| index)
                .filter(|index| !changed.contains(index));
            for index in changed.clone().chain(also_pasted) {
                let line = &mut song.lines[index];
                crate::ui::chords::resolve_chords_in_line(
                    &line.lyrics,
                    &mut line.chords,
                    lyric_style,
                    chord_style,
                    display,
                );
            }
        }
        if matches!(history, HistoryChange::Edit) {
            chord_history.record(next.clone(), &song.lines);
        }
    }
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
        chord_history,
        field_edit,
        ..
    } = &mut s.doc;
    let Some(song) = song.as_mut() else {
        return false;
    };
    song.ensure_one_section();

    if structure_matches(song, anchors) {
        // Only a kind change can reach here: recolour the rule without rebuilding the editor.
        let mut changed = false;
        for (section, anchor) in song.sections().iter().zip(anchors.iter_mut()) {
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
    *field_edit = FieldEdit::default();
    // The rebuilt editor starts a fresh field history, so the chord history reseeds
    // to this text as well — states before the rebuild are no longer reachable.
    chord_history.reset(next.clone(), &song.lines, edit.history_len());
    *text = next;
    *anchors = next_anchors;
    *revision = (*revision).wrapping_add(1);
    *text_generation = text_generation.wrapping_add(1);
    true
}

/// Whether the anchors still describe the song's section marks, in order. A title or kind
/// rename leaves the marks where they are, so it never counts as a structural change.
fn structure_matches(song: &Song, anchors: &[SectionAnchor]) -> bool {
    let sections = song.sections();
    sections.len() == anchors.len()
        && sections.iter().zip(anchors).all(|(section, anchor)| {
            section.id == anchor.id
                && section.start == anchor.line
                && (section.end - section.start) == anchor.lines
        })
}

// --- text ⇄ document --------------------------------------------------------

/// The sheet text for `song`, plus where each section starts.
fn build_text(song: &Song) -> (String, Vec<SectionAnchor>) {
    let mut text = String::new();
    let mut anchors = Vec::new();
    for (index, line) in song.lines.iter().enumerate() {
        if let Some(mark) = &line.section {
            let end = song
                .lines
                .iter()
                .enumerate()
                .skip(index + 1)
                .find(|(_, candidate)| candidate.section.is_some())
                .map(|(at, _)| at)
                .unwrap_or(song.lines.len());
            anchors.push(SectionAnchor {
                id: mark.id,
                line: index,
                lines: end - index,
                start: text.len(),
                kind: mark.kind,
            });
        }
        if line.section.is_some() && line.lyrics.is_empty() {
            text.push(ANCHOR);
        }
        text.push_str(&line.lyrics);
        text.push('\n');
    }
    // The last paragraph has no separator after it.
    text.pop();
    (text, anchors)
}

/// Byte offset of every paragraph start in `text`.
pub(super) fn paragraph_starts(text: &str) -> Vec<usize> {
    let mut starts = Vec::new();
    let mut at = 0usize;
    for line in text.split('\n') {
        starts.push(at);
        at += line.len() + 1;
    }
    starts
}

/// The paragraph index containing editor byte `at` (a caret on a `\n` belongs to the paragraph
/// above it; a caret just past the `\n` belongs to the next paragraph).
fn paragraph_at(starts: &[usize], at: usize) -> usize {
    starts.iter().rposition(|&start| start <= at).unwrap_or(0)
}

/// Section anchors derived from the song's marks and the current text.
fn anchors_for(song: &Song, text: &str) -> Vec<SectionAnchor> {
    let starts = paragraph_starts(text);
    song.sections()
        .iter()
        .map(|section| SectionAnchor {
            id: section.id,
            line: section.start,
            lines: section.end - section.start,
            start: starts.get(section.start).copied().unwrap_or(text.len()),
            kind: section.kind,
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

/// The line-level `(prefix, suffix)` split, anchored at the post-edit caret paragraph
/// among the maximal alignments when the line-count change is a pure insertion or
/// deletion of whole lines (identical neighbour lines make the span position otherwise
/// arbitrary: deleting the first of two identical lines must keep the *second* line's
/// object and chords). Replacements keep the standard maximal-prefix split.
fn anchored_line_split(
    old: &[&str],
    next: &[&str],
    prefix_std: usize,
    suffix_std: usize,
    caret: Option<(usize, usize)>,
) -> (usize, usize) {
    let Some((caret_para, _)) = caret else {
        return (prefix_std, suffix_std);
    };
    let delta = next.len() as i64 - old.len() as i64;
    if delta == 0 {
        return (prefix_std, suffix_std);
    }
    let pure_deletion = delta < 0 && next.len() - suffix_std == prefix_std;
    let pure_insertion = delta > 0 && old.len() - suffix_std == prefix_std;
    if !pure_deletion && !pure_insertion {
        return (prefix_std, suffix_std);
    }
    let shorter = old.len().min(next.len());
    let earliest = shorter - common_suffix(old, next, 0);
    let target = if pure_deletion {
        caret_para
    } else {
        caret_para.saturating_sub(delta as usize)
    };
    let prefix = target.clamp(earliest, prefix_std);
    (prefix, shorter - prefix)
}

#[derive(Default)]
struct TextChange {
    caret: Option<(usize, usize)>,
    selected: Option<std::ops::Range<usize>>,
    policy: LyricEditPolicy,
}

impl TextChange {
    fn rewrite_line(&self, line: &mut Line, previous: &str, next: &str, paragraph: usize) {
        let previous = lyric(previous);
        let next = lyric(next);
        let caret = self
            .caret
            .filter(|(at, _)| *at == paragraph)
            .map(|(_, byte)| byte);
        let span = caret
            .and(self.selected.clone())
            .and_then(|range| LyricSpan::selected(&previous, &next, range))
            .unwrap_or_else(|| LyricSpan::between(&previous, &next, caret));
        if self.policy.keep_replaced
            && self.policy.keep_whole_line_offsets
            && span.replaces_whole_line(previous.len())
        {
            line.lyrics = next;
            line.normalize_chords();
        } else {
            line.chords = span.place_chords(&next, &line.chords, self.policy);
            line.lyrics = next;
        }
    }
}

/// Rebase `song.lines` from `old` text onto `next` text: one flat reconciliation over the
/// paragraph diff. Untouched prefix/suffix lines keep their `Line` objects (ids, marks,
/// chords); the changed middle clones old lines positionally and rebases their chords, lines
/// created by a split take a fresh id and no mark, and a join keeps the first line's mark.
/// The old first line's mark is preserved on the new first line when the edit replaces line 0,
/// so a select-all paste cannot silently drop the document's first section.
///
/// `caret` is the post-edit caret as `(paragraph in next, lyric-relative byte)`: among the
/// maximal alignments the text alone admits (repeated characters/lines make several
/// indistinguishable), pure line deletions/insertions and pure character deletions/
/// insertions on the caret's line anchor at the caret instead of the last possible span.
/// Returns the index range of `song.lines` the edit rebuilt, for collision resolution.
fn apply_text(
    song: &mut Song,
    old: &str,
    next: &str,
    change: TextChange,
) -> std::ops::Range<usize> {
    let old_lines: Vec<&str> = old.split('\n').collect();
    let next_lines: Vec<&str> = next.split('\n').collect();
    let old_first_mark = song.lines.first().and_then(|line| line.section.clone());

    if song.lines.len() == old_lines.len() {
        let prefix_std = common_prefix(&old_lines, &next_lines);
        let suffix_std = common_suffix(&old_lines, &next_lines, prefix_std);
        let (prefix, suffix) = anchored_line_split(
            &old_lines,
            &next_lines,
            prefix_std,
            suffix_std,
            change.caret,
        );
        let old_end = old_lines.len() - suffix;
        let next_end = next_lines.len() - suffix;

        // Build only the changed middle, then splice it in: untouched prefix/suffix lines
        // keep their `Line` objects in place (no whole-document clone per keystroke).
        let mut replacement: Vec<Line> = Vec::new();
        let mut old_index = 0usize;
        let mut next_index = prefix;
        while next_index < next_end {
            let text = next_lines[next_index];
            // Only the changed middle may be cloned positionally; lines at or after `old_end`
            // are the untouched suffix and stay put.
            let Some(old_line) = song
                .lines
                .get(prefix + old_index)
                .filter(|_| prefix + old_index < old_end)
            else {
                replacement.push(fresh_line(text));
                next_index += 1;
                continue;
            };
            let previous = old_lines[prefix + old_index];
            // A mid-line Return: this new paragraph is the old line's head and the next one its
            // tail, so the split sits at the head's byte length. The head keeps the old line
            // (mark included); the tail is a fresh unmarked line.
            if let Some(tail) = next_lines
                .get(next_index + 1)
                .filter(|_| next_index + 1 < next_end)
                && text.len() < previous.len()
                && previous.starts_with(text)
                && &previous[text.len()..] == *tail
            {
                let (head, moved) = split_line(old_line, text, tail);
                replacement.push(head);
                replacement.push(moved);
                old_index += 1;
                next_index += 2;
                continue;
            }
            // A deliberate join: this paragraph is the old line and the next old line
            // concatenated (Backspace at the next line's start, Delete at this line's
            // end). The lower line is spliced away below, so carry its chords onto the
            // merged line at the first line's lyric length instead of dropping them
            // (#80). Scoped to the simple two-line join; a partial join keeps the
            // ordinary rebase below.
            let lower_index = prefix + old_index + 1;
            let joined_lower = song
                .lines
                .get(lower_index)
                .filter(|_| lower_index < old_end)
                .filter(|_| {
                    text.len() == previous.len() + old_lines[lower_index].len()
                        && text.starts_with(previous)
                        && &text[previous.len()..] == old_lines[lower_index]
                });
            let mut line = old_line.clone();
            if let Some(lower) = joined_lower {
                // Rebase in lyric coordinates: the display strings may carry a leading
                // anchor on a marked line, whose bytes are not lyric offsets.
                let previous = lyric(previous);
                let next = lyric(text);
                line.chords = LyricSpan::between(&previous, &next, None).place_chords(
                    &next,
                    &line.chords,
                    change.policy,
                );
                if change.policy.carry_joined {
                    let prefix_len = previous.len() as u32;
                    line.chords.extend(lower.chords.iter().map(|chord| {
                        chord
                            .clone()
                            .with_offset(prefix_len.saturating_add(chord.at))
                    }));
                    mark_repeated(&mut line.chords);
                }
                line.lyrics = next;
                line.normalize_chords();
                replacement.push(line);
                old_index += 2;
                next_index += 1;
                continue;
            }
            // Rebase and whole-line detection run in lyric coordinates: the display
            // strings may carry a leading anchor on a marked line, whose bytes must
            // not pollute the prefix/suffix comparison against lyric offsets.
            change.rewrite_line(&mut line, previous, text, next_index);
            replacement.push(line);
            old_index += 1;
            next_index += 1;
        }
        let range = prefix..prefix + replacement.len();
        song.lines.splice(prefix..old_end, replacement);
        apply_first_mark(song, old_first_mark);
        return range;
    }

    // The model and the synced text disagree on paragraph count (a degenerate document the
    // invariants normally prevent). Reconcile positionally over the whole text instead of
    // trusting the prefix/suffix alignment.
    let mut new_lines: Vec<Line> = Vec::with_capacity(next_lines.len());
    for (index, text) in next_lines.iter().enumerate() {
        match song.lines.get(index) {
            Some(old_line) => {
                let mut line = old_line.clone();
                let previous = old_lines.get(index).copied().unwrap_or("");
                change.rewrite_line(&mut line, previous, text, index);
                new_lines.push(line);
            }
            None => new_lines.push(fresh_line(text)),
        }
    }

    let range = 0..new_lines.len();
    song.lines = new_lines;
    apply_first_mark(song, old_first_mark);
    range
}

/// Preserve the old first line's mark on the new first line when an edit replaced line 0
/// without keeping it (a fresh line, or a suffix line that slid up), then restore the
/// first-line invariant.
fn apply_first_mark(song: &mut Song, old_first_mark: Option<SectionMark>) {
    if let Some(mark) = old_first_mark
        && let Some(first) = song.lines.first_mut()
        && first.section.is_none()
    {
        first.section = Some(mark);
    }
    song.ensure_one_section();
}

/// A brand-new line for a paragraph with no old counterpart: fresh id, no mark.
fn fresh_line(text: &str) -> Line {
    Line {
        id: LineId::new_v4(),
        lyrics: lyric(text),
        chords: Vec::new(),
        section: None,
    }
}

/// Split one line at the head paragraph `head`, keeping the chords before the caret on the head
/// and moving the chords at or after it onto the tail, rebased into the tail's lyrics.
///
/// The caret is the head's length in *lyrics* bytes: the display-only anchor counts for the
/// editor but never for a chord offset. Both halves are re-normalised, so distinct chords
/// sharing one offset survive the move in order (#83); only exact duplicates dedupe.
fn split_line(line: &Line, head: &str, tail: &str) -> (Line, Line) {
    let caret = head.len().saturating_sub(anchor_width(head, 0));
    let mut first = line.clone();
    first.lyrics = lyric(head);
    let mut moved = fresh_line(tail);
    let (before, after): (Vec<Chord>, Vec<Chord>) = line
        .chords
        .iter()
        .cloned()
        .partition(|chord| (chord.at as usize) < caret);
    first.chords = before;
    moved.chords = after
        .into_iter()
        .map(|chord| {
            let at = chord.at.saturating_sub(caret as u32);
            chord.with_offset(at)
        })
        .collect();
    first.normalize_chords();
    moved.normalize_chords();
    (first, moved)
}

/// Guard a Backspace/Delete that would join two lines across a section boundary (#75 + C).
///
/// Returns `true` (consuming the key) when the caret sits at the visible start of a marked line
/// (Backspace), at the end of the line before one (Delete), or when a non-empty selection covers
/// the boundary newline. Both lines are left intact and the refusal is announced. Ordinary
/// joins inside a section — including the newline after a marked line — are untouched.
fn on_lyric_key(s: &mut AppState, ev: &KeyEvent, tx: &mut Tx) -> bool {
    remember_selection(s);
    s.doc.field_edit.cut.clear();
    let blocked = guard_section_boundary(s, ev, tx);
    s.doc.field_edit.fresh = !blocked
        && matches!(
            ev.key,
            Key::Text(_) | Key::Enter | Key::Backspace | Key::Delete
        );
    blocked
}

/// Selection events cover pointer and IME input; key and clipboard entry points
/// also capture the range directly before handing control back to Rune.
pub(super) fn remember_selection(s: &mut AppState) {
    if s.doc.edit.text == s.doc.text {
        let (lo, hi) = s.doc.edit.range();
        s.doc.field_edit.selection = (lo < hi).then_some((lo, hi));
    }
}

fn guard_section_boundary(s: &mut AppState, ev: &KeyEvent, tx: &mut Tx) -> bool {
    if !matches!(ev.key, Key::Backspace | Key::Delete) {
        return false;
    }
    let text = &s.doc.edit.text;
    let starts = paragraph_starts(text);
    let lo = s.doc.edit.anchor.min(s.doc.edit.focus);
    let hi = s.doc.edit.anchor.max(s.doc.edit.focus);
    let collapsed = lo == hi;
    let mut refused = false;
    for anchor in s.doc.anchors.iter().skip(1) {
        let Some(&para_start) = starts.get(anchor.line) else {
            continue;
        };
        let boundary = para_start.saturating_sub(1);
        let visible_start = para_start + anchor_width(text, para_start);
        refused = match ev.key {
            Key::Backspace => {
                (collapsed && lo == visible_start)
                    || (!collapsed && lo <= boundary && boundary < hi)
            }
            Key::Delete => {
                (collapsed && lo == boundary) || (!collapsed && lo <= boundary && boundary < hi)
            }
            _ => false,
        };
        if refused {
            break;
        }
    }
    if !refused {
        return false;
    }
    tx.announce(copy::SECTION_BOUNDARY_HINT, LiveRegion::Polite);
    if !s
        .overlays
        .toasts
        .last()
        .is_some_and(|toast| toast.text == copy::SECTION_BOUNDARY_HINT)
    {
        s.overlays.toast(copy::SECTION_BOUNDARY_HINT);
    }
    true
}

/// Shrink a single-paragraph selection that includes its trailing newline back to
/// the visible lyric text (#80).
///
/// Rune's paragraph unit (triple-click) spans `line_start..next_line_start`, newline
/// included, so typing over it would merge the next line into this one. When the
/// selection is exactly one paragraph's range and a next paragraph exists, move the
/// endpoint at the newline back one byte; an empty line collapses to a caret at its
/// start. Multi-paragraph selections, selections ending mid-line and the last line
/// (no trailing newline) are untouched. The shrunken range no longer matches the
/// paragraph-plus-newline shape, so re-entry from the same handler is a no-op.
/// Called from the field's `on_input_selection` handler in `chords::decorate`
/// before chord selection/hover are cleared.
pub(crate) fn normalize_line_selection(s: &mut AppState) {
    let (anchor, focus) = {
        let edit = &s.doc.edit;
        let (lo, hi) = edit.range();
        if lo == hi {
            return;
        }
        let starts = paragraph_starts(&edit.text);
        let Some(paragraph) = starts.iter().position(|&start| start == lo) else {
            return;
        };
        let Some(&next_start) = starts.get(paragraph + 1) else {
            return;
        };
        // Exactly this paragraph, newline included — nothing more, nothing less.
        if hi != next_start || edit.text.as_bytes().get(hi - 1) != Some(&b'\n') {
            return;
        }
        let shrink = |endpoint: usize| if endpoint == hi { hi - 1 } else { endpoint };
        (shrink(edit.anchor), shrink(edit.focus))
    };
    s.doc.edit.set_selection(anchor, focus);
}

// --- clipboard: chord-preserving copy/paste ---------------------------------

/// `on_input_copy`: snapshot the selection's clean text and its per-segment chord offsets, and
/// hand Rune the clean text so the plain-text clipboard write (and, on Cut, the selection
/// deletion and its single undo step) happen exactly as usual. Rune never calls this for an
/// empty selection; the guard here keeps the hook honest if that ever changes.
///
/// For Cut, record the source segments. The text commit removes those chords only
/// after Rune actually deletes the selection.
///
/// The clean text drops every display-only [`ANCHOR`] character, so other apps receive plain
/// lyrics even when an empty section's first line was copied.
fn on_copy(s: &mut AppState, cut: bool, _tx: &mut Tx) -> Option<ClipboardContent> {
    remember_selection(s);
    let (snapshot, segments) = lyric_clipboard_snapshot(s)?;
    let content = ClipboardContent::new(snapshot.text.clone());
    s.doc.clipboard = Some(snapshot);
    s.doc.field_edit.fresh = cut;
    s.doc.field_edit.cut = if cut { segments } else { Vec::new() };
    Some(content)
}

fn remove_cut_chords(song: &mut Song, snapshot: &LyricClipboard, segments: &[(usize, usize)]) {
    for (&(line, start), chords) in segments.iter().zip(&snapshot.lines) {
        let Some(line) = song.lines.get_mut(line) else {
            continue;
        };
        for chord in chords {
            let at = start + chord.at as usize;
            if let Some(position) = line.chords.iter().position(|held| {
                held.at as usize == at && held.name.eq_ignore_ascii_case(&chord.name)
            }) {
                line.chords.remove(position);
            }
        }
    }
}

/// Build the shadow for the current selection, or `None` for an empty selection / no open song.
///
/// For each paragraph intersecting the selection, only chords inside the selected segment ride
/// along: a chord at or after the segment start and before its end, plus the chord exactly at
/// the line length whenever the segment reaches the line end. Offsets in
/// the snapshot are relative to the segment start within `Line::lyrics` — the editor's leading
/// anchor, when present, never counts. The result has one entry per `\n`-delimited segment of
/// the clean text, so snapshot line `i` is the text a paste lands as segment `i`.
///
/// The second return value maps each segment back to its source line and segment-start offset
/// (in `Line::lyrics` coordinates) so a Cut can remove exactly the snapshot's chords from the
/// source; degenerate snapshots map to `usize::MAX` and remove nothing.
fn lyric_clipboard_snapshot(s: &AppState) -> Option<(LyricClipboard, Vec<(usize, usize)>)> {
    let song = s.doc.song.as_ref()?;
    let text = &s.doc.edit.text;
    let (lo, hi) = s.doc.edit.range();
    if lo == hi {
        return None;
    }
    let raw = text.get(lo..hi)?;
    let clean = lyric(raw);
    let segment_count = raw.bytes().filter(|byte| *byte == b'\n').count() + 1;
    let mut lines = vec![Vec::new(); segment_count];
    let mut segments = vec![(usize::MAX, 0usize); segment_count];
    let starts = paragraph_starts(text);
    if song.lines.len() != starts.len() {
        // The model and the editor disagree on paragraph count (a degenerate document the
        // invariants normally prevent). The clean text still copies; it just carries no chords.
        return Some((LyricClipboard { text: clean, lines }, segments));
    }
    for (index, line) in song.lines.iter().enumerate() {
        let para_start = starts[index];
        let para_end = starts
            .get(index + 1)
            .map_or(text.len(), |next| next.saturating_sub(1));
        let lyrics_start = para_start + anchor_width(text, para_start);
        let seg_start_editor = lo.max(lyrics_start);
        let seg_end_editor = hi.min(para_end);
        if seg_start_editor > seg_end_editor {
            continue;
        }
        let Some(prefix) = text.get(lo..seg_start_editor) else {
            continue;
        };
        let segment = prefix.bytes().filter(|byte| *byte == b'\n').count();
        let Some(target) = lines.get_mut(segment) else {
            continue;
        };
        let seg_start = seg_start_editor - lyrics_start;
        let seg_end = seg_end_editor - lyrics_start;
        segments[segment] = (index, seg_start);
        for chord in &line.chords {
            let at = chord.at as usize;
            if (seg_start..seg_end).contains(&at)
                || (seg_end == line.lyrics.len() && at == line.lyrics.len())
            {
                target.push(chord.clone().with_offset((at - seg_start) as u32));
            }
        }
    }
    Some((LyricClipboard { text: clean, lines }, segments))
}

/// `on_input_paste`: when the clipboard still holds exactly the shadow's clean text, paste it
/// once and pass the attachments into the same commit that reconciles the lyrics.
///
/// Returning `false` leaves Rune's plain paste untouched — that is the path for an external
/// clipboard, a changed clipboard, an empty snapshot, or a malformed/stale snapshot the model
/// cannot accept (validated *before* anything is pasted, so the fallback never double-pastes).
/// Section marks are not carried: pasted segments adopt the landing lines' marks and ownership.
fn on_paste(s: &mut AppState, content: &ClipboardContent, tx: &mut Tx) -> bool {
    remember_selection(s);
    s.doc.field_edit.fresh = true;
    if !s.lyric_edit_policy.paste_chords {
        return false;
    }
    let (lyric_style, chord_style) = crate::ui::chords::line_styles(s);
    let Some(snapshot) = s.doc.clipboard.clone() else {
        return false;
    };
    if snapshot.text.is_empty() || content.text() != snapshot.text {
        return false;
    }
    let Some(song_lines) = s.doc.song.as_ref().map(|song| song.lines.len()) else {
        return false;
    };
    let starts = paragraph_starts(&s.doc.edit.text);
    if song_lines != starts.len() {
        return false;
    }
    let (start, sel_end) = s.doc.edit.range();
    let first = paragraph_at(&starts, start);
    let Some(&para_start) = starts.get(first) else {
        return false;
    };
    let lyrics_start = para_start + anchor_width(&s.doc.edit.text, para_start);
    // Saturating: a caret placed before a leading anchor inserts at lyrics column 0 once the
    // anchor is sanitised away by the text sync.
    let column = start.saturating_sub(lyrics_start);
    let Some(replaced) = s.doc.edit.text.get(start..sel_end) else {
        return false;
    };
    let replaced_newlines = replaced.bytes().filter(|byte| *byte == b'\n').count();
    let pasted_newlines = snapshot.text.bytes().filter(|byte| *byte == b'\n').count();
    let segments: Vec<&str> = snapshot.text.split('\n').collect();
    // Validate the snapshot against the text it claims to carry, and predict the line count the
    // paste will produce, before mutating anything.
    if snapshot.lines.len() > segments.len() {
        return false;
    }
    for (index, chords) in snapshot.lines.iter().enumerate() {
        let Some(segment) = segments.get(index) else {
            return false;
        };
        if chords.iter().any(|chord| chord.at as usize > segment.len()) {
            return false;
        }
    }
    let predicted_lines = starts
        .len()
        .saturating_sub(replaced_newlines)
        .saturating_add(pasted_newlines);
    if first + snapshot.lines.len() > predicted_lines {
        return false;
    }

    s.doc.edit.paste(content.text());
    let paste = ChordPaste {
        first,
        column,
        segments,
        chords: snapshot.lines,
    };
    if s.doc.edit.text == s.doc.text {
        // Rune has no text step when the pasted lyrics equal the selection.
        // Use the chord undo path for the attachments alone.
        let styles = s
            .lyric_edit_policy
            .space_chords
            .then_some((lyric_style, chord_style));
        if let Some(song) = s.doc.song.as_mut() {
            let before = paste.attach(song, styles);
            if !before.is_empty() {
                crate::ui::chords::record_paste(s, before);
                save::mark_dirty(s, tx);
            }
        }
        s.doc.field_edit = FieldEdit::default();
    } else {
        sync_text(s, Some(paste));
        sync_structure(s);
        commit_edit(s, tx);
    }
    true
}

struct ChordPaste<'a> {
    first: usize,
    column: usize,
    segments: Vec<&'a str>,
    chords: Vec<Vec<Chord>>,
}

impl ChordPaste<'_> {
    /// Attach only to segments that actually landed. Return the touched lines
    /// and their previous chords for the chord-only undo path.
    fn attach(
        self,
        song: &mut Song,
        styles: Option<(rune::TextStyle, rune::TextStyle)>,
    ) -> Vec<(usize, Vec<Chord>)> {
        let mut changed = Vec::new();
        let final_segment = self.segments.len().saturating_sub(1);
        let display = ChordDisplay::for_song(song);
        for (index, (segment, chords)) in self.segments.into_iter().zip(self.chords).enumerate() {
            let line_index = self.first + index;
            let Some(line) = song.lines.get_mut(line_index) else {
                break;
            };
            if chords.is_empty() {
                continue;
            }
            let column = if index == 0 { self.column } else { 0 };
            let landed = if index == 0 {
                line.lyrics.get(column..column + segment.len()) == Some(segment)
            } else if index == final_segment {
                line.lyrics.starts_with(segment)
            } else {
                line.lyrics == segment
            };
            if !landed {
                continue;
            }
            let before = line.chords.clone();
            line.chords.extend(chords.into_iter().map(|chord| {
                let at = chord.at.saturating_add(column as u32);
                chord.with_offset(at)
            }));
            line.normalize_chords();
            if let Some((lyric_style, chord_style)) = styles {
                crate::ui::chords::resolve_chords_in_line(
                    &line.lyrics,
                    &mut line.chords,
                    lyric_style,
                    chord_style,
                    display,
                );
            }
            if before != line.chords {
                changed.push((line_index, before));
            }
        }
        changed
    }
}

// --- view -------------------------------------------------------------------

/// Render the lyric sheet in a vertical scroll.
pub fn view(s: &AppState, cx: &mut Cx<AppState>, k: &Kit) -> El {
    // Leave room for the dividers on the shared pane edges.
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

    // Body 15 / line height 22 comes from the theme; vertical rhythm comes from paragraph gaps
    // scaled with the text size (#42), never from line spacing (a taller line inflates the caret).
    let mut field = text_input(&s.doc.edit, theme::body_style(s.text_scale, s.mono_lyrics))
        .key("lyrics")
        .label("Lyrics")
        .disabled(s.library.archive_write.is_some())
        .w_full()
        // Rune's line widgets require a wrapping field. In horizontal mode its parent lays
        // it out at max-content width, so only explicit newlines break.
        .wrap_anywhere()
        .color(k.c.text_base)
        .reveal_caret_on_focus(true)
        // Document, not chat: Return breaks the paragraph. The override is per frame because
        // `sync_structure` rebuilds the `TextEdit`; a model flag alone would be lost. ⌘Return
        // still submits (and Shift/Option+Return break too).
        .return_inserts_newline(true)
        .on_edit(|s: &mut AppState| &mut s.doc.edit)
        .on_input_key(on_lyric_key)
        .on_input_change(on_edit)
        .on_input_copy(on_copy)
        .on_input_paste(on_paste)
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
                .on_press(move |s: &mut AppState, tx: &mut Tx| {
                    s.doc.edit.set_caret(at);
                    tx.focus("lyrics", false);
                }),
        );
    }

    let field = crate::ui::chords::decorate(s, cx, field);

    let mut body = col()
        .key("sheet-body")
        .w_full()
        .px(metrics::TEXT_INSET.0)
        .py(metrics::TEXT_INSET.1)
        .child(field);

    let scroll = col().grow(1.0).min_h(0.0);
    let scroll = if s.wrap_lyrics {
        scroll.key("sheet-scroll").scroll(ScrollSpec::default())
    } else {
        // Separate identities keep Rune from carrying the horizontal offset into wrap mode.
        let viewport = cx
            .layout_with("sheet-scroll-horizontal", |rect| rect[2])
            .unwrap_or(0.0);
        let chord_extent = crate::ui::chords::content_width(s) + 2.0 * metrics::TEXT_INSET.0;
        body = body.min_w(viewport.max(chord_extent));
        scroll.key("sheet-scroll-horizontal").scroll_xy()
    };
    pane.child(scroll.child(body))
}

/// The same view as a plain view function, for `Runtime`/headless tests.
#[cfg(test)]
pub fn standalone(s: &AppState, cx: &mut Cx<AppState>) -> El {
    let k = crate::ui::shell::kit(crate::ui::scheme(s), crate::ui::dark(s, cx));
    view(s, cx, k)
}

/// `(newline byte, gap height)` for every paragraph break: 16 pt, 28 pt before a section,
/// scaled with the Settings text size (#42).
///
/// Rune has no paragraph-spacing property, so the rhythm is a `line_widget` gap below each
/// paragraph's last visual line. The chord lane paints in an absolute overlay over that gap
/// rather than reserving a second line widget on top of it.
pub(super) fn paragraph_gaps(s: &AppState) -> Vec<(usize, f32)> {
    let m = theme::SheetMetrics::new(s.text_scale);
    let starts = paragraph_starts(&s.doc.edit.text);
    let mut anchors = s.doc.anchors.iter().peekable();
    let mut gaps = Vec::with_capacity(starts.len().saturating_sub(1));
    for (index, start) in starts.iter().enumerate().skip(1) {
        while anchors.peek().is_some_and(|anchor| anchor.line < index) {
            anchors.next();
        }
        let gap = if anchors.peek().is_some_and(|anchor| anchor.line == index) {
            m.para_gap_section
        } else {
            m.para_gap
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

/// `sheet`: the four-section fixture, chords and all.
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

/// `sheet-long`: fifty sections × forty lines, for the typing/paste benchmark.
pub fn scene_sheet_long(s: &mut AppState) {
    let song = crate::domain::fixtures::long_song();
    s.selection = Selection::Song(song.id);
    s.doc.store = Some(scene_store());
    s.doc.open(song);
}

pub fn scene_sheet_wrapped(s: &mut AppState) {
    let mut song = crate::domain::fixtures::small_song();
    let line = &mut song.lines[0];
    line.lyrics = "Did you know when you came out, covered in silver, the whole room went quiet and I could hear the rain again".into();
    line.chords = [
        ("Did", "E/B"),
        ("came", "Amaj7"),
        ("silver", "B7"),
        ("quiet", "C#m"),
        ("rain", "E"),
    ]
    .into_iter()
    .filter_map(|(word, name)| line.lyrics.find(word).map(|at| Chord::new(at as u32, name)))
    .collect();
    s.wrap_lyrics = true;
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
    use crate::domain::{Chord, Line, SectionKind, SectionMark, fixtures};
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
            .on_key_capture(crate::keys::on_key_capture)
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
        let last = saved.lines.last();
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
        let line = &song.lines[0];
        assert_eq!(line.lyrics, "Did you you know when you came out,");
        assert_eq!(
            line.chords,
            vec![Chord::new(0, "E/B"), Chord::new(15, "Amaj7")],
            "the chord before the edit stays, the one after shifts by the byte delta"
        );
        // Every other line is untouched (the handler rebases only the changed line).
        assert_eq!(
            song.lines[4].chords,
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
        assert_eq!(saved.lines[0].lyrics, "Did ", "the store keeps the split");
        assert_eq!(saved.lines[1].lyrics, "you know when you came out,");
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
        let song = rt.state.doc.song.as_ref().expect("open");
        assert_eq!(song.lines[0].lyrics, "Did ");
        assert_eq!(song.lines[1].lyrics, "you know when you came out,");

        // Option+Return is the other document-style break (the acceptance scope names it).
        press(
            &mut rt,
            Key::Enter,
            Mods {
                alt: true,
                ..Mods::default()
            },
        );
        let song = rt.state.doc.song.as_ref().expect("open");
        assert_eq!(song.lines[1].lyrics, "", "Option+Return broke the line");
        assert_eq!(song.lines[2].lyrics, "you know when you came out,");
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
        let song = rt.state.doc.song.as_ref().expect("open");
        assert_eq!(song.lines.len(), 6, "the document is untouched");
        assert_eq!(song.sections().len(), 4);
    }

    #[test]
    fn return_mid_line_keeps_the_chords_after_the_caret() {
        let root = TempRoot::new("sheet-return-chords");
        let mut song = fixtures::empty_song();
        song.lines[0].lyrics = "abcdefgh".to_string();
        song.lines[0].chords = vec![Chord::new(0, "C"), Chord::new(2, "G"), Chord::new(6, "Am")];
        let mut rt = headless(&root, Some(song));

        // "abcd | efgh": the two chords before the caret stay, the one after rides the tail.
        caret_at(&mut rt, 4);
        press(&mut rt, Key::Enter, Mods::default());

        let song = rt.state.doc.song.as_ref().expect("open");
        assert_eq!(song.lines[0].lyrics, "abcd");
        assert_eq!(
            song.lines[0].chords,
            vec![Chord::new(0, "C"), Chord::new(2, "G")],
            "chords left of the caret stay on the first line"
        );
        assert_eq!(song.lines[1].lyrics, "efgh");
        assert_eq!(
            song.lines[1].chords,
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
            ..Line::default()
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
        song.lines[0].lyrics = "first".to_string();
        song.add_section(
            SectionMark::new(uuid::Uuid::from_u128(0xd1), SectionKind::Verse, "Verse 2"),
            uuid::Uuid::from_u128(0xd2),
        );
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
        let song = sheet.song.as_ref().expect("open");
        assert!(
            song.lines.iter().all(|line| !line.lyrics.contains(ANCHOR)),
            "the anchor never reached the model: {:?}",
            song.lines
        );
        assert!(
            !sheet.text.contains(ANCHOR) || sheet.text.ends_with(ANCHOR),
            "the only anchor left is the marked empty line's own: {:?}",
            sheet.text
        );
        // Flat ownership: the inserted blank paragraph belongs to the section above the mark;
        // the marked empty line keeps its mark (and its display-only anchor character).
        assert_eq!(sheet.edit.text, format!("first\n\n{ANCHOR}"));
        let sections = song.sections();
        assert_eq!(sections.len(), 2);
        assert_eq!(sections[0].lines.len(), 2, "Verse 1 gained the blank line");
        assert_eq!(sections[1].lines.len(), 1);
        assert_eq!(
            sections[1].start, 2,
            "the Verse 2 mark stayed on its own line"
        );
        assert_eq!(sheet.anchors[1].line, 2);
    }

    #[test]
    fn paragraph_gaps_follow_the_new_line() {
        let root = TempRoot::new("sheet-return-gaps");
        let mut rt = headless(&root, Some(fixtures::small_song()));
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

        let moved_chorus = paragraph_starts(&rt.state.doc.edit.text)[5];
        let moved_y = rt
            .text_line("lyrics", moved_chorus)
            .expect("the chorus line is still laid out")
            .rect[1];
        assert!(
            moved_y > chorus_y,
            "the chorus line moved down the sheet ({chorus_y} -> {moved_y})"
        );
    }

    /// The shipped rhythm is 22 pt rows plus the 16/28 pt paragraph gaps once: 38 pt between
    /// ordinary paragraphs and 50 pt before a section, scaling with the Settings text size.
    #[test]
    fn sheet_pitch_is_38_and_50_pt_and_scales_with_text_size() {
        let root = TempRoot::new("sheet-pitch");
        let mut rt = headless(&root, Some(fixtures::small_song()));

        // small_song paragraph starts: Verse (mark), ordinary line, Pre-Chorus (mark), Chorus
        // (mark), ordinary line, Bridge (mark).
        let kinds = [16.0, 28.0, 28.0, 16.0, 28.0];
        let assert_pitch = |rt: &Runtime<AppState>, scale: f32| {
            let starts = paragraph_starts(&rt.state.doc.edit.text);
            let m = theme::SheetMetrics::new(scale);
            let ys: Vec<f32> = starts
                .iter()
                .map(|&at| {
                    rt.text_line("lyrics", at)
                        .unwrap_or_else(|| panic!("paragraph at {at} is laid out"))
                        .rect[1]
                })
                .collect();
            for (index, gap) in kinds.iter().enumerate() {
                let pitch = ys[index + 1] - ys[index];
                let expected = m.line_h + gap * scale;
                assert!(
                    (pitch - expected).abs() <= 0.75,
                    "at {scale}x, paragraph {}->{} pitch is {pitch}, expected {} + {} = {expected}",
                    index,
                    index + 1,
                    m.line_h,
                    gap * scale
                );
            }
            for (index, &y) in ys.iter().enumerate() {
                let strip = rt
                    .find(&format!("chord-strip-{index}"))
                    .unwrap_or_else(|| panic!("paragraph {index}'s lane strip is laid out"));
                let expected_center = y - m.lane_offset * 0.5;
                assert!(
                    (strip.1 - expected_center).abs() <= 1.0,
                    "at {scale}x, paragraph {index}'s lane sits above its row: \
                     strip center {} vs row {y}",
                    strip.1
                );
            }
            for (index, anchor) in rt.state.doc.anchors.iter().enumerate() {
                let rule = rt
                    .find(&format!("section-rule-{index}"))
                    .unwrap_or_else(|| panic!("section rule {index} is laid out"));
                let expected = ys[anchor.line] - m.rule_offset + 0.5;
                assert!(
                    (rule.1 - expected).abs() <= 1.0,
                    "at {scale}x, section rule {index} clears its line by {}: \
                     rule center {} vs {expected}",
                    m.rule_offset,
                    rule.1
                );
            }
        };

        assert_pitch(&rt, 1.0);
        rt.update(|s, _| s.text_scale = 1.1);
        for _ in 0..4 {
            rt.frame(0.0);
        }
        assert_pitch(&rt, 1.1);
        let m = theme::SheetMetrics::new(1.1);
        assert!((m.line_h + m.para_gap - 41.8).abs() < 0.01);
        assert!((m.line_h + m.para_gap_section - 55.0).abs() < 0.01);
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
                .lines
                .last()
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
                .lines
                .last()
                .is_some_and(|line| line.lyrics.ends_with("bq")),
            "the close hook flushed the newest edit: {:?}",
            saved.lines.last()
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
                    .lines
                    .last()
                    .is_some_and(|line| line.lyrics.ends_with('w'))
            }),
            "switching songs flushes the one being left"
        );
    }

    #[test]
    fn blank_lines_survive_round_trip() {
        use crate::domain::Line;

        let root = TempRoot::new("sheet-blanks");
        let store = songs_root(&root);
        let mut song = fixtures::empty_song();
        let id = song.id;
        song.lines[0].lyrics = "first".to_string();
        song.lines.push(Line::new(""));
        song.lines.push(Line::new(""));
        song.lines.push(Line::new("last"));
        song.add_section(
            SectionMark::new(
                uuid::Uuid::from_u128(0xb1),
                crate::domain::SectionKind::Chorus,
                "Chorus",
            ),
            uuid::Uuid::from_u128(0xb2),
        );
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
        let lyrics: Vec<&str> = saved
            .lines
            .iter()
            .map(|line| line.lyrics.as_str())
            .collect();
        assert_eq!(
            lyrics,
            ["first", "", "", "last", ""],
            "empty lines survive saving"
        );
        let sections = saved.sections();
        assert_eq!(sections.len(), 2);
        assert_eq!(sections[0].lines.len(), 4);
        assert_eq!(sections[1].lines.len(), 1);
        assert_eq!(sections[1].title, "Chorus");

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
            Some(song) => {
                song.add_section(
                    SectionMark::new(
                        uuid::Uuid::from_u128(0xc1),
                        crate::domain::SectionKind::Custom,
                        "Custom",
                    ),
                    uuid::Uuid::from_u128(0xc9),
                );
            }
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
        // glyph, so the keyed section highlight has no rect — the rule falls back to the
        // paragraph's lane strip instead of vanishing.
        let root = TempRoot::new("sheet-empty-section-rule");
        let mut song = fixtures::small_song();
        song.add_section(
            SectionMark::new(
                uuid::Uuid::from_u128(0xc2),
                crate::domain::SectionKind::Custom,
                "Custom",
            ),
            uuid::Uuid::from_u128(0xc8),
        );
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

    // --- #75 + C: the section-boundary join guard ---------------------------

    fn boundary_snapshot(rt: &Runtime<AppState>) -> (String, Vec<Line>, Vec<SectionAnchor>) {
        (
            rt.state.doc.edit.text.clone(),
            rt.state.doc.song.as_ref().expect("open").lines.clone(),
            rt.state.doc.anchors.clone(),
        )
    }

    fn boundary_toasts(rt: &Runtime<AppState>) -> usize {
        rt.state
            .overlays
            .toasts
            .iter()
            .filter(|toast| toast.text == copy::SECTION_BOUNDARY_HINT)
            .count()
    }

    #[test]
    fn backspace_at_start_of_marked_line_is_refused() {
        // #75 repro: caret at the start of the Pre-Chorus line, Backspace. The container model
        // shifted every later section; the flat model plus the C guard leaves all intact.
        let root = TempRoot::new("sheet-boundary-backspace");
        let mut rt = headless(&root, Some(fixtures::small_song()));
        let before = boundary_snapshot(&rt);
        let starts = paragraph_starts(&rt.state.doc.edit.text);
        let pre_chorus_start = starts[2];

        caret_at(&mut rt, pre_chorus_start);
        press(&mut rt, Key::Backspace, Mods::default());

        assert_eq!(
            boundary_snapshot(&rt),
            before,
            "text, lines and anchors unchanged"
        );
        assert_eq!(
            rt.state.doc.edit.focus, pre_chorus_start,
            "the caret never moved"
        );
        assert_eq!(boundary_toasts(&rt), 1, "the refusal is explained once");
        press(&mut rt, Key::Backspace, Mods::default());
        assert_eq!(
            boundary_toasts(&rt),
            1,
            "repeated refusals do not stack toasts"
        );
        assert_eq!(boundary_snapshot(&rt), before);
    }

    #[test]
    fn delete_at_end_of_line_before_a_marked_line_is_refused() {
        let root = TempRoot::new("sheet-boundary-delete");
        let mut rt = headless(&root, Some(fixtures::small_song()));
        let before = boundary_snapshot(&rt);
        let starts = paragraph_starts(&rt.state.doc.edit.text);
        let end_of_verse = starts[2] - 1;

        caret_at(&mut rt, end_of_verse);
        press(&mut rt, Key::Delete, Mods::default());

        assert_eq!(
            boundary_snapshot(&rt),
            before,
            "Delete must not join across the boundary"
        );
        assert_eq!(rt.state.doc.edit.focus, end_of_verse);
        assert_eq!(boundary_toasts(&rt), 1);
    }

    #[test]
    fn selection_spanning_a_section_boundary_is_refused() {
        let root = TempRoot::new("sheet-boundary-selection");
        let mut rt = headless(&root, Some(fixtures::small_song()));
        let before = boundary_snapshot(&rt);
        let starts = paragraph_starts(&rt.state.doc.edit.text);

        caret_at(&mut rt, starts[1]);
        rt.state.doc.edit.set_selection(starts[1], starts[2] + 2);
        rt.invalidate();
        rt.frame(0.0);
        press(&mut rt, Key::Backspace, Mods::default());
        assert_eq!(
            boundary_snapshot(&rt),
            before,
            "Backspace over a spanning selection"
        );

        rt.state.doc.edit.set_selection(starts[1], starts[2] + 2);
        rt.invalidate();
        rt.frame(0.0);
        press(&mut rt, Key::Delete, Mods::default());
        assert_eq!(
            boundary_snapshot(&rt),
            before,
            "Delete over a spanning selection"
        );
        assert_eq!(
            boundary_toasts(&rt),
            1,
            "one deduped explanation for both keys"
        );
    }

    #[test]
    fn joining_lines_inside_a_section_is_allowed() {
        // Backspace at the start of an unmarked line joins it onto the line above.
        let root = TempRoot::new("sheet-join-backspace");
        let mut rt = headless(&root, Some(fixtures::small_song()));
        let starts = paragraph_starts(&rt.state.doc.edit.text);
        caret_at(&mut rt, starts[1]);
        press(&mut rt, Key::Backspace, Mods::default());
        let song = rt.state.doc.song.as_ref().expect("open");
        assert_eq!(song.lines.len(), 5);
        assert_eq!(
            song.lines[0].lyrics, "Did you know when you came out,covered in silver,",
            "the Verse lines joined"
        );
        assert_eq!(song.sections().len(), 4, "every mark survived the join");
        assert_eq!(
            rt.state.doc.anchors[1].line, 1,
            "Pre-Chorus moved up one paragraph"
        );

        // Delete at the end of the Verse's first line does the same join.
        let root = TempRoot::new("sheet-join-delete");
        let mut rt = headless(&root, Some(fixtures::small_song()));
        let starts = paragraph_starts(&rt.state.doc.edit.text);
        caret_at(&mut rt, starts[1] - 1);
        press(&mut rt, Key::Delete, Mods::default());
        let song = rt.state.doc.song.as_ref().expect("open");
        assert_eq!(song.lines.len(), 5);
        assert_eq!(
            song.lines[0].lyrics,
            "Did you know when you came out,covered in silver,"
        );
        assert_eq!(boundary_toasts(&rt), 0, "ordinary joins are never refused");
    }

    #[test]
    fn splitting_a_marked_line_keeps_its_mark_on_the_first_half() {
        let root = TempRoot::new("sheet-split-marked");
        let mut rt = headless(&root, Some(fixtures::small_song()));
        let starts = paragraph_starts(&rt.state.doc.edit.text);
        caret_at(&mut rt, starts[2] + 5);
        press(&mut rt, Key::Enter, Mods::default());

        let song = rt.state.doc.song.as_ref().expect("open");
        assert_eq!(song.lines.len(), 7);
        let mark = song.lines[2]
            .section
            .as_ref()
            .expect("first half keeps the mark");
        assert_eq!(mark.kind, SectionKind::PreChorus);
        assert_eq!(song.lines[2].lyrics, "Half ");
        assert!(song.lines[3].section.is_none(), "the tail is unmarked");
        assert_eq!(song.lines[3].lyrics, "light, half light —");
        let marked: Vec<usize> = song
            .lines
            .iter()
            .enumerate()
            .filter(|(_, line)| line.section.is_some())
            .map(|(index, _)| index)
            .collect();
        assert_eq!(marked, [0, 2, 4, 6]);
        assert_eq!(
            rt.state.doc.anchors[2].line, 4,
            "Chorus followed the split down"
        );
    }

    #[test]
    fn apply_text_preserves_the_first_mark_when_line_zero_is_replaced() {
        // Select-all paste: the replacement keeps line 0's id, mark and (rebased) chords.
        let mut song = fixtures::small_song();
        let (old, _) = build_text(&song);
        let verse_id = song.sections()[0].id;
        apply_text(
            &mut song,
            &old,
            "brand new first line",
            TextChange::default(),
        );
        assert_eq!(song.lines.len(), 1);
        assert_eq!(song.lines[0].lyrics, "brand new first line");
        assert_eq!(
            song.lines[0]
                .section
                .as_ref()
                .expect("first mark survives")
                .id,
            verse_id
        );
        assert_eq!(
            song.lines[0].chords,
            vec![Chord::new(0, "E/B"), Chord::new(11, "Amaj7")],
            "a whole-line replacement keeps its chord names, clamped to the new text (#80)"
        );

        // Deleting the whole first line: the Verse mark transfers to the line that now
        // leads the document, and the later marks are untouched.
        let mut song = fixtures::small_song();
        let (old, _) = build_text(&song);
        let mut paragraphs = old.split('\n');
        let _ = paragraphs.next();
        let next = paragraphs.collect::<Vec<_>>().join("\n");
        apply_text(&mut song, &old, &next, TextChange::default());
        assert_eq!(song.lines[0].lyrics, "covered in silver,");
        assert_eq!(
            song.lines[0].section.as_ref().expect("mark transferred").id,
            verse_id
        );
        assert_eq!(song.sections().len(), 4);
        assert_eq!(song.sections()[1].title, "Pre-Chorus");
    }

    // --- #76: chord-preserving copy/paste ------------------------------------

    /// A headless sheet on a memory clipboard, so copy/paste run through the real field hooks
    /// without touching the OS clipboard.
    fn clipboard_rt(
        root: &TempRoot,
        song: Song,
    ) -> (Runtime<AppState>, rune::clipboard::MemoryClipboard) {
        let board = rune::clipboard::memory();
        let mut rt = headless(root, Some(song));
        rt.use_clipboard(&board);
        rt.frame(0.0);
        (rt, board)
    }

    fn cmd(rt: &mut Runtime<AppState>, letter: char) {
        press(
            rt,
            Key::Command(letter),
            Mods {
                cmd: true,
                ..Mods::default()
            },
        );
    }

    fn redo(rt: &mut Runtime<AppState>) {
        press(
            rt,
            Key::Command('z'),
            Mods {
                cmd: true,
                shift: true,
                ..Mods::default()
            },
        );
    }

    fn select(rt: &mut Runtime<AppState>, lo: usize, hi: usize) {
        rt.state.doc.edit.set_selection(lo, hi);
        rt.invalidate();
        rt.frame(0.0);
    }

    fn paste_now(rt: &mut Runtime<AppState>) {
        rt.update(|_, tx| tx.request_paste());
        rt.frame(0.0);
        rt.frame(0.0);
    }

    fn board_text(board: &rune::clipboard::MemoryClipboard) -> String {
        match board.content() {
            Some(content) => content.text().to_string(),
            None => panic!("the memory clipboard holds the copied text"),
        }
    }

    /// Verse line with two chords, a second chorded line, and a chordless destination line.
    fn two_chord_song() -> Song {
        let mut song = fixtures::empty_song();
        song.lines[0].lyrics = "alpha beta".to_string();
        song.lines[0].chords = vec![Chord::new(0, "C"), Chord::new(6, "G")];
        let mut second = Line::new("gamma delta");
        second.chords = vec![Chord::new(0, "D"), Chord::new(6, "A")];
        song.lines.push(second);
        song.lines.push(Line::new("omega"));
        song
    }

    /// Three distinct chords sharing offset 0 on the first line (#83).
    fn three_chords_at_zero_song() -> Song {
        let mut song = fixtures::empty_song();
        song.lines[0].lyrics = "alpha beta".to_string();
        song.lines[0].chords = vec![Chord::new(0, "C"), Chord::new(0, "G"), Chord::new(0, "Am")];
        song.lines.push(Line::new("omega"));
        song
    }

    #[test]
    fn copy_then_paste_carries_chords() {
        let root = TempRoot::new("sheet-clip-copy-paste");
        let (mut rt, board) = clipboard_rt(&root, two_chord_song());
        let starts = paragraph_starts(&rt.state.doc.edit.text);

        caret_at(&mut rt, starts[0]);
        select(&mut rt, starts[0], starts[1] + "gamma delta".len());
        cmd(&mut rt, 'c');

        assert_eq!(board_text(&board), "alpha beta\ngamma delta");
        assert_eq!(
            rt.state.doc.clipboard,
            Some(LyricClipboard {
                text: "alpha beta\ngamma delta".to_string(),
                lines: vec![
                    vec![Chord::new(0, "C"), Chord::new(6, "G")],
                    vec![Chord::new(0, "D"), Chord::new(6, "A")],
                ],
            })
        );

        let starts = paragraph_starts(&rt.state.doc.edit.text);
        caret_at(&mut rt, starts[2]);
        paste_now(&mut rt);

        let song = rt.state.doc.song.as_ref().expect("open");
        assert_eq!(song.lines.len(), 4);
        assert_eq!(
            song.lines[0].chords,
            vec![Chord::new(0, "C"), Chord::new(6, "G")]
        );
        assert_eq!(song.lines[2].lyrics, "alpha beta");
        assert_eq!(
            song.lines[2].chords,
            vec![Chord::new(0, "C"), Chord::new(6, "G")],
            "the first pasted segment lands at the caret column"
        );
        assert_eq!(song.lines[3].lyrics, "gamma deltaomega");
        assert_eq!(
            song.lines[3].chords,
            vec![Chord::new(0, "D"), Chord::new(6, "A")],
            "later segments land verbatim on their own rows"
        );
    }

    #[test]
    fn cut_then_paste_restores_chords() {
        let root = TempRoot::new("sheet-clip-cut-paste");
        let (mut rt, board) = clipboard_rt(&root, two_chord_song());
        let starts = paragraph_starts(&rt.state.doc.edit.text);

        caret_at(&mut rt, starts[0]);
        select(&mut rt, starts[0], starts[1] + "gamma delta".len());
        cmd(&mut rt, 'x');

        assert_eq!(board_text(&board), "alpha beta\ngamma delta");
        let song = rt.state.doc.song.as_ref().expect("open");
        let remaining: Vec<&str> = song.lines.iter().map(|line| line.lyrics.as_str()).collect();
        assert_eq!(remaining, ["", "omega"], "Cut removed the copied lines");
        assert!(
            song.lines.iter().all(|line| line.chords.is_empty()),
            "Cut removes the snapshot's chords from the source, so paste moves them \
             instead of duplicating them: {:?}",
            song.lines
                .iter()
                .map(|line| &line.chords)
                .collect::<Vec<_>>()
        );

        // Paste at the start of the surviving "omega" paragraph.
        let starts = paragraph_starts(&rt.state.doc.edit.text);
        caret_at(&mut rt, starts[1]);
        paste_now(&mut rt);

        let song = rt.state.doc.song.as_ref().expect("open");
        assert_eq!(song.lines.len(), 3);
        assert_eq!(song.lines[1].lyrics, "alpha beta");
        assert_eq!(
            song.lines[1].chords,
            vec![Chord::new(0, "C"), Chord::new(6, "G")]
        );
        assert_eq!(song.lines[2].lyrics, "gamma deltaomega");
        assert_eq!(
            song.lines[2].chords,
            vec![Chord::new(0, "D"), Chord::new(6, "A")]
        );
        assert_eq!(song.sections().len(), 1, "the Verse mark stayed on line 0");
        assert_eq!(song.sections()[0].start, 0);
        assert!(
            song.lines[0].chords.is_empty(),
            "the emptied first line does not keep ghost chords after the paste"
        );
    }

    #[test]
    fn copy_reaching_line_end_carries_the_append_slot_chord() {
        // Selecting only the second half of a line still reaches its end, so the chord
        // in the append slot (offset == line length) rides along to the paste.
        let root = TempRoot::new("sheet-clip-append-chord");
        let mut song = two_chord_song();
        song.lines[0].chords.push(Chord::new(10, "Em"));
        let (mut rt, _board) = clipboard_rt(&root, song);
        let starts = paragraph_starts(&rt.state.doc.edit.text);

        caret_at(&mut rt, starts[0] + 5);
        select(&mut rt, starts[0] + 5, starts[0] + 10);
        cmd(&mut rt, 'c');

        let starts = paragraph_starts(&rt.state.doc.edit.text);
        caret_at(&mut rt, starts[2]);
        paste_now(&mut rt);

        let song = rt.state.doc.song.as_ref().expect("open");
        assert_eq!(song.lines[2].lyrics, " betaomega");
        assert_eq!(
            song.lines[2].chords,
            vec![Chord::new(1, "G"), Chord::new(5, "Em")],
            "the in-range chord and the append-slot chord both land at the paste"
        );
    }

    #[test]
    fn external_paste_falls_back_to_plain_text() {
        use rune::ClipboardContent;

        let root = TempRoot::new("sheet-clip-external");
        let (mut rt, board) = clipboard_rt(&root, two_chord_song());
        let starts = paragraph_starts(&rt.state.doc.edit.text);

        // An in-app copy establishes a shadow, then another app replaces the clipboard.
        caret_at(&mut rt, starts[0]);
        select(&mut rt, starts[0], starts[0] + "alpha beta".len());
        cmd(&mut rt, 'c');
        assert_eq!(board_text(&board), "alpha beta");
        board.set_content(ClipboardContent::new("outside text"));

        let starts = paragraph_starts(&rt.state.doc.edit.text);
        caret_at(&mut rt, starts[2] + "omega".len());
        paste_now(&mut rt);

        let song = rt.state.doc.song.as_ref().expect("open");
        assert_eq!(song.lines[2].lyrics, "omegaoutside text");
        assert!(
            song.lines[2].chords.is_empty(),
            "an external paste adds no chords: {:?}",
            song.lines[2].chords
        );
        assert_eq!(
            song.lines[0].chords,
            vec![Chord::new(0, "C"), Chord::new(6, "G")]
        );
    }

    #[test]
    fn partial_selection_carries_only_the_selected_chords() {
        let root = TempRoot::new("sheet-clip-partial");
        let mut song = fixtures::empty_song();
        song.lines[0].lyrics = "alpha beta gamma".to_string();
        song.lines[0].chords = vec![Chord::new(0, "C"), Chord::new(6, "G"), Chord::new(11, "D")];
        song.lines.push(Line::new("omega"));
        let (mut rt, board) = clipboard_rt(&root, song);

        // " beta": the G inside shifts to column 1; the C before the segment and the D on
        // the `g` after it stay behind.
        caret_at(&mut rt, 5);
        select(&mut rt, 5, 10);
        cmd(&mut rt, 'c');

        assert_eq!(board_text(&board), " beta");
        assert_eq!(
            rt.state.doc.clipboard,
            Some(LyricClipboard {
                text: " beta".to_string(),
                lines: vec![vec![Chord::new(1, "G")]],
            })
        );

        let starts = paragraph_starts(&rt.state.doc.edit.text);
        caret_at(&mut rt, starts[1]);
        paste_now(&mut rt);

        let song = rt.state.doc.song.as_ref().expect("open");
        assert_eq!(song.lines[1].lyrics, " betaomega");
        assert_eq!(song.lines[1].chords, vec![Chord::new(1, "G")]);
        assert_eq!(
            song.lines[0].chords,
            vec![Chord::new(0, "C"), Chord::new(6, "G"), Chord::new(11, "D")],
            "the source line is untouched by a copy"
        );
    }

    #[test]
    fn multiline_paste_with_empty_lines_keeps_chord_rows_aligned() {
        let root = TempRoot::new("sheet-clip-empty-lines");
        let mut song = fixtures::empty_song();
        song.lines[0].lyrics = "alpha beta".to_string();
        song.lines[0].chords = vec![Chord::new(0, "C"), Chord::new(6, "G")];
        song.lines.push(Line::new(""));
        let mut third = Line::new("gamma delta");
        third.chords = vec![Chord::new(0, "D"), Chord::new(6, "A")];
        song.lines.push(third);
        song.lines.push(Line::new("omega"));
        let (mut rt, board) = clipboard_rt(&root, song);
        let starts = paragraph_starts(&rt.state.doc.edit.text);

        caret_at(&mut rt, starts[0]);
        select(&mut rt, starts[0], starts[2] + "gamma delta".len());
        cmd(&mut rt, 'c');
        assert_eq!(board_text(&board), "alpha beta\n\ngamma delta");

        let starts = paragraph_starts(&rt.state.doc.edit.text);
        caret_at(&mut rt, starts[3]);
        paste_now(&mut rt);

        let song = rt.state.doc.song.as_ref().expect("open");
        assert_eq!(song.lines.len(), 6);
        assert_eq!(song.lines[3].lyrics, "alpha beta");
        assert_eq!(
            song.lines[3].chords,
            vec![Chord::new(0, "C"), Chord::new(6, "G")]
        );
        assert_eq!(
            song.lines[4].lyrics, "",
            "the pasted empty line stays empty"
        );
        assert!(song.lines[4].chords.is_empty());
        assert_eq!(song.lines[5].lyrics, "gamma deltaomega");
        assert_eq!(
            song.lines[5].chords,
            vec![Chord::new(0, "D"), Chord::new(6, "A")],
            "chords attach below the empty row, not onto it"
        );
    }

    #[test]
    fn paste_across_a_section_boundary_preserves_marks_and_chords() {
        let root = TempRoot::new("sheet-clip-boundary");
        let mut song = fixtures::empty_song();
        song.lines[0].lyrics = "alpha beta".to_string();
        song.lines[0].chords = vec![Chord::new(0, "C"), Chord::new(6, "G")];
        let mut chorus_line = Line::marked(
            "gamma delta",
            SectionMark::new(uuid::Uuid::from_u128(0xd1), SectionKind::Chorus, "Chorus"),
        );
        chorus_line.chords = vec![Chord::new(0, "D"), Chord::new(6, "A")];
        chorus_line.id = uuid::Uuid::from_u128(0xd2);
        song.lines.push(chorus_line);
        song.lines.push(Line::new("omega"));
        let verse_id = song.lines[0].section.as_ref().expect("Verse mark").id;
        let chorus_id = song.lines[1].section.as_ref().expect("Chorus mark").id;
        let (mut rt, board) = clipboard_rt(&root, song);
        let starts = paragraph_starts(&rt.state.doc.edit.text);

        // Copy the Chorus line (its mark is not part of the shadow)…
        caret_at(&mut rt, starts[1]);
        select(&mut rt, starts[1], starts[1] + "gamma delta".len());
        cmd(&mut rt, 'c');
        assert_eq!(board_text(&board), "gamma delta");

        // …and paste it at the end of the Verse line, right before the boundary.
        let starts = paragraph_starts(&rt.state.doc.edit.text);
        caret_at(&mut rt, starts[1] - 1);
        paste_now(&mut rt);

        let song = rt.state.doc.song.as_ref().expect("open");
        assert_eq!(song.lines.len(), 3);
        assert_eq!(song.lines[0].lyrics, "alpha betagamma delta");
        assert_eq!(
            song.lines[0].chords,
            vec![
                Chord::new(0, "C"),
                Chord::new(6, "G"),
                Chord::new(10, "D"),
                Chord::new(16, "A"),
            ],
            "pasted chords shift by the Verse line's landing column"
        );
        assert_eq!(
            song.lines[1].lyrics, "gamma delta",
            "the source line is intact"
        );
        assert_eq!(
            song.lines[1].chords,
            vec![Chord::new(0, "D"), Chord::new(6, "A")]
        );

        let sections = song.sections();
        assert_eq!(sections.len(), 2, "no mark was carried or invented");
        assert_eq!(sections[0].id, verse_id);
        assert_eq!(sections[0].start, 0);
        assert_eq!(sections[0].lines.len(), 1);
        assert_eq!(
            sections[1].id, chorus_id,
            "the Chorus mark did not move to the paste"
        );
        assert_eq!(sections[1].start, 1);
        assert_eq!(
            sections[1].lines.len(),
            2,
            "the Chorus still owns gamma and omega"
        );
        assert_eq!(rt.state.doc.anchors.len(), 2);
        assert_eq!(rt.state.doc.anchors[1].line, 1);
    }

    #[test]
    fn copying_an_empty_marked_line_strips_the_display_anchor() {
        let root = TempRoot::new("sheet-clip-anchor");
        let mut song = fixtures::empty_song();
        song.lines.push(Line::new("omega"));
        let (mut rt, board) = clipboard_rt(&root, song);
        assert_eq!(rt.state.doc.edit.text, format!("{ANCHOR}\nomega"));

        caret_at(&mut rt, 0);
        select(&mut rt, 0, ANCHOR.len_utf8());
        cmd(&mut rt, 'c');

        let copied = board_text(&board);
        assert_eq!(copied, "", "the OS clipboard receives clean text");
        assert!(
            !copied.contains(ANCHOR),
            "no display anchor leaks: {copied:?}"
        );
        assert_eq!(
            rt.state.doc.clipboard,
            Some(LyricClipboard {
                text: String::new(),
                lines: vec![Vec::new()],
            })
        );

        // An empty shadow never hijacks a paste: the plain paste of "" at a collapsed caret
        // changes nothing. (Collapse first — pasting over the anchor selection itself would
        // replace the anchor, selection and all.)
        rt.state.doc.edit.set_caret(ANCHOR.len_utf8());
        rt.invalidate();
        rt.frame(0.0);
        paste_now(&mut rt);
        assert_eq!(rt.state.doc.edit.text, format!("{ANCHOR}\nomega"));
    }

    #[test]
    fn paste_over_a_multiline_selection_shifts_the_first_segment() {
        // Replacing a selection that spans a newline. The first
        // segment lands after the surviving "gamma " prefix (column 6), the last segment
        // absorbs the surviving "ega" suffix, and the replaced newline balances the pasted one
        // in the predicted line count.
        let root = TempRoot::new("sheet-clip-paste-over");
        let (mut rt, _board) = clipboard_rt(&root, two_chord_song());
        let starts = paragraph_starts(&rt.state.doc.edit.text);

        caret_at(&mut rt, starts[0]);
        select(&mut rt, starts[0], starts[1] + "gamma delta".len());
        cmd(&mut rt, 'c');

        let starts = paragraph_starts(&rt.state.doc.edit.text);
        caret_at(&mut rt, starts[1] + 6);
        select(&mut rt, starts[1] + 6, starts[2] + 2);
        paste_now(&mut rt);

        let song = rt.state.doc.song.as_ref().expect("open");
        assert_eq!(song.lines.len(), 3);
        assert_eq!(song.lines[1].lyrics, "gamma alpha beta");
        assert_eq!(
            song.lines[1].chords,
            vec![
                Chord::new(0, "D"),
                Chord::new(6, "A"),
                Chord::new(6, "C"),
                Chord::new(12, "G")
            ],
            "the surviving prefix keeps its chord; the chord at the paste point survives \
             there too, fanning with the pasted segment's C at the same offset"
        );
        assert_eq!(song.lines[2].lyrics, "gamma deltaega");
        assert_eq!(
            song.lines[2].chords,
            vec![Chord::new(0, "D"), Chord::new(6, "A")],
            "the last segment keeps its offsets before the surviving suffix"
        );
    }

    #[test]
    fn paste_is_one_undo_step_for_text_plus_chords() {
        // The paste is a single `TextEdit::paste`, so one Cmd+Z reverts the pasted text.
        // The chord-history snapshot recorded at the paste sync restores the pre-paste
        // chords with it, instead of the forward rebase leaving them spread at the paste
        // point. (This test covers the collapsed-caret insertion.)
        let root = TempRoot::new("sheet-clip-undo");
        let (mut rt, _board) = clipboard_rt(&root, two_chord_song());
        let starts = paragraph_starts(&rt.state.doc.edit.text);

        caret_at(&mut rt, starts[0]);
        select(&mut rt, starts[0], starts[0] + "alpha beta".len());
        cmd(&mut rt, 'c');

        let starts = paragraph_starts(&rt.state.doc.edit.text);
        caret_at(&mut rt, starts[2]);
        paste_now(&mut rt);
        let song = rt.state.doc.song.as_ref().expect("open");
        assert_eq!(song.lines[2].lyrics, "alpha betaomega");
        assert_eq!(
            song.lines[2].chords,
            vec![Chord::new(0, "C"), Chord::new(6, "G")]
        );

        cmd(&mut rt, 'z');
        assert_eq!(
            rt.state.doc.edit.text, "alpha beta\ngamma delta\nomega",
            "one undo reverts the pasted text"
        );
        let song = rt.state.doc.song.as_ref().expect("open");
        assert_eq!(song.lines.len(), 3);
        assert_eq!(song.lines[2].lyrics, "omega");
        assert_eq!(
            song.lines[2].chords,
            Vec::<Chord>::new(),
            "undo restores the pre-paste chords (none on this line): {:?}",
            song.lines[2].chords
        );
        assert_eq!(
            song.lines[0].chords,
            vec![Chord::new(0, "C"), Chord::new(6, "G")]
        );

        redo(&mut rt);
        let song = rt.state.doc.song.as_ref().expect("open");
        assert_eq!(song.lines[2].lyrics, "alpha betaomega");
        assert_eq!(
            song.lines[2].chords,
            [Chord::new(0, "C"), Chord::new(6, "G")]
        );
    }

    #[test]
    fn pasting_onto_identical_lyrics_is_an_undoable_chord_edit() {
        let root = TempRoot::new("sheet-paste-identical");
        let mut song = two_chord_song();
        song.lines[2].lyrics = song.lines[0].lyrics.clone();
        let (mut rt, _board) = clipboard_rt(&root, song);
        let starts = paragraph_starts(&rt.state.doc.edit.text);
        caret_at(&mut rt, starts[0]);
        select(&mut rt, starts[0], starts[0] + "alpha beta".len());
        cmd(&mut rt, 'c');
        caret_at(&mut rt, starts[2]);
        select(&mut rt, starts[2], starts[2] + "alpha beta".len());
        paste_now(&mut rt);
        let line = &rt.state.doc.song.as_ref().expect("open").lines[2];
        assert_eq!(line.chords, [Chord::new(0, "C"), Chord::new(6, "G")]);
        cmd(&mut rt, 'z');
        let line = &rt.state.doc.song.as_ref().expect("open").lines[2];
        assert!(line.chords.is_empty());
        assert_eq!(line.lyrics, "alpha beta");
    }

    // --- #80: full-line selection must not swallow the newline or drop chords ------

    /// Triple-click the first paragraph of the sheet through the real pointer path.
    fn triple_click_first_line(rt: &mut Runtime<AppState>) {
        let line = match rt.text_line("lyrics", 0) {
            Some(line) => line,
            None => panic!("the sheet field is laid out"),
        };
        let (x, y) = (line.rect[0] + 30.0, line.rect[1] + line.rect[3] * 0.5);
        for _ in 0..3 {
            rt.pointer_down(x, y);
            rt.pointer_up(x, y);
            rt.frame(0.0);
        }
        rt.frame(0.0);
    }

    #[test]
    fn triple_click_line_selection_excludes_the_newline_and_replaces_in_place() {
        let root = TempRoot::new("sheet-line80-triple");
        let mut rt = headless(&root, Some(two_chord_song()));
        let gamma_id = rt.state.doc.song.as_ref().expect("open").lines[1].id;

        triple_click_first_line(&mut rt);

        assert_eq!(
            rt.state.doc.edit.range(),
            (0, "alpha beta".len()),
            "paragraph selection stops before the trailing newline: {:?}",
            rt.state.doc.edit.selected()
        );
        type_text(&mut rt, "X");

        let song = rt.state.doc.song.as_ref().expect("open");
        assert_eq!(
            song.lines.len(),
            3,
            "typing must not merge the next line up"
        );
        assert_eq!(song.lines[0].lyrics, "X");
        assert_eq!(song.lines[1].lyrics, "gamma delta");
        assert_eq!(song.lines[1].id, gamma_id, "the next line is untouched");
        assert_eq!(
            song.lines[1].chords,
            vec![Chord::new(0, "D"), Chord::new(6, "A")]
        );
        assert_eq!(song.lines[2].lyrics, "omega");
    }

    #[test]
    fn cmd_shift_right_selects_only_the_line_text() {
        let root = TempRoot::new("sheet-line80-cmd-shift-right");
        let mut rt = headless(&root, Some(two_chord_song()));
        let starts = paragraph_starts(&rt.state.doc.edit.text);

        caret_at(&mut rt, starts[0]);
        press(
            &mut rt,
            Key::Right,
            Mods {
                cmd: true,
                shift: true,
                ..Mods::default()
            },
        );

        assert_eq!(
            rt.state.doc.edit.range(),
            (starts[0], starts[0] + "alpha beta".len()),
            "Cmd+Shift+Right stops at the line end without the newline: {:?}",
            rt.state.doc.edit.selected()
        );
        type_text(&mut rt, "X");

        let song = rt.state.doc.song.as_ref().expect("open");
        assert_eq!(song.lines.len(), 3, "no merge with the line below");
        assert_eq!(song.lines[0].lyrics, "X");
        assert_eq!(song.lines[1].lyrics, "gamma delta");
    }

    #[test]
    fn replacing_a_line_keeps_its_chords() {
        let root = TempRoot::new("sheet-line80-keep-own");
        let mut rt = headless(&root, Some(two_chord_song()));
        let starts = paragraph_starts(&rt.state.doc.edit.text);

        caret_at(&mut rt, starts[0]);
        select(&mut rt, starts[0], starts[0] + "alpha beta".len());
        type_text(&mut rt, "X");

        let song = rt.state.doc.song.as_ref().expect("open");
        assert_eq!(song.lines[0].lyrics, "X");
        assert_eq!(
            song.lines[0].chords,
            vec![Chord::new(0, "C"), Chord::new(0, "G")],
            "a one-character replacement has room for a shared anchor only"
        );
    }

    #[test]
    fn backspacing_a_line_empty_keeps_its_chords_bunched_at_zero() {
        // Clearing a line char by char (Backspace held at its end) is a sequence of pure
        // deletions: each chord slides to the deletion point instead of dying with its
        // character, so the emptied line keeps every chord bunched at offset 0.
        let root = TempRoot::new("sheet-clear-line-backspace");
        let mut rt = headless(&root, Some(two_chord_song()));
        let starts = paragraph_starts(&rt.state.doc.edit.text);

        caret_at(&mut rt, starts[0] + "alpha beta".len());
        for _ in 0.."alpha beta".len() {
            press(&mut rt, Key::Backspace, Mods::default());
        }

        let song = rt.state.doc.song.as_ref().expect("open");
        assert_eq!(song.lines[0].lyrics, "");
        assert_eq!(
            song.lines[0].chords,
            vec![Chord::new(0, "C"), Chord::new(0, "G")],
            "backspacing the line empty keeps its chords, bunched at the front"
        );
        assert_eq!(
            song.lines[1].chords,
            vec![Chord::new(0, "D"), Chord::new(6, "A")]
        );
        assert!(
            rt.find("chord-pill-0-1").is_some(),
            "the bunched chords still paint on the empty line"
        );
    }

    #[test]
    fn forward_deleting_a_line_empty_keeps_its_chords_bunched_at_zero() {
        // The mirror gesture: Delete (forward) held at the line's start.
        let root = TempRoot::new("sheet-clear-line-delete");
        let mut rt = headless(&root, Some(two_chord_song()));
        let starts = paragraph_starts(&rt.state.doc.edit.text);

        caret_at(&mut rt, starts[1]);
        for _ in 0.."gamma delta".len() {
            press(&mut rt, Key::Delete, Mods::default());
        }

        let song = rt.state.doc.song.as_ref().expect("open");
        assert_eq!(song.lines[1].lyrics, "");
        assert_eq!(
            song.lines[1].chords,
            vec![Chord::new(0, "D"), Chord::new(0, "A")],
            "forward-deleting the line empty keeps its chords, bunched at the front in \
             their original order (D first, A second, as placed)"
        );
        assert_eq!(
            song.lines[0].chords,
            vec![Chord::new(0, "C"), Chord::new(6, "G")]
        );
    }

    #[test]
    fn backspacing_a_line_empty_keeps_chord_order() {
        // Clearing a three-chord line char by char must not invert the chords: each
        // backspace clamps one chord toward the shrinking end, and falling backward past
        // its neighbour flipped C and D (D first, overlapping C) by the time the line
        // emptied. Displaced chords now stack at the deletion point in input order.
        let root = TempRoot::new("sheet-clear-line-order");
        let mut song = fixtures::empty_song();
        song.lines[0].lyrics = "If you got good news, I might hang up the phone".to_string();
        song.lines[0].chords = vec![Chord::new(7, "C"), Chord::new(37, "D"), Chord::new(42, "G")];
        song.lines.push(Line::new("omega"));
        let mut rt = headless(&root, Some(song));
        let starts = paragraph_starts(&rt.state.doc.edit.text);

        caret_at(
            &mut rt,
            starts[0] + "If you got good news, I might hang up the phone".len(),
        );
        for _ in 0.."If you got good news, I might hang up the phone".len() {
            press(&mut rt, Key::Backspace, Mods::default());
        }

        let song = rt.state.doc.song.as_ref().expect("open");
        assert_eq!(song.lines[0].lyrics, "");
        assert_eq!(
            song.lines[0].chords,
            vec![Chord::new(0, "C"), Chord::new(0, "D"), Chord::new(0, "G")],
            "the bunched chords keep their original order: C, then D, then G"
        );
    }

    #[test]
    fn deleting_chorded_words_spreads_their_chords_to_available_spots() {
        // Deleting "Mel" from "I Melody" pure-deletes the span its three chords sat on.
        // The rebase spreads them over the surviving "ody" letters (2, 3, 4), but pills on
        // neighbouring glyphs would touch, so collision resolution after the sync shifts
        // the middle A forward onto B's offset (4), where the lane fans them apart — no
        // two painted pills overlap.
        let root = TempRoot::new("sheet-delete-spread-chords");
        let mut song = fixtures::empty_song();
        song.lines[0].lyrics = "I Melody".to_string();
        song.lines[0].chords = vec![Chord::new(2, "A"), Chord::new(3, "A"), Chord::new(4, "B")];
        song.lines.push(Line::new("omega"));
        let mut rt = headless(&root, Some(song));
        let starts = paragraph_starts(&rt.state.doc.edit.text);

        caret_at(&mut rt, starts[0]);
        select(&mut rt, starts[0] + 2, starts[0] + 5);
        press(&mut rt, Key::Backspace, Mods::default());

        let song = rt.state.doc.song.as_ref().expect("open");
        assert_eq!(song.lines[0].lyrics, "I ody");
        assert_eq!(
            song.lines[0].chords,
            vec![Chord::new(2, "A"), Chord::new(4, "A"), Chord::new(4, "B")],
            "the middle chord shifts forward onto B's offset so no pills touch"
        );
    }

    #[test]
    fn deleting_between_chords_shifts_the_later_chord_off_its_neighbour() {
        // Deleting the characters between C and J brings J onto the glyph beside C, where
        // their pills would touch. Collision resolution after the sync shifts J forward
        // to the nearest spot whose pill clears C's.
        let root = TempRoot::new("sheet-delete-between-chords");
        let mut song = fixtures::empty_song();
        song.lines[0].lyrics = "abcdefghij".to_string();
        song.lines[0].chords = vec![Chord::new(0, "C"), Chord::new(9, "J")];
        song.lines.push(Line::new("omega"));
        let mut rt = headless(&root, Some(song));
        let starts = paragraph_starts(&rt.state.doc.edit.text);

        caret_at(&mut rt, starts[0] + 1);
        select(&mut rt, starts[0] + 1, starts[0] + 9);
        press(&mut rt, Key::Backspace, Mods::default());
        rt.frame(0.0);

        let song = rt.state.doc.song.as_ref().expect("open");
        assert_eq!(song.lines[0].lyrics, "aj");
        let chords = &song.lines[0].chords;
        assert_eq!(chords[0], Chord::new(0, "C"), "the earlier chord stays put");
        assert!(
            chords[1].at > 1,
            "the later chord shifted forward off its neighbour: {chords:?}"
        );
        let first = rt.presented("chord-pill-0-0").expect("first pill").0;
        let second = rt.presented("chord-pill-0-1").expect("second pill").0;
        assert!(
            second[0] >= first[0] + first[2],
            "the painted pills no longer overlap: {first:?} vs {second:?}"
        );
    }

    #[test]
    fn load_shifts_chords_that_would_touch() {
        // A loaded song may carry chords on neighbouring glyphs (migration, older data).
        // land_load resolves them once, before the document and its chord history seed.
        let root = TempRoot::new("sheet-load-collision");
        let mut song = fixtures::empty_song();
        song.lines[0].lyrics = "abcdefghij".to_string();
        song.lines[0].chords = vec![Chord::new(0, "C"), Chord::new(1, "J")];
        song.lines.push(Line::new("omega"));
        let id = song.id;
        let mut s = AppState::default();
        s.doc.store = Some(Store::with_root(root.path()));
        s.doc.load_attempt = 1;
        s.doc.pending_song = Some(id);
        let mut tx = Tx::default();

        assert!(land_load(&mut s, &mut tx, 1, id, 0, Ok(song)));

        let song = s.doc.song.as_ref().expect("landed");
        assert_eq!(song.lines[0].chords[0], Chord::new(0, "C"));
        assert!(
            song.lines[0].chords[1].at > 1,
            "the loaded neighbour chord shifted forward: {:?}",
            song.lines[0].chords
        );
    }

    #[test]
    fn editing_a_marked_line_typed_from_empty_rebases_in_lyric_coordinates() {
        // A section's first line that starts empty carries a display-only anchor in the
        // editor text. Rebasing against that display string (3 anchor bytes) against
        // lyric-relative chord offsets drifted chords at offset >= 3 by the anchor
        // length: deleting 'a' pushed the chord on 'd' to the append slot instead of 'd'.
        let root = TempRoot::new("sheet-anchor-rebase");
        let mut rt = headless(&root, Some(fixtures::empty_song()));
        let starts = paragraph_starts(&rt.state.doc.edit.text);
        caret_at(&mut rt, starts[0] + ANCHOR.len_utf8());
        type_text(&mut rt, "abcd");
        rt.update(|s, _tx| {
            assert!(crate::ui::chords::set_chord(s, 0, 3, "G"), "chord on 'd'");
        });
        rt.frame(0.0);

        caret_at(&mut rt, starts[0] + ANCHOR.len_utf8());
        press(&mut rt, Key::Delete, Mods::default());

        let song = rt.state.doc.song.as_ref().expect("open");
        assert_eq!(song.lines[0].lyrics, "bcd");
        assert_eq!(
            song.lines[0].chords,
            vec![Chord::new(2, "G")],
            "the chord rides 'd' after the deletion before it"
        );
    }

    #[test]
    fn backspacing_a_repeated_character_anchors_at_the_caret() {
        // The text diff alone cannot tell which 'a' was deleted; the caret can. Deleting
        // the 2nd of four chorded 'a's displaces only B (to the append slot, every other
        // spot taken) — C and D ride their characters left instead of D teleporting.
        let root = TempRoot::new("sheet-repeat-anchor");
        let mut song = fixtures::empty_song();
        song.lines[0].lyrics = "aaaa".to_string();
        song.lines[0].chords = vec![
            Chord::new(0, "A"),
            Chord::new(1, "B"),
            Chord::new(2, "C"),
            Chord::new(3, "D"),
        ];
        song.lines.push(Line::new("omega"));
        let mut rt = headless(&root, Some(song));

        caret_at(&mut rt, 2);
        press(&mut rt, Key::Backspace, Mods::default());

        let song = rt.state.doc.song.as_ref().expect("open");
        assert_eq!(song.lines[0].lyrics, "aaa");
        // C shifts clear of A, then D and B join C's fan: the remaining
        // glyphs cannot fit another anchor without overlap.
        assert_eq!(
            song.lines[0].chords,
            vec![
                Chord::new(0, "A"),
                Chord::new(2, "C"),
                Chord::new(2, "D"),
                Chord::new(2, "B")
            ]
        );
    }

    #[test]
    fn deleting_the_first_of_two_identical_lines_keeps_the_survivors_chords() {
        // Identical neighbour lines are indistinguishable to the paragraph diff; the
        // caret paragraph (0 after the deletion) anchors the deleted span at line 0,
        // so the surviving second line keeps its own object and chords.
        let mut song = fixtures::empty_song();
        song.lines[0].lyrics = "same".to_string();
        song.lines[0].chords = vec![Chord::new(0, "C")];
        let mut second = Line::new("same");
        second.chords = vec![Chord::new(0, "G")];
        let survivor_id = second.id;
        song.lines.push(second);
        song.lines.push(Line::new("omega"));
        let (old, _) = build_text(&song);

        apply_text(
            &mut song,
            &old,
            "same\nomega",
            TextChange {
                caret: Some((0, 0)),
                ..TextChange::default()
            },
        );

        assert_eq!(song.lines.len(), 2);
        assert_eq!(
            song.lines[0].id, survivor_id,
            "the second line object survives"
        );
        assert_eq!(song.lines[0].chords, vec![Chord::new(0, "G")]);
    }

    #[test]
    fn undo_and_redo_restore_chords_to_their_original_locations() {
        // Deleting a chorded line bunches its chords on the empty line (both `A`s survive:
        // distinct original offsets are not duplicates). Undo must restore the exact
        // original lyric/chord state, and redo must reapply the deletion state — the
        // chord-history snapshot keyed by synced text makes both exact.
        let root = TempRoot::new("sheet-undo-chords");
        let mut song = fixtures::empty_song();
        song.lines[0].lyrics = "I hear a songbird's mel-ody".to_string();
        song.lines[0].chords = vec![Chord::new(2, "A"), Chord::new(21, "B"), Chord::new(25, "A")];
        song.lines.push(Line::new("omega"));
        let mut rt = headless(&root, Some(song));

        triple_click_first_line(&mut rt);
        press(&mut rt, Key::Backspace, Mods::default());
        let song = rt.state.doc.song.as_ref().expect("open");
        assert_eq!(song.lines[0].lyrics, "");
        let stack = vec![
            Chord::new(0, "A"),
            Chord::new(0, "B"),
            Chord {
                repeated: true,
                ..Chord::new(0, "A")
            },
        ];
        assert_eq!(
            song.lines[0].chords, stack,
            "all three chords survive the deletion, bunched at 0"
        );

        cmd(&mut rt, 'z');
        let song = rt.state.doc.song.as_ref().expect("open");
        assert_eq!(song.lines[0].lyrics, "I hear a songbird's mel-ody");
        assert_eq!(
            song.lines[0].chords,
            vec![Chord::new(2, "A"), Chord::new(21, "B"), Chord::new(25, "A")],
            "undo restores every chord to its original location"
        );

        press(
            &mut rt,
            Key::Command('z'),
            Mods {
                cmd: true,
                shift: true,
                ..Mods::default()
            },
        );
        let song = rt.state.doc.song.as_ref().expect("open");
        assert_eq!(song.lines[0].lyrics, "", "redo reapplies the deletion");
        assert_eq!(
            song.lines[0].chords, stack,
            "redo restores the bunched state exactly"
        );
    }

    #[test]
    fn adding_a_newline_where_a_line_was_deleted_does_not_restore_its_chords() {
        // Empty a chorded line (its chords bunch at 0), delete the empty line, then
        // press Return at the end of the line above, recreating a fresh empty line at
        // the same spot. The recreated text matches the recorded emptied state, but this
        // is a new edit, not an undo — the deleted line's chords must not come back.
        let root = TempRoot::new("sheet-return-after-delete");
        let mut song = fixtures::empty_song();
        song.lines[0].lyrics = "If you turn back now, I might call out your name".to_string();
        song.lines[0].chords = vec![
            Chord::new(7, "G"),
            Chord::new(37, "Em"),
            Chord::new(52, "Am"),
        ];
        let mut second = Line::new("If you turn back now, I might just turn away");
        second.chords = vec![Chord::new(7, "C"), Chord::new(37, "D"), Chord::new(47, "G")];
        let mut dup = Line::new("If you turn back now, I might call out your name");
        dup.chords = vec![
            Chord::new(7, "G"),
            Chord::new(37, "Em"),
            Chord::new(52, "Am"),
        ];
        let mut fourth = Line::new("If you got good news, I might hang up the phone");
        fourth.chords = vec![Chord::new(7, "C"), Chord::new(37, "D"), Chord::new(49, "G")];
        song.lines.push(second);
        song.lines.push(dup);
        song.lines.push(fourth);
        let mut rt = headless(&root, Some(song));

        // Empty the duplicate line's text, then delete the empty line itself.
        let starts = paragraph_starts(&rt.state.doc.edit.text);
        caret_at(&mut rt, starts[2]);
        select(
            &mut rt,
            starts[2],
            starts[2] + "If you turn back now, I might call out your name".len(),
        );
        press(&mut rt, Key::Backspace, Mods::default());
        let starts = paragraph_starts(&rt.state.doc.edit.text);
        select(&mut rt, starts[2], starts[3]);
        press(&mut rt, Key::Backspace, Mods::default());
        let song = rt.state.doc.song.as_ref().expect("open");
        assert_eq!(song.lines.len(), 3, "the empty line itself is deleted");

        // Return at the end of the line above recreates a fresh empty line there.
        let starts = paragraph_starts(&rt.state.doc.edit.text);
        caret_at(
            &mut rt,
            starts[1] + "If you turn back now, I might just turn away".len(),
        );
        press(&mut rt, Key::Enter, Mods::default());

        let song = rt.state.doc.song.as_ref().expect("open");
        assert_eq!(song.lines.len(), 4);
        assert_eq!(
            song.lines[2].lyrics, "",
            "a fresh empty line sits where the deleted one was"
        );
        assert!(
            song.lines[2].chords.is_empty(),
            "the deleted line's chords are not restored by a fresh newline: {:?}",
            song.lines[2].chords
        );
        assert_eq!(
            song.lines[3].chords,
            vec![Chord::new(7, "C"), Chord::new(37, "D"), Chord::new(49, "G")],
            "the following line keeps its own chords"
        );
    }

    #[test]
    fn replacing_a_line_keeps_the_next_lines_chords() {
        let root = TempRoot::new("sheet-line80-keep-next");
        let mut rt = headless(&root, Some(two_chord_song()));
        let before = rt.state.doc.song.as_ref().expect("open").lines.clone();

        let starts = paragraph_starts(&rt.state.doc.edit.text);
        caret_at(&mut rt, starts[0]);
        select(&mut rt, starts[0], starts[0] + "alpha beta".len());
        type_text(&mut rt, "X");

        let song = rt.state.doc.song.as_ref().expect("open");
        assert_eq!(song.lines.len(), 3);
        assert_eq!(song.lines[1].id, before[1].id, "the next line keeps its id");
        assert_eq!(
            song.lines[1].section, before[1].section,
            "the next line keeps its section ownership"
        );
        assert_eq!(
            song.lines[1].chords,
            vec![Chord::new(0, "D"), Chord::new(6, "A")]
        );
        assert_eq!(song.lines[1].lyrics, "gamma delta");
        assert!(
            song.lines[0].section.is_some(),
            "the replaced line keeps its own mark"
        );
    }

    #[test]
    fn backspace_join_keeps_both_lines_chords() {
        let root = TempRoot::new("sheet-line80-join-backspace");
        let mut rt = headless(&root, Some(two_chord_song()));
        let starts = paragraph_starts(&rt.state.doc.edit.text);

        caret_at(&mut rt, starts[1]);
        press(&mut rt, Key::Backspace, Mods::default());

        let song = rt.state.doc.song.as_ref().expect("open");
        assert_eq!(song.lines.len(), 2);
        assert_eq!(song.lines[0].lyrics, "alpha betagamma delta");
        assert_eq!(
            song.lines[0].chords,
            vec![
                Chord::new(0, "C"),
                Chord::new(6, "G"),
                Chord::new(10, "D"),
                Chord::new(16, "A"),
            ],
            "the lower line's chords shift onto the merged line"
        );
        assert_eq!(song.lines[1].lyrics, "omega");
    }

    #[test]
    fn delete_join_keeps_both_lines_chords() {
        let root = TempRoot::new("sheet-line80-join-delete");
        let mut rt = headless(&root, Some(two_chord_song()));
        let starts = paragraph_starts(&rt.state.doc.edit.text);

        caret_at(&mut rt, starts[1] - 1);
        press(&mut rt, Key::Delete, Mods::default());

        let song = rt.state.doc.song.as_ref().expect("open");
        assert_eq!(song.lines.len(), 2);
        assert_eq!(song.lines[0].lyrics, "alpha betagamma delta");
        assert_eq!(
            song.lines[0].chords,
            vec![
                Chord::new(0, "C"),
                Chord::new(6, "G"),
                Chord::new(10, "D"),
                Chord::new(16, "A"),
            ],
            "the lower line's chords shift onto the merged line"
        );
        assert_eq!(song.lines[1].lyrics, "omega");
    }

    #[test]
    fn normalize_line_selection_leaves_multi_paragraph_and_last_line_selections_alone() {
        let mut s = AppState::default();
        s.doc.open(two_chord_song());
        // "alpha beta\ngamma delta\nomega": a two-paragraph range keeps its newline.
        s.doc.edit.set_selection(0, 23);
        normalize_line_selection(&mut s);
        assert_eq!(
            s.doc.edit.range(),
            (0, 23),
            "multi-paragraph selections are untouched"
        );
        // The last line has no trailing newline to give back.
        s.doc.edit.set_selection(23, 28);
        normalize_line_selection(&mut s);
        assert_eq!(s.doc.edit.range(), (23, 28));
        // A selection ending mid-line is not a paragraph selection.
        s.doc.edit.set_selection(0, 5);
        normalize_line_selection(&mut s);
        assert_eq!(s.doc.edit.range(), (0, 5));
    }

    #[test]
    fn normalize_line_selection_collapses_an_empty_line_to_a_caret() {
        let mut song = fixtures::empty_song();
        song.lines[0].lyrics = "alpha".to_string();
        song.lines.push(Line::new(""));
        song.lines.push(Line::new("omega"));
        let mut s = AppState::default();
        s.doc.open(song);
        assert_eq!(s.doc.edit.text, "alpha\n\nomega");
        // The empty paragraph is bytes 6..7 (its newline); selecting it exactly shrinks
        // to a caret at the line start instead of selecting the break.
        s.doc.edit.set_selection(6, 7);
        normalize_line_selection(&mut s);
        assert_eq!(s.doc.edit.range(), (6, 6));
    }

    #[test]
    fn partial_replace_keeps_the_chord_at_the_span_start() {
        // Replacing one character is not a whole-line replacement, but the chord at the
        // span's first byte stays anchored there (now on `X`) instead of silently dying —
        // survival used to depend on the replacement's first character matching the old
        // one. The chord after it is untouched.
        let root = TempRoot::new("sheet-line80-partial");
        let mut rt = headless(&root, Some(two_chord_song()));

        caret_at(&mut rt, 0);
        select(&mut rt, 0, 1);
        type_text(&mut rt, "X");

        let song = rt.state.doc.song.as_ref().expect("open");
        assert_eq!(song.lines[0].lyrics, "Xlpha beta");
        assert_eq!(
            song.lines[0].chords,
            vec![Chord::new(0, "C"), Chord::new(6, "G")],
            "C stays at the span start, now on `X`; G survives in place"
        );
        assert_eq!(
            song.lines[1].chords,
            vec![Chord::new(0, "D"), Chord::new(6, "A")]
        );
    }

    #[test]
    fn replacing_a_selection_keeps_the_chord_at_its_start() {
        // The reported case: selecting "turn back now" and typing "got good news" over it
        // silently removed the C pinned at the selection's first byte, because the
        // replacement's first character ('g') differed from the old one ('t') and the
        // rebase prefix stopped exactly at the chord. C now stays anchored at offset 7.
        let root = TempRoot::new("sheet-replace-keeps-start-chord");
        let mut song = fixtures::empty_song();
        song.lines[0].lyrics = "If you turn back now, I might just turn away".to_string();
        song.lines[0].chords = vec![Chord::new(7, "C"), Chord::new(24, "D"), Chord::new(40, "G")];
        song.lines.push(Line::new("omega"));
        let mut rt = headless(&root, Some(song));
        let starts = paragraph_starts(&rt.state.doc.edit.text);

        caret_at(&mut rt, starts[0] + 7);
        select(&mut rt, starts[0] + 7, starts[0] + 20);
        type_text(&mut rt, "got good news");

        let song = rt.state.doc.song.as_ref().expect("open");
        assert_eq!(
            song.lines[0].lyrics,
            "If you got good news, I might just turn away"
        );
        assert_eq!(
            song.lines[0].chords,
            vec![Chord::new(7, "C"), Chord::new(24, "D"), Chord::new(40, "G")],
            "C survives at the replacement's first byte; D and G are unmoved (same length)"
        );
    }

    #[test]
    fn replacing_a_selection_stacks_its_inner_chords_on_the_first_replacement_character() {
        // G sits strictly inside the replaced selection (not on its first byte): it used
        // to die with the span even after the span-start fix. It now moves to the first
        // character of the replacement text and anchors there; Em/Am after the span stay.
        let root = TempRoot::new("sheet-replace-stacks-inner-chords");
        let mut song = fixtures::empty_song();
        song.lines[0].lyrics = "If you turn back now, I might carry you home".to_string();
        song.lines[0].chords = vec![
            Chord::new(9, "G"),
            Chord::new(24, "Em"),
            Chord::new(40, "Am"),
        ];
        song.lines.push(Line::new("omega"));
        let mut rt = headless(&root, Some(song));
        let starts = paragraph_starts(&rt.state.doc.edit.text);

        caret_at(&mut rt, starts[0] + 7);
        select(&mut rt, starts[0] + 7, starts[0] + 20);
        type_text(&mut rt, "got good news");

        let song = rt.state.doc.song.as_ref().expect("open");
        assert_eq!(
            song.lines[0].lyrics,
            "If you got good news, I might carry you home"
        );
        assert_eq!(
            song.lines[0].chords,
            vec![
                Chord::new(7, "G"),
                Chord::new(24, "Em"),
                Chord::new(40, "Am")
            ],
            "G moves to the replacement's first character; later chords unmoved"
        );
    }

    #[test]
    fn repeated_chords_survive_replacement_typing_history_and_reopen() {
        let root = TempRoot::new("sheet-repeated-replacement");
        let store = songs_root(&root);
        let mut song = fixtures::empty_song();
        song.lines[0].lyrics = "If you got good news, I might carry you home".to_owned();
        song.lines[0].chords = vec![
            Chord::new(7, "G"),
            Chord::new(11, "G"),
            Chord::new(16, "G"),
            Chord::new(29, "Em"),
            Chord::new(39, "Am"),
        ];
        let id = song.id;
        let original = song.lines[0].chords.clone();
        ok(store.create(&song));
        let mut rt = headless(&root, None);
        load_and_wait(&mut rt, id);
        caret_at(&mut rt, 7);
        select(&mut rt, 7, 20);

        for key in ["t", "u", "r", "n", " back now"] {
            type_text(&mut rt, key);
            let line = &rt.state.doc.song.as_ref().expect("open").lines[0];
            assert_eq!(line.chords.len(), original.len(), "after typing {key:?}");
            assert!(
                line.chords[..3]
                    .iter()
                    .all(|chord| chord.at == 7 && chord.name == "G")
            );
            let pills: Vec<_> = (0..5)
                .map(|i| {
                    rt.presented(&format!("chord-pill-0-{i}"))
                        .expect("painted pill")
                        .0
                })
                .collect();
            assert!(
                pills
                    .windows(2)
                    .all(|pair| pair[1][0] >= pair[0][0] + pair[0][2])
            );
        }

        let line = &rt.state.doc.song.as_ref().expect("open").lines[0];
        assert_eq!(line.lyrics, "If you turn back now, I might carry you home");
        let edited = line.chords.clone();
        for _ in 0..rt.state.doc.edit.history_len().0 {
            cmd(&mut rt, 'z');
        }
        assert_eq!(
            rt.state.doc.song.as_ref().expect("open").lines[0].chords,
            original
        );
        for _ in 0..rt.state.doc.edit.history_len().1 {
            redo(&mut rt);
        }
        assert_eq!(
            rt.state.doc.song.as_ref().expect("open").lines[0].chords,
            edited
        );

        with_tx(&mut rt, save::flush);
        assert!(wait_for(&mut rt, "the edit to save", |s| s.doc.writes > 0));
        let mut reopened = headless(&root, None);
        load_and_wait(&mut reopened, id);
        assert_eq!(
            reopened.state.doc.song.as_ref().expect("reopened").lines[0].chords,
            edited
        );
    }

    // --- #83: multiple distinct chords at one offset ---------------------------

    #[test]
    fn whole_line_replacement_with_empty_text_preserves_three_chords_at_zero() {
        // The #83 repro: empty a chorded line's lyrics through the #80 whole-line
        // replacement. Every offset clamps to 0, and all three distinct chords survive
        // in their original order instead of collapsing to the last one.
        let mut song = three_chords_at_zero_song();
        let (old, _) = build_text(&song);
        apply_text(&mut song, &old, "\nomega", TextChange::default());

        assert_eq!(song.lines.len(), 2);
        assert_eq!(song.lines[0].lyrics, "");
        assert_eq!(
            song.lines[0].chords,
            vec![Chord::new(0, "C"), Chord::new(0, "G"), Chord::new(0, "Am")],
            "all three distinct chords clamp to offset 0 and survive"
        );
        assert_eq!(song.lines[1].lyrics, "omega");
        assert!(song.lines[1].chords.is_empty());
    }

    #[test]
    fn three_chords_at_one_offset_survive_save_and_load_as_schema_v3() {
        let root = TempRoot::new("sheet-83-save-load");
        let store = songs_root(&root);
        let song = three_chords_at_zero_song();
        let id = song.id;
        ok(store.create(&song));

        let mut rt = headless(&root, None);
        load_and_wait(&mut rt, id);
        let (schema, loaded_chords) = {
            let loaded = rt.state.doc.song.as_ref().expect("open");
            (loaded.schema, loaded.lines[0].chords.clone())
        };
        assert_eq!(schema, 3, "the schema stays v3");
        assert_eq!(
            loaded_chords,
            vec![Chord::new(0, "C"), Chord::new(0, "G"), Chord::new(0, "Am")],
            "loading preserves the same-offset cluster"
        );

        // A clean loaded document is not dirty, so flush alone writes nothing: use the
        // blocking lifecycle flush, which always writes the open song.
        let handle = match rt.state.handle.clone() {
            Some(handle) => handle,
            None => panic!("the headless app has a handle"),
        };
        handle.update(|s, _tx| save::flush_blocking(s));
        rt.frame(0.0);
        assert_eq!(rt.state.doc.writes, 1, "the blocking flush wrote once");
        let saved = read_song(&store, id);
        assert_eq!(saved.lines[0].chords, loaded_chords);

        // The on-disk shape is still plain `chords: [{at, name}, …]` under schema 3.
        let path = store.song_file(id);
        let raw = std::fs::read_to_string(&path).expect("the saved song is readable");
        assert!(raw.contains("\"schema\":3"), "schema v3 on disk: {raw}");
        assert_eq!(
            raw.matches("\"at\":0").count(),
            3,
            "three chord entries at offset 0 on disk: {raw}"
        );
    }

    #[test]
    fn copy_then_paste_carries_repeated_chords_at_one_offset() {
        let root = TempRoot::new("sheet-clip-83-cluster");
        let mut song = three_chords_at_zero_song();
        let mut cluster = vec![Chord::new(0, "G"); 3];
        mark_repeated(&mut cluster);
        song.lines[0].chords.clone_from(&cluster);
        let (mut rt, board) = clipboard_rt(&root, song);
        let starts = paragraph_starts(&rt.state.doc.edit.text);

        caret_at(&mut rt, starts[0]);
        select(&mut rt, starts[0], starts[0] + "alpha beta".len());
        cmd(&mut rt, 'c');

        assert_eq!(board_text(&board), "alpha beta");
        assert_eq!(
            rt.state.doc.clipboard,
            Some(LyricClipboard {
                text: "alpha beta".to_string(),
                lines: vec![cluster.clone()],
            }),
            "the shadow carries all three same-offset chords"
        );

        let starts = paragraph_starts(&rt.state.doc.edit.text);
        caret_at(&mut rt, starts[1]);
        paste_now(&mut rt);

        let song = rt.state.doc.song.as_ref().expect("open");
        assert_eq!(song.lines.len(), 2);
        assert_eq!(
            song.lines[0].chords, cluster,
            "the source line is untouched by the copy"
        );
        assert_eq!(song.lines[1].lyrics, "alpha betaomega");
        assert_eq!(
            song.lines[1].chords, cluster,
            "the paste reattaches all three chords at offset 0"
        );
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
