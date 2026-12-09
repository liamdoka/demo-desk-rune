//! The console's click: one bar of synthesised accents, looped through an [`AudioOutput`].
//!
//! The shipped Swift app used `AVAudioEngine` with a 35 ms click and a hard-coded four beats per
//! bar. This port keeps the timbre and envelope and reads the bar length from the song's
//! `time_signature` (deliberate fix #3): `3/4` is three accents per bar.
//!
//! The generator is pure and tested; the player is a small worker thread refilling a push-mode
//! output from the device clock. It never runs in `view`.

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use rune::{AudioOutput, AudioOutputSpec, SampleFormat};

/// The click length (35 ms) and the two tones from the shipped metronome.
pub const CLICK_SECONDS: f64 = 0.035;
pub const ACCENT_HZ: f64 = 1_760.0;
pub const BEAT_HZ: f64 = 1_180.0;
pub const ACCENT_GAIN: f64 = 0.85;
pub const BEAT_GAIN: f64 = 0.55;
/// The envelope: `exp(-9x)` over the click.
pub const DECAY: f64 = 9.0;
/// The output rate; mono so the click never doubles the stereo take.
pub const RATE: u32 = 44_100;

/// Beats per bar from a `"4/4"`, `"3/4"`, `"6/8"` string: the numerator, clamped to 1…=12.
///
/// A missing or malformed signature falls back to the shipped four, never to a panic.
pub fn beats_per_bar(time_signature: Option<&str>) -> usize {
    time_signature
        .and_then(|value| value.split('/').next())
        .and_then(|numerator| numerator.trim().parse::<usize>().ok())
        .filter(|beats| (1..=12).contains(beats))
        .unwrap_or(4)
}

/// Sample offsets of each beat in one bar at `bpm` / `beats`.
///
/// The bar is `beats * 60 / bpm` seconds long; the offsets are exact beat starts, so a test can
/// count accents without spectral analysis.
pub fn beat_offsets(bpm: u16, beats: usize, rate: u32) -> Vec<usize> {
    let bpm = u32::from(bpm.max(1));
    let beats = beats.max(1);
    let rate = rate.max(1);
    (0..beats)
        .map(|beat| (beat as f64 * 60.0 / f64::from(bpm) * f64::from(rate)).round() as usize)
        .collect()
}

/// One bar of mono click audio. Beat one is the 0.85 accent at 1 760 Hz; every other beat is the
/// 0.55 click at 1 180 Hz, each with the `exp(-9x)` envelope.
pub fn click_bar(bpm: u16, beats: usize, rate: u32) -> Vec<f32> {
    let rate = rate.max(1);
    let beat_frames = (60.0 / f64::from(u32::from(bpm.max(1))) * f64::from(rate)).round() as usize;
    let total = beat_frames.saturating_mul(beats.max(1));
    let mut samples = vec![0.0_f32; total];
    let click_frames = ((CLICK_SECONDS * f64::from(rate)).round() as usize).max(1);
    for (beat, offset) in beat_offsets(bpm, beats, rate).into_iter().enumerate() {
        let (hz, gain) = if beat == 0 {
            (ACCENT_HZ, ACCENT_GAIN)
        } else {
            (BEAT_HZ, BEAT_GAIN)
        };
        for index in 0..click_frames {
            let Some(slot) = samples.get_mut(offset + index) else {
                break;
            };
            let t = index as f64 / f64::from(rate);
            let x = index as f64 / click_frames as f64;
            let envelope = (-DECAY * x).exp();
            let value = gain * envelope * (std::f64::consts::TAU * hz * t).sin();
            // Two clicks never overlap (the shortest beat is 250 ms at 240 BPM), so assignment
            // is enough; `+=` keeps it correct if a future tempo allows overlap.
            *slot += value as f32;
        }
    }
    samples
}

/// One looping click stream.
#[derive(Default)]
pub struct Metronome {
    stop: Option<Arc<AtomicBool>>,
    /// Test hook (`#46`): when set, `start` fails with this message instead of opening an
    /// output, so the switch rollback can be exercised headlessly. The headless output
    /// always opens, so a real failure cannot be provoked in a test any other way.
    #[cfg(test)]
    fail_start_with: Option<String>,
}

impl Metronome {
    pub fn is_running(&self) -> bool {
        self.stop.is_some()
    }

    /// Make every subsequent `start` fail with `message` (tests only, see the field).
    #[cfg(test)]
    pub fn fail_starts_with(&mut self, message: impl Into<String>) {
        self.fail_start_with = Some(message.into());
    }

    /// Start (or restart) the click. A second call replaces the running stream so a BPM or
    /// signature change takes effect on the next bar.
    pub fn start(&mut self, bpm: u16, beats: usize) -> Result<(), String> {
        self.stop();
        #[cfg(test)]
        if let Some(message) = &self.fail_start_with {
            return Err(message.clone());
        }
        let bpm = bpm.clamp(40, 240);
        let beats = beats.max(1);
        let spec = AudioOutputSpec::new(SampleFormat::F32, RATE, 1)
            .app_name("Demo Desk")
            .stream_name("Click")
            .buffer_duration(Duration::from_millis(2_500));
        let output = AudioOutput::open(spec).map_err(|error| error.to_string())?;
        output.play();
        let stop = Arc::new(AtomicBool::new(false));
        let worker_stop = stop.clone();
        std::thread::Builder::new()
            .name("demo-desk-click".to_string())
            .spawn(move || {
                let bar = click_bar(bpm, beats, output.sample_rate());
                while !worker_stop.load(Ordering::Relaxed) {
                    if output.free_frames() >= bar.len() {
                        // A full or draining output simply retries on the next tick; dropping a
                        // bar would break the pulse, so this thread owns the timing.
                        let _ = output.push_f32(&bar);
                    }
                    std::thread::sleep(Duration::from_millis(4));
                }
                output.pause();
                output.flush();
            })
            .map_err(|error| error.to_string())?;
        self.stop = Some(stop);
        Ok(())
    }

    /// Signal the worker to silence the click and release the output on its next tick.
    pub fn stop(&mut self) {
        if let Some(stop) = self.stop.take() {
            stop.store(true, Ordering::Relaxed);
        }
    }
}

impl Drop for Metronome {
    fn drop(&mut self) {
        self.stop();
    }
}

#[cfg(test)]
mod tests {
    use super::{ACCENT_GAIN, BEAT_GAIN, beat_offsets, beats_per_bar, click_bar};

    #[test]
    fn metronome_uses_time_signature() {
        // The shipped app hard-coded four; the port reads the numerator (deliberate fix #3).
        assert_eq!(beats_per_bar(Some("3/4")), 3);
        assert_eq!(beats_per_bar(Some("4/4")), 4);
        assert_eq!(beats_per_bar(Some("6/8")), 6);
        assert_eq!(beats_per_bar(Some("12/8")), 12);
        assert_eq!(beats_per_bar(Some("2/4")), 2);
        // Missing/garbage keeps the shipped four rather than panicking.
        assert_eq!(beats_per_bar(None), 4);
        assert_eq!(beats_per_bar(Some("waltz")), 4);
        assert_eq!(beats_per_bar(Some("0/4")), 4);

        let rate = 8_000;
        let offsets = beat_offsets(120, beats_per_bar(Some("3/4")), rate);
        assert_eq!(offsets.len(), 3, "3/4 produces three accents per bar");

        let bar = click_bar(120, 3, rate);
        let beat_frames = (60.0 / 120.0 * f64::from(rate)).round() as usize;
        assert_eq!(bar.len(), beat_frames * 3, "the bar is three beats long");

        // Each beat has a click; beat one is the louder 1 760 Hz accent.
        let peak = |offset: usize| {
            bar[offset..(offset + (0.035 * f64::from(rate)) as usize).min(bar.len())]
                .iter()
                .copied()
                .fold(0.0_f32, f32::max)
        };
        let accents: Vec<f32> = offsets.iter().map(|offset| peak(*offset)).collect();
        assert!(accents.iter().all(|value| *value > 0.05), "{accents:?}");
        assert!(
            accents[0] > accents[1] + 0.1,
            "the first beat accents: {accents:?}"
        );
        assert!(
            (accents[0] - ACCENT_GAIN as f32).abs() < 0.2,
            "accent gain {ACCENT_GAIN}"
        );
        assert!(
            (accents[1] - BEAT_GAIN as f32).abs() < 0.2,
            "beat gain {BEAT_GAIN}"
        );
    }
}
