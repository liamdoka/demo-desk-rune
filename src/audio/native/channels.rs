//! Channel selection: turn the device's native interleaved `f32` PCM into the take's layout.
//!
//! Pure functions, no OS calls, so the four modes are testable without a microphone. The device is
//! always opened at its **native** channel count (see `research/08-native-capture-bridge.md`
//! §1.1): asking AudioQueue for one channel makes it downmix before we see samples, which makes
//! Left/Right impossible and the "never clips" mix law someone else's.
//!
//! ```ignore
//! let stereo = [0.5, -0.5, 0.25, -0.25];
//! let mut out = Vec::new();
//! extract_into(ChannelMode::Left, &stereo, 2, &mut out)?;
//! assert_eq!(out, [0.5, 0.25]);
//! ```

use crate::audio::capture::ChannelMode;

/// Why a mode cannot be honoured on this device.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LayoutError {
    /// Left/Right need a second channel; a mono device has nothing to pick.
    TooFewChannels {
        mode: ChannelMode,
        device_channels: u16,
    },
    /// A zero channel count can only come from a misconfigured stream.
    NoChannels,
}

impl std::fmt::Display for LayoutError {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::TooFewChannels {
                mode,
                device_channels,
            } => write!(
                formatter,
                "the {mode} channel mode needs a stereo input, but the device has {device_channels} \
                 channel{}",
                if *device_channels == 1 { "" } else { "s" }
            ),
            Self::NoChannels => formatter.write_str("the audio input reported no channels"),
        }
    }
}

impl std::error::Error for LayoutError {}

/// The take's channel count for `mode`: the only place that decision lives.
///
/// Selection modes write mono; `Stereo` writes two channels whether or not the device has two
/// (a mono device is duplicated so the take's layout matches the mode's promise).
pub fn out_channels(mode: ChannelMode) -> u16 {
    match mode {
        ChannelMode::Stereo => 2,
        ChannelMode::Mix | ChannelMode::Left | ChannelMode::Right => 1,
    }
}

/// Reject a mode the device cannot support **before** a file is created.
pub fn validate(mode: ChannelMode, device_channels: u16) -> Result<(), LayoutError> {
    match (mode, device_channels) {
        (_, 0) => Err(LayoutError::NoChannels),
        (ChannelMode::Left | ChannelMode::Right, 1) => Err(LayoutError::TooFewChannels {
            mode,
            device_channels,
        }),
        _ => Ok(()),
    }
}

/// Extract `mode` from `pcm` (interleaved, `device_channels` per frame) into `out`.
///
/// `out` is cleared first. A trailing partial frame is ignored: it cannot be written to AAC
/// anyway. `Mix` averages every channel and clamps to `-1..=1`, so it cannot clip no matter what
/// a device sends.
pub fn extract_into(
    mode: ChannelMode,
    pcm: &[f32],
    device_channels: u16,
    out: &mut Vec<f32>,
) -> Result<(), LayoutError> {
    out.clear();
    validate(mode, device_channels)?;
    let channels = usize::from(device_channels);
    let frames = pcm.len() / channels;
    out.reserve(frames * usize::from(out_channels(mode)));

    match mode {
        ChannelMode::Stereo => {
            for frame in 0..frames {
                let start = frame * channels;
                // A mono device has one sample per frame; duplicate it so the writer's declared
                // two-channel layout stays honest instead of writing half a frame.
                let left = pcm[start];
                let right = if channels > 1 { pcm[start + 1] } else { left };
                out.push(left);
                out.push(right);
            }
        }
        ChannelMode::Left => {
            for frame in 0..frames {
                out.push(pcm[frame * channels]);
            }
        }
        ChannelMode::Right => {
            for frame in 0..frames {
                out.push(pcm[frame * channels + 1]);
            }
        }
        ChannelMode::Mix => {
            let divisor = channels as f32;
            for frame in 0..frames {
                let start = frame * channels;
                let sum: f32 = pcm[start..start + channels].iter().copied().sum();
                out.push((sum / divisor).clamp(-1.0, 1.0));
            }
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::{LayoutError, extract_into, out_channels, validate};
    use crate::audio::capture::ChannelMode;

    /// Six frames of six channels: channel `c` carries `(c + 1) / 10` on frame 0, the reverse
    /// pattern scaled down on frame 1, and silence afterwards, so a wrong stride is obvious
    /// rather than plausible.
    fn six_channel() -> Vec<f32> {
        let mut pcm = Vec::new();
        for frame in 0..6 {
            for channel in 0..6 {
                let value = match frame {
                    0 => (channel as f32 + 1.0) / 10.0,
                    1 => (6.0 - channel as f32) / 100.0,
                    _ => 0.0,
                };
                pcm.push(value);
            }
        }
        pcm
    }

    #[test]
    fn out_channels_matches_the_product_modes() {
        assert_eq!(out_channels(ChannelMode::Stereo), 2);
        assert_eq!(out_channels(ChannelMode::Mix), 1);
        assert_eq!(out_channels(ChannelMode::Left), 1);
        assert_eq!(out_channels(ChannelMode::Right), 1);
    }

    #[test]
    fn mono_device_duplicates_for_stereo_and_mixes_unchanged() {
        let mono = [0.5, -0.25, 1.0];
        let mut out = Vec::new();
        extract_into(ChannelMode::Stereo, &mono, 1, &mut out).ok();
        assert_eq!(out, [0.5, 0.5, -0.25, -0.25, 1.0, 1.0]);

        extract_into(ChannelMode::Mix, &mono, 1, &mut out).ok();
        assert_eq!(out, mono);
    }

    #[test]
    fn left_and_right_pick_single_channels() {
        let stereo = [0.5, -0.5, 0.25, -0.25, 0.125, -0.125];
        let mut out = Vec::new();
        extract_into(ChannelMode::Left, &stereo, 2, &mut out).ok();
        assert_eq!(out, [0.5, 0.25, 0.125]);
        extract_into(ChannelMode::Right, &stereo, 2, &mut out).ok();
        assert_eq!(out, [-0.5, -0.25, -0.125]);
    }

    #[test]
    fn stereo_passes_pairs_through_at_two_and_six_channels() {
        let stereo = [0.5, -0.5, 0.25, -0.25];
        let mut out = Vec::new();
        extract_into(ChannelMode::Stereo, &stereo, 2, &mut out).ok();
        assert_eq!(out, stereo);

        let pcm = six_channel();
        extract_into(ChannelMode::Stereo, &pcm, 6, &mut out).ok();
        // First two channels of every frame, never channels 2..6.
        assert_eq!(out.len(), (pcm.len() / 6) * 2);
        assert_eq!(&out[..6], [0.1, 0.2, 0.06, 0.05, 0.0, 0.0]);
    }

    #[test]
    fn six_channel_stride_is_respected_for_selection_and_mix() {
        let pcm = six_channel();
        let mut out = Vec::new();
        extract_into(ChannelMode::Left, &pcm, 6, &mut out).ok();
        assert_eq!(&out[..2], [0.1, 0.06]);
        extract_into(ChannelMode::Right, &pcm, 6, &mut out).ok();
        assert_eq!(&out[..2], [0.2, 0.05]);
        extract_into(ChannelMode::Mix, &pcm, 6, &mut out).ok();
        let first: f32 = [0.1, 0.2, 0.3, 0.4, 0.5, 0.6].iter().sum::<f32>() / 6.0;
        assert!((out[0] - first).abs() < 1e-6);
    }

    #[test]
    fn mix_never_clips_even_when_every_channel_is_hot() {
        let pcm = vec![1.0_f32; 6 * 16];
        let mut out = Vec::new();
        extract_into(ChannelMode::Mix, &pcm, 6, &mut out).ok();
        assert_eq!(out.len(), 16);
        assert!(out.iter().all(|value| value.abs() <= 1.0));

        let alternating: Vec<f32> = (0..6 * 16)
            .map(|index| if index % 2 == 0 { 1.0 } else { -1.0 })
            .collect();
        extract_into(ChannelMode::Mix, &alternating, 6, &mut out).ok();
        assert!(out.iter().all(|value| value.abs() <= 1.0));
    }

    #[test]
    fn out_of_range_input_is_clamped_by_the_mix() {
        let pcm = [3.0_f32, 3.0, 3.0];
        let mut out = Vec::new();
        extract_into(ChannelMode::Mix, &pcm, 3, &mut out).ok();
        assert_eq!(out, [1.0]);
    }

    #[test]
    fn mono_device_refuses_left_and_right() {
        for mode in [ChannelMode::Left, ChannelMode::Right] {
            assert_eq!(
                validate(mode, 1),
                Err(LayoutError::TooFewChannels {
                    mode,
                    device_channels: 1
                })
            );
            let mut out = vec![9.0];
            assert!(extract_into(mode, &[0.5], 1, &mut out).is_err());
            assert!(out.is_empty(), "a refused extraction writes nothing");
        }
        assert!(validate(ChannelMode::Stereo, 1).is_ok());
        assert!(validate(ChannelMode::Mix, 1).is_ok());
        assert_eq!(validate(ChannelMode::Mix, 0), Err(LayoutError::NoChannels));
    }

    #[test]
    fn partial_frames_are_dropped_not_written() {
        let mut out = Vec::new();
        // Five samples across two channels: two whole frames, one stray sample.
        extract_into(ChannelMode::Stereo, &[0.1, 0.2, 0.3, 0.4, 0.9], 2, &mut out).ok();
        assert_eq!(out, [0.1, 0.2, 0.3, 0.4]);
        extract_into(ChannelMode::Mix, &[0.1, 0.2, 0.3, 0.4, 0.9], 2, &mut out).ok();
        assert_eq!(out.len(), 2);
        // A buffer shorter than one frame produces nothing at all.
        extract_into(ChannelMode::Stereo, &[0.5], 2, &mut out).ok();
        assert!(out.is_empty());
    }

    #[test]
    fn error_text_names_the_device_channel_count() {
        let error = LayoutError::TooFewChannels {
            mode: ChannelMode::Right,
            device_channels: 1,
        };
        let text = error.to_string();
        assert!(text.contains("right"), "{text}");
        assert!(text.contains("1 channel"), "{text}");
    }
}
