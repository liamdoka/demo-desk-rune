# Audio — capture, playback, encoding, devices, metering, waveforms

Source: unit U3, read-only against the pinned Rune clone at
`/private/var/folders/m1/vtmlmm6d4nnfg207mp1z0dr00000gn/T/opencode/rune-research/rune`
(paths below are relative to that clone). Product baseline: the app on disk is **M9+M10**, i.e.
single-take audition with trim ranges, not the retired M5 play-through queue (see U7). Where the
brief asks for a queue, both are covered below.

> **Pin-sensitive:** the whole live-input half of this unit landed **2026-12-02**, six days before
> this report: `changelog/unreleased/2026-12-02-audio-input-devices-and-stream.md` (PR #2903,
> "Audio input device enumeration and live PCM capture"). `Recorder` itself is older
> (`CHANGELOG.md:6912`). Treat `AudioInputStream` / `AudioInputDevice` as brand-new API.

## Bottom line

1. **Rune cannot record m4a/AAC from a user-picked input device.** `Recorder::device_id()` exists
   but on macOS any device other than the system default is rejected with a message telling you to
   use `AudioInputStream` (`crates/rune-media/src/recorder/macos.rs:262-276`). This is exactly the
   wall demo-desk hit with `AVAudioRecorder` in M3 (`plans/M3-record-takes-picker.md:6-9`).
2. **Rune has no PCM→AAC encoder and no m4a writer.** The only AAC path is AVAudioRecorder writing
   the file itself (`recorder/macos.rs:159-192`); grep finds no `ExtAudioFile`, `AVAssetWriter`,
   `AudioConverter`, or AAC encoder anywhere in the workspace. Recording our own pipeline means
   writing the encoder/muxer (M–L, §Gaps G1).
3. **`AudioInputStream` is a solid per-device capture source**: interleaved packed `f32` PCM, any
   requested rate/channels (1–8), hot-bindable device by UID, bounded drop-oldest ring, optional
   real-time callback, lock-free peak/RMS/`Level`, plus `open_silent`/`open_synthetic` for CI
   (`crates/rune-media/src/audio/input/mod.rs:129-247,322-363,453-485`).
4. **Metering is solved.** `Recorder::level()`/`level().meter()`/`live_level()` at ~30 Hz
   (`recorder/mod.rs:225,363-374`) and `AudioInputStream::{peak_level,rms_level,level}` lock-free,
   plus `Level` ballistics (attack 30 ms / release 300 ms / peak −20 dB/s) in
   `recorder/meter.rs:1-105`. There is **no per-channel** metering and no spectral anything.
5. **Live waveform is solved**: `LiveShape` + `canvas_live` (`crates/rune-core/src/live.rs:126-207`,
   `crates/rune/src/el.rs:578-583`) — a `Shape` you rebuild/replace from the capture callback
   thread, waking only the paint pass. `El::live_h_frac` (with `origin(0.5,1.0)`) is a VU bar
   (`el.rs:639-657`); `El::live_w_frac` a progress/level bar (`el.rs:634-637`).
6. **Trims are metadata in Rune too**: `AudioLoopBounds::with_playable_range(frames)` crops playback
   without touching PCM or the file (`audio/clip/bounds.rs:13-118`), applied inside the render
   callback. `AudioClip::slice()` exists but *copies* PCM — do not use it for our versions.
7. **Two unrelated players.** `AudioClipPlayer` plays an `AudioClip` already decoded to RAM, with
   gapless sub-ranges on a real-time callback (`audio/clip/player.rs:16-41`); `Player::audio` streams a
   compressed file through AVPlayer with `duration/seek/time/set_output_device`
   (`video/player.rs:98-103,148-157,211-297`). **No queue, no mixer, no crossfade API exists.**
8. **No macOS hotplug/device-loss signal** for input (`crates/rune-media/src/audio/input/macos.rs`
   has no property listener; `DeviceLost` is only produced synthetically and on Linux/Windows) and
   no output-route-change event except `AudioEvent::DeviceChanged` on raw `AudioOutput`. demo-desk's
   "pause on unplug" needs an app-level CoreAudio listener (~60 LOC, copy `audio/macos.rs:323`).
9. **Sandbox/signing is app work**: `scripts/mac-app --mic "…"` adds
   `NSMicrophoneUsageDescription` and ad-hoc signs, but adds **no entitlements and no
   `--options runtime`** (`scripts/mac_app_install.py:130-143`, `scripts/mac-app.md`). Rune's mic
   preflight deliberately fails instead of letting macOS kill the app
   (`recorder/macos.rs:125-143`).
10. **CI can test everything except the encoder**: headless runs auto-silence output
    (`audio/mod.rs:80-116`, set from `crates/rune/src/app/run.rs:135-137`), `Recorder` records a real
    WAV from a `FakeMicrophone`, `AudioInputStream::open_synthetic` feeds deterministic PCM, and
    `Player::audio` simulates play/seek/end on the virtual clock (`video/mod.rs:13-24,186-211`).

## API inventory

Legend: **V** = verified by reading source; **S** = shipped status inferred from CHANGELOG
presence only. Effort scale in §Gaps.

### File recorder (what exists)

| Capability | API | Citation | Notes |
|---|---|---|---|
| Create recorder | `Recorder::to_file(path)`, `.format(RecordFormat::{Aac,Wav})`, `.sample_rate(hz)`, `.channels(1|2)`, `.device_id(id)` | `recorder/mod.rs:232-286` (V) | extension picks the format; `.m4a`/`.mp4` kept, else forced |
| Lifecycle | `.start() .pause() .resume() .stop() -> Result<Recording,String> .cancel()` | `recorder/mod.rs:310-347` (V) | `stop` blocks a few ms; `cancel` deletes only a file this recorder created |
| State | `state() -> RecorderState`, `is_recording()`, `elapsed() -> f64`, `set_waker(Waker)` | `recorder/mod.rs:349-381` (V) | waker fires on state change only, never for elapsed/level |
| Meter | `level() -> Level` (`peak_db`,`rms_db`,`meter`), `live_level() -> Live<f32>` | `recorder/mod.rs:363-374`, `meter.rs:29-45` (V) | 33 ms cadence (`METER_INTERVAL`, `mod.rs:225`) |
| Permission | `Recorder::permission()`, `Recorder::request_permission(cb)` | `recorder/mod.rs:296-305` (V) | AVCaptureDevice TCC; `preflight` refuses a bundle without the plist key |
| Output | `Recording { path, duration }` | `recorder/mod.rs:87-97` (V) | `duration` is device/wall-clock reported, not decoded length |
| Formats | `RecordFormat::Aac` (`aac `, quality `0x60`), `RecordFormat::Wav` (lpcm 16-bit) | `recorder/macos.rs:169-181`, `mod.rs:40-48` (V) | 44.1 kHz mono default; 1 MB/min AAC |
| Non-default device | **rejected** | `recorder/macos.rs:262-276` (V) | error text: "use AudioInputStream for per-device capture" |
| Channels > 2 | clamped to 1..=2 | `recorder/mod.rs:261-265` (V) | multichannel capture needs `AudioInputStream` |
| Fake mic (headless/DI) | `FakeMicrophone::{silence,sine,samples,wav}` `.permission(..)` `.answers(..)` `.unplug_after(s)` `.install()` | `recorder/fake.rs:20-131` (V) | always writes 16-bit mono **WAV**, incl. when the recorder was `.m4a` |
| Finalization | AVAudioRecorder `-stop`; m4a unplayable until index written | `recorder/macos.rs:233-241,339-345` (V) | Drop of last handle also finalizes (`mod.rs:576-598`) |
| Interruption | default-input polled every 15 meter ticks; `RecorderState::Interrupted(reason)` keeps the file | `recorder/macos.rs:22-25,370-384`, `control.rs:249-258` (V) | only compares *default* device; a picked device is not watched |

### Live input (the part we actually want)

| Capability | API | Citation | Notes |
|---|---|---|---|
| Enumerate | `list_audio_input_devices() -> Vec<AudioInputDevice>` | `input/devices.rs:80-86` (V) | snapshot; no change notification |
| Descriptor | `AudioInputDevice { id, name, is_default, channels, sample_rate }` (+ getters) | `input/devices.rs:9-78` (V) | `id` = CoreAudio device UID (`uid `) |
| Open | `AudioInputStream::open(AudioInputConfig)` | `input/mod.rs:453-467` (V) | errors: `DeviceNotFound`, `OpenFailed`, `Unsupported`; `PermissionDenied` is only produced on Windows (`input/windows.rs:285`) — **macOS does no TCC check** |
| Config | `.device_id(uid)` `.sample_rate(8k..192k)` `.channels(1..=8)` `.buffer_capacity_samples(n)` `.buffer_duration(d)` `.on_samples(cb)` `.waker(w)` | `input/mod.rs:158-218` (V) | default 48 kHz mono, 24 000-sample (~0.5 s) ring; cap 1 048 576 |
| Pull PCM | `try_read_samples(&mut [f32]) -> usize` (whole frames), `clear()` | `input/mod.rs:519-529`, `ring.rs:6-7` (V) | drop-oldest; `dropped_samples()` |
| Push callback | `AudioInputConfig::on_samples(impl Fn(&[f32]))`, `set_callback(Option<..>)` | `input/mod.rs:206-212,563-565` (V) | called outside locks; panics caught |
| Levels | `rms_level()`, `peak_level()`, `level() -> Level` | `input/mod.rs:531-545` (V) | lock-free atomics, no alloc |
| State | `state() -> AudioInputState::{Running,Stopped,DeviceLost}`, `is_running()`, `stop()` | `input/mod.rs:547-570` (V) | waker also fires on **every chunk** (`:360-361`) |
| Test source | `open_silent(cfg)`, `open_synthetic(cfg) -> (stream, AudioInputFeeder)`; `feeder.{push_samples,push_sine,disconnect}` | `input/mod.rs:469-485,576-624` (V) | `disconnect` is the only way to reach `DeviceLost` on macOS |
| Format on macOS | AudioToolbox `AudioQueueNewInput`, ASBD = `kAudioFormatLinearPCM`, float|packed, `bytes_per_frame = 4*channels`, `frames_per_packet = 1` | `input/macos.rs:488-499` (V) | **interleaved packed**, one buffer; 3 queues of `rate/50` frames clamped 256..4096 (`:501,561-578`) |
| Device bind | `kAudioQueueProperty_CurrentDevice` from the UID `CFString` | `input/macos.rs:529-559` (V) | per-device capture works; this is the AVCaptureSession replacement |
| Hotplug | **none** | whole file (V) | no `AudioObjectAddPropertyListener`, no default-input watch, no reopen |

### Playback

| Capability | API | Citation | Notes |
|---|---|---|---|
| Gapless clip | `AudioClipPlayer::{open,open_with_spec,open_silent}` | `audio/clip/player.rs:66-92` (V) | takes a decoded `AudioClip`; F32 at clip rate/channels |
| Transport | `play() pause() stop() seek_frame(u64) seek(Duration)` | `player.rs:160-224` (V) | `play()` after `Ended` restarts at playable start |
| Position | `frame_position()`, `duration()`, `total_frames()`, `position() -> AudioPosition`, `is_playing()`, `state()` | `player.rs:404-431`, `audio/mod.rs:215-254` (V) | monotonic, latency-adjusted, lock per read |
| Ranges | `set_playable_range(Option<Range<u64>>)`, `set_loop_range`, `set_bounds(AudioLoopBounds)`, `effective_playable_range()` | `player.rs:265-331` (V) | frames, not seconds; metadata only |
| Events | `take_events() -> Vec<AudioEvent::{Underrun,DeviceChanged{sample_rate,channels},Ended,DeviceLost}>`, `set_waker` | `player.rs:353-362`, `audio/mod.rs:195-213` (V) | `Ended` emitted when the drain finishes (EOF path `worker.rs:473-482`) |
| Volume/mute | `set_volume(0..=1)`, `set_muted` | `player.rs:333-351` (V) | post-render gain |
| Stream player | `Player::audio(path|url)`; `duration() -> Option<f64>`, `time() -> f64`, `seek(f64)`, `play/pause`, `set_volume`, `set_looping`, `set_output_device(Option<&str>)`, `set_waker`, `state() -> PlayerState::{Loading,Ready,Playing,Ended,Failed}` | `video/player.rs:98-103,147-297,330-343` (V) | AVPlayer on macOS; 20 Hz main-queue tick only while active (`video/mod.rs:13-16`); **output device routing only here** |
| Output selection (raw) | none — default device + transparent handoff only | `audio/macos.rs:163-183,323-346` (V) | `AudioOutput` has no `set_output_device` |
| Headless | `AudioOutput::open` → `open_silent` when `is_headless_audio()`; `AudioClipPlayer::open_silent`; `Player::audio` simulates on virtual clock, never opens a device | `audio/mod.rs:80-116,663-687`, `video/mod.rs:18-24` (V) | `set_headless_audio` is **not** re-exported from `rune` (only `rune_media::audio`) |

### Clip decoding, trimming, waveforms

| Capability | API | Citation | Notes |
|---|---|---|---|
| Decode | `AudioClip::from_file[_with_trim]`, `decode(bytes)`, `decode_with_hint`, `from_wav_bytes`, `from_pcm_{f32,i16}` | `audio/clip/mod.rs:127-225` (V) | m4a/AAC via symphonia (`audio-decode` default feature) |
| Container trim | `AudioTrim::{Auto,None}` — strips AAC priming/padding via `iTunSMPB` / `elst`, MP3 Xing, Ogg granule | `clip/mod.rs:29-45`, `clip/decode.rs:1-11,305-306`, `clip/trim.rs:13-69` (V) | **not** a user trim; distinct from `AudioLoopBounds` |
| Memory cap | `MAX_CLIP_SAMPLES = 64*1024*1024` samples (256 MiB) | `clip/mod.rs:25-27,332-336` (V) | mono 44.1 k ≈ 24 min, stereo ≈ 12 min before `TooLarge` |
| Peak data | `samples() -> &[f32]`, `frame(u64)`, `channels()`, `sample_rate()`, `trimmed_{leading,trailing}_frames()` | `clip/mod.rs:245-314` (V) | app computes buckets; no peak API |
| Drawing | `Shape::{fill,stroke,line,view_box}` (`rune-core/src/shape.rs:156-428`); `canvas`, `canvas_with`, `canvas_live`, `canvas_with_live` (`el.rs:562-590`) | V | `examples/shapes/src/main.rs:61-112` is a working waveform+18-bar meter |
| Streaming draw | `LiveShape::{new,set,update,get}`; bind `canvas_live(&s)` / `.live_shape(&s)` | `rune-core/src/live.rs:126-207`, `rune/src/el/visuals/paint.rs:361-372` (V) | thread-safe; equal shapes don't wake |
| Bars / VU | `.live_h_frac(&live)` origin `(0.5,1.0)`, `.live_w_frac(&live)` origin `(0.0,0.5)` | `el.rs:625-657` (V) | no rebuild, no reflow |
| Text | `El::live_text(&LiveText)`, `LiveText::{new,set,get}` | `live.rs:66-101` (V) | for the running timecode |

### Platforms, packaging, tests

| Thing | Where | Note |
|---|---|---|
| Mic usage string | `scripts/mac_app_install.py:134-135` (`--mic`) | only `NSMicrophoneUsageDescription`; dev plist has no version keys |
| Signing | `scripts/mac_app_install.py:138-143` | `codesign --force --sign <id>`; **no** `--options runtime`, **no** `--entitlements`, ad-hoc fallback |
| Entitlement guidance | `recorder/mod.rs:123-129`; `scripts/mac-app.md` ("Distributable…") | hardened runtime `com.apple.security.device.audio-input`; sandbox `com.apple.security.device.microphone` |
| App data dir | `rune::dirs::AppDirs::new(id).data()` → `~/Library/Application Support/<id>` | `rune-core/src/dirs.rs:1-40,80-84`; exported `rune/src/lib.rs:509` |
| App lifecycle pause | none | closing/occluding a window does not stop recording; the recorder lives on its own thread |
| Zero-alloc playback proof | `crates/rune-media/tests/audio_alloc.rs:1-16` | push, position, render callback allocate 0 |

## How it works

### 1. File recording (AVAudioRecorder on its own thread)

`Recorder::start` runs the `Control` state machine; the macOS backend spawns `rune-recorder`
(`recorder/macos.rs:209-217,294-396`). That thread builds the settings dictionary and calls
`prepareToRecord` + `record`, then loops on a 33 ms command timeout, polling
`updateMeters`/`peakPowerForChannel:`/`averagePowerForChannel:` and `currentTime`, and sends
`Level`s back through `Shared::metered`. Pause/resume/stop/cancel are channel commands.

```rust
// recorder/macos.rs:169-181 (abridged)
RecordFormat::Aac => {
    entries.push((AVFormatIDKey, number_u32(u32::from_be_bytes(*b"aac "))));
    entries.push((AVEncoderAudioQualityKey, number_u32(0x60))); // AVAudioQualityHigh
}
RecordFormat::Wav => { /* lpcm, 16-bit, signed LE, interleaved */ }
```

Device selection is refused unless it *is* the default:

```rust
// recorder/macos.rs:264-276 (abridged)
Some(uid) => {
    let found = crate::audio::input::macos::find_input_device_id(uid)?;
    if found != default {
        return Err(format!(
            "recording to a non-default device ('{uid}') isn't supported by AVAudioRecorder yet; \
             use AudioInputStream for per-device capture"));
    }
    found
}
```

Finalization is AVAudioRecorder's `-stop`; until it returns, "an m4a is unplayable until the
recorder writes its index" (`macos.rs:233-236`). `cancel` → `-deleteRecording`
(`macos.rs:346-351`). The file **exists from `prepareToRecord`**, so a crash mid-take leaves an
unplayable `.m4a`.

### 2. Live capture (AudioQueue → ring → meter → callback)

```rust
// input/macos.rs:488-499 (abridged)
let bytes_per_frame = 4 * u32::from(channels);
let format = AudioStreamBasicDescription {
    sample_rate: f64::from(sample_rate),
    format_id: K_AUDIO_FORMAT_LINEAR_PCM,
    format_flags: K_AUDIO_FORMAT_FLAG_IS_FLOAT | K_AUDIO_FORMAT_FLAG_IS_PACKED,
    frames_per_packet: 1, bytes_per_frame,
    channels_per_frame: u32::from(channels), bits_per_channel: 32, .. };
```

The C callback decodes the raw little-endian float buffer into a reused `Vec<f32>` and calls
`SharedInput::push_captured`, which (a) stores linear RMS/peak, (b) folds a smoothed `Level`,
(c) pushes into the bounded ring, (d) invokes the user callback outside locks, (e) tells the waker
(`input/mod.rs:322-363`). **Every chunk wakes the waker** (`:360-361`) — never point a full
`Tx`-rebuild handler at it; read `Live` values instead.

Panic-safety and teardown are careful: `PlatformHandle::stop` detects being called from inside the
callback and disposes on a helper thread (`input/macos.rs:403-429`) — reuse this pattern in any
code that stops capture from `on_samples`.

### 3. Metering

`Meter` holds smoothed mean-square and peak dB: RMS attack 30 ms, release 300 ms; peak falls
20 dB/s; silence is −160 dBFS; `Level::meter()` maps −60..0 dBFS to 0..1
(`recorder/meter.rs:4-45,65-104`). `Meter::push_samples` is the pure entry point the fake mic and
the input stream use; `push_db` is the AVAudioRecorder path. There is no stereo/dual-channel
meter and no true-peak or LUFS.

### 4. Clips, trims, decode

`AudioClip` is immutable, `Arc`-shared, interleaved `f32` (`clip/mod.rs:86-125`). `from_file` reads
the whole file, decodes with symphonia, and (with `AudioTrim::Auto`) removes AAC priming/padding
using `iTunSMPB` or the `elst` edit list, recording how much it removed in
`trimmed_leading/trailing_frames` (`clip/decode.rs:305-306,417-419`). Playback ranges are pure
metadata:

```rust
// clip/bounds.rs:16-28 (doc, abridged)
// - `playable_range`: crop leading/trailing margins or address a slice without copying PCM.
// - `loop_range`: wrap inside the render callback.
```

`AudioClipPlayer::open_inner` installs a render callback that copies from the clip and calls
`finish_from_callback()` at `playable_end` (`clip/player.rs:119-154`). Setting a playable range
while `accepted_frames()==0` rebases the cursor to `playable_start`
(`clip/bounds.rs:325-357`), so "open, set range, play" starts at the trim start.

### 5. Drawing a live waveform

```rust
// rune-core/src/live.rs:126-135 (doc)
/// Latest-wins vector `Shape` handle backed by an active wake source.
/// Bind with `canvas_live` or `El::live_shape` ... without rebuilding or laying out the view.
```

The producer (capture callback thread) keeps a `Vec<(f32,f32)>` of min/max per bucket, builds
`Shape::new().fill(envelope, SOFT).stroke(line, 1.5, ACCENT).view_box(w, h)` and calls
`live.set(shape)` at ≤30 Hz; the element is `canvas_live(&live)` sized by layout. When the width is
only known at paint time, use `canvas_with_live(&rev, |size, scale, buf| …)` and `rev.bump()`
(`el.rs:570-576`). `examples/shapes/src/main.rs:61-112` is the reference geometry; `LiveShape::update`
recycles the `Shape` buffer to avoid per-frame allocation (`live.rs:174-190`).

## Mapping to demo-desk

Current code: `Data/Audio/AudioRecorder.swift` (AVCaptureSession + AVCaptureAudioFileOutput, `.part`
+ rename), `ChannelMixdown.swift` (decode→mix→mono AAC), `MeterDSP.swift` (two-pass planar-safe
buffer list), `LiveWaveform.swift`, `TakeWaveform.swift`, `PlaybackService.swift` (single
AVAudioPlayer, 4 Hz progress, route/sleep pause, trim start/end).

| demo-desk requirement | Native Swift | Rune today | Verdict |
|---|---|---|---|
| m4a/AAC file on disk | `AVCaptureAudioFileOutput` + `AVAudioFile` re-encode | `Recorder` (default device only) or nothing | **needs work** |
| user-picked input device | `AVCaptureDevice` on the session | `AudioInputStream::device_id` | **direct for PCM, missing for file** |
| device list w/ default badge | `AVCaptureDevice.DiscoverySession` | `list_audio_input_devices` | **direct** |
| mid-take device change stays on original | session bound at start | AudioQueue bound at open | **direct** (bind explicitly) |
| hotplug list refresh | `AVCaptureDevice` notifications | re-enumerate manually | **needs work (S)** |
| elapsed timer | wall clock | `elapsed()` (Recorder) / frames÷rate (ours) | direct |
| level meter (pre-mix) | `MeterDSP.rms` | `Level`/`rms_level`/`peak_level` | **direct, simpler** |
| live waveform | `Canvas` + `LiveWaveform` | `LiveShape` + `canvas_live` | **direct, simpler** |
| finished waveform from file | `AVAudioFile` chunked | `AudioClip::from_file` (whole file, 256 MiB cap) | **needs work (M)** |
| channel modes at finalize | decode→mix→re-encode | mix before encode (we own the writer) | **needs work (S)** |
| non-destructive trims / shared versions | `trimStart/trimEnd` + refcount | `playable_range` metadata + our model | **direct (app-owned)** |
| audition trimmed take | `AVAudioPlayer.currentTime` | `AudioClipPlayer` + `set_playable_range` | **direct** |
| progress at 4–10 Hz | `Timer` | `Player::time()` in `poll` + `wake_after`, or `frame_position()` → `Live` | **direct** |
| pause on output route change | CoreAudio listener block | none | **needs work (S)** |
| pause when recording starts | notification | app logic | n/a |
| play-through queue (retired M5) | `PlaybackService` queue | none | **needs work (M/L)** |
| metronome click during record | `AVAudioEngine`/player | `AudioOutput::on_render` synth | **needs work (S/M)** |
| mic denied/In-use/disk-full banners | `AVCaptureDevice` authorization + errors | `MicPermission`, `RecorderState::Failed`, `AudioInputError` | **direct** |
| `.part` then rename | yes | our writer; `Recorder` rewrites `.part`→`.m4a` | **needs work (S)** |

## Recommended design

### Module sketch

```
src/audio/
  capture.rs     // CaptureSession: device + AudioInputStream, ring drain thread, bucket peaks
  encode.rs      // M4aWriter (ExtAudioFile FFI) + MonoDownmix; finalize/abort
  store.rs       // take paths: AppDirs::data()/Songs/<song>/Blocks/<block>/Take_<n>_<ts>.m4a
  meter.rs       // PeakMeter { live_meter: Live<f32>, live_peaks: LiveShape, elapsed: LiveText }
  audition.rs    // Audition: AudioClipPlayer + playable_range, position Live<f32>
  playthrough.rs // feature-gated queue (below)
```

`CaptureSession` owns: `device: AudioInputDevice`, `stream: AudioInputStream`
(`channels = device.channels().min(2).max(1)`, `sample_rate = device.sample_rate()`),
`mode: ChannelMode`, `writer: M4aWriter`, `frames_written: u64`, `peaks: Vec<f32>`.

Before opening, gate on `Recorder::permission()` and call `Recorder::request_permission(cb)` when
`Undetermined`: on macOS `AudioInputStream::open` checks nothing (`input/mod.rs:453-467`,
`input/macos.rs:469-588`), so opening with TCC denied yields silence or an opaque OSStatus rather
than `AudioInputError::PermissionDenied`.

The capture callback (or a 10–20 ms drain thread reading `try_read_samples`) does, in order:
1. compute peak/RMS on the **raw** chunk (pre-mix — Q40),
2. append `peak` into the current 2048-frame bucket,
3. downmix a *copy* according to `ChannelMode` and `writer.write(&pcm)`,
4. every ~100 ms publish `Live`s.

Doing the mix at write time (instead of decode→mix→re-encode at Done) removes the second AAC
generation, the ~50 ms priming bug (`plans/M7-channel-mixdown.md:74-76`) and the memory spike.
Mode is locked at `start()`; the popover can grey it while recording.

### Recording pipeline (sequence)

```
UI thread                      CaptureSession thread            CoreAudio / disk
---------                      ---------------------            -----------------
press Record
  lock mode=Left, mono
  path = <dir>/.staging/<take>.m4a.part
  ExtAudioFileCreateWithURL  ───────────────────────────────►  creates .part
  AudioInputStream::open(dev) ───────────────────────────────►  AudioQueueNewInput
  spawn drain thread
  wake_after(100ms) ──┐
                      │          loop: recv chunk (<AudioInputCallback>)
                      │            rms/peak  ──► Live<f32> (meter)
                      │            bucket    ──► LiveShape (waveform, ≤30 Hz)
                      │            mix(copy)  ──► ExtAudioFileWrite (AAC)
                      │            frames_written += n
  poll: elapsed = frames/rate ──► LiveText (timecode)
  every frame: read Live values only (no rebuild)
press Done
  stop stream (join drain)
  ExtAudioFileDispose  ──────────────────────────────────────►  moov/index written
  fsync the file, rename .part → Take_<n>_<ts>.m4a  ─────────►  atomic within the dir
  decode header (AVAsset/symphonia) → duration frames
  insert take row
press Cancel / device lost
  ExtAudioFileDispose, remove .part, no row
app launch: sweep **/.staging/*.part older than 1h
```

Key detail: our writer owns the extension, so `Take_1_<ts>.m4a.part` is fine. With `Recorder` it is
not — `with_format_extension` replaces any non-`m4a`/`mp4` extension, so `"a.m4a.part"` becomes
`"a.m4a.m4a"` (`recorder/mod.rs:601-607`).

### Playback queue (only if the retired M5 behaviour returns)

Preferred: one `AudioOutput` in pull mode, our own queue renderer — this is the only way to get
true gapless and to mix the metronome into the same stream. It cannot pick an output device (raw
`AudioOutput` has no `set_output_device`, `audio/macos.rs:163-183`); if output routing matters, that
alone forces per-clip `Player` instead.

```rust
struct QueueItem { clip: AudioClip, range: Range<u64>, block: BlockId }
struct Queue { items: Vec<QueueItem>, current: usize, cursor: u64 }

// in AudioOutputSpec::on_render:
// 1. fill dst from items[current].clip samples over `range`, advancing cursor
// 2. at range.end: current += 1; cursor = next.range.start; if done => shared.finish_from_callback()
// 3. optional: add click samples for the metronome
// 4. publish `Live<f32>` progress every N quanta (never per quantum: 100 Hz × lock is fine but
//    a Live.set per quantum is not needed)
```

- Pre-decode the *next* clip on a worker thread when the current item starts (decode = ms–100s of
  ms; 3 min mono ≈ 8 M samples ≈ 32 MB).
- Skip rules: check `std::fs::metadata` and decode success before enqueue; a failed decode is a
  "skipped" badge, exactly as `PlayerState::Failed` would be.
- End/advance signal: `AudioEvent::Ended` via `take_events()` (or the `waker`), not a timer.
- Unplug: `AudioEvent::DeviceChanged` tells you the sink rebound (playback continues); to *pause*
  instead, add the CoreAudio default-output listener from `audio/macos.rs:323-346` and call
  `pause()`.

Fallback (much less code, ~0.1–0.3 s gaps, acceptable per `docs/spec.md:155`): one
`Player::audio(path)` per item.

```rust
// play item
player = Player::audio(path);
player.set_output_device(Some(uid_or_none)); // optional
player.seek(trim_start);
player.set_waker(waker);   // fires on Loading/Ready/Playing/Ended/Failed
player.play();
// poll: progress = player.time() - trim_start over (trim_end - trim_start)
// on waker: if state()==Ended -> advance
```

The trim end is enforced by the poll (`time() >= trim_end → stop, advance`); `Player` has no range.
That is exactly what `PlaybackService.tickProgress` does today (`Data/Audio/PlaybackService.swift:126-135`).

### View wiring (meter, waveform, timecode)

```rust
struct Console { rec: Option<CaptureSession>, meter: Live<f32>, peaks: LiveShape, time: LiveText }

// poll
if let Some(rec) = &s.rec {
    if rec.is_active() { tx.wake_after(Duration::from_millis(100)); }  // 10 Hz timecode/progress
}
// view
let vu = el().w(4.0).h(24.0).origin(0.5, 1.0).fill(ACCENT).live_h_frac(&s.meter);
let wave = canvas_live(&s.peaks);
let clock = text("00:00").live_text(&s.time);
```

`wake_after` is on `Tx` (`crates/rune/src/el/tx.rs:269`); `Recorder::METER_INTERVAL` is 33 ms so a
30 Hz poll costs nothing extra while recording (`recorder/mod.rs:222-225`).

## Gaps + risks

Effort: **S** ≤ 1 day · **M** 1–3 days · **L** 3–8 days · **XL** > 8 days (one engineer, Rune clone
in hand).

| # | Requirement | Native Swift approach | Rune approach | Gap | Effort |
|---|---|---|---|---|---|
| G1 | Record AAC m4a of a **picked** device | AVCaptureSession + AVCaptureAudioFileOutput | `AudioInputStream` (PCM) + **our** ExtAudioFile AAC writer | no PCM→AAC writer in the workspace | **M** (writer) + S (session) |
| G2 | Same, default device only | AVAudioRecorder | `Recorder::to_file("x.m4a")` | none; loses the picker | **S** |
| G3 | Deterministic finalize mid-session (Done, cancel, device loss) | stop session + rename | `Recorder::stop/cancel`; ours: `ExtAudioFileDispose` then rename | `Recorder` has no "close but keep going" | **S** |
| G4 | Discard a partial recording | delete `.part` | `Recorder::cancel` deletes; ours: dispose + `remove_file` | none | **S** |
| G5 | `.part` crash safety + launch sweep | app convention | app convention (`Recorder` mangles `.part` extension) | none if we own the writer | **S** |
| G6 | Non-destructive trim + shared-file versions | `trimStart/trimEnd` on the row, refcounted delete | `AudioLoopBounds::with_playable_range` + same model trick | Rune has no persistence layer; app owns model | **S** |
| G7 | Trim survives reload | yes | recompute frames from decoded clip rate; **respect `trimmed_leading_frames`** | offset domain: AAC priming behind `AudioTrim::Auto` | **S** |
| G8 | Finished waveform from file | AVAudioFile chunked read | `AudioClip::from_file` | whole-file decode; 24 min mono / 12 min stereo cap | **M** (chunked peak decoder) |
| G9 | Live waveform | Canvas + peaks | `LiveShape` + `canvas_live` | none | **S** |
| G10 | Level meter 60–120 Hz | MeterDSP + Timer | `Live<f32>` → `live_h_frac` | none (pre-mix meter is the raw stream's) | **S** |
| G11 | Channel modes at finalize | decode→mix→re-encode | mix at write (or before encode) | none; pure Rust | **S** |
| G12 | Planar vs interleaved | two-pass `AudioBufferList` probe | AudioQueue gives **packed interleaved** single buffer | gone — but verify requested `channels` on odd devices | **S** (verify) |
| G13 | Single-take audition with trim | AVAudioPlayer + currentTime | `AudioClipPlayer` + playable range, or `Player::audio` + poll | `Player` has no range; the clip path must decode the file first | **S** |
| G14 | Progress at 4–10 Hz without rebuild | Timer + @Observable | poll + `wake_after` + `Live<f32>`/`LiveText` | none | **S** |
| G15 | Pause on unplug/sleep | CoreAudio listener + NSWorkspace | app-level listener (copy `audio/macos.rs:323`) | no Rune API for output route change; no sleep notice | **S** |
| G16 | Mic permission flow | AVCaptureDevice TCC | `Recorder::permission/request_permission`, preflight | `AudioInputStream` itself never checks TCC on macOS | **S** |
| G17 | Denied/in-use/disk-full banners | AVCaptureSession errors | `Failed(String)`, `AudioInputError`, `io::Error` | "device in use" isn't a distinct error variant | **S** |
| G18 | Play-through queue | AVAudioPlayer queue | `Player::audio` per item, or own queue renderer | no queue/mixer API | **M** (gapped) / **L** (gapless) |
| G19 | Metronome click while recording | separate engine node | `AudioOutput::on_render` synth (or pre-rendered clip) | cannot mix with `Player`; needs its own output | **S/M** |
| G20 | Sandboxed + signed app records | entitlement + plist | `--mic` gives the plist; entitlements are ours | no entitlement in the bundle script | **S** |
| G21 | CI tests the pipeline without a mic | injected fake | `FakeMicrophone`, `open_synthetic`, `open_silent`, virtual-clock `Player` | our AAC writer must accept PCM to be testable | **S** (if designed so) |
| G22 | Device list hotplug | AVCapture notifications | re-enumerate | no notification API | **S** |

Additional risks:

- **Pre-release churn.** `AudioInputStream` landed 6 days before this report; `Recorder`'s docs
  already changed once (`CHANGELOG.md:4491` removed `Level::peak_meter`). Pin the rev and vendor the
  capture code if the schedule allows.
- **Channel-count negotiation.** `AudioQueueNewInput` is given the requested ASBD; Apple's queue
  performs format conversion (INFERRED — not verifiable without building), but asking for 2 channels
  on a mono-only device may fail or yield silence. Mitigate: request `device.channels()`, clamp to
  the mode (mono modes need 1–2 channels only for L/R isolation, which requires a 2-ch device
  anyway).
- **Sample-rate conversion domain.** `AudioInputStream` converts to the requested rate; if we record
  at 44.1 k we must not also "record at the device rate", or trim maths drift.
- **`Player::audio` gaps.** New AVPlayer per take costs load time; the spec tolerates 0.1–0.3 s
  (`docs/spec.md:155`), but the trim-end stop happens on the next poll (≤100 ms late) unless you
  also schedule `wake_after(remaining)`.
- **Silent capture when TCC is denied.** `AudioInputStream` has no permission gate on macOS, so the
  UI must ask with `Recorder::request_permission` and surface `MicPermission::Denied` before opening;
  otherwise the meter looks dead with no error. This is the one place where the old `Recorder` API is
  still needed by a PCM-only pipeline.
- **Waker volume.** `AudioInputStream` wakes per chunk (~20–50 Hz). Point it at a `live_only`
  handler or ignore it and poll; a rebuild per chunk will tank the frame budget.
- **`Recorder` writes WAV headless** even when configured `.m4a`; any UI test that asserts
  `Recording::path` must accept `.wav` (`recorder/mod.rs:278-286`, `fake.rs:160-171`).
- **m4a without index.** Never expose a partially written `.m4a` path in the model. Our own writer
  must also avoid publishing the path until `ExtAudioFileDispose` returns.
- **Playback device routing.** Only `Player::audio` can pick an output device
  (`video/player.rs:221-234`); `AudioClipPlayer`/`AudioOutput` follow the system default. If the
  product needs an output picker, it constrains the player choice.

## Open questions

1. Does `AudioQueueNewInput` on macOS accept a requested channel count/sample rate that differs from
   the device (silent conversion), and what OSStatus does it return for a mono device asked for
   stereo? Only a hardware test answers this (G12).
2. Is there a sanctioned way to write AAC/m4a inside Rune's dependency set (an `objc2-audio-toolbox`
   or `ExtAudioFile` binding) that `rune-media` would accept upstream, or is the writer app-side
   forever? Rune has no `ExtAudioFile` today (grep is empty).
3. Would upstream accept a `Recorder` that writes the default device **and** records PCM through
   `AudioInputStream` into a caller-supplied sink (i.e. a `RecorderSink` trait)? That is the smallest
   change that removes G1 without a fork.
4. Does `Player::audio` on macOS auto-continue across a default-output change or pause? The docs say
   nothing; `AVPlayer.audioOutputDeviceUniqueID` is used only when set
   (`video/player.rs:221-234`). Needs a device-unplug test.
5. For a sandboxed App Store-style build, does `AudioQueueNewInput` require
   `com.apple.security.device.audio-input`, `…microphone`, or both? The recorder docstring lists both
   spellings (`recorder/mod.rs:127-128`).
6. Can `AudioClip::from_file` be made streaming (or can `MAX_CLIP_SAMPLES` be raised) for 30+ minute
   takes, or should the app depend on `symphonia` directly for chunked peak extraction?
