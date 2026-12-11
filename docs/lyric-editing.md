# Lyric editing refactor

The sheet should treat a lyric change and its chord changes as one document edit. A
chord occurrence is independent of the lyric byte it currently decorates: three
G chords that move onto one character are still three occurrences.

## Boundaries

- **Input adapter:** Keep Rune's native selection, IME, clipboard and text undo.
  Use a known selection when it explains the committed text change. Isolate the
  caret-guided text diff as a fallback for input without a reported edit range.
- **Edit rules:** Resolve each line's text change to a byte span, then apply the
  chosen chord policy. Keep section ownership, splits and joins in paragraph
  reconciliation. Keep pixel measurements in the chord lane.
- **Persistence:** Keep schema 2 and UTF-8 offsets. Mark coincident repeated
  occurrences explicitly so validation can still repair legacy duplicates without
  destroying repeats created by editing. Old files need no migration.
- **History:** Capture the document both before and after the complete lyric edit,
  including clipboard chords. Undo and redo restore recorded placements instead
  of running today's edit policy again.
- **Preferences:** Expose independent choices in Settings → Lyrics. Changing a
  setting affects subsequent edits; it does not rewrite the open song or undo
  history.

## Preferences

Settings → Lyrics → Chord Editing controls replacement survival, whole-line
position retention, deletion survival, insertion anchoring, joining lines, chord
paste, and automatic spacing. These options default to keeping chords. When no
separate glyph can fit the next chip, automatic spacing fans it with the previous
anchor rather than allowing overlap.

The schema-2 `repeated` field is only written for extra occurrences at a shared
anchor. Older builds can read the file, but their legacy duplicate handling may
collapse the repeats if they edit or normalize the row.

## Verification

Exercise the selection → first character → continued typing sequence with repeated
symbols, then undo, redo, paste and reopen it. Test the policy alternatives separately
from layout. Keep the existing section, clipboard, Unicode and save tests running
through the real editor. A future Rune API that reports committed edit ranges and
history entries directly could replace the fallback adapter without changing
the document rules.
