//! Actual stereo-renderer output loudness audit for paired spatial formats.
//!
//! PCM is metered only in RAM and is never written to disk. The probe records
//! the first output windows, one time-aligned middle segment, and the complete
//! rendered track.
//!
//! Usage:
//!   cargo run --example paired_loudness_audit -- INPUT CODEC TRACK_TAG

use sda_native::{balance::LoudnessMeter, EngineConfig, MobileEngine};
use sda_native_renderer::{
    render_command::RenderCommandQueue, stereo_fifo::StereoFifo, AudioOutput,
    RuntimeTelemetry,
};
use std::{
    path::Path,
    sync::{
        atomic::{AtomicBool, AtomicU64, Ordering},
        Arc, Mutex,
    },
    time::{Duration, Instant},
};

const SAMPLE_RATE: u64 = 48_000;
const EARLY_WINDOWS: usize = 24;
const HALF_WINDOW_FRAMES: u64 = SAMPLE_RATE / 2;
const FIRST_SECOND_FRAMES: u64 = SAMPLE_RATE;
const FIRST_WINDOW_FRAMES: u64 = 10 * SAMPLE_RATE;

struct MeterSet {
    full: LoudnessMeter,
    first_second: LoudnessMeter,
    first_ten_seconds: LoudnessMeter,
    segment: LoudnessMeter,
    early: Vec<LoudnessMeter>,
    full_peak: f32,
    first_ten_peak: f32,
    segment_peak: f32,
}

impl MeterSet {
    fn new() -> Self {
        let meter = || LoudnessMeter::new(SAMPLE_RATE as u32).without_true_peak();
        Self {
            full: meter(),
            first_second: meter(),
            first_ten_seconds: meter(),
            segment: meter(),
            early: (0..EARLY_WINDOWS).map(|_| meter()).collect(),
            full_peak: 0.0,
            first_ten_peak: 0.0,
            segment_peak: 0.0,
        }
    }
}

struct CaptureState {
    meters: MeterSet,
    first_output_after_start: Option<f64>,
    first_nonzero_after_start: Option<f64>,
}

struct Capture {
    state: Mutex<CaptureState>,
    measured_frames: AtomicU64,
    consumed_frames: AtomicU64,
    expected_frames: u64,
    segment_start: u64,
    segment_end: u64,
    start_call: Instant,
    stop: AtomicBool,
}

fn stereo_at(pcm: &[f32], start: usize, end: usize) -> (Vec<f32>, Vec<f32>) {
    let mut left = Vec::with_capacity(end - start);
    let mut right = Vec::with_capacity(end - start);
    for pair in pcm[start * 2..end * 2].chunks_exact(2) {
        left.push(pair[0]);
        right.push(pair[1]);
    }
    (left, right)
}

fn intersection(a_start: u64, a_end: u64, b_start: u64, b_end: u64) -> Option<(u64, u64)> {
    let start = a_start.max(b_start);
    let end = a_end.min(b_end);
    (start < end).then_some((start, end))
}

impl AudioOutput for Capture {
    fn run(
        self: Arc<Self>,
        fifo: Arc<StereoFifo>,
        telemetry: Arc<RuntimeTelemetry>,
        _: Arc<RenderCommandQueue>,
    ) {
        let mut pcm = [0.0_f32; 2048];
        while !self.stop.load(Ordering::Acquire)
            && !telemetry.shutdown_requested.load(Ordering::Acquire)
        {
            fifo.apply_flush_from_consumer();
            let popped = fifo.pop_into_f32(&mut pcm, 2);
            if popped == 0 {
                std::thread::sleep(Duration::from_millis(1));
                continue;
            }

            let at = self.measured_frames.load(Ordering::Acquire);
            let accepted = usize::try_from(
                self.expected_frames
                    .saturating_sub(at)
                    .min(popped as u64),
            )
            .unwrap_or(0);
            let end = at + accepted as u64;
            let mut state = self.state.lock().unwrap();
            if state.first_output_after_start.is_none() {
                state.first_output_after_start = Some(self.start_call.elapsed().as_secs_f64());
            }
            if state.first_nonzero_after_start.is_none()
                && pcm[..accepted * 2].iter().any(|sample| sample.abs() > 1e-12)
            {
                state.first_nonzero_after_start =
                    Some(self.start_call.elapsed().as_secs_f64());
            }

            if accepted > 0 {
                let full = stereo_at(&pcm, 0, accepted);
                state.meters.full.push(&[full.0.clone(), full.1.clone()]);
                state.meters.full_peak = pcm[..accepted * 2]
                    .iter()
                    .fold(state.meters.full_peak, |peak, sample| peak.max(sample.abs()));

                if let Some((start, stop)) =
                    intersection(at, end, 0, FIRST_SECOND_FRAMES)
                {
                    let (left, right) =
                        stereo_at(&pcm, (start - at) as usize, (stop - at) as usize);
                    state.meters.first_second.push(&[left, right]);
                }
                if let Some((start, stop)) =
                    intersection(at, end, 0, FIRST_WINDOW_FRAMES)
                {
                    let (left, right) =
                        stereo_at(&pcm, (start - at) as usize, (stop - at) as usize);
                    state.meters.first_ten_seconds.push(&[left, right]);
                    state.meters.first_ten_peak = pcm
                        [(start - at) as usize * 2..(stop - at) as usize * 2]
                        .iter()
                        .fold(state.meters.first_ten_peak, |peak, sample| {
                            peak.max(sample.abs())
                        });
                }
                if let Some((start, stop)) =
                    intersection(at, end, self.segment_start, self.segment_end)
                {
                    let (left, right) =
                        stereo_at(&pcm, (start - at) as usize, (stop - at) as usize);
                    state.meters.segment.push(&[left, right]);
                    state.meters.segment_peak = pcm
                        [(start - at) as usize * 2..(stop - at) as usize * 2]
                        .iter()
                        .fold(state.meters.segment_peak, |peak, sample| {
                            peak.max(sample.abs())
                        });
                }

                let first_window = (at / HALF_WINDOW_FRAMES) as usize;
                let last_window =
                    ((end - 1) / HALF_WINDOW_FRAMES) as usize;
                for window in first_window..=last_window.min(EARLY_WINDOWS - 1) {
                    let window_start = window as u64 * HALF_WINDOW_FRAMES;
                    let window_end = window_start + HALF_WINDOW_FRAMES;
                    if let Some((start, stop)) =
                        intersection(at, end, window_start, window_end)
                    {
                        let (left, right) =
                            stereo_at(&pcm, (start - at) as usize, (stop - at) as usize);
                        state.meters.early[window].push(&[left, right]);
                    }
                }
            }
            drop(state);

            self.measured_frames
                .fetch_add(accepted as u64, Ordering::Release);
            self.consumed_frames.fetch_add(popped as u64, Ordering::Release);
            telemetry
                .callback_consumed_sample_pos
                .fetch_add(popped as u64, Ordering::Release);
        }
    }
}

fn expected_gains(codec: &str, source_tag_lufs: Option<f64>) -> (f64, f64) {
    let target = f64::from(sda_native::balance::APPLE_TARGET_LUFS);
    let metadata_correction = source_tag_lufs
        .map(|lufs| (target - lufs).clamp(-60.0, 0.0))
        .unwrap_or(0.0);
    match codec {
        "mpegh" => (
            -12.0 + metadata_correction.clamp(-24.0, 0.0),
            0.0,
        ),
        "av3a" => (-12.0, metadata_correction),
        "ac3" | "eac3" | "ac4" | "truehd" | "mlpa" | "alac" => {
            (0.0, metadata_correction)
        }
        _ => (0.0, 0.0),
    }
}

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let args: Vec<_> = std::env::args_os().collect();
    if args.len() != 4 {
        return Err("usage: paired_loudness_audit INPUT CODEC TRACK_TAG".into());
    }
    let input = Path::new(&args[1]);
    let input_text = input.to_str().ok_or("input path is not UTF-8")?;
    let codec = args[2].to_str().ok_or("codec is not UTF-8")?;
    let track = args[3].to_str().ok_or("track tag is not UTF-8")?;
    if !matches!(
        codec,
        "mpegh" | "av3a" | "ac3" | "eac3" | "ac4" | "truehd" | "mlpa" | "alac"
    ) {
        return Err(format!("unsupported paired-output codec: {codec}").into());
    }

    let segment_start_seconds: f64 = std::env::var("SDA_PAIRED_SEGMENT_START_SECONDS")
        .ok()
        .and_then(|value| value.parse().ok())
        .unwrap_or(60.0);
    let segment_length_seconds: f64 = std::env::var("SDA_PAIRED_SEGMENT_LENGTH_SECONDS")
        .ok()
        .and_then(|value| value.parse().ok())
        .unwrap_or(30.0);
    if !segment_start_seconds.is_finite()
        || !segment_length_seconds.is_finite()
        || segment_start_seconds < 0.0
        || segment_length_seconds < 0.4
    {
        return Err("invalid paired-output segment".into());
    }

    let source_tag_lufs =
        sda_native::mp4_extract::programme_loudness(input, codec);
    let started = Instant::now();
    let mut engine = MobileEngine::new(
        EngineConfig {
            direct_object_hrtf: true,
            directional_hrtf: true,
            hrtf_wet_weight: 0.0,
            ..Default::default()
        },
        None,
    )?;
    engine.load_hrtf(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../../assets/hrtf/apple-hrtfhq-v1/hrtf-dense/hrtf-set.json"
    ))?;

    let open_started = Instant::now();
    let duration_ms = engine.open_packet_file(input_text, codec)?;
    let index_seconds = open_started.elapsed().as_secs_f64();
    let expected_frames = duration_ms.saturating_mul(48);
    let segment_start = (segment_start_seconds * SAMPLE_RATE as f64).round() as u64;
    let segment_end =
        ((segment_start_seconds + segment_length_seconds) * SAMPLE_RATE as f64).round() as u64;

    engine.set_volume_balance(true)?;
    engine.set_apple_loudness(true)?;
    let start_call = Instant::now();
    let output = Arc::new(Capture {
        state: Mutex::new(CaptureState {
            meters: MeterSet::new(),
            first_output_after_start: None,
            first_nonzero_after_start: None,
        }),
        measured_frames: AtomicU64::new(0),
        consumed_frames: AtomicU64::new(0),
        expected_frames,
        segment_start,
        segment_end,
        start_call,
        stop: AtomicBool::new(false),
    });
    engine.start(output.clone())?;
    engine.set_spatial_enhancement(true)?;

    let deadline = Instant::now() + Duration::from_secs(1800);
    let mut next_report = 30 * SAMPLE_RATE;
    loop {
        while engine
            .decoded_sample_pos()
            .saturating_sub(engine.playback_status().consumed_sample_pos)
            > 96_000
            && !engine.playback_status().preparing_audio
        {
            if Instant::now() >= deadline {
                return Err("native output stalled".into());
            }
            std::thread::sleep(Duration::from_millis(1));
        }
        let (_, done) = engine.pull_packet_file(4096)?;
        let captured = output.measured_frames.load(Ordering::Acquire);
        if captured >= next_report {
            eprintln!(
                "PAIRED_OUTPUT_PROGRESS track={track} seconds={:.3} elapsed={:.3}",
                captured as f64 / SAMPLE_RATE as f64,
                started.elapsed().as_secs_f64()
            );
            next_report += 30 * SAMPLE_RATE;
        }
        if done {
            break;
        }
        if Instant::now() >= deadline {
            return Err("native feeder timed out".into());
        }
    }

    engine.finish()?;
    while output.measured_frames.load(Ordering::Acquire) < expected_frames {
        if Instant::now() >= deadline {
            return Err(format!(
                "native output drain timed out at {} of {} frames",
                output.measured_frames.load(Ordering::Acquire),
                expected_frames
            )
            .into());
        }
        std::thread::sleep(Duration::from_millis(5));
    }

    let status = engine.playback_status();
    let elapsed_seconds = started.elapsed().as_secs_f64();
    output.stop.store(true, Ordering::Release);
    engine.stop();
    let state = output.state.lock().unwrap();
    let full_measurement = state.meters.full.integrated();
    let first_second = state.meters.first_second.integrated();
    let first_ten_seconds = state.meters.first_ten_seconds.integrated();
    let segment_measurement = state.meters.segment.integrated();
    let early: Vec<_> = state
        .meters
        .early
        .iter()
        .enumerate()
        .map(|(index, meter)| {
            serde_json::json!({
                "startSeconds": index as f64 * 0.5,
                "endSeconds": (index + 1) as f64 * 0.5,
                "measurement": meter.integrated(),
            })
        })
        .collect();
    let (expected_source_gain_db, expected_program_gain_db) =
        expected_gains(codec, source_tag_lufs);
    let result = serde_json::json!({
        "track": track,
        "codec": codec,
        "sourceTagLufs": source_tag_lufs,
        "appleTargetLufs": sda_native::balance::APPLE_TARGET_LUFS,
        "durationSeconds": duration_ms as f64 / 1000.0,
        "framesExpected": expected_frames,
        "framesMeasured": output.measured_frames.load(Ordering::Acquire),
        "framesConsumed": output.consumed_frames.load(Ordering::Acquire),
        "indexSeconds": index_seconds,
        "firstOutputAfterStartSeconds": state.first_output_after_start,
        "firstNonzeroAfterStartSeconds": state.first_nonzero_after_start,
        "elapsedSeconds": elapsed_seconds,
        "firstSecond": {
            "startSeconds": 0.0,
            "endSeconds": 1.0,
            "measurement": first_second,
        },
        "firstTenSeconds": {
            "startSeconds": 0.0,
            "endSeconds": 10.0,
            "samplePeak": state.meters.first_ten_peak,
            "measurement": first_ten_seconds,
        },
        "sameSegment": {
            "startSeconds": segment_start_seconds,
            "endSeconds": segment_start_seconds + segment_length_seconds,
            "samplePeak": state.meters.segment_peak,
            "measurement": segment_measurement,
        },
        "earlyHalfSecondWindows": early,
        "fullTrack": {
            "samplePeak": state.meters.full_peak,
            "measurement": full_measurement,
        },
        "gains": {
            "actualSourceGainDb": status.source_normalization_gain_db,
            "expectedSourceGainDb": expected_source_gain_db,
            "actualProgrammeGainDb": status.program_gain_db,
            "expectedProgrammeGainDb": expected_program_gain_db,
            "renderedProgrammeGainDb": status.rendered_program_gain_db,
            "rendererProgrammeEnabled": status.renderer_program_enabled,
        },
        "status": {
            "programmeBalancePolicy": status.programme_balance_policy,
            "volumeBalanceEnabled": status.volume_balance_enabled,
            "volumeBalanceEligible": status.volume_balance_eligible,
            "decodedSamplePos": status.decoded_sample_pos,
            "consumedSamplePos": status.consumed_sample_pos,
        },
        "pcmPersisted": false,
    });
    eprintln!("PAIRED_OUTPUT_RESULT {}", result);
    assert!(
        full_measurement.integrated_lufs.is_some(),
        "full rendered output did not produce a measurable loudness"
    );
    assert!(
        first_ten_seconds.integrated_lufs.is_some(),
        "first ten seconds did not produce a measurable loudness"
    );
    assert!(
        segment_measurement.integrated_lufs.is_some(),
        "same segment did not produce a measurable loudness"
    );
    Ok(())
}
