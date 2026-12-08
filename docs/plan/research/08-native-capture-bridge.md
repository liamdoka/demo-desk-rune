# 08 — Native capture bridge: copyable implementations

Research for **U05** (mandatory, decision D1). Two questions: per-device capture with channel selection, and
PCM → AAC `.m4a`. Every claim below is either read from source or measured with a local probe (macOS 26, 48 kHz
mono, 3.000 s, 64 kbps).

**Short version:** keep Rune's `AudioInputStream` for capture (it already binds a chosen device correctly), open it
at the device's **native channel count**, extract channels in Rust, and write AAC with **`ExtAudioFile`** via
`objc2-audio-toolbox`. Do not add cpal, do not use fdk-aac, do not mux by hand.

---

## 1. Capture — what Rune already gets right

`crates/rune-media/src/audio/input/macos.rs`:

- Resolves a device **UID → `AudioDeviceID`** (`find_input_device_id`, `:284-294`), including a channel-count check.
- Binds the queue to that device with `kAudioQueueProperty_CurrentDevice` and a **CFString UID** before
  `AudioQueueStart` (`:529-559`). These are the two things naive AudioQueue ports get wrong.
- Forces **packed interleaved f32** (`format_flags = IS_FLOAT | IS_PACKED`, `:492`), so the Swift app's planar/
  interleaved bug cannot recur on this path.
- Copies out of the callback buffer into a scratch `Vec` (`:453-459`) instead of retaining `audio_data`, and
  re-enqueues on every path (`:460-463`).
- Owns teardown through `Opening`/`PlatformHandle` RAII (`:383-429`).

So U05 does **not** rewrite capture. It adds four things.

### 1.1 Open at native channels, then extract

**Do not request `channels: 1`.** AudioQueue then runs an opaque AudioConverter downmix before you see samples:
Left/Right selection becomes impossible and the mix law is not yours. Request the device's native channel count
(`AudioInputDevice::channels`, read from `kAudioDevicePropertyStreamConfiguration`) and reduce in Rust:

```
Stereo -> keep interleaved pairs
Left   -> pcm[i * n + 0]
Right  -> pcm[i * n + 1]
Mix    -> average all n channels   (stereo average = -3 dB vs sum; cannot clip with 8 ch)
```

Validate `requested <= device.channels` at open time. AudioQueue up-mixes silently, so "Right only" on a mono USB
mic records pure silence with no error — the Swift app never had to care because it used `AVCaptureSession`.

### 1.2 Copy this layout guard

`FlyOnTheWall` (Apache-2.0), `crates/fotw-audio/src/platform/macos/mic.rs:278-296`:

```rust
let bad = input.number_buffers != 1
    || channels == 0
    || u64::from(input.buffers[0].number_channels) != channels
    || !u64::from(input.buffers[0].data_bytes_size).is_multiple_of(channels * 4);
if bad { sink.on_error(TapError::StreamFormatChanged); return; }
```

Rune's AudioQueue path vends one packed buffer, but keep the check: it turns a silent misread into a visible error.

### 1.3 Hotplug / route change

Rune detects nothing on macOS input. Copy a block listener on the **system object**, on a **serial dispatch
queue** (not `None` — that targets the main run loop, which a blocked app never pumps), removed in `Drop`:

- `FlyOnTheWall` `platform/macos/listeners.rs:51-61, 91-101, 135-151` — Apache-2.0, ~60 lines.
- `cpal` `src/host/coreaudio/macos/property_listener.rs` — Apache-2.0, ~90 lines, no extra deps.
- `cidre` `System::devices()` + `add_prop_listener_block` — MIT, but it is churning fast (0.16→0.20 in five weeks);
  pin exactly if used.

Watch `kAudioHardwarePropertyDevices`, `kAudioHardwarePropertyDefaultInputDevice`, and per-device
`kAudioDevicePropertyDeviceIsAlive`. On a change: **stop the queue, drop it, rebuild from the persisted UID**; if the
UID is gone, fall back to the default input and mark the take "device changed". Never heal in place — a nominal-rate
change mid-take invalidates the declared ASBD.

Persist the **UID**, never `AudioDeviceID` (per-process, volatile).

### 1.4 Fallbacks (only if AudioQueue misbehaves)

| Source | License | Notes |
|---|---|---|
| `cpal` 0.18 `HostTrait::device_by_id` | Apache-2.0 | Same UID, same interleaved f32; `Allocate`-free drop-in |
| `cidre` IOProc (as in FlyOnTheWall) | MIT | No hidden converter; you then own SRC (`fotw-dsp/src/resample.rs`) |
| `coreaudio-rs` AUHAL | MIT/Apache-2.0 | `kAudioOutputUnitProperty_CurrentDevice`; enumeration is IDs only |

`AVAudioEngine` device selection needs `inputNode.audioUnit` + the same output-unit property, and its taps are
non-interleaved — skip it.

---

## 2. Encoder — `ExtAudioFile` (measured)

### Why

| Option | Container | Gapless tag | SRC | Downmix | Owned unsafe | Verdict |
|---|---|---|---|---|---|---|
| **`ExtAudioFile` → `kAudioFileM4AType`** | yes, full m4a | **yes**, writes `iTunSMPB` | yes | **no** (keeps ch0) | ~15 lines / 5 calls | **use this** |
| `AVAssetWriter` | yes | yes, same tag | yes | no | ~90 lines + `CMSampleBuffer` plumbing + async finish | only if ExtAudioFile fails |
| `AudioConverter` + Rust muxer (`mp4`, `muxide`) | only if you get `esds`/`stts` right | you write it | fiddly | no | converters + muxer | avoid |
| `fdk-aac` | no muxer | you supply `nDelay` | yes | configurable | vendored C++ build | **avoid** (no patent grant, non-OSI) |
| `symphonia` | reads m4a | ignores `iTunSMPB` | — | — | — | decode only |

Bindings: `objc2-audio-toolbox` (+ `objc2-core-audio-types`, `objc2-core-foundation`), license Zlib/Apache/MIT.

### Measured behaviour (copy these numbers into tests)

- 3.000 s @ 48 kHz mono → **143 packets × 1024 = 146 432** encoded samples; `mdhd` duration **3.050667 s**.
- `iTunSMPB` = `00000840 00000140 0000000000023280` → **2112 priming, 320 padding, 144 000 valid**. Identical for
  ExtAudioFile and AVAssetWriter. There is **no `elst`**.
- ffmpeg honours the tag and decodes exactly 144 000 samples; `symphonia` ignores it and yields 146 432. Assert the
  priming silence explicitly rather than assuming a round number.
- **Not disposing = unplayable.** A file written without `ExtAudioFileDispose` is 63 KB and `ffprobe` says
  `moov atom not found`. The `moov` index is written at dispose.
- ExtAudioFile **does SRC silently** (44.1 kHz client → 48 kHz file was exact) but **does not downmix**: 8-channel
  input with a 1-channel file silently wrote **channel 0 only** (a 1 kHz tone on ch7 produced silence). Downmix in
  Rust.
- Writing before setting `kExtAudioFileProperty_ClientDataFormat` returns `-66565`
  (`kExtAudioFileError_InvalidOperationOrder`).
- Without `kAudioFilePropertyReserveDuration`, the file carries a **~60 KB `free` box** (measured 59 997 bytes).

### Wrapper requirements

```
M4aWriter::new(path, rate, channels, kbps)
  create_with_url(kAudioFileM4AType, file ASBD: kAudioFormatMPEG4AAC, channels, rate, zeroed packet fields,
                  EraseFile)
  set_client_format(packed f32 interleaved, same rate, same channels)   // immediately after create
  best-effort bitrate: get kExtAudioFileProperty_AudioConverter ->
      AudioConverterSetProperty(kAudioConverterEncodeBitRate) ->
      set kExtAudioFileProperty_ConverterConfig to null                 // required nudge, measured
  optional kAudioFilePropertyReserveDuration to avoid the free box
write(&[f32])   // never 0 frames; frames = samples / channels
finish(self)    // consume self, dispose once, null the pointer
Drop            // abort path: best-effort dispose; caller deletes the .part
```

Threading: `unsafe impl Send`, **not** `Sync`; serialize with a `Mutex`. Feed it from a worker draining a bounded
ring filled by the capture callback — simpler and safer than writing from the real-time thread. If you do write from
the callback, prime once with `ExtAudioFileWriteAsync(file, 0, null)` before capture starts, and gate the callback
(atomic disable + wait-for-idle) before dispose.

### Copyable references

| Repo | License | What to read |
|---|---|---|
| `yury/cidre` `crates/cidre/src/at/extended_audio_file.rs:128-190` | MIT | Whole safe wrapper, closest to what we need |
| `dweng1572179/mac-meeting-notes` `src-tauri/src/recorder.rs:673-704, 881-884, 1330-1391` | MIT | Prime + gate + flush-on-dispose from a real recorder |
| `anomalyco/hex` `crates/capture-core/src/av_writer.rs:57-73, 184-234, 270-314` | MIT | AVAssetWriter finish+timeout discipline if we ever switch |
| `clintcan/macrdp` `src/aac.rs:10-14` | Apache-2.0 | Why AudioConverter alone is not enough (raw AUs, no ADTS) |
| `halfwoods/Unsub` `crates/cdrip/src/encode/apple.rs:96-243` | **GPL-3.0** | Read as a pattern only; do not copy text |

---

## 3. Integration shape (U05)

```
backend = NativeBackend { stream: AudioInputStream, ring: Producer, writer: M4aWriter, mode: ChannelMode }

start:
  validate device + requested channels
  open AudioInputStream(native channels, device rate)
  writer = M4aWriter(.part, rate, out_channels(mode))
  worker drains ring -> downmix/extract -> writer.write

stop:
  stream.stop(); ring.drain(); writer.finish()
  rename .part -> Take_<n>_<ts>.m4a
  duration <- read from the finished file (never wall clock)
  peaks  <- sidecar
```

`out_channels`: `Stereo` = 2, `Left`/`Right`/`Mix` = 1.

## 4. Tests without hardware (macOS CI only)

- Structural, via `mp4parse`: `ftyp` brand, `stsd/mp4a` with `esds`, 143 packets for 3 s, `stts = (143, 1024)`.
- Duration in `[3.000, 3.000 + 2432/rate]` — never assert exactly 3.0.
- `iTunSMPB` present with the measured priming/padding (regression-locks gapless metadata).
- Decode with `symphonia`: 146 432 samples, RMS ≈ `0.35/√2` ±10 %, 1 channel, leading 2112 samples ≈ silent.
- Abort path: drop without `finish()`, assert `mp4parse` rejects the `.part` and cleanup deletes it.
- Channel extraction: synthetic interleaved buffers for 1/2/6 channels, Left/Right/Mix/Stereo.

Hardware-only acceptance (manual, per release): non-default device records; Left/Right are audibly single-channel;
unplug mid-take interrupts and discards; a 44.1 kHz device produces a playable file.

## 5. License summary

Ship-safe: `objc2*` (Zlib/Apache/MIT), `cidre` (MIT), `cpal` (Apache-2.0), `hex` (MIT), `mac-meeting-notes` (MIT),
`macrdp` (Apache-2.0), `mp4parse` (MPL-2.0, file-level copyleft — fine to link), `symphonia` (MPL-2.0).
Do **not** copy text from GPL projects (`Unsub`, `hasteclip`, `lumen`). Do **not** link `libfdk-aac`.
