# U05 — Native capture bridge (mandatory)

**Size** L · **Depends** U04 · **Owns** `src/audio/native/**`

Required for parity with the locked product decision (full input picker, four channel modes; decision D1). Rune's
`Recorder` rejects non-default devices on macOS, but `AudioInputStream` — one layer below — already supports them.
So this unit is **channel extraction + AAC writing + hotplug**, not a capture rewrite.

**Read `research/08-native-capture-bridge.md` first.** It has the measured behaviour, the copyable code, and the
licences.

## Do not

- Do not add `cpal` or a second capture stack. AudioQueue via `AudioInputStream` is already correct.
- Do not request `channels: 1` from the device. That triggers an opaque downmix and makes Left/Right impossible.
- Do not use `fdk-aac` (no patent grant, vendored C++), or copy text from GPL references (`Unsub`, `hasclip`).
- Do not write from the real-time callback unless you also prime with `ExtAudioFileWriteAsync(f, 0, null)` and gate
  before dispose. Prefer a ring + worker thread.

## 1. Capture

1. Open `AudioInputStream` at the device's **native** channel count and nominal rate, with the chosen `device_id`.
2. Validate `requested_channels <= device.channels`; on failure surface "device has N channels" instead of
   recording silence.
3. Keep Rune's UID→`AudioDeviceID` resolution and `kAudioQueueProperty_CurrentDevice` binding untouched.
4. Copy FlyOnTheWall's layout guard (Apache-2.0, `mic.rs:278-296`): one buffer, matching channel count,
   `data_bytes_size % (channels*4) == 0`.

## 2. Channel modes

```
Stereo -> out_ch = 2, passthrough pairs
Left   -> out_ch = 1, pcm[i*n]
Right  -> out_ch = 1, pcm[i*n + 1]
Mix    -> out_ch = 1, average of n channels (never clips)
```

Pure functions over `&[f32]` + channel count, unit-tested with 1/2/6-channel fixtures.

## 3. `M4aWriter` (ExtAudioFile)

```rust
pub struct M4aWriter { /* raw ExtAudioFile, channels */ }
impl M4aWriter {
    pub fn new(path: &Path, rate: f64, channels: u16, kbps: u32) -> Result<Self, AudioError>;
    pub fn write(&mut self, pcm: &[f32]) -> Result<(), AudioError>;   // frames = len / channels, never 0
    pub fn finish(self) -> Result<(), AudioError>;                    // dispose once; consumes self
}
```

Requirements:

- `ExtAudioFile::create_with_url(path, kAudioFileM4AType, file_asbd(kAudioFormatMPEG4AAC, ch, rate), null,
  EraseFile)`.
- Set `kExtAudioFileProperty_ClientDataFormat` to **packed f32 interleaved at the same rate** immediately after
  create (writing first fails with `-66565`).
- Best-effort bitrate: get `kExtAudioFileProperty_AudioConverter` →
  `AudioConverterSetProperty(kAudioConverterEncodeBitRate)` → set `kExtAudioFileProperty_ConverterConfig` to null
  (the measured nudge, without which the bitrate is ignored).
- Optional `kAudioFilePropertyReserveDuration` to avoid a ~60 KB `free` box.
- `finish()` **before** renaming `.part` → `.m4a`; without dispose the file has no `moov` and is unplayable.
- `unsafe impl Send`, not `Sync`; serialize writes with a `Mutex`. ~15 `unsafe` lines, 5 calls.
- Probe expectations for tests: 3.000 s → 143×1024 samples, `mdhd` 3.050667 s, `iTunSMPB` 2112 priming / 320 padding.

Permissive references to read: `cidre` `at/extended_audio_file.rs:128-190` (MIT, closest), `mac-meeting-notes`
`recorder.rs:673-704` (MIT, prime/gate/flush), `hex` `av_writer.rs` (MIT, AVAssetWriter finish discipline if needed).

## 4. Hotplug

Block listener on the system object, serial dispatch queue (never `None`), removed in `Drop`; watch
`kAudioHardwarePropertyDevices`, `kAudioHardwarePropertyDefaultInputDevice`, and `kAudioDevicePropertyDeviceIsAlive`.
On change: stop the queue, drop it, rebuild from the **persisted UID**; if it is gone, fall back to default and mark
the take "device changed". Copy from `cpal` `property_listener.rs` (Apache-2.0) or FlyOnTheWall `listeners.rs`
(Apache-2.0); `cidre` is acceptable but pin exactly (0.16→0.20 in five weeks).

## 5. Wiring

Implement `U04::Backend` and select it by feature `native-capture`. The console must not change. Finalise path stays:
`stream.stop` → drain ring → `writer.finish` → rename → duration from the file → peaks sidecar → persist.

## Acceptance

- Unit: channel extraction for 1/2/6 channels, all four modes; writer rejects a 0-frame write; bitrate honoured.
- CI (macOS runner, no hardware): 3 s of 440 Hz through `M4aWriter` → `mp4parse` structural checks, duration in
  `[3.000, 3.000 + 2432/rate]`, `iTunSMPB` present, `symphonia` decode RMS ±10 %, leading 2112 samples ≈ silent;
  abort path leaves an invalid `.part` that cleanup deletes.
- Manual, per release: non-default device records; Left/Right audibly single-channel; unplug mid-take discards;
  44.1 kHz device produces a playable file; sandboxed signed build prompts for mic once.

## Escalation

If it exceeds ~L, report before dropping any channel mode. Device selection is a locked product decision; a
default-device-only build is not an acceptable substitute.
