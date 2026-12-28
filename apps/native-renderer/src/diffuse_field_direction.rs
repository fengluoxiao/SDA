//! Direction-aware diffuse-field contrast derived from the active HRTF bank.
//!
//! The fixed HE 1 reference layer equalises the common binaural response. It
//! cannot widen the stage or separate front from rear because one stereo
//! transfer is applied to every direction. This module measures the bank's
//! diffuse-field band power from all measured directions, compares each
//! direction with that average, and exposes a bounded, common-ear contrast
//! curve. Applying the same curve before both ears keeps the measured ITD and
//! ILD intact while giving pinna-region direction cues a small, reversible
//! emphasis.

use crate::hrtf::StereoIr;
use rustfft::{num_complex::Complex, FftPlanner};
use std::f64::consts::PI;

pub(crate) const BAND_HZ: [f64; 4] = [3_150.0, 4_500.0, 6_300.0, 9_500.0];
pub(crate) const BAND_Q: [f64; 4] = [3.5, 4.0, 4.2, 4.5];
pub(crate) const CONTRAST: f64 = 0.35;
pub(crate) const MAX_GAIN_DB: f64 = 2.0;
const BAND_EDGE_OCTAVES: f64 = 1.0 / 6.0;
const INTERPOLATION_EPSILON: f64 = 1e-6;

#[derive(Clone, Debug)]
pub struct Model {
    directions: Vec<[f64; 3]>,
    weights: Vec<f64>,
    curves: Vec<[f32; 4]>,
}

impl Model {
    pub(crate) fn prepare(bank: &[StereoIr], sample_rate: u32) -> Result<Self, String> {
        if bank.is_empty() || sample_rate == 0 {
            return Err("diffuse-field model requires a non-empty HRTF bank".into());
        }
        let directions: Vec<_> = bank
            .iter()
            .map(|ir| unit(ir.azimuth, ir.elevation))
            .collect();
        let weights = spherical_weights(&directions);
        let max_len = bank.iter().map(|ir| ir.dry.len() / 2).max().unwrap_or(0);
        if max_len == 0
            || bank
                .iter()
                .any(|ir| ir.dry.len() < 2 || ir.dry.len() % 2 != 0)
        {
            return Err("diffuse-field model requires valid packed HRTF pairs".into());
        }
        let fft_len = (max_len * 2).next_power_of_two().max(2048);
        let mut planner = FftPlanner::<f64>::new();
        let forward = planner.plan_fft_forward(fft_len);
        let bins = fft_len / 2 + 1;
        let ranges: [(usize, usize); 4] = std::array::from_fn(|band| {
            let low = BAND_HZ[band] * 2.0_f64.powf(-BAND_EDGE_OCTAVES);
            let high = BAND_HZ[band] * 2.0_f64.powf(BAND_EDGE_OCTAVES);
            let first = ((low * fft_len as f64 / f64::from(sample_rate)).ceil() as usize)
                .clamp(1, bins - 1);
            let last = ((high * fft_len as f64 / f64::from(sample_rate)).floor() as usize)
                .clamp(first, bins - 1);
            (first, last + 1)
        });
        let mut left = vec![Complex::new(0.0, 0.0); fft_len];
        let mut right = vec![Complex::new(0.0, 0.0); fft_len];
        let mut power = vec![0.0_f64; bins];
        let mut band_power = vec![[0.0_f64; 4]; bank.len()];
        let mut hdf = vec![0.0; bins];
        for (index, ir) in bank.iter().enumerate() {
            left.fill(Complex::new(0.0, 0.0));
            right.fill(Complex::new(0.0, 0.0));
            let samples = ir.dry.len() / 2;
            for (i, (&l, &r)) in ir.dry[..samples].iter().zip(&ir.dry[samples..]).enumerate() {
                left[i] = Complex::new(f64::from(l), 0.0);
                right[i] = Complex::new(f64::from(r), 0.0);
            }
            forward.process(&mut left);
            forward.process(&mut right);
            for bin in 0..bins {
                let value = 0.5 * (left[bin].norm_sqr() + right[bin].norm_sqr());
                power[bin] = value;
                hdf[bin] += weights[index] * value;
            }
            for (band, &(first, end)) in ranges.iter().enumerate() {
                band_power[index][band] = power[first..end].iter().sum();
            }
        }
        // HDF power is the solid-angle weighted mean over all measured
        // directions. Keeping left and right together preserves the bank's
        // interaural level relation.
        let diffuse_band_power: [f64; 4] = std::array::from_fn(|band| {
            let (first, end) = ranges[band];
            hdf[first..end].iter().sum()
        });
        let mut raw = vec![[0.0_f64; 4]; bank.len()];
        for (curve, power) in raw.iter_mut().zip(&band_power) {
            for band in 0..4 {
                let diffuse = diffuse_band_power[band];
                curve[band] = if power[band] > 1e-30 && diffuse > 1e-30 {
                    10.0 * (power[band] / diffuse).log10()
                } else {
                    0.0
                };
            }
        }

        // Contrast is relative to the diffuse-field mean. Project each band
        // back onto the bounded, zero-mean set after limiting outliers. A
        // plain clamp would introduce a common gain/timbre shift and make
        // every direction louder or duller together.
        for band in 0..BAND_HZ.len() {
            let mean = raw
                .iter()
                .zip(&weights)
                .map(|(curve, weight)| curve[band] * weight)
                .sum::<f64>();
            let desired: Vec<f64> = raw
                .iter()
                .map(|curve| (curve[band] - mean) * CONTRAST)
                .collect();
            let range = desired
                .iter()
                .map(|value| value.abs())
                .fold(0.0_f64, f64::max)
                + MAX_GAIN_DB;
            let mut low = -range;
            let mut high = range;
            for _ in 0..64 {
                let shift = 0.5 * (low + high);
                let shifted_mean = desired
                    .iter()
                    .zip(&weights)
                    .map(|(value, weight)| {
                        (value - shift).clamp(-MAX_GAIN_DB, MAX_GAIN_DB) * weight
                    })
                    .sum::<f64>();
                if shifted_mean > 0.0 {
                    low = shift;
                } else {
                    high = shift;
                }
            }
            let shift = 0.5 * (low + high);
            let bounded: Vec<f64> = desired
                .iter()
                .map(|value| (value - shift).clamp(-MAX_GAIN_DB, MAX_GAIN_DB))
                .collect();
            let residual = bounded
                .iter()
                .zip(&weights)
                .map(|(value, weight)| value * weight)
                .sum::<f64>();
            for (curve, value) in raw.iter_mut().zip(bounded) {
                curve[band] = value - residual;
            }
        }
        let curves = raw
            .into_iter()
            .map(|curve| curve.map(|v| v as f32))
            .collect();
        Ok(Self {
            directions,
            weights,
            curves,
        })
    }

    pub(crate) fn curve(&self, azimuth: f64, elevation: f64) -> [f32; 4] {
        if self.directions.is_empty() || !azimuth.is_finite() || !elevation.is_finite() {
            return [0.0; 4];
        }
        self.curve_for_unit(unit(azimuth, elevation))
    }

    fn curve_for_unit(&self, target: [f64; 3]) -> [f32; 4] {
        if self.directions.is_empty() {
            return [0.0; 4];
        }
        let mut nearest = 0usize;
        let mut nearest_dot = -2.0;
        for (index, direction) in self.directions.iter().enumerate() {
            let dot = dot(*direction, target);
            if dot > nearest_dot {
                nearest = index;
                nearest_dot = dot;
            }
        }
        if nearest_dot >= 1.0 - 1e-12 {
            return self.curves[nearest];
        }
        let mut sum = [0.0_f64; 4];
        let mut total = 0.0_f64;
        for ((direction, curve), direction_weight) in
            self.directions.iter().zip(&self.curves).zip(&self.weights)
        {
            let distance2 = (2.0 - 2.0 * dot(*direction, target)).max(0.0);
            let weight = direction_weight / (distance2 + INTERPOLATION_EPSILON).powi(2);
            total += weight;
            for band in 0..4 {
                sum[band] += weight * f64::from(curve[band]);
            }
        }
        if total <= 0.0 {
            return [0.0; 4];
        }
        std::array::from_fn(|band| (sum[band] / total).clamp(-MAX_GAIN_DB, MAX_GAIN_DB) as f32)
    }

    pub(crate) fn curve_for_direction(
        &self,
        direction: [f32; 3],
        confidence: f32,
    ) -> Option<[f32; 4]> {
        if !direction.iter().all(|value| value.is_finite()) {
            return None;
        }
        let length = direction
            .iter()
            .map(|value| f64::from(*value).powi(2))
            .sum::<f64>()
            .sqrt();
        let target = if length > 1e-10 {
            direction.map(|value| f64::from(value) / length)
        } else {
            [0.0, 1.0, 0.0]
        };
        let confidence = if confidence.is_finite() {
            confidence.clamp(0.0, 1.0)
        } else {
            0.0
        };
        Some(self.curve_for_unit(target).map(|value| value * confidence))
    }

    pub(crate) fn curve_for_position(
        &self,
        position: [f32; 3],
        head: Option<[f32; 4]>,
        confidence: f32,
    ) -> Option<[f32; 4]> {
        if !position.iter().all(|v| v.is_finite()) {
            return None;
        }
        let relative = crate::spatial::head_relative_adm(position, head);
        self.curve_for_direction(relative, confidence)
    }
}

fn unit(azimuth: f64, elevation: f64) -> [f64; 3] {
    let (az, el) = (azimuth.to_radians(), elevation.to_radians());
    [-az.sin() * el.cos(), az.cos() * el.cos(), el.sin()]
}

fn dot(a: [f64; 3], b: [f64; 3]) -> f64 {
    a[0] * b[0] + a[1] * b[1] + a[2] * b[2]
}

/// Deterministic Fibonacci integration of the sphere. Assigning each sample
/// to its nearest measured direction gives Voronoi-like solid-angle weights
/// for irregular personal grids instead of treating clustered directions as
/// equally important.
fn spherical_weights(directions: &[[f64; 3]]) -> Vec<f64> {
    if directions.is_empty() {
        return Vec::new();
    }
    if directions.len() == 1 {
        return vec![1.0];
    }
    let samples = directions.len().saturating_mul(16).clamp(16_384, 65_536);
    let golden = PI * (3.0 - 5.0_f64.sqrt());
    let mut weights = vec![0.0; directions.len()];
    for i in 0..samples {
        let z = 1.0 - 2.0 * (i as f64 + 0.5) / samples as f64;
        let radius = (1.0 - z * z).max(0.0).sqrt();
        let theta = golden * i as f64;
        let sample = [radius * theta.cos(), radius * theta.sin(), z];
        let mut best = 0usize;
        let mut best_dot = -2.0;
        for (index, direction) in directions.iter().enumerate() {
            let value = dot(sample, *direction);
            if value > best_dot {
                best = index;
                best_dot = value;
            }
        }
        weights[best] += 1.0;
    }
    // Every measured direction owns at least its centre sample. A deterministic
    // integration lattice can otherwise miss a tiny Voronoi cell in a large
    // personal grid and silently give that direction zero diffuse-field weight.
    for weight in &mut weights {
        *weight += 1.0;
    }
    let total: f64 = weights.iter().sum();
    for weight in &mut weights {
        *weight /= total;
    }
    weights
}

#[derive(Clone, Copy, Debug, Default)]
struct Stage {
    b0: f32,
    b2: f32,
    a1: f32,
    a2: f32,
    x1: f32,
    x2: f32,
    y1: f32,
    y2: f32,
}

impl Stage {
    fn new(rate: u32, frequency: f64, q: f64) -> Self {
        let w0 = 2.0 * PI * frequency / f64::from(rate.max(1));
        let alpha = w0.sin() / (2.0 * q);
        let a0 = 1.0 + alpha;
        Self {
            b0: (alpha / a0) as f32,
            b2: (-alpha / a0) as f32,
            a1: (-2.0 * w0.cos() / a0) as f32,
            a2: ((1.0 - alpha) / a0) as f32,
            x1: 0.0,
            x2: 0.0,
            y1: 0.0,
            y2: 0.0,
        }
    }

    fn process(&mut self, input: f32, gain: f32) -> f32 {
        let band = self.b0 * input + self.b2 * self.x2 - self.a1 * self.y1 - self.a2 * self.y2;
        self.x2 = self.x1;
        self.x1 = input;
        self.y2 = self.y1;
        self.y1 = band;
        input + gain * band
    }

    fn reset(&mut self) {
        self.x1 = 0.0;
        self.x2 = 0.0;
        self.y1 = 0.0;
        self.y2 = 0.0;
    }
}

/// Four zipper-free peaking stages for one source. The centre frequencies
/// and Q values are fixed; only the bounded gain state changes with direction.
pub(crate) struct Processor {
    rate: u32,
    stages: [Stage; 4],
    target: [f32; 4],
    current: [f32; 4],
    mix: f32,
    active: bool,
    smoothing: f32,
    mix_step: f32,
}

impl Default for Processor {
    fn default() -> Self {
        Self {
            rate: 0,
            stages: [Stage::default(); 4],
            target: [0.0; 4],
            current: [0.0; 4],
            mix: 0.0,
            active: false,
            smoothing: 0.0,
            mix_step: 0.0,
        }
    }
}

impl Processor {
    pub(crate) fn prepare(&mut self, rate: u32) -> Result<(), String> {
        if rate == 0
            || BAND_HZ
                .iter()
                .any(|frequency| *frequency >= f64::from(rate) * 0.5)
        {
            return Err("diffuse-field direction requires a supported sample rate".into());
        }
        if self.rate != rate {
            self.rate = rate;
            for band in 0..4 {
                self.stages[band] = Stage::new(rate, BAND_HZ[band], BAND_Q[band]);
            }
            self.target = [0.0; 4];
            self.current = [0.0; 4];
            self.mix = 0.0;
            self.active = false;
            self.smoothing = (1.0 - (-1.0 / (f64::from(rate) * 0.05)).exp()) as f32;
            self.mix_step = 1.0 / (rate as f32 * 0.05);
        }
        Ok(())
    }

    pub(crate) fn set_curve(&mut self, curve: Option<[f32; 4]>) {
        if let Some(curve) = curve {
            if !self.active && self.mix == 0.0 {
                for stage in &mut self.stages {
                    stage.reset();
                }
            }
            for band in 0..4 {
                let db = f64::from(curve[band].clamp(-MAX_GAIN_DB as f32, MAX_GAIN_DB as f32));
                self.target[band] = (10.0_f64.powf(db / 20.0) - 1.0) as f32;
            }
            self.active = true;
        } else {
            self.target = [0.0; 4];
            self.active = false;
        }
    }

    pub(crate) fn is_idle(&self) -> bool {
        !self.active && self.mix == 0.0
    }

    pub(crate) fn mix(&self) -> f32 {
        self.mix
    }

    #[cfg(test)]
    pub(crate) fn target_db(&self) -> Option<[f32; 4]> {
        self.active.then(|| {
            self.target
                .map(|gain| (20.0 * f64::from(1.0 + gain).log10()) as f32)
        })
    }

    pub(crate) fn process(&mut self, input: f32) -> f32 {
        if self.rate == 0 || self.is_idle() {
            return input;
        }
        if self.active {
            self.mix = (self.mix + self.mix_step).min(1.0);
        } else {
            self.mix = (self.mix - self.mix_step).max(0.0);
        }
        if self.mix == 0.0 {
            self.current = [0.0; 4];
            for stage in &mut self.stages {
                stage.reset();
            }
            return input;
        }
        let mut wet = input;
        for band in 0..4 {
            if self.active {
                self.current[band] += (self.target[band] - self.current[band]) * self.smoothing;
            }
            wet = self.stages[band].process(wet, self.current[band]);
        }
        input + (wet - input) * self.mix
    }

    pub(crate) fn reset_history(&mut self) {
        for stage in &mut self.stages {
            stage.reset();
        }
    }

    pub(crate) fn disable_immediately(&mut self) {
        self.active = false;
        self.target = [0.0; 4];
        self.current = [0.0; 4];
        self.mix = 0.0;
        self.reset_history();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn bank() -> Vec<StereoIr> {
        let mut bank = Vec::new();
        for elevation in [-45.0, 0.0, 45.0] {
            for azimuth in (-180..180).step_by(30) {
                let mut dry = vec![0.0; 1024];
                let n = 256;
                let az = f64::from(azimuth).to_radians();
                let delay = if az >= 0.0 { 16 } else { 8 };
                let direction_gain = 0.5 + 0.5 * az.cos();
                for i in 0..n {
                    let envelope = (-3.0 * i as f64 / n as f64).exp();
                    let carrier = (2.0 * PI * 7_000.0 * i as f64 / 48_000.0).sin();
                    let value = (direction_gain * envelope * carrier) as f32;
                    if i + delay < n {
                        dry[i + delay] = value;
                    }
                    if i + delay + 4 < n {
                        dry[512 + i + delay + 4] = value * 0.6;
                    }
                }
                bank.push(StereoIr {
                    azimuth: f64::from(azimuth),
                    elevation,
                    dry,
                    wet: Vec::new(),
                });
            }
        }
        bank
    }

    #[test]
    fn model_is_bounded_zero_mean_and_direction_dependent() {
        let bank = bank();
        let model = Model::prepare(&bank, 48_000).unwrap();
        let front = model.curve(0.0, 0.0);
        let side = model.curve(90.0, 0.0);
        let rear = model.curve(180.0, 0.0);
        for curve in [front, side, rear] {
            assert!(curve.iter().all(|value| value.is_finite()));
            assert!(curve
                .iter()
                .all(|value| value.abs() <= MAX_GAIN_DB as f32 + 1e-6));
        }
        assert_ne!(front, rear);
        assert!(front.iter().chain(&side).any(|value| value.abs() > 0.01));
        for band in 0..4 {
            let mean = model
                .curves
                .iter()
                .zip(&model.weights)
                .map(|(curve, weight)| f64::from(curve[band]) * weight)
                .sum::<f64>();
            assert!(mean.abs() < 1e-5, "band {band} has common mean {mean} dB");
        }
    }

    #[test]
    fn large_personal_grid_weights_every_direction() {
        let count = 2048usize;
        let golden = PI * (3.0 - 5.0_f64.sqrt());
        let directions: Vec<_> = (0..count)
            .map(|index| {
                let z = 1.0 - 2.0 * (index as f64 + 0.5) / count as f64;
                let radius = (1.0 - z * z).sqrt();
                let theta = golden * index as f64;
                [radius * theta.cos(), radius * theta.sin(), z]
            })
            .collect();
        let weights = spherical_weights(&directions);
        assert_eq!(weights.len(), count);
        assert!(weights.iter().all(|weight| *weight > 0.0));
        assert!((weights.iter().sum::<f64>() - 1.0).abs() < 1e-12);
        let mean = 1.0 / count as f64;
        let minimum = weights.iter().copied().fold(f64::INFINITY, f64::min);
        let maximum = weights.iter().copied().fold(0.0_f64, f64::max);
        assert!(
            minimum > 0.5 * mean && maximum < 1.5 * mean,
            "equal-area 2048-point grid weights drifted: min={minimum} mean={mean} max={maximum}"
        );
    }

    #[test]
    fn model_prepare_accepts_the_largest_supported_personal_hrtf() {
        let mut dry = vec![0.0_f32; 32_768];
        dry[0] = 1.0;
        let model = Model::prepare(
            &[StereoIr {
                azimuth: 0.0,
                elevation: 0.0,
                dry,
                wet: Vec::new(),
            }],
            48_000,
        )
        .unwrap();
        assert_eq!(model.curve(0.0, 0.0), [0.0; 4]);
    }

    #[test]
    fn interpolation_is_continuous_across_azimuth_wrap() {
        let model = Model::prepare(&bank(), 48_000).unwrap();
        let a = model.curve(179.999, 0.0);
        let b = model.curve(-179.999, 0.0);
        for band in 0..4 {
            assert!((a[band] - b[band]).abs() < 0.01);
        }
    }

    #[test]
    fn bundled_hrtf_bank_has_bounded_front_side_and_rear_direction_contrast() {
        let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../assets/hrtf/apple-hrtfhq-v1/hrtf-dense/hrtf-set.json");
        let set = crate::hrtf::NativeHrtfSet::load_calibrated(&path).unwrap();
        let model = set.prepare_diffuse_field_model_for_test().unwrap();
        let front = model.curve(0.0, 0.0);
        let side = model.curve(90.0, 0.0);
        let rear = model.curve(180.0, 0.0);
        for curve in [front, side, rear] {
            assert!(curve
                .iter()
                .all(|value| value.is_finite() && value.abs() <= MAX_GAIN_DB as f32 + 1e-6));
        }
        let spread = |a: [f32; 4], b: [f32; 4]| {
            a.iter()
                .zip(&b)
                .map(|(a, b)| (a - b).abs())
                .fold(0.0_f32, f32::max)
        };
        assert!(spread(front, side) > 0.5);
        assert!(spread(front, rear) > 0.5);
        assert!(spread(side, rear) > 0.5);
    }

    #[test]
    fn peaking_processor_reaches_the_requested_band_gain_and_preserves_dc() {
        let mut processor = Processor::default();
        processor.prepare(48_000).unwrap();
        processor.set_curve(Some([1.5, 0.0, 0.0, 0.0]));
        processor.mix = 1.0;
        processor.current = processor.target;
        for stage in &mut processor.stages {
            stage.reset();
        }
        let mut impulse = vec![0.0; 8192];
        impulse[0] = 1.0;
        for sample in &mut impulse {
            *sample = processor.process(*sample);
        }
        let n = impulse.len();
        let bin = (BAND_HZ[0] / 48_000.0 * n as f64).round() as usize;
        let response = impulse
            .iter()
            .enumerate()
            .map(|(i, value)| {
                let phase = -2.0 * PI * bin as f64 * i as f64 / n as f64;
                Complex::new(*value * phase.cos() as f32, *value * phase.sin() as f32)
            })
            .sum::<Complex<f32>>();
        let gain_db = 20.0 * f64::from(response.norm()).log10();
        assert!((gain_db - 1.5).abs() < 0.15, "measured {gain_db} dB");

        let mut processor = Processor::default();
        processor.prepare(48_000).unwrap();
        processor.set_curve(Some([1.5, 0.0, 0.0, 0.0]));
        processor.mix = 1.0;
        processor.current = processor.target;
        for stage in &mut processor.stages {
            stage.reset();
        }
        let mut last = 0.0;
        for _ in 0..24_000 {
            last = processor.process(0.25);
        }
        assert!((last - 0.25).abs() < 1e-5, "DC changed to {last}");
    }

    #[test]
    fn disabled_processor_is_sample_exact_identity() {
        let mut processor = Processor::default();
        processor.prepare(48_000).unwrap();
        for value in [-1.0, -0.25, 0.0, 0.125, 1.0] {
            assert_eq!(processor.process(value), value);
        }
    }

    #[test]
    fn identical_common_curves_preserve_interaural_level_and_delay() {
        let mut left = Processor::default();
        let mut right = Processor::default();
        left.prepare(48_000).unwrap();
        right.prepare(48_000).unwrap();
        let curve = Some([1.75, -1.25, 1.5, -1.0]);
        left.set_curve(curve);
        right.set_curve(curve);
        left.mix = 1.0;
        right.mix = 1.0;

        let delay = 11usize;
        let level = 0.35f32;
        let mut left_output = Vec::new();
        let mut right_output = Vec::new();
        for index in 0..2048 {
            let input = if index == 31 { 1.0 } else { 0.0 };
            left_output.push(left.process(input));
            let right_input = if index == delay + 31 { level } else { 0.0 };
            right_output.push(right.process(right_input));
        }
        for index in delay..left_output.len() {
            let expected = left_output[index - delay] * level;
            assert!(
                (right_output[index] - expected).abs() < 1e-4,
                "sample {index}: right={} expected={expected}",
                right_output[index]
            );
        }
    }

    #[test]
    fn position_curve_follows_head_yaw_and_source_spread() {
        let model = Model::prepare(&bank(), 48_000).unwrap();
        let front = model.curve(0.0, 0.0);
        let rear = model.curve(180.0, 0.0);
        let turned = model
            .curve_for_position([0.0, 1.0, 0.0], Some([0.0, 0.0, 1.0, 0.0]), 1.0)
            .unwrap();
        for band in 0..4 {
            assert!((turned[band] - rear[band]).abs() < 1e-5);
        }
        let diffused = model
            .curve_for_position([0.0, 1.0, 0.0], None, 0.25)
            .unwrap();
        for band in 0..4 {
            assert!((diffused[band] - front[band] * 0.25).abs() < 1e-5);
        }
    }

    #[test]
    fn disabling_fades_to_sample_exact_idle_in_fifty_milliseconds() {
        let mut processor = Processor::default();
        processor.prepare(48_000).unwrap();
        processor.set_curve(Some([2.0, -2.0, 2.0, -2.0]));
        processor.mix = 1.0;
        processor.current = processor.target;
        for i in 0..512 {
            processor.process((i as f32 * 0.031).sin() * 0.25);
        }
        processor.set_curve(None);
        for i in 0..2_400 {
            let output = processor.process((i as f32 * 0.017).sin() * 0.25);
            assert!(output.is_finite());
        }
        assert!(processor.is_idle());
        assert_eq!(processor.process(0.375), 0.375);
    }

    #[test]
    fn horizontal_only_objects_use_the_horizontal_dtf_direction() {
        let set = crate::hrtf::NativeHrtfSet::synthetic(24, 96, 768).unwrap();
        let model = set.prepare_diffuse_field_model_for_test().unwrap();
        let solver = crate::vbap::VbapSolver::with_layout(crate::vbap::LayoutId::Dolby7_1_4);
        let mut horizontal = crate::Source {
            kind: crate::SourceKind::Object,
            position: [0.3, 1.0, 2.0],
            horizontal_only: true,
            ..Default::default()
        };
        crate::Engine::set_source_diffuse_field_curve(
            &mut horizontal,
            Some(model.as_ref()),
            &solver,
            None,
        );
        let mut flat = crate::Source {
            kind: crate::SourceKind::Object,
            position: [0.3, 1.0, 0.0],
            ..Default::default()
        };
        crate::Engine::set_source_diffuse_field_curve(
            &mut flat,
            Some(model.as_ref()),
            &solver,
            None,
        );
        let mut elevated = crate::Source {
            kind: crate::SourceKind::Object,
            position: [0.3, 1.0, 2.0],
            ..Default::default()
        };
        crate::Engine::set_source_diffuse_field_curve(
            &mut elevated,
            Some(model.as_ref()),
            &solver,
            None,
        );
        assert_eq!(
            horizontal.diffuse_field.direction_target_db(),
            flat.diffuse_field.direction_target_db()
        );
        assert_ne!(
            horizontal.diffuse_field.direction_target_db(),
            elevated.diffuse_field.direction_target_db()
        );
    }

    #[test]
    fn static_source_direction_is_cached_until_direction_or_confidence_changes() {
        let set = crate::hrtf::NativeHrtfSet::synthetic(24, 96, 768).unwrap();
        let model = set.prepare_diffuse_field_model_for_test().unwrap();
        let solver = crate::vbap::VbapSolver::with_layout(crate::vbap::LayoutId::Dolby7_1_4);
        let mut source = crate::Source {
            kind: crate::SourceKind::Object,
            position: [0.3, 1.0, 0.2],
            ..Default::default()
        };
        crate::Engine::set_source_diffuse_field_curve(
            &mut source,
            Some(model.as_ref()),
            &solver,
            None,
        );
        let first_key = source.diffuse_field_direction.unwrap();
        let first_curve = source.diffuse_field.direction_target_db().unwrap();

        crate::Engine::set_source_diffuse_field_curve(
            &mut source,
            Some(model.as_ref()),
            &solver,
            None,
        );
        assert_eq!(source.diffuse_field_direction, Some(first_key));
        assert_eq!(
            source.diffuse_field.direction_target_db(),
            Some(first_curve)
        );

        crate::Engine::set_source_diffuse_field_curve(
            &mut source,
            Some(model.as_ref()),
            &solver,
            Some([0.0, 0.707_106_77, 0.0, 0.707_106_77]),
        );
        let turned_key = source.diffuse_field_direction.unwrap();
        assert_ne!(turned_key.0, first_key.0);
        assert_eq!(turned_key.1, first_key.1);

        source.spread = 0.75;
        crate::Engine::set_source_diffuse_field_curve(
            &mut source,
            Some(model.as_ref()),
            &solver,
            Some([0.0, 0.707_106_77, 0.0, 0.707_106_77]),
        );
        let diffused_key = source.diffuse_field_direction.unwrap();
        assert_eq!(diffused_key.0, turned_key.0);
        assert!((diffused_key.1 - 0.25).abs() < 1e-6);
    }

    #[test]
    fn bed_dtf_uses_the_new_route_target_during_a_head_rotation_ramp() {
        let set = crate::hrtf::NativeHrtfSet::synthetic(24, 96, 768).unwrap();
        let model = set.prepare_diffuse_field_model_for_test().unwrap();
        let solver = crate::vbap::VbapSolver::with_layout(crate::vbap::LayoutId::Dolby7_1_4);
        let front = solver.speaker_index("FrontLeft").unwrap();
        let rear = solver.speaker_index("RearLeft").unwrap();
        let (azimuth, elevation) = solver.speaker_direction(rear);
        let expected = model.curve(f64::from(azimuth), f64::from(elevation));
        let mut source = crate::Source {
            kind: crate::SourceKind::Bed,
            bus_ramp_remaining: 512,
            ..Default::default()
        };
        source.bus_gains[front] = 1.0;
        source.bus_targets[rear] = 1.0;
        crate::Engine::set_source_diffuse_field_curve(
            &mut source,
            Some(model.as_ref()),
            &solver,
            Some([0.0, 0.0, 0.0, 1.0]),
        );
        let actual = source.diffuse_field.direction_target_db().unwrap();
        for band in 0..4 {
            assert!(
                (actual[band] - expected[band]).abs() < 1e-4,
                "band {band}: actual={} expected={}",
                actual[band],
                expected[band]
            );
        }
    }
}
