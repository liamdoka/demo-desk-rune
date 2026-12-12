//! Chord-name transposition: parse a symbol's root and optional slash bass, leave the quality
//! untouched, and choose a key-aware sharp or flat spelling.
//!
//! The document stores chords in the song's written key. A [`ChordDisplay`] is the view/input
//! transform for a saved transpose offset: names render through it, typed names are converted
//! back before they reach the document.

use super::Song;

/// Which enharmonic names a transposition writes for black keys.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Spelling {
    Sharps,
    Flats,
}

const SHARP_NAMES: [&str; 12] = [
    "C", "C#", "D", "D#", "E", "F", "F#", "G", "G#", "A", "A#", "B",
];
const FLAT_NAMES: [&str; 12] = [
    "C", "Db", "D", "Eb", "E", "F", "Gb", "G", "Ab", "A", "Bb", "B",
];

/// The written-to-display mapping for one song's transpose setting.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ChordDisplay {
    transpose: i8,
    display_spelling: Spelling,
    input_spelling: Spelling,
}

impl ChordDisplay {
    /// Identity: a song without a loaded transpose.
    pub fn identity() -> Self {
        Self {
            transpose: 0,
            display_spelling: Spelling::Sharps,
            input_spelling: Spelling::Sharps,
        }
    }

    /// The view transform for `song` in its written key.
    pub fn for_song(song: &Song) -> Self {
        Self {
            transpose: song.transpose,
            display_spelling: spelling_for_key(song.key.as_deref(), song.transpose),
            input_spelling: if song.key.is_some() {
                spelling_for_key(song.key.as_deref(), 0)
            } else {
                spelling_for_key(None, song.transpose)
            },
        }
    }

    /// A stored chord symbol as the user should read it.
    pub fn name(&self, name: &str) -> String {
        transpose_chord(name, self.transpose, self.display_spelling)
    }

    /// A chord symbol the user typed in the displayed key, ready to store.
    pub fn input(&self, name: &str) -> String {
        transpose_chord(name, -self.transpose, self.input_spelling)
    }
}

/// The key to show for a song's transpose setting, preserving a mode suffix such as `m`.
pub fn transpose_key(key: &str, semitones: i8) -> Option<String> {
    let (root, used) = parse_note(key)?;
    let spelling = spelling_for_key(Some(key), semitones);
    let pitch = (i16::from(root) + i16::from(semitones)).rem_euclid(12) as usize;
    Some(format!("{}{}", note_name(pitch, spelling), &key[used..]))
}

/// The spelling a transposed song should use. Keys with flats in their signatures prefer flats;
/// `C#`/`F#` keep sharps. With no key, the transpose direction decides.
pub fn spelling_for_key(key: Option<&str>, semitones: i8) -> Spelling {
    if let Some(root) = key.and_then(parse_root_pitch) {
        let target = (root + i16::from(semitones)).rem_euclid(12) as usize;
        return spelling_for_pitch(target);
    }
    if semitones < 0 {
        Spelling::Flats
    } else {
        Spelling::Sharps
    }
}

/// Transpose a chord symbol by semitones. The suffix (`m7`, `sus4`, `add9`, …) is preserved
/// verbatim; the root and an optional slash bass are moved. Names that are not parseable chord
/// symbols are returned unchanged.
pub fn transpose_chord(name: &str, semitones: i8, spelling: Spelling) -> String {
    if semitones == 0 {
        return name.to_owned();
    }
    let Some(chord) = parse_chord(name) else {
        return name.to_owned();
    };
    let root = (i16::from(chord.root) + i16::from(semitones)).rem_euclid(12) as usize;
    let mut out = note_name(root, spelling).to_owned();
    out.push_str(chord.suffix);
    if let Some(bass) = chord.bass {
        let bass = (i16::from(bass) + i16::from(semitones)).rem_euclid(12) as usize;
        out.push('/');
        out.push_str(note_name(bass, spelling));
    }
    out
}

struct ParsedChord<'a> {
    root: u8,
    suffix: &'a str,
    bass: Option<u8>,
}

fn parse_chord(name: &str) -> Option<ParsedChord<'_>> {
    let (root, used) = parse_note(name)?;
    let rest = &name[used..];
    if rest.matches('/').count() > 1 {
        return None;
    }
    let mut suffix = rest;
    let mut bass = None;
    if let Some(slash) = rest.rfind('/')
        && !rest[..slash].contains('/')
        && let Some((note, after)) = parse_note(&rest[slash + 1..])
        && slash + 1 + after == rest.len()
    {
        suffix = &rest[..slash];
        bass = Some(note);
    }
    Some(ParsedChord { root, suffix, bass })
}

/// Parse a root note at the start of `text`; return its pitch class and the bytes consumed.
fn parse_note(text: &str) -> Option<(u8, usize)> {
    let letter = text.chars().next()?;
    let mut pitch: i16 = match letter.to_ascii_uppercase() {
        'C' => 0,
        'D' => 2,
        'E' => 4,
        'F' => 5,
        'G' => 7,
        'A' => 9,
        'B' => 11,
        _ => return None,
    };
    let mut used = letter.len_utf8();
    let mut rest = &text[used..];
    loop {
        if let Some(rest_after) = rest.strip_prefix('#').or_else(|| rest.strip_prefix('♯')) {
            pitch += 1;
            used += rest.len() - rest_after.len();
            rest = rest_after;
        } else if let Some(rest_after) = rest.strip_prefix('b').or_else(|| rest.strip_prefix('♭'))
        {
            pitch -= 1;
            used += rest.len() - rest_after.len();
            rest = rest_after;
        } else {
            break;
        }
    }
    Some(((pitch.rem_euclid(12)) as u8, used))
}

fn parse_root_pitch(key: &str) -> Option<i16> {
    parse_note(key).map(|(pitch, _)| i16::from(pitch))
}

fn spelling_for_pitch(pitch: usize) -> Spelling {
    match pitch {
        // F, Eb, Ab, Bb — the app's flat-side keys.
        3 | 5 | 8 | 10 => Spelling::Flats,
        _ => Spelling::Sharps,
    }
}

fn note_name(pitch: usize, spelling: Spelling) -> &'static str {
    match spelling {
        Spelling::Sharps => SHARP_NAMES[pitch % 12],
        Spelling::Flats => FLAT_NAMES[pitch % 12],
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn transposes_roots_suffixes_and_slash_basses() {
        assert_eq!(transpose_chord("C", 2, Spelling::Sharps), "D");
        assert_eq!(transpose_chord("Am7", 2, Spelling::Sharps), "Bm7");
        assert_eq!(transpose_chord("F#m7/C#", 1, Spelling::Sharps), "Gm7/D");
        assert_eq!(transpose_chord("Bb", -1, Spelling::Flats), "A");
        assert_eq!(transpose_chord("C/E", 1, Spelling::Sharps), "C#/F");
        assert_eq!(transpose_chord("C7#9", 1, Spelling::Sharps), "C#7#9");
        assert_eq!(transpose_chord("C6/9", 2, Spelling::Sharps), "D6/9");
    }

    #[test]
    fn leaves_unparseable_names_alone() {
        for name in ["N.C.", "x2", "(C)", "C/E/G", ""] {
            assert_eq!(transpose_chord(name, 3, Spelling::Sharps), name);
        }
    }

    #[test]
    fn transposes_keys_and_modes() {
        assert_eq!(transpose_key("C", 2), Some("D".to_owned()));
        assert_eq!(transpose_key("Am", 3), Some("Cm".to_owned()));
        assert_eq!(transpose_key("Eb", 1), Some("E".to_owned()));
        assert_eq!(transpose_key("C", 1), Some("C#".to_owned()));
    }

    #[test]
    fn chooses_flat_or_sharp_spelling_from_the_target_key() {
        assert_eq!(spelling_for_key(Some("C"), 3), Spelling::Flats);
        assert_eq!(spelling_for_key(Some("C"), 2), Spelling::Sharps);
        assert_eq!(spelling_for_key(None, -2), Spelling::Flats);
        assert_eq!(spelling_for_key(None, 2), Spelling::Sharps);
    }

    #[test]
    fn input_inverts_display() {
        let song = Song {
            key: Some("C".to_owned()),
            transpose: 2,
            ..Song::new(uuid::Uuid::nil(), "Test", String::new())
        };
        let display = ChordDisplay::for_song(&song);
        assert_eq!(display.name("C"), "D");
        assert_eq!(display.input("D"), "C");
        assert_eq!(display.input("E"), "D");
    }
}
