//! Plain-lyric export (`SongDocument.plainText(includeNotes:)`).
//!
//! Section titles are headers emitted at every marked line; every lyric line is copied (blank
//! lines are preserved — decision D2); one blank line separates sections; notes appear once at
//! the very end.

use super::document::Song;

/// Render the song as plain text.
pub fn plain_text(song: &Song, include_notes: bool) -> String {
    let mut output: Vec<String> = Vec::new();
    let mut section_open = false;
    for line in &song.lines {
        if let Some(mark) = &line.section {
            if section_open {
                output.push(String::new());
            }
            output.push(format!("[{}]", mark.title));
            section_open = true;
        }
        output.push(line.lyrics.clone());
    }
    if section_open {
        output.push(String::new());
    }
    let notes = song.notes.trim();
    if include_notes && !notes.is_empty() {
        output.push("Notes".to_string());
        output.push(song.notes.clone());
    }
    output.join("\n")
}

impl Song {
    pub fn plain_text(&self, include_notes: bool) -> String {
        plain_text(self, include_notes)
    }
}
