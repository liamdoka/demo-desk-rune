//! Song documents, chords, take metadata and lyric export.

mod chords;
mod document;
mod export;
pub mod fixtures;
mod naming;
mod transpose;
mod trim;

#[cfg(test)]
mod tests;

pub use chords::{LyricEditPolicy, normalize_chords, utf16_to_byte_offset};
pub(crate) use chords::{LyricSpan, mark_repeated};
pub use document::{
    Chord, ENTIRE_SONG, Line, LineId, SCHEMA, SectionId, SectionKind, SectionMark, SectionView,
    Song, SongId, Take, TakeId, Timestamp,
};
pub use naming::{
    format_duration, format_timestamp, main_take, next_section_title, next_take_number,
    normalize_take_name, normalize_take_tags, parse_timestamp, take_default_title,
    take_display_name, take_title,
};
pub use transpose::{ChordDisplay, transpose_key};
pub use trim::{MIN_TRIM_DURATION, clamp_trim};
