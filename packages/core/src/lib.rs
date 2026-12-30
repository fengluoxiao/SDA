//! SDA decoder core — WASM bindings over the harletty-bridge decoder crates.
//!
//! Feeds TrueHD / E-AC-3(JOC) / DTS / AC-4 / AV3A bitstreams in, yields decoded
//! frames: planar f32 PCM (bed channels first, then one channel per dynamic
//! object) plus the object spatial events that were active for the frame.
//!
//! The event model mirrors Omniphony's `bridge_api::REvent`: positions are
//! ADM cartesian `[x, y, z]` (x+ = right, y+ = front, z+ = up), `sample_pos`
//! is absolute on the codec sample clock, `ramp_duration` is in samples.

pub mod dolby_trim;
use std::collections::VecDeque;

#[cfg(feature = "wasm")]
use js_sys::Float32Array;
use serde::{Serialize, Deserialize};
#[cfg(feature = "wasm")]
use wasm_bindgen::prelude::*;

pub mod alac_pipeline;
pub mod ac4_pipeline;
pub mod av3a_pipeline;
pub mod loudness;
pub mod source_loudness;
pub mod scene_reference;
pub mod seek_header;
mod av3a_objects;
pub mod dts_pipeline;
pub mod eac3_pipeline;
pub mod truehd_pipeline;
pub mod vbap;
pub mod diagnostics;
#[cfg_attr(feature = "wasm", wasm_bindgen(js_name = setDiagnostics))]
pub fn set_diagnostics(enabled:bool){diagnostics::enable(enabled);}
#[cfg_attr(feature = "wasm", wasm_bindgen(js_name = drainDiagnostics))]
pub fn drain_diagnostics()->String{diagnostics::drain()}

/// Parse loudness from the selected MP4 track's `udta` children and the
/// movie-level `ilst` entries. Empty slices represent missing containers.
#[cfg_attr(feature = "wasm", wasm_bindgen(js_name = mp4ProgrammeLoudnessFromMetadata))]
pub fn mp4_programme_loudness_from_metadata(track_user_data: &[u8], itunes_ilst: &[u8]) -> Option<f64> {
    source_loudness::from_track_metadata(
        (!track_user_data.is_empty()).then_some(track_user_data),
        (!itunes_ilst.is_empty()).then_some(itunes_ilst),
    )
}

/// One dynamic-object spatial event (port of `bridge_api::REvent`).
#[derive(Serialize, Deserialize, Clone, Debug)]
#[serde(rename_all = "camelCase")]
pub struct ObjectEvent {
    pub id: u32,
    pub sample_pos: u64,
    /// False = gain/ramp-only update, `pos` holds no valid coordinates.
    pub has_pos: bool,
    /// ADM cartesian [x, y, z]: x+ = right, y+ = front, z+ = up.
    pub pos: [f64; 3],
    pub gain_db: f64,
    /// Object extent (width, depth, height), each normalised to [0, 1].
    /// [0, 0, 0] = point source.
    pub size: [f64; 3],
    /// Codec metadata anchor: room, screen, or speaker.
    pub anchor: String,
    /// MPEG-H diffuse energy fraction, independent of object extent.
    pub diffuse: f64,
    /// Authored ADM speaker-exclusion regions; preserve them through native routing.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub zone_exclusion: Vec<serde_json::Value>,
    #[serde(default, skip_serializing_if = "is_false")]
    pub horizontal_only: bool,
    /// Finite codec object distance in metres; None means not transmitted.
    pub distance_m: Option<f64>,
    /// Codec explicitly marked this object as infinitely distant.
    pub distance_infinite: bool,
    pub screen_factor: Option<f64>,
    pub depth_factor: Option<f64>,
    pub ramp_duration: u32,
}

fn is_false(value: &bool) -> bool { !*value }

/// Sparse object-id ↔ PCM-channel declaration (emitted only when it changes).
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Eq)]
pub struct ObjectChannelDecl {
    pub id: u32,
    pub channel: u32,
}

/// Program-level loudness metadata. Dynamic-range control is intentionally not
/// included: dialnorm is a static decoder gain and DRC remains disabled.
#[derive(Serialize, Clone, Debug, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct ProgramLoudnessMetadata {
    pub source: &'static str,
    pub dialogue_level_db: i8,
    pub target_db: i8,
    pub gain_db: i8,
}

impl ProgramLoudnessMetadata {
    pub fn dolby(source: &'static str, dialogue_level_db: i8) -> Self {
        Self {
            source,
            dialogue_level_db,
            target_db: -31,
            gain_db: -31 - dialogue_level_db,
        }
    }
}

/// Application-wide limit on decoded bed/LFE/object source lanes, not device channels.
pub const MAX_DECODED_SOURCE_CHANNELS: usize = 128;

/// Decoded frame handed to JavaScript.
pub struct FrameData {
    pub downmix_trims: Vec<dolby_trim::TrimUpdate>,
    /// BS.1770 measurement of a neutral decoded programme reference, before HRTF/user processing.
    pub reference_loudness: Option<loudness::ReferenceLoudness>,
    pub compatibility_bed: Option<CompatibilityBed>,
    pub codec: &'static str,
    pub sample_rate: u32,
    pub sample_pos: u64,
    /// Planar PCM: bed channels first, then dynamic-object channels.
    pub channels: Vec<Vec<f32>>,
    pub labels: Vec<String>,
    /// Decoded direct-speaker labels before downstream spatial rendering.
    /// Metadata-defined logical channels can differ from codec transports.
    pub raw_bed_labels: Vec<String>,
    pub events: Vec<ObjectEvent>,
    pub object_channels: Vec<ObjectChannelDecl>,
    pub program_loudness: Option<ProgramLoudnessMetadata>,
    pub ramp_duration: u32,
}

/// Alternate programme PCM on the scene's sample rate and presentation origin.
/// Chunks are ordered but need not have the same length as individual scene
/// frames. Consumers join them on the common programme clock; selecting a
/// listening mode must not discard the scene or its object metadata.
/// A delayed reference announces itself with labelled empty channels on the
/// first scene frame. After that, None means no new reference chunk this frame.
/// Streams without a compatible reference leave this field None throughout.
#[derive(Debug, Clone)]
pub struct CompatibilityBed {
    pub channels: Vec<Vec<f32>>,
    pub labels: Vec<String>,
}
impl CompatibilityBed {
    pub fn from_frame(frame: FrameData) -> Self { Self { channels: frame.channels, labels: frame.labels } }
}
impl FrameData {
    pub fn validate_source_count(&self) -> Result<(), String> {
        if self.downmix_trims.len() > 128 || self.downmix_trims.iter().any(|u| !u.trims.valid()) { return Err("invalid Dolby trim metadata".into()); }
        if self.channels.len() > MAX_DECODED_SOURCE_CHANNELS {
            return Err(format!("decoded source count {} exceeds {MAX_DECODED_SOURCE_CHANNELS}", self.channels.len()));
        }
        Ok(())
    }
    pub fn select_compatibility_bed(&mut self) -> bool {
        let Some(bed) = self.compatibility_bed.take() else { return false; };
        self.channels = bed.channels;
        self.labels = bed.labels;
        self.raw_bed_labels = self.labels.clone();
        self.events.clear();
        self.downmix_trims.clear();
        self.object_channels.clear();
        self.ramp_duration = 0;
        true
    }
}

pub trait Pipeline {
    fn set_joc_sparse_predictor_restart(&mut self, _enabled: bool) {}
    fn set_programme_reference_enabled(&mut self, _enabled: bool) {}
    fn av3a_reference_is_scene(&self) -> bool { false }
    fn set_object_rendering(&mut self, _enabled: bool) {}
    fn codec_name(&self) -> &'static str;
    fn push(&mut self, data: &[u8], out: &mut VecDeque<FrameData>, errors: &mut Vec<String>);
    fn reset(&mut self);
    fn reset_for_seek(&mut self, _input_origin: u64) { self.reset(); }
    fn flush(&mut self, _out: &mut VecDeque<FrameData>, _errors: &mut Vec<String>) {}
}

/// A decoded frame. PCM channels are fetched one at a time as typed arrays;
/// metadata comes out as JSON (events are small — a handful per frame).
#[cfg_attr(feature = "wasm", wasm_bindgen)]
pub struct DecodedFrame {
    data: FrameData,
}

#[cfg_attr(feature = "wasm", wasm_bindgen)]
impl DecodedFrame {
    #[cfg_attr(feature = "wasm", wasm_bindgen(getter))]
    pub fn codec(&self) -> String {
        self.data.codec.to_string()
    }

    #[cfg_attr(feature = "wasm", wasm_bindgen(getter, js_name = sampleRate))]
    pub fn sample_rate(&self) -> u32 {
        self.data.sample_rate
    }

    #[cfg_attr(feature = "wasm", wasm_bindgen(getter, js_name = samplePos))]
    pub fn sample_pos(&self) -> f64 {
        self.data.sample_pos as f64
    }

    #[cfg_attr(feature = "wasm", wasm_bindgen(getter, js_name = channelCount))]
    pub fn channel_count(&self) -> usize {
        self.data.channels.len()
    }

    #[cfg_attr(feature = "wasm", wasm_bindgen(getter, js_name = samplesPerChannel))]
    pub fn samples_per_channel(&self) -> usize {
        self.data.channels.first().map_or(0, Vec::len)
    }

    #[cfg_attr(feature = "wasm", wasm_bindgen(getter))]
    pub fn labels(&self) -> Vec<String> {
        self.data.labels.clone()
    }

    #[cfg_attr(feature = "wasm", wasm_bindgen(getter, js_name = rawBedLabels))]
    pub fn raw_bed_labels(&self) -> Vec<String> {
        self.data.raw_bed_labels.clone()
    }

    #[cfg(feature = "wasm")]
    pub fn channel(&self, index: usize) -> Option<Float32Array> {
        self.data
            .channels
            .get(index)
            .map(|c| Float32Array::from(c.as_slice()))
    }

    #[cfg_attr(feature = "wasm", wasm_bindgen(getter, js_name = eventsJson))]
    pub fn events_json(&self) -> String {
        serde_json::to_string(&self.data.events).unwrap_or_default()
    }

    #[cfg_attr(feature = "wasm", wasm_bindgen(getter, js_name = downmixTrimsJson))]
    pub fn downmix_trims_json(&self) -> String {
        serde_json::to_string(&self.data.downmix_trims).unwrap_or_else(|_| "[]".into())
    }

    /// Sparse: empty when the object↔channel mapping didn't change.
    #[cfg_attr(feature = "wasm", wasm_bindgen(getter, js_name = objectChannelsJson))]
    pub fn object_channels_json(&self) -> String {
        serde_json::to_string(&self.data.object_channels).unwrap_or_default()
    }

    #[cfg_attr(feature = "wasm", wasm_bindgen(getter, js_name = programLoudnessJson))]
    pub fn program_loudness_json(&self) -> String {
        serde_json::to_string(&self.data.program_loudness).unwrap_or_default()
    }

    #[cfg_attr(feature = "wasm", wasm_bindgen(getter, js_name = referenceLoudnessJson))]
    pub fn reference_loudness_json(&self) -> String {
        serde_json::to_string(&self.data.reference_loudness).unwrap_or_default()
    }

    #[cfg_attr(feature = "wasm", wasm_bindgen(getter, js_name = rampDuration))]
    pub fn ramp_duration(&self) -> u32 {
        self.data.ramp_duration
    }
}

impl DecodedFrame {
    /// Native access to the decoded planar PCM (wasm consumers read `channel()`).
    pub fn channel_samples(&self, index: usize) -> Option<&[f32]> {
        self.data.channels.get(index).map(|c| c.as_slice())
    }
}

/// Platform-neutral streaming decoder (auto-detect + pipeline dispatch). This
/// is the shared core; the wasm `SdaDecoder` below is a thin binding over it.
pub struct StreamingDecoder {
    joc_sparse_predictor_restart: bool,
    programme_reference_enabled: bool,
    object_rendering: bool,
    restore_object_mapping: bool,
    object_targets: std::collections::BTreeMap<u32, ObjectEvent>,
    pipeline: Box<dyn Pipeline>,
    sniff: Option<Vec<u8>>,
    queue: VecDeque<FrameData>,
    errors: Vec<String>,
}

impl StreamingDecoder {
    /// Construct with a codec name (`"auto" | "truehd" | "eac3" | "dts" | "ac4"`).
    /// ALAC requires `with_config()` because its MP4 codec cookie is needed
    /// before decoding.
    pub fn new(codec: &str) -> Result<StreamingDecoder, String> {
        match codec {
            "auto" => Ok(StreamingDecoder {
                joc_sparse_predictor_restart: false,
                programme_reference_enabled: true,
                pipeline: Box::new(NoopPipeline),
                sniff: Some(Vec::with_capacity(64 * 1024)),
                queue: VecDeque::new(),
                errors: Vec::new(),
                object_rendering: true, restore_object_mapping: false, object_targets: Default::default(),
            }),
            _ => Ok(StreamingDecoder {
                joc_sparse_predictor_restart: false,
                programme_reference_enabled: true,
                pipeline: build_pipeline(codec)?,
                sniff: None,
                queue: VecDeque::new(),
                errors: Vec::new(),
                object_rendering: true, restore_object_mapping: false, object_targets: Default::default(),
            }),
        }
    }

    /// Decode playback PCM without running the separate programme loudness meters.
    pub fn new_for_playback(codec: &str) -> Result<Self, String> {
        let mut decoder = Self::new(codec)?;
        decoder.programme_reference_enabled = false;
        decoder.pipeline.set_programme_reference_enabled(false);
        Ok(decoder)
    }

    /// Source-rate analysis only; never submit these frames to a device output.
    pub fn av3a_source_reference() -> Self {
        Self {joc_sparse_predictor_restart:false,programme_reference_enabled:true,pipeline:Box::new(av3a_pipeline::Av3aPipeline::new_source_reference()),sniff:None,
            queue:VecDeque::new(),errors:Vec::new(),object_rendering:true,
            restore_object_mapping:false,object_targets:Default::default()}
    }

    /// Reference policy selected by the AV3A programme's declared transport.
    pub fn av3a_reference_is_scene(&self) -> bool { self.pipeline.av3a_reference_is_scene() }

    /// Source-rate PCM for a bounded parallel analysis pass. Programme metering
    /// belongs to the receiver; this decoder never changes the playback path.
    pub fn av3a_pipelined_source_reference() -> Self {
        Self {joc_sparse_predictor_restart:false,programme_reference_enabled:false,pipeline:Box::new(av3a_pipeline::Av3aPipeline::new_pipelined_source_reference()),sniff:None,
            queue:VecDeque::new(),errors:Vec::new(),object_rendering:true,
            restore_object_mapping:false,object_targets:Default::default()}
    }

    /// Construct a decoder whose container codec requires initialization bytes.
    /// Currently this is used by ALAC MP4 tracks and expects the full `alac` atom.
    pub fn with_config(codec: &str, config: &[u8]) -> Result<StreamingDecoder, String> {
        let pipeline: Box<dyn Pipeline> = match codec {
            "alac" => Box::new(
                alac_pipeline::AlacPipeline::from_cookie(config)
                    .map_err(|error| format!("invalid ALAC configuration: {error}"))?,
            ),
            other => return Err(format!("codec does not accept container configuration: {other}")),
        };
        Ok(StreamingDecoder {
            joc_sparse_predictor_restart: false,
            programme_reference_enabled: true,
            pipeline,
            sniff: None,
            queue: VecDeque::new(),
            errors: Vec::new(),
                object_rendering: true, restore_object_mapping: false, object_targets: Default::default(),
        })
    }

    pub fn with_config_for_playback(codec: &str, config: &[u8]) -> Result<StreamingDecoder, String> {
        let mut decoder = Self::with_config(codec, config)?;
        decoder.programme_reference_enabled = false;
        decoder.pipeline.set_programme_reference_enabled(false);
        Ok(decoder)
    }

    /// Feed raw bitstream bytes (any chunking — the extractors re-frame).
    pub fn push(&mut self, data: &[u8]) -> Result<(), String> {
        diagnostics::input(data.len());
        if let Some(sniff) = &mut self.sniff {
            sniff.extend_from_slice(data);
            match detect_codec(sniff) {
                Some(codec) => {
                    let buffered = std::mem::take(sniff);
                    self.pipeline = build_pipeline(codec)?;
                    self.pipeline.set_object_rendering(self.object_rendering);
                    self.pipeline.set_joc_sparse_predictor_restart(self.joc_sparse_predictor_restart);
                    self.pipeline.set_programme_reference_enabled(self.programme_reference_enabled);
                    self.sniff = None;
                    self.pipeline
                        .push(&buffered, &mut self.queue, &mut self.errors);
                }
                None if sniff.len() >= 64 * 1024 => {
                    diagnostics::checkpoint("auto.sync_not_found");
                    return Err(
                        "could not detect codec from first 64 KiB (no TrueHD/E-AC-3/AC-4/DTS/AV3A syncword)"
                            .into(),
                    );
                }
                None => return Ok(()),
            }
            return Ok(());
        }
        self.pipeline.push(data, &mut self.queue, &mut self.errors);
        Ok(())
    }

    /// Pop the next decoded frame, or `None` when more input is needed.
    pub fn next_frame(&mut self) -> Option<FrameData> {
        loop {
            let mut frame = self.queue.pop_front()?;
            if let Err(error) = frame.validate_source_count() { self.errors.push(error); continue; }
            for event in &frame.events {
                let mut target = event.clone();
                if !event.has_pos {
                    if let Some(previous) = self.object_targets.get(&event.id) {
                        target = previous.clone();
                        target.gain_db = event.gain_db;
                        target.sample_pos = event.sample_pos;
                        target.ramp_duration = event.ramp_duration;
                    }
                }
                self.object_targets.insert(event.id, target);
            }
            if !self.object_rendering { frame.select_compatibility_bed(); }
            else if self.restore_object_mapping && frame.labels.iter().any(|label| label.starts_with("Obj_")) {
                frame.object_channels = frame.labels.iter().enumerate().filter_map(|(channel,label)| label.strip_prefix("Obj_").and_then(|id| id.parse::<u32>().ok()).map(|id| ObjectChannelDecl { id, channel: channel as u32 })).collect();
                for declaration in &frame.object_channels {
                    if !frame.events.iter().any(|event| event.id == declaration.id) {
                        if let Some(target) = self.object_targets.get(&declaration.id) {
                            let mut event = target.clone(); event.sample_pos = frame.sample_pos; event.ramp_duration = 0; frame.events.push(event);
                        }
                    }
                }
                self.restore_object_mapping = false;
            }
            return Some(frame);
        }
    }

    pub fn set_object_rendering(&mut self, enabled: bool) {
        if enabled && !self.object_rendering { self.restore_object_mapping = true; }
        self.object_rendering = enabled; self.pipeline.set_object_rendering(enabled);
    }

    pub fn set_joc_sparse_predictor_restart(&mut self, enabled: bool) {
        self.joc_sparse_predictor_restart = enabled;
        self.pipeline.set_joc_sparse_predictor_restart(enabled);
    }

    pub fn joc_sparse_predictor_restart(&self) -> bool { self.joc_sparse_predictor_restart }

    /// Codec actually in use (meaningful after auto-detection kicked in).
    pub fn codec_name(&self) -> &'static str {
        self.pipeline.codec_name()
    }

    /// Decode errors are non-fatal (the pipelines resync); drain them here.
    pub fn drain_errors(&mut self) -> Vec<String> {
        std::mem::take(&mut self.errors)
    }

    pub fn reset(&mut self) {
        self.pipeline.reset();
        self.pipeline.set_programme_reference_enabled(self.programme_reference_enabled);
        self.object_targets.clear();
        self.restore_object_mapping = false;
        self.queue.clear();
    }

    pub fn reset_for_seek(&mut self, input_origin: u64) {
        self.pipeline.reset_for_seek(input_origin);
        self.pipeline.set_programme_reference_enabled(self.programme_reference_enabled);
        self.object_targets.clear();self.restore_object_mapping=false;
        self.queue.clear();self.errors.clear();
    }

    pub fn flush(&mut self) {
        self.pipeline.flush(&mut self.queue, &mut self.errors);
    }
}

/// Stateful streaming decoder. Construct with a codec name
/// (`"auto" | "truehd" | "eac3" | "dts" | "ac4" | "av3a"`), `push()` raw bytes, then drain
/// with `next_frame()` until it returns `undefined`. ALAC is constructed with
/// `with_config()` because its MP4 codec cookie is required before decoding.
#[cfg(feature = "wasm")]
#[wasm_bindgen]
pub struct SdaDecoder {
    inner: StreamingDecoder,
}

#[cfg(feature = "wasm")]
#[wasm_bindgen]
impl SdaDecoder {
    #[wasm_bindgen(constructor)]
    pub fn new(codec: &str) -> Result<SdaDecoder, JsValue> {
        Ok(SdaDecoder {
            inner: StreamingDecoder::new(codec).map_err(|e| JsValue::from_str(&e))?,
        })
    }

    #[wasm_bindgen(js_name = newForPlayback)]
    pub fn new_for_playback(codec: &str) -> Result<SdaDecoder, JsValue> {
        Ok(SdaDecoder {
            inner: StreamingDecoder::new_for_playback(codec).map_err(|e| JsValue::from_str(&e))?,
        })
    }

    #[wasm_bindgen(js_name = withConfig)]
    pub fn with_config(codec: &str, config: &[u8]) -> Result<SdaDecoder, JsValue> {
        Ok(SdaDecoder {
            inner: StreamingDecoder::with_config(codec, config).map_err(|e| JsValue::from_str(&e))?,
        })
    }

    #[wasm_bindgen(js_name = withConfigForPlayback)]
    pub fn with_config_for_playback(codec: &str, config: &[u8]) -> Result<SdaDecoder, JsValue> {
        Ok(SdaDecoder {
            inner: StreamingDecoder::with_config_for_playback(codec, config)
                .map_err(|e| JsValue::from_str(&e))?,
        })
    }

    /// Feed raw bitstream bytes (any chunking — the extractors re-frame).
    pub fn push(&mut self, data: &[u8]) -> Result<(), JsValue> {
        self.inner.push(data).map_err(|e| JsValue::from_str(&e))
    }

    /// Pop the next decoded frame, or `undefined` when more input is needed.
    #[wasm_bindgen(js_name = nextFrame)]
    pub fn next_frame(&mut self) -> Option<DecodedFrame> {
        self.inner
            .next_frame()
            .map(|data| DecodedFrame { data })
    }

    #[wasm_bindgen(js_name = setObjectRendering)]
    pub fn set_object_rendering(&mut self, enabled: bool) { self.inner.set_object_rendering(enabled); }

    /// Codec actually in use (meaningful after auto-detection kicked in).
    #[wasm_bindgen(getter)]
    pub fn codec(&self) -> String {
        self.inner.codec_name().to_string()
    }

    /// Decode errors are non-fatal (the pipelines resync); drain them here.
    #[wasm_bindgen(js_name = drainErrors)]
    pub fn drain_errors(&mut self) -> Vec<String> {
        self.inner.drain_errors()
    }

    pub fn reset(&mut self) {
        self.inner.reset();
    }

    #[wasm_bindgen(js_name = resetForSeek)]
    pub fn reset_for_seek(&mut self, input_origin: f64) -> Result<(),JsValue> {
        if !input_origin.is_finite() || input_origin < 0. || input_origin.fract()!=0. || input_origin>9_007_199_254_740_991. {return Err(JsValue::from_str("invalid seek input origin"));}
        self.inner.reset_for_seek(input_origin as u64);Ok(())
    }
    pub fn flush(&mut self) {
        self.inner.flush();
    }
}

pub(crate) fn build_pipeline(codec: &str) -> Result<Box<dyn Pipeline>, String> {
    match codec {
        "truehd" | "thd" | "mlp" => Ok(Box::new(truehd_pipeline::TruehdPipeline::new())),
        "eac3" | "ec3" | "ac3" => Ok(Box::new(eac3_pipeline::Eac3Pipeline::new())),
        "dts" | "dca" => Ok(Box::new(dts_pipeline::DtsPipeline::new())),
        "av3a" | "avs3" | "audiovivid" => Ok(Box::new(av3a_pipeline::Av3aPipeline::new())),
        "ac4" | "ac-4" => Ok(Box::new(ac4_pipeline::Ac4Pipeline::new())),
        other => Err(format!("unknown codec: {other}")),
    }
}

struct NoopPipeline;
impl Pipeline for NoopPipeline {
    fn codec_name(&self) -> &'static str {
        "auto"
    }
    fn push(&mut self, _data: &[u8], _out: &mut VecDeque<FrameData>, _errors: &mut Vec<String>) {}
    fn reset(&mut self) {}
}

/// Syncword sniffing over the first bytes of the stream.
fn detect_codec(data: &[u8]) -> Option<&'static str> {
    if data.len() >= 4 && data[0] == 0xac && matches!(data[1], 0x40 | 0x41) {
        return Some("ac4");
    }
    let scan = &data[..data.len().min(64 * 1024)];
    if avs3a::parse_header(scan).is_ok_and(|info| info.offset == 0) { return Some("av3a"); }
    // A three-byte coincidence inside compressed audio is not a TrueHD
    // signature. Require the complete major sync plus the extractor's frame
    // length/parity/CRC checks. Keep genuine interleaved HD compatibility.
    if scan.windows(4).any(|w| w[..3] == [0xf8,0x72,0x6f] && matches!(w[3],0xba|0xbb)) {
        let mut extractor=truehd::process::extract::Extractor::default();
        extractor.push_bytes(scan);
        if extractor.any(|frame| frame.is_ok_and(|frame| frame.is_major_sync())) {
            return Some("truehd");
        }
    }
    let mut first_eac3 = None;
    let mut first_dts = None;
    for w in scan.windows(4) {
        if first_eac3.is_none() && w[0] == 0x0B && w[1] == 0x77 {
            first_eac3 = Some("eac3");
        }
        if first_dts.is_none()
            && ((w[0] == 0x7F && w[1] == 0xFE && w[2] == 0x80 && w[3] == 0x01) // 16-bit BE
                || (w[0] == 0xFE && w[1] == 0x7F && w[2] == 0x01 && w[3] == 0x80) // 16-bit LE
                || (w[0] == 0x1F && w[1] == 0xFF && w[2] == 0xE8 && w[3] == 0x00) // 14-bit BE
                || (w[0] == 0xFF && w[1] == 0x1F && w[2] == 0x00 && w[3] == 0xE8))
        {
            first_dts = Some("dts");
        }
    }
    first_eac3.or(first_dts)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// JOC/Atmos E-AC-3 fixture from the harletty-bridge submodule
    /// (requires `git submodule update --init`).
    fn joc_fixture() -> Vec<u8> {
        let path = concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/../../harletty-bridge/harletty/tests/fixtures/joc_atmos_1s.eac3"
        );
        std::fs::read(path)
            .unwrap_or_else(|error| panic!("fixture missing ({error}); run `git submodule update --init`"))
    }

    #[test]
    fn compatibility_mode_uses_original_joc_core_without_changing_the_clock() {
        let mut decoder = StreamingDecoder::new("eac3").unwrap();
        decoder.push(&joc_fixture()).unwrap(); decoder.flush();
        let frame = decoder.next_frame().unwrap();
        assert!(frame.compatibility_bed.is_some(), "JOC must retain pre-reconstruction PCM");
        let first_length = frame.channels[0].len() as u64;
        decoder.set_object_rendering(false);
        let bed = decoder.next_frame().unwrap();
        assert_eq!(bed.sample_pos, frame.sample_pos + first_length);
        assert!(bed.events.is_empty() && bed.object_channels.is_empty());
        assert!(bed.labels.iter().all(|label| !label.starts_with("Obj_")));
        assert!(bed.channels.len() <= 8);
        decoder.set_object_rendering(true);
        let objects = decoder.next_frame().unwrap();
        assert_eq!(objects.sample_pos, bed.sample_pos + bed.channels[0].len() as u64);
        assert!(objects.labels.iter().any(|label| label.starts_with("Obj_")));
        assert!(!objects.object_channels.is_empty(), "returning objects need a complete declaration");
    }

    #[test]
    fn compatibility_resume_preserves_position_across_gain_only_updates() {
        let mut decoder=StreamingDecoder::new("eac3").unwrap();
        let target=ObjectEvent { zone_exclusion: vec![], horizontal_only: false, id:42,sample_pos:0,has_pos:true,pos:[-0.7,0.7,0.2],gain_db:0.0,size:[0.0;3],anchor:"room".into(),diffuse:0.0,distance_m:None,distance_infinite:false,screen_factor:None,depth_factor:None,ramp_duration:0 };
        for index in 0..3 {
            let events=if index==0 { vec![target.clone()] } else if index==1 { let mut gain=target.clone();gain.has_pos=false;gain.pos=[0.0;3];gain.gain_db=-6.0;gain.sample_pos=16;vec![gain] } else { vec![] };
            decoder.queue.push_back(FrameData { downmix_trims: vec![], reference_loudness: None, compatibility_bed:Some(CompatibilityBed {channels:vec![vec![0.2;16],vec![0.3;16]],labels:vec!["L".into(),"R".into()]}),codec:"eac3",sample_rate:48000,sample_pos:index*16,channels:vec![vec![0.5;16]],labels:vec!["Obj_42".into()],raw_bed_labels:vec![],events,object_channels:vec![],program_loudness:None,ramp_duration:0 });
        }
        decoder.next_frame().unwrap();decoder.set_object_rendering(false);decoder.next_frame().unwrap();
        decoder.set_object_rendering(true);let resumed=decoder.next_frame().unwrap();
        assert_eq!(resumed.object_channels,vec![ObjectChannelDecl {id:42,channel:0}]);
        assert_eq!(resumed.events[0].pos,target.pos);assert!(resumed.events[0].has_pos);
        assert_eq!(resumed.events[0].gain_db,-6.0);assert_eq!(resumed.events[0].sample_pos,32);
    }

    /// Event JSON keys must stay camelCase and field-complete: the web app
    /// (packages/core/index.ts) and the future Android bridge both consume
    /// this exact shape.
    #[test]
    fn object_event_json_contract_is_camel_case() {
        let event = ObjectEvent { zone_exclusion: vec![], horizontal_only: false,
            diffuse: 0.0,
            id: 10,
            sample_pos: 1536,
            has_pos: true,
            pos: [-1.0, 1.0, 0.0],
            gain_db: -3.5,
            size: [0.1, 0.0, 0.2],
            anchor: "room".into(),
            distance_m: Some(1.5),
            distance_infinite: false,
            screen_factor: Some(0.8),
            depth_factor: None,
            ramp_duration: 1536,
        };
        let value: serde_json::Value = serde_json::to_value(&event).unwrap();
        for key in [
            "id",
            "samplePos",
            "hasPos",
            "pos",
            "gainDb",
            "size",
            "anchor",
            "distanceM",
            "distanceInfinite",
            "screenFactor",
            "depthFactor",
            "rampDuration",
        ] {
            assert!(value.get(key).is_some(), "missing key {key} in {value}");
        }
        assert_eq!(value["samplePos"], 1536);
        assert_eq!(value["gainDb"], -3.5);
        assert_eq!(value["distanceM"], 1.5);
        assert!(value["depthFactor"].is_null());
    }

    #[test]
    fn decodes_joc_fixture_with_odd_chunking() {
        let bytes = joc_fixture();
        let mut decoder = StreamingDecoder::new("eac3").unwrap();
        // Deliberately awkward chunking: the pipelines must re-frame.
        let mut offset = 0;
        while offset < bytes.len() {
            let take = if offset == 0 { 7 } else { 613 };
            let end = (offset + take).min(bytes.len());
            decoder.push(&bytes[offset..end]).unwrap();
            offset = end;
        }
        decoder.flush();

        let mut frames = Vec::new();
        while let Some(frame) = decoder.next_frame() {
            frames.push(frame);
        }
        assert!(!frames.is_empty(), "expected decoded frames");
        assert_eq!(decoder.drain_errors(), Vec::<String>::new());

        let first = &frames[0];
        assert_eq!(first.sample_rate, 48000);
        assert!(!first.channels.is_empty());
        assert!(first.channels.iter().all(|c| !c.is_empty()));
        let mut non_finite = 0_usize;
        for frame in &frames {
            for channel in &frame.channels {
                non_finite += channel.iter().filter(|v| !v.is_finite()).count();
            }
        }
        println!("NON_FINITE_SAMPLES={non_finite} total_frames={}", frames.len());
        assert_eq!(non_finite, 0, "decoder output must be finite");
        assert!(
            first.labels.iter().any(|l| l.starts_with("Obj_")),
            "JOC fixture should carry object labels, got {:?}",
            first.labels
        );
        assert!(
            !first.object_channels.is_empty(),
            "first frame must declare the object↔channel mapping"
        );
        // Events serialize through the same serde shape the web app parses.
        let events_json = serde_json::to_string(&first.events).unwrap();
        let parsed: serde_json::Value = serde_json::from_str(&events_json).unwrap();
        assert!(parsed.is_array());
        assert!(first.sample_pos + first.channels[0].len() as u64 > 0);
    }

    #[test]
    fn auto_detection_identifies_eac3() {
        let bytes = joc_fixture();
        let mut decoder = StreamingDecoder::new("auto").unwrap();
        // Syncword sits at byte 0, so the very first push detects and decodes.
        assert_eq!(decoder.codec_name(), "auto");
        decoder.push(&bytes[..1000]).unwrap();
        assert_eq!(decoder.codec_name(), "eac3");
        decoder.push(&bytes[1000..]).unwrap();
        decoder.flush();
        assert!(decoder.next_frame().is_some(), "sniffed bytes must still decode");
    }

    #[test]
    fn auto_detection_ignores_truehd_prefix_inside_eac3_payload() {
        let bytes=joc_fixture();
        let first_frame=((((usize::from(bytes[2]) & 7) << 8) | usize::from(bytes[3])) + 1) * 2;
        // Complete valid EC3 frames separated by resynchronizable padding.
        // The old detector picks TrueHD solely because these three bytes occur.
        let mut collision=bytes[..first_frame].to_vec();
        collision.extend_from_slice(&[0xf8,0x72,0x6f,0x99]);
        collision.extend_from_slice(&bytes[first_frame..]);
        assert_eq!(detect_codec(&collision),Some("eac3"));
        let decode=|codec:&str,data:&[u8],chunk:usize| {
            let mut decoder=StreamingDecoder::new(codec).unwrap();
            for part in data.chunks(chunk) {decoder.push(part).unwrap();}
            decoder.flush();assert_eq!(decoder.codec_name(),"eac3");
            let mut frames=Vec::new();while let Some(frame)=decoder.next_frame(){frames.push(frame);}
            assert!(decoder.drain_errors().is_empty());frames
        };
        let expected=decode("eac3",&bytes,1000);assert!(!expected.is_empty());
        for chunk in [3,1000,24*1024,190464] {
            let actual=decode("auto",&collision,chunk);
            assert_eq!(actual.len(),expected.len(),"chunking must not lose the tail");
            for (a,b) in actual.iter().zip(&expected) {
                assert_eq!(a.sample_pos,b.sample_pos);assert_eq!(a.labels,b.labels);
                assert_eq!(a.channels,b.channels,"autodetection changed decoded PCM");
            }
        }
    }

    #[test]
    fn auto_detection_validates_truehd_major_sync_and_keeps_dual_stream_support() {
        let truehd=truehd::process::EXAMPLE_DATA;
        assert_eq!(detect_codec(truehd),Some("truehd"));
        let mut mixed=vec![0;128];mixed[..6].copy_from_slice(&[0x0b,0x77,0,0,0,8<<3]);mixed.extend_from_slice(truehd);
        assert_eq!(detect_codec(&mixed),Some("truehd"),"validated TrueHD still wins over a legacy AC3 compatibility prefix");
        let mut false_header=vec![0;128];false_header[4..8].copy_from_slice(&[0xf8,0x72,0x6f,0xba]);
        assert_eq!(detect_codec(&false_header),None,"four sync-like bytes without a valid frame are not proof of TrueHD");
    }

    #[test]
    fn unknown_codec_and_bad_auto_stream_error_cleanly() {
        assert!(StreamingDecoder::new("aac").is_err());
        let mut decoder = StreamingDecoder::new("auto").unwrap();
        let garbage = vec![0x12u8; 64 * 1024];
        assert!(decoder.push(&garbage).is_err());
    }
}
