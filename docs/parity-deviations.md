# Parity deviations

Visible differences from the shipped SwiftUI app (M9 + M10), and why. Every entry names the unit.

## Deliberate fixes

1. **Take duration is measured from the finished file.** The Swift app used wall clock after
   finalisation, which includes AAC encode time and inflated mono takes. (U04)
2. **Take paths persist the uniquified filename.** The Swift app stored the pre-collision name, so a
   filename clash could point a row at another take's audio. (U04)
3. **The metronome honours `timeSignature`.** The Swift click was hard-coded to four beats per bar. (U12)
4. **Space works in Focus Mode.** The Swift app disabled it there although the console holds the only
   player. (U14)
5. **Missing audio files are surfaced.** The Swift M9 build had no badge and no pre-play check. (U06)
6. **Paste is plain text only.** Rich paste could inject fonts and colours into the sheet. (U10)

## Platform deviations

- **Text size is an app preference.** Rune reports `system_text_scale() == 1.0` on macOS, so the
  system text-size setting is not wired through; an in-app scale replaces it. (U07)
- **Controls are drawn, not AppKit.** No `NSSwitch`/`NSButton`/`NSTextView`; widgets are measured to
  AppKit metrics, but native accessibility and materials are provided by AccessKit and system
  surfaces. (U08)
- **Blank lyric lines are preserved.** The Swift codec dropped them on save; WYSIWYG wins. Decision D2. (U10)

## Pending

- Device picker / channel modes: shipping via the native bridge (U05); no deviation planned.
