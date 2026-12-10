//! Pure domain: documents, sections, chords, takes, naming, trim rules, export, fixtures.
//!
//! No `std::fs`, no clock reads, no Rune types. See `docs/plan/units/U02-domain.md`.
//!
//! Layout:
//! - [`document`] — the ADR-2 value model (`Song` → flat `Line`s with section marks → `Chord`, plus `Take`)
//! - [`chords`] — normalization, the text-edit rebase, UTF-16 → UTF-8 migration helpers
//! - [`naming`] — derived titles/numbers/names, main take, duration and date labels
//! - [`trim`] — trim clamping and effective duration
//! - [`export`] — plain-text lyrics
//! - [`fixtures`] — fixed songs for tests and scenes
//!
//! "Time is passed in": timestamps are RFC3339 strings and every date function takes `now`.

mod chords;
mod document;
mod export;
pub mod fixtures;
mod naming;
mod trim;

#[cfg(test)]
mod tests;

// The domain API is consumed by U03 and U08–U13; until those land the re-exports are unused.
#[allow(unused_imports)]
pub use chords::{
    byte_to_utf16_offset, common_prefix_bytes, common_suffix_bytes, normalize_chords,
    rebase_chords, utf16_to_byte_offset, utf16_to_byte_offsets,
};
#[allow(unused_imports)]
pub use document::{
    Chord, Line, LineId, SCHEMA, SectionId, SectionKind, SectionMark, SectionView, Song, SongId,
    Take, TakeId, Timestamp,
};
#[allow(unused_imports)]
pub use export::plain_text;
#[allow(unused_imports)]
pub use naming::{
    created_label, created_label_from_timestamp, format_duration, format_timestamp, main_take,
    next_section_title, next_take_number, parse_timestamp, relative_date, take_display_name,
};
#[allow(unused_imports)]
pub use trim::{MIN_TRIM_DURATION, clamp_trim, effective_duration, playback_end};
