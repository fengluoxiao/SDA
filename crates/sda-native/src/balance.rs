//! Native programme normalization: one selected gain per source instance.
//! Standard playback uses existing source metadata. Explicit analysis and ADM
//! can still supply their own programme references.
use sda_core::FrameData;
use sda_native_renderer::Command;

pub const MIN_BLOCKS: usize = 57;
pub const PROGRAMME_BALANCE_POLICY: &str = "fixed-startup-reference-v1";
pub const MPEGH_BALANCE_POLICY: &str = "fixed-360ra-trim-and-metadata-target-v2";
pub const PROGRAMME_TARGET_LUFS: f32 = -18.0;
pub const APPLE_TARGET_LUFS: f32 = -14.0;
pub const APPLE_LOUDNESS_POLICY: &str = "fixed-per-track-sound-check-v1";
/// Shared stereo / Audio Vivid decoded preroll; silence must not hold playback forever.
pub const AV3A_STARTUP_MAX_SECONDS: u64 = 7;
pub use sda_core::loudness::{LoudnessMeter, ReferenceLoudness as Measurement};
pub fn master_gain(lufs: f64, peak: Option<f64>) -> f64 {
    master_gain_for_target(lufs, peak, f64::from(PROGRAMME_TARGET_LUFS))
}
pub fn master_gain_for_target(lufs: f64, peak: Option<f64>, target_lufs: f64) -> f64 {
    if !lufs.is_finite() {
        return 0.0;
    }
    let target = (target_lufs - lufs).clamp(-60.0, 60.0).min(0.0);
    peak.filter(|v| v.is_finite())
        .map_or(target, |v| target.min(-1.0 - v))
}
pub fn stereo_master(f: &FrameData) -> bool {
    f.codec != "adm"
        && f.channels.len() == 2
        && f.labels.len() == 2
        && f.object_channels.is_empty()
        && f.events.is_empty()
        && ["L", "Left", "FrontLeft"].contains(&f.labels[0].as_str())
        && ["R", "Right", "FrontRight"].contains(&f.labels[1].as_str())
}
pub(crate) fn av3a_bed(frame: &FrameData) -> bool {
    frame.codec == "av3a" && frame.sample_rate == 48000 && frame.channels.len() == 12
        && frame.labels == ["L","R","C","LFE","Lb","Rb","Ls","Rs","Tfl","Tfr","Tbl","Tbr"]
        && frame.events.is_empty() && frame.object_channels.is_empty()
}
/// Verified programme masters, including the MPEG-H pre-limiter stereo tap.
/// Never infer a master from a subset of an object programme.
pub(crate) fn startup_program(frame: &FrameData) -> bool {
    frame.codec != "mpegh" && !immediate_startup_program(frame) && frame.reference_loudness.is_some()
}
/// Programmes that must start on their first decoded frame without waiting for
/// a measurement. An untagged stream keeps its codec's existing base level.
pub(crate) fn immediate_startup_program(frame: &FrameData) -> bool {
    matches!(
        frame.codec,
        "alac" | "ac3" | "eac3" | "ac4" | "av3a" | "truehd" | "mlpa"
    ) || stereo_master(frame)
        || crate::alac_pcm::is_upmixed(frame)
}
pub struct PendingFrame {
    pub frame: FrameData,
    pub measurement: Option<Measurement>,
}
#[derive(Default)]
pub struct VolumeBalance {
    pub enabled: bool,
    pub eligible: bool,
    non_stereo_seen: bool,
    meter: Option<LoudnessMeter>,
    decoded_reference: Option<Measurement>,
    /// Keep the first usable reference independent of decoder batch size or bypass state.
    startup_reference: Option<Measurement>,
    programme_loudness_lufs: Option<f64>,
    post_counter: usize,
    cached: Option<Measurement>,
    settled: bool,
    fresh_complete: bool,
    rendered_reference:Option<Measurement>,
    pub gain_db: f64,
    pub source_trim_gain_db:f64,
    completed: bool,
    seek_preserved: bool,
    mpegh_reference: bool,
    apple_loudness: bool,
    source_apple_loudness: Option<bool>,
}
impl VolumeBalance {
    pub fn set_apple_loudness(&mut self, enabled: bool) { self.apple_loudness = enabled; }
    pub fn apple_loudness(&self) -> bool { self.apple_loudness }
    pub(crate) fn lock_source_apple_loudness(&mut self) -> bool {
        *self.source_apple_loudness.get_or_insert(self.enabled && self.apple_loudness)
    }
    fn effective_apple_loudness(&self) -> bool {
        self.source_apple_loudness.unwrap_or(self.enabled && self.apple_loudness)
    }
    pub fn target_lufs(&self) -> f64 {
        f64::from(if self.effective_apple_loudness() { APPLE_TARGET_LUFS } else { PROGRAMME_TARGET_LUFS })
    }
    pub(crate) fn set_programme_loudness_lufs(&mut self, value: Option<f64>) {
        self.programme_loudness_lufs = value;
    }
    pub(crate) fn programme_loudness_lufs(&self) -> Option<f64> { self.programme_loudness_lufs }
    pub fn reset(&mut self) {
        let enabled = self.enabled;
        let apple_loudness = self.apple_loudness;
        *self = Self {
            enabled,
            apple_loudness,
            ..Default::default()
        };
    }
    pub fn preserve_for_seek(&mut self) {
        self.seek_preserved=true;
        self.completed=false;
        // An already selected programme gain belongs to the source, not the
        // position. Never replace it with a measurement of a seeked excerpt.
        if self.settled { self.startup_reference=None; }
    }
    pub fn set_cached(&mut self, cached: Measurement) {
        if self.fresh_complete || self.decoded_reference.is_some() || self.settled {return;}
        self.cached = if cached.blocks >= MIN_BLOCKS
            && cached.integrated_lufs.is_some_and(|v| v.is_finite())
        {
            Some(cached)
        } else {
            None
        };
        self.settled = false;
    }
    pub fn reference_policy(&self) -> &'static str {
        if self.mpegh_reference { MPEGH_BALANCE_POLICY }
        else if self.fresh_complete { crate::stereo_reference::POLICY } else { PROGRAMME_BALANCE_POLICY }
    }
    pub fn set_fresh_complete(&mut self, measurement: Measurement) -> Result<(), String> {
        if self.settled || self.meter.is_some() || self.decoded_reference.is_some() {
            return Err("complete stereo reference must be selected before source PCM".into());
        }
        self.cached = Some(measurement);
        self.fresh_complete = true;
        self.startup_reference = None;
        Ok(())
    }
    pub fn set_fresh_complete_with_renderer(&mut self,source:Measurement,rendered:Option<Measurement>)->Result<(),String>{
        self.set_fresh_complete(source)?;self.rendered_reference=rendered;Ok(())
    }
    fn selected_gain(&self,measurement:&Measurement,peak:Option<f64>)->Option<f64>{
        let target=self.target_lufs();
        let trim_db=self.source_trim_gain_db;
        let source=measurement.integrated_lufs.filter(|v|v.is_finite()).map(|v|
            master_gain_for_target(v+trim_db,peak.map(|value|value+trim_db),target));
        let rendered=self.rendered_reference.as_ref().and_then(|m|m.integrated_lufs.filter(|v|v.is_finite()).map(|v|
            master_gain_for_target(v+trim_db,m.true_peak_dbtp.map(|value|value+trim_db),target)));
        match(source,rendered){(Some(a),Some(b))=>Some(a.min(b)),(a,b)=>a.or(b)}
    }
    fn metadata_gain(&self, source_lufs: f64) -> f64 {
        master_gain_for_target(
            source_lufs + self.source_trim_gain_db,
            None,
            self.target_lufs(),
        )
    }
    pub(crate) fn prepare_playback(&mut self, frame: FrameData) -> PendingFrame {
        self.mpegh_reference = frame.codec == "mpegh";
        if self.mpegh_reference {
            return PendingFrame { frame, measurement: None };
        }
        if immediate_startup_program(&frame) {
            let measurement = frame.reference_loudness.clone();
            if let Some(reference) = &measurement {
                self.record_decoded_reference(reference);
            }
            return PendingFrame { frame, measurement };
        }
        self.measure(frame, None)
    }
    fn record_decoded_reference(&mut self, measurement: &Measurement) {
        if self.decoded_reference.is_none() && !self.fresh_complete {
            self.cached = None;
            if !self.settled {
                self.meter = None;
                self.post_counter = 0;
                self.startup_reference = None;
            }
        }
        self.decoded_reference = Some(measurement.clone());
        if self.startup_reference.is_none()
            && measurement.blocks >= MIN_BLOCKS
            && measurement.integrated_lufs.is_some_and(f64::is_finite)
        {
            self.startup_reference = Some(measurement.clone());
        }
    }
    pub fn measure(&mut self, frame: FrameData, reference: Option<Vec<Vec<f32>>>) -> PendingFrame {
        self.mpegh_reference = frame.codec == "mpegh";
        // MPEG-H playback already applies the same fixed -12 dB source trim
        // as stereo, starting with the first decoded PCM. Do not meter an intro
        // or acquire another programme attenuation later in the song.
        if self.mpegh_reference { return PendingFrame {frame,measurement:None}; }
        if self.seek_preserved && self.settled { return PendingFrame {frame,measurement:None}; }
        let channels = if crate::alac_pcm::is_upmixed(&frame) {
            reference.as_deref()
        } else if stereo_master(&frame) || av3a_bed(&frame) {
            Some(frame.channels.as_slice())
        } else {
            None
        };
        let mut measurement = frame.reference_loudness.clone();
        if measurement.is_some() {
            self.record_decoded_reference(measurement.as_ref().expect("checked above"));
        }
        if let Some(channels) = channels.filter(|_| measurement.is_none()) {
            self.meter
                .get_or_insert_with(|| if av3a_bed(&frame) { LoudnessMeter::speakers_7_1_4() } else { LoudnessMeter::new(frame.sample_rate) })
                .push(channels);
            self.post_counter += 1;
            if self.post_counter % 8 == 0 {
                measurement = self.meter.as_ref().map(LoudnessMeter::integrated);
            }
        }
        if self.startup_reference.is_none() {
            self.startup_reference = measurement.as_ref().filter(|m| m.blocks >= MIN_BLOCKS
                && m.integrated_lufs.is_some_and(|v| v.is_finite())).cloned();
        }
        PendingFrame { frame, measurement }
    }
    pub fn startup_measurement_ready(&self) -> bool {
        if self.mpegh_reference { return false; }
        self.cached.is_some() || self.startup_reference.is_some() || self.decoded_reference.as_ref().is_some_and(|m|m.blocks>=MIN_BLOCKS) || self.meter.as_ref().is_some_and(|meter| meter.integrated().blocks >= MIN_BLOCKS)
    }
    /// Use the normal measurement/target before any PCM is made audible. This
    /// consumes the existing decode preroll, never a second pass or cache.
    pub fn prime_av3a_startup(&mut self, origin: u64, ended: bool) -> Option<Command> {
        self.prime_startup(origin, ended, false)
    }
    /// Select one fixed programme gain before the first audible PCM. Immediate
    /// metadata codecs settle to unity when no complete reference is available,
    /// so a later measurement cannot retarget an already-started track.
    pub fn prime_startup(&mut self, origin: u64, ended: bool, allow_unmeasured: bool) -> Option<Command> {
        if self.mpegh_reference || !self.enabled || self.settled { return None; }
        let m = self.cached.clone().or_else(|| self.startup_reference.clone()).or_else(|| self.decoded_reference.clone()).or_else(|| self.meter.as_ref().map(LoudnessMeter::integrated));
        if let Some(lufs) = self.programme_loudness_lufs {
            self.gain_db = self.metadata_gain(lufs);
            self.settled = true;
            return Some(Command::SetProgramGain { gain: 10_f64.powf(self.gain_db / 20.0) as f32, at: Some(origin) });
        }
        // A frozen reference has already passed its route-specific threshold.
        let ready = m.as_ref().is_some_and(|m| ended || m.blocks >= MIN_BLOCKS || self.startup_reference.is_some() || self.fresh_complete);
        if !ready {
            if !allow_unmeasured { return None; }
            self.gain_db = 0.0;
            self.settled = true;
            return Some(Command::SetProgramGain { gain: 1.0, at: Some(origin) });
        }
        self.gain_db = m.as_ref().and_then(|m| self.selected_gain(m,m.true_peak_dbtp)).unwrap_or(0.0);
        self.settled = true;
        Some(Command::SetProgramGain { gain: 10_f64.powf(self.gain_db / 20.0) as f32, at: Some(origin) })
    }
    pub fn route(&mut self, frame: &PendingFrame) -> Vec<Command> {
        let f = &frame.frame;
        let stereo = f.codec != "mpegh" && (stereo_master(f) || crate::alac_pcm::is_upmixed(f));
        // A source tag describes the entire selected track, even when later
        // frames carry no reference or switch between bed and object data.
        let dolby_reference = matches!(f.codec, "ac3" | "eac3") && (f.compatibility_bed.is_some()
            || (f.object_channels.is_empty() && f.events.is_empty()
                && !f.labels.iter().any(|label| label.starts_with("Obj_"))));
        let referenced = self.programme_loudness_lufs.is_some() || f.reference_loudness.is_some()
            || matches!(f.codec, "av3a" | "ac4") || dolby_reference;
        if f.codec != "mpegh" && !referenced && !stereo {
            self.non_stereo_seen = true;
        }
        let eligible = !self.non_stereo_seen && (f.codec == "mpegh" || referenced || stereo);
        let mut commands = vec![];
        if eligible != self.eligible {
            self.eligible = eligible;
            commands.push(Command::SetProgramEnabled {
                enabled: self.enabled && eligible,
            });
        }
        if !eligible {
            return commands;
        }
        if f.codec == "mpegh" {
            self.mpegh_reference=true;
            if !self.settled {
                self.gain_db=0.;
                self.settled=true;
                // Establish unity programme gain before this source's first
                // PCM. Its fixed attenuation lives in the decoder, once only.
                commands.push(Command::SetProgramGain {gain:1.,at:Some(f.sample_pos)});
            }
            return commands;
        }
        // A louder later section, late cache delivery, bypass or upmix toggle
        // must not acquire a second normalization envelope for this source.
        // Metering continues in measure() so a complete decode can be cached.
        if self.settled { return commands; }
        if immediate_startup_program(f) {
            let ready = self.cached.as_ref()
                .or(self.startup_reference.as_ref())
                .or(self.decoded_reference.as_ref())
                .or(frame.measurement.as_ref())
                .filter(|m| self.fresh_complete || m.blocks >= MIN_BLOCKS);
            self.gain_db = self.programme_loudness_lufs
                .map(|lufs| self.metadata_gain(lufs))
                .or_else(|| ready.and_then(|m| self.selected_gain(m, m.true_peak_dbtp)))
                .unwrap_or(0.0);
            self.settled = true;
            commands.push(Command::SetProgramGain {
                gain: 10_f64.powf(self.gain_db / 20.0) as f32,
                at: Some(f.sample_pos),
            });
            return commands;
        }
        let measurement = self.cached.as_ref()
            .or(self.startup_reference.as_ref())
            .or(frame.measurement.as_ref());
        if let Some(m) = measurement.filter(|m| self.fresh_complete || m.blocks >= MIN_BLOCKS) {
            if let Some(gain) = self.selected_gain(m,if f.codec != "mpegh" && (stereo || referenced) {m.true_peak_dbtp}else{None}) {
                self.gain_db = gain;
                self.settled = true;
                // Startup preroll applies this at the source origin. Live user
                // activation uses the same reference and the renderer's existing
                // linked short ramp, never a staircase scheduled seconds ahead.
                commands.push(Command::SetProgramGain {
                    gain: 10_f64.powf(self.gain_db / 20.0) as f32,
                    at: Some(f.sample_pos),
                });
            }
        }
        commands
    }
    pub fn finish(&mut self) {
        self.completed = true;
    }
    pub fn complete_measurement(&self) -> Option<Measurement> {
        if self.seek_preserved || self.mpegh_reference {return None;}
        // Object references are measured during this playback, not persisted as a stereo/bed cache.
        if self.decoded_reference.is_some() {return None;}
        let m = self.decoded_reference.clone().or_else(|| self.meter.as_ref().map(LoudnessMeter::integrated))?;
        (self.completed && self.eligible && m.blocks >= MIN_BLOCKS && m.integrated_lufs.is_some())
            .then_some(m)
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    fn av3a_frame(at: u64) -> FrameData {
        let mut f = frame("av3a", at);
        f.labels = ["L","R","C","LFE","Lb","Rb","Ls","Rs","Tfl","Tfr","Tbl","Tbr"].iter().map(|s|s.to_string()).collect();
        f.raw_bed_labels = f.labels.clone(); f.channels = vec![vec![0.0;1024];12]; f
    }
    #[test]
    fn mpegh_optional_reference_does_not_gate_startup_or_ride_later_sections() {
        let mut balance=VolumeBalance::default();balance.enabled=true;
        let mut f=frame("mpegh",0);f.labels=vec!["Obj_0".into()];f.channels=vec![vec![0.;1024]];
        f.object_channels=vec![sda_core::ObjectChannelDecl{id:0,channel:0}];
        assert!(!startup_program(&f));
        let pending=balance.measure(f,None);
        balance.set_cached(Measurement{integrated_lufs:Some(-2.),blocks:100,true_peak_dbtp:Some(25.)});
        assert!(balance.prime_av3a_startup(0,false).is_none());
        assert!(balance.route(&pending).iter().any(|c|matches!(c,Command::SetProgramGain{gain:1.0,at:Some(0)})));
        assert!(balance.meter.is_none());
        balance.cached=None;
        for (n,lufs) in [(150,-1.),(200,-20.),(1000,-5.)] {
            let later=PendingFrame{frame:frame("mpegh",n as u64*4800),measurement:Some(Measurement{integrated_lufs:Some(lufs),blocks:n,true_peak_dbtp:Some(30.)})};
            assert!(!balance.route(&later).iter().any(|c|matches!(c,Command::SetProgramGain{..})),"steady playback must not acquire a new automatic envelope");
            assert_eq!(balance.gain_db,0.);
        }
        drop(pending);
    }
    #[test]
    fn object_reference_is_eligible_without_treating_objects_as_speakers() {
        for codec in ["av3a","eac3","future-object-format"] {
            let mut b=VolumeBalance::default();b.enabled=true;
            let mut f=frame(codec,0);f.labels=vec!["Obj_42".into()];f.channels=vec![vec![0.;1024]];f.object_channels=vec![sda_core::ObjectChannelDecl{id:42,channel:0}];
            f.reference_loudness=Some(Measurement{integrated_lufs:Some(-10.),blocks:100,true_peak_dbtp:Some(-2.)});
            assert_eq!(startup_program(&f),codec=="future-object-format",
                "known immediate codecs settle on the first frame; unknown object codecs retain the reference gate");
            let pending=b.measure(f,None);
            assert!(b.startup_measurement_ready());assert!(b.prime_av3a_startup(0,false).is_some());
            let commands=b.route(&pending);assert!(b.eligible);assert_eq!(b.gain_db,-8.);
            assert!(commands.iter().any(|c|matches!(c,Command::SetProgramEnabled{enabled:true})));
            assert!(b.meter.is_none(),"shared decoded reference must not be measured a second time");
            b.set_cached(Measurement{integrated_lufs:Some(-2.),blocks:100,true_peak_dbtp:Some(-2.)});b.route(&pending);assert_eq!(b.gain_db,-8.);
            b.finish();assert!(b.complete_measurement().is_none());
            b.reset();assert!(!b.startup_measurement_ready());assert!(b.decoded_reference.is_none());
        }
    }
    #[test]
    fn fresh_complete_av3a_reference_survives_partial_decoder_reference() {
        let full = Measurement { integrated_lufs:Some(-3.0), blocks:2321, true_peak_dbtp:Some(2.0) };
        let mut balance = VolumeBalance { enabled:true, ..Default::default() };
        balance.set_fresh_complete(full).unwrap();
        for (at, lufs) in [(0,-9.0),(48000,-5.0),(96000,-20.0)] {
            let mut frame=av3a_frame(at);
            frame.reference_loudness=Some(Measurement {integrated_lufs:Some(lufs),blocks:57,true_peak_dbtp:Some(0.0)});
            let pending=balance.measure(frame,None);
            balance.route(&pending);
            assert!((balance.gain_db+15.0).abs()<1e-8, "partial intro must not replace the complete source reference");
            assert!(balance.fresh_complete);
        }
    }
    #[test]
    fn av3a_balance_settles_before_first_pcm_and_never_acquires_a_late_cut() {
        let mut vivid=VolumeBalance {enabled:true,..Default::default()};
        for (at,blocks,lufs,peak) in [(0,0,None,3.0),(19200,1,Some(-5.0),3.0),(268800,56,Some(-5.0),3.0),
            (273600,57,Some(-5.0),3.0),(513600,107,Some(-1.0),3.0),(753600,157,Some(-28.0),-20.0),(993600,207,Some(-5.0),3.0)] {
            let m=Measurement {integrated_lufs:lufs,blocks,true_peak_dbtp:Some(peak)};
            let extract=|commands:Vec<Command>| commands.into_iter().filter_map(|c|if let Command::SetProgramGain{gain,at}=c {Some((gain,at))}else{None}).collect::<Vec<_>>();
            let actual=extract(vivid.route(&PendingFrame{frame:av3a_frame(at),measurement:Some(m.clone())}));
            if at == 0 {
                assert!(actual.iter().any(|(gain,at)|*gain==1.0 && *at==Some(0)),"the shared source trim is already active before first PCM");
            } else {
                assert!(actual.is_empty(),"late decoder references must not change an audible programme");
            }
            assert_eq!(vivid.gain_db,0.0);
        }
    }
    #[test]
    fn av3a_balance_uses_twelve_bed_weights_with_existing_toggle_behavior() {
        let mut b=VolumeBalance::default();let pending=b.measure(av3a_frame(0),None);
        let commands=b.route(&pending);
        assert!(b.eligible);assert!(commands.iter().any(|c|matches!(c,Command::SetProgramEnabled{enabled:false})));
    }


    #[test]
    fn cold_alac_starts_at_unity_without_a_late_measurement_cut() {
        let mut b = VolumeBalance { enabled: true, ..Default::default() };
        let early = PendingFrame {
            frame: frame("alac", 61440),
            measurement: Some(Measurement { integrated_lufs: Some(-10.0), blocks: 10, true_peak_dbtp: Some(-2.0) }),
        };
        let commands = b.route(&early);
        assert!(b.settled);
        assert_eq!(b.gain_db, 0.0);
        assert!(commands.iter().any(|c| matches!(c, Command::SetProgramGain { gain, at: Some(61440) } if *gain == 1.0)));
        let later = PendingFrame {
            frame: frame("alac", 122880),
            measurement: Some(Measurement { integrated_lufs: Some(-4.0), blocks: MIN_BLOCKS, true_peak_dbtp: Some(-1.0) }),
        };
        let commands = b.route(&later);
        assert!(!commands.iter().any(|c| matches!(c, Command::SetProgramGain { .. })));
        assert_eq!(b.gain_db, 0.0);
        assert!(b.complete_measurement().is_none());
    }

    #[test]
    fn alac_first_frame_is_immediate_while_full_cache_and_other_codecs_keep_their_rules() {
        let pending = |codec, blocks, lufs| PendingFrame {
            frame: frame(codec,48000),
            measurement: Some(Measurement { integrated_lufs:lufs, blocks, true_peak_dbtp:Some(-3.0) }),
        };
        let mut b=VolumeBalance::default();
        b.route(&pending("alac",0,None));
        assert!(b.settled); assert_eq!(b.gain_db,0.0);
        b.route(&pending("alac",6,Some(-10.0)));
        assert!(b.settled); assert_eq!(b.gain_db,0.0);
        b.reset();
        b.set_cached(Measurement { integrated_lufs:Some(-12.0), blocks:100, true_peak_dbtp:Some(-3.0) });
        b.route(&pending("alac",7,Some(-6.0)));
        assert_eq!(b.gain_db,-6.0); // Full measurement wins over provisional data.
        b.reset();
        b.route(&pending("mp3",7,Some(-10.0)));
        assert!(b.settled); assert_eq!(b.gain_db,0.0);
        b.reset();
        let mut spatial = pending("adm",7,Some(-10.0));
        let measurement = spatial.measurement.clone();
        spatial.frame.labels=vec!["Obj_0".into()]; spatial.frame.raw_bed_labels=vec!["Obj_0".into()];
        spatial.frame.channels=vec![vec![0.0;1024]]; spatial.frame.reference_loudness=measurement;
        b.route(&spatial);
        assert!(!b.settled); assert_eq!(b.gain_db,0.0);
        b.reset();
        b.route(&pending("alac",7,Some(-10.0)));
        assert!(b.settled); assert_eq!(b.gain_db,0.0); // No delayed cold-start cut.
    }

    #[test]
    fn speaker_meter_excludes_lfe_and_retains_stereo_calibration() {
        let tone: Vec<f32> = (0..48000).map(|i| 0.5*(i as f32*std::f32::consts::TAU*1000.0/48000.0).sin()).collect();
        let mut lfe_only = vec![vec![0.0;48000];12]; lfe_only[3] = tone.clone();
        let mut meter = LoudnessMeter::speakers_7_1_4(); meter.push(&lfe_only);
        assert!(meter.integrated().integrated_lufs.is_none());
        let mut speakers = vec![vec![0.0;48000];12]; speakers[0] = tone.clone(); speakers[1] = tone.clone();
        let mut multichannel = LoudnessMeter::speakers_7_1_4(); multichannel.push(&speakers);
        let mut stereo = LoudnessMeter::new(48000); stereo.push(&[tone.clone(),tone]);
        assert_eq!(multichannel.integrated().integrated_lufs,stereo.integrated().integrated_lufs);
        assert_eq!(multichannel.integrated().true_peak_dbtp,stereo.integrated().true_peak_dbtp);
    }
    #[test]
    fn startup_and_live_toggle_use_the_same_first_ready_programme_reference() {
        for codec in ["adm"] {
            let mut startup = VolumeBalance { enabled: true, ..Default::default() };
            let mut live = VolumeBalance::default();
            for (blocks, lufs) in [(56, -15.0), (57, -14.75), (61, -14.5)] {
                let mut f = frame(codec, blocks as u64 * 4800);
                f.reference_loudness = Some(Measurement { integrated_lufs: Some(lufs), blocks, true_peak_dbtp: Some(-1.5) });
                let mut startup_frame = frame(codec, blocks as u64 * 4800);
                startup_frame.reference_loudness = f.reference_loudness.clone();
                startup.measure(startup_frame, None);
                let pending = live.measure(f, None); live.route(&pending);
            }
            startup.prime_av3a_startup(0, false).expect("ready programme");
            assert_eq!(startup.gain_db, live.gain_db, "{codec}: decoder batching must not select a different reference");
            assert_eq!(startup.gain_db, -3.25);
            live.enabled = true;
            let pending = live.measure(frame(codec, 62 * 4800), None); live.route(&pending);
            assert_eq!(live.gain_db, startup.gain_db, "{codec}: live activation retains the same normalization");
        }
    }
    #[test]
    fn alac_metadata_reference_settles_before_first_pcm() {
        let mut b = VolumeBalance { enabled: true, ..Default::default() };
        let mut f = frame("alac", 48000);
        f.reference_loudness = Some(Measurement { integrated_lufs: Some(-14.75), blocks: MIN_BLOCKS, true_peak_dbtp: Some(-1.5) });
        b.measure(f, None);
        assert!(b.startup_measurement_ready());
        assert!(b.prime_av3a_startup(0, false).is_some());
        assert_eq!(b.gain_db, -3.25);
    }
    #[test]
    fn mpegh_reference_cannot_replace_the_fixed_source_trim_with_another_cut() {
        let mut startup = VolumeBalance { enabled: true, ..Default::default() };
        let mut live = VolumeBalance::default();
        let mut f = frame("mpegh", 0);
        f.reference_loudness = Some(Measurement { integrated_lufs: Some(-14.75), blocks: MIN_BLOCKS, true_peak_dbtp: Some(6.0) });
        let mut startup_frame = frame("mpegh", 0);
        startup_frame.reference_loudness = f.reference_loudness.clone();
        startup.measure(startup_frame, None);
        assert!(startup.prime_av3a_startup(0, false).is_none());
        let pending = live.measure(f, None); live.route(&pending);
        assert_eq!(startup.gain_db, 0.);
        assert_eq!(live.gain_db, 0.);
        assert!(startup.meter.is_none() && live.meter.is_none());
        assert!(live.decoded_reference.is_none());
    }

    pub(super) fn frame(codec: &'static str, at: u64) -> FrameData {
        FrameData { downmix_trims: vec![], reference_loudness: None, compatibility_bed: None,
            codec,
            sample_rate: 48000,
            sample_pos: at,
            channels: vec![vec![0.0; 1024]; 2],
            labels: vec!["L".into(), "R".into()],
            raw_bed_labels: vec!["L".into(), "R".into()],
            object_channels: vec![],
            events: vec![],
            program_loudness: None,
            ramp_duration: 0,
        }
    }
    fn fixture() -> serde_json::Value {
        serde_json::from_str(include_str!("balance-windows-fixtures.json")).unwrap()
    }
    #[test]
    fn windows_meter_vectors_match_at_all_interpolation_rates_and_chunk_sizes() {
        for wave in fixture()["waves"].as_array().unwrap() {
            let rate = wave["rate"].as_u64().unwrap() as u32;
            for chunk in [997, 4096] {
                let mut meter = LoudnessMeter::new(rate);
                let count = (rate as f64 * 6.4).round() as usize;
                for start in (0..count).step_by(chunk) {
                    let channels: Vec<Vec<f32>> = (0..2)
                        .map(|ch| {
                            (start..(start + chunk).min(count))
                                .map(|i| {
                                    let amp = if (i as f64) < rate as f64 * 1.1 {
                                        0.012
                                    } else {
                                        0.42
                                    };
                                    (amp * ((2.0 * std::f64::consts::PI * 997.0 * i as f64
                                        / rate as f64
                                        + ch as f64 * 0.3)
                                        .sin()
                                        + 0.13
                                            * (2.0 * std::f64::consts::PI * 17003.0 * i as f64
                                                / rate as f64)
                                                .sin())) as f32
                                })
                                .collect()
                        })
                        .collect();
                    meter.push(&channels);
                }
                let m = meter.integrated();
                assert_eq!(m.blocks, wave["blocks"].as_u64().unwrap() as usize);
                assert!(
                    (m.integrated_lufs.unwrap() - wave["integratedLufs"].as_f64().unwrap()).abs()
                        < 1e-6,
                    "rate={rate}"
                );
                assert!(
                    (m.true_peak_dbtp.unwrap() - wave["truePeakDbtp"].as_f64().unwrap()).abs()
                        < 1e-6,
                    "peak rate={rate}"
                );
            }
        }
        let mut silence = LoudnessMeter::new(48000);
        silence.push(&vec![vec![0.0; 48000]; 2]);
        assert_eq!(silence.integrated().integrated_lufs, None);
        assert_eq!(silence.integrated().blocks, 0);
        assert!(serde_json::to_string(&silence.integrated())
            .unwrap()
            .contains("null"));
    }
    #[test]
    fn protective_gain_formula_is_preserved_without_replaying_the_legacy_staircase() {
        for v in fixture()["gains"].as_array().unwrap() {
            assert_eq!(master_gain(v["lufs"].as_f64().unwrap(),v["peak"].as_f64()),v["gainDb"].as_f64().unwrap());
        }
        assert_eq!(master_gain(f64::NAN,Some(-1.)),0.);
        let mut balance=VolumeBalance {enabled:true,..Default::default()};
        let mut selected=None;
        for step in fixture()["schedule"].as_array().unwrap() {
            let m=Measurement {integrated_lufs:step["lufs"].as_f64(),blocks:step["blocks"].as_u64().unwrap() as usize,true_peak_dbtp:step["peak"].as_f64()};
            let at=step["at"].as_u64().unwrap();
            let mut f=frame("adm",at);
            f.labels=vec!["Obj_0".into()]; f.raw_bed_labels=vec!["Obj_0".into()];
            f.channels=vec![vec![0.0;1024]]; f.reference_loudness=Some(m.clone());
            let commands=balance.route(&PendingFrame{frame:f,measurement:Some(m.clone())});
            let gains:Vec<_>=commands.iter().filter_map(|c|if let Command::SetProgramGain{gain,at}=c {Some((*gain,*at))}else{None}).collect();
            if selected.is_none() && m.blocks>=MIN_BLOCKS && m.integrated_lufs.is_some_and(|v|v.is_finite()) {
                let db=master_gain(m.integrated_lufs.unwrap(),m.true_peak_dbtp);selected=Some(db);
                assert_eq!(gains.len(),1);assert_eq!(gains[0].1,Some(at));
                assert!((f64::from(gains[0].0)-10f64.powf(db/20.)).abs()<1e-7);
            } else {assert!(gains.is_empty(),"legacy moving-reference staircase returned");}
            if let Some(db)=selected {assert_eq!(balance.gain_db,db);}
        }
    }
    #[test]
    fn cached_first_sample_sticky_eligibility_and_mpegh_never_uses_reference_peak_to_boost() {
        let mut b = VolumeBalance {
            enabled: true,
            ..Default::default()
        };
        b.set_cached(Measurement {
            integrated_lufs: Some(-23.0),
            blocks: 100,
            true_peak_dbtp: Some(2.0),
        });
        let p = PendingFrame {
            frame: frame("alac", 0),
            measurement: None,
        };
        let commands = b.route(&p);
        assert!(matches!(
            commands[0],
            Command::SetProgramEnabled { enabled: true }
        ));
        assert!(matches!(
            commands[1],
            Command::SetProgramGain { at: Some(0), .. }
        ));
        assert_eq!(b.gain_db, -3.0);
        assert!(b.route(&p).is_empty());
        let mut objects = frame("eac3", 1024);
        objects.labels[0] = "Obj_0".into();
        let commands = b.route(&PendingFrame {
            frame: objects,
            measurement: None,
        });
        assert!(matches!(
            commands[0],
            Command::SetProgramEnabled { enabled: false }
        ));
        assert!(b.route(&p).is_empty());
        assert!(!b.eligible);
        b.reset();
        assert!(b.enabled);
        assert!(!b.eligible);
        assert_eq!(b.gain_db, 0.0);
        b.set_cached(Measurement {
            integrated_lufs: Some(-23.0),
            blocks: 100,
            true_peak_dbtp: Some(2.0),
        });
        b.route(&PendingFrame {
            frame: frame("mpegh", 0),
            measurement: None,
        });
        assert_eq!(
            b.gain_db, 0.0,
            "reference peak is not SDA rendered true peak"
        );
        b.reset();
        b.set_cached(Measurement {
            integrated_lufs: Some(-10.0),
            blocks: 100,
            true_peak_dbtp: Some(2.0),
        });
        b.route(&PendingFrame {
            frame: frame("mpegh", 0),
            measurement: None,
        });
        assert_eq!(b.gain_db, 0.0);
    }
    #[test]
    fn only_complete_eligible_decodes_can_be_persisted_and_measurement_is_independent_of_toggle() {
        let mut b = VolumeBalance::default();
        let mut at = 0;
        for _ in 0..300 {
            let mut f = frame("alac", at);
            for ch in &mut f.channels {
                for (i, x) in ch.iter_mut().enumerate() {
                    *x = (0.5
                        * (2.0 * std::f64::consts::PI * 997.0 * (at + i as u64) as f64 / 48000.0)
                            .sin()) as f32;
                }
            }
            let p = b.measure(f, None);
            b.route(&p);
            at += 1024;
        }
        assert!(!b.enabled);
        assert_eq!(b.gain_db, 0.0);
        assert!(
            b.complete_measurement().is_none(),
            "stopped/aborted intro must not cache"
        );
        b.finish();
        assert!(b.complete_measurement().is_some());
        b.reset();
        assert!(!b.enabled);
        assert!(b.complete_measurement().is_none());
    }
    #[test]
    fn source_classification_matches_windows_not_container_stereo_core() {
        let mut f = frame("alac", 0);
        assert!(stereo_master(&f));
        f.codec = "adm";
        assert!(!stereo_master(&f));
        f.codec = "eac3";
        f.labels[0] = "Obj_1".into();
        assert!(!stereo_master(&f));
        f.labels[0] = "C".into();
        assert!(!stereo_master(&f));
        f.labels = vec!["Left".into(), "Right".into()];
        assert!(stereo_master(&f));
        f.channels.push(vec![0.0; 1024]);
        assert!(!stereo_master(&f));
    }
}


#[cfg(test)]
mod fixed_programme_tests {
    use super::*;
    fn pending(codec: &'static str, at:u64, blocks:usize, lufs:f64) -> PendingFrame {
        let f=FrameData { downmix_trims: vec![], reference_loudness:None,compatibility_bed:None,codec,sample_rate:48000,sample_pos:at,
            channels:vec![vec![0.;1024];2],labels:vec!["L".into(),"R".into()],raw_bed_labels:vec!["L".into(),"R".into()],
            object_channels:vec![],events:vec![],program_loudness:None,ramp_duration:0 };
        PendingFrame {frame:f,measurement:Some(Measurement{integrated_lufs:Some(lufs),blocks,true_peak_dbtp:Some(-2.)})}
    }
    fn gain_commands(commands:&[Command])->usize {commands.iter().filter(|c|matches!(c,Command::SetProgramGain{..})).count()}
    #[test]
    fn programme_balance_stays_fixed_after_startup_for_every_reference_route() {
        for codec in ["alac","mp3","av3a","eac3","mpegh"] {
            let mut b=VolumeBalance{enabled:true,..Default::default()};
            let first=b.route(&pending(codec,0,MIN_BLOCKS,-10.));
            let expected=if codec=="mpegh" {0.} else {-8.};
            assert_eq!(b.gain_db,expected);
            assert_eq!(gain_commands(&first),1,"startup must schedule one calibration, not a future staircase");
            for (i,lufs) in [-5.,-30.,-4.,-22.].into_iter().enumerate() {
                let commands=b.route(&pending(codec,(i as u64+1)*240000,MIN_BLOCKS+(i+1)*60,lufs));
                assert_eq!(gain_commands(&commands),0,"{codec}: playback acquired an automatic gain update");
                assert_eq!(b.gain_db,expected,"{codec}: selected programme gain drifted");
            }
        }
    }
    #[test]
    fn programme_balance_late_cache_reference_and_toggle_cannot_retune_a_track() {
        let mut b=VolumeBalance::default();
        b.route(&pending("alac",0,MIN_BLOCKS,-10.));assert_eq!(b.gain_db,-8.);
        b.set_cached(Measurement{integrated_lufs:Some(-2.),blocks:200,true_peak_dbtp:Some(-2.)});
        b.enabled=true;
        let commands=b.route(&pending("alac",480000,107,-4.));
        assert_eq!(gain_commands(&commands),0,"late cache changed current calibration");
        assert_eq!(b.gain_db,-8.);
        let mut f=pending("alac",720000,160,-3.).frame;
        f.reference_loudness=Some(Measurement{integrated_lufs:Some(-3.),blocks:160,true_peak_dbtp:Some(-2.)});
        let p=b.measure(f,None);let commands=b.route(&p);
        assert_eq!(gain_commands(&commands),0,"late decoded reference changed current calibration");
        assert_eq!(b.gain_db,-8.);
        b.reset();b.set_cached(Measurement{integrated_lufs:Some(-3.),blocks:200,true_peak_dbtp:Some(-2.)});
        b.route(&pending("alac",0,MIN_BLOCKS,-3.));assert_eq!(b.gain_db,-15.,"new source must select a new reference");
    }
    #[test]
    fn programme_balance_keeps_full_track_metering_without_retargeting_playback() {
        let mut b=VolumeBalance{enabled:true,..Default::default()};
        for chunk in 0..120 {
            let at=chunk*4096;
            let level=if chunk<24 {0.04} else {0.65};
            let mono:Vec<f32>=(0..4096).map(|n|level*(std::f32::consts::TAU*997.*(at+n) as f32/48000.).sin()).collect();
            let mut f=pending("alac",at as u64,0,-30.).frame;f.channels=vec![mono.clone(),mono];
            let frame=b.measure(f,None);b.route(&frame);
        }
        assert!(b.settled);assert_eq!(b.gain_db,0.,"quiet startup reference must remain selected");
        assert!(b.complete_measurement().is_none(),"unfinished playback must not cache an intro");
        b.finish();let full=b.complete_measurement().expect("complete full-track measurement");
        assert!(full.blocks>MIN_BLOCKS && full.integrated_lufs.unwrap()>-10.);
        let expected=master_gain(full.integrated_lufs.unwrap(),full.true_peak_dbtp);
        assert!(expected < -8.,"later loud audio was not measured");
        let mut next=VolumeBalance{enabled:true,..Default::default()};next.set_cached(full);
        next.route(&pending("alac",0,MIN_BLOCKS,-30.));assert_eq!(next.gain_db,expected);
    }

}

#[cfg(test)]
mod fresh_complete_tests {
    use super::*;
    #[test]
    fn complete_short_reference_is_used_from_origin_and_survives_late_intro_data() {
        let mut balance=VolumeBalance { enabled:true,..Default::default() };
        balance.set_fresh_complete(Measurement { integrated_lufs:Some(-8.),blocks:3,true_peak_dbtp:Some(-1.) }).unwrap();
        assert!(balance.startup_measurement_ready());
        let Command::SetProgramGain {gain,at}=balance.prime_av3a_startup(0,false).unwrap() else {panic!()};
        assert_eq!(at,Some(0));assert!((20.*f64::from(gain).log10()+10.).abs()<1e-5);
        assert_eq!(balance.reference_policy(),crate::stereo_reference::POLICY);
        balance.set_cached(Measurement {integrated_lufs:Some(-30.),blocks:100,true_peak_dbtp:Some(-20.)});
        assert_eq!(balance.gain_db,-10.);
        assert!(balance.set_fresh_complete(Measurement::default()).is_err(),"a playing source must not be retargeted");
        balance.reset();assert_eq!(balance.reference_policy(),PROGRAMME_BALANCE_POLICY);assert!(!balance.startup_measurement_ready());
    }
    #[test]
    fn partial_and_complete_references_keep_distinct_short_track_rules() {
        let measurement=Measurement {integrated_lufs:Some(-9.),blocks:2,true_peak_dbtp:Some(-1.)};
        let mut legacy=VolumeBalance {enabled:true,..Default::default()};legacy.set_cached(measurement.clone());assert!(!legacy.startup_measurement_ready());
        let mut fresh=VolumeBalance {enabled:true,..Default::default()};fresh.set_fresh_complete(measurement).unwrap();
        assert!(fresh.prime_av3a_startup(0,false).is_some());assert_eq!(fresh.gain_db,-9.);
    }
    #[test]
    fn seek_retains_source_gain_and_never_saves_an_excerpt_as_a_programme() {
        let mut balance=VolumeBalance{enabled:true,..Default::default()};
        balance.set_fresh_complete(Measurement{integrated_lufs:Some(-8.),blocks:100,true_peak_dbtp:Some(-1.)}).unwrap();
        let first=balance.measure(super::tests::frame("alac",0),None);balance.route(&first);assert_eq!(balance.gain_db,-10.);
        balance.preserve_for_seek();
        let mut section=super::tests::frame("alac",90*48000);section.reference_loudness=Some(Measurement{integrated_lufs:Some(-2.),blocks:100,true_peak_dbtp:Some(0.)});
        let section=balance.measure(section,None);let commands=balance.route(&section);
        assert!(!commands.iter().any(|c|matches!(c,Command::SetProgramGain{..})));assert_eq!(balance.gain_db,-10.);
        balance.finish();assert!(balance.complete_measurement().is_none());
    }

}

#[cfg(test)]mod canonical_reference_tests {
 use super::*;
 #[test]fn stricter_canonical_measurement_selects_one_fixed_gain_without_programme_riding(){
  let mut b=VolumeBalance::default();b.enabled=true;
  b.set_fresh_complete_with_renderer(Measurement{integrated_lufs:Some(-3.0647115102786833),blocks:2321,true_peak_dbtp:Some(2.077057291894659)},Some(Measurement{integrated_lufs:Some(-1.3731422488420348),blocks:2322,true_peak_dbtp:Some(8.797468072972862)})).unwrap();
  assert!(b.prime_av3a_startup(0,false).is_some());assert!((b.gain_db+16.626857751157965).abs()<1e-9);
  let gain=b.gain_db;b.preserve_for_seek();assert!(b.prime_av3a_startup(4800000,false).is_none());assert_eq!(b.gain_db,gain);
  for enabled in [false,true,false,true]{b.enabled=enabled;assert_eq!(b.gain_db,gain);}
 }
 #[test]fn canonical_measurement_never_boosts_quiet_sources_or_overrides_a_stricter_source_peak(){
  let mut quiet=VolumeBalance::default();quiet.enabled=true;quiet.set_fresh_complete_with_renderer(Measurement{integrated_lufs:Some(-30.),blocks:100,true_peak_dbtp:Some(-10.)},Some(Measurement{integrated_lufs:Some(-28.),blocks:100,true_peak_dbtp:Some(-8.)})).unwrap();quiet.prime_av3a_startup(0,false);assert_eq!(quiet.gain_db,0.);
  let mut peak=VolumeBalance::default();peak.enabled=true;peak.set_fresh_complete_with_renderer(Measurement{integrated_lufs:Some(-20.),blocks:100,true_peak_dbtp:Some(6.)},Some(Measurement{integrated_lufs:Some(-20.),blocks:100,true_peak_dbtp:Some(-4.)})).unwrap();peak.prime_av3a_startup(0,false);assert_eq!(peak.gain_db,-7.);
 }
}

#[cfg(test)]mod apple_target_tests {
    use super::*;
    fn metadata(codec: &'static str, at: u64, blocks: usize, lufs: f64) -> FrameData {
        let mut f = FrameData {
            downmix_trims: vec![],
            reference_loudness: None,
            compatibility_bed: None,
            codec,
            sample_rate: 48000,
            sample_pos: at,
            channels: vec![vec![0.0; 1024]; 2],
            labels: vec!["L".into(), "R".into()],
            raw_bed_labels: vec!["L".into(), "R".into()],
            object_channels: vec![],
            events: vec![],
            program_loudness: None,
            ramp_duration: 0,
        };
        f.reference_loudness = Some(Measurement {
            integrated_lufs: Some(lufs),
            blocks,
            true_peak_dbtp: Some(-2.0),
        });
        f
    }
    #[test]
    fn apple_target_is_minus_fourteen_attenuation_only_and_peak_guarded() {
        assert_eq!(PROGRAMME_TARGET_LUFS, -18.0);
        assert_eq!(APPLE_TARGET_LUFS, -14.0);
        assert_eq!(APPLE_LOUDNESS_POLICY, "fixed-per-track-sound-check-v1");
        assert_eq!(master_gain_for_target(-10.0, None, f64::from(PROGRAMME_TARGET_LUFS)), -8.0);
        assert_eq!(master_gain_for_target(-10.0, None, f64::from(APPLE_TARGET_LUFS)), -4.0);
        assert_eq!(master_gain_for_target(-22.0, None, f64::from(APPLE_TARGET_LUFS)), 0.0);
        assert_eq!(master_gain_for_target(-10.0, Some(6.0), f64::from(APPLE_TARGET_LUFS)), -7.0);
    }
    #[test]
    fn volume_balance_selects_apple_target_and_keeps_it_across_reset() {
        let measurement = Measurement {
            integrated_lufs: Some(-10.0),
            blocks: 100,
            true_peak_dbtp: Some(-2.0),
        };
        let mut normal = VolumeBalance { enabled: true, ..Default::default() };
        normal.set_fresh_complete(measurement.clone()).unwrap();
        normal.prime_av3a_startup(0, false).unwrap();
        assert_eq!(normal.gain_db, -8.0);

        let mut apple = VolumeBalance { enabled: true, ..Default::default() };
        apple.set_apple_loudness(true);
        apple.set_fresh_complete(measurement).unwrap();
        apple.prime_av3a_startup(0, false).unwrap();
        assert_eq!(apple.gain_db, -4.0);
        apple.reset();
        assert!(apple.apple_loudness());
        assert_eq!(apple.target_lufs(), f64::from(APPLE_TARGET_LUFS));
    }
    #[test]
    fn mobile_metadata_codecs_settle_one_value_before_first_pcm_and_never_retarget() {
        for codec in ["ac3", "eac3", "ac4", "av3a", "truehd", "mlpa"] {
            let mut balance = VolumeBalance { enabled: true, ..Default::default() };
            balance.set_apple_loudness(true);
            let first = balance.measure(metadata(codec, 0, 10, -10.0), None);
            assert!(immediate_startup_program(&first.frame), "{codec}");
            let command = balance.prime_startup(0, false, true).expect("immediate settlement");
            assert!(matches!(command, Command::SetProgramGain { gain: 1.0, at: Some(0) }));
            assert!(balance.settled);
            assert_eq!(balance.gain_db, 0.0);

            let first_commands = balance.route(&first);
            assert!(!first_commands.iter().any(|c| matches!(c, Command::SetProgramGain { .. })));
            let later = balance.measure(metadata(codec, 48000, 100, -10.0), None);
            let later_commands = balance.route(&later);
            assert!(!later_commands.iter().any(|c| matches!(c, Command::SetProgramGain { .. })), "{codec}");
            assert_eq!(balance.gain_db, 0.0, "{codec}: late metadata retargeted playback");
        }
    }
    #[test]
    fn immediate_metadata_codec_uses_ready_apple_reference_once() {
        let mut balance = VolumeBalance { enabled: true, ..Default::default() };
        balance.set_apple_loudness(true);
        let first = balance.measure(metadata("eac3", 0, MIN_BLOCKS, -10.0), None);
        let command = balance.prime_startup(0, false, true).expect("ready reference");
        let Command::SetProgramGain { gain, at } = command else { panic!() };
        assert_eq!(at, Some(0));
        assert!((f64::from(gain) - 10_f64.powf(-4.0 / 20.0)).abs() < 1e-6);
        assert_eq!(balance.gain_db, -4.0);
        assert!(!balance.route(&first).iter().any(|c| matches!(c, Command::SetProgramGain { .. })));
    }
    #[test]
    fn untagged_stereo_metadata_codec_settles_unity_before_first_pcm() {
        let mut balance = VolumeBalance { enabled: true, ..Default::default() };
        balance.set_apple_loudness(true);
        let mut frame = metadata("eac3", 0, 0, -10.0);
        frame.reference_loudness = None;
        let first = balance.measure(frame, None);
        assert!(immediate_startup_program(&first.frame));
        let commands = balance.route(&first);
        assert!(commands.iter().any(|c| matches!(c, Command::SetProgramGain { gain: 1.0, at: Some(0) })));
        assert!(balance.settled);
        let later = balance.measure(metadata("eac3", 48000, MIN_BLOCKS, -10.0), None);
        let commands = balance.route(&later);
        assert!(!commands.iter().any(|c| matches!(c, Command::SetProgramGain { .. })));
        assert_eq!(balance.gain_db, 0.0);
    }
    #[test]
    fn stereo_and_upmix_settle_on_first_frame_without_a_late_cut() {
        for codec in ["mp3", "mp3-stereo-bed", "aac", "flac", "pcm"] {
            let mut balance = VolumeBalance { enabled: true, ..Default::default() };
            let mut first = metadata(codec, 0, 0, -10.0);
            first.reference_loudness = None;
            let pending = balance.measure(first, None);
            assert!(immediate_startup_program(&pending.frame), "{codec}");
            let commands = balance.route(&pending);
            assert!(
                commands.iter().any(|c| matches!(c, Command::SetProgramGain { gain, at: Some(0) } if *gain == 1.0)),
                "{codec}"
            );
            assert!(balance.settled);
            let later = balance.measure(metadata(codec, 48000, MIN_BLOCKS, -4.0), None);
            let commands = balance.route(&later);
            assert!(!commands.iter().any(|c| matches!(c, Command::SetProgramGain { .. })), "{codec}");
            assert_eq!(balance.gain_db, 0.0, "{codec}");
        }

        let mut upmix = crate::alac_pcm::AlacPcm::default()
            .frame(&[0.1; 2048], true, 0)
            .unwrap();
        upmix.reference_loudness = None;
        let mut balance = VolumeBalance { enabled: true, ..Default::default() };
        let pending = balance.measure(upmix, None);
        assert!(immediate_startup_program(&pending.frame));
        balance.route(&pending);
        assert!(balance.settled);
        assert_eq!(balance.gain_db, 0.0);
    }
}
