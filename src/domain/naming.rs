//! Derived names and labels: section titles, take numbers, take display names, main-take
//! selection, duration and date formatting.
//!
//! Naming intentionally uses two different rules (`04-engineering-standards.md` §49):
//! section titles are **count-based** (`count + 1`, so deleting `Verse 2` makes the next Verse
//! `Verse 2` again); take numbers are **max-based** (`max + 1`, so gaps are never reused).

use time::OffsetDateTime;
use time::format_description::well_known::Rfc3339;

use super::document::{SectionKind, Song, Take, Timestamp};

/// Section title for a new section of `kind`: `count(sections of kind) + 1`.
pub fn next_section_title(song: &Song, kind: SectionKind) -> String {
    let count = song
        .sections()
        .iter()
        .filter(|section| section.kind == kind)
        .count()
        + 1;
    format!("{} {count}", kind.display_name())
}

/// Next song-wide take number: `max(existing) + 1`; gaps are never reused.
pub fn next_take_number(song: &Song) -> u16 {
    song.takes
        .iter()
        .map(|take| take.number)
        .max()
        .unwrap_or(0)
        .saturating_add(1)
}

/// The most tags a take may carry.
const MAX_TAKE_TAGS: usize = 12;

/// The most characters one (normalized) tag may carry.
const MAX_TAKE_TAG_CHARS: usize = 24;

/// Normalize free-form take tags: trim each value, strip *one* leading `#`, lowercase, drop
/// empties, de-duplicate case-insensitively (preserving first occurrence) and cap the result at
/// 12 tags of at most 24 chars each.
pub fn normalize_take_tags<T: AsRef<str>>(tags: impl IntoIterator<Item = T>) -> Vec<String> {
    let mut normalized: Vec<String> = Vec::new();
    for tag in tags {
        if normalized.len() >= MAX_TAKE_TAGS {
            break;
        }
        let trimmed = tag.as_ref().trim();
        let stripped = trimmed.strip_prefix('#').unwrap_or(trimmed).trim();
        let lowered: String = stripped
            .to_lowercase()
            .chars()
            .take(MAX_TAKE_TAG_CHARS)
            .collect();
        if lowered.is_empty() || normalized.contains(&lowered) {
            continue;
        }
        normalized.push(lowered);
    }
    normalized
}

/// The most characters a custom take name may carry.
const MAX_TAKE_NAME_CHARS: usize = 80;

/// Normalize a custom take name: trim, collapse internal whitespace (line breaks and control
/// characters become spaces), cap the result at 80 characters, and treat a blank result as
/// "no custom name" (`None`, restoring the derived name).
pub fn normalize_take_name(raw: &str) -> Option<String> {
    let cleaned: String = raw
        .chars()
        .map(|c| if c.is_control() { ' ' } else { c })
        .collect();
    let collapsed = cleaned.split_whitespace().collect::<Vec<_>>().join(" ");
    if collapsed.is_empty() {
        return None;
    }
    let capped: String = collapsed.chars().take(MAX_TAKE_NAME_CHARS).collect();
    let trimmed = capped.trim_end();
    (!trimmed.is_empty()).then(|| trimmed.to_string())
}

/// A take's default title, used when no custom name is stored: `"Take N"`.
pub fn take_default_title(take: &Take) -> String {
    format!("Take {}", take.number)
}

/// A take's default display name: `"<section snapshot> (take N)"`.
pub fn take_default_display_name(take: &Take) -> String {
    format!("{} (take {})", take.section_snapshot, take.number)
}

/// A take's row/review title: the custom name when set, otherwise `"Take N"`.
pub fn take_title(take: &Take) -> String {
    take.name
        .clone()
        .unwrap_or_else(|| take_default_title(take))
}

/// Derived take name for menus and assistive technology: the custom name when set, otherwise
/// `"<section snapshot> (take N)"`. Renaming never rewrites the section snapshot.
pub fn take_display_name(take: &Take) -> String {
    take.name
        .clone()
        .unwrap_or_else(|| take_default_display_name(take))
}

/// The main take: the stored id when it matches a row, otherwise the earliest created.
///
/// Ties are broken by take number and then id.
pub fn main_take(song: &Song) -> Option<&Take> {
    if let Some(id) = song.main_take
        && let Some(take) = song.takes.iter().find(|take| take.id == id)
    {
        return Some(take);
    }
    song.takes
        .iter()
        .min_by_key(|take| (timestamp_nanos(&take.created_at), take.number, take.id))
}

/// Chronological key for RFC3339 strings; unparseable values sort last rather than winning.
fn timestamp_nanos(text: &str) -> i128 {
    parse_timestamp(text)
        .map(|value| value.unix_timestamp_nanos())
        .unwrap_or(i128::MAX)
}

/// `m:ss` / `mm:ss`, rounded to the nearest second (`TakeDisplay.clock`).
pub fn format_duration(seconds: f64) -> String {
    let total = seconds.max(0.0).round() as i64;
    format!("{}:{:02}", total / 60, total % 60)
}

/// Relative wording copied from the sidebar's `Created …` meta.
///
/// Apple's `.relative(presentation: .named)` yields named units ("yesterday", "last week"); this
/// reproduces that shape without a formatter dependency. Time is injected, never read.
#[cfg(test)]
pub fn relative_date(now: OffsetDateTime, then: OffsetDateTime) -> String {
    let seconds = (now - then).whole_seconds();
    if seconds <= 0 {
        return "now".to_string();
    }
    if seconds < 60 {
        return unit(seconds, "second");
    }
    let minutes = seconds / 60;
    if seconds < 3_600 {
        return unit(minutes, "minute");
    }
    let hours = seconds / 3_600;
    if seconds < 86_400 {
        return unit(hours, "hour");
    }
    let days = seconds / 86_400;
    match days {
        1 => "yesterday".to_string(),
        2..=6 => format!("{days} days ago"),
        7..=13 => "last week".to_string(),
        14..=29 => format!("{} weeks ago", days / 7),
        30..=59 => "last month".to_string(),
        60..=364 => format!("{} months ago", days / 30),
        365..=729 => "last year".to_string(),
        _ => format!("{} years ago", days / 365),
    }
}

#[cfg(test)]
fn unit(count: i64, name: &str) -> String {
    if count == 1 {
        format!("1 {name} ago")
    } else {
        format!("{count} {name}s ago")
    }
}

/// Sidebar meta: `"Created 3 days ago"`.
#[cfg(test)]
pub fn created_label(now: OffsetDateTime, then: OffsetDateTime) -> String {
    format!("Created {}", relative_date(now, then))
}

/// Parse an RFC3339 timestamp. Invalid values are surfaced as `None` (the store decides what to
/// do with a corrupt document).
pub fn parse_timestamp(text: &str) -> Option<OffsetDateTime> {
    OffsetDateTime::parse(text, &Rfc3339).ok()
}

/// Format an RFC3339 timestamp for persistence/migration.
pub fn format_timestamp(value: OffsetDateTime) -> Timestamp {
    value.format(&Rfc3339).unwrap_or_default()
}

impl Song {
    /// Note the name overlap with the `main_take` field; call sites are unambiguous.
    pub fn main_take(&self) -> Option<&Take> {
        main_take(self)
    }
}
