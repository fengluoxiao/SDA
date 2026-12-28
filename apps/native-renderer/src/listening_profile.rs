//! Bounded personal listening preferences, not measured ear/headphone correction.
//! Both ears share broad shelves before final loudness/peak measurement. No HRTF
//! notch equalisation, delay changes or independent ear gains are introduced.
use crate::dsp::Biquad;
use serde::{Deserialize, Serialize};
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase", deny_unknown_fields)]
pub struct Settings {
    pub rear: f32,
    pub height: f32,
    pub bass_db: f32,
    pub treble_db: f32,
    /// Optional device-independent diffuse-field reference layer fitted across
    /// the HE 1 manual's full published residual curve. It is not a
    /// per-headphone calibration. Kept in this small preference document so
    /// every host can persist and restore it through the existing native
    /// command.
    pub diffuse_field_tuning: bool,
    /// Apply the same fixed diffuse-field transfer independently to every bed
    /// channel and object. Requires `diffuse_field_tuning`; turning the parent
    /// switch off therefore requires this field to be false as well.
    pub per_source_diffuse_field: bool,
}
impl Default for Settings {
    fn default() -> Self {
        Self {
            rear: 1.,
            height: 1.,
            bass_db: 0.,
            treble_db: 0.,
            diffuse_field_tuning: false,
            per_source_diffuse_field: false,
        }
    }
}
impl Settings {
    pub fn validate(self) -> Result<Self, String> {
        if !self.rear.is_finite()
            || !(0.5..=1.5).contains(&self.rear)
            || !self.height.is_finite()
            || !(0.5..=1.5).contains(&self.height)
            || !self.bass_db.is_finite()
            || !(-3.0..=3.0).contains(&self.bass_db)
            || !self.treble_db.is_finite()
            || !(-3.0..=3.0).contains(&self.treble_db)
        {
            return Err("试听参数超出范围".into());
        }
        if self.per_source_diffuse_field && !self.diffuse_field_tuning {
            return Err("逐声源扩散场需要先开启完全扩散场调音".into());
        }
        Ok(self)
    }
    pub(crate) fn directional(self, position: [f32; 3]) -> f32 {
        let [x, y, z] = position;
        let r = (x * x + y * y + z * z).sqrt();
        if !r.is_finite() || r < 1e-8 {
            return 1.;
        }
        let rear = (-y / r).max(0.);
        let vertical = (z / r).abs();
        let sum = rear + vertical;
        // Convex weights: no double dose at upper/lower rear intersections.
        1. + (rear * (self.rear - 1.) + vertical * (self.height - 1.)) / sum.max(1.)
    }
}
pub(crate) struct Processor {
    settings: Settings,
    bank: [[Biquad; 2]; 2],
    target: [[Biquad; 2]; 2],
    mix: f32,
    rate: u32,
    pending: Option<Settings>,
}
impl Processor {
    pub fn new(rate: u32) -> Self {
        let bank = Self::filters(rate, Settings::default());
        Self {
            settings: Settings::default(),
            bank,
            target: bank,
            mix: 1.,
            rate,
            pending: None,
        }
    }
    fn filters(rate: u32, s: Settings) -> [[Biquad; 2]; 2] {
        [[
            Biquad::lowshelf(
                rate,
                120f32.min(rate as f32 * 0.1),
                std::f32::consts::FRAC_1_SQRT_2,
                s.bass_db,
            )
            .unwrap(),
            Biquad::highshelf(
                rate,
                6000f32.min(rate as f32 * 0.3),
                std::f32::consts::FRAC_1_SQRT_2,
                s.treble_db,
            )
            .unwrap(),
        ]; 2]
    }
    pub fn set(&mut self, s: Settings) -> Result<(), String> {
        let s = s.validate()?;
        // Coalesce quick UI changes; never reset an audible crossfade midway.
        if self.mix < 1. {
            self.pending = Some(s);
            return Ok(());
        }
        // The diffuse-field layer has its own processor. Updating only that
        // switch must not restart the unrelated tonal-preference fade.
        if self.settings.rear == s.rear
            && self.settings.height == s.height
            && self.settings.bass_db == s.bass_db
            && self.settings.treble_db == s.treble_db
        {
            self.settings = s;
            return Ok(());
        }
        self.settings = s;
        self.target = Self::filters(self.rate, s);
        self.mix = 0.;
        Ok(())
    }
    pub(crate) fn settings(&self) -> Settings {
        self.pending.unwrap_or(self.settings)
    }
    pub fn reset(&mut self) {
        let s = self.pending.take().unwrap_or(self.settings);
        *self = Self::new(self.rate);
        self.settings = s;
        self.bank = Self::filters(self.rate, s);
        self.target = self.bank;
    }
    pub fn process(&mut self, x: [f32; 2]) -> [f32; 2] {
        let run = |bank: &mut [[Biquad; 2]; 2]| {
            std::array::from_fn(|i| {
                let a = bank[i][0].process(x[i]);
                bank[i][1].process(a)
            })
        };
        let old = run(&mut self.bank);
        if self.mix >= 1. {
            return old;
        }
        let new = run(&mut self.target);
        let m = self.mix;
        self.mix = (self.mix + 1. / (self.rate.max(1) as f32 * 0.08)).min(1.);
        if self.mix == 1. {
            self.bank = self.target;
            if let Some(s) = self.pending.take() {
                let _ = self.set(s);
            }
        }
        std::array::from_fn(|i| old[i] * (1. - m) + new[i] * m)
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn settings_are_bounded_atomic_and_defaults_are_bit_exact() {
        let mut p = Processor::new(48000);
        for i in 0..10000 {
            let x = [(i as f32 * 0.1).sin() * 0.1, -0.02];
            assert_eq!(p.process(x), x);
        }
        assert!(p
            .set(Settings {
                bass_db: f32::NAN,
                ..Default::default()
            })
            .is_err());
        for key in ["rear", "height", "bassDb", "trebleDb"] {
            let s = format!("{{\"{key}\":99}}");
            assert!(serde_json::from_str::<Settings>(&s)
                .unwrap()
                .validate()
                .is_err());
        }
        let old: Settings =
            serde_json::from_str(r#"{"rear":1,"height":1,"bassDb":0,"trebleDb":0}"#).unwrap();
        assert!(!old.diffuse_field_tuning);
        assert!(!old.per_source_diffuse_field);
        let enabled: Settings = serde_json::from_str(
            r#"{"rear":1,"height":1,"bassDb":0,"trebleDb":0,"diffuseFieldTuning":true,"perSourceDiffuseField":true}"#,
        )
        .unwrap();
        assert!(enabled.diffuse_field_tuning);
        assert!(enabled.per_source_diffuse_field);
        assert!(enabled.validate().is_ok());
        assert!(Settings {
            diffuse_field_tuning: false,
            per_source_diffuse_field: true,
            ..Default::default()
        }
        .validate()
        .is_err());
        p.set(enabled).unwrap();
        assert_eq!(p.mix, 1.);
        assert_eq!(p.process([0.03, -0.02]), [0.03, -0.02]);
        p.set(Default::default()).unwrap();
        assert_eq!(p.mix, 1.);
        assert_eq!(p.process([0.03, -0.02]), [0.03, -0.02]);
    }
    #[test]
    fn corner_weights_are_continuous_and_do_not_stack() {
        let s = Settings {
            rear: 1.5,
            height: 1.5,
            ..Default::default()
        };
        for y in -100..=100 {
            for z in -100..=100 {
                let v = s.directional([0.1, y as f32 / 100., z as f32 / 100.]);
                assert!((1.0..=1.500001).contains(&v));
            }
        }
        assert_eq!(s.directional([0., 1., 0.]), 1.);
    }
    #[test]
    fn quick_changes_remain_linked_and_reset_keeps_last_preference() {
        let mut p = Processor::new(48000);
        for i in 0..20000 {
            if i % 250 == 0 {
                p.set(Settings {
                    bass_db: if i % 500 == 0 { 3. } else { -3. },
                    ..Default::default()
                })
                .unwrap();
            }
            let y = p.process([0.1, 0.1]);
            assert_eq!(y[0], y[1]);
            assert!(y[0].is_finite() && y[0].abs() < 0.3);
        }
        let last = p.pending.unwrap_or(p.settings);
        p.reset();
        assert_eq!(p.settings, last);
    }
}

#[cfg(test)]
mod audio_response_tests {
    use super::*;
    #[test]
    fn shelves_have_real_bounded_response_without_changing_ear_difference() {
        for rate in [44100, 48000, 96000] {
            for gain in [-3., 3.] {
                let mut p = Processor::new(rate);
                p.set(Settings {
                    bass_db: gain,
                    treble_db: gain,
                    ..Default::default()
                })
                .unwrap();
                let (mut a, mut b) = (0., 0.);
                for i in 0..rate * 2 {
                    let x = 0.04 * (std::f32::consts::TAU * 40. * i as f32 / rate as f32).sin();
                    let y = p.process([x, x * 0.5]);
                    assert!((y[0] * 0.5 - y[1]).abs() < 1e-7);
                    if i >= rate {
                        a += f64::from(x).powi(2);
                        b += f64::from(y[0]).powi(2);
                    }
                }
                let measured = 10. * (b / a).log10();
                assert!(
                    (measured - f64::from(gain)).abs() < 0.25,
                    "{rate} requested={gain} measured={measured}"
                );
            }
        }
    }
    #[test]
    fn one_degree_rear_top_bottom_grid_has_no_calibration_boundary() {
        let s = Settings {
            rear: 1.5,
            height: 0.5,
            ..Default::default()
        };
        for az in -180..=180 {
            let mut previous: Option<f32> = None;
            for el in -90..=90 {
                let (a, e) = ((az as f32).to_radians(), (el as f32).to_radians());
                let p = [a.sin() * e.cos(), a.cos() * e.cos(), e.sin()];
                let v = s.directional(p);
                if let Some(old) = previous {
                    assert!((v - old).abs() < 0.02, "{az}/{el}");
                }
                previous = Some(v);
            }
        }
    }
}

#[cfg(test)]
mod renderer_tests {
    use crate::*;
    fn render_settings(settings: super::Settings, fast: bool) -> Vec<f32> {
        let mut e = Engine::new(48000, 2);
        e.set_layout(vbap::LayoutId::Dolby7_1_4).unwrap();
        let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../assets/hrtf/apple-hrtfhq-v1/hrtf-dense/hrtf-set.json");
        e.replace_hrtf(hrtf::NativeHrtfSet::load_calibrated(&path).unwrap(), 0.)
            .unwrap();
        e.set_spatial_enhancement(false).unwrap();
        e.set_direct_objects(true).unwrap();
        e.set_directional_hrtf(true);
        e.set_output_volume(1., true);
        e.set_master_preamp_db(0.).unwrap();
        e.disable_fast_objects = !fast;
        e.direct_mix = 1.;
        e.output_active = true;
        e.paused = false;
        e.set_listening_profile(settings).unwrap();
        let mut source = Source {
            kind: SourceKind::Object,
            position: [0., 1., 0.],
            gain: 1.,
            target_gain: 1.,
            availability: 1.,
            availability_target: 1.,
            ..Default::default()
        };
        let frames = 96000;
        let input: Vec<f32> = (0..frames)
            .map(|i| {
                let t = std::f32::consts::TAU * i as f32 / 48000.;
                0.002 * ((40. * t).sin() + (1000. * t).sin() + (8000. * t).sin())
            })
            .collect();
        source.samples.write(0, 0, &input);
        e.sources.insert("audition".into(), source);
        e.route_source_now("audition", 0).unwrap();
        let mut pcm = vec![0.; frames * 2];
        for block in pcm.chunks_mut(173 * 2) {
            e.render_into(block, 2);
        }
        assert_eq!(e.peak_guard.diagnostic_gain(), 1.);
        e.reset_seek(0, 24000);
        assert_eq!(
            e.auxiliary_balance.listening, settings,
            "seek erased calibration"
        );
        e.authored.enabled = true;
        assert!(e.set_listening_profile(Default::default()).is_err());
        assert_eq!(e.auxiliary_balance.listening, settings);
        pcm
    }
    fn render_fast_object_scene(settings: super::Settings, fast: bool) -> (Vec<f32>, u64) {
        let mut e = Engine::new(48_000, 2);
        e.set_layout(vbap::LayoutId::Dolby7_1_4).unwrap();
        let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../assets/hrtf/apple-hrtfhq-v1/hrtf-dense/hrtf-set.json");
        e.replace_hrtf(hrtf::NativeHrtfSet::load_calibrated(&path).unwrap(), 0.)
            .unwrap();
        e.set_spatial_enhancement(false).unwrap();
        e.set_direct_objects(true).unwrap();
        e.set_directional_hrtf(true);
        e.set_output_volume(1., true);
        e.set_master_preamp_db(0.).unwrap();
        e.disable_fast_objects = !fast;
        e.direct_mix = 1.;
        e.output_active = true;
        e.paused = false;
        e.set_listening_profile(settings).unwrap();
        let frames = 96_000;
        let input: Vec<f32> = (0..frames)
            .map(|i| {
                let t = std::f32::consts::TAU * i as f32 / 48_000.;
                0.0002 * ((40. * t).sin() + (1000. * t).sin() + (8000. * t).sin())
            })
            .collect();
        for index in 0..8 {
            let mut source = Source {
                kind: SourceKind::Object,
                object_id: Some(index),
                position: [
                    -0.8 + index as f32 * 0.2,
                    0.7,
                    if index % 2 == 0 { 0.2 } else { -0.2 },
                ],
                gain: 1.,
                target_gain: 1.,
                availability: 1.,
                availability_target: 1.,
                ..Default::default()
            };
            source.samples.write(0, 0, &input);
            let id = format!("object:{index}");
            e.sources.insert(id.clone(), source);
            e.route_source_now(&id, 0).unwrap();
        }
        let mut pcm = vec![0.; frames * 2];
        for block in pcm.chunks_mut(173 * 2) {
            e.render_into(block, 2);
        }
        assert_eq!(e.peak_guard.diagnostic_gain(), 1.);
        (pcm, e.fast_object_blocks)
    }
    fn render_plain_fast_scene(fast: bool, compatible: bool) -> (Vec<f32>, u64, bool) {
        let mut e = Engine::new(48_000, 2);
        e.set_layout(vbap::LayoutId::Dolby7_1_4).unwrap();
        e.replace_hrtf(hrtf::NativeHrtfSet::synthetic(24, 96, 768).unwrap(), 0.)
            .unwrap();
        e.set_binaural_enabled(false);
        e.set_spatial_enhancement(false).unwrap();
        e.set_direct_objects(true).unwrap();
        e.set_directional_hrtf(true);
        e.set_output_volume(1., true);
        e.set_master_preamp_db(0.).unwrap();
        e.disable_fast_objects = !fast;
        e.direct_mix = 1.;
        e.output_active = true;
        e.paused = false;
        e.set_listening_profile(super::Settings {
            diffuse_field_tuning: true,
            per_source_diffuse_field: true,
            ..Default::default()
        })
        .unwrap();
        let frames = 4_800;
        let input: Vec<f32> = (0..frames)
            .map(|i| {
                let t = std::f32::consts::TAU * i as f32 / 48_000.;
                0.0002 * ((440. * t).sin() + (1320. * t).sin())
            })
            .collect();
        for index in 0..8 {
            let mut source = Source {
                kind: SourceKind::Object,
                object_id: Some(index),
                position: [-0.7 + index as f32 * 0.2, 0.8, 0.],
                gain: 1.,
                target_gain: 1.,
                availability: 1.,
                availability_target: 1.,
                ..Default::default()
            };
            source.samples.write(0, 0, &input);
            let id = format!("object:{index}");
            e.sources.insert(id.clone(), source);
            e.route_source_now(&id, 0).unwrap();
        }
        if compatible {
            let carried = vec![0.02_f32; frames];
            let mut plain = compatible_pcm::CompatiblePcm::new();
            plain.write(0, 0, &[carried.clone(), carried]);
            e.compatible_pcm = Some(plain);
        }
        let mut pcm = vec![0.; frames * 2];
        for block in pcm.chunks_mut(173 * 2) {
            e.render_into(block, 2);
        }
        let consumed = e
            .compatible_pcm
            .as_ref()
            .is_some_and(|plain| !plain.has_at(0) && !plain.has_at(frames as u64 - 1));
        (pcm, e.fast_object_blocks, consumed)
    }
    fn render(gain: f32, fast: bool) -> Vec<f32> {
        render_settings(
            super::Settings {
                bass_db: gain,
                treble_db: gain,
                ..Default::default()
            },
            fast,
        )
    }
    #[test]
    fn diffuse_field_tuning_is_generic_keeps_the_output_bank_and_survives_reset() {
        let mut e = Engine::new(48000, 2);
        let enabled = super::Settings {
            diffuse_field_tuning: true,
            ..Default::default()
        };
        e.set_output_profile_bank(output_device::Bank::identity(41))
            .unwrap();
        e.set_listening_profile(enabled).unwrap();
        assert_eq!(
            e.output_device.current(),
            output_device::Profile::Reference,
            "the generic layer must not replace the existing output bank"
        );
        assert_eq!(e.output_device.revisions(), (41, 41));
        assert_eq!(
            e.diffuse_field.current(),
            output_device::Profile::DiffuseFieldReference
        );
        e.reset_session(0);
        assert_eq!(
            e.diffuse_field.current(),
            output_device::Profile::DiffuseFieldReference,
            "seek/session reset must keep the selected fixed transfer"
        );
        assert!(e.listening.settings.diffuse_field_tuning);

        e.set_listening_profile(Default::default()).unwrap();
        assert_eq!(e.diffuse_field.current(), output_device::Profile::Reference);
        assert_eq!(e.output_device.revisions(), (41, 41));
    }
    #[test]
    fn diffuse_field_tuning_fades_independently_of_output_bank_changes() {
        let mut e = Engine::new(48000, 2);
        e.set_output_profile_bank(output_device::Bank::identity(17))
            .unwrap();
        e.output_active = true;
        e.paused = false;
        e.sample_pos = 4800;

        let enabled = super::Settings {
            diffuse_field_tuning: true,
            ..Default::default()
        };
        e.set_listening_profile(enabled).unwrap();
        assert_eq!(
            e.diffuse_field.target(),
            output_device::Profile::DiffuseFieldReference
        );
        e.set_listening_profile(Default::default()).unwrap();
        assert_eq!(e.diffuse_field.target(), output_device::Profile::Reference);
        for _ in 0..3000 {
            e.diffuse_field.process([0.01, 0.01]);
        }
        assert_eq!(e.diffuse_field.current(), output_device::Profile::Reference);

        e.set_output_profile_bank(output_device::Bank::identity(18))
            .unwrap();
        e.set_listening_profile(enabled).unwrap();
        assert_eq!(
            e.diffuse_field.target(),
            output_device::Profile::DiffuseFieldReference
        );
        assert_eq!(e.output_device.revisions(), (18, 18));
    }
    #[test]
    fn diffuse_field_selection_survives_hrtf_loading() {
        let mut e = Engine::new(48000, 2);
        let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../assets/hrtf/apple-hrtfhq-v1/hrtf-dense/hrtf-set.json");
        e.set_listening_profile(super::Settings {
            diffuse_field_tuning: true,
            ..Default::default()
        })
        .unwrap();
        e.replace_hrtf(hrtf::NativeHrtfSet::load_calibrated(&path).unwrap(), 0.04)
            .unwrap();
        assert_eq!(
            e.diffuse_field.current(),
            output_device::Profile::DiffuseFieldReference
        );
        assert_eq!(
            e.diffuse_field.target(),
            output_device::Profile::DiffuseFieldReference
        );
    }
    fn tone(pcm: &[f32], hz: f64, ear: usize) -> f64 {
        let (mut re, mut im) = (0., 0.);
        for (i, p) in pcm[144000..].chunks_exact(2).enumerate() {
            let t = std::f64::consts::TAU * hz * i as f64 / 48000.;
            re += f64::from(p[ear]) * t.cos();
            im += f64::from(p[ear]) * t.sin();
        }
        re.hypot(im)
    }
    #[test]
    fn real_mixer_applies_shelves_and_preserves_ear_ratio_in_both_paths() {
        for fast in [false, true] {
            let baseline = render(0., fast);
            for gain in [-3., 3.] {
                let output = render(gain, fast);
                assert!(output.iter().all(|x| x.is_finite()));
                for hz in [40., 8000.] {
                    let db: [f64; 2] = std::array::from_fn(|ear| {
                        20. * (tone(&output, hz, ear) / tone(&baseline, hz, ear)).log10()
                    });
                    assert!((db[0] - db[1]).abs() < 0.03, "ear ratio changed: {db:?}");
                    // A shelf's nominal gain is its asymptote; 8 kHz is still in
                    // the 6 kHz transition. Compare PCM with the actual transfer.
                    let settings = super::Settings {
                        bass_db: gain,
                        treble_db: gain,
                        ..Default::default()
                    };
                    let filters = super::Processor::filters(48000, settings);
                    let expected = filters[0]
                        .iter()
                        .map(|f| {
                            let [re, im] = f.frequency_response(48000, hz);
                            20. * re.hypot(im).log10()
                        })
                        .sum::<f64>();
                    assert!(
                        expected.abs() > 2.,
                        "test tone must exercise a substantial shelf"
                    );
                    assert!(db.iter().all(|v|(*v-expected).abs()<0.06),"shelves missing in actual mixer: fast={fast} hz={hz} expected={expected} actual={db:?}");
                }
            }
        }
    }
    #[test]
    fn diffuse_field_tuning_applies_its_fixed_transfer_to_the_final_mix() {
        for fast in [false, true] {
            let baseline = render_settings(Default::default(), fast);
            let tuned = render_settings(
                super::Settings {
                    diffuse_field_tuning: true,
                    ..Default::default()
                },
                fast,
            );
            for (hz, expected_db) in [(40., -2.683), (1000., 0.073), (8000., 1.363)] {
                for ear in 0..2 {
                    let db = 20. * (tone(&tuned, hz, ear) / tone(&baseline, hz, ear)).log10();
                    assert!(
                        (db - expected_db).abs() < 0.15,
                        "fast={fast} hz={hz} ear={ear} expected={expected_db} actual={db}"
                    );
                }
            }
        }
    }
    #[test]
    fn per_source_diffuse_field_keeps_reference_transfer_and_adds_bounded_direction_contrast() {
        for fast in [false, true] {
            let baseline = render_settings(Default::default(), fast);
            let global = render_settings(
                super::Settings {
                    diffuse_field_tuning: true,
                    ..Default::default()
                },
                fast,
            );
            let local = render_settings(
                super::Settings {
                    diffuse_field_tuning: true,
                    per_source_diffuse_field: true,
                    ..Default::default()
                },
                fast,
            );
            let mut saw_direction_contrast = false;
            for (hz, expected_db) in [(40., -2.683), (1000., 0.073), (8000., 1.363)] {
                for ear in 0..2 {
                    let local_db = 20. * (tone(&local, hz, ear) / tone(&baseline, hz, ear)).log10();
                    let global_db =
                        20. * (tone(&global, hz, ear) / tone(&baseline, hz, ear)).log10();
                    let allowance = if hz >= 8000. { 2.2 } else { 0.15 };
                    assert!(
                        (local_db - expected_db).abs() < allowance,
                        "fast={fast} hz={hz} ear={ear} expected={expected_db} actual={local_db}"
                    );
                    assert!(
                        (global_db - expected_db).abs() < 0.15,
                        "global reference transfer changed: fast={fast} hz={hz} ear={ear} expected={expected_db} global={global_db}"
                    );
                    if hz >= 8000. {
                        assert!((local_db - global_db).abs() <= 2.2);
                        saw_direction_contrast |= (local_db - global_db).abs() > 0.005;
                    } else {
                        assert!((local_db - global_db).abs() < 0.03);
                    }
                }
            }
            assert!(
                saw_direction_contrast,
                "per-source mode did not add direction-dependent DTF contrast: fast={fast}"
            );
        }
    }
    #[test]
    fn per_source_diffuse_field_fast_object_path_matches_the_fixed_transfer_once() {
        let baseline = render_fast_object_scene(Default::default(), false);
        let general = render_fast_object_scene(
            super::Settings {
                diffuse_field_tuning: true,
                per_source_diffuse_field: true,
                ..Default::default()
            },
            false,
        );
        let (fast, fast_blocks) = render_fast_object_scene(
            super::Settings {
                diffuse_field_tuning: true,
                per_source_diffuse_field: true,
                ..Default::default()
            },
            true,
        );
        assert!(
            fast_blocks > 0,
            "eight-object scene did not enter the fast path"
        );
        for (name, pcm) in [
            ("baseline", &baseline.0),
            ("general", &general.0),
            ("fast", &fast),
        ] {
            let peak = pcm.iter().map(|v| v.abs()).fold(0.0_f32, f32::max);
            assert!(peak > 1e-6, "{name} scene was silent: peak={peak}");
        }
        for (hz, expected_db) in [(40., -2.683), (1000., 0.073), (8000., 1.363)] {
            for ear in 0..2 {
                let general_db =
                    20. * (tone(&general.0, hz, ear) / tone(&baseline.0, hz, ear)).log10();
                let fast_db = 20. * (tone(&fast, hz, ear) / tone(&baseline.0, hz, ear)).log10();
                let allowance = if hz >= 8000. { 2.2 } else { 0.15 };
                assert!(
                    (general_db - expected_db).abs() < allowance,
                    "hz={hz} ear={ear} expected={expected_db} actual={general_db}"
                );
                assert!(
                    (fast_db - general_db).abs() < 0.03,
                    "fast path double-filtered or diverged: hz={hz} ear={ear} fast={fast_db} general={general_db}"
                );
            }
        }
    }
    #[test]
    fn per_source_plain_mode_keeps_fast_objects_and_consumes_carried_pcm() {
        let (general, general_blocks, general_consumed) = render_plain_fast_scene(false, true);
        let (fast, fast_blocks, fast_consumed) = render_plain_fast_scene(true, true);
        assert_eq!(general_blocks, 0);
        assert_eq!(
            fast_blocks, 0,
            "fast objects must return to the general mixer while filtered plain PCM is required"
        );
        assert!(general_consumed && fast_consumed);
        let peak = general.iter().map(|v| v.abs()).fold(0.0_f32, f32::max);
        assert!(peak > 1e-5, "plain per-source scene lost all fast objects");
        let error = fast
            .iter()
            .zip(&general)
            .map(|(a, b)| (a - b).abs())
            .fold(0.0_f32, f32::max);
        assert!(
            error < 1e-7,
            "plain per-source output changed with the fast-path switch: {error}"
        );
    }
    #[test]
    fn per_source_plain_moving_object_updates_pan_inside_a_render_block() {
        let mut e = Engine::new(48_000, 2);
        e.set_layout(vbap::LayoutId::Dolby7_1_4).unwrap();
        e.replace_hrtf(hrtf::NativeHrtfSet::synthetic(24, 96, 768).unwrap(), 0.)
            .unwrap();
        e.set_binaural_enabled(false);
        e.set_spatial_enhancement(false).unwrap();
        e.set_output_volume(1., true);
        e.set_master_preamp_db(0.).unwrap();
        e.output_active = true;
        e.paused = false;
        e.set_listening_profile(super::Settings {
            diffuse_field_tuning: true,
            per_source_diffuse_field: true,
            ..Default::default()
        })
        .unwrap();
        let frames = 2_048;
        let input: Vec<f32> = (0..frames)
            .map(|i| (std::f32::consts::TAU * 440. * i as f32 / 48_000.).sin() * 0.01)
            .collect();
        let mut source = Source {
            kind: SourceKind::Object,
            object_id: Some(1),
            position: [-0.8, 0.8, 0.],
            gain: 1.,
            target_gain: 1.,
            availability: 1.,
            availability_target: 1.,
            ..Default::default()
        };
        source.spatial_events.insert(
            100,
            SpatialEvent {
                position: [0.8, 0.8, 0.],
                spread: 0.,
                extent: [0.; 3],
                diffuse: 0.,
                horizontal_only: false,
                zone_exclusion: Default::default(),
                distance_m: None,
                distance_infinite: false,
                depth_only: false,
                ramp: 200,
            },
        );
        source.samples.write(0, 0, &input);
        e.sources.insert("obj:1".into(), source);
        e.route_source_now("obj:1", 0).unwrap();
        let mut output = vec![0.; frames * 2];
        e.render_into(&mut output, 2);
        let peak = output.iter().map(|v| v.abs()).fold(0.0_f32, f32::max);
        assert!(
            peak > 1e-6,
            "plain moving-object scene was silent: peak={peak}"
        );
        let energy = |range: std::ops::Range<usize>, ear: usize| {
            output[range.start * 2..range.end * 2]
                .chunks_exact(2)
                .map(|frame| f64::from(frame[ear]).powi(2))
                .sum::<f64>()
        };
        let early_left = energy(1_280..1_340, 0);
        let early_right = energy(1_280..1_340, 1);
        let late_left = energy(1_680..1_880, 0);
        let late_right = energy(1_680..1_880, 1);
        assert!(
            early_left > early_right * 4.0,
            "left-origin object was not left-dominant: left={early_left} right={early_right}"
        );
        assert!(
            late_right > late_left * 4.0 && late_right > early_right * 4.0,
            "plain moving object stayed frozen at its block-start pan: early={early_right} lateRight={late_right} lateLeft={late_left}"
        );
    }
    #[test]
    fn per_source_plain_includes_distance_processing_before_mixing() {
        let render = |distance_m: Option<f32>| {
            let mut e = Engine::new(48_000, 2);
            e.set_layout(vbap::LayoutId::Dolby7_1_4).unwrap();
            e.replace_hrtf(hrtf::NativeHrtfSet::synthetic(24, 96, 768).unwrap(), 0.)
                .unwrap();
            e.set_binaural_enabled(false);
            e.set_spatial_enhancement(false).unwrap();
            e.set_output_volume(1., true);
            e.set_master_preamp_db(0.).unwrap();
            e.output_active = true;
            e.paused = false;
            e.set_listening_profile(super::Settings {
                diffuse_field_tuning: true,
                per_source_diffuse_field: true,
                ..Default::default()
            })
            .unwrap();
            let frames = 9_600;
            let input: Vec<f32> = (0..frames)
                .map(|i| (std::f32::consts::TAU * 440. * i as f32 / 48_000.).sin() * 0.01)
                .collect();
            let mut source = Source {
                kind: SourceKind::Object,
                object_id: Some(2),
                position: [-0.7, 0.8, 0.],
                distance_m,
                gain: 1.,
                target_gain: 1.,
                availability: 1.,
                availability_target: 1.,
                ..Default::default()
            };
            source.samples.write(0, 0, &input);
            e.sources.insert("obj:2".into(), source);
            e.route_source_now("obj:2", 0).unwrap();
            let mut output = vec![0.; frames * 2];
            for block in output.chunks_mut(173 * 2) {
                e.render_into(block, 2);
            }
            output[4_800 * 2..]
                .iter()
                .map(|sample| f64::from(*sample).powi(2))
                .sum::<f64>()
                .sqrt()
        };
        let near = render(None);
        let far = render(Some(4.0));
        let ratio = far / near;
        assert!(
            (ratio - 0.25).abs() < 0.03,
            "per-source plain path omitted distance gain: ratio={ratio}"
        );
    }
    #[test]
    fn per_source_bypass_keeps_compatible_pcm_and_consumes_it_at_the_codec_clock() {
        let mut e = Engine::new(48_000, 2);
        e.set_layout(vbap::LayoutId::Dolby7_1_4).unwrap();
        e.replace_hrtf(hrtf::NativeHrtfSet::synthetic(24, 96, 768).unwrap(), 0.)
            .unwrap();
        e.set_binaural_enabled(false);
        e.set_spatial_enhancement(false).unwrap();
        e.set_output_volume(1., true);
        e.set_master_preamp_db(0.).unwrap();
        e.set_listening_profile(super::Settings {
            diffuse_field_tuning: true,
            per_source_diffuse_field: true,
            ..Default::default()
        })
        .unwrap();
        let frames = 4_800;
        let carried = vec![0.02_f32; frames];
        let mut plain = compatible_pcm::CompatiblePcm::new();
        plain.write(0, 0, &[carried.clone(), carried]);
        e.compatible_pcm = Some(plain);
        e.authored.enabled = true;
        e.output_active = true;
        e.paused = false;
        let mut output = vec![0.; frames * 2];
        for block in output.chunks_mut(173 * 2) {
            e.render_into(block, 2);
        }
        let peak = output.iter().map(|v| v.abs()).fold(0.0_f32, f32::max);
        assert!(
            peak > 0.01,
            "authored bypass replaced compatible PCM with empty plain sum"
        );
        assert!(
            e.compatible_pcm
                .as_ref()
                .is_some_and(|plain| !plain.has_at(0) && !plain.has_at(frames as u64 - 1)),
            "per-source mode skipped compatible PCM consumption"
        );
    }
    fn render_plain(set: &hrtf::NativeHrtfSet, settings: super::Settings) -> Vec<f32> {
        let mut e = Engine::new(48000, 2);
        e.set_layout(vbap::LayoutId::Dolby7_1_4).unwrap();
        e.replace_hrtf(set.clone(), 0.0).unwrap();
        e.set_binaural_enabled(false);
        e.set_spatial_enhancement(false).unwrap();
        e.set_output_volume(1., true);
        e.set_master_preamp_db(0.).unwrap();
        e.output_active = true;
        e.paused = false;
        e.set_listening_profile(settings).unwrap();
        let frames = 48000;
        let input: Vec<f32> = (0..frames)
            .map(|i| {
                let t = std::f32::consts::TAU * i as f32 / 48000.;
                0.002 * ((40. * t).sin() + (1000. * t).sin() + (8000. * t).sin())
            })
            .collect();
        for (id, label) in [("bed:0", "FrontLeft"), ("bed:1", "FrontRight")] {
            let mut source = Source {
                kind: SourceKind::Bed,
                bed_label: Some(label.into()),
                gain: 1.,
                target_gain: 1.,
                availability: 1.,
                availability_target: 1.,
                ..Default::default()
            };
            source.samples.write(0, 0, &input);
            e.sources.insert(id.into(), source);
            e.route_source_now(id, 0).unwrap();
        }
        let mut pcm = vec![0.; frames * 2];
        for block in pcm.chunks_mut(173 * 2) {
            e.render_into(block, 2);
        }
        pcm
    }
    #[test]
    fn per_source_diffuse_field_applies_to_plain_bed_channels() {
        let set = hrtf::NativeHrtfSet::synthetic(24, 96, 768).unwrap();
        let plain_tone = |pcm: &[f32], hz: f64, ear: usize| {
            let (mut re, mut im) = (0., 0.);
            for (i, p) in pcm[12000 * 2..].chunks_exact(2).enumerate() {
                let t = std::f64::consts::TAU * hz * i as f64 / 48000.;
                re += f64::from(p[ear]) * t.cos();
                im += f64::from(p[ear]) * t.sin();
            }
            re.hypot(im)
        };
        let baseline = render_plain(&set, Default::default());
        let global = render_plain(
            &set,
            super::Settings {
                diffuse_field_tuning: true,
                ..Default::default()
            },
        );
        let local = render_plain(
            &set,
            super::Settings {
                diffuse_field_tuning: true,
                per_source_diffuse_field: true,
                ..Default::default()
            },
        );
        let mut saw_direction_contrast = false;
        for (hz, expected_db) in [(40., -2.683), (1000., 0.073), (8000., 1.363)] {
            let db =
                |pcm: &[f32]| 20. * (plain_tone(pcm, hz, 0) / plain_tone(&baseline, hz, 0)).log10();
            let local_db = db(&local);
            let global_db = db(&global);
            let allowance = if hz >= 8000. { 2.2 } else { 0.15 };
            assert!(
                (local_db - expected_db).abs() < allowance,
                "hz={hz} expected={expected_db} local={local_db} global={global_db}"
            );
            assert!(
                (global_db - expected_db).abs() < 0.15,
                "hz={hz} expected={expected_db} global={global_db}"
            );
            if hz >= 8000. {
                assert!((local_db - global_db).abs() <= 2.2);
                saw_direction_contrast |= (local_db - global_db).abs() > 0.005;
            } else {
                assert!((local_db - global_db).abs() < 0.03);
            }
        }
        assert!(saw_direction_contrast, "plain bed gained no DTF contrast");
    }
    #[test]
    fn per_source_mode_hands_off_without_stacking_final_and_source_filters() {
        let mut e = Engine::new(48000, 2);
        e.set_output_profile_bank(output_device::Bank::identity(23))
            .unwrap();
        e.set_listening_profile(super::Settings {
            diffuse_field_tuning: true,
            ..Default::default()
        })
        .unwrap();
        assert_eq!(
            e.diffuse_field.current(),
            output_device::Profile::DiffuseFieldReference
        );
        e.output_active = true;
        e.paused = false;
        e.sample_pos = 4800;

        e.set_listening_profile(super::Settings {
            diffuse_field_tuning: true,
            per_source_diffuse_field: true,
            ..Default::default()
        })
        .unwrap();
        assert_eq!(
            e.diffuse_field.target(),
            output_device::Profile::Reference,
            "enabling per-source mode must fade out the final layer first"
        );
        assert!(!e.per_source_diffuse_field_target);
        for _ in 0..3000 {
            e.diffuse_field.process([0.01, 0.01]);
        }
        assert_eq!(e.diffuse_field.current(), output_device::Profile::Reference);
        e.reconcile_diffuse_field_mode(false).unwrap();
        assert!(e.per_source_diffuse_field_target);
        assert!(
            e.per_source_diffuse_field_ramp_in,
            "a live handoff must fade existing sources into their filters"
        );

        let mut source = Source {
            diffuse_field: output_device::MonoProcessor::default(),
            ..Default::default()
        };
        source.diffuse_field.prepare(48000, true).unwrap();
        source
            .diffuse_field
            .set_direction_curve(Some([1.5, -1.0, 1.0, -1.5]));
        assert_eq!(source.diffuse_field.mix(), 1.0);
        e.sources.insert("bed:0".into(), source);

        e.set_listening_profile(super::Settings {
            diffuse_field_tuning: true,
            ..Default::default()
        })
        .unwrap();
        assert!(!e.per_source_diffuse_field_target);
        assert_eq!(
            e.diffuse_field.target(),
            output_device::Profile::Reference,
            "the final layer must wait until source filters are dry"
        );
        e.sources
            .get_mut("bed:0")
            .unwrap()
            .diffuse_field
            .prepare(48000, false)
            .unwrap();
        for _ in 0..3000 {
            e.sources
                .get_mut("bed:0")
                .unwrap()
                .diffuse_field
                .process(0.01);
        }
        assert_eq!(e.sources["bed:0"].diffuse_field.mix(), 0.0);
        e.reconcile_diffuse_field_mode(false).unwrap();
        assert_eq!(
            e.diffuse_field.target(),
            output_device::Profile::DiffuseFieldReference
        );
        assert_eq!(e.output_device.revisions(), (23, 23));
    }
    #[test]
    fn per_source_mode_cancels_an_in_progress_global_fade_without_double_filtering() {
        let mut e = Engine::new(48_000, 2);
        e.set_listening_profile(super::Settings {
            diffuse_field_tuning: true,
            ..Default::default()
        })
        .unwrap();
        assert_eq!(
            e.diffuse_field.current(),
            output_device::Profile::DiffuseFieldReference
        );
        e.output_active = true;
        e.paused = false;
        e.sample_pos = 4_800;
        e.set_listening_profile(super::Settings {
            diffuse_field_tuning: true,
            per_source_diffuse_field: true,
            ..Default::default()
        })
        .unwrap();
        for i in 0..100 {
            e.diffuse_field.process([(i as f32 * 0.03).sin() * 0.01; 2]);
        }
        assert_eq!(e.diffuse_field.target(), output_device::Profile::Reference);
        e.set_listening_profile(super::Settings {
            diffuse_field_tuning: true,
            ..Default::default()
        })
        .unwrap();
        assert!(!e.per_source_diffuse_field_target);
        assert_eq!(
            e.diffuse_field.target(),
            output_device::Profile::DiffuseFieldReference,
            "cancelling per-source mode must reverse the global fade"
        );
        for _ in 0..3_000 {
            e.diffuse_field.process([0.01, 0.01]);
        }
        assert_eq!(
            e.diffuse_field.current(),
            output_device::Profile::DiffuseFieldReference
        );
    }
    #[test]
    fn disabling_the_parent_fades_active_source_filters_to_dry_without_global_overlap() {
        let mut e = Engine::new(48_000, 2);
        e.set_layout(vbap::LayoutId::Dolby7_1_4).unwrap();
        e.replace_hrtf(hrtf::NativeHrtfSet::synthetic(24, 96, 768).unwrap(), 0.)
            .unwrap();
        e.set_binaural_enabled(false);
        e.set_listening_profile(super::Settings {
            diffuse_field_tuning: true,
            per_source_diffuse_field: true,
            ..Default::default()
        })
        .unwrap();
        let mut source = Source {
            kind: SourceKind::Bed,
            bed_label: Some("FrontLeft".into()),
            ..Default::default()
        };
        source.diffuse_field.prepare(48_000, true).unwrap();
        e.sources.insert("bed:left".into(), source);
        e.output_active = true;
        e.paused = false;
        e.sample_pos = 4_800;

        e.set_listening_profile(super::Settings::default()).unwrap();
        assert!(!e.per_source_diffuse_field_target);
        assert_eq!(
            e.diffuse_field.current(),
            output_device::Profile::Reference,
            "disabling the parent must not activate the final filter while sources are wet"
        );
        assert_eq!(e.diffuse_field.target(), output_device::Profile::Reference);

        let mut output = vec![0.; 2_400 * 2];
        e.render_into(&mut output, 2);
        assert_eq!(e.sources["bed:left"].diffuse_field.mix(), 0.0);
        assert_eq!(e.diffuse_field.current(), output_device::Profile::Reference);
    }
    #[test]
    fn live_per_source_handoff_fades_existing_sources_in_from_dry() {
        let mut e = Engine::new(48_000, 2);
        e.set_layout(vbap::LayoutId::Dolby7_1_4).unwrap();
        e.replace_hrtf(hrtf::NativeHrtfSet::synthetic(24, 96, 768).unwrap(), 0.)
            .unwrap();
        e.set_binaural_enabled(false);
        e.set_spatial_enhancement(false).unwrap();
        e.set_output_volume(1., true);
        e.set_master_preamp_db(0.).unwrap();
        e.set_listening_profile(super::Settings {
            diffuse_field_tuning: true,
            ..Default::default()
        })
        .unwrap();
        e.output_active = true;
        e.paused = false;
        e.sample_pos = 4_800;
        let input: Vec<f32> = (0..8_000)
            .map(|i| (std::f32::consts::TAU * 440. * i as f32 / 48_000.).sin() * 0.001)
            .collect();
        let mut source = Source {
            kind: SourceKind::Bed,
            bed_label: Some("FrontLeft".into()),
            gain: 1.,
            target_gain: 1.,
            availability: 1.,
            availability_target: 1.,
            ..Default::default()
        };
        source.samples.write(4_800, 4_800, &input);
        e.sources.insert("bed:left".into(), source);
        e.route_source_now("bed:left", 0).unwrap();
        e.set_listening_profile(super::Settings {
            diffuse_field_tuning: true,
            per_source_diffuse_field: true,
            ..Default::default()
        })
        .unwrap();
        let mut fade_out = vec![0.; 2_400 * 2];
        e.render_into(&mut fade_out, 2);
        assert_eq!(e.diffuse_field.current(), output_device::Profile::Reference);
        assert_eq!(e.sources["bed:left"].diffuse_field.mix(), 0.0);
        let mut fade_in = vec![0.; convolution::DEFAULT_PARTITION * 2];
        e.render_into(&mut fade_in, 2);
        let mix = e.sources["bed:left"].diffuse_field.mix();
        assert!(
            mix > 0.0 && mix < 1.0,
            "live handoff jumped to the source filter instead of ramping in: {mix}"
        );
    }
    #[test]
    fn suspended_and_removed_sources_release_per_source_filters_during_real_render() {
        let mut e = Engine::new(48_000, 2);
        e.set_layout(vbap::LayoutId::Dolby7_1_4).unwrap();
        e.replace_hrtf(hrtf::NativeHrtfSet::synthetic(24, 96, 768).unwrap(), 0.)
            .unwrap();
        e.set_binaural_enabled(false);
        e.set_spatial_enhancement(false).unwrap();
        e.set_listening_profile(super::Settings {
            diffuse_field_tuning: true,
            per_source_diffuse_field: true,
            ..Default::default()
        })
        .unwrap();
        for (id, suspended, remove_at) in [
            ("suspended", true, None),
            ("removed", false, Some(0)),
            ("active", false, None),
        ] {
            let mut source = Source {
                kind: SourceKind::Bed,
                bed_label: Some("FrontLeft".into()),
                suspended,
                remove_at,
                ..Default::default()
            };
            source.diffuse_field.prepare(48_000, true).unwrap();
            e.sources.insert(id.into(), source);
        }
        e.output_active = true;
        e.paused = false;
        e.sample_pos = 173;
        e.set_listening_profile(super::Settings {
            diffuse_field_tuning: true,
            ..Default::default()
        })
        .unwrap();
        let mut output = vec![0.; 4_800 * 2];
        for block in output.chunks_mut(173 * 2) {
            e.render_into(block, 2);
        }
        assert!(
            e.sources
                .values()
                .all(|source| source.diffuse_field.mix() == 0.0),
            "an inactive source left the per-source fade stuck"
        );
        assert_eq!(
            e.diffuse_field.target(),
            output_device::Profile::DiffuseFieldReference,
            "global diffuse field did not recover after inactive sources released"
        );
    }
}
