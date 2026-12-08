//! Pure domain: documents, sections, chords, takes, naming, trim rules, export.
//!
//! No `std::fs`, no clock, no Rune types. See `docs/plan/units/U02-domain.md`; U02 fills this in.
//! Only the identifiers and the section taxonomy exist at scaffold time because `AppState` and the
//! theme need them.

pub type SongId = uuid::Uuid;
pub type SectionId = uuid::Uuid;
pub type TakeId = uuid::Uuid;

/// Section taxonomy. `rawValue` in the Swift model is the display name.
#[derive(
    Clone, Copy, Debug, Default, PartialEq, Eq, Hash, serde::Serialize, serde::Deserialize,
)]
pub enum SectionKind {
    Intro,
    #[default]
    Verse,
    PreChorus,
    Chorus,
    Bridge,
    Outro,
    Custom,
}

impl SectionKind {
    pub const ALL: [SectionKind; 7] = [
        SectionKind::Intro,
        SectionKind::Verse,
        SectionKind::PreChorus,
        SectionKind::Chorus,
        SectionKind::Bridge,
        SectionKind::Outro,
        SectionKind::Custom,
    ];

    /// Display name, matching the Swift raw value.
    pub fn display_name(self) -> &'static str {
        match self {
            SectionKind::Intro => "Intro",
            SectionKind::Verse => "Verse",
            SectionKind::PreChorus => "Pre-Chorus",
            SectionKind::Chorus => "Chorus",
            SectionKind::Bridge => "Bridge",
            SectionKind::Outro => "Outro",
            SectionKind::Custom => "Custom",
        }
    }
}

#[cfg(test)]
mod tests {
    use super::SectionKind;

    #[test]
    fn section_kinds_match_the_swift_raw_values() {
        let names: Vec<&str> = SectionKind::ALL.iter().map(|k| k.display_name()).collect();
        assert_eq!(
            names,
            [
                "Intro",
                "Verse",
                "Pre-Chorus",
                "Chorus",
                "Bridge",
                "Outro",
                "Custom"
            ]
        );
    }

    #[test]
    fn section_kind_defaults_to_verse() {
        assert_eq!(SectionKind::default(), SectionKind::Verse);
    }
}
