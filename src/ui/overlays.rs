//! Overlay layer: one popover at a time, a blocking dialog, confirms and toasts. U08 owns this.
//!
//! Overlays mount above the shell through [`rune_kit::root`] so they escape every clipping pane
//! (`SplitView`'s panes are clipped). The layer is a frame-scoped `Vec<El>`: `ui::view` only sees
//! `&AppState`, so [`layer`] builds the vector here and hands it to `root`; the typed helpers
//! below push into it, and [`Overlays`] keeps only the request state that survives frames.
//!
//! Escape and click-outside dismissal come from the components themselves (`Popover` needs
//! `Kit::popover_escape`, which the shell's kit sets; `Dialog` always closes on Escape when it has
//! an `on_close`). One popover exists at a time; a dialog is modal and blocks the window.

use std::ops::ControlFlow;

use rune::{El, Tx, col, row, task, text};
use rune_kit::shell::PaneState;
use rune_kit::{Button, ButtonVariant, Callout, ControlSize, Dialog, Kit, Popover, Toast};

use crate::app::AppState;
use crate::ui::{chrome, details};
use crate::{copy, theme};

/// The one open overlay. Popover keys and confirm keys share the enum so a unit opens either with
/// [`Overlays::open`]; [`OverlayKey::is_confirm`] picks the component.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum OverlayKey {
    SongDetails,
    SectionEditor,
    AddChord,
    InputMix,
    ConfirmArchive,
    ConfirmDeleteSection,
    ConfirmDeleteTake,
    /// Recording over an unsaved review trim draft asks first (#51).
    ConfirmRecordOverDraft,
}

impl OverlayKey {
    /// Element-key prefix for this overlay (`song-details-content`, `confirm-archive-dialog`, …).
    pub fn key(self) -> &'static str {
        match self {
            Self::SongDetails => "song-details",
            Self::SectionEditor => "section-editor",
            Self::AddChord => "add-chord",
            Self::InputMix => "input-mix",
            Self::ConfirmArchive => "confirm-archive",
            Self::ConfirmDeleteSection => "confirm-delete-section",
            Self::ConfirmDeleteTake => "confirm-delete-take",
            Self::ConfirmRecordOverDraft => "confirm-record-over-draft",
        }
    }

    /// The element a popover anchors to. These are the toolbar buttons and the pane controls that
    /// raise the overlay, so the floating surface points at what the user pressed.
    pub fn anchor(self) -> &'static str {
        match self {
            Self::SongDetails => "toolbar-details",
            Self::SectionEditor => "library-add-section",
            Self::AddChord => "toolbar-add-chord",
            Self::InputMix => "console-input",
            Self::ConfirmArchive | Self::ConfirmDeleteSection => "sidebar",
            Self::ConfirmDeleteTake | Self::ConfirmRecordOverDraft => "console",
        }
    }

    /// The popover or dialog title.
    pub fn title(self) -> &'static str {
        match self {
            Self::SongDetails => "Song details",
            Self::SectionEditor => "Section",
            Self::AddChord => "Add Chord",
            Self::InputMix => "Input & Mix",
            Self::ConfirmArchive => "Archive song?",
            Self::ConfirmDeleteSection => "Delete section?",
            Self::ConfirmDeleteTake => "Delete take?",
            Self::ConfirmRecordOverDraft => "Start a new take?",
        }
    }

    /// True for the confirms, which render as a modal [`Dialog`] rather than a popover.
    pub fn is_confirm(self) -> bool {
        matches!(
            self,
            Self::ConfirmArchive
                | Self::ConfirmDeleteSection
                | Self::ConfirmDeleteTake
                | Self::ConfirmRecordOverDraft
        )
    }

    /// The popover surface's pinned `(width, padding)`, when the body is a fixed-width form.
    ///
    /// The kit clamps a content-sized surface to `220…320`, and a fixed `.w()` child can never
    /// widen a `max_w` parent, so a popover that needs a width must pin it here — on the surface
    /// — and keep its body `w_full` (#23). Content-sized popovers return `None` and keep the
    /// kit's clamp with its default 12 pt inset.
    pub fn pinned_surface(self) -> Option<(f32, f32)> {
        match self {
            Self::SongDetails => Some((details::DETAILS_W, details::POPOVER_PAD)),
            Self::SectionEditor => Some((details::SECTION_W, details::POPOVER_PAD)),
            _ => None,
        }
    }

    /// The confirm's primary button label.
    fn accept_label(self) -> &'static str {
        match self {
            Self::ConfirmDeleteSection | Self::ConfirmDeleteTake => "Delete",
            Self::ConfirmRecordOverDraft => "Record",
            _ => "Archive",
        }
    }

    /// The confirm's body line.
    fn message(self) -> &'static str {
        match self {
            Self::ConfirmDeleteSection => "Its lyrics and chords are deleted with it.",
            Self::ConfirmDeleteTake => {
                "The audio moves to the Trash only after this song is saved."
            }
            Self::ConfirmRecordOverDraft => "Your unsaved trim changes will be discarded.",
            _ => "It leaves the library but stays on disk.",
        }
    }
}

/// The toolbar More menu's key. Its trigger anchor (`{key}-trigger`) wraps the toolbar button
/// and the open surface is keyed `{key}-menu`.
pub const MORE_MENU: &str = "toolbar-more";

/// A toast waiting in the region.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ToastNote {
    pub id: u64,
    pub text: String,
}

pub enum ExportNotice {
    Failure(String),
    SyncWarning(String),
}

type ExportWork = Box<dyn FnOnce() + Send>;

/// The overlay requests plus the shell's pane state.
///
/// `AppState` is a Phase-0 file and its field list is fixed (ADR-5), so U08's two `PaneState`s live
/// here: `SplitView`'s resize grips write them on every drag, which means they must be state, not
/// values rebuilt per frame. They are named for the panes, not for overlays.
pub struct Overlays {
    /// The one open popover or confirm dialog.
    pub open: Option<OverlayKey>,
    /// Toast requests, oldest first.
    pub toasts: Vec<ToastNote>,
    pub export_notice: Option<ExportNotice>,
    pub export_attempt: u64,
    export_worker: Option<task::Queue<ExportWork>>,
    /// The 232 pt library pane (`220…320`).
    pub sidebar_pane: PaneState,
    /// The Takes inspector pane (`300…460`).
    pub console_pane: PaneState,
    /// The toolbar's More menu is open. The kit menu owns keyboard navigation, dismissal and
    /// focus return to the button; this flag is only the open state.
    pub more: bool,
    next_toast: u64,
}

impl Default for Overlays {
    fn default() -> Self {
        Self {
            open: None,
            toasts: Vec::new(),
            export_notice: None,
            export_attempt: 0,
            export_worker: None,
            sidebar_pane: PaneState::new(232.0).range(220.0, 320.0),
            console_pane: PaneState::new(crate::theme::metrics::CONSOLE_W).range(
                crate::theme::metrics::CONSOLE_MIN_W,
                crate::theme::metrics::CONSOLE_MAX_W,
            ),
            more: false,
            next_toast: 0,
        }
    }
}

impl Overlays {
    pub fn begin_export(&mut self) -> u64 {
        self.export_attempt = self.export_attempt.wrapping_add(1);
        self.export_notice = None;
        self.export_attempt
    }

    /// Confirmed writes run in order so a slow export cannot overwrite a newer one.
    pub(crate) fn enqueue_export(&mut self, work: impl FnOnce() + Send + 'static) -> bool {
        let worker = self.export_worker.get_or_insert_with(|| {
            task::queue("export-lyrics", |work: ExportWork| {
                work();
                ControlFlow::Continue(())
            })
        });
        worker.send(Box::new(work)).is_ok()
    }

    /// Opens `key`, replacing whatever was up (one popover at a time).
    pub fn open(&mut self, key: OverlayKey) {
        self.open = Some(key);
    }

    /// Closes the current popover or dialog.
    pub fn close(&mut self) {
        self.open = None;
    }

    pub fn is_open(&self, key: OverlayKey) -> bool {
        self.open == Some(key)
    }

    /// Queues a toast and returns its id, so a later frame can dismiss exactly this one.
    pub fn toast(&mut self, text: impl Into<String>) -> u64 {
        let id = self.next_toast;
        self.next_toast = self.next_toast.wrapping_add(1);
        self.toasts.push(ToastNote {
            id,
            text: text.into(),
        });
        id
    }

    pub fn dismiss_toast(&mut self, id: u64) {
        self.toasts.retain(|t| t.id != id);
    }

    /// Pushes the open popover into `layer`: anchored at `anchor`, titled by `key`, with `body`.
    ///
    /// The fill is the opaque raised surface token, so a popover always covers the shell chrome
    /// behind it (the `inspector-grip` must never read through it), and a body that owns a fixed
    /// grid pins its size through [`OverlayKey::pinned_surface`].
    pub fn popover(
        &self,
        s: &AppState,
        k: &Kit,
        layer: &mut Vec<El>,
        key: OverlayKey,
        anchor: &str,
        body: El,
    ) {
        let mut popover = Popover::new(key.key())
            .anchor_key(anchor)
            .title(key.title())
            .open(true)
            .min_width(220.0)
            .surface_fill(theme::surface::raised(crate::ui::scheme(s), k.dark))
            .on_close(|s: &mut AppState| s.overlays.close())
            .child(body);
        if let Some((width, padding)) = key.pinned_surface() {
            popover = popover.width(width).padding(padding);
        }
        popover.build_overlay(k, layer);
    }

    /// Pushes a modal dialog into `layer`. Modal, so the window behind it does not take input.
    pub fn dialog(&self, k: &Kit, layer: &mut Vec<El>, key: OverlayKey, body: El, footer: El) {
        self.dialog_surface(k, layer, key, body, footer, true);
    }

    /// [`Self::dialog`] with a choice of whether a press outside dismisses it. A confirm keeps it
    /// open (`false`): an accidental press beside the dialog must not answer the question.
    fn dialog_surface(
        &self,
        k: &Kit,
        layer: &mut Vec<El>,
        key: OverlayKey,
        body: El,
        footer: El,
        click_outside: bool,
    ) {
        Dialog::new(key.key(), key.title())
            .open(true)
            .fit()
            .width(360.0)
            .click_outside(click_outside)
            .on_close(|s: &mut AppState| s.overlays.close())
            .child(body)
            .footer(footer)
            .build(k, layer);
    }

    /// Pushes `key` as a confirm dialog: Cancel and Escape dismiss it, and the primary button runs
    /// [`accept`]. A press outside does not answer it (an accident must not archive a song).
    pub fn confirm(&self, k: &Kit, layer: &mut Vec<El>, key: OverlayKey) {
        let body = col().key(format!("{}-body", key.key())).gap(6.0).child(
            text(key.message())
                .font(k.ty.ui)
                .color(k.c.text_muted)
                .wrap()
                .w_full(),
        );
        let footer = row()
            .gap(8.0)
            .justify_end()
            .child(
                Button::new("Cancel")
                    .variant(ButtonVariant::Ghost)
                    .control_size(ControlSize::Small)
                    .on_press(|s: &mut AppState| s.overlays.close())
                    .build(k)
                    .key(format!("{}-cancel", key.key())),
            )
            .child(
                Button::new(key.accept_label())
                    .variant(ButtonVariant::Danger)
                    .control_size(ControlSize::Small)
                    .on_press_tx(move |s: &mut AppState, tx| accept(s, tx, key))
                    .build(k)
                    .key(format!("{}-accept", key.key())),
            );
        self.dialog_surface(k, layer, key, body, footer, false);
    }

    /// Pushes the toast region into `layer` when any toast is queued.
    pub fn toast_region(&self, k: &Kit, layer: &mut Vec<El>) {
        if self.toasts.is_empty() {
            return;
        }
        let toasts = self.toasts.iter().map(|note| {
            let id = note.id;
            Toast::new(format!("toast-{id}"), note.text.clone())
                .on_close(move |s: &mut AppState| s.overlays.dismiss_toast(id))
                .build(k)
        });
        layer.push(chrome::toast_region(k, toasts));
    }
}

pub fn export_callout(s: &AppState, k: &Kit) -> Option<El> {
    let callout = match s.overlays.export_notice.as_ref()? {
        ExportNotice::Failure(detail) => Callout::danger()
            .title(copy::EXPORT_FAILED)
            .description(detail.clone())
            .role("alert"),
        ExportNotice::SyncWarning(detail) => Callout::warning()
            .title(copy::EXPORT_SYNC_WARNING)
            .description(detail.clone())
            .role("status"),
    };
    Some(
        row()
            .w_full()
            .px(theme::space::S3)
            .py(theme::space::S1)
            .child(
                callout
                    .on_close(|s: &mut AppState| s.overlays.export_notice = None)
                    .build(k)
                    .key("export-callout")
                    .w_full(),
            ),
    )
}

pub fn scene_export_error(s: &mut AppState) {
    crate::ui::sheet::scene_sheet(s);
    s.overlays.export_notice = Some(ExportNotice::Failure(
        "Half Light.txt: Permission denied".to_owned(),
    ));
}

pub fn scene_export_saved(s: &mut AppState) {
    crate::ui::sheet::scene_sheet(s);
    s.overlays.toast(copy::EXPORT_SAVED);
}

/// The frame's overlay layer, for `rune_kit::root(body, layer)`.
pub fn layer(s: &AppState, k: &Kit) -> Vec<El> {
    let mut layer = Vec::new();
    if s.library.archive_write.is_some() {
        // Keep the draft visible but stop interaction until its archived snapshot is committed.
        Dialog::new("archive-progress", crate::copy::ARCHIVING_SONG)
            .open(true)
            .fit()
            .width(360.0)
            .click_outside(false)
            .build(k, &mut layer);
        return layer;
    }
    let overlays = &s.overlays;
    if let Some(key) = overlays.open {
        if key.is_confirm() {
            overlays.confirm(k, &mut layer, key);
        } else {
            let body = body(s, k, key);
            overlays.popover(s, k, &mut layer, key, key.anchor(), body);
        }
    }
    layer.extend(more_menu(s, k));
    overlays.toast_region(k, &mut layer);
    layer
}

/// The toolbar's More menu: the document and app commands that are not worth a toolbar button.
///
/// Export used to sit beside Add Chord, which read as one group of editing verbs; it is a File
/// command (⌘E) and belongs in the overflow, leaving Add Chord as the toolbar's only primary
/// action.
fn more_menu(s: &AppState, k: &Kit) -> Vec<El> {
    if !s.overlays.more {
        return Vec::new();
    }
    let menu = rune_kit::Menu::new(MORE_MENU)
        .open(true)
        .on_close(|s: &mut AppState| s.overlays.more = false)
        .item(
            rune_kit::MenuItem::new("Export Lyrics…")
                .key("more-export")
                .shortcut("⌘E")
                .on_select_tx(|s: &mut AppState, tx: &mut rune::Tx| {
                    s.overlays.more = false;
                    crate::actions::export_lyrics(s, tx);
                }),
        )
        .item(
            rune_kit::MenuItem::new("Song Details…")
                .key("more-details")
                .shortcut("⌘I")
                // Same action as the toolbar title and ⌘I, so the fields are seeded on open
                // (#30).
                .on_select_tx(|s: &mut AppState, tx: &mut rune::Tx| {
                    s.overlays.more = false;
                    crate::actions::song_details(s, tx);
                }),
        )
        .separator()
        .item(
            rune_kit::MenuItem::new("Settings…")
                .key("more-settings")
                .shortcut("⌘,")
                .on_select_tx(|s: &mut AppState, tx: &mut rune::Tx| {
                    s.overlays.more = false;
                    crate::actions::open_settings(s, tx);
                }),
        );
    let mut layer = Vec::new();
    menu.build_overlay(k, &mut layer);
    layer
}

/// The body of a popover. Product panels are owned by U11 (`AddChord`), U12 (`InputMix`), U13
/// (`SongDetails`, `SectionEditor`) and U14 (`More`); until they land the surface is title-only.
fn body(s: &AppState, k: &Kit, key: OverlayKey) -> El {
    if let Some(el) = crate::ui::details::overlay_body(s, k, key) {
        return el;
    }
    if matches!(key, OverlayKey::InputMix) {
        return crate::ui::console::input_mix_body(s, k);
    }
    chrome::overlay_body(k, key.key())
}

/// Runs a confirm's primary action.
///
/// The effect belongs to the unit that raised the dialog — U09 archives a song, U13 deletes a
/// section — so this closes it and leaves one match arm for that unit to fill; the dialog
/// plumbing (labels, footer, focus, Escape) is not duplicated.
pub fn accept(s: &mut AppState, tx: &mut Tx, key: OverlayKey) {
    s.overlays.close();
    match key {
        OverlayKey::ConfirmArchive => {
            crate::ui::library::archive_pending(s, tx);
        }
        OverlayKey::ConfirmDeleteSection => {
            crate::ui::details::delete_pending_section(s);
        }
        OverlayKey::ConfirmDeleteTake => {
            crate::ui::console::confirm_delete_take(s, tx);
        }
        OverlayKey::ConfirmRecordOverDraft => {
            crate::ui::console::confirm_record_over_draft(s, tx);
        }
        _ => {}
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use rune::{Env, Key, KeyEvent, Mods, Runtime};

    fn runtime(state: AppState) -> Runtime<AppState> {
        let env = Env {
            system_dark: true,
            scale: 2.0,
        };
        // `crate::ui::shell::view`, not `ui::view`: the swatch scene's process-global flag is
        // toggled by another suite and would swap the shell out under these tests.
        let mut rt = Runtime::new(state, crate::ui::shell::view, (1180.0, 760.0), env);
        rt.frame(0.0);
        rt
    }

    fn escape(rt: &mut Runtime<AppState>) {
        rt.key(KeyEvent {
            key: Key::Escape,
            mods: Mods::default(),
        });
        rt.frame(0.0);
    }

    #[test]
    fn popover_opens_and_escape_closes_it() {
        let mut s = AppState::default();
        s.overlays.open(OverlayKey::SongDetails);
        let mut rt = runtime(s);

        assert!(
            rt.find("song-details-content").is_some(),
            "the popover surface mounts with the overlay open"
        );
        escape(&mut rt);
        assert_eq!(rt.state.overlays.open, None, "Escape closes the popover");
        assert!(rt.find("song-details-content").is_none());
    }

    #[test]
    fn only_one_popover_is_up_at_a_time() {
        let mut s = AppState::default();
        s.overlays.open(OverlayKey::SongDetails);
        s.overlays.open(OverlayKey::AddChord);
        let rt = runtime(s);

        assert!(rt.find("add-chord-content").is_some());
        assert!(
            rt.find("song-details-content").is_none(),
            "opening a second popover replaces the first"
        );
    }

    #[test]
    fn confirm_dialog_blocks_the_window_and_escape_dismisses_it() {
        let mut s = AppState::default();
        s.overlays.open(OverlayKey::ConfirmArchive);
        let mut rt = runtime(s);

        assert!(
            rt.find("confirm-archive-dialog").is_some(),
            "the confirm dialog mounts"
        );

        // A press where a toolbar button sits lands on the modal scrim instead, so the button
        // never fires: the window is blocked while the dialog is up.
        let (x, y) = match rt.find("toolbar-more") {
            Some(point) => point,
            None => panic!("toolbar More is mounted"),
        };
        rt.pointer_down(x, y);
        rt.pointer_up(x, y);
        rt.frame(0.0);
        assert_eq!(
            rt.state.overlays.open,
            Some(OverlayKey::ConfirmArchive),
            "a background control cannot open an overlay through the dialog"
        );

        escape(&mut rt);
        assert_eq!(rt.state.overlays.open, None, "Escape closes the dialog");
        assert!(rt.find("confirm-archive-dialog").is_none());
    }

    #[test]
    fn toasts_take_an_id_and_dismiss_by_it() {
        let mut o = Overlays::default();
        let first = o.toast("Saved");
        let second = o.toast("Exported");
        assert_ne!(first, second);
        o.dismiss_toast(first);
        assert_eq!(o.toasts.len(), 1);
        assert_eq!(o.toasts[0].text, "Exported");
    }

    #[test]
    fn fixed_form_popovers_pin_their_surface_size() {
        // #23: the surface, not the body, carries the width; a content-sized popover keeps the
        // kit's 220…320 clamp.
        assert_eq!(
            OverlayKey::SongDetails.pinned_surface(),
            Some((details::DETAILS_W, details::POPOVER_PAD))
        );
        assert_eq!(
            OverlayKey::SectionEditor.pinned_surface(),
            Some((details::SECTION_W, details::POPOVER_PAD))
        );
        assert_eq!(OverlayKey::InputMix.pinned_surface(), None);
    }
}
