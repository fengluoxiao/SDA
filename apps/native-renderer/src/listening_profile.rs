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
    /// Apply conservative, per-ear diffuse-field correction to the active
    /// HRTF/BRIR preparation when that asset has not already been equalized by
    /// its publisher. This never analyses programme audio or caches PCM.
    pub diffuse_field_tuning: bool,
    /// Use a locally estimated diffuse-field correction for each measured HRTF
    /// direction. Fixed bed channels select their documented speaker direction;
    /// moving objects interpolate with the same weights as their HRIR. Requires
    /// `diffuse_field_tuning`; assets with insufficient directions fall back to
    /// the prepared global diffuse-field bank.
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
    pub fn validate(mut self) -> Result<Self, String> {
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
        self.per_source_diffuse_field =
            self.diffuse_field_tuning && self.per_source_diffuse_field;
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
        // Diffuse-field tuning prepares a separate HRTF bank. Updating only
        // that switch must not restart the unrelated tonal-preference fade.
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
        assert!(
            p.set(Settings {
                bass_db: f32::NAN,
                ..Default::default()
            })
            .is_err()
        );
        for key in ["rear", "height", "bassDb", "trebleDb"] {
            let s = format!("{{\"{key}\":99}}");
            assert!(
                serde_json::from_str::<Settings>(&s)
                    .unwrap()
                    .validate()
                    .is_err()
            );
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
        let normalized = enabled.validate().unwrap();
        assert!(normalized.diffuse_field_tuning);
        assert!(normalized.per_source_diffuse_field);
        let legacy_only = Settings {
            diffuse_field_tuning: false,
            per_source_diffuse_field: true,
            ..Default::default()
        };
        assert!(!legacy_only.validate().unwrap().per_source_diffuse_field);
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
    use super::*;
    use crate::hrtf::NativeHrtfSet;
    use crate::{Engine, Source, SourceKind, vbap};
    use std::path::Path;

    fn manifest(relative: &str) -> std::path::PathBuf {
        Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../..")
            .join(relative)
    }

    fn configure_engine(set: NativeHrtfSet, settings: Settings) -> Engine {
        let mut engine = Engine::new(48_000, 2);
        engine.set_layout(vbap::LayoutId::Dolby7_1_4).unwrap();
        engine.replace_hrtf(set, 0.0).unwrap();
        engine.set_spatial_enhancement(false).unwrap();
        engine.set_direct_objects(true).unwrap();
        engine.set_directional_hrtf(true);
        engine.set_output_volume(1.0, true);
        engine.set_master_preamp_db(0.0).unwrap();
        engine.direct_mix = 1.0;
        engine.output_active = true;
        engine.paused = false;
        engine.set_listening_profile(settings).unwrap();
        engine
    }

    fn render_scene(settings: Settings, bed: bool) -> Vec<f32> {
        let mut engine = configure_engine(NativeHrtfSet::synthetic(24, 96, 768).unwrap(), settings);
        let frames = 4096;
        let input: Vec<f32> = (0..frames)
            .map(|i| {
                let t = std::f32::consts::TAU * i as f32 / 48_000.0;
                0.001 * ((220.0 * t).sin() + (1320.0 * t).sin() + (6200.0 * t).sin())
            })
            .collect();
        let mut source = Source {
            kind: if bed {
                SourceKind::Bed
            } else {
                SourceKind::Object
            },
            bed_label: bed.then(|| "FrontLeft".into()),
            object_id: (!bed).then_some(7),
            position: [0.3, 0.7, 0.2],
            gain: 1.0,
            target_gain: 1.0,
            availability: 1.0,
            availability_target: 1.0,
            ..Default::default()
        };
        source.samples.write(0, 0, &input);
        engine.sources.insert("probe".into(), source);
        engine.route_source_now("probe", 0).unwrap();
        let mut pcm = vec![0.0; frames * 2];
        for block in pcm.chunks_mut(173 * 2) {
            engine.render_into(block, 2);
        }
        assert_eq!(engine.peak_guard.diagnostic_gain(), 1.0);
        pcm
    }

    #[test]
    fn diffuse_field_switch_does_not_introduce_a_sample_discontinuity() {
        let mut engine = Engine::new(48_000, 2);
        engine.set_layout(vbap::LayoutId::Dolby7_1_4).unwrap();
        engine
            .replace_hrtf(NativeHrtfSet::synthetic(24, 96, 768).unwrap(), 0.0)
            .unwrap();
        engine.set_spatial_enhancement(false).unwrap();
        engine.set_direct_objects(true).unwrap();
        engine.set_directional_hrtf(true);
        engine.set_output_volume(1.0, true);
        engine.set_master_preamp_db(0.0).unwrap();
        engine.output_active = true;
        engine.paused = false;
        let frames = 16384;
        let input: Vec<f32> = (0..frames)
            .map(|i| (std::f32::consts::TAU * 440.0 * i as f32 / 48_000.0).sin() * 0.1)
            .collect();
        let mut source = Source {
            kind: SourceKind::Bed,
            bed_label: Some("FrontLeft".into()),
            gain: 1.0,
            target_gain: 1.0,
            availability: 1.0,
            availability_target: 1.0,
            ..Default::default()
        };
        source.samples.write(0, 0, &input);
        engine.sources.insert("probe".into(), source);
        engine.route_source_now("probe", 0).unwrap();
        let mut before = vec![0.0; 4096 * 2];
        engine.render_into(&mut before, 2);
        engine
            .set_listening_profile(Settings {
                diffuse_field_tuning: true,
                ..Default::default()
            })
            .unwrap();
        let mut after = vec![0.0; 4096 * 2];
        engine.render_into(&mut after, 2);
        let seam = (0..2)
            .map(|channel| (after[channel] - before[before.len() - 2 + channel]).abs())
            .fold(0.0_f32, f32::max);
        let adjacent = [before.as_slice(), after.as_slice()]
            .into_iter()
            .flat_map(|pcm| pcm.chunks_exact(2))
            .collect::<Vec<_>>()
            .windows(2)
            .flat_map(|frames| {
                (0..2).map(move |channel| (frames[1][channel] - frames[0][channel]).abs())
            })
            .fold(0.0_f32, f32::max);
        assert!(
            seam <= adjacent * 2.0 + 1e-5,
            "switching the diffuse-field bank introduced a discontinuity: seam={seam}, adjacent={adjacent}"
        );
    }

    #[test]
    fn diffuse_field_switch_preserves_direct_and_continuous_object_histories() {
        for (per_source, directional) in [
            (false, false),
            (false, true),
            (true, false),
            (true, true),
        ] {
            let mut engine = configure_engine(
                // Responses longer than one convolution partition leave a real
                // tail in the next block, so a rebuilt zero-state graph cannot
                // accidentally pass this test.
                NativeHrtfSet::synthetic(24, 1200, 1536).unwrap(),
                Default::default(),
            );
            engine.set_directional_hrtf(directional);
            engine.direct_mix = 1.0;
            let mut source = Source {
                kind: SourceKind::Object,
                object_id: Some(7),
                position: [0.3, 0.7, 0.2],
                gain: 1.0,
                target_gain: 1.0,
                availability: 1.0,
                availability_target: 1.0,
                ..Default::default()
            };
            let mut input = vec![0.0; 2 * crate::convolution::DEFAULT_PARTITION];
            input[0] = 0.5;
            source.samples.write(0, 0, &input);
            engine.sources.insert("probe".into(), source);
            engine.route_source_now("probe", 0).unwrap();

            let mut before = vec![0.0; 2 * crate::convolution::DEFAULT_PARTITION];
            engine.render_into(&mut before, 2);
            let initial_output: f64 = if directional {
                engine.sources["probe"]
                    .continuous
                    .as_ref()
                    .unwrap()
                    .frames
                    .iter()
                    .map(|frame| {
                        f64::from(frame.output[0]).powi(2) + f64::from(frame.output[1]).powi(2)
                    })
                    .sum()
            } else {
                engine.sources["probe"]
                    .direct
                    .as_ref()
                    .unwrap()
                    .left
                    .iter()
                    .zip(&engine.sources["probe"].direct.as_ref().unwrap().right)
                    .map(|(left, right)| f64::from(*left).powi(2) + f64::from(*right).powi(2))
                    .sum()
            };
            assert!(
                initial_output > 1e-10,
                "the {directional} object fixture did not produce an excitation: {initial_output}"
            );
            let mix_before = engine.direct_mix;
            let continuous_before = engine.sources["probe"].continuous_mix;
            if directional {
                assert!(engine.sources["probe"].continuous.is_some());
                assert!(engine.sources["probe"].direct.is_none());
            } else {
                assert!(engine.sources["probe"].direct.is_some());
                assert!(engine.sources["probe"].continuous.is_none());
            }

            engine
                .set_listening_profile(Settings {
                    diffuse_field_tuning: true,
                    per_source_diffuse_field: per_source,
                    ..Default::default()
                })
                .unwrap();
            let active = engine.active_hrtf_set.as_ref().unwrap();
            assert!(active.diffuse_field_enabled());
            assert_eq!(active.per_source_diffuse_field_enabled(), per_source);
            assert_eq!(engine.direct_mix, mix_before);
            assert_eq!(engine.sources["probe"].continuous_mix, continuous_before);
            if directional {
                assert!(
                    engine.sources["probe"].continuous.is_some(),
                    "diffuse-field switch discarded the continuous object convolver"
                );
            } else {
                assert!(
                    engine.sources["probe"].direct.is_some(),
                    "diffuse-field switch discarded the direct object convolver"
                );
            }

            // Direct/continuous outputs are consumed by the following engine
            // block, and the headphone FIR adds one more partition of output
            // latency. The third block after the switch carries the preserved
            // convolution tail; a rebuilt zero-state graph leaves it silent.
            let mut after = vec![vec![0.0; 2 * crate::convolution::DEFAULT_PARTITION]; 3];
            for block in &mut after {
                engine.render_into(block, 2);
            }
            let tail_energy: f64 = after[2]
                .iter()
                .map(|sample| f64::from(*sample).powi(2))
                .sum();
            assert!(
                tail_energy > 1e-10,
                "diffuse-field switch reset the per_source={per_source}, directional={directional} object convolution tail: {tail_energy}"
            );
        }
    }

    #[test]
    fn diffuse_field_switch_selects_prepared_hrtf_bank_atomically() {
        let mut engine = Engine::new(48_000, 2);
        engine.set_layout(vbap::LayoutId::Dolby7_1_4).unwrap();
        engine
            .replace_hrtf(NativeHrtfSet::synthetic(24, 96, 768).unwrap(), 0.0)
            .unwrap();
        let raw_id = engine.active_hrtf_set.as_ref().unwrap().preparation_id();
        assert!(
            !engine
                .active_hrtf_set
                .as_ref()
                .unwrap()
                .diffuse_field_enabled()
        );
        let mut source = Source {
            kind: SourceKind::Object,
            object_id: Some(7),
            position: [0.3, 0.7, 0.2],
            gain: 1.0,
            target_gain: 1.0,
            availability: 1.0,
            availability_target: 1.0,
            ..Default::default()
        };
        source.samples.write(0, 0, &[0.125; 4096]);
        engine.sources.insert("probe".into(), source);
        engine.route_source_now("probe", 0).unwrap();

        engine
            .set_listening_profile(Settings {
                diffuse_field_tuning: true,
                ..Default::default()
            })
            .unwrap();
        let prepared_id = engine.active_hrtf_set.as_ref().unwrap().preparation_id();
        assert!(
            engine
                .active_hrtf_set
                .as_ref()
                .unwrap()
                .diffuse_field_enabled()
        );
        assert_ne!(prepared_id, raw_id);
        assert_eq!(
            engine
                .active_hrtf_set
                .as_ref()
                .unwrap()
                .diffuse_field_provenance(),
            crate::diffuse_field::Provenance::NotEqualized
        );
        assert_eq!(engine.sources.len(), 1);
        assert!(engine.sources["probe"].samples.has_at(0));
        assert!(
            engine.sources["probe"].samples.has_at(4095),
            "switching the HRTF bank must retain queued PCM"
        );

        engine
            .set_listening_profile(Settings {
                diffuse_field_tuning: true,
                ..Default::default()
            })
            .unwrap();
        assert_eq!(
            engine.active_hrtf_set.as_ref().unwrap().preparation_id(),
            prepared_id,
            "repeating the same preference restarted HRTF preparation"
        );

        engine.set_listening_profile(Default::default()).unwrap();
        assert!(
            !engine
                .active_hrtf_set
                .as_ref()
                .unwrap()
                .diffuse_field_enabled()
        );
        assert_ne!(
            engine.active_hrtf_set.as_ref().unwrap().preparation_id(),
            prepared_id
        );
    }

    #[test]
    fn unavailable_diffuse_field_bank_rejects_switch_without_changing_preferences_or_graph() {
        let mut engine = Engine::new(48_000, 2);
        engine.set_layout(vbap::LayoutId::Dolby7_1_4).unwrap();
        let mut set = NativeHrtfSet::synthetic(24, 96, 768).unwrap();
        set.remove_diffuse_field_bank_for_test();
        engine.replace_hrtf(set, 0.0).unwrap();
        let preparation_id = engine.active_hrtf_set.as_ref().unwrap().preparation_id();
        let before = engine.listening.settings();
        assert!(!engine.hrtf_diffuse_field_enabled());

        let error = engine
            .set_listening_profile(Settings {
                diffuse_field_tuning: true,
                ..Default::default()
            })
            .unwrap_err();
        assert!(error.contains("diffuse-field"), "{error}");
        assert_eq!(engine.listening.settings(), before);
        assert!(!engine.hrtf_diffuse_field_enabled());
        assert_eq!(
            engine.active_hrtf_set.as_ref().unwrap().preparation_id(),
            preparation_id,
            "a rejected switch must not publish a new HRTF preparation"
        );
    }

    #[test]
    fn listening_preference_is_applied_when_a_new_hrtf_set_is_loaded() {
        let mut engine = Engine::new(48_000, 2);
        engine.set_layout(vbap::LayoutId::Dolby7_1_4).unwrap();
        engine
            .set_listening_profile(Settings {
                diffuse_field_tuning: true,
                ..Default::default()
            })
            .unwrap();
        engine
            .replace_hrtf(NativeHrtfSet::synthetic(24, 96, 768).unwrap(), 0.0)
            .unwrap();
        assert!(
            engine
                .active_hrtf_set
                .as_ref()
                .unwrap()
                .diffuse_field_enabled()
        );
    }

    #[test]
    fn publisher_equalized_sadie_bank_is_not_processed_a_second_time() {
        let set = NativeHrtfSet::load_calibrated(&manifest(
            "apps/mobile/assets/hrtf-mobile-direct/hrtf-set.json",
        ))
        .unwrap();
        let mut engine = Engine::new(48_000, 2);
        engine.set_layout(vbap::LayoutId::Dolby7_1_4).unwrap();
        engine.replace_hrtf(set, 0.0).unwrap();
        let raw_id = engine.active_hrtf_set.as_ref().unwrap().preparation_id();
        engine
            .set_listening_profile(Settings {
                diffuse_field_tuning: true,
                ..Default::default()
            })
            .unwrap();
        let set = engine.active_hrtf_set.as_ref().unwrap();
        assert!(set.diffuse_field_enabled());
        assert_eq!(
            set.diffuse_field_provenance(),
            crate::diffuse_field::Provenance::PublisherEqualized
        );
        assert!(set.diffuse_field_filter().is_none());
        assert_eq!(set.preparation_id(), raw_id);
    }

    #[test]
    fn engine_render_uses_direction_local_diffuse_field_for_objects_and_beds() {
        let off = render_scene(Default::default(), false);
        let global = render_scene(
            Settings {
                diffuse_field_tuning: true,
                ..Default::default()
            },
            false,
        );
        let per_source = render_scene(
            Settings {
                diffuse_field_tuning: true,
                per_source_diffuse_field: true,
                ..Default::default()
            },
            false,
        );
        assert!(off
            .iter()
            .chain(&global)
            .chain(&per_source)
            .all(|sample| sample.is_finite()));
        assert!(global.iter().zip(&off).any(|(a, b)| (*a - b).abs() > 1e-7));
        assert!(per_source
            .iter()
            .zip(&global)
            .any(|(a, b)| (*a - b).abs() > 1e-7));

        let bed_off = render_scene(Default::default(), true);
        let bed_global = render_scene(
            Settings {
                diffuse_field_tuning: true,
                ..Default::default()
            },
            true,
        );
        let bed_per_source = render_scene(
            Settings {
                diffuse_field_tuning: true,
                per_source_diffuse_field: true,
                ..Default::default()
            },
            true,
        );
        assert!(
            bed_global
                .iter()
                .zip(&bed_off)
                .any(|(a, b)| (*a - *b).abs() > 1e-7)
        );
        assert!(
            bed_per_source
                .iter()
                .zip(&bed_global)
                .any(|(a, b)| (*a - b).abs() > 1e-7)
        );
    }
}
