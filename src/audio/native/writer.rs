//! `M4aWriter`: PCM `f32` → AAC in an `.m4a` container, via `ExtAudioFile`.
//!
//! This is the crate's only `unsafe` surface beyond [`super::hotplug`]. The rules that matter
//! (measured in `research/08-native-capture-bridge.md` §2):
//!
//! * `kExtAudioFileProperty_ClientDataFormat` is set **immediately** after create; writing first
//!   fails with `-66565` (`kExtAudioFileError_InvalidOperationOrder`).
//! * `finish` disposes the file. **Without dispose the file has no `moov` and is unplayable.**
//!   Callers must finish before renaming the `.part` into place.
//! * The bitrate is set on the file's `AudioConverter` **before the first write**, which is
//!   honoured as-is on macOS 26 (measured: the same 3 s tone is 16 kbps-average at a 32 kbps hint
//!   and 66 kbps-average at 128). No `kExtAudioFileProperty_ConverterConfig` re-read is needed at
//!   this point — and that property cannot be used at all here, see `request_bitrate`.
//! * ExtAudioFile does its own sample-rate conversion but **does not downmix** — the client
//!   channel count here is already what we want in the take (see [`super::channels`]).
//!
//! Threading: `write` takes `&mut self` and the type is `Send` but **not** `Sync`, so ownership by
//! the drain worker is what serialises writes; no lock is needed.

use std::ffi::c_void;
use std::path::{Path, PathBuf};
use std::ptr::{self, NonNull};

use objc2_audio_toolbox::{
    AudioConverterRef, AudioConverterSetProperty, AudioFileFlags, ExtAudioFileCreateWithURL,
    ExtAudioFileDispose, ExtAudioFileGetProperty, ExtAudioFileRef, ExtAudioFileSetProperty,
    ExtAudioFileWrite, kAudioConverterEncodeBitRate, kAudioFileM4AType,
    kExtAudioFileProperty_AudioConverter, kExtAudioFileProperty_ClientDataFormat,
};
use objc2_core_foundation::{CFIndex, CFURL};

// CoreAudio format constants that live in `objc2-core-audio-types`, which is not (yet) a direct
// dependency of this crate; see the module report. Layout and values are from CoreAudioBaseTypes.h.
/// `kAudioFormatLinearPCM` — `'lpcm'`.
const FORMAT_LINEAR_PCM: u32 = 0x6c70_636d;
/// `kAudioFormatMPEG4AAC` — `'aac '`.
const FORMAT_MPEG4_AAC: u32 = 0x6161_6320;
/// `kAudioFormatFlagIsFloat`.
const FLAG_IS_FLOAT: u32 = 1 << 0;
/// `kAudioFormatFlagIsPacked`.
const FLAG_IS_PACKED: u32 = 1 << 3;

/// Mirror of CoreAudio's `AudioStreamBasicDescription` (40 bytes, 8-byte aligned).
///
/// Declared here because the binding crate re-exports the *functions* that take it but not the
/// type itself. Passing a pointer to this through [`NonNull::cast`] is layout-identical to the
/// binding's own struct; it is the same C struct, not a reinterpretation of data.
#[repr(C)]
#[derive(Clone, Copy, Debug, Default)]
struct StreamDescription {
    sample_rate: f64,
    format_id: u32,
    format_flags: u32,
    bytes_per_packet: u32,
    frames_per_packet: u32,
    bytes_per_frame: u32,
    channels: u32,
    bits_per_channel: u32,
    reserved: u32,
}

/// Mirror of CoreAudio's `AudioBuffer` / `AudioBufferList` for one packed, interleaved buffer.
#[repr(C)]
struct Buffer {
    number_channels: u32,
    data_bytes_size: u32,
    data: *mut c_void,
}

#[repr(C)]
struct BufferList {
    number_buffers: u32,
    buffers: [Buffer; 1],
}

/// Why the writer could not create, write, or close the file.
#[derive(Debug)]
pub enum AudioError {
    /// The path is not representable as a file URL, or the file could not be removed.
    Io(String),
    /// An AudioToolbox call returned a non-zero `OSStatus`.
    Status {
        operation: &'static str,
        status: i32,
    },
    /// A write needs at least one whole frame; zero frames is always a caller bug.
    EmptyWrite,
    /// The writer was used after `finish`.
    Closed,
}

impl std::fmt::Display for AudioError {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Io(message) => formatter.write_str(message),
            Self::Status { operation, status } => {
                write!(formatter, "{operation} failed with OSStatus {status}")
            }
            Self::EmptyWrite => formatter.write_str("refusing to write zero audio frames"),
            Self::Closed => formatter.write_str("the audio file was already closed"),
        }
    }
}

impl std::error::Error for AudioError {}

/// An `.m4a` file being written. Drop without [`M4aWriter::finish`] is the abort path: the
/// partially written file is deleted, because a file without a `moov` box is unplayable.
pub struct M4aWriter {
    raw: ExtAudioFileRef,
    channels: u16,
    path: PathBuf,
    keep_file: bool,
}

// SAFETY: the raw `ExtAudioFileRef` is only used through `&mut self` (single owner). ExtAudioFile
// is not thread-safe, which is why the type is `Send` and deliberately not `Sync`.
unsafe impl Send for M4aWriter {}

impl M4aWriter {
    /// Create `path` as an AAC-in-`.m4a` file and declare packed `f32` at `rate`/`channels` as the
    /// client format. `kbps` is a hint; the encoder clamps it to the rates it supports.
    pub fn new(path: &Path, rate: f64, channels: u16, kbps: u32) -> Result<Self, AudioError> {
        if channels == 0 {
            return Err(AudioError::Io(
                "an audio file needs at least one channel".to_string(),
            ));
        }
        if !(8_000.0..=192_000.0).contains(&rate) {
            return Err(AudioError::Io(format!(
                "sample rate {rate} Hz is outside 8000..=192000"
            )));
        }

        let url = file_url(path)?;
        let mut file_description = StreamDescription {
            sample_rate: rate,
            format_id: FORMAT_MPEG4_AAC,
            channels: u32::from(channels),
            // Encoder-chosen packet sizes: AAC frames are 1024 samples and the encoder owns the
            // rest of the fields.
            frames_per_packet: 0,
            ..StreamDescription::default()
        };

        let mut raw: ExtAudioFileRef = ptr::null_mut();
        // SAFETY: both pointers are to live stack values of the exact C layout; the URL is a
        // valid CFURL for the lifetime of the call, and the channel layout is left null.
        let status = unsafe {
            ExtAudioFileCreateWithURL(
                &url,
                kAudioFileM4AType,
                NonNull::from(&mut file_description).cast(),
                ptr::null(),
                AudioFileFlags::EraseFile.bits(),
                NonNull::from(&mut raw),
            )
        };
        if status != 0 {
            return Err(AudioError::Status {
                operation: "ExtAudioFileCreateWithURL",
                status,
            });
        }
        if raw.is_null() {
            return Err(AudioError::Io(
                "ExtAudioFileCreateWithURL returned no file".to_string(),
            ));
        }

        let mut writer = Self {
            raw,
            channels,
            path: path.to_path_buf(),
            keep_file: false,
        };
        writer.set_client_format(rate)?;
        writer.request_bitrate(kbps);
        Ok(writer)
    }

    /// The take's channel count, as declared to the encoder.
    pub fn channels(&self) -> u16 {
        self.channels
    }

    /// Where the unfinished file lives.
    pub fn path(&self) -> &Path {
        &self.path
    }

    /// Append interleaved `f32` frames. `pcm.len() / channels` whole frames are written; a
    /// trailing partial frame is ignored. Zero frames is a caller bug, not a no-op.
    pub fn write(&mut self, pcm: &[f32]) -> Result<(), AudioError> {
        if self.raw.is_null() {
            return Err(AudioError::Closed);
        }
        let channels = usize::from(self.channels);
        let frames = pcm.len() / channels;
        if frames == 0 {
            return Err(AudioError::EmptyWrite);
        }
        let Ok(frames) = u32::try_from(frames) else {
            return Err(AudioError::Io(
                "a single write cannot exceed u32::MAX frames".to_string(),
            ));
        };
        let mut list = BufferList {
            number_buffers: 1,
            buffers: [Buffer {
                number_channels: u32::from(self.channels),
                data_bytes_size: frames * u32::from(self.channels) * size_of::<f32>() as u32,
                // SAFETY-of-use: the pointer is only read for the duration of the call below;
                // ExtAudioFileWrite copies into its own converter buffers, it does not retain it.
                data: pcm.as_ptr().cast_mut().cast(),
            }],
        };

        // SAFETY: `list` describes exactly `frames * channels` live `f32`s, and `raw` is a file
        // this struct owns and has not disposed.
        let status =
            unsafe { ExtAudioFileWrite(self.raw, frames, NonNull::from(&mut list).cast()) };
        if status != 0 {
            return Err(AudioError::Status {
                operation: "ExtAudioFileWrite",
                status,
            });
        }
        Ok(())
    }

    /// Dispose the file, which writes the `moov` index and the gapless `iTunSMPB` tag. Call this
    /// **before** moving the `.part` to its final take path. Consumes the writer; a failure leaves
    /// the file for [`Drop`] to delete.
    #[cfg(test)]
    pub fn finish(mut self) -> Result<(), AudioError> {
        self.close()?;
        self.keep_file = true;
        Ok(())
    }

    /// Close the container, preserving its bytes even if disposal reports a write failure.
    pub fn finish_retaining(mut self) -> Result<(), AudioError> {
        self.keep_file = true;
        self.close()
    }

    fn close(&mut self) -> Result<(), AudioError> {
        let raw = std::mem::replace(&mut self.raw, ptr::null_mut());
        if raw.is_null() {
            return Err(AudioError::Closed);
        }
        // SAFETY: `raw` came from ExtAudioFileCreateWithURL and is disposed exactly once — this
        // branch, because the field is now null and Drop checks for that.
        let status = unsafe { ExtAudioFileDispose(raw) };
        if status != 0 {
            return Err(AudioError::Status {
                operation: "ExtAudioFileDispose",
                status,
            });
        }
        Ok(())
    }

    /// Packed, interleaved `f32` at the same rate and channel count as the file.
    fn set_client_format(&mut self, rate: f64) -> Result<(), AudioError> {
        let bytes_per_frame = u32::from(self.channels) * size_of::<f32>() as u32;
        let mut description = StreamDescription {
            sample_rate: rate,
            format_id: FORMAT_LINEAR_PCM,
            format_flags: FLAG_IS_FLOAT | FLAG_IS_PACKED,
            bytes_per_packet: bytes_per_frame,
            frames_per_packet: 1,
            bytes_per_frame,
            channels: u32::from(self.channels),
            bits_per_channel: 32,
            reserved: 0,
        };
        // SAFETY: `description` is a live StreamDescription of the layout AudioToolbox expects,
        // and `raw` is the file created above.
        let status = unsafe {
            ExtAudioFileSetProperty(
                self.raw,
                kExtAudioFileProperty_ClientDataFormat,
                size_of::<StreamDescription>() as u32,
                NonNull::from(&mut description).cast(),
            )
        };
        if status != 0 {
            return Err(AudioError::Status {
                operation: "ExtAudioFileSetProperty(ClientDataFormat)",
                status,
            });
        }
        Ok(())
    }

    /// Best effort, per the measured nudge: set the bitrate on the file's converter, then make
    /// ExtAudioFile re-read the converter configuration. Without the second call the encoder
    /// ignores the first.
    fn request_bitrate(&mut self, kbps: u32) {
        let mut converter: AudioConverterRef = ptr::null_mut();
        let mut size = size_of::<AudioConverterRef>() as u32;
        // SAFETY: `converter`/`size` are live stack values with the sizes the API expects, and
        // `raw` is an open file.
        let status = unsafe {
            ExtAudioFileGetProperty(
                self.raw,
                kExtAudioFileProperty_AudioConverter,
                NonNull::from(&mut size),
                NonNull::from(&mut converter).cast(),
            )
        };
        if status != 0 || converter.is_null() {
            return;
        }
        let mut bits_per_second = kbps.saturating_mul(1_000);
        // Best effort: a converter that refuses this rate keeps its default. SAFETY: the converter
        // belongs to `raw`; the property is a plain u32 bit rate.
        let _ = unsafe {
            AudioConverterSetProperty(
                converter,
                kAudioConverterEncodeBitRate,
                size_of::<u32>() as u32,
                NonNull::from(&mut bits_per_second).cast(),
            )
        };
        // Deliberately no `kExtAudioFileProperty_ConverterConfig` re-read here: on macOS 26 that
        // `ExtAudioFileSetProperty` call crashes inside AudioToolbox for every data pointer tried
        // (null, the value read back, a fresh dictionary). It is not needed either — setting the
        // rate before the first write is honoured, see the module docs.
    }
}

impl Drop for M4aWriter {
    fn drop(&mut self) {
        let raw = std::mem::replace(&mut self.raw, ptr::null_mut());
        if !raw.is_null() {
            // SAFETY: `raw` came from ExtAudioFileCreateWithURL and is still undisposed, so this
            // is its single dispose. The status is irrelevant on the abort path.
            let _ = unsafe { ExtAudioFileDispose(raw) };
        }
        if !self.keep_file {
            // A file without a `moov` box cannot be played, so the abort path removes it rather
            // than leaving a plausible-looking unplayable take behind.
            let _ = std::fs::remove_file(&self.path);
        }
    }
}

/// A `CFURL` for a filesystem path, POSIX style and not a directory.
fn file_url(path: &Path) -> Result<objc2_core_foundation::CFRetained<CFURL>, AudioError> {
    use std::os::unix::ffi::OsStrExt;
    let bytes = path.as_os_str().as_bytes();
    let length: CFIndex = CFIndex::try_from(bytes.len())
        .map_err(|_| AudioError::Io(format!("{}: path is too long", path.display())))?;
    // SAFETY: `bytes` is a valid UTF-8/OS-string buffer that lives for the call; CFURL copies it.
    let url =
        unsafe { CFURL::from_file_system_representation(None, bytes.as_ptr(), length, false) };
    url.ok_or_else(|| AudioError::Io(format!("{}: not a valid file URL", path.display())))
}

#[cfg(test)]
mod tests {
    use std::f64::consts::TAU;
    use std::path::PathBuf;

    use super::{AudioError, M4aWriter};
    use crate::testsupport::TempRoot;

    const RATE: f64 = 48_000.0;

    fn sine(frames: usize, channels: u16) -> Vec<f32> {
        let mut pcm = Vec::with_capacity(frames * usize::from(channels));
        for frame in 0..frames {
            let phase = TAU * 440.0 * (frame as f64 / RATE);
            let value = (phase.sin() as f32) * 0.35;
            for _ in 0..channels {
                pcm.push(value);
            }
        }
        pcm
    }

    fn part_path(root: &TempRoot, name: &str) -> PathBuf {
        root.path().join(name)
    }

    #[test]
    fn finished_file_starts_with_ftyp_and_contains_moov() {
        let root = TempRoot::new("u05-writer");
        let path = part_path(&root, "recording.part");
        let mut writer = match M4aWriter::new(&path, RATE, 1, 64) {
            Ok(writer) => writer,
            Err(error) => panic!("create failed: {error}"),
        };
        let pcm = sine(48_000, 1);
        for chunk in pcm.chunks(4_096) {
            if let Err(error) = writer.write(chunk) {
                panic!("write failed: {error}");
            }
        }
        if let Err(error) = writer.finish() {
            panic!("finish failed: {error}");
        }

        let bytes = std::fs::read(&path).unwrap_or_default();
        assert!(bytes.len() > 1_000, "the file has audio in it");
        assert_eq!(
            &bytes[4..8],
            b"ftyp",
            "an MP4 file starts with the ftyp box"
        );
        assert_eq!(&bytes[8..12], b"M4A ", "the M4A brand is declared");
        assert!(
            bytes.windows(4).any(|window| window == b"moov"),
            "finish() writes the moov index"
        );
        assert!(
            bytes.windows(4).any(|window| window == b"iTun"),
            "the gapless iTunSMPB tag is present"
        );
    }

    #[test]
    fn abort_path_deletes_an_unfinished_file() {
        let root = TempRoot::new("u05-abort");
        let path = part_path(&root, "recording.part");
        {
            let mut writer = match M4aWriter::new(&path, RATE, 1, 64) {
                Ok(writer) => writer,
                Err(error) => panic!("create failed: {error}"),
            };
            if let Err(error) = writer.write(&sine(4_800, 1)) {
                panic!("write failed: {error}");
            }
            assert!(path.is_file(), "the part exists while recording");
            // Dropped without finish: no moov was ever written.
        }
        assert!(
            !path.exists(),
            "an unfinished part is deleted, never left as an unplayable take"
        );
    }

    #[test]
    fn zero_frame_and_empty_writes_are_rejected() {
        let root = TempRoot::new("u05-empty");
        let path = part_path(&root, "recording.part");
        let mut writer = match M4aWriter::new(&path, RATE, 2, 128) {
            Ok(writer) => writer,
            Err(error) => panic!("create failed: {error}"),
        };
        assert!(matches!(writer.write(&[]), Err(AudioError::EmptyWrite)));
        // One sample is half a stereo frame; still nothing to encode.
        assert!(matches!(writer.write(&[0.5]), Err(AudioError::EmptyWrite)));
        assert!(writer.write(&[0.5, -0.5]).is_ok());
    }

    #[test]
    fn channel_count_is_declared_and_used_as_the_stride() {
        let root = TempRoot::new("u05-channels");
        let path = part_path(&root, "recording.part");
        let mut writer = match M4aWriter::new(&path, RATE, 2, 128) {
            Ok(writer) => writer,
            Err(error) => panic!("create failed: {error}"),
        };
        assert_eq!(writer.channels(), 2);
        let pcm = sine(24_000, 2);
        if let Err(error) = writer.write(&pcm) {
            panic!("write failed: {error}");
        }
        if let Err(error) = writer.finish() {
            panic!("finish failed: {error}");
        }
        assert!(path.is_file());
    }

    /// Issue #27: the writer must round-trip real audio. Encode a 1 s 440 Hz tone, decode it with
    /// `rune::AudioClip` (the same decoder `Playback` uses), and measure RMS/peak. A writer that
    /// emits a valid but silent AAC fails here; file-size assertions cannot see that.
    #[test]
    fn tone_survives_encode_and_decode() {
        for channels in [1_u16, 2_u16] {
            let root = TempRoot::new("u05-tone");
            let path = part_path(&root, &format!("tone-{channels}ch.m4a"));
            let mut writer = match M4aWriter::new(&path, RATE, channels, 128) {
                Ok(writer) => writer,
                Err(error) => panic!("create failed: {error}"),
            };
            let pcm = sine(48_000, channels);
            for chunk in pcm.chunks(4_096) {
                if let Err(error) = writer.write(chunk) {
                    panic!("write failed: {error}");
                }
            }
            if let Err(error) = writer.finish() {
                panic!("finish failed: {error}");
            }

            let clip = match rune::AudioClip::from_file(&path) {
                Ok(clip) => clip,
                Err(error) => panic!("decode failed: {error}"),
            };
            let samples = clip.samples();
            let frames = samples.len() / usize::from(channels);
            let sum_squares: f64 = samples.iter().map(|s| f64::from(*s) * f64::from(*s)).sum();
            let rms = (sum_squares / samples.len().max(1) as f64).sqrt();
            let peak = samples.iter().fold(0.0_f32, |max, s| max.max(s.abs()));
            assert_eq!(clip.channels(), channels, "decoded channel count survives");
            assert!(frames > 40_000, "decode produced frames, got {frames}");
            assert!(
                rms > 0.05,
                "{channels}ch tone decoded silent: rms={rms:.6} peak={peak:.6}"
            );
            assert!(peak > 0.1, "{channels}ch tone peak={peak:.6}");
        }
    }

    #[test]
    fn invalid_create_arguments_are_reported() {
        let root = TempRoot::new("u05-args");
        let path = part_path(&root, "recording.part");
        assert!(M4aWriter::new(&path, RATE, 0, 64).is_err());
        assert!(M4aWriter::new(&path, 1_000.0, 1, 64).is_err());
        assert!(!path.exists(), "a refused writer creates no file");
    }

    /// The payload length of the `mdat` box, so encoder differences are not hidden by the ~60 KB
    /// `free` box ExtAudioFile reserves at create time.
    fn mdat_bytes(file: &[u8]) -> u64 {
        let mut offset = 0_usize;
        while offset + 8 <= file.len() {
            let size = u32::from_be_bytes([
                file[offset],
                file[offset + 1],
                file[offset + 2],
                file[offset + 3],
            ]) as usize;
            let kind = &file[offset + 4..offset + 8];
            if kind == b"mdat" {
                return (size.saturating_sub(8)) as u64;
            }
            if size < 8 {
                break;
            }
            offset += size;
        }
        0
    }

    /// The bitrate hint reaches the encoder. Same PCM, four times the target rate, so the encoded
    /// audio must be substantially larger; a regression in `request_bitrate` would make them equal.
    #[test]
    fn bitrate_hint_reaches_the_encoder() {
        let root = TempRoot::new("u05-bitrate");
        let pcm = sine(96_000, 1);
        let mut sizes = Vec::new();
        for kbps in [32_u32, 128] {
            let path = part_path(&root, &format!("take-{kbps}.m4a"));
            let mut writer = match M4aWriter::new(&path, RATE, 1, kbps) {
                Ok(writer) => writer,
                Err(error) => panic!("create failed: {error}"),
            };
            if let Err(error) = writer.write(&pcm) {
                panic!("write failed: {error}");
            }
            if let Err(error) = writer.finish() {
                panic!("finish failed: {error}");
            }
            let bytes = std::fs::read(&path).unwrap_or_default();
            sizes.push(mdat_bytes(&bytes));
        }
        assert!(sizes[0] > 0 && sizes[1] > 0, "both files carry audio");
        assert!(
            sizes[1] > sizes[0] * 2,
            "128 kbps ({}) should dwarf 32 kbps ({})",
            sizes[1],
            sizes[0]
        );
    }
}
