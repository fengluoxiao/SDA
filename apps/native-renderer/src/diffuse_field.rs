//! Per-ear diffuse-field equalization for an HRTF bank.
//!
//! The diffuse-field response is the solid-angle-weighted power average over
//! all measured directions, calculated independently for the left and right
//! ear.  The correction is a smooth, regularized, band-limited amplitude FIR
//! with a common linear-phase delay.  It therefore changes the direction-
//! independent transfer function while preserving each measured HRIR's phase,
//! interaural time difference and directional spectral differences.
//!
//! This module operates only on prepared HRTF/BRIR coefficients.  It never
//! receives programme audio and never creates a song or loudness cache.

use crate::hrtf::StereoIr;
use rayon::prelude::*;
use rustfft::{Fft, FftPlanner, num_complex::Complex64 as C};

pub(crate) const ALGORITHM: &str = "sda-hdf-dtf-v1";
pub(crate) const FILTER_TAPS: usize = 257;
pub(crate) const COMMON_DELAY: usize = FILTER_TAPS / 2;
const MIN_HZ: f64 = 80.0;
const PASS_LOW_HZ: f64 = 125.0;
const PASS_HIGH_HZ: f64 = 14_000.0;
const MAX_HZ: f64 = 16_000.0;
const REGULARIZATION: f64 = 1.0e-3;
const MAX_CORRECTION_DB: f64 = 6.0;
const AREA_SAMPLES_PER_DIRECTION: usize = 32;
const MIN_AREA_SAMPLES: usize = 16_384;
const MAX_AREA_SAMPLES: usize = 65_536;
const THIRD_OCTAVE_SAMPLES: usize = 15;
const DESIGN_MIN_FFT: usize = 4096;
const PARALLEL_AREA_WORK: usize = 1_000_000;
const PARALLEL_HDF_DIRECTIONS: usize = 32;
const HDF_DIRECTION_BATCH: usize = 32;
const PARALLEL_FIR_DIRECTIONS: usize = 32;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Provenance {
    PublisherEqualized,
    Unverified,
    NotEqualized,
}

impl Provenance {
    pub(crate) fn may_apply_residual(self) -> bool {
        !matches!(self, Self::PublisherEqualized)
    }
}

#[derive(Clone, Debug)]
pub(crate) struct Filter {
    left: Vec<f32>,
    right: Vec<f32>,
}

impl Filter {
    fn identity() -> Self {
        Self {
            left: vec![1.0],
            right: vec![1.0],
        }
    }

    pub(crate) fn from_taps(left: Vec<f32>, right: Vec<f32>) -> Result<Self, String> {
        if left.len() != FILTER_TAPS || right.len() != FILTER_TAPS {
            return Err(format!(
                "diffuse-field FIR must contain {FILTER_TAPS} taps per ear"
            ));
        }
        if left.iter().chain(&right).any(|tap| !tap.is_finite()) {
            return Err("diffuse-field FIR coefficients are not finite".into());
        }
        Ok(Self { left, right })
    }

    pub(crate) fn taps_pair(&self) -> (&[f32], &[f32]) {
        (&self.left, &self.right)
    }

    pub(crate) fn apply(&self, left: &[f32], right: &[f32]) -> (Vec<f32>, Vec<f32>) {
        (convolve(left, &self.left), convolve(right, &self.right))
    }

    pub(crate) fn apply_with_residual(
        &self,
        direct_left: &[f32],
        direct_right: &[f32],
        room_left: &[f32],
        room_right: &[f32],
    ) -> ((Vec<f32>, Vec<f32>), (Vec<f32>, Vec<f32>)) {
        let direct = self.apply(direct_left, direct_right);
        let left_residual_taps = room_left.len().max(direct_left.len());
        let right_residual_taps = room_right.len().max(direct_right.len());
        let length = direct
            .0
            .len()
            .max(left_residual_taps.saturating_add(COMMON_DELAY))
            .max(direct.1.len())
            .max(right_residual_taps.saturating_add(COMMON_DELAY));
        let mut room = (vec![0.0_f32; length], vec![0.0_f32; length]);
        room.0[..direct.0.len()].copy_from_slice(&direct.0);
        room.1[..direct.1.len()].copy_from_slice(&direct.1);
        for (out, room, direct, residual_taps) in [
            (&mut room.0, room_left, direct_left, left_residual_taps),
            (&mut room.1, room_right, direct_right, right_residual_taps),
        ] {
            for index in 0..residual_taps {
                let target = index + COMMON_DELAY;
                if target < out.len() {
                    let direct = direct.get(index).copied().unwrap_or(0.0);
                    let room = room.get(index).copied().unwrap_or(0.0);
                    out[target] += room - direct;
                }
            }
        }
        (direct, room)
    }
}

/// Apply a previously prepared FIR to a raw HRTF bank.
///
/// This is the runtime path for manifests that carry precomputed DFE
/// coefficients. It validates the bank and applies the same direct-path filter
/// and delayed room residual used by [`equalize_bank`], without running HDF
/// measurement or filter design while opening playback.
pub(crate) fn apply_precomputed_filter(
    cache: &mut [StereoIr],
    sample_rate: u32,
    provenance: Provenance,
    filter: &Filter,
) -> Result<(), String> {
    validate_bank(cache, sample_rate)?;
    if !provenance.may_apply_residual() {
        return Err("publisher-equalized HRTF must not apply a residual DFE filter".into());
    }
    if filter.left.len() != FILTER_TAPS || filter.right.len() != FILTER_TAPS {
        return Err(format!(
            "diffuse-field FIR must contain {FILTER_TAPS} taps per ear"
        ));
    }
    if filter
        .left
        .iter()
        .chain(&filter.right)
        .any(|tap| !tap.is_finite())
    {
        return Err("diffuse-field FIR coefficients are not finite".into());
    }
    apply_filter_to_bank(cache, filter)
}

#[derive(Clone, Debug)]
pub(crate) struct Report {
    pub filter: Filter,
    pub provenance: Provenance,
    pub before_hdf_db: [[f64; 3]; 2],
    pub after_hdf_db: [[f64; 3]; 2],
    pub max_correction_db: [f64; 2],
    pub max_ild_change_db: f64,
}

/// Equalize one prepared bank in place.
///
/// `wet` is stored as a complete response whose room residual is
/// `wet - dry`.  Only the direct HRIR is equalized; the original room
/// residual is retained and shifted by `COMMON_DELAY` to stay aligned with the
/// linear-phase direct path, so
/// `new_wet[t + COMMON_DELAY] = new_dry[t + COMMON_DELAY] + (old_wet[t] - old_dry[t])`.
pub(crate) fn equalize_bank(
    cache: &mut [StereoIr],
    sample_rate: u32,
    provenance: Provenance,
) -> Result<Report, String> {
    validate_bank(cache, sample_rate)?;
    if !provenance.may_apply_residual() {
        return Ok(Report {
            filter: Filter::identity(),
            provenance,
            before_hdf_db: [[0.0; 3]; 2],
            after_hdf_db: [[0.0; 3]; 2],
            max_correction_db: [0.0; 2],
            max_ild_change_db: 0.0,
        });
    }
    let dry_taps = cache.iter().map(|ir| ir.dry.len() / 2).max().unwrap_or(0);
    let design_n = (dry_taps + 2 * COMMON_DELAY)
        .next_power_of_two()
        .max(DESIGN_MIN_FFT);
    let weights = spherical_area_weights(cache);
    if weights.iter().all(|w| *w == 0.0) {
        return Err("diffuse-field equalization could not weight HRTF directions".into());
    }
    let mut planner = FftPlanner::<f64>::new();
    let forward = planner.plan_fft_forward(design_n);
    let inverse = planner.plan_fft_inverse(design_n);
    let mut power = hdf_power(cache, &weights, design_n, forward.as_ref())?;
    for ear in 0..2 {
        let mut total = 0.0;
        for sum in &mut power[ear] {
            if *sum < 1.0e-30 {
                *sum = 1.0e-30;
            }
            total += *sum;
        }
        if !total.is_finite() || total <= 0.0 {
            return Err("diffuse-field response is not finite".into());
        }
    }
    let smoothed: [Vec<f64>; 2] =
        std::array::from_fn(|ear| smooth_third_octave_power(&power[ear], design_n, sample_rate));
    let hdf: [Vec<f64>; 2] =
        std::array::from_fn(|ear| smoothed[ear].iter().map(|p| p.sqrt()).collect());
    let reference_position = 1000.0 * design_n as f64 / f64::from(sample_rate);
    let reference_hdf = [
        interpolate_linear(&hdf[0], reference_position),
        interpolate_linear(&hdf[1], reference_position),
    ];
    let reference = 0.5 * (reference_hdf[0] + reference_hdf[1]);
    if !reference.is_finite() || reference <= 1.0e-15 {
        return Err("diffuse-field 1 kHz reference is invalid".into());
    }
    let mut max_correction_db = [0.0_f64; 2];
    let mut filter_results = Vec::with_capacity(2);
    let mut design_scratch = vec![C::new(0.0, 0.0); inverse.get_inplace_scratch_len()];
    for ear in 0..2 {
        let mut response = vec![1.0_f64; design_n];
        for bin in 0..=design_n / 2 {
            let frequency = bin as f64 * f64::from(sample_rate) / design_n as f64;
            let band = band_weight(frequency);
            if band <= 0.0 {
                continue;
            }
            let bounded = bounded_correction_gain(hdf[ear][bin], reference);
            let gain = 1.0 + band * (bounded - 1.0);
            max_correction_db[ear] =
                max_correction_db[ear].max(20.0 * gain.max(1.0e-12).log10().abs());
            response[bin] = gain;
        }
        for bin in 1..design_n / 2 {
            response[design_n - bin] = response[bin];
        }
        let mut impulse: Vec<C> = response.into_iter().map(|v| C::new(v, 0.0)).collect();
        inverse.process_with_scratch(&mut impulse, &mut design_scratch);
        let scale = 1.0 / design_n as f64;
        let mut taps = vec![0.0_f64; FILTER_TAPS];
        for (index, tap) in taps.iter_mut().enumerate() {
            let offset = index as isize - COMMON_DELAY as isize;
            let wrapped = offset.rem_euclid(design_n as isize) as usize;
            *tap = impulse[wrapped].re * scale;
        }
        for index in 0..FILTER_TAPS / 2 {
            let mirror = FILTER_TAPS - 1 - index;
            let value = 0.5 * (taps[index] + taps[mirror]);
            taps[index] = value;
            taps[mirror] = value;
        }
        // Truncation slightly changes the 1 kHz response. Rescale the completed
        // linear-phase FIR so both ears hit the same common 1 kHz target.
        let desired_1khz = bounded_correction_gain(reference_hdf[ear], reference);
        let actual_1khz = fir_magnitude(&taps, 1000.0, sample_rate);
        if !actual_1khz.is_finite() || actual_1khz <= 1.0e-12 {
            return Err("diffuse-field FIR has an invalid 1 kHz response".into());
        }
        let scale = desired_1khz / actual_1khz;
        filter_results.push(
            taps.into_iter()
                .map(|tap| {
                    let value = tap * scale;
                    if value.is_finite() {
                        value as f32
                    } else {
                        f32::NAN
                    }
                })
                .collect::<Vec<_>>(),
        );
    }
    let filters: [Vec<f32>; 2] = filter_results
        .try_into()
        .map_err(|_| "diffuse-field filter ear count changed".to_string())?;
    if filters.iter().flatten().any(|value| !value.is_finite()) {
        return Err("diffuse-field FIR coefficients are not finite".into());
    }
    let filter = Filter {
        left: filters[0].clone(),
        right: filters[1].clone(),
    };
    let after_power = scale_hdf_power_by_filter(&power, &filter, design_n, forward.as_ref())?;
    apply_filter_to_bank(cache, &filter)?;
    let after_smoothed: [Vec<f64>; 2] = std::array::from_fn(|ear| {
        smooth_third_octave_power(&after_power[ear], design_n, sample_rate)
    });
    let after = hdf_summary(&after_smoothed, sample_rate);
    let before = hdf_summary(&smoothed, sample_rate);
    let max_ild_change_db = max_ild_change_db(&before, &after);
    Ok(Report {
        filter,
        provenance,
        before_hdf_db: before,
        after_hdf_db: after,
        max_correction_db,
        max_ild_change_db,
    })
}

fn scale_hdf_power_by_filter(
    power: &[Vec<f64>; 2],
    filter: &Filter,
    fft_len: usize,
    forward: &dyn Fft<f64>,
) -> Result<[Vec<f64>; 2], String> {
    let bins = fft_len / 2 + 1;
    if power[0].len() != bins || power[1].len() != bins {
        return Err("diffuse-field power spectrum length changed".into());
    }
    let mut after = [vec![0.0_f64; bins], vec![0.0_f64; bins]];
    let mut buffer = vec![C::new(0.0, 0.0); fft_len];
    let mut scratch = vec![C::new(0.0, 0.0); forward.get_inplace_scratch_len()];
    let taps = [&filter.left, &filter.right];
    for ear in 0..2 {
        buffer.fill(C::new(0.0, 0.0));
        for (dst, &tap) in buffer.iter_mut().zip(taps[ear]) {
            dst.re = f64::from(tap);
        }
        forward.process_with_scratch(&mut buffer, &mut scratch);
        for ((dst, source), response) in after[ear]
            .iter_mut()
            .zip(&power[ear])
            .zip(buffer.iter().take(bins))
        {
            *dst = source * response.norm_sqr();
        }
    }
    Ok(after)
}

fn validate_bank(cache: &[StereoIr], sample_rate: u32) -> Result<(), String> {
    if sample_rate < 32_000 {
        return Err("diffuse-field equalization requires a sample rate above 32 kHz".into());
    }
    if cache.is_empty() {
        return Err("diffuse-field equalization requires HRTF directions".into());
    }
    for ir in cache {
        if !ir.azimuth.is_finite()
            || !ir.elevation.is_finite()
            || ir.dry.len() < 2
            || ir.dry.len() % 2 != 0
            || ir.wet.len() % 2 != 0
            || ir.dry.iter().chain(&ir.wet).any(|v| !v.is_finite())
        {
            return Err("diffuse-field equalization received invalid HRIR samples".into());
        }
    }
    Ok(())
}

fn hdf_power(
    cache: &[StereoIr],
    weights: &[f64],
    fft_len: usize,
    forward: &dyn Fft<f64>,
) -> Result<[Vec<f64>; 2], String> {
    let bins = fft_len / 2 + 1;
    let mut power = [vec![0.0_f64; bins], vec![0.0_f64; bins]];
    let scratch_len = forward.get_inplace_scratch_len();
    if cache.len() >= PARALLEL_HDF_DIRECTIONS && fft_len >= 1_024 {
        for (ir_chunk, weight_chunk) in cache
            .chunks(HDF_DIRECTION_BATCH)
            .zip(weights.chunks(HDF_DIRECTION_BATCH))
        {
            let spectra: Vec<Option<(f64, [Vec<f64>; 2])>> = ir_chunk
                .par_iter()
                .zip(weight_chunk.par_iter())
                .map_init(
                    || {
                        (
                            vec![C::new(0.0, 0.0); fft_len],
                            vec![C::new(0.0, 0.0); scratch_len],
                        )
                    },
                    |state, (ir, &weight)| {
                        if weight <= 0.0 {
                            return None;
                        }
                        let (buffer, scratch) = &mut *state;
                        Some((
                            weight,
                            direction_power_spectra(ir, fft_len, forward, buffer, scratch),
                        ))
                    },
                )
                .collect();
            for (weight, spectrum) in spectra.into_iter().flatten() {
                for ear in 0..2 {
                    for (sum, value) in power[ear].iter_mut().zip(&spectrum[ear]) {
                        *sum += weight * value;
                    }
                }
            }
        }
    } else {
        let mut buffer = vec![C::new(0.0, 0.0); fft_len];
        let mut scratch = vec![C::new(0.0, 0.0); scratch_len];
        for (ir, &weight) in cache.iter().zip(weights) {
            if weight <= 0.0 {
                continue;
            }
            let spectrum = direction_power_spectra(ir, fft_len, forward, &mut buffer, &mut scratch);
            for ear in 0..2 {
                for (sum, value) in power[ear].iter_mut().zip(&spectrum[ear]) {
                    *sum += weight * value;
                }
            }
        }
    }
    Ok(power)
}

fn direction_power_spectra(
    ir: &StereoIr,
    fft_len: usize,
    forward: &dyn Fft<f64>,
    buffer: &mut [C],
    scratch: &mut [C],
) -> [Vec<f64>; 2] {
    let bins = fft_len / 2 + 1;
    let taps = ir.dry.len() / 2;
    let mut spectra = [vec![0.0_f64; bins], vec![0.0_f64; bins]];
    for ear in 0..2 {
        buffer.fill(C::new(0.0, 0.0));
        let start = ear * taps;
        for (dst, sample) in buffer.iter_mut().zip(&ir.dry[start..start + taps]) {
            dst.re = f64::from(*sample);
        }
        forward.process_with_scratch(buffer, scratch);
        for (dst, bin) in spectra[ear].iter_mut().zip(buffer.iter().take(bins)) {
            *dst = bin.norm_sqr();
        }
    }
    spectra
}

fn apply_filter_to_bank(cache: &mut [StereoIr], filter: &Filter) -> Result<(), String> {
    let max_taps = cache.iter().map(|ir| ir.dry.len() / 2).max().unwrap_or(0);
    let conv_n = (max_taps + FILTER_TAPS - 1).next_power_of_two();
    if filter.left.len() > conv_n || filter.right.len() > conv_n {
        return Err("diffuse-field FIR is longer than the bank convolution FFT".into());
    }
    let mut planner = FftPlanner::<f64>::new();
    let forward = planner.plan_fft_forward(conv_n);
    let inverse = planner.plan_fft_inverse(conv_n);
    let filter_taps = [&filter.left, &filter.right];
    let mut filter_spectra = [
        vec![C::new(0.0, 0.0); conv_n],
        vec![C::new(0.0, 0.0); conv_n],
    ];
    let mut filter_scratch = vec![C::new(0.0, 0.0); forward.get_inplace_scratch_len()];
    for ear in 0..2 {
        for (dst, &tap) in filter_spectra[ear].iter_mut().zip(filter_taps[ear]) {
            dst.re = f64::from(tap);
        }
        forward.process_with_scratch(&mut filter_spectra[ear], &mut filter_scratch);
    }
    let scale = 1.0 / conv_n as f64;
    let forward_scratch_len = forward.get_inplace_scratch_len();
    let inverse_scratch_len = inverse.get_inplace_scratch_len();
    let process_ir = |ir: &mut StereoIr, state: &mut (Vec<C>, Vec<C>, Vec<C>)| {
        let (buffer, forward_scratch, inverse_scratch) = state;
        let old_taps = ir.dry.len() / 2;
        let old_dry = std::mem::take(&mut ir.dry);
        let old_wet = std::mem::take(&mut ir.wet);
        let new_taps = old_taps + FILTER_TAPS - 1;
        let mut filtered = [Vec::new(), Vec::new()];
        for ear in 0..2 {
            buffer.fill(C::new(0.0, 0.0));
            let start = ear * old_taps;
            for (dst, sample) in buffer.iter_mut().zip(&old_dry[start..start + old_taps]) {
                dst.re = f64::from(*sample);
            }
            forward.process_with_scratch(buffer, forward_scratch);
            for (value, filter) in buffer.iter_mut().zip(&filter_spectra[ear]) {
                *value *= *filter;
            }
            inverse.process_with_scratch(buffer, inverse_scratch);
            filtered[ear] = buffer[..new_taps]
                .iter()
                .map(|value| (value.re * scale) as f32)
                .collect();
        }
        let new_left = &filtered[0];
        let new_right = &filtered[1];
        let mut new_dry = vec![0.0_f32; new_left.len() + new_right.len()];
        new_dry[..new_left.len()].copy_from_slice(new_left);
        new_dry[new_left.len()..].copy_from_slice(new_right);
        let old_wet_taps = old_wet.len() / 2;
        let new_wet = if old_wet_taps == 0 {
            new_dry.clone()
        } else {
            let residual_taps = old_taps.max(old_wet_taps);
            let wet_taps = new_taps.max(residual_taps + COMMON_DELAY);
            let mut wet = vec![0.0_f32; wet_taps * 2];
            wet[..new_taps].copy_from_slice(new_left);
            wet[wet_taps..wet_taps + new_taps].copy_from_slice(new_right);
            for ear in 0..2 {
                let old_dry_start = ear * old_taps;
                let old_wet_start = ear * old_wet_taps;
                let new_wet_start = ear * wet_taps;
                for i in 0..residual_taps {
                    let direct = if i < old_taps {
                        old_dry[old_dry_start + i]
                    } else {
                        0.0
                    };
                    let room = if i < old_wet_taps {
                        old_wet[old_wet_start + i]
                    } else {
                        0.0
                    };
                    wet[new_wet_start + i + COMMON_DELAY] += room - direct;
                }
            }
            wet
        };
        ir.dry = new_dry;
        ir.wet = new_wet;
    };
    if cache.len() >= PARALLEL_FIR_DIRECTIONS {
        cache.par_iter_mut().for_each_init(
            || {
                (
                    vec![C::new(0.0, 0.0); conv_n],
                    vec![C::new(0.0, 0.0); forward_scratch_len],
                    vec![C::new(0.0, 0.0); inverse_scratch_len],
                )
            },
            |state, ir| process_ir(ir, state),
        );
    } else {
        let mut state = (
            vec![C::new(0.0, 0.0); conv_n],
            vec![C::new(0.0, 0.0); forward_scratch_len],
            vec![C::new(0.0, 0.0); inverse_scratch_len],
        );
        for ir in cache {
            process_ir(ir, &mut state);
        }
    }
    Ok(())
}

pub(crate) fn measure_hdf_db(
    cache: &[StereoIr],
    sample_rate: u32,
) -> Result<[[f64; 3]; 2], String> {
    validate_bank(cache, sample_rate)?;
    let dry_taps = cache.iter().map(|ir| ir.dry.len() / 2).max().unwrap_or(0);
    let n = (dry_taps + 2 * COMMON_DELAY)
        .next_power_of_two()
        .max(DESIGN_MIN_FFT);
    let weights = spherical_area_weights(cache);
    let mut planner = FftPlanner::<f64>::new();
    let forward = planner.plan_fft_forward(n);
    let power = hdf_power(cache, &weights, n, forward.as_ref())?;
    let smoothed: [Vec<f64>; 2] =
        std::array::from_fn(|ear| smooth_third_octave_power(&power[ear], n, sample_rate));
    Ok(hdf_summary(&smoothed, sample_rate))
}

fn hdf_summary(smoothed: &[Vec<f64>; 2], sample_rate: u32) -> [[f64; 3]; 2] {
    let n = (smoothed[0].len() - 1) * 2;
    let points = [250.0, 1000.0, 8000.0];
    std::array::from_fn(|ear| {
        std::array::from_fn(|point| {
            let bin = ((points[point] * n as f64 / f64::from(sample_rate)).round() as usize)
                .clamp(1, n / 2 - 1);
            10.0 * smoothed[ear][bin].max(1.0e-30).log10()
        })
    })
}

fn bounded_correction_gain(hdf: f64, reference: f64) -> f64 {
    let ratio = hdf / reference;
    let regularized = ratio / (ratio * ratio + REGULARIZATION) * (1.0 + REGULARIZATION);
    regularized.clamp(
        10.0_f64.powf(-MAX_CORRECTION_DB / 20.0),
        10.0_f64.powf(MAX_CORRECTION_DB / 20.0),
    )
}

fn interpolate_linear(values: &[f64], position: f64) -> f64 {
    if values.is_empty() {
        return 0.0;
    }
    if values.len() == 1 || position <= 0.0 {
        return values[0];
    }
    let last = values.len() - 1;
    if position >= last as f64 {
        return values[last];
    }
    let index = position.floor() as usize;
    let fraction = position - index as f64;
    values[index] * (1.0 - fraction) + values[index + 1] * fraction
}

fn fir_magnitude(taps: &[f64], frequency: f64, sample_rate: u32) -> f64 {
    let center = COMMON_DELAY as f64;
    taps.iter()
        .enumerate()
        .map(|(index, tap)| {
            let offset = index as f64 - center;
            tap * (std::f64::consts::TAU * frequency * offset / f64::from(sample_rate)).cos()
        })
        .sum::<f64>()
        .abs()
}

fn max_ild_change_db(before: &[[f64; 3]; 2], after: &[[f64; 3]; 2]) -> f64 {
    (0..3)
        .map(|point| {
            let old = before[0][point] - before[1][point];
            let new = after[0][point] - after[1][point];
            (new - old).abs()
        })
        .fold(0.0, f64::max)
}

fn spherical_area_weights(cache: &[StereoIr]) -> Vec<f64> {
    let directions: Vec<[f64; 3]> = cache
        .iter()
        .map(|ir| unit_direction(ir.azimuth, ir.elevation))
        .collect();
    let samples = directions
        .len()
        .saturating_mul(AREA_SAMPLES_PER_DIRECTION)
        .clamp(MIN_AREA_SAMPLES, MAX_AREA_SAMPLES);
    let mut counts = vec![0_u32; directions.len()];
    let golden = std::f64::consts::PI * (3.0 - 5.0_f64.sqrt());
    let count_range = |start: usize, end: usize, counts: &mut [u32]| {
        for sample in start..end {
            let z = 1.0 - 2.0 * (sample as f64 + 0.5) / samples as f64;
            let radius = (1.0 - z * z).max(0.0).sqrt();
            let azimuth = golden * sample as f64;
            let probe = [radius * azimuth.cos(), radius * azimuth.sin(), z];
            let nearest = directions
                .iter()
                .enumerate()
                .max_by(|(_, a), (_, b)| {
                    (a[0] * probe[0] + a[1] * probe[1] + a[2] * probe[2])
                        .total_cmp(&(b[0] * probe[0] + b[1] * probe[1] + b[2] * probe[2]))
                })
                .map(|(index, _)| index)
                .unwrap_or(0);
            counts[nearest] += 1;
        }
    };
    if directions.len().saturating_mul(samples) >= PARALLEL_AREA_WORK && directions.len() > 1 {
        const SAMPLE_CHUNK: usize = 1_024;
        let chunks = samples.div_ceil(SAMPLE_CHUNK);
        let partial: Vec<Vec<u32>> = (0..chunks)
            .into_par_iter()
            .map(|chunk| {
                let mut local = vec![0_u32; directions.len()];
                let start = chunk * SAMPLE_CHUNK;
                count_range(start, (start + SAMPLE_CHUNK).min(samples), &mut local);
                local
            })
            .collect();
        for local in partial {
            for (total, value) in counts.iter_mut().zip(local) {
                *total += value;
            }
        }
    } else {
        count_range(0, samples, &mut counts);
    }
    let mut weights: Vec<f64> = counts.into_iter().map(f64::from).collect();
    for weight in &mut weights {
        if *weight == 0.0 {
            *weight = 0.5;
        }
    }
    let total: f64 = weights.iter().sum();
    for weight in &mut weights {
        *weight /= total.max(1.0);
    }
    weights
}

fn unit_direction(azimuth: f64, elevation: f64) -> [f64; 3] {
    let az = azimuth.to_radians();
    let el = elevation.to_radians();
    [-az.sin() * el.cos(), az.cos() * el.cos(), el.sin()]
}

fn smooth_third_octave_power(power: &[f64], n: usize, sample_rate: u32) -> Vec<f64> {
    let factor = 2.0_f64.powf(1.0 / 6.0);
    let mut output = vec![0.0_f64; power.len()];
    let bin_hz = f64::from(sample_rate) / n as f64;
    let nyquist = (power.len() - 1) as f64 * bin_hz;
    for (bin, out) in output.iter_mut().enumerate() {
        let frequency = bin as f64 * bin_hz;
        if frequency <= 0.0 {
            *out = power[0].max(1.0e-30);
            continue;
        }
        let low = (frequency / factor).max(0.0);
        let high = (frequency * factor).min(nyquist);
        if high <= low {
            *out = interpolate_linear(power, frequency / bin_hz).max(1.0e-30);
            continue;
        }
        let ratio = high / low.max(f64::MIN_POSITIVE);
        let mut sum = 0.0;
        for sample in 0..THIRD_OCTAVE_SAMPLES {
            let fraction = (sample as f64 + 0.5) / THIRD_OCTAVE_SAMPLES as f64;
            let probe = low * ratio.powf(fraction);
            sum += interpolate_linear(power, probe / bin_hz);
        }
        *out = (sum / THIRD_OCTAVE_SAMPLES as f64).max(1.0e-30);
    }
    output
}

fn band_weight(frequency: f64) -> f64 {
    if frequency < MIN_HZ || frequency > MAX_HZ {
        0.0
    } else if frequency < PASS_LOW_HZ {
        0.5 * (1.0 - (std::f64::consts::PI * (frequency - MIN_HZ) / (PASS_LOW_HZ - MIN_HZ)).cos())
    } else if frequency > PASS_HIGH_HZ {
        0.5 * (1.0
            + (std::f64::consts::PI * (frequency - PASS_HIGH_HZ) / (MAX_HZ - PASS_HIGH_HZ)).cos())
    } else {
        1.0
    }
}

fn convolve(input: &[f32], taps: &[f32]) -> Vec<f32> {
    if input.is_empty() {
        return Vec::new();
    }
    if taps.len() == 1 && taps[0] == 1.0 {
        return input.to_vec();
    }
    let output_len = input.len() + taps.len() - 1;
    let n = output_len.next_power_of_two();
    let mut planner = FftPlanner::<f64>::new();
    let forward = planner.plan_fft_forward(n);
    let inverse = planner.plan_fft_inverse(n);
    let mut a = vec![C::new(0.0, 0.0); n];
    let mut b = vec![C::new(0.0, 0.0); n];
    for (dst, value) in a.iter_mut().zip(input) {
        dst.re = f64::from(*value);
    }
    for (dst, value) in b.iter_mut().zip(taps) {
        dst.re = f64::from(*value);
    }
    forward.process(&mut a);
    forward.process(&mut b);
    for (x, y) in a.iter_mut().zip(b) {
        *x *= y;
    }
    inverse.process(&mut a);
    let scale = 1.0 / n as f64;
    a.into_iter()
        .take(output_len)
        .map(|value| (value.re * scale) as f32)
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::Path;
    use std::time::Instant;

    const TEST_RATE: u32 = 48_000;
    const TEST_POINTS: [f64; 7] = [250.0, 500.0, 1_000.0, 2_000.0, 4_000.0, 8_000.0, 12_000.0];

    fn synthetic_bank(directions: usize, taps: usize, wet_extra: usize) -> Vec<StereoIr> {
        let golden = std::f64::consts::PI * (3.0 - 5.0_f64.sqrt());
        let wet_taps = taps + wet_extra;
        (0..directions)
            .map(|index| {
                let z = 1.0 - 2.0 * (index as f64 + 0.5) / directions as f64;
                let radius = (1.0 - z * z).max(0.0).sqrt();
                let theta = golden * index as f64;
                let x = radius * theta.cos();
                let y = radius * theta.sin();
                let azimuth = (-x).atan2(y).to_degrees();
                let elevation = z.asin().to_degrees();
                let front = y.max(0.0);
                let rear = (-y).max(0.0);
                let left_low = 0.075 + 0.015 * front - 0.005 * rear;
                let left_high = 0.035 + 0.015 * rear;
                let right_low = 0.040 + 0.008 * front;
                let right_high = 0.055 - 0.010 * rear;
                let mut left = vec![0.0_f32; taps];
                let mut right = vec![0.0_f32; taps];
                for n in 0..taps - 24 {
                    let low = 0.90_f64.powi(n as i32);
                    let high = (-0.82_f64).powi(n as i32);
                    left[n + 16] =
                        ((n == 0) as u8 as f64 + left_low * low + left_high * high) as f32;
                    right[n + 24] =
                        ((n == 0) as u8 as f64 + right_low * low + right_high * high) as f32;
                }
                let mut dry = left.clone();
                dry.extend_from_slice(&right);
                let mut wet_left = vec![0.0_f32; wet_taps];
                let mut wet_right = vec![0.0_f32; wet_taps];
                wet_left[..taps].copy_from_slice(&left);
                wet_right[..taps].copy_from_slice(&right);
                for n in 0..wet_taps {
                    let envelope = (-(n as f64) / 85.0).exp();
                    let residual = 0.0025 * envelope * (n as f64 * 0.19 + index as f64 * 0.7).sin();
                    wet_left[n] += residual as f32;
                    wet_right[n] -= (residual * 0.83) as f32;
                }
                let mut wet = wet_left;
                wet.extend_from_slice(&wet_right);
                StereoIr {
                    azimuth,
                    elevation,
                    dry,
                    wet,
                }
            })
            .collect()
    }

    fn analysis_fft_len(cache: &[StereoIr]) -> usize {
        let taps = cache.iter().map(|ir| ir.dry.len() / 2).max().unwrap_or(0);
        (taps + 2 * COMMON_DELAY)
            .next_power_of_two()
            .max(DESIGN_MIN_FFT)
    }

    fn hdf_curve_db(
        cache: &[StereoIr],
        sample_rate: u32,
        ear: usize,
        frequencies: &[f64],
    ) -> Vec<f64> {
        let n = analysis_fft_len(cache);
        let weights = spherical_area_weights(cache);
        let mut planner = FftPlanner::<f64>::new();
        let forward = planner.plan_fft_forward(n);
        let power = hdf_power(cache, &weights, n, forward.as_ref()).unwrap();
        let smoothed = smooth_third_octave_power(&power[ear], n, sample_rate);
        frequencies
            .iter()
            .map(|frequency| {
                let position = frequency * n as f64 / f64::from(sample_rate);
                10.0 * interpolate_linear(&smoothed, position).max(1.0e-30).log10()
            })
            .collect()
    }

    fn max_spread(values: &[f64]) -> f64 {
        let mean = values.iter().sum::<f64>() / values.len() as f64;
        values
            .iter()
            .map(|value| (value - mean).abs())
            .fold(0.0, f64::max)
    }

    fn peak(samples: &[f32]) -> usize {
        samples
            .iter()
            .enumerate()
            .max_by(|(_, a), (_, b)| a.abs().total_cmp(&b.abs()))
            .map(|(index, _)| index)
            .unwrap_or(0)
    }

    fn cross_correlation_lag(left: &[f32], right: &[f32], max_lag: isize) -> isize {
        let length = left.len().min(right.len()) as isize;
        let mut best_lag = 0;
        let mut best = f64::NEG_INFINITY;
        for lag in -max_lag..=max_lag {
            let mut sum = 0.0;
            for index in 0..length {
                let other = index + lag;
                if other >= 0 && other < length {
                    sum += f64::from(left[index as usize]) * f64::from(right[other as usize]);
                }
            }
            if sum > best {
                best = sum;
                best_lag = lag;
            }
        }
        best_lag
    }

    fn dft_magnitude(samples: &[f32], frequency: f64, sample_rate: u32) -> f64 {
        let mut real = 0.0;
        let mut imag = 0.0;
        let omega = std::f64::consts::TAU * frequency / f64::from(sample_rate);
        for (index, &sample) in samples.iter().enumerate() {
            let angle = omega * index as f64;
            real += f64::from(sample) * angle.cos();
            imag -= f64::from(sample) * angle.sin();
        }
        real.hypot(imag)
    }

    fn residual_error(original: &[StereoIr], processed: &[StereoIr]) -> f32 {
        let mut worst = 0.0_f32;
        for (old, new) in original.iter().zip(processed) {
            let old_dry_taps = old.dry.len() / 2;
            let old_wet_taps = old.wet.len() / 2;
            let new_dry_taps = new.dry.len() / 2;
            let new_wet_taps = new.wet.len() / 2;
            let residual_taps = old_dry_taps.max(old_wet_taps);
            for ear in 0..2 {
                for index in 0..residual_taps {
                    let old_dry = if index < old_dry_taps {
                        old.dry[ear * old_dry_taps + index]
                    } else {
                        0.0
                    };
                    let old_wet = if index < old_wet_taps {
                        old.wet[ear * old_wet_taps + index]
                    } else {
                        0.0
                    };
                    let target = index + COMMON_DELAY;
                    let new_dry = if target < new_dry_taps {
                        new.dry[ear * new_dry_taps + target]
                    } else {
                        0.0
                    };
                    let new_wet = if target < new_wet_taps {
                        new.wet[ear * new_wet_taps + target]
                    } else {
                        0.0
                    };
                    worst = worst.max(((new_wet - new_dry) - (old_wet - old_dry)).abs());
                }
            }
        }
        worst
    }

    #[test]
    fn per_ear_hdf_is_equalized_independently_to_a_flat_common_target() {
        let mut irs = synthetic_bank(96, 256, 64);
        let before_l = hdf_curve_db(&irs, TEST_RATE, 0, &TEST_POINTS);
        let before_r = hdf_curve_db(&irs, TEST_RATE, 1, &TEST_POINTS);
        let before_ild_1khz = before_l[2] - before_r[2];
        assert!(
            before_ild_1khz.abs() > 0.5,
            "test bank must exercise distinct per-ear HDFs, got {before_ild_1khz:.3} dB"
        );

        let report = equalize_bank(&mut irs, TEST_RATE, Provenance::NotEqualized).unwrap();
        let after_l = hdf_curve_db(&irs, TEST_RATE, 0, &TEST_POINTS);
        let after_r = hdf_curve_db(&irs, TEST_RATE, 1, &TEST_POINTS);
        let spread_l = max_spread(&after_l);
        let spread_r = max_spread(&after_r);
        assert!(
            spread_l < 0.6,
            "left HDF spread was {spread_l:.3} dB: {after_l:?}"
        );
        assert!(
            spread_r < 0.6,
            "right HDF spread was {spread_r:.3} dB: {after_r:?}"
        );
        assert!(
            (after_l[2] - after_r[2]).abs() < 0.5,
            "ears did not converge to a common 1 kHz target: L={} R={}",
            after_l[2],
            after_r[2]
        );
        assert!(
            report
                .max_correction_db
                .iter()
                .all(|value| *value <= MAX_CORRECTION_DB + 1.0e-6)
        );

        let ild_change = before_l
            .iter()
            .zip(&before_r)
            .zip(after_l.iter().zip(&after_r))
            .map(|((bl, br), (al, ar))| ((al - ar) - (bl - br)).abs())
            .fold(0.0, f64::max);
        assert!(ild_change <= 3.0, "ILD changed by {ild_change:.3} dB");
        assert!(report.max_ild_change_db <= 3.0);
    }

    #[test]
    fn common_linear_phase_filter_preserves_itd_and_directional_spectra() {
        let mut irs = synthetic_bank(64, 256, 32);
        let before = irs.clone();
        let front = irs
            .iter()
            .enumerate()
            .max_by(|(_, a), (_, b)| {
                unit_direction(a.azimuth, a.elevation)[1]
                    .total_cmp(&unit_direction(b.azimuth, b.elevation)[1])
            })
            .unwrap()
            .0;
        let rear = irs
            .iter()
            .enumerate()
            .min_by(|(_, a), (_, b)| {
                unit_direction(a.azimuth, a.elevation)[1]
                    .total_cmp(&unit_direction(b.azimuth, b.elevation)[1])
            })
            .unwrap()
            .0;
        equalize_bank(&mut irs, TEST_RATE, Provenance::NotEqualized).unwrap();
        let taps = irs[0].dry.len() / 2;
        for index in [0, 9, 19, 31, 47, 61] {
            let old_taps = before[index].dry.len() / 2;
            let old_l = &before[index].dry[..old_taps];
            let old_r = &before[index].dry[old_taps..];
            let new_l = &irs[index].dry[..taps];
            let new_r = &irs[index].dry[taps..];
            let old_lag = cross_correlation_lag(old_l, old_r, 20);
            let new_lag = cross_correlation_lag(new_l, new_r, 20);
            assert!(
                (new_lag - old_lag).abs() <= 1,
                "ITD changed from {old_lag} to {new_lag} for direction {index}"
            );
            assert!(
                ((peak(new_l) as isize - COMMON_DELAY as isize)
                    - (peak(new_r) as isize - COMMON_DELAY as isize)
                    - (peak(old_l) as isize - peak(old_r) as isize))
                    .abs()
                    <= 1
            );
        }
        for frequency in [500.0, 1_000.0, 3_000.0, 6_000.0, 10_000.0] {
            for ear in 0..2 {
                let old_front = if ear == 0 {
                    &before[front].dry[..before[front].dry.len() / 2]
                } else {
                    &before[front].dry[before[front].dry.len() / 2..]
                };
                let old_rear = if ear == 0 {
                    &before[rear].dry[..before[rear].dry.len() / 2]
                } else {
                    &before[rear].dry[before[rear].dry.len() / 2..]
                };
                let new_front = if ear == 0 {
                    &irs[front].dry[..taps]
                } else {
                    &irs[front].dry[taps..]
                };
                let new_rear = if ear == 0 {
                    &irs[rear].dry[..taps]
                } else {
                    &irs[rear].dry[taps..]
                };
                let before_ratio = dft_magnitude(old_front, frequency, TEST_RATE)
                    / dft_magnitude(old_rear, frequency, TEST_RATE);
                let after_ratio = dft_magnitude(new_front, frequency, TEST_RATE)
                    / dft_magnitude(new_rear, frequency, TEST_RATE);
                let error = 20.0 * (after_ratio / before_ratio).abs().log10();
                assert!(
                    error.abs() < 0.1,
                    "directional spectral ratio changed by {error:.4} dB at {frequency} Hz"
                );
            }
        }
    }

    #[test]
    fn room_residual_is_time_aligned_and_exact() {
        let mut irs = synthetic_bank(32, 256, 64);
        let before = irs.clone();
        let report = equalize_bank(&mut irs, TEST_RATE, Provenance::Unverified).unwrap();
        let error = residual_error(&before, &irs);
        assert!(error < 2.0e-6, "room residual error was {error}");
        let old_taps = before[3].dry.len() / 2;
        let new_taps = irs[3].dry.len() / 2;
        let old_l = &before[3].dry[..old_taps];
        let old_r = &before[3].dry[old_taps..];
        let old_wet_taps = before[3].wet.len() / 2;
        let old_wet_l = &before[3].wet[..old_wet_taps];
        let old_wet_r = &before[3].wet[old_wet_taps..];
        let (direct, room) = report
            .filter
            .apply_with_residual(old_l, old_r, old_wet_l, old_wet_r);
        let bank_l = &irs[3].dry[..new_taps];
        let bank_r = &irs[3].dry[new_taps..];
        let wet_taps = irs[3].wet.len() / 2;
        let bank_wet_l = &irs[3].wet[..wet_taps];
        let bank_wet_r = &irs[3].wet[wet_taps..];
        assert_eq!(direct.0.len(), bank_l.len());
        assert_eq!(room.0.len(), bank_wet_l.len());
        assert!(
            direct
                .0
                .iter()
                .zip(bank_l)
                .all(|(a, b)| (*a - *b).abs() < 2.0e-6)
        );
        assert!(
            direct
                .1
                .iter()
                .zip(bank_r)
                .all(|(a, b)| (*a - *b).abs() < 2.0e-6)
        );
        let room_l_error = room
            .0
            .iter()
            .zip(bank_wet_l)
            .map(|(a, b)| (*a - *b).abs())
            .fold(0.0_f32, f32::max);
        let room_r_error = room
            .1
            .iter()
            .zip(bank_wet_r)
            .map(|(a, b)| (*a - *b).abs())
            .fold(0.0_f32, f32::max);
        assert!(
            room_l_error < 2.0e-6,
            "left room residual error was {room_l_error}"
        );
        assert!(
            room_r_error < 2.0e-6,
            "right room residual error was {room_r_error}"
        );
    }

    #[test]
    fn precomputed_filter_matches_designed_bank_without_runtime_design() {
        let mut designed = synthetic_bank(64, 256, 64);
        let mut precomputed = designed.clone();
        let report = equalize_bank(&mut designed, TEST_RATE, Provenance::Unverified).unwrap();
        let (left, right) = report.filter.taps_pair();
        let loaded = Filter::from_taps(left.to_vec(), right.to_vec()).unwrap();
        apply_precomputed_filter(&mut precomputed, TEST_RATE, Provenance::Unverified, &loaded)
            .unwrap();
        assert_eq!(precomputed.len(), designed.len());
        for (loaded, designed) in precomputed.iter().zip(&designed) {
            assert_eq!(loaded.azimuth, designed.azimuth);
            assert_eq!(loaded.elevation, designed.elevation);
            assert_eq!(loaded.dry, designed.dry);
            assert_eq!(loaded.wet, designed.wet);
        }
        assert!(Filter::from_taps(vec![0.0; FILTER_TAPS - 1], vec![0.0; FILTER_TAPS]).is_err());
        let mut invalid = vec![0.0; FILTER_TAPS];
        invalid[17] = f32::NAN;
        assert!(Filter::from_taps(invalid, vec![0.0; FILTER_TAPS]).is_err());
    }

    #[test]
    fn publisher_equalized_bank_is_bit_exact() {
        let mut irs = synthetic_bank(32, 128, 16);
        let before = irs.clone();
        let report = equalize_bank(&mut irs, TEST_RATE, Provenance::PublisherEqualized).unwrap();
        assert_eq!(report.provenance, Provenance::PublisherEqualized);
        assert_eq!(report.max_correction_db, [0.0, 0.0]);
        assert_eq!(report.max_ild_change_db, 0.0);
        assert_eq!(report.before_hdf_db, report.after_hdf_db);
        assert_eq!(report.filter.left, vec![1.0]);
        assert_eq!(report.filter.right, vec![1.0]);
        for (a, b) in irs.iter().zip(before) {
            assert_eq!(a.azimuth, b.azimuth);
            assert_eq!(a.elevation, b.elevation);
            assert_eq!(a.dry, b.dry);
            assert_eq!(a.wet, b.wet);
        }
    }

    fn read_f32_file(path: &Path) -> Result<Vec<f32>, String> {
        let bytes = std::fs::read(path).map_err(|error| format!("{}: {error}", path.display()))?;
        if bytes.len() % 4 != 0 {
            return Err(format!("{}: invalid float32 byte count", path.display()));
        }
        Ok(bytes
            .chunks_exact(4)
            .map(|chunk| f32::from_le_bytes([chunk[0], chunk[1], chunk[2], chunk[3]]))
            .collect())
    }

    fn load_manifest_bank(relative: &str) -> Result<(Vec<StereoIr>, u32), String> {
        let path = Path::new(env!("CARGO_MANIFEST_DIR")).join(relative);
        let root = path.parent().ok_or("manifest has no parent")?;
        let manifest: serde_json::Value =
            serde_json::from_slice(&std::fs::read(&path).map_err(|error| error.to_string())?)
                .map_err(|error| error.to_string())?;
        let sample_rate = manifest["sampleRate"]
            .as_u64()
            .ok_or("manifest has no sampleRate")? as u32;
        let positions = manifest["positions"]
            .as_array()
            .ok_or("manifest has no positions")?;
        let mut bank = Vec::with_capacity(positions.len());
        for position in positions {
            let dry = position["dry"].as_str().ok_or("position has no dry file")?;
            let wet = position["wet"].as_str().ok_or("position has no wet file")?;
            bank.push(StereoIr {
                azimuth: position["azimuth"]
                    .as_f64()
                    .ok_or("position has no azimuth")?,
                elevation: position["elevation"]
                    .as_f64()
                    .ok_or("position has no elevation")?,
                dry: read_f32_file(&root.join(dry))?,
                wet: read_f32_file(&root.join(wet))?,
            });
        }
        if manifest["sharedClarityVersion"].as_u64() == Some(1) {
            crate::shared_clarity::apply_bank(&mut bank)?;
        }
        Ok((bank, sample_rate))
    }

    #[test]
    #[ignore = "real HRTF preparation timing and acoustic probe"]
    fn real_hrtf_assets_preparation_probe() {
        let (mut apple, apple_rate) =
            load_manifest_bank("../../assets/hrtf/apple-hrtfhq-v1/hrtf-dense/hrtf-set.json")
                .unwrap();
        assert_eq!(apple.len(), 542);
        let apple_before = apple.clone();
        let apple_before_l = hdf_curve_db(&apple, apple_rate, 0, &TEST_POINTS);
        let apple_before_r = hdf_curve_db(&apple, apple_rate, 1, &TEST_POINTS);
        let weights_start = Instant::now();
        let _weights = spherical_area_weights(&apple);
        let weights_ms = weights_start.elapsed().as_secs_f64() * 1_000.0;
        let apple_start = Instant::now();
        let apple_report = equalize_bank(&mut apple, apple_rate, Provenance::Unverified).unwrap();
        let apple_ms = apple_start.elapsed().as_secs_f64() * 1_000.0;
        let measure_start = Instant::now();
        let apple_measured_after = measure_hdf_db(&apple, apple_rate).unwrap();
        let measure_ms = measure_start.elapsed().as_secs_f64() * 1_000.0;
        let analytic_error = apple_report
            .after_hdf_db
            .iter()
            .flatten()
            .zip(apple_measured_after.iter().flatten())
            .map(|(analytic, measured)| (analytic - measured).abs())
            .fold(0.0_f64, f64::max);
        let mut apple_apply_probe = apple_before.clone();
        let apply_start = Instant::now();
        apply_filter_to_bank(&mut apple_apply_probe, &apple_report.filter).unwrap();
        let apply_ms = apply_start.elapsed().as_secs_f64() * 1_000.0;
        let apply_probe_error = apple_apply_probe
            .iter()
            .zip(&apple)
            .flat_map(|(probe, actual)| {
                probe
                    .dry
                    .iter()
                    .chain(&probe.wet)
                    .zip(actual.dry.iter().chain(&actual.wet))
                    .map(|(left, right)| (*left - *right).abs())
            })
            .fold(0.0_f32, f32::max);
        let apple_after_l = hdf_curve_db(&apple, apple_rate, 0, &TEST_POINTS);
        let apple_after_r = hdf_curve_db(&apple, apple_rate, 1, &TEST_POINTS);
        let apple_residual = residual_error(&apple_before, &apple);
        assert!(apple_after_l.iter().all(|value| value.is_finite()));
        assert!(apple_after_r.iter().all(|value| value.is_finite()));
        assert!(
            apple_report
                .max_correction_db
                .iter()
                .all(|value| *value <= MAX_CORRECTION_DB + 1.0e-5)
        );
        assert!(apple_report.max_ild_change_db <= 3.0);
        assert!(apple_residual < 2.0e-6);
        assert!(
            analytic_error < 0.02,
            "analytic after-HDF summary differed from measured HDF by {analytic_error:.4} dB"
        );
        assert!(
            apply_probe_error < 1.0e-6,
            "parallel FIR application differed from the equalized bank by {apply_probe_error:.3e}"
        );
        eprintln!(
            "REAL_DFE apple dirs={} dry_taps={}->{} wet_taps={}->{} elapsed_ms={:.3} weights_ms={:.3} measure_hdf_ms={:.3} apply_fir_ms={:.3} max_corr_db={:?} max_ild_change_db={:.4} residual_error={:.3e} analytic_hdf_error_db={:.5} apply_probe_error={:.3e} before_hdf_db=[[{:.3},{:.3},{:.3}],[{:.3},{:.3},{:.3}]] after_hdf_db=[[{:.3},{:.3},{:.3}],[{:.3},{:.3},{:.3}]]",
            apple.len(),
            apple_before[0].dry.len() / 2,
            apple[0].dry.len() / 2,
            apple_before[0].wet.len() / 2,
            apple[0].wet.len() / 2,
            apple_ms,
            weights_ms,
            measure_ms,
            apply_ms,
            apple_report.max_correction_db,
            apple_report.max_ild_change_db,
            apple_residual,
            analytic_error,
            apply_probe_error,
            apple_before_l[0],
            apple_before_l[2],
            apple_before_l[5],
            apple_before_r[0],
            apple_before_r[2],
            apple_before_r[5],
            apple_after_l[0],
            apple_after_l[2],
            apple_after_l[5],
            apple_after_r[0],
            apple_after_r[2],
            apple_after_r[5],
        );

        let (sadie_original, sadie_rate) =
            load_manifest_bank("../../apps/web/public/hrtf/hrtf-set.json").unwrap();
        let mut sadie_identity = sadie_original.clone();
        let sadie_identity_start = Instant::now();
        let sadie_identity_report = equalize_bank(
            &mut sadie_identity,
            sadie_rate,
            Provenance::PublisherEqualized,
        )
        .unwrap();
        let sadie_identity_ms = sadie_identity_start.elapsed().as_secs_f64() * 1_000.0;
        let sadie_identity_hdf = measure_hdf_db(&sadie_identity, sadie_rate).unwrap();
        for (original, identity) in sadie_original.iter().zip(&sadie_identity) {
            assert_eq!(original.azimuth, identity.azimuth);
            assert_eq!(original.elevation, identity.elevation);
            assert_eq!(original.dry, identity.dry);
            assert_eq!(original.wet, identity.wet);
        }
        assert_eq!(sadie_identity_report.max_correction_db, [0.0, 0.0]);
        assert_eq!(sadie_identity_report.before_hdf_db, [[0.0; 3]; 2]);
        assert_eq!(
            sadie_identity_report.before_hdf_db,
            sadie_identity_report.after_hdf_db
        );

        let mut sadie_forced = sadie_original.clone();
        let sadie_start = Instant::now();
        let sadie_report =
            equalize_bank(&mut sadie_forced, sadie_rate, Provenance::NotEqualized).unwrap();
        let sadie_ms = sadie_start.elapsed().as_secs_f64() * 1_000.0;
        let sadie_residual = residual_error(&sadie_original, &sadie_forced);
        assert!(sadie_residual < 2.0e-6);
        eprintln!(
            "REAL_DFE sadie dirs={} publisher_identity_ms={:.3} forced_dfe_ms={:.3} dry_taps={}->{} wet_taps={}->{} publisher_hdf_db={:?} forced_after_hdf_db={:?} max_corr_db={:?} max_ild_change_db={:.4} residual_error={:.3e}",
            sadie_original.len(),
            sadie_identity_ms,
            sadie_ms,
            sadie_original[0].dry.len() / 2,
            sadie_forced[0].dry.len() / 2,
            sadie_original[0].wet.len() / 2,
            sadie_forced[0].wet.len() / 2,
            sadie_identity_hdf,
            sadie_report.after_hdf_db,
            sadie_report.max_correction_db,
            sadie_report.max_ild_change_db,
            sadie_residual,
        );

        let (raw_original, raw_rate) =
            load_manifest_bank("../../apps/web/public/hrtf-raw/hrtf-set.json").unwrap();
        let mut raw_forced = raw_original.clone();
        let raw_start = Instant::now();
        let raw_report =
            equalize_bank(&mut raw_forced, raw_rate, Provenance::NotEqualized).unwrap();
        let raw_ms = raw_start.elapsed().as_secs_f64() * 1_000.0;
        let raw_residual = residual_error(&raw_original, &raw_forced);
        assert!(
            raw_report
                .max_correction_db
                .iter()
                .all(|value| *value <= MAX_CORRECTION_DB + 1.0e-5)
        );
        assert!(raw_report.max_ild_change_db <= 3.0);
        assert!(raw_residual < 2.0e-6);
        eprintln!(
            "REAL_DFE raw_sadie dirs={} forced_dfe_ms={:.3} dry_taps={}->{} wet_taps={}->{} before_hdf_db={:?} after_hdf_db={:?} max_corr_db={:?} max_ild_change_db={:.4} residual_error={:.3e}",
            raw_original.len(),
            raw_ms,
            raw_original[0].dry.len() / 2,
            raw_forced[0].dry.len() / 2,
            raw_original[0].wet.len() / 2,
            raw_forced[0].wet.len() / 2,
            raw_report.before_hdf_db,
            raw_report.after_hdf_db,
            raw_report.max_correction_db,
            raw_report.max_ild_change_db,
            raw_residual,
        );
    }
}
