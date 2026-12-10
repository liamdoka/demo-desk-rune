//! Song documents, chords, take metadata and lyric export.

mod chords;
mod document;
mod export;
pub mod fixtures;
mod naming;
mod trim;

#[cfg(test)]
mod tests;

pub use chords::{
    common_prefix_bytes, common_suffix_bytes, normalize_chords, rebase_chords,
    rebase_chords_anchored, utf16_to_byte_offset,
};
pub use document::{
    Chord, ENTIRE_SONG, Line, LineId, SCHEMA, SectionId, SectionKind, SectionMark, SectionView,
    Song, SongId, Take, TakeId, Timestamp,
};
pub use naming::{
    format_duration, format_timestamp, main_take, next_section_title, next_take_number,
    normalize_take_tags, parse_timestamp, take_display_name,
};
pub use trim::{MIN_TRIM_DURATION, clamp_trim};
