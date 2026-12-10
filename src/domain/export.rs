//! Plain-text lyric export with section headings and optional notes.

use super::document::Song;

/// Render the song as plain text.
impl Song {
    pub fn plain_text(&self, include_notes: bool) -> String {
        let mut output: Vec<String> = Vec::new();
        let mut section_open = false;
        for line in &self.lines {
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
        let notes = self.notes.trim();
        if include_notes && !notes.is_empty() {
            output.push("Notes".to_string());
            output.push(self.notes.clone());
        }
        output.join("\n")
    }
}
