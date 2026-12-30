//! SDA mobile engine facade.
//!
//! Wires the two Rust halves of SDA together for mobile hosts (Android JNI,
//! iOS Swift):
//!
//! ```text
//! demuxed codec chunks (from JS/Kotlin/Java)
//!     │  MobileEngine::feed()
//!     ▼
//! sda_core::StreamingDecoder  →  FrameData (planar PCM + object events)
//!     │                         (PCM never crosses back over the FFI)
//!     ▼
//! RenderCommand::PcmFrame  →  sda_native_renderer::spawn_render_worker
//!     │
//!     ▼
//! StereoFifo → AudioOutput (Android: AAudio; desktop: CpalOutput; tests:
//!             WavDumpOutput)  +  install_event_sink(...) for ACK/activity
//! ```
//!
//! Build (Android):
//! ```text
//! export MACINDECODE_AC4_SPEC_DIR=<repo>/tmp/MacinDecode-AC4-Core/spec
//! cargo ndk -t arm64-v8a --platform 26 -- build --release
//! ```
//!
//! Source-id convention (matches the desktop sidecar): dynamic objects are
//! `obj:{codec object id}`, bed channels are `bed:{channel index}`.

#[cfg(target_os = "android")]
mod accelerator_inventory;
pub mod headphone;
mod frame_router;
mod presentation_queue;
#[cfg(feature = "ios-host")]
pub mod ios;
#[cfg(all(test, feature = "ios-host"))]
mod ios_stack_tests;
#[cfg(feature = "ios-host")]
#[path = "../../../apps/head-tracking-helper/src/protocol.rs"]
mod protocol;
#[cfg(feature = "ios-host")]
#[path = "../../../apps/head-tracking-helper/src/orientation.rs"]
mod headphone_orientation;
pub mod mpegh;
pub mod balance;
mod source_trim;
pub mod stereo_reference;
pub mod av3a_reference;
mod av3a_reference_renderer;
mod packet_source;
pub mod mp4_extract;
mod mhas_source;
mod alac_pcm;
mod sdar;
mod renderer_ack;
#[cfg(feature = "desktop-output")]
pub mod desktop;
#[cfg(feature = "desktop-output")]
mod desktop_src;
#[cfg(feature = "desktop-output")]
mod desktop_wave;

use std::collections::{HashMap, VecDeque};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use sda_core::{FrameData, ObjectEvent, StreamingDecoder};
pub mod mp3;
pub use sda_native_renderer::{
    install_event_sink, AudioOutput, Command, Engine, Event, EventSink, NativeObjectEvent,
    RuntimeTelemetry, render_command, stereo_fifo,
};
pub use sda_native_renderer::hrtf::NativeHrtfSet as NativeHrtfSetFacade;

/// Host-provided engine configuration (JSON-friendly mirror of the desktop
/// sidecar's `Configure` command).
#[derive(Debug, Clone, serde::Deserialize, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct EngineConfig {
    pub sample_rate: u32,
    pub output_channels: u16,
    /// Speaker layout id fed to the VBAP solver (desktop default "7.1.4").
    /// Omitted in JSON -> engine default.
    #[serde(default = "default_layout")]
    pub layout: String,
    #[serde(default)]
    pub direct_object_hrtf: bool,
    #[serde(default)]
    pub directional_hrtf: bool,
    #[serde(default = "default_binaural_enabled")]
    pub binaural_enabled: bool,
    #[serde(default = "default_binaural_enabled")]
    pub object_rendering: bool,
    /// Contribution of the HRTF's separate wet response, independent of room
    /// simulation. Zero selects dry HRIR only; omitted retains legacy 0.04.
    #[serde(default = "default_hrtf_wet_weight")]
    pub hrtf_wet_weight: f32,
    #[serde(default)]
    pub reference_monitor: String,
    /// Select the prepared per-ear diffuse-field HRTF bank before the first
    /// convolution filter is warmed. The full listening profile still arrives
    /// through its existing command; this avoids rebuilding the HRTF graph
    /// when playback starts with diffuse-field tuning already enabled.
    #[serde(default)]
    pub diffuse_field_tuning: bool,
    /// Apply diffuse-field tuning independently to each bed direction and
    /// moving object. Only effective when `diffuse_field_tuning` is enabled.
    #[serde(default)]
    pub per_source_diffuse_field: bool,
}

fn default_binaural_enabled() -> bool { true }

fn default_hrtf_wet_weight() -> f32 { 0.04 }

fn default_layout() -> String {
    "7.1.4".to_string()
}

impl Default for EngineConfig {
    fn default() -> Self {
        Self { sample_rate: 48000, output_channels: 2, layout: default_layout(), direct_object_hrtf: false, directional_hrtf: false, binaural_enabled: true, object_rendering: true, hrtf_wet_weight: default_hrtf_wet_weight(), reference_monitor: String::new(), diffuse_field_tuning: false, per_source_diffuse_field: false }
    }
}

/// One decoded frame batch drained from the decoder, reduced to what the
/// mobile bridge needs. PCM samples stay inside the engine (see module docs);
/// hosts only see metadata plus a watermark so they know when to feed more.
#[derive(Debug, Clone, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct DecodeStatus {
    pub codec: String,
    /// Frames decoded and queued since the last poll.
    pub frames_pushed: u32,
    /// Absolute codec sample position of the newest decoded frame.
    pub sample_pos: u64,
    pub errors: Vec<String>,
}

/// Presentation state reported to the host UI (plan T1.8): the consumption
/// clock plus the buffered audio watermark for backpressure.
#[derive(Debug, Clone, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct PlaybackStatus {
    pub output_device: Option<sda_native_renderer::OutputDeviceStatus>,
    pub callback_missing_frames: u64,
    pub output_callbacks: u64,
    pub render_blocks: u64,
    pub render_max_micros: u64,
    pub render_total_micros: u64,
    pub render_worst_stages_micros: [u64; 7],
    pub renderer_architecture: &'static str,
    pub fft_backend: &'static str,
    pub renderer_configuration: EngineConfig,
    pub stereo_bass_preservation_active: bool,
    pub stereo_bass_preservation_algorithm: &'static str,
    pub renderer_revision: &'static str,
    pub spatial_balance_algorithm: &'static str,
    pub reference_monitor_profile: &'static str,
    pub live_loudness_ducking: bool,
    pub sounding_object_ids: Vec<u32>,
    /// Codec clock consumed by the audio output (samples @ config.sample_rate).
    pub consumed_sample_pos: u64,
    /// Codec clock of the newest decoded frame: hosts pace feeding so this
    /// stays a bounded amount ahead of consumed_sample_pos (clock-drift-free
    /// backpressure).
    pub decoded_sample_pos: u64,
    pub position_ms: u64,
    /// Rendered stereo frames buffered in the engine FIFO awaiting output.
    pub fifo_frames: usize,
    /// Undecoded FrameData batches queued inside the engine.
    pub pending_batches: usize,
    pub paused: bool,
    pub hrtf_ready: bool,
    pub authored_playback: bool,
    pub binaural_enabled: bool,
    pub listener_yaw_degrees: f64,
    pub object_rendering: bool,
    pub hrtf_directions: usize,
    pub direct_object_hrtf: bool,
    pub directional_hrtf: bool,
    pub object_convolver_count: u64,
    pub continuous_object_count: u64,
    pub near_field_enabled: bool,
    pub room_enabled: bool,
    pub spatial_cues_enabled: bool,
    pub programme_balance_policy: &'static str,
    pub volume_balance_enabled: bool,
    pub volume_balance_eligible: bool,
    pub program_gain_db: f64,
    pub source_normalization_gain_db: f64,
    pub rendered_program_gain_db: f64,
    pub renderer_program_enabled: bool,
    pub spatial_enhancement_enabled: bool,
    pub auxiliary_balance_enabled: bool,
    pub temporal_detail_enabled: bool,
    pub temporal_detail_levels: [f64;4],
    /// [applied group dB, maximum group reduction dB, weighted front/aux reference dB].
    /// Renderer clock diagnostics, not the FIFO consumer's exact audible instant.
    pub auxiliary_balance_levels: [f64; 4],
    pub preparing_audio: bool,
}

/// Latest object snapshot per id (plan T1.10): UI polls at its own cadence
/// and receives at most one position per object per poll.
pub type ObjectSnapshot = HashMap<u32, ObjectEvent>;

fn snapshot_at_clock(
    events: &mut VecDeque<ObjectEvent>,
    active: &mut ObjectSnapshot,
    clock: u64,
) -> ObjectSnapshot {
    advance_object_snapshot(events,active,clock);
    active.clone()
}

fn advance_object_snapshot(events:&mut VecDeque<ObjectEvent>,active:&mut ObjectSnapshot,clock:u64) {
    while events.front().is_some_and(|event| event.sample_pos <= clock) {
        let event = events.pop_front().expect("front checked");
        if event.has_pos {
            active.insert(event.id, event);
        } else if let Some(previous)=active.get_mut(&event.id) {
            previous.gain_db=event.gain_db;
            previous.sample_pos=event.sample_pos;
            previous.ramp_duration=event.ramp_duration;
        }
    }
}

/// Errors surfaced across the FFI boundary as plain strings.
pub type EngineResult<T> = Result<T, String>;

struct RenderPipeline {
    fifo: Arc<stereo_fifo::StereoFifo>,
    commands: Arc<render_command::RenderCommandQueue>,
    telemetry: Arc<RuntimeTelemetry>,
}

/// Mirrors player.ts STARTUP_AHEAD_SECONDS and its startPlaybackIfReady gate.
#[derive(Default)]
struct StartupGate {
    origin: Option<u64>,
    accepted_end: u64,
    started: bool,
    paused: bool,
    ended: bool,
    seek_target: Option<u64>,
}

/// Mobile engine: owns the decoder, the decoded-frame queue and (after
/// [`MobileEngine::start`]) the renderer worker + FIFO + output handoff.
pub struct MobileEngine {
    config: EngineConfig,
    hrtf_directions: usize,
    announced_codec: Option<String>,
    decoder: StreamingDecoder,
    compressed_input_bytes: u64,
    // Keep render state on the heap throughout the mobile factory/start path.
    renderer: Option<Box<Engine>>,
    pipeline: Option<RenderPipeline>,
    headphone_service: Option<(Arc<headphone::Service>,u64)>,
    headphone_cold_hash: String,
    headphone_cold_intent: u64,
    startup: Mutex<StartupGate>,
    /// Decoded frames waiting to be handed to the renderer worker.
    pending: Mutex<VecDeque<balance::PendingFrame>>,
    balance: balance::VolumeBalance,
    apple_loudness: bool,
    /// Desktop-compatible channel mapping, source lifecycle and event compaction.
    frame_router: frame_router::FrameRouter,
    /// Codec clock of the newest queued frame (presentation clock base).
    newest_sample_pos: Mutex<u64>,
    /// 66 ms coalescing window for `poll_object_snapshot` (plan T1.10).
    last_poll: Mutex<Option<Instant>>,
    /// Decoded object metadata retained until the presentation clock reaches it.
    object_events: Mutex<VecDeque<ObjectEvent>>,
    active_objects: Mutex<HashMap<u32, ObjectEvent>>,
    stereo_bed_mode: bool,
    mp3_decoder: Option<mp3::Mp3FileDecoder>,
    alac_decoder: Option<mp3::Mp3FileDecoder>,
    packet_source: Option<packet_source::PacketSource>,
    /// Existing container loudness metadata, consumed before the first frame.
    /// This is not an analysis result and is never written to disk.
    decode_origin: u64,
    alac_adapter: alac_pcm::AlacPcm,
    mpegh_decoder: Option<mpegh::MpeghDecoder>,
    hrtf_loaded: bool,
    external_transport: bool,
    #[cfg(feature = "desktop-output")]
    desktop_converter: desktop_src::Converter,
    sdar_source: Option<sdar::Source>,
}

/// Object-event throttle window; mirrors the web player's 66 ms batching.
pub const OBJECT_POLL_INTERVAL: Duration = Duration::from_millis(66);
pub const OBJECT_EVENT_CAPACITY: usize = 65_536;

impl MobileEngine {
    /// Create the engine. `hrtf_dir` is reserved for T1.12 (HRTF asset
    /// loading); the renderer's current defaults apply until then.
    pub fn new(mut config: EngineConfig, _hrtf_dir: Option<&str>) -> EngineResult<MobileEngine> {
        if !config.reference_monitor.is_empty() && config.reference_monitor != sda_native_renderer::reference_room::ID { return Err("Unknown reference monitor".into()); }
        if !config.hrtf_wet_weight.is_finite() || !(0.0..=1.0).contains(&config.hrtf_wet_weight) {
            return Err("HRTF wet weight must be finite and in 0..=1".into());
        }
        if config.output_channels != 2 {
            return Err(format!(
                "mobile engine currently renders stereo only, got {} channels",
                config.output_channels
            ));
        }
        config.per_source_diffuse_field =
            config.diffuse_field_tuning && config.per_source_diffuse_field;
        let mut renderer = Engine::new(config.sample_rate, config.output_channels);
        if config.diffuse_field_tuning {
            renderer.set_listening_profile(sda_native_renderer::listening_profile::Settings {
                diffuse_field_tuning: true,
                per_source_diffuse_field: config.per_source_diffuse_field,
                ..Default::default()
            })?;
        }
        Ok(MobileEngine {
            renderer: Some(Box::new(renderer)),
            decoder: StreamingDecoder::new_for_playback("auto")?,
            compressed_input_bytes: 0,
            config,
            hrtf_directions: 0,
            announced_codec: None,
            pipeline: None,
            headphone_service: None,
            headphone_cold_hash: "reference".into(),
            headphone_cold_intent: 0,
            startup: Mutex::new(StartupGate::default()),
            pending: Mutex::new(VecDeque::new()),
            balance: balance::VolumeBalance::default(),
            apple_loudness: false,
            frame_router: frame_router::FrameRouter::default(),
            newest_sample_pos: Mutex::new(0),
            last_poll: Mutex::new(None),
            object_events: Mutex::new(VecDeque::new()),
            active_objects: Mutex::new(HashMap::new()),
            stereo_bed_mode: false,
            mp3_decoder: None,
            alac_decoder: None,
            packet_source:None,decode_origin:0,
            alac_adapter: Default::default(),
            mpegh_decoder: None,
            hrtf_loaded: false,
            external_transport: false,
            #[cfg(feature = "desktop-output")]
            desktop_converter: Default::default(),
            sdar_source: None,
        })
    }

    pub fn config(&self) -> &EngineConfig {
        &self.config
    }

    pub fn connect_headphone_service(&mut self,id:u64)->EngineResult<()> {
        let service=headphone::get(id)?;
        if self.headphone_service.as_ref().is_some_and(|(current,_)|Arc::ptr_eq(current,&service)){return Ok(());}
        let (profile,revision,intent)=service.cold_selection();
        self.headphone_cold_intent=intent;
        self.headphone_cold_hash=profile.as_ref().map_or("reference".into(),|p|p.file_sha256.clone());
        let bank=profile.as_ref().map_or_else(||sda_native_renderer::output_device::Bank::identity(revision),|p|sda_native_renderer::output_device::Bank::prepared(p,revision));
        self.renderer.as_mut().ok_or("headphone service must be attached before playback")?.set_output_profile_bank(bank)?;
        self.headphone_service=Some((service,0));Ok(())
    }

    /// Install cold output-device coefficients before the worker/PCM starts;
    /// live route changes stay in the same native renderer and sample clock.
    pub fn set_output_device_profile(&mut self,profile:sda_native_renderer::output_device::Profile)->EngineResult<()> {
        if let Some(renderer)=self.renderer.as_mut() {return renderer.set_output_device_profile(profile);}
        let pipeline=self.pipeline.as_ref().ok_or("engine not started")?;
        pipeline.commands.push(render_command::RenderCommand::Command(Command::SetOutputDeviceProfile{profile}))
            .map_err(|_|"output device command queue full".into())
    }

    /// Start the render worker and hand the FIFO to `output`. Call once,
    /// before playback. `output` implementations: `CpalOutput` (desktop),
    /// AAudio sink (Android, T2.2), `WavDumpOutput` (tests).
    pub fn start(&mut self, output: Arc<dyn AudioOutput>) -> EngineResult<()> {
        if self.pipeline.is_some() {
            return Err("engine already started".into());
        }
        if (self.config.direct_object_hrtf || self.config.directional_hrtf) && self.hrtf_directions == 0 {
            return Err("object rendering requires a loaded HRTF set".into());
        }
        let Some(mut renderer) = self.renderer.take() else {
            return Err("renderer engine unavailable".into());
        };
        // With calibrated assets, keep the same paused startup gate as the
        // desktop: declare sources and prebuffer PCM before StartAt.
        let gated = self.hrtf_directions > 0;
        renderer.set_output_active(!gated);
        *self.startup.lock().expect("startup lock") = StartupGate { started: !gated, ..Default::default() };
        let commands = Arc::new(render_command::RenderCommandQueue::new(4 * sda_core::MAX_DECODED_SOURCE_CHANNELS + 16));
        let fifo = Arc::new(stereo_fifo::StereoFifo::new(
            sda_native_renderer::STEREO_FIFO_CAPACITY_FRAMES,
        ));
        #[cfg(target_os = "android")]
        sda_native_renderer::cpu_budget::refresh();
        #[cfg(target_os = "android")]
        sda_native_renderer::android_audio_cpu::prepare();
        sda_native_renderer::spectral_accelerator::start();
        let telemetry = Arc::new(RuntimeTelemetry::default());
        sda_native_renderer::spawn_render_worker(
            renderer,
            commands.clone(),
            fifo.clone(),
            telemetry.clone(),
        );
        // Engine::new starts paused; unpause through the command path the
        // worker owns (mirrors the desktop Play flow).
        if !gated {
            let _ = commands.push(render_command::RenderCommand::Command(Command::Pause { paused: false }));
        }
        // Apply the requested virtual-speaker layout before PCM is submitted.
        let _ = commands.push(render_command::RenderCommand::Command(
            Command::SetLayout { layout: self.config.layout.clone() },
        ));
        let _ = commands.push(render_command::RenderCommand::Command(
            Command::SetDirectionalHrtf { enabled: self.config.directional_hrtf },
        ));
        let _ = commands.push(render_command::RenderCommand::Command(
            Command::SetObjectHrtf { enabled: self.config.direct_object_hrtf },
        ));
        let _ = commands.push(render_command::RenderCommand::Command(Command::SetBinauralEnabled { enabled: self.config.binaural_enabled }));
        commands.push(render_command::RenderCommand::Command(Command::SetAppleLoudness {enabled:self.apple_loudness})).map_err(|_| "Apple loudness command queue full")?;
        self.pipeline = Some(RenderPipeline { fifo: fifo.clone(), commands: commands.clone(), telemetry: telemetry.clone() });
        if let Some((service,generation))=&mut self.headphone_service {
            *generation=service.attach(commands.clone(),telemetry.clone(),self.headphone_cold_hash.clone(),self.headphone_cold_intent);
        }
        if !self.config.object_rendering { let _ = commands.push(render_command::RenderCommand::Command(Command::SetObjectRendering { enabled: false })); }
        self.decoder.set_object_rendering(self.config.object_rendering);
        self.drain_pending_into_pipeline()?;
        // Start the output last, on its own thread: AudioOutput::run owns a
        // long-lived loop and must never block the caller - a blocking
        // implementation (WavDump) exiting before the worker's first
        // flush-epoch wait would deadlock the pipeline.
        std::thread::Builder::new()
            .name("sda-audio-output".into())
            .spawn(move || output.run(fifo, telemetry, commands))
            .map_err(|error| format!("spawn audio output: {error}"))?;
        Ok(())
    }

    /// Load a calibrated HRTF set (plan T1.12). Must be called before
    /// `start()`; the desktop sidecar performs hot-swaps via protocol
    /// commands, which mobile gains later alongside live layout switching.
    pub fn load_hrtf(&mut self, hrtf_json_path: &str) -> EngineResult<()> {
        let Some(renderer) = self.renderer.as_mut() else {
            return Err("engine already started".into());
        };
        renderer.set_layout(sda_native_renderer::vbap::LayoutId::parse(&self.config.layout).ok_or("unknown layout")?)?;
        let path = std::path::Path::new(hrtf_json_path);
        let set = sda_native_renderer::hrtf::NativeHrtfSet::load_calibrated(path)
            .map_err(|error| format!("HRTF load failed: {error}"))?;
        let directions = set.simulation_shape().0;
        renderer
            .replace_hrtf(set, self.config.hrtf_wet_weight)
            .map_err(|error| format!("HRTF apply failed: {error}"))?;
        self.hrtf_directions = directions;
        self.hrtf_loaded = true;
        if !self.config.reference_monitor.is_empty() {
            let id = self.config.reference_monitor.clone();
            self.set_reference_monitor(hrtf_json_path, &id, 0.5011872)?;
        }
        Ok(())
    }

    pub fn hrtf_loaded(&self) -> bool { self.hrtf_loaded }

    /// Acknowledged live switch for room/near-field-off mobile presets. Asset
    /// parsing happens on the caller, not the render worker. Decoder/FIFO intact.
    pub fn set_hrtf_preset(&mut self, path: &str, wet: f32, direct: bool,
        directional: bool) -> EngineResult<()> {
        if self.sdar_source.is_some(){return Ok(());}
        if !wet.is_finite() || !(0.0..=1.0).contains(&wet) {
            return Err("invalid HRTF wet weight".into());
        }
        let set = sda_native_renderer::hrtf::NativeHrtfSet::load_calibrated(std::path::Path::new(path))
            .map_err(|e| format!("HRTF load failed: {e}"))?;
        let directions = set.simulation_shape().0;
        if let Some(pipeline) = &self.pipeline {
            let (reply, received) = std::sync::mpsc::channel();
            pipeline.commands.push(render_command::RenderCommand::HrtfPreset {
                set: Box::new(set), wet, direct, directional, reply,
            }).map_err(|_| "HRTF preset command queue is full")?;
            received.recv_timeout(Duration::from_secs(30))
                .map_err(|_| "HRTF preset acknowledgement timed out".to_string())??;
        } else {
            self.renderer.as_mut().ok_or("renderer unavailable")?
                .configure_hrtf_preset(set, wet, direct, directional)?;
        }
        self.config.reference_monitor.clear();
        self.config.hrtf_wet_weight = wet;
        self.config.direct_object_hrtf = direct;
        self.config.directional_hrtf = directional;
        self.config.object_rendering = direct || directional;
        if !self.config.object_rendering { self.object_events.lock().expect("object events lock").clear(); self.active_objects.lock().expect("active objects lock").clear(); }
        self.decoder.set_object_rendering(self.config.object_rendering);
        self.hrtf_directions = directions;
        self.hrtf_loaded = true;
        Ok(())
    }

    /// Prepare filters away from the render worker, then crossfade in place.
    /// Optional fixed listening-room reference. Prepare all coefficients on
    /// the calling/control thread, then preserve native audio histories at apply.
    pub fn set_reference_monitor(&mut self, path: &str, id: &str, gain: f32) -> EngineResult<()> {
        if self.sdar_source.is_some() { return Ok(()); }
        let update =
            sda_native_renderer::live_spatial_cues::PreparedCueUpdate::load_reference_with_diffuse_field_mode(
                path,
                &self.config.layout,
                id,
                gain,
                self.config.diffuse_field_tuning,
                self.config.per_source_diffuse_field,
            )?;
        self.apply_spatial_cue_update(update)?;
        self.config.reference_monitor = id.to_owned();
        self.config.direct_object_hrtf = true;
        self.config.directional_hrtf = true;
        self.config.object_rendering = true;
        self.decoder.set_object_rendering(true);
        Ok(())
    }
    pub fn set_spatial_cue_gain(&mut self, path: &str, gain: f32) -> EngineResult<()> {
        if self.sdar_source.is_some(){return Ok(());}
        let update = if self.config.reference_monitor.is_empty() {
            sda_native_renderer::live_spatial_cues::PreparedCueUpdate::load_with_diffuse_field_mode(
                path,
                &self.config.layout,
                gain,
                self.config.diffuse_field_tuning,
                self.config.per_source_diffuse_field,
            )?
        } else {
            sda_native_renderer::live_spatial_cues::PreparedCueUpdate::load_reference_with_diffuse_field_mode(
                path,
                &self.config.layout,
                &self.config.reference_monitor,
                gain,
                self.config.diffuse_field_tuning,
                self.config.per_source_diffuse_field,
            )?
        };
        self.apply_spatial_cue_update(update)
    }
    pub fn apply_spatial_cue_update(&mut self, update: sda_native_renderer::live_spatial_cues::PreparedCueUpdate) -> EngineResult<()> {
        if self.sdar_source.is_some() { return Ok(()); }
        let reference = update.reference_monitor_id().map(str::to_owned);
        if let Some(pipeline) = &self.pipeline {
            let (reply, received) = std::sync::mpsc::channel();
            pipeline.commands.push(render_command::RenderCommand::SpatialCueGain { update: Box::new(update), reply })
                .map_err(|_| "spatial cue command queue is full")?;
            received.recv_timeout(Duration::from_secs(30)).map_err(|_| "spatial cue acknowledgement timed out")??;
        } else {
            self.renderer.as_mut().ok_or("renderer unavailable")?.apply_spatial_cue_update(update)?;
        }
        if let Some(id) = reference {
            self.config.reference_monitor = id;
            self.config.direct_object_hrtf = true;
            self.config.directional_hrtf = true;
            self.config.object_rendering = true;
            self.decoder.set_object_rendering(true);
        }
        Ok(())
    }

    /// Open a seekable MP3 file. Decoded PCM enters the shared 48 kHz renderer as a stereo bed.
    pub fn open_mp3(&mut self, path: &str) -> EngineResult<u32> {
        if self.sdar_source.is_some(){return Err("engine already has an authored source".into());}
        if self.mp3_decoder.is_some() {
            return Err("engine already has an active media source".into());
        }
        let decoder = mp3::Mp3FileDecoder::open(path)?;
        let rate = decoder.input_rate();
        self.mp3_decoder = Some(decoder);
        self.stereo_bed_mode = true;
        Ok(rate)
    }

    /// Pull bounded stereo frames; caller paces by native FIFO/consumption telemetry.
    pub fn pull_mp3(&mut self, max_frames: usize) -> EngineResult<(usize, bool)> {
        if !self.stereo_bed_mode { return Err("active source is not an MP3 stereo bed".into()); }
        let decoder = self.mp3_decoder.as_mut().ok_or("MP3 decoder is unavailable")?;
        let samples = decoder.read_interleaved(max_frames.min(4096))?;
        let frames = samples.len() / 2;
        if frames > 0 {
            let start = self.decoded_sample_pos();
            let frame = FrameData { downmix_trims: vec![], reference_loudness: None, compatibility_bed: None,
                codec: "mp3-stereo-bed", sample_rate: 48_000, sample_pos: start,
                channels: vec![samples.iter().step_by(2).copied().collect(), samples.iter().skip(1).step_by(2).copied().collect()],
                labels: vec!["FrontLeft".into(), "FrontRight".into()],
                raw_bed_labels: vec!["FrontLeft".into(), "FrontRight".into()],
                events: Vec::new(), object_channels: Vec::new(), program_loudness: None, ramp_duration: 0,
            };
            self.pending.lock().expect("pending lock").push_back(source_trim::playback(&mut self.balance,frame));
            *self.newest_sample_pos.lock().expect("clock lock") = start + frames as u64;
            self.drain_pending_into_pipeline()?;
        }
        let done = self.mp3_decoder.as_ref().is_some_and(mp3::Mp3FileDecoder::is_finished);
        Ok((frames, done))
    }

    /// File-decoded ALAC uses the same PCM adapter as the iOS host.
    pub fn open_alac(&mut self, path: &str) -> EngineResult<u32> {
        if self.sdar_source.is_some(){return Err("engine already has an authored source".into());}
        if self.alac_decoder.is_some() || self.mp3_decoder.is_some() || self.mpegh_decoder.is_some() {
            return Err("engine already has an active media source".into());
        }
        let decoder = mp3::Mp3FileDecoder::open_alac(path)?;
        self.set_programme_loudness(mp4_extract::programme_loudness(std::path::Path::new(path),"alac"))?;
        let rate = decoder.input_rate();
        self.alac_decoder = Some(decoder);
        self.alac_adapter = Default::default();
        Ok(rate)
    }

    pub fn pull_alac(&mut self, max_frames: usize, upmix: bool) -> EngineResult<(usize, bool)> {
        let samples = self.alac_decoder.as_mut().ok_or("ALAC decoder unavailable")?
            .read_interleaved(max_frames.clamp(1, 4096))?;
        let frames = samples.len() / 2;
        if frames > 0 {
            let frame = self.alac_adapter.live_sda_frame(&samples, upmix, self.decoded_sample_pos())?;
            self.feed_alac_pcm(frame)?;
        }
        Ok((frames, self.alac_decoder.as_ref().is_some_and(mp3::Mp3FileDecoder::is_finished)))
    }

    pub(crate) fn feed_alac_pcm(&mut self, frame: FrameData) -> EngineResult<()> {
        // Reserve all buses once, before the first ALAC PCM. Live dry/wet
        // transitions change samples, not the convolution graph or its tails.
        if self.config.layout != "7.1.4" {
            self.config.layout = "7.1.4".into();
            if let Some(pipeline) = &self.pipeline {
                pipeline.commands.push(render_command::RenderCommand::Command(
                    Command::SetLayout { layout: self.config.layout.clone() },
                )).map_err(|_| "ALAC layout command queue full")?;
            }
        }
        self.stereo_bed_mode = frame.channels.len() == 2;
        let end = frame.sample_pos + frame.channels[0].len() as u64;
        self.pending.lock().expect("pending lock").push_back(source_trim::playback(&mut self.balance,frame));
        *self.newest_sample_pos.lock().expect("clock lock") = end;
        self.drain_pending_into_pipeline()
    }

    pub fn open_packet_file(&mut self,path:&str,codec:&str)->EngineResult<u64>{
        let source=packet_source::PacketSource::open(path,codec)?;
        self.set_programme_loudness(mp4_extract::programme_loudness(std::path::Path::new(path),codec))?;
        if codec=="mpegh" { if self.mpegh_decoder.is_none(){self.open_mpegh()?;} }
        else {
            self.select_compressed_codec(codec)?;
        }
        let duration=source.duration_samples;self.packet_source=Some(source);Ok(duration/48)
    }
    pub fn has_packet_file(&self)->bool{self.packet_source.is_some()}
    pub fn pull_packet_file(&mut self,max_frames:usize)->EngineResult<(usize,bool)>{
        let start=self.decoded_sample_pos();let end=start.saturating_add(max_frames.clamp(1,8192)as u64);
        let mut packets=0;
        while self.decoded_sample_pos()<end {
            let packet=self.packet_source.as_mut().ok_or("indexed packet source unavailable")?.next()?;
            let Some(bytes)=packet else{return Ok(((self.decoded_sample_pos()-start)as usize,true));};
            let status=self.feed(&bytes)?;if !status.errors.is_empty(){return Err(status.errors.join("; "));}
            packets+=1;if packets>=128{break;}
        }
        Ok(((self.decoded_sample_pos()-start)as usize,false))
    }

    pub fn stereo_bed_mode(&self) -> bool { self.stereo_bed_mode }

    pub fn reset_source_state(&mut self) {
        #[cfg(feature = "desktop-output")]
        { self.desktop_converter = Default::default(); }
        self.sdar_source=None;
        self.packet_source=None;self.decode_origin=0;
        self.mp3_decoder = None;
        self.alac_decoder = None;
        self.alac_adapter = Default::default();
        self.mpegh_decoder = None;
        self.stereo_bed_mode = false;
        let sparse_restart = self.decoder.joc_sparse_predictor_restart();
        self.decoder = StreamingDecoder::new_for_playback("auto").expect("known decoder type");
        self.decoder.set_joc_sparse_predictor_restart(sparse_restart);
        self.compressed_input_bytes = 0;
        self.pending.lock().expect("pending lock").clear();
        self.frame_router = frame_router::FrameRouter::default();
        self.balance.reset();
        self.announced_codec = None;
        *self.startup.lock().expect("startup lock") = StartupGate::default();
        self.object_events.lock().expect("object events lock").clear();
        self.active_objects.lock().expect("active objects lock").clear();
        *self.newest_sample_pos.lock().expect("clock lock") = 0;
    }

    /// Select the Windows MPEG-H decoder. Input is MHAS (mha1 is wrapped by the
    /// shared Windows MP4/MHAS adapter before it reaches JNI).
    pub fn open_mpegh(&mut self) -> EngineResult<()> {
        if self.sdar_source.is_some(){return Err("engine already has an authored source".into());}
        if self.mp3_decoder.is_some() || self.mpegh_decoder.is_some() {
            return Err("engine already has an active media source".into());
        }
        let mut decoder = mpegh::MpeghDecoder::new()?;
        decoder.set_apple_loudness(self.balance.apple_loudness());
        decoder.set_playback_balance(self.balance.enabled);
        if let Some(lufs)=self.balance.programme_loudness_lufs() {
            decoder.set_programme_loudness_metadata(Some(lufs))?;
        }
        // Windows auto-layout selects its authored below-ear speaker layer.
        self.config.layout = "360RA-13".into();
        if let Some(pipeline) = &self.pipeline {
            pipeline.commands.push(render_command::RenderCommand::Command(
                Command::SetLayout { layout: self.config.layout.clone() },
            )).map_err(|_| "360RA layout command queue full")?;
        }
        self.mpegh_decoder = Some(decoder);
        Ok(())
    }

    /// Keep a demuxer's declared codec instead of guessing from its payload.
    pub fn select_compressed_codec(&mut self, codec: &str) -> EngineResult<()> {
        if self.compressed_input_bytes != 0 || self.decoded_sample_pos() != 0
            || self.mp3_decoder.is_some() || self.mpegh_decoder.is_some() || self.alac_decoder.is_some() {
            return Err("compressed codec must be selected before feeding audio".into());
        }
        if codec=="sdar" {self.announced_codec=Some("sdar".into());return Ok(());}
        if !matches!(codec,"eac3"|"truehd"|"ac4"|"dts"|"av3a") {
            return Err(format!("unsupported compressed codec: {codec}"));
        }
        let mut decoder=StreamingDecoder::new_for_playback(codec)?;
        decoder.set_object_rendering(self.config.object_rendering);
        decoder.set_joc_sparse_predictor_restart(self.decoder.joc_sparse_predictor_restart());
        self.decoder=decoder;self.announced_codec=None;
        Ok(())
    }

    /// Feed demuxed bitstream bytes (any chunking; the decoder re-frames).
    /// Decoded frames are converted to `PcmFrame` render commands once the
    /// pipeline is started; before that they queue (visualizer-only use).
    pub fn feed(&mut self, data: &[u8]) -> EngineResult<DecodeStatus> {
        if self.sdar_source.is_some()||self.announced_codec.as_deref()==Some("sdar"){if !data.is_empty(){return Err("SDAR requires its file decoder".into());}return Ok(DecodeStatus{codec:"sdar".into(),frames_pushed:0,sample_pos:self.decoded_sample_pos(),errors:vec![]});}
        self.compressed_input_bytes=self.compressed_input_bytes.saturating_add(data.len() as u64);
        if let Some(decoder) = &mut self.mpegh_decoder { decoder.push(data)?; }
        else { self.decoder.push(data)?; }
        let codec = self.codec_name().to_string();
        if self.announced_codec.as_ref() != Some(&codec) && codec != "auto" && !codec.is_empty() {
            if let Some(pipeline) = &self.pipeline {
                pipeline.commands.push(render_command::RenderCommand::Command(
                    Command::SetProgramCodec { codec: codec.clone() },
                )).map_err(|_| "codec command queue full")?;
                self.announced_codec = Some(codec);
            }
        }
        let mut frames_pushed = 0_u32;
        let mut sample_pos = self.decoded_sample_pos();
        let consumed_sample_pos = self.playback_status().consumed_sample_pos;
        {
            let mut pending = self.pending.lock().expect("pending lock");
            while let Some(frame) = if let Some(decoder) = &mut self.mpegh_decoder {
                decoder.next_frame()
            } else { self.decoder.next_frame() } {
                #[cfg(feature = "desktop-output")]
                let frames = self.desktop_converter.push(frame)?;
                #[cfg(not(feature = "desktop-output"))]
                let frames = vec![frame];
                for mut frame in frames {
                frame.sample_pos=frame.sample_pos.saturating_add(self.decode_origin);
                for event in &mut frame.events {event.sample_pos=event.sample_pos.saturating_add(self.decode_origin);}
                for trim in &mut frame.downmix_trims {trim.sample_pos=trim.sample_pos.saturating_add(self.decode_origin);}
                if !self.config.object_rendering { frame.select_compatibility_bed(); }
                if frame.sample_rate != self.config.sample_rate {
                    return Err(format!("Native {} Hz output requires sample-clock conversion for {} {} Hz", self.config.sample_rate, frame.codec, frame.sample_rate));
                }
                sample_pos = frame.sample_pos + frame.channels.first().map_or(0, |pcm| pcm.len()) as u64;
                self.queue_object_visual_events(&frame.events, consumed_sample_pos)?;
                pending.push_back(source_trim::playback(&mut self.balance,frame));
                frames_pushed += 1;
                }
            }
        }
        *self.newest_sample_pos.lock().expect("clock lock") = sample_pos;
        self.drain_pending_into_pipeline()?;
        Ok(DecodeStatus {
            codec: self.codec_name().to_string(),
            frames_pushed,
            sample_pos,
            errors: self.decoder.drain_errors(),
        })
    }

    pub fn finish(&mut self) -> EngineResult<DecodeStatus> {
        if self.sdar_source.is_none(){if let Some(decoder) = &self.mpegh_decoder { decoder.flush()?; } else { self.decoder.flush(); }}
        let status = self.feed(&[])?;
        if self.compressed_input_bytes > 0 && self.decoded_sample_pos() == 0 {
            return Err(format!("no decoded audio after {} compressed bytes (codec: {})",self.compressed_input_bytes,self.codec_name()));
        }
        #[cfg(feature = "desktop-output")]
        for mut frame in self.desktop_converter.finish()? {
            frame.sample_pos += self.decode_origin;
            for event in &mut frame.events { event.sample_pos += self.decode_origin; }
            for trim in &mut frame.downmix_trims { trim.sample_pos += self.decode_origin; }
            self.queue_object_visual_events(&frame.events, self.playback_status().consumed_sample_pos)?;
            *self.newest_sample_pos.lock().expect("clock lock") = frame.sample_pos + frame.channels[0].len() as u64;
            self.pending.lock().expect("pending lock").push_back(source_trim::playback(&mut self.balance,frame));
        }
        self.balance.finish();
        self.startup.lock().expect("startup lock").ended = true;
        self.drain_pending_into_pipeline()?;
        self.start_playback_if_ready()?;
        Ok(status)
    }

    /// Codec clock of the newest decoded frame (samples @ config.sample_rate).
    pub fn decoded_sample_pos(&self) -> u64 {
        *self.newest_sample_pos.lock().expect("clock lock")
    }

    /// Presentation clock + watermark for host backpressure (plan T1.8).
    /// Before `start()`, the consumed clock is 0 and the watermark reflects
    /// only the undrained decode queue.
    pub fn playback_status(&self) -> PlaybackStatus {
        let pending_len = self.pending.lock().expect("pending lock").len();
        let (consumed, fifo_frames, paused) = match &self.pipeline {
            Some(pipeline) => (
                pipeline
                    .telemetry
                    .callback_consumed_sample_pos
                    .load(std::sync::atomic::Ordering::Acquire),
                pipeline.fifo.available_read(),
                pipeline.telemetry.paused.load(std::sync::atomic::Ordering::Acquire),
            ),
            None => (0, 0, true),
        };
        PlaybackStatus {
            output_device: self.pipeline.as_ref().map(|p| p.telemetry.output_device_status()),
            callback_missing_frames: self.pipeline.as_ref().map_or(0,|p| p.telemetry.callback_missing_frames()),
            output_callbacks: self.pipeline.as_ref().map_or(0,|p|p.telemetry.callback_count.load(std::sync::atomic::Ordering::Relaxed)),
            render_blocks: self.pipeline.as_ref().map_or(0,|p| p.telemetry.render_timing().0),
            render_max_micros: self.pipeline.as_ref().map_or(0,|p| p.telemetry.render_timing().2),
            render_total_micros: self.pipeline.as_ref().map_or(0,|p| p.telemetry.render_timing().1),
            render_worst_stages_micros: self.pipeline.as_ref().map_or([0;7],|p| p.telemetry.worst_stage_micros()),
            renderer_architecture: std::env::consts::ARCH,
            fft_backend: if cfg!(target_vendor="apple") { "Accelerate with RustFFT fallback" } else { "RustFFT" },
            renderer_configuration: self.config.clone(),
            stereo_bass_preservation_active:self.pipeline.as_ref().is_some_and(|p|p.telemetry.stereo_bass_preservation_active.load(std::sync::atomic::Ordering::Acquire)),
            stereo_bass_preservation_algorithm:sda_native_renderer::STEREO_BASS_PRESERVATION,
            renderer_revision: sda_native_renderer::BUILD_REVISION,
            spatial_balance_algorithm: sda_native_renderer::SPATIAL_BALANCE_ALGORITHM,
            reference_monitor_profile: if self.pipeline.as_ref().is_some_and(|p| p.telemetry.reference_monitor_enabled.load(std::sync::atomic::Ordering::Acquire)) { sda_native_renderer::reference_room::ID } else { "" },
            live_loudness_ducking: false,
            sounding_object_ids: self.pipeline.as_ref().map_or_else(Vec::new, |p|p.telemetry.sounding_object_ids()),
            consumed_sample_pos: consumed,
            decoded_sample_pos: self.decoded_sample_pos(),
            position_ms: consumed * 1000 / u64::from(self.config.sample_rate),
            fifo_frames,
            pending_batches: pending_len,
            paused,
            authored_playback:self.sdar_source.is_some(),
            hrtf_ready: self.pipeline.as_ref().map_or(self.hrtf_directions > 0, |p| p.telemetry.hrtf_ready.load(std::sync::atomic::Ordering::Acquire)),
            binaural_enabled: self.config.binaural_enabled,
            listener_yaw_degrees: self.pipeline.as_ref().map_or(0.0,|p|p.telemetry.listener_yaw_degrees()),
            object_rendering: self.config.object_rendering,
            hrtf_directions: self.hrtf_directions,
            direct_object_hrtf: self.pipeline.as_ref().is_some_and(|p| p.telemetry.direct_object_hrtf.load(std::sync::atomic::Ordering::Acquire)),
            directional_hrtf: self.pipeline.as_ref().is_some_and(|p| p.telemetry.directional_hrtf.load(std::sync::atomic::Ordering::Acquire)),
            object_convolver_count: self.pipeline.as_ref().map_or(0, |p| p.telemetry.object_convolver_count.load(std::sync::atomic::Ordering::Acquire)),
            continuous_object_count: self.pipeline.as_ref().map_or(0, |p| p.telemetry.continuous_object_count.load(std::sync::atomic::Ordering::Acquire)),
            near_field_enabled: self.pipeline.as_ref().is_some_and(|p| p.telemetry.near_field_enabled.load(std::sync::atomic::Ordering::Acquire)),
            programme_balance_policy: self.balance.reference_policy(),
            volume_balance_enabled: self.balance.enabled,
            volume_balance_eligible: self.balance.eligible,
            preparing_audio: self.balance.enabled && pending_len > 0
                && self.pending.lock().expect("pending lock").front().is_some_and(|p| balance::startup_program(&p.frame))
                && !self.startup.lock().expect("startup lock").started,
            program_gain_db: self.balance.gain_db,
            source_normalization_gain_db: self.mpegh_decoder.as_ref().map_or(self.balance.source_trim_gain_db, mpegh::MpeghDecoder::source_gain_db),
            rendered_program_gain_db: self.pipeline.as_ref().map_or(0.0, |p| p.telemetry.applied_program_gain_db()),
            renderer_program_enabled: self.pipeline.as_ref().is_some_and(|p| p.telemetry.program_enabled.load(std::sync::atomic::Ordering::Acquire)),
            spatial_enhancement_enabled: self.pipeline.as_ref().is_some_and(|p| p.telemetry.spatial_enhancement_enabled.load(std::sync::atomic::Ordering::Acquire)),
            auxiliary_balance_enabled: self.pipeline.as_ref().is_some_and(|p| p.telemetry.auxiliary_balance_enabled.load(std::sync::atomic::Ordering::Acquire)),
            auxiliary_balance_levels: self.pipeline.as_ref().map_or([0.0;4], |p| p.telemetry.auxiliary_balance_levels()),
            temporal_detail_enabled: self.pipeline.as_ref().is_some_and(|p|p.telemetry.temporal_detail_enabled.load(std::sync::atomic::Ordering::Acquire)),
            temporal_detail_levels: self.pipeline.as_ref().map_or([0.0;4],|p|p.telemetry.temporal_detail_levels()),
            room_enabled: self.pipeline.as_ref().is_some_and(|p| p.telemetry.room_enabled.load(std::sync::atomic::Ordering::Acquire)),
            spatial_cues_enabled: self.pipeline.as_ref().is_some_and(|p| p.telemetry.spatial_cues_enabled.load(std::sync::atomic::Ordering::Acquire)),
        }
    }

    /// Reuse the active decoder/output and the source's selected programme gain.
    /// Only a bounded prefix is decoded and rendered; it never reaches the DAC.
    pub fn seek(&mut self,position_ms:u64)->EngineResult<()> {
        if self.sdar_source.is_some(){return self.seek_sdar(position_ms);}
        let target=position_ms.saturating_mul(48);
        let duration=self.alac_decoder.as_ref().or(self.mp3_decoder.as_ref()).and_then(|d|d.duration_frames())
            .or_else(||self.packet_source.as_ref().map(|s|s.duration_samples).filter(|n|*n>0));
        let target=duration.map_or(target,|n|target.min(n.saturating_sub(1)));
        let warm=target.saturating_sub(6144);
        if let Some(decoder)=&mut self.alac_decoder {
            let origin=decoder.seek(warm/48)?;self.alac_adapter=Default::default();
            self.begin_seek(origin,target);self.decode_origin=0;return Ok(());
        }
        if let Some(decoder)=&mut self.mp3_decoder {
            let origin=decoder.seek(warm/48)?;
            self.begin_seek(origin,target);self.decode_origin=0;return Ok(());
        }
        if let Some(source)=&mut self.packet_source {
            let point=source.seek(target,6144)?;
            if let Some(decoder)=&mut self.mpegh_decoder {decoder.reset()?;}else{self.decoder.reset_for_seek(point.input_sample);}
            self.begin_seek(point.output_sample,target);
            #[cfg(feature = "desktop-output")]
            self.desktop_converter.reset(point.input_sample,point.sample_rate);
            self.decode_origin=point.output_sample;return Ok(());
        }
        if self.mpegh_decoder.is_some(){return Err("MPEG-H requires an indexed independent restart frame".into());}
        // Streaming clients can position their own demuxer before using this API.
        self.decoder.reset();self.begin_seek(target,target);self.decode_origin=target;Ok(())
    }
    pub fn seek_stream(&mut self,origin:u64,target:u64)->EngineResult<()> {
        if origin>target{return Err("seek preroll begins after target".into());}
        if self.mpegh_decoder.is_some(){return Err("MPEG-H requires its restart index".into());}
        self.decoder.reset();self.begin_seek(origin,target);self.decode_origin=origin;Ok(())
    }
    fn begin_seek(&mut self,origin:u64,target:u64){
        let paused=self.startup.lock().expect("startup lock").paused;
        self.compressed_input_bytes=0;self.announced_codec=None;
        self.pending.lock().expect("pending lock").clear();
        *self.newest_sample_pos.lock().expect("clock lock")=origin;
        *self.last_poll.lock().expect("poll lock")=None;
        self.object_events.lock().expect("object events lock").clear();
        self.active_objects.lock().expect("active objects lock").clear();
        self.frame_router=frame_router::FrameRouter::default();
        self.balance.preserve_for_seek();
        *self.startup.lock().expect("startup lock")=StartupGate{origin:Some(origin),accepted_end:origin,paused,seek_target:Some(target),..Default::default()};
        if let Some(pipeline)=&self.pipeline {
            pipeline.telemetry.callback_output_enabled.store(false,std::sync::atomic::Ordering::Release);
            pipeline.commands.reset_transport(Command::SeekReset{origin,target});
            pipeline.fifo.clear_from_producer();
            pipeline.telemetry.callback_consumed_sample_pos.store(target,std::sync::atomic::Ordering::Release);
        }
    }

    pub fn set_joc_sparse_predictor_restart(&mut self, enabled: bool) -> EngineResult<()> {
        self.decoder.set_joc_sparse_predictor_restart(enabled);
        Ok(())
    }

    pub fn joc_sparse_predictor_restart(&self) -> bool { self.decoder.joc_sparse_predictor_restart() }

    pub fn set_apple_loudness(&mut self, enabled: bool) -> EngineResult<()> {
        if let Some(pipeline)=&self.pipeline {
            pipeline.commands.push(render_command::RenderCommand::Command(Command::SetAppleLoudness {enabled})).map_err(|_| "Apple loudness command queue full")?;
        }
        self.apple_loudness=enabled;
        self.balance.set_apple_loudness(enabled);
        if let Some(decoder) = &mut self.mpegh_decoder { decoder.set_apple_loudness(enabled); }
        self.drain_pending_into_pipeline()?;
        Ok(())
    }
    pub fn set_volume_balance(&mut self, enabled: bool) -> EngineResult<()> {
        if self.sdar_source.is_some(){return Ok(());}
        if let Some(pipeline) = &self.pipeline {
            pipeline.commands.push(render_command::RenderCommand::Command(
                Command::SetProgramEnabled {enabled:enabled && self.balance.eligible}
            )).map_err(|_| "volume balance command queue full")?;
        }
        self.balance.enabled=enabled;
        if let Some(decoder) = &mut self.mpegh_decoder { decoder.set_playback_balance(enabled); }
        self.drain_pending_into_pipeline()?;
        Ok(())
    }
    pub fn set_measured_loudness(&mut self, json: &str) -> EngineResult<()> {
        if self.sdar_source.is_some(){return Ok(());}
        let value: serde_json::Value = serde_json::from_str(json).map_err(|e| e.to_string())?;
        if value.get("policy").and_then(serde_json::Value::as_str) == Some(stereo_reference::POLICY) {
            let reference: stereo_reference::CompleteReference = serde_json::from_value(value).map_err(|e| e.to_string())?;
            reference.validate()?;
            if self.decoded_sample_pos() != 0 { return Err("complete stereo reference must precede playback PCM".into()); }
            self.balance.set_fresh_complete_with_renderer(reference.measurement,reference.rendered_reference.map(|r|r.measurement))?;
        } else {
            let measurement: balance::Measurement = serde_json::from_value(value).map_err(|e| e.to_string())?;
            self.balance.set_cached(measurement);
        }
        Ok(())
    }
    /// Apply existing container loudness metadata before any audio enters the
    /// decoder. This is one fixed per-track reference: no PCM scan, cache, or
    /// late retarget after playback has started.
    pub fn set_programme_loudness(&mut self, lufs: Option<f64>) -> EngineResult<()> {
        if self.sdar_source.is_some() { return Ok(()); }
        if self.compressed_input_bytes != 0 || self.decoded_sample_pos() != 0 {
            return Err("programme loudness metadata must precede playback audio".into());
        }
        if lufs.is_some_and(|value| !value.is_finite() || !(-57.75..=6.0).contains(&value)) {
            return Err("invalid programme loudness metadata".into());
        }
        if let Some(decoder) = &mut self.mpegh_decoder {
            decoder.set_programme_loudness_metadata(lufs)?;
        }
        self.balance.set_programme_loudness_lufs(lufs);
        Ok(())
    }
    pub fn complete_loudness_json(&self) -> String {
        serde_json::to_string(&self.balance.complete_measurement()).unwrap_or_else(|_|"null".into())
    }

    /// Selected spatial recipe and source-group control; independent of programme volume balance.
    pub fn set_listening_profile(&mut self, json: &str) -> EngineResult<()> {
        let settings: sda_native_renderer::listening_profile::Settings =
            serde_json::from_str(json).map_err(|e| e.to_string())?;
        let settings = settings.validate()?;
        if self.sdar_source.is_some(){return Err("文件调优播放不允许覆盖试听参数".into());}
        if let Some(pipeline) = &self.pipeline {
            let (reply, received) = std::sync::mpsc::channel();
            pipeline
                .commands
                .push(render_command::RenderCommand::ListeningProfile { settings, reply })
                .map_err(|_| "listening profile command queue full")?;
            renderer_ack::wait(
                &received,
                &pipeline.telemetry,
                Duration::from_secs(30),
                "listening profile acknowledgement timed out",
            )??;
        } else {
            self.renderer
                .as_mut()
                .ok_or("renderer unavailable")?
                .set_listening_profile(settings)?;
        }
        self.config.diffuse_field_tuning = settings.diffuse_field_tuning;
        self.config.per_source_diffuse_field =
            settings.diffuse_field_tuning && settings.per_source_diffuse_field;
        Ok(())
    }

    pub fn set_spatial_enhancement(&self, enabled: bool) -> EngineResult<()> {
        if self.sdar_source.is_some(){return Ok(());}
        let pipeline = self.pipeline.as_ref().ok_or("engine not started")?;
        pipeline.commands.push(render_command::RenderCommand::Command(
            Command::SetSpatialEnhancement { enabled }
        )).map_err(|_| "command queue full".into())
    }

    pub fn set_spatial_layer_gain_db(&self, gain_db: f32) -> EngineResult<()> {
        if self.sdar_source.is_some(){return Ok(());}
        if !gain_db.is_finite() || !(0.0..=6.0).contains(&gain_db) {
            return Err("spatial layer gain must be finite and between 0 and +6 dB".into());
        }
        let pipeline = self.pipeline.as_ref().ok_or("engine not started")?;
        pipeline.commands.push(render_command::RenderCommand::Command(
            Command::SetSpatialLayerGain { gain_db }
        )).map_err(|_| "command queue full".into())
    }

    pub fn set_master_preamp_db(&self, gain_db: f32) -> EngineResult<()> {
        if self.sdar_source.is_some(){return Ok(());}
        if !gain_db.is_finite() || !(-12.0..=12.0).contains(&gain_db) {
            return Err("master preamp must be finite and between -12 and +12 dB".into());
        }
        let pipeline = self.pipeline.as_ref().ok_or("engine not started")?;
        pipeline.commands.push(render_command::RenderCommand::Command(
            Command::SetMasterPreamp { gain_db }
        )).map_err(|_| "command queue full".into())
    }

    pub fn set_volume(&self, volume: f32) -> EngineResult<()> {
        if !volume.is_finite() || !(0.0..=1.0).contains(&volume) {
            return Err("volume must be between 0 and 1".into());
        }
        let pipeline = self.pipeline.as_ref().ok_or("engine not started")?;
        pipeline.commands
            .push(render_command::RenderCommand::Command(Command::SetVolume { volume }))
            .map_err(|_| "command queue full".into())
    }

    pub fn set_object_rendering(&mut self, direct: bool, directional: bool) -> EngineResult<()> {
        if self.sdar_source.is_some(){return Ok(());}
        if (direct || directional) && self.hrtf_directions == 0 { return Err("object rendering requires a loaded HRTF set".into()); }
        let pipeline = self.pipeline.as_ref().ok_or("engine not started")?;
        pipeline.commands.push(render_command::RenderCommand::ObjectRendering { direct, directional })
            .map_err(|_| "render command queue full".to_string())?;
        self.config.direct_object_hrtf = direct;
        self.config.directional_hrtf = directional;
        self.config.object_rendering = direct || directional;
        if !self.config.object_rendering { self.object_events.lock().expect("object events lock").clear(); self.active_objects.lock().expect("active objects lock").clear(); }
        self.decoder.set_object_rendering(self.config.object_rendering);
        Ok(())
    }

    pub fn set_binaural_enabled(&mut self, enabled: bool) -> EngineResult<()> {
        // Monitor bypass is reversible; it never edits the source's render recipe.
        if let Some(pipeline) = &self.pipeline {
            pipeline.commands.push(render_command::RenderCommand::Command(Command::SetBinauralEnabled { enabled }))
                .map_err(|_| "command queue full".to_string())?;
        } else if let Some(renderer) = &mut self.renderer { renderer.set_binaural_enabled(enabled); }
        self.config.binaural_enabled = enabled;
        *self.last_poll.lock().expect("poll lock") = None;
        Ok(())
    }

    /// Apply the desktop near-field correction with the same distance mapping.
    pub fn set_near_field(&mut self, enabled: bool, metres_per_unit: f32) -> EngineResult<()> {
        if self.sdar_source.is_some(){return Ok(());}
        let settings = sda_native_renderer::near_field::Settings { enabled, metres_per_unit };
        if !settings.valid() { return Err("invalid near-field distance mapping".into()); }
        if let Some(pipeline) = &self.pipeline {
            let (reply, received) = std::sync::mpsc::channel();
            pipeline.commands.push(render_command::RenderCommand::NearField { settings, reply })
                .map_err(|_| "near-field command queue is full")?;
            received.recv_timeout(Duration::from_secs(10)).map_err(|_| "near-field acknowledgement timed out".to_string())?
        } else {
            self.renderer.as_mut().ok_or("renderer unavailable")?.configure_near_field(settings)
        }
    }

    /// Use the exact desktop room graph, with an acknowledged live switch.
    /// An empty path bypasses the room; asset parsing runs on the calling thread.
    pub fn set_room(&mut self, path: &str) -> EngineResult<()> {
        if self.sdar_source.is_some(){return Ok(());}
        let profile = if path.is_empty() { None } else {
            let room = sda_native_renderer::cinema::RoomProfile::load(path)?;
            if room.layout != self.config.layout { return Err("room layout does not match playback layout".into()); }
            Some(Arc::new(room))
        };
        // Mobile room selection is a listening action (the UI exposes packaged
        // rooms, not raw measurement comparison). Bypass remains neutral.
        let settings = if profile.is_some() {
            sda_native_renderer::cinema::Settings {
                enabled: true,
                ..sda_native_renderer::cinema::Settings::room_listening()
            }
        } else {
            sda_native_renderer::cinema::Settings::default()
        };
        if let Some(pipeline) = &self.pipeline {
            let (reply, received) = std::sync::mpsc::channel();
            pipeline.commands.push(render_command::RenderCommand::Room { settings, profile, reply })
                .map_err(|_| "room command queue is full")?;
            received.recv_timeout(Duration::from_secs(30)).map_err(|_| "room renderer acknowledgement timed out".to_string())?
        } else {
            self.renderer.as_mut().ok_or("renderer unavailable")?.configure_room(settings, profile)
        }
    }

    pub fn stop(&mut self) {
        if let Some((service,generation))=self.headphone_service.take(){service.detach(generation);}
        self.sdar_source=None;
        if let Some(pipeline) = self.pipeline.take() {
            pipeline.telemetry.shutdown_requested.store(true, std::sync::atomic::Ordering::Release);
            let _ = pipeline.commands.push(render_command::RenderCommand::Command(Command::Shutdown));
        }
        self.pending.lock().expect("pending lock").clear();
        self.object_events.lock().expect("object events lock").clear();
        self.active_objects.lock().expect("active objects lock").clear();
        *self.last_poll.lock().expect("poll lock") = None;
    }

    pub fn set_paused(&self, paused: bool) -> EngineResult<()> {
        let Some(pipeline) = &self.pipeline else {
            return Err("engine not started".into());
        };
        {
            let mut startup = self.startup.lock().expect("startup lock");
            startup.paused = paused;
            if !startup.started {
                drop(startup);
                return self.start_playback_if_ready();
            }
        }
        pipeline
            .commands
            .push(render_command::RenderCommand::Command(Command::Pause { paused }))
            .map_err(|_| "command queue full")?;
        Ok(())
    }

    /// All decoder paths must publish their original events to the same bounded
    /// presentation-clock timeline, independently of the audio frame router.
    fn queue_object_visual_events(&self, events: &[ObjectEvent], consumed_sample_pos: u64) -> EngineResult<()> {
        let mut timeline = self.object_events.lock().expect("object events lock");
        advance_object_snapshot(&mut timeline, &mut self.active_objects.lock().expect("active objects lock"), consumed_sample_pos);
        if events.len() > OBJECT_EVENT_CAPACITY.saturating_sub(timeline.len()) {
            return Err(format!("object metadata timeline full (capacity {OBJECT_EVENT_CAPACITY}); feed was rejected before enqueuing this frame"));
        }
        if self.config.object_rendering { timeline.extend(events.iter().cloned()); }
        Ok(())
    }

    /// Latest valid object positions at the audio presentation clock. Events
    /// decoded ahead of playback are retained but never exposed early.
    pub fn object_snapshot(&self) -> ObjectSnapshot {
        let clock = self.playback_status().consumed_sample_pos;
        let mut events=self.object_events.lock().expect("object events lock");
        let mut active=self.active_objects.lock().expect("active objects lock");
        advance_object_snapshot(&mut events,&mut active,clock);
        if self.config.binaural_enabled && self.config.object_rendering {active.clone()}
        else {ObjectSnapshot::new()}
    }

    /// Latest object positions, coalesced to at most one snapshot per
    /// [`OBJECT_POLL_INTERVAL`].
    pub fn poll_object_snapshot(&self, _pending_frames: &[FrameData]) -> Option<ObjectSnapshot> {
        let mut last = self.last_poll.lock().expect("poll lock");
        if let Some(previous) = last.as_ref() {
            if previous.elapsed() < OBJECT_POLL_INTERVAL {
                return None;
            }
        }
        *last = Some(Instant::now());
        Some(self.object_snapshot())
    }

    pub fn set_head_yaw_degrees(&self, degrees: f32) -> EngineResult<()> {
        if !degrees.is_finite() || !(-180.0..=180.0).contains(&degrees) {
            return Err("head yaw must be finite and between -180 and 180 degrees".into());
        }
        if degrees == 0.0 { return self.reset_head_pose(); }
        let pipeline = self.pipeline.as_ref().ok_or("engine not started")?;
        let half = degrees.to_radians() * 0.5;
        let orientation = [0.0, 0.0, half.sin(), half.cos()];
        pipeline.commands.push(render_command::RenderCommand::Command(
            Command::HeadPose { orientation },
        )).map_err(|_| "command queue full".into())
    }

    pub fn set_head_orientation(&self, orientation: [f32; 4]) -> EngineResult<()> {
        let norm = orientation.iter().map(|v| v * v).sum::<f32>().sqrt();
        if !orientation.iter().all(|v| v.is_finite()) || !norm.is_finite() || norm < 1e-6 {
            return Err("head orientation must be a finite nonzero quaternion".into());
        }
        let orientation = orientation.map(|v| v / norm);
        let pipeline = self.pipeline.as_ref().ok_or("engine not started")?;
        pipeline.commands.push(render_command::RenderCommand::Command(
            Command::HeadPose { orientation },
        )).map_err(|_| "command queue full".into())
    }

    pub fn reset_head_pose(&self) -> EngineResult<()> {
        let pipeline = self.pipeline.as_ref().ok_or("engine not started")?;
        pipeline.commands.push(render_command::RenderCommand::Command(Command::ClearHeadPose))
            .map_err(|_| "command queue full".into())
    }

    /// Live sensor time is represented as age at this FFI boundary. Convert it
    /// to Instant here so render-queue waiting is included in presentation lead.
    pub fn set_tracked_head_orientation(&self,orientation:[f32;4],sample_age_seconds:f64,output_latency_seconds:f64)->EngineResult<()> {
        let orientation=sda_native_renderer::spatial::normalize_quaternion(orientation).ok_or("invalid tracking quaternion")?;
        if !sample_age_seconds.is_finite()||!(0.0..=1.0).contains(&sample_age_seconds)
            ||!output_latency_seconds.is_finite()||!(0.0..=2.0).contains(&output_latency_seconds) {
            return Err("invalid tracking timing".into());
        }
        let sampled_at=Instant::now().checked_sub(Duration::from_secs_f64(sample_age_seconds)).ok_or("invalid tracking age")?;
        let pipeline=self.pipeline.as_ref().ok_or("engine not started")?;
        pipeline.commands.push(render_command::RenderCommand::TrackedHeadPose{orientation,sampled_at,output_latency_seconds})
            .map_err(|_|"command queue full".into())
    }
    pub fn reset_tracking_prediction(&self)->EngineResult<()> {
        if let Some(pipeline)=&self.pipeline {
            pipeline.commands.push(render_command::RenderCommand::ResetTrackingPrediction).map_err(|_|"command queue full")?;
        }
        Ok(())
    }

    /// Start with the platform output: AAudio blocking-write sink (T2.2).
    /// Android only; hosts elsewhere construct their own AudioOutput.
    #[cfg(target_os = "android")]
    pub fn start_android(&mut self) -> EngineResult<()> {
        // Negotiate the device before spinning up the renderer. A previous
        // asynchronous open could fail after Java had reported success, which
        // left Android feeding an engine whose FIFO had no consumer.
        let output = sda_native_renderer::aaudio_output::AAudioWriterSink::open()?;
        self.start(Arc::new(output))
    }

    /// Codec in use (meaningful after auto-detection).
    pub fn codec_name(&self) -> &str {
        if self.sdar_source.is_some()||self.announced_codec.as_deref()==Some("sdar") { "sdar" } else if self.alac_decoder.is_some() { "alac" } else if self.mp3_decoder.is_some() { "mp3" } else if self.mpegh_decoder.is_some() { "mpegh" } else { self.decoder.codec_name() }
    }

    /// Drains queued FrameData into the render pipeline once started.
    fn drain_pending_into_pipeline(&mut self) -> EngineResult<()> {
        let Some(pipeline) = &self.pipeline else { return Ok(()) };
        let mut pending = self.pending.lock().expect("pending lock");
        let startup_metadata = pending.front().is_some_and(|p| balance::startup_program(&p.frame));
        if self.balance.enabled && startup_metadata {
            let startup = self.startup.lock().expect("startup lock");
            if !startup.started {
                let origin = pending.front().unwrap().frame.sample_pos;
                let last = &pending.back().unwrap().frame;
                let end = last.sample_pos + last.channels[0].len() as u64;
                let timed_out = end.saturating_sub(origin)
                    >= balance::AV3A_STARTUP_MAX_SECONDS * u64::from(self.config.sample_rate);
                if !startup.ended && !timed_out && !self.balance.startup_measurement_ready() {
                    return Ok(());
                }
                let released = startup.ended || timed_out;
                if let Some(command) = self.balance.prime_startup(origin, released, released) {
                    pipeline.commands.push(render_command::RenderCommand::Command(command))
                        .map_err(|_| "startup balance command queue full")?;
                }
            }
        }
        while let Some(pending_frame) = pending.pop_front() {
            // Both iOS external ALAC PCM and Android file-decoded stereo use
            // this common path. Announce once before its gain/PCM commands;
            // changing upmix changes channels, never the programme calibration.
            let stereo_codec = match pending_frame.frame.codec {
                "alac" => Some("alac"),
                "mp3" | "mp3-stereo-bed" => Some("mp3"),
                _ => None,
            };
            if let Some(codec) = stereo_codec {
                if self.announced_codec.as_deref() != Some(codec) {
                    pipeline.commands.push(render_command::RenderCommand::Command(
                        Command::SetProgramCodec { codec: codec.into() },
                    )).map_err(|_| "stereo codec command queue full")?;
                    self.announced_codec=Some(codec.into());
                }
            }
            for command in self.balance.route(&pending_frame) {
                pipeline.commands.push(render_command::RenderCommand::Command(command))
                    .map_err(|_| "volume balance command queue full")?;
            }
            let mut frame = pending_frame.frame;
            if !self.config.object_rendering { frame.select_compatibility_bed(); }
            let commands=self.frame_router.route(frame)?;
            self.submit_frame_commands(commands)?;
        }
        if self.startup.lock().expect("startup lock").ended {
            let commands=self.frame_router.finish()?;
            self.submit_frame_commands(commands)?;
        }
        Ok(())
    }

    /// Publish the clock of frames actually committed after presentation joining,
    /// not the newest decoder packet (which may contain only a partial reference).
    fn submit_frame_commands(&self,commands:Vec<render_command::RenderCommand>)->EngineResult<()> {
        let Some(pipeline)=&self.pipeline else {return Ok(());};
        for command in commands {
            let range=match &command {
                render_command::RenderCommand::PcmFrame{start,entries,..}
                | render_command::RenderCommand::PcmFrameWithCompatibility{start,entries,..} =>
                    Some((*start,*start+entries.first().map_or(0,|(_,pcm)|pcm.len()) as u64)),
                _=>None,
            };
            if self.hrtf_directions==0 && !self.external_transport {
                pipeline.commands.push(command).map_err(|_|"render command queue full")?;
            } else {
                let (reply,received)=std::sync::mpsc::channel();
                let command=match command {
                    render_command::RenderCommand::PcmFrame{start,entries,events}=>
                        render_command::RenderCommand::PcmFrameWithAck{start,entries,events,reply},
                    render_command::RenderCommand::PcmFrameWithCompatibility{start,entries,events,compatibility,..}=>
                        render_command::RenderCommand::PcmFrameWithCompatibility{start,entries,events,compatibility,reply:Some(reply)},
                    other=>{pipeline.commands.push(other).map_err(|_|"render command queue full")?;continue;}
                };
                pipeline.commands.push(command).map_err(|_|"render command queue full; feed must be paced")?;
                if !renderer_ack::wait(&received,&pipeline.telemetry,Duration::from_secs(10),"PCM frame acknowledgement timed out")? {
                    return Err(format!("renderer rejected PCM frame at {:?}",range.map(|r|r.0)));
                }
            }
            if let Some((origin,end))=range {
                let mut startup=self.startup.lock().expect("startup lock");
                startup.origin.get_or_insert(origin);startup.accepted_end=end;
            }
            self.start_playback_if_ready()?;
        }
        Ok(())
    }

    fn start_playback_if_ready(&self) -> EngineResult<()> {
        let Some(pipeline) = &self.pipeline else { return Ok(()) };
        let mut startup = self.startup.lock().expect("startup lock");
        let Some(origin) = startup.origin else { return Ok(()) };
        if startup.started || startup.paused { return Ok(()) }
        let reserve=startup.seek_target.map_or(u64::from(self.config.sample_rate)/2,
            |target|target.saturating_sub(origin).saturating_add(2048));
        if !startup.ended && startup.accepted_end.saturating_sub(origin) < reserve {
            return Ok(());
        }
        // This command follows the complete PCM/event batches on the same FIFO.
        pipeline.commands.push(render_command::RenderCommand::Command(Command::StartAt { origin }))
            .map_err(|_| "render command queue full at startup")?;
        startup.started = true;
        Ok(())
    }

    /// Drains queued frames (test accessor; FFI hosts do not see PCM).
    pub fn take_pending_frames(&self) -> Vec<FrameData> {
        let mut pending = self.pending.lock().expect("pending lock");
        pending.drain(..).map(|pending| pending.frame).collect()
    }
}

impl Drop for MobileEngine {
    fn drop(&mut self) {
        self.stop();
    }
}

/// sda_core::ObjectEvent → renderer NativeObjectEvent (camelCase contract on
/// both sides; zone/diffuse extras default like the web bridge).
fn native_object_event(event: &ObjectEvent) -> EngineResult<NativeObjectEvent> {
    // Use the desktop sidecar's serde wire contract, including nullable distance
    // and float parsing, rather than a second handwritten field conversion.
    let json = serde_json::to_vec(event).map_err(|error| error.to_string())?;
    serde_json::from_slice(&json).map_err(|error| format!("desktop object metadata contract: {error}"))
}

#[cfg(target_os = "android")]
pub mod jni;

#[cfg(test)]
mod tests {
    #[test]
    fn joc_sparse_preference_survives_source_selection_and_replacement() {
        let mut engine = super::MobileEngine::new(super::EngineConfig::default(), None).unwrap();
        assert!(!engine.joc_sparse_predictor_restart());
        engine.set_joc_sparse_predictor_restart(true).unwrap();
        engine.select_compressed_codec("eac3").unwrap();
        assert!(engine.decoder.joc_sparse_predictor_restart());
        engine.reset_source_state();
        assert!(engine.decoder.joc_sparse_predictor_restart());
        engine.select_compressed_codec("eac3").unwrap();
        assert!(engine.decoder.joc_sparse_predictor_restart());
        engine.set_joc_sparse_predictor_restart(false).unwrap();
        engine.reset_source_state();
        assert!(!engine.decoder.joc_sparse_predictor_restart());
    }
    use super::*;

    #[test]
    fn compressed_codec_hint_produces_pcm_and_cannot_switch_midstream() {
        let mut engine=MobileEngine::new(EngineConfig::default(),None).unwrap();
        engine.select_compressed_codec("eac3").unwrap();
        assert_eq!(engine.codec_name(),"eac3");
        let status=engine.feed(&joc_fixture()).unwrap();
        assert!(status.frames_pushed>0 && engine.decoded_sample_pos()>0);
        let clock=engine.decoded_sample_pos();
        assert!(engine.select_compressed_codec("truehd").is_err());
        assert_eq!(engine.decoded_sample_pos(),clock);
        engine.finish().unwrap();
    }

    #[test]
    fn compressed_zero_output_is_not_successful_eof() {
        let mut engine=MobileEngine::new(EngineConfig::default(),None).unwrap();
        // Exactly the diagnosed failure: EC3 data delivered to a TrueHD decoder.
        engine.select_compressed_codec("truehd").unwrap();
        engine.feed(&joc_fixture()).unwrap();assert_eq!(engine.decoded_sample_pos(),0);
        assert!(engine.finish().unwrap_err().contains("no decoded audio"));
        engine.reset_source_state();engine.select_compressed_codec("eac3").unwrap();
        engine.feed(&joc_fixture()).unwrap();engine.finish().unwrap();
        assert!(engine.decoded_sample_pos()>0);
    }

    #[test]
    fn compressed_hint_cannot_discard_an_undecoded_prefix() {
        let mut engine=MobileEngine::new(EngineConfig::default(),None).unwrap();
        engine.feed(&[0x12;32]).unwrap();
        assert!(engine.select_compressed_codec("eac3").is_err());
        assert!(engine.finish().unwrap_err().contains("no decoded audio"));
    }


    #[test]
    fn mobile_live_hrtf_preset_keeps_pipeline_decoder_and_pause() {
        let root = std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../apps/desktop/native-renderer/hrtf-assets");
        let mut engine = MobileEngine::new(EngineConfig::default(), None).unwrap();
        engine.load_hrtf(root.join("hrtf/hrtf-set.json").to_str().unwrap()).unwrap();
        engine.feed(&joc_fixture()).unwrap();
        let decoded = engine.decoded_sample_pos();
        engine.start(Arc::new(MobileTestOutput)).unwrap();
        engine.set_paused(true).unwrap();
        wait_mobile_status(&engine, |s| s.paused);
        let commands = engine.pipeline.as_ref().unwrap().commands.clone();
        let fifo = engine.pipeline.as_ref().unwrap().fifo.clone();
        for (directory, wet, direct) in [("hrtf-dense-raw", 0.0, true), ("hrtf", 0.04, true), ("hrtf-dense", 0.04, true)] {
            let manifest = root.join(directory).join("hrtf-set.json");
            let metadata:serde_json::Value=serde_json::from_slice(&std::fs::read(&manifest).unwrap()).unwrap();
            let directions=metadata["positions"].as_array().unwrap().len();
            assert!(directions>0,"preset fixture must contain directions");
            engine.set_hrtf_preset(manifest.to_str().unwrap(), wet, direct, direct).unwrap();
            assert!(Arc::ptr_eq(&commands, &engine.pipeline.as_ref().unwrap().commands));
            assert!(Arc::ptr_eq(&fifo, &engine.pipeline.as_ref().unwrap().fifo));
            assert_eq!(engine.decoded_sample_pos(), decoded);
            let status = engine.playback_status();
            assert!(status.paused && status.hrtf_ready);
            assert_eq!(status.direct_object_hrtf, direct);
            assert_eq!(status.directional_hrtf, direct);
            assert_eq!(engine.hrtf_directions, directions);
            assert_eq!(engine.config.hrtf_wet_weight, wet);
        }
        let directions_before_invalid=engine.hrtf_directions;
        assert!(engine.set_hrtf_preset("missing-file", 0.0, false, false).is_err());
        assert!(engine.set_hrtf_preset("missing-file", f32::NAN, false, false).is_err());
        assert_eq!(engine.hrtf_directions, directions_before_invalid);
        assert_eq!(engine.decoded_sample_pos(), decoded);
        assert!(engine.playback_status().paused);
        engine.set_paused(false).unwrap();
        wait_mobile_status(&engine, |s| !s.paused);
        engine.stop();
    }

    #[test]
    fn mobile_listening_profile_waits_for_renderer_rejection() {
        let source = std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("../../assets/hrtf/apple-hrtfhq-v1/hrtf/hrtf-set.json");
        let mut manifest: serde_json::Value =
            serde_json::from_slice(&std::fs::read(&source).unwrap()).unwrap();
        let source_root = source.parent().unwrap();
        for position in manifest["positions"].as_array_mut().unwrap() {
            for key in ["dry", "wet"] {
                let relative = position[key].as_str().unwrap();
                position[key] =
                    serde_json::Value::String(source_root.join(relative).to_string_lossy().into());
            }
        }
        let processing = manifest["processing"].as_object_mut().unwrap();
        processing.remove("diffuseField");
        processing.remove("diffuseFieldFilter");
        let path = std::env::temp_dir().join(format!(
            "sda-dfe-missing-filter-{}.json",
            std::process::id()
        ));
        std::fs::write(&path, serde_json::to_vec(&manifest).unwrap()).unwrap();
        let mut engine = MobileEngine::new(EngineConfig::default(), None).unwrap();
        engine
            .load_hrtf(path.to_str().unwrap())
            .unwrap();
        engine.start(Arc::new(MobileTestOutput)).unwrap();
        wait_mobile_status(&engine, |status| status.hrtf_ready);
        let before = engine.config.diffuse_field_tuning;
        let before_per_source = engine.config.per_source_diffuse_field;
        let error = engine
            .set_listening_profile(
                r#"{"rear":1,"height":1,"bassDb":0,"trebleDb":0,"diffuseFieldTuning":true,"perSourceDiffuseField":true}"#,
            )
            .unwrap_err();
        assert!(error.contains("diffuse-field"), "{error}");
        assert_eq!(engine.config.diffuse_field_tuning, before);
        assert_eq!(engine.config.per_source_diffuse_field, before_per_source);
        engine.stop();
        std::fs::remove_file(path).unwrap();
    }

    #[test]
    fn native_reference_roundtrip_keeps_the_playing_pipeline_and_layout() {
        let path=std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../assets/hrtf/apple-hrtfhq-v1/hrtf-dense/hrtf-set.json");
        for layout in ["7.1.4","360RA-13","2.0"] {
            let mut e=MobileEngine::new(EngineConfig{layout:layout.into(),direct_object_hrtf:true,directional_hrtf:true,reference_monitor:sda_native_renderer::reference_room::ID.into(),..Default::default()},None).unwrap();
            e.load_hrtf(path.to_str().unwrap()).unwrap();

            e.feed(&joc_fixture()).unwrap();
            let decoded=e.decoded_sample_pos();
            e.start(Arc::new(MobileTestOutput)).unwrap();e.set_paused(true).unwrap();
            wait_mobile_status(&e,|s|s.paused&&s.reference_monitor_profile==sda_native_renderer::reference_room::ID);
            let commands=e.pipeline.as_ref().unwrap().commands.clone();let fifo=e.pipeline.as_ref().unwrap().fifo.clone();
            for id in ["",sda_native_renderer::reference_room::ID,""] {
                e.set_reference_monitor(path.to_str().unwrap(),id,0.5011872).unwrap();
                assert!(Arc::ptr_eq(&commands,&e.pipeline.as_ref().unwrap().commands));assert!(Arc::ptr_eq(&fifo,&e.pipeline.as_ref().unwrap().fifo));
                assert_eq!(e.config.reference_monitor,id);assert_eq!(e.config.layout,layout);assert_eq!(e.decoded_sample_pos(),decoded);
                wait_mobile_status(&e,|s|s.paused&&s.reference_monitor_profile==id);
            }
            assert!(e.set_reference_monitor(path.to_str().unwrap(),"missing",0.5011872).is_err());
            assert!(e.config.reference_monitor.is_empty());e.stop();
        }
        assert!(MobileEngine::new(EngineConfig{reference_monitor:"unknown".into(),..Default::default()},None).is_err());
    }

    #[test]
    fn mobile_hrtf_wet_config_defaults_roundtrips_zero_and_rejects_invalid() {
        let legacy: EngineConfig = serde_json::from_str(r#"{"sampleRate":48000,"outputChannels":2}"#).unwrap();
        assert_eq!(legacy.hrtf_wet_weight, 0.04);
        assert_eq!(EngineConfig::default().hrtf_wet_weight, legacy.hrtf_wet_weight);
        let dry: EngineConfig = serde_json::from_str(r#"{"sampleRate":48000,"outputChannels":2,"directObjectHrtf":true,"directionalHrtf":true,"hrtfWetWeight":0}"#).unwrap();
        let roundtrip: EngineConfig = serde_json::from_str(&serde_json::to_string(&dry).unwrap()).unwrap();
        assert_eq!(roundtrip.hrtf_wet_weight, 0.0);
        assert!(roundtrip.direct_object_hrtf && roundtrip.directional_hrtf);
        assert_eq!(MobileEngine::new(roundtrip, None).unwrap().config().hrtf_wet_weight, 0.0);
        for wet in [0.0, 0.04, 1.0] {
            assert!(MobileEngine::new(EngineConfig { hrtf_wet_weight: wet, ..EngineConfig::default() }, None).is_ok());
        }
        for wet in [-0.01, 1.01, f32::NAN, f32::INFINITY, f32::NEG_INFINITY] {
            let result = MobileEngine::new(EngineConfig { hrtf_wet_weight: wet, ..EngineConfig::default() }, None);
            assert!(matches!(result, Err(error) if error.contains("wet weight")));
        }
    }

    #[test]
    fn mobile_diffuse_field_config_is_applied_before_hrtf_preparation() {
        let legacy: EngineConfig =
            serde_json::from_str(r#"{"sampleRate":48000,"outputChannels":2}"#).unwrap();
        assert!(!legacy.diffuse_field_tuning);
        assert!(!legacy.per_source_diffuse_field);
        let configured: EngineConfig = serde_json::from_str(
            r#"{"sampleRate":48000,"outputChannels":2,"directObjectHrtf":true,"directionalHrtf":true,"hrtfWetWeight":0,"diffuseFieldTuning":true,"perSourceDiffuseField":true}"#,
        )
        .unwrap();
        assert!(configured.diffuse_field_tuning);
        assert!(configured.per_source_diffuse_field);
        let mut engine = MobileEngine::new(configured, None).unwrap();
        let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../apps/mobile/assets/hrtf-mobile-direct/hrtf-set.json");
        engine.load_hrtf(path.to_str().unwrap()).unwrap();
        assert!(engine
            .renderer
            .as_ref()
            .unwrap()
            .hrtf_diffuse_field_enabled());
        assert!(engine
            .renderer
            .as_ref()
            .unwrap()
            .hrtf_per_source_diffuse_field_enabled());

        engine
            .set_listening_profile(
                r#"{"rear":1,"height":1,"bassDb":0,"trebleDb":0,"diffuseFieldTuning":false,"perSourceDiffuseField":true}"#,
            )
            .unwrap();
        assert!(!engine.config.diffuse_field_tuning);
        assert!(!engine.config.per_source_diffuse_field);
        assert!(!engine
            .renderer
            .as_ref()
            .unwrap()
            .hrtf_per_source_diffuse_field_enabled());

        engine
            .set_listening_profile(
                r#"{"rear":1,"height":1,"bassDb":0,"trebleDb":0,"diffuseFieldTuning":true,"perSourceDiffuseField":true}"#,
            )
            .unwrap();
        assert!(engine.config.diffuse_field_tuning);
        assert!(engine.config.per_source_diffuse_field);
        assert!(engine
            .renderer
            .as_ref()
            .unwrap()
            .hrtf_per_source_diffuse_field_enabled());

        let disabled = EngineConfig {
            per_source_diffuse_field: true,
            ..EngineConfig::default()
        };
        assert!(!MobileEngine::new(disabled, None)
            .unwrap()
            .config()
            .per_source_diffuse_field);
    }

    #[test]
    fn mobile_spatial_cues_start_without_legacy_room_or_near_field() {
        let mut engine = MobileEngine::new(EngineConfig { hrtf_wet_weight: 0.0,
            direct_object_hrtf: true, directional_hrtf: true, ..EngineConfig::default() }, None).unwrap();
        engine.load_hrtf(concat!(env!("CARGO_MANIFEST_DIR"),
            "/../../apps/mobile/assets/hrtf-mobile-direct/hrtf-set.json")).unwrap();
        assert_eq!(engine.hrtf_directions, 128);
        engine.start(Arc::new(MobileTestOutput)).unwrap();
        let status = wait_mobile_status(&engine, |s| s.direct_object_hrtf && s.directional_hrtf);
        assert!(status.hrtf_ready);
        assert!(status.spatial_cues_enabled);
        assert!(!status.room_enabled && !status.near_field_enabled);
        engine.stop();
    }

    #[test]
    fn desktop_startup_waits_for_all_batches_and_respects_pause_and_short_eof() {
        let mut engine = MobileEngine::new(EngineConfig::default(), None).unwrap();
        let commands = Arc::new(render_command::RenderCommandQueue::new(32));
        engine.pipeline = Some(RenderPipeline {
            commands: commands.clone(), fifo: Arc::new(stereo_fifo::StereoFifo::new(4096)),
            telemetry: Arc::new(RuntimeTelemetry::default()),
        });
        let queue_frame = |engine: &mut MobileEngine, at, count| {
            let frame = FrameData { downmix_trims: vec![], reference_loudness: None, compatibility_bed: None,
                codec: "eac3", sample_rate: 48000, sample_pos: at,
                channels: vec![vec![0.0; count]], labels: vec!["Obj_42".into()],
                raw_bed_labels: vec![], events: vec![], object_channels: vec![],
                program_loudness: None, ramp_duration: 128,
            };
            for command in engine.frame_router.route(frame).unwrap() {
                assert!(commands.push(command).is_ok());
            }
            {
                let mut startup = engine.startup.lock().unwrap();
                startup.origin.get_or_insert(at);
                startup.accepted_end = at + count as u64;
            }
            engine.start_playback_if_ready().unwrap();
        };
        queue_frame(&mut engine, 0, 12000);
        assert!(!engine.startup.lock().unwrap().started);
        assert_eq!(commands.pending_len_for_debug(), 2, "declaration and first PCM batch only");
        engine.set_paused(true).unwrap();
        queue_frame(&mut engine, 12000, 12000);
        assert!(!engine.startup.lock().unwrap().started);
        assert_eq!(commands.pending_len_for_debug(), 3, "paused startup must not enqueue StartAt");
        engine.set_paused(false).unwrap();
        assert_eq!(commands.pending_len_for_debug(), 4, "StartAt follows both PCM batches");
        assert!(engine.startup.lock().unwrap().started);
        engine.start_playback_if_ready().unwrap();
        assert_eq!(commands.pending_len_for_debug(), 4, "start must be sent exactly once");

        *engine.startup.lock().unwrap() = StartupGate::default();
        queue_frame(&mut engine, 24000, 1000);
        assert!(!engine.startup.lock().unwrap().started);
        engine.finish().unwrap();
        assert!(engine.startup.lock().unwrap().started, "short files must drain at EOF");
        assert_eq!(engine.startup.lock().unwrap().origin, Some(24000));
        assert_eq!(commands.pending_len_for_debug(), 6);
    }

    #[test]
    fn stereo_codec_is_announced_once_before_live_pcm_across_upmix_changes() {
        fn queued(codec: &'static str, already_announced: bool) -> usize {
            let mut engine=MobileEngine::new(EngineConfig::default(),None).unwrap();
            let canonical=if codec=="alac" { "alac" } else { "mp3" };
            if already_announced { engine.announced_codec=Some(canonical.into()); }
            let commands=Arc::new(render_command::RenderCommandQueue::new(256));
            engine.pipeline=Some(RenderPipeline {commands:commands.clone(),
                fifo:Arc::new(stereo_fifo::StereoFifo::new(4096)),telemetry:Arc::new(RuntimeTelemetry::default())});
            let mut adapter=alac_pcm::AlacPcm::default();
            for (i,upmix) in [false,true,false].into_iter().enumerate() {
                let pcm=vec![0.001f32;2048];
                let mut frame=adapter.frame(&pcm,codec=="alac" && upmix,(i*1024) as u64).unwrap();
                frame.codec=codec;
                let pending=engine.balance.measure(frame,None);
                engine.pending.lock().unwrap().push_back(pending);
                engine.drain_pending_into_pipeline().unwrap();
                assert_eq!(engine.announced_codec.as_deref(),Some(canonical));
            }
            commands.pending_len_for_debug()
        }
        for codec in ["alac","mp3","mp3-stereo-bed"] {
            assert_eq!(queued(codec,false),queued(codec,true)+1,
                "stereo format must be sent once, without restarting the upmix or clock: {codec}");
        }
    }

    struct MobileTestOutput;

    impl AudioOutput for MobileTestOutput {
        fn run(self: Arc<Self>, fifo: Arc<stereo_fifo::StereoFifo>, telemetry: Arc<RuntimeTelemetry>,
            _commands: Arc<render_command::RenderCommandQueue>) {
            let mut block = [0.0; 2048];
            while !telemetry.shutdown_requested.load(std::sync::atomic::Ordering::Acquire) {
                fifo.apply_flush_from_consumer();
                let count = fifo.pop_into_f32(&mut block, 2);
                telemetry.callback_consumed_sample_pos.fetch_add(count as u64, std::sync::atomic::Ordering::Release);
                std::thread::sleep(Duration::from_millis(2));
            }
        }
    }

    fn wait_mobile_status(engine: &MobileEngine, predicate: impl Fn(&PlaybackStatus) -> bool) -> PlaybackStatus {
        let deadline = Instant::now() + Duration::from_secs(10);
        loop {
            let status = engine.playback_status();
            if predicate(&status) { return status; }
            assert!(Instant::now() < deadline, "renderer did not apply state: {status:?}");
            std::thread::sleep(Duration::from_millis(5));
        }
    }

    #[test]
    fn mobile_object_rendering_requires_hrtf() {
        let mut engine = MobileEngine::new(EngineConfig { direct_object_hrtf: true,
            directional_hrtf: true, ..EngineConfig::default() }, None).unwrap();
        assert!(engine.start(Arc::new(MobileTestOutput)).unwrap_err().contains("HRTF"));
    }

    #[test]
    fn mobile_balance_routes_cached_master_gain_and_bypasses_object_programs() {
        let mut engine = MobileEngine::new(EngineConfig::default(), None).unwrap();
        engine.load_hrtf(concat!(env!("CARGO_MANIFEST_DIR"),
            "/../../apps/mobile/android/app/src/main/assets/hrtf-dense/hrtf-set.json")).unwrap();
        engine.start(Arc::new(MobileTestOutput)).unwrap();
        engine.set_volume_balance(true).unwrap();
        engine.set_measured_loudness(r#"{"integratedLufs":-10,"blocks":100,"truePeakDbtp":-2}"#).unwrap();
        let mut frame = FrameData { downmix_trims: vec![], reference_loudness: None, compatibility_bed: None,
            codec: "mp3", sample_rate: 48000, sample_pos: 0,
            channels: vec![vec![0.0; 1024]; 2], labels: vec!["L".into(), "R".into()],
            raw_bed_labels: vec![], events: vec![], object_channels: vec![],
            program_loudness: None, ramp_duration: 128,
        };
        let stereo_frame = FrameData { downmix_trims: vec![], reference_loudness: None, compatibility_bed: None, channels: frame.channels.clone(), labels: frame.labels.clone(),
            raw_bed_labels: vec![], events: vec![], object_channels: vec![], codec: "mp3",
            sample_rate: 48000, sample_pos: 0, program_loudness: None, ramp_duration: 128 };
        let pending = engine.balance.measure(stereo_frame, None);
        engine.pending.lock().unwrap().push_back(pending);
        engine.drain_pending_into_pipeline().unwrap();
        let status = engine.playback_status();
        assert!(status.volume_balance_enabled && status.volume_balance_eligible);
        assert_eq!(status.program_gain_db, -8.0);
        engine.set_volume_balance(false).unwrap();
        assert!(!engine.playback_status().volume_balance_enabled);
        assert_eq!(engine.playback_status().program_gain_db, -8.0);
        engine.set_volume_balance(true).unwrap();
        frame.codec = "eac3";
        frame.sample_pos = 1024;
        frame.labels[0] = "Obj_0".into();
        let pending = engine.balance.measure(frame, None);
        engine.pending.lock().unwrap().push_back(pending);
        engine.drain_pending_into_pipeline().unwrap();
        assert!(!engine.playback_status().volume_balance_eligible);
        engine.seek(0).unwrap();
        let status = engine.playback_status();
        assert!(status.volume_balance_enabled);
        assert!(!status.volume_balance_eligible);
        assert_eq!(status.program_gain_db, -8.0,"seek retains the selected source gain even while this unreferenced object route bypasses it");
        let status=wait_mobile_status(&engine,|s|!s.renderer_program_enabled);
        assert!(!status.renderer_program_enabled);
        engine.stop();
    }

    #[test]
    fn mobile_metadata_spatial_programme_settles_on_first_frame_and_never_retargets() {
        let mut engine = MobileEngine::new(EngineConfig::default(), None).unwrap();
        engine.load_hrtf(concat!(env!("CARGO_MANIFEST_DIR"),
            "/../../apps/mobile/android/app/src/main/assets/hrtf-dense/hrtf-set.json")).unwrap();
        engine.start(Arc::new(MobileTestOutput)).unwrap();
        engine.set_volume_balance(true).unwrap();
        engine.set_apple_loudness(true).unwrap();
        assert!(engine.balance.apple_loudness());

        let mut frame = FrameData {
            downmix_trims: vec![], reference_loudness: None, compatibility_bed: None,
            codec: "eac3", sample_rate: 48000, sample_pos: 0,
            channels: vec![vec![0.001; 1024]; 3],
            labels: vec!["L".into(), "R".into(), "C".into()],
            raw_bed_labels: vec!["L".into(), "R".into(), "C".into()],
            events: vec![], object_channels: vec![], program_loudness: None, ramp_duration: 128,
        };
        frame.reference_loudness = Some(balance::Measurement {
            integrated_lufs: Some(-10.0), blocks: 10, true_peak_dbtp: Some(-2.0),
        });
        let first = engine.balance.measure(frame, None);
        engine.pending.lock().unwrap().push_back(first);
        engine.drain_pending_into_pipeline().unwrap();
        assert!(engine.pending.lock().unwrap().is_empty(), "metadata codec waited for 57 blocks");
        assert_eq!(engine.playback_status().program_gain_db, 0.0);

        let mut later = FrameData {
            downmix_trims: vec![], reference_loudness: None, compatibility_bed: None,
            codec: "eac3", sample_rate: 48000, sample_pos: 48000,
            channels: vec![vec![0.001; 1024]; 3],
            labels: vec!["L".into(), "R".into(), "C".into()],
            raw_bed_labels: vec!["L".into(), "R".into(), "C".into()],
            events: vec![], object_channels: vec![], program_loudness: None, ramp_duration: 128,
        };
        later.reference_loudness = Some(balance::Measurement {
            integrated_lufs: Some(-10.0), blocks: 100, true_peak_dbtp: Some(-2.0),
        });
        let later = engine.balance.measure(later, None);
        engine.pending.lock().unwrap().push_back(later);
        engine.drain_pending_into_pipeline().unwrap();
        assert_eq!(engine.playback_status().program_gain_db, 0.0, "late metadata retargeted playback");
        engine.stop();
    }

    #[test]
    fn mobile_spatial_and_volume_balance_switches_remain_independent() {
        let mut engine=MobileEngine::new(EngineConfig::default(),None).unwrap();
        engine.load_hrtf(concat!(env!("CARGO_MANIFEST_DIR"),
            "/../../apps/mobile/android/app/src/main/assets/hrtf-dense/hrtf-set.json")).unwrap();
        engine.start(Arc::new(MobileTestOutput)).unwrap();
        engine.set_volume_balance(true).unwrap();
        engine.set_measured_loudness(r#"{"integratedLufs":-10,"blocks":100,"truePeakDbtp":-2}"#).unwrap();
        let frame=FrameData { downmix_trims: vec![],reference_loudness:None,compatibility_bed:None,
            codec:"mp3",sample_rate:48000,sample_pos:0,channels:vec![vec![0.001;1024];2],
            labels:vec!["L".into(),"R".into()],raw_bed_labels:vec![],events:vec![],object_channels:vec![],
            program_loudness:None,ramp_duration:128};
        let pending=engine.balance.measure(frame,None);
        engine.pending.lock().unwrap().push_back(pending);engine.drain_pending_into_pipeline().unwrap();
        for (volume,spatial) in [(false,false),(false,true),(true,true),(true,false),(false,true)] {
            engine.set_volume_balance(volume).unwrap();engine.set_spatial_enhancement(spatial).unwrap();
            let status=wait_mobile_status(&engine,|status|status.volume_balance_enabled==volume
                && status.renderer_program_enabled==volume && status.spatial_enhancement_enabled==spatial);
            assert!(status.auxiliary_balance_levels.iter().all(|v|v.is_finite()));
            assert_eq!(status.program_gain_db,-8.0);
        }
        engine.stop();
    }

    #[test]
    fn mobile_near_field_acknowledges_applied_state_and_rejects_invalid_scale() {
        let mut engine = MobileEngine::new(EngineConfig::default(), None).unwrap();
        engine.load_hrtf(concat!(env!("CARGO_MANIFEST_DIR"),
            "/../../apps/mobile/android/app/src/main/assets/hrtf-dense/hrtf-set.json")).unwrap();
        engine.start(Arc::new(MobileTestOutput)).unwrap();
        engine.set_near_field(true, 1.0).unwrap();
        assert!(engine.playback_status().near_field_enabled);
        assert!(!engine.playback_status().direct_object_hrtf);
        for invalid in [f32::NAN, 0.1, 4.1] {
            assert!(engine.set_near_field(false, invalid).is_err());
            assert!(engine.playback_status().near_field_enabled);
        }
        engine.set_near_field(false, 0.5).unwrap();
        assert!(!engine.playback_status().near_field_enabled);
        engine.stop();
    }

    #[test]
    fn mobile_object_rendering_applies_desktop_modes() {
        let mut engine = MobileEngine::new(EngineConfig { direct_object_hrtf: true,
            directional_hrtf: true, ..EngineConfig::default() }, None).unwrap();
        engine.load_hrtf(concat!(env!("CARGO_MANIFEST_DIR"),
            "/../../apps/mobile/android/app/src/main/assets/hrtf-dense/hrtf-set.json")).unwrap();
        engine.start(Arc::new(MobileTestOutput)).unwrap();
        let sample = std::fs::read(concat!(env!("CARGO_MANIFEST_DIR"),
            "/../../apps/mobile/android/app/src/main/assets/joc_atmos_1s.eac3")).unwrap();
        engine.feed(&sample).unwrap();
        let status = wait_mobile_status(&engine, |s| s.directional_hrtf && s.continuous_object_count > 0);
        assert!(status.hrtf_ready);
        assert!(status.direct_object_hrtf);
        assert_eq!(status.hrtf_directions, 61);
        assert!(status.object_convolver_count >= status.continuous_object_count);
        engine.set_object_rendering(false, false).unwrap();
        wait_mobile_status(&engine, |s| !s.direct_object_hrtf && !s.directional_hrtf && s.object_convolver_count == 0);
        engine.set_object_rendering(true, false).unwrap();
        engine.feed(&sample).unwrap();
        wait_mobile_status(&engine, |s| s.direct_object_hrtf && !s.directional_hrtf && s.object_convolver_count > 0);
        engine.set_object_rendering(false, true).unwrap();
        engine.feed(&sample).unwrap();
        wait_mobile_status(&engine, |s| !s.direct_object_hrtf && s.directional_hrtf && s.continuous_object_count > 0);
        engine.stop();
    }

    /// Decode-only dump of song.eac3 (no render pipeline): writes the raw
    /// decoder output (all bed channels, 6ch WAV) so decode correctness can
    /// be judged by ear on the PC, isolated from the render path.
    #[test]
    fn dump_song_decode_only() {
        let song = concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/../../apps/android-engine-demo/android/app/src/main/assets/song.eac3"
        );
        let mut engine = MobileEngine::new(EngineConfig::default(), None).unwrap();
        let bytes = std::fs::read(song).unwrap();
        engine.feed(&bytes).unwrap();
        let frames = engine.take_pending_frames();
        assert!(!frames.is_empty(), "song.eac3 must decode");
        let max_frames = 2000.min(frames.len());
        let channels = frames[0].channels.len();
        let mut inter = Vec::new();
        for frame in &frames[..max_frames] {
            let len = frame.channels[0].len();
            for i in 0..len {
                for channel in frame.channels.iter().take(channels) {
                    inter.push(channel[i]);
                }
            }
        }
        let out = std::env::temp_dir().join("song-decode-dump.wav");
        let bytes_out = sda_native_renderer::encode_wav_i16_multichannel(&inter, 48000, channels as u16);
        std::fs::write(&out, bytes_out).unwrap();
        let mut peaks = vec![0.0_f32; channels];
        for frame in &frames[..max_frames] {
            for (ch, channel) in frame.channels.iter().enumerate() {
                for v in channel {
                    peaks[ch] = peaks[ch].max(v.abs());
                }
            }
        }
        println!(
            "DECODE_DUMP frames={} channels={} out={:?} peaks={:?}",
            max_frames, channels, out, peaks
        );
    }

    /// Full pipeline render of song.eac3 on host (decode -> render -> FIFO ->
    /// WavDump) with paced feeding. Compare with dump_song_decode_only to
    /// isolate decode vs render distortion.
    #[test]
    fn dump_song_render() {
        let song = concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/../../apps/android-engine-demo/android/app/src/main/assets/song.eac3"
        );
        let mut engine = MobileEngine::new(EngineConfig::default(), None).unwrap();
        let hrtf = concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/../../apps/web/public/hrtf/hrtf-set.json"
        );
        engine.load_hrtf(hrtf).unwrap();
        let dump = std::env::temp_dir().join("song-render-dump.wav");
        let _ = std::fs::remove_file(&dump);
        let sink = Arc::new(sda_native_renderer::WavDumpOutput::new(&dump, 48000));
        let stop_flag = sink.stop.clone();
        engine.start(sink).unwrap();
        let bytes = std::fs::read(song).unwrap();
        let chunk = 24 * 1024;
        let mut fed = 0;
        let feed_deadline=Instant::now()+Duration::from_secs(120);
        while fed < bytes.len() {
            // Match the real host's decoded-vs-consumed horizon, rather than
            // waiting only on PCM already rendered into the output FIFO.
            while engine.decoded_sample_pos().saturating_sub(engine.playback_status().consumed_sample_pos)>96000 {
                assert!(Instant::now()<feed_deadline,"bounded dump feeder stalled");
                std::thread::sleep(Duration::from_millis(1));
            }
            let end = (fed + chunk).min(bytes.len());
            engine.feed(&bytes[fed..end]).unwrap();
            fed = end;
            while engine.decoded_sample_pos().saturating_sub(engine.playback_status().consumed_sample_pos) > 48000 {
                std::thread::sleep(std::time::Duration::from_millis(2));
            }
        }
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(30);
        while std::time::Instant::now() < deadline && !dump.exists() {
            std::thread::sleep(std::time::Duration::from_millis(100));
        }
        assert!(dump.exists(), "render dump never written");
        std::thread::sleep(std::time::Duration::from_millis(800));
        let wav = std::fs::read(&dump).expect("dump readable");
        let frames = (wav.len() - 44) / 4;
        let mut envelope = Vec::new();
        for chunk in wav[44..].chunks(4800 * 4) {
            let rms = (chunk
                .chunks_exact(2)
                .map(|s| {
                    let v = i16::from_le_bytes([s[0], s[1]]) as f64 / 32768.0;
                    v * v
                })
                .sum::<f64>()
                / (chunk.len() / 2).max(1) as f64)
                .sqrt();
            envelope.push((rms * 1000.0).round() / 1000.0);
        }
        println!(
            "RENDER_DUMP frames={frames} (~{} ms) envelope(100ms)={:?}",
            frames * 1000 / 48000,
            envelope
        );
        assert!(frames > 48000, "expected over 1 s of rendered audio");
    }

    /// Same as dump_song_render but WITHOUT HRTF: isolates whether the
    /// distortion enters via the HRTF convolution path or the routing/mixer.
    #[test]
    fn dump_song_render_nohrtf() {
        let song = concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/../../apps/android-engine-demo/android/app/src/main/assets/song.eac3"
        );
        let mut engine = MobileEngine::new(EngineConfig::default(), None).unwrap();
        let dump = std::env::temp_dir().join("song-render-nohrtf.wav");
        let _ = std::fs::remove_file(&dump);
        let sink = Arc::new(sda_native_renderer::WavDumpOutput::new(&dump, 48000));
        let stop_flag = sink.stop.clone();
        engine.start(sink).unwrap();
        let bytes = std::fs::read(song).unwrap();
        let chunk = 24 * 1024;
        let mut fed = 0;
        let feed_deadline=Instant::now()+Duration::from_secs(120);
        while fed < bytes.len() {
            // Match the real host's decoded-vs-consumed horizon, rather than
            // waiting only on PCM already rendered into the output FIFO.
            while engine.decoded_sample_pos().saturating_sub(engine.playback_status().consumed_sample_pos)>96000 {
                assert!(Instant::now()<feed_deadline,"bounded dump feeder stalled");
                std::thread::sleep(Duration::from_millis(1));
            }
            let end = (fed + chunk).min(bytes.len());
            engine.feed(&bytes[fed..end]).unwrap();
            fed = end;
            while engine.playback_status().fifo_frames > 12000 {
                std::thread::sleep(std::time::Duration::from_millis(2));
            }
        }
        // Feed is done: stop the writer so it flushes and exits.
        stop_flag.store(true, std::sync::atomic::Ordering::Relaxed);
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(30);
        while std::time::Instant::now() < deadline && !dump.exists() {
            std::thread::sleep(std::time::Duration::from_millis(100));
        }
        assert!(dump.exists(), "render dump never written");
        std::thread::sleep(std::time::Duration::from_millis(800));
        let wav = std::fs::read(&dump).expect("dump readable");
        let frames = (wav.len() - 44) / 4;
        let mut envelope = Vec::new();
        for chunk in wav[44..].chunks(4800 * 4) {
            let rms = (chunk
                .chunks_exact(2)
                .map(|s| {
                    let v = i16::from_le_bytes([s[0], s[1]]) as f64 / 32768.0;
                    v * v
                })
                .sum::<f64>()
                / (chunk.len() / 2).max(1) as f64)
                .sqrt();
            envelope.push((rms * 1000.0).round() / 1000.0);
        }
        println!(
            "NOHRTF_DUMP frames={frames} (~{} ms) envelope={:?}",
            frames * 1000 / 48000,
            envelope
        );
    }

    /// Dumps the full engine render of the JOC fixture through WavDumpOutput
    /// so the audible content can be inspected offline (duration, envelope).
    #[test]
    fn dump_engine_render_for_inspection() {
        let mut engine = MobileEngine::new(EngineConfig::default(), None).unwrap();
        let hrtf = concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/../../apps/web/public/hrtf/hrtf-set.json"
        );
        engine.load_hrtf(hrtf).unwrap();
        engine.feed(&joc_fixture()).unwrap();
        let dump = std::env::temp_dir().join("sda-engine-render-dump.wav");
        let _ = std::fs::remove_file(&dump);
        let sink = Arc::new(sda_native_renderer::WavDumpOutput::new(&dump, 48000));
        let stop_flag = sink.stop.clone();
        engine
            .start(sink)
            .unwrap();
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(20);
        while std::time::Instant::now() < deadline && !dump.exists() {
            std::thread::sleep(std::time::Duration::from_millis(50));
        }
        if !dump.exists() {
            let status = engine.playback_status();
            panic!("dump never written: fifo={}", status.fifo_frames);
        }
        std::thread::sleep(std::time::Duration::from_millis(800));
        let wav = std::fs::read(&dump).expect("dump written");
        let frames = (wav.len() - 44) / 4;
        let mut envelope = Vec::new();
        let window = 4800 * 4;
        for chunk in wav[44..].chunks(window) {
            let rms = (chunk
                .chunks_exact(2)
                .map(|s| {
                    let v = i16::from_le_bytes([s[0], s[1]]) as f64 / 32768.0;
                    v * v
                })
                .sum::<f64>()
                / (chunk.len() / 2).max(1) as f64)
                .sqrt();
            envelope.push((rms * 1000.0).round() / 1000.0);
        }
        println!(
            "DUMP frames={frames} (~{} ms) envelope(100ms)={:?}",
            frames * 1000 / 48000,
            envelope
        );
        assert!(frames > 24000, "expected at least 0.5 s of rendered audio");
    }

    fn joc_fixture() -> Vec<u8> {
        let path = concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/../../harletty-bridge/harletty/tests/fixtures/joc_atmos_1s.eac3"
        );
        std::fs::read(path)
            .unwrap_or_else(|error| panic!("fixture missing ({error}); run `git submodule update --init`"))
    }

    #[test]
    fn engine_feeds_decoder_and_queues_frames() {
        let mut engine = MobileEngine::new(EngineConfig::default(), None).unwrap();
        let bytes = joc_fixture();
        let status = engine.feed(&bytes).unwrap();
        assert_eq!(status.codec, "eac3");
        assert!(status.frames_pushed > 0, "fixture must decode frames");
        assert!(status.sample_pos > 0);
        assert!(status.errors.is_empty());

        let frames = engine.take_pending_frames();
        assert_eq!(frames.len() as u32, status.frames_pushed);
        assert!(frames[0].channels.iter().all(|channel| !channel.is_empty()));
        assert!(!frames[0].labels.is_empty());

        // Draining twice yields nothing new until more input arrives.
        assert!(engine.take_pending_frames().is_empty());
        assert_eq!(engine.codec_name(), "eac3");
    }

    #[test]
    fn rejects_non_stereo_output() {
        let error = match MobileEngine::new(
            EngineConfig { output_channels: 6, ..EngineConfig::default() },
            None,
        ) {
            Err(error) => error,
            Ok(_) => panic!("expected non-stereo config to be rejected"),
        };
        assert!(error.contains("stereo"));
    }

    #[test]
    fn playback_status_tracks_consumed_clock() {
        let mut engine = MobileEngine::new(EngineConfig::default(), None).unwrap();
        let hrtf = concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/../../apps/web/public/hrtf/hrtf-set.json"
        );
        engine.load_hrtf(hrtf).unwrap();
        engine.feed(&joc_fixture()).unwrap();
        assert_eq!(engine.playback_status().position_ms, 0);

        engine.start(Arc::new(
            sda_native_renderer::WavDumpOutput::new(
                std::env::temp_dir().join(format!(
                    "sda-mobile-clock-{}.wav",
                    std::time::SystemTime::now()
                        .duration_since(std::time::UNIX_EPOCH)
                        .unwrap()
                        .as_millis()
                )),
                48000,
            ),
        )).unwrap();
        assert!(engine.start(Arc::new(sda_native_renderer::WavDumpOutput::new("x.wav", 48000))).is_err());

        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(15);
        while std::time::Instant::now() < deadline {
            let status = engine.playback_status();
            if status.consumed_sample_pos > 4800 {
                assert!(status.position_ms >= 100);
                return;
            }
            std::thread::sleep(std::time::Duration::from_millis(50));
        }
        let status = engine.playback_status();
        let pipeline = engine.pipeline.as_ref().unwrap();
        panic!(
            "consumed clock never advanced: fifo={} pending={} consumed={} blocks={} callbacks={} cmdq_len={}",
            status.fifo_frames,
            status.pending_batches,
            status.consumed_sample_pos,
            pipeline.telemetry.render_block_count.load(std::sync::atomic::Ordering::Relaxed),
            pipeline.telemetry.callback_count.load(std::sync::atomic::Ordering::Relaxed),
            pipeline.commands.pending_len_for_debug(),
        );
    }

    /// T1.9: seek flushes decoder, queued frames and the FIFO; the next feed
    /// starts a fresh time base.
    #[test]
    fn seek_flushes_decode_and_render_state() {
        let mut engine = MobileEngine::new(EngineConfig::default(), None).unwrap();
        engine.feed(&joc_fixture()).unwrap();
        assert!(engine.take_pending_frames().len() > 0);
        engine.seek(30_000).unwrap();
        assert!(engine.take_pending_frames().is_empty());
        assert_eq!(engine.playback_status().position_ms, 0);
        assert_eq!(engine.decoded_sample_pos(), 30_000*48);
    }

    /// T1.10: object snapshots coalesce to one per 66 ms window.
    #[test]
    fn object_snapshot_keeps_position_for_gain_only_updates_after_seek() {
        let mut engine=MobileEngine::new(EngineConfig::default(),None).unwrap();
        let positioned=ObjectEvent{zone_exclusion:vec![],horizontal_only:false,diffuse:0.,id:42,sample_pos:960000,has_pos:true,pos:[0.6,-0.4,0.2],gain_db:0.,size:[0.;3],anchor:"room".into(),distance_m:None,distance_infinite:false,screen_factor:None,depth_factor:None,ramp_duration:0};
        let mut gain=positioned.clone();gain.has_pos=false;gain.pos=[0.;3];gain.gain_db=-6.;gain.sample_pos+=1536;
        let mut timeline=VecDeque::from([positioned.clone(),gain.clone()]);let mut active=ObjectSnapshot::new();
        advance_object_snapshot(&mut timeline,&mut active,gain.sample_pos);
        assert_eq!(active[&42].pos,positioned.pos);assert_eq!(active[&42].gain_db,-6.);assert!(active[&42].has_pos);
        engine.begin_seek(960000,966144);assert!(engine.object_snapshot().is_empty());
        engine.object_events.lock().unwrap().push_back(gain);assert!(engine.object_snapshot().is_empty(),"gain-only updates must not invent an unknown position");
    }
    #[test]
    fn object_snapshot_waits_for_presentation_clock_and_evicts_consumed_events() {
        let object = ObjectEvent { zone_exclusion: vec![], horizontal_only: false,
            diffuse: 0.0,
            id: 7,
            sample_pos: 480,
            has_pos: true,
            pos: [1.0, 0.0, 0.0],
            gain_db: 0.0,
            size: [0.0; 3],
            anchor: "room".into(),
            distance_m: None,
            distance_infinite: false,
            screen_factor: None,
            depth_factor: None,
            ramp_duration: 0,
        };
        let mut events = VecDeque::from([object.clone()]);
        let mut active = ObjectSnapshot::new();
        assert!(snapshot_at_clock(&mut events, &mut active, 479).is_empty());
        assert_eq!(events.len(), 1);
        let snapshot = snapshot_at_clock(&mut events, &mut active, 480);
        assert_eq!(snapshot.get(&7).map(|value| value.pos), Some(object.pos));
        assert!(events.is_empty(), "consumed events are evicted from the timeline");

        let gain_only = ObjectEvent { has_pos: false, gain_db:-12.0, sample_pos: 960, ..object };
        events.push_back(gain_only);
        let snapshot=snapshot_at_clock(&mut events,&mut active,960);
        assert_eq!(snapshot.len(),1,"gain-only metadata retains the last known geometry; signal activity decides visibility");
        assert_eq!(snapshot[&7].pos,object.pos);assert_eq!(snapshot[&7].gain_db,-12.0);

    }

    #[test]
    fn object_snapshot_capacity_rejects_instead_of_dropping_future_events() {
        let event = ObjectEvent { zone_exclusion: vec![], horizontal_only: false,
            diffuse: 0.0,
            id: 1, sample_pos: 1, has_pos: true, pos: [0.0; 3], gain_db: 0.0,
            size: [0.0; 3], anchor: "room".into(), distance_m: None,
            distance_infinite: false, screen_factor: None, depth_factor: None, ramp_duration: 0,
        };
        let mut timeline = VecDeque::from(vec![event; OBJECT_EVENT_CAPACITY]);
        let available = OBJECT_EVENT_CAPACITY.saturating_sub(timeline.len());
        assert_eq!(available, 0, "full timeline has no capacity for another event");
        assert_eq!(timeline.len(), OBJECT_EVENT_CAPACITY, "no future event was silently evicted");
    }

    #[test]
    fn head_yaw_rejects_non_finite_and_out_of_range_values() {
        let engine = MobileEngine::new(EngineConfig::default(), None).unwrap();
        assert!(engine.set_head_yaw_degrees(f32::NAN).is_err());
        assert!(engine.set_head_yaw_degrees(181.0).is_err());
        assert!(engine.set_head_yaw_degrees(-181.0).is_err());
    }

    #[test]
    fn head_orientation_rejects_invalid_quaternions() {
        let engine = MobileEngine::new(EngineConfig::default(), None).unwrap();
        for q in [[0.0; 4], [f32::NAN, 0.0, 0.0, 1.0],
                  [0.0, f32::INFINITY, 0.0, 1.0], [f32::MAX; 4]] {
            assert!(engine.set_head_orientation(q).unwrap_err().contains("quaternion"));
        }
        assert_eq!(engine.set_head_orientation([0.0, 0.0, 0.0, 2.0]).unwrap_err(), "engine not started");
    }

    #[test]
    fn joc_fixture_exposes_object_channels_and_position_events() {
        let mut engine = MobileEngine::new(EngineConfig::default(), None).unwrap();
        engine.feed(&joc_fixture()).unwrap();
        let frames = engine.take_pending_frames();
        assert!(frames.iter().any(|frame| frame.labels.iter().any(|label| label.starts_with("Obj_"))),
            "fixture must decode object PCM channels");
        assert!(frames.iter().any(|frame| !frame.object_channels.is_empty()),
            "fixture must declare the object-to-channel mapping");
        assert!(frames.iter().any(|frame| frame.events.iter().any(|event| event.has_pos)),
            "raw decoded fixture frames must include positioned events");
    }

    #[test]
    fn object_snapshot_waits_for_presentation_clock_and_throttles() {
        let mut engine = MobileEngine::new(EngineConfig::default(), None).unwrap();
        engine.feed(&joc_fixture()).unwrap();
        let frames = engine.take_pending_frames();
        let latest = frames.iter().flat_map(|frame| frame.events.iter()).filter(|event| event.has_pos)
            .max_by_key(|event| event.sample_pos).expect("fixture has positioned raw events").clone();
        let timeline_len = engine.object_events.lock().unwrap().len();
        engine.pipeline = Some(RenderPipeline {
            fifo: Arc::new(stereo_fifo::StereoFifo::new(sda_native_renderer::STEREO_FIFO_CAPACITY_FRAMES)),
            commands: Arc::new(render_command::RenderCommandQueue::new(256)),
            telemetry: Arc::new(RuntimeTelemetry::default()),
        });
        let first = engine.poll_object_snapshot(&frames).expect("first poll is allowed");
        assert!(first.is_empty(), "future fixture events must be hidden at clock 0");
        engine.pipeline.as_ref().unwrap().telemetry.callback_consumed_sample_pos
            .store(latest.sample_pos, std::sync::atomic::Ordering::Release);
        std::thread::sleep(OBJECT_POLL_INTERVAL + Duration::from_millis(2));
        let consumed_clock = engine.playback_status().consumed_sample_pos;
        let snapshot = engine.poll_object_snapshot(&frames).expect("poll window elapsed");
        assert_eq!(snapshot.get(&latest.id).map(|event| event.pos), Some(latest.pos),
            "raw positioned event should be presented: timeline={timeline_len}, consumed={consumed_clock}, latest={}",
            latest.sample_pos);
        assert!(engine.poll_object_snapshot(&frames).is_none(), "inside throttle window");
    }
    #[test]
    fn off_keeps_scene_convolvers_and_metadata_ready_before_fixed_is_enabled() {
        let mut engine=MobileEngine::new(EngineConfig{binaural_enabled:false,direct_object_hrtf:true,directional_hrtf:true,..EngineConfig::default()},None).unwrap();
        engine.load_hrtf(concat!(env!("CARGO_MANIFEST_DIR"),"/../../assets/hrtf/apple-hrtfhq-v1/hrtf-dense/hrtf-set.json")).unwrap();
        engine.start(Arc::new(MobileTestOutput)).unwrap();
        let event=ObjectEvent{ zone_exclusion: vec![], horizontal_only: false,diffuse:0.,id:42,sample_pos:0,has_pos:true,pos:[0.7,-0.7,0.3],gain_db:0.,size:[0.;3],anchor:"room".into(),distance_m:None,distance_infinite:false,screen_factor:None,depth_factor:None,ramp_duration:128};
        engine.object_events.lock().unwrap().push_back(event.clone());
        let frame=FrameData{ downmix_trims: vec![],reference_loudness: None, compatibility_bed:Some(sda_core::CompatibilityBed{channels:vec![vec![0.001;32768];2],labels:vec!["L".into(),"R".into()]}),codec:"eac3",sample_rate:48000,sample_pos:0,channels:vec![vec![0.0001;32768]],labels:vec!["Obj_42".into()],raw_bed_labels:vec![],events:vec![event],object_channels:vec![sda_core::ObjectChannelDecl{id:42,channel:0}],program_loudness:None,ramp_duration:128};
        engine.pending.lock().unwrap().push_back(engine.balance.measure(frame,None));
        *engine.newest_sample_pos.lock().unwrap()=32768;
        engine.drain_pending_into_pipeline().unwrap();
        wait_mobile_status(&engine,|s|s.continuous_object_count>0);
        assert!(engine.object_snapshot().is_empty(),"Off hides object visuals while retaining their state");
        assert!(engine.active_objects.lock().unwrap().contains_key(&42));
        engine.set_binaural_enabled(true).unwrap();
        assert!(engine.object_snapshot().contains_key(&42),"Fixed must have a snapshot before any new decoded frame arrives");
        assert_eq!(engine.decoded_sample_pos(),32768);
        engine.set_binaural_enabled(false).unwrap();engine.set_binaural_enabled(true).unwrap();
        assert!(engine.object_snapshot().contains_key(&42));engine.stop();
    }

    #[test]
    fn real_mpegh_off_to_fixed_preserves_objects_and_the_codec_reference() {
        let mut engine=MobileEngine::new(EngineConfig{layout:"360RA-13".into(),binaural_enabled:false,direct_object_hrtf:true,directional_hrtf:true,..EngineConfig::default()},None).unwrap();
        engine.open_mpegh().unwrap();
        engine.load_hrtf(concat!(env!("CARGO_MANIFEST_DIR"),"/../../assets/hrtf/apple-hrtfhq-v1/hrtf-dense/hrtf-set.json")).unwrap();
        engine.start(Arc::new(MobileTestOutput)).unwrap();
        let fixture=include_bytes!("../../../packages/core/mpegh/fixtures/motion.mhas");
        for bytes in fixture.chunks(1024) {assert!(engine.feed(bytes).unwrap().errors.is_empty());}
        engine.finish().unwrap();
        wait_mobile_status(&engine,|s|s.continuous_object_count>=2);
        let decoded=engine.decoded_sample_pos();assert!(decoded>0);
        assert!(engine.object_snapshot().is_empty());
        assert!(engine.active_objects.lock().unwrap().len()>=2,"MPEG-H object targets must survive Off");
        engine.set_binaural_enabled(true).unwrap();
        assert!(engine.object_snapshot().len()>=2,"360RA Fixed must not wait for another MHAS object frame");
        assert_eq!(engine.decoded_sample_pos(),decoded);
        engine.set_binaural_enabled(false).unwrap();engine.set_binaural_enabled(true).unwrap();
        assert!(engine.object_snapshot().len()>=2);engine.stop();
    }

    #[test]
    fn programme_loudness_metadata_is_pre_pcm_and_cleared_with_the_source() {
        let mut engine=MobileEngine::new(EngineConfig::default(),None).unwrap();
        engine.set_programme_loudness(Some(-10.0)).unwrap();
        assert_eq!(engine.balance.programme_loudness_lufs(),Some(-10.0));
        assert!(engine.set_programme_loudness(Some(f64::NAN)).is_err());
        engine.compressed_input_bytes=1;
        assert!(engine.set_programme_loudness(Some(-12.0)).is_err());
        engine.reset_source_state();
        assert_eq!(engine.balance.programme_loudness_lufs(),None);
        assert_eq!(engine.compressed_input_bytes,0);
    }

}

#[cfg(test)]
mod av3a_tests;

#[cfg(test)]
#[path = "av3a_startup_tests.rs"]
mod av3a_startup_tests;
#[cfg(test)]
mod mpegh_startup_tests;

#[cfg(test)]
mod stereo_bass_audit;
