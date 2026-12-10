//! Take trim bounds and effective duration.

use super::document::Take;

/// The shortest audible trim window.
pub const MIN_TRIM_DURATION: f64 = 0.1;

/// Clamp both handles to the file, then enforce `MIN_TRIM_DURATION`.
///
/// An inverted/collapsed range backs the **start** handle off first; the end is only widened
/// when the start is already at zero (`TrimRules.normalized`).
pub fn clamp_trim(start: f64, end: f64, duration: f64) -> (f64, f64) {
    let duration = duration.max(0.0);
    let mut start = start.clamp(0.0, duration);
    let mut end = if end > 0.0 {
        end.clamp(0.0, duration)
    } else {
        duration
    };

    if end - start < MIN_TRIM_DURATION {
        start = (end - MIN_TRIM_DURATION).min(start).max(0.0);
        if end - start < MIN_TRIM_DURATION {
            end = (start + MIN_TRIM_DURATION).min(duration);
        }
    }
    (start, end)
}

/// End of the audible region: the trim end, or the whole file when `trim_end <= 0`.
pub fn playback_end(take: &Take) -> f64 {
    if take.trim_end > 0.0 {
        take.trim_end
    } else {
        take.duration
    }
}

/// `max(0, playback_end - trim_start)`.
pub fn effective_duration(take: &Take) -> f64 {
    (playback_end(take) - take.trim_start).max(0.0)
}

impl Take {
    pub fn playback_end(&self) -> f64 {
        playback_end(self)
    }

    pub fn effective_duration(&self) -> f64 {
        effective_duration(self)
    }
}
