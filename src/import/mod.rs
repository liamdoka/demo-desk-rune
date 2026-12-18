//! Convert positioned OCR words into editable markup. No document or library writes.
mod chips;
mod native;

use crate::domain::{Chord, Line, SectionKind, SectionMark, mark_repeated};
use rune::Pixels;
use serde::Deserialize;
use std::io::Read;
use std::path::Path;
use unicode_segmentation::UnicodeSegmentation;
use uuid::Uuid;

pub struct Scan {
    pub image: Pixels,
    pub markup: String,
    pub capo: Option<u8>,
    pub review: Vec<String>,
    /// Chord ordinals in reading order, before any manual corrections.
    pub inferred: Vec<usize>,
}

pub enum Update {
    Image(Pixels),
    Progress(f32),
    Formatting,
}

pub fn scan(path: &Path, report: impl Fn(Update) -> bool + Sync) -> Result<Scan, String> {
    const LIMIT: u64 = 32 * 1024 * 1024;
    let mut bytes = Vec::new();
    std::fs::File::open(path)
        .and_then(|file| file.take(LIMIT + 1).read_to_end(&mut bytes))
        .map_err(|e| format!("Couldn’t open this screenshot: {e}"))?;
    if bytes.len() as u64 > LIMIT {
        return Err("Choose a screenshot smaller than 32 MB.".into());
    }
    let (image, words) = native::read(&bytes, Some(&report))?;
    if !report(Update::Formatting) {
        return Err("Import cancelled".into());
    }
    normalize(image, words)
}

pub fn scene_image() -> Pixels {
    native::read(include_bytes!("fixture.png"), None)
        .map(|(image, _)| image)
        .unwrap_or_default()
}

/// Normalized image coordinates, top-left origin. Another platform can supply these directly.
#[derive(Deserialize)]
struct Word {
    text: String,
    x: f32,
    w: f32,
    y: f32,
    h: f32,
    #[serde(skip)]
    inferred: bool,
}

type Row = Vec<Word>;

fn rows(mut words: Vec<Word>) -> Vec<Row> {
    words.sort_by(|a, b| a.y.total_cmp(&b.y));
    let mut rows: Vec<Row> = vec![];
    for word in words {
        if let Some(row) = rows.last_mut()
            && (word.y - row[0].y).abs() < 0.6 * word.h.min(row[0].h)
        {
            row.push(word);
        } else {
            rows.push(vec![word]);
        }
    }
    for row in &mut rows {
        row.sort_by(|a, b| a.x.total_cmp(&b.x));
    }
    rows
}

fn root(name: &str) -> Option<&str> {
    let tail = name.strip_prefix(|c: char| ('A'..='G').contains(&c))?;
    Some(tail.strip_prefix(['b', '#', '♯', '♭']).unwrap_or(tail))
}

fn is_chord(name: &str) -> bool {
    let name = match name.split_once('/') {
        Some((name, bass)) if root(bass) == Some("") => name,
        Some(_) => return false,
        None => name,
    };
    let Some(mut suffix) = root(name) else {
        return false;
    };
    while !suffix.is_empty() {
        let Some(rest) = ["maj", "min", "dim", "aug", "sus", "add", "m", "M"]
            .iter()
            .find_map(|s| suffix.strip_prefix(s))
            .or_else(|| {
                suffix.strip_prefix(|c: char| c.is_ascii_digit() || "#bø°+-()".contains(c))
            })
        else {
            return false;
        };
        suffix = rest;
    }
    true
}

fn heading(text: &str) -> Option<&str> {
    let inner = text.strip_suffix(']')?;
    if let Some(title) = inner.strip_prefix('[') {
        return Some(title.trim()).filter(|t| !t.is_empty() && !t.contains(']'));
    }
    // A bracket can look like L or I. Only repair it for known headings.
    let title = inner.strip_prefix(['L', 'I'])?.trim();
    (kind(title) != SectionKind::Custom).then_some(title)
}

fn kind(title: &str) -> SectionKind {
    let name = title.trim_end_matches(|c: char| c.is_ascii_digit() || c.is_whitespace());
    SectionKind::ALL
        .into_iter()
        .find(|k| k.display_name().eq_ignore_ascii_case(name))
        .unwrap_or(SectionKind::Custom)
}

fn escape(s: &str) -> String {
    s.replace('\\', "\\\\")
        .replace('[', "\\[")
        .replace(']', "\\]")
        .replace('{', "\\{")
}

fn normalize(image: Pixels, words: Vec<Word>) -> Result<Scan, String> {
    let mut scan = Scan {
        image,
        markup: String::new(),
        capo: None,
        review: vec![],
        inferred: vec![],
    };
    let mut lines = vec![];
    let mut pending: Row = vec![];
    let mut ordinal = 0;
    let mut rows = rows(words);
    scan.image.with_rgba(|w, h, bytes| {
        chips::recover(&mut rows, bytes, w as usize, h as usize, &mut scan.review)
    });
    for row in rows {
        let text = row
            .iter()
            .map(|w| w.text.as_str())
            .collect::<Vec<_>>()
            .join(" ");
        if text.starts_with("Tuning:") || text.starts_with("Capo:") {
            if let Some((_, value)) = text.split_once("Capo:") {
                let value = value.trim();
                scan.capo = if value.starts_with("No capo") {
                    Some(0)
                } else {
                    value
                        .trim_start_matches("fret ")
                        .split_whitespace()
                        .next()
                        .and_then(|s| s.parse().ok())
                        .filter(|v| *v <= 12)
                };
            }
            continue;
        }
        let count = row.iter().filter(|w| is_chord(&w.text)).count();
        let chord_row = count == row.len() || (count >= 2 && count * 2 > row.len());
        let title = heading(&text);
        let gap = pending
            .first()
            .is_some_and(|p| row[0].y - p.y > 2.8 * p.h.max(row[0].h));
        if !pending.is_empty() && (chord_row || title.is_some() || gap) {
            lines.push(align(&pending, &[]));
            pending.clear();
        }
        if let Some(title) = title {
            lines.push(format!("{{{title}}}"));
        } else if chord_row {
            for word in &row {
                if is_chord(&word.text) {
                    if word.inferred {
                        scan.inferred.push(ordinal);
                    }
                    ordinal += 1;
                } else {
                    scan.review.push(format!(
                        "Unclear chord “{}” on row {}",
                        word.text,
                        lines.len() + 1
                    ));
                }
            }
            pending = row;
        } else {
            lines.push(align(&pending, &row));
            pending.clear();
        }
    }
    if !pending.is_empty() {
        lines.push(align(&pending, &[]));
    }
    if lines.is_empty() {
        return Err("No sheet text found. Try a clearer screenshot with larger type.".into());
    }
    scan.markup = lines.join("\n");
    Ok(scan)
}

/// Vision's accurate mode gives word boxes. Approximate positions within each word,
/// counting graphemes rather than bytes. Chords beyond the lyric share the append slot.
fn align(chords: &[Word], words: &[Word]) -> String {
    let mut lyrics = String::new();
    let mut anchors = vec![];
    for word in words {
        if !lyrics.is_empty() {
            lyrics.push(' ');
        }
        let width = word.w / word.text.graphemes(true).count().max(1) as f32;
        for (i, glyph) in word.text.graphemes(true).enumerate() {
            anchors.push((word.x + i as f32 * width, lyrics.len()));
            lyrics.push_str(glyph);
        }
    }
    if let Some(last) = words.last() {
        anchors.push((last.x + last.w, lyrics.len()));
    }
    let mut out = String::new();
    let mut start = 0;
    for chord in chords {
        let at = anchors
            .iter()
            .min_by(|a, b| (a.0 - chord.x).abs().total_cmp(&(b.0 - chord.x).abs()))
            .map_or(0, |a| a.1)
            .max(start);
        out.push_str(&escape(&lyrics[start..at]));
        start = at;
        if is_chord(&chord.text) {
            out.push_str(&format!(
                "[{}]",
                chord.text.replace('♯', "#").replace('♭', "b")
            ));
        } // Unclear chord tokens appear in the review hint, never in the lyrics.
    }
    out + &escape(&lyrics[start..])
}

/// Braces on their own line mark a section. Bracketed chords sit at the next
/// character. Parsing the same notation for preview and creation keeps them in sync.
///
/// A new song always opens with a section, so a sheet with no heading starts `Verse 1`.
pub fn parse(markup: &str) -> Result<Vec<Line>, String> {
    parse_inner(markup, false)
}

/// Parse for an append. Unlike [`parse`], a sheet that starts with lyrics and no heading keeps
/// those lines unmarked: they continue the current song's last section, so a screenshot taken
/// mid-section composes instead of inventing a second `Verse 1`.
pub fn parse_append(markup: &str) -> Result<Vec<Line>, String> {
    parse_inner(markup, true)
}

fn parse_inner(markup: &str, open_start: bool) -> Result<Vec<Line>, String> {
    if markup.len() > 128 * 1024 {
        return Err("This sheet is too large. Import a smaller part.".into());
    }
    let mut lines = vec![];
    let mut section = None;
    for (index, raw) in markup.lines().enumerate() {
        let number = index + 1;
        if let Some(title) = raw.trim().strip_prefix('{') {
            let title = title
                .strip_suffix('}')
                .map(str::trim)
                .filter(|t| !t.is_empty())
                .ok_or_else(|| format!("Line {number}: use {{Verse}} for a section."))?;
            if section.is_some() {
                lines.push(Line {
                    section: section.take(),
                    ..Line::default()
                });
            }
            section = Some(mark(title));
            continue;
        }
        if !open_start && lines.is_empty() && section.is_none() {
            section = Some(mark("Verse 1"));
        }
        let mut line = Line {
            section: section.take(),
            ..Line::default()
        };
        let mut chars = raw.chars();
        while let Some(c) = chars.next() {
            match c {
                '\\' => line.lyrics.push(chars.next().unwrap_or('\\')),
                '[' => {
                    let (name, rest) = chars
                        .as_str()
                        .split_once(']')
                        .filter(|(name, _)| !name.trim().is_empty() && !name.contains('['))
                        .ok_or_else(|| format!("Line {number}: use [G] for a chord."))?;
                    line.chords
                        .push(Chord::new(line.lyrics.len() as u32, name.trim()));
                    chars = rest.chars();
                }
                ']' => return Err(format!("Line {number}: unmatched closing bracket.")),
                _ => line.lyrics.push(c),
            }
        }
        mark_repeated(&mut line.chords);
        lines.push(line);
    }
    if section.is_some() {
        lines.push(Line {
            section,
            ..Line::default()
        });
    }
    if !lines
        .iter()
        .any(|line| !line.lyrics.trim().is_empty() || !line.chords.is_empty())
    {
        return Err("Add lyrics or chords before importing.".into());
    }
    Ok(lines)
}

fn mark(title: &str) -> SectionMark {
    SectionMark {
        id: Uuid::nil(),
        kind: kind(title),
        title: title.into(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn word(text: &str, x: f32, y: f32) -> Word {
        Word {
            text: text.into(),
            x,
            y,
            w: 0.15,
            h: 0.04,
            inferred: false,
        }
    }

    #[test]
    fn unordered_fragments_anchors_and_metadata() {
        let scan = normalize(
            Pixels::new(),
            vec![
                word("Capo: No capo", 0.1, 0.05),
                word("LIntro]", 0.1, 0.12),
                word("D/F♯", 0.35, 0.18),
                word("G", 0.1, 0.19),
                word("G", 0.6, 0.19),
                word("[Verse 2]", 0.1, 0.26),
                word("G", 0.05, 0.34),
                word("C", 0.4, 0.34),
                word("glow", 0.4, 0.4),
                word("Café", 0.1, 0.4),
                word("[Chorus]", 0.1, 0.50),
                word("Bm7", 0.2, 0.56),
                word("I...", 0.1, 0.62),
            ],
        )
        .unwrap();
        let lines = parse(&scan.markup).unwrap();
        assert_eq!(scan.capo, Some(0));
        assert_eq!(lines.len(), 3);
        assert_eq!(lines[0].section.as_ref().unwrap().kind, SectionKind::Intro);
        assert_eq!(lines[0].lyrics, "");
        assert_eq!(lines[0].chords[1].name, "D/F#");
        assert!(lines[0].chords[2].repeated);
        assert_eq!(lines[1].section.as_ref().unwrap().kind, SectionKind::Verse);
        assert_eq!(lines[1].lyrics, "Café glow");
        assert_eq!(lines[1].chords[1].at, 6);
        assert_eq!(lines[2].section.as_ref().unwrap().kind, SectionKind::Chorus);
    }

    #[test]
    fn empty_sections_and_literal_brackets_survive_corrections() {
        let lines = parse("{Intro}\n{Solo}\n[G]🌊[D/F#] \\[repeat\\]\n{Outro}").unwrap();
        assert_eq!(lines.len(), 3);
        assert_eq!(lines[1].lyrics, "🌊 [repeat]");
        assert_eq!(lines[1].chords[1].at, 4);
        assert!(lines[2].lyrics.is_empty());
        assert!(parse("word [Am").is_err());
        assert!(parse("{Verse}").is_err());
    }

    #[test]
    fn append_parse_continues_the_current_section_until_a_heading() {
        let lines = parse_append(
            "[G]mid-verse [C]line\n[D]still the same section\n{Chorus}\n[E]a new section",
        )
        .unwrap();
        assert_eq!(lines.len(), 3);
        assert!(lines[0].section.is_none());
        assert!(lines[1].section.is_none());
        assert_eq!(lines[0].chords[0].name, "G");
        assert_eq!(lines[0].chords[1].at, 10);
        let mark = lines[2].section.as_ref().unwrap();
        assert_eq!(mark.kind, SectionKind::Chorus);
        assert_eq!(mark.title, "Chorus");
        assert_eq!(lines[2].lyrics, "a new section");

        // Creating a new song still requires a first section.
        let fresh = parse("[G]mid-verse [C]line").unwrap();
        assert_eq!(fresh[0].section.as_ref().unwrap().title, "Verse 1");
        assert!(parse_append("{Chorus}").is_err(), "no content to append");
    }
}
