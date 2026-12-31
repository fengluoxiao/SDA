//! SDA native renderer engine library.
//!
//! Platform-neutral core split out of the desktop sidecar binary: engine,
//! sources, protocol data types, render worker and telemetry live here so the
//! same crate drives the Windows/macOS/Linux sidecar and (via sda-native)
//! the Android/iOS audio engines. Process IO (stdin/stdout JSONL) stays in
//! the binary.

use std::{
    collections::{BTreeMap, HashMap, VecDeque},
    io::{self, Read, Write},
    sync::{
        Arc, RwLock,
        atomic::{AtomicBool, AtomicU64, AtomicU8, Ordering},
    },
    thread,
    time::{Duration, Instant},
};

use serde::{Deserialize, Serialize};

const PROTOCOL: u32 = 7;
pub const OBJECT_EXTENT_ALGORITHM: &str = object_extent::ALGORITHM;
const MAX_SOURCES: usize = 128;
const HIGH_DENSITY_ADM_OBJECTS: usize = 64;
const MAX_PENDING_SAMPLES: usize = 480_000; // 10 s @ 48 kHz per source.
const FRAME_JSON: u8 = b'J';
const FRAME_PCM: u8 = b'P';
/// Atomic collection of all mono source blocks for one decoded codec frame.
const FRAME_PCM_BATCH: u8 = b'B';
/// Validated final-output headphone FIR payload: preamp + independent L/R taps.
const FRAME_HEADPHONE_FIR: u8 = b'H';
const NATIVE_RENDERER_MAX_JSON_BYTES: usize = 16 * 1024;
const MAX_HEADPHONE_FIR_TAPS: usize = 32_768;
const DEFAULT_OBJECT_RAMP: u32 = 128;
// Calibrated HRTFs and VBAP already define speaker levels. Acoustic reference
// SPL and a program's LKFS delivery limit do not imply per-source attenuation.
const ROOM_SPEAKER_REFERENCE_GAIN: f32 = 1.0;
pub const STEREO_FIFO_CAPACITY_FRAMES: usize = 48_000 * 8;
pub const STEREO_FIFO_TARGET_FRAMES: usize = 16_384;
/// Prebuffer before the WASAPI callback may start pulling: 8192 frames is
/// about 170 ms of program, enough to absorb decode jitter at startup.
pub const STEREO_FIFO_START_FRAMES: usize = 8_192;
/// Keep browser object-activity semantics: −60 dBFS source signal held for 200 ms.
const OBJECT_ACTIVITY_THRESHOLD: f32 = 0.001;
// Preserve DAC-aligned activity through the synchronized prebuffer window.
const OBJECT_ACTIVITY_QUEUE_CAPACITY: usize = 512;

#[cfg(target_os = "android")]
pub mod aaudio_output;
mod adm_zone;
#[cfg(any(target_os = "android", test))]
pub mod android_audio_cpu;
pub mod authored;
pub mod bed_export;
pub mod bus_renderer;
pub mod callback_output;
pub mod cinema;
pub mod convolution;
mod front_ear;
#[cfg(test)]
mod front_presentation_tests;
#[cfg(target_os = "android")]
pub mod nnapi_runtime;
#[cfg(test)]
mod object_extent_experiment;
#[cfg(test)]
mod object_independence_tests;
pub mod reference_convolution;
#[cfg(test)]
mod selected_base_tests;
mod shared_clarity;
#[cfg(test)]
mod shared_clarity_integration_tests;
mod shared_depth;
#[cfg(test)]
mod spatial_contract_tests;
mod spatial_cues;
#[cfg(test)]
mod spatial_literature_audit;
#[cfg(test)]
mod spatial_mode_transition_tests;
pub mod spectral_accelerator;
pub const SPATIAL_BALANCE_ALGORITHM: &str = "perceptual-mask-transient-measured-headroom-v3";
pub const BUILD_REVISION: &str = env!("SDA_RENDERER_REVISION");
fn default_reference_set() -> String {
    "hrtf-dense".into()
}
fn default_reference_gain() -> f32 {
    0.5011872
}
#[cfg(target_vendor = "apple")]
mod apple_fft;
mod audio_executor;
mod compatible_pcm;
pub mod direct_renderer;
pub mod directional;
pub mod dsp;
mod filter_preparation;
pub mod focus;
mod front_common;
mod object_extent;
pub mod plain_downmix;
mod triangle_support;
#[cfg(feature = "pcm-diagnostic")]
pub use front_common::audit_reference_meter;
mod auxiliary_balance;
mod diffuse_field;
mod directional_detail;
pub mod listening_profile;
mod master_preamp;
mod output_dynamics;
mod perceptual_masking;
#[cfg(test)]
mod rear_motion_tests;
mod spatial_balance;
mod temporal_detail;

pub use sda_render_metadata as dolby_trim;
#[cfg(test)]
mod auxiliary_balance_tests;
mod dolby_trim_render;
pub mod hardware;
mod head_motion;
#[allow(dead_code)]
pub mod headphone;
pub mod hrtf;
pub mod monitor;
pub mod near_field;
pub mod output_device;
#[cfg(test)]
mod production_output_tests;
mod spatial_layer;
mod spatial_presentation;
#[cfg(test)]
mod temporal_detail_integration_tests;
mod true_peak_detector;
mod true_peak_guard;
pub const SPATIAL_PRESENTATION_ALGORITHM: &str = spatial_presentation::ALGORITHM;
mod android_output_policy;
#[cfg(test)]
mod atmos_front_pair_probe;
pub mod cpu_budget;
#[cfg(test)]
mod ku100_motion_probe;
#[cfg(test)]
mod ku100_song_probe;
pub mod live_spatial_cues;
#[cfg(any(test, feature = "pcm-diagnostic"))]
pub mod mix_parity_probe;
#[cfg(test)]
mod near_field_scene_tests;
pub mod object_mixer;
pub mod occlusion;
pub mod output_monitor;
mod output_pull;
pub mod pcm_coverage;
pub mod pcm_ring;
pub mod performance;
pub mod performance_simulation;
pub mod protocol;
pub mod realtime;
pub mod reference_room;
pub mod remote_audio;
pub mod remote_sync;
pub mod render_command;
#[cfg(test)]
mod sd660_perf_tests;
pub mod source_extent;
pub mod spatial;
mod stereo_bass;
#[cfg(test)]
mod stereo_bass_tests;
pub mod stereo_fifo;
pub const STEREO_BASS_PRESERVATION: &str = "front-direct-mirror-lowband-v2";
pub mod vbap;

pub mod device_output;

pub mod output_manager;

#[derive(Debug, Deserialize)]
#[serde(untagged)]
pub enum SpeakerFocus {
    Single(String),
    Multiple(Vec<String>),
}

#[derive(Debug, Deserialize)]
#[serde(tag = "type", rename_all = "camelCase")]
pub enum Command {
    SetDownmixTrims {
        updates: Vec<dolby_trim::TrimUpdate>,
    },
    SetPerformance {
        enabled: bool,
        path: Option<String>,
    },
    Hello {
        protocol: u32,
    },
    Configure {
        sample_rate: u32,
        channels: u16,
    },
    AddSource {
        id: String,
        at: Option<u64>,
        #[serde(rename = "bedLabel")]
        bed_label: Option<String>,
    },
    SetSourceExtent {
        settings: source_extent::Settings,
    },
    SetNearField {
        settings: near_field::Settings,
    },
    SetDirectionalHrtf {
        enabled: bool,
    },
    SetBinauralEnabled {
        enabled: bool,
    },
    SetObjectRendering {
        enabled: bool,
    },
    SetLfeMuted {
        muted: bool,
    },
    SetSpeakerMutes {
        names: Vec<String>,
        focus: Option<SpeakerFocus>,
    },
    SetVolume {
        volume: f32,
    },
    SetSpatialEnhancement {
        enabled: bool,
    },
    SetListeningProfile {
        settings: listening_profile::Settings,
    },
    SetReferenceMonitor {
        id: String,
        layout: String,
        #[serde(default = "default_reference_set")]
        set: String,
        #[serde(default = "default_reference_gain")]
        gain: f32,
    },
    SetAuthoredProcessing {
        settings: authored::Processing,
    },
    ConfigureAuthoredScene {
        scene: authored::Scene,
    },
    SetSpatialLayerGain {
        #[serde(rename = "gainDb")]
        gain_db: f32,
    },
    SetMasterPreamp {
        #[serde(rename = "gainDb")]
        gain_db: f32,
    },
    SetComparisonGain {
        #[serde(rename = "gainDb")]
        gain_db: f32,
    },
    SetAppleLoudness {
        enabled: bool,
    },
    SetProgramEnabled {
        enabled: bool,
    },
    SetProgramGain {
        gain: f32,
        at: Option<u64>,
    },
    SetBinauralEq {
        low: f32,
        mid: f32,
        high: f32,
        #[serde(rename = "lowCut")]
        low_cut: bool,
    },
    ClearHeadphoneCompensation,
    SetOutputDeviceProfile {
        profile: output_device::Profile,
    },
    RemoveSource {
        id: String,
        at: u64,
    },
    /// Reference transport. Production Electron integration upgrades samples to
    /// framed binary blocks while preserving `start` and the source lifecycle.
    Feed {
        id: String,
        start: u64,
        samples: Vec<f32>,
    },
    SetGain {
        id: String,
        gain: f32,
        ramp: u32,
        at: Option<u64>,
    },
    SetMuted {
        id: String,
        muted: bool,
        at: Option<u64>,
    },
    /// Full codec object metadata. Native applies it before PCM at `sample_pos`.
    ObjectEvents {
        events: Vec<NativeObjectEvent>,
    },
    HeadPose {
        orientation: [f32; 4],
    },
    /// Load one bundled calibrated v4 asset family relative to SDA_HRTF_ROOT.
    SetHrtf {
        set: String,
        #[serde(rename = "wetWeight")]
        wet_weight: f32,
    },
    /// Changes the virtual physical speaker layout used for VBAP, bed snapping,
    /// and HRTF buses. The sidecar remains a stereo binaural output device.
    SetLayout {
        layout: String,
    },
    /// Announces the active codec before its first PCM batch. The codec still
    /// selects the format layout; the user's continuous object HRTF preference
    /// applies uniformly across codecs.
    SetProgramCodec {
        codec: String,
    },
    SetObjectHrtf {
        enabled: bool,
    },
    SetStereoMode {
        mode: StereoMode,
    },
    SetCinema {
        settings: cinema::Settings,
        profile: Option<String>,
    },
    /// Explicit exclusive output ownership. Defaults to muted while transport
    /// and HRTF preparation are being validated beside Web Audio.
    SetOutputActive {
        active: bool,
    },
    /// Set the authoritative codec-clock origin and atomically begin native output.
    StartAt {
        origin: u64,
    },
    ClearHeadPose,
    Pause {
        paused: bool,
    },
    Reset {
        origin: u64,
    },
    SeekReset {
        origin: u64,
        target: u64,
    },
    Health,
    ListOutputDevices,
    OpenAsioControlPanel,
    SetRemoteLocalMute {
        muted: bool,
    },
    SetRemoteEnd {
        sample: u64,
    },
    SetRemoteSync {
        enabled: bool,
        #[serde(rename = "startAtMs", default)]
        start_at_ms: u64,
        #[serde(rename = "stopAtMs", default)]
        stop_at_ms: u64,
        #[serde(rename = "bufferMs", default)]
        buffer_ms: u64,
    },
    SetRemoteOutput {
        address: Option<String>,
        token: Option<String>,
    },
    SetOutputDevice {
        #[serde(flatten)]
        settings: output_manager::Settings,
    },
    Shutdown,
}

/// Receives renderer events (ACKs, object activity, health). The sidecar
/// writes JSONL to stdout; an Android/iOS host installs a bridge sink that
/// forwards to JNI. Sink implementations must not call [`write_event`].
pub trait EventSink: Send + Sync {
    fn emit(&self, event: &Event);
}

/// JSONL-over-stdout sink used by the desktop sidecar (default when no other
/// sink is installed).
pub struct StdoutEventSink;

impl EventSink for StdoutEventSink {
    fn emit(&self, event: &Event) {
        let stdout = io::stdout();
        let mut out = stdout.lock();
        if serde_json::to_writer(&mut out, event).is_ok() {
            let _ = writeln!(out);
            let _ = out.flush();
        }
    }
}

static EVENT_SINK: RwLock<Option<Arc<dyn EventSink>>> = RwLock::new(None);

/// Route all subsequent [`write_event`] output through a custom sink
/// (e.g. a JNI bridge). Call once during engine startup.
pub fn install_event_sink(sink: Arc<dyn EventSink>) {
    *EVENT_SINK.write().expect("event sink lock") = Some(sink);
}

/// Consumer of rendered stereo frames: pulls from the engine FIFO and
/// delivers them to a platform device. Desktop sidecar: [`CpalOutput`].
/// Android (T2.2): AAudio. Host verification: [`WavDumpOutput`].
pub trait AudioOutput: Send + Sync {
    fn run(
        self: Arc<Self>,
        fifo: Arc<stereo_fifo::StereoFifo>,
        telemetry: Arc<RuntimeTelemetry>,
        commands: Arc<render_command::RenderCommandQueue>,
    );
}

/// Drains the engine FIFO into a 16-bit stereo WAV file and self-terminates
/// once the FIFO has gone idle after producing audio. Host verification
/// utility (plan T1.7); not a real-time output.
pub struct WavDumpOutput {
    pub path: std::path::PathBuf,
    pub sample_rate: u32,
    /// Cooperative stop: set to true to make the writer flush its buffer to
    /// disk and exit. Without this, a continuously fed sink never goes idle
    /// and the buffered audio never reaches the file.
    pub stop: Arc<std::sync::atomic::AtomicBool>,
}

impl WavDumpOutput {
    pub fn new(path: impl Into<std::path::PathBuf>, sample_rate: u32) -> Self {
        Self {
            path: path.into(),
            sample_rate,
            stop: Arc::new(std::sync::atomic::AtomicBool::new(false)),
        }
    }
}

impl AudioOutput for WavDumpOutput {
    fn run(
        self: Arc<Self>,
        fifo: Arc<stereo_fifo::StereoFifo>,
        telemetry: Arc<RuntimeTelemetry>,
        _commands: Arc<render_command::RenderCommandQueue>,
    ) {
        let mut interleaved: Vec<f32> = Vec::new();
        let mut block = [0.0_f32; 2048];
        let mut idle_polls = 0_u32;
        let mut dump_polls = 0_u32;
        loop {
            if self.stop.load(std::sync::atomic::Ordering::Relaxed) {
                break;
            }
            fifo.apply_flush_from_consumer();
            let popped = fifo.pop_into_f32(&mut block, 2);
            dump_polls += 1;
            if dump_polls % 200 == 0 {
                eprintln!(
                    "wavdump alive: popped_now={popped} buffered={} idle={} fifo_read={}",
                    interleaved.len() / 2,
                    idle_polls,
                    fifo.available_read()
                );
            }
            if popped > 0 {
                interleaved.extend_from_slice(&block[..popped * 2]);
                idle_polls = 0;
                // Device-callback contract: report consumption on the codec
                // clock so hosts can derive the presentation position.
                telemetry
                    .callback_consumed_sample_pos
                    .fetch_add(popped as u64, std::sync::atomic::Ordering::Release);
            } else {
                // Device-callback contract: acknowledge producer flush epochs
                // (seek/pause) or the render worker blocks forever waiting.
                fifo.apply_flush_from_consumer();
                idle_polls += 1;
                // Exit after rendered+drained audio settled, or after a hard
                // idle ceiling so hosts/tests cannot leak this thread when
                // nothing ever renders.
                if (interleaved.len() >= 48 && idle_polls >= 60) || idle_polls >= 3000 {
                    break;
                }
                std::thread::sleep(std::time::Duration::from_millis(10));
            }
        }
        if interleaved.is_empty() {
            return;
        }
        if let Some(parent) = self.path.parent() {
            let _ = std::fs::create_dir_all(parent);
        }
        if let Ok(bytes) = encode_wav_i16(&interleaved, self.sample_rate) {
            let _ = std::fs::write(&self.path, bytes);
        }
    }
}

/// Minimal 16-bit PCM WAV encoder for arbitrary channel counts.
pub fn encode_wav_i16_multichannel(
    interleaved: &[f32],
    sample_rate: u32,
    channels: u16,
) -> Vec<u8> {
    let data_len = (interleaved.len() * 2) as u32;
    let block_align = channels * 2;
    let mut out = Vec::with_capacity(44 + data_len as usize);
    out.extend_from_slice(b"RIFF");
    out.extend_from_slice(&(36 + data_len).to_le_bytes());
    out.extend_from_slice(b"WAVEfmt ");
    out.extend_from_slice(&16_u32.to_le_bytes());
    out.extend_from_slice(&1_u16.to_le_bytes());
    out.extend_from_slice(&channels.to_le_bytes());
    out.extend_from_slice(&sample_rate.to_le_bytes());
    out.extend_from_slice(&(sample_rate * u32::from(block_align)).to_le_bytes());
    out.extend_from_slice(&block_align.to_le_bytes());
    out.extend_from_slice(&16_u16.to_le_bytes());
    out.extend_from_slice(b"data");
    out.extend_from_slice(&data_len.to_le_bytes());
    for sample in interleaved {
        let clamped = sample.clamp(-1.0, 1.0);
        out.extend_from_slice(&((clamped * 32767.0) as i16).to_le_bytes());
    }
    out
}

/// Minimal 16-bit PCM WAV encoder (RIFF header + interleaved stereo).
pub fn encode_wav_i16(interleaved: &[f32], sample_rate: u32) -> std::io::Result<Vec<u8>> {
    let data_len = (interleaved.len() * 2) as u32;
    let mut out = Vec::with_capacity(44 + data_len as usize);
    out.extend_from_slice(b"RIFF");
    out.extend_from_slice(&(36 + data_len).to_le_bytes());
    out.extend_from_slice(b"WAVEfmt ");
    out.extend_from_slice(&16_u32.to_le_bytes()); // fmt chunk size
    out.extend_from_slice(&1_u16.to_le_bytes()); // PCM
    out.extend_from_slice(&2_u16.to_le_bytes()); // stereo
    out.extend_from_slice(&sample_rate.to_le_bytes());
    out.extend_from_slice(&(sample_rate * 4).to_le_bytes()); // byte rate
    out.extend_from_slice(&4_u16.to_le_bytes()); // block align
    out.extend_from_slice(&16_u16.to_le_bytes()); // bits
    out.extend_from_slice(b"data");
    out.extend_from_slice(&data_len.to_le_bytes());
    for sample in interleaved {
        let clamped = sample.clamp(-1.0, 1.0);
        out.extend_from_slice(&((clamped * 32767.0) as i16).to_le_bytes());
    }
    Ok(out)
}

/// Emit a renderer event through the installed sink (stdout JSONL by default).
pub fn write_event(event: &Event) {
    let sink = EVENT_SINK.read().expect("event sink lock");
    match sink.as_ref() {
        Some(sink) => sink.emit(event),
        None => StdoutEventSink.emit(event),
    }
}

#[derive(Debug, Serialize)]
#[serde(tag = "type", rename_all = "camelCase")]
pub enum Event<'a> {
    MonitorState {
        settings: &'a monitor::Settings,
        #[serde(rename = "profileOwned")]
        profile_owned: bool,
    },
    FilePlayback {
        data: serde_json::Value,
    },
    OutputDevices {
        status: output_manager::Status,
        devices: Vec<output_manager::Endpoint>,
    },
    Ready {
        protocol: u32,
        sample_rate: u32,
        output_channels: u16,
        /// Optional control features understood by this sidecar build.
        /// Electron uses this to keep older bundled binaries compatible.
        features: &'static [&'static str],
    },
    Ack {
        command: &'a str,
        accepted: bool,
        detail: Option<&'a str>,
    },
    BatchAck {
        start: u64,
        samples: u32,
        accepted: bool,
        detail: Option<&'a str>,
    },
    /// DAC-aligned post-source-gain/post-mute object activity for visual feedback.
    ObjectActivity {
        sample_pos: u64,
        ids: &'a [u32],
    },
    Health(Health),
    Error {
        detail: String,
    },
}

#[derive(Debug, Serialize, Clone)]
#[serde(rename_all = "camelCase")]
pub struct Health {
    remote_synchronized: bool,
    remote_sync_waiting: bool,
    sample_pos: u64,
    render_sample_pos: u64,
    active_sources: usize,
    underrun_samples: u64,
    callback_count: u64,
    callback_max_micros: u64,
    callback_fifo_underrun_frames: u64,
    output_peak: f32,
    output_max_sample_step: f32,
    output_max_step_sample: u64,
    output_large_steps: u64,
    output_last_large_step_sample: u64,
    monitor_enabled: bool,
    hardware_simulation_enabled: bool,
    hardware_input_db: f32,
    renderer_revision: &'static str,
    stereo_bass_preservation_active: bool,
    stereo_bass_preservation_algorithm: &'static str,
    spatial_enhancement_enabled: bool,
    spatial_balance_algorithm: &'static str,
    spatial_presentation_algorithm: &'static str,
    spatial_presentation_active: bool,
    head_prediction_lead_degrees: f32,
    temporal_detail_enabled: bool,
    authored_playback: bool,
    authored_policy: &'static str,
    master_preamp_db: f32,
    program_enabled: bool,
    program_gain_db: f64,
    programme_output_makeup_db: f32,
    fifo_frames_available: usize,
    render_block_count: u64,
    render_block_mean_micros: u64,
    render_block_max_micros: u64,
    render_worst_prepare_micros: u64,
    render_worst_fast_mix_micros: u64,
    render_worst_fast_reduce_micros: u64,
    render_worst_sample_micros: u64,
    render_worst_directional_micros: u64,
    render_worst_direct_micros: u64,
    render_worst_bus_micros: u64,
    output_sample_rate: u32,
    output_channels: u16,
    paused: bool,
    reference_mix: bool,
    output_active: bool,
    hrtf_ready: bool,
    binaural_enabled: bool,
    route_update_count: u64,
    layout: &'static str,
    spatial_bus_count: usize,
    direct_object_hrtf: bool,
    directional_hrtf: bool,
    object_convolver_count: usize,
    continuous_object_count: usize,
    direct_object_count: usize,
    fast_object_count: usize,
    /// Per-object [distance_gain, occlusion] averages for depth-rendering
    /// diagnostics; zeroed when no objects are active.
    distance_gain_mean: f32,
    occlusion_shaded_sources: usize,
    /// Input RMS per source class over the last health interval (dBFS, -200
    /// when silent): the bed-vs-object balance probe.
    bed_rms_db: f32,
    object_rms_db: f32,
}

#[derive(Clone, Debug, PartialEq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct NativeObjectEvent {
    id: u32,
    sample_pos: u64,
    has_pos: bool,
    pos: [f32; 3],
    gain_db: f32,
    size: [f32; 3],
    #[serde(default)]
    diffuse: f32,
    #[serde(default)]
    horizontal_only: bool,
    #[serde(default)]
    zone_exclusion: Vec<adm_zone::Zone>,
    /// Cartesian object coordinates are directional unless this physical
    /// distance is explicitly supplied by the codec.
    #[serde(default)]
    distance_m: Option<f32>,
    #[serde(default)]
    distance_infinite: bool,
    #[serde(default = "default_object_ramp")]
    ramp_duration: u32,
}

impl NativeObjectEvent {
    /// Convenience builder for unconstrained decoder/test events. Authored
    /// constraints use the complete serialized event contract in FrameRouter.
    #[allow(clippy::too_many_arguments)]
    pub fn from_decoder_contract(
        id: u32,
        sample_pos: u64,
        has_pos: bool,
        pos: [f32; 3],
        gain_db: f32,
        size: [f32; 3],
        distance_m: Option<f32>,
        distance_infinite: bool,
        ramp_duration: u32,
    ) -> Self {
        Self {
            id,
            sample_pos,
            has_pos,
            pos,
            gain_db,
            size,
            diffuse: 0.0,
            horizontal_only: false,
            zone_exclusion: Vec::new(),
            distance_m,
            distance_infinite,
            ramp_duration,
        }
    }
}

pub fn default_object_ramp() -> u32 {
    DEFAULT_OBJECT_RAMP
}

#[derive(Clone, Copy)]
pub struct GainEvent {
    gain: f32,
    ramp: u32,
}

#[derive(Clone, Copy)]
pub struct ProgramGainEvent {
    gain: f32,
}

#[derive(Clone)]
pub struct SpatialEvent {
    position: [f32; 3],
    spread: f32,
    extent: [f32; 3],
    diffuse: f32,
    horizontal_only: bool,
    zone_exclusion: std::sync::Arc<[adm_zone::Zone]>,
    distance_m: Option<f32>,
    distance_infinite: bool,
    /// A distance-only update must not replace an in-flight authored trajectory.
    depth_only: bool,
    ramp: u32,
}

#[derive(Clone)]
struct ProjectedSourceMotion {
    position: [f32; 3],
    extent: [f32; 3],
    spread: f32,
    diffuse: f32,
    horizontal_only: bool,
    zone_exclusion: std::sync::Arc<[adm_zone::Zone]>,
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum SourceKind {
    Object,
    Bed,
}

#[derive(Clone, Copy)]
pub struct RouteGains {
    buses: [f32; vbap::MAX_BUS_COUNT],
    lfe: f32,
}

pub struct StereoEq {
    left: [dsp::Biquad; 4],
    right: [dsp::Biquad; 4],
    headroom_gain: f32,
}

impl StereoEq {
    fn new(sample_rate: u32, bands: [f32; 3], low_cut: bool) -> Result<Self, String> {
        let low = bands[0].clamp(-12.0, 12.0);
        let mid = bands[1].clamp(-12.0, 12.0);
        let high = bands[2].clamp(-12.0, 12.0);
        // Conservative equivalent of the browser's sampled headroom scan.
        let max_boost = low.max(0.0) + mid.max(0.0) + high.max(0.0);
        let headroom_gain = if max_boost > 1e-6 {
            10.0_f32.powf((-max_boost - 0.2) / 20.0)
        } else {
            1.0
        };
        let filters = [
            dsp::Biquad::lowshelf(sample_rate, 120.0, 0.7, low)?,
            dsp::Biquad::peaking(sample_rate, 1200.0, 0.8, mid)?,
            dsp::Biquad::highshelf(sample_rate, 6000.0, 0.7, high)?,
            dsp::Biquad::lowshelf(sample_rate, 180.0, 0.7, if low_cut { -3.0 } else { 0.0 })?,
        ];
        Ok(Self {
            left: filters,
            right: filters,
            headroom_gain,
        })
    }

    fn process(&mut self, left: f32, right: f32) -> [f32; 2] {
        let mut left = left * self.headroom_gain;
        let mut right = right * self.headroom_gain;
        for filter in &mut self.left {
            left = filter.process(left);
        }
        for filter in &mut self.right {
            right = filter.process(right);
        }
        [left, right]
    }
}

pub struct LfePath {
    lowpass: dsp::Lr4Lowpass,
    compressor: dsp::MonoCompressor,
    delay: [f32; convolution::DEFAULT_PARTITION],
    cursor: usize,
}

impl LfePath {
    fn new(sample_rate: u32) -> Self {
        Self {
            lowpass: dsp::Lr4Lowpass::new(sample_rate, 120.0)
                .expect("output sample rate must support the 120 Hz LFE filter"),
            compressor: dsp::MonoCompressor::lfe(sample_rate),
            delay: [0.0; convolution::DEFAULT_PARTITION],
            cursor: 0,
        }
    }

    fn process(&mut self, input: f32) -> f32 {
        let output = self.delay[self.cursor];
        self.delay[self.cursor] = self.compressor.process(self.lowpass.process(input));
        self.cursor = (self.cursor + 1) % self.delay.len();
        output
    }

    fn reset(&mut self) {
        self.lowpass.reset();
        self.compressor.reset();
        self.delay.fill(0.0);
        self.cursor = 0;
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum StereoMode {
    Original,
    Dry,
    Room,
}

pub struct Source {
    perf_mix_ns: u64,
    perf_mix_samples: u64,
    bass_split: Option<cinema::BassSplit>,
    direct: Option<Box<direct_renderer::DirectSource>>,
    continuous: Option<Box<directional::ContinuousSource>>,
    continuous_mix: f32,
    continuous_active: bool,
    motion_cues: spatial_cues::MotionCues,
    /// Automatic exact-direction mode for objects above the selected layout's
    /// highest speaker ring. This is separate from the user's global toggle.
    auto_sky_directional: bool,
    fast_mixed: bool,
    near_target: [f32; 2],
    near_spatial: near_field::Target,
    samples: pcm_ring::AbsolutePcmRing,
    kind: SourceKind,
    /// Canonical decoder bed label retained so a layout change can re-resolve it.
    bed_label: Option<String>,
    authored_bed_position: Option<[f32; 3]>,
    bed_events: BTreeMap<u64, String>,
    /// Parsed once at declaration; avoids source-ID parsing in the mix loop.
    object_id: Option<u32>,
    activity_until: u64,
    gain_events: BTreeMap<u64, GainEvent>,
    auxiliary_route: auxiliary_balance::Route,
    auxiliary_protection: f32,
    auxiliary_route_at: u64,
    auxiliary_weight: f32,
    temporal_detail: temporal_detail::SourceState,
    directional_detail: directional_detail::SourceState,
    dolby_trim: dolby_trim_render::SourceTrim,
    dolby_y_scale: f32,
    spatial_layer_gain: f32,
    spatial_layer_target: f32,
    spatial_layer_bed_weight: f32,
    spatial_layer_rear_bed_weight: f32,
    gain: f32,
    target_gain: f32,
    ramp_remaining: u32,
    ramp_step: f32,
    remove_at: Option<u64>,
    position: [f32; 3],
    spread: f32,
    extent: [f32; 3],
    diffuse: f32,
    horizontal_only: bool,
    zone_exclusion: std::sync::Arc<[adm_zone::Zone]>,
    diffusion_mix: f32,
    diffuse_route: [f32; vbap::MAX_BUS_COUNT],
    envelopment_route: [f32; vbap::MAX_BUS_COUNT],
    spatial_events: BTreeMap<u64, SpatialEvent>,
    motion: Option<SpatialEvent>,
    bus_gains: [f32; vbap::MAX_BUS_COUNT],
    bus_targets: [f32; vbap::MAX_BUS_COUNT],
    bus_steps: [f32; vbap::MAX_BUS_COUNT],
    // Scalar route envelope, independent of virtual-speaker geometry.
    bus_level: f32,
    bus_level_step: f32,
    lfe_gain: f32,
    lfe_target: f32,
    lfe_step: f32,
    bus_ramp_remaining: u32,
    availability: f32,
    availability_target: f32,
    availability_step: f32,
    availability_ramp_remaining: u32,
    last_audible_at: u64,
    muted: bool,
    mute_events: BTreeMap<u64, bool>,
    /// Suspended sources skip PCM and mixing work while metadata and envelopes
    /// retain their codec timing. PCM, gain events, or an unmute wake the source.
    suspended: bool,
    /// Smoothed inverse-distance loudness, enabled only by explicit codec metres.
    distance_gain: f32,
    /// Finite codec distance in metres; infinity is retained separately so it
    /// cannot accidentally fall back to a user coordinate-to-distance mapping.
    distance_m: Option<f32>,
    distance_infinite: bool,
    /// Per-ear openness for the existing artistic source interaction effect.
    /// These values are not physical obstacle metadata.
    occlusion_targets: [f32; 2],
}

impl Source {
    fn render_position(&self) -> [f32; 3] {
        [
            self.position[0],
            self.position[1] * self.dolby_y_scale,
            self.position[2],
        ]
    }
}
impl Default for Source {
    fn default() -> Self {
        Self {
            perf_mix_ns: 0,
            perf_mix_samples: 0,
            samples: pcm_ring::AbsolutePcmRing::new(MAX_PENDING_SAMPLES),
            bass_split: None,
            direct: None,
            continuous: None,
            continuous_mix: 0.0,
            continuous_active: false,
            motion_cues: spatial_cues::MotionCues::default(),
            auto_sky_directional: false,
            fast_mixed: false,
            near_target: [1.0; 2],
            near_spatial: near_field::Target::identity(),
            kind: SourceKind::Bed,
            bed_label: None,
            authored_bed_position: None,
            bed_events: BTreeMap::new(),
            object_id: None,
            activity_until: 0,
            gain_events: BTreeMap::new(),
            auxiliary_route: Default::default(),
            auxiliary_protection: 0.0,
            auxiliary_route_at: u64::MAX,
            auxiliary_weight: 0.0,
            temporal_detail: Default::default(),
            directional_detail: Default::default(),
            dolby_trim: Default::default(),
            dolby_y_scale: 1.0,
            spatial_layer_gain: 1.0,
            spatial_layer_target: 1.0,
            spatial_layer_bed_weight: 0.0,
            spatial_layer_rear_bed_weight: 0.0,
            gain: 0.0,
            target_gain: 0.0,
            ramp_remaining: 0,
            ramp_step: 0.0,
            remove_at: None,
            position: [0.0, 1.0, 0.0],
            spread: 0.0,
            extent: [0.0; 3],
            diffuse: 0.0,
            horizontal_only: false,
            zone_exclusion: Default::default(),
            diffusion_mix: 0.0,
            diffuse_route: [0.0; vbap::MAX_BUS_COUNT],
            envelopment_route: [0.0; vbap::MAX_BUS_COUNT],
            spatial_events: BTreeMap::new(),
            motion: None,
            bus_gains: [0.0; vbap::MAX_BUS_COUNT],
            bus_targets: [0.0; vbap::MAX_BUS_COUNT],
            bus_steps: [0.0; vbap::MAX_BUS_COUNT],
            bus_level: 0.0,
            bus_level_step: 0.0,
            lfe_gain: 0.0,
            lfe_target: 0.0,
            lfe_step: 0.0,
            bus_ramp_remaining: 0,
            availability: 0.0,
            availability_target: 0.0,
            availability_step: 0.0,
            availability_ramp_remaining: 0,
            last_audible_at: 0,
            muted: false,
            mute_events: BTreeMap::new(),
            suspended: false,
            distance_gain: 1.0,
            distance_m: None,
            distance_infinite: false,
            occlusion_targets: [1.0; 2],
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ObjectActivitySnapshot {
    sample_pos: u64,
    ids: [u32; MAX_SOURCES],
    count: usize,
}

impl Default for ObjectActivitySnapshot {
    fn default() -> Self {
        Self::empty(0)
    }
}

impl ObjectActivitySnapshot {
    fn empty(sample_pos: u64) -> Self {
        Self {
            sample_pos,
            ids: [0; MAX_SOURCES],
            count: 0,
        }
    }

    fn active_ids(&self) -> &[u32] {
        &self.ids[..self.count]
    }

    fn has_same_ids(&self, other: &Self) -> bool {
        self.active_ids() == other.active_ids()
    }
}

#[derive(Default)]
pub struct RuntimeTelemetry {
    // Renderer worker publishes only DAC-consumed activity. Never accessed by
    // the audio device callback; mobile UI polling clones at most MAX_SOURCES IDs.
    object_activity: std::sync::Mutex<ObjectActivitySnapshot>,
    pub shutdown_requested: AtomicBool,
    pub output_device_mode: AtomicU64,
    pub output_device_xruns: AtomicU64,
    pub output_device_xruns_supported: AtomicBool,
    pub output_device_buffer_frames: AtomicU64,
    pub output_device_burst_frames: AtomicU64,
    pub output_device_error: std::sync::atomic::AtomicI32,
    pub output_device_recovering: AtomicBool,
    pub output_device_restarts: AtomicU64,
    pub output_device_performance_mode: std::sync::atomic::AtomicI32,
    /// Applied renderer state, published for mobile UI/diagnostics (not requested settings).
    pub hrtf_ready: AtomicBool,
    /// Renderer-applied diffuse-field selection (`0` off, `1` global,
    /// `2` per-source), read as one atomic value by the control thread before
    /// it prepares replacement spatial-cue banks.
    pub diffuse_field_mode: AtomicU8,
    pub direct_object_hrtf: AtomicBool,
    pub directional_hrtf: AtomicBool,
    pub near_field_enabled: AtomicBool,
    pub reference_monitor_enabled: AtomicBool,
    pub room_enabled: AtomicBool,
    pub spatial_cues_enabled: AtomicBool,
    pub stereo_bass_preservation_active: AtomicBool,
    /// Actual renderer envelope, separate from the controller's scheduled gain.
    program_gain_db_bits: AtomicU64,
    listener_yaw_degrees_bits: AtomicU64,
    pub program_enabled: AtomicBool,
    pub spatial_enhancement_enabled: AtomicBool,
    pub output_device_profiles: std::sync::atomic::AtomicU32,
    pub output_device_current_revision: AtomicU64,
    pub output_device_target_revision: AtomicU64,
    pub output_device_rejected_revision: AtomicU64,
    pub headphone_fir_active: AtomicBool,
    pub output_device_bypassed: AtomicBool,
    pub profile_monitor_enabled: AtomicBool,
    pub profile_hardware_enabled: AtomicBool,
    pub authored_playback: AtomicBool,
    pub auxiliary_balance_enabled: AtomicBool,
    pub temporal_detail_enabled: AtomicBool,
    temporal_detail_levels: [AtomicU64; 4],
    auxiliary_balance_levels: [AtomicU64; 4],
    pub object_convolver_count: AtomicU64,
    pub continuous_object_count: AtomicU64,
    /// Renderer-applied pause state exposed to mobile status polling.
    pub paused: AtomicBool,
    pub callback_output_enabled: AtomicBool,
    /// Codec timeline consumed by the audio output, never the worker's
    /// render-ahead clock. Read by mobile hosts as the presentation clock.
    pub callback_consumed_sample_pos: AtomicU64,
    pub callback_count: AtomicU64,
    callback_max_micros: AtomicU64,
    callback_fifo_underrun_frames: AtomicU64,
    output: output_monitor::OutputTelemetry,
    pub render_block_count: AtomicU64,
    render_block_total_micros: AtomicU64,
    render_block_max_micros: AtomicU64,
    render_worst_prepare_micros: AtomicU64,
    render_worst_fast_mix_micros: AtomicU64,
    render_worst_fast_reduce_micros: AtomicU64,
    render_worst_sample_micros: AtomicU64,
    render_worst_directional_micros: AtomicU64,
    render_worst_direct_micros: AtomicU64,
    render_worst_bus_micros: AtomicU64,
}

#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct OutputDeviceStatus {
    pub backend: &'static str,
    pub hardware_xruns: Option<u64>,
    pub buffer_frames: u64,
    pub burst_frames: u64,
    pub performance_mode: i32,
    pub error_code: i32,
    pub recovering: bool,
    pub restarts: u64,
}
impl RuntimeTelemetry {
    pub fn sounding_object_ids(&self) -> Vec<u32> {
        if self.paused.load(Ordering::Acquire) || self.shutdown_requested.load(Ordering::Acquire) {
            return vec![];
        }
        self.object_activity
            .lock()
            .expect("object activity lock")
            .active_ids()
            .to_vec()
    }
    pub fn clear_object_activity(&self) {
        *self.object_activity.lock().expect("object activity lock") =
            ObjectActivitySnapshot::empty(0);
    }
    pub fn output_device_status(&self) -> OutputDeviceStatus {
        OutputDeviceStatus {
            backend: match self.output_device_mode.load(Ordering::Acquire) {
                1 => "aaudio-write-diagnostic",
                2 => "aaudio-callback",
                3 => "aaudio-write-fallback",
                _ => "external",
            },
            hardware_xruns: self
                .output_device_xruns_supported
                .load(Ordering::Relaxed)
                .then(|| self.output_device_xruns.load(Ordering::Relaxed)),
            buffer_frames: self.output_device_buffer_frames.load(Ordering::Relaxed),
            burst_frames: self.output_device_burst_frames.load(Ordering::Relaxed),
            performance_mode: self.output_device_performance_mode.load(Ordering::Relaxed),
            error_code: self.output_device_error.load(Ordering::Relaxed),
            recovering: self.output_device_recovering.load(Ordering::Acquire),
            restarts: self.output_device_restarts.load(Ordering::Relaxed),
        }
    }
    pub fn applied_program_gain_db(&self) -> f64 {
        f64::from_bits(self.program_gain_db_bits.load(Ordering::Acquire))
    }
    pub fn auxiliary_balance_levels(&self) -> [f64; 4] {
        std::array::from_fn(|i| {
            f64::from_bits(self.auxiliary_balance_levels[i].load(Ordering::Acquire))
        })
    }
    pub fn temporal_detail_levels(&self) -> [f64; 4] {
        std::array::from_fn(|i| {
            f64::from_bits(self.temporal_detail_levels[i].load(Ordering::Acquire))
        })
    }
    pub fn listener_yaw_degrees(&self) -> f64 {
        f64::from_bits(self.listener_yaw_degrees_bits.load(Ordering::Acquire))
    }
    pub fn callback_missing_frames(&self) -> u64 {
        self.callback_fifo_underrun_frames.load(Ordering::Relaxed)
    }
    pub fn render_timing(&self) -> (u64, u64, u64) {
        (
            self.render_block_count.load(Ordering::Relaxed),
            self.render_block_total_micros.load(Ordering::Relaxed),
            self.render_block_max_micros.load(Ordering::Relaxed),
        )
    }
    pub fn worst_stage_micros(&self) -> [u64; 7] {
        [
            &self.render_worst_prepare_micros,
            &self.render_worst_fast_mix_micros,
            &self.render_worst_fast_reduce_micros,
            &self.render_worst_sample_micros,
            &self.render_worst_directional_micros,
            &self.render_worst_direct_micros,
            &self.render_worst_bus_micros,
        ]
        .map(|value| value.load(Ordering::Relaxed))
    }
    fn publish_rendering_state(&self, engine: &Engine) {
        let (current, target) = engine.output_device.codes();
        let (applied, requested) = engine.output_device.revisions();
        self.output_device_current_revision
            .store(applied, Ordering::Release);
        self.output_device_target_revision
            .store(requested, Ordering::Release);
        self.headphone_fir_active
            .store(engine.headphone.active(), Ordering::Release);
        self.profile_monitor_enabled
            .store(engine.cinema.monitor.enabled, Ordering::Release);
        self.profile_hardware_enabled
            .store(engine.cinema.monitor.hardware.enabled, Ordering::Release);
        self.output_device_bypassed.store(
            engine.authored.enabled
                || (engine.cinema.monitor.hardware.enabled && !engine.profile_monitor_active),
            Ordering::Release,
        );
        let active = engine.output_device.active()
            && !engine.authored.enabled
            && !engine.cinema.monitor.hardware.enabled;
        self.output_device_profiles.store(
            current as u32 | ((target as u32) << 8) | ((active as u32) << 16),
            Ordering::Release,
        );
        let yaw = engine
            .head_pose
            .and_then(spatial::normalize_quaternion)
            .map_or(0.0, |q| {
                let [x, y, z, w] = q.map(f64::from);
                (2.0 * (w * z + x * y))
                    .atan2(1.0 - 2.0 * (y * y + z * z))
                    .to_degrees()
            });
        self.listener_yaw_degrees_bits
            .store(yaw.to_bits(), Ordering::Release);
        self.program_enabled
            .store(engine.program_enabled, Ordering::Release);
        self.stereo_bass_preservation_active.store(
            engine.binaural_enabled
                && engine
                    .bus_renderer
                    .as_ref()
                    .is_some_and(|b| b.stereo_bass_preservation_active()),
            Ordering::Release,
        );
        self.spatial_enhancement_enabled
            .store(engine.spatial_enhancement_enabled, Ordering::Release);
        self.authored_playback
            .store(engine.authored.enabled, Ordering::Release);
        self.auxiliary_balance_enabled
            .store(engine.auxiliary_balance.enabled(), Ordering::Release);
        for (field, value) in self
            .auxiliary_balance_levels
            .iter()
            .zip(engine.auxiliary_balance.levels())
        {
            field.store(value.to_bits(), Ordering::Release);
        }
        self.temporal_detail_enabled.store(
            engine.auxiliary_balance.temporal_enabled(),
            Ordering::Release,
        );
        for (field, value) in self
            .temporal_detail_levels
            .iter()
            .zip(engine.auxiliary_balance.temporal_levels())
        {
            field.store(value.to_bits(), Ordering::Release);
        }
        self.program_gain_db_bits.store(
            (20.0 * f64::from(engine.program_gain).max(1e-12).log10()).to_bits(),
            Ordering::Release,
        );
        self.hrtf_ready
            .store(engine.active_hrtf_set.is_some(), Ordering::Release);
        let listening = engine.listening.settings();
        let diffuse_field_mode = if !listening.diffuse_field_tuning {
            0
        } else if listening.per_source_diffuse_field {
            2
        } else {
            1
        };
        self.diffuse_field_mode
            .store(diffuse_field_mode, Ordering::Release);
        self.direct_object_hrtf
            .store(engine.direct_objects, Ordering::Release);
        self.directional_hrtf
            .store(engine.directional_hrtf, Ordering::Release);
        let near_active = engine.near_field.enabled
            && (!engine.cinema.monitor.hardware.enabled || engine.directional_hrtf);
        self.near_field_enabled
            .store(near_active, Ordering::Release);
        self.room_enabled
            .store(engine.cinema.enabled, Ordering::Release);
        self.reference_monitor_enabled.store(
            engine
                .room_profile
                .as_deref()
                .is_some_and(reference_room::is_profile),
            Ordering::Release,
        );
        self.spatial_cues_enabled.store(
            engine
                .active_hrtf_set
                .as_ref()
                .is_some_and(|set| set.spatial_cues_active()),
            Ordering::Release,
        );
        let active = engine.direct_objects || engine.directional_hrtf || near_active;
        self.object_convolver_count.store(
            if active {
                engine
                    .sources
                    .values()
                    .filter(|source| {
                        source.kind == SourceKind::Object
                            && (source.direct.is_some() || source.continuous.is_some())
                    })
                    .count() as u64
            } else {
                0
            },
            Ordering::Release,
        );
        self.continuous_object_count.store(
            if engine.directional_hrtf {
                engine
                    .sources
                    .values()
                    .filter(|source| {
                        source.kind == SourceKind::Object && source.continuous.is_some()
                    })
                    .count() as u64
            } else {
                0
            },
            Ordering::Release,
        );
    }

    fn record_max(target: &AtomicU64, value: u64) -> bool {
        let mut current = target.load(Ordering::Relaxed);
        while value > current {
            match target.compare_exchange_weak(current, value, Ordering::Relaxed, Ordering::Relaxed)
            {
                Ok(_) => return true,
                Err(observed) => current = observed,
            }
        }
        false
    }

    fn record_worst_render_stages(&self, stages: RenderStageMicros) {
        self.render_worst_prepare_micros
            .store(stages.prepare, Ordering::Relaxed);
        self.render_worst_fast_mix_micros
            .store(stages.fast_mix, Ordering::Relaxed);
        self.render_worst_fast_reduce_micros
            .store(stages.fast_reduce, Ordering::Relaxed);
        self.render_worst_sample_micros
            .store(stages.sample, Ordering::Relaxed);
        self.render_worst_directional_micros
            .store(stages.directional, Ordering::Relaxed);
        self.render_worst_direct_micros
            .store(stages.direct, Ordering::Relaxed);
        self.render_worst_bus_micros
            .store(stages.bus, Ordering::Relaxed);
    }
}

/// Fixed-cost, allocation-free timing for the most expensive render block.
/// The render worker publishes it only after a new wall-clock maximum occurs.
#[derive(Clone, Copy, Default)]
pub struct RenderStageMicros {
    prepare: u64,
    fast_mix: u64,
    fast_reduce: u64,
    sample: u64,
    directional: u64,
    direct: u64,
    bus: u64,
}

pub struct Engine {
    front_common: front_common::FrontCommon,
    spatial_balance: spatial_balance::SpatialBalance,
    downmix_trims: dolby_trim_render::Timeline,
    fast_activity: Vec<ObjectActivitySnapshot>,
    fast_mix_buffers: Vec<object_mixer::Buffer>,
    fast_mix_controls: Vec<object_mixer::Controls>,
    last_render_stages: RenderStageMicros,
    #[cfg(any(test, feature = "pcm-diagnostic"))]
    disable_fast_objects: bool,
    #[cfg(any(test, feature = "pcm-diagnostic"))]
    legacy_direct_route_level: bool,
    #[cfg(any(test, feature = "pcm-diagnostic"))]
    fast_object_blocks: u64,
    #[cfg(test)]
    profile_ms: [f64; 7],
    sample_pos: u64,
    transport_epoch: u64,
    seek_discard_before: u64,
    seek_low_latency: bool,
    paused: bool,
    sources: HashMap<String, Source>,
    pcm_coverage: pcm_coverage::PcmCoverage,
    underrun_samples: u64,
    output_sample_rate: u32,
    output_channels: u16,
    head_pose: Option<[f32; 4]>,
    /// Newest accepted pose waiting for the next throttle window, plus the
    /// timestamp of the last route rebuild triggered by a pose.
    pending_pose: Option<[f32; 4]>,
    pose_predictor: head_motion::Predictor,
    last_pose_apply: Option<std::time::Instant>,
    /// Pose the current object routes were built against; the slerp origin.
    pose_route_base: Option<[f32; 4]>,
    pending_object_events: HashMap<String, Vec<NativeObjectEvent>>,
    active_hrtf_set: Option<hrtf::NativeHrtfSet>,
    hrtf_wet_weight: f32,
    layout: vbap::LayoutId,
    vbap: vbap::VbapSolver,
    bus_renderer: Option<bus_renderer::BusRenderer>,
    direct_objects: bool,
    binaural_enabled: bool,
    binaural_mix: f32,
    plain_warmup: usize,
    bed_compatibility: bool,
    plain_delay: [[f32; 2]; convolution::DEFAULT_PARTITION],
    compatible_pcm: Option<compatible_pcm::CompatiblePcm>,
    source_extent: source_extent::Settings,
    near_field: near_field::Settings,
    source_occlusion_enabled: bool,
    /// User preference for continuous directional object rendering. The
    /// effective flag below is gated by the active program codec.
    directional_hrtf_requested: bool,
    directional_hrtf: bool,
    program_codec: Option<String>,
    /// Object direct-path loudness mix (desktop JS sets this via command;
    /// mobile hosts flip it at engine start).
    pub direct_mix: f32,
    lfe_path: LfePath,
    hardware_lfe: hardware::Chain,
    hardware_stereo: [hardware::Chain; 2],
    lfe_muted: bool,
    speaker_mutes: Vec<String>,
    focused_speakers: Vec<String>,
    speaker_levels: [f32; vbap::MAX_BUS_COUNT],
    speaker_background: [f32; vbap::MAX_BUS_COUNT],
    stereo_mode: StereoMode,
    cinema: cinema::Settings,
    cinema_bass_mix: f32,
    cinema_bass_delay: [f32; convolution::DEFAULT_PARTITION],
    cinema_sub_delay: Vec<f32>,
    cinema_sub_cursor: usize,
    room_profile: Option<Arc<cinema::RoomProfile>>,
    stereo_weights: [f32; 3],
    stereo_delay: [[f32; 2]; convolution::DEFAULT_PARTITION],
    stereo_background: [focus::BackgroundFilter; 2],
    stereo_dry_bus: Option<bus_renderer::BusRenderer>,
    speaker_lfe_level: f32,
    spatial_layer: spatial_layer::Settings,
    master_preamp: master_preamp::MasterPreamp,
    spatial_preamp: master_preamp::MasterPreamp,
    final_output_trim: master_preamp::MasterPreamp,
    apple_loudness: bool,
    programme_output_makeup: master_preamp::MasterPreamp,
    dolby_spatial_programme_seen: bool,
    output_gain: f32,
    comparison_gain: f32,
    comparison_target: f32,
    output_target_gain: f32,
    output_gain_step: f32,
    output_gain_ramp_remaining: u32,
    program_enabled: bool,
    program_metadata_gain: f32,
    program_gain: f32,
    program_target_gain: f32,
    program_gain_step: f32,
    program_gain_ramp_remaining: u32,
    program_events: BTreeMap<u64, ProgramGainEvent>,
    spatial_enhancement_enabled: bool,
    authored: authored::Processing,
    auxiliary_balance: auxiliary_balance::AuxiliaryBalance,
    auxiliary_reference: Box<[auxiliary_balance::Reference]>,
    output_dynamics: output_dynamics::FinalMixAttenuator,
    peak_guard: true_peak_guard::TruePeakGuard,
    binaural_eq: StereoEq,
    output_clarity: [dsp::Biquad; 2],
    listening: listening_profile::Processor,
    headphone: headphone::HeadphoneCompensation,
    output_device: output_device::Processor,
    profile_monitor_baseline: Option<monitor::Settings>,
    profile_monitor_active: bool,
    block_offset: usize,
    output_active: bool,
    render_epoch: u64,
    route_update_count: u64,
    activity_tick_every: u64,
    next_activity_tick: u64,
    activity_snapshots: VecDeque<ObjectActivitySnapshot>,
    last_queued_activity: ObjectActivitySnapshot,
    last_emitted_activity: ObjectActivitySnapshot,
    /// One-second accumulating input RMS per source class, published by
    /// health() and reset after each report: bed_vs_object balance probe.
    level_probe_bed_sum: f64,
    level_probe_bed_samples: u64,
    level_probe_object_sum: f64,
    level_probe_object_samples: u64,
}

impl Engine {
    fn plain_source_gains(
        source: &Source,
        layout: vbap::LayoutId,
        speaker_levels: &[f32; vbap::MAX_BUS_COUNT],
    ) -> [f32; 2] {
        if let Some(label) = source.bed_label.as_deref() {
            let mut gains = plain_downmix::gains(label);
            if let Some(index) = vbap::speakers(layout)
                .iter()
                .position(|speaker| speaker.name == label)
            {
                let level = speaker_levels[index];
                gains[0] *= level;
                gains[1] *= level;
            }
            return gains;
        }
        // Fold the already rendered speaker route. It carries head tracking,
        // horizontal constraints, extent/diffusion, exclusion zones, Dolby
        // warp and the realtime motion envelope, so plain output cannot drift
        // to a separate block-start pan calculation.
        let mut stereo = [0.0; 2];
        for (index, speaker) in vbap::speakers(layout).iter().enumerate() {
            let gains = plain_downmix::gains(speaker.name);
            let level = speaker_levels[index];
            let route = source.bus_gains[index];
            stereo[0] += route * level * gains[0];
            stereo[1] += route * level * gains[1];
        }
        stereo
    }

    fn set_speaker_monitor(&mut self, names: Vec<String>, focus: Vec<String>) {
        self.speaker_mutes = if !focus.is_empty() { Vec::new() } else { names };
        self.focused_speakers = focus;
    }

    fn speaker_target(&self, name: &str) -> f32 {
        if self.speaker_mutes.iter().any(|muted| muted == name) {
            return 0.0;
        }
        let has_focus = self.focused_speakers.iter().any(|focus| {
            vbap::speakers(self.layout)
                .iter()
                .any(|speaker| speaker.name == focus)
                || (focus == "LFE" && self.layout != vbap::LayoutId::Stereo2_0)
        });
        if has_focus && !self.focused_speakers.iter().any(|focus| focus == name) {
            focus::BACKGROUND_GAIN
        } else {
            1.0
        }
    }

    /// Shared foreground masking compensation; enabled by default.
    /// Does not change positions or HRTF data. Hosts may explicitly bypass it.
    pub fn set_spatial_balance(&mut self, enabled: bool) {
        self.spatial_balance.enabled = enabled;
    }

    /// Mobile/host entry: mark the output as live. The desktop sidecar sets
    /// this via protocol once the device callback is pulling; engine-only
    /// hosts flip it directly at start.
    pub fn set_output_active(&mut self, active: bool) {
        self.output_active = active;
    }

    pub fn set_output_profile_bank(&mut self, bank: output_device::Bank) -> Result<(), String> {
        if bank.active() && self.output_sample_rate != 48000 {
            return Err("unsupported_sample_rate".into());
        }
        if bank.active() && self.headphone.active() {
            return Err("headphone_fir_conflict: disable headphone simulation first".into());
        }
        let requested = bank.monitor().cloned();
        if requested.is_some() && self.authored.enabled {
            return Err("authored_profile_read_only".into());
        }
        let baseline = self
            .profile_monitor_baseline
            .clone()
            .or_else(|| requested.as_ref().map(|_| self.cinema.monitor.clone()));
        if let Some(mut monitor) = requested.clone().or_else(|| baseline.clone()) {
            monitor.validate()?;
            monitor.hardware.enabled &= monitor.enabled;
            if monitor != self.cinema.monitor {
                let mut settings = self.cinema.clone();
                settings.monitor = monitor;
                if let Some(candidate) = self.active_hrtf_set.clone() {
                    let epoch = self.render_epoch;
                    self.configure_room_with_hrtf(
                        settings,
                        self.room_profile.clone(),
                        candidate,
                        self.hrtf_wet_weight,
                    )?;
                    self.render_epoch = epoch;
                } else {
                    // Cold selection precedes HRTF loading: build the graph once.
                    self.cinema = settings.for_render();
                    self.hardware_lfe = crate::hardware::Chain::new(&self.cinema.monitor.hardware);
                    self.hardware_stereo = std::array::from_fn(|_| {
                        crate::hardware::Chain::new(&self.cinema.monitor.hardware)
                    });
                }
            }
        }
        self.profile_monitor_active = requested.is_some();
        self.profile_monitor_baseline = if requested.is_some() { baseline } else { None };
        self.output_device
            .install(bank, !self.output_active || self.sample_pos == 0);
        write_event(&Event::MonitorState {
            settings: &self.cinema.monitor,
            profile_owned: self.profile_monitor_active,
        });
        Ok(())
    }

    pub fn set_output_device_profile(
        &mut self,
        profile: output_device::Profile,
    ) -> Result<(), String> {
        self.output_device
            .set(profile, !self.output_active || self.sample_pos == 0)
    }

    pub fn new(sample_rate: u32, channels: u16) -> Self {
        let _ = direct_renderer::workers();
        Self {
            #[cfg(test)]
            profile_ms: [0.0; 7],
            front_common: Default::default(),
            spatial_balance: Default::default(),
            downmix_trims: Default::default(),
            fast_activity: Vec::new(),
            fast_mix_buffers: Vec::new(),
            fast_mix_controls: Vec::with_capacity(convolution::DEFAULT_PARTITION),
            last_render_stages: RenderStageMicros::default(),
            #[cfg(any(test, feature = "pcm-diagnostic"))]
            disable_fast_objects: false,
            #[cfg(any(test, feature = "pcm-diagnostic"))]
            legacy_direct_route_level: false,
            #[cfg(any(test, feature = "pcm-diagnostic"))]
            fast_object_blocks: 0,
            sample_pos: 0,
            transport_epoch: 0,
            seek_discard_before: 0,
            seek_low_latency: false,
            paused: false,
            sources: HashMap::new(),
            pcm_coverage: pcm_coverage::PcmCoverage::default(),
            underrun_samples: 0,
            output_sample_rate: sample_rate,
            output_channels: channels,
            head_pose: None,
            pending_pose: None,
            pose_predictor: Default::default(),
            last_pose_apply: None,
            pose_route_base: None,
            pending_object_events: HashMap::new(),
            active_hrtf_set: None,
            hrtf_wet_weight: 0.04,
            layout: vbap::LayoutId::Dolby7_1_4,
            vbap: vbap::VbapSolver::new(),
            bus_renderer: None,
            direct_objects: false,
            binaural_enabled: true,
            binaural_mix: 1.0,
            plain_warmup: 0,
            bed_compatibility: false,
            plain_delay: [[0.0; 2]; convolution::DEFAULT_PARTITION],
            compatible_pcm: None,
            source_extent: Default::default(),
            near_field: Default::default(),
            source_occlusion_enabled: true,
            directional_hrtf_requested: false,
            directional_hrtf: false,
            program_codec: None,
            direct_mix: 0.0,
            lfe_path: LfePath::new(sample_rate),
            hardware_lfe: hardware::Chain::new(&Default::default()),
            hardware_stereo: std::array::from_fn(|_| hardware::Chain::new(&Default::default())),
            lfe_muted: false,
            speaker_mutes: Vec::new(),
            focused_speakers: Vec::new(),
            speaker_levels: [1.0; vbap::MAX_BUS_COUNT],
            speaker_background: [0.0; vbap::MAX_BUS_COUNT],
            stereo_mode: StereoMode::Room,
            cinema: cinema::Settings::default(),
            cinema_bass_mix: 0.0,
            cinema_bass_delay: [0.0; convolution::DEFAULT_PARTITION],
            cinema_sub_delay: Vec::new(),
            cinema_sub_cursor: 0,
            room_profile: None,
            stereo_weights: [0.0, 0.0, 1.0],
            stereo_delay: [[0.0; 2]; convolution::DEFAULT_PARTITION],
            stereo_background: std::array::from_fn(|_| focus::BackgroundFilter::default()),
            stereo_dry_bus: None,
            speaker_lfe_level: 1.0,
            spatial_layer: spatial_layer::Settings::new(sample_rate),
            master_preamp: Default::default(),
            spatial_preamp: Default::default(),
            final_output_trim: Default::default(),
            programme_output_makeup: Default::default(),
            dolby_spatial_programme_seen: false,
            output_gain: 1.0,
            comparison_gain: 1.0,
            comparison_target: 1.0,
            output_target_gain: 1.0,
            output_gain_step: 0.0,
            output_gain_ramp_remaining: 0,
            apple_loudness: false,
            program_enabled: false,
            program_metadata_gain: 1.0,
            program_gain: 1.0,
            program_target_gain: 1.0,
            program_gain_step: 0.0,
            program_gain_ramp_remaining: 0,
            program_events: BTreeMap::new(),
            spatial_enhancement_enabled: false,
            authored: Default::default(),
            auxiliary_balance: auxiliary_balance::AuxiliaryBalance::directional_detail(sample_rate),
            auxiliary_reference: vec![
                auxiliary_balance::Reference::default();
                convolution::DEFAULT_PARTITION
            ]
            .into_boxed_slice(),
            output_dynamics: output_dynamics::FinalMixAttenuator::new(
                sample_rate,
                output_dynamics::Policy::default(),
            )
            .expect("valid spatial output policy"),
            peak_guard: true_peak_guard::TruePeakGuard::new(sample_rate),
            binaural_eq: StereoEq::new(sample_rate, [0.0; 3], false)
                .expect("48 kHz must support final binaural EQ"),
            listening: listening_profile::Processor::new(sample_rate),
            output_clarity: [dsp::Biquad::highshelf(
                sample_rate,
                4000.0,
                std::f32::consts::FRAC_1_SQRT_2,
                0.0,
            )
            .expect("valid output shelf"); 2],
            headphone: headphone::HeadphoneCompensation::bypass()
                .expect("bypass headphone FIR must be valid"),
            output_device: output_device::Processor::new(sample_rate),
            profile_monitor_baseline: None,
            profile_monitor_active: false,
            block_offset: 0,
            output_active: false,
            render_epoch: 0,
            route_update_count: 0,
            activity_tick_every: (sample_rate >> 3).max(1) as u64,
            next_activity_tick: 0,
            activity_snapshots: VecDeque::with_capacity(OBJECT_ACTIVITY_QUEUE_CAPACITY),
            last_queued_activity: ObjectActivitySnapshot::empty(0),
            last_emitted_activity: ObjectActivitySnapshot::empty(0),
            level_probe_bed_sum: 0.0,
            level_probe_bed_samples: 0,
            level_probe_object_sum: 0.0,
            level_probe_object_samples: 0,
        }
    }

    fn hrtf_root() -> std::path::PathBuf {
        std::env::var_os("SDA_HRTF_ROOT")
            .map(std::path::PathBuf::from)
            .unwrap_or_else(|| std::path::PathBuf::from("hrtf-assets"))
    }

    pub fn set_binaural_enabled(&mut self, enabled: bool) {
        // Listener monitoring is separate from immutable authored parameters.
        if self.binaural_enabled && !enabled {
            self.plain_warmup = convolution::DEFAULT_PARTITION;
        }
        self.binaural_enabled = enabled;
        if !enabled {
            if let Some(raw) = self.pose_predictor.raw() {
                self.pending_pose = Some(raw);
            }
            self.pose_predictor.reset();
        }
        if !self.output_active || self.paused {
            self.auxiliary_balance.set_enabled(
                enabled
                    && self.spatial_enhancement_enabled
                    && !self.authored.source_spatial_handled,
                true,
                self.block_offset,
            );
            self.output_dynamics
                .set_enabled(enabled && !self.cinema.monitor.hardware.enabled, true);
        }
        if self.paused || !self.output_active {
            self.plain_warmup = 0;
            self.binaural_mix = if enabled { 1.0 } else { 0.0 };
        }
    }

    pub fn set_object_rendering(&mut self, enabled: bool) -> Result<(), String> {
        self.set_direct_objects(enabled)?;
        self.bed_compatibility = !enabled;
        self.set_directional_hrtf(enabled);
        Ok(())
    }

    pub fn set_direct_objects(&mut self, enabled: bool) -> Result<(), String> {
        if enabled && !self.cinema.monitor.hardware.enabled {
            let set = self
                .active_hrtf_set
                .as_mut()
                .ok_or("native HRTF set is not configured")?;
            let mut prepared = Vec::new();
            for (id, source) in &self.sources {
                if source.kind == SourceKind::Object
                    && source.direct.is_none()
                    && !(self.directional_hrtf && source.zone_exclusion.is_empty())
                {
                    let mut direct = direct_renderer::DirectSource::new(set, self.hrtf_wet_weight)?;
                    direct.update(
                        set,
                        &self.vbap,
                        self.hrtf_wet_weight,
                        std::array::from_fn(|bus| source.bus_gains[bus] * self.speaker_levels[bus]),
                    )?;
                    prepared.push((id.clone(), direct));
                }
            }
            for (id, direct) in prepared {
                self.sources.get_mut(&id).unwrap().direct = Some(Box::new(direct));
            }
        }
        self.direct_objects = enabled;
        Ok(())
    }

    fn refresh_directional_hrtf(&mut self) {
        let previous = self.directional_hrtf;
        // Keep 360RA's format-specific 13-speaker layout, but honor the
        // continuous-direction HRTF preference for its objects. Previously
        // MPEG-H was forcibly routed through the shared virtual-speaker bus,
        // so the preference could never help low-level rear objects.
        // A full per-object room convolution cannot meet the 128-sample
        // deadline for dense ADM masters. The continuous direct path keeps
        // each object's exact HRTF while the layout-aware room remains shared.
        self.directional_hrtf = !self.bed_compatibility
            && (self.directional_hrtf_requested || self.is_high_density_adm());
        // The codec can become known after PCM sources have already started.
        // Changing only this flag would leave those sources holding filters
        // built for the previous object path until an unrelated cinema/monitor
        // change rebuilt them. Reset the object renderers at the transition so
        // the selected native HRTF path takes effect immediately.
        if previous != self.directional_hrtf {
            self.reset_object_renderers();
        }
    }

    fn is_high_density_adm(&self) -> bool {
        self.program_codec.as_deref() == Some("adm")
            && self
                .sources
                .values()
                .filter(|source| source.kind == SourceKind::Object)
                .count()
                >= HIGH_DENSITY_ADM_OBJECTS
    }

    fn reset_object_renderers(&mut self) {
        self.front_common.reset();
        self.spatial_balance.reset();
        for source in self.sources.values_mut() {
            if source.kind == SourceKind::Object {
                source.direct = None;
                source.continuous = None;
                source.continuous_mix = 0.0;
                source.auto_sky_directional = false;
                source.bass_split = None;
            }
        }
        self.direct_mix = 0.0;
    }

    fn set_directional_hrtf(&mut self, enabled: bool) {
        self.directional_hrtf_requested = enabled;
        self.refresh_directional_hrtf();
    }

    fn set_program_codec(&mut self, codec: String) {
        if self.program_codec.as_ref() != Some(&codec) {
            self.dolby_spatial_programme_seen = false;
        }
        self.program_codec = Some(codec);
        self.refresh_stereo_bass();
        self.refresh_directional_hrtf();
        self.refresh_programme_output_makeup(!self.output_active || self.paused);
    }

    fn refresh_stereo_bass(&mut self) {
        let enabled = matches!(
            self.program_codec.as_deref(),
            Some("alac" | "mp3" | "mp3-stereo-bed")
        ) || self.authored.enabled && self.authored.stereo_source;
        if let Some(bus) = &mut self.bus_renderer {
            bus.set_stereo_bass_preservation(enabled);
        }
        if let Some(bus) = &mut self.stereo_dry_bus {
            bus.set_stereo_bass_preservation(enabled);
        }
    }

    // SDA calibration selected by the project owner, independent of the spatial
    // switch. Ordinary stereo (including upmix) stays at unity makeup. Dolby
    // E-AC-3/TrueHD additionally require declared spatial programme metadata.
    fn refresh_programme_output_makeup(&mut self, immediate: bool) {
        let av3a_spatial = self.program_codec.as_deref() == Some("av3a")
            && (self.sources.len() > 2
                || self
                    .sources
                    .values()
                    .any(|source| source.kind == SourceKind::Object));
        let named_format =
            matches!(self.program_codec.as_deref(), Some("mpegh" | "ac4" | "adm")) || av3a_spatial;
        let dolby_codec = matches!(
            self.program_codec.as_deref(),
            Some("eac3" | "truehd" | "mlpa")
        );
        self.dolby_spatial_programme_seen = dolby_codec
            && (self.dolby_spatial_programme_seen
                || self.sources.values().any(|source| {
                    source.kind == SourceKind::Object
                        || source.bed_label.as_deref().is_some_and(|label| {
                            matches!(
                                label,
                                "Tfl"
                                    | "Tfr"
                                    | "Tfc"
                                    | "Tbl"
                                    | "Tbr"
                                    | "Tbc"
                                    | "Tsl"
                                    | "Tsr"
                                    | "Tc"
                                    | "TopFrontLeft"
                                    | "TopFrontRight"
                                    | "TopFrontCenter"
                                    | "TopBackLeft"
                                    | "TopBackRight"
                                    | "TopBackCenter"
                                    | "TopSideLeft"
                                    | "TopSideRight"
                                    | "TopMiddleLeft"
                                    | "TopMiddleRight"
                                    | "TopSurroundLeft"
                                    | "TopSurroundRight"
                                    | "TopRearLeft"
                                    | "TopRearRight"
                                    | "TopCenter"
                            )
                        })
                }));
        let db = if self.authored.enabled {
            if self.authored.programme_handled {
                0.0
            } else {
                self.authored.makeup_db
            }
        } else if self.program_enabled {
            let calibration = if named_format || self.dolby_spatial_programme_seen {
                1.8
            } else {
                0.0
            };
            // Apple Sound Check alignment is a per-track target selected in the
            // native source gain before PCM; it adds no global output makeup.
            let _ = self.apple_loudness;
            calibration
        } else {
            0.0
        };
        if self.programme_output_makeup.target_db() != db {
            self.programme_output_makeup
                .set(db, self.output_sample_rate, immediate)
                .expect("valid programme output makeup");
        } else if immediate {
            self.programme_output_makeup.settle();
        }
    }

    fn is_dolby_object_codec(codec: Option<&str>) -> bool {
        matches!(codec, Some("ac3" | "eac3" | "ac4" | "truehd" | "mlpa"))
    }

    fn object_requires_sky_hrtf(source: &Source, layout_ceiling: f32) -> bool {
        source.kind == SourceKind::Object
            && !source.horizontal_only
            && source.zone_exclusion.is_empty()
            && source.position.iter().all(|axis| axis.is_finite())
            // A small deadband prevents an object hovering at the top ring
            // from repeatedly switching paths due to metadata quantization.
            && spatial::adm_to_spherical(source.render_position()).elevation > layout_ceiling + 0.5
    }

    fn apply_hrtf_presentation_defaults(
        &mut self,
        set: &hrtf::NativeHrtfSet,
    ) -> Result<(), String> {
        // Both initial loads and live preset swaps use the auditioned recipe.
        // A same-family resource reload preserves an explicit user override.
        let shared = set.uses_shared_measured_response();
        let was_shared = self
            .active_hrtf_set
            .as_ref()
            .is_some_and(hrtf::NativeHrtfSet::uses_shared_measured_response);
        if shared != was_shared {
            self.set_spatial_enhancement(shared)?;
        }
        self.configure_shared_front_presentation(shared)?;
        Ok(())
    }

    pub(crate) fn publish_hrtf_set(&mut self, set: hrtf::NativeHrtfSet) {
        self.active_hrtf_set = Some(set);
    }

    fn set_hrtf_diffuse_field_mode(
        &mut self,
        enabled: bool,
        per_source: bool,
    ) -> Result<bool, String> {
        let Some(current) = self.active_hrtf_set.as_ref() else {
            return Ok(false);
        };
        let per_source = enabled && per_source;
        if current.diffuse_field_enabled() == enabled
            && current.per_source_diffuse_field_enabled() == per_source
        {
            return Ok(false);
        }
        let mut candidate = current.clone();
        if !candidate.set_diffuse_field_mode(enabled, per_source)? {
            // Publisher-equalized banks already contain their diffuse-field
            // correction. Persist the preference without rebuilding the graph.
            self.publish_hrtf_set(candidate);
            return Ok(false);
        }
        let (bus, wet) = self.prepare_bus_renderer(&mut candidate)?;
        let stereo_dry_bus = self
            .stereo_dry_bus
            .as_ref()
            .map(|_| bus_renderer::BusRenderer::new(&candidate, &self.vbap, 0.0))
            .transpose()?;
        self.publish_diffuse_field_transition(candidate, bus, stereo_dry_bus, wet)?;
        Ok(true)
    }

    pub fn hrtf_diffuse_field_enabled(&self) -> bool {
        self.active_hrtf_set
            .as_ref()
            .is_some_and(hrtf::NativeHrtfSet::diffuse_field_enabled)
    }

    pub fn hrtf_per_source_diffuse_field_enabled(&self) -> bool {
        self.active_hrtf_set
            .as_ref()
            .is_some_and(hrtf::NativeHrtfSet::per_source_diffuse_field_enabled)
    }

    fn configure_shared_front_presentation(&mut self, shared: bool) -> Result<(), String> {
        self.front_common.enabled = shared && self.spatial_enhancement_enabled;
        if shared {
            self.front_common.grouped = true;
            self.front_common
                .set_presence(self.output_sample_rate, 3.0)?;
        }
        Ok(())
    }

    pub fn replace_hrtf(&mut self, mut set: hrtf::NativeHrtfSet, wet: f32) -> Result<(), String> {
        let settings = self.listening.settings();
        set.set_diffuse_field_mode(
            settings.diffuse_field_tuning,
            settings.per_source_diffuse_field,
        )?;
        set.configure_cinema(self.cinema.clone(), self.room_profile.clone());
        set.configure_spatial_cues(self.layout)?;
        let wet = set.effective_wet(wet);
        let mut bus = bus_renderer::BusRenderer::new(&set, &self.vbap, wet)?;
        bus.set_presentation(
            self.spatial_presentation_active(),
            !self.output_active || self.paused,
        );
        direct_renderer::warm_banks(&mut set, &self.vbap, wet)?;
        self.apply_hrtf_presentation_defaults(&set)?;
        // Publish all related state only after every speaker filter is ready.
        self.front_common.reset();
        self.spatial_balance.reset();
        self.publish_hrtf_set(set);
        self.hrtf_wet_weight = wet;
        self.bus_renderer = Some(bus);
        self.refresh_stereo_bass();
        self.stereo_dry_bus = None;
        for source in self.sources.values_mut() {
            source.direct = None;
            source.continuous = None;
            source.continuous_mix = 0.0;
        }
        self.direct_mix = 0.0;
        self.lfe_path.reset();
        Ok(())
    }

    /// Build every fallible part of a bus-graph replacement from a candidate
    /// HRTF set. Callers publish only after this returns successfully, so a
    /// rejected diffuse-field bank cannot leave the engine half-switched.
    fn prepare_bus_renderer(
        &self,
        candidate: &mut hrtf::NativeHrtfSet,
    ) -> Result<(bus_renderer::BusRenderer, f32), String> {
        candidate.configure_cinema(self.cinema.clone(), self.room_profile.clone());
        candidate.configure_spatial_cues(self.layout)?;
        let wet = candidate.effective_wet(self.hrtf_wet_weight);
        direct_renderer::warm_banks(candidate, &self.vbap, wet)?;
        let mut bus = bus_renderer::BusRenderer::new(candidate, &self.vbap, wet)?;
        bus.set_presentation(
            self.spatial_presentation_active(),
            !self.output_active || self.paused,
        );
        Ok((bus, wet))
    }

    fn publish_prepared_bus_renderer(
        &mut self,
        candidate: hrtf::NativeHrtfSet,
        (bus, wet): (bus_renderer::BusRenderer, f32),
    ) {
        self.front_common.reset();
        self.spatial_balance.reset();
        self.stereo_dry_bus = None;
        self.publish_hrtf_set(candidate);
        self.hrtf_wet_weight = wet;
        self.bus_renderer = Some(bus);
        self.refresh_stereo_bass();
        for source in self.sources.values_mut() {
            source.direct = None;
            source.continuous = None;
            source.continuous_mix = 0.0;
        }
        self.direct_mix = 0.0;
        self.lfe_path.reset();
    }

    /// Switch only the HRTF tuning bank. The active bus, object convolvers,
    /// room graph and LFE path retain their input/overlap history; their
    /// filters transition to the selected raw or diffuse-field responses.
    fn publish_diffuse_field_transition(
        &mut self,
        candidate: hrtf::NativeHrtfSet,
        bus: bus_renderer::BusRenderer,
        stereo_dry_bus: Option<bus_renderer::BusRenderer>,
        wet: f32,
    ) -> Result<(), String> {
        let mut candidate = candidate;
        let prepared = self.prepare_source_cue_updates(&mut candidate, wet)?;
        // All per-source filters were prepared from the candidate set above.
        // Commit sources and bus together without any remaining fallible step.
        self.apply_prepared_source_cue_updates(prepared, &candidate);
        if let Some(current) = self.bus_renderer.as_mut() {
            current.transition_filters_from(&bus);
        } else {
            self.bus_renderer = Some(bus);
        }
        if let (Some(current), Some(replacement)) =
            (self.stereo_dry_bus.as_mut(), stereo_dry_bus)
        {
            current.transition_filters_from(&replacement);
        }
        self.publish_hrtf_set(candidate);
        self.hrtf_wet_weight = wet;
        self.refresh_stereo_bass();
        Ok(())
    }

    fn rebuild_bus_renderer(&mut self) -> Result<(), String> {
        let mut candidate = self
            .active_hrtf_set
            .as_ref()
            .cloned()
            .ok_or("native HRTF set is not configured")?;
        let prepared = self.prepare_bus_renderer(&mut candidate)?;
        self.publish_prepared_bus_renderer(candidate, prepared);
        Ok(())
    }

    /// Rebuilds the worker-owned physical virtual speaker graph, then routes
    /// every retained source into the selected room layout without clearing PCM
    /// rings, object state, output gain, or the codec clock.
    pub fn set_layout(&mut self, layout: vbap::LayoutId) -> Result<(), String> {
        if layout == self.layout {
            return Ok(());
        }
        let reference = self
            .room_profile
            .as_deref()
            .filter(|p| reference_room::is_profile(p))
            .map(|p| reference_room::profile(layout, reference_room::strength(p)))
            .transpose()?;
        self.layout = layout;
        self.vbap = vbap::VbapSolver::with_layout(layout);
        if let Some(profile) = reference {
            self.room_profile = Some(profile);
        }
        if self.active_hrtf_set.is_some() {
            self.rebuild_bus_renderer()?;
        }
        let ids: Vec<String> = self.sources.keys().cloned().collect();
        for id in ids {
            let (kind, label) = self
                .sources
                .get(&id)
                .map(|source| (source.kind, source.bed_label.clone()))
                .ok_or("source vanished during layout update")?;
            if kind == SourceKind::Object {
                self.route_source_now(&id, 0)?;
            } else if let Some(label) = label {
                let position = self
                    .sources
                    .get(&id)
                    .and_then(|source| source.authored_bed_position);
                let route = bed_route_custom(&label, &self.vbap, self.head_pose, position);
                let source = self.sources.get_mut(&id).expect("source still exists");
                Self::set_source_route(source, route, 0);
            }
        }
        Ok(())
    }

    fn direct_route_normalization(&self) -> bool {
        #[cfg(any(test, feature = "pcm-diagnostic"))]
        {
            !self.legacy_direct_route_level
        }
        #[cfg(not(any(test, feature = "pcm-diagnostic")))]
        {
            true
        }
    }

    fn continuous_route_gains(
        source: &Source,
        levels: &[f32; vbap::MAX_BUS_COUNT],
        normalize: bool,
    ) -> [f32; vbap::MAX_BUS_COUNT] {
        // A physical object's one HRIR must not get quieter because its
        // virtual speaker route is halfway through a geometric crossfade.
        // The independent scalar envelope keeps fades, including simultaneous
        // level/geometry changes and interrupted ramps. No content measurement.
        // Speaker mute/focus levels are applied after this reference, so they
        // cannot be normalized away.
        let scale = if normalize && source.bus_ramp_remaining > 0 {
            let power = source.bus_gains.iter().map(|v| v * v).sum::<f32>();
            if power > 1e-12 {
                source.bus_level.max(0.0) / power.sqrt()
            } else {
                1.0
            }
        } else {
            1.0
        };
        std::array::from_fn(|i| source.bus_gains[i] * scale * levels[i])
    }

    fn set_source_route(source: &mut Source, route: RouteGains, ramp: u32) {
        let target_level = route.buses.iter().map(|v| v * v).sum::<f32>().sqrt();
        if ramp == 0 {
            source.bus_gains = route.buses;
            source.bus_targets = route.buses;
            source.bus_steps = [0.0; vbap::MAX_BUS_COUNT];
            source.bus_level = target_level;
            source.bus_level_step = 0.0;
            source.lfe_gain = route.lfe;
            source.lfe_target = route.lfe;
            source.lfe_step = 0.0;
            source.bus_ramp_remaining = 0;
            return;
        }
        if source.bus_ramp_remaining == 0 {
            source.bus_level = source.bus_gains.iter().map(|v| v * v).sum::<f32>().sqrt();
        }
        source.bus_level_step = (target_level - source.bus_level) / ramp as f32;
        source.bus_targets = route.buses;
        source.lfe_target = route.lfe;
        source.bus_ramp_remaining = ramp;
        for index in 0..vbap::MAX_BUS_COUNT {
            source.bus_steps[index] = (route.buses[index] - source.bus_gains[index]) / ramp as f32;
        }
        source.lfe_step = (route.lfe - source.lfe_gain) / ramp as f32;
    }

    fn advance_source_envelopes(source: &mut Source, samples: u32) {
        if let Some(mut motion) = source.motion.take() {
            let elapsed = samples.min(motion.ramp);
            let fraction = elapsed as f32 / motion.ramp.max(1) as f32;
            for axis in 0..3 {
                source.position[axis] += (motion.position[axis] - source.position[axis]) * fraction;
                source.extent[axis] += (motion.extent[axis] - source.extent[axis]) * fraction;
            }
            source.spread += (motion.spread - source.spread) * fraction;
            source.diffuse += (motion.diffuse - source.diffuse) * fraction;
            motion.ramp -= elapsed;
            source.motion = if motion.ramp == 0 {
                source.position = motion.position;
                source.extent = motion.extent;
                source.spread = motion.spread;
                source.diffuse = motion.diffuse;
                None
            } else {
                Some(motion)
            };
        }
        Self::advance_distance_gain(source, samples);
        let scalar = samples.min(source.ramp_remaining);
        if scalar > 0 {
            source.gain += source.ramp_step * scalar as f32;
            source.ramp_remaining -= scalar;
            if source.ramp_remaining == 0 {
                source.gain = source.target_gain;
            }
        }
        let route = samples.min(source.bus_ramp_remaining);
        if route > 0 {
            for bus in 0..vbap::MAX_BUS_COUNT {
                source.bus_gains[bus] += source.bus_steps[bus] * route as f32;
            }
            source.bus_level += source.bus_level_step * route as f32;
            source.lfe_gain += source.lfe_step * route as f32;
            source.bus_ramp_remaining -= route;
            if source.bus_ramp_remaining == 0 {
                source.bus_gains = source.bus_targets;
                source.bus_level = source.bus_targets.iter().map(|v| v * v).sum::<f32>().sqrt();
                source.lfe_gain = source.lfe_target;
            }
        }
    }

    /// Object depth loudness uses explicit codec metres, never the magnitude of
    /// a Cartesian direction vector. Atmos object coordinates can be off the
    /// unit sphere while carrying no physical distance semantics.
    fn advance_distance_gain(source: &mut Source, samples: u32) {
        if source.kind != SourceKind::Object || source.lfe_gain != 0.0 || source.lfe_target != 0.0 {
            return;
        }
        let target = source
            .distance_m
            .filter(|_| !source.distance_infinite)
            .filter(|distance| distance.is_finite() && *distance >= 1e-4)
            .map_or(1.0, |distance| distance.recip().clamp(0.25, 2.8));
        // No explicit distance (normal Atmos objects) has a settled unity
        // envelope. Avoid expf for this exact no-op on every source/sample.
        if source.distance_gain == target {
            return;
        }
        // Exponential approach per sample; at 48 kHz the 0.9985 coefficient
        // settles a full ±12 dB swing in roughly 100 ms without zipper noise.
        let coefficient = (1.0 - (-(samples as f32) / 1600.0).exp()).min(1.0);
        source.distance_gain += (target - source.distance_gain) * coefficient.min(1.0);
    }

    /// Current smoothed distance gain of an object source.
    fn distance_gain(source: &Source) -> f32 {
        if source.kind != SourceKind::Object {
            1.0
        } else {
            source.distance_gain
        }
    }

    /// Convert explicit physical metres to the coordinate scale expected by
    /// the near-field filter while retaining the authored direction vector.
    fn physical_near_position(source: &Source, settings: near_field::Settings) -> Option<[f32; 3]> {
        if source.distance_infinite {
            return None;
        }
        let distance = source.distance_m?;
        if !distance.is_finite() || distance <= 0.0 || !settings.valid() {
            return None;
        }
        let position = source.render_position();
        let norm = position.iter().map(|axis| axis * axis).sum::<f32>().sqrt();
        if !norm.is_finite() || norm < 1e-5 {
            return None;
        }
        let units = distance / settings.metres_per_unit;
        Some(position.map(|axis| axis * units / norm))
    }

    /// Perceptual source-to-source shadowing: an artistic renderer heuristic,
    /// not physical obstacle metadata. Only sounding objects participate.
    /// Keep the established default; research alone does not validate changing it.
    fn update_occlusion(&mut self, head_pose: Option<[f32; 4]>) {
        for source in self.sources.values_mut() {
            source.occlusion_targets = [1.0; 2];
        }
        if !self.binaural_enabled || self.bed_compatibility || !self.source_occlusion_enabled {
            return;
        }
        let active: Vec<_> = self
            .sources
            .iter()
            .filter(|(_, source)| {
                source.kind == SourceKind::Object
                    && !source.muted
                    && !source.suspended
                    && source.lfe_target == 0.0
                    && source.gain.abs() >= OBJECT_ACTIVITY_THRESHOLD
                    && source.position.iter().all(|axis| axis.is_finite())
                    && source.samples.has_signal_within(
                        self.sample_pos,
                        convolution::DEFAULT_PARTITION,
                        OBJECT_ACTIVITY_THRESHOLD,
                    )
            })
            .map(|(id, source)| (id.clone(), source.render_position()))
            .collect();
        let positions: Vec<_> = active.iter().map(|(_, position)| *position).collect();
        let relative: Vec<_> = positions
            .iter()
            .map(|position| spatial::head_relative_adm(*position, head_pose))
            .collect();
        for (index, (id, _)) in active.iter().enumerate() {
            let openness = occlusion::ear_openness_prepared(
                &positions[index],
                &relative[index],
                &positions,
                &relative,
                index,
            );
            self.sources
                .get_mut(id)
                .expect("retained source key")
                .occlusion_targets = openness;
        }
    }

    fn route_source_now(&mut self, id: &str, ramp: u32) -> Result<(), String> {
        if let Some(source) = self.sources.get_mut(id) {
            dolby_trim_render::update_warp(&self.downmix_trims, source, self.sample_pos);
        }
        let (position, spread, extent, diffuse, horizontal_only, zones, kind) = self
            .sources
            .get(id)
            .map(|source| {
                (
                    source.render_position(),
                    source.spread,
                    source.extent,
                    source.diffuse,
                    source.horizontal_only,
                    source.zone_exclusion.clone(),
                    source.kind,
                )
            })
            .ok_or("unknown source")?;
        if kind != SourceKind::Object {
            let label = self
                .sources
                .get(id)
                .and_then(|source| source.bed_label.as_deref())
                .unwrap_or("");
            let position = self
                .sources
                .get(id)
                .and_then(|source| source.authored_bed_position);
            let route = bed_route_custom(label, &self.vbap, self.head_pose, position);
            Self::set_source_route(self.sources.get_mut(id).unwrap(), route, ramp);
            return Ok(());
        }
        let route = RouteGains {
            buses: if self.source_extent.enabled {
                source_extent::route(
                    &self.vbap,
                    position,
                    self.head_pose,
                    extent,
                    horizontal_only,
                    &zones,
                    self.source_extent,
                )
            } else {
                bus_renderer::route_zoned(
                    &self.vbap,
                    position,
                    self.head_pose,
                    spread,
                    diffuse,
                    horizontal_only,
                    &zones,
                )
            },
            lfe: 0.0,
        };
        let source = self.sources.get_mut(id).expect("source was checked above");
        if source.motion.is_some() {
            Self::route_motion_block(
                source,
                &self.vbap,
                self.head_pose,
                self.source_extent,
                convolution::DEFAULT_PARTITION as u32,
            );
        } else {
            Self::set_source_route(source, route, ramp);
        }
        Ok(())
    }

    /// Project source geometry to the current convolution-block midpoint.
    /// Linear motion is evaluated at its temporal midpoint so the one HRTF
    /// rendered for the whole 1024-sample partition represents the block's
    /// average direction instead of its starting edge.
    fn project_source_motion(
        source: &Source,
        at: u64,
        samples: u32,
    ) -> ProjectedSourceMotion {
        let mut projected = ProjectedSourceMotion {
            position: source.position,
            extent: source.extent,
            spread: source.spread,
            diffuse: source.diffuse,
            horizontal_only: source.horizontal_only,
            zone_exclusion: source.zone_exclusion.clone(),
        };
        if samples == 0 {
            return projected;
        }
        let end = at.saturating_add(u64::from(samples));
        let mut cursor = at;
        let mut motion = source.motion.clone();
        let advance = |samples: u64,
                       projected: &mut ProjectedSourceMotion,
                       motion: &mut Option<SpatialEvent>| {
            let Some(active) = motion.as_mut() else {
                return;
            };
            let elapsed = samples.min(u64::from(active.ramp));
            if elapsed == 0 {
                return;
            }
            let fraction = elapsed as f32 / active.ramp.max(1) as f32;
            for axis in 0..3 {
                projected.position[axis] +=
                    (active.position[axis] - projected.position[axis]) * fraction;
                projected.extent[axis] +=
                    (active.extent[axis] - projected.extent[axis]) * fraction;
            }
            projected.spread += (active.spread - projected.spread) * fraction;
            projected.diffuse += (active.diffuse - projected.diffuse) * fraction;
            active.ramp -= elapsed as u32;
            if active.ramp == 0 {
                projected.position = active.position;
                projected.extent = active.extent;
                projected.spread = active.spread;
                projected.diffuse = active.diffuse;
                *motion = None;
            }
        };
        for (&event_at, event) in source
            .spatial_events
            .range(at.saturating_add(1)..=end)
        {
            advance(event_at.saturating_sub(cursor), &mut projected, &mut motion);
            cursor = event_at;
            if event.depth_only {
                continue;
            }
            projected.horizontal_only = event.horizontal_only;
            projected.zone_exclusion = event.zone_exclusion.clone();
            if event.ramp == 0 {
                projected.position = event.position;
                projected.extent = event.extent;
                projected.spread = event.spread;
                projected.diffuse = event.diffuse;
                motion = None;
            } else {
                motion = Some(event.clone());
            }
        }
        advance(end.saturating_sub(cursor), &mut projected, &mut motion);
        projected
    }

    fn continuous_direction(
        source: &Source,
        head: Option<[f32; 4]>,
        extent: source_extent::Settings,
        presentation: bool,
        at: u64,
        lookahead: u32,
    ) -> directional::Direction {
        let projected = Self::project_source_motion(source, at, lookahead);
        let mut position = [
            projected.position[0],
            projected.position[1] * source.dolby_y_scale,
            projected.position[2],
        ];
        if projected.horizontal_only {
            position[2] = 0.0;
        }
        let [width, height, depth] = source_extent::presentation_angles(
            projected.extent,
            projected.spread,
            projected.horizontal_only,
            extent,
            presentation,
        );
        directional::Direction {
            position,
            head,
            diffuse: projected.diffuse.max(if extent.enabled {
                extent.diffusion
            } else {
                0.0
            }),
            horizontal_only: projected.horizontal_only,
            width,
            height,
            depth,
            perceptual_width: presentation,
        }
    }

    fn start_source_motion(source: &mut Source, event: SpatialEvent) -> bool {
        if event.depth_only {
            let changed = source.distance_m != event.distance_m
                || source.distance_infinite != event.distance_infinite;
            source.distance_m = event.distance_m;
            source.distance_infinite = event.distance_infinite;
            return changed;
        }
        if source.motion.is_none()
            && source.position == event.position
            && source.spread == event.spread
            && source.extent == event.extent
            && source.diffuse == event.diffuse
            && source.horizontal_only == event.horizontal_only
            && source.zone_exclusion == event.zone_exclusion
            && source.distance_m == event.distance_m
            && source.distance_infinite == event.distance_infinite
        {
            return false;
        }
        source.horizontal_only = event.horizontal_only;
        source.zone_exclusion = event.zone_exclusion.clone();
        source.distance_m = event.distance_m;
        source.distance_infinite = event.distance_infinite;
        if event.ramp == 0 {
            source.position = event.position;
            source.extent = event.extent;
            source.spread = event.spread;
            source.diffuse = event.diffuse;
            source.motion = None;
        } else {
            source.motion = Some(event);
        }
        true
    }

    fn route_motion_block(
        source: &mut Source,
        solver: &vbap::VbapSolver,
        head: Option<[f32; 4]>,
        settings: source_extent::Settings,
        samples: u32,
    ) {
        let Some(motion) = source.motion.as_ref() else {
            return;
        };
        let samples = samples.min(motion.ramp).max(1);
        let fraction = samples as f32 / motion.ramp as f32;
        let position: [f32; 3] = std::array::from_fn(|axis| {
            source.position[axis] + (motion.position[axis] - source.position[axis]) * fraction
        });
        let position = [position[0], position[1] * source.dolby_y_scale, position[2]];
        let spread = source.spread + (motion.spread - source.spread) * fraction;
        let diffuse = source.diffuse + (motion.diffuse - source.diffuse) * fraction;
        // Re-pan points along the Cartesian trajectory, not just its endpoints.
        // Gain interpolation only bridges this short segment of the route.
        Self::set_source_route(
            source,
            RouteGains {
                buses: if settings.enabled {
                    source_extent::route(
                        solver,
                        position,
                        head,
                        std::array::from_fn(|i| {
                            source.extent[i] + (motion.extent[i] - source.extent[i]) * fraction
                        }),
                        source.horizontal_only,
                        &source.zone_exclusion,
                        settings,
                    )
                } else {
                    bus_renderer::route_zoned(
                        solver,
                        position,
                        head,
                        spread,
                        diffuse,
                        source.horizontal_only,
                        &source.zone_exclusion,
                    )
                },
                lfe: 0.0,
            },
            samples,
        );
    }

    /// Linked total-output gain; does not inspect songs, object IDs or source levels.
    /// The final shared peak guard may reduce gain when headroom is insufficient.
    pub fn set_master_preamp_db(&mut self, gain_db: f32) -> Result<(), String> {
        self.master_preamp
            .set(gain_db, self.output_sample_rate, !self.output_active)
    }

    pub fn master_preamp_db(&self) -> f32 {
        self.master_preamp.target_db()
    }
    /// Optional geometry-based auxiliary layer; zero preserves authored levels.
    pub fn set_spatial_layer_gain_db(&mut self, gain_db: f32) -> Result<(), String> {
        self.spatial_layer.set(gain_db, self.output_sample_rate)?;
        self.spatial_layer.main_restore_db = 0.0;
        Ok(())
    }
    pub fn spatial_layer_gain_db(&self) -> f32 {
        self.spatial_layer.db
    }
    pub fn set_listening_profile(
        &mut self,
        settings: listening_profile::Settings,
    ) -> Result<(), String> {
        let settings = settings.validate()?;
        if self.authored.enabled {
            return Err("文件调优播放不允许覆盖试听参数".into());
        }
        self.set_hrtf_diffuse_field_mode(
            settings.diffuse_field_tuning,
            settings.per_source_diffuse_field,
        )?;
        self.listening.set(settings)?;
        self.auxiliary_balance.listening = settings;
        Ok(())
    }
    /// Source-local directional contrast. The approved common 4 kHz shelf is
    /// retained. Weak auxiliary material can use measured output headroom;
    /// static layer-wide +2/+6 and common live loudness ducking remain absent.
    pub fn set_spatial_enhancement(&mut self, enabled: bool) -> Result<(), String> {
        if self.authored.enabled {
            return Ok(());
        }
        let clarity = dsp::Biquad::highshelf(
            self.output_sample_rate,
            4000.0,
            std::f32::consts::FRAC_1_SQRT_2,
            if enabled { 0.6 } else { 0.0 },
        )?;
        self.output_clarity = [clarity; 2];
        self.spatial_enhancement_enabled = enabled;
        if !enabled {
            if let Some(raw) = self.pose_predictor.raw() {
                self.pending_pose = Some(raw);
            }
            self.pose_predictor.reset();
        }
        self.refresh_programme_output_makeup(!self.output_active || self.paused);
        if !self.output_active || self.paused {
            self.auxiliary_balance.set_enabled(
                enabled && self.binaural_enabled,
                true,
                self.block_offset,
            );
        }
        self.spatial_preamp.set(
            if enabled {
                spatial_layer::MAIN_GAIN_DB
            } else {
                0.0
            },
            self.output_sample_rate,
            !self.output_active,
        )?;
        self.set_spatial_layer_gain_db(if enabled {
            spatial_layer::EXTRA_AUXILIARY_GAIN_DB
        } else {
            0.0
        })?;
        self.output_dynamics.set_enabled(
            self.binaural_enabled && !self.cinema.monitor.hardware.enabled,
            !self.output_active || self.paused,
        );
        self.spatial_layer.geometry = if enabled {
            spatial_layer::Geometry::Front45
        } else {
            spatial_layer::Geometry::ProtectedSides
        };
        self.final_output_trim
            .set(0.0, self.output_sample_rate, !self.output_active)?;
        // The accepted B includes the shelf; no separate rear +3 dB is added.
        self.spatial_layer.rear_db = 0.0;
        self.spatial_layer.main_restore_db = 0.0;
        let shared = self
            .active_hrtf_set
            .as_ref()
            .is_some_and(hrtf::NativeHrtfSet::uses_shared_measured_response);
        self.configure_shared_front_presentation(shared)?;
        let active = self.spatial_presentation_active();
        if let Some(bus) = &mut self.bus_renderer {
            bus.set_presentation(active, !self.output_active || self.paused);
        }
        Ok(())
    }

    fn spatial_presentation_active(&self) -> bool {
        self.spatial_enhancement_enabled
            && self.binaural_enabled
            && !self.authored.enabled
            && !self.cinema.monitor.hardware.enabled
    }

    pub(crate) fn accept_head_pose(
        &mut self,
        orientation: [f32; 4],
        sampled: Instant,
        output_latency: f64,
        queued_frames: usize,
    ) -> bool {
        let Some(raw) = spatial::normalize_quaternion(orientation) else {
            return false;
        };
        let active = self.spatial_presentation_active();
        let pose = if active {
            let horizon = sampled.elapsed().as_secs_f64()
                + if output_latency.is_finite() {
                    output_latency.clamp(0.0, 2.0)
                } else {
                    0.0
                }
                + (queued_frames + 2 * convolution::DEFAULT_PARTITION) as f64
                    / f64::from(self.output_sample_rate)
                + 0.025;
            let Some(pose) = self.pose_predictor.predict(raw, sampled, horizon, true) else {
                return false;
            };
            pose
        } else {
            raw
        };
        let previous = self.pending_pose.or(self.head_pose);
        if previous.is_some_and(|q| q == pose || q == pose.map(|v| -v)) {
            return true;
        }
        let now = Instant::now();
        let throttled = self
            .last_pose_apply
            .is_some_and(|t| now.duration_since(t) < Duration::from_millis(20));
        self.pending_pose = Some(pose);
        if !throttled {
            self.last_pose_apply = Some(now);
            self.head_pose = Some(pose);
            self.pending_pose = None;
            if self.pose_route_base.is_none() {
                self.pose_route_base = Some(pose);
            }
            let ids: Vec<_> = self.sources.keys().cloned().collect();
            for id in ids {
                let _ = self.route_source_now(&id, convolution::DEFAULT_PARTITION as u32);
            }
        }
        true
    }

    fn set_output_volume(&mut self, volume: f32, immediate: bool) {
        let target = volume.clamp(0.0, 1.0).powi(2);
        if immediate {
            self.output_gain = target;
            self.output_target_gain = target;
            self.output_gain_step = 0.0;
            self.output_gain_ramp_remaining = 0;
            return;
        }
        let ramp = (self.output_sample_rate as f32 * 0.02).round().max(1.0) as u32;
        self.output_target_gain = target;
        self.output_gain_ramp_remaining = ramp;
        self.output_gain_step = (target - self.output_gain) / ramp as f32;
    }

    fn set_program_target(&mut self, gain: f32, immediate: bool) {
        self.refresh_programme_output_makeup(immediate);
        let gain = if self.authored.enabled {
            if self.authored.programme_handled {
                1.0
            } else {
                10f32.powf(self.authored.programme_gain_db / 20.)
            }
        } else {
            gain
        };
        let target = if self.program_enabled {
            gain.clamp(0.0, 1000.0)
        } else {
            1.0
        };
        if immediate {
            self.program_gain = target;
            self.program_target_gain = target;
            self.program_gain_step = 0.0;
            self.program_gain_ramp_remaining = 0;
            return;
        }
        let ramp = (self.output_sample_rate as f32 * 0.05).round().max(1.0) as u32;
        self.program_target_gain = target;
        self.program_gain_ramp_remaining = ramp;
        self.program_gain_step = (target - self.program_gain) / ramp as f32;
    }

    fn fast_forward_program_envelope(&mut self, samples: u64) {
        let elapsed = samples.min(self.program_gain_ramp_remaining as u64) as u32;
        if elapsed == 0 {
            return;
        }
        self.program_gain += self.program_gain_step * elapsed as f32;
        self.program_gain_ramp_remaining -= elapsed;
        if self.program_gain_ramp_remaining == 0 {
            self.program_gain = self.program_target_gain;
        }
    }

    // Programme normalization is applied once. Source-group balance fixes the
    // foreground/auxiliary ratio; the linked final-output guard handles excess
    // processed-output loudness, then true-peak protection handles intersample peaks.
    fn process_final_output(&mut self, mix: [f32; 2]) -> [f32; 2] {
        // Keep the shared format calibration outside programme measurement and
        // include it in the final guard policy. Per-track Apple alignment is
        // already part of the native source gain.
        let gain =
            self.comparison_gain * self.cinema.monitor.master_gain() * self.master_preamp.gain();
        let enabled = self.binaural_enabled && !self.cinema.monitor.hardware.enabled;
        self.output_dynamics.set_enabled(enabled, false);
        let controlled = self.output_dynamics.process_programme_reference(
            mix.map(f64::from),
            f64::from(gain),
            f64::from(self.program_gain),
            f64::from(self.programme_output_makeup.gain()),
        );
        // Budget against the unattenuated, programme-scaled mix. Common
        // limiting and the listener slider must never finance extra detail.
        let budget_gain = f64::from(gain * self.program_gain * self.programme_output_makeup.gain());
        self.auxiliary_balance
            .observe_detail_output(mix.map(|v| f64::from(v) * budget_gain));
        // The slider remains a final attenuation, so turning it down cannot
        // invite more auxiliary lift or cancel the user's intended volume.
        self.peak_guard
            .process(
                controlled[0] as f32 * self.output_gain,
                controlled[1] as f32 * self.output_gain,
            )
            .map(|v| v * self.final_output_trim.gain())
    }

    fn advance_output_envelopes(&mut self) {
        self.master_preamp.advance();
        self.spatial_preamp.advance();
        self.final_output_trim.advance();
        self.programme_output_makeup.advance();
        self.comparison_gain += (self.comparison_target - self.comparison_gain) / 960.0;
        if self.output_gain_ramp_remaining > 0 {
            self.output_gain += self.output_gain_step;
            self.output_gain_ramp_remaining -= 1;
            if self.output_gain_ramp_remaining == 0 {
                self.output_gain = self.output_target_gain;
            }
        }
        if self.program_gain_ramp_remaining > 0 {
            self.program_gain += self.program_gain_step;
            self.program_gain_ramp_remaining -= 1;
            if self.program_gain_ramp_remaining == 0 {
                self.program_gain = self.program_target_gain;
            }
        }
    }

    fn clear_object_activity(&mut self, sample_pos: u64) {
        self.next_activity_tick = sample_pos;
        self.activity_snapshots.clear();
        self.last_queued_activity = ObjectActivitySnapshot::empty(sample_pos);
        self.last_emitted_activity = ObjectActivitySnapshot::empty(sample_pos);
        for source in self.sources.values_mut() {
            source.activity_until = 0;
        }
    }

    fn queue_object_activity_snapshot(&mut self, sample_pos: u64) {
        if sample_pos < self.next_activity_tick {
            return;
        }
        self.next_activity_tick = sample_pos.saturating_add(self.activity_tick_every);
        let mut snapshot = ObjectActivitySnapshot::empty(sample_pos);
        for source in self.sources.values() {
            if source.fast_mixed {
                continue;
            }
            let Some(object_id) = source.object_id else {
                continue;
            };
            if !source
                .remove_at
                .is_some_and(|remove_at| sample_pos >= remove_at)
                && !source.muted
                && sample_pos <= source.activity_until
                && snapshot.count < MAX_SOURCES
            {
                snapshot.ids[snapshot.count] = object_id;
                snapshot.count += 1;
            }
        }
        if let Some(fast) = self
            .fast_activity
            .iter()
            .find(|s| s.sample_pos == sample_pos)
        {
            for &id in fast.active_ids() {
                if snapshot.count < MAX_SOURCES {
                    snapshot.ids[snapshot.count] = id;
                    snapshot.count += 1;
                }
            }
        }
        snapshot.ids[..snapshot.count].sort_unstable();
        if snapshot.has_same_ids(&self.last_queued_activity) {
            return;
        }
        self.last_queued_activity = snapshot;
        if self.activity_snapshots.len() == OBJECT_ACTIVITY_QUEUE_CAPACITY {
            self.activity_snapshots.pop_front();
        }
        self.activity_snapshots.push_back(snapshot);
    }

    fn emit_consumed_object_activity(
        &mut self,
        consumed_sample_pos: u64,
        telemetry: &RuntimeTelemetry,
    ) {
        while self
            .activity_snapshots
            .front()
            .is_some_and(|snapshot| snapshot.sample_pos <= consumed_sample_pos)
        {
            let snapshot = self.activity_snapshots.pop_front().expect("checked front");
            if !snapshot.has_same_ids(&self.last_emitted_activity) {
                write_event(&Event::ObjectActivity {
                    sample_pos: snapshot.sample_pos,
                    ids: snapshot.active_ids(),
                });
                *telemetry
                    .object_activity
                    .lock()
                    .expect("object activity lock") = snapshot;
                self.last_emitted_activity = snapshot;
            }
        }
    }

    fn reset_session(&mut self, origin: u64) {
        self.downmix_trims = Default::default();
        self.authored = Default::default();
        performance::reset();
        self.master_preamp.settle();
        self.spatial_preamp.settle();
        self.final_output_trim.settle();
        self.front_common.reset();
        self.spatial_balance.reset();
        self.fast_activity.clear();
        self.cinema_bass_delay.fill(0.0);
        self.cinema_sub_delay.fill(0.0);
        self.cinema_sub_cursor = 0;
        self.cinema_bass_mix = 0.0;
        self.stereo_delay.fill([0.0; 2]);
        self.plain_delay.fill([0.0; 2]);
        if let Some(plain) = self.compatible_pcm.as_mut() {
            plain.clear();
        }
        self.plain_warmup = 0;
        self.binaural_mix = if self.binaural_enabled { 1.0 } else { 0.0 };
        self.stereo_background = std::array::from_fn(|_| focus::BackgroundFilter::default());
        self.stereo_dry_bus = None;
        self.stereo_weights = [0.0, 0.0, 1.0];
        self.sample_pos = origin;
        self.seek_discard_before = 0;
        self.seek_low_latency = false;
        self.block_offset = 0;
        self.direct_mix = 0.0;
        // A replacement player can queue PCM before startAt reaches the worker.
        // Stop the old transport so it cannot consume the new origin first.
        self.output_active = false;
        self.paused = true;
        self.render_epoch = self.render_epoch.wrapping_add(1);
        self.pending_object_events.clear();
        self.sources.clear();
        self.program_codec = None;
        self.refresh_stereo_bass();
        self.programme_output_makeup = Default::default();
        self.dolby_spatial_programme_seen = false;
        self.refresh_directional_hrtf();
        self.pcm_coverage = pcm_coverage::PcmCoverage::default();
        self.clear_object_activity(origin);
        self.head_pose = None;
        self.pending_pose = None;
        self.pose_predictor.reset();
        self.last_pose_apply = None;
        self.pose_route_base = None;
        self.lfe_muted = false;
        self.lfe_path.reset();
        self.hardware_lfe.reset();
        for chain in &mut self.hardware_stereo {
            chain.reset();
        }
        self.program_metadata_gain = 1.0;
        self.program_gain = 1.0;
        self.program_target_gain = 1.0;
        self.program_gain_step = 0.0;
        self.program_gain_ramp_remaining = 0;
        self.program_events.clear();
        self.auxiliary_balance.reset();
        self.auxiliary_reference.fill(Default::default());
        self.output_dynamics.reset();
        self.peak_guard.reset();
        self.headphone.reset();
        self.output_device.reset();
        for filter in &mut self.output_clarity {
            filter.reset();
        }
        self.listening.reset();
        if let Some(bus_renderer) = &mut self.bus_renderer {
            bus_renderer.reset();
        }
    }

    fn reset_seek(&mut self, origin: u64, target: u64) {
        let pose = self.head_pose;
        let lfe_muted = self.lfe_muted;
        let codec = self.program_codec.clone();
        let programme = self.program_metadata_gain;
        let authored = std::mem::take(&mut self.authored);
        self.reset_session(origin);
        self.authored = authored;
        self.head_pose = pose;
        self.lfe_muted = lfe_muted;
        if let Some(codec) = codec {
            self.set_program_codec(codec);
        }
        self.program_metadata_gain = programme;
        self.set_program_target(programme, true);
        self.seek_discard_before = target;
        self.seek_low_latency = true;
    }

    fn health(&self, fifo: &stereo_fifo::StereoFifo, telemetry: &RuntimeTelemetry) -> Health {
        let render_blocks = telemetry.render_block_count.load(Ordering::Relaxed);
        let render_total = telemetry.render_block_total_micros.load(Ordering::Relaxed);
        Health {
            remote_synchronized: remote_sync::ENABLED.load(Ordering::Acquire),
            remote_sync_waiting: remote_sync::ENABLED.load(Ordering::Acquire)
                && !remote_sync::output_allowed(),
            sample_pos: telemetry
                .callback_consumed_sample_pos
                .load(Ordering::Relaxed),
            render_sample_pos: self.sample_pos,
            active_sources: self.sources.len(),
            underrun_samples: self.underrun_samples,
            callback_count: telemetry.callback_count.load(Ordering::Relaxed),
            callback_max_micros: telemetry.callback_max_micros.load(Ordering::Relaxed),
            callback_fifo_underrun_frames: telemetry
                .callback_fifo_underrun_frames
                .load(Ordering::Relaxed),
            output_peak: telemetry.output.peak(),
            output_max_sample_step: telemetry.output.max_step(),
            output_max_step_sample: telemetry.output.max_step_sample(),
            output_large_steps: telemetry.output.large_steps(),
            output_last_large_step_sample: telemetry.output.last_large_step_sample(),
            monitor_enabled: self.cinema.monitor.enabled,
            hardware_simulation_enabled: self.cinema.monitor.hardware.enabled,
            hardware_input_db: self.cinema.monitor.hardware.input_db,
            renderer_revision: BUILD_REVISION,
            stereo_bass_preservation_active: self.binaural_enabled
                && self
                    .bus_renderer
                    .as_ref()
                    .is_some_and(|b| b.stereo_bass_preservation_active()),
            stereo_bass_preservation_algorithm: STEREO_BASS_PRESERVATION,
            spatial_enhancement_enabled: self.spatial_enhancement_enabled,
            authored_playback: self.authored.enabled,
            authored_policy: "file-authored-v1",
            master_preamp_db: self.master_preamp.target_db(),
            spatial_balance_algorithm: SPATIAL_BALANCE_ALGORITHM,
            spatial_presentation_algorithm: SPATIAL_PRESENTATION_ALGORITHM,
            spatial_presentation_active: self.spatial_presentation_active(),
            head_prediction_lead_degrees: self.pose_predictor.lead_degrees,
            temporal_detail_enabled: self.auxiliary_balance.temporal_enabled(),
            program_enabled: self.program_enabled,
            program_gain_db: 20. * f64::from(self.program_gain).max(1e-12).log10(),
            programme_output_makeup_db: self.programme_output_makeup.target_db(),
            fifo_frames_available: fifo.available_read(),
            render_block_count: render_blocks,
            render_block_mean_micros: if render_blocks == 0 {
                0
            } else {
                render_total / render_blocks
            },
            render_block_max_micros: telemetry.render_block_max_micros.load(Ordering::Relaxed),
            render_worst_prepare_micros: telemetry
                .render_worst_prepare_micros
                .load(Ordering::Relaxed),
            render_worst_fast_mix_micros: telemetry
                .render_worst_fast_mix_micros
                .load(Ordering::Relaxed),
            render_worst_fast_reduce_micros: telemetry
                .render_worst_fast_reduce_micros
                .load(Ordering::Relaxed),
            render_worst_sample_micros: telemetry
                .render_worst_sample_micros
                .load(Ordering::Relaxed),
            render_worst_directional_micros: telemetry
                .render_worst_directional_micros
                .load(Ordering::Relaxed),
            render_worst_direct_micros: telemetry
                .render_worst_direct_micros
                .load(Ordering::Relaxed),
            render_worst_bus_micros: telemetry.render_worst_bus_micros.load(Ordering::Relaxed),
            output_sample_rate: self.output_sample_rate,
            output_channels: self.output_channels,
            paused: self.paused,
            reference_mix: self.active_hrtf_set.is_none(),
            output_active: self.output_active,
            hrtf_ready: self.active_hrtf_set.is_some(),
            binaural_enabled: self.binaural_enabled,
            route_update_count: self.route_update_count,
            layout: self.layout.as_str(),
            spatial_bus_count: self.vbap.bus_count(),
            direct_object_hrtf: self.direct_objects,
            directional_hrtf: self.directional_hrtf,
            object_convolver_count: self
                .sources
                .values()
                .filter(|source| source.direct.is_some() || source.continuous.is_some())
                .count(),
            continuous_object_count: self
                .sources
                .values()
                .filter(|source| source.kind == SourceKind::Object && source.continuous.is_some())
                .count(),
            direct_object_count: self
                .sources
                .values()
                .filter(|source| source.kind == SourceKind::Object && source.direct.is_some())
                .count(),
            fast_object_count: self
                .sources
                .values()
                .filter(|source| source.fast_mixed)
                .count(),
            distance_gain_mean: {
                let objects: Vec<f32> = self
                    .sources
                    .values()
                    .filter(|source| source.kind == SourceKind::Object)
                    .map(|source| source.distance_gain)
                    .collect();
                if objects.is_empty() {
                    0.0
                } else {
                    objects.iter().sum::<f32>() / objects.len() as f32
                }
            },
            occlusion_shaded_sources: self
                .sources
                .values()
                .filter(|source| {
                    source.kind == SourceKind::Object
                        && source.occlusion_targets.iter().any(|open| *open < 0.99)
                })
                .count(),
            bed_rms_db: if self.level_probe_bed_samples > 0 {
                (10.0
                    * (self.level_probe_bed_sum / self.level_probe_bed_samples as f64)
                        .sqrt()
                        .log10()) as f32
            } else {
                -200.0
            },
            object_rms_db: if self.level_probe_object_samples > 0 {
                (10.0
                    * (self.level_probe_object_sum / self.level_probe_object_samples as f64)
                        .sqrt()
                        .log10()) as f32
            } else {
                -200.0
            },
        }
    }

    /// Wake probe for suspended sources, run at most once per convolution block
    /// from the render loop: a suspended source resumes when fresh PCM has been
    /// queued within its lookahead window.
    fn pending_suspend_recheck(&self, at: u64) -> bool {
        at % convolution::DEFAULT_PARTITION as u64 == 0
    }

    /// True only when no active source has the current codec sample. This is a
    /// producer-starvation guard, not the old all-source barrier: one late object
    /// is allowed to fade locally while any bed or other object keeps transport
    /// advancing. Without it, the native clock can race through future PCM and
    /// make the player incorrectly conclude that the program ended.
    fn has_any_pcm_at(&self, clock: u64) -> bool {
        self.sources.values().any(|source| {
            !source.remove_at.is_some_and(|remove_at| clock >= remove_at)
                && source.samples.has_at(clock)
        })
    }

    /// Renders source PCM into fixed virtual-speaker buses. PCM availability is
    /// intentionally source-local: a late object fades itself out instead of
    /// stopping all beds and objects at the next convolution boundary.
    fn prepare_source_renderers(
        source: &mut Source,
        set: Option<&hrtf::NativeHrtfSet>,
        wet: f32,
        directional: bool,
        auto_sky_directional: bool,
        effective_direct: bool,
        near_active: bool,
    ) {
        // Codec-provided metres enable the same dry-reference path as the
        // manual near-field switch. Applying the correction to the full BRIR
        // would also filter room residuals and alter the authored ambience.
        let source_near_active =
            !source.distance_infinite && (near_active || source.distance_m.is_some());
        if source.auto_sky_directional != auto_sky_directional {
            source.auto_sky_directional = auto_sky_directional;
        }
        source.continuous_active = source.kind == SourceKind::Object
            && (directional || auto_sky_directional)
            && source.zone_exclusion.is_empty();
        if source.continuous_active && source.continuous.is_none() {
            source.continuous = set
                .and_then(|set| directional::ContinuousSource::new(set).ok())
                .map(Box::new);
            if source.direct.is_none() && source.continuous.is_some() {
                source.continuous_mix = 1.0;
            }
        }
        if source.kind == SourceKind::Object
            && effective_direct
            && source.direct.is_none()
            && !set.is_some_and(|set| set.cinema.monitor.hardware.enabled)
            && (!source.continuous_active || source.continuous.is_none())
        {
            source.direct = set
                .and_then(|set| direct_renderer::DirectSource::new(set, wet).ok())
                .map(Box::new);
        }
        if let Some(direct) = &mut source.direct {
            if !source_near_active {
                direct.release_near_reference_when_bypassed();
            }
            if source.continuous_active && source.continuous_mix == 1.0 {
                direct.release_near_reference_when_silent();
            }
            if source_near_active
                && (!source.continuous_active || source.continuous_mix < 1.0)
                && direct.near_reference.is_none()
            {
                direct.near_reference = set
                    .and_then(|set| direct_renderer::DirectSource::new(set, 0.0).ok())
                    .map(Box::new);
            }
        }
        if source.continuous_active
            && source.continuous_mix == 1.0
            && source
                .direct
                .as_ref()
                .is_some_and(|direct| direct.is_idle())
        {
            source.direct = None;
        }
    }

    fn record_fast_activity(
        source: &Source,
        sample_pos: u64,
        snapshots: &mut [ObjectActivitySnapshot],
    ) {
        let Some(id) = source.object_id else {
            return;
        };
        if source.muted
            || source.remove_at.is_some_and(|at| sample_pos >= at)
            || sample_pos > source.activity_until
        {
            return;
        }
        if let Some(snapshot) = snapshots.iter_mut().find(|s| s.sample_pos == sample_pos) {
            if snapshot.count < MAX_SOURCES {
                snapshot.ids[snapshot.count] = id;
                snapshot.count += 1;
            }
        }
    }

    /// Source-major excitation avoids touching every track's PCM and metadata
    /// cache for each individual sample. Beds, exclusion zones and legacy
    /// transitions retain the general sample-major path. Monitor bass
    /// management is reduced from worker-local low-band accumulators.
    fn mix_continuous_objects(
        &mut self,
        frames: usize,
        speaker_targets: [f32; vbap::MAX_BUS_COUNT],
        effective_direct: bool,
        near_active: bool,
    ) {
        self.fast_activity.clear();
        for source in self.sources.values_mut() {
            source.fast_mixed = false;
        }
        #[cfg(any(test, feature = "pcm-diagnostic"))]
        if self.disable_fast_objects {
            return;
        }
        if frames == 0 || !self.directional_hrtf {
            return;
        }
        let end = self.sample_pos + frames as u64;
        let eligible = |source: &Source| {
            source.kind == SourceKind::Object
                && source.continuous_active
                && source.continuous.is_some()
                && source.direct.is_none()
                && source.continuous_mix == 1.0
                && source.lfe_gain == 0.0
                && source.lfe_target == 0.0
                && source.zone_exclusion.is_empty()
                && source
                    .spatial_events
                    .range(self.sample_pos..end)
                    .all(|(_, event)| event.zone_exclusion.is_empty())
        };
        if self.sources.values().filter(|s| eligible(s)).count() < 8 {
            return;
        }
        let mut tick = self.next_activity_tick.max(self.sample_pos + 1);
        while tick <= end {
            self.fast_activity.push(ObjectActivitySnapshot::empty(tick));
            tick = tick.saturating_add(self.activity_tick_every.max(1));
        }
        let mut controls = std::mem::take(&mut self.fast_mix_controls);
        controls.clear();
        let bass_target = if self.cinema.monitor.enabled
            && self.cinema.monitor.bass_enabled
            && self.layout != vbap::LayoutId::Stereo2_0
        {
            1.0
        } else {
            0.0
        };
        let bass_crossover_hz = (self.cinema_bass_mix > 1e-6 || bass_target > 0.0)
            .then_some(self.cinema.monitor.crossover_hz);
        let mut levels = self.speaker_levels;
        let mut background = self.speaker_background;
        let mut mix = self.direct_mix;
        let mut bass_mix = self.cinema_bass_mix;
        for _ in 0..frames {
            for (level, target) in levels.iter_mut().zip(speaker_targets) {
                *level += (target - *level).clamp(-1.0 / 2048.0, 1.0 / 2048.0);
            }
            for (amount, target) in background.iter_mut().zip(speaker_targets) {
                let target = if target == focus::BACKGROUND_GAIN {
                    1.0
                } else {
                    0.0
                };
                *amount += (target - *amount).clamp(-1.0 / 2048.0, 1.0 / 2048.0);
            }
            let target = if effective_direct { 1.0 } else { 0.0 };
            mix += (target - mix).clamp(-1.0 / 9600.0, 1.0 / 9600.0);
            bass_mix += (bass_target - bass_mix) / 256.0;
            controls.push((levels, background, mix, bass_mix));
        }
        let ctx = object_mixer::Context {
            normalize_direct_routes: self.direct_route_normalization(),
            layout: self.layout,
            head: self.head_pose,
            extent: self.source_extent,
            bundled_cues: self
                .active_hrtf_set
                .as_ref()
                .is_some_and(|set| set.spatial_cues_active()),
            near_active,
            presentation: self.spatial_presentation_active(),
            near_field: self.near_field,
            sample_rate: self.output_sample_rate,
            start: self.sample_pos,
            offset: self.block_offset,
            bass_crossover_hz,
            spatial_layer: self.spatial_layer,
            auxiliary_gains: &self.auxiliary_balance.gains,
            temporal: self.auxiliary_balance.temporal_control(),
            downmix_trims: &self.downmix_trims,
        };
        let mut sources: Vec<_> = self.sources.values_mut().filter(|s| eligible(s)).collect();
        for source in &mut sources {
            source.fast_mixed = true;
        }
        #[cfg(any(test, feature = "pcm-diagnostic"))]
        {
            self.fast_object_blocks += sources.len() as u64;
        }
        #[cfg(test)]
        let profile_start = std::time::Instant::now();
        object_mixer::mix(
            &mut sources,
            &mut self.fast_mix_buffers,
            &controls,
            ctx,
            &self.vbap,
            &self.fast_activity,
        );
        self.fast_mix_controls = controls;
        #[cfg(test)]
        {
            self.profile_ms[4] += profile_start.elapsed().as_secs_f64() * 1000.0;
        }
        #[cfg(test)]
        let profile_start = std::time::Instant::now();
        for buffer in &self.fast_mix_buffers {
            self.level_probe_bed_sum += buffer.level_probe_bed.0;
            self.level_probe_bed_samples += buffer.level_probe_bed.1;
            self.level_probe_object_sum += buffer.level_probe_object.0;
            self.level_probe_object_samples += buffer.level_probe_object.1;
        }
        let bus = self.bus_renderer.as_mut().unwrap();
        for buffer in &self.fast_mix_buffers {
            self.underrun_samples += buffer.underruns;
            self.route_update_count += buffer.route_updates;
            for frame in self.block_offset..self.block_offset + frames {
                bus.add_accumulated(frame, &buffer.frames[frame]);
                self.auxiliary_reference[frame].add(&buffer.frames[frame].auxiliary_reference);
                self.cinema_bass_delay[frame] += buffer.frames[frame].bass;
            }
        }
        for (i, snapshot) in self.fast_activity.iter_mut().enumerate() {
            for buffer in &self.fast_mix_buffers {
                for &id in buffer.activity[i].active_ids() {
                    if snapshot.count < MAX_SOURCES {
                        snapshot.ids[snapshot.count] = id;
                        snapshot.count += 1;
                    }
                }
            }
        }
        #[cfg(test)]
        {
            self.profile_ms[5] += profile_start.elapsed().as_secs_f64() * 1000.0;
        }
    }

    fn render_into(&mut self, output: &mut [f32], channels: usize) {
        if channels == 0 {
            output.fill(0.0);
            return;
        }
        let mut offset = 0;
        while offset < output.len() {
            let end = (offset + (convolution::DEFAULT_PARTITION - self.block_offset) * channels)
                .min(output.len());
            self.render_chunk(&mut output[offset..end], channels);
            offset = end;
        }
    }

    fn render_chunk(&mut self, output: &mut [f32], channels: usize) {
        if performance::workload_due() {
            performance::workload(performance_simulation::describe(self));
        }
        let _perf = performance::span(
            "render.block",
            "all",
            (output.len() / channels.max(1)) as u64,
        );
        output.fill(0.0);
        if self.paused || !self.output_active || self.bus_renderer.is_none() {
            return;
        }
        // A final throttled pose may never be followed by another message:
        // mobile providers suppress unchanged orientations. Consume the latest
        // accepted pose on the render worker at a convolution-block boundary.
        if self.block_offset == 0
            && self.pending_pose.is_some()
            && self
                .last_pose_apply
                .is_none_or(|last| last.elapsed() >= std::time::Duration::from_millis(20))
        {
            let pose = self.pending_pose.take().expect("checked pending pose");
            self.head_pose = Some(pose);
            self.last_pose_apply = Some(std::time::Instant::now());
            if self.pose_route_base.is_none() {
                self.pose_route_base = Some(pose);
            }
            let ids: Vec<_> = self.sources.keys().cloned().collect();
            for id in ids {
                let _ = self.route_source_now(&id, convolution::DEFAULT_PARTITION as u32);
            }
        }
        self.downmix_trims.prune(self.sample_pos);
        self.spatial_layer
            .refresh_beds(&mut self.sources, &self.vbap);
        auxiliary_balance::refresh_beds(&mut self.sources, &self.vbap);
        let auxiliary_enabled = self.binaural_enabled
            && self.spatial_enhancement_enabled
            && !self.authored.source_spatial_handled
            && !self.cinema.monitor.hardware.enabled
            && self.focused_speakers.is_empty()
            && self.speaker_mutes.is_empty()
            && self
                .speaker_levels
                .iter()
                .all(|level| (*level - 1.0).abs() < 1e-4);
        self.auxiliary_balance
            .set_enabled(auxiliary_enabled, false, self.block_offset);
        let stereo = self.sources.len() == 2
            && self
                .sources
                .values()
                .all(|source| source.kind == SourceKind::Bed)
            && self.sources.values().any(|source| {
                matches!(
                    source.bed_label.as_deref(),
                    Some("FrontLeft" | "L" | "Left")
                )
            })
            && self.sources.values().any(|source| {
                matches!(
                    source.bed_label.as_deref(),
                    Some("FrontRight" | "R" | "Right")
                )
            });
        if stereo && self.stereo_dry_bus.is_none() {
            self.stereo_dry_bus = self
                .active_hrtf_set
                .as_ref()
                .and_then(|set| bus_renderer::BusRenderer::new(set, &self.vbap, 0.0).ok());
        }
        self.refresh_stereo_bass();
        let stereo_index = if stereo && self.stereo_dry_bus.is_some() {
            match self.stereo_mode {
                StereoMode::Original => 0,
                StereoMode::Dry => 1,
                StereoMode::Room => 2,
            }
        } else {
            2
        };
        let plain_needed =
            !self.binaural_enabled || self.plain_warmup > 0 || self.binaural_mix < 1.0;
        let speaker_targets: [f32; vbap::MAX_BUS_COUNT] = std::array::from_fn(|bus| {
            vbap::speakers(self.layout)
                .get(bus)
                .map_or(1.0, |speaker| self.speaker_target(speaker.name))
        });
        // Apply fixed-channel rebinding at the codec clock, not when a host
        // decodes a future compatibility frame ahead of playback.
        for source in self.sources.values_mut() {
            while source
                .bed_events
                .first_key_value()
                .is_some_and(|(at, _)| *at <= self.sample_pos)
            {
                let (_, label) = source.bed_events.pop_first().expect("checked event");
                let route = bed_route_custom(
                    &label,
                    &self.vbap,
                    self.head_pose,
                    source.authored_bed_position,
                );
                source.bed_label = Some(label);
                source.dolby_trim = Default::default();
                Self::set_source_route(source, route, 0);
            }
        }
        let render_frames = output.len() / channels;
        let block_end = self.sample_pos.saturating_add(render_frames as u64);
        let speaker_levels_dynamic = self
            .speaker_levels
            .iter()
            .zip(speaker_targets)
            .any(|(level, target)| (*level - target).abs() > 1e-6 || (*level - 1.0).abs() > 1e-6);
        let plain_dynamic: std::collections::HashSet<_> = if plain_needed {
            self.sources
                .iter()
                .filter_map(|(id, source)| {
                    (speaker_levels_dynamic
                        || source.motion.is_some()
                        || source
                            .spatial_events
                            .range(self.sample_pos..block_end)
                            .next()
                            .is_some()
                        || source
                            .bed_events
                            .range(self.sample_pos..block_end)
                            .next()
                            .is_some()
                        || self
                            .downmix_trims
                            .changes_during(self.sample_pos, block_end))
                    .then(|| id.clone())
                })
                .collect()
        } else {
            std::collections::HashSet::new()
        };
        let flat_gains: HashMap<_, _> = if plain_needed {
            self.sources
                .iter()
                .filter(|(_, source)| source.remove_at.is_none_or(|at| at > self.sample_pos))
                .map(|(id, source)| {
                    (
                        id.clone(),
                        Self::plain_source_gains(source, self.layout, &self.speaker_levels),
                    )
                })
                .collect()
        } else {
            HashMap::new()
        };
        let mut underruns = 0_u64;
        let stage_started = Instant::now();
        let vbap = self.vbap.clone();
        let head_pose = self.head_pose;
        let normalize_direct_routes = self.direct_route_normalization();
        let presentation_active = self.spatial_presentation_active();
        if let Some(bus) = &mut self.bus_renderer {
            bus.set_presentation(
                presentation_active,
                self.authored.enabled || self.cinema.monitor.hardware.enabled,
            );
        }
        let lfe_target = self.speaker_target("LFE");
        let near_active = !self.bed_compatibility
            && self.near_field.enabled
            && (!self.cinema.monitor.hardware.enabled || self.directional_hrtf);
        let base_effective_direct = self.directional_hrtf
            || ((self.direct_objects || near_active) && !self.cinema.monitor.hardware.enabled);
        let layout_ceiling = self.vbap.highest_elevation();
        let auto_sky_codec = !self.bed_compatibility
            && !self.directional_hrtf
            && Self::is_dolby_object_codec(self.program_codec.as_deref());
        // Offline path-isolation only. Release always retains the existing
        // sky-object fallback; disabling it is not a production proposal.
        #[cfg(test)]
        let auto_sky_codec = auto_sky_codec
            && std::env::var("SDA_DIAGNOSTIC_DISABLE_AUTO_SKY").as_deref() != Ok("1");
        let auto_sky_active = auto_sky_codec
            && self
                .sources
                .values()
                .any(|source| Self::object_requires_sky_hrtf(source, layout_ceiling));
        let effective_direct = base_effective_direct || auto_sky_active;
        for (id, source) in self.sources.iter_mut() {
            let auto_sky_directional =
                auto_sky_codec && Self::object_requires_sky_hrtf(source, layout_ceiling);
            Self::prepare_source_renderers(
                source,
                self.active_hrtf_set.as_ref(),
                self.hrtf_wet_weight,
                self.directional_hrtf,
                auto_sky_directional,
                base_effective_direct || auto_sky_directional,
                near_active,
            );
            if performance::enabled() {
                if let Some(c) = &mut source.continuous {
                    if c.perf_id.is_empty() {
                        c.perf_id = id.clone();
                    }
                }
                if let Some(c) = &mut source.direct {
                    if c.perf_id.is_empty() {
                        c.perf_id = id.clone();
                    }
                }
            }
        }
        self.front_common.prepare_reflection_tracking(
            &mut self.sources,
            self.sample_pos + (convolution::DEFAULT_PARTITION - self.block_offset) as u64,
        );
        if self.block_offset == 0 {
            self.bus_renderer.as_mut().unwrap().begin_block();
            self.update_occlusion(head_pose);
        }
        let prepare_micros = stage_started.elapsed().as_micros() as u64;
        let stage_started = Instant::now();
        // A complete carried plain block lets the scene keep its exact fast path while Off.
        let compatible_block = self
            .compatible_pcm
            .as_ref()
            .is_some_and(|plain| plain.available(self.sample_pos, output.len() / channels));
        if self.binaural_enabled || compatible_block {
            self.mix_continuous_objects(
                output.len() / channels,
                speaker_targets,
                effective_direct,
                near_active,
            );
        } else {
            for source in self.sources.values_mut() {
                source.fast_mixed = false;
            }
        }
        let fast_mix_micros = stage_started.elapsed().as_micros() as u64;
        // Reduce completed object outputs source-major. Reading 108 widely
        // separated convolver allocations once per sample thrashes the cache;
        // each source's contiguous block can instead be consumed in one pass.
        // Only fast-path sources have stable renderer ownership for this chunk.
        // General-path events can replace a convolver within the chunk.
        let stage_started = Instant::now();
        let mut object_output = [[0.0_f32; 2]; convolution::DEFAULT_PARTITION];
        let range = self.block_offset..self.block_offset + output.len() / channels;
        #[cfg(test)]
        let profile_start = std::time::Instant::now();
        for source in self.sources.values().filter(|source| source.fast_mixed) {
            for index in range.clone() {
                if let Some(continuous) = &source.continuous {
                    object_output[index][0] += continuous.frames[index].output[0];
                    object_output[index][1] += continuous.frames[index].output[1];
                }
                if let Some(direct) = &source.direct {
                    object_output[index][0] += direct.left[index];
                    object_output[index][1] += direct.right[index];
                }
            }
        }
        #[cfg(test)]
        {
            self.profile_ms[6] += profile_start.elapsed().as_secs_f64() * 1000.0;
        }
        let fast_reduce_micros = stage_started.elapsed().as_micros() as u64;
        let stage_started = Instant::now();
        let mut sample_micros = 0;
        let mut directional_micros = 0;
        let mut direct_micros = 0;
        let mut bus_micros = 0;
        for frame in output.chunks_exact_mut(channels) {
            let at = self.sample_pos;
            let block_index = self.block_offset;
            let bass_target = if self.cinema.monitor.enabled
                && self.cinema.monitor.bass_enabled
                && self.layout != vbap::LayoutId::Stereo2_0
            {
                1.0
            } else {
                0.0
            };
            self.cinema_bass_mix += (bass_target - self.cinema_bass_mix) / 256.0;
            let bass_output = self.cinema_bass_delay[block_index];
            self.cinema_bass_delay[block_index] = 0.0;
            for (i, weight) in self.stereo_weights.iter_mut().enumerate() {
                let target = if i == stereo_index { 1.0 } else { 0.0 };
                *weight += (target - *weight) / 256.0;
            }
            for (level, target) in self.speaker_levels.iter_mut().zip(speaker_targets) {
                *level += (target - *level).clamp(-1.0 / 2048.0, 1.0 / 2048.0);
            }
            for (amount, target) in self.speaker_background.iter_mut().zip(speaker_targets) {
                let background = if target == focus::BACKGROUND_GAIN {
                    1.0
                } else {
                    0.0
                };
                *amount += (background - *amount).clamp(-1.0 / 2048.0, 1.0 / 2048.0);
            }
            self.speaker_lfe_level +=
                (lfe_target - self.speaker_lfe_level).clamp(-1.0 / 2048.0, 1.0 / 2048.0);
            if block_index == 0 {
                self.headphone.begin_block();
                if let Some(bus) = &mut self.stereo_dry_bus {
                    bus.begin_block();
                }
            }
            let original = std::array::from_fn::<_, 2, _>(|ear| {
                self.hardware_stereo[ear].process(self.stereo_delay[block_index][ear])
            });
            self.stereo_delay[block_index] = [0.0; 2];
            let mut lfe_sum = 0.0_f32;
            let mut plain_sum = [0.0_f32; 2];
            let mut direct_sum = object_output[block_index];
            if let Some(center) = &self.front_common.center {
                for ear in 0..2 {
                    direct_sum[ear] += center.frames[block_index].output[ear];
                }
            }
            // Fade the excitation, retaining both paths' convolution tails.
            let target_mix = if effective_direct { 1.0 } else { 0.0 };
            self.direct_mix += (target_mix - self.direct_mix).clamp(-1.0 / 9600.0, 1.0 / 9600.0);
            for (perf_id, source) in self
                .sources
                .iter_mut()
                .filter(|(_, source)| !source.fast_mixed)
            {
                if let Some(continuous) = &source.continuous {
                    direct_sum[0] += continuous.frames[block_index].output[0];
                    direct_sum[1] += continuous.frames[block_index].output[1];
                }
                if let Some(direct) = &source.direct {
                    direct_sum[0] += direct.left[block_index];
                    direct_sum[1] += direct.right[block_index];
                }
                if let Some(label) = source.bed_events.remove(&at) {
                    let route =
                        bed_route_custom(&label, &vbap, head_pose, source.authored_bed_position);
                    source.bed_label = Some(label);
                    source.dolby_trim = Default::default();
                    source.auxiliary_route_at = u64::MAX;
                    Self::set_source_route(source, route, 0);
                }
                if source.remove_at.is_some_and(|remove_at| at >= remove_at) {
                    continue;
                }
                // Mute/unmute events must land even while suspended: an unmute
                // is what wakes the source back up.
                if let Some(muted) = source.mute_events.remove(&at) {
                    source.muted = muted;
                    if !muted {
                        source.suspended = false;
                    }
                }
                // Metadata follows the codec clock even when a source is
                // suspended; its next audible sample must use the current state.
                if source.kind == SourceKind::Object {
                    let mut changed =
                        dolby_trim_render::update_warp(&self.downmix_trims, source, at);
                    if let Some(event) = source.spatial_events.remove(&at) {
                        changed |= Self::start_source_motion(source, event);
                        if changed {
                            // A moving object can cross the layout ceiling after
                            // this render block starts. Evaluate its new metadata
                            // directly instead of relying on the block-start scan.
                            let auto_sky = auto_sky_codec
                                && Self::object_requires_sky_hrtf(source, layout_ceiling);
                            Self::prepare_source_renderers(
                                source,
                                self.active_hrtf_set.as_ref(),
                                self.hrtf_wet_weight,
                                self.directional_hrtf,
                                auto_sky,
                                base_effective_direct || auto_sky,
                                near_active,
                            );
                        }
                    }
                    // Preserve the authored motion resolution independently of
                    // the FFT partition used by long room/headphone filters.
                    let expanded = self.source_extent.enabled
                        && (self.source_extent.width > 0.0
                            || source.extent[0] > 0.0
                            || source.extent[2] > 0.0
                            || source
                                .motion
                                .as_ref()
                                .is_some_and(|m| m.extent[0] > 0.0 || m.extent[2] > 0.0));
                    let motion_quantum: u64 = if expanded { 512 } else { 128 };
                    let motion_phase = if expanded {
                        at % motion_quantum
                    } else {
                        block_index as u64 % motion_quantum
                    };
                    if source.motion.is_some() && (changed || motion_phase == 0) {
                        #[cfg(test)]
                        let profile_start = std::time::Instant::now();
                        Self::route_motion_block(
                            source,
                            &vbap,
                            head_pose,
                            self.source_extent,
                            (motion_quantum - motion_phase) as u32,
                        );
                        #[cfg(test)]
                        {
                            self.profile_ms[0] += profile_start.elapsed().as_secs_f64() * 1000.0;
                        }
                        self.route_update_count = self.route_update_count.saturating_add(1);
                    } else if changed {
                        Self::set_source_route(
                            source,
                            RouteGains {
                                buses: if self.source_extent.enabled {
                                    source_extent::route(
                                        &vbap,
                                        source.render_position(),
                                        head_pose,
                                        source.extent,
                                        source.horizontal_only,
                                        &source.zone_exclusion,
                                        self.source_extent,
                                    )
                                } else {
                                    bus_renderer::route_zoned(
                                        &vbap,
                                        source.render_position(),
                                        head_pose,
                                        source.spread,
                                        source.diffuse,
                                        source.horizontal_only,
                                        &source.zone_exclusion,
                                    )
                                },
                                lfe: 0.0,
                            },
                            0,
                        );
                        self.route_update_count = self.route_update_count.saturating_add(1);
                    }
                }
                if let Some(event) = source.gain_events.remove(&at) {
                    source.target_gain = event.gain;
                    source.ramp_remaining = event.ramp;
                    source.ramp_step = if event.ramp == 0 {
                        source.gain = event.gain;
                        0.0
                    } else {
                        (event.gain - source.gain) / event.ramp as f32
                    };
                    source.suspended = false;
                }
                if source.suspended {
                    if let Some(direct) = &mut source.direct {
                        if block_index == 0 {
                            direct.schedule_focus(
                                self.layout,
                                self.hrtf_wet_weight,
                                std::array::from_fn(|bus| {
                                    source.bus_gains[bus] * self.speaker_levels[bus]
                                }),
                                self.speaker_background,
                            );
                        }
                    }
                    Self::advance_source_envelopes(source, 1);
                    if at % convolution::DEFAULT_PARTITION as u64 == 0
                        && source.samples.has_future_pcm_within(at, 4800)
                    {
                        source.suspended = false;
                    }
                    continue;
                }
                // Match master worklet timing: the event boundary emits the
                // current vector/scalar first, then advances its envelopes for
                // the following sample. Advancing here would make every moving
                // object start one step ahead of its scheduled codec sample.
                let perf_mix_start = performance::start();
                let raw = source.samples.take(at);
                if let Some(value) = raw {
                    let is_bed = source.kind == SourceKind::Bed;
                    if is_bed {
                        self.level_probe_bed_sum += (value as f64) * (value as f64);
                        self.level_probe_bed_samples += 1;
                    } else {
                        self.level_probe_object_sum += (value as f64) * (value as f64);
                        self.level_probe_object_samples += 1;
                    }
                }
                let target = if raw.is_some() { 1.0 } else { 0.0 };
                if target != source.availability_target {
                    // Streams legitimately encode whole silent passages per object.
                    // A hard 0.67 ms edge after minutes of encoded silence is audible
                    // as stutter, so re-entry fades track the silence length while
                    // departures stay at the fast master ramp.
                    let silence = at.saturating_sub(source.last_audible_at);
                    let ramp = if target == 1.0 && silence > self.output_sample_rate as u64 {
                        self.output_sample_rate / 100 // 10 ms de-pop on long-silence re-entry
                    } else {
                        32
                    };
                    source.availability_target = target;
                    source.availability_ramp_remaining = ramp;
                    source.availability_step = (target - source.availability) / ramp as f32;
                }
                if source.availability_ramp_remaining > 0 {
                    source.availability += source.availability_step;
                    source.availability_ramp_remaining -= 1;
                    if source.availability_ramp_remaining == 0 {
                        source.availability = source.availability_target;
                    }
                }
                if raw.is_some() {
                    source.last_audible_at = at;
                }
                // Enter suspend: a muted source with no queued future PCM has
                // nothing to render until an unmute or new PCM arrives. Its
                // whole body is skipped from the next block onward.
                if source.muted
                    && !source.suspended
                    && raw.is_none()
                    && !source.samples.has_future_pcm_within(at, 4800)
                    && source.gain_events.is_empty()
                    && source.spatial_events.is_empty()
                {
                    source.suspended = true;
                }
                let dry_source = raw.unwrap_or(0.0)
                    * source.availability
                    * source.gain
                    * if source.muted { 0.0 } else { 1.0 };
                let mut sample = dry_source * Self::distance_gain(source);
                sample *=
                    dolby_trim_render::source_gain(&self.downmix_trims, source, self.layout, at);
                sample *= self.spatial_layer.source_gain(source, at);
                sample = auxiliary_balance::process_source_detail(
                    source,
                    sample,
                    at,
                    self.auxiliary_balance.gains[block_index],
                    &mut self.auxiliary_reference[block_index],
                    self.output_sample_rate,
                    &vbap,
                    Some(self.auxiliary_balance.temporal_control()),
                    block_index,
                );
                if plain_needed {
                    let gains = if plain_dynamic.contains(perf_id) {
                        Self::plain_source_gains(source, self.layout, &self.speaker_levels)
                    } else {
                        flat_gains.get(perf_id).copied().unwrap_or([0.0; 2])
                    };
                    plain_sum[0] += sample * gains[0];
                    plain_sum[1] += sample * gains[1];
                }
                let original_sample = sample;
                if presentation_active
                    && !source.muted
                    && source.auxiliary_weight > 0.0
                    && source.lfe_gain == 0.0
                    && source.lfe_target == 0.0
                {
                    if block_index == 0 {
                        source.envelopment_route = bus_renderer::route_zoned(
                            &vbap,
                            source.render_position(),
                            None,
                            0.0,
                            1.0,
                            source.horizontal_only,
                            &source.zone_exclusion,
                        );
                    }
                    self.bus_renderer.as_mut().unwrap().add_envelopment(
                        sample * source.auxiliary_weight,
                        &source.envelopment_route,
                        block_index,
                    );
                }
                if (self.cinema_bass_mix > 1e-6 || bass_target > 0.0) && source.lfe_gain == 0.0 {
                    if source
                        .bass_split
                        .as_ref()
                        .is_none_or(|filter| filter.frequency != self.cinema.monitor.crossover_hz)
                    {
                        source.bass_split =
                            cinema::BassSplit::new(self.cinema.monitor.crossover_hz).ok();
                    }
                    if let Some(filter) = &mut source.bass_split {
                        let (low, high) = filter.process(sample);
                        let contribution: f32 = source
                            .bus_gains
                            .iter()
                            .zip(&self.speaker_levels)
                            .map(|(gain, level)| gain * level)
                            .sum();
                        self.cinema_bass_delay[block_index] +=
                            low * contribution * self.cinema_bass_mix;
                        sample += (high - sample) * self.cinema_bass_mix;
                    }
                }
                if source.object_id.is_some() && sample.abs() >= OBJECT_ACTIVITY_THRESHOLD {
                    source.activity_until =
                        at.saturating_add((self.output_sample_rate as f32 * 0.2).round() as u64);
                }
                if raw.is_none() && source.gain != 0.0 {
                    underruns += 1;
                }
                if stereo {
                    let ear = if matches!(
                        source.bed_label.as_deref(),
                        Some("FrontLeft" | "L" | "Left")
                    ) {
                        0
                    } else {
                        1
                    };
                    self.stereo_delay[block_index][ear] += original_sample;
                    if let Some(bus) = &mut self.stereo_dry_bus {
                        bus.add(
                            sample * ROOM_SPEAKER_REFERENCE_GAIN,
                            &std::array::from_fn(|i| source.bus_gains[i] * self.speaker_levels[i]),
                            block_index,
                        );
                    }
                }
                if source.kind == SourceKind::Object {
                    let target = if self.source_extent.enabled && !source.continuous_active {
                        source.diffuse.max(self.source_extent.diffusion)
                    } else {
                        0.0
                    };
                    source.diffusion_mix +=
                        (target - source.diffusion_mix).clamp(-1.0 / 9600.0, 1.0 / 9600.0);
                    if source.diffusion_mix > 0.0 {
                        if block_index == 0 {
                            let projected = Self::project_source_motion(
                                source,
                                at,
                                convolution::DEFAULT_PARTITION as u32 / 2,
                            );
                            let mut position = [
                                projected.position[0],
                                projected.position[1] * source.dolby_y_scale,
                                projected.position[2],
                            ];
                            if projected.horizontal_only {
                                position[2] = 0.0;
                            }
                            source.diffuse_route = bus_renderer::route_zoned(
                                &vbap,
                                position,
                                head_pose,
                                0.0,
                                1.0,
                                projected.horizontal_only,
                                &projected.zone_exclusion,
                            );
                        }
                        for bus in 0..vbap.bus_count() {
                            self.bus_renderer.as_mut().unwrap().add_diffuse(
                                bus,
                                sample
                                    * source.diffusion_mix.sqrt()
                                    * source.diffuse_route[bus]
                                    * self.speaker_levels[bus],
                                block_index,
                            );
                        }
                        sample *= (1.0 - source.diffusion_mix).sqrt();
                    }
                }
                // ADM masters carry silent PCM for inactive objects. Keep their
                // clocks, filters and envelopes running, but avoid zero bus work.
                let bus_sample = sample
                    * ROOM_SPEAKER_REFERENCE_GAIN
                    * if source.direct.is_some() {
                        1.0 - self.direct_mix
                    } else if source.continuous.is_some() {
                        // Hardware exclusion-zone fallback has no legacy object
                        // convolver. Return its faded share to the hardware bus.
                        1.0 - self.direct_mix * source.continuous_mix
                    } else {
                        1.0
                    };
                if bus_sample != 0.0 {
                    self.bus_renderer.as_mut().expect("checked above").add(
                        bus_sample,
                        &std::array::from_fn(|bus| {
                            source.bus_gains[bus] * self.speaker_levels[bus]
                        }),
                        block_index,
                    );
                }
                if source.direct.is_some() || source.continuous.is_some() {
                    if let Some(direct) = &mut source.direct {
                        if block_index == 0 {
                            direct.schedule_focus(
                                self.layout,
                                self.hrtf_wet_weight,
                                std::array::from_fn(|bus| {
                                    source.bus_gains[bus] * self.speaker_levels[bus]
                                }),
                                self.speaker_background,
                            );
                        }
                    }
                    let target = if source.continuous_active && source.continuous.is_some() {
                        1.0
                    } else {
                        0.0
                    };
                    source.continuous_mix +=
                        (target - source.continuous_mix).clamp(-1.0 / 9600.0, 1.0 / 9600.0);
                    if block_index == 0 {
                        // Exclusion zones retain their authored speaker routing.
                        let gains = Self::continuous_route_gains(
                            source,
                            &self.speaker_levels,
                            normalize_direct_routes,
                        );
                        let direction = Self::continuous_direction(
                            source,
                            head_pose,
                            self.source_extent,
                            presentation_active,
                            at,
                            convolution::DEFAULT_PARTITION as u32 / 2,
                        );
                        if let Some(continuous) = &mut source.continuous {
                            continuous.schedule(
                                direction,
                                self.layout,
                                gains,
                                self.speaker_background,
                            );
                        }
                    }
                    if block_index % 128 == 0 {
                        let near_settings = near_field::Settings {
                            enabled: near_active || source.distance_m.is_some(),
                            ..self.near_field
                        };
                        let near = if let Some(position) =
                            Self::physical_near_position(source, near_settings)
                        {
                            near_field::target(position, head_pose, near_settings)
                        } else if near_active && !source.distance_infinite {
                            near_field::target(source.render_position(), head_pose, near_settings)
                        } else {
                            near_field::Target::identity()
                        };
                        source.near_target = near.gain;
                        source.near_spatial = near;
                    }
                    let object_sample = sample * ROOM_SPEAKER_REFERENCE_GAIN * self.direct_mix;
                    if let Some(direct) = &mut source.direct {
                        if block_index == 0 {
                            direct.occlusion_targets = source.occlusion_targets;
                        }
                        direct.near_targets[block_index] = source.near_spatial;
                        direct.input[block_index] = object_sample * (1.0 - source.continuous_mix);
                    }
                    let reflection_position = source.render_position();
                    if let Some(continuous) = &mut source.continuous {
                        let cue_gain = source.motion_cues.next(
                            [
                                source.position[0],
                                source.position[1] * source.dolby_y_scale,
                                source.position[2],
                            ],
                            at,
                            self.output_sample_rate,
                            self.active_hrtf_set
                                .as_ref()
                                .is_some_and(|set| set.spatial_cues_active()),
                        );
                        if block_index == 0 {
                            continuous.occlusion_targets = source.occlusion_targets;
                        }
                        let input = object_sample * source.continuous_mix;
                        continuous.frames[block_index].input = input;
                        continuous.frames[block_index].near = source.near_spatial;
                        if input != 0.0 || continuous.tracks_reflection_routes() {
                            // Near sources sit outside the reverberant field:
                            // fade their room contribution as they close in.
                            let proximity_dry = near_field::reflection_gain(
                                reflection_position,
                                source.distance_m,
                                source.distance_infinite,
                                near_field::Settings {
                                    enabled: near_active,
                                    ..self.near_field
                                },
                            );
                            let route = std::array::from_fn(|bus| {
                                source.bus_gains[bus] * self.speaker_levels[bus]
                            });
                            continuous.record_reflection_route(
                                block_index,
                                &route,
                                proximity_dry * cue_gain,
                            );
                            if input != 0. {
                                self.bus_renderer.as_mut().unwrap().add_reflections(
                                    input * proximity_dry * cue_gain,
                                    &route,
                                    block_index,
                                );
                            }
                        }
                    }
                }
                if !self.lfe_muted {
                    lfe_sum += sample * source.lfe_gain * self.speaker_lfe_level;
                }
                Self::advance_source_envelopes(source, 1);
                if let Some(start) = perf_mix_start {
                    source.perf_mix_ns += start.elapsed().as_nanos() as u64;
                    source.perf_mix_samples += 1;
                    if block_index + 1 == convolution::DEFAULT_PARTITION {
                        performance::sample(
                            "source.routing_and_mix",
                            perf_id,
                            source.perf_mix_ns as f64 / 1_000_000.0,
                            source.perf_mix_samples,
                        );
                        source.perf_mix_ns = 0;
                        source.perf_mix_samples = 0;
                    }
                }
            }
            for ear in 0..2 {
                let input = self.stereo_delay[block_index][ear] * self.speaker_levels[ear];
                let filtered = self.stereo_background[ear].process(input);
                self.stereo_delay[block_index][ear] =
                    input + (filtered - input) * self.speaker_background[ear];
            }
            if let Some(event) = self.program_events.remove(&at) {
                self.program_metadata_gain = event.gain;
                self.set_program_target(event.gain, false);
            }
            self.bus_renderer
                .as_mut()
                .expect("checked above")
                .finish_diffuse_frame(block_index);
            self.bus_renderer
                .as_mut()
                .unwrap()
                .process_presentation_frame(block_index, head_pose, &vbap, &self.speaker_levels);
            self.bus_renderer
                .as_mut()
                .expect("checked above")
                .shape_background(block_index, &self.speaker_background);
            if let Some(bus) = &mut self.stereo_dry_bus {
                bus.shape_background(block_index, &self.speaker_background);
            }
            let dry = self
                .stereo_dry_bus
                .as_ref()
                .map_or([0.0; 2], |bus| bus.output_at(block_index));
            let binaural = self
                .bus_renderer
                .as_ref()
                .expect("checked above")
                .output_at(block_index);
            let mut lfe = self.lfe_path.process(lfe_sum) * 0.5
                + bass_output
                    * cinema::db(self.cinema.monitor.bass_db)
                    * self.speaker_lfe_level
                    * if self.lfe_muted { 0.0 } else { 1.0 };
            lfe = self.hardware_lfe.process(lfe);
            if self.cinema.enabled {
                lfe *= self
                    .cinema
                    .speakers
                    .get("LFE")
                    .map_or(1.0, |s| cinema::db(s.gain_db));
            }
            lfe *= self.cinema.monitor.gain("LFE");
            {
                if !self.cinema_sub_delay.is_empty() {
                    let delayed = self.cinema_sub_delay[self.cinema_sub_cursor];
                    self.cinema_sub_delay[self.cinema_sub_cursor] = lfe;
                    self.cinema_sub_cursor =
                        (self.cinema_sub_cursor + 1) % self.cinema_sub_delay.len();
                    lfe = delayed;
                }
            }
            let compensated = self.headphone.output_at(block_index);
            self.headphone.add(
                block_index,
                std::array::from_fn(|ear| {
                    original[ear] * self.stereo_weights[0]
                        + (dry[ear] + lfe) * self.stereo_weights[1]
                        + (lfe + binaural[ear] + direct_sum[ear]) * self.stereo_weights[2]
                }),
            );
            // Match master binaural ordering: summed HRTF/LFE -> headphone FIR
            // -> EQ -> volume/program -> linked guard (no fixed makeup).
            let equalized = self.binaural_eq.process(compensated[0], compensated[1]);
            // Same shelf for both ears, complete mix before linked protection.
            let equalized = std::array::from_fn::<_, 2, _>(|ear| {
                self.output_clarity[ear].process(equalized[ear]) * self.spatial_preamp.gain()
            });
            let equalized = if !self.authored.enabled && !self.cinema.monitor.hardware.enabled {
                self.listening.process(equalized)
            } else {
                equalized
            };
            let plain = self.plain_delay[block_index];
            // Always consume carried compatibility PCM at the codec clock.
            // Skipping take() would leave its read cache behind and could
            // restore stale slots when the ring later wraps.
            let carried_plain = self
                .compatible_pcm
                .as_mut()
                .and_then(|plain| plain.take(at));
            self.plain_delay[block_index] = carried_plain.unwrap_or(plain_sum);
            let target = if self.binaural_enabled || self.plain_warmup > 0 {
                1.0
            } else {
                0.0
            };
            self.plain_warmup = self.plain_warmup.saturating_sub(1);
            self.binaural_mix += (target - self.binaural_mix).clamp(-1.0 / 480.0, 1.0 / 480.0);
            let equalized = if self.binaural_mix == 0.0 {
                plain
            } else if self.binaural_mix == 1.0 {
                equalized
            } else {
                std::array::from_fn(|ear| {
                    equalized[ear] * self.binaural_mix + plain[ear] * (1.0 - self.binaural_mix)
                })
            };
            self.auxiliary_balance.mark_applied(block_index);
            self.auxiliary_balance.observe_at(
                self.auxiliary_reference[block_index],
                self.program_gain * self.spatial_preamp.gain(),
                at,
            );
            self.auxiliary_reference[block_index] = Default::default();
            let device_corrected = self.output_device.process(equalized);
            let guarded = self.process_final_output(device_corrected);
            if channels >= 2 {
                frame[0] = guarded[0];
                frame[1] = guarded[1];
            } else if channels == 1 {
                frame[0] = 0.5 * (guarded[0] + guarded[1]);
            }
            self.advance_output_envelopes();
            if block_index + 1 == convolution::DEFAULT_PARTITION {
                let room = if self.peak_guard.is_limiting() {
                    None
                } else {
                    self.output_dynamics.available_headroom_db()
                };
                self.auxiliary_balance.set_output_headroom(room);
                self.auxiliary_balance.finish_block();
                sample_micros = stage_started.elapsed().as_micros() as u64;
                if let Some(set) = &mut self.active_hrtf_set {
                    self.spatial_balance.prepare(
                        &mut self.sources,
                        self.directional_hrtf
                            && !self.front_common.enabled
                            && !self.cinema.monitor.hardware.enabled
                            && self.speaker_mutes.is_empty()
                            && self.focused_speakers.is_empty(),
                        self.output_sample_rate,
                    );
                    // Work on completed excitation, after both object mixers.
                    // Center and original paths have identical partition latency.
                    self.front_common.prepare(
                        &mut self.sources,
                        set,
                        self.bus_renderer.as_mut().unwrap(),
                        self.layout,
                        &self.vbap,
                        head_pose,
                        self.near_field,
                        self.directional_hrtf
                            && (self.front_common.grouped
                                || Self::is_dolby_object_codec(self.program_codec.as_deref()))
                            && !self.cinema.monitor.hardware.enabled
                            && self.speaker_mutes.is_empty()
                            && self.focused_speakers.is_empty()
                            && self.speaker_levels.iter().all(|v| (*v - 1.0).abs() < 1e-6),
                    );
                    let finish_started = Instant::now();
                    #[cfg(test)]
                    let profile_start = std::time::Instant::now();
                    let _ = directional::finish_sources(
                        self.sources
                            .values_mut()
                            .filter_map(|source| source.continuous.as_deref_mut())
                            .chain(self.front_common.center.as_deref_mut()),
                        set,
                    );
                    #[cfg(test)]
                    {
                        self.profile_ms[1] += profile_start.elapsed().as_secs_f64() * 1000.0;
                    }
                    directional_micros = finish_started.elapsed().as_micros() as u64;
                    let finish_started = Instant::now();
                    #[cfg(test)]
                    let profile_start = std::time::Instant::now();
                    let _ = direct_renderer::finish_sources(
                        self.sources
                            .values_mut()
                            .filter_map(|source| source.direct.as_deref_mut()),
                        set,
                        &self.vbap,
                        self.hrtf_wet_weight,
                    );
                    #[cfg(test)]
                    {
                        self.profile_ms[2] += profile_start.elapsed().as_secs_f64() * 1000.0;
                    }
                    direct_micros = finish_started.elapsed().as_micros() as u64;
                }
                let finish_started = Instant::now();
                #[cfg(test)]
                let profile_start = std::time::Instant::now();
                let _ = self
                    .bus_renderer
                    .as_mut()
                    .expect("checked above")
                    .finish_block();
                #[cfg(test)]
                {
                    self.profile_ms[3] += profile_start.elapsed().as_secs_f64() * 1000.0;
                }
                let _ = self.headphone.finish_block();
                if let Some(bus) = &mut self.stereo_dry_bus {
                    let _ = bus.finish_block();
                }
                bus_micros = finish_started.elapsed().as_micros() as u64;
            }
            self.sample_pos += 1;
            self.queue_object_activity_snapshot(self.sample_pos);
            self.block_offset = (self.block_offset + 1) % convolution::DEFAULT_PARTITION;
        }
        self.underrun_samples += underruns;
        self.sources.retain(|_, source| {
            !source
                .remove_at
                .is_some_and(|remove_at| self.sample_pos >= remove_at)
        });
        self.last_render_stages = RenderStageMicros {
            prepare: prepare_micros,
            fast_mix: fast_mix_micros,
            fast_reduce: fast_reduce_micros,
            sample: if sample_micros == 0 {
                stage_started.elapsed().as_micros() as u64
            } else {
                sample_micros
            },
            directional: directional_micros,
            direct: direct_micros,
            bus: bus_micros,
        };
    }

    #[cfg(test)]
    fn mix(&mut self, output: &mut [f32], channels: usize) {
        self.render_into(output, channels);
    }
}

fn one_hot_route(bus: usize) -> RouteGains {
    let mut buses = [0.0; vbap::MAX_BUS_COUNT];
    if bus < buses.len() {
        buses[bus] = 1.0;
    }
    RouteGains { buses, lfe: 0.0 }
}

fn static_bed_position(azimuth: f32, elevation: f32) -> [f32; 3] {
    let azimuth = azimuth.to_radians();
    let elevation = elevation.to_radians();
    [
        -elevation.cos() * azimuth.sin(),
        elevation.cos() * azimuth.cos(),
        elevation.sin(),
    ]
}

/// Mirrors master label aliases, snapping a bed to the selected room's exact
/// physical speaker when it exists and VBAP-folding only labels absent there.
fn bed_route(label: &str, solver: &vbap::VbapSolver) -> RouteGains {
    bed_route_with_head(label, solver, None)
}

fn bed_route_with_head(
    label: &str,
    solver: &vbap::VbapSolver,
    head: Option<[f32; 4]>,
) -> RouteGains {
    bed_route_custom(label, solver, head, None)
}
fn bed_route_custom(
    label: &str,
    solver: &vbap::VbapSolver,
    head: Option<[f32; 4]>,
    authored: Option<[f32; 3]>,
) -> RouteGains {
    let (name, position) = match label {
        "LFE" | "LFE2" | "Lfe" | "LowFrequencyEffects" | "LowFrequencyEffects2" => {
            return RouteGains {
                buses: [0.0; vbap::MAX_BUS_COUNT],
                lfe: 1.0,
            };
        }
        "FrontLeft" | "L" | "Left" => ("FrontLeft", static_bed_position(30.0, 0.0)),
        "FrontRight" | "R" | "Right" => ("FrontRight", static_bed_position(-30.0, 0.0)),
        "Center" | "C" => ("Center", static_bed_position(0.0, 0.0)),
        "SurroundLeft" | "Ls" | "Lsc" | "Lsd" => ("SurroundLeft", static_bed_position(100.0, 0.0)),
        "SurroundRight" | "Rs" | "Rsc" | "Rsd" => {
            ("SurroundRight", static_bed_position(-100.0, 0.0))
        }
        "RearLeft" | "Lb" | "Lrs" | "SurroundLeftRear" | "RearLeftSurround" => {
            ("RearLeft", static_bed_position(140.0, 0.0))
        }
        "RearRight" | "Rb" | "Rrs" | "SurroundRightRear" | "RearRightSurround" => {
            ("RearRight", static_bed_position(-140.0, 0.0))
        }
        "TopFrontLeft" | "Tfl" | "Ltf" | "TopLeft" => {
            ("TopFrontLeft", static_bed_position(45.0, 45.0))
        }
        "TopFrontRight" | "Tfr" | "Rtf" | "TopRight" => {
            ("TopFrontRight", static_bed_position(-45.0, 45.0))
        }
        "TopRearLeft" | "Tbl" | "Ltr" | "Trl" => ("TopRearLeft", static_bed_position(135.0, 45.0)),
        "TopRearRight" | "Tbr" | "Rtr" | "Trr" => {
            ("TopRearRight", static_bed_position(-135.0, 45.0))
        }
        "TopMiddleLeft" | "Tsl" | "TopSideLeft" | "Lts" | "Ltm" | "TopSurroundLeft" => {
            ("TopMiddleLeft", static_bed_position(90.0, 45.0))
        }
        "TopMiddleRight" | "Tsr" | "TopSideRight" | "Rts" | "Rtm" | "TopSurroundRight" => {
            ("TopMiddleRight", static_bed_position(-90.0, 45.0))
        }
        "WideLeft" | "Lw" => ("WideLeft", static_bed_position(60.0, 0.0)),
        "WideRight" | "Rw" => ("WideRight", static_bed_position(-60.0, 0.0)),
        "RearCenter" | "Cb" | "CenterSurround" => ("RearCenter", static_bed_position(180.0, 0.0)),
        "TopCenter" | "Tc" => ("TopCenter", static_bed_position(0.0, 90.0)),
        "TopFrontCenter" | "Tfc" => ("TopFrontCenter", static_bed_position(0.0, 45.0)),
        "UpperFrontLeft" => ("UpperFrontLeft", static_bed_position(30.0, 30.0)),
        "UpperFrontRight" => ("UpperFrontRight", static_bed_position(-30.0, 30.0)),
        "UpperCenter" => ("UpperCenter", static_bed_position(0.0, 30.0)),
        "UpperRearLeft" => ("UpperRearLeft", static_bed_position(110.0, 30.0)),
        "UpperRearRight" => ("UpperRearRight", static_bed_position(-110.0, 30.0)),
        "LowerFrontLeft" => ("LowerFrontLeft", static_bed_position(30.0, -20.0)),
        "LowerFrontRight" => ("LowerFrontRight", static_bed_position(-30.0, -20.0)),
        "LowerCenter" => ("LowerCenter", static_bed_position(0.0, -20.0)),
        "Surround1Left" => ("Surround1Left", static_bed_position(122.0, 0.0)),
        "Surround1Right" => ("Surround1Right", static_bed_position(-122.0, 0.0)),
        "FrontHeightLeft" => ("FrontHeightLeft", static_bed_position(30.0, 25.0)),
        "FrontHeightRight" => ("FrontHeightRight", static_bed_position(-30.0, 25.0)),
        "RearHeightLeft" => ("RearHeightLeft", static_bed_position(150.0, 25.0)),
        "RearHeightRight" => ("RearHeightRight", static_bed_position(-150.0, 25.0)),
        "I_M_L060" => ("I_M_L060", static_bed_position(60.0, 0.0)),
        "I_M_R060" => ("I_M_R060", static_bed_position(-60.0, 0.0)),
        "I_M_000" => ("I_M_000", static_bed_position(0.0, 0.0)),
        "I_M_L135" => ("I_M_L135", static_bed_position(135.0, 0.0)),
        "I_M_R135" => ("I_M_R135", static_bed_position(-135.0, 0.0)),
        "I_M_L030" => ("I_M_L030", static_bed_position(30.0, 0.0)),
        "I_M_R030" => ("I_M_R030", static_bed_position(-30.0, 0.0)),
        "I_M_180" => ("I_M_180", static_bed_position(180.0, 0.0)),
        "I_M_L090" => ("I_M_L090", static_bed_position(90.0, 0.0)),
        "I_M_R090" => ("I_M_R090", static_bed_position(-90.0, 0.0)),
        "I_U_L045" => ("I_U_L045", static_bed_position(45.0, 35.0)),
        "I_U_R045" => ("I_U_R045", static_bed_position(-45.0, 35.0)),
        "I_U_000" => ("I_U_000", static_bed_position(0.0, 35.0)),
        "I_T_000" => ("I_T_000", static_bed_position(0.0, 90.0)),
        "I_U_L135" => ("I_U_L135", static_bed_position(135.0, 35.0)),
        "I_U_R135" => ("I_U_R135", static_bed_position(-135.0, 35.0)),
        "I_U_L090" => ("I_U_L090", static_bed_position(90.0, 35.0)),
        "I_U_R090" => ("I_U_R090", static_bed_position(-90.0, 35.0)),
        "I_U_180" => ("I_U_180", static_bed_position(180.0, 35.0)),
        "I_L_000" => ("I_L_000", static_bed_position(0.0, -15.0)),
        "I_L_L045" => ("I_L_L045", static_bed_position(45.0, -15.0)),
        "I_L_R045" => ("I_L_R045", static_bed_position(-45.0, -15.0)),
        _ => ("Center", static_bed_position(0.0, 0.0)),
    };
    if let Some(authored) = authored {
        if authored
            .iter()
            .zip(position)
            .any(|(a, b)| (*a - b).abs() > 1e-5)
        {
            return RouteGains {
                buses: solver.pan(spatial::head_relative_adm(authored, head), 0.),
                lfe: 0.,
            };
        }
    }
    if let Some(head) = head.and_then(spatial::normalize_quaternion) {
        if head[..3].iter().any(|v| v.abs() > 1e-6) {
            let position = solver
                .speaker_index(name)
                .map(|bus| {
                    let (az, el) = solver.speaker_direction(bus);
                    static_bed_position(az, el)
                })
                .unwrap_or(position);
            return RouteGains {
                buses: solver.pan(spatial::head_relative_adm(position, Some(head)), 0.0),
                lfe: 0.0,
            };
        }
    }
    if let Some(bus) = solver.speaker_index(name) {
        one_hot_route(bus)
    } else {
        // A 7.1.2 bed's middle-height channel spans the same-side overhead pair
        // in .4 layouts. Generic 3D VBAP can leak it into ear-level surrounds.
        let overhead_pair = match name {
            "TopMiddleLeft" => Some(["TopFrontLeft", "TopRearLeft"]),
            "TopMiddleRight" => Some(["TopFrontRight", "TopRearRight"]),
            _ => None,
        };
        if let Some([front, rear]) = overhead_pair {
            if let (Some(front), Some(rear)) =
                (solver.speaker_index(front), solver.speaker_index(rear))
            {
                let mut route = RouteGains {
                    buses: [0.0; vbap::MAX_BUS_COUNT],
                    lfe: 0.0,
                };
                route.buses[front] = std::f32::consts::FRAC_1_SQRT_2;
                route.buses[rear] = std::f32::consts::FRAC_1_SQRT_2;
                return route;
            }
        }
        RouteGains {
            buses: solver.pan(position, 0.0),
            lfe: 0.0,
        }
    }
}

pub fn spawn_render_worker(
    engine: impl Into<Box<Engine>>,
    commands: Arc<render_command::RenderCommandQueue>,
    fifo: Arc<stereo_fifo::StereoFifo>,
    telemetry: Arc<RuntimeTelemetry>,
) {
    // GCD/Expo callers have a ~512 KiB stack. Capturing Engine by value made
    // thread creation materialize several ~68 KiB moves on that caller (203 KiB
    // in the crashing arm64 release), on top of the factory's own frames.
    // Convert before building the closure: the worker owns only a heap pointer.
    let mut engine = engine.into();
    thread::Builder::new()
        .name("sda-native-render".into())
        .spawn(move || {
            let _realtime = realtime::ProAudio::enter();
            #[cfg(target_os="android")] spectral_accelerator::cooperation::new_render_session();
            let mut block = vec![0.0_f32; convolution::DEFAULT_PARTITION * 2];
            let mut observed_epoch = 0_u64;
            let mut mirror_epoch = 0_u64;
            let mut pending_mirror_seed: Option<(usize, Vec<f32>)> = None;
            let mut pending_fifo_flush = None;
            loop {
                if telemetry.shutdown_requested.load(Ordering::Acquire) {
                    return;
                }
                for _ in 0..16 {
                    let Some(command) = commands.pop() else {
                        break;
                    };
                    if !protocol::apply_render_command(&mut engine, command, &fifo, &telemetry) {
                        return;
                    }
                }
                if let Some(seed) = remote_audio::prepare_mirror_with_seed(
                    &mut mirror_epoch,
                    engine.render_epoch != observed_epoch,
                    engine.sample_pos,
                    &fifo,
                ) {
                    pending_mirror_seed = Some(seed);
                }
                if engine.render_epoch != observed_epoch {
                    remote_sync::hold();
                    engine.clear_object_activity(engine.sample_pos);
                    telemetry.clear_object_activity();
                    pending_fifo_flush = Some(fifo.clear_from_producer());
                    telemetry
                        .callback_output_enabled
                        .store(false, Ordering::Release);
                    telemetry
                        .callback_consumed_sample_pos
                        .store(engine.sample_pos.max(engine.seek_discard_before), Ordering::Release);
                    observed_epoch = engine.render_epoch;
                }
                if pending_fifo_flush.is_some_and(|epoch| !fifo.flush_acknowledged(epoch)) {
                    commands.wait(Duration::from_micros(500));
                    continue;
                }
                pending_fifo_flush = None;
                if !remote_audio::MIRROR_SELECTED.load(Ordering::Acquire) {
                    pending_mirror_seed = None;
                }
                if let Some((epoch, _)) = &pending_mirror_seed {
                    if !remote_audio::mirror_fifo().flush_acknowledged(*epoch) {
                        commands.wait(Duration::from_millis(2));
                        continue;
                    }
                    if let Some((_, seed)) = pending_mirror_seed.take() {
                        remote_audio::publish_mirror(&seed);
                    }
                }
                engine.emit_consumed_object_activity(
                    telemetry
                        .callback_consumed_sample_pos
                        .load(Ordering::Acquire),
                    &telemetry,
                );
                // Do not synthesize missing decoder batches while the output
                // FIFO still contains earlier audio: doing so advances the codec
                // clock and permanently discards the late real samples as stale.
                let mut frames = engine
                    .pcm_coverage
                    .available(engine.sample_pos, convolution::DEFAULT_PARTITION);
                // Clamp to the FIFO's free space: render_into advances the
                // codec clock and discard_before drops the consumed coverage,
                // so a partial push (render size > free space) would
                // permanently lose the tail. Mobile feeding fills coverage in
                // large bursts and regularly hit this.
                frames = frames.min(fifo.available_write());
                let synchronized = remote_sync::ENABLED.load(Ordering::Acquire);
                // Dense ADM runs close to the CPU deadline. A larger rendered
                // reserve absorbs scheduler/remote-video bursts without changing
                // source clocks, filters or the DAC-driven presentation clock.
                let buffer_scale = realtime::render_buffer_scale(synchronized, realtime::dense_object_scene(engine.sources.len(),engine.sources.values().filter(|source|source.kind==SourceKind::Object).count()));
                // Keep decoded PCM ahead, but do not bake old head orientation
                // into more than a short reserve of final KU100 stereo audio.
                let (local_target, mut start_frames) = realtime::render_reserve(
                    cfg!(target_os = "ios"), engine.head_pose.is_some(), synchronized,
                    (STEREO_FIFO_TARGET_FRAMES * buffer_scale, STEREO_FIFO_START_FRAMES * buffer_scale));
                let target = if synchronized {
                    remote_sync::buffer_frames()
                } else {
                    local_target
                };
                if fifo.available_read() >= target - 512
                    || fifo.available_write() < convolution::DEFAULT_PARTITION
                    || !engine.output_active
                    || engine.paused
                    || frames == 0
                {
                    static DIAG_TICK: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);
                    let tick = DIAG_TICK.fetch_add(1, Ordering::Relaxed);
                    if tick % 200 == 0 {
                        #[cfg(target_os = "android")]
                        {
                            unsafe extern "C" {
                                fn __android_log_write(prio: i32, tag: *const u8, text: *const u8) -> i32;
                            }
                            let msg = format!(
                                "gate blocked: read={} write={} active={} paused={} frames={frames} sample_pos={} coverage_total={} cmdq={}",
                                fifo.available_read(),
                                fifo.available_write(),
                                engine.output_active,
                                engine.paused,
                                engine.sample_pos,
                                engine.pcm_coverage.available(0, 48000),
                                commands.pending_len_for_debug(),
                            );
                            let mut text = msg.as_bytes().to_vec();
                            text.push(0);
                            let tag = b"SdaGate ".to_vec();
                            unsafe {
                                __android_log_write(4, tag.as_ptr(), text.as_ptr());
                            }
                        }
                        #[cfg(not(target_os = "android"))]
                        eprintln!(
                            "gate blocked: read={} write={} active={} paused={} frames={frames} sample_pos={} coverage_total={} cmdq={}",
                            fifo.available_read(),
                            fifo.available_write(),
                            engine.output_active,
                            engine.paused,
                            engine.sample_pos,
                            engine.pcm_coverage.available(0, 48000),
                            commands.pending_len_for_debug(),
                        );
                    }
                    // A 500 us idle sleep let a burst of control commands keep
                    // re-waking the loop without crossing the render gate, so
                    // the FIFO drained by hundreds of ms before rendering
                    // resumed. Wake at most every 5 ms while idling: still
                    // cheap, but the watermark is re-evaluated in time.
                    commands.wait(Duration::from_millis(5));
                    continue;
                }
                let started = Instant::now();
                let block_start=engine.sample_pos;
                engine.render_into(&mut block[..frames * 2], 2);
                engine.pcm_coverage.discard_before(engine.sample_pos);
                let skip=engine.seek_discard_before.saturating_sub(block_start).min(frames as u64) as usize;
                let audible=&block[skip*2..frames*2];
                let published=commands.publish_transport(engine.transport_epoch,||{
                    if fifo.push(audible)!=frames-skip{return false;}
                    if engine.seek_low_latency {start_frames=start_frames.min(2048);}
                    if fifo.available_read()>=start_frames || (fifo.available_read()>0
                        && engine.pcm_coverage.available(engine.sample_pos,1)==0) {
                        telemetry.callback_output_enabled.store(true,Ordering::Release);
                        engine.seek_low_latency=false;
                    }
                    true
                }).unwrap_or(false);
                if !published {commands.wait(Duration::from_millis(2));continue;}
                remote_audio::publish_mirror(audible);
                telemetry.render_block_count.fetch_add(1,Ordering::Relaxed);
                telemetry.publish_rendering_state(&engine);
                #[cfg(target_os="android")]
                spectral_accelerator::cooperation::observe(frames,engine.output_sample_rate as usize,fifo.available_read(),started.elapsed().as_nanos().min(u64::MAX as u128) as u64);
                let elapsed = started.elapsed().as_micros() as u64;
                telemetry
                    .render_block_total_micros
                    .fetch_add(elapsed, Ordering::Relaxed);
                if RuntimeTelemetry::record_max(&telemetry.render_block_max_micros, elapsed) {
                    telemetry.record_worst_render_stages(engine.last_render_stages);
                }
            }
        })
        .expect("cannot start native render worker");
}

pub fn record_callback(
    telemetry: &RuntimeTelemetry,
    started: Instant,
    requested: usize,
    popped: usize,
    output_enabled: bool,
) {
    let _perf = performance::span("output.callback", "stereo", popped as u64);
    performance::finish(
        Some(started),
        "output.callback_work",
        "stereo",
        popped as u64,
    );
    telemetry.callback_count.fetch_add(1, Ordering::Relaxed);
    if output_enabled && popped > 0 {
        telemetry
            .callback_consumed_sample_pos
            .fetch_add(popped as u64, Ordering::Release);
    }
    performance::callback(
        telemetry
            .callback_consumed_sample_pos
            .load(Ordering::Acquire),
    );
    if output_enabled {
        if requested > popped {
            performance::sample(
                "output.underrun_frames",
                "stereo",
                0.0,
                (requested - popped) as u64,
            );
        }
        telemetry
            .callback_fifo_underrun_frames
            .fetch_add((requested - popped) as u64, Ordering::Relaxed);
    }
    RuntimeTelemetry::record_max(
        &telemetry.callback_max_micros,
        started.elapsed().as_micros() as u64,
    );
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn plain_mode_bypasses_hrtf_eq_and_preserves_the_stereo_pcm() {
        let mut engine = calibrated_engine();
        engine.set_spatial_enhancement(true).unwrap();
        assert_eq!(engine.spatial_layer.rear_db, 0.0);
        assert_eq!(
            engine.spatial_preamp.target_db(),
            spatial_layer::MAIN_GAIN_DB
        );
        engine.set_binaural_enabled(false);
        engine.binaural_eq = StereoEq::new(48_000, [-12.0; 3], true).unwrap();
        engine.paused = false;
        let frames = 8192;
        for (id, label, level) in [
            ("bed:0", "FrontLeft", 0.01_f32),
            ("bed:1", "FrontRight", -0.02_f32),
        ] {
            let mut source = Source {
                kind: SourceKind::Bed,
                bed_label: Some(label.into()),
                gain: 1.0,
                target_gain: 1.0,
                availability: 1.0,
                availability_target: 1.0,
                ..Source::default()
            };
            Engine::set_source_route(&mut source, bed_route(label, &engine.vbap), 0);
            source.samples.write(0, 0, &vec![level; frames]);
            engine.sources.insert(id.into(), source);
        }
        let mut output = vec![0.0; frames * 2];
        engine.render_into(&mut output, 2);
        assert!(
            engine.active_hrtf_set.is_some(),
            "the reversible HRTF graph stays available"
        );
        assert_eq!(engine.sample_pos, frames as u64);
        for frame in output.chunks_exact(2).skip(4096).take(1024) {
            assert!((frame[0] - 0.01).abs() < 1e-6, "left {}", frame[0]);
            assert!((frame[1] + 0.02).abs() < 1e-6, "right {}", frame[1]);
        }
    }

    #[test]
    fn object_switch_controls_both_paths_and_the_compatibility_gate() {
        let mut engine = calibrated_engine();
        let clock = engine.sample_pos;
        let paused = engine.paused;
        engine.set_object_rendering(false).unwrap();
        assert!(
            !engine.direct_objects
                && !engine.directional_hrtf_requested
                && engine.bed_compatibility
        );
        engine.set_object_rendering(true).unwrap();
        assert!(
            engine.direct_objects && engine.directional_hrtf_requested && !engine.bed_compatibility
        );
        assert_eq!(engine.sample_pos, clock);
        assert_eq!(engine.paused, paused);
    }

    #[test]
    fn compatibility_bed_rebinds_at_the_codec_boundary() {
        let mut engine = calibrated_engine();
        engine.paused = false;
        let fifo = stereo_fifo::StereoFifo::new(STEREO_FIFO_CAPACITY_FRAMES);
        let telemetry = RuntimeTelemetry::default();
        protocol::apply_render_command(
            &mut engine,
            render_command::RenderCommand::Command(Command::AddSource {
                id: "bed:0".into(),
                at: Some(0),
                bed_label: Some("LFE".into()),
            }),
            &fifo,
            &telemetry,
        );
        protocol::apply_render_command(
            &mut engine,
            render_command::RenderCommand::Command(Command::AddSource {
                id: "bed:0".into(),
                at: Some(512),
                bed_label: Some("FrontLeft".into()),
            }),
            &fifo,
            &telemetry,
        );
        assert_eq!(engine.sources["bed:0"].bed_label.as_deref(), Some("LFE"));
        engine.render_into(&mut vec![0.0; 1024], 2);
        assert_eq!(engine.sources["bed:0"].bed_label.as_deref(), Some("LFE"));
        engine.render_into(&mut [0.0; 2], 2);
        assert_eq!(
            engine.sources["bed:0"].bed_label.as_deref(),
            Some("FrontLeft")
        );
    }

    #[test]
    fn compatibility_mode_prevents_the_dense_adm_automatic_override() {
        let mut engine = Engine::new(48_000, 2);
        engine.program_codec = Some("adm".into());
        for id in 0..HIGH_DENSITY_ADM_OBJECTS {
            engine.sources.insert(
                format!("obj:{id}"),
                Source {
                    kind: SourceKind::Object,
                    ..Source::default()
                },
            );
        }
        engine.refresh_directional_hrtf();
        assert!(engine.directional_hrtf);
        engine.set_object_rendering(false).unwrap();
        assert!(!engine.directional_hrtf);
        assert!(engine.bed_compatibility);
    }

    /// The exact MobileEngine command sequence (unpause -> setLayout ->
    /// addSource -> PcmFrame frames) must render audible output. Two earlier
    /// silences are fixed and regression-guarded here: the AddSource activity
    /// deadlock (200 ms grace window) and convolver lookahead swallowing
    /// short buffers (this test renders 24000 frames; a 1536-frame probe
    /// stays inside the delay line and is legitimately silent).
    #[test]
    fn scratch_mobile_command_sequence() {
        let hrtf_path = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../web/public/hrtf/hrtf-set.json");
        let mut engine = Engine::new(48000, 2);
        engine
            .replace_hrtf(
                crate::hrtf::NativeHrtfSet::load_calibrated(&hrtf_path).unwrap(),
                0.0,
            )
            .unwrap();
        engine.set_output_active(true);
        let fifo = Arc::new(stereo_fifo::StereoFifo::new(STEREO_FIFO_CAPACITY_FRAMES));
        let telemetry = Arc::new(RuntimeTelemetry::default());

        // Exact MobileEngine sequence: unpause, declare source, push frames.
        let r1 = protocol::apply_render_command(
            &mut engine,
            render_command::RenderCommand::Command(Command::Pause { paused: false }),
            &fifo,
            &telemetry,
        );
        let _ = protocol::apply_render_command(
            &mut engine,
            render_command::RenderCommand::Command(Command::SetLayout {
                layout: "7.1.4".into(),
            }),
            &fifo,
            &telemetry,
        );
        let pcm: Vec<f32> = (0..24000)
            .map(|i| (i as f32 * 0.043).sin() * 0.05)
            .collect();
        let r2 = protocol::apply_render_command(
            &mut engine,
            render_command::RenderCommand::Command(Command::AddSource {
                id: "obj:10".into(),
                at: None,
                bed_label: None,
            }),
            &fifo,
            &telemetry,
        );
        let r3 = protocol::apply_render_command(
            &mut engine,
            render_command::RenderCommand::PcmFrame {
                start: 0,
                entries: vec![("obj:10".into(), pcm)],
                events: vec![NativeObjectEvent::from_decoder_contract(
                    10,
                    0,
                    true,
                    [0.0, 1.0, 0.0],
                    0.0,
                    [0.0; 3],
                    None,
                    false,
                    128,
                )],
            },
            &fifo,
            &telemetry,
        );
        let available = engine
            .pcm_coverage
            .available(0, convolution::DEFAULT_PARTITION);
        assert!(r1 && r2 && r3, "worker alive: {r1} {r2} {r3}");
        assert!(available > 0, "coverage: {available}");
        engine.set_direct_objects(true).unwrap();
        engine.direct_mix = 1.0;
        {
            let s = engine.sources.get_mut("obj:10").unwrap();
            s.position = [0.0, 1.0, 0.0];
            s.availability = 1.0;
            s.availability_target = 1.0;
            s.availability_ramp_remaining = 0;
            s.activity_until = u64::MAX / 2;
        }
        engine.route_source_now("obj:10", 0).unwrap();

        let mut block = vec![0.0; 24000 * 2];
        engine.render_into(&mut block, 2);
        let peak = block.iter().fold(0.0f32, |m, v| m.max(v.abs()));
        assert!(peak > 0.0, "render silent, peak={peak}");
        // Spectral purity: the input is a 328.5 Hz sine (0.043 rad/sample at
        // 48 kHz). The rendered left channel must concentrate its energy
        // there - broadband energy of the same order means the render path
        // distorts (the "electric buzz" symptom reported on device).
        let goertzel = |samples: &[f32], freq: f64| -> f64 {
            let w = 2.0 * std::f64::consts::PI * freq / 48000.0;
            let coeff = 2.0 * w.cos();
            let (mut s1, mut s2) = (0.0f64, 0.0f64);
            for &x in samples {
                let s0 = x as f64 + coeff * s1 - s2;
                s2 = s1;
                s1 = s0;
            }
            (s1 * s1 + s2 * s2 - coeff * s1 * s2).sqrt() / samples.len() as f64
        };
        let left: Vec<f32> = block.chunks_exact(2).map(|f| f[0]).collect();
        let e_signal = goertzel(&left[4000..], 328.5);
        let e_off1 = goertzel(&left[4000..], 1000.0);
        let e_off2 = goertzel(&left[4000..], 5000.0);
        println!(
            "SPECTRAL signal(328Hz)={e_signal:.6} off1(1kHz)={e_off1:.6} off2(5kHz)={e_off2:.6}"
        );
        assert!(
            e_signal > e_off1 * 20.0 && e_signal > e_off2 * 20.0,
            "render output is not spectrally pure: signal={e_signal} off1={e_off1} off2={e_off2}"
        );
    }

    /// T1.7 acceptance: the render worker drains engine PCM through the FIFO
    /// into an AudioOutput implementation (WAV dump) without any platform
    /// audio stack.
    #[test]
    fn render_worker_drains_engine_into_audio_output() {
        let hrtf_path = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../web/public/hrtf/hrtf-set.json");
        let mut engine = Engine::new(48000, 2);
        engine
            .replace_hrtf(
                crate::hrtf::NativeHrtfSet::load_calibrated(&hrtf_path).unwrap(),
                0.0,
            )
            .unwrap();
        engine.paused = false;
        engine.output_active = true;
        engine.set_direct_objects(true).unwrap();
        engine.direct_mix = 1.0;

        let pcm: Vec<f32> = (0..24000)
            .map(|i| (i as f32 * 0.043).sin() * 0.05)
            .collect();
        let mut source = Source {
            kind: SourceKind::Object,
            bed_label: None,
            position: [0.0, 1.0, 0.0],
            gain: 1.0,
            target_gain: 1.0,
            availability: 1.0,
            availability_target: 1.0,
            ..Default::default()
        };
        source.samples.write(0, 0, &pcm);
        engine.sources.insert("obj:1".into(), source);
        engine.route_source_now("obj:1", 0).unwrap();
        engine.pcm_coverage.insert(0, pcm.len() as u64);

        let commands = Arc::new(render_command::RenderCommandQueue::new(256));
        let fifo = Arc::new(stereo_fifo::StereoFifo::new(STEREO_FIFO_CAPACITY_FRAMES));
        let telemetry = Arc::new(RuntimeTelemetry::default());
        spawn_render_worker(engine, commands.clone(), fifo.clone(), telemetry.clone());

        let dump_path = std::env::temp_dir().join(format!(
            "sda-worker-dump-{}-{}.wav",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_millis()
        ));
        let sink = Arc::new(WavDumpOutput::new(&dump_path, 48000));
        let sink_thread = {
            let sink = sink.clone();
            let fifo = fifo.clone();
            let telemetry = telemetry.clone();
            let commands = commands.clone();
            std::thread::spawn(move || AudioOutput::run(sink, fifo, telemetry, commands))
        };

        // The sink self-terminates after the FIFO goes idle post-render.
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(20);
        while !dump_path.exists() && std::time::Instant::now() < deadline {
            std::thread::sleep(std::time::Duration::from_millis(50));
        }
        // Stop the render worker.
        let _ = commands.push(render_command::RenderCommand::Command(Command::Shutdown));
        sink_thread.join().unwrap();

        let wav = std::fs::read(&dump_path).expect("WAV dump written");
        assert!(
            wav.len() > 44 + 4800,
            "expected at least 1200 frames, got {}",
            wav.len()
        );
        let rms = {
            let sum: f64 = wav[44..]
                .chunks_exact(2)
                .map(|s| {
                    let v = i16::from_le_bytes([s[0], s[1]]) as f64 / 32768.0;
                    v * v
                })
                .sum();
            (sum / ((wav.len() - 44) / 2) as f64).sqrt()
        };
        assert!(rms > 0.01, "rendered audio must be non-silent, rms={rms}");
        let _ = std::fs::remove_file(&dump_path);
    }

    #[test]
    fn mpegh_balance_preserves_level_changes_inside_a_song() {
        let mut e = calibrated_engine();
        e.set_layout(vbap::LayoutId::Stereo2_0).unwrap();
        e.stereo_mode = StereoMode::Original;
        e.set_program_codec("mpegh".into());
        e.program_enabled = true;
        e.apple_loudness = true;
        e.set_program_target(1., true);
        e.paused = false;
        let section = 12288;
        for (ear, label) in ["FrontLeft", "FrontRight"].iter().enumerate() {
            let mut source = Source {
                kind: SourceKind::Bed,
                bed_label: Some((*label).into()),
                gain: 1.,
                target_gain: 1.,
                availability: 1.,
                availability_target: 1.,
                ..Default::default()
            };
            Engine::set_source_route(&mut source, bed_route(label, &e.vbap), 0);
            let pcm: Vec<_> = (0..section * 3)
                .map(|i| {
                    let amplitude = if i / section == 1 { 0.2 } else { 0.04 };
                    amplitude
                        * (1. - ear as f32 * 0.3)
                        * (i as f64 * 2000. * std::f64::consts::PI / 48000.).sin() as f32
                })
                .collect();
            source.samples.write(0, 0, &pcm);
            e.sources.insert((*label).into(), source);
        }
        let mut output = vec![0.; section * 3 * 2];
        e.render_into(&mut output, 2);
        let energy = |part: usize| {
            output[(part * section + 8192) * 2..(part * section + 10240) * 2]
                .iter()
                .map(|v| f64::from(*v).powi(2))
                .sum::<f64>()
        };
        let quiet = energy(0);
        assert!(quiet > 0.1);
        let contrast = (energy(1) / quiet).sqrt();
        let recovered = (energy(2) / quiet).sqrt();
        assert!(
            (contrast - 5.).abs() < 0.01,
            "track dynamics changed: {contrast}"
        );
        assert!(
            (recovered - 1.).abs() < 0.002,
            "returning quiet passage was ducked: {recovered}"
        );
    }

    fn calibrated_engine() -> Engine {
        let root = std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("../web/public/hrtf/hrtf-set.json");
        let mut engine = Engine::new(48_000, 2);
        engine.active_hrtf_set = Some(hrtf::NativeHrtfSet::load_calibrated(&root).unwrap());
        engine.rebuild_bus_renderer().unwrap();
        engine.output_active = true;
        engine
    }

    #[test]
    fn directional_hrtf_preference_applies_to_360ra_codecs() {
        let mut engine = Engine::new(48_000, 2);
        engine.set_directional_hrtf(true);
        assert!(engine.directional_hrtf);
        assert!(engine.directional_hrtf_requested);

        engine.set_program_codec("mpegh".into());
        assert!(
            engine.directional_hrtf,
            "360RA must honor the continuous HRTF preference"
        );
        assert!(
            engine.directional_hrtf_requested,
            "the user preference must be retained"
        );

        engine.set_program_codec("eac3".into());
        assert!(
            engine.directional_hrtf,
            "Dolby content must restore the requested path"
        );

        engine.set_directional_hrtf(false);
        engine.set_program_codec("iamf".into());
        assert!(!engine.directional_hrtf);
        assert!(!engine.directional_hrtf_requested);
    }

    #[test]
    fn dense_adm_uses_shared_room_directional_capacity_path() {
        let mut engine = Engine::new(48_000, 2);
        engine.set_program_codec("adm".into());
        for id in 0..HIGH_DENSITY_ADM_OBJECTS {
            engine.sources.insert(
                format!("obj:{id}"),
                Source {
                    kind: SourceKind::Object,
                    object_id: Some(id as u32),
                    ..Source::default()
                },
            );
        }
        engine.refresh_directional_hrtf();
        assert!(engine.directional_hrtf);
        assert!(!engine.directional_hrtf_requested);

        engine.set_program_codec("pcm".into());
        assert!(!engine.directional_hrtf, "capacity policy is ADM-only");
    }

    #[test]
    fn mpegh_object_pcm_uses_continuous_hrtf_on_360ra_layout() {
        let mut engine = calibrated_engine();
        engine.set_layout(vbap::LayoutId::Sony360Ra13).unwrap();
        engine.set_program_codec("mpegh".into());
        engine.set_directional_hrtf(true);
        engine.paused = false;
        let frames = convolution::DEFAULT_PARTITION * 4;
        let samples: Vec<_> = (0..frames)
            .map(|index| (index as f32 * 0.17).sin() * 0.01)
            .collect();
        let mut source = Source {
            kind: SourceKind::Object,
            object_id: Some(20),
            position: [0.7, -0.7, 0.25],
            gain: 1.0,
            target_gain: 1.0,
            availability: 1.0,
            availability_target: 1.0,
            ..Source::default()
        };
        source.samples.write(0, 0, &samples);
        engine.sources.insert("obj:20".into(), source);
        engine.route_source_now("obj:20", 0).unwrap();
        let mut output = vec![0.0; frames * 2];
        engine.render_into(&mut output, 2);
        let source = &engine.sources["obj:20"];
        assert!(source.continuous_active && source.continuous.is_some());
        assert!(source.direct.is_none());
        assert!(output.iter().all(|sample| sample.is_finite()));
        assert!(output.iter().any(|sample| sample.abs() > 1e-6));
    }

    #[test]
    fn sky_objects_use_exact_direction_above_every_dolby_layout_ceiling() {
        let mut source = Source {
            kind: SourceKind::Object,
            position: [0.0, 0.5, 1.0],
            ..Source::default()
        };
        for layout in [
            vbap::LayoutId::Dolby5_1_2,
            vbap::LayoutId::Dolby5_1_4,
            vbap::LayoutId::Dolby7_1_2,
            vbap::LayoutId::Dolby7_1_4,
            vbap::LayoutId::Dolby9_1_2,
            vbap::LayoutId::Dolby9_1_4,
            vbap::LayoutId::Dolby9_1_6,
            vbap::LayoutId::Dolby11_1_8,
        ] {
            let ceiling = vbap::VbapSolver::with_layout(layout).highest_elevation();
            assert_eq!(ceiling, 45.0, "{} ceiling", layout.as_str());
            assert!(
                Engine::object_requires_sky_hrtf(&source, ceiling),
                "{} must preserve a sky object",
                layout.as_str()
            );
        }

        source.position = [0.0, 1.0, 1.0];
        assert!(!Engine::object_requires_sky_hrtf(&source, 45.0));
        source.horizontal_only = true;
        source.position = [0.0, 0.5, 1.0];
        assert!(!Engine::object_requires_sky_hrtf(&source, 45.0));

        source.horizontal_only = false;
        source.position = [0.0, 0.0, 1.0];
        let itu_ceiling =
            vbap::VbapSolver::with_layout(vbap::LayoutId::Itu22_2).highest_elevation();
        assert_eq!(itu_ceiling, 90.0);
        assert!(!Engine::object_requires_sky_hrtf(&source, itu_ceiling));
    }

    #[test]
    fn automatic_sky_mode_is_limited_to_dolby_object_codecs() {
        assert!(Engine::is_dolby_object_codec(Some("eac3")));
        assert!(Engine::is_dolby_object_codec(Some("truehd")));
        assert!(Engine::is_dolby_object_codec(Some("ac4")));
        assert!(!Engine::is_dolby_object_codec(Some("mpegh")));
        assert!(!Engine::is_dolby_object_codec(Some("iamf")));
        assert!(!Engine::is_dolby_object_codec(None));
    }

    #[test]
    fn only_sounding_emitters_cast_explicit_legacy_occlusion_and_binaural_off_bypasses_it() {
        let source = |position, pcm: Vec<f32>| {
            let mut source = Source {
                kind: SourceKind::Object,
                position,
                gain: 1.0,
                target_gain: 1.0,
                availability: 1.0,
                availability_target: 1.0,
                ..Source::default()
            };
            source.samples.write(0, 0, &pcm);
            source
        };
        let mut engine = Engine::new(48_000, 2);
        engine.source_occlusion_enabled = true; // Explicit legacy artistic scene.
        // The nearer silent placeholder has the same bearing as the audible
        // far object. Before the activity gate it incorrectly shaded the far
        // object's left ear, making a mono stem appear right-biased.
        let mut far = source([1.0, 0.0, 0.0], vec![0.1; convolution::DEFAULT_PARTITION]);
        far.object_id = Some(1);
        let mut silent_near = source([0.25, 0.0, 0.0], vec![0.0; convolution::DEFAULT_PARTITION]);
        silent_near.object_id = Some(2);
        engine.sources.insert("far".into(), far);
        engine.sources.insert("silent-near".into(), silent_near);
        engine.update_occlusion(None);
        assert_eq!(engine.sources["far"].occlusion_targets, [1.0; 2]);

        engine
            .sources
            .get_mut("silent-near")
            .unwrap()
            .samples
            .write(0, 0, &[0.1; convolution::DEFAULT_PARTITION]);
        engine.update_occlusion(None);
        let openness = engine.sources["far"].occlusion_targets;
        assert!(
            openness[0] < 1.0 && openness[1] == 1.0,
            "active front emitter must shade the far ear: {openness:?}"
        );
        engine.set_binaural_enabled(false);
        engine.update_occlusion(None);
        assert!(
            engine
                .sources
                .values()
                .all(|source| source.occlusion_targets == [1.0; 2])
        );
        engine.set_binaural_enabled(true);
        engine.update_occlusion(None);
        assert_eq!(engine.sources["far"].occlusion_targets, openness);
        engine.sources.get_mut("silent-near").unwrap().muted = true;
        engine.update_occlusion(None);
        assert_eq!(engine.sources["far"].occlusion_targets, [1.0; 2]);
    }

    #[test]
    fn object_occlusion_resets_stale_shadows_including_inactive_sources() {
        let source = |position, pcm: Vec<f32>| {
            let mut source = Source {
                kind: SourceKind::Object,
                position,
                gain: 1.0,
                target_gain: 1.0,
                availability: 1.0,
                availability_target: 1.0,
                ..Source::default()
            };
            source.samples.write(0, 0, &pcm);
            source
        };
        let mut engine = Engine::new(48_000, 2);
        engine.source_occlusion_enabled = true; // Exercise the opt-in legacy path.
        let block = convolution::DEFAULT_PARTITION;
        let mut far = source([0.0, 1.0, 0.0], vec![0.1; block]);
        far.object_id = Some(10);
        let mut near = source([0.0, 0.25, 0.0], vec![0.1; block]);
        near.object_id = Some(11);
        // Inactive declarations sort before the audible objects. The old
        // ordinal writeback therefore assigned the far source the near
        // source's (open) result instead of its own shadowed result.
        for index in 0..8 {
            let mut placeholder = source([0.0, 0.25, 0.0], vec![0.0; block]);
            placeholder.object_id = Some(100 + index);
            engine
                .sources
                .insert(format!("a-silent-placeholder-{index}"), placeholder);
        }
        for source in engine.sources.values_mut() {
            source.occlusion_targets = [0.2, 0.4];
            source.suspended = true;
        }
        far.occlusion_targets = [0.5; 2];
        engine.sources.insert("middle-far-harmony".into(), far);
        engine.sources.insert("middle-near-vocal".into(), near);
        engine.update_occlusion(None);
        assert_eq!(
            engine.sources["middle-near-vocal"].occlusion_targets,
            [1.0; 2]
        );
        let openness = engine.sources["middle-far-harmony"].occlusion_targets;
        assert!(
            openness[0] < 1.0 && openness[0] == openness[1],
            "front harmony must be shaded equally in both ears: {openness:?}"
        );
        assert!(
            engine
                .sources
                .iter()
                .filter(|(id, _)| id.starts_with("a-silent"))
                .all(|(_, source)| source.occlusion_targets == [1.0; 2])
        );
    }

    #[test]
    fn source_occlusion_handles_dense_scenes_and_mirrors_without_an_ear_bias() {
        let block = convolution::DEFAULT_PARTITION;
        let mut engine = Engine::new(48000, 2);
        engine.source_occlusion_enabled = true;
        for id in 0..108_u32 {
            let mut source = Source {
                kind: SourceKind::Object,
                object_id: Some(id),
                position: [0.0, -1.0, 0.0],
                gain: 1.0,
                target_gain: 1.0,
                availability: 1.0,
                availability_target: 1.0,
                ..Source::default()
            };
            source.samples.write(0, 0, &vec![0.01; block]);
            engine.sources.insert(format!("obj:{id}"), source);
        }
        for sign in [-1.0, 1.0] {
            engine.sources.get_mut("obj:106").unwrap().position = [sign, 0.0, 0.0];
            engine.sources.get_mut("obj:107").unwrap().position = [sign * 0.25, 0.0, 0.0];
            engine.update_occlusion(None);
            let open = engine.sources["obj:106"].occlusion_targets;
            let far = if sign < 0.0 { 1 } else { 0 };
            assert!(open[far] < 0.99);
            assert_eq!(open[1 - far], 1.0);
            assert_eq!(engine.sources["obj:107"].occlusion_targets, [1.0; 2]);
        }
        engine.source_occlusion_enabled = false;
        engine.update_occlusion(None);
        assert!(
            engine
                .sources
                .values()
                .all(|s| s.occlusion_targets == [1.0; 2])
        );
        engine
            .configure_authored_processing(Default::default())
            .unwrap();
        assert!(
            engine.source_occlusion_enabled,
            "ordinary playback restores the established default"
        );
    }

    #[test]
    fn automatic_physical_near_field_does_not_need_the_legacy_manual_switch() {
        let mut engine = calibrated_engine();
        engine.set_directional_hrtf(true);
        engine.paused = false;
        assert!(!engine.near_field.enabled);
        let mut source = Source {
            kind: SourceKind::Object,
            object_id: Some(9),
            position: [0.7, 0.7, 0.0],
            distance_m: Some(0.25),
            gain: 1.0,
            target_gain: 1.0,
            availability: 1.0,
            availability_target: 1.0,
            ..Source::default()
        };
        source.samples.write(0, 0, &vec![0.01; 8192]);
        engine.sources.insert("obj:9".into(), source);
        engine.route_source_now("obj:9", 0).unwrap();
        engine.render_into(&mut vec![0.0; 8192], 2);
        assert!(
            engine.sources["obj:9"]
                .near_target
                .iter()
                .any(|v| (*v - 1.0).abs() > 0.05)
        );
        engine.set_binaural_enabled(false);
        engine.render_into(&mut vec![0.0; 4096], 2);
        assert_eq!(
            engine.binaural_mix, 0.0,
            "head off removes all HRTF/proximity output"
        );
        assert_eq!(engine.sources["obj:9"].occlusion_targets, [1.0; 2]);
        engine.set_binaural_enabled(true);
        engine.render_into(&mut vec![0.0; 4096], 2);
        assert_eq!(engine.binaural_mix, 1.0);
    }

    #[test]
    fn hardware_uses_summed_buses_with_room_disabled_and_retains_direct_preference() {
        let render = |direct: bool, hardware_enabled: bool, gains: &[f32]| {
            let mut engine = calibrated_engine();
            engine.cinema.enabled = false;
            engine.cinema.monitor.enabled = true;
            engine.cinema.monitor.hardware.enabled = hardware_enabled;
            engine.cinema.monitor.hardware.input_db = 0.0;
            engine.cinema.monitor.hardware.rail_v = 1.0;
            engine.rebuild_bus_renderer().unwrap();
            let pcm: Vec<f32> = (0..4096)
                .map(|i| 0.1 * (std::f32::consts::TAU * i as f32 / 48.0).sin())
                .collect();
            for (id, gain) in gains.iter().enumerate() {
                let mut source = Source {
                    kind: SourceKind::Object,
                    gain: 1.0,
                    target_gain: 1.0,
                    availability: 1.0,
                    availability_target: 1.0,
                    ..Source::default()
                };
                source
                    .samples
                    .write(0, 0, &pcm.iter().map(|v| v * gain).collect::<Vec<_>>());
                let key = format!("obj:{id}");
                engine.sources.insert(key.clone(), source);
                engine.route_source_now(&key, 0).unwrap();
            }
            engine.set_direct_objects(direct).unwrap();
            let mut output = vec![0.0; 8192];
            engine.render_into(&mut output, 2);
            assert_eq!(engine.direct_objects, direct);
            if hardware_enabled {
                assert!(engine.sources.values().all(|s| s.direct.is_none()));
            }
            output
        };
        let split = render(true, true, &[2.0, -1.0]);
        let summed = render(false, true, &[1.0]);
        assert!(split.iter().zip(&summed).all(|(a, b)| (a - b).abs() < 1e-6));
        assert!(summed.iter().any(|v| v.abs() > 1e-5));
        let bypass = render(false, false, &[1.0]);
        let energy = |v: &[f32]| v.iter().map(|x| x * x).sum::<f32>();
        assert!(energy(&summed) < energy(&bypass) * 0.5);
    }

    #[test]
    fn sdaheadphone_monitor_matches_desktop_pcm_and_restores_manual_controls() {
        let run = |portable: bool, hardware: bool, enabled: bool| {
            let mut e = calibrated_engine();
            let mut m = monitor::Settings::default();
            m.enabled = enabled;
            m.level_db = -6.0;
            m.dim = true;
            m.dim_db = -3.0;
            m.bass_enabled = true;
            m.bass_db = -2.0;
            m.hardware.enabled = hardware;
            m.hardware.input_db = 3.0;
            m.outputs.insert(
                "FrontLeft".into(),
                monitor::Output {
                    trim_db: -2.0,
                    delay_ms: 1.0,
                    invert: true,
                    muted: false,
                },
            );
            m.outputs.insert(
                "FrontRight".into(),
                monitor::Output {
                    trim_db: -3.0,
                    delay_ms: 2.0,
                    invert: false,
                    muted: false,
                },
            );
            if portable {
                let mut d = sda_headphone::blank_document("Native monitor integration").unwrap();
                d.preamp_db = Some(0.0);
                d.monitor = Some(m);
                let p = sda_headphone::decode(&sda_headphone::encode(&d).unwrap()).unwrap();
                let epoch = e.render_epoch;
                e.set_output_profile_bank(output_device::Bank::prepared(&p.prepared, 91))
                    .unwrap();
                assert_eq!(e.render_epoch, epoch);
            } else {
                let mut c = e.cinema.clone();
                c.monitor = m;
                e.configure_room(c, None).unwrap();
            }
            let pcm: Vec<_> = (0..16384)
                .map(|i| 0.00005 * ((i * 37 % 97) as f32 - 48.0))
                .collect();
            let mut source = Source {
                kind: SourceKind::Object,
                gain: 1.0,
                target_gain: 1.0,
                availability: 1.0,
                availability_target: 1.0,
                ..Source::default()
            };
            source.samples.write(0, 0, &pcm);
            e.sources.insert("obj:0".into(), source);
            e.route_source_now("obj:0", 0).unwrap();
            let mut out = vec![0.0; pcm.len() * 2];
            e.render_into(&mut out, 2);
            out
        };
        for hardware in [false, true] {
            let desktop = run(false, hardware, true);
            let imported = run(true, hardware, true);
            let worst = desktop
                .iter()
                .zip(&imported)
                .map(|(a, b)| (a - b).abs())
                .fold(0.0_f32, f32::max);
            assert!(
                worst < 1e-7,
                "monitor import diverged from desktop PCM: {worst}"
            );
            assert!(imported.iter().any(|v| v.abs() > 1e-7));
            let bypass = run(false, hardware, false);
            assert!(
                bypass
                    .iter()
                    .zip(&imported)
                    .any(|(a, b)| (a - b).abs() > 1e-6),
                "saved settings did not affect actual PCM"
            );
        }
        let mut e = calibrated_engine();
        let baseline = e.cinema.monitor.clone();
        let mut d = sda_headphone::blank_document("Restoration").unwrap();
        let mut m = baseline.clone();
        m.enabled = true;
        m.level_db = -12.0;
        d.monitor = Some(m);
        d.preamp_db = Some(0.0);
        let p = sda_headphone::decode(&sda_headphone::encode(&d).unwrap()).unwrap();
        e.set_output_profile_bank(output_device::Bank::prepared(&p.prepared, 101))
            .unwrap();
        assert_eq!(e.cinema.monitor.level_db, -12.0);
        let clock = e.sample_pos;
        let epoch = e.render_epoch;
        e.set_output_profile_bank(output_device::Bank::identity(102))
            .unwrap();
        assert_eq!(e.cinema.monitor, baseline);
        assert_eq!((e.sample_pos, e.render_epoch), (clock, epoch));
        e.set_output_profile_bank(output_device::Bank::prepared(&p.prepared, 103))
            .unwrap();
        let mut manual = e.cinema.clone();
        manual.monitor.level_db = -4.0;
        e.configure_room(manual, None).unwrap();
        assert!(!e.profile_monitor_active);
        e.set_output_profile_bank(output_device::Bank::identity(104))
            .unwrap();
        assert_eq!(e.cinema.monitor.level_db, -4.0);
    }

    #[test]
    fn output_device_profile_preserves_reference_pcm_and_native_output_timing() {
        let render = |profile: Option<output_device::Profile>| {
            let mut engine = calibrated_engine();
            if let Some(profile) = profile {
                engine.set_output_device_profile(profile).unwrap();
            }
            assert_eq!(engine.output_device.current(), profile.unwrap_or_default());
            let pcm: Vec<_> = (0..16384)
                .map(|i| 0.00005 * ((i * 37 % 97) as f32 - 48.0))
                .collect();
            let mut source = Source {
                kind: SourceKind::Object,
                gain: 1.0,
                target_gain: 1.0,
                availability: 1.0,
                availability_target: 1.0,
                ..Source::default()
            };
            source.samples.write(0, 0, &pcm);
            engine.sources.insert("obj:0".into(), source);
            engine.route_source_now("obj:0", 0).unwrap();
            let mut out = vec![0.0; pcm.len() * 2];
            engine.render_into(&mut out, 2);
            assert_eq!(engine.output_dynamics.gain_db(), 0.0);
            assert_eq!(engine.peak_guard.diagnostic_gain(), 1.0);
            out
        };
        let reference = render(None);
        assert_eq!(reference, render(Some(output_device::Profile::Reference)));
        let xm5 = render(Some(output_device::Profile::SonyWh1000Xm5));
        let mut filter = output_device::Processor::new(48000);
        filter
            .set(output_device::Profile::SonyWh1000Xm5, true)
            .unwrap();
        let mut maximum = 0.0_f32;
        for (a, b) in reference.chunks_exact(2).zip(xm5.chunks_exact(2)) {
            let expected = filter.process([a[0], a[1]]);
            for ear in 0..2 {
                maximum = maximum.max((expected[ear] - b[ear]).abs());
            }
        }
        assert!(reference.iter().any(|v| v.abs() > 1e-6));
        assert!(
            maximum < 1e-6,
            "output routing changed the native sample timeline: {maximum}"
        );
    }

    #[test]
    fn headphone_identity_matches_bypass_through_full_output_chain() {
        let render = |identity: bool| {
            let mut engine = calibrated_engine();
            if identity {
                let mut fir = vec![0.0; 8192];
                fir[0] = 1.0;
                engine.headphone = headphone::HeadphoneCompensation::new(&fir, &fir, 1.0).unwrap();
            }
            let pcm: Vec<f32> = (0..16384)
                .map(|i| 0.005 * ((i * 37 % 97) as f32 - 48.0))
                .collect();
            let mut source = Source {
                kind: SourceKind::Object,
                gain: 1.0,
                target_gain: 1.0,
                availability: 1.0,
                availability_target: 1.0,
                ..Source::default()
            };
            source.samples.write(0, 0, &pcm);
            engine.sources.insert("obj:0".into(), source);
            engine.route_source_now("obj:0", 0).unwrap();
            let mut output = vec![0.0; pcm.len() * 2];
            engine.render_into(&mut output, 2);
            output
        };
        let bypass = render(false);
        let identity = render(true);
        assert!(bypass.iter().any(|v| v.abs() > 1e-4));
        let max_error = bypass
            .iter()
            .zip(&identity)
            .map(|(a, b)| (a - b).abs())
            .fold(0.0_f32, f32::max);
        assert!(max_error < 1e-6, "identity output changed by {max_error}");
    }

    #[test]
    #[ignore = "offline performance measurement"]
    fn benchmark_adm_full_engine() {
        let mut engine = calibrated_engine();
        engine.direct_objects = true;
        engine.direct_mix = 1.0;
        for id in 0..118 {
            let mut source = Source {
                kind: if id < 108 {
                    SourceKind::Object
                } else {
                    SourceKind::Bed
                },
                gain: 1.0,
                target_gain: 1.0,
                availability: 1.0,
                availability_target: 1.0,
                ..Source::default()
            };
            if id >= 108 {
                source.bed_label = Some(vbap::speakers(engine.layout)[id - 108].name.into());
            }
            engine.sources.insert(format!("source:{id}"), source);
            engine.route_source_now(&format!("source:{id}"), 0).unwrap();
        }
        engine.set_direct_objects(true).unwrap();
        for moving in [false, true] {
            let mut times = Vec::new();
            let mut checksum = 0.0_f64;
            for block in 0..220 {
                let now = engine.sample_pos;
                for (id, source) in engine.sources.values_mut().enumerate() {
                    let pcm: [f32; convolution::DEFAULT_PARTITION] = std::array::from_fn(|i| {
                        ((now as usize + i + id) as f32 * 0.13).sin() * 0.001
                    });
                    source.samples.write(now, now, &pcm);
                    if source.kind == SourceKind::Object {
                        let phase =
                            id as f32 * 0.17 + if moving { block as f32 * 0.01 } else { 0.0 };
                        let buses = bus_renderer::route(
                            &engine.vbap,
                            [phase.cos() * 0.7, phase.sin() * 0.7, 0.4],
                            None,
                            0.3,
                        );
                        Engine::set_source_route(source, RouteGains { buses, lfe: 0.0 }, 128);
                    }
                }
                let mut output = [0.0; convolution::DEFAULT_PARTITION * 2];
                let start = Instant::now();
                engine.render_into(&mut output, 2);
                if block >= 20 {
                    times.push(start.elapsed().as_secs_f64() * 1e6);
                }
                checksum += output.iter().map(|v| *v as f64).sum::<f64>();
            }
            times.sort_by(f64::total_cmp);
            eprintln!(
                "118 sources full engine moving={moving} mean_us={:.1} p95_us={:.1} max_us={:.1} budget_us={:.1} checksum={checksum:.9}",
                times.iter().sum::<f64>() / times.len() as f64,
                times[times.len() * 95 / 100],
                times[times.len() - 1],
                convolution::DEFAULT_PARTITION as f64 / 48000.0 * 1e6
            );
        }
    }

    #[test]
    fn normalized_object_radius_does_not_invent_distance_gain() {
        // ADM normalized room coordinates are not metres. Without explicit
        // distance metadata, radius must not change the authored balance.
        let render = |position: [f32; 3], bed: bool| {
            let mut engine = crate::Engine::new(48000, 2);
            let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
                .join("../web/public/hrtf/hrtf-set.json");
            engine
                .replace_hrtf(
                    crate::hrtf::NativeHrtfSet::load_calibrated(&path).unwrap(),
                    0.0,
                )
                .unwrap();
            engine.paused = false;
            engine.output_active = true;
            let mut source = crate::Source {
                kind: if bed {
                    crate::SourceKind::Bed
                } else {
                    crate::SourceKind::Object
                },
                bed_label: bed.then(|| "FrontLeft".into()),
                position,
                gain: 1.0,
                target_gain: 1.0,
                availability: 1.0,
                availability_target: 1.0,
                ..Default::default()
            };
            if bed {
                crate::Engine::set_source_route(
                    &mut source,
                    crate::bed_route("FrontLeft", &engine.vbap),
                    0,
                );
            }
            let pcm: Vec<f32> = (0..24000)
                .map(|i| (i as f32 * 0.043).sin() * 0.05)
                .collect();
            source.samples.write(0, 0, &pcm);
            engine.sources.insert("obj:1".into(), source);
            engine.route_source_now("obj:1", 0).unwrap();
            engine.set_direct_objects(true).unwrap();
            engine.direct_mix = 1.0;
            let mut out = vec![0.0; 24000];
            engine.render_into(&mut out, 2);
            out[4000..].iter().map(|x| x * x).sum::<f32>()
        };
        let near = render([0.0, 0.25, 0.0], false);
        let unit = render([0.0, 1.0, 0.0], false);
        let far = render([0.0, 2.0, 0.0], false);
        // Both near and far normalized placements retain programme gain.
        assert!(
            (near - unit).abs() < unit * 0.05,
            "normalized radius must not amplify: near={near} unit={unit}"
        );
        assert!(
            (far - unit).abs() < unit * 0.05,
            "far object stays at reference loudness: far={far} unit={unit}"
        );
        let bed_near = render([0.0, 0.25, 0.0], true);
        let bed_unit = render([0.0, 1.0, 0.0], true);
        assert!(
            (bed_near - bed_unit).abs() < bed_unit * 0.05,
            "beds must not be distance-scaled: {bed_near} vs {bed_unit}"
        );
    }

    #[test]
    fn spatial_master_balance_scales_rendered_pcm() {
        let render = |gain: f32| {
            let mut engine = calibrated_engine();
            engine.program_enabled = true;
            engine.set_program_target(gain, true);
            engine.paused = false;
            let mut source = Source {
                kind: SourceKind::Bed,
                bed_label: Some("FrontLeft".into()),
                gain: 1.0,
                target_gain: 1.0,
                availability: 1.0,
                availability_target: 1.0,
                ..Source::default()
            };
            Engine::set_source_route(&mut source, bed_route("FrontLeft", &engine.vbap), 0);
            let pcm: Vec<f32> = (0..4096).map(|i| 0.001 * (i as f32 * 0.1).sin()).collect();
            source.samples.write(0, 0, &pcm);
            engine.sources.insert("FrontLeft".into(), source);
            let mut output = vec![0.0; 8192];
            engine.render_into(&mut output, 2);
            output
        };
        let unity = render(1.0);
        let half = render(0.5);
        assert!(unity.iter().any(|v| v.abs() > 1e-5));
        for (a, b) in unity.iter().zip(&half) {
            assert!((a * 0.5 - b).abs() < 1e-7);
        }
        let command: Command =
            serde_json::from_str(r#"{"type":"setComparisonGain","gainDb":-6}"#).unwrap();
        assert!(matches!(command,Command::SetComparisonGain{gain_db} if gain_db == -6.0));
    }

    #[test]
    fn room_comparison_gain_scales_both_ears_without_changing_direction() {
        let render = |gain: f32| {
            let mut engine = calibrated_engine();
            engine.comparison_gain = gain;
            engine.comparison_target = gain;
            engine.paused = false;
            let mut source = Source {
                kind: SourceKind::Bed,
                bed_label: Some("FrontLeft".into()),
                gain: 1.0,
                target_gain: 1.0,
                availability: 1.0,
                availability_target: 1.0,
                ..Source::default()
            };
            Engine::set_source_route(&mut source, bed_route("FrontLeft", &engine.vbap), 0);
            let pcm: Vec<f32> = (0..4096).map(|i| 0.001 * (i as f32 * 0.1).sin()).collect();
            source.samples.write(0, 0, &pcm);
            engine.sources.insert("FrontLeft".into(), source);
            let mut output = vec![0.0; 8192];
            engine.render_into(&mut output, 2);
            output
        };
        let unity = render(1.0);
        let half = render(0.5);
        assert!(unity.iter().any(|v| v.abs() > 1e-5));
        for (a, b) in unity.iter().zip(&half) {
            assert!((a * 0.5 - b).abs() < 1e-7);
        }
        let command: Command =
            serde_json::from_str(r#"{"type":"setComparisonGain","gainDb":-6}"#).unwrap();
        assert!(matches!(command,Command::SetComparisonGain{gain_db} if gain_db == -6.0));
    }

    #[test]
    fn master_balance_boost_cut_and_bypass_preserve_stereo_ratio() {
        let render = |enabled, gain| {
            let mut engine = calibrated_engine();
            engine.set_layout(vbap::LayoutId::Stereo2_0).unwrap();
            engine.stereo_mode = StereoMode::Original;
            engine.program_enabled = enabled;
            engine.set_program_target(gain, true);
            engine.paused = false;
            for (ear, label) in ["FrontLeft", "FrontRight"].iter().enumerate() {
                let mut source = Source {
                    kind: SourceKind::Bed,
                    bed_label: Some((*label).into()),
                    gain: 1.0,
                    target_gain: 1.0,
                    availability: 1.0,
                    availability_target: 1.0,
                    ..Source::default()
                };
                Engine::set_source_route(&mut source, bed_route(label, &engine.vbap), 0);
                let pcm: Vec<f32> = (0..8192)
                    .map(|i| 0.001 * (ear + 1) as f32 * (i as f32 * 0.173).sin())
                    .collect();
                source.samples.write(0, 0, &pcm);
                engine.sources.insert((*label).into(), source);
            }
            let mut out = vec![0.0; 16384];
            engine.render_into(&mut out, 2);
            out
        };
        let reference = render(false, 1.0);
        for gain in [0.4, 1.7782794] {
            let balanced = render(true, gain);
            let bypass = render(false, gain);
            for i in 8192..16384 {
                assert!((balanced[i] - reference[i] * gain).abs() < 2e-6);
                assert!((bypass[i] - reference[i]).abs() < 2e-6);
            }
        }
    }

    #[test]
    fn stereo_comparison_preserves_original_channels_and_isolates_dry_room_processing() {
        let count = 8192;
        let pcm: Vec<f32> = (0..count)
            .map(|i| 0.005 * (i as f32 * 0.173).sin())
            .collect();
        let render = |mode, wet, extra_object| {
            let mut engine = calibrated_engine();
            engine.set_layout(vbap::LayoutId::Stereo2_0).unwrap();
            engine.hrtf_wet_weight = wet;
            engine.rebuild_bus_renderer().unwrap();
            engine.stereo_mode = mode;
            engine.paused = false;
            // Exercise the common final-output compensation, not just routing.
            engine.headphone =
                headphone::HeadphoneCompensation::new(&[0.5, 0.0], &[0.5, 0.0], 1.0).unwrap();
            for (ear, label) in ["FrontLeft", "FrontRight"].iter().enumerate() {
                let mut source = Source {
                    kind: SourceKind::Bed,
                    bed_label: Some((*label).into()),
                    gain: 1.0,
                    target_gain: 1.0,
                    availability: 1.0,
                    availability_target: 1.0,
                    ..Source::default()
                };
                Engine::set_source_route(&mut source, bed_route(label, &engine.vbap), 0);
                source.samples.write(
                    0,
                    0,
                    &if ear == 0 {
                        pcm.clone()
                    } else {
                        vec![0.0; count]
                    },
                );
                engine.sources.insert((*label).into(), source);
            }
            if extra_object {
                engine.sources.insert(
                    "obj:1".into(),
                    Source {
                        kind: SourceKind::Object,
                        ..Source::default()
                    },
                );
            }
            let mut output = vec![0.0; count * 2];
            engine.render_into(&mut output, 2);
            output
        };
        let original = render(StereoMode::Original, 0.04, false);
        let delay = 2 * convolution::DEFAULT_PARTITION + 240;
        for i in 4096..count {
            assert!(
                original[i * 2 + 1].abs() < 1e-7,
                "original leaked into opposite ear"
            );
            let expected = pcm[i - delay] * 0.5;
            assert!(
                (original[i * 2] - expected).abs() < 2e-6,
                "original sample mismatch"
            );
        }
        let dry = render(StereoMode::Dry, 0.04, false);
        let dry_reference = render(StereoMode::Room, 0.0, false);
        assert!(
            dry[8192..]
                .iter()
                .zip(&dry_reference[8192..])
                .all(|(a, b)| (a - b).abs() < 2e-6)
        );
        let room = render(StereoMode::Room, 0.04, false);
        assert!(
            dry[8192..]
                .iter()
                .zip(&room[8192..])
                .any(|(a, b)| (a - b).abs() > 1e-6)
        );
        assert!(
            dry[8192..]
                .chunks_exact(2)
                .any(|frame| frame[1].abs() > 1e-5)
        );
        let immersive = render(StereoMode::Original, 0.04, true);
        let immersive_reference = render(StereoMode::Room, 0.04, true);
        assert_eq!(
            immersive, immersive_reference,
            "stereo preference affected object programme"
        );
    }

    #[test]
    fn hrtfhq_stereo_modes_match_the_native_7_1_4_alac_routes() {
        const RATE: usize = 48_000;
        const FRAMES: usize = 32_768;
        const ANALYSIS_START: usize = 8_192;
        const ANALYSIS_END: usize = FRAMES - 2_048;
        const ALAC_UPMIX_GAIN: f32 = 0.794_328_2;
        let hrtf_path = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../assets/hrtf/apple-hrtfhq-v1/hrtf-dense/hrtf-set.json");
        let mut hrtf = hrtf::NativeHrtfSet::load_calibrated(&hrtf_path).unwrap();
        assert_eq!(hrtf.subject_id.as_deref(), Some("apple-public-hrtfhq"));
        assert_eq!(hrtf.simulation_shape().0, 542);
        hrtf.set_diffuse_field_mode(true, true).unwrap();
        assert!(hrtf.local_diffuse_field_model().is_some());

        fn render(
            prepared: &hrtf::NativeHrtfSet,
            upmix: bool,
            settings: listening_profile::Settings,
        ) -> Vec<f32> {
            let mut engine = Engine::new(RATE as u32, 2);
            engine.replace_hrtf(prepared.clone(), 0.0).unwrap();
            // iOS native ALAC always reserves the 7.1.4 bus graph. With
            // upmix off, only the front L/R channels carry programme PCM.
            engine.set_layout(vbap::LayoutId::Dolby7_1_4).unwrap();
            engine.set_program_codec("alac".into());
            engine.set_listening_profile(settings).unwrap();
            assert_eq!(
                engine.hrtf_per_source_diffuse_field_enabled(),
                settings.per_source_diffuse_field,
                "native engine should retain the requested PerSource flag"
            );
            engine.paused = false;
            engine.output_active = true;

            const SURROUND_LABELS: [&str; 12] = [
                "L", "R", "C", "LFE", "Ls", "Rs", "Lb", "Rb", "Tfl", "Tfr", "Trl", "Trr",
            ];
            // live_sda_frame always carries twelve labelled channels. With
            // upmix settled off, channels 2..11 are zero, not absent.
            let labels = &SURROUND_LABELS;
            let mut channels = vec![vec![0.0_f32; FRAMES]; labels.len()];
            let alpha = 1.0 - (-2.0 * std::f32::consts::PI * 120.0 / RATE as f32).exp();
            let mut lfe = 0.0_f32;
            let mut rng = [0x1357_9bdf_u32, 0x2468_ace1_u32];
            for frame in 0..FRAMES {
                let mut noise = [0.0_f32; 2];
                for ear in 0..2 {
                    rng[ear] ^= rng[ear] << 13;
                    rng[ear] ^= rng[ear] >> 17;
                    rng[ear] ^= rng[ear] << 5;
                    noise[ear] = (rng[ear] as f32 / u32::MAX as f32) * 2.0 - 1.0;
                }
                let left = 0.035 * noise[0]
                    + 0.075 * (std::f32::consts::TAU * 443.0 * frame as f32 / RATE as f32).sin()
                    + 0.025 * (std::f32::consts::TAU * 6_000.0 * frame as f32 / RATE as f32).sin();
                let right = 0.035 * noise[1]
                    + 0.065 * (std::f32::consts::TAU * 557.0 * frame as f32 / RATE as f32).sin()
                    + 0.025 * (std::f32::consts::TAU * 9_000.0 * frame as f32 / RATE as f32).sin();
                channels[0][frame] = left;
                channels[1][frame] = right;
                if upmix {
                    let mono = (left + right) * 0.5;
                    let side = (left - right) * 0.5;
                    lfe += alpha * (mono - lfe);
                    let matrix = [
                        left * 0.8,
                        right * 0.8,
                        mono * 0.5,
                        lfe * 0.25,
                        side * 0.34,
                        -side * 0.34,
                        side * 0.2,
                        -side * 0.2,
                        side * 0.14,
                        -side * 0.14,
                        side * 0.1,
                        -side * 0.1,
                    ];
                    for (channel, value) in channels.iter_mut().zip(matrix) {
                        channel[frame] = value * ALAC_UPMIX_GAIN;
                    }
                }
            }

            for (index, label) in labels.iter().enumerate() {
                let mut source = Source {
                    kind: SourceKind::Bed,
                    bed_label: Some((*label).into()),
                    gain: 1.0,
                    target_gain: 1.0,
                    availability: 1.0,
                    availability_target: 1.0,
                    ..Source::default()
                };
                Engine::set_source_route(&mut source, bed_route(label, &engine.vbap), 0);
                source.samples.write(0, 0, &channels[index]);
                engine.sources.insert(format!("bed:{index}"), source);
            }
            let mut output = vec![0.0_f32; FRAMES * 2];
            engine.render_into(&mut output, 2);
            assert!(output.iter().all(|sample| sample.is_finite()));
            output
        }

        fn channel(output: &[f32], ear: usize) -> Vec<f32> {
            output.chunks_exact(2).map(|frame| frame[ear]).collect()
        }
        fn rms(samples: &[f32]) -> f64 {
            (samples.iter().map(|sample| f64::from(*sample).powi(2)).sum::<f64>()
                / samples.len() as f64)
                .sqrt()
        }
        fn high_frequency_ratio(samples: &[f32]) -> f64 {
            let level = rms(samples);
            let derivative: Vec<f32> = samples.windows(2).map(|pair| pair[1] - pair[0]).collect();
            if level <= 1.0e-15 {
                0.0
            } else {
                rms(&derivative) / level
            }
        }
        fn aligned_rms_difference(a: &[f32], b: &[f32], lag: isize) -> f64 {
            let mut error = 0.0_f64;
            let mut count = 0usize;
            for index in ANALYSIS_START..ANALYSIS_END {
                let other = index as isize + lag;
                if !(ANALYSIS_START as isize..ANALYSIS_END as isize).contains(&other) {
                    continue;
                }
                error += f64::from(a[index] - b[other as usize]).powi(2);
                count += 1;
            }
            (error / count.max(1) as f64).sqrt()
        }
        fn best_aligned_correlation(a: &[f32], b: &[f32]) -> (isize, f64) {
            let start = ANALYSIS_START;
            let end = ANALYSIS_END;
            let mut best = (0, f64::NEG_INFINITY);
            for lag in -256_isize..=256 {
                let mut dot = 0.0_f64;
                let mut power_a = 0.0_f64;
                let mut power_b = 0.0_f64;
                for index in start..end {
                    let other = index as isize + lag;
                    if !(0..b.len() as isize).contains(&other) {
                        continue;
                    }
                    let x = f64::from(a[index]);
                    let y = f64::from(b[other as usize]);
                    dot += x * y;
                    power_a += x * x;
                    power_b += y * y;
                }
                let correlation = dot / (power_a * power_b).sqrt().max(1.0e-30);
                if correlation > best.1 {
                    best = (lag, correlation);
                }
            }
            best
        }

        let modes = [
            ("off", listening_profile::Settings::default()),
            (
                "global",
                listening_profile::Settings {
                    diffuse_field_tuning: true,
                    ..Default::default()
                },
            ),
            (
                "per-source",
                listening_profile::Settings {
                    diffuse_field_tuning: true,
                    per_source_diffuse_field: true,
                    ..Default::default()
                },
            ),
        ];
        for upmix in [false, true] {
            let rendered: Vec<_> = modes
                .iter()
                .map(|(_, settings)| render(&hrtf, upmix, *settings))
                .collect();
            for (mode, output) in modes.iter().zip(&rendered) {
                let left = channel(output, 0);
                let right = channel(output, 1);
                let left_window = &left[ANALYSIS_START..ANALYSIS_END];
                let right_window = &right[ANALYSIS_START..ANALYSIS_END];
                println!(
                    "ALAC_DFE upmix={upmix} mode={} rms_l={:.6} rms_r={:.6} balance_db={:.4} diff_ratio_l={:.5} diff_ratio_r={:.5}",
                    mode.0,
                    rms(left_window),
                    rms(right_window),
                    20.0 * (rms(left_window) / rms(right_window).max(1.0e-30)).log10(),
                    high_frequency_ratio(left_window),
                    high_frequency_ratio(right_window),
                );
            }
            for index in [1, 2] {
                let left_a = channel(&rendered[0], 0);
                let left_b = channel(&rendered[index], 0);
                let right_a = channel(&rendered[0], 1);
                let right_b = channel(&rendered[index], 1);
                let (left_lag, left_corr) = best_aligned_correlation(&left_a, &left_b);
                let (right_lag, right_corr) = best_aligned_correlation(&right_a, &right_b);
                let left_diff = aligned_rms_difference(&left_a, &left_b, left_lag);
                let right_diff = aligned_rms_difference(&right_a, &right_b, right_lag);
                if index == 1 {
                    assert!(
                        left_diff > 1.0e-5 || right_diff > 1.0e-5,
                        "Global DFE should change HRTFHQ PCM: upmix={upmix} left={left_diff} right={right_diff}"
                    );
                } else {
                    assert!(
                        left_diff > 1.0e-5 || right_diff > 1.0e-5,
                        "PerSource DFE unexpectedly bypassed the HRTFHQ global correction: upmix={upmix} left={left_diff} right={right_diff}"
                    );
                }
                println!(
                    "ALAC_DFE_COMPARE upmix={upmix} mode={} left_lag={} left_corr={:.8} left_diff_rms={:.8} right_lag={} right_corr={:.8} right_diff_rms={:.8}",
                    modes[index].0,
                    left_lag,
                    left_corr,
                    left_diff,
                    right_lag,
                    right_corr,
                    right_diff,
                );
            }
            let global_left = channel(&rendered[1], 0);
            let local_left = channel(&rendered[2], 0);
            let global_right = channel(&rendered[1], 1);
            let local_right = channel(&rendered[2], 1);
            let (left_lag, left_corr) = best_aligned_correlation(&global_left, &local_left);
            let (right_lag, right_corr) = best_aligned_correlation(&global_right, &local_right);
            let left_diff = aligned_rms_difference(&global_left, &local_left, left_lag);
            let right_diff = aligned_rms_difference(&global_right, &local_right, right_lag);
            assert!(
                left_diff > 1.0e-7 || right_diff > 1.0e-7,
                "HRTFHQ PerSource PCM matched Global after delay alignment: upmix={upmix} left={left_diff} right={right_diff}"
            );
            println!(
                "ALAC_DFE_LOCAL_VS_GLOBAL upmix={upmix} left_lag={} left_corr={:.8} left_diff_rms={:.8} right_lag={} right_corr={:.8} right_diff_rms={:.8}",
                left_lag,
                left_corr,
                left_diff,
                right_lag,
                right_corr,
                right_diff,
            );
        }
    }

    #[test]
    fn original_stereo_output_preserves_full_band_without_high_frequency_loss() {
        // Exercises final headphone FIR, EQ, volume and linked peak protection.
        // This is unity-path coverage, not a flat-response claim for HRTFs or
        // Apple hardware sample-rate conversion.
        let rate = 48_000;
        let count = 24_576;
        let delay = 2 * convolution::DEFAULT_PARTITION + 240;
        for frequency in [250.0_f64, 1000.0, 4000.0, 8000.0, 12000.0, 18000.0] {
            let mut engine = calibrated_engine();
            engine.set_layout(vbap::LayoutId::Stereo2_0).unwrap();
            engine.stereo_mode = StereoMode::Original;
            engine.paused = false;
            let pcm: Vec<f32> = (0..count)
                .map(|i| {
                    (0.05 * (std::f64::consts::TAU * frequency * i as f64 / rate as f64).sin())
                        as f32
                })
                .collect();
            for (ear, label) in ["FrontLeft", "FrontRight"].iter().enumerate() {
                let mut source = Source {
                    kind: SourceKind::Bed,
                    bed_label: Some((*label).into()),
                    gain: 1.0,
                    target_gain: 1.0,
                    availability: 1.0,
                    availability_target: 1.0,
                    ..Default::default()
                };
                Engine::set_source_route(&mut source, bed_route(label, &engine.vbap), 0);
                let samples: Vec<f32> = pcm
                    .iter()
                    .map(|v| if ear == 0 { *v } else { -*v * 0.37 })
                    .collect();
                source.samples.write(0, 0, &samples);
                engine.sources.insert((*label).into(), source);
            }
            let mut output = vec![0.0; count * 2];
            engine.render_into(&mut output, 2);
            assert_eq!(engine.peak_guard.diagnostic_gain(), 1.0);
            for i in 4096..count {
                let expected = pcm[i - delay];
                assert!(
                    (output[2 * i] - expected).abs() < 2e-6,
                    "left {frequency}Hz sample{i}"
                );
                assert!(
                    (output[2 * i + 1] + expected * 0.37).abs() < 2e-6,
                    "right {frequency}Hz sample{i}"
                );
            }
        }
    }

    #[test]
    fn object_eac3_has_no_extra_presentation_gain_over_the_shared_base() {
        fn render(codec: &str, object: bool, spatial: bool) -> Vec<f32> {
            let mut e = Engine::new(48_000, 2);
            let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
                .join("../../assets/hrtf/apple-hrtfhq-v1/hrtf-dense/hrtf-set.json");
            e.replace_hrtf(hrtf::NativeHrtfSet::load_calibrated(&path).unwrap(), 0.0)
                .unwrap();
            e.set_binaural_enabled(spatial);
            e.reset_session(0);
            e.set_program_codec(codec.into());
            e.set_direct_objects(true).unwrap();
            e.set_directional_hrtf(true);
            assert_eq!(e.spatial_preamp.target_db(), spatial_layer::MAIN_GAIN_DB);
            assert_eq!(
                e.spatial_layer_gain_db(),
                spatial_layer::EXTRA_AUXILIARY_GAIN_DB
            );
            assert_eq!(e.master_preamp_db(), 0.0);
            e.output_active = true;
            e.paused = false;
            let n = 8192;
            let mut source = Source {
                kind: if object {
                    SourceKind::Object
                } else {
                    SourceKind::Bed
                },
                object_id: object.then_some(1),
                bed_label: (!object).then(|| "FrontLeft".into()),
                position: [0.3, 1.0, 0.0],
                gain: 1.0,
                target_gain: 1.0,
                availability: 1.0,
                availability_target: 1.0,
                ..Default::default()
            };
            if !object {
                Engine::set_source_route(&mut source, bed_route("FrontLeft", &e.vbap), 0);
            }
            let pcm: Vec<_> = (0..n).map(|i| (i as f32 * 0.13).sin() * 0.005).collect();
            source.samples.write(0, 0, &pcm);
            e.sources.insert("gain-check".into(), source);
            e.route_source_now("gain-check", 0).unwrap();
            let mut output = vec![0.0; n * 2];
            e.render_into(&mut output, 2);
            assert_eq!(e.peak_guard.diagnostic_gain(), 1.0);
            assert!(output.iter().any(|v| v.abs() > 1e-6));
            output
        }
        for object in [false, true] {
            for spatial in [false, true] {
                let dolby = render("eac3", object, spatial);
                let reference = render("mpegh", object, spatial);
                let error = dolby
                    .iter()
                    .zip(reference)
                    .map(|(a, b)| (a - b).abs())
                    .fold(0.0, f32::max);
                assert!(
                    error < 2e-6,
                    "codec added gain: object={object}, spatial={spatial}, error={error}"
                );
            }
        }
    }

    #[test]
    fn egaku_front_to_rear_trajectory_routes_through_the_side() {
        for direct in [false, true] {
            let mut engine = calibrated_engine();
            engine.direct_objects = direct;
            engine.direct_mix = if direct { 1.0 } else { 0.0 };
            let mut source = Source {
                kind: SourceKind::Object,
                object_id: Some(14),
                position: [-1.0, 1.0, 0.0],
                gain: 1.0,
                target_gain: 1.0,
                ..Source::default()
            };
            source.samples.write(0, 0, &[0.001; 4096]);
            // Obj14's captured OAMD uses this path and 1536-sample duration.
            // Retain its 577-sample QMF offset and shift the event to the first frame.
            source.spatial_events.insert(
                577,
                SpatialEvent {
                    extent: [0.0; 3],
                    zone_exclusion: Default::default(),
                    horizontal_only: false,
                    diffuse: 0.0,
                    position: [-1.0, -1.0, 0.0],
                    spread: 0.0,
                    distance_infinite: false,
                    depth_only: false,
                    distance_m: None,
                    ramp: 1536,
                },
            );
            engine.sources.insert("obj:14".into(), source);
            engine.route_source_now("obj:14", 0).unwrap();
            let start = engine.sources["obj:14"].bus_gains;
            let end = bus_renderer::route(&engine.vbap, [-1.0, -1.0, 0.0], None, 0.0);
            let side = bus_renderer::route(&engine.vbap, [-1.0, 0.0, 0.0], None, 0.0);
            engine.render_into(&mut vec![0.0; (577 + 768) * 2], 2);
            let source = &engine.sources["obj:14"];
            assert!(source.position[1].abs() < 1e-5);
            for bus in 0..vbap::MAX_BUS_COUNT {
                assert!(
                    (source.bus_gains[bus] - side[bus]).abs() < 0.02,
                    "direct={direct}, bus={bus}: midpoint must route through the side"
                );
            }
            assert!(
                (0..vbap::MAX_BUS_COUNT)
                    .any(|bus| ((start[bus] + end[bus]) * 0.5 - side[bus]).abs() > 0.1),
                "fixture must distinguish position motion from endpoint crossfade"
            );
            engine.render_into(&mut vec![0.0; 768 * 2], 2);
            assert_eq!(engine.sources["obj:14"].position, [-1.0, -1.0, 0.0]);
            assert!(engine.sources["obj:14"].motion.is_none());
        }
    }

    #[test]
    fn every_egaku_object_id_has_an_independent_audible_route() {
        let mut engine = calibrated_engine();
        let pcm: Vec<f32> = (0..8192)
            .map(|i| 0.001 * ((i * 37 % 97) as f32 - 48.0))
            .collect();
        for direct in [false, true] {
            for id in 10..=24 {
                engine.reset_session(0);
                engine.output_active = true;
                engine.paused = false;
                engine.direct_objects = direct;
                engine.direct_mix = if direct { 1.0 } else { 0.0 };
                let mut source = Source {
                    kind: SourceKind::Object,
                    object_id: Some(id),
                    gain: 1.0,
                    target_gain: 1.0,
                    ..Source::default()
                };
                source.samples.write(0, 0, &pcm);
                let key = format!("obj:{id}");
                engine.sources.insert(key.clone(), source);
                engine.route_source_now(&key, 0).unwrap();
                let mut output = vec![0.0; pcm.len() * 2];
                engine.render_into(&mut output, 2);
                assert!(output.iter().all(|v| v.is_finite()));
                assert!(
                    output.iter().any(|v| v.abs() > 1e-5),
                    "inaudible object {id}, direct={direct}"
                );
            }
        }
    }

    #[test]
    fn scheduled_object_motion_moves_the_audible_image_in_both_modes() {
        for direct in [false, true] {
            let mut engine = calibrated_engine();
            engine.direct_objects = direct;
            engine.direct_mix = if direct { 1.0 } else { 0.0 };
            let pcm: Vec<f32> = (0..48000)
                .map(|i| 0.001 * ((i * 37 % 97) as f32 - 48.0))
                .collect();
            let mut source = Source {
                kind: SourceKind::Object,
                object_id: Some(14),
                position: [-1.0, 1.0, 0.0],
                gain: 1.0,
                target_gain: 1.0,
                ..Source::default()
            };
            source.samples.write(0, 0, &pcm);
            source.spatial_events.insert(
                12000,
                SpatialEvent {
                    extent: [0.0; 3],
                    zone_exclusion: Default::default(),
                    horizontal_only: false,
                    diffuse: 0.0,
                    position: [1.0, 1.0, 0.0],
                    spread: 0.0,
                    distance_infinite: false,
                    depth_only: false,
                    distance_m: None,
                    ramp: 24000,
                },
            );
            engine.sources.insert("obj:14".into(), source);
            engine.route_source_now("obj:14", 0).unwrap();
            let mut output = vec![0.0; pcm.len() * 2];
            engine.render_into(&mut output, 2);
            let balance = |start: usize| {
                let mut ears = [0.0_f64; 2];
                for frame in output[start * 2..(start + 4000) * 2].chunks_exact(2) {
                    for ear in 0..2 {
                        ears[ear] += (frame[ear] as f64).powi(2);
                    }
                }
                (ears[0] - ears[1]) / (ears[0] + ears[1])
            };
            let left = balance(6000);
            let middle = balance(22000);
            let right = balance(40000);
            assert!(
                left > 0.05 && right < -0.05,
                "direct={direct}: left={left}, right={right}"
            );
            assert!(
                middle > right + 0.05 && middle < left - 0.05,
                "motion must retain its 500 ms ramp: direct={direct}, middle={middle}"
            );
        }
    }

    #[test]
    fn source_level_matches_calibrated_speaker_reference_in_both_modes() {
        let count = 32_768;
        let pcm: Vec<f32> = (0..count)
            .map(|i| 0.001 * (std::f32::consts::TAU * i as f32 / 48.0).sin())
            .collect();
        for direct in [false, true] {
            let mut engine = calibrated_engine();
            engine.direct_objects = direct;
            let position = [0.0, 1.0, 0.0];
            let route = bus_renderer::route(&engine.vbap, position, None, 0.0);
            let mut reference = bus_renderer::BusRenderer::new(
                engine.active_hrtf_set.as_ref().unwrap(),
                &engine.vbap,
                engine.hrtf_wet_weight,
            )
            .unwrap();
            let mut expected = Vec::new();
            for block in pcm.chunks_exact(convolution::DEFAULT_PARTITION) {
                reference.begin_block();
                for (i, &sample) in block.iter().enumerate() {
                    reference.add(sample, &route, i);
                }
                reference.finish_block().unwrap();
                for i in 0..block.len() {
                    expected.extend(reference.output_at(i));
                }
            }
            let mut source = Source {
                kind: SourceKind::Object,
                position,
                gain: 1.0,
                target_gain: 1.0,
                ..Source::default()
            };
            source.samples.write(0, 0, &pcm);
            engine.sources.insert("obj:14".into(), source);
            engine.route_source_now("obj:14", 0).unwrap();
            let mut actual = vec![0.0; count * 2];
            engine.render_into(&mut actual, 2);
            // Measure complete steady-state tone periods after fades and FIR tails.
            let rms = |values: &[f32]| {
                let tail = &values[values.len() - 12_288 * 2..];
                (tail.iter().map(|v| (*v as f64).powi(2)).sum::<f64>() / tail.len() as f64).sqrt()
            };
            let expected_rms = rms(&expected);
            let ratio = rms(&actual) / expected_rms;
            assert!(
                (ratio - 1.0).abs() < 0.001,
                "direct={direct}: level ratio={ratio}"
            );
        }
    }

    #[test]
    fn direct_mode_keeps_beds_on_buses_and_drains_muted_objects() {
        let mut engine = calibrated_engine();
        engine.direct_objects = true;
        engine.direct_mix = 1.0;
        let mut source = Source {
            kind: SourceKind::Object,
            gain: 1.0,
            target_gain: 1.0,
            ..Source::default()
        };
        source.samples.write(0, 0, &[0.1; 4096]);
        engine.sources.insert("obj:14".into(), source);
        engine.sources.insert("bed:0".into(), Source::default());
        engine.route_source_now("obj:14", 0).unwrap();
        let mut audio = [0.0; 8192];
        engine.render_into(&mut audio, 2);
        assert!(audio.iter().any(|v| v.abs() > 1e-6));
        assert!(engine.sources["obj:14"].direct.is_some());
        assert!(engine.sources["bed:0"].direct.is_none());
        let source = engine.sources.get_mut("obj:14").unwrap();
        source.muted = true;
        source.suspended = true;
        engine.direct_objects = false;
        engine.render_into(&mut audio, 2);
        assert!(
            audio.iter().any(|v| v.abs() > 1e-8),
            "convolution tail must survive suspend"
        );
        for _ in 0..40 {
            engine.render_into(&mut audio, 2);
        }
        assert!(audio.iter().all(|v| v.is_finite() && v.abs() < 1e-6));
        assert_eq!(engine.direct_mix, 0.0);
        engine.direct_objects = true;
        engine.reset_session(0);
        assert!(engine.direct_objects, "reset must retain the setting");
        assert_eq!(engine.direct_mix, 0.0);
        assert!(engine.sources.is_empty());
    }

    /// A/B/C arbitration for the "silent objects still do work" hypothesis:
    /// (A) 15 objects render; (B) 13 of them are muted; (C) those 13 are never
    /// declared at all. If silent objects polluted the signal, B != A. If mere
    /// declaration did, C != B. The mix must be identical in A and B, and C
    /// must equal B exactly (a muted source contributes an all-zero path).
    #[test]
    fn muted_objects_do_not_change_the_mix_of_their_active_peers() {
        let mut engine_a = calibrated_engine();
        let mut engine_b = calibrated_engine();
        let mut engine_c = calibrated_engine();
        let block = convolution::DEFAULT_PARTITION;
        let pcm: Vec<f32> = (0..block * 8)
            .map(|n| ((n * 37 % 97) as f32 - 48.0) / 96.0)
            .collect();
        let make_source = |id: u32| Source {
            kind: SourceKind::Object,
            object_id: Some(id),
            gain: 1.0,
            target_gain: 1.0,
            ..Source::default()
        };
        for id in 10..25_u32 {
            engine_a
                .sources
                .insert(format!("obj:{id}"), make_source(id));
            engine_b
                .sources
                .insert(format!("obj:{id}"), make_source(id));
            if matches!(id, 14 | 15 | 22) {
                engine_c
                    .sources
                    .insert(format!("obj:{id}"), make_source(id));
            }
        }
        for engine in [&mut engine_a, &mut engine_b, &mut engine_c] {
            for id in 10..25_u32 {
                let Some(source) = engine.sources.get_mut(&format!("obj:{id}")) else {
                    continue;
                };
                source.samples.write(0, 0, &pcm);
                let _ = engine.route_source_now(&format!("obj:{id}"), 0);
            }
            engine.paused = false;
        }
        // B mutes 12 of the 15 objects after they have been routed.
        for id in 10..25_u32 {
            if matches!(id, 14 | 15 | 22) {
                continue;
            }
            engine_b
                .sources
                .get_mut(&format!("obj:{id}"))
                .unwrap()
                .muted = true;
        }
        let mut out_a = vec![0.0_f32; block * 8 * 2];
        let mut out_b = vec![0.0_f32; block * 8 * 2];
        let mut out_c = vec![0.0_f32; block * 8 * 2];
        // Render block by block so availability ramps settle identically.
        for index in 0..8 {
            let mut chunk_a = vec![0.0_f32; block * 2];
            let mut chunk_b = vec![0.0_f32; block * 2];
            let mut chunk_c = vec![0.0_f32; block * 2];
            engine_a.mix(&mut chunk_a, 2);
            engine_b.mix(&mut chunk_b, 2);
            engine_c.mix(&mut chunk_c, 2);
            out_a[index * block * 2..(index + 1) * block * 2].copy_from_slice(&chunk_a);
            out_b[index * block * 2..(index + 1) * block * 2].copy_from_slice(&chunk_b);
            out_c[index * block * 2..(index + 1) * block * 2].copy_from_slice(&chunk_c);
        }
        assert!(
            out_b.iter().any(|sample| sample.abs() > 1e-6),
            "comparison must extend past convolution latency"
        );
        assert!(
            out_a.iter().zip(&out_b).any(|(a, b)| (a - b).abs() > 1e-6),
            "muting audible objects must change the full mix"
        );
        assert_eq!(
            out_b, out_c,
            "declaring-but-muted objects must not change the mix vs not declaring them"
        );
    }

    #[test]
    fn calibrated_dense_assets_select_nearest_measured_direction() {
        let root = std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("../web/public/hrtf-dense/hrtf-set.json");
        let set = hrtf::NativeHrtfSet::load_calibrated(&root).unwrap();
        assert_eq!(set.sample_rate, 48_000);
        assert_eq!(set.nearest(22.0, 0.0).unwrap().azimuth, 20.0);
    }

    #[test]
    fn legacy_ku100_subject_hybrid_is_rejected() {
        let root = std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("../web/public/hrtf-ku100-d2/hrtf-set.json");
        assert!(
            hrtf::NativeHrtfSet::load_calibrated(&root)
                .unwrap_err()
                .contains("complete-subject")
        );
    }

    #[test]
    fn layout_bus_graph_is_independent_of_source_count() {
        let mut engine = calibrated_engine();
        let expected = engine.vbap.bus_count();
        assert_eq!(engine.bus_renderer.as_ref().unwrap().bus_count(), expected);
        for object in 0..MAX_SOURCES {
            engine.sources.insert(
                format!("obj:{object}"),
                Source {
                    gain: 1.0,
                    target_gain: 1.0,
                    ..Source::default()
                },
            );
        }
        assert_eq!(engine.bus_renderer.as_ref().unwrap().bus_count(), expected);
    }

    #[test]
    fn layout_switch_rebuilds_physical_bus_graph_and_reroutes_beds() {
        let mut engine = calibrated_engine();
        let mut bed = Source {
            kind: SourceKind::Bed,
            bed_label: Some("TopMiddleLeft".into()),
            gain: 1.0,
            target_gain: 1.0,
            ..Source::default()
        };
        // A source may be declared long before its first codec block arrives.
        // Keep only its semantic label so a room change cannot later restore a
        // numeric gain vector that was computed for a different bus topology.
        Engine::set_source_route(&mut bed, bed_route("TopMiddleLeft", &engine.vbap), 0);
        engine.sources.insert("bed:0".into(), bed);

        engine.set_layout(vbap::LayoutId::Dolby5_1_2).unwrap();
        assert_eq!(engine.layout, vbap::LayoutId::Dolby5_1_2);
        assert_eq!(engine.bus_renderer.as_ref().unwrap().bus_count(), 7);
        assert_eq!(engine.sources["bed:0"].bus_gains[5], 1.0);
        assert_eq!(engine.sources["bed:0"].bus_gains[11], 0.0);

        engine.set_layout(vbap::LayoutId::Dolby9_1_6).unwrap();
        assert_eq!(engine.bus_renderer.as_ref().unwrap().bus_count(), 15);
        assert_eq!(engine.sources["bed:0"].bus_gains[5], 0.0);
        assert_eq!(engine.sources["bed:0"].bus_gains[11], 1.0);
    }

    #[test]
    fn stereo_21_is_two_hrtf_buses_plus_a_separate_lfe_path() {
        let mut engine = calibrated_engine();
        engine.set_layout(vbap::LayoutId::Stereo2_1).unwrap();
        assert_eq!(engine.bus_renderer.as_ref().unwrap().bus_count(), 2);

        let front_left = bed_route("FrontLeft", &engine.vbap);
        assert_eq!(front_left.buses[0], 1.0);
        assert!(front_left.buses[1..].iter().all(|g| *g == 0.0));
        assert_eq!(front_left.lfe, 0.0);

        let lfe = bed_route("LFE", &engine.vbap);
        assert_eq!(lfe.buses, [0.0; vbap::MAX_BUS_COUNT]);
        assert_eq!(lfe.lfe, 1.0);
    }

    #[test]
    fn missing_object_pcm_does_not_stop_other_sources_or_clock() {
        let mut engine = calibrated_engine();
        let mut bed = Source {
            gain: 1.0,
            target_gain: 1.0,
            ..Source::default()
        };
        bed.samples
            .write(0, 0, &[0.25; convolution::DEFAULT_PARTITION * 4]);
        Engine::set_source_route(&mut bed, one_hot_route(0), 0);
        engine.sources.insert("bed:0".into(), bed);
        engine.sources.insert(
            "obj:late".into(),
            Source {
                gain: 1.0,
                target_gain: 1.0,
                ..Source::default()
            },
        );
        let total_frames = convolution::DEFAULT_PARTITION * 4;
        let mut output = vec![0.0; total_frames * 2];
        engine.mix(&mut output, 2);
        assert_eq!(engine.sample_pos, total_frames as u64);
        let delay_frames = convolution::DEFAULT_PARTITION + 240;
        assert!(
            output[..delay_frames * 2]
                .iter()
                .all(|sample| *sample == 0.0)
        );
        assert!(
            output[delay_frames * 2..]
                .iter()
                .any(|sample| *sample != 0.0)
        );
        assert!(engine.underrun_samples >= convolution::DEFAULT_PARTITION as u64);
    }

    #[test]
    fn empty_all_source_window_does_not_advance_the_native_clock() {
        let mut engine = calibrated_engine();
        engine.sources.insert(
            "bed:0".into(),
            Source {
                gain: 1.0,
                target_gain: 1.0,
                ..Source::default()
            },
        );
        assert!(!engine.has_any_pcm_at(0));
        assert_eq!(engine.sample_pos, 0);
    }

    #[test]
    fn object_route_ramp_emits_event_sample_before_advancing() {
        let mut source = Source {
            gain: 1.0,
            target_gain: 1.0,
            ..Source::default()
        };
        source.bus_gains[0] = 1.0;
        let target = [0.0; vbap::MAX_BUS_COUNT];
        Engine::set_source_route(
            &mut source,
            RouteGains {
                buses: target,
                lfe: 0.0,
            },
            4,
        );
        assert_eq!(source.bus_gains[0], 1.0);
        Engine::advance_source_envelopes(&mut source, 1);
        assert!((source.bus_gains[0] - 0.75).abs() < 1e-6);
        Engine::advance_source_envelopes(&mut source, 3);
        assert_eq!(source.bus_gains, target);
    }

    #[test]
    fn queued_object_metadata_updates_the_active_render_loop_at_its_sample() {
        let mut engine = calibrated_engine();
        let mut source = Source {
            kind: SourceKind::Object,
            object_id: Some(14),
            gain: 1.0,
            target_gain: 1.0,
            availability: 1.0,
            availability_target: 1.0,
            ..Source::default()
        };
        source.samples.write(0, 0, &[0.125; 256]);
        let target_position = [1.0, 0.0, 0.0];
        source.spatial_events.insert(
            96,
            SpatialEvent {
                extent: [0.0; 3],
                zone_exclusion: Default::default(),
                horizontal_only: false,
                diffuse: 0.0,
                position: target_position,
                spread: 0.2,
                distance_infinite: false,
                depth_only: false,
                distance_m: None,
                ramp: 32,
            },
        );
        source.gain_events.insert(
            96,
            GainEvent {
                gain: 0.25,
                ramp: 32,
            },
        );
        engine.sources.insert("obj:14".into(), source);
        engine.route_source_now("obj:14", 0).unwrap();
        let initial_gains = engine.sources["obj:14"].bus_gains;
        let target_gains = bus_renderer::route(&engine.vbap, target_position, None, 0.2);
        assert_ne!(initial_gains, target_gains);

        engine.mix(&mut [0.0; 96 * 2], 2);
        assert_eq!(engine.sources["obj:14"].position, [0.0, 1.0, 0.0]);
        assert_eq!(engine.sources["obj:14"].gain, 1.0);
        engine.mix(&mut [0.0; 2], 2);
        let source = &engine.sources["obj:14"];
        assert_eq!(source.position, [1.0 / 32.0, 31.0 / 32.0, 0.0]);
        assert_eq!(source.spread, 0.2 / 32.0);
        assert!(source.spatial_events.is_empty());
        assert!(source.gain_events.is_empty());
        assert_eq!(source.bus_ramp_remaining, 31);
        assert_eq!(source.ramp_remaining, 31);
        assert_eq!(source.gain, 1.0 + (0.25 - 1.0) / 32.0);
        for bus in 0..vbap::MAX_BUS_COUNT {
            let expected = initial_gains[bus] + (target_gains[bus] - initial_gains[bus]) / 32.0;
            assert!((source.bus_gains[bus] - expected).abs() < 1e-6);
        }

        engine.mix(&mut [0.0; 31 * 2], 2);
        assert_eq!(engine.sources["obj:14"].bus_gains, target_gains);
        assert_eq!(engine.sources["obj:14"].position, target_position);
        assert_eq!(engine.sources["obj:14"].gain, 0.25);
        assert_eq!(engine.route_update_count, 1);
    }

    #[test]
    fn queued_gain_is_applied_while_an_object_is_suspended() {
        let mut engine = calibrated_engine();
        let mut source = Source {
            kind: SourceKind::Object,
            object_id: Some(22),
            gain: 1.0,
            target_gain: 1.0,
            muted: true,
            suspended: true,
            ..Source::default()
        };
        source.gain_events.insert(
            64,
            GainEvent {
                gain: 0.25,
                ramp: 32,
            },
        );
        engine.sources.insert("obj:22".into(), source);

        engine.mix(&mut [0.0; 64 * 2], 2);
        assert!(engine.sources["obj:22"].suspended);
        assert_eq!(engine.sources["obj:22"].gain, 1.0);
        engine.mix(&mut [0.0; 2], 2);
        let source = &engine.sources["obj:22"];
        assert_eq!(source.target_gain, 0.25);
        assert_eq!(source.ramp_remaining, 31);
        assert_eq!(source.gain, 1.0 + (0.25 - 1.0) / 32.0);
        assert!(source.gain_events.is_empty());

        engine.mix(&mut [0.0; 31 * 2], 2);
        assert_eq!(engine.sources["obj:22"].gain, 0.25);
        assert_eq!(engine.sources["obj:22"].ramp_remaining, 0);
    }

    #[test]
    fn queued_adm_jump_updates_position_route_and_gain_at_the_authored_sample() {
        let mut engine = calibrated_engine();
        let mut source = Source {
            kind: SourceKind::Object,
            object_id: Some(7),
            gain: 1.0,
            target_gain: 1.0,
            ..Source::default()
        };
        let position = [1.0, 0.0, 0.0];
        source.spatial_events.insert(
            96,
            SpatialEvent {
                extent: [0.0; 3],
                zone_exclusion: Default::default(),
                horizontal_only: false,
                diffuse: 0.0,
                position,
                spread: 0.2,
                distance_infinite: false,
                depth_only: false,
                distance_m: None,
                ramp: 0,
            },
        );
        source.gain_events.insert(
            96,
            GainEvent {
                gain: 0.25,
                ramp: 0,
            },
        );
        engine.sources.insert("obj:7".into(), source);
        engine.route_source_now("obj:7", 0).unwrap();
        let target_route = bus_renderer::route(&engine.vbap, position, None, 0.2);

        engine.mix(&mut [0.0; 96 * 2], 2);
        assert_eq!(engine.sources["obj:7"].position, [0.0, 1.0, 0.0]);
        assert_eq!(engine.sources["obj:7"].gain, 1.0);
        engine.mix(&mut [0.0; 2], 2);
        let source = &engine.sources["obj:7"];
        assert_eq!(source.position, position);
        assert_eq!(source.spread, 0.2);
        assert_eq!(source.bus_gains, target_route);
        assert_eq!(source.gain, 0.25);
        assert_eq!(source.ramp_remaining, 0);
        assert_eq!(source.bus_ramp_remaining, 0);
        assert!(source.motion.is_none());
        assert!(source.ramp_step.is_finite());
    }

    #[test]
    fn object_activity_uses_post_source_gain_and_waits_for_dac_consumption() {
        let mut engine = calibrated_engine();
        let mut object = Source {
            kind: SourceKind::Object,
            object_id: Some(7),
            gain: 1.0,
            target_gain: 1.0,
            availability: 1.0,
            availability_target: 1.0,
            ..Source::default()
        };
        object.samples.write(0, 0, &[OBJECT_ACTIVITY_THRESHOLD]);
        engine.sources.insert("obj:7".into(), object);

        let mut bed = Source {
            kind: SourceKind::Bed,
            gain: 1.0,
            target_gain: 1.0,
            availability: 1.0,
            availability_target: 1.0,
            ..Source::default()
        };
        bed.samples.write(0, 0, &[1.0]);
        engine.sources.insert("bed:0".into(), bed);

        engine.mix(&mut [0.0; 2], 2);
        let snapshot = engine
            .activity_snapshots
            .front()
            .expect("object snapshot queued");
        assert_eq!(snapshot.sample_pos, 1);
        assert_eq!(snapshot.active_ids(), &[7]);
        assert_eq!(engine.last_emitted_activity.active_ids(), &[] as &[u32]);
        let telemetry = RuntimeTelemetry::default();
        engine.emit_consumed_object_activity(0, &telemetry);
        assert!(
            telemetry.sounding_object_ids().is_empty(),
            "decoded-ahead activity must remain hidden"
        );
        engine.emit_consumed_object_activity(1, &telemetry);
        assert_eq!(
            telemetry.sounding_object_ids(),
            vec![7],
            "stationary audible objects reach mobile telemetry"
        );
        telemetry.paused.store(true, Ordering::Release);
        assert!(telemetry.sounding_object_ids().is_empty());
        telemetry.paused.store(false, Ordering::Release);
        assert_eq!(telemetry.sounding_object_ids(), vec![7]);
        telemetry.clear_object_activity();
        assert!(
            telemetry.sounding_object_ids().is_empty(),
            "seek/reset must not retain the old track's activity"
        );

        engine.clear_object_activity(engine.sample_pos);
        assert!(engine.activity_snapshots.is_empty());
        assert_eq!(engine.last_emitted_activity.active_ids(), &[] as &[u32]);
    }

    #[test]
    fn object_activity_holds_for_200ms_and_excludes_muted_sources() {
        let mut engine = calibrated_engine();
        let hold = (engine.output_sample_rate as f32 * 0.2).round() as u64;
        let source = Source {
            kind: SourceKind::Object,
            object_id: Some(9),
            gain: 1.0,
            target_gain: 1.0,
            activity_until: hold,
            ..Source::default()
        };
        engine.sources.insert("obj:9".into(), source);

        engine.queue_object_activity_snapshot(hold);
        assert_eq!(
            engine.activity_snapshots.front().unwrap().active_ids(),
            &[9]
        );

        engine.activity_snapshots.clear();
        engine.next_activity_tick = hold + 1;
        engine.queue_object_activity_snapshot(hold + 1);
        assert_eq!(
            engine.activity_snapshots.front().unwrap().active_ids(),
            &[] as &[u32]
        );

        let source = engine.sources.get_mut("obj:9").unwrap();
        source.activity_until = hold * 2;
        source.muted = true;
        engine.next_activity_tick = hold * 2;
        engine.queue_object_activity_snapshot(hold * 2);
        assert_eq!(
            engine.activity_snapshots.back().unwrap().active_ids(),
            &[] as &[u32]
        );
    }

    #[test]
    fn reset_discards_old_sources_pose_and_lfe_tail() {
        let mut engine = calibrated_engine();
        engine.head_pose = Some([0.0, 0.0, 0.5, 0.5]);
        engine.pending_pose = engine.head_pose;
        engine.pose_route_base = engine.head_pose;
        engine.last_pose_apply = Some(std::time::Instant::now());
        engine.lfe_muted = true;
        let _ = engine.lfe_path.process(1.0);
        engine.sources.insert(
            "bed:0".into(),
            Source {
                gain: 1.0,
                target_gain: 1.0,
                ..Source::default()
            },
        );
        engine.reset_session(0);
        assert!(engine.sources.is_empty());
        assert!(engine.head_pose.is_none());
        assert!(engine.pending_pose.is_none());
        assert!(engine.pose_route_base.is_none());
        assert!(engine.last_pose_apply.is_none());
        assert!(!engine.lfe_muted);
        assert_eq!(engine.lfe_path.process(0.0), 0.0);
        assert!(!engine.output_active);
        assert!(engine.paused);
    }

    #[test]
    fn native_output_is_silent_until_ownership_is_explicitly_enabled() {
        let mut engine = calibrated_engine();
        engine.output_active = false;
        let mut source = Source {
            gain: 1.0,
            target_gain: 1.0,
            ..Source::default()
        };
        source.samples.write(0, 0, &[1.0]);
        engine.sources.insert("bed:0".into(), source);
        let mut output = [1.0; 2];
        engine.mix(&mut output, 2);
        assert_eq!(output, [0.0, 0.0]);
        assert_eq!(engine.sample_pos, 0);
    }

    #[test]
    fn speaker_monitor_filters_bed_and_object_contributions_in_both_modes() {
        let count = 16_384;
        for layout in [
            vbap::LayoutId::Dolby5_1_2,
            vbap::LayoutId::Dolby7_1_4,
            vbap::LayoutId::Dolby9_1_6,
        ] {
            let mut engine = calibrated_engine();
            engine.set_layout(layout).unwrap();
            for (focus, direct, focus_lfe) in [
                (false, false, false),
                (false, true, false),
                (true, false, false),
                (true, true, false),
                (true, false, true),
                (true, true, true),
            ] {
                let mut outputs = Vec::new();
                for reference in [false, true] {
                    engine.reset_session(0);
                    engine.paused = false;
                    engine.output_active = true;
                    engine.direct_objects = direct;
                    engine.direct_mix = if direct { 1.0 } else { 0.0 };
                    engine.focused_speakers = if focus && !reference {
                        vec!["FrontRight".into()]
                    } else {
                        Vec::new()
                    };
                    if focus && !reference && focus_lfe {
                        engine.focused_speakers.push("LFE".into());
                    }
                    engine.speaker_mutes = if reference || focus {
                        Vec::new()
                    } else {
                        vbap::speakers(layout)
                            .iter()
                            .filter(|s| s.name != "FrontRight")
                            .map(|s| s.name.to_string())
                            .chain(std::iter::once("LFE".into()))
                            .collect()
                    };
                    for (id, kind, label) in [
                        ("bed:0", SourceKind::Bed, "FrontLeft"),
                        ("obj:14", SourceKind::Object, ""),
                        ("bed:1", SourceKind::Bed, "LFE"),
                    ] {
                        if reference && !focus && kind == SourceKind::Bed {
                            continue;
                        }
                        let mut source = Source {
                            kind,
                            gain: 1.0,
                            target_gain: 1.0,
                            availability: 1.0,
                            availability_target: 1.0,
                            ..Source::default()
                        };
                        let route = if kind == SourceKind::Object {
                            let mut route = RouteGains {
                                buses: [0.0; vbap::MAX_BUS_COUNT],
                                lfe: 0.0,
                            };
                            route.buses[0] = if reference { 0.0 } else { 0.6 };
                            route.buses[1] = 0.8;
                            route
                        } else {
                            let mut route = bed_route(label, &engine.vbap);
                            if reference && focus {
                                for gain in &mut route.buses {
                                    *gain *= focus::BACKGROUND_GAIN;
                                }
                                if !focus_lfe {
                                    route.lfe *= focus::BACKGROUND_GAIN;
                                }
                            }
                            route
                        };
                        Engine::set_source_route(&mut source, route, 0);
                        let mut pcm: Vec<f32> = (0..count)
                            .map(|i| 0.002 * ((i * 37 % 97) as f32 - 48.0) / 48.0)
                            .collect();
                        if reference && focus {
                            let mut filter = focus::BackgroundFilter::default();
                            let filtered: Vec<f32> =
                                pcm.iter().map(|sample| filter.process(*sample)).collect();
                            if kind == SourceKind::Object {
                                let mut background = Source {
                                    kind,
                                    gain: 1.0,
                                    target_gain: 1.0,
                                    availability: 1.0,
                                    availability_target: 1.0,
                                    ..Source::default()
                                };
                                let mut route = RouteGains {
                                    buses: [0.0; vbap::MAX_BUS_COUNT],
                                    lfe: 0.0,
                                };
                                route.buses[0] = 0.6 * focus::BACKGROUND_GAIN;
                                Engine::set_source_route(&mut background, route, 0);
                                background.samples.write(0, 0, &filtered);
                                engine
                                    .sources
                                    .insert("reference-background".into(), background);
                            } else if label != "LFE" {
                                pcm = filtered;
                            }
                        }
                        source.samples.write(0, 0, &pcm);
                        engine.sources.insert(id.into(), source);
                    }
                    let mut output = vec![0.0; count * 2];
                    engine.render_into(&mut output, 2);
                    outputs.push(output);
                }
                let error = outputs[0][16384..]
                    .iter()
                    .zip(&outputs[1][16384..])
                    .map(|(a, b)| (a - b).abs())
                    .fold(0.0_f32, f32::max);
                assert!(outputs[1][16384..].iter().any(|v| v.abs() > 1e-5));
                assert!(
                    error < 2e-6,
                    "layout={layout:?} direct={direct} focus={focus} error={error}"
                );
            }
        }
    }

    #[test]
    fn dense_assets_use_exact_speaker_measurements_and_standard_fallbacks() {
        let root = std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../web/public");
        for (dense, standard) in [("hrtf-dense", "hrtf"), ("hrtf-dense-raw", "hrtf-raw")] {
            let dense =
                hrtf::NativeHrtfSet::load_calibrated(&root.join(dense).join("hrtf-set.json"))
                    .unwrap();
            let standard =
                hrtf::NativeHrtfSet::load_calibrated(&root.join(standard).join("hrtf-set.json"))
                    .unwrap();
            for layout in [vbap::LayoutId::Dolby7_1_4, vbap::LayoutId::Dolby9_1_6] {
                for speaker in vbap::speakers(layout) {
                    let expected_set = if dense
                        .has_exact_measurement(speaker.azimuth as f64, speaker.elevation as f64)
                    {
                        &dense
                    } else {
                        &standard
                    };
                    let expected = expected_set
                        .mixed_speaker(
                            speaker.name,
                            layout.as_str(),
                            speaker.azimuth as f64,
                            speaker.elevation as f64,
                            0.04,
                        )
                        .unwrap();
                    let actual = dense
                        .mixed_speaker(
                            speaker.name,
                            layout.as_str(),
                            speaker.azimuth as f64,
                            speaker.elevation as f64,
                            0.04,
                        )
                        .unwrap();
                    for (actual, expected) in [(&actual.0, &expected.0), (&actual.1, &expected.1)] {
                        for i in 0..actual.len().max(expected.len()) {
                            assert_eq!(
                                actual.get(i).copied().unwrap_or(0.0),
                                expected.get(i).copied().unwrap_or(0.0),
                                "{} sample={i}",
                                speaker.name
                            );
                        }
                    }
                }
            }
            assert_eq!(
                dense.nearest(-30.0, 45.0).unwrap().azimuth,
                -30.0,
                "dense object directions remain available"
            );
        }
    }

    #[test]
    fn front_object_stereo_output_changes_with_head_yaw_through_calibrated_bus_hrtf() {
        let render = |yaw_degrees: f32| {
            let mut engine = calibrated_engine();
            engine.paused = false;
            engine.set_program_codec("eac3".into());
            let half = yaw_degrees.to_radians() * 0.5;
            let pose = [0.0, 0.0, half.sin(), half.cos()];
            engine.head_pose = Some(pose);
            engine.pose_route_base = Some(pose);
            let samples: Vec<f32> = (0..8192)
                .map(|i| {
                    let t = i as f32;
                    ((t * 0.071).sin() + 0.37 * (t * 0.193).sin()) * 0.01
                })
                .collect();
            let mut source = Source {
                kind: SourceKind::Object,
                object_id: Some(73),
                position: [0.0, 1.0, 0.0],
                gain: 1.0,
                target_gain: 1.0,
                availability: 1.0,
                availability_target: 1.0,
                ..Source::default()
            };
            source.samples.write(0, 0, &samples);
            engine.sources.insert("obj:73".into(), source);
            engine.route_source_now("obj:73", 0).unwrap();
            assert!(engine.sources["obj:73"].direct.is_none());
            assert!(engine.sources["obj:73"].continuous.is_none());
            let mut output = vec![0.0; samples.len() * 2];
            engine.render_into(&mut output, 2);
            assert!(output.iter().any(|sample| sample.abs() > 1e-6));
            output
        };

        let front = render(0.0);
        let facing_left = render(90.0);
        let facing_back = render(180.0);
        let difference =
            |a: &[f32], b: &[f32]| a.iter().zip(b).map(|(x, y)| (x - y) * (x - y)).sum::<f32>();
        assert!(
            difference(&front, &facing_left) > 1e-5,
            "a 90-degree listener yaw must change rendered stereo samples"
        );
        assert!(
            difference(&front, &facing_back) > 1e-5,
            "a 180-degree listener yaw must change rendered stereo samples"
        );
        let left_right_bias = |audio: &[f32]| {
            let (left, right) = audio.chunks_exact(2).fold((0.0, 0.0), |(l, r), frame| {
                (l + frame[0] * frame[0], r + frame[1] * frame[1])
            });
            (left - right) / (left + right).max(1e-12)
        };
        assert!(
            (left_right_bias(&front) - left_right_bias(&facing_left)).abs() > 0.01,
            "head yaw must alter the two-ear energy balance via the shared HRTF buses"
        );
    }

    #[test]
    fn overhead_bed_output_matches_measured_direction_impulse() {
        let count = 12288;
        let impulse_at = 2048;
        let latency = 2 * convolution::DEFAULT_PARTITION
            + output_dynamics::FinalMixAttenuator::new(48000, Default::default())
                .unwrap()
                .latency_frames()
            + true_peak_guard::TruePeakGuard::new(48000).latency_frames();
        for (layout, label, azimuth) in [
            (vbap::LayoutId::Dolby7_1_4, "TopFrontRight", -45.0),
            (vbap::LayoutId::Dolby7_1_4, "TopRearRight", -135.0),
            (vbap::LayoutId::Dolby9_1_6, "TopMiddleRight", -90.0),
        ] {
            for wet in [0.0, 0.04] {
                let mut engine = calibrated_engine();
                engine.hrtf_wet_weight = wet;
                engine.set_layout(layout).unwrap();
                engine.rebuild_bus_renderer().unwrap();
                engine.paused = false;
                let measured = engine
                    .active_hrtf_set
                    .as_ref()
                    .unwrap()
                    .nearest(azimuth, 45.0)
                    .unwrap();
                assert_eq!((measured.azimuth, measured.elevation), (azimuth, 45.0));
                let dry_len = measured.dry.len() / 2;
                let wet_len = measured.wet.len() / 2;
                let mut source = Source {
                    kind: SourceKind::Bed,
                    bed_label: Some(label.into()),
                    gain: 1.0,
                    target_gain: 1.0,
                    availability: 1.0,
                    availability_target: 1.0,
                    ..Source::default()
                };
                let mut pcm = vec![0.0; count];
                pcm[impulse_at] = 0.01;
                source.samples.write(0, 0, &pcm);
                Engine::set_source_route(&mut source, bed_route(label, &engine.vbap), 0);
                engine.sources.insert("bed:top".into(), source);
                let mut output = vec![0.0; count * 2];
                engine.render_into(&mut output, 2);
                // Independent time-domain oracle, without the bus mixer or FFT convolver.
                let mut error = 0.0_f32;
                let mut peak = 0.0_f32;
                for frame in 0..count {
                    for ear in 0..2 {
                        let expected = frame.checked_sub(impulse_at + latency).map_or(0.0, |i| {
                            let dry = if i < dry_len {
                                measured.dry[ear * dry_len + i]
                            } else {
                                0.0
                            };
                            let room = if i < wet_len {
                                measured.wet[ear * wet_len + i]
                            } else {
                                0.0
                            };
                            (dry + wet * (room - dry)) * 0.01
                        });
                        peak = peak.max(expected.abs());
                        error = error.max((output[frame * 2 + ear] - expected).abs());
                    }
                }
                assert!(peak > 1e-5);
                assert!(error < 1e-6, "{label} wet={wet} error={error} peak={peak}");
            }
        }
    }

    #[test]
    fn overhead_bed_monitor_preserves_selected_speaker_filter() {
        let count = 8192;
        for (layout, label) in [
            (vbap::LayoutId::Dolby7_1_4, "TopFrontRight"),
            (vbap::LayoutId::Dolby7_1_4, "TopRearRight"),
            (vbap::LayoutId::Dolby9_1_6, "TopMiddleRight"),
        ] {
            let mut engine = calibrated_engine();
            engine.set_layout(layout).unwrap();
            let target = engine.vbap.speaker_index(label).unwrap();
            let route = bed_route(label, &engine.vbap);
            for (index, gain) in route.buses.iter().enumerate() {
                assert_eq!(*gain, if index == target { 1.0 } else { 0.0 });
            }
            let mut reference = Vec::new();
            for mode in 0..3 {
                engine.reset_session(0);
                engine.paused = false;
                engine.output_active = true;
                engine.focused_speakers = if mode == 2 {
                    vec![label.into()]
                } else {
                    Vec::new()
                };
                engine.speaker_mutes = if mode == 1 {
                    vbap::speakers(layout)
                        .iter()
                        .filter(|s| s.name != label)
                        .map(|s| s.name.to_string())
                        .collect()
                } else {
                    Vec::new()
                };
                let mut source = Source {
                    kind: SourceKind::Bed,
                    bed_label: Some(label.into()),
                    gain: 1.0,
                    target_gain: 1.0,
                    availability: 1.0,
                    availability_target: 1.0,
                    ..Source::default()
                };
                let pcm: Vec<f32> = (0..count)
                    .map(|i| {
                        if i < 4096 {
                            0.002 * ((i * 37 % 97) as f32 - 48.0) / 48.0
                        } else {
                            0.0
                        }
                    })
                    .collect();
                source.samples.write(0, 0, &pcm);
                Engine::set_source_route(&mut source, bed_route(label, &engine.vbap), 0);
                engine.sources.insert("bed:top".into(), source);
                let mut output = vec![0.0; count * 2];
                engine.render_into(&mut output, 2);
                assert!(output.iter().all(|v| v.is_finite()));
                assert!(output.iter().any(|v| v.abs() > 1e-5));
                if mode == 0 {
                    reference = output;
                } else {
                    let error = output
                        .iter()
                        .zip(&reference)
                        .map(|(a, b)| (a - b).abs())
                        .fold(0.0_f32, f32::max);
                    assert!(error < 2e-6, "{label} mode={mode} error={error}");
                }
            }
        }
    }

    #[test]
    fn speaker_focus_excludes_mutes_and_ignores_missing_layout_speakers() {
        let mut engine = Engine::new(48000, 2);
        engine.set_speaker_monitor(
            vec!["FrontLeft".into()],
            vec!["FrontLeft".into(), "TopRearRight".into()],
        );
        assert!(engine.speaker_mutes.is_empty());
        assert_eq!(engine.speaker_target("FrontLeft"), 1.0);
        assert_eq!(engine.speaker_target("TopRearRight"), 1.0);
        assert!((engine.speaker_target("FrontRight") - focus::BACKGROUND_GAIN).abs() < 1e-6);
        engine.set_speaker_monitor(vec!["FrontLeft".into()], Vec::new());
        assert!(engine.focused_speakers.is_empty());
        assert_eq!(engine.speaker_target("FrontLeft"), 0.0);
        engine.set_speaker_monitor(Vec::new(), vec!["LFE".into()]);
        assert_eq!(engine.speaker_target("LFE"), 1.0);
        engine.layout = vbap::LayoutId::Stereo2_0;
        assert_eq!(engine.speaker_target("FrontRight"), 1.0);
        engine.focused_speakers.clear();
        assert_eq!(engine.speaker_target("FrontRight"), 1.0);
    }

    #[test]
    fn authored_bed_motion_preserves_channel_mix_in_both_object_modes() {
        let count = 16_384;
        let partition = convolution::DEFAULT_PARTITION;
        let delay = 2 * partition + 240; // Speaker block, headphone block, 5 ms peak guard.
        for layout in [
            vbap::LayoutId::Stereo2_0,
            vbap::LayoutId::Stereo2_1,
            vbap::LayoutId::Dolby5_1,
            vbap::LayoutId::Dolby5_1_2,
            vbap::LayoutId::Dolby5_1_4,
            vbap::LayoutId::Dolby7_1,
            vbap::LayoutId::Dolby7_1_2,
            vbap::LayoutId::Dolby7_1_4,
            vbap::LayoutId::Dolby9_1,
            vbap::LayoutId::Dolby9_1_2,
            vbap::LayoutId::Dolby9_1_4,
            vbap::LayoutId::Dolby9_1_6,
        ] {
            let speakers = vbap::speakers(layout);
            // A closed tour exercises every bed channel as both the departing
            // and arriving signal, including wides and each overhead channel.
            for index in 0..speakers.len() {
                let start_label = speakers[index].name;
                let target_label = speakers[(index + 1) % speakers.len()].name;
                let mut engine = calibrated_engine();
                engine.set_layout(layout).unwrap();
                let channels: [Vec<f32>; 2] = std::array::from_fn(|channel| {
                    (0..count)
                        .map(|i| {
                            if i >= 8192 {
                                return 0.0;
                            }
                            let phase = ((i as f32 - 2048.0) / 4096.0).clamp(0.0, 1.0)
                                * std::f32::consts::FRAC_PI_2;
                            let gain = if channel == 0 {
                                phase.cos()
                            } else {
                                phase.sin()
                            };
                            0.002 * ((i * 37 % 97) as f32 - 48.0) / 48.0 * gain
                        })
                        .collect()
                });
                let target_speakers = vec![target_label];
                let mut expected = vec![0.0_f32; count * 2];
                // Reference mixes the authored channel PCM through individual
                // speaker filters; it does not use bed_route or the engine mixer.
                for (channel, speakers) in [vec![start_label], target_speakers].iter().enumerate() {
                    let weight = 1.0 / (speakers.len() as f32).sqrt();
                    for name in speakers {
                        let bus = engine.vbap.speaker_index(name).unwrap();
                        let (az, el) = engine.vbap.speaker_direction(bus);
                        let (_, _, left, right) = engine
                            .active_hrtf_set
                            .as_ref()
                            .unwrap()
                            .mixed_nearest(az as f64, el as f64, 0.04)
                            .unwrap();
                        let mut filter =
                            convolution::StereoPartitionedConvolver::new(&left, &right, partition)
                                .unwrap();
                        for (block, input) in channels[channel].chunks_exact(partition).enumerate()
                        {
                            let mut left = vec![0.0; partition];
                            let mut right = vec![0.0; partition];
                            filter.process_block(input, &mut left, &mut right).unwrap();
                            for i in 0..partition {
                                let at = block * partition + i + delay;
                                if at < count {
                                    expected[at * 2] += left[i] * weight;
                                    expected[at * 2 + 1] += right[i] * weight;
                                }
                            }
                        }
                    }
                }
                for direct in [false, true] {
                    engine.reset_session(0);
                    engine.paused = false;
                    engine.output_active = true;
                    engine.direct_objects = direct;
                    for (channel, label) in [start_label, target_label].iter().enumerate() {
                        let mut source = Source {
                            kind: SourceKind::Bed,
                            bed_label: Some((*label).into()),
                            gain: 1.0,
                            target_gain: 1.0,
                            availability: 1.0,
                            availability_target: 1.0,
                            ..Source::default()
                        };
                        source.samples.write(0, 0, &channels[channel]);
                        Engine::set_source_route(&mut source, bed_route(label, &engine.vbap), 0);
                        engine.sources.insert(format!("bed:{channel}"), source);
                    }
                    let mut actual = vec![0.0; count * 2];
                    engine.render_into(&mut actual, 2);
                    let error = actual
                        .iter()
                        .zip(&expected)
                        .map(|(a, b)| (a - b).abs())
                        .fold(0.0_f32, f32::max);
                    assert!(expected.iter().any(|v| v.abs() > 1e-5));
                    assert!(actual.iter().all(|v| v.is_finite()));
                    assert!(
                        error < 2e-6,
                        "layout={layout:?}, target={target_label}, direct={direct}, error={error}"
                    );
                    assert!(
                        engine
                            .sources
                            .values()
                            .all(|source| source.direct.is_none())
                    );
                }
            }
        }
    }

    #[test]
    fn middle_height_bed_stays_in_the_height_layer_when_layout_has_four_tops() {
        let solver = vbap::VbapSolver::with_layout(vbap::LayoutId::Dolby7_1_4);
        for (label, names) in [
            ("Ltm", ["TopFrontLeft", "TopRearLeft"]),
            ("Rtm", ["TopFrontRight", "TopRearRight"]),
        ] {
            let route = bed_route(label, &solver);
            for bus in 0..solver.bus_count() {
                let expected = if names
                    .iter()
                    .any(|name| solver.speaker_index(name) == Some(bus))
                {
                    std::f32::consts::FRAC_1_SQRT_2
                } else {
                    0.0
                };
                assert!(
                    (route.buses[bus] - expected).abs() < 1e-6,
                    "{label} bus {bus}: expected {expected}, got {}",
                    route.buses[bus]
                );
            }
            assert_eq!(route.lfe, 0.0);
        }
    }

    #[test]
    fn bed_labels_select_fixed_buses_and_lfe_bypasses_them() {
        let solver = vbap::VbapSolver::new();
        let front_left = bed_route("FrontLeft", &solver);
        assert_eq!(front_left.buses[0], 1.0);
        assert_eq!(front_left.buses.iter().skip(1).sum::<f32>(), 0.0);
        assert_eq!(front_left.lfe, 0.0);

        let rear_right = bed_route("Rrs", &solver);
        assert_eq!(rear_right.buses[6], 1.0);
        assert_eq!(rear_right.lfe, 0.0);

        for label in [
            "LFE",
            "LFE2",
            "Lfe",
            "LowFrequencyEffects",
            "LowFrequencyEffects2",
        ] {
            let route = bed_route(label, &solver);
            assert_eq!(route.buses, [0.0; vbap::MAX_BUS_COUNT], "{label}");
            assert_eq!(route.lfe, 1.0, "{label}");
        }
    }

    #[test]
    fn lfe_path_is_lowpassed_and_partition_aligned() {
        let mut lfe = LfePath::new(48_000);
        for _ in 0..convolution::DEFAULT_PARTITION {
            assert_eq!(lfe.process(1.0), 0.0);
        }
        let delayed = lfe.process(1.0);
        assert!(delayed > 0.0 && delayed < 1.0);

        let mut high = LfePath::new(48_000);
        let mut low = LfePath::new(48_000);
        let mut high_square = 0.0;
        let mut low_square = 0.0;
        for sample in 0..(48_000 + convolution::DEFAULT_PARTITION) {
            let low_input = (std::f32::consts::TAU * 60.0 * sample as f32 / 48_000.0).sin();
            let high_input = (std::f32::consts::TAU * 240.0 * sample as f32 / 48_000.0).sin();
            let low_output = low.process(low_input);
            let high_output = high.process(high_input);
            if sample >= 24_000 {
                low_square += low_output * low_output;
                high_square += high_output * high_output;
            }
        }
        assert!(high_square < low_square * 0.02);
    }

    #[test]
    fn lfe_mute_leaves_non_lfe_bus_routing_unchanged() {
        let mut source = Source {
            gain: 1.0,
            target_gain: 1.0,
            ..Source::default()
        };
        Engine::set_source_route(
            &mut source,
            RouteGains {
                buses: [0.0; vbap::MAX_BUS_COUNT],
                lfe: 1.0,
            },
            0,
        );
        let sample = 0.75;
        let unmuted_lfe = sample * source.lfe_gain;
        let muted_lfe = 0.0_f32;
        assert_eq!(unmuted_lfe, sample);
        assert_eq!(muted_lfe, 0.0);
        Engine::set_source_route(&mut source, one_hot_route(2), 0);
        assert_eq!(source.lfe_gain, 0.0);
        assert_eq!(source.bus_gains[2], 1.0);
    }

    #[test]
    #[ignore = "offline A/B of the decoded 雨蝶 ADM segment at multiple KU100 wet weights"]
    fn diagnose_yudie_ku100_room_weight_ab() {
        #[derive(serde::Deserialize)]
        #[serde(rename_all = "camelCase")]
        struct Frame {
            sample_pos: u64,
            n: usize,
            labels: Vec<String>,
            events: Vec<NativeObjectEvent>,
        }

        const SAMPLE_RATE: usize = 48_000;
        const WINDOW_START: usize = 12 * SAMPLE_RATE;
        const WINDOW_END: usize = 24 * SAMPLE_RATE;
        let root =
            std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../tmp/yudie-diag");
        let frames: Vec<Frame> =
            serde_json::from_slice(&std::fs::read(root.join("decoded.json")).unwrap()).unwrap();
        let pcm = std::fs::read(root.join("decoded.pcm")).unwrap();
        assert!(!frames.is_empty());
        assert_eq!(frames[0].sample_pos, 0);

        let render = |directory: &str, wet: f32, rear_only: bool| {
            let manifest = std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR"))
                .join("../desktop/native-renderer/hrtf-assets")
                .join(directory)
                .join("hrtf-set.json");
            let mut engine = Engine::new(SAMPLE_RATE as u32, 2);
            engine.set_layout(vbap::LayoutId::Dolby7_1_4).unwrap();
            engine
                .replace_hrtf(
                    hrtf::NativeHrtfSet::load_calibrated(&manifest).unwrap(),
                    wet,
                )
                .unwrap();
            engine.output_active = true;
            engine.paused = false;
            engine.directional_hrtf = true;
            for label in &frames[0].labels {
                let object_id = label
                    .strip_prefix("Obj_")
                    .and_then(|id| id.parse::<u32>().ok());
                let source = Source {
                    kind: if object_id.is_some() {
                        SourceKind::Object
                    } else {
                        SourceKind::Bed
                    },
                    bed_label: object_id.is_none().then(|| label.clone()),
                    object_id,
                    gain: 1.0,
                    target_gain: 1.0,
                    availability: 1.0,
                    availability_target: 1.0,
                    ..Source::default()
                };
                engine.sources.insert(label.clone(), source);
            }
            engine.set_direct_objects(true).unwrap();

            let mut pcm_offset = 0usize;
            let mut window = Vec::with_capacity((WINDOW_END - WINDOW_START) * 2);
            for frame in &frames {
                let channels = frame.labels.len();
                let frame_bytes = frame.n * channels * std::mem::size_of::<f32>();
                assert!(pcm_offset + frame_bytes <= pcm.len());
                for event in &frame.events {
                    if let Some(source) = engine.sources.get_mut(&format!("Obj_{}", event.id)) {
                        if event.has_pos && event.pos.iter().all(|value| value.is_finite()) {
                            let spatial = SpatialEvent {
                                position: event.pos,
                                spread: spatial::spread_from_size(event.size),
                                extent: event.size.map(|value| {
                                    if value.is_finite() {
                                        value.abs().clamp(0.0, 1.0)
                                    } else {
                                        0.0
                                    }
                                }),
                                diffuse: event.diffuse.clamp(0.0, 1.0),
                                horizontal_only: event.horizontal_only,
                                zone_exclusion: event.zone_exclusion.clone().into(),
                                distance_infinite: event.distance_infinite,
                                depth_only: false,
                                distance_m: if event.distance_infinite {
                                    None
                                } else {
                                    event
                                        .distance_m
                                        .filter(|distance| distance.is_finite() && *distance > 0.0)
                                },
                                ramp: event.ramp_duration,
                            };
                            if event.sample_pos > engine.sample_pos {
                                source.spatial_events.insert(event.sample_pos, spatial);
                            } else {
                                Engine::start_source_motion(source, spatial);
                            }
                        }
                        if event.gain_db.is_finite() {
                            let position = if event.has_pos {
                                event.pos
                            } else {
                                source.position
                            };
                            let distance =
                                position.iter().map(|axis| axis * axis).sum::<f32>().sqrt();
                            let gain = 10.0_f32.powf(event.gain_db / 20.0)
                                * if distance > 1.0 {
                                    distance.recip()
                                } else {
                                    1.0
                                };
                            if event.sample_pos > engine.sample_pos {
                                source.gain_events.insert(
                                    event.sample_pos,
                                    GainEvent {
                                        gain,
                                        ramp: event.ramp_duration,
                                    },
                                );
                            } else {
                                source.target_gain = gain;
                                source.ramp_remaining = event.ramp_duration;
                                source.ramp_step = if event.ramp_duration == 0 {
                                    source.gain = gain;
                                    0.0
                                } else {
                                    (gain - source.gain) / event.ramp_duration as f32
                                };
                            }
                        }
                    }
                }
                for (channel, label) in frame.labels.iter().enumerate() {
                    let bytes = &pcm[pcm_offset + channel * frame.n * 4
                        ..pcm_offset + (channel + 1) * frame.n * 4];
                    let mut input = Vec::with_capacity(frame.n);
                    for sample in bytes.chunks_exact(4) {
                        input.push(f32::from_le_bytes(sample.try_into().unwrap()));
                    }
                    if rear_only && !matches!(label.as_str(), "Obj_16" | "Obj_21") {
                        input.fill(0.0);
                    }
                    engine.sources.get_mut(label).unwrap().samples.write(
                        engine.sample_pos,
                        frame.sample_pos,
                        &input,
                    );
                }
                pcm_offset += frame_bytes;
                let mut output = vec![0.0; frame.n * 2];
                engine.render_into(&mut output, 2);
                let start = frame.sample_pos as usize;
                let end = start + frame.n;
                let copy_start = start.max(WINDOW_START);
                let copy_end = end.min(WINDOW_END);
                if copy_start < copy_end {
                    let from = (copy_start - start) * 2;
                    let to = (copy_end - start) * 2;
                    window.extend_from_slice(&output[from..to]);
                }
                if end >= WINDOW_END {
                    break;
                }
            }
            assert_eq!(window.len(), (WINDOW_END - WINDOW_START) * 2);
            window
        };
        let level = |pcm: &[f32], start: usize, end: usize, frequency: f32| {
            let mut power = 0.0_f64;
            for ear in 0..2 {
                let mut real = 0.0_f64;
                let mut imaginary = 0.0_f64;
                let step = std::f64::consts::TAU * frequency as f64 / SAMPLE_RATE as f64;
                for (index, frame) in (start..end).enumerate() {
                    let phase = index as f64 * step;
                    let sample = pcm[frame * 2 + ear] as f64;
                    real += sample * phase.cos();
                    imaginary -= sample * phase.sin();
                }
                power += real * real + imaginary * imaginary;
            }
            10.0 * power.max(1e-30).log10()
        };

        let mut datasets = vec![("KU100", "hrtf-dense")];
        if std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../desktop/native-renderer/hrtf-assets/hrtf-ku100-clarity-experimental/hrtf-set.json")
            .exists()
        {
            datasets.push(("KU100-clarity-experiment", "hrtf-ku100-clarity-experimental"));
        }
        for (dataset_name, directory) in datasets {
            // Earlier wet-weight A/B ruled out the room tail; keep this
            // acceptance run at the production wet mix so it remains tractable.
            for wet in [0.04_f32] {
                let full = render(directory, wet, false);
                let rear = render(directory, wet, true);
                for (name, start, end) in [
                    ("rear-right", 18 * SAMPLE_RATE, 20 * SAMPLE_RATE),
                    ("rear-left", 22 * SAMPLE_RATE, 24 * SAMPLE_RATE),
                ] {
                    let relative = [1_100.0_f32, 1_400.0].map(|frequency| {
                        let rear_db =
                            level(&rear, start - WINDOW_START, end - WINDOW_START, frequency);
                        let full_db =
                            level(&full, start - WINDOW_START, end - WINDOW_START, frequency);
                        rear_db - full_db
                    });
                    eprintln!(
                        "雨蝶 {dataset_name} wet={wet:.2} {name}: rear/full at 1100Hz={:.2}dB, 1400Hz={:.2}dB",
                        relative[0], relative[1]
                    );
                }
            }
        }
    }

    #[test]
    #[ignore = "offline A/B of the decoded Dolby Atmos objects 12/14"]
    fn diagnose_dolby_shizuku_rear_room_ab() {
        #[derive(serde::Deserialize)]
        #[serde(rename_all = "camelCase")]
        struct Frame {
            sample_pos: u64,
            n: usize,
            events: Vec<NativeObjectEvent>,
            pcm_offset: usize,
            pcm_samples: usize,
        }
        #[derive(serde::Deserialize)]
        #[serde(rename_all = "camelCase")]
        struct Fixture {
            frames: Vec<Frame>,
            sample_rate: u32,
            start: u64,
            end: u64,
        }
        const SAMPLE_RATE: u32 = 48_000;
        let root = std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../tmp");
        let fixture: Fixture =
            serde_json::from_slice(&std::fs::read(root.join("shizuku-dolby-window.json")).unwrap())
                .unwrap();
        let pcm = std::fs::read(root.join("shizuku-dolby-window.pcm")).unwrap();
        assert_eq!(fixture.sample_rate, SAMPLE_RATE);
        assert!(!fixture.frames.is_empty());

        let render = |room: bool, wet: f32| {
            let manifest = std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR"))
                .join("../desktop/native-renderer/hrtf-assets/hrtf-dense/hrtf-set.json");
            let mut engine = Engine::new(SAMPLE_RATE, 2);
            engine.set_layout(vbap::LayoutId::Dolby7_1_4).unwrap();
            engine
                .replace_hrtf(
                    hrtf::NativeHrtfSet::load_calibrated(&manifest).unwrap(),
                    wet,
                )
                .unwrap();
            engine.cinema.enabled = room;
            engine.output_active = true;
            engine.paused = false;
            engine.directional_hrtf = true;
            engine.sample_pos = fixture.start;
            for id in [12_u32, 14_u32] {
                engine.sources.insert(
                    format!("Obj_{id}"),
                    Source {
                        kind: SourceKind::Object,
                        object_id: Some(id),
                        gain: 1.0,
                        target_gain: 1.0,
                        availability: 1.0,
                        availability_target: 1.0,
                        ..Source::default()
                    },
                );
            }
            engine.set_direct_objects(true).unwrap();
            let mut output = Vec::with_capacity(((fixture.end - fixture.start) * 2) as usize);
            for frame in &fixture.frames {
                for event in &frame.events {
                    if let Some(source) = engine.sources.get_mut(&format!("Obj_{}", event.id)) {
                        if event.has_pos && event.pos.iter().all(|value| value.is_finite()) {
                            let spatial = SpatialEvent {
                                position: event.pos,
                                spread: spatial::spread_from_size(event.size),
                                extent: event.size.map(|value| value.abs().clamp(0.0, 1.0)),
                                diffuse: event.diffuse.clamp(0.0, 1.0),
                                horizontal_only: event.horizontal_only,
                                zone_exclusion: event.zone_exclusion.clone().into(),
                                distance_infinite: event.distance_infinite,
                                depth_only: false,
                                distance_m: if event.distance_infinite {
                                    None
                                } else {
                                    event
                                        .distance_m
                                        .filter(|distance| distance.is_finite() && *distance > 0.0)
                                },
                                ramp: event.ramp_duration,
                            };
                            if event.sample_pos > engine.sample_pos {
                                source.spatial_events.insert(event.sample_pos, spatial);
                            } else {
                                Engine::start_source_motion(source, spatial);
                            }
                        }
                        if event.gain_db.is_finite() {
                            let gain = 10.0_f32.powf(event.gain_db / 20.0);
                            if event.sample_pos > engine.sample_pos {
                                source.gain_events.insert(
                                    event.sample_pos,
                                    GainEvent {
                                        gain,
                                        ramp: event.ramp_duration,
                                    },
                                );
                            } else {
                                source.target_gain = gain;
                                source.gain = gain;
                            }
                        }
                    }
                }
                let offset = frame.pcm_offset;
                let count = frame.pcm_samples / 2;
                assert!(offset + frame.pcm_samples <= pcm.len() / 4);
                let samples: Vec<f32> = pcm[offset * 4..(offset + frame.pcm_samples) * 4]
                    .chunks_exact(4)
                    .map(|bytes| f32::from_le_bytes(bytes.try_into().unwrap()))
                    .collect();
                let start = frame.sample_pos.max(fixture.start);
                let end = (frame.sample_pos + frame.n as u64).min(fixture.end);
                let skip = (start - frame.sample_pos) as usize;
                for (index, id) in [12_u32, 14_u32].iter().enumerate() {
                    let source = engine.sources.get_mut(&format!("Obj_{id}")).unwrap();
                    let channel: Vec<f32> = (0..count).map(|i| samples[i * 2 + index]).collect();
                    source.samples.write(
                        engine.sample_pos,
                        start,
                        &channel[skip..skip + (end - start) as usize],
                    );
                }
                let mut block = vec![0.0_f32; frame.n * 2];
                engine.render_into(&mut block, 2);
                output.extend_from_slice(&block[..((end - start) as usize * 2)]);
                if engine.sample_pos >= fixture.end {
                    break;
                }
            }
            output
        };
        let rms = |pcm: &[f32], start_sec: f32, end_sec: f32| {
            let start = ((start_sec * SAMPLE_RATE as f32) as u64).saturating_sub(fixture.start)
                as usize
                * 2;
            let end =
                ((end_sec * SAMPLE_RATE as f32) as u64).saturating_sub(fixture.start) as usize * 2;
            let slice = &pcm[start.min(pcm.len())..end.min(pcm.len())];
            (slice.iter().map(|x| (*x as f64) * (*x as f64)).sum::<f64>()
                / slice.len().max(1) as f64)
                .sqrt()
        };
        for wet in [0.0_f32, 0.04] {
            let dry = render(false, wet);
            let room = render(true, wet);
            eprintln!(
                "Dolby Shizuku wet={wet:.2} 130-154 rms dry={:.6} room={:.6} ratio={:.2}dB; 156-158 dry={:.6} room={:.6} ratio={:.2}dB",
                rms(&dry, 130.0, 154.0),
                rms(&room, 130.0, 154.0),
                20.0 * (rms(&room, 130.0, 154.0) / rms(&dry, 130.0, 154.0))
                    .max(1e-12)
                    .log10(),
                rms(&dry, 156.0, 158.0),
                rms(&room, 156.0, 158.0),
                20.0 * (rms(&room, 156.0, 158.0) / rms(&dry, 156.0, 158.0))
                    .max(1e-12)
                    .log10()
            );
        }
    }

    #[test]
    #[ignore = "offline A/B of Symbol III Obj_19 at ADM [1,0,1]"]
    fn diagnose_symbol_height_postmix_matrix() {
        let pcm_path = std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("../../tmp/symbol-height-current/Obj_19.f32");
        let pcm_bytes = std::fs::read(pcm_path).unwrap();
        let pcm: Vec<f32> = pcm_bytes
            .chunks_exact(4)
            .map(|b| f32::from_le_bytes(b.try_into().unwrap()))
            .collect();
        let start = 90 * 48_000usize;
        let frames = 6 * 48_000usize;
        assert!(start + frames <= pcm.len());
        for directory in ["hrtf-dense", "hrtf-h13-dense"] {
            for wet in [0.0_f32, 0.04] {
                let path = std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR"))
                    .join("../desktop/native-renderer/hrtf-assets")
                    .join(directory)
                    .join("hrtf-set.json");
                let mut engine = Engine::new(48_000, 2);
                engine
                    .replace_hrtf(hrtf::NativeHrtfSet::load_calibrated(&path).unwrap(), wet)
                    .unwrap();
                engine.set_program_codec("eac3".into());
                engine.set_directional_hrtf(true);
                engine.output_active = true;
                engine.paused = false;
                engine.sample_pos = start as u64;
                let mut source = Source {
                    kind: SourceKind::Object,
                    object_id: Some(19),
                    gain: 1.0,
                    target_gain: 1.0,
                    availability: 1.0,
                    availability_target: 1.0,
                    position: [1.0, 0.0, 1.0],
                    ..Source::default()
                };
                source
                    .samples
                    .write(start as u64, start as u64, &pcm[start..start + frames]);
                engine.sources.insert("obj:19".into(), source);
                engine.route_source_now("obj:19", 0).unwrap();
                engine.set_direct_objects(true).unwrap();
                let mut output = vec![0.0_f32; frames * 2];
                engine.render_into(&mut output, 2);
                let rms = |from: usize, to: usize| {
                    let slice = &output[from * 2..to * 2];
                    (slice.iter().map(|v| (*v as f64) * (*v as f64)).sum::<f64>()
                        / slice.len().max(1) as f64)
                        .sqrt()
                };
                let left = output
                    .iter()
                    .step_by(2)
                    .map(|v| (*v as f64) * (*v as f64))
                    .sum::<f64>();
                let right = output
                    .iter()
                    .skip(1)
                    .step_by(2)
                    .map(|v| (*v as f64) * (*v as f64))
                    .sum::<f64>();
                eprintln!(
                    "Symbol {directory} Obj_19 wet={wet:.2} total_rms={:.8} L/R={:.2}dB/{:.2}dB windows=[{:.8},{:.8},{:.8},{:.8},{:.8},{:.8}]",
                    rms(0, frames),
                    10.0 * (left / right.max(1e-30)).log10(),
                    10.0 * (right.max(1e-30)).log10(),
                    rms(0, 48_000),
                    rms(48_000, 96_000),
                    rms(96_000, 144_000),
                    rms(144_000, 192_000),
                    rms(192_000, 240_000),
                    rms(240_000, 288_000)
                );
                std::fs::write(
                    std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR"))
                        .join(format!("../../tmp/symbol-obj19-wet-{wet:.2}.f32")),
                    output
                        .iter()
                        .flat_map(|v| v.to_le_bytes())
                        .collect::<Vec<_>>(),
                )
                .unwrap();
            }
        }
    }

    #[test]
    #[ignore = "offline full-mix masking A/B of Symbol III Obj_19"]
    fn diagnose_symbol_height_full_mix_masking() {
        const START: usize = 94 * 48_000;
        const FRAMES: usize = 6 * 48_000;
        let root = std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("../../tmp/symbol-height-current");
        let positions: &[(u32, [f32; 3])] = &[
            (10, [-1.0, 0.77, 0.0]),
            (11, [1.0, 0.77, 0.0]),
            (12, [-1.0, 1.0, 0.0]),
            (13, [-1.0, 0.0, 0.0]),
            (14, [1.0, 1.0, 0.0]),
            (15, [-1.0, -1.0, 0.0]),
            (16, [1.0, 0.0, 0.0]),
            (17, [-1.0, 0.0, 1.0]),
            (18, [1.0, -1.0, 0.0]),
            (19, [1.0, 0.0, 1.0]),
            (20, [-1.0, 0.1, 0.0]),
            (21, [1.0, 0.1, 0.0]),
        ];
        let load_pcm = |id: u32| -> Vec<f32> {
            let bytes = std::fs::read(root.join(format!("Obj_{id}.f32"))).unwrap();
            bytes
                .chunks_exact(4)
                .map(|b| f32::from_le_bytes(b.try_into().unwrap()))
                .collect()
        };
        let render = |only: Option<u32>| {
            let path = std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR"))
                .join("../desktop/native-renderer/hrtf-assets/hrtf/hrtf-set.json");
            let mut engine = Engine::new(48_000, 2);
            engine
                .replace_hrtf(hrtf::NativeHrtfSet::load_calibrated(&path).unwrap(), 0.0)
                .unwrap();
            engine.set_program_codec("eac3".into());
            engine.set_directional_hrtf(true);
            engine.output_active = true;
            engine.paused = false;
            engine.sample_pos = START as u64;
            for &(id, position) in positions {
                if only.is_some_and(|wanted| wanted != id) {
                    continue;
                }
                let mut source = Source {
                    kind: SourceKind::Object,
                    object_id: Some(id),
                    gain: 1.0,
                    target_gain: 1.0,
                    availability: 1.0,
                    availability_target: 1.0,
                    position,
                    ..Source::default()
                };
                let pcm = load_pcm(id);
                source
                    .samples
                    .write(START as u64, START as u64, &pcm[START..START + FRAMES]);
                let key = format!("obj:{id}");
                engine.sources.insert(key.clone(), source);
                engine.route_source_now(&key, 0).unwrap();
            }
            engine.set_direct_objects(true).unwrap();
            let mut output = vec![0.0_f32; FRAMES * 2];
            engine.render_into(&mut output, 2);
            output
        };
        let full = render(None);
        let solo = render(Some(19));
        let others = render(Some(10));
        let rms = |pcm: &[f32], from: usize, to: usize| {
            let slice = &pcm[from * 2..to * 2];
            (slice.iter().map(|v| (*v as f64) * (*v as f64)).sum::<f64>()
                / slice.len().max(1) as f64)
                .sqrt()
        };
        eprintln!(
            "Symbol full mix rms all={:.8}/{:.8}/{:.8} solo19={:.8}/{:.8}/{:.8} oneOther={:.8}/{:.8}/{:.8}",
            rms(&full, 0, 96_000),
            rms(&full, 96_000, 192_000),
            rms(&full, 192_000, 288_000),
            rms(&solo, 0, 96_000),
            rms(&solo, 96_000, 192_000),
            rms(&solo, 192_000, 288_000),
            rms(&others, 0, 96_000),
            rms(&others, 96_000, 192_000),
            rms(&others, 192_000, 288_000)
        );
    }
}

#[cfg(test)]
mod head_tracking_bed_regression {
    use super::*;
    #[test]
    fn bed_center_follows_inverse_head_rotation_and_lfe_stays_fixed() {
        let solver = vbap::VbapSolver::with_layout(vbap::LayoutId::Dolby7_1_4);
        for degrees in [-90.0_f32, -45.0, 45.0, 90.0] {
            let a = degrees.to_radians();
            let q = [0.0, 0.0, (a / 2.0).sin(), (a / 2.0).cos()];
            let bed = bed_route_with_head("C", &solver, Some(q));
            let expected = solver.pan([a.sin(), a.cos(), 0.0], 0.0);
            for (actual, expected) in bed.buses.iter().zip(expected) {
                assert!((actual - expected).abs() < 1e-5);
            }
            let lfe = bed_route_with_head("LFE", &solver, Some(q));
            assert_eq!(lfe.lfe, 1.0);
            assert_eq!(lfe.buses, [0.0; vbap::MAX_BUS_COUNT]);
        }
        assert_eq!(
            bed_route_with_head("C", &solver, None).buses,
            bed_route("C", &solver).buses
        );
    }
}

#[cfg(test)]
mod shared_hrtfhq_tests;

#[cfg(test)]
mod hrtfhq_depth_probe;

#[cfg(test)]
mod av3a_makeup_classification_tests {
    use super::*;
    #[test]
    fn genuine_av3a_stereo_has_no_immersive_makeup_but_beds_and_objects_do() {
        let mut e = Engine::new(48000, 2);
        e.program_enabled = true;
        e.set_program_codec("av3a".into());
        for id in ["bed:L", "bed:R"] {
            e.sources.insert(
                id.into(),
                Source {
                    kind: SourceKind::Bed,
                    object_id: None,
                    ..Default::default()
                },
            );
        }
        e.refresh_programme_output_makeup(true);
        assert_eq!(e.programme_output_makeup.target_db(), 0.);
        e.sources.insert(
            "bed:C".into(),
            Source {
                kind: SourceKind::Bed,
                object_id: None,
                ..Default::default()
            },
        );
        e.refresh_programme_output_makeup(true);
        assert_eq!(e.programme_output_makeup.target_db(), 1.8);
        for codec in ["alac", "mp3"] {
            e.set_program_codec(codec.into());
            e.refresh_programme_output_makeup(true);
            assert_eq!(e.programme_output_makeup.target_db(), 0.);
        }
        e.sources.clear();
        e.sources.insert(
            "obj:7".into(),
            Source {
                kind: SourceKind::Object,
                object_id: Some(7),
                ..Default::default()
            },
        );
        e.set_program_codec("av3a".into());
        e.refresh_programme_output_makeup(true);
        assert_eq!(e.programme_output_makeup.target_db(), 1.8);
    }
}

#[cfg(test)]
mod spatial_headroom_tests;

#[cfg(test)]
mod spatial_presentation_tests;
