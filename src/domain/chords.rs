//! Chord anchors: normalization, the text-edit rebase, and the one-time UTF-16 → UTF-8
//! conversion used by the SwiftData migration.
//!
//! A chord normally decorates one character. The plain rebase never drops a chord for the
//! edit around it: a deletion with no replacement text clamps chords toward the deletion point
//! — moving forward to the nearest available spot when the point itself is taken, and bunching
//! at the point itself when no forward spot is free by default. A replacement stacks
//! selected chords on its first character unless the edit policy removes them.
//! Paragraph operations and pixel placement live in the sheet and chord lane.
//! Migration converts TextKit's UTF-16 offsets; the document uses UTF-8 byte offsets.

use std::collections::{BTreeSet, HashSet};
use std::ops::Range;

use serde::{Deserialize, Serialize};

use super::document::{Chord, Line};

/// User choices for subsequent lyric edits. Prior history and saved songs do not depend
/// on the current preferences to recover the placements they already recorded.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct LyricEditPolicy {
    pub keep_replaced: bool,
    pub keep_whole_line_offsets: bool,
    pub keep_deleted: bool,
    pub stick_at_insertion: bool,
    pub carry_joined: bool,
    pub paste_chords: bool,
    pub space_chords: bool,
}

impl Default for LyricEditPolicy {
    fn default() -> Self {
        Self {
            keep_replaced: true,
            keep_whole_line_offsets: true,
            keep_deleted: true,
            stick_at_insertion: true,
            carry_joined: true,
            paste_chords: true,
            space_chords: true,
        }
    }
}

/// Preserve every authored occurrence when distinct chords converge on one anchor.
pub(crate) fn mark_repeated(chords: &mut [Chord]) {
    let mut seen = HashSet::new();
    for chord in chords {
        chord.repeated = !seen.insert((chord.at, chord.name.to_ascii_lowercase()));
    }
}

fn redundant(chord: &Chord, seen: &mut HashSet<(u32, String)>) -> bool {
    !seen.insert((chord.at, chord.name.to_ascii_lowercase())) && !chord.repeated
}

/// Largest `at` not past the end of `text` that is on a UTF-8 scalar boundary.
fn floor_char_boundary(text: &str, at: usize) -> usize {
    let mut at = at.min(text.len());
    while at > 0 && !text.is_char_boundary(at) {
        at -= 1;
    }
    at
}

/// Every scalar boundary of `text`, including the append slot at its length.
fn boundaries(text: &str) -> Vec<usize> {
    text.char_indices()
        .map(|(at, _)| at)
        .chain(std::iter::once(text.len()))
        .collect()
}

/// The smallest available spot at or after `intended` among `boundaries`: the intended
/// spot itself when free, else the smallest free boundary after it (appended past the
/// occupant). `None` when no boundary at or after `intended` is free.
///
/// Never behind `intended`: a displaced chord must not leapfrog chords sitting before the
/// deletion point — falling backward past them inverted their musical order (a later chord
/// landed left of an earlier one, overlapping it). Callers stack at `intended` instead,
/// where the lane fans same-offset pills in input order.
fn forward_available(
    intended: usize,
    boundaries: &[usize],
    occupied: &BTreeSet<usize>,
) -> Option<usize> {
    boundaries
        .iter()
        .copied()
        .filter(|at| *at >= intended && !occupied.contains(at))
        .min()
}

/// Trim names, drop empties, clamp to the line length (on a scalar boundary), and stable-sort
/// ascending by offset.
///
/// Chords at one offset keep their input order; the lane fans them to the right.
/// Drop redundant unmarked duplicates from the input. A marked repeated occurrence
/// or an occurrence from a distinct original offset survives a clamp and later edits.
///
/// Chords whose offset had to clamp (past the end, or floored off a scalar) are placed after
/// every chord that kept its offset, and append to the nearest available spot at or after
/// their clamped spot when it is taken. They never move behind it: falling backward past a
/// kept chord would invert their order. When no spot at or after it is available they keep
/// the clamped spot, stacked in input order (the lane fans same-offset pills).
pub fn normalize_chords(line: &mut Line) {
    let boundaries = boundaries(&line.lyrics);
    let mut seen = HashSet::new();
    let mut occupied = BTreeSet::new();
    let mut placed = Vec::with_capacity(line.chords.len());
    let mut displaced = Vec::new();
    for (index, mut chord) in std::mem::take(&mut line.chords).into_iter().enumerate() {
        chord.name = chord.name.trim().to_owned();
        if chord.name.is_empty() || redundant(&chord, &mut seen) {
            continue;
        }
        let intended = floor_char_boundary(&line.lyrics, chord.at as usize);
        if intended == chord.at as usize {
            occupied.insert(intended);
            placed.push((index, chord));
        } else {
            displaced.push((index, chord, intended));
        }
    }
    for (index, chord, intended) in displaced {
        let spot = forward_available(intended, &boundaries, &occupied).unwrap_or(intended);
        occupied.insert(spot);
        placed.push((index, chord.with_offset(spot as u32)));
    }
    line.chords = finish_placement(placed);
}

fn finish_placement(mut placed: Vec<(usize, Chord)>) -> Vec<Chord> {
    placed.sort_unstable_by_key(|(index, chord)| (chord.at, *index));
    let mut chords: Vec<_> = placed.into_iter().map(|(_, chord)| chord).collect();
    mark_repeated(&mut chords);
    chords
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
/// - chords inside a replaced span (deleted text that other text takes the place of) move
///   to the span's first byte in the new text and stack there in input order — the
///   replacement's first character inherits their anchors, whether a chord sat exactly at
///   the span's start or strictly inside it, so keeping them does not depend on the
///   replacement's first character matching the old one or on where in the span they sat,
/// - chords inside a pure deletion — no replacement text in the span — clamp to the deletion
///   point instead of dropping, so backspacing or forward-deleting a line empty leaves its
///   chords bunched at offset 0 rather than destroying them one character at a time; a clamped
///   chord whose spot is already occupied appends to the nearest available spot at or after
///   the deletion point instead, and stacks at the deletion point when there is none — never
///   behind it, where it would leapfrog (and overlap) a chord that kept its place before
///   the deletion, inverting the two chords' order,
/// - chords after the change shift by the byte delta,
/// - a chord sitting exactly on a pure insertion point stays at that offset, so typing at the
///   chord's character keeps the chord there,
/// - the result is snapped to scalar boundaries, clamped, and stable-sorted by offset.
///
/// Multiple distinct chords at one offset survive in insertion order (#83); only an exact
/// duplicate (same *original* offset, case-insensitively equal name) is dropped, keeping the
/// first — same-name chords from different positions that clamp onto one spot both survive.
///
/// Idempotent for normalized input: `rebase(t, t, chords) == chords`.
#[cfg(test)]
pub fn rebase_chords(prev: &str, next: &str, chords: &[Chord]) -> Vec<Chord> {
    LyricSpan::between(prev, next, None).place_chords(next, chords, LyricEditPolicy::default())
}

/// [`rebase_chords`] with the post-edit caret (a byte in `next`, in the same coordinates
/// as chord offsets) as a disambiguation hint. A text-only diff cannot tell *which* copy
/// of a repeated character a deletion/insertion removed (`"aaaa" -> "aaa"`), so the
/// standard alignment arbitrarily picks the last possible span and chords after the real
/// edit point shift by one too few (the final chord teleports to the append slot). When
/// the standard alignment is a pure deletion or insertion, the anchored form picks the
/// maximal alignment whose span sits at the caret — backspace/forward-delete leave the
/// caret at the deletion point, typing leaves it at the end of the inserted text.
/// Replacements keep the standard alignment.
#[cfg(test)]
pub fn rebase_chords_anchored(
    prev: &str,
    next: &str,
    chords: &[Chord],
    caret_rel: usize,
) -> Vec<Chord> {
    LyricSpan::between(prev, next, Some(caret_rel)).place_chords(
        next,
        chords,
        LyricEditPolicy::default(),
    )
}

/// The `(prefix, suffix)` split for a rebase, optionally anchored at the post-edit caret
/// as described on [`rebase_chords_anchored`]. Without a caret (or for a replacement) this
/// is the standard maximal-prefix split.
fn anchored_split(prev: &str, next: &str, caret_rel: Option<usize>) -> (usize, usize) {
    let prefix_max = common_prefix_bytes(prev, next);
    let suffix_std = common_suffix_bytes(prev, next, prefix_max);
    let Some(caret_rel) = caret_rel else {
        return (prefix_max, suffix_std);
    };
    let pure_deletion = next.len() - suffix_std == prefix_max && prev.len() > next.len();
    let pure_insertion = prev.len() - suffix_std == prefix_max && next.len() > prev.len();
    if !pure_deletion && !pure_insertion {
        return (prefix_max, suffix_std);
    }
    // Every boundary between the earliest suffix alignment and the latest prefix
    // alignment describes the same splice. Pick the one nearest the caret.
    let shorter = prev.len().min(next.len());
    let earliest = shorter - common_suffix_bytes(prev, next, 0);
    let target = if pure_deletion {
        caret_rel
    } else {
        caret_rel.saturating_sub(next.len() - prev.len())
    };
    let target = target.clamp(earliest, prefix_max);
    let left = floor_char_boundary(prev, target);
    let right = prev[left..]
        .chars()
        .next()
        .map_or(left, |ch| (left + ch.len_utf8()).min(prefix_max));
    let start = if left.abs_diff(target) <= right.abs_diff(target) {
        left
    } else {
        right
    };
    (start, shorter - start)
}

/// One committed splice in lyric-relative UTF-8 coordinates. Chord placement does
/// not need to know whether the splice came from typing, paste, or IME.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct LyricSpan {
    start: usize,
    old_end: usize,
    new_end: usize,
}

impl LyricSpan {
    /// Prefer an observed selection over shared characters in the old and new text.
    /// A stale selection is accepted only when it explains the whole splice.
    pub(crate) fn selected(prev: &str, next: &str, range: Range<usize>) -> Option<Self> {
        let head = prev.get(..range.start)?;
        let tail = prev.get(range.end..)?;
        let body = next.strip_prefix(head)?.strip_suffix(tail)?;
        (range.start <= range.end).then_some(Self {
            start: range.start,
            old_end: range.end,
            new_end: range.start + body.len(),
        })
    }

    pub(crate) fn between(prev: &str, next: &str, caret: Option<usize>) -> Self {
        let (start, suffix) = anchored_split(prev, next, caret);
        Self {
            start,
            old_end: prev.len() - suffix,
            new_end: next.len() - suffix,
        }
    }

    pub(crate) fn replaces_whole_line(self, old_len: usize) -> bool {
        self.start == 0 && self.old_end == old_len && old_len > 0 && self.new_end > 0
    }

    pub(crate) fn place_chords(
        self,
        next: &str,
        chords: &[Chord],
        policy: LyricEditPolicy,
    ) -> Vec<Chord> {
        let Self {
            start,
            old_end,
            new_end,
        } = self;
        let deletion = start == new_end;
        let mut seen = HashSet::new();
        let mut occupied = BTreeSet::new();
        let mut placed = Vec::with_capacity(chords.len());
        let mut displaced = Vec::new();
        for (index, chord) in chords.iter().enumerate() {
            if redundant(chord, &mut seen) {
                continue;
            }
            let at = chord.at as usize;
            let mapped = if (start..old_end).contains(&at) {
                if deletion {
                    if policy.keep_deleted {
                        displaced.push((index, chord));
                    }
                    continue;
                }
                if !policy.keep_replaced {
                    continue;
                }
                start
            } else if at < start || at == start && policy.stick_at_insertion {
                at
            } else {
                new_end + (at - old_end)
            };
            let mapped = floor_char_boundary(next, mapped);
            occupied.insert(mapped);
            placed.push((index, chord.clone().with_offset(mapped as u32)));
        }

        if !displaced.is_empty() {
            let boundaries = boundaries(next);
            for (index, chord) in displaced {
                let spot = forward_available(start, &boundaries, &occupied).unwrap_or(start);
                occupied.insert(spot);
                placed.push((index, chord.clone().with_offset(spot as u32)));
            }
        }
        finish_placement(placed)
    }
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
