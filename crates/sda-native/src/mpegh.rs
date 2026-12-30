//! Host adapter for the *same* pinned Ittiam C decoder and capture bridge used by
//! Windows's MPEG-H WASM. No MPEG-H audio decoding is implemented in Rust.
use std::{collections::VecDeque, slice, sync::Mutex, ffi::c_void};
use sda_core::{FrameData, ObjectEvent, ObjectChannelDecl};

extern "C" {
    fn sda_context_create() -> *mut c_void;
    fn sda_context_select(context: *mut c_void);
    fn sda_context_destroy(context: *mut c_void);
    fn sda_open_layout(raw: i32, layout: i32) -> i32;
    fn sda_close();
    fn sda_input() -> *mut u8;
    fn sda_capacity() -> i32;
    fn sda_decode(n: i32) -> i32;
    fn sda_info(key: i32) -> i32;
    fn sda_pcm() -> *const f32;
    fn sda_metadata() -> *const f32;
    fn sda_rendered() -> *const u8;
    fn sda_reference() -> *const f32;
    fn sda_bed(ch: i32) -> i32;
    fn sda_has_programme_loudness() -> i32;
    fn sda_programme_loudness() -> f32;
}
// Selecting a bridge context and accessing its decoder/capture buffers is one
// control-thread transaction. Playback and import own independent histories.
static BRIDGE: Mutex<()> = Mutex::new(());
const MAX_PENDING: usize = 1024 * 1024;
/// Playback calibration, applied to source PCM and its reference before any
/// spatial/balance processing. This is a fixed trim, not a LUFS measurement.
pub const PLAYBACK_SOURCE_GAIN_DB: f64 = crate::source_trim::GAIN_DB;
pub const PLAYBACK_SOURCE_POLICY: &str = "fixed-360ra-source-trim-v1";
pub const PLAYBACK_BALANCE_POLICY: &str = crate::balance::MPEGH_BALANCE_POLICY;
pub const NORMALIZATION_POLICY: &str = "complete-360ra-stereo-and-scene-v1";
fn default_normalization_target_lufs() -> f64 {
    f64::from(crate::balance::PROGRAMME_TARGET_LUFS)
}
#[derive(Clone, Debug, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SourceNormalization {
    pub policy: String,
    pub frames: u64,
    pub source_gain_db: f64,
    #[serde(default = "default_normalization_target_lufs")]
    pub target_lufs: f64,
    pub measurement: crate::balance::Measurement,
}

pub struct MpeghDecoder {
    context: *mut c_void,
    pending: Vec<u8>,
    frames: VecDeque<(FrameData, Vec<Vec<f32>>)>,
    sample_pos: u64,
    speaker_output: bool,
    // One complete-programme calibration, before spatial rendering. Kept on seek.
    source_gain: f32,
    analysis_meter: Option<crate::balance::LoudnessMeter>,
    analysis_scene: Option<sda_core::scene_reference::SceneMeter>,
    normalization: Option<SourceNormalization>,
    programme_loudness_lufs: Option<f64>,
    loudness_locked: bool,
    playback_source_trim: bool,
    playback_balance: bool,
    apple_loudness: bool,
}
// The context is uniquely owned, and all C accesses are serialized by BRIDGE.
unsafe impl Send for MpeghDecoder {}
impl MpeghDecoder {
    pub fn new() -> Result<Self, String> { Self::with_layout(2) }
    /// Upstream MPEG-H object/HOA renderer, CICP 19 (7.1.4). No KU100 processing.
    pub fn new_7_1_4() -> Result<Self, String> { Self::with_layout(19) }
    pub fn source_gain_db(&self) -> f64 { 20.0 * f64::from(self.source_gain).max(1e-12).log10() }
    pub fn programme_loudness_lufs(&self) -> Option<f64> { self.programme_loudness_lufs }
    /// Install container programme loudness before the first decoded frame.
    /// This is fixed source metadata, never a PCM measurement or live envelope.
    pub fn set_programme_loudness_metadata(&mut self, lufs: Option<f64>) -> Result<(), String> {
        if self.loudness_locked || self.sample_pos != 0 || !self.pending.is_empty() || !self.frames.is_empty() {
            return Err("MPEG-H programme loudness metadata must precede decoded audio".into());
        }
        if lufs.is_some_and(|value| !value.is_finite() || !(-57.75..=6.0).contains(&value)) {
            return Err("invalid MPEG-H programme loudness metadata".into());
        }
        self.programme_loudness_lufs = lufs;
        self.apply_playback_gain();
        Ok(())
    }
    pub fn use_playback_source_trim(&mut self) {
        self.playback_source_trim = true;
        self.source_gain = crate::source_trim::GAIN;
    }
    pub fn set_apple_loudness(&mut self, enabled: bool) {
        self.apple_loudness = enabled;
        if !self.loudness_locked { self.apply_playback_gain(); }
    }
    pub fn set_playback_balance(&mut self, enabled: bool) {
        self.playback_source_trim = true;
        self.playback_balance = enabled;
        if !self.loudness_locked { self.apply_playback_gain(); }
    }
    fn target_lufs(&self) -> f64 {
        f64::from(if self.apple_loudness && self.playback_balance {
            crate::balance::APPLE_TARGET_LUFS
        } else {
            crate::balance::PROGRAMME_TARGET_LUFS
        })
    }
    fn apply_playback_gain(&mut self) {
        // Apple alignment follows Sound Check: use the source tag as the sole
        // fixed gain and leave missing tags at unity. The older fixed headroom
        // remains for the non-Apple playback mode.
        if self.normalization.is_some() {
            // A complete import-time reference owns the fixed source gain.
            self.retarget_normalization();
            return;
        }
        let apple_mode = self.apple_loudness && self.playback_balance;
        let trim_db = if self.playback_source_trim && !apple_mode {
            crate::source_trim::GAIN_DB
        } else {
            0.0
        };
        let correction = self.programme_loudness_lufs
            .filter(|_| self.playback_balance)
            .map(|lufs| self.target_lufs() - (lufs + trim_db))
            .unwrap_or(0.0)
            .clamp(-24.0, 0.0);
        self.source_gain = 10.0_f32.powf((trim_db + correction) as f32 / 20.0);
    }
    fn retarget_normalization(&mut self) {
        let target = self.target_lufs();
        let Some(reference) = self.normalization.as_mut() else { return; };
        if (reference.target_lufs - target).abs() <= 1e-9 {
            self.source_gain = 10_f64.powf(reference.source_gain_db / 20.0) as f32;
            return;
        }
        let old_gain = reference.source_gain_db;
        let source_lufs = reference.measurement.integrated_lufs.map(|v| v - old_gain);
        let source_peak = reference.measurement.true_peak_dbtp.map(|v| v - old_gain);
        let gain_db = source_lufs.map_or(0.0, |lufs| {
            crate::balance::master_gain_for_target(lufs, source_peak, target)
        });
        reference.source_gain_db = gain_db;
        reference.target_lufs = target;
        reference.measurement.integrated_lufs = source_lufs.map(|v| v + gain_db);
        reference.measurement.true_peak_dbtp = source_peak.map(|v| v + gain_db);
        self.source_gain = 10_f64.powf(gain_db / 20.0) as f32;
    }
    fn with_layout(layout: i32) -> Result<Self, String> {
        let _bridge = BRIDGE.lock().map_err(|_| "MPEG-H bridge poisoned")?;
        let context = unsafe { sda_context_create() };
        if context.is_null() { return Err("MPEG-H context allocation failed".into()); }
        unsafe { sda_context_select(context); }
        let error = unsafe { sda_open_layout(0, layout) };
        if error != 0 {
            unsafe { sda_close(); sda_context_destroy(context); }
            return Err(format!("MPEG-H create: 0x{:x}", error as u32));
        }
        Ok(Self { context, pending: Vec::new(), frames: VecDeque::new(), sample_pos: 0, speaker_output: layout == 19,
            source_gain: 1.0, analysis_meter: None, analysis_scene: None, normalization: None,
            programme_loudness_lufs:None, loudness_locked:false, playback_source_trim:false,
            playback_balance:false, apple_loudness:false })
    }
    pub fn begin_normalization(&mut self) -> Result<(), String> {
        if self.sample_pos != 0 || !self.pending.is_empty() || !self.frames.is_empty() || self.speaker_output || self.analysis_meter.is_some() {
            return Err("MPEG-H normalization must precede source PCM".into());
        }
        self.analysis_meter = Some(crate::balance::LoudnessMeter::new(48000).without_true_peak());
        self.analysis_scene = Some(sda_core::scene_reference::SceneMeter::new().without_true_peak());
        Ok(())
    }
    pub fn finish_normalization(&mut self) -> Result<crate::balance::Measurement, String> {
        self.flush()?;
        let meter = self.analysis_meter.as_ref().ok_or("MPEG-H normalization was not started")?;
        if self.sample_pos == 0 { return Err("MPEG-H normalization decoded no audio".into()); }
        let mut measurement = meter.integrated();
        // The upstream stereo master may already include metadata loudness/DRC
        // that is absent from our captured sources. Also measure the actual raw
        // object scene (including authored gains), and use the louder reference.
        // A quiet, normalized upstream downmix must not exempt loud source PCM.
        if let Some(scene) = self.analysis_scene.as_ref().map(|m|m.measurement()) {
            if scene.integrated_lufs.is_some_and(|v|v > measurement.integrated_lufs.unwrap_or(f64::NEG_INFINITY)) {
                measurement = scene;
            }
        }
        let db = measurement.integrated_lufs.map_or(0.0, |lufs| {
            crate::balance::master_gain_for_target(lufs, None, self.target_lufs())
        });
        self.source_gain = 10_f64.powf(db / 20.0) as f32;
        measurement.integrated_lufs = measurement.integrated_lufs.map(|v| v + db);
        measurement.true_peak_dbtp = measurement.true_peak_dbtp.map(|v| v + db);
        let frames = self.sample_pos;
        self.reset()?;
        self.analysis_meter = None;
        self.analysis_scene = None;
        self.normalization = Some(SourceNormalization {policy:NORMALIZATION_POLICY.into(),frames,
            source_gain_db:self.source_gain_db(),target_lufs:self.target_lufs(),measurement:measurement.clone()});
        Ok(measurement)
    }
    pub fn normalization(&self) -> Option<&SourceNormalization> { self.normalization.as_ref() }
    pub fn use_normalization(&mut self, reference: SourceNormalization) -> Result<crate::balance::Measurement,String> {
        if self.sample_pos != 0 || !self.pending.is_empty() || !self.frames.is_empty() || self.analysis_meter.is_some()
            || reference.policy != NORMALIZATION_POLICY || reference.frames == 0
            || !reference.source_gain_db.is_finite() || !reference.target_lufs.is_finite()
            || !(-70.0..=10.0).contains(&reference.target_lufs)
            || reference.measurement.integrated_lufs.is_some_and(|v|!v.is_finite())
            || reference.measurement.true_peak_dbtp.is_some_and(|v|!v.is_finite()) {
            return Err("invalid or late 360RA normalization reference".into());
        }
        self.normalization = Some(reference);
        self.retarget_normalization();
        let reference = self.normalization.as_ref().unwrap();
        if !(-60.00001..=0.0).contains(&reference.source_gain_db)
            || reference.measurement.integrated_lufs.is_some_and(|v| v > self.target_lufs() + 1e-6) {
            self.normalization = None;
            self.source_gain = 1.0;
            return Err("invalid or late 360RA normalization reference".into());
        }
        Ok(reference.measurement.clone())
    }
    pub fn reset(&mut self)->Result<(),String>{
        let _bridge = BRIDGE.lock().map_err(|_| "MPEG-H bridge poisoned")?;
        unsafe { sda_context_select(self.context); }
        let result=unsafe{sda_open_layout(0,if self.speaker_output{19}else{2})};
        if result!=0{return Err(format!("MPEG-H seek reset: 0x{:x}",result as u32));}
        self.pending.clear();self.frames.clear();self.sample_pos=0;Ok(())
    }
    pub fn push(&mut self, bytes: &[u8]) -> Result<(), String> {
        self.pending.extend_from_slice(bytes);
        let mut cursor = 0;
        while cursor < self.pending.len() {
            let Some(end) = access_unit(&self.pending, cursor)? else { break };
            let n = end - cursor;
            let bridge = BRIDGE.lock().map_err(|_| "MPEG-H bridge poisoned")?;
            unsafe { sda_context_select(self.context); }
            let capacity = unsafe { sda_capacity() };
            if capacity <= 0 || n > capacity as usize { return Err("MPEG-H access unit exceeds decoder capacity".into()); }
            unsafe { std::ptr::copy_nonoverlapping(self.pending[cursor..end].as_ptr(), sda_input(), n); }
            let error = unsafe { sda_decode(n as i32) };
            let used = unsafe { sda_info(0) };
            if error == 0x1000 || error == 0x1800 {
                if n == capacity as usize { return Err("MPEG-H access unit exceeds input capacity".into()); }
                break;
            }
            if error != 0 { return Err(format!("MPEG-H decode: 0x{:x}", error as u32)); }
            if used < 0 || used as usize > n { return Err("MPEG-H invalid consumption".into()); }
            // Read source metadata while this native decoder owns the bridge.
            // Freeze it before the first PCM; later packets cannot retune playback.
            if !self.loudness_locked && self.programme_loudness_lufs.is_none() && unsafe{sda_has_programme_loudness()}!=0 {
                let lufs=f64::from(unsafe{sda_programme_loudness()});
                if lufs.is_finite() && (-70.0..=10.0).contains(&lufs) {
                    self.programme_loudness_lufs=Some(lufs);
                    self.apply_playback_gain();
                }
            }
            let next = if let Some(frame) = self.take_frame()? {
                self.loudness_locked = true;
                // bridge output is overwritten by the next access unit. Capture
                // the matching reference here, not after an entire input chunk.
                let reference = if self.speaker_output { Vec::new() } else { self.normalization_reference()? };
                Some((frame, reference))
            } else { None };
            drop(bridge); // Metering/import work never holds up the playback decoder.
            if let Some((mut frame, mut reference)) = next {
                if let Some(meter) = &mut self.analysis_meter {
                    if frame.sample_rate!=48000 {return Err("360RA normalization requires 48 kHz source PCM".into());}
                    // Bounded analysis: never queue PCM, objects or renderer work.
                    meter.push(&reference);
                    if let Some(scene) = &mut self.analysis_scene { scene.push(&frame); }
                } else {
                    for channel in frame.channels.iter_mut().chain(reference.iter_mut()) {
                        for sample in channel { *sample *= self.source_gain; }
                    }
                    if frame.labels.iter().any(|label| label.starts_with("Obj_")) && reference.len() == 2 {
                        frame.compatibility_bed = Some(sda_core::CompatibilityBed { channels: reference.clone(), labels: vec!["L".into(), "R".into()] });
                    }
                    self.frames.push_back((frame, reference));
                }
            }
            if used == 0 { break; }
            cursor += used as usize;
        }
        self.pending.drain(..cursor);
        if self.pending.len() > MAX_PENDING { return Err("MPEG-H input stalled".into()); }
        Ok(())
    }
    pub fn next_frame(&mut self) -> Option<FrameData> { self.frames.pop_front().map(|(frame, _)| frame) }
    pub fn next_frame_with_reference(&mut self) -> Option<(FrameData, Vec<Vec<f32>>)> { self.frames.pop_front() }
    pub fn flush(&self) -> Result<(), String> {
        if self.pending.is_empty() { Ok(()) } else { Err(format!("MPEG-H truncated stream ({} bytes remain)", self.pending.len())) }
    }
    fn take_frame(&mut self) -> Result<Option<FrameData>, String> {
        if self.speaker_output { return self.take_speakers(); }
        // All pointers remain owned by this exclusive bridge instance, and are copied
        // before the next decode call. Bounds mirror bridge.c / MpeghDecoder.ts.
        let info = |key| unsafe { sda_info(key) };
        if info(12) != 0 { return Err(format!("MPEG-H source capture exceeds its 128-lane/metadata bounds ({})", info(12))); }
        let n = info(3);
        if n == 0 { return Ok(None); }
        if !(1..=4096).contains(&n) { return Err("MPEG-H invalid captured sample count".into()); }
        let n = n as usize;
        let (objects, beds, hoa, rate) = (info(5), info(6), info(7), info(2));
        if rate <= 0 || objects < 0 || beds < 0 || objects + beds > sda_core::MAX_DECODED_SOURCE_CHANNELS as i32 { return Err("MPEG-H invalid source format".into()); }
        let mut labels = Vec::<String>::new();
        let mut events = Vec::new();
        let mut declarations = Vec::new();
        let channels;
        if objects > 0 || (beds > 0 && hoa == 0) {
            if hoa != 0 { return Err("MPEG-H mixed objects/HOA is not supported yet".into()); }
            if info(4) != beds + objects { return Err("MPEG-H source mapping mismatch".into()); }
            let mut bed_targets = Vec::new();
            for c in 0..beds {
                let label = cicp_label(unsafe { sda_bed(c) }).ok_or("MPEG-H unsupported bed geometry; refusing to invent object positions")?;
                let target = if let Some(i) = labels.iter().position(|l| l == label) { i } else { labels.push(label.into()); labels.len()-1 };
                bed_targets.push(target);
            }
            let bed_count = labels.len();
            for id in 0..objects {
                labels.push(format!("Obj_{id}"));
                declarations.push(ObjectChannelDecl { id: id as u32, channel: (bed_count + id as usize) as u32 });
            }
            let pcm = unsafe { slice::from_raw_parts(sda_pcm(), n * (beds + objects) as usize) };
            let mut mapped = vec![vec![0.0; n]; labels.len()];
            for c in 0..(beds + objects) as usize {
                let target = if c < beds as usize { bed_targets[c] } else { bed_count+c-beds as usize };
                for s in 0..n { mapped[target][s] += pcm[c*n+s]; }
            }
            channels = mapped;
            events = Self::capture_events(objects, self.sample_pos)?;
        } else {
            labels = vec!["L".into(), "R".into()];
            channels = self.normalization_reference()?;
        }
        let frames = channels[0].len();
        let frame = FrameData { downmix_trims: vec![], reference_loudness: None, compatibility_bed: None, codec: "mpegh", sample_rate: rate as u32, sample_pos: self.sample_pos,
            raw_bed_labels: labels.iter().filter(|l| !l.starts_with("Obj_")).cloned().collect(),
            channels, labels, events, object_channels: declarations, program_loudness: None, ramp_duration: 0 };
        self.sample_pos += frames as u64;
        Ok(Some(frame))
    }
    fn capture_events(objects: i32, at: u64) -> Result<Vec<ObjectEvent>, String> {
        if objects == 0 { return Ok(vec![]); }
        if !(1..=sda_core::MAX_DECODED_SOURCE_CHANNELS as i32).contains(&objects) { return Err("MPEG-H invalid object count".into()); }
        let mut events = Vec::new();
        let rows = unsafe { sda_info(9) };
        if !(1..=(sda_core::MAX_DECODED_SOURCE_CHANNELS * 16) as i32).contains(&rows) { return Err("MPEG-H object PCM has no matching metadata".into()); }
        let metadata = unsafe { slice::from_raw_parts(sda_metadata(), rows as usize*12) };
        for row in metadata.chunks_exact(12) {
            if row.iter().any(|v| !v.is_finite()) || row[0] < 0.0 || row[0] >= objects as f32 || row[1] < 0.0 {
                return Err("MPEG-H invalid object metadata".into());
            }
            let az = row[2] as f64 * std::f64::consts::PI / 180.0;
            let el = row[3] as f64 * std::f64::consts::PI / 180.0;
            events.push(ObjectEvent { zone_exclusion: vec![], horizontal_only: false,
                id: row[0] as u32, sample_pos: at + row[1] as u64, has_pos: true,
                pos: [-az.sin()*el.cos(), az.cos()*el.cos(), el.sin()],
                gain_db: 20.0*(row[5] as f64).max(1e-10).log10(),
                size: [(row[6] as f64/180.0).min(1.0), (row[8] as f64).min(1.0), (row[7] as f64/180.0).min(1.0)],
                diffuse: (row[9] as f64).clamp(0.0,1.0),
                anchor: if row[10] != 0.0 { "screen" } else { "room" }.into(),
                // OAM radius is relative, exactly as Windows: never invent metres.
                distance_m: None, distance_infinite: false, screen_factor: None, depth_factor: None,
                ramp_duration: row[11] as u32,
            });
        }
        Ok(events)
    }
    fn take_speakers(&mut self) -> Result<Option<FrameData>, String> {
        let (count, bytes, rate) = unsafe { (sda_info(11), sda_info(10), sda_info(2)) };
        if bytes == 0 { return Ok(None); }
        if count != 12 || rate != 48000 || bytes < 0 || bytes % 36 != 0 || bytes > 4096*36 {
            return Err(format!("MPEG-H unexpected 7.1.4 output: channels={count}, bytes={bytes}, rate={rate}"));
        }
        let ptr = unsafe { sda_rendered() };
        if ptr.is_null() { return Err("MPEG-H missing speaker PCM".into()); }
        let pcm = unsafe { slice::from_raw_parts(ptr, bytes as usize) };
        let mut channels = vec![Vec::with_capacity(pcm.len()/36); 12];
        for (i, sample) in pcm.chunks_exact(3).enumerate() {
            let v = (sample[0] as i32) | ((sample[1] as i32)<<8) | ((sample[2] as i32)<<16);
            channels[i%12].push(((v<<8)>>8) as f32 / 8388608.0);
        }
        // impeg hd_cicp_2_geometry_rom.c: CICP19 is rear BEFORE side.
        let labels: Vec<String> = ["L","R","C","LFE","Lb","Rb","Ls","Rs","Tfl","Tfr","Tbl","Tbr"].iter().map(|s| s.to_string()).collect();
        let frame = FrameData { downmix_trims: vec![], reference_loudness: None, compatibility_bed: None, codec: "mpegh", sample_rate: rate as u32, sample_pos: self.sample_pos,
            raw_bed_labels: labels.clone(), channels, labels, events: Self::capture_events(unsafe { sda_info(5) }, self.sample_pos)?, object_channels: vec![], program_loudness: None, ramp_duration: 0 };
        self.sample_pos += (bytes/36) as u64;
        Ok(Some(frame))
    }
    /// Unbounded float programme reference, before the decoder's output limiter.
    /// The object render does not use that limiter; measuring its reduced PCM24
    /// master underestimates the correction for dense/loud programmes.
    fn normalization_reference(&self) -> Result<Vec<Vec<f32>>, String> {
        let (n,ch)=unsafe{(sda_info(13),sda_info(14))};
        // Legacy resampled routes have no compatible pre-limiter tap.
        if n==0 {return self.reference_stereo_unlocked();}
        if ch!=2||!(1..=4096).contains(&n){return Err("MPEG-H invalid float programme reference".into());}
        let pcm=unsafe{slice::from_raw_parts(sda_reference(),n as usize*2)};
        let mut out=vec![Vec::with_capacity(n as usize),Vec::with_capacity(n as usize)];
        for frame in pcm.chunks_exact(2){out[0].push(frame[0]);out[1].push(frame[1]);}
        Ok(out)
    }
    /// Original upstream PCM24 output retained for external/system routes.
    /// SDA's own plain and HRTF routes share the float master; the application
    /// true-peak guard is their single final limiter.
    pub fn reference_stereo(&self) -> Result<Vec<Vec<f32>>, String> {
        let _bridge = BRIDGE.lock().map_err(|_| "MPEG-H bridge poisoned")?;
        unsafe { sda_context_select(self.context); }
        self.reference_stereo_unlocked()
    }
    fn reference_stereo_unlocked(&self) -> Result<Vec<Vec<f32>>, String> {
        let (count, bytes) = unsafe { (sda_info(11), sda_info(10)) };
        if count != 2 || bytes <= 0 || bytes % 6 != 0 || bytes > 4096*6 { return Err("MPEG-H unexpected stereo output".into()); }
        let pcm = unsafe { slice::from_raw_parts(sda_rendered(), bytes as usize) };
        let mut channels = vec![Vec::with_capacity(pcm.len()/6), Vec::with_capacity(pcm.len()/6)];
        for (i, sample) in pcm.chunks_exact(3).enumerate() {
            let v = (sample[0] as i32) | ((sample[1] as i32)<<8) | ((sample[2] as i32)<<16);
            channels[i%2].push(((v<<8)>>8) as f32 / 8388608.0);
        }
        Ok(channels)
    }
}
impl Drop for MpeghDecoder {
    fn drop(&mut self) {
        let _bridge = BRIDGE.lock().unwrap_or_else(|e| e.into_inner());
        unsafe { sda_context_select(self.context); sda_close(); sda_context_destroy(self.context); }
    }
}

/// Import-time, bounded analysis. It retains only the programme meter and
/// scalar result; its independent decoder may coexist with current playback.
pub struct NormalizationAnalysis {
    input: Box<dyn std::io::Read + Send>,
    decoder: MpeghDecoder,
    finished: bool,
    speaker_meter: Option<crate::balance::LoudnessMeter>,
}
impl NormalizationAnalysis {
    pub fn open(path: &std::path::Path, speakers: bool) -> Result<Self,String> {
        use std::io::{Read,Seek};
        let mut file=std::fs::File::open(path).map_err(|e|e.to_string())?;
        let mut header=[0u8;8];let count=file.read(&mut header).map_err(|e|e.to_string())?;
        file.rewind().map_err(|e|e.to_string())?;
        let input:Box<dyn Read+Send>=if count==8 && matches!(&header[4..8],b"ftyp"|b"moov"|b"free"|b"mdat") {
            Box::new(crate::mp4_extract::MhasFile::open(path)?.ok_or("unsupported MPEG-H container")?)
        } else { Box::new(file) };
        let mut decoder=if speakers {MpeghDecoder::new_7_1_4()?} else {MpeghDecoder::new()?};
        if !speakers {decoder.begin_normalization()?;}
        Ok(Self {input,decoder,finished:false,speaker_meter:speakers.then(crate::balance::LoudnessMeter::speakers_7_1_4)})
    }
    pub fn step(&mut self) -> Result<serde_json::Value,String> {
        use std::io::Read;
        if !self.finished {
            let mut bytes=[0;24576];
            let count=self.input.read(&mut bytes).map_err(|e|e.to_string())?;
            if count==0 {
                if self.speaker_meter.is_some(){
                    self.decoder.flush()?;
                    if self.decoder.sample_pos==0{return Err("360RA analysis decoded no audio".into());}
                }else{self.decoder.finish_normalization()?;}
                self.finished=true;
            } else {
                self.decoder.push(&bytes[..count])?;
                if let Some(meter)=&mut self.speaker_meter {
                    while let Some(frame)=self.decoder.next_frame(){meter.push(&frame.channels);}
                }
            }
        }
        Ok(serde_json::json!({"done":self.finished,"normalization":self.decoder.normalization(),
            "measurement":if self.finished{self.speaker_meter.as_ref().map(|m|m.integrated())}else{None}}))
    }
}
fn cicp_label(c: i32) -> Option<&'static str> {
    Some(match c {
        0=>"L",1=>"R",2=>"C",3|26=>"LFE",4|13=>"Ls",5|14=>"Rs",6=>"Lc",7=>"Rc",8|41=>"Lb",9|42=>"Rb",10=>"Cb",
        15=>"Lw",16=>"Rw",17|32=>"Tfl",18|33=>"Tfr",19=>"Tfc",20|30=>"Tbl",21|31=>"Tbr",22=>"Tbc",23=>"Tsl",24=>"Tsr",25=>"Tc",27=>"I_L_L045",28=>"I_L_R045",29=>"I_L_000",_=>return None,
    })
}
// MHAS framing only, equivalent to Windows diagnostic-framing.ts. This prevents
// partial access units from corrupting the stateful upstream audio decoder.
fn access_unit(bytes: &[u8], start: usize) -> Result<Option<usize>, String> {
    struct Bits<'a> { bytes: &'a [u8], bit: usize }
    impl Bits<'_> {
        fn get(&mut self,n: usize)->Option<u64> {
            if self.bit+n > self.bytes.len()*8 { return None; }
            let mut value=0;
            for _ in 0..n { value=(value<<1)|((self.bytes[self.bit/8]>>(7-self.bit%8))&1) as u64; self.bit+=1; }
            Some(value)
        }
        fn escaped(&mut self,a: usize,b: usize,c: usize)->Option<u64> {
            let mut v=self.get(a)?;
            if v==(1<<a)-1 { let w=self.get(b)?; v+=w; if w==(1<<b)-1 { v+=self.get(c)?; } }
            Some(v)
        }
    }
    let mut bits=Bits { bytes,bit:start*8 };
    while bits.bit<bytes.len()*8 {
        let Some(kind)=bits.escaped(3,8,8) else { return Ok(None) };
        if bits.escaped(2,8,32).is_none() { return Ok(None); }
        let Some(length)=bits.escaped(11,24,24) else { return Ok(None) };
        if length>MAX_PENDING as u64 { return Err("MPEG-H packet too large".into()); }
        if bits.bit%8 != 0 { return Err("MPEG-H unaligned packet".into()); }
        bits.bit+=length as usize*8;
        if bits.bit>bytes.len()*8 { return Ok(None); }
        if kind==2 { return Ok(Some(bits.bit/8)); }
    }
    Ok(None)
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn direct_playback_trims_first_pcm_and_reference_without_analysis_and_survives_seek() {
        let bytes=include_bytes!("../../../packages/core/mpegh/fixtures/motion.mhas");
        for layout in [2,19] {
            let mut raw=MpeghDecoder::with_layout(layout).unwrap();
            let mut direct=MpeghDecoder::with_layout(layout).unwrap();
            direct.use_playback_source_trim();
            for replay in 0..2 {
                if replay!=0 {raw.reset().unwrap();direct.reset().unwrap();}
                let mut heard=false;
                for chunk in bytes.chunks(997) {
                    raw.push(chunk).unwrap();direct.push(chunk).unwrap();
                    while let Some((expected,reference))=raw.next_frame_with_reference() {
                        let (actual,actual_reference)=direct.next_frame_with_reference().unwrap();
                        assert_eq!(actual.labels,expected.labels);
                        assert_eq!(actual.sample_pos,expected.sample_pos);
                        assert_eq!(serde_json::to_string(&actual.events).unwrap(),serde_json::to_string(&expected.events).unwrap());
                        for (a,b) in actual.channels.iter().chain(&actual_reference).zip(expected.channels.iter().chain(&reference)) {
                            assert_eq!(a.len(),b.len());
                            for (a,b) in a.iter().zip(b) {assert_eq!(*a,*b*10_f64.powf(-12.0/20.0) as f32);}
                        }
                        assert!(!crate::balance::startup_program(&actual));
                        heard=true;
                    }
                    if heard {break;}
                }
                assert!(heard,"first PCM must be available before EOF");
                assert!(direct.analysis_meter.is_none() && direct.normalization().is_none());
                assert!((direct.source_gain_db()+12.0).abs()<1e-5);
            }
        }
    }
    #[test]
    fn raw_metadata_stays_unity_until_a_playback_trim_path_is_enabled() {
        let bytes=include_bytes!("../../../packages/core/mpegh/fixtures/motion.mhas");
        let mut bare=MpeghDecoder::new().unwrap();
        let mut tagged=MpeghDecoder::new().unwrap();
        tagged.set_programme_loudness_metadata(Some(-13.75)).unwrap();
        assert_eq!(bare.source_gain_db(),0.0);
        assert_eq!(tagged.source_gain_db(),0.0);
        assert_eq!(tagged.programme_loudness_lufs(),Some(-13.75));
        bare.push(bytes).unwrap(); tagged.push(bytes).unwrap();
        let (raw,raw_reference)=bare.next_frame_with_reference().unwrap();
        let (metadata,metadata_reference)=tagged.next_frame_with_reference().unwrap();
        assert_eq!(metadata.channels,raw.channels);
        assert_eq!(metadata_reference,raw_reference);
        assert_eq!(serde_json::to_string(&metadata.events).unwrap(),serde_json::to_string(&raw.events).unwrap());

        // Both production entry points opt into fixed headroom even with
        // programme balance disabled; metadata must not add a second cut.
        let mut balanced=MpeghDecoder::new().unwrap();
        balanced.set_playback_balance(false);
        balanced.set_programme_loudness_metadata(Some(-13.75)).unwrap();
        assert!((balanced.source_gain_db()+12.0).abs()<1e-5);
        let mut direct=MpeghDecoder::new().unwrap();
        direct.use_playback_source_trim();
        direct.set_programme_loudness_metadata(Some(-13.75)).unwrap();
        assert!((direct.source_gain_db()+12.0).abs()<1e-5);
    }
    #[test]
    fn container_metadata_is_applied_before_first_pcm_and_locks_after_start() {
        let fixture=include_bytes!("../../../packages/core/mpegh/fixtures/motion.mhas");
        let mut decoder=MpeghDecoder::new().unwrap();
        decoder.set_playback_balance(true);
        decoder.set_apple_loudness(true);
        decoder.set_programme_loudness_metadata(Some(-10.0)).unwrap();
        assert!((decoder.source_gain_db()+4.0).abs()<1e-5);
        decoder.push(fixture).unwrap();
        assert!(decoder.next_frame().is_some());
        assert!(decoder.set_programme_loudness_metadata(Some(-30.0)).is_err());
        assert!((decoder.source_gain_db()+4.0).abs()<1e-5);
    }
    #[test]
    fn normal_metadata_balance_accounts_for_the_fixed_trim_once() {
        let mut below_target=MpeghDecoder::new().unwrap();
        below_target.set_playback_balance(true);
        below_target.set_programme_loudness_metadata(Some(-10.0)).unwrap();
        assert!((below_target.source_gain_db()+12.0).abs()<1e-5,
            "the fixed trim already puts -10 LUFS below the -18 LUFS target");

        let mut above_target=MpeghDecoder::new().unwrap();
        above_target.set_playback_balance(true);
        above_target.set_programme_loudness_metadata(Some(-5.0)).unwrap();
        assert!((above_target.source_gain_db()+13.0).abs()<1e-5,
            "the -12 dB trim plus one extra dB reaches -18 LUFS");
    }
    #[test]
    fn apple_alignment_without_source_metadata_starts_at_unity_without_fixed_trim() {
        let mut decoder=MpeghDecoder::new().unwrap();
        decoder.set_playback_balance(true);
        decoder.set_apple_loudness(true);
        assert_eq!(decoder.source_gain_db(),0.0);
        decoder.set_programme_loudness_metadata(Some(-10.0)).unwrap();
        assert!((decoder.source_gain_db()+4.0).abs()<1e-5);
    }
    #[test]
    fn apple_alignment_requires_volume_balance_and_does_not_retarget_after_first_pcm() {
        let fixture=include_bytes!("../../../packages/core/mpegh/fixtures/motion.mhas");
        let mut decoder=MpeghDecoder::new().unwrap();
        decoder.set_apple_loudness(true);
        decoder.set_playback_balance(false);
        decoder.set_programme_loudness_metadata(Some(-10.0)).unwrap();
        assert!((decoder.source_gain_db()+12.0).abs()<1e-5,"Apple preference while balance is off must preserve fixed trim");
        decoder.push(fixture).unwrap();
        assert!(decoder.next_frame().is_some());
        decoder.set_playback_balance(true);
        assert!((decoder.source_gain_db()+12.0).abs()<1e-5,"mid-source settings must not add a new gain");

        let mut apple=MpeghDecoder::new().unwrap();
        apple.set_apple_loudness(true);
        apple.set_playback_balance(true);
        apple.set_programme_loudness_metadata(Some(-10.0)).unwrap();
        assert!((apple.source_gain_db()+4.0).abs()<1e-5);
        apple.push(fixture).unwrap();
        assert!(apple.next_frame().is_some());
        apple.set_apple_loudness(false);
        apple.set_playback_balance(false);
        assert!((apple.source_gain_db()+4.0).abs()<1e-5,"live toggles must leave the selected source gain fixed");
    }
    #[test]
    fn playback_and_import_have_independent_pcm_metadata_and_loudness_histories() {
        let bytes=include_bytes!("../../../packages/core/mpegh/fixtures/motion.mhas");
        let expected=capture(bytes,997);
        let mut playback=MpeghDecoder::new().unwrap();
        let mut analysis=MpeghDecoder::new().unwrap();analysis.begin_normalization().unwrap();
        let(mut pcm,mut events,mut references)=(vec![],vec![],vec![]);
        for (index,chunk) in bytes.chunks(997).enumerate() {
            playback.push(chunk).unwrap();
            analysis.push(chunk).unwrap();
            if index%3==0 {drop(MpeghDecoder::new_7_1_4().unwrap());}
            assert!(analysis.next_frame().is_none());
            while let Some((frame,reference))=playback.next_frame_with_reference() {
                for channel in frame.channels {pcm.extend(channel);}
                references.extend(reference.into_iter().flatten());
                events.push(serde_json::to_string(&frame.events).unwrap());
            }
        }
        assert_eq!((pcm,events,references),expected);
        let measurement=analysis.finish_normalization().unwrap();
        assert!(measurement.integrated_lufs.is_some());
        let prepared=analysis.normalization().unwrap().clone();
        let mut replay=MpeghDecoder::new().unwrap();
        replay.use_normalization(prepared.clone()).unwrap();
        assert!(replay.analysis_meter.is_none());
        assert_eq!(replay.source_gain_db(),prepared.source_gain_db);
        let mut invalid=prepared;invalid.policy="old-policy".into();
        assert!(replay.use_normalization(invalid).is_err());
    }
    #[test]
    fn complete_normalization_covers_loud_sections_after_a_quiet_intro() {
        let fixture = include_bytes!("../../../packages/core/mpegh/fixtures/motion.mhas");
        let baseline = capture(fixture, 997);
        let mut decoder = MpeghDecoder::new().unwrap();
        decoder.begin_normalization().unwrap();
        // The old startup policy sees only this quiet introduction and selects
        // unity. The full programme must also account for the later loud music.
        let mut expected_meter = crate::balance::LoudnessMeter::new(48000);
        for amplitude in [0.002, 0.8] {
            let pcm: Vec<Vec<f32>> = (0..2).map(|_| (0..7*48000).map(|i|
                amplitude * (i as f32 * std::f32::consts::TAU * 1000.0 / 48000.0).sin()).collect()).collect();
            decoder.analysis_meter.as_mut().unwrap().push(&pcm);
            expected_meter.push(&pcm);
            if amplitude < 0.01 {
                assert_eq!(crate::balance::master_gain(expected_meter.integrated().integrated_lufs.unwrap(),None),0.0);
            }
        }
        // Exercise the real decoder in analysis mode too: no audible backlog.
        for chunk in fixture.chunks(997) {
            decoder.push(chunk).unwrap();
            assert!(decoder.next_frame_with_reference().is_none());
        }
        let raw = decoder.analysis_meter.as_ref().unwrap().integrated();
        let db = crate::balance::master_gain(raw.integrated_lufs.unwrap(),None);
        assert!(db < -10.0);
        let calibrated = decoder.finish_normalization().unwrap();
        assert!((calibrated.integrated_lufs.unwrap() + 18.0).abs() < 1e-9);
        let gain = 10_f64.powf(db / 20.0) as f32;
        assert_eq!(decoder.source_gain,gain);
        for _ in 0..2 {
            decoder.push(fixture).unwrap();decoder.flush().unwrap();
            let (mut pcm,mut events,mut reference)=(vec![],vec![],vec![]);
            while let Some((frame,r))=decoder.next_frame_with_reference() {
                for channel in &frame.channels {pcm.extend_from_slice(channel);}
                assert_eq!(frame.compatibility_bed.as_ref().unwrap().channels,r);
                reference.extend(r.into_iter().flatten());
                events.push(serde_json::to_string(&frame.events).unwrap());
            }
            assert_eq!(events,baseline.1,"normalization must preserve every object event");
            assert_eq!(pcm,baseline.0.iter().map(|x|x*gain).collect::<Vec<_>>());
            assert_eq!(reference,baseline.2.iter().map(|x|x*gain).collect::<Vec<_>>());
            decoder.reset().unwrap(); // Seeking retains the selected source calibration.
        }
        let mut balance=crate::balance::VolumeBalance::default();
        balance.set_fresh_complete(calibrated).unwrap();balance.enabled=true;
        assert!(matches!(balance.prime_av3a_startup(0,false),Some(sda_native_renderer::Command::SetProgramGain{gain:1.0,..})),"public balance must not repeat the source cut");
    }
    #[test]
    fn apple_normalization_targets_minus_fourteen_and_validates_the_selected_target() {
        let fixture = include_bytes!("../../../packages/core/mpegh/fixtures/motion.mhas");
        let mut decoder = MpeghDecoder::new().unwrap();
        decoder.set_apple_loudness(true);
        decoder.set_playback_balance(true);
        decoder.begin_normalization().unwrap();
        let loud: Vec<Vec<f32>> = (0..2).map(|_| (0..7 * 48000)
            .map(|i| 0.8 * (i as f32 * std::f32::consts::TAU * 1000.0 / 48000.0).sin())
            .collect()).collect();
        decoder.analysis_meter.as_mut().unwrap().push(&loud);
        decoder.push(fixture).unwrap();
        let calibrated = decoder.finish_normalization().unwrap();
        assert!((calibrated.integrated_lufs.unwrap() + 14.0).abs() < 1e-9);
        assert!(decoder.source_gain_db() <= 0.0);

        let prepared = decoder.normalization().unwrap().clone();
        let mut replay = MpeghDecoder::new().unwrap();
        replay.set_apple_loudness(true);
        replay.set_playback_balance(true);
        replay.use_normalization(prepared.clone()).unwrap();
        let mut too_loud = prepared;
        too_loud.measurement.integrated_lufs = Some(-13.9);
        let mut reject = MpeghDecoder::new().unwrap();
        reject.set_apple_loudness(true);
        reject.set_playback_balance(true);
        assert!(reject.use_normalization(too_loud).is_err());

        let mut normal = MpeghDecoder::new().unwrap();
        assert_eq!(normal.target_lufs(), f64::from(crate::balance::PROGRAMME_TARGET_LUFS));
        let mut normal_too_loud = decoder.normalization().unwrap().clone();
        normal_too_loud.target_lufs = f64::from(crate::balance::PROGRAMME_TARGET_LUFS);
        normal_too_loud.measurement.integrated_lufs = Some(-17.9);
        assert!(normal.use_normalization(normal_too_loud).is_err());
    }
    #[test]
    fn prepared_normalization_retargets_between_standard_and_apple_before_pcm_only() {
        let fixture = include_bytes!("../../../packages/core/mpegh/fixtures/motion.mhas");
        let loud: Vec<Vec<f32>> = (0..2)
            .map(|_| {
                (0..7 * 48000)
                    .map(|i| {
                        0.8 * (i as f32 * std::f32::consts::TAU * 1000.0 / 48000.0).sin()
                    })
                    .collect()
            })
            .collect();
        let mut analysis = MpeghDecoder::new().unwrap();
        analysis.begin_normalization().unwrap();
        analysis.analysis_meter.as_mut().unwrap().push(&loud);
        analysis.push(fixture).unwrap();
        analysis.finish_normalization().unwrap();
        let prepared = analysis.normalization().unwrap().clone();
        assert_eq!(prepared.target_lufs, -18.0);
        assert!(prepared.source_gain_db < 0.0);

        let mut replay = MpeghDecoder::new().unwrap();
        replay.set_apple_loudness(true);
        replay.set_playback_balance(true);
        let apple = replay.use_normalization(prepared.clone()).unwrap();
        assert!((apple.integrated_lufs.unwrap() + 14.0).abs() < 1e-9);
        assert!((replay.source_gain_db() - prepared.source_gain_db - 4.0).abs() < 1e-6);
        assert_eq!(replay.normalization().unwrap().target_lufs, -14.0);

        replay.set_apple_loudness(false);
        assert!((replay.source_gain_db() - prepared.source_gain_db).abs() < 1e-6);
        assert_eq!(replay.normalization().unwrap().target_lufs, -18.0);

        replay.push(fixture).unwrap();
        assert!(replay.next_frame().is_some());
        replay.set_apple_loudness(true);
        assert!((replay.source_gain_db() - prepared.source_gain_db).abs() < 1e-6);
    }
    #[test]
    fn normalization_rejects_empty_late_and_truncated_analysis() {
        let fixture=include_bytes!("../../../packages/core/mpegh/fixtures/motion.mhas");
        let mut decoder=MpeghDecoder::new().unwrap();
        decoder.begin_normalization().unwrap();
        assert!(decoder.begin_normalization().is_err());
        assert!(decoder.finish_normalization().is_err());
        decoder.push(&fixture[..fixture.len()-1]).unwrap();
        assert!(decoder.finish_normalization().unwrap_err().contains("truncated"));
        assert!(decoder.begin_normalization().is_err());
    }
    #[test]
    fn quiet_upstream_downmix_cannot_hide_a_loud_captured_scene() {
        let fixture=include_bytes!("../../../packages/core/mpegh/fixtures/motion.mhas");
        let frames={
            let mut decoder=MpeghDecoder::new().unwrap();decoder.push(fixture).unwrap();
            let mut frames=vec![];
            while let Some(f)=decoder.next_frame_with_reference(){frames.push(f);}
            frames
        };
        let mut decoder=MpeghDecoder::new().unwrap();decoder.begin_normalization().unwrap();
        for (mut frame,mut reference) in frames {
            for channel in &mut frame.channels {for x in channel {*x*=128.0;}}
            for channel in &mut reference {for x in channel {*x*=0.001;}}
            decoder.analysis_meter.as_mut().unwrap().push(&reference);
            decoder.analysis_scene.as_mut().unwrap().push(&frame);
            decoder.sample_pos=frame.sample_pos+frame.channels[0].len()as u64;
        }
        let upstream=decoder.analysis_meter.as_ref().unwrap().integrated().integrated_lufs.unwrap_or(f64::NEG_INFINITY);
        let scene=decoder.analysis_scene.as_ref().unwrap().measurement().integrated_lufs.unwrap();
        assert!(upstream < -18.0 && scene > -18.0,"fixture must reproduce a quiet upstream reference and loud raw objects");
        let calibrated=decoder.finish_normalization().unwrap();
        assert!((calibrated.integrated_lufs.unwrap()+18.0).abs()<1e-9);
        assert!((decoder.source_gain_db()-(-18.0-scene)).abs()<1e-5);
    }
    #[test]
    fn lower_cicp_channels_keep_distinct_negative_height_bed_labels() {
        let expected = ["I_L_L045", "I_L_R045", "I_L_000"];
        let labels: Vec<String> = [27, 28, 29]
            .into_iter()
            .enumerate()
            .map(|(i, id)| {
                let label = cicp_label(id);
                assert_eq!(
                    label,
                    Some(expected[i]),
                    "lower CICP speaker {id} lost geometry"
                );
                label.unwrap().into()
            })
            .collect();
        let frame = FrameData {
            downmix_trims: vec![],
            reference_loudness: None,
            compatibility_bed: None,
            codec: "mpegh",
            sample_rate: 48000,
            sample_pos: 0,
            raw_bed_labels: labels.clone(),
            channels: vec![vec![0.001; 1024], vec![0.002; 1024], vec![0.003; 1024]],
            labels: labels.clone(),
            events: vec![],
            object_channels: vec![],
            program_loudness: None,
            ramp_duration: 0,
        };
        let mut router = crate::frame_router::FrameRouter::default();
        let mut commands = router.route(frame).unwrap();
        commands.extend(router.finish().unwrap());
        assert_eq!(router.topology(), (labels.clone(), 0));
        let declarations: Vec<_> = commands
            .iter()
            .filter_map(|c| match c {
                crate::render_command::RenderCommand::Command(crate::Command::AddSource {
                    id,
                    bed_label,
                    ..
                }) => Some((id.clone(), bed_label.clone())),
                _ => None,
            })
            .collect();
        assert_eq!(declarations.len(), 3);
        for i in 0..3 {
            assert_eq!(
                declarations[i],
                (format!("bed:{i}"), Some(labels[i].clone()))
            );
        }
        let entries: Vec<_> = commands
            .iter()
            .filter_map(|c| match c {
                crate::render_command::RenderCommand::PcmFrame { entries, .. } => Some(entries),
                _ => None,
            })
            .flatten()
            .collect();
        assert_eq!(entries.len(), 3);
        for (i, (_, pcm)) in entries.iter().enumerate() {
            assert!(pcm
                .iter()
                .all(|v| (*v - 0.001 * (i + 1) as f32).abs() < 1e-8));
        }
    }

    fn capture(bytes: &[u8], chunk: usize) -> (Vec<f32>, Vec<String>, Vec<f32>) {
        let mut decoder = MpeghDecoder::new().unwrap();
        drop(MpeghDecoder::new().unwrap()); // A second decoder must not replace this history.
        let mut pcm = Vec::new(); let mut events = Vec::new(); let mut references = Vec::new();
        for bytes in bytes.chunks(chunk) {
            decoder.push(bytes).unwrap();
            while let Some((frame, reference)) = decoder.next_frame_with_reference() {
                assert_eq!(reference.len(), 2);
                // Reference PCM includes decoder trimming; source capture uses full access units.
                assert_eq!(reference[0].len(), reference[1].len());
                assert!(!reference[0].is_empty() && reference[0].len() <= 4096);
                references.extend(reference.into_iter().flatten());
                assert_eq!(frame.codec, "mpegh"); assert_eq!(frame.sample_rate, 48000);
                assert_eq!(frame.labels, ["Obj_0", "Obj_1"]);
                assert_eq!(frame.object_channels.len(), 2);
                assert!(!frame.events.is_empty());
                assert!(frame.events.iter().all(|e| e.distance_m.is_none() && !e.distance_infinite));
                for channel in frame.channels { pcm.extend(channel); }
                events.push(serde_json::to_string(&frame.events).unwrap());
            }
        }
        decoder.flush().unwrap();
        (pcm, events, references)
    }
    // A real iPhone crash had a 544 KiB GCD worker stack. This must exercise
    // MHAS config/frame parsing, not just construction or an empty feed. The
    // old ~1 MiB DRC local aborts this process with stack overflow.
    #[test]
    fn mhas_decode_fits_ios_dispatch_stack_without_changing_pcm_or_metadata() {
        let fixture = include_bytes!("../../../packages/core/mpegh/fixtures/motion.mhas");
        let baseline = capture(fixture, fixture.len());
        // MHAS packet type 22, label 0, length 1: zero loudness entries,
        // no album entries or extensions. Exercise the changed branch too.
        let mut with_loudness = vec![0xe1, 0xe0, 0x01, 0x00];
        with_loudness.extend_from_slice(fixture);
        assert!(capture(&with_loudness, 997) == baseline, "loudness packet changes PCM/OAM");
        for layout in [2, 19] {
            let with_loudness = with_loudness.clone();
            let result = std::thread::Builder::new()
                .name("ios-544k-decode-regression".into())
                .stack_size(544 * 1024)
                .spawn(move || {
                    if layout == 2 { return Some(capture(&with_loudness, 997)); }
                    let mut decoder = MpeghDecoder::new_7_1_4().unwrap();
                    let mut samples = 0;
                    for bytes in with_loudness.chunks(997) {
                        decoder.push(bytes).unwrap();
                        while let Some(frame) = decoder.next_frame() {
                            assert_eq!(frame.channels.len(), 12);
                            assert!(frame.channels.iter().flatten().all(|s| s.is_finite()));
                            samples += frame.channels[0].len();
                        }
                    }
                    decoder.flush().unwrap();
                    assert!(samples > 48000);
                    None
                }).unwrap().join().unwrap();
            if let Some(result) = result { assert!(result == baseline, "small-stack PCM/OAM differs"); }
        }
    }
    #[test]
    fn speakers_7_1_4_are_real_chunk_invariant_pcm_with_independent_contexts() {
        let fixture = include_bytes!("../../../packages/core/mpegh/fixtures/motion.mhas");
        let decode = |chunk| {
            let mut decoder = MpeghDecoder::new_7_1_4().unwrap();
            drop(MpeghDecoder::new().unwrap());
            let mut pcm = vec![];
            for bytes in fixture.chunks(chunk) {
                decoder.push(bytes).unwrap();
                while let Some(frame) = decoder.next_frame() {
                    assert_eq!(frame.labels, ["L","R","C","LFE","Lb","Rb","Ls","Rs","Tfl","Tfr","Tbl","Tbr"]);
                    assert_eq!(frame.sample_rate, 48000);
                    assert!(!frame.events.is_empty() && frame.object_channels.is_empty());
                    assert_eq!(frame.channels.len(), 12);
                    assert!(frame.channels.iter().all(|c| c.len() == frame.channels[0].len()));
                    pcm.extend(frame.channels.into_iter().flatten());
                }
            }
            decoder.flush().unwrap();
            pcm
        };
        let baseline = decode(fixture.len());
        assert!(!baseline.is_empty() && baseline.iter().all(|s| s.is_finite()));
        assert!(baseline.iter().any(|s| s.abs() > 0.00001));
        for chunk in [1,7,1024] { assert_eq!(decode(chunk), baseline); }
        let mut decoder = MpeghDecoder::new_7_1_4().unwrap();
        decoder.push(&fixture[..fixture.len()-1]).unwrap();
        assert!(decoder.flush().is_err());
    }
    #[test]
    fn windows_fixture_is_chunk_invariant_with_independent_contexts_and_strict_eof() {
        let fixture = include_bytes!("../../../packages/core/mpegh/fixtures/motion.mhas");
        let baseline = capture(fixture, fixture.len());
        assert!(!baseline.0.is_empty());
        for chunk in [1, 7, 1024] { assert_eq!(capture(fixture, chunk), baseline); }
        let mut decoder = MpeghDecoder::new().unwrap();
        decoder.push(&fixture[..fixture.len()-1]).unwrap();
        assert!(decoder.flush().unwrap_err().contains("truncated"));
        drop(decoder);
        let mut decoder = MpeghDecoder::new().unwrap();
        decoder.push(fixture).unwrap();
        decoder.flush().unwrap();
    }
}
