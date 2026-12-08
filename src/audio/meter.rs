//! Meter ballistics and level normalisation. U04 owns the numbers.
//!
//! The shipped Swift console computed the level itself (`MeterDSP.rms` → dB → 0…1 with a fast
//! attack and a slow release). Rune's `Recorder` already publishes a smoothed level
//! (`Recorder::level`, `Recorder::live_level`) and the capture backend binds that directly, so
//! this type is the *fallback* for a backend that only has raw RMS blocks (the native bridge in
//! U05) and the one place the shipped numbers live.
//!
//! The display contract, unchanged from the Swift app:
//!
//! * RMS → `20·log10(max(rms, 1e-4))` dBFS
//! * −60…0 dBFS → 0…1
//! * a rise uses `0.3·old + 0.7·new`; a fall uses `0.9·old + 0.1·new`
//! * blocks are analysed every 30 ms and published at most 20 Hz.

use std::time::Duration;

use rune::Live;

/// The level that reads as 0 on the bar.
pub const FLOOR_DB: f32 = -60.0;
/// The RMS floor Swift used before taking the logarithm.
pub const RMS_FLOOR: f64 = 1e-4;
/// Analysis cadence for raw sample blocks.
pub const ANALYSIS_INTERVAL: Duration = Duration::from_millis(30);
/// Publication cadence, so a view does not commit per audio callback.
pub const PUBLISH_INTERVAL: Duration = Duration::from_millis(50);

/// Weight of the new reading when the level is rising.
pub const ATTACK_NEW: f32 = 0.7;
/// Weight of the old level when the level is rising (`0.3·old`).
pub const ATTACK_OLD: f32 = 0.3;
/// Weight of the old level when the level is falling.
pub const RELEASE_OLD: f32 = 0.9;
/// Weight of the new reading when the level is falling (`0.1·new`).
pub const RELEASE_NEW: f32 = 0.1;

/// dBFS for an RMS amplitude, with the shipped floor so `log10(0)` never happens.
pub fn db_from_rms(rms: f64) -> f32 {
    (20.0 * rms.max(RMS_FLOOR).log10()) as f32
}

/// −60…0 dBFS as a 0…1 bar height.
pub fn normalize(db: f32) -> f32 {
    ((db - FLOOR_DB) / -FLOOR_DB).clamp(0.0, 1.0)
}

/// The smoothed 0…1 level, plus a `Live` handle for a view.
///
/// Default is silent. Feed it with [`Self::push_rms`] (raw block RMS) or [`Self::push_db`] (an
/// already-measured level); the value is published on every push, so a caller throttles to
/// [`ANALYSIS_INTERVAL`]/[`PUBLISH_INTERVAL`] rather than this type guessing.
pub struct Meter {
    level: f32,
    live: Live<f32>,
}

impl Default for Meter {
    fn default() -> Self {
        Self {
            level: 0.0,
            live: Live::new(0.0),
        }
    }
}

impl Meter {
    /// Fold one RMS reading in and return the smoothed level.
    pub fn push_rms(&mut self, rms: f64) -> f32 {
        self.push_db(db_from_rms(rms))
    }

    /// Fold one dBFS reading in and return the smoothed level.
    pub fn push_db(&mut self, db: f32) -> f32 {
        let target = normalize(db);
        self.level = if target > self.level {
            ATTACK_OLD * self.level + ATTACK_NEW * target
        } else {
            RELEASE_OLD * self.level + RELEASE_NEW * target
        };
        self.live.set(self.level);
        self.level
    }

    /// The current bar height.
    pub fn level(&self) -> f32 {
        self.level
    }

    /// Bind this meter to a level bar (`live_h_frac`/`live_w_frac`).
    pub fn live(&self) -> Live<f32> {
        self.live.clone()
    }

    /// Silence, without touching the `Live` identity.
    pub fn reset(&mut self) {
        self.level = 0.0;
        self.live.set(0.0);
    }
}

#[cfg(test)]
mod tests {
    use super::{Meter, db_from_rms, normalize};

    #[test]
    fn meter_uses_the_shipped_ballistics() {
        assert!((normalize(-60.0) - 0.0).abs() < f32::EPSILON);
        assert!((normalize(0.0) - 1.0).abs() < f32::EPSILON);
        assert!((normalize(-30.0) - 0.5).abs() < 1e-6);

        // RMS 1.0 is 0 dBFS; RMS 0.5 is about -6 dBFS.
        assert!(
            db_from_rms(0.0).is_finite(),
            "silence floors instead of -inf"
        );
        assert!((db_from_rms(1.0) - 0.0).abs() < 1e-6);
        assert!((db_from_rms(0.5) + 6.020_6).abs() < 0.001);

        let mut meter = Meter::default();
        // A jump to full scale is 70 % of the way after one block.
        let level = meter.push_rms(1.0);
        assert!((level - 0.7).abs() < 1e-6);
        assert!((meter.live().get() - 0.7).abs() < 1e-6);
        // A fall keeps 90 % of the old value plus 10 % of the new (here 0).
        let level = meter.push_rms(0.0);
        assert!((level - 0.63).abs() < 1e-6);
        meter.reset();
        assert_eq!(meter.level(), 0.0);
        assert_eq!(meter.live().get(), 0.0);
    }
}
