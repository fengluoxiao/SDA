//! Native, fixed output-device compensation after the stereo merge. No song
//! measurement, delay line, PCM persistence or content-dependent gain.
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

/// Fixed diffuse-field reference correction derived from the official HE 1
/// manual's p.54 residual curve against the ideal diffuse-field reference.
/// The manual's HE 1 residual is inverted here and fitted across all 22
/// published 100 Hz–12.5 kHz third-octave points by a stable 12-section RBJ
/// cascade. It is a generic reference preset, not a per-headphone measurement
/// or calibration.
pub const DIFFUSE_FIELD_REFERENCE_PREAMP_DB: f32 = 0.0;
pub const DIFFUSE_FIELD_REFERENCE_BANDS: [(sda_headphone::Kind, f32, f32, f32); 12] = [
    (sda_headphone::Kind::LowShelf, 121.83, 0.850, -2.492),
    (sda_headphone::Kind::Peaking, 180.00, 0.701, -1.186),
    (sda_headphone::Kind::Peaking, 431.27, 0.829, -1.391),
    (sda_headphone::Kind::Peaking, 774.20, 1.250, 2.000),
    (sda_headphone::Kind::Peaking, 1040.21, 1.250, -2.000),
    (sda_headphone::Kind::Peaking, 1416.00, 1.250, 1.707),
    (sda_headphone::Kind::Peaking, 2588.91, 1.200, 0.840),
    (sda_headphone::Kind::Peaking, 3800.00, 0.600, 0.123),
    (sda_headphone::Kind::Peaking, 5063.02, 1.250, 2.400),
    (sda_headphone::Kind::Peaking, 6306.80, 1.250, -1.640),
    (sda_headphone::Kind::Peaking, 8754.02, 1.250, 2.200),
    (sda_headphone::Kind::Peaking, 14172.28, 0.550, -1.150),
];
pub const DIFFUSE_FIELD_REFERENCE_STAGE_COUNT: usize = DIFFUSE_FIELD_REFERENCE_BANDS.len();

fn diffuse_field_stages(rate: u32) -> Result<Vec<FixedBiquad>, String> {
    DIFFUSE_FIELD_REFERENCE_BANDS
        .iter()
        .map(|&(kind, frequency_hz, q, gain_db)| {
            FixedBiquad::new(rate, frequency_hz, q, gain_db, kind)
        })
        .collect()
}

fn diffuse_field_array(
    rate: u32,
) -> Result<[FixedBiquad; DIFFUSE_FIELD_REFERENCE_STAGE_COUNT], String> {
    DIFFUSE_FIELD_REFERENCE_BANDS
        .iter()
        .map(|&(kind, frequency_hz, q, gain_db)| {
            FixedBiquad::new(rate, frequency_hz, q, gain_db, kind)
        })
        .collect::<Result<Vec<_>, _>>()?
        .try_into()
        .map_err(|_| "invalid diffuse-field stage count".into())
}

pub(crate) fn supports_diffuse_field(rate: u32) -> bool {
    rate > 0
        && DIFFUSE_FIELD_REFERENCE_BANDS
            .iter()
            .all(|&(_, frequency_hz, _, _)| f64::from(frequency_hz) < f64::from(rate) * 0.5)
}

/// Independent fixed diffuse-field filter for one bed channel or object.
///
/// The filter runs only while enabled or ramping, so the default off state
/// pays no per-source biquad cost. The 50 ms dry/wet ramp is owned here;
/// callers only supply the source-rate PCM and a boolean target.
pub(crate) struct MonoProcessor {
    filters: Option<[FixedBiquad; DIFFUSE_FIELD_REFERENCE_STAGE_COUNT]>,
    direction: crate::diffuse_field_direction::Processor,
    rate: u32,
    mix: f32,
    target: bool,
}

impl Default for MonoProcessor {
    fn default() -> Self {
        Self {
            filters: None,
            direction: Default::default(),
            rate: 0,
            mix: 0.0,
            target: false,
        }
    }
}

impl MonoProcessor {
    pub(crate) fn prepare(&mut self, rate: u32, target: bool) -> Result<(), String> {
        if !target {
            self.direction.set_curve(None);
        }
        // The default off state is allocation-free. A source that has never
        // been enabled does not need coefficient setup just because a render
        // block is prepared.
        if !target && self.filters.is_none() {
            self.direction.disable_immediately();
            self.rate = rate;
            self.mix = 0.0;
            self.target = false;
            return Ok(());
        }
        if self.filters.is_none() || self.rate != rate {
            self.filters = Some(diffuse_field_array(rate)?);
            self.rate = rate;
            self.mix = if target { 1.0 } else { 0.0 };
        }
        self.direction.prepare(rate)?;
        self.target = target;
        Ok(())
    }

    pub(crate) fn mix(&self) -> f32 {
        self.mix.max(self.direction.mix())
    }

    pub(crate) fn is_idle(&self) -> bool {
        self.mix == 0.0 && !self.target && self.direction.is_idle()
    }

    pub(crate) fn set_direction_curve(&mut self, curve: Option<[f32; 4]>) {
        self.direction.set_curve(curve);
    }

    #[cfg(test)]
    pub(crate) fn direction_target_db(&self) -> Option<[f32; 4]> {
        self.direction.target_db()
    }

    pub(crate) fn process(&mut self, input: f32) -> f32 {
        let target = if self.target { 1.0 } else { 0.0 };
        if self.mix == 0.0 && target == 0.0 && self.direction.is_idle() {
            return input;
        }
        let mixed = if self.mix == 0.0 && target == 0.0 {
            input
        } else {
            let Some(filters) = &mut self.filters else {
                return self.direction.process(input);
            };
            let mut wet = f64::from(input);
            for stage in filters {
                wet = stage.process(wet);
            }
            let current = self.mix;
            if current != target {
                let step = 1.0 / (self.rate.max(1) as f32 * 0.05);
                self.mix = (current + (target - current).clamp(-step, step)).clamp(0.0, 1.0);
                if self.mix == 0.0 {
                    if let Some(filters) = &mut self.filters {
                        for stage in filters {
                            stage.z1 = 0.0;
                            stage.z2 = 0.0;
                        }
                    }
                }
            }
            input * (1.0 - current) + wet as f32 * current
        };
        self.direction.process(mixed)
    }

    pub(crate) fn disable_immediately(&mut self) {
        self.target = false;
        self.mix = 0.0;
        self.direction.disable_immediately();
        self.reset_history();
    }

    pub(crate) fn begin_fade_in(&mut self) {
        self.target = true;
        self.mix = 0.0;
        self.reset_history();
    }

    pub(crate) fn reset_history(&mut self) {
        if let Some(filters) = &mut self.filters {
            for stage in filters {
                stage.z1 = 0.0;
                stage.z2 = 0.0;
            }
        }
        self.direction.reset_history();
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "kebab-case")]
#[repr(u8)]
pub enum Profile {
    #[default]
    Reference = 0,
    #[serde(rename = "sony-wh1000xm5-broad-v1")]
    SonyWh1000Xm5 = 1,
    #[serde(rename = "diffuse-field-reference-v1")]
    DiffuseFieldReference = 3,
}
impl Profile {
    pub fn id(self) -> &'static str {
        match self {
            Self::Reference => "reference",
            Self::SonyWh1000Xm5 => "sony-wh1000xm5-broad-v1",
            Self::DiffuseFieldReference => "diffuse-field-reference-v1",
        }
    }
    pub fn from_code(code: u8) -> Self {
        match code {
            1 => Self::SonyWh1000Xm5,
            3 => Self::DiffuseFieldReference,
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
pub struct Bank {
    profile: Profile,
    id: String,
    revision: u64,
    monitor: Option<crate::monitor::Settings>,
    filters: Option<[Vec<FixedBiquad>; 2]>,
    gain: f64,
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
            Profile::DiffuseFieldReference => diffuse_field_stages(rate)?,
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
            gain: match profile {
                Profile::Reference => 1.0,
                Profile::SonyWh1000Xm5 => 10.0_f64.powf(f64::from(XM5_PREAMP_DB) / 20.0),
                Profile::DiffuseFieldReference => {
                    10.0_f64.powf(f64::from(DIFFUSE_FIELD_REFERENCE_PREAMP_DB) / 20.0)
                }
            },
        })
    }
    /// Called on the native control/preparation thread, never per sample.
    pub fn prepared(p: &sda_headphone::Prepared, revision: u64) -> Self {
        let stages = p
            .coefficients
            .iter()
            .map(|&c| FixedBiquad {
                c,
                z1: 0.0,
                z2: 0.0,
            })
            .collect::<Vec<_>>();
        Self {
            profile: Profile::Reference,
            id: p.file_sha256.clone(),
            revision,
            monitor: p.monitor.clone(),
            filters: if stages.is_empty() && p.gain == 1.0 {
                None
            } else {
                Some([stages.clone(), stages])
            },
            gain: p.gain,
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
            || self.filters.as_ref().is_some_and(|f| !f[0].is_empty())
            || self.gain != 1.0
    }
    fn process(&mut self, input: [f32; 2]) -> [f32; 2] {
        let Some(filters) = &mut self.filters else {
            return input;
        };
        std::array::from_fn(|ear| {
            let mut x = f64::from(input[ear]);
            for stage in &mut filters[ear] {
                x = stage.process(x);
            }
            (x * self.gain) as f32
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
    /// Reverse an in-progress crossfade without moving backwards through the
    /// already-applied weights. Swapping the two banks and reflecting the
    /// frame counter preserves the exact output mix and both filter histories
    /// at the reversal sample.
    pub(crate) fn reverse_transition(&mut self) -> bool {
        let Some(next) = self.next.take() else {
            return false;
        };
        self.queued = None;
        if self.frame == 0 {
            // No sample has used the pending bank yet. Dropping it is both
            // exact and avoids representing a reversal as frame == fade.
            self.next = None;
            return true;
        }
        let previous = std::mem::replace(&mut self.current, next);
        self.next = Some(previous);
        self.frame = self.fade.saturating_sub(self.frame);
        true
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
        let Some(next) = &mut self.next else { return a };
        let b = next.process(input);
        let mix = self.frame as f32 / self.fade as f32;
        let result = std::array::from_fn(|ear| a[ear] * (1.0 - mix) + b[ear] * mix);
        self.frame += 1;
        if self.frame >= self.fade {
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
        self.next = None;
        self.queued = None;
        self.frame = 0;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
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
    #[test]
    fn diffuse_field_reference_is_a_generic_fixed_transfer_without_preamp_attenuation() {
        for rate in [44100, 48000, 96000] {
            let bank = Bank::new(Profile::DiffuseFieldReference, rate).unwrap();
            assert_eq!(
                bank.filters.as_ref().unwrap()[0].len(),
                DIFFUSE_FIELD_REFERENCE_STAGE_COUNT
            );
            assert_eq!(bank.gain, 1.0);
            let filters = bank.filters.unwrap();
            let response_at = |f: f64| {
                let response = filters[0].iter().fold([f64::from(bank.gain), 0.0], |a, s| {
                    let b = s.frequency_response(rate, f);
                    [a[0] * b[0] - a[1] * b[1], a[0] * b[1] + a[1] * b[0]]
                });
                assert_eq!(
                    response,
                    filters[1].iter().fold([f64::from(bank.gain), 0.0], |a, s| {
                        let b = s.frequency_response(rate, f);
                        [a[0] * b[0] - a[1] * b[1], a[0] * b[1] + a[1] * b[0]]
                    })
                );
                response
            };
            let mut minimum = f64::INFINITY;
            let mut maximum = f64::NEG_INFINITY;
            for i in 1..(rate / 2) {
                let response = response_at(i as f64);
                let db = 20.0 * response[0].hypot(response[1]).log10();
                minimum = minimum.min(db);
                maximum = maximum.max(db);
            }
            assert!(
                (-3.0..=-2.5).contains(&minimum),
                "diffuse-field reference full-band minimum changed at {rate}: {minimum} dB"
            );
            assert!(
                (1.8..=2.2).contains(&maximum),
                "diffuse-field reference peak changed at {rate}: {maximum} dB"
            );
            for (hz, expected_db, tolerance) in [
                (40., -2.683, 0.12),
                (1000., 0.073, 0.12),
                (8000., 1.363, 0.15),
                (20000., -0.365, 0.35),
            ] {
                let response = response_at(hz);
                let actual_db = 20.0 * response[0].hypot(response[1]).log10();
                assert!(
                    (actual_db - expected_db).abs() < tolerance,
                    "rate={rate} hz={hz} expected={expected_db} actual={actual_db}"
                );
            }
        }
    }
    #[test]
    fn diffuse_field_reference_fits_all_published_he1_points() {
        let rate = 48000;
        let bank = Bank::new(Profile::DiffuseFieldReference, rate).unwrap();
        let filters = bank.filters.as_ref().unwrap();
        let response_db = |f: f64| {
            let response = filters[0].iter().fold([f64::from(bank.gain), 0.0], |a, s| {
                let b = s.frequency_response(rate, f);
                [a[0] * b[0] - a[1] * b[1], a[0] * b[1] + a[1] * b[0]]
            });
            20.0 * response[0].hypot(response[1]).log10()
        };
        let targets = [
            (100.0, -2.76),
            (125.0, -2.24),
            (160.0, -1.69),
            (200.0, -1.69),
            (250.0, -1.69),
            (315.0, -1.26),
            (400.0, -1.69),
            (500.0, -0.62),
            (630.0, -0.26),
            (800.0, 0.84),
            (1000.0, -0.26),
            (1250.0, 0.84),
            (1600.0, 1.39),
            (2000.0, 1.39),
            (2500.0, 1.67),
            (3150.0, 1.67),
            (4000.0, 1.67),
            (5000.0, 2.28),
            (6300.0, 0.90),
            (8000.0, 1.56),
            (10000.0, 0.90),
            (12500.0, -0.62),
        ];
        let errors = targets
            .into_iter()
            .map(|(hz, target)| response_db(hz) - target)
            .collect::<Vec<_>>();
        let rms =
            (errors.iter().map(|error| error * error).sum::<f64>() / errors.len() as f64).sqrt();
        let maximum = errors.iter().map(|error| error.abs()).fold(0.0, f64::max);
        assert!(
            rms < 0.23,
            "diffuse-field reference left the full HE 1 curve: RMS={rms} dB"
        );
        assert!(
            maximum < 0.38,
            "diffuse-field reference left a HE 1 point: max={maximum} dB"
        );
    }
    #[test]
    fn diffuse_field_reference_can_be_enabled_and_disabled_without_changing_the_ear_delay() {
        let mut p = Processor::new(48000);
        p.set(Profile::SonyWh1000Xm5, true).unwrap();
        p.set(Profile::DiffuseFieldReference, false).unwrap();
        for _ in 0..3000 {
            let out = p.process([0.01, 0.01]);
            assert_eq!(out[0], out[1]);
        }
        assert_eq!(p.current(), Profile::DiffuseFieldReference);
        p.set(Profile::SonyWh1000Xm5, false).unwrap();
        for _ in 0..3000 {
            let out = p.process([0.01, 0.01]);
            assert_eq!(out[0], out[1]);
        }
        assert_eq!(p.current(), Profile::SonyWh1000Xm5);
    }
    #[test]
    fn diffuse_field_transition_reversal_is_sample_continuous_and_ends_at_the_reversed_target() {
        let mut untouched = Processor::new(48_000);
        let mut reference = Processor::new(48_000);
        untouched.set(Profile::DiffuseFieldReference, true).unwrap();
        reference.set(Profile::DiffuseFieldReference, true).unwrap();
        untouched.set(Profile::Reference, false).unwrap();
        assert!(untouched.reverse_transition());
        assert_eq!(untouched.current(), Profile::DiffuseFieldReference);
        assert_eq!(untouched.target(), Profile::DiffuseFieldReference);
        assert_eq!(
            untouched.process([0.073, -0.041]),
            reference.process([0.073, -0.041]),
            "zero-sample reversal changed the active bank"
        );

        let mut reversed = Processor::new(48000);
        let mut forward = Processor::new(48000);
        reversed.set(Profile::DiffuseFieldReference, true).unwrap();
        forward.set(Profile::DiffuseFieldReference, true).unwrap();
        reversed.set(Profile::Reference, false).unwrap();
        forward.set(Profile::Reference, false).unwrap();
        for i in 0..123 {
            let input = [
                (i as f32 * 0.031).sin() * 0.1,
                (i as f32 * 0.047).cos() * 0.08,
            ];
            assert_eq!(reversed.process(input), forward.process(input));
        }
        assert!(reversed.reverse_transition());
        let input = [0.073, -0.041];
        assert_eq!(
            reversed.process(input),
            forward.process(input),
            "reversal changed the output blend or filter history at the transition sample"
        );
        for i in 0..3000 {
            let input = [(i as f32 * 0.019).sin() * 0.05; 2];
            reversed.process(input);
            forward.process(input);
        }
        assert_eq!(reversed.current(), Profile::DiffuseFieldReference);
        assert_eq!(reversed.target(), Profile::DiffuseFieldReference);
        assert_eq!(forward.current(), Profile::Reference);
        assert_eq!(forward.target(), Profile::Reference);
    }
    #[test]
    fn mono_processor_is_lazy_when_off_and_clears_history_after_fading_out() {
        assert!(supports_diffuse_field(44_100));
        assert!(supports_diffuse_field(48_000));
        assert!(!supports_diffuse_field(22_050));
        assert!(!supports_diffuse_field(0));

        let mut off = MonoProcessor::default();
        off.prepare(48_000, false).unwrap();
        assert!(
            off.filters.is_none(),
            "disabled source allocated filter state"
        );
        assert_eq!(off.process(0.125), 0.125);
        assert!(off.prepare(8_000, true).is_err());

        let mut p = MonoProcessor::default();
        p.prepare(48_000, true).unwrap();
        assert_eq!(p.mix(), 1.0);
        for i in 0..2048 {
            p.process((i as f32 * 0.13).sin() * 0.1);
        }
        assert!(p
            .filters
            .as_ref()
            .unwrap()
            .iter()
            .any(|stage| stage.z1 != 0.0 || stage.z2 != 0.0));
        p.prepare(48_000, false).unwrap();
        for _ in 0..2402 {
            p.process(0.0);
        }
        assert_eq!(p.mix(), 0.0);
        assert!(
            p.filters
                .as_ref()
                .unwrap()
                .iter()
                .all(|stage| stage.z1 == 0.0 && stage.z2 == 0.0),
            "disabled source retained stale filter history"
        );
        assert_eq!(p.process(0.25), 0.25);
    }
}
