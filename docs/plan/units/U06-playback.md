# U06 — Playback & take files

**Size** M · **Depends** U00, U02, U03 · **Owns** `src/audio/playback.rs`

Trim-aware audition of one take at a time, progress without view churn, interruption handling, and missing-file
detection. No queue (play-through is retired).

## Contract

```rust
pub struct Playback { /* AudioClip/AudioClipPlayer + generation */ }
impl Playback {
    pub fn audition(&mut self, path: &Path, trim: (f64, f64)) -> Result<(), PlaybackError>;
    pub fn toggle(&mut self);
    pub fn pause(&mut self);
    pub fn stop(&mut self);
    pub fn is_active(&self) -> bool;
    pub fn progress(&self) -> Live<f32>;      // 0..1, updated on a 250 ms wake while playing
    pub fn elapsed(&self) -> f64;
    pub fn state(&self) -> PlaybackState;     // Idle|Playing|Paused|Failed(String)
}
```

## Behaviours

1. **Trim is metadata.** Use `AudioClip`/`AudioLoopBounds::with_playable_range(..)`; never copy or re-encode the
   file. `trim_end == 0` means "to EOF".
2. **Progress** is published to `Live<f32>` from `poll` on a 250 ms `wake_at` while playing; the view must not
   commit per tick. Stop the wake loop when idle.
3. **Pause on**: recording start, system sleep (`App::on_power`), output route change if observable. Esc stops
   (wired in U14).
4. **Stale callbacks**: every play gets a generation; a late `Ended`/`Failed` for an older generation is ignored.
5. **Missing file**: check existence during load, not at play time; expose `Take.missing` so the row badges it and
   playback is skipped instead of failing silently (deliberate fix #5).
6. **Reveal in Finder**: `Tx::reveal_path(song_dir.join(&take.file))`.
7. **Do not delete files here** — refcount delete belongs to U03.

## Acceptance

- `trim_bounds_play_only_the_trimmed_range` (short fixture; assert start/end frames).
- `trim_end_zero_means_eof`.
- `progress_is_live_only` — `poll` returns `false` while playing and the `Live` value advances.
- `late_ended_callback_is_ignored` (generation test).
- `missing_file_sets_missing_and_never_calls_the_player`.
- Scene: `console-review` with a take loaded; `error-missing-file`.

## Notes

- `rune_media::Player::audio` is the alternative (streams from disk, has `set_output_device`) but has **no trim
  window**. Prefer `AudioClip`; use `Player` only if trimming via polling proves unreliable.
- Reference: finding `03-audio.md` §playback.
