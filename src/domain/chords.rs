//! Chord anchors: normalization, the text-edit rebase, and the one-time UTF-16 → UTF-8
//! conversion used by the SwiftData migration.
//!
//! A chord normally decorates one character. The plain rebase drops chords inside replaced text,
//! but a deletion with no replacement text clamps them toward the deletion point instead of
//! dropping them — spreading to the nearest available spots when the point itself is taken, and
//! bunching at the front only once the line is empty — so clearing a line char by char keeps
//! every chord;
//! the sheet layer adds two survival rules (#80): replacing a line's entire
//! lyrics keeps that line's chord names clamped to the new text, and a deliberate two-line join
//! shifts the lower line's chords onto the merged line. The migration source stores chord offsets as a
//! UTF-16 code unit because TextKit ranges are UTF-16; Rust stores a UTF-8 byte offset. Every
//! function here keeps offsets on a scalar boundary.

use super::document::{Chord, Line};

/// Largest `at` not past the end of `text` that is on a UTF-8 scalar boundary.
fn floor_char_boundary(text: &str, at: usize) -> usize {
    let mut at = at.min(text.len());
    while at > 0 && !text.is_char_boundary(at) {
        at -= 1;
    }
    at
}

/// Trim names, drop empties, clamp to the line length (on a scalar boundary), and stable-sort
/// ascending by offset.
///
/// Multiple *distinct* chords may share one offset (#83): they are preserved in their original
/// (insertion) order, which the lane paints fanned to the right. Only an exact duplicate — the
/// same clamped offset and a case-insensitively equal name — is dropped, deterministically
/// keeping the first occurrence, so a paste/undo rebuild cannot stack invisible duplicates.
pub fn normalize_chords(line: &mut Line) {
    let mut chords: Vec<Chord> = Vec::with_capacity(line.chords.len());
    for chord in &line.chords {
        let name = chord.name.trim();
        if name.is_empty() {
            continue;
        }
        let at = floor_char_boundary(&line.lyrics, chord.at as usize) as u32;
        let duplicate = chords
            .iter()
            .any(|kept| kept.at == at && kept.name.eq_ignore_ascii_case(name));
        if duplicate {
            continue;
        }
        chords.push(Chord {
            at,
            name: name.to_string(),
        });
    }
    // `sort_by_key` is stable: chords that clamped onto one offset keep insertion order.
    chords.sort_by_key(|chord| chord.at);
    line.chords = chords;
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
/// - chords inside a replaced span (deleted text that other text takes the place of) are
///   dropped,
/// - chords inside a pure deletion — no replacement text in the span — clamp to the deletion
///   point instead of dropping, so backspacing or forward-deleting a line empty leaves its
///   chords bunched at offset 0 rather than destroying them one character at a time; a clamped
///   chord whose spot is already occupied appends to the nearest available spot instead
///   (forward first, then backward), so displaced chords never stack on one position while
///   the line still has a free one,
/// - chords after the change shift by the byte delta,
/// - a chord sitting exactly on a pure insertion point stays at that offset, so typing at the
///   chord's character keeps the chord there,
/// - the result is snapped to scalar boundaries, clamped, and stable-sorted by offset.
///
/// Multiple distinct chords at one offset survive in insertion order (#83); only an exact
/// duplicate (same mapped offset, case-insensitively equal name) is dropped, keeping the first.
///
/// Idempotent for normalized input: `rebase(t, t, chords) == chords`.
pub fn rebase_chords(prev: &str, next: &str, chords: &[Chord]) -> Vec<Chord> {
    let prefix = common_prefix_bytes(prev, next);
    let suffix = common_suffix_bytes(prev, next, prefix);
    let prev_end = prev.len() - suffix;
    let next_end = next.len() - suffix;
    let delta = next.len() as i64 - prev.len() as i64;

    let pure_deletion = next_end == prefix;
    // Chords clamped out of a pure-deletion span are placed second, after every chord that
    // kept or shifted its anchor, so a clamped chord can tell which spots are taken and
    // append to the nearest available one instead of stacking on an occupied position.
    let clamped = |at: usize| pure_deletion && at >= prefix && at < prev_end;

    fn place(
        rebased: &mut Vec<(usize, Chord)>,
        occupied: &mut std::collections::BTreeSet<usize>,
        next: &str,
        mapped: usize,
        name: &str,
        index: usize,
    ) -> bool {
        let mapped = floor_char_boundary(next, mapped) as u32;
        let duplicate = rebased
            .iter()
            .any(|(_, kept)| kept.at == mapped && kept.name.eq_ignore_ascii_case(name));
        if duplicate {
            return false;
        }
        occupied.insert(mapped as usize);
        rebased.push((
            index,
            Chord {
                at: mapped,
                name: name.to_string(),
            },
        ));
        true
    }

    // Placed chords carry their input index so the final order is stable against the
    // input, not against the two placement passes (#83 fan order).
    let mut rebased: Vec<(usize, Chord)> = Vec::with_capacity(chords.len());
    let mut occupied: std::collections::BTreeSet<usize> = std::collections::BTreeSet::new();

    for (index, chord) in chords.iter().enumerate() {
        let at = chord.at as usize;
        if clamped(at) {
            continue;
        }
        let mapped = if at < prefix {
            at
        } else if at == prefix && prev_end == prefix {
            // Pure insertion exactly at the chord: the typed text inherits the anchor.
            at
        } else if at < prev_end {
            // Inside a replaced span: the chord dies with the text it sat on.
            continue;
        } else {
            (at as i64 + delta).clamp(0, next.len() as i64) as usize
        };
        place(
            &mut rebased,
            &mut occupied,
            next,
            mapped,
            &chord.name,
            index,
        );
    }

    if pure_deletion {
        let boundaries: Vec<usize> = next
            .char_indices()
            .map(|(at, _)| at)
            .chain(std::iter::once(next.len()))
            .collect();
        for (index, chord) in chords
            .iter()
            .enumerate()
            .filter(|(_, chord)| clamped(chord.at as usize))
        {
            let intended = floor_char_boundary(next, prefix);
            // Nearest available spot: forward from the intended spot first (appended
            // after the occupant), then backward. No spot at all (an empty line, or every
            // boundary taken) keeps the intended spot, stacked as before.
            let spot = if !occupied.contains(&intended) {
                Some(intended)
            } else {
                boundaries
                    .iter()
                    .copied()
                    .filter(|at| *at > intended && !occupied.contains(at))
                    .min()
                    .or_else(|| {
                        boundaries
                            .iter()
                            .copied()
                            .filter(|at| *at < intended && !occupied.contains(at))
                            .max()
                    })
            };
            place(
                &mut rebased,
                &mut occupied,
                next,
                spot.unwrap_or(intended),
                &chord.name,
                index,
            );
        }
    }
    // Stable: distinct chords that land on one offset keep their input order (#83).
    rebased.sort_by_key(|(index, chord)| (chord.at, *index));
    rebased.into_iter().map(|(_, chord)| chord).collect()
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
#[cfg(test)]
pub fn utf16_to_byte_offsets(text: &str, offsets: &[u32]) -> Vec<u32> {
    offsets
        .iter()
        .map(|offset| utf16_to_byte_offset(text, *offset))
        .collect()
}

/// Inverse conversion, for diagnostics and round-trip tests. Snaps down to a scalar boundary.
#[cfg(test)]
pub fn byte_to_utf16_offset(text: &str, byte: u32) -> u32 {
    let at = floor_char_boundary(text, byte as usize);
    text[..at].chars().map(|ch| ch.len_utf16() as u32).sum()
}
