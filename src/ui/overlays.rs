//! Popovers, confirmations and toasts mounted above the workspace panes.
//!
//! Overlays are built from request state each frame and attach to the shell root to escape pane
//! clipping.

use std::ops::ControlFlow;

use rune::{El, Tx, WakeKey, col, row, task, text};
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
    ConfirmArchive,
    ConfirmDeleteSection,
    ConfirmDeleteTake,
    ConfirmEmptyRecentlyDeleted,
    /// Recording over an unsaved review trim draft asks first (#51).
    ConfirmRecordOverDraft,
}

impl OverlayKey {
    /// Element-key prefix for this overlay (`song-details-content`, `confirm-archive-dialog`, …).
    pub fn key(self) -> &'static str {
        match self {
            Self::SongDetails => "song-details",
            Self::SectionEditor => "section-editor",
            Self::ConfirmArchive => "confirm-archive",
            Self::ConfirmDeleteSection => "confirm-delete-section",
            Self::ConfirmDeleteTake => "confirm-delete-take",
            Self::ConfirmEmptyRecentlyDeleted => "confirm-empty-recently-deleted",
            Self::ConfirmRecordOverDraft => "confirm-record-over-draft",
        }
    }

    /// The element a popover anchors to. These are the toolbar buttons and the pane controls that
    /// raise the overlay, so the floating surface points at what the user pressed.
    pub fn anchor(self) -> &'static str {
        match self {
            Self::SongDetails => "toolbar-details",
            Self::SectionEditor => "library-add-section",
            Self::ConfirmArchive | Self::ConfirmDeleteSection => "sidebar",
            Self::ConfirmEmptyRecentlyDeleted => "settings-rail",
            Self::ConfirmDeleteTake | Self::ConfirmRecordOverDraft => "console",
        }
    }

    /// The popover or dialog title.
    pub fn title(self) -> &'static str {
        match self {
            Self::SongDetails => "Song details",
            Self::SectionEditor => "Section",
            Self::ConfirmArchive => "Delete song?",
            Self::ConfirmDeleteSection => "Delete section?",
            Self::ConfirmDeleteTake => "Delete take?",
            Self::ConfirmEmptyRecentlyDeleted => "Empty Recently Deleted?",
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
                | Self::ConfirmEmptyRecentlyDeleted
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
            Self::ConfirmArchive | Self::ConfirmDeleteSection | Self::ConfirmDeleteTake => "Delete",
            Self::ConfirmEmptyRecentlyDeleted => "Delete All",
            Self::ConfirmRecordOverDraft => "Record",
            _ => "Continue",
        }
    }

    /// The confirm's body line.
    fn message(self) -> &'static str {
        match self {
            Self::ConfirmArchive => {
                "It moves to Recently Deleted for 30 days. You can restore it from Settings."
            }
            Self::ConfirmDeleteSection => "Its lyrics and chords are deleted with it.",
            Self::ConfirmDeleteTake => {
                "The audio moves to the Trash only after this song is saved."
            }
            Self::ConfirmEmptyRecentlyDeleted => {
                "Permanently delete every song in Recently Deleted? This cannot be undone."
            }
            Self::ConfirmRecordOverDraft => "Your unsaved trim changes will be discarded.",
            _ => "It leaves the library but stays on disk.",
        }
    }
}

/// The toolbar More menu's key. Its trigger anchor (`{key}-trigger`) wraps the toolbar button
/// and the open surface is keyed `{key}-menu`.
pub const MORE_MENU: &str = "toolbar-more";

/// How long a toast stays up before it dismisses itself.
const TOAST_TTL: f64 = 4.0;
/// The keyed wake that expires toasts even when nothing else is animating.
const TOAST_WAKE: WakeKey = WakeKey::new(0x544F_4153_5400);

/// A toast waiting in the region.
#[derive(Clone, Debug, PartialEq)]
pub struct ToastNote {
    pub id: u64,
    pub text: String,
    /// The app-clock deadline assigned by the first poll after it was queued.
    due: Option<f64>,
}

pub enum ExportNotice {
    Failure(String),
    SyncWarning(String),
}

type ExportWork = Box<dyn FnOnce() + Send>;

/// The overlay requests plus the shell's pane state.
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
    /// The Takes inspector, with room to widen the trim editor.
    pub console_pane: PaneState,
    /// The widths last written to preferences, so a settled resize is saved once rather than
    /// every frame.
    pub sidebar_width_saved: f32,
    pub console_width_saved: f32,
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
            sidebar_pane: PaneState::new(theme::metrics::SIDEBAR_W).range(220.0, 320.0),
            console_pane: PaneState::new(crate::theme::metrics::CONSOLE_W).range(
                crate::theme::metrics::CONSOLE_MIN_W,
                crate::theme::metrics::CONSOLE_MAX_W,
            ),
            sidebar_width_saved: theme::metrics::SIDEBAR_W,
            console_width_saved: crate::theme::metrics::CONSOLE_W,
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

    #[cfg(test)]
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
            due: None,
        });
        id
    }

    pub fn dismiss_toast(&mut self, id: u64) {
        self.toasts.retain(|t| t.id != id);
    }

    /// Assigns each toast its deadline on first sight and drops the expired ones.
    fn poll_toasts(&mut self, now: f64) -> (bool, Option<f64>) {
        let mut changed = false;
        let mut next: Option<f64> = None;
        for note in &mut self.toasts {
            let due = *note.due.get_or_insert(now + TOAST_TTL);
            if now >= due {
                changed = true;
            } else {
                next = Some(next.map_or(due, |earliest| earliest.min(due)));
            }
        }
        if changed {
            self.toasts
                .retain(|note| note.due.is_none_or(|due| now < due));
        }
        (changed, next)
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

    /// Pushes `key` as a confirm dialog: Cancel and Escape dismiss it, and the primary button runs
    /// [`accept`]. A press outside does not answer it (an accident must not delete a song).
    pub fn confirm(&self, k: &Kit, layer: &mut Vec<El>, key: OverlayKey) {
        let body = col().key(format!("{}-body", key.key())).gap(6.0).child(
            text(key.message())
                .font(theme::type_::label(k))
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
                    .on_press(move |s: &mut AppState, tx: &mut Tx| accept(s, tx, key))
                    .build(k)
                    .key(format!("{}-accept", key.key())),
            );
        Dialog::new(key.key(), key.title())
            .open(true)
            .fit()
            .width(360.0)
            // The kit pads the header and footer itself but leaves the body edge-to-edge by
            // default (`body_padded(false)`); opt in so the message aligns with the title and
            // clears the footer divider instead of sitting on both edges.
            .body_padded(true)
            .click_outside(false)
            .on_close(|s: &mut AppState| s.overlays.close())
            .child(body)
            .footer(footer)
            .build(k, layer);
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

/// Expires toasts on the app clock and arms the wake for the next one.
pub fn toast_poll(s: &mut AppState, tx: &mut Tx) -> bool {
    let (changed, next) = s.overlays.poll_toasts(tx.clock());
    match next {
        Some(due) => tx.wake_at_key(TOAST_WAKE, due),
        None => tx.cancel_wake(TOAST_WAKE),
    }
    changed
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

pub fn scene_confirm_archive(s: &mut AppState) {
    s.overlays.open(OverlayKey::ConfirmArchive);
}

pub fn scene_export_saved(s: &mut AppState) {
    crate::ui::sheet::scene_sheet(s);
    s.overlays.toast(copy::EXPORT_SAVED);
}

/// The frame's overlay layer, for `rune_kit::root(body, layer)`.
pub fn layer(s: &AppState, k: &Kit) -> Vec<El> {
    let mut layer = Vec::new();
    if s.library.archive_write.is_some() {
        // Keep the draft visible but stop interaction until its deleted snapshot is committed.
        Dialog::new("archive-progress", crate::copy::DELETING_SONG)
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
        } else if let Some(body) = details::overlay_body(s, k, key) {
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
            rune_kit::MenuItem::new("Import Screenshot…")
                .key("more-import")
                .on_select_tx(|s: &mut AppState, tx: &mut rune::Tx| {
                    s.overlays.more = false;
                    crate::ui::import::choose(s, tx);
                }),
        )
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

/// Run the action selected in a confirmation dialog.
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
        OverlayKey::ConfirmEmptyRecentlyDeleted => {
            crate::ui::library::empty_recently_deleted(s, tx);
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
        s.overlays.open(OverlayKey::SectionEditor);
        let rt = runtime(s);

        assert!(rt.find("section-editor-content").is_some());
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
    fn confirm_body_is_inset_from_the_dialog_edges() {
        // The kit Dialog pads its header/footer but leaves the body edge-to-edge unless
        // `body_padded(true)`; the message must sit inside the same 16 pt inset as the title.
        let mut s = AppState::default();
        s.overlays.open(OverlayKey::ConfirmArchive);
        let rt = runtime(s);

        let ([dx, _, dw, _], _) = rt
            .presented("confirm-archive-dialog")
            .expect("the confirm dialog mounts");
        let ([bx, _, bw, _], _) = rt
            .presented("confirm-archive-body")
            .expect("the confirm body mounts");
        assert!(
            bx - dx >= 15.0,
            "message clears the left edge: body x {bx} vs dialog x {dx}"
        );
        assert!(
            dx + dw - (bx + bw) >= 15.0,
            "message clears the right edge: body right {} vs dialog right {}",
            bx + bw,
            dx + dw
        );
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
    fn toasts_expire_after_their_ttl() {
        let mut o = Overlays::default();
        o.toast("Saved");

        let (changed, next) = o.poll_toasts(10.0);
        assert!(!changed, "queuing a deadline is not a visible change");
        assert_eq!(next, Some(10.0 + TOAST_TTL));

        let (changed, _) = o.poll_toasts(10.0 + TOAST_TTL - 0.01);
        assert!(!changed);
        assert_eq!(o.toasts.len(), 1);

        let (changed, next) = o.poll_toasts(10.0 + TOAST_TTL);
        assert!(changed, "the expired toast is removed");
        assert!(o.toasts.is_empty());
        assert_eq!(next, None);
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
    }
}
