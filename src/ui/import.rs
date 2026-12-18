//! Import is a detached draft. Only confirmation hands a new document to the sheet worker.
#[cfg(test)]
mod tests;
mod view;
pub use view::screen;

use crate::app::{AppState, Selection};
use crate::domain::{Line, Song, format_timestamp};
use crate::import::{self, Scan, Update};
use crate::store::{SongSummary, StoreError};
use crate::ui::{details, library, settings, sheet};
use rune::{Key, KeyEvent, LiveRegion, Mods, Pixels, TextEdit, Tx};
use std::sync::Arc;
use time::OffsetDateTime;
use uuid::Uuid;

const WINDOW: &str = "screenshot-import";

// Scenes and single-window headless scripts render the same view in the primary surface.
pub fn inline(s: &AppState) -> bool {
    s.import_window.is_none() && s.import.active()
}

pub fn owns_input(s: &AppState, tx: &Tx) -> bool {
    inline(s) || tx.window_key() == Some(WINDOW)
}

fn open(s: &mut AppState, tx: &mut Tx) {
    if s.import_window.is_some() || rune::is_headless() {
        return;
    }
    let size = (1020.0, 680.0);
    let mut spec =
        rune::SharedWindowSpec::new(WINDOW, "Import Screenshot", size, |s: &AppState, cx| {
            let kit = super::shell::kit_scaled(super::scheme(s), super::dark(s, cx), s.text_scale);
            screen(s, cx, kit)
        })
        .centered()
        .min_size((800.0, 480.0))
        .macos_window(rune::MacWindowOptions::default().level(3)) // NSFloatingWindowLevel
        .color_scheme(s.appearance)
        .on_key_capture(on_key)
        .on_close_request(|s, _| {
            if matches!(s.import.phase, Phase::Saving(_)) {
                rune::CloseResponse::Defer
            } else {
                rune::CloseResponse::Close
            }
        })
        .on_close(|s, _| {
            s.import_window = None;
            s.import = Import::default();
        });
    if let Some(parent) = &s.workspace_placement {
        let (x, y) = parent.logical_position();
        let (w, h) = parent.logical_content_size();
        let (mut left, mut top) = (
            x + f64::from(w - size.0) / 2.0,
            y + f64::from(h - size.1) / 2.0,
        );
        if let Some(((x, y), (w, h))) = parent.logical_work_area() {
            left = left.clamp(x, x + f64::from((w - size.0).max(0.0)));
            top = top.clamp(y, y + f64::from((h - size.1).max(0.0)));
        }
        spec = spec.logical_position((left, top));
    }
    s.import_window = Some(tx.open_shared_window(spec));
}

fn dismiss(s: &mut AppState) {
    s.import = Import::default();
    if let Some(window) = &s.import_window {
        window.close();
    }
}

#[derive(Default, PartialEq)]
enum Stage {
    #[default]
    Preparing,
    Recognizing(Option<f32>),
    Formatting,
}

/// Where confirming the reviewed sheet puts it.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Target {
    /// Save a new song in the library.
    #[default]
    New,
    /// Append after the song currently open in the sheet.
    Current,
}

#[derive(Default, PartialEq)]
enum Phase {
    #[default]
    Closed,
    Reading(Uuid),
    Failed,
    Review,
    Saving(Uuid),
}

#[derive(Default)]
pub struct Import {
    phase: Phase,
    stage: Stage,
    lifetime: Arc<()>,
    image: Pixels,
    target: Target,
    title: TextEdit,
    capo: TextEdit,
    markup: TextEdit,
    lines: Vec<Line>,
    hint: String,
    inferred: Vec<usize>,
    error: Option<String>,
    editing: bool,
    zoom: bool,
}

impl Import {
    fn update(&mut self, id: Uuid, update: Update) -> bool {
        if self.phase != Phase::Reading(id) {
            return false;
        }
        match update {
            Update::Image(image) => {
                self.image = image;
                self.stage = Stage::Recognizing(None);
            }
            Update::Progress(value) => {
                let Stage::Recognizing(ref mut fraction) = self.stage else {
                    return false;
                };
                if !(value > fraction.unwrap_or(0.0) && value <= 1.0) {
                    return false;
                }
                *fraction = Some(value);
            }
            Update::Formatting => self.stage = Stage::Formatting,
        }
        true
    }

    pub fn active(&self) -> bool {
        self.phase != Phase::Closed
    }

    fn valid_capo(&self) -> bool {
        self.capo.text.trim().is_empty()
            || matches!(self.capo.text.trim().parse::<u8>(), Ok(0..=12))
    }

    fn validate(&mut self) {
        self.error = None;
        let parsed = if self.target == Target::Current {
            // A screenshot that starts mid-section continues the song's last section. Adding a
            // `{Verse}` line in Edit Sheet starts a new one.
            import::parse_append(&self.markup.text)
        } else {
            import::parse(&self.markup.text)
        };
        match parsed {
            Ok(lines) => self.lines = lines,
            Err(error) => {
                self.lines.clear();
                self.error = Some(error);
            }
        }
        // The capo field only applies to a new song; switching the target hides it.
        if self.target == Target::New && !self.valid_capo() {
            self.error = Some("Capo must be blank or a number from 0 to 12.".into());
        }
    }
}

pub fn choose(s: &mut AppState, tx: &mut Tx) {
    if s.import_window.is_some() && tx.window_key() != Some(WINDOW) {
        tx.focus_window(WINDOW);
        return;
    }
    if !matches!(s.import.phase, Phase::Closed | Phase::Failed) {
        return;
    }
    let options = rune::FileDialogOptions {
        title: "Import Screenshot".into(),
        ..Default::default()
    }
    .filter(
        "Screenshots",
        &["png", "jpg", "jpeg", "heic", "tiff", "tif", "webp"],
    );
    tx.open_file(
        options,
        |s: &mut AppState, result: rune::FileDialogResult, tx| {
            let path = match result {
                Ok(None) => return,
                Err(error) => {
                    open(s, tx);
                    fail(s, error.to_string());
                    return;
                }
                Ok(Some(path)) => path,
            };
            open(s, tx);
            let id = Uuid::new_v4();
            s.import = Import {
                phase: Phase::Reading(id),
                ..Default::default()
            };
            let title = path
                .file_stem()
                .unwrap_or_default()
                .to_string_lossy()
                .into_owned();
            tx.announce("Reading screenshot on this Mac", LiveRegion::Polite);
            // Vision's cold start can be slow. Keep it off the serial autosave queue.
            if let Some(handle) = s.handle.clone() {
                let lifetime = Arc::downgrade(&s.import.lifetime);
                if rune::task::spawn("screenshot-ocr", move || {
                    let result = import::scan(&path, |update| {
                        if lifetime.strong_count() == 0 {
                            return false;
                        }
                        handle.update_if(move |s, _| s.import.update(id, update));
                        true
                    });
                    handle.update_if(move |s, tx| land(s, tx, id, title, result));
                })
                .is_err()
                {
                    fail(s, "Couldn’t start text recognition.".into());
                }
            } else {
                land(s, tx, id, title, import::scan(&path, |_| true));
            }
        },
    );
}

fn fail(s: &mut AppState, message: String) {
    s.import = Import {
        phase: Phase::Failed,
        error: Some(message),
        ..Default::default()
    };
}

fn land(
    s: &mut AppState,
    tx: &mut Tx,
    id: Uuid,
    title: String,
    result: Result<Scan, String>,
) -> bool {
    if s.import.phase != Phase::Reading(id) {
        return false;
    }
    match result {
        Err(error) => fail(s, error),
        Ok(scan) => {
            s.import = Import {
                phase: Phase::Review,
                zoom: s.import.zoom,
                image: scan.image,
                title: TextEdit::new(title),
                capo: TextEdit::new(scan.capo.map(|v| v.to_string()).unwrap_or_default()),
                markup: TextEdit::new(scan.markup),
                hint: scan.review.join(" · "),
                inferred: scan.inferred,
                ..Default::default()
            };
            s.import.validate();
            s.import.editing = s.import.lines.is_empty();
            tx.announce("Review the imported song", LiveRegion::Polite);
        }
    }
    true
}

fn cancel(s: &mut AppState, tx: &mut Tx) {
    if matches!(s.import.phase, Phase::Saving(_)) {
        return;
    }
    dismiss(s);
    if s.import_window.is_none() && s.doc.song.is_some() {
        tx.focus_when_shown("lyrics", false);
    }
}

pub fn on_key(s: &mut AppState, ev: &KeyEvent, tx: &mut Tx) -> bool {
    if matches!(s.import.phase, Phase::Saving(_)) {
        return true;
    }
    if ev.key == Key::Escape
        && ev.mods == Mods::default()
        && !s.import.markup.is_composing()
        && !s.import.title.is_composing()
        && !s.import.capo.is_composing()
    {
        if s.import.editing {
            if !s.import.lines.is_empty() {
                s.import.editing = false;
            }
        } else {
            cancel(s, tx);
        }
        return true;
    }
    false
}

fn confirm(s: &mut AppState, tx: &mut Tx) {
    if s.import.phase != Phase::Review
        || s.doc.pending_song.is_some()
        || s.library.scanning
        || s.library.archive_write.is_some()
        || !library::can_open_song(s, tx)
    {
        return;
    }
    s.import.validate();
    if s.import.error.is_some() {
        return;
    }
    if s.import.target == Target::Current {
        append(s, tx);
    } else {
        create(s, tx);
    }
}

fn create(s: &mut AppState, tx: &mut Tx) {
    if sheet::store(s).is_none() {
        s.import.error = Some("Couldn’t open the song library.".into());
        return;
    }
    let mut song = Song::new(
        Uuid::new_v4(),
        details::normalized_name(&s.import.title.text),
        format_timestamp(OffsetDateTime::now_utc()),
    );
    song.capo = s.import.capo.text.trim().parse().ok();
    song.lines = s.import.lines.clone();
    for line in &mut song.lines {
        line.id = Uuid::new_v4();
        if let Some(mark) = &mut line.section {
            mark.id = Uuid::new_v4();
        }
    }
    s.import.phase = Phase::Saving(song.id);
    sheet::create(s, tx, song);
}

/// Add the reviewed lines after the open song's last line. Leading lines carry no mark, so they
/// continue the last section; an explicit `{Chorus}` in the sheet starts one.
fn append(s: &mut AppState, tx: &mut Tx) {
    let Some(song_id) = s.doc.song.as_ref().map(|song| song.id) else {
        s.import.error = Some("Open a song in the workspace, then append this sheet to it.".into());
        return;
    };
    if s.import.lines.is_empty() {
        return;
    }
    if sheet::store(s).is_none() {
        s.import.error = Some("Couldn’t open the song library.".into());
        return;
    }
    // Flush anything typed into the sheet before the structural rebuild replaces its editor.
    crate::ui::save::flush(s, tx);
    let lines = appendable_lines(s, song_id);
    let Some(song) = s.doc.song.as_mut().filter(|song| song.id == song_id) else {
        return;
    };
    song.lines.extend(lines);
    sheet::refresh_structure(s);
    dismiss(s);
    s.doc.edit.set_caret(s.doc.edit.text.len());
    tx.focus_when_shown("lyrics", false);
    tx.scroll_to_bottom(if s.wrap_lyrics {
        "sheet-scroll"
    } else {
        "sheet-scroll-horizontal"
    });
    crate::ui::save::mark_dirty(s, tx);
    crate::ui::save::flush(s, tx);
}

/// Fresh ids and input-side transpose make imported lines safe to splice into a live document.
fn appendable_lines(s: &AppState, song_id: Uuid) -> Vec<Line> {
    let (lyric_style, chord_style) = crate::ui::chords::line_styles(s);
    let policy = s.lyric_edit_policy;
    let display = s
        .doc
        .song
        .as_ref()
        .filter(|song| song.id == song_id)
        .map(crate::domain::ChordDisplay::for_song)
        .unwrap_or_else(crate::domain::ChordDisplay::identity);
    let mut lines = s.import.lines.clone();
    for line in &mut lines {
        line.id = Uuid::new_v4();
        for chord in &mut line.chords {
            // The screenshot shows chords in the song's displayed key; store them in the
            // written key like a typed chord.
            chord.name = display.input(&chord.name);
        }
        line.normalize_chords();
        if policy.space_chords {
            crate::ui::chords::resolve_chords_in_line(
                &line.lyrics,
                &mut line.chords,
                lyric_style,
                chord_style,
                display,
            );
        }
        if let Some(mark) = &mut line.section {
            mark.id = Uuid::new_v4();
        }
    }
    lines
}

/// Only publish a sidebar row once the atomic create succeeded. A failure leaves
/// the corrected draft in place for retry and the outgoing document still selected.
pub(super) fn finish_create(
    s: &mut AppState,
    tx: &mut Tx,
    id: Uuid,
    result: &Result<Song, StoreError>,
) -> bool {
    if s.import.phase != Phase::Saving(id) {
        return false;
    }
    match result {
        Ok(song) => {
            dismiss(s);
            s.library.songs.insert(0, SongSummary::from_song(song));
            if s.doc.pending_song != Some(id)
                || !library::can_open_song(s, tx)
                || s.library.archive_write.is_some()
            {
                return true;
            }
            settings::close(s);
            settings::clear_workspace_transients(s);
            s.library.search.clear();
            library::cancel_rename(s, tx);
            s.selection = Selection::Song(id);
            tx.focus_when_shown("lyrics", false);
            false
        }
        Err(error) => {
            s.import.phase = Phase::Review;
            s.import.error = Some(format!("Couldn’t create song: {error}"));
            true
        }
    }
}

pub fn scene_preparing(s: &mut AppState) {
    library::scene_empty(s);
    s.library.loaded = true;
    s.doc.store = Some(crate::store::Store::for_scene("import"));
    s.import.phase = Phase::Reading(Uuid::nil());
}
pub fn scene_reading(s: &mut AppState) {
    scene_preparing(s);
    s.import.image = import::scene_image();
    s.import.stage = Stage::Recognizing(Some(0.665));
}
pub fn scene_formatting(s: &mut AppState) {
    scene_reading(s);
    s.import.stage = Stage::Formatting;
}
pub fn scene_error(s: &mut AppState) {
    scene_preparing(s);
    fail(
        s,
        "No sheet text found. Try a clearer screenshot with larger type.".into(),
    );
}
pub fn scene(s: &mut AppState) {
    scene_preparing(s);
    let scan = Scan {
        image: import::scene_image(),
        markup: "{Intro}
[G][C][D/F#][G]
{Verse}
[G]The river [C]keeps a [D/F#]light on [G]for us
[G]No one [C]can see it [D/F#]from the [G]road
[G]Café [C]windows carry a [D/F#]little [G]glow
[G]And it [C]follows us [D/F#]when we [G]go
{Chorus}
[G]I.[C].[D/F#].[G]
[G]I leave [C]the hall [D/F#]light on [G]for you
[G]Yo[C]u.[D/F#]..[G]
[G]You can [C]follow [D/F#]it [G]anytime"
            .into(),
        capo: Some(0),
        review: vec![],
        inferred: vec![7, 13, 15, 32, 33],
    };
    land(
        s,
        &mut Tx::default(),
        Uuid::nil(),
        "Hall Light".into(),
        Ok(scan),
    );
}
pub fn scene_edit(s: &mut AppState) {
    scene(s);
    s.import.editing = true;
}
pub fn scene_append(s: &mut AppState) {
    scene(s);
    crate::ui::sheet::scene_sheet(s);
    s.import.target = Target::Current;
    s.import.validate();
}
