//! Chord anchors: normalization, the text-edit rebase, and the one-time UTF-16 → UTF-8
//! conversion used by the SwiftData migration.
//!
//! A chord normally decorates one character. The plain rebase never drops a chord for the
//! edit around it: a deletion with no replacement text clamps chords toward the deletion point
//! — moving forward to the nearest available spot when the point itself is taken, and bunching
//! at the point itself when no forward spot is free — and a replacement stacks the chords inside
//! its span on the replacement's first character, so clearing or replacing text keeps every
//! chord, in its original order;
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
    occupied: &std::collections::BTreeSet<usize>,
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
/// Multiple *distinct* chords may share one offset (#83): they are preserved in their original
/// (insertion) order, which the lane paints fanned to the right. Only an exact duplicate — the
/// same *original* offset and a case-insensitively equal name — is dropped, deterministically
/// keeping the first occurrence, so a paste/undo rebuild cannot stack invisible duplicates.
/// Two same-name chords from *different* original offsets that clamp onto one spot are not
/// duplicates: both survive there (stacked), because the clamp must not destroy a chord.
///
/// Chords whose offset had to clamp (past the end, or floored off a scalar) are placed after
/// every chord that kept its offset, and append to the nearest available spot at or after
/// their clamped spot when it is taken. They never move behind it: falling backward past a
/// kept chord would invert their order. When no spot at or after it is available they keep
/// the clamped spot, stacked in input order (the lane fans same-offset pills).
pub fn normalize_chords(line: &mut Line) {
    let boundaries = boundaries(&line.lyrics);
    let displaced = |at: usize| {
        at > line.lyrics.len() || floor_char_boundary(&line.lyrics, at) != at.min(line.lyrics.len())
    };
    fn place(
        placed: &mut Vec<(usize, usize, Chord)>,
        occupied: &mut std::collections::BTreeSet<usize>,
        at: usize,
        name: &str,
        index: usize,
        original_at: usize,
    ) {
        let at = at as u32;
        if placed.iter().any(|(_, kept_original, kept)| {
            *kept_original == original_at && kept.name.eq_ignore_ascii_case(name)
        }) {
            return;
        }
        occupied.insert(at as usize);
        placed.push((
            index,
            original_at,
            Chord {
                at,
                name: name.to_string(),
            },
        ));
    }

    // Placed chords carry their input index so the final order is stable against the
    // input, not against the two placement passes.
    let mut placed: Vec<(usize, usize, Chord)> = Vec::with_capacity(line.chords.len());
    let mut occupied: std::collections::BTreeSet<usize> = std::collections::BTreeSet::new();

    for (index, chord) in line.chords.iter().enumerate() {
        let name = chord.name.trim();
        if name.is_empty() || displaced(chord.at as usize) {
            continue;
        }
        place(
            &mut placed,
            &mut occupied,
            chord.at as usize,
            name,
            index,
            chord.at as usize,
        );
    }
    for (index, chord) in line.chords.iter().enumerate() {
        let name = chord.name.trim();
        if name.is_empty() || !displaced(chord.at as usize) {
            continue;
        }
        let intended = floor_char_boundary(&line.lyrics, chord.at as usize);
        let spot = forward_available(intended, &boundaries, &occupied).unwrap_or(intended);
        place(
            &mut placed,
            &mut occupied,
            spot,
            name,
            index,
            chord.at as usize,
        );
    }
    placed.sort_by_key(|(index, _, chord)| (chord.at, *index));
    line.chords = placed.into_iter().map(|(_, _, chord)| chord).collect();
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
pub fn rebase_chords(prev: &str, next: &str, chords: &[Chord]) -> Vec<Chord> {
    rebase_inner(prev, next, chords, None)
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
pub fn rebase_chords_anchored(
    prev: &str,
    next: &str,
    chords: &[Chord],
    caret_rel: usize,
) -> Vec<Chord> {
    rebase_inner(prev, next, chords, Some(caret_rel))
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
    // Every split attaining the maximal matched total is a feasible explanation of the
    // edit; repeated characters make several of them identical as text. Pick the feasible
    // split whose span sits at the caret.
    let total_max = (0..=prefix_max)
        .map(|p| p + common_suffix_bytes(prev, next, p))
        .max()
        .unwrap_or(0);
    let feasible: Vec<(usize, usize)> = (0..=prefix_max)
        .map(|p| (p, common_suffix_bytes(prev, next, p)))
        .filter(|&(p, s)| {
            p + s == total_max
                && (pure_deletion && next.len() - s == p || pure_insertion && prev.len() - s == p)
        })
        .collect();
    let target = if pure_deletion {
        caret_rel
    } else {
        caret_rel.saturating_sub(next.len() - prev.len())
    };
    feasible
        .into_iter()
        .min_by_key(|&(p, _)| (p.abs_diff(target), p))
        .unwrap_or((prefix_max, suffix_std))
}

fn rebase_inner(prev: &str, next: &str, chords: &[Chord], caret_rel: Option<usize>) -> Vec<Chord> {
    let (prefix, suffix) = anchored_split(prev, next, caret_rel);
    let prev_end = prev.len() - suffix;
    let next_end = next.len() - suffix;
    let delta = next.len() as i64 - prev.len() as i64;

    let pure_deletion = next_end == prefix;
    // Chords clamped out of a pure-deletion span are placed second, after every chord that
    // kept or shifted its anchor, so a clamped chord can tell which spots are taken and
    // append to the nearest available one at or after the deletion point instead of
    // stacking on an occupied position.
    let clamped = |at: usize| pure_deletion && at >= prefix && at < prev_end;
    // Chords strictly inside a *replaced* span (replacement text present) are likewise
    // placed second, but stack on the span's first byte in `next` — the first character
    // of the replacement text — instead of dying with the text they sat on.
    let replaced = next_end > prefix && prev_end > prefix;
    let inside_replaced = |at: usize| replaced && at > prefix && at < prev_end;

    fn place(
        rebased: &mut Vec<(usize, usize, Chord)>,
        occupied: &mut std::collections::BTreeSet<usize>,
        next: &str,
        mapped: usize,
        name: &str,
        index: usize,
        original_at: usize,
    ) -> bool {
        let mapped = floor_char_boundary(next, mapped) as u32;
        // Exact duplicates are judged on the *original* offset and name: two same-name
        // chords from different positions that clamp onto one spot are not duplicates
        // and both survive there, while a true input duplicate still drops.
        let duplicate = rebased.iter().any(|(_, kept_original, kept)| {
            *kept_original == original_at && kept.name.eq_ignore_ascii_case(name)
        });
        if duplicate {
            return false;
        }
        occupied.insert(mapped as usize);
        rebased.push((
            index,
            original_at,
            Chord {
                at: mapped,
                name: name.to_string(),
            },
        ));
        true
    }

    // Placed chords carry their input index so the final order is stable against the
    // input, not against the two placement passes (#83 fan order).
    let mut rebased: Vec<(usize, usize, Chord)> = Vec::with_capacity(chords.len());
    let mut occupied: std::collections::BTreeSet<usize> = std::collections::BTreeSet::new();

    for (index, chord) in chords.iter().enumerate() {
        let at = chord.at as usize;
        if clamped(at) || inside_replaced(at) {
            continue;
        }
        let mapped = if at < prefix {
            at
        } else if at == prefix {
            // Exactly at the change's start: the typed/replacement text inherits the
            // anchor. (A pure deletion's chord at the point is `clamped` above and handled
            // by the second pass; reaching here means text now starts at this offset.)
            // Keeping it here makes survival independent of whether the replacement's
            // first character happens to match the old one — with a match the common
            // prefix extends past the chord and it survived anyway, with a different
            // character it silently died.
            at
        } else if at < prev_end {
            // Unreachable today (`inside_replaced` skips these above); kept as the
            // defensive drop if the span predicates ever change.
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
            at,
        );
    }

    if pure_deletion {
        let boundaries = boundaries(next);
        for (index, chord) in chords
            .iter()
            .enumerate()
            .filter(|(_, chord)| clamped(chord.at as usize))
        {
            let intended = floor_char_boundary(next, prefix);
            // Nearest available spot at or after the deletion point; none there (the line
            // ends there, or every later boundary is taken) keeps the intended spot,
            // stacked in input order behind the chords already there.
            let spot = forward_available(intended, &boundaries, &occupied);
            place(
                &mut rebased,
                &mut occupied,
                next,
                spot.unwrap_or(intended),
                &chord.name,
                index,
                chord.at as usize,
            );
        }
    }
    if replaced {
        // Stack every strictly-inside chord on the replacement's first byte, in input
        // order behind any chord already anchored there (the lane fans same-offset
        // pills). They anchor to that first character as the replacement is typed out
        // around them; they are never dropped for sitting mid-span.
        let intended = floor_char_boundary(next, prefix);
        for (index, chord) in chords
            .iter()
            .enumerate()
            .filter(|(_, chord)| inside_replaced(chord.at as usize))
        {
            place(
                &mut rebased,
                &mut occupied,
                next,
                intended,
                &chord.name,
                index,
                chord.at as usize,
            );
        }
    }
    // Stable: distinct chords that land on one offset keep their input order (#83).
    rebased.sort_by_key(|(index, _, chord)| (chord.at, *index));
    rebased.into_iter().map(|(_, _, chord)| chord).collect()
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
