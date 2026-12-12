//! Import is a detached draft. Only confirmation hands a new document to the sheet worker.
#[cfg(test)]
mod tests;
mod view;
pub use view::screen;

use crate::app::{AppState, Selection};
use crate::domain::{Line, Song, format_timestamp};
use crate::import::{self, Scan};
use crate::store::{SongSummary, StoreError};
use crate::ui::{details, library, save, settings, sheet};
use rune::{Key, KeyEvent, LiveRegion, Mods, Pixels, TextEdit, Tx};
use time::OffsetDateTime;
use uuid::Uuid;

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
    image: Pixels,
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
    pub fn active(&self) -> bool {
        self.phase != Phase::Closed
    }

    fn valid_capo(&self) -> bool {
        self.capo.text.trim().is_empty()
            || matches!(self.capo.text.trim().parse::<u8>(), Ok(0..=12))
    }

    fn validate(&mut self) {
        self.error = None;
        match import::parse(&self.markup.text) {
            Ok(lines) => self.lines = lines,
            Err(error) => {
                self.lines.clear();
                self.error = Some(error);
            }
        }
        if !self.valid_capo() {
            self.error = Some("Capo must be blank or a number from 0 to 12.".into());
        }
    }
}

pub fn choose(s: &mut AppState, tx: &mut Tx) {
    if !matches!(s.import.phase, Phase::Closed | Phase::Failed)
        || s.library.archive_write.is_some()
        || !library::can_open_song(s, tx)
    {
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
                    fail(s, error.to_string());
                    return;
                }
                Ok(Some(path)) => path,
            };
            if !library::can_open_song(s, tx) || s.library.archive_write.is_some() {
                return;
            }
            settings::close(s);
            settings::clear_workspace_transients(s);
            save::flush(s, tx);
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
                if rune::task::spawn("screenshot-ocr", move || {
                    let result = import::scan(&path);
                    handle.update_if(move |s, tx| land(s, tx, id, title, result));
                })
                .is_err()
                {
                    fail(s, "Couldn’t start text recognition.".into());
                }
            } else {
                land(s, tx, id, title, import::scan(&path));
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
    s.import = Import::default();
    if s.doc.song.is_some() {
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
        || !library::can_open_song(s, tx)
    {
        return;
    }
    s.import.validate();
    if s.import.error.is_some() {
        return;
    }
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
            s.import = Import::default();
            s.library.search.clear();
            library::cancel_rename(s, tx);
            s.library.songs.insert(0, SongSummary::from_song(song));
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

pub fn scene_reading(s: &mut AppState) {
    library::scene_empty(s);
    s.library.loaded = true;
    s.doc.store = Some(crate::store::Store::for_scene("import"));
    s.import.phase = Phase::Reading(Uuid::nil());
}
pub fn scene_error(s: &mut AppState) {
    scene_reading(s);
    fail(
        s,
        "No sheet text found. Try a clearer screenshot with larger type.".into(),
    );
}
pub fn scene(s: &mut AppState) {
    scene_reading(s);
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
