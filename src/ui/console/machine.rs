//! The capture console's explicit state machine: `Armed → Starting → Recording → Finishing → Review`.
//!
//! [`step`] is pure. It owns every legal transition and returns the [`Effect`]s the handler layer
//! applies (permission, the backend, the document, playback, the metronome). Results carry the
//! attempt that produced them, so a late `Started`/`Stopped`/`Failed` from a superseded attempt is
//! discarded instead of clobbering newer state (engineering standard 14).
//!
//! Two consequences are deliberate:
//!
//! * `Armed` can only reach `Review` through `Starting → Recording → Finishing`; there is no
//!   shortcut and no event that jumps a state.
//! * `Review` holds the take row's identity plus a *draft* trim. A review of a take that has
//!   just been recorded is marked `fresh`: Done commits the draft to its own row (hidden from
//!   the list until then) instead of versioning it. Nothing here touches the song or the disk;
//!   the effects name the edit and [`super::apply`] performs it.

use rune::MicPermission;

use crate::app::{AppError, ErrorKind};
use crate::audio::capture::{CaptureError, CapturedFile, WriteFailure};
use crate::domain::{SectionId, SongId, TakeId};

/// Everything one recording attempt needs, computed by the handler from the open song + clock.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TakePlan {
    pub song: SongId,
    /// The section the take is anchored to, or `None` for an entire-song take.
    pub section: Option<SectionId>,
    /// The section title copied onto the take (`section_snapshot`): the section's title, or
    /// `ENTIRE_SONG` for an entire-song take.
    pub section_title: String,
    /// Song-wide take number (`max + 1`).
    pub number: u16,
    /// Final take path relative to the song folder (`Takes/Take_3_….m4a`).
    pub file: String,
    /// RFC3339 creation stamp for the row.
    pub created_at: String,
}

/// The review draft for one take row.
#[derive(Clone, Debug, PartialEq)]
pub struct Review {
    pub take_id: TakeId,
    pub draft_start: f64,
    pub draft_end: f64,
    /// The row's trim when review opened (and after a save), used by Revert.
    pub original_start: f64,
    pub original_end: f64,
    /// True once the draft has been written as a new version; the next draft change clears it.
    pub saved_version: bool,
    /// Measured audio length, the upper bound of the trim.
    pub duration: f64,
    /// 160 normalised bars for the trim card.
    pub peaks: Vec<f32>,
    /// The row's audio file is gone. Review shows recovery (Locate / Delete) instead of the trim
    /// card, and Save as Take is blocked: there is no file to version.
    pub missing: bool,
    /// The take was just recorded and is being reviewed for the first time: Done commits the
    /// draft trim to the row itself (no Save as Take version), Try again discards it, and the
    /// row stays hidden from the takes list until Done reveals it.
    pub fresh: bool,
}

impl Review {
    pub fn new(take_id: TakeId, start: f64, end: f64, duration: f64, peaks: Vec<f32>) -> Self {
        let (start, end) = crate::domain::clamp_trim(start, end, duration);
        Self {
            take_id,
            draft_start: start,
            draft_end: end,
            original_start: start,
            original_end: end,
            saved_version: false,
            duration,
            peaks,
            missing: false,
            fresh: false,
        }
    }

    /// A first review of a take that has just been recorded (see [`Review::fresh`]).
    pub fn fresh(take_id: TakeId, start: f64, end: f64, duration: f64, peaks: Vec<f32>) -> Self {
        let mut review = Self::new(take_id, start, end, duration, peaks);
        review.fresh = true;
        review
    }

    /// A review whose audio file is gone. The trim values are retained so the recovery surface can
    /// still name the row, but nothing here can version a file that does not exist.
    pub fn missing(take_id: TakeId, start: f64, end: f64, duration: f64) -> Self {
        let mut review = Self::new(take_id, start, end, duration, Vec::new());
        review.missing = true;
        review
    }

    /// The buttons stay disabled inside the 0.01 s tolerance (a drag that returns to its start is
    /// not a change).
    pub fn changed(&self) -> bool {
        (self.draft_start - self.original_start).abs() > 0.01
            || (self.draft_end - self.original_end).abs() > 0.01
    }

    /// Audible length of the draft.
    pub fn draft_duration(&self) -> f64 {
        (self.draft_end - self.draft_start).max(0.0)
    }
}

pub(super) const COUNTDOWN_SECONDS: u8 = 3;

#[derive(Clone, Debug, PartialEq)]
pub enum StartStage {
    Permission,
    Countdown { deadline: Option<f64>, seconds: u8 },
    Backend,
}

/// Where capture is. `Failed` keeps the cause so the view can choose its callout.
#[derive(Clone, Debug, Default, PartialEq)]
pub enum Capture {
    #[default]
    Armed,
    Starting {
        attempt: u64,
        plan: TakePlan,
        stage: StartStage,
    },
    Recording {
        attempt: u64,
        /// Wall-clock start, for a backend that cannot report elapsed yet. The recorder's own
        /// `elapsed()` wins whenever it is available.
        started: f64,
        take_number: u16,
        /// The plan's section anchor: `None` records the entire song.
        target: Option<SectionId>,
        plan: TakePlan,
    },
    Finishing {
        attempt: u64,
        plan: TakePlan,
    },
    Review(Review),
    Failed {
        error: AppError,
        /// `Interrupted` is a warning (a cable moved; prior takes are safe), not a danger.
        interrupted: bool,
    },
}

impl Capture {
    pub fn is_recording(&self) -> bool {
        matches!(self, Self::Recording { .. })
    }

    pub fn countdown_seconds(&self) -> Option<u8> {
        match self {
            Self::Starting {
                stage: StartStage::Countdown { seconds, .. },
                ..
            } => Some(*seconds),
            _ => None,
        }
    }

    /// Whether the window is owned by an in-flight take and Focus Mode must be refused.
    pub fn is_busy(&self) -> bool {
        self.countdown_seconds().is_some()
            || matches!(self, Self::Recording { .. } | Self::Finishing { .. })
    }

    pub fn review(&self) -> Option<&Review> {
        match self {
            Self::Review(review) => Some(review),
            _ => None,
        }
    }

    pub(crate) fn attempt(&self) -> Option<u64> {
        match self {
            Self::Starting { attempt, .. }
            | Self::Recording { attempt, .. }
            | Self::Finishing { attempt, .. } => Some(*attempt),
            _ => None,
        }
    }
}

/// Inputs. Result events repeat the attempt they belong to.
#[derive(Clone, Debug, PartialEq)]
pub enum Event {
    /// Record key in `Armed`/`Review`/`Failed`; the handler builds the plan (song, number, file).
    RecordPressed {
        attempt: u64,
        plan: TakePlan,
    },
    /// Record key in `Recording` (the same key becomes stop).
    StopPressed,
    /// Record key in `Starting`/`Finishing` dismisses the pending attempt.
    CancelPressed,
    Permission {
        attempt: u64,
        permission: MicPermission,
        countdown: bool,
    },
    CountdownElapsed {
        attempt: u64,
    },
    Started {
        attempt: u64,
    },
    Stopped {
        attempt: u64,
        take_id: TakeId,
        captured: CapturedFile,
    },
    Failed {
        attempt: u64,
        error: AppError,
        interrupted: bool,
    },
    WriterFailed {
        attempt: u64,
        error: AppError,
    },
    TrimChanged {
        start: f64,
        end: f64,
    },
    SaveVersion {
        new_id: TakeId,
    },
    Revert,
    /// A take row was clicked: open its review draft.
    OpenReview {
        take_id: TakeId,
        start: f64,
        end: f64,
        duration: f64,
        peaks: Vec<f32>,
        /// The store still has the row but its audio file is missing.
        missing: bool,
    },
    CloseReview,
    /// Dismiss the inline failure callout.
    DismissFailed,
}

/// What the handler layer must perform. Effects carry data, never borrowed state.
#[derive(Clone, Debug, PartialEq)]
pub enum Effect {
    /// A take is about to start; never audition over it.
    PausePlayback,
    /// Ask for permission (or read the already-granted answer) and feed back a `Permission`.
    CheckPermission {
        attempt: u64,
    },
    ShowCountdown,
    StartCapture {
        attempt: u64,
    },
    StopCapture {
        attempt: u64,
    },
    RecoverCapture {
        attempt: u64,
    },
    CancelCapture,
    /// Insert the finished take row into the song.
    InsertTake {
        take_id: TakeId,
        plan: TakePlan,
        captured: CapturedFile,
    },
    /// Duplicate `from` with the review draft as a new version sharing the file.
    SaveVersion {
        from: TakeId,
        new_id: TakeId,
        start: f64,
        end: f64,
    },
    /// Commit a fresh review's draft trim to the just-recorded row itself (Done).
    CommitTrim {
        take_id: TakeId,
        start: f64,
        end: f64,
    },
    SelectTake(Option<TakeId>),
    /// Queue the edited document for autosave.
    DocumentChanged,
}

/// The one pure transition function.
pub fn step(state: &mut Capture, event: Event) -> Vec<Effect> {
    match (state.clone(), event) {
        (
            Capture::Armed | Capture::Review(_) | Capture::Failed { .. },
            Event::RecordPressed { attempt, plan },
        ) => {
            *state = Capture::Starting {
                attempt,
                plan,
                stage: StartStage::Permission,
            };
            vec![Effect::PausePlayback, Effect::CheckPermission { attempt }]
        }

        (
            Capture::Starting {
                attempt,
                plan,
                stage: StartStage::Permission,
            },
            Event::Permission {
                attempt: result,
                permission,
                countdown,
            },
        ) if result == attempt => match permission {
            MicPermission::Granted if countdown => {
                *state = Capture::Starting {
                    attempt,
                    plan,
                    stage: StartStage::Countdown {
                        deadline: None,
                        seconds: COUNTDOWN_SECONDS,
                    },
                };
                vec![Effect::ShowCountdown]
            }
            MicPermission::Granted => {
                *state = Capture::Starting {
                    attempt,
                    plan,
                    stage: StartStage::Backend,
                };
                vec![Effect::StartCapture { attempt }]
            }
            MicPermission::Undetermined => {
                *state = Capture::Failed {
                    error: AppError {
                        kind: ErrorKind::MicDenied,
                        detail: "Microphone access was not granted.".to_string(),
                    },
                    interrupted: false,
                };
                vec![Effect::CancelCapture]
            }
            MicPermission::Denied | MicPermission::Restricted => {
                *state = Capture::Failed {
                    error: AppError {
                        kind: ErrorKind::MicDenied,
                        detail: if permission == MicPermission::Restricted {
                            "Microphone access is restricted on this device.".to_string()
                        } else {
                            String::new()
                        },
                    },
                    interrupted: false,
                };
                vec![Effect::CancelCapture]
            }
        },

        (
            Capture::Starting {
                attempt,
                plan,
                stage: StartStage::Countdown { .. },
            },
            Event::CountdownElapsed { attempt: result },
        ) if result == attempt => {
            *state = Capture::Starting {
                attempt,
                plan,
                stage: StartStage::Backend,
            };
            vec![Effect::StartCapture { attempt }]
        }

        (
            Capture::Starting {
                attempt,
                plan,
                stage: StartStage::Backend,
            },
            Event::Started { attempt: result },
        ) if result == attempt => {
            *state = Capture::Recording {
                attempt,
                started: 0.0,
                take_number: plan.number,
                target: plan.section,
                plan,
            };
            Vec::new()
        }

        (Capture::Recording { attempt, plan, .. }, Event::StopPressed) => {
            *state = Capture::Finishing { attempt, plan };
            vec![Effect::StopCapture { attempt }]
        }

        (
            Capture::Recording { attempt, .. },
            Event::WriterFailed {
                attempt: result,
                error,
            },
        ) if result == attempt => {
            *state = Capture::Failed {
                error,
                interrupted: false,
            };
            vec![Effect::RecoverCapture { attempt }, Effect::SelectTake(None)]
        }

        (
            Capture::Starting {
                stage: StartStage::Countdown { .. },
                ..
            },
            Event::CancelPressed,
        ) => {
            *state = Capture::Armed;
            vec![Effect::SelectTake(None)]
        }

        (
            Capture::Starting { .. } | Capture::Recording { .. } | Capture::Finishing { .. },
            Event::CancelPressed,
        ) => {
            *state = Capture::Armed;
            vec![Effect::CancelCapture, Effect::SelectTake(None)]
        }

        (
            Capture::Finishing { attempt, plan },
            Event::Stopped {
                attempt: result,
                take_id,
                captured,
            },
        ) if result == attempt => {
            // A zero-length file still has to address a 0.1 s window, or the trim card has no
            // legal position for either handle.
            let duration = captured.duration.max(crate::domain::MIN_TRIM_DURATION);
            let review = Review::fresh(take_id, 0.0, duration, duration, captured.peaks.clone());
            *state = Capture::Review(review);
            vec![Effect::InsertTake {
                take_id,
                plan,
                captured,
            }]
        }

        (
            Capture::Starting { .. } | Capture::Recording { .. } | Capture::Finishing { .. },
            Event::Failed {
                attempt: result,
                error,
                interrupted,
            },
        ) => {
            let matches = state.attempt() == Some(result);
            if !matches {
                return Vec::new();
            }
            *state = Capture::Failed { error, interrupted };
            vec![
                Effect::CancelCapture,
                Effect::SelectTake(None),
                Effect::DocumentChanged,
            ]
        }

        (Capture::Review(review), Event::TrimChanged { start, end }) => {
            if review.missing {
                // Nothing to trim: the file the trim would describe is not there.
                return Vec::new();
            }
            let (start, end) = crate::domain::clamp_trim(start, end, review.duration);
            let mut next = review;
            next.draft_start = snap(start);
            next.draft_end = snap(end);
            // Keep the 0.1 s minimum after snapping (0.05 s steps can collapse the window).
            let (start, end) =
                crate::domain::clamp_trim(next.draft_start, next.draft_end, next.duration);
            next.draft_start = start;
            next.draft_end = end;
            next.saved_version = false;
            *state = Capture::Review(next);
            Vec::new()
        }

        (Capture::Review(review), Event::SaveVersion { new_id }) => {
            if review.fresh || review.missing || !review.changed() {
                return Vec::new();
            }
            let old_id = review.take_id;
            let start = review.draft_start;
            let end = review.draft_end;
            *state = Capture::Review(Review {
                take_id: new_id,
                original_start: start,
                original_end: end,
                draft_start: start,
                draft_end: end,
                saved_version: true,
                ..review
            });
            vec![
                Effect::SaveVersion {
                    from: old_id,
                    new_id,
                    start,
                    end,
                },
                Effect::SelectTake(Some(new_id)),
                Effect::DocumentChanged,
            ]
        }

        (Capture::Review(review), Event::Revert) => {
            if review.fresh {
                // A fresh recording has no earlier version to revert to: Done keeps the draft,
                // Try again throws the take away.
                return Vec::new();
            }
            let mut next = review;
            next.draft_start = next.original_start;
            next.draft_end = next.original_end;
            next.saved_version = false;
            *state = Capture::Review(next);
            Vec::new()
        }

        (Capture::Review(review), Event::CloseReview) if review.fresh && !review.missing => {
            // Fresh Done: enabled even with a changed draft, and it commits that draft to the
            // just-recorded row (which the list has been hiding) instead of versioning it.
            let take_id = review.take_id;
            let start = review.draft_start;
            let end = review.draft_end;
            *state = Capture::Armed;
            vec![
                Effect::CommitTrim {
                    take_id,
                    start,
                    end,
                },
                Effect::SelectTake(Some(take_id)),
            ]
        }

        (Capture::Review(review), Event::CloseReview) if !review.fresh && !review.changed() => {
            *state = Capture::Armed;
            vec![Effect::SelectTake(Some(review.take_id))]
        }

        (
            Capture::Armed | Capture::Review(_) | Capture::Failed { .. },
            Event::OpenReview {
                take_id,
                start,
                end,
                duration,
                peaks,
                missing,
            },
        ) => {
            // A row click cannot interrupt an in-flight take; the recording owns the console.
            let review = if missing {
                Review::missing(take_id, start, end, duration)
            } else {
                Review::new(take_id, start, end, duration, peaks)
            };
            *state = Capture::Review(review);
            vec![Effect::SelectTake(Some(take_id))]
        }

        (Capture::Failed { .. }, Event::DismissFailed) => {
            *state = Capture::Armed;
            Vec::new()
        }

        // Everything else is a late, repeated or out-of-state result: ignore it.
        _ => Vec::new(),
    }
}

/// Snap a trim handle to the nearest 0.05 seconds.
pub fn snap(seconds: f64) -> f64 {
    (seconds / 0.05).round() * 0.05
}

/// Map a backend error onto the product's callout taxonomy.
pub fn app_error(error: &CaptureError) -> (AppError, bool) {
    match error {
        CaptureError::Denied => (
            AppError {
                kind: ErrorKind::MicDenied,
                detail: String::new(),
            },
            false,
        ),
        CaptureError::Restricted => (
            AppError {
                kind: ErrorKind::MicDenied,
                detail: "Microphone access is restricted on this device.".to_string(),
            },
            false,
        ),
        CaptureError::Interrupted(message) => (
            AppError {
                kind: ErrorKind::MicInUse,
                detail: message.clone(),
            },
            true,
        ),
        CaptureError::Unsupported(mode) => (
            AppError {
                kind: ErrorKind::MicInUse,
                detail: format!("The {mode} channel mode needs the alternative capture backend."),
            },
            false,
        ),
        CaptureError::Failed(message) => (
            AppError {
                kind: ErrorKind::MicInUse,
                detail: message.clone(),
            },
            false,
        ),
        CaptureError::Write { kind, detail } => (
            AppError {
                kind: match kind {
                    WriteFailure::DiskFull => ErrorKind::DiskFull,
                    WriteFailure::Encode => ErrorKind::CaptureEncode,
                    WriteFailure::Overflow => ErrorKind::CaptureOverflow,
                },
                detail: detail.clone(),
            },
            false,
        ),
        CaptureError::Store(message) | CaptureError::Io(message) => (
            AppError {
                kind: ErrorKind::Store,
                detail: message.clone(),
            },
            false,
        ),
        CaptureError::NotRecording => (
            AppError {
                kind: ErrorKind::Store,
                detail: "Not recording.".to_string(),
            },
            false,
        ),
    }
}

#[cfg(test)]
impl Capture {
    /// A minimal in-flight recording, for tests that need the window owned by a take.
    pub fn recording_for_test() -> Self {
        Self::Recording {
            attempt: 1,
            started: 0.0,
            take_number: 1,
            target: None,
            plan: TakePlan {
                song: crate::domain::SongId::nil(),
                section: None,
                section_title: crate::domain::ENTIRE_SONG.into(),
                number: 1,
                file: "Takes/test.m4a".into(),
                created_at: "2026-01-01T00:00:00Z".into(),
            },
        }
    }
}
