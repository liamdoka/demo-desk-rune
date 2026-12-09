#![allow(clippy::unwrap_used, clippy::expect_used)]

use std::sync::mpsc;
use std::time::{Duration, Instant};

use rune::{AudioClip, AudioInputFeeder};
use uuid::Uuid;

use crate::app::{AppState, ErrorKind};
use crate::audio::capture::WriteFailure;
use crate::audio::native::writer::AudioError;
use crate::testsupport::TempRoot;
use crate::ui::console::{self, Capture};

use super::*;

const RATE: u32 = 48_000;
const WAIT: Duration = Duration::from_secs(2);

fn synthetic_take(
    part: &Path,
    target: PathBuf,
    recovery: PathBuf,
    capacity: usize,
    write: impl FnMut(&mut M4aWriter, &[f32]) -> Result<(), AudioError> + Send + 'static,
) -> (NativeBackend, AudioInputFeeder) {
    let writer = M4aWriter::new(part, f64::from(RATE), 1, 64).unwrap();
    let ring = Arc::new(Ring::new(capacity));
    let input = AudioInputConfig::new(RATE, 2).on_samples({
        let ring = ring.clone();
        move |samples| ring.push(samples)
    });
    let (stream, feeder) = AudioInputStream::open_synthetic(input).unwrap();
    let mut capture = NativeBackend::default();
    let pipeline = Pipeline::start(
        ring,
        ChannelMode::Mix,
        2,
        RATE,
        capture.peaks.clone(),
        writer,
        write,
    )
    .unwrap();
    capture.take = Some(Take {
        stream,
        watcher: None,
        pipeline,
        rate: RATE,
        target,
        recovery,
    });
    (capture, feeder)
}

#[test]
fn the_native_backend_supports_every_channel_mode() {
    // #50: the pickers read this capability, so the native bridge must declare all four
    // modes — unlike the Recorder backend, which declares Stereo and Mix only.
    let capture = NativeBackend::default();
    for mode in ChannelMode::ALL {
        assert!(
            capture.supports_channel_mode(mode),
            "{mode} must be supported"
        );
    }
}

#[test]
fn layout_is_validated_before_any_file_exists() {
    assert!(plan_layout(ChannelMode::Left, 1).is_err());
    assert_eq!(plan_layout(ChannelMode::Left, 2), Ok((2, 1)));
    assert_eq!(plan_layout(ChannelMode::Stereo, 6), Ok((6, 2)));
    assert_eq!(plan_layout(ChannelMode::Mix, 1), Ok((1, 1)));
}

#[test]
fn an_unknown_device_is_refused_without_starting() {
    let root = TempRoot::new("u05-backend");
    let store = Store::with_root(root.path());
    let mut capture = NativeBackend::new(store.clone());
    let song = Uuid::new_v4();
    let mut config = CaptureConfig::new(song, "Takes/Take 1.m4a");
    config.device = Some("no-such-device-uid".to_string());
    assert!(matches!(
        capture.start(&config),
        Err(CaptureError::Failed(_))
    ));
    assert_eq!(capture.elapsed(), 0.0);
    assert_eq!(capture.state(), CaptureState::Idle);
    assert!(!store.part_dir(song).exists());
}

#[test]
fn stop_without_a_take_is_not_recording() {
    assert_eq!(
        NativeBackend::default().stop(),
        Err(CaptureError::NotRecording)
    );
}

#[test]
fn slow_writer_does_not_block_the_callback_or_reorder_buffered_pcm() {
    let root = TempRoot::new("capture-slow-writer");
    let target = root.path().join("take.m4a");
    let (entered, writing) = mpsc::channel();
    let (release, blocked) = mpsc::channel();
    let mut count = 0;
    let (mut capture, feeder) = synthetic_take(
        &root.path().join("take.part"),
        target.clone(),
        root.path().join("recover.m4a"),
        32_768,
        move |writer, pcm| {
            if count == 0 {
                entered.send(()).unwrap();
                blocked.recv_timeout(WAIT).unwrap();
            }
            for sample in pcm {
                assert_eq!(*sample, (count % 100) as f32 / 100.0);
                count += 1;
            }
            writer.write(pcm)
        },
    );
    let pcm: Vec<_> = (0..16_384)
        .flat_map(|frame| [(frame % 100) as f32 / 100.0; 2])
        .collect();
    feeder.push_samples(&pcm[..1024]);
    writing.recv_timeout(WAIT).unwrap();
    for chunk in pcm[1024..].chunks(512) {
        assert_eq!(feeder.push_samples(chunk), chunk.len());
    }
    assert_eq!(capture.state(), CaptureState::Recording);
    release.send(()).unwrap();
    let take = capture.stop().unwrap();
    assert_eq!(take.part, target);
    assert!((take.duration - 16_384.0 / f64::from(RATE)).abs() < 0.03);
}

#[test]
fn overflow_stops_at_the_first_gap_and_recovers_the_accepted_prefix() {
    let root = TempRoot::new("capture-overflow");
    let target = root.path().join("take.m4a");
    let recovery = root.path().join("recover.m4a");
    let (entered, writing) = mpsc::channel();
    let (release, blocked) = mpsc::channel();
    let mut first = true;
    let (mut capture, feeder) = synthetic_take(
        &root.path().join("take.part"),
        target.clone(),
        recovery.clone(),
        8192,
        move |writer, pcm| {
            if std::mem::take(&mut first) {
                entered.send(()).unwrap();
                blocked.recv_timeout(WAIT).unwrap();
            }
            assert!(pcm.iter().all(|sample| *sample == 0.25));
            writer.write(pcm)
        },
    );
    feeder.push_samples(&[0.25; 8192]);
    writing.recv_timeout(WAIT).unwrap();
    feeder.push_samples(&[0.25; 8192]);
    feeder.push_samples(&[0.75; 512]);
    assert!(matches!(
        capture.state(),
        CaptureState::Failed(CaptureError::Write {
            kind: WriteFailure::Overflow,
            ..
        })
    ));
    feeder.push_samples(&[0.75; 512]);
    release.send(()).unwrap();
    assert!(matches!(
        capture.stop(),
        Err(CaptureError::Write {
            kind: WriteFailure::Overflow,
            ..
        })
    ));
    assert!(!target.exists());
    let recovered = AudioClip::from_file(&recovery).unwrap();
    assert!((recovered.total_frames() as i64 - 8192).abs() <= 1024);
}

#[test]
fn poll_reports_mid_take_encoder_failure_and_recovery_survives_launch_sweep() {
    let root = TempRoot::new("capture-recovery");
    let store = Store::with_root(root.path());
    let song = crate::domain::fixtures::small_song();
    store.create(&song).unwrap();
    let part = store.prepare_part(song.id).unwrap();
    let target = store.take_path(song.id, "Takes/failed.m4a");
    let recovery = store.prepare_capture_recovery(song.id).unwrap();
    let (encoded, written) = mpsc::channel();
    let mut first = true;
    let (capture, feeder) = synthetic_take(
        &part,
        target.clone(),
        recovery.clone(),
        8192,
        move |writer, pcm| {
            if std::mem::take(&mut first) {
                writer.write(pcm)?;
                encoded.send(()).unwrap();
                Ok(())
            } else {
                Err(AudioError::Status {
                    operation: "ExtAudioFileWrite",
                    status: -1,
                })
            }
        },
    );
    let mut state = AppState::default();
    state.doc.open(song);
    state.console.capture = Capture::recording_for_test();
    state.console.attempt = 1;
    state.audio.capture.set_backend(Box::new(capture));
    let pcm: Vec<_> = (0..8192)
        .map(|i| ((i / 2) as f32 * 0.1).sin() * 0.4)
        .collect();
    feeder.push_samples(&pcm);
    written.recv_timeout(WAIT).unwrap();
    feeder.push_samples(&pcm);

    let deadline = Instant::now() + WAIT;
    while !console::poll(&mut state, 0.0) {
        assert!(
            Instant::now() < deadline,
            "writer fault must surface before Stop"
        );
        std::thread::yield_now();
    }
    let Capture::Failed {
        error,
        interrupted: false,
    } = &state.console.capture
    else {
        panic!("expected a writer callout");
    };
    assert_eq!(error.kind, ErrorKind::CaptureEncode);
    assert!(error.detail.contains("OSStatus -1"));
    assert!(error.detail.contains(recovery.to_str().unwrap()));
    assert!(!part.exists());
    assert!(!target.exists());
    assert_eq!(store.sweep().parts_deleted, 0);
    let clip = AudioClip::from_file(&recovery).unwrap();
    assert!(clip.samples().iter().any(|sample| sample.abs() > 0.1));
    assert_eq!(feeder.push_samples(&pcm), 0, "the input stream is stopped");
}
