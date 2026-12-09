//! Colour schemes.
//!
//! `default` is the app's own neutral kit. The rest are lifted from OpenCode Desktop
//! (`packages/ui/src/theme/themes/*.json`): each theme's `neutral`, `ink` and `primary` seeds for
//! its light and dark variants, which [`crate::theme`] turns into a full [`rune_kit::Kit`] with
//! `Kit::from_palette_focus`. The OpenCode resolver derives more tokens (syntax, diffs, status
//! scales) than this app has surfaces for; the seed triple carries the theme's character, and the
//! app's content palette (sections, chip, record red) stays fixed so a song reads the same in
//! every theme.
//!
//! Adding a theme is data: append a [`Scheme`] and keep [`DEFAULT`] first.

/// The three seeds a theme carries, as hex strings parsed when its kit is built.
pub struct Seed {
    /// The base surface (OpenCode's `neutral`): window, panels, settings cards.
    pub neutral: &'static str,
    /// The text and icon colour (OpenCode's `ink`).
    pub ink: &'static str,
    /// The accent (OpenCode's `primary`): selection, focus, links, the chord rail.
    pub primary: &'static str,
}

/// Where a scheme's colours come from.
pub enum Seeds {
    /// The app's neutral kit, exactly as shipped: no seed derivation.
    Builtin,
    Seeded {
        light: Seed,
        dark: Seed,
    },
}

pub struct Scheme {
    pub id: &'static str,
    pub name: &'static str,
    pub seeds: Seeds,
}

/// Every scheme, in picker order.
pub static SCHEMES: &[Scheme] = &[
    Scheme {
        id: "default",
        name: "Demo Desk",
        seeds: Seeds::Builtin,
    },
    Scheme {
        id: "tokyonight",
        name: "Tokyonight",
        seeds: Seeds::Seeded {
            light: Seed {
                neutral: "#e1e2e7",
                ink: "#273153",
                primary: "#2e7de9",
            },
            dark: Seed {
                neutral: "#1a1b26",
                ink: "#c0caf5",
                primary: "#7aa2f7",
            },
        },
    },
    Scheme {
        id: "catppuccin",
        name: "Catppuccin",
        seeds: Seeds::Seeded {
            light: Seed {
                neutral: "#eff1f5",
                ink: "#4c4f69",
                primary: "#7287fd",
            },
            dark: Seed {
                neutral: "#1e1e2e",
                ink: "#cdd6f4",
                primary: "#b4befe",
            },
        },
    },
    Scheme {
        id: "gruvbox",
        name: "Gruvbox",
        seeds: Seeds::Seeded {
            light: Seed {
                neutral: "#fbf1c7",
                ink: "#3c3836",
                primary: "#076678",
            },
            dark: Seed {
                neutral: "#282828",
                ink: "#ebdbb2",
                primary: "#83a598",
            },
        },
    },
    Scheme {
        id: "nord",
        name: "Nord",
        seeds: Seeds::Seeded {
            light: Seed {
                neutral: "#eceff4",
                ink: "#2e3440",
                primary: "#5e81ac",
            },
            dark: Seed {
                neutral: "#2e3440",
                ink: "#e5e9f0",
                primary: "#88c0d0",
            },
        },
    },
    Scheme {
        id: "dracula",
        name: "Dracula",
        seeds: Seeds::Seeded {
            light: Seed {
                neutral: "#f8f8f2",
                ink: "#1f1f2f",
                primary: "#7c6bf5",
            },
            dark: Seed {
                neutral: "#1d1e28",
                ink: "#f8f8f2",
                primary: "#bd93f9",
            },
        },
    },
    Scheme {
        id: "rosepine",
        name: "Rose Pine",
        seeds: Seeds::Seeded {
            light: Seed {
                neutral: "#faf4ed",
                ink: "#575279",
                primary: "#31748f",
            },
            dark: Seed {
                neutral: "#191724",
                ink: "#e0def4",
                primary: "#9ccfd8",
            },
        },
    },
    Scheme {
        id: "solarized",
        name: "Solarized",
        seeds: Seeds::Seeded {
            light: Seed {
                neutral: "#fdf6e3",
                ink: "#586e75",
                primary: "#268bd2",
            },
            dark: Seed {
                neutral: "#002b36",
                ink: "#93a1a1",
                primary: "#6c71c4",
            },
        },
    },
    Scheme {
        id: "github",
        name: "GitHub",
        seeds: Seeds::Seeded {
            light: Seed {
                neutral: "#ffffff",
                ink: "#24292f",
                primary: "#0969da",
            },
            dark: Seed {
                neutral: "#0d1117",
                ink: "#c9d1d9",
                primary: "#58a6ff",
            },
        },
    },
    Scheme {
        id: "one-dark",
        name: "One Dark",
        seeds: Seeds::Seeded {
            light: Seed {
                neutral: "#fafafa",
                ink: "#383a42",
                primary: "#4078f2",
            },
            dark: Seed {
                neutral: "#282c34",
                ink: "#abb2bf",
                primary: "#61afef",
            },
        },
    },
    Scheme {
        id: "everforest",
        name: "Everforest",
        seeds: Seeds::Seeded {
            light: Seed {
                neutral: "#fdf6e3",
                ink: "#5c6a72",
                primary: "#8da101",
            },
            dark: Seed {
                neutral: "#2d353b",
                ink: "#d3c6aa",
                primary: "#a7c080",
            },
        },
    },
    Scheme {
        id: "kanagawa",
        name: "Kanagawa",
        seeds: Seeds::Seeded {
            light: Seed {
                neutral: "#F2E9DE",
                ink: "#54433A",
                primary: "#2D4F67",
            },
            dark: Seed {
                neutral: "#1F1F28",
                ink: "#DCD7BA",
                primary: "#7E9CD8",
            },
        },
    },
    Scheme {
        id: "ayu",
        name: "Ayu",
        seeds: Seeds::Seeded {
            light: Seed {
                neutral: "#fdfaf4",
                ink: "#4f5964",
                primary: "#4aa8c8",
            },
            dark: Seed {
                neutral: "#0f1419",
                ink: "#d6dae0",
                primary: "#3fb7e3",
            },
        },
    },
    Scheme {
        id: "monokai",
        name: "Monokai",
        seeds: Seeds::Seeded {
            light: Seed {
                neutral: "#fdf8ec",
                ink: "#292318",
                primary: "#bf7bff",
            },
            dark: Seed {
                neutral: "#272822",
                ink: "#f8f8f2",
                primary: "#ae81ff",
            },
        },
    },
    Scheme {
        id: "matrix",
        name: "Matrix",
        seeds: Seeds::Seeded {
            light: Seed {
                neutral: "#eef3ea",
                ink: "#203022",
                primary: "#1cc24b",
            },
            dark: Seed {
                neutral: "#0a0e0a",
                ink: "#62ff94",
                primary: "#2eff6a",
            },
        },
    },
    Scheme {
        id: "eink",
        name: "E-Ink",
        seeds: Seeds::Seeded {
            light: Seed {
                neutral: "#ebe9e2",
                ink: "#141413",
                primary: "#3b3b3e",
            },
            dark: Seed {
                neutral: "#171716",
                ink: "#e6e5e0",
                primary: "#a8a8ad",
            },
        },
    },
    Scheme {
        id: "amoled",
        name: "AMOLED",
        seeds: Seeds::Seeded {
            light: Seed {
                neutral: "#f0f0f0",
                ink: "#0a0a0a",
                primary: "#6200ff",
            },
            dark: Seed {
                neutral: "#000000",
                ink: "#ffffff",
                primary: "#b388ff",
            },
        },
    },
];

/// The index of the built-in scheme, which is always first.
pub const DEFAULT: usize = 0;

/// The scheme with `id`, or [`DEFAULT`] when it is unknown (an older preference).
pub fn index(id: &str) -> usize {
    SCHEMES
        .iter()
        .position(|scheme| scheme.id == id)
        .unwrap_or(DEFAULT)
}

/// The stored id for `index`, clamped to the table.
pub fn id_at(index: usize) -> &'static str {
    SCHEMES.get(index).unwrap_or(&SCHEMES[DEFAULT]).id
}
