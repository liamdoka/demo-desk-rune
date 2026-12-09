//! Song details, notes and the section editor. U13 owns the views.
//!
//! The popovers are built here and mounted by [`crate::ui::overlays`] (see [`details_body`] and
//! [`section_body`]); the typed helpers below are the state transitions the bodies call.
//!
//! Product rules (Swift `SongDetailsEditor` / `SectionEditor`):
//! - Facts save on change, notes ride the sheet's save path.
//! - A blank song name commits as `Untitled Song`; a blank section title cannot be saved.
//! - A new section's title follows the type until the user edits the title themselves.
//! - The last section can never be deleted (the domain refuses it; the UI hides Delete).

use rune::{Color, El, ScrollSpec, TextEdit, TextStyle, Tx, col, el, row, text};
use rune_kit::headless;
use rune_kit::{Button, ButtonVariant, ControlSize, Field, Kit, Switch, TextInput};

use crate::app::{AppState, Selection};
use crate::domain::{self, Section, SectionKind, Song};
use crate::theme::{self, type_};
use crate::ui::overlays::OverlayKey;

/// Keys the shipped picker lists, in its order.
pub const KEYS: [&str; 12] = [
    "C", "C#", "D", "Eb", "E", "F", "F#", "G", "Ab", "A", "Bb", "B",
];

/// Meters the shipped picker lists, in its order.
pub const METERS: [&str; 5] = ["4/4", "3/4", "6/8", "12/8", "2/4"];

/// Tempo bounds (shipped `Stepper(in: 40...240)`).
pub const BPM_MIN: u16 = 40;
pub const BPM_MAX: u16 = 240;

/// Capo bounds (shipped `Stepper(in: 0...12)`).
pub const CAPO_MIN: u8 = 0;
pub const CAPO_MAX: u8 = 12;

/// The note editor's type: plain 11 pt, line height 15.
const NOTES_TYPE: TextStyle = TextStyle::new(11.0, 400.0).lh(15.0);
/// `NotesTextEditor` frame height.
const NOTES_H: f32 = 96.0;
/// The popover surface widths (Swift `.frame(width: 360 / 440)`, padding 20).
///
/// The surface pins these, not the body: a fixed-width child can never widen a `max_w` parent,
/// so a body that spelled out 360 inside the kit's 320 clamp overflowed its own border (#23).
/// [`OverlayKey::pinned_surface`](crate::ui::overlays::OverlayKey::pinned_surface) hands them to
/// `Popover::width`/`padding`; the bodies below stay `w_full`.
pub const DETAILS_W: f32 = 360.0;
pub const SECTION_W: f32 = 440.0;
pub const POPOVER_PAD: f32 = 20.0;
/// The facts grid's cell width (Swift `cell` `.frame(width: 150)`).
const FACT_CELL_W: f32 = 150.0;

/// The draft the section editor is editing.
#[derive(Default)]
pub struct SectionDraft {
    /// `Some` when editing an existing section; `None` when adding one.
    pub section: Option<uuid::Uuid>,
    pub kind: SectionKind,
    pub title: TextEdit,
    /// True once the user has typed in the title; from then on the type no longer renames it.
    pub title_edited: bool,
}

/// Everything the details/section surfaces hold between frames.
///
/// `DetailsUi` is the only `AppState` field U13 owns. Defaults are empty: [`sync`] seeds the
/// editors from the loaded document whenever the popover opens (or a scene sets one up).
#[derive(Default)]
pub struct DetailsUi {
    /// Whether the details popover is showing (mirrors the overlay key for scenes).
    pub open: bool,
    pub name: TextEdit,
    pub notes: TextEdit,
    pub bpm: TextEdit,
    pub capo: TextEdit,
    pub selected_key: Option<String>,
    pub selected_meter: Option<String>,
    /// The song the editors were seeded from; a different document reseeds on next open.
    pub synced_song: Option<uuid::Uuid>,
    pub section: SectionDraft,
    /// Section awaiting confirmation in `ConfirmDeleteSection`.
    pub pending_delete: Option<uuid::Uuid>,
}

// ---------------------------------------------------------------------------------------------
// State transitions
// ---------------------------------------------------------------------------------------------

/// The loaded document, if any.
fn song(s: &AppState) -> Option<&Song> {
    s.doc.song.as_ref()
}

fn song_mut(s: &mut AppState) -> Option<&mut Song> {
    s.doc.song.as_mut()
}

/// Seed every editor from the loaded document. Idempotent; call when the popover opens.
pub fn sync(s: &mut AppState) {
    let Some(song) = s.doc.song.as_ref() else {
        s.details.synced_song = None;
        return;
    };
    let name = song.name.clone();
    let notes = song.notes.clone();
    let bpm = song.bpm.unwrap_or(88);
    let capo = song.capo.unwrap_or(0);
    let key = song.key.clone();
    let meter = song.time_signature.clone();
    let id = song.id;

    s.details.name = TextEdit::new(name);
    s.details.notes = TextEdit::new(notes);
    s.details.bpm = TextEdit::new(bpm.to_string());
    s.details.capo = TextEdit::new(capo.to_string());
    s.details.selected_key = key;
    s.details.selected_meter = meter;
    s.details.synced_song = Some(id);
}

/// Open Song Details: seed the fields from the document, then raise the overlay.
pub fn open(s: &mut AppState) {
    sync(s);
    s.details.open = true;
    s.overlays.open(OverlayKey::SongDetails);
}

/// The trimmed song name, with a blank committed as `Untitled Song`.
pub fn normalized_name(raw: &str) -> String {
    let clean = raw.trim();
    if clean.is_empty() {
        "Untitled Song".to_string()
    } else {
        clean.to_string()
    }
}

/// Commit the name field (Done, Return, or closing the popover).
pub fn commit_name(s: &mut AppState) {
    let clean = normalized_name(&s.details.name.text);
    if s.details.name.text != clean {
        s.details.name = TextEdit::new(clean.clone());
    }
    if let Some(song) = song_mut(s) {
        song.name = clean;
    }
}

/// Live name edits: save every change, committing a blank as `Untitled Song` (so closing the
/// popover by any route cannot leave a blank name in the document).
pub fn change_name(s: &mut AppState) {
    let clean = normalized_name(&s.details.name.text);
    if let Some(song) = song_mut(s) {
        song.name = clean;
    }
}

/// Save the notes field into the document (the caller flushes the sheet).
pub fn sync_notes(s: &mut AppState) {
    let notes = s.details.notes.text.clone();
    if let Some(song) = song_mut(s) {
        song.notes = notes;
    }
}

/// `40..=240`, clamped from any integer input.
pub fn clamp_bpm(value: i64) -> u16 {
    value.clamp(BPM_MIN as i64, BPM_MAX as i64) as u16
}

/// `0..=12`, clamped from any integer input.
pub fn clamp_capo(value: i64) -> u8 {
    value.clamp(CAPO_MIN as i64, CAPO_MAX as i64) as u8
}

/// Apply a typed tempo, clamping and rewriting the field. `None` when it does not parse.
pub fn apply_bpm(s: &mut AppState, raw: &str) -> Option<u16> {
    let value = raw.trim().parse::<i64>().ok()?;
    let bpm = clamp_bpm(value);
    let text = bpm.to_string();
    if s.details.bpm.text != text {
        s.details.bpm = TextEdit::new(text);
    }
    if let Some(song) = song_mut(s) {
        song.bpm = Some(bpm);
    }
    Some(bpm)
}

/// Apply a typed capo, clamping and rewriting the field. `None` when it does not parse.
pub fn apply_capo(s: &mut AppState, raw: &str) -> Option<u8> {
    let value = raw.trim().parse::<i64>().ok()?;
    let capo = clamp_capo(value);
    let text = capo.to_string();
    if s.details.capo.text != text {
        s.details.capo = TextEdit::new(text);
    }
    if let Some(song) = song_mut(s) {
        song.capo = Some(capo);
    }
    Some(capo)
}

/// Live tempo edits: save only an in-range value, so typing `1` then `2` then `0` is not clamped
/// between keystrokes. Out-of-range text is clamped on Return (see [`apply_bpm`]).
pub fn change_bpm(s: &mut AppState, raw: &str) -> Option<u16> {
    let value = raw.trim().parse::<i64>().ok()?;
    if !(BPM_MIN as i64..=BPM_MAX as i64).contains(&value) {
        return None;
    }
    let bpm = value as u16;
    if let Some(song) = song_mut(s) {
        song.bpm = Some(bpm);
    }
    Some(bpm)
}

/// Live capo edits, as [`change_bpm`].
pub fn change_capo(s: &mut AppState, raw: &str) -> Option<u8> {
    let value = raw.trim().parse::<i64>().ok()?;
    if !(CAPO_MIN as i64..=CAPO_MAX as i64).contains(&value) {
        return None;
    }
    let capo = value as u8;
    if let Some(song) = song_mut(s) {
        song.capo = Some(capo);
    }
    Some(capo)
}

/// Pick a key (or `None` to clear it).
pub fn set_key(s: &mut AppState, key: Option<&str>) {
    let value = key.map(str::to_owned);
    s.details.selected_key = value.clone();
    if let Some(song) = song_mut(s) {
        song.key = value;
    }
}

/// Pick a meter (or `None` to clear it).
pub fn set_meter(s: &mut AppState, meter: Option<&str>) {
    let value = meter.map(str::to_owned);
    s.details.selected_meter = value.clone();
    if let Some(song) = song_mut(s) {
        song.time_signature = value;
    }
}

// ---------------------------------------------------------------------------------------------
// Section editor
// ---------------------------------------------------------------------------------------------

/// Open the editor for a new section: `Verse` with its counted title, auto-named until edited.
pub fn open_section_editor(s: &mut AppState) {
    let kind = SectionKind::Verse;
    let title = song(s)
        .map(|song| domain::next_section_title(song, kind))
        .unwrap_or_else(|| kind.display_name().to_string());
    s.details.section = SectionDraft {
        section: None,
        kind,
        title: TextEdit::new(title),
        title_edited: false,
    };
    s.overlays.open(OverlayKey::SectionEditor);
}

/// Open the editor for an existing section, pre-filled with its current title and type.
pub fn edit_section(s: &mut AppState, id: uuid::Uuid) {
    let Some(song) = song(s) else { return };
    let Some(section) = song.section(id) else {
        return;
    };
    let draft = SectionDraft {
        section: Some(id),
        kind: section.kind,
        title: TextEdit::new(section.title.clone()),
        title_edited: true,
    };
    s.details.section = draft;
    s.overlays.open(OverlayKey::SectionEditor);
}

/// Choose a type. While adding a section and the title is untouched, the title follows it.
pub fn choose_section_kind(s: &mut AppState, kind: SectionKind) {
    let auto = s.details.section.section.is_none() && !s.details.section.title_edited;
    if auto && let Some(song) = song(s) {
        let title = domain::next_section_title(song, kind);
        if s.details.section.title.text != title {
            s.details.section.title = TextEdit::new(title);
        }
    }
    s.details.section.kind = kind;
}

/// A section title is required.
pub fn can_save_section(s: &AppState) -> bool {
    !s.details.section.title.text.trim().is_empty()
}

/// Delete is offered only while editing an existing section of a document with more than one.
pub fn can_delete_section(s: &AppState) -> bool {
    s.details.section.section.is_some() && song(s).is_some_and(|song| song.sections.len() > 1)
}

/// Add or save the draft. Renames route through [`Song::rename_section`] so take snapshots update;
/// the saved section becomes the selection. Returns whether it saved.
pub fn save_section(s: &mut AppState, tx: &mut Tx) -> bool {
    if !can_save_section(s) {
        return false;
    }
    let Some(song_id) = song(s).map(|song| song.id) else {
        return false;
    };
    let title = s.details.section.title.text.trim().to_string();
    let kind = s.details.section.kind;
    let existing = s.details.section.section;

    // A structural change flushes the previous document first (U10's rule).
    crate::ui::save::flush(s, tx);

    let section_id = if let Some(id) = existing {
        let Some(song) = s.doc.song.as_mut() else {
            return false;
        };
        if !song.rename_section(id, &title) {
            return false;
        }
        if let Some(section) = song.section_mut(id) {
            section.kind = kind;
        }
        id
    } else {
        let id = uuid::Uuid::new_v4();
        let Some(song) = s.doc.song.as_mut() else {
            return false;
        };
        song.sections.push(Section::new(id, kind, title));
        id
    };

    s.selection = Selection::Section {
        song: song_id,
        section: section_id,
    };
    // A new section is a structural change: rebuild the sheet so its paragraph appears in the
    // lyric area immediately, then persist through the normal debounce.
    crate::ui::sheet::refresh_structure(s);
    crate::ui::save::mark_dirty(s, tx);
    s.details.section = SectionDraft::default();
    s.overlays.close();
    true
}

/// Raise the delete confirmation, refusing when this is the last section.
pub fn request_delete_section(s: &mut AppState) -> bool {
    if !can_delete_section(s) {
        return false;
    }
    s.details.pending_delete = s.details.section.section;
    s.overlays.open(OverlayKey::ConfirmDeleteSection);
    true
}

/// Run the confirmed delete. Returns whether a section was removed.
///
/// `overlays::accept` has no `Tx`; the deletion lands in the document and the next flush writes
/// it. The domain refuses the last section, so a stale confirm cannot empty the document.
pub fn delete_pending_section(s: &mut AppState) -> bool {
    let Some(id) = s.details.pending_delete.take() else {
        return false;
    };
    // Structure-only refresh follows, so pending text edits must land in the song first.
    crate::ui::save::flush_blocking(s);
    let Some(song) = s.doc.song.as_mut() else {
        return false;
    };
    let deleted = song.delete_section(id);
    if deleted {
        if matches!(s.selection, Selection::Section { section, .. } if section == id) {
            s.selection = Selection::Song(song.id);
        }
        s.details.section = SectionDraft::default();
        // Same structural rule as add: the paragraph has to leave the sheet now. The confirm
        // runs without a `Tx`, so write through the blocking path (deletes are rare).
        crate::ui::sheet::refresh_structure(s);
        crate::ui::save::flush_blocking(s);
    }
    deleted
}

// ---------------------------------------------------------------------------------------------
// Views
// ---------------------------------------------------------------------------------------------

/// A tracked 8.5 pt field label (`SongDetailsEditor.label`).
fn field_label(k: &Kit, value: &str) -> El {
    text(value.to_owned())
        .font(type_::SECTION)
        .color(k.c.text_faint)
}

fn fact_cell(k: &Kit, key: &str, title: &str, body: El) -> El {
    col()
        .key(key.to_owned())
        .w(FACT_CELL_W)
        .gap(4.0)
        .child(field_label(k, title))
        .child(body)
}

fn tiny_choice(
    k: &Kit,
    key: String,
    label: &str,
    selected: bool,
    tint: Color,
    on_press: impl Fn(&mut AppState) + 'static,
) -> El {
    let mut cell = row()
        .key(key)
        .h(22.0)
        .grow(1.0)
        .center()
        .radius(k.radius.sm)
        .fill(if selected {
            tint.alpha(0.14)
        } else {
            Color::TRANSPARENT
        });
    if selected {
        cell = cell.border(1.0, tint);
    }
    let face = text(label.to_owned())
        .font(TextStyle::new(11.0, if selected { 600.0 } else { 400.0 }).lh(15.0))
        .color(if selected { tint } else { k.c.text_muted })
        .a11y_hidden();
    headless::Button::new(cell.child(face))
        .label(label.to_owned())
        .pressed(selected)
        .on_press(on_press)
        .build()
}

fn choice_rows(s: &AppState, k: &Kit, values: &[&'static str], width: usize, kind: Choice) -> El {
    let mut grid = col().w_full().gap(4.0);
    for chunk in values.chunks(width) {
        let mut line = row().w_full().gap(4.0);
        for value in chunk {
            let key = format!("details-{}-{}", kind.slug(), slug(value));
            let selected = kind.selected(s) == Some(*value);
            let press = kind.press(value);
            line = line.child(tiny_choice(k, key, value, selected, k.c.bg_accent, press));
        }
        for _ in chunk.len()..width {
            line = line.child(el().grow(1.0));
        }
        grid = grid.child(line);
    }
    grid
}

#[derive(Clone, Copy)]
enum Choice {
    Key,
    Meter,
}

impl Choice {
    fn slug(self) -> &'static str {
        match self {
            Self::Key => "key",
            Self::Meter => "meter",
        }
    }

    fn selected(self, s: &AppState) -> Option<&str> {
        match self {
            Self::Key => s.details.selected_key.as_deref(),
            Self::Meter => s.details.selected_meter.as_deref(),
        }
    }

    fn press(self, value: &'static str) -> Box<dyn Fn(&mut AppState) + 'static> {
        match self {
            Self::Key => Box::new(move |s: &mut AppState| set_key(s, Some(value))),
            Self::Meter => Box::new(move |s: &mut AppState| set_meter(s, Some(value))),
        }
    }
}

/// A slug safe for an element key (`4/4` → `4-4`, `C#` → `c`).
fn slug(value: &str) -> String {
    let mut out = String::with_capacity(value.len());
    for ch in value.chars() {
        if ch == '#' {
            out.push('s');
        } else if ch.is_ascii_alphanumeric() {
            out.push(ch.to_ascii_lowercase());
        } else {
            out.push('-');
        }
    }
    out
}

fn kind_slug(kind: SectionKind) -> &'static str {
    match kind {
        SectionKind::Intro => "intro",
        SectionKind::Verse => "verse",
        SectionKind::PreChorus => "pre-chorus",
        SectionKind::Chorus => "chorus",
        SectionKind::Bridge => "bridge",
        SectionKind::Outro => "outro",
        SectionKind::Custom => "custom",
    }
}

fn type_cell(s: &AppState, k: &Kit, kind: SectionKind) -> El {
    let selected = s.details.section.kind == kind;
    let tint = theme::section_color(kind, k.dark);
    let face = row()
        .key(format!("section-type-{}", kind_slug(kind)))
        .h(28.0)
        .grow(1.0)
        .min_w(132.0)
        .px(9.0)
        .gap(7.0)
        .center_y()
        .radius(k.radius.md)
        .fill(if selected {
            tint.alpha(0.12)
        } else {
            k.c.surface_raised_base
        })
        .border(
            if selected { 1.5 } else { 1.0 },
            if selected { tint } else { k.c.border_muted },
        )
        .child(el().size(8.0, 8.0).radius(4.0).fill(tint).a11y_hidden())
        .child(
            text(kind.display_name())
                .font(TextStyle::new(11.0, if selected { 600.0 } else { 400.0 }))
                .color(if selected { tint } else { k.c.text_base })
                .a11y_hidden(),
        );
    headless::Button::new(face)
        .label(kind.display_name())
        .pressed(selected)
        .on_press(move |s: &mut AppState| choose_section_kind(s, kind))
        .build()
}

fn type_grid(s: &AppState, k: &Kit) -> El {
    let mut grid = col().key("section-type-grid").w_full().gap(8.0);
    for chunk in SectionKind::ALL.chunks(2) {
        let mut line = row().w_full().gap(8.0);
        for kind in chunk {
            line = line.child(type_cell(s, k, *kind));
        }
        if chunk.len() == 1 {
            line = line.child(el().grow(1.0));
        }
        grid = grid.child(line);
    }
    grid
}

/// The Song Details popover body: name, the facts grid, notes, Done.
///
/// `w_full`: the surface pins [`DETAILS_W`] and [`POPOVER_PAD`], so the body fills the content box
/// (320 pt) instead of overflowing it.
pub fn details_body(s: &AppState, k: &Kit) -> El {
    let mut body = col().key("song-details-body").w_full().gap(14.0);

    if song(s).is_none() {
        return body.child(
            text("No song is loaded.")
                .font(k.ty.ui)
                .color(k.c.text_muted),
        );
    }

    let name = TextInput::new(&s.details.name)
        .label("Song name")
        .width(None)
        .on_edit(|s: &mut AppState| &mut s.details.name)
        .on_change(|s: &mut AppState, tx: &mut Tx| {
            change_name(s);
            crate::ui::save::flush(s, tx);
        })
        .on_submit(|s: &mut AppState, tx: &mut Tx| {
            commit_name(s);
            crate::ui::save::flush(s, tx);
        })
        .build(k)
        .key("details-name");
    body = body.child(
        Field::new()
            .label("Song name")
            .control(name)
            .build(k)
            .key("details-name-field"),
    );

    let key_grid = choice_rows(s, k, &KEYS, 4, Choice::Key);
    let tempo = row()
        .gap(6.0)
        .center_y()
        .child(
            TextInput::new(&s.details.bpm)
                .label("Tempo in BPM")
                .width(Some(54.0))
                .height(24.0)
                .on_edit(|s: &mut AppState| &mut s.details.bpm)
                .on_change(|s: &mut AppState, tx: &mut Tx| {
                    let raw = s.details.bpm.text.clone();
                    change_bpm(s, &raw);
                    crate::ui::save::flush(s, tx);
                })
                .on_submit(|s: &mut AppState, tx: &mut Tx| {
                    let raw = s.details.bpm.text.clone();
                    apply_bpm(s, &raw);
                    crate::ui::save::flush(s, tx);
                })
                .build(k)
                .key("details-bpm"),
        )
        .child(text("BPM").font(type_::LABEL).color(k.c.text_muted));

    let meter_grid = choice_rows(s, k, &METERS, 3, Choice::Meter);
    let capo = row()
        .gap(6.0)
        .center_y()
        .child(
            TextInput::new(&s.details.capo)
                .label("Capo fret")
                .width(Some(44.0))
                .height(24.0)
                .on_edit(|s: &mut AppState| &mut s.details.capo)
                .on_change(|s: &mut AppState, tx: &mut Tx| {
                    let raw = s.details.capo.text.clone();
                    change_capo(s, &raw);
                    crate::ui::save::flush(s, tx);
                })
                .on_submit(|s: &mut AppState, tx: &mut Tx| {
                    let raw = s.details.capo.text.clone();
                    apply_capo(s, &raw);
                    crate::ui::save::flush(s, tx);
                })
                .build(k)
                .key("details-capo"),
        )
        .child(text("fret").font(type_::LABEL).color(k.c.text_muted));

    body = body
        .child(
            row()
                .w_full()
                .gap(14.0)
                .child(fact_cell(k, "details-key", "KEY", key_grid))
                .child(fact_cell(k, "details-tempo", "TEMPO", tempo)),
        )
        .child(
            row()
                .w_full()
                .gap(14.0)
                .child(fact_cell(k, "details-capo-cell", "CAPO", capo))
                .child(fact_cell(k, "details-time", "TIME", meter_grid)),
        )
        .child(mono_lyrics_row(s, k))
        .child(notes_editor(s, k))
        .child(
            row().w_full().justify_end().child(
                Button::new("Done")
                    .variant(ButtonVariant::Submit)
                    .control_size(ControlSize::Small)
                    .on_press_tx(|s: &mut AppState, tx: &mut Tx| {
                        commit_name(s);
                        crate::ui::save::flush(s, tx);
                        s.details.open = false;
                        s.overlays.close();
                    })
                    .build(k)
                    .default_button()
                    .key("details-done"),
            ),
        );
    body
}

/// Monospace lyric sheet: the chords are character-anchored, so a fixed pitch makes columns line
/// up and drag targets obvious. Persisted in `Prefs`, default on.
fn mono_lyrics_row(s: &AppState, k: &Kit) -> El {
    row()
        .key("details-mono-row")
        .w_full()
        .justify_between()
        .center_y()
        .child(
            text("Monospace lyrics")
                .font(type_::LABEL)
                .color(k.c.text_base),
        )
        .child(
            Switch::new(s.mono_lyrics)
                .on_toggle(|s: &mut AppState| {
                    s.mono_lyrics = !s.mono_lyrics;
                    let mut prefs = crate::store::Prefs::open();
                    let _ = prefs.set_mono_lyrics(s.mono_lyrics);
                })
                .build(k)
                // A11y label only: the row already prints the visible text.
                .label("Monospace lyrics")
                .key("details-mono-toggle"),
        )
}

/// The notes scratchpad: 96 pt, plain, 11 pt, no spellcheck or corrections.
fn notes_editor(s: &AppState, k: &Kit) -> El {
    let edit = rune::text_input(&s.details.notes, NOTES_TYPE)
        .key("details-notes-input")
        .label("Notes")
        .w_full()
        .color(k.c.text_base)
        .caret(k.c.text_base, k.selection())
        .placeholder("Notes", k.c.text_faint)
        .spellcheck(false)
        .on_edit(|s: &mut AppState| &mut s.details.notes)
        .on_input_change(|s: &mut AppState, tx: &mut Tx| {
            sync_notes(s);
            // Notes are song-level, not sheet text: they ride the save machine's normal path.
            crate::ui::save::mark_dirty(s, tx);
        });

    col()
        .key("details-notes")
        .role("group")
        .label("Notes")
        .w_full()
        .gap(5.0)
        .child(field_label(k, "NOTES"))
        .child(
            col()
                .key("details-notes-box")
                .w_full()
                .h(NOTES_H)
                .radius(7.0)
                .fill(k.c.surface_raised_base)
                .padding(8.0)
                .child(
                    col()
                        .key("details-notes-scroll")
                        .w_full()
                        .grow(1.0)
                        .min_h(0.0)
                        .scroll(ScrollSpec {
                            stick_bottom: false,
                        })
                        .child(edit),
                ),
        )
}

/// The body for the two overlays U13 owns; `None` for keys other units fill.
///
/// `overlays::body` is one line: `details::overlay_body(s, k, key)
/// .unwrap_or_else(|| chrome::overlay_body(k, key.key()))`.
pub fn overlay_body(s: &AppState, k: &Kit, key: OverlayKey) -> Option<El> {
    match key {
        OverlayKey::SongDetails => Some(details_body(s, k)),
        OverlayKey::SectionEditor => Some(section_body(s, k)),
        _ => None,
    }
}

/// Close Song Details, committing a blank name first (the shipped `.onDisappear(perform: save)`).
pub fn close(s: &mut AppState) {
    commit_name(s);
    s.details.open = false;
    s.overlays.close();
}

/// The section editor body: title, type grid, Delete / Cancel / Add-Save.
///
/// `w_full` for the same reason as [`details_body`]: the surface pins [`SECTION_W`] and
/// [`POPOVER_PAD`].
pub fn section_body(s: &AppState, k: &Kit) -> El {
    let editing = s.details.section.section.is_some();
    let blank = !can_save_section(s);

    let title = TextInput::new(&s.details.section.title)
        .label("Section title")
        .width(None)
        .on_edit(|s: &mut AppState| &mut s.details.section.title)
        .on_change(|s: &mut AppState, _tx: &mut Tx| {
            s.details.section.title_edited = true;
        })
        .on_submit(|s: &mut AppState, tx: &mut Tx| {
            save_section(s, tx);
        })
        .build(k)
        .key("section-title");

    let mut footer = row().w_full().items_center().gap(8.0);
    if can_delete_section(s) {
        footer = footer.child(
            Button::new("Delete Section…")
                .variant(ButtonVariant::Danger)
                .control_size(ControlSize::Small)
                .on_press(|s: &mut AppState| {
                    request_delete_section(s);
                })
                .build(k)
                .key("section-delete"),
        );
    }
    footer = footer
        .child(el().grow(1.0))
        .child(
            Button::new("Cancel")
                .variant(ButtonVariant::Ghost)
                .control_size(ControlSize::Small)
                .on_press_tx(|s: &mut AppState, tx: &mut Tx| {
                    crate::ui::save::flush(s, tx);
                    s.details.section = SectionDraft::default();
                    s.overlays.close();
                })
                .build(k)
                .key("section-cancel"),
        )
        .child(
            Button::new(if editing { "Save" } else { "Add" })
                .variant(ButtonVariant::Submit)
                .control_size(ControlSize::Small)
                .disabled(blank)
                .on_press_tx(|s: &mut AppState, tx: &mut Tx| {
                    save_section(s, tx);
                })
                .build(k)
                .default_button()
                .key("section-save"),
        );

    col()
        .key("section-editor-body")
        .w_full()
        .gap(14.0)
        .child(
            Field::new()
                .label("Section title")
                .control(title)
                .build(k)
                .key("section-title-field"),
        )
        .child(
            col()
                .key("section-type")
                .gap(6.0)
                .child(field_label(k, "TYPE"))
                .child(type_grid(s, k)),
        )
        .child(footer)
}

// ---------------------------------------------------------------------------------------------
// Scene
// ---------------------------------------------------------------------------------------------

/// Scene `details`: seed the shipped fixture and raise the popover.
pub fn scene_details(s: &mut AppState) {
    s.doc.song = Some(crate::domain::fixtures::small_song());
    sync(s);
    s.details.open = true;
    s.overlays.open(OverlayKey::SongDetails);
}

// ---------------------------------------------------------------------------------------------
// Tests
// ---------------------------------------------------------------------------------------------

#[cfg(test)]
mod tests {
    use super::*;
    use crate::actions::export_file_name;
    use crate::domain::fixtures;
    use crate::store::Store;
    use crate::testsupport::TempRoot;
    use rune::{Cx, Env, Runtime};
    use std::time::{Duration, Instant};

    /// A state with the fixture open and a store rooted inside `root`, so a test that commits
    /// facts or a section writes only to its own temp directory.
    fn state_with(root: &TempRoot, song: Song) -> AppState {
        let mut s = AppState {
            doc: crate::ui::sheet::SheetDoc {
                store: Some(Store::with_root(root.path().join("Songs"))),
                ..Default::default()
            },
            ..AppState::default()
        };
        s.doc.song = Some(song);
        sync(&mut s);
        s
    }

    fn state_with_song(root: &TempRoot) -> AppState {
        state_with(root, fixtures::small_song())
    }

    fn body_view(s: &AppState, cx: &mut Cx<AppState>) -> El {
        let k = theme::kit(crate::ui::scheme(s), crate::ui::dark(s, cx));
        col()
            .key("harness")
            .w_full()
            .h_full()
            .padding(12.0)
            .child(details_body(s, k))
            .child(section_body(s, k))
    }

    fn runtime(s: AppState) -> Runtime<AppState> {
        let env = Env {
            system_dark: true,
            scale: 2.0,
        };
        let mut rt = Runtime::new(s, body_view, (600.0, 1200.0), env);
        rt.frame(0.0);
        rt
    }

    #[test]
    fn bpm_clamps_to_40_240() {
        let root = TempRoot::new("details-bpm");
        let mut s = state_with_song(&root);
        assert_eq!(apply_bpm(&mut s, "300"), Some(240));
        assert_eq!(song(&s).and_then(|song| song.bpm), Some(240));
        assert_eq!(s.details.bpm.text, "240");

        assert_eq!(apply_bpm(&mut s, "12"), Some(40));
        assert_eq!(song(&s).and_then(|song| song.bpm), Some(40));
        assert_eq!(s.details.bpm.text, "40");

        assert_eq!(apply_bpm(&mut s, "120"), Some(120));
        assert_eq!(song(&s).and_then(|song| song.bpm), Some(120));

        assert_eq!(apply_bpm(&mut s, "fast"), None);
        assert_eq!(song(&s).and_then(|song| song.bpm), Some(120));
    }

    #[test]
    fn capo_clamps_to_0_12() {
        let root = TempRoot::new("details-capo");
        let mut s = state_with_song(&root);
        assert_eq!(apply_capo(&mut s, "20"), Some(12));
        assert_eq!(song(&s).and_then(|song| song.capo), Some(12));
        assert_eq!(s.details.capo.text, "12");

        assert_eq!(apply_capo(&mut s, "-4"), Some(0));
        assert_eq!(song(&s).and_then(|song| song.capo), Some(0));

        assert_eq!(apply_capo(&mut s, "5"), Some(5));
        assert_eq!(song(&s).and_then(|song| song.capo), Some(5));
        assert_eq!(apply_capo(&mut s, ""), None);
    }

    #[test]
    fn blank_name_becomes_untitled_song() {
        let root = TempRoot::new("details-blank-name");
        let mut s = state_with_song(&root);
        s.details.name = TextEdit::new("   ");
        commit_name(&mut s);
        assert_eq!(
            song(&s).map(|song| song.name.as_str()),
            Some("Untitled Song")
        );
        assert_eq!(s.details.name.text, "Untitled Song");

        s.details.name = TextEdit::new("  Half Light  ");
        commit_name(&mut s);
        assert_eq!(song(&s).map(|song| song.name.as_str()), Some("Half Light"));
        assert_eq!(s.details.name.text, "Half Light");
    }

    #[test]
    fn section_editor_autonames_until_edited() {
        let root = TempRoot::new("details-autoname");
        let mut s = state_with_song(&root);
        open_section_editor(&mut s);
        // `small_song` already has one Verse.
        assert_eq!(s.details.section.title.text, "Verse 2");
        assert!(!s.details.section.title_edited);

        choose_section_kind(&mut s, SectionKind::Chorus);
        assert_eq!(s.details.section.title.text, "Chorus 2", "the type renames");
        assert!(!s.details.section.title_edited);

        // The user takes the title over; later type changes must leave it alone.
        s.details.section.title = TextEdit::new("Hook");
        s.details.section.title_edited = true;
        choose_section_kind(&mut s, SectionKind::Bridge);
        assert_eq!(s.details.section.title.text, "Hook");
    }

    #[test]
    fn adding_a_section_inserts_a_paragraph_in_the_sheet() {
        let root = TempRoot::new("details-add-section");
        let mut s = state_with_song(&root);
        s.doc.open(fixtures::small_song());
        let mut rt = runtime(s);
        rt.update(|s, tx| {
            let before_anchors = s.doc.anchors.len();
            let before_newlines = s.doc.edit.text.matches('\n').count();
            open_section_editor(s);
            s.details.section.title = TextEdit::new("Bridge 1");
            s.details.section.title_edited = true;
            assert!(save_section(s, tx), "the section saves");

            // Section titles live in anchors, not in the lyric text; the new section shows up as
            // one more paragraph plus one more anchor.
            assert_eq!(s.doc.anchors.len(), before_anchors + 1, "one more anchor");
            assert_eq!(
                s.doc.edit.text.matches('\n').count(),
                before_newlines + 1,
                "one more paragraph in the sheet"
            );
            let song = s.doc.song.as_ref().expect("song");
            assert_eq!(
                song.sections.last().map(|x| x.title.as_str()),
                Some("Bridge 1")
            );
        });
    }

    #[test]
    fn delete_refused_for_last_section() {
        let root = TempRoot::new("details-delete-section");
        let mut s = state_with(&root, fixtures::empty_song());
        let first = song(&s).expect("fixture").sections[0].id;
        edit_section(&mut s, first);
        s.overlays.close();

        assert!(!can_delete_section(&s), "one section is never deletable");
        assert!(!request_delete_section(&mut s));
        assert_eq!(s.overlays.open, None, "no confirm is raised");

        let second = uuid::Uuid::new_v4();
        s.doc
            .song
            .as_mut()
            .expect("fixture")
            .sections
            .push(Section::new(second, SectionKind::Chorus, "Chorus 1"));
        assert!(can_delete_section(&s), "two sections allow delete");
        assert!(request_delete_section(&mut s));
        assert_eq!(s.overlays.open, Some(OverlayKey::ConfirmDeleteSection));
        assert!(delete_pending_section(&mut s));
        assert_eq!(song(&s).map(|song| song.sections.len()), Some(1));
    }

    #[test]
    fn saving_a_section_renames_snapshots_and_selects_it() {
        let root = TempRoot::new("details-save-section");
        let mut s = state_with_song(&root);
        let verse = song(&s).expect("fixture").sections[0].id;
        edit_section(&mut s, verse);
        s.details.section.title = TextEdit::new("First Light");
        let mut tx = Tx::default();
        assert!(save_section(&mut s, &mut tx));

        let song = song(&s).expect("fixture");
        assert_eq!(song.sections[0].title, "First Light");
        assert!(
            song.takes
                .iter()
                .filter(|take| take.section == Some(verse))
                .all(|take| take.section_snapshot == "First Light"),
            "a rename rewrites the take snapshots"
        );
        assert_eq!(
            s.selection,
            Selection::Section {
                song: song.id,
                section: verse
            }
        );
    }

    #[test]
    fn details_body_has_labelled_fields_and_a_labelled_notes_box() {
        let root = TempRoot::new("details-labels");
        let rt = runtime(state_with_song(&root));
        for key in [
            "details-name",
            "details-bpm",
            "details-capo",
            "details-key-g",
            "details-meter-4-4",
            "details-notes",
            "details-done",
        ] {
            assert!(rt.find(key).is_some(), "{key} is not mounted");
        }
        let labels: Vec<String> = rt
            .elements()
            .into_iter()
            .filter_map(|element| element.label)
            .collect();
        assert!(labels.iter().any(|label| label == "Song name"));
        assert!(labels.iter().any(|label| label == "Notes"));
        let texts: Vec<String> = rt
            .elements()
            .into_iter()
            .filter_map(|element| element.text)
            .collect();
        assert!(texts.iter().any(|text| text == "KEY"));
    }

    #[test]
    fn done_commits_a_blank_name() {
        let root = TempRoot::new("details-done");
        let mut s = state_with_song(&root);
        s.details.name = TextEdit::new("   ");
        let mut rt = runtime(s);
        rt.click("details-done");
        rt.frame(0.0);
        assert_eq!(
            rt.state.doc.song.as_ref().map(|song| song.name.as_str()),
            Some("Untitled Song")
        );
    }

    /// A loaded document in the real shell, as the toolbar and More menu see it.
    fn shell_editor(song: Song) -> Runtime<AppState> {
        let mut s = AppState::default();
        s.doc.open(song);
        let env = Env {
            system_dark: true,
            scale: 2.0,
        };
        let mut rt = Runtime::new(s, crate::ui::shell::view, (1180.0, 760.0), env);
        rt.frame(0.0);
        rt
    }

    /// #30: the toolbar title opened the overlay without seeding the fields, so Done wrote the
    /// empty editor back as `Untitled Song`.
    #[test]
    fn toolbar_title_opens_details_synced_and_done_keeps_the_name() {
        let mut rt = shell_editor(fixtures::small_song());
        rt.click("toolbar-details");
        rt.frame(0.0);

        assert_eq!(
            rt.state.details.name.text, "Half Light",
            "fields seed on open"
        );
        assert_eq!(rt.state.details.selected_key.as_deref(), Some("E"));
        assert_eq!(rt.state.details.bpm.text, "88");

        rt.click("details-done");
        rt.frame(0.0);
        assert_eq!(
            rt.state.doc.song.as_ref().map(|song| song.name.as_str()),
            Some("Half Light"),
            "Done never rewrites the name from an unseeded editor"
        );
    }

    /// #30's second entry point: the toolbar's More menu opened the overlay directly too.
    #[test]
    fn more_menu_opens_details_synced_and_done_keeps_the_name() {
        let mut rt = shell_editor(fixtures::small_song());
        rt.click("toolbar-more");
        rt.frame(0.0);
        rt.click("more-details");
        rt.frame(0.0);

        assert_eq!(
            rt.state.details.name.text, "Half Light",
            "fields seed on open"
        );
        assert_eq!(
            rt.state.details.notes.text,
            "Capo 3. Let the last line hang."
        );

        rt.click("details-done");
        rt.frame(0.0);
        assert_eq!(
            rt.state.doc.song.as_ref().map(|song| song.name.as_str()),
            Some("Half Light"),
            "Done never rewrites the name from an unseeded editor"
        );
    }

    /// #30: after A was open, opening B must show B's fields, not A's or the empty editor.
    #[test]
    fn opening_details_for_song_b_after_a_shows_bs_fields() {
        let mut rt = shell_editor(fixtures::small_song());
        rt.click("toolbar-details");
        rt.frame(0.0);
        rt.click("details-done");
        rt.frame(0.0);

        let mut second = fixtures::empty_song();
        second.name = "Second Song".to_string();
        second.key = Some("G".to_string());
        second.capo = Some(2);
        second.bpm = Some(120);
        second.time_signature = Some("3/4".to_string());
        second.notes = "Second notes".to_string();
        rt.update(|s, _| s.doc.open(second));
        rt.frame(0.0);

        rt.click("toolbar-more");
        rt.frame(0.0);
        rt.click("more-details");
        rt.frame(0.0);

        assert_eq!(rt.state.details.name.text, "Second Song");
        assert_eq!(rt.state.details.notes.text, "Second notes");
        assert_eq!(rt.state.details.selected_key.as_deref(), Some("G"));
        assert_eq!(rt.state.details.selected_meter.as_deref(), Some("3/4"));
        assert_eq!(rt.state.details.bpm.text, "120");
        assert_eq!(rt.state.details.capo.text, "2");

        rt.click("details-done");
        rt.frame(0.0);
        assert_eq!(
            rt.state.doc.song.as_ref().map(|song| song.name.as_str()),
            Some("Second Song")
        );
    }

    #[test]
    fn choosing_a_key_and_meter_writes_the_document() {
        let root = TempRoot::new("details-key-meter");
        let mut rt = runtime(state_with_song(&root));
        rt.click("details-key-g");
        rt.frame(0.0);
        assert_eq!(
            rt.state
                .doc
                .song
                .as_ref()
                .and_then(|song| song.key.as_deref()),
            Some("G")
        );
        rt.click("details-meter-3-4");
        rt.frame(0.0);
        assert_eq!(
            rt.state
                .doc
                .song
                .as_ref()
                .and_then(|song| song.time_signature.as_deref()),
            Some("3/4")
        );
    }

    #[test]
    fn scene_details_seeds_the_fixture_and_opens_the_popover() {
        let mut s = AppState::default();
        scene_details(&mut s);
        assert!(s.doc.song.is_some(), "the scene seeds a song");
        assert_eq!(s.overlays.open, Some(OverlayKey::SongDetails));

        let env = Env {
            system_dark: true,
            scale: 2.0,
        };
        let mut rt = Runtime::new(s, crate::ui::shell::view, (1180.0, 760.0), env);
        rt.frame(0.0);
        assert!(
            rt.find("song-details-content").is_some(),
            "the details popover is mounted"
        );
    }

    fn export_runtime(root: &TempRoot) -> Runtime<AppState> {
        let app = rune::App::new(rune::AppSpec::new(
            "Demo Desk",
            (1180.0, 760.0),
            AppState::default,
            crate::ui::view,
        ));
        let handle = app.handle();
        let state = state_with_song(root);
        let mut rt = app
            .init(move || AppState {
                handle: Some(handle),
                ..state
            })
            .headless_runtime(
                (1180.0, 760.0),
                Env {
                    system_dark: true,
                    scale: 1.0,
                },
            );
        rt.frame(0.0);
        rt.click("toolbar-more");
        rt.frame(0.0);
        rt.click("more-export");
        rt.frame(0.0);
        rt
    }

    fn wait_for_export(rt: &mut Runtime<AppState>, key: &str) -> bool {
        let deadline = Instant::now() + Duration::from_secs(5);
        loop {
            rt.frame(0.0);
            if rt.find(key).is_some() {
                return true;
            }
            if Instant::now() >= deadline {
                return false;
            }
            std::thread::sleep(Duration::from_millis(5));
        }
    }

    #[test]
    fn more_export_reports_failed_rename_and_removes_the_temporary_file() {
        let root = TempRoot::new("u13-export-failure");
        let blocked = root.path().join("Blocked.txt");
        std::fs::create_dir(&blocked).expect("a directory cannot be exported over");
        let mut rt = export_runtime(&root);
        rt.resolve_file_dialog(Some(blocked.clone()))
            .expect("export dialog");

        assert!(wait_for_export(&mut rt, "export-callout"));
        assert!(rt.find("song-details-content").is_none());
        assert!(rt.find("toast-0").is_none());
        assert!(blocked.is_dir());
        assert_eq!(
            std::fs::read_dir(root.path()).expect("directory").count(),
            1
        );

        rt.update(crate::actions::open_settings);
        rt.frame(0.0);
        assert!(
            rt.find("export-callout").is_some(),
            "feedback stays visible in Settings"
        );
        rt.click("export-callout/close");
        rt.frame(0.0);
        assert!(
            rt.find("export-callout").is_none(),
            "feedback can be dismissed"
        );
    }

    #[test]
    fn more_export_preserves_existing_file_when_destination_is_read_only() {
        use std::os::unix::fs::PermissionsExt;

        let root = TempRoot::new("u13-export-read-only");
        let path = root.path().join("Half Light.txt");
        std::fs::write(&path, "previous export").expect("existing export");
        let mut rt = export_runtime(&root);
        let owner_only = std::fs::metadata(root.path()).expect("root").permissions();
        std::fs::set_permissions(root.path(), std::fs::Permissions::from_mode(0o500))
            .expect("make the destination read-only");

        let resolution = rt.resolve_file_dialog(Some(path.clone()));
        let reported = resolution.is_ok() && wait_for_export(&mut rt, "export-callout");
        std::fs::set_permissions(root.path(), owner_only).expect("restore permissions for cleanup");

        resolution.expect("export dialog");
        assert!(reported, "a failed export should show a root callout");
        assert_eq!(
            std::fs::read_to_string(path).expect("export"),
            "previous export"
        );
    }

    #[test]
    fn more_export_replaces_existing_file_and_toasts() {
        use std::io::Read;
        let root = TempRoot::new("u13-export");
        let path = root.path().join("Half Light.txt");
        std::fs::write(&path, "previous export").expect("existing export");
        let mut old_file = std::fs::File::open(&path).expect("open existing export");
        let mut rt = export_runtime(&root);
        let expected = domain::plain_text(rt.state.doc.song.as_ref().expect("fixture"), true);

        let (kind, options) = rt.file_dialog().expect("the save dialog is pending");
        assert_eq!(kind, rune::FileDialogKind::Save);
        assert_eq!(options.file_name.as_deref(), Some("Half Light.txt"));
        assert_eq!(
            options.filters,
            vec![("Text".to_string(), vec!["txt".into()])]
        );

        rt.resolve_file_dialog(Some(path.clone())).expect("dialog");
        assert!(wait_for_export(&mut rt, "toast-0"));
        assert_eq!(rt.state.overlays.toasts[0].text, crate::copy::EXPORT_SAVED);
        assert!(rt.find("export-callout").is_none());
        assert!(rt.find("song-details-content").is_none());
        let written = std::fs::read_to_string(&path).expect("new export");
        assert_eq!(written, expected, "the file matches plain_text");
        assert!(written.starts_with("[Verse 1]"));
        assert!(written.contains("\nNotes\n"));

        let mut previous = String::new();
        old_file
            .read_to_string(&mut previous)
            .expect("old export handle");
        assert_eq!(
            previous, "previous export",
            "the old file was never truncated"
        );
        assert_eq!(
            std::fs::read_dir(root.path()).expect("directory").count(),
            1
        );
    }

    #[test]
    fn export_file_name_falls_back_to_untitled() {
        let mut song = fixtures::empty_song();
        song.name = "   ".to_string();
        assert_eq!(export_file_name(&song), "Untitled Song.txt");
        song.name = "A/B".to_string();
        assert_eq!(export_file_name(&song), "A-B.txt");
    }

    // -----------------------------------------------------------------------------------------
    // Popover surface geometry (#23)
    // -----------------------------------------------------------------------------------------

    /// Float slop for rect comparisons; layout rounds to the pixel grid at scale 2.
    const EPS: f32 = 0.05;

    fn shell_runtime(s: AppState, size: (f32, f32)) -> Runtime<AppState> {
        let env = Env {
            system_dark: true,
            scale: 2.0,
        };
        let mut rt = Runtime::new(s, crate::ui::shell::view, size, env);
        rt.frame(0.0);
        rt
    }

    /// The presented rect of `key`.
    fn rect(rt: &Runtime<AppState>, key: &str) -> [f32; 4] {
        rt.presented(key)
            .map(|(rect, _)| rect)
            .unwrap_or_else(|| panic!("{key} is not presented"))
    }

    /// The surface keyed `key` plus every descendant's `(path, rect)`, as painted.
    fn surface_children(rt: &Runtime<AppState>, key: &str) -> ([f32; 4], Vec<(String, [f32; 4])>) {
        let elements = rt.elements();
        let surface = elements
            .iter()
            .find(|element| element.key.as_deref() == Some(key))
            .unwrap_or_else(|| panic!("{key} is mounted"));
        let prefix = format!("{}/", surface.path);
        let children = elements
            .iter()
            .filter(|element| element.path.starts_with(&prefix))
            .map(|element| (element.path.clone(), element.rect))
            .collect();
        (surface.rect, children)
    }

    /// No descendant draws past the surface's box — the bug drew a border through the fields.
    fn assert_no_child_overflows(rt: &Runtime<AppState>, key: &str, width: f32) {
        let (surface, children) = surface_children(rt, key);
        assert_eq!(surface[2], width, "{key} is pinned to {width} pt");
        assert!(!children.is_empty(), "{key} mounts a body");
        let right = surface[0] + surface[2];
        let bottom = surface[1] + surface[3];
        for (path, rect) in children {
            assert!(
                rect[0] + rect[2] <= right + EPS,
                "{path} overflows the surface: right {} > {right}",
                rect[0] + rect[2]
            );
            assert!(
                rect[1] + rect[3] <= bottom + EPS,
                "{path} overflows the surface: bottom {} > {bottom}",
                rect[1] + rect[3]
            );
        }
    }

    #[test]
    fn details_popover_pins_a_360_surface_with_no_overflow() {
        for size in [(1180.0, 760.0), (1140.0, 640.0)] {
            let mut s = AppState::default();
            scene_details(&mut s);
            let rt = shell_runtime(s, size);
            assert_no_child_overflows(&rt, "song-details-content", DETAILS_W);

            let surface = rect(&rt, "song-details-content");
            let content = surface[0] + POPOVER_PAD;
            let content_right = surface[0] + surface[2] - POPOVER_PAD;

            // The name field fills the content box, not the 360 pt body the surface used to clip.
            let field = rect(&rt, "details-name-field");
            assert_eq!(
                field[0], content,
                "the name field starts at the content box"
            );
            assert!(
                (field[2] - (surface[2] - 2.0 * POPOVER_PAD)).abs() <= EPS,
                "the name field spans the 320 pt content box, got {}",
                field[2]
            );

            // The four fact cells share one two-column grid, 150 pt each with the 14 pt gap.
            let left = [rect(&rt, "details-key"), rect(&rt, "details-capo-cell")];
            let right = [rect(&rt, "details-tempo"), rect(&rt, "details-time")];
            for cell in left.iter().chain(right.iter()) {
                assert_eq!(cell[2], FACT_CELL_W, "each fact cell is 150 pt");
            }
            assert_eq!(left[0][0], left[1][0], "the left column shares one x");
            assert_eq!(right[0][0], right[1][0], "the right column shares one x");
            assert!(
                (right[0][0] - (left[0][0] + FACT_CELL_W + 14.0)).abs() <= EPS,
                "the columns sit 150 + 14 apart"
            );
            assert!(
                right[0][0] >= left[0][0] + left[0][2],
                "the columns never overlap"
            );

            // Notes keep their 96 pt box; Done closes the footer at the content edge.
            assert_eq!(rect(&rt, "details-notes-box")[3], NOTES_H);
            let done = rect(&rt, "details-done");
            assert!(
                done[0] + done[2] <= content_right + EPS,
                "Done stays inside the content box"
            );
            assert!(
                (done[0] + done[2] - content_right).abs() <= EPS,
                "Done sits at the trailing edge of the footer band"
            );
            assert!(
                done[1] + done[3] <= surface[1] + surface[3] - POPOVER_PAD + EPS,
                "Done sits in the footer, above the bottom inset"
            );
        }
    }

    #[test]
    fn section_editor_pins_a_440_surface_with_no_overflow() {
        for size in [(1180.0, 760.0), (1140.0, 640.0)] {
            // The editor anchors to the library's "+ Add section" button, so the library has to
            // be populated before the overlay can resolve its anchor.
            let mut s = AppState::default();
            crate::ui::library::scene_library(&mut s);
            open_section_editor(&mut s);
            let rt = shell_runtime(s, size);
            assert_no_child_overflows(&rt, "section-editor-content", SECTION_W);

            let surface = rect(&rt, "section-editor-content");
            let content = surface[0] + POPOVER_PAD;
            let content_right = surface[0] + surface[2] - POPOVER_PAD;

            let title = rect(&rt, "section-title-field");
            assert_eq!(
                title[0], content,
                "the title field starts at the content box"
            );
            assert!(
                (title[2] - (surface[2] - 2.0 * POPOVER_PAD)).abs() <= EPS,
                "the title field spans the 400 pt content box, got {}",
                title[2]
            );

            for key in ["section-cancel", "section-save"] {
                let button = rect(&rt, key);
                assert!(
                    button[0] + button[2] <= content_right + EPS,
                    "{key} stays inside the content box"
                );
            }
        }
    }

    #[test]
    fn details_popover_is_opaque_and_paints_above_the_inspector_grip() {
        let mut s = AppState::default();
        scene_details(&mut s);
        let rt = shell_runtime(s, (1180.0, 760.0));

        let (_, opacity) = rt.presented("song-details-content").expect("surface");
        assert_eq!(opacity, 1.0, "the popover surface is fully opaque");

        let elements = rt.elements();
        let surface = elements
            .iter()
            .find(|element| element.key.as_deref() == Some("song-details-content"))
            .expect("the surface is mounted");
        assert_eq!(surface.fill.a, 1.0, "the raised fill carries no alpha");

        let index = |key: &str| {
            elements
                .iter()
                .position(|element| element.key.as_deref() == Some(key))
                .unwrap_or_else(|| panic!("{key} is mounted"))
        };
        assert!(
            index("song-details-content") > index("inspector-grip"),
            "the overlay layer paints above the shell's inspector grip"
        );
    }
}
