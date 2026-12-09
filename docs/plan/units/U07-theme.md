# U07 — Theme & tokens

**Size** S · **Depends** U00 · **Owns** `src/theme.rs`, `assets/fonts/*`

The single source for colour, type, spacing, radii, motion and the app's metric constants. Every other unit reads
these; a raw hex value or a magic number in a view is a review failure.

## Deliverables

1. **`theme::kit(scheme, dark) -> &'static Kit`** cached in `OnceLock` (every scheme's two
   appearances are built on first use). The built-in scheme (`schemes::DEFAULT`) is
   `Kit::neutral(dark)` with the runtime accent patched into `c.bg_accent` / `c.border_active` and
   `c.border_focus` — **not** `from_palette`, which collapses the pane ramp. A seeded scheme
   (OpenCode's `neutral`/`ink`/`primary`) uses `Kit::from_palette_focus`, then restores
   `bg_deep`/`bg_base` as an OKLab ramp: the workspace stays the seed, the sheet and cards lift
   towards white (with an absolute floor so a pure-black theme still has a card tone).
   `theme::accent(scheme, dark)` is the theme's primary (or the system accent for Default) and
   colours the chord rail, selection rings and review playhead; `focus_ring` follows it.
2. **`theme::section_color(kind, dark) -> Color`** — the shipped palette, single source:
   Intro/Outro grey `(0.56,0.56,0.58)`, Verse `(0.30,0.49,1.00)`, Pre-Chorus `(0.91,0.60,0.17)`,
   Chorus `(0.94,0.31,0.43)`, Bridge `(0.60,0.39,0.91)`, Custom `(0.20,0.78,0.35)`.
3. **`theme::metrics`** — the Swift constants, named:
   `SIDEBAR_W=232`, `CONSOLE_W=440`, `WINDOW_MIN=(1140,640)`, `WINDOW_MIN_FOCUS=(760,640)`,
   `CONSOLE_PAD=20`, `CARD_RADIUS=10`, `RECORD_KEY=92`, `WAVE_CARD_H=132`, `STRIP_H=52`,
   `SHEET_PAD=(24,20,18)`, `ROW_H_SONG=44`, `ROW_H_SECTION=40`, `SEARCH_H=26`,
   `LINE_H=22`, `PARA_GAP=16`, `PARA_GAP_SECTION=28`, `TEXT_INSET=(36,44)`,
   `CHIP_H=16`, `CHIP_RADIUS=3`, `CHIP_INSET=4`, `LANE_OFFSET=17`, `RULE_OFFSET=30`,
   `TAKE_FLAG=(164,38)`, `TAKE_FLAG_TRAILING=174`, `TAKE_FLAG_MIN_W=600`.
4. **Type scale**: body 15, title 13 semibold, label 12, meta 9.5, mono caption 10, take name 12 medium.
   Map to `type_::{BODY,TITLE,LABEL,SECTION,MONO_CAPTION}` where possible.
5. **Mono font**: bundle one (e.g. JetBrains Mono or SF Mono if licensable) for chord chips and timecodes so screen
   baselines don't drift with the OS.
6. **Text scale**: `theme::with_text_scale(kit, scale)`; a preference in `Prefs` and `RUNE_TEXT_SCALE` for captures.
   Document that macOS reports `system_text_scale() == 1.0`.
7. **Motion**: expose `theme::motion` aliases (`SNAPPY` for popovers/rails, `DEFAULT` for row selection,
   `REDUCED_FADE`), and honour reduced motion.
8. **Swatch scene** `theme-swatches`: section colours, surfaces, chip, record red, focus ring, hairline — the visual
   contract for later screens.

## Acceptance

- `section_colors_match_the_shipped_palette` (exact channel values).
- `the_registry_resolves_ids_and_keeps_the_default_first`; `every_scheme_builds_a_kit_with_a_pane_ramp_and_readable_text`;
  `a_theme_carries_its_accent_into_the_content`.
- `kit_is_cached_per_environment` (same pointer for equal inputs; different for dark/light).
- Swatch scene renders in light and dark, 1× and 2×.
- No file outside `theme.rs` contains a colour literal (grep gate).

## Notes

- `Kit` alphas are authored for sRGB and re-solved; `tok::Theme` alphas are for linear blending. Never mix `tok`
  colours into `Kit` components — pick `Kit` and stay there.
- Reference: findings `04-ui-kit-interaction.md` (token sheet) and `07-swift-app-inventory.md` §5 (metrics).
