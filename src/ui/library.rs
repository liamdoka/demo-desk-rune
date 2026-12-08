//! Song library and section outline. U09 owns this.
//!
//! Scaffold state only: the projection the sidebar will render from, and its scenes.

use crate::app::AppState;

/// Rows the sidebar renders. U09 replaces this with `SongSummary` from the store scan.
#[derive(Default)]
pub struct Library {
    pub songs: Vec<SongRow>,
    pub archived: usize,
    pub search: String,
}

pub struct SongRow {
    pub id: uuid::Uuid,
    pub name: String,
    pub section_count: usize,
}

pub fn scene_empty(_s: &mut AppState) {}

pub fn scene_library(_s: &mut AppState) {}

pub fn scene_library_archived(_s: &mut AppState) {}
