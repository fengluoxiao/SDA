//! Native, fixed output-device compensation after the stereo merge. No song
//! measurement, PCM persistence or content-dependent gain. Delay lines are
//! bounded per-ear profile compensation.
// Keep the short low-frequency cascade in f64 until the final stereo sample.
// Rounding each section back to f32 accumulates different errors in delayed or
// differently scaled ear signals; coefficients and histories remain native.
#[derive(Clone, Copy)]
struct FixedBiquad {
    c: [f64; 5],
    z1: f64,
    z2: f64,
}
impl FixedBiquad {
    fn new(rate: u32, f: f32, q: f32, g: f32, kind: sda_headphone::Kind) -> Result<Self, String> {
        if f <= 0.0 || f as f64 >= rate as f64 * 0.5 {
            return Err("invalid output-device sample rate".into());
        }
        let a = 10.0_f64.powf(f64::from(g) / 40.0);
        let w = std::f64::consts::TAU * f64::from(f) / f64::from(rate);
        let co = w.cos();
        let alpha = w.sin() / (2.0 * f64::from(q));
        let beta = 2.0 * a.sqrt() * alpha;
        let [b0, b1, b2, a0, a1, a2] = match kind {
            sda_headphone::Kind::LowShelf => [
                a * ((a + 1.0) - (a - 1.0) * co + beta),
                2.0 * a * ((a - 1.0) - (a + 1.0) * co),
                a * ((a + 1.0) - (a - 1.0) * co - beta),
                (a + 1.0) + (a - 1.0) * co + beta,
                -2.0 * ((a - 1.0) + (a + 1.0) * co),
                (a + 1.0) + (a - 1.0) * co - beta,
            ],
            sda_headphone::Kind::Peaking => [
                1.0 + alpha * a,
                -2.0 * co,
                1.0 - alpha * a,
                1.0 + alpha / a,
                -2.0 * co,
                1.0 - alpha / a,
            ],
            sda_headphone::Kind::HighShelf => [
                a * ((a + 1.0) + (a - 1.0) * co + beta),
                -2.0 * a * ((a - 1.0) + (a + 1.0) * co),
                a * ((a + 1.0) + (a - 1.0) * co - beta),
                (a + 1.0) - (a - 1.0) * co + beta,
                2.0 * ((a - 1.0) - (a + 1.0) * co),
                (a + 1.0) - (a - 1.0) * co - beta,
            ],
        };
        Ok(Self {
            c: [b0 / a0, b1 / a0, b2 / a0, a1 / a0, a2 / a0],
            z1: 0.0,
            z2: 0.0,
        })
    }
    fn process(&mut self, x: f64) -> f64 {
        let [b0, b1, b2, a1, a2] = self.c;
        let y = b0 * x + self.z1;
        self.z1 = b1 * x - a1 * y + self.z2;
        self.z2 = b2 * x - a2 * y;
        if self.z1.abs() < 1e-30 {
            self.z1 = 0.0;
        }
        if self.z2.abs() < 1e-30 {
            self.z2 = 0.0;
        }
        y
    }
    #[cfg(test)]
    fn frequency_response(&self, rate: u32, f: f64) -> [f64; 2] {
        use rustfft::num_complex::Complex64 as C;
        let [b0, b1, b2, a1, a2] = self.c;
        let z = C::from_polar(1.0, -std::f64::consts::TAU * f / f64::from(rate));
        let h = (C::new(b0, 0.0) + z * b1 + z * z * b2) / (C::new(1.0, 0.0) + z * a1 + z * z * a2);
        [h.re, h.im]
    }
}

pub const ALGORITHM: &str = "xm5-broad-measurement-compensation-v1";
// Three broad AutoEq/oratory1990 bands at 60% strength. Narrow pinna-region
// filters and the 10 kHz shelf are deliberately excluded; see the provenance.
pub const XM5_BANDS: [(f32, f32, f32); 3] = [
    (105.0, 0.70, -1.92),
    (173.0, 0.96, -3.36),
    (1327.0, 0.58, 1.98),
];
pub const XM5_PREAMP_DB: f32 = -2.0;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "kebab-case")]
#[repr(u8)]
pub enum Profile {
    #[default]
    Reference = 0,
    #[serde(rename = "sony-wh1000xm5-broad-v1")]
    SonyWh1000Xm5 = 1,
}
impl Profile {
    pub fn id(self) -> &'static str {
        match self {
            Self::Reference => "reference",
            Self::SonyWh1000Xm5 => "sony-wh1000xm5-broad-v1",
        }
    }
    pub fn from_code(code: u8) -> Self {
        match code {
            1 => Self::SonyWh1000Xm5,
            _ => Self::Reference,
        }
    }
}

/// Apply only an explicit configuration bound to this exact output-port UID.
/// Display names never participate in identity or model selection.
pub fn profile_for_binding(
    uid: &str,
    bound_uid: &str,
    profile: Profile,
    bluetooth_a2dp: bool,
) -> Profile {
    if bluetooth_a2dp && !uid.is_empty() && uid.len() <= 512 && uid == bound_uid {
        profile
    } else {
        Profile::Reference
    }
}

#[derive(Clone)]
struct DelayLine {
    buffer: Vec<f64>,
    cursor: usize,
}
impl DelayLine {
    fn new(samples: usize) -> Self {
        Self {
            buffer: vec![0.0; samples],
            cursor: 0,
        }
    }
    fn process(&mut self, input: f64) -> f64 {
        if self.buffer.is_empty() {
            return input;
        }
        let output = self.buffer[self.cursor];
        self.buffer[self.cursor] = input;
        self.cursor = (self.cursor + 1) % self.buffer.len();
        output
    }
    fn clear(&mut self) {
        self.buffer.fill(0.0);
        self.cursor = 0;
    }
}

#[derive(Clone)]
struct FirFilter {
    coefficients: Vec<f64>,
    history: Vec<f64>,
    cursor: usize,
}
impl FirFilter {
    fn new(coefficients: &[f64]) -> Self {
        Self {
            coefficients: coefficients.to_vec(),
            history: vec![0.0; coefficients.len()],
            cursor: 0,
        }
    }
    fn process(&mut self, input: f64) -> f64 {
        let length = self.coefficients.len();
        if length == 0 {
            return input;
        }
        self.history[self.cursor] = input;
        let (head, tail) = self.history.split_at(self.cursor + 1);
        let head_output = self.coefficients[..head.len()]
            .iter()
            .zip(head.iter().rev())
            .map(|(coefficient, sample)| coefficient * sample)
            .sum::<f64>();
        let tail_output = self.coefficients[head.len()..]
            .iter()
            .zip(tail.iter().rev())
            .map(|(coefficient, sample)| coefficient * sample)
            .sum::<f64>();
        self.cursor = (self.cursor + 1) % length;
        head_output + tail_output
    }
    fn clear(&mut self) {
        self.history.fill(0.0);
        self.cursor = 0;
    }
}

#[derive(Clone)]
pub struct Bank {
    profile: Profile,
    id: String,
    revision: u64,
    monitor: Option<crate::monitor::Settings>,
    filters: Option<[Vec<FixedBiquad>; 2]>,
    firs: Option<[FirFilter; 2]>,
    gain: f64,
    ear_gain: Option<[f64; 2]>,
    delays: Option<[DelayLine; 2]>,
}
impl Bank {
    fn new(profile: Profile, rate: u32) -> Result<Self, String> {
        let stages = match profile {
            Profile::Reference => Vec::new(),
            Profile::SonyWh1000Xm5 => {
                let [(f0, q0, g0), (f1, q1, g1), (f2, q2, g2)] = XM5_BANDS;
                vec![
                    FixedBiquad::new(rate, f0, q0, g0, sda_headphone::Kind::LowShelf)?,
                    FixedBiquad::new(rate, f1, q1, g1, sda_headphone::Kind::Peaking)?,
                    FixedBiquad::new(rate, f2, q2, g2, sda_headphone::Kind::Peaking)?,
                ]
            }
        };
        let filters = if stages.is_empty() {
            None
        } else {
            Some([stages.clone(), stages])
        };
        Ok(Self {
            profile,
            id: profile.id().into(),
            revision: 0,
            monitor: None,
            filters,
            firs: None,
            gain: match profile {
                Profile::Reference => 1.0,
                Profile::SonyWh1000Xm5 => 10.0_f64.powf(f64::from(XM5_PREAMP_DB) / 20.0),
            },
            ear_gain: None,
            delays: None,
        })
    }
    /// Called on the native control/preparation thread, never per sample.
    pub fn prepared(p: &sda_headphone::Prepared, revision: u64) -> Self {
        let shared = p
            .coefficients
            .iter()
            .map(|&c| FixedBiquad {
                c,
                z1: 0.0,
                z2: 0.0,
            })
            .collect::<Vec<_>>();
        let mut left = shared.clone();
        let mut right = shared;
        let mut firs = None;
        let mut ear_gain = None;
        let mut delays = None;
        if let Some(hptf) = &p.hptf {
            left.extend(hptf.left.coefficients.iter().map(|&c| FixedBiquad {
                c,
                z1: 0.0,
                z2: 0.0,
            }));
            right.extend(hptf.right.coefficients.iter().map(|&c| FixedBiquad {
                c,
                z1: 0.0,
                z2: 0.0,
            }));
            if !hptf.left.fir_coefficients.is_empty() || !hptf.right.fir_coefficients.is_empty() {
                firs = Some([
                    FirFilter::new(&hptf.left.fir_coefficients),
                    FirFilter::new(&hptf.right.fir_coefficients),
                ]);
            }
            ear_gain = Some([hptf.left.gain, hptf.right.gain]);
            if hptf.left.delay_samples > 0 || hptf.right.delay_samples > 0 {
                delays = Some([
                    DelayLine::new(hptf.left.delay_samples),
                    DelayLine::new(hptf.right.delay_samples),
                ]);
            }
        }
        let filters = (!left.is_empty() || !right.is_empty()).then_some([left, right]);
        Self {
            profile: Profile::Reference,
            id: p.file_sha256.clone(),
            revision,
            monitor: p.monitor.clone(),
            filters,
            firs,
            gain: p.gain,
            ear_gain,
            delays,
        }
    }
    pub fn identity(revision: u64) -> Self {
        let mut bank = Self::new(Profile::Reference, 48000).unwrap();
        bank.revision = revision;
        bank
    }
    pub fn monitor(&self) -> Option<&crate::monitor::Settings> {
        self.monitor.as_ref()
    }
    pub fn revision(&self) -> u64 {
        self.revision
    }
    pub fn active(&self) -> bool {
        self.monitor.as_ref().is_some_and(|m| m.enabled)
            || self
                .filters
                .as_ref()
                .is_some_and(|f| !f[0].is_empty() || !f[1].is_empty())
            || self.firs.is_some()
            || self.gain != 1.0
            || self
                .ear_gain
                .is_some_and(|gains| gains[0] != 1.0 || gains[1] != 1.0)
            || self.delays.is_some()
    }
    fn warmup_frames(&self) -> usize {
        (0..2)
            .map(|ear| {
                let delay = self
                    .delays
                    .as_ref()
                    .map_or(0, |delays| delays[ear].buffer.len());
                let fir = self
                    .firs
                    .as_ref()
                    .map_or(0, |firs| firs[ear].coefficients.len().saturating_sub(1));
                delay + fir
            })
            .max()
            .unwrap_or(0)
    }
    fn process(&mut self, input: [f32; 2]) -> [f32; 2] {
        if self.filters.is_none()
            && self.firs.is_none()
            && self.gain == 1.0
            && self.ear_gain.is_none()
            && self.delays.is_none()
        {
            return input;
        }
        let Self {
            filters,
            firs,
            gain,
            ear_gain,
            delays,
            ..
        } = self;
        std::array::from_fn(|ear| {
            let mut x = f64::from(input[ear]);
            if let Some(filters) = filters {
                for stage in &mut filters[ear] {
                    x = stage.process(x);
                }
            }
            if let Some(firs) = firs {
                x = firs[ear].process(x);
            }
            x *= *gain;
            if let Some(gains) = ear_gain {
                x *= gains[ear];
            }
            if let Some(delays) = delays {
                x = delays[ear].process(x);
            }
            x as f32
        })
    }
}

pub(crate) struct Processor {
    current: Bank,
    next: Option<Bank>,
    queued: Option<Bank>,
    frame: usize,
    fade: usize,
    rate: u32,
}
impl Processor {
    pub(crate) fn new(rate: u32) -> Self {
        Self {
            current: Bank::new(Profile::Reference, rate).unwrap(),
            next: None,
            queued: None,
            frame: 0,
            fade: (rate as usize / 20).max(1),
            rate,
        }
    }
    pub(crate) fn current(&self) -> Profile {
        self.current.profile
    }
    pub(crate) fn target(&self) -> Profile {
        self.queued
            .as_ref()
            .or(self.next.as_ref())
            .unwrap_or(&self.current)
            .profile
    }
    fn target_bank(&self) -> &Bank {
        self.queued
            .as_ref()
            .or(self.next.as_ref())
            .unwrap_or(&self.current)
    }
    pub(crate) fn codes(&self) -> (u8, u8) {
        let code = |b: &Bank| {
            if b.profile == Profile::Reference && b.id != Profile::Reference.id() {
                2
            } else {
                b.profile as u8
            }
        };
        (code(&self.current), code(self.target_bank()))
    }
    pub(crate) fn revisions(&self) -> (u64, u64) {
        (self.current.revision, self.target_bank().revision)
    }
    pub(crate) fn active(&self) -> bool {
        self.current.active()
            || self.next.as_ref().is_some_and(Bank::active)
            || self.queued.as_ref().is_some_and(Bank::active)
    }
    pub(crate) fn set(&mut self, profile: Profile, immediate: bool) -> Result<(), String> {
        if self.target_bank().id == profile.id() {
            return Ok(());
        }
        let bank = Bank::new(profile, self.rate)?;
        self.install(bank, immediate);
        Ok(())
    }
    pub(crate) fn install(&mut self, bank: Bank, immediate: bool) {
        if self.target_bank().id == bank.id {
            if let Some(queued) = &mut self.queued {
                queued.revision = bank.revision;
            } else if let Some(next) = &mut self.next {
                next.revision = bank.revision;
            } else {
                self.current.revision = bank.revision;
            }
            return;
        }
        if immediate {
            self.current = bank;
            self.next = None;
            self.queued = None;
            self.frame = 0;
        } else if self.next.is_none() || self.frame == 0 {
            self.next = Some(bank);
            self.queued = None;
            self.frame = 0;
        } else {
            self.queued = Some(bank);
        }
    }
    pub(crate) fn process(&mut self, input: [f32; 2]) -> [f32; 2] {
        let a = self.current.process(input);
        let Some(next) = &mut self.next else {
            return a;
        };
        // Fill the new FIR histories and delay lines before fading, so neither
        // path fades toward an empty initial state during a transition.
        let warmup = next.warmup_frames();
        let b = next.process(input);
        let mix = self.frame.saturating_sub(warmup) as f32 / self.fade as f32;
        let result = std::array::from_fn(|ear| a[ear] * (1.0 - mix) + b[ear] * mix);
        self.frame += 1;
        if self.frame >= warmup + self.fade {
            self.current = self.next.take().unwrap();
            self.frame = 0;
            self.next = self.queued.take().filter(|bank| bank.id != self.current.id);
        }
        result
    }
    pub(crate) fn reset(&mut self) {
        if let Some(latest) = self.queued.take().or_else(|| self.next.take()) {
            self.current = latest;
        }
        if let Some(filters) = &mut self.current.filters {
            for ear in filters {
                for stage in ear {
                    stage.z1 = 0.0;
                    stage.z2 = 0.0;
                }
            }
        }
        if let Some(delays) = &mut self.current.delays {
            for delay in delays {
                delay.clear();
            }
        }
        if let Some(firs) = &mut self.current.firs {
            for fir in firs {
                fir.clear();
            }
        }
        self.next = None;
        self.queued = None;
        self.frame = 0;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn hptf_prepared(hptf: sda_headphone::Hptf, preamp_db: Option<f64>) -> sda_headphone::Prepared {
        let document = sda_headphone::Document {
            profile_id: "12272f9e-a3f2-4f64-905b-24d9062b9f6f".into(),
            meta: serde_json::json!({"schema":"sdaheadphone.meta/1","name":"Per-ear HPTF","manufacturer":"","model":"","author":"Test","creationKind":"manual","scope":"model","rendererSampleRate":48000,"stereoMode":"shared-coefficients","conditions":{"anc":"unspecified","vendorEq":"off","padsOrTips":"stock","connection":"unspecified","firmware":"unspecified"},"description":""}),
            preamp_db,
            bands: vec![],
            sources: serde_json::json!({"schema":"sdaheadphone.sources/1","entries":[{"id":"author","kind":"manual","title":"Original configuration"}]}),
            licenses: serde_json::json!({"schema":"sdaheadphone.licenses/1","entries":[{"sourceIds":["author"],"license":"CC0-1.0","attribution":"Test","text":"Original test data, CC0-1.0."}]}),
            monitor: None,
            hptf: Some(hptf),
        };
        let profile = sda_headphone::decode(&sda_headphone::encode(&document).unwrap()).unwrap();
        (*profile.prepared).clone()
    }

    #[test]
    fn per_ear_hptf_applies_independent_delay_polarity_and_gain() {
        let prepared = hptf_prepared(
            sda_headphone::Hptf {
                left: sda_headphone::HptfEar {
                    delay_samples: 2,
                    inverted: true,
                    ..Default::default()
                },
                right: sda_headphone::HptfEar {
                    delay_samples: 5,
                    ..Default::default()
                },
            },
            Some(0.0),
        );
        let mut processor = Processor::new(48000);
        let bank = Bank::prepared(&prepared, 1);
        assert!(bank.active());
        processor.install(bank, true);
        let mut output = Vec::new();
        for frame in 0..8 {
            output.push(processor.process(if frame == 0 { [1.0, 1.0] } else { [0.0; 2] }));
        }
        for (index, frame) in output.iter().enumerate() {
            assert!((frame[0] - if index == 2 { -1.0 } else { 0.0 }).abs() < 1e-7);
            assert!((frame[1] - if index == 5 { 1.0 } else { 0.0 }).abs() < 1e-7);
        }
        processor.reset();
        for frame in 0..6 {
            let output = processor.process(if frame == 0 { [1.0, 1.0] } else { [0.0; 2] });
            assert!((output[0] - if frame == 2 { -1.0 } else { 0.0 }).abs() < 1e-7);
            assert!((output[1] - if frame == 5 { 1.0 } else { 0.0 }).abs() < 1e-7);
        }
    }

    #[test]
    fn per_ear_hptf_filters_are_independent_and_share_fixed_headroom() {
        let prepared = hptf_prepared(
            sda_headphone::Hptf {
                left: sda_headphone::HptfEar {
                    bands: vec![sda_headphone::Band {
                        kind: sda_headphone::Kind::Peaking,
                        frequency_hz: 1000.0,
                        q: 1.0,
                        gain_db: 6.0,
                    }],
                    ..Default::default()
                },
                right: Default::default(),
            },
            None,
        );
        assert!((prepared.preamp_db + 6.5).abs() < 1e-9);
        assert!(prepared.maximum_response_db <= -0.499);
        assert!(
            (prepared.response_db_for_ear(0, 1000.0)
                - prepared.response_db_for_ear(1, 1000.0)
                - 6.0)
                .abs()
                < 1e-6
        );
        let mut processor = Processor::new(48000);
        processor.install(Bank::prepared(&prepared, 2), true);
        let left = processor.process([1.0, 0.0]);
        let right = processor.process([0.0, 1.0]);
        assert!(left[0].abs() > 0.4);
        assert!((right[1] - prepared.gain as f32).abs() < 1e-7);
        assert!(left[0] > 0.0 && right[1] > 0.0);
        assert!((left[0] - right[1]).abs() > 0.02);
    }

    #[test]
    fn per_ear_hptf_fir_applies_fractional_delay_phase_and_reset() {
        let prepared = hptf_prepared(
            sda_headphone::Hptf {
                left: sda_headphone::HptfEar {
                    fir_coefficients: vec![0.0, 0.25, 0.75, 0.0],
                    ..Default::default()
                },
                right: sda_headphone::HptfEar {
                    fir_coefficients: vec![0.5, -0.5],
                    ..Default::default()
                },
            },
            Some(0.0),
        );
        let mut processor = Processor::new(48000);
        let bank = Bank::prepared(&prepared, 3);
        assert!(bank.active());
        assert_eq!(bank.warmup_frames(), 3);
        processor.install(bank, true);
        for frame in 0..4 {
            let output = processor.process(if frame == 0 { [1.0, 1.0] } else { [0.0; 2] });
            let expected = match frame {
                0 => [0.0, 0.5],
                1 => [0.25, -0.5],
                2 => [0.75, 0.0],
                _ => [0.0, 0.0],
            };
            assert!((output[0] - expected[0]).abs() < 1e-7);
            assert!((output[1] - expected[1]).abs() < 1e-7);
        }
        processor.reset();
        for frame in 0..3 {
            let output = processor.process(if frame == 0 { [1.0, 1.0] } else { [0.0; 2] });
            let expected = match frame {
                0 => [0.0, 0.5],
                1 => [0.25, -0.5],
                _ => [0.75, 0.0],
            };
            assert!((output[0] - expected[0]).abs() < 1e-7);
            assert!((output[1] - expected[1]).abs() < 1e-7);
        }
    }

    #[test]
    fn per_ear_hptf_fir_matches_direct_convolution_for_arbitrary_input() {
        let left = vec![0.125, -0.25, 0.5, 0.375, -0.125, 0.0625];
        let right = vec![0.0, 0.3, 0.2, -0.4, 0.5];
        let prepared = hptf_prepared(
            sda_headphone::Hptf {
                left: sda_headphone::HptfEar {
                    fir_coefficients: left.clone(),
                    ..Default::default()
                },
                right: sda_headphone::HptfEar {
                    fir_coefficients: right.clone(),
                    ..Default::default()
                },
            },
            None,
        );
        let mut processor = Processor::new(48000);
        processor.install(Bank::prepared(&prepared, 4), true);
        let input: Vec<[f32; 2]> = (0..64)
            .map(|i| {
                [
                    (i as f32 * 0.17).sin() * 0.25,
                    (i as f32 * 0.11).cos() * 0.2,
                ]
            })
            .collect();
        let output: Vec<_> = input
            .iter()
            .copied()
            .map(|frame| processor.process(frame))
            .collect();
        for frame in 0..input.len() {
            for (ear, coefficients) in [&left, &right].into_iter().enumerate() {
                let expected = coefficients
                    .iter()
                    .enumerate()
                    .filter(|(tap, _)| *tap <= frame)
                    .map(|(tap, coefficient)| {
                        f64::from(input[frame - tap][ear]) * coefficient * prepared.gain
                    })
                    .sum::<f64>() as f32;
                assert!(
                    (output[frame][ear] - expected).abs() < 1e-7,
                    "frame {frame} ear {ear}: {} vs {expected}",
                    output[frame][ear]
                );
            }
        }
    }

    #[test]
    fn per_ear_hptf_fir_renders_maximum_length() {
        let mut coefficients = vec![0.0; sda_headphone::MAX_HPTF_FIR_TAPS_PER_EAR];
        coefficients[0] = 0.25;
        coefficients[511] = -0.5;
        coefficients[1023] = 0.75;
        let prepared = hptf_prepared(
            sda_headphone::Hptf {
                left: sda_headphone::HptfEar {
                    fir_coefficients: coefficients,
                    ..Default::default()
                },
                right: Default::default(),
            },
            None,
        );
        let mut processor = Processor::new(48000);
        let bank = Bank::prepared(&prepared, 5);
        assert_eq!(bank.warmup_frames(), 1023);
        processor.install(bank, true);
        let gain = prepared.gain as f32;
        for frame in 0..1024 {
            let output = processor.process(if frame == 0 { [1.0, 1.0] } else { [0.0; 2] });
            let expected = match frame {
                0 => 0.25 * gain,
                511 => -0.5 * gain,
                1023 => 0.75 * gain,
                _ => 0.0,
            };
            assert!(
                (output[0] - expected).abs() < 1e-7,
                "frame {frame}: {} vs {expected}",
                output[0]
            );
            let right = if frame == 0 { gain } else { 0.0 };
            assert!((output[1] - right).abs() < 1e-7);
        }
    }

    #[test]
    fn hptf_delay_transition_waits_for_warmup_before_fading() {
        let prepared = hptf_prepared(
            sda_headphone::Hptf {
                left: sda_headphone::HptfEar {
                    delay_samples: 5,
                    ..Default::default()
                },
                right: Default::default(),
            },
            Some(0.0),
        );
        let mut processor = Processor::new(48000);
        processor.install(Bank::prepared(&prepared, 3), false);
        for frame in 0..(5 + 2400) {
            let output = processor.process([1.0, 1.0]);
            assert!(
                (output[0] - 1.0).abs() < 1e-7 && (output[1] - 1.0).abs() < 1e-7,
                "transition dip at {frame}: {output:?}"
            );
        }
        assert!(processor.next.is_none());
    }

    #[test]
    fn hptf_fir_transition_waits_for_full_history_before_fading() {
        let prepared = hptf_prepared(
            sda_headphone::Hptf {
                left: sda_headphone::HptfEar {
                    fir_coefficients: vec![0.25, 0.5, 0.25],
                    ..Default::default()
                },
                right: Default::default(),
            },
            Some(0.0),
        );
        let mut processor = Processor::new(48000);
        processor.install(Bank::prepared(&prepared, 5), false);
        for frame in 0..(2 + 2400) {
            let output = processor.process([1.0, 1.0]);
            assert!(
                (output[0] - 1.0).abs() < 1e-7 && (output[1] - 1.0).abs() < 1e-7,
                "transition dip at {frame}: {output:?}"
            );
        }
        assert!(processor.next.is_none());
    }

    #[test]
    fn hptf_fir_and_delay_transition_warms_both_stages() {
        let prepared = hptf_prepared(
            sda_headphone::Hptf {
                left: sda_headphone::HptfEar {
                    fir_coefficients: vec![0.25, 0.5, 0.25],
                    delay_samples: 5,
                    ..Default::default()
                },
                right: Default::default(),
            },
            Some(0.0),
        );
        let mut processor = Processor::new(48000);
        let bank = Bank::prepared(&prepared, 6);
        assert_eq!(bank.warmup_frames(), 7);
        processor.install(bank, false);
        for frame in 0..(7 + 2400) {
            let output = processor.process([1.0, 1.0]);
            assert!(
                (output[0] - 1.0).abs() < 1e-7 && (output[1] - 1.0).abs() < 1e-7,
                "transition dip at {frame}: {output:?}"
            );
        }
        assert!(processor.next.is_none());
    }

    #[test]
    fn imported_xm5_matches_existing_native_samples_and_reset_keeps_latest_revision() {
        let profile = sda_headphone::decode(include_bytes!(
            "../assets/sony-wh1000xm5/profile.sdaheadphone"
        ))
        .unwrap();
        let mut original = Processor::new(48000);
        original.set(Profile::SonyWh1000Xm5, true).unwrap();
        let mut imported = Processor::new(48000);
        imported.install(Bank::prepared(&profile.prepared, 41), true);
        for i in 0..16384 {
            let input = [(i as f32 * 0.13).sin() * 0.1, (i as f32 * 0.07).cos() * 0.2];
            assert_eq!(
                original.process(input),
                imported.process(input),
                "PCM difference at {i}"
            );
        }
        imported.install(Bank::identity(42), false);
        for _ in 0..900 {
            imported.process([0.01; 2]);
        }
        let mut next = (*profile.prepared).clone();
        next.file_sha256 = "other-validated-revision".into();
        imported.install(Bank::prepared(&next, 43), false);
        imported.reset();
        assert_eq!(imported.revisions(), (43, 43));
        assert_eq!(imported.process([0.0; 2]), [0.0; 2]);
        imported.install(Bank::prepared(&next, 44), false);
        assert_eq!(imported.revisions(), (44, 44));
    }
    #[test]
    #[ignore = "explicit coefficient/ear-timing audit; requires SDA_XM5_IMPULSE_FILE"]
    fn measured_native_output_device_impulse() {
        let mut p = Processor::new(48000);
        p.set(Profile::SonyWh1000Xm5, true).unwrap();
        let mut bytes = Vec::new();
        let mut left = Vec::new();
        let mut maximum = 0.0_f32;
        for i in 0..8192 {
            let output = p.process([
                if i == 0 { 1.0 } else { 0.0 },
                if i == 17 { 0.7 } else { 0.0 },
            ]);
            left.push(output[0]);
            if i >= 17 {
                maximum = maximum.max((output[1] - left[i - 17] * 0.7).abs());
            }
            for value in output {
                bytes.extend_from_slice(&value.to_le_bytes());
            }
        }
        assert!(
            maximum < 1e-6,
            "device profile changed relative ear delay or gain: {maximum}"
        );
        std::fs::write(std::env::var_os("SDA_XM5_IMPULSE_FILE").unwrap(), bytes).unwrap();
        println!("Native delayed-ear impulse maximum error: {maximum}");
    }
    #[test]
    fn profile_selection_requires_the_exact_bound_uid_and_transport() {
        let xm5 = Profile::SonyWh1000Xm5;
        assert_eq!(profile_for_binding("device-a", "device-a", xm5, true), xm5);
        for (uid, bound, a2dp) in [
            ("device-a", "device-b", true),
            ("device-a", "", true),
            ("", "", true),
            ("device-a", "device-a", false),
            ("device-a-extra", "device-a", true),
        ] {
            assert_eq!(
                profile_for_binding(uid, bound, xm5, a2dp),
                Profile::Reference
            );
        }
        assert_eq!(
            profile_for_binding("device-a", "device-a", Profile::Reference, true),
            Profile::Reference
        );
    }
    #[test]
    fn reference_is_sample_exact_and_xm5_preserves_independent_ear_histories() {
        let mut reference = Processor::new(48000);
        let mut xm5 = Processor::new(48000);
        xm5.set(Profile::SonyWh1000Xm5, true).unwrap();
        let mut solo = Processor::new(48000);
        solo.set(Profile::SonyWh1000Xm5, true).unwrap();
        for i in 0..16384 {
            let x = [
                (i as f32 * 0.13).sin() * 0.01,
                (i as f32 * 0.07).cos() * 0.02,
            ];
            assert_eq!(reference.process(x), x);
            let actual = xm5.process(x);
            let left = solo.process([x[0], 0.0]);
            assert_eq!(actual[0], left[0]);
            assert_eq!(left[1], 0.0);
            assert!(actual.iter().all(|v| v.is_finite()));
        }
        xm5.reset();
        assert_eq!(xm5.process([0.0; 2]), [0.0; 2]);
    }
    #[test]
    fn route_changes_are_idempotent_continuous_and_latest_route_wins() {
        let mut p = Processor::new(48000);
        let mut previous = [0.1; 2];
        let mut maximum = 0.0_f32;
        p.set(Profile::SonyWh1000Xm5, false).unwrap();
        for i in 0..9600 {
            if i == 1200 {
                p.set(Profile::Reference, false).unwrap();
            }
            if i == 1800 {
                p.set(Profile::SonyWh1000Xm5, false).unwrap();
            }
            if i == 4000 {
                p.set(Profile::Reference, false).unwrap();
            }
            let target = p.target();
            p.set(target, false).unwrap();
            let out = p.process([0.1; 2]);
            maximum = maximum.max((out[0] - previous[0]).abs());
            assert_eq!(out[0], out[1]);
            previous = out;
        }
        assert!(maximum < 0.001, "route switch transient: {maximum}");
        assert_eq!(p.current(), Profile::Reference);
        assert_eq!(p.process([0.12, -0.23]), [0.12, -0.23]);
    }
    #[test]
    fn fixed_profile_reserves_headroom_and_keeps_the_same_complex_transfer_in_both_ears() {
        let bank = Bank::new(Profile::SonyWh1000Xm5, 48000).unwrap();
        let filters = bank.filters.unwrap();
        for i in 1..24000 {
            let f = i as f64;
            let response = |ear: usize| {
                filters[ear]
                    .iter()
                    .fold([f64::from(bank.gain), 0.0], |a, s| {
                        let b = s.frequency_response(48000, f);
                        [a[0] * b[0] - a[1] * b[1], a[0] * b[1] + a[1] * b[0]]
                    })
            };
            let l = response(0);
            assert_eq!(l, response(1));
            assert!(
                l[0].hypot(l[1]) <= 1.0001,
                "fixed EQ exceeds reserved headroom at {f}Hz"
            );
        }
    }
}
