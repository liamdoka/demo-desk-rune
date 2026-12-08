//! Deterministic 200-line lyric fixture with chord marks.
//!
//! One paragraph per line, ASCII so byte offsets are readable in the captures. A header line
//! every 8 lines carries a section rule; lyric lines carry a chord on a word start roughly every
//! 12 bytes; two lyric lines are long enough to soft-wrap at the spike's field width.

pub struct Rng(u64);

impl Rng {
    fn next(&mut self) -> u64 {
        // xorshift64 with a fixed seed: one fixture for every scene and every run.
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        self.0
    }

    fn below(&mut self, n: usize) -> usize {
        (self.next() % n as u64) as usize
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LineKind {
    Header(&'static str),
    Lyric,
}

pub struct LineInfo {
    pub start: usize,
    pub end: usize,
    pub kind: LineKind,
    /// Indices into [`Fixture::chords`].
    pub chords: Vec<usize>,
}

pub struct Chord {
    pub byte: usize,
    pub end: usize,
    pub name: &'static str,
    #[allow(dead_code)]
    pub line: usize,
}

pub struct Fixture {
    pub text: String,
    pub lines: Vec<LineInfo>,
    pub chords: Vec<Chord>,
    /// A chord on the wrapped continuation row of the long line.
    pub wrap_chord: usize,
    /// A chord on the first row of a line with a section header above it (lane scene).
    #[allow(dead_code)]
    pub lane_line: usize,
    pub ime_chord: usize,
    pub sel_start: usize,
    pub sel_end: usize,
}

const WORDS: &[&str] = &[
    "the",
    "morning",
    "light",
    "on",
    "your",
    "shoulder",
    "a",
    "small",
    "and",
    "quiet",
    "room",
    "wires",
    "humming",
    "somewhere",
    "downstairs",
    "coffee",
    "going",
    "cold",
    "again",
    "i",
    "keep",
    "the",
    "letter",
    "folded",
    "in",
    "my",
    "coat",
    "never",
    "read",
    "it",
    "out",
    "loud",
    "window",
    "rattles",
    "when",
    "the",
    "train",
    "goes",
    "by",
    "every",
    "hour",
    "or",
    "so",
    "nothing",
    "here",
    "is",
    "broken",
    "just",
    "unfinished",
    "and",
    "waiting",
    "for",
    "a",
    "second",
    "chance",
    "to",
    "begin",
    "tell",
    "me",
    "what",
    "you",
    "wanted",
    "say",
    "before",
    "the",
    "year",
    "turned",
    "over",
    "we",
    "were",
    "younger",
    "then",
    "or",
    "maybe",
    "only",
    "less",
    "afraid",
    "of",
    "the",
    "door",
    "closing",
    "behind",
    "us",
    "hold",
    "on",
    "to",
    "the",
    "small",
    "things",
    "a",
    "matchbook",
    "a",
    "song",
    "a",
    "name",
    "written",
    "softly",
    "in",
    "pencil",
    "on",
    "the",
    "wall",
    "of",
    "the",
    "hallway",
    "that",
    "we",
    "painted",
    "blue",
    "one",
    "summer",
    "and",
    "never",
    "finished",
];

const CHORDS: &[&str] = &[
    "Amaj7", "E/B", "Dm7", "G", "C#m7", "F", "Bm", "A/C#", "Em", "G/B", "Fmaj7", "C", "E7",
    "Bbmaj7", "Dsus4", "A", "E", "D/F#", "Bm7", "Gmaj7",
];

const HEADERS: &[&str] = &[
    "Intro",
    "Verse 1",
    "Verse 2",
    "Pre-Chorus",
    "Chorus 1",
    "Chorus 2",
    "Bridge",
    "Verse 3",
    "Outro",
];

impl Fixture {
    pub fn build() -> Fixture {
        let mut rng = Rng(0x5eed_0c0f_fee1_d00d);
        let mut text = String::new();
        let mut lines: Vec<LineInfo> = Vec::new();
        let mut chords: Vec<Chord> = Vec::new();
        let mut header_no = 0usize;

        for i in 0..200 {
            let is_header = i % 8 == 0;
            if !text.is_empty() {
                text.push('\n');
            }
            let line_start = text.len();

            let mut line_chords: Vec<usize> = Vec::new();
            let kind = if is_header {
                let name = HEADERS[header_no % HEADERS.len()];
                header_no += 1;
                text.push_str(name);
                LineKind::Header(name)
            } else {
                // Two long lyric lines wrap at the 680 pt field; everything else is one visual row.
                let target = if i == 37 || i == 121 {
                    168
                } else {
                    24 + rng.below(22)
                };
                let mut len = 0usize;
                let mut word_starts: Vec<usize> = Vec::new();
                let mut first = true;
                while len < target {
                    let w = WORDS[rng.below(WORDS.len())];
                    if !first {
                        text.push(' ');
                        len += 1;
                    }
                    word_starts.push(len);
                    text.push_str(w);
                    len += w.len();
                    first = false;
                }
                // A chord on a word start at least every dozen bytes, never the final word.
                let mut at = 12usize;
                while at + 1 < len {
                    let Some(&byte) = word_starts.iter().find(|&&w| w >= at) else {
                        break;
                    };
                    if byte + 1 >= len {
                        break;
                    }
                    let idx = chords.len();
                    chords.push(Chord {
                        byte: line_start + byte,
                        end: line_start + byte + 1,
                        name: CHORDS[chords.len() % CHORDS.len()],
                        line: i,
                    });
                    line_chords.push(idx);
                    at = byte + 12;
                }
                LineKind::Lyric
            };
            let end = text.len();
            lines.push(LineInfo {
                start: line_start,
                end,
                kind,
                chords: line_chords,
            });
        }

        // Pick special anchors for the scenes.
        let wrap_line = 37usize;
        let wrap_from = lines[wrap_line].start + 96;
        let wrap_chord = lines[wrap_line]
            .chords
            .iter()
            .copied()
            .find(|&c| chords[c].byte >= wrap_from)
            .or_else(|| lines[wrap_line].chords.last().copied())
            .expect("the long line has chords");

        // A line with a header just above it and a chord on its first row.
        let lane_line = (1..lines.len())
            .find(|&i| {
                matches!(lines[i - 1].kind, LineKind::Header(_)) && !lines[i].chords.is_empty()
            })
            .expect("a lyric line after a header");

        let ime_line = (1..lines.len())
            .find(|&i| matches!(lines[i].kind, LineKind::Lyric) && lines[i].chords.len() >= 2)
            .expect("a lyric line with two chords");
        let ime_chord = lines[ime_line].chords[1];

        let sel_line = 5usize;
        let sel_start = lines[sel_line].start + 3;
        let sel_end = lines[sel_line + 3].start + 11;

        Fixture {
            text,
            lines,
            chords,
            wrap_chord,
            lane_line,
            ime_chord,
            sel_start,
            sel_end,
        }
    }
}
