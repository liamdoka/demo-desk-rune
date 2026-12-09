//! Capture tasks temporarily own the backend. The UI never waits for device or file work and
//! cannot open another take until the previous backend and its cleanup have returned.

use std::ops::ControlFlow;

use rune::Tx;
use uuid::Uuid;

use crate::app::AppState;
use crate::audio::capture::{Backend, CaptureConfig, CaptureError, CapturedFile};

use super::{Capture, Event, handle, machine};

pub(super) enum Job {
    Start(u64, CaptureConfig),
    Stop(u64),
    Recover(u64),
    Cancel(Option<CapturedFile>),
}

impl Job {
    fn perform(self, backend: &mut dyn Backend) -> Outcome {
        match self {
            Self::Start(attempt, config) => Outcome::Started(attempt, backend.start(&config)),
            Self::Stop(attempt) => Outcome::Stopped(attempt, backend.stop()),
            Self::Recover(attempt) => Outcome::Recovered(attempt, backend.stop()),
            Self::Cancel(captured) => {
                backend.cancel();
                if let Some(captured) = captured {
                    let _ = std::fs::remove_file(crate::audio::waveform::PeaksFile::sidecar_path(
                        &captured.part,
                    ));
                    let _ = std::fs::remove_file(captured.part);
                }
                Outcome::Canceled
            }
        }
    }

    fn attempt(&self) -> Option<u64> {
        match self {
            Self::Start(attempt, _) | Self::Stop(attempt) | Self::Recover(attempt) => {
                Some(*attempt)
            }
            Self::Cancel(_) => None,
        }
    }
}

enum Outcome {
    Started(u64, Result<(), CaptureError>),
    Stopped(u64, Result<CapturedFile, CaptureError>),
    Recovered(u64, Result<CapturedFile, CaptureError>),
    Canceled,
}

type Completed = (Box<dyn Backend>, Outcome);
type Work = (Box<dyn Backend>, Job, Box<dyn FnOnce(Completed) + Send>);

#[derive(Default)]
pub(super) struct Jobs {
    queue: Option<rune::task::Queue<Work>>,
    #[cfg(test)]
    pub(super) async_in_test: bool,
    #[cfg(test)]
    pending: Option<std::sync::mpsc::Receiver<Completed>>,
}

pub(super) fn submit(s: &mut AppState, job: Job) {
    let Some(mut backend) = s.audio.capture.take_backend() else {
        // Cancel while a task owns the backend is handled when its now-stale result lands.
        return;
    };
    if backend.uses_runtime_clock() {
        let outcome = job.perform(backend.as_mut());
        land(s, backend, outcome, None);
        return;
    }
    let jobs = &mut s.console.capture_jobs;
    let completion: Box<dyn FnOnce(Completed) + Send> = if let Some(app) = s.handle.clone() {
        Box::new(move |(backend, outcome)| {
            app.update_if(move |s, tx| land(s, backend, outcome, Some(tx)));
        })
    } else {
        #[cfg(test)]
        if jobs.async_in_test {
            let (sender, receiver) = std::sync::mpsc::channel();
            jobs.pending = Some(receiver);
            Box::new(move |result| {
                let _ = sender.send(result);
            })
        } else {
            // Legacy direct fixture calls run Rune's thread-local fake microphone in place.
            let outcome = job.perform(backend.as_mut());
            land(s, backend, outcome, None);
            return;
        }
        #[cfg(not(test))]
        {
            // Interactive app state always carries the handle installed by main.
            s.audio.capture.set_backend(backend);
            return;
        }
    };
    let queue = jobs.queue.get_or_insert_with(|| {
        rune::task::queue("capture", |(mut backend, job, complete): Work| {
            let outcome = job.perform(backend.as_mut());
            complete((backend, outcome));
            ControlFlow::Continue(())
        })
    });
    if let Err(std::sync::mpsc::SendError((backend, job, _))) =
        queue.send((backend, job, completion))
    {
        s.audio.capture.set_backend(backend);
        let error = crate::app::AppError {
            kind: crate::app::ErrorKind::CaptureEncode,
            detail: "Could not start the capture worker.".into(),
        };
        if let Some(attempt) = job.attempt()
            && !matches!(job, Job::Recover(_))
        {
            handle(
                s,
                Event::Failed {
                    attempt,
                    error,
                    interrupted: false,
                },
            );
        } else {
            s.error = Some(error);
        }
    }
}

#[cfg(test)]
pub(super) fn poll(s: &mut AppState) -> bool {
    let Some((backend, outcome)) = s
        .console
        .capture_jobs
        .pending
        .as_ref()
        .and_then(|rx| rx.try_recv().ok())
    else {
        return false;
    };
    s.console.capture_jobs.pending = None;
    land(s, backend, outcome, None)
}

fn land(
    s: &mut AppState,
    backend: Box<dyn Backend>,
    outcome: Outcome,
    tx: Option<&mut Tx>,
) -> bool {
    s.audio.capture.set_backend(backend);
    match outcome {
        Outcome::Started(attempt, result) => {
            if s.console.capture.attempt() != Some(attempt) {
                submit(s, Job::Cancel(None));
                return false;
            }
            if let Err(error) = result {
                return failed(s, attempt, error);
            }
            handle(s, Event::Started { attempt });
            if let Some(tx) = tx {
                tx.announce(
                    crate::copy::ANNOUNCE_RECORDING_STARTED,
                    rune::LiveRegion::Polite,
                );
            }
            true
        }
        Outcome::Stopped(attempt, result) => {
            if s.console.capture.attempt() != Some(attempt) {
                submit(s, Job::Cancel(result.ok()));
                return false;
            }
            match result {
                Err(error) => failed(s, attempt, error),
                Ok(captured) => {
                    let changed = handle(
                        s,
                        Event::Stopped {
                            attempt,
                            take_id: Uuid::new_v4(),
                            captured,
                        },
                    );
                    if changed && let Some(tx) = tx {
                        tx.announce(
                            crate::copy::ANNOUNCE_RECORDING_STOPPED,
                            rune::LiveRegion::Polite,
                        );
                    }
                    changed
                }
            }
        }
        Outcome::Recovered(attempt, result) => {
            match result {
                Err(failure) if s.console.attempt == attempt => {
                    if let Capture::Failed { error, .. } = &mut s.console.capture {
                        *error = machine::app_error(&failure).0;
                    }
                }
                Ok(captured) => submit(s, Job::Cancel(Some(captured))),
                _ => {}
            }
            true
        }
        Outcome::Canceled => true,
    }
}

fn failed(s: &mut AppState, attempt: u64, error: CaptureError) -> bool {
    let (error, interrupted) = machine::app_error(&error);
    handle(
        s,
        Event::Failed {
            attempt,
            error,
            interrupted,
        },
    )
}
