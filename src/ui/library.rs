//! Song library and section outline.
//!
//! Search filters the in-memory projection. Store workers load and update song documents.

use std::sync::Arc;
use std::sync::atomic::AtomicBool;

use rune::{
    Cx, El, Icon, Key, LiveRegion, PointerPress, ScrollSpec, TextEdit, Tx, col, el, row, text,
};
use rune_kit::shell::{Reorder, ReorderLanding, Sidebar, SidebarRow};
use rune_kit::{
    Button, ButtonVariant, Callout, ControlSize, IconButton, IconButtonVariant, Kit, Menu,
    MenuItem, TextInput,
};
use time::OffsetDateTime;
use uuid::Uuid;

use crate::app::{AppError, AppState, ErrorKind, Selection};
use crate::copy;
use crate::domain::{
    LineId, SectionId, SectionView, Song, SongId, Timestamp, format_timestamp, parse_timestamp,
};
use crate::store::{MigrationReport, ScanProblem, SongSummary, Store, StoreError, SweepReport};
use crate::theme::{self, metrics, space};
use crate::ui::chrome;
use crate::ui::overlays::OverlayKey;
use crate::ui::{save, sheet};

#[path = "library/archive.rs"]
mod archive;
use archive::{ArchiveWrite, archive_song};
pub use archive::{empty_recently_deleted, restore_deleted};

mod launch;

const SEARCH_PLACEHOLDER: &str = "Search songs";
const DELETE_SONG: &str = "Delete song…";

/// The two row context menus the sidebar owns. Their keys identify the menu in the tree; the
/// trigger and item keys are built from them.
const SONG_MENU: &str = "library-song-context";
const SECTION_MENU: &str = "library-section-context";

/// Points between rows in the sidebar list (rows carry their own 44/40 pt height).
const ROW_GAP: f32 = 2.0;
/// The tallest the bottom-aligned section outline grows before it scrolls.
const SECTIONS_MAX_H: f32 = 320.0;
/// The tracked section header row's height.
const HEADER_H: f32 = 22.0;
/// The "+ Add section" row's height.
const ADD_SECTION_H: f32 = 30.0;

/// A plus glyph for the two "new" affordances (Rune's kit ships chrome glyphs, not this one).
static PLUS: Icon = Icon {
    name: "demo-desk-plus",
    view: 16.0,
    body: r#"<path d="M8 3.5V12.5M3.5 8H12.5" stroke="currentColor" stroke-width="1.3" stroke-linecap="round" fill="none"/>"#,
};

/// What a sidebar row menu acts on.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RowTarget {
    Song(SongId),
    Section { song: SongId, section: SectionId },
}

/// How a row menu is anchored. The overflow button opens from its element key so keyboard and
/// assistive-technology activation land on the button; a secondary press may fall back to the
/// window point it landed on.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum RowMenuAnchor {
    Trigger,
    Point(PointerPress),
}

/// A context menu opened from a sidebar row: which menu, which row, and where it is anchored.
/// Exactly one is open at a time (the field holds one value).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct RowMenu {
    pub menu: &'static str,
    pub target: RowTarget,
    pub anchor: RowMenuAnchor,
}

/// The menu's own key. It also names the overflow button's trigger anchor (`{key}-trigger`).
fn row_menu_key(menu: &'static str, target: RowTarget) -> String {
    match target {
        RowTarget::Song(id) => format!("{menu}-{id}"),
        RowTarget::Section { section, .. } => format!("{menu}-{section}"),
    }
}

/// The launch pipeline's last outcome: the reports it produced and every visible failure.
///
/// A failed import or sweep does not stop the scan: the library still opens with whatever songs
/// are readable. The sidebar turns a non-empty [`failure`](launch::failure) into a callout with
/// Retry, and a retry is safe because the import skips documents already on disk.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct LaunchHealth {
    /// The one-time SwiftData import report from the last launch attempt.
    pub migration: Option<MigrationReport>,
    /// Why the import failed. The source and backup are left untouched, so Retry is safe.
    pub migration_error: Option<String>,
    /// The launch sweep's result, including any housekeeping problems.
    pub sweep: Option<SweepReport>,
    /// Documents the scan could not read (corrupt, or written by a newer schema).
    pub skipped: Vec<ScanProblem>,
    /// A store failure that stopped the scan.
    pub error: Option<String>,
}

/// A restore or empty Recently Deleted action running through the document queue.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RecoveryWrite {
    Restore(SongId),
    Empty,
}

/// What the sidebar renders from.
///
/// `songs` holds the **active** rows only, newest first (the store scan's order);
/// `recently_deleted` holds the soft-deleted rows for Settings.
pub struct Library {
    pub songs: Vec<SongSummary>,
    pub recently_deleted: Vec<SongSummary>,
    pub search: TextEdit,
    /// The live inline-rename field; `SidebarRow::renaming` edits it in place.
    pub rename: TextEdit,
    /// The song whose name is being edited, if any.
    pub renaming: Option<SongId>,
    /// The song a confirm dialog will move to Recently Deleted when accepted.
    pub pending_archive: Option<SongId>,
    /// Drag-to-reorder state for the bottom-aligned section outline.
    pub section_reorder: Reorder,
    /// A restore or empty action in Recently Deleted, so buttons cannot double-fire.
    pub recovery_write: Option<RecoveryWrite>,
    pub(crate) archive_write: Option<ArchiveWrite>,
    /// The song or section row whose context menu is open.
    pub menu: Option<RowMenu>,
    /// The scan's clock snapshot, so row meta ("Created 2 days ago") is deterministic per frame.
    pub now: OffsetDateTime,
    /// A scan has landed (or failed) at least once.
    pub loaded: bool,
    /// A scan is in flight.
    pub scanning: bool,
    /// Generation fence for the in-flight scan (engineering standard 14).
    pub generation: u64,
    /// Import, sweep and scan reports from the last launch attempt, plus any failure to show.
    pub launch: LaunchHealth,
}

impl Default for Library {
    fn default() -> Self {
        Self {
            songs: Vec::new(),
            recently_deleted: Vec::new(),
            search: TextEdit::default(),
            rename: TextEdit::default(),
            renaming: None,
            pending_archive: None,
            section_reorder: Reorder::new().gap(ROW_GAP).landing(ReorderLanding::HalfRow),
            recovery_write: None,
            archive_write: None,
            menu: None,
            now: OffsetDateTime::now_utc(),
            loaded: false,
            scanning: false,
            generation: 0,
            launch: LaunchHealth::default(),
        }
    }
}

impl Library {
    pub(crate) fn archive_receipt(&self, id: SongId) -> Option<Arc<AtomicBool>> {
        self.archive_write
            .as_ref()
            .filter(|write| write.id == id)
            .map(|write| write.committed.clone())
    }

    /// The shell's sidebar body. The free [`view`] is the same entry point.
    pub fn view(&self, s: &AppState, cx: &mut Cx<AppState>, k: &Kit) -> El {
        let scale = cx.env().scale;
        let failure = launch::failure(&self.launch);

        // No songs at all: the shared empty state (search has nothing to filter). A failed launch
        // keeps its callout above the empty state so the failure is never silent.
        if self.songs.is_empty() {
            let mut empty = col().key("library").w_full().h_full();
            if let Some(detail) = &failure {
                empty = empty.child(launch_callout(k, detail));
            }
            return empty.child(chrome::empty_state(
                k,
                chrome::EmptyState {
                    key: "library-empty",
                    icon: Some(&chrome::icons::SONG),
                    title: copy::EMPTY_LIBRARY_TITLE,
                    hint: copy::EMPTY_LIBRARY_HINT,
                    action: Some(
                        col()
                            .items_center()
                            .gap(8.0)
                            .child(new_song_button(k))
                            .child(
                                Button::new("Import Screenshot…")
                                    .control_size(ControlSize::Small)
                                    .on_press(crate::ui::import::choose)
                                    .build(k)
                                    .key("library-import"),
                            ),
                    ),
                },
            ));
        }

        let visible = self.filtered();
        let selected = s.selection.song_id();

        let mut sidebar = Sidebar::new()
            .label("Songs and sections")
            .inset(space::S2)
            .header_gap(space::S1)
            .header_padding(space::S2, space::S2)
            .row_gap(ROW_GAP)
            .header(search_field(self, k));
        if let Some(detail) = &failure {
            sidebar = sidebar.header(launch_callout(k, detail));
        }
        let mut sidebar = sidebar.header(songs_header(k, visible.len()));

        for summary in &visible {
            sidebar = sidebar.child(song_row(self, k, summary, selected));
        }
        if visible.is_empty() {
            sidebar = sidebar.child(no_results(k, &self.search.text));
        }

        // The outline is the loaded document's, and only while it is the selected song's.
        // It lives in the sidebar footer, so the section list stays bottom-aligned instead of
        // floating directly under a short song list.
        let doc = s.doc.song.as_ref().filter(|song| Some(song.id) == selected);
        if let Some(song) = doc {
            let sections = song.sections();
            let mut outline = col()
                .key("library-sections")
                .role("list")
                .label(copy::SECTIONS_HEADER)
                .focus_group()
                .focus_follows()
                .w_full()
                .gap(ROW_GAP)
                // A long outline scrolls instead of crowding the songs out of the sidebar.
                .max_h(SECTIONS_MAX_H)
                .scroll(ScrollSpec::default())
                .child(chrome::hairline(k, scale).key("library-songs-rule"))
                .child(list_header(
                    k,
                    "library-sections-header",
                    copy::SECTIONS_HEADER,
                    "library-section-count",
                    sections.len(),
                ));
            for (index, section) in sections.iter().enumerate() {
                outline = outline.child(section_row(s, k, song.id, section, index, sections.len()));
            }
            sidebar = sidebar.footer(outline.child(add_section(k)));
        }

        sidebar.build(k)
    }

    /// Active songs matching the search, newest first. Case-insensitive; the song title and
    /// the artist both match, so typing an artist finds every song credited to them.
    fn filtered(&self) -> Vec<&SongSummary> {
        let query = self.search.text.trim().to_lowercase();
        self.songs
            .iter()
            .filter(|row| song_matches(&row.name, row.artist.as_deref(), &query))
            .collect()
    }
}

/// The shell's entry point: `library::view(s, cx, k)`.
pub fn view(s: &AppState, cx: &mut Cx<AppState>, k: &Kit) -> El {
    s.library.view(s, cx, k)
}

/// The row context menu, for the shell's root overlay layer (never a row child: the sidebar's
/// scroll and clip would cut a menu near the bottom of the list).
pub fn layer(s: &AppState, k: &Kit) -> Vec<El> {
    let Some(menu) = s.library.menu else {
        return Vec::new();
    };
    // The row can leave the projection while the menu is open (delete, a scan landing). A stale
    // target renders nothing rather than a menu acting on a row that is gone.
    let valid = match menu.target {
        RowTarget::Song(id) => s.library.songs.iter().any(|row| row.id == id),
        RowTarget::Section { song, section } => s
            .doc
            .song
            .as_ref()
            .is_some_and(|doc| doc.id == song && doc.section(section).is_some()),
    };
    if !valid {
        return Vec::new();
    }

    let key = row_menu_key(menu.menu, menu.target);
    let mut builder = Menu::new(key).open(true).on_close(|s: &mut AppState| {
        s.library.menu = None;
    });
    if let RowMenuAnchor::Point(point) = menu.anchor {
        builder = builder.at(point.x, point.y);
    }
    match menu.target {
        RowTarget::Song(id) => {
            builder = builder
                .item(
                    MenuItem::new("Rename…")
                        .key("song-context-rename")
                        .on_select_tx(move |s: &mut AppState, tx: &mut Tx| {
                            s.library.menu = None;
                            begin_rename(s, tx, id);
                        }),
                )
                .item(
                    MenuItem::new(DELETE_SONG)
                        .key("song-context-archive")
                        .danger(true)
                        .on_select(move |s: &mut AppState| {
                            s.library.menu = None;
                            request_archive(s, id);
                        }),
                );
        }
        RowTarget::Section { song, section } => {
            let (section_index, section_count) = s
                .doc
                .song
                .as_ref()
                .filter(|doc| doc.id == song)
                .map(|doc| {
                    let sections = doc.sections();
                    (
                        sections.iter().position(|view| view.id == section),
                        sections.len(),
                    )
                })
                .unwrap_or((None, 0));
            builder = builder
                .item(
                    MenuItem::new("Edit Section…")
                        .key("section-context-edit")
                        .on_select_tx(move |s: &mut AppState, tx: &mut Tx| {
                            s.library.menu = None;
                            crate::ui::details::edit_section(s, section);
                            tx.focus("section-title", true);
                        }),
                )
                .item(
                    MenuItem::new("Duplicate Section")
                        .key("section-context-duplicate")
                        .on_select_tx(move |s: &mut AppState, tx: &mut Tx| {
                            s.library.menu = None;
                            duplicate_section(s, tx, section);
                        }),
                );
            if let Some(index) = section_index {
                if index > 0 {
                    builder = builder.item(
                        MenuItem::new("Move Section Up")
                            .key("section-context-move-up")
                            .on_select_tx(move |s: &mut AppState, tx: &mut Tx| {
                                s.library.menu = None;
                                move_section_to_index(s, tx, section, index - 1);
                            }),
                    );
                }
                if index + 1 < section_count {
                    builder = builder.item(
                        MenuItem::new("Move Section Down")
                            .key("section-context-move-down")
                            .on_select_tx(move |s: &mut AppState, tx: &mut Tx| {
                                s.library.menu = None;
                                move_section_to_index(s, tx, section, index + 1);
                            }),
                    );
                }
            }
            builder = builder.item(
                MenuItem::new("Delete Section")
                    .key("section-context-delete")
                    .danger(true)
                    .on_select(move |s: &mut AppState| {
                        s.library.menu = None;
                        let _ = stage_section(s, song, section);
                    }),
            );
        }
    }

    let mut layer = Vec::new();
    builder.build_overlay(k, &mut layer);
    layer
}

/// Closes an open row menu. Returns whether one was open, so the key map consumes the Escape that
/// dismissed it instead of falling through to the transport.
pub fn dismiss_menu(s: &mut AppState) -> bool {
    s.library.menu.take().is_some()
}

fn song_matches(name: &str, artist: Option<&str>, query_lower: &str) -> bool {
    query_lower.is_empty()
        || name.to_lowercase().contains(query_lower)
        || artist.is_some_and(|artist| artist.to_lowercase().contains(query_lower))
}

// ---------------------------------------------------------------------------------------------
// Loading
// ---------------------------------------------------------------------------------------------

/// Starts the launch scan once: idempotent, worker-only filesystem work, landed through
/// `update_if` behind a generation fence.
///
/// Call it from `AppSpec::poll`; it returns whether it started a scan (so `poll` can report a
/// visible change). No handle (tests, scenes) is a cheap no-op.
pub fn ensure_loaded(s: &mut AppState, tx: &mut Tx) -> bool {
    launch::ensure_loaded(s, tx)
}

/// Re-runs the launch pipeline after a visible failure. The import skips documents already on
/// disk, so a retry never rewrites an existing `song.json`.
pub fn retry_launch(s: &mut AppState, tx: &mut Tx) {
    launch::retry_launch(s, tx);
}

// ---------------------------------------------------------------------------------------------
// Handlers
// ---------------------------------------------------------------------------------------------

/// A new "Untitled Song": one `Verse 1`, bpm 88, 4/4, selected with its name focused for
/// Finder-style rename. The document is written on a worker; the row appears immediately.
pub fn create_song(s: &mut AppState, tx: &mut Tx) {
    if !can_open_song(s, tx) {
        return;
    }
    let id = SongId::new_v4();
    let song = draft_song(id, format_timestamp(OffsetDateTime::now_utc()));
    let summary = SongSummary::from_song(&song);

    s.library.search.clear();
    s.library.songs.insert(0, summary);
    s.selection = Selection::Song(id);

    s.library.rename = TextEdit::new(song.name.clone());
    s.library.rename.focused = true;
    s.library.rename.set_selection(0, song.name.len());
    s.library.renaming = Some(id);

    sheet::create(s, tx, song);
}

/// Focuses a song's name for inline rename. Ignored while another rename is open.
pub fn begin_rename(s: &mut AppState, _tx: &mut Tx, id: SongId) {
    if s.library.renaming.is_some() {
        return;
    }
    let Some(summary) = s.library.songs.iter().find(|row| row.id == id) else {
        return;
    };
    let name = summary.name.clone();
    s.library.rename = TextEdit::new(name.clone());
    s.library.rename.focused = true;
    s.library.rename.set_selection(0, name.len());
    s.library.renaming = Some(id);
}

/// Fold the open song's summary fields back into the sidebar projection.
///
/// The projection is built once by the launch scan; edits made afterwards (Song details, a
/// rename through the sheet) must show up immediately rather than after a relaunch or a song
/// switch. Only the fields a row reads are copied — the document stays the source of truth.
pub fn sync_open_summary(s: &mut AppState) {
    let Some(song) = s.doc.song.as_ref() else {
        return;
    };
    let Some(row) = s.library.songs.iter_mut().find(|row| row.id == song.id) else {
        return;
    };
    row.name.clone_from(&song.name);
    row.artist.clone_from(&song.artist);
}

/// Return in the rename field: trims and commits; a blank name keeps the old one (Finder-style).
pub fn commit_rename(s: &mut AppState, tx: &mut Tx) {
    let Some(id) = s.library.renaming.take() else {
        return;
    };
    s.library.rename.focused = false;
    let name = s.library.rename.text.trim().to_owned();
    if name.is_empty() {
        return;
    }
    let Some(summary) = s.library.songs.iter_mut().find(|row| row.id == id) else {
        return;
    };
    if summary.name == name {
        return;
    }
    summary.name = name.clone();
    if let Some(song) = s.doc.song.as_mut().filter(|song| song.id == id) {
        song.name = name;
        save::mark_dirty(s, tx);
        save::flush(s, tx);
    } else {
        rename_on_disk(s, id, name);
        if s.doc.pending_song == Some(id) {
            // Replace the read already in flight with one ordered after the rename.
            sheet::load(s, tx, id);
        }
    }
}

/// Escape in the rename field: no change reaches the projection or the disk.
pub fn cancel_rename(s: &mut AppState, _tx: &mut Tx) {
    s.library.renaming = None;
    s.library.rename.focused = false;
}

/// Records the row to delete and raises the shared confirmation dialog.
pub fn request_archive(s: &mut AppState, id: SongId) {
    if s.library.archive_write.is_some() || !s.library.songs.iter().any(|row| row.id == id) {
        return;
    }
    s.library.pending_archive = Some(id);
    s.overlays.open(OverlayKey::ConfirmArchive);
}

/// The confirm dialog's accepted arm.
pub fn archive_pending(s: &mut AppState, tx: &mut Tx) {
    let Some(id) = s.library.pending_archive.take() else {
        return;
    };
    archive_song(s, tx, id);
}

/// Selects a song, reloads the sheet, and clears any rename in progress.
fn select_song(s: &mut AppState, tx: &mut Tx, id: SongId) -> bool {
    if s.library
        .archive_write
        .as_ref()
        .is_some_and(|write| write.id == id)
        || !can_open_song(s, tx)
    {
        return false;
    }
    if s.library.renaming.is_some_and(|renaming| renaming != id) {
        cancel_rename(s, tx);
    }
    s.selection = Selection::Song(id);
    sheet::load(s, tx, id);
    true
}

pub(super) fn capture_blocks_navigation(s: &AppState) -> bool {
    let capture = &s.console.capture;
    capture.is_busy() || matches!(capture, crate::ui::console::Capture::Starting { .. })
}

pub(super) fn can_open_song(s: &AppState, tx: &mut Tx) -> bool {
    if capture_blocks_navigation(s) {
        tx.announce(copy::ANNOUNCE_SONG_OPEN_BLOCKED, rune::LiveRegion::Polite);
        return false;
    }
    true
}

/// Selects one section; the sheet owns the text, this only drives the outline and console.
fn select_section(s: &mut AppState, song: SongId, section: SectionId) {
    s.selection = Selection::Section { song, section };
}

/// Finder-like: a secondary press selects the row it targets before its menu opens, so the menu
/// always acts on the row under the pointer.
fn open_song_menu(s: &mut AppState, tx: &mut Tx, id: SongId, point: Option<PointerPress>) {
    if !select_song(s, tx, id) {
        return;
    }
    // One menu at a time across the two panes; a press elsewhere is usually swallowed by the
    // open modal first, so this is a state-level backstop.
    s.console.take_context = None;
    s.library.menu = Some(RowMenu {
        menu: SONG_MENU,
        target: RowTarget::Song(id),
        anchor: point.map_or(RowMenuAnchor::Trigger, RowMenuAnchor::Point),
    });
}

fn open_section_menu(s: &mut AppState, song: SongId, section: SectionId, point: PointerPress) {
    select_section(s, song, section);
    s.console.take_context = None;
    s.library.menu = Some(RowMenu {
        menu: SECTION_MENU,
        target: RowTarget::Section { song, section },
        anchor: RowMenuAnchor::Point(point),
    });
}

/// Stages the row's section in the editor draft and raises the shared delete confirm (the delete
/// verb acts on the draft, and the domain refuses the last section). Returns whether the confirm
/// was raised, so the key map can fall through when it was refused (the last section).
pub(crate) fn stage_section(s: &mut AppState, song: SongId, section: SectionId) -> bool {
    let Some(target) = s
        .doc
        .song
        .as_ref()
        .filter(|doc| doc.id == song)
        .and_then(|doc| doc.section(section))
    else {
        return false;
    };
    s.details.section = crate::ui::details::SectionDraft {
        section: Some(section),
        kind: target.kind,
        title: TextEdit::new(target.title.to_string()),
        title_edited: true,
    };
    crate::ui::details::request_delete_section(s)
}

/// Duplicate a section immediately after itself, carrying its lyrics and chords but not its takes.
fn duplicate_section(s: &mut AppState, tx: &mut Tx, id: SectionId) {
    let Some((song_id, kind, title)) = s.doc.song.as_ref().and_then(|song| {
        song.section(id)
            .map(|view| (song.id, view.kind, view.title.to_owned()))
    }) else {
        return;
    };
    crate::ui::save::flush(s, tx);
    let Some(song) = s.doc.song.as_mut() else {
        return;
    };
    let mark = crate::domain::SectionMark {
        id: Uuid::new_v4(),
        kind,
        title: duplicate_title(&title),
    };
    let Some(new_id) = song.duplicate_section(id, mark, Uuid::new_v4) else {
        return;
    };
    s.selection = Selection::Section {
        song: song_id,
        section: new_id,
    };
    crate::ui::sheet::refresh_structure(s);
    crate::ui::save::mark_dirty(s, tx);
    tx.announce(copy::ANNOUNCE_SECTION_DUPLICATED, LiveRegion::Polite);
}

/// Move a section to final index `to`; drag and the section menu share this path.
fn move_section_to_index(s: &mut AppState, tx: &mut Tx, id: SectionId, to: usize) {
    let Some(song_id) = s.doc.song.as_ref().map(|song| song.id) else {
        return;
    };
    let Some(from) = s
        .doc
        .song
        .as_ref()
        .and_then(|song| song.sections().iter().position(|view| view.id == id))
    else {
        return;
    };
    if from == to {
        return;
    }
    crate::ui::save::flush(s, tx);
    let Some(song) = s.doc.song.as_mut() else {
        return;
    };
    if !song.move_section(id, to) {
        return;
    }
    s.selection = Selection::Section {
        song: song_id,
        section: id,
    };
    crate::ui::sheet::refresh_structure(s);
    crate::ui::save::mark_dirty(s, tx);
    tx.announce(copy::ANNOUNCE_SECTION_MOVED, LiveRegion::Polite);
}

fn duplicate_title(title: &str) -> String {
    let title = title.trim();
    if title.is_empty() {
        "Section copy".to_owned()
    } else {
        format!("{title} copy")
    }
}

/// Focus the library search field.
pub fn focus_search(tx: &mut Tx) {
    tx.focus("song-search", true);
}

// ---------------------------------------------------------------------------------------------
// Worker helpers
// ---------------------------------------------------------------------------------------------

/// The domain document a new song starts from: `Verse 1` with a real id, bpm 88, 4/4.
fn draft_song(id: SongId, created_at: Timestamp) -> Song {
    let mut song = Song::new(id, copy::UNTITLED_SONG, created_at);
    // `Song::new` synthesizes the invariant section with the nil id; the store needs a real one.
    song.lines.clear();
    song.ensure_one_section_with(SectionId::new_v4());
    if let Some(first) = song.lines.first_mut() {
        first.id = LineId::new_v4();
    }
    song
}

fn rename_on_disk(s: &mut AppState, id: SongId, name: String) {
    with_store(s, move |store| {
        let mut song = store.load(id)?;
        song.name = name;
        store.save(&song)
    });
}

/// Runs a document mutation in order with saves and loads.
///
/// The store is the document's injected one when a test or scene supplied it (so a unit test can
/// never reach the real container), else [`Store::open`]. With no worker queue — unit tests and
/// scenes — the same work runs inline.
fn with_store(
    s: &mut AppState,
    work: impl FnOnce(&Store) -> Result<(), StoreError> + Send + 'static,
) {
    let store = sheet::store(s);
    let work = move || work(&store.ok_or(StoreError::NoDataDir)?);
    let Some(handle) = s.handle.clone() else {
        if let Err(err) = work() {
            s.error = Some(AppError {
                kind: ErrorKind::Store,
                detail: err.to_string(),
            });
        }
        return;
    };
    if let Err(work) = s.doc.enqueue(move || {
        if let Err(err) = work() {
            handle.update_if(move |s: &mut AppState, _tx: &mut Tx| {
                s.error = Some(AppError {
                    kind: ErrorKind::Store,
                    detail: err.to_string(),
                });
                true
            });
        }
    }) {
        work();
    }
}

// ---------------------------------------------------------------------------------------------
// Chrome
// ---------------------------------------------------------------------------------------------

fn new_song_button(k: &Kit) -> El {
    Button::new(copy::NEW_SONG)
        .control_size(ControlSize::Small)
        .on_press(create_song)
        .build(k)
        .key("library-new-song")
}

/// The launch failure callout: the full detail from the worker plus a Retry that clears the
/// health state and re-runs import → sweep → scan. It sits in the sidebar so a failed launch is
/// visible even when the scan produced no rows.
fn launch_callout(k: &Kit, detail: &str) -> El {
    row()
        .key("library-launch-callout")
        .w_full()
        .px(space::S1)
        .py(space::S1)
        .child(
            Callout::danger()
                .title(copy::LIBRARY_LOAD_FAILED)
                .description(detail)
                .role("alert")
                .action(
                    Button::new(copy::RETRY)
                        .control_size(ControlSize::Small)
                        .on_press(retry_launch)
                        .build(k)
                        .key("library-retry"),
                )
                .build(k)
                .w_full(),
        )
}

fn search_field(library: &Library, k: &Kit) -> El {
    let mut field = TextInput::new(&library.search)
        .height(metrics::SEARCH_H)
        .width(None)
        .leading_icon(k.glyph.search)
        .placeholder(SEARCH_PLACEHOLDER)
        .label(SEARCH_PLACEHOLDER)
        .on_edit(|s: &mut AppState| &mut s.library.search)
        .on_key(|s: &mut AppState, ev: &rune::KeyEvent, tx: &mut Tx| {
            if ev.key == Key::Escape {
                s.library.search.focused = false;
                tx.focus("sidebar-list", true);
                true
            } else {
                false
            }
        });
    // The clear affordance only exists while there is something to clear (macOS hides it too).
    if !library.search.text.is_empty() {
        field = field.clear_button();
    }
    field
        .build(k)
        // `Tx::focus` lands on the first focusable child: the editor inside the box.
        .key("song-search")
}

fn songs_header(k: &Kit, count: usize) -> El {
    list_header(
        k,
        "library-songs-header",
        copy::SONGS_HEADER,
        "library-song-count",
        count,
    )
    .child(
        IconButton::new(&PLUS)
            .variant(IconButtonVariant::GhostMuted)
            .control_size(ControlSize::Small)
            .label(copy::NEW_SONG)
            .help(copy::NEW_SONG)
            .on_press(create_song)
            .build(k)
            .key("library-new-song"),
    )
}

fn list_header(k: &Kit, key: &str, label: &str, count_key: &str, count: usize) -> El {
    row()
        .key(key.to_owned())
        .w_full()
        .h(HEADER_H)
        .px(space::S1)
        .gap(space::S1)
        .center_y()
        .child(
            text(label)
                .font(theme::type_::section(k))
                .color(k.c.text_faint)
                .grow(1.0)
                .a11y_hidden(),
        )
        .child(
            text(count.to_string())
                .key(count_key.to_owned())
                .font(theme::type_::meta(k))
                .color(k.c.text_faint)
                .a11y_hidden(),
        )
}

fn song_row(library: &Library, k: &Kit, summary: &SongSummary, selected: Option<SongId>) -> El {
    let id = summary.id;
    let mut builder = SidebarRow::new(summary.name.clone())
        .height(metrics::ROW_H_SONG)
        .title_style(theme::type_::row_title(k))
        .selected(selected == Some(id))
        .on_select(move |s: &mut AppState, tx: &mut Tx| {
            select_song(s, tx, id);
        })
        .on_double_click(move |s: &mut AppState, tx: &mut Tx| begin_rename(s, tx, id))
        .trailing(row_menu_button(library, k, id, &summary.name));
    // The artist is a second line only when the document has one, so uncredited songs keep
    // the single-line row. The kit also folds it into the row's accessible name ("Title, Artist").
    if let Some(artist) = summary
        .artist
        .as_deref()
        .map(str::trim)
        .filter(|artist| !artist.is_empty())
    {
        builder = builder.subtitle(artist);
    }
    if library.renaming == Some(id) {
        builder = builder.renaming(
            &library.rename,
            |s: &mut AppState| &mut s.library.rename,
            commit_rename,
            cancel_rename,
        );
    }
    builder
        .build(k)
        .key(format!("song-{id}"))
        .on_secondary_press(move |s: &mut AppState, point, tx| {
            open_song_menu(s, tx, id, Some(point));
        })
}

fn section_row(
    s: &AppState,
    k: &Kit,
    song: SongId,
    section: &SectionView<'_>,
    index: usize,
    count: usize,
) -> El {
    let id = section.id;
    let title = if section.title.trim().is_empty() {
        copy::UNTITLED_SECTION.to_owned()
    } else {
        section.title.to_string()
    };
    SidebarRow::new(title)
        .avatar(
            el().w(metrics::SECTION_TICK_W)
                .h(metrics::SECTION_TICK_H)
                .radius(metrics::SECTION_TICK_W / 2.0)
                .fill(theme::section_color(section.kind, k.dark))
                .a11y_hidden(),
        )
        .height(metrics::ROW_H_SECTION)
        .title_style(theme::type_::label(k))
        .detail(section.kind.display_name())
        .selected(section_selected(s, song, id))
        .reorder_tx(
            &s.library.section_reorder,
            index,
            count,
            |s: &mut AppState| &mut s.library.section_reorder,
            move |s: &mut AppState, _from, to, tx: &mut Tx| {
                move_section_to_index(s, tx, id, to);
            },
        )
        .on_select(move |s: &mut AppState, _tx: &mut Tx| select_section(s, song, id))
        .build(k)
        .key(format!("section-{id}"))
        .on_secondary_press(move |s: &mut AppState, point, _tx| {
            open_section_menu(s, song, id, point);
        })
}

/// A song row also counts as selecting its first section until one is picked explicitly.
fn section_selected(s: &AppState, song: SongId, id: SectionId) -> bool {
    match s.selection {
        Selection::Section {
            song: selected_song,
            section: selected,
        } => selected_song == song && selected == id,
        Selection::Song(selected) => selected == song && first_section(s, song) == Some(id),
        Selection::None => false,
    }
}

fn first_section(s: &AppState, song: SongId) -> Option<SectionId> {
    s.doc
        .song
        .as_ref()
        .filter(|doc| doc.id == song)
        .and_then(|doc| doc.sections().first().map(|first| first.id))
}

/// The row's overflow control: it opens the row's context menu, anchored at the button.
///
/// It used to archive on press, which read as a one-click destructive action in a list where the
/// button means "more". The menu is the same one a secondary press raises, so the row has one
/// set of commands however it is opened. The trigger is keyed by the menu's element key, so a
/// keyboard or VoiceOver press lands on the button and Escape hands focus back to it.
fn row_menu_button(library: &Library, k: &Kit, id: SongId, name: &str) -> El {
    let open = library
        .menu
        .is_some_and(|menu| menu.target == RowTarget::Song(id));
    let trigger = IconButton::new(&chrome::icons::MORE)
        .variant(IconButtonVariant::GhostMuted)
        .control_size(ControlSize::Small)
        .label(format!("More actions for “{name}”"))
        .help("More actions")
        .expanded(open)
        .on_press(move |s: &mut AppState, tx: &mut Tx| {
            open_song_menu(s, tx, id, None);
        })
        .build(k)
        .key(format!("song-{id}-menu"))
        .press_on_return();
    Menu::new(row_menu_key(SONG_MENU, RowTarget::Song(id)))
        .open(open)
        .trigger(trigger)
        .build_trigger(k)
}

fn add_section(k: &Kit) -> El {
    Button::new(format!("+ {}", copy::ADD_SECTION))
        .variant(ButtonVariant::GhostMuted)
        .control_size(ControlSize::Small)
        // The editor owns the draft (title follows the type until edited); opening the overlay
        // directly would leave an empty, unsaveable body.
        .on_press(|s: &mut AppState| crate::ui::details::open_section_editor(s))
        .build(k)
        .key("library-add-section")
        .w_full()
        .h(ADD_SECTION_H)
}

fn no_results(k: &Kit, query: &str) -> El {
    text(format!("No songs match “{}”", query.trim()))
        .key("library-no-results")
        .font(theme::type_::label(k))
        .color(k.c.text_faint)
        .px(space::S1)
        .py(space::S2)
}

// ---------------------------------------------------------------------------------------------
// Scenes
// ---------------------------------------------------------------------------------------------

/// `--scene empty`: the empty library, which `AppState::default` already is.
pub fn scene_empty(s: &mut AppState) {
    s.library = Library::default();
    s.selection = Selection::None;
    s.doc.song = None;
}

/// `--scene library`: six songs, "Half Light" selected with its four sections.
pub fn scene_library(s: &mut AppState) {
    let doc = crate::domain::fixtures::small_song();
    s.library = Library {
        songs: fixture_songs(),
        now: scene_now(),
        ..Library::default()
    };
    s.selection = Selection::Song(doc.id);
    s.doc.open(doc);
}

/// `--scene section-menu`: the loaded song's section menu, including duplicate and move actions.
pub fn scene_section_menu(s: &mut AppState) {
    scene_library(s);
    let Some(song) = s.doc.song.as_ref() else {
        return;
    };
    s.library.menu = Some(RowMenu {
        menu: SECTION_MENU,
        target: RowTarget::Section {
            song: song.id,
            section: song.sections()[1].id,
        },
        anchor: RowMenuAnchor::Point(PointerPress { x: 36.0, y: 250.0 }),
    });
}

/// `--scene library-launch-error`: a failed launch with its sidebar callout and Retry action.
pub fn scene_library_launch_error(s: &mut AppState) {
    scene_library(s);
    s.library.launch = LaunchHealth {
        sweep: Some(SweepReport {
            problems: vec!["quarantine CE7715B4: permission denied".to_owned()],
            ..SweepReport::default()
        }),
        ..LaunchHealth::default()
    };
}

fn scene_now() -> OffsetDateTime {
    parse_timestamp("2026-12-08T09:00:00Z").unwrap_or_else(OffsetDateTime::now_utc)
}

/// Fixed rows for the scenes: newest first, one of them the `small_song` fixture.
fn fixture_songs() -> Vec<SongSummary> {
    let mut songs: Vec<SongSummary> = [
        (
            0x0000_0000_0000_1301,
            "Night Drive",
            "2026-12-07T18:20:00Z",
            5usize,
        ),
        (
            0x0000_0000_0000_1302,
            "Paper Lantern",
            "2026-11-22T10:05:00Z",
            3,
        ),
        (
            0x0000_0000_0000_1303,
            "Static Bloom",
            "2026-11-14T21:40:00Z",
            2,
        ),
        (
            0x0000_0000_0000_1304,
            "Blue Hour",
            "2026-11-02T08:15:00Z",
            6,
        ),
        (
            0x0000_0000_0000_1305,
            "Slow Weather",
            "2026-10-18T16:30:00Z",
            1,
        ),
    ]
    .into_iter()
    .map(|(id, name, created_at, section_count)| SongSummary {
        id: Uuid::from_u128(id),
        name: name.to_owned(),
        artist: None,
        created_at: created_at.to_owned(),
        archived_at: None,
        section_count,
        take_count: 0,
    })
    .collect();
    // "Half Light" (2026-11-30) sorts second, and its document is the scene's outline.
    songs.insert(
        1,
        SongSummary::from_song(&crate::domain::fixtures::small_song()),
    );
    songs
}

#[cfg(test)]
#[path = "library/document_tests.rs"]
mod document_tests;

#[cfg(test)]
mod tests {
    use super::*;
    use rune::{Env, Runtime};

    fn runtime(state: AppState) -> Runtime<AppState> {
        let env = Env {
            system_dark: true,
            scale: 2.0,
        };
        let mut rt = Runtime::new(state, page, (232.0, 760.0), env);
        rt.frame(0.0);
        rt
    }

    fn page(s: &AppState, cx: &mut Cx<AppState>) -> El {
        let k = theme::kit(crate::ui::scheme(s), crate::ui::dark(s, cx));
        view(s, cx, k)
    }

    /// The whole window: row menus are mounted in the shell's root overlay layer, not the sidebar.
    fn shell_runtime(state: AppState) -> Runtime<AppState> {
        let env = Env {
            system_dark: true,
            scale: 2.0,
        };
        let mut rt = Runtime::new(state, crate::ui::shell::view, (1180.0, 760.0), env);
        rt.frame(0.0);
        rt
    }

    fn rect_centre(rt: &Runtime<AppState>, key: &str) -> (f32, f32) {
        let ([x, y, width, height], _) = rt
            .presented(key)
            .unwrap_or_else(|| panic!("{key} is not presented"));
        (x + width / 2.0, y + height / 2.0)
    }

    fn summary(id: u128, name: &str, created_at: &str, sections: usize) -> SongSummary {
        SongSummary {
            id: Uuid::from_u128(id),
            name: name.to_owned(),
            artist: None,
            created_at: created_at.to_owned(),
            archived_at: None,
            section_count: sections,
            take_count: 0,
        }
    }

    fn state_with(rows: Vec<SongSummary>) -> AppState {
        let mut s = AppState::default();
        s.library.songs = rows;
        s.library.now = scene_now();
        s
    }

    fn row_key(id: SongId) -> String {
        format!("song-{id}")
    }

    #[test]
    fn search_is_case_insensitive_across_the_name_and_artist() {
        let half = summary(1, "Half Light", "2026-12-01T00:00:00Z", 4);
        let night = summary(2, "Night Drive", "2026-12-02T00:00:00Z", 3);
        let chorus = summary(3, "Light Chorus", "2026-12-03T00:00:00Z", 2);
        let mut credited = summary(4, "Static Bloom", "2026-12-04T00:00:00Z", 1);
        credited.artist = Some("The Lantern Choir".to_owned());

        // Name matching, whatever the case.
        let mut s = state_with(vec![
            half.clone(),
            night.clone(),
            chorus.clone(),
            credited.clone(),
        ]);
        s.library.search.text = "LIGHT".to_owned();
        let rt = runtime(s);
        assert!(rt.find(&row_key(half.id)).is_some(), "Half Light matches");
        assert!(
            rt.find(&row_key(chorus.id)).is_some(),
            "Light Chorus matches"
        );
        assert!(
            rt.find(&row_key(night.id)).is_none(),
            "Night Drive is filtered out"
        );

        // An artist search finds the credited song even when its title does not match.
        let mut s = state_with(vec![
            half.clone(),
            night.clone(),
            chorus.clone(),
            credited.clone(),
        ]);
        s.library.search.text = "lantern".to_owned();
        let rt = runtime(s);
        assert!(
            rt.find(&row_key(credited.id)).is_some(),
            "the artist matches Static Bloom"
        );
        assert!(rt.find(&row_key(half.id)).is_none());

        // Only name and artist: a section title never pulls a song into the results.
        assert!(song_matches("Half Light", None, "light"));
        assert!(!song_matches("Static Bloom", None, "verse 1"));
        assert!(song_matches("Static Bloom", None, ""));
        assert!(song_matches(
            "Static Bloom",
            Some("The Lantern Choir"),
            "choir"
        ));
        assert!(!song_matches(
            "Static Bloom",
            Some("The Lantern Choir"),
            "verse 1"
        ));
    }

    #[test]
    fn song_row_shows_the_artist_only_when_present() {
        let mut s = state_with(vec![
            summary(1, "Half Light", "2026-12-01T00:00:00Z", 4),
            summary(2, "Static Bloom", "2026-12-02T00:00:00Z", 3),
        ]);
        s.library.songs[1].artist = Some("The Lantern Choir".to_owned());
        let rt = runtime(s);
        let artists = rt
            .elements()
            .into_iter()
            .filter(|element| element.text.as_deref() == Some("The Lantern Choir"))
            .count();
        assert_eq!(
            artists, 1,
            "only the credited row draws an artist subheading"
        );
    }

    #[test]
    fn create_song_seeds_verse_one_and_selects_it() {
        let mut s = state_with(vec![summary(1, "Half Light", "2026-12-01T00:00:00Z", 4)]);
        let mut tx = Tx::default();
        create_song(&mut s, &mut tx);

        assert_eq!(s.library.songs.len(), 2, "the new row is added");
        let created = s.library.songs[0].clone();
        assert_eq!(created.name, copy::UNTITLED_SONG);
        assert_eq!(created.section_count, 1);
        assert_eq!(s.library.search.text, "", "search clears so the row shows");
        assert!(matches!(s.selection, Selection::Song(id) if id == created.id));
        assert_eq!(s.library.renaming, Some(created.id), "name starts focused");
        assert_eq!(s.library.rename.text, copy::UNTITLED_SONG);

        // The document the row stands for carries the shipped defaults.
        let song = draft_song(created.id, "2026-12-08T09:00:00Z".to_owned());
        assert_eq!(song.sections().len(), 1);
        assert_eq!(song.sections()[0].title, "Verse 1");
        assert_ne!(song.sections()[0].id, SectionId::nil(), "a real section id");
        assert_eq!(song.bpm, Some(88));
        assert_eq!(song.time_signature.as_deref(), Some("4/4"));

        // The scene's row renders with the scripted key.
        let rt = runtime(s);
        assert!(rt.find(&row_key(created.id)).is_some());
    }

    #[test]
    fn rename_commits_on_return_and_reverts_on_blank() {
        let mut s = state_with(vec![summary(1, "Half Light", "2026-12-01T00:00:00Z", 4)]);
        let id = s.library.songs[0].id;
        let mut tx = Tx::default();

        begin_rename(&mut s, &mut tx, id);
        assert_eq!(s.library.renaming, Some(id));
        s.library.rename.text = "Half Life".to_owned();
        commit_rename(&mut s, &mut tx);
        assert_eq!(s.library.songs[0].name, "Half Life");
        assert!(s.library.renaming.is_none(), "Return ends the rename");

        begin_rename(&mut s, &mut tx, id);
        s.library.rename.text = "   ".to_owned();
        commit_rename(&mut s, &mut tx);
        assert_eq!(s.library.songs[0].name, "Half Life", "blank reverts");
        assert!(s.library.renaming.is_none());

        begin_rename(&mut s, &mut tx, id);
        s.library.rename.text = "Discarded".to_owned();
        cancel_rename(&mut s, &mut tx);
        assert_eq!(s.library.songs[0].name, "Half Life", "Escape reverts");
        assert!(s.library.renaming.is_none());
    }

    #[test]
    fn archive_removes_from_list_and_keeps_it_in_recently_deleted() {
        let kept = summary(2, "Night Drive", "2026-12-02T00:00:00Z", 3);
        let mut s = state_with(vec![
            summary(1, "Half Light", "2026-12-01T00:00:00Z", 4),
            kept.clone(),
        ]);
        let archived = s.library.songs[0].id;
        s.selection = Selection::Song(archived);
        let root = crate::testsupport::TempRoot::new("library-archive");
        let store = Store::with_root(root.path().join("Songs"));
        let song = draft_song(archived, s.library.songs[0].created_at.clone());
        store.create(&song).expect("seed archived song");
        s.doc.store = Some(store);

        request_archive(&mut s, archived);
        assert_eq!(s.library.pending_archive, Some(archived));
        assert!(s.overlays.is_open(OverlayKey::ConfirmArchive));
        archive_pending(&mut s, &mut Tx::default());

        assert_eq!(s.library.songs.len(), 1, "the row leaves the list");
        assert_eq!(
            s.library.recently_deleted.len(),
            1,
            "the row waits in Recently Deleted"
        );
        assert_eq!(s.selection, Selection::None);

        let rt = runtime(s);
        assert!(rt.find(&row_key(archived)).is_none());
        assert!(rt.find(&row_key(kept.id)).is_some());
        assert!(
            rt.find("library-archived").is_none(),
            "the sidebar has no deleted-count footer"
        );
    }

    #[test]
    fn search_field_is_twenty_six_points_with_a_six_point_radius() {
        let rt = runtime(state_with(vec![summary(
            1,
            "Half Light",
            "2026-12-01T00:00:00Z",
            4,
        )]));
        let field = rt
            .elements()
            .into_iter()
            .find(|el| el.key.as_deref() == Some("song-search"));
        let field = field.unwrap_or_else(|| panic!("the search field is mounted"));
        assert!(
            (field.rect[3] - metrics::SEARCH_H).abs() < 0.01,
            "26 pt tall"
        );
        assert!((field.radius - 6.0).abs() < 0.01, "6 pt corners");
    }

    #[test]
    fn library_scene_renders_six_songs_and_the_selected_outline() {
        let mut s = AppState::default();
        scene_library(&mut s);
        assert_eq!(s.library.songs.len(), 6);
        assert_eq!(s.selection.song_id(), Some(s.library.songs[1].id));
        let doc = s
            .doc
            .song
            .clone()
            .unwrap_or_else(|| panic!("scene loads the fixture"));
        let rt = runtime(s);

        for section in doc.sections() {
            assert!(
                rt.find(&format!("section-{}", section.id)).is_some(),
                "section {} is mounted",
                section.title
            );
        }
        for key in [
            "song-search",
            "library-songs-header",
            "library-new-song",
            "library-sections-header",
            "library-add-section",
            "library-songs-rule",
        ] {
            assert!(rt.find(key).is_some(), "{key} is not mounted");
        }

        // Six rows, the selected one exposed as selected to assistive tech.
        let rows = rt
            .elements()
            .into_iter()
            .filter(|el| el.role == "listitem" && el.key.as_deref() != Some("library-no-results"))
            .count();
        assert!(rows >= 10, "six songs plus four sections, got {rows}");
        let selected = rt
            .elements()
            .into_iter()
            .find(|el| el.key.as_deref() == Some(row_key(doc.id).as_str()));
        assert!(
            selected.is_some_and(|el| el.item_selected),
            "the selected song row is announced as selected"
        );
    }

    #[test]
    fn sections_outline_is_pinned_to_the_sidebar_bottom() {
        let mut s = AppState::default();
        scene_library(&mut s);
        let rt = runtime(s);

        let ([_, sidebar_y, _, sidebar_h], _) =
            rt.presented("sidebar").expect("the sidebar is mounted");
        let ([_, header_y, _, _], _) = rt
            .presented("library-sections-header")
            .expect("the sections header is mounted");
        let ([_, add_y, _, add_h], _) = rt
            .presented("library-add-section")
            .expect("Add section is mounted");

        assert!(
            header_y > sidebar_y + sidebar_h / 2.0,
            "the outline sits in the lower half of the sidebar"
        );
        assert!(
            sidebar_y + sidebar_h - (add_y + add_h) <= 8.5,
            "the outline ends at the sidebar's bottom padding"
        );
    }

    #[test]
    fn recently_deleted_songs_never_show_in_the_sidebar() {
        let mut s = AppState::default();
        scene_library(&mut s);
        s.library.recently_deleted = vec![summary(99, "Deleted", "2026-12-01T00:00:00Z", 1)];
        let rt = runtime(s);
        assert!(
            rt.find("library-archived").is_none(),
            "the sidebar has no deleted section or count"
        );

        let mut s = AppState::default();
        scene_empty(&mut s);
        let rt = runtime(s);
        assert!(rt.find("library-empty").is_some(), "the empty state mounts");
        assert!(rt.find("library-new-song").is_some(), "with its action");
        assert!(rt.find("song-search").is_none(), "no field without songs");
    }

    #[test]
    fn clicking_a_song_selects_it_and_clicking_a_section_selects_that_section() {
        let mut s = AppState::default();
        scene_library(&mut s);
        let songs = s.library.songs.clone();
        let other = &songs[0];
        let doc_song = s.doc.song.clone().unwrap_or_else(|| panic!("fixture"));
        let mut rt = runtime(s);

        rt.click(&row_key(other.id));
        assert_eq!(rt.state.selection, Selection::Song(other.id));

        // Re-select the fixture song; its outline mounts, and a section click takes over.
        rt.click(&row_key(doc_song.id));
        assert_eq!(rt.state.selection, Selection::Song(doc_song.id));
        let sections = doc_song.sections();
        let section = &sections[2];
        rt.click(&format!("section-{}", section.id));
        assert_eq!(
            rt.state.selection,
            Selection::Section {
                song: doc_song.id,
                section: section.id
            }
        );
    }

    /// The end-to-end right-click: a secondary click on a song row selects it and mounts the
    /// song menu in the root overlay layer with both items.
    /// The row's overflow button is "more", not "delete": it raises the same menu as a
    /// secondary press and stages nothing until an item is chosen.
    #[test]
    fn the_row_overflow_button_opens_the_song_menu_instead_of_deleting() {
        let mut s = AppState::default();
        scene_library(&mut s);
        let target = s.library.songs[0].id;
        let mut rt = shell_runtime(s);

        rt.click(&format!("song-{target}-menu"));
        rt.frame(0.0);
        rt.frame(0.0);

        assert_eq!(
            rt.state.library.menu.map(|menu| menu.target),
            Some(RowTarget::Song(target)),
            "the overflow button opens the row's menu"
        );
        assert!(
            matches!(
                rt.state.library.menu,
                Some(RowMenu {
                    anchor: RowMenuAnchor::Trigger,
                    ..
                })
            ),
            "the overflow button anchors the menu to itself, not a pointer point"
        );
        assert!(
            rt.find("song-context-archive").is_some(),
            "the menu is mounted"
        );
        assert!(
            rt.state.library.pending_archive.is_none(),
            "opening the menu stages no delete"
        );
        assert!(
            !rt.state.overlays.is_open(OverlayKey::ConfirmArchive),
            "no confirm before an item is chosen"
        );
        assert!(
            rt.state.library.songs.iter().any(|row| row.id == target),
            "the row is still in the list"
        );
    }

    #[test]
    fn right_click_on_a_song_selects_it_and_opens_the_song_menu() {
        let mut s = AppState::default();
        scene_library(&mut s);
        let target = s.library.songs[0].id;
        let mut rt = shell_runtime(s);

        let (x, y) = rt
            .find(&row_key(target))
            .unwrap_or_else(|| panic!("the song row is mounted"));
        rt.secondary_down(x, y);
        rt.secondary_up(x, y);
        rt.frame(0.0);
        rt.frame(0.0);

        assert!(
            matches!(rt.state.selection, Selection::Song(id) if id == target),
            "the right-clicked row is selected"
        );
        assert_eq!(
            rt.state.library.menu.map(|menu| menu.target),
            Some(RowTarget::Song(target)),
            "the menu state names the row"
        );
        assert!(
            matches!(
                rt.state.library.menu,
                Some(RowMenu {
                    anchor: RowMenuAnchor::Point(_),
                    ..
                })
            ),
            "a secondary press keeps the press point as its fallback anchor"
        );
        for key in ["song-context-rename", "song-context-archive"] {
            assert!(rt.find(key).is_some(), "{key} is mounted");
        }
        assert!(
            rt.state.library.songs.iter().any(|row| row.id == target),
            "the menu never deletes on open"
        );
    }

    #[test]
    fn right_click_on_a_section_selects_it_and_opens_the_section_menu() {
        let mut s = AppState::default();
        scene_library(&mut s);
        let song = s.doc.song.clone().unwrap_or_else(|| panic!("fixture"));
        let section = song.sections()[1].id;
        let mut rt = shell_runtime(s);

        let (x, y) = rt
            .find(&format!("section-{section}"))
            .unwrap_or_else(|| panic!("the section row is mounted"));
        rt.secondary_down(x, y);
        rt.secondary_up(x, y);
        rt.frame(0.0);
        rt.frame(0.0);

        assert_eq!(
            rt.state.selection,
            Selection::Section {
                song: song.id,
                section
            },
            "the right-clicked section is selected"
        );
        assert_eq!(
            rt.state.library.menu.map(|menu| menu.target),
            Some(RowTarget::Section {
                song: song.id,
                section
            })
        );
        for key in [
            "section-context-edit",
            "section-context-duplicate",
            "section-context-move-up",
            "section-context-move-down",
            "section-context-delete",
        ] {
            assert!(rt.find(key).is_some(), "{key} is mounted");
        }
    }

    #[test]
    fn section_menu_duplicates_the_section_after_itself() {
        let mut s = AppState::default();
        scene_library(&mut s);
        let song = s.doc.song.clone().unwrap_or_else(|| panic!("fixture"));
        let source = song.sections()[1].id;
        s.library.menu = Some(RowMenu {
            menu: SECTION_MENU,
            target: RowTarget::Section {
                song: song.id,
                section: source,
            },
            anchor: RowMenuAnchor::Point(PointerPress { x: 40.0, y: 200.0 }),
        });
        let mut rt = shell_runtime(s);

        rt.click("section-context-duplicate");
        rt.frame(0.0);

        let doc = rt.state.doc.song.as_ref().expect("the document");
        let sections = doc.sections();
        assert_eq!(sections.len(), 5, "the duplicate is inserted");
        assert_eq!(sections[2].title, "Pre-Chorus copy");
        assert_eq!(sections[2].lines.len(), sections[1].lines.len());
        for (copy, original) in sections[2].lines.iter().zip(sections[1].lines.iter()) {
            assert_eq!(copy.lyrics, original.lyrics);
            assert_eq!(copy.chords, original.chords);
        }
        assert_eq!(rt.state.doc.anchors.len(), 5, "the sheet outline follows");
        assert_eq!(
            rt.state.selection,
            Selection::Section {
                song: song.id,
                section: sections[2].id
            }
        );
    }

    #[test]
    fn section_menu_move_up_reorders_the_sheet_outline() {
        let mut s = AppState::default();
        scene_library(&mut s);
        let song = s.doc.song.clone().unwrap_or_else(|| panic!("fixture"));
        let moved = song.sections()[2].id;
        s.library.menu = Some(RowMenu {
            menu: SECTION_MENU,
            target: RowTarget::Section {
                song: song.id,
                section: moved,
            },
            anchor: RowMenuAnchor::Point(PointerPress { x: 40.0, y: 200.0 }),
        });
        let mut rt = shell_runtime(s);

        rt.click("section-context-move-up");
        rt.frame(0.0);

        let doc = rt.state.doc.song.as_ref().expect("the document");
        assert_eq!(doc.sections()[1].id, moved);
        assert_eq!(
            rt.state.doc.anchors[1].id, moved,
            "the lyric outline reflects the new order"
        );
        let text = &rt.state.doc.text;
        assert!(
            text.find("And the room keeps its own time.")
                .unwrap_or(usize::MAX)
                < text.find("Half light, half light —").unwrap_or(0),
            "the lyric text follows the section order"
        );
    }

    #[test]
    fn dragging_a_section_row_reorders_the_lyrics() {
        let mut s = AppState::default();
        scene_library(&mut s);
        let order: Vec<_> = s
            .doc
            .song
            .as_ref()
            .expect("fixture")
            .sections()
            .iter()
            .map(|section| section.id)
            .collect();
        let (source, target) = (order[0], order[2]);
        let mut rt = shell_runtime(s);

        let from = rect_centre(&rt, &format!("section-{source}"));
        let to = rect_centre(&rt, &format!("section-{target}"));
        rt.pointer_down(from.0, from.1);
        for step in 1..=8 {
            let t = step as f32 / 8.0;
            rt.pointer_move(from.0 + (to.0 - from.0) * t, from.1 + (to.1 - from.1) * t);
            rt.frame(0.0);
        }
        rt.pointer_up(to.0, to.1);
        rt.frame(0.0);

        let doc = rt.state.doc.song.as_ref().expect("the document");
        let moved: Vec<_> = doc.sections().iter().map(|section| section.id).collect();
        assert_eq!(
            moved,
            vec![order[1], order[2], order[0], order[3]],
            "the dragged section lands at index 2"
        );
    }

    /// The menu truants: Rename focuses the row's inline field, Delete goes through the confirm.
    #[test]
    fn song_menu_items_rename_and_delete_through_their_flows() {
        let mut s = AppState::default();
        scene_library(&mut s);
        let target = s.library.songs[0].id;
        s.library.menu = Some(RowMenu {
            menu: SONG_MENU,
            target: RowTarget::Song(target),
            anchor: RowMenuAnchor::Point(PointerPress { x: 40.0, y: 120.0 }),
        });
        let mut rt = shell_runtime(s);
        rt.click("song-context-rename");
        rt.frame(0.0);
        assert_eq!(rt.state.library.renaming, Some(target), "Rename opens it");
        assert!(
            rt.state.library.menu.is_none(),
            "choosing an item closes the menu"
        );

        let mut s = AppState::default();
        scene_library(&mut s);
        let target = s.library.songs[0].id;
        s.library.menu = Some(RowMenu {
            menu: SONG_MENU,
            target: RowTarget::Song(target),
            anchor: RowMenuAnchor::Point(PointerPress { x: 40.0, y: 120.0 }),
        });
        let mut rt = shell_runtime(s);
        rt.click("song-context-archive");
        rt.frame(0.0);
        assert_eq!(rt.state.library.pending_archive, Some(target));
        assert!(
            rt.state.overlays.is_open(OverlayKey::ConfirmArchive),
            "Delete raises the shared confirm, not an immediate delete"
        );
    }

    /// The section menu's Delete stages the row's section in the editor draft and raises the
    /// confirm; Edit opens the section editor on the same section.
    #[test]
    fn section_menu_items_edit_and_delete_through_their_flows() {
        let mut s = AppState::default();
        scene_library(&mut s);
        let song = s.doc.song.clone().unwrap_or_else(|| panic!("fixture"));
        let section = song.sections()[1].id;
        s.library.menu = Some(RowMenu {
            menu: SECTION_MENU,
            target: RowTarget::Section {
                song: song.id,
                section,
            },
            anchor: RowMenuAnchor::Point(PointerPress { x: 40.0, y: 200.0 }),
        });
        let mut rt = shell_runtime(s);
        rt.click("section-context-edit");
        rt.frame(0.0);
        assert_eq!(rt.state.details.section.section, Some(section));
        assert!(rt.state.overlays.is_open(OverlayKey::SectionEditor));
        assert!(rt.state.library.menu.is_none());

        let mut s = AppState::default();
        scene_library(&mut s);
        let song = s.doc.song.clone().unwrap_or_else(|| panic!("fixture"));
        let section = song.sections()[1].id;
        s.library.menu = Some(RowMenu {
            menu: SECTION_MENU,
            target: RowTarget::Section {
                song: song.id,
                section,
            },
            anchor: RowMenuAnchor::Point(PointerPress { x: 40.0, y: 200.0 }),
        });
        let mut rt = shell_runtime(s);
        rt.click("section-context-delete");
        rt.frame(0.0);
        assert_eq!(rt.state.details.pending_delete, Some(section));
        assert!(
            rt.state.overlays.is_open(OverlayKey::ConfirmDeleteSection),
            "Delete asks first"
        );
        assert_eq!(
            rt.state.doc.song.as_ref().map(|doc| doc.sections().len()),
            Some(song.sections().len()),
            "nothing is deleted before the confirm"
        );
    }

    #[test]
    fn a_stale_menu_target_renders_nothing() {
        let mut s = AppState::default();
        scene_library(&mut s);
        s.library.menu = Some(RowMenu {
            menu: SONG_MENU,
            target: RowTarget::Song(Uuid::from_u128(0xdead)),
            anchor: RowMenuAnchor::Point(PointerPress { x: 40.0, y: 120.0 }),
        });
        let rt = shell_runtime(s);
        assert!(rt.find("song-context-rename").is_none());
    }
}
