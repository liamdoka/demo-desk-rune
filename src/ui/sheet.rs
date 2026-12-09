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
//! **Scale.** Edits diff the paragraph list against the flat `Song::lines`, then touch only the
//! changed lines. A Backspace/Delete that would join across a section boundary is refused
//! ([`guard_section_boundary`]), so a join never has to guess which section owns the merged line.

use std::ops::ControlFlow;

use rune::{
    Cx, El, Key, KeyEvent, LiveRegion, ScrollSpec, TextEdit, Tx, col, el, task, text_input,
};
use rune_kit::Kit;

use crate::app::{AppError, AppState, ErrorKind, Selection};
use crate::copy;
use crate::domain::{
    Chord, Line, LineId, SectionId, SectionKind, SectionMark, Song, SongId, rebase_chords,
};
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
    apply_text(song, text, &next);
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
fn paragraph_starts(text: &str) -> Vec<usize> {
    let mut starts = Vec::new();
    let mut at = 0usize;
    for line in text.split('\n') {
        starts.push(at);
        at += line.len() + 1;
    }
    starts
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

/// Rebase `song.lines` from `old` text onto `next` text: one flat reconciliation over the
/// paragraph diff. Untouched prefix/suffix lines keep their `Line` objects (ids, marks,
/// chords); the changed middle clones old lines positionally and rebases their chords, lines
/// created by a split take a fresh id and no mark, and a join keeps the first line's mark.
/// The old first line's mark is preserved on the new first line when the edit replaces line 0,
/// so a select-all paste cannot silently drop the document's first section.
fn apply_text(song: &mut Song, old: &str, next: &str) {
    let old_lines: Vec<&str> = old.split('\n').collect();
    let next_lines: Vec<&str> = next.split('\n').collect();
    let old_first_mark = song.lines.first().and_then(|line| line.section.clone());

    if song.lines.len() == old_lines.len() {
        let prefix = common_prefix(&old_lines, &next_lines);
        let suffix = common_suffix(&old_lines, &next_lines, prefix);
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
            let mut line = old_line.clone();
            line.chords = rebase_chords(previous, text, &line.chords);
            line.lyrics = lyric(text);
            replacement.push(line);
            old_index += 1;
            next_index += 1;
        }
        song.lines.splice(prefix..old_end, replacement);
        apply_first_mark(song, old_first_mark);
        return;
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
                line.chords = rebase_chords(previous, text, &line.chords);
                line.lyrics = lyric(text);
                new_lines.push(line);
            }
            None => new_lines.push(fresh_line(text)),
        }
    }

    song.lines = new_lines;
    apply_first_mark(song, old_first_mark);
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
/// editor but never for a chord offset. Both halves are re-normalised, so the one-chord-per-
/// character rule (and its last-wins tie-break) holds across the move.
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
        .map(|chord| Chord::new(chord.at.saturating_sub(caret as u32), chord.name))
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
        .on_input_key(guard_section_boundary)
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
            "empty lines are preserved (D2), not dropped like the Swift codec"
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
        // glyph, so the keyed section highlight has no rect — the rule and flag fall back to the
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
        apply_text(&mut song, &old, "brand new first line");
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
        assert!(
            song.lines[0].chords.is_empty(),
            "replaced text drops its chords"
        );

        // Deleting the whole first line: the Verse mark transfers to the line that now
        // leads the document, and the later marks are untouched.
        let mut song = fixtures::small_song();
        let (old, _) = build_text(&song);
        let mut paragraphs = old.split('\n');
        let _ = paragraphs.next();
        let next = paragraphs.collect::<Vec<_>>().join("\n");
        apply_text(&mut song, &old, &next);
        assert_eq!(song.lines[0].lyrics, "covered in silver,");
        assert_eq!(
            song.lines[0].section.as_ref().expect("mark transferred").id,
            verse_id
        );
        assert_eq!(song.sections().len(), 4);
        assert_eq!(song.sections()[1].title, "Pre-Chorus");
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
