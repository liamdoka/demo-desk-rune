//! Bounded PCM handoff from the serial AudioQueue callback to the encoder.

use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, AtomicUsize, Ordering::*};
use std::sync::{Arc, OnceLock};
use std::thread::{self, JoinHandle};
use std::time::Duration;

use crate::audio::capture::{CaptureError, ChannelMode, WriteFailure};
use crate::audio::waveform::Peaks;
use crate::copy;

use super::channels;
use super::writer::{AudioError, M4aWriter};

/// One producer and one consumer. Atomic sample cells allow the `Fn` callback to share this
/// preallocated storage safely, without unsafe code or a mutex. Release/acquire cursor pairs
/// publish written PCM and release consumed slots. The callback only copies whole buffers; it
/// never allocates, waits, wakes the worker, updates peaks, or calls the encoder.
pub(super) struct Ring {
    samples: Box<[AtomicU32]>,
    capacity: usize,
    read: AtomicUsize,
    written: AtomicUsize,
    closed: AtomicBool,
    overflow: AtomicBool,
}

impl Ring {
    pub(super) fn new(capacity: usize) -> Self {
        Self {
            samples: (0..capacity.next_power_of_two())
                .map(|_| AtomicU32::new(0))
                .collect(),
            capacity,
            read: AtomicUsize::new(0),
            written: AtomicUsize::new(0),
            closed: AtomicBool::new(false),
            overflow: AtomicBool::new(false),
        }
    }

    pub(super) fn push(&self, samples: &[f32]) {
        if self.closed.load(Acquire) || self.overflow.load(Relaxed) {
            return;
        }
        let written = self.written.load(Relaxed);
        let queued = written.wrapping_sub(self.read.load(Acquire));
        if samples.len() > self.capacity - queued {
            // Reject this buffer and all later ones. The already accepted prefix stays intact.
            self.overflow.store(true, Release);
            return;
        }
        let mask = self.samples.len() - 1;
        for (offset, sample) in samples.iter().enumerate() {
            self.samples[written.wrapping_add(offset) & mask].store(sample.to_bits(), Relaxed);
        }
        self.written
            .store(written.wrapping_add(samples.len()), Release);
    }

    fn read_into(&self, output: &mut [f32]) -> usize {
        let read = self.read.load(Relaxed);
        let count = self
            .written
            .load(Acquire)
            .wrapping_sub(read)
            .min(output.len());
        let mask = self.samples.len() - 1;
        for (offset, sample) in output[..count].iter_mut().enumerate() {
            *sample = f32::from_bits(self.samples[read.wrapping_add(offset) & mask].load(Relaxed));
        }
        self.read.store(read.wrapping_add(count), Release);
        count
    }

    fn close(&self) {
        self.closed.store(true, Release);
    }
}

pub(super) struct Pipeline {
    ring: Arc<Ring>,
    pub(super) frames: Arc<AtomicU64>,
    error: Arc<OnceLock<CaptureError>>,
    worker: Option<JoinHandle<M4aWriter>>,
}

impl Pipeline {
    pub(super) fn start(
        ring: Arc<Ring>,
        mode: ChannelMode,
        channels: u16,
        rate: u32,
        peaks: Peaks,
        mut writer: M4aWriter,
        mut write: impl FnMut(&mut M4aWriter, &[f32]) -> Result<(), AudioError> + Send + 'static,
    ) -> std::io::Result<Self> {
        let frames = Arc::new(AtomicU64::new(0));
        let error = Arc::new(OnceLock::new());
        let worker = {
            let ring = ring.clone();
            let frames = frames.clone();
            let error = error.clone();
            thread::Builder::new()
                .name("native-capture-writer".into())
                .spawn(move || {
                    let capacity = 4096 * usize::from(channels);
                    let mut input = vec![0.0; capacity];
                    let mut extracted = Vec::with_capacity(capacity);
                    loop {
                        let done = ring.closed.load(Acquire) || ring.overflow.load(Acquire);
                        let count = ring.read_into(&mut input);
                        if count == 0 {
                            if done {
                                break;
                            }
                            // Only the worker waits. Polling at 2 ms avoids any wake syscall or
                            // scheduler interaction on the callback.
                            thread::sleep(Duration::from_millis(2));
                            continue;
                        }
                        let chunk = &input[..count];
                        let result = channels::extract_into(mode, chunk, channels, &mut extracted)
                            .map_err(|error| CaptureError::Write {
                                kind: WriteFailure::Encode,
                                detail: error.to_string(),
                            })
                            .and_then(|()| write(&mut writer, &extracted).map_err(write_error));
                        if let Err(failure) = result {
                            ring.close();
                            let _ = error.set(failure);
                            break;
                        }
                        frames.fetch_add((count / usize::from(channels)) as u64, Release);
                        // Pre-mix peaks, kept off the real-time thread.
                        peaks.push_samples(chunk, channels, rate);
                    }
                    writer
                })?
        };
        Ok(Self {
            ring,
            frames,
            error,
            worker: Some(worker),
        })
    }

    pub(super) fn failure(&self) -> Option<CaptureError> {
        self.error.get().cloned().or_else(|| {
            self.ring
                .overflow
                .load(Acquire)
                .then(|| CaptureError::Write {
                    kind: WriteFailure::Overflow,
                    detail: copy::CAPTURE_OVERFLOW_DETAIL.into(),
                })
        })
    }

    pub(super) fn shutdown(mut self) -> Result<(M4aWriter, Option<CaptureError>), CaptureError> {
        self.ring.close();
        let writer = self
            .worker
            .take()
            .and_then(|worker| worker.join().ok())
            .ok_or_else(|| {
                CaptureError::Io("the capture writer thread stopped unexpectedly".into())
            })?;
        Ok((writer, self.failure()))
    }
}

impl Drop for Pipeline {
    fn drop(&mut self) {
        self.ring.close();
        if let Some(worker) = self.worker.take() {
            // The returned writer is dropped here, deleting the partial on explicit abort.
            let _ = worker.join();
        }
    }
}

pub(super) fn write_error(error: AudioError) -> CaptureError {
    // AudioToolbox uses the macOS dskFulErr OSStatus for a full volume.
    let kind = match error {
        AudioError::Status { status: -34, .. } => WriteFailure::DiskFull,
        _ => WriteFailure::Encode,
    };
    CaptureError::Write {
        kind,
        detail: error.to_string(),
    }
}
