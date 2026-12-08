# U04 — Audio capture

**Size** L · **Depends** U00, U02, U03 · **Owns** `src/audio/mod.rs`, `capture.rs`, `meter.rs`, `waveform.rs`

Capture, metering and peak data. Playback is U06; the alternate native backend is U05. The console (U12) must be
able to drive this through one trait without knowing the backend.

## Contract

```rust
pub trait Backend: Send {
    fn devices(&self) -> Vec<InputDevice>;          // id, name, is_default, channels, rate
    fn permission(&self) -> MicPermission;
    fn request_permission(&self, cb: impl FnOnce(MicPermission) + Send + 'static);
    fn start(&mut self, cfg: &CaptureConfig) -> Result<(), CaptureError>;   // writes .part
    fn stop(&mut self) -> Result<CapturedFile, CaptureError>;
    fn cancel(&mut self);
    fn state(&self) -> CaptureState;                // Idle|Recording|Finishing|Failed(msg)|Interrupted(msg)
    fn elapsed(&self) -> f64;
    fn level(&self) -> Live<f32>;                   // pre-mix, for the UI meter
    fn peaks(&self) -> &Peaks;                      // live waveform
}

pub struct CaptureConfig { pub device: Option<String>, pub channels: ChannelMode, pub bpm_hint: Option<u16> }
pub struct CapturedFile { pub part: PathBuf, pub duration: f64, pub peaks: Vec<f32> }
```

`RecorderBackend` implements this with `rune_media::Recorder` (`to_file`, `format(Aac)`, `sample_rate`, `channels`,
`device_id`, `start/pause/resume/stop/cancel`, `state`, `elapsed`, `level`, `live_level`).

## Behaviours

1. **Permission first.** `AudioInputStream` performs no TCC check on macOS; `Recorder::permission/request_permission`
   must gate capture or it fails silently. Map `Denied`/`Restricted` to the exact product copy and an "Open
   Settings" action.
2. **`recording.part`** in the song's `.part/` dir; delete a stale part before starting. Sweeping at launch is U03.
3. **Finalise**: stop → rename `.part` to the store-provided final name → channel step → **measure duration from the
   file** → write `Takes/<name>.peaks.json` → return. Wall-clock duration is forbidden (it includes encode time).
4. **Channel modes**:
   - `Stereo` — byte-identical passthrough.
   - `Mix` — request mono capture (`Recorder::channels(1)`) and document that the meter becomes post-mix (deviation
     from "meter is pre-mix"), *or* implement offline downmix if U05 exists.
   - `Left` / `Right` — unsupported on this backend; return `CaptureError::Unsupported` so the UI can hide them.
     U05 makes them real.
5. **Meter**: bind `live_level()`; do not compute your own ballistics. If a fallback is needed, use the shipped
   numbers: RMS → dB, −60…0 → 0…1, attack 0.3/0.7, release 0.9/0.1, publish ≤ 20 Hz.
6. **Live peaks**: append per callback into 2 048-frame buckets; cap 12 000; scale floor 0.08, only ever rising;
   publish at most every 50 ms via a `LiveShape`/revision counter so the view does not commit per audio frame.
7. **Peaks from a finished file** (needed for imported takes and after relaunch): decode in 8 192-frame chunks,
   cap at the file length, max-per-bucket, down to `bar_count` (28 for rows, 160 for review), floor 0.08, silence →
   uniform 0.08. Cache in `<take>.peaks.json` keyed by path+size+mtime.
8. **Interruption**: device unplug / in-use / disk full → `Interrupted`/`Failed`, discard the partial, keep prior
   takes intact. Rune does not detect macOS input hotplug; add a small CoreAudio listener here, not in the UI.
9. **`FakeMicrophone`** in tests and scenes only; never in release paths.

## Acceptance

- `fake_mic_produces_a_file_and_peaks` — `FakeMicrophone::sine(440.0,0.5)`, drive frames, stop, assert a file, a
  duration ≈ the virtual time, and a non-empty monotone peak vector.
- `denied_permission_never_starts` — `FakeMicrophone::silence().permission(Denied)`.
- `unplug_mid_take_interrupts_and_discards` — `unplug_after(0.2)`; prior takes untouched.
- `peaks_are_capped_and_never_shrink` — synthetic samples.
- `downsample_matches_golden_bars` — fixture samples → 28 and 160 bars.
- `duration_comes_from_the_file_not_the_clock` — delay the fake encode and assert the duration is unchanged.
- Scenes: `console-recording` uses this backend + fake mic.

## Notes

- Headless recorders write WAV, so the AAC branch needs one manual Mac check per release; keep the encode path thin.
- Do not put playback here (U06), and do not touch document files (U03).
- Reference: finding `03-audio.md` (API inventory, permission trap, meter, `LiveShape`, headless audio).
