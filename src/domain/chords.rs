//! Chord anchors: normalization, the text-edit rebase, and the one-time UTF-16 → UTF-8
//! conversion used by the SwiftData migration.
//!
//! A chord normally decorates one character. The plain rebase drops chords whose characters are
//! genuinely deleted; the sheet layer adds two survival rules (#80): replacing a line's entire
//! lyrics keeps that line's chord names clamped to the new text, and a deliberate two-line join
//! shifts the lower line's chords onto the merged line. Swift stored `ChordMark.offset` as a
//! UTF-16 code unit because TextKit ranges are UTF-16; Rust stores a UTF-8 byte offset. Every
//! function here keeps offsets on a scalar boundary.

use std::collections::BTreeMap;

use super::document::{Chord, Line};

/// Largest `at` not past the end of `text` that is on a UTF-8 scalar boundary.
fn floor_char_boundary(text: &str, at: usize) -> usize {
    let mut at = at.min(text.len());
    while at > 0 && !text.is_char_boundary(at) {
        at -= 1;
    }
    at
}

/// Trim names, drop empties, clamp to the line length (on a scalar boundary), sort ascending and
/// keep the last chord at an offset (`SongDocument.swift:136-150`).
pub fn normalize_chords(line: &mut Line) {
    let mut by_at: BTreeMap<u32, String> = BTreeMap::new();
    for chord in &line.chords {
        let name = chord.name.trim();
        if name.is_empty() {
            continue;
        }
        let at = floor_char_boundary(&line.lyrics, chord.at as usize);
        // Last mark at an offset wins: a paste/undo rebuild must stay deterministic instead of
        // stacking invisible duplicates.
        by_at.insert(at as u32, name.to_string());
    }
    line.chords = by_at
        .into_iter()
        .map(|(at, name)| Chord { at, name })
        .collect();
}

impl Line {
    pub fn normalize_chords(&mut self) {
        normalize_chords(self);
    }
}

/// Byte length of the common prefix of `a` and `b`, always on a scalar boundary.
pub fn common_prefix_bytes(a: &str, b: &str) -> usize {
    let mut prefix = 0;
    for ((at, left), (_, right)) in a.char_indices().zip(b.char_indices()) {
        if left != right {
            break;
        }
        prefix = at + left.len_utf8();
    }
    prefix
}

/// Byte length of the common suffix of `a` and `b`, not overlapping `prefix`.
pub fn common_suffix_bytes(a: &str, b: &str, prefix: usize) -> usize {
    let limit = a.len().min(b.len()).saturating_sub(prefix);
    let mut suffix = 0;
    for ((a_at, left), (b_at, right)) in a.char_indices().rev().zip(b.char_indices().rev()) {
        if left != right {
            break;
        }
        let candidate = a.len() - a_at;
        if candidate != b.len() - b_at || candidate > limit {
            break;
        }
        suffix = candidate;
    }
    suffix
}

/// Rebase chord anchors from `prev` onto `next` after a text edit.
///
/// The edit is the minimal byte-level prefix/suffix diff of the two texts:
///
/// - chords entirely before the change are unchanged,
/// - chords inside the replaced span are dropped (deleting the chorded character deletes the
///   chord, exactly as the Swift text attributes did),
/// - chords after the change shift by the byte delta,
/// - a chord sitting exactly on a pure insertion point stays at that offset, so typing at the
///   chord's character keeps the chord there (`U02`),
/// - the result is snapped to scalar boundaries, clamped, sorted, and de-duplicated last-wins.
///
/// Idempotent for normalized input: `rebase(t, t, chords) == chords`.
pub fn rebase_chords(prev: &str, next: &str, chords: &[Chord]) -> Vec<Chord> {
    let prefix = common_prefix_bytes(prev, next);
    let suffix = common_suffix_bytes(prev, next, prefix);
    let prev_end = prev.len() - suffix;
    let delta = next.len() as i64 - prev.len() as i64;

    let mut by_at: BTreeMap<u32, String> = BTreeMap::new();
    for chord in chords {
        let at = chord.at as usize;
        let mapped = if at < prefix {
            at
        } else if at == prefix && prev_end == prefix {
            // Pure insertion exactly at the chord: the typed text inherits the anchor.
            at
        } else if at < prev_end {
            continue;
        } else {
            (at as i64 + delta).clamp(0, next.len() as i64) as usize
        };
        let mapped = floor_char_boundary(next, mapped);
        by_at.insert(mapped as u32, chord.name.clone());
    }
    by_at
        .into_iter()
        .map(|(at, name)| Chord { at, name })
        .collect()
}

/// Convert one UTF-16 code-unit offset (TextKit) into a UTF-8 byte offset.
///
/// Offsets that land inside a surrogate pair round down to the start of the scalar, because a
/// byte offset cannot address half an emoji. Offsets past the end clamp to `text.len()`.
pub fn utf16_to_byte_offset(text: &str, utf16: u32) -> u32 {
    let mut units = 0u32;
    for (at, ch) in text.char_indices() {
        if units >= utf16 {
            return at as u32;
        }
        units += ch.len_utf16() as u32;
        if units > utf16 {
            return at as u32;
        }
    }
    text.len() as u32
}

/// Convert a batch of UTF-16 offsets. The migration uses this per line.
pub fn utf16_to_byte_offsets(text: &str, offsets: &[u32]) -> Vec<u32> {
    offsets
        .iter()
        .map(|offset| utf16_to_byte_offset(text, *offset))
        .collect()
}

/// Inverse conversion, for diagnostics and round-trip tests. Snaps down to a scalar boundary.
pub fn byte_to_utf16_offset(text: &str, byte: u32) -> u32 {
    let at = floor_char_boundary(text, byte as usize);
    text[..at].chars().map(|ch| ch.len_utf16() as u32).sum()
}
