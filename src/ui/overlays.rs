//! Overlay layer: one popover at a time, plus dialogs and toasts. U08 owns this.

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum OverlayKey {
    SongDetails,
    SectionEditor,
    AddChord,
    InputMix,
    ConfirmArchive,
    ConfirmDeleteSection,
}

#[derive(Default)]
pub struct Overlays {
    pub open: Option<OverlayKey>,
}
