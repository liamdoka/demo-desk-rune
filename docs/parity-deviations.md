# Parity deviations

Visible differences from the shipped SwiftUI app (M9 + M10), and why. Every entry names the unit.

## Deliberate fixes

1. **Take duration is measured from the finished file.** The Swift app used wall clock after
   finalisation, which includes AAC encode time and inflated mono takes. (U04)
2. **The metronome honours `timeSignature`.** The Swift click was hard-coded to four beats per bar. (U12)
3. **Space works in Focus Mode.** The Swift app disabled it there although the console holds the only
   player. (U14)
4. **Missing audio files are surfaced.** The Swift M9 build had no badge and no pre-play check. (U06)
5. **Paste is plain text only.** Rich paste could inject fonts and colours into the sheet. (U10)
6. **Settings is a screen, not a modal.** The shipped app had no app-wide settings surface; ⌘, now
   opens a full screen laid out like OpenCode Desktop's settings (grouped, iconed rail; sticky page
   header; hairline rows with the control on the right; a centred About), so the sheet and console
   keep their state behind it. (U08)
7. **The toolbar is grouped by function.** The song title opens Song Details (title + chevron);
   Export moved from beside Add Chord into the More overflow, because one is a File command and the
   other is the sheet's primary editing verb. (U08/U14)
8. **A take keeps its song open until capture finishes.** Song selection and creation wait until
   the take is stopped or cancelled, keeping the recording and take row together. (U09/U12, #31)
9. **Lyrics export reports its result at the window level.** A successful export shows a toast;
   a failure shows a dismissible callout even when Song Details is closed. (U08/U13, #37)
10. **One process owns the songs directory.** A forced second launch brings the first forward,
   protecting in-flight takes and song edits from a second writer. (U03, #57)
11. **Native capture reports writer failures immediately.** Encoder failures and a full audio
   buffer end the take with a specific callout. Any retained recording data is moved to
   `Songs/_recovery/`, outside the launch sweep; it is not inserted as a take. (U05/U12, #45)
12. **Sections are marks on flat lines, not containers.** The sheet is one ordered line list and a
   line carries its section start (schema v2; v1 documents convert on read). A Backspace/Delete
   that would join two lines across a section boundary is refused with a hint instead of silently
   shifting every later section; an empty section is one marked empty line, so export includes its
   blank lyric line. A paragraph inserted at the boundary belongs to the section above because the
   mark stays on its line — the text alone cannot distinguish Return at the end of the previous
   line from Return at the start of the marked line. This is the permanent B+C model chosen for
   #75, not a staging patch; dropping take attribution later is still possible without changing
   the line model. (U10/U11)
13. **Chords survive whole-line lyric replacement and deliberate joins.** Replacing a line's
   entire lyric text keeps its chord names, clamped to the new length, and a Backspace/Delete
   join carries both lines' chords onto the merged line; the Swift text attributes dropped a
   chord when its character did. A full-line selection no longer swallows the trailing newline,
   so typing over a line replaces it in place instead of merging the line below. Emptying a
   line's lyrics still normalizes its chords to one at column 0 until an explicit chord-only row
   exists. (U10/U11, #80)

## Pending deliberate fixes

- **Take paths do not yet persist a uniquified filename.** The store derives
  `Takes/Take_<number>_<timestamp>.m4a`; a same-number, same-second write can replace an earlier
  file. Making the stored path the name actually written is deliberate fix 2 in
  `docs/plan/00-charter.md` and is not shipped yet. (U04)

## Platform deviations

- **Text size is an app preference.** Rune reports `system_text_scale() == 1.0` on macOS, so the
  system text-size setting is not wired through; Settings offers independent Lyrics and Chord
  size sliders (80–130% in 5% stops, #84; `Prefs::lyrics_text_size` seeded by the legacy
  `text_size`, `Prefs::chord_text_size`, and Rune's `RUNE_TEXT_SCALE` for captures) instead.
  The lyrics size also scales the window chrome; `shell::kit_scaled` caches one kit per
  appearance × step, so the change is live without allocating per frame. (U07/U15, #84)
- **Appearance is an app preference too.** System / Light / Dark overrides `ui::dark` for every
  surface and is pushed to `AppHandle::set_color_scheme` for the native chrome. (U08)
- **Colour schemes are lifted from OpenCode Desktop.** The Appearance page's theme grid carries
  16 of OpenCode's themes (`packages/ui/src/theme/themes/*.json`) as their light/dark
  `neutral`/`ink`/`primary` seeds, and `theme::kit` derives the rest. The app's content palette
  (section colours, chord chip, record red) stays fixed so a song looks the same in every theme;
  the native title bar and menus still follow light/dark only, so a theme declares a base
  appearance rather than tinting AppKit. (U07/U08)
- **Controls are drawn, not AppKit.** No `NSSwitch`/`NSButton`/`NSTextView`; widgets are measured to
  AppKit metrics, and native accessibility is provided through AccessKit. Roles, labels, values and
  live regions are asserted in `src/ui/a11y_tests.rs`. (U08/U15)
- **Blank lyric lines are preserved.** The Swift codec dropped them on save; WYSIWYG wins, and two
  Returns survive save → reload → export. Decision D2. (U10)
- **The chord highlight is geometry only.** The chip is the lane pill; the text highlight behind the
  anchored character paints no fill and no ring. This matches the shipped text view, which drew the
  chip and its outside focus ring in the lane, not over the glyph. (U11/U15)
- **Very long sheets are not virtualized.** Normal songs type at ~0.4 ms per keystroke; the
  2 000-line stress fixture (`sheet-long`) takes ~104 ms per keystroke and ~7 s for its first view
  build because every paragraph and chord is built each frame. Real M9 songs stay well under a frame,
  so this is recorded as a benchmark limit rather than a redesign; the fix is `virtual_rows` over the
  sheet. See `docs/perf.md`. (U15)

## Device picker

Shipped as locked by decision D1: U05's native AudioToolbox bridge enumerates inputs by UID, records
from a non-default device, and offers Stereo / Left / Right / Mix-to-mono exactly as the Swift app
did. No deviation. With `--no-default-features` (headless journeys, CI) the picker falls back to
U04's recorder: Stereo and Mix work, Left/Right are shown disabled on both Settings and Input &
Mix with the same inline note, and a stored Left/Right choice is kept and explained rather than
silently rewritten to Stereo; tests use the fake microphone. Both surfaces ask the installed
backend which modes it supports, so they cannot disagree. (U05/U12, #50)

## Retired (unchanged from the charter)

No block reorder, no play-through queue, no active-take radio. The details popover, section editor
and take flags behave as the shipped M10 app; "Save as Take" versions still share one audio file.
