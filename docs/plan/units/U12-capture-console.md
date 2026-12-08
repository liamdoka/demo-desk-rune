# U12 — Capture console

**Size** XL · **Depends** U04, U06, U07, U08 · **Owns** `src/ui/console/**`

The 440 pt right rail: armed / recording / review, the recorder key, tempo and click, the input popover, the live
waveform, trim review, and the take list. The only player lives here.

## State machine

```rust
pub enum Capture {
    Armed,
    Starting { attempt: u64 },
    Recording { started: f64, take_number: u16, target: SectionId },
    Finishing { attempt: u64 },
    Review(Review),
    Failed(AppError),
}
pub struct Review { take_id: TakeId, draft_start: f64, draft_end: f64, saved_version: bool }
```

`fn step(&mut Capture, Event) -> Vec<Effect>` is pure; the caller turns effects into backend calls and `poll`
feedback. Events: `RecordPressed`, `Permission(MicPermission)`, `Started`, `Stopped(CapturedFile)`,
`Failed(msg)`, `Interrupted(msg)`, `TrimChanged(f64,f64)`, `SaveVersion`, `Revert`, `TrashRetry`.

## Armed

- Record key 92 pt circle, prominent red, 32 pt icon; label "Record take".
- Spacer, then the metronome row: icon, BPM field 46 wide centered, "BPM" 10, stepper, Click switch (small).
- BPM commits on Return and blur, clamps 40–240, restarts the click if running.

## Recording

- Record key becomes stop (28 pt square); elapsed `mm:ss` at 34 pt light monospaced.
- Spinner while finishing, or a small Cancel "x".
- Metronome row remains.
- Live waveform card: section tag, `0:00 – m:ss` 9 pt mono, 32 pt header, divider, canvas 132 pt.
- Level meter: 64 pt bar in the top row, green, red above 0.85, bound to `Recorder::live_level()`.
- Live bars 2 pt with 1.5 gap, min height 2, span `h−10`, last 8 bars red.
- Pause playback when recording starts.

## Review

- 16 pt semibold take name + 11 pt duration.
- Trim card: waveform 160 bars, accent 1.5 px line, 7×30 capsule handles with grip dots, drag snaps 0.05 s,
  start ≤ end − 0.1, outside 0.18 opacity / inside 0.7, readout 9 pt mono.
- "Save as Take N" prominent + "Revert", both disabled unless changed (tolerance 0.01 s); trash icon.
- **Record key stays present** so another take is one press (M10 decision).
- Save version: duplicate the take row, same `file`, new trim, new number = `max+1`, select the copy, keep main.
- Trash & retry: delete the row; trash the file only if it is the last reference; arm the recorder.

## Take list

Rows: name 12 medium, `MAIN` 6.5 tracked red, `EDIT` 6.5 when another row shares the file, duration 10 mono,
ellipsis menu (Play, Set as Main, Reveal in Finder, Delete Take). Missing file → badge. Row click enters review.

## Input & mix popover

Mic icon + device name + chevron. Two pickers: Input (System Default + devices) and Channels
(Stereo / Left / Right / Mix-to-mono). If U05 is absent, Left/Right are absent with an honest note. Channel mode is
global, persisted in `Prefs`, and affects the **next** take only.

## Errors

`Callout` `Danger` for mic denied (with "Open Settings" calling `Tx::open_url` on the privacy pane), device in use and
disk full; `Warning` for interrupted. Discard the partial, keep prior takes. Never a blocking alert.

## Metronome

Generate one bar of clicks: 35 ms, `exp(-9x)` envelope, accent 1760 Hz @ 0.85 on beat 1, others 1180 Hz @ 0.55;
`beat = 60/bpm`; **beats per bar from `time_signature`** (deliberate fix #3, today hard-coded 4). Play through
`AudioOutput`; stop on state change and on review.

## Acceptance

- Scenes `console-armed`, `console-recording`, `console-review`, `error-mic-denied`, `error-missing-file`.
- `machine_never_skips_from_armed_to_review` (pure step tests for every event, including late results).
- `cancel_discards_the_partial_and_keeps_prior_takes`.
- `save_version_shares_one_file` and `trash_retry_only_deletes_the_last_reference`.
- `trim_drag_snaps_and_enforces_the_minimum`.
- `metronome_uses_time_signature` (3/4 produces 3 accents per bar).
- `recording_pauses_playback`.
- Scripted: record 2 s with the fake mic → review → save version → two rows share one `EDIT` badge.

## Notes

- Never let the console bump the sheet's `revision`; it must not rebuild the editor (M10 hard-won rule).
- Reference: `03-audio.md`, `07-swift-app-inventory.md` §4–5.
